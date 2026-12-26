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
