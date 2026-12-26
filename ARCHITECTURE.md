# Architecture — `micup.live/hoster`

> Disposability notice ([AGENTS.md](AGENTS.md)): Module boundaries, structs, SQLite tables, and UI components below describe the target design—not sacred monuments. Reshape them directly when requirements evolve, provided [USER_STORIES.md](docs/USER_STORIES.md) and [CONTRACTS.md](docs/CONTRACTS.md) pass.

---

## 1. System Topology

`micup.live/hoster` is a GPL-3.0 native desktop application split into three strict runtime rings:
1. **`crates/hoster-core` (Headless Rust Domain & Engine):** Owns all business invariants, SQLite persistence, library indexing, media/CD+G decoding, Rubber Band R3 DSP, lock-free `cpal` audio mixing, `micup.live` REST sync, MIDI input, and sanitized `StageProjection` assembly. Compiles and runs contract tests (`cargo test`) headlessly with zero WebKit/windowing dependencies.
2. **`src-tauri/` (Thin Desktop Shell & IPC Adapter):** Manages Tauri v2 windows (`booth` and `stage`), monitor hot-plug listeners, OS keyring credential storage, capability-scoped `stage-media://` streaming, and thin IPC commands/events delegating to `hoster-core`.
3. **`ui/` (Vite 7 + Preact 10 + Signals Frontend):** Renders two isolated entrypoints (`booth.html` and `stage.html`) sharing "Dark Sticker Energy" design tokens driven by `CustomizationProfile`.

```mermaid
flowchart TB
    subgraph UI["ui/ (Vite + Preact + Signals)"]
        BoothUI["Booth Console (booth.html)"]
        StageUI["Stage Display (stage.html)"]
    end

    subgraph Shell["src-tauri/ (Thin Tauri v2 Adapter)"]
        IPC["IPC Commands & Event Broadcaster"]
        MonMgr["Monitor Hot-Plug & Window Guard"]
        MediaProto["stage-media:// Ephemeral Streamer"]
        Keyring["OS Keyring PAT Store"]
    end

    subgraph Core["crates/hoster-core (Headless Rust)"]
        Profile["profile (Declarative CustomizationProfile)"]
        Queue["queue (Offline Manual + Connected Outbox/Sync)"]
        Client["client (micup.live REST + ?since=v + S3 Import)"]
        Library["library (Scanner + Parser + Fuzzy Search)"]
        Store["store (SQLite WAL + Checksummed Migrations)"]
        StageProj["stage (Sanitized StageProjection State)"]
        Media["media (ZIP + CD+G R-W + LRC + Symphonia/FFmpeg + EBU R128)"]
        Audio["audio (Dual-Bus State Machine + Rubber Band R3 + Lock-Free cpal)"]
    end

    BoothUI <-->|"Tauri IPC"| IPC
    StageUI <--|"StageProjection + CD+G Frames"| IPC
    StageUI <--|"Muted Video Slave"| MediaProto
    IPC --> Core
    MonMgr --> StageProj
    Keyring --> Client
    Queue <--> Store
    Queue <--> Client
    Library <--> Store
    Library --> Media
    Queue --> StageProj
    Audio -->|"Master Audio PTS"| StageProj
    Media -->|"Lock-Free SPSC Ring Buffers"| Audio
    Audio -->|"cpal Stereo / 4-Ch Split"| HW["External Hardware Audio Mixer"]
```

---

## 2. Repository Layout

