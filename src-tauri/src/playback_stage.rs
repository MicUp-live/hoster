use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hoster_core::audio::dsp::{MultiplexMode, StageDspChain};
use hoster_core::audio::mixer::{AudioClock, BusState, MixerCommand};
use hoster_core::media::analysis::{AnalysisConfig, analyze_pcm, compute_waveform_peaks};
use hoster_core::media::cdg::{CDG_HEIGHT, CDG_WIDTH, CdgPlayer};
use hoster_core::media::decoder::{DecodedAudio, decode_audio_bytes, decode_audio_file};
use hoster_core::media::lrc::LrcDocument;
use hoster_core::media::zip_archive::load_cdg_zip_from_path;
use hoster_core::stage::{StageMediaRegistry, StageVisualMode};
use hoster_core::store::Store;
use rtrb::Producer;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::playback_vibe::{find_companion_audio, resample_stereo};

pub enum StageWorkerMsg {
    LoadAndPlay(StageTrackLoad),
    SetPaused(bool),
    SetSemitones(i8),
    SetTempo(f32),
    SetMultiplex(MultiplexMode),
    SeekMs(u64),
    Stop,
    StartExternalStage,
    RebindMixer {
        output_sr: u32,
        clock: Arc<AudioClock>,
        stage_tx: Option<Producer<[f32; 2]>>,
    },
    Shutdown,
}

fn emit_cdg_frame(app: &AppHandle, frame: String) {
    let _ = app.emit_to("stage", "stage:cdg-frame", &frame);
    let _ = app.emit_to("booth", "stage:cdg-frame", frame);
}

