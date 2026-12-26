use std::time::Instant;

use hoster_core::queue::{
    QueueError, QueueItemPatch, ShowMode, WalkupInput, add_walkup, call_to_stage, complete_item,
    create_offline_show, defer_three, edit_queue_item, list_active_queue, list_history,
    recover_session, remove_queue_item, reorder_active_queue, requeue_from_history,
    set_show_status,
};
use hoster_core::store::{NewTrack, Store};
use rusqlite::params;
use tempfile::tempdir;

#[test]
fn us02_hc05_offline_show_manual_fifo_reorder_defer_and_history_requeue() {
    let mut store = Store::open_in_memory().expect("open store");

    // 1. Air-gapped offline show lifecycle (strictly manual rotation_mode, zero network)
    let show = create_offline_show(&store, "Friday Night Bar Karaoke", "Dive Bar")
        .expect("create offline show");
    assert_eq!(show.mode, ShowMode::Offline);
    assert_eq!(show.rotation_mode, "manual");
    assert_eq!(show.status, "active");

    let paused = set_show_status(&store, show.id, "paused").expect("pause show");
    assert_eq!(paused.status, "paused");
    let resumed = set_show_status(&store, show.id, "active").expect("resume show");
    assert_eq!(resumed.status, "active");

    // 2. Real track_id FK + chronological FIFO walk-up additions (including key clamping & repeat singer)
    let root_id = store.upsert_library_root("/karaoke").expect("root");
    let track_a = store
        .upsert_track(&NewTrack {
            root_id: Some(root_id),
            song_id: "trk_a".to_string(),
            canonical_key: "queen:::bohemian rhapsody".to_string(),
            file_path: "/karaoke/SC8812-04 - Queen - Bohemian Rhapsody.zip".to_string(),
            format: "cdg_zip".to_string(),
            artist: "Queen".to_string(),
            title: "Bohemian Rhapsody".to_string(),
            genre: "Rock".to_string(),
            disc: "SC8812-04".to_string(),
            brand: "Sound Choice".to_string(),
            mtime_ns: 1,
            file_size: 100,
        })
        .expect("insert track_a");
    let track_b = store
        .upsert_track(&NewTrack {
            root_id: Some(root_id),
            song_id: "trk_b".to_string(),
            canonical_key: "queen:::bohemian rhapsody".to_string(),
            file_path: "/karaoke/SF120-01 - Queen - Bohemian Rhapsody.zip".to_string(),
            format: "cdg_zip".to_string(),
            artist: "Queen".to_string(),
            title: "Bohemian Rhapsody".to_string(),
            genre: "Rock".to_string(),
            disc: "SF120-01".to_string(),
            brand: "Sunfly".to_string(),
            mtime_ns: 1,
            file_size: 100,
        })
        .expect("insert track_b");

    let mut ids = Vec::new();
    for (idx, (singer, title, key)) in [
        ("Alice", "Bohemian Rhapsody", -12), // clamps to -6
        ("Alice", "Don't Stop Me Now", 1),
        ("Bob", "Africa", 0),
        ("Carol", "Dreams", 3),
        ("Dave", "Mr. Brightside", -1),
    ]
    .into_iter()
    .enumerate()
    {
        let item = add_walkup(
            &mut store,
            show.id,
            WalkupInput {
                singer_name: singer.to_string(),
                track_id: if idx == 0 { Some(track_a) } else { None },
                song_id: if idx == 0 {
                    "trk_a".to_string()
                } else {
                    String::new()
                },
                song_title: title.to_string(),
                song_artist: "Artist".to_string(),
                key_change: key,
                notes: "booth note".to_string(),
            },
        )
        .expect("add walkup");
        if idx == 0 {
            assert_eq!(item.key_change, -6);
            assert_eq!(item.track_id, Some(track_a));
        }
        ids.push(item.id);
    }

    let queue = list_active_queue(&store, show.id).expect("list active");
    let names: Vec<&str> = queue.iter().map(|q| q.singer_name.as_str()).collect();
    assert_eq!(names, vec!["Alice", "Alice", "Bob", "Carol", "Dave"]);

    // 3. Inline edit (track/version swap + key + notes) and manual reorder
    let edited = edit_queue_item(
        &store,
        ids[0],
        QueueItemPatch {
            track_id: Some(Some(track_b)),
            song_id: Some("trk_b".to_string()),
            key_change: Some(-3),
            notes: Some("needs extra reverb".to_string()),
            ..Default::default()
        },
    )
    .expect("edit item");
    assert_eq!(edited.track_id, Some(track_b));
    assert_eq!(edited.song_id, "trk_b");
    assert_eq!(edited.key_change, -3);
    assert_eq!(edited.notes, "needs extra reverb");

    let reordered = reorder_active_queue(
        &mut store,
        show.id,
        &[ids[0], ids[2], ids[1], ids[3], ids[4]],
    )
    .expect("reorder");
    assert_eq!(reordered[1].singer_name, "Bob");

    // 4. Call Alice to stage -> Defer +3 resets up_next to accepted & bumps down 3 active spots
    let up = call_to_stage(&mut store, show.id, ids[0]).expect("call to stage");
    assert_eq!(up.status, "up_next");

    let after_defer = defer_three(&mut store, show.id, ids[0]).expect("defer +3");
    assert_eq!(after_defer[3].id, ids[0]);
    assert_eq!(after_defer[3].status, "accepted");
    assert!(after_defer[3].performed_at.is_none());
    assert!(list_history(&store, show.id).expect("history").is_empty());

    // 5. Complete Bob, remove Dave, and 1-click re-queue Bob with prior key preserved
    call_to_stage(&mut store, show.id, ids[2]).expect("call bob");
    edit_queue_item(
        &store,
        ids[2],
        QueueItemPatch {
            key_change: Some(2),
            ..Default::default()
        },
    )
    .expect("set bob key");
    let completed =
        complete_item(&store, show.id, ids[2], "SC8812-04", "Sound Choice").expect("complete bob");
    assert_eq!(completed.status, "completed");
    assert_eq!(completed.played_disc, "SC8812-04");
    assert_eq!(completed.played_brand, "Sound Choice");
    assert!(completed.performed_at.is_some());

    remove_queue_item(&store, ids[4]).expect("remove dave");

    let history = list_history(&store, show.id).expect("list history");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].singer_name, "Bob");

    let requeued = requeue_from_history(&mut store, show.id, history[0].id).expect("requeue bob");
    assert_eq!(requeued.singer_name, "Bob");
    assert_eq!(
        requeued.key_change, 2,
        "re-queue must pre-populate prior key offset"
    );
    assert_eq!(requeued.status, "accepted");

    // Completed items cannot be edited or removed.
    assert!(matches!(
        remove_queue_item(&store, completed.id),
        Err(QueueError::InvalidState(_))
    ));
    assert!(matches!(
        edit_queue_item(&store, completed.id, QueueItemPatch::default()),
        Err(QueueError::InvalidState(_))
    ));

    let ended = set_show_status(&store, show.id, "ended").expect("end show");
    assert_eq!(ended.status, "ended");

    // Ended shows reject further mutations and cannot be reopened.
    assert!(matches!(
        set_show_status(&store, show.id, "active"),
        Err(QueueError::InvalidState(_))
    ));
    assert!(matches!(
        defer_three(&mut store, show.id, requeued.id),
        Err(QueueError::InvalidState(_))
    ));
}

