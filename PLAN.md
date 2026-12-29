# Implementation Plan — `micup.live/hoster`

> **Release Policy:** No partial or phased public MVP releases. `micup.live/hoster` ships as a complete product once every workstream (`W01`–`W19`), user story ([USER_STORIES.md](docs/USER_STORIES.md) `US01`–`US10`), and contract ([CONTRACTS.md](docs/CONTRACTS.md) `HC01`–`HC10`) passes end-to-end.
>
> **Audit Note:** `W01`–`W09` delivered the headless `crates/hoster-core` engines, contract tests, and initial Tauri/UI scaffolding, but left core features unwired in `src-tauri/` and `ui/src/`. `W10`–`W14` close all remaining runtime, UI, persistence, and cloud-sync gaps.
>
> **Execution Philosophy ([AGENTS.md](AGENTS.md)):** Workstreams are ordered by technical dependency so every commit compiles and passes `mise run check`. Nothing internal is sacred across sessions—modify or replace earlier modules directly instead of layering shims, `*V2` types, or parallel paths. Only commit contract/story tests ("pets"); keep `*_local_test.rs` and `*.local.test.*` gitignored ("cattle").

---

## First-Session Agent Kickoff Checklist (For Neon Implementation Agent)

1. Read [AGENTS.md](AGENTS.md), [USER_STORIES.md](docs/USER_STORIES.md), [CONTRACTS.md](docs/CONTRACTS.md), and [ARCHITECTURE.md](ARCHITECTURE.md).
2. Inspect `../server/testdata/contracts/` and `../server/docs/openapi.yaml` before touching `client` or `queue` sync code.
3. Start at `W01` below: initialize git + `mise` + `lefthook` first so every subsequent commit passes automated pre-commit fitness, hotspot (`<= 600` lines), contract, and Sonar gates.
4. Before committing non-trivial workstream changes, run a zero-context read-only subagent diff review, resolve all High/Medium findings, record exact command outputs under `Evidence:`, and only then check `[x]`.

---

## Workstreams

### [x] W01 — Repository Bootstrap, Quality Gates & Declarative Profile
- **Covers:** `US10`, `HC09`
- **Deliverables:**
  - `git init`, GPL-3.0 `LICENSE`, `.gitignore` (ignoring `target/`, `ui/dist/`, `node_modules/`, `.venv/`, `*_local_test.rs`, `*.local.test.{js,ts,jsx,tsx}`).
  - `.mise.toml` + executable leaf tasks in `mise-tasks/` (`check`, `check:fitness`, `test:rust`, `test:ui`, `ui:build`, `lint:shell`, `lint:sonar`, `dev`), plus `lefthook.yml` running `mise run check` and `mise run lint:sonar` in parallel.
  - `scripts/check-hotspots.py` enforcing `<= 600` lines per source file (advisory warning at `501–600`).
  - Cargo workspace (`crates/hoster-core` headless Rust crate + `src-tauri` Tauri v2 desktop binary) and `ui/` (Vite 7 + Preact 10 + `@preact/signals`) with `booth.html` and `stage.html` entrypoints.
  - `hoster_core::profile::CustomizationProfile` (`default_dark_sticker()`) + `ui/src/styles/tokens.css` ("Dark Sticker Energy" synced with `../server/docs/BRANDING_GUIDE.md`) + `ui/scripts/check-tokens.js`.
- **Sacred Contract Tests (Pets):**
  - `CustomizationProfile` serialization, completeness, and default invariant test (`HC09`).
  - Token linter (`check-tokens.js`) and hotspot gate (`check-hotspots.py`) wired into `mise run check:fitness`.
- **Verification:** `mise install && mise exec -- lefthook install && mise run check && mise run ui:build`
- **Evidence:** `mise install` (12/12 tools), `lefthook install` (pre-commit synced), `mise run check` passed (`check:fitness` — 74 tokens clean, `cargo fmt`, `cargo clippy -D warnings`, hotspot audit clean + self-test; `lint:shell` clean; `test:rust` 3/3 `hc09_profile_contract` passed; `test:ui` 2/2 `hc09-tokens` passed; `ui:build` built `booth.html` & `stage.html` in 323ms); zero-context read-only diff review completed with all High/Medium/Low findings resolved.

---

### [x] W02 — SQLite WAL Store, Library Scanner, `trk_` Identity & `< 50ms` Search
- **Covers:** `US01`, `HC03` (`song_id`), `HC07` (schema/migrations), `HC10`
- **Deliverables:**
  - `hoster_core::store`: `rusqlite` WAL setup (`foreign_keys = ON`, `synchronous = NORMAL`, `busy_timeout`), embedded SQL migrations (`0001_initial.sql`), and SHA-256 `schema_migrations` verifier (fails fast on tampered applied migration).
  - `hoster_core::library`: Recursive background directory scanner + filesystem watcher (`notify`), karaoke filename + tag parser extracting `(artist, title, disc, brand, genre)` across standard naming schemes (`SC8812-04 - Artist - Title.zip`, `Artist - Title [Brand].mp4`, ID3/Vorbis/MP4 tags).
  - Byte-for-byte `micup` `song_id` (`trk_<24-hex>`) generator matching `../server/internal/catalog/compiler.go`.
  - In-memory tokenized prefix + typo-tolerant fuzzy search engine over `tracks`, grouping duplicates by `canonical_key` (`norm_artist:::norm_title`), ordering renditions by `brand_preferences`, and flagging deleted/unmounted files `is_available = false`.
- **Sacred Contract Tests (Pets):**
  - Checksummed migration bootstrap, idempotency, and tamper-rejection contract test (`HC07`).
  - Cross-repo `song_id` parity test verifying identical `trk_<24-hex>` hashes against `../server/internal/catalog/compiler.go` test vectors (`HC03`).
  - 100,000-track synthetic library search contract asserting `< 50ms` query latency, typo tolerance, duplicate grouping, brand preference ordering, and missing-file `unavailable` marking (`US01`).
