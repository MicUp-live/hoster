# AGENTS.md — MicUp.live Hoster

## Goal & Stack
Lightweight, GPL-3.0 native desktop karaoke hoster (`micup.live/hoster`): manual queue + full dual-bus playback offline; cloud requests, smart rotation, pitch carry-over, and stage alerts when connected to `micup.live`. No AI vocal/stem removal; no local customization editor (cloud customization sync punted).
Tauri v2 + Rust | Vite + Preact `ui/` | SQLite | Dual-bus audio + Rubber Band R3 DSP + GPU video/CD+G stage output | `mise`

## Sources of Truth
[USER_STORIES](docs/USER_STORIES.md) | [CONTRACTS](docs/CONTRACTS.md) | [ARCHITECTURE](ARCHITECTURE.md) | [PLAN](PLAN.md) | `.mise.toml` + `mise-tasks/` | Cross-repo wire truth: `../server/docs/openapi.yaml` + `../server/testdata/contracts/`
- Intent, current code, and verified runtime behavior differ. Record discrepancies; never treat stale code or a bug as intended.

## Nothing Sacred (Modify, Don't Accrete)
- **Sacred (never weaken, bypass, or delete without explicit user approval):** Overall goal, [USER_STORIES](docs/USER_STORIES.md), and committed contract tests ([CONTRACTS](docs/CONTRACTS.md) + `../server/testdata/contracts/`).
- **Disposable (everything else):** Internal crates, modules, structs, schemas, IPC commands, and UI components carry zero historical immunity across sessions.
- **Reshape directly, never layer:** Modify or replace existing code in place instead of adding wrapper types, `*V2` modules, compatibility shims, dead flags, or parallel paths. Delete superseded code in the same change.
- **Complexity budget:** Keep files `<= 600` lines by simplifying design, not scattering glue across tiny files.

## Hard Rules
- Audio callback thread is strictly real-time and lock-free: zero heap allocations, mutex waits, disk/ZIP I/O, SQLite calls, or IPC on the audio render path.
- Stage display isolation: never leak host desktop, cursor, file paths, dialogs, or errors to the audience monitor; survive HDMI hot-plug/disconnect without stalling playback.
- Local playback never blocks on network: Wi-Fi drops fall back to local queue continuity and reconcile via `expected_queue_version`, `Idempotency-Key`, and `performed_at` on reconnect.
- Obey `../server` wire contracts: `mk_live_` PAT scopes, `?since=v` `204` conditional polling, bounded `409` conflict reload/reconcile (never silent clobber), private `location` paths kept host-private, cloud `up_next` held across local play/pause, and `played_disc`/`played_brand` stamped on completion.
- Mode boundary: Offline mode = manual queue (FIFO/reorder) + full local media/filler engine; Connected mode = `micup.live` rotation policies, QR intake, singer pitch carry-over, and Web Push stage alerts.
- Customization surface (theme, layout, stage scenes, keymaps, bumpers) reads from one internal declarative profile struct with fixed defaults in code.
- Never weaken assertions, skip failures, raise hotspot ceilings, swallow errors, or expose PATs/credentials in logs, crash dumps, or argv.
- Comments: ONLY non-obvious "why" (real-time/thread safety, fencing, DSP/codec/OS quirks). Docs/prompts: terse imperative bullets, zero fluff.

## Ownership
Rust core capabilities (`audio`, `media`, `library`, `queue`, `client`, `stage`, `store`) own domain invariants and persistence; Tauri commands/events are thin IPC adapters; `ui/src` owns booth and stage rendering. Detail: [ARCHITECTURE](ARCHITECTURE.md).

## Testing (Pets vs. Cattle)
- **Contract tests = pets (sacred, committed):** Wire tests reading `MICUP_CONTRACT_FIXTURES_DIR` (`../server/testdata/contracts/*.json`; tolerate unknown JSON fields), SQLite + sync conflict/reconciliation contracts, media/CD+G/DSP pipeline contracts, and end-to-end user-story journeys. Bugs get a contract-level regression.
- **TDD unit tests = cattle (ephemeral, gitignored):** `*_local_test.rs`, `*.local.test.{js,ts,jsx,tsx}` are scratch scaffolding—never commit them so internal structure stays free to reshape.
- Skipped fixture, media, or store tests are not verification evidence.

## Pre-Commit Gate
- Run `mise install` and `mise exec -- lefthook install` after cloning.
- `mise run check` = hook + CI gate (fitness/hotspots, `cargo fmt`/`clippy`/`test`, contract fixtures, UI token/build/story checks, `shellcheck`).
- `mise run lint:sonar` scans staged files: secrets block, quality warns. Resolve actionable findings. Never `--no-verify`.

## Verification
| Change | Evidence |
| --- | --- |
| Docs | Referenced paths/commands valid; `git diff --check` |
| Rust core / DSP / media | Contract regression; `mise run test:rust`; `mise run check:fitness` |
| Sync / `micup.live` client | Pass against `../server/testdata/contracts/*.json` (200/204/403/409 + idempotency) |
| SQLite / queue state | Atomic commit, conflict reconciliation, crash/offline recovery tests |
| Booth & Stage UI | `mise run test:ui`, `ui:build`, token check, user-story E2E verification |
- Non-trivial code/IPC/persistence/DSP changes: zero-context read-only subagent diff review before commit; fix high/medium findings.
- Report commands, results, and gaps. Update [PLAN](PLAN.md) evidence; mark done only when acceptance criteria pass.

## Commits & Releases
- Review full diff and `git diff --check` first. Conventional Commits via `mise exec -- convco commit` (`feat` minor; `fix`/`perf`/`security` patch).
