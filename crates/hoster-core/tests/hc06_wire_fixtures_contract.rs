use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::thread;

use hoster_core::client::{
    ClientError, CreateEventPayload, CreateSongPayload, EventsListResponse, HostRequestsResponse,
    MicupClient, PollOutcome, ReorderPayload, RequestStatusPatch, SecretToken, compute_backoff_ms,
};
use serde_json::Value;

fn fixtures_dir() -> PathBuf {
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    if let Ok(dir) = std::env::var("MICUP_CONTRACT_FIXTURES_DIR") {
        let p = PathBuf::from(&dir);
        if p.is_dir() {
            return p;
        }
        if !p.is_absolute() {
            let from_ws = workspace_root.join(&p);
            if from_ws.is_dir() {
                return from_ws;
            }
        }
        panic!("HC06 violation: explicit MICUP_CONTRACT_FIXTURES_DIR={dir} does not exist");
    }
    let fallback = workspace_root.join("../server/testdata/contracts");
    assert!(
        fallback.is_dir(),
        "HC06 violation: contract fixtures dir not found at {}",
        fallback.display()
    );
    fallback
}

fn load_fixture(name: &str) -> Value {
    let path = fixtures_dir().join(name);
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read fixture {}: {e}", path.display()));
    serde_json::from_str(&raw).expect("valid fixture JSON")
}

struct MockResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

fn spawn_one_shot_server(resp: MockResponse) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept connection");
        let mut req_buf = [0u8; 8192];
        let n = stream.read(&mut req_buf).unwrap_or(0);
        let req_text = String::from_utf8_lossy(&req_buf[..n]).into_owned();

        let reason = match resp.status {
            200 => "OK",
            201 => "Created",
            204 => "No Content",
            401 => "Unauthorized",
            403 => "Forbidden",
            409 => "Conflict",
            429 => "Too Many Requests",
            503 => "Service Unavailable",
            _ => "Error",
        };
        let mut raw = format!("HTTP/1.1 {} {reason}\r\n", resp.status);
        for (k, v) in &resp.headers {
            raw.push_str(&format!("{k}: {v}\r\n"));
        }
        if resp.status != 204 {
            raw.push_str(&format!("Content-Length: {}\r\n", resp.body.len()));
        }
        raw.push_str("Connection: close\r\n\r\n");
        if resp.status != 204 {
            raw.push_str(&resp.body);
        }
        let _ = stream.write_all(raw.as_bytes());
        let _ = stream.flush();
        req_text
    });
    (format!("http://{addr}/api/v1"), handle)
}

