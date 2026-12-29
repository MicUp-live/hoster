pub mod types;

use std::time::Duration;

use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use thiserror::Error;
use zeroize::Zeroize;

pub use types::*;
use types::{is_allowed_base_url, pct_encode};

pub const DEFAULT_API_BASE_URL: &str = "https://micup.live/api/v1";
pub const MAX_CATALOG_MANIFEST_BYTES: usize = 50 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("network transport error: {0}")]
    Transport(String),
    #[error("unauthorized (401): PAT expired or revoked")]
    Unauthorized,
    #[error("insufficient PAT scope (403): required_scope={required_scope} ({detail})")]
    InsufficientScope {
        required_scope: String,
        detail: String,
    },
    #[error("queue version conflict (409): expected={expected}, current={current}")]
    QueueVersionConflict {
        expected: i64,
        current: i64,
        header_version: Option<i64>,
    },
    #[error("idempotency key conflict (409): payload mismatch for reused key")]
    IdempotencyKeyConflict,
    #[error("retryable server error ({status}), retry_after_secs={retry_after_secs:?}")]
    Retryable {
        status: u16,
        retry_after_secs: Option<u64>,
    },
    #[error("unexpected HTTP {status}: {body}")]
    Http { status: u16, body: String },
    #[error("response JSON decode error: {0}")]
    Decode(String),
    #[error("catalog manifest size {size_bytes} bytes exceeds 50 MiB limit")]
    ManifestTooLarge { size_bytes: usize },
    #[error("catalog manifest must contain at least one song")]
    EmptyManifest,
    #[error("non-loopback base URL must use https://")]
    InsecureBaseUrl,
    #[error("catalog import job {job_id} failed: {reason}")]
    ImportJobFailed { job_id: String, reason: String },
    #[error("songbook pagination exceeded limit ({pages} pages)")]
    PaginationLimitExceeded { pages: usize },
}

#[derive(Deserialize)]
struct ApiErrorEnvelope {
    #[serde(default)]
    error: String,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    required_scope: String,
    #[serde(default)]
    expected_queue_version: Option<i64>,
    #[serde(default)]
    current_queue_version: Option<i64>,
    #[serde(default)]
    queue_version: Option<i64>,
}

/// Typed HTTP client for `micup.live/api/v1` obeying HC06 & HC08 wire contracts.
pub struct MicupClient {
    base_url: String,
    token: Option<SecretToken>,
    http: Client,
}

