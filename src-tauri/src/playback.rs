use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use hoster_core::audio::dsp::MultiplexMode;
use hoster_core::audio::mixer::{
    AudioClock, MixerCommand, MixerConfig, MixerHandles, OutputRouting,
};
use hoster_core::audio::output::AudioOutputStream;
use hoster_core::stage::{StageMediaRegistry, StagePerformance, StageVisualMode};
use rtrb::Producer;
use tauri::{AppHandle, Emitter, Manager};

pub use crate::playback_preview::{PreviewStateDto, PreviewTrackLoad};
use crate::playback_preview::{PreviewWorkerMsg, spawn_preview_worker};
pub use crate::playback_stage::{StageCueOverview, StageTrackLoad};
use crate::playback_stage::{StageWorkerMsg, spawn_stage_worker};
use crate::playback_vibe::{VibeWorkerMsg, spawn_vibe_worker};

type AudioReconfigReq = (
    Option<String>,
    MixerConfig,
    mpsc::SyncSender<Result<(u32, OutputRouting), String>>,
);

fn rebind_workers(
    clock: &Arc<Mutex<Arc<AudioClock>>>,
    cmd_tx: &Arc<Mutex<Option<Producer<MixerCommand>>>>,
    stage_ctrl: &mpsc::Sender<StageWorkerMsg>,
    vibe_ctrl: &mpsc::Sender<VibeWorkerMsg>,
    preview_ctrl: &mpsc::Sender<PreviewWorkerMsg>,
    sr: u32,
    handles: MixerHandles,
) {
    *clock.lock().unwrap_or_else(|e| e.into_inner()) = Arc::clone(&handles.clock);
    *cmd_tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(handles.cmd_tx);
    let _ = stage_ctrl.send(StageWorkerMsg::RebindMixer {
        output_sr: sr,
        clock: handles.clock,
        stage_tx: Some(handles.stage_tx),
    });
    let _ = vibe_ctrl.send(VibeWorkerMsg::RebindTx(Some(handles.vibe_tx), sr));
    let _ = preview_ctrl.send(PreviewWorkerMsg::RebindTx {
        preview_tx: Some(handles.preview_tx),
        output_sr: sr,
        clock: handles.preview_clock,
    });
}

fn restore_mixer_gains(
    cmd_tx: &Arc<Mutex<Option<Producer<MixerCommand>>>>,
    stage_gain_bits: &AtomicU32,
    talkover_active: &AtomicBool,
) {
    if let Ok(mut g) = cmd_tx.lock()
        && let Some(tx) = g.as_mut()
    {
        let db = f32::from_bits(stage_gain_bits.load(Ordering::Relaxed));
        let _ = tx.push(MixerCommand::SetStageGainDb(db));
        let _ = tx.push(MixerCommand::SetTalkover(
            talkover_active.load(Ordering::Relaxed),
        ));
    }
}

fn start_with_default_fallback(
    device: Option<&str>,
    cfg: MixerConfig,
) -> Result<(AudioOutputStream, MixerHandles, Option<String>, MixerConfig), String> {
    let stereo_cfg = MixerConfig {
        routing: OutputRouting::UnifiedStereo,
        ..cfg
    };
    let (stream, handles, used_dev) = match AudioOutputStream::start(device, cfg) {
        Ok((s, h)) => (s, h, device.map(str::to_string)),
        Err(first_err) => {
            if device.is_some()
                && let Ok((s, h)) = AudioOutputStream::start(None, cfg)
            {
                (s, h, None)
            } else if cfg.routing == OutputRouting::SplitFourChannel
                && let Ok((s, h)) = AudioOutputStream::start(None, stereo_cfg)
            {
                (s, h, None)
            } else {
                return Err(first_err.to_string());
            }
        }
    };
    let eff_cfg = MixerConfig {
        routing: stream.routing,
        ..cfg
    };
    Ok((stream, handles, used_dev, eff_cfg))
}

