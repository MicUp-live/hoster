import { useEffect, useRef } from 'preact/hooks'
import { syncVideoToAudioClock } from './sync.js'
import './stage.css'

export { syncVideoToAudioClock }

function qrDataUrl(svgMarkup) {
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svgMarkup)}`
}

export function StageDisplay({ projection, cdgFrameRgba, showCornerQr = true }) {
  const videoRef = useRef(null)
  const canvasRef = useRef(null)

  useEffect(() => {
    if (projection?.visual_mode?.kind === 'video') {
      syncVideoToAudioClock(
        videoRef.current,
        projection.audio_pts_ms,
        projection.tempo_ratio,
        projection.is_playing ?? true
      )
    }
  }, [
    projection?.audio_pts_ms,
    projection?.tempo_ratio,
    projection?.is_playing,
    projection?.visual_mode?.kind,
    projection?.visual_mode?.media_token,
  ])

  useEffect(() => {
    const canvas = canvasRef.current
    if (!canvas || !cdgFrameRgba || projection?.visual_mode?.kind !== 'cdg_canvas') return
    const width = projection.visual_mode.width || 300
    const height = projection.visual_mode.height || 216
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width
      canvas.height = height
    }
    const ctx = canvas.getContext('2d')
    if (ctx && cdgFrameRgba.length === width * height * 4) {
      const imageData = new ImageData(new Uint8ClampedArray(cdgFrameRgba), width, height)
      ctx.putImageData(imageData, 0, 0)
    }
  }, [cdgFrameRgba, projection?.visual_mode])

  const scene = projection?.scene ?? 'idle'
  const onStage = projection?.on_stage ?? null
  const onDeck = projection?.on_deck ?? []
  const qrSrc = projection?.qr_svg ? qrDataUrl(projection.qr_svg) : null

  return (
    <main class="stage-viewport" aria-label="Stage Display">
      {scene === 'idle' && (
        <section class="stage-idle-grid">
          <div class="stage-rotation-stack">
            <article class="stage-now-card">
              <p class="stage-eyebrow">ON STAGE</p>
              <h1 class="stage-singer-name">{onStage ? onStage.singer_name : 'STAGE READY'}</h1>
              <p class="stage-song-meta">
                {onStage ? `${onStage.song_title} — ${onStage.song_artist}` : 'Waiting for next singer'}
              </p>
            </article>

            {onDeck.map((singer, idx) => (
              <article class="stage-deck-card" key={`${singer.singer_name}-${idx}`}>
                <p class="stage-eyebrow stage-eyebrow--deck">
                  {idx === 0 ? 'ON DECK' : 'IN THE HOLE'}
                </p>
                <p class="stage-song-meta">
                  {singer.singer_name} — {singer.song_title}
                </p>
              </article>
            ))}
          </div>

          {qrSrc && (
            <aside class="stage-qr-panel">
              <p class="stage-eyebrow">REQUEST A SONG</p>
              <div class="stage-qr-frame">
                <img class="stage-qr-img" src={qrSrc} alt="Scan to request a song" />
              </div>
              {projection.join_url && <p class="stage-join-url">{projection.join_url}</p>}
            </aside>
          )}
        </section>
      )}

      {scene === 'call_to_stage' && (
        <section class="stage-bumper">
          <article class="stage-bumper-card">
            <p class="stage-eyebrow">UP NEXT ON STAGE</p>
            <h1 class="stage-singer-name">{onStage?.singer_name ?? 'Next Singer'}</h1>
            <p class="stage-song-meta">
              {onStage ? `${onStage.song_title} — ${onStage.song_artist}` : ''}
            </p>
          </article>
        </section>
      )}

      {scene === 'performance' && (
        <section class="stage-perf-layer">
          {projection?.visual_mode?.kind === 'cdg_canvas' && (
            <canvas ref={canvasRef} class="stage-cdg-canvas" />
          )}

          {projection?.visual_mode?.kind === 'video' && (
            <video
              ref={videoRef}
              class="stage-video-slave"
              src={`stage-media://localhost/${projection.visual_mode.media_token}`}
              muted
              autoPlay
              playsInline
            />
          )}

          {projection?.visual_mode?.kind === 'lrc' && (
            <div class="stage-lrc-box">
              {projection.visual_mode.lines.map((line, idx) => (
                <p
                  key={idx}
                  class={
                    idx === projection.visual_mode.active_index
                      ? 'stage-lrc-line stage-lrc-line--active'
                      : 'stage-lrc-line'
                  }
                >
                  {line}
                </p>
              ))}
            </div>
          )}

          {projection?.visual_mode?.kind === 'visualizer' && (
            <div class="stage-visualizer-card">
              <p class="stage-eyebrow">NOW PERFORMING</p>
              <h1 class="stage-singer-name">{onStage?.singer_name ?? 'Live on Stage'}</h1>
              <p class="stage-song-meta">
                {onStage ? `${onStage.song_title} — ${onStage.song_artist}` : ''}
              </p>
            </div>
          )}

          {showCornerQr && qrSrc && (
            <div class="stage-corner-qr">
              <img class="stage-qr-img" src={qrSrc} alt="Scan to request a song" />
            </div>
          )}
        </section>
      )}

      <footer class="stage-ticker">
        <span>{projection?.announcement || 'MicUp.live Stage Display'}</span>
        <span>{onDeck[0] ? `On Deck: ${onDeck[0].singer_name}` : ''}</span>
      </footer>
    </main>
  )
}
