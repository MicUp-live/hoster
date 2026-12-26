import { useEffect, useRef, useState } from 'preact/hooks'
import { attachLightDismissFallback } from '../shared/dialog.js'

export function WalkupDialog({ open, initialTrack, tonightSingers = [], onClose, onSubmit }) {
  const dialogRef = useRef(null)
  const [singerName, setSingerName] = useState('')
  const [songTitle, setSongTitle] = useState('')
  const [songArtist, setSongArtist] = useState('')
  const [keyChange, setKeyChange] = useState(0)
  const [tempoRatio, setTempoRatio] = useState(1.0)
  const [multiplexMode, setMultiplexMode] = useState('stereo')
  const [notes, setNotes] = useState('')

  useEffect(() => {
    if (open) {
      setSongTitle(initialTrack?.title ?? '')
      setSongArtist(initialTrack?.artist ?? '')
      setKeyChange(initialTrack?.key_change ?? 0)
      setTempoRatio(initialTrack?.tempo_ratio ?? 1.0)
      setMultiplexMode(initialTrack?.multiplex_mode ?? 'stereo')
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
      tempo_ratio: Number(tempoRatio) || 1.0,
      multiplex_mode: multiplexMode || 'stereo',
      notes: notes.trim(),
    })
    setSingerName('')
    setNotes('')
    setKeyChange(0)
    setTempoRatio(1.0)
    setMultiplexMode('stereo')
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
          list="tonight-singers-list"
          required
          value={singerName}
          onInput={(e) => setSingerName(e.currentTarget.value)}
        />
        <datalist id="tonight-singers-list">
          {tonightSingers.map((name) => (
            <option key={name} value={name} />
          ))}
        </datalist>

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

export function SyncDialog({
  open,
  patConfigured,
  linkedSongbook = null,
  onClose,
  onSavePat,
  onValidatePat,
  onClearPat,
  onListEvents,
  onAttachEvent,
  onCreateEvent,
  onListSongbooks,
  onLinkSongbook,
  onUnlinkSongbook,
  onSyncSongbook,
  onPullSongbook,
}) {
  const dialogRef = useRef(null)
  const [patInput, setPatInput] = useState('')
  const [errorMsg, setErrorMsg] = useState('')
  const [statusMsg, setStatusMsg] = useState('')
  const [events, setEvents] = useState([])
  const [songbooks, setSongbooks] = useState([])
  const [selectedSongbook, setSelectedSongbook] = useState('')
  const [pruneMissing, setPruneMissing] = useState(false)
  const [newEventName, setNewEventName] = useState('')
  const [newEventVenue, setNewEventVenue] = useState('')
  const [remotePrefix, setRemotePrefix] = useState(linkedSongbook?.remote_prefix ?? '')
  const [localPrefix, setLocalPrefix] = useState(linkedSongbook?.local_prefix ?? '')

  useEffect(() => {
    if (linkedSongbook?.songbook_id) {
      setSelectedSongbook((prev) => prev || linkedSongbook.songbook_id)
    }
    if (linkedSongbook?.remote_prefix) setRemotePrefix((p) => p || linkedSongbook.remote_prefix)
    if (linkedSongbook?.local_prefix) setLocalPrefix((p) => p || linkedSongbook.local_prefix)
  }, [linkedSongbook])

  useEffect(() => {
    const dialog = dialogRef.current
    if (!dialog) return
    const detach = attachLightDismissFallback(dialog)
    if (open && !dialog.open) {
      setErrorMsg('')
      setStatusMsg('')
      dialog.showModal()
    } else if (!open && dialog.open) {
      dialog.close()
    }
    return detach
  }, [open])

  useEffect(() => {
    if (!open || !patConfigured) return
    Promise.all([onListEvents?.(), onListSongbooks?.()])
      .then(([evts, sbs]) => {
        if (Array.isArray(evts)) setEvents(evts)
        if (Array.isArray(sbs)) {
          setSongbooks(sbs)
          if (sbs[0]?.id) setSelectedSongbook((prev) => prev || sbs[0].id)
        }
      })
      .catch((err) => setErrorMsg(String(err)))
  }, [open, patConfigured])

  const handleSave = async (e) => {
    e.preventDefault()
    if (!patInput.trim()) return
    setErrorMsg('')
    try {
      await onSavePat(patInput.trim())
      setPatInput('')
      if (onValidatePat) {
        const check = await onValidatePat()
        if (check?.valid) {
          setStatusMsg(check.message)
        } else if (check?.message) {
          setErrorMsg(check.message)
        }
      } else {
        setStatusMsg('PAT saved securely to OS Keyring.')
      }
    } catch (err) {
      setErrorMsg(String(err))
    }
  }

  const handleCreateEvent = async (e) => {
    e.preventDefault()
    if (!newEventName.trim() || !selectedSongbook || !onCreateEvent) return
    setErrorMsg('')
    setStatusMsg('Creating cloud event on micup.live...')
    try {
      await onCreateEvent(newEventName.trim(), newEventVenue.trim(), selectedSongbook)
      setNewEventName('')
      setNewEventVenue('')
      onClose()
    } catch (err) {
      setStatusMsg('')
      setErrorMsg(String(err))
    }
  }

  const handlePull = async () => {
    if (!selectedSongbook || !onPullSongbook) return
    setErrorMsg('')
    setStatusMsg('Pulling cloud songbook songs to local library...')
    try {
      const report = await onPullSongbook(selectedSongbook, remotePrefix.trim(), localPrefix.trim())
      setStatusMsg(
        `Pulled ${report?.imported ?? 0} tracks (${report?.remapped ?? 0} paths remapped).`
      )
    } catch (err) {
      setStatusMsg('')
      setErrorMsg(String(err))
    }
  }

  const handleUpload = async () => {
    if (!selectedSongbook) return
    setErrorMsg('')
    setStatusMsg('Uploading local library manifest to micup.live...')
    try {
      const sbName = songbooks.find((s) => s.id === selectedSongbook)?.name ?? null
      const job = await onSyncSongbook(selectedSongbook, sbName, pruneMissing)
      setStatusMsg(`Catalog sync complete (${job?.status ?? 'done'}).`)
    } catch (err) {
      setStatusMsg('')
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
      <div class="dialog-form">
        <header class="dialog-header">
          <h2 id="sync-dialog-title" class="pane-title">
            micup.live Cloud &amp; Songbook Sync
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
        {statusMsg && <p class="pane-meta">{statusMsg}</p>}

        <form class="stack-form" onSubmit={handleSave}>
          <label for="pat-token-input" class="field-label">
            Personal Access Token (`mk_live_...`)
          </label>
          <div class="inline-form">
            <input
              id="pat-token-input"
              class="field-input"
              type="password"
              autocomplete="off"
              placeholder="mk_live_..."
              value={patInput}
              onInput={(e) => setPatInput(e.currentTarget.value)}
            />
            <button type="submit" class="btn btn--accent btn--sm">
              Save PAT
            </button>
            {patConfigured && (
              <button type="button" class="btn btn--danger btn--sm" onClick={onClearPat}>
                Clear
              </button>
            )}
          </div>
        </form>

        {patConfigured && (
          <>
            <div class="stack-form">
              <span class="field-label">Attach Live micup.live Event</span>
              {events.length === 0 ? (
                <p class="pane-meta">No active cloud events found.</p>
              ) : (
                <ul class="roots-list">
                  {events.map((ev) => (
                    <li key={ev.id} class="root-item">
                      <span>
                        <strong>{ev.name}</strong> · {ev.join_code}
                      </span>
                      <button
                        type="button"
                        class="btn btn--sm btn--go"
                        onClick={async () => {
                          try {
                            await onAttachEvent(ev)
                            onClose()
                          } catch (err) {
                            setErrorMsg(String(err))
                          }
                        }}
                      >
                        Attach Show
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </div>

            <div class="stack-form">
              <label for="songbook-select" class="field-label">
                Sync Local Library to Cloud Songbook
              </label>
              <div class="inline-form">
                <select
                  id="songbook-select"
                  class="field-select"
                  value={selectedSongbook}
                  onChange={(e) => setSelectedSongbook(e.currentTarget.value)}
                >
                  {songbooks.map((sb) => (
                    <option key={sb.id} value={sb.id}>
                      {sb.name} ({sb.song_count} songs)
                    </option>
                  ))}
                </select>
                {onLinkSongbook && (
                  <button
                    type="button"
                    class="btn btn--sm"
                    disabled={!selectedSongbook}
                    onClick={async () => {
                      const sb = songbooks.find((s) => s.id === selectedSongbook)
                      if (!sb) return
                      await onLinkSongbook(sb.id, sb.name)
                      setStatusMsg(`Linked local library to "${sb.name}".`)
                    }}
                  >
                    Link to Library
                  </button>
                )}
                {linkedSongbook && onUnlinkSongbook && (
                  <button
                    type="button"
                    class="btn btn--sm btn--danger"
                    onClick={async () => {
                      await onUnlinkSongbook()
                      setStatusMsg('Detached linked songbook.')
                    }}
                  >
                    Detach
                  </button>
                )}
                <button
                  type="button"
                  class="btn btn--accent btn--sm"
                  disabled={!selectedSongbook}
                  onClick={handleUpload}
                >
                  Sync Catalog
                </button>
              </div>
              <label class="pane-meta">
                <input
                  type="checkbox"
                  checked={pruneMissing}
                  onChange={(e) => setPruneMissing(e.currentTarget.checked)}
                />{' '}
                Prune missing tracks on cloud (replacement sync)
              </label>
            </div>

            {onCreateEvent && (
              <form class="stack-form" onSubmit={handleCreateEvent}>
                <span class="field-label">Create New Cloud Event</span>
                <div class="inline-form">
                  <input
                    class="field-input"
                    type="text"
                    placeholder="Event name (e.g. Saturday Night)"
                    value={newEventName}
                    onInput={(e) => setNewEventName(e.currentTarget.value)}
                  />
                  <input
                    class="field-input"
                    type="text"
                    placeholder="Venue (optional)"
                    value={newEventVenue}
                    onInput={(e) => setNewEventVenue(e.currentTarget.value)}
                  />
                  <button
                    type="submit"
                    class="btn btn--go btn--sm"
                    disabled={!selectedSongbook || !newEventName.trim()}
                  >
                    Create
                  </button>
                </div>
              </form>
            )}

            {onPullSongbook && (
              <div class="stack-form">
                <span class="field-label">Pull Cloud Songbook (Secondary Booth Laptop)</span>
                <div class="inline-form">
                  <input
                    class="field-input"
                    type="text"
                    placeholder="Remote prefix (e.g. D:/Karaoke)"
                    value={remotePrefix}
                    onInput={(e) => setRemotePrefix(e.currentTarget.value)}
                  />
                  <input
                    class="field-input"
                    type="text"
                    placeholder="Local prefix (e.g. /Volumes/Karaoke)"
                    value={localPrefix}
                    onInput={(e) => setLocalPrefix(e.currentTarget.value)}
                  />
                  <button
                    type="button"
                    class="btn btn--sm"
                    disabled={!selectedSongbook}
                    onClick={handlePull}
                  >
                    Pull Songs
                  </button>
                </div>
              </div>
            )}
          </>
        )}
      </div>
    </dialog>
  )
}
