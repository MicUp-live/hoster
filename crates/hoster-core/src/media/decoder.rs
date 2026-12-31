use std::fs::File;
use std::io::{Cursor, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

type ChildSlot = Mutex<Option<Child>>;
static ACTIVE_FFMPEG_CHILDREN: OnceLock<Mutex<Vec<Weak<ChildSlot>>>> = OnceLock::new();
static FFMPEG_SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

fn active_children() -> &'static Mutex<Vec<Weak<ChildSlot>>> {
    ACTIVE_FFMPEG_CHILDREN.get_or_init(|| Mutex::new(Vec::new()))
}

fn register_active_child(child: &Arc<ChildSlot>) -> bool {
    let mut list = active_children().lock().unwrap_or_else(|e| e.into_inner());
    if FFMPEG_SHUTTING_DOWN.load(Ordering::Acquire) {
        return false;
    }
    list.retain(|w| w.strong_count() > 0);
    list.push(Arc::downgrade(child));
    true
}

/// Immediately kills and reaps any in-flight `ffmpeg` decode subprocesses.
pub fn kill_active_children() {
    let live: Vec<Arc<ChildSlot>> = {
        let mut list = active_children().lock().unwrap_or_else(|e| e.into_inner());
        let upgraded: Vec<_> = list.iter().filter_map(Weak::upgrade).collect();
        list.retain(|w| w.strong_count() > 0);
        upgraded
    };
    for slot_arc in live {
        let mut slot = slot_arc.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = slot.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Latches decoder shutdown so no new `ffmpeg` subprocesses can spawn, then kills
/// and reaps every active `ffmpeg` child. Called during application exit.
pub fn shutdown_active_children() {
    FFMPEG_SHUTTING_DOWN.store(true, Ordering::Release);
    kill_active_children();
}

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use thiserror::Error;

const FFMPEG_TIMEOUT: Duration = Duration::from_secs(60);
const FFMPEG_MAX_STDERR_BYTES: usize = 16 * 1024;
/// Cap decoded fallback PCM at 30 minutes of 48 kHz stereo (~690 MB) to guard against
/// corrupted infinite streams or runaway pipes.
const FFMPEG_MAX_SAMPLES: usize = 48_000 * 2 * 1_800;

#[derive(Debug, Error)]
pub enum DecodeError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("symphonia decode error: {0}")]
    Symphonia(String),
    #[error("no supported audio track found")]
    NoAudioTrack,
    #[error("ffmpeg fallback failed: {0}")]
    Ffmpeg(String),
}

/// Decoded interleaved stereo (`channels == 2`) `f32` PCM audio.
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

impl DecodedAudio {
    #[must_use]
    pub fn frame_count(&self) -> usize {
        if self.channels == 0 {
            return 0;
        }
        self.samples.len() / usize::from(self.channels)
    }

    #[must_use]
    pub fn duration_ms(&self) -> u64 {
        if self.sample_rate == 0 {
            return 0;
        }
        ((self.frame_count() as u64) * 1_000) / u64::from(self.sample_rate)
    }
}

/// Decodes in-memory audio bytes (e.g. from `.zip` archive) using `symphonia`.
pub fn decode_audio_bytes(
    bytes: Vec<u8>,
    ext_hint: Option<&str>,
) -> Result<DecodedAudio, DecodeError> {
    let cursor = Cursor::new(bytes);
    decode_with_symphonia(Box::new(cursor), ext_hint)
}

/// Decodes an audio/video file from disk using `symphonia`, falling back to `ffmpeg`
/// PCM piping for containers/codecs outside `symphonia` (e.g. MKV/WebM Opus/AC-3).
pub fn decode_audio_file(path: &Path) -> Result<DecodedAudio, DecodeError> {
    let ext_hint = path.extension().and_then(|e| e.to_str());
    let file = File::open(path)?;
    match decode_with_symphonia(Box::new(file), ext_hint) {
        Ok(audio) => Ok(audio),
        Err(sym_err) => decode_with_ffmpeg(path).map_err(|ff_err| {
            DecodeError::Ffmpeg(format!("symphonia: {sym_err}; ffmpeg: {ff_err}"))
        }),
    }
}

fn decode_with_symphonia(
    source: Box<dyn MediaSource>,
    ext_hint: Option<&str>,
) -> Result<DecodedAudio, DecodeError> {
    // Isolate panics in third-party decoders (e.g. Symphonia AAC on truncated/corrupt files).
    match catch_unwind(AssertUnwindSafe(move || {
        decode_with_symphonia_inner(source, ext_hint)
    })) {
        Ok(res) => res,
        Err(payload) => {
            let msg = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("unknown panic");
            Err(DecodeError::Symphonia(format!("decoder panicked: {msg}")))
        }
    }
}

