use std::f32::consts::TAU;
use std::path::PathBuf;

use hoster_core::audio::dsp::{LIMITER_CEILING_LINEAR, MultiplexMode, StageDspChain, VibeDspChain};
use hoster_core::audio::mixer::{
    BusState, MixerCommand, MixerConfig, OutputRouting, RealtimeMixer,
};
use hoster_core::audio::vibe::VibePlaylist;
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
fn hc02_stage_dsp_normalizes_to_minus_14_lufs_limits_under_plus_6_st_and_routes_multiplex() {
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

    // 2. Hot track (-1 dBFS) transposed +6 semitones must stay strictly <= -1.0 dBTP
    let hot_pcm = generate_sine_stereo(sr, 3.0, 880.0, -1.0);
    let mut hot_chain = StageDspChain::new(sr, -14.0, -20.0).expect("init hot StageDspChain");
    hot_chain.set_semitones(6);

    let mut hot_out = Vec::new();
    for chunk in hot_pcm.chunks(2048) {
        hot_chain.process(chunk, false, &mut hot_out);
    }
    hot_chain.process(&[], true, &mut hot_out);

    let max_sample = hot_out.iter().fold(0.0_f32, |acc, &s| acc.max(s.abs()));
    assert!(
        max_sample <= LIMITER_CEILING_LINEAR,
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
        hot_analysis.true_peak_dbtp <= -1.0,
        "true peak {:.2} dBTP exceeded strict -1.0 dBTP ceiling",
        hot_analysis.true_peak_dbtp
    );

    // 3. Multiplex LeftMono must strip right-channel guide vocals (L == silence, R == loud -> output == silence)
    let mut mux_in = Vec::with_capacity(sr as usize * 2);
    for i in 0..(sr as usize) {
        let t = (i as f32) / (sr as f32);
        mux_in.push(0.0); // Left channel: silent
        mux_in.push(0.5 * (TAU * 1_000.0 * t).sin()); // Right channel: guide vocal
    }
    let mut mux_chain = StageDspChain::new(sr, -14.0, -14.0).expect("init mux chain");
    mux_chain.set_multiplex(MultiplexMode::LeftMono);
    let mut mux_out = Vec::new();
    for chunk in mux_in.chunks(2048) {
        mux_chain.process(chunk, false, &mut mux_out);
    }
    mux_chain.process(&[], true, &mut mux_out);
    let mux_peak = mux_out.iter().fold(0.0_f32, |acc, &s| acc.max(s.abs()));
    assert!(
        mux_peak < 1e-4,
        "LeftMono failed to strip right-channel guide vocal (peak={mux_peak})"
    );

    // 4. Rubber Band R3 tempo ratio 1.20x shortens steady-state output duration by 1/1.20
    //    (comparing 4s vs 2s cancels fixed start_delay + final STFT flush padding).
    let render_at_120 = |secs: f32| {
        let mut c = StageDspChain::new(sr, -14.0, -14.0).expect("init tempo chain");
        c.set_tempo_ratio(1.20);
        let input = generate_sine_stereo(sr, secs, 440.0, -14.0);
        let mut out = Vec::new();
        for chunk in input.chunks(2048) {
            c.process(chunk, false, &mut out);
        }
        c.process(&[], true, &mut out);
        out.len() / 2
    };
    let delta_frames = render_at_120(4.0).saturating_sub(render_at_120(2.0));
    let delta_secs = delta_frames as f64 / f64::from(sr);
    let expected_secs = 2.0 / 1.20;
    assert!(
        (delta_secs - expected_secs).abs() < 0.025,
        "tempo 1.20x steady-state delta {delta_secs:.3}s diverged from expected {expected_secs:.3}s"
    );
}

#[test]
fn hc02_dual_bus_envelope_monotonicity_decode_recovery_vibe_bus_and_6min_av_sync() {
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
        for _ in 0..480 {
            let _ = handles.stage_tx.push([0.1, 0.1].into());
        }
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
        for _ in 0..blocks_10ms {
            for _ in 0..480 {
                let _ = handles
                    .stage_tx
                    .push(hoster_core::audio::mixer::StagePcmFrame::new(
                        [0.05, 0.05],
                        tempo,
                    ));
            }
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

    // Vibe Bus playlist shuffle/sequential + overlap crossfader & limiter verification
    let tracks: Vec<PathBuf> = (0..5)
        .map(|i| PathBuf::from(format!("/vibe/filler_{i}.mp3")))
        .collect();
    let mut pl = VibePlaylist::from_tracks(tracks.clone(), false, 42);
    assert_eq!(pl.current_track(), Some(tracks[0].as_path()));
    assert_eq!(pl.next_track(), Some(tracks[1].as_path()));
    assert_eq!(pl.prev_track(), Some(tracks[0].as_path()));
    pl.set_shuffle(true);
    assert_eq!(pl.len(), 5);

    let mut vibe_dsp = VibeDspChain::new(sr, -14.0, -24.0);
    let mut crossfaded = Vec::new();
    let outgoing = vec![0.4_f32; 512];
    let incoming = vec![0.4_f32; 512];
    VibeDspChain::crossfade_overlap(&outgoing, &incoming, &mut crossfaded);
    vibe_dsp.process_in_place(&mut crossfaded);
    assert_eq!(crossfaded.len(), 512);
    assert!(
        crossfaded
            .iter()
            .all(|&s| s.abs() <= LIMITER_CEILING_LINEAR)
    );
}

#[test]
fn hc02_live_tempo_change_keeps_buffered_frames_on_their_own_source_clock() {
    use hoster_core::audio::mixer::StagePcmFrame;

    let (mut mixer, mut handles) = RealtimeMixer::create(MixerConfig::default(), 24_000);
    handles.cmd_tx.push(MixerCommand::StartStage).unwrap();
    for tempo in [0.8, 1.2] {
        for _ in 0..12_000 {
            handles
                .stage_tx
                .push(StagePcmFrame::new([0.1, 0.1], tempo))
                .unwrap();
        }
    }

    let mut buf = vec![0.0; 24_000];
    mixer.render(&mut buf, 2);
    assert!(handles.clock.visual_pts_ms().abs_diff(200) <= 1);
    assert_eq!(handles.clock.tempo_ratio(), 0.8);
    mixer.render(&mut buf, 2);
    assert!(handles.clock.visual_pts_ms().abs_diff(500) <= 1);
    assert_eq!(handles.clock.tempo_ratio(), 1.2);
}
