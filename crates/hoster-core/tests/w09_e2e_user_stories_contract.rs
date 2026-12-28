use std::fs;
use std::time::Instant;

use hoster_core::audio::dsp::{MultiplexMode, StageDspChain};
use hoster_core::audio::mixer::{BusState, MixerCommand, MixerConfig, RealtimeMixer};
use hoster_core::control::BoothActionDispatcher;
use hoster_core::library::scanner::scan_root;
use hoster_core::library::search::SearchIndex;
use hoster_core::profile::{BoothAction, CustomizationProfile};
use hoster_core::queue::types::WalkupInput;
use hoster_core::queue::{
    add_walkup, call_to_stage, complete_item, create_offline_show, defer_three, list_active_queue,
    recover_session, requeue_from_history, update_show_announcement,
};
use hoster_core::stage::{
    DisplayStatus, MonitorDescriptor, StageDisplayManager, StageMediaRegistry, StageProjection,
    StageScene, StageVisualMode,
};
use hoster_core::store::Store;

/// End-to-end launch contract covering US01–US05 & US10 (Offline full night,
/// library scan -> <50ms search -> DSP + dual-bus mixer -> Stage TV firewall +
/// HDMI hot-plug -> crash recovery -> keyboard & MIDI action dispatch).
#[test]
fn w09_e2e_offline_night_stage_firewall_dsp_and_control_dispatch() {
    let dir = tempfile::tempdir().expect("tempdir");
    let lib_dir = dir.path().join("karaoke");
    fs::create_dir_all(&lib_dir).unwrap();

    // US01: Populate duplicate brand renditions and scan library root.
    fs::write(
        lib_dir.join("SC8812-04 - Queen - Bohemian Rhapsody.mp4"),
        b"fake-mp4-sc",
    )
    .unwrap();
    fs::write(
        lib_dir.join("SF102-01 - Queen - Bohemian Rhapsody.mp4"),
        b"fake-mp4-sf",
    )
    .unwrap();
    fs::write(
        lib_dir.join("KV010-02 - Toto - Africa.mp4"),
        b"fake-mp4-toto",
    )
    .unwrap();

    let db_path = dir.path().join("hoster.sqlite");
    let mut store = Store::open(&db_path).expect("open WAL store");
    let report = scan_root(&mut store, &lib_dir).expect("scan library root");
    assert_eq!(report.indexed, 3);

    store
        .set_brand_preferences(&["Sound Choice".to_string(), "Sunfly".to_string()])
        .unwrap();
    let tracks = store.list_tracks().unwrap();
    let brands = store.list_brand_preferences().unwrap();
    let index = SearchIndex::build(tracks, &brands);

    let t0 = Instant::now();
    let hits = index.search("bohem", 20);
    assert!(t0.elapsed().as_millis() < 50, "search must be <50ms");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].renditions.len(), 2);
    assert_eq!(hits[0].renditions[0].brand, "Sound Choice");
    let preferred = &hits[0].renditions[0];

    // US02: Launch Offline Show, queue walk-ups, defer, call to stage.
    let show = create_offline_show(&store, "Saturday Dive Bar", "The Anchor").unwrap();
    let show = update_show_announcement(&store, show.id, "Last call at 1:30 AM").unwrap();

    let alice = add_walkup(
        &mut store,
        show.id,
        WalkupInput {
            singer_name: "Alice".to_string(),
            track_id: Some(preferred.id),
            song_id: preferred.song_id.clone(),
            song_title: hits[0].title.clone(),
            song_artist: hits[0].artist.clone(),
            key_change: -2,
            notes: "VIP_PRIVATE_BOOTH_NOTE".to_string(),
        },
    )
    .unwrap();
    let bob = add_walkup(
        &mut store,
        show.id,
        WalkupInput {
            singer_name: "Bob".to_string(),
            track_id: None,
            song_id: String::new(),
            song_title: "Africa".to_string(),
            song_artist: "Toto".to_string(),
            key_change: 0,
            notes: String::new(),
        },
    )
    .unwrap();

    let deferred = defer_three(&mut store, show.id, alice.id).unwrap();
    assert_eq!(deferred[0].id, bob.id);
    assert_eq!(deferred[1].id, alice.id);

    let called = call_to_stage(&mut store, show.id, alice.id).unwrap();
    assert_eq!(called.status, "up_next");

    // US05 + HC04: Stage Display projection must omit QR (offline) & private booth notes.
    let registry = StageMediaRegistry::new();
    let media_token = registry.rotate_token(&preferred.file_path);
    let active_q = list_active_queue(&store, show.id).unwrap();
    let projection = StageProjection::build(
        Some(&show),
        &active_q,
        StageScene::Performance,
        StageVisualMode::Video { media_token },
        4_000,
        1.0,
        true,
    );
    let proj_json = serde_json::to_string(&projection).unwrap();
    assert!(!proj_json.contains("VIP_PRIVATE_BOOTH_NOTE"));
    assert!(!proj_json.contains(&preferred.file_path));
    assert!(projection.qr_svg.is_none());
    assert_eq!(projection.on_stage.as_ref().unwrap().singer_name, "Alice");
    assert_eq!(projection.on_deck[0].singer_name, "Bob");

    // US03 + US04 + HC02: Run real-time Rubber Band DSP (-2 st) + dual-bus mixer + HDMI unplug.
    let mut dsp = StageDspChain::new(48_000, -14.0, -14.0).expect("create Rubber Band DSP");
    dsp.set_semitones(-2);
    dsp.set_multiplex(MultiplexMode::LeftMono);
    let stereo_in = vec![0.25_f32; 480 * 2];
    let mut stereo_out = Vec::new();
    dsp.process(&stereo_in, true, &mut stereo_out);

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

    let mut display_mgr = StageDisplayManager::new();
    let primary = MonitorDescriptor {
        id: "eDP-1:1920x1080".into(),
        name: "eDP-1".into(),
        width: 1920,
        height: 1080,
        x: 0,
        y: 0,
        is_primary: true,
    };
    let hdmi = MonitorDescriptor {
        id: "HDMI-1:1920x1080".into(),
        name: "HDMI-1".into(),
        width: 1920,
        height: 1080,
        x: 1920,
        y: 0,
        is_primary: false,
    };
    assert!(matches!(
        display_mgr.reconcile_monitors(&[primary.clone(), hdmi.clone()]),
        DisplayStatus::Attached { .. }
    ));

    let mut render_buf = vec![0.0_f32; 480 * 2];
    for tick in 0..3 {
        for _ in 0..480 {
            let _ = handles.stage_tx.push([0.2, 0.2].into());
            let _ = handles.vibe_tx.push([0.1, 0.1]);
        }
        if tick == 1 {
            assert!(matches!(
                display_mgr.reconcile_monitors(std::slice::from_ref(&primary)),
                DisplayStatus::Detached { .. }
            ));
        }
        mixer.render(&mut render_buf, 2);
    }
    assert_eq!(mixer.state(), BusState::StageActive);
    assert_eq!(handles.clock.xrun_count(), 0);

    // Complete Alice's performance, verify disc/brand stamp, re-queue with remembered -2 key.
    let done = complete_item(&store, show.id, alice.id, &preferred.disc, &preferred.brand).unwrap();
    assert_eq!(done.played_brand, "Sound Choice");
    assert_eq!(done.played_disc, "SC8812-04");

    let requeued = requeue_from_history(&mut store, show.id, done.id).unwrap();
    assert_eq!(requeued.key_change, -2);

    // HC10: Reopen SQLite after simulated crash and verify session recovery.
    drop(store);
    let reopened = Store::open(&db_path).expect("reopen store");
    let recovered = recover_session(&reopened).expect("recover session");
    assert_eq!(recovered.active_show.unwrap().id, show.id);
    assert_eq!(recovered.active_queue.len(), 2);
    assert_eq!(recovered.history.len(), 1);

    // US10 + HC09: Unified keyboard & USB MIDI action dispatch from CustomizationProfile.
    let profile = CustomizationProfile::default_dark_sticker();
    assert!(profile.validate().is_ok());
    let dispatcher = BoothActionDispatcher::from_bindings(&profile.bindings);
    assert_eq!(
        dispatcher.resolve_keyboard("shift+ctrl+s"),
        Some(BoothAction::VibeSkipTrack)
    );
    assert_eq!(
        dispatcher.resolve_keyboard("/"),
        Some(BoothAction::FocusSearch)
    );
    // MIDI NoteOn ch 0 note 36 vel 100 -> CallOrStartSinger; vel 0 (NoteOff) -> None
    assert_eq!(
        dispatcher.resolve_midi_bytes(&[0x90, 36, 100]),
        Some(BoothAction::CallOrStartSinger)
    );
    assert_eq!(dispatcher.resolve_midi_bytes(&[0x90, 36, 0]), None);
}
