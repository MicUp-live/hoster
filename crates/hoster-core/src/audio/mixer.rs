use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};

use rtrb::{Consumer, Producer, RingBuffer};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum BusState {
    IdleVibe = 0,
    CallToStage = 1,
    CrossfadeToStage = 2,
    StageActive = 3,
    CrossfadeToVibe = 4,
    ExternalStageActive = 5,
}

impl BusState {
    #[must_use]
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::IdleVibe,
            1 => Self::CallToStage,
            2 => Self::CrossfadeToStage,
            3 => Self::StageActive,
            4 => Self::CrossfadeToVibe,
            5 => Self::ExternalStageActive,
            _ => Self::IdleVibe,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OutputRouting {
    /// Unified stereo line-out on Ch 1/2 (Stage + Vibe mixed).
    #[default]
    UnifiedStereo,
    /// 4-channel USB hardware mixer split: Ch 1/2 = Stage Bus, Ch 3/4 = Vibe/Preview Bus.
    SplitFourChannel,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MixerCommand {
    CallToStage,
    StartStage,
    FinishStage,
    StageDecodeError,
    StartExternalStage,
    FinishExternalStage,
    SetVibeIntermissionDb(f32),
    SetTempoRatio(f32),
    ResetStageClock,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MixerConfig {
    pub sample_rate: u32,
    pub fade_to_stage_ms: u32,
    pub fade_to_vibe_ms: u32,
    pub vibe_intermission_db: f32,
    pub routing: OutputRouting,
}

impl Default for MixerConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            fade_to_stage_ms: 2_000,
            fade_to_vibe_ms: 2_000,
            vibe_intermission_db: -6.0,
            routing: OutputRouting::UnifiedStereo,
        }
    }
}

/// Lock-free atomic master clock updated on the real-time audio callback (HC01, HC02).
pub struct AudioClock {
    audio_pts_ns: AtomicU64,
    visual_pts_ns: AtomicU64,
    xrun_count: AtomicU64,
    state: AtomicU8,
    tempo_ratio_bits: AtomicU32,
}

impl Default for AudioClock {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioClock {
    #[must_use]
    pub fn new() -> Self {
        Self {
            audio_pts_ns: AtomicU64::new(0),
            visual_pts_ns: AtomicU64::new(0),
            xrun_count: AtomicU64::new(0),
            state: AtomicU8::new(BusState::IdleVibe as u8),
            tempo_ratio_bits: AtomicU32::new(1.0_f32.to_bits()),
        }
    }

