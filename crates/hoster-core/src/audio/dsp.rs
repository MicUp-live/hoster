use std::collections::VecDeque;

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

/// First-order ~20 Hz stereo DC-blocking high-pass filter (`y[n] = x[n] - x[n-1] + R*y[n-1]`).
struct DcBlocker {
    r: f32,
    prev_in_l: f32,
    prev_out_l: f32,
    prev_in_r: f32,
    prev_out_r: f32,
}

impl DcBlocker {
    fn new(sample_rate: u32) -> Self {
        let sr = (sample_rate.max(1)) as f32;
        let r = (1.0 - (std::f32::consts::TAU * 20.0 / sr)).clamp(0.90, 0.9995);
        Self {
            r,
            prev_in_l: 0.0,
            prev_out_l: 0.0,
            prev_in_r: 0.0,
            prev_out_r: 0.0,
        }
    }

    fn reset(&mut self) {
        self.prev_in_l = 0.0;
        self.prev_out_l = 0.0;
        self.prev_in_r = 0.0;
        self.prev_out_r = 0.0;
    }

    fn process_in_place(&mut self, stereo: &mut [f32]) {
        let r = self.r;
        for frame in stereo.as_chunks_mut::<2>().0 {
            let xl = if frame[0].is_finite() { frame[0] } else { 0.0 };
            let xr = if frame[1].is_finite() { frame[1] } else { 0.0 };
            let mut yl = xl - self.prev_in_l + r * self.prev_out_l;
            let mut yr = xr - self.prev_in_r + r * self.prev_out_r;
            if yl.abs() < 1e-20 {
                yl = 0.0;
            }
            if yr.abs() < 1e-20 {
                yr = 0.0;
            }
            self.prev_in_l = xl;
            self.prev_out_l = yl;
            self.prev_in_r = xr;
            self.prev_out_r = yr;
            frame[0] = yl;
            frame[1] = yr;
        }
    }
}

