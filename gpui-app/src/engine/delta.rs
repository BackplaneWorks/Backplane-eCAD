//! What changed in a document from one revision to another. Whatever is made from a document and kept goes by this to
//! learn what of it still holds, instead of each asking the engine and reading its log in its own way.
//! See `docs/EDIT_PIPELINE.md`.
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// The id of an item in its file.
pub(crate) type Uuid = (u64, u64);

/// The items that are not as they were. Each is in one of the lists at most, and they are sorted. What was made and is
/// gone again is in none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Delta {
    pub from: u64,
    pub to: u64,
    pub added: Vec<Uuid>,
    pub removed: Vec<Uuid>,
    pub changed: Vec<Uuid>,
    /// Those of `added` and `changed` that no scene shows, such as constraints, with the word that their text begins
    /// with. Sections of the file are not among them.
    pub undrawn: Vec<(Uuid, String)>,
    /// The nets, by `net_key`, that any of these is on or was on. Nothing when only the engine was asked, or when a
    /// section of the file changed, which may say anything about nets.
    pub nets: Option<Vec<u64>>,
}

/// A section of the file has an id of version 8, which the engine gives it. It may say how anything is drawn.
pub(crate) fn is_section(id: Uuid) -> bool {
    id.0 >> 12 & 15 == 8
}

/// Whether each item was there before and is there now.
#[derive(Default)]
struct Net(HashMap<Uuid, (bool, bool)>);
impl Net {
    fn now(&mut self, id: Uuid, was: bool, is: bool) {
        self.0.entry(id).or_insert((was, is)).1 = is;
    }
    fn follow(&mut self, d: &Delta) {
        for (ids, was, is) in [(&d.added, false, true), (&d.removed, true, false), (&d.changed, true, true)] {
            ids.iter().for_each(|id| self.now(*id, was, is));
        }
    }
    fn delta(self, from: u64, to: u64) -> Delta {
        let mut d = Delta { from, to, ..Delta::default() };
        for (id, state) in self.0 {
            match state {
                (false, true) => d.added.push(id),
                (true, false) => d.removed.push(id),
                (true, true) => d.changed.push(id),
                (false, false) => {}
            }
        }
        [&mut d.added, &mut d.removed, &mut d.changed].into_iter().for_each(|ids| ids.sort_unstable());
        d
    }
}

impl Delta {
    /// From what `kb_changes` gives since `from`, if that is all that happened.
    pub(crate) fn read(log: &Value, from: u64) -> Option<Self> {
        let to = log["revision"].as_u64()?;
        let rows = log["changes"].as_array()?;
        // One step after the other up to now: a long list is cut off.
        if log["lost"] != false || to < from || !rows.iter().map(|c| c["revision"].as_u64()).eq((from + 1..=to).map(Some)) {
            return None;
        }
        let mut net = Net::default();
        for c in rows {
            for (kind, was, is) in [("created", false, true), ("modified", true, true), ("deleted", true, false)] {
                for id in c[kind].as_array()? {
                    net.now(super::uuid_words(id.as_str()?)?, was, is);
                }
            }
        }
        Some(net.delta(from, to))
    }
    /// How many items it names.
    pub(crate) fn len(&self) -> usize {
        self.added.len() + self.removed.len() + self.changed.len()
    }
    /// The items that are there now and are new or others than they were.
    pub(crate) fn there(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.added.iter().chain(&self.changed).copied()
    }
    /// Every item that it names.
    pub(crate) fn touched(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.there().chain(self.removed.iter().copied())
    }
    pub(crate) fn touches(&self, id: Uuid) -> bool {
        [&self.added, &self.removed, &self.changed].iter().any(|ids| ids.binary_search(&id).is_ok())
    }
    /// The same for an id as a file has it. True for one that cannot be read.
    pub(crate) fn touches_text(&self, id: &str) -> bool {
        super::uuid_words(id).is_none_or(|id| self.touches(id))
    }
    /// Whether it is about items alone: no section of the file, and no stamp of KiCad 5, which is another number in the
    /// scene.
    pub(crate) fn plain(&self) -> bool {
        self.touched().all(|id| !is_section(id) && id.0 != 0)
    }
    /// Whether it made or changed something that no scene shows and that begins with this word.
    pub(crate) fn made(&self, head: &str) -> bool {
        self.undrawn.iter().any(|(_, h)| h == head)
    }
}

