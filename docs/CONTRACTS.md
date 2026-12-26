# Contracts — `micup.live/hoster`

> **SACRED DOCUMENT:** Assigns permanent IDs (`HC01`–`HC10`) to behavioral and cross-boundary guarantees that refactors must never weaken. Every `HCxx` invariant must be backed by committed contract tests ("pets"). Read [USER_STORIES.md](USER_STORIES.md) for product journeys and `../server/docs/openapi.yaml` + `../server/testdata/contracts/` for cloud wire truth.

---

## HC01 — Lock-Free Real-Time Audio Callback
- The OS audio render callback (`cpal` real-time thread) executes with **zero heap allocations, zero blocking mutex/RwLock waits, zero disk/ZIP reads, zero SQLite queries, zero network calls, and zero Tauri IPC serialization**.
- Media decoders, ZIP stream readers, and Rubber Band R3 worker stages feed PCM frames across pre-allocated lock-free ring buffers; parameter updates (gain, fader envelopes, key semitones, tempo ratio, multiplex mode) cross threads via lock-free atomics or bounded SPSC command queues.
- Decoder starvation or corrupt media frames output zeroed silence frames cleanly on the callback without panicking, deadlocking, or tearing down the audio device stream.
- **Required Contract Evidence:** Allocation-counting / non-blocking audio callback harness exercising simultaneous Stage + Vibe bus mixing, mid-stream key/tempo/multiplex changes, and simulated decoder starvation.

## HC02 — Dual-Bus Signal Chain, Loudness & A/V Sync
- Stage Bus DSP order is fixed:
  `Decoded PCM -> Multiplex Router (Stereo | LeftMono | RightMono) -> EBU R128 Gain Offset -> Rubber Band R3 Finer Pitch/Time Stretcher -> True-Peak Brickwall Limiter (-1.0 dBTP) -> Stage Envelope Fader -> Output Mixer`.
- Vibe Bus runs independently with EBU R128 auto-gain, track-to-track auto-crossfade, and true-peak limiting into its own envelope fader.
- Auto-transition state machine (`IdleVibe` -> `CallToStage` -> `TransitionToStage` -> `StagePerforming` -> `TransitionToVibe`) guarantees monotonic complementary gain envelopes: Stage start always ducks/fades Vibe Bus; Stage completion, stop, or unrecoverable decode failure always restores Vibe Bus (never leaving dead air or dual full-volume playback).
- Real-time key changes (`-6..=+6` semitones) and tempo ratios (`0.80..=1.20`) preserve A/V and lyric synchronization within `|audio_pts - visual_pts| <= 25ms` over a continuous 6-minute playback run, scaling visual presentation timestamps accurately when tempo != `1.0`.
- **Required Contract Evidence:** Deterministic offline PCM render contract tests verifying LUFS target convergence (`±0.5 LU` of `-14 LUFS`), true-peak ceiling (`<= -1.0 dBTP` under `+6` semitone shift), state-machine envelope monotonicity (including decode error recovery), and PTS drift bounds across tempo/pitch sweeps.

## HC03 — Media Containers, CD+G Spec Fidelity & Deterministic `song_id`
- `.zip` karaoke archives stream audio + `.cdg` directly in memory without leaving temp files on disk, matching inner `.cdg` and `.mp3`/`.ogg`/`.wav` entries case-insensitively regardless of archive basename mismatches.
- CD+G subchannel decoder implements the complete 75-packets/sec R–W specification (`300x216` RGBA buffer, 16-color CLUT load low/high, memory preset, border preset, normal & XOR `6x12` tile blocks, scroll preset & copy with pixel offsets, and transparent color handling), seeking accurately by replaying packet state from the nearest memory-preset keyframe or track start.
- Leading-silence cue detection identifies the first frame exceeding threshold (`-45 dBFS` default) without clipping initial lyric sweeps; trailing-silence auto-finish triggers only after **both** audio falls below threshold for the configured hold window **and** no further CD+G/lyric draw events remain.
- Local track `song_id` hashing (`trk_<24-hex>`) matches `../server/internal/catalog/compiler.go` byte-for-byte across Unicode normalization, NUL-delimited fields (`artist\0title\0genre\0disc\0video_url[\0source]`), and optional `source` rules.
- **Required Contract Evidence:** Golden-frame CD+G packet & seek rendering tests, malformed/mismatched `.zip` resilience tests, silence-trim boundary tests, and cross-repo `song_id` parity vectors verified against `../server` outputs.

