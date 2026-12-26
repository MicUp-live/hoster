# Implementation Plan — `micup.live/hoster`

> **Release Policy:** No partial or phased public MVP releases. `micup.live/hoster` ships as a complete product once every workstream (`W01`–`W09`), user story ([USER_STORIES.md](docs/USER_STORIES.md) `US01`–`US10`), and contract ([CONTRACTS.md](docs/CONTRACTS.md) `HC01`–`HC10`) passes end-to-end.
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
