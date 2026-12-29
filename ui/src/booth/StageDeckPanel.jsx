import { useState } from 'preact/hooks'
import { StageConfidenceMirror } from './StageConfidenceMirror.jsx'
import { stageTickSignal } from './liveSignals.js'
import { formatDurationMs } from './queueHelpers.js'

export function StageDeckPanel({
  showWaveformCues = true,
  transport: transportProp,
  activeSinger,
  stageProjection = null,
  cdgFrameRgba = null,
  audioDevices = [],
  onAction,
  onRestartStage,
  onStopStage,
  onSetStageGain,
  onSetTempo,
  onSeekStage,
  onSetAudioOutput,
  onLoadVibeFolder,
  onSetVibeTrim,
  onSetVibeShuffle,
  onPickFolder,
}) {
  const [bgFolderOpen, setBgFolderOpen] = useState(false)
  const [bgFolderDraft, setBgFolderDraft] = useState('')
  const tick = stageTickSignal.value
  const baseTransport = transportProp ?? {}
  const transport = {
    ...baseTransport,
    audio_pts_ms: tick.audio_pts_ms ?? baseTransport.audio_pts_ms,
    duration_ms: tick.duration_ms ?? baseTransport.duration_ms,
    is_playing: tick.is_playing ?? baseTransport.is_playing,
    vibe_now_playing:
      tick.vibe_now_playing !== undefined ? tick.vibe_now_playing : baseTransport.vibe_now_playing,
    cue: tick.cue ?? baseTransport.cue,
  }

  const keyChange = activeSinger?.key_change ?? 0
  const keyLabel = keyChange > 0 ? `+${keyChange}` : `${keyChange}`
  const tempoRatio = activeSinger?.tempo_ratio ?? transport.tempo_ratio ?? 1.0
  const muxMode = activeSinger?.multiplex_mode ?? transport.multiplex_mode ?? 'stereo'
  const defaultAudioDev = audioDevices.find((d) => d.is_default)
  const defaultAudioLabel = defaultAudioDev
    ? `Default (${defaultAudioDev.name})`
    : 'Default System Audio'

  const durationMs = transport.duration_ms ?? 0
  const ptsMs = transport.audio_pts_ms ?? 0
  const pct = durationMs > 0 ? Math.max(0, Math.min(100, (ptsMs / durationMs) * 100)) : 0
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

  const handleBgFolderSubmit = (e) => {
    e.preventDefault()
    if (!bgFolderDraft.trim()) return
    onLoadVibeFolder(bgFolderDraft.trim())
    setBgFolderDraft('')
    setBgFolderOpen(false)
  }

  return (
    <section class="studio-deck-panel studio-deck-panel--stage sticker-card" aria-label="Stage Live Deck">
      <div class="deck-panel-head">
        <div class="deck-panel-title-wrap">
          <span
            class={
              transport.scene === 'performance'
                ? 'status-chip status-chip--live'
                : 'status-chip status-chip--warn'
            }
          >
            STAGE ({transport.scene === 'performance' ? 'LIVE' : transport.scene === 'call_to_stage' ? 'CALLED' : 'IDLE'})
          </span>
          <span class="deck-track-title">
            {activeSinger
              ? `${activeSinger.singer_name} — ${activeSinger.song_title}`
              : transport.vibe_now_playing
                ? `BG Music: ${transport.vibe_now_playing}`
                : 'Intermission — BG Music Ready'}
          </span>
        </div>
      </div>

      <div class="deck-monitor" aria-label="Live Stage TV Monitor">
        <StageConfidenceMirror projection={stageProjection} cdgFrameRgba={cdgFrameRgba} fill />
      </div>

      <div class="waveform-strip waveform-strip--compact" aria-label="Stage waveform scrubber">
        <span class="cue-marker cue-marker--lead">{formatDurationMs(ptsMs)}</span>
        <div
          class="waveform-track waveform-track--compact"
          role="slider"
          aria-label="Seek stage playback"
          aria-valuemin={0}
          aria-valuemax={durationMs}
          aria-valuenow={ptsMs}
          aria-valuetext={formatDurationMs(ptsMs)}
          tabIndex={0}
          onClick={handleWaveformClick}
          onKeyDown={(e) => {
            if (!durationMs || !onSeekStage) return
            if (e.key === 'ArrowRight') {
              e.preventDefault()
              onSeekStage(Math.min(durationMs, ptsMs + 5000))
            } else if (e.key === 'ArrowLeft') {
              e.preventDefault()
              onSeekStage(Math.max(0, ptsMs - 5000))
            } else if (e.key === 'Home') {
              e.preventDefault()
              onSeekStage(0)
            } else if (e.key === 'End') {
              e.preventDefault()
              onSeekStage(durationMs)
            }
          }}
        >
          {peaks.length > 0 && (
            <div class="waveform-bars" aria-hidden="true">
              {peaks.map((amp, i) => (
                <span key={i} class="waveform-bar" style={{ height: `${Math.max(12, amp)}%` }} />
              ))}
            </div>
          )}
          <div class="waveform-playhead" style={{ width: `${pct.toFixed(2)}%` }} />
          {showWaveformCues && leadPct > 0 && <span class="waveform-cue waveform-cue--lead" style={{ left: `${leadPct}%` }} />}
          {showWaveformCues && tailPct > 0 && <span class="waveform-cue waveform-cue--tail" style={{ left: `${tailPct}%` }} />}
        </div>
        <span class="cue-marker cue-marker--tail">{formatDurationMs(durationMs)}</span>
      </div>

      <div class="deck-controls-row">
        <div class="deck-transport-btns">
          <button
            type="button"
            class="btn btn--xs btn--accent"
            disabled={!activeSinger}
            onClick={() => onAction('toggle_play_pause')}
          >
            {transport.is_playing ? '⏸ Pause' : '▶ Play'}
          </button>
          <button
            type="button"
            class="btn btn--xs"
            disabled={transport.scene !== 'performance'}
            title="Restart current song from 0:00"
            onClick={() => onRestartStage?.()}
          >
            ↺ 0:00
          </button>
          <button
            type="button"
            class="btn btn--xs btn--danger"
            disabled={transport.scene === 'idle'}
            title="Stop stage playback and fade back to BG Music without completing"
            onClick={() => onStopStage?.()}
          >
            ■ Stop
          </button>
          <button type="button" class="btn btn--xs" onClick={() => onAction('cycle_multiplex')}>
            {muxMode === 'stereo' ? 'Stereo' : muxMode === 'left_mono' ? 'L-Mono' : 'R-Mono'}
          </button>
        </div>

        <label class="dsp-group">
          <span class="dsp-label">VOL {Math.round(transport.stage_gain_db ?? 0)}dB</span>
          <input
            class="compact-slider"
            type="range"
            min="-30"
            max="6"
            step="1"
            aria-label="Stage Bus volume trim dB"
            value={transport.stage_gain_db ?? 0}
            onInput={(e) => onSetStageGain?.(Number(e.currentTarget.value))}
          />
        </label>
      </div>

      <div class="deck-dsp-row">
        <div class="dsp-group">
          <span class="dsp-label">KEY</span>
          <button
            type="button"
            class="btn btn--xs"
            aria-label="Key step down"
            onClick={() => onAction('key_step_down')}
          >
            −
          </button>
          <span class="mono-pill">{keyLabel}</span>
          <button
            type="button"
            class="btn btn--xs"
            aria-label="Key step up"
            onClick={() => onAction('key_step_up')}
          >
            +
          </button>
          <button
            type="button"
            class="btn btn--xs"
            aria-label="Reset key"
            onClick={() => onAction('key_reset')}
          >
            0
          </button>
        </div>

        <div class="dsp-group">
          <span class="dsp-label">TMP</span>
          <button
            type="button"
            class="btn btn--xs"
            aria-label="Slower tempo"
            onClick={() => onSetTempo(Math.max(0.8, Number((tempoRatio - 0.05).toFixed(2))))}
          >
            −
          </button>
          <span class="mono-pill">{tempoRatio.toFixed(2)}x</span>
          <button
            type="button"
            class="btn btn--xs"
            aria-label="Faster tempo"
            onClick={() => onSetTempo(Math.min(1.2, Number((tempoRatio + 0.05).toFixed(2))))}
          >
            +
          </button>
        </div>
      </div>

      <div class="deck-bg-strip" aria-label="BG Music Controls">
        <button
          type="button"
          class="btn btn--xs"
          onClick={() => onAction('vibe_toggle_play_pause')}
        >
          BG Music: {transport.vibe_playing ? 'On' : 'Paused'}
        </button>
        <button
          type="button"
          class="btn btn--xs"
          aria-label="Skip BG music track"
          onClick={() => onAction('vibe_skip_track')}
        >
          ⏭
        </button>
        <button
          type="button"
          class="btn btn--xs"
          onClick={() => onSetVibeShuffle?.(!transport.vibe_shuffle)}
        >
          {transport.vibe_shuffle ? 'Shuffle' : 'Order'}
        </button>
        <label class="dsp-group">
          <span class="dsp-label">BG {Math.round(transport.vibe_intermission_db ?? -6)}dB</span>
          <input
            class="compact-slider"
            type="range"
            min="-30"
            max="0"
            step="1"
            aria-label="BG Music intermission volume trim dB"
            value={transport.vibe_intermission_db ?? -6}
            onInput={(e) => onSetVibeTrim?.(Number(e.currentTarget.value))}
          />
        </label>
        <button type="button" class="btn btn--xs" onClick={() => setBgFolderOpen((v) => !v)}>
          Folder
        </button>
      </div>

      {bgFolderOpen && (
        <form class="inline-form" onSubmit={handleBgFolderSubmit}>
          <input
            class="field-input field-input--compact"
            type="text"
            aria-label="BG Music folder path"
            placeholder="/path/to/bg-music"
            value={bgFolderDraft}
            onInput={(e) => setBgFolderDraft(e.currentTarget.value)}
          />
          {onPickFolder && (
            <button
              type="button"
              class="btn btn--xs"
              onClick={async () => {
                const picked = await onPickFolder('Select BG Music Folder').catch(() => null)
                if (picked) {
                  setBgFolderDraft(picked)
                  onLoadVibeFolder(picked)
                  setBgFolderOpen(false)
                }
              }}
            >
              Browse…
            </button>
          )}
          <button type="submit" class="btn btn--xs btn--accent">
            Load BG Music Folder
          </button>
        </form>
      )}

      <div class="deck-output-row">
        <label class="deck-output-label">
          <span class="dsp-label">STAGE + BG OUT</span>
          <select
            class="field-select field-select--compact"
            aria-label="Stage audio output device"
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
        </label>
        <select
          class="field-select field-select--compact deck-routing-select"
          aria-label="Stage audio output routing"
          value={transport.audio_routing ?? 'unified_stereo'}
          onChange={(e) => onSetAudioOutput?.(transport.audio_device ?? null, e.currentTarget.value)}
        >
          <option value="unified_stereo">Stereo (1/2)</option>
          <option value="split_four_channel">Split (1/2 · 3/4)</option>
        </select>
      </div>
    </section>
  )
}
