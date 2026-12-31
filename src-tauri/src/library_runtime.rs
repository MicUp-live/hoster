use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};
use std::time::{Duration, Instant};

use hoster_core::library::scanner::{LibraryWatcher, apply_watch_event, scan_root};
use hoster_core::library::search::{SearchIndex, SongGroup};
use hoster_core::media::analysis::{AnalysisConfig, analyze_pcm};
use hoster_core::media::cdg::CdgPlayer;
use hoster_core::media::decoder::{decode_audio_bytes, decode_audio_file};
use hoster_core::media::lrc::LrcDocument;
use hoster_core::media::zip_archive::load_cdg_zip_from_path;
use hoster_core::store::{Store, TrackRecord};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

use crate::ShellState;
use crate::commands::require_booth;
use hoster_core::media::find_companion_audio;

#[derive(Debug, Clone, Serialize)]
pub struct LibraryScanProgress {
    pub root_path: String,
    pub phase: String,
    pub discovered: usize,
    pub indexed: usize,
    pub analyzed: usize,
    pub total_to_analyze: usize,
}

pub(crate) fn rebuild_search_index(app: &AppHandle, store: &Store) -> Result<(), String> {
    let state = app.state::<ShellState>();
    let generation = state.search_generation.fetch_add(1, Ordering::Relaxed) + 1;
    let tracks = store.list_tracks().map_err(|e| e.to_string())?;
    let brands = store.list_brand_preferences().map_err(|e| e.to_string())?;
    let candidate = SearchIndex::build(tracks, &brands);
    let mut current = state.search_index.lock().unwrap_or_else(|e| e.into_inner());
    if generation > current.0 {
        let previous = std::mem::replace(&mut *current, (generation, candidate));
        drop(current);
        drop(previous);
    }
    Ok(())
}

fn analyze_single_track(track: &TrackRecord) -> Option<(u64, f64, f64, u64, u64)> {
    let path = Path::new(&track.file_path);
    let (decoded, first_lyric_ms, last_lyric_ms) = match track.format.as_str() {
        "cdg_zip" => {
            let zip = load_cdg_zip_from_path(path).ok()?;
            let dec = decode_audio_bytes(zip.audio_bytes, Some(&zip.audio_ext)).ok()?;
            let cdg = CdgPlayer::from_bytes(&zip.cdg_bytes);
            (dec, cdg.first_draw_ms(), cdg.last_draw_ms())
        }
        "cdg_pair" => {
            let cdg_bytes = fs::read(path).ok()?;
            let audio_path = find_companion_audio(path)?;
            let dec = decode_audio_file(&audio_path).ok()?;
            let cdg = CdgPlayer::from_bytes(&cdg_bytes);
            (dec, cdg.first_draw_ms(), cdg.last_draw_ms())
        }
        "audio_lrc" => {
            let lrc_text = fs::read_to_string(path).ok()?;
            let lrc = LrcDocument::parse(&lrc_text);
            let audio_path = find_companion_audio(path)?;
            let dec = decode_audio_file(&audio_path).ok()?;
            (dec, lrc.first_lyric_ms(), lrc.last_lyric_ms())
        }
        _ => {
            let dec = decode_audio_file(path).ok()?;
            (dec, None, None)
        }
    };

    let transitions =
        hoster_core::profile::CustomizationProfile::default_dark_sticker().transitions;
    let cfg = AnalysisConfig::from_transitions(&transitions, first_lyric_ms, last_lyric_ms);
    let analysis = analyze_pcm(&decoded, &cfg).ok()?;
    Some((
        analysis.duration_ms,
        analysis.integrated_lufs,
        analysis.true_peak_dbtp,
        analysis.lead_in_ms,
        analysis.tail_out_ms,
    ))
}

