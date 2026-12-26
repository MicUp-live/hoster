pub mod keyring;
pub mod monitors;
pub mod protocol;

use std::sync::{Arc, Mutex};

use hoster_core::profile::CustomizationProfile;
use hoster_core::stage::{
    DisplayStatus, MonitorDescriptor, StageDisplayManager, StageMediaRegistry,
};
use tauri::{AppHandle, Emitter, State, WebviewWindow};

pub struct ShellState {
    pub media_registry: Arc<StageMediaRegistry>,
    pub display_manager: Mutex<StageDisplayManager>,
}

fn require_booth(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == "booth" {
        Ok(())
    } else {
        Err("command restricted to booth window".to_string())
    }
}

#[tauri::command]
fn get_customization_profile() -> CustomizationProfile {
    CustomizationProfile::default_dark_sticker()
}

#[tauri::command]
fn has_pat_configured(window: WebviewWindow) -> Result<bool, String> {
    require_booth(&window)?;
    Ok(matches!(keyring::load_pat(), Ok(Some(_))))
}

#[tauri::command]
fn list_stage_monitors(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Vec<MonitorDescriptor>, String> {
    require_booth(&window)?;
    Ok(monitors::enumerate_monitors(&app))
}

#[tauri::command]
fn assign_stage_monitor(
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

pub fn run() {
    let media_registry = Arc::new(StageMediaRegistry::new());
    let protocol_registry = Arc::clone(&media_registry);

    tauri::Builder::default()
        .manage(ShellState {
            media_registry,
            display_manager: Mutex::new(StageDisplayManager::new()),
        })
        .setup(|app| {
            let handle = app.handle().clone();
            monitors::reconcile_and_sync(&handle, true);
            monitors::spawn_hotplug_watcher(handle);
            Ok(())
        })
        .register_uri_scheme_protocol("stage-media", move |_ctx, request| {
            protocol::handle_stage_media_request(&protocol_registry, &request)
        })
        .invoke_handler(tauri::generate_handler![
            get_customization_profile,
            has_pat_configured,
            list_stage_monitors,
            assign_stage_monitor
        ])
        .run(tauri::generate_context!())
        .expect("failed to run MicUp Hoster");
}