fn headers_from_json(v: &Value) -> Vec<(String, String)> {
    v.as_object()
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, val)| val.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn hc06_passes_all_eight_cross_repo_contract_fixtures() {
    // 1. events_list_200.json
    let events_fix = load_fixture("events_list_200.json");
    let (base, h) = spawn_one_shot_server(MockResponse {
        status: 200,
        headers: headers_from_json(&events_fix["response"]["headers"]),
        body: events_fix["response"]["body"].to_string(),
    });
    let client = MicupClient::new(&base, Some(SecretToken::new("mk_live_test_token"))).unwrap();
    let events = client.list_events().expect("list_events 200");
    assert_eq!(events.events.len(), 2);
    assert_eq!(events.events[0].id, "evt_contract_01");
    assert_eq!(events.events[1].status, "ended");
    let raw_req = h.join().unwrap();
    assert!(
        raw_req
            .to_ascii_lowercase()
            .contains("authorization: bearer mk_live_test_token")
    );

    let empty: EventsListResponse =
        serde_json::from_value(events_fix["empty_response"]["body"].clone()).unwrap();
    assert!(empty.events.is_empty());
    let fwd: EventsListResponse =
        serde_json::from_value(events_fix["forward_compatible_wire_sample"].clone()).unwrap();
    assert_eq!(fwd.events.len(), 1);

    // 2. queue_host_requests_200.json
    let host_fix = load_fixture("queue_host_requests_200.json");
    let (base, h) = spawn_one_shot_server(MockResponse {
        status: 200,
        headers: headers_from_json(&host_fix["response"]["headers"]),
        body: host_fix["response"]["body"].to_string(),
    });
    let client = MicupClient::new(&base, Some(SecretToken::new("mk_live_req_read"))).unwrap();
    match client.poll_host_requests("evt_contract_01", None).unwrap() {
        PollOutcome::Updated {
            queue_version,
            body,
        } => {
            assert_eq!(queue_version, 7);
            assert_eq!(body.requests.len(), 6);
            assert_eq!(body.current_round, 2);
        }
        other => panic!("expected Updated, got {other:?}"),
    }
    let _ = h.join();
    let fwd_req: HostRequestsResponse =
        serde_json::from_value(host_fix["forward_compatible_wire_sample"].clone()).unwrap();
    assert_eq!(fwd_req.requests.len(), 1);

    // 3. queue_public_200.json
    let pub_fix = load_fixture("queue_public_200.json");
    let (base, h) = spawn_one_shot_server(MockResponse {
        status: 200,
        headers: headers_from_json(&pub_fix["response"]["headers"]),
        body: pub_fix["response"]["body"].to_string(),
    });
    let client = MicupClient::new(&base, None).unwrap();
    match client.poll_public_queue("evt_contract_01", None).unwrap() {
        PollOutcome::Updated {
            queue_version,
            body,
        } => {
            assert_eq!(queue_version, 7);
            assert_eq!(body.queue.len(), 2);
            assert_eq!(body.queue[0].status, "up_next");
        }
        other => panic!("expected Updated, got {other:?}"),
    }
    let _ = h.join();

    // 4. queue_poll_204.json
    let poll_fix = load_fixture("queue_poll_204.json");
    for case in poll_fix["cases"].as_array().unwrap() {
        let status = case["response"]["status"].as_u64().unwrap() as u16;
        let body = if status == 204 {
            String::new()
        } else {
            host_fix["response"]["body"].to_string()
        };
        let (base, h) = spawn_one_shot_server(MockResponse {
            status,
            headers: headers_from_json(&case["response"]["headers"]),
            body,
        });
        let client = MicupClient::new(&base, Some(SecretToken::new("mk_live_poll"))).unwrap();
        let path = case["request"]["path"].as_str().unwrap();
        if path.contains("/requests?") {
            let since = if path.ends_with("=7") { 7 } else { 6 };
            let out = client
                .poll_host_requests("evt_contract_01", Some(since))
                .unwrap();
            if status == 204 {
                assert!(matches!(out, PollOutcome::Unchanged { queue_version: 7 }));
            } else {
                assert!(matches!(
                    out,
                    PollOutcome::Updated {
                        queue_version: 7,
                        ..
                    }
                ));
            }
        } else {
            let out = client
                .poll_public_queue("evt_contract_01", Some(7))
                .unwrap();
            assert!(matches!(out, PollOutcome::Unchanged { queue_version: 7 }));
        }
        let _ = h.join();
    }

    // 5. request_status_mutations.json
    let mut_fix = load_fixture("request_status_mutations.json");
    for m in mut_fix["mutations"].as_array().unwrap() {
        let (base, h) = spawn_one_shot_server(MockResponse {
            status: m["response"]["status"].as_u64().unwrap() as u16,
            headers: headers_from_json(&m["response"]["headers"]),
            body: m["response"]["expected_fields"].to_string(),
        });
        let client = MicupClient::new(&base, Some(SecretToken::new("mk_live_write"))).unwrap();
        let key = m["request"]["headers"]["Idempotency-Key"].as_str();
        let patch = RequestStatusPatch {
            status: m["request"]["body"]["status"].as_str().unwrap().to_string(),
            decline_reason: m["request"]["body"]["decline_reason"]
                .as_str()
                .map(str::to_string),
            played_disc: None,
            played_brand: None,
            performed_at: None,
            expected_queue_version: m["request"]["body"]["expected_queue_version"].as_i64(),
            ..Default::default()
        };
        let res = client
            .patch_request_status("evt_contract_01", "req_contract_03", &patch, key)
            .expect("status mutation");
        assert!(res.queue_version.is_some());
        assert_eq!(
            res.body.status,
            m["response"]["expected_fields"]["status"].as_str().unwrap()
        );
        let raw_req = h.join().unwrap();
        if let Some(k) = key {
            assert!(
                raw_req
                    .to_ascii_lowercase()
                    .contains(&format!("idempotency-key: {}", k.to_ascii_lowercase()))
            );
        }
    }

    // 6. queue_reorder_200.json
    let reorder_fix = load_fixture("queue_reorder_200.json");
    let (base, h) = spawn_one_shot_server(MockResponse {
        status: 200,
        headers: headers_from_json(&reorder_fix["response"]["headers"]),
        body: reorder_fix["response"]["body"].to_string(),
    });
    let client = MicupClient::new(&base, Some(SecretToken::new("mk_live_write"))).unwrap();
    let res = client
        .reorder_requests(
            "evt_contract_01",
            &ReorderPayload {
                order: vec!["req_contract_02".to_string(), "req_contract_01".to_string()],
                expected_queue_version: Some(10),
            },
            Some("11111111-2222-4333-8444-555555555504"),
        )
        .expect("reorder 200");
    assert_eq!(res.queue_version, Some(11));
    assert_eq!(res.body.status, "ok");
    let _ = h.join();

    // 7. conflicts_and_idempotency.json (version_conflicts + idempotent_replays + idempotency_conflicts)
    let conflict_fix = load_fixture("conflicts_and_idempotency.json");
    for vc in conflict_fix["version_conflicts"].as_array().unwrap() {
        let (base, h) = spawn_one_shot_server(MockResponse {
            status: 409,
            headers: headers_from_json(&vc["response"]["headers"]),
            body: vc["response"]["body"].to_string(),
        });
        let client = MicupClient::new(&base, Some(SecretToken::new("mk_live_write"))).unwrap();
        let method = vc["request"]["method"].as_str().unwrap();
        let err = if method == "PATCH" {
            client
                .patch_request_status(
                    "evt_contract_01",
                    "req_contract_01",
                    &RequestStatusPatch {
                        status: "completed".to_string(),
                        decline_reason: None,
                        played_disc: None,
                        played_brand: None,
                        performed_at: None,
                        expected_queue_version: Some(7),
                        ..Default::default()
                    },
                    None,
                )
                .unwrap_err()
        } else {
            client
                .reorder_requests(
                    "evt_contract_01",
                    &ReorderPayload {
                        order: vec!["req_contract_01".to_string()],
                        expected_queue_version: Some(7),
                    },
                    None,
                )
                .unwrap_err()
        };
        assert!(matches!(
            err,
            ClientError::QueueVersionConflict {
                expected: 7,
                current: 11,
                header_version: Some(11)
            }
        ));
        let _ = h.join();
    }
    for replay in conflict_fix["idempotent_replays"].as_array().unwrap() {
        let method = replay["request"]["method"].as_str().unwrap();
        let body = if method == "PATCH" {
            replay["response"]["expected_fields"].to_string()
        } else {
            replay["response"]["body"].to_string()
        };
        let (base, h) = spawn_one_shot_server(MockResponse {
            status: 200,
            headers: headers_from_json(&replay["response"]["headers"]),
            body,
        });
        let client = MicupClient::new(&base, Some(SecretToken::new("mk_live_write"))).unwrap();
        let key = replay["request"]["headers"]["Idempotency-Key"].as_str();
        if method == "PATCH" {
            let res = client
                .patch_request_status(
                    "evt_contract_01",
                    "req_contract_03",
                    &RequestStatusPatch {
                        status: "accepted".to_string(),
                        decline_reason: None,
                        played_disc: None,
                        played_brand: None,
                        performed_at: None,
                        expected_queue_version: Some(7),
                        ..Default::default()
                    },
                    key,
                )
                .expect("idempotent patch replay");
            assert_eq!(res.queue_version, Some(8));
            assert_eq!(res.body.status, "accepted");
        } else {
            let res = client
                .reorder_requests(
                    "evt_contract_01",
                    &ReorderPayload {
                        order: vec!["req_contract_02".to_string(), "req_contract_01".to_string()],
                        expected_queue_version: Some(10),
                    },
                    key,
                )
                .expect("idempotent reorder replay");
            assert_eq!(res.queue_version, Some(11));
            assert_eq!(res.body.status, "ok");
        }
        let _ = h.join();
    }
    for ic in conflict_fix["idempotency_conflicts"].as_array().unwrap() {
        let (base, h) = spawn_one_shot_server(MockResponse {
            status: 409,
            headers: headers_from_json(&ic["response"]["headers"]),
            body: ic["response"]["body"].to_string(),
        });
        let client = MicupClient::new(&base, Some(SecretToken::new("mk_live_write"))).unwrap();
        let method = ic["request"]["method"].as_str().unwrap();
        let key = ic["request"]["headers"]["Idempotency-Key"].as_str();
        let err = if method == "PATCH" {
            client
                .patch_request_status(
                    "evt_contract_01",
                    "req_contract_03",
                    &RequestStatusPatch {
                        status: "completed".to_string(),
                        decline_reason: None,
                        played_disc: None,
                        played_brand: None,
                        performed_at: None,
                        expected_queue_version: Some(7),
                        ..Default::default()
                    },
                    key,
                )
                .unwrap_err()
        } else {
            client
                .reorder_requests(
                    "evt_contract_01",
                    &ReorderPayload {
                        order: vec!["req_contract_01".to_string()],
                        expected_queue_version: Some(10),
                    },
                    key,
                )
                .unwrap_err()
        };
        assert!(matches!(err, ClientError::IdempotencyKeyConflict));
        let _ = h.join();
    }

    // 8. developer_scope_failures_403.json
    let scope_fix = load_fixture("developer_scope_failures_403.json");
    for case in scope_fix["cases"].as_array().unwrap() {
        let expected_scope = case["response"]["body"]["required_scope"]
            .as_str()
            .unwrap()
            .to_string();
        let (base, h) = spawn_one_shot_server(MockResponse {
            status: 403,
            headers: headers_from_json(&case["response"]["headers"]),
            body: case["response"]["body"].to_string(),
        });
        let client = MicupClient::new(&base, Some(SecretToken::new("mk_live_limited"))).unwrap();
        let path = case["request"]["path"].as_str().unwrap();
        let method = case["request"]["method"].as_str().unwrap();
        let err = match (method, path) {
            ("GET", "/api/v1/events") => client.list_events().unwrap_err(),
            ("POST", "/api/v1/events") => client
                .create_event(&CreateEventPayload {
                    songbook_id: "sb_contract_01".to_string(),
                    name: "Test".to_string(),
                    venue_name: None,
                })
                .unwrap_err(),
            ("GET", p) if p.ends_with("/requests") => client
                .poll_host_requests("evt_contract_01", None)
                .unwrap_err(),
            ("PATCH", _) => client
                .patch_request_status(
                    "evt_contract_01",
                    "req_contract_01",
                    &RequestStatusPatch {
                        status: "completed".to_string(),
                        decline_reason: None,
                        played_disc: None,
                        played_brand: None,
                        performed_at: None,
                        expected_queue_version: Some(7),
                        ..Default::default()
                    },
                    None,
                )
                .unwrap_err(),
            ("POST", p) if p.ends_with("/reorder") => client
                .reorder_requests(
                    "evt_contract_01",
                    &ReorderPayload {
                        order: vec!["req_contract_01".to_string()],
                        expected_queue_version: Some(7),
                    },
                    None,
                )
                .unwrap_err(),
            ("POST", p) if p.ends_with("/songs") => client
                .create_song(
                    "sb_contract_01",
                    &CreateSongPayload {
                        artist: "Queen".to_string(),
                        title: "Bohemian Rhapsody".to_string(),
                        genre: None,
                        disc: None,
                        source: None,
                        location: None,
                    },
                )
                .unwrap_err(),
            ("POST", p) if p.ends_with("/pause") => {
                client.pause_event("evt_contract_01").unwrap_err()
            }
            ("POST", p) if p.ends_with("/resume") => {
                client.resume_event("evt_contract_01").unwrap_err()
            }
            _ => panic!("unhandled scope fixture route {method} {path}"),
        };
        assert!(
            matches!(err, ClientError::InsufficientScope { ref required_scope, .. } if required_scope == &expected_scope),
            "expected InsufficientScope({expected_scope}), got {err:?}"
        );
        let _ = h.join();
    }
}

