import { signal } from '@preact/signals'

export const profileSignal = signal(null)

export function applyProfileTokens(profile) {
  if (!profile?.theme?.css_vars || typeof document === 'undefined') return
  const root = document.documentElement
  for (const [key, value] of Object.entries(profile.theme.css_vars)) {
    root.style.setProperty(key, value)
  }
}

export async function loadCustomizationProfile() {
  if (typeof window !== 'undefined' && window.__TAURI_INTERNALS__) {
    const { invoke } = await import('@tauri-apps/api/core')
    const profile = await invoke('get_customization_profile')
    profileSignal.value = profile
    applyProfileTokens(profile)
    return profile
  }
  return null
}