/// Spawns the incremental filesystem watcher for all `library_roots` using its own
/// WAL SQLite connection so UI/IPC and audio never block (US01).
pub fn spawn_library_watcher(app: AppHandle, db_path: Option<PathBuf>) -> mpsc::Sender<()> {
    let (reload_tx, reload_rx) = mpsc::channel::<()>();
    let Some(path) = db_path else {
        return reload_tx;
    };

    let _ = std::thread::Builder::new()
        .name("library-fs-watcher".to_string())
        .spawn(move || {
            let Ok(bg_store) = Store::open(&path) else {
                return;
            };
            let mut roots_meta: Vec<(i64, PathBuf)> = Vec::new();
            let mut watcher: Option<LibraryWatcher> = None;

            let reload = |store: &Store,
                          roots_out: &mut Vec<(i64, PathBuf)>,
                          watcher_out: &mut Option<LibraryWatcher>| {
                let roots = store.list_library_roots().unwrap_or_default();
                roots_out.clear();
                let mut valid_paths = Vec::new();
                for r in roots {
                    let p = PathBuf::from(&r.path);
                    if p.is_dir() {
                        roots_out.push((r.id, p.clone()));
                        valid_paths.push(p);
                    }
                }
                *watcher_out = if valid_paths.is_empty() {
                    None
                } else {
                    LibraryWatcher::watch_roots(&valid_paths).ok()
                };
            };

            reload(&bg_store, &mut roots_meta, &mut watcher);
            let mut pending: HashMap<PathBuf, hoster_core::library::scanner::WatchEvent> =
                HashMap::new();
            let mut first_pending_at: Option<Instant> = None;
            let mut last_event_at: Option<Instant> = None;

            loop {
                let mut need_reload = false;
                while reload_rx.try_recv().is_ok() {
                    need_reload = true;
                }
                if need_reload {
                    reload(&bg_store, &mut roots_meta, &mut watcher);
                }

                let now = Instant::now();
                if let Some(ref w) = watcher {
                    while let Ok(ev) = w.receiver().try_recv() {
                        let ev_path = match &ev {
                            hoster_core::library::scanner::WatchEvent::Changed(p)
                            | hoster_core::library::scanner::WatchEvent::Removed(p) => p.clone(),
                        };
                        pending.insert(ev_path, ev);
                        first_pending_at.get_or_insert(now);
                        last_event_at = Some(now);
                    }
                }

                // Debounce bursts (e.g. bulk folder copy): flush after 300ms quiet or 2s max wait.
                let should_flush = !pending.is_empty()
                    && (last_event_at
                        .is_some_and(|t| now.duration_since(t) >= Duration::from_millis(300))
                        || first_pending_at
                            .is_some_and(|t| now.duration_since(t) >= Duration::from_secs(2)));
                if should_flush {
                    let mut any_mutated = false;
                    for (ev_path, ev) in pending.drain() {
                        let owner = roots_meta
                            .iter()
                            .filter(|(_, root_p)| ev_path.starts_with(root_p))
                            .max_by_key(|(_, root_p)| root_p.as_os_str().len())
                            .map(|(id, _)| *id);
                        if let Some(root_id) = owner
                            && apply_watch_event(&bg_store, root_id, &ev).unwrap_or(false)
                        {
                            any_mutated = true;
                        }
                    }
                    first_pending_at = None;
                    last_event_at = None;
                    if any_mutated {
                        match rebuild_search_index(&app, &bg_store) {
                            Ok(()) => {
                                let _ = app.emit_to("booth", "booth:snapshot-updated", ());
                            }
                            Err(error) => {
                                let _ = app.emit_to("booth", "playback:error", error);
                            }
                        }
                    }
                }

                std::thread::sleep(Duration::from_millis(150));
            }
        });

    reload_tx
}

