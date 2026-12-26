use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

use thiserror::Error;
use zip::ZipArchive;

/// Maximum uncompressed entry size permitted for in-memory karaoke archive streaming (128 MiB).
const MAX_ENTRY_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum ZipMediaError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid or corrupt zip archive: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("zip archive missing companion .cdg entry")]
    MissingCdg,
    #[error("zip archive missing supported audio entry (.mp3/.ogg/.wav/.flac/.m4a)")]
    MissingAudio,
    #[error("zip entry {name} exceeds in-memory safety limit ({size} bytes)")]
    EntryTooLarge { name: String, size: u64 },
}

#[derive(Debug, Clone)]
pub struct InMemoryCdgZip {
    pub cdg_name: String,
    pub cdg_bytes: Vec<u8>,
    pub audio_name: String,
    pub audio_ext: String,
    pub audio_bytes: Vec<u8>,
}

fn supported_audio_ext(name: &str) -> Option<String> {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    match ext.as_str() {
        "mp3" | "ogg" | "wav" | "flac" | "m4a" | "opus" => Some(ext),
        _ => None,
    }
}

/// Reads a karaoke `.zip` archive from disk completely in memory (zero temp files),
/// pairing `.cdg` and audio entries case-insensitively even when inner filenames differ (HC03).
pub fn load_cdg_zip_from_path(path: &Path) -> Result<InMemoryCdgZip, ZipMediaError> {
    let file = File::open(path)?;
    load_cdg_zip_from_reader(file)
}

/// Reads a karaoke `.zip` archive from an in-memory byte slice (zero temp files).
pub fn load_cdg_zip_from_bytes(bytes: &[u8]) -> Result<InMemoryCdgZip, ZipMediaError> {
    load_cdg_zip_from_reader(Cursor::new(bytes))
}

fn load_cdg_zip_from_reader<R: Read + std::io::Seek>(
    reader: R,
) -> Result<InMemoryCdgZip, ZipMediaError> {
    let mut archive = ZipArchive::new(reader)?;

    let mut cdg_index: Option<(usize, String)> = None;
    let mut audio_index: Option<(usize, String, String)> = None;

    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        // Skip macOS resource fork metadata entries (`__MACOSX/._foo.cdg`).
        if name.starts_with("__MACOSX/")
            || Path::new(&name)
                .file_name()
                .and_then(|f| f.to_str())
                .is_some_and(|f| f.starts_with("._"))
        {
            continue;
        }

        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".cdg") && cdg_index.is_none() {
            cdg_index = Some((i, name));
        } else if audio_index.is_none()
            && let Some(ext) = supported_audio_ext(&name)
        {
            audio_index = Some((i, name, ext));
        }
    }

    let (cdg_idx, cdg_name) = cdg_index.ok_or(ZipMediaError::MissingCdg)?;
    let (audio_idx, audio_name, audio_ext) = audio_index.ok_or(ZipMediaError::MissingAudio)?;

    let cdg_bytes = read_entry_bounded(&mut archive, cdg_idx, &cdg_name)?;
    let audio_bytes = read_entry_bounded(&mut archive, audio_idx, &audio_name)?;

    Ok(InMemoryCdgZip {
        cdg_name,
        cdg_bytes,
        audio_name,
        audio_ext,
        audio_bytes,
    })
}

fn read_entry_bounded<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    index: usize,
    name: &str,
) -> Result<Vec<u8>, ZipMediaError> {
    let mut entry = archive.by_index(index)?;
    let declared_size = entry.size();
    if declared_size > MAX_ENTRY_BYTES {
        return Err(ZipMediaError::EntryTooLarge {
            name: name.to_string(),
            size: declared_size,
        });
    }
    let mut buf = Vec::with_capacity(declared_size.min(4 * 1024 * 1024) as usize);
    let mut limited = entry.by_ref().take(MAX_ENTRY_BYTES + 1);
    limited.read_to_end(&mut buf)?;
    if (buf.len() as u64) > MAX_ENTRY_BYTES {
        return Err(ZipMediaError::EntryTooLarge {
            name: name.to_string(),
            size: buf.len() as u64,
        });
    }
    Ok(buf)
}