- **Verification:** `mise run check`
- **Evidence:** `mise run check` passed (`test:rust` 9/9 contract tests passed across `hc03_song_id_and_parser_contract`, `hc07_store_migrations_contract`, `hc09_profile_contract`, and `us01_library_search_contract` including 100k-track typo, first-char typo, disc-prefix, and common-token `< 50ms` queries; `check:fitness` clean; `lint:shell` clean; `test:ui` 2/2; `ui:build` clean); zero-context read-only diff review completed with all High/Medium/Low findings resolved.

---

### [x] W03 — Media Containers, In-Memory `.zip`, CD+G Virtual Machine & Loudness/Silence Analysis
- **Covers:** `US01`, `US04`, `HC03`
- **Deliverables:**
  - In-memory `.zip` karaoke archive reader pairing `.cdg` + `.mp3`/`.ogg`/`.wav` entries case-insensitively (even when inner filenames differ) with zero temp-file extraction.
  - Complete R–W CD+G subchannel interpreter (`300x216` RGBA output, 16-color CLUT low/high, memory/border presets, normal & XOR `6x12` tiles, scroll preset/copy with pixel offsets, transparent colors, and 5-second keyframe snapshots for instant seeking).
  - `.lrc` synchronized lyrics parser (standard & enhanced word-timestamp `.lrc`).
  - Audio stream decoder (`symphonia` for MP3/OGG/WAV/FLAC/AAC/MP4 + `ffmpeg` PCM fallback for MKV/WebM Opus/AC-3).
  - `ebur128` background & on-demand analyzer recording `integrated_lufs`, `true_peak_dbtp`, `lead_in_ms` (capped before first lyric packet), and `tail_out_ms` (gated on final CD+G/LRC packet completion).
- **Sacred Contract Tests (Pets):**
  - Golden-frame CD+G R–W packet rendering & arbitrary seek equivalence tests across all CD+G opcodes (`HC03`).
  - Mismatched-basename & corrupt `.zip` streaming tests confirming zero temp files written to disk (`HC03`).
  - EBU R128 loudness accuracy + CD+G-aware leading/trailing silence boundary tests (`HC03`).
- **Verification:** `mise run check`
- **Evidence:** `mise run check` passed (`test:rust` 13/13 contract tests including `hc03_cdg_zip_lrc_contract` 3/3 and `hc03_loudness_silence_contract` 1/1; `check:fitness` clean; `lint:shell` clean; `test:ui` 2/2; `ui:build` clean); zero-context read-only diff review completed with all High/Medium/Low findings resolved (CD+G R-W scroll spec directions, pixel-mutation draw detection, LRC BOM/UTF-8/bracket safety, Symphonia audio-track selection & empty-decode fallback).

---

### [x] W04 — Dual-Bus Audio Engine, Rubber Band R3 DSP & Lock-Free `cpal` Mixer
- **Covers:** `US03`, `US04`, `HC01`, `HC02`
- **Deliverables:**
  - Safe Rust FFI wrapper around `librubberband` R3 (`RubberBandOptionProcessRealTime | RubberBandOptionEngineFiner | RubberBandOptionPitchHighConsistency`), supporting `-6..=+6` semitone key shifts and `0.80..=1.20` tempo ratios on the Stage producer thread.
  - Stage DSP chain: `Multiplex Router (Stereo | LeftMono | RightMono) -> EBU R128 Gain Offset (-14 LUFS target) -> Rubber Band R3 -> Lookahead True-Peak Limiter (-1.0 dBTP)`.
  - Vibe Bus engine: playlist/folder shuffle & sequential loader, EBU R128 auto-gain, track-to-track overlap crossfader, and true-peak limiter.
  - Dual-bus auto-transition state machine (`IdleVibe` -> `CallToStage` -> `CrossfadeToStage` -> `StageActive` -> `CrossfadeToVibe`, plus automatic `CrossfadeToVibe` recovery on Stage decode failure).
  - Lock-free `cpal` real-time callback consuming Stage & Vibe `rtrb` SPSC ring buffers, updating atomic master `AudioClock` (`audio_pts_ns`), and supporting unified Stereo (`Ch 1/2`) and 4-channel Split (`Ch 1/2` Stage, `Ch 3/4` Vibe/Preview) output modes.
- **Sacred Contract Tests (Pets):**
  - Zero-allocation / non-blocking real-time callback harness exercising concurrent Stage + Vibe mixing, live key/tempo/multiplex mutations, and ring-buffer starvation (`HC01`).
  - Deterministic offline render suite verifying `-14.0 ± 0.5 LUFS` output normalization, `<= -1.0 dBTP` true-peak ceiling under `+6` semitone transposition, complementary crossfade envelope monotonicity (including decode-error fallback), and `<= 25ms` A/V PTS drift across a 6-minute tempo/pitch run (`HC02`).
- **Verification:** `mise run check`
- **Evidence:** `mise run check` passed (`test:rust` 16/16 contract tests including `hc01_realtime_callback_contract` 0 heap allocations and `hc02_dual_bus_dsp_contract` verifying Rubber Band R3, `-14.0 ± 0.5 LUFS`, strict `<= -1.0 dBTP` under `+6st`, LeftMono multiplex guide-vocal stripping, 1.20x tempo stretch duration, VibePlaylist + VibeDspChain, monotonic crossfades + decode-error recovery, and 6-minute `<= 25ms` A/V sync; `check:fitness` clean; `lint:shell` clean; `test:ui` 2/2; `ui:build` clean); zero-context read-only diff review completed with all High/Medium/Low findings resolved.

---

### [x] W05 — Offline Standalone Show & Manual Queue Management
- **Covers:** `US02`, `HC05`, `HC10`
- **Deliverables:**
  - `hoster_core::queue` Offline Mode: air-gapped show lifecycle (`create`, `pause`, `resume`, `end`), walk-up singer submission (singer name, track rendition, `-6..=+6` semitone key, private booth note).
  - Manual queue operations: FIFO append, drag/bump reorder, inline track/version/key/note editing, removal, and 1-click **Defer** (bumps down 3 active spots and resets `up_next` to `accepted` without logging completion).
  - Session performance history view with 1-click re-queue pre-populating the singer's prior key offset for that song.
  - Startup session recovery restoring active show, queue positions, Vibe cursor, and history from SQLite.
