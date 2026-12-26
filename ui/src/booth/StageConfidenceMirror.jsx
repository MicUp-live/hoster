import { useEffect, useRef } from 'preact/hooks'
import './decks.css'

export function StageConfidenceMirror({ projection, cdgFrameRgba, fill = false }) {
  const canvasRef = useRef(null)
  const scene = projection?.scene ?? 'idle'
  const visual = projection?.visual_mode ?? { kind: 'idle_backdrop' }
  const isCdg = scene === 'performance' && visual.kind === 'cdg_canvas'

  useEffect(() => {
    const canvas = canvasRef.current
    if (!canvas || !cdgFrameRgba || !isCdg) return
    const width = visual.width || 300
    const height = visual.height || 216
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width
      canvas.height = height
    }
    const ctx = canvas.getContext('2d')
    if (ctx && cdgFrameRgba.length === width * height * 4) {
      const imageData = new ImageData(new Uint8ClampedArray(cdgFrameRgba), width, height)
      ctx.putImageData(imageData, 0, 0)
    }
  }, [cdgFrameRgba, isCdg, visual.width, visual.height])

  const activeLrcLine =
    visual.kind === 'lrc' &&
    Array.isArray(visual.lines) &&
    typeof visual.active_index === 'number'
      ? visual.lines[visual.active_index] ?? ''
      : ''

  return (
    <div
      class={fill ? 'stage-mirror stage-mirror--fill' : 'stage-mirror'}
      aria-label="Live Stage Confidence Preview"
      title={`Stage TV: ${scene}`}
    >
      {isCdg ? (
        <canvas ref={canvasRef} class="stage-mirror-canvas" />
      ) : (
        <div class="stage-mirror-card">
          <span class="stage-mirror-badge">
            {scene === 'performance'
              ? visual.kind === 'video'
                ? 'VIDEO'
                : visual.kind === 'lrc'
                  ? 'LYRICS'
                  : 'LIVE'
              : scene === 'call_to_stage'
                ? 'UP NEXT'
                : 'IDLE'}
          </span>
          <span class="stage-mirror-text">
            {activeLrcLine ||
              projection?.on_stage?.singer_name ||
              (projection?.on_deck?.[0] ? `Next: ${projection.on_deck[0].singer_name}` : 'Stage Ready')}
          </span>
        </div>
      )}
    </div>
  )
}
