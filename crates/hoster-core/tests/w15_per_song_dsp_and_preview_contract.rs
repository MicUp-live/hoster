use hoster_core::audio::mixer::{MixerCommand, MixerConfig, OutputRouting, RealtimeMixer};
use hoster_core::queue::{
    QueueItemPatch, WalkupInput, add_walkup, call_to_stage, complete_item, create_offline_show,
    edit_queue_item, list_active_queue, list_history, requeue_from_history, stop_stage_item,
};
use hoster_core::store::Store;
use tempfile::tempdir;

#[test]
fn w15_per_song_dsp_persists_without_bleed_and_stop_aborts_without_false_completion() {
    let dir = tempdir().expect("tempdir");
    let db = dir.path().join("w15.sqlite");

    let (show_id, item_a_id, item_b_id) = {
        let mut store = Store::open(&db).expect("open store");
        let show = create_offline_show(&store, "Friday Night", "Stage Bar").expect("create show");
        let a = add_walkup(
            &mut store,
            show.id,
            WalkupInput {
                singer_name: "Alice".to_string(),
                track_id: None,
                song_id: "trk_aaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
                song_title: "Valerie".to_string(),
                song_artist: "Amy Winehouse".to_string(),
                key_change: -2,
                notes: "likes slower tempo".to_string(),
            },
        )
        .expect("add Alice");
        let a = edit_queue_item(
            &store,
            a.id,
            QueueItemPatch {
                tempo_ratio: Some(0.90),
                multiplex_mode: Some("left_mono".to_string()),
                ..Default::default()
            },
        )
        .expect("patch Alice DSP");
        assert_eq!(a.key_change, -2);
        assert!((a.tempo_ratio - 0.90).abs() < 1e-4);
        assert_eq!(a.multiplex_mode, "left_mono");

        let b = add_walkup(
            &mut store,
            show.id,
            WalkupInput {
                singer_name: "Bob".to_string(),
                track_id: None,
                song_id: "trk_bbbbbbbbbbbbbbbbbbbbbbbb".to_string(),
                song_title: "Africa".to_string(),
                song_artist: "Toto".to_string(),
                key_change: 1,
                notes: String::new(),
            },
        )
        .expect("add Bob");
        assert!((b.tempo_ratio - 1.0).abs() < 1e-4);
        assert_eq!(b.multiplex_mode, "stereo");

        // Call Alice, then Stop/Abort — must return to `accepted` with ZERO history entries.
        let called = call_to_stage(&mut store, show.id, a.id).expect("call Alice");
        assert_eq!(called.status, "up_next");
        let stopped = stop_stage_item(&store, show.id, a.id).expect("stop Alice");
        assert_eq!(stopped.status, "accepted");
        assert!(list_history(&store, show.id).expect("history").is_empty());

        (show.id, a.id, b.id)
    };

    // Reopen store to prove per-song tempo/multiplex survive restart (HC10).
    let mut reopened = Store::open(&db).expect("reopen store");
    let queue = list_active_queue(&reopened, show_id).expect("list active");
    assert_eq!(queue.len(), 2);
    assert_eq!(queue[0].id, item_a_id);
    assert!((queue[0].tempo_ratio - 0.90).abs() < 1e-4);
    assert_eq!(queue[0].multiplex_mode, "left_mono");
    assert_eq!(queue[1].id, item_b_id);
    assert!((queue[1].tempo_ratio - 1.0).abs() < 1e-4);
    assert_eq!(queue[1].multiplex_mode, "stereo");

    // Completing Alice and re-queuing from history carries over key, tempo, and multiplex.
    complete_item(&reopened, show_id, item_a_id, "SC8812-01", "Sound Choice").expect("complete");
    let requeued = requeue_from_history(&mut reopened, show_id, item_a_id).expect("requeue");
    assert_eq!(requeued.key_change, -2);
    assert!((requeued.tempo_ratio - 0.90).abs() < 1e-4);
    assert_eq!(requeued.multiplex_mode, "left_mono");
}

