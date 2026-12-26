import { useEffect, useRef, useState } from 'preact/hooks'
import { attachLightDismissFallback } from '../shared/dialog.js'

export function WalkupDialog({ open, initialTrack, onClose, onSubmit }) {
  const dialogRef = useRef(null)
  const [singerName, setSingerName] = useState('')
  const [songTitle, setSongTitle] = useState('')
  const [songArtist, setSongArtist] = useState('')
  const [keyChange, setKeyChange] = useState(0)
  const [notes, setNotes] = useState('')

  useEffect(() => {
    if (open) {
      setSongTitle(initialTrack?.title ?? '')
      setSongArtist(initialTrack?.artist ?? '')
    }
  }, [open, initialTrack])

  useEffect(() => {
    const dialog = dialogRef.current
    if (!dialog) return
    const detach = attachLightDismissFallback(dialog)
    if (open && !dialog.open) {
      dialog.showModal()
    } else if (!open && dialog.open) {
      dialog.close()
    }
    return detach
  }, [open])

  const handleSubmit = (e) => {
    e.preventDefault()
    if (!singerName.trim() || !songTitle.trim()) return
    onSubmit({
      singer_name: singerName.trim(),
      song_title: songTitle.trim(),
      song_artist: songArtist.trim(),
      track_id: initialTrack?.track_id ?? null,
      song_id: initialTrack?.song_id ?? '',
      key_change: Number(keyChange) || 0,
      notes: notes.trim(),
    })
    setSingerName('')
    setNotes('')
    setKeyChange(0)
    onClose()
  }

  return (
    <dialog
      ref={dialogRef}
      class="booth-dialog"
      closedby="any"
      aria-labelledby="walkup-dialog-title"
      onClose={onClose}
    >
      <form class="dialog-form" onSubmit={handleSubmit}>
        <header class="dialog-header">
          <h2 id="walkup-dialog-title" class="pane-title">
            Add Walk-Up Singer
          </h2>
          <button type="button" class="btn btn--sm" onClick={onClose}>
            Close
          </button>
        </header>

        <label for="walkup-singer" class="field-label">
          Singer Name
        </label>
        <input
          id="walkup-singer"
          class="field-input"
          type="text"
          required
          value={singerName}
          onInput={(e) => setSingerName(e.currentTarget.value)}
        />

        <label for="walkup-title" class="field-label">
          Song Title
        </label>
        <input
          id="walkup-title"
          class="field-input"
          type="text"
          required
          value={songTitle}
          onInput={(e) => setSongTitle(e.currentTarget.value)}
        />

        <label for="walkup-artist" class="field-label">
          Artist
        </label>
        <input
          id="walkup-artist"
          class="field-input"
          type="text"
          value={songArtist}
          onInput={(e) => setSongArtist(e.currentTarget.value)}
        />

        <label for="walkup-key" class="field-label">
          Key Change (-6 to +6 semitones)
        </label>
        <input
          id="walkup-key"
          class="field-input"
          type="number"
          min="-6"
          max="6"
          value={keyChange}
          onInput={(e) => setKeyChange(Number(e.currentTarget.value))}
        />

        <label for="walkup-notes" class="field-label">
          Private Booth Note (never shown on Stage TV)
        </label>
        <input
          id="walkup-notes"
          class="field-input"
          type="text"
          value={notes}
          onInput={(e) => setNotes(e.currentTarget.value)}
        />

        <footer class="dialog-footer">
          <button type="button" class="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" class="btn btn--accent">
            Add to Queue
          </button>
        </footer>
      </form>
    </dialog>
  )
}

export function SyncDialog({ open, patConfigured, onClose, onSavePat, onClearPat }) {
  const dialogRef = useRef(null)
  const [patInput, setPatInput] = useState('')
  const [errorMsg, setErrorMsg] = useState('')

  useEffect(() => {
    const dialog = dialogRef.current
    if (!dialog) return
    const detach = attachLightDismissFallback(dialog)
    if (open && !dialog.open) {
      setErrorMsg('')
      dialog.showModal()
    } else if (!open && dialog.open) {
      dialog.close()
    }
    return detach
  }, [open])

  const handleSave = async (e) => {
    e.preventDefault()
    if (!patInput.trim()) return
    setErrorMsg('')
    try {
      await onSavePat(patInput.trim())
      setPatInput('')
      onClose()
    } catch (err) {
      setErrorMsg(String(err))
    }
  }

  return (
    <dialog
      ref={dialogRef}
      class="booth-dialog"
      closedby="any"
      aria-labelledby="sync-dialog-title"
      onClose={onClose}
    >
      <form class="dialog-form" onSubmit={handleSave}>
        <header class="dialog-header">
          <h2 id="sync-dialog-title" class="pane-title">
            micup.live Cloud Sync
          </h2>
          <button type="button" class="btn btn--sm" onClick={onClose}>
            Close
          </button>
        </header>

        <p class="pane-meta">
          Status: {patConfigured ? 'PAT stored in OS Keyring' : 'Offline — No PAT configured'}
        </p>

        {errorMsg && (
          <p class="dialog-error" role="alert">
            {errorMsg}
          </p>
        )}

        <label for="pat-token-input" class="field-label">
          Personal Access Token (`mk_live_...`)
        </label>
        <input
          id="pat-token-input"
          class="field-input"
          type="password"
          autocomplete="off"
          placeholder="mk_live_..."
          value={patInput}
          onInput={(e) => setPatInput(e.currentTarget.value)}
        />

        <footer class="dialog-footer">
          {patConfigured && (
            <button type="button" class="btn btn--danger" onClick={onClearPat}>
              Disconnect PAT
            </button>
          )}
          <button type="submit" class="btn btn--accent">
            Save PAT to Keyring
          </button>
        </footer>
      </form>
    </dialog>
  )
}
