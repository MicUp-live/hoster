import { render } from 'preact'
import { useEffect } from 'preact/hooks'
import '../styles/tokens.css'
import '../styles/base.css'
import { loadCustomizationProfile, profileSignal } from '../shared/profile.js'

function BoothApp() {
  useEffect(() => {
    loadCustomizationProfile().catch((err) => {
      console.error('Failed to load customization profile:', err)
    })
  }, [])

  const profileName = profileSignal.value?.theme?.name ?? 'Dark Sticker Energy'

  return (
    <main class="booth-shell">
      <header class="sticker-card booth-header">
        <h1 class="booth-title">MicUp.live Hoster</h1>
        <span class="booth-badge">{profileName}</span>
      </header>
    </main>
  )
}

render(<BoothApp />, document.getElementById('app'))
