use std::sync::Arc;

use rtrb::{Consumer, RingBuffer};

use crate::audio::mixer_types::db_to_linear;
pub use crate::audio::mixer_types::{
    AudioClock, BusState, MixerCommand, MixerConfig, MixerHandles, OutputRouting, soft_limit_sample,
};

/// Strictly real-time, lock-free, zero-allocation dual-bus + PFL preview audio mixer (HC01, HC02).
/// Stereo frames (`[f32; 2]`) cross ring buffers atomically so L/R can never desynchronize.
pub struct RealtimeMixer {
    stage_rx: Consumer<[f32; 2]>,
    vibe_rx: Consumer<[f32; 2]>,
    preview_rx: Consumer<[f32; 2]>,
    cmd_rx: Consumer<MixerCommand>,
    clock: Arc<AudioClock>,
    preview_clock: Arc<AudioClock>,
    sample_rate: u32,
    routing: OutputRouting,
    state: BusState,
    stage_paused: bool,
    vibe_active: bool,
    stage_pause_gain: f32,
    stage_seek_gain: f32,
    preview_seek_gain: f32,
    vibe_target_gain: f32,
    stage_gain: f32,
    stage_gain_target: f32,
    talkover_gain: f32,
    talkover_target: f32,
    preview_active: bool,
    preview_mix: f32,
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
    audio_pts_ns_f64: f64,
    visual_pts_ns_f64: f64,
    preview_tempo_ratio: f64,
    preview_audio_pts_ns_f64: f64,
    preview_visual_pts_ns_f64: f64,
}

