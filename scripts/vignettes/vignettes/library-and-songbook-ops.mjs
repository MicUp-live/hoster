import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'

export const name = 'library-and-songbook-ops'
export const meta = {
  title: 'Library & Songbook Operations: Brand Ranking, Per-Song Visibility, PAT Errors & Cloud Upload',
  summary:
    'KJ Trent manages two karaoke library roots, sets brand preference ranking (Zoom over Sound Choice), hides and unhides an individual song via the Show Hidden filter, sees actionable 401 PAT rejection feedback before saving a valid token, links and uploads the local library to micup.live (with Prune Missing), and cleanly detaches/clears the PAT.',
}

export async function run(runner, { tmpDir, cloud }) {
  const mainDir = path.join(tmpDir, 'primary-drive')
  const extraDir = path.join(tmpDir, 'temp-usb')
  fs.mkdirSync(mainDir, { recursive: true })
  fs.mkdirSync(extraDir, { recursive: true })
  fs.writeFileSync(path.join(mainDir, 'SC8100-01 - Toto - Africa.zip'), 'stub-zip')
  fs.writeFileSync(path.join(mainDir, 'ZM2042-09 - Toto - Africa.zip'), 'stub-zip')
  fs.writeFileSync(path.join(mainDir, 'CB5001-02 - Journey - Dont Stop Believin.zip'), 'stub-zip')
  fs.writeFileSync(path.join(extraDir, 'SF3010-05 - Queen - Bohemian Rhapsody.zip'), 'stub-zip')

  const booth = await runner.addActor('booth', {
    label: 'KJ Trent · Booth Console (1440×900)',
    role: 'booth',
    pagePath: '/booth.html',
  })

  // 1. Scan two library roots, set preferred brand ranking (Zoom > Sound Choice), remove temp root
  await booth.page.getByRole('button', { name: 'Roots & Brands' }).click()
  await booth.page.locator('#library-root-path').fill(mainDir)
  await booth.page.getByRole('button', { name: 'Scan', exact: true }).click()
  await booth.page.getByText('3 tracks').waitFor()

  await booth.page.locator('#library-root-path').fill(extraDir)
  await booth.page.getByRole('button', { name: 'Scan', exact: true }).click()
  await booth.page.locator('.root-item').filter({ hasText: 'temp-usb' }).waitFor()

  await booth.page.locator('#brand-preferences-input').fill('Zoom, Sound Choice')
  await booth.page.getByRole('button', { name: 'Save Order' }).click()

  await runner.snap(
    'roots-and-brand-ranking',
    'Multi-Root Library Management & Brand Preference Ranking',
    'Trent indexes two local karaoke roots and sets Zoom ahead of Sound Choice so preferred renditions automatically float to the top of search groups.',
    ['booth']
  )

  // Remove the temporary USB root (2-click confirm), then return to search
  const tempRootRow = booth.page.locator('.root-item').filter({ hasText: 'temp-usb' })
  await tempRootRow.getByRole('button', { name: 'Remove' }).click()
  await tempRootRow.getByRole('button', { name: /Confirm/i }).click()
  await tempRootRow.waitFor({ state: 'detached' })
  await booth.page.getByRole('button', { name: 'Back to Search' }).click()

  // 2. Per-song visibility: Hide Journey, verify it leaves default search, toggle Show Hidden, then unhide
  await booth.page.locator('#library-search-input').fill('journey')
  const journeyRow = booth.page.locator('.library-group').filter({ hasText: 'Dont Stop Believin' }).first()
  await journeyRow.waitFor()
  await journeyRow.getByRole('button', { name: 'Hide', exact: true }).click()
  await journeyRow.waitFor({ state: 'detached' })

  await booth.page.getByRole('button', { name: 'Show Hidden' }).click()
  await booth.page.getByRole('button', { name: 'Hidden: Shown' }).waitFor()
  const hiddenRow = booth.page.locator('.library-group').filter({ hasText: 'Dont Stop Believin' }).first()
  await hiddenRow.getByText('HIDDEN').waitFor()

  await runner.snap(
    'per-song-visibility',
    'Per-Song Visibility: Hide Track & Inspect via Show Hidden Filter',
    'Hiding Journey — Dont Stop Believin removes it from default search and public songbook sync; toggling Show Hidden reveals the Hidden badge and 1-click Show restore.',
    ['booth']
  )

  // 3. PAT validation error (401) -> then save valid PAT
  cloud.state.rejectPatStatus = 401
  await booth.page.getByRole('button', { name: 'micup.live' }).click()
  await booth.page.locator('#pat-token-input').fill('mk_live_expired_demo_token')
  await booth.page.getByRole('button', { name: 'Save PAT' }).click()
  await booth.page.getByText(/PAT rejected \(401\)/).waitFor()

  await runner.snap(
    'pat-401-feedback',
    'Actionable 401 PAT Rejection Feedback',
    'Pasting an expired or revoked mk_live_ token surfaces clear 401 remediation guidance without crashing or leaking the token.',
    ['booth'],
    { allowAlerts: true }
  )

  cloud.state.rejectPatStatus = null
  await booth.page.locator('#pat-token-input').fill('mk_live_valid_songbook_token')
  await booth.page.getByRole('button', { name: 'Save PAT' }).click()
  await booth.page.getByText(/PAT verified/).waitFor()

  // 4. Link songbook + Upload local catalog with Prune Missing checked
  const syncDialog = booth.page.locator('dialog.booth-dialog[open]')
  await syncDialog.getByRole('button', { name: 'Link to Library' }).click()
  await syncDialog.getByText(/Linked local library/).waitFor()
  await syncDialog.getByLabel(/Prune missing/).check()
  await syncDialog.getByRole('button', { name: 'Sync Catalog' }).click()
  await syncDialog.getByText(/Catalog sync complete/).waitFor()
  assert.ok(cloud.state.lastUploadPayload, 'Expected presigned S3 manifest upload payload')
  assert.ok(
    cloud.state.lastUploadPayload.includes('"is_available":false'),
    'Hidden song should be uploaded with is_available: false'
  )

  await runner.snap(
    'songbook-linked-and-uploaded',
    'Songbook Linked & Local Library Uploaded (Including Hidden Track Flag)',
    'Trent links The Neon Lounge Songbook and runs 1-click Upload with Prune Missing; hidden tracks upload with is_available: false while visible tracks publish cleanly.',
    ['booth']
  )

  // 5. Close Sync dialog to show linked badge on LibraryPane, then Detach & 2-click Clear PAT
  await syncDialog.getByRole('button', { name: 'Close' }).click()
  await booth.page.getByLabel('Karaoke Library Search').getByText(/The Neon Lounge Songbook/).waitFor()
  await booth.page.getByLabel('Karaoke Library Search').getByRole('button', { name: 'Detach', exact: true }).click()

  await booth.page.getByRole('button', { name: 'micup.live' }).click()
  const reopenDialog = booth.page.locator('dialog.booth-dialog[open]')
  await reopenDialog.getByRole('button', { name: 'Clear', exact: true }).click()
  await reopenDialog.getByRole('button', { name: 'Confirm Clear?' }).click()
  await reopenDialog.getByText(/Offline — No PAT configured/).waitFor()

  await runner.snap(
    'songbook-detached-pat-cleared',
    'Songbook Detached & PAT Cleared Back to Offline Mode',
    'Detaching the linked songbook and confirming 2-click Clear PAT cleanly returns the booth to air-gapped Offline status.',
    ['booth']
  )
}