#[tauri::command]
pub async fn scan_library_root_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    root_path: String,
) -> Result<usize, String> {
    require_booth(&window)?;
    let trimmed = root_path.trim().to_string();
    if trimmed.is_empty() {
        return Err("library root path is empty".to_string());
    }
    let db_path = state.db_path.clone();
    let app_clone = app.clone();
    let reload_tx = state.watcher_reload_tx.clone();

    let indexed = tauri::async_runtime::spawn_blocking(move || -> Result<usize, String> {
        let Some(db) = db_path else {
            return Err("persistent SQLite store unavailable for background scan".to_string());
        };
        let mut bg_store = Store::open(&db).map_err(|e| e.to_string())?;
        let _ = app_clone.emit_to(
            "booth",
            "library:scan-progress",
            LibraryScanProgress {
                root_path: trimmed.clone(),
                phase: "scanning".to_string(),
                discovered: 0,
                indexed: 0,
                analyzed: 0,
                total_to_analyze: 0,
            },
        );

        let report = scan_root(&mut bg_store, Path::new(&trimmed)).map_err(|e| e.to_string())?;
        let _ = reload_tx.send(());
        rebuild_search_index(&app_clone, &bg_store)?;
        let _ = app_clone.emit_to("booth", "booth:snapshot-updated", ());

        // Background EBU R128 + silence analysis for newly scanned tracks missing loudness metadata.
        let unanalyzed: Vec<TrackRecord> = bg_store
            .list_tracks()
            .unwrap_or_default()
            .into_iter()
            .filter(|t| {
                t.root_id == Some(report.root_id) && t.is_available && t.integrated_lufs.is_none()
            })
            .collect();
        let total = unanalyzed.len();
        let mut removed_failed = 0usize;
        if total > 0 {
            // Reserve one core so booth UI and real-time audio stay responsive during large scans.
            let workers = std::thread::available_parallelism()
                .map(std::num::NonZeroUsize::get)
                .unwrap_or(4)
                .saturating_sub(1)
                .max(1)
                .min(total);
            let next_idx = AtomicUsize::new(0);
            let (tx, rx) = mpsc::channel();
            std::thread::scope(|s| {
                for _ in 0..workers {
                    let tx = tx.clone();
                    let next_idx = &next_idx;
                    let tracks = &unanalyzed;
                    s.spawn(move || {
                        loop {
                            let i = next_idx.fetch_add(1, Ordering::Relaxed);
                            if i >= tracks.len() {
                                break;
                            }
                            let res =
                                catch_unwind(AssertUnwindSafe(|| analyze_single_track(&tracks[i])))
                                    .ok()
                                    .flatten();
                            let _ = tx.send((tracks[i].id, tracks[i].file_path.clone(), res));
                        }
                    });
                }
                drop(tx);
                for (completed, (track_id, file_path, analysis)) in rx.into_iter().enumerate() {
                    if let Some((dur, lufs, peak, lead, tail)) = analysis {
                        let _ =
                            bg_store.update_track_analysis(track_id, dur, lufs, peak, lead, tail);
                    } else if !Path::new(&trimmed).is_dir() || !Path::new(&file_path).exists() {
                        // Preserve history if an external drive or file vanished mid-scan.
                        if bg_store.mark_track_unavailable(&file_path).unwrap_or(0) > 0 {
                            removed_failed += 1;
                        }
                    }
                    if completed % 5 == 0 || completed + 1 == total {
                        let _ = app_clone.emit_to(
                            "booth",
                            "library:scan-progress",
                            LibraryScanProgress {
                                root_path: trimmed.clone(),
                                phase: "analyzing".to_string(),
                                discovered: report.discovered,
                                indexed: report.indexed,
                                analyzed: completed + 1,
                                total_to_analyze: total,
                            },
                        );
                    }
                }
            });
            if removed_failed > 0 {
                let _ = bg_store.refresh_library_root_track_count(report.root_id);
            }
            rebuild_search_index(&app_clone, &bg_store)?;
        }

        let valid_indexed = report.indexed.saturating_sub(removed_failed);
        let _ = app_clone.emit_to(
            "booth",
            "library:scan-progress",
            LibraryScanProgress {
                root_path: trimmed,
                phase: "done".to_string(),
                discovered: report.discovered,
                indexed: valid_indexed,
                analyzed: total,
                total_to_analyze: total,
            },
        );
        let _ = app_clone.emit_to("booth", "booth:snapshot-updated", ());
        Ok(valid_indexed)
    })
    .await
    .map_err(|e| e.to_string())??;

    Ok(indexed)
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
    Ok(index.1.search(&query, limit.unwrap_or(50)))
}

#[tauri::command]
pub async fn set_brand_preferences_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    brands: Vec<String>,
) -> Result<(), String> {
    require_booth(&window)?;
    let path = state
        .db_path
        .clone()
        .ok_or("persistent SQLite store unavailable")?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut store = Store::open(path).map_err(|e| e.to_string())?;
        store
            .set_brand_preferences(&brands)
            .map_err(|e| e.to_string())?;
        rebuild_search_index(&app, &store)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn remove_library_root_cmd(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, ShellState>,
    root_id: i64,
) -> Result<(), String> {
    require_booth(&window)?;
    let path = state
        .db_path
        .clone()
        .ok_or("persistent SQLite store unavailable")?;
    let handle = app.clone();
    let reload = state.watcher_reload_tx.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut store = Store::open(path).map_err(|e| e.to_string())?;
        store
            .remove_library_root(root_id)
            .map_err(|e| e.to_string())?;
        let _ = reload.send(());
        rebuild_search_index(&handle, &store)
    })
    .await
    .map_err(|e| e.to_string())??;
    let _ = app.emit_to("booth", "booth:snapshot-updated", ());
    Ok(())
}

