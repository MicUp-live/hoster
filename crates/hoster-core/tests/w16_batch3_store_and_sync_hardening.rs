use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use hoster_core::client::{CloudEvent, MicupClient, SecretToken, validate_http_url};
use hoster_core::queue::connected_ops::{
    connected_enqueue_announcement, connected_enqueue_show_status,
};
use hoster_core::queue::outbox::{DrainOutcome, drain_outbox_once, list_outbox};
use hoster_core::queue::sync::attach_connected_show;
use hoster_core::store::{NewTrack, Store};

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
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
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
fn w16_store_indexed_point_queries_and_url_validation() {
    let store = Store::open_in_memory().unwrap();
    let root_id = store.upsert_library_root("/tmp/karaoke").unwrap();
    let t1 = store
        .upsert_track(&NewTrack {
            root_id: Some(root_id),
            song_id: "song_a".to_string(),
            canonical_key: "queen|bohemian rhapsody".to_string(),
            file_path: "/tmp/karaoke/a.zip".to_string(),
            format: "cdg_zip".to_string(),
            artist: "Queen".to_string(),
            title: "Bohemian Rhapsody".to_string(),
            genre: "Rock".to_string(),
            disc: "SC01".to_string(),
            brand: "Sound Choice".to_string(),
            mtime_ns: 1,
            file_size: 100,
        })
        .unwrap();
    let _t2 = store
        .upsert_track(&NewTrack {
            root_id: Some(root_id),
            song_id: "song_b".to_string(),
            canonical_key: "queen|bohemian rhapsody".to_string(),
            file_path: "/tmp/karaoke/b.zip".to_string(),
            format: "cdg_zip".to_string(),
            artist: "Queen".to_string(),
            title: "Bohemian Rhapsody".to_string(),
            genre: "Rock".to_string(),
            disc: "KV01".to_string(),
            brand: "Karaoke Version".to_string(),
            mtime_ns: 2,
            file_size: 200,
        })
        .unwrap();

    assert_eq!(store.count_available_tracks().unwrap(), 2);
    assert_eq!(
        store.get_track_by_id(t1).unwrap().unwrap().song_id,
        "song_a"
    );
    assert_eq!(
        store
            .get_available_track_by_song_id("song_b")
            .unwrap()
            .unwrap()
            .disc,
        "KV01"
    );
    let versions = store
        .list_available_tracks_by_canonical_key("queen|bohemian rhapsody")
        .unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].brand, "Karaoke Version");

    store.mark_track_unavailable("/tmp/karaoke/a.zip").unwrap();
    assert_eq!(store.count_available_tracks().unwrap(), 1);
    assert!(
        store
            .get_available_track_by_song_id("song_a")
            .unwrap()
            .is_none()
    );

    assert!(validate_http_url("https://youtube.com/watch?v=abc").is_ok());
    assert!(validate_http_url("https://user:pass@youtube.com/watch").is_err());
    assert!(validate_http_url("javascript:alert(1)").is_err());
    assert!(validate_http_url("https://www.youtube.com/watch?v=abc&t=30s").is_ok());
    assert!(validate_http_url("https://example.com/a|b").is_err());
    assert!(MicupClient::new("http://evil.example/api/v1", None).is_err());
    assert!(MicupClient::new("https://user:pass@micup.live/api/v1", None).is_err());
    assert!(MicupClient::new("http://127.0.0.1:8080/api/v1", None).is_ok());
}

#[test]
fn w16_outbox_quarantines_terminal_4xx_and_drains_show_status_and_announcement() {
    let base_url = spawn_mock_server(vec![
        (400, r#"{"error":"bad_request"}"#.to_string(), vec![]),
        (200, r#"{"status":"paused"}"#.to_string(), vec![]),
        (
            200,
            r#"{"id":"ev_1","songbook_id":"sb_1","name":"Show","venue_name":"Bar","join_code":"ABCD","status":"paused","rotation_mode":"manual","queue_version":5,"current_round":1,"announcement":"Last call"}"#.to_string(),
            vec![],
        ),
    ]);

    let client = MicupClient::new(base_url, Some(SecretToken::new("mk_live_test"))).unwrap();
    let mut store = Store::open_in_memory().unwrap();
    let ev: CloudEvent = serde_json::from_value(serde_json::json!({
        "id": "ev_1",
        "songbook_id": "sb_1",
        "name": "Show",
        "venue_name": "Bar",
        "join_code": "ABCD",
        "status": "active",
        "rotation_mode": "manual",
        "queue_version": 5,
        "current_round": 1
    }))
    .unwrap();
    let show = attach_connected_show(&store, &ev).unwrap();

    // Inject a poisoned outbox row that the server rejects with 400.
    store
        .conn()
        .execute(
            "INSERT INTO sync_outbox (
                show_id, idempotency_key, op_kind, target_cloud_id,
                expected_queue_version, payload_json, created_at
             ) VALUES (?1, 'bad-key', 'patch_status', 'req_missing', 5, '{\"status\":\"done\"}', '2026-12-27T00:00:00Z')",
            rusqlite::params![show.id],
        )
        .unwrap();
    connected_enqueue_show_status(&mut store, show.id, "paused").unwrap();
    connected_enqueue_announcement(&mut store, show.id, "Last call").unwrap();
    assert_eq!(list_outbox(&store, show.id).unwrap().len(), 3);

    // 1. Terminal 400 is quarantined so it doesn't head-of-line block valid entries.
    let first = drain_outbox_once(&mut store, &client, show.id).unwrap();
    assert!(matches!(first, DrainOutcome::Quarantined { .. }));

    // 2. Subsequent show_status and update_announcement entries drain cleanly.
    let second = drain_outbox_once(&mut store, &client, show.id).unwrap();
    assert!(matches!(second, DrainOutcome::Applied { .. }));
    let third = drain_outbox_once(&mut store, &client, show.id).unwrap();
    assert!(matches!(third, DrainOutcome::Applied { .. }));
    assert!(list_outbox(&store, show.id).unwrap().is_empty());
}
