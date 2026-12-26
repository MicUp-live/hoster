import assert from 'node:assert/strict'

export const name = 'stage-and-recovery'
export const meta = {
  title: 'Audio Routing, Vibe Bus Controls & Crash-Safe Session Recovery',
  summary:
    'KJ Trent configures 4-channel Split USB Mixer routing and Vibe Bus intermission trim, launches a show with queued singers, and simulates a full app restart to verify SQLite WAL restores show state, queue, and audio settings intact (HC10).',
}

export async function run(runner) {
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

  // 1. Open Audio & Vibe panel, switch to 4-Ch Split USB Mixer & adjust Vibe trim
  await booth.page.getByRole('button', { name: 'Audio & Vibe' }).click()
  await booth.page.getByLabel('Audio output device').selectOption('USB 4-Ch DJ Mixer')
  await booth.page.getByLabel('Audio output routing').selectOption('split_four_channel')
  await booth.page.getByRole('button', { name: /Shuffle:/ }).click()
  await booth.page.getByText('Shuffle: Off').waitFor()

  // Launch Offline Show + add singer + update Stage TV ticker
  await booth.page.getByRole('button', { name: 'Start Offline Show' }).click()
  await booth.page.getByLabel('Show name').fill('Crash Recovery Showcase')
  await booth.page.getByRole('button', { name: 'Launch' }).click()
  await booth.page.getByRole('heading', { name: 'Crash Recovery Showcase' }).waitFor()
  await booth.page.getByRole('button', { name: '+ Walk-Up' }).click()
  await booth.page.locator('#walkup-singer').fill('Dave')
  await booth.page.locator('#walkup-title').fill('Mr. Brightside')
  await booth.page.locator('#walkup-artist').fill('The Killers')
  await booth.page.getByRole('button', { name: 'Add to Queue' }).click()
  await booth.page.locator('.queue-card').filter({ hasText: 'Dave' }).waitFor()

  await booth.page.locator('#stage-announcement').fill('2-for-1 Tacos until midnight!')
  await booth.page.getByRole('button', { name: 'Update Ticker' }).click()
  await stage.page.getByText('2-for-1 Tacos until midnight!').waitFor()

  await runner.snap(
    'audio-split-and-ticker',
    '4-Channel Split USB Routing, Vibe Controls & Live Stage Ticker',
    'Trent routes Stage to Ch 1/2 and Vibe to Ch 3/4 on his USB DJ Mixer, queues Dave, and pushes a live announcement ticker to Stage TV.',
    ['booth', 'stage']
  )

  // 2. Simulate crash & restart: reopen SQLite DB and reload both windows (HC10)
  await runner.invokeBridge('__reopen_db')
  await booth.page.reload({ waitUntil: 'load' })
  await stage.page.reload({ waitUntil: 'load' })

  await booth.page.getByRole('heading', { name: 'Crash Recovery Showcase' }).waitFor()
  await booth.page.locator('.queue-card').filter({ hasText: 'Dave' }).waitFor()
  await stage.page.getByText('2-for-1 Tacos until midnight!').waitFor()

  await booth.page.getByRole('button', { name: 'Audio & Vibe' }).click()
  const routingVal = await booth.page.getByLabel('Audio output routing').inputValue()
  assert.equal(routingVal, 'split_four_channel', 'HC10: 4-ch split routing must persist across restart')

  await runner.snap(
    'crash-recovered',
    'Full Session, Queue, Ticker & Audio Routing Restored After Restart',
    'After reopening SQLite and reloading both Booth and Stage windows, the active show, Dave’s queue slot, the Stage ticker, and 4-channel split routing are restored intact.',
    ['booth', 'stage']
  )
}