/// The last steps of a document as they were read, each from where the one before it ended.
#[derive(Clone, Default)]
pub(super) struct Deltas {
    /// Up to where it goes, once the document was read.
    at: Option<u64>,
    steps: VecDeque<Arc<Delta>>,
}
impl Deltas {
    pub(super) fn at(&self) -> Option<u64> {
        self.at
    }
    /// The next step of a document of `items` items.
    pub(super) fn push(&mut self, step: Delta, items: usize) {
        if self.at != Some(step.from) {
            self.steps.clear();
        }
        self.at = Some(step.to);
        self.steps.push_back(Arc::new(step));
        // To go through more than there are items costs as much as to make a thing anew.
        let mut named: usize = self.steps.iter().map(|d| d.len() + 1).sum();
        while named > items && self.steps.len() > 1 {
            named -= self.steps.pop_front().map_or(0, |d| d.len() + 1);
        }
    }
    /// What happened up to this revision cannot be told.
    pub(super) fn lose(&mut self, rev: u64) {
        self.steps.clear();
        self.at = Some(rev);
    }
    /// All since a revision that was read, as one.
    pub(super) fn since(&self, from: u64) -> Option<Arc<Delta>> {
        let to = self.at?;
        if from == to {
            return Some(Arc::new(Delta { from, to, ..Delta::default() }));
        }
        let first = self.steps.iter().position(|d| d.from == from)?;
        if first + 1 == self.steps.len() {
            return self.steps.back().cloned();
        }
        let (mut net, mut heads) = (Net::default(), HashMap::new());
        let mut nets = Some(std::collections::BTreeSet::<u64>::new());
        for d in self.steps.iter().skip(first) {
            net.follow(d);
            heads.extend(d.undrawn.iter().cloned());
            nets = nets.zip(d.nets.as_ref()).map(|(mut all, more)| {
                all.extend(more.iter().copied());
                all
            });
        }
        let mut all = net.delta(from, to);
        all.undrawn = all.there().filter_map(|id| Some((id, heads.remove(&id)?))).collect();
        all.nets = nets.map(|nets| nets.into_iter().collect());
        Some(Arc::new(all))
    }
}

impl super::Doc {
    /// What happened from the last reading to this revision, if the engine can tell and there is anything.
    pub(super) fn step_to(&self, rev: u64) -> Option<Delta> {
        let from = self.deltas.at().filter(|at| *at < rev)?;
        self.asked(from).filter(|d| d.to == rev)
    }
    fn asked(&self, from: u64) -> Option<Delta> {
        let log = super::json_result(|p, n, r| unsafe { super::api().kb_changes(self.h, from, 4096, p, n, r) }).ok()?;
        Delta::read(&log, from)
    }
    /// The items were read at this revision, and `step` led there.
    pub(super) fn note_step(&mut self, rev: u64, step: Option<Delta>) {
        if self.deltas.at() == Some(rev) {
            return;
        }
        match step {
            Some(step) => {
                let step = self.with_heads(step);
                self.deltas.push(step, self.items.len());
            }
            None => self.deltas.lose(rev),
        }
    }
    /// With what is known only of the document as it was read: a step that leads to this revision.
    fn with_heads(&self, mut step: Delta) -> Delta {
        step.undrawn = step.there().filter(|id| !is_section(*id) && !self.draws(*id)).filter_map(|id| Some((id, self.head_of(id)?))).collect();
        step
    }
    fn draws(&self, id: Uuid) -> bool {
        self.stable.get(&id).and_then(|id| self.index.get(id)).is_some_and(|&i| self.items[i].kind != 0)
    }
    /// The word that the text of an item begins with.
    fn head_of(&self, (hi, lo): Uuid) -> Option<String> {
        let text = super::read(1024, |p, n, r| unsafe { super::api().kb_item_sexpr(self.h, 0, hi, lo, p, n, r) }).ok()?;
        let word = text.strip_prefix(b"(")?.split(|c| c.is_ascii_whitespace() || *c == b'(' || *c == b')').next()?;
        String::from_utf8(word.to_vec()).ok()
    }
    /// What changed since an earlier revision: as it was read, or as the engine has it when nobody read it then.
    pub(super) fn delta_since(&self, from: u64) -> Option<Arc<Delta>> {
        if self.deltas.at() != Some(self.rev) {
            return None;
        }
        self.deltas.since(from).or_else(|| self.asked(from).filter(|d| d.to == self.rev).map(|d| Arc::new(self.with_heads(d))))
    }
}

#[cfg(test)]
#[path = "delta_tests.rs"]
mod tests;
