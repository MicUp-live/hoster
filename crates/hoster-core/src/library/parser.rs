use std::path::Path;

use lofty::prelude::{Accessor, TaggedFileExt};
use lofty::probe::Probe;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTrackMeta {
    pub artist: String,
    pub title: String,
    pub disc: String,
    pub brand: String,
    pub genre: String,
}

/// Resolves common karaoke manufacturer disc-code prefixes to canonical brand names.
#[must_use]
pub fn resolve_brand_from_disc(disc: &str) -> Option<&'static str> {
    let upper = disc.trim().to_ascii_uppercase();
    let prefix: String = upper
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    match prefix.as_str() {
        "SC" | "SCB" | "SCDG" => Some("Sound Choice"),
        "CB" | "CBEP" | "CBP" => Some("Chartbuster"),
        "SF" | "SFMW" | "SFT" => Some("Sunfly"),
        "ZM" | "ZMA" | "ZMP" => Some("Zoom"),
        "KV" => Some("Karaoke Version"),
        "KFN" | "KF" => Some("KaraFun"),
        "PHM" | "PHN" | "PHU" | "PHC" | "PHR" => Some("Pop Hits Monthly"),
        "SBI" => Some("SBI Karaoke"),
        "PT" | "PYT" => Some("Party Tyme"),
        "DK" => Some("DK Karaoke"),
        "LG" => Some("Legend"),
        "MM" => Some("Music Maestro"),
        "THM" | "THP" | "THC" | "THR" => Some("Top Hits Monthly"),
        "MRH" => Some("Mr. Entertainer"),
        "EKP" | "EK" => Some("Easy Karaoke"),
        "SYB" => Some("Sybersound"),
        "PR" | "PRO" => Some("Proburn"),
        "ASK" => Some("All Star Karaoke"),
        _ => None,
    }
}

/// Returns true if a token looks like a karaoke disc/track code (e.g. `SC8812-04`, `KV-101`, `SF123-12`).
#[must_use]
pub fn looks_like_disc_code(token: &str) -> bool {
    let s = token.trim();
    if s.len() < 3 || s.len() > 20 || s.contains(' ') {
        return false;
    }
    let bytes = s.as_bytes();
    let alpha_prefix = bytes.iter().take_while(|b| b.is_ascii_alphabetic()).count();
    let has_digit = bytes.iter().any(u8::is_ascii_digit);
    let valid_chars = bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_');
    (1..=6).contains(&alpha_prefix) && has_digit && valid_chars
}

/// Extracts trailing `[Brand]` or `(Brand)` tag from a filename stem if present.
fn strip_bracketed_brand(stem: &str) -> (String, Option<String>) {
    let trimmed = stem.trim();
    for (open, close) in [('[', ']'), ('(', ')')] {
        if let Some(rest) = trimmed.strip_suffix(close)
            && let Some(idx) = rest.rfind(open)
        {
            let inside = rest[idx + 1..].trim();
            let before = rest[..idx].trim();
            if !before.is_empty() && !inside.is_empty() && inside.len() <= 32 {
                // Avoid stripping vocal/mix descriptors like "(Acoustic)" or "(Duet)" as a brand.
                let lower = inside.to_ascii_lowercase();
                if !matches!(
                    lower.as_str(),
                    "acoustic" | "duet" | "live" | "remix" | "explicit" | "clean" | "radio edit"
                ) {
                    return (before.to_string(), Some(inside.to_string()));
                }
            }
        }
    }
    (trimmed.to_string(), None)
}

/// Parses `(artist, title, disc, brand, genre)` from a karaoke filename stem.
#[must_use]
pub fn parse_filename(path: &Path) -> ParsedTrackMeta {
    let raw_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown");
    let (stem, bracket_brand) = strip_bracketed_brand(raw_stem);

    let parts: Vec<&str> = stem
        .split(" - ")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    let (artist, title, disc) = match parts.as_slice() {
        [first, second, third, ..] if looks_like_disc_code(first) => (
            (*second).to_string(),
            (*third).to_string(),
            (*first).to_string(),
        ),
        [first, second, third] if looks_like_disc_code(third) => (
            (*first).to_string(),
            (*second).to_string(),
            (*third).to_string(),
        ),
        [first, second, third, fourth, ..] if looks_like_disc_code(second) => {
            // e.g. `Sound Choice - SC8812-04 - Queen - Bohemian Rhapsody`
            let _ = first;
            (
                (*third).to_string(),
                (*fourth).to_string(),
                (*second).to_string(),
            )
        }
        [first, second, ..] => ((*first).to_string(), (*second).to_string(), String::new()),
        [only] => (
            "Unknown Artist".to_string(),
            (*only).to_string(),
            String::new(),
        ),
        [] => (
            "Unknown Artist".to_string(),
            "Unknown Title".to_string(),
            String::new(),
        ),
    };

    let mut brand = bracket_brand.unwrap_or_default();
    if brand.is_empty() && !disc.is_empty() {
        if let Some(resolved) = resolve_brand_from_disc(&disc) {
            brand = resolved.to_string();
        }
    } else if !brand.is_empty()
        && let Some(resolved) = resolve_brand_from_disc(&brand)
    {
        brand = resolved.to_string();
    }

    ParsedTrackMeta {
        artist,
        title,
        disc,
        brand,
        genre: String::new(),
    }
}

/// Parses metadata from filename and enriches missing/generic fields with embedded
/// audio/video tags (ID3v2, Vorbis Comments, MP4 atoms) via `lofty` when available.
#[must_use]
pub fn parse_file_metadata(path: &Path) -> ParsedTrackMeta {
    let mut meta = parse_filename(path);

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(
        ext.as_str(),
        "mp3" | "ogg" | "flac" | "wav" | "m4a" | "mp4" | "opus"
    ) {
        return meta;
    }

    let Ok(probe) = Probe::open(path) else {
        return meta;
    };
    let Ok(tagged_file) = probe.read() else {
        return meta;
    };
    let Some(tag) = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag())
    else {
        return meta;
    };

    if (meta.artist.is_empty() || meta.artist == "Unknown Artist")
        && let Some(a) = tag.artist()
        && !a.trim().is_empty()
    {
        meta.artist = a.trim().to_string();
    }
    if (meta.title.is_empty() || meta.title == "Unknown Title")
        && let Some(t) = tag.title()
        && !t.trim().is_empty()
    {
        meta.title = t.trim().to_string();
    }
    if meta.genre.is_empty()
        && let Some(g) = tag.genre()
        && !g.trim().is_empty()
    {
        meta.genre = g.trim().to_string();
    }
    if meta.disc.is_empty()
        && let Some(album) = tag.album()
        && looks_like_disc_code(album.trim())
    {
        meta.disc = album.trim().to_string();
        if meta.brand.is_empty()
            && let Some(resolved) = resolve_brand_from_disc(&meta.disc)
        {
            meta.brand = resolved.to_string();
        }
    }

    meta
}
