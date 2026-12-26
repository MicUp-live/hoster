use std::collections::HashMap;
use std::path::PathBuf;

use hoster_core::audio::dsp::MultiplexMode;
use hoster_core::queue::types::{QueueItem, QueueItemPatch, ShowMode};
use hoster_core::queue::{
    edit_queue_item, get_queue_item, list_active_queue, normalize_multiplex_mode, recover_session,
    stop_stage_item,
};
use hoster_core::stage::{DisplayStatus, MonitorDescriptor, StageScene};
use hoster_core::store::TrackRecord;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State, WebviewWindow};

use crate::commands::{build_and_emit_projection, find_track_for_item, require_booth};
use crate::playback::{PreviewStateDto, PreviewTrackLoad, StageCueOverview};
use crate::{ShellState, monitors};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransportState {
    pub scene: StageScene,
    pub is_playing: bool,
    pub tempo_ratio: f32,
    pub multiplex_mode: String,
    pub vibe_playing: bool,
    pub vibe_shuffle: bool,
    pub vibe_intermission_db: f32,
    pub stage_gain_db: f32,
    pub talkover_active: bool,
    pub audio_device: Option<String>,
    pub audio_routing: String,
    pub audio_pts_ms: u64,
    pub duration_ms: u64,
    pub vibe_now_playing: Option<String>,
    pub cue: StageCueOverview,
}

impl Default for TransportState {
    fn default() -> Self {
        Self {
            scene: StageScene::Idle,
            is_playing: false,
            tempo_ratio: 1.0,
            multiplex_mode: "stereo".to_string(),
            vibe_playing: true,
            vibe_shuffle: true,
            vibe_intermission_db: -6.0,
            stage_gain_db: 0.0,
            talkover_active: false,
            audio_device: None,
            audio_routing: "unified_stereo".to_string(),
            audio_pts_ms: 0,
            duration_ms: 0,
            vibe_now_playing: None,
            cue: StageCueOverview::default(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct WalkupRequestDto {
    pub show_id: i64,
    pub singer_name: String,
    pub track_id: Option<i64>,
    pub song_id: Option<String>,
    pub song_title: String,
    pub song_artist: String,
    pub key_change: Option<i8>,
    pub tempo_ratio: Option<f32>,
    pub multiplex_mode: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueueTrackMeta {
    pub duration_ms: Option<u64>,
    pub has_local_file: bool,
    pub is_available: bool,
}

pub fn build_queue_track_meta(
    queue: &[QueueItem],
    tracks: &[TrackRecord],
) -> HashMap<i64, QueueTrackMeta> {
    let mut map = HashMap::with_capacity(queue.len());
    for item in queue {
        let matched = item
            .track_id
            .and_then(|tid| tracks.iter().find(|t| t.id == tid))
            .or_else(|| {
                if item.song_id.is_empty() {
                    None
                } else {
                    tracks
                        .iter()
                        .find(|t| t.song_id == item.song_id && t.is_available)
                }
            });
        let meta = match matched {
            Some(t) => QueueTrackMeta {
                duration_ms: t.duration_ms.filter(|&d| d > 0).map(|d| d as u64),
                has_local_file: true,
                is_available: t.is_available,
            },
            None => QueueTrackMeta {
                duration_ms: None,
                has_local_file: false,
                is_available: false,
            },
        };
        map.insert(item.id, meta);
    }
    map
}

fn parse_multiplex(mode: &str) -> MultiplexMode {
    match mode.trim() {
        "left_mono" => MultiplexMode::LeftMono,
        "right_mono" => MultiplexMode::RightMono,
        _ => MultiplexMode::Stereo,
    }
}

#[tauri::command]
pub fn preview_load_track_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    track_id: i64,
    key_change: Option<i8>,
    tempo_ratio: Option<f32>,
    multiplex_mode: Option<String>,
) -> Result<(), String> {
    require_booth(&window)?;
    let track = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        store
            .list_tracks()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|t| t.id == track_id)
            .ok_or_else(|| format!("track {track_id} not found"))?
    };
    if !track.is_available {
        return Err("track file is currently unavailable".to_string());
    }
    state.playback.load_preview(PreviewTrackLoad {
        track_id: Some(track.id),
        queue_item_id: None,
        title: track.title,
        artist: track.artist,
        path: PathBuf::from(&track.file_path),
        format: track.format,
        semitones: key_change.unwrap_or(0).clamp(-6, 6),
        tempo_ratio: tempo_ratio.unwrap_or(1.0).clamp(0.80, 1.20),
        multiplex: parse_multiplex(multiplex_mode.as_deref().unwrap_or("stereo")),
        cached_lufs: track.integrated_lufs,
    });
    Ok(())
}

#[tauri::command]
pub fn preview_load_queue_item_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    item_id: i64,
) -> Result<(), String> {
    require_booth(&window)?;
    let (item, track) = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let item = get_queue_item(&store, item_id).map_err(|e| e.to_string())?;
        let track = find_track_for_item(&store, &item)
            .ok_or_else(|| "no local track linked to this queue item".to_string())?;
        (item, track)
    };
    if !track.is_available {
        return Err("linked track file is currently unavailable".to_string());
    }
    state.playback.load_preview(PreviewTrackLoad {
        track_id: Some(track.id),
        queue_item_id: Some(item.id),
        title: item.song_title,
        artist: item.song_artist,
        path: PathBuf::from(&track.file_path),
        format: track.format,
        semitones: item.key_change,
        tempo_ratio: item.tempo_ratio,
        multiplex: parse_multiplex(&item.multiplex_mode),
        cached_lufs: track.integrated_lufs,
    });
    Ok(())
}

