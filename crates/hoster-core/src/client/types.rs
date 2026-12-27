use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Zeroize-on-drop wrapper for `mk_live_` Personal Access Tokens with redacted `Debug`/`Display` (HC06).
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SecretToken(String);

impl SecretToken {
    #[must_use]
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    #[must_use]
    pub fn expose(&self) -> &str {
        self.0.trim()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }
}

impl fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretToken(\"[REDACTED]\")")
    }
}

impl fmt::Display for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollOutcome<T> {
    Unchanged { queue_version: i64 },
    Updated { queue_version: i64, body: T },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EventsListResponse {
    #[serde(default)]
    pub events: Vec<CloudEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudEvent {
    pub id: String,
    #[serde(default)]
    pub songbook_id: String,
    #[serde(default)]
    pub venue_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub join_code: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub queue_version: i64,
    #[serde(default)]
    pub recurring: bool,
    #[serde(default)]
    pub tip_url: Option<String>,
    #[serde(default)]
    pub announcement: Option<String>,
    #[serde(default)]
    pub rotation_mode: String,
    #[serde(default)]
    pub auto_accept: bool,
    #[serde(default)]
    pub submission_delay: i64,
    #[serde(default)]
    pub max_active_per_singer: i64,
    #[serde(default)]
    pub allow_key_change: bool,
    #[serde(default)]
    pub current_round: i64,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub ended_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HostRequestsResponse {
    #[serde(default)]
    pub requests: Vec<CloudRequest>,
    #[serde(default)]
    pub current_round: i64,
    #[serde(default)]
    pub queue_version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CloudRequest {
    pub id: String,
    #[serde(default)]
    pub event_id: String,
    #[serde(default)]
    pub songbook_id: String,
    #[serde(default)]
    pub song_id: Option<String>,
    #[serde(default)]
    pub song_title: String,
    #[serde(default)]
    pub song_artist: String,
    #[serde(default)]
    pub singer_name: String,
    #[serde(default)]
    pub key_change: i8,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub decline_reason: Option<String>,
    #[serde(default)]
    pub video_url: Option<String>,
    #[serde(default)]
    pub played_disc: Option<String>,
    #[serde(default)]
    pub played_brand: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub rank: i64,
    #[serde(default)]
    pub round: i64,
    #[serde(default)]
    pub singer_turn: i64,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub performed_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PublicQueueResponse {
    pub event_id: String,
    #[serde(default)]
    pub event_name: String,
    #[serde(default)]
    pub venue_name: String,
    #[serde(default)]
    pub join_code: String,
    #[serde(default)]
    pub event_status: String,
    #[serde(default)]
    pub songbook_id: String,
    #[serde(default)]
    pub announcement: Option<String>,
    #[serde(default)]
    pub rotation_mode: String,
    #[serde(default)]
    pub current_round: i64,
    #[serde(default)]
    pub queue_version: i64,
    #[serde(default)]
    pub queue: Vec<PublicQueueItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PublicQueueItem {
    pub id: String,
    pub singer_name: String,
    pub song_title: String,
    pub song_artist: String,
    #[serde(default)]
    pub key_change: i8,
    pub status: String,
    #[serde(default)]
    pub rank: i64,
    #[serde(default)]
    pub round: i64,
    #[serde(default)]
    pub singer_turn: i64,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequestStatusPatch {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decline_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub played_disc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub played_brand: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub performed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_queue_version: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReorderPayload {
    pub order: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_queue_version: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeferPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_queue_version: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReorderResponse {
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateEventPayload {
    pub songbook_id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub venue_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateSongPayload {
    pub artist: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudSongbook {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub song_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SongbooksListResponse {
    #[serde(default)]
    pub songbooks: Vec<CloudSongbook>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CloudSong {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub song_id: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub genre: String,
    #[serde(default)]
    pub disc: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub video_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ImportUploadResponse {
    pub job: ImportJobStatus,
    pub upload_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportJobStatus {
    pub id: String,
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub total_songs: Option<i64>,
    #[serde(default)]
    pub processed_songs: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogImportTrack {
    pub artist: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub genre: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub disc: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub location: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogImportManifest {
    pub prune_missing: bool,
    pub songs: Vec<CatalogImportTrack>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationResult<T> {
    pub queue_version: Option<i64>,
    pub body: T,
}

/// Validates an external `http://` or `https://` URL using RFC-3986 parsing,
/// rejecting embedded credentials, control characters, and shell metacharacters.
pub fn validate_http_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '&' | '|' | ';' | '^' | '$' | '<' | '>' | '"' | '\'')
        })
    {
        return Err("external URL contains forbidden characters".to_string());
    }
    let parsed =
        reqwest::Url::parse(trimmed).map_err(|_| "external URL is not a valid URL".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("external URL must use http:// or https://".to_string());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("external URL must not contain embedded credentials".to_string());
    }
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty() && !h.starts_with('.'))
        .ok_or_else(|| "external URL missing valid host".to_string())?;
    if host.contains("..") {
        return Err("external URL has malformed host".to_string());
    }
    Ok(parsed.to_string())
}
