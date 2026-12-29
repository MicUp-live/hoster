use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hoster_core::client::{
    ClientError, CloudEvent, CreateEventPayload, DEFAULT_API_BASE_URL, MicupClient,
    compute_backoff_ms, validate_http_url,
};
use hoster_core::queue::connected_ops::connected_triage_request;
use hoster_core::queue::outbox::{
    ConflictChoice, DrainOutcome, drain_outbox_once, find_connected_show_with_pending_outbox,
    list_outbox, resolve_outbox_conflict,
};
use hoster_core::queue::sync::{
    PollSyncOutcome, SyncError, attach_connected_show, poll_and_merge_cloud_queue,
};
use hoster_core::queue::types::{QueueItem, ShowMode, ShowRecord};
use hoster_core::queue::{get_queue_item, get_show, recover_session};
use hoster_core::stage::{StagePerformance, StageScene};
use hoster_core::store::Store;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

use crate::commands::{build_and_emit_projection, require_booth};
use crate::{ShellState, keyring};

pub(crate) static QUEUE_SYNC: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize)]
pub struct SyncHealthNotice {
    pub status: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConflictNotice {
    pub seq: i64,
    pub expected_queue_version: i64,
    pub current_queue_version: i64,
}

pub fn build_client() -> Result<MicupClient, String> {
    let base_url = std::env::var("MICUP_API_BASE_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_API_BASE_URL.to_string());
    let token = keyring::load_pat()
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "No micup.live PAT configured in OS keyring".to_string())?;
    MicupClient::new(base_url, Some(token)).map_err(|e| e.to_string())
}

pub fn list_staging_items(store: &Store, show_id: i64) -> Vec<QueueItem> {
    hoster_core::queue::list_staging_queue(store, show_id).unwrap_or_default()
}

/// Inspects `sync_outbox` for any paused 409 conflict requiring explicit host choice.
pub fn find_active_conflict(store: &Store, show_id: i64) -> Option<ConflictNotice> {
    let entries = list_outbox(store, show_id).ok()?;
    for entry in entries {
        if let Some(ref raw) = entry.conflict_json
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(raw)
        {
            return Some(ConflictNotice {
                seq: entry.seq,
                expected_queue_version: val
                    .get("expected_queue_version")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(entry.expected_queue_version),
                current_queue_version: val
                    .get("current_queue_version")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(entry.expected_queue_version),
            });
        }
    }
    None
}

/// Spawns the 2.5s conditional `?since=v` poll & outbox drainer with `Retry-After`
/// jittered backoff and explicit `Offline` / `401` / `403` health reporting (HC06, HC07, US08).
pub fn spawn_sync_loop(
    app: AppHandle,
    db_path: Option<PathBuf>,
    auth_reset: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
) {
    let Some(path) = db_path else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("micup-cloud-sync".to_string())
        .spawn(move || {
            let Ok(mut bg_store) = Store::open(&path) else {
                return;
            };
            let mut fail_streak: u32 = 0;
            let mut auth_halted = false;
            let mut next_sleep_ms: u64 = 2_500;
            loop {
                let mut slept_ms = 0u64;
                while slept_ms < next_sleep_ms {
                    if shutdown.load(Ordering::Acquire) {
                        return;
                    }
                    let step = (next_sleep_ms - slept_ms).min(250);
                    std::thread::sleep(Duration::from_millis(step));
                    slept_ms += step;
                }
                if shutdown.load(Ordering::Acquire) {
                    return;
                }
                next_sleep_ms = 2_500;

                if auth_reset.swap(false, Ordering::AcqRel) {
                    auth_halted = false;
                    fail_streak = 0;
                }

                let _sync = QUEUE_SYNC.lock().unwrap_or_else(|e| e.into_inner());
                let active_connected = match recover_session(&bg_store) {
                    Ok(session) => match session.active_show {
                        Some(show) if show.mode == ShowMode::Offline => None,
                        Some(show) => Some((show.id, false)),
                        None => find_connected_show_with_pending_outbox(&bg_store),
                    },
                    Err(err) => {
                        let _ = app.emit_to("booth", "booth:sync-health", SyncHealthNotice {
                            status: "warning".to_string(),
                            message: err.to_string(),
                        });
                        continue;
                    }
                };
                let Some((show_id, is_ended)) = active_connected else {
                    fail_streak = 0;
                    if auth_halted {
                        auth_halted = false;
                        let _ = app.emit_to(
                            "booth",
                            "booth:sync-health",
                            SyncHealthNotice {
                                status: "online".to_string(),
                                message: String::new(),
                            },
                        );
                    }
                    continue;
                };
                if is_ended
                    && list_outbox(&bg_store, show_id)
                        .map(|v| v.is_empty())
                        .unwrap_or(true)
                {
                    fail_streak = 0;
                    auth_halted = false;
                    continue;
                }
                if auth_halted {
                    continue;
                }
                let Ok(client) = build_client() else {
                    auth_halted = true;
                    let _ = app.emit_to(
                        "booth",
                        "booth:sync-health",
                        SyncHealthNotice {
                            status: "auth_required".to_string(),
                            message: "micup.live PAT not configured — open Sync to sign in."
                                .to_string(),
                        },
                    );
                    continue;
                };

                let mut changed = false;
                let mut sync_err = None;
                let mut mutation_retry = None;
                for _ in 0..8 {
                    match drain_outbox_once(&mut bg_store, &client, show_id) {
                        Ok(
                            DrainOutcome::Applied { .. } | DrainOutcome::RetiredIdempotent { .. },
                        ) => {
                            changed = true;
                        }
                        Ok(DrainOutcome::Quarantined { seq, reason }) => {
                            changed = true;
                            let _ = app.emit_to(
                                "booth",
                                "booth:sync-health",
                                SyncHealthNotice {
                                    status: "warning".to_string(),
                                    message: format!(
                                        "Skipped rejected sync action #{seq}: {reason}"
                                    ),
                                },
                            );
                        }
                        Ok(DrainOutcome::ConflictRequiresChoice {
                            seq,
                            expected_version,
                            current_version,
                        }) => {
                            changed = true;
                            let _ = app.emit_to(
                                "booth",
                                "booth:conflict",
                                ConflictNotice {
                                    seq,
                                    expected_queue_version: expected_version,
                                    current_queue_version: current_version,
                                },
                            );
                            break;
                        }
                        Ok(DrainOutcome::OfflineRetryable { retry_after_secs, .. }) => {
                            mutation_retry = Some(retry_after_secs);
                            break;
                        }
                        Ok(DrainOutcome::AuthRequired) => {
                            sync_err = Some(SyncError::Client(ClientError::Unauthorized));
                            break;
                        }
                        Ok(DrainOutcome::Empty) => break,
                        Err(err) => {
                            sync_err = Some(err);
                            break;
                        }
                    }
                }

                if sync_err.is_none() && mutation_retry.is_none() && !is_ended {
                    match poll_and_merge_cloud_queue(&mut bg_store, &client, show_id, false) {
                        Ok(PollSyncOutcome::Merged { .. }) => changed = true,
                        Ok(PollSyncOutcome::Unchanged { .. }) => {}
                        Err(err) => sync_err = Some(err)
                    }
                }

                match sync_err {
                    None if mutation_retry.is_none() => {
                        if fail_streak > 0 {
                            fail_streak = 0;
                            let _ = app.emit_to(
                                "booth",
                                "booth:sync-health",
                                SyncHealthNotice {
                                    status: "online".to_string(),
                                    message: String::new(),
                                },
                            );
                        }
                    }
                    Some(SyncError::Client(ClientError::Unauthorized)) => {
                        auth_halted = true;
                        let _ = app.emit_to(
                            "booth",
                            "booth:sync-health",
                            SyncHealthNotice {
                                status: "auth_error".to_string(),
                                message: "micup.live PAT expired or revoked (401) — reconnect in Sync dialog.".to_string(),
                            },
                        );
                    }
                    Some(SyncError::Client(ClientError::InsufficientScope {
                        required_scope,
                        detail,
                    })) => {
                        auth_halted = true;
                        let _ = app.emit_to(
                            "booth",
                            "booth:sync-health",
                            SyncHealthNotice {
                                status: "scope_error".to_string(),
                                message: format!("PAT missing scope `{required_scope}`: {detail}"),
                            },
                        );
                    }
                    failure => {
                        let retry_after = mutation_retry.flatten().or(match &failure {
                            Some(SyncError::Client(ClientError::Retryable { retry_after_secs, .. })) => *retry_after_secs,
                            _ => None,
                        });
                        fail_streak = fail_streak.saturating_add(1);
                        next_sleep_ms =
                            compute_backoff_ms(fail_streak, retry_after, u64::from(fail_streak) * 137);
                        let (status, message) = match failure {
                            Some(error) if !matches!(error, SyncError::Client(_)) =>
                                ("warning", error.to_string()),
                            _ => ("offline", "Offline — Queuing Sync".to_string()),
                        };
                        let _ = app.emit_to(
                            "booth",
                            "booth:sync-health",
                            SyncHealthNotice { status: status.to_string(), message },
                        );
                    }
                }

                if changed {
                    let state = app.state::<ShellState>();
                    let _ = build_and_emit_projection(&app, &state);
                    let _ = app.emit_to("booth", "booth:snapshot-updated", ());
                }
            }
        });
}

#[tauri::command]
pub async fn list_cloud_events_cmd(window: WebviewWindow) -> Result<Vec<CloudEvent>, String> {
    require_booth(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let client = build_client()?;
        client
            .list_events()
            .map(|r| r.events)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn attach_cloud_event_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    event: CloudEvent,
) -> Result<ShowRecord, String> {
    require_booth(&window)?;
    let show = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let show = attach_connected_show(&store, &event).map_err(|e| e.to_string())?;
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        crate::stage_turn::stop(&state, &mut tr, None);
        show
    };
    if let Some(db_path) = state.db_path.clone() {
        let show_id = show.id;
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let _sync = QUEUE_SYNC.lock().unwrap_or_else(|e| e.into_inner());
            if let (Ok(mut bg_store), Ok(client)) = (Store::open(&db_path), build_client()) {
                let _ = poll_and_merge_cloud_queue(&mut bg_store, &client, show_id, true);
            }
        })
        .await;
    }
    let _ = build_and_emit_projection(&app, &state);
    Ok(show)
}

