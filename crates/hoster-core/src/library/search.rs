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
    #[serde(default)]
    pub is_hidden: bool,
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
    file_path: String,
    format: String,
    disc: String,
    brand: String,
    brand_lower: String,
    is_available: bool,
    is_hidden: bool,
}

struct IndexedGroup {
    canonical_key: String,
    artist: String,
    title: String,
    renditions: Vec<IndexedTrack>,
}

struct VocabEntry {
    token: String,
    char_len: usize,
    /// Sorted, deduplicated group indices (in `(title, artist)` display order).
    postings: Vec<u32>,
}

/// Pre-grouped inverted prefix + typo-tolerant fuzzy search index designed for
/// `< 50ms` queries over 100,000+ karaoke tracks even on high-frequency tokens (US01).
pub struct SearchIndex {
    /// Pre-grouped by `canonical_key` and sorted by `(title, artist)` so posting
    /// intersections yield top-`limit` hits with zero per-group HashMap allocations.
    groups: Vec<IndexedGroup>,
    track_count: usize,
    vocab: Vec<VocabEntry>,
    bucket_by_first_len: HashMap<(char, u8), Vec<u32>>,
    bucket_by_second_len: HashMap<(char, u8), Vec<u32>>,
    brand_priority: HashMap<String, usize>,
}

impl SearchIndex {
    /// Builds an in-memory index from SQLite `TrackRecord`s and ordered `brand_preferences`.
    #[must_use]
    pub fn build(records: Vec<TrackRecord>, brand_preferences: &[String]) -> Self {
        let track_count = records.len();
        let brand_priority: HashMap<String, usize> = brand_preferences
            .iter()
            .enumerate()
            .map(|(idx, b)| (b.trim().to_ascii_lowercase(), idx))
            .collect();

        // 1. Pre-group records by canonical_key.
        let mut grouped: HashMap<String, IndexedGroup> = HashMap::with_capacity(records.len());
        for rec in records {
            let brand_lower = rec.brand.trim().to_ascii_lowercase();
            let entry = grouped
                .entry(rec.canonical_key.clone())
                .or_insert_with(|| IndexedGroup {
                    canonical_key: rec.canonical_key,
                    artist: rec.artist,
                    title: rec.title,
                    renditions: Vec::with_capacity(1),
                });
            entry.renditions.push(IndexedTrack {
                id: rec.id,
                song_id: rec.song_id,
                file_path: rec.file_path,
                format: rec.format,
                disc: rec.disc,
                brand: rec.brand,
                brand_lower,
                is_available: rec.is_available,
                is_hidden: rec.is_hidden,
            });
        }

        // 2. Sort groups in deterministic display order so ascending group_idx == tie-break order.
        let mut groups: Vec<IndexedGroup> = grouped.into_values().collect();
        groups.sort_unstable_by(|a, b| {
            a.title
                .cmp(&b.title)
                .then_with(|| a.artist.cmp(&b.artist))
                .then_with(|| a.canonical_key.cmp(&b.canonical_key))
        });

        // 3. Build sorted inverted postings over group_idx.
        let mut token_postings: HashMap<String, Vec<u32>> = HashMap::new();
        for (g_idx, group) in groups.iter().enumerate() {
            let g_u32 = g_idx as u32;
            let mut seen_tokens: Vec<String> = Vec::new();
            for field in [group.artist.as_str(), group.title.as_str()] {
                push_unique_tokens(field, &mut seen_tokens);
            }
            for rend in &group.renditions {
                push_unique_tokens(&rend.disc, &mut seen_tokens);
                push_unique_tokens(&rend.brand, &mut seen_tokens);
            }
            for tok in seen_tokens {
                token_postings.entry(tok).or_default().push(g_u32);
            }
        }

        let mut vocab: Vec<VocabEntry> = token_postings
            .into_iter()
            .map(|(token, postings)| {
                let char_len = token.chars().count();
                VocabEntry {
                    token,
                    char_len,
                    postings,
                }
            })
            .collect();
        vocab.sort_unstable_by(|a, b| a.token.cmp(&b.token));

        let mut bucket_by_first_len: HashMap<(char, u8), Vec<u32>> = HashMap::new();
        let mut bucket_by_second_len: HashMap<(char, u8), Vec<u32>> = HashMap::new();
        for (v_idx, entry) in vocab.iter().enumerate() {
            let len_bucket = entry.char_len.min(32) as u8;
            let mut chars = entry.token.chars();
            if let Some(c0) = chars.next() {
                bucket_by_first_len
                    .entry((c0, len_bucket))
                    .or_default()
                    .push(v_idx as u32);
            }
            if let Some(c1) = chars.next() {
                bucket_by_second_len
                    .entry((c1, len_bucket))
                    .or_default()
                    .push(v_idx as u32);
            }
        }

        Self {
            groups,
            track_count,
            vocab,
            bucket_by_first_len,
            bucket_by_second_len,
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
        self.track_count
    }

    /// Queries the index, returning up to `limit` grouped songs with renditions
    /// ordered by `brand_preferences`.
    #[must_use]
    pub fn search(&self, query: &str, limit: usize) -> Vec<SongGroup> {
        let norm_query = normalize_search_text(query);
        let q_tokens: Vec<&str> = norm_query.split_whitespace().collect();
        if q_tokens.is_empty() || limit == 0 {
            return Vec::new();
        }

        // Fast path for single-token queries: postings are already sorted by display order.
        if q_tokens.len() == 1 {
            let hits = self.match_token_sorted(q_tokens[0], Some(limit));
            return self.materialize_top(hits, limit);
        }

        let mut per_token: Vec<Vec<(u32, u32)>> = Vec::with_capacity(q_tokens.len());
        for &qt in &q_tokens {
            let hits = self.match_token_sorted(qt, None);
            if hits.is_empty() {
                return Vec::new();
            }
            per_token.push(hits);
        }

        // Intersect sorted (group_idx, score) slices starting from the smallest list.
        per_token.sort_by_key(Vec::len);
        let mut iter = per_token.into_iter();
        let mut combined = iter.next().unwrap_or_default();
        for next_list in iter {
            combined = intersect_sorted_scored(&combined, &next_list);
            if combined.is_empty() {
                return Vec::new();
            }
        }

        self.materialize_top(combined, limit)
    }

    fn materialize_top(&self, mut hits: Vec<(u32, u32)>, limit: usize) -> Vec<SongGroup> {
        let cmp = |a: &(u32, u32), b: &(u32, u32)| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0));
        if hits.len() > limit {
            hits.select_nth_unstable_by(limit, cmp);
            hits.truncate(limit);
        }
        hits.sort_unstable_by(cmp);

