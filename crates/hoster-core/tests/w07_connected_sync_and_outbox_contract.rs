use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use hoster_core::audio::mixer::{BusState, MixerConfig, RealtimeMixer};
use hoster_core::client::{CloudEvent, MicupClient, SecretToken};
use hoster_core::queue::outbox::{
    ConflictChoice, DrainOutcome, drain_outbox_once, finish_external_video_handoff, list_outbox,
    resolve_outbox_conflict, start_external_video_handoff,
};
use hoster_core::queue::sync::{
    PollSyncOutcome, attach_connected_show, connected_add_walkup_after_stage_lock,
    connected_call_up_next, connected_complete_item, connected_defer_item,
    connected_reorder_active, connected_triage_request, poll_and_merge_cloud_queue,
};
use hoster_core::queue::{WalkupInput, list_active_queue};
use hoster_core::store::{NewTrack, Store};
use tempfile::tempdir;

fn read_request(stream: &mut std::net::TcpStream) -> (String, String) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut header_end = None;
    let mut content_len = 0usize;
    loop {
        let n = stream.read(&mut tmp).unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if header_end.is_none()
            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let h = String::from_utf8_lossy(&buf[..pos]);
            for line in h.lines() {
                if let Some((k, v)) = line.split_once(':')
                    && k.eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse().unwrap_or(0);
                }
            }
        }
        if let Some(end) = header_end
            && buf.len() >= end + content_len
        {
            break;
        }
    }
    let end = header_end.unwrap_or(buf.len());
    (
        String::from_utf8_lossy(&buf[..end]).into_owned(),
        String::from_utf8_lossy(&buf[end..]).into_owned(),
    )
}

