use hoster_core::audio::mixer::{BusState, MixerCommand, MixerConfig, RealtimeMixer};
use hoster_core::queue::types::{QueueItem, ShowMode, ShowRecord};
use hoster_core::stage::{
    DisplayStatus, MonitorDescriptor, StageDisplayManager, StageMediaRegistry, StageProjection,
    StageScene, StageVisualMode,
};

#[test]
fn hc04_stage_projection_and_media_token_firewall_block_all_private_fields() {
    let show = ShowRecord {
        id: 1,
        mode: ShowMode::Connected,
        cloud_event_id: Some("evt_secret_01".to_string()),
        cloud_songbook_id: Some("sb_01".to_string()),
        join_code: Some("BAR42".to_string()),
        venue_name: "The Dive".to_string(),
        name: "Friday Night".to_string(),
        status: "active".to_string(),
        rotation_mode: "round_robin".to_string(),
        queue_version: 9,
        current_round: 2,
        announcement: "2-for-1 drinks at the bar!".to_string(),
        created_at: "2026-10-16T20:00:00Z".to_string(),
        updated_at: "2026-10-16T20:05:00Z".to_string(),
    };

    let active_queue = vec![
        QueueItem {
            id: 10,
            show_id: 1,
            cloud_request_id: Some("req_1".to_string()),
            singer_name: "Alice".to_string(),
            track_id: Some(77),
            song_id: "trk_secret_id".to_string(),
            song_title: "Bohemian Rhapsody".to_string(),
            song_artist: "Queen".to_string(),
            is_write_in: false,
            video_url: String::new(),
            key_change: -2,
            tempo_ratio: 1.0,
            multiplex_mode: "stereo".to_string(),
            notes: "PRIVATE_BOOTH_NOTE_DO_NOT_LEAK".to_string(),
            decline_reason: "PRIVATE_DECLINE_REASON".to_string(),
            played_disc: "SC8812-04".to_string(),
            played_brand: "Sound Choice".to_string(),
            status: "up_next".to_string(),
            local_rank: 1,
            round: 1,
            singer_turn: 1,
            created_at: "2026-10-16T20:01:00Z".to_string(),
            updated_at: "2026-10-16T20:01:00Z".to_string(),
            performed_at: None,
        },
        QueueItem {
            id: 11,
            show_id: 1,
            cloud_request_id: Some("req_2".to_string()),
            singer_name: "Bob".to_string(),
            track_id: None,
            song_id: String::new(),
            song_title: "Africa".to_string(),
            song_artist: "Toto".to_string(),
            is_write_in: false,
            video_url: String::new(),
            key_change: 0,
            tempo_ratio: 1.0,
            multiplex_mode: "stereo".to_string(),
            notes: "mk_live_SHOULD_NEVER_LEAK".to_string(),
            decline_reason: String::new(),
            played_disc: String::new(),
            played_brand: String::new(),
            status: "accepted".to_string(),
            local_rank: 2,
            round: 1,
            singer_turn: 1,
            created_at: "2026-10-16T20:02:00Z".to_string(),
            updated_at: "2026-10-16T20:02:00Z".to_string(),
            performed_at: None,
        },
    ];

    let registry = StageMediaRegistry::new();
    let token_1 = registry.rotate_token("/mnt/private/karaoke/secret_file.mp4");
    assert_eq!(
        registry.resolve(&token_1).unwrap().to_str(),
        Some("/mnt/private/karaoke/secret_file.mp4")
    );

    // Rotating token immediately invalidates stale token (returns None -> 404).
    let token_2 = registry.rotate_token("/mnt/private/karaoke/next_track.mp4");
    assert_ne!(token_1, token_2);
    assert!(registry.resolve(&token_1).is_none());
    assert!(registry.resolve(&token_2).is_some());

    let proj = StageProjection::build(
        Some(&show),
        &active_queue,
        StageScene::Performance,
        StageVisualMode::Video {
            media_token: token_2.clone(),
        },
        12_345,
        1.05,
        true,
    );

    let json = serde_json::to_string(&proj).expect("serialize StageProjection");
    for forbidden in [
        "PRIVATE_BOOTH_NOTE_DO_NOT_LEAK",
        "PRIVATE_DECLINE_REASON",
        "mk_live_",
        "/mnt/private/karaoke",
        "kiosk_pin",
        "openkj_key",
        "singer_weights",
        "trk_secret_id",
        "notes",
        "file_path",
    ] {
        assert!(
            !json.contains(forbidden),
            "HC04 violation: StageProjection leaked private string `{forbidden}`"
        );
    }

    assert_eq!(proj.join_url.as_deref(), Some("https://micup.live/e/BAR42"));
    assert!(proj.qr_svg.as_deref().unwrap().contains("<svg"));
    assert_eq!(proj.on_stage.as_ref().unwrap().singer_name, "Alice");
    assert_eq!(proj.on_deck.len(), 1);
    assert_eq!(proj.on_deck[0].singer_name, "Bob");
    assert!(proj.is_playing);

    // Offline show must omit join URL and QR code, and queue without `up_next` must not duplicate on_stage in on_deck.
    let mut offline_show = show.clone();
    offline_show.mode = ShowMode::Offline;
    let mut idle_queue = active_queue.clone();
    idle_queue[0].status = "accepted".to_string();
    let offline_idle = StageProjection::build(
        Some(&offline_show),
        &idle_queue,
        StageScene::Idle,
        StageVisualMode::IdleBackdrop,
        0,
        1.0,
        false,
    );
    assert!(offline_idle.join_url.is_none());
    assert!(offline_idle.qr_svg.is_none());
    assert_eq!(offline_idle.on_stage.as_ref().unwrap().singer_name, "Alice");
    assert_eq!(offline_idle.on_deck.len(), 1);
    assert_eq!(offline_idle.on_deck[0].singer_name, "Bob");

    // Verify CallToStage, Lrc, and CdgCanvas scene/visual projections.
    let call_proj = StageProjection::build(
        Some(&show),
        &active_queue,
        StageScene::CallToStage,
        StageVisualMode::Lrc {
            lines: vec!["Is this the real life?".to_string()],
            active_index: Some(0),
        },
        0,
        1.0,
        false,
    );
    assert_eq!(call_proj.scene, StageScene::CallToStage);
    assert!(matches!(call_proj.visual_mode, StageVisualMode::Lrc { .. }));

    let cdg_proj = StageProjection::build(
        Some(&show),
        &active_queue,
        StageScene::Performance,
        StageVisualMode::CdgCanvas {
            width: 300,
            height: 216,
        },
        500,
        1.0,
        true,
    );
    assert!(matches!(
        cdg_proj.visual_mode,
        StageVisualMode::CdgCanvas {
            width: 300,
            height: 216
        }
    ));
}