        hits.into_iter()
            .map(|(g_idx, _)| {
                let group = &self.groups[g_idx as usize];
                let mut rend_indices: Vec<usize> = (0..group.renditions.len()).collect();
                rend_indices.sort_by(|&ai, &bi| {
                    let a = &group.renditions[ai];
                    let b = &group.renditions[bi];
                    b.is_available
                        .cmp(&a.is_available)
                        .then_with(|| a.is_hidden.cmp(&b.is_hidden))
                        .then_with(|| {
                            self.brand_rank(&a.brand_lower)
                                .cmp(&self.brand_rank(&b.brand_lower))
                        })
                        .then_with(|| a.disc.cmp(&b.disc))
                        .then_with(|| a.id.cmp(&b.id))
                });
                SongGroup {
                    canonical_key: group.canonical_key.clone(),
                    artist: group.artist.clone(),
                    title: group.title.clone(),
                    renditions: rend_indices
                        .into_iter()
                        .map(|i| {
                            let t = &group.renditions[i];
                            TrackRendition {
                                id: t.id,
                                song_id: t.song_id.clone(),
                                file_path: t.file_path.clone(),
                                format: t.format.clone(),
                                disc: t.disc.clone(),
                                brand: t.brand.clone(),
                                is_available: t.is_available,
                                is_hidden: t.is_hidden,
                            }
                        })
                        .collect(),
                }
            })
            .collect()
    }

    fn brand_rank(&self, brand_lower: &str) -> usize {
        self.brand_priority
            .get(brand_lower)
            .copied()
            .unwrap_or(usize::MAX)
    }

    /// Returns `(group_idx, score)` sorted by ascending `group_idx`.
    /// When `early_limit` is `Some(k)` and exact matches already fill `k` items,
    /// returns immediately without touching all 100k+ postings.
    fn match_token_sorted(&self, qt: &str, early_limit: Option<usize>) -> Vec<(u32, u32)> {
        let start = self.vocab.partition_point(|e| e.token.as_str() < qt);
        let mut prefix_lists: Vec<(&[u32], u32)> = Vec::new();
        let mut exact_count = 0usize;

        for entry in &self.vocab[start..] {
            if !entry.token.starts_with(qt) {
                break;
            }
            let is_exact = entry.token == qt;
            let score = if is_exact { 100 } else { 70 };
            if is_exact {
                exact_count = entry.postings.len();
                if let Some(lim) = early_limit
                    && exact_count >= lim
                {
                    return entry.postings[..lim].iter().map(|&g| (g, 100)).collect();
                }
            }
            prefix_lists.push((entry.postings.as_slice(), score));
        }

        // Single posting list fast path (zero HashMap, zero sort).
        let total_prefix_hits: usize = prefix_lists.iter().map(|(p, _)| p.len()).sum();
        if prefix_lists.len() == 1 && total_prefix_hits >= 32 {
            let (postings, score) = prefix_lists[0];
            if let Some(lim) = early_limit {
                return postings.iter().take(lim).map(|&g| (g, score)).collect();
            }
            return postings.iter().map(|&g| (g, score)).collect();
        }

        let mut merged: HashMap<u32, u32> = HashMap::with_capacity(total_prefix_hits.min(4096));
        for (postings, score) in prefix_lists {
            for &g_idx in postings {
                let slot = merged.entry(g_idx).or_insert(0);
                if score > *slot {
                    *slot = score;
                }
            }
        }

        // Typo-tolerant fuzzy fallback when token has >= 3 chars and exact/prefix hits are sparse.
        let q_chars: Vec<char> = qt.chars().collect();
        let q_char_len = q_chars.len();
        if q_char_len >= 3 && merged.len() < 32 && exact_count == 0 {
            let max_dist = if q_char_len >= 6 { 2 } else { 1 };
            let qlen_u8 = q_char_len.min(32) as u8;
            let mut candidate_vocab_ids: Vec<u32> = Vec::new();

            let c0 = q_chars[0];
            let c1 = q_chars[1];
            for delta in 0..=(max_dist as u8) {
                for cand_len in [qlen_u8.saturating_sub(delta), qlen_u8.saturating_add(delta)] {
                    if let Some(ids) = self.bucket_by_first_len.get(&(c0, cand_len)) {
                        candidate_vocab_ids.extend_from_slice(ids);
                    }
                    if let Some(ids) = self.bucket_by_second_len.get(&(c0, cand_len)) {
                        candidate_vocab_ids.extend_from_slice(ids);
                    }
                    if let Some(ids) = self.bucket_by_second_len.get(&(c1, cand_len)) {
                        candidate_vocab_ids.extend_from_slice(ids);
                    }
                }
            }

            candidate_vocab_ids.sort_unstable();
            candidate_vocab_ids.dedup();

            for v_idx in candidate_vocab_ids {
                let entry = &self.vocab[v_idx as usize];
                if entry.char_len.abs_diff(q_char_len) > max_dist {
                    continue;
                }
                if let Some(dist) = bounded_damerau_levenshtein(&q_chars, &entry.token, max_dist) {
                    let score = if dist == 1 { 45 } else { 25 };
                    for &g_idx in &entry.postings {
                        let slot = merged.entry(g_idx).or_insert(0);
                        if score > *slot {
                            *slot = score;
                        }
                    }
                }
            }
        }

        let mut out: Vec<(u32, u32)> = merged.into_iter().collect();
        out.sort_unstable_by_key(|&(g, _)| g);
        out
    }
}

fn push_unique_tokens(field: &str, seen: &mut Vec<String>) {
    let norm = normalize_search_text(field);
    for tok in norm.split_whitespace() {
        if !seen.iter().any(|existing| existing == tok) {
            seen.push(tok.to_string());
        }
    }
}

/// Two-pointer intersection of two `(group_idx, score)` slices sorted by ascending `group_idx`.
fn intersect_sorted_scored(a: &[(u32, u32)], b: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut out = Vec::with_capacity(a.len().min(b.len()));
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].0.cmp(&b[j].0) {
            std::cmp::Ordering::Equal => {
                out.push((a[i].0, a[i].1 + b[j].1));
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
        }
    }
    out
}

fn bounded_damerau_levenshtein(a_chars: &[char], b: &str, max_dist: usize) -> Option<usize> {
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
