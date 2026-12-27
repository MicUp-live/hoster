use hoster_core::audio::mixer::MixerCommand;
use hoster_core::profile::CustomizationProfile;
use hoster_core::queue::connected_ops::{
    connected_add_walkup_after_stage_lock, connected_call_up_next, connected_cancel_item,
    connected_complete_item, connected_defer_item, connected_enqueue_announcement,
    connected_enqueue_show_status, connected_reorder_active,
};
use hoster_core::queue::outbox::list_outbox;
use hoster_core::queue::types::{QueueItem, QueueItemPatch, ShowMode, ShowRecord, WalkupInput};
use hoster_core::queue::{
    add_walkup, call_to_stage, complete_item, create_offline_show, defer_three, edit_queue_item,
    get_queue_item, get_show, list_active_queue, recover_session, remove_queue_item,
    reorder_active_queue, requeue_from_history, set_show_status, update_show_announcement,
};
use hoster_core::stage::{DisplayStatus, StageProjection, StageScene};
use hoster_core::store::{LibraryRoot, Store, TrackRecord};
use serde::Serialize;
use std::collections::HashMap;
use tauri::{AppHandle, Emitter, State, WebviewWindow};

use crate::cloud::{ConflictNotice, find_active_conflict, list_staging_items};
use crate::playback::PreviewStateDto;
use crate::preview_commands::{QueueTrackMeta, build_queue_track_meta, sync_transport_to_item};
pub use crate::preview_commands::{TransportState, WalkupRequestDto};
use crate::{ShellState, keyring};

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
    pub staging_queue: Vec<QueueItem>,
    pub active_queue: Vec<QueueItem>,
    pub history: Vec<QueueItem>,
    pub display_status: DisplayStatus,
    pub stage_projection: StageProjection,
    pub pat_configured: bool,
    pub library_roots: Vec<LibraryRoot>,
    pub brand_preferences: Vec<String>,
    pub transport: TransportState,
    pub preview: PreviewStateDto,
    pub queue_track_meta: HashMap<i64, QueueTrackMeta>,
    pub outbox_pending: usize,
    pub active_conflict: Option<ConflictNotice>,
    pub linked_songbook: Option<crate::cloud_extra::LinkedSongbook>,
    pub available_track_count: usize,
}

pub fn find_track_for_item(store: &Store, item: &QueueItem) -> Option<TrackRecord> {
    if let Some(tid) = item.track_id
        && let Ok(Some(track)) = store.get_track_by_id(tid)
    {
        return Some(track);
    }
    if !item.song_id.is_empty() {
        return store.get_available_track_by_song_id(&item.song_id).ok()?;
    }
    None
}

pub fn resolve_played_disc_brand(
    store: &Store,
    item: &QueueItem,
    explicit_disc: &str,
    explicit_brand: &str,
) -> (String, String) {
    let mut disc = explicit_disc.trim().to_string();
    let mut brand = explicit_brand.trim().to_string();
    if !disc.is_empty() && !brand.is_empty() {
        return (disc, brand);
    }
    if let Some(track) = find_track_for_item(store, item) {
        if disc.is_empty() {
            disc = track.disc;
        }
        if brand.is_empty() {
            brand = track.brand;
        }
    }
    (disc, brand)
}

pub fn build_projection(state: &ShellState) -> Result<StageProjection, String> {
    let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
    let recovered = recover_session(&store).map_err(|e| e.to_string())?;
    let transport = state.transport.lock().unwrap_or_else(|e| e.into_inner());
    Ok(StageProjection::build(
        recovered.active_show.as_ref(),
        &recovered.active_queue,
        transport.scene,
        state.playback.visual_mode(),
        state.playback.audio_pts_ms(),
        transport.tempo_ratio,
        state.playback.is_playing(),
    ))
}

pub fn build_and_emit_projection(
    app: &AppHandle,
    state: &ShellState,
) -> Result<StageProjection, String> {
    let proj = build_projection(state)?;
    let _ = app.emit_to("stage", "stage:projection", &proj);
    let _ = app.emit_to("booth", "stage:projection", &proj);
    Ok(proj)
}

#[tauri::command]
pub fn get_customization_profile() -> CustomizationProfile {
    CustomizationProfile::default_dark_sticker()
}