fn push_mixer_cmds(cmd_tx: &Arc<Mutex<Option<Producer<MixerCommand>>>>, cmds: &[MixerCommand]) {
    if let Ok(mut guard) = cmd_tx.lock()
        && let Some(tx) = guard.as_mut()
    {
        for &cmd in cmds {
            let _ = tx.push(cmd);
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PlaybackTick {
    pub audio_pts_ms: u64,
    pub duration_ms: u64,
    pub is_playing: bool,
    pub tempo_ratio: f32,
    pub visual_mode: StageVisualMode,
    pub vibe_now_playing: Option<String>,
    pub cue: StageCueOverview,
}

/// Minimal public-only playback tick for the isolated Stage window (HC04).
#[derive(Debug, Clone, Serialize)]
struct StagePlaybackTick {
    audio_pts_ms: u64,
    is_playing: bool,
    tempo_ratio: f32,
    visual_mode: StageVisualMode,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StageCueOverview {
    pub lead_in_ms: u64,
    pub tail_out_ms: u64,
    pub waveform_peaks: Vec<u8>,
}

pub struct StageTrackLoad {
    pub performance_id: u64,
    pub track_id: Option<i64>,
    pub path: PathBuf,
    pub format: String,
    pub semitones: i8,
    pub tempo_ratio: f32,
    pub multiplex: MultiplexMode,
    pub cached_lufs: Option<f64>,
    pub cached_lead_in_ms: Option<u64>,
    pub cached_tail_out_ms: Option<u64>,
}

pub struct ActiveStageDecode {
    performance_id: u64,
    pub samples: Vec<f32>,
    pub cursor: usize,
    pub pending_frames: Vec<[f32; 2]>,
    pub pending_cursor: usize,
    pub dsp: StageDspChain,
    pub cdg: Option<CdgPlayer>,
    pub lrc: Option<LrcDocument>,
    pub last_lrc_idx: Option<usize>,
    pub dsp_out: Vec<f32>,
    pub lead_in_ms: u64,
    pub tail_out_ms: u64,
    pub tail_fade_started: bool,
}

pub fn prepare_stage_track(
    load: &StageTrackLoad,
    output_sr: u32,
    db_path: Option<&PathBuf>,
    media_registry: &Arc<StageMediaRegistry>,
    active_visual: &Arc<Mutex<StageVisualMode>>,
    cue_overview: &Arc<Mutex<StageCueOverview>>,
    duration_ms: &Arc<AtomicU64>,
) -> Result<ActiveStageDecode, String> {
    media_registry.clear();

    let mut cdg: Option<CdgPlayer> = None;
    let mut lrc: Option<LrcDocument> = None;
    let visual: StageVisualMode;
    let decoded: DecodedAudio;

    match load.format.as_str() {
        "cdg_zip" => {
            let zip_media = load_cdg_zip_from_path(&load.path)
                .map_err(|e| format!("failed to read CD+G zip: {e}"))?;
            decoded = decode_audio_bytes(zip_media.audio_bytes, Some(&zip_media.audio_ext))
                .map_err(|e| format!("failed to decode zip audio: {e}"))?;
            cdg = Some(CdgPlayer::from_bytes(&zip_media.cdg_bytes));
            visual = StageVisualMode::CdgCanvas {
                width: CDG_WIDTH as u32,
                height: CDG_HEIGHT as u32,
            };
        }
        "cdg_pair" => {
            let cdg_bytes =
                fs::read(&load.path).map_err(|e| format!("failed to read CD+G file: {e}"))?;
            let audio_path = find_companion_audio(&load.path)
                .ok_or_else(|| "companion audio file not found for .cdg".to_string())?;
            decoded = decode_audio_file(&audio_path)
                .map_err(|e| format!("failed to decode companion audio: {e}"))?;
            cdg = Some(CdgPlayer::from_bytes(&cdg_bytes));
            visual = StageVisualMode::CdgCanvas {
                width: CDG_WIDTH as u32,
                height: CDG_HEIGHT as u32,
            };
        }
        "audio_lrc" => {
            let lrc_text = fs::read_to_string(&load.path)
                .map_err(|e| format!("failed to read .lrc file: {e}"))?;
            let doc = LrcDocument::parse(&lrc_text);
            let audio_path = find_companion_audio(&load.path)
                .ok_or_else(|| "companion audio file not found for .lrc".to_string())?;
            decoded = decode_audio_file(&audio_path)
                .map_err(|e| format!("failed to decode companion audio: {e}"))?;
            let lines = doc.lines.iter().map(|l| l.text.clone()).collect();
            lrc = Some(doc);
            visual = StageVisualMode::Lrc {
                lines,
                active_index: None,
            };
        }
        "video" => {
            decoded = decode_audio_file(&load.path)
                .map_err(|e| format!("failed to decode video audio track: {e}"))?;
            let token = media_registry.rotate_token(&load.path);
            visual = StageVisualMode::Video { media_token: token };
        }
        _ => {
            decoded = decode_audio_file(&load.path)
                .map_err(|e| format!("failed to decode audio file: {e}"))?;
            visual = StageVisualMode::Visualizer;
        }
    }

    let first_lyric_ms = cdg
        .as_ref()
        .and_then(CdgPlayer::first_draw_ms)
        .or_else(|| lrc.as_ref().and_then(LrcDocument::first_lyric_ms));
    let last_lyric_ms = cdg
        .as_ref()
        .and_then(CdgPlayer::last_draw_ms)
        .or_else(|| lrc.as_ref().and_then(LrcDocument::last_lyric_ms));

    let (track_lufs, lead_in_ms, tail_out_ms) = match (
        load.cached_lufs,
        load.cached_lead_in_ms,
        load.cached_tail_out_ms,
    ) {
        (Some(lufs), Some(lead), Some(tail)) => (lufs, lead, tail),
        _ => {
            let cfg = AnalysisConfig {
                first_lyric_ms,
                last_lyric_ms,
                ..AnalysisConfig::default()
            };
            if let Ok(analysis) = analyze_pcm(&decoded, &cfg) {
                if let (Some(tid), Some(db)) = (load.track_id, db_path)
                    && let Ok(store) = Store::open(db)
                {
                    let _ = store.update_track_analysis(
                        tid,
                        analysis.duration_ms,
                        analysis.integrated_lufs,
                        analysis.true_peak_dbtp,
                        analysis.lead_in_ms,
                        analysis.tail_out_ms,
                    );
                }
                (
                    analysis.integrated_lufs,
                    analysis.lead_in_ms,
                    analysis.tail_out_ms,
                )
            } else {
                (-14.0, 0, decoded.duration_ms())
            }
        }
    };

    let waveform_peaks = compute_waveform_peaks(&decoded.samples, 96);
    let samples = resample_stereo(&decoded.samples, decoded.sample_rate, output_sr);
    let mut dsp = StageDspChain::new(output_sr, -14.0, track_lufs)
        .map_err(|e| format!("Rubber Band DSP init failed: {e}"))?;
    dsp.set_semitones(load.semitones);
    dsp.set_tempo_ratio(f64::from(load.tempo_ratio));
    dsp.set_multiplex(load.multiplex);

    let start_frame = ((lead_in_ms * u64::from(output_sr)) / 1_000) as usize;
    let start_cursor = (start_frame * 2).min(samples.len() & !1);

    duration_ms.store(decoded.duration_ms(), Ordering::Relaxed);
    *active_visual.lock().unwrap_or_else(|e| e.into_inner()) = visual;
    *cue_overview.lock().unwrap_or_else(|e| e.into_inner()) = StageCueOverview {
        lead_in_ms,
        tail_out_ms,
        waveform_peaks,
    };

    Ok(ActiveStageDecode {
        performance_id: load.performance_id,
        samples,
        cursor: start_cursor,
        pending_frames: Vec::with_capacity(2048),
        pending_cursor: 0,
        dsp,
        cdg,
        lrc,
        last_lrc_idx: None,
        dsp_out: Vec::with_capacity(4096),
        lead_in_ms,
        tail_out_ms,
        tail_fade_started: false,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_stage_worker(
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
) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("stage-dsp-worker".to_string())
        .spawn(move || {
            let mut output_sr = initial_sr.max(8_000);
            let mut active: Option<ActiveStageDecode> = None;
            let mut paused = false;
            let mut external = false;
            let mut seek_guard: Option<(u64, Instant)> = None;
            let mut last_tick = Instant::now();
            let mut last_cdg = Instant::now();

            let clear_stage =
                |active: &mut Option<ActiveStageDecode>,
                 paused: &mut bool,
                 seek_guard: &mut Option<(u64, Instant)>| {
                    *active = None;
                    *paused = false;
                    *seek_guard = None;
                    is_playing.store(false, Ordering::Relaxed);
                    duration_ms.store(0, Ordering::Relaxed);
                    media_registry.clear();
                    *active_visual.lock().unwrap_or_else(|e| e.into_inner()) =
                        StageVisualMode::IdleBackdrop;
                    *cue_overview.lock().unwrap_or_else(|e| e.into_inner()) =
                        StageCueOverview::default();
                };

            loop {
                let block_samples = ((output_sr as usize) / 100).max(256) * 2;
                let mut shutdown = false;
                while let Ok(msg) = rx.try_recv() {
                    match msg {
                        StageWorkerMsg::LoadAndPlay(load) => {
                            external = false;
                            let result = if stage_tx.is_none() {
                                Err("No audio output is available for Stage playback".to_string())
                            } else {
                                prepare_stage_track(
                                    &load,
                                    output_sr,
                                    db_path.as_ref(),
                                    &media_registry,
                                    &active_visual,
                                    &cue_overview,
                                    &duration_ms,
                                )
                            };
                            match result {
                                Ok(mut prepared) => {
                                    let start_ms = prepared.lead_in_ms;
                                    if let Some(cdg) = prepared.cdg.as_mut() {
                                        let _ = cdg.seek_ms(start_ms);
                                        emit_cdg_frame(&app, cdg.render_indexed_packet_base64());
                                    }
                                    active = Some(prepared);
                                    paused = false;
                                    seek_guard = Some((
                                        start_ms,
                                        Instant::now() + Duration::from_millis(300),
                                    ));
                                    is_playing.store(true, Ordering::Relaxed);
                                    push_mixer_cmds(
                                        &cmd_tx,
                                        &[
                                            MixerCommand::SeekStagePtsMs(start_ms),
                                            MixerCommand::SetTempoRatio(load.tempo_ratio),
                                            MixerCommand::StartStage,
                                        ],
                                    );
                                }
                                Err(err_msg) => {
                                    clear_stage(&mut active, &mut paused, &mut seek_guard);
                                    crate::stage_turn::reset(&app, Some(load.performance_id));
                                    push_mixer_cmds(&cmd_tx, &[MixerCommand::StageDecodeError]);
                                    let _ = app.emit_to("booth", "playback:error", err_msg);
                                }
                            }
                        }
                        StageWorkerMsg::SetPaused(p) => {
                            paused = p;
                            is_playing.store(!p && active.is_some(), Ordering::Relaxed);
                            push_mixer_cmds(&cmd_tx, &[MixerCommand::SetStagePaused(p)]);
                        }
                        StageWorkerMsg::SetSemitones(st) => {
                            if let Some(a) = active.as_mut() {
                                a.dsp.set_semitones(st);
                            }
                        }
                        StageWorkerMsg::SetTempo(t) => {
                            let clamped = t.clamp(0.80, 1.20);
                            push_mixer_cmds(&cmd_tx, &[MixerCommand::SetTempoRatio(clamped)]);
                            if let Some(a) = active.as_mut() {
                                a.dsp.set_tempo_ratio(f64::from(clamped));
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
                                a.tail_fade_started = false;
                                if let Some(cdg) = a.cdg.as_mut()
                                    && cdg.seek_ms(clamped)
                                {
                                    emit_cdg_frame(&app, cdg.render_indexed_packet_base64());
                                }
                                push_mixer_cmds(&cmd_tx, &[MixerCommand::SeekStagePtsMs(clamped)]);
                                seek_guard =
                                    Some((clamped, Instant::now() + Duration::from_millis(300)));
                            }
                        }
                        StageWorkerMsg::Stop => {
                            external = false;
                            clear_stage(&mut active, &mut paused, &mut seek_guard);
                            push_mixer_cmds(
                                &cmd_tx,
                                &[
                                    MixerCommand::SetStagePaused(false),
                                    MixerCommand::FinishStage,
                                    MixerCommand::ResetStageClock,
                                ],
                            );
                        }
                        StageWorkerMsg::StartExternalStage => {
                            external = true;
                            clear_stage(&mut active, &mut paused, &mut seek_guard);
                            push_mixer_cmds(
                                &cmd_tx,
                                &[
                                    MixerCommand::SetStagePaused(false),
                                    MixerCommand::ResetStageClock,
                                    MixerCommand::StartExternalStage,
                                ],
                            );
                        }
                        StageWorkerMsg::RebindMixer {
                            output_sr: new_sr,
                            clock: new_clock,
                            stage_tx: new_tx,
                        } => {
                            output_sr = new_sr.max(8_000);
                            clock = new_clock;
                            stage_tx = new_tx;
                            let interrupted = active.as_ref().map(|track| track.performance_id);
                            clear_stage(&mut active, &mut paused, &mut seek_guard);
                            if let Some(id) = interrupted {
                                crate::stage_turn::reset(&app, Some(id));
                            } else if external {
                                push_mixer_cmds(&cmd_tx, &[MixerCommand::StartExternalStage]);
                            }
                        }
                        StageWorkerMsg::Shutdown => {
                            shutdown = true;
                            break;
                        }
                    }
                }
                if shutdown {
                    break;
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
                    let latency_ms =
                        ((a.dsp.latency_frames() as u64) * 1_000) / u64::from(output_sr);
                    let visual_pts_ms = pts_ms.saturating_sub(latency_ms);
                    let seek_settling = match seek_guard {
                        Some((t, dl)) if pts_ms.abs_diff(t) > 250 && Instant::now() < dl => true,
                        Some(_) => {
                            seek_guard = None;
                            false
                        }
                        None => false,
                    };
                    let track_dur = duration_ms.load(Ordering::Relaxed);
                    // Trigger the 2-second Vibe crossfade ahead of tail_out_ms so Stage audio
                    // fades smoothly instead of cutting off abruptly at the trim point.
                    if !seek_settling
                        && !a.tail_fade_started
                        && a.tail_out_ms > 0
                        && a.tail_out_ms < track_dur
                        && pts_ms.saturating_add(2_000) >= a.tail_out_ms
                    {
                        a.tail_fade_started = true;
                        push_mixer_cmds(&cmd_tx, &[MixerCommand::FinishStage]);
                    }
                    let tail_reached = !seek_settling
                        && a.tail_out_ms > 0
                        && a.tail_out_ms < track_dur
                        && (pts_ms >= a.tail_out_ms
                            || (a.tail_fade_started && clock.state() == BusState::IdleVibe));
                    let ring_drained = !seek_settling
                        && stage_tx.as_ref().is_some_and(|tx| {
                            tx.slots() + 64 >= tx.buffer().capacity() || pts_ms >= track_dur
                        });

                    if tail_reached
                        || (a.cursor >= a.samples.len()
                            && a.pending_cursor >= a.pending_frames.len()
                            && ring_drained)
                    {
                        let id = a.performance_id;
                        let already_fading = a.tail_fade_started;
                        clear_stage(&mut active, &mut paused, &mut seek_guard);
                        if !already_fading {
                            push_mixer_cmds(&cmd_tx, &[MixerCommand::FinishStage]);
                        }
                        push_mixer_cmds(
                            &cmd_tx,
                            &[
                                MixerCommand::SetStagePaused(false),
                                MixerCommand::ResetStageClock,
                            ],
                        );
                        crate::stage_turn::handle_eof(&app, id);
                    }

                    if let Some(a) = active.as_mut() {
                        if let Some(cdg) = a.cdg.as_mut()
                            && last_cdg.elapsed() >= Duration::from_millis(33)
                            && cdg.seek_ms(visual_pts_ms)
                        {
                            last_cdg = Instant::now();
                            emit_cdg_frame(&app, cdg.render_indexed_packet_base64());
                        }
                        if let Some(lrc) = a.lrc.as_ref() {
                            let idx = lrc.active_line_index(visual_pts_ms);
                            if idx != a.last_lrc_idx {
                                a.last_lrc_idx = idx;
                                let mut vis =
                                    active_visual.lock().unwrap_or_else(|e| e.into_inner());
                                if let StageVisualMode::Lrc { active_index, .. } = &mut *vis {
                                    *active_index = idx;
                                } else {
                                    *vis = StageVisualMode::Lrc {
                                        lines: lrc.lines.iter().map(|l| l.text.clone()).collect(),
                                        active_index: idx,
                                    };
                                }
                            }
                        }
                    }
                }

                if last_tick.elapsed() >= Duration::from_millis(65) {
                    last_tick = Instant::now();
                    let lat_ms = active.as_ref().map_or(0, |a| {
                        ((a.dsp.latency_frames() as u64) * 1_000) / u64::from(output_sr)
                    });
                    let pts = clock.visual_pts_ms().saturating_sub(lat_ms);
                    let playing = is_playing.load(Ordering::Relaxed);
                    let tempo = clock.tempo_ratio();
                    let vis = active_visual
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    let stage_tick = StagePlaybackTick {
                        audio_pts_ms: pts,
                        is_playing: playing,
                        tempo_ratio: tempo,
                        visual_mode: vis.clone(),
                    };
                    let booth_tick = PlaybackTick {
                        audio_pts_ms: pts,
                        duration_ms: duration_ms.load(Ordering::Relaxed),
                        is_playing: playing,
                        tempo_ratio: tempo,
                        visual_mode: vis,
                        vibe_now_playing: vibe_now_playing
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone(),
                        cue: cue_overview
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone(),
                    };
                    let _ = app.emit_to("booth", "playback:tick", &booth_tick);
                    let _ = app.emit_to("stage", "playback:tick", &stage_tick);
                }

                if !progressed {
                    std::thread::sleep(Duration::from_millis(8));
                }
            }
        })
        .ok()
}