```text
hoster/
├── AGENTS.md
├── ARCHITECTURE.md
├── PLAN.md
├── LICENSE                       # GPL-3.0-only
├── .mise.toml                    # Pinned rust, node, python, shellcheck, convco, lefthook, sonar
├── lefthook.yml                  # Parallel pre-commit: mise run check + mise run lint:sonar
├── Cargo.toml                    # Workspace: crates/hoster-core, src-tauri
├── docs/
│   ├── USER_STORIES.md           # Sacred user journeys (US01–US10)
│   └── CONTRACTS.md              # Sacred behavioral contracts (HC01–HC10)
├── mise-tasks/                   # Executable leaf task scripts (#MISE headers, <= 600 lines)
├── scripts/
│   └── check-hotspots.py         # Enforces <= 600 lines per file (warn > 500)
├── crates/
│   └── hoster-core/
│       └── src/
│           ├── lib.rs
│           ├── profile.rs        # CustomizationProfile + DefaultDarkSticker preset (HC09)
│           ├── store/            # SQLite WAL connection pool, checksummed migrations, repos
│           ├── library/          # Folder watcher, filename/disc parser, trk_ hash, search
│           ├── media/            # ZIP reader, CD+G R-W VM, LRC parser, audio decoder, LUFS/silence
│           ├── audio/            # Rubber Band R3 FFI, limiter, dual-bus mixer, lock-free cpal callback
│           ├── queue/            # Show lifecycle, offline manual ops, connected outbox & 409 reconciler
│           ├── client/           # micup.live HTTP client (PAT auth, ?since=v, presigned S3 sync)
│           ├── stage/            # Public-only StageProjection builder & scene state machine (HC04)
│           └── control/          # Action dispatcher & MIDI/HID listener (midir)
├── src-tauri/
│   ├── tauri.conf.json
│   └── src/
│       ├── main.rs
│       ├── commands.rs           # Thin Tauri command adapters
│       ├── monitors.rs           # HDMI hot-plug watcher & borderless Stage window controller
│       ├── protocol.rs           # Ephemeral token-gated stage-media:// video byte-range handler
│       └── keyring.rs            # OS credential store wrapper (with CI env fallback)
└── ui/
    ├── booth.html
    ├── stage.html
    ├── scripts/
    │   └── check-tokens.js       # Enforces token-only CSS (zero rogue hex/inline styles)
    └── src/
        ├── styles/
        │   └── tokens.css        # "Dark Sticker Energy" tokens synced with ../server
        ├── shared/               # Typed IPC bindings, profile signal, shortcut router
        ├── booth/                # Transport bar, waveform, queue/staging, clickless search, sync bar
        └── stage/                # Idle/QR scene, Call-to-Stage bumper, WebGL/Canvas CD+G + Video slave
```

---

## 3. Core Subsystems

### 3.1 Dual-Bus Audio & DSP Engine (`hoster_core::audio`, `HC01`, `HC02`)

```mermaid
flowchart LR
    subgraph Worker["Non-RT Producer Threads"]
        S_Dec["Stage Decoder (ZIP/MP3/OGG/WAV/MP4)"] --> S_Mux["Multiplex Router (L/R/Stereo)"]
        S_Mux --> S_Gain["EBU R128 Gain (-14 LUFS)"]
        S_Gain --> S_RB["Rubber Band R3 Finer (Key ±6st, Tempo ±20%)"]
        S_RB --> S_Lim["True-Peak Brickwall Limiter (-1.0 dBTP)"]

        V_Dec["Vibe Deck A/B Decoders"] --> V_Gain["EBU R128 Gain + Deck Crossfade"]
        V_Gain --> V_Lim["True-Peak Limiter"]
    end

    S_Lim ==>|"rtrb Lock-Free Ring"| RT
    V_Lim ==>|"rtrb Lock-Free Ring"| RT

    subgraph RT["cpal Real-Time Callback (Zero Alloc / Zero Lock)"]
        Env["Auto-Transition Envelope Generator"]
        Mix["Stage * Env_S + Vibe * Env_V (or Split Ch 1/2 + Ch 3/4)"]
        Clk["Atomic AudioClock (Master PTS)"]
        Env --> Mix --> Clk
    end
```

- **Thread Isolation (`HC01`):** `cpal`'s render callback reads only from two pre-allocated `rtrb` SPSC float32 ring buffers (`Stage` and `Vibe`) and atomic parameter cells (`AtomicU32`/`AtomicU64` bit-cast floats + SPSC command ring). If a producer ring underruns, the callback pads zeros and increments an atomic `xrun_count` metric without blocking.
- **Rubber Band R3 FFI:** Links `librubberband` C API (`RubberBandOptionProcessRealTime | RubberBandOptionEngineFiner | RubberBandOptionPitchHighConsistency | RubberBandOptionChannelsTogether`). Key shifts (`2^(semitones / 12.0)`) and time ratios (`1.0 / tempo_ratio`) update per-chunk on the Stage DSP worker thread so changes apply in `< 35ms` with zero click artifacts.
- **Loudness & Silence Trimming:**
  - `ebur128` computes integrated loudness and true peak offline during library scan (or fast pre-scan on unindexed files). Stage gain offset = `clamp(target_lufs - track_lufs, -18.0, +12.0) dB` applied **before** Rubber Band R3; lookahead true-peak limiter (`-1.0 dBTP`) runs **after** Rubber Band R3 to catch pitch-shift phase peaks.
  - `lead_in_ms` skips dead intro silence on **Start Singer** (backed off by `150ms` safety pre-roll and capped before the first CD+G/LRC lyric packet).
  - `tail_out_ms` triggers auto-completion once audio remains below `-45 dBFS` for `1.5s` **after** the final CD+G draw packet / `.lrc` line.
