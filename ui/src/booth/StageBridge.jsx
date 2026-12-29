import { previewQueueItemIdSignal, stageIsPlayingSignal } from './liveSignals.js'

export function StageBridge({
  transport,
  activeSinger,
  preview: previewProp = null,
  queue = [],
  displayStatus = null,
  monitors = [],
  stageWindowOpen = false,
  patConfigured = false,
  outboxPending = 0,
  syncHealth = null,
  onAction,
  onCallQueueItem,
  onSetTalkover,
  onSelectMonitor,
  onToggleStageWindow,
  onOpenSync,
}) {
  const selectedMonitorId =
    displayStatus?.status === 'attached'
      ? displayStatus.monitor?.id ?? ''
      : displayStatus?.preferred_monitor_id ?? ''

  const preppedId =
    previewQueueItemIdSignal.value ?? (previewProp?.active ? previewProp.queue_item_id : null)
  const isPlaying = stageIsPlayingSignal.value ?? transport?.is_playing ?? false
  const scene = transport?.scene ?? 'idle'
  const talkoverActive = Boolean(transport?.talkover_active)
  const previewIdx = preppedId ? queue.findIndex((q) => q.id === preppedId) : -1
  const previewIsNotNext = scene === 'idle' && previewIdx > 0
  const previewSinger = previewIsNotNext ? queue[previewIdx] : null

  const primaryLabel =
    scene === 'idle'
      ? previewIsNotNext
        ? `Call #${previewIdx + 1} → Stage`
        : 'Call → Stage'
      : scene === 'call_to_stage'
        ? 'Start Singer ▶'
        : isPlaying
          ? 'Pause Stage'
          : 'Resume Stage'

  const handlePrimaryClick = () => {
    if (previewIsNotNext && previewSinger && onCallQueueItem) {
      onCallQueueItem(previewSinger.id)
    } else {
      onAction('call_or_start_singer')
    }
  }

  return (
    <section class="stage-bridge sticker-card" aria-label="Stage Transition Bridge">
      <div class="bridge-brand">
        <span class="brand-dot" aria-hidden="true" />
        <span class="bridge-title">STAGE BRIDGE</span>
      </div>

      <div class="bridge-actions">
        {previewIsNotNext && (
          <span class="status-chip status-chip--warn bridge-warn-chip" role="status">
            ⚠ NOT NEXT (#{previewIdx + 1} {previewSinger?.singer_name})
          </span>
        )}
        <button
          type="button"
          class={previewIsNotNext ? 'btn btn--sm btn--danger bridge-btn' : 'btn btn--sm btn--accent bridge-btn'}
          disabled={!activeSinger && !previewSinger}
          onClick={handlePrimaryClick}
        >
          {primaryLabel}
        </button>
        <button
          type="button"
          class="btn btn--sm btn--go bridge-btn"
          disabled={scene !== 'performance'}
          onClick={() => onAction('complete_and_next')}
        >
          Finish Turn ✓
        </button>
        <button
          type="button"
          class={talkoverActive ? 'btn btn--xs btn--accent bridge-btn' : 'btn btn--xs bridge-btn'}
          aria-pressed={talkoverActive}
          title="Duck music by -18 dB for booth announcements"
          onClick={() => onSetTalkover?.(!talkoverActive)}
        >
          {talkoverActive ? 'Duck Music: ON' : 'Duck Music (-18dB)'}
        </button>
      </div>

      <div class="bridge-tv-controls">
        <label class="bridge-select-wrap">
          <span class="dsp-label">STAGE TV</span>
          <select
            class="field-select field-select--compact"
            aria-label="Stage display monitor"
            value={stageWindowOpen ? '__capture__' : selectedMonitorId}
            onChange={(e) => {
              const val = e.currentTarget.value
              if (val === '__capture__') {
                onToggleStageWindow?.(true)
              } else {
                onSelectMonitor?.(val)
              }
            }}
          >
            <option value="">Auto Secondary</option>
            {monitors.map((m) => (
              <option key={m.id} value={m.id}>
                {m.name} ({m.width}×{m.height}){m.is_primary ? ' · Primary' : ''}
              </option>
            ))}
            <option value="__capture__">Capture Window</option>
          </select>
        </label>
        <div class="bridge-footer-row">
          {onToggleStageWindow && (
            <button
              type="button"
              class={stageWindowOpen ? 'btn btn--xs btn--go' : 'btn btn--xs'}
              onClick={() => onToggleStageWindow(!stageWindowOpen)}
            >
              {stageWindowOpen ? 'Hide TV' : 'Show TV'}
            </button>
          )}
          <button type="button" class="btn btn--xs" onClick={onOpenSync}>
            {!patConfigured
              ? 'micup.live'
              : syncHealth?.status === 'offline'
                ? `Offline (${outboxPending})`
                : syncHealth?.status === 'auth_error' || syncHealth?.status === 'scope_error'
                  ? 'Auth Error'
                  : outboxPending > 0
                    ? `Sync (${outboxPending})`
                    : 'micup.live'}
          </button>
        </div>
      </div>
    </section>
  )
}
