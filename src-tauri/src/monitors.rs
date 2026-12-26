use std::time::Duration;

use hoster_core::stage::{DisplayStatus, MonitorDescriptor, StageDisplayManager};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize};

use crate::ShellState;

/// Enumerates connected OS displays into portable `MonitorDescriptor`s.
pub fn enumerate_monitors(app: &AppHandle) -> Vec<MonitorDescriptor> {
    let primary_name = app
        .primary_monitor()
        .ok()
        .flatten()
        .and_then(|m| m.name().cloned());

    let Ok(monitors) = app.available_monitors() else {
        return Vec::new();
    };
    monitors
        .into_iter()
        .enumerate()
        .map(|(idx, m)| {
            let name = m
                .name()
                .cloned()
                .unwrap_or_else(|| format!("Display {}", idx + 1));
            let pos = m.position();
            let size = m.size();
            let is_primary = primary_name
                .as_deref()
                .map_or(idx == 0, |primary| primary == name.as_str());
            MonitorDescriptor {
                id: format!("{name}:{}x{}", size.width, size.height),
                name,
                width: size.width,
                height: size.height,
                x: pos.x,
                y: pos.y,
                is_primary,
            }
        })
        .collect()
}

fn is_window_on_monitor(win: &tauri::WebviewWindow, target: &MonitorDescriptor) -> bool {
    let Ok(Some(cur)) = win.current_monitor() else {
        return false;
    };
    let pos = cur.position();
    if cur.name().is_some_and(|n| n == &target.name) {
        return true;
    }
    pos.x == target.x && pos.y == target.y
}

/// Applies `StageDisplayManager`'s status to the isolated `stage` WebView window.
/// Shows the window BEFORE moving (required on GTK/X11/Wayland) and verifies the window
/// actually landed on the target monitor before entering borderless fullscreen so Wayland
/// compositors can NEVER trap the user's primary monitor (US05, HC04).
pub fn apply_stage_window_binding(app: &AppHandle, manager: &StageDisplayManager) {
    let Some(win) = app.get_webview_window("stage") else {
        return;
    };
    match manager.status() {
        DisplayStatus::Attached { monitor } => {
            let target = monitor.clone();
            let _ = win.set_fullscreen(false);
            let _ = win.set_decorations(true);
            let _ = win.set_cursor_visible(true);
            let _ = win.show();
            let _ = win.set_position(PhysicalPosition::new(target.x, target.y));
            let _ = win.set_size(PhysicalSize::new(target.width, target.height));

            // Wait briefly off-thread for the WM to complete the cross-monitor move, then
            // only fullscreen if the window actually landed on the target monitor.
            let win_clone = win.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(120));
                if is_window_on_monitor(&win_clone, &target) {
                    let _ = win_clone.set_decorations(false);
                    let _ = win_clone.set_cursor_visible(false);
                    let _ = win_clone.set_fullscreen(true);
                } else {
                    // Wayland or strict WM blocked programmatic cross-monitor move:
                    // keep it movable & decorated so the user can drag it to the Stage TV
                    // and press F11 (or double-click) to fullscreen it there.
                    let _ = win_clone.set_fullscreen(false);
                    let _ = win_clone.set_decorations(true);
                    let _ = win_clone.set_cursor_visible(true);
                    let _ = win_clone.set_size(PhysicalSize::new(960, 540));
                }
            });
        }
        DisplayStatus::Detached { .. } => {
            let _ = win.set_fullscreen(false);
            let _ = win.set_cursor_visible(true);
            let _ = win.hide();
        }
    }
}

/// Toggles fullscreen on the Stage window on whichever monitor it currently occupies (`F11` / double-click).
pub fn toggle_stage_fullscreen(app: &AppHandle) {
    let Some(win) = app.get_webview_window("stage") else {
        return;
    };
    let is_fs = win.is_fullscreen().unwrap_or(false);
    if is_fs {
        let _ = win.set_fullscreen(false);
        let _ = win.set_decorations(true);
        let _ = win.set_cursor_visible(true);
    } else {
        let _ = win.set_decorations(false);
        let _ = win.set_cursor_visible(false);
        let _ = win.set_fullscreen(true);
    }
}

/// Escape hatch on the Stage window (`Escape` key): exits fullscreen (restoring titlebar/cursor),
/// or hides the Stage window if already windowed.
pub fn escape_stage_window(app: &AppHandle) {
    let Some(win) = app.get_webview_window("stage") else {
        return;
    };
    if win.is_fullscreen().unwrap_or(false) {
        let _ = win.set_fullscreen(false);
        let _ = win.set_decorations(true);
        let _ = win.set_cursor_visible(true);
    } else {
        let _ = win.set_cursor_visible(true);
        let _ = win.hide();
    }
}

/// Opens or hides the Stage window in movable windowed mode (for OBS/splitters, Wayland drag-to-TV,
/// or single-monitor setups, US05).
pub fn set_stage_capture_window(app: &AppHandle, open: bool) {
    let Some(win) = app.get_webview_window("stage") else {
        return;
    };
    if open {
        let _ = win.set_fullscreen(false);
        let _ = win.set_decorations(true);
        let _ = win.set_cursor_visible(true);
        let _ = win.set_size(PhysicalSize::new(1280, 720));
        let _ = win.show();
    } else {
        let _ = win.set_fullscreen(false);
        let _ = win.set_cursor_visible(true);
        let _ = win.hide();
    }
}

/// Reconciles monitors once, updates the stage window, and emits status to the booth window if changed.
pub fn reconcile_and_sync(app: &AppHandle, emit_always: bool) {
    let available = enumerate_monitors(app);
    let state = app.state::<ShellState>();
    let (changed, status) = {
        let mut mgr = state
            .display_manager
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev = mgr.status().clone();
        let next = mgr.reconcile_monitors(&available).clone();
        let changed = prev != next;
        if changed || emit_always {
            apply_stage_window_binding(app, &mgr);
        }
        (changed, next)
    };
    if changed || emit_always {
        let _ = app.emit_to("booth", "stage:display-status", status);
    }
}

/// Background HDMI hot-plug watcher (off the audio thread, 1.5s cadence).
/// Survives unplug/replug mid-song without touching playback (US05, HC04).
pub fn spawn_hotplug_watcher(app: AppHandle) {
    std::thread::Builder::new()
        .name("stage-monitor-watch".to_string())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(1500));
                reconcile_and_sync(&app, false);
            }
        })
        .ok();
}
