//! What this pane tells the hosts on the events socket (`nng::events`): which editors are open, and
//! what is chosen. KiCad looks for changes on a timer. Here every change is drawn, and looked for then.
use super::*;
use crate::nng::events::{Frame, Names};

fn title(name: &str, unsaved: bool, editor: &str) -> String {
    format!("{}{name} — {editor}", if unsaved { "*" } else { "" })
}

/// The sheet, which copy of it and for which root, for what a host was told is chosen there.
pub(super) fn told_on(mode: EditorMode, sheet: &Sheet, sheets: &HierarchyNavState) -> String {
    if mode != EditorMode::Schematic {
        return String::new();
    }
    let root = sheets.tree.as_ref().map_or(Path::new(""), |t| &t.root_file);
    format!("{}\n{}\n{}", root.display(), sheet.doc.path().display(), sheets.active_path)
}

/// The names in what is chosen, each once.
fn names(sheet: &mut Sheet, known: bool) -> (Names, bool) {
    comment::collect_names(sheet, known)
}

impl KicadBloodPane {
    pub(super) fn frames(&mut self, cx: &App) -> Vec<Frame> {
        let on = self.mode();
        let file = |path: &Path| path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let mut out = vec![];
        for (kind, mode, editor) in [(1, EditorMode::Pcb, "PCB Editor"), (2, EditorMode::Schematic, "Schematic Editor")] {
            let modified = self.dirty(mode);
            let Some(path) = self.sheets.get(&mode).map(|s| s.doc.path()) else { continue };
            out.push(Frame { kind, document: path.display().to_string(), title: title(&file(path), modified, editor), modified, shown: on == mode, ..Default::default() });
        }
        for (kind, mode, editor) in [(3, EditorMode::Symbol, "Symbol Editor"), (4, EditorMode::Footprint, "Footprint Editor")] {
            let Some(library) = self.libraries.get(&mode).map(|l| l.read(cx)) else { continue };
            let (path, modified) = (&library.doc.path, library.dirty());
            out.push(Frame { kind, document: path.display().to_string(), title: title(&file(path), modified, editor), modified, shown: on == mode, ..Default::default() });
        }
        if let Some(board) = self.sheets.get(&EditorMode::Pcb)
            && (on == EditorMode::Viewer3D || self.viewer_3d_opened.as_deref() == Some(board.doc.path()) || self.viewer.is_some())
        {
            let path = board.doc.path();
            out.push(Frame { kind: 5, document: path.display().to_string(), title: title(&file(path), false, "3D Viewer"), modified: false, shown: on == EditorMode::Viewer3D, ..Default::default() });
        }
        out.extend(self.em_frame(cx));
        if self.spice_sim.is_open
            && self.sheets.contains_key(&EditorMode::Schematic)
            && let Some(root) = self.schematic_root_path()
        {
            out.push(Frame { kind: 8, document: root.display().to_string(), title: title(&file(&root), false, "SPICE Simulator"), modified: false, shown: on == EditorMode::Schematic, ..Default::default() });
        } else if let Some(root) = &self.spice_sim_hidden {
            out.push(Frame { kind: 8, document: root.display().to_string(), title: title(&file(root), false, "SPICE Simulator"), modified: false, shown: false, ..Default::default() });
        }
        // The main pane speaks for the views of other files.
        if self.group.main.entity_id() == self.id() {
            for (view, shown) in self.group.gerbviews() {
                out.push(show_frame::gerber_frame(view.read(cx), view.entity_id(), shown));
            }
        }
        out
    }

    /// The editor with that file, which is hidden when another of its kind has the page.
    pub(super) fn frame_at(&mut self, path: &Path, cx: &App) -> Option<Frame> {
        let document = path.display().to_string();
        if let Some(frame) = self.frames(cx).into_iter().find(|f| f.kind < 5 && f.document == document) {
            return Some(frame);
        }
        let (kind, editor, modified) = if let Some(sheet) = self.parked_schematics.values_mut().find(|s| s.doc.path() == path) {
            (2, "Schematic Editor", sheet.doc.dirty())
        } else {
            let library = self.parked_libraries.iter().map(|l| l.read(cx)).find(|l| l.doc.path == path)?;
            let (kind, editor) = if library.doc.symbols { (3, "Symbol Editor") } else { (4, "Footprint Editor") };
            (kind, editor, library.dirty())
        };
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        Some(Frame { kind, document, title: title(&name, modified, editor), modified, shown: false, ..Default::default() })
    }

