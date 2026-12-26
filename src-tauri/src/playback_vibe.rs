use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use hoster_core::audio::dsp::VibeDspChain;
use hoster_core::audio::vibe::VibePlaylist;
use hoster_core::media::analysis::{AnalysisConfig, analyze_pcm};
use hoster_core::media::decoder::decode_audio_file;
use hoster_core::store::Store;
use rtrb::Producer;

pub enum VibeWorkerMsg {
    LoadFolder {
        folder: PathBuf,
        shuffle: bool,
        cursor: usize,
    },
    SetPlaying(bool),
    SetShuffle(bool),
    Skip,
    RebindTx(Option<Producer<[f32; 2]>>, u32),
}

fn decode_and_normalize_vibe_track(
    path: &Path,
    output_sr: u32,
    dsp: &mut VibeDspChain,
) -> Option<Vec<f32>> {
    let decoded = decode_audio_file(path).ok()?;
    let track_lufs = analyze_pcm(&decoded, &AnalysisConfig::default())
        .map(|a| a.integrated_lufs)
        .unwrap_or(-14.0);
    dsp.set_loudness_gain(-14.0, track_lufs);
    let mut rs = resample_stereo(&decoded.samples, decoded.sample_rate, output_sr);
    dsp.process_in_place(&mut rs);
    Some(rs)
}

fn persist_vibe_cursor(db_path: Option<&PathBuf>, folder: Option<&PathBuf>, cursor: usize) {
    let (Some(db), Some(dir)) = (db_path, folder) else {
        return;
    };
    if let Ok(store) = Store::open(db) {
        let _ = store.update_vibe_cursor(&dir.to_string_lossy(), cursor);
    }
}

