#!/usr/bin/env node
import { spawn } from 'node:child_process'
import fs from 'node:fs'
import net from 'node:net'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { startMockCloudServer } from './lib/mock-cloud.mjs'
import { VignetteRunner, hasFailingFindings } from './lib/runner.mjs'
import * as offlineNight from './vignettes/offline-night.mjs'
import * as connectedLiveShow from './vignettes/connected-live-show.mjs'
import * as stageAndRecovery from './vignettes/stage-and-recovery.mjs'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const REPO_ROOT = path.resolve(__dirname, '..', '..')
const OUTPUT_ROOT = path.join(__dirname, 'output')

const VIGNETTES = {
  [offlineNight.name]: offlineNight,
  [connectedLiveShow.name]: connectedLiveShow,
  [stageAndRecovery.name]: stageAndRecovery,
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
  const args = { vignette: 'offline-night', all: false, headed: false, slowMo: 0 }
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]
    if (a === '--all') args.all = true
    else if (a === '--headed') args.headed = true
    else if (a === '--vignette' && argv[i + 1]) args.vignette = argv[++i]
    else if (a === '--slow-mo' && argv[i + 1]) args.slowMo = Number(argv[++i]) || 0
  }
  return args
}

async function runOne(mod, { uiUrl, headed, slowMo }) {
  const ts = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19)
  const outDir = path.join(OUTPUT_ROOT, `${ts}-${mod.name}`)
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
    bridge.proc.kill('SIGTERM')
    await cloud.close()
    fs.rmSync(tmpDir, { recursive: true, force: true })
    const failed = hasFailingFindings(report.findings)
    console.log(
      `${failed ? 'FAIL' : 'PASS'} ${mod.name}: ${report.beatCount} beats, ${report.findings.length} findings -> ${path.join(outDir, 'storyboard.html')}`
    )
    if (failed) {
      for (const f of report.findings) {
        console.error(`  [${f.severity}] (${f.actor} beat ${f.beat}) ${f.message}`)
      }
    }
    return !failed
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
  try {
    for (const mod of targets) {
      const ok = await runOne(mod, { uiUrl: vite.uiUrl, headed: args.headed, slowMo: args.slowMo })
      if (!ok) allPassed = false
    }
  } finally {
    vite.proc.kill('SIGTERM')
  }
  process.exit(allPassed ? 0 : 1)
}

main().catch((err) => {
  console.error(err)
  process.exit(1)
})
