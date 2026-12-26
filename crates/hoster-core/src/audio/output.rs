use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cpal::SampleFormat;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rtrb::{Producer, RingBuffer};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::audio::mixer::{MixerConfig, MixerHandles, OutputRouting, RealtimeMixer};

#[derive(Debug, Error)]
pub enum AudioOutputError {
    #[error("no default audio output device available")]
    NoDefaultDevice,
    #[error("audio device error: {0}")]
    Device(String),
    #[error("audio stream error: {0}")]
    Stream(String),
    #[error("unsupported device sample format: {0:?}")]
    UnsupportedFormat(SampleFormat),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub name: String,
    pub max_channels: u16,
    pub is_default: bool,
}

/// Lists available OS audio output devices, inspecting `supported_output_configs`
/// so 4+ channel USB mixers are detected even when the OS defaults to 2 channels.
pub fn list_output_devices() -> Result<Vec<AudioDeviceInfo>, AudioOutputError> {
    let host = cpal::default_host();
    let default_name = host.default_output_device().and_then(|d| d.name().ok());

    let devices = host
        .output_devices()
        .map_err(|e| AudioOutputError::Device(e.to_string()))?;

    let mut out = Vec::new();
    for dev in devices {
        let Ok(name) = dev.name() else { continue };
        let max_channels = dev
            .supported_output_configs()
            .ok()
            .and_then(|cfgs| cfgs.map(|c| c.channels()).max())
            .or_else(|| dev.default_output_config().ok().map(|c| c.channels()))
            .unwrap_or(2);
        let is_default = default_name.as_deref() == Some(name.as_str());
        out.push(AudioDeviceInfo {
            name,
            max_channels,
            is_default,
        });
    }
    Ok(out)
}

