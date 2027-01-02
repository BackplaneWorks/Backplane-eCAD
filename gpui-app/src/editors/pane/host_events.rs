//! What a host is told of a pane once it is on the screen: the editor that has the keyboard, the first picture of one
//! that came up, the dialog over it, and the end of the program. The rest is in `events`.
use super::*;
use crate::{editors::pane::em_sim::EmSim, nng::events::Teller};
use gpui::{Focusable, SystemDialogs};

/// How long the end of the program waits for a host to read that it ends.
const LAST_WORDS: Duration = Duration::from_millis(60);

impl KicadBloodPane {
    /// Called for each picture, after it is on the screen.
    pub(super) fn tell_host(&mut self, window: &Window, cx: &App) {
        self.events.keyboard(self.typed_in(window, cx));
        let canvas = self.canvas_frame.get().map_or([0; 2], |[x, y, r, b]| [(r - x).round() as i64, (b - y).round() as i64]);
        self.events.drawn(canvas);
        self.events.dialog(self.dialog_title().as_deref());
        self.tell_of_agents();
    }

    /// What became of agents' edits, and who changed the routing plan. Also asked for while nothing is drawn.
    pub(super) fn tell_of_agents(&mut self) {
        for (kind, sheet) in self.sheets.iter().filter_map(|(m, s)| Some((match m { EditorMode::Pcb => "pcb", EditorMode::Schematic => "sch", _ => return None }, s))) {
            let all = sheet.doc.merge_history().iter().filter_map(|n| serde_json::to_value(n).ok()).collect();
            self.events.noticed(sheet.doc.handle(), kind, all);
            if kind == "pcb" {
                self.events.plan(sheet.doc.path());
            }
        }
    }

    /// The editor that has the keyboard, as KiCad's `FrameKind` and the guest's own number.
    fn typed_in(&self, window: &Window, cx: &App) -> Option<(u8, u64)> {
        if self.group.main.entity_id() == self.id() {
            for guest in self.group.guests() {
                let (kind, focus) = if let Some(view) = guest.as_gerbview() {
                    (7, view.focus_handle(cx))
                } else if let Ok(view) = guest.view().downcast::<EmSim>() {
                    (9, view.focus_handle(cx))
                } else {
                    continue;
                };
                if focus.contains_focused(window, cx) {
                    return Some((kind, if kind == 7 { guest.id().as_u64() } else { 0 }));
                }
            }
        }
        let library = self.libraries.get(&self.mode()).map(|l| l.focus_handle(cx));
        let viewer = self.viewer.as_ref().filter(|_| self.mode() == EditorMode::Viewer3D).and_then(|v| v.read(cx).focus_handle());
        let here = [Some(self.focus.clone()), library, viewer].into_iter().flatten().any(|f| f.contains_focused(window, cx));
        let kind = match self.mode() {
            EditorMode::Pcb => 1,
            EditorMode::Schematic if self.spice_sim.is_open => 8,
            EditorMode::Schematic => 2,
            EditorMode::Symbol => 3,
            EditorMode::Footprint => 4,
            EditorMode::Viewer3D => 5,
            _ => return None,
        };
        here.then_some((kind, 0))
    }

    /// The dialog over the page, by its title. The simulator is an editor of its own.
    fn dialog_title(&self) -> Option<String> {
        if self.rescue_asked() {
            return Some(rescue_autosave::TITLE.into());
        }
        if self.prompt.is_some() {
            return Some(self.prompt_title.clone());
        }
        let open = [
            (self.ui.command_palette.is_open, "Command Palette"),
            (self.ui.export_dialog.is_open, "Export"),
            (self.symbol_browser.is_open, "Choose Symbol"),
            (self.annotate_dialog.is_open, "Annotate Schematic"),
            (self.fields.is_some(), "Symbol Fields Table"),
            (self.assign.is_some(), "Assign Footprints"),
            (self.printing.is_some(), "Print"),
            (self.older.is_some(), "Save for an Older KiCad"),
            (self.importing.is_some(), "Import Project"),
            (self.statistics.is_some(), "Board Statistics"),
            (self.resolution.is_some(), "Board Resolution"),
            (self.update_pcb_dialog.is_open, "Update PCB from Schematic"),
            (self.back_annotation.is_some(), "Update Schematic from PCB"),
            (self.page_settings.is_some(), "Page Settings"),
            (self.bulk.is_some(), "Edit Items"),
            (self.variables.is_some(), "Text Variables"),
            (self.sync_pins.is_some(), "Synchronize Sheet Pins"),
            (self.board_setup.is_open, if self.mode() == EditorMode::Schematic { "Schematic Setup" } else { "Board Setup" }),
            (self.design_blocks.has_modal(), "Design Block"),
        ];
        // One that is added and not named here is still told.
        let named = open.into_iter().find(|o| o.0).map(|o| o.1);
        named.or(self.overlaid_except_simulator().then_some("Dialog")).map(str::to_owned)
    }

    /// Tells hosts of the system's own file choosers and questions, and of the end of the program.
    pub fn tell_of_the_program(pane: &Entity<Self>, cx: &mut App) {
        let told: Rc<dyn Fn(&str, bool)> = Rc::new(pane.read(cx).events.system_dialogs());
        cx.default_global::<SystemDialogs>().0.push(told);
        let pane = pane.downgrade();
        cx.on_app_quit(move |cx| {
            if let Some(pane) = pane.upgrade() {
                let pane = pane.read(cx);
                let events: &Teller = &pane.events;
                events.quits(pane.group.exiting.get());
            }
            let timer = cx.background_executor().timer(LAST_WORDS);
            async move { timer.await }
        })
        .detach();
    }
}