#[tauri::command]
pub fn preview_set_paused_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    paused: bool,
) -> Result<(), String> {
    require_booth(&window)?;
    state.playback.set_preview_paused(paused);
    Ok(())
}

#[tauri::command]
pub fn preview_set_dsp_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    key_change: Option<i8>,
    tempo_ratio: Option<f32>,
    multiplex_mode: Option<String>,
) -> Result<PreviewStateDto, String> {
    require_booth(&window)?;
    if let Some(st) = key_change {
        state.playback.set_preview_semitones(st);
    }
    if let Some(t) = tempo_ratio {
        state.playback.set_preview_tempo(t);
    }
    if let Some(m) = multiplex_mode {
        state.playback.set_preview_multiplex(parse_multiplex(&m));
    }
    Ok(state.playback.preview_state())
}

#[tauri::command]
pub fn preview_seek_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    target_ms: u64,
) -> Result<(), String> {
    require_booth(&window)?;
    state.playback.seek_preview_ms(target_ms);
    Ok(())
}

#[tauri::command]
pub fn preview_stop_cmd(window: WebviewWindow, state: State<'_, ShellState>) -> Result<(), String> {
    require_booth(&window)?;
    state.playback.stop_preview();
    Ok(())
}

#[tauri::command]
pub fn preview_apply_to_queue_item_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    item_id: i64,
) -> Result<QueueItem, String> {
    require_booth(&window)?;
    let pv = state.playback.preview_state();
    let item = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        edit_queue_item(
            &store,
            item_id,
            QueueItemPatch {
                key_change: Some(pv.key_change),
                tempo_ratio: Some(pv.tempo_ratio),
                multiplex_mode: Some(normalize_multiplex_mode(&pv.multiplex_mode).to_string()),
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?
    };
    if item.status == "up_next" {
        state.playback.set_semitones(item.key_change);
        state.playback.set_tempo(item.tempo_ratio);
        state
            .playback
            .set_multiplex(parse_multiplex(&item.multiplex_mode));
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        tr.tempo_ratio = item.tempo_ratio;
        tr.multiplex_mode = item.multiplex_mode.clone();
    }
    let _ = build_and_emit_projection(&app, &state);
    Ok(item)
}

#[tauri::command]
pub fn set_stage_gain_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    db: f32,
) -> Result<TransportState, String> {
    require_booth(&window)?;
    let clamped = if db.is_finite() {
        db.clamp(-30.0, 6.0)
    } else {
        0.0
    };
    state.playback.set_stage_gain_db(clamped);
    let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
    tr.stage_gain_db = clamped;
    Ok(tr.clone())
}

