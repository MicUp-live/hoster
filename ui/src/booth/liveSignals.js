import { computed, signal } from '@preact/signals'

// High-frequency live streams isolated from BoothApp root state so 30Hz CD+G
// frames and 10Hz playhead ticks only re-render leaf canvas/scrubber components.
export const stageCdgSignal = signal(null)
export const previewCdgSignal = signal(null)
export const stageTickSignal = signal({
  audio_pts_ms: 0,
  duration_ms: null,
  is_playing: false,
  vibe_now_playing: null,
  cue: null,
})
export const previewTickSignal = signal(null)

// Low-frequency derived signals so deck parents only re-render on state transitions.
export const previewQueueItemIdSignal = computed(() =>
  previewTickSignal.value?.active ? previewTickSignal.value.queue_item_id ?? null : null
)
export const stageIsPlayingSignal = computed(() =>
  stageTickSignal.value?.is_playing ?? null
)
