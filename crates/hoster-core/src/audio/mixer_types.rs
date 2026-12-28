use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};

use rtrb::Producer;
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
    SetStagePaused(bool),
    SetVibeActive(bool),
    SetVibeIntermissionDb(f32),
    SetStageGainDb(f32),
    SetTalkover(bool),
    SetPreviewActive(bool),
    FlushPreviewRing,
    ResetStageClock,
    SeekStagePtsMs(u64),
    SetPreviewTempoRatio(f32),
    SeekPreviewPtsMs(u64),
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

    pub(crate) fn store_pts_ns(&self, audio_ns: u64, visual_ns: u64) {
        self.audio_pts_ns.store(audio_ns, Ordering::Release);
        self.visual_pts_ns.store(visual_ns, Ordering::Release);
    }

    pub(crate) fn store_tempo_ratio(&self, ratio: f32) {
        self.tempo_ratio_bits
            .store(ratio.to_bits(), Ordering::Release);
    }

    pub(crate) fn store_state(&self, state: BusState) {
        self.state.store(state as u8, Ordering::Release);
    }

    pub(crate) fn add_xruns(&self, count: u64) {
        self.xrun_count.fetch_add(count, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StagePcmFrame {
    pub(crate) samples: [f32; 2],
    pub(crate) source_rate: f32,
}

impl StagePcmFrame {
    pub fn new(samples: [f32; 2], tempo_ratio: f32) -> Self {
        Self {
            samples,
            source_rate: if tempo_ratio.is_finite() {
                tempo_ratio.clamp(0.80, 1.20)
            } else {
                1.0
            },
        }
    }
}

impl From<[f32; 2]> for StagePcmFrame {
    fn from(samples: [f32; 2]) -> Self {
        Self::new(samples, 1.0)
    }
}

/// Producer-side handle for pushing stereo `[L, R]` frames and lock-free mixer commands.
pub struct MixerHandles {
    pub stage_tx: Producer<StagePcmFrame>,
    pub vibe_tx: Producer<[f32; 2]>,
    pub preview_tx: Producer<[f32; 2]>,
    pub cmd_tx: Producer<MixerCommand>,
    pub clock: Arc<AudioClock>,
    pub preview_clock: Arc<AudioClock>,
}

#[inline]
pub(crate) fn db_to_linear(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

/// Transparent below 0.90 (-0.9 dBFS), then smoothly soft-clips toward -0.3 dBFS (~0.966)
/// so summed crossfades and +6 dB stage boosts never hard-clip the DAC.
#[inline]
#[must_use]
pub fn soft_limit_sample(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    const THRESHOLD: f32 = 0.90;
    const CEILING: f32 = 0.966;
    const KNEE: f32 = CEILING - THRESHOLD;
    let abs_x = x.abs();
    if abs_x <= THRESHOLD {
        x
    } else {
        x.signum() * (THRESHOLD + KNEE * ((abs_x - THRESHOLD) / KNEE).tanh())
    }
}
