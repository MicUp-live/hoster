use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{SystemTime, UNIX_EPOCH};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use rusqlite::params;
use thiserror::Error;
use walkdir::WalkDir;

use crate::library::identity::{canonical_key, compute_song_id};
use crate::library::parser::parse_file_metadata_with_tag_source;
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
                EventKind::Modify(notify::event::ModifyKind::Name(_)) => {
                    for path in event.paths {
                        if path.exists() {
                            let _ = tx.send(WatchEvent::Changed(path));
                        } else {
                            let _ = tx.send(WatchEvent::Removed(path));
                        }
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
        "mp3" | "ogg" | "wav" | "flac" | "m4a" | "opus" => Some("audio"),
        _ => None,
    }
}

fn is_audio_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp3" | "ogg" | "wav" | "flac" | "m4a" | "opus"
    )
}

fn find_companion_audio(path: &Path) -> Option<PathBuf> {
    let parent = path.parent()?;
    let stem = path.file_stem()?.to_str()?;
    let entries = fs::read_dir(parent).ok()?;
    for entry in entries.flatten() {
        let candidate = entry.path();
        if let (Some(c_stem), Some(c_ext)) = (
            candidate.file_stem().and_then(|s| s.to_str()),
            candidate.extension().and_then(|s| s.to_str()),
        ) && c_stem.eq_ignore_ascii_case(stem)
            && is_audio_ext(c_ext)
        {
            return Some(candidate);
        }
    }
    None
}

fn find_companion_lyric_files(audio_path: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Some(parent) = audio_path.parent() else {
        return found;
    };
    let Some(stem) = audio_path.file_stem().and_then(|s| s.to_str()) else {
        return found;
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return found;
    };
    for entry in entries.flatten() {
        let candidate = entry.path();
        if let (Some(c_stem), Some(c_ext)) = (
            candidate.file_stem().and_then(|s| s.to_str()),
            candidate.extension().and_then(|s| s.to_str()),
        ) && c_stem.eq_ignore_ascii_case(stem)
            && matches!(c_ext.to_ascii_lowercase().as_str(), "cdg" | "lrc")
        {
            found.push(candidate);
        }
    }
    found
}