/// Live dual-bus + PFL preview audio runtime owning the `cpal` stream,
/// Stage DSP/decode worker, BG Music (Vibe) filler worker, and Preview (PFL) worker.
pub struct PlaybackRuntime {
    clock: Arc<Mutex<Arc<AudioClock>>>,
    cmd_tx: Arc<Mutex<Option<Producer<MixerCommand>>>>,
    audio_reconfig_tx: Mutex<Option<mpsc::Sender<AudioReconfigReq>>>,
    stage_ctrl: mpsc::Sender<StageWorkerMsg>,
    pub(crate) stage_performance: Mutex<Option<StagePerformance>>,
    vibe_ctrl: mpsc::Sender<VibeWorkerMsg>,
    preview_ctrl: mpsc::Sender<PreviewWorkerMsg>,
    preview_state: Arc<Mutex<PreviewStateDto>>,
    active_visual: Arc<Mutex<StageVisualMode>>,
    cue_overview: Arc<Mutex<StageCueOverview>>,
    duration_ms: Arc<AtomicU64>,
    is_playing: Arc<AtomicBool>,
    stage_gain_bits: Arc<AtomicU32>,
    talkover_active: Arc<AtomicBool>,
    vibe_now_playing: Arc<Mutex<Option<String>>>,
    _workers: Mutex<Vec<JoinHandle<()>>>,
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
        let clock = Arc::new(Mutex::new(Arc::new(AudioClock::new())));
        let cmd_tx: Arc<Mutex<Option<Producer<MixerCommand>>>> = Arc::new(Mutex::new(None));
        let (stage_ctrl, stage_rx) = mpsc::channel();
        let (vibe_ctrl, vibe_rx) = mpsc::channel();
        let (preview_ctrl, preview_rx) = mpsc::channel();

        let (reconfig_tx, reconfig_rx) = mpsc::channel::<AudioReconfigReq>();
        let (init_tx, init_rx) = mpsc::sync_channel(1);
        let stage_gain_bits = Arc::new(AtomicU32::new(0.0_f32.to_bits()));
        let talkover_active = Arc::new(AtomicBool::new(false));
        let host_app = app.clone();
        let host_clock = Arc::clone(&clock);
        let host_cmd_tx = Arc::clone(&cmd_tx);
        let host_gain_bits = Arc::clone(&stage_gain_bits);
        let host_talkover = Arc::clone(&talkover_active);
        let host_stage_ctrl = stage_ctrl.clone();
        let host_vibe_ctrl = vibe_ctrl.clone();
        let host_preview_ctrl = preview_ctrl.clone();

