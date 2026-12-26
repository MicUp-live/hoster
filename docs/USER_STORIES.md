# User Stories — `micup.live/hoster`

> **SACRED DOCUMENT:** Together with the overall goal and [CONTRACTS.md](CONTRACTS.md), these user stories define what `micup.live/hoster` promises its users. Internal crates, schemas, IPC boundaries, and UI components are disposable and may be reshaped freely across sessions, provided every story below remains true and verified.

## Actors

| Actor | Context |
| --- | --- |
| **Booth KJ (Offline)** | Runs a local karaoke show from local drives with zero internet or `micup.live` account, using manual queue management. |
| **Booth KJ (Connected)** | Runs a live `micup.live` show combining local media playback with cloud QR requests, smart rotation, pitch carry-over, and stage alerts. |
| **Stage Viewer** | Audience and onstage singer watching the venue HDMI TVs / projector. |
| **Remote / Walk-Up Singer** | Requests songs via `micup.live` QR on their phone (Connected) or walks up to the KJ booth (Offline & Connected). |
| **OSS Developer** | Forks/modifies open-source code locally (including the declarative customization profile) under GPL-3.0. |

---

## US01 — Local Media Indexing, Instant Search & Version Grouping
- KJ adds one or more local media root directories containing zipped `MP3+G`/`OGG+G`/`WAV+G` (`.zip`), paired audio+`.cdg`, video (`.mp4`, `.webm`, `.mkv`), and audio+`.lrc`.
- Background scanner indexes files without blocking booth UI or live audio, extracting `artist`, `title`, `disc` (e.g., `SC8812-04`), `source`/brand, duration, leading/trailing silence offsets, EBU R128 loudness (`integrated_lufs`, `true_peak_dbtp`), and deterministic `micup` `song_id` (`trk_<24-hex>`).
- Incremental filesystem watching and manual rescan pick up added/moved files and mark missing files `unavailable` without crashing or deleting singer/play history.
- Clickless fuzzy search queries 100,000+ tracks in `< 50ms` (matching artist/title permutations, disc codes, and typos), groups multiple renditions of the same song, remembers preferred brand ranking, and lets the KJ expand/select specific disc versions inline.

## US02 — Offline Standalone Show & Manual Queue Hosting
- KJ starts, pauses, resumes, and ends an **Offline Show** with zero network connectivity and no `micup.live` token configured.
- KJ searches the local library and adds walk-up singers with singer name, selected track version, semitone key offset (`-6` to `+6`), and private booth note.
- Offline queue uses **manual queue management only**: chronological FIFO insertion by default, drag/bump manual reorder, inline song/version/key edits, removal, and 1-click **Defer** (bumps an absent singer down 3 active spots).
- Automated multi-round rotation policies (`round_robin`, `fair_priority`, singer weights), QR mobile intake, and Web Push alerts are **not** active in Offline Mode—preserving the clear capability boundary with Connected `micup.live` Mode.
- KJ views tonight's local performance history and re-queues a returning singer in 1 click with their prior key offset pre-populated.

## US03 — Dual-Bus Playback & Zero-Dead-Air Transitions
- KJ assigns a local folder or playlist to the **Vibe Bus** (sequestered background filler player) with independent play/pause, skip, shuffle, and ducked intermission volume trim.
- Pressing **Start Singer** on the **Stage Bus** triggers one coordinated transition:
  1. Smoothly fades out the Vibe Bus over the profile crossfade window (`~2.0s` default).
  2. Launches the karaoke track directly at its first audible transient (skipping leading dead silence).
  3. Switches the Stage Display to the Performance Scene.
- When the karaoke track reaches trailing silence after the final lyric/CD+G draw packet (or when the KJ clicks **Complete / Next**):
  1. Stage Bus fades out cleanly and marks the request completed.
  2. Stage Display transitions to the Idle / Intermission Scene.
  3. Vibe Bus automatically swells back up to its intermission level so the room never experiences dead air.
- KJ can optionally trigger a **Call-to-Stage Bumper** state before starting the track, projecting the upcoming singer's name and song on the TV while Vibe Bus music keeps playing during their walk to the stage.

## US04 — Real-Time Key, Tempo, Multiplex & Loudness Consistency
- KJ adjusts musical key from `-6` to `+6` semitones (1-semitone steps) and tempo from `-20%` to `+20%` either pre-queued on the request or live mid-performance via **Rubber Band R3** with zero audio dropouts, clicks, or lyric/video desync.
- KJ toggles vocal multiplex routing (`Stereo`, `Left Mono` to strip right-channel multiplex guide vocals, `Right Mono`) live mid-song.
- Every Stage Bus and Vibe Bus track plays at normalized target loudness (`-14 LUFS` default) with true-peak limiting so vintage quiet CD+Gs and hot modern MP4s match levels without manual mixer riding.
- Audio outputs cleanly as stereo line-out to an external hardware mixer (no forced software microphone DSP path), with optional multi-channel device routing to split Stage Bus and Vibe/Headphone Preview Bus onto separate stereo pairs.