fn decode_with_symphonia_inner(
    source: Box<dyn MediaSource>,
    ext_hint: Option<&str>,
) -> Result<DecodedAudio, DecodeError> {
    let mss = MediaSourceStream::new(source, Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = ext_hint {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| DecodeError::Symphonia(e.to_string()))?;

    let mut format = probed.format;
    let codecs = symphonia::default::get_codecs();
    let (track_id, mut sample_rate, mut decoder) = format
        .tracks()
        .iter()
        .filter(|t| {
            t.codec_params.codec != CODEC_TYPE_NULL
                && (t.codec_params.sample_rate.is_some() || t.codec_params.channels.is_some())
        })
        .find_map(|t| {
            let dec = codecs
                .make(&t.codec_params, &DecoderOptions::default())
                .ok()?;
            Some((t.id, t.codec_params.sample_rate.unwrap_or(44_100), dec))
        })
        .ok_or(DecodeError::NoAudioTrack)?;

    let mut stereo_out: Vec<f32> = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut locked_rate: Option<u32> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(pkt) => pkt,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(err) => return Err(DecodeError::Symphonia(err.to_string())),
        };

        if packet.track_id() != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(buf) => buf,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(err) => return Err(DecodeError::Symphonia(err.to_string())),
        };

        let spec = *decoded.spec();
        if let Some(prev_sr) = locked_rate {
            if spec.rate != prev_sr {
                return Err(DecodeError::Symphonia(format!(
                    "mid-stream sample rate change ({prev_sr} -> {}) not supported",
                    spec.rate
                )));
            }
        } else {
            locked_rate = Some(spec.rate);
            sample_rate = spec.rate;
        }
        let ch_count = spec.channels.count();
        let capacity = decoded.capacity() as u64;

        let buf = sample_buf.get_or_insert_with(|| SampleBuffer::<f32>::new(capacity, spec));
        if buf.capacity() < decoded.frames() * ch_count {
            *buf = SampleBuffer::<f32>::new(capacity, spec);
        }
        buf.copy_interleaved_ref(decoded);
        let interleaved = buf.samples();

        append_as_stereo(interleaved, ch_count, &mut stereo_out);
        if stereo_out.len() > FFMPEG_MAX_SAMPLES {
            return Err(DecodeError::Symphonia(
                "decoded audio exceeds maximum allowed duration".to_string(),
            ));
        }
    }

    if stereo_out.is_empty() {
        return Err(DecodeError::NoAudioTrack);
    }

    Ok(DecodedAudio {
        sample_rate,
        channels: 2,
        samples: stereo_out,
    })
}

#[inline]
fn sanitize_sample(s: f32) -> f32 {
    if s.is_finite() { s } else { 0.0 }
}

fn append_as_stereo(src: &[f32], ch_count: usize, dst: &mut Vec<f32>) {
    match ch_count {
        0 => {}
        1 => {
            dst.reserve(src.len() * 2);
            for &s in src {
                let v = sanitize_sample(s);
                dst.push(v);
                dst.push(v);
            }
        }
        2 => {
            dst.reserve(src.len());
            for &s in src {
                dst.push(sanitize_sample(s));
            }
        }
        n => {
            let frames = src.len() / n;
            dst.reserve(frames * 2);
            for frame in src.chunks_exact(n) {
                let mut l = sanitize_sample(frame[0]);
                let mut r = sanitize_sample(frame[1]);
                if n >= 3 {
                    // Fold center channel evenly into L/R (-3 dB).
                    let c = sanitize_sample(frame[2]) * std::f32::consts::FRAC_1_SQRT_2;
                    l += c;
                    r += c;
                }
                if n >= 6 {
                    // Fold rear/surround L/R at -6 dB (skipping LFE at index 3).
                    l += sanitize_sample(frame[4]) * 0.5;
                    r += sanitize_sample(frame[5]) * 0.5;
                }
                dst.push(l.clamp(-1.0, 1.0));
                dst.push(r.clamp(-1.0, 1.0));
            }
        }
    }
}

/// Ensures a spawned `ffmpeg` child is killed and reaped on early return or timeout,
/// and wakes the timeout watchdog immediately on completion.
struct ChildGuard {
    child: std::sync::Arc<std::sync::Mutex<Option<Child>>>,
    done: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    watchdog: Option<std::thread::JoinHandle<()>>,
}

impl ChildGuard {
    fn signal_done(&self) {
        let mut finished = self.done.0.lock().unwrap_or_else(|e| e.into_inner());
        *finished = true;
        self.done.1.notify_all();
    }

    fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.signal_done();
        let mut slot = self.child.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = slot.take() {
            child.wait()
        } else {
            Err(std::io::Error::other("child already consumed"))
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.signal_done();
        let mut slot = self.child.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = slot.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        drop(slot);
        if let Some(wd) = self.watchdog.take() {
            let _ = wd.join();
        }
    }
}