#[tauri::command]
pub fn get_booth_snapshot(
    window: WebviewWindow,
    state: State<'_, ShellState>,
) -> Result<BoothSnapshot, String> {
    require_booth(&window)?;
    let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
    let recovered = recover_session(&store).map_err(|e| e.to_string())?;
    let (staging_queue, outbox_pending, active_conflict) = match recovered.active_show.as_ref() {
        Some(show) => (
            list_staging_items(&store, show.id),
            list_outbox(&store, show.id).map(|v| v.len()).unwrap_or(0),
            find_active_conflict(&store, show.id),
        ),
        None => (Vec::new(), 0, None),
    };
    let library_roots = store.list_library_roots().map_err(|e| e.to_string())?;
    let brand_preferences = store.list_brand_preferences().map_err(|e| e.to_string())?;
    let linked_songbook = crate::cloud_extra::load_linked_songbook(&store);
    let available_track_count = store.count_available_tracks().unwrap_or(0);
    let queue_track_meta = build_queue_track_meta(&store, &recovered.active_queue);
    let display_status = state
        .display_manager
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .status()
        .clone();
    let mut transport = state
        .transport
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    transport.audio_pts_ms = state.playback.audio_pts_ms();
    transport.duration_ms = state.playback.duration_ms();
    transport.vibe_now_playing = state.playback.vibe_now_playing();
    transport.cue = state.playback.cue_overview();
    let stage_projection = StageProjection::build(
        recovered.active_show.as_ref(),
        &recovered.active_queue,
        transport.scene,
        state.playback.visual_mode(),
        transport.audio_pts_ms,
        transport.tempo_ratio,
        state.playback.is_playing(),
    );

    Ok(BoothSnapshot {
        active_show: recovered.active_show,
        staging_queue,
        active_queue: recovered.active_queue,
        history: recovered.history,
        display_status,
        stage_projection,
        pat_configured: matches!(keyring::load_pat(), Ok(Some(_))),
        library_roots,
        brand_preferences,
        transport,
        preview: state.playback.preview_state(),
        queue_track_meta,
        outbox_pending,
        active_conflict,
        linked_songbook,
        available_track_count,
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
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let show = set_show_status(&store, show_id, &status).map_err(|e| e.to_string())?;
        if show.mode == ShowMode::Connected {
            connected_enqueue_show_status(&mut store, show_id, &status)
                .map_err(|e| e.to_string())?;
        }
        show
    };
    if status == "ended" {
        state.playback.stop_stage();
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        tr.scene = StageScene::Idle;
        tr.is_playing = false;
    }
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
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let show =
            update_show_announcement(&store, show_id, &announcement).map_err(|e| e.to_string())?;
        if show.mode == ShowMode::Connected {
            connected_enqueue_announcement(&mut store, show_id, &announcement)
                .map_err(|e| e.to_string())?;
        }
        show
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
    let input = WalkupInput {
        singer_name: req.singer_name,
        track_id: req.track_id,
        song_id: req.song_id.unwrap_or_default(),
        song_title: req.song_title,
        song_artist: req.song_artist,
        key_change: req.key_change.unwrap_or(0),
        notes: req.notes.unwrap_or_default(),
    };
    let item = {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let show = get_show(&store, req.show_id).map_err(|e| e.to_string())?;
        let created = if show.mode == ShowMode::Connected {
            connected_add_walkup_after_stage_lock(&mut store, req.show_id, input)
                .map_err(|e| e.to_string())?
        } else {
            add_walkup(&mut store, req.show_id, input).map_err(|e| e.to_string())?
        };
        if req.tempo_ratio.is_some() || req.multiplex_mode.is_some() {
            edit_queue_item(
                &store,
                created.id,
                QueueItemPatch {
                    tempo_ratio: req.tempo_ratio,
                    multiplex_mode: req.multiplex_mode,
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?
        } else {
            created
        }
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
        let show = get_show(&store, show_id).map_err(|e| e.to_string())?;
        if show.mode == ShowMode::Connected {
            connected_call_up_next(&mut store, show_id, item_id)
                .map(|(it, _)| it)
                .map_err(|e| e.to_string())?
        } else {
            call_to_stage(&mut store, show_id, item_id).map_err(|e| e.to_string())?
        }
    };
    {
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        if tr.scene == StageScene::Performance {
            state.playback.stop_stage();
        }
        tr.scene = StageScene::CallToStage;
        tr.is_playing = false;
        sync_transport_to_item(&mut tr, Some(&item));
    }
    state.playback.send_mixer_cmd(MixerCommand::CallToStage);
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
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let existing = get_queue_item(&store, item_id).map_err(|e| e.to_string())?;
        let (disc, brand) =
            resolve_played_disc_brand(&store, &existing, &played_disc, &played_brand);
        let show = get_show(&store, show_id).map_err(|e| e.to_string())?;
        if show.mode == ShowMode::Connected {
            connected_complete_item(&mut store, show_id, item_id, &disc, &brand)
                .map(|(it, _)| it)
                .map_err(|e| e.to_string())?
        } else {
            complete_item(&store, show_id, item_id, &disc, &brand).map_err(|e| e.to_string())?
        }
    };
    state.playback.stop_stage();
    {
        let next_head = {
            let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
            list_active_queue(&store, show_id)
                .ok()
                .and_then(|q| q.into_iter().next())
        };
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        tr.scene = StageScene::Idle;
        tr.is_playing = false;
        tr.vibe_playing = true;
        sync_transport_to_item(&mut tr, next_head.as_ref());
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
    let (was_on_stage, queue) = {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let was_on_stage = get_queue_item(&store, item_id)
            .map(|it| it.status == "up_next")
            .unwrap_or(false);
        let show = get_show(&store, show_id).map_err(|e| e.to_string())?;
        let queue = if show.mode == ShowMode::Connected {
            connected_defer_item(&mut store, show_id, item_id).map_err(|e| e.to_string())?;
            list_active_queue(&store, show_id).map_err(|e| e.to_string())?
        } else {
            defer_three(&mut store, show_id, item_id).map_err(|e| e.to_string())?
        };
        (was_on_stage, queue)
    };
    if was_on_stage {
        state.playback.stop_stage();
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        tr.scene = StageScene::Idle;
        tr.is_playing = false;
        tr.vibe_playing = true;
        sync_transport_to_item(&mut tr, queue.first());
    }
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
        let show = get_show(&store, show_id).map_err(|e| e.to_string())?;
        if show.mode == ShowMode::Connected {
            let active = list_active_queue(&store, show_id).map_err(|e| e.to_string())?;
            let cloud_ids: Vec<String> = ordered_ids
                .iter()
                .filter_map(|id| {
                    active
                        .iter()
                        .find(|a| a.id == *id)
                        .and_then(|a| a.cloud_request_id.clone())
                })
                .collect();
            if !cloud_ids.is_empty() {
                connected_reorder_active(&mut store, show_id, &cloud_ids)
                    .map_err(|e| e.to_string())?;
            }
            reorder_active_queue(&mut store, show_id, &ordered_ids).map_err(|e| e.to_string())?
        } else {
            reorder_active_queue(&mut store, show_id, &ordered_ids).map_err(|e| e.to_string())?
        }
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
    let (was_on_stage, next_head) = {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let item = get_queue_item(&store, item_id).map_err(|e| e.to_string())?;
        let was_on_stage = item.status == "up_next";
        let show = get_show(&store, item.show_id).map_err(|e| e.to_string())?;
        if show.mode == ShowMode::Connected {
            connected_cancel_item(&mut store, show.id, item_id).map_err(|e| e.to_string())?;
        } else {
            remove_queue_item(&store, item_id).map_err(|e| e.to_string())?;
        }
        let next_head = list_active_queue(&store, show.id)
            .ok()
            .and_then(|q| q.into_iter().next());
        (was_on_stage, next_head)
    };
    if was_on_stage {
        state.playback.stop_stage();
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        tr.scene = StageScene::Idle;
        tr.is_playing = false;
        tr.vibe_playing = true;
        sync_transport_to_item(&mut tr, next_head.as_ref());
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
    if item.status == "up_next" {
        state.playback.set_semitones(item.key_change);
    }
    let _ = build_and_emit_projection(&app, &state);
    Ok(item)
}

#[tauri::command]
pub fn swap_queue_item_version_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    item_id: i64,
    track_id: i64,
) -> Result<QueueItem, String> {
    require_booth(&window)?;
    let item = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let track = store
            .get_track_by_id(track_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("track {track_id} not found"))?;
        edit_queue_item(
            &store,
            item_id,
            QueueItemPatch {
                track_id: Some(Some(track.id)),
                song_id: Some(track.song_id),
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
        let show = get_show(&store, show_id).map_err(|e| e.to_string())?;
        if show.mode == ShowMode::Connected {
            let hist = get_queue_item(&store, history_item_id).map_err(|e| e.to_string())?;
            if hist.show_id != show_id || hist.status != "completed" {
                return Err("history item must be a completed item from this show".to_string());
            }
            let created = connected_add_walkup_after_stage_lock(
                &mut store,
                show_id,
                WalkupInput {
                    singer_name: hist.singer_name,
                    track_id: hist.track_id,
                    song_id: hist.song_id,
                    song_title: hist.song_title,
                    song_artist: hist.song_artist,
                    key_change: hist.key_change,
                    notes: hist.notes,
                },
            )
            .map_err(|e| e.to_string())?;
            edit_queue_item(
                &store,
                created.id,
                QueueItemPatch {
                    tempo_ratio: Some(hist.tempo_ratio),
                    multiplex_mode: Some(hist.multiplex_mode),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?
        } else {
            requeue_from_history(&mut store, show_id, history_item_id).map_err(|e| e.to_string())?
        }
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(item)
}
