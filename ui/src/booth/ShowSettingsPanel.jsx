import { useEffect, useRef, useState } from 'preact/hooks'
import { DECLINE_REASON_PRESETS } from './queueHelpers.js'

export function DeclineInlineForm({ singerName, onConfirm, onCancel }) {
  const [reason, setReason] = useState('')
  return (
    <form
      class="stack-form decline-inline-form"
      onSubmit={(e) => {
        e.preventDefault()
        onConfirm?.(reason)
        setReason('')
      }}
    >
      <div class="decline-presets">
        {DECLINE_REASON_PRESETS.map((preset) => (
          <button
            key={preset}
            type="button"
            class="btn btn--xs"
            onClick={() => setReason(preset)}
          >
            {preset}
          </button>
        ))}
      </div>
      <div class="inline-form">
        <input
          class="field-input field-input--compact"
          type="text"
          aria-label={`Decline reason for ${singerName}`}
          placeholder="Reason shown to singer..."
          value={reason}
          onInput={(e) => setReason(e.currentTarget.value)}
        />
        <button type="submit" class="btn btn--xs btn--danger">
          Confirm Decline
        </button>
        <button type="button" class="btn btn--xs" onClick={onCancel}>
          Cancel
        </button>
      </div>
    </form>
  )
}

const VALID_ROTATION_MODES = new Set(['round_robin', 'fair_priority', 'fcfs', 'manual'])

export function isCompleteShowPolicies(show) {
  return Boolean(
    show &&
      VALID_ROTATION_MODES.has(show.rotation_mode) &&
      typeof show.auto_accept === 'boolean' &&
      typeof show.allow_write_ins === 'boolean' &&
      typeof show.allow_key_change === 'boolean' &&
      Number.isInteger(show.max_active_per_singer) &&
      show.max_active_per_singer >= 0
  )
}

export function ShowSettingsPanel({ showId, onLoadSettings, onSaveSettings, onRestartShow, onClose }) {
  const [saved, setSaved] = useState(null)
  const [draft, setDraft] = useState(null)
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState('')
  const [loadAttempt, setLoadAttempt] = useState(0)
  const [confirmResetClear, setConfirmResetClear] = useState(false)
  const mounted = useRef(false)

  useEffect(() => {
    if (!confirmResetClear) return undefined
    const t = setTimeout(() => setConfirmResetClear(false), 4000)
    return () => clearTimeout(t)
  }, [confirmResetClear])

  useEffect(() => {
    mounted.current = true
    return () => { mounted.current = false }
  }, [])

  useEffect(() => {
    let cancelled = false
    setError('')
    onLoadSettings(showId).then((show) => {
      if (cancelled) return
      if (!isCompleteShowPolicies(show)) {
        throw new Error('Incomplete show policies')
      }
      setSaved(show)
      setDraft(show)
    }).catch((err) => {
      if (!cancelled) setError(`Could not load show policies. ${err}`)
    })
    return () => { cancelled = true }
  }, [showId, onLoadSettings, loadAttempt])

  const update = (field, value) => setDraft((previous) => ({ ...previous, [field]: value }))
  const disabled = !draft || saving

  const handleSubmit = async (e) => {
    e.preventDefault()
    if (disabled) return
    if (!Number.isInteger(draft.max_active_per_singer) || draft.max_active_per_singer < 0) {
      setError('Max active songs per singer must be a whole number (0 = unlimited).')
      return
    }
    const changes = Object.entries(draft).filter(([field, value]) => value !== saved[field])
    setSaving(true)
    setError('')
    try {
      if (changes.length) await onSaveSettings({ show_id: showId, ...Object.fromEntries(changes) })
      if (mounted.current) onClose()
    } catch (err) {
      if (!mounted.current) return
      setError(`Could not save show policies. ${err}`)
      setSaving(false)
    }
  }

  return (
    <form class="show-settings-panel" aria-label="Show Queue Settings" onSubmit={handleSubmit}>
      <div class="show-settings-row">
        <label class="dsp-group">
          <span class="dsp-label">ROTATION</span>
          <select
            class="field-select field-select--compact"
            aria-label="Show rotation policy"
            value={draft?.rotation_mode ?? ''}
            disabled={disabled}
            onChange={(e) => update('rotation_mode', e.currentTarget.value)}
          >
            <option value="round_robin">Round Robin</option>
            <option value="fair_priority">Fair Priority</option>
            <option value="fcfs">First Come First Served</option>
            <option value="manual">Manual</option>
          </select>
        </label>

        <label class="dsp-group">
          <span class="dsp-label">MAX/SINGER</span>
          <input
            class="field-input field-input--tiny"
            type="number"
            min="0"
            step="1"
            required
            title="0 means unlimited"
            aria-label="Max active songs per singer"
            value={draft?.max_active_per_singer ?? ''}
            disabled={disabled}
            onInput={(e) => update('max_active_per_singer', e.currentTarget.value === '' ? '' : e.currentTarget.valueAsNumber)}
          />
        </label>
      </div>

      <div class="show-settings-row">
        <label class="pane-meta">
          <input
            type="checkbox"
            checked={draft?.auto_accept ?? false}
            disabled={disabled}
            onChange={(e) => update('auto_accept', e.currentTarget.checked)}
          />{' '}
          Auto-accept mobile requests
        </label>
        <label class="pane-meta">
          <input
            type="checkbox"
            checked={draft?.allow_write_ins ?? false}
            disabled={disabled}
            onChange={(e) => update('allow_write_ins', e.currentTarget.checked)}
          />{' '}
          Allow write-ins
        </label>
        <label class="pane-meta">
          <input
            type="checkbox"
            checked={draft?.allow_key_change ?? false}
            disabled={disabled}
            onChange={(e) => update('allow_key_change', e.currentTarget.checked)}
          />{' '}
          Allow key changes
        </label>
      </div>

      {error ? (
        <div role="alert" class="show-settings-row">
          <span>{error}</span>
          {!draft && (
            <button
              type="button"
              class="btn btn--xs"
              onClick={() => setLoadAttempt((n) => n + 1)}
            >
              Retry
            </button>
          )}
        </div>
      ) : !draft && <div role="status">Loading show policies…</div>}
      <div class="show-settings-row">
        <button type="submit" class="btn btn--xs btn--accent" disabled={disabled}>
          {saving ? 'Saving…' : 'Save Show Policies'}
        </button>
        {onRestartShow && (
          <>
            <button
              type="button"
              class="btn btn--xs"
              disabled={saving}
              onClick={async () => {
                setSaving(true)
                try {
                  await onRestartShow(false)
                  if (mounted.current) onClose?.()
                } finally {
                  if (mounted.current) setSaving(false)
                }
              }}
            >
              Restart (Keep History)
            </button>
            <button
              type="button"
              class="btn btn--xs btn--danger"
              disabled={saving}
              onClick={async () => {
                if (!confirmResetClear) {
                  setConfirmResetClear(true)
                  return
                }
                setConfirmResetClear(false)
                setSaving(true)
                try {
                  await onRestartShow(true)
                  if (mounted.current) onClose?.()
                } finally {
                  if (mounted.current) setSaving(false)
                }
              }}
            >
              {confirmResetClear ? 'Confirm Clear?' : <>Restart &amp; Clear</>}
            </button>
          </>
        )}
      </div>
    </form>
  )
}
