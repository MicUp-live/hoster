use serde::{Deserialize, Serialize};

use crate::audio::rubberband::{RubberBandError, RubberBandR3};

/// True-peak brickwall ceiling: `-1.0 dBTP` (`10^(-1.0 / 20.0)` ≈ `0.89125`).
pub const LIMITER_CEILING_LINEAR: f32 = 0.891_250_9;
/// Internal limiter target (`-1.08 dBTP`) giving margin for ITU-R BS.1770 4x FIR overshoot.
const LIMITER_INTERNAL_CEILING: f32 = 0.883_079_9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MultiplexMode {
    #[default]
    Stereo,
    /// Routes left channel to both L and R (strips right-channel multiplex guide vocals).
    LeftMono,
    /// Routes right channel to both L and R.
    RightMono,
}

impl MultiplexMode {
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::Stereo => Self::LeftMono,
            Self::LeftMono => Self::RightMono,
            Self::RightMono => Self::Stereo,
        }
    }
}

/// Computes bounded linear EBU R128 makeup gain clamped to `[-18 dB, +12 dB]`.
#[must_use]
pub fn lufs_gain_linear(target_lufs: f64, track_lufs: f64) -> f32 {
    if !target_lufs.is_finite() || !track_lufs.is_finite() {
        return 1.0;
    }
    let delta_db = (target_lufs - track_lufs).clamp(-18.0, 12.0);
    10.0_f64.powf(delta_db / 20.0) as f32
}

/// Lookahead stereo brickwall true-peak limiter (`-1.0 dBTP` ceiling) with 4x
/// Catmull-Rom cubic inter-sample peak estimation and full lookahead-window peak hold (HC02).
pub struct TruePeakLimiter {
    ceiling: f32,
    delay_l: Vec<f32>,
    delay_r: Vec<f32>,
    peak_ring: Vec<f32>,
    write_pos: usize,
    gain: f32,
    release_coeff: f32,
    hist_l: [f32; 4],
    hist_r: [f32; 4],
}

impl TruePeakLimiter {
    #[must_use]
    pub fn new(sample_rate: u32, ceiling_linear: f32) -> Self {
        let lookahead_frames = ((sample_rate as usize) * 2 / 1000).max(16); // ~2ms lookahead
        let release_ms = 50.0_f32;
        let release_coeff = (-1.0 / (release_ms * 0.001 * (sample_rate.max(1) as f32))).exp();
        Self {
            ceiling: ceiling_linear,
            delay_l: vec![0.0; lookahead_frames],
            delay_r: vec![0.0; lookahead_frames],
            peak_ring: vec![0.0; lookahead_frames],
            write_pos: 0,
            gain: 1.0,
            release_coeff,
            hist_l: [0.0; 4],
            hist_r: [0.0; 4],
        }
    }

    pub fn reset(&mut self) {
        self.delay_l.fill(0.0);
        self.delay_r.fill(0.0);
        self.peak_ring.fill(0.0);
        self.write_pos = 0;
        self.gain = 1.0;
        self.hist_l = [0.0; 4];
        self.hist_r = [0.0; 4];
    }

    /// Processes interleaved stereo PCM in-place.
    pub fn process_in_place(&mut self, stereo: &mut [f32]) {
        let len = self.delay_l.len();
        for frame in stereo.as_chunks_mut::<2>().0 {
            let in_l = if frame[0].is_finite() { frame[0] } else { 0.0 };
            let in_r = if frame[1].is_finite() { frame[1] } else { 0.0 };

            // Shift 4-point history for 4x cubic inter-sample peak detection.
            self.hist_l.copy_within(1..4, 0);
            self.hist_l[3] = in_l;
            self.hist_r.copy_within(1..4, 0);
            self.hist_r[3] = in_r;

            let tp_l = estimate_true_peak_4x(self.hist_l);
            let tp_r = estimate_true_peak_4x(self.hist_r);
            let sample_peak = tp_l.max(tp_r).max(in_l.abs()).max(in_r.abs());

            // Store delayed sample and its estimated true peak, then hold max peak over
            // the full lookahead window so gain never releases before the peak exits.
            let out_l = self.delay_l[self.write_pos];
            let out_r = self.delay_r[self.write_pos];
            self.delay_l[self.write_pos] = in_l;
            self.delay_r[self.write_pos] = in_r;
            self.peak_ring[self.write_pos] = sample_peak;
            self.write_pos = (self.write_pos + 1) % len;

            let mut window_peak = sample_peak;
            for &p in &self.peak_ring {
                if p > window_peak {
                    window_peak = p;
                }
            }

            let target_gain = if window_peak > self.ceiling {
                self.ceiling / window_peak
            } else {
                1.0
            };

            if target_gain < self.gain {
                self.gain = target_gain;
            } else {
                self.gain = target_gain - self.release_coeff * (target_gain - self.gain);
            }

            frame[0] = (out_l * self.gain).clamp(-self.ceiling, self.ceiling);
            frame[1] = (out_r * self.gain).clamp(-self.ceiling, self.ceiling);
        }
    }
}