pub fn spawn_vibe_worker(
    initial_sr: u32,
    db_path: Option<PathBuf>,
    mut vibe_tx: Option<Producer<[f32; 2]>>,
    rx: mpsc::Receiver<VibeWorkerMsg>,
    vibe_now_playing: Arc<Mutex<Option<String>>>,
) {
    let _ = std::thread::Builder::new()
        .name("vibe-dsp-worker".to_string())
        .spawn(move || {
            let mut output_sr = initial_sr.max(8_000);
            let mut playlist: Option<VibePlaylist> = None;
            let mut folder_path: Option<PathBuf> = None;
            let mut playing = true;
            let mut samples: Vec<f32> = Vec::new();
            let mut cursor = 0usize;
            let mut dsp = VibeDspChain::new(output_sr, -14.0, -14.0);
            let mut next_preloaded: Option<(Option<String>, usize, Vec<f32>)> = None;
            let mut failed_streak: usize = 0;

            loop {
                while let Ok(msg) = rx.try_recv() {
                    match msg {
                        VibeWorkerMsg::LoadFolder {
                            folder,
                            shuffle,
                            cursor: saved_cursor,
                        } => {
                            let mut pl = VibePlaylist::from_folder(&folder, shuffle, 42);
                            pl.set_cursor(saved_cursor);
                            folder_path = Some(folder);
                            playlist = Some(pl);
                            samples.clear();
                            cursor = 0;
                            next_preloaded = None;
                            failed_streak = 0;
                        }
                        VibeWorkerMsg::SetPlaying(p) => playing = p,
                        VibeWorkerMsg::SetShuffle(s) => {
                            if let Some(pl) = playlist.as_mut() {
                                pl.set_shuffle(s);
                                next_preloaded = None;
                            }
                        }
                        VibeWorkerMsg::Skip => {
                            if let Some(pl) = playlist.as_mut() {
                                pl.next_track();
                                persist_vibe_cursor(
                                    db_path.as_ref(),
                                    folder_path.as_ref(),
                                    pl.cursor(),
                                );
                            }
                            samples.clear();
                            cursor = 0;
                            next_preloaded = None;
                            failed_streak = 0;
                        }
                        VibeWorkerMsg::RebindTx(new_tx, new_sr) => {
                            vibe_tx = new_tx;
                            if new_sr > 0 && new_sr != output_sr {
                                output_sr = new_sr;
                                dsp = VibeDspChain::new(output_sr, -14.0, -14.0);
                                samples.clear();
                                cursor = 0;
                                next_preloaded = None;
                            }
                        }
                    }
                }

                if playing
                    && let Some(tx) = vibe_tx.as_mut()
                    && tx.slots() >= 1024
                {
                    if cursor >= samples.len() {
                        if let Some((title, track_cursor, buf)) = next_preloaded.take() {
                            *vibe_now_playing.lock().unwrap_or_else(|e| e.into_inner()) = title;
                            persist_vibe_cursor(
                                db_path.as_ref(),
                                folder_path.as_ref(),
                                track_cursor,
                            );
                            samples = buf;
                            cursor = 0;
                            failed_streak = 0;
                        } else if let Some(pl) = playlist.as_mut()
                            && !pl.is_empty()
                            && failed_streak < pl.len()
                            && let Some(path) = pl.current_track().map(Path::to_path_buf)
                        {
                            let cur_idx = pl.cursor();
                            let title = path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .map(str::to_string);
                            if let Some(buf) =
                                decode_and_normalize_vibe_track(&path, output_sr, &mut dsp)
                            {
                                *vibe_now_playing.lock().unwrap_or_else(|e| e.into_inner()) = title;
                                persist_vibe_cursor(
                                    db_path.as_ref(),
                                    folder_path.as_ref(),
                                    cur_idx,
                                );
                                samples = buf;
                                cursor = 0;
                                failed_streak = 0;
                            } else {
                                failed_streak += 1;
                            }
                            pl.next_track();
                        }

                        // Apply 2-second equal-power overlap crossfade into the next Vibe track
                        // when current track is long enough (> 6s).
                        let xfade_samples = (output_sr as usize) * 2 * 2; // 2s stereo
                        if samples.len() > xfade_samples * 3
                            && next_preloaded.is_none()
                            && let Some(pl) = playlist.as_mut()
                            && let Some(next_path) = pl.current_track().map(Path::to_path_buf)
                        {
                            let next_idx = pl.cursor();
                            let next_title = next_path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .map(str::to_string);
                            if let Some(next_buf) =
                                decode_and_normalize_vibe_track(&next_path, output_sr, &mut dsp)
                            {
                                pl.next_track();
                                if next_buf.len() > xfade_samples {
                                    let tail_start = samples.len() - xfade_samples;
                                    let mut blended = Vec::with_capacity(xfade_samples);
                                    VibeDspChain::crossfade_overlap(
                                        &samples[tail_start..],
                                        &next_buf[..xfade_samples],
                                        &mut blended,
                                    );
                                    samples.truncate(tail_start);
                                    samples.extend_from_slice(&blended);
                                    next_preloaded = Some((
                                        next_title,
                                        next_idx,
                                        next_buf[xfade_samples..].to_vec(),
                                    ));
                                } else {
                                    next_preloaded = Some((next_title, next_idx, next_buf));
                                }
                            }
                        }
                    }

                    if cursor < samples.len() {
                        let end = (cursor + 1024).min(samples.len());
                        for frame in samples[cursor..end].as_chunks::<2>().0 {
                            if tx.push(*frame).is_err() {
                                break;
                            }
                        }
                        cursor = end;
                        continue;
                    }
                }
                std::thread::sleep(Duration::from_millis(12));
            }
        });
}

pub fn find_companion_audio(path: &Path) -> Option<PathBuf> {
    let (parent, stem) = (path.parent()?, path.file_stem()?.to_str()?);
    fs::read_dir(parent)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            let s = p.file_stem().and_then(|x| x.to_str());
            let ext = p
                .extension()
                .and_then(|x| x.to_str())
                .map(str::to_ascii_lowercase);
            s.is_some_and(|x| x.eq_ignore_ascii_case(stem))
                && matches!(
                    ext.as_deref(),
                    Some("mp3" | "ogg" | "wav" | "flac" | "m4a" | "opus")
                )
        })
}

pub fn resample_stereo(samples: &[f32], src_sr: u32, dst_sr: u32) -> Vec<f32> {
    if src_sr == dst_sr || src_sr == 0 || samples.len() < 4 {
        return samples.to_vec();
    }
    let src_frames = samples.len() / 2;
    let dst_frames = ((src_frames as u64) * u64::from(dst_sr) / u64::from(src_sr)) as usize;
    let ratio = f64::from(src_sr) / f64::from(dst_sr);
    let mut out = Vec::with_capacity(dst_frames * 2);
    for i in 0..dst_frames {
        let pos = (i as f64) * ratio;
        let idx = (pos as usize).min(src_frames.saturating_sub(2));
        let frac = (pos - (idx as f64)) as f32;
        let (i0, i1) = (idx * 2, (idx + 1) * 2);
        out.push(samples[i0] + (samples[i1] - samples[i0]) * frac);
        out.push(samples[i0 + 1] + (samples[i1 + 1] - samples[i0 + 1]) * frac);
    }
    out
}
