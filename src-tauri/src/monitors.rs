use std::sync::atomic::Ordering;
use std::time::Duration;

use hoster_core::stage::{DisplayStatus, MonitorDescriptor};
use tauri::{AppHandle, Emitter, Manager, PhysicalSize};

use crate::ShellState;

/// Enumerates connected OS displays into portable `MonitorDescriptor`s.
pub fn enumerate_monitors(app: &AppHandle) -> Vec<MonitorDescriptor> {
    let primary = app.primary_monitor().ok().flatten();
    let Ok(monitors) = app.available_monitors() else {
        return Vec::new();
    };
    let mut result: Vec<_> = monitors
        .into_iter()
        .enumerate()
        .map(|(idx, m)| {
            let name = m
                .name()
                .cloned()
                .unwrap_or_else(|| format!("Display {}", idx + 1));
            let pos = m.position();
            let size = m.size();
            MonitorDescriptor {
                id: format!("{name}:{}x{}", size.width, size.height),
                name,
                width: size.width,
                height: size.height,
                x: pos.x,
                y: pos.y,
                is_primary: primary
                    .as_ref()
                    .map_or(idx == 0, |p| p.position() == pos && p.size() == size),
            }
        })
        .collect();
    let mut counts = std::collections::HashMap::new();
    for monitor in &result {
        *counts.entry(monitor.id.clone()).or_insert(0) += 1;
    }
    for monitor in &mut result {
        if counts[&monitor.id] > 1 {
            monitor.id = format!("{}@{},{}", monitor.id, monitor.x, monitor.y);
        }
    }
    result
}

