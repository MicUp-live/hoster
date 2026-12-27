use std::fs::File;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::Command;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use thiserror::Error;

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
        sample_rate = spec.rate;
        let ch_count = spec.channels.count();
        let capacity = decoded.capacity() as u64;

        let buf = sample_buf.get_or_insert_with(|| SampleBuffer::<f32>::new(capacity, spec));
        if buf.capacity() < decoded.frames() * ch_count {
            *buf = SampleBuffer::<f32>::new(capacity, spec);
        }
        buf.copy_interleaved_ref(decoded);
        let interleaved = buf.samples();

        append_as_stereo(interleaved, ch_count, &mut stereo_out);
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

fn append_as_stereo(src: &[f32], ch_count: usize, dst: &mut Vec<f32>) {
    match ch_count {
        0 => {}
        1 => {
            dst.reserve(src.len() * 2);
            for &s in src {
                dst.push(s);
                dst.push(s);
            }
        }
        2 => {
            dst.extend_from_slice(src);
        }
        n => {
            let frames = src.len() / n;
            dst.reserve(frames * 2);
            for frame in src.chunks_exact(n) {
                let mut l = frame[0];
                let mut r = frame[1];
                if n >= 3 {
                    // Fold center channel evenly into L/R (-3 dB).
                    let c = frame[2] * std::f32::consts::FRAC_1_SQRT_2;
                    l += c;
                    r += c;
                }
                if n >= 6 {
                    // Fold rear/surround L/R at -6 dB (skipping LFE at index 3).
                    l += frame[4] * 0.5;
                    r += frame[5] * 0.5;
                }
                dst.push(l.clamp(-1.0, 1.0));
                dst.push(r.clamp(-1.0, 1.0));
            }
        }
    }
}

fn decode_with_ffmpeg(path: &Path) -> Result<DecodedAudio, DecodeError> {
    const TARGET_RATE: u32 = 48_000;
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-vn", "-ac", "2", "-ar", "48000", "-f", "f32le", "pipe:1"])
        .output()
        .map_err(|e| DecodeError::Ffmpeg(format!("spawn ffmpeg: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(DecodeError::Ffmpeg(stderr.trim().to_string()));
    }

    // Chunk by 8 bytes (stereo f32 frame pair) so samples.len() is always even.
    let (frames, _) = output.stdout.as_chunks::<8>();
    let mut samples = Vec::with_capacity(frames.len() * 2);
    for frame in frames {
        samples.push(f32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]));
        samples.push(f32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]));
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
