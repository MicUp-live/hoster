use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hoster_core::audio::dsp::{MultiplexMode, StageDspChain};
use hoster_core::audio::mixer::{AudioClock, MixerCommand};
use hoster_core::audio::output::PreviewOutputStream;
use hoster_core::media::cdg::CdgPlayer;
use hoster_core::media::decoder::{decode_audio_bytes, decode_audio_file};
use hoster_core::media::lrc::LrcDocument;
use hoster_core::media::zip_archive::load_cdg_zip_from_path;
use rtrb::Producer;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::playback_vibe::resample_stereo;
use hoster_core::media::find_companion_audio;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PreviewStateDto {
    pub active: bool,
    pub is_playing: bool,
    pub track_id: Option<i64>,
    pub queue_item_id: Option<i64>,
    pub title: String,
    pub artist: String,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub key_change: i8,
    pub tempo_ratio: f32,
    pub multiplex_mode: String,
    pub visual_kind: String,
    pub active_lyric: String,
    pub audio_device: Option<String>,
}

pub struct PreviewTrackLoad {
    pub track_id: Option<i64>,
    pub queue_item_id: Option<i64>,
    pub title: String,
    pub artist: String,
    pub path: PathBuf,
    pub format: String,
    pub semitones: i8,
    pub tempo_ratio: f32,
    pub multiplex: MultiplexMode,
    pub cached_lufs: Option<f64>,
}

pub enum PreviewWorkerMsg {
    Load(PreviewTrackLoad),
    SetPaused(bool),
    SetSemitones(i8),
    SetTempo(f32),
    SetMultiplex(MultiplexMode),
    SeekMs(u64),
    Stop,
    SetOutputDevice(Option<String>, mpsc::SyncSender<Result<(), String>>),
    Shutdown,
    RebindTx {
        preview_tx: Option<Producer<[f32; 2]>>,
        output_sr: u32,
        clock: Arc<AudioClock>,
    },
}

struct ActivePreview {
    samples: Vec<f32>,
    cursor: usize,
    pending_frames: Vec<[f32; 2]>,
    pending_cursor: usize,
    dsp: StageDspChain,
    dsp_out: Vec<f32>,
    duration_ms: u64,
    cdg: Option<CdgPlayer>,
    lrc: Option<LrcDocument>,
    visual_kind: String,
}

fn multiplex_label(mode: MultiplexMode) -> String {
    match mode {
        MultiplexMode::LeftMono => "left_mono".to_string(),
        MultiplexMode::RightMono => "right_mono".to_string(),
        MultiplexMode::Stereo => "stereo".to_string(),
    }
}

