import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'

export async function invokeTauri(cmd, args = {}) {
  const internals = window.__TAURI_INTERNALS__
  if (!internals || typeof internals.invoke !== 'function') {
    return null
  }
  return internals.invoke(cmd, args)
}

export function subscribeBoothEvents(handlers) {
  if (!window.__TAURI_INTERNALS__) return () => {}
  let disposed = false
  const cleanups = []
  // Backend uses `app.emit_to("booth", ...)`; Tauri v2 only delivers webview-targeted
  // events to webview-scoped listeners, not global `@tauri-apps/api/event` `listen`.
  const webview = getCurrentWebviewWindow()

  Promise.allSettled([
    webview.listen('booth:action', (e) => e?.payload && handlers.onAction(e.payload)),
    webview.listen('stage:window-visibility', (e) => {
      if (typeof e?.payload === 'boolean') handlers.onStageWindowVisibility(e.payload)
    }),
    webview.listen('stage:projection', (e) => e?.payload && handlers.onStageProjection(e.payload)),
    webview.listen('stage:cdg-frame', (e) => e?.payload && handlers.onCdgFrame(e.payload)),
    webview.listen('preview:cdg-frame', (e) => e?.payload && handlers.onPreviewCdgFrame(e.payload)),
    webview.listen('stage:display-status', (e) => e?.payload && handlers.onDisplayStatus(e.payload)),
    webview.listen('preview:tick', (e) => e?.payload && handlers.onPreviewTick(e.payload)),
    webview.listen('playback:tick', (e) => e?.payload && handlers.onPlaybackTick(e.payload)),
    webview.listen('playback:error', (e) => handlers.onPlaybackError(e?.payload)),
    webview.listen('playback:eof', () => handlers.onPlaybackEof()),
    webview.listen('booth:snapshot-updated', () => handlers.onSnapshotUpdated()),
    webview.listen('booth:conflict', (e) => e?.payload && handlers.onConflict(e.payload)),
    webview.listen('library:scan-progress', (e) => e?.payload && handlers.onScanProgress(e.payload)),
    webview.listen('booth:sync-health', (e) => e?.payload && handlers.onSyncHealth(e.payload)),
  ]).then((results) => {
    for (const r of results) {
      if (r.status === 'fulfilled') {
        if (disposed) {
          r.value()
        } else {
          cleanups.push(r.value)
        }
      } else {
        handlers.onError?.(r.reason)
      }
    }
  })

  return () => {
    disposed = true
    cleanups.forEach((u) => u())
  }
}

export function buildSyncDialogHandlers({ refresh, runIpc, setSyncHealth }) {
  return {
    onSavePat: async (pat) => {
      await invokeTauri('save_pat', { pat })
      setSyncHealth({ status: 'online', message: '' })
      await refresh()
    },
    onValidatePat: () => invokeTauri('validate_pat_cmd'),
    onClearPat: async () => {
      await invokeTauri('clear_pat')
      await refresh()
    },
    onListEvents: () => invokeTauri('list_cloud_events_cmd'),
    onAttachEvent: async (event) => {
      await invokeTauri('attach_cloud_event_cmd', { event })
      await refresh()
    },
    onCreateEvent: async (name, venueName, songbookId) => {
      await invokeTauri('create_cloud_event_cmd', { name, venueName, songbookId })
      await refresh()
    },
    onListSongbooks: () => invokeTauri('list_cloud_songbooks_cmd'),
    onLinkSongbook: async (songbookId, songbookName) => {
      await invokeTauri('link_songbook_cmd', { songbookId, songbookName })
      await refresh()
    },
    onUnlinkSongbook: async () => {
      await invokeTauri('unlink_songbook_cmd')
      await refresh()
    },
    onSyncSongbook: async (songbookId, songbookName, pruneMissing) => {
      const res = await invokeTauri('sync_songbook_upload_cmd', {
        songbookId,
        songbookName,
        pruneMissing,
      })
      await refresh()
      return res
    },
    onPullSongbook: async (songbookId, remotePrefix, localPrefix) => {
      const res = await invokeTauri('pull_songbook_cmd', {
        songbookId,
        remotePrefix,
        localPrefix,
      })
      await refresh()
      return res
    },
  }
}

export const INITIAL_SNAPSHOT = {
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
  queue_track_meta: {},
  preview: {
    active: false,
    is_playing: false,
    track_id: null,
    queue_item_id: null,
    title: '',
    artist: '',
    position_ms: 0,
    duration_ms: 0,
    key_change: 0,
    tempo_ratio: 1.0,
    multiplex_mode: 'stereo',
    visual_kind: 'idle',
    active_lyric: '',
    audio_device: null,
  },
  transport: {
    scene: 'idle',
    is_playing: false,
    tempo_ratio: 1.0,
    multiplex_mode: 'stereo',
    vibe_playing: true,
    vibe_shuffle: true,
    vibe_intermission_db: -6.0,
    stage_gain_db: 0.0,
    talkover_active: false,
    audio_device: null,
    audio_routing: 'unified_stereo',
    audio_pts_ms: 0,
    duration_ms: 0,
    vibe_now_playing: null,
    cue: { lead_in_ms: 0, tail_out_ms: 0, waveform_peaks: [] },
  },
}
