use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::thread;

use hoster_core::client::{MicupClient, SecretToken};
use hoster_core::queue::outbox::{DrainOutcome, drain_outbox_once, list_outbox};
use hoster_core::queue::sync::{
    attach_connected_show, connected_add_walkup_after_stage_lock, connected_call_up_next,
    connected_complete_item,
};
use hoster_core::queue::{WalkupInput, get_queue_item};
use hoster_core::store::Store;
use serde_json::{Value, json};

fn walkup_fixture() -> Value {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixtures = std::env::var_os("MICUP_CONTRACT_FIXTURES_DIR")
        .map(|path| workspace.join(path))
        .unwrap_or_else(|| workspace.join("../server/testdata/contracts"));
    let path = fixtures.join("host_walkup.json");
    serde_json::from_slice(
        &std::fs::read(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display())),
    )
    .unwrap()
}

#[test]
fn hc07_walkup_and_offline_completion_replay_with_the_original_identity_after_restart() {
    let fixture = walkup_fixture();
    let template = &fixture["request"]["body"];
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("walkup.sqlite");

    let event = serde_json::from_value(json!({
        "id": "evt_walkup", "status": "active", "queue_version": 7, "current_round": 1
    }))
    .unwrap();
    let (show_id, item_id, cloud_id, original) = {
        let mut store = Store::open(&db).unwrap();
        let show = attach_connected_show(&store, &event).unwrap();
        let walkup = connected_add_walkup_after_stage_lock(
            &mut store,
            show.id,
            WalkupInput {
                singer_name: template["singer_name"].as_str().unwrap().into(),
                song_title: template["song_title"].as_str().unwrap().into(),
                song_artist: template["song_artist"].as_str().unwrap().into(),
                song_id: String::new(),
                track_id: None,
                notes: "Host-only note".into(),
                key_change: -2,
            },
        )
        .unwrap();
        connected_call_up_next(&mut store, show.id, walkup.id).unwrap();
        connected_complete_item(&mut store, show.id, walkup.id, "ALT-05", "Fixture Brand").unwrap();
        let outbox = list_outbox(&store, show.id).unwrap();
        assert_eq!(
            outbox
                .iter()
                .map(|e| e.op_kind.as_str())
                .collect::<Vec<_>>(),
            ["create_walkup", "patch_status", "patch_status"]
        );
        (show.id, walkup.id, walkup.cloud_request_id.unwrap(), outbox)
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = MicupClient::new(
        format!("http://{}/api/v1", listener.local_addr().unwrap()),
        Some(SecretToken::new("mk_live_walkup_fixture")),
    )
    .unwrap();
    let mut expected = original.clone();
    let expected_cloud_id = cloud_id.clone();
    let server = thread::spawn(move || {
        for index in [0, 0, 1, 2] {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut method = String::new();
            reader.read_line(&mut method).unwrap();
            let mut content_length = 0;
            let mut received_key = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                if name.eq_ignore_ascii_case("content-length") {
                    content_length = value.trim().parse().unwrap();
                } else if name.eq_ignore_ascii_case("idempotency-key") {
                    received_key = value.trim().into();
                }
            }
            let mut body = vec![0; content_length];
            reader.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(received_key, expected[index].idempotency_key);
            assert_eq!(body["expected_queue_version"], 7 + index);
            assert!(body.get("notes").is_none());

            let (response, status) = if index == 0 {
                assert_eq!(
                    method.trim(),
                    format!(
                        "POST {} HTTP/1.1",
                        fixture["request"]["path"].as_str().unwrap()
                    )
                );
                assert_eq!(body["request_id"], expected_cloud_id);
                assert_eq!(
                    body["singer_name"],
                    fixture["request"]["body"]["singer_name"]
                );
                for field in ["song_title", "song_artist", "key_change"] {
                    assert_eq!(body[field], fixture["request"]["body"][field]);
                }
                (
                    json!({"id": expected_cloud_id, "status": "accepted", "rank": 3}),
                    fixture["response"]["status"].as_i64().unwrap(),
                )
            } else {
                assert_eq!(
                    method.trim(),
                    format!(
                        "PATCH /api/v1/events/evt_walkup/requests/{expected_cloud_id} HTTP/1.1"
                    )
                );
                let tag = if index == 1 { "up_next" } else { "completed" };
                assert_eq!(body["status"], tag);
                if index == 2 {
                    assert_eq!(
                        body["performed_at"].as_str(),
                        expected[index].performed_at.as_deref()
                    );
                    assert_eq!(body["played_disc"], "ALT-05");
                    assert_eq!(body["played_brand"], "Fixture Brand");
                }
                (json!({"id": expected_cloud_id, "status": tag}), 200)
            };

            if index == 0 && expected[0].attempts == 0 {
                // The first server response is lost after creation.
                expected[0].attempts = 1;
                continue;
            }
            let response = response.to_string();
            write!(stream, "HTTP/1.1 {status} Test\r\nX-Queue-Version: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", 8 + index, response.len()).unwrap();
        }
    });

    let mut store = Store::open(&db).unwrap();
    assert!(matches!(
        drain_outbox_once(&mut store, &client, show_id).unwrap(),
        DrainOutcome::OfflineRetryable { attempts: 1, .. }
    ));
    drop(store);
    let mut store = Store::open(&db).unwrap();
    for expected_version in 8..=10 {
        assert!(matches!(
            drain_outbox_once(&mut store, &client, show_id).unwrap(),
            DrainOutcome::Applied { new_queue_version, .. } if new_queue_version == expected_version
        ));
    }
    assert!(list_outbox(&store, show_id).unwrap().is_empty());
    let completed = get_queue_item(&store, item_id).unwrap();
    assert_eq!(
        completed.cloud_request_id.as_deref(),
        Some(cloud_id.as_str())
    );
    assert_eq!(completed.notes, "Host-only note");
    assert_eq!(completed.status, "completed");
    server.join().unwrap();
}

