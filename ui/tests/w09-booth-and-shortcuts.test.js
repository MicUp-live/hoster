import test from 'node:test'
import assert from 'node:assert/strict'
import { buildShortcutMap, matchKeyboardEvent } from '../src/shared/shortcuts.js'
import { syncVideoToAudioClock } from '../src/stage/sync.js'

test('W09 keyboard shortcut matcher honors CustomizationProfile, editable inputs, and IME safety', () => {
  const map = buildShortcutMap([
    { shortcut: '/', action: 'focus_search' },
    { shortcut: 'Space', action: 'toggle_play_pause' },
    { shortcut: 'Ctrl+Enter', action: 'complete_and_next' },
    { shortcut: 'Ctrl+Shift+S', action: 'vibe_skip_track' },
  ])

  // Normal single-key shortcut works on non-editable targets
  assert.equal(
    matchKeyboardEvent({ key: '/', target: { tagName: 'BODY' } }, map),
    'focus_search'
  )
  assert.equal(
    matchKeyboardEvent({ key: ' ', target: { tagName: 'DIV' } }, map),
    'toggle_play_pause'
  )

  // Bare keys are suppressed while typing inside INPUT/TEXTAREA
  assert.equal(
    matchKeyboardEvent({ key: '/', target: { tagName: 'INPUT' } }, map),
    null
  )

  // Modifier combos still work inside inputs
  assert.equal(
    matchKeyboardEvent({ key: 'Enter', ctrlKey: true, target: { tagName: 'INPUT' } }, map),
    'complete_and_next'
  )
  assert.equal(
    matchKeyboardEvent(
      { key: 'S', ctrlKey: true, shiftKey: true, target: { tagName: 'BODY' } },
      map
    ),
    'vibe_skip_track'
  )

  // IME composition events (isComposing or Safari keyCode 229) are ignored
  assert.equal(
    matchKeyboardEvent(
      { key: 'Enter', ctrlKey: true, isComposing: true, target: { tagName: 'BODY' } },
      map
    ),
    null
  )
  assert.equal(
    matchKeyboardEvent(
      { key: 'Enter', ctrlKey: true, keyCode: 229, target: { tagName: 'BODY' } },
      map
    ),
    null
  )
})

test('W08/W09 syncVideoToAudioClock locks video slave within 25ms drift budget', () => {
  const mockVideo = {
    readyState: 2,
    seeking: false,
    paused: false,
    currentTime: 10.0,
    playbackRate: 1.0,
    pause() {
      this.paused = true
    },
    play() {
      this.paused = false
      return Promise.resolve()
    },
  }

  // Large drift (>60ms) -> hard snap
  syncVideoToAudioClock(mockVideo, 10_200, 1.0, true)
  assert.equal(mockVideo.currentTime, 10.2)
  assert.equal(mockVideo.playbackRate, 1.0)

  // Moderate drift (+30ms) -> soft +2% nudge
  mockVideo.currentTime = 10.0
  syncVideoToAudioClock(mockVideo, 10_030, 1.0, true)
  assert.equal(mockVideo.playbackRate, 1.02)

  // Paused state pauses video
  syncVideoToAudioClock(mockVideo, 10_030, 1.0, false)
  assert.equal(mockVideo.paused, true)

  // Unready video (readyState === 0) is not mutated
  mockVideo.readyState = 0
  mockVideo.currentTime = 0
  syncVideoToAudioClock(mockVideo, 5_000, 1.0, true)
  assert.equal(mockVideo.currentTime, 0)
})
