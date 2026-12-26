use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use hoster_core::audio::dsp::VibeDspChain;
use hoster_core::audio::vibe::VibePlaylist;
use hoster_core::media::decoder::decode_audio_file;
use rtrb::Producer;

pub enum VibeWorkerMsg {
    LoadFolder(PathBuf),
    SetPlaying(bool),
    Skip,
}

pub fn spawn_vibe_worker(
    output_sr: u32,
    mut vibe_tx: Option<Producer<[f32; 2]>>,
    rx: mpsc::Receiver<VibeWorkerMsg>,
    vibe_now_playing: Arc<Mutex<Option<String>>>,
) {
    let _ = std::thread::Builder::new()
        .name("vibe-dsp-worker".to_string())
        .spawn(move || {
            let mut playlist: Option<VibePlaylist> = None;
            let mut playing = true;
            let mut samples: Vec<f32> = Vec::new();
            let mut cursor = 0usize;
            let mut dsp = VibeDspChain::new(output_sr, -14.0, -14.0);

            loop {
                while let Ok(msg) = rx.try_recv() {
                    match msg {
                        VibeWorkerMsg::LoadFolder(folder) => {
                            playlist = Some(VibePlaylist::from_folder(&folder, true, 42));
                            samples.clear();
                            cursor = 0;
                        }
                        VibeWorkerMsg::SetPlaying(p) => playing = p,
                        VibeWorkerMsg::Skip => {
                            if let Some(pl) = playlist.as_mut() {
                                pl.next_track();
                            }
                            samples.clear();
                            cursor = 0;
                        }
                    }
                }

                if playing
                    && let Some(tx) = vibe_tx.as_mut()
                    && tx.slots() >= 1024
                {
                    if cursor >= samples.len()
                        && let Some(pl) = playlist.as_mut()
                        && let Some(path) = pl.current_track().map(Path::to_path_buf)
                    {
                        let title = path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .map(str::to_string);
                        *vibe_now_playing.lock().unwrap_or_else(|e| e.into_inner()) = title;
                        if let Ok(decoded) = decode_audio_file(&path) {
                            let mut rs =
                                resample_stereo(&decoded.samples, decoded.sample_rate, output_sr);
                            dsp.process_in_place(&mut rs);
                            samples = rs;
                            cursor = 0;
                        }
                        pl.next_track();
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