/// Lookahead stereo brickwall true-peak limiter (`-1.0 dBTP` ceiling) with 4x
/// Catmull-Rom cubic inter-sample peak estimation and O(1) monotonic-deque peak hold (HC02).
pub struct TruePeakLimiter {
    ceiling: f32,
    delay_l: Vec<f32>,
    delay_r: Vec<f32>,
    peak_deque: VecDeque<(u64, f32)>,
    frame_counter: u64,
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
            peak_deque: VecDeque::with_capacity(lookahead_frames + 1),
            frame_counter: 0,
            write_pos: 0,
            gain: 1.0,
            release_coeff,
            hist_l: [0.0; 4],
            hist_r: [0.0; 4],
        }
    }

    #[must_use]
    pub fn lookahead_frames(&self) -> usize {
        self.delay_l.len()
    }

    pub fn reset(&mut self) {
        self.delay_l.fill(0.0);
        self.delay_r.fill(0.0);
        self.peak_deque.clear();
        self.frame_counter = 0;
        self.write_pos = 0;
        self.gain = 1.0;
        self.hist_l = [0.0; 4];
        self.hist_r = [0.0; 4];
    }

    /// Processes interleaved stereo PCM in-place.
    pub fn process_in_place(&mut self, stereo: &mut [f32]) {
        let len = self.delay_l.len();
        let len_u64 = len as u64;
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

            // Store delayed sample and update O(1) monotonic-deque window maximum.
            let out_l = self.delay_l[self.write_pos];
            let out_r = self.delay_r[self.write_pos];
            self.delay_l[self.write_pos] = in_l;
            self.delay_r[self.write_pos] = in_r;
            self.write_pos = (self.write_pos + 1) % len;

            let idx = self.frame_counter;
            self.frame_counter = self.frame_counter.wrapping_add(1);
            while let Some(&(_, back_peak)) = self.peak_deque.back() {
                if back_peak <= sample_peak {
                    self.peak_deque.pop_back();
                } else {
                    break;
                }
            }
            self.peak_deque.push_back((idx, sample_peak));
            while let Some(&(front_idx, _)) = self.peak_deque.front() {
                if idx.wrapping_sub(front_idx) >= len_u64 {
                    self.peak_deque.pop_front();
                } else {
                    break;
                }
            }
            let window_peak = self.peak_deque.front().map_or(sample_peak, |&(_, p)| p);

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
/// `Decoded PCM -> Multiplex Router -> EBU R128 Gain -> Rubber Band R3 -> DC Blocker -> Limiter`.
pub struct StageDspChain {
    multiplex: MultiplexMode,
    gain_linear: f32,
    gain_target: f32,
    gain_slew: f32,
    rubberband: RubberBandR3,
    dc_blocker: DcBlocker,
    limiter: TruePeakLimiter,
    pre_rb_buf: Vec<f32>,
}

impl StageDspChain {
    pub fn new(
        sample_rate: u32,
        target_lufs: f64,
        track_lufs: f64,
    ) -> Result<Self, RubberBandError> {
        let initial_gain = lufs_gain_linear(target_lufs, track_lufs);
        let gain_slew = 1.0 / ((sample_rate.max(1) as f32) * 0.020).max(1.0);
        Ok(Self {
            multiplex: MultiplexMode::Stereo,
            gain_linear: initial_gain,
            gain_target: initial_gain,
            gain_slew,
            rubberband: RubberBandR3::new(sample_rate)?,
            dc_blocker: DcBlocker::new(sample_rate),
            limiter: TruePeakLimiter::new(sample_rate, LIMITER_INTERNAL_CEILING),
            pre_rb_buf: Vec::with_capacity(8192),
        })
    }

    pub fn set_multiplex(&mut self, mode: MultiplexMode) {
        self.multiplex = mode;
    }

    pub fn set_loudness_gain(&mut self, target_lufs: f64, track_lufs: f64) {
        self.gain_target = lufs_gain_linear(target_lufs, track_lufs);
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

    #[must_use]
    pub fn latency_frames(&self) -> usize {
        self.rubberband.latency_frames() + self.limiter.lookahead_frames()
    }

    pub fn reset(&mut self) {
        self.gain_linear = self.gain_target;
        self.rubberband.reset();
        self.dc_blocker.reset();
        self.limiter.reset();
    }

    /// Processes interleaved stereo PCM through the full Stage DSP chain.
    pub fn process(&mut self, stereo_in: &[f32], is_final: bool, stereo_out: &mut Vec<f32>) {
        self.pre_rb_buf.clear();
        self.pre_rb_buf.reserve(stereo_in.len());

        // 1. Multiplex Router -> 2. Slewed EBU R128 Gain Offset (before Rubber Band R3)
        let slew = self.gain_slew;
        let target = self.gain_target;
        for frame in stereo_in.as_chunks::<2>().0 {
            self.gain_linear += (target - self.gain_linear) * slew;
            let g = self.gain_linear;
            let fl = if frame[0].is_finite() { frame[0] } else { 0.0 };
            let fr = if frame[1].is_finite() { frame[1] } else { 0.0 };
            let (l, r) = match self.multiplex {
                MultiplexMode::Stereo => (fl, fr),
                MultiplexMode::LeftMono => (fl, fl),
                MultiplexMode::RightMono => (fr, fr),
            };
            self.pre_rb_buf.push(l * g);
            self.pre_rb_buf.push(r * g);
        }

        // 3. Rubber Band R3 Finer Pitch/Time Stretcher
        let out_start = stereo_out.len();
        self.rubberband
            .process_interleaved(&self.pre_rb_buf, is_final, stereo_out);

        // 4. DC Blocker + True-Peak Brickwall Limiter (-1.0 dBTP)
        self.dc_blocker
            .process_in_place(&mut stereo_out[out_start..]);
        self.limiter.process_in_place(&mut stereo_out[out_start..]);
    }
}

/// Vibe Bus DSP processor: EBU R128 auto-gain + track-to-track overlap crossfader + limiter.
pub struct VibeDspChain {
    gain_linear: f32,
    gain_target: f32,
    gain_slew: f32,
    limiter: TruePeakLimiter,
}

impl VibeDspChain {
    #[must_use]
    pub fn new(sample_rate: u32, target_lufs: f64, track_lufs: f64) -> Self {
        let initial = lufs_gain_linear(target_lufs, track_lufs);
        let slew_frames = ((sample_rate.max(8_000) as f32) * 0.020).max(1.0);
        Self {
            gain_linear: initial,
            gain_target: initial,
            gain_slew: 1.0 - (-1.0 / slew_frames).exp(),
            limiter: TruePeakLimiter::new(sample_rate, LIMITER_INTERNAL_CEILING),
        }
    }

    pub fn set_loudness_gain(&mut self, target_lufs: f64, track_lufs: f64) {
        self.gain_target = lufs_gain_linear(target_lufs, track_lufs);
    }

    /// Applies slewed EBU R128 auto-gain and true-peak limiting in-place.
    pub fn process_in_place(&mut self, stereo: &mut [f32]) {
        let slew = self.gain_slew;
        let target = self.gain_target;
        for frame in stereo.as_chunks_mut::<2>().0 {
            self.gain_linear += (target - self.gain_linear) * slew;
            let g = self.gain_linear;
            frame[0] *= g;
            frame[1] *= g;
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
