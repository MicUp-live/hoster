import { useEffect, useMemo, useRef, useState } from 'preact/hooks'
import { drawCdgFrame } from '../shared/cdgFrame.js'
import { syncVideoToAudioClock } from './sync.js'
import './stage.css'

export { syncVideoToAudioClock }

function qrDataUrl(svgMarkup) {
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svgMarkup)}`
}

function StageCdgCanvas({ cdgSignal, cdgFrameRgba, width, height }) {
  const canvasRef = useRef(null)
  const frame = cdgSignal ? cdgSignal.value : cdgFrameRgba

  useEffect(() => {
    drawCdgFrame(canvasRef.current, frame, width || 300, height || 216)
  }, [frame, width, height])

  return <canvas ref={canvasRef} class="stage-cdg-canvas" />
}

function StageVideoPlayer({
  mediaToken,
  tickSignal,
  fallbackPtsMs,
  tempoRatio,
  fallbackPlaying,
  onStage,
}) {
  const videoRef = useRef(null)
  const [videoFailedToken, setVideoFailedToken] = useState(null)
  const tick = tickSignal?.value
  const audioPtsMs = tick?.audio_pts_ms ?? fallbackPtsMs
  const isPlaying = tick?.is_playing ?? fallbackPlaying
  const sourceRate = tick?.tempo_ratio ?? tempoRatio
  const videoFailed = !mediaToken || videoFailedToken === mediaToken

  useEffect(() => {
    if (!videoFailed) {
      syncVideoToAudioClock(videoRef.current, audioPtsMs, sourceRate, isPlaying)
    }
  }, [audioPtsMs, sourceRate, isPlaying, mediaToken, videoFailed])

  if (videoFailed) {
    return (
      <div class="stage-visualizer-card">
        <p class="stage-eyebrow">NOW PERFORMING</p>
        <h1 class="stage-singer-name">{onStage?.singer_name ?? 'Live on Stage'}</h1>
        <p class="stage-song-meta">
          {onStage ? `${onStage.song_title} — ${onStage.song_artist}` : ''}
        </p>
      </div>
    )
  }

  return (
    <video
      key={mediaToken}
      ref={videoRef}
      class="stage-video-slave"
      src={`stage-media://localhost/${mediaToken}`}
      muted
      autoPlay
      playsInline
      onLoadedMetadata={() =>
        syncVideoToAudioClock(videoRef.current, audioPtsMs, sourceRate, isPlaying)
      }
      onError={(e) => {
        console.error('Stage video error', e?.currentTarget?.error)
        setVideoFailedToken(mediaToken)
      }}
    />
  )
}

export function StageDisplay({
  projection,
  cdgFrameRgba,
  cdgSignal = null,
  tickSignal = null,
  stageProfile,
}) {
  const activeLrcRef = useRef(null)
  const [tickerIndex, setTickerIndex] = useState(0)

  useEffect(() => {
    if (projection?.visual_mode?.kind !== 'lrc') return
    activeLrcRef.current?.scrollIntoView?.({ block: 'center', behavior: 'smooth' })
  }, [projection?.visual_mode?.kind, projection?.visual_mode?.active_index])

  const scene = projection?.scene ?? 'idle'
  const onStage = projection?.on_stage ?? null
  const onDeck = projection?.on_deck ?? []
  const tickerInterval = stageProfile?.ticker_interval_ms ?? 8000
  const deckSize = onDeck.length

  useEffect(() => {
    setTickerIndex(0)
    if (deckSize < 2 || !Number.isFinite(tickerInterval) || tickerInterval <= 0) return
    const timer = setInterval(() => setTickerIndex((idx) => (idx + 1) % deckSize), tickerInterval)
    return () => clearInterval(timer)
  }, [deckSize, tickerInterval, onDeck[0]?.singer_name])
  const safeTickerIdx = tickerIndex < deckSize ? tickerIndex : 0
  const tickerSinger = onDeck[safeTickerIdx] ?? onDeck[0]
  const tickerLabel = safeTickerIdx === 0 ? 'On Deck' : safeTickerIdx === 1 ? 'In the Hole' : 'Up Next'
  const showCornerQr = stageProfile?.show_corner_qr_during_performance ?? true
  const ambient = stageProfile?.idle_backdrop === 'ambient_visualizer'
  const qrSrc = useMemo(
    () => (projection?.qr_svg ? qrDataUrl(projection.qr_svg) : null),
    [projection?.qr_svg]
  )
  const lrcLines = Array.isArray(projection?.visual_mode?.lines)
    ? projection.visual_mode.lines
    : []

  return (
    <main class="stage-viewport" data-ambient={String(Boolean(ambient && scene !== 'performance'))} aria-label="Stage Display">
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
            <StageCdgCanvas
              cdgSignal={cdgSignal}
              cdgFrameRgba={cdgFrameRgba}
              width={projection.visual_mode.width}
              height={projection.visual_mode.height}
            />
          )}

          {projection?.visual_mode?.kind === 'video' && (
            <StageVideoPlayer
              mediaToken={projection.visual_mode.media_token ?? null}
              tickSignal={tickSignal}
              fallbackPtsMs={projection.audio_pts_ms}
              tempoRatio={projection.tempo_ratio}
              fallbackPlaying={projection.is_playing ?? true}
              onStage={onStage}
            />
          )}

          {projection?.visual_mode?.kind === 'lrc' && (
            <div class="stage-lrc-box">
              {lrcLines.map((line, idx) => (
                <p
                  key={idx}
                  ref={idx === projection.visual_mode.active_index ? activeLrcRef : null}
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
        <span>{tickerSinger ? `${tickerLabel}: ${tickerSinger.singer_name}` : ''}</span>
      </footer>
    </main>
  )
}