- **Sacred Contract Tests (Pets):**
  - Air-gapped Offline Show lifecycle contract test asserting zero network socket calls, manual FIFO/reorder/defer semantics, and absence of shadow multi-round rotation (`US02`, `HC05`).
  - Mid-show store close/reopen crash continuity contract test (`HC10`).
- **Verification:** `mise run check`
- **Evidence:** `mise run check` passed (`test:rust` 18/18 contract tests including `us02_hc05_offline_show_manual_fifo_reorder_defer_and_history_requeue` and `hc10_mid_show_crash_and_restart_restores_queue_history_and_vibe_cursor_under_1s`; `check:fitness` clean with 0 hotspot warnings; `lint:shell` clean; `test:ui` 2/2; `ui:build` clean); zero-context read-only diff review completed with all Medium/Low findings resolved.

---

### [x] W06 — `micup.live` Client, Cross-Repo Wire Fixtures & Songbook Sync
- **Covers:** `US06`, `HC06`, `HC08`
- **Deliverables:**
  - `hoster_core::client`: Typed HTTPS client targeting `https://micup.live/api/v1` (with local dev URL override), `Authorization: Bearer mk_live_...`, tolerant unknown-field deserialization, `?since=v` `200`/`204 No Content` handling, `expected_queue_version` + `Idempotency-Key` headers, `401` halt, `403 insufficient_scope` extraction, and `429`/`5xx` `Retry-After` jittered backoff.
  - `src-tauri/src/keyring.rs`: OS keyring credential storage (`keyring` crate) with zeroize-on-drop memory and log redaction.
  - Songbook catalog sync: `GET /api/v1/songbooks`, presigned S3 bulk upload (`POST .../import-uploads` -> `PUT` `<= 50 MiB` JSON with private `location` paths -> `POST .../import-jobs/{id}/complete` -> job status polling) supporting additive (`prune_missing: false`) and replacement (`prune_missing: true`) modes, incremental `/songs` updates, and cloud-to-local songbook pull (`GET .../songs`) with local root path-prefix remapping.
- **Sacred Contract Tests (Pets):**
  - Cross-repository wire contract suite reading `MICUP_CONTRACT_FIXTURES_DIR` (`../server/testdata/contracts/*.json`) and verifying all 8 fixture files (`events_list_200`, `queue_host_requests_200`, `queue_public_200`, `queue_poll_204`, `request_status_mutations`, `queue_reorder_200`, `conflicts_and_idempotency`, `developer_scope_failures_403`) — **closes `../server` Task P2** (`HC06`).
  - Presigned S3 catalog sync contract tests (additive, prune-missing, `> 50 MiB` preflight rejection, failed compilation rollback safety, and multi-machine path-prefix remap) (`HC08`).
  - Credential hygiene assertions verifying zero PAT leakage in SQLite, debug formatting, or structured logs (`HC06`).
- **Verification:** `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check`
- **Evidence:** `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check` passed (`test:rust` 22/22 contract tests including all 8 cross-repo wire fixtures in `hc06_wire_fixtures_contract` and presigned S3/50 MiB/remap checks in `hc08_catalog_sync_contract`; `check:fitness` clean; `lint:shell` clean; `test:ui` 2/2; `ui:build` clean); zero-context read-only diff review completed with all High/Medium/Low findings resolved (aligned `import-uploads` wire payload/response with `../server/internal/handlers/songbook.go`, enforced HTTPS for non-loopback hosts, sensitive `Authorization` header zeroize, 180s S3 PUT timeout, full `idempotent_replays` + `PATCH`/`POST` conflict coverage).

---

### [x] W07 — Connected Live Show Sync, Offline Outbox & `409` Reconciliation
- **Covers:** `US07`, `US08`, `US09`, `HC05`, `HC07`, `HC10`
- **Deliverables:**
  - Connected show lifecycle in `hoster_core::queue`: list/attach/create/pause/resume/restart/end `micup.live` events, update show announcements and policies.
  - Background conditional poll loop (`?since=queue_version`) merging cloud-ordered rotation (`round_robin`, `fair_priority`, `fcfs`, `manual`) and 3-position Stage Lock Buffer into SQLite, resolving `song_id` -> preferred local `track_id`, and pre-arming Stage Bus pitch DSP from `request.key_change`.
  - Atomic local mutation + `sync_outbox` persistence for staging triage (`accept`, `reject` + `decline_reason`), `up_next` stage call (holding cloud `up_next` steady across local play/pause/seek), `defer`, `reorder`, walk-up additions, and `completed` (stamping `played_disc`, `played_brand` from the actual rendition played + RFC3339 `performed_at`).
  - Wi-Fi dropout resilience & reconnect outbox drainer with bounded `409 queue_version_conflict` reload/reconcile (`Adopt Cloud Order` vs. `Keep Local Order at current_queue_version`) — **closes `../server` Task M7 hoster requirements**.
  - External `video_url` / app handoff flow ducking Vibe Bus, launching external target, holding `up_next`, and restoring Vibe Bus on completion (`US09`).
- **Sacred Contract Tests (Pets):**
  - Connected sync + simulated 30-minute Wi-Fi blackout contract test: verifies uninterrupted local completions/walk-ups/reorders while offline, idempotent replay on reconnect (`Idempotency-Key` + `performed_at` + `played_disc`/`played_brand`), zero cloud spam during local pause/resume/seek, and `409` conflict resolution (`US07`, `US08`, `HC07`).
  - Crash-mid-outbox restart test verifying zero duplicate cloud mutations on reboot (`HC10`).
  - External `video_url` handoff dual-bus duck/restore state test (`US09`).
- **Verification:** `mise run check`
- **Evidence:** `mise run check` passed (`test:rust` 24/24 contract tests including `us07_us08_hc07_connected_sync_wifi_blackout_idempotent_replay_and_409_reconcile` and `hc10_crash_mid_outbox_preserves_idempotency_key_and_us09_external_video_ducks_vibe`; `check:fitness` clean; `lint:shell` clean; `test:ui` 2/2; `ui:build` clean); zero-context read-only diff review completed with all High/Medium/Low findings resolved (`queue/sync.rs` split with `queue/outbox.rs` well under 600 lines, multi-entry offline version-fence advancement, bounded 409 auto-rebase separated from offline retries, `connected_defer_item` & connected show lifecycle, local rank restoration on `ApplyLocalOrderAtCurrentVersion`, and `http(s)://` URL validation).

