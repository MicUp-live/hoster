import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __filename = fileURLToPath(import.meta.url)
const __dirname = path.dirname(__filename)
const uiRoot = path.resolve(__dirname, '..')
const srcDir = path.resolve(uiRoot, 'src')
const tokensFile = path.resolve(srcDir, 'styles/tokens.css')

if (!fs.existsSync(tokensFile)) {
  console.error(`Error: Tokens file not found at ${tokensFile}`)
  process.exit(1)
}

function collectDefinedTokens(text, targetSet) {
  const tokenRegex = /--[a-zA-Z0-9_-]+/g
  let match
  while ((match = tokenRegex.exec(text)) !== null) {
    let i = tokenRegex.lastIndex
    while (i < text.length && /\s/.test(text[i])) i++
    if (text[i] === ':') {
      targetSet.add(match[0])
    }
  }
}

const tokensContent = fs.readFileSync(tokensFile, 'utf8')
const definedTokens = new Set()
collectDefinedTokens(tokensContent, definedTokens)

console.log(`Found ${definedTokens.size} declared tokens in tokens.css`)

const colorAllowlistedRelPaths = new Set(['src/styles/tokens.css'])
const fileExtensions = new Set(['.jsx', '.js', '.css', '.html'])
const colorCheckExtensions = new Set(['.jsx', '.js', '.css'])
const undeclaredUsages = []
const hardcodedColors = []

function isColorAllowlisted(relPath) {
  if (colorAllowlistedRelPaths.has(relPath)) return true
  if (relPath.endsWith('.svg')) return true
  if (relPath.endsWith('.test.js') || relPath.endsWith('.test.jsx')) return true
  return false
}

const VALID_HEX_LENGTHS = new Set([3, 4, 6, 8])
const HEX_PREFIX_CHARS = new Set([' ', '\t', ':', ',', '(', '=', "'", '"', '`', '['])
const HEX_SUFFIX_CHARS = new Set([' ', '\t', ';', ',', ')', "'", '"', '`', ']', '}'])

function sanitizeLineForColorScan(line) {
  let cleaned = line.replace(/\/\*.*?\*\//g, '').replace(/\{\/\*.*?\*\/\}/g, '')
  const commentIdx = cleaned.indexOf('//')
  if (commentIdx !== -1) cleaned = cleaned.slice(0, commentIdx)
  return cleaned
    .replace(/url\(#[^)]+\)/g, '')
    .replace(/(?:href|xlink:href)=["']#[^"']*["']/g, '')
    .replace(/['"`]#\s*['"`]/g, '')
}

function isValidHexMatch(cleaned, match) {
  if (!VALID_HEX_LENGTHS.has(match[1].length)) return false
  const before = match.index === 0 ? '' : cleaned[match.index - 1]
  const after = cleaned[match.index + match[0].length] || ''
  return (before === '' || HEX_PREFIX_CHARS.has(before)) && (after === '' || HEX_SUFFIX_CHARS.has(after))
}

function findHardcodedColors(cleaned) {
  const hexColorRegex = /#([0-9a-fA-F]{3,8})/g
  const fnColorRegex = /\b(?:rgba?|hsla?)\s*\(/g
  const found = []
  let m
  while ((m = hexColorRegex.exec(cleaned)) !== null) {
    if (isValidHexMatch(cleaned, m)) found.push(m[0])
  }
  while ((m = fnColorRegex.exec(cleaned)) !== null) {
    found.push(`${m[0].slice(0, -1).trimEnd()}(...)`)
  }
  return found
}

function checkFile(filePath) {
  const content = fs.readFileSync(filePath, 'utf8')
  const relPath = path.relative(uiRoot, filePath).replaceAll('\\', '/')
  const ext = path.extname(filePath)
  const lines = content.split('\n')

  const localDefined = new Set(definedTokens)
  collectDefinedTokens(content, localDefined)

  const checkColors = colorCheckExtensions.has(ext) && !isColorAllowlisted(relPath)
  let inBlockComment = false

  lines.forEach((line, idx) => {
    const varRegex = /var\(\s*(--[a-zA-Z0-9_-]+)/g
    let varMatch
    while ((varMatch = varRegex.exec(line)) !== null) {
      if (!localDefined.has(varMatch[1])) {
        undeclaredUsages.push({ file: relPath, line: idx + 1, token: varMatch[1], snippet: line.trim() })
      }
    }
    if (!checkColors) return

    const trimmed = line.trim()
    if (inBlockComment) {
      if (trimmed.includes('*/')) inBlockComment = false
      return
    }
    if (trimmed.startsWith('/*') && !trimmed.includes('*/')) {
      inBlockComment = true
      return
    }
    if (trimmed.startsWith('//') || trimmed.startsWith('{/*')) return

    const found = findHardcodedColors(sanitizeLineForColorScan(line))
    if (found.length > 0) {
      hardcodedColors.push({ file: relPath, line: idx + 1, matches: found.join(', '), snippet: trimmed })
    }
  })
}

function scanTarget(targetPath) {
  const stat = fs.statSync(targetPath)
  if (stat.isDirectory()) {
    for (const entry of fs.readdirSync(targetPath, { withFileTypes: true })) {
      scanTarget(path.join(targetPath, entry.name))
    }
  } else if (fileExtensions.has(path.extname(targetPath))) {
    checkFile(targetPath)
  }
}

const cliTargets = process.argv.slice(2).map((arg) => {
  const fromCwd = path.resolve(process.cwd(), arg)
  return fs.existsSync(fromCwd) ? fromCwd : path.resolve(uiRoot, arg)
})
const targets = cliTargets.length > 0 ? cliTargets : [srcDir]

for (const target of targets) {
  if (!fs.existsSync(target)) {
    console.error(`Error: Target path not found: ${target}`)
    process.exit(1)
  }
  scanTarget(target)
}

if (undeclaredUsages.length > 0 || hardcodedColors.length > 0) {
  for (const u of undeclaredUsages) {
    console.error(`Undeclared token ${u.token} at ${u.file}:${u.line}: ${u.snippet}`)
  }
  for (const c of hardcodedColors) {
    console.error(`Hardcoded color (${c.matches}) at ${c.file}:${c.line}: ${c.snippet}`)
  }
  process.exit(1)
}

console.log('Token Contract Enforced: All CSS variables declared and zero hardcoded color violations.')
