use std::collections::BTreeMap;
use std::sync::Mutex;

use hoster_core::client::CloudShowPolicies;
use hoster_core::store::Store;
use serde::Deserialize;
use tauri::{AppHandle, Emitter, State, WebviewWindow};

use crate::ShellState;
use crate::cloud::build_client;
use crate::cloud_extra::LinkedSongbook;
use crate::commands::{build_and_emit_projection, require_booth};

static VISIBILITY_SYNC: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Deserialize)]
pub struct CloudShowSettingsPatch {
    pub show_id: i64,
    pub rotation_mode: Option<String>,
    pub auto_accept: Option<bool>,
    pub allow_write_ins: Option<bool>,
    pub allow_key_change: Option<bool>,
    pub max_active_per_singer: Option<i64>,
    pub submission_delay: Option<i64>,
    pub allow_song_replacement: Option<bool>,
    pub tip_url: Option<String>,
    pub kiosk_pin: Option<String>,
    pub singer_weights: Option<BTreeMap<String, i64>>,
    pub blocked_singer_devices: Option<Vec<String>>,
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
    if let Some(v) = patch.submission_delay {
        if v < 0 {
            return Err("submission_delay must be >= 0".to_string());
        }
        body.insert("submission_delay".to_string(), serde_json::json!(v));
    }
    if let Some(v) = patch.allow_song_replacement {
        body.insert("allow_song_replacement".to_string(), serde_json::json!(v));
    }
    if let Some(v) = patch.tip_url {
        body.insert("tip_url".to_string(), serde_json::json!(v.trim()));
    }
    if let Some(v) = patch.kiosk_pin {
        body.insert("kiosk_pin".to_string(), serde_json::json!(v.trim()));
    }
    if let Some(weights) = patch.singer_weights {
        let clamped: BTreeMap<String, i64> = weights
            .into_iter()
            .filter(|(k, _)| !k.trim().is_empty())
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.clamp(-10, 10)))
            .collect();
        body.insert("singer_weights".to_string(), serde_json::json!(clamped));
    }
    if let Some(blocked) = patch.blocked_singer_devices {
        body.insert(
            "blocked_singer_devices".to_string(),
            serde_json::json!(blocked),
        );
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

/// Toggles individual song visibility locally (`tracks.is_hidden`), rebuilds `SearchIndex`,
/// and when linked to a `micup.live` songbook with a PAT, patches `is_available` on the cloud
/// songbook so singers' phones update immediately.
#[tauri::command]
pub async fn set_track_visibility_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    track_id: i64,
    hidden: bool,
) -> Result<(), String> {
    require_booth(&window)?;
    let (song_id, linked_songbook_id) = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let track = store
            .set_track_hidden(track_id, hidden)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("track {track_id} not found"))?;
        crate::library_runtime::rebuild_search_index(&app, &store)?;
        let linked = store
            .get_setting("linked_songbook")
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<LinkedSongbook>(&raw).ok())
            .map(|l| l.songbook_id);
        (track.song_id, linked)
    };

    let _ = app.emit_to("booth", "booth:snapshot-updated", ());

    if let Some(sb_id) = linked_songbook_id
        && !song_id.is_empty()
    {
        let app_clone = app.clone();
        let db_path = state.db_path.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let _guard = VISIBILITY_SYNC.lock().unwrap_or_else(|e| e.into_inner());
            let latest_hidden = db_path
                .as_ref()
                .and_then(|p| Store::open(p).ok())
                .and_then(|s| s.get_track_by_id(track_id).ok().flatten())
                .map(|t| t.is_hidden)
                .unwrap_or(hidden);
            let Ok(client) = build_client() else {
                return;
            };
            if let Err(err) =
                client.patch_songbook_song_visibility(&sb_id, &song_id, !latest_hidden)
            {
                let _ = app_clone.emit_to(
                    "booth",
                    "playback:error",
                    format!("Local visibility saved; cloud songbook update failed: {err}"),
                );
            }
        });
    }
    Ok(())
}
