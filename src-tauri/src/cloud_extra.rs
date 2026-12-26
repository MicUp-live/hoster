use std::path::Path;
use std::time::Duration;

use hoster_core::client::{
    CatalogImportManifest, CatalogImportTrack, ClientError, CloudSongbook, ImportJobStatus,
    remap_location_prefix,
};
use hoster_core::library::identity::canonical_key;
use hoster_core::library::scanner::classify_media_format;
use hoster_core::library::search::SearchIndex;
use hoster_core::queue::sync::{connected_end_show, connected_pause_show, connected_resume_show};
use hoster_core::store::{NewTrack, Store};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State, WebviewWindow};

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
        store
            .conn()
            .execute(
                "UPDATE shows SET status = 'detached' WHERE id = ?1",
                [show_id],
            )
            .map_err(|e| e.to_string())?;
    }
    state.playback.stop_stage();
    {
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        tr.scene = hoster_core::stage::StageScene::Idle;
        tr.is_playing = false;
        tr.vibe_playing = true;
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
    let event_id = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let show = hoster_core::queue::get_show(&store, show_id).map_err(|e| e.to_string())?;
        show.cloud_event_id
            .ok_or_else(|| "show is not linked to a cloud event".to_string())?
    };
    tauri::async_runtime::spawn_blocking(move || {
        let client = build_client()?;
        client
            .restart_event(&event_id, clear_session)
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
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
    let sb_id = songbook_id.clone();
    let songs = tauri::async_runtime::spawn_blocking(move || {
        let client = build_client()?;
        client
            .list_songbook_songs(&sb_id)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

    let mut imported = 0usize;
    let mut remapped = 0usize;
    {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        if !remote_prefix.trim().is_empty() && !local_prefix.trim().is_empty() {
            let remap_json = serde_json::json!({
                "songbook_id": songbook_id,
                "remote_prefix": remote_prefix.trim(),
                "local_prefix": local_prefix.trim(),
            });
            let _ = store.set_setting("songbook_prefix_remap", &remap_json.to_string());
        }

        for song in songs {
            let raw_loc = song.location.trim();
            if raw_loc.is_empty() {
                continue;
            }
            let resolved_loc =
                remap_location_prefix(raw_loc, remote_prefix.trim(), local_prefix.trim());
            if resolved_loc != raw_loc {
                remapped += 1;
            }
            let fmt = classify_media_format(Path::new(&resolved_loc)).unwrap_or("audio");
            let track = NewTrack {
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
            };
            if store.upsert_track(&track).is_ok() {
                imported += 1;
            }
        }

        let tracks = store.list_tracks().map_err(|e| e.to_string())?;
        let avail_count = tracks.iter().filter(|t| t.is_available).count();
        let prev = load_linked_songbook(&store);
        let name = prev
            .as_ref()
            .filter(|p| p.songbook_id == songbook_id)
            .map(|p| p.songbook_name.clone())
            .unwrap_or_else(|| songbook_id.clone());
        save_linked_songbook(
            &store,
            &LinkedSongbook {
                songbook_id: songbook_id.clone(),
                songbook_name: name,
                last_synced_at: Some(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs().to_string())
                        .unwrap_or_default(),
                ),
                last_synced_count: avail_count,
                remote_prefix: remote_prefix.trim().to_string(),
                local_prefix: local_prefix.trim().to_string(),
            },
        );
        let brands = store.list_brand_preferences().map_err(|e| e.to_string())?;
        let mut index = state.search_index.lock().unwrap_or_else(|e| e.into_inner());
        *index = SearchIndex::build(tracks, &brands);
    }

    let _ = app.emit_to("booth", "booth:snapshot-updated", ());
    Ok(PullSongbookReport { imported, remapped })
}

pub fn sync_connected_status_bg(
    app: AppHandle,
    db_path: Option<std::path::PathBuf>,
    show_id: i64,
    status: String,
) {
    let Some(path) = db_path else {
        return;
    };
    std::thread::spawn(move || {
        let (Ok(store), Ok(client)) = (Store::open(&path), build_client()) else {
            return;
        };
        let res = match status.as_str() {
            "paused" => connected_pause_show(&store, &client, show_id),
            "active" => connected_resume_show(&store, &client, show_id),
            "ended" => connected_end_show(&store, &client, show_id),
            _ => return,
        };
        if let Err(err) = res {
            let _ = app.emit_to(
                "booth",
                "booth:sync-health",
                crate::cloud::SyncHealthNotice {
                    status: "offline".to_string(),
                    message: format!("Cloud show status sync failed: {err}"),
                },
            );
        }
    });
}

pub fn sync_connected_announcement_bg(app: AppHandle, event_id: String, announcement: String) {
    std::thread::spawn(move || {
        if let Ok(client) = build_client()
            && let Err(err) = client.update_event(
                &event_id,
                &serde_json::json!({ "announcement": announcement }),
            )
        {
            let _ = app.emit_to(
                "booth",
                "booth:sync-health",
                crate::cloud::SyncHealthNotice {
                    status: "offline".to_string(),
                    message: format!("Cloud announcement sync failed: {err}"),
                },
            );
        }
    });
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

#[tauri::command]
pub async fn update_cloud_show_settings_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    patch: CloudShowSettingsPatch,
) -> Result<(), String> {
    require_booth(&window)?;
    let event_id = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let show =
            hoster_core::queue::get_show(&store, patch.show_id).map_err(|e| e.to_string())?;
        if let Some(ref rot) = patch.rotation_mode {
            hoster_core::queue::update_show_rotation_mode(&store, show.id, rot)
                .map_err(|e| e.to_string())?;
        }
        show.cloud_event_id
            .ok_or_else(|| "show is not linked to a micup.live cloud event".to_string())?
    };

    let mut body = serde_json::Map::new();
    if let Some(rot) = patch.rotation_mode {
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
        body.insert(
            "max_active_per_singer".to_string(),
            serde_json::json!(v.clamp(1, 20)),
        );
    }
    let payload = serde_json::Value::Object(body);

    tauri::async_runtime::spawn_blocking(move || {
        let client = build_client()?;
        client
            .update_event(&event_id, &payload)
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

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
    let (was_on_stage, next_head) = {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let item =
            hoster_core::queue::get_queue_item(&store, item_id).map_err(|e| e.to_string())?;
        let was_on_stage = item.status == "up_next";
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
        let next_head = hoster_core::queue::list_active_queue(&store, show_id)
            .ok()
            .and_then(|q| q.into_iter().next());
        (was_on_stage, next_head)
    };
    if was_on_stage {
        state.playback.stop_stage();
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        tr.scene = hoster_core::stage::StageScene::Idle;
        tr.is_playing = false;
        tr.vibe_playing = true;
        crate::preview_commands::sync_transport_to_item(&mut tr, next_head.as_ref());
    }
    let _ = build_and_emit_projection(&app, &state);
    Ok(())
}
