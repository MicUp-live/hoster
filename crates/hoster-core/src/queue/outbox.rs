use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::audio::mixer::{BusState, MixerCommand, MixerHandles};
use crate::client::{
    ClientError, CreateWalkupPayload, MicupClient, ReorderPayload, RequestStatusPatch,
    validate_http_url,
};
use crate::queue::sync::{
    AnnouncementOutboxPayload, PatchOutboxPayload, PollSyncOutcome, ReorderOutboxPayload,
    ShowStatusOutboxPayload, SyncError, poll_and_merge_cloud_queue,
    poll_and_merge_cloud_queue_with_requests, require_connected_show,
};
use crate::queue::types::{QueueError, now_rfc3339};
use crate::store::Store;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxEntry {
    pub seq: i64,
    pub show_id: i64,
    pub idempotency_key: String,
    pub op_kind: String,
    pub target_cloud_id: Option<String>,
    pub expected_queue_version: i64,
    pub payload_json: String,
    pub performed_at: Option<String>,
    pub attempts: i64,
    pub conflict_json: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrainOutcome {
    Empty,
    Applied {
        seq: i64,
        new_queue_version: i64,
    },
    RetiredIdempotent {
        seq: i64,
        current_queue_version: i64,
    },
    OfflineRetryable {
        seq: i64,
        attempts: i64,
        retry_after_secs: Option<u64>,
    },
    AuthRequired,
    ConflictRequiresChoice {
        seq: i64,
        expected_version: i64,
        current_version: i64,
    },
    Quarantined {
        seq: i64,
        reason: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictChoice {
    AdoptCloudOrder,
    ApplyLocalOrderAtCurrentVersion,
}

pub fn list_outbox(store: &Store, show_id: i64) -> Result<Vec<OutboxEntry>, SyncError> {
    let mut stmt = store.conn().prepare(
        "SELECT seq, show_id, idempotency_key, op_kind, target_cloud_id,
                expected_queue_version, payload_json, performed_at, attempts,
                conflict_json, created_at
         FROM sync_outbox
         WHERE show_id = ?1
         ORDER BY seq ASC",
    )?;
    let rows = stmt.query_map(params![show_id], |row| {
        Ok(OutboxEntry {
            seq: row.get(0)?,
            show_id: row.get(1)?,
            idempotency_key: row.get(2)?,
            op_kind: row.get(3)?,
            target_cloud_id: row.get(4)?,
            expected_queue_version: row.get(5)?,
            payload_json: row.get(6)?,
            performed_at: row.get(7)?,
            attempts: row.get(8)?,
            conflict_json: row.get(9)?,
            created_at: row.get(10)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

/// Drains the oldest durable `sync_outbox` entry with fenced `expected_queue_version`
/// advancement and bounded `409` conflict reload/reconciliation (HC07).
pub fn drain_outbox_once(
    store: &mut Store,
    client: &MicupClient,
    show_id: i64,
) -> Result<DrainOutcome, SyncError> {
    let show = require_connected_show(store.conn(), show_id)?;
    let event_id = show
        .cloud_event_id
        .clone()
        .ok_or(SyncError::NotConnectedShow(show_id))?;

    let entries = list_outbox(store, show_id)?;
    let Some(entry) = entries.into_iter().next() else {
        return Ok(DrainOutcome::Empty);
    };
    if entry.conflict_json.is_some() {
        return Ok(DrainOutcome::ConflictRequiresChoice {
            seq: entry.seq,
            expected_version: entry.expected_queue_version,
            current_version: show.queue_version,
        });
    }

    match execute_outbox_entry(client, &event_id, &entry) {
        Ok(new_ver_opt) => {
            let new_ver = new_ver_opt
                .unwrap_or(show.queue_version)
                .max(show.queue_version);
            commit_outbox_applied(store, show_id, &entry, new_ver)?;
            Ok(DrainOutcome::Applied {
                seq: entry.seq,
                new_queue_version: new_ver,
            })
        }
        Err(ClientError::Unauthorized) => Ok(DrainOutcome::AuthRequired),
        Err(ClientError::Transport(_)) => {
            let attempts = bump_outbox_attempts(store, entry.seq)?;
            Ok(DrainOutcome::OfflineRetryable {
                seq: entry.seq,
                attempts,
                retry_after_secs: None,
            })
        }
        Err(ClientError::Retryable {
            retry_after_secs, ..
        }) => {
            let attempts = bump_outbox_attempts(store, entry.seq)?;
            Ok(DrainOutcome::OfflineRetryable {
                seq: entry.seq,
                attempts,
                retry_after_secs,
            })
        }
        Err(ClientError::QueueVersionConflict {
            expected, current, ..
        }) => handle_version_conflict(store, client, show_id, &event_id, &entry, expected, current),
        Err(err) if is_terminal_client_error(&entry, &err) => {
            quarantine_outbox_entry(store, show_id, entry.seq, &err.to_string())
        }
        Err(err) => Err(SyncError::Client(err)),
    }
}

/// Atomically deletes the applied outbox entry, advances `shows.queue_version`,
/// re-applies local rank if it was a reorder, and advances subsequent queued offline
/// outbox rows that were fenced on the same prior version (preventing self-409s).
fn commit_outbox_applied(
    store: &mut Store,
    show_id: i64,
    entry: &OutboxEntry,
    new_ver: i64,
) -> Result<(), SyncError> {
    let now = now_rfc3339();
    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "DELETE FROM sync_outbox WHERE seq = ?1 AND show_id = ?2",
        params![entry.seq, show_id],
    )?;
    tx.execute(
        "UPDATE shows SET queue_version = MAX(queue_version, ?1), updated_at = ?2,
                          queue_snapshot_version = CASE WHEN queue_snapshot_version >= ?1 THEN NULL
                                                        ELSE queue_snapshot_version END
         WHERE id = ?3",
        params![new_ver, now, show_id],
    )?;
    // Only advance subsequent rows when the server incremented by exactly 1
    // (pure self-advance); larger jumps indicate concurrent edits that must 409-check.
    if new_ver == entry.expected_queue_version + 1 {
        tx.execute(
            "UPDATE sync_outbox
             SET expected_queue_version = ?1
             WHERE show_id = ?2 AND conflict_json IS NULL AND expected_queue_version = ?3",
            params![new_ver, show_id, entry.expected_queue_version],
        )?;
    }

    if entry.op_kind == "reorder"
        && let Ok(p) = serde_json::from_str::<ReorderOutboxPayload>(&entry.payload_json)
    {
        for (idx, cid) in p.order.iter().enumerate() {
            tx.execute(
                "UPDATE queue_items SET local_rank = ?1, updated_at = ?2
                 WHERE show_id = ?3 AND cloud_request_id = ?4",
                params![(idx + 1) as i64, now, show_id, cid],
            )?;
        }
    }

    tx.commit()?;
    Ok(())
}

fn execute_outbox_entry(
    client: &MicupClient,
    event_id: &str,
    entry: &OutboxEntry,
) -> Result<Option<i64>, ClientError> {
    match entry.op_kind.as_str() {
        "create_walkup" => {
            let mut payload: CreateWalkupPayload = serde_json::from_str(&entry.payload_json)
                .map_err(|err| ClientError::Decode(err.to_string()))?;
            payload.expected_queue_version = Some(entry.expected_queue_version);
            Ok(client
                .create_host_walkup(event_id, &payload, &entry.idempotency_key)?
                .queue_version)
        }
        "patch_status" => {
            let target = entry.target_cloud_id.as_deref().ok_or_else(|| {
                ClientError::Decode("patch_status outbox row missing target_cloud_id".to_string())
            })?;
            let p: PatchOutboxPayload = serde_json::from_str(&entry.payload_json)
                .map_err(|e| ClientError::Decode(e.to_string()))?;
            let patch = RequestStatusPatch {
                status: p.status,
                decline_reason: p.decline_reason,
                played_disc: p.played_disc,
                played_brand: p.played_brand,
                performed_at: p.performed_at,
                expected_queue_version: Some(entry.expected_queue_version),
            };
            let res = client.patch_request_status(
                event_id,
                target,
                &patch,
                Some(&entry.idempotency_key),
            )?;
            Ok(res.queue_version)
        }
        "reorder" => {
            let p: ReorderOutboxPayload = serde_json::from_str(&entry.payload_json)
                .map_err(|e| ClientError::Decode(e.to_string()))?;
            let res = client.reorder_requests(
                event_id,
                &ReorderPayload {
                    order: p.order,
                    expected_queue_version: Some(entry.expected_queue_version),
                },
                Some(&entry.idempotency_key),
            )?;
            Ok(res.queue_version)
        }
        "defer" => {
            let target = entry.target_cloud_id.as_deref().ok_or_else(|| {
                ClientError::Decode("defer outbox row missing target_cloud_id".to_string())
            })?;
            let res = client.defer_request(
                event_id,
                target,
                Some(entry.expected_queue_version),
                Some(&entry.idempotency_key),
            )?;
            Ok(res.queue_version)
        }
        "show_status" => {
            let p: ShowStatusOutboxPayload = serde_json::from_str(&entry.payload_json)
                .map_err(|e| ClientError::Decode(e.to_string()))?;
            match p.status.as_str() {
                "paused" => {
                    client.pause_event(event_id)?;
                }
                "active" => {
                    client.resume_event(event_id)?;
                }
                "ended" => {
                    let sb_id = p.songbook_id.as_deref().ok_or_else(|| {
                        ClientError::Decode("show_status ended missing songbook_id".to_string())
                    })?;
                    client.end_event(sb_id, event_id)?;
                }
                other => {
                    return Err(ClientError::Decode(format!(
                        "unknown show_status value: {other}"
                    )));
                }
            }
            Ok(None)
        }
        "update_announcement" => {
            let p: AnnouncementOutboxPayload = serde_json::from_str(&entry.payload_json)
                .map_err(|e| ClientError::Decode(e.to_string()))?;
            client.update_event(
                event_id,
                &serde_json::json!({ "announcement": p.announcement }),
            )?;
            Ok(None)
        }
        other => Err(ClientError::Decode(format!(
            "unknown outbox op_kind: {other}"
        ))),
    }
}

fn handle_version_conflict(
    store: &mut Store,
    client: &MicupClient,
    show_id: i64,
    event_id: &str,
    entry: &OutboxEntry,
    expected: i64,
    current: i64,
) -> Result<DrainOutcome, SyncError> {
    store.conn().execute(
        "UPDATE shows SET queue_version = MAX(queue_version, ?1) WHERE id = ?2",
        params![current, show_id],
    )?;
    let (outcome, fetched_requests) =
        poll_and_merge_cloud_queue_with_requests(store, client, show_id, true)?;
    let authoritative_ver = match outcome {
        PollSyncOutcome::Merged { queue_version, .. }
        | PollSyncOutcome::Unchanged { queue_version } => queue_version.max(current),
    };

    let can_rebase = match (
        entry.op_kind.as_str(),
        entry.target_cloud_id.as_deref(),
        fetched_requests,
    ) {
        ("create_walkup", Some(id), Some(requests)) => {
            if requests.iter().any(|request| request.id == id) {
                retire_outbox_entry(store, show_id, entry.seq, false)?;
                return Ok(DrainOutcome::RetiredIdempotent {
                    seq: entry.seq,
                    current_queue_version: authoritative_ver,
                });
            }
            false
        }
        ("patch_status", Some(id), Some(requests)) => {
            let p: PatchOutboxPayload = serde_json::from_str(&entry.payload_json)?;
            let Some(request) = requests.iter().find(|request| request.id == id) else {
                return quarantine_outbox_entry(
                    store,
                    show_id,
                    entry.seq,
                    "Request is absent from the current cloud session",
                );
            };
            if request.status == p.status {
                retire_outbox_entry(store, show_id, entry.seq, false)?;
                return Ok(DrainOutcome::RetiredIdempotent {
                    seq: entry.seq,
                    current_queue_version: authoritative_ver,
                });
            }
            true
        }
        _ => false,
    };
    if can_rebase {
        // Bounded auto-rebase (<= 1 retry at authoritative_ver) independent of offline transport attempts.
        let mut rebased = entry.clone();
        rebased.expected_queue_version = authoritative_ver;
        store.conn().execute(
            "UPDATE sync_outbox SET expected_queue_version = ?1 WHERE seq = ?2 AND show_id = ?3",
            params![authoritative_ver, entry.seq, show_id],
        )?;
        match execute_outbox_entry(client, event_id, &rebased) {
            Ok(new_ver_opt) => {
                let final_ver = new_ver_opt
                    .unwrap_or(authoritative_ver)
                    .max(authoritative_ver);
                commit_outbox_applied(store, show_id, &rebased, final_ver)?;
                return Ok(DrainOutcome::Applied {
                    seq: entry.seq,
                    new_queue_version: final_ver,
                });
            }
            Err(ClientError::Unauthorized) => return Ok(DrainOutcome::AuthRequired),
            Err(ClientError::Transport(_)) => {
                let attempts = bump_outbox_attempts(store, entry.seq)?;
                return Ok(DrainOutcome::OfflineRetryable {
                    seq: entry.seq,
                    attempts,
                    retry_after_secs: None,
                });
            }
            Err(ClientError::Retryable {
                retry_after_secs, ..
            }) => {
                let attempts = bump_outbox_attempts(store, entry.seq)?;
                return Ok(DrainOutcome::OfflineRetryable {
                    seq: entry.seq,
                    attempts,
                    retry_after_secs,
                });
            }
            Err(ClientError::QueueVersionConflict { .. }) => {
                // Exhausted bounded 1-retry budget; fall through to explicit host choice.
            }
            Err(err) if is_terminal_client_error(entry, &err) => {
                return quarantine_outbox_entry(store, show_id, entry.seq, &err.to_string());
            }
            Err(err) => return Err(SyncError::Client(err)),
        }
    }

    // 3. Reorder conflicts or exhausted retries pause for explicit 1-click host choice.
    let conflict_json = serde_json::json!({
        "expected_queue_version": expected,
        "current_queue_version": authoritative_ver,
    })
    .to_string();
    store.conn().execute(
        "UPDATE sync_outbox SET conflict_json = ?1, expected_queue_version = ?2
         WHERE seq = ?3 AND show_id = ?4",
        params![conflict_json, authoritative_ver, entry.seq, show_id],
    )?;

    Ok(DrainOutcome::ConflictRequiresChoice {
        seq: entry.seq,
        expected_version: expected,
        current_version: authoritative_ver,
    })
}

/// Applies the KJ's explicit 1-click conflict resolution choice (HC07).
pub fn resolve_outbox_conflict(
    store: &mut Store,
    client: &MicupClient,
    show_id: i64,
    seq: i64,
    choice: ConflictChoice,
) -> Result<DrainOutcome, SyncError> {
    match choice {
        ConflictChoice::AdoptCloudOrder => {
            retire_outbox_entry(store, show_id, seq, true)?;
            let ver = match poll_and_merge_cloud_queue(store, client, show_id, true)? {
                PollSyncOutcome::Merged { queue_version, .. }
                | PollSyncOutcome::Unchanged { queue_version } => queue_version,
            };
            Ok(DrainOutcome::RetiredIdempotent {
                seq,
                current_queue_version: ver,
            })
        }
        ConflictChoice::ApplyLocalOrderAtCurrentVersion => {
            let show = require_connected_show(store.conn(), show_id)?;
            let updated = store.conn().execute(
                "UPDATE sync_outbox SET conflict_json = NULL, expected_queue_version = ?1
                 WHERE seq = ?2 AND show_id = ?3",
                params![show.queue_version, seq, show_id],
            )?;
            if updated == 0 {
                return Err(SyncError::OutboxNotFound(seq));
            }
            drain_outbox_once(store, client, show_id)
        }
    }
}

/// External `video_url` handoff helper (US09): validates `http://`/`https://` URL,
/// ducks Vibe Bus (`ExternalStageActive`), and restores Vibe Bus on completion.
pub fn start_external_video_handoff(
    handles: &mut MixerHandles,
    video_url: &str,
) -> Result<(), QueueError> {
    if validate_http_url(video_url).is_err() {
        return Err(QueueError::InvalidState(
            "external video_url must be a valid http:// or https:// URL",
        ));
    }
    handles
        .cmd_tx
        .push(MixerCommand::StartExternalStage)
        .map_err(|_| QueueError::InvalidState("audio mixer command queue is full"))?;
    Ok(())
}

pub fn finish_external_video_handoff(handles: &mut MixerHandles) -> Result<BusState, QueueError> {
    handles
        .cmd_tx
        .push(MixerCommand::FinishExternalStage)
        .map_err(|_| QueueError::InvalidState("audio mixer command queue is full"))?;
    Ok(handles.clock.state())
}

fn is_terminal_client_error(entry: &OutboxEntry, err: &ClientError) -> bool {
    if entry.op_kind == "create_walkup"
        && matches!(
            err,
            ClientError::Http { status: 404, .. } | ClientError::Decode(_)
        )
    {
        return false;
    }
    match err {
        ClientError::Http { status, .. } => {
            (400..500).contains(status) && *status != 408 && *status != 429
        }
        ClientError::IdempotencyKeyConflict | ClientError::Decode(_) => true,
        _ => false,
    }
}

/// Removes a permanently rejected (4xx) outbox entry so it cannot head-of-line block
/// subsequent valid mutations for the rest of the show.
fn quarantine_outbox_entry(
    store: &mut Store,
    show_id: i64,
    seq: i64,
    reason: &str,
) -> Result<DrainOutcome, SyncError> {
    retire_outbox_entry(store, show_id, seq, true)?;
    Ok(DrainOutcome::Quarantined {
        seq,
        reason: reason.to_string(),
    })
}

fn retire_outbox_entry(
    store: &mut Store,
    show_id: i64,
    seq: i64,
    discard: bool,
) -> Result<(), SyncError> {
    let tx = store
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (operation, target) = tx.query_row(
        "DELETE FROM sync_outbox WHERE seq = ?1 AND show_id = ?2 RETURNING op_kind, target_cloud_id",
        params![seq, show_id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
    ).optional()?.ok_or(SyncError::OutboxNotFound(seq))?;
    if discard
        && operation == "create_walkup"
        && let Some(target) = target
    {
        tx.execute(
            "DELETE FROM sync_outbox WHERE show_id = ?1 AND target_cloud_id = ?2",
            params![show_id, target],
        )?;
        tx.execute(
            "UPDATE queue_items SET cloud_request_id = NULL WHERE show_id = ?1 AND cloud_request_id = ?2",
            params![show_id, target],
        )?;
        tx.execute(
            "UPDATE sync_outbox SET payload_json = json_set(payload_json, '$.order',
                 json((SELECT json_group_array(value ORDER BY key) FROM json_each(payload_json, '$.order') WHERE value != ?2)))
             WHERE op_kind = 'reorder' AND show_id = ?1 AND seq > ?3",
            params![show_id, target, seq],
        )?;
    }
    tx.execute(
        "UPDATE shows SET queue_snapshot_version = NULL WHERE id = ?1",
        params![show_id],
    )?;
    tx.commit()?;
    Ok(())
}

fn bump_outbox_attempts(store: &Store, seq: i64) -> Result<i64, SyncError> {
    store.conn().execute(
        "UPDATE sync_outbox SET attempts = attempts + 1 WHERE seq = ?1",
        params![seq],
    )?;
    let attempts: i64 = store.conn().query_row(
        "SELECT attempts FROM sync_outbox WHERE seq = ?1",
        params![seq],
        |row| row.get(0),
    )?;
    Ok(attempts)
}

/// Returns `(show_id, is_ended)` for the earliest pending outbox entry belonging to a connected show,
/// ensuring ended connected shows still drain trailing mutations such as `show_status: ended`.
#[must_use]
pub fn find_connected_show_with_pending_outbox(store: &Store) -> Option<(i64, bool)> {
    store
        .conn()
        .query_row(
            "SELECT s.id, s.status = 'ended'
             FROM sync_outbox o
             JOIN shows s ON s.id = o.show_id
             WHERE s.mode = 'connected' AND o.conflict_json IS NULL
             ORDER BY (s.status = 'ended') ASC, o.seq ASC
             LIMIT 1",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)? != 0)),
        )
        .optional()
        .ok()
        .flatten()
}
