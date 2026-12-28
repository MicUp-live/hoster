import test from 'node:test'
import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { eventToShortcut } from '../src/shared/shortcuts.js'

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

  assert.match(boothMain, /<BoothErrorBoundary><BoothApp \/><\/BoothErrorBoundary>/)
  assert.match(settings, /show\?\.auto_accept/)
  assert.match(settings, /show\?\.max_active_per_singer/)
  assert.match(intake, /await onSubmitWalkup\?\.\(/)
  assert.match(modals, /Link failed:/)
  assert.match(modals, /Detach failed:/)
})
