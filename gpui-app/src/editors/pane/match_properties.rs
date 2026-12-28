//! KiCad's Match Properties: from one selected item to those that are clicked or in a box.
use super::*;
use crate::editors::match_properties::{self as matching, Keys};

const NONE: &str = "No properties are chosen for this kind of item. Press Ctrl+, to choose some";
const ALL: &str = "All of them";
/// What the form offers: the kind it is for, and how its first tick was.
#[derive(Default)]
pub(super) struct Offered {
    family: &'static str,
    all: bool,
}

/// One edit for all of `to`. One that refuses stops the others too.
pub(in crate::editors::pane) fn edit(doc: &mut Document, source: u64, to: &[u64], on: &Keys) -> Result<Edit, String> {
    let from = doc.properties(source)?;
    if matching::family(&from).is_some_and(|f| matching::count(f, on) == 0) {
        return Err(NONE.into());
    }
    let mut changes = vec![];
    for &id in to {
        let now = doc.properties(id)?;
        let new = matching::changes(&from, &now, on, &mut |list| doc.tried(id, list))?;
        changes.extend(new.into_iter().map(|(key, value)| (id, key, value)));
    }
    if changes.is_empty() {
        return Err("Nothing to copy: it is already like that".into());
    }
    Ok(Edit::SetProperties { changes })
}

impl Form {
    fn lay_out_matching(&mut self, family: &'static str, on: &Keys) {
        self.head(&format!("Copied from {}", matching::title(family).to_lowercase()));
        self.tick(ALL, false);
        for (key, name) in matching::offers(family) {
            self.tick(name, on.contains(&key));
        }
        self.matching = Offered { family, all: false };
        self.active = 1;
    }
    /// The first tick sets the others, and follows them.
    pub(super) fn settle_matching(&mut self) -> String {
        let offers = matching::offers(self.matching.family);
        let all = self.is(ALL);
        if all != self.matching.all {
            offers.iter().for_each(|o| self.set_tick(o.1, all));
        }
        let on = offers.iter().filter(|o| self.is(o.1)).count();
        self.matching.all = on == offers.len();
        self.set_tick(ALL, self.matching.all);
        format!("{on} of {} are copied", offers.len())
    }
    /// What was chosen for other kinds stays.
    fn matching(&self, before: &Keys) -> Keys {
        let mut keys = before.clone();
        for (key, name) in matching::offers(self.matching.family) {
            if self.is(name) { keys.insert(key) } else { keys.remove(&key) };
        }
        keys
    }
}
impl KicadBloodPane {
    pub(in crate::editors::pane) fn match_properties(&mut self) -> Result<(), String> {
        let sheet = self.board()?.0;
        if sheet.tools.busy() {
            return Err("Finish what you are drawing first".into());
        }
        let &[source] = &sheet.tools.ordered()[..] else { return Err("Select one item to copy properties from".into()) };
        matching::family(&sheet.doc.properties(source)?).ok_or("The selected item has no properties to copy")?;
        sheet.tools.start_matching(source);
        self.guide_on()?;
        self.say_matching();
        Ok(())
    }
    fn matched_family(&mut self) -> Option<&'static str> {
        let sheet = self.sheet().ok()?;
        let Mode::Match(source) = *sheet.tools.mode() else { return None };
        matching::family(&sheet.doc.properties(source).ok()?)
    }
    fn say_matching(&mut self) {
        let Some(family) = self.matched_family() else { return };
        let Ok(sheet) = self.sheet() else { return };
        self.message = Some(match matching::count(family, &sheet.tools.matching.on) {
            0 => NONE.into(),
            1 => "Click or drag over the items to copy to. 1 property is copied, Ctrl+, to choose, Esc to exit".into(),
            n => format!("Click or drag over the items to copy to. {n} properties are copied, Ctrl+, to choose, Esc to exit"),
        });
    }
    pub(in crate::editors::pane) fn open_matching(&mut self) -> Result<(), String> {
        let family = self.matched_family().ok_or("Start Match Properties first: this is for the item it copies from")?;
        let mut form = Form::new(Kind::Matching, PathBuf::new(), 0);
        form.lay_out_matching(family, &self.sheet()?.tools.matching.on);
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }
    /// They hold from now on, also when they cannot be written down.
    pub(super) fn keep_matching(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let on = form.matching(&self.sheets.get(&EditorMode::Pcb).ok_or("The board is closed")?.tools.matching.on);
        let kept = matching::remember(&on);
        self.sheet()?.tools.matching.on = on;
        self.guide_on()?;
        self.say_matching();
        if let Err(why) = kept {
            self.message = Some(format!("Set for now only: {why}"));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "match_properties_tests.rs"]
mod tests;
