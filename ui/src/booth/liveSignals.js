import { signal } from '@preact/signals'

/**
 * High-frequency live playback & CD+G signals kept outside BoothApp's root React/Preact
 * state so 30Hz CD+G frames and 10Hz playhead ticks only update the canvas/scrubber leaves.
 */
export const stageCdgSignal = signal(null)
export const previewCdgSignal = signal(null)

export const stageTickSignal = signal({
  audio_pts_ms: 0,
  duration_ms: 0,
  is_playing: false,
  vibe_now_playing: null,
  cue: null,
})

export const previewTickSignal = signal(null)
