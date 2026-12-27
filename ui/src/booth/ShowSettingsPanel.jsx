import { useEffect, useState } from 'preact/hooks'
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

export function ShowSettingsPanel({ show, onSaveSettings, onRestartShow, onClose }) {
  const [rotationMode, setRotationMode] = useState(show?.rotation_mode ?? 'round_robin')
  const [autoAccept, setAutoAccept] = useState(Boolean(show?.auto_accept ?? false))
  const [allowWriteIns, setAllowWriteIns] = useState(show?.allow_write_ins ?? true)
  const [allowKeyChange, setAllowKeyChange] = useState(show?.allow_key_change ?? true)
  const [maxActive, setMaxActive] = useState(show?.max_active_per_singer ?? 3)
  const [confirmResetClear, setConfirmResetClear] = useState(false)

  useEffect(() => {
    if (!confirmResetClear) return undefined
    const t = setTimeout(() => setConfirmResetClear(false), 4000)
    return () => clearTimeout(t)
  }, [confirmResetClear])

  useEffect(() => {
    if (show?.rotation_mode) setRotationMode(show.rotation_mode)
    if (typeof show?.auto_accept === 'boolean') setAutoAccept(show.auto_accept)
    if (typeof show?.allow_write_ins === 'boolean') setAllowWriteIns(show.allow_write_ins)
    if (typeof show?.allow_key_change === 'boolean') setAllowKeyChange(show.allow_key_change)
    if (Number.isFinite(show?.max_active_per_singer)) setMaxActive(show.max_active_per_singer)
  }, [show?.id, show?.rotation_mode, show?.auto_accept, show?.allow_write_ins, show?.allow_key_change, show?.max_active_per_singer])

  const handleSubmit = (e) => {
    e.preventDefault()
    onSaveSettings?.({
      show_id: show.id,
      rotation_mode: rotationMode,
      auto_accept: autoAccept,
      allow_write_ins: allowWriteIns,
      allow_key_change: allowKeyChange,
      max_active_per_singer: Number(maxActive) || 3,
    })
    onClose?.()
  }

  return (
    <form class="show-settings-panel" aria-label="Show Queue Settings" onSubmit={handleSubmit}>
      <div class="show-settings-row">
        <label class="dsp-group">
          <span class="dsp-label">ROTATION</span>
          <select
            class="field-select field-select--compact"
            aria-label="Show rotation policy"
            value={rotationMode}
            onChange={(e) => setRotationMode(e.currentTarget.value)}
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
            min="1"
            max="20"
            aria-label="Max active songs per singer"
            value={maxActive}
            onInput={(e) => setMaxActive(Number(e.currentTarget.value))}
          />
        </label>
      </div>

      <div class="show-settings-row">
        <label class="pane-meta">
          <input
            type="checkbox"
            checked={autoAccept}
            onChange={(e) => setAutoAccept(e.currentTarget.checked)}
          />{' '}
          Auto-accept mobile requests
        </label>
        <label class="pane-meta">
          <input
            type="checkbox"
            checked={allowWriteIns}
            onChange={(e) => setAllowWriteIns(e.currentTarget.checked)}
          />{' '}
          Allow write-ins
        </label>
        <label class="pane-meta">
          <input
            type="checkbox"
            checked={allowKeyChange}
            onChange={(e) => setAllowKeyChange(e.currentTarget.checked)}
          />{' '}
          Allow key changes
        </label>
      </div>

      <div class="show-settings-row">
        <button type="submit" class="btn btn--xs btn--accent">
          Save Show Policies
        </button>
        {onRestartShow && (
          <>
            <button
              type="button"
              class="btn btn--xs"
              onClick={() => {
                onRestartShow(false)
                onClose?.()
              }}
            >
              Restart (Keep History)
            </button>
            <button
              type="button"
              class="btn btn--xs btn--danger"
              onClick={() => {
                if (!confirmResetClear) {
                  setConfirmResetClear(true)
                  return
                }
                setConfirmResetClear(false)
                onRestartShow(true)
                onClose?.()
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