/// Live `cpal` audio output stream hosting `RealtimeMixer` on the OS real-time thread.
pub struct AudioOutputStream {
    _stream: cpal::Stream,
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioOutputStream {
    /// Opens an audio output stream on the named device (or system default), honoring
    /// 4-channel split routing when supported and adapting to `F32`/`I16`/`U16` formats
    /// with zero RT heap allocations.
    pub fn start(
        device_name: Option<&str>,
        mut cfg: MixerConfig,
    ) -> Result<(Self, MixerHandles), AudioOutputError> {
        let host = cpal::default_host();
        let device = if let Some(target) = device_name {
            host.output_devices()
                .map_err(|e| AudioOutputError::Device(e.to_string()))?
                .find(|d| d.name().ok().as_deref() == Some(target))
                .ok_or_else(|| AudioOutputError::Device(format!("device not found: {target}")))?
        } else {
            host.default_output_device()
                .ok_or(AudioOutputError::NoDefaultDevice)?
        };

        let chosen_cfg = select_output_config(&device, cfg.routing)?;
        let sample_format = chosen_cfg.sample_format();
        let sample_rate = chosen_cfg.sample_rate().0;
        let channels = chosen_cfg.channels();
        cfg.sample_rate = sample_rate;
        if channels < 4 {
            cfg.routing = OutputRouting::UnifiedStereo;
        }

        // Pre-allocate ~250ms ring buffers before entering the RT audio callback.
        let ring_frames = (sample_rate as usize / 4).max(4096);
        let (mut mixer, handles) = RealtimeMixer::create(cfg, ring_frames);

        let stream_config: cpal::StreamConfig = chosen_cfg.into();
        let ch_usize = usize::from(channels);

        let stream = match sample_format {
            SampleFormat::F32 => device.build_output_stream(
                &stream_config,
                move |data: &mut [f32], _| {
                    mixer.render(data, ch_usize);
                },
                |_| {},
                None,
            ),
            SampleFormat::I16 => {
                // Pre-allocated scratch buffer avoids any allocation inside the RT callback.
                let mut scratch = vec![0.0_f32; 8192 * ch_usize];
                device.build_output_stream(
                    &stream_config,
                    move |data: &mut [i16], _| {
                        for chunk in data.chunks_mut(scratch.len()) {
                            let buf = &mut scratch[..chunk.len()];
                            mixer.render(buf, ch_usize);
                            for (dst, &src) in chunk.iter_mut().zip(buf.iter()) {
                                *dst = (src.clamp(-1.0, 1.0) * 32767.0) as i16;
                            }
                        }
                    },
                    |_| {},
                    None,
                )
            }
            SampleFormat::U16 => {
                let mut scratch = vec![0.0_f32; 8192 * ch_usize];
                device.build_output_stream(
                    &stream_config,
                    move |data: &mut [u16], _| {
                        for chunk in data.chunks_mut(scratch.len()) {
                            let buf = &mut scratch[..chunk.len()];
                            mixer.render(buf, ch_usize);
                            for (dst, &src) in chunk.iter_mut().zip(buf.iter()) {
                                *dst = ((src.clamp(-1.0, 1.0) * 0.5 + 0.5) * 65535.0) as u16;
                            }
                        }
                    },
                    |_| {},
                    None,
                )
            }
            other => return Err(AudioOutputError::UnsupportedFormat(other)),
        }
        .map_err(|e| AudioOutputError::Stream(e.to_string()))?;

        stream
            .play()
            .map_err(|e| AudioOutputError::Stream(e.to_string()))?;

        Ok((
            Self {
                _stream: stream,
                sample_rate,
                channels,
            },
            handles,
        ))
    }
}

fn select_output_config(
    device: &cpal::Device,
    routing: OutputRouting,
) -> Result<cpal::SupportedStreamConfig, AudioOutputError> {
    if routing == OutputRouting::SplitFourChannel
        && let Ok(cfgs) = device.supported_output_configs()
    {
        for range in cfgs {
            if range.channels() >= 4
                && matches!(
                    range.sample_format(),
                    SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16
                )
            {
                return Ok(range.with_max_sample_rate());
            }
        }
    }
    device
        .default_output_config()
        .map_err(|e| AudioOutputError::Device(e.to_string()))
}

/// Dedicated lock-free stereo output stream for independent Preview (PFL) headphone cueing.
/// Zero heap allocations and zero locks inside the `cpal` real-time callback (HC01).
pub struct PreviewOutputStream {
    _stream: cpal::Stream,
    pub sample_rate: u32,
    muted: Arc<AtomicBool>,
    flush: Arc<AtomicBool>,
}

impl PreviewOutputStream {
    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Release);
    }

    pub fn request_flush(&self) {
        self.flush.store(true, Ordering::Release);
    }

    pub fn start(device_name: &str) -> Result<(Self, Producer<[f32; 2]>), AudioOutputError> {
        let host = cpal::default_host();
        let device = host
            .output_devices()
            .map_err(|e| AudioOutputError::Device(e.to_string()))?
            .find(|d| d.name().ok().as_deref() == Some(device_name))
            .ok_or_else(|| {
                AudioOutputError::Device(format!("preview audio device not found: {device_name}"))
            })?;

        let chosen_cfg = device
            .default_output_config()
            .map_err(|e| AudioOutputError::Device(e.to_string()))?;
        let sample_format = chosen_cfg.sample_format();
        let sample_rate = chosen_cfg.sample_rate().0;
        let ch_usize = usize::from(chosen_cfg.channels()).max(1);
        let ring_frames = (sample_rate as usize / 4).max(4096);
        let (tx, mut rx) = RingBuffer::<[f32; 2]>::new(ring_frames);
        let muted = Arc::new(AtomicBool::new(true));
        let flush = Arc::new(AtomicBool::new(false));
        let cb_muted = Arc::clone(&muted);
        let cb_flush = Arc::clone(&flush);

        let stream_config: cpal::StreamConfig = chosen_cfg.into();
        let render_stereo = move |out: &mut [f32]| {
            if cb_flush.swap(false, Ordering::AcqRel) {
                while rx.pop().is_ok() {}
            }
            let is_muted = cb_muted.load(Ordering::Acquire);
            let frames = out.len() / ch_usize;
            for f in 0..frames {
                let [l, r] = if is_muted {
                    [0.0, 0.0]
                } else {
                    rx.pop().unwrap_or([0.0, 0.0])
                };
                let base = f * ch_usize;
                if ch_usize == 1 {
                    out[base] = 0.5 * (l + r);
                } else {
                    out[base] = l;
                    out[base + 1] = r;
                    for extra in 2..ch_usize {
                        out[base + extra] = 0.0;
                    }
                }
            }
        };

        let stream = match sample_format {
            SampleFormat::F32 => {
                let mut cb = render_stereo;
                device.build_output_stream(
                    &stream_config,
                    move |d: &mut [f32], _| cb(d),
                    |_| {},
                    None,
                )
            }
            SampleFormat::I16 => {
                let mut cb = render_stereo;
                let mut scratch = vec![0.0_f32; 8192 * ch_usize];
                device.build_output_stream(
                    &stream_config,
                    move |data: &mut [i16], _| {
                        for chunk in data.chunks_mut(scratch.len()) {
                            let buf = &mut scratch[..chunk.len()];
                            cb(buf);
                            for (dst, &src) in chunk.iter_mut().zip(buf.iter()) {
                                *dst = (src.clamp(-1.0, 1.0) * 32767.0) as i16;
                            }
                        }
                    },
                    |_| {},
                    None,
                )
            }
            SampleFormat::U16 => {
                let mut cb = render_stereo;
                let mut scratch = vec![0.0_f32; 8192 * ch_usize];
                device.build_output_stream(
                    &stream_config,
                    move |data: &mut [u16], _| {
                        for chunk in data.chunks_mut(scratch.len()) {
                            let buf = &mut scratch[..chunk.len()];
                            cb(buf);
                            for (dst, &src) in chunk.iter_mut().zip(buf.iter()) {
                                *dst = ((src.clamp(-1.0, 1.0) * 0.5 + 0.5) * 65535.0) as u16;
                            }
                        }
                    },
                    |_| {},
                    None,
                )
            }
            other => return Err(AudioOutputError::UnsupportedFormat(other)),
        }
        .map_err(|e| AudioOutputError::Stream(e.to_string()))?;

        stream
            .play()
            .map_err(|e| AudioOutputError::Stream(e.to_string()))?;

        Ok((
            Self {
                _stream: stream,
                sample_rate,
                muted,
                flush,
            },
            tx,
        ))
    }
}