impl RealtimeMixer {
    /// Creates a pre-allocated pair of `(RealtimeMixer, MixerHandles)` with fixed-capacity
    /// SPSC lock-free ring buffers. All allocations happen here — zero allocations during `render`.
    #[must_use]
    pub fn create(cfg: MixerConfig, ring_frames: usize) -> (Self, MixerHandles) {
        let cap_frames = ring_frames.max(256);
        let (stage_tx, stage_rx) = RingBuffer::<[f32; 2]>::new(cap_frames);
        let (vibe_tx, vibe_rx) = RingBuffer::<[f32; 2]>::new(cap_frames);
        let (preview_tx, preview_rx) = RingBuffer::<[f32; 2]>::new(cap_frames);
        let (cmd_tx, cmd_rx) = RingBuffer::<MixerCommand>::new(64);
        let clock = Arc::new(AudioClock::new());
        let preview_clock = Arc::new(AudioClock::new());

        let sr = cfg.sample_rate.max(1);
        let fade_to_stage_frames =
            ((u64::from(sr) * u64::from(cfg.fade_to_stage_ms)) / 1_000).max(1) as u32;
        let fade_to_vibe_frames =
            ((u64::from(sr) * u64::from(cfg.fade_to_vibe_ms)) / 1_000).max(1) as u32;
        let vibe_db = if cfg.vibe_intermission_db.is_finite() {
            cfg.vibe_intermission_db.clamp(-30.0, 0.0)
        } else {
            -6.0
        };
        let vibe_target_gain = db_to_linear(vibe_db);

        let mixer = Self {
            stage_rx,
            vibe_rx,
            preview_rx,
            cmd_rx,
            clock: Arc::clone(&clock),
            preview_clock: Arc::clone(&preview_clock),
            sample_rate: sr,
            routing: cfg.routing,
            state: BusState::IdleVibe,
            stage_paused: false,
            vibe_active: true,
            stage_pause_gain: 1.0,
            stage_seek_gain: 1.0,
            preview_seek_gain: 1.0,
            vibe_target_gain,
            stage_gain: 1.0,
            stage_gain_target: 1.0,
            talkover_gain: 1.0,
            talkover_target: 1.0,
            preview_active: false,
            preview_mix: 0.0,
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
            preview_tempo_ratio: 1.0,
            preview_audio_pts_ns_f64: 0.0,
            preview_visual_pts_ns_f64: 0.0,
        };

        let handles = MixerHandles {
            stage_tx,
            vibe_tx,
            preview_tx,
            cmd_tx,
            clock,
            preview_clock,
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
        let slew = 1.0 / ((self.sample_rate as f32) * 0.020).max(1.0);
        let pause_slew = 1.0 / ((self.sample_rate as f32) * 0.010).max(1.0);
        let seek_slew = 1.0 / ((self.sample_rate as f32) * 0.008).max(1.0);
        let mut xruns: u64 = 0;

        for f in 0..frames {
            self.step_envelope();

            let pause_target = if self.stage_paused { 0.0 } else { 1.0 };
            self.stage_pause_gain += (pause_target - self.stage_pause_gain) * pause_slew;
            if self.stage_paused && self.stage_pause_gain < 1e-4 {
                self.stage_pause_gain = 0.0;
            } else if !self.stage_paused && (1.0 - self.stage_pause_gain) < 1e-4 {
                self.stage_pause_gain = 1.0;
            }

            let stage_active = self.env_stage > 0.0
                || matches!(
                    self.state,
                    BusState::CrossfadeToStage | BusState::StageActive
                );
            let should_consume_stage =
                stage_active && (!self.stage_paused || self.stage_pause_gain > 0.0);
            let (stage_frame, stage_consumed) = if should_consume_stage {
                match self.stage_rx.pop() {
                    Ok([l, r]) => (
                        [
                            if l.is_finite() { l } else { 0.0 },
                            if r.is_finite() { r } else { 0.0 },
                        ],
                        !self.stage_paused,
                    ),
                    Err(_) => {
                        if !self.stage_paused {
                            xruns += 1;
                        }
                        ([0.0, 0.0], false)
                    }
                }
            } else {
                ([0.0, 0.0], false)
            };

            if stage_consumed && self.stage_seek_gain < 1.0 {
                self.stage_seek_gain = (self.stage_seek_gain + seek_slew).min(1.0);
            }

            let vibe_frame = if self.env_vibe > 0.0 {
                match self.vibe_rx.pop() {
                    Ok([l, r]) => [
                        if l.is_finite() { l } else { 0.0 },
                        if r.is_finite() { r } else { 0.0 },
                    ],
                    Err(_) => {
                        if self.vibe_active {
                            xruns += 1;
                        }
                        [0.0, 0.0]
                    }
                }
            } else {
                [0.0, 0.0]
            };

            let stage_or_external = stage_active || self.state == BusState::ExternalStageActive;
            let preview_allowed = self.preview_active
                && (matches!(
                    (self.routing, out_channels),
                    (OutputRouting::SplitFourChannel, ch) if ch >= 4
                ) || !stage_or_external);

            // Smooth ~20ms exponential slewing for click-free Stage trim, Talkover, and PFL transitions.
            self.stage_gain += (self.stage_gain_target - self.stage_gain) * slew;
            self.talkover_gain += (self.talkover_target - self.talkover_gain) * slew;
            let preview_target = if preview_allowed { 1.0 } else { 0.0 };
            self.preview_mix += (preview_target - self.preview_mix) * slew;
            if self.preview_mix < 1e-4 && !preview_allowed {
                self.preview_mix = 0.0;
            }

            let mut preview_consumed = false;
            let preview_frame = if self.preview_active || self.preview_mix > 0.0 {
                match self.preview_rx.pop() {
                    Ok([l, r]) => {
                        preview_consumed = true;
                        [
                            if l.is_finite() { l } else { 0.0 },
                            if r.is_finite() { r } else { 0.0 },
                        ]
                    }
                    Err(_) => [0.0, 0.0],
                }
            } else {
                [0.0, 0.0]
            };

            if preview_consumed && self.preview_seek_gain < 1.0 {
                self.preview_seek_gain = (self.preview_seek_gain + seek_slew).min(1.0);
            }

            let stage_scalar = self.env_stage
                * self.stage_gain
                * self.talkover_gain
                * self.stage_pause_gain
                * self.stage_seek_gain;
            let st_l = stage_frame[0] * stage_scalar;
            let st_r = stage_frame[1] * stage_scalar;
            let vb_l = vibe_frame[0] * self.env_vibe * self.talkover_gain;
            let vb_r = vibe_frame[1] * self.env_vibe * self.talkover_gain;
            let pv_l = preview_frame[0] * self.preview_seek_gain;
            let pv_r = preview_frame[1] * self.preview_seek_gain;
            let pm = self.preview_mix;
            let inv_pm = 1.0 - pm;

            let base = f * out_channels;
            match (self.routing, out_channels) {
                (OutputRouting::SplitFourChannel, ch) if ch >= 4 => {
                    out[base] = soft_limit_sample(st_l);
                    out[base + 1] = soft_limit_sample(st_r);
                    // On 4-channel split, PFL Preview crossfades smoothly onto Ch 3/4 for headphones.
                    out[base + 2] = soft_limit_sample(vb_l * inv_pm + pv_l * pm);
                    out[base + 3] = soft_limit_sample(vb_r * inv_pm + pv_r * pm);
                    for extra in 4..ch {
                        out[base + extra] = 0.0;
                    }
                }
                (_, 1) => {
                    let main_mono = 0.5 * ((st_l + st_r) + (vb_l + vb_r));
                    let pv_mono = 0.5 * (pv_l + pv_r);
                    let mixed = if stage_or_external {
                        main_mono
                    } else {
                        main_mono * inv_pm + pv_mono * pm
                    };
                    out[base] = soft_limit_sample(mixed);
                }
                (_, ch) => {
                    // On unified stereo, Preview never bleeds over active Stage or External performance.
                    if stage_or_external {
                        out[base] = soft_limit_sample(st_l + vb_l);
                        out[base + 1] = soft_limit_sample(st_r + vb_r);
                    } else {
                        out[base] = soft_limit_sample((st_l + vb_l) * inv_pm + pv_l * pm);
                        out[base + 1] = soft_limit_sample((st_r + vb_r) * inv_pm + pv_r * pm);
                    }
                    for extra in 2..ch {
                        out[base + extra] = 0.0;
                    }
                }
            }

            // Only advance Stage/Preview PTS when an actual frame was consumed (never during xrun silence).
            if stage_consumed
                && matches!(
                    self.state,
                    BusState::CrossfadeToStage | BusState::StageActive
                )
            {
                self.audio_pts_ns_f64 += ns_per_frame;
                self.visual_pts_ns_f64 += ns_per_frame * self.tempo_ratio;
            }
            if preview_consumed && self.preview_active {
                self.preview_audio_pts_ns_f64 += ns_per_frame;
                self.preview_visual_pts_ns_f64 += ns_per_frame * self.preview_tempo_ratio;
            }
        }

        if xruns > 0 {
            self.clock.add_xruns(xruns);
        }
        self.clock
            .store_pts_ns(self.audio_pts_ns_f64 as u64, self.visual_pts_ns_f64 as u64);
        self.clock.store_state(self.state);
        self.preview_clock.store_pts_ns(
            self.preview_audio_pts_ns_f64 as u64,
            self.preview_visual_pts_ns_f64 as u64,
        );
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
                    self.stage_paused = false;
                    self.stage_pause_gain = 1.0;
                    self.stage_seek_gain = 1.0;
                    self.begin_fade(
                        BusState::CrossfadeToStage,
                        1.0,
                        0.0,
                        self.fade_to_stage_frames,
                    );
                }
                MixerCommand::FinishStage | MixerCommand::StageDecodeError => {
                    self.stage_paused = false;
                    self.stage_pause_gain = 1.0;
                    self.begin_fade(
                        BusState::CrossfadeToVibe,
                        0.0,
                        self.vibe_target_gain,
                        self.fade_to_vibe_frames,
                    );
                }
                MixerCommand::StartExternalStage => {
                    self.stage_paused = false;
                    self.stage_pause_gain = 1.0;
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
                MixerCommand::SetStagePaused(paused) => {
                    self.stage_paused = paused;
                }
                MixerCommand::SetVibeActive(active) => {
                    self.vibe_active = active;
                }
                MixerCommand::SetVibeIntermissionDb(db) => {
                    if !db.is_finite() {
                        continue;
                    }
                    self.vibe_target_gain = db_to_linear(db.clamp(-30.0, 0.0));
                    match self.state {
                        BusState::IdleVibe | BusState::CallToStage => {
                            // Smooth 20ms ramp to avoid click artifacts on live trim adjustments.
                            let ramp = (self.sample_rate / 50).max(1);
                            self.begin_fade(
                                self.state,
                                self.env_stage,
                                self.vibe_target_gain,
                                ramp,
                            );
                        }
                        BusState::CrossfadeToVibe => {
                            self.fade_target_vibe = self.vibe_target_gain;
                        }
                        _ => {}
                    }
                }
                MixerCommand::SetStageGainDb(db) => {
                    if db.is_finite() {
                        self.stage_gain_target = db_to_linear(db.clamp(-30.0, 6.0));
                    }
                }
                MixerCommand::SetTalkover(active) => {
                    self.talkover_target = if active { db_to_linear(-18.0) } else { 1.0 };
                }
                MixerCommand::SetPreviewActive(active) => {
                    self.preview_active = active;
                    if !active {
                        while self.preview_rx.pop().is_ok() {}
                    }
                }
                MixerCommand::FlushPreviewRing => while self.preview_rx.pop().is_ok() {},
                MixerCommand::SetTempoRatio(ratio) => {
                    if !ratio.is_finite() {
                        continue;
                    }
                    let clamped = ratio.clamp(0.80, 1.20);
                    self.tempo_ratio = f64::from(clamped);
                    self.clock.store_tempo_ratio(clamped);
                }
                MixerCommand::ResetStageClock => {
                    self.audio_pts_ns_f64 = 0.0;
                    self.visual_pts_ns_f64 = 0.0;
                }
                MixerCommand::SeekStagePtsMs(target_ms) => {
                    while self.stage_rx.pop().is_ok() {}
                    let ns = (target_ms as f64) * 1_000_000.0;
                    self.audio_pts_ns_f64 = ns;
                    self.visual_pts_ns_f64 = ns;
                    self.stage_seek_gain = 0.0;
                }
                MixerCommand::SetPreviewTempoRatio(ratio) => {
                    if !ratio.is_finite() {
                        continue;
                    }
                    let clamped = ratio.clamp(0.80, 1.20);
                    self.preview_tempo_ratio = f64::from(clamped);
                    self.preview_clock.store_tempo_ratio(clamped);
                }
                MixerCommand::SeekPreviewPtsMs(target_ms) => {
                    while self.preview_rx.pop().is_ok() {}
                    let ns = (target_ms as f64) * 1_000_000.0;
                    self.preview_audio_pts_ns_f64 = ns;
                    self.preview_visual_pts_ns_f64 = ns;
                    self.preview_seek_gain = 0.0;
                    self.preview_clock.store_pts_ns(ns as u64, ns as u64);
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