fn decode_preview_media(load: &PreviewTrackLoad, output_sr: u32) -> Result<ActivePreview, String> {
    let mut cdg: Option<CdgPlayer> = None;
    let mut lrc: Option<LrcDocument> = None;
    let visual_kind: String;
    let decoded = match load.format.as_str() {
        "cdg_zip" => {
            let zip = load_cdg_zip_from_path(&load.path)
                .map_err(|e| format!("preview failed to read CD+G zip: {e}"))?;
            cdg = Some(CdgPlayer::from_bytes(&zip.cdg_bytes));
            visual_kind = "cdg".to_string();
            decode_audio_bytes(zip.audio_bytes, Some(&zip.audio_ext))
                .map_err(|e| format!("preview failed to decode zip audio: {e}"))?
        }
        "cdg_pair" => {
            let cdg_bytes = fs::read(&load.path)
                .map_err(|e| format!("preview failed to read CD+G file: {e}"))?;
            cdg = Some(CdgPlayer::from_bytes(&cdg_bytes));
            visual_kind = "cdg".to_string();
            let audio_path = find_companion_audio(&load.path)
                .ok_or_else(|| "preview companion audio file not found".to_string())?;
            decode_audio_file(&audio_path)
                .map_err(|e| format!("preview failed to decode companion audio: {e}"))?
        }
        "audio_lrc" => {
            let text = fs::read_to_string(&load.path)
                .map_err(|e| format!("preview failed to read .lrc file: {e}"))?;
            lrc = Some(LrcDocument::parse(&text));
            visual_kind = "lrc".to_string();
            let audio_path = find_companion_audio(&load.path)
                .ok_or_else(|| "preview companion audio file not found".to_string())?;
            decode_audio_file(&audio_path)
                .map_err(|e| format!("preview failed to decode companion audio: {e}"))?
        }
        "video" => {
            visual_kind = "video".to_string();
            decode_audio_file(&load.path)
                .map_err(|e| format!("preview failed to decode video audio: {e}"))?
        }
        _ => {
            visual_kind = "audio".to_string();
            decode_audio_file(&load.path)
                .map_err(|e| format!("preview failed to decode audio: {e}"))?
        }
    };

    let duration_ms = decoded.duration_ms();
    let samples = resample_stereo(&decoded.samples, decoded.sample_rate, output_sr);
    let target_lufs = f64::from(
        hoster_core::profile::CustomizationProfile::default_dark_sticker()
            .transitions
            .target_lufs,
    );
    let track_lufs = load.cached_lufs.unwrap_or(target_lufs);
    let mut dsp = StageDspChain::new(output_sr, target_lufs, track_lufs)
        .map_err(|e| format!("preview Rubber Band init failed: {e}"))?;
    dsp.set_semitones(load.semitones);
    dsp.set_tempo_ratio(f64::from(load.tempo_ratio));
    dsp.set_multiplex(load.multiplex);

    Ok(ActivePreview {
        samples,
        cursor: 0,
        pending_frames: Vec::with_capacity(2048),
        pending_cursor: 0,
        dsp,
        dsp_out: Vec::with_capacity(4096),
        duration_ms,
        cdg,
        lrc,
        visual_kind,
    })
}

