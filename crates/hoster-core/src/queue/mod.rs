mod connected_edits;
pub mod connected_ops;
pub mod outbox;
pub mod sync;
pub mod types;

use std::collections::HashSet;

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::store::Store;
pub use types::{
    QueueError, QueueItem, QueueItemPatch, RecoveredSession, ShowMode, ShowRecord, WalkupInput,
    normalize_multiplex_mode, now_rfc3339,
};
use types::{map_queue_item_row, map_show_row};

const QUEUE_ITEM_SELECT_COLS: &str =
    "id, show_id, cloud_request_id, singer_name, track_id, song_id,
    song_title, song_artist, is_write_in, video_url, key_change,
    notes, decline_reason, played_disc, played_brand, status,
    local_rank, round, singer_turn, created_at, updated_at, performed_at,
    tempo_ratio, multiplex_mode";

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

fn ensure_show_mutable(store: &Store, show_id: i64) -> Result<ShowRecord, QueueError> {
    let show = get_show(store, show_id)?;
    if show.status == "ended" {
        return Err(QueueError::InvalidState("cannot mutate an ended show"));
    }
    Ok(show)
}

pub fn set_show_status(
    store: &Store,
    show_id: i64,
    status: &str,
) -> Result<ShowRecord, QueueError> {
    if !matches!(status, "active" | "paused" | "ended") {
        return Err(QueueError::InvalidState("unsupported show status"));
    }
    let current = get_show(store, show_id)?;
    if current.status == "ended" && status != "ended" {
        return Err(QueueError::InvalidState("cannot reopen an ended show"));
    }
    store.conn().execute(
        "UPDATE shows SET status = ?1, updated_at = ?2 WHERE id = ?3",
        params![status, now_rfc3339(), show_id],
    )?;
    get_show(store, show_id)
}

pub fn update_show_announcement(
    store: &Store,
    show_id: i64,
    announcement: &str,
) -> Result<ShowRecord, QueueError> {
    ensure_show_mutable(store, show_id)?;
    store.conn().execute(
        "UPDATE shows SET announcement = ?1, updated_at = ?2 WHERE id = ?3",
        params![announcement.trim(), now_rfc3339(), show_id],
    )?;
    get_show(store, show_id)
}

pub fn update_show_rotation_mode(
    store: &Store,
    show_id: i64,
    rotation_mode: &str,
) -> Result<ShowRecord, QueueError> {
    if !matches!(
        rotation_mode,
        "fair_priority" | "round_robin" | "fcfs" | "manual"
    ) {
        return Err(QueueError::InvalidState("unsupported rotation_mode"));
    }
    ensure_show_mutable(store, show_id)?;
    store.conn().execute(
        "UPDATE shows SET rotation_mode = ?1, updated_at = ?2 WHERE id = ?3",
        params![rotation_mode, now_rfc3339(), show_id],
    )?;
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
    ensure_show_mutable(store, show_id)?;

    let now = now_rfc3339();
    let key_change = i64::from(input.key_change.clamp(-6, 6));

    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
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
    let sql = format!("SELECT {QUEUE_ITEM_SELECT_COLS} FROM queue_items WHERE id = ?1");
    store
        .conn()
        .query_row(&sql, params![item_id], map_queue_item_row)
        .optional()?
        .ok_or(QueueError::ItemNotFound(item_id))
}

