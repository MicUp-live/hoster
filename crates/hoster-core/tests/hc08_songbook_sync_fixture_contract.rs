use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use hoster_core::client::{CatalogImportManifest, ClientError, MicupClient, SecretToken};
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
    }
    workspace_root.join("../server/testdata/contracts")
}

#[test]
fn hc08_songbook_sync_fixture_push_pull_cursor_pagination_and_scope_denials() {
    let fixture_path = fixtures_dir().join("songbook_sync.json");
    let raw = fs::read_to_string(&fixture_path).expect("read songbook_sync.json fixture");
    let fx: Value = serde_json::from_str(&raw).expect("parse songbook_sync.json");

    let sb_id = fx["songbook_id"].as_str().unwrap().to_string();
    let manifest: CatalogImportManifest = serde_json::from_value(fx["manifest"].clone()).unwrap();
    let page1_body =
        serde_json::to_string(&fx["list_songs_pages"][0]["response"]["expected_songs"]).unwrap();
    let page2_body =
        serde_json::to_string(&fx["list_songs_pages"][1]["response"]["expected_songs"]).unwrap();
    let complete_body =
        serde_json::to_string(&fx["complete_upload"]["response"]["sample_body"]).unwrap();
    let scope_read_403 =
        serde_json::to_string(&fx["scope_denials"][0]["response"]["body"]).unwrap();
    let scope_write_403 =
        serde_json::to_string(&fx["scope_denials"][1]["response"]["body"]).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}/api/v1");
    let s3_url = format!("http://{addr}/s3-put");

    let mut upload_sample = fx["import_upload"]["response"]["sample_body"].clone();
    upload_sample["upload_url"] = Value::String(s3_url);
    let upload_body = serde_json::to_string(&upload_sample).unwrap();

    thread::spawn(move || {
        for _ in 0..9 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            let is_write_denied =
                req.contains("mk_live_contract_catalogs_read") && first.contains("/import-uploads");
            let is_read_denied = req.contains("mk_live_contract_default_only");

            let (status, headers, body) = if is_write_denied {
                (403, vec![], scope_write_403.clone())
            } else if is_read_denied {
                (403, vec![], scope_read_403.clone())
            } else if first.starts_with("PUT /s3-put") {
                (200, vec![], String::new())
            } else if first.contains("/import-uploads") {
                (200, vec![], upload_body.clone())
            } else if first.contains("/complete")
                || first.contains("/import-jobs/latest")
                || first.contains("/import-jobs/job_contract_sync_01")
            {
                (200, vec![], complete_body.clone())
            } else if first.contains("cursor=2") {
                (200, vec![("X-Total-Count", "3")], page2_body.clone())
            } else if first.contains("/songs") {
                (
                    200,
                    vec![("X-Total-Count", "3"), ("X-Next-Cursor", "2")],
                    page1_body.clone(),
                )
            } else {
                (404, vec![], "{}".to_string())
            };

            let mut resp = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n",
                body.len()
            );
            for (k, v) in headers {
                resp.push_str(&format!("{k}: {v}\r\n"));
            }
            resp.push_str("\r\n");
            resp.push_str(&body);
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    // 1. Presigned push + latest job check
    let full_client = MicupClient::new(
        base_url.clone(),
        Some(SecretToken::new("mk_live_contract_hoster_full")),
    )
    .unwrap();
    let job = full_client
        .sync_songbook_catalog(&sb_id, &manifest, 3, Duration::from_millis(10))
        .unwrap();
    assert_eq!(job.status, "completed");

    let latest = full_client.get_latest_import_job(&sb_id).unwrap();
    assert_eq!(latest.status, "completed");

    // 2. Paginated pull preserving host-private `location` across X-Next-Cursor pages
    let pulled = full_client.list_songbook_songs(&sb_id).unwrap();
    assert_eq!(pulled.len(), 3);
    assert!(pulled.iter().all(|s| !s.location.is_empty()));

    // 3. Scope denials (403 catalogs:read & catalogs:write)
    let default_only = MicupClient::new(
        base_url.clone(),
        Some(SecretToken::new("mk_live_contract_default_only")),
    )
    .unwrap();
    let err_read = default_only.list_songbook_songs(&sb_id).unwrap_err();
    assert!(matches!(
        err_read,
        ClientError::InsufficientScope { required_scope, .. } if required_scope == "catalogs:read"
    ));

    let read_only = MicupClient::new(
        base_url,
        Some(SecretToken::new("mk_live_contract_catalogs_read")),
    )
    .unwrap();
    let err_write = read_only
        .sync_songbook_catalog(&sb_id, &manifest, 1, Duration::from_millis(10))
        .unwrap_err();
    assert!(matches!(
        err_write,
        ClientError::InsufficientScope { required_scope, .. } if required_scope == "catalogs:write"
    ));
}
