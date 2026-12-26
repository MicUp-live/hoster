use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::library::identity::normalize_search_text;
use crate::store::TrackRecord;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackRendition {
    pub id: i64,
    pub song_id: String,
    pub file_path: String,
    pub format: String,
    pub disc: String,
    pub brand: String,
    pub is_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongGroup {
    pub canonical_key: String,
    pub artist: String,
    pub title: String,
    pub renditions: Vec<TrackRendition>,
}

struct IndexedTrack {
    id: i64,
    song_id: String,
    canonical_key: String,
    file_path: String,
    format: String,
    artist: String,
    title: String,
    disc: String,
    brand: String,
    brand_lower: String,
    is_available: bool,
}

struct VocabEntry {
    token: String,
    postings: Vec<u32>,
}

/// In-memory inverted prefix + typo-tolerant fuzzy search index designed for
/// `< 50ms` queries over 100,000+ karaoke tracks (US01).
pub struct SearchIndex {
    tracks: Vec<IndexedTrack>,
    vocab: Vec<VocabEntry>,
    /// Maps 2-byte prefix (or single-byte for 1-char tokens) to vocab indices for fast fuzzy lookup.
    bucket_by_prefix2: HashMap<[u8; 2], Vec<u32>>,
    /// Fallback bucket by first byte + length for typos on the 2nd character (e.g. `qeen` -> `queen`).
    bucket_by_first_len: HashMap<(u8, u8), Vec<u32>>,
    brand_priority: HashMap<String, usize>,
}

impl SearchIndex {
    /// Builds an in-memory index from SQLite `TrackRecord`s and ordered `brand_preferences`.
    #[must_use]
    pub fn build(records: Vec<TrackRecord>, brand_preferences: &[String]) -> Self {
        let brand_priority: HashMap<String, usize> = brand_preferences
            .iter()
            .enumerate()
            .map(|(idx, b)| (b.trim().to_ascii_lowercase(), idx))
            .collect();

        let mut token_postings: HashMap<String, Vec<u32>> = HashMap::new();
        let mut tracks = Vec::with_capacity(records.len());

        for rec in records {
            let track_idx = tracks.len() as u32;
            let mut seen_tokens: Vec<String> = Vec::new();
            for field in [&rec.artist, &rec.title, &rec.disc, &rec.brand] {
                let norm = normalize_search_text(field);
                for tok in norm.split_whitespace() {
                    if !seen_tokens.iter().any(|existing| existing == tok) {
                        seen_tokens.push(tok.to_string());
                    }
                }
            }
            for tok in seen_tokens {
                token_postings.entry(tok).or_default().push(track_idx);
            }

            let brand_lower = rec.brand.trim().to_ascii_lowercase();
            tracks.push(IndexedTrack {
                id: rec.id,
                song_id: rec.song_id,
                canonical_key: rec.canonical_key,
                file_path: rec.file_path,
                format: rec.format,
                artist: rec.artist,
                title: rec.title,
                disc: rec.disc,
                brand: rec.brand,
                brand_lower,
                is_available: rec.is_available,
            });
        }

        let mut vocab: Vec<VocabEntry> = token_postings
            .into_iter()
            .map(|(token, postings)| VocabEntry { token, postings })
            .collect();
        vocab.sort_unstable_by(|a, b| a.token.cmp(&b.token));

        let mut bucket_by_prefix2: HashMap<[u8; 2], Vec<u32>> = HashMap::new();
        let mut bucket_by_first_len: HashMap<(u8, u8), Vec<u32>> = HashMap::new();
        for (v_idx, entry) in vocab.iter().enumerate() {
            let bytes = entry.token.as_bytes();
            if bytes.len() >= 2 {
                bucket_by_prefix2
                    .entry([bytes[0], bytes[1]])
                    .or_default()
                    .push(v_idx as u32);
            }
            if let Some(&first) = bytes.first() {
                let len_bucket = bytes.len().min(32) as u8;
                bucket_by_first_len
                    .entry((first, len_bucket))
                    .or_default()
                    .push(v_idx as u32);
            }
        }

        Self {
            tracks,
            vocab,
            bucket_by_prefix2,
            bucket_by_first_len,
            brand_priority,
        }
    }

    pub fn set_brand_preferences(&mut self, brand_preferences: &[String]) {
        self.brand_priority = brand_preferences
            .iter()
            .enumerate()
            .map(|(idx, b)| (b.trim().to_ascii_lowercase(), idx))
            .collect();
    }

    #[must_use]
    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }

    /// Queries the index, grouping duplicates by `canonical_key` and ordering
    /// renditions by `brand_preferences`.
    #[must_use]
    pub fn search(&self, query: &str, limit: usize) -> Vec<SongGroup> {
        let norm_query = normalize_search_text(query);
        let q_tokens: Vec<&str> = norm_query.split_whitespace().collect();
        if q_tokens.is_empty() || limit == 0 {
            return Vec::new();
        }

        // For each query token, gather (track_idx -> best token match score).
        let mut per_token_hits: Vec<HashMap<u32, u32>> = Vec::with_capacity(q_tokens.len());
        for &qt in &q_tokens {
            let hits = self.match_token(qt);
            if hits.is_empty() {
                return Vec::new();
            }
            per_token_hits.push(hits);
        }

        // Intersect starting from the smallest candidate set to stay sub-50ms on 100k+ tracks.
        per_token_hits.sort_by_key(HashMap::len);
        let mut iter = per_token_hits.into_iter();
        let mut combined = iter.next().unwrap_or_default();
        for next_hits in iter {
            combined.retain(|track_idx, score| {
                if let Some(&s) = next_hits.get(track_idx) {
                    *score += s;
                    true
                } else {
                    false
                }
            });
            if combined.is_empty() {
                return Vec::new();
            }
        }

        // Group matched tracks by canonical_key, tracking highest score per group.
        let mut groups: HashMap<&str, (u32, Vec<&IndexedTrack>)> = HashMap::new();
        for (track_idx, score) in combined {
            let track = &self.tracks[track_idx as usize];
            let entry = groups
                .entry(track.canonical_key.as_str())
                .or_insert_with(|| (score, Vec::new()));
            if score > entry.0 {
                entry.0 = score;
            }
            entry.1.push(track);
        }

        let mut ranked_groups: Vec<(u32, SongGroup)> = groups
            .into_iter()
            .map(|(canon, (score, mut renditions))| {
                renditions.sort_by(|a, b| {
                    b.is_available
                        .cmp(&a.is_available)
                        .then_with(|| {
                            self.brand_rank(&a.brand_lower)
                                .cmp(&self.brand_rank(&b.brand_lower))
                        })
                        .then_with(|| a.disc.cmp(&b.disc))
                        .then_with(|| a.id.cmp(&b.id))
                });
                let first = renditions[0];
                let group = SongGroup {
                    canonical_key: canon.to_string(),
                    artist: first.artist.clone(),
                    title: first.title.clone(),
                    renditions: renditions
                        .into_iter()
                        .map(|t| TrackRendition {
                            id: t.id,
                            song_id: t.song_id.clone(),
                            file_path: t.file_path.clone(),
                            format: t.format.clone(),
                            disc: t.disc.clone(),
                            brand: t.brand.clone(),
                            is_available: t.is_available,
                        })
                        .collect(),
                };
                (score, group)
            })
            .collect();

        ranked_groups.sort_by(|(score_a, a), (score_b, b)| {
            score_b
                .cmp(score_a)
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.artist.cmp(&b.artist))
        });

        ranked_groups
            .into_iter()
            .take(limit)
            .map(|(_, g)| g)
            .collect()
    }

    fn brand_rank(&self, brand_lower: &str) -> usize {
        self.brand_priority
            .get(brand_lower)
            .copied()
            .unwrap_or(usize::MAX)
    }

    fn match_token(&self, qt: &str) -> HashMap<u32, u32> {
        let mut hits: HashMap<u32, u32> = HashMap::new();

        // 1. Exact & prefix matches via O(log V) binary search over sorted vocab.
        let start = self.vocab.partition_point(|e| e.token.as_str() < qt);
        for entry in &self.vocab[start..] {
            if !entry.token.starts_with(qt) {
                break;
            }
            let score = if entry.token == qt { 100 } else { 70 };
            for &track_idx in &entry.postings {
                let slot = hits.entry(track_idx).or_insert(0);
                if score > *slot {
                    *slot = score;
                }
            }
        }

        // 2. Typo-tolerant fuzzy fallback when token has >= 3 chars and exact/prefix hits are sparse.
        if qt.len() >= 3 && hits.len() < 32 {
            let max_dist = if qt.len() >= 6 { 2 } else { 1 };
            let bytes = qt.as_bytes();
            let mut candidate_vocab_ids: Vec<u32> = Vec::new();

            if let Some(ids) = self.bucket_by_prefix2.get(&[bytes[0], bytes[1]]) {
                candidate_vocab_ids.extend_from_slice(ids);
            }
            let qlen = bytes.len().min(32) as u8;
            for delta in 0..=(max_dist as u8) {
                for cand_len in [qlen.saturating_sub(delta), qlen.saturating_add(delta)] {
                    if let Some(ids) = self.bucket_by_first_len.get(&(bytes[0], cand_len)) {
                        candidate_vocab_ids.extend_from_slice(ids);
                    }
                }
            }

            candidate_vocab_ids.sort_unstable();
            candidate_vocab_ids.dedup();

            for v_idx in candidate_vocab_ids {
                let entry = &self.vocab[v_idx as usize];
                if entry.token.len().abs_diff(qt.len()) > max_dist {
                    continue;
                }
                if let Some(dist) = bounded_damerau_levenshtein(qt, &entry.token, max_dist) {
                    let score = if dist == 1 { 45 } else { 25 };
                    for &track_idx in &entry.postings {
                        let slot = hits.entry(track_idx).or_insert(0);
                        if score > *slot {
                            *slot = score;
                        }
                    }
                }
            }
        }

        hits
    }
}