## HC04 — Stage Display Zero-Leakage & Hot-Plug Survival
- Stage Display consumes a dedicated sanitized `StageProjection` state containing **only** public show fields (scene enum, video/CD+G/LRC visual frame stream, singer display names, public song title/artist, public announcement text, and `micup.live/e/{JOIN_CODE}` QR payload).
- Host-private data—absolute/relative `location` file paths, `mk_live_` tokens, `openkj_key`, `kiosk_pin`, `request.notes`, `singer_weights`, `blocked_singer_devices`, booth library paths, and internal error details—must **never** appear in `StageProjection` types, Stage window IPC channels, or Stage DOM.
- Monitor disconnect / HDMI hot-plug events transition the Stage manager to `Detached` within one event tick without pausing or glitching Stage/Vibe audio, and re-bind borderless fullscreen automatically when the monitor reconnects.
- **Required Contract Evidence:** Type/serialization boundary contract tests asserting zero private-field leakage across all `StageProjection` variants + simulated monitor attach/detach lifecycle tests during active playback.

## HC05 — Strict Offline vs. Connected Mode Boundary
- **Offline Mode** opens zero network sockets, requires zero credentials, and restricts queue automation strictly to manual operations (FIFO append, manual drag/bump reorder, 3-spot defer, edit, complete/remove, local session history).
- **Connected Mode** treats `micup.live` as the single authority for automated rotation modes (`round_robin`, `fair_priority`, `fcfs`, `manual`), singer admission limits, and stage protection—never running a divergent shadow `fair_priority` or `round_robin` planner locally. While temporarily offline during a Connected show, local walk-up additions append cleanly after the 3-position Stage Lock Buffer and reconcile with the server upon reconnect.
- **Required Contract Evidence:** Mode-isolation contract tests verifying offline air-gapped show lifecycle and connected rotation delegation without local rank divergence.

## HC06 — `micup.live` Wire Compatibility & Credential Hygiene
- `hoster`'s HTTP client test suite reads `MICUP_CONTRACT_FIXTURES_DIR` (`../server/testdata/contracts/*.json`) directly—never duplicating fixture JSON inline—and passes every exchange (`events_list_200`, `queue_host_requests_200`, `queue_public_200`, `queue_poll_204`, `request_status_mutations`, `queue_reorder_200`, `conflicts_and_idempotency`, `developer_scope_failures_403`).
- All response deserializers ignore unknown future JSON fields.
- Conditional polling (`GET /api/v1/events/{id}/requests?since={v}`) handles `204 No Content` (0-byte body + `X-Queue-Version`) without JSON parse errors, updates local `queue_version` only monotonically, and backs off cleanly with jitter on `429`/`5xx`/network timeouts (honoring `Retry-After`).
- `mk_live_` PATs reside exclusively in the OS keyring (or explicit ephemeral env var for headless CI tests)—never in SQLite tables, config files, panic/log output, or CLI argv. `401` halts background mutation spam immediately and surfaces re-authentication; `403 insufficient_scope` surfaces the exact `required_scope` from the server payload.
- **Required Contract Evidence:** Automated fixture suite against `../server/testdata/contracts/*.json` (failing if skipped in CI/`mise run check`), `429`/`5xx` backoff tests, and log/SQLite secret-redaction assertions.