    #[must_use]
    pub fn audio_pts_ns(&self) -> u64 {
        self.audio_pts_ns.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn visual_pts_ns(&self) -> u64 {
        self.visual_pts_ns.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn visual_pts_ms(&self) -> u64 {
        self.visual_pts_ns() / 1_000_000
    }

    #[must_use]
    pub fn xrun_count(&self) -> u64 {
        self.xrun_count.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn state(&self) -> BusState {
        BusState::from_u8(self.state.load(Ordering::Acquire))
    }

    #[must_use]
    pub fn tempo_ratio(&self) -> f32 {
        f32::from_bits(self.tempo_ratio_bits.load(Ordering::Acquire))
    }
}

/// Producer-side handle for pushing Stage/Vibe PCM and lock-free mixer commands.
pub struct MixerHandles {
    pub stage_tx: Producer<f32>,
    pub vibe_tx: Producer<f32>,
    pub cmd_tx: Producer<MixerCommand>,
    pub clock: Arc<AudioClock>,
}

/// Strictly real-time, lock-free, zero-allocation dual-bus audio mixer (HC01, HC02).
pub struct RealtimeMixer {
    stage_rx: Consumer<f32>,
    vibe_rx: Consumer<f32>,
    cmd_rx: Consumer<MixerCommand>,
    clock: Arc<AudioClock>,
    sample_rate: u32,
    routing: OutputRouting,
    state: BusState,
    vibe_target_gain: f32,
    env_stage: f32,
    env_vibe: f32,
    fade_pos: u32,
    fade_len: u32,
    fade_start_stage: f32,
    fade_start_vibe: f32,
    fade_target_stage: f32,
    fade_target_vibe: f32,
    fade_to_stage_frames: u32,
    fade_to_vibe_frames: u32,
    tempo_ratio: f64,
    // Sub-nanosecond accumulators prevent quantization drift over long 6-minute+ runs.
    audio_pts_ns_f64: f64,
    visual_pts_ns_f64: f64,
}

impl RealtimeMixer {
    /// Creates a pre-allocated pair of `(RealtimeMixer, MixerHandles)` with fixed-capacity
    /// SPSC lock-free ring buffers. All allocations happen here — zero allocations during `render`.
    #[must_use]
    pub fn create(cfg: MixerConfig, ring_frames: usize) -> (Self, MixerHandles) {
        let cap_samples = ring_frames.max(256) * 2;
        let (stage_tx, stage_rx) = RingBuffer::<f32>::new(cap_samples);
        let (vibe_tx, vibe_rx) = RingBuffer::<f32>::new(cap_samples);
        let (cmd_tx, cmd_rx) = RingBuffer::<MixerCommand>::new(64);
        let clock = Arc::new(AudioClock::new());

        let sr = cfg.sample_rate.max(1);
        let fade_to_stage_frames =
            ((u64::from(sr) * u64::from(cfg.fade_to_stage_ms)) / 1_000).max(1) as u32;
        let fade_to_vibe_frames =
            ((u64::from(sr) * u64::from(cfg.fade_to_vibe_ms)) / 1_000).max(1) as u32;
        let vibe_target_gain = db_to_linear(cfg.vibe_intermission_db);

        let mixer = Self {
            stage_rx,
            vibe_rx,
            cmd_rx,
            clock: Arc::clone(&clock),
            sample_rate: sr,
            routing: cfg.routing,
            state: BusState::IdleVibe,
            vibe_target_gain,
            env_stage: 0.0,
            env_vibe: vibe_target_gain,
            fade_pos: 0,
            fade_len: 0,
            fade_start_stage: 0.0,
            fade_start_vibe: vibe_target_gain,
            fade_target_stage: 0.0,
            fade_target_vibe: vibe_target_gain,
            fade_to_stage_frames,
            fade_to_vibe_frames,
            tempo_ratio: 1.0,
            audio_pts_ns_f64: 0.0,
            visual_pts_ns_f64: 0.0,
        };

        let handles = MixerHandles {
            stage_tx,
            vibe_tx,
            cmd_tx,
            clock,
        };
        (mixer, handles)
    }

    #[must_use]
    pub fn state(&self) -> BusState {
        self.state
    }

    #[must_use]
    pub fn envelopes(&self) -> (f32, f32) {
        (self.env_stage, self.env_vibe)
    }

    /// Real-time audio render entrypoint. Executes with ZERO heap allocations,
    /// ZERO locks, and ZERO blocking I/O (HC01).
    pub fn render(&mut self, out: &mut [f32], out_channels: usize) {
        self.drain_commands();

        if out_channels == 0 {
            return;
        }
        let frames = out.len() / out_channels;
        let ns_per_frame = 1_000_000_000.0 / f64::from(self.sample_rate);
        let mut xruns: u64 = 0;

        for f in 0..frames {
            self.step_envelope();

            let (s_l, s_r) = if self.env_stage > 0.0
                || matches!(
                    self.state,
                    BusState::CrossfadeToStage | BusState::StageActive
                ) {
                match (self.stage_rx.pop(), self.stage_rx.pop()) {
                    (Ok(l), Ok(r)) => (l, r),
                    _ => {
                        xruns += 1;
                        (0.0, 0.0)
                    }
                }
            } else {
                (0.0, 0.0)
            };

            let (v_l, v_r) = if self.env_vibe > 0.0 {
                match (self.vibe_rx.pop(), self.vibe_rx.pop()) {
                    (Ok(l), Ok(r)) => (l, r),
                    _ => {
                        xruns += 1;
                        (0.0, 0.0)
                    }
                }
            } else {
                (0.0, 0.0)
            };

            let st_l = s_l * self.env_stage;
            let st_r = s_r * self.env_stage;
            let vb_l = v_l * self.env_vibe;
            let vb_r = v_r * self.env_vibe;

            let base = f * out_channels;
            match (self.routing, out_channels) {
                (OutputRouting::SplitFourChannel, ch) if ch >= 4 => {
                    out[base] = st_l;
                    out[base + 1] = st_r;
                    out[base + 2] = vb_l;
                    out[base + 3] = vb_r;
                    for extra in 4..ch {
                        out[base + extra] = 0.0;
                    }
                }
                (_, 1) => {
                    out[base] = 0.5 * ((st_l + st_r) + (vb_l + vb_r));
                }
                (_, ch) => {
                    out[base] = st_l + vb_l;
                    out[base + 1] = st_r + vb_r;
                    for extra in 2..ch {
                        out[base + extra] = 0.0;
                    }
                }
            }

            if matches!(
                self.state,
                BusState::CrossfadeToStage | BusState::StageActive
            ) {
                self.audio_pts_ns_f64 += ns_per_frame;
                self.visual_pts_ns_f64 += ns_per_frame * self.tempo_ratio;
            }
        }

        if xruns > 0 {
            self.clock.xrun_count.fetch_add(xruns, Ordering::Relaxed);
        }
        self.clock
            .audio_pts_ns
            .store(self.audio_pts_ns_f64 as u64, Ordering::Release);
        self.clock
            .visual_pts_ns
            .store(self.visual_pts_ns_f64 as u64, Ordering::Release);
        self.clock.state.store(self.state as u8, Ordering::Release);
    }

    fn drain_commands(&mut self) {
        while let Ok(cmd) = self.cmd_rx.pop() {
            match cmd {
                MixerCommand::CallToStage => {
                    if self.state == BusState::IdleVibe {
                        self.state = BusState::CallToStage;
                    }
                }
                MixerCommand::StartStage => {
                    self.begin_fade(
                        BusState::CrossfadeToStage,
                        1.0,
                        0.0,
                        self.fade_to_stage_frames,
                    );
                }
                MixerCommand::FinishStage | MixerCommand::StageDecodeError => {
                    self.begin_fade(
                        BusState::CrossfadeToVibe,
                        0.0,
                        self.vibe_target_gain,
                        self.fade_to_vibe_frames,
                    );
                }
                MixerCommand::StartExternalStage => {
                    self.begin_fade(
                        BusState::ExternalStageActive,
                        0.0,
                        0.0,
                        self.fade_to_stage_frames,
                    );
                }
                MixerCommand::FinishExternalStage => {
                    self.begin_fade(
                        BusState::CrossfadeToVibe,
                        0.0,
                        self.vibe_target_gain,
                        self.fade_to_vibe_frames,
                    );
                }
                MixerCommand::SetVibeIntermissionDb(db) => {
                    self.vibe_target_gain = db_to_linear(db.clamp(-30.0, 0.0));
                    if matches!(self.state, BusState::IdleVibe | BusState::CallToStage) {
                        self.env_vibe = self.vibe_target_gain;
                    }
                }
                MixerCommand::SetTempoRatio(ratio) => {
                    let clamped = ratio.clamp(0.80, 1.20);
                    self.tempo_ratio = f64::from(clamped);
                    self.clock
                        .tempo_ratio_bits
                        .store(clamped.to_bits(), Ordering::Release);
                }
                MixerCommand::ResetStageClock => {
                    self.audio_pts_ns_f64 = 0.0;
                    self.visual_pts_ns_f64 = 0.0;
                }
            }
        }
    }

    fn begin_fade(
        &mut self,
        next_state: BusState,
        target_stage: f32,
        target_vibe: f32,
        len_frames: u32,
    ) {
        self.state = next_state;
        self.fade_start_stage = self.env_stage;
        self.fade_start_vibe = self.env_vibe;
        self.fade_target_stage = target_stage;
        self.fade_target_vibe = target_vibe;
        self.fade_pos = 0;
        self.fade_len = len_frames.max(1);
    }

    #[inline]
    fn step_envelope(&mut self) {
        if self.fade_len == 0 {
            return;
        }
        self.fade_pos = (self.fade_pos + 1).min(self.fade_len);
        let t = (self.fade_pos as f32) / (self.fade_len as f32);
        // Smooth monotonic S-curve (0.5 - 0.5 * cos(pi * t))
        let s = 0.5 - 0.5 * (t * std::f32::consts::PI).cos();
        self.env_stage =
            self.fade_start_stage + (self.fade_target_stage - self.fade_start_stage) * s;
        self.env_vibe = self.fade_start_vibe + (self.fade_target_vibe - self.fade_start_vibe) * s;

        if self.fade_pos >= self.fade_len {
            self.env_stage = self.fade_target_stage;
            self.env_vibe = self.fade_target_vibe;
            self.fade_len = 0;
            self.state = match self.state {
                BusState::CrossfadeToStage => BusState::StageActive,
                BusState::CrossfadeToVibe => BusState::IdleVibe,
                other => other,
            };
        }
    }
}

#[inline]
fn db_to_linear(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}
