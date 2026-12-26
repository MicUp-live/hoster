import { formatDurationMs } from './queueHelpers.js'
import './decks.css'

export function PreviewDeck({
  preview,
  audioRouting,
  onTogglePause,
  onSetDsp,
  onSeek,
  onStop,
  onQueueWithSettings,
  onApplyToQueueItem,
}) {
  if (!preview?.active) return null

  const keyLabel = preview.key_change > 0 ? `+${preview.key_change}` : `${preview.key_change ?? 0}`
  const tempo = preview.tempo_ratio ?? 1.0
  const durationMs = preview.duration_ms ?? 0
  const pct =
    durationMs > 0 ? Math.min(100, Math.round(((preview.position_ms ?? 0) / durationMs) * 100)) : 0

  const handleScrub = (e) => {
    if (!durationMs || !onSeek) return
    const rect = e.currentTarget.getBoundingClientRect()
    const frac = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width))
    onSeek(Math.round(frac * durationMs))
  }

  const nextMux =
    preview.multiplex_mode === 'stereo'
      ? 'left_mono'
      : preview.multiplex_mode === 'left_mono'
        ? 'right_mono'
        : 'stereo'

  return (
    <section class="preview-deck sticker-card" aria-label="Preview PFL Deck">
      <div class="preview-deck-row">
        <div class="preview-deck-meta">
          <span class="status-chip status-chip--lock">
            {audioRouting === 'split_four_channel' ? 'PFL · CH 3/4' : 'PFL PREVIEW'}
          </span>
          <strong class="song-title">{preview.title}</strong>
          <span class="muted">{preview.artist}</span>
        </div>

        <div class="preview-deck-controls">
          <button
            type="button"
            class="btn btn--sm btn--accent"
            onClick={() => onTogglePause?.(!preview.is_playing)}
          >
            {preview.is_playing ? 'Pause' : 'Play'}
          </button>

          <div class="dsp-group">
            <span class="dsp-label">KEY</span>
            <button
              type="button"
              class="btn btn--sm"
              aria-label="Preview key down"
              onClick={() => onSetDsp?.({ key_change: Math.max(-6, (preview.key_change ?? 0) - 1) })}
            >
              −
            </button>
            <span class="mono-pill">{keyLabel} st</span>
            <button
              type="button"
              class="btn btn--sm"
              aria-label="Preview key up"
              onClick={() => onSetDsp?.({ key_change: Math.min(6, (preview.key_change ?? 0) + 1) })}
            >
              +
            </button>
            <button
              type="button"
              class="btn btn--sm"
              aria-label="Preview key reset"
              onClick={() => onSetDsp?.({ key_change: 0 })}
            >
              0
            </button>
          </div>

          <div class="dsp-group">
            <span class="dsp-label">TEMPO</span>
            <button
              type="button"
              class="btn btn--sm"
              aria-label="Preview slower tempo"
              onClick={() =>
                onSetDsp?.({ tempo_ratio: Math.max(0.8, Number((tempo - 0.05).toFixed(2))) })
              }
            >
              −
            </button>
            <span class="mono-pill">{tempo.toFixed(2)}x</span>
            <button
              type="button"
              class="btn btn--sm"
              aria-label="Preview faster tempo"
              onClick={() =>
                onSetDsp?.({ tempo_ratio: Math.min(1.2, Number((tempo + 0.05).toFixed(2))) })
              }
            >
              +
            </button>
          </div>

          <button
            type="button"
            class="btn btn--sm"
            onClick={() => onSetDsp?.({ multiplex_mode: nextMux })}
          >
            Mux: {preview.multiplex_mode ?? 'stereo'}
          </button>

          {preview.queue_item_id ? (
            <button
              type="button"
              class="btn btn--sm btn--go"
              onClick={() => onApplyToQueueItem?.(preview.queue_item_id)}
            >
              Apply to Singer
            </button>
          ) : (
            <button
              type="button"
              class="btn btn--sm btn--go"
              onClick={() => onQueueWithSettings?.(preview)}
            >
              + Queue w/ Settings
            </button>
          )}

          <button
            type="button"
            class="btn btn--sm btn--danger"
            aria-label="Close preview deck"
            onClick={() => onStop?.()}
          >
            ×
          </button>
        </div>
      </div>

      <div class="preview-scrub-row">
        <span class="cue-marker">{formatDurationMs(preview.position_ms)}</span>
        <div
          class="preview-scrub-track"
          role="slider"
          aria-label="Seek preview playback"
          aria-valuemin={0}
          aria-valuemax={durationMs}
          aria-valuenow={preview.position_ms ?? 0}
          tabIndex={0}
          onClick={handleScrub}
          onKeyDown={(e) => {
            if (!durationMs || !onSeek) return
            if (e.key === 'ArrowRight') {
              e.preventDefault()
              onSeek(Math.min(durationMs, (preview.position_ms ?? 0) + 5000))
            } else if (e.key === 'ArrowLeft') {
              e.preventDefault()
              onSeek(Math.max(0, (preview.position_ms ?? 0) - 5000))
            } else if (e.key === 'Home') {
              e.preventDefault()
              onSeek(0)
            } else if (e.key === 'End') {
              e.preventDefault()
              onSeek(durationMs)
            }
          }}
        >
          <div class="preview-scrub-fill" style={{ width: `${pct}%` }} />
        </div>
        <span class="cue-marker">{formatDurationMs(durationMs)}</span>
      </div>
    </section>
  )
}
