use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use hoster_core::audio::dsp::MultiplexMode;
use hoster_core::audio::mixer::{AudioClock, MixerCommand, MixerConfig};
use hoster_core::audio::output::AudioOutputStream;
use hoster_core::stage::{StageMediaRegistry, StageVisualMode};
use rtrb::Producer;
use tauri::AppHandle;

pub use crate::playback_preview::{PreviewStateDto, PreviewTrackLoad};
use crate::playback_preview::{PreviewWorkerMsg, spawn_preview_worker};
pub use crate::playback_stage::{StageCueOverview, StageTrackLoad};
use crate::playback_stage::{StageWorkerMsg, spawn_stage_worker};
use crate::playback_vibe::{VibeWorkerMsg, spawn_vibe_worker};

type AudioReconfigReq = (
    Option<String>,
    MixerConfig,
    mpsc::SyncSender<Result<(u32, hoster_core::audio::mixer::MixerHandles), String>>,
);

/// Live dual-bus + PFL preview audio runtime owning the `cpal` stream,
/// Stage DSP/decode worker, BG Music (Vibe) filler worker, and Preview (PFL) worker.
pub struct PlaybackRuntime {
    clock: Arc<Mutex<Arc<AudioClock>>>,
    cmd_tx: Arc<Mutex<Option<Producer<MixerCommand>>>>,
    audio_reconfig_tx: mpsc::Sender<AudioReconfigReq>,
    stage_ctrl: mpsc::Sender<StageWorkerMsg>,
    vibe_ctrl: mpsc::Sender<VibeWorkerMsg>,
    preview_ctrl: mpsc::Sender<PreviewWorkerMsg>,
    preview_state: Arc<Mutex<PreviewStateDto>>,
    active_visual: Arc<Mutex<StageVisualMode>>,
    cue_overview: Arc<Mutex<StageCueOverview>>,
    duration_ms: Arc<AtomicU64>,
    is_playing: Arc<AtomicBool>,
    vibe_now_playing: Arc<Mutex<Option<String>>>,
}

impl PlaybackRuntime {
    pub fn start(
        app: AppHandle,
        media_registry: Arc<StageMediaRegistry>,
        db_path: Option<PathBuf>,
        initial_device: Option<String>,
        initial_preview_device: Option<String>,
        initial_cfg: MixerConfig,
    ) -> Self {
        let (reconfig_tx, reconfig_rx) = mpsc::channel::<AudioReconfigReq>();
        let (init_tx, init_rx) = mpsc::sync_channel(1);
        let _ = std::thread::Builder::new()
            .name("audio-output-host".to_string())
            .spawn(move || {
                let mut active_dev = initial_device;
                let mut active_cfg = initial_cfg;
                let mut _active_stream =
                    match AudioOutputStream::start(active_dev.as_deref(), active_cfg) {
                        Ok((stream, handles)) => {
                            let sr = stream.sample_rate;
                            let _ = init_tx.send(Some((sr, handles)));
                            Some(stream)
                        }
                        Err(_) => {
                            let _ = init_tx.send(None);
                            None
                        }
                    };
                while let Ok((dev, cfg, reply)) = reconfig_rx.recv() {
                    _active_stream = None;
                    match AudioOutputStream::start(dev.as_deref(), cfg) {
                        Ok((stream, handles)) => {
                            let sr = stream.sample_rate;
                            active_dev = dev;
                            active_cfg = cfg;
                            _active_stream = Some(stream);
                            let _ = reply.send(Ok((sr, handles)));
                        }
                        Err(e) => {
                            if let Ok((fallback, _)) =
                                AudioOutputStream::start(active_dev.as_deref(), active_cfg)
                            {
                                _active_stream = Some(fallback);
                            }
                            let _ = reply.send(Err(e.to_string()));
                        }
                    }
                }
            });

        let (
            output_sr,
            initial_clock,
            initial_preview_clock,
            cmd_tx,
            stage_tx,
            vibe_tx,
            preview_tx,
        ) = match init_rx.recv().ok().flatten() {
            Some((sr, handles)) => (
                sr,
                handles.clock,
                handles.preview_clock,
                Arc::new(Mutex::new(Some(handles.cmd_tx))),
                Some(handles.stage_tx),
                Some(handles.vibe_tx),
                Some(handles.preview_tx),
            ),
            None => (
                48_000,
                Arc::new(AudioClock::new()),
                Arc::new(AudioClock::new()),
                Arc::new(Mutex::new(None)),
                None,
                None,
                None,
            ),
        };

        let clock = Arc::new(Mutex::new(Arc::clone(&initial_clock)));
        let active_visual = Arc::new(Mutex::new(StageVisualMode::IdleBackdrop));
        let cue_overview = Arc::new(Mutex::new(StageCueOverview::default()));
        let duration_ms = Arc::new(AtomicU64::new(0));
        let is_playing = Arc::new(AtomicBool::new(false));
        let vibe_now_playing = Arc::new(Mutex::new(None));
        let preview_state = Arc::new(Mutex::new(PreviewStateDto::default()));

        let (stage_ctrl, stage_rx) = mpsc::channel();
        let (vibe_ctrl, vibe_rx) = mpsc::channel();
        let (preview_ctrl, preview_rx) = mpsc::channel();

        spawn_stage_worker(
            app.clone(),
            media_registry,
            db_path.clone(),
            output_sr,
            initial_clock,
            Arc::clone(&cmd_tx),
            stage_tx,
            stage_rx,
            Arc::clone(&active_visual),
            Arc::clone(&cue_overview),
            Arc::clone(&duration_ms),
            Arc::clone(&is_playing),
            Arc::clone(&vibe_now_playing),
        );

        spawn_vibe_worker(
            output_sr,
            db_path,
            vibe_tx,
            vibe_rx,
            Arc::clone(&vibe_now_playing),
        );

        spawn_preview_worker(
            app,
            output_sr,
            initial_preview_device,
            initial_preview_clock,
            Arc::clone(&cmd_tx),
            preview_tx,
            preview_rx,
            Arc::clone(&preview_state),
        );

        Self {
            clock,
            cmd_tx,
            audio_reconfig_tx: reconfig_tx,
            stage_ctrl,
            vibe_ctrl,
            preview_ctrl,
            preview_state,
            active_visual,
            cue_overview,
            duration_ms,
            is_playing,
            vibe_now_playing,
        }
    }

