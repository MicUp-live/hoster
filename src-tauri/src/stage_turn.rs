use hoster_core::audio::dsp::MultiplexMode;
use hoster_core::queue::sync::connected_call_up_next;
use hoster_core::queue::{QueueItem, ShowMode, ShowRecord, call_to_stage, list_active_queue};
use hoster_core::stage::{StagePerformance, StageScene};
use hoster_core::store::Store;
use tauri::{AppHandle, Emitter, Manager};

use crate::ShellState;
use crate::commands::{build_and_emit_projection, find_track_for_item};
use crate::playback::StageTrackLoad;
use crate::preview_commands::{TransportState, sync_transport_to_item};

pub fn call_singer(
    store: &mut Store,
    show: &ShowRecord,
    item: &QueueItem,
) -> Result<QueueItem, String> {
    if item.status == "up_next" {
        return Ok(item.clone());
    }
    match show.mode {
        ShowMode::Connected => connected_call_up_next(store, show.id, item.id)
            .map(|(item, _)| item)
            .map_err(|e| e.to_string()),
        ShowMode::Offline => call_to_stage(store, show.id, item.id).map_err(|e| e.to_string()),
    }
}

pub fn start_local(
    state: &ShellState,
    store: &mut Store,
    show: &ShowRecord,
    item: &QueueItem,
    tr: &mut TransportState,
    multiplex: MultiplexMode,
) -> Result<(), String> {
    let track = find_track_for_item(store, item)
        .filter(|track| track.is_available)
        .ok_or("No available local track for this singer")?;
    let item = call_singer(store, show, item)?;
    let turn = StagePerformance::new(show.id, item.id, track.disc, track.brand);
    let mut current = state
        .playback
        .stage_performance
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    state.playback.load_and_play_stage(StageTrackLoad {
        performance_id: turn.id,
        track_id: Some(track.id),
        path: track.file_path.into(),
        format: track.format,
        semitones: item.key_change,
        tempo_ratio: item.tempo_ratio,
        multiplex,
        cached_lufs: track.integrated_lufs,
        cached_lead_in_ms: track.lead_in_ms.map(|v| v.max(0) as u64),
        cached_tail_out_ms: track.tail_out_ms.map(|v| v.max(0) as u64),
    })?;
    *current = Some(turn);
    sync_transport_to_item(tr, Some(&item));
    tr.scene = StageScene::Performance;
    tr.is_playing = true;
    Ok(())
}

pub fn is_on_stage(state: &ShellState, tr: &TransportState, item: &QueueItem) -> bool {
    match tr.scene {
        StageScene::Idle => false,
        StageScene::CallToStage => item.status == "up_next",
        StageScene::Performance => state
            .playback
            .stage_performance
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|turn| turn.item_id == item.id),
    }
}

pub fn stop(state: &ShellState, tr: &mut TransportState, next_head: Option<&QueueItem>) {
    state.playback.stop_stage();
    tr.scene = StageScene::Idle;
    tr.is_playing = false;
    sync_transport_to_item(tr, next_head);
}

pub fn finish(
    state: &ShellState,
    store: &mut Store,
    tr: &mut TransportState,
    performance_id: Option<u64>,
    item_id: Option<i64>,
) -> Result<bool, String> {
    let mut current = state
        .playback
        .stage_performance
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(turn) = current.as_ref().filter(|turn| {
        performance_id.is_none_or(|id| turn.id == id)
            && item_id.is_none_or(|id| turn.is_external && turn.item_id == id)
    }) else {
        return Ok(false);
    };
    turn.complete(store).map_err(|e| e.to_string())?;
    let show_id = turn.show_id;
    *current = None;
    tr.scene = StageScene::Idle;
    tr.is_playing = false;
    let next = list_active_queue(store, show_id).map_err(|e| e.to_string())?;
    sync_transport_to_item(tr, next.first());
    Ok(true)
}

pub fn handle_eof(app: &AppHandle, id: u64) {
    let state = app.state::<ShellState>();
    let result = {
        let mut store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        finish(&state, &mut store, &mut tr, Some(id), None)
    };
    if let Err(err) = result {
        reset(app, Some(id));
        let _ = app.emit_to("booth", "playback:error", err);
    } else if result == Ok(true) {
        let _ = build_and_emit_projection(app, &state);
        let _ = app.emit_to("booth", "booth:snapshot-updated", ());
    }
}

pub fn reset(app: &AppHandle, performance_id: Option<u64>) {
    if let Some(state) = app.try_state::<ShellState>() {
        {
            let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
            let mut current = state
                .playback
                .stage_performance
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if performance_id.is_some_and(|id| current.as_ref().is_none_or(|turn| turn.id != id)) {
                return;
            }
            *current = None;
            if tr.scene == StageScene::Performance {
                tr.scene = StageScene::Idle;
                tr.is_playing = false;
            }
        }
        let _ = build_and_emit_projection(app, &state);
    }
}
