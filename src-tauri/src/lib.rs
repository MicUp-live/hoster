pub mod cloud;
pub mod cloud_extra;
pub mod commands;
pub mod keyring;
pub mod library_runtime;
pub mod monitors;
pub mod playback;
pub mod playback_preview;
pub mod playback_stage;
pub mod playback_vibe;
pub mod preview_commands;
pub mod protocol;
pub mod transport_commands;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, mpsc};

use hoster_core::audio::mixer::{MixerConfig, OutputRouting};
use hoster_core::control::{BoothActionDispatcher, MidiControllerListener};
use hoster_core::library::search::SearchIndex;
use hoster_core::profile::CustomizationProfile;
use hoster_core::stage::{StageDisplayManager, StageMediaRegistry};
use hoster_core::store::Store;
use tauri::{Emitter, Manager};

use commands::TransportState;
use playback::PlaybackRuntime;

pub struct ShellState {
    pub db_path: Option<PathBuf>,
    pub store: Mutex<Store>,
    pub search_index: Mutex<SearchIndex>,
    pub media_registry: Arc<StageMediaRegistry>,
    pub display_manager: Mutex<StageDisplayManager>,
    pub transport: Mutex<TransportState>,
    pub playback: PlaybackRuntime,
    pub dispatcher: Arc<BoothActionDispatcher>,
    pub watcher_reload_tx: mpsc::Sender<()>,
    pub sync_auth_reset: Arc<AtomicBool>,
    pub _midi_listener: Mutex<Option<MidiControllerListener>>,
}

