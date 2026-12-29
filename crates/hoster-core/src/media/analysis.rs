use ebur128::{EbuR128, Mode};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::media::decoder::DecodedAudio;
use crate::profile::TransitionTimings;

#[derive(Debug, Error)]
pub enum AnalysisError {
    #[error("ebur128 error: {0}")]
    EbuR128(String),
    #[error("unsupported channel count {0} (expected stereo)")]
    UnsupportedChannels(u16),
    #[error("invalid sample rate {0}")]
    InvalidSampleRate(u32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnalysisConfig {
    pub silence_threshold_dbfs: f32,
    pub lead_in_preroll_ms: u64,
    pub tail_out_hold_ms: u64,
    pub first_lyric_ms: Option<u64>,
    pub last_lyric_ms: Option<u64>,
}

impl AnalysisConfig {
    pub fn from_transitions(
        t: &TransitionTimings,
        first_lyric_ms: Option<u64>,
        last_lyric_ms: Option<u64>,
    ) -> Self {
        Self {
            silence_threshold_dbfs: t.silence_threshold_dbfs,
            lead_in_preroll_ms: u64::from(t.lead_in_preroll_ms),
            tail_out_hold_ms: u64::from(t.tail_out_hold_ms),
            first_lyric_ms,
            last_lyric_ms,
        }
    }
}

impl Default for AnalysisConfig {
    fn default() -> Self {
        Self {
            silence_threshold_dbfs: -45.0,
            lead_in_preroll_ms: 150,
            tail_out_hold_ms: 1_500,
            first_lyric_ms: None,
            last_lyric_ms: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AudioAnalysis {
    pub duration_ms: u64,
    pub integrated_lufs: f64,
    pub true_peak_dbtp: f64,
    pub lead_in_ms: u64,
    pub tail_out_ms: u64,
}

/// Computes EBU R128 integrated loudness, true peak, and CD+G/LRC-aware
/// leading/trailing silence trim boundaries (HC03).
pub fn analyze_pcm(
    audio: &DecodedAudio,
    cfg: &AnalysisConfig,
) -> Result<AudioAnalysis, AnalysisError> {
    if audio.channels != 2 {
        return Err(AnalysisError::UnsupportedChannels(audio.channels));
    }
    if audio.sample_rate == 0 {
        return Err(AnalysisError::InvalidSampleRate(audio.sample_rate));
    }

    let aligned_len = audio.samples.len() & !1;
    let aligned_samples = &audio.samples[..aligned_len];
    let duration_ms = audio.duration_ms();
    if aligned_samples.is_empty() {
        return Ok(AudioAnalysis {
            duration_ms: 0,
            integrated_lufs: -70.0,
            true_peak_dbtp: -120.0,
            lead_in_ms: 0,
            tail_out_ms: 0,
        });
    }

    let mut meter = EbuR128::new(2, audio.sample_rate, Mode::I | Mode::TRUE_PEAK)
        .map_err(|e| AnalysisError::EbuR128(format!("{e:?}")))?;
    meter
        .add_frames_f32(aligned_samples)
        .map_err(|e| AnalysisError::EbuR128(format!("{e:?}")))?;

    let raw_lufs = meter
        .loudness_global()
        .map_err(|e| AnalysisError::EbuR128(format!("{e:?}")))?;
    let integrated_lufs = if raw_lufs.is_finite() {
        raw_lufs
    } else {
        -70.0
    };

    let peak_l = meter.true_peak(0).unwrap_or(0.0);
    let peak_r = meter.true_peak(1).unwrap_or(0.0);
    let max_peak = peak_l.max(peak_r);
    let true_peak_dbtp = if max_peak > 1e-6 {
        20.0 * max_peak.log10()
    } else {
        -120.0
    };

    let threshold_linear = 10.0_f32.powf(cfg.silence_threshold_dbfs / 20.0);
    let window_frames = ((audio.sample_rate as usize) / 100).max(1); // 10ms analysis windows
    let total_frames = audio.frame_count();
    let num_windows = total_frames.div_ceil(window_frames);

    let mut first_audible_ms: Option<u64> = None;
    let mut last_audible_end_ms: u64 = 0;

    // Use 10ms window RMS so isolated single-sample clicks/pops do not defeat silence trimming.
    for w in 0..num_windows {
        let start_frame = w * window_frames;
        let end_frame = (start_frame + window_frames).min(total_frames);
        let slice = &audio.samples[start_frame * 2..end_frame * 2];
        if slice.is_empty() {
            continue;
        }
        let mut sum_sq = 0.0_f64;
        for &s in slice {
            if s.is_finite() {
                let sf = f64::from(s);
                sum_sq += sf * sf;
            }
        }
        let rms = (sum_sq / (slice.len() as f64)).sqrt() as f32;
        if rms >= threshold_linear {
            let start_ms = ((start_frame as u64) * 1_000) / u64::from(audio.sample_rate);
            let end_ms = ((end_frame as u64) * 1_000) / u64::from(audio.sample_rate);
            if first_audible_ms.is_none() {
                first_audible_ms = Some(start_ms);
            }
            last_audible_end_ms = end_ms;
        }
    }

    let mut lead_in_ms = first_audible_ms
        .unwrap_or(0)
        .saturating_sub(cfg.lead_in_preroll_ms);
    if let Some(first_lyric) = cfg.first_lyric_ms {
        lead_in_ms = lead_in_ms.min(first_lyric);
    }

    // Trailing silence auto-finish triggers only after BOTH audio falls below threshold
    // for tail_out_hold_ms AND no further CD+G/LRC lyric events remain (HC03).
    let lyric_gate_ms = cfg.last_lyric_ms.unwrap_or(0);
    let content_end_ms = last_audible_end_ms.max(lyric_gate_ms);
    let tail_out_ms = content_end_ms
        .saturating_add(cfg.tail_out_hold_ms)
        .min(duration_ms);

    Ok(AudioAnalysis {
        duration_ms,
        integrated_lufs,
        true_peak_dbtp,
        lead_in_ms,
        tail_out_ms,
    })
}

/// Downsamples interleaved stereo PCM into `buckets` peak-amplitude bars (`0..=100`)
/// for lightweight Booth waveform rendering.
#[must_use]
pub fn compute_waveform_peaks(stereo_samples: &[f32], buckets: usize) -> Vec<u8> {
    if buckets == 0 || stereo_samples.len() < 2 {
        return Vec::new();
    }
    let total_frames = stereo_samples.len() / 2;
    let mut peaks = Vec::with_capacity(buckets);
    for b in 0..buckets {
        let start_f = (b * total_frames) / buckets;
        let end_f = (((b + 1) * total_frames) / buckets)
            .max(start_f + 1)
            .min(total_frames);
        let mut max_abs = 0.0_f32;
        for f in start_f..end_f {
            let l = stereo_samples[f * 2].abs();
            let r = stereo_samples[f * 2 + 1].abs();
            let v = l.max(r);
            if v > max_abs {
                max_abs = v;
            }
        }
        let pct = (max_abs.min(1.0) * 100.0).round() as u8;
        peaks.push(pct);
    }
    peaks
}
