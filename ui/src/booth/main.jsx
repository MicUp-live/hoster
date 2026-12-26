import { render } from 'preact'
import { useEffect, useMemo, useRef, useState } from 'preact/hooks'
import { listen } from '@tauri-apps/api/event'
import '../styles/tokens.css'
import '../styles/base.css'
import './booth.css'
import { loadCustomizationProfile, profileSignal } from '../shared/profile.js'
import { buildShortcutMap, matchKeyboardEvent } from '../shared/shortcuts.js'
import { TransportHeader } from './TransportHeader.jsx'
import { QueuePane } from './QueuePane.jsx'
import { LibraryPane } from './LibraryPane.jsx'
import { SyncDialog, WalkupDialog } from './BoothModals.jsx'

async function invokeTauri(cmd, args = {}) {
  const internals = window.__TAURI_INTERNALS__
  if (!internals || typeof internals.invoke !== 'function') {
    return null
  }
  return internals.invoke(cmd, args)
}

export function BoothApp() {
  const searchInputRef = useRef(null)
  const handleActionRef = useRef(null)
  const [snapshot, setSnapshot] = useState({
    active_show: null,
    active_queue: [],
    history: [],
    display_status: { status: 'detached', preferred_monitor_id: null },
    pat_configured: false,
    library_roots: [],
    brand_preferences: [],
    transport: {
      scene: 'idle',
      is_playing: false,
      tempo_ratio: 1.0,
      multiplex_mode: 'stereo',
      vibe_playing: true,
      audio_pts_ms: 0,
    },
  })
  const [monitors, setMonitors] = useState([])
  const [query, setQuery] = useState('')
  const [results, setResults] = useState([])
  const [walkupOpen, setWalkupOpen] = useState(false)
  const [walkupTrack, setWalkupTrack] = useState(null)
  const [syncOpen, setSyncOpen] = useState(false)
  const [conflict, setConflict] = useState(null)
  const [errorBanner, setErrorBanner] = useState('')

  const reportError = (err) => {
    setErrorBanner(typeof err === 'string' ? err : err?.message ?? String(err))
  }

  const refresh = async () => {
    const snap = await invokeTauri('get_booth_snapshot')
    if (snap) setSnapshot(snap)
    const mons = await invokeTauri('list_stage_monitors')
    if (Array.isArray(mons)) setMonitors(mons)
  }

  const runIpc = async (fn) => {
    setErrorBanner('')
    try {
      await fn()
    } catch (err) {
      reportError(err)
    }
  }

  const shortcutMap = useMemo(
    () => buildShortcutMap(profileSignal.value?.bindings?.keyboard ?? []),
    [profileSignal.value]
  )

  const handleAction = async (action) => {
    if (action === 'focus_search') {
      searchInputRef.current?.focus()
      return
    }
    await invokeTauri('dispatch_booth_action_cmd', { action })
    await refresh()
  }
  handleActionRef.current = handleAction

  useEffect(() => {
    loadCustomizationProfile().catch(reportError)
    refresh().catch(reportError)

    if (!window.__TAURI_INTERNALS__) return undefined
    let disposed = false
    const cleanups = []

    Promise.all([
      listen('booth:action', (event) => {
        if (event?.payload) {
          runIpc(() => handleActionRef.current?.(event.payload))
        }
      }),
      listen('stage:display-status', (event) => {
        if (event?.payload) {
          setSnapshot((prev) => ({ ...prev, display_status: event.payload }))
          invokeTauri('list_stage_monitors')
            .then((mons) => Array.isArray(mons) && setMonitors(mons))
            .catch(reportError)
        }
      }),
    ])
      .then((unsubs) => {
        if (disposed) {
          unsubs.forEach((u) => u())
        } else {
          cleanups.push(...unsubs)
        }
      })
      .catch(reportError)

    return () => {
      disposed = true
      cleanups.forEach((u) => u())
    }
  }, [])

  useEffect(() => {
    const onKeyDown = (event) => {
      const action = matchKeyboardEvent(event, shortcutMap)
      if (!action) return
      event.preventDefault()
      runIpc(() => handleActionRef.current?.(action))
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [shortcutMap])

  const handleQueryChange = async (nextQuery) => {
    setQuery(nextQuery)
    const hits = await invokeTauri('search_library_cmd', { query: nextQuery, limit: 50 })
    if (Array.isArray(hits)) setResults(hits)
  }

  const handleCreateOfflineShow = async () => {
    await invokeTauri('create_offline_show_cmd', {
      name: 'Friday Karaoke Night',
      venueName: 'Main Stage',
    })
    await refresh()
  }

  const handleWalkupSubmit = async (req) => {
    let showId = snapshot.active_show?.id
    if (!showId) {
      const created = await invokeTauri('create_offline_show_cmd', {
        name: 'Offline Karaoke Show',
        venueName: '',
      })
      showId = created?.id
    }
    if (!showId) return
    await invokeTauri('add_walkup_cmd', { req: { ...req, show_id: showId } })
    await refresh()
  }

  const handleMoveItem = async (idx, delta) => {
    if (!snapshot.active_show) return
    const ids = snapshot.active_queue.map((i) => i.id)
    const target = idx + delta
    if (target < 0 || target >= ids.length) return
    ;[ids[idx], ids[target]] = [ids[target], ids[idx]]
    await invokeTauri('reorder_queue_cmd', {
      showId: snapshot.active_show.id,
      orderedIds: ids,
    })
    await refresh()
  }

  return (
    <main class="booth-shell">
      <TransportHeader
        transport={snapshot.transport}
        activeSinger={snapshot.active_queue[0] ?? null}
        displayStatus={snapshot.display_status}
        monitors={monitors}
        patConfigured={snapshot.pat_configured}
        onAction={(a) => runIpc(() => handleAction(a))}
        onSelectMonitor={(id) =>
          runIpc(async () => {
            await invokeTauri('assign_stage_monitor', { monitorId: id })
            await refresh()
          })
        }
        onOpenWalkup={() => {
          setWalkupTrack(null)
          setWalkupOpen(true)
        }}
        onOpenSync={() => setSyncOpen(true)}
      />

      {errorBanner && (
        <div class="conflict-banner" role="alert">
          <p class="conflict-text">{errorBanner}</p>
          <button type="button" class="btn btn--sm" onClick={() => setErrorBanner('')}>
            Dismiss
          </button>
        </div>
      )}

      <div class="booth-columns">
        <QueuePane
          show={snapshot.active_show}
          queue={snapshot.active_queue}
          history={snapshot.history}
          conflict={conflict}
          onCreateOfflineShow={() => runIpc(handleCreateOfflineShow)}
          onSetShowStatus={(status) =>
            snapshot.active_show &&
            runIpc(async () => {
              await invokeTauri('set_show_status_cmd', {
                showId: snapshot.active_show.id,
                status,
              })
              await refresh()
            })
          }
          onUpdateAnnouncement={(announcement) =>
            snapshot.active_show &&
            runIpc(async () => {
              await invokeTauri('update_announcement_cmd', {
                showId: snapshot.active_show.id,
                announcement,
              })
              await refresh()
            })
          }
          onCallToStage={(itemId) =>
            snapshot.active_show &&
            runIpc(async () => {
              await invokeTauri('call_to_stage_cmd', {
                showId: snapshot.active_show.id,
                itemId,
              })
              await refresh()
            })
          }
          onStepItemKey={(itemId, keyChange) =>
            runIpc(async () => {
              await invokeTauri('update_queue_item_key_cmd', { itemId, keyChange })
              await refresh()
            })
          }
          onDeferThree={(itemId) =>
            snapshot.active_show &&
            runIpc(async () => {
              await invokeTauri('defer_three_cmd', {
                showId: snapshot.active_show.id,
                itemId,
              })
              await refresh()
            })
          }
          onMoveItem={(idx, d) => runIpc(() => handleMoveItem(idx, d))}
          onRemoveItem={(itemId) =>
            runIpc(async () => {
              await invokeTauri('remove_queue_item_cmd', { itemId })
              await refresh()
            })
          }
          onRequeueHistory={(historyItemId) =>
            snapshot.active_show &&
            runIpc(async () => {
              await invokeTauri('requeue_from_history_cmd', {
                showId: snapshot.active_show.id,
                historyItemId,
              })
              await refresh()
            })
          }
          onResolveConflict={() => setConflict(null)}
        />

        <LibraryPane
          searchInputRef={searchInputRef}
          query={query}
          results={results}
          libraryRoots={snapshot.library_roots}
          brandPreferences={snapshot.brand_preferences}
          onQueryChange={(q) => runIpc(() => handleQueryChange(q))}
          onQueueTrack={(group, rendition) => {
            setWalkupTrack({
              title: group.title,
              artist: group.artist,
              track_id: rendition.id,
              song_id: rendition.song_id,
            })
            setWalkupOpen(true)
          }}
          onScanRoot={(rootPath) =>
            runIpc(async () => {
              await invokeTauri('scan_library_root_cmd', { rootPath })
              await refresh()
            })
          }
          onSaveBrands={(brands) =>
            runIpc(async () => {
              await invokeTauri('set_brand_preferences_cmd', { brands })
              await refresh()
            })
          }
        />
      </div>

      <WalkupDialog
        open={walkupOpen}
        initialTrack={walkupTrack}
        onClose={() => setWalkupOpen(false)}
        onSubmit={(req) => runIpc(() => handleWalkupSubmit(req))}
      />

      <SyncDialog
        open={syncOpen}
        patConfigured={snapshot.pat_configured}
        onClose={() => setSyncOpen(false)}
        onSavePat={async (pat) => {
          await invokeTauri('save_pat', { pat })
          await refresh()
        }}
        onClearPat={() =>
          runIpc(async () => {
            await invokeTauri('clear_pat')
            await refresh()
          })
        }
      />
    </main>
  )
}

if (typeof document !== 'undefined' && document.getElementById('app')) {
  render(<BoothApp />, document.getElementById('app'))
}
