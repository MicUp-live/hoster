export function TransportHeader({
  transport,
  activeSinger,
  displayStatus,
  monitors,
  onAction,
  onSelectMonitor,
  onOpenWalkup,
  onOpenSync,
  patConfigured,
}) {
  const keyChange = activeSinger?.key_change ?? 0
  const keyLabel = keyChange > 0 ? `+${keyChange}` : `${keyChange}`
  const attached = displayStatus?.status === 'attached'
  const currentMonitorId = attached ? displayStatus.monitor?.id : ''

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
                : 'Intermission — Vibe Bus Active'}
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

        <div class="transport-dsp" aria-label="Pitch and Multiplex Controls">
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
            Vibe: {transport.vibe_playing ? 'Playing' : 'Paused'}
          </button>

          <button type="button" class="btn btn--sm" onClick={onOpenSync}>
            {patConfigured ? 'micup.live Connected' : 'Connect micup.live'}
          </button>
        </div>
      </div>

      <div class="waveform-strip" aria-label="Track cue overview">
        <span class="cue-marker cue-marker--lead">Lead-In</span>
        <div class="waveform-track">
          <div class="waveform-playhead" />
        </div>
        <span class="cue-marker cue-marker--tail">Tail-Out</span>
      </div>
    </header>
  )
}
