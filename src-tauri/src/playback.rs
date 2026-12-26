use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use hoster_core::audio::dsp::MultiplexMode;
use hoster_core::audio::mixer::{AudioClock, MixerCommand, MixerConfig};
use hoster_core::audio::output::AudioOutputStream;
use hoster_core::stage::{StageMediaRegistry, StageVisualMode};
use rtrb::Producer;
use tauri::{AppHandle, Emitter};

use crate::playback_stage::{ActiveStageDecode, emit_playback_ticks, prepare_stage_track};
pub use crate::playback_stage::{StageCueOverview, StageTrackLoad};
use crate::playback_vibe::{VibeWorkerMsg, spawn_vibe_worker};

enum StageWorkerMsg {
    LoadAndPlay(StageTrackLoad),
    SetPaused(bool),
    SetSemitones(i8),
    SetTempo(f32),
    SetMultiplex(MultiplexMode),
    SeekMs(u64),
    Stop,
    RebindMixer {
        output_sr: u32,
        clock: Arc<AudioClock>,
        stage_tx: Option<Producer<[f32; 2]>>,
    },
}

type AudioReconfigReq = (
    Option<String>,
    MixerConfig,
    mpsc::SyncSender<Result<(u32, hoster_core::audio::mixer::MixerHandles), String>>,
);

/// Live dual-bus audio + stage visual playback runtime owning the `cpal` stream,
/// Stage DSP/decode worker, and Vibe filler worker.
pub struct PlaybackRuntime {
    clock: Arc<Mutex<Arc<AudioClock>>>,
    cmd_tx: Arc<Mutex<Option<Producer<MixerCommand>>>>,
    audio_reconfig_tx: mpsc::Sender<AudioReconfigReq>,
    stage_ctrl: mpsc::Sender<StageWorkerMsg>,
    vibe_ctrl: mpsc::Sender<VibeWorkerMsg>,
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

