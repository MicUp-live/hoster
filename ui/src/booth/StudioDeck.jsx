import { PreviewDeckPanel } from './PreviewDeckPanel.jsx'
import { StageBridge } from './StageBridge.jsx'
import { StageDeckPanel } from './StageDeckPanel.jsx'
import { previewQueueItemIdSignal } from './liveSignals.js'
import { profileSignal } from '../shared/profile.js'
import './decks.css'

export function StudioDeck(props) {
  const queue = props.queue ?? []
  const preppedId =
    previewQueueItemIdSignal.value ?? (props.preview?.active ? props.preview.queue_item_id : null)
  const preppedIdx = preppedId ? queue.findIndex((q) => q.id === preppedId) : -1
  const preppedItem = preppedIdx >= 0 ? queue[preppedIdx] : null

  const layout = profileSignal.value?.layout
  const showWaveformCues = layout?.show_waveform_cues ?? true

  return (
    <header class="studio-deck-grid" data-compact={String(layout?.compact_transport ?? true)} aria-label="OBS Studio Mode Dual Deck Console">
      <PreviewDeckPanel
        preview={props.preview}
        previewCdgRgba={props.previewCdgRgba}
        preppedQueuePos={preppedIdx >= 0 ? preppedIdx + 1 : null}
        preppedSingerName={preppedItem?.singer_name ?? null}
        audioDevices={props.audioDevices}
        stageRouting={props.transport?.audio_routing}
        onTogglePause={props.onPreviewTogglePause}
        onSetDsp={props.onPreviewSetDsp}
        onSeek={props.onPreviewSeek}
        onStop={props.onPreviewStop}
        onSetPreviewDevice={props.onSetPreviewDevice}
        onQueueWithSettings={props.onPreviewQueueWithSettings}
      />

      <StageBridge
        transport={props.transport}
        activeSinger={props.activeSinger}
        preview={props.preview}
        queue={queue}
        displayStatus={props.displayStatus}
        monitors={props.monitors}
        stageWindowOpen={props.stageWindowOpen}
        patConfigured={props.patConfigured}
        outboxPending={props.outboxPending}
        syncHealth={props.syncHealth}
        onAction={props.onAction}
        onCallQueueItem={props.onCallQueueItem}
        onSetTalkover={props.onSetTalkover}
        onSelectMonitor={props.onSelectMonitor}
        onToggleStageWindow={props.onToggleStageWindow}
        onOpenSync={props.onOpenSync}
      />

      <StageDeckPanel
        showWaveformCues={showWaveformCues}
        transport={props.transport}
        activeSinger={props.activeSinger}
        stageProjection={props.stageProjection}
        cdgFrameRgba={props.cdgFrameRgba}
        audioDevices={props.audioDevices}
        onAction={props.onAction}
        onRestartStage={props.onRestartStage}
        onStopStage={props.onStopStage}
        onSetStageGain={props.onSetStageGain}
        onSetTempo={props.onSetTempo}
        onSeekStage={props.onSeekStage}
        onSetAudioOutput={props.onSetAudioOutput}
        onLoadVibeFolder={props.onLoadVibeFolder}
        onSetVibeTrim={props.onSetVibeTrim}
        onSetVibeShuffle={props.onSetVibeShuffle}
        onPickFolder={props.onPickFolder}
      />
    </header>
  )
}
