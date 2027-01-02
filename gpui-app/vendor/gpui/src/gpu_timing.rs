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
    /// `DrawableWait` of a picture presented again with nothing new in it, which no frame was drawn for (`Repeats`).
    RepeatDrawableWait,
    /// `Execution` of such a picture.
    RepeatExecution,
}

impl GpuStep {
    /// This step of a repeat, or of a frame.
    #[allow(dead_code)]
    pub(crate) fn of(self, repeat: bool) -> Self {
        match self {
            Self::DrawableWait if repeat => Self::RepeatDrawableWait,
            Self::Execution if repeat => Self::RepeatExecution,
            step => step,
        }
    }
}

thread_local! { static REPEAT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

/// Whether the picture this thread gives to a renderer next is the one it gave last.
pub(crate) fn set_repeat(repeat: bool) {
    REPEAT.set(repeat);
}

/// Whether the picture being drawn on this thread is a repeat.
#[allow(dead_code)]
pub(crate) fn is_repeat() -> bool {
    REPEAT.get()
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
    fn a_repeat_has_steps_of_its_own() {
        assert!(!is_repeat());
        set_repeat(true);
        assert_eq!(GpuStep::DrawableWait.of(is_repeat()), GpuStep::RepeatDrawableWait);
        assert_eq!(GpuStep::Execution.of(is_repeat()), GpuStep::RepeatExecution);
        set_repeat(false);
        assert_eq!(GpuStep::Execution.of(is_repeat()), GpuStep::Execution);
    }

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
