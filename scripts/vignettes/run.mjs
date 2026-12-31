#!/usr/bin/env node
import { spawn } from 'node:child_process'
import fs from 'node:fs'
import net from 'node:net'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { startMockCloudServer } from './lib/mock-cloud.mjs'
import { VignetteRunner, hasFailingFindings } from './lib/runner.mjs'
import * as showNight from './vignettes/show-night.mjs'
import * as offlineNight from './vignettes/offline-night.mjs'
import * as connectedLiveShow from './vignettes/connected-live-show.mjs'
import * as stageAndRecovery from './vignettes/stage-and-recovery.mjs'
import * as libraryAndSongbookOps from './vignettes/library-and-songbook-ops.mjs'
import * as queueAndShowLifecycle from './vignettes/queue-and-show-lifecycle.mjs'
import * as wifiDropoutAndOutbox from './vignettes/wifi-dropout-and-outbox.mjs'
import * as stageResilienceAndControls from './vignettes/stage-resilience-and-controls.mjs'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const REPO_ROOT = path.resolve(__dirname, '..', '..')
const OUTPUT_ROOT = path.join(__dirname, 'output')

const VIGNETTES = {
  [showNight.name]: showNight,
  [offlineNight.name]: offlineNight,
  [connectedLiveShow.name]: connectedLiveShow,
  [stageAndRecovery.name]: stageAndRecovery,
  [libraryAndSongbookOps.name]: libraryAndSongbookOps,
  [queueAndShowLifecycle.name]: queueAndShowLifecycle,
  [wifiDropoutAndOutbox.name]: wifiDropoutAndOutbox,
  [stageResilienceAndControls.name]: stageResilienceAndControls,
}

function escapeHtml(s) {
  return String(s ?? '')
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
}

function getFreePort() {
  return new Promise((resolve, reject) => {
    const s = net.createServer()
    s.listen(0, '127.0.0.1', () => {
      const { port } = s.address()
      s.close(() => resolve(port))
    })
    s.on('error', reject)
  })
}

async function waitForHttp(url, timeoutMs = 15000) {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    try {
      const res = await fetch(url)
      if (res.ok) return
    } catch {}
    await new Promise((r) => setTimeout(r, 150))
  }
  throw new Error(`Timed out waiting for ${url}`)
}

async function startVitePreview(port) {
  const proc = spawn('npx', ['vite', 'preview', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], {
    cwd: path.join(REPO_ROOT, 'ui'),
    stdio: 'pipe',
  })
  const uiUrl = `http://127.0.0.1:${port}`
  await waitForHttp(`${uiUrl}/booth.html`)
  return { proc, uiUrl }
}

async function startRustBridge(port, dbPath, apiBaseUrl) {
  const binPath = path.join(REPO_ROOT, 'target', 'debug', 'vignette_bridge')
  const proc = spawn(binPath, [], {
    cwd: REPO_ROOT,
    env: {
      ...process.env,
      VIGNETTE_BRIDGE_PORT: String(port),
      VIGNETTE_DB_PATH: dbPath,
      MICUP_API_BASE_URL: apiBaseUrl,
    },
    stdio: 'pipe',
  })
  const bridgeUrl = `http://127.0.0.1:${port}`
  await waitForHttp(`${bridgeUrl}/health`)
  return { proc, bridgeUrl }
}

function parseArgs(argv) {
  const args = { vignette: 'show-night', all: false, headed: false, slowMo: 0, publishDir: null }
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]
    if (a === '--all') args.all = true
    else if (a === '--headed') args.headed = true
    else if (a === '--vignette' && argv[i + 1]) args.vignette = argv[++i]
    else if (a === '--slow-mo' && argv[i + 1]) args.slowMo = Number(argv[++i]) || 0
    else if (a === '--publish-dir' && argv[i + 1]) args.publishDir = path.resolve(REPO_ROOT, argv[++i])
  }
  return args
}

