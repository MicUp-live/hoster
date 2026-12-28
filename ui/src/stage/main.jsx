import { signal } from '@preact/signals'
import { Component, render } from 'preact'
import { useEffect } from 'preact/hooks'
import '../styles/tokens.css'
import '../styles/base.css'
import { loadCustomizationProfile, profileSignal } from '../shared/profile.js'
import { StageDisplay } from './StageDisplay.jsx'

const stageProjectionSignal = signal({
  scene: 'idle',
  on_stage: null,
  on_deck: [],
  announcement: null,
  join_url: null,
  qr_svg: null,
  visual_mode: { kind: 'idle_backdrop' },
  audio_pts_ms: 0,
  tempo_ratio: 1.0,
})

const cdgFrameSignal = signal(null)
const stageTickSignal = signal({ audio_pts_ms: 0, is_playing: false })

class StageErrorBoundary extends Component {
  constructor(props) {
    super(props)
    this.state = { hasError: false }
  }

  static getDerivedStateFromError() {
    return { hasError: true }
  }

  componentDidUpdate(prevProps) {
    if (this.state.hasError && prevProps.resetKey !== this.props.resetKey) {
      this.setState({ hasError: false })
    }
  }

  componentDidCatch(err) {
    console.error('StageDisplay render error:', err)
  }

  render() {
    if (this.state.hasError) {
      return (
        <main class="stage-viewport" aria-label="Stage Display Fallback">
          <section class="stage-bumper">
            <article class="stage-bumper-card">
              <p class="stage-eyebrow">MICUP.LIVE</p>
              <h1 class="stage-singer-name">STAGE READY</h1>
            </article>
          </section>
        </main>
      )
    }
    return this.props.children
  }
}

function StageApp() {
  useEffect(() => {
    loadCustomizationProfile().catch((err) => {
      console.error('Failed to load customization profile:', err)
    })

    let disposed = false
    let unlistenProjection = null
    let unlistenCdg = null
    let unlistenTick = null
    if (typeof window !== 'undefined' && window.__TAURI_INTERNALS__) {
      window.__TAURI_INTERNALS__
        .invoke('get_stage_projection_cmd')
        .then((proj) => {
          if (!disposed && proj) stageProjectionSignal.value = proj
        })
        .catch(() => {})

      import('@tauri-apps/api/webviewWindow')
        .then(async ({ getCurrentWebviewWindow }) => {
          // Backend uses `app.emit_to("stage", ...)`; webview-targeted events require a webview listener.
          const webview = getCurrentWebviewWindow()
          const results = await Promise.allSettled([
            webview.listen('stage:projection', (event) => {
              const next = event.payload
              if (next?.scene !== 'performance' || next?.visual_mode?.kind !== 'cdg_canvas') {
                cdgFrameSignal.value = null
              }
              stageTickSignal.value = {
                audio_pts_ms: next?.audio_pts_ms ?? 0,
                is_playing: next?.is_playing ?? false,
                tempo_ratio: next?.scene === 'performance' &&
                    stageProjectionSignal.value?.scene === 'performance'
                  ? stageTickSignal.value?.tempo_ratio ?? next?.tempo_ratio
                  : next?.tempo_ratio,
              }
              stageProjectionSignal.value = next
            }),
            webview.listen('stage:cdg-frame', (event) => {
              cdgFrameSignal.value = event.payload
            }),
            webview.listen('playback:tick', (event) => {
              const tick = event.payload
              if (!tick) return
              stageTickSignal.value = {
                audio_pts_ms: tick.audio_pts_ms,
                is_playing: tick.is_playing,
                tempo_ratio: tick.tempo_ratio,
              }
              const cur = stageProjectionSignal.value
              if (cur?.scene === 'performance' && tick.visual_mode) {
                const prevVm = cur.visual_mode
                const nextVm = tick.visual_mode
                const vmChanged =
                  prevVm?.kind !== nextVm?.kind ||
                  prevVm?.active_index !== nextVm?.active_index ||
                  prevVm?.media_token !== nextVm?.media_token
                if (vmChanged) {
                  stageProjectionSignal.value = { ...cur, visual_mode: nextVm }
                }
              }
            }),
          ])
          const unsubs = results
            .filter((r) => r.status === 'fulfilled')
            .map((r) => r.value)
          if (disposed) {
            unsubs.forEach((u) => u())
          } else {
            unlistenProjection = () => unsubs.forEach((u) => u())
          }
        })
        .catch((err) => {
          console.error('Failed to subscribe to stage events:', err)
        })
    }

    const onKeyDown = (e) => {
      if (!window.__TAURI_INTERNALS__) return
      if (e.key === 'Escape') {
        e.preventDefault()
        window.__TAURI_INTERNALS__.invoke('stage_escape_cmd').catch(() => {})
      } else if (e.key === 'F11') {
        e.preventDefault()
        window.__TAURI_INTERNALS__.invoke('stage_toggle_fullscreen_cmd').catch(() => {})
      }
    }
    const onDblClick = () => {
      if (!window.__TAURI_INTERNALS__) return
      window.__TAURI_INTERNALS__.invoke('stage_toggle_fullscreen_cmd').catch(() => {})
    }
    window.addEventListener('keydown', onKeyDown)
    window.addEventListener('dblclick', onDblClick)

    return () => {
      disposed = true
      window.removeEventListener('keydown', onKeyDown)
      window.removeEventListener('dblclick', onDblClick)
      unlistenProjection?.()
      unlistenCdg?.()
      unlistenTick?.()
    }
  }, [])

  const showCornerQr = profileSignal.value?.stage?.show_corner_qr_during_performance ?? true

  const proj = stageProjectionSignal.value
  const resetKey = `${proj?.scene ?? 'idle'}:${proj?.on_stage?.singer_name ?? ''}:${proj?.visual_mode?.kind ?? ''}`

  return (
    <StageErrorBoundary resetKey={resetKey}>
      <StageDisplay
        projection={proj}
        cdgSignal={cdgFrameSignal}
        tickSignal={stageTickSignal}
        showCornerQr={showCornerQr}
      />
    </StageErrorBoundary>
  )
}

render(<StageApp />, document.getElementById('stage-root'))
