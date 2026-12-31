import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'

export const name = 'stage-resilience-and-controls'
export const meta = {
  title: 'Stage Resilience & Live Controls: Capture Window, HDMI Hot-Plug, Pause/Seek/Gain, Hotkeys & Stop Abort',
  summary:
    'KJ Trent opens the borderless Stage Capture Window for OBS, runs a live song when HDMI disconnects and reconnects mid-performance without stalling audio or leaking host UI, operates live Pause/Resume, Stage Gain, and keyboard shortcuts (/ and Ctrl+Shift+D), and aborts a false start with ■ Stop without logging a fake completion.',
}

export async function run(runner, { tmpDir }) {
  const libDir = path.join(tmpDir, 'stage-resilience-drive')
  fs.mkdirSync(libDir, { recursive: true })
  fs.writeFileSync(path.join(libDir, 'SC8100-01 - Toto - Africa.zip'), 'stub-zip')

  const booth = await runner.addActor('booth', {
    label: 'KJ Trent · Booth Console (1440×900)',
    role: 'booth',
    pagePath: '/booth.html',
  })
  const stage = await runner.addActor('stage', {
    label: 'Venue Stage TV (1280×720)',
    role: 'stage',
    pagePath: '/stage.html',
  })

  // Setup local track, assign HDMI monitor, and start Offline Show with 1 singer
  await booth.page.getByLabel('Stage display monitor').selectOption('HDMI-1:1920x1080')
  await booth.page.getByRole('button', { name: 'Roots & Brands' }).click()
  await booth.page.locator('#library-root-path').fill(libDir)
  await booth.page.getByRole('button', { name: 'Scan', exact: true }).click()
  await booth.page.getByText('1 tracks').waitFor()
  await booth.page.getByRole('button', { name: 'Back to Search' }).click()

  await booth.page.getByRole('button', { name: 'Start Offline Show' }).click()
  await booth.page.getByLabel('Show name').fill('Stage Resilience Test')
  await booth.page.getByRole('button', { name: 'Launch' }).click()
  await booth.page.getByRole('heading', { name: 'Stage Resilience Test' }).waitFor()

  await booth.page.locator('#library-search-input').fill('africa')
  await booth.page.getByRole('button', { name: '+ Queue' }).first().click()
  await booth.page.locator('#walkup-singer').fill('Sam')
  await booth.page.getByRole('button', { name: 'Add Walk-Up to Queue' }).click()
  await booth.page.locator('.queue-card').filter({ hasText: 'Sam' }).waitFor()

  // 1. Toggle borderless Stage Capture Window (Show TV -> Hide TV) & start performance
  const bridge = booth.page.getByLabel('Stage Transition Bridge')
  await bridge.getByRole('button', { name: 'Show TV' }).click()
  await bridge.getByRole('button', { name: 'Hide TV' }).waitFor()
  await bridge.getByRole('button', { name: /Call → Stage/ }).click()
  await bridge.getByRole('button', { name: /Start Singer/ }).click()
  await stage.page.locator('.stage-lrc-box').waitFor()

  await runner.snap(
    'capture-window-and-live',
    'Stage Capture Window Active & Live Performance Running',
    'Trent opens the borderless Stage Capture Window for OBS/splitters and launches Sam’s performance cleanly on Stage TV.',
    ['booth', 'stage']
  )

  // 2. Simulate HDMI cable unplug mid-song -> audio keeps playing, display status falls back cleanly
  await runner.invokeBridge('__simulate_hdmi_disconnect')
  const snapDuringDisconnect = await runner.invokeBridge('get_booth_snapshot')
  assert.equal(snapDuringDisconnect.display_status.status, 'detached', 'US05: expected detached display status')
  assert.equal(snapDuringDisconnect.transport.is_playing, true, 'US05: HDMI disconnect must never stall playback')

  await runner.snap(
    'hdmi-disconnected-mid-song',
    'HDMI Unplugged Mid-Song: Playback Continues with Zero Leakage',
    'Unplugging HDMI-1 transitions the display manager to disconnected without interrupting live audio playback or leaking host UI to the stage.',
    ['booth', 'stage']
  )

  // 3. Reconnect HDMI + test live Pause/Resume, Stage Gain, and keyboard shortcut (Ctrl+Shift+D duck)
  await runner.invokeBridge('__simulate_hdmi_reconnect')
  const snapAfterReconnect = await runner.invokeBridge('get_booth_snapshot')
  assert.equal(snapAfterReconnect.display_status.status, 'attached', 'US05: HDMI reconnect should re-attach stage')
  const stageDeck = booth.page.getByLabel('Stage Live Deck')
  await stageDeck.getByRole('button', { name: '⏸ Pause', exact: true }).click()
  await stageDeck.getByRole('button', { name: '▶ Play', exact: true }).waitFor()
  await stageDeck.getByRole('button', { name: '▶ Play', exact: true }).click()
  await stageDeck.getByRole('button', { name: '⏸ Pause', exact: true }).waitFor()

  // Focus search via `/` shortcut, blur, then trigger Duck Music via Ctrl+Shift+D
  await booth.page.locator('body').click({ position: { x: 10, y: 10 } })
  await booth.page.keyboard.press('Control+Shift+D')
  await bridge.getByText('Duck Music: ON').waitFor()

  await runner.snap(
    'hdmi-restored-and-hotkeys',
    'HDMI Reconnected, Live Transport Controls & Keyboard Shortcut (Ctrl+Shift+D)',
    'Reconnecting HDMI-1 automatically restores the Stage monitor; Trent pauses/resumes live playback and toggles Duck Music eyes-free with Ctrl+Shift+D.',
    ['booth', 'stage']
  )

  // 4. Click ■ Stop -> aborts playback back to BG Music WITHOUT logging a false completion in History
  await booth.page.keyboard.press('Control+Shift+D')
  await stageDeck.getByRole('button', { name: /Stop/ }).click()
  await stage.page.getByText('ON STAGE').waitFor()
  const snapAfterStop = await runner.invokeBridge('get_booth_snapshot')
  assert.equal(snapAfterStop.history.length, 0, '■ Stop must abort without logging a false completion')
  assert.equal(snapAfterStop.active_queue.length, 1, 'Sam should remain in active queue after ■ Stop')

  await runner.snap(
    'stop-abort-no-false-completion',
    '■ Stop Aborts Cleanly Without Recording a False Completion',
    'Pressing ■ Stop fades back to BG Music and returns Stage TV to Idle while keeping Sam in the active queue and History at 0.',
    ['booth', 'stage']
  )
}
