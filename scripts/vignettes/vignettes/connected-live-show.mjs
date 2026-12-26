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

  // 2. Attach live cloud show -> Stage TV displays Join QR (NEON42)
  await booth.page.getByRole('button', { name: 'Attach Show' }).click()
  await booth.page.getByRole('heading', { name: 'Saturday Night at Neon Lounge' }).waitFor()
  await booth.page.getByRole('tab', { name: /Requests \(1\)/ }).click()
  await stage.page.getByText('NEON42').waitFor()

  // Verify HC04: PAT never appears on Stage TV
  const stageText = await stage.page.textContent('body')
  assert.ok(!stageText.includes('mk_live_'), 'HC04: PAT must never appear on Stage TV')

  await runner.snap(
    'connected-attached-staging',
    'Connected Show Live with Staging Inbox & Stage TV Join QR',
    'Alice (+2 st) and Bob (-1 st) load in cloud rotation order while Charlie waits in the Staging Inbox; Stage TV renders the live Join QR for NEON42.',
    ['booth', 'stage']
  )

  // 3. Accept Charlie from Staging Inbox
  await booth.page.getByRole('button', { name: 'Accept' }).click()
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
  await charlieCard.getByRole('button', { name: 'External Video' }).click()
  await stage.page.getByText('NOW PERFORMING').waitFor()

  await runner.snap(
    'external-video-handoff',
    'External Video Handoff Ducks Vibe Bus & Holds Up Next',
    'Launching Charlie’s external video_url ducks Vibe Bus, marks Charlie ON STAGE, and switches Stage TV cleanly until Trent clicks Complete & Vibe.',
    ['booth', 'stage']
  )

  await charlieCard.getByRole('button', { name: 'Complete & BG Music' }).click()
  await stage.page.getByText('ON STAGE').waitFor()
}
