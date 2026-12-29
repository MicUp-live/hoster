import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import {
  collectTonightSingers,
  computeWaitTimesMs,
  formatDurationMs,
  formatWaitLabel,
  getTrackStatus,
} from '../src/booth/queueHelpers.js'

const UI_SRC = fileURLToPath(new URL('../src', import.meta.url))

test('W16 queueHelpers computes wait times, track readiness, and tonight-only singer list', () => {
  const queue = [
    { id: 1, singer_name: 'Alice', tempo_ratio: 1.0, video_url: '' },
    { id: 2, singer_name: 'Bob', tempo_ratio: 1.2, video_url: '' },
    { id: 3, singer_name: 'Charlie', tempo_ratio: 1.0, video_url: 'https://youtu.be/abc' },
    { id: 4, singer_name: 'alice', tempo_ratio: 1.0, video_url: '' },
  ]
  const meta = {
    1: { duration_ms: 180_000, has_local_file: true, is_available: true },
    2: { duration_ms: 240_000, has_local_file: true, is_available: false },
  }

  // Head item has 60s elapsed -> 120s left before Bob; Bob at 1.2x is 200s -> 320s before Charlie.
  const waits = computeWaitTimesMs(queue, meta, 60_000)
  assert.equal(waits[0], 0)
  assert.equal(waits[1], 120_000)
  assert.equal(waits[2], 320_000)
  assert.equal(formatDurationMs(185_000), '3:05')
  assert.equal(formatWaitLabel(waits[0]), 'Up next')
  assert.equal(formatWaitLabel(waits[1]), '~2m wait')

  assert.equal(getTrackStatus(queue[0], meta), 'ready')
  assert.equal(getTrackStatus(queue[1], meta), 'unavailable')
  assert.equal(getTrackStatus(queue[2], meta), 'external')
  assert.equal(getTrackStatus(queue[3], meta), 'missing')

  const singers = collectTonightSingers(
    queue,
    [{ singer_name: 'Zara' }, { singer_name: 'Bob' }],
    [{ singer_name: 'Aaron' }]
  )
  assert.deepEqual(singers, ['Aaron', 'Alice', 'Bob', 'Charlie', 'Zara'])
})

test('W16/W17 Studio Mode booth uses BG Music, Duck Music, per-deck outputs, and tabbed intake', () => {
  const stageDeck = readFileSync(resolve(UI_SRC, 'booth/StageDeckPanel.jsx'), 'utf8')
  const previewDeck = readFileSync(resolve(UI_SRC, 'booth/PreviewDeckPanel.jsx'), 'utf8')
  const bridge = readFileSync(resolve(UI_SRC, 'booth/StageBridge.jsx'), 'utf8')
  const intake = readFileSync(resolve(UI_SRC, 'booth/IntakePane.jsx'), 'utf8')
  const queueSrc = readFileSync(resolve(UI_SRC, 'booth/QueuePane.jsx'), 'utf8')

  // BG Music naming (zero user-facing Vibe Bus labels)
  assert.match(stageDeck, /BG Music/)
  assert.match(queueSrc, /Complete &amp; BG Music/)
  assert.doesNotMatch(stageDeck, /Vibe Bus|Vibe:|Load Vibe Folder|Audio &amp; Vibe/)
  assert.doesNotMatch(queueSrc, /Complete &amp; Vibe/)

  // Hardware mixer owns mics: Duck Music (not Mic Duck)
  assert.match(bridge, /Duck Music/)
  assert.doesNotMatch(bridge, /Mic Duck/)

  // Per-deck audio output selectors (BG tied to Stage)
  assert.match(previewDeck, /PREVIEW OUT/)
  assert.match(stageDeck, /STAGE \+ BG OUT/)

  // Bottom-right tabbed intake: Songbook, Requests, + Walk-Up
  assert.match(intake, /Songbook/)
  assert.match(intake, /Requests \(/)
  assert.match(intake, /\+ Walk-Up/)

  // W18 Prep-in-Preview auto-save & Stage Bridge "Not Next" safety warning
  assert.match(bridge, /NOT NEXT/)
  assert.match(bridge, /Finish Turn/)
  assert.match(previewDeck, /Return to Queue/)
  assert.match(previewDeck, /Auto-saved/)
  assert.match(queueSrc, /Call Now/)

  // W19 Connected queue management: Show Settings, Decline presets, active-queue Decline & Round badges
  const showSettings = readFileSync(resolve(UI_SRC, 'booth/ShowSettingsPanel.jsx'), 'utf8')
  assert.match(intake, /DECLINE_REASON_PRESETS/)
  assert.match(intake, /Decline/)
  assert.match(queueSrc, /ShowSettingsPanel/)
  assert.match(queueSrc, /DeclineInlineForm/)
  assert.match(queueSrc, /R\{item\.round\}/)
  assert.match(showSettings, /fair_priority/)
  assert.match(showSettings, /Auto-accept mobile requests/)
  assert.match(showSettings, /Restart &amp; Clear/)
})
