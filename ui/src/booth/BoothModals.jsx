import { useEffect, useRef, useState } from 'preact/hooks'
import { attachLightDismissFallback } from '../shared/dialog.js'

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
  const [busy, setBusy] = useState(false)
  const [confirmClearPat, setConfirmClearPat] = useState(false)
  const [refreshTick, setRefreshTick] = useState(0)

  useEffect(() => {
    if (!confirmClearPat) return undefined
    const t = setTimeout(() => setConfirmClearPat(false), 4000)
    return () => clearTimeout(t)
  }, [confirmClearPat])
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
    let cancelled = false
    Promise.all([onListEvents?.(), onListSongbooks?.()])
      .then(([evts, sbs]) => {
        if (cancelled) return
        if (Array.isArray(evts)) setEvents(evts)
        if (Array.isArray(sbs)) {
          setSongbooks(sbs)
          if (sbs[0]?.id) setSelectedSongbook((prev) => prev || sbs[0].id)
        }
      })
      .catch((err) => {
        if (!cancelled) setErrorMsg((prev) => prev || String(err))
      })
    return () => {
      cancelled = true
    }
  }, [open, patConfigured, refreshTick])

  const handleSave = async (e) => {
    e.preventDefault()
    if (busy || !patInput.trim()) return
    setBusy(true)
    setErrorMsg('')
    setStatusMsg('')
    try {
      await onSavePat(patInput.trim())
      setPatInput('')
      if (onValidatePat) {
        const check = await onValidatePat()
        if (check?.valid) {
          setStatusMsg(check.message)
          setRefreshTick((n) => n + 1)
        } else if (check?.message) {
          setErrorMsg(check.message)
        }
      } else {
        setStatusMsg('PAT saved securely to OS Keyring.')
      }
    } catch (err) {
      setErrorMsg(String(err))
    } finally {
      setBusy(false)
    }
  }

  const handleCreateEvent = async (e) => {
    e.preventDefault()
    if (busy || !newEventName.trim() || !selectedSongbook || !onCreateEvent) return
    setBusy(true)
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
    } finally {
      setBusy(false)
    }
  }

  const handlePull = async () => {
    if (busy || !selectedSongbook || !onPullSongbook) return
    setBusy(true)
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
    } finally {
      setBusy(false)
    }
  }

  const handleUpload = async () => {
    if (busy || !selectedSongbook) return
    setBusy(true)
    setErrorMsg('')
    setStatusMsg('Uploading local library manifest to micup.live...')
    try {
      const sbName = songbooks.find((s) => s.id === selectedSongbook)?.name ?? null
      const job = await onSyncSongbook(selectedSongbook, sbName, pruneMissing)
      setStatusMsg(`Catalog sync complete (${job?.status ?? 'done'}).`)
    } catch (err) {
      setStatusMsg('')
      setErrorMsg(String(err))
    } finally {
      setBusy(false)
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
            <button type="submit" class="btn btn--accent btn--sm" disabled={busy}>
              Save PAT
            </button>
            {patConfigured && (
              <button
                type="button"
                class="btn btn--danger btn--sm"
                disabled={busy}
                onClick={async () => {
                  if (!confirmClearPat) {
                    setConfirmClearPat(true)
                    return
                  }
                  setConfirmClearPat(false)
                  setBusy(true)
                  setErrorMsg('')
                  try {
                    await onClearPat?.()
                    setEvents([])
                    setSongbooks([])
                    setSelectedSongbook('')
                    setStatusMsg('PAT cleared from OS Keyring.')
                  } catch (err) {
                    setErrorMsg(String(err))
                  } finally {
                    setBusy(false)
                  }
                }}
              >
                {confirmClearPat ? 'Confirm Clear?' : 'Clear'}
              </button>
            )}
          </div>
        </form>

        {patConfigured && (
          <>
            <div class="stack-form dialog-section">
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
                        disabled={busy}
                        onClick={async () => {
                          setBusy(true)
                          setErrorMsg('')
                          try {
                            await onAttachEvent(ev)
                            onClose()
                          } catch (err) {
                            setErrorMsg(String(err))
                          } finally {
                            setBusy(false)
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

            <div class="stack-form dialog-section">
              <label for="songbook-select" class="field-label">
                Sync Local Library to Cloud Songbook
              </label>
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
              <div class="dialog-actions">
                {onLinkSongbook && (
                  <button
                    type="button"
                    class="btn btn--sm"
                    disabled={busy || !selectedSongbook}
                    onClick={async () => {
                      const sb = songbooks.find((s) => s.id === selectedSongbook)
                      if (!sb) return
                      setBusy(true)
                      setErrorMsg('')
                      setStatusMsg('')
                      try {
                        await onLinkSongbook(sb.id, sb.name)
                        setStatusMsg(`Linked local library to "${sb.name}".`)
                      } catch (err) {
                        setErrorMsg(`Link failed: ${String(err)}`)
                      } finally {
                        setBusy(false)
                      }
                    }}
                  >
                    Link to Library
                  </button>
                )}
                {linkedSongbook && onUnlinkSongbook && (
                  <button
                    type="button"
                    class="btn btn--sm btn--danger"
                    disabled={busy}
                    onClick={async () => {
                      setBusy(true)
                      setErrorMsg('')
                      setStatusMsg('')
                      try {
                        await onUnlinkSongbook()
                        setStatusMsg('Detached linked songbook.')
                      } catch (err) {
                        setErrorMsg(`Detach failed: ${String(err)}`)
                      } finally {
                        setBusy(false)
                      }
                    }}
                  >
                    Detach
                  </button>
                )}
                <button
                  type="button"
                  class="btn btn--accent btn--sm"
                  disabled={busy || !selectedSongbook}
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
              <form class="stack-form dialog-section" onSubmit={handleCreateEvent}>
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
                    disabled={busy || !selectedSongbook || !newEventName.trim()}
                  >
                    Create
                  </button>
                </div>
              </form>
            )}

            {onPullSongbook && (
              <div class="stack-form dialog-section">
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
                    disabled={busy || !selectedSongbook}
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