        let (output_sr, initial_clock, cmd_tx, stage_tx, vibe_tx) =
            match init_rx.recv().ok().flatten() {
                Some((sr, handles)) => (
                    sr,
                    handles.clock,
                    Arc::new(Mutex::new(Some(handles.cmd_tx))),
                    Some(handles.stage_tx),
                    Some(handles.vibe_tx),
                ),
                None => (
                    48_000,
                    Arc::new(AudioClock::new()),
                    Arc::new(Mutex::new(None)),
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

        let (stage_ctrl, stage_rx) = mpsc::channel();
        let (vibe_ctrl, vibe_rx) = mpsc::channel();

        spawn_stage_worker(
            app,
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

        Self {
            clock,
            cmd_tx,
            audio_reconfig_tx: reconfig_tx,
            stage_ctrl,
            vibe_ctrl,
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

#[allow(clippy::too_many_arguments)]
fn spawn_stage_worker(
    app: AppHandle,
    media_registry: Arc<StageMediaRegistry>,
    db_path: Option<PathBuf>,
    initial_sr: u32,
    mut clock: Arc<AudioClock>,
    cmd_tx: Arc<Mutex<Option<Producer<MixerCommand>>>>,
    mut stage_tx: Option<Producer<[f32; 2]>>,
    rx: mpsc::Receiver<StageWorkerMsg>,
    active_visual: Arc<Mutex<StageVisualMode>>,
    cue_overview: Arc<Mutex<StageCueOverview>>,
    duration_ms: Arc<AtomicU64>,
    is_playing: Arc<AtomicBool>,
    vibe_now_playing: Arc<Mutex<Option<String>>>,
) {
    let _ = std::thread::Builder::new()
        .name("stage-dsp-worker".to_string())
        .spawn(move || {
            let mut output_sr = initial_sr.max(8_000);
            let mut active: Option<ActiveStageDecode> = None;
            let mut paused = false;
            let mut seek_guard: Option<(u64, Instant)> = None;
            let mut last_tick = Instant::now();
            let mut last_cdg = Instant::now();

            loop {
                let block_samples = ((output_sr as usize) / 100).max(256) * 2;
                while let Ok(msg) = rx.try_recv() {
                    match msg {
                        StageWorkerMsg::LoadAndPlay(load) => {
                            match prepare_stage_track(
                                &load,
                                output_sr,
                                db_path.as_ref(),
                                &media_registry,
                                &active_visual,
                                &cue_overview,
                                &duration_ms,
                            ) {
                                Ok(mut prepared) => {
                                    let start_ms = prepared.lead_in_ms;
                                    if let Some(cdg) = prepared.cdg.as_mut()
                                        && cdg.seek_ms(start_ms)
                                    {
                                        let _ = app.emit_to(
                                            "stage",
                                            "stage:cdg-frame",
                                            cdg.render_rgba(),
                                        );
                                    }
                                    active = Some(prepared);
                                    paused = false;
                                    seek_guard = Some((
                                        start_ms,
                                        Instant::now() + Duration::from_millis(300),
                                    ));
                                    is_playing.store(true, Ordering::Relaxed);
                                    if let Ok(mut guard) = cmd_tx.lock()
                                        && let Some(tx) = guard.as_mut()
                                    {
                                        let _ = tx.push(MixerCommand::SeekStagePtsMs(start_ms));
                                        let _ =
                                            tx.push(MixerCommand::SetTempoRatio(load.tempo_ratio));
                                        let _ = tx.push(MixerCommand::StartStage);
                                    }
                                }
                                Err(err_msg) => {
                                    active = None;
                                    paused = false;
                                    is_playing.store(false, Ordering::Relaxed);
                                    duration_ms.store(0, Ordering::Relaxed);
                                    *cue_overview.lock().unwrap_or_else(|e| e.into_inner()) =
                                        StageCueOverview::default();
                                    if let Ok(mut guard) = cmd_tx.lock()
                                        && let Some(tx) = guard.as_mut()
                                    {
                                        let _ = tx.push(MixerCommand::StageDecodeError);
                                    }
                                    let _ = app.emit_to("booth", "playback:error", err_msg);
                                }
                            }
                        }
                        StageWorkerMsg::SetPaused(p) => {
                            paused = p;
                            is_playing.store(!p && active.is_some(), Ordering::Relaxed);
                        }
                        StageWorkerMsg::SetSemitones(st) => {
                            if let Some(a) = active.as_mut() {
                                a.dsp.set_semitones(st);
                            }
                        }
                        StageWorkerMsg::SetTempo(t) => {
                            if let Some(a) = active.as_mut() {
                                a.dsp.set_tempo_ratio(f64::from(t));
                            }
                        }
                        StageWorkerMsg::SetMultiplex(m) => {
                            if let Some(a) = active.as_mut() {
                                a.dsp.set_multiplex(m);
                            }
                        }
                        StageWorkerMsg::SeekMs(target_ms) => {
                            if let Some(a) = active.as_mut() {
                                let clamped = target_ms.min(duration_ms.load(Ordering::Relaxed));
                                let frame_idx = ((clamped * u64::from(output_sr)) / 1_000) as usize;
                                a.cursor = (frame_idx * 2).min(a.samples.len() & !1);
                                a.pending_frames.clear();
                                a.pending_cursor = 0;
                                a.dsp.reset();
                                a.last_lrc_idx = None;
                                if let Some(cdg) = a.cdg.as_mut()
                                    && cdg.seek_ms(clamped)
                                {
                                    let _ =
                                        app.emit_to("stage", "stage:cdg-frame", cdg.render_rgba());
                                }
                                if let Ok(mut guard) = cmd_tx.lock()
                                    && let Some(tx) = guard.as_mut()
                                {
                                    let _ = tx.push(MixerCommand::SeekStagePtsMs(clamped));
                                }
                                seek_guard =
                                    Some((clamped, Instant::now() + Duration::from_millis(300)));
                            }
                        }
                        StageWorkerMsg::Stop => {
                            active = None;
                            paused = false;
                            is_playing.store(false, Ordering::Relaxed);
                            duration_ms.store(0, Ordering::Relaxed);
                            media_registry.clear();
                            *active_visual.lock().unwrap_or_else(|e| e.into_inner()) =
                                StageVisualMode::IdleBackdrop;
                            *cue_overview.lock().unwrap_or_else(|e| e.into_inner()) =
                                StageCueOverview::default();
                        }
                        StageWorkerMsg::RebindMixer {
                            output_sr: new_sr,
                            clock: new_clock,
                            stage_tx: new_tx,
                        } => {
                            output_sr = new_sr.max(8_000);
                            clock = new_clock;
                            stage_tx = new_tx;
                            active = None;
                            paused = false;
                            seek_guard = None;
                            is_playing.store(false, Ordering::Relaxed);
                            duration_ms.store(0, Ordering::Relaxed);
                            media_registry.clear();
                            *active_visual.lock().unwrap_or_else(|e| e.into_inner()) =
                                StageVisualMode::IdleBackdrop;
                            *cue_overview.lock().unwrap_or_else(|e| e.into_inner()) =
                                StageCueOverview::default();
                        }
                    }
                }

                let mut progressed = false;
                if !paused && let Some(a) = active.as_mut() {
                    if let Some(tx) = stage_tx.as_mut() {
                        while a.pending_cursor < a.pending_frames.len() {
                            if tx.push(a.pending_frames[a.pending_cursor]).is_ok() {
                                a.pending_cursor += 1;
                                progressed = true;
                            } else {
                                break;
                            }
                        }
                    } else {
                        a.pending_cursor = a.pending_frames.len();
                    }

                    if a.pending_cursor >= a.pending_frames.len() && a.cursor < a.samples.len() {
                        let end = (a.cursor + block_samples).min(a.samples.len());
                        let is_final = end >= a.samples.len();
                        a.dsp_out.clear();
                        a.dsp
                            .process(&a.samples[a.cursor..end], is_final, &mut a.dsp_out);
                        a.cursor = end;
                        a.pending_frames.clear();
                        a.pending_frames
                            .extend_from_slice(a.dsp_out.as_chunks::<2>().0);
                        a.pending_cursor = 0;
                        progressed = true;
                    }

                    let pts_ms = clock.visual_pts_ms();
                    let seek_settling = match seek_guard {
                        Some((target, deadline))
                            if pts_ms > target.saturating_add(250) && Instant::now() < deadline =>
                        {
                            true
                        }
                        Some(_) => {
                            seek_guard = None;
                            false
                        }
                        None => false,
                    };
                    let track_dur = duration_ms.load(Ordering::Relaxed);
                    let tail_reached = !seek_settling
                        && a.tail_out_ms > 0
                        && a.tail_out_ms < track_dur
                        && pts_ms >= a.tail_out_ms;
                    let ring_drained = !seek_settling
                        && stage_tx.as_ref().is_none_or(|tx| {
                            tx.slots() + 64 >= tx.buffer().capacity() || pts_ms >= track_dur
                        });

                    if tail_reached
                        || (a.cursor >= a.samples.len()
                            && a.pending_cursor >= a.pending_frames.len()
                            && ring_drained)
                    {
                        active = None;
                        is_playing.store(false, Ordering::Relaxed);
                        duration_ms.store(0, Ordering::Relaxed);
                        media_registry.clear();
                        *active_visual.lock().unwrap_or_else(|e| e.into_inner()) =
                            StageVisualMode::IdleBackdrop;
                        *cue_overview.lock().unwrap_or_else(|e| e.into_inner()) =
                            StageCueOverview::default();
                        if let Ok(mut guard) = cmd_tx.lock()
                            && let Some(tx) = guard.as_mut()
                        {
                            let _ = tx.push(MixerCommand::FinishStage);
                        }
                        let _ = app.emit_to("booth", "playback:eof", ());
                    }

                    if let Some(a) = active.as_mut() {
                        if let Some(cdg) = a.cdg.as_mut()
                            && last_cdg.elapsed() >= Duration::from_millis(33)
                            && cdg.seek_ms(pts_ms)
                        {
                            last_cdg = Instant::now();
                            let _ = app.emit_to("stage", "stage:cdg-frame", cdg.render_rgba());
                        }
                        if let Some(lrc) = a.lrc.as_ref() {
                            let idx = lrc.active_line_index(pts_ms);
                            if idx != a.last_lrc_idx {
                                a.last_lrc_idx = idx;
                                let lines = lrc.lines.iter().map(|l| l.text.clone()).collect();
                                *active_visual.lock().unwrap_or_else(|e| e.into_inner()) =
                                    StageVisualMode::Lrc {
                                        lines,
                                        active_index: idx,
                                    };
                            }
                        }
                    }
                }

                if last_tick.elapsed() >= Duration::from_millis(65) {
                    last_tick = Instant::now();
                    emit_playback_ticks(
                        &app,
                        clock.visual_pts_ms(),
                        duration_ms.load(Ordering::Relaxed),
                        is_playing.load(Ordering::Relaxed),
                        active_visual
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone(),
                        vibe_now_playing
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone(),
                        cue_overview
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone(),
                    );
                }

                if !progressed {
                    std::thread::sleep(Duration::from_millis(8));
                }
            }
        });
}
