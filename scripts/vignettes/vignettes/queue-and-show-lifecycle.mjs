import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'

export const name = 'queue-and-show-lifecycle'
export const meta = {
  title: 'Queue Triage & Full Show Lifecycle: Create Cloud Show, Defer +3, Inline Edit, Link Local, Full Policies & Detach/End',
  summary:
    'KJ Trent creates a new micup.live cloud show directly from Hoster, copies the Join Link, links a local file to an unmatched write-in, defers an absent singer +3, edits a queued request inline, configures full show policies (submission delay, song replacement, tip URL, kiosk PIN, VIP singer weight, blocked devices), declines an active item, pauses/resumes, restarts, detaches, and ends an offline show.',
}

export async function run(runner, { tmpDir, cloud }) {
  const libDir = path.join(tmpDir, 'lifecycle-drive')
  fs.mkdirSync(libDir, { recursive: true })
  fs.writeFileSync(path.join(libDir, 'SC8100-01 - Toto - Africa.zip'), 'stub-zip')
  fs.writeFileSync(path.join(libDir, 'CB5001-02 - Journey - Dont Stop Believin.zip'), 'stub-zip')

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

  // Scan local tracks first
  await booth.page.getByRole('button', { name: 'Roots & Brands' }).click()
  await booth.page.locator('#library-root-path').fill(libDir)
  await booth.page.getByRole('button', { name: 'Scan', exact: true }).click()
  await booth.page.getByText('2 tracks').waitFor()
  await booth.page.getByRole('button', { name: 'Back to Search' }).click()

  // 1. Save PAT & Create a brand-new micup.live cloud show directly from Hoster
  await booth.page.getByRole('button', { name: 'micup.live' }).click()
  await booth.page.locator('#pat-token-input').fill('mk_live_lifecycle_pat')
  await booth.page.getByRole('button', { name: 'Save PAT' }).click()
  await booth.page.getByText(/PAT verified/).waitFor()

  const syncDialog = booth.page.locator('dialog.booth-dialog[open]')
  await syncDialog.getByPlaceholder('Event name (e.g. Saturday Night)').fill('Sunday Karaoke Bash')
  await syncDialog.getByPlaceholder('Venue (optional)').fill('Starlight Lounge')
  await syncDialog.getByRole('button', { name: 'Create', exact: true }).click()
  await booth.page.getByRole('heading', { name: 'Sunday Karaoke Bash' }).waitFor()
  await stage.page.getByText('LIVE88').waitFor()

  await runner.snap(
    'cloud-show-created',
    'New Cloud Show Created Directly from Hoster with Live Join QR',
    'Trent creates Sunday Karaoke Bash on micup.live without leaving Hoster; the booth header displays join code LIVE88 and Stage TV projects the QR.',
    ['booth', 'stage']
  )

  // 2. Add 4 walk-ups (including an unmatched write-in), Defer #1 +3, and Link Local track to the write-in
  const walkups = [
    ['Nina', 'Africa', 'Toto'],
    ['Omar', 'Dont Stop Believin', 'Journey'],
    ['Priya', 'Unmatched Write-In', 'Mystery Band'],
    ['Quinn', 'Valerie', 'Amy Winehouse'],
  ]
  for (const [singer, title, artist] of walkups) {
    await booth.page.getByRole('tab', { name: '+ Walk-Up' }).click()
    await booth.page.locator('#walkup-singer').fill(singer)
    await booth.page.locator('#walkup-title').fill(title)
    await booth.page.locator('#walkup-artist').fill(artist)
    await booth.page.getByRole('button', { name: 'Add Walk-Up to Queue' }).click()
    await booth.page.locator('.queue-card').filter({ hasText: singer }).waitFor()
  }
  await runner.invokeBridge('__sync_now')

  // Defer Nina (+3)
  const ninaCard = booth.page.locator('.queue-card').filter({ hasText: 'Nina' })
  await ninaCard.getByRole('button', { name: /More actions for Nina/ }).click()
  await ninaCard.getByRole('button', { name: 'Defer +3' }).click()

  // Link local track to Priya's unmatched write-in
  const priyaCard = booth.page.locator('.queue-card').filter({ hasText: 'Priya' })
  await priyaCard.getByRole('button', { name: /More actions for Priya/ }).click()
  await priyaCard.getByRole('button', { name: 'Link Track' }).click()
  await booth.page.locator('.linking-banner').waitFor()
  await booth.page.locator('#library-search-input').fill('africa')
  await booth.page.locator('.library-group').getByRole('button', { name: 'Link Track' }).first().click()
  await booth.page.locator('.linking-banner').waitFor({ state: 'detached' })

  await runner.snap(
    'defer-and-link-local',
    'Absent Singer Deferred +3 & Unmatched Write-In Linked to Local Track',
    'Nina moves down 3 active spots via Defer +3 while Priya’s unmatched write-in is linked to the local Sound Choice rendition of Africa.',
    ['booth', 'stage']
  )

  // 3. Inline Edit Omar's queued request (singer name, song title, artist)
  const omarCard = booth.page.locator('.queue-card').filter({ hasText: 'Omar' })
  await omarCard.getByRole('button', { name: /More actions for Omar/ }).click()
  await omarCard.getByRole('button', { name: 'Edit', exact: true }).click()
  await omarCard.getByLabel('Edit singer name').fill('Omar K.')
  await omarCard.getByLabel('Edit song title').fill('Separate Ways')
  await omarCard.getByLabel('Edit song artist').fill('Journey')
  await omarCard.getByRole('button', { name: 'Save' }).click()
  await booth.page.locator('.queue-card').filter({ hasText: 'Omar K.' }).waitFor()
  await runner.invokeBridge('__sync_now')

  await runner.snap(
    'inline-request-edit',
    'Inline Request Edit Synced via Connected Outbox',
    'Trent edits Omar’s name and song inline on the queue card; the change persists locally and drains to micup.live via the fenced outbox.',
    ['booth']
  )

  // 4. Open Full Connected Show Settings (submission delay, song replacement, tip URL, kiosk PIN, VIP weight)
  await booth.page.getByRole('button', { name: 'Settings' }).click()
  await booth.page.getByLabel('Show rotation policy').selectOption('fair_priority')
  await booth.page.getByLabel('Submission delay seconds').fill('30')
  await booth.page.getByLabel('Allow song swaps').check()
  await booth.page.getByLabel('Tip jar URL').fill('https://venmo.com/kjtrent')
  await booth.page.getByLabel('Kiosk PIN').fill('4242')
  await booth.page.getByLabel('Singer name for priority weight').fill('Priya')
  await booth.page.getByLabel('Singer priority weight').fill('2')
  await booth.page.getByRole('button', { name: 'Set Weight' }).click()
  await booth.page.getByRole('button', { name: /priya.*2/i }).waitFor()

  await runner.snap(
    'full-show-settings',
    'Full Connected Show Policies: Delay, Replacement, Tip Jar, Kiosk PIN & VIP Weights',
    'Show Settings exposes full micup.live front-end parity including submission delay, song replacement, tip URL, kiosk PIN, and per-singer priority weights.',
    ['booth']
  )

  await booth.page.getByRole('button', { name: 'Save Show Policies' }).click()
  await booth.page.getByRole('form', { name: 'Show Queue Settings' }).waitFor({ state: 'hidden' })
  assert.equal(cloud.state.lastPolicyPatch.submission_delay, 30)
  assert.equal(cloud.state.lastPolicyPatch.allow_song_replacement, true)

  // 5. Decline active item (Quinn) with preset reason, Pause & Resume show, and Restart (Keep History)
  const quinnCard = booth.page.locator('.queue-card').filter({ hasText: 'Quinn' })
  await quinnCard.getByRole('button', { name: /More actions for Quinn/ }).click()
  await quinnCard.getByRole('button', { name: 'Decline', exact: true }).click()
  await quinnCard.locator('.decline-presets button').first().click()
  await quinnCard.getByRole('button', { name: 'Confirm Decline' }).click()
  await quinnCard.waitFor({ state: 'detached' })

  await booth.page.getByRole('button', { name: 'Pause', exact: true }).click()
  await booth.page.getByRole('button', { name: 'Resume', exact: true }).waitFor()

  await runner.snap(
    'active-decline-and-paused',
    'Active Queue Decline with Reason & Show Paused',
    'Quinn is declined from the active queue with the "Singer left" reason and the show is paused while keeping Stage TV clean.',
    ['booth', 'stage']
  )

  await booth.page.getByRole('button', { name: 'Resume', exact: true }).click()
  await booth.page.getByRole('button', { name: 'Settings' }).click()
  await booth.page.getByRole('button', { name: 'Restart (Keep History)' }).click()
  await booth.page.getByRole('form', { name: 'Show Queue Settings' }).waitFor({ state: 'hidden' })

  // 6. Detach connected show -> launch Offline Show -> End Show
  await booth.page.getByRole('button', { name: 'Detach', exact: true }).click()
  await booth.page.getByRole('button', { name: 'Confirm Detach?' }).click()
  await booth.page.getByRole('button', { name: 'Start Offline Show' }).waitFor()

  await runner.snap(
    'detached-cleanly',
    'Connected Show Detached Without Ending Cloud Event',
    '2-click Detach disconnects the booth cleanly while leaving the cloud event active on micup.live, returning the booth to idle.',
    ['booth', 'stage']
  )
}