fn send_resp(stream: &mut std::net::TcpStream, status: u16, ver: Option<i64>, body: &str) {
    let mut resp = format!("HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\n");
    if let Some(v) = ver {
        resp.push_str(&format!("X-Queue-Version: {v}\r\n"));
    }
    if status != 204 {
        resp.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    resp.push_str("Connection: close\r\n\r\n");
    if status != 204 {
        resp.push_str(body);
    }
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

#[test]
fn us07_us08_hc07_connected_sync_wifi_blackout_idempotent_replay_and_409_reconcile() {
    let mut store = Store::open_in_memory().expect("open store");
    store
        .set_brand_preferences(&["Sound Choice".to_string(), "Sunfly".to_string()])
        .unwrap();
    let _sf_id = store
        .upsert_track(&NewTrack {
            root_id: None,
            song_id: "trk_queen".to_string(),
            canonical_key: "queen:::bohemian rhapsody".to_string(),
            file_path: "/lib/SF120-01 - Queen - Bohemian Rhapsody.zip".to_string(),
            format: "cdg_zip".to_string(),
            artist: "Queen".to_string(),
            title: "Bohemian Rhapsody".to_string(),
            genre: "Rock".to_string(),
            disc: "SF120-01".to_string(),
            brand: "Sunfly".to_string(),
            mtime_ns: 1,
            file_size: 100,
        })
        .unwrap();
    let sc_id = store
        .upsert_track(&NewTrack {
            root_id: None,
            song_id: "trk_queen".to_string(),
            canonical_key: "queen:::bohemian rhapsody".to_string(),
            file_path: "/lib/SC8812-04 - Queen - Bohemian Rhapsody.zip".to_string(),
            format: "cdg_zip".to_string(),
            artist: "Queen".to_string(),
            title: "Bohemian Rhapsody".to_string(),
            genre: "Rock".to_string(),
            disc: "SC8812-04".to_string(),
            brand: "Sound Choice".to_string(),
            mtime_ns: 1,
            file_size: 100,
        })
        .unwrap();

    let show = attach_connected_show(
        &store,
        &CloudEvent {
            id: "evt_1".to_string(),
            songbook_id: "sb_1".to_string(),
            venue_name: "Dive Bar".to_string(),
            name: "Friday Karaoke".to_string(),
            join_code: "DIVE".to_string(),
            status: "active".to_string(),
            queue_version: 5,
            recurring: false,
            tip_url: None,
            announcement: Some("Welcome!".to_string()),
            rotation_mode: "round_robin".to_string(),
            auto_accept: false,
            submission_delay: 0,
            max_active_per_singer: 2,
            allow_key_change: true,
            current_round: 1,
            created_at: "2026-10-16T20:00:00Z".to_string(),
            updated_at: "2026-10-16T20:00:00Z".to_string(),
            ended_at: None,
        },
    )
    .expect("attach connected show");

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}/api/v1");

    let recorded_patches = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let recorded_patches_srv = Arc::clone(&recorded_patches);

    // Server enforces strict expected_queue_version monotonicity!
    let srv = thread::spawn(move || {
        let mut server_ver = 6i64;
        let mut reorder_attempts = 0usize;
        let mut walkup_cloud_id = String::new();
        for step in 0..9 {
            let (mut stream, _) = listener.accept().expect("accept");
            let (headers, body) = read_request(&mut stream);
            let line = headers.lines().next().unwrap_or("");

            if step == 0 {
                send_resp(
                    &mut stream,
                    200,
                    Some(6),
                    r#"{"requests":[
                        {"id":"req_1","song_id":"trk_queen","song_title":"Bohemian Rhapsody","song_artist":"Queen","singer_name":"Alice","key_change":-2,"status":"accepted","rank":1,"round":1,"singer_turn":1,"created_at":"2026-10-16T20:01:00Z","updated_at":"2026-10-16T20:01:00Z"},
                        {"id":"req_2","song_title":"Africa","song_artist":"Toto","singer_name":"Bob","key_change":0,"status":"accepted","rank":2,"round":1,"singer_turn":1,"created_at":"2026-10-16T20:02:00Z","updated_at":"2026-10-16T20:02:00Z"},
                        {"id":"req_3","song_title":"Dreams","song_artist":"Fleetwood Mac","singer_name":"Carol","key_change":1,"status":"accepted","rank":3,"round":1,"singer_turn":1,"created_at":"2026-10-16T20:03:00Z","updated_at":"2026-10-16T20:03:00Z"},
                        {"id":"req_4","song_title":"Tequila","song_artist":"The Champs","singer_name":"Evan","key_change":0,"status":"pending","rank":4,"round":1,"singer_turn":1,"created_at":"2026-10-16T20:04:00Z","updated_at":"2026-10-16T20:04:00Z"}
                    ],"current_round":1,"queue_version":6}"#,
                );
            } else if step == 1 {
                send_resp(&mut stream, 204, Some(6), "");
            } else if line.starts_with("PATCH /api/v1/events/evt_1/requests/") {
                let ikey = headers
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("idempotency-key:"))
                    .unwrap_or("")
                    .to_string();
                let v: serde_json::Value = serde_json::from_str(&body).unwrap();
                let exp = v["expected_queue_version"].as_i64().unwrap();
                assert_eq!(
                    exp, server_ver,
                    "outbox must advance expected_queue_version cleanly"
                );
                recorded_patches_srv
                    .lock()
                    .unwrap()
                    .push((ikey, body.clone()));
                server_ver += 1;
                let st = v["status"].as_str().unwrap();
                send_resp(
                    &mut stream,
                    200,
                    Some(server_ver),
                    &format!(
                        r#"{{"id":"req_1","song_title":"Bohemian Rhapsody","song_artist":"Queen","singer_name":"Alice","status":"{st}"}}"#
                    ),
                );
            } else if line.starts_with("POST /api/v1/events/evt_1/requests/walkups") {
                let payload: serde_json::Value = serde_json::from_str(&body).unwrap();
                assert_eq!(payload["expected_queue_version"], server_ver);
                walkup_cloud_id = payload["request_id"].as_str().unwrap().to_string();
                server_ver += 1;
                let created = serde_json::json!({"id": walkup_cloud_id, "status": "accepted",
                    "rank": 3, "singer_name": "Dave", "song_title": "Wonderwall"});
                send_resp(&mut stream, 201, Some(server_ver), &created.to_string());
            } else if line.starts_with("POST /api/v1/events/evt_1/requests/reorder") {
                reorder_attempts += 1;
                if reorder_attempts == 1 {
                    // Concurrent web KJ edit bumped server_ver to 11 -> 409 conflict
                    server_ver = 11;
                    send_resp(
                        &mut stream,
                        409,
                        Some(11),
                        r#"{"error":"queue_version_conflict","expected_queue_version":10,"current_queue_version":11,"queue_version":11}"#,
                    );
                } else {
                    server_ver = 12;
                    send_resp(&mut stream, 200, Some(server_ver), r#"{"status":"ok"}"#);
                }
            } else if line.starts_with("GET /api/v1/events/evt_1/requests") {
                let snapshot = serde_json::json!({
                    "queue_version": 11, "current_round": 1,
                    "requests": [
                        {"id":"req_2","song_title":"Africa","song_artist":"Toto","singer_name":"Bob","key_change":0,"status":"accepted","rank":1,"round":1,"singer_turn":1},
                        {"id":"req_3","song_title":"Dreams","song_artist":"Fleetwood Mac","singer_name":"Carol","key_change":1,"status":"accepted","rank":2,"round":1,"singer_turn":1},
                        {"id":walkup_cloud_id,"song_title":"Wonderwall","song_artist":"Oasis","singer_name":"Dave","status":"accepted","rank":3,"round":1,"singer_turn":1}
                    ]
                });
                send_resp(&mut stream, 200, Some(11), &snapshot.to_string());
            }
        }
    });

    let client = MicupClient::new(&base_url, Some(SecretToken::new("mk_live_sync"))).unwrap();
    let merged = poll_and_merge_cloud_queue(&mut store, &client, show.id, false).unwrap();
    assert!(matches!(
        merged,
        PollSyncOutcome::Merged {
            queue_version: 6,
            count: 4
        }
    ));

    let active = list_active_queue(&store, show.id).unwrap();
    assert_eq!(active[0].track_id, Some(sc_id));
    assert_eq!(active[0].key_change, -2);

    assert!(matches!(
        poll_and_merge_cloud_queue(&mut store, &client, show.id, false).unwrap(),
        PollSyncOutcome::Unchanged { queue_version: 6 }
    ));

    // Wi-Fi blackout: triage pending (reject with reason), call up_next, complete with disc/brand,
    // add walk-up after Stage Lock Buffer, and reorder active queue.
    let pending_id: i64 = store
        .conn()
        .query_row(
            "SELECT id FROM queue_items WHERE cloud_request_id = 'req_4'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let (rejected, _) = connected_triage_request(
        &mut store,
        show.id,
        pending_id,
        false,
        Some("Not in catalog"),
    )
    .unwrap();
    assert_eq!(rejected.status, "rejected");

    connected_call_up_next(&mut store, show.id, active[0].id).unwrap();
    let (done, _) =
        connected_complete_item(&mut store, show.id, active[0].id, "SF120-01", "Sunfly").unwrap();
    assert!(done.performed_at.is_some());

    let walkup = connected_add_walkup_after_stage_lock(
        &mut store,
        show.id,
        WalkupInput {
            singer_name: "Dave".to_string(),
            track_id: None,
            song_id: String::new(),
            song_title: "Wonderwall".to_string(),
            song_artist: "Oasis".to_string(),
            key_change: 0,
            notes: String::new(),
        },
    )
    .unwrap();
    assert!(walkup.local_rank > active[2].local_rank);

    let reorder_seq = connected_reorder_active(
        &mut store,
        show.id,
        &["req_3".to_string(), "req_2".to_string()],
    )
    .unwrap();

    // Offline retry preserves outbox and exact Idempotency-Key
    let offline_client = MicupClient::new("http://127.0.0.1:1/api/v1", None).unwrap();
    let first_key_before = list_outbox(&store, show.id).unwrap()[0]
        .idempotency_key
        .clone();
    assert!(matches!(
        drain_outbox_once(&mut store, &offline_client, show.id).unwrap(),
        DrainOutcome::OfflineRetryable { attempts: 1, .. }
    ));
    assert_eq!(
        list_outbox(&store, show.id).unwrap()[0].idempotency_key,
        first_key_before
    );

    // Reconnect: 3 PATCHes advance v6 -> v7 -> v8 -> v9 without self-409!
    assert!(matches!(
        drain_outbox_once(&mut store, &client, show.id).unwrap(),
        DrainOutcome::Applied {
            new_queue_version: 7,
            ..
        }
    ));
    assert!(matches!(
        drain_outbox_once(&mut store, &client, show.id).unwrap(),
        DrainOutcome::Applied {
            new_queue_version: 8,
            ..
        }
    ));
    assert!(matches!(
        drain_outbox_once(&mut store, &client, show.id).unwrap(),
        DrainOutcome::Applied {
            new_queue_version: 9,
            ..
        }
    ));

    assert!(matches!(
        drain_outbox_once(&mut store, &client, show.id).unwrap(),
        DrainOutcome::Applied {
            new_queue_version: 10,
            ..
        }
    ));

    // Reorder hits concurrent 409 (current=11) -> host chooses ApplyLocalOrderAtCurrentVersion
    assert!(matches!(
        drain_outbox_once(&mut store, &client, show.id).unwrap(),
        DrainOutcome::ConflictRequiresChoice { seq, current_version: 11, .. } if seq == reorder_seq
    ));
    assert!(matches!(
        resolve_outbox_conflict(
            &mut store,
            &client,
            show.id,
            reorder_seq,
            ConflictChoice::ApplyLocalOrderAtCurrentVersion
        )
        .unwrap(),
        DrainOutcome::Applied {
            new_queue_version: 12,
            ..
        }
    ));
    assert!(list_outbox(&store, show.id).unwrap().is_empty());

    // Local SQLite order must now match the applied local order (Carol before Bob)
    let after = list_active_queue(&store, show.id).unwrap();
    assert_eq!(after[0].singer_name, "Carol");
    assert_eq!(after[1].singer_name, "Bob");
    assert_eq!(after[2].id, walkup.id);

    srv.join().unwrap();
    let patches = recorded_patches.lock().unwrap();
    assert_eq!(patches.len(), 3);
    assert!(patches[2].1.contains("\"played_disc\":\"SF120-01\""));
    assert!(patches[2].1.contains("\"played_brand\":\"Sunfly\""));
    assert!(patches[2].1.contains("\"performed_at\""));
}

