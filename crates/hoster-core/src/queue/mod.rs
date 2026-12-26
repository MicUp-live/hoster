use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::store::{Store, StoreError};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    pub track_id: Option<Option<i64>>,
    pub song_id: Option<String>,
    pub song_title: Option<String>,
    pub song_artist: Option<String>,
    pub key_change: Option<i8>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveredSession {
    pub active_show: Option<ShowRecord>,
    pub active_queue: Vec<QueueItem>,
    pub history: Vec<QueueItem>,
    pub vibe_cursor: usize,
}

/// Formats current UTC wall clock as RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`) without external crates.
#[must_use]
pub fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_unix_rfc3339(secs)
}

fn format_unix_rfc3339(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    // Howard Hinnant civil-from-days algorithm (UTC Gregorian calendar).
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

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Creates a new air-gapped Offline Show (`mode = 'offline'`, `rotation_mode = 'manual'`).
/// Enforces HC05: zero network calls, manual FIFO queue only.
pub fn create_offline_show(
    store: &Store,
    name: &str,
    venue_name: &str,
) -> Result<ShowRecord, QueueError> {
    let now = now_rfc3339();
    let title = if name.trim().is_empty() {
        "Offline Karaoke Show"
    } else {
        name.trim()
    };
    store.conn().execute(
        "INSERT INTO shows (
            mode, venue_name, name, status, rotation_mode,
            queue_version, current_round, announcement, created_at, updated_at
         ) VALUES ('offline', ?1, ?2, 'active', 'manual', 0, 1, '', ?3, ?3)",
        params![venue_name.trim(), title, now],
    )?;
    let id = store.conn().last_insert_rowid();
    get_show(store, id)
}

pub fn get_show(store: &Store, show_id: i64) -> Result<ShowRecord, QueueError> {
    store
        .conn()
        .query_row(
            "SELECT id, mode, cloud_event_id, cloud_songbook_id, join_code,
                    venue_name, name, status, rotation_mode, queue_version,
                    current_round, announcement, created_at, updated_at
             FROM shows WHERE id = ?1",
            params![show_id],
            map_show_row,
        )
        .optional()?
        .ok_or(QueueError::ShowNotFound(show_id))
}

pub fn set_show_status(
    store: &Store,
    show_id: i64,
    status: &str,
) -> Result<ShowRecord, QueueError> {
    if !matches!(status, "active" | "paused" | "ended") {
        return Err(QueueError::InvalidState("unsupported show status"));
    }
    let changed = store.conn().execute(
        "UPDATE shows SET status = ?1, updated_at = ?2 WHERE id = ?3",
        params![status, now_rfc3339(), show_id],
    )?;
    if changed == 0 {
        return Err(QueueError::ShowNotFound(show_id));
    }
    get_show(store, show_id)
}

pub fn update_show_announcement(
    store: &Store,
    show_id: i64,
    announcement: &str,
) -> Result<ShowRecord, QueueError> {
    let changed = store.conn().execute(
        "UPDATE shows SET announcement = ?1, updated_at = ?2 WHERE id = ?3",
        params![announcement.trim(), now_rfc3339(), show_id],
    )?;
    if changed == 0 {
        return Err(QueueError::ShowNotFound(show_id));
    }
    get_show(store, show_id)
}

/// Appends a walk-up singer in chronological FIFO order (`local_rank = max + 1`).
pub fn add_walkup(
    store: &mut Store,
    show_id: i64,
    input: WalkupInput,
) -> Result<QueueItem, QueueError> {
    let singer = input.singer_name.trim();
    let title = input.song_title.trim();
    if singer.is_empty() || title.is_empty() {
        return Err(QueueError::EmptyRequiredField);
    }
    let show = get_show(store, show_id)?;
    if show.status == "ended" {
        return Err(QueueError::InvalidState("cannot add walk-up to ended show"));
    }

    let now = now_rfc3339();
    let key_change = i64::from(input.key_change.clamp(-6, 6));

    let tx = store.conn_mut().transaction()?;
    let next_rank: i64 = tx.query_row(
        "SELECT COALESCE(MAX(local_rank), 0) + 1 FROM queue_items
         WHERE show_id = ?1 AND status IN ('up_next', 'accepted')",
        params![show_id],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO queue_items (
            show_id, singer_name, track_id, song_id, song_title, song_artist,
            key_change, notes, status, local_rank, round, singer_turn, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'accepted', ?9, 1, 1, ?10, ?10)",
        params![
            show_id,
            singer,
            input.track_id,
            input.song_id.trim(),
            title,
            input.song_artist.trim(),
            key_change,
            input.notes.trim(),
            next_rank,
            now,
        ],
    )?;
    let id = tx.last_insert_rowid();
    tx.commit()?;
    get_queue_item(store, id)
}

