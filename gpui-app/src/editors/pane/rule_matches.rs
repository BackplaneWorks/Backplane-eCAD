//! Show Matching Items and Check rule syntax of Board Setup: what a custom rule is about, chosen and shown on the
//! board as KiCad does (PANEL_SETUP_RULES::OnShowMatching, CONSTRAINT_RULES_LIST::showMatches).
use super::*;
use crate::editors::board_setup::{Action, Clip};

impl KicadBloodPane {
    pub(super) fn setup_key(&mut self, key: &str, cmd: bool, shift: bool, typed: Option<&str>, cx: &mut Context<Self>) {
        let (action, clip) = self.board_setup.key(key, cmd, shift, typed);
        match clip {
            Some(Clip::Copy(text)) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Some(Clip::Paste) => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.board_setup.paste(&text);
                }
            }
            None => {}
        }
        if let Some(action) = action {
            self.handle_board_setup(action, cx);
        }
    }
    /// Asks for the items of a rule, or with `None` whether the rules can be read. Big boards take a while.
    pub(super) fn ask_rules(&mut self, about: Option<Option<usize>>, cx: &mut Context<Self>) {
        self.handle_board_setup(Action::Menu(None), cx);
        let asked = match about {
            Some(rule) => self.board_setup.rule_asked(rule),
            None => Ok((self.board_setup.rules.text.clone(), String::new())),
        };
        let question = asked.and_then(|(rules, name)| {
            let sheet = self.sheets.get_mut(&EditorMode::Pcb).ok_or("Open the board first")?;
            Ok((sheet.doc.rule_question(&rules, &name)?, name))
        });
        self.board_setup.said = None;
        let (question, name) = match question {
            Ok(q) => q,
            Err(why) => return self.board_setup.error = Some(why),
        };
        self.board_setup.error = None;
        self.board_setup.said = Some("Looking\u{2026}".into());
        self.questions += 1;
        let asked = self.questions;
        let answer = cx.background_executor().spawn(async move { question.items() });
        cx.spawn(async move |this, cx| {
            let found = answer.await;
            let _ = this.update(cx, |this, cx| {
                if this.questions == asked && this.board_setup.is_open {
                    this.show_matches(&name, found);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn show_matches(&mut self, name: &str, found: Result<Vec<String>, String>) {
        self.board_setup.said = None;
        let ids = match found {
            Ok(ids) => ids,
            Err(why) => return self.board_setup.error = Some(why),
        };
        if name.is_empty() {
            return self.board_setup.said = Some("No errors found.".into());
        }
        let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) else { return };
        let count = ids.len();
        // Cells stand for their table. Fields that the board shows nowhere have nothing to choose.
        let (whole, parts) = sheet.doc.placed(&ids);
        sheet.tools.choose(&whole);
        sheet.scene.selected = whole.into_iter().collect();
        let pads = parts.iter().map(|c| c.bounds).reduce(shared::union);
        if let Some(bounds) = sheet.scene.selection_bounds().into_iter().chain(pads).reduce(shared::union) {
            sheet.view.fit(bounds);
        }
        sheet.children = parts;
        if let Err(why) = sheet.show_tools() {
            return self.board_setup.error = Some(why);
        }
        self.board_setup.said = Some(format!("Rule '{name}': {count} matching item(s)."));
        self.board_setup.aside = count > 0;
    }
}
