pub mod analysis;
pub mod cdg;
pub mod decoder;
pub mod lrc;
pub mod zip_archive;

use std::fs;
use std::path::{Path, PathBuf};

pub fn media_path_available(path: &Path, format: &str) -> bool {
    path.is_file()
        && (!matches!(format, "cdg_pair" | "audio_lrc") || find_companion_audio(path).is_some())
}

pub fn find_companion_audio(path: &Path) -> Option<PathBuf> {
    let (parent, stem) = (path.parent()?, path.file_stem()?.to_str()?);
    let mut matches: Vec<(u8, PathBuf)> = fs::read_dir(parent)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter_map(|p| {
            let s = p.file_stem().and_then(|x| x.to_str())?;
            if !s.eq_ignore_ascii_case(stem) {
                return None;
            }
            let ext = p.extension().and_then(|x| x.to_str())?.to_ascii_lowercase();
            let prio = match ext.as_str() {
                "flac" => 0,
                "wav" => 1,
                "m4a" => 2,
                "mp3" => 3,
                "ogg" => 4,
                "opus" => 5,
                _ => return None,
            };
            p.is_file().then_some((prio, p))
        })
        .collect();
    matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    matches.into_iter().next().map(|(_, p)| p)
}