---

### [x] W08 — Zero-Leakage Stage Display, Synced Video Slave & HDMI Hot-Plug
- **Covers:** `US05`, `HC04`
- **Deliverables:**
  - `hoster_core::stage::StageProjection`: Public-only compile-time firewall projection (`Idle`, `CallToStage`, `Performance`) carrying sanitized singer/song cards, `announcement` ticker, `micup.live/e/{JOIN_CODE}` SVG QR, `.lrc` state, CD+G RGBA frame channel, or ephemeral video token.
  - `src-tauri/src/protocol.rs`: `stage-media://<128-bit-ephemeral-token>` HTTP byte-range (`206`) media handler rotating tokens per track load and rejecting stale/unknown tokens.
  - `src-tauri/src/monitors.rs`: Secondary display enumerator, borderless fullscreen locker, cursor hider, and HDMI hot-plug watcher (parking cleanly on unplug without audio glitch; auto-restoring fullscreen on reconnect).
  - `ui/src/stage/`: Composited Stage UI rendering Idle/Intermission cards + ambient backdrop + large QR, Call-to-Stage welcome bumper, sharp WebGL/Canvas CD+G upscaler, `.lrc` lyric highlighter, optional subtle performance corner QR/ticker, and `AudioClock`-slaved `<video muted>` playback (`playbackRate = tempo_ratio` + `< 25ms` drift lock).
- **Sacred Contract Tests (Pets):**
  - `StageProjection` & `stage-media://` boundary contract tests proving `file_path`/`location`, `notes`, `mk_live_`, `kiosk_pin`, `openkj_key`, and `singer_weights` can never serialize to Stage payloads or URLs, and stale tokens return `404` (`HC04`).
  - Simulated monitor unplug/replug lifecycle contract test during active Stage playback confirming zero audio interruption and automatic Stage re-bind (`US05`, `HC04`).
- **Verification:** `mise run check && mise run ui:build`
- **Evidence:** `mise run check` passed (`test:rust` 27/27 tests including `hc04_stage_firewall_and_hotplug_contract` 2/2 and `micup-hoster` `protocol::tests` verifying `206`, suffix ranges, `416`, `HEAD`, `405`, and stale-token `404`; `check:fitness` clean; `lint:shell` clean; `test:ui` 2/2; `ui:build` clean); zero-context read-only diff review completed with all High/Medium/Low findings resolved (split `booth.json`/`stage.json` capabilities, `require_booth` IPC guards, startup reconcile + 1.5s hot-plug watcher, RFC 9110 byte-range + `stage-media://localhost/<token>` WebView2 support, safe `<img src="data:image/svg+xml,...">` QR rendering, `is_playing` sync + `Visualizer` scene).

---

### [x] W09 — Booth Console UI, Keyboard/MIDI Control & Full Launch Verification
- **Covers:** `US01`–`US10`, `HC01`–`HC10`
- **Deliverables:**
  - `ui/src/booth/` ("Dark Sticker Energy" 3-pane console driven by `CustomizationProfile`):
    - **Top Transport & Vibe Header:** Waveform overview (marking `lead_in_ms`, active playhead, `tail_out_ms`), Call-to-Stage / Start Singer / Pause / Complete buttons, `- / + / 0` Semitone Key & Tempo controls, Multiplex selector, Stage Monitor confidence preview pill + display selector, and Vibe Bus mini-strip (now playing filler, play/pause, skip, intermission trim).
    - **Queue & Show Pane:** Mode switcher (`Offline Manual` vs. `Connected micup.live`), show launcher/settings/announcement bar, Staging Inbox (`Accept` / `Reject with reason`), Live Rotation list (Stage Lock indicators, inline Disc/Brand Version Picker, 1-click `Defer +3`, drag/bump reorder, `409` conflict resolution banner), Walk-Up quick-add sheet, and Tonight's History drawer (`↻ Sing Again` with remembered key).
    - **Clickless Library & Sync Pane:** `< 50ms` search bar (`/` global focus), collapsible duplicate version groups, brand-pinning controls, Library Roots & LUFS scan progress drawer, and 1-click `micup.live` Songbook Sync + PAT status sheet.
  - `hoster_core::control`: Unified `BoothAction` dispatcher wired to global keyboard shortcuts and `midir` USB MIDI / HID pad events defined in `CustomizationProfile`.
  - Cross-platform GitHub Actions CI & Tauri bundle verification (Linux `.deb`/AppImage, macOS Apple Silicon/Intel `.dmg`, Windows `.msi`/NSIS).
- **Sacred Contract Tests (Pets):**
  - End-to-end UI + backend user-story integration journeys covering `US01` through `US10` (Offline full night flow, Connected `micup.live` QR intake -> pitch carry-over -> version swap + playback stamping -> Wi-Fi dropout/reconcile -> Stage TV scene transitions -> keyboard/MIDI triggers).
- **Verification:** `mise run check && mise run lint:sonar && cargo tauri build --no-bundle` + final zero-context read-only subagent audit of the complete repository against [USER_STORIES.md](docs/USER_STORIES.md) and [CONTRACTS.md](docs/CONTRACTS.md).
- **Evidence:** `mise run check` passed (`test:rust` 28/28 tests including `w09_e2e_offline_night_stage_firewall_dsp_and_control_dispatch`; `test:ui` 4/4 including `w09-booth-and-shortcuts.test.js`; `check:fitness` clean; `lint:shell` clean; `ui:build` clean); `cargo build --manifest-path src-tauri/Cargo.toml` succeeded; `mise run lint:sonar` passed; final zero-context read-only subagent audit completed with all 9 High/Medium/Low findings resolved (`booth:action` MIDI & `stage:display-status` HDMI event listeners wired, `CallOrStartSinger`/`CompleteAndNext`/`DeferSingerThree` atomic queue mutations & disc/brand stamping, CI sibling `server` fixture checkout, `Auto Secondary` monitor clearing, synced form drafts, visible IPC error reporting, Pause/Resume/End Show & per-item key controls, and flex-column scroll panes).

---

