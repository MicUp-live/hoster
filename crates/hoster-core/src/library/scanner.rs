use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{SystemTime, UNIX_EPOCH};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use rusqlite::params;
use thiserror::Error;
use walkdir::WalkDir;

use crate::library::identity::{canonical_key, compute_song_id};
use crate::library::parser::parse_file_metadata;
use crate::store::{NewTrack, Store, StoreError};

#[derive(Debug, Error)]
pub enum ScanError {
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("watcher error: {0}")]
    Notify(#[from] notify::Error),
    #[error("library root does not exist or is not a directory: {0}")]
    InvalidRoot(PathBuf),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub root_id: i64,
    pub discovered: usize,
    pub indexed: usize,
    pub skipped_unchanged: usize,
    pub marked_unavailable: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchEvent {
    Changed(PathBuf),
    Removed(PathBuf),
}

pub struct LibraryWatcher {
    _watcher: RecommendedWatcher,
    rx: mpsc::Receiver<WatchEvent>,
}

impl LibraryWatcher {
    pub fn watch_roots(roots: &[PathBuf]) -> Result<Self, ScanError> {
        let (tx, rx) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            let Ok(event) = res else {
                return;
            };
            match event.kind {
                EventKind::Remove(_) => {
                    for path in event.paths {
                        let _ = tx.send(WatchEvent::Removed(path));
                    }
                }
                EventKind::Create(_) | EventKind::Modify(_) => {
                    for path in event.paths {
                        let _ = tx.send(WatchEvent::Changed(path));
                    }
                }
                _ => {}
            }
        })?;

        for root in roots {
            watcher.watch(root, RecursiveMode::Recursive)?;
        }
        Ok(Self {
            _watcher: watcher,
            rx,
        })
    }

    #[must_use]
    pub fn receiver(&self) -> &mpsc::Receiver<WatchEvent> {
        &self.rx
    }
}

/// Classifies a media file path into its hoster format identifier, if supported.
#[must_use]
pub fn classify_media_format(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "zip" => Some("cdg_zip"),
        "cdg" => Some("cdg_pair"),
        "lrc" => Some("audio_lrc"),
        "mp4" | "webm" | "mkv" => Some("video"),
        "mp3" | "ogg" | "wav" | "flac" | "m4a" => Some("audio"),
        _ => None,
    }
}

fn has_companion_audio(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let stem_lower = stem.to_ascii_lowercase();
    let Ok(entries) = fs::read_dir(parent) else {
        return false;
    };
    for entry in entries.flatten() {
        let candidate = entry.path();
        let Some(c_stem) = candidate.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(c_ext) = candidate.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        if c_stem.eq_ignore_ascii_case(&stem_lower)
            && matches!(
                c_ext.to_ascii_lowercase().as_str(),
                "mp3" | "ogg" | "wav" | "flac" | "m4a"
            )
        {
            return true;
        }
    }
    false
}

fn file_mtime_and_size(path: &Path) -> (i64, i64) {
    let Ok(meta) = fs::metadata(path) else {
        return (0, 0);
    };
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0);
    let size = meta.len().min(i64::MAX as u64) as i64;
    (mtime_ns, size)
}

fn unix_epoch_secs_str() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_else(|_| "0".to_string())
}

