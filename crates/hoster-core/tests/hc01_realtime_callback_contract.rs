use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use hoster_core::audio::mixer::{
    BusState, MixerCommand, MixerConfig, OutputRouting, RealtimeMixer,
};

struct CountingAlloc;

static COUNTING_ENABLED: AtomicBool = AtomicBool::new(false);
static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

// SAFETY: Delegates directly to `std::alloc::System` while incrementing an atomic counter.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING_ENABLED.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

#[test]
fn hc01_realtime_mixer_render_performs_zero_heap_allocations_under_load_and_starvation() {
    let cfg = MixerConfig {
        sample_rate: 48_000,
        fade_to_stage_ms: 50,
        fade_to_vibe_ms: 50,
        vibe_intermission_db: -6.0,
        routing: OutputRouting::SplitFourChannel,
    };
    let (mut mixer, mut handles) = RealtimeMixer::create(cfg, 4096);

    // Pre-fill ring buffers and queue live state/tempo transitions.
    for _ in 0..1024 {
        let _ = handles.vibe_tx.push(0.25);
        let _ = handles.vibe_tx.push(-0.25);
        let _ = handles.stage_tx.push(0.5);
        let _ = handles.stage_tx.push(-0.5);
    }
    let _ = handles.cmd_tx.push(MixerCommand::CallToStage);
    let _ = handles.cmd_tx.push(MixerCommand::StartStage);
    let _ = handles.cmd_tx.push(MixerCommand::SetTempoRatio(1.10));

    // Pre-allocate the output callback slice before enabling allocation counting.
    let mut callback_buf = vec![0.0_f32; 256 * 4];

    ALLOC_COUNT.store(0, Ordering::SeqCst);
    COUNTING_ENABLED.store(true, Ordering::SeqCst);

    // Run 30 consecutive callbacks (including deliberate ring-buffer starvation on the tail).
    for i in 0..30 {
        if i == 15 {
            let _ = handles.cmd_tx.push(MixerCommand::StageDecodeError);
        }
        mixer.render(&mut callback_buf, 4);
    }

    COUNTING_ENABLED.store(false, Ordering::SeqCst);
    let allocs = ALLOC_COUNT.load(Ordering::SeqCst);
    assert_eq!(
        allocs, 0,
        "HC01 violation: real-time mixer callback performed {allocs} heap allocation(s)"
    );

    // Starvation must increment atomic xrun_count without panicking, and StageDecodeError
    // must transition back to IdleVibe.
    assert!(handles.clock.xrun_count() > 0);
    assert_eq!(handles.clock.state(), BusState::IdleVibe);
}
