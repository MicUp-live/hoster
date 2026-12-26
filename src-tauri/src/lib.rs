pub mod cloud;
pub mod commands;
pub mod keyring;
pub mod monitors;
pub mod playback;
pub mod playback_vibe;
pub mod protocol;
pub mod transport_commands;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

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

            let midi_handle = app.handle().clone();
            let midi_listener = MidiControllerListener::connect_all(
                Arc::clone(&dispatcher),
                Arc::new(move |action| {
                    let _ = midi_handle.emit_to("booth", "booth:action", action);
                }),
            )
            .ok();

            let playback =
                PlaybackRuntime::start(app.handle().clone(), Arc::clone(&media_registry));

            app.manage(ShellState {
                db_path: db_path.clone(),
                store: Mutex::new(store),
                search_index: Mutex::new(search_index),
                media_registry,
                display_manager: Mutex::new(StageDisplayManager::new()),
                transport: Mutex::new(TransportState::default()),
                playback,
                dispatcher,
                _midi_listener: Mutex::new(midi_listener),
            });

            let handle = app.handle().clone();
            monitors::reconcile_and_sync(&handle, true);
            monitors::spawn_hotplug_watcher(handle.clone());
            cloud::spawn_sync_loop(handle, db_path);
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
            transport_commands::list_stage_monitors,
            transport_commands::assign_stage_monitor,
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
            commands::search_library_cmd,
            commands::scan_library_root_cmd,
            commands::set_brand_preferences_cmd,
            transport_commands::set_tempo_cmd,
            transport_commands::load_vibe_folder_cmd,
            transport_commands::dispatch_booth_action_cmd,
            cloud::list_cloud_events_cmd,
            cloud::attach_cloud_event_cmd,
            cloud::create_cloud_event_cmd,
            cloud::cloud_triage_request_cmd,
            cloud::resolve_queue_conflict_cmd,
            cloud::list_cloud_songbooks_cmd,
            cloud::sync_songbook_upload_cmd,
            cloud::launch_external_video_cmd,
            cloud::finish_external_video_cmd
        ])
        .run(tauri::generate_context!())
        .expect("failed to run MicUp Hoster");
}