impl MicupClient {
    pub fn new(
        base_url: impl Into<String>,
        token: Option<SecretToken>,
    ) -> Result<Self, ClientError> {
        let base = base_url.into().trim().trim_end_matches('/').to_string();
        if !is_allowed_base_url(&base) {
            return Err(ClientError::InsecureBaseUrl);
        }
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| ClientError::Transport(e.to_string()))?;
        Ok(Self {
            base_url: base,
            token,
            http,
        })
    }

    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn list_events(&self) -> Result<EventsListResponse, ClientError> {
        let url = format!("{}/events", self.base_url);
        let resp = self.send_authed(self.http.get(&url))?;
        decode_json_response(resp)
    }

    pub fn poll_host_requests(
        &self,
        event_id: &str,
        since: Option<i64>,
    ) -> Result<PollOutcome<HostRequestsResponse>, ClientError> {
        let url = match since {
            Some(v) => format!(
                "{}/events/{}/requests?since={v}",
                self.base_url,
                pct_encode(event_id)
            ),
            None => format!("{}/events/{}/requests", self.base_url, pct_encode(event_id)),
        };
        let resp = self.send_authed(self.http.get(&url))?;
        parse_poll_response(resp)
    }

    pub fn poll_public_queue(
        &self,
        event_id: &str,
        since: Option<i64>,
    ) -> Result<PollOutcome<PublicQueueResponse>, ClientError> {
        let url = match since {
            Some(v) => format!(
                "{}/events/{}/queue?since={v}",
                self.base_url,
                pct_encode(event_id)
            ),
            None => format!("{}/events/{}/queue", self.base_url, pct_encode(event_id)),
        };
        let resp = self
            .http
            .get(&url)
            .send()
            .map_err(|e| ClientError::Transport(e.to_string()))?;
        parse_poll_response(resp)
    }

    pub fn patch_request_status(
        &self,
        event_id: &str,
        request_id: &str,
        patch: &RequestStatusPatch,
        idempotency_key: Option<&str>,
    ) -> Result<MutationResult<CloudRequest>, ClientError> {
        let url = format!(
            "{}/events/{}/requests/{}",
            self.base_url,
            pct_encode(event_id),
            pct_encode(request_id)
        );
        let mut req = self.http.patch(&url).json(patch);
        if let Some(key) = idempotency_key {
            req = req.header("Idempotency-Key", key);
        }
        let resp = self.send_authed(req)?;
        let queue_version = parse_queue_version_header(&resp);
        let body: CloudRequest = decode_json_response(resp)?;
        Ok(MutationResult {
            queue_version,
            body,
        })
    }

    pub fn create_host_walkup(
        &self,
        event_id: &str,
        payload: &CreateWalkupPayload,
        idempotency_key: &str,
    ) -> Result<MutationResult<CloudRequest>, ClientError> {
        let url = format!(
            "{}/events/{}/requests/walkups",
            self.base_url,
            pct_encode(event_id)
        );
        let resp = self.send_authed(
            self.http
                .post(url)
                .header("Idempotency-Key", idempotency_key)
                .json(payload),
        )?;
        let queue_version = parse_queue_version_header(&resp);
        let body: CloudRequest = decode_json_response(resp)?;
        if body.id != payload.request_id || queue_version.is_none() {
            return Err(ClientError::Decode(
                "walk-up response missing request identity or version".into(),
            ));
        }
        Ok(MutationResult {
            queue_version,
            body,
        })
    }

    pub fn reorder_requests(
        &self,
        event_id: &str,
        payload: &ReorderPayload,
        idempotency_key: Option<&str>,
    ) -> Result<MutationResult<ReorderResponse>, ClientError> {
        let url = format!(
            "{}/events/{}/requests/reorder",
            self.base_url,
            pct_encode(event_id)
        );
        let mut req = self.http.post(&url).json(payload);
        if let Some(key) = idempotency_key {
            req = req.header("Idempotency-Key", key);
        }
        let resp = self.send_authed(req)?;
        let queue_version = parse_queue_version_header(&resp);
        let body: ReorderResponse = decode_json_response(resp)?;
        Ok(MutationResult {
            queue_version,
            body,
        })
    }

    pub fn defer_request(
        &self,
        event_id: &str,
        request_id: &str,
        expected_queue_version: Option<i64>,
        idempotency_key: Option<&str>,
    ) -> Result<MutationResult<CloudRequest>, ClientError> {
        let url = format!(
            "{}/events/{}/requests/{}/defer",
            self.base_url,
            pct_encode(event_id),
            pct_encode(request_id)
        );
        let payload = DeferPayload {
            expected_queue_version,
        };
        let mut req = self.http.post(&url).json(&payload);
        if let Some(key) = idempotency_key {
            req = req.header("Idempotency-Key", key);
        }
        let resp = self.send_authed(req)?;
        let queue_version = parse_queue_version_header(&resp);
        let body: CloudRequest = decode_json_response(resp)?;
        Ok(MutationResult {
            queue_version,
            body,
        })
    }

    pub fn create_event(&self, payload: &CreateEventPayload) -> Result<CloudEvent, ClientError> {
        let url = format!("{}/events", self.base_url);
        let resp = self.send_authed(self.http.post(&url).json(payload))?;
        decode_json_response(resp)
    }

    pub fn pause_event(&self, event_id: &str) -> Result<serde_json::Value, ClientError> {
        let url = format!("{}/events/{}/pause", self.base_url, pct_encode(event_id));
        let resp = self.send_authed(self.http.post(&url))?;
        decode_json_response(resp)
    }

    pub fn resume_event(&self, event_id: &str) -> Result<serde_json::Value, ClientError> {
        let url = format!("{}/events/{}/resume", self.base_url, pct_encode(event_id));
        let resp = self.send_authed(self.http.post(&url))?;
        decode_json_response(resp)
    }

    pub fn end_event(
        &self,
        songbook_id: &str,
        event_id: &str,
    ) -> Result<serde_json::Value, ClientError> {
        let url = format!(
            "{}/songbooks/{}/events/{}/end",
            self.base_url,
            pct_encode(songbook_id),
            pct_encode(event_id)
        );
        let resp = self.send_authed(self.http.post(&url))?;
        decode_json_response(resp)
    }

    pub fn get_event_policies(&self, event_id: &str) -> Result<CloudShowPolicies, ClientError> {
        let url = format!("{}/events/{}", self.base_url, pct_encode(event_id));
        let resp = self.send_authed(self.http.get(&url))?;
        decode_json_response(resp)
    }

    pub fn update_event(
        &self,
        event_id: &str,
        patch: &serde_json::Value,
    ) -> Result<CloudEvent, ClientError> {
        let url = format!("{}/events/{}", self.base_url, pct_encode(event_id));
        let resp = self.send_authed(self.http.patch(&url).json(patch))?;
        decode_json_response(resp)
    }

    pub fn restart_event(
        &self,
        event_id: &str,
        clear_session: bool,
    ) -> Result<serde_json::Value, ClientError> {
        let url = format!("{}/events/{}/restart", self.base_url, pct_encode(event_id));
        let resp = self.send_authed(
            self.http
                .post(&url)
                .json(&serde_json::json!({ "clear_queue": clear_session })),
        )?;
        decode_json_response(resp)
    }

    pub fn list_songbooks(&self) -> Result<SongbooksListResponse, ClientError> {
        let url = format!("{}/songbooks", self.base_url);
        let resp = self.send_authed(self.http.get(&url))?;
        decode_json_response(resp)
    }

    /// Pulls all songs for a songbook using cursor pagination (`X-Next-Cursor`) so
    /// 10k-100k track catalogs never truncate on secondary booth laptops (US06, HC08).
    pub fn list_songbook_songs(&self, songbook_id: &str) -> Result<Vec<CloudSong>, ClientError> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..500 {
            let url = match cursor.as_deref() {
                Some(c) => format!(
                    "{}/songbooks/{}/songs?limit=1000&cursor={}",
                    self.base_url,
                    pct_encode(songbook_id),
                    pct_encode(c)
                ),
                None => format!(
                    "{}/songbooks/{}/songs?limit=1000",
                    self.base_url,
                    pct_encode(songbook_id)
                ),
            };
            let resp = self.send_authed(self.http.get(&url))?;
            let next_cursor = resp
                .headers()
                .get("X-Next-Cursor")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let page: Vec<CloudSong> = decode_json_response(resp)?;
            all.extend(page);
            match next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(all),
            }
        }
        Err(ClientError::PaginationLimitExceeded { pages: 500 })
    }

    pub fn get_latest_import_job(&self, songbook_id: &str) -> Result<ImportJobStatus, ClientError> {
        let url = format!(
            "{}/songbooks/{}/import-jobs/latest",
            self.base_url,
            pct_encode(songbook_id)
        );
        let resp = self.send_authed(self.http.get(&url))?;
        decode_json_response(resp)
    }

    pub fn create_song(
        &self,
        songbook_id: &str,
        payload: &CreateSongPayload,
    ) -> Result<CloudSong, ClientError> {
        let url = format!(
            "{}/songbooks/{}/songs",
            self.base_url,
            pct_encode(songbook_id)
        );
        let resp = self.send_authed(self.http.post(&url).json(payload))?;
        decode_json_response(resp)
    }

    /// Executes the presigned S3 bulk catalog sync workflow matching `../server` (HC08).
    pub fn sync_songbook_catalog(
        &self,
        songbook_id: &str,
        manifest: &CatalogImportManifest,
        max_poll_attempts: usize,
        poll_interval: Duration,
    ) -> Result<ImportJobStatus, ClientError> {
        if manifest.songs.is_empty() {
            return Err(ClientError::EmptyManifest);
        }
        let manifest_bytes =
            serde_json::to_vec(manifest).map_err(|e| ClientError::Decode(e.to_string()))?;
        if manifest_bytes.len() > MAX_CATALOG_MANIFEST_BYTES {
            return Err(ClientError::ManifestTooLarge {
                size_bytes: manifest_bytes.len(),
            });
        }

        let sb = pct_encode(songbook_id);
        let init_url = format!("{}/songbooks/{sb}/import-uploads", self.base_url);
        let init_resp = self.send_authed(self.http.post(&init_url).json(&serde_json::json!({
            "total_songs": manifest.songs.len(),
            "size": manifest_bytes.len(),
            "prune_missing": manifest.prune_missing,
        })))?;
        let upload: ImportUploadResponse = decode_json_response(init_resp)?;
        let job_id = upload.job.id;

        if !is_allowed_base_url(&upload.upload_url) {
            return Err(ClientError::InsecureBaseUrl);
        }
        // Presigned S3 PUT must NOT carry our micup.live Bearer token and uses a 180s upload timeout.
        let put_resp = self
            .http
            .put(&upload.upload_url)
            .timeout(Duration::from_secs(180))
            .header("Content-Type", "application/json")
            .body(manifest_bytes)
            .send()
            .map_err(|e| ClientError::Transport(e.to_string()))?;
        if !put_resp.status().is_success() {
            return Err(map_error_response(put_resp));
        }

        let jid = pct_encode(&job_id);
        let complete_url = format!(
            "{}/songbooks/{sb}/import-jobs/{jid}/complete",
            self.base_url
        );
        let complete_resp =
            self.send_authed(self.http.post(&complete_url).json(&serde_json::json!({
                "prune_missing": manifest.prune_missing,
            })))?;
        if !complete_resp.status().is_success() {
            return Err(map_error_response(complete_resp));
        }

        let status_url = format!("{}/songbooks/{sb}/import-jobs/{jid}", self.base_url);
        for attempt in 0..max_poll_attempts.max(1) {
            let status_resp = self.send_authed(self.http.get(&status_url))?;
            let job: ImportJobStatus = decode_json_response(status_resp)?;
            match job.status.as_str() {
                "completed" | "succeeded" => return Ok(job),
                "failed" | "error" => {
                    return Err(ClientError::ImportJobFailed {
                        job_id: job.id,
                        reason: job
                            .error
                            .unwrap_or_else(|| "catalog compilation failed".to_string()),
                    });
                }
                _ => {
                    if attempt + 1 < max_poll_attempts && !poll_interval.is_zero() {
                        std::thread::sleep(poll_interval);
                    }
                }
            }
        }

        Err(ClientError::ImportJobFailed {
            job_id,
            reason: "timed out waiting for import job completion".to_string(),
        })
    }

    fn send_authed(
        &self,
        mut req: reqwest::blocking::RequestBuilder,
    ) -> Result<Response, ClientError> {
        if let Some(ref tok) = self.token
            && !tok.is_empty()
        {
            let mut raw = format!("Bearer {}", tok.expose());
            let mut hv = HeaderValue::from_str(&raw)
                .map_err(|e| ClientError::Transport(format!("invalid PAT header: {e}")))?;
            hv.set_sensitive(true);
            raw.zeroize();
            req = req.header(AUTHORIZATION, hv);
        }
        req.send()
            .map_err(|e| ClientError::Transport(e.to_string()))
    }
}

