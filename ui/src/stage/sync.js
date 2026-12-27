/**
 * Keeps muted `<video>` playback tightly slaved to the Rust master `AudioClock`
 * (`<= 25ms` drift budget via soft ±2% rate nudge and >60ms hard snap, HC02).
 */
export function syncVideoToAudioClock(videoEl, audioPtsMs, tempoRatio, isPlaying = true) {
  if (!videoEl || !Number.isFinite(audioPtsMs)) return
  if (videoEl.readyState < 1 || videoEl.seeking) return

  const targetSec = Math.max(0, audioPtsMs) / 1000
  if (!isPlaying) {
    if (!videoEl.paused) videoEl.pause()
    if (Math.abs((targetSec - videoEl.currentTime) * 1000) > 60) {
      videoEl.currentTime = targetSec
    }
    return
  }
  if (videoEl.paused) {
    const playPromise = videoEl.play?.()
    if (playPromise && typeof playPromise.catch === 'function') {
      playPromise.catch(() => {})
    }
  }
  const baseRate = Number.isFinite(tempoRatio) ? Math.min(1.2, Math.max(0.8, tempoRatio)) : 1.0
  const driftMs = (targetSec - videoEl.currentTime) * 1000

  if (Math.abs(driftMs) > 60) {
    videoEl.currentTime = targetSec
    videoEl.playbackRate = baseRate
  } else if (Math.abs(driftMs) > 15) {
    const nudge = driftMs > 0 ? 1.02 : 0.98
    videoEl.playbackRate = baseRate * nudge
  } else {
    videoEl.playbackRate = baseRate
  }
}