#[test]
fn hc04_us05_hdmi_hotplug_unplug_replug_never_stalls_stage_audio() {
    let primary = MonitorDescriptor {
        id: "eDP-1:1920x1080".to_string(),
        name: "eDP-1".to_string(),
        width: 1920,
        height: 1080,
        x: 0,
        y: 0,
        is_primary: true,
    };
    let hdmi_tv = MonitorDescriptor {
        id: "HDMI-A-1:1920x1080".to_string(),
        name: "HDMI-A-1".to_string(),
        width: 1920,
        height: 1080,
        x: 1920,
        y: 0,
        is_primary: false,
    };

    let mut mgr = StageDisplayManager::new();
    let attached = mgr.reconcile_monitors(&[primary.clone(), hdmi_tv.clone()]);
    assert!(matches!(
        attached,
        DisplayStatus::Attached { monitor } if monitor.id == hdmi_tv.id
    ));

    // Start active Stage audio playback while unplugging and re-plugging HDMI mid-song.
    let (mut mixer, mut handles) = RealtimeMixer::create(
        MixerConfig {
            sample_rate: 48_000,
            fade_to_stage_ms: 20,
            fade_to_vibe_ms: 20,
            ..Default::default()
        },
        4096,
    );
    let _ = handles.cmd_tx.push(MixerCommand::StartStage);
    let mut out = vec![0.0_f32; 480 * 2];

    for tick in 0..10 {
        for _ in 0..480 {
            let _ = handles.stage_tx.push([0.2, 0.2].into());
            let _ = handles.vibe_tx.push([0.1, 0.1]);
        }
        if tick == 3 {
            // HDMI unplugged mid-song -> transitions to Detached in 1 tick, audio keeps playing!
            let st = mgr.reconcile_monitors(std::slice::from_ref(&primary));
            assert!(matches!(st, DisplayStatus::Detached { .. }));
        }
        if tick == 7 {
            // HDMI re-plugged -> auto-rebinds to HDMI-A-1 without glitching audio!
            let st = mgr.reconcile_monitors(&[primary.clone(), hdmi_tv.clone()]);
            assert!(matches!(
                st,
                DisplayStatus::Attached { monitor } if monitor.id == hdmi_tv.id
            ));
        }
        mixer.render(&mut out, 2);
    }

    assert_eq!(mixer.state(), BusState::StageActive);
    assert_eq!(handles.clock.xrun_count(), 0);

    // Clearing preferred monitor ("") returns to Auto Secondary instead of staying Detached.
    let auto_rebound = mgr.assign_monitor(String::new(), &[primary, hdmi_tv.clone()]);
    assert!(matches!(
        auto_rebound,
        DisplayStatus::Attached { monitor } if monitor.id == hdmi_tv.id
    ));
}
