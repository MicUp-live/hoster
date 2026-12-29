use std::path::Path;
use std::time::Duration;

use hoster_core::client::{
    CatalogImportManifest, CatalogImportTrack, ClientError, CloudShowPolicies, CloudSongbook,
    ImportJobStatus, remap_location_prefix,
};
use hoster_core::library::identity::canonical_key;
use hoster_core::library::scanner::classify_media_format;
use hoster_core::store::{NewTrack, Store};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

use crate::ShellState;
use crate::cloud::build_client;
use crate::commands::{build_and_emit_projection, require_booth};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkedSongbook {
    pub songbook_id: String,
    pub songbook_name: String,
    pub last_synced_at: Option<String>,
    pub last_synced_count: usize,
    #[serde(default)]
    pub remote_prefix: String,
    #[serde(default)]
    pub local_prefix: String,
}

pub fn load_linked_songbook(store: &Store) -> Option<LinkedSongbook> {
    store
        .get_setting("linked_songbook")
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
}

pub fn save_linked_songbook(store: &Store, link: &LinkedSongbook) {
    if let Ok(json) = serde_json::to_string(link) {
        let _ = store.set_setting("linked_songbook", &json);
    }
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
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    songbook_id: String,
    songbook_name: Option<String>,
    prune_missing: bool,
) -> Result<ImportJobStatus, String> {
    require_booth(&window)?;
    let tracks = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        store.list_tracks().map_err(|e| e.to_string())?
    };
    let avail_count = tracks.iter().filter(|t| t.is_available).count();
    let sb_id_clone = songbook_id.clone();
    let job = tauri::async_runtime::spawn_blocking(move || {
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
            .sync_songbook_catalog(&sb_id_clone, &manifest, 30, Duration::from_secs(2))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

    {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let prev = load_linked_songbook(&store);
        let resolved_name = songbook_name
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                prev.as_ref()
                    .filter(|p| p.songbook_id == songbook_id)
                    .map(|p| p.songbook_name.clone())
            })
            .unwrap_or_else(|| songbook_id.clone());
        save_linked_songbook(
            &store,
            &LinkedSongbook {
                songbook_id,
                songbook_name: resolved_name,
                last_synced_at: Some(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs().to_string())
                        .unwrap_or_default(),
                ),
                last_synced_count: avail_count,
                remote_prefix: prev
                    .as_ref()
                    .map(|p| p.remote_prefix.clone())
                    .unwrap_or_default(),
                local_prefix: prev
                    .as_ref()
                    .map(|p| p.local_prefix.clone())
                    .unwrap_or_default(),
            },
        );
    }
    let _ = app.emit_to("booth", "booth:snapshot-updated", ());
    Ok(job)
}

#[tauri::command]
pub fn link_songbook_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    songbook_id: String,
    songbook_name: String,
) -> Result<LinkedSongbook, String> {
    require_booth(&window)?;
    let link = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let prev = load_linked_songbook(&store);
        let next = LinkedSongbook {
            songbook_id: songbook_id.trim().to_string(),
            songbook_name: songbook_name.trim().to_string(),
            last_synced_at: prev
                .as_ref()
                .filter(|p| p.songbook_id == songbook_id.trim())
                .and_then(|p| p.last_synced_at.clone()),
            last_synced_count: prev
                .as_ref()
                .filter(|p| p.songbook_id == songbook_id.trim())
                .map_or(0, |p| p.last_synced_count),
            remote_prefix: prev
                .as_ref()
                .map(|p| p.remote_prefix.clone())
                .unwrap_or_default(),
            local_prefix: prev
                .as_ref()
                .map(|p| p.local_prefix.clone())
                .unwrap_or_default(),
        };
        save_linked_songbook(&store, &next);
        next
    };
    let _ = app.emit_to("booth", "booth:snapshot-updated", ());
    Ok(link)
}

#[tauri::command]
pub fn unlink_songbook_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
) -> Result<(), String> {
    require_booth(&window)?;
    {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        store
            .delete_setting("linked_songbook")
            .map_err(|e| e.to_string())?;
    }
    let _ = app.emit_to("booth", "booth:snapshot-updated", ());
    Ok(())
}

