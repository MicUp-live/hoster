import test from 'node:test'
import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { eventToShortcut, isInteractiveTarget, matchKeyboardEvent, buildShortcutMap } from '../src/shared/shortcuts.js'
import { applyProfileTokens } from '../src/shared/profile.js'

const REPO_ROOT = fileURLToPath(new URL('../..', import.meta.url))
const WORKFLOWS_DIR = resolve(REPO_ROOT, '.github/workflows')

test('GitHub Actions workflows pin all external uses to 40-char commit SHAs and set least-privilege permissions', () => {
  const files = readdirSync(WORKFLOWS_DIR).filter((f) => f.endsWith('.yml') || f.endsWith('.yaml'))
  assert.ok(files.length >= 3, 'expected ci.yml, release.yml, and pages.yml')

  for (const file of files) {
    const text = readFileSync(resolve(WORKFLOWS_DIR, file), 'utf8')
    assert.match(text, /^permissions:\s*\n\s+contents:\s*read\b/m, `${file} must default to permissions: contents: read`)

    const usesMatches = [...text.matchAll(/uses:\s*([^\s#]+)/g)]
    assert.ok(usesMatches.length > 0, `${file} should contain action uses entries`)
    for (const [, ref] of usesMatches) {
      if (ref.startsWith('./')) continue
      assert.match(
        ref,
        /^[^@]+@[0-9a-f]{40}$/,
        `${file} references unpinned action "${ref}" (must pin to 40-char commit SHA)`,
      )
    }
  }
})

test('CI runs cargo test on macOS/Windows and Release pins Tauri CLI, signing env, and SHA256SUMS', () => {
  const ci = readFileSync(resolve(WORKFLOWS_DIR, 'ci.yml'), 'utf8')
  const release = readFileSync(resolve(WORKFLOWS_DIR, 'release.yml'), 'utf8')
  const bundleTask = readFileSync(resolve(REPO_ROOT, 'mise-tasks/bundle'), 'utf8')

  const testMatches = [...ci.matchAll(/cargo test --workspace/g)]
  assert.ok(testMatches.length >= 2, 'ci.yml must run cargo test --workspace on both macOS and Windows')

  assert.doesNotMatch(release, /@tauri-apps\/cli@2(?:\s|$)/, 'release.yml must not use floating @tauri-apps/cli@2')
  assert.doesNotMatch(bundleTask, /@tauri-apps\/cli@2(?:\s|$)/, 'mise-tasks/bundle must not use floating @tauri-apps/cli@2')
  assert.match(release, /APPLE_SIGNING_IDENTITY/)
  assert.match(release, /TAURI_SIGNING_PRIVATE_KEY/)
  assert.match(release, /SHA256SUMS\.txt/)
})

test('Every job running the Rust workspace tests checks out and points to the server fixtures', () => {
  for (const file of ['ci.yml', 'release.yml']) {
    const text = readFileSync(resolve(WORKFLOWS_DIR, file), 'utf8')
    for (const job of text.split(/^  [\w-]+:\s*$/m)) {
      if (!/cargo test --workspace|mise run check\b/.test(job)) continue
      const checkout = job.indexOf('repository: micup-live/server')
      assert.ok(checkout >= 0 && checkout < job.search(/cargo test --workspace|mise run check\b/))
      assert.match(job, /sparse-checkout: testdata\/contracts/)
      assert.match(job, /MICUP_CONTRACT_FIXTURES_DIR:.*\/testdata\/contracts/)
    }
  }
})

test('stage.css preserves 300:216 CD+G aspect ratio and shortcuts.js preserves Shift on named keys', () => {
  const stageCss = readFileSync(resolve(REPO_ROOT, 'ui/src/stage/stage.css'), 'utf8')
  assert.match(stageCss, /grid-template-rows:\s*minmax\(0,\s*1fr\)\s+auto/)
  assert.match(stageCss, /aspect-ratio:\s*300\s*\/\s*216/)

  assert.equal(eventToShortcut({ key: 'Enter', shiftKey: true }), 'shift+enter')
  assert.equal(eventToShortcut({ key: ' ', shiftKey: true }), 'shift+space')
  assert.equal(eventToShortcut({ key: 'ArrowRight', shiftKey: true }), 'shift+arrowright')
  assert.equal(eventToShortcut({ key: '?', shiftKey: true }), '?')
})

test('Booth root ErrorBoundary, ShowSettingsPanel hydration, walkup await, and SyncDialog error guards', () => {
  const boothMain = readFileSync(resolve(REPO_ROOT, 'ui/src/booth/main.jsx'), 'utf8')
  const settings = readFileSync(resolve(REPO_ROOT, 'ui/src/booth/ShowSettingsPanel.jsx'), 'utf8')
  const intake = readFileSync(resolve(REPO_ROOT, 'ui/src/booth/IntakePane.jsx'), 'utf8')
  const modals = readFileSync(resolve(REPO_ROOT, 'ui/src/booth/BoothModals.jsx'), 'utf8')
  const stageDisplay = readFileSync(resolve(REPO_ROOT, 'ui/src/stage/StageDisplay.jsx'), 'utf8')

  assert.match(boothMain, /<BoothErrorBoundary><BoothApp \/><\/BoothErrorBoundary>/)
  assert.match(settings, /isCompleteShowPolicies/)
  assert.match(settings, /show\.auto_accept/)
  assert.match(settings, /show\.max_active_per_singer/)
  assert.match(settings, /Retry/)
  assert.match(intake, /await onSubmitWalkup\?\.\(/)
  assert.match(modals, /Link failed:/)
  assert.match(modals, /Detach failed:/)
  assert.match(stageDisplay, /safeTickerIdx/)
})

test('applyProfileTokens sets booth layout CSS vars and shortcuts do not hijack focused buttons/tabs', () => {
  const props = new Map()
  const prevDoc = globalThis.document
  globalThis.document = {
    documentElement: { style: { setProperty: (k, v) => props.set(k, v) } },
    getElementById: (id) => (id === 'app' ? {} : null),
  }
  try {
    applyProfileTokens({
      theme: { css_vars: { '--color-bg': '#0b0b10' } },
      layout: { queue_pane_weight: 0.6, library_pane_weight: 0.4, font_scale: 1.1 },
    })
  } finally {
    globalThis.document = prevDoc
  }
  assert.equal(props.get('--color-bg'), '#0b0b10')
  assert.equal(props.get('--booth-queue-weight'), '0.6fr')
  assert.equal(props.get('--booth-library-weight'), '0.4fr')
  assert.equal(props.get('--booth-font-scale'), '1.1')

  const map = buildShortcutMap([
    { shortcut: 'Space', action: 'toggle_play_pause' },
    { shortcut: 'Enter', action: 'call_or_start_singer' },
    { shortcut: 'Ctrl+Enter', action: 'complete_and_next' },
  ])
  const buttonTarget = { tagName: 'BUTTON', getAttribute: () => null }
  const tabTarget = { tagName: 'DIV', getAttribute: (k) => (k === 'role' ? 'tab' : null) }
  assert.equal(isInteractiveTarget(buttonTarget), true)
  assert.equal(isInteractiveTarget(tabTarget), true)
  assert.equal(matchKeyboardEvent({ key: ' ', target: buttonTarget }, map), null)
  assert.equal(matchKeyboardEvent({ key: 'Enter', target: tabTarget }, map), null)
  assert.equal(matchKeyboardEvent({ key: 'Enter', ctrlKey: true, target: buttonTarget }, map), 'complete_and_next')

  const boothCss = readFileSync(resolve(REPO_ROOT, 'ui/src/booth/booth.css'), 'utf8')
  assert.match(boothCss, /\.booth-dialog\s*\{[\s\S]*max-block-size:\s*88dvh/)
  assert.match(boothCss, /\.booth-dialog\s*\{[\s\S]*overflow-y:\s*auto/)
  assert.match(boothCss, /\.booth-dialog:modal\s*\{[\s\S]*overscroll-behavior:\s*contain/)
  assert.match(boothCss, /\.inline-form\s*\{[\s\S]*flex-wrap:\s*wrap/)
  assert.match(boothCss, /\.field-select\s*\{[\s\S]*min-inline-size:\s*0/)
})