/// Canonicalizes a path even if the leaf file has already been deleted by
/// canonicalizing its existing parent directory and re-attaching the filename.
fn canonicalize_maybe_missing(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(canon_parent) = parent.canonicalize()
    {
        return canon_parent.join(name);
    }
    path.to_path_buf()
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

fn build_new_track(
    root_id: i64,
    display_path: &Path,
    tag_source_path: &Path,
    fmt: &str,
) -> NewTrack {
    let (mtime_ns, file_size) = file_mtime_and_size(display_path);
    let meta = parse_file_metadata_with_tag_source(display_path, tag_source_path);
    let song_id = compute_song_id(
        &meta.artist,
        &meta.title,
        &meta.genre,
        &meta.disc,
        "",
        &meta.brand,
    );
    let canon = canonical_key(&meta.artist, &meta.title);

    NewTrack {
        root_id: Some(root_id),
        song_id,
        canonical_key: canon,
        file_path: display_path.to_string_lossy().into_owned(),
        format: fmt.to_string(),
        artist: meta.artist,
        title: meta.title,
        genre: meta.genre,
        disc: meta.disc,
        brand: meta.brand,
        mtime_ns,
        file_size,
    }
}

fn build_tracks_parallel(
    root_id: i64,
    pending: &[(PathBuf, PathBuf, &'static str)],
) -> Vec<NewTrack> {
    if pending.len() <= 1 {
        return pending
            .iter()
            .map(|(p, tag, fmt)| build_new_track(root_id, p, tag, fmt))
            .collect();
    }
    let workers = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(4)
        .min(pending.len());
    let next_idx = AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel();
    std::thread::scope(|s| {
        for _ in 0..workers {
            let tx = tx.clone();
            let next_idx = &next_idx;
            s.spawn(move || {
                loop {
                    let i = next_idx.fetch_add(1, Ordering::Relaxed);
                    if i >= pending.len() {
                        break;
                    }
                    let (path, tag_src, fmt) = &pending[i];
                    let _ = tx.send(build_new_track(root_id, path, tag_src, fmt));
                }
            });
        }
        drop(tx);
        rx.into_iter().collect()
    })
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

    // Single pass: collect candidate files, paired lyric stems, and audio stem->path map (O(1) lookup).
    let mut all_files = Vec::new();
    let mut paired_stems: HashSet<(PathBuf, String)> = HashSet::new();
    let mut audio_by_stem: HashMap<(PathBuf, String), PathBuf> = HashMap::new();
    let mut errored_dirs: Vec<PathBuf> = Vec::new();
    let mut unpathed_walk_error = false;

    for res in WalkDir::new(&canonical_root).follow_links(false) {
        let entry = match res {
            Ok(e) => e,
            Err(err) => {
                if let Some(p) = err.path() {
                    errored_dirs.push(p.to_path_buf());
                } else {
                    unpathed_walk_error = true;
                }
                continue;
            }
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.into_path();
        let Some(fmt) = classify_media_format(&path) else {
            continue;
        };
        if let (Some(parent), Some(stem)) =
            (path.parent(), path.file_stem().and_then(|s| s.to_str()))
        {
            let key = (parent.to_path_buf(), stem.to_ascii_lowercase());
            if fmt == "cdg_pair" || fmt == "audio_lrc" {
                paired_stems.insert(key);
            } else if fmt == "audio" {
                audio_by_stem.entry(key).or_insert_with(|| path.clone());
            }
        }
        all_files.push((path, fmt));
    }

    let mut report = ScanReport {
        root_id,
        ..Default::default()
    };
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut pending: Vec<(PathBuf, PathBuf, &'static str)> = Vec::new();

    for (path, fmt) in all_files {
        let stem_key = path.parent().and_then(|p| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .map(|s| (p.to_path_buf(), s.to_ascii_lowercase()))
        });

        if fmt == "audio"
            && let Some(ref key) = stem_key
            && paired_stems.contains(key)
        {
            continue;
        }

        let tag_source: PathBuf = if fmt == "cdg_pair" || fmt == "audio_lrc" {
            let Some(ref key) = stem_key else {
                continue;
            };
            let Some(audio_path) = audio_by_stem.get(key) else {
                continue;
            };
            audio_path.clone()
        } else {
            path.clone()
        };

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

        pending.push((path, tag_source, fmt));
    }

    let to_upsert = build_tracks_parallel(root_id, &pending);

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
                duration_ms = CASE WHEN tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size THEN NULL ELSE tracks.duration_ms END,
                integrated_lufs = CASE WHEN tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size THEN NULL ELSE tracks.integrated_lufs END,
                true_peak_dbtp = CASE WHEN tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size THEN NULL ELSE tracks.true_peak_dbtp END,
                lead_in_ms = CASE WHEN tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size THEN NULL ELSE tracks.lead_in_ms END,
                tail_out_ms = CASE WHEN tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size THEN NULL ELSE tracks.tail_out_ms END,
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

    if !unpathed_walk_error {
        for (old_path, &(_, _, was_avail)) in &existing {
            if !seen_paths.contains(old_path)
                && was_avail
                && !errored_dirs
                    .iter()
                    .any(|d| Path::new(old_path).starts_with(d))
            {
                tx.execute(
                    "UPDATE tracks SET is_available = 0 WHERE file_path = ?1",
                    params![old_path],
                )?;
                report.marked_unavailable += 1;
            }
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

fn refresh_root_track_count(store: &Store, root_id: i64) -> Result<(), ScanError> {
    store.conn().execute(
        "UPDATE library_roots
         SET track_count = (SELECT COUNT(*) FROM tracks WHERE root_id = ?1 AND is_available = 1)
         WHERE id = ?1",
        params![root_id],
    )?;
    Ok(())
}

/// Applies a single incremental filesystem watch event to the SQLite store,
/// handling canonical path resolution and `.cdg`/`.lrc` <-> companion audio symmetry.
pub fn apply_watch_event(
    store: &Store,
    root_id: i64,
    event: &WatchEvent,
) -> Result<bool, ScanError> {
    let root_canon: Option<PathBuf> = store
        .conn()
        .query_row(
            "SELECT path FROM library_roots WHERE id = ?1",
            params![root_id],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .map(|p| {
            PathBuf::from(&p)
                .canonicalize()
                .unwrap_or_else(|_| PathBuf::from(p))
        });
    let mut mutated = false;

    match event {
        WatchEvent::Removed(raw_path) => {
            let path = canonicalize_maybe_missing(raw_path);
            if let Some(ref root) = root_canon
                && !path.starts_with(root)
            {
                return Ok(false);
            }
            let path_str = path.to_string_lossy();
            if store.mark_track_unavailable(&path_str)? > 0 {
                mutated = true;
            }
            // If an audio file was removed, any sibling .cdg/.lrc pair without another audio file is now unavailable.
            match classify_media_format(&path) {
                Some("audio") => {
                    for lyric_path in find_companion_lyric_files(&path) {
                        if find_companion_audio(&lyric_path).is_none() {
                            let lyric_canon = canonicalize_maybe_missing(&lyric_path);
                            if store.mark_track_unavailable(&lyric_canon.to_string_lossy())? > 0 {
                                mutated = true;
                            }
                        }
                    }
                }
                Some("cdg_pair" | "audio_lrc") => {
                    // Re-index surviving companion audio if no other lyric file claims it.
                    if let Some(audio_path) = find_companion_audio(&path) {
                        let audio_canon = canonicalize_maybe_missing(&audio_path);
                        if root_canon
                            .as_ref()
                            .is_none_or(|r| audio_canon.starts_with(r))
                            && find_companion_lyric_files(&audio_canon).is_empty()
                        {
                            let track =
                                build_new_track(root_id, &audio_canon, &audio_canon, "audio");
                            store.upsert_track(&track)?;
                            mutated = true;
                        }
                    }
                }
                _ => {}
            }
        }
        WatchEvent::Changed(raw_path) => {
            let path = canonicalize_maybe_missing(raw_path);
            if let Some(ref root) = root_canon
                && !path.starts_with(root)
            {
                return Ok(false);
            }
            if !path.is_file() {
                if store.mark_track_unavailable(&path.to_string_lossy())? > 0 {
                    mutated = true;
                }
            } else if let Some(fmt) = classify_media_format(&path) {
                match fmt {
                    "audio" => {
                        let companions = find_companion_lyric_files(&path);
                        if companions.is_empty() {
                            let track = build_new_track(root_id, &path, &path, fmt);
                            store.upsert_track(&track)?;
                            mutated = true;
                        } else {
                            // Companion .cdg/.lrc owns the logical track; retire any standalone audio row.
                            store.mark_track_unavailable(&path.to_string_lossy())?;
                            for lyric_path in companions {
                                let lyric_canon = canonicalize_maybe_missing(&lyric_path);
                                if let Some(lyric_fmt) = classify_media_format(&lyric_canon) {
                                    let track =
                                        build_new_track(root_id, &lyric_canon, &path, lyric_fmt);
                                    store.upsert_track(&track)?;
                                    mutated = true;
                                }
                            }
                        }
                    }
                    "cdg_pair" | "audio_lrc" => {
                        if let Some(audio_path) = find_companion_audio(&path) {
                            let audio_canon = canonicalize_maybe_missing(&audio_path);
                            if let Some(ref root) = root_canon
                                && !audio_canon.starts_with(root)
                            {
                                return Ok(false);
                            }
                            store.mark_track_unavailable(&audio_canon.to_string_lossy())?;
                            let track = build_new_track(root_id, &path, &audio_canon, fmt);
                            store.upsert_track(&track)?;
                            mutated = true;
                        }
                    }
                    _ => {
                        let track = build_new_track(root_id, &path, &path, fmt);
                        store.upsert_track(&track)?;
                        mutated = true;
                    }
                }
            }
        }
    }

    if mutated {
        refresh_root_track_count(store, root_id)?;
    }
    Ok(mutated)
}