#[test]
fn hc07_upgrade_queues_prior_local_walkups_and_clear_discards_their_pending_operations() {
    use hoster_core::queue::list_active_queue;
    use hoster_core::queue::sync::apply_connected_restart;
    use hoster_core::store::MIGRATIONS;
    use uuid::{Uuid, Version};

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("prior-schema.sqlite");
    let mut event: hoster_core::client::CloudEvent = serde_json::from_value(json!({
        "id": "evt_walkup", "status": "active", "queue_version": 7, "current_round": 1
    }))
    .unwrap();
    let show_id = {
        let prior = Store::open_with_migrations(&db, &MIGRATIONS[..4]).unwrap();
        prior.conn().execute(
            "INSERT INTO shows (mode, cloud_event_id, name, queue_version, created_at, updated_at)
             VALUES ('connected', 'evt_walkup', 'Prior show', 7, '2026-01-01', '2026-01-01')",
            [],
        ).unwrap();
        let show_id = prior.conn().last_insert_rowid();
        prior.conn().execute(
            "INSERT INTO queue_items (show_id, singer_name, song_title, song_artist, status, notes, created_at, updated_at)
             VALUES (?1, 'Walk-up Singer', 'Test track', '', 'up_next', 'Private', '2026-01-01', '2026-01-01')",
            [show_id],
        ).unwrap();
        show_id
    };
    let mut upgraded = Store::open(&db).unwrap();
    let items = list_active_queue(&upgraded, show_id).unwrap();
    let request_id = items[0].cloud_request_id.as_ref().unwrap();
    assert_eq!(
        Uuid::parse_str(request_id).unwrap().get_version(),
        Some(Version::Random)
    );
    assert_eq!(items[0].notes, "Private");
    let outbox = list_outbox(&upgraded, show_id).unwrap();
    assert_eq!(
        outbox
            .iter()
            .map(|e| e.op_kind.as_str())
            .collect::<Vec<_>>(),
        ["create_walkup", "patch_status"]
    );
    for entry in &outbox {
        assert_eq!(
            Uuid::parse_str(&entry.idempotency_key)
                .unwrap()
                .get_version(),
            Some(Version::Random)
        );
        assert_eq!(entry.target_cloud_id.as_ref(), Some(request_id));
    }

    event.queue_version = 8;
    apply_connected_restart(&mut upgraded, show_id, &event, "active", true).unwrap();
    drop(upgraded);
    let reopened = Store::open(&db).unwrap();
    assert!(list_active_queue(&reopened, show_id).unwrap().is_empty());
    assert!(list_outbox(&reopened, show_id).unwrap().is_empty());
}
