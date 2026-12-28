//! The mouse in Match Properties: what the pointer or the box would change is lit, a click or the end of the box
//! changes it, and Esc leaves the item that it was all taken from selected.
use super::*;
use crate::editors::match_properties::{self, Keys};

pub struct Matching {
    /// The settings that go over.
    pub on: Keys,
    /// The kinds of the items the pointer or the box has met.
    families: HashMap<u64, Option<&'static str>>,
    /// Those that would be changed now, and how they are drawn.
    lit: Vec<u64>,
    shown: Vec<Item>,
}
impl Default for Matching {
    fn default() -> Self {
        Self { on: match_properties::kept(), families: HashMap::new(), lit: vec![], shown: vec![] }
    }
}
impl Matching {
    /// The document changed, so items may look different or be gone.
    pub fn forget(&mut self) {
        self.families.clear();
        self.lit.clear();
        self.shown.clear();
    }
}
impl Tools {
    pub fn start_matching(&mut self, source: u64) {
        self.set_mode(Mode::Match(source));
        self.matching.forget();
        self.selection = [source].into();
    }
    pub(super) fn leave_matching(&mut self) {
        if let Mode::Match(source) = self.mode {
            self.selection.retain(|id| *id == source);
        }
    }
    /// Those of `ids` that have something in common with the source.
    fn fitting(&mut self, source: u64, ids: Vec<u64>, doc: &mut dyn Picker) -> Vec<u64> {
        let known = &mut self.matching.families;
        let mut family = |id: u64| *known.entry(id).or_insert_with(|| doc.match_family(id));
        let Some(from) = family(source) else { return vec![] };
        ids.into_iter().filter(|&id| id != source && family(id).is_some_and(|to| match_properties::fit(from, to))).collect()
    }
    fn in_reach(&mut self, source: u64, raw: XY, doc: &mut dyn Picker) -> Vec<u64> {
        let mut found = match &self.phase {
            Phase::Marquee { from, to, .. } => doc.within(normal(*from, *to), (to[0] < from[0]) ^ self.flipped),
            Phase::Lasso { points, .. } => doc.within_lasso(points, crate::engine::select_tools::lasso_touching(points, self.flipped)),
            _ => {
                let under = doc.under(raw);
                return self.fitting(source, under, doc).into_iter().take(1).collect();
            }
        };
        found.sort_unstable();
        self.fitting(source, found, doc)
    }
    pub(super) fn guide_matching(&mut self, source: u64, raw: XY, doc: &mut dyn Picker) {
        let lit = self.in_reach(source, raw, doc);
        if lit != self.matching.lit {
            self.matching.shown = doc.drawn(&lit);
            self.matching.lit = lit;
        }
    }
    pub(super) fn match_up(&mut self, source: u64, doc: &mut dyn Picker) -> Option<Edit> {
        if !matches!(self.phase, Phase::Pressed { .. } | Phase::Marquee { .. } | Phase::Lasso { .. }) {
            return None;
        }
        let to = self.in_reach(source, self.grabbed, doc);
        self.phase = Phase::Idle;
        if doc.match_family(source).is_none() {
            doc.refuse("The item that Match Properties copies from is gone");
            self.set_mode(Mode::Select);
            return None;
        }
        if to.is_empty() { None } else { doc.match_edit(source, &to, &self.matching.on) }
    }
    pub(super) fn lit(&self) -> impl Iterator<Item = Item> + '_ {
        let on = matches!(self.mode, Mode::Match(_));
        self.matching.shown.iter().filter(move |_| on).map(|i| Item { id: 0, color: 0xffffffa0, ..i.clone() })
    }
}

#[cfg(test)]
#[path = "match_tool_tests.rs"]
mod tests;