- **Auto-Transition State Machine:**
  - States: `IdleVibe` -> `CallToStage` (Vibe continues, Stage TV shows welcome bumper) -> `CrossfadeToStage` (~2.0s S-curve fade out of Vibe while Stage starts at `lead_in_ms`) -> `StageActive` (Vibe paused in memory) -> `CrossfadeToVibe` (~2.0s Stage fade out, Vibe resumes & swells to ducked intermission level, e.g. `-6 dB`).
  - Any Stage decode failure immediately transitions to `CrossfadeToVibe` and surfaces a booth alert—never stranding the venue in silence.
- **External Hardware Mixer Routing:** Outputs unified stereo (`Ch 1/2`) by default, or dual-stereo (`Ch 1/2 = Stage`, `Ch 3/4 = Vibe / Headphone Cue`) on 4+ channel USB interfaces. No software microphone pass-through exists.

### 3.2 Media, CD+G & Synced Video Pipeline (`hoster_core::media`, `HC03`, `HC04`)
- **In-Memory `.zip` Streaming:** Reads `.zip` central directory in memory, pairs the `.cdg` entry with `.mp3`/`.ogg`/`.wav`/`m4a` case-insensitively, and feeds `symphonia` from memory buffers—zero temp-folder extraction or disk clutter.
- **CD+G Virtual Machine:** Pure-Rust R–W packet interpreter (`75 packets/sec = 300 subchannel packs/sec`), maintaining the `300x216` 4-bit color index plane, 16-entry RGBA CLUT, border index, `h_offset`/`v_offset` scroll registers, and memory-preset keyframe snapshots every `5s` for instant seek. Emits dirty RGBA frames synchronized to `AudioClock` (`audio_pts_ms * tempo_ratio`), rendered via nearest-neighbor + sharp pixel-AA shader on the Stage `<canvas>` so 1990s typography looks razor-sharp at 1080p/4K.
- **Video Karaoke (`MP4`/`WebM`/`MKV`) Without A/V Drift:**
  - Audio track is decoded in Rust (`symphonia`, falling back to `ffmpeg` PCM pipe for `MKV`/Opus/AC-3) so video karaoke gets identical **Rubber Band R3 key shifting, multiplex routing, LUFS auto-gain, and multi-channel USB output** as CD+G tracks.
  - Visual stream is served to a `<video muted>` element in `stage.html` via Tauri custom protocol `stage-media://<ephemeral-128bit-token>` (supporting HTTP byte-range `206 Partial Content`). The ephemeral token rotates on every track load and resolves in Rust memory—**zero local file paths ever enter the Stage WebView**.
  - Stage video playback slaves to `AudioClock` (`video.playbackRate = tempo_ratio`; soft rate nudge `±2%` when drift is `15–60ms`, hard `currentTime` snap if `> 60ms`). For containers unsupported by the OS WebView (e.g., certain `.mkv` codecs), `hoster-core` transparently transcodes/remuxes the visual stream or pipes frames via `ffmpeg`.
- **External `video_url` Handoff (`US09`):** Tracks carrying an external `video_url` (and no local file) transition the dual-bus engine to `ExternalStageActive` (fading out Vibe Bus), open/control the external browser/window target, hold cloud status at `up_next`, and fade Vibe Bus back in when the KJ clicks **Complete**.

