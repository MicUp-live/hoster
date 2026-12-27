use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use hoster_core::stage::StageMediaRegistry;
use tauri::http::{Method, Request, Response, StatusCode, header};

const MAX_CHUNK_BYTES: u64 = 4 * 1024 * 1024;

/// Handles `stage-media://localhost/<128-bit-ephemeral-token>` (and `stage-media://<token>`)
/// with HTTP `206 Partial Content` byte-range streaming for muted `<video>` playback (HC04).
pub fn handle_stage_media_request(
    registry: &Arc<StageMediaRegistry>,
    request: &Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    let method = request.method();
    if *method != Method::GET && *method != Method::HEAD {
        return Response::builder()
            .status(StatusCode::METHOD_NOT_ALLOWED)
            .header(header::ALLOW, "GET, HEAD")
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .body(Vec::new())
            .expect("static 405 response");
    }

    let token = extract_token(request.uri());
    let Some(path) = registry.resolve(token) else {
        return not_found();
    };

    let Ok(mut file) = File::open(&path) else {
        return not_found();
    };
    let Ok(meta) = file.metadata() else {
        return not_found();
    };
    if !meta.is_file() {
        return not_found();
    }
    let total_len = meta.len();
    let mime = guess_video_mime(&path);
    let is_head = *method == Method::HEAD;

    if let Some(range_header) = request
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
    {
        let Some((start, end)) = parse_byte_range(range_header, total_len) else {
            return range_not_satisfiable(total_len);
        };
        let chunk_len = (end - start + 1).min(MAX_CHUNK_BYTES);
        let actual_end = start + chunk_len - 1;
        let body = if is_head {
            Vec::new()
        } else {
            let mut buf = vec![0u8; chunk_len as usize];
            if file.seek(SeekFrom::Start(start)).is_err() || file.read_exact(&mut buf).is_err() {
                return not_found();
            }
            buf
        };
        return Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{actual_end}/{total_len}"),
            )
            .header(header::CONTENT_LENGTH, chunk_len.to_string())
            .body(body)
            .unwrap_or_else(|_| not_found());
    }

    if is_head {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header(header::CONTENT_LENGTH, total_len.to_string())
            .body(Vec::new())
            .unwrap_or_else(|_| not_found());
    }

    // Bound un-ranged GET responses so multi-GB HD videos are never read wholesale into RAM.
    if total_len > MAX_CHUNK_BYTES {
        let mut buf = vec![0u8; MAX_CHUNK_BYTES as usize];
        if file.read_exact(&mut buf).is_err() {
            return not_found();
        }
        let actual_end = MAX_CHUNK_BYTES - 1;
        return Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header(
                header::CONTENT_RANGE,
                format!("bytes 0-{actual_end}/{total_len}"),
            )
            .header(header::CONTENT_LENGTH, buf.len().to_string())
            .body(buf)
            .unwrap_or_else(|_| not_found());
    }

    let mut buf = Vec::with_capacity(total_len as usize);
    if file.read_to_end(&mut buf).is_err() {
        return not_found();
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CONTENT_LENGTH, buf.len().to_string())
        .body(buf)
        .unwrap_or_else(|_| not_found())
}

fn extract_token(uri: &tauri::http::Uri) -> &str {
    let host = uri.host().unwrap_or("");
    let path_tok = uri
        .path()
        .trim_start_matches('/')
        .split('/')
        .next()
        .unwrap_or("");
    if host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || host.eq_ignore_ascii_case("stage-media.localhost")
    {
        path_tok
    } else {
        host
    }
}

fn parse_byte_range(header_val: &str, total_len: u64) -> Option<(u64, u64)> {
    if total_len == 0 {
        return None;
    }
    let spec = header_val.trim().strip_prefix("bytes=")?;
    // Reject multi-range specs for simplicity & predictable bounded buffers.
    if spec.contains(',') {
        return None;
    }
    let (start_s, end_s) = spec.split_once('-')?;
    let start_s = start_s.trim();
    let end_s = end_s.trim();

    if start_s.is_empty() {
        // Suffix byte range: `bytes=-N`
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total_len.saturating_sub(suffix);
        return Some((start, total_len - 1));
    }

    let start: u64 = start_s.parse().ok()?;
    if start >= total_len {
        return None;
    }
    let end = if end_s.is_empty() {
        total_len - 1
    } else {
        end_s.parse::<u64>().ok()?.min(total_len - 1)
    };
    (start <= end).then_some((start, end))
}

