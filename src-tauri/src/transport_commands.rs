use std::path::PathBuf;

use hoster_core::audio::dsp::MultiplexMode;
use hoster_core::audio::mixer::{MixerCommand, MixerConfig, OutputRouting};
use hoster_core::audio::output::{AudioDeviceInfo, list_output_devices};
use hoster_core::client::SecretToken;
use hoster_core::profile::BoothAction;
use hoster_core::queue::connected_ops::{
    connected_call_up_next, connected_complete_item, connected_defer_item,
};
use hoster_core::queue::types::{QueueItem, QueueItemPatch, ShowMode};
use hoster_core::queue::{
    call_to_stage, complete_item, defer_three, edit_queue_item, list_active_queue, recover_session,
    stop_stage_item,
};
use hoster_core::stage::{StageProjection, StageScene};
use hoster_core::store::Store;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State, WebviewWindow};

use crate::commands::{
    TransportState, build_and_emit_projection, build_projection, find_track_for_item,
    require_booth, resolve_played_disc_brand,
};
use crate::playback::StageTrackLoad;
use crate::preview_commands::sync_transport_to_item;
use crate::{ShellState, keyring, monitors};

#[tauri::command]
pub fn has_pat_configured(window: WebviewWindow) -> Result<bool, String> {
    require_booth(&window)?;
    Ok(matches!(keyring::load_pat(), Ok(Some(_))))
}

#[tauri::command]
pub fn save_pat(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    pat: String,
) -> Result<(), String> {
    require_booth(&window)?;
    keyring::save_pat(&SecretToken::new(pat)).map_err(|e| e.to_string())?;
    state
        .sync_auth_reset
        .store(true, std::sync::atomic::Ordering::Release);
    Ok(())
}

#[tauri::command]
pub fn clear_pat(window: WebviewWindow) -> Result<(), String> {
    require_booth(&window)?;
    keyring::delete_pat().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn toggle_stage_capture_window_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    open: bool,
) -> Result<(), String> {
    require_booth(&window)?;
    monitors::set_stage_capture_window(&app, open);
    if open {
        let _ = build_and_emit_projection(&app, &state);
    }
    Ok(())
}

/// Read-only public StageProjection fetch allowed from both `stage` and `booth` windows (HC04).
#[tauri::command]
pub fn get_stage_projection_cmd(state: State<'_, ShellState>) -> Result<StageProjection, String> {
    build_projection(&state).map_err(|_| "stage projection unavailable".to_string())
}

/// Safe window-only toggle (`F11` / double-click on Stage window): fullscreens on its current monitor.
#[tauri::command]
pub fn stage_toggle_fullscreen_cmd(app: AppHandle) {
    monitors::toggle_stage_fullscreen(&app);
}

/// Safe window-only escape hatch (`Escape` on Stage window): exits fullscreen or hides Stage window.
#[tauri::command]
pub fn stage_escape_cmd(app: AppHandle) {
    monitors::escape_stage_window(&app);
}

#[derive(Debug, Deserialize)]
pub struct EditQueueItemDto {
    pub item_id: i64,
    pub singer_name: Option<String>,
    pub song_title: Option<String>,
    pub song_artist: Option<String>,
    pub key_change: Option<i8>,
    pub notes: Option<String>,
}