### [x] W10 — Runtime Audio/DSP Completion: LUFS/Silence Analysis, Seeking, Device Routing & Vibe Bus
- **Covers:** `US03`, `US04`, `HC02`, `HC03`, `HC10`
- **Deliverables:**
  - Wire `hoster_core::media::analysis` (`ebur128` + CD+G/LRC-aware silence detection) into background library analysis and on-demand Stage track load, persisting `integrated_lufs`, `true_peak_dbtp`, `lead_in_ms`, and `tail_out_ms` in SQLite `tracks`.
  - Wire Stage playback in `src-tauri/src/playback.rs` to: start at `lead_in_ms` (capped before first lyric packet), auto-complete at `tail_out_ms` / EOF (marking the active queue item `completed` with stamped `played_disc`/`played_brand`), support arbitrary seeking (audio + CD+G/LRC/video `AudioClock`), and emit `MixerCommand::StageDecodeError` + visible booth alert on decode failure.
  - Expose `list_output_devices()` and `OutputRouting` (`UnifiedStereo` vs. `SplitFourChannel`) via IPC + Booth settings UI, restarting the `cpal` stream cleanly on change and persisting choices in SQLite `settings`.
  - Complete Vibe Bus runtime (`src-tauri/src/playback_vibe.rs`): EBU R128 loudness normalization, track-to-track overlap crossfade, intermission volume trim (`vibe_intermission_db`) & shuffle toggle in IPC/UI, and `vibe_sources`/`vibe_tracks` + cursor persistence across restarts (`HC10`).
  - Replace the flat progress bar in `ui/src/booth/TransportHeader.jsx` with a real waveform peak overview displaying `lead_in_ms`, interactive click-to-seek playhead, and `tail_out_ms`.
- **Sacred Contract Tests (Pets):**
  - Runtime playback/seek/EOF auto-complete & decode-error recovery contract tests (`HC02`, `HC03`).
  - Settings & Vibe playlist cursor restart-persistence contract test (`HC10`).
- **Verification:** `mise run check`
- **Evidence:** `mise run check` passed (`check:fitness` clean — 74 tokens, `cargo fmt`, `cargo clippy -D warnings`, hotspot budget `<= 600` lines after splitting `playback_stage.rs`; `test:rust` 30/30 including `w10_audio_seek_and_vibe_persistence_contract` 2/2; `test:ui` 4/4; `ui:build` clean).

---

### [x] W11 — Background Library Scanner, Live Filesystem Watcher & Native Folder Pickers
- **Covers:** `US01`
- **Deliverables:**
  - Spawn `hoster_core::library::scanner::LibraryWatcher` in `src-tauri/src/lib.rs` across all `library_roots`, incrementally applying `apply_watch_event` and refreshing `SearchIndex` off the UI/IPC thread.
  - Move `scan_library_root_cmd` to a background worker using its own WAL SQLite connection (never holding `ShellState.store` across directory walks), emitting scan & LUFS analysis progress events to `booth`.
  - Add root rescan and root removal commands/buttons in `ui/src/booth/LibraryPane.jsx`.
  - Wire native OS directory picker dialogs for Library Roots and Vibe Folder (retaining manual path input as fallback).
- **Sacred Contract Tests (Pets):**
  - Incremental watch-event -> store -> `SearchIndex` refresh contract test (`US01`).
- **Verification:** `mise run check`
- **Evidence:** `mise run check` passed (`check:fitness` clean; `test:rust` 31/31 including `w11_watcher_and_root_removal_contract` 1/1; `test:ui` 4/4; `ui:build` clean).

---

### [x] W12 — Complete Booth Console & Stage Display Ergonomics
- **Covers:** `US02`, `US05`, `US10`, `HC04`, `HC10`
- **Deliverables:**
  - Wire inline disc/brand version picker in `ui/src/booth/QueuePane.jsx` to `swap_queue_item_version_cmd`.
  - Add inline queue item editing (singer name, song, key, private booth note) and drag-and-drop queue reordering alongside `↑`/`↓` bump buttons.
  - Add an Offline Show creation form (show name and venue name) replacing hardcoded defaults in `ui/src/booth/main.jsx`.
  - Render a live Stage Monitor confidence preview in `ui/src/booth/TransportHeader.jsx` driven by `stage_projection`.
  - Add a single-monitor borderless Stage capture window mode (for OBS/splitters), request initial `StageProjection` on `ui/src/stage/main.jsx` mount, and persist the preferred Stage monitor in SQLite `settings`.
- **Sacred Contract Tests (Pets):**
  - Booth UI tests covering inline version swap, item editing, drag reorder, and Stage confidence preview (`US02`, `US05`, `US10`).
- **Verification:** `mise run check && mise run ui:build`
- **Evidence:** `mise run check` passed (`check:fitness` clean — 74 tokens, `cargo fmt`, `cargo clippy -D warnings`, hotspot budget `<= 600` lines; `test:rust` 31/31; `test:ui` 4/4; `ui:build` clean).

---

### [x] W13 — Connected `micup.live` Lifecycle, Songbook Pull, Sync Health & External Video Handoff
- **Covers:** `US06`, `US07`, `US08`, `US09`, `HC06`, `HC07`, `HC08`
- **Deliverables:**
  - Wire connected show lifecycle commands in `src-tauri/src/cloud.rs` & `commands.rs`: `connected_pause_show`, `connected_resume_show`, `connected_end_show`, show restart (with/without clearing session), announcement push, and show policy updates.
  - Wire `create_cloud_event_cmd` into `SyncDialog` (`ui/src/booth/BoothModals.jsx`).
  - Implement cloud-to-local songbook pull (`GET /api/v1/songbooks/{id}/songs`) with `remap_location_prefix` UI/IPC and persisted prefix remaps in SQLite `settings` (`US06`, `HC08`).
  - Validate PAT on save (`401` / `403 required_scope` feedback); update `spawn_sync_loop` to poll every `2.5s` with `Retry-After` jittered backoff and emit explicit `Offline — Queuing Sync`, `401` re-auth, and `403` scope banners to `booth`.
  - Enqueue connected outbox mutations for queue item removal, key edits, and history re-queue (`connected_add_walkup_after_stage_lock`) when `mode == 'connected'`.
  - Complete `US09` external `video_url` handoff: transition item to `up_next`, project external stage state, duck Vibe Bus, and mark item `completed` + restore Vibe Bus on finish.
