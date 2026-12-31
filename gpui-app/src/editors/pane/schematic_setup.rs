//! Schematic Setup (`eeschema.EditorControl.schematicSetup`): opens the dialog of `board_setup` over the project of the
//! root sheet, and puts net chains that it changed into that sheet.
use super::*;
use crate::editors::board_setup::{Action, project_of};
use crate::engine::project_aliases;

impl KicadBloodPane {
    /// The file of the root sheet of the schematic that is shown.
    fn root_sheet(&mut self) -> Result<PathBuf, String> {
        match &self.hierarchy.tree {
            Some(tree) => Ok(tree.root_file.clone()),
            None => Ok(self.sheets.get(&EditorMode::Schematic).ok_or("Open the schematic first")?.doc.path().to_owned()),
        }
    }
    pub(in crate::editors) fn open_schematic_setup(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Schematic Setup is only available in the Schematic Editor".into());
        }
        if self.sheet()?.tools.busy() {
            return Err("Finish or cancel the tool in use first".into());
        }
        let root = self.root_sheet()?;
        let text = self.schematic_root_net_chains_text()?;
        let usual = crate::engine::kicad_settings().and_then(|dir| std::fs::read(dir.join("eeschema.json")).ok()).and_then(|b| crate::engine::jsonc::parse(&b).ok()).unwrap_or_default();
        let project = project_of(&root)?;
        let old = if project_aliases(&project).is_none() { self.live_legacy_aliases(&root, &project)? } else { vec![] };
        self.board_setup = BoardSetup::open_sheets(&root, &text, usual, old)?;
        Ok(())
    }
    pub(super) fn handle_schematic_setup(&mut self, action: Action, cx: &mut Context<Self>) {
        let saving = action == Action::Save;
        // Out of the pane while its sheets are at work.
        let mut setup = std::mem::take(&mut self.board_setup);
        let changed = saving && setup.changed();
        if saving && setup.changes_sheet() {
            let done = self.root_sheet().and_then(|root| {
                self.on_sheets(&[root], |_, doc| {
                    setup.act_on(action.clone(), Some(doc));
                    setup.error.clone().map_or(Ok(()), Err)
                })
            });
            if let Err(why) = done {
                setup.error.get_or_insert(why);
                setup.is_open = true;
            }
        } else {
            setup.act_on(action, None);
        }
        let closed = !setup.is_open;
        self.board_setup = setup;
        if closed {
            self.refocus = true;
        }
        if changed && closed {
            self.project_written(cx);
        }
        cx.notify();
    }
}
