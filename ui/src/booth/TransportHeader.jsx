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
  stageProjection = null,
  monitors,
  audioDevices = [],
  onAction,
  onToggleCaptureWindow,
  onSetTempo,
  onSeekStage,
  onSetAudioOutput,
  onLoadVibeFolder,
  onSetVibeTrim,
  onSetVibeShuffle,
  onPickFolder,
  onSelectMonitor,
  onOpenWalkup,
  onOpenSync,
  patConfigured,
  outboxPending,
  syncHealth = null,
}) {
  const [vibeOpen, setVibeOpen] = useState(false)
  const [vibeDraft, setVibeDraft] = useState('')
  const [captureOpen, setCaptureOpen] = useState(false)

  const keyChange = activeSinger?.key_change ?? 0
  const keyLabel = keyChange > 0 ? `+${keyChange}` : `${keyChange}`
  const tempoRatio = transport.tempo_ratio ?? 1.0
  const attached = displayStatus?.status === 'attached'
  const currentMonitorId = attached ? displayStatus.monitor?.id : ''
  const defaultAudioDev = audioDevices.find((d) => d.is_default)
  const defaultAudioLabel = defaultAudioDev
    ? `Default (${defaultAudioDev.name})`
    : 'Default System Audio'
  const routingShort =
    transport.audio_routing === 'split_four_channel' ? '4-Ch Split' : 'Stereo 1/2'
  const durationMs = transport.duration_ms ?? 0
  const pct =
    durationMs > 0
      ? Math.min(100, Math.round((transport.audio_pts_ms / durationMs) * 100))
      : 0
  const leadPct =
    durationMs > 0 && transport.cue?.lead_in_ms > 0
      ? Math.min(100, (transport.cue.lead_in_ms / durationMs) * 100)
      : 0
  const tailPct =
    durationMs > 0 && transport.cue?.tail_out_ms > 0 && transport.cue.tail_out_ms < durationMs
      ? Math.min(100, (transport.cue.tail_out_ms / durationMs) * 100)
      : 0
  const peaks = transport.cue?.waveform_peaks ?? []

  const handleWaveformClick = (e) => {
    if (!durationMs || !onSeekStage) return
    const rect = e.currentTarget.getBoundingClientRect()
    const frac = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width))
    onSeekStage(Math.round(frac * durationMs))
  }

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
          <div class="stage-confidence-pill" aria-label="Stage Display Confidence Preview">
            <span class={attached ? 'status-chip status-chip--live' : 'status-chip status-chip--warn'}>
              {attached ? 'Stage TV Attached' : captureOpen ? 'Stage Capture' : 'Stage Detached'}
            </span>
            <span class="mono-pill">
              TV: {stageProjection?.scene ?? transport.scene}
              {stageProjection?.on_stage ? ` · ${stageProjection.on_stage.singer_name}` : ''}
            </span>
          </div>
          <label class="monitor-select-wrap">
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
          {onToggleCaptureWindow && (
            <button
              type="button"
              class="btn btn--sm"
              onClick={() => {
                const next = !captureOpen
                setCaptureOpen(next)
                onToggleCaptureWindow(next)
              }}
            >
              {captureOpen ? 'Hide Stage Win' : 'Stage Window'}
            </button>
          )}

          <label class="monitor-select-wrap">
            <span class="dsp-label">OUT</span>
            <select
              class="field-select"
              aria-label="Audio output device"
              value={transport.audio_device ?? ''}
              onChange={(e) =>
                onSetAudioOutput?.(
                  e.currentTarget.value || null,
                  transport.audio_routing ?? 'unified_stereo'
                )
              }
            >
              <option value="">{defaultAudioLabel}</option>
              {audioDevices.map((d) => (
                <option key={d.name} value={d.name}>
                  {d.name} ({d.max_channels} ch)
                </option>
              ))}
            </select>
            <span class="mono-pill">{routingShort}</span>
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
            Audio &amp; Vibe
          </button>

          <button type="button" class="btn btn--sm" onClick={onOpenSync}>
            {!patConfigured
              ? 'Connect micup.live'
              : syncHealth?.status === 'offline'
                ? `Offline — Queuing Sync (${outboxPending})`
                : syncHealth?.status === 'auth_error' || syncHealth?.status === 'scope_error'
                  ? 'micup.live Auth Error'
                  : outboxPending > 0
                    ? `micup.live (${outboxPending} queued)`
                    : 'micup.live'}
          </button>
        </div>
      </div>

      {vibeOpen && (
        <div class="audio-vibe-panel">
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
            {onPickFolder && (
              <button
                type="button"
                class="btn btn--sm"
                onClick={async () => {
                  const picked = await onPickFolder('Select Vibe Intermission Music Folder').catch(
                    () => null
                  )
                  if (picked) {
                    setVibeDraft(picked)
                    onLoadVibeFolder(picked)
                    setVibeOpen(false)
                  }
                }}
              >
                Browse…
              </button>
            )}
            <button type="submit" class="btn btn--accent btn--sm">
              Load Vibe Folder
            </button>
            <button
              type="button"
              class="btn btn--sm"
              onClick={() => onSetVibeShuffle?.(!transport.vibe_shuffle)}
            >
              Shuffle: {transport.vibe_shuffle ? 'On' : 'Off'}
            </button>
            <label class="dsp-group">
              <span class="dsp-label">TRIM {Math.round(transport.vibe_intermission_db ?? -6)}dB</span>
              <input
                type="range"
                min="-30"
                max="0"
                step="1"
                aria-label="Vibe intermission volume trim dB"
                value={transport.vibe_intermission_db ?? -6}
                onInput={(e) => onSetVibeTrim?.(Number(e.currentTarget.value))}
              />
            </label>
          </form>

          <div class="inline-form">
            <label class="dsp-group">
              <span class="dsp-label">ROUTING</span>
              <select
                class="field-select"
                aria-label="Audio output routing"
                value={transport.audio_routing ?? 'unified_stereo'}
                onChange={(e) =>
                  onSetAudioOutput?.(transport.audio_device ?? null, e.currentTarget.value)
                }
              >
                <option value="unified_stereo">Unified Stereo (Ch 1/2)</option>
                <option value="split_four_channel">Split 4-Ch (Stage 1/2 · Vibe 3/4)</option>
              </select>
            </label>
          </div>
        </div>
      )}

      <div class="waveform-strip" aria-label="Track cue overview">
        <span class="cue-marker cue-marker--lead">{formatTime(transport.audio_pts_ms)}</span>
        <div
          class="waveform-track"
          role="slider"
          aria-label="Seek stage playback"
          aria-valuemin={0}
          aria-valuemax={durationMs}
          aria-valuenow={transport.audio_pts_ms}
          tabIndex={0}
          onClick={handleWaveformClick}
          onKeyDown={(e) => {
            if (!durationMs || !onSeekStage) return
            if (e.key === 'ArrowRight') {
              e.preventDefault()
              onSeekStage(Math.min(durationMs, (transport.audio_pts_ms ?? 0) + 5000))
            } else if (e.key === 'ArrowLeft') {
              e.preventDefault()
              onSeekStage(Math.max(0, (transport.audio_pts_ms ?? 0) - 5000))
            }
          }}
        >
          {peaks.length > 0 && (
            <div class="waveform-bars" aria-hidden="true">
              {peaks.map((amp, i) => (
                <span
                  key={i}
                  class="waveform-bar"
                  style={{ height: `${Math.max(12, amp)}%` }}
                />
              ))}
            </div>
          )}
          <div class="waveform-playhead" style={{ width: `${pct}%` }} />
          {leadPct > 0 && (
            <span
              class="waveform-cue waveform-cue--lead"
              title={`Lead-in cue: ${formatTime(transport.cue.lead_in_ms)}`}
              style={{ left: `${leadPct}%` }}
            />
          )}
          {tailPct > 0 && (
            <span
              class="waveform-cue waveform-cue--tail"
              title={`Tail-out cue: ${formatTime(transport.cue.tail_out_ms)}`}
              style={{ left: `${tailPct}%` }}
            />
          )}
        </div>
        <span class="cue-marker cue-marker--tail">{formatTime(durationMs)}</span>
      </div>
    </header>
  )
}
