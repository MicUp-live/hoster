import { render } from 'preact'
import { useEffect } from 'preact/hooks'
import '../styles/tokens.css'
import '../styles/base.css'
import { loadCustomizationProfile } from '../shared/profile.js'

function StageApp() {
  useEffect(() => {
    loadCustomizationProfile().catch((err) => {
      console.error('Failed to load customization profile:', err)
    })
  }, [])

  return (
    <main class="stage-shell">
      <section class="stage-card" aria-label="Stage Display">
        <h1 class="stage-heading">STAGE READY</h1>
        <p class="stage-subtitle">Waiting for next singer</p>
      </section>
    </main>
  )
}

render(<StageApp />, document.getElementById('stage-root'))
