import { useEffect, useRef, useState } from 'preact/hooks'
import { LibraryPane } from './LibraryPane.jsx'
import { DECLINE_REASON_PRESETS } from './queueHelpers.js'

export function IntakePane({
  activeTab,
  onSelectTab,
  stagingQueue = [],
  onTriageStaging,
  tonightSingers = [],
  walkupDraftTrack = null,
  onSubmitWalkup,
  libraryProps,
}) {
  const singerInputRef = useRef(null)
  const [rejectReasons, setRejectReasons] = useState({})
  const [singerName, setSingerName] = useState('')
  const [songTitle, setSongTitle] = useState('')
  const [songArtist, setSongArtist] = useState('')
  const [keyChange, setKeyChange] = useState(0)
  const [tempoRatio, setTempoRatio] = useState(1.0)
  const [multiplexMode, setMultiplexMode] = useState('stereo')
  const [notes, setNotes] = useState('')
  const [submitting, setSubmitting] = useState(false)
  const submittingRef = useRef(false)

  useEffect(() => {
    if (walkupDraftTrack) {
      setSongTitle(walkupDraftTrack.title ?? '')
      setSongArtist(walkupDraftTrack.artist ?? '')
      setKeyChange(walkupDraftTrack.key_change ?? 0)
      setTempoRatio(Number((walkupDraftTrack.tempo_ratio ?? 1.0).toFixed(2)))
      setMultiplexMode(walkupDraftTrack.multiplex_mode ?? 'stereo')
    }
  }, [walkupDraftTrack])

  useEffect(() => {
    if (activeTab === 'walkup') {
      singerInputRef.current?.focus()
    }
  }, [activeTab, walkupDraftTrack])

  const handleWalkupSubmit = async (e) => {
    e.preventDefault()
    if (submittingRef.current || submitting || !singerName.trim() || !songTitle.trim()) return
    submittingRef.current = true
    setSubmitting(true)
    try {
      await onSubmitWalkup?.({
        singer_name: singerName.trim(),
        song_title: songTitle.trim(),
        song_artist: songArtist.trim(),
        track_id: walkupDraftTrack?.track_id ?? null,
        song_id: walkupDraftTrack?.song_id ?? '',
        key_change: Number(keyChange) || 0,
        tempo_ratio: Number(tempoRatio) || 1.0,
        multiplex_mode: multiplexMode || 'stereo',
        notes: notes.trim(),
      })
      setSingerName('')
      setSongTitle('')
      setSongArtist('')
      setKeyChange(0)
      setTempoRatio(1.0)
      setMultiplexMode('stereo')
      setNotes('')
      onSelectTab?.('songbook')
    } catch {
      // Keep draft fields intact so the KJ can retry without re-typing.
    } finally {
      submittingRef.current = false
      setSubmitting(false)
    }
  }

  const tabs = ['songbook', 'requests', 'walkup']
  const handleTabKeyDown = (e) => {
    const idx = tabs.indexOf(activeTab)
    if (e.key === 'ArrowRight') {
      e.preventDefault()
      onSelectTab?.(tabs[(idx + 1) % tabs.length])
    } else if (e.key === 'ArrowLeft') {
      e.preventDefault()
      onSelectTab?.(tabs[(idx - 1 + tabs.length) % tabs.length])
    }
  }

  return (
    <section class="booth-pane sticker-card" aria-label="Requests, Songbook, and Walk-Ups">
      <div class="intake-tabs" role="tablist" aria-label="Intake mode" onKeyDown={handleTabKeyDown}>
        <button
          id="tab-songbook"
          type="button"
          role="tab"
          aria-selected={activeTab === 'songbook'}
          aria-controls="panel-songbook"
          class={activeTab === 'songbook' ? 'btn btn--sm btn--accent intake-tab-btn' : 'btn btn--sm intake-tab-btn'}
          onClick={() => onSelectTab?.('songbook')}
        >
          Songbook
        </button>
        <button
          id="tab-requests"
          type="button"
          role="tab"
          aria-selected={activeTab === 'requests'}
          aria-controls="panel-requests"
          class={
            activeTab === 'requests'
              ? 'btn btn--sm btn--accent intake-tab-btn'
              : stagingQueue.length > 0
                ? 'btn btn--sm btn--go intake-tab-btn'
                : 'btn btn--sm intake-tab-btn'
          }
          onClick={() => onSelectTab?.('requests')}
        >
          Requests ({stagingQueue.length})
        </button>
        <button
          id="tab-walkup"
          type="button"
          role="tab"
          aria-selected={activeTab === 'walkup'}
          aria-controls="panel-walkup"
          class={activeTab === 'walkup' ? 'btn btn--sm btn--accent intake-tab-btn' : 'btn btn--sm intake-tab-btn'}
          onClick={() => onSelectTab?.('walkup')}
        >
          + Walk-Up
        </button>
      </div>

      {activeTab === 'songbook' && (
        <div id="panel-songbook" role="tabpanel" aria-labelledby="tab-songbook" class="booth-pane-embedded">
          <LibraryPane {...libraryProps} embedded />
        </div>
      )}

      {activeTab === 'requests' && (
        <div id="panel-requests" role="tabpanel" aria-labelledby="tab-requests" class="pane-scroll">
          {stagingQueue.length === 0 ? (
            <p class="empty-state">No pending mobile QR requests in the staging inbox.</p>
          ) : (
            <ul class="queue-list">
              {stagingQueue.map((item) => (
                <li key={item.id} class="queue-card">
                  <div class="queue-card-main">
                    <strong class="singer-name">{item.singer_name}</strong>
                    <p class="song-line">
                      {item.song_title} — <span class="muted">{item.song_artist}</span>
                    </p>
                    <div class="decline-presets">
                      {DECLINE_REASON_PRESETS.map((preset) => (
                        <button
                          key={preset}
                          type="button"
                          class="btn btn--xs"
                          onClick={() =>
                            setRejectReasons((prev) => ({ ...prev, [item.id]: preset }))
                          }
                        >
                          {preset}
                        </button>
                      ))}
                    </div>
                  </div>
                  <div class="queue-card-actions">
                    <input
                      class="field-input field-input--compact"
                      type="text"
                      aria-label={`Decline reason for ${item.singer_name}`}
                      placeholder="Decline reason (optional)"
                      value={rejectReasons[item.id] ?? ''}
                      onInput={(e) =>
                        setRejectReasons((prev) => ({
                          ...prev,
                          [item.id]: e.currentTarget.value,
                        }))
                      }
                    />
                    <button
                      type="button"
                      class="btn btn--xs btn--go"
                      onClick={() => onTriageStaging?.(item.id, true, null)}
                    >
                      Accept
                    </button>
                    <button
                      type="button"
                      class="btn btn--xs btn--danger"
                      onClick={() =>
                        onTriageStaging?.(item.id, false, rejectReasons[item.id] ?? '')
                      }
                    >
                      Decline
                    </button>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}

      {activeTab === 'walkup' && (
        <div id="panel-walkup" role="tabpanel" aria-labelledby="tab-walkup" class="pane-scroll">
          <form class="stack-form" onSubmit={handleWalkupSubmit}>
            <label for="walkup-singer" class="field-label">
              Singer Name
            </label>
            <input
              ref={singerInputRef}
              id="walkup-singer"
              class="field-input"
              type="text"
              list="tonight-singers-list"
              required
              placeholder="Singer name (autocompletes tonight's singers)"
              value={singerName}
              onInput={(e) => setSingerName(e.currentTarget.value)}
            />
            <datalist id="tonight-singers-list">
              {tonightSingers.map((name) => (
                <option key={name} value={name} />
              ))}
            </datalist>

            <div class="inline-form">
              <div class="stack-form" style={{ flex: 1 }}>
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
              </div>
              <div class="stack-form" style={{ flex: 1 }}>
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
              </div>
            </div>

            <div class="inline-form">
              <label class="dsp-group">
                <span class="dsp-label">KEY</span>
                <input
                  id="walkup-key"
                  class="field-input field-input--compact"
                  type="number"
                  min="-6"
                  max="6"
                  value={keyChange}
                  onInput={(e) => setKeyChange(Number(e.currentTarget.value))}
                />
              </label>
              <label class="dsp-group">
                <span class="dsp-label">TEMPO</span>
                <input
                  id="walkup-tempo"
                  class="field-input field-input--compact"
                  type="number"
                  min="0.8"
                  max="1.2"
                  step="0.01"
                  value={tempoRatio}
                  onInput={(e) => setTempoRatio(Number(e.currentTarget.value))}
                />
              </label>
              <label class="dsp-group">
                <span class="dsp-label">MUX</span>
                <select
                  class="field-select field-select--compact"
                  aria-label="Walk-up multiplex mode"
                  value={multiplexMode}
                  onChange={(e) => setMultiplexMode(e.currentTarget.value)}
                >
                  <option value="stereo">Stereo</option>
                  <option value="left_mono">Left Mono</option>
                  <option value="right_mono">Right Mono</option>
                </select>
              </label>
            </div>

            <label for="walkup-notes" class="field-label">
              Private Booth Note (never shown on Stage TV)
            </label>
            <input
              id="walkup-notes"
              class="field-input"
              type="text"
              placeholder="Optional booth note..."
              value={notes}
              onInput={(e) => setNotes(e.currentTarget.value)}
            />

            <button type="submit" class="btn btn--accent" disabled={submitting}>
              {submitting ? 'Adding...' : 'Add Walk-Up to Queue'}
            </button>
          </form>
        </div>
      )}
    </section>
  )
}