### 3.3 Library Indexing, Deterministic IDs & `< 50ms` Search (`hoster_core::library`, `US01`, `HC03`)
- **Filename & Tag Extractor:** Parses ID3v2/Vorbis/MP4 atoms combined with karaoke filename conventions (`SC8812-04 - Queen - Bohemian Rhapsody.zip`, `Artist - Title [Zoom].mp4`), resolving known manufacturer disc prefixes (`SC`, `CB`, `SF`, `ZM`, `KV`, `PHM`, `SBI`, `PT`, etc.) aligned with `../server`'s reference catalog.
- **Byte-Exact `micup` `song_id`:** Computes `trk_<first-24-hex-of-sha256>` over `artist\0title\0genre\0disc\0video_url[\0source]` using the exact normalization rules in `../server/internal/catalog/compiler.go`.
- **Fast Search & Version Grouping:** Maintains an in-memory normalized token index hydrated from SQLite `tracks` on startup (~15–25 MB RAM for 100,000 tracks). Keystroke queries execute tokenized prefix + fuzzy edit-distance scoring in `< 10ms` (well under the `50ms` budget), grouping results by `canonical_key` (`norm_artist:::norm_title`) and sorting versions by `brand_preferences` so the KJ's preferred manufacturer sits on top with an inline disc/version selector.

### 3.4 SQLite Schema & Atomic Persistence (`hoster_core::store`, `HC07`, `HC10`)
Single SQLite database in the OS app-data directory (`WAL` mode, `synchronous = NORMAL`, `foreign_keys = ON`), managed by checksummed embedded SQL migrations (`schema_migrations(version, sha256, applied_at)`):
1. `library_roots`: Watched media folders and scan status.
2. `tracks`: Local media index (`id`, `song_id`, `canonical_key`, `file_path`, `format`, `artist`, `title`, `genre`, `disc`, `brand`, `duration_ms`, `integrated_lufs`, `true_peak_dbtp`, `lead_in_ms`, `tail_out_ms`, `mtime_ns`, `file_size`, `is_available`).
3. `brand_preferences`: Ordered brand priority for default version selection.
4. `shows`: Active and historical show sessions (`mode` = `'offline' | 'connected'`, `cloud_event_id`, `cloud_songbook_id`, `join_code`, `venue_name`, `name`, `status`, `rotation_mode`, `queue_version`, `current_round`, `announcement`).
5. `queue_items`: Unified local queue and session history (`id`, `show_id`, `cloud_request_id`, `singer_name`, `track_id`, `song_id`, `song_title`, `song_artist`, `is_write_in`, `video_url`, `key_change`, `notes`, `decline_reason`, `played_disc`, `played_brand`, `status`, `local_rank`, `round`, `singer_turn`, `created_at`, `updated_at`, `performed_at`).
6. `sync_outbox`: Durable ordered mutation log for Connected Mode (`seq`, `show_id`, `idempotency_key`, `op_kind`, `target_cloud_id`, `expected_queue_version`, `payload_json`, `performed_at`, `attempts`, `conflict_json`).
7. `vibe_sources` & `vibe_tracks`: Filler music folders/playlists, LUFS analysis, and playback cursor.
8. `settings`: Non-secret device preferences (audio output device, stereo vs. 4-ch split, target Stage monitor EDID/name, cloud songbook path-prefix remaps).

