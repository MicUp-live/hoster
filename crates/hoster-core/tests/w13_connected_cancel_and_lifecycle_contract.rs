use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use hoster_core::client::{CloudEvent, MicupClient, SecretToken};
use hoster_core::queue::connected_ops::connected_cancel_item;
use hoster_core::queue::outbox::{DrainOutcome, drain_outbox_once, list_outbox};
use hoster_core::queue::sync::{attach_connected_show, poll_and_merge_cloud_queue};
use hoster_core::store::Store;

type MockResp = (u16, String, Vec<(&'static str, &'static str)>);

fn spawn_mock_server(responses: Vec<MockResp>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        for (status, body, extra_headers) in responses {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let mut resp = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n",
                body.len()
            );
            for (k, v) in extra_headers {
                resp.push_str(&format!("{k}: {v}\r\n"));
            }
            resp.push_str("\r\n");
            resp.push_str(&body);
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    format!("http://{addr}/api/v1")
}

#[test]
fn w13_connected_cancel_enqueues_outbox_and_lifecycle_endpoints_roundtrip() {
    let base_url = spawn_mock_server(vec![
        (
            200,
            r#"{"queue_version":3,"current_round":1,"requests":[{"id":"req_1","singer_name":"Maya","song_title":"Dreams","song_artist":"Fleetwood Mac","status":"accepted","rank":1,"round":1,"singer_turn":1,"key_change":0,"created_at":"2026-12-26T00:00:00Z"}]}"#.to_string(),
            vec![("X-Queue-Version", "3")],
        ),
        (
            200,
            r#"{"id":"req_1","singer_name":"Maya","song_title":"Dreams","song_artist":"Fleetwood Mac","status":"cancelled","rank":1,"round":1,"singer_turn":1,"key_change":0,"created_at":"2026-12-26T00:00:00Z"}"#.to_string(),
            vec![("X-Queue-Version", "4")],
        ),
        (
            200,
            r#"{"id":"ev_1","songbook_id":"sb_1","name":"Sat Night","venue_name":"Dive","join_code":"ABCD","status":"active","rotation_mode":"round_robin","queue_version":4,"current_round":1,"announcement":"Last call!"}"#.to_string(),
            vec![],
        ),
        (200, r#"{"restarted":true}"#.to_string(), vec![]),
    ]);

    let client = MicupClient::new(base_url, Some(SecretToken::new("mk_live_test"))).unwrap();
    let mut store = Store::open_in_memory().unwrap();
    let ev: CloudEvent = serde_json::from_value(serde_json::json!({
        "id": "ev_1",
        "songbook_id": "sb_1",
        "name": "Sat Night",
        "venue_name": "Dive",
        "join_code": "ABCD",
        "status": "active",
        "rotation_mode": "round_robin",
        "queue_version": 2,
        "current_round": 1
    }))
    .unwrap();
    let show = attach_connected_show(&store, &ev).unwrap();

    poll_and_merge_cloud_queue(&mut store, &client, show.id, true).unwrap();
    let active = hoster_core::queue::list_active_queue(&store, show.id).unwrap();
    assert_eq!(active.len(), 1);

    let seq = connected_cancel_item(&mut store, show.id, active[0].id).unwrap();
    assert!(seq.is_some());
    assert_eq!(list_outbox(&store, show.id).unwrap().len(), 1);

    let drained = drain_outbox_once(&mut store, &client, show.id).unwrap();
    assert!(matches!(
        drained,
        DrainOutcome::Applied {
            new_queue_version: 4,
            ..
        }
    ));
    assert!(list_outbox(&store, show.id).unwrap().is_empty());

    let updated = client
        .update_event("ev_1", &serde_json::json!({ "announcement": "Last call!" }))
        .unwrap();
    assert_eq!(updated.announcement.as_deref(), Some("Last call!"));
    let restarted = client.restart_event("ev_1", false).unwrap();
    assert_eq!(restarted["restarted"], serde_json::json!(true));
}

#[test]
fn w13_connected_show_policies_load_patch_refresh_and_ended_guard() {
    let base_url = spawn_mock_server(vec![
        // 1. GET /events/ev_1 with omitted optional fields (HC06 tolerant defaults)
        (
            200,
            r#"{"id":"ev_1","rotation_mode":"round_robin","auto_accept":true,"max_active_per_singer":0}"#.to_string(),
            vec![],
        ),
        // 2. PATCH /events/ev_1 advancing queue_version from 2 -> 3
        (
            200,
            r#"{"id":"ev_1","songbook_id":"sb_1","name":"Sat Night","venue_name":"Dive","join_code":"ABCD","status":"active","rotation_mode":"fair_priority","queue_version":3,"current_round":1}"#.to_string(),
            vec![],
        ),
        // 3. Follow-up GET /events/ev_1/requests triggered by queue_version bump
        (
            200,
            r#"{"queue_version":3,"current_round":1,"requests":[{"id":"req_1","singer_name":"Maya","song_title":"Dreams","song_artist":"Fleetwood Mac","status":"accepted","rank":101,"round":1,"singer_turn":1,"key_change":0,"created_at":"2026-12-26T00:00:00Z"}]}"#.to_string(),
            vec![("X-Queue-Version", "3")],
        ),
        // 4. PATCH /events/ev_1 advancing queue_version 3 -> 4
        (
            200,
            r#"{"id":"ev_1","songbook_id":"sb_1","name":"Sat Night","venue_name":"Dive","join_code":"ABCD","status":"active","rotation_mode":"fcfs","queue_version":4,"current_round":1}"#.to_string(),
            vec![],
        ),
        // 5. Follow-up GET /events/ev_1/requests fails with 500 -> partial refresh warning
        (500, r#"{"error":"server_error"}"#.to_string(), vec![]),
    ]);

    let client = MicupClient::new(base_url, Some(SecretToken::new("mk_live_test"))).unwrap();
    let mut store = Store::open_in_memory().unwrap();
    let ev: CloudEvent = serde_json::from_value(serde_json::json!({
        "id": "ev_1",
        "songbook_id": "sb_1",
        "name": "Sat Night",
        "venue_name": "Dive",
        "join_code": "ABCD",
        "status": "active",
        "rotation_mode": "round_robin",
        "queue_version": 2,
        "current_round": 1
    }))
    .unwrap();
    let show = attach_connected_show(&store, &ev).unwrap();

    let policies = client.get_event_policies("ev_1").unwrap();
    assert_eq!(policies.rotation_mode, "round_robin");
    assert!(policies.auto_accept);
    assert!(!policies.allow_write_ins);
    assert!(!policies.allow_key_change);
    assert_eq!(policies.max_active_per_singer, 0);

    let refresh_err = hoster_core::queue::sync::update_connected_show_policies(
        &mut store,
        &client,
        show.id,
        &serde_json::json!({ "rotation_mode": "fair_priority" }),
    )
    .unwrap();
    assert!(refresh_err.is_none());
    let updated_show = hoster_core::queue::get_show(&store, show.id).unwrap();
    assert_eq!(updated_show.rotation_mode, "fair_priority");
    assert_eq!(updated_show.queue_version, 3);
    let active = hoster_core::queue::list_active_queue(&store, show.id).unwrap();
    assert_eq!(active[0].local_rank, 101);

    let partial_err = hoster_core::queue::sync::update_connected_show_policies(
        &mut store,
        &client,
        show.id,
        &serde_json::json!({ "rotation_mode": "fcfs" }),
    )
    .unwrap();
    assert!(partial_err.is_some());
    assert_eq!(
        hoster_core::queue::get_show(&store, show.id)
            .unwrap()
            .rotation_mode,
        "fcfs"
    );

    // Ended show must reject policy mutation locally without hitting network.
    hoster_core::queue::set_show_status(&store, show.id, "ended").unwrap();
    let err = hoster_core::queue::sync::update_connected_show_policies(
        &mut store,
        &client,
        show.id,
        &serde_json::json!({ "rotation_mode": "manual" }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("ended"));
}

#[test]
fn w21_track_visibility_and_outbox_request_edit_roundtrip() {
    let base_url = spawn_mock_server(vec![
        (200, r#"{"id":"trk_1","is_available":false}"#.to_string(), vec![]),
        (
            200,
            r#"{"queue_version":3,"current_round":1,"requests":[{"id":"req_1","singer_name":"Maya","song_title":"Dreams","song_artist":"Fleetwood Mac","status":"accepted","rank":1,"round":1,"singer_turn":1,"key_change":0,"created_at":"2026-12-26T00:00:00Z"}]}"#.to_string(),
            vec![("X-Queue-Version", "3")],
        ),
        (
            200,
            r#"{"id":"req_1","singer_name":"Maya","song_title":"Rhiannon","song_artist":"Fleetwood Mac","status":"accepted","rank":1,"round":1,"singer_turn":1,"key_change":-2,"created_at":"2026-12-26T00:00:00Z"}"#.to_string(),
            vec![("X-Queue-Version", "4")],
        ),
    ]);
    let client = MicupClient::new(base_url, Some(SecretToken::new("mk_live_test"))).unwrap();
    let mut store = Store::open_in_memory().unwrap();
    let root_id = store.upsert_library_root("/karaoke").unwrap();
    let track_id = store
        .upsert_track(&hoster_core::store::NewTrack {
            root_id: Some(root_id),
            song_id: "trk_1".to_string(),
            canonical_key: "fleetwood mac:::dreams".to_string(),
            file_path: "/karaoke/dreams.zip".to_string(),
            format: "cdg_zip".to_string(),
            artist: "Fleetwood Mac".to_string(),
            title: "Dreams".to_string(),
            genre: "Rock".to_string(),
            disc: "SC01".to_string(),
            brand: "Sound Choice".to_string(),
            mtime_ns: 1,
            file_size: 100,
        })
        .unwrap();

    let hidden = store.set_track_hidden(track_id, true).unwrap().unwrap();
    assert!(hidden.is_hidden);
    let idx = hoster_core::library::search::SearchIndex::build(store.list_tracks().unwrap(), &[]);
    let hits = idx.search("Dreams", 5);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].renditions[0].is_hidden);

    client
        .patch_songbook_song_visibility("sb_1", "trk_1", false)
        .unwrap();

    let ev: CloudEvent = serde_json::from_value(serde_json::json!({
        "id": "ev_1", "songbook_id": "sb_1", "name": "Sat", "venue_name": "Dive",
        "join_code": "ABCD", "status": "active", "rotation_mode": "round_robin",
        "queue_version": 2, "current_round": 1
    }))
    .unwrap();
    let show = attach_connected_show(&store, &ev).unwrap();
    poll_and_merge_cloud_queue(&mut store, &client, show.id, true).unwrap();
    let active = hoster_core::queue::list_active_queue(&store, show.id).unwrap();

    let (edited, seq) = hoster_core::queue::connected_ops::connected_edit_request(
        &mut store,
        show.id,
        active[0].id,
        hoster_core::queue::QueueItemPatch {
            song_title: Some("Rhiannon".to_string()),
            key_change: Some(-2),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(edited.song_title, "Rhiannon");
    assert_eq!(edited.key_change, -2);
    assert!(seq.is_some());

    let drained = drain_outbox_once(&mut store, &client, show.id).unwrap();
    assert!(matches!(
        drained,
        DrainOutcome::Applied {
            new_queue_version: 4,
            ..
        }
    ));
}
