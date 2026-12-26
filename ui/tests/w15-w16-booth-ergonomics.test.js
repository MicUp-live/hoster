import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import {
  collectTonightSingers,
  computeWaitTimesMs,
  formatDurationMs,
  formatWaitLabel,
  getTrackStatus,
} from '../src/booth/queueHelpers.js'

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

test('W16 booth UI renames user-facing Vibe Bus labels to BG Music', () => {
  const transportSrc = readFileSync(resolve('src/booth/TransportHeader.jsx'), 'utf8')
  const queueSrc = readFileSync(resolve('src/booth/QueuePane.jsx'), 'utf8')

  assert.match(transportSrc, /BG Music/)
  assert.match(queueSrc, /Complete &amp; BG Music/)
  assert.doesNotMatch(transportSrc, /Vibe Bus|Vibe:|Load Vibe Folder|Audio &amp; Vibe/)
  assert.doesNotMatch(queueSrc, /Complete &amp; Vibe/)
})
