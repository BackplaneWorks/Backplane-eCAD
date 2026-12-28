//! KiCad's notice that no graphics card draws the window, the capability `embed-gl-fallback`.
//!
//! An embedded KiCad sends its host an `ET_NOTICE` of kind "graphics" and opens no message box.
//! This pane tells the hosts on its events socket so too. It is also a view in the window of a host
//! in this process, which hears an event:
//! `cx.subscribe(&pane, |host, pane, notice: &GraphicsNotice, cx| …)` on the pane it made, right
//! after making it, as the notice comes with the first frame. It comes once in a process.
use super::*;
use gpui::GpuSpecs;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};

/// The fields of KiCad's notice.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GraphicsNotice {
    pub kind: &'static str,
    pub title: String,
    /// What draws instead.
    pub detail: String,
    pub error: bool,
}

impl EventEmitter<GraphicsNotice> for KicadBloodPane {}

fn notice(gpu: &GpuSpecs) -> Option<GraphicsNotice> {
    gpu.is_software_emulated.then(|| GraphicsNotice {
        kind: "graphics",
        title: "Could not use a graphics card, falling back to software rendering".into(),
        detail: [&gpu.device_name, &gpu.driver_info].map(|s| s.trim()).into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "),
        error: false,
    })
}

impl KicadBloodPane {
    /// Called with the first frame. A Mac does not say what draws, and always has a card.
    pub(super) fn tell_graphics(&self, window: &Window, cx: &mut Context<Self>) {
        static TOLD: AtomicBool = AtomicBool::new(false);
        let Some(notice) = window.gpu_specs().as_ref().and_then(notice) else { return };
        // Every main pane has a socket of its own, and its hosts are told there.
        if self.group.main.entity_id() == self.id() {
            self.events.notice(&serde_json::to_string(&notice).unwrap_or_default());
        }
        if TOLD.swap(true, Ordering::Relaxed) {
            return;
        }
        eprintln!("notice {}: {}: {}", notice.kind, notice.title, notice.detail);
        // The host knows only the pane it made. That one may be drawing this one now.
        let main = self.group.main.clone();
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, cx| cx.emit(notice));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn only_a_software_renderer_is_told() {
        let mut gpu = GpuSpecs { device_name: "llvmpipe".into(), driver_name: "llvmpipe".into(), driver_info: "Mesa 26.1".into(), ..Default::default() };
        assert_eq!(notice(&gpu), None);
        gpu.is_software_emulated = true;
        let told = notice(&gpu).unwrap();
        assert_eq!((told.kind, told.detail.as_str(), told.error), ("graphics", "llvmpipe, Mesa 26.1", false));
        gpu.driver_info.clear();
        assert_eq!(notice(&gpu).unwrap().detail, "llvmpipe");
    }
}
