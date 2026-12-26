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
    staging_queue: [],
    active_queue: [],
    history: [],
    display_status: { status: 'detached', preferred_monitor_id: null },
    pat_configured: false,
    library_roots: [],
    brand_preferences: [],
    outbox_pending: 0,
    active_conflict: null,
    transport: {
      scene: 'idle',
      is_playing: false,
      tempo_ratio: 1.0,
      multiplex_mode: 'stereo',
      vibe_playing: true,
      vibe_shuffle: true,
      vibe_intermission_db: -6.0,
      audio_device: null,
      audio_routing: 'unified_stereo',
      audio_pts_ms: 0,
      duration_ms: 0,
      vibe_now_playing: null,
      cue: { lead_in_ms: 0, tail_out_ms: 0, waveform_peaks: [] },
    },
  })
  const [stageWindowOpen, setStageWindowOpen] = useState(false)
  const [audioDevices, setAudioDevices] = useState([])
  const [scanProgress, setScanProgress] = useState(null)
  const [syncHealth, setSyncHealth] = useState({ status: 'online', message: '' })
  const [query, setQuery] = useState('')
  const [results, setResults] = useState([])
  const [walkupOpen, setWalkupOpen] = useState(false)
  const [walkupTrack, setWalkupTrack] = useState(null)
  const [syncOpen, setSyncOpen] = useState(false)
  const [errorBanner, setErrorBanner] = useState('')

  const reportError = (err) => {
    setErrorBanner(typeof err === 'string' ? err : err?.message ?? String(err))
  }

  const refresh = async () => {
    const snap = await invokeTauri('get_booth_snapshot')
    if (snap) setSnapshot(snap)
    const devs = await invokeTauri('list_audio_devices_cmd')
    if (Array.isArray(devs)) setAudioDevices(devs)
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
      listen('stage:window-visibility', (event) => {
        if (typeof event?.payload === 'boolean') {
          setStageWindowOpen(event.payload)
        }
      }),
      listen('stage:projection', (event) => {
        if (event?.payload) {
          setSnapshot((prev) => ({ ...prev, stage_projection: event.payload }))
        }
      }),
      listen('playback:tick', (event) => {
        const tick = event?.payload
        if (!tick) return
        setSnapshot((prev) => ({
          ...prev,
          transport: {
            ...prev.transport,
            audio_pts_ms: tick.audio_pts_ms,
            duration_ms: tick.duration_ms,
            is_playing: tick.is_playing,
            vibe_now_playing: tick.vibe_now_playing ?? null,
            cue: tick.cue ?? prev.transport.cue,
          },
        }))
      }),
      listen('playback:error', (event) => {
        if (event?.payload) {
          reportError(event.payload)
        }
        refresh().catch(reportError)
      }),
      listen('playback:eof', () => {
        runIpc(() => handleActionRef.current?.('complete_and_next'))
      }),
      listen('booth:snapshot-updated', () => {
        refresh().catch(reportError)
      }),
      listen('booth:conflict', (event) => {
        if (event?.payload) {
          setSnapshot((prev) => ({ ...prev, active_conflict: event.payload }))
        }
      }),
      listen('library:scan-progress', (event) => {
        const p = event?.payload
        if (!p) return
        setScanProgress(p.phase === 'done' ? null : p)
      }),
      listen('booth:sync-health', (event) => {
        if (event?.payload) setSyncHealth(event.payload)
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

  const handleCreateOfflineShow = async (name, venueName) => {
    await invokeTauri('create_offline_show_cmd', {
      name: name?.trim() || 'Offline Karaoke Show',
      venueName: venueName?.trim() || '',
    })
    await refresh()
  }

  const handleReorderIds = async (orderedIds) => {
    if (!snapshot.active_show) return
    await invokeTauri('reorder_queue_cmd', {
      showId: snapshot.active_show.id,
      orderedIds,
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
        stageProjection={snapshot.stage_projection}
        stageWindowOpen={stageWindowOpen}
        audioDevices={audioDevices}
        patConfigured={snapshot.pat_configured}
        outboxPending={snapshot.outbox_pending}
        syncHealth={syncHealth}
        onAction={(a) => runIpc(() => handleAction(a))}
        onToggleStageWindow={(open) =>
          runIpc(async () => {
            setStageWindowOpen(open)
            await invokeTauri('toggle_stage_capture_window_cmd', { open })
          })
        }
        onSetTempo={(tempoRatio) =>
          runIpc(async () => {
            await invokeTauri('set_tempo_cmd', { tempoRatio })
            await refresh()
          })
        }
        onSeekStage={(targetMs) =>
          runIpc(() => invokeTauri('seek_stage_cmd', { targetMs }))
        }
        onSetAudioOutput={(deviceName, routing) =>
          runIpc(async () => {
            await invokeTauri('set_audio_output_cmd', { deviceName, routing })
            await refresh()
          })
        }
        onLoadVibeFolder={(folderPath) =>
          runIpc(async () => {
            await invokeTauri('load_vibe_folder_cmd', { folderPath })
            await refresh()
          })
        }
        onPickFolder={(title) => invokeTauri('pick_folder_cmd', { title })}
        onSetVibeTrim={(db) =>
          runIpc(async () => {
            await invokeTauri('set_vibe_trim_cmd', { db })
            await refresh()
          })
        }
        onSetVibeShuffle={(shuffle) =>
          runIpc(async () => {
            await invokeTauri('set_vibe_shuffle_cmd', { shuffle })
            await refresh()
          })
        }
        onOpenWalkup={() => {
          setWalkupTrack(null)
          setWalkupOpen(true)
        }}
        onOpenSync={() => setSyncOpen(true)}
      />

      {syncHealth?.status !== 'online' && syncHealth?.message && (
        <div class="conflict-banner" role="status">
          <p class="conflict-text">{syncHealth.message}</p>
        </div>
      )}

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
          stagingQueue={snapshot.staging_queue ?? []}
          queue={snapshot.active_queue}
          history={snapshot.history}
          conflict={snapshot.active_conflict}
          onCreateOfflineShow={(name, venue) => runIpc(() => handleCreateOfflineShow(name, venue))}
          onEditItem={(patch) =>
            runIpc(async () => {
              await invokeTauri('edit_queue_item_cmd', { patch })
              await refresh()
            })
          }
          onListTrackVersions={(songTitle, songArtist) =>
            invokeTauri('list_track_versions_cmd', { songTitle, songArtist })
          }
          onSwapVersion={(itemId, trackId) =>
            runIpc(async () => {
              await invokeTauri('swap_queue_item_version_cmd', { itemId, trackId })
              await refresh()
            })
          }
          onReorderIds={(orderedIds) => runIpc(() => handleReorderIds(orderedIds))}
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
          onTriageStaging={(itemId, accept, declineReason) =>
            snapshot.active_show &&
            runIpc(async () => {
              await invokeTauri('cloud_triage_request_cmd', {
                showId: snapshot.active_show.id,
                itemId,
                accept,
                declineReason,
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
          onResolveConflict={(seq, choice) =>
            snapshot.active_show &&
            runIpc(async () => {
              await invokeTauri('resolve_queue_conflict_cmd', {
                showId: snapshot.active_show.id,
                seq,
                choice,
              })
              await refresh()
            })
          }
          onRestartShow={(clearSession) =>
            snapshot.active_show &&
            runIpc(async () => {
              await invokeTauri('restart_cloud_event_cmd', {
                showId: snapshot.active_show.id,
                clearSession,
              })
              await refresh()
            })
          }
          onDetachShow={() =>
            snapshot.active_show &&
            runIpc(async () => {
              await invokeTauri('detach_show_cmd', {
                showId: snapshot.active_show.id,
              })
              await refresh()
            })
          }
          onLaunchExternalVideo={(itemId, videoUrl) =>
            runIpc(async () => {
              await invokeTauri('launch_external_video_cmd', {
                showId: snapshot.active_show?.id ?? null,
                itemId,
                videoUrl,
              })
              await refresh()
            })
          }
          onFinishExternalVideo={(itemId) =>
            runIpc(async () => {
              await invokeTauri('finish_external_video_cmd', {
                showId: snapshot.active_show?.id ?? null,
                itemId,
              })
              await refresh()
            })
          }
        />

        <LibraryPane
          searchInputRef={searchInputRef}
          query={query}
          results={results}
          libraryRoots={snapshot.library_roots}
          brandPreferences={snapshot.brand_preferences}
          patConfigured={snapshot.pat_configured}
          linkedSongbook={snapshot.linked_songbook ?? null}
          availableTrackCount={snapshot.available_track_count ?? 0}
          scanProgress={scanProgress}
          onOpenSync={() => setSyncOpen(true)}
          onQuickSyncSongbook={(songbookId, songbookName) =>
            runIpc(async () => {
              await invokeTauri('sync_songbook_upload_cmd', {
                songbookId,
                songbookName,
                pruneMissing: false,
              })
              await refresh()
            })
          }
          onUnlinkSongbook={() =>
            runIpc(async () => {
              await invokeTauri('unlink_songbook_cmd')
              await refresh()
            })
          }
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
          onRemoveRoot={(rootId) =>
            runIpc(async () => {
              await invokeTauri('remove_library_root_cmd', { rootId })
              await refresh()
            })
          }
          onPickFolder={(title) => invokeTauri('pick_folder_cmd', { title })}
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
        linkedSongbook={snapshot.linked_songbook ?? null}
        onClose={() => setSyncOpen(false)}
        onSavePat={async (pat) => {
          await invokeTauri('save_pat', { pat })
          setSyncHealth({ status: 'online', message: '' })
          await refresh()
        }}
        onValidatePat={() => invokeTauri('validate_pat_cmd')}
        onClearPat={() =>
          runIpc(async () => {
            await invokeTauri('clear_pat')
            await refresh()
          })
        }
        onListEvents={() => invokeTauri('list_cloud_events_cmd')}
        onAttachEvent={async (event) => {
          await invokeTauri('attach_cloud_event_cmd', { event })
          await refresh()
        }}
        onCreateEvent={async (name, venueName, songbookId) => {
          await invokeTauri('create_cloud_event_cmd', { name, venueName, songbookId })
          await refresh()
        }}
        onListSongbooks={() => invokeTauri('list_cloud_songbooks_cmd')}
        onLinkSongbook={async (songbookId, songbookName) => {
          await invokeTauri('link_songbook_cmd', { songbookId, songbookName })
          await refresh()
        }}
        onUnlinkSongbook={async () => {
          await invokeTauri('unlink_songbook_cmd')
          await refresh()
        }}
        onSyncSongbook={async (songbookId, songbookName, pruneMissing) => {
          const res = await invokeTauri('sync_songbook_upload_cmd', {
            songbookId,
            songbookName,
            pruneMissing,
          })
          await refresh()
          return res
        }}
        onPullSongbook={async (songbookId, remotePrefix, localPrefix) => {
          const res = await invokeTauri('pull_songbook_cmd', {
            songbookId,
            remotePrefix,
            localPrefix,
          })
          await refresh()
          return res
        }}
      />
    </main>
  )
}

if (typeof document !== 'undefined' && document.getElementById('app')) {
  render(<BoothApp />, document.getElementById('app'))
}
