import fs from 'node:fs'
import path from 'node:path'
import { chromium } from 'playwright-core'

const CHROME_CANDIDATES = [
  process.env.CHROME_PATH,
  '/usr/bin/google-chrome-stable',
  '/usr/bin/google-chrome',
  '/usr/bin/chromium',
  '/usr/bin/chromium-browser',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
].filter(Boolean)

export function findChromeExecutable() {
  for (const c of CHROME_CANDIDATES) {
    if (fs.existsSync(c)) return c
  }
  throw new Error('No Chrome/Chromium executable found. Set CHROME_PATH=/path/to/chrome.')
}

export const VIEWPORTS = {
  booth: { viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 },
  stage: { viewport: { width: 1280, height: 720 }, deviceScaleFactor: 1 },
}

export function hasFailingFindings(findings) {
  return findings.some((f) => f.severity === 'high' || f.severity === 'medium')
}

function escapeHtml(s) {
  return String(s ?? '')
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
}

/**
 * Injects a lightweight `window.__TAURI_INTERNALS__` shim into the browser context
 * that forwards `invoke()` and `@tauri-apps/api/event` listeners to the live Rust
 * `vignette_bridge` HTTP server.
 */
function buildTauriBridgeInitScript(bridgeUrl, windowLabel) {
  return `
    (() => {
      const BRIDGE = ${JSON.stringify(bridgeUrl)};
      const WIN = ${JSON.stringify(windowLabel)};
      const listeners = new Map();
      let nextCbId = 1;
      let lastSeq = 0;

      window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
        unregisterListener(event, id) {
          const map = listeners.get(event);
          if (map) map.delete(id);
        },
      };

      window.__TAURI_INTERNALS__ = {
        metadata: {
          currentWindow: { label: WIN },
          currentWebview: { windowLabel: WIN, label: WIN },
        },
        transformCallback(cb) {
          const id = nextCbId++;
          window.__TAURI_CBS__ = window.__TAURI_CBS__ || new Map();
          window.__TAURI_CBS__.set(id, cb);
          return id;
        },
        async invoke(cmd, args = {}) {
          if (cmd === 'plugin:event|listen') {
            const ev = args.event;
            const handlerId = args.handler;
            if (!listeners.has(ev)) listeners.set(ev, new Map());
            listeners.get(ev).set(handlerId, true);
            return handlerId;
          }
          if (cmd === 'plugin:event|unlisten') {
            const map = listeners.get(args.event);
            if (map) map.delete(args.eventId);
            return null;
          }
          const res = await fetch(BRIDGE + '/invoke/' + encodeURIComponent(cmd), {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify(args ?? {}),
          });
          const body = await res.json();
          if (!body.ok) throw new Error(body.error || ('IPC failed: ' + cmd));
          return body.data;
        },
      };

      setInterval(async () => {
        try {
          const res = await fetch(BRIDGE + '/events?since=' + lastSeq + '&window=' + encodeURIComponent(WIN));
          if (!res.ok) return;
          const evs = await res.json();
          for (const item of evs) {
            lastSeq = Math.max(lastSeq, item.seq);
            const map = listeners.get(item.event);
            if (!map) continue;
            for (const handlerId of map.keys()) {
              const fn = window.__TAURI_CBS__?.get(handlerId);
              if (fn) fn({ event: item.event, id: handlerId, payload: item.payload });
            }
          }
        } catch {}
      }, 150);
    })();
  `
}

export class VignetteRunner {
  constructor({ uiUrl, bridgeUrl, outDir, headed = false, slowMo = 0, vignetteName, meta }) {
    this.uiUrl = uiUrl.replace(/\/+$/, '')
    this.bridgeUrl = bridgeUrl.replace(/\/+$/, '')
    this.outDir = outDir
    this.headed = headed
    this.slowMo = slowMo
    this.vignetteName = vignetteName
    this.meta = meta || { title: vignetteName, summary: '' }
    this.browser = null
    this.actors = new Map()
    this.beats = []
    this.findings = []
    this.beatCounter = 0
    this.startedAt = new Date().toISOString()
  }

  async init() {
    fs.mkdirSync(path.join(this.outDir, 'shots'), { recursive: true })
    this.browser = await chromium.launch({
      executablePath: findChromeExecutable(),
      headless: !this.headed,
      slowMo: this.slowMo,
      args: ['--disable-dev-shm-usage'],
    })
  }

  async addActor(id, { label, role = 'booth', pagePath = '/booth.html' } = {}) {
    const preset = VIEWPORTS[role] || VIEWPORTS.booth
    const context = await this.browser.newContext({ ...preset, baseURL: this.uiUrl })
    await context.addInitScript(buildTauriBridgeInitScript(this.bridgeUrl, role))
    const page = await context.newPage()
    page.setDefaultTimeout(15000)

    const actor = { id, label: label || id, role, context, page }
    page.on('pageerror', (err) => {
      this.recordFinding('high', id, `Uncaught pageerror: ${err.message}`)
    })
    page.on('console', (msg) => {
      if (msg.type() === 'error') {
        this.recordFinding('medium', id, `console.error: ${msg.text()}`)
      }
    })

    await page.goto(pagePath, { waitUntil: 'load' })
    await page.waitForTimeout(250)
    this.actors.set(id, actor)
    return actor
  }

  recordFinding(severity, actorId, message) {
    this.findings.push({
      severity,
      actor: actorId,
      beat: this.beatCounter,
      message,
    })
  }

