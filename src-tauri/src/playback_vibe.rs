use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use hoster_core::audio::dsp::VibeDspChain;
use hoster_core::audio::mixer::MixerCommand;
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
    Shutdown,
}

struct PreloadedVibeTrack {
    generation: u64,
    title: Option<String>,
    track_cursor: usize,
    samples: Vec<f32>,
}

fn push_vibe_active(cmd_tx: &Arc<Mutex<Option<Producer<MixerCommand>>>>, active: bool) {
    if let Ok(mut guard) = cmd_tx.lock()
        && let Some(tx) = guard.as_mut()
    {
        let _ = tx.push(MixerCommand::SetVibeActive(active));
    }
}

fn os_entropy_seed() -> u64 {
    let seed = RandomState::new().hash_one(SystemTime::now());
    seed.max(1)
}

fn decode_and_normalize_vibe_track(path: &Path, output_sr: u32) -> Option<Vec<f32>> {
    let decoded = decode_audio_file(path).ok()?;
    let track_lufs = analyze_pcm(&decoded, &AnalysisConfig::default())
        .map(|a| a.integrated_lufs)
        .unwrap_or(-14.0);
    let mut dsp = VibeDspChain::new(output_sr, -14.0, track_lufs);
    let mut rs = resample_stereo(&decoded.samples, decoded.sample_rate, output_sr);
    dsp.process_in_place(&mut rs);
    Some(rs)
}

