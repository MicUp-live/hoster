use reqwest::StatusCode;
use reqwest::blocking::Response;
use serde::de::DeserializeOwned;

use crate::client::types::PollOutcome;
use crate::client::{ApiErrorEnvelope, ClientError};

pub(super) fn parse_queue_version_header(resp: &Response) -> Option<i64> {
    resp.headers()
        .get("X-Queue-Version")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<i64>().ok())
}

pub(super) fn parse_poll_response<T: DeserializeOwned>(
    resp: Response,
) -> Result<PollOutcome<T>, ClientError> {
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

pub(super) fn decode_json_response<T: DeserializeOwned>(resp: Response) -> Result<T, ClientError> {
    if !resp.status().is_success() {
        return Err(map_error_response(resp));
    }
    resp.json::<T>()
        .map_err(|e| ClientError::Decode(e.to_string()))
}

pub(super) fn map_error_response(resp: Response) -> ClientError {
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