fn guess_video_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        _ => "application/octet-stream",
    }
}

fn not_found() -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Vec::new())
        .expect("static 404 response")
}

fn range_not_satisfiable(total_len: u64) -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::RANGE_NOT_SATISFIABLE)
        .header(header::CONTENT_RANGE, format!("bytes */{total_len}"))
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Vec::new())
        .expect("static 416 response")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_media_protocol_handles_ranges_head_404_405_and_416() {
        let dir = std::env::temp_dir().join(format!("micup-proto-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file_path = dir.join("sample.mp4");
        std::fs::write(&file_path, b"0123456789abcdef").unwrap();

        let registry = Arc::new(StageMediaRegistry::new());
        let token = registry.rotate_token(&file_path);

        // 1. Explicit 206 range via Windows/WebView2-compatible localhost URL
        let req = Request::builder()
            .method(Method::GET)
            .uri(format!("stage-media://localhost/{token}"))
            .header(header::RANGE, "bytes=2-5")
            .body(Vec::new())
            .unwrap();
        let resp = handle_stage_media_request(&registry, &req);
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(resp.body(), b"2345");
        assert_eq!(
            resp.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 2-5/16"
        );
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert_eq!(
            resp.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
            "nosniff"
        );

        // 2. Suffix range bytes=-4
        let suffix_req = Request::builder()
            .method(Method::GET)
            .uri(format!("stage-media://localhost/{token}"))
            .header(header::RANGE, "bytes=-4")
            .body(Vec::new())
            .unwrap();
        let suffix_resp = handle_stage_media_request(&registry, &suffix_req);
        assert_eq!(suffix_resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(suffix_resp.body(), b"cdef");

        // 3. Unsatisfiable range -> 416
        let bad_range = Request::builder()
            .method(Method::GET)
            .uri(format!("stage-media://localhost/{token}"))
            .header(header::RANGE, "bytes=999-1000")
            .body(Vec::new())
            .unwrap();
        let bad_resp = handle_stage_media_request(&registry, &bad_range);
        assert_eq!(bad_resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            bad_resp.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes */16"
        );

        // 4. HEAD returns 0-byte body with full Content-Length
        let head_req = Request::builder()
            .method(Method::HEAD)
            .uri(format!("stage-media://localhost/{token}"))
            .body(Vec::new())
            .unwrap();
        let head_resp = handle_stage_media_request(&registry, &head_req);
        assert_eq!(head_resp.status(), StatusCode::OK);
        assert!(head_resp.body().is_empty());
        assert_eq!(
            head_resp.headers().get(header::CONTENT_LENGTH).unwrap(),
            "16"
        );

        // 5. POST rejected with 405
        let post_req = Request::builder()
            .method(Method::POST)
            .uri(format!("stage-media://localhost/{token}"))
            .body(Vec::new())
            .unwrap();
        let post_resp = handle_stage_media_request(&registry, &post_req);
        assert_eq!(post_resp.status(), StatusCode::METHOD_NOT_ALLOWED);

        // 6. Rotated/stale token -> 404
        let _new_token = registry.rotate_token(&file_path);
        let stale_resp = handle_stage_media_request(&registry, &req);
        assert_eq!(stale_resp.status(), StatusCode::NOT_FOUND);

        // 7. Directory path rejected with 404
        let dir_token = registry.rotate_token(&dir);
        let dir_req = Request::builder()
            .method(Method::GET)
            .uri(format!("stage-media://localhost/{dir_token}"))
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            handle_stage_media_request(&registry, &dir_req).status(),
            StatusCode::NOT_FOUND
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
