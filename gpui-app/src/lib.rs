//! KiCad editor in Rust and GPUI over the Blood engine. No wxWidgets, GTK or Qt.
#![recursion_limit = "256"]
pub mod canvas;
pub mod coedit;
pub mod editors;
pub mod engine;
#[cfg(target_os = "linux")]
pub mod gpus;
pub mod id_hash;
pub mod ipc;
#[cfg(any(unix, windows))]
mod nng;
pub mod plan;
pub mod profiler;
pub mod review_focus;
pub mod theme;
pub mod tracked;
pub mod ui;
pub mod viewer3d;

// What a program that embeds the editor needs.
pub use canvas::{LivePerfStats, live_perf_stats};
pub use editors::keymap::Command;
pub use editors::pane::{CanvasInputPrefs, KicadBloodPane, Options, PageWanted, ScrollAction};
pub use editors::schematic_hierarchy::HierarchyAction;
pub use ui::{ChromeMode, EditorMode, OutlinePart, OutlineSheet, PanelId, StudioOutline, StudioState, ToolKind, UiAction, UiState};
#[cfg(test)]
mod window_test;
#[cfg(test)]
mod test_files;
