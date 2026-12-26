import { useState } from 'preact/hooks'

function formatTime(ms) {
  const totalSec = Math.max(0, Math.floor((ms ?? 0) / 1000))
  const m = Math.floor(totalSec / 60)
  const s = totalSec % 60
  return `${m}:${String(s).padStart(2, '0')}`
}

export function TransportHeader({
  transport,
  activeSinger,
  displayStatus,
  monitors,
  onAction,
  onSetTempo,
  onLoadVibeFolder,
  onSelectMonitor,
  onOpenWalkup,
  onOpenSync,
  patConfigured,
  outboxPending,
}) {
  const [vibeOpen, setVibeOpen] = useState(false)
  const [vibeDraft, setVibeDraft] = useState('')

  const keyChange = activeSinger?.key_change ?? 0
  const keyLabel = keyChange > 0 ? `+${keyChange}` : `${keyChange}`
  const tempoRatio = transport.tempo_ratio ?? 1.0
  const attached = displayStatus?.status === 'attached'
  const currentMonitorId = attached ? displayStatus.monitor?.id : ''
  const pct =
    transport.duration_ms > 0
      ? Math.min(100, Math.round((transport.audio_pts_ms / transport.duration_ms) * 100))
      : 0

  const handleVibeSubmit = (e) => {
    e.preventDefault()
    if (!vibeDraft.trim()) return
    onLoadVibeFolder(vibeDraft.trim())
    setVibeDraft('')
    setVibeOpen(false)
  }

  return (
    <header class="booth-transport sticker-card" aria-label="Transport and Vibe Controls">
      <div class="transport-row">
        <div class="transport-brand">
          <span class="brand-dot" aria-hidden="true" />
          <div>
            <h1 class="booth-title">MicUp.live Hoster</h1>
            <p class="booth-subtitle">
              {activeSinger
                ? `${activeSinger.singer_name} — ${activeSinger.song_title}`
                : transport.vibe_now_playing
                  ? `Vibe: ${transport.vibe_now_playing}`
                  : 'Intermission — Vibe Bus Ready'}
            </p>
          </div>
        </div>

        <div class="transport-actions">
          <button
            type="button"
            class="btn btn--accent"
            onClick={() => onAction('call_or_start_singer')}
          >
            {transport.scene === 'idle'
              ? 'Call to Stage'
              : transport.scene === 'call_to_stage'
                ? 'Start Singer'
                : transport.is_playing
                  ? 'Pause Stage'
                  : 'Resume Stage'}
          </button>
          <button
            type="button"
            class="btn btn--go"
            onClick={() => onAction('complete_and_next')}
          >
            Complete &amp; Next
          </button>
          <button type="button" class="btn" onClick={onOpenWalkup}>
            + Walk-Up
          </button>
        </div>

        <div class="transport-dsp" aria-label="Pitch, Tempo, and Multiplex Controls">
          <div class="dsp-group">
            <span class="dsp-label">KEY</span>
            <button
              type="button"
              class="btn btn--sm"
              aria-label="Key step down"
              onClick={() => onAction('key_step_down')}
            >
              −
            </button>
            <span class="mono-pill">{keyLabel} st</span>
            <button
              type="button"
              class="btn btn--sm"
              aria-label="Key step up"
              onClick={() => onAction('key_step_up')}
            >
              +
            </button>
            <button
              type="button"
              class="btn btn--sm"
              aria-label="Reset key"
              onClick={() => onAction('key_reset')}
            >
              0
            </button>
          </div>

          <div class="dsp-group">
            <span class="dsp-label">TEMPO</span>
            <button
              type="button"
              class="btn btn--sm"
              aria-label="Slower tempo"
              onClick={() => onSetTempo(Math.max(0.8, Number((tempoRatio - 0.05).toFixed(2))))}
            >
              −
            </button>
            <span class="mono-pill">{tempoRatio.toFixed(2)}x</span>
            <button
              type="button"
              class="btn btn--sm"
              aria-label="Faster tempo"
              onClick={() => onSetTempo(Math.min(1.2, Number((tempoRatio + 0.05).toFixed(2))))}
            >
              +
            </button>
          </div>

          <button
            type="button"
            class="btn btn--sm"
            onClick={() => onAction('cycle_multiplex')}
          >
            Mux: {transport.multiplex_mode}
          </button>
        </div>

        <div class="transport-stage-vibe">
          <label class="monitor-select-wrap">
            <span class={attached ? 'status-chip status-chip--live' : 'status-chip status-chip--warn'}>
              {attached ? 'Stage TV Attached' : 'Stage TV Detached'}
            </span>
            <select
              class="field-select"
              aria-label="Stage monitor"
              value={currentMonitorId}
              onChange={(e) => onSelectMonitor(e.currentTarget.value)}
            >
              <option value="">Auto Secondary</option>
              {monitors.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.name} ({m.width}×{m.height})
                </option>
              ))}
            </select>
          </label>

          <button
            type="button"
            class="btn btn--sm"
            onClick={() => onAction('vibe_toggle_play_pause')}
          >
            Vibe: {transport.vibe_playing ? 'On' : 'Paused'}
          </button>
          <button
            type="button"
            class="btn btn--sm"
            aria-label="Skip vibe track"
            onClick={() => onAction('vibe_skip_track')}
          >
            ⏭
          </button>
          <button
            type="button"
            class="btn btn--sm"
            onClick={() => setVibeOpen((v) => !v)}
          >
            Vibe Folder
          </button>

          <button type="button" class="btn btn--sm" onClick={onOpenSync}>
            {patConfigured
              ? outboxPending > 0
                ? `micup.live (${outboxPending} queued)`
                : 'micup.live'
              : 'Connect micup.live'}
          </button>
        </div>
      </div>

      {vibeOpen && (
        <form class="inline-form" onSubmit={handleVibeSubmit}>
          <label for="vibe-folder-input" class="sr-only">
            Vibe intermission music folder path
          </label>
          <input
            id="vibe-folder-input"
            class="field-input"
            type="text"
            placeholder="/path/to/intermission-music-folder"
            value={vibeDraft}
            onInput={(e) => setVibeDraft(e.currentTarget.value)}
          />
          <button type="submit" class="btn btn--accent btn--sm">
            Load Vibe Folder
          </button>
        </form>
      )}

      <div class="waveform-strip" aria-label="Track cue overview">
        <span class="cue-marker cue-marker--lead">{formatTime(transport.audio_pts_ms)}</span>
        <div class="waveform-track">
          <div class="waveform-playhead" style={{ width: `${pct}%` }} />
        </div>
        <span class="cue-marker cue-marker--tail">{formatTime(transport.duration_ms)}</span>
      </div>
    </header>
  )
}
