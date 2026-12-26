use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use hoster_core::audio::dsp::{MultiplexMode, StageDspChain};
use hoster_core::media::analysis::{AnalysisConfig, analyze_pcm, compute_waveform_peaks};
use hoster_core::media::cdg::{CDG_HEIGHT, CDG_WIDTH, CdgPlayer};
use hoster_core::media::decoder::{DecodedAudio, decode_audio_bytes, decode_audio_file};
use hoster_core::media::lrc::LrcDocument;
use hoster_core::media::zip_archive::load_cdg_zip_from_path;
use hoster_core::stage::{StageMediaRegistry, StageVisualMode};
use hoster_core::store::Store;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::playback_vibe::{find_companion_audio, resample_stereo};

#[derive(Debug, Clone, Serialize)]
pub struct PlaybackTick {
    pub audio_pts_ms: u64,
    pub duration_ms: u64,
    pub is_playing: bool,
    pub visual_mode: StageVisualMode,
    pub vibe_now_playing: Option<String>,
    pub cue: StageCueOverview,
}

/// Minimal public-only playback tick for the isolated Stage window (HC04).
#[derive(Debug, Clone, Serialize)]
struct StagePlaybackTick {
    audio_pts_ms: u64,
    is_playing: bool,
    visual_mode: StageVisualMode,
}

pub fn emit_playback_ticks(
    app: &AppHandle,
    audio_pts_ms: u64,
    duration_ms: u64,
    is_playing: bool,
    visual_mode: StageVisualMode,
    vibe_now_playing: Option<String>,
    cue: StageCueOverview,
) {
    let stage_tick = StagePlaybackTick {
        audio_pts_ms,
        is_playing,
        visual_mode: visual_mode.clone(),
    };
    let booth_tick = PlaybackTick {
        audio_pts_ms,
        duration_ms,
        is_playing,
        visual_mode,
        vibe_now_playing,
        cue,
    };
    let _ = app.emit_to("booth", "playback:tick", &booth_tick);
    let _ = app.emit_to("stage", "playback:tick", &stage_tick);
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StageCueOverview {
    pub lead_in_ms: u64,
    pub tail_out_ms: u64,
    pub waveform_peaks: Vec<u8>,
}

pub struct StageTrackLoad {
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
    })
}
