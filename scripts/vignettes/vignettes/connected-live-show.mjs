import assert from 'node:assert/strict'

export const name = 'connected-live-show'
export const meta = {
  title: 'Connected micup.live Show: PAT Onboarding, Staging Triage, 409 Conflict & External Video',
  summary:
    'KJ Trent saves and verifies a micup.live PAT, pulls a cloud songbook with path-prefix remapping, attaches a live cloud show with Join QR on Stage TV, triages Charlie from Staging Inbox, resolves a 409 queue version conflict, and runs an external video_url handoff.',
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

  // 1. Open Sync dialog, save & verify PAT
  await booth.page.getByRole('button', { name: 'micup.live' }).click()
  await booth.page.locator('#pat-token-input').fill('mk_live_vignette_demo_token')
  await booth.page.getByRole('button', { name: 'Save PAT' }).click()
  await booth.page.getByText(/PAT verified/).waitFor()

  // Pull cloud songbook with path-prefix remapping (D:/Karaoke -> /Volumes/Karaoke)
  await booth.page.getByPlaceholder('Remote prefix (e.g. D:/Karaoke)').fill('D:/Karaoke')
  await booth.page.getByPlaceholder('Local prefix (e.g. /Volumes/Karaoke)').fill('/Volumes/Karaoke')
  await booth.page.getByRole('button', { name: 'Pull Songs' }).click()
  await booth.page.getByText(/Pulled 2 tracks \(2 paths remapped\)/).waitFor()

  await runner.snap(
    'pat-and-songbook-pull',
    'PAT Verified & Cloud Songbook Pulled with Prefix Remap',
    'Trent verifies his mk_live_ PAT against micup.live and pulls The Neon Lounge Songbook onto a secondary laptop with Windows-to-macOS path remapping.',
    ['booth']
  )

  // Add a second pending mobile request so we can demonstrate Decline with quick preset + Accept
  cloud.state.requests.push({
    id: 'req_frank_pending',
    singer_name: 'Frank',
    song_title: 'Obscure Bootleg Track',
    song_artist: 'Unknown Artist',
    status: 'pending',
    rank: 4,
    round: 1,
    singer_turn: 1,
    key_change: 0,
    created_at: '2026-12-26T20:03:00Z',
  })

  // 2. Attach live cloud show -> Stage TV displays Join QR (NEON42)
  await booth.page.getByRole('button', { name: 'Attach Show' }).click()
  await booth.page.getByRole('heading', { name: 'Saturday Night at Neon Lounge' }).waitFor()
  await booth.page.getByRole('tab', { name: /Requests \(2\)/ }).click()
  await stage.page.getByText('NEON42').waitFor()

  // Verify HC04: PAT never appears on Stage TV
  const stageText = await stage.page.textContent('body')
  assert.ok(!stageText.includes('mk_live_'), 'HC04: PAT must never appear on Stage TV')

  // Open Show Settings drawer to show live rotation/auto-accept/write-in policies
  await booth.page.getByRole('button', { name: 'Settings' }).click()
  await booth.page.getByLabel('Show rotation policy').selectOption('fair_priority')
  assert.equal(await booth.page.getByLabel('Max active songs per singer').inputValue(), '27')
  assert.equal(await booth.page.getByLabel('Auto-accept mobile requests').isChecked(), true)
  assert.equal(await booth.page.getByLabel('Allow write-ins').isChecked(), false)
  assert.equal(await booth.page.getByLabel('Allow key changes').isChecked(), false)
  cloud.state.events[0].max_active_per_singer = 8

  await runner.snap(
    'connected-attached-staging',
    'Connected Show Settings, Round Badges & Requests Triage with Decline Presets',
    'Alice (R1, +2 st) and Bob (R1, -1 st) load in cloud rotation order; Trent opens Show Settings (rotation policy, auto-accept, write-ins) while Charlie and Frank wait in Requests with 1-tap Decline presets.',
    ['booth', 'stage']
  )

  await booth.page.getByRole('button', { name: 'Save Show Policies' }).click()
  await booth.page.getByRole('form', { name: 'Show Queue Settings' }).waitFor({ state: 'hidden' })
  assert.deepEqual(cloud.state.lastPolicyPatch, { rotation_mode: 'fair_priority' })
  assert.equal(cloud.state.events[0].max_active_per_singer, 8)
  const snapshot = await runner.invokeBridge('get_booth_snapshot')
  assert.equal(snapshot.active_show.queue_version, cloud.state.queueVersion)
  assert.equal(snapshot.active_queue.find((item) => item.singer_name === 'Alice').local_rank, 101)

  await booth.page.getByRole('button', { name: 'Settings' }).click()
  await booth.page.getByLabel('Max active songs per singer').fill('0')
  await booth.page.getByRole('button', { name: 'Save Show Policies' }).click()
  await booth.page.getByRole('form', { name: 'Show Queue Settings' }).waitFor({ state: 'hidden' })
  assert.deepEqual(cloud.state.lastPolicyPatch, { max_active_per_singer: 0 })

  // 3. Decline Frank with 1-tap preset ("Don't have track"), then Accept Charlie
  const frankReq = booth.page.locator('#panel-requests .queue-card').filter({ hasText: 'Frank' })
  await frankReq.getByRole('button', { name: "Don't have track" }).click()
  await frankReq.getByRole('button', { name: 'Decline' }).click()
  await frankReq.waitFor({ state: 'detached' })

  const charlieReq = booth.page.locator('#panel-requests .queue-card').filter({ hasText: 'Charlie' })
  await charlieReq.getByRole('button', { name: 'Accept' }).click()
  await booth.page.locator('.queue-card').filter({ hasText: 'Charlie' }).waitFor()

  // 4. Trigger 409 queue_version_conflict on reorder and resolve via 1-click banner
  cloud.state.forceConflictOnNextReorder = true
  const bobCard = booth.page.locator('.queue-card').filter({ hasText: 'Bob' })
  await bobCard.getByRole('button', { name: /More actions for Bob/ }).click()
  await bobCard.getByRole('button', { name: 'Move Bob up' }).click()
  await runner.invokeBridge('__sync_now')
  await booth.page.getByText(/Queue version conflict/).waitFor()

  await runner.snap(
    'conflict-banner',
    'Bounded 409 Queue Version Conflict Banner',
    'A concurrent cloud edit bumps queue_version; Hoster pauses the conflicting reorder and presents Adopt Cloud Order vs Keep Local Order without clobbering.',
    ['booth', 'stage'],
    { allowAlerts: true }
  )

  await booth.page.getByRole('button', { name: 'Keep Local Order' }).click()
  await booth.page.getByText(/Queue version conflict/).waitFor({ state: 'detached' })

  // 5. External video_url handoff on Charlie's card (US09)
  const charlieCard = booth.page.locator('.queue-card').filter({ hasText: 'Charlie' })
  await charlieCard.getByRole('button', { name: 'Ext Video' }).click()
  await stage.page.getByText('NOW PERFORMING').waitFor()

  await runner.snap(
    'external-video-handoff',
    'External Video Handoff Ducks BG Music & Holds Up Next',
    'Launching Charlie’s external video_url ducks BG Music, marks Charlie ON STAGE, and switches Stage TV cleanly until Trent clicks Complete & BG Music.',
    ['booth', 'stage']
  )

  await charlieCard.getByRole('button', { name: 'Complete & BG Music' }).click()
  await stage.page.getByText('ON STAGE').waitFor()
}
