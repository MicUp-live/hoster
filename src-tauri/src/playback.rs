use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use hoster_core::audio::dsp::{MultiplexMode, StageDspChain};
use hoster_core::audio::mixer::{AudioClock, MixerCommand, MixerConfig};
use hoster_core::audio::output::AudioOutputStream;
use hoster_core::media::cdg::{CDG_HEIGHT, CDG_WIDTH, CdgPlayer};
use hoster_core::media::decoder::{DecodedAudio, decode_audio_bytes, decode_audio_file};
use hoster_core::media::lrc::LrcDocument;
use hoster_core::media::zip_archive::load_cdg_zip_from_path;
use hoster_core::stage::{StageMediaRegistry, StageVisualMode};
use rtrb::Producer;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::playback_vibe::{
    VibeWorkerMsg, find_companion_audio, resample_stereo, spawn_vibe_worker,
};

#[derive(Debug, Clone, Serialize)]
pub struct PlaybackTick {
    pub audio_pts_ms: u64,
    pub duration_ms: u64,
    pub is_playing: bool,
    pub visual_mode: StageVisualMode,
    pub vibe_now_playing: Option<String>,
}

pub struct StageTrackLoad {
    pub path: PathBuf,
    pub format: String,
    pub semitones: i8,
    pub tempo_ratio: f32,
    pub multiplex: MultiplexMode,
    pub track_lufs: f64,
}

enum StageWorkerMsg {
    LoadAndPlay(StageTrackLoad),
    SetPaused(bool),
    SetSemitones(i8),
    SetTempo(f32),
    SetMultiplex(MultiplexMode),
    Stop,
}

/// Live dual-bus audio + stage visual playback runtime owning the `cpal` stream
/// (hosted on a dedicated thread so `PlaybackRuntime` is `Send + Sync`),
/// Stage DSP/decode worker, and Vibe filler worker.
pub struct PlaybackRuntime {
    clock: Arc<AudioClock>,
    cmd_tx: Arc<Mutex<Option<Producer<MixerCommand>>>>,
    stage_ctrl: mpsc::Sender<StageWorkerMsg>,
    vibe_ctrl: mpsc::Sender<VibeWorkerMsg>,
    active_visual: Arc<Mutex<StageVisualMode>>,
    duration_ms: Arc<AtomicU64>,
    is_playing: Arc<AtomicBool>,
    vibe_now_playing: Arc<Mutex<Option<String>>>,
}