    /// What was changed in the open documents, by the person or an agent.
    fn tell_edits(&mut self) {
        for (mode, sheet) in self.sheets.iter_mut().map(|(m, s)| (*m, s)).chain(self.parked_schematics.values_mut().map(|s| (EditorMode::Schematic, s))) {
            let Some(since) = self.events.news(sheet.doc.handle(), sheet.doc.revision()) else { continue };
            let kind = if mode == EditorMode::Pcb { "pcb" } else { "sch" };
            // One that this view has not caught up with is told when it has.
            let until = sheet.doc.revision();
            let seen = move |log: Value| -> Value {
                let news: Vec<_> = log["changes"].as_array().into_iter().flatten().filter(|c| c["revision"].as_u64().is_some_and(|r| r <= until)).cloned().collect();
                news.into()
            };
            if sheet.scene.items().len() >= canvas::LARGE {
                // An edit of a whole board has tens of thousands of names, which no frame can wait for.
                let (log, events) = (sheet.doc.changes_later(since, 1024), self.events.edits());
                events.later(move |events| if let Ok(log) = log() { events.edited(kind, &seen(log)) });
            } else if let Ok(log) = sheet.doc.changes(since, 1024) {
                self.events.edited(kind, &seen(log));
            }
        }
    }

    /// Before each drawing.
    pub(super) fn tell_events(&mut self, cx: &mut Context<Self>) {
        let _span = crate::profiler::scope("edit", "tell_events");
        let frames = self.frames(cx);
        self.events.frames(frames.clone());
        for (kind, mode) in [(1u8, EditorMode::Pcb), (2u8, EditorMode::Schematic)] {
            if let Some(sheet) = self.sheets.get(&mode) {
                let busy = sheet.tools.busy() || sheet.tools.turning().is_some();
                let name = if busy { format!("{:?}", sheet.tools.mode()) } else { String::new() };
                self.events.tool_state(kind, busy, &name);
            }
        }
        self.tell_edits();
        self.end_hosted();
        let mode = self.mode();
        let kind = match mode { EditorMode::Pcb => 1, EditorMode::Schematic => 2, _ => return };
        let Some(sheet) = self.sheets.get_mut(&mode) else { return };
        // Names are asked of the document: they are told once its moves are made.
        if sheet.doc.has_pending_commit() {
            return;
        }
        let chosen = sheet.tools.ordered_shared();
        // The same wire has another net on another copy of its sheet.
        let place = told_on(mode, sheet, &self.hierarchy);
        let same = self.chosen.get(&mode).map_or(chosen.is_empty(), |(was, had)| *had == chosen && (had.is_empty() || *was == place));
        if same {
            return;
        }
        // The names of a whole board take a while to look up.
        if self.events.heard() && let Some(frame) = frames.iter().find(|f| f.kind == kind) {
            let known = sheet.doc.nets_wanted().is_none();
            let (names, left_out) = names(sheet, known);
            // It is told once its nets are known, or without them when they cannot be.
            if left_out && !self.sheet_names_known(cx) && self.looking_up() {
                self.names.untold = true;
                return;
            }
            self.events.chosen(frame, &names);
        }
        self.names.untold = false;
        self.chosen.insert(mode, (place, chosen));
    }

    /// What is chosen now is no news for a host.
    pub(super) fn told(&mut self, mode: EditorMode) {
        if let Some(sheet) = self.sheets.get(&mode) {
            self.names.untold = false;
            self.chosen.insert(mode, (told_on(mode, sheet, &self.hierarchy), sheet.tools.ordered_shared()));
        }
    }
}