#[tauri::command]
pub async fn create_cloud_event_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    name: String,
    venue_name: String,
    songbook_id: String,
) -> Result<ShowRecord, String> {
    require_booth(&window)?;
    let created = tauri::async_runtime::spawn_blocking(move || {
        let client = build_client()?;
        let trimmed_venue = venue_name.trim().to_string();
        client
            .create_event(&CreateEventPayload {
                songbook_id,
                name,
                venue_name: (!trimmed_venue.is_empty()).then_some(trimmed_venue),
            })
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

    let show = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let show = attach_connected_show(&store, &created).map_err(|e| e.to_string())?;
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        crate::stage_turn::stop(&state, &mut tr, None);
        show
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(show)
}

#[tauri::command]
pub fn cloud_triage_request_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: i64,
    item_id: i64,
    accept: bool,
    decline_reason: Option<String>,
) -> Result<QueueItem, String> {
    require_booth(&window)?;
    let item = {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let (updated, _) = connected_triage_request(
            &mut store,
            show_id,
            item_id,
            accept,
            decline_reason.as_deref(),
        )
        .map_err(|e| e.to_string())?;
        updated
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(item)
}

#[tauri::command]
pub async fn resolve_queue_conflict_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: i64,
    seq: i64,
    choice: String,
) -> Result<(), String> {
    require_booth(&window)?;
    let parsed = match choice.as_str() {
        "adopt_cloud" => ConflictChoice::AdoptCloudOrder,
        "keep_local" => ConflictChoice::ApplyLocalOrderAtCurrentVersion,
        _ => return Err("choice must be 'adopt_cloud' or 'keep_local'".to_string()),
    };
    let db_path = state
        .db_path
        .clone()
        .ok_or_else(|| "persistent SQLite store unavailable for conflict resolution".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let _sync = QUEUE_SYNC.lock().unwrap_or_else(|e| e.into_inner());
        let client = build_client()?;
        let mut bg_store = Store::open(&db_path).map_err(|e| e.to_string())?;
        resolve_outbox_conflict(&mut bg_store, &client, show_id, seq, parsed)
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    let _ = build_and_emit_projection(&app, &state);
    Ok(())
}

fn validate_external_video_url(raw: &str) -> Result<String, String> {
    validate_http_url(raw)
}

#[tauri::command]
pub fn launch_external_video_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: Option<i64>,
    item_id: Option<i64>,
    video_url: String,
) -> Result<(), String> {
    require_booth(&window)?;
    let safe_url = validate_external_video_url(&video_url)?;
    let (show_id, item_id) = show_id
        .zip(item_id)
        .ok_or("Select a queued singer for external playback")?;
    let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
    let show = get_show(&store, show_id).map_err(|e| e.to_string())?;
    let item = get_queue_item(&store, item_id).map_err(|e| e.to_string())?;
    if item.show_id != show_id || !matches!(item.status.as_str(), "accepted" | "up_next") {
        return Err("External playback requires an active item in this show".into());
    }

    #[cfg(target_os = "linux")]
    let spawn_res = Command::new("xdg-open").arg(&safe_url).spawn();
    #[cfg(target_os = "macos")]
    let spawn_res = Command::new("open").arg(&safe_url).spawn();
    #[cfg(target_os = "windows")]
    let spawn_res = Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", &safe_url])
        .spawn();

    spawn_res.map_err(|e| format!("failed to launch external browser: {e}"))?;

    crate::stage_turn::call_singer(&mut store, &show, &item)?;
    {
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        let mut current = state
            .playback
            .stage_performance
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *current = Some(StagePerformance::external(show_id, item_id));
        state.playback.start_external_stage();
        tr.scene = StageScene::Performance;
    }
    drop(store);
    let _ = build_and_emit_projection(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn finish_external_video_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: Option<i64>,
    item_id: Option<i64>,
) -> Result<(), String> {
    require_booth(&window)?;
    let item_id = item_id.ok_or("Select an external performance to finish")?;
    {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(show_id) = show_id
            && get_queue_item(&store, item_id)
                .map_err(|e| e.to_string())?
                .show_id
                != show_id
        {
            return Err("External performance belongs to a different show".into());
        }
        if !crate::stage_turn::finish(&state, &mut store, &mut tr, None, Some(item_id))? {
            return Ok(());
        }
        state.playback.stop_stage();
    }
    let _ = build_and_emit_projection(&app, &state);
    Ok(())
}