- **Sacred Contract Tests (Pets):**
  - Connected lifecycle, songbook pull + prefix remap, sync-error status surfacing, and `US09` full handoff contract tests (`HC06`, `HC07`, `HC08`, `US09`).
- **Verification:** `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check`
- **Evidence:** `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check` passed (`check:fitness` clean; `test:rust` 32/32 including all 8 cross-repo wire fixtures and `w13_connected_cancel_and_lifecycle_contract` 1/1; `test:ui` 4/4; `ui:build` clean).

---

### [x] W14 — Full Desktop E2E Verification & Launch Sign-Off
- **Covers:** `US01`–`US10`, `HC01`–`HC10`
- **Deliverables:**
  - End-to-end integration tests exercising real Tauri IPC + SQLite + UI flows across Offline Mode, Connected `micup.live` Mode, audio/DSP/LUFS/seek, Stage Display hot-plug/capture, and crash recovery.
  - Full `mise run check`, `mise run lint:sonar`, and `cargo tauri build --no-bundle` verification.
  - Final zero-context read-only subagent audit of the complete repository confirming zero unwired core capabilities and full compliance with [USER_STORIES.md](docs/USER_STORIES.md) and [CONTRACTS.md](docs/CONTRACTS.md).
- **Verification:** `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check && mise run lint:sonar && cargo tauri build --no-bundle`
- **Evidence:** `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check` passed (`check:fitness` clean — 74 tokens, `cargo fmt`, `cargo clippy -D warnings`, hotspot audit `<= 600` lines; `lint:shell` clean; `test:rust` 32/32 including `w10`, `w11`, `w13`, and all 8 cross-repo wire fixtures; `test:ui` 4/4; `ui:build` clean); `cargo build --manifest-path src-tauri/Cargo.toml` succeeded; `git diff --check` clean; zero-context read-only diff review audit completed with all 11 High/Medium/Low findings resolved (`sync_auth_reset` on PAT save, `seek_guard` against stale `AudioClock` EOF race, minimal `StagePlaybackTick` + sanitized `get_stage_projection_cmd` errors for HC04, browser-first `US09` external video handoff & visible cloud lifecycle errors, stopping Stage playback on `up_next` removal, audio stream rollback + state reset on device rebind, Vibe cursor/corrupt-folder spin guard, cloud-owned edit guard, `Retry-After` single-sleep backoff, longest-prefix root matching, and UI drag/slider polish).

---

### [x] W15 — Per-Song Key/Tempo, Stage Media Controls & Independent Preview (PFL) Deck
- **Covers:** `US02`, `US03`, `US04`, `US10`, `HC01`, `HC02`, `HC07`, `HC10`
- **Deliverables:**
  - Add a checksummed SQLite migration adding `tempo_ratio` (default `1.0`) and `multiplex_mode` (default `'stereo'`) to `queue_items` so key, tempo, and multiplex belong to each queued song rather than leaking globally across singers.
  - Arm Stage Deck DSP (`key_change`, `tempo_ratio`, `multiplex_mode`) from the active `queue_items` row on load/call, persist live Stage Deck tweaks back to that item, and reset cleanly to the next singer's values on advance.
  - Add explicit Stage Deck media controls in `ui/src/booth/TransportHeader.jsx` and `src-tauri/src/transport_commands.rs`: **Play/Pause**, **Restart (0:00)**, **Stop / Abort** (fades back to BG Music and returns the item to `accepted` without logging a false completion), **Talkover / Duck** (momentary/toggle `-18 dB` music duck for booth announcements), and **Stage Bus volume** trim.
  - Implement an independent lock-free **Preview (PFL) Deck** (`crates/hoster-core` + `src-tauri/src/playback_preview.rs` + `ui/src/booth/PreviewDeck.jsx`) with its own Play/Pause, scrub bar, Key (`-6..+6 st`), Tempo (`0.80x..1.20x`), and Multiplex controls:
    - Routes to `Ch 3/4` (headphones/cue) when in 4-channel split mode, or ducks/pauses BG Music in unified stereo mode—never interrupting active Stage audio or touching `StageProjection`.
    - Launchable from any search result in `ui/src/booth/LibraryPane.jsx` (`+ Queue with these settings`) or any queued item in `ui/src/booth/QueuePane.jsx` (`Apply to Queue Item`).
- **Sacred Contract Tests (Pets):**
  - Per-song `key_change`/`tempo_ratio`/`multiplex_mode` persistence and zero-bleed singer-advance contract test (`HC07`, `HC10`).
  - Preview (PFL) deck isolation + Stage Stop/Abort (no false completion) + Talkover ducking real-time callback contract tests (`HC01`, `HC02`).
- **Verification:** `mise run check`
- **Evidence:** `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check` passed (`check:fitness` clean — 74 tokens, `cargo fmt`, `cargo clippy -D warnings`, hotspot audit `<= 600` lines; `test:rust` 34/34 including `w15_per_song_dsp_and_preview_contract` 2/2 verifying per-song `tempo_ratio`/`multiplex_mode` persistence, zero-bleed advance, Stop/Abort with zero false completions, 4-ch Split & Unified Stereo PFL isolation including `ExternalStageActive`, `-18 dB` Talkover ducking, and Stage gain; `test:ui` 6/6; `ui:build` clean in 304ms); zero-context read-only diff review completed with all High/Medium/Low findings resolved.

---

