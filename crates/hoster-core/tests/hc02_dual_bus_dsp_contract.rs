use std::f32::consts::TAU;

use hoster_core::audio::dsp::{LIMITER_CEILING_LINEAR, MultiplexMode, StageDspChain};
use hoster_core::audio::mixer::{
    BusState, MixerCommand, MixerConfig, OutputRouting, RealtimeMixer,
};
use hoster_core::media::analysis::{AnalysisConfig, analyze_pcm};
use hoster_core::media::decoder::DecodedAudio;

fn generate_sine_stereo(sample_rate: u32, seconds: f32, freq_hz: f32, peak_dbfs: f32) -> Vec<f32> {
    let frames = (sample_rate as f32 * seconds) as usize;
    let amp = 10.0_f32.powf(peak_dbfs / 20.0);
    let mut pcm = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = (i as f32) / (sample_rate as f32);
        let s = amp * (TAU * freq_hz * t).sin();
        pcm.push(s);
        pcm.push(s);
    }
    pcm
}

#[test]
fn hc02_stage_dsp_normalizes_to_minus_14_lufs_and_limits_under_plus_6_semitones() {
    let sr = 48_000u32;

    // 1. Quiet track (~ -24 LUFS) normalized to -14.0 ± 0.5 LUFS
    let quiet_pcm = generate_sine_stereo(sr, 4.0, 440.0, -24.0);
    let quiet_analysis = analyze_pcm(
        &DecodedAudio {
            sample_rate: sr,
            channels: 2,
            samples: quiet_pcm.clone(),
        },
        &AnalysisConfig::default(),
    )
    .expect("analyze quiet track");

    let mut chain =
        StageDspChain::new(sr, -14.0, quiet_analysis.integrated_lufs).expect("init StageDspChain");
    assert_eq!(
        chain.rubberband().engine_version(),
        3,
        "must use Rubber Band R3"
    );

    let mut rendered = Vec::new();
    for chunk in quiet_pcm.chunks(2048) {
        chain.process(chunk, false, &mut rendered);
    }
    chain.process(&[], true, &mut rendered);

    let out_analysis = analyze_pcm(
        &DecodedAudio {
            sample_rate: sr,
            channels: 2,
            samples: rendered,
        },
        &AnalysisConfig::default(),
    )
    .expect("analyze normalized output");

    assert!(
        (out_analysis.integrated_lufs - (-14.0)).abs() <= 0.5,
        "normalized loudness {:.2} LUFS outside -14.0 ± 0.5 LUFS",
        out_analysis.integrated_lufs
    );

    // 2. Hot track (-1 dBFS) transposed +6 semitones must stay <= -1.0 dBTP
    let hot_pcm = generate_sine_stereo(sr, 3.0, 880.0, -1.0);
    let mut hot_chain = StageDspChain::new(sr, -14.0, -20.0).expect("init hot StageDspChain");
    hot_chain.set_semitones(6);
    hot_chain.set_multiplex(MultiplexMode::LeftMono);

    let mut hot_out = Vec::new();
    for chunk in hot_pcm.chunks(2048) {
        hot_chain.process(chunk, false, &mut hot_out);
    }
    hot_chain.process(&[], true, &mut hot_out);

    let max_sample = hot_out.iter().fold(0.0_f32, |acc, &s| acc.max(s.abs()));
    assert!(
        max_sample <= LIMITER_CEILING_LINEAR + 1e-5,
        "peak {max_sample} exceeded -1.0 dBTP ceiling ({LIMITER_CEILING_LINEAR})"
    );

    let hot_analysis = analyze_pcm(
        &DecodedAudio {
            sample_rate: sr,
            channels: 2,
            samples: hot_out,
        },
        &AnalysisConfig::default(),
    )
    .expect("analyze hot output");
    assert!(
        hot_analysis.true_peak_dbtp <= -0.95,
        "true peak {:.2} dBTP exceeded -1.0 dBTP ceiling",
        hot_analysis.true_peak_dbtp
    );
}

#[test]
fn hc02_dual_bus_envelope_monotonicity_decode_recovery_and_6min_av_sync() {
    let sr = 48_000u32;
    let cfg = MixerConfig {
        sample_rate: sr,
        fade_to_stage_ms: 100,
        fade_to_vibe_ms: 100,
        vibe_intermission_db: -6.0,
        routing: OutputRouting::UnifiedStereo,
    };
    let (mut mixer, mut handles) = RealtimeMixer::create(cfg, 8192);
    let mut out = vec![0.0_f32; 480 * 2]; // 10ms blocks

    // IdleVibe -> CallToStage keeps Vibe Bus playing
    let _ = handles.cmd_tx.push(MixerCommand::CallToStage);
    mixer.render(&mut out, 2);
    assert_eq!(mixer.state(), BusState::CallToStage);
    let (s0, v0) = mixer.envelopes();
    assert_eq!(s0, 0.0);
    assert!(v0 > 0.45);

    // StartStage: Stage envelope rises monotonically, Vibe falls monotonically
    let _ = handles.cmd_tx.push(MixerCommand::StartStage);
    let mut prev_stage = s0;
    let mut prev_vibe = v0;
    for _ in 0..12 {
        mixer.render(&mut out, 2);
        let (s, v) = mixer.envelopes();
        assert!(
            s >= prev_stage - 1e-6,
            "stage env not monotonic: {s} < {prev_stage}"
        );
        assert!(
            v <= prev_vibe + 1e-6,
            "vibe env not monotonic: {v} > {prev_vibe}"
        );
        prev_stage = s;
        prev_vibe = v;
    }
    assert_eq!(mixer.state(), BusState::StageActive);
    assert!((prev_stage - 1.0).abs() < 1e-5);
    assert!(prev_vibe.abs() < 1e-5);

    // 6-minute (360s) continuous run with tempo sweeps (0.80 -> 1.20 -> 1.00):
    // verify |expected_visual_pts - actual_visual_pts| <= 25ms
    let _ = handles.cmd_tx.push(MixerCommand::ResetStageClock);
    mixer.render(&mut [], 2);

    let mut expected_visual_ms = 0.0_f64;
    let phases: &[(f32, usize)] = &[
        (0.80, 12_000), // 120s at 0.80x
        (1.20, 12_000), // 120s at 1.20x
        (1.00, 12_000), // 120s at 1.00x
    ];
    for &(tempo, blocks_10ms) in phases {
        let _ = handles.cmd_tx.push(MixerCommand::SetTempoRatio(tempo));
        for _ in 0..blocks_10ms {
            mixer.render(&mut out, 2);
            expected_visual_ms += 10.0 * f64::from(tempo);
        }
    }
    let actual_visual_ms = handles.clock.visual_pts_ms() as f64;
    let drift_ms = (actual_visual_ms - expected_visual_ms).abs();
    assert!(
        drift_ms <= 25.0,
        "6-minute A/V PTS drift {drift_ms:.3}ms exceeded 25ms budget"
    );

    // StageDecodeError must automatically crossfade back to Vibe Bus (never dead air)
    let _ = handles.cmd_tx.push(MixerCommand::StageDecodeError);
    let mut prev_s = 1.0_f32;
    let mut prev_v = 0.0_f32;
    for _ in 0..12 {
        mixer.render(&mut out, 2);
        let (s, v) = mixer.envelopes();
        assert!(s <= prev_s + 1e-6);
        assert!(v >= prev_v - 1e-6);
        prev_s = s;
        prev_v = v;
    }
    assert_eq!(mixer.state(), BusState::IdleVibe);
    assert!(prev_s.abs() < 1e-5);
    assert!(prev_v > 0.45);
}