/// Recursively scans a library root, indexing new/modified karaoke tracks and
/// flagging missing tracks `is_available = false` without deleting history.
pub fn scan_root(store: &mut Store, root_path: &Path) -> Result<ScanReport, ScanError> {
    if !root_path.is_dir() {
        return Err(ScanError::InvalidRoot(root_path.to_path_buf()));
    }

    let canonical_root = root_path
        .canonicalize()
        .unwrap_or_else(|_| root_path.to_path_buf());
    let root_str = canonical_root.to_string_lossy().into_owned();
    let root_id = store.upsert_library_root(&root_str)?;

    // Snapshot existing (file_path -> (mtime_ns, file_size, is_available)) under this root.
    let mut existing: HashMap<String, (i64, i64, bool)> = HashMap::new();
    {
        let mut stmt = store.conn().prepare(
            "SELECT file_path, mtime_ns, file_size, is_available FROM tracks WHERE root_id = ?1",
        )?;
        let rows = stmt.query_map(params![root_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)? != 0,
            ))
        })?;
        for row in rows {
            let (path, mtime, size, avail) = row?;
            existing.insert(path, (mtime, size, avail));
        }
    }

    // First pass: discover candidate files and track paired stems so sibling audio isn't duplicated.
    let mut all_files = Vec::new();
    let mut paired_stems: HashSet<(PathBuf, String)> = HashSet::new();
    for entry in WalkDir::new(&canonical_root)
        .follow_links(false)
        .into_iter()
        .flatten()
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.into_path();
        let Some(fmt) = classify_media_format(&path) else {
            continue;
        };
        if (fmt == "cdg_pair" || fmt == "audio_lrc")
            && let Some(parent) = path.parent()
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            paired_stems.insert((parent.to_path_buf(), stem.to_ascii_lowercase()));
        }
        all_files.push((path, fmt));
    }

    let mut report = ScanReport {
        root_id,
        ..Default::default()
    };
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut to_upsert: Vec<NewTrack> = Vec::new();

    for (path, fmt) in all_files {
        if fmt == "audio"
            && let Some(parent) = path.parent()
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && paired_stems.contains(&(parent.to_path_buf(), stem.to_ascii_lowercase()))
        {
            continue;
        }
        if (fmt == "cdg_pair" || fmt == "audio_lrc") && !has_companion_audio(&path) {
            continue;
        }

        let path_str = path.to_string_lossy().into_owned();
        seen_paths.insert(path_str.clone());
        report.discovered += 1;

        let (mtime_ns, file_size) = file_mtime_and_size(&path);
        if let Some(&(prev_mtime, prev_size, prev_avail)) = existing.get(&path_str)
            && prev_mtime == mtime_ns
            && prev_size == file_size
            && prev_avail
        {
            report.skipped_unchanged += 1;
            continue;
        }

        let meta = parse_file_metadata(&path);
        let song_id = compute_song_id(
            &meta.artist,
            &meta.title,
            &meta.genre,
            &meta.disc,
            "",
            &meta.brand,
        );
        let canon = canonical_key(&meta.artist, &meta.title);

        to_upsert.push(NewTrack {
            root_id: Some(root_id),
            song_id,
            canonical_key: canon,
            file_path: path_str,
            format: fmt.to_string(),
            artist: meta.artist,
            title: meta.title,
            genre: meta.genre,
            disc: meta.disc,
            brand: meta.brand,
            mtime_ns,
            file_size,
        });
    }

    let tx = store.conn_mut().transaction()?;
    for track in &to_upsert {
        tx.execute(
            "INSERT INTO tracks (
                root_id, song_id, canonical_key, file_path, format,
                artist, title, genre, disc, brand, mtime_ns, file_size, is_available
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 1)
             ON CONFLICT(file_path) DO UPDATE SET
                root_id = excluded.root_id,
                song_id = excluded.song_id,
                canonical_key = excluded.canonical_key,
                format = excluded.format,
                artist = excluded.artist,
                title = excluded.title,
                genre = excluded.genre,
                disc = excluded.disc,
                brand = excluded.brand,
                mtime_ns = excluded.mtime_ns,
                file_size = excluded.file_size,
                is_available = 1",
            params![
                track.root_id,
                track.song_id,
                track.canonical_key,
                track.file_path,
                track.format,
                track.artist,
                track.title,
                track.genre,
                track.disc,
                track.brand,
                track.mtime_ns,
                track.file_size,
            ],
        )?;
        report.indexed += 1;
    }

    for (old_path, &(_, _, was_avail)) in &existing {
        if !seen_paths.contains(old_path) && was_avail {
            tx.execute(
                "UPDATE tracks SET is_available = 0 WHERE file_path = ?1",
                params![old_path],
            )?;
            report.marked_unavailable += 1;
        }
    }

    tx.execute(
        "UPDATE library_roots
         SET last_scanned_at = ?1, scan_status = 'ready', track_count = ?2
         WHERE id = ?3",
        params![unix_epoch_secs_str(), report.discovered as i64, root_id],
    )?;
    tx.commit()?;

    Ok(report)
}

/// Applies a single incremental filesystem watch event to the SQLite store.
pub fn apply_watch_event(
    store: &Store,
    root_id: i64,
    event: &WatchEvent,
) -> Result<bool, ScanError> {
    match event {
        WatchEvent::Removed(path) => {
            let path_str = path.to_string_lossy();
            let changed = store.mark_track_unavailable(&path_str)?;
            Ok(changed > 0)
        }
        WatchEvent::Changed(path) => {
            if !path.is_file() {
                let path_str = path.to_string_lossy();
                let changed = store.mark_track_unavailable(&path_str)?;
                return Ok(changed > 0);
            }
            let Some(fmt) = classify_media_format(path) else {
                return Ok(false);
            };
            if (fmt == "cdg_pair" || fmt == "audio_lrc") && !has_companion_audio(path) {
                return Ok(false);
            }
            let canonical_path = path.canonicalize().unwrap_or_else(|_| path.clone());
            let (mtime_ns, file_size) = file_mtime_and_size(&canonical_path);
            let meta = parse_file_metadata(&canonical_path);
            let song_id = compute_song_id(
                &meta.artist,
                &meta.title,
                &meta.genre,
                &meta.disc,
                "",
                &meta.brand,
            );
            let canon = canonical_key(&meta.artist, &meta.title);
            store.upsert_track(&NewTrack {
                root_id: Some(root_id),
                song_id,
                canonical_key: canon,
                file_path: canonical_path.to_string_lossy().into_owned(),
                format: fmt.to_string(),
                artist: meta.artist,
                title: meta.title,
                genre: meta.genre,
                disc: meta.disc,
                brand: meta.brand,
                mtime_ns,
                file_size,
            })?;
            Ok(true)
        }
    }
}
