import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const uiRoot = path.resolve(__dirname, '..')
const tokensPath = path.join(uiRoot, 'src/styles/tokens.css')
const checkerPath = path.join(uiRoot, 'scripts/check-tokens.js')

test('HC09: tokens.css declares Dark Sticker Energy core palette and geometry', () => {
  const css = fs.readFileSync(tokensPath, 'utf8')
  const required = [
    ['--color-bg', '#0b0b10'],
    ['--color-surface', '#13131c'],
    ['--color-accent', '#f5c842'],
    ['--color-chorus', '#2ee6d6'],
    ['--color-live', '#5aeb5a'],
    ['--color-error', '#ff5a5f'],
    ['--color-warning', '#fb923c'],
    ['--border-width', '2px'],
    ['--radius-card', '6px'],
    ['--radius-btn', '6px'],
  ]
  for (const [token, expected] of required) {
    const pattern = new RegExp(`${token}\\s*:\\s*${expected.replace('#', '\\#')}`)
    assert.match(css, pattern, `expected ${token}: ${expected} in tokens.css`)
  }
})

test('HC09: check-tokens.js passes on ui/src and rejects rogue hex colors', () => {
  const out = execFileSync(process.execPath, [checkerPath], {
    cwd: uiRoot,
    encoding: 'utf8',
  })
  assert.match(out, /Token Contract Enforced/)

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'micup-tokens-'))
  try {
    const badFile = path.join(tmpDir, 'bad.css')
    fs.writeFileSync(badFile, '* { color: #ff00ff; }\n', 'utf8')
    assert.throws(() => {
      execFileSync(process.execPath, [checkerPath, badFile], {
        cwd: uiRoot,
        stdio: 'pipe',
      })
    })
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true })
  }
})
