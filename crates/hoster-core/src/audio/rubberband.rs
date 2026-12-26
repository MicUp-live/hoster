use std::ffi::{c_double, c_float, c_int, c_uint, c_void};

use thiserror::Error;

const RB_OPTION_PROCESS_REALTIME: c_int = 0x0000_0001;
const RB_OPTION_PITCH_HIGH_CONSISTENCY: c_int = 0x0400_0000;
const RB_OPTION_CHANNELS_TOGETHER: c_int = 0x1000_0000;
const RB_OPTION_ENGINE_FINER: c_int = 0x2000_0000;

const MAX_BLOCK_FRAMES: usize = 4096;

#[repr(C)]
struct RubberBandState {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn rubberband_new(
        sample_rate: c_uint,
        channels: c_uint,
        options: c_int,
        initial_time_ratio: c_double,
        initial_pitch_scale: c_double,
    ) -> *mut RubberBandState;
    fn rubberband_delete(state: *mut RubberBandState);
    fn rubberband_reset(state: *mut RubberBandState);
    fn rubberband_get_engine_version(state: *const RubberBandState) -> c_int;
    fn rubberband_set_time_ratio(state: *mut RubberBandState, ratio: c_double);
    fn rubberband_set_pitch_scale(state: *mut RubberBandState, scale: c_double);
    fn rubberband_set_max_process_size(state: *mut RubberBandState, samples: c_uint);
    fn rubberband_process(
        state: *mut RubberBandState,
        input: *const *const c_float,
        samples: c_uint,
        is_final: c_int,
    );
    fn rubberband_available(state: *const RubberBandState) -> c_int;
    fn rubberband_retrieve(
        state: *const RubberBandState,
        output: *const *mut c_float,
        samples: c_uint,
    ) -> c_uint;
    fn rubberband_get_start_delay(state: *const RubberBandState) -> c_uint;
    fn rubberband_get_latency(state: *const RubberBandState) -> c_uint;
}

#[derive(Debug, Error)]
pub enum RubberBandError {
    #[error("librubberband failed to allocate R3 stretcher (sample_rate={0})")]
    InitFailed(u32),
}

/// Safe wrapper around `librubberband` R3 Finer real-time stereo pitch/time stretcher.
/// Runs strictly on the non-RT Stage producer thread (never on the `cpal` callback thread).
pub struct RubberBandR3 {
    state: *mut RubberBandState,
    in_l: Vec<f32>,
    in_r: Vec<f32>,
    out_l: Vec<f32>,
    out_r: Vec<f32>,
    semitones: i8,
    tempo_ratio: f64,
}

// SAFETY: `RubberBandState` is exclusively owned by a single `RubberBandR3` instance
// and never shared concurrently across threads.
unsafe impl Send for RubberBandR3 {}

impl RubberBandR3 {
    pub fn new(sample_rate: u32) -> Result<Self, RubberBandError> {
        if sample_rate == 0 {
            return Err(RubberBandError::InitFailed(sample_rate));
        }
        let options = RB_OPTION_PROCESS_REALTIME
            | RB_OPTION_ENGINE_FINER
            | RB_OPTION_PITCH_HIGH_CONSISTENCY
            | RB_OPTION_CHANNELS_TOGETHER;

        // SAFETY: Validated non-zero sample_rate, stereo channels=2, finite initial ratios.
        let state = unsafe { rubberband_new(sample_rate, 2, options, 1.0, 1.0) };
        if state.is_null() {
            return Err(RubberBandError::InitFailed(sample_rate));
        }
        // SAFETY: `state` is non-null and uniquely owned.
        unsafe {
            rubberband_set_max_process_size(state, MAX_BLOCK_FRAMES as c_uint);
        }

        Ok(Self {
            state,
            in_l: Vec::with_capacity(MAX_BLOCK_FRAMES),
            in_r: Vec::with_capacity(MAX_BLOCK_FRAMES),
            out_l: vec![0.0; MAX_BLOCK_FRAMES],
            out_r: vec![0.0; MAX_BLOCK_FRAMES],
            semitones: 0,
            tempo_ratio: 1.0,
        })
    }

    #[must_use]
    pub fn engine_version(&self) -> i32 {
        // SAFETY: `self.state` is valid for the lifetime of `self`.
        unsafe { rubberband_get_engine_version(self.state) }
    }