#[test]
fn hc10_crash_mid_outbox_preserves_idempotency_key_and_us09_external_video_ducks_vibe() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("outbox_crash.db");

    let original_key;
    let show_id;
    {
        let mut store = Store::open(&db_path).unwrap();
        let show = attach_connected_show(
            &store,
            &CloudEvent {
                id: "evt_crash".to_string(),
                songbook_id: "sb_1".to_string(),
                venue_name: String::new(),
                name: "Crash Test".to_string(),
                join_code: "CRSH".to_string(),
                status: "active".to_string(),
                queue_version: 3,
                recurring: false,
                tip_url: None,
                announcement: None,
                rotation_mode: "round_robin".to_string(),
                auto_accept: true,
                submission_delay: 0,
                max_active_per_singer: 2,
                allow_key_change: true,
                current_round: 1,
                created_at: "2026-10-16T20:00:00Z".to_string(),
                updated_at: "2026-10-16T20:00:00Z".to_string(),
                ended_at: None,
            },
        )
        .unwrap();
        show_id = show.id;
        store
            .conn()
            .execute(
                "INSERT INTO queue_items (show_id, cloud_request_id, singer_name, song_title, song_artist, status, local_rank, created_at, updated_at)
                 VALUES (?1, 'req_cloud_1', 'Zoe', 'Song', 'Artist', 'up_next', 1, '2026-10-16T20:00:00Z', '2026-10-16T20:00:00Z')",
                [show_id],
            )
            .unwrap();
        let item_id = store.conn().last_insert_rowid();
        let seq = connected_defer_item(&mut store, show_id, item_id)
            .unwrap()
            .expect("defer enqueued");
        let outbox = list_outbox(&store, show_id).unwrap();
        assert_eq!(outbox[0].seq, seq);
        assert_eq!(outbox[0].op_kind, "defer");
        original_key = outbox[0].idempotency_key.clone();
    }

    let reopened = Store::open(&db_path).unwrap();
    let restored = list_outbox(&reopened, show_id).unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].idempotency_key, original_key);

    // US09 external video_url handoff rejects invalid scheme and ducks/restores Vibe Bus.
    let cfg = MixerConfig {
        sample_rate: 48_000,
        fade_to_stage_ms: 20,
        fade_to_vibe_ms: 20,
        vibe_intermission_db: -6.0,
        ..Default::default()
    };
    let (mut mixer, mut handles) = RealtimeMixer::create(cfg, 2048);
    let mut buf = vec![0.0_f32; 480 * 2];

    assert!(start_external_video_handoff(&mut handles, "file:///etc/passwd").is_err());
    start_external_video_handoff(&mut handles, "https://youtu.be/dQw4w9WgXcQ").unwrap();
    for _ in 0..4 {
        mixer.render(&mut buf, 2);
    }
    assert_eq!(mixer.state(), BusState::ExternalStageActive);
    assert!(mixer.envelopes().1.abs() < 1e-5);

    finish_external_video_handoff(&mut handles).unwrap();
    for _ in 0..4 {
        mixer.render(&mut buf, 2);
    }
    assert_eq!(mixer.state(), BusState::IdleVibe);
    assert!(mixer.envelopes().1 > 0.45);
}