/// Detaches the local booth from an active show without ending it on `micup.live`.
#[tauri::command]
pub fn detach_show_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: i64,
) -> Result<(), String> {
    require_booth(&window)?;
    {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let changed = store
            .conn()
            .execute(
                "UPDATE shows SET status = 'detached' WHERE id = ?1 AND status != 'ended'",
                [show_id],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err("show not found or already ended".to_string());
        }
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        crate::stage_turn::stop(&state, &mut tr, None);
    }
    let _ = build_and_emit_projection(&app, &state);
    let _ = app.emit_to("booth", "booth:snapshot-updated", ());
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct PatValidationResult {
    pub valid: bool,
    pub status: String,
    pub message: String,
    pub required_scope: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PullSongbookReport {
    pub imported: usize,
    pub remapped: usize,
}

#[tauri::command]
pub async fn validate_pat_cmd(window: WebviewWindow) -> Result<PatValidationResult, String> {
    require_booth(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let client = match build_client() {
            Ok(c) => c,
            Err(e) => {
                return PatValidationResult {
                    valid: false,
                    status: "unconfigured".to_string(),
                    message: e,
                    required_scope: None,
                };
            }
        };
        match client.list_events() {
            Ok(res) => PatValidationResult {
                valid: true,
                status: "ok".to_string(),
                message: format!(
                    "PAT verified ({} cloud event(s) accessible).",
                    res.events.len()
                ),
                required_scope: None,
            },
            Err(ClientError::Unauthorized) => PatValidationResult {
                valid: false,
                status: "unauthorized".to_string(),
                message: "PAT rejected (401): token is expired or revoked.".to_string(),
                required_scope: None,
            },
            Err(ClientError::InsufficientScope {
                required_scope,
                detail,
            }) => PatValidationResult {
                valid: false,
                status: "insufficient_scope".to_string(),
                message: format!("PAT missing required scope `{required_scope}`: {detail}"),
                required_scope: Some(required_scope),
            },
            Err(e) => PatValidationResult {
                valid: false,
                status: "error".to_string(),
                message: e.to_string(),
                required_scope: None,
            },
        }
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn restart_cloud_event_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: i64,
    clear_session: bool,
) -> Result<(), String> {
    require_booth(&window)?;
    let (event_id, status_at_start) = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let show = hoster_core::queue::get_show(&store, show_id).map_err(|e| e.to_string())?;
        (
            show.cloud_event_id
                .ok_or_else(|| "show is not linked to a cloud event".to_string())?,
            show.status,
        )
    };
    let handle = app.clone();
    let applied = tauri::async_runtime::spawn_blocking(move || {
        let _sync = crate::cloud::QUEUE_SYNC
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let event = build_client()?
            .restart_event(&event_id, clear_session)
            .map_err(|e| e.to_string())?;
        Ok::<_, String>((|| {
            let event = serde_json::from_value(event).map_err(|e| e.to_string())?;
            let state = handle.state::<ShellState>();
            let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
            let was_current = hoster_core::queue::recover_session(&store)
                .map_err(|e| e.to_string())?
                .active_show
                .is_some_and(|show| show.id == show_id);
            hoster_core::queue::sync::apply_connected_restart(
                &mut store,
                show_id,
                &event,
                &status_at_start,
                clear_session,
            )
            .map_err(|e| e.to_string())?;
            if clear_session && was_current {
                let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
                crate::stage_turn::stop(&state, &mut tr, None);
            }
            Ok::<(), String>(())
        })())
    })
    .await
    .map_err(|e| e.to_string())??;
    if let Err(err) = applied {
        let _ = app.emit_to(
            "booth",
            "booth:sync-health",
            crate::cloud::SyncHealthNotice {
                status: "warning".into(),
                message: format!("Show restarted. Updating the booth session failed: {err}"),
            },
        );
    }
    let _ = build_and_emit_projection(&app, &state);
    Ok(())
}

/// Pulls a cloud songbook's songs onto this booth laptop, applying optional path-prefix
/// remapping without mutating canonical `song_id` hashes (US06, HC08).
#[tauri::command]
pub async fn pull_songbook_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    songbook_id: String,
    remote_prefix: String,
    local_prefix: String,
) -> Result<PullSongbookReport, String> {
    require_booth(&window)?;
    let path = state
        .db_path
        .clone()
        .ok_or("persistent SQLite store unavailable")?;
    let handle = app.clone();
    let report = tauri::async_runtime::spawn_blocking(move || {
        let mut store = Store::open(path).map_err(|e| e.to_string())?;
        let songs = build_client()?
            .list_songbook_songs(&songbook_id)
            .map_err(|e| e.to_string())?;
        let mut remapped = 0;
        let mut batch = Vec::with_capacity(songs.len());
        for song in songs {
            let raw_loc = song.location.trim();
            if raw_loc.is_empty() {
                continue;
            }
            let resolved_loc =
                remap_location_prefix(raw_loc, remote_prefix.trim(), local_prefix.trim());
            remapped += usize::from(resolved_loc != raw_loc);
            let path = Path::new(&resolved_loc);
            let fmt = classify_media_format(path).unwrap_or("audio");
            let available = hoster_core::media::media_path_available(path, fmt);
            batch.push((
                NewTrack {
                    root_id: None,
                    song_id: song.id,
                    canonical_key: canonical_key(&song.artist, &song.title),
                    file_path: resolved_loc,
                    format: fmt.to_string(),
                    artist: song.artist,
                    title: song.title,
                    genre: song.genre,
                    disc: song.disc,
                    brand: song.source,
                    mtime_ns: 0,
                    file_size: 0,
                },
                available,
            ));
        }
        let existing_name = store
            .get_setting("linked_songbook")
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<LinkedSongbook>(&raw).ok())
            .filter(|prev| prev.songbook_id == songbook_id && !prev.songbook_name.is_empty())
            .map(|prev| prev.songbook_name)
            .unwrap_or_else(|| songbook_id.clone());
        let link = LinkedSongbook {
            songbook_name: existing_name,
            songbook_id,
            last_synced_at: Some(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|e| e.to_string())?
                    .as_secs()
                    .to_string(),
            ),
            last_synced_count: batch.len(),
            remote_prefix: remote_prefix.trim().to_string(),
            local_prefix: local_prefix.trim().to_string(),
        };
        let json = serde_json::to_string(&link).map_err(|err| err.to_string())?;
        let imported = store
            .upsert_tracks_batch(&batch, &json)
            .map_err(|e| e.to_string())?;
        crate::library_runtime::rebuild_search_index(&handle, &store)?;
        Ok::<_, String>(PullSongbookReport { imported, remapped })
    })
    .await
    .map_err(|e| e.to_string())??;

    let _ = app.emit_to("booth", "booth:snapshot-updated", ());
    Ok(report)
}