function writePublishedIndex(publishDir, entries) {
  const cards = entries
    .map((e) => {
      const thumbHtml = e.thumb
        ? `<img src="${escapeHtml(e.name)}/shots/${escapeHtml(e.thumb)}" alt="${escapeHtml(e.title)}" />`
        : ''
      return `
      <a class="card" href="${escapeHtml(e.name)}/index.html">
        <div class="thumb">${thumbHtml}</div>
        <div class="card-body">
          <div class="meta">
            <span class="pill">${e.beatCount} beats</span>
            <span class="pill ${e.failed ? 'pill--err' : 'pill--ok'}">${e.findingsCount} findings</span>
          </div>
          <h2>${escapeHtml(e.title)}</h2>
          <p>${escapeHtml(e.summary)}</p>
        </div>
      </a>`
    })
    .join('\n')

  const html = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>MicUp.live Hoster — Live Walkthroughs</title>
<style>
  body { background:#0b0b10; color:#f8fafc; font-family:system-ui,sans-serif; margin:0; padding:32px 24px; max-width:1360px; margin-inline:auto; }
  header { margin-bottom:28px; }
  h1 { color:#f5c842; margin:0 0 8px; font-size:32px; }
  .lead { color:#a6b4c9; margin:0; max-width:760px; line-height:1.5; }
  .grid { display:grid; grid-template-columns:repeat(auto-fit, minmax(380px, 1fr)); gap:20px; }
  .card { display:flex; flex-direction:column; text-decoration:none; color:inherit; background:#13131c; border:2px solid #28283c; border-radius:6px; overflow:hidden; box-shadow:4px 4px 0 #050508; transition:transform .12s ease, border-color .12s ease; }
  .card:hover { transform:translate(-2px,-2px); border-color:#f5c842; }
  .thumb { background:#0b0b10; border-bottom:2px solid #28283c; aspect-ratio:16/10; overflow:hidden; }
  .thumb img { width:100%; height:100%; object-fit:cover; display:block; }
  .card-body { padding:16px; display:grid; gap:8px; }
  .card-body h2 { margin:0; color:#2ee6d6; font-size:18px; }
  .card-body p { margin:0; color:#cbd5e1; font-size:14px; line-height:1.45; }
  .meta { display:flex; gap:8px; }
  .pill { font-family:ui-monospace,monospace; font-size:12px; padding:2px 8px; border-radius:999px; background:#1c1c28; border:1px solid #3b3b54; color:#f8fafc; }
  .pill--ok { color:#5aeb5a; border-color:#5aeb5a; }
  .pill--err { color:#ff5a5f; border-color:#ff5a5f; }
</style>
</head>
<body>
  <header>
    <h1>MicUp.live Hoster — Live Walkthroughs</h1>
    <p class="lead">Automated Playwright + Rust core storyboards capturing real Booth Console and Venue Stage TV states across Show Night, Offline Mode, Connected micup.live Sync, and Crash Recovery.</p>
  </header>
  <main class="grid">
    ${cards}
  </main>
</body>
</html>`
  fs.mkdirSync(publishDir, { recursive: true })
  fs.writeFileSync(path.join(publishDir, 'index.html'), html)
  fs.writeFileSync(path.join(publishDir, '.nojekyll'), '')
}

async function runOne(mod, { uiUrl, headed, slowMo, publishDir }) {
  const ts = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19)
  const outDir = publishDir
    ? path.join(publishDir, mod.name)
    : path.join(OUTPUT_ROOT, `${ts}-${mod.name}`)
  if (publishDir && fs.existsSync(outDir)) {
    fs.rmSync(outDir, { recursive: true, force: true })
  }
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), `hoster-vig-${mod.name}-`))
  const dbPath = path.join(tmpDir, 'hoster.sqlite')

  const cloud = await startMockCloudServer()
  const bridgePort = await getFreePort()
  const bridge = await startRustBridge(bridgePort, dbPath, cloud.apiBaseUrl)

  const runner = new VignetteRunner({
    uiUrl,
    bridgeUrl: bridge.bridgeUrl,
    outDir,
    headed,
    slowMo,
    vignetteName: mod.name,
    meta: mod.meta,
  })

  try {
    await runner.init()
    await mod.run(runner, { tmpDir, dbPath, cloud })
  } catch (err) {
    runner.recordFinding('high', 'runner', `Aborted: ${err.stack || err.message}`)
  } finally {
    const report = await runner.finish()
    if (publishDir) {
      fs.writeFileSync(
        path.join(outDir, 'index.html'),
        runner.renderStoryboardHtml({ backHref: '../index.html' })
      )
    }
    bridge.proc.kill('SIGTERM')
    await cloud.close()
    fs.rmSync(tmpDir, { recursive: true, force: true })
    const failed = hasFailingFindings(report.findings)
    const entryFile = publishDir ? 'index.html' : 'storyboard.html'
    console.log(
      `${failed ? 'FAIL' : 'PASS'} ${mod.name}: ${report.beatCount} beats, ${report.findings.length} findings -> ${path.join(outDir, entryFile)}`
    )
    if (failed) {
      for (const f of report.findings) {
        console.error(`  [${f.severity}] (${f.actor} beat ${f.beat}) ${f.message}`)
      }
    }
    const thumb = runner.beats[0]?.shots?.[0]?.file ?? null
    return {
      ok: !failed,
      entry: {
        name: mod.name,
        title: mod.meta.title,
        summary: mod.meta.summary,
        beatCount: report.beatCount,
        findingsCount: report.findings.length,
        failed,
        thumb,
      },
    }
  }
}

async function main() {
  const args = parseArgs(process.argv.slice(2))
  const targets = args.all ? Object.values(VIGNETTES) : [VIGNETTES[args.vignette]]
  if (!targets[0]) {
    console.error(`Unknown vignette: ${args.vignette}. Available: ${Object.keys(VIGNETTES).join(', ')}`)
    process.exit(1)
  }

  const uiPort = await getFreePort()
  const vite = await startVitePreview(uiPort)
  let allPassed = true
  const entries = []
  try {
    for (const mod of targets) {
      const res = await runOne(mod, {
        uiUrl: vite.uiUrl,
        headed: args.headed,
        slowMo: args.slowMo,
        publishDir: args.publishDir,
      })
      if (!res.ok) allPassed = false
      entries.push(res.entry)
    }
  } finally {
    vite.proc.kill('SIGTERM')
  }
  if (args.publishDir) {
    writePublishedIndex(args.publishDir, entries)
    console.log(`Published walkthrough site -> ${path.join(args.publishDir, 'index.html')}`)
  }
  process.exit(allPassed ? 0 : 1)
}

main().catch((err) => {
  console.error(err)
  process.exit(1)
})
