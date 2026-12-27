use std::f32::consts::TAU;

use hoster_core::media::analysis::{AnalysisConfig, analyze_pcm};
use hoster_core::media::decoder::decode_audio_bytes;

/// Encodes stereo 16-bit PCM WAV bytes in memory for lossless Symphonia decode verification.
fn build_stereo_wav(sample_rate: u32, stereo_samples: &[f32]) -> Vec<u8> {
    let data_bytes = (stereo_samples.len() * 2) as u32;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&2u16.to_le_bytes()); // stereo
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&(sample_rate * 4).to_le_bytes()); // byte rate
    buf.extend_from_slice(&4u16.to_le_bytes()); // block align
    buf.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in stereo_samples {
        let clamped = s.clamp(-1.0, 1.0);
        let pcm = (clamped * 32767.0).round() as i16;
        buf.extend_from_slice(&pcm.to_le_bytes());
    }
    buf
}

#[test]
fn hc03_ebur128_loudness_and_cdg_aware_silence_boundaries() {
    let sr = 48_000u32;
    let lead_frames = (sr * 2) as usize; // 2.0s leading silence
    let tone_frames = (sr * 4) as usize; // 4.0s of 1kHz sine at -18 dBFS peak
    let tail_frames = (sr * 3) as usize; // 3.0s trailing silence

    let amp = 10.0_f32.powf(-18.0 / 20.0);
    let mut pcm = Vec::with_capacity((lead_frames + tone_frames + tail_frames) * 2);
    pcm.resize(lead_frames * 2, 0.0);
    for i in 0..tone_frames {
        let t = (i as f32) / (sr as f32);
        let sample = amp * (TAU * 1_000.0 * t).sin();
        pcm.push(sample);
        pcm.push(sample);
    }
    pcm.resize((lead_frames + tone_frames + tail_frames) * 2, 0.0);

    let wav_bytes = build_stereo_wav(sr, &pcm);
    let decoded = decode_audio_bytes(wav_bytes, Some("wav")).expect("decode wav via symphonia");
    assert_eq!(decoded.sample_rate, sr);
    assert_eq!(decoded.channels, 2);
    assert_eq!(decoded.duration_ms(), 9_000);

    // 1. Without lyric constraints: skips 2s intro (with 150ms preroll -> ~1850ms),
    //    finishes 1.5s after 6s audio end -> ~7500ms.
    let raw = analyze_pcm(&decoded, &AnalysisConfig::default()).expect("analyze pcm");
    assert!(
        (raw.true_peak_dbtp - (-18.0)).abs() < 0.3,
        "true peak {} dBTP outside -18.0 ± 0.3",
        raw.true_peak_dbtp
    );
    // Stereo 1kHz sine at -18 dBFS peak has RMS = -21 dBFS per channel,
    // summed across 2 channels in ITU-R BS.1770 -> ~ -18.7 LUFS.
    assert!(
        (raw.integrated_lufs - (-18.7)).abs() < 1.0,
        "integrated loudness {} LUFS outside expected range",
        raw.integrated_lufs
    );
    assert!(
        (1_830..=1_870).contains(&raw.lead_in_ms),
        "lead_in_ms {} expected ~1850ms",
        raw.lead_in_ms
    );
    assert!(
        (7_480..=7_520).contains(&raw.tail_out_ms),
        "tail_out_ms {} expected ~7500ms",
        raw.tail_out_ms
    );

    // 2. With CD+G/LRC lyric boundaries: lead_in capped before first_lyric_ms (1200ms)
    //    and tail_out gated after last_lyric_ms (8200ms -> clamped to 9000ms duration).
    let gated = analyze_pcm(
        &decoded,
        &AnalysisConfig {
            first_lyric_ms: Some(1_200),
            last_lyric_ms: Some(8_200),
            ..Default::default()
        },
    )
    .expect("analyze gated pcm");
    assert_eq!(gated.lead_in_ms, 1_200);
    assert_eq!(gated.tail_out_ms, 9_000);
}

#[test]
fn hc03_rms_silence_detection_ignores_single_sample_impulse_click() {
    let sr = 48_000u32;
    let lead_frames = (sr * 2) as usize;
    let tone_frames = (sr * 2) as usize;
    let amp = 10.0_f32.powf(-18.0 / 20.0);
    let mut pcm = vec![0.0_f32; (lead_frames + tone_frames) * 2];
    // Inject a single-sample -20 dBFS click at 0.5s inside the 2s silent intro.
    pcm[(sr as usize / 2) * 2] = 0.1;
    for i in 0..tone_frames {
        let t = (i as f32) / (sr as f32);
        let sample = amp * (TAU * 1_000.0 * t).sin();
        pcm[(lead_frames + i) * 2] = sample;
        pcm[(lead_frames + i) * 2 + 1] = sample;
    }
    let decoded = hoster_core::media::decoder::DecodedAudio {
        sample_rate: sr,
        channels: 2,
        samples: pcm,
    };
    let res = analyze_pcm(&decoded, &AnalysisConfig::default()).expect("analyze");
    assert!(
        (1_830..=1_870).contains(&res.lead_in_ms),
        "single-sample click must not defeat RMS silence trimming (got {}ms)",
        res.lead_in_ms
    );
}