#[test]
fn hc06_retry_after_backoff_401_5xx_and_pat_redaction() {
    let secret = SecretToken::new("mk_live_super_secret_pat_12345");
    assert!(!format!("{secret:?}").contains("mk_live_"));
    assert!(!format!("{secret}").contains("mk_live_"));

    assert!(matches!(
        MicupClient::new("http://micup.live/api/v1", Some(secret.clone())),
        Err(ClientError::InsecureBaseUrl)
    ));

    let (base, h) = spawn_one_shot_server(MockResponse {
        status: 401,
        headers: vec![],
        body: r#"{"error":"unauthorized"}"#.to_string(),
    });
    let client = MicupClient::new(&base, Some(secret)).unwrap();
    let err_401 = client.list_events().unwrap_err();
    assert!(matches!(err_401, ClientError::Unauthorized));
    assert!(!format!("{err_401:?}").contains("mk_live_"));
    let _ = h.join();

    let (base, h) = spawn_one_shot_server(MockResponse {
        status: 503,
        headers: vec![],
        body: r#"{"error":"service_unavailable"}"#.to_string(),
    });
    let client = MicupClient::new(&base, None).unwrap();
    assert!(matches!(
        client.list_events(),
        Err(ClientError::Retryable {
            status: 503,
            retry_after_secs: None
        })
    ));
    let _ = h.join();

    let (base, h) = spawn_one_shot_server(MockResponse {
        status: 429,
        headers: vec![("Retry-After".to_string(), "12".to_string())],
        body: r#"{"error":"rate_limited"}"#.to_string(),
    });
    let client = MicupClient::new(&base, None).unwrap();
    assert!(matches!(
        client.list_events(),
        Err(ClientError::Retryable {
            status: 429,
            retry_after_secs: Some(12)
        })
    ));
    let _ = h.join();

    assert_eq!(compute_backoff_ms(0, Some(12), 99), 12_000);
    let jittered = compute_backoff_ms(2, None, 123);
    assert!((4_000..4_500).contains(&jittered));
}