    #[must_use]
    pub fn start_delay_frames(&self) -> usize {
        // SAFETY: `self.state` is valid for the lifetime of `self`.
        unsafe { rubberband_get_start_delay(self.state) as usize }
    }

    #[must_use]
    pub fn latency_frames(&self) -> usize {
        // SAFETY: `self.state` is valid for the lifetime of `self`.
        unsafe { rubberband_get_latency(self.state) as usize }
    }

    pub fn set_semitones(&mut self, semitones: i8) {
        let clamped = semitones.clamp(-6, 6);
        self.semitones = clamped;
        let scale = 2.0_f64.powf(f64::from(clamped) / 12.0);
        // SAFETY: `self.state` is valid and `scale > 0`.
        unsafe {
            rubberband_set_pitch_scale(self.state, scale);
        }
    }

    pub fn set_tempo_ratio(&mut self, tempo_ratio: f64) {
        if !tempo_ratio.is_finite() {
            return;
        }
        let clamped = tempo_ratio.clamp(0.80, 1.20);
        self.tempo_ratio = clamped;
        let time_ratio = 1.0 / clamped;
        // SAFETY: `self.state` is valid and `time_ratio > 0`.
        unsafe {
            rubberband_set_time_ratio(self.state, time_ratio);
        }
    }

    pub fn reset(&mut self) {
        // SAFETY: `self.state` is valid.
        unsafe {
            rubberband_reset(self.state);
        }
    }

    #[must_use]
    pub fn semitones(&self) -> i8 {
        self.semitones
    }

    #[must_use]
    pub fn tempo_ratio(&self) -> f64 {
        self.tempo_ratio
    }

    /// Processes interleaved stereo frames through Rubber Band R3, appending all
    /// available stretched/pitch-shifted stereo frames into `stereo_out`.
    pub fn process_interleaved(
        &mut self,
        stereo_in: &[f32],
        is_final: bool,
        stereo_out: &mut Vec<f32>,
    ) {
        let total_frames = stereo_in.len() / 2;
        if total_frames == 0 && !is_final {
            return;
        }

        let mut offset = 0usize;
        loop {
            let chunk_frames = (total_frames - offset).min(MAX_BLOCK_FRAMES);
            let chunk_final = is_final && (offset + chunk_frames >= total_frames);

            self.in_l.clear();
            self.in_r.clear();
            for frame in 0..chunk_frames {
                let idx = (offset + frame) * 2;
                self.in_l.push(stereo_in[idx]);
                self.in_r.push(stereo_in[idx + 1]);
            }

            let in_ptrs: [*const c_float; 2] = [self.in_l.as_ptr(), self.in_r.as_ptr()];
            // SAFETY: Both channel pointers cover `chunk_frames` elements; `state` is valid.
            unsafe {
                rubberband_process(
                    self.state,
                    in_ptrs.as_ptr(),
                    chunk_frames as c_uint,
                    c_int::from(chunk_final),
                );
            }

            self.drain_available(stereo_out);

            offset += chunk_frames;
            if offset >= total_frames {
                break;
            }
        }
    }

    fn drain_available(&mut self, stereo_out: &mut Vec<f32>) {
        loop {
            // SAFETY: `self.state` is valid.
            let avail = unsafe { rubberband_available(self.state) };
            if avail <= 0 {
                break;
            }
            let want = (avail as usize).min(MAX_BLOCK_FRAMES);
            let mut out_ptrs: [*mut c_float; 2] =
                [self.out_l.as_mut_ptr(), self.out_r.as_mut_ptr()];
            // SAFETY: Both output buffers hold `MAX_BLOCK_FRAMES >= want` elements.
            let got = unsafe {
                rubberband_retrieve(self.state, out_ptrs.as_mut_ptr(), want as c_uint) as usize
            };
            if got == 0 {
                break;
            }
            stereo_out.reserve(got * 2);
            for i in 0..got {
                stereo_out.push(self.out_l[i]);
                stereo_out.push(self.out_r[i]);
            }
        }
    }
}

impl Drop for RubberBandR3 {
    fn drop(&mut self) {
        if !self.state.is_null() {
            // SAFETY: `self.state` was allocated by `rubberband_new` and dropped exactly once.
            unsafe {
                rubberband_delete(self.state);
            }
            self.state = std::ptr::null_mut::<c_void>().cast();
        }
    }
}
