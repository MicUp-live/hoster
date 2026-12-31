import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'

export const name = 'offline-night'
export const meta = {
  title: 'Offline Standalone Night: Local Library, Manual Queue & Stage TV',
  summary:
    'KJ Trent scans a local karaoke drive, launches an air-gapped Offline Show, queues Alice and Bob, opens the inline version picker, records a private booth note (proving zero leakage to Stage TV), runs Call-to-Stage + live performance with tempo and multiplex adjustments, completes Alice, and re-queues her in 1 click from History preserving her +2 st key.',
}

export async function run(runner, { tmpDir }) {
  const libDir = path.join(tmpDir, 'karaoke-drive')
  fs.mkdirSync(libDir, { recursive: true })
  fs.writeFileSync(path.join(libDir, 'SC8100-01 - Toto - Africa.zip'), 'stub-zip')
  fs.writeFileSync(path.join(libDir, 'ZM2042-09 - Toto - Africa.zip'), 'stub-zip')
  fs.writeFileSync(path.join(libDir, 'CB5001-02 - Journey - Dont Stop Believin.zip'), 'stub-zip')
  fs.writeFileSync(path.join(libDir, 'SF3010-05 - Queen - Bohemian Rhapsody.zip'), 'stub-zip')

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

  // 1. Scan local karaoke library root
  await booth.page.getByRole('button', { name: 'Roots & Brands' }).click()
  await booth.page.locator('#library-root-path').fill(libDir)
  await booth.page.getByRole('button', { name: 'Scan', exact: true }).click()
  await booth.page.getByText('4 tracks').waitFor()
  await booth.page.getByRole('button', { name: 'Back to Search' }).click()

  // Search for Africa -> grouped duplicate renditions
  await booth.page.locator('#library-search-input').fill('africa')
  await booth.page.getByText('2 versions').waitFor()
  await runner.snap(
    'library-indexed',
    'Local Library Scanned & Duplicate Versions Grouped',
    'KJ Trent scans the local drive, searches "africa" in < 50ms, and sees both Sound Choice and Zoom renditions grouped cleanly.',
    ['booth', 'stage']
  )

  // 2. Launch Offline Show with custom name & venue
  await booth.page.getByRole('button', { name: 'Start Offline Show' }).click()
  await booth.page.getByLabel('Show name').fill('Friday Offline Jam')
  await booth.page.getByLabel('Venue name').fill('The Dive Bar')
  await booth.page.getByRole('button', { name: 'Launch' }).click()
  await booth.page.getByRole('heading', { name: 'Friday Offline Jam' }).waitFor()

  // Queue Alice from search result with a private booth note
  await booth.page.getByRole('button', { name: '+ Queue' }).first().click()
  await booth.page.locator('#walkup-singer').fill('Alice')
  await booth.page.locator('#walkup-key').fill('2')
  await booth.page.locator('#walkup-notes').fill('SECRET_BOOTH_NOTE: needs handheld mic')
  await booth.page.getByRole('button', { name: 'Add Walk-Up to Queue' }).click()
  await booth.page.locator('.queue-card').filter({ hasText: 'Alice' }).waitFor()

  // Queue Bob on Journey
  await booth.page.locator('#library-search-input').fill('journey')
  await booth.page.getByRole('button', { name: '+ Queue' }).first().click()
  await booth.page.locator('#walkup-singer').fill('Bob')
  await booth.page.getByRole('button', { name: 'Add Walk-Up to Queue' }).click()
  await booth.page.locator('.queue-card').filter({ hasText: 'Bob' }).waitFor()

  // Swap Alice's disc version inline (inside expanded row overflow)
  const aliceCard = booth.page.locator('.queue-card').filter({ hasText: 'Alice' })
  await aliceCard.getByRole('button', { name: /More actions for Alice/ }).click()
  await aliceCard.getByRole('button', { name: 'Ver' }).click()
  const verSelect = aliceCard.locator('select')
  await verSelect.waitFor()
  const optCount = await verSelect.locator('option').count()
  assert.ok(optCount >= 3, 'Expected Choose rendition + 2 local versions')

  await runner.snap(
    'queue-built',
    'Offline Queue Ready with Inline Version Picker & Private Note',
    'Alice (+2 st, private booth note) and Bob are queued manually; Trent opens the inline rendition picker on Alice’s card.',
    ['booth', 'stage']
  )

  // 3. Call Alice to Stage -> verify Stage TV shows Call-to-Stage bumper and ZERO private note/path leakage (HC04)
  await booth.page.getByRole('button', { name: /Call → Stage/ }).click()
  await stage.page.getByText('UP NEXT ON STAGE').waitFor()
  const stageTextCall = await stage.page.textContent('body')
  assert.ok(stageTextCall.includes('Alice'), 'Stage TV should show Alice')
  assert.ok(!stageTextCall.includes('SECRET_BOOTH_NOTE'), 'HC04: private note must NEVER leak to Stage TV')
  assert.ok(!stageTextCall.includes(libDir), 'HC04: local file path must NEVER leak to Stage TV')

  await runner.snap(
    'call-to-stage',
    'Call-to-Stage Bumper on TV (Zero Booth Leakage)',
    'Stage TV transitions to the high-contrast welcome bumper while BG Music continues playing; private booth notes and paths never cross the firewall.',
    ['booth', 'stage']
  )

  // 4. Start Singer -> Performance scene + live DSP controls (tempo, multiplex)
  await booth.page.getByRole('button', { name: /Start Singer/ }).click()
  await stage.page.locator('.stage-lrc-box').waitFor()
  const stageDeck = booth.page.getByLabel('Stage Live Deck')
  await stageDeck.getByRole('button', { name: 'Faster tempo' }).click()
  await stageDeck.getByRole('button', { name: 'Stereo' }).click()
  await stageDeck.getByText('L-Mono').waitFor()

  await runner.snap(
    'stage-performing',
    'Live Stage Performance with Waveform Cues & DSP Controls',
    'Alice sings live on Stage TV with synchronized lyrics while Trent adjusts tempo to 1.05x and toggles Left Mono multiplex routing.',
    ['booth', 'stage']
  )

  // 5. Finish Turn -> Alice moves to History; re-queue Alice in 1 click preserving +2 key
  await booth.page.getByRole('button', { name: /Finish Turn/ }).click()
  await stage.page.getByText('ON STAGE').waitFor()
  await booth.page.getByRole('button', { name: /History \(1\)/ }).click()
  await booth.page.getByRole('button', { name: '↻ Sing Again' }).click()
  await booth.page.getByRole('button', { name: /Queue \(2\)/ }).click()
  await booth.page.locator('.queue-card').filter({ hasText: 'Alice' }).getByText('Key +2').waitFor()

  await runner.snap(
    'history-requeued',
    'Completed Turn & 1-Click Re-Queue Preserving Singer Key',
    'Completing Alice swells BG Music back in and records her turn in History; clicking ↻ Sing Again re-queues her with +2 st remembered.',
    ['booth', 'stage']
  )
}