pub fn run() {
    let profile = CustomizationProfile::default_dark_sticker();
    let dispatcher = Arc::new(BoothActionDispatcher::from_bindings(&profile.bindings));
    let media_registry = Arc::new(StageMediaRegistry::new());
    let protocol_registry = Arc::clone(&media_registry);

    tauri::Builder::default()
        .setup(move |app| {
            let db_path = app.path().app_data_dir().ok().map(|dir| {
                let _ = std::fs::create_dir_all(&dir);
                dir.join("hoster.sqlite")
            });
            let store = db_path
                .as_ref()
                .and_then(|p| Store::open(p).ok())
                .unwrap_or_else(|| Store::open_in_memory().expect("in-memory SQLite store"));

            let tracks = store.list_tracks().unwrap_or_default();
            let brands = store.list_brand_preferences().unwrap_or_default();
            let search_index = SearchIndex::build(tracks, &brands);

            let saved_audio_dev = store
                .get_setting("audio_output_device")
                .ok()
                .flatten()
                .and_then(|v| serde_json::from_str::<String>(&v).ok())
                .filter(|s| !s.trim().is_empty());
            let saved_preview_dev = store
                .get_setting("preview_audio_device")
                .ok()
                .flatten()
                .and_then(|v| serde_json::from_str::<String>(&v).ok())
                .filter(|s| !s.trim().is_empty());
            let saved_routing_str = store
                .get_setting("audio_routing")
                .ok()
                .flatten()
                .and_then(|v| serde_json::from_str::<String>(&v).ok())
                .unwrap_or_else(|| "unified_stereo".to_string());
            let saved_vibe_db = store
                .get_setting("vibe_intermission_db")
                .ok()
                .flatten()
                .and_then(|v| serde_json::from_str::<f32>(&v).ok())
                .unwrap_or(profile.transitions.vibe_intermission_db)
                .clamp(-30.0, 0.0);
            let saved_vibe = store.load_latest_vibe_source().ok().flatten();

            let initial_mixer_cfg = MixerConfig {
                fade_to_stage_ms: profile.transitions.fade_to_stage_ms,
                fade_to_vibe_ms: profile.transitions.fade_to_vibe_ms,
                vibe_intermission_db: saved_vibe_db,
                routing: if saved_routing_str == "split_four_channel" {
                    OutputRouting::SplitFourChannel
                } else {
                    OutputRouting::UnifiedStereo
                },
                ..MixerConfig::default()
            };

            let midi_handle = app.handle().clone();
            let midi_listener = MidiControllerListener::connect_all(
                Arc::clone(&dispatcher),
                Arc::new(move |action| {
                    let _ = midi_handle.emit_to("booth", "booth:action", action);
                }),
            )
            .ok();

            let playback = PlaybackRuntime::start(
                app.handle().clone(),
                Arc::clone(&media_registry),
                db_path.clone(),
                saved_audio_dev.clone(),
                saved_preview_dev,
                initial_mixer_cfg,
            );
            let mut initial_transport = TransportState {
                vibe_intermission_db: saved_vibe_db,
                audio_device: saved_audio_dev,
                audio_routing: saved_routing_str,
                ..TransportState::default()
            };
            if let Some((folder, shuffle, cursor)) = saved_vibe {
                initial_transport.vibe_shuffle = shuffle;
                let p = PathBuf::from(&folder);
                if p.is_dir() {
                    playback.load_vibe_folder(p, shuffle, cursor);
                }
            }

            let saved_stage_monitor = store
                .get_setting("preferred_stage_monitor")
                .ok()
                .flatten()
                .and_then(|v| serde_json::from_str::<String>(&v).ok())
                .filter(|s| !s.trim().is_empty());

            let sync_auth_reset = Arc::new(AtomicBool::new(false));
            let watcher_reload_tx =
                library_runtime::spawn_library_watcher(app.handle().clone(), db_path.clone());

            let mut display_mgr = StageDisplayManager::new();
            if let Some(mon_id) = saved_stage_monitor {
                let avail = monitors::enumerate_monitors(app.handle());
                display_mgr.assign_monitor(mon_id, &avail);
            }

            app.manage(ShellState {
                db_path: db_path.clone(),
                store: Mutex::new(store),
                search_index: Mutex::new(search_index),
                media_registry,
                display_manager: Mutex::new(display_mgr),
                transport: Mutex::new(initial_transport),
                playback,
                dispatcher,
                watcher_reload_tx,
                sync_auth_reset: Arc::clone(&sync_auth_reset),
                _midi_listener: Mutex::new(midi_listener),
            });

            let handle = app.handle().clone();
            if let Some(stage_win) = app.get_webview_window("stage") {
                let stage_ref = stage_win.clone();
                let booth_emit = app.handle().clone();
                stage_win.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = stage_ref.set_fullscreen(false);
                        let _ = stage_ref.set_cursor_visible(true);
                        let _ = stage_ref.hide();
                        let _ = booth_emit.emit_to("booth", "stage:window-visibility", false);
                    }
                });
            }
            cloud::spawn_sync_loop(handle, db_path, sync_auth_reset);
            Ok(())
        })
        .register_uri_scheme_protocol("stage-media", move |_ctx, request| {
            protocol::handle_stage_media_request(&protocol_registry, &request)
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_customization_profile,
            transport_commands::has_pat_configured,
            transport_commands::save_pat,
            transport_commands::clear_pat,
            preview_commands::list_stage_monitors,
            preview_commands::assign_stage_monitor,
            preview_commands::clear_stage_monitor_cmd,
            transport_commands::toggle_stage_capture_window_cmd,
            transport_commands::get_stage_projection_cmd,
            transport_commands::stage_toggle_fullscreen_cmd,
            transport_commands::stage_escape_cmd,
            transport_commands::edit_queue_item_cmd,
            transport_commands::list_track_versions_cmd,
            commands::get_booth_snapshot,
            commands::create_offline_show_cmd,
            commands::set_show_status_cmd,
            commands::update_announcement_cmd,
            commands::add_walkup_cmd,
            commands::call_to_stage_cmd,
            commands::complete_item_cmd,
            commands::defer_three_cmd,
            commands::reorder_queue_cmd,
            commands::remove_queue_item_cmd,
            commands::update_queue_item_key_cmd,
            commands::swap_queue_item_version_cmd,
            commands::requeue_from_history_cmd,
            library_runtime::search_library_cmd,
            library_runtime::scan_library_root_cmd,
            library_runtime::remove_library_root_cmd,
            library_runtime::pick_folder_cmd,
            library_runtime::set_brand_preferences_cmd,
            transport_commands::set_tempo_cmd,
            transport_commands::seek_stage_cmd,
            transport_commands::list_audio_devices_cmd,
            transport_commands::set_audio_output_cmd,
            transport_commands::load_vibe_folder_cmd,
            transport_commands::set_vibe_trim_cmd,
            transport_commands::set_vibe_shuffle_cmd,
            transport_commands::dispatch_booth_action_cmd,
            preview_commands::preview_load_track_cmd,
            preview_commands::preview_load_queue_item_cmd,
            preview_commands::preview_set_paused_cmd,
            preview_commands::preview_set_dsp_cmd,
            preview_commands::preview_seek_cmd,
            preview_commands::preview_stop_cmd,
            preview_commands::set_preview_audio_output_cmd,
            preview_commands::preview_apply_to_queue_item_cmd,
            preview_commands::set_stage_gain_cmd,
            preview_commands::set_talkover_cmd,
            preview_commands::restart_stage_cmd,
            preview_commands::stop_stage_cmd,
            cloud::list_cloud_events_cmd,
            cloud::attach_cloud_event_cmd,
            cloud::create_cloud_event_cmd,
            cloud_extra::validate_pat_cmd,
            cloud_extra::restart_cloud_event_cmd,
            cloud_extra::update_cloud_show_settings_cmd,
            cloud_extra::decline_queue_item_cmd,
            cloud_extra::detach_show_cmd,
            cloud_extra::link_songbook_cmd,
            cloud_extra::unlink_songbook_cmd,
            cloud_extra::pull_songbook_cmd,
            cloud::cloud_triage_request_cmd,
            cloud::resolve_queue_conflict_cmd,
            cloud_extra::list_cloud_songbooks_cmd,
            cloud_extra::sync_songbook_upload_cmd,
            cloud::launch_external_video_cmd,
            cloud::finish_external_video_cmd
        ])
        .run(tauri::generate_context!())
        .expect("failed to run MicUp Hoster");
}