pub fn get_queue_item(store: &Store, item_id: i64) -> Result<QueueItem, QueueError> {
    store
        .conn()
        .query_row(
            "SELECT id, show_id, cloud_request_id, singer_name, track_id, song_id,
                    song_title, song_artist, is_write_in, video_url, key_change,
                    notes, decline_reason, played_disc, played_brand, status,
                    local_rank, round, singer_turn, created_at, updated_at, performed_at
             FROM queue_items WHERE id = ?1",
            params![item_id],
            map_queue_item_row,
        )
        .optional()?
        .ok_or(QueueError::ItemNotFound(item_id))
}

/// Lists active queue items (`up_next` first, then `accepted` ordered by `local_rank`).
pub fn list_active_queue(store: &Store, show_id: i64) -> Result<Vec<QueueItem>, QueueError> {
    let mut stmt = store.conn().prepare(
        "SELECT id, show_id, cloud_request_id, singer_name, track_id, song_id,
                song_title, song_artist, is_write_in, video_url, key_change,
                notes, decline_reason, played_disc, played_brand, status,
                local_rank, round, singer_turn, created_at, updated_at, performed_at
         FROM queue_items
         WHERE show_id = ?1 AND status IN ('up_next', 'accepted')
         ORDER BY CASE WHEN status = 'up_next' THEN 0 ELSE 1 END, local_rank ASC, id ASC",
    )?;
    let rows = stmt.query_map(params![show_id], map_queue_item_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

/// Lists completed performance history for a show in reverse chronological order.
pub fn list_history(store: &Store, show_id: i64) -> Result<Vec<QueueItem>, QueueError> {
    let mut stmt = store.conn().prepare(
        "SELECT id, show_id, cloud_request_id, singer_name, track_id, song_id,
                song_title, song_artist, is_write_in, video_url, key_change,
                notes, decline_reason, played_disc, played_brand, status,
                local_rank, round, singer_turn, created_at, updated_at, performed_at
         FROM queue_items
         WHERE show_id = ?1 AND status = 'completed'
         ORDER BY performed_at DESC, id DESC",
    )?;
    let rows = stmt.query_map(params![show_id], map_queue_item_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

/// Reorders active queue items to match `ordered_ids` (manual drag/bump reorder).
pub fn reorder_active_queue(
    store: &mut Store,
    show_id: i64,
    ordered_ids: &[i64],
) -> Result<Vec<QueueItem>, QueueError> {
    let now = now_rfc3339();
    let tx = store.conn_mut().transaction()?;
    for (idx, &item_id) in ordered_ids.iter().enumerate() {
        tx.execute(
            "UPDATE queue_items SET local_rank = ?1, updated_at = ?2
             WHERE id = ?3 AND show_id = ?4 AND status IN ('up_next', 'accepted')",
            params![(idx + 1) as i64, now, item_id, show_id],
        )?;
    }
    tx.commit()?;
    list_active_queue(store, show_id)
}

/// Edits track/version/key/notes inline on an active queue item.
pub fn edit_queue_item(
    store: &Store,
    item_id: i64,
    patch: QueueItemPatch,
) -> Result<QueueItem, QueueError> {
    let mut item = get_queue_item(store, item_id)?;
    if let Some(track_id) = patch.track_id {
        item.track_id = track_id;
    }
    if let Some(song_id) = patch.song_id {
        item.song_id = song_id.trim().to_string();
    }
    if let Some(title) = patch.song_title {
        if title.trim().is_empty() {
            return Err(QueueError::EmptyRequiredField);
        }
        item.song_title = title.trim().to_string();
    }
    if let Some(artist) = patch.song_artist {
        item.song_artist = artist.trim().to_string();
    }
    if let Some(key) = patch.key_change {
        item.key_change = key.clamp(-6, 6);
    }
    if let Some(notes) = patch.notes {
        item.notes = notes.trim().to_string();
    }

    store.conn().execute(
        "UPDATE queue_items
         SET track_id = ?1, song_id = ?2, song_title = ?3, song_artist = ?4,
             key_change = ?5, notes = ?6, updated_at = ?7
         WHERE id = ?8",
        params![
            item.track_id,
            item.song_id,
            item.song_title,
            item.song_artist,
            i64::from(item.key_change),
            item.notes,
            now_rfc3339(),
            item_id,
        ],
    )?;
    get_queue_item(store, item_id)
}

/// Removes an active queue item (`status = 'cancelled'`).
pub fn remove_queue_item(store: &Store, item_id: i64) -> Result<(), QueueError> {
    let changed = store.conn().execute(
        "UPDATE queue_items SET status = 'cancelled', updated_at = ?1 WHERE id = ?2",
        params![now_rfc3339(), item_id],
    )?;
    if changed == 0 {
        return Err(QueueError::ItemNotFound(item_id));
    }
    Ok(())
}

/// Calls an item to the stage (`status = 'up_next'`), demoting any previous `up_next` to `accepted`.
pub fn call_to_stage(
    store: &mut Store,
    show_id: i64,
    item_id: i64,
) -> Result<QueueItem, QueueError> {
    let now = now_rfc3339();
    let tx = store.conn_mut().transaction()?;
    tx.execute(
        "UPDATE queue_items SET status = 'accepted', updated_at = ?1
         WHERE show_id = ?2 AND status = 'up_next' AND id != ?3",
        params![now, show_id, item_id],
    )?;
    let changed = tx.execute(
        "UPDATE queue_items SET status = 'up_next', updated_at = ?1
         WHERE id = ?2 AND show_id = ?3 AND status IN ('accepted', 'up_next')",
        params![now, item_id, show_id],
    )?;
    if changed == 0 {
        return Err(QueueError::ItemNotFound(item_id));
    }
    tx.commit()?;
    get_queue_item(store, item_id)
}

/// 1-click Defer: bumps an absent singer down 3 active spots and resets `up_next` to `accepted`
/// without logging a completion (US02).
pub fn defer_three(
    store: &mut Store,
    show_id: i64,
    item_id: i64,
) -> Result<Vec<QueueItem>, QueueError> {
    let active = list_active_queue(store, show_id)?;
    let Some(pos) = active.iter().position(|item| item.id == item_id) else {
        return Err(QueueError::ItemNotFound(item_id));
    };

    let mut ids: Vec<i64> = active.iter().map(|i| i.id).collect();
    let moved = ids.remove(pos);
    let target_pos = (pos + 3).min(ids.len());
    ids.insert(target_pos, moved);

    let now = now_rfc3339();
    let tx = store.conn_mut().transaction()?;
    tx.execute(
        "UPDATE queue_items SET status = 'accepted', updated_at = ?1
         WHERE id = ?2 AND show_id = ?3",
        params![now, item_id, show_id],
    )?;
    for (idx, id) in ids.iter().enumerate() {
        tx.execute(
            "UPDATE queue_items SET local_rank = ?1, updated_at = ?2
             WHERE id = ?3 AND show_id = ?4",
            params![(idx + 1) as i64, now, id, show_id],
        )?;
    }
    tx.commit()?;
    list_active_queue(store, show_id)
}

/// Marks a singer's turn `completed`, stamping `played_disc`, `played_brand`, and `performed_at`.
pub fn complete_item(
    store: &Store,
    show_id: i64,
    item_id: i64,
    played_disc: &str,
    played_brand: &str,
) -> Result<QueueItem, QueueError> {
    let now = now_rfc3339();
    let changed = store.conn().execute(
        "UPDATE queue_items
         SET status = 'completed', played_disc = ?1, played_brand = ?2,
             performed_at = ?3, updated_at = ?3
         WHERE id = ?4 AND show_id = ?5 AND status IN ('up_next', 'accepted')",
        params![
            played_disc.trim(),
            played_brand.trim(),
            now,
            item_id,
            show_id
        ],
    )?;
    if changed == 0 {
        return Err(QueueError::ItemNotFound(item_id));
    }
    get_queue_item(store, item_id)
}

/// 1-click Re-Queue from session history, pre-populating the singer's prior `key_change` (US02).
pub fn requeue_from_history(
    store: &mut Store,
    show_id: i64,
    history_item_id: i64,
) -> Result<QueueItem, QueueError> {
    let prior = get_queue_item(store, history_item_id)?;
    add_walkup(
        store,
        show_id,
        WalkupInput {
            singer_name: prior.singer_name,
            track_id: prior.track_id,
            song_id: prior.song_id,
            song_title: prior.song_title,
            song_artist: prior.song_artist,
            key_change: prior.key_change,
            notes: prior.notes,
        },
    )
}

/// Restores active show, queue order, performance history, and Vibe cursor on startup (HC10).
pub fn recover_session(store: &Store) -> Result<RecoveredSession, QueueError> {
    let active_show = store
        .conn()
        .query_row(
            "SELECT id, mode, cloud_event_id, cloud_songbook_id, join_code,
                    venue_name, name, status, rotation_mode, queue_version,
                    current_round, announcement, created_at, updated_at
             FROM shows
             WHERE status IN ('active', 'paused')
             ORDER BY id DESC LIMIT 1",
            [],
            map_show_row,
        )
        .optional()?;

    let (active_queue, history) = if let Some(ref show) = active_show {
        (
            list_active_queue(store, show.id)?,
            list_history(store, show.id)?,
        )
    } else {
        (Vec::new(), Vec::new())
    };

    let vibe_cursor: usize = store
        .conn()
        .query_row(
            "SELECT cursor_idx FROM vibe_sources ORDER BY id ASC LIMIT 1",
            [],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0);

    Ok(RecoveredSession {
        active_show,
        active_queue,
        history,
        vibe_cursor,
    })
}

fn map_show_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ShowRecord> {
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

fn map_queue_item_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<QueueItem> {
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