#[tauri::command]
pub fn edit_queue_item_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    patch: EditQueueItemDto,
) -> Result<QueueItem, String> {
    require_booth(&window)?;
    let item = {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let existing =
            hoster_core::queue::get_queue_item(&store, patch.item_id).map_err(|e| e.to_string())?;
        let show =
            hoster_core::queue::get_show(&store, existing.show_id).map_err(|e| e.to_string())?;
        let is_cloud_owned =
            show.mode == ShowMode::Connected && existing.cloud_request_id.is_some();
        edit_queue_item(
            &store,
            patch.item_id,
            QueueItemPatch {
                singer_name: (!is_cloud_owned).then_some(patch.singer_name).flatten(),
                song_title: (!is_cloud_owned).then_some(patch.song_title).flatten(),
                song_artist: (!is_cloud_owned).then_some(patch.song_artist).flatten(),
                key_change: patch.key_change,
                notes: patch.notes,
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

#[derive(Debug, Clone, Serialize)]
pub struct TrackVersionOption {
    pub id: i64,
    pub brand: String,
    pub disc: String,
    pub format: String,
}

#[tauri::command]
pub fn list_track_versions_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    song_title: String,
    song_artist: String,
) -> Result<Vec<TrackVersionOption>, String> {
    require_booth(&window)?;
    let key = hoster_core::library::identity::canonical_key(&song_artist, &song_title);
    let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
    let tracks = store
        .list_available_tracks_by_canonical_key(&key)
        .map_err(|e| e.to_string())?;
    let versions: Vec<TrackVersionOption> = tracks
        .into_iter()
        .map(|t| TrackVersionOption {
            id: t.id,
            brand: t.brand,
            disc: t.disc,
            format: t.format,
        })
        .collect();
    Ok(versions)
}

fn active_stage_item(queue: &[QueueItem]) -> Option<&QueueItem> {
    queue
        .iter()
        .find(|item| item.status == "up_next")
        .or_else(|| queue.first())
}

fn parse_multiplex(mode: &str) -> MultiplexMode {
    match mode {
        "left_mono" => MultiplexMode::LeftMono,
        "right_mono" => MultiplexMode::RightMono,
        _ => MultiplexMode::Stereo,
    }
}

fn start_stage_audio_for_item(
    state: &ShellState,
    store: &Store,
    item: &QueueItem,
    tr: &mut TransportState,
) -> bool {
    sync_transport_to_item(tr, Some(item));
    let Some(track) = find_track_for_item(store, item) else {
        return false;
    };
    state.playback.load_and_play_stage(StageTrackLoad {
        track_id: Some(track.id),
        path: PathBuf::from(&track.file_path),
        format: track.format,
        semitones: item.key_change,
        tempo_ratio: item.tempo_ratio,
        multiplex: parse_multiplex(&item.multiplex_mode),
        cached_lufs: track.integrated_lufs,
        cached_lead_in_ms: track.lead_in_ms.map(|v| v.max(0) as u64),
        cached_tail_out_ms: track.tail_out_ms.map(|v| v.max(0) as u64),
    });
    true
}

#[tauri::command]
pub fn set_tempo_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    tempo_ratio: f32,
) -> Result<TransportState, String> {
    require_booth(&window)?;
    let clamped = if tempo_ratio.is_finite() {
        tempo_ratio.clamp(0.80, 1.20)
    } else {
        1.0
    };
    {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(rec) = recover_session(&store)
            && let Some(show) = rec.active_show
            && let Ok(queue) = list_active_queue(&store, show.id)
            && let Some(first) = active_stage_item(&queue)
        {
            let _ = edit_queue_item(
                &store,
                first.id,
                QueueItemPatch {
                    tempo_ratio: Some(clamped),
                    ..Default::default()
                },
            );
        }
    }
    state.playback.set_tempo(clamped);
    let tr = {
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        tr.tempo_ratio = clamped;
        tr.clone()
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(tr)
}

#[tauri::command]
pub fn seek_stage_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    target_ms: u64,
) -> Result<(), String> {
    require_booth(&window)?;
    state.playback.seek_stage_ms(target_ms);
    let _ = build_and_emit_projection(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn list_audio_devices_cmd(window: WebviewWindow) -> Result<Vec<AudioDeviceInfo>, String> {
    require_booth(&window)?;
    list_output_devices().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_audio_output_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    device_name: Option<String>,
    routing: String,
) -> Result<TransportState, String> {
    require_booth(&window)?;
    let cleaned_dev = device_name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let parsed_routing = if routing == "split_four_channel" {
        OutputRouting::SplitFourChannel
    } else {
        OutputRouting::UnifiedStereo
    };
    let (vibe_db, stage_gain_db, talkover_active) = {
        let tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        (
            tr.vibe_intermission_db,
            tr.stage_gain_db,
            tr.talkover_active,
        )
    };
    let cfg = MixerConfig {
        vibe_intermission_db: vibe_db,
        routing: parsed_routing,
        ..MixerConfig::default()
    };
    let (_sr, eff_routing) = state.playback.reconfigure_audio(cleaned_dev.clone(), cfg)?;
    let routing_str = if eff_routing == OutputRouting::SplitFourChannel {
        "split_four_channel".to_string()
    } else {
        "unified_stereo".to_string()
    };
    state.playback.set_stage_gain_db(stage_gain_db);
    state.playback.set_talkover(talkover_active);

    {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let dev_json = serde_json::to_string(&cleaned_dev.clone().unwrap_or_default())
            .map_err(|e| e.to_string())?;
        let routing_json = serde_json::to_string(&routing_str).map_err(|e| e.to_string())?;
        let _ = store.set_setting("audio_output_device", &dev_json);
        let _ = store.set_setting("audio_routing", &routing_json);
    }

    let snapshot = {
        let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
        tr.audio_device = cleaned_dev;
        tr.audio_routing = routing_str;
        tr.scene = StageScene::Idle;
        tr.is_playing = false;
        tr.clone()
    };
    let _ = build_and_emit_projection(&app, &state);
    Ok(snapshot)
}

#[tauri::command]
pub fn load_vibe_folder_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    folder_path: String,
) -> Result<(), String> {
    require_booth(&window)?;
    let path = PathBuf::from(folder_path.trim());
    if !path.is_dir() {
        return Err("vibe folder does not exist or is not a directory".to_string());
    }
    let shuffle = state
        .transport
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .vibe_shuffle;
    {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        let _ = store.save_vibe_source(&path.to_string_lossy(), shuffle, 0);
    }
    state.playback.load_vibe_folder(path, shuffle, 0);
    Ok(())
}

#[tauri::command]
pub fn set_vibe_trim_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    db: f32,
) -> Result<TransportState, String> {
    require_booth(&window)?;
    let clamped = if db.is_finite() {
        db.clamp(-30.0, 0.0)
    } else {
        -6.0
    };
    state
        .playback
        .send_mixer_cmd(MixerCommand::SetVibeIntermissionDb(clamped));
    {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(json) = serde_json::to_string(&clamped) {
            let _ = store.set_setting("vibe_intermission_db", &json);
        }
    }
    let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
    tr.vibe_intermission_db = clamped;
    Ok(tr.clone())
}

#[tauri::command]
pub fn set_vibe_shuffle_cmd(
    window: WebviewWindow,
    state: State<'_, ShellState>,
    shuffle: bool,
) -> Result<TransportState, String> {
    require_booth(&window)?;
    state.playback.set_vibe_shuffle(shuffle);
    {
        let store = state.store.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(Some((folder, _, cursor))) = store.load_latest_vibe_source() {
            let _ = store.save_vibe_source(&folder, shuffle, cursor);
        }
    }
    let mut tr = state.transport.lock().unwrap_or_else(|e| e.into_inner());
    tr.vibe_shuffle = shuffle;
    Ok(tr.clone())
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
            list_active_queue(&store, show.id).ok().and_then(|q| {
                active_stage_item(&q)
                    .cloned()
                    .map(|item| (show.clone(), item))
            })
        });

        match action {
            BoothAction::TogglePlayPause => {
                if let Some((_, first)) = active_head {
                    if tr.scene != StageScene::Performance {
                        if start_stage_audio_for_item(&state, &store, &first, &mut tr) {
                            tr.scene = StageScene::Performance;
                            tr.is_playing = true;
                        }
                    } else {
                        tr.is_playing = !tr.is_playing;
                        state.playback.set_stage_paused(!tr.is_playing);
                    }
                }
            }
            BoothAction::CallOrStartSinger => {
                if let Some((show, first)) = active_head {
                    match tr.scene {
                        StageScene::Idle => {
                            if show.mode == ShowMode::Connected {
                                let _ = connected_call_up_next(&mut store, show.id, first.id);
                            } else {
                                let _ = call_to_stage(&mut store, show.id, first.id);
                            }
                            tr.scene = StageScene::CallToStage;
                            tr.is_playing = false;
                            sync_transport_to_item(&mut tr, Some(&first));
                            state.playback.send_mixer_cmd(MixerCommand::CallToStage);
                        }
                        StageScene::CallToStage => {
                            if first.status != "up_next" {
                                if show.mode == ShowMode::Connected {
                                    let _ = connected_call_up_next(&mut store, show.id, first.id);
                                } else {
                                    let _ = call_to_stage(&mut store, show.id, first.id);
                                }
                            }
                            if start_stage_audio_for_item(&state, &store, &first, &mut tr) {
                                tr.scene = StageScene::Performance;
                                tr.is_playing = true;
                            }
                        }
                        StageScene::Performance => {
                            tr.is_playing = !tr.is_playing;
                            state.playback.set_stage_paused(!tr.is_playing);
                        }
                    }
                }
            }
            BoothAction::CompleteAndNext => {
                if let Some((show, first)) = active_head {
                    let (disc, brand) = resolve_played_disc_brand(&store, &first, "", "");
                    if show.mode == ShowMode::Connected {
                        let _ =
                            connected_complete_item(&mut store, show.id, first.id, &disc, &brand);
                    } else {
                        let _ = complete_item(&store, show.id, first.id, &disc, &brand);
                    }
                    let next_head = list_active_queue(&store, show.id)
                        .ok()
                        .and_then(|q| q.into_iter().next());
                    sync_transport_to_item(&mut tr, next_head.as_ref());
                } else {
                    sync_transport_to_item(&mut tr, None);
                }
                state.playback.stop_stage();
                tr.scene = StageScene::Idle;
                tr.is_playing = false;
            }
            BoothAction::DeferSingerThree => {
                if let Some((show, first)) = active_head {
                    if show.mode == ShowMode::Connected {
                        let _ = connected_defer_item(&mut store, show.id, first.id);
                    } else {
                        let _ = defer_three(&mut store, show.id, first.id);
                    }
                    let next_head = list_active_queue(&store, show.id)
                        .ok()
                        .and_then(|q| q.into_iter().next());
                    sync_transport_to_item(&mut tr, next_head.as_ref());
                }
                state.playback.stop_stage();
                tr.scene = StageScene::Idle;
                tr.is_playing = false;
            }
            BoothAction::CycleMultiplex => {
                tr.multiplex_mode = match tr.multiplex_mode.as_str() {
                    "stereo" => "left_mono".to_string(),
                    "left_mono" => "right_mono".to_string(),
                    _ => "stereo".to_string(),
                };
                if let Some((_, first)) = active_head {
                    let _ = edit_queue_item(
                        &store,
                        first.id,
                        QueueItemPatch {
                            multiplex_mode: Some(tr.multiplex_mode.clone()),
                            ..Default::default()
                        },
                    );
                }
                state
                    .playback
                    .set_multiplex(parse_multiplex(&tr.multiplex_mode));
            }
            BoothAction::RestartStage => {
                state.playback.seek_stage_ms(0);
                state.playback.set_stage_paused(false);
                if tr.scene == StageScene::Performance {
                    tr.is_playing = true;
                }
            }
            BoothAction::StopStage => {
                if let Some((show, first)) = active_head {
                    if show.mode == ShowMode::Offline && first.status == "up_next" {
                        let _ = stop_stage_item(&store, show.id, first.id);
                    }
                    let next_head = list_active_queue(&store, show.id)
                        .ok()
                        .and_then(|q| q.into_iter().next());
                    sync_transport_to_item(&mut tr, next_head.as_ref());
                } else {
                    sync_transport_to_item(&mut tr, None);
                }
                state.playback.stop_stage();
                tr.scene = StageScene::Idle;
                tr.is_playing = false;
            }
            BoothAction::ToggleTalkover => {
                tr.talkover_active = !tr.talkover_active;
                state.playback.set_talkover(tr.talkover_active);
            }
            BoothAction::VibeTogglePlayPause => {
                tr.vibe_playing = !tr.vibe_playing;
                state.playback.set_vibe_playing(tr.vibe_playing);
            }
            BoothAction::VibeSkipTrack => {
                state.playback.skip_vibe();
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
                    state.playback.set_semitones(next_key);
                }
            }
            BoothAction::FocusSearch => {}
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
