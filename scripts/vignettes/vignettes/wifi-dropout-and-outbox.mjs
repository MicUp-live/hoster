import assert from 'node:assert/strict'

export const name = 'wifi-dropout-and-outbox'
export const meta = {
  title: 'Bar Wi-Fi Dropout Continuity & Fenced Outbox Reconciliation (US08)',
  summary:
    'During a live Connected micup.live show, venue Wi-Fi drops completely. Hoster surfaces the Offline — Queuing Sync status while KJ Trent completes Alice’s turn and adds walk-up Elena with zero interruption, then reconnects and resolves a concurrent 409 cloud edit via Adopt Cloud Order.',
}

export async function run(runner, { cloud }) {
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

  // 1. Connect & attach Saturday Night at Neon Lounge
  await booth.page.getByRole('button', { name: 'micup.live' }).click()
  await booth.page.locator('#pat-token-input').fill('mk_live_wifi_dropout_pat')
  await booth.page.getByRole('button', { name: 'Save PAT' }).click()
  await booth.page.getByText(/PAT verified/).waitFor()
  await booth.page.getByRole('button', { name: 'Attach Show' }).click()
  await booth.page.getByRole('heading', { name: 'Saturday Night at Neon Lounge' }).waitFor()
  await stage.page.getByText('NEON42').waitFor()

  // 2. Simulate complete venue Wi-Fi dropout mid-show
  cloud.state.offline = true
  await runner.invokeBridge('__sync_now')
  await booth.page.getByText(/Offline — Queuing Sync/).waitFor()

  // Keep running the show offline: call & complete Alice, add walk-up Elena
  const bridge = booth.page.getByLabel('Stage Transition Bridge')
  await bridge.getByRole('button', { name: /Call → Stage/ }).click()
  await bridge.getByRole('button', { name: /Start Singer/ }).click()
  await stage.page.locator('.stage-lrc-box').waitFor()
  await bridge.getByRole('button', { name: /Finish Turn/ }).click()

  await booth.page.getByRole('tab', { name: '+ Walk-Up' }).click()
  await booth.page.locator('#walkup-singer').fill('Elena')
  await booth.page.locator('#walkup-title').fill('Dreams')
  await booth.page.locator('#walkup-artist').fill('Fleetwood Mac')
  await booth.page.getByRole('button', { name: 'Add Walk-Up to Queue' }).click()
  await booth.page.locator('.queue-card').filter({ hasText: 'Elena' }).waitFor()

  const offlineSnap = await runner.invokeBridge('get_booth_snapshot')
  assert.ok(offlineSnap.outbox_pending >= 2, 'Expected durable local outbox ops queued while offline')

  await runner.snap(
    'wifi-dropped-continuing-offline',
    'Wi-Fi Dropped: Live Turn Completed & Walk-Up Queued in Durable Outbox',
    'Even with micup.live unreachable, Hoster shows Offline — Queuing Sync while Trent finishes Alice’s turn and adds Elena locally with zero blocking dialogs.',
    ['booth', 'stage'],
    { allowAlerts: true }
  )

  // 3. Wi-Fi returns -> drain outbox cleanly, then trigger 409 conflict & resolve with Adopt Cloud Order
  cloud.state.offline = false
  await runner.invokeBridge('__sync_now')
  await booth.page.getByText(/Offline — Queuing Sync/).waitFor({ state: 'detached' })

  cloud.state.forceConflictOnNextReorder = true
  const elenaCard = booth.page.locator('.queue-card').filter({ hasText: 'Elena' })
  await elenaCard.getByRole('button', { name: /More actions for Elena/ }).click()
  await elenaCard.getByRole('button', { name: 'Move Elena up' }).click()
  await runner.invokeBridge('__sync_now')
  await booth.page.getByText(/Queue version conflict/).waitFor()

  await runner.snap(
    'reconnected-adopt-cloud-choice',
    'Reconnected: Outbox Drained & Adopt Cloud Order Conflict Resolution',
    'When Wi-Fi recovers, queued completions and walk-ups drain; if a concurrent reorder collides (409), Trent can choose Adopt Cloud Order to accept the server’s queue.',
    ['booth', 'stage'],
    { allowAlerts: true }
  )

  await booth.page.getByRole('button', { name: 'Adopt Cloud Order' }).click()
  await booth.page.getByText(/Queue version conflict/).waitFor({ state: 'detached' })
  const recoveredSnap = await runner.invokeBridge('get_booth_snapshot')
  assert.equal(recoveredSnap.outbox_pending, 0, 'Outbox should be fully drained after resolution')

  await runner.snap(
    'outbox-reconciled',
    'Cloud Queue Reconciled & Outbox Drained to Zero',
    'After adopting the authoritative cloud order, the outbox is completely drained and Booth + Stage TV are back in live sync.',
    ['booth', 'stage']
  )
}
