use std::collections::HashMap;
use std::sync::Arc;

use midir::{Ignore, MidiInput, MidiInputConnection};
use thiserror::Error;

use crate::profile::{BoothAction, ControlBindings, MidiMessageKind};

#[derive(Debug, Error)]
pub enum ControlError {
    #[error("MIDI subsystem initialization failed: {0}")]
    MidiInit(String),
    #[error("MIDI port connection failed: {0}")]
    MidiConnect(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MidiEvent {
    pub channel: u8,
    pub kind: MidiMessageKind,
    pub number: u8,
    pub value: u8,
}

/// Unified keyboard + USB MIDI / HID `BoothAction` dispatcher configured from
/// `CustomizationProfile::bindings` (US10, HC09).
#[derive(Debug, Clone)]
pub struct BoothActionDispatcher {
    keyboard: HashMap<String, BoothAction>,
    midi: HashMap<(u8, MidiMessageKind, u8), BoothAction>,
}

impl BoothActionDispatcher {
    #[must_use]
    pub fn from_bindings(bindings: &ControlBindings) -> Self {
        let mut keyboard = HashMap::with_capacity(bindings.keyboard.len());
        for kb in &bindings.keyboard {
            keyboard.insert(normalize_shortcut(&kb.shortcut), kb.action);
        }

        let mut midi = HashMap::with_capacity(bindings.midi.len());
        for mb in &bindings.midi {
            midi.insert((mb.channel, mb.kind, mb.number), mb.action);
        }

        Self { keyboard, midi }
    }

    /// Resolves a normalized keyboard shortcut string (e.g. `"Ctrl+Enter"`, `"/"`, `"Space"`).
    #[must_use]
    pub fn resolve_keyboard(&self, shortcut: &str) -> Option<BoothAction> {
        self.keyboard.get(&normalize_shortcut(shortcut)).copied()
    }

    /// Resolves a raw 3-byte MIDI message (`NoteOn` vel > 0, or `ControlChange` val >= 64).
    #[must_use]
    pub fn resolve_midi_bytes(&self, msg: &[u8]) -> Option<BoothAction> {
        let event = parse_midi_bytes(msg)?;
        match event.kind {
            MidiMessageKind::NoteOn if event.value == 0 => None,
            MidiMessageKind::ControlChange if event.value < 64 => None,
            _ => self
                .midi
                .get(&(event.channel, event.kind, event.number))
                .copied(),
        }
    }
}

/// Normalizes modifier order and casing so `"shift+ctrl+s"` matches `"Ctrl+Shift+S"`.
#[must_use]
pub fn normalize_shortcut(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == "+" {
        return "+".to_string();
    }
    let parts: Vec<&str> = trimmed
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() <= 1 {
        return trimmed.to_ascii_lowercase();
    }

    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut meta = false;
    let mut key = String::new();

    for part in parts {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" | "option" => alt = true,
            "shift" => shift = true,
            "meta" | "cmd" | "super" => meta = true,
            other => key = other.to_string(),
        }
    }

    let mut out = Vec::new();
    if ctrl {
        out.push("ctrl");
    }
    if alt {
        out.push("alt");
    }
    if shift {
        out.push("shift");
    }
    if meta {
        out.push("meta");
    }
    if !key.is_empty() {
        out.push(&key);
    }
    out.join("+")
}

/// Parses a standard 3-byte channel voice MIDI message (NoteOn `0x9n` or CC `0xBn`).
#[must_use]
pub fn parse_midi_bytes(msg: &[u8]) -> Option<MidiEvent> {
    if msg.len() < 3 {
        return None;
    }
    let status = msg[0];
    let kind = match status & 0xF0 {
        0x90 => MidiMessageKind::NoteOn,
        0xB0 => MidiMessageKind::ControlChange,
        _ => return None,
    };
    Some(MidiEvent {
        channel: status & 0x0F,
        kind,
        number: msg[1] & 0x7F,
        value: msg[2] & 0x7F,
    })
}

/// Lists connected USB MIDI input port names without failing if no devices are attached.
#[must_use]
pub fn list_midi_input_ports() -> Vec<String> {
    let Ok(midi_in) = MidiInput::new("micup-hoster-probe") else {
        return Vec::new();
    };
    midi_in
        .ports()
        .iter()
        .filter_map(|p| midi_in.port_name(p).ok())
        .collect()
}

/// Live USB MIDI controller listener bridging hardware pads/buttons to `BoothAction`.
pub struct MidiControllerListener {
    _connections: Vec<MidiInputConnection<()>>,
}

impl MidiControllerListener {
    /// Connects to all available MIDI input ports and invokes `on_action` on matching bindings.
    pub fn connect_all<F>(
        dispatcher: Arc<BoothActionDispatcher>,
        on_action: Arc<F>,
    ) -> Result<Self, ControlError>
    where
        F: Fn(BoothAction) + Send + Sync + 'static,
    {
        let probe = MidiInput::new("micup-hoster-midi")
            .map_err(|e| ControlError::MidiInit(e.to_string()))?;
        let port_count = probe.ports().len();
        drop(probe);

        let mut connections = Vec::new();
        for idx in 0..port_count {
            let mut midi_in = MidiInput::new(&format!("micup-hoster-midi-{idx}"))
                .map_err(|e| ControlError::MidiInit(e.to_string()))?;
            midi_in.ignore(Ignore::Sysex | Ignore::Time | Ignore::ActiveSense);
            let ports = midi_in.ports();
            let Some(port) = ports.get(idx) else {
                continue;
            };
            let port_name = midi_in
                .port_name(port)
                .unwrap_or_else(|_| format!("midi-{idx}"));
            let disp = Arc::clone(&dispatcher);
            let cb = Arc::clone(&on_action);
            let conn = midi_in
                .connect(
                    port,
                    &port_name,
                    move |_stamp, message, _| {
                        if let Some(action) = disp.resolve_midi_bytes(message) {
                            cb(action);
                        }
                    },
                    (),
                )
                .map_err(|e| ControlError::MidiConnect(e.to_string()))?;
            connections.push(conn);
        }

        Ok(Self {
            _connections: connections,
        })
    }
}
