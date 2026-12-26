use std::path::Path;

use hoster_core::client::SecretToken;
use hoster_core::library::scanner::scan_root;
use hoster_core::library::search::{SearchIndex, SongGroup};
use hoster_core::profile::{BoothAction, CustomizationProfile};
use hoster_core::queue::types::{QueueItem, QueueItemPatch, ShowRecord, WalkupInput};
use hoster_core::queue::{
    add_walkup, call_to_stage, complete_item, create_offline_show, defer_three, edit_queue_item,
    get_queue_item, list_active_queue, recover_session, remove_queue_item, reorder_active_queue,
    requeue_from_history, set_show_status, update_show_announcement,
};
use hoster_core::stage::{
    DisplayStatus, MonitorDescriptor, StageProjection, StageScene, StageVisualMode,
};
use hoster_core::store::{LibraryRoot, Store};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State, WebviewWindow};

use crate::{ShellState, keyring, monitors};

pub fn require_booth(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == "booth" {
        Ok(())
    } else {
        Err("command restricted to booth window".to_string())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BoothSnapshot {
    pub active_show: Option<ShowRecord>,
    pub active_queue: Vec<QueueItem>,
    pub history: Vec<QueueItem>,
    pub display_status: DisplayStatus,
    pub stage_projection: StageProjection,
    pub pat_configured: bool,
    pub library_roots: Vec<LibraryRoot>,
    pub brand_preferences: Vec<String>,
    pub transport: TransportState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransportState {
    pub scene: StageScene,
    pub is_playing: bool,
    pub tempo_ratio: f32,
    pub multiplex_mode: String,
    pub vibe_playing: bool,
    pub audio_pts_ms: u64,
}

impl Default for TransportState {
    fn default() -> Self {
        Self {
            scene: StageScene::Idle,
            is_playing: false,
            tempo_ratio: 1.0,
            multiplex_mode: "stereo".to_string(),
            vibe_playing: true,
            audio_pts_ms: 0,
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
    pub notes: Option<String>,
}

fn build_projection(state: &ShellState) -> Result<StageProjection, String> {
    let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
    let recovered = recover_session(&store).map_err(|e| e.to_string())?;
    let transport = state.transport.lock().unwrap_or_else(|e| e.into_inner());
    let visual_mode = match transport.scene {
        StageScene::Performance => StageVisualMode::Visualizer,
        _ => StageVisualMode::IdleBackdrop,
    };
    Ok(StageProjection::build(
        recovered.active_show.as_ref(),
        &recovered.active_queue,
        transport.scene,
        visual_mode,
        transport.audio_pts_ms,
        transport.tempo_ratio,
        transport.is_playing,
    ))
}

fn build_and_emit_projection(
    app: &AppHandle,
    state: &ShellState,
) -> Result<StageProjection, String> {
    let proj = build_projection(state)?;
    let _ = app.emit_to("stage", "stage:projection", &proj);
    let _ = app.emit_to("booth", "stage:projection", &proj);
    Ok(proj)
}

fn resolve_played_disc_brand(
    store: &Store,
    item: &QueueItem,
    explicit_disc: &str,
    explicit_brand: &str,
) -> (String, String) {
    let mut disc = explicit_disc.trim().to_string();
    let mut brand = explicit_brand.trim().to_string();
    if (!disc.is_empty() && !brand.is_empty()) || item.track_id.is_none() {
        return (disc, brand);
    }
    if let Some(track_id) = item.track_id
        && let Ok(tracks) = store.list_tracks()
        && let Some(track) = tracks.into_iter().find(|t| t.id == track_id)
    {
        if disc.is_empty() {
            disc = track.disc;
        }
        if brand.is_empty() {
            brand = track.brand;
        }
    }
    (disc, brand)
}

#[tauri::command]
pub fn get_customization_profile() -> CustomizationProfile {
    CustomizationProfile::default_dark_sticker()
}

#[tauri::command]
pub fn has_pat_configured(window: WebviewWindow) -> Result<bool, String> {
    require_booth(&window)?;
    Ok(matches!(keyring::load_pat(), Ok(Some(_))))
}

#[tauri::command]
pub fn save_pat(window: WebviewWindow, pat: String) -> Result<(), String> {
    require_booth(&window)?;
    keyring::save_pat(&SecretToken::new(pat)).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn clear_pat(window: WebviewWindow) -> Result<(), String> {
    require_booth(&window)?;
    keyring::delete_pat().map_err(|e| e.to_string())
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
pub fn get_booth_snapshot(
    window: WebviewWindow,
    state: State<'_, ShellState>,
) -> Result<BoothSnapshot, String> {
    require_booth(&window)?;
    let stage_projection = build_projection(&state)?;
    let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
    let recovered = recover_session(&store).map_err(|e| e.to_string())?;
    let library_roots = store.list_library_roots().map_err(|e| e.to_string())?;
    let brand_preferences = store.list_brand_preferences().map_err(|e| e.to_string())?;
    let display_status = state
        .display_manager
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .status()
        .clone();
    let transport = state
        .transport
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    Ok(BoothSnapshot {
        active_show: recovered.active_show,
        active_queue: recovered.active_queue,
        history: recovered.history,
        display_status,
        stage_projection,
        pat_configured: matches!(keyring::load_pat(), Ok(Some(_))),
        library_roots,
        brand_preferences,
        transport,
    })
}

#[tauri::command]
pub fn create_offline_show_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    name: String,
    venue_name: String,
) -> Result<ShowRecord, String> {
    require_booth(&window)?;
    let show = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        create_offline_show(&store, &name, &venue_name).map_err(|e| e.to_string())?
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(show)
}

#[tauri::command]
pub fn set_show_status_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: i64,
    status: String,
) -> Result<ShowRecord, String> {
    require_booth(&window)?;
    let show = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        set_show_status(&store, show_id, &status).map_err(|e| e.to_string())?
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(show)
}

#[tauri::command]
pub fn update_announcement_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: i64,
    announcement: String,
) -> Result<ShowRecord, String> {
    require_booth(&window)?;
    let show = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        update_show_announcement(&store, show_id, &announcement).map_err(|e| e.to_string())?
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(show)
}

#[tauri::command]
pub fn add_walkup_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    req: WalkupRequestDto,
) -> Result<QueueItem, String> {
    require_booth(&window)?;
    let item = {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        add_walkup(
            &mut store,
            req.show_id,
            WalkupInput {
                singer_name: req.singer_name,
                track_id: req.track_id,
                song_id: req.song_id.unwrap_or_default(),
                song_title: req.song_title,
                song_artist: req.song_artist,
                key_change: req.key_change.unwrap_or(0),
                notes: req.notes.unwrap_or_default(),
            },
        )
        .map_err(|e| e.to_string())?
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(item)
}

#[tauri::command]
pub fn call_to_stage_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: i64,
    item_id: i64,
) -> Result<QueueItem, String> {
    require_booth(&window)?;
    let item = {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        call_to_stage(&mut store, show_id, item_id).map_err(|e| e.to_string())?
    };
    {
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        tr.scene = StageScene::CallToStage;
        tr.is_playing = false;
    }
    let _ = build_and_emit_projection(&app, &state);
    Ok(item)
}

#[tauri::command]
pub fn complete_item_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: i64,
    item_id: i64,
    played_disc: String,
    played_brand: String,
) -> Result<QueueItem, String> {
    require_booth(&window)?;
    let item = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let existing = get_queue_item(&store, item_id).map_err(|e| e.to_string())?;
        let (disc, brand) =
            resolve_played_disc_brand(&store, &existing, &played_disc, &played_brand);
        complete_item(&store, show_id, item_id, &disc, &brand).map_err(|e| e.to_string())?
    };
    {
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        tr.scene = StageScene::Idle;
        tr.is_playing = false;
        tr.vibe_playing = true;
    }
    let _ = build_and_emit_projection(&app, &state);
    Ok(item)
}

#[tauri::command]
pub fn defer_three_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: i64,
    item_id: i64,
) -> Result<Vec<QueueItem>, String> {
    require_booth(&window)?;
    let queue = {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        defer_three(&mut store, show_id, item_id).map_err(|e| e.to_string())?
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(queue)
}

#[tauri::command]
pub fn reorder_queue_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: i64,
    ordered_ids: Vec<i64>,
) -> Result<Vec<QueueItem>, String> {
    require_booth(&window)?;
    let queue = {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        reorder_active_queue(&mut store, show_id, &ordered_ids).map_err(|e| e.to_string())?
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(queue)
}

#[tauri::command]
pub fn remove_queue_item_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    item_id: i64,
) -> Result<(), String> {
    require_booth(&window)?;
    {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        remove_queue_item(&store, item_id).map_err(|e| e.to_string())?;
    }
    let _ = build_and_emit_projection(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn update_queue_item_key_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    item_id: i64,
    key_change: i8,
) -> Result<QueueItem, String> {
    require_booth(&window)?;
    let item = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        edit_queue_item(
            &store,
            item_id,
            QueueItemPatch {
                key_change: Some(key_change),
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(item)
}

#[tauri::command]
pub fn requeue_from_history_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    show_id: i64,
    history_item_id: i64,
) -> Result<QueueItem, String> {
    require_booth(&window)?;
    let item = {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        requeue_from_history(&mut store, show_id, history_item_id).map_err(|e| e.to_string())?
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(item)
}

#[tauri::command]
pub fn search_library_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<SongGroup>, String> {
    require_booth(&window)?;
    let index = state.search_index.lock().unwrap_or_else(|e| e.into_inner());
    Ok(index.search(&query, limit.unwrap_or(50)))
}

#[tauri::command]
pub fn scan_library_root_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    root_path: String,
) -> Result<usize, String> {
    require_booth(&window)?;
    let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
    let report = scan_root(&mut store, Path::new(&root_path)).map_err(|e| e.to_string())?;
    let tracks = store.list_tracks().map_err(|e| e.to_string())?;
    let brands = store.list_brand_preferences().map_err(|e| e.to_string())?;
    let mut index = state.search_index.lock().unwrap_or_else(|e| e.into_inner());
    *index = SearchIndex::build(tracks, &brands);
    Ok(report.indexed)
}

#[tauri::command]
pub fn set_brand_preferences_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    brands: Vec<String>,
) -> Result<(), String> {
    require_booth(&window)?;
    let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
    store
        .set_brand_preferences(&brands)
        .map_err(|e| e.to_string())?;
    let tracks = store.list_tracks().map_err(|e| e.to_string())?;
    let mut index = state.search_index.lock().unwrap_or_else(|e| e.into_inner());
    *index = SearchIndex::build(tracks, &brands);
    Ok(())
}

#[tauri::command]
pub fn dispatch_booth_action_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    action: BoothAction,
) -> Result<TransportState, String> {
    require_booth(&window)?;
    {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        let recovered = recover_session(&store).map_err(|e| e.to_string())?;
        let active_head = recovered.active_show.as_ref().and_then(|show| {
            list_active_queue(&store, show.id)
                .ok()
                .and_then(|q| q.into_iter().next().map(|item| (show.id, item)))
        });

        match action {
            BoothAction::TogglePlayPause => {
                if active_head.is_some() {
                    tr.is_playing = !tr.is_playing;
                    if tr.is_playing {
                        tr.scene = StageScene::Performance;
                        tr.vibe_playing = false;
                    }
                }
            }
            BoothAction::CallOrStartSinger => {
                if let Some((show_id, first)) = active_head {
                    match tr.scene {
                        StageScene::Idle => {
                            let _ = call_to_stage(&mut store, show_id, first.id);
                            tr.scene = StageScene::CallToStage;
                            tr.is_playing = false;
                        }
                        StageScene::CallToStage => {
                            if first.status != "up_next" {
                                let _ = call_to_stage(&mut store, show_id, first.id);
                            }
                            tr.scene = StageScene::Performance;
                            tr.is_playing = true;
                            tr.vibe_playing = false;
                        }
                        StageScene::Performance => {
                            tr.is_playing = !tr.is_playing;
                        }
                    }
                }
            }
            BoothAction::CompleteAndNext => {
                if let Some((show_id, first)) = active_head {
                    let (disc, brand) = resolve_played_disc_brand(&store, &first, "", "");
                    let _ = complete_item(&store, show_id, first.id, &disc, &brand);
                }
                tr.scene = StageScene::Idle;
                tr.is_playing = false;
                tr.vibe_playing = true;
            }
            BoothAction::DeferSingerThree => {
                if let Some((show_id, first)) = active_head {
                    let _ = defer_three(&mut store, show_id, first.id);
                }
                tr.scene = StageScene::Idle;
                tr.is_playing = false;
                tr.vibe_playing = true;
            }
            BoothAction::CycleMultiplex => {
                tr.multiplex_mode = match tr.multiplex_mode.as_str() {
                    "stereo" => "left_mono".to_string(),
                    "left_mono" => "right_mono".to_string(),
                    _ => "stereo".to_string(),
                };
            }
            BoothAction::VibeTogglePlayPause => {
                tr.vibe_playing = !tr.vibe_playing;
            }
            BoothAction::KeyStepDown | BoothAction::KeyStepUp | BoothAction::KeyReset => {
                if let Some((_, first)) = active_head {
                    let next_key = match action {
                        BoothAction::KeyStepDown => (first.key_change - 1).clamp(-6, 6),
                        BoothAction::KeyStepUp => (first.key_change + 1).clamp(-6, 6),
                        BoothAction::KeyReset => 0,
                        _ => first.key_change,
                    };
                    let _ = edit_queue_item(
                        &store,
                        first.id,
                        QueueItemPatch {
                            key_change: Some(next_key),
                            ..Default::default()
                        },
                    );
                }
            }
            BoothAction::FocusSearch | BoothAction::VibeSkipTrack => {}
        }
    }

    let _ = build_and_emit_projection(&app, &state);
    let tr = state
        .transport
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    Ok(tr)
}