## US05 — Zero-Leakage Stage Display & HDMI Hot-Plug Resilience
- KJ assigns any connected secondary display (or borderless capture window for OBS/splitters) as the **Stage Display**, keeping waveform scrubber, booth notes, queue triage, and library search strictly on the Booth Console.
- Stage Display renders three clean composited scenes:
  - **Idle / Intermission:** Backdrop/visualizer + **On Stage / On Deck / In the Hole** rotation cards + announcement ticker + large dynamic Join QR (`micup.live/e/{JOIN_CODE}` when Connected).
  - **Call-to-Stage Bumper:** High-contrast singer welcome banner over backdrop while filler music plays.
  - **Performance:** Crisp GPU-upscaled `300x216` CD+G graphics, synchronized `.lrc` lyrics, or hardware-decoded HD video, with optional subtle corner QR bug and next-singer ticker.
- Unplugging, power-cycling, or re-plugging the HDMI display mid-song never stalls audio playback and never leaks the host OS desktop, mouse cursor, file paths, booth notes, settings dialogs, or error messages onto the audience screen; reconnecting the monitor automatically restores fullscreen Stage output.

## US06 — `micup.live` PAT Onboarding & 1-Click Songbook Sync
- KJ pastes a scoped `mk_live_` Personal Access Token into `hoster`; the token is stored in the OS credential store (never plaintext SQLite/logs) and validated against `micup.live` with actionable feedback on `401` (expired/revoked) or `403` (missing required scopes).
- KJ links local library roots to an accessible `micup.live` Songbook and runs 1-click catalog sync (choosing additive merge or prune-missing replacement), uploading compiled track metadata + host-private `location` paths via presigned S3 import (`import-uploads` → `PUT` → `complete`) or incremental overrides.
- Setting up a secondary booth laptop lets the KJ pull an existing `micup.live` Songbook (including private `location` mappings) and remap base directory prefixes locally if mount paths differ.

## US07 — Connected `micup.live` Live Show, Smart Rotation & Pitch Carry-Over
- KJ selects an existing `micup.live` show or creates, pauses, resumes, updates announcements/policies, restarts (with or without clearing session), or ends a show directly from `hoster`.
- Incoming mobile QR requests appear within seconds via conditional polling (`?since=queue_version`):
  - KJ triages `pending` requests (Accept, Edit, or Reject with a `decline_reason` visible to the singer) when `auto_accept` is off.
  - Active queue reflects `micup.live`'s authoritative rotation (`round_robin`, `fair_priority` + weights, `fcfs`, `manual`) and 3-position Stage Lock Buffer.
- Calling/loading a request transitions cloud status to `up_next` (triggering `micup.live` VAPID Web Push alerts to the singer and on-deck singer) and **pre-arms Stage Bus pitch transposition** to `request.key_change`. Local play/pause/seek holds cloud status at `up_next`.
- Swapping to an alternate local disc/brand rendition before or during load plays the selected file and stamps `played_disc` and `played_brand` onto the cloud request when marked `completed`.
- Clicking **Defer** on an absent singer executes `micup.live`'s 3-spot deferral (`POST .../defer`) without recording a false completion.

## US08 — Bar Wi-Fi Dropout Continuity & Fenced Cloud Reconciliation
- If venue Wi-Fi drops completely during a Connected show, `hoster` displays a clear `Offline — Queuing Sync` badge while current audio/video playback, Vibe Bus transitions, local search, walk-up singer additions, local deferrals/reorders, and song completions continue with zero lag or blocking dialogs.
- Offline completions capture exact wall-clock `performed_at` timestamps and stamped `played_disc`/`played_brand` in a durable local outbox with stable `Idempotency-Key`s.
- Upon network recovery, `hoster` drains the outbox using `expected_queue_version` and `Idempotency-Key`; if concurrent edits occurred on `micup.live` (`409 queue_version_conflict`), `hoster` reloads the authoritative cloud snapshot, merges non-conflicting changes, and presents a 1-click choice (`Keep Local Active Order` vs. `Use Cloud Order`) when active queue ordering diverged.

## US09 — External `video_url` / Player Handoff
- When a queued request resolves to an external `video_url` (such as a YouTube karaoke track) rather than a local file, `hoster` ducks the Vibe Bus, opens/controls the external target cleanly on cue, keeps the cloud request `up_next`, and swells the Vibe Bus + stamps completion when the KJ finishes the turn.

## US10 — Eyes-Free Booth Ergonomics & Declarative OSS Customization
- High-contrast **"Dark Sticker Energy"** booth console keeps transport, waveform preview (highlighting intro vocal start and trailing silence), live queue, staging inbox, and local search visible without modal clutter on a 13"–16" laptop in a dark bar.
- Every live booth action (focus search, call/play, pause, complete, defer +3, key `-`/`+`/`0`, multiplex cycle, Vibe Bus skip/duck) is operable via single-keystroke shortcuts and mappable USB MIDI / HID / Stream Deck triggers.
- Theme tokens, panel layout, stage overlay composition, shortcut/MIDI bindings, and crossfade timings are driven by one internal declarative `CustomizationProfile` struct in source code (no local customization GUI in `hoster`; OSS users customize code directly, while future paid `micup.live` cloud profiles will populate the same struct).
