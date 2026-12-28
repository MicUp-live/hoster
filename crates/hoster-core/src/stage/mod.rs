use std::path::{Path, PathBuf};
use std::sync::RwLock;

use qrcode::QrCode;
use qrcode::render::svg;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

use crate::queue::sync::{SyncError, connected_complete_item};
use crate::queue::types::{QueueItem, ShowMode, ShowRecord};
use crate::queue::{complete_item, get_show};
use crate::store::Store;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageScene {
    Idle,
    CallToStage,
    Performance,
}

/// Strictly public singer/song projection for Stage Display (HC04).
/// Compile-time firewall: private booth fields (`notes`, `file_path`, `location`,
/// `decline_reason`, `mk_live_`, `kiosk_pin`, `openkj_key`) cannot exist here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicStageSinger {
    pub singer_name: String,
    pub song_title: String,
    pub song_artist: String,
}

impl From<&QueueItem> for PublicStageSinger {
    fn from(item: &QueueItem) -> Self {
        Self {
            singer_name: item.singer_name.clone(),
            song_title: item.song_title.clone(),
            song_artist: item.song_artist.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StageVisualMode {
    IdleBackdrop,
    CdgCanvas {
        width: u32,
        height: u32,
    },
    Video {
        media_token: String,
    },
    Lrc {
        lines: Vec<String>,
        active_index: Option<usize>,
    },
    Visualizer,
}

/// Complete sanitized payload broadcast to the isolated Stage Display WebView (HC04).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StageProjection {
    pub scene: StageScene,
    pub on_stage: Option<PublicStageSinger>,
    pub on_deck: Vec<PublicStageSinger>,
    pub announcement: Option<String>,
    pub join_url: Option<String>,
    pub qr_svg: Option<String>,
    pub visual_mode: StageVisualMode,
    pub audio_pts_ms: u64,
    pub tempo_ratio: f32,
    pub is_playing: bool,
}

impl StageProjection {
    /// Builds a strictly sanitized `StageProjection` from show + active queue state.
    #[must_use]
    pub fn build(
        show: Option<&ShowRecord>,
        active_queue: &[QueueItem],
        scene: StageScene,
        visual_mode: StageVisualMode,
        audio_pts_ms: u64,
        tempo_ratio: f32,
        is_playing: bool,
    ) -> Self {
        let on_stage_idx = active_queue
            .iter()
            .position(|i| i.status == "up_next")
            .or_else(|| (!active_queue.is_empty()).then_some(0));

        let on_stage = on_stage_idx.map(|idx| PublicStageSinger::from(&active_queue[idx]));

        let on_deck: Vec<PublicStageSinger> = active_queue
            .iter()
            .enumerate()
            .filter(|(idx, _)| Some(*idx) != on_stage_idx)
            .take(2)
            .map(|(_, item)| PublicStageSinger::from(item))
            .collect();

        let announcement = show
            .map(|s| s.announcement.trim())
            .filter(|a| !a.is_empty())
            .map(str::to_string);

        let (join_url, qr_svg) = match show {
            Some(s) if s.mode == ShowMode::Connected => match s.join_code.as_deref() {
                Some(code) if !code.trim().is_empty() => {
                    let url = format!("https://micup.live/e/{}", code.trim());
                    let svg_str = render_join_qr_svg(&url);
                    (Some(url), svg_str)
                }
                _ => (None, None),
            },
            _ => (None, None),
        };

        Self {
            scene,
            on_stage,
            on_deck,
            announcement,
            join_url,
            qr_svg,
            visual_mode,
            audio_pts_ms,
            tempo_ratio: if tempo_ratio.is_finite() {
                tempo_ratio.clamp(0.80, 1.20)
            } else {
                1.0
            },
            is_playing,
        }
    }
}

/// Generates a crisp high-contrast SVG QR code for `micup.live/e/{JOIN_CODE}`.
#[must_use]
pub fn render_join_qr_svg(url: &str) -> Option<String> {
    let code = QrCode::new(url.as_bytes()).ok()?;
    let rendered = code
        .render::<svg::Color<'_>>()
        .min_dimensions(220, 220)
        .dark_color(svg::Color("#0b0b10"))
        .light_color(svg::Color("#ffffff"))
        .build();
    Some(rendered)
}

/// Ephemeral 128-bit token registry for `stage-media://<token>` video streaming (HC04).
/// Rotates token on every track load and rejects stale/unknown tokens so local filesystem
/// paths never enter the Stage WebView.
#[derive(Default)]
pub struct StageMediaRegistry {
    active: RwLock<Option<(String, PathBuf)>>,
}

impl StageMediaRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers `path` under a fresh 128-bit hex token, immediately invalidating any prior token.
    pub fn rotate_token(&self, path: impl AsRef<Path>) -> String {
        let token = Uuid::new_v4().simple().to_string();
        let mut guard = self.active.write().unwrap_or_else(|e| e.into_inner());
        *guard = Some((token.clone(), path.as_ref().to_path_buf()));
        token
    }

    /// Clears the active token (e.g., when transitioning back to Idle scene).
    pub fn clear(&self) {
        let mut guard = self.active.write().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }

    /// Resolves `token` to its local file path only if it matches the currently active token.
    #[must_use]
    pub fn resolve(&self, token: &str) -> Option<PathBuf> {
        let guard = self.active.read().unwrap_or_else(|e| e.into_inner());
        let (active_tok, path) = guard.as_ref()?;
        (active_tok == token).then(|| path.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorDescriptor {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub is_primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DisplayStatus {
    Attached {
        monitor: MonitorDescriptor,
    },
    Detached {
        preferred_monitor_id: Option<String>,
    },
}

/// Manages Stage Display monitor binding and HDMI hot-plug survival (US05, HC04).
#[derive(Debug, Clone)]
pub struct StageDisplayManager {
    preferred_monitor_id: Option<String>,
    status: DisplayStatus,
}

impl Default for StageDisplayManager {
    fn default() -> Self {
        Self::new()
    }
}

impl StageDisplayManager {
    #[must_use]
    pub fn new() -> Self {
        Self {
            preferred_monitor_id: None,
            status: DisplayStatus::Detached {
                preferred_monitor_id: None,
            },
        }
    }

    #[must_use]
    pub fn status(&self) -> &DisplayStatus {
        &self.status
    }

    /// Assigns a preferred Stage monitor ID (e.g. secondary HDMI TV) and binds immediately if present.
    /// Passing an empty/blank ID clears the override back to auto-secondary selection.
    pub fn assign_monitor(
        &mut self,
        monitor_id: String,
        available: &[MonitorDescriptor],
    ) -> &DisplayStatus {
        let trimmed = monitor_id.trim();
        self.preferred_monitor_id = (!trimmed.is_empty()).then(|| trimmed.to_string());
        self.reconcile_monitors(available)
    }

    /// Reconciles monitor topology in one event tick without touching audio playback:
    /// - If preferred monitor disappeared -> transitions cleanly to `Detached`.
    /// - When preferred monitor reconnects -> auto-rebinds to `Attached`.
    pub fn reconcile_monitors(&mut self, available: &[MonitorDescriptor]) -> &DisplayStatus {
        if let Some(ref pref_id) = self.preferred_monitor_id {
            if let Some(found) = available.iter().find(|m| &m.id == pref_id) {
                self.status = DisplayStatus::Attached {
                    monitor: found.clone(),
                };
            } else {
                self.status = DisplayStatus::Detached {
                    preferred_monitor_id: Some(pref_id.clone()),
                };
            }
        } else if let Some(secondary) = available.iter().find(|m| !m.is_primary) {
            self.preferred_monitor_id = Some(secondary.id.clone());
            self.status = DisplayStatus::Attached {
                monitor: secondary.clone(),
            };
        } else {
            self.status = DisplayStatus::Detached {
                preferred_monitor_id: None,
            };
        }
        &self.status
    }
}

pub struct StagePerformance {
    pub id: u64,
    pub show_id: i64,
    pub item_id: i64,
    disc: String,
    brand: String,
    pub is_external: bool,
}

impl StagePerformance {
    pub fn new(show_id: i64, item_id: i64, disc: String, brand: String) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            show_id,
            item_id,
            disc,
            brand,
            is_external: false,
        }
    }

    pub fn external(show_id: i64, item_id: i64) -> Self {
        let mut turn = Self::new(show_id, item_id, String::new(), String::new());
        turn.is_external = true;
        turn
    }

    pub fn complete(&self, store: &mut Store) -> Result<(), SyncError> {
        if get_show(store, self.show_id)?.mode == ShowMode::Connected {
            connected_complete_item(store, self.show_id, self.item_id, &self.disc, &self.brand)?;
        } else {
            complete_item(store, self.show_id, self.item_id, &self.disc, &self.brand)?;
        }
        Ok(())
    }
}
