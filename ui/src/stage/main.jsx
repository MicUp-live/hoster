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

    let unlistenProjection = null
    let unlistenCdg = null
    if (typeof window !== 'undefined' && window.__TAURI_INTERNALS__) {
      import('@tauri-apps/api/event')
        .then(async ({ listen }) => {
          unlistenProjection = await listen('stage:projection', (event) => {
            stageProjectionSignal.value = event.payload
          })
          unlistenCdg = await listen('stage:cdg-frame', (event) => {
            cdgFrameSignal.value = event.payload
          })
        })
        .catch((err) => {
          console.error('Failed to subscribe to stage events:', err)
        })
    }

    return () => {
      unlistenProjection?.()
      unlistenCdg?.()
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