/// Lists pending staging items waiting for host triage.
pub fn list_staging_queue(store: &Store, show_id: i64) -> Result<Vec<QueueItem>, QueueError> {
    let sql = format!(
        "SELECT {QUEUE_ITEM_SELECT_COLS} FROM queue_items
         WHERE show_id = ?1 AND status = 'pending'
         ORDER BY id ASC"
    );
    let mut stmt = store.conn().prepare(&sql)?;
    let rows = stmt.query_map(params![show_id], map_queue_item_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

/// Lists active queue items (`up_next` first, then `accepted` ordered by `local_rank`).
pub fn list_active_queue(store: &Store, show_id: i64) -> Result<Vec<QueueItem>, QueueError> {
    let sql = format!(
        "SELECT {QUEUE_ITEM_SELECT_COLS} FROM queue_items
         WHERE show_id = ?1 AND status IN ('up_next', 'accepted')
         ORDER BY CASE WHEN status = 'up_next' THEN 0 ELSE 1 END, local_rank ASC, id ASC"
    );
    let mut stmt = store.conn().prepare(&sql)?;
    let rows = stmt.query_map(params![show_id], map_queue_item_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

/// Lists completed performance history for a show in reverse chronological order.
pub fn list_history(store: &Store, show_id: i64) -> Result<Vec<QueueItem>, QueueError> {
    let sql = format!(
        "SELECT {QUEUE_ITEM_SELECT_COLS} FROM queue_items
         WHERE show_id = ?1 AND status = 'completed'
         ORDER BY performed_at DESC, id DESC"
    );
    let mut stmt = store.conn().prepare(&sql)?;
    let rows = stmt.query_map(params![show_id], map_queue_item_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

/// Atomically reorders active queue items to match `ordered_ids`, appending any
/// omitted active items in their prior relative order to prevent rank collisions.
pub fn reorder_active_queue(
    store: &mut Store,
    show_id: i64,
    ordered_ids: &[i64],
) -> Result<Vec<QueueItem>, QueueError> {
    ensure_show_mutable(store, show_id)?;
    let now = now_rfc3339();

    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current_ids: Vec<i64> = {
        let mut stmt = tx.prepare(
            "SELECT id FROM queue_items
             WHERE show_id = ?1 AND status IN ('up_next', 'accepted')
             ORDER BY CASE WHEN status = 'up_next' THEN 0 ELSE 1 END, local_rank ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![show_id], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let active_set: HashSet<i64> = current_ids.iter().copied().collect();
    let mut final_order = Vec::with_capacity(current_ids.len());
    let mut placed = HashSet::with_capacity(current_ids.len());

    for &id in ordered_ids {
        if active_set.contains(&id) && placed.insert(id) {
            final_order.push(id);
        }
    }
    for id in current_ids {
        if placed.insert(id) {
            final_order.push(id);
        }
    }

    for (idx, item_id) in final_order.into_iter().enumerate() {
        tx.execute(
            "UPDATE queue_items SET local_rank = ?1, updated_at = ?2
             WHERE id = ?3 AND show_id = ?4",
            params![(idx + 1) as i64, now, item_id, show_id],
        )?;
    }
    tx.commit()?;
    list_active_queue(store, show_id)
}

/// Edits track/version/key/notes inline on an active queue item (rejects terminal items).
pub fn edit_queue_item(
    store: &Store,
    item_id: i64,
    patch: QueueItemPatch,
) -> Result<QueueItem, QueueError> {
    let mut item = get_queue_item(store, item_id)?;
    ensure_show_mutable(store, item.show_id)?;
    if !matches!(item.status.as_str(), "up_next" | "accepted") {
        return Err(QueueError::InvalidState(
            "cannot edit a terminal queue item",
        ));
    }

    if let Some(track_id) = patch.track_id {
        item.track_id = track_id;
    }
    if let Some(singer) = patch.singer_name {
        if singer.trim().is_empty() {
            return Err(QueueError::EmptyRequiredField);
        }
        item.singer_name = singer.trim().to_string();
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
    if let Some(tempo) = patch.tempo_ratio
        && tempo.is_finite()
    {
        item.tempo_ratio = tempo.clamp(0.80, 1.20);
    }
    if let Some(mux) = patch.multiplex_mode {
        item.multiplex_mode = normalize_multiplex_mode(&mux).to_string();
    }
    if let Some(notes) = patch.notes {
        item.notes = notes.trim().to_string();
    }

    store.conn().execute(
        "UPDATE queue_items
         SET singer_name = ?1, track_id = ?2, song_id = ?3, song_title = ?4, song_artist = ?5,
             key_change = ?6, tempo_ratio = ?7, multiplex_mode = ?8, notes = ?9, updated_at = ?10
         WHERE id = ?11 AND status IN ('up_next', 'accepted')",
        params![
            item.singer_name,
            item.track_id,
            item.song_id,
            item.song_title,
            item.song_artist,
            i64::from(item.key_change),
            f64::from(item.tempo_ratio),
            item.multiplex_mode,
            item.notes,
            now_rfc3339(),
            item_id,
        ],
    )?;
    get_queue_item(store, item_id)
}

/// Aborts an active Stage performance, returning `up_next` to `accepted` without logging completion.
pub fn stop_stage_item(store: &Store, show_id: i64, item_id: i64) -> Result<QueueItem, QueueError> {
    ensure_show_mutable(store, show_id)?;
    let changed = store.conn().execute(
        "UPDATE queue_items SET status = 'accepted', updated_at = ?1
         WHERE id = ?2 AND show_id = ?3 AND status IN ('up_next', 'accepted')",
        params![now_rfc3339(), item_id, show_id],
    )?;
    if changed == 0 {
        return Err(QueueError::ItemNotFound(item_id));
    }
    get_queue_item(store, item_id)
}

/// Removes an active queue item (`status = 'cancelled'`). Refuses to overwrite completed history.
pub fn remove_queue_item(store: &Store, item_id: i64) -> Result<(), QueueError> {
    let item = get_queue_item(store, item_id)?;
    ensure_show_mutable(store, item.show_id)?;
    if !matches!(item.status.as_str(), "up_next" | "accepted") {
        return Err(QueueError::InvalidState(
            "cannot remove a completed or cancelled item",
        ));
    }
    store.conn().execute(
        "UPDATE queue_items SET status = 'cancelled', updated_at = ?1
         WHERE id = ?2 AND status IN ('up_next', 'accepted')",
        params![now_rfc3339(), item_id],
    )?;
    Ok(())
}

/// Declines a pending or active queue item with an optional reason (`status = 'rejected'`).
pub fn decline_queue_item(
    store: &Store,
    item_id: i64,
    decline_reason: &str,
) -> Result<QueueItem, QueueError> {
    let item = get_queue_item(store, item_id)?;
    ensure_show_mutable(store, item.show_id)?;
    if !matches!(item.status.as_str(), "pending" | "accepted" | "up_next") {
        return Err(QueueError::InvalidState(
            "only pending or active items can be declined",
        ));
    }
    store.conn().execute(
        "UPDATE queue_items SET status = 'rejected', decline_reason = ?1, updated_at = ?2
         WHERE id = ?3 AND status IN ('pending', 'accepted', 'up_next')",
        params![decline_reason.trim(), now_rfc3339(), item_id],
    )?;
    get_queue_item(store, item_id)
}

/// Calls an item to the stage (`status = 'up_next'`), demoting any previous `up_next` to `accepted`.
pub fn call_to_stage(
    store: &mut Store,
    show_id: i64,
    item_id: i64,
) -> Result<QueueItem, QueueError> {
    ensure_show_mutable(store, show_id)?;
    let now = now_rfc3339();
    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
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

/// 1-click Defer: atomically bumps an absent singer down 3 active spots and resets
/// `up_next` to `accepted` without logging a completion (US02).
pub fn defer_three(
    store: &mut Store,
    show_id: i64,
    item_id: i64,
) -> Result<Vec<QueueItem>, QueueError> {
    ensure_show_mutable(store, show_id)?;
    let now = now_rfc3339();

    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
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
        return Err(QueueError::ItemNotFound(item_id));
    };
    let moved = ids.remove(pos);
    let target_pos = (pos + 3).min(ids.len());
    ids.insert(target_pos, moved);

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
    ensure_show_mutable(store, show_id)?;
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

/// 1-click Re-Queue from session history, pre-populating the singer's prior DSP settings (US02).
pub fn requeue_from_history(
    store: &mut Store,
    show_id: i64,
    history_item_id: i64,
) -> Result<QueueItem, QueueError> {
    let prior = get_queue_item(store, history_item_id)?;
    if prior.show_id != show_id || prior.status != "completed" {
        return Err(QueueError::InvalidState(
            "requeue_from_history requires a completed item from the same show",
        ));
    }
    let created = add_walkup(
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
    )?;
    edit_queue_item(
        store,
        created.id,
        QueueItemPatch {
            tempo_ratio: Some(prior.tempo_ratio),
            multiplex_mode: Some(prior.multiplex_mode),
            ..Default::default()
        },
    )
}

/// Restores active/paused show, queue order, performance history, and Vibe cursor on startup (HC10).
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
            "SELECT cursor_idx FROM vibe_sources ORDER BY id DESC LIMIT 1",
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