### 3.5 Mode Boundary & `micup.live` Sync Engine (`hoster_core::queue` + `client`, `HC05`–`HC08`)
- **Offline Mode (`mode = 'offline'`):** `client` sync task is not spawned; zero sockets open. Queue mutations (`add_walkup`, `reorder`, `defer_3`, `call_to_stage`, `complete`, `remove`) commit directly to `queue_items`.
- **Connected Mode (`mode = 'connected'`):**
  - **PAT Storage:** `mk_live_` token retrieved from OS keyring (`keyring` crate) into zeroize-on-drop memory; sent via `Authorization: Bearer mk_live_...` to `https://micup.live/api/v1` (overridable to `http://localhost:8080/api/v1` in dev).
  - **Conditional Poll Loop:** Every `2.5s` (when outbox is idle), calls `GET /api/v1/events/{id}/requests?since={queue_version}`. `204 No Content` costs 0 payload bytes; `200 OK` reconciles `queue_items` and advances `queue_version` inside one SQLite transaction, resolving `song_id` -> local preferred `track_id` and pre-populating `key_change`.
  - **Fenced Outbox Drain:** Local host actions (`accept`, `reject` + `decline_reason`, `call_up_next`, `complete` + `played_disc`/`played_brand`/`performed_at`, `defer`, `reorder`) write to `queue_items` + `sync_outbox` atomically and wake the sync worker immediately:
    - Sends `expected_queue_version` and `Idempotency-Key: <outbox.idempotency_key>`.
    - On `200 OK`: deletes the `sync_outbox` row and advances `shows.queue_version` to `X-Queue-Version`.
    - On network failure / `5xx` / `429`: retains outbox row (preserving `Idempotency-Key` and `performed_at`), switches UI badge to `Offline — Queuing Sync`, and retries with jittered backoff (`Retry-After` respected).
    - On `409 queue_version_conflict`: fetches authoritative `GET /api/v1/events/{id}/requests`, drops already-satisfied terminal status ops, auto-rebases unambiguous single-item status transitions (`up_next`/`completed`) onto the new `current_queue_version` (max 1 retry), and pauses reorder conflicts for explicit 1-click host choice (`Keep Local Order` vs. `Use Cloud Order`).
  - **Catalog Sync:** Compiles local `tracks` into the server's import manifest schema (enforcing `<= 50 MiB`), requests `POST /api/v1/songbooks/{id}/import-uploads`, `PUT`s directly to the presigned S3 URL, calls `POST .../import-jobs/{jobID}/complete`, and polls job completion. Pull sync paginates `GET /api/v1/songbooks/{id}/songs` and applies local root prefix remapping.

### 3.6 Zero-Leakage Stage Display & HDMI Hot-Plug (`hoster_core::stage` + `src-tauri::monitors`, `HC04`)
- **`StageProjection` Firewall:** Rust constructs a dedicated `StageProjection` struct (`scene: Idle | CallToStage | Performance`, `on_stage: Option<PublicStageSinger>`, `on_deck: Vec<PublicStageSinger>`, `announcement: Option<String>`, `join_url: Option<String>`, `qr_svg: Option<String>`, `visual_mode: Cdg | Video { media_token } | Lrc { lines, active_idx } | Visualizer`). Compile-time type isolation makes leaking `file_path`, `notes`, or `mk_live_` impossible.
- **HDMI Hot-Plug Survival:** `monitors.rs` polls/listens for monitor topology changes without blocking audio. If the assigned Stage display disappears, the `stage` WebView hides/parks cleanly while audio keeps playing and a Booth banner notes `Stage Display Disconnected`; when a matching monitor EDID/connector returns, borderless fullscreen restores automatically on that monitor.

### 3.7 Declarative Customization Profile & Booth UI (`hoster_core::profile` + `ui/`, `HC09`)
- **`CustomizationProfile`:** Single Rust + TypeScript mirrored schema holding:
  - `theme`: "Dark Sticker Energy" semantic CSS token map (`#0b0b10` obsidian bg, `#13131c` surface, `#f5c842` Mic Yellow, `#2ee6d6` Icon Cyan, `#5aeb5a` live LED, `2px` crisp borders, `6px` radius, `4px 4px 0 #050508` hard shadow, `Syne` / `Plus Jakarta Sans` / `JetBrains Mono`).
  - `layout`: 3-pane dock proportions (Compact Transport + Vibe Strip header; Live Queue & Staging Inbox left/center; Clickless Library Search right), font scale, waveform cues.
  - `stage`: Corner QR visibility during performance, ticker cadence, idle backdrop shader/brand card, call-to-stage hold behavior.
  - `transitions`: `fade_to_stage_ms` (`2000`), `fade_to_vibe_ms` (`2000`), `vibe_intermission_db` (`-6.0`), `target_lufs` (`-14.0`), `silence_threshold_dbfs` (`-45.0`).
  - `bindings`: Default keyboard shortcuts (`/` search, `Space` play/pause, `Enter` call/start singer, `Ctrl+Enter` complete/next, `Ctrl+D` defer +3, `[` / `]` / `\` key `-1` / `+1` / `0`, `M` multiplex cycle, `Ctrl+Shift+S` skip filler) + MIDI CC/Note action table.
- Initialized solely from `CustomizationProfile::default_dark_sticker()` in code today; zero local theme-editor bloat.