impl PlaybackRuntime {
    pub fn start(app: AppHandle, media_registry: Arc<StageMediaRegistry>) -> Self {
        let (init_tx, init_rx) = mpsc::sync_channel(1);
        let _ = std::thread::Builder::new()
            .name("audio-output-host".to_string())
            .spawn(move || {
                match AudioOutputStream::start(None, MixerConfig::default()) {
                    Ok((stream, handles)) => {
                        let sr = stream.sample_rate;
                        let _ = init_tx.send(Some((sr, handles)));
                        // Keep `cpal::Stream` alive on this thread for the lifetime of the app.
                        loop {
                            std::thread::park();
                        }
                    }
                    Err(_) => {
                        let _ = init_tx.send(None);
                    }
                }
            });

        let (output_sr, clock, cmd_tx, stage_tx, vibe_tx) = match init_rx.recv().ok().flatten() {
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

        let active_visual = Arc::new(Mutex::new(StageVisualMode::IdleBackdrop));
        let duration_ms = Arc::new(AtomicU64::new(0));
        let is_playing = Arc::new(AtomicBool::new(false));
        let vibe_now_playing = Arc::new(Mutex::new(None));

        let (stage_ctrl, stage_rx) = mpsc::channel();
        let (vibe_ctrl, vibe_rx) = mpsc::channel();

        spawn_stage_worker(
            app.clone(),
            media_registry,
            output_sr,
            Arc::clone(&clock),
            Arc::clone(&cmd_tx),
            stage_tx,
            stage_rx,
            Arc::clone(&active_visual),
            Arc::clone(&duration_ms),
            Arc::clone(&is_playing),
            Arc::clone(&vibe_now_playing),
        );

        spawn_vibe_worker(output_sr, vibe_tx, vibe_rx, Arc::clone(&vibe_now_playing));

        Self {
            clock,
            cmd_tx,
            stage_ctrl,
            vibe_ctrl,
            active_visual,
            duration_ms,
            is_playing,
            vibe_now_playing,
        }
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

    pub fn stop_stage(&self) {
        let _ = self.stage_ctrl.send(StageWorkerMsg::Stop);
        self.send_mixer_cmd(MixerCommand::FinishStage);
    }

    pub fn load_vibe_folder(&self, folder: PathBuf) {
        let _ = self.vibe_ctrl.send(VibeWorkerMsg::LoadFolder(folder));
    }

    pub fn set_vibe_playing(&self, playing: bool) {
        let _ = self.vibe_ctrl.send(VibeWorkerMsg::SetPlaying(playing));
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
        self.clock.visual_pts_ms()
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

    pub fn vibe_now_playing(&self) -> Option<String> {
        self.vibe_now_playing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

struct ActiveStageDecode {
    samples: Vec<f32>,
    cursor: usize,
    pending_frames: Vec<[f32; 2]>,
    pending_cursor: usize,
    dsp: StageDspChain,
    cdg: Option<CdgPlayer>,
    lrc: Option<LrcDocument>,
    last_lrc_idx: Option<usize>,
    dsp_out: Vec<f32>,
}

#[allow(clippy::too_many_arguments)]
fn spawn_stage_worker(
    app: AppHandle,
    media_registry: Arc<StageMediaRegistry>,
    output_sr: u32,
    clock: Arc<AudioClock>,
    cmd_tx: Arc<Mutex<Option<Producer<MixerCommand>>>>,
    mut stage_tx: Option<Producer<[f32; 2]>>,
    rx: mpsc::Receiver<StageWorkerMsg>,
    active_visual: Arc<Mutex<StageVisualMode>>,
    duration_ms: Arc<AtomicU64>,
    is_playing: Arc<AtomicBool>,
    vibe_now_playing: Arc<Mutex<Option<String>>>,
) {
    let _ = std::thread::Builder::new()
        .name("stage-dsp-worker".to_string())
        .spawn(move || {
            let mut active: Option<ActiveStageDecode> = None;
            let mut paused = false;
            let mut last_tick = Instant::now();
            let mut last_cdg = Instant::now();
            let block_samples = ((output_sr as usize) / 100).max(256) * 2; // ~10ms stereo

            loop {
                while let Ok(msg) = rx.try_recv() {
                    match msg {
                        StageWorkerMsg::LoadAndPlay(load) => {
                            active = prepare_stage_track(
                                &load,
                                output_sr,
                                &media_registry,
                                &active_visual,
                                &duration_ms,
                            );
                            paused = false;
                            is_playing.store(active.is_some(), Ordering::Relaxed);
                            if let Ok(mut guard) = cmd_tx.lock()
                                && let Some(tx) = guard.as_mut()
                            {
                                let _ = tx.push(MixerCommand::ResetStageClock);
                                let _ = tx.push(MixerCommand::SetTempoRatio(load.tempo_ratio));
                                if active.is_some() {
                                    let _ = tx.push(MixerCommand::StartStage);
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
                        StageWorkerMsg::Stop => {
                            active = None;
                            paused = false;
                            is_playing.store(false, Ordering::Relaxed);
                            duration_ms.store(0, Ordering::Relaxed);
                            media_registry.clear();
                            *active_visual.lock().unwrap_or_else(|e| e.into_inner()) =
                                StageVisualMode::IdleBackdrop;
                        }
                    }
                }

                let mut progressed = false;
                if !paused && let Some(a) = active.as_mut() {
                    // 1. Drain any buffered DSP frames before running the next Rubber Band block
                    //    so tempo < 1.0 or is_final flushes never drop tail frames.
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

                    // 2. Decode/DSP next block only once pending_frames is fully pushed.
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
                    let track_dur = duration_ms.load(Ordering::Relaxed);
                    let ring_drained = stage_tx.as_ref().is_none_or(|tx| {
                        tx.slots() + 64 >= tx.buffer().capacity() || pts_ms >= track_dur
                    });

                    if a.cursor >= a.samples.len()
                        && a.pending_cursor >= a.pending_frames.len()
                        && ring_drained
                    {
                        active = None;
                        is_playing.store(false, Ordering::Relaxed);
                        duration_ms.store(0, Ordering::Relaxed);
                        media_registry.clear();
                        *active_visual.lock().unwrap_or_else(|e| e.into_inner()) =
                            StageVisualMode::IdleBackdrop;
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
                            let rgba = cdg.render_rgba();
                            let _ = app.emit_to("stage", "stage:cdg-frame", rgba);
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
                    let tick = PlaybackTick {
                        audio_pts_ms: clock.visual_pts_ms(),
                        duration_ms: duration_ms.load(Ordering::Relaxed),
                        is_playing: is_playing.load(Ordering::Relaxed),
                        visual_mode: active_visual
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone(),
                        vibe_now_playing: vibe_now_playing
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone(),
                    };
                    let _ = app.emit_to("booth", "playback:tick", &tick);
                    let _ = app.emit_to("stage", "playback:tick", &tick);
                }

                if !progressed {
                    std::thread::sleep(Duration::from_millis(8));
                }
            }
        });
}

fn prepare_stage_track(
    load: &StageTrackLoad,
    output_sr: u32,
    media_registry: &Arc<StageMediaRegistry>,
    active_visual: &Arc<Mutex<StageVisualMode>>,
    duration_ms: &Arc<AtomicU64>,
) -> Option<ActiveStageDecode> {
    // Always invalidate any prior video token before loading a new track (HC04).
    media_registry.clear();

    let mut cdg: Option<CdgPlayer> = None;
    let mut lrc: Option<LrcDocument> = None;
    let visual: StageVisualMode;
    let decoded: DecodedAudio;

    match load.format.as_str() {
        "cdg_zip" => {
            let zip_media = load_cdg_zip_from_path(&load.path).ok()?;
            decoded = decode_audio_bytes(zip_media.audio_bytes, Some(&zip_media.audio_ext)).ok()?;
            cdg = Some(CdgPlayer::from_bytes(&zip_media.cdg_bytes));
            visual = StageVisualMode::CdgCanvas {
                width: CDG_WIDTH as u32,
                height: CDG_HEIGHT as u32,
            };
        }
        "cdg_pair" => {
            let cdg_bytes = fs::read(&load.path).ok()?;
            let audio_path = find_companion_audio(&load.path)?;
            decoded = decode_audio_file(&audio_path).ok()?;
            cdg = Some(CdgPlayer::from_bytes(&cdg_bytes));
            visual = StageVisualMode::CdgCanvas {
                width: CDG_WIDTH as u32,
                height: CDG_HEIGHT as u32,
            };
        }
        "audio_lrc" => {
            let lrc_text = fs::read_to_string(&load.path).ok()?;
            let doc = LrcDocument::parse(&lrc_text);
            let audio_path = find_companion_audio(&load.path)?;
            decoded = decode_audio_file(&audio_path).ok()?;
            let lines = doc.lines.iter().map(|l| l.text.clone()).collect();
            lrc = Some(doc);
            visual = StageVisualMode::Lrc {
                lines,
                active_index: None,
            };
        }
        "video" => {
            decoded = decode_audio_file(&load.path).ok()?;
            let token = media_registry.rotate_token(&load.path);
            visual = StageVisualMode::Video { media_token: token };
        }
        _ => {
            decoded = decode_audio_file(&load.path).ok()?;
            visual = StageVisualMode::Visualizer;
        }
    }

    let samples = resample_stereo(&decoded.samples, decoded.sample_rate, output_sr);
    let mut dsp = StageDspChain::new(output_sr, -14.0, load.track_lufs).ok()?;
    dsp.set_semitones(load.semitones);
    dsp.set_tempo_ratio(f64::from(load.tempo_ratio));
    dsp.set_multiplex(load.multiplex);

    // Commit visual mode and duration only after decode + DSP initialization succeed.
    duration_ms.store(decoded.duration_ms(), Ordering::Relaxed);
    *active_visual.lock().unwrap_or_else(|e| e.into_inner()) = visual;

    Some(ActiveStageDecode {
        samples,
        cursor: 0,
        pending_frames: Vec::with_capacity(2048),
        pending_cursor: 0,
        dsp,
        cdg,
        lrc,
        last_lrc_idx: None,
        dsp_out: Vec::with_capacity(4096),
    })
}
