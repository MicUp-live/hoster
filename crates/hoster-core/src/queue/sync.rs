use std::collections::HashSet;

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::client::{ClientError, CloudEvent, CloudRequest, MicupClient, PollOutcome};
pub use crate::queue::connected_ops::{
    connected_add_walkup_after_stage_lock, connected_call_up_next, connected_complete_item,
    connected_defer_item, connected_reorder_active, connected_triage_request,
};
use crate::queue::types::{QueueError, ShowMode, ShowRecord, map_show_row, now_rfc3339};
use crate::queue::{get_show, update_show_rotation_mode};
use crate::store::Store;

/// Stage Lock Buffer size enforced by `micup.live` rotation (HC05).
pub const STAGE_LOCK_BUFFER_SIZE: usize = 3;

#[derive(Debug, Error)]
pub enum SyncError {
    #[error("queue error: {0}")]
    Queue(#[from] QueueError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("client error: {0}")]
    Client(#[from] ClientError),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("show {0} is not a connected micup.live show")]
    NotConnectedShow(i64),
    #[error("outbox entry {0} not found")]
    OutboxNotFound(i64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollSyncOutcome {
    Unchanged { queue_version: i64 },
    Merged { queue_version: i64, count: usize },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct PatchOutboxPayload {
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decline_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub played_disc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub played_brand: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub performed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub singer_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song_artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_change: Option<i8>,
}

impl PatchOutboxPayload {
    pub(crate) fn has_field_edits(&self) -> bool {
        self.singer_name.is_some()
            || self.song_title.is_some()
            || self.song_artist.is_some()
            || self.key_change.is_some()
    }

    pub(crate) fn into_request_patch(
        self,
        expected_queue_version: i64,
    ) -> crate::client::RequestStatusPatch {
        crate::client::RequestStatusPatch {
            status: self.status,
            decline_reason: self.decline_reason,
            played_disc: self.played_disc,
            played_brand: self.played_brand,
            performed_at: self.performed_at,
            singer_name: self.singer_name,
            song_title: self.song_title,
            song_artist: self.song_artist,
            key_change: self.key_change,
            expected_queue_version: Some(expected_queue_version),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ReorderOutboxPayload {
    pub order: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ShowStatusOutboxPayload {
    pub status: String,
    #[serde(default)]
    pub songbook_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AnnouncementOutboxPayload {
    pub announcement: String,
}

/// Attaches or updates a Connected `micup.live` show in SQLite (`mode = 'connected'`).
pub fn attach_connected_show(store: &Store, event: &CloudEvent) -> Result<ShowRecord, SyncError> {
    let id = save_connected_event(store.conn(), event)?;
    Ok(get_show(store, id)?)
}

pub fn apply_connected_restart(
    store: &mut Store,
    show_id: i64,
    event: &CloudEvent,
    status_at_start: &str,
    clear_queue: bool,
) -> Result<(), SyncError> {
    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current = require_connected_show(&tx, show_id)?;
    if current.cloud_event_id.as_deref() != Some(event.id.as_str()) {
        return Err(QueueError::InvalidState("restart returned a different event").into());
    }
    save_connected_event(&tx, event)?;
    if current.status != status_at_start {
        tx.execute(
            "UPDATE shows SET status = ?1 WHERE id = ?2",
            params![current.status, show_id],
        )?;
    }
    if clear_queue {
        tx.execute(
            "UPDATE queue_items SET status = 'archived'
             WHERE show_id = ?1",
            params![show_id],
        )?;
        tx.execute(
            "DELETE FROM sync_outbox WHERE show_id = ?1
             AND op_kind IN ('create_walkup', 'patch_status', 'defer', 'reorder')",
            params![show_id],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn save_connected_event(conn: &rusqlite::Connection, event: &CloudEvent) -> Result<i64, SyncError> {
    let now = now_rfc3339();
    let existing_id: Option<i64> = conn
        .query_row(
            "SELECT id FROM shows WHERE mode = 'connected' AND cloud_event_id = ?1",
            params![event.id],
            |row| row.get(0),
        )
        .optional()?;

    let announcement = event.announcement.as_deref().unwrap_or("");
    let id = if let Some(id) = existing_id {
        conn.execute(
            "UPDATE shows
             SET cloud_songbook_id = ?1, join_code = ?2, venue_name = ?3, name = ?4,
                 status = ?5, rotation_mode = ?6,
                 queue_version = MAX(queue_version, ?7),
                 queue_snapshot_version = NULL,
                 current_round = CASE WHEN ?7 >= queue_version THEN ?8 ELSE current_round END,
                 announcement = ?9, updated_at = ?10
             WHERE id = ?11",
            params![
                event.songbook_id,
                event.join_code,
                event.venue_name,
                event.name,
                event.status,
                event.rotation_mode,
                event.queue_version,
                event.current_round,
                announcement,
                now,
                id,
            ],
        )?;
        id
    } else {
        conn.execute(
            "INSERT INTO shows (
                mode, cloud_event_id, cloud_songbook_id, join_code, venue_name,
                name, status, rotation_mode, queue_version, current_round,
                announcement, created_at, updated_at
             ) VALUES ('connected', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
            params![
                event.id,
                event.songbook_id,
                event.join_code,
                event.venue_name,
                event.name,
                event.status,
                event.rotation_mode,
                event.queue_version,
                event.current_round,
                announcement,
                now,
            ],
        )?;
        conn.last_insert_rowid()
    };

    Ok(id)
}

pub fn connected_pause_show(
    store: &Store,
    client: &MicupClient,
    show_id: i64,
) -> Result<ShowRecord, SyncError> {
    let show = require_connected_show(store.conn(), show_id)?;
    let event_id = show
        .cloud_event_id
        .as_deref()
        .ok_or(SyncError::NotConnectedShow(show_id))?;
    client.pause_event(event_id)?;
    store.conn().execute(
        "UPDATE shows SET status = 'paused', updated_at = ?1 WHERE id = ?2",
        params![now_rfc3339(), show_id],
    )?;
    Ok(get_show(store, show_id)?)
}

pub fn connected_resume_show(
    store: &Store,
    client: &MicupClient,
    show_id: i64,
) -> Result<ShowRecord, SyncError> {
    let show = require_connected_show(store.conn(), show_id)?;
    let event_id = show
        .cloud_event_id
        .as_deref()
        .ok_or(SyncError::NotConnectedShow(show_id))?;
    client.resume_event(event_id)?;
    store.conn().execute(
        "UPDATE shows SET status = 'active', updated_at = ?1 WHERE id = ?2",
        params![now_rfc3339(), show_id],
    )?;
    Ok(get_show(store, show_id)?)
}

pub fn connected_end_show(
    store: &Store,
    client: &MicupClient,
    show_id: i64,
) -> Result<ShowRecord, SyncError> {
    let show = require_connected_show(store.conn(), show_id)?;
    let event_id = show
        .cloud_event_id
        .as_deref()
        .ok_or(SyncError::NotConnectedShow(show_id))?;
    let sb_id = show
        .cloud_songbook_id
        .as_deref()
        .ok_or(SyncError::NotConnectedShow(show_id))?;
    client.end_event(sb_id, event_id)?;
    store.conn().execute(
        "UPDATE shows SET status = 'ended', updated_at = ?1 WHERE id = ?2",
        params![now_rfc3339(), show_id],
    )?;
    Ok(get_show(store, show_id)?)
}

pub fn update_connected_show_policies(
    store: &mut Store,
    client: &MicupClient,
    show_id: i64,
    patch: &serde_json::Value,
) -> Result<Option<SyncError>, SyncError> {
    let show = require_mutable_connected_show(store.conn(), show_id)?;
    let event_id = show
        .cloud_event_id
        .ok_or(SyncError::NotConnectedShow(show_id))?;
    let event = client.update_event(&event_id, patch)?;
    let refresh = (|| {
        let queue = if event.queue_version > show.queue_version {
            poll_and_merge_cloud_queue(store, client, show_id, false).map(|_| ())
        } else {
            Ok(())
        };
        update_show_rotation_mode(store, show_id, &event.rotation_mode)?;
        queue
    })();
    Ok(refresh.err())
}

/// Conditional poll (`?since=queue_version`) merging authoritative cloud queue state
/// into SQLite while preserving items with unpushed local outbox mutations (HC05, HC07).
pub fn poll_and_merge_cloud_queue(
    store: &mut Store,
    client: &MicupClient,
    show_id: i64,
    force_full: bool,
) -> Result<PollSyncOutcome, SyncError> {
    poll_and_merge_cloud_queue_with_requests(store, client, show_id, force_full)
        .map(|(outcome, _)| outcome)
}

pub(crate) fn poll_and_merge_cloud_queue_with_requests(
    store: &mut Store,
    client: &MicupClient,
    show_id: i64,
    force_full: bool,
) -> Result<(PollSyncOutcome, Option<Vec<CloudRequest>>), SyncError> {
    let show = require_connected_show(store.conn(), show_id)?;
    let event_id = show
        .cloud_event_id
        .as_deref()
        .ok_or(SyncError::NotConnectedShow(show_id))?;
    let since = if force_full {
        None
    } else {
        store.conn().query_row(
            "SELECT queue_snapshot_version FROM shows WHERE id = ?1",
            params![show_id],
            |row| row.get::<_, Option<i64>>(0),
        )?
    };

    match client.poll_host_requests(event_id, since)? {
        PollOutcome::Unchanged { queue_version } => {
            if queue_version > show.queue_version {
                store.conn().execute(
                    "UPDATE shows SET queue_version = MAX(queue_version, ?1), updated_at = ?2 WHERE id = ?3",
                    params![queue_version, now_rfc3339(), show_id],
                )?;
            }
            Ok((
                PollSyncOutcome::Unchanged {
                    queue_version: queue_version.max(show.queue_version),
                },
                None,
            ))
        }
        PollOutcome::Updated {
            queue_version,
            body,
        } => {
            let snapshot_version = queue_version.max(body.queue_version);
            let outcome = merge_cloud_requests(
                store,
                show_id,
                snapshot_version,
                body.current_round,
                &body.requests,
            )?;
            let requests =
                matches!(outcome, PollSyncOutcome::Merged { .. }).then_some(body.requests);
            Ok((outcome, requests))
        }
    }
}

fn merge_cloud_requests(
    store: &mut Store,
    show_id: i64,
    queue_version: i64,
    current_round: i64,
    requests: &[CloudRequest],
) -> Result<PollSyncOutcome, SyncError> {
    let now = now_rfc3339();
    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current_version = require_connected_show(&tx, show_id)?.queue_version;
    if queue_version < current_version {
        return Ok(PollSyncOutcome::Unchanged {
            queue_version: current_version,
        });
    }

    let pending_cloud_ids: HashSet<String> = {
        let mut stmt = tx.prepare(
            "SELECT DISTINCT target_cloud_id FROM sync_outbox
             WHERE show_id = ?1 AND target_cloud_id IS NOT NULL",
        )?;
        let rows = stmt.query_map(params![show_id], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<HashSet<_>, _>>()?
    };
    let has_pending_reorder = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_outbox WHERE show_id = ?1 AND op_kind IN ('reorder', 'defer'))",
        params![show_id],
        |row| row.get::<_, i64>(0),
    )? != 0;

    let current_ids: HashSet<_> = requests.iter().map(|req| req.id.as_str()).collect();
    let previous = {
        let mut rows = tx.prepare(
            "SELECT id, cloud_request_id FROM queue_items
             WHERE show_id = ?1 AND cloud_request_id IS NOT NULL AND status != 'archived'",
        )?;
        let rows = rows.query_map(params![show_id], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (id, cloud_id) in previous {
        if !current_ids.contains(cloud_id.as_str()) && !pending_cloud_ids.contains(&cloud_id) {
            tx.execute(
                "UPDATE queue_items SET status = 'archived', updated_at = ?1 WHERE id = ?2",
                params![now, id],
            )?;
        }
    }

    for req in requests {
        if pending_cloud_ids.contains(&req.id) {
            continue;
        }
        struct ExistingRequest {
            id: i64,
            track_id: Option<i64>,
            song_id: String,
            host_walkup: bool,
            title: String,
            artist: String,
        }

        let existing = tx
            .query_row(
                "SELECT id, track_id, song_id, is_host_walkup, song_title, song_artist
             FROM queue_items WHERE show_id = ?1 AND cloud_request_id = ?2",
                params![show_id, req.id],
                |row| {
                    Ok(ExistingRequest {
                        id: row.get(0)?,
                        track_id: row.get(1)?,
                        song_id: row.get(2)?,
                        host_walkup: row.get(3)?,
                        title: row.get(4)?,
                        artist: row.get(5)?,
                    })
                },
            )
            .optional()?;

        let incoming_song_id = req.song_id.as_deref().unwrap_or("");
        let local_track = existing.as_ref().and_then(|item| {
            let same_song = if incoming_song_id.is_empty() {
                (item.host_walkup || item.song_id.is_empty())
                    && item.title == req.song_title
                    && item.artist == req.song_artist
            } else {
                item.song_id == incoming_song_id
            };
            item.track_id.filter(|_| same_song)
        });
        let resolved_track_id = match local_track {
            Some(id) => Some(id),
            None if !incoming_song_id.is_empty() => {
                resolve_preferred_track_id(&tx, incoming_song_id)?
            }
            None => None,
        };

        let notes = req.notes.as_deref().unwrap_or("");
        let decline = req.decline_reason.as_deref().unwrap_or("");
        let video_url = req.video_url.as_deref().unwrap_or("");
        let played_disc = req.played_disc.as_deref().unwrap_or("");
        let played_brand = req.played_brand.as_deref().unwrap_or("");

        if let Some(item) = existing {
            // Preserve local key_change on existing rows: cloud PATCH /requests/{id} does not
            // carry key_change, so 2.5s polls must not clobber booth pitch adjustments.
            tx.execute(
                "UPDATE queue_items
                 SET singer_name = ?1, track_id = ?2, song_id = ?3, song_title = ?4,
                     song_artist = ?5, video_url = ?6,
                     notes = CASE WHEN is_host_walkup = 1 THEN notes ELSE ?7 END,
                     decline_reason = ?8, played_disc = ?9, played_brand = ?10,
                     status = ?11, local_rank = CASE WHEN ?18 != 0 THEN local_rank ELSE ?12 END,
                     round = ?13, singer_turn = ?14,
                     updated_at = ?15, performed_at = COALESCE(?16, performed_at)
                 WHERE id = ?17",
                params![
                    req.singer_name,
                    resolved_track_id,
                    incoming_song_id,
                    req.song_title,
                    req.song_artist,
                    video_url,
                    notes,
                    decline,
                    played_disc,
                    played_brand,
                    req.status,
                    req.rank,
                    req.round,
                    req.singer_turn,
                    now,
                    req.performed_at,
                    item.id,
                    i64::from(has_pending_reorder),
                ],
            )?;
        } else {
            tx.execute(
                "INSERT INTO queue_items (
                    show_id, cloud_request_id, singer_name, track_id, song_id,
                    song_title, song_artist, video_url, key_change, notes,
                    decline_reason, played_disc, played_brand, status, local_rank,
                    round, singer_turn, created_at, updated_at, performed_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
                params![
                    show_id,
                    req.id,
                    req.singer_name,
                    resolved_track_id,
                    incoming_song_id,
                    req.song_title,
                    req.song_artist,
                    video_url,
                    i64::from(req.key_change.clamp(-6, 6)),
                    notes,
                    decline,
                    played_disc,
                    played_brand,
                    req.status,
                    req.rank,
                    req.round,
                    req.singer_turn,
                    req.created_at,
                    now,
                    req.performed_at,
                ],
            )?;
        }
    }

    tx.execute(
        "UPDATE shows
         SET queue_version = ?1, queue_snapshot_version = ?1, current_round = ?2, updated_at = ?3
         WHERE id = ?4",
        params![queue_version, current_round, now, show_id],
    )?;
    tx.commit()?;
    Ok(PollSyncOutcome::Merged {
        queue_version,
        count: requests.len(),
    })
}

fn resolve_preferred_track_id(
    conn: &rusqlite::Connection,
    song_id: &str,
) -> Result<Option<i64>, rusqlite::Error> {
    conn.query_row(
        "SELECT t.id
         FROM tracks t
         LEFT JOIN brand_preferences bp ON LOWER(t.brand) = LOWER(bp.brand)
         WHERE t.song_id = ?1 AND t.is_available = 1
         ORDER BY COALESCE(bp.priority, 999999) ASC, t.id ASC
         LIMIT 1",
        params![song_id],
        |row| row.get(0),
    )
    .optional()
}

pub(crate) fn require_connected_show(
    conn: &rusqlite::Connection,
    show_id: i64,
) -> Result<ShowRecord, SyncError> {
    let show = conn
        .query_row(
            "SELECT id, mode, cloud_event_id, cloud_songbook_id, join_code,
                    venue_name, name, status, rotation_mode, queue_version,
                    current_round, announcement, created_at, updated_at
             FROM shows WHERE id = ?1",
            params![show_id],
            map_show_row,
        )
        .optional()?
        .ok_or(QueueError::ShowNotFound(show_id))?;
    if show.mode != ShowMode::Connected {
        return Err(SyncError::NotConnectedShow(show_id));
    }
    Ok(show)
}

pub(crate) fn require_mutable_connected_show(
    conn: &rusqlite::Connection,
    show_id: i64,
) -> Result<ShowRecord, SyncError> {
    let show = require_connected_show(conn, show_id)?;
    if show.status == "ended" {
        return Err(QueueError::InvalidState("cannot mutate an ended connected show").into());
    }
    Ok(show)
}
