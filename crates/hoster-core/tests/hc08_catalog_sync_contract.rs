use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use hoster_core::client::{
    CatalogImportManifest, CatalogImportTrack, ClientError, MAX_CATALOG_MANIFEST_BYTES,
    MicupClient, SecretToken, remap_location_prefix,
};
use hoster_core::library::identity::compute_song_id;
use hoster_core::store::{NewTrack, Store};

fn read_http_request(stream: &mut std::net::TcpStream) -> (String, String) {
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
            let headers_str = String::from_utf8_lossy(&buf[..pos]);
            for line in headers_str.lines() {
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
    let headers = String::from_utf8_lossy(&buf[..end]).into_owned();
    let body = String::from_utf8_lossy(&buf[end..]).into_owned();
    (headers, body)
}

fn write_json(stream: &mut std::net::TcpStream, status: u16, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

#[test]
fn hc08_presigned_s3_catalog_sync_additive_prune_and_failed_job_safety() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}/api/v1");
    let s3_url = format!("http://{addr}/s3-presigned/upload.json");
    let s3_url_clone = s3_url.clone();

    let s3_had_auth = Arc::new(Mutex::new(false));
    let s3_had_auth_clone = Arc::clone(&s3_had_auth);
    let captured_prune = Arc::new(Mutex::new(Vec::<bool>::new()));
    let captured_prune_clone = Arc::clone(&captured_prune);

    // Handle 2 full sync runs:
    // Run 1 (additive, prune_missing=false): init -> PUT -> complete -> poll(pending) -> poll(completed)
    // Run 2 (prune_missing=true, failed job): init -> PUT -> complete -> poll(failed)
    let server = thread::spawn(move || {
        let mut poll_calls = 0usize;
        for _ in 0..9 {
            let (mut stream, _) = listener.accept().expect("accept");
            let (headers, body) = read_http_request(&mut stream);
            let first_line = headers.lines().next().unwrap_or("");

            if first_line.starts_with("POST /api/v1/songbooks/sb_1/import-uploads") {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&body)
                    && let Some(p) = v["prune_missing"].as_bool()
                {
                    captured_prune_clone.lock().unwrap().push(p);
                }
                let job_id = if captured_prune_clone.lock().unwrap().len() == 1 {
                    "job_ok"
                } else {
                    "job_fail"
                };
                write_json(
                    &mut stream,
                    200,
                    &format!(r#"{{"job_id":"{job_id}","upload_url":"{s3_url_clone}"}}"#),
                );
            } else if first_line.starts_with("PUT /s3-presigned/upload.json") {
                if headers.to_ascii_lowercase().contains("authorization:") {
                    *s3_had_auth_clone.lock().unwrap() = true;
                }
                write_json(&mut stream, 200, r#"{"etag":"abc"}"#);
            } else if first_line.contains("/complete") {
                write_json(&mut stream, 200, r#"{"status":"queued"}"#);
            } else if first_line.starts_with("GET /api/v1/songbooks/sb_1/import-jobs/job_ok") {
                poll_calls += 1;
                if poll_calls == 1 {
                    write_json(&mut stream, 200, r#"{"id":"job_ok","status":"running"}"#);
                } else {
                    write_json(
                        &mut stream,
                        200,
                        r#"{"id":"job_ok","status":"completed","imported_count":1}"#,
                    );
                }
            } else if first_line.starts_with("GET /api/v1/songbooks/sb_1/import-jobs/job_fail") {
                write_json(
                    &mut stream,
                    200,
                    r#"{"id":"job_fail","status":"failed","error":"compiler rejected malformed row"}"#,
                );
            }
        }
    });

    // Seed local SQLite track to confirm failed remote job leaves local library intact.
    let store = Store::open_in_memory().expect("open store");
    store
        .upsert_track(&NewTrack {
            root_id: None,
            song_id: compute_song_id(
                "Queen",
                "Bohemian Rhapsody",
                "Rock",
                "SC8812-04",
                "",
                "Sound Choice",
            ),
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
        .expect("seed local track");

    let client = MicupClient::new(&base_url, Some(SecretToken::new("mk_live_catalog"))).unwrap();
    let track = CatalogImportTrack {
        artist: "Queen".to_string(),
        title: "Bohemian Rhapsody".to_string(),
        genre: "Rock".to_string(),
        disc: "SC8812-04".to_string(),
        source: "Sound Choice".to_string(),
        location: "/karaoke/SC8812-04 - Queen - Bohemian Rhapsody.zip".to_string(),
    };

    // 1. Additive sync succeeds after polling pending -> completed
    let ok_job = client
        .sync_songbook_catalog(
            "sb_1",
            &CatalogImportManifest {
                prune_missing: false,
                songs: vec![track.clone()],
            },
            5,
            Duration::from_millis(1),
        )
        .expect("additive sync succeeds");
    assert_eq!(ok_job.status, "completed");
    assert_eq!(ok_job.imported_count, Some(1));
    assert!(
        !*s3_had_auth.lock().unwrap(),
        "presigned S3 PUT must never send Bearer PAT"
    );

    // 2. Replacement sync with failed remote job returns ImportJobFailed and preserves local SQLite
    let err = client
        .sync_songbook_catalog(
            "sb_1",
            &CatalogImportManifest {
                prune_missing: true,
                songs: vec![track],
            },
            3,
            Duration::from_millis(1),
        )
        .unwrap_err();
    assert!(matches!(err, ClientError::ImportJobFailed { .. }));
    assert_eq!(store.list_tracks().unwrap().len(), 1);
    assert_eq!(*captured_prune.lock().unwrap(), vec![false, true]);
    server.join().unwrap();
}

#[test]
fn hc08_manifest_over_50_mib_is_rejected_preflight_and_prefix_remap_preserves_song_id() {
    // 1. > 50 MiB preflight rejection (unreachable port proves zero HTTP requests sent)
    let client = MicupClient::new("http://127.0.0.1:1/api/v1", None).unwrap();
    let big_location = "x".repeat(MAX_CATALOG_MANIFEST_BYTES + 1024);
    let err = client
        .sync_songbook_catalog(
            "sb_big",
            &CatalogImportManifest {
                prune_missing: false,
                songs: vec![CatalogImportTrack {
                    artist: "A".to_string(),
                    title: "B".to_string(),
                    genre: String::new(),
                    disc: String::new(),
                    source: String::new(),
                    location: big_location,
                }],
            },
            1,
            Duration::ZERO,
        )
        .unwrap_err();
    assert!(matches!(err, ClientError::ManifestTooLarge { .. }));

    // 2. Multi-machine path-prefix remap preserves canonical song_id
    let before_id = compute_song_id(
        "Queen",
        "Bohemian Rhapsody",
        "Rock",
        "SC8812-04",
        "",
        "Sound Choice",
    );
    let remapped = remap_location_prefix(
        "D:\\Karaoke\\Rock\\SC8812-04 - Queen - Bohemian Rhapsody.zip",
        "D:/Karaoke",
        "/Volumes/BackupDrive/Karaoke",
    );
    assert_eq!(
        remapped,
        "/Volumes/BackupDrive/Karaoke/Rock/SC8812-04 - Queen - Bohemian Rhapsody.zip"
    );
    let after_id = compute_song_id(
        "Queen",
        "Bohemian Rhapsody",
        "Rock",
        "SC8812-04",
        "",
        "Sound Choice",
    );
    assert_eq!(before_id, after_id);
}
