use rusqlite::{OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use crate::queue::get_queue_item;
use crate::queue::sync::{
    AnnouncementOutboxPayload, PatchOutboxPayload, ShowStatusOutboxPayload, SyncError,
    require_connected_show, require_mutable_connected_show,
};
use crate::queue::types::{QueueError, QueueItem, QueueItemPatch, now_rfc3339};
use crate::store::Store;

/// Atomically updates local show status and enqueues a durable cloud show status
/// transition (`paused`, `active`, `ended`) in `sync_outbox` (HC07).
pub fn connected_enqueue_show_status(
    store: &mut Store,
    show_id: i64,
    status: &str,
) -> Result<i64, SyncError> {
    if !matches!(status, "active" | "paused" | "ended") {
        return Err(QueueError::InvalidState("invalid show status").into());
    }
    let now = now_rfc3339();
    let idempotency_key = Uuid::new_v4().to_string();
    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let show = require_connected_show(&tx, show_id)?;
    if show.status == "ended" && status != "ended" {
        return Err(QueueError::InvalidState("cannot reopen an ended show").into());
    }
    tx.execute(
        "UPDATE shows SET status = ?1, updated_at = ?2 WHERE id = ?3",
        params![status, now, show_id],
    )?;
    let payload = serde_json::to_string(&ShowStatusOutboxPayload {
        status: status.to_string(),
        songbook_id: show.cloud_songbook_id.clone(),
    })?;
    tx.execute(
        "INSERT INTO sync_outbox (
            show_id, idempotency_key, op_kind, target_cloud_id,
            expected_queue_version, payload_json, created_at
         ) VALUES (?1, ?2, 'show_status', NULL, ?3, ?4, ?5)",
        params![show_id, idempotency_key, show.queue_version, payload, now],
    )?;
    let seq = tx.last_insert_rowid();
    tx.commit()?;
    Ok(seq)
}

/// Atomically updates local show announcement and enqueues a durable cloud update in `sync_outbox` (HC07).
pub fn connected_enqueue_announcement(
    store: &mut Store,
    show_id: i64,
    announcement: &str,
) -> Result<i64, SyncError> {
    let now = now_rfc3339();
    let trimmed = announcement.trim();
    let idempotency_key = Uuid::new_v4().to_string();
    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let show = require_mutable_connected_show(&tx, show_id)?;
    tx.execute(
        "UPDATE shows SET announcement = ?1, updated_at = ?2 WHERE id = ?3",
        params![trimmed, now, show_id],
    )?;
    let payload = serde_json::to_string(&AnnouncementOutboxPayload {
        announcement: trimmed.to_string(),
    })?;
    tx.execute(
        "INSERT INTO sync_outbox (
            show_id, idempotency_key, op_kind, target_cloud_id,
            expected_queue_version, payload_json, created_at
         ) VALUES (?1, ?2, 'update_announcement', NULL, ?3, ?4, ?5)",
        params![show_id, idempotency_key, show.queue_version, payload, now],
    )?;
    let seq = tx.last_insert_rowid();
    tx.commit()?;
    Ok(seq)
}

/// Atomically applies booth edits locally and enqueues a fenced `PATCH /requests/{rid}` outbox op (HC07).
pub fn connected_edit_request(
    store: &mut Store,
    show_id: i64,
    item_id: i64,
    patch: QueueItemPatch,
) -> Result<(QueueItem, Option<i64>), SyncError> {
    let (now, key_uuid) = (now_rfc3339(), Uuid::new_v4().to_string());
    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let show = require_mutable_connected_show(&tx, show_id)?;
    let (cid, status, cs, ct, ca, ck, cn): (
        Option<String>,
        String,
        String,
        String,
        String,
        i8,
        String,
    ) = tx
        .query_row(
            "SELECT cloud_request_id, status, singer_name, song_title, song_artist, key_change, notes
             FROM queue_items WHERE id = ?1 AND show_id = ?2",
            params![item_id, show_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?
        .ok_or(QueueError::ItemNotFound(item_id))?;
    let singer = patch
        .singer_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&cs)
        .to_string();
    let title = patch
        .song_title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&ct)
        .to_string();
    let artist = patch
        .song_artist
        .as_deref()
        .map(str::trim)
        .unwrap_or(&ca)
        .to_string();
    let key = patch.key_change.map(|k| k.clamp(-6, 6)).unwrap_or(ck);
    let notes = patch
        .notes
        .as_deref()
        .map(str::trim)
        .unwrap_or(&cn)
        .to_string();
    tx.execute(
        "UPDATE queue_items SET singer_name=?1, song_title=?2, song_artist=?3, key_change=?4, notes=?5, updated_at=?6 WHERE id=?7",
        params![singer, title, artist, i64::from(key), notes, now, item_id],
    )?;
    let changed = singer != cs || title != ct || artist != ca || key != ck;
    let seq = if changed && let Some(cid) = cid {
        let body = serde_json::to_string(&PatchOutboxPayload {
            status,
            singer_name: Some(singer),
            song_title: Some(title),
            song_artist: Some(artist),
            key_change: Some(key),
            ..Default::default()
        })?;
        tx.execute(
            "INSERT INTO sync_outbox (show_id, idempotency_key, op_kind, target_cloud_id, expected_queue_version, payload_json, created_at) VALUES (?1, ?2, 'patch_status', ?3, ?4, ?5, ?6)",
            params![show_id, key_uuid, cid, show.queue_version, body, now],
        )?;
        Some(tx.last_insert_rowid())
    } else {
        None
    };
    tx.commit()?;
    Ok((get_queue_item(store, item_id)?, seq))
}