#[test]
fn hc10_mid_show_crash_and_restart_restores_queue_history_and_vibe_cursor_under_1s() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("crash_recovery.db");

    let show_id;
    let up_next_id;
    {
        let mut store = Store::open(&db_path).expect("open store");
        store
            .conn()
            .execute(
                "INSERT INTO vibe_sources (name, path, is_shuffle, cursor_idx) VALUES ('Filler', '/music', 1, 7)",
                params![],
            )
            .expect("insert vibe cursor");

        let show = create_offline_show(&store, "Saturday Show", "Main Room").expect("create show");
        show_id = show.id;

        let first = add_walkup(
            &mut store,
            show_id,
            WalkupInput {
                singer_name: "Alice".to_string(),
                track_id: None,
                song_id: "trk_1".to_string(),
                song_title: "Song A".to_string(),
                song_artist: "Artist A".to_string(),
                key_change: -1,
                notes: String::new(),
            },
        )
        .expect("add alice");
        complete_item(&store, show_id, first.id, "SF01-01", "Sunfly").expect("complete alice");

        let second = add_walkup(
            &mut store,
            show_id,
            WalkupInput {
                singer_name: "Bob".to_string(),
                track_id: None,
                song_id: "trk_2".to_string(),
                song_title: "Song B".to_string(),
                song_artist: "Artist B".to_string(),
                key_change: 2,
                notes: "birthday".to_string(),
            },
        )
        .expect("add bob");
        up_next_id = second.id;
        call_to_stage(&mut store, show_id, up_next_id).expect("call bob");

        add_walkup(
            &mut store,
            show_id,
            WalkupInput {
                singer_name: "Carol".to_string(),
                track_id: None,
                song_id: "trk_3".to_string(),
                song_title: "Song C".to_string(),
                song_artist: "Artist C".to_string(),
                key_change: 0,
                notes: String::new(),
            },
        )
        .expect("add carol");
        // Drop store abruptly to simulate mid-show process exit.
    }

    let start = Instant::now();
    let reopened = Store::open(&db_path).expect("reopen store");
    let recovered = recover_session(&reopened).expect("recover session");
    let elapsed = start.elapsed();

    assert!(
        elapsed.as_millis() < 1_000,
        "session recovery took {}ms (budget: < 1000ms)",
        elapsed.as_millis()
    );
    let show = recovered.active_show.expect("active show restored");
    assert_eq!(show.id, show_id);
    assert_eq!(recovered.active_queue.len(), 2);
    assert_eq!(recovered.active_queue[0].id, up_next_id);
    assert_eq!(recovered.active_queue[0].status, "up_next");
    assert_eq!(recovered.active_queue[1].singer_name, "Carol");
    assert_eq!(recovered.history.len(), 1);
    assert_eq!(recovered.history[0].singer_name, "Alice");
    assert_eq!(recovered.vibe_cursor, 7);
}
