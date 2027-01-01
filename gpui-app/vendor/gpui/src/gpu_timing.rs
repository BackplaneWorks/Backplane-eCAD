//! Backplane (PATCH.md): what a frame waited for the screen and what it took on the GPU, told to a profiler while one records.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Instant,
};

/// A part of a frame that no CPU span shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuStep {
    /// The window's thread waited for a picture to draw into. Long when the GPU or the screen is behind.
    DrawableWait,
    /// The GPU worked on the frame (Metal only). Told from another thread, once the frame is done.
    Execution,
}

type Listener = fn(GpuStep, Instant, Instant);
static ON: AtomicBool = AtomicBool::new(false);
static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);

/// Calls `listener` with each step's start and end from now on, or nobody with None. With nobody, a frame costs one relaxed load a step.
pub fn set_gpu_timing(listener: Option<Listener>) {
    *LISTENER.lock().unwrap_or_else(|e| e.into_inner()) = listener;
    ON.store(listener.is_some(), Relaxed);
}

/// Whether somebody listens.
#[allow(dead_code)]
#[inline(always)]
pub(crate) fn on() -> bool {
    ON.load(Relaxed)
}

/// When a step begins. None while nobody listens, and `ended` then does nothing.
#[allow(dead_code)]
#[inline(always)]
pub(crate) fn begin() -> Option<Instant> {
    on().then(Instant::now)
}

#[allow(dead_code)]
#[inline(always)]
pub(crate) fn ended(step: GpuStep, start: Option<Instant>) {
    if let Some(start) = start {
        tell(step, start, Instant::now());
    }
}

#[allow(dead_code)]
#[cold]
pub(crate) fn tell(step: GpuStep, start: Instant, end: Instant) {
    // (not called under the lock)
    let listener = *LISTENER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(listener) = listener {
        listener(step, start, end);
    }
}

/// QuartzCore media clock on macOS (kept out of `metal_renderer.rs` so `cbindgen` does not emit `double` into `scene.h` for Metal shaders).
#[cfg(target_os = "macos")]
#[allow(dead_code)]
pub(crate) fn ca_current_media_time() -> f64 {
    #[link(name = "QuartzCore", kind = "framework")]
    unsafe extern "C" {
        fn CACurrentMediaTime() -> f64;
    }
    unsafe { CACurrentMediaTime() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_told_only_while_somebody_listens() {
        static TOLD: Mutex<Vec<(GpuStep, Instant, Instant)>> = Mutex::new(Vec::new());
        let start = begin();
        assert!(start.is_none());
        ended(GpuStep::DrawableWait, start);
        set_gpu_timing(Some(|step, start, end| TOLD.lock().unwrap().push((step, start, end))));
        ended(GpuStep::DrawableWait, begin());
        let started = begin();
        set_gpu_timing(None);
        ended(GpuStep::Execution, started); // (a frame still on its way when the listener went)
        let told = TOLD.lock().unwrap();
        assert!(matches!(told[..], [(GpuStep::DrawableWait, start, end)] if start <= end));
    }
}
