use std::path::{Path, PathBuf};

use walkdir::WalkDir;

/// Vibe Bus background filler playlist supporting folder loading, deterministic
/// shuffle/sequential order, and cursor persistence across restarts (US03, HC10).
#[derive(Debug, Clone)]
pub struct VibePlaylist {
    tracks: Vec<PathBuf>,
    order: Vec<usize>,
    cursor: usize,
    shuffle: bool,
    seed: u64,
}

impl VibePlaylist {
    #[must_use]
    pub fn from_tracks(tracks: Vec<PathBuf>, shuffle: bool, seed: u64) -> Self {
        let mut playlist = Self {
            tracks,
            order: Vec::new(),
            cursor: 0,
            shuffle,
            seed: seed.max(1),
        };
        playlist.rebuild_order();
        playlist
    }

    /// Recursively loads supported audio files from a folder in deterministic sorted order.
    #[must_use]
    pub fn from_folder(folder: &Path, shuffle: bool) -> Self {
        let mut tracks: Vec<PathBuf> = WalkDir::new(folder)
            .follow_links(false)
            .into_iter()
            .flatten()
            .filter(|e| e.file_type().is_file())
            .map(walkdir::DirEntry::into_path)
            .filter(|p| {
                p.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
                    matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "mp3" | "ogg" | "wav" | "flac" | "m4a"
                    )
                })
            })
            .collect();
        tracks.sort();
        // Keep the saved cursor meaningful across process restarts.
        let seed = folder
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, &byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
            });
        Self::from_tracks(tracks, shuffle, seed)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    #[must_use]
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    #[must_use]
    pub fn is_shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn set_cursor(&mut self, cursor: usize) {
        if !self.order.is_empty() {
            self.cursor = cursor % self.order.len();
        }
    }

    pub fn set_shuffle(&mut self, shuffle: bool) {
        if self.shuffle != shuffle {
            self.shuffle = shuffle;
            self.rebuild_order();
            self.cursor = 0;
        }
    }

    #[must_use]
    pub fn current_track(&self) -> Option<&Path> {
        let idx = *self.order.get(self.cursor)?;
        self.tracks.get(idx).map(PathBuf::as_path)
    }

    pub fn next_track(&mut self) -> Option<&Path> {
        if self.order.is_empty() {
            return None;
        }
        self.cursor = (self.cursor + 1) % self.order.len();
        self.current_track()
    }

    pub fn prev_track(&mut self) -> Option<&Path> {
        if self.order.is_empty() {
            return None;
        }
        self.cursor = if self.cursor == 0 {
            self.order.len() - 1
        } else {
            self.cursor - 1
        };
        self.current_track()
    }

    fn rebuild_order(&mut self) {
        self.order = (0..self.tracks.len()).collect();
        if self.shuffle && self.order.len() > 1 {
            // Deterministic xorshift64 Fisher-Yates shuffle (zero external RNG dependency).
            let mut state = self.seed;
            for i in (1..self.order.len()).rev() {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let j = (state as usize) % (i + 1);
                self.order.swap(i, j);
            }
        }
    }
}