#[derive(Debug, Deserialize)]
pub struct CloudShowSettingsPatch {
    pub show_id: i64,
    pub rotation_mode: Option<String>,
    pub auto_accept: Option<bool>,
    pub allow_write_ins: Option<bool>,
    pub allow_key_change: Option<bool>,
    pub max_active_per_singer: Option<i64>,
}

fn linked_event_id(state: &ShellState, show_id: i64) -> Result<String, String> {
    let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
    hoster_core::queue::get_show(&store, show_id)
        .map_err(|e| e.to_string())?
        .cloud_event_id
        .ok_or_else(|| "show is not linked to a micup.live cloud event".to_string())
}

#[tauri::command]
pub async fn get_cloud_show_settings_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: i64,
) -> Result<CloudShowPolicies, String> {
    require_booth(&window)?;
    let event_id = linked_event_id(&state, show_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        build_client()?
            .get_event_policies(&event_id)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn update_cloud_show_settings_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    patch: CloudShowSettingsPatch,
) -> Result<(), String> {
    require_booth(&window)?;
    let path = state
        .db_path
        .clone()
        .ok_or("persistent SQLite store unavailable")?;
    let show_id = patch.show_id;

    let mut body = serde_json::Map::new();
    if let Some(rot) = patch.rotation_mode {
        if !matches!(
            rot.as_str(),
            "round_robin" | "fair_priority" | "fcfs" | "manual"
        ) {
            return Err(format!("invalid rotation_mode: {rot}"));
        }
        body.insert("rotation_mode".to_string(), serde_json::json!(rot));
    }
    if let Some(v) = patch.auto_accept {
        body.insert("auto_accept".to_string(), serde_json::json!(v));
    }
    if let Some(v) = patch.allow_write_ins {
        body.insert("allow_write_ins".to_string(), serde_json::json!(v));
    }
    if let Some(v) = patch.allow_key_change {
        body.insert("allow_key_change".to_string(), serde_json::json!(v));
    }
    if let Some(v) = patch.max_active_per_singer {
        if v < 0 {
            return Err("max_active_per_singer must be >= 0 (0 = unlimited)".to_string());
        }
        body.insert("max_active_per_singer".to_string(), serde_json::json!(v));
    }
    if body.is_empty() {
        return Ok(());
    }
    let payload = serde_json::Value::Object(body);

    let refresh_error = tauri::async_runtime::spawn_blocking(move || {
        let _sync = crate::cloud::QUEUE_SYNC
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut store = Store::open(path).map_err(|e| e.to_string())?;
        let client = build_client()?;
        hoster_core::queue::sync::update_connected_show_policies(
            &mut store, &client, show_id, &payload,
        )
        .map_err(|err| err.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

    if let Some(error) = refresh_error {
        let _ = app.emit_to(
            "booth",
            "playback:error",
            format!("Show policies saved. Local refresh failed. {error}"),
        );
    }

    let _ = build_and_emit_projection(&app, &state);
    let _ = app.emit_to("booth", "booth:snapshot-updated", ());
    Ok(())
}

#[tauri::command]
pub fn decline_queue_item_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: i64,
    item_id: i64,
    decline_reason: Option<String>,
) -> Result<(), String> {
    require_booth(&window)?;
    {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        let item =
            hoster_core::queue::get_queue_item(&store, item_id).map_err(|e| e.to_string())?;
        let was_on_stage = crate::stage_turn::is_on_stage(&state, &tr, &item);
        let show = hoster_core::queue::get_show(&store, show_id).map_err(|e| e.to_string())?;
        if show.mode == hoster_core::queue::ShowMode::Connected {
            hoster_core::queue::connected_ops::connected_triage_request(
                &mut store,
                show_id,
                item_id,
                false,
                decline_reason.as_deref(),
            )
            .map_err(|e| e.to_string())?;
        } else {
            hoster_core::queue::decline_queue_item(
                &store,
                item_id,
                decline_reason.as_deref().unwrap_or(""),
            )
            .map_err(|e| e.to_string())?;
        }
        if was_on_stage {
            let queue = hoster_core::queue::list_active_queue(&store, show.id)
                .map_err(|e| e.to_string())?;
            crate::stage_turn::stop(&state, &mut tr, queue.first());
        }
    }
    let _ = build_and_emit_projection(&app, &state);
    Ok(())
}
