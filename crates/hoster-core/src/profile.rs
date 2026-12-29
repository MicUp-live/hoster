use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Single declarative customization surface for booth & stage appearance,
/// workspace layout, stage overlays, dual-bus transitions, and control bindings (HC09).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomizationProfile {
    pub profile_id: String,
    pub schema_version: u32,
    pub theme: ThemeTokens,
    pub layout: BoothLayout,
    pub stage: StageComposition,
    pub transitions: TransitionTimings,
    pub bindings: ControlBindings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeTokens {
    pub name: String,
    pub css_vars: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoothLayout {
    pub queue_pane_weight: f32,
    pub library_pane_weight: f32,
    pub font_scale: f32,
    pub show_waveform_cues: bool,
    pub compact_transport: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageComposition {
    pub show_corner_qr_during_performance: bool,
    pub ticker_interval_ms: u32,
    pub idle_backdrop: IdleBackdropStyle,
    pub hold_call_to_stage_until_start: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdleBackdropStyle {
    DarkStickerCard,
    AmbientVisualizer,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransitionTimings {
    pub fade_to_stage_ms: u32,
    pub fade_to_vibe_ms: u32,
    pub vibe_intermission_db: f32,
    pub target_lufs: f32,
    pub silence_threshold_dbfs: f32,
    pub lead_in_preroll_ms: u32,
    pub tail_out_hold_ms: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoothAction {
    FocusSearch,
    TogglePlayPause,
    CallOrStartSinger,
    CompleteAndNext,
    DeferSingerThree,
    KeyStepDown,
    KeyStepUp,
    KeyReset,
    CycleMultiplex,
    VibeSkipTrack,
    VibeTogglePlayPause,
    RestartStage,
    StopStage,
    ToggleTalkover,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBinding {
    pub shortcut: String,
    pub action: BoothAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MidiMessageKind {
    NoteOn,
    ControlChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MidiBinding {
    pub channel: u8,
    pub kind: MidiMessageKind,
    pub number: u8,
    pub action: BoothAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlBindings {
    pub keyboard: Vec<KeyBinding>,
    pub midi: Vec<MidiBinding>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProfileValidationError {
    #[error("profile_id must not be empty")]
    EmptyProfileId,
    #[error("missing required theme token: {0}")]
    MissingThemeToken(&'static str),
    #[error("theme token {0} has an empty value")]
    EmptyThemeToken(String),
    #[error("layout pane weights must be positive")]
    InvalidLayoutWeights,
    #[error("layout font_scale must be between 0.75 and 1.50")]
    InvalidFontScale,
    #[error("stage ticker_interval_ms must be > 0")]
    InvalidTickerInterval,
    #[error("transition timing {0} is out of valid range")]
    InvalidTransitionTiming(&'static str),
    #[error("keyboard shortcut must not be empty")]
    EmptyShortcut,
    #[error("duplicate keyboard shortcut: {0}")]
    DuplicateShortcut(String),
    #[error("missing required keyboard action binding: {0:?}")]
    MissingRequiredAction(BoothAction),
    #[error("invalid MIDI channel {0} (must be 0..=15)")]
    InvalidMidiChannel(u8),
    #[error("invalid MIDI note/CC number {0} (must be 0..=127)")]
    InvalidMidiNumber(u8),
    #[error("duplicate MIDI binding on channel {channel} ({kind:?} #{number})")]
    DuplicateMidiBinding {
        channel: u8,
        kind: MidiMessageKind,
        number: u8,
    },
}

pub const REQUIRED_THEME_TOKENS: &[&str] = &[
    "--color-bg",
    "--color-surface",
    "--color-surface-alt",
    "--color-surface-elevated",
    "--border-width",
    "--color-border",
    "--color-border-strong",
    "--color-text",
    "--color-text-muted",
    "--color-text-dim",
    "--color-ink-dark",
    "--color-on-accent",
    "--color-accent",
    "--color-chorus",
    "--color-live",
    "--color-error",
    "--color-warning",
    "--radius-card",
    "--radius-btn",
    "--shadow-sticker",
    "--font-display",
    "--font-sans",
    "--font-mono",
];

pub const REQUIRED_KEYBOARD_ACTIONS: &[BoothAction] = &[
    BoothAction::FocusSearch,
    BoothAction::TogglePlayPause,
    BoothAction::CallOrStartSinger,
    BoothAction::CompleteAndNext,
    BoothAction::DeferSingerThree,
    BoothAction::KeyStepDown,
    BoothAction::KeyStepUp,
    BoothAction::KeyReset,
    BoothAction::CycleMultiplex,
    BoothAction::VibeSkipTrack,
];

impl CustomizationProfile {
    /// Fixed compile-time default profile ("Dark Sticker Energy") aligned with
    /// `../server/docs/BRANDING_GUIDE.md` and `ui/src/styles/tokens.css`.
    #[must_use]
    pub fn default_dark_sticker() -> Self {
        let mut css_vars = BTreeMap::new();
        for (k, v) in [
            ("--color-bg", "#0b0b10"),
            ("--color-surface", "#13131c"),
            ("--color-surface-alt", "#1c1c28"),
            ("--color-surface-elevated", "#222233"),
            ("--border-width", "2px"),
            ("--color-border", "#28283c"),
            ("--color-border-strong", "#3b3b54"),
            ("--color-text", "#f8fafc"),
            ("--color-text-muted", "#a6b4c9"),
            ("--color-text-dim", "#8b9bb5"),
            ("--color-ink-dark", "#14110f"),
            ("--color-on-accent", "#14110f"),
            ("--color-accent", "#f5c842"),
            ("--color-chorus", "#2ee6d6"),
            ("--color-live", "#5aeb5a"),
            ("--color-error", "#ff5a5f"),
            ("--color-warning", "#fb923c"),
            ("--radius-card", "6px"),
            ("--radius-btn", "6px"),
            ("--shadow-sticker", "4px 4px 0 0 #050508"),
            (
                "--font-display",
                "'Syne', -apple-system, BlinkMacSystemFont, sans-serif",
            ),
            (
                "--font-sans",
                "'Plus Jakarta Sans', -apple-system, BlinkMacSystemFont, sans-serif",
            ),
            ("--font-mono", "'JetBrains Mono', 'Fira Code', monospace"),
        ] {
            css_vars.insert(k.to_string(), v.to_string());
        }

        Self {
            profile_id: "default-dark-sticker".to_string(),
            schema_version: 1,
            theme: ThemeTokens {
                name: "Dark Sticker Energy".to_string(),
                css_vars,
            },
            layout: BoothLayout {
                queue_pane_weight: 0.55,
                library_pane_weight: 0.45,
                font_scale: 1.0,
                show_waveform_cues: true,
                compact_transport: true,
            },
            stage: StageComposition {
                show_corner_qr_during_performance: true,
                ticker_interval_ms: 8_000,
                idle_backdrop: IdleBackdropStyle::DarkStickerCard,
                hold_call_to_stage_until_start: true,
            },
            transitions: TransitionTimings {
                fade_to_stage_ms: 2_000,
                fade_to_vibe_ms: 2_000,
                vibe_intermission_db: -6.0,
                target_lufs: -14.0,
                silence_threshold_dbfs: -45.0,
                lead_in_preroll_ms: 150,
                tail_out_hold_ms: 1_500,
            },
            bindings: ControlBindings {
                keyboard: vec![
                    KeyBinding {
                        shortcut: "/".to_string(),
                        action: BoothAction::FocusSearch,
                    },
                    KeyBinding {
                        shortcut: "Space".to_string(),
                        action: BoothAction::TogglePlayPause,
                    },
                    KeyBinding {
                        shortcut: "Enter".to_string(),
                        action: BoothAction::CallOrStartSinger,
                    },
                    KeyBinding {
                        shortcut: "Ctrl+Enter".to_string(),
                        action: BoothAction::CompleteAndNext,
                    },
                    KeyBinding {
                        shortcut: "Ctrl+D".to_string(),
                        action: BoothAction::DeferSingerThree,
                    },
                    KeyBinding {
                        shortcut: "[".to_string(),
                        action: BoothAction::KeyStepDown,
                    },
                    KeyBinding {
                        shortcut: "]".to_string(),
                        action: BoothAction::KeyStepUp,
                    },
                    KeyBinding {
                        shortcut: "\\".to_string(),
                        action: BoothAction::KeyReset,
                    },
                    KeyBinding {
                        shortcut: "M".to_string(),
                        action: BoothAction::CycleMultiplex,
                    },
                    KeyBinding {
                        shortcut: "Ctrl+Shift+S".to_string(),
                        action: BoothAction::VibeSkipTrack,
                    },
                    KeyBinding {
                        shortcut: "Ctrl+Shift+P".to_string(),
                        action: BoothAction::VibeTogglePlayPause,
                    },
                    KeyBinding {
                        shortcut: "Ctrl+Shift+D".to_string(),
                        action: BoothAction::ToggleTalkover,
                    },
                    KeyBinding {
                        shortcut: "Ctrl+Shift+R".to_string(),
                        action: BoothAction::RestartStage,
                    },
                    KeyBinding {
                        shortcut: "Ctrl+Shift+X".to_string(),
                        action: BoothAction::StopStage,
                    },
                ],
                midi: vec![
                    MidiBinding {
                        channel: 0,
                        kind: MidiMessageKind::NoteOn,
                        number: 36,
                        action: BoothAction::CallOrStartSinger,
                    },
                    MidiBinding {
                        channel: 0,
                        kind: MidiMessageKind::NoteOn,
                        number: 37,
                        action: BoothAction::TogglePlayPause,
                    },
                    MidiBinding {
                        channel: 0,
                        kind: MidiMessageKind::NoteOn,
                        number: 38,
                        action: BoothAction::CompleteAndNext,
                    },
                    MidiBinding {
                        channel: 0,
                        kind: MidiMessageKind::NoteOn,
                        number: 39,
                        action: BoothAction::DeferSingerThree,
                    },
                ],
            },
        }
    }

    /// Validates completeness and invariant bounds for any declarative profile.
    pub fn validate(&self) -> Result<(), ProfileValidationError> {
        if self.profile_id.trim().is_empty() {
            return Err(ProfileValidationError::EmptyProfileId);
        }

        for &token in REQUIRED_THEME_TOKENS {
            let value = self
                .theme
                .css_vars
                .get(token)
                .ok_or(ProfileValidationError::MissingThemeToken(token))?;
            if value.trim().is_empty() {
                return Err(ProfileValidationError::EmptyThemeToken(token.to_string()));
            }
        }

        if !self.layout.queue_pane_weight.is_finite()
            || !self.layout.library_pane_weight.is_finite()
            || self.layout.queue_pane_weight <= 0.0
            || self.layout.library_pane_weight <= 0.0
        {
            return Err(ProfileValidationError::InvalidLayoutWeights);
        }
        if !self.layout.font_scale.is_finite() || !(0.75..=1.50).contains(&self.layout.font_scale) {
            return Err(ProfileValidationError::InvalidFontScale);
        }
        if self.stage.ticker_interval_ms == 0 {
            return Err(ProfileValidationError::InvalidTickerInterval);
        }

        if self.transitions.fade_to_stage_ms == 0 || self.transitions.fade_to_stage_ms > 10_000 {
            return Err(ProfileValidationError::InvalidTransitionTiming(
                "fade_to_stage_ms",
            ));
        }
        if self.transitions.fade_to_vibe_ms == 0 || self.transitions.fade_to_vibe_ms > 10_000 {
            return Err(ProfileValidationError::InvalidTransitionTiming(
                "fade_to_vibe_ms",
            ));
        }
        if !(-24.0..=-6.0).contains(&self.transitions.target_lufs) {
            return Err(ProfileValidationError::InvalidTransitionTiming(
                "target_lufs",
            ));
        }
        if !(-70.0..=-20.0).contains(&self.transitions.silence_threshold_dbfs) {
            return Err(ProfileValidationError::InvalidTransitionTiming(
                "silence_threshold_dbfs",
            ));
        }
        if !(-30.0..=0.0).contains(&self.transitions.vibe_intermission_db) {
            return Err(ProfileValidationError::InvalidTransitionTiming(
                "vibe_intermission_db",
            ));
        }
        if self.transitions.lead_in_preroll_ms > 10_000 {
            return Err(ProfileValidationError::InvalidTransitionTiming(
                "lead_in_preroll_ms",
            ));
        }
        if self.transitions.tail_out_hold_ms > 10_000 {
            return Err(ProfileValidationError::InvalidTransitionTiming(
                "tail_out_hold_ms",
            ));
        }

        let mut seen_shortcuts = HashSet::new();
        let mut bound_actions = HashSet::new();
        for binding in &self.bindings.keyboard {
            let normalized = binding.shortcut.trim().to_ascii_lowercase();
            if normalized.is_empty() {
                return Err(ProfileValidationError::EmptyShortcut);
            }
            if !seen_shortcuts.insert(normalized) {
                return Err(ProfileValidationError::DuplicateShortcut(
                    binding.shortcut.clone(),
                ));
            }
            bound_actions.insert(binding.action);
        }
        for &required in REQUIRED_KEYBOARD_ACTIONS {
            if !bound_actions.contains(&required) {
                return Err(ProfileValidationError::MissingRequiredAction(required));
            }
        }

        let mut seen_midi = HashSet::new();
        for midi in &self.bindings.midi {
            if midi.channel > 15 {
                return Err(ProfileValidationError::InvalidMidiChannel(midi.channel));
            }
            if midi.number > 127 {
                return Err(ProfileValidationError::InvalidMidiNumber(midi.number));
            }
            if !seen_midi.insert((midi.channel, midi.kind, midi.number)) {
                return Err(ProfileValidationError::DuplicateMidiBinding {
                    channel: midi.channel,
                    kind: midi.kind,
                    number: midi.number,
                });
            }
        }

        Ok(())
    }
}
