export const DEFAULT_SONG_DURATION_MS = 240_000

export const DECLINE_REASON_PRESETS = [
  "Don't have track",
  'Already sang tonight',
  'Closing soon',
  'Inappropriate',
]

export function formatDurationMs(ms) {
  if (!Number.isFinite(ms) || ms <= 0) return '0:00'
  const totalSec = Math.floor(ms / 1000)
  const m = Math.floor(totalSec / 60)
  const s = totalSec % 60
  return `${m}:${String(s).padStart(2, '0')}`
}

export function formatWaitLabel(waitMs) {
  if (!Number.isFinite(waitMs) || waitMs <= 30_000) return 'Up next'
  const mins = Math.max(1, Math.round(waitMs / 60_000))
  return `~${mins}m wait`
}

/**
 * Computes cumulative estimated wait time (ms) before each active queue item starts.
 * Subtracts elapsed playback (`activePtsMs`) from the head item when playing.
 */
export function computeWaitTimesMs(queue, queueTrackMeta = {}, activePtsMs = 0) {
  let cumulative = 0
  return queue.map((item, idx) => {
    const wait = cumulative
    const meta = queueTrackMeta[item.id] ?? queueTrackMeta[String(item.id)]
    const rawDur = meta?.duration_ms && meta.duration_ms > 0 ? meta.duration_ms : DEFAULT_SONG_DURATION_MS
    const tempo = Number.isFinite(item.tempo_ratio) && item.tempo_ratio > 0 ? item.tempo_ratio : 1.0
    const scaledDur = Math.round(rawDur / tempo)
    const remaining =
      idx === 0 && activePtsMs > 0 ? Math.max(0, scaledDur - activePtsMs) : scaledDur
    cumulative += remaining
    return wait
  })
}

/**
 * Classifies local playback readiness for a queue item.
 * Returns 'ready' | 'external' | 'unavailable' | 'missing'.
 */
export function getTrackStatus(item, queueTrackMeta = {}) {
  const meta = queueTrackMeta[item.id] ?? queueTrackMeta[String(item.id)]
  if (meta?.has_local_file && meta?.is_available) return 'ready'
  if (meta?.has_local_file && !meta?.is_available) return 'unavailable'
  if (item.video_url && item.video_url.trim().length > 0) return 'external'
  return 'missing'
}

/**
 * Collects unique singer names from tonight's session only (cross-night memory belongs in micup.live).
 */
export function collectTonightSingers(queue = [], history = [], stagingQueue = []) {
  const seen = new Map()
  for (const list of [queue, history, stagingQueue]) {
    for (const item of list) {
      const name = item?.singer_name?.trim()
      if (!name) continue
      const key = name.toLowerCase()
      if (!seen.has(key)) seen.set(key, name)
    }
  }
  return Array.from(seen.values()).sort((a, b) => a.localeCompare(b))
}