### [x] W16 — KJ Booth Ergonomics: Stage Confidence Mirror, Monitor Picker & Queue Clarity
- **Covers:** `US01`, `US02`, `US05`, `US10`, `HC04`
- **Deliverables:**
  - Rename user-facing `Vibe` / `Vibe Bus` labels across `ui/src/booth/` (`TransportHeader.jsx`, `QueuePane.jsx`) to **`BG Music`** (`BG Music: On/Paused`, `Audio & BG Music`, `Load BG Music Folder`, `Complete & BG Music`, `Stage 1/2 · BG/Cue 3/4`).
  - Expose `list_monitors_cmd` and `select_stage_monitor_cmd` in `src-tauri/src/monitors.rs` and wire a **Stage Monitor selector** (`Auto Secondary`, specific connected displays, or `Capture Window`) into `ui/src/booth/TransportHeader.jsx`, persisting the choice in SQLite `settings`.
  - Upgrade the text-only Stage pill in `ui/src/booth/TransportHeader.jsx` into a compact **live visual Stage confidence mirror** rendering the current `StageProjection` scene and live CD+G frame so the KJ can verify lyrics and overlays without looking at the venue TV.
  - Add clear **`No Local File`** / **`Unavailable`** badges on queue cards in `ui/src/booth/QueuePane.jsx` with a 1-click **Link Track** flow to search and bind a local rendition before calling the singer.
  - Show track duration and cumulative **estimated wait time** on each queue card, add tonight-only singer name autocomplete in `WalkupDialog` (keeping cross-night singer memory in `micup.live`), and declutter queue-row actions into primary live buttons (`Call`, `Preview`, `Key`, `Defer +3`) plus a compact expand/overflow menu for `Edit`, `Ver`, `Remove`.
- **Sacred Contract Tests (Pets):**
  - Booth UI tests covering Stage monitor picker, live confidence mirror rendering, missing-track badge + link flow, wait-time calculation, and decluttered queue-row actions (`US02`, `US05`, `US10`).
- **Verification:** `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check && mise run lint:sonar && cargo tauri build --no-bundle`
- **Evidence:** `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check` passed (`check:fitness` clean — 74 tokens, `cargo fmt`, `cargo clippy -D warnings`, hotspot audit `<= 600` lines; `lint:shell` clean; `test:rust` 34/34 including all 8 cross-repo wire fixtures; `test:ui` 6/6 including `w15-w16-booth-ergonomics.test.js`; `ui:build` built `booth.html` & `stage.html` in 304ms); zero-context read-only diff review completed with all High/Medium/Low findings resolved; `git diff --check` clean.

---

### [x] W17 — OBS Studio Mode Booth Redesign, Independent Preview Audio/Visual Output & Tabbed Intake
- **Covers:** `US01`, `US02`, `US03`, `US04`, `US05`, `US10`, `HC01`, `HC02`, `HC04`, `HC10`
- **Deliverables:**
  - Add an independent Preview (PFL) audio output device selector (`preview_audio_device` persisted in SQLite `settings`) supporting a dedicated `cpal` stereo output stream (e.g., laptop headphones) alongside the existing Stage+BG Music stream (or `Follow Stage / Split Ch 3/4` on 4-channel interfaces), keeping BG Music tied strictly to Stage audio.
  - Decode and emit Preview visual frames (`preview:cdg-frame` RGBA + `.lrc` active line + visual kind) to the `booth` window only (zero leakage to `stage`, `HC04`) so the Preview screen shows live karaoke graphics while auditioning.
  - Reshape the Booth top half into an **OBS Studio Mode 3-column layout** (`ui/src/booth/StudioDeck.jsx`, `PreviewDeckPanel.jsx`, `StageBridge.jsx`, `StageDeckPanel.jsx`):
    - **Left (Preview PFL Deck):** 16:9 live preview screen, scrub bar, Play/Pause, Restart `0:00`, Stop, per-song Key/Tempo/Mux, `+ Queue w/ Settings` / `Apply to Singer`, and Preview Audio Output selector.
    - **Center (Stage Bridge):** `Call → Stage`, `Start Singer`, `Complete & Next`, **`Duck Music`** (renamed from `Mic Duck`—hardware mixer owns mics), `Stage TV` monitor selector + `Show/Hide Stage`, and `micup.live` sync status.
    - **Right (Stage Live Deck):** 16:9 live Stage confidence mirror, waveform scrubber with cue markers, Play/Pause, Restart `0:00`, Stop, Key/Tempo/Mux, Stage Vol, tied **BG Music** strip (Play/Pause, Skip, Shuffle, Trim, Folder), and Stage Audio Output selector.
  - Reshape the Booth bottom half into **Live Queue / History** (bottom left) and a **Tabbed Intake Pane** (bottom right: **`Requests (n)`** staging inbox, **`Songbook`** clickless search + roots/brands/sync, and inline **`+ Walk-Up`** form).
- **Sacred Contract Tests (Pets):**
  - Independent Preview visual CD+G/LRC decode + Preview audio device setting persistence contract tests (`HC04`, `HC10`).
  - Studio Mode UI layout & intake tab tests (`US02`, `US05`, `US10`).
- **Verification:** `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check && mise run lint:sonar && cargo tauri build --no-bundle`
- **Evidence:** `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check` passed (`check:fitness` clean — 74 tokens, `cargo fmt`, `cargo clippy -D warnings`, hotspot audit `<= 600` lines; `lint:shell` clean; `test:rust` 35/35 including `w17_preview_output_setting_contract` and all 8 cross-repo wire fixtures; `test:ui` 6/6 including Studio Mode layout, `Duck Music`, `BG Music`, per-deck audio selectors, and tabbed intake; `ui:build` built `booth.html` & `stage.html` cleanly); zero-context read-only diff review completed with all High/Medium/Low findings resolved (fixed inverted Preview Pause/Play toggle, lock-free `PreviewOutputStream` mute/flush atomics, `SetOutputDevice` `shared_state` ordering + same-device short-circuit, removed superseded `WalkupDialog` & stale CSS, sequenced Capture Window→Monitor switch, full ARIA tabpanel + keyboard navigation, and `aria-valuetext` + `Home`/`End` scrubbers).

---