## HC07 — Atomic SQLite Persistence, Outbox Idempotency & `409` Reconciliation
- SQLite operates with `journal_mode = WAL`, `foreign_keys = ON`, `busy_timeout`, and checksum-verified embedded SQL migrations (failing fast if an applied migration is altered).
- Every local queue mutation in Connected Mode atomically commits **both** the updated local projection and a durable `sync_outbox` row (carrying a pre-generated UUIDv4 `idempotency_key`, target `expected_queue_version`, route/payload, and wall-clock `performed_at` for completions) in a single SQLite transaction.
- Local transport state (`loading`, `playing`, `paused`, `seeking`) maps strictly to cloud `up_next`; `hoster` emits `PATCH -> up_next` once when calling/starting a request and never spams cloud mutations on local pause/resume.
- Song completion (`PATCH -> completed`) stamps `played_disc` and `played_brand` from the actual local track rendition played (even when swapped mid-queue) alongside `performed_at`.
- On `409 queue_version_conflict`:
  1. Outbox replay pauses and fetches `GET /api/v1/events/{id}/requests` (no `since`).
  2. Status transitions whose target terminal/stage state is already satisfied on the server retire idempotently; newly arrived cloud `pending`/`accepted` items merge automatically.
  3. If active queue ordering conflicts with unpushed local reorders, `hoster` bounds automatic retries (`<= 1` recompute when unambiguous) and otherwise surfaces an explicit conflict state (`Adopt Cloud Order` vs. `Apply Local Order at current_queue_version`)—never looping infinitely or silently overwriting concurrent web KJ edits.
- **Required Contract Evidence:** Real SQLite transaction & crash-mid-outbox tests, `200`/`204`/`409` mock-server sync interleaving tests (offline completions with `performed_at`, playback stamping, idempotent retry after dropped response, and `409` conflict resolution).

## HC08 — Private `location` Isolation & Catalog Sync Fencing
- Local filesystem paths (`location`) are transmitted solely to authenticated `micup.live` `catalogs:write` endpoints (`import-uploads` presigned S3 manifest PUT and `/api/v1/songbooks/{id}/songs*`).
- Bulk catalog sync enforces the server's `50 MiB` manifest limit pre-upload, distinguishes additive (`prune_missing: false`) from replacement (`prune_missing: true`) syncs explicitly, polls `import-jobs/{jobID}` to terminal completion before updating the local last-synced pointer, and leaves local SQLite library state intact if upload or compilation fails.
- Prefix remapping (when pulling a cloud songbook onto a second machine with a different drive mount) updates local path resolution deterministically without mutating canonical `song_id` hashes.
- **Required Contract Evidence:** Presigned import workflow contract tests (additive, prune-missing, `>50 MiB` preflight rejection, failed job recovery, and multi-machine path prefix remapping).

## HC09 — Single Declarative `CustomizationProfile` Surface
- Theme tokens, booth workspace layout, Stage scene composition/tickers, keyboard & MIDI/HID action bindings, and dual-bus fade durations resolve exclusively from one immutable-at-runtime `CustomizationProfile` value constructed from `CustomizationProfile::default_dark_sticker()` in code.
- Booth and Stage CSS consume design tokens verified by automated token linting (aligned with `../server/docs/BRANDING_GUIDE.md` "Dark Sticker Energy": `#0b0b10` bg, `#f5c842` Mic Yellow, `#2ee6d6` Icon Cyan, crisp `2px` borders, `6px` radius, zero blurred neon glows, zero inline style sprawl).
- No local theme/layout editor UI or unauthenticated local customization-pack loader exists in the app.
- **Required Contract Evidence:** Profile schema serialization/validation test + UI CSS design-token fitness gate.

## HC10 — Crash-Safe Session Continuity
- Killing and restarting `hoster` mid-show restores active show mode (`Offline` or `Connected`), current Stage/On-Deck/Queue positions, session performance history, Vibe Bus playlist cursor, and any undrained `sync_outbox` rows (preserving original `Idempotency-Key`s and `performed_at` timestamps) in `< 1s`.
- **Required Contract Evidence:** End-to-end store teardown/reopen recovery contract test mid-show with pending outbox completions and active rotation items.
