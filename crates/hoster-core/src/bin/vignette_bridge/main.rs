//! Headless HTTP + event bridge exposing real `hoster-core` state (SQLite WAL,
//! SearchIndex, scan_root, StageProjection, Queue, Connected Outbox/Sync, and
//! MicupClient) to Playwright vignettes.

mod cloud_dispatch;
mod queue_dispatch;

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hoster_core::client::{MicupClient, SecretToken};
use hoster_core::library::search::SearchIndex;
use hoster_core::queue::outbox::list_outbox;
use hoster_core::queue::recover_session;
use hoster_core::queue::types::QueueItem;
use hoster_core::stage::{
    MonitorDescriptor, StageDisplayManager, StageProjection, StageScene, StageVisualMode,
};
use hoster_core::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize)]
pub struct BridgeEvent {
    pub seq: u64,
    pub target: String,
    pub event: String,
    pub payload: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CueState {
    pub lead_in_ms: u64,
    pub tail_out_ms: u64,
    pub waveform_peaks: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransportState {
    pub scene: StageScene,
    pub is_playing: bool,
    pub tempo_ratio: f32,
    pub multiplex_mode: String,
    pub vibe_playing: bool,
    pub vibe_shuffle: bool,
    pub vibe_intermission_db: f32,
    pub audio_device: Option<String>,
    pub audio_routing: String,
    pub audio_pts_ms: u64,
    pub duration_ms: u64,
    pub vibe_now_playing: Option<String>,
    pub cue: CueState,
}

impl Default for TransportState {
    fn default() -> Self {
        Self {
            scene: StageScene::Idle,
            is_playing: false,
            tempo_ratio: 1.0,
            multiplex_mode: "stereo".to_string(),
            vibe_playing: true,
            vibe_shuffle: true,
            vibe_intermission_db: -6.0,
            audio_device: None,
            audio_routing: "unified_stereo".to_string(),
            audio_pts_ms: 0,
            duration_ms: 0,
            vibe_now_playing: Some("Neon Lounge Groove".to_string()),
            cue: CueState::default(),
        }
    }
}

pub struct BridgeState {
    pub db_path: PathBuf,
    pub store: Store,
    pub search_index: SearchIndex,
    pub display_manager: StageDisplayManager,
    pub monitors: Vec<MonitorDescriptor>,
    pub transport: TransportState,
    pub visual_mode: StageVisualMode,
    pub pat: Option<SecretToken>,
    pub api_base_url: String,
    pub events: VecDeque<BridgeEvent>,
    pub next_seq: u64,
}

impl BridgeState {
    fn new(db_path: PathBuf, api_base_url: String) -> Self {
        let store = Store::open(&db_path).expect("open vignette SQLite store");
        let tracks = store.list_tracks().unwrap_or_default();
        let brands = store.list_brand_preferences().unwrap_or_default();
        let monitors = vec![
            MonitorDescriptor {
                id: "eDP-1:1440x900".to_string(),
                name: "Booth Laptop".to_string(),
                width: 1440,
                height: 900,
                x: 0,
                y: 0,
                is_primary: true,
            },
            MonitorDescriptor {
                id: "HDMI-1:1920x1080".to_string(),
                name: "Venue Stage TV (HDMI)".to_string(),
                width: 1920,
                height: 1080,
                x: 1440,
                y: 0,
                is_primary: false,
            },
        ];
        let mut display_manager = StageDisplayManager::new();
        display_manager.reconcile_monitors(&monitors);

        let mut st = Self {
            db_path,
            store,
            search_index: SearchIndex::build(tracks, &brands),
            display_manager,
            monitors,
            transport: TransportState::default(),
            visual_mode: StageVisualMode::IdleBackdrop,
            pat: None,
            api_base_url,
            events: VecDeque::with_capacity(256),
            next_seq: 1,
        };
        st.restore_settings();
        st
    }

    pub fn restore_settings(&mut self) {
        if let Ok(Some(v)) = self.store.get_setting("audio_routing")
            && let Ok(s) = serde_json::from_str::<String>(&v)
        {
            self.transport.audio_routing = s;
        }
        if let Ok(Some(v)) = self.store.get_setting("vibe_intermission_db")
            && let Ok(db) = serde_json::from_str::<f32>(&v)
        {
            self.transport.vibe_intermission_db = db;
        }
        if let Ok(Some((_, shuffle, _))) = self.store.load_latest_vibe_source() {
            self.transport.vibe_shuffle = shuffle;
        }
    }

    pub fn emit(&mut self, target: &str, event: &str, payload: Value) {
        let seq = self.next_seq;
        self.next_seq += 1;
        if self.events.len() >= 256 {
            self.events.pop_front();
        }
        self.events.push_back(BridgeEvent {
            seq,
            target: target.to_string(),
            event: event.to_string(),
            payload,
        });
    }

    pub fn build_projection(&self) -> Result<StageProjection, String> {
        let recovered = recover_session(&self.store).map_err(|e| e.to_string())?;
        Ok(StageProjection::build(
            recovered.active_show.as_ref(),
            &recovered.active_queue,
            self.transport.scene,
            self.visual_mode.clone(),
            self.transport.audio_pts_ms,
            self.transport.tempo_ratio,
            self.transport.is_playing,
        ))
    }

    pub fn emit_projection(&mut self) {
        if let Ok(proj) = self.build_projection() {
            let val = serde_json::to_value(&proj).unwrap_or(Value::Null);
            self.emit("stage", "stage:projection", val.clone());
            self.emit("booth", "stage:projection", val);
        }
    }

    pub fn rebuild_search(&mut self) {
        let tracks = self.store.list_tracks().unwrap_or_default();
        let brands = self.store.list_brand_preferences().unwrap_or_default();
        self.search_index = SearchIndex::build(tracks, &brands);
    }

    pub fn client(&self) -> Result<MicupClient, String> {
        let tok = self
            .pat
            .clone()
            .ok_or_else(|| "No micup.live PAT configured".to_string())?;
        MicupClient::new(self.api_base_url.clone(), Some(tok)).map_err(|e| e.to_string())
    }

    pub fn list_staging(&self, show_id: i64) -> Vec<QueueItem> {
        let Ok(mut stmt) = self.store.conn().prepare(
            "SELECT id, show_id, cloud_request_id, singer_name, track_id, song_id,
                    song_title, song_artist, is_write_in, video_url, key_change,
                    notes, decline_reason, played_disc, played_brand, status,
                    local_rank, round, singer_turn, created_at, updated_at, performed_at
             FROM queue_items WHERE show_id = ?1 AND status = 'pending' ORDER BY id ASC",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([show_id], |r| {
            Ok(QueueItem {
                id: r.get(0)?,
                show_id: r.get(1)?,
                cloud_request_id: r.get(2)?,
                singer_name: r.get(3)?,
                track_id: r.get(4)?,
                song_id: r.get(5)?,
                song_title: r.get(6)?,
                song_artist: r.get(7)?,
                is_write_in: r.get::<_, i64>(8)? != 0,
                video_url: r.get(9)?,
                key_change: r.get::<_, i64>(10)? as i8,
                notes: r.get(11)?,
                decline_reason: r.get(12)?,
                played_disc: r.get(13)?,
                played_brand: r.get(14)?,
                status: r.get(15)?,
                local_rank: r.get(16)?,
                round: r.get(17)?,
                singer_turn: r.get(18)?,
                created_at: r.get(19)?,
                updated_at: r.get(20)?,
                performed_at: r.get(21)?,
            })
        }) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    pub fn active_conflict(&self, show_id: i64) -> Option<Value> {
        for entry in list_outbox(&self.store, show_id).ok()? {
            if let Some(ref raw) = entry.conflict_json
                && let Ok(val) = serde_json::from_str::<Value>(raw)
            {
                return Some(json!({
                    "seq": entry.seq,
                    "expected_queue_version": val.get("expected_queue_version").and_then(Value::as_i64).unwrap_or(entry.expected_queue_version),
                    "current_queue_version": val.get("current_queue_version").and_then(Value::as_i64).unwrap_or(entry.expected_queue_version),
                }));
            }
        }
        None
    }

    pub fn resolve_disc_brand(&self, item: &QueueItem) -> (String, String) {
        let tracks = self.store.list_tracks().unwrap_or_default();
        if let Some(tid) = item.track_id
            && let Some(t) = tracks.iter().find(|t| t.id == tid)
        {
            return (t.disc.clone(), t.brand.clone());
        }
        if !item.song_id.is_empty()
            && let Some(t) = tracks
                .iter()
                .find(|t| t.song_id == item.song_id && t.is_available)
        {
            return (t.disc.clone(), t.brand.clone());
        }
        (String::new(), String::new())
    }

    pub fn start_stage_visual(&mut self, item: &QueueItem) {
        self.transport.duration_ms = 210_000;
        self.transport.audio_pts_ms = 4_200;
        self.transport.cue = CueState {
            lead_in_ms: 4_200,
            tail_out_ms: 204_000,
            waveform_peaks: (0..64)
                .map(|i| {
                    if !(2..=61).contains(&i) {
                        8
                    } else {
                        30 + ((i * 19) % 65) as u8
                    }
                })
                .collect(),
        };
        self.visual_mode = StageVisualMode::Lrc {
            lines: vec![
                format!("♪ {} — {} ♪", item.song_title, item.song_artist),
                "Spotlight on the stage, crowd singing along".to_string(),
                "Raise the mic up — hit that chorus strong".to_string(),
                "Zero dead air, smooth transition back to Vibe".to_string(),
            ],
            active_index: Some(1),
        };
    }
}

fn dispatch_invoke(st: &mut BridgeState, cmd: &str, args: Value) -> Result<Value, String> {
    if let Some(res) = cloud_dispatch::try_dispatch_cloud(st, cmd, &args) {
        return res;
    }
    queue_dispatch::dispatch_local(st, cmd, args)
}

fn handle_http(mut stream: TcpStream, state: Arc<Mutex<BridgeState>>) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut header_end = None;
    let mut content_len = 0usize;
    while let Ok(n) = stream.read(&mut tmp) {
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if header_end.is_none()
            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let hdr = String::from_utf8_lossy(&buf[..pos]);
            for line in hdr.lines() {
                if let Some((k, v)) = line.split_once(':')
                    && k.eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse().unwrap_or(0);
                }
            }
        }
        if let Some(end) = header_end
            && buf.len() >= end + content_len
        {
            break;
        }
    }
    let Some(end) = header_end else {
        return;
    };
    let head = String::from_utf8_lossy(&buf[..end]);
    let first = head.lines().next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let target = parts.next().unwrap_or("/");
    let body = &buf[end..];

    if method == "OPTIONS" {
        let _ = write!(
            stream,
            "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\n\r\n"
        );
        return;
    }

    let (status, json_body) = if target == "/health" {
        (200, json!({ "ok": true }).to_string())
    } else if let Some(qs) = target.strip_prefix("/events?") {
        let mut since = 0u64;
        let mut win = "booth";
        for kv in qs.split('&') {
            if let Some((k, v)) = kv.split_once('=') {
                if k == "since" {
                    since = v.parse().unwrap_or(0);
                } else if k == "window" {
                    win = v;
                }
            }
        }
        let st = state.lock().unwrap_or_else(|e| e.into_inner());
        let evs: Vec<&BridgeEvent> = st
            .events
            .iter()
            .filter(|e| e.seq > since && e.target == win)
            .collect();
        (
            200,
            serde_json::to_string(&evs).unwrap_or_else(|_| "[]".to_string()),
        )
    } else if let Some(cmd) = target.strip_prefix("/invoke/") {
        let args: Value = serde_json::from_slice(body).unwrap_or(Value::Object(Default::default()));
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        match dispatch_invoke(&mut st, cmd, args) {
            Ok(v) => (200, json!({ "ok": true, "data": v }).to_string()),
            Err(e) => (400, json!({ "ok": false, "error": e }).to_string()),
        }
    } else {
        (404, json!({ "error": "not found" }).to_string())
    };

    let _ = write!(
        stream,
        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\n\r\n{json_body}",
        json_body.len()
    );
}

fn main() {
    let port: u16 = std::env::var("VIGNETTE_BRIDGE_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(17890);
    let db_path = std::env::var("VIGNETTE_DB_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("micup-hoster-vignette.sqlite"));
    let api_base = std::env::var("MICUP_API_BASE_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:18080/api/v1".to_string());

    let state = Arc::new(Mutex::new(BridgeState::new(db_path, api_base)));
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind vignette_bridge");
    println!("READY http://127.0.0.1:{port}");
    let _ = std::io::stdout().flush();

    for stream in listener.incoming().flatten() {
        let st = Arc::clone(&state);
        std::thread::spawn(move || handle_http(stream, st));
    }
}
