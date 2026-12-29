/**
 * Global keyboard shortcut matcher driven by `CustomizationProfile.bindings.keyboard`.
 * Respects IME composition (`isComposing || keyCode === 229`) and suppresses bare
 * single-key shortcuts while typing inside form inputs.
 */

export function normalizeShortcut(raw) {
  const trimmed = String(raw ?? '').trim()
  if (trimmed === '+') return '+'
  const parts = trimmed
    .split('+')
    .map((p) => p.trim())
    .filter(Boolean)
  if (parts.length <= 1) return trimmed.toLowerCase()

  let ctrl = false
  let alt = false
  let shift = false
  let meta = false
  let key = ''

  for (const part of parts) {
    const lower = part.toLowerCase()
    if (lower === 'ctrl' || lower === 'control') ctrl = true
    else if (lower === 'alt' || lower === 'option') alt = true
    else if (lower === 'shift') shift = true
    else if (lower === 'meta' || lower === 'cmd' || lower === 'super') meta = true
    else key = lower
  }

  const out = []
  if (ctrl) out.push('ctrl')
  if (alt) out.push('alt')
  if (shift) out.push('shift')
  if (meta) out.push('meta')
  if (key) out.push(key)
  return out.join('+')
}

export function eventToShortcut(event) {
  let key = event.key
  if (key === ' ') key = 'Space'
  if (key === 'Control' || key === 'Shift' || key === 'Alt' || key === 'Meta') {
    return null
  }
  const parts = []
  if (event.ctrlKey) parts.push('ctrl')
  if (event.altKey) parts.push('alt')
  if (event.shiftKey && (key.length > 1 || /[a-zA-Z]/.test(key))) {
    parts.push('shift')
  }
  if (event.metaKey) parts.push('meta')
  parts.push(key.toLowerCase())
  return normalizeShortcut(parts.join('+'))
}

export function isImeComposing(event) {
  return Boolean(event.isComposing || event.keyCode === 229)
}

export function isEditableTarget(target) {
  if (!target || typeof target.tagName !== 'string') return false
  const tag = target.tagName.toUpperCase()
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || Boolean(target.isContentEditable)
}

export function isInteractiveTarget(target) {
  if (!target || typeof target.tagName !== 'string') return false
  const tag = target.tagName.toUpperCase()
  if (tag === 'BUTTON' || tag === 'A' || tag === 'SUMMARY') return true
  const role = typeof target.getAttribute === 'function' ? target.getAttribute('role') : target.role
  return ['button', 'tab', 'slider', 'menuitem', 'checkbox', 'radio', 'switch'].includes(
    String(role ?? '').toLowerCase()
  )
}

export function buildShortcutMap(bindings = []) {
  const map = new Map()
  for (const b of bindings) {
    if (b?.shortcut && b?.action) {
      map.set(normalizeShortcut(b.shortcut), b.action)
    }
  }
  return map
}

export function matchKeyboardEvent(event, shortcutMap) {
  if (!event || isImeComposing(event)) return null
  const shortcut = eventToShortcut(event)
  if (!shortcut) return null

  const inOpenDialog = Boolean(event.target?.closest?.('dialog[open]'))
  if (inOpenDialog) return null
  const hasModifier = Boolean(event.ctrlKey || event.altKey || event.metaKey)
  if (isEditableTarget(event.target) && !hasModifier) {
    return null
  }
  if (!hasModifier && (shortcut === 'enter' || shortcut === 'space') && isInteractiveTarget(event.target)) {
    return null
  }
  return shortcutMap.get(shortcut) ?? null
}
