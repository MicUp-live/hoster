import { useEffect, useState } from 'preact/hooks'
import { isImeComposing } from '../shared/shortcuts.js'
import {
  computeWaitTimesMs,
  formatDurationMs,
  formatWaitLabel,
  getTrackStatus,
} from './queueHelpers.js'
import { DeclineInlineForm, ShowSettingsPanel } from './ShowSettingsPanel.jsx'

export function QueuePane({
  show,
  queue,
  history,
  conflict,
  queueTrackMeta = {},
  activePtsMs = 0,
  previewQueueItemId = null,
  onCreateOfflineShow,
  onEditItem,
  onListTrackVersions,
  onSwapVersion,
  onReorderIds,
  onSetShowStatus,
  onLoadShowSettings,
  onSaveShowSettings,
  onRestartShow,
  onDetachShow,
  onUpdateAnnouncement,
  onCallToStage,
  onDeclineItem,
  onPreviewItem,
  onStartLinkTrack,
  onDeferThree,
  onStepItemKey,
  onMoveItem,
  onRemoveItem,
  onRequeueHistory,
  onResolveConflict,
  onLaunchExternalVideo,
  onFinishExternalVideo,
}) {
  const [announcementDraft, setAnnouncementDraft] = useState(show?.announcement ?? '')
  const [showHistory, setShowHistory] = useState(false)
  const [offlineFormOpen, setOfflineFormOpen] = useState(false)
  const [showNameDraft, setShowNameDraft] = useState('Karaoke Night')
  const [venueDraft, setVenueDraft] = useState('')
  const [editingId, setEditingId] = useState(null)
  const [editDraft, setEditDraft] = useState({ singer_name: '', song_title: '', song_artist: '', notes: '' })
  const [versionMenuId, setVersionMenuId] = useState(null)
  const [versionOptions, setVersionOptions] = useState([])
  const [decliningId, setDecliningId] = useState(null)
  const [settingsOpen, setSettingsOpen] = useState(false)
  const [expandedRowId, setExpandedRowId] = useState(null)
  const [dragIdx, setDragIdx] = useState(null)
  const [confirmEnd, setConfirmEnd] = useState(false)
  const [confirmDetach, setConfirmDetach] = useState(false)
  const [copiedJoin, setCopiedJoin] = useState(false)
  const [confirmRemoveId, setConfirmRemoveId] = useState(null)

  useEffect(() => {
    if (!confirmEnd && !confirmDetach && !confirmRemoveId && !copiedJoin) return
    const timer = setTimeout(() => { setConfirmEnd(false); setConfirmDetach(false); setConfirmRemoveId(null); setCopiedJoin(false) }, 3500)
    return () => clearTimeout(timer)
  }, [confirmEnd, confirmDetach, confirmRemoveId, copiedJoin])

  const waitTimesMs = computeWaitTimesMs(queue, queueTrackMeta, activePtsMs)
  useEffect(() => { setAnnouncementDraft(show?.announcement ?? '') }, [show?.id, show?.announcement])
  useEffect(() => { setSettingsOpen(false) }, [show?.id])
  const handleAnnouncementSubmit = (e) => { e.preventDefault(); if (show) onUpdateAnnouncement(announcementDraft) }

  return (
    <section class="booth-pane sticker-card" aria-label="Queue and Show Controls">
      <div class="pane-header">
        <div>
          <h2 class="pane-title">{show ? show.name : 'No Active Show'}</h2>
          <p class="pane-meta">
            {show
              ? `${show.mode === 'connected' ? `Connected micup.live (${show.join_code ?? 'LIVE'}) · R${show.current_round ?? 1}` : 'Offline Manual'} · ${show.rotation_mode} · ${show.status} · ${queue.length} waiting · ${history.length} sung`
              : 'Launch an air-gapped Offline Show or connect to micup.live'}
          </p>
        </div>
        <div class="pane-header-actions">
          {show?.mode === 'connected' && show.join_code && (
            <button type="button" class="btn btn--xs" title={`Copy https://micup.live/e/${show.join_code}`} onClick={() => { navigator.clipboard?.writeText(`https://micup.live/e/${show.join_code}`).catch(() => {}); setCopiedJoin(true) }}>
              {copiedJoin ? 'Copied!' : `${show.join_code} ⧉`}
            </button>
          )}
          {!show ? (
            <button
              type="button"
              class="btn btn--accent btn--sm"
              onClick={() => setOfflineFormOpen((v) => !v)}
            >
              Start Offline Show
            </button>
          ) : (
            <>
              <button
                type="button"
                class="btn btn--xs"
                onClick={() => onSetShowStatus(show.status === 'paused' ? 'active' : 'paused')}
              >
                {show.status === 'paused' ? 'Resume' : 'Pause'}
              </button>
              {show.mode === 'connected' && (
                <button
                  type="button"
                  class={settingsOpen ? 'btn btn--xs btn--accent' : 'btn btn--xs'}
                  onClick={() => setSettingsOpen((v) => !v)}
                >
                  Settings
                </button>
              )}
              {show.mode === 'connected' && onDetachShow && (
                <button
                  type="button"
                  class="btn btn--xs"
                  title="Disconnect locally without ending the show on micup.live"
                  onClick={() => { if (confirmDetach) { setConfirmDetach(false); onDetachShow() } else { setConfirmDetach(true) } }}
                >
                  {confirmDetach ? 'Confirm Detach?' : 'Detach'}
                </button>
              )}
              <button
                type="button"
                class="btn btn--xs btn--danger"
                onClick={() => {
                  if (confirmEnd) {
                    setConfirmEnd(false)
                    onSetShowStatus('ended')
                  } else {
                    setConfirmEnd(true)
                  }
                }}
              >
                {confirmEnd ? 'Confirm End?' : 'End'}
              </button>
            </>
          )}
          <button
            type="button"
            class="btn btn--xs"
            onClick={() => setShowHistory((v) => !v)}
          >
            {showHistory ? `Queue (${queue.length})` : `History (${history.length})`}
          </button>
        </div>
      </div>

      {!show && offlineFormOpen && (
        <form
          class="inline-form"
          onSubmit={(e) => {
            e.preventDefault()
            onCreateOfflineShow(showNameDraft, venueDraft)
            setOfflineFormOpen(false)
          }}
        >
          <input
            class="field-input"
            type="text"
            aria-label="Show name"
            placeholder="Show name (e.g. Friday Karaoke)"
            value={showNameDraft}
            onInput={(e) => setShowNameDraft(e.currentTarget.value)}
            required
          />
          <input
            class="field-input"
            type="text"
            aria-label="Venue name"
            placeholder="Venue (optional)"
            value={venueDraft}
            onInput={(e) => setVenueDraft(e.currentTarget.value)}
          />
          <button type="submit" class="btn btn--accent btn--sm">
            Launch
          </button>
        </form>
      )}

      {conflict && (
        <div class="conflict-banner" role="alert">
          <p class="conflict-text">
            Queue version conflict (cloud v{conflict.current_queue_version}). Choose resolution:
          </p>
          <div class="conflict-actions">
            <button
              type="button"
              class="btn btn--sm btn--go"
              onClick={() => onResolveConflict(conflict.seq, 'adopt_cloud')}
            >
              Adopt Cloud Order
            </button>
            <button
              type="button"
              class="btn btn--sm btn--accent"
              onClick={() => onResolveConflict(conflict.seq, 'keep_local')}
            >
              Keep Local Order
            </button>
          </div>
        </div>
      )}

      {show && show.mode === 'connected' && settingsOpen && (
        <ShowSettingsPanel
          key={show.id}
          showId={show.id}
          onLoadSettings={onLoadShowSettings}
          onSaveSettings={onSaveShowSettings}
          onRestartShow={onRestartShow}
          onClose={() => setSettingsOpen(false)}
        />
      )}

      {show && (
        <form class="announcement-bar" onSubmit={handleAnnouncementSubmit}>
          <label for="stage-announcement" class="sr-only">
            Stage TV announcement ticker
          </label>
          <input
            id="stage-announcement"
            class="field-input"
            type="text"
            placeholder="Stage TV ticker announcement..."
            value={announcementDraft}
            onInput={(e) => setAnnouncementDraft(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && isImeComposing(e)) {
                e.preventDefault()
              }
            }}
          />
          <button type="submit" class="btn btn--sm">
            Update Ticker
          </button>
        </form>
      )}

      <div class="pane-scroll">
        {!showHistory ? (
          queue.length === 0 ? (
            <p class="empty-state">Queue is empty. Press `/` to search or click `+ Walk-Up`.</p>
          ) : (
            <ol class="queue-list">
              {queue.map((item, idx) => {
                const isUpNext = item.status === 'up_next'
                const isPrepped = previewQueueItemId === item.id
                const stageLocked = idx < 3
                const keyBadge = item.key_change > 0 ? `+${item.key_change}` : `${item.key_change}`
                const trackStatus = getTrackStatus(item, queueTrackMeta)
                const meta = queueTrackMeta[item.id] ?? queueTrackMeta[String(item.id)]
                const isEditing = editingId === item.id
                const isPickingVersion = versionMenuId === item.id
                const isRowExpanded = expandedRowId === item.id
                return (
                  <li
                    key={item.id}
                    draggable
                    onDragStart={() => setDragIdx(idx)}
                    onDragEnd={() => setDragIdx(null)}
                    onDragOver={(e) => e.preventDefault()}
                    onDrop={() => {
                      if (dragIdx === null || dragIdx === idx || !onReorderIds) return
                      const ids = queue.map((q) => q.id)
                      const [moved] = ids.splice(dragIdx, 1)
                      ids.splice(idx, 0, moved)
                      setDragIdx(null)
                      onReorderIds(ids)
                    }}
                    class={isUpNext ? 'queue-card queue-card--onstage' : 'queue-card'}
                  >
                    <div class="queue-card-main">
                      <div class="queue-card-top">
                        <span class="mono-pill">#{idx + 1}</span>
                        {show?.mode === 'connected' && item.round > 0 && (
                          <span class="mono-pill" title={`Rotation Round ${item.round}`}>
                            R{item.round}
                          </span>
                        )}
                        <strong class="singer-name">{item.singer_name}</strong>
                        {isUpNext && <span class="status-chip status-chip--live">ON STAGE</span>}
                        {isPrepped && <span class="status-chip status-chip--lock">IN PREVIEW</span>}
                        {!isUpNext && stageLocked && (
                          <span class="status-chip status-chip--lock">LOCKED</span>
                        )}
                        {trackStatus === 'missing' && (
                          <span class="status-chip status-chip--warn">NO LOCAL FILE</span>
                        )}
                        {trackStatus === 'unavailable' && (
                          <span class="status-chip status-chip--warn">UNAVAILABLE</span>
                        )}
                        {item.key_change !== 0 && (
                          <span class="mono-pill">Key {keyBadge}</span>
                        )}
                        {item.tempo_ratio && Math.abs(item.tempo_ratio - 1.0) > 0.005 && (
                          <span class="mono-pill">{Number(item.tempo_ratio).toFixed(2)}x</span>
                        )}
                        {item.multiplex_mode && item.multiplex_mode !== 'stereo' && (
                          <span class="mono-pill">{item.multiplex_mode}</span>
                        )}
                        <span class="pane-meta">
                          {meta?.duration_ms ? `${formatDurationMs(meta.duration_ms)} · ` : ''}
                          {idx === 0 && isUpNext ? 'Now' : formatWaitLabel(waitTimesMs[idx])}
                        </span>
                      </div>
                      <p class="song-line">
                        {item.song_title} — <span class="muted">{item.song_artist}</span>
                      </p>
                      {item.notes && <p class="private-note">Booth note: {item.notes}</p>}

                      {isEditing && onEditItem && (
                        <form
                          class="inline-form"
                          onSubmit={(e) => {
                            e.preventDefault()
                            onEditItem({
                              item_id: item.id,
                              singer_name: editDraft.singer_name,
                              song_title: editDraft.song_title,
                              song_artist: editDraft.song_artist,
                              notes: editDraft.notes,
                            })
                            setEditingId(null)
                          }}
                        >
                          <input
                            class="field-input field-input--compact"
                            type="text"
                            aria-label="Edit singer name"
                            value={editDraft.singer_name}
                            onInput={(e) =>
                              setEditDraft((d) => ({ ...d, singer_name: e.currentTarget.value }))
                            }
                          />
                          <input
                            class="field-input field-input--compact"
                            type="text"
                            aria-label="Edit song title"
                            value={editDraft.song_title}
                            onInput={(e) =>
                              setEditDraft((d) => ({ ...d, song_title: e.currentTarget.value }))
                            }
                          />
                          <input
                            class="field-input field-input--compact"
                            type="text"
                            aria-label="Edit song artist"
                            placeholder="Artist"
                            value={editDraft.song_artist}
                            onInput={(e) =>
                              setEditDraft((d) => ({ ...d, song_artist: e.currentTarget.value }))
                            }
                          />
                          <input
                            class="field-input field-input--compact"
                            type="text"
                            aria-label="Edit private booth note"
                            placeholder="Booth note"
                            value={editDraft.notes}
                            onInput={(e) =>
                              setEditDraft((d) => ({ ...d, notes: e.currentTarget.value }))
                            }
                          />
                          <button type="submit" class="btn btn--sm btn--accent">
                            Save
                          </button>
                        </form>
                      )}

                      {isPickingVersion && onSwapVersion && (
                        <div class="inline-form">
                          {versionOptions.length === 0 ? (
                            <span class="pane-meta">No alternate local versions found.</span>
                          ) : (
                            <select
                              class="field-select"
                              aria-label={`Select disc version for ${item.singer_name}`}
                              value={item.track_id ?? ''}
                              onChange={(e) => {
                                const tid = Number(e.currentTarget.value)
                                if (tid) onSwapVersion(item.id, tid)
                                setVersionMenuId(null)
                              }}
                            >
                              <option value="">Choose rendition...</option>
                              {versionOptions.map((v) => (
                                <option key={v.id} value={v.id}>
                                  {v.brand || 'Unknown'} · {v.disc || v.format}
                                </option>
                              ))}
                            </select>
                          )}
                        </div>
                      )}

                      {decliningId === item.id && onDeclineItem && (
                        <DeclineInlineForm
                          singerName={item.singer_name}
                          onConfirm={(reason) => {
                            onDeclineItem(item.id, reason)
                            setDecliningId(null)
                          }}
                          onCancel={() => setDecliningId(null)}
                        />
                      )}
                    </div>

                    <div class="queue-card-actions">
                      {trackStatus === 'ready' && onPreviewItem && (
                        <button
                          type="button"
                          class={isPrepped ? 'btn btn--xs btn--go' : 'btn btn--xs btn--accent'}
                          onClick={() => onPreviewItem(item.id)}
                        >
                          {isPrepped ? 'In Preview' : 'Preview'}
                        </button>
                      )}
                      {(trackStatus === 'missing' || trackStatus === 'unavailable') &&
                        onStartLinkTrack && (
                          <button
                            type="button"
                            class="btn btn--xs"
                            onClick={() => onStartLinkTrack(item)}
                          >
                            Link Track
                          </button>
                        )}
                      {item.video_url && (
                        <>
                          <button
                            type="button"
                            class="btn btn--xs btn--go"
                            onClick={() => onLaunchExternalVideo(item.id, item.video_url)}
                          >
                            Ext Video
                          </button>
                          <button
                            type="button"
                            class="btn btn--xs"
                            onClick={() => onFinishExternalVideo(item.id)}
                          >
                            Complete &amp; BG Music
                          </button>
                        </>
                      )}
                      <button type="button" class="btn btn--xs" aria-label={`Lower key for ${item.singer_name}`} onClick={() => onStepItemKey(item.id, Math.max(-6, item.key_change - 1))}>−st</button>
                      <button type="button" class="btn btn--xs" aria-label={`Raise key for ${item.singer_name}`} onClick={() => onStepItemKey(item.id, Math.min(6, item.key_change + 1))}>+st</button>
                      <button type="button" class="btn btn--xs" onClick={() => onDeferThree(item.id)}>Defer +3</button>
                      <button
                        type="button"
                        class="btn btn--xs"
                        aria-expanded={isRowExpanded}
                        aria-label={`More actions for ${item.singer_name}`}
                        onClick={() => setExpandedRowId(isRowExpanded ? null : item.id)}
                      >
                        {isRowExpanded ? 'Less ▴' : '⋯'}
                      </button>
                      {isRowExpanded && (
                        <>
                          {!isUpNext && (
                            <button
                              type="button"
                              class="btn btn--xs"
                              onClick={() => onCallToStage(item.id)}
                            >
                              Call Now
                            </button>
                          )}
                          {onEditItem && (
                            <button
                              type="button"
                              class="btn btn--sm"
                              onClick={() => {
                                if (isEditing) {
                                  setEditingId(null)
                                } else {
                                  setEditingId(item.id)
                                  setEditDraft({
                                    singer_name: item.singer_name,
                                    song_title: item.song_title,
                                    song_artist: item.song_artist,
                                    notes: item.notes ?? '',
                                  })
                                }
                              }}
                            >
                              Edit
                            </button>
                          )}
                          {onListTrackVersions && (
                            <button
                              type="button"
                              class="btn btn--sm"
                              onClick={async () => {
                                if (isPickingVersion) {
                                  setVersionMenuId(null)
                                  return
                                }
                                try {
                                  const opts = await onListTrackVersions(
                                    item.song_title,
                                    item.song_artist
                                  )
                                  setVersionOptions(Array.isArray(opts) ? opts : [])
                                  setVersionMenuId(item.id)
                                } catch {
                                  setVersionOptions([])
                                  setVersionMenuId(item.id)
                                }
                              }}
                            >
                              Ver
                            </button>
                          )}
                          <button
                            type="button"
                            class="btn btn--sm"
                            aria-label={`Move ${item.singer_name} up`}
                            disabled={idx === 0}
                            onClick={() => onMoveItem(idx, -1)}
                          >
                            ↑
                          </button>
                          <button
                            type="button"
                            class="btn btn--sm"
                            aria-label={`Move ${item.singer_name} down`}
                            disabled={idx === queue.length - 1}
                            onClick={() => onMoveItem(idx, 1)}
                          >
                            ↓
                          </button>
                          {show?.mode === 'connected' && onDeclineItem && (
                            <button
                              type="button"
                              class="btn btn--xs btn--danger"
                              onClick={() =>
                                setDecliningId(decliningId === item.id ? null : item.id)
                              }
                            >
                              Decline
                            </button>
                          )}
                          <button
                            type="button"
                            class="btn btn--xs btn--danger"
                            aria-label={`Remove ${item.singer_name}`}
                            onClick={() => { if (confirmRemoveId === item.id) { setConfirmRemoveId(null); onRemoveItem(item.id) } else { setConfirmRemoveId(item.id) } }}
                          >
                            {confirmRemoveId === item.id ? '?' : '×'}
                          </button>
                        </>
                      )}
                    </div>
                  </li>
                )
              })}
            </ol>
          )
        ) : history.length === 0 ? (
          <p class="empty-state">No completed performances yet tonight.</p>
        ) : (
          <ul class="queue-list">
            {history.map((item) => (
              <li key={item.id} class="queue-card">
                <div class="queue-card-main">
                  <strong class="singer-name">{item.singer_name}</strong>
                  <p class="song-line">
                    {item.song_title} — <span class="muted">{item.song_artist}</span>
                  </p>
                  <p class="pane-meta">
                    Key {item.key_change >= 0 ? `+${item.key_change}` : item.key_change}
                    {item.played_brand ? ` · ${item.played_brand}` : ''}
                    {item.played_disc ? ` (${item.played_disc})` : ''}
                  </p>
                </div>
                <button
                  type="button"
                  class="btn btn--sm btn--go"
                  onClick={() => onRequeueHistory(item.id)}
                >
                  ↻ Sing Again
                </button>
              </li>
            ))}
          </ul>
        )}
      </div>
    </section>
  )
}
