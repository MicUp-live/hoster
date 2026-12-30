import { useEffect, useState } from 'preact/hooks'
import { isImeComposing } from '../shared/shortcuts.js'

export function LibraryPane({
  searchInputRef,
  query,
  results,
  libraryRoots,
  brandPreferences,
  patConfigured = false,
  linkedSongbook = null,
  availableTrackCount = 0,
  scanProgress = null,
  linkingItem = null,
  embedded = false,
  onCancelLinking,
  onLinkTrack,
  onPreviewTrack,
  onQueryChange,
  onQueueTrack,
  onScanRoot,
  onRemoveRoot,
  onPickFolder,
  onSaveBrands,
  onQuickSyncSongbook,
  onUnlinkSongbook,
  onOpenSync,
  onSetTrackVisibility,
}) {
  const [expandedKey, setExpandedKey] = useState(null)
  const [rootDraft, setRootDraft] = useState('')
  const [brandsDraft, setBrandsDraft] = useState((brandPreferences ?? []).join(', '))
  const [showRoots, setShowRoots] = useState(false)
  const [showHidden, setShowHidden] = useState(false)
  const [syncingQuick, setSyncingQuick] = useState(false)
  const [confirmRemoveId, setConfirmRemoveId] = useState(null)

  useEffect(() => {
    if (confirmRemoveId == null) return
    const timer = setTimeout(() => setConfirmRemoveId(null), 4000)
    return () => clearTimeout(timer)
  }, [confirmRemoveId])

  const unsyncedDelta = linkedSongbook
    ? availableTrackCount - (linkedSongbook.last_synced_count ?? 0)
    : 0

  useEffect(() => {
    setBrandsDraft((brandPreferences ?? []).join(', '))
  }, [brandPreferences])

  const handleScanSubmit = (e) => {
    e.preventDefault()
    if (!rootDraft.trim()) return
    onScanRoot(rootDraft.trim())
    setRootDraft('')
  }

  const handleBrandsSubmit = (e) => {
    e.preventDefault()
    const parsed = brandsDraft
      .split(',')
      .map((b) => b.trim())
      .filter(Boolean)
    onSaveBrands(parsed)
  }

  return (
    <section
      class={embedded ? 'booth-pane-embedded' : 'booth-pane sticker-card'}
      aria-label="Karaoke Library Search"
    >
      <div class="pane-header">
        <div>
          <h2 class="pane-title">Library</h2>
          <p class="pane-meta">Press `/` to search · {libraryRoots.length} root(s)</p>
        </div>
        <div class="pane-header-actions">
          {patConfigured && linkedSongbook && onQuickSyncSongbook && (
            <>
              <button
                type="button"
                class={unsyncedDelta !== 0 ? 'btn btn--accent btn--sm' : 'btn btn--sm'}
                disabled={syncingQuick || availableTrackCount === 0}
                onClick={async () => {
                  setSyncingQuick(true)
                  try {
                    await onQuickSyncSongbook(linkedSongbook.songbook_id, linkedSongbook.songbook_name)
                  } finally {
                    setSyncingQuick(false)
                  }
                }}
              >
                {syncingQuick
                  ? 'Syncing...'
                  : unsyncedDelta > 0
                    ? `Sync +${unsyncedDelta} to ${linkedSongbook.songbook_name}`
                    : unsyncedDelta < 0
                      ? `Sync (${unsyncedDelta}) ${linkedSongbook.songbook_name}`
                      : `Synced · ${linkedSongbook.songbook_name}`}
              </button>
              {onUnlinkSongbook && (
                <button
                  type="button"
                  class="btn btn--sm"
                  title="Detach linked songbook from local library"
                  onClick={onUnlinkSongbook}
                >
                  Detach
                </button>
              )}
            </>
          )}
          {patConfigured && !linkedSongbook && onOpenSync && (
            <button type="button" class="btn btn--sm" onClick={onOpenSync}>
              Link Songbook
            </button>
          )}
          <button
            type="button"
            class="btn btn--sm"
            onClick={() => setShowRoots((v) => !v)}
          >
            {showRoots ? 'Back to Search' : 'Roots & Brands'}
          </button>
        </div>
      </div>

      {!showRoots ? (
        <>
          {linkingItem && (
            <div class="linking-banner" role="status">
              <span>
                Linking local track for <strong>{linkingItem.singer_name}</strong> —{' '}
                {linkingItem.song_title}
              </span>
              <button type="button" class="btn btn--sm" onClick={onCancelLinking}>
                Cancel
              </button>
            </div>
          )}
          <div class="search-bar">
            <label for="library-search-input" class="sr-only">
              Search songs, artists, disc codes, or brands
            </label>
            <input
              ref={searchInputRef}
              id="library-search-input"
              class="field-input"
              type="search"
              placeholder="Search title, artist, disc code, brand... (/)"
              value={query}
              onInput={(e) => onQueryChange(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault()
                  if (isImeComposing(e)) return
                  const topGroup = results[0]
                  if (topGroup?.renditions?.[0]) {
                    onQueueTrack(topGroup, topGroup.renditions[0])
                  }
                }
              }}
            />
            {onSetTrackVisibility && (
              <button
                type="button"
                class={showHidden ? 'btn btn--sm btn--accent' : 'btn btn--sm'}
                onClick={() => setShowHidden((v) => !v)}
                title="Include hidden tracks in search results"
              >
                {showHidden ? 'Hidden: Shown' : 'Show Hidden'}
              </button>
            )}
          </div>

          <div class="pane-scroll">
            {results.length === 0 ? (
              <p class="empty-state">
                {query
                  ? 'No matching tracks found.'
                  : 'Add a karaoke library root or start typing to search.'}
              </p>
            ) : (
              <ul class="library-list">
                {results
                  .map((group) => {
                    const allRenditions = Array.isArray(group.renditions) ? group.renditions : []
                    const visibleRenditions = showHidden
                      ? allRenditions
                      : allRenditions.filter((r) => !r.is_hidden)
                    return { group, renditions: visibleRenditions }
                  })
                  .filter(({ renditions }) => renditions.length > 0)
                  .map(({ group, renditions }) => {
                  const primary = renditions[0]
                  const isOpen = expandedKey === group.canonical_key
                  return (
                    <li key={group.canonical_key} class="library-group">
                      <div class="library-group-row">
                        <div class="library-group-meta">
                          <strong class="song-title">{group.title}</strong>
                          <span class="muted">{group.artist}</span>
                          {primary?.is_hidden && (
                            <span class="status-chip status-chip--warn">HIDDEN</span>
                          )}
                          {primary && (
                            <span class="mono-pill">
                              {primary.brand || primary.format} {primary.disc}
                            </span>
                          )}
                        </div>
                        <div class="library-group-actions">
                          {renditions.length > 1 && (
                            <button
                              type="button"
                              class="btn btn--sm"
                              onClick={() =>
                                setExpandedKey(isOpen ? null : group.canonical_key)
                              }
                            >
                              {renditions.length} versions
                            </button>
                          )}
                          {primary && onSetTrackVisibility && (
                            <button
                              type="button"
                              class="btn btn--sm"
                              title={primary.is_hidden ? 'Show song in public songbook' : 'Hide song from public songbook'}
                              onClick={() => onSetTrackVisibility(primary.id, !primary.is_hidden)}
                            >
                              {primary.is_hidden ? 'Show' : 'Hide'}
                            </button>
                          )}
                          {primary && onPreviewTrack && (
                            <button
                              type="button"
                              class="btn btn--sm"
                              onClick={() => onPreviewTrack(primary.id)}
                            >
                              Preview
                            </button>
                          )}
                          {primary && (
                            <button
                              type="button"
                              class={linkingItem ? 'btn btn--sm btn--accent' : 'btn btn--sm btn--go'}
                              onClick={() =>
                                linkingItem
                                  ? onLinkTrack?.(linkingItem.id, primary.id)
                                  : onQueueTrack(group, primary)
                              }
                            >
                              {linkingItem ? 'Link Track' : '+ Queue'}
                            </button>
                          )}
                        </div>
                      </div>

                      {isOpen && (
                        <ul class="rendition-list">
                          {renditions.map((r) => (
                            <li key={r.id} class="rendition-row">
                              <span class="mono-pill">
                                {r.brand || 'Unknown'} · {r.disc || r.format}
                                {r.is_hidden ? ' · Hidden' : ''}
                              </span>
                              <div class="library-group-actions">
                                {onSetTrackVisibility && (
                                  <button
                                    type="button"
                                    class="btn btn--sm"
                                    onClick={() => onSetTrackVisibility(r.id, !r.is_hidden)}
                                  >
                                    {r.is_hidden ? 'Show' : 'Hide'}
                                  </button>
                                )}
                                {onPreviewTrack && (
                                  <button
                                    type="button"
                                    class="btn btn--sm"
                                    onClick={() => onPreviewTrack(r.id)}
                                  >
                                    Preview
                                  </button>
                                )}
                                <button
                                  type="button"
                                  class="btn btn--sm"
                                  onClick={() =>
                                    linkingItem
                                      ? onLinkTrack?.(linkingItem.id, r.id)
                                      : onQueueTrack(group, r)
                                  }
                                >
                                  {linkingItem ? 'Link' : 'Pick'}
                                </button>
                              </div>
                            </li>
                          ))}
                        </ul>
                      )}
                    </li>
                  )
                })}
              </ul>
            )}
          </div>
        </>
      ) : (
        <div class="pane-scroll roots-panel">
          <form class="stack-form" onSubmit={handleScanSubmit}>
            <label for="library-root-path" class="field-label">
              Add &amp; Scan Library Folder
            </label>
            <div class="inline-form">
              <input
                id="library-root-path"
                class="field-input"
                type="text"
                placeholder="/path/to/karaoke/library"
                value={rootDraft}
                onInput={(e) => setRootDraft(e.currentTarget.value)}
              />
              {onPickFolder && (
                <button
                  type="button"
                  class="btn btn--sm"
                  onClick={async () => {
                    const picked = await onPickFolder('Select Karaoke Library Folder').catch(
                      () => null
                    )
                    if (picked) {
                      setRootDraft(picked)
                      onScanRoot(picked)
                    }
                  }}
                >
                  Browse…
                </button>
              )}
              <button type="submit" class="btn btn--accent btn--sm">
                Scan
              </button>
            </div>
            {scanProgress && (
              <p class="pane-meta" role="status">
                {scanProgress.phase === 'analyzing'
                  ? `Analyzing loudness/silence: ${scanProgress.analyzed}/${scanProgress.total_to_analyze} tracks...`
                  : `Scanning ${scanProgress.root_path}...`}
              </p>
            )}
          </form>

          <form class="stack-form" onSubmit={handleBrandsSubmit}>
            <label for="brand-preferences-input" class="field-label">
              Pinned Brand Order (comma-separated)
            </label>
            <div class="inline-form">
              <input
                id="brand-preferences-input"
                class="field-input"
                type="text"
                placeholder="Sound Choice, Karafun, Sunfly"
                value={brandsDraft}
                onInput={(e) => setBrandsDraft(e.currentTarget.value)}
              />
              <button type="submit" class="btn btn--sm">
                Save Order
              </button>
            </div>
          </form>

          <ul class="roots-list">
            {libraryRoots.map((root) => (
              <li key={root.id} class="root-item">
                <span class="mono-text">{root.path}</span>
                <div class="library-group-actions">
                  <span class="mono-pill">{root.track_count} tracks</span>
                  <button
                    type="button"
                    class="btn btn--sm"
                    onClick={() => onScanRoot(root.path)}
                  >
                    Rescan
                  </button>
                  {onRemoveRoot && (
                    <button
                      type="button"
                      class="btn btn--sm btn--danger"
                      onClick={() => {
                        if (confirmRemoveId === root.id) {
                          setConfirmRemoveId(null)
                          onRemoveRoot(root.id)
                        } else {
                          setConfirmRemoveId(root.id)
                        }
                      }}
                    >
                      {confirmRemoveId === root.id ? 'Confirm?' : 'Remove'}
                    </button>
                  )}
                </div>
              </li>
            ))}
          </ul>
        </div>
      )}
    </section>
  )
}