fn push_mixer_cmd(cmd_tx: &Arc<Mutex<Option<Producer<MixerCommand>>>>, cmd: MixerCommand) {
    if let Ok(mut guard) = cmd_tx.lock()
        && let Some(tx) = guard.as_mut()
    {
        let _ = tx.push(cmd);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_preview_worker(
    app: AppHandle,
    initial_sr: u32,
    initial_device: Option<String>,
    mut mixer_clock: Arc<AudioClock>,
    cmd_tx: Arc<Mutex<Option<Producer<MixerCommand>>>>,
    mut shared_mixer_tx: Option<Producer<[f32; 2]>>,
    rx: mpsc::Receiver<PreviewWorkerMsg>,
    shared_state: Arc<Mutex<PreviewStateDto>>,
) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("preview-pfl-worker".to_string())
        .spawn(move || {
            let mut mixer_sr = initial_sr.max(8_000);
            let mut dedicated_stream: Option<PreviewOutputStream> = None;
            let mut dedicated_tx: Option<Producer<[f32; 2]>> = None;
            let mut active_device: Option<String> = None;
            let mut output_sr = mixer_sr;

            if let Some(dev) = initial_device
                && let Ok((stream, tx)) = PreviewOutputStream::start(&dev)
            {
                output_sr = stream.sample_rate.max(8_000);
                dedicated_stream = Some(stream);
                dedicated_tx = Some(tx);
                active_device = Some(dev);
            }

            let mut active: Option<ActivePreview> = None;
            let mut seek_guard: Option<(u64, Instant)> = None;
            let mut state = PreviewStateDto {
                audio_device: active_device.clone(),
                ..PreviewStateDto::default()
            };
            *shared_state.lock().unwrap_or_else(|e| e.into_inner()) = state.clone();

            let mut last_tick = Instant::now();
            let mut last_cdg = Instant::now();

            let sync_and_emit =
                |app: &AppHandle, shared: &Arc<Mutex<PreviewStateDto>>, st: &PreviewStateDto| {
                    *shared.lock().unwrap_or_else(|e| e.into_inner()) = st.clone();
                    let _ = app.emit_to("booth", "preview:tick", st);
                };

            loop {
                let block_samples = ((output_sr as usize) / 100).max(256) * 2;
                let mut state_dirty = false;
                let mut shutdown = false;

                while let Ok(msg) = rx.try_recv() {
                    match msg {
                        PreviewWorkerMsg::Load(load) => {
                            if let Some(ref stream) = dedicated_stream {
                                stream.set_muted(true);
                                stream.request_flush();
                            } else {
                                push_mixer_cmd(&cmd_tx, MixerCommand::FlushPreviewRing);
                            }
                            match decode_preview_media(&load, output_sr) {
                                Ok(mut prepared) => {
                                    if let Some(cdg) = prepared.cdg.as_mut()
                                        && cdg.seek_ms(0)
                                    {
                                        let _ = app.emit_to(
                                            "booth",
                                            "preview:cdg-frame",
                                            cdg.render_indexed_packet_base64(),
                                        );
                                    }
                                    state = PreviewStateDto {
                                        active: true,
                                        is_playing: true,
                                        track_id: load.track_id,
                                        queue_item_id: load.queue_item_id,
                                        title: load.title,
                                        artist: load.artist,
                                        position_ms: 0,
                                        duration_ms: prepared.duration_ms,
                                        key_change: load.semitones.clamp(-6, 6),
                                        tempo_ratio: load.tempo_ratio.clamp(0.80, 1.20),
                                        multiplex_mode: multiplex_label(load.multiplex),
                                        visual_kind: prepared.visual_kind.clone(),
                                        active_lyric: String::new(),
                                        audio_device: active_device.clone(),
                                    };
                                    let tempo = state.tempo_ratio;
                                    active = Some(prepared);
                                    seek_guard =
                                        Some((0, Instant::now() + Duration::from_millis(300)));
                                    if let Some(ref stream) = dedicated_stream {
                                        stream.set_tempo_ratio(tempo);
                                        stream.seek_pts_ms(0);
                                        stream.set_muted(false);
                                    } else {
                                        push_mixer_cmd(
                                            &cmd_tx,
                                            MixerCommand::SetPreviewTempoRatio(tempo),
                                        );
                                        push_mixer_cmd(&cmd_tx, MixerCommand::SeekPreviewPtsMs(0));
                                        push_mixer_cmd(
                                            &cmd_tx,
                                            MixerCommand::SetPreviewActive(true),
                                        );
                                    }
                                    state_dirty = true;
                                }
                                Err(err) => {
                                    active = None;
                                    state = PreviewStateDto {
                                        audio_device: active_device.clone(),
                                        ..PreviewStateDto::default()
                                    };
                                    if let Some(ref stream) = dedicated_stream {
                                        stream.set_muted(true);
                                        stream.request_flush();
                                    }
                                    push_mixer_cmd(&cmd_tx, MixerCommand::SetPreviewActive(false));
                                    let _ = app.emit_to("booth", "playback:error", err);
                                    state_dirty = true;
                                }
                            }
                        }
                        PreviewWorkerMsg::SetPaused(paused) => {
                            if active.is_some() {
                                state.is_playing = !paused;
                                if let Some(ref stream) = dedicated_stream {
                                    stream.set_muted(!state.is_playing);
                                } else {
                                    push_mixer_cmd(
                                        &cmd_tx,
                                        MixerCommand::SetPreviewActive(state.is_playing),
                                    );
                                }
                                state_dirty = true;
                            }
                        }
                        PreviewWorkerMsg::SetSemitones(st) => {
                            let clamped = st.clamp(-6, 6);
                            state.key_change = clamped;
                            if let Some(a) = active.as_mut() {
                                a.dsp.set_semitones(clamped);
                            }
                            state_dirty = true;
                        }
                        PreviewWorkerMsg::SetTempo(t) => {
                            let clamped = if t.is_finite() {
                                t.clamp(0.80, 1.20)
                            } else {
                                1.0
                            };
                            state.tempo_ratio = clamped;
                            if let Some(a) = active.as_mut() {
                                a.dsp.set_tempo_ratio(f64::from(clamped));
                            }
                            if let Some(ref stream) = dedicated_stream {
                                stream.set_tempo_ratio(clamped);
                            } else {
                                push_mixer_cmd(
                                    &cmd_tx,
                                    MixerCommand::SetPreviewTempoRatio(clamped),
                                );
                            }
                            state_dirty = true;
                        }
                        PreviewWorkerMsg::SetMultiplex(m) => {
                            state.multiplex_mode = multiplex_label(m);
                            if let Some(a) = active.as_mut() {
                                a.dsp.set_multiplex(m);
                            }
                            state_dirty = true;
                        }
                        PreviewWorkerMsg::SeekMs(target_ms) => {
                            if let Some(a) = active.as_mut() {
                                let clamped = target_ms.min(a.duration_ms);
                                let frame_idx = ((clamped * u64::from(output_sr)) / 1_000) as usize;
                                a.cursor = (frame_idx * 2).min(a.samples.len() & !1);
                                a.pending_frames.clear();
                                a.pending_cursor = 0;
                                a.dsp.reset();
                                state.position_ms = clamped;
                                if let Some(cdg) = a.cdg.as_mut()
                                    && cdg.seek_ms(clamped)
                                {
                                    let _ = app.emit_to(
                                        "booth",
                                        "preview:cdg-frame",
                                        cdg.render_indexed_packet_base64(),
                                    );
                                }
                                if let Some(lrc) = a.lrc.as_ref() {
                                    state.active_lyric = lrc
                                        .active_line_index(clamped)
                                        .and_then(|i| lrc.lines.get(i))
                                        .map(|l| l.text.clone())
                                        .unwrap_or_default();
                                }
                                seek_guard =
                                    Some((clamped, Instant::now() + Duration::from_millis(300)));
                                if let Some(ref stream) = dedicated_stream {
                                    stream.seek_pts_ms(clamped);
                                } else {
                                    push_mixer_cmd(
                                        &cmd_tx,
                                        MixerCommand::SeekPreviewPtsMs(clamped),
                                    );
                                }
                                state_dirty = true;
                            }
                        }
                        PreviewWorkerMsg::Stop => {
                            active = None;
                            seek_guard = None;
                            state = PreviewStateDto {
                                audio_device: active_device.clone(),
                                ..PreviewStateDto::default()
                            };
                            if let Some(ref stream) = dedicated_stream {
                                stream.set_muted(true);
                                stream.seek_pts_ms(0);
                            }
                            push_mixer_cmd(&cmd_tx, MixerCommand::SetPreviewActive(false));
                            push_mixer_cmd(&cmd_tx, MixerCommand::SeekPreviewPtsMs(0));
                            state_dirty = true;
                        }
                        PreviewWorkerMsg::SetOutputDevice(dev_opt, reply) => {
                            let cleaned = dev_opt
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());
                            if cleaned == active_device {
                                sync_and_emit(&app, &shared_state, &state);
                                let _ = reply.send(Ok(()));
                                continue;
                            }
                            let res = match cleaned {
                                Some(dev_name) => match PreviewOutputStream::start(&dev_name) {
                                    Ok((stream, tx)) => {
                                        push_mixer_cmd(
                                            &cmd_tx,
                                            MixerCommand::SetPreviewActive(false),
                                        );
                                        output_sr = stream.sample_rate.max(8_000);
                                        dedicated_stream = Some(stream);
                                        dedicated_tx = Some(tx);
                                        active_device = Some(dev_name);
                                        Ok(())
                                    }
                                    Err(e) => Err(e.to_string()),
                                },
                                None => {
                                    dedicated_stream = None;
                                    dedicated_tx = None;
                                    output_sr = mixer_sr;
                                    active_device = None;
                                    Ok(())
                                }
                            };
                            if res.is_ok() {
                                active = None;
                                state = PreviewStateDto {
                                    audio_device: active_device.clone(),
                                    ..PreviewStateDto::default()
                                };
                                sync_and_emit(&app, &shared_state, &state);
                            }
                            let _ = reply.send(res);
                        }
                        PreviewWorkerMsg::RebindTx {
                            preview_tx: new_tx,
                            output_sr: new_sr,
                            clock: new_clock,
                        } => {
                            shared_mixer_tx = new_tx;
                            mixer_sr = new_sr.max(8_000);
                            mixer_clock = new_clock;
                            if dedicated_tx.is_none() {
                                output_sr = mixer_sr;
                                active = None;
                                seek_guard = None;
                                state = PreviewStateDto {
                                    audio_device: active_device.clone(),
                                    ..PreviewStateDto::default()
                                };
                                state_dirty = true;
                            }
                        }
                        PreviewWorkerMsg::Shutdown => {
                            shutdown = true;
                            break;
                        }
                    }
                }
                if shutdown {
                    break;
                }
                if dedicated_stream
                    .as_ref()
                    .is_some_and(PreviewOutputStream::stream_failed)
                {
                    dedicated_stream = None;
                    dedicated_tx = None;
                    active_device = None;
                    output_sr = mixer_sr;
                    active = None;
                    seek_guard = None;
                    state = PreviewStateDto {
                        audio_device: None,
                        ..PreviewStateDto::default()
                    };
                    sync_and_emit(&app, &shared_state, &state);
                    let _ = app.emit_to(
                        "booth",
                        "playback:error",
                        "Preview audio device disconnected — switched to Follow Stage.",
                    );
                }

                let mut progressed = false;
                if state.is_playing
                    && let Some(a) = active.as_mut()
                {
                    let active_tx = if dedicated_tx.is_some() {
                        dedicated_tx.as_mut()
                    } else {
                        shared_mixer_tx.as_mut()
                    };
                    if let Some(tx) = active_tx {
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

                    let raw_pts_ms = dedicated_stream
                        .as_ref()
                        .map(|s| s.clock().visual_pts_ms())
                        .unwrap_or_else(|| mixer_clock.visual_pts_ms())
                        .min(a.duration_ms);
                    let (pos_ms, seek_settling) = match seek_guard {
                        Some((target, deadline))
                            if raw_pts_ms.abs_diff(target) > 250 && Instant::now() < deadline =>
                        {
                            (target, true)
                        }
                        Some(_) => {
                            seek_guard = None;
                            (raw_pts_ms, false)
                        }
                        None => (raw_pts_ms, false),
                    };
                    state.position_ms = pos_ms;

                    if let Some(cdg) = a.cdg.as_mut()
                        && last_cdg.elapsed() >= Duration::from_millis(33)
                        && cdg.seek_ms(pos_ms)
                    {
                        last_cdg = Instant::now();
                        let _ = app.emit_to(
                            "booth",
                            "preview:cdg-frame",
                            cdg.render_indexed_packet_base64(),
                        );
                    }
                    if let Some(lrc) = a.lrc.as_ref() {
                        let lyric = lrc
                            .active_line_index(pos_ms)
                            .and_then(|i| lrc.lines.get(i))
                            .map(|l| l.text.clone())
                            .unwrap_or_default();
                        if lyric != state.active_lyric {
                            state.active_lyric = lyric;
                            state_dirty = true;
                        }
                    }

                    let ring_drained = !seek_settling
                        && if let Some(tx) = dedicated_tx.as_ref().or(shared_mixer_tx.as_ref()) {
                            tx.slots() + 64 >= tx.buffer().capacity() || pos_ms >= a.duration_ms
                        } else {
                            true
                        };
                    if a.cursor >= a.samples.len()
                        && a.pending_cursor >= a.pending_frames.len()
                        && ring_drained
                    {
                        state.is_playing = false;
                        if let Some(ref stream) = dedicated_stream {
                            stream.set_muted(true);
                        } else {
                            push_mixer_cmd(&cmd_tx, MixerCommand::SetPreviewActive(false));
                        }
                        state_dirty = true;
                    }
                }

                if state_dirty || (state.active && last_tick.elapsed() >= Duration::from_millis(80))
                {
                    last_tick = Instant::now();
                    sync_and_emit(&app, &shared_state, &state);
                }

                if !progressed {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        })
        .ok()
}
