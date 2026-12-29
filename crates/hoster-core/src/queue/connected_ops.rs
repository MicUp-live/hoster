use std::collections::HashSet;

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use crate::client::CreateWalkupPayload;
use crate::queue::get_queue_item;
use crate::queue::sync::{
    AnnouncementOutboxPayload, PatchOutboxPayload, ReorderOutboxPayload, STAGE_LOCK_BUFFER_SIZE,
    ShowStatusOutboxPayload, SyncError, require_connected_show, require_mutable_connected_show,
};
use crate::queue::types::{QueueError, QueueItem, WalkupInput, now_rfc3339};
use crate::store::Store;

/// Atomically calls a request to stage (`up_next`) and enqueues a single cloud
/// `PATCH -> up_next` outbox row. Local play/pause/seek never enqueue mutations (HC07).
pub fn connected_call_up_next(
    store: &mut Store,
    show_id: i64,
    item_id: i64,
) -> Result<(QueueItem, Option<i64>), SyncError> {
    let now = now_rfc3339();
    let idempotency_key = Uuid::new_v4().to_string();

    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let show = require_mutable_connected_show(&tx, show_id)?;
    let (cloud_id, status): (Option<String>, String) = tx
        .query_row(
            "SELECT cloud_request_id, status FROM queue_items WHERE id = ?1 AND show_id = ?2",
            params![item_id, show_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(QueueError::ItemNotFound(item_id))?;
    if !matches!(status.as_str(), "accepted" | "up_next") {
        return Err(
            QueueError::InvalidState("cannot call terminal or pending item to stage").into(),
        );
    }

    tx.execute(
        "UPDATE queue_items SET status = 'accepted', updated_at = ?1
         WHERE show_id = ?2 AND status = 'up_next' AND id != ?3",
        params![now, show_id, item_id],
    )?;
    tx.execute(
        "UPDATE queue_items SET status = 'up_next', updated_at = ?1 WHERE id = ?2",
        params![now, item_id],
    )?;

    let seq = if let Some(cid) = cloud_id {
        let payload = serde_json::to_string(&PatchOutboxPayload {
            status: "up_next".to_string(),
            decline_reason: None,
            played_disc: None,
            played_brand: None,
            performed_at: None,
        })?;
        tx.execute(
            "INSERT INTO sync_outbox (
                show_id, idempotency_key, op_kind, target_cloud_id,
                expected_queue_version, payload_json, created_at
             ) VALUES (?1, ?2, 'patch_status', ?3, ?4, ?5, ?6)",
            params![
                show_id,
                idempotency_key,
                cid,
                show.queue_version,
                payload,
                now
            ],
        )?;
        Some(tx.last_insert_rowid())
    } else {
        None
    };
    tx.commit()?;

    Ok((get_queue_item(store, item_id)?, seq))
}

/// Atomically triages a `pending` cloud request (`accepted` or `rejected` + `decline_reason`).
pub fn connected_triage_request(
    store: &mut Store,
    show_id: i64,
    item_id: i64,
    accept: bool,
    decline_reason: Option<&str>,
) -> Result<(QueueItem, Option<i64>), SyncError> {
    let now = now_rfc3339();
    let idempotency_key = Uuid::new_v4().to_string();
    let next_status = if accept { "accepted" } else { "rejected" };
    let reason = if accept {
        None
    } else {
        decline_reason.map(|s| s.trim().to_string())
    };

    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let show = require_mutable_connected_show(&tx, show_id)?;
    let (cloud_id, status): (Option<String>, String) = tx
        .query_row(
            "SELECT cloud_request_id, status FROM queue_items WHERE id = ?1 AND show_id = ?2",
            params![item_id, show_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(QueueError::ItemNotFound(item_id))?;
    if accept && status != "pending" {
        return Err(QueueError::InvalidState("only pending requests can be accepted").into());
    }
    if !accept && !matches!(status.as_str(), "pending" | "accepted" | "up_next") {
        return Err(
            QueueError::InvalidState("only pending or active requests can be declined").into(),
        );
    }

    tx.execute(
        "UPDATE queue_items SET status = ?1, decline_reason = ?2, updated_at = ?3 WHERE id = ?4",
        params![next_status, reason.as_deref().unwrap_or(""), now, item_id],
    )?;

    let seq = if let Some(cid) = cloud_id {
        let payload = serde_json::to_string(&PatchOutboxPayload {
            status: next_status.to_string(),
            decline_reason: reason,
            played_disc: None,
            played_brand: None,
            performed_at: None,
        })?;
        tx.execute(
            "INSERT INTO sync_outbox (
                show_id, idempotency_key, op_kind, target_cloud_id,
                expected_queue_version, payload_json, created_at
             ) VALUES (?1, ?2, 'patch_status', ?3, ?4, ?5, ?6)",
            params![
                show_id,
                idempotency_key,
                cid,
                show.queue_version,
                payload,
                now
            ],
        )?;
        Some(tx.last_insert_rowid())
    } else {
        None
    };
    tx.commit()?;

    Ok((get_queue_item(store, item_id)?, seq))
}

/// Atomically marks a connected request `completed` with stamped `played_disc`,
/// `played_brand`, and exact wall-clock `performed_at` in both `queue_items` and `sync_outbox` (HC07).
pub fn connected_complete_item(
    store: &mut Store,
    show_id: i64,
    item_id: i64,
    played_disc: &str,
    played_brand: &str,
) -> Result<(QueueItem, Option<i64>), SyncError> {
    let performed_at = now_rfc3339();
    let idempotency_key = Uuid::new_v4().to_string();

    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let show = require_mutable_connected_show(&tx, show_id)?;
    let (cloud_id, status): (Option<String>, String) = tx
        .query_row(
            "SELECT cloud_request_id, status FROM queue_items WHERE id = ?1 AND show_id = ?2",
            params![item_id, show_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(QueueError::ItemNotFound(item_id))?;
    if !matches!(status.as_str(), "up_next" | "accepted") {
        return Err(QueueError::InvalidState("cannot complete a non-active item").into());
    }

    tx.execute(
        "UPDATE queue_items
         SET status = 'completed', played_disc = ?1, played_brand = ?2,
             performed_at = ?3, updated_at = ?3
         WHERE id = ?4",
        params![
            played_disc.trim(),
            played_brand.trim(),
            performed_at,
            item_id
        ],
    )?;

    let seq = if let Some(cid) = cloud_id {
        let payload = serde_json::to_string(&PatchOutboxPayload {
            status: "completed".to_string(),
            decline_reason: None,
            played_disc: (!played_disc.trim().is_empty()).then(|| played_disc.trim().to_string()),
            played_brand: (!played_brand.trim().is_empty())
                .then(|| played_brand.trim().to_string()),
            performed_at: Some(performed_at.clone()),
        })?;
        tx.execute(
            "INSERT INTO sync_outbox (
                show_id, idempotency_key, op_kind, target_cloud_id,
                expected_queue_version, payload_json, performed_at, created_at
             ) VALUES (?1, ?2, 'patch_status', ?3, ?4, ?5, ?6, ?6)",
            params![
                show_id,
                idempotency_key,
                cid,
                show.queue_version,
                payload,
                performed_at
            ],
        )?;
        Some(tx.last_insert_rowid())
    } else {
        None
    };
    tx.commit()?;

    Ok((get_queue_item(store, item_id)?, seq))
}

/// Atomically defers a connected item 3 spots locally and enqueues `POST .../defer` (US07).
pub fn connected_defer_item(
    store: &mut Store,
    show_id: i64,
    item_id: i64,
) -> Result<Option<i64>, SyncError> {
    let now = now_rfc3339();
    let idempotency_key = Uuid::new_v4().to_string();

    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let show = require_mutable_connected_show(&tx, show_id)?;
    let mut ids: Vec<i64> = {
        let mut stmt = tx.prepare(
            "SELECT id FROM queue_items
             WHERE show_id = ?1 AND status IN ('up_next', 'accepted')
             ORDER BY CASE WHEN status = 'up_next' THEN 0 ELSE 1 END, local_rank ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![show_id], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let Some(pos) = ids.iter().position(|&id| id == item_id) else {
        return Err(QueueError::ItemNotFound(item_id).into());
    };
    let cloud_id: Option<String> = tx.query_row(
        "SELECT cloud_request_id FROM queue_items WHERE id = ?1",
        params![item_id],
        |row| row.get(0),
    )?;

    let moved = ids.remove(pos);
    let target_pos = (pos + 3).min(ids.len());
    ids.insert(target_pos, moved);

    tx.execute(
        "UPDATE queue_items SET status = 'accepted', updated_at = ?1 WHERE id = ?2",
        params![now, item_id],
    )?;
    for (idx, id) in ids.iter().enumerate() {
        tx.execute(
            "UPDATE queue_items SET local_rank = ?1, updated_at = ?2 WHERE id = ?3",
            params![(idx + 1) as i64, now, id],
        )?;
    }

    let seq = if let Some(cid) = cloud_id {
        tx.execute(
            "INSERT INTO sync_outbox (
                show_id, idempotency_key, op_kind, target_cloud_id,
                expected_queue_version, payload_json, created_at
             ) VALUES (?1, ?2, 'defer', ?3, ?4, '{}', ?5)",
            params![show_id, idempotency_key, cid, show.queue_version, now],
        )?;
        Some(tx.last_insert_rowid())
    } else {
        None
    };
    tx.commit()?;
    Ok(seq)
}

/// Atomically reorders active cloud items locally and enqueues a fenced `reorder` outbox op.
pub fn connected_reorder_active(
    store: &mut Store,
    show_id: i64,
    ordered_cloud_ids: &[String],
) -> Result<i64, SyncError> {
    let now = now_rfc3339();
    let idempotency_key = Uuid::new_v4().to_string();

    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let show = require_mutable_connected_show(&tx, show_id)?;
    let current_cids: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT cloud_request_id FROM queue_items
             WHERE show_id = ?1 AND status IN ('up_next', 'accepted') AND cloud_request_id IS NOT NULL
             ORDER BY CASE WHEN status = 'up_next' THEN 0 ELSE 1 END, local_rank ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![show_id], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let active_set: HashSet<&str> = current_cids.iter().map(String::as_str).collect();
    let mut final_order: Vec<String> = Vec::with_capacity(current_cids.len());
    let mut placed: HashSet<String> = HashSet::new();
    for cid in ordered_cloud_ids {
        if active_set.contains(cid.as_str()) && placed.insert(cid.clone()) {
            final_order.push(cid.clone());
        }
    }
    for cid in current_cids {
        if placed.insert(cid.clone()) {
            final_order.push(cid);
        }
    }

    for (idx, cid) in final_order.iter().enumerate() {
        tx.execute(
            "UPDATE queue_items SET local_rank = ?1, updated_at = ?2
             WHERE show_id = ?3 AND cloud_request_id = ?4",
            params![(idx + 1) as i64, now, show_id, cid],
        )?;
    }
    let payload = serde_json::to_string(&ReorderOutboxPayload { order: final_order })?;
    tx.execute(
        "INSERT INTO sync_outbox (
            show_id, idempotency_key, op_kind, target_cloud_id,
            expected_queue_version, payload_json, created_at
         ) VALUES (?1, ?2, 'reorder', NULL, ?3, ?4, ?5)",
        params![show_id, idempotency_key, show.queue_version, payload, now],
    )?;
    let seq = tx.last_insert_rowid();
    tx.commit()?;
    Ok(seq)
}

/// Appends a walk-up addition during a Connected show strictly after the 3-position
/// Stage Lock Buffer (HC05).
pub fn connected_add_walkup_after_stage_lock(
    store: &mut Store,
    show_id: i64,
    input: WalkupInput,
) -> Result<QueueItem, SyncError> {
    if input.singer_name.trim().is_empty() || input.song_title.trim().is_empty() {
        return Err(QueueError::EmptyRequiredField.into());
    }
    let now = now_rfc3339();
    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let show = require_mutable_connected_show(&tx, show_id)?;
    let cloud_id = Uuid::new_v4().to_string();

    let max_rank: i64 = tx.query_row(
        "SELECT COALESCE(MAX(local_rank), 0) FROM queue_items
         WHERE show_id = ?1 AND status IN ('up_next', 'accepted')",
        params![show_id],
        |row| row.get(0),
    )?;
    let target_rank = max_rank.max(STAGE_LOCK_BUFFER_SIZE as i64) + 1;

    tx.execute(
        "INSERT INTO queue_items (
            show_id, singer_name, track_id, song_id, song_title, song_artist,
            key_change, notes, status, local_rank, round, singer_turn, created_at, updated_at,
            cloud_request_id, is_host_walkup
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'accepted', ?9, 1, 1, ?10, ?10, ?11, 1)",
        params![
            show_id,
            input.singer_name.trim(),
            input.track_id,
            input.song_id.trim(),
            input.song_title.trim(),
            input.song_artist.trim(),
            i64::from(input.key_change.clamp(-6, 6)),
            input.notes.trim(),
            target_rank,
            now,
            cloud_id,
        ],
    )?;
    let id = tx.last_insert_rowid();
    let payload = serde_json::to_string(&CreateWalkupPayload {
        request_id: cloud_id.clone(),
        singer_name: input.singer_name.trim().into(),
        song_id: input.song_id.trim().into(),
        song_title: input.song_title.trim().into(),
        song_artist: input.song_artist.trim().into(),
        key_change: input.key_change.clamp(-6, 6),
        expected_queue_version: None,
    })?;
    tx.execute(
        "INSERT INTO sync_outbox (show_id, idempotency_key, op_kind, target_cloud_id,
                                 expected_queue_version, payload_json, created_at)
         VALUES (?1, ?2, 'create_walkup', ?3, ?4, ?5, ?6)",
        params![
            show_id,
            Uuid::new_v4().to_string(),
            cloud_id,
            show.queue_version,
            payload,
            now
        ],
    )?;
    tx.commit()?;
    Ok(get_queue_item(store, id)?)
}

/// Atomically cancels an active connected item locally and enqueues `PATCH -> cancelled` (HC07).
pub fn connected_cancel_item(
    store: &mut Store,
    show_id: i64,
    item_id: i64,
) -> Result<Option<i64>, SyncError> {
    let now = now_rfc3339();
    let idempotency_key = Uuid::new_v4().to_string();

    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let show = require_mutable_connected_show(&tx, show_id)?;
    let (cloud_id, status): (Option<String>, String) = tx
        .query_row(
            "SELECT cloud_request_id, status FROM queue_items WHERE id = ?1 AND show_id = ?2",
            params![item_id, show_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(QueueError::ItemNotFound(item_id))?;
    if !matches!(status.as_str(), "up_next" | "accepted") {
        return Err(QueueError::InvalidState("cannot remove a completed or cancelled item").into());
    }

    tx.execute(
        "UPDATE queue_items SET status = 'cancelled', updated_at = ?1 WHERE id = ?2",
        params![now, item_id],
    )?;

    let seq = if let Some(cid) = cloud_id {
        let payload = serde_json::to_string(&PatchOutboxPayload {
            status: "cancelled".to_string(),
            decline_reason: None,
            played_disc: None,
            played_brand: None,
            performed_at: None,
        })?;
        tx.execute(
            "INSERT INTO sync_outbox (
                show_id, idempotency_key, op_kind, target_cloud_id,
                expected_queue_version, payload_json, created_at
             ) VALUES (?1, ?2, 'patch_status', ?3, ?4, ?5, ?6)",
            params![
                show_id,
                idempotency_key,
                cid,
                show.queue_version,
                payload,
                now
            ],
        )?;
        Some(tx.last_insert_rowid())
    } else {
        None
    };
    tx.commit()?;
    Ok(seq)
}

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
