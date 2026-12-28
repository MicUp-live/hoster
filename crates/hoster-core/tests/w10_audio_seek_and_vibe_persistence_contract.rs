use hoster_core::audio::mixer::{
    BusState, MixerCommand, MixerConfig, RealtimeMixer, soft_limit_sample,
};
use hoster_core::media::analysis::compute_waveform_peaks;
use hoster_core::store::{NewTrack, Store};
use tempfile::tempdir;

#[test]
fn w10_mixer_seek_command_flushes_ring_and_updates_audio_clock_lock_free() {
    let cfg = MixerConfig {
        sample_rate: 48_000,
        fade_to_stage_ms: 10,
        fade_to_vibe_ms: 10,
        ..MixerConfig::default()
    };
    let (mut mixer, mut handles) = RealtimeMixer::create(cfg, 2048);

    // Push stale frames, start stage, then issue SeekStagePtsMs(45_000).
    for _ in 0..512 {
        handles.stage_tx.push([0.5, 0.5].into()).unwrap();
    }
    handles.cmd_tx.push(MixerCommand::StartStage).unwrap();
    handles
        .cmd_tx
        .push(MixerCommand::SeekStagePtsMs(45_000))
        .unwrap();

    // Render one 256-frame block: stale frames must be flushed before rendering.
    let mut out = vec![0.0_f32; 256 * 2];
    mixer.render(&mut out, 2);

    assert_eq!(handles.clock.visual_pts_ms(), 45_000);
    assert!(matches!(
        handles.clock.state(),
        BusState::CrossfadeToStage | BusState::StageActive
    ));
    // All rendered samples should be silence since stale frames were flushed.
    assert!(out.iter().all(|&s| s.abs() < 1e-6));

    // Subsequent frames advance cleanly from 45_000ms and ramp up click-free from zero.
    for _ in 0..480 {
        handles.stage_tx.push([0.25, 0.25].into()).unwrap();
    }
    let mut out2 = vec![0.0_f32; 480 * 2];
    mixer.render(&mut out2, 2);
    assert_eq!(handles.clock.visual_pts_ms(), 45_010);
    assert!(
        out2[0].abs() < 0.05 && out2[479 * 2] > 0.20,
        "seek must ramp in smoothly from zero without a full-scale step click"
    );
}

#[test]
fn w10_stage_pause_halts_ring_consumption_pts_and_xruns_and_soft_limits_master() {
    let cfg = MixerConfig {
        sample_rate: 48_000,
        fade_to_stage_ms: 1,
        fade_to_vibe_ms: 1,
        ..MixerConfig::default()
    };
    let (mut mixer, mut handles) = RealtimeMixer::create(cfg, 4096);
    handles.cmd_tx.push(MixerCommand::StartStage).unwrap();
    for _ in 0..1000 {
        handles.stage_tx.push([0.5, 0.5].into()).unwrap();
    }
    let mut warmup = vec![0.0_f32; 500 * 2];
    mixer.render(&mut warmup, 2);
    let pts_before_pause = handles.clock.visual_pts_ms();
    assert!(pts_before_pause > 0);

    // Pause stage: after the ~10ms anti-click ramp settles, PTS and xruns must freeze.
    handles
        .cmd_tx
        .push(MixerCommand::SetStagePaused(true))
        .unwrap();
    let mut settle = vec![0.0_f32; 4800 * 2];
    mixer.render(&mut settle, 2);
    let xruns_after_settle = handles.clock.xrun_count();
    let pts_after_settle = handles.clock.visual_pts_ms();

    let mut paused_block = vec![0.0_f32; 2048 * 2];
    mixer.render(&mut paused_block, 2);
    assert_eq!(handles.clock.visual_pts_ms(), pts_after_settle);
    assert_eq!(handles.clock.xrun_count(), xruns_after_settle);
    assert!(paused_block.iter().all(|&s| s.abs() < 1e-6));

    // Master bus soft-limiter: transparent below 0.90, bounded below 0.967 under +6 dB boost.
    assert!((soft_limit_sample(0.5) - 0.5).abs() < 1e-6);
    assert!(soft_limit_sample(2.5) <= 0.967);
    assert!(soft_limit_sample(-2.5) >= -0.967);
    assert_eq!(soft_limit_sample(f32::NAN), 0.0);
}

