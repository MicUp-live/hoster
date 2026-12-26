use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::store::StoreError;

#[derive(Debug, Error)]
pub enum QueueError {
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("show {0} not found")]
    ShowNotFound(i64),
    #[error("queue item {0} not found")]
    ItemNotFound(i64),
    #[error("invalid state transition: {0}")]
    InvalidState(&'static str),
    #[error("singer_name and song_title must not be empty")]
    EmptyRequiredField,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShowMode {
    Offline,
    Connected,
}

impl ShowMode {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::Connected => "connected",
        }
    }

    #[must_use]
    pub fn from_db(s: &str) -> Self {
        match s {
            "connected" => Self::Connected,
            _ => Self::Offline,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShowRecord {
    pub id: i64,
    pub mode: ShowMode,
    pub cloud_event_id: Option<String>,
    pub cloud_songbook_id: Option<String>,
    pub join_code: Option<String>,
    pub venue_name: String,
    pub name: String,
    pub status: String,
    pub rotation_mode: String,
    pub queue_version: i64,
    pub current_round: i64,
    pub announcement: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueItem {
    pub id: i64,
    pub show_id: i64,
    pub cloud_request_id: Option<String>,
    pub singer_name: String,
    pub track_id: Option<i64>,
    pub song_id: String,
    pub song_title: String,
    pub song_artist: String,
    pub is_write_in: bool,
    pub video_url: String,
    pub key_change: i8,
    pub tempo_ratio: f32,
    pub multiplex_mode: String,
    pub notes: String,
    pub decline_reason: String,
    pub played_disc: String,
    pub played_brand: String,
    pub status: String,
    pub local_rank: i64,
    pub round: i64,
    pub singer_turn: i64,
    pub created_at: String,
    pub updated_at: String,
    pub performed_at: Option<String>,
}

#[derive(Debug, Clone)]
pub struct WalkupInput {
    pub singer_name: String,
    pub track_id: Option<i64>,
    pub song_id: String,
    pub song_title: String,
    pub song_artist: String,
    pub key_change: i8,
    pub notes: String,
}

#[derive(Debug, Clone, Default)]
pub struct QueueItemPatch {
    pub singer_name: Option<String>,
    pub track_id: Option<Option<i64>>,
    pub song_id: Option<String>,
    pub song_title: Option<String>,
    pub song_artist: Option<String>,
    pub key_change: Option<i8>,
    pub tempo_ratio: Option<f32>,
    pub multiplex_mode: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecoveredSession {
    pub active_show: Option<ShowRecord>,
    pub active_queue: Vec<QueueItem>,
    pub history: Vec<QueueItem>,
    pub vibe_cursor: usize,
}

/// Formats current UTC wall clock as RFC 3339 with millisecond precision (`YYYY-MM-DDTHH:MM:SS.mmmZ`).
#[must_use]
pub fn now_rfc3339() -> String {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format_unix_rfc3339(dur.as_secs(), dur.subsec_millis())
}

fn format_unix_rfc3339(secs: u64, millis: u32) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

pub(crate) fn map_show_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ShowRecord> {
    Ok(ShowRecord {
        id: row.get(0)?,
        mode: ShowMode::from_db(&row.get::<_, String>(1)?),
        cloud_event_id: row.get(2)?,
        cloud_songbook_id: row.get(3)?,
        join_code: row.get(4)?,
        venue_name: row.get(5)?,
        name: row.get(6)?,
        status: row.get(7)?,
        rotation_mode: row.get(8)?,
        queue_version: row.get(9)?,
        current_round: row.get(10)?,
        announcement: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

pub(crate) fn map_queue_item_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<QueueItem> {
    let raw_tempo: f64 = row.get(22)?;
    let tempo_ratio = if raw_tempo.is_finite() {
        (raw_tempo as f32).clamp(0.80, 1.20)
    } else {
        1.0
    };
    let raw_mux: String = row.get(23)?;
    let multiplex_mode = normalize_multiplex_mode(&raw_mux).to_string();
    Ok(QueueItem {
        id: row.get(0)?,
        show_id: row.get(1)?,
        cloud_request_id: row.get(2)?,
        singer_name: row.get(3)?,
        track_id: row.get(4)?,
        song_id: row.get(5)?,
        song_title: row.get(6)?,
        song_artist: row.get(7)?,
        is_write_in: row.get::<_, i64>(8)? != 0,
        video_url: row.get(9)?,
        key_change: row.get::<_, i64>(10)?.clamp(-6, 6) as i8,
        tempo_ratio,
        multiplex_mode,
        notes: row.get(11)?,
        decline_reason: row.get(12)?,
        played_disc: row.get(13)?,
        played_brand: row.get(14)?,
        status: row.get(15)?,
        local_rank: row.get(16)?,
        round: row.get(17)?,
        singer_turn: row.get(18)?,
        created_at: row.get(19)?,
        updated_at: row.get(20)?,
        performed_at: row.get(21)?,
    })
}

#[must_use]
pub fn normalize_multiplex_mode(mode: &str) -> &'static str {
    match mode.trim() {
        "left_mono" => "left_mono",
        "right_mono" => "right_mono",
        _ => "stereo",
    }
}
