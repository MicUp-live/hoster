use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub name: String,
    pub max_channels: u16,
    pub is_default: bool,
}

/// Lists available OS audio output devices (supports stereo and 4+ channel USB mixers).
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
            .default_output_config()
            .map(|c| c.channels())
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
    /// Opens an audio output stream on the named device (or system default) and returns
    /// `(AudioOutputStream, MixerHandles)`.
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

        let default_cfg = device
            .default_output_config()
            .map_err(|e| AudioOutputError::Device(e.to_string()))?;
        let sample_rate = default_cfg.sample_rate().0;
        let channels = default_cfg.channels();
        cfg.sample_rate = sample_rate;
        if channels < 4 {
            cfg.routing = OutputRouting::UnifiedStereo;
        }

        // Pre-allocate ~250ms ring buffers per bus before entering the RT audio callback.
        let ring_frames = (sample_rate as usize / 4).max(4096);
        let (mut mixer, handles) = RealtimeMixer::create(cfg, ring_frames);

        let stream_config: cpal::StreamConfig = default_cfg.into();
        let ch_usize = usize::from(channels);

        let stream = device
            .build_output_stream(
                &stream_config,
                move |data: &mut [f32], _| {
                    // Strictly real-time & lock-free: zero allocs, zero mutexes, zero I/O (HC01).
                    mixer.render(data, ch_usize);
                },
                |_err| {
                    // Never panic or allocate on the RT error callback.
                },
                None,
            )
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
