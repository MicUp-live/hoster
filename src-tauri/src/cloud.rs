use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use hoster_core::client::{
    CatalogImportManifest, CatalogImportTrack, ClientError, CloudEvent, CloudSongbook,
    CreateEventPayload, DEFAULT_API_BASE_URL, ImportJobStatus, MicupClient, compute_backoff_ms,
};
use hoster_core::queue::connected_ops::{
    connected_call_up_next, connected_complete_item, connected_triage_request,
};
use hoster_core::queue::outbox::{
    ConflictChoice, DrainOutcome, drain_outbox_once, list_outbox, resolve_outbox_conflict,
};
use hoster_core::queue::sync::{
    PollSyncOutcome, SyncError, attach_connected_show, poll_and_merge_cloud_queue,
};
use hoster_core::queue::types::{QueueItem, ShowMode, ShowRecord};
use hoster_core::queue::{call_to_stage, complete_item, get_queue_item, get_show, recover_session};
use hoster_core::stage::StageScene;
use hoster_core::store::Store;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

use crate::commands::{build_and_emit_projection, require_booth, resolve_played_disc_brand};
use crate::{ShellState, keyring};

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
    let Ok(mut stmt) = store.conn().prepare(
        "SELECT id, show_id, cloud_request_id, singer_name, track_id, song_id,
                song_title, song_artist, is_write_in, video_url, key_change,
                notes, decline_reason, played_disc, played_brand, status,
                local_rank, round, singer_turn, created_at, updated_at, performed_at
         FROM queue_items WHERE show_id = ?1 AND status = 'pending'
         ORDER BY id ASC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([show_id], |row| {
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
            key_change: row.get::<_, i64>(10)? as i8,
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
    }) else {
        return Vec::new();
    };
    rows.flatten().collect()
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
pub fn spawn_sync_loop(app: AppHandle, db_path: Option<PathBuf>, auth_reset: Arc<AtomicBool>) {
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
                std::thread::sleep(Duration::from_millis(next_sleep_ms));
                next_sleep_ms = 2_500;

                if auth_reset.swap(false, Ordering::AcqRel) {
                    auth_halted = false;
                    fail_streak = 0;
                }

                let active_connected_id = recover_session(&bg_store)
                    .ok()
                    .and_then(|r| r.active_show)
                    .filter(|s| s.mode == ShowMode::Connected && s.status != "ended")
                    .map(|s| s.id);
                let Some(show_id) = active_connected_id else {
                    fail_streak = 0;
                    auth_halted = false;
                    continue;
                };
                let Ok(client) = build_client() else {
                    continue;
                };
                if auth_halted {
                    continue;
                }

                let mut changed = false;
                let mut sync_err: Option<ClientError> = None;
                for _ in 0..8 {
                    match drain_outbox_once(&mut bg_store, &client, show_id) {
                        Ok(
                            DrainOutcome::Applied { .. } | DrainOutcome::RetiredIdempotent { .. },
                        ) => {
                            changed = true;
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
                        Ok(_) => break,
                        Err(SyncError::Client(ce)) => {
                            sync_err = Some(ce);
                            break;
                        }
                        Err(_) => break,
                    }
                }

                if sync_err.is_none() {
                    match poll_and_merge_cloud_queue(&mut bg_store, &client, show_id, false) {
                        Ok(PollSyncOutcome::Merged { .. }) => changed = true,
                        Ok(PollSyncOutcome::Unchanged { .. }) => {}
                        Err(SyncError::Client(ce)) => sync_err = Some(ce),
                        Err(_) => {}
                    }
                }

                match sync_err {
                    None => {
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
                    Some(ClientError::Unauthorized) => {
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
                    Some(ClientError::InsufficientScope {
                        required_scope,
                        detail,
                    }) => {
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
                    Some(ClientError::Retryable {
                        retry_after_secs, ..
                    }) => {
                        fail_streak = fail_streak.saturating_add(1);
                        next_sleep_ms = compute_backoff_ms(
                            fail_streak,
                            retry_after_secs,
                            u64::from(fail_streak) * 137,
                        );
                        let _ = app.emit_to(
                            "booth",
                            "booth:sync-health",
                            SyncHealthNotice {
                                status: "offline".to_string(),
                                message: "Offline — Queuing Sync (server busy, backing off)".to_string(),
                            },
                        );
                    }
                    Some(_) => {
                        fail_streak = fail_streak.saturating_add(1);
                        next_sleep_ms =
                            compute_backoff_ms(fail_streak, None, u64::from(fail_streak) * 137);
                        let _ = app.emit_to(
                            "booth",
                            "booth:sync-health",
                            SyncHealthNotice {
                                status: "offline".to_string(),
                                message: "Offline — Queuing Sync".to_string(),
                            },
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
        attach_connected_show(&store, &event).map_err(|e| e.to_string())?
    };
    if let Some(db_path) = state.db_path.clone() {
        let show_id = show.id;
        let _ = tauri::async_runtime::spawn_blocking(move || {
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
        attach_connected_show(&store, &created).map_err(|e| e.to_string())?
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(show)
}

#[tauri::command]
pub async fn cloud_triage_request_cmd(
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
    if let Some(db_path) = state.db_path.clone() {
        let _ = tauri::async_runtime::spawn_blocking(move || {
            if let (Ok(mut bg_store), Ok(client)) = (Store::open(&db_path), build_client()) {
                let _ = drain_outbox_once(&mut bg_store, &client, show_id);
            }
        })
        .await;
    }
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

#[tauri::command]
pub async fn list_cloud_songbooks_cmd(window: WebviewWindow) -> Result<Vec<CloudSongbook>, String> {
    require_booth(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let client = build_client()?;
        client
            .list_songbooks()
            .map(|r| r.songbooks)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn sync_songbook_upload_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    songbook_id: String,
    prune_missing: bool,
) -> Result<ImportJobStatus, String> {
    require_booth(&window)?;
    let tracks = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        store.list_tracks().map_err(|e| e.to_string())?
    };
    tauri::async_runtime::spawn_blocking(move || {
        let client = build_client()?;
        let songs: Vec<CatalogImportTrack> = tracks
            .into_iter()
            .filter(|t| t.is_available)
            .map(|t| CatalogImportTrack {
                artist: t.artist,
                title: t.title,
                genre: t.genre,
                disc: t.disc,
                source: t.brand,
                location: t.file_path,
            })
            .collect();
        let manifest = CatalogImportManifest {
            prune_missing,
            songs,
        };
        client
            .sync_songbook_catalog(&songbook_id, &manifest, 30, Duration::from_secs(2))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn validate_external_video_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(
                    c,
                    '&' | '|' | ';' | '^' | '%' | '$' | '<' | '>' | '"' | '\''
                )
        })
    {
        return Err("external video URL contains forbidden characters".to_string());
    }
    if !trimmed.starts_with("https://") && !trimmed.starts_with("http://") {
        return Err("external video URL must start with http:// or https://".to_string());
    }
    let after_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or("");
    let host = after_scheme.split('/').next().unwrap_or("");
    if host.is_empty() || host.starts_with('.') {
        return Err("external video URL missing valid host".to_string());
    }
    Ok(trimmed.to_string())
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

    #[cfg(target_os = "linux")]
    let spawn_res = Command::new("xdg-open").arg(&safe_url).spawn();
    #[cfg(target_os = "macos")]
    let spawn_res = Command::new("open").arg(&safe_url).spawn();
    #[cfg(target_os = "windows")]
    let spawn_res = Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", &safe_url])
        .spawn();

    spawn_res.map_err(|e| format!("failed to launch external browser: {e}"))?;

    if let (Some(sid), Some(iid)) = (show_id, item_id) {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let show = get_show(&store, sid).map_err(|e| e.to_string())?;
        if show.mode == ShowMode::Connected {
            connected_call_up_next(&mut store, sid, iid).map_err(|e| e.to_string())?;
        } else {
            call_to_stage(&mut store, sid, iid).map_err(|e| e.to_string())?;
        }
    }

    state.playback.start_external_stage();
    {
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        tr.scene = StageScene::Performance;
        tr.vibe_playing = false;
    }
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
    if let (Some(sid), Some(iid)) = (show_id, item_id) {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let show = get_show(&store, sid).map_err(|e| e.to_string())?;
        let existing = get_queue_item(&store, iid).map_err(|e| e.to_string())?;
        let (disc, brand) = resolve_played_disc_brand(&store, &existing, "", "");
        if show.mode == ShowMode::Connected {
            connected_complete_item(&mut store, sid, iid, &disc, &brand)
                .map_err(|e| e.to_string())?;
        } else {
            complete_item(&store, sid, iid, &disc, &brand).map_err(|e| e.to_string())?;
        }
    }
    state.playback.finish_external_stage();
    {
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        tr.scene = StageScene::Idle;
        tr.is_playing = false;
        tr.vibe_playing = true;
    }
    let _ = build_and_emit_projection(&app, &state);
    Ok(())
}
