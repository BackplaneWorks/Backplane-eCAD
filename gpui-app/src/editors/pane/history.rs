//! Undo and redo. The sheets of a schematic have one history, as in KiCad.
use super::*;
use crate::engine::steps::due;

impl KicadBloodPane {
    pub(super) fn history(&mut self, redo: bool) -> Result<(), String> {
        let mode = self.mode();
        let sheet = self.sheet()?;
        // While a track is drawn, undo takes back its last corner.
        if !redo && (sheet.tools.routing() || sheet.tools.stepping().is_some()) {
            sheet.tools.step_back();
            return Ok(());
        }
        if mode == EditorMode::Schematic {
            return self.sheet_history(redo);
        }
        let _turn = sheet.doc.turn()?;
        let turn = |doc: &mut Document, redo| if redo { doc.redo() } else { doc.undo() };
        let step = sheet.doc.user_step(redo);
        // `take_back` forgets an abandoned batch from `Steps`, even though the engine still
        // keeps it on its own redo stack; never replay a step our history no longer tracks.
        if redo && step.is_none() {
            return Err(nothing(redo));
        }
        turn(&mut sheet.doc, redo).map_err(|e| match e.ends_with("history entry not found") {
            true => nothing(redo),
            false => e,
        })?;
        // One step can be several edits.
        let mut done = 1;
        while step.is_some() && sheet.doc.user_step(redo) == step {
            if let Err(e) = turn(&mut sheet.doc, redo) {
                (0..done).try_for_each(|_| turn(&mut sheet.doc, !redo))?;
                self.refresh(mode)?;
                return Err(e);
            }
            done += 1;
        }
        sheet.shared.record(HUMAN_ACTOR_ID, word(redo), vec![]);
        self.refresh(mode)?;
        if mode == EditorMode::Pcb {
            self.sync_interactive_offset_after_history();
        }
        Ok(())
    }
    /// Whether there is something to undo, and to redo, on any sheet.
    pub(super) fn sheet_steps(&mut self) -> (bool, bool) {
        let files: Vec<&Sheet> = self.open_schematics().map(|s| &*s).collect();
        let due = |redo| due(files.iter().map(|s| s.doc.history()), redo).is_some();
        (due(false), due(true))
    }
    fn sheet_history(&mut self, redo: bool) -> Result<(), String> {
        let _turn = crate::engine::person_turn();
        let shown = self.sheet()?.doc.path().to_owned();
        let mut files: Vec<&mut Sheet> = self.open_schematics().collect();
        for file in &mut files {
            let _ = file.doc.turn()?;
        }
        let step = due(files.iter().map(|s| s.doc.history()), redo).ok_or_else(|| nothing(redo))?;
        let turn = |doc: &mut Document, redo| if redo { doc.redo() } else { doc.undo() };
        let mut done: Vec<usize> = vec![];
        let mut why = None;
        'files: for i in 0..files.len() {
            // One step can be several on the same sheet.
            while files[i].doc.history().at(redo) == Some(step) {
                if let Err(e) = turn(&mut files[i].doc, redo) {
                    why = Some(format!("{}: {e}", files[i].doc.path().display()));
                    break 'files;
                }
                done.push(i);
            }
        }
        if why.is_some() {
            for &i in done.iter().rev() {
                if let Err(e) = turn(&mut files[i].doc, !redo) {
                    why = why.map(|w| format!("{w}. {} could not be put back: {e}", files[i].doc.path().display()));
                }
            }
        }
        done.dedup();
        let page = done.iter().find_map(|&i| {
            let doc = &files[i].doc;
            let instance = doc.history().page_instance(step)?;
            Some((doc.path().to_owned(), instance.to_owned()))
        });
        let (mut names, mut elsewhere) = (vec![], false);
        for &i in &done {
            files[i].refresh()?;
            files[i].shared.record(HUMAN_ACTOR_ID, word(redo), vec![]);
            elsewhere |= files[i].doc.path() != shown;
            names.push(files[i].doc.path().file_stem().unwrap_or_default().to_string_lossy().into_owned());
        }
        if let Some(why) = why {
            return Err(why);
        }
        if elsewhere {
            // The page or the name of a sheet is in the one above it.
            self.reread_tree()?;
            let what = if redo { "Redone" } else { "Undone" };
            self.message = Some(format!("{what} on {}", names.join(", ")));
        }
        if let Some((file, instance)) = page {
            // Keep a reused sheet on the copy where Page Settings was applied.
            // Never load a replacement document just to show a history step.
            if self.activate_parked_schematic(&file, Some(&instance)) {
                if self.hierarchy.tree.as_ref().and_then(|t| t.find_by_path(&instance))
                    .is_some_and(|n| n.file == file)
                {
                    self.hierarchy.enter_sheet(&instance);
                }
                self.sync();
            }
        }
        self.refresh(EditorMode::Schematic)
    }
}

fn word(redo: bool) -> &'static str {
    if redo { "redo" } else { "undo" }
}
fn nothing(redo: bool) -> String {
    format!("Nothing to {}", word(redo))
}

#[cfg(test)]
mod tests {
    use super::{nothing, Document, Edit};

    #[test]
    fn redo_after_take_back_has_no_tracked_step() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist_takeback.kicad_pcb");
        let u1 = "33333333-3333-4333-8333-333333333301";
        let src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (gr_line (start 0 0) (end 10 0) (stroke (width 0.2) (type solid)) (layer "F.SilkS") (uuid "{u1}"))
)
"#
        );
        std::fs::write(&path, &src).unwrap();
        let mut doc = Document::open(&path).unwrap();
        let before = doc.text().unwrap();
        let id = doc.find(u1).unwrap();
        doc.apply(&Edit::Move { ids: vec![id], delta: [5.0, 0.0] }).unwrap();
        assert!(doc.history().at(false).is_some());
        assert!(doc.history().at(true).is_none());

        // Normal undo leaves a tracked redo step.
        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);
        assert!(doc.history().at(true).is_some());
        doc.redo().unwrap();
        assert_ne!(doc.text().unwrap(), before);

        // `take_back` rolls back and forgets the step so `history().at(true)` is `None`,
        // which `KicadBloodPane::history(true)` refuses with `nothing(true)`.
        doc.take_back().unwrap();
        assert_eq!(doc.text().unwrap(), before);
        assert!(doc.history().at(true).is_none());
        assert_eq!(nothing(true), "Nothing to redo");

        // Stale second view: both views undo A (view 2 sees Redo A); view 1 applies B and
        // `take_back`s it; before calling `turn()`, view 2 still had `Some(A)`, and calling
        // `turn()` synchronizes `Steps` so `history().at(true)` becomes `None`.
        let mut v1 = Document::open_shared(&path).unwrap();
        let mut v2 = Document::open_shared(&path).unwrap();
        let id1 = v1.find(u1).unwrap();
        v1.apply(&Edit::Move { ids: vec![id1], delta: [2.0, 0.0] }).unwrap();
        v1.undo().unwrap();
        let _ = v2.turn().unwrap();
        assert!(v2.history().at(true).is_some());
        v1.apply(&Edit::Move { ids: vec![id1], delta: [3.0, 0.0] }).unwrap();
        v1.take_back().unwrap();
        let _ = v2.turn().unwrap();
        assert!(v2.history().at(true).is_none());
        assert_eq!(v2.text().unwrap(), before);
    }
}