/// Opens a native OS folder picker dialog off the main thread without pulling extra GUI crates.
#[tauri::command]
pub async fn pick_folder_cmd(
    window: WebviewWindow,
    title: Option<String>,
) -> Result<Option<String>, String> {
    require_booth(&window)?;
    let dialog_title = title.unwrap_or_else(|| "Select Folder".to_string());
    tauri::async_runtime::spawn_blocking(move || pick_folder_native(&dialog_title))
        .await
        .map_err(|e| e.to_string())?
}

type PickerSlot = Mutex<Option<Child>>;
static ACTIVE_PICKERS: OnceLock<Mutex<Vec<Weak<PickerSlot>>>> = OnceLock::new();
static PICKERS_SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

fn active_pickers() -> &'static Mutex<Vec<Weak<PickerSlot>>> {
    ACTIVE_PICKERS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Latches picker shutdown and immediately terminates any open native folder-picker
/// subprocess during app shutdown so dialogs never outlive Hoster.
pub fn kill_active_pickers() {
    PICKERS_SHUTTING_DOWN.store(true, Ordering::Release);
    let live: Vec<Arc<PickerSlot>> = {
        let mut list = active_pickers().lock().unwrap_or_else(|e| e.into_inner());
        let upgraded: Vec<_> = list.iter().filter_map(Weak::upgrade).collect();
        list.retain(|w| w.strong_count() > 0);
        upgraded
    };
    for slot_arc in live {
        let mut slot = slot_arc.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = slot.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn run_tracked_picker(cmd: &mut Command) -> std::io::Result<Output> {
    if PICKERS_SHUTTING_DOWN.load(Ordering::Acquire) {
        return Err(std::io::Error::other("picker shutting down"));
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let slot = Arc::new(Mutex::new(Some(child)));
    {
        let mut list = active_pickers().lock().unwrap_or_else(|e| e.into_inner());
        if PICKERS_SHUTTING_DOWN.load(Ordering::Acquire) {
            drop(list);
            if let Some(mut c) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            return Err(std::io::Error::other("picker shutting down"));
        }
        list.retain(|w| w.strong_count() > 0);
        list.push(Arc::downgrade(&slot));
    }
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let mut stdout = Vec::new();
    if let Some(mut pipe) = stdout_pipe {
        let _ = pipe.read_to_end(&mut stdout);
    }
    let stderr = stderr_handle.join().unwrap_or_default();
    let status = match slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
        Some(mut child) => child.wait()?,
        None => return Err(std::io::Error::other("picker terminated during shutdown")),
    };
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn pick_folder_native(title: &str) -> Result<Option<String>, String> {
    #[cfg(target_os = "linux")]
    {
        match run_tracked_picker(Command::new("zenity").args([
            "--file-selection",
            "--directory",
            "--title",
            title,
        ])) {
            Ok(out) => {
                if out.status.success() {
                    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    return Ok((!p.is_empty()).then_some(p));
                }
                return Ok(None);
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => {}
        }
        match run_tracked_picker(Command::new("kdialog").args([
            "--getexistingdirectory",
            ".",
            "--title",
            title,
        ])) {
            Ok(out) => {
                if out.status.success() {
                    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    return Ok((!p.is_empty()).then_some(p));
                }
                return Ok(None);
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => {}
        }
        Err(
            "no native folder picker found (install zenity or kdialog, or type path manually)"
                .to_string(),
        )
    }
    #[cfg(target_os = "macos")]
    {
        let out = run_tracked_picker(Command::new("osascript").args([
            "-e",
            "on run argv",
            "-e",
            "POSIX path of (choose folder with prompt (item 1 of argv))",
            "-e",
            "end run",
            "--",
            title,
        ]))
        .map_err(|e| e.to_string())?;
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!p.is_empty()).then_some(p));
        }
        Ok(None)
    }
    #[cfg(target_os = "windows")]
    {
        let ps = "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; if ($env:HOSTER_PICKER_TITLE) { $d.Description = $env:HOSTER_PICKER_TITLE }; if ($d.ShowDialog() -eq 'OK') { $d.SelectedPath }";
        let out = run_tracked_picker(
            Command::new("powershell")
                .args(["-NoProfile", "-STA", "-Command", ps])
                .env("HOSTER_PICKER_TITLE", title),
        )
        .map_err(|e| e.to_string())?;
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!p.is_empty()).then_some(p));
        }
        Ok(None)
    }
}