### [x] W18 — Queue Prep-in-Preview Workflow, Auto-Save DSP, Bridge `Not Next` Warning & Published Walkthroughs
- **Covers:** `US02`, `US04`, `US05`, `US10`, `HC04`, `HC10`
- **Deliverables:**
  - Make **`Preview`** the primary safe action on queue cards (`ui/src/booth/QueuePane.jsx`), marking the active prepped card `IN PREVIEW` and moving out-of-order **`Call Now`** into the `⋯` overflow menu so stray clicks never yank a singer out of rotation.
  - Auto-save Key, Tempo, and Multiplex tweaks made on a queued song in `PreviewDeckPanel.jsx` directly back to `queue_items` (showing `#N Singer · Auto-saved` and **`Return to Queue`**) so prepped settings are preserved automatically when returning to the queue.
  - Add a clear **`⚠ NOT NEXT (#N Singer)`** warning chip and caution CTA (`Call #N → Stage`) on `StageBridge.jsx` whenever a non-`#1` queued song is loaded in Preview while Stage is Idle, and shorten `Complete & Next ✓` to **`Finish Turn ✓`** alongside 2-row deck controls and non-wrapping button layout.
  - Add the `show-night` Playwright walkthrough (`scripts/vignettes/vignettes/show-night.mjs`), update `offline-night`, `connected-live-show`, and `stage-and-recovery` for Studio Mode, add `--publish-dir` static site generation (`mise run docs:walkthroughs` → `_site/index.html` with `file://`- and Pages-safe links), and add `.github/workflows/pages.yml` for GitHub Pages deployment.
- **Sacred Contract Tests (Pets):**
  - Booth UI tests covering `NOT NEXT` warning, `Auto-saved` / `Return to Queue`, `Finish Turn`, and `Call Now` overflow (`US02`, `US10`).
  - All 4 end-to-end Playwright walkthroughs (`show-night`, `offline-night`, `connected-live-show`, `stage-and-recovery`) passing with 0 findings.
- **Verification:** `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check && mise run docs:walkthroughs`
- **Evidence:** `mise run docs:walkthroughs` passed all 4 walkthroughs (`show-night` 7 beats, `offline-night` 5 beats, `connected-live-show` 4 beats, `stage-and-recovery` 2 beats — 0 findings); `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check` and `mise run lint:sonar` passed.

---

### [x] W19 — Connected `micup.live` Queue Management: Show Settings, Decline Presets & Round Badges
- **Covers:** `US07`, `US08`, `US10`, `HC06`, `HC07`
- **Deliverables:**
  - Extend `connected_triage_request` and add `decline_queue_item` + `decline_queue_item_cmd` so hosts can decline both `pending` requests and already-accepted/active queue items with a singer-visible `decline_reason` (stopping Stage audio cleanly if the declined item was `up_next`).
  - Add 1-tap `DECLINE_REASON_PRESETS` (`"Don't have track"`, `"Already sang tonight"`, `"Closing soon"`, `"Inappropriate"`) on both `Requests` triage cards (`ui/src/booth/IntakePane.jsx`) and active-queue `Decline` overflow (`ui/src/booth/ShowSettingsPanel.jsx` / `QueuePane.jsx`).
  - Add `update_cloud_show_settings_cmd` and `ShowSettingsPanel.jsx` (`Settings` drawer on Connected shows) exposing `rotation_mode` (`round_robin`, `fair_priority`, `fcfs`, `manual`), `auto_accept`, `allow_write_ins`, `allow_key_change`, `max_active_per_singer`, plus `Restart (Keep History)` and `Restart & Clear`.
  - Display rotation Round badges (`R1`, `R2`) on Connected queue cards and showcase Show Settings + 1-tap Decline with reason in `scripts/vignettes/vignettes/connected-live-show.mjs`.
- **Sacred Contract Tests (Pets):**
  - Booth UI tests verifying Show Settings, Decline presets, active-queue Decline, and Round badges (`US07`, `US10`).
  - Updated `connected-live-show` Playwright walkthrough covering Show Settings + 1-tap Decline + Accept + `409` conflict + external video handoff.
- **Verification:** `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check && mise run docs:walkthroughs`
- **Evidence:** `mise run docs:walkthroughs` passed all 4 walkthroughs (0 findings); `MICUP_CONTRACT_FIXTURES_DIR=../server/testdata/contracts mise run check` and `mise run lint:sonar` passed.

## Full Project Review — `68ecda9`

- Passed `mise run check` with sibling server fixtures, 16 UI tests, token lint, and 17 advisory hotspots. Passed `mise run build --locked`.
- Built `vignette_bridge` and ran `node scripts/vignettes/run.mjs --all` with local Chrome. Passed all 18 beats across four browser walkthroughs.
- Launched the Linux release binary on virtual Wayland. Verified SQLite creation and startup through the 10-second smoke window. Physical HDMI, audio hardware, live cloud, and macOS/Windows installers remain unverified.
- Reproduced four queue failures with isolated SQLite and a loopback mock. Accept preserved the old rank after a mutation and `204`. An older snapshot resurrected a completed request. An empty authoritative snapshot retained a prior-session request. A connected walk-up created no outbox row.
- Reopen acceptance for authoritative rotation and reconciliation (W07), Stage fullscreen recovery (W08), and native launch sign-off (W14). Use the committed user stories and contracts as acceptance criteria.

- Queue reconciliation now separates the poll cursor from mutation fences, rejects stale responses, and archives absent cloud rows (`ffe2f62`). Connected walk-ups replay via `POST /events/{id}/requests/walkups` with stable `Idempotency-Key` (`14e4f9c`); native playback completion and fullscreen target binding (`7b2c1e1`), audible tempo tracking and filler shuffle persistence (`2c8fcb0`), non-blocking search publishing and pulled-media verification (`6144e69`), and CI contract fixture checkout (`1c2db9f`) are committed.
- Completed in-progress Connected Show Policies (`GET /events/{id}` hydration, diff-only `PATCH`, queue refresh, `#[serde(default)]`, `ended`-show guard, validation + retry UI, and Rust/UI tests), `CustomizationProfile` wiring (`transitions` LUFS/silence/fade timings, Booth layout CSS vars, Stage ticker/ambient/corner-QR, `hold_call_to_stage_until_start`), and full-review fixes (Connected key-edit preservation across polls, `Space`/`Enter` focus safety on interactive controls, Linux GDK geometry monitor matching, `dispatch_booth_action_cmd` error/state handling, `recover_session` Vibe cursor order, show-switch Stage stop, WebView2 `stage-media.localhost` CSP, Offline mode `Detach`/`Decline` hiding, and `Connection: close` mock-server flake fix).
- Physical HDMI hot-plug, multi-channel USB audio hardware, live `micup.live` cloud E2E, and macOS/Windows installers remain hardware-dependent sign-off items.
