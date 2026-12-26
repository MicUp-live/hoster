import { PreviewDeckPanel } from './PreviewDeckPanel.jsx'
import { StageBridge } from './StageBridge.jsx'
import { StageDeckPanel } from './StageDeckPanel.jsx'
import './decks.css'

export function StudioDeck(props) {
  return (
    <header class="studio-deck-grid" aria-label="OBS Studio Mode Dual Deck Console">
      <PreviewDeckPanel
        preview={props.preview}
        previewCdgRgba={props.previewCdgRgba}
        audioDevices={props.audioDevices}
        stageRouting={props.transport?.audio_routing}
        onTogglePause={props.onPreviewTogglePause}
        onSetDsp={props.onPreviewSetDsp}
        onSeek={props.onPreviewSeek}
        onStop={props.onPreviewStop}
        onSetPreviewDevice={props.onSetPreviewDevice}
        onQueueWithSettings={props.onPreviewQueueWithSettings}
        onApplyToQueueItem={props.onPreviewApplyToQueueItem}
      />

      <StageBridge
        transport={props.transport}
        activeSinger={props.activeSinger}
        displayStatus={props.displayStatus}
        monitors={props.monitors}
        stageWindowOpen={props.stageWindowOpen}
        patConfigured={props.patConfigured}
        outboxPending={props.outboxPending}
        syncHealth={props.syncHealth}
        onAction={props.onAction}
        onSetTalkover={props.onSetTalkover}
        onSelectMonitor={props.onSelectMonitor}
        onToggleStageWindow={props.onToggleStageWindow}
        onOpenSync={props.onOpenSync}
      />

      <StageDeckPanel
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