/// Optimal string alignment distance (handles insertions, deletions, substitutions,
/// and adjacent transpositions like `bohemain` -> `bohemian`), returning `None` if `> max_dist`.
fn bounded_damerau_levenshtein(a: &str, b: &str, max_dist: usize) -> Option<usize> {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m.abs_diff(n) > max_dist {
        return None;
    }

    let mut prev2 = vec![0usize; n + 1];
    let mut prev1: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];

    for i in 1..=m {
        curr[0] = i;
        let mut row_min = curr[0];
        for j in 1..=n {
            let cost = usize::from(a_chars[i - 1] != b_chars[j - 1]);
            let mut val = (prev1[j] + 1).min(curr[j - 1] + 1).min(prev1[j - 1] + cost);
            if i > 1
                && j > 1
                && a_chars[i - 1] == b_chars[j - 2]
                && a_chars[i - 2] == b_chars[j - 1]
            {
                val = val.min(prev2[j - 2] + 1);
            }
            curr[j] = val;
            if val < row_min {
                row_min = val;
            }
        }
        if row_min > max_dist {
            return None;
        }
        std::mem::swap(&mut prev2, &mut prev1);
        std::mem::swap(&mut prev1, &mut curr);
    }

    let dist = prev1[n];
    (dist <= max_dist).then_some(dist)
}