fn decode_with_ffmpeg(path: &Path) -> Result<DecodedAudio, DecodeError> {
    const TARGET_RATE: u32 = 48_000;
    if FFMPEG_SHUTTING_DOWN.load(Ordering::Acquire) {
        return Err(DecodeError::Ffmpeg("decoder shutting down".to_string()));
    }
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-vn", "-ac", "2", "-ar", "48000", "-f", "f32le", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| DecodeError::Ffmpeg(format!("spawn ffmpeg: {e}")))?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| DecodeError::Ffmpeg("missing ffmpeg stdout pipe".to_string()))?;
    let stderr_pipe = child.stderr.take();
    let child_arc = std::sync::Arc::new(std::sync::Mutex::new(Some(child)));
    if !register_active_child(&child_arc) {
        if let Some(mut c) = child_arc.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        return Err(DecodeError::Ffmpeg("decoder shutting down".to_string()));
    }
    let done_pair = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let timed_out = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let wd_child = std::sync::Arc::clone(&child_arc);
    let wd_done = std::sync::Arc::clone(&done_pair);
    let wd_timed_out = std::sync::Arc::clone(&timed_out);
    let watchdog = std::thread::spawn(move || {
        let (lock, cvar) = &*wd_done;
        let finished = lock.lock().unwrap_or_else(|e| e.into_inner());
        let (finished, _) = cvar
            .wait_timeout_while(finished, FFMPEG_TIMEOUT, |done| !*done)
            .unwrap_or_else(|e| e.into_inner());
        if !*finished {
            wd_timed_out.store(true, std::sync::atomic::Ordering::Release);
            if let Some(child) = wd_child.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                let _ = child.kill();
            }
        }
    });
    let mut guard = ChildGuard {
        child: std::sync::Arc::clone(&child_arc),
        done: std::sync::Arc::clone(&done_pair),
        watchdog: Some(watchdog),
    };

    // Drain stderr concurrently so ffmpeg never deadlocks on a full pipe buffer.
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stderr_pipe {
            let _ = pipe
                .take(FFMPEG_MAX_STDERR_BYTES as u64)
                .read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).trim().to_string()
    });

    let started = Instant::now();
    let mut samples = Vec::new();
    let mut chunk = [0u8; 65_536];
    let mut carry = [0u8; 8];
    let mut carry_len = 0usize;

    loop {
        if started.elapsed() > FFMPEG_TIMEOUT {
            return Err(DecodeError::Ffmpeg("ffmpeg decode timed out".to_string()));
        }
        let n = stdout
            .read(&mut chunk)
            .map_err(|e| DecodeError::Ffmpeg(format!("read ffmpeg stdout: {e}")))?;
        if n == 0 {
            break;
        }
        let mut slice = &chunk[..n];
        if carry_len > 0 {
            let need = (8 - carry_len).min(slice.len());
            carry[carry_len..carry_len + need].copy_from_slice(&slice[..need]);
            carry_len += need;
            slice = &slice[need..];
            if carry_len == 8 {
                let l = f32::from_le_bytes([carry[0], carry[1], carry[2], carry[3]]);
                let r = f32::from_le_bytes([carry[4], carry[5], carry[6], carry[7]]);
                samples.push(sanitize_sample(l));
                samples.push(sanitize_sample(r));
                carry_len = 0;
            }
        }
        let (frames, rem) = slice.as_chunks::<8>();
        samples.reserve(frames.len() * 2);
        for frame in frames {
            let l = f32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]);
            let r = f32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]);
            samples.push(sanitize_sample(l));
            samples.push(sanitize_sample(r));
        }
        if !rem.is_empty() {
            carry[..rem.len()].copy_from_slice(rem);
            carry_len = rem.len();
        }
        if samples.len() > FFMPEG_MAX_SAMPLES {
            return Err(DecodeError::Ffmpeg(
                "ffmpeg output exceeded maximum supported track length".to_string(),
            ));
        }
    }

    if timed_out.load(std::sync::atomic::Ordering::Acquire) {
        return Err(DecodeError::Ffmpeg("ffmpeg decode timed out".to_string()));
    }
    let status = guard
        .wait()
        .map_err(|e| DecodeError::Ffmpeg(format!("wait ffmpeg: {e}")))?;
    let stderr_text = stderr_handle.join().unwrap_or_default();
    if !status.success() {
        return Err(DecodeError::Ffmpeg(stderr_text));
    }
    if samples.is_empty() {
        return Err(DecodeError::NoAudioTrack);
    }

    Ok(DecodedAudio {
        sample_rate: TARGET_RATE,
        channels: 2,
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kill_active_children_terminates_and_reaps_tracked_subprocesses() {
        #[cfg(unix)]
        let mut cmd = {
            let mut c = Command::new("sleep");
            c.arg("30");
            c
        };
        #[cfg(windows)]
        let mut cmd = {
            let mut c = Command::new("cmd");
            c.args(["/C", "ping -n 30 127.0.0.1 >nul"]);
            c
        };
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn dummy child");
        let slot = Arc::new(Mutex::new(Some(child)));
        assert!(register_active_child(&slot));

        kill_active_children();

        assert!(
            slot.lock().unwrap().is_none(),
            "kill_active_children should take, kill, and reap the tracked child"
        );
    }
}