#[tauri::command]
pub fn set_talkover_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    active: bool,
) -> Result<TransportState, String> {
    require_booth(&window)?;
    state.playback.set_talkover(active);
    let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
    tr.talkover_active = active;
    Ok(tr.clone())
}

#[tauri::command]
pub fn restart_stage_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
) -> Result<(), String> {
    require_booth(&window)?;
    state.playback.seek_stage_ms(0);
    state.playback.set_stage_paused(false);
    {
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        if tr.scene == StageScene::Performance {
            tr.is_playing = true;
        }
    }
    let _ = build_and_emit_projection(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn stop_stage_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
) -> Result<TransportState, String> {
    require_booth(&window)?;
    let next_head = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(recovered) = recover_session(&store)
            && let Some(show) = recovered.active_show
            && let Ok(queue) = list_active_queue(&store, show.id)
        {
            if show.mode == ShowMode::Offline
                && let Some(head) = queue.first()
                && head.status == "up_next"
            {
                let _ = stop_stage_item(&store, show.id, head.id);
            }
            list_active_queue(&store, show.id)
                .ok()
                .and_then(|q| q.into_iter().next())
        } else {
            None
        }
    };
    state.playback.stop_stage();
    let tr = {
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        tr.scene = StageScene::Idle;
        tr.is_playing = false;
        tr.vibe_playing = true;
        sync_transport_to_item(&mut tr, next_head.as_ref());
        tr.clone()
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(tr)
}

#[tauri::command]
pub fn list_stage_monitors(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Vec<MonitorDescriptor>, String> {
    require_booth(&window)?;
    Ok(monitors::enumerate_monitors(&app))
}

#[tauri::command]
pub fn assign_stage_monitor(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    monitor_id: String,
) -> Result<DisplayStatus, String> {
    require_booth(&window)?;
    let available = monitors::enumerate_monitors(&app);
    {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(json) = serde_json::to_string(&monitor_id) {
            let _ = store.set_setting("preferred_stage_monitor", &json);
        }
    }
    let mut mgr = state
        .display_manager
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let status = mgr.assign_monitor(monitor_id, &available).clone();
    monitors::apply_stage_window_binding(&app, &mgr);
    let _ = app.emit_to("booth", "stage:display-status", &status);
    Ok(status)
}

#[tauri::command]
pub fn clear_stage_monitor_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
) -> Result<DisplayStatus, String> {
    require_booth(&window)?;
    let available = monitors::enumerate_monitors(&app);
    {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let _ = store.delete_setting("preferred_stage_monitor");
    }
    let mut mgr = state
        .display_manager
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    mgr.assign_monitor(String::new(), &available);
    monitors::apply_stage_window_binding(&app, &mgr);
    let status = mgr.status().clone();
    let _ = app.emit_to("booth", "stage:display-status", &status);
    Ok(status)
}

#[tauri::command]
pub fn set_preview_audio_output_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    device_name: Option<String>,
) -> Result<PreviewStateDto, String> {
    require_booth(&window)?;
    let cleaned = device_name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    state.playback.set_preview_output_device(cleaned.clone())?;
    {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref dev) = cleaned {
            if let Ok(json) = serde_json::to_string(dev) {
                let _ = store.set_setting("preview_audio_device", &json);
            }
        } else {
            let _ = store.delete_setting("preview_audio_device");
        }
    }
    Ok(state.playback.preview_state())
}

pub fn sync_transport_to_item(tr: &mut TransportState, item: Option<&QueueItem>) {
    if let Some(it) = item {
        tr.tempo_ratio = it.tempo_ratio;
        tr.multiplex_mode = it.multiplex_mode.clone();
    } else {
        tr.tempo_ratio = 1.0;
        tr.multiplex_mode = "stereo".to_string();
    }
}
