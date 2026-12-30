import { render } from 'preact'
import { useEffect, useMemo, useRef, useState } from 'preact/hooks'
import '../styles/tokens.css'
import '../styles/base.css'
import './booth.css'
import { loadCustomizationProfile, profileSignal } from '../shared/profile.js'
import { buildShortcutMap, matchKeyboardEvent } from '../shared/shortcuts.js'
import { StudioDeck } from './StudioDeck.jsx'
import { QueuePane } from './QueuePane.jsx'
import { IntakePane } from './IntakePane.jsx'
import { SyncDialog } from './BoothModals.jsx'
import { BoothErrorBoundary } from './BoothErrorBoundary.jsx'
import {
  INITIAL_SNAPSHOT,
  buildSyncDialogHandlers,
  invokeTauri,
  subscribeBoothEvents,
} from './ipc.js'
import {
  previewCdgSignal,
  previewTickSignal,
  stageCdgSignal,
  stageTickSignal,
} from './liveSignals.js'
import { collectTonightSingers } from './queueHelpers.js'

const loadShowSettings = (showId) => invokeTauri('get_cloud_show_settings_cmd', { showId })

export function BoothApp() {
  const searchInputRef = useRef(null)
  const handleActionRef = useRef(null)
  const searchSeqRef = useRef(0)
  const refreshSeqRef = useRef(0)
  const searchTimerRef = useRef(null)
  const [snapshot, setSnapshot] = useState(INITIAL_SNAPSHOT)
  const [stageWindowOpen, setStageWindowOpen] = useState(false)
  const [monitors, setMonitors] = useState([])
  const [audioDevices, setAudioDevices] = useState([])
  const [scanProgress, setScanProgress] = useState(null)
  const [syncHealth, setSyncHealth] = useState({ status: 'online', message: '' })
  const [intakeTab, setIntakeTab] = useState('songbook')
  const [query, setQuery] = useState('')
  const [results, setResults] = useState([])
  const [linkingItem, setLinkingItem] = useState(null)
  const [walkupDraftTrack, setWalkupDraftTrack] = useState(null)
  const [syncOpen, setSyncOpen] = useState(false)
  const [errorBanner, setErrorBanner] = useState('')
  const previewDspSeqRef = useRef(0)

  const reportError = (err) => {
    setErrorBanner(typeof err === 'string' ? err : err?.message ?? String(err))
  }

  const refresh = async () => {
    const seq = ++refreshSeqRef.current
    const [snapRes, devsRes, monsRes] = await Promise.allSettled([
      invokeTauri('get_booth_snapshot'),
      invokeTauri('list_audio_devices_cmd'),
      invokeTauri('list_stage_monitors'),
    ])
    if (seq !== refreshSeqRef.current) return
    for (const r of [snapRes, devsRes, monsRes]) {
      if (r.status === 'rejected') reportError(r.reason)
    }
    const snap = snapRes.status === 'fulfilled' ? snapRes.value : null
    const devs = devsRes.status === 'fulfilled' ? devsRes.value : null
    const mons = monsRes.status === 'fulfilled' ? monsRes.value : null
    if (snap) {
      setSnapshot(snap)
      if (snap.transport) {
        stageTickSignal.value = {
          audio_pts_ms: snap.transport.audio_pts_ms,
          duration_ms: snap.transport.duration_ms,
          is_playing: snap.transport.is_playing,
          vibe_now_playing: snap.transport.vibe_now_playing ?? null,
          cue: snap.transport.cue ?? null,
        }
      }
      if (snap.preview) {
        previewTickSignal.value = snap.preview
        if (!snap.preview.active) previewCdgSignal.value = null
      }
    }
    if (Array.isArray(devs)) setAudioDevices(devs)
    if (Array.isArray(mons)) setMonitors(mons)
  }

  const runIpc = async (fn, { rethrow = false } = {}) => {
    try {
      return await fn()
    } catch (err) {
      reportError(err)
      if (rethrow) throw err
    }
  }

  const callAndRefresh = (cmd, args = {}) =>
    runIpc(async () => {
      await invokeTauri(cmd, args)
      await refresh()
    })

  const shortcutMap = useMemo(
    () => buildShortcutMap(profileSignal.value?.bindings?.keyboard ?? []),
    [profileSignal.value]
  )

  const handleAction = async (action) => {
    if (action === 'focus_search') {
      setIntakeTab('songbook')
      setTimeout(() => searchInputRef.current?.focus(), 0)
      return
    }
    await invokeTauri('dispatch_booth_action_cmd', { action })
    await refresh()
  }
  handleActionRef.current = handleAction

  useEffect(() => {
    loadCustomizationProfile().catch(reportError)
    refresh().catch(reportError)

    const unsub = subscribeBoothEvents({
      onAction: (action) => runIpc(() => handleActionRef.current?.(action)),
      onStageWindowVisibility: setStageWindowOpen,
      onStageProjection: (p) => {
        if (p?.scene !== 'performance' || p?.visual_mode?.kind !== 'cdg_canvas') {
          stageCdgSignal.value = null
        }
        if (p?.scene !== 'performance') {
          stageTickSignal.value = { ...stageTickSignal.value, cue: null }
        }
        setSnapshot((prev) => ({ ...prev, stage_projection: p }))
      },
      onCdgFrame: (frame) => {
        stageCdgSignal.value = frame
      },
      onPreviewCdgFrame: (frame) => {
        previewCdgSignal.value = frame
      },
      onDisplayStatus: (d) => setSnapshot((prev) => ({ ...prev, display_status: d })),
      onPreviewTick: (pv) => {
        if (!pv?.active) previewCdgSignal.value = null
        previewTickSignal.value = pv
      },
      onPlaybackTick: (tick) => {
        stageTickSignal.value = {
          audio_pts_ms: tick.audio_pts_ms,
          duration_ms: tick.duration_ms,
          is_playing: tick.is_playing,
          vibe_now_playing: tick.vibe_now_playing !== undefined ? tick.vibe_now_playing : stageTickSignal.value.vibe_now_playing,
          cue: tick.cue ?? stageTickSignal.value.cue,
        }
      },
      onPlaybackError: (msg) => {
        if (msg) reportError(msg)
        refresh().catch(reportError)
      },
      onSnapshotUpdated: () => refresh().catch(reportError),
      onConflict: (c) => setSnapshot((prev) => ({ ...prev, active_conflict: c })),
      onScanProgress: (p) => setScanProgress(p.phase === 'done' ? null : p),
      onSyncHealth: setSyncHealth,
      onError: reportError,
    })
    return () => {
      clearTimeout(searchTimerRef.current)
      unsub()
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

  const runSearchNow = async (nextQuery) => {
    const seq = ++searchSeqRef.current
    const hits = await invokeTauri('search_library_cmd', { query: nextQuery, limit: 50 })
    if (seq === searchSeqRef.current && Array.isArray(hits)) setResults(hits)
  }

  const handleQueryChange = (nextQuery, immediate = false) => {
    setQuery(nextQuery)
    clearTimeout(searchTimerRef.current)
    if (immediate || !nextQuery) {
      runIpc(() => runSearchNow(nextQuery))
      return
    }
    searchTimerRef.current = setTimeout(() => {
      runIpc(() => runSearchNow(nextQuery))
    }, 80)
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
    await invokeTauri('reorder_queue_cmd', { showId: snapshot.active_show.id, orderedIds })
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
    setWalkupDraftTrack(null)
    await refresh()
  }

  const handleMoveItem = async (idx, delta) => {
    if (!snapshot.active_show) return
    const ids = snapshot.active_queue.map((i) => i.id)
    const target = idx + delta
    if (target < 0 || target >= ids.length) return
    ;[ids[idx], ids[target]] = [ids[target], ids[idx]]
    await invokeTauri('reorder_queue_cmd', { showId: snapshot.active_show.id, orderedIds: ids })
    await refresh()
  }

  const tonightSingers = useMemo(
    () => collectTonightSingers(snapshot.active_queue, snapshot.history, snapshot.staging_queue),
    [snapshot.active_queue, snapshot.history, snapshot.staging_queue]
  )

  return (
    <main class="booth-shell">
      <StudioDeck
        preview={snapshot.preview}
        transport={snapshot.transport}
        activeSinger={snapshot.active_queue[0] ?? null}
        queue={snapshot.active_queue}
        stageProjection={snapshot.stage_projection}
        displayStatus={snapshot.display_status}
        monitors={monitors}
        stageWindowOpen={stageWindowOpen}
        audioDevices={audioDevices}
        patConfigured={snapshot.pat_configured}
        outboxPending={snapshot.outbox_pending}
        syncHealth={syncHealth}
        onAction={(a) => runIpc(() => handleAction(a))}
        onPreviewTogglePause={(paused) =>
          runIpc(() => invokeTauri('preview_set_paused_cmd', { paused }))
        }
        onPreviewSetDsp={(patch) => {
          const seq = ++previewDspSeqRef.current
          const currentPv = previewTickSignal.value ?? snapshot.preview
          const targetQueueItemId = currentPv?.queue_item_id ?? null
          previewTickSignal.value = {
            ...currentPv,
            ...(patch.key_change != null ? { key_change: patch.key_change } : {}),
            ...(patch.tempo_ratio != null ? { tempo_ratio: patch.tempo_ratio } : {}),
            ...(patch.multiplex_mode != null ? { multiplex_mode: patch.multiplex_mode } : {}),
          }
          runIpc(async () => {
            let dspSaved = false
            try {
              const updated = await invokeTauri('preview_set_dsp_cmd', {
                keyChange: patch.key_change ?? null,
                tempoRatio: patch.tempo_ratio ?? null,
                multiplexMode: patch.multiplex_mode ?? null,
              })
              dspSaved = true
              if (seq !== previewDspSeqRef.current) return
              if (updated) {
                previewTickSignal.value = updated
                setSnapshot((prev) => ({ ...prev, preview: updated }))
              }
              if (targetQueueItemId) {
                await invokeTauri('preview_apply_to_queue_item_cmd', { itemId: targetQueueItemId })
                if (seq === previewDspSeqRef.current) await refresh()
              }
            } catch (err) {
              if (!dspSaved && seq === previewDspSeqRef.current) {
                previewTickSignal.value = currentPv
              }
              throw err
            }
          })
        }}
        onPreviewSeek={(targetMs) => runIpc(() => invokeTauri('preview_seek_cmd', { targetMs }))}
        onPreviewStop={() => {
          previewCdgSignal.value = null
          runIpc(async () => {
            await invokeTauri('preview_stop_cmd')
            await refresh()
          })
        }}
        onSetPreviewDevice={(deviceName) =>
          runIpc(async () => {
            await invokeTauri('set_preview_audio_output_cmd', { deviceName })
            await refresh()
          })
        }
        onCallQueueItem={(itemId) =>
          snapshot.active_show &&
          runIpc(async () => {
            await invokeTauri('call_to_stage_cmd', {
              showId: snapshot.active_show.id,
              itemId,
            })
            await invokeTauri('preview_stop_cmd')
            previewCdgSignal.value = null
            await refresh()
          })
        }
        onPreviewQueueWithSettings={(pv) => {
          setWalkupDraftTrack({
            title: pv.title,
            artist: pv.artist,
            track_id: pv.track_id,
            song_id: '',
            key_change: pv.key_change,
            tempo_ratio: pv.tempo_ratio,
            multiplex_mode: pv.multiplex_mode,
          })
          setIntakeTab('walkup')
        }}
        onRestartStage={() => callAndRefresh('restart_stage_cmd')}
        onStopStage={() => callAndRefresh('stop_stage_cmd')}
        onSetTalkover={(active) => callAndRefresh('set_talkover_cmd', { active })}
        onSetStageGain={(db) => {
          setSnapshot((prev) => ({ ...prev, transport: { ...prev.transport, stage_gain_db: db } }))
          runIpc(() => invokeTauri('set_stage_gain_cmd', { db }))
        }}
        onSelectMonitor={(monitorId) =>
          runIpc(async () => {
            if (!monitorId) {
              await invokeTauri('clear_stage_monitor_cmd')
            } else {
              await invokeTauri('assign_stage_monitor', { monitorId })
            }
            await refresh()
          })
        }
        onToggleStageWindow={(open) =>
          runIpc(async () => {
            await invokeTauri('toggle_stage_capture_window_cmd', { open })
            setStageWindowOpen(open)
          })
        }
        onSetTempo={(tempoRatio) => callAndRefresh('set_tempo_cmd', { tempoRatio })}
        onSeekStage={(targetMs) => runIpc(() => invokeTauri('seek_stage_cmd', { targetMs }))}
        onSetAudioOutput={(deviceName, routing) =>
          callAndRefresh('set_audio_output_cmd', { deviceName, routing })
        }
        onLoadVibeFolder={(folderPath) => callAndRefresh('load_vibe_folder_cmd', { folderPath })}
        onPickFolder={(title) => invokeTauri('pick_folder_cmd', { title })}
        onSetVibeTrim={(db) => {
          setSnapshot((prev) => ({
            ...prev,
            transport: { ...prev.transport, vibe_intermission_db: db },
          }))
          runIpc(() => invokeTauri('set_vibe_trim_cmd', { db }))
        }}
        onSetVibeShuffle={(shuffle) => callAndRefresh('set_vibe_shuffle_cmd', { shuffle })}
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
          queue={snapshot.active_queue}
          history={snapshot.history}
          conflict={snapshot.active_conflict}
          queueTrackMeta={snapshot.queue_track_meta ?? {}}
          activePtsMs={snapshot.transport?.audio_pts_ms ?? 0}
          previewQueueItemId={snapshot.preview?.active ? snapshot.preview.queue_item_id : null}
          onPreviewItem={(itemId) =>
            runIpc(() => invokeTauri('preview_load_queue_item_cmd', { itemId }))
          }
          onStartLinkTrack={(item) => {
            setLinkingItem(item)
            setIntakeTab('songbook')
            const q = `${item.song_title} ${item.song_artist}`.trim()
            handleQueryChange(q, true)
            setTimeout(() => searchInputRef.current?.focus(), 0)
          }}
          onCreateOfflineShow={(name, venue) => runIpc(() => handleCreateOfflineShow(name, venue))}
          onEditItem={(patch) => callAndRefresh('edit_queue_item_cmd', { patch })}
          onListTrackVersions={(songTitle, songArtist) =>
            invokeTauri('list_track_versions_cmd', { songTitle, songArtist })
          }
          onSwapVersion={(itemId, trackId) =>
            callAndRefresh('swap_queue_item_version_cmd', { itemId, trackId })
          }
          onReorderIds={(orderedIds) => runIpc(() => handleReorderIds(orderedIds))}
          onSetShowStatus={(status) =>
            snapshot.active_show &&
            callAndRefresh('set_show_status_cmd', { showId: snapshot.active_show.id, status })
          }
          onLoadShowSettings={loadShowSettings}
          onSaveShowSettings={async (patch) => {
            await invokeTauri('update_cloud_show_settings_cmd', { patch })
            await refresh().catch(reportError)
          }}
          onDeclineItem={(itemId, declineReason) =>
            snapshot.active_show &&
            callAndRefresh('decline_queue_item_cmd', {
              showId: snapshot.active_show.id,
              itemId,
              declineReason,
            })
          }
          onUpdateAnnouncement={(announcement) =>
            snapshot.active_show &&
            callAndRefresh('update_announcement_cmd', {
              showId: snapshot.active_show.id,
              announcement,
            })
          }
          onCallToStage={(itemId) =>
            snapshot.active_show &&
            callAndRefresh('call_to_stage_cmd', { showId: snapshot.active_show.id, itemId })
          }
          onStepItemKey={(itemId, keyChange) =>
            callAndRefresh('update_queue_item_key_cmd', { itemId, keyChange })
          }
          onDeferThree={(itemId) =>
            snapshot.active_show &&
            callAndRefresh('defer_three_cmd', { showId: snapshot.active_show.id, itemId })
          }
          onMoveItem={(idx, d) => runIpc(() => handleMoveItem(idx, d))}
          onRemoveItem={(itemId) => callAndRefresh('remove_queue_item_cmd', { itemId })}
          onRequeueHistory={(historyItemId) =>
            snapshot.active_show &&
            callAndRefresh('requeue_from_history_cmd', {
              showId: snapshot.active_show.id,
              historyItemId,
            })
          }
          onResolveConflict={(seq, choice) =>
            snapshot.active_show &&
            callAndRefresh('resolve_queue_conflict_cmd', {
              showId: snapshot.active_show.id,
              seq,
              choice,
            })
          }
          onRestartShow={(clearSession) =>
            snapshot.active_show &&
            callAndRefresh('restart_cloud_event_cmd', {
              showId: snapshot.active_show.id,
              clearSession,
            })
          }
          onDetachShow={() =>
            snapshot.active_show &&
            callAndRefresh('detach_show_cmd', { showId: snapshot.active_show.id })
          }
          onLaunchExternalVideo={(itemId, videoUrl) =>
            callAndRefresh('launch_external_video_cmd', {
              showId: snapshot.active_show?.id ?? null,
              itemId,
              videoUrl,
            })
          }
          onFinishExternalVideo={(itemId) =>
            callAndRefresh('finish_external_video_cmd', {
              showId: snapshot.active_show?.id ?? null,
              itemId,
            })
          }
        />

        <IntakePane
          activeTab={intakeTab}
          onSelectTab={setIntakeTab}
          stagingQueue={snapshot.staging_queue ?? []}
          tonightSingers={tonightSingers}
          walkupDraftTrack={walkupDraftTrack}
          onSubmitWalkup={(req) => runIpc(() => handleWalkupSubmit(req), { rethrow: true })}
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
          libraryProps={{
            searchInputRef,
            query,
            results,
            libraryRoots: snapshot.library_roots,
            brandPreferences: snapshot.brand_preferences,
            patConfigured: snapshot.pat_configured,
            linkedSongbook: snapshot.linked_songbook ?? null,
            availableTrackCount: snapshot.available_track_count ?? 0,
            scanProgress,
            linkingItem,
            onCancelLinking: () => setLinkingItem(null),
            onLinkTrack: (itemId, trackId) =>
              runIpc(async () => {
                await invokeTauri('swap_queue_item_version_cmd', { itemId, trackId })
                setLinkingItem(null)
                await refresh()
              }),
            onPreviewTrack: (trackId) =>
              runIpc(() => invokeTauri('preview_load_track_cmd', { trackId })),
            onSetTrackVisibility: (trackId, hidden) =>
              runIpc(async () => { await invokeTauri('set_track_visibility_cmd', { trackId, hidden }); handleQueryChange(searchInputRef.current?.value ?? '', true) }),
            onOpenSync: () => setSyncOpen(true),
            onQuickSyncSongbook: (songbookId, songbookName) =>
              runIpc(async () => {
                await invokeTauri('sync_songbook_upload_cmd', {
                  songbookId,
                  songbookName,
                  pruneMissing: false,
                })
                await refresh()
              }),
            onUnlinkSongbook: () =>
              runIpc(async () => {
                await invokeTauri('unlink_songbook_cmd')
                await refresh()
              }),
            onQueryChange: (q) => handleQueryChange(q),
            onQueueTrack: (group, rendition) => {
              setWalkupDraftTrack({
                title: group.title,
                artist: group.artist,
                track_id: rendition.id,
                song_id: rendition.song_id,
              })
              setIntakeTab('walkup')
            },
            onScanRoot: (rootPath) =>
              runIpc(async () => {
                await invokeTauri('scan_library_root_cmd', { rootPath })
                await refresh()
              }),
            onRemoveRoot: (rootId) =>
              runIpc(async () => {
                await invokeTauri('remove_library_root_cmd', { rootId })
                await refresh()
              }),
            onPickFolder: (title) => invokeTauri('pick_folder_cmd', { title }),
            onSaveBrands: (brands) =>
              runIpc(async () => {
                await invokeTauri('set_brand_preferences_cmd', { brands })
                await refresh()
              }),
          }}
        />
      </div>

      <SyncDialog
        open={syncOpen}
        patConfigured={snapshot.pat_configured}
        linkedSongbook={snapshot.linked_songbook ?? null}
        onClose={() => setSyncOpen(false)}
        {...buildSyncDialogHandlers({ refresh, runIpc, setSyncHealth })}
      />
    </main>
  )
}

if (typeof document !== 'undefined' && document.getElementById('app')) {
  render(<BoothErrorBoundary><BoothApp /></BoothErrorBoundary>, document.getElementById('app'))
}