fn parse_queue_version_header(resp: &Response) -> Option<i64> {
    resp.headers()
        .get("X-Queue-Version")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<i64>().ok())
}

fn parse_poll_response<T: DeserializeOwned>(resp: Response) -> Result<PollOutcome<T>, ClientError> {
    let status = resp.status();
    if status == StatusCode::NO_CONTENT {
        let queue_version = parse_queue_version_header(&resp).unwrap_or(0);
        return Ok(PollOutcome::Unchanged { queue_version });
    }
    if !status.is_success() {
        return Err(map_error_response(resp));
    }
    let header_version = parse_queue_version_header(&resp);
    let body: T = decode_json_response(resp)?;
    Ok(PollOutcome::Updated {
        queue_version: header_version.unwrap_or(0),
        body,
    })
}

fn decode_json_response<T: DeserializeOwned>(resp: Response) -> Result<T, ClientError> {
    if !resp.status().is_success() {
        return Err(map_error_response(resp));
    }
    resp.json::<T>()
        .map_err(|e| ClientError::Decode(e.to_string()))
}

fn map_error_response(resp: Response) -> ClientError {
    let status = resp.status();
    let header_version = parse_queue_version_header(&resp);
    let retry_after_secs = resp
        .headers()
        .get("Retry-After")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());

    let text = resp.text().unwrap_or_default();

    if status == StatusCode::UNAUTHORIZED {
        return ClientError::Unauthorized;
    }
    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        return ClientError::Retryable {
            status: status.as_u16(),
            retry_after_secs,
        };
    }

    if let Ok(env) = serde_json::from_str::<ApiErrorEnvelope>(&text) {
        if status == StatusCode::FORBIDDEN && env.error == "insufficient_scope" {
            return ClientError::InsufficientScope {
                required_scope: env.required_scope,
                detail: env.detail,
            };
        }
        if status == StatusCode::CONFLICT {
            if env.error == "queue_version_conflict" {
                return ClientError::QueueVersionConflict {
                    expected: env.expected_queue_version.unwrap_or(0),
                    current: env
                        .current_queue_version
                        .or(env.queue_version)
                        .or(header_version)
                        .unwrap_or(0),
                    header_version,
                };
            }
            if env.error == "idempotency_key_conflict" {
                return ClientError::IdempotencyKeyConflict;
            }
        }
    }

    let body = if text.len() > 512 {
        let mut end = 512;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &text[..end])
    } else {
        text
    };
    ClientError::Http {
        status: status.as_u16(),
        body,
    }
}