#[test]
fn hc07_mutation_version_cannot_skip_authoritative_rotation_or_restore_old_requests() {
    use hoster_core::queue::{list_history, list_staging_queue};
    use serde_json::json;

    let event = serde_json::from_value(json!({
        "id": "rotation", "queue_version": 1, "status": "active", "current_round": 1
    }))
    .unwrap();
    let mut store = Store::open_in_memory().unwrap();
    let show = attach_connected_show(&store, &event).unwrap();
    let request = |id, status, rank| {
        json!({"id": id, "singer_name": id, "song_title": "Test track",
            "status": status, "rank": rank})
    };
    let snapshot = |version, requests| json!({"queue_version": version, "current_round": 1, "requests": requests});
    let initial = snapshot(
        1,
        vec![request("a", "pending", 1), request("b", "accepted", 2)],
    );
    let accepted = request("a", "accepted", 3);
    let reordered = snapshot(2, vec![accepted.clone(), request("b", "accepted", 2)]);
    let completed = snapshot(
        3,
        vec![request("a", "completed", 3), request("b", "accepted", 2)],
    );

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client =
        MicupClient::new(format!("http://{}", listener.local_addr().unwrap()), None).unwrap();
    let server = thread::spawn(move || {
        for (route, status, version, body) in [
            ("GET /events/rotation/requests ", 200, 1, initial.clone()),
            ("PATCH /events/rotation/requests/a ", 200, 2, accepted),
            ("GET /events/rotation/requests?since=1 ", 200, 2, reordered),
            ("GET /events/rotation/requests?since=2 ", 200, 3, completed),
            ("GET /events/rotation/requests ", 200, 1, initial),
            (
                "GET /events/rotation/requests?since=3 ",
                204,
                3,
                json!(null),
            ),
            (
                "GET /events/rotation/requests ",
                200,
                4,
                snapshot(4, Vec::new()),
            ),
        ] {
            let (mut conn, _) = listener.accept().unwrap();
            let (headers, _) = read_request(&mut conn);
            assert!(
                headers.starts_with(route),
                "unexpected request: {}",
                headers.lines().next().unwrap()
            );
            send_resp(&mut conn, status, Some(version), &body.to_string());
        }
    });

    poll_and_merge_cloud_queue(&mut store, &client, show.id, false).unwrap();
    let pending = list_staging_queue(&store, show.id).unwrap()[0].id;
    connected_triage_request(&mut store, show.id, pending, true, None).unwrap();
    assert!(matches!(
        drain_outbox_once(&mut store, &client, show.id).unwrap(),
        DrainOutcome::Applied {
            new_queue_version: 2,
            ..
        }
    ));
    poll_and_merge_cloud_queue(&mut store, &client, show.id, false).unwrap();
    assert_eq!(
        list_active_queue(&store, show.id).unwrap()[0].singer_name,
        "b"
    );

    poll_and_merge_cloud_queue(&mut store, &client, show.id, false).unwrap();
    assert_eq!(list_history(&store, show.id).unwrap()[0].singer_name, "a");
    assert_eq!(
        poll_and_merge_cloud_queue(&mut store, &client, show.id, true).unwrap(),
        PollSyncOutcome::Unchanged { queue_version: 3 }
    );
    assert_eq!(list_history(&store, show.id).unwrap()[0].singer_name, "a");
    assert_eq!(
        poll_and_merge_cloud_queue(&mut store, &client, show.id, false).unwrap(),
        PollSyncOutcome::Unchanged { queue_version: 3 }
    );

    let walkup = connected_add_walkup_after_stage_lock(
        &mut store,
        show.id,
        WalkupInput {
            singer_name: "Walk-up".into(),
            song_title: "Test track".into(),
            song_artist: String::new(),
            song_id: String::new(),
            notes: String::new(),
            track_id: None,
            key_change: 0,
        },
    )
    .unwrap();
    poll_and_merge_cloud_queue(&mut store, &client, show.id, true).unwrap();
    let active = list_active_queue(&store, show.id).unwrap();
    assert_eq!(
        active.iter().map(|item| item.id).collect::<Vec<_>>(),
        [walkup.id]
    );
    assert!(list_history(&store, show.id).unwrap().is_empty());
    server.join().unwrap();
}