fn spawn_vibe_preload(
    generation: u64,
    path: PathBuf,
    track_cursor: usize,
    output_sr: u32,
) -> mpsc::Receiver<Option<PreloadedVibeTrack>> {
    let (tx, rx) = mpsc::sync_channel(1);
    let title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_string);
    let _ = std::thread::Builder::new()
        .name("vibe-preload".to_string())
        .spawn(move || {
            let res = decode_and_normalize_vibe_track(&path, output_sr).map(|samples| {
                PreloadedVibeTrack {
                    generation,
                    title,
                    track_cursor,
                    samples,
                }
            });
            let _ = tx.send(res);
        });
    rx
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
    cmd_tx: Arc<Mutex<Option<Producer<MixerCommand>>>>,
    mut vibe_tx: Option<Producer<[f32; 2]>>,
    rx: mpsc::Receiver<VibeWorkerMsg>,
    vibe_now_playing: Arc<Mutex<Option<String>>>,
) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("vibe-dsp-worker".to_string())
        .spawn(move || {
            let mut output_sr = initial_sr.max(8_000);
            let mut playlist: Option<VibePlaylist> = None;
            let mut folder_path: Option<PathBuf> = None;
            let mut playing = true;
            let mut samples: Vec<f32> = Vec::new();
            let mut cursor = 0usize;
            let mut next_preloaded: Option<(Option<String>, usize, Vec<f32>)> = None;
            let mut preload_rx: Option<mpsc::Receiver<Option<PreloadedVibeTrack>>> = None;
            let mut preload_gen: u64 = 0;
            let mut failed_streak: usize = 0;
            let mut last_vibe_active = false;

            push_vibe_active(&cmd_tx, false);

            loop {
                let mut shutdown = false;
                while let Ok(msg) = rx.try_recv() {
                    match msg {
                        VibeWorkerMsg::LoadFolder {
                            folder,
                            shuffle,
                            cursor: saved_cursor,
                        } => {
                            let mut pl =
                                VibePlaylist::from_folder(&folder, shuffle, os_entropy_seed());
                            pl.set_cursor(saved_cursor);
                            folder_path = Some(folder);
                            playlist = Some(pl);
                            samples.clear();
                            cursor = 0;
                            next_preloaded = None;
                            preload_rx = None;
                            preload_gen = preload_gen.wrapping_add(1);
                            failed_streak = 0;
                        }
                        VibeWorkerMsg::SetPlaying(p) => playing = p,
                        VibeWorkerMsg::SetShuffle(s) => {
                            if let Some(pl) = playlist.as_mut() {
                                pl.set_shuffle(s);
                                next_preloaded = None;
                                preload_rx = None;
                                preload_gen = preload_gen.wrapping_add(1);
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
                            preload_rx = None;
                            preload_gen = preload_gen.wrapping_add(1);
                            failed_streak = 0;
                        }
                        VibeWorkerMsg::RebindTx(new_tx, new_sr) => {
                            vibe_tx = new_tx;
                            last_vibe_active = !last_vibe_active;
                            if new_sr > 0 && new_sr != output_sr {
                                output_sr = new_sr;
                                samples.clear();
                                cursor = 0;
                                next_preloaded = None;
                                preload_rx = None;
                                preload_gen = preload_gen.wrapping_add(1);
                            }
                        }
                        VibeWorkerMsg::Shutdown => {
                            shutdown = true;
                            break;
                        }
                    }
                }
                if shutdown {
                    push_vibe_active(&cmd_tx, false);
                    break;
                }

                // Poll any in-flight background preload without blocking the audio feeder.
                if let Some(rx_pre) = preload_rx.as_ref() {
                    match rx_pre.try_recv() {
                        Ok(Some(pre)) if pre.generation == preload_gen => {
                            preload_rx = None;
                            let xfade_samples = (output_sr as usize) * 2 * 2;
                            if samples.len().saturating_sub(cursor) > xfade_samples * 2
                                && pre.samples.len() > xfade_samples
                            {
                                let tail_start = samples.len() - xfade_samples;
                                let mut blended = Vec::with_capacity(xfade_samples);
                                VibeDspChain::crossfade_overlap(
                                    &samples[tail_start..],
                                    &pre.samples[..xfade_samples],
                                    &mut blended,
                                );
                                samples.truncate(tail_start);
                                samples.extend_from_slice(&blended);
                                next_preloaded = Some((
                                    pre.title,
                                    pre.track_cursor,
                                    pre.samples[xfade_samples..].to_vec(),
                                ));
                            } else {
                                next_preloaded = Some((pre.title, pre.track_cursor, pre.samples));
                            }
                        }
                        Ok(_) | Err(mpsc::TryRecvError::Disconnected) => {
                            preload_rx = None;
                        }
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                }

                let has_audio =
                    cursor < samples.len() || playlist.as_ref().is_some_and(|pl| !pl.is_empty());
                let vibe_active = playing && has_audio && vibe_tx.is_some();
                if vibe_active != last_vibe_active {
                    last_vibe_active = vibe_active;
                    push_vibe_active(&cmd_tx, vibe_active);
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
                            if let Some(buf) = decode_and_normalize_vibe_track(&path, output_sr) {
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

                        // Kick off next-track decode on a background thread so the feeder
                        // never stalls during intermission playback.
                        let xfade_samples = (output_sr as usize) * 2 * 2;
                        if samples.len() > xfade_samples * 3
                            && next_preloaded.is_none()
                            && preload_rx.is_none()
                            && let Some(pl) = playlist.as_mut()
                            && let Some(next_path) = pl.current_track().map(Path::to_path_buf)
                        {
                            let next_idx = pl.cursor();
                            pl.next_track();
                            preload_rx = Some(spawn_vibe_preload(
                                preload_gen,
                                next_path,
                                next_idx,
                                output_sr,
                            ));
                        }
                    }

                    if cursor < samples.len() {
                        let end = (cursor + 1024).min(samples.len());
                        let mut pushed = false;
                        for frame in samples[cursor..end].as_chunks::<2>().0 {
                            if tx.push(*frame).is_ok() {
                                cursor += 2;
                                pushed = true;
                            } else {
                                break;
                            }
                        }
                        if pushed {
                            continue;
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(12));
            }
        })
        .ok()
}

pub fn find_companion_audio(path: &Path) -> Option<PathBuf> {
    let (parent, stem) = (path.parent()?, path.file_stem()?.to_str()?);
    let mut matches: Vec<(u8, PathBuf)> = fs::read_dir(parent)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter_map(|p| {
            let s = p.file_stem().and_then(|x| x.to_str())?;
            if !s.eq_ignore_ascii_case(stem) {
                return None;
            }
            let ext = p.extension().and_then(|x| x.to_str())?.to_ascii_lowercase();
            let prio = match ext.as_str() {
                "flac" => 0,
                "wav" => 1,
                "m4a" => 2,
                "mp3" => 3,
                "ogg" => 4,
                "opus" => 5,
                _ => return None,
            };
            Some((prio, p))
        })
        .collect();
    matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    matches.into_iter().next().map(|(_, p)| p)
}

/// Anti-aliased windowed-sinc (Lanczos-4) stereo resampler with automatic low-pass
/// cutoff scaling when downsampling.
pub fn resample_stereo(samples: &[f32], src_sr: u32, dst_sr: u32) -> Vec<f32> {
    if src_sr == dst_sr || src_sr == 0 || dst_sr == 0 || samples.len() < 4 {
        return samples.to_vec();
    }
    const LOBES: isize = 4;
    let src_frames = samples.len() / 2;
    let dst_frames = ((src_frames as u64) * u64::from(dst_sr) / u64::from(src_sr)) as usize;
    let ratio = f64::from(src_sr) / f64::from(dst_sr);
    let cutoff = (f64::from(dst_sr) / f64::from(src_sr)).min(1.0);
    let support = ((LOBES as f64) / cutoff).ceil() as isize;
    let mut out = Vec::with_capacity(dst_frames * 2);

    for i in 0..dst_frames {
        let pos = (i as f64) * ratio;
        let center = pos.floor() as isize;
        let mut acc_l = 0.0_f64;
        let mut acc_r = 0.0_f64;
        let mut weight_sum = 0.0_f64;

        let start = (center - support + 1).max(0);
        let end = (center + support).min((src_frames - 1) as isize);
        for k in start..=end {
            let dx = pos - (k as f64);
            let x = dx * cutoff;
            let w = lanczos_kernel(x, LOBES as f64) * cutoff;
            let idx = (k as usize) * 2;
            acc_l += f64::from(samples[idx]) * w;
            acc_r += f64::from(samples[idx + 1]) * w;
            weight_sum += w;
        }
        if weight_sum.abs() > 1e-9 {
            out.push((acc_l / weight_sum) as f32);
            out.push((acc_r / weight_sum) as f32);
        } else {
            out.push(0.0);
            out.push(0.0);
        }
    }
    out
}

#[inline]
fn lanczos_kernel(x: f64, a: f64) -> f64 {
    let ax = x.abs();
    if ax < 1e-9 {
        return 1.0;
    }
    if ax >= a {
        return 0.0;
    }
    let pi_x = std::f64::consts::PI * ax;
    let pi_x_a = pi_x / a;
    (pi_x.sin() / pi_x) * (pi_x_a.sin() / pi_x_a)
}
