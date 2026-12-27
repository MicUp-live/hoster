import { signal } from '@preact/signals'
import { render } from 'preact'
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
          const [u1, u2, u3] = await Promise.all([
            webview.listen('stage:projection', (event) => {
              stageProjectionSignal.value = event.payload
            }),
            webview.listen('stage:cdg-frame', (event) => {
              cdgFrameSignal.value = event.payload
            }),
            webview.listen('playback:tick', (event) => {
              const tick = event.payload
              if (!tick) return
              stageProjectionSignal.value = {
                ...stageProjectionSignal.value,
                audio_pts_ms: tick.audio_pts_ms,
                is_playing: tick.is_playing,
                visual_mode: tick.visual_mode ?? stageProjectionSignal.value.visual_mode,
              }
            }),
          ])
          if (disposed) {
            u1()
            u2()
            u3()
          } else {
            unlistenProjection = u1
            unlistenCdg = u2
            unlistenTick = u3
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

  return (
    <StageDisplay
      projection={stageProjectionSignal.value}
      cdgFrameRgba={cdgFrameSignal.value}
      showCornerQr={showCornerQr}
    />
  )
}

render(<StageApp />, document.getElementById('stage-root'))
