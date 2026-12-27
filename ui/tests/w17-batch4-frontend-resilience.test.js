import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { drawCdgFrame } from '../src/shared/cdgFrame.js'
import { buildShortcutMap, matchKeyboardEvent } from '../src/shared/shortcuts.js'
import { syncVideoToAudioClock } from '../src/stage/sync.js'

const UI_SRC = fileURLToPath(new URL('../src', import.meta.url))

test('drawCdgFrame reuses ImageData buffers per canvas and decodes CLUT packets', () => {
  let createCalls = 0
  let lastPainted = null
  const mockCtx = {
    createImageData(w, h) {
      createCalls += 1
      return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) }
    },
    putImageData(img) {
      lastPainted = img
    },
  }
  const canvas = {
    width: 0,
    height: 0,
    getContext() {
      return mockCtx
    },
  }

  // 2x2 frame: 68-byte CLUT (entry 0 = red, entry 1 = green) + 4 pixel indices [0, 1, 1, 0]
  const bytes = new Uint8Array(68 + 4)
  bytes.set([255, 10, 20, 255], 0)
  bytes.set([30, 200, 40, 255], 4)
  bytes.set([0, 1, 1, 0], 68)
  const b64 = Buffer.from(bytes).toString('base64')

  drawCdgFrame(canvas, b64, 2, 2)
  assert.equal(createCalls, 1)
  const firstImageData = lastPainted
  assert.deepEqual([...firstImageData.data.slice(0, 8)], [255, 10, 20, 255, 30, 200, 40, 255])

  // Second frame on the same canvas must reuse the allocated ImageData
  bytes.set([1, 0, 0, 1], 68)
  drawCdgFrame(canvas, Buffer.from(bytes).toString('base64'), 2, 2)
  assert.equal(createCalls, 1)
  assert.equal(lastPainted, firstImageData)
  assert.deepEqual([...lastPainted.data.slice(0, 8)], [30, 200, 40, 255, 255, 10, 20, 255])
})

test('syncVideoToAudioClock snaps paused video when drift exceeds 60ms', () => {
  const pausedSeek = {
    readyState: 2,
    seeking: false,
    paused: true,
    currentTime: 5.0,
    playbackRate: 1.0,
    pause() {
      this.paused = true
    },
  }
  syncVideoToAudioClock(pausedSeek, 12500, 1.0, false)
  assert.equal(pausedSeek.currentTime, 12.5)

  // Small drift (<= 60ms) while paused should not trigger an unnecessary seek
  const pausedSmallDrift = {
    readyState: 2,
    seeking: false,
    paused: false,
    currentTime: 10.0,
    playbackRate: 1.0,
    pause() {
      this.paused = true
    },
  }
  syncVideoToAudioClock(pausedSmallDrift, 10030, 1.0, false)
  assert.equal(pausedSmallDrift.paused, true)
  assert.equal(pausedSmallDrift.currentTime, 10.0)
})

test('matchKeyboardEvent suppresses all shortcuts inside open dialogs', () => {
  const map = buildShortcutMap([
    { shortcut: 'Space', action: 'transport.play_pause' },
    { shortcut: 'Ctrl+Space', action: 'transport.stop' },
  ])
  const dialogTarget = {
    tagName: 'BUTTON',
    closest(selector) {
      return selector === 'dialog[open]' ? {} : null
    },
  }
  assert.equal(
    matchKeyboardEvent({ key: ' ', target: dialogTarget }, map),
    null,
  )
  assert.equal(
    matchKeyboardEvent({ key: ' ', ctrlKey: true, target: dialogTarget }, map),
    null,
  )
})

test('Batch 4 stage resilience, live signals, and destructive confirmation guards', () => {
  const stageMain = readFileSync(resolve(UI_SRC, 'stage/main.jsx'), 'utf8')
  const stageDisplay = readFileSync(resolve(UI_SRC, 'stage/StageDisplay.jsx'), 'utf8')
  const boothMain = readFileSync(resolve(UI_SRC, 'booth/main.jsx'), 'utf8')
  const queuePane = readFileSync(resolve(UI_SRC, 'booth/QueuePane.jsx'), 'utf8')
  const libraryPane = readFileSync(resolve(UI_SRC, 'booth/LibraryPane.jsx'), 'utf8')
  const boothModals = readFileSync(resolve(UI_SRC, 'booth/BoothModals.jsx'), 'utf8')

  assert.match(stageMain, /class StageErrorBoundary/)
  assert.match(stageMain, /cdgFrameSignal\.value = null/)

  assert.match(stageDisplay, /onLoadedMetadata/)
  assert.match(stageDisplay, /onError/)
  assert.match(stageDisplay, /scrollIntoView/)

  assert.match(boothMain, /from '\.\/liveSignals\.js'/)
  assert.match(boothMain, /searchSeqRef/)

  assert.match(queuePane, /Confirm End\?/)
  assert.match(libraryPane, /Confirm\?/)
  assert.match(boothModals, /let cancelled = false/)
})

test('drawCdgFrame safely ignores malformed base64 payloads without throwing', () => {
  const canvas = { width: 0, height: 0, getContext: () => ({ createImageData: (w, h) => ({ width: w, height: h, data: new Uint8ClampedArray(w * h * 4) }), putImageData() {} }) }
  assert.doesNotThrow(() => drawCdgFrame(canvas, '%%%not-valid-base64%%%', 2, 2))
})

test('R2-Batch 1: SyncDialog declares busy state, StageDisplay guards LRC array, and runIpc supports rethrow', () => {
  const modals = readFileSync(resolve(UI_SRC, 'booth/BoothModals.jsx'), 'utf8')
  const stageDisplay = readFileSync(resolve(UI_SRC, 'stage/StageDisplay.jsx'), 'utf8')
  const boothMain = readFileSync(resolve(UI_SRC, 'booth/main.jsx'), 'utf8')
  const stageCss = readFileSync(resolve(UI_SRC, 'stage/stage.css'), 'utf8')

  assert.match(modals, /const \[busy, setBusy\] = useState\(false\)/)
  assert.match(modals, /Confirm Clear\?/)
  assert.match(stageDisplay, /Array\.isArray\(projection\?\.visual_mode\?\.lines\)/)
  assert.match(stageDisplay, /useMemo/)
  assert.match(boothMain, /refreshSeqRef/)
  assert.match(boothMain, /rethrow:\s*true/)
  assert.match(stageCss, /overflow-y:\s*auto/)
})
