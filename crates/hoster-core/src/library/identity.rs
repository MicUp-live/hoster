use sha2::{Digest, Sha256};

/// Normalizes metadata fields using the exact whitespace rules in
/// `../server/internal/catalog/compiler.go::normalize`.
#[must_use]
pub fn normalize_catalog_field(value: &str) -> String {
    let trimmed = value.trim();
    if !trimmed.contains(['\t', '\n', '\r']) && !trimmed.contains("  ") {
        return trimmed.to_string();
    }
    trimmed.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Computes the deterministic `micup.live` `song_id` (`trk_<24-hex>`) matching
/// `../server/internal/catalog/compiler.go::trackID` byte-for-byte (HC03).
#[must_use]
pub fn compute_song_id(
    artist: &str,
    title: &str,
    genre: &str,
    disc: &str,
    video_url: &str,
    source: &str,
) -> String {
    let artist = normalize_catalog_field(artist);
    let title = normalize_catalog_field(title);
    let genre = normalize_catalog_field(genre);
    let disc = normalize_catalog_field(disc);
    let video_url = video_url.trim();
    let source = normalize_catalog_field(source);

    let mut key = format!("{artist}\0{title}\0{genre}\0{disc}\0{video_url}");
    if !source.is_empty() {
        key.push('\0');
        key.push_str(&source);
    }

    let digest = Sha256::digest(key.as_bytes());
    let hex_digest = hex::encode(digest);
    format!("trk_{}", &hex_digest[..24])
}

/// Computes the normalized duplicate-grouping key (`norm_artist:::norm_title`)
/// used to group renditions of the same song across different karaoke brands.
#[must_use]
pub fn canonical_key(artist: &str, title: &str) -> String {
    format!(
        "{}:::{}",
        normalize_search_text(artist),
        normalize_search_text(title)
    )
}

/// Lowercases and folds punctuation/whitespace into single ASCII spaces for
/// grouping and tokenization.
#[must_use]
pub fn normalize_search_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = true;
    for ch in input.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}