    pub fn reconfigure_audio(
        &self,
        device_name: Option<String>,
        cfg: MixerConfig,
    ) -> Result<u32, String> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.audio_reconfig_tx
            .send((device_name, cfg, reply_tx))
            .map_err(|_| "audio output host thread stopped".to_string())?;
        let (sr, handles) = reply_rx
            .recv()
            .map_err(|_| "audio reconfigure cancelled".to_string())??;
        *self.clock.lock().unwrap_or_else(|e| e.into_inner()) = Arc::clone(&handles.clock);
        *self.cmd_tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(handles.cmd_tx);
        let _ = self.stage_ctrl.send(StageWorkerMsg::RebindMixer {
            output_sr: sr,
            clock: handles.clock,
            stage_tx: Some(handles.stage_tx),
        });
        let _ = self
            .vibe_ctrl
            .send(VibeWorkerMsg::RebindTx(Some(handles.vibe_tx), sr));
        let _ = self.preview_ctrl.send(PreviewWorkerMsg::RebindTx {
            preview_tx: Some(handles.preview_tx),
            output_sr: sr,
            clock: handles.preview_clock,
        });
        Ok(sr)
    }

    pub fn send_mixer_cmd(&self, cmd: MixerCommand) {
        if let Ok(mut guard) = self.cmd_tx.lock()
            && let Some(tx) = guard.as_mut()
        {
            let _ = tx.push(cmd);
        }
    }

    pub fn load_and_play_stage(&self, load: StageTrackLoad) {
        let _ = self.stage_ctrl.send(StageWorkerMsg::LoadAndPlay(load));
    }

    pub fn set_stage_paused(&self, paused: bool) {
        let _ = self.stage_ctrl.send(StageWorkerMsg::SetPaused(paused));
    }

    pub fn set_semitones(&self, semitones: i8) {
        let _ = self
            .stage_ctrl
            .send(StageWorkerMsg::SetSemitones(semitones));
    }

    pub fn set_tempo(&self, tempo: f32) {
        let clamped = tempo.clamp(0.80, 1.20);
        self.send_mixer_cmd(MixerCommand::SetTempoRatio(clamped));
        let _ = self.stage_ctrl.send(StageWorkerMsg::SetTempo(clamped));
    }

    pub fn set_multiplex(&self, mode: MultiplexMode) {
        let _ = self.stage_ctrl.send(StageWorkerMsg::SetMultiplex(mode));
    }

    pub fn seek_stage_ms(&self, target_ms: u64) {
        let _ = self.stage_ctrl.send(StageWorkerMsg::SeekMs(target_ms));
    }

    pub fn stop_stage(&self) {
        let _ = self.stage_ctrl.send(StageWorkerMsg::Stop);
        self.send_mixer_cmd(MixerCommand::FinishStage);
    }

    pub fn set_stage_gain_db(&self, db: f32) {
        self.send_mixer_cmd(MixerCommand::SetStageGainDb(db));
    }

    pub fn set_talkover(&self, active: bool) {
        self.send_mixer_cmd(MixerCommand::SetTalkover(active));
    }

    pub fn load_preview(&self, load: PreviewTrackLoad) {
        let _ = self.preview_ctrl.send(PreviewWorkerMsg::Load(load));
    }

    pub fn set_preview_paused(&self, paused: bool) {
        let _ = self.preview_ctrl.send(PreviewWorkerMsg::SetPaused(paused));
    }

    pub fn set_preview_semitones(&self, semitones: i8) {
        let _ = self
            .preview_ctrl
            .send(PreviewWorkerMsg::SetSemitones(semitones));
    }

    pub fn set_preview_tempo(&self, tempo: f32) {
        let _ = self.preview_ctrl.send(PreviewWorkerMsg::SetTempo(tempo));
    }

    pub fn set_preview_multiplex(&self, mode: MultiplexMode) {
        let _ = self.preview_ctrl.send(PreviewWorkerMsg::SetMultiplex(mode));
    }

    pub fn seek_preview_ms(&self, target_ms: u64) {
        let _ = self.preview_ctrl.send(PreviewWorkerMsg::SeekMs(target_ms));
    }

    pub fn stop_preview(&self) {
        let _ = self.preview_ctrl.send(PreviewWorkerMsg::Stop);
    }

    pub fn set_preview_output_device(&self, device_name: Option<String>) -> Result<(), String> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.preview_ctrl
            .send(PreviewWorkerMsg::SetOutputDevice(device_name, tx))
            .map_err(|_| "preview audio worker stopped".to_string())?;
        rx.recv()
            .map_err(|_| "preview device reconfigure cancelled".to_string())?
    }

    pub fn preview_state(&self) -> PreviewStateDto {
        self.preview_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn load_vibe_folder(&self, folder: PathBuf, shuffle: bool, cursor: usize) {
        let _ = self.vibe_ctrl.send(VibeWorkerMsg::LoadFolder {
            folder,
            shuffle,
            cursor,
        });
    }

    pub fn set_vibe_playing(&self, playing: bool) {
        let _ = self.vibe_ctrl.send(VibeWorkerMsg::SetPlaying(playing));
    }

    pub fn set_vibe_shuffle(&self, shuffle: bool) {
        let _ = self.vibe_ctrl.send(VibeWorkerMsg::SetShuffle(shuffle));
    }

    pub fn skip_vibe(&self) {
        let _ = self.vibe_ctrl.send(VibeWorkerMsg::Skip);
    }

    pub fn start_external_stage(&self) {
        let _ = self.stage_ctrl.send(StageWorkerMsg::Stop);
        self.send_mixer_cmd(MixerCommand::StartExternalStage);
    }

    pub fn finish_external_stage(&self) {
        self.send_mixer_cmd(MixerCommand::FinishExternalStage);
    }

    pub fn audio_pts_ms(&self) -> u64 {
        self.clock
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .visual_pts_ms()
    }

    pub fn duration_ms(&self) -> u64 {
        self.duration_ms.load(Ordering::Relaxed)
    }

    pub fn is_playing(&self) -> bool {
        self.is_playing.load(Ordering::Relaxed)
    }

    pub fn visual_mode(&self) -> StageVisualMode {
        self.active_visual
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn cue_overview(&self) -> StageCueOverview {
        self.cue_overview
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn vibe_now_playing(&self) -> Option<String> {
        self.vibe_now_playing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}