#[test]
fn w15_preview_pfl_isolation_talkover_ducking_and_stage_gain_contract() {
    // 1. 4-channel split: Stage plays on Ch 1/2 while Preview plays cleanly on Ch 3/4.
    let cfg_split = MixerConfig {
        sample_rate: 48_000,
        fade_to_stage_ms: 1,
        fade_to_vibe_ms: 1,
        vibe_intermission_db: 0.0,
        routing: OutputRouting::SplitFourChannel,
    };
    let (mut mixer, mut handles) = RealtimeMixer::create(cfg_split, 4096);
    handles.cmd_tx.push(MixerCommand::StartStage).unwrap();
    handles
        .cmd_tx
        .push(MixerCommand::SetPreviewActive(true))
        .unwrap();
    for _ in 0..4000 {
        let _ = handles.stage_tx.push([0.5, 0.5].into());
        let _ = handles.vibe_tx.push([0.2, 0.2]);
        let _ = handles.preview_tx.push([0.8, -0.8]);
    }
    let mut buf4 = vec![0.0_f32; 4000 * 4];
    mixer.render(&mut buf4, 4);
    let last = 3999 * 4;
    assert!(
        (buf4[last] - 0.5).abs() < 0.05,
        "Stage Ch 1 must remain unaffected by PFL preview"
    );
    assert!(
        (buf4[last + 2] - 0.8).abs() < 0.05 && (buf4[last + 3] + 0.8).abs() < 0.05,
        "Preview PFL must route exclusively to Ch 3/4 on split output"
    );

    // 2. Talkover (-18 dB) ducks Stage output smoothly, and Stage gain scales output.
    handles
        .cmd_tx
        .push(MixerCommand::SetTalkover(true))
        .unwrap();
    for _ in 0..4000 {
        let _ = handles.stage_tx.push([1.0, 1.0].into());
    }
    let mut duck_buf = vec![0.0_f32; 4000 * 4];
    mixer.render(&mut duck_buf, 4);
    let ducked_val = duck_buf[(3999) * 4];
    assert!(
        (ducked_val - 0.1258).abs() < 0.03,
        "Talkover must duck Stage by ~-18 dB (got {ducked_val})"
    );

    handles
        .cmd_tx
        .push(MixerCommand::SetTalkover(false))
        .unwrap();
    handles
        .cmd_tx
        .push(MixerCommand::SetStageGainDb(-6.0))
        .unwrap();
    for _ in 0..4000 {
        let _ = handles.stage_tx.push([1.0, 1.0].into());
    }
    mixer.render(&mut duck_buf, 4);
    let gained_val = duck_buf[(3999) * 4];
    assert!(
        (gained_val - 0.501).abs() < 0.04,
        "Stage gain -6 dB must scale Stage to ~0.50 (got {gained_val})"
    );

    // 3. Unified stereo: Preview plays during intermission, but NEVER bleeds over active Stage.
    let cfg_stereo = MixerConfig {
        sample_rate: 48_000,
        fade_to_stage_ms: 1,
        fade_to_vibe_ms: 1,
        vibe_intermission_db: 0.0,
        routing: OutputRouting::UnifiedStereo,
    };
    let (mut stereo, mut sh) = RealtimeMixer::create(cfg_stereo, 4096);
    sh.cmd_tx
        .push(MixerCommand::SetPreviewActive(true))
        .unwrap();
    for _ in 0..4000 {
        let _ = sh.vibe_tx.push([0.2, 0.2]);
        let _ = sh.preview_tx.push([0.9, 0.9]);
    }
    let mut buf2 = vec![0.0_f32; 4000 * 2];
    stereo.render(&mut buf2, 2);
    assert!(
        (buf2[7998] - 0.9).abs() < 0.05,
        "Preview must be audible on unified stereo during intermission"
    );

    // Once Stage starts on unified stereo, Preview must NOT bleed over Stage.
    sh.cmd_tx.push(MixerCommand::StartStage).unwrap();
    for _ in 0..4000 {
        let _ = sh.stage_tx.push([0.4, 0.4].into());
        let _ = sh.preview_tx.push([0.9, 0.9]);
    }
    let mut buf2_stage = vec![0.0_f32; 4000 * 2];
    stereo.render(&mut buf2_stage, 2);
    assert!(
        (buf2_stage[7998] - 0.4).abs() < 0.05,
        "Preview must never bleed over live Stage playback on unified stereo"
    );

    // During ExternalStageActive (YouTube/external video), Preview must also NOT bleed onto stereo PA.
    sh.cmd_tx.push(MixerCommand::StartExternalStage).unwrap();
    for _ in 0..4000 {
        let _ = sh.preview_tx.push([0.9, 0.9]);
    }
    let mut buf2_ext = vec![0.0_f32; 4000 * 2];
    stereo.render(&mut buf2_ext, 2);
    assert!(
        buf2_ext[7998].abs() < 0.02,
        "Preview must never bleed over ExternalStageActive on unified stereo"
    );
}

#[test]
fn hc07_completion_uses_the_loaded_turn_and_rendition_after_queue_edits() {
    use hoster_core::queue::get_queue_item;
    use hoster_core::stage::StagePerformance;

    let mut store = Store::open_in_memory().unwrap();
    let show = create_offline_show(&store, "Show", "Room").unwrap();
    let mut add = |singer: &str| {
        add_walkup(
            &mut store,
            show.id,
            WalkupInput {
                singer_name: singer.into(),
                song_title: "Test song".into(),
                song_artist: String::new(),
                song_id: String::new(),
                notes: String::new(),
                track_id: None,
                key_change: 0,
            },
        )
        .unwrap()
    };
    let first = add("First");
    let second = add("Second");

    call_to_stage(&mut store, show.id, first.id).unwrap();
    let played = StagePerformance::new(show.id, first.id, "DISC-01".into(), "Played Brand".into());
    call_to_stage(&mut store, show.id, second.id).unwrap();
    played.complete(&mut store).unwrap();
    assert!(played.complete(&mut store).is_err());

    let history = list_history(&store, show.id).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, first.id);
    assert_eq!(history[0].played_disc, "DISC-01");
    assert_eq!(history[0].played_brand, "Played Brand");
    assert_eq!(get_queue_item(&store, second.id).unwrap().status, "up_next");
}
