use std::path::PathBuf;

use hoster_core::audio::dsp::MultiplexMode;
use hoster_core::audio::mixer::MixerCommand;
use hoster_core::client::SecretToken;
use hoster_core::profile::BoothAction;
use hoster_core::queue::connected_ops::{
    connected_call_up_next, connected_complete_item, connected_defer_item,
};
use hoster_core::queue::types::{QueueItem, QueueItemPatch, ShowMode};
use hoster_core::queue::{
    call_to_stage, complete_item, defer_three, edit_queue_item, list_active_queue, recover_session,
};
use hoster_core::stage::{DisplayStatus, MonitorDescriptor, StageScene};
use hoster_core::store::Store;
use tauri::{AppHandle, Emitter, State, WebviewWindow};

use crate::commands::{
    TransportState, build_and_emit_projection, find_track_for_item, require_booth,
    resolve_played_disc_brand,
};
use crate::playback::StageTrackLoad;
use crate::{ShellState, keyring, monitors};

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
    tr: &TransportState,
) {
    let Some(track) = find_track_for_item(store, item) else {
        return;
    };
    state.playback.load_and_play_stage(StageTrackLoad {
        path: PathBuf::from(&track.file_path),
        format: track.format,
        semitones: item.key_change,
        tempo_ratio: tr.tempo_ratio,
        multiplex: parse_multiplex(&tr.multiplex_mode),
        track_lufs: track.integrated_lufs.unwrap_or(-14.0),
    });
}

#[tauri::command]
pub fn set_tempo_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    tempo_ratio: f32,
) -> Result<TransportState, String> {
    require_booth(&window)?;
    let clamped = tempo_ratio.clamp(0.80, 1.20);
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
    state.playback.load_vibe_folder(path);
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
                .and_then(|q| q.into_iter().next().map(|item| (show.clone(), item)))
        });

        match action {
            BoothAction::TogglePlayPause => {
                if let Some((_, first)) = active_head {
                    tr.is_playing = !tr.is_playing;
                    if tr.is_playing && tr.scene != StageScene::Performance {
                        tr.scene = StageScene::Performance;
                        tr.vibe_playing = false;
                        start_stage_audio_for_item(&state, &store, &first, &tr);
                    } else {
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
                            tr.scene = StageScene::Performance;
                            tr.is_playing = true;
                            tr.vibe_playing = false;
                            start_stage_audio_for_item(&state, &store, &first, &tr);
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
                }
                state.playback.stop_stage();
                tr.scene = StageScene::Idle;
                tr.is_playing = false;
                tr.vibe_playing = true;
            }
            BoothAction::DeferSingerThree => {
                if let Some((show, first)) = active_head {
                    if show.mode == ShowMode::Connected {
                        let _ = connected_defer_item(&mut store, show.id, first.id);
                    } else {
                        let _ = defer_three(&mut store, show.id, first.id);
                    }
                }
                state.playback.stop_stage();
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
                state
                    .playback
                    .set_multiplex(parse_multiplex(&tr.multiplex_mode));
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
