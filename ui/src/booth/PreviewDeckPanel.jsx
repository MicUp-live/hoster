import { useEffect, useRef } from 'preact/hooks'
import { formatDurationMs } from './queueHelpers.js'

export function PreviewDeckPanel({
  preview,
  previewCdgRgba = null,
  preppedQueuePos = null,
  preppedSingerName = null,
  audioDevices = [],
  stageRouting = 'unified_stereo',
  onTogglePause,
  onSetDsp,
  onSeek,
  onStop,
  onSetPreviewDevice,
  onQueueWithSettings,
}) {
  const canvasRef = useRef(null)
  const isActive = Boolean(preview?.active)
  const isCdg = isActive && preview.visual_kind === 'cdg'

  useEffect(() => {
    const canvas = canvasRef.current
    if (!canvas || !previewCdgRgba || !isCdg) return
    const width = 300
    const height = 216
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width
      canvas.height = height
    }
    const ctx = canvas.getContext('2d')
    if (ctx && previewCdgRgba.length === width * height * 4) {
      ctx.putImageData(new ImageData(new Uint8ClampedArray(previewCdgRgba), width, height), 0, 0)
    }
  }, [previewCdgRgba, isCdg])

  const keyChange = preview?.key_change ?? 0
  const keyLabel = keyChange > 0 ? `+${keyChange}` : `${keyChange}`
  const tempo = preview?.tempo_ratio ?? 1.0
  const mux = preview?.multiplex_mode ?? 'stereo'
  const durationMs = preview?.duration_ms ?? 0
  const posMs = preview?.position_ms ?? 0
  const pct = durationMs > 0 ? Math.min(100, Math.round((posMs / durationMs) * 100)) : 0
  const nextMux = mux === 'stereo' ? 'left_mono' : mux === 'left_mono' ? 'right_mono' : 'stereo'

  const handleScrub = (e) => {
    if (!durationMs || !onSeek) return
    const rect = e.currentTarget.getBoundingClientRect()
    const frac = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width))
    onSeek(Math.round(frac * durationMs))
  }

  return (
    <section class="studio-deck-panel studio-deck-panel--preview sticker-card" aria-label="Preview PFL Deck">
      <div class="deck-panel-head">
        <div class="deck-panel-title-wrap">
          <span class="status-chip status-chip--lock">PREVIEW (PFL)</span>
          {preppedQueuePos != null && (
            <span class="mono-pill">
              #{preppedQueuePos} {preppedSingerName ?? ''} · Auto-saved
            </span>
          )}
          <span class="deck-track-title">
            {isActive ? `${preview.title} — ${preview.artist}` : 'Click Preview on any song'}
          </span>
        </div>
        {isActive &&
          (preview.queue_item_id ? (
            <button
              type="button"
              class="btn btn--xs btn--go"
              title="Settings are auto-saved to this queue item; return preview to standby"
              onClick={() => onStop?.()}
            >
              Return to Queue
            </button>
          ) : (
            <button
              type="button"
              class="btn btn--xs btn--go"
              onClick={() => onQueueWithSettings?.(preview)}
            >
              + Queue
            </button>
          ))}
      </div>

      <div class="deck-monitor" aria-label="Preview Visual Screen">
        {isCdg ? (
          <canvas ref={canvasRef} class="deck-monitor-canvas" />
        ) : (
          <div class="deck-monitor-card">
            <span class="deck-monitor-badge">
              {!isActive
                ? 'PFL STANDBY'
                : preview.visual_kind === 'video'
                  ? 'VIDEO PREVIEW'
                  : preview.visual_kind === 'lrc'
                    ? 'LYRICS PREVIEW'
                    : 'AUDIO PREVIEW'}
            </span>
            <span class="deck-monitor-text">
              {!isActive
                ? 'Audition tracks on headphones without touching Stage'
                : preview.active_lyric || `${preview.title} — ${preview.artist}`}
            </span>
          </div>
        )}
      </div>

      <div class="preview-scrub-row">
        <span class="cue-marker">{formatDurationMs(posMs)}</span>
        <div
          class="preview-scrub-track"
          role="slider"
          aria-label="Seek preview playback"
          aria-valuemin={0}
          aria-valuemax={durationMs}
          aria-valuenow={posMs}
          aria-valuetext={formatDurationMs(posMs)}
          tabIndex={0}
          onClick={handleScrub}
          onKeyDown={(e) => {
            if (!durationMs || !onSeek) return
            if (e.key === 'ArrowRight') {
              e.preventDefault()
              onSeek(Math.min(durationMs, posMs + 5000))
            } else if (e.key === 'ArrowLeft') {
              e.preventDefault()
              onSeek(Math.max(0, posMs - 5000))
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

      <div class="deck-controls-row">
        <div class="deck-transport-btns">
          <button
            type="button"
            class="btn btn--xs btn--accent"
            disabled={!isActive}
            onClick={() => onTogglePause?.(Boolean(preview?.is_playing))}
          >
            {preview?.is_playing ? '⏸ Pause' : '▶ Play'}
          </button>
          <button
            type="button"
            class="btn btn--xs"
            disabled={!isActive}
            title="Restart preview from 0:00"
            onClick={() => onSeek?.(0)}
          >
            ↺ 0:00
          </button>
          <button
            type="button"
            class="btn btn--xs btn--danger"
            disabled={!isActive}
            onClick={() => onStop?.()}
          >
            ■ Stop
          </button>
        </div>
        <button
          type="button"
          class="btn btn--xs"
          disabled={!isActive}
          onClick={() => onSetDsp?.({ multiplex_mode: nextMux })}
        >
          {mux === 'stereo' ? 'Stereo' : mux === 'left_mono' ? 'L-Mono' : 'R-Mono'}
        </button>
      </div>

      <div class="deck-dsp-row">
        <div class="dsp-group">
          <span class="dsp-label">KEY</span>
          <button
            type="button"
            class="btn btn--xs"
            disabled={!isActive}
            aria-label="Preview key down"
            onClick={() => onSetDsp?.({ key_change: Math.max(-6, keyChange - 1) })}
          >
            −
          </button>
          <span class="mono-pill">{keyLabel}</span>
          <button
            type="button"
            class="btn btn--xs"
            disabled={!isActive}
            aria-label="Preview key up"
            onClick={() => onSetDsp?.({ key_change: Math.min(6, keyChange + 1) })}
          >
            +
          </button>
          <button
            type="button"
            class="btn btn--xs"
            disabled={!isActive}
            aria-label="Preview key reset"
            onClick={() => onSetDsp?.({ key_change: 0 })}
          >
            0
          </button>
        </div>

        <div class="dsp-group">
          <span class="dsp-label">TMP</span>
          <button
            type="button"
            class="btn btn--xs"
            disabled={!isActive}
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
            class="btn btn--xs"
            disabled={!isActive}
            aria-label="Preview faster tempo"
            onClick={() =>
              onSetDsp?.({ tempo_ratio: Math.min(1.2, Number((tempo + 0.05).toFixed(2))) })
            }
          >
            +
          </button>
        </div>
      </div>

      <div class="deck-output-row">
        <label class="deck-output-label">
          <span class="dsp-label">PREVIEW OUT</span>
          <select
            class="field-select field-select--compact"
            aria-label="Preview audio output device"
            value={preview?.audio_device ?? ''}
            onChange={(e) => onSetPreviewDevice?.(e.currentTarget.value || null)}
          >
            <option value="">
              {stageRouting === 'split_four_channel'
                ? 'Follow Stage (Split Ch 3/4)'
                : 'Follow Stage (Intermission Only)'}
            </option>
            {audioDevices.map((d) => (
              <option key={d.name} value={d.name}>
                {d.name} ({d.max_channels} ch)
              </option>
            ))}
          </select>
        </label>
      </div>
    </section>
  )
}
