import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'

export const name = 'show-night'
export const meta = {
  title: 'Show Night: OBS Studio Mode Booth, PFL Preview, Duck Music & Live Turn Handoff',
  summary:
    'KJ Trent runs a realistic Friday bar shift in OBS Studio Mode: routing Stage + BG Music to the USB Mixer and Preview (PFL) to laptop headphones, auditioning Toto — Africa at -2 st / 0.95x before queuing Devon, accepting Charlie’s mobile QR request, prepping #4 Devon in Preview (-3 st) with the NOT NEXT warning, ducking BG Music for announcements, restarting on a missed cue, and previewing Devon on headphones while Alice performs live.',
}

export async function run(runner, { tmpDir, cloud }) {
  const libDir = path.join(tmpDir, 'show-night-drive')
  fs.mkdirSync(libDir, { recursive: true })
  fs.writeFileSync(path.join(libDir, 'SC8100-01 - Toto - Africa.zip'), 'stub-zip')
  fs.writeFileSync(path.join(libDir, 'ZM2042-09 - Toto - Africa.zip'), 'stub-zip')
  fs.writeFileSync(path.join(libDir, 'SC9011-04 - Amy Winehouse - Valerie.zip'), 'stub-zip')
  fs.writeFileSync(path.join(libDir, 'CB5001-02 - Journey - Dont Stop Believin.zip'), 'stub-zip')

  const booth = await runner.addActor('booth', {
    label: 'KJ Trent · Studio Mode Booth (1440×900)',
    role: 'booth',
    pagePath: '/booth.html',
  })
  const stage = await runner.addActor('stage', {
    label: 'Venue Stage TV (1280×720)',
    role: 'stage',
    pagePath: '/stage.html',
  })

  // 1. Doors Open: route Stage+BG -> USB Mixer, Preview -> Laptop Headphones, scan library, start show
  await booth.page.getByLabel('Stage audio output device').selectOption('USB 4-Ch DJ Mixer')
  await booth.page.getByLabel('Preview audio output device').selectOption('Laptop Headphones (Built-in)')
  await booth.page.getByLabel('Stage display monitor').selectOption('HDMI-1:1920x1080')

  await booth.page.getByRole('button', { name: 'Roots & Brands' }).click()
  await booth.page.locator('#library-root-path').fill(libDir)
  await booth.page.getByRole('button', { name: 'Scan', exact: true }).click()
  await booth.page.getByText('4 tracks').waitFor()
  await booth.page.getByRole('button', { name: 'Back to Search' }).click()

  // Connect micup.live & attach live show so Join QR + Requests tab are live
  await booth.page.getByRole('button', { name: 'micup.live' }).click()
  await booth.page.locator('#pat-token-input').fill('mk_live_show_night_pat')
  await booth.page.getByRole('button', { name: 'Save PAT' }).click()
  await booth.page.getByText(/PAT verified/).waitFor()
  await booth.page.getByRole('button', { name: 'Attach Show' }).click()
  await booth.page.getByRole('heading', { name: 'Saturday Night at Neon Lounge' }).waitFor()

  await booth.page.locator('#stage-announcement').fill('2-for-1 Wells til 10pm · Scan QR to sing!')
  await booth.page.getByRole('button', { name: 'Update Ticker' }).click()
  await stage.page.getByText('NEON42').waitFor()

  await runner.snap(
    'doors-open',
    'Doors Open: Per-Deck Audio Routing, BG Music & Live Join QR',
    'Stage + BG Music route to the USB Mixer while Preview (PFL) routes to Laptop Headphones; Stage TV displays the Intermission rotation and NEON42 Join QR.',
    ['booth', 'stage']
  )

  // 2. First Rush: Audition Toto — Africa on Preview (PFL) Deck, dial -2 st / 0.95x, queue Devon
  await booth.page.locator('#library-search-input').fill('africa')
  await booth.page.getByRole('button', { name: 'Preview', exact: true }).first().click()
  const previewDeck = booth.page.getByLabel('Preview PFL Deck')
  await previewDeck.getByText(/Africa/).first().waitFor()
  await previewDeck.getByRole('button', { name: 'Preview key down' }).click()
  await previewDeck.getByRole('button', { name: 'Preview key down' }).click()
  await previewDeck.getByRole('button', { name: 'Preview slower tempo' }).click()
  await previewDeck.getByText('0.95x').waitFor()

  await runner.snap(
    'pfl-audition',
    'Auditioning on Preview (PFL) Deck with Per-Song Key & Tempo',
    'Trent auditions Toto — Africa on laptop headphones, dials in -2 st and 0.95x without touching BG Music or Stage TV, then clicks + Queue.',
    ['booth', 'stage']
  )

  await previewDeck.getByRole('button', { name: '+ Queue' }).click()
  await booth.page.locator('#walkup-singer').fill('Devon')
  await booth.page.getByRole('button', { name: 'Add Walk-Up to Queue' }).click()
  await booth.page.locator('.queue-card').filter({ hasText: 'Devon' }).getByText('0.95x').waitFor()

  // Triage Charlie from bottom-right Requests tab, then link a local track
  await booth.page.getByRole('tab', { name: /Requests \(1\)/ }).click()
  await booth.page.getByRole('button', { name: 'Accept' }).click()
  const charlieCard = booth.page.locator('.queue-card').filter({ hasText: 'Charlie' })
  await charlieCard.waitFor()

  await runner.snap(
    'requests-and-queue',
    'Walk-Up Queued with -2 st / 0.95x & Mobile Request Accepted',
    'Devon enters the queue carrying his exact Preview key/tempo settings, and Charlie’s mobile QR request is accepted from the Requests tab.',
    ['booth', 'stage']
  )

  // 3. Prep #4 Devon in Preview while Stage is Idle -> Bridge warns "⚠ NOT NEXT (#4 Devon)" & auto-saves tweaks
  const bridge = booth.page.getByLabel('Stage Transition Bridge')
  const devonCard = booth.page.locator('.queue-card').filter({ hasText: 'Devon' })
  await devonCard.getByRole('button', { name: 'Preview', exact: true }).click()
  await bridge.getByText(/NOT NEXT \(#4 Devon\)/).waitFor()
  await previewDeck.getByRole('button', { name: 'Preview key down' }).click()
  await devonCard.getByText('Key -3').waitFor()

  await runner.snap(
    'prep-not-next-warning',
    'Prepping #4 in Preview Auto-Saves DSP & Warns "Not Next" on Stage Bridge',
    'Loading #4 Devon into Preview auto-saves his key tweak (-3 st) straight onto his queue card while the Stage Bridge clearly warns ⚠ NOT NEXT (#4 Devon).',
    ['booth', 'stage']
  )

  // Return Devon to queue -> Bridge cleanly reverts to normal Call → Stage for #1 Alice
  await previewDeck.getByRole('button', { name: 'Return to Queue' }).click()
  await bridge.getByRole('button', { name: /Call → Stage/ }).click()
  await stage.page.getByText('UP NEXT ON STAGE').waitFor()
  await bridge.getByRole('button', { name: /Duck Music/ }).click()
  await bridge.getByText('Duck Music: ON').waitFor()

  await runner.snap(
    'call-and-duck',
    'Call-to-Stage Bumper & Duck Music (-18 dB) for Announcement',
    'After returning #4 Devon to the queue, Trent calls #1 Alice to stage and ducks BG Music by -18 dB to announce her over the hardware mixer.',
    ['booth', 'stage']
  )

  await bridge.getByRole('button', { name: /Duck Music: ON/ }).click()
  await bridge.getByRole('button', { name: /Start Singer/ }).click()
  await stage.page.locator('.stage-lrc-box').waitFor()

  // Mid-song: restart 0:00 on Stage Deck while auditioning Devon on Preview Deck
  const stageDeck = booth.page.getByLabel('Stage Live Deck')
  await stageDeck.getByRole('button', { name: '↺ 0:00' }).click()
  await devonCard.getByRole('button', { name: 'Preview', exact: true }).click()
  await previewDeck.getByText(/Africa/).first().waitFor()

  await runner.snap(
    'live-and-pfl-multitask',
    'Live Stage Performance While Cueing Next Singer on Headphones',
    'Alice performs live on the right Stage Deck (mirrored in the booth) while Trent checks Devon’s -3 st / 0.95x track on the left Preview Deck with zero bleed.',
    ['booth', 'stage']
  )

  // 4. Finish Turn -> Alice moves to History, BG Music swells back, Bob moves to #1
  await bridge.getByRole('button', { name: /Finish Turn/ }).click()
  await stage.page.getByText('ON STAGE').waitFor()
  assert.ok(cloud.state.events.length >= 1)

  await runner.snap(
    'turn-complete',
    'Turn Completed: History Logged & BG Music Swells Back In',
    'Completing Alice logs her turn to History, swells BG Music back up on Stage Out, returns Stage TV to Idle + QR, and advances the next singer to #1.',
    ['booth', 'stage']
  )
}