        let host_handle = std::thread::Builder::new()
            .name("audio-output-host".to_string())
            .spawn(move || {
                let mut active_dev = initial_device;
                let mut active_cfg = initial_cfg;
                let mut active_stream =
                    match start_with_default_fallback(active_dev.as_deref(), active_cfg) {
                        Ok((stream, handles, used_dev, used_cfg)) => {
                            let sr = stream.sample_rate;
                            active_dev = used_dev;
                            active_cfg = used_cfg;
                            let _ = init_tx.send(Some((sr, handles)));
                            Some(stream)
                        }
                        Err(_) => {
                            let _ = init_tx.send(None);
                            None
                        }
                    };

                loop {
                    match reconfig_rx.recv_timeout(Duration::from_millis(500)) {
                        Ok((dev, cfg, reply)) => {
                            let same_device = dev == active_dev;
                            if same_device {
                                active_stream = None;
                            }
                            match AudioOutputStream::start(dev.as_deref(), cfg) {
                                Ok((stream, handles)) => {
                                    let (sr, routing) = (stream.sample_rate, stream.routing);
                                    active_dev = dev;
                                    active_cfg = MixerConfig { routing, ..cfg };
                                    active_stream = Some(stream);
                                    rebind_workers(
                                        &host_clock,
                                        &host_cmd_tx,
                                        &host_stage_ctrl,
                                        &host_vibe_ctrl,
                                        &host_preview_ctrl,
                                        sr,
                                        handles,
                                    );
                                    restore_mixer_gains(
                                        &host_cmd_tx,
                                        &host_gain_bits,
                                        &host_talkover,
                                    );
                                    let _ = reply.send(Ok((sr, routing)));
                                }
                                Err(e) => {
                                    if same_device
                                        && let Ok((fallback, fb_handles, fb_dev, fb_cfg)) =
                                            start_with_default_fallback(
                                                active_dev.as_deref(),
                                                active_cfg,
                                            )
                                    {
                                        let fb_sr = fallback.sample_rate;
                                        active_dev = fb_dev;
                                        active_cfg = fb_cfg;
                                        active_stream = Some(fallback);
                                        rebind_workers(
                                            &host_clock,
                                            &host_cmd_tx,
                                            &host_stage_ctrl,
                                            &host_vibe_ctrl,
                                            &host_preview_ctrl,
                                            fb_sr,
                                            fb_handles,
                                        );
                                        restore_mixer_gains(
                                            &host_cmd_tx,
                                            &host_gain_bits,
                                            &host_talkover,
                                        );
                                    }
                                    let _ = reply.send(Err(e.to_string()));
                                }
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if active_stream
                                .as_ref()
                                .is_some_and(AudioOutputStream::stream_failed)
                            {
                                active_stream = None;
                                match start_with_default_fallback(None, active_cfg) {
                                    Ok((stream, handles, fb_dev, fb_cfg)) => {
                                        let sr = stream.sample_rate;
                                        active_dev = fb_dev;
                                        active_cfg = fb_cfg;
                                        active_stream = Some(stream);
                                        rebind_workers(
                                            &host_clock,
                                            &host_cmd_tx,
                                            &host_stage_ctrl,
                                            &host_vibe_ctrl,
                                            &host_preview_ctrl,
                                            sr,
                                            handles,
                                        );
                                        restore_mixer_gains(
                                            &host_cmd_tx,
                                            &host_gain_bits,
                                            &host_talkover,
                                        );
                                        if let Some(shell) = host_app.try_state::<crate::ShellState>() {
                                            let mut tr = shell.transport.lock().unwrap_or_else(|e| e.into_inner());
                                            tr.audio_device = active_dev.clone();
                                            tr.audio_routing = if active_cfg.routing == OutputRouting::SplitFourChannel { "split_four_channel" } else { "unified_stereo" }.into();
                                        }
                                        let _ = host_app.emit_to("booth", "booth:snapshot-updated", ());
                                        let _ = host_app.emit_to(
                                            "booth",
                                            "playback:error",
                                            "Audio output disconnected — switched to system default device.",
                                        );
                                    }
                                    Err(e) => {
                                        let _ = host_app.emit_to(
                                            "booth",
                                            "playback:error",
                                            format!(
                                                "Audio output disconnected and fallback failed: {e}"
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .ok();

        let (output_sr, initial_clock, initial_preview_clock, stage_tx, vibe_tx, preview_tx) =
            match init_rx.recv().ok().flatten() {
                Some((sr, handles)) => {
                    *clock.lock().unwrap_or_else(|e| e.into_inner()) = Arc::clone(&handles.clock);
                    *cmd_tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(handles.cmd_tx);
                    (
                        sr,
                        handles.clock,
                        handles.preview_clock,
                        Some(handles.stage_tx),
                        Some(handles.vibe_tx),
                        Some(handles.preview_tx),
                    )
                }
                None => (
                    48_000,
                    Arc::new(AudioClock::new()),
                    Arc::new(AudioClock::new()),
                    None,
                    None,
                    None,
                ),
            };

        let active_visual = Arc::new(Mutex::new(StageVisualMode::IdleBackdrop));
        let cue_overview = Arc::new(Mutex::new(StageCueOverview::default()));
        let duration_ms = Arc::new(AtomicU64::new(0));
        let is_playing = Arc::new(AtomicBool::new(false));
        let vibe_now_playing = Arc::new(Mutex::new(None));
        let preview_state = Arc::new(Mutex::new(PreviewStateDto::default()));

        let stage_handle = spawn_stage_worker(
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

        let vibe_handle = spawn_vibe_worker(
            output_sr,
            db_path,
            Arc::clone(&cmd_tx),
            vibe_tx,
            vibe_rx,
            Arc::clone(&vibe_now_playing),
        );

        let preview_handle = spawn_preview_worker(
            app,
            output_sr,
            initial_preview_device,
            initial_preview_clock,
            Arc::clone(&cmd_tx),
            preview_tx,
            preview_rx,
            Arc::clone(&preview_state),
        );

        let workers = [host_handle, stage_handle, vibe_handle, preview_handle]
            .into_iter()
            .flatten()
            .collect();

        Self {
            clock,
            cmd_tx,
            audio_reconfig_tx: Mutex::new(Some(reconfig_tx)),
            stage_ctrl,
            stage_performance: Mutex::new(None),
            vibe_ctrl,
            preview_ctrl,
            preview_state,
            active_visual,
            cue_overview,
            duration_ms,
            is_playing,
            stage_gain_bits,
            talkover_active,
            vibe_now_playing,
            _workers: Mutex::new(workers),
        }
    }

    pub fn reconfigure_audio(
        &self,
        device_name: Option<String>,
        cfg: MixerConfig,
    ) -> Result<(u32, OutputRouting), String> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let tx = self
            .audio_reconfig_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| "audio output host thread stopped".to_string())?;
        tx.send((device_name, cfg, reply_tx))
            .map_err(|_| "audio output host thread stopped".to_string())?;
        reply_rx
            .recv()
            .map_err(|_| "audio reconfigure cancelled".to_string())?
    }

    pub fn send_mixer_cmd(&self, cmd: MixerCommand) {
        match cmd {
            MixerCommand::SetStageGainDb(db) => {
                self.stage_gain_bits.store(db.to_bits(), Ordering::Relaxed);
            }
            MixerCommand::SetTalkover(active) => {
                self.talkover_active.store(active, Ordering::Relaxed);
            }
            _ => {}
        }
        if let Ok(mut guard) = self.cmd_tx.lock()
            && let Some(tx) = guard.as_mut()
        {
            let _ = tx.push(cmd);
        }
    }

    pub fn load_and_play_stage(&self, load: StageTrackLoad) -> Result<(), String> {
        self.stage_ctrl
            .send(StageWorkerMsg::LoadAndPlay(load))
            .map_err(|_| "stage audio worker stopped".to_string())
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
        let _ = self.stage_ctrl.send(StageWorkerMsg::SetTempo(clamped));
    }

    pub fn set_multiplex(&self, mode: MultiplexMode) {
        let _ = self.stage_ctrl.send(StageWorkerMsg::SetMultiplex(mode));
    }

    pub fn seek_stage_ms(&self, target_ms: u64) {
        let _ = self.stage_ctrl.send(StageWorkerMsg::SeekMs(target_ms));
    }

    pub fn stop_stage(&self) {
        let mut current = self
            .stage_performance
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *current = None;
        let _ = self.stage_ctrl.send(StageWorkerMsg::Stop);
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
        let clamped = semitones.clamp(-6, 6);
        self.preview_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .key_change = clamped;
        let _ = self
            .preview_ctrl
            .send(PreviewWorkerMsg::SetSemitones(clamped));
    }

    pub fn set_preview_tempo(&self, tempo: f32) {
        let clamped = if tempo.is_finite() {
            tempo.clamp(0.80, 1.20)
        } else {
            1.0
        };
        self.preview_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tempo_ratio = clamped;
        let _ = self.preview_ctrl.send(PreviewWorkerMsg::SetTempo(clamped));
    }

    pub fn set_preview_multiplex(&self, mode: MultiplexMode) {
        let label = match mode {
            MultiplexMode::Stereo => "stereo",
            MultiplexMode::LeftMono => "left_mono",
            MultiplexMode::RightMono => "right_mono",
        };
        self.preview_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .multiplex_mode = label.to_string();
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
        lock_clone(&self.preview_state)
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
        let _ = self.stage_ctrl.send(StageWorkerMsg::StartExternalStage);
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
        lock_clone(&self.active_visual)
    }

    pub fn cue_overview(&self) -> StageCueOverview {
        lock_clone(&self.cue_overview)
    }

    pub fn vibe_now_playing(&self) -> Option<String> {
        lock_clone(&self.vibe_now_playing)
    }
}

fn lock_clone<T: Clone>(m: &Mutex<T>) -> T {
    m.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

impl Drop for PlaybackRuntime {
    fn drop(&mut self) {
        let _ = self.stage_ctrl.send(StageWorkerMsg::Shutdown);
        let _ = self.vibe_ctrl.send(VibeWorkerMsg::Shutdown);
        let _ = self.preview_ctrl.send(PreviewWorkerMsg::Shutdown);
        *self
            .audio_reconfig_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        let workers: Vec<JoinHandle<()>> = self
            ._workers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for handle in workers {
            let _ = handle.join();
        }
    }
}