#[test]
fn w10_waveform_peaks_track_analysis_and_vibe_cursor_persist_across_restart() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("hoster.sqlite");

    // 1. Waveform peaks sanity check (quiet first half, loud second half).
    let mut pcm = vec![0.05_f32; 1000];
    pcm.extend(vec![0.8_f32; 1000]);
    let peaks = compute_waveform_peaks(&pcm, 10);
    assert_eq!(peaks.len(), 10);
    assert!(peaks[0] <= 10);
    assert!(peaks[9] >= 75);

    // 2. Persist track analysis, vibe source cursor, and audio settings.
    let track_id = {
        let store = Store::open(&db_path).unwrap();
        let tid = store
            .upsert_track(&NewTrack {
                root_id: None,
                song_id: "trk_000000000000000000000001".to_string(),
                canonical_key: "queen:::bohemian rhapsody".to_string(),
                file_path: "/music/SC8812-04.zip".to_string(),
                format: "cdg_zip".to_string(),
                artist: "Queen".to_string(),
                title: "Bohemian Rhapsody".to_string(),
                genre: String::new(),
                disc: "SC8812-04".to_string(),
                brand: "Sound Choice".to_string(),
                mtime_ns: 1,
                file_size: 100,
            })
            .unwrap();
        store
            .update_track_analysis(tid, 354_000, -16.4, -1.2, 2_100, 349_500)
            .unwrap();
        store.save_vibe_source("/music/vibe", true, 0).unwrap();
        store.update_vibe_cursor("/music/vibe", 7).unwrap();
        store
            .set_setting("audio_routing", "\"split_four_channel\"")
            .unwrap();
        store.set_setting("vibe_intermission_db", "-9.5").unwrap();
        tid
    };

    // 3. Reopen SQLite store and verify crash-safe persistence (HC10).
    let reopened = Store::open(&db_path).unwrap();
    let track = reopened
        .list_tracks()
        .unwrap()
        .into_iter()
        .find(|t| t.id == track_id)
        .unwrap();
    assert_eq!(track.duration_ms, Some(354_000));
    assert_eq!(track.lead_in_ms, Some(2_100));
    assert_eq!(track.tail_out_ms, Some(349_500));
    assert!((track.integrated_lufs.unwrap() - (-16.4)).abs() < 1e-6);

    let vibe = reopened.load_latest_vibe_source().unwrap().unwrap();
    assert_eq!(vibe, ("/music/vibe".to_string(), true, 7));
    assert_eq!(
        reopened.get_setting("audio_routing").unwrap().as_deref(),
        Some("\"split_four_channel\"")
    );
    assert_eq!(
        reopened
            .get_setting("vibe_intermission_db")
            .unwrap()
            .as_deref(),
        Some("-9.5")
    );
}

#[test]
fn hc10_shuffled_folder_reopens_at_the_same_track_and_keeps_its_order() {
    use hoster_core::audio::vibe::VibePlaylist;

    let dir = tempfile::tempdir().unwrap();
    for n in 0..12 {
        std::fs::write(dir.path().join(format!("track-{n:02}.wav")), []).unwrap();
    }
    let mut before = VibePlaylist::from_folder(dir.path(), true);
    for _ in 0..7 {
        before.next_track();
    }
    let mut after = VibePlaylist::from_folder(dir.path(), true);
    after.set_cursor(before.cursor());
    assert_eq!(before.current_track(), after.current_track());
    for _ in 0..12 {
        assert_eq!(before.next_track(), after.next_track());
    }
}