  async invokeBridge(cmd, args = {}) {
    const res = await fetch(`${this.bridgeUrl}/invoke/${encodeURIComponent(cmd)}`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(args),
    })
    const body = await res.json()
    if (!body.ok) throw new Error(body.error || `bridge invoke ${cmd} failed`)
    return body.data
  }

  async auditPage(actor, allowAlerts = false) {
    const diag = await actor.page.evaluate(() => {
      const overflow = document.documentElement.scrollWidth > window.innerWidth + 2
      const brokenImgs = Array.from(document.querySelectorAll('img')).filter(
        (img) => !img.complete || img.naturalWidth === 0
      ).length
      const alerts = Array.from(document.querySelectorAll('[role="alert"]'))
        .map((el) => el.textContent?.trim())
        .filter(Boolean)
      return { overflow, brokenImgs, alerts }
    })
    if (diag.overflow) {
      this.recordFinding('medium', actor.id, `Horizontal overflow detected (${actor.role})`)
    }
    if (diag.brokenImgs > 0) {
      this.recordFinding('high', actor.id, `${diag.brokenImgs} broken image(s) detected`)
    }
    if (!allowAlerts && diag.alerts.length > 0) {
      this.recordFinding('medium', actor.id, `Unexpected visible alert: ${diag.alerts.join(' | ')}`)
    }
  }

  async snap(slug, title, description, actorIds, { allowAlerts = false } = {}) {
    this.beatCounter += 1
    const idx = String(this.beatCounter).padStart(2, '0')
    const shots = []
    for (const id of actorIds) {
      const actor = this.actors.get(id)
      if (!actor) continue
      await actor.page.waitForTimeout(220)
      await this.auditPage(actor, allowAlerts)
      const file = `${idx}-${slug}-${id}.png`
      await actor.page.screenshot({ path: path.join(this.outDir, 'shots', file) })
      shots.push({ actorId: id, label: actor.label, role: actor.role, file })
    }
    this.beats.push({ index: this.beatCounter, slug, title, description, shots })
  }

  async finish() {
    const report = {
      vignette: this.vignetteName,
      title: this.meta.title,
      startedAt: this.startedAt,
      finishedAt: new Date().toISOString(),
      beatCount: this.beats.length,
      findings: this.findings,
    }
    fs.writeFileSync(path.join(this.outDir, 'findings.json'), JSON.stringify(report, null, 2))
    fs.writeFileSync(path.join(this.outDir, 'storyboard.html'), this.renderStoryboardHtml())
    if (this.browser) await this.browser.close()
    return report
  }

  renderStoryboardHtml({ backHref = null } = {}) {
    const beatsHtml = this.beats
      .map(
        (b) => `
      <section class="beat">
        <h2>${b.index}. ${escapeHtml(b.title)}</h2>
        <p>${escapeHtml(b.description)}</p>
        <div class="shots">
          ${b.shots
            .map(
              (s) => `
            <figure>
              <figcaption>${escapeHtml(s.label)}</figcaption>
              <img src="shots/${escapeHtml(s.file)}" alt="${escapeHtml(b.title)} — ${escapeHtml(s.label)}" />
            </figure>`
            )
            .join('')}
        </div>
      </section>`
      )
      .join('\n')

    const findingsHtml =
      this.findings.length === 0
        ? '<p class="ok">0 findings — all automated assertions and visual checks passed.</p>'
        : `<ul>${this.findings
            .map(
              (f) =>
                `<li><strong>[${escapeHtml(f.severity)}]</strong> (${escapeHtml(f.actor)}, beat ${f.beat}): ${escapeHtml(f.message)}</li>`
            )
            .join('')}</ul>`

    const navHtml = backHref
      ? `<nav class="topnav"><a href="${escapeHtml(backHref)}">← All MicUp.live Hoster Walkthroughs</a></nav>`
      : ''

    return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>${escapeHtml(this.meta.title)} — MicUp.live Hoster Walkthrough</title>
<style>
  body { background:#0b0b10; color:#f8fafc; font-family:system-ui,sans-serif; margin:0; padding:24px; max-width:1440px; margin-inline:auto; }
  .topnav { margin-bottom:16px; }
  .topnav a { color:#2ee6d6; text-decoration:none; font-weight:700; font-size:14px; }
  .topnav a:hover { text-decoration:underline; }
  h1 { color:#f5c842; margin:0 0 8px; }
  .summary { color:#a6b4c9; margin:0 0 24px; line-height:1.5; }
  .beat { background:#13131c; border:2px solid #28283c; border-radius:6px; padding:18px; margin-bottom:24px; box-shadow:4px 4px 0 #050508; }
  .beat h2 { margin:0 0 6px; color:#2ee6d6; }
  .beat p { margin:0 0 14px; color:#cbd5e1; line-height:1.5; }
  .shots { display:grid; grid-template-columns:repeat(auto-fit, minmax(460px, 1fr)); gap:16px; }
  figure { margin:0; background:#0b0b10; border:2px solid #3b3b54; border-radius:6px; padding:10px; }
  figcaption { font-size:13px; color:#f5c842; font-weight:700; margin-bottom:8px; }
  img { width:100%; height:auto; display:block; border-radius:4px; }
  .ok { color:#5aeb5a; font-weight:700; }
</style>
</head>
<body>
  ${navHtml}
  <h1>${escapeHtml(this.meta.title)}</h1>
  <p class="summary">${escapeHtml(this.meta.summary)}</p>
  <details open><summary>Automated Findings (${this.findings.length})</summary>${findingsHtml}</details>
  ${beatsHtml}
</body>
</html>`
  }
}
