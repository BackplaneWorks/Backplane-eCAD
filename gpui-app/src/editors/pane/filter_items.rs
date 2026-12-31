//! Filter Selected Items: KiCad's `DIALOG_FILTER_SELECTION`. Its ticks stay for the next time.
use super::*;
use crate::engine::{BoardSelectOp, Picks};

const ALL: &str = "All items";
const FOOTPRINTS: &str = "Include footprints";
const LOCKED: &str = "Include locked footprints";
const TRACKS: &str = "Include tracks";
const VIAS: &str = "Include vias";
const ZONES: &str = "Include zones";
const TEXTS: &str = "Include text items";
const DRAWINGS: &str = "Include drawings";
const OUTLINE: &str = "Include board outline layer";
const EACH: [&str; 8] = [FOOTPRINTS, LOCKED, TRACKS, VIAS, ZONES, TEXTS, DRAWINGS, OUTLINE];

impl Form {
    fn lay_out_filter(&mut self, now: Picks) {
        self.tick(ALL, false);
        let on = [now.footprints, now.locked_footprints, now.tracks, now.vias, now.zones, now.texts, now.drawings, now.outline];
        for (name, on) in EACH.into_iter().zip(on) {
            self.tick(name, on);
        }
        self.tick_all();
    }
    fn put(&mut self, name: &str, to: bool) {
        if let Some(Field { value: Value::Tick(on), .. }) = self.fields.iter_mut().find(|f| f.name == name) {
            *on = to;
        }
    }
    /// The first box says whether the others are all on. Locked footprints only count with footprints.
    fn tick_all(&mut self) {
        let all = EACH.iter().all(|n| self.is(n) || (*n == LOCKED && !self.is(FOOTPRINTS)));
        self.put(ALL, all);
    }
    /// After a press of the box `i`.
    pub(super) fn pressed_filter(&mut self, i: usize) {
        if self.fields[i].name == ALL {
            let on = self.is(ALL);
            for name in EACH {
                self.put(name, on);
            }
        }
        self.tick_all();
    }
    fn picks(&self) -> Picks {
        Picks {
            footprints: self.is(FOOTPRINTS),
            locked_footprints: self.is(LOCKED),
            tracks: self.is(TRACKS),
            vias: self.is(VIAS),
            zones: self.is(ZONES),
            texts: self.is(TEXTS),
            drawings: self.is(DRAWINGS),
            outline: self.is(OUTLINE),
        }
    }
    pub(super) fn filter_said(&self) -> String {
        if self.picks() == Picks::default() { "Everything of these kinds stays selected" } else { "What has no tick is no longer selected" }.into()
    }
    /// Locked footprints have no say without footprints.
    pub(super) fn filter_shows(&self, i: usize) -> bool {
        self.fields[i].name != LOCKED || self.is(FOOTPRINTS)
    }
}
impl KicadBloodPane {
    pub(in crate::editors::pane) fn open_filter_items(&mut self) -> Result<(), String> {
        let now = self.filter_picks;
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first".into());
        }
        if sheet.tools.selection.is_empty() {
            return Err("Select items first".into());
        }
        let mut form = Form::new(Kind::FilterItems, sheet.doc.path().to_owned(), sheet.doc.revision());
        form.lay_out_filter(now);
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }
    pub(super) fn apply_filter_items(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let (picks, path) = (form.picks(), form.path.clone());
        let sheet = self.sheet()?;
        if sheet.doc.path() != path {
            return Err("Another document is open now. Close this and open it again".into());
        }
        let (was, ids) = (sheet.tools.selection.len(), sheet.tools.ordered());
        let kept = sheet.doc.board_select(BoardSelectOp::Filter(ids, picks))?;
        let n = kept.len();
        sheet.tools.selection = kept.into_iter().collect();
        self.filter_picks = picks;
        self.bulk = None;
        self.sync();
        self.message = Some(format!("{n} of {was} items still selected"));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::blank;
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn the_boxes_follow_each_other_as_in_kicad() {
        let mut f = blank(Kind::FilterItems);
        f.lay_out_filter(Picks::default());
        assert!(f.is(ALL) && f.picks() == Picks::default());
        let at = |f: &Form, name: &str| f.fields.iter().position(|x| x.name == name).unwrap();
        let press = |f: &mut Form, name: &str| {
            let i = at(f, name);
            f.press(i);
        };
        press(&mut f, TRACKS);
        assert!(!f.is(ALL) && f.picks() == Picks { tracks: false, ..Picks::default() });
        press(&mut f, TRACKS);
        assert!(f.is(ALL));
        // Without footprints the box for locked ones goes.
        press(&mut f, LOCKED);
        assert!(!f.is(ALL));
        press(&mut f, FOOTPRINTS);
        assert!(!f.is(ALL) && !f.shows(at(&f, LOCKED)));
        press(&mut f, ALL);
        assert_eq!(f.picks(), Picks::default());
        press(&mut f, ALL);
        assert!(EACH.iter().all(|n| !f.is(n)));
    }
}