pub fn apply_stage_window_binding(app: &AppHandle, status: &DisplayStatus) -> tauri::Result<()> {
    let Some(win) = app.get_webview_window("stage") else {
        return Ok(());
    };
    win.hide()?;
    if let DisplayStatus::Attached { monitor } = status {
        win.set_decorations(false)?;
        let available = enumerate_monitors(app);
        let matching = available
            .iter()
            .filter(|candidate| candidate.id == monitor.id)
            .count();
        if matching != 1 {
            return Err(tauri::Error::AssetNotFound(
                "stage display is unavailable or ambiguous".into(),
            ));
        }
        set_output_fullscreen(&win, monitor, &available)?;
        win.show()?;
        win.set_cursor_visible(false)?;
    } else {
        set_capture_fullscreen(&win, false)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn set_output_fullscreen(
    win: &tauri::WebviewWindow,
    monitor: &MonitorDescriptor,
    available: &[MonitorDescriptor],
) -> tauri::Result<()> {
    use gtk::prelude::*;
    let window = win.gtk_window()?;
    let screen = WidgetExt::screen(&window)
        .ok_or_else(|| tauri::Error::AssetNotFound("stage display screen".into()))?;
    // Match GDK monitor index by geometry/scale rather than assuming tao's Vec index
    // matches GDK's monitor order across HDMI hot-plugs (HC04).
    let display = screen.display();
    let gdk_index = (0..display.n_monitors()).find(|&idx| {
        let Some(m) = display.monitor(idx) else {
            return false;
        };
        let geo = m.geometry();
        let scale = m.scale_factor().max(1);
        (geo.x() == monitor.x
            && geo.y() == monitor.y
            && geo.width() as u32 == monitor.width
            && geo.height() as u32 == monitor.height)
            || (geo.x() * scale == monitor.x
                && geo.y() * scale == monitor.y
                && (geo.width() * scale) as u32 == monitor.width
                && (geo.height() * scale) as u32 == monitor.height)
    });
    let index = match gdk_index {
        Some(idx) => idx,
        None => available
            .iter()
            .position(|m| m.id == monitor.id)
            .ok_or_else(|| tauri::Error::AssetNotFound("stage display monitor".into()))?
            as i32,
    };
    window.fullscreen_on_monitor(&screen, index);
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn set_output_fullscreen(
    win: &tauri::WebviewWindow,
    monitor: &MonitorDescriptor,
    available: &[MonitorDescriptor],
) -> tauri::Result<()> {
    let x = f64::from(monitor.x);
    let y = f64::from(monitor.y);
    let w = f64::from(monitor.width);
    let h = f64::from(monitor.height);
    for (px, py) in [
        (x + w / 2.0, y + h / 2.0),
        (x + 0.5, y + 0.5),
        (x + w - 0.5, y + 0.5),
        (x + 0.5, y + h - 0.5),
        (x + w - 0.5, y + h - 0.5),
    ] {
        if !available.iter().any(|other| {
            other.id != monitor.id
                && px >= f64::from(other.x)
                && px < f64::from(other.x) + f64::from(other.width)
                && py >= f64::from(other.y)
                && py < f64::from(other.y) + f64::from(other.height)
        }) {
            return win.set_fullscreen_on_monitor(tauri::PhysicalPosition::new(px, py));
        }
    }
    Err(tauri::Error::AssetNotFound(
        "stage display position is ambiguous".into(),
    ))
}

#[cfg(target_os = "linux")]
fn native_fullscreen(win: &tauri::WebviewWindow) -> bool {
    use gtk::prelude::*;
    win.gtk_window()
        .ok()
        .and_then(|window| window.window())
        .is_some_and(|window| window.state().contains(gtk::gdk::WindowState::FULLSCREEN))
}

#[cfg(not(target_os = "linux"))]
fn native_fullscreen(win: &tauri::WebviewWindow) -> bool {
    win.is_fullscreen().unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn set_capture_fullscreen(win: &tauri::WebviewWindow, fullscreen: bool) -> tauri::Result<()> {
    use gtk::prelude::*;
    let window = win.gtk_window()?;
    if fullscreen {
        window.fullscreen();
    } else {
        window.unfullscreen();
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn set_capture_fullscreen(win: &tauri::WebviewWindow, fullscreen: bool) -> tauri::Result<()> {
    win.set_fullscreen(fullscreen)
}

fn native_binding_matches(app: &AppHandle, status: &DisplayStatus) -> bool {
    let Some(win) = app.get_webview_window("stage") else {
        return false;
    };
    match status {
        DisplayStatus::Detached { .. } => !win.is_visible().unwrap_or(false),
        DisplayStatus::Attached { monitor } => {
            win.is_visible().unwrap_or(false)
                && native_fullscreen(&win)
                && win.current_monitor().ok().flatten().is_some_and(|current| {
                    current.position().x == monitor.x
                        && current.position().y == monitor.y
                        && current.size().width == monitor.width
                        && current.size().height == monitor.height
                })
        }
    }
}

/// Toggles fullscreen on the Stage window on whichever monitor it currently occupies (`F11` / double-click).
pub fn toggle_stage_fullscreen(app: &AppHandle) {
    if !app
        .state::<ShellState>()
        .stage_capture_open
        .load(Ordering::Relaxed)
    {
        return;
    }
    let Some(win) = app.get_webview_window("stage") else {
        return;
    };
    let is_fs = native_fullscreen(&win);
    if is_fs {
        let _ = set_capture_fullscreen(&win, false);
        let _ = win.set_decorations(false);
        let _ = win.set_cursor_visible(false);
    } else {
        let _ = win.set_cursor_visible(false);
        let _ = set_capture_fullscreen(&win, true);
    }
}

/// Exits fullscreen on the Stage window (`Escape` key), returning it to a normal movable window.
pub fn escape_stage_window(app: &AppHandle) {
    if !app
        .state::<ShellState>()
        .stage_capture_open
        .load(Ordering::Relaxed)
    {
        return;
    }
    let Some(win) = app.get_webview_window("stage") else {
        return;
    };
    if native_fullscreen(&win) {
        let _ = set_capture_fullscreen(&win, false);
        let _ = win.set_decorations(false);
        let _ = win.set_cursor_visible(false);
    }
}

pub fn set_stage_capture_window(app: &AppHandle, open: bool) -> tauri::Result<()> {
    let Some(win) = app.get_webview_window("stage") else {
        return Ok(());
    };
    let state = app.state::<ShellState>();
    if open {
        win.hide()?;
        set_capture_fullscreen(&win, false)?;
        win.set_decorations(false)?;
        win.set_cursor_visible(false)?;
        win.set_size(PhysicalSize::new(1280, 720))?;
        win.show()?;
        win.set_focus()?;
    } else {
        let status = state
            .display_manager
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .status()
            .clone();
        apply_stage_window_binding(app, &status)?;
    }
    state.stage_capture_open.store(open, Ordering::Relaxed);
    app.emit_to("booth", "stage:window-visibility", open)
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
        (changed, next)
    };
    if !state.stage_capture_open.load(Ordering::Relaxed)
        && (changed || emit_always || !native_binding_matches(app, &status))
        && let Err(err) = apply_stage_window_binding(app, &status)
        && (changed || emit_always)
    {
        let _ = app.emit_to("booth", "playback:error", format!("Stage display: {err}"));
    }
    if changed || emit_always {
        let _ = app.emit_to("booth", "stage:display-status", status);
    }
}

pub fn spawn_hotplug_watcher(app: AppHandle) {
    #[cfg(target_os = "linux")]
    {
        if let Some(display) = gtk::gdk::Display::default() {
            let attached = app.clone();
            display.connect_monitor_added(move |_, _| reconcile_and_sync(&attached, false));
            let detached = app.clone();
            display.connect_monitor_removed(move |_, _| reconcile_and_sync(&detached, false));
        }
    }
    std::thread::Builder::new()
        .name("stage-monitor-watch".to_string())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(250));
                let handle = app.clone();
                if app
                    .run_on_main_thread(move || reconcile_and_sync(&handle, false))
                    .is_err()
                {
                    break;
                }
            }
        })
        .ok();
}
