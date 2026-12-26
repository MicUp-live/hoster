import { useEffect, useState } from 'preact/hooks'
import { isImeComposing } from '../shared/shortcuts.js'

export function QueuePane({
  show,
  stagingQueue,
  queue,
  history,
  conflict,
  onCreateOfflineShow,
  onSetShowStatus,
  onUpdateAnnouncement,
  onTriageStaging,
  onCallToStage,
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
  const [rejectReasons, setRejectReasons] = useState({})

  useEffect(() => {
    setAnnouncementDraft(show?.announcement ?? '')
  }, [show?.id, show?.announcement])

  const handleAnnouncementSubmit = (e) => {
    e.preventDefault()
    if (show) onUpdateAnnouncement(announcementDraft)
  }

  return (
    <section class="booth-pane sticker-card" aria-label="Queue and Show Controls">
      <div class="pane-header">
        <div>
          <h2 class="pane-title">{show ? show.name : 'No Active Show'}</h2>
          <p class="pane-meta">
            {show
              ? `${show.mode === 'connected' ? `Connected micup.live (${show.join_code ?? 'LIVE'})` : 'Offline Manual'} · ${show.rotation_mode} · ${show.status}`
              : 'Launch an air-gapped Offline Show or connect to micup.live'}
          </p>
        </div>
        <div class="pane-header-actions">
          {!show ? (
            <button type="button" class="btn btn--accent btn--sm" onClick={onCreateOfflineShow}>
              Start Offline Show
            </button>
          ) : (
            <>
              <button
                type="button"
                class="btn btn--sm"
                onClick={() => onSetShowStatus(show.status === 'paused' ? 'active' : 'paused')}
              >
                {show.status === 'paused' ? 'Resume Show' : 'Pause Show'}
              </button>
              <button
                type="button"
                class="btn btn--sm btn--danger"
                onClick={() => onSetShowStatus('ended')}
              >
                End Show
              </button>
            </>
          )}
          <button
            type="button"
            class="btn btn--sm"
            onClick={() => setShowHistory((v) => !v)}
          >
            {showHistory ? `Queue (${queue.length})` : `History (${history.length})`}
          </button>
        </div>
      </div>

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
        {!showHistory && stagingQueue.length > 0 && (
          <div class="staging-section">
            <p class="field-label">STAGING INBOX ({stagingQueue.length})</p>
            <ul class="queue-list">
              {stagingQueue.map((item) => (
                <li key={item.id} class="queue-card">
                  <div class="queue-card-main">
                    <strong class="singer-name">{item.singer_name}</strong>
                    <p class="song-line">
                      {item.song_title} — <span class="muted">{item.song_artist}</span>
                    </p>
                  </div>
                  <div class="queue-card-actions">
                    <input
                      class="field-input field-input--compact"
                      type="text"
                      aria-label={`Reject reason for ${item.singer_name}`}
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
                      class="btn btn--sm btn--go"
                      onClick={() => onTriageStaging(item.id, true, null)}
                    >
                      Accept
                    </button>
                    <button
                      type="button"
                      class="btn btn--sm btn--danger"
                      onClick={() =>
                        onTriageStaging(item.id, false, rejectReasons[item.id] ?? '')
                      }
                    >
                      Reject
                    </button>
                  </div>
                </li>
              ))}
            </ul>
          </div>
        )}

        {!showHistory ? (
          queue.length === 0 ? (
            <p class="empty-state">Queue is empty. Press `/` to search or click `+ Walk-Up`.</p>
          ) : (
            <ol class="queue-list">
              {queue.map((item, idx) => {
                const isUpNext = item.status === 'up_next'
                const stageLocked = idx < 3
                const keyBadge = item.key_change > 0 ? `+${item.key_change}` : `${item.key_change}`
                return (
                  <li
                    key={item.id}
                    class={isUpNext ? 'queue-card queue-card--onstage' : 'queue-card'}
                  >
                    <div class="queue-card-main">
                      <div class="queue-card-top">
                        <span class="mono-pill">#{idx + 1}</span>
                        <strong class="singer-name">{item.singer_name}</strong>
                        {isUpNext && <span class="status-chip status-chip--live">ON STAGE</span>}
                        {!isUpNext && stageLocked && (
                          <span class="status-chip status-chip--lock">LOCKED</span>
                        )}
                        {item.key_change !== 0 && (
                          <span class="mono-pill">Key {keyBadge}</span>
                        )}
                      </div>
                      <p class="song-line">
                        {item.song_title} — <span class="muted">{item.song_artist}</span>
                      </p>
                      {item.notes && <p class="private-note">Booth note: {item.notes}</p>}
                    </div>

                    <div class="queue-card-actions">
                      <button
                        type="button"
                        class="btn btn--sm btn--accent"
                        onClick={() => onCallToStage(item.id)}
                      >
                        Call
                      </button>
                      {item.video_url && (
                        <>
                          <button
                            type="button"
                            class="btn btn--sm btn--go"
                            onClick={() => onLaunchExternalVideo(item.video_url)}
                          >
                            External Video
                          </button>
                          <button
                            type="button"
                            class="btn btn--sm"
                            onClick={onFinishExternalVideo}
                          >
                            Restore Vibe
                          </button>
                        </>
                      )}
                      <button
                        type="button"
                        class="btn btn--sm"
                        aria-label={`Lower key for ${item.singer_name}`}
                        onClick={() => onStepItemKey(item.id, Math.max(-6, item.key_change - 1))}
                      >
                        −st
                      </button>
                      <button
                        type="button"
                        class="btn btn--sm"
                        aria-label={`Raise key for ${item.singer_name}`}
                        onClick={() => onStepItemKey(item.id, Math.min(6, item.key_change + 1))}
                      >
                        +st
                      </button>
                      <button
                        type="button"
                        class="btn btn--sm"
                        onClick={() => onDeferThree(item.id)}
                      >
                        Defer +3
                      </button>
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
                      <button
                        type="button"
                        class="btn btn--sm btn--danger"
                        aria-label={`Remove ${item.singer_name}`}
                        onClick={() => onRemoveItem(item.id)}
                      >
                        ×
                      </button>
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