/// Estimates 4x oversampled inter-sample peak between `h[1]` and `h[2]` via Catmull-Rom spline.
#[inline]
fn estimate_true_peak_4x(h: [f32; 4]) -> f32 {
    let mut peak = h[1].abs().max(h[2].abs());
    let y0 = h[0];
    let y1 = h[1];
    let y2 = h[2];
    let y3 = h[3];
    for t in [0.25_f32, 0.5_f32, 0.75_f32] {
        let t2 = t * t;
        let t3 = t2 * t;
        let val = 0.5
            * ((2.0 * y1)
                + (-y0 + y2) * t
                + (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3) * t2
                + (-y0 + 3.0 * y1 - 3.0 * y2 + y3) * t3);
        let a = val.abs();
        if a > peak {
            peak = a;
        }
    }
    peak
}

/// Complete Stage Bus DSP chain enforcing HC02 exact ordering:
/// `Decoded PCM -> Multiplex Router -> EBU R128 Gain -> Rubber Band R3 -> True-Peak Limiter`.
pub struct StageDspChain {
    multiplex: MultiplexMode,
    gain_linear: f32,
    rubberband: RubberBandR3,
    limiter: TruePeakLimiter,
    pre_rb_buf: Vec<f32>,
}

impl StageDspChain {
    pub fn new(
        sample_rate: u32,
        target_lufs: f64,
        track_lufs: f64,
    ) -> Result<Self, RubberBandError> {
        Ok(Self {
            multiplex: MultiplexMode::Stereo,
            gain_linear: lufs_gain_linear(target_lufs, track_lufs),
            rubberband: RubberBandR3::new(sample_rate)?,
            limiter: TruePeakLimiter::new(sample_rate, LIMITER_INTERNAL_CEILING),
            pre_rb_buf: Vec::with_capacity(8192),
        })
    }

    pub fn set_multiplex(&mut self, mode: MultiplexMode) {
        self.multiplex = mode;
    }

    pub fn set_loudness_gain(&mut self, target_lufs: f64, track_lufs: f64) {
        self.gain_linear = lufs_gain_linear(target_lufs, track_lufs);
    }

    pub fn set_semitones(&mut self, semitones: i8) {
        self.rubberband.set_semitones(semitones);
    }

    pub fn set_tempo_ratio(&mut self, tempo_ratio: f64) {
        self.rubberband.set_tempo_ratio(tempo_ratio);
    }

    #[must_use]
    pub fn rubberband(&self) -> &RubberBandR3 {
        &self.rubberband
    }

    pub fn reset(&mut self) {
        self.rubberband.reset();
        self.limiter.reset();
    }

    /// Processes interleaved stereo PCM through the full Stage DSP chain.
    pub fn process(&mut self, stereo_in: &[f32], is_final: bool, stereo_out: &mut Vec<f32>) {
        self.pre_rb_buf.clear();
        self.pre_rb_buf.reserve(stereo_in.len());

        // 1. Multiplex Router -> 2. EBU R128 Gain Offset (before Rubber Band R3)
        let g = self.gain_linear;
        for frame in stereo_in.as_chunks::<2>().0 {
            let (l, r) = match self.multiplex {
                MultiplexMode::Stereo => (frame[0], frame[1]),
                MultiplexMode::LeftMono => (frame[0], frame[0]),
                MultiplexMode::RightMono => (frame[1], frame[1]),
            };
            self.pre_rb_buf.push(l * g);
            self.pre_rb_buf.push(r * g);
        }

        // 3. Rubber Band R3 Finer Pitch/Time Stretcher
        let out_start = stereo_out.len();
        self.rubberband
            .process_interleaved(&self.pre_rb_buf, is_final, stereo_out);

        // 4. True-Peak Brickwall Limiter (-1.0 dBTP) catches pitch-shift phase peaks
        self.limiter.process_in_place(&mut stereo_out[out_start..]);
    }
}

/// Vibe Bus DSP processor: EBU R128 auto-gain + track-to-track overlap crossfader + limiter.
pub struct VibeDspChain {
    gain_linear: f32,
    limiter: TruePeakLimiter,
}

impl VibeDspChain {
    #[must_use]
    pub fn new(sample_rate: u32, target_lufs: f64, track_lufs: f64) -> Self {
        Self {
            gain_linear: lufs_gain_linear(target_lufs, track_lufs),
            limiter: TruePeakLimiter::new(sample_rate, LIMITER_INTERNAL_CEILING),
        }
    }

    pub fn set_loudness_gain(&mut self, target_lufs: f64, track_lufs: f64) {
        self.gain_linear = lufs_gain_linear(target_lufs, track_lufs);
    }

    /// Applies EBU R128 auto-gain and true-peak limiting in-place.
    pub fn process_in_place(&mut self, stereo: &mut [f32]) {
        for s in stereo.iter_mut() {
            *s *= self.gain_linear;
        }
        self.limiter.process_in_place(stereo);
    }

    /// Crossfades two equal-length interleaved stereo overlap windows (`outgoing` -> `incoming`)
    /// using an equal-power cosine/sine curve into `out`.
    pub fn crossfade_overlap(outgoing: &[f32], incoming: &[f32], out: &mut Vec<f32>) {
        let frames = (outgoing.len().min(incoming.len())) / 2;
        if frames == 0 {
            return;
        }
        out.reserve(frames * 2);
        let denom = (frames.saturating_sub(1)).max(1) as f32;
        for f in 0..frames {
            let t = (f as f32) / denom;
            let angle = t * std::f32::consts::FRAC_PI_2;
            let g_out = angle.cos();
            let g_in = angle.sin();
            let idx = f * 2;
            out.push(outgoing[idx] * g_out + incoming[idx] * g_in);
            out.push(outgoing[idx + 1] * g_out + incoming[idx + 1] * g_in);
        }
    }
}
