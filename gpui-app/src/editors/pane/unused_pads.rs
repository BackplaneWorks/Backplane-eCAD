//! Remove Unused Pads: the form for `engine/unused_pads.rs`.
use super::*;
use crate::engine::unused_pads::{KEY, Keep, Ring};

const WHAT: &str = "Unused layers";
const REMOVE: &str = "take the copper off";
const RESTORE: &str = "have copper on all layers again";
const OUTER: &str = "Keep it on the first and last layer";
const VIAS: &str = "Vias";
const PADS: &str = "Pads with a hole";
const ONLY: &str = "Only what is selected";

#[derive(Default)]
pub(super) struct Unused {
    rings: Vec<Ring>,
    changes: Vec<(u64, String, String)>,
}
impl Unused {
    pub(super) fn read(doc: &mut crate::engine::Document) -> Result<Self, String> {
        Ok(Self { rings: doc.rings()?, changes: vec![] })
    }
}
fn chosen(selected: &BTreeSet<u64>, r: &Ring) -> bool {
    selected.contains(&r.item) || r.pad != 0 && selected.contains(&r.pad)
}

impl Form {
    pub(super) fn has_zones(&self) -> bool {
        self.lines.iter().any(|l| l.class == Class::Zone)
    }
    pub(super) fn lay_out_unused(&mut self) {
        self.head("Where nothing joins a via or a pad");
        self.one(WHAT, REMOVE, [RESTORE.to_owned()]);
        // Without it a pad may not be solderable, so KiCad starts with it on.
        self.tick(OUTER, true);
        self.head("Which ones");
        self.tick(VIAS, true);
        self.tick(PADS, true);
        // Also when nothing of it can change: that must not come to mean the whole board.
        self.tick(ONLY, !self.selected.is_empty());
    }
    /// What this changes, in words. Keeps the changes.
    pub(super) fn unused_outcome(&mut self) -> Result<String, String> {
        self.unused.changes.clear();
        let (vias, pads, only) = (self.is(VIAS), self.is(PADS), self.is(ONLY));
        if !vias && !pads {
            return Err("Tick vias, pads or both".into());
        }
        let to = if self.chosen(WHAT).is_some() { Keep::All } else if self.is(OUTER) { Keep::Outer } else { Keep::Joined };
        let meant = |r: &&Ring| if r.pad == 0 { vias } else { pads } && (!only || chosen(&self.selected, r));
        let all: Vec<Ring> = self.unused.rings.iter().filter(meant).copied().collect();
        let new: Vec<&Ring> = all.iter().filter(|r| r.keep != Some(to)).collect();
        if all.is_empty() {
            return Err(if only { "Nothing selected has a layer to go without" } else { "Nothing here has a layer to go without" }.into());
        }
        if new.is_empty() {
            return Err("They are all like this already".into());
        }
        // A whole footprint is one change, a pad chosen by itself is its own.
        let mut ids = BTreeSet::new();
        for r in &new {
            let alone = only && r.pad != 0 && !self.selected.contains(&r.item);
            ids.insert(if alone { r.pad } else { r.item });
        }
        let count = |pad: bool| new.iter().filter(|r| (r.pad != 0) == pad).count();
        let parts = [(count(false), "via"), (count(true), "pad")];
        let parts: Vec<String> = parts.into_iter().filter(|p| p.0 > 0).map(|(n, one)| counted(n, one)).collect();
        let how = match to {
            Keep::All => "on all layers",
            Keep::Outer => "on the first and last layer and where something joins",
            Keep::Joined => "only where something joins",
        };
        let same = all.len() - new.len();
        let same = if same > 0 { format!(". {same} already so") } else { String::new() };
        let fill = if self.has_zones() { ". Then the zones are filled" } else { "" };
        let place = if only { "" } else { " on the whole board" };
        let said = format!("Changes {}{place}: copper {how}{same}{fill}", parts.join(" and "));
        self.unused.changes = ids.into_iter().map(|id| (id, KEY.to_owned(), to.word().to_owned())).collect();
        Ok(said)
    }
    pub(super) fn unused_edit(&self) -> Result<(Edit, String), String> {
        let said = self.outcome()?;
        Ok((Edit::SetProperties { changes: self.unused.changes.clone() }, said))
    }
}
pub(super) fn done(what: &str) -> String {
    let what = what.split(". Then the zones").next().unwrap_or(what);
    format!("{}. Run DRC", what.replacen("Changes", "Changed", 1))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{blank, set};
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn the_form_means_what_is_ticked() {
        let mut f = blank(Kind::Unused);
        let ring = |item, pad, keep| Ring { item, pad, keep };
        // A via as it was, one of the ends only, and a part with two pads.
        f.unused.rings = vec![ring(1, 0, Some(Keep::All)), ring(2, 0, None), ring(3, 91, Some(Keep::All)), ring(3, 92, Some(Keep::Outer))];
        f.lay_out_unused();
        let mut told = |to: &[(&str, &str)]| {
            to.iter().for_each(|(name, v)| set(&mut f, name, v));
            f.settle();
            let (edit, said) = f.edit()?;
            let Edit::SetProperties { changes } = edit else { panic!() };
            assert!(changes.iter().all(|c| c.1 == KEY && c.2 == changes[0].2));
            Ok::<_, String>((changes.iter().map(|c| c.0).collect::<Vec<_>>(), changes[0].2.clone(), said))
        };
        let (ids, word, said) = told(&[]).unwrap();
        assert_eq!((ids, word.as_str()), (vec![1, 2, 3], "keep outer"));
        assert_eq!(said, "Changes 2 vias and 1 pad on the whole board: copper on the first and last layer and where something joins. 1 already so");
        assert_eq!(done(&(said + ". Then the zones are filled")), "Changed 2 vias and 1 pad on the whole board: copper on the first and last layer and where something joins. 1 already so. Run DRC");
        assert_eq!(told(&[(OUTER, "no"), (VIAS, "no")]).unwrap().0, [3]);
        // What can go on the ends only has no copper between, so to restore it is a change.
        assert_eq!(told(&[(WHAT, RESTORE), (VIAS, "yes")]).unwrap().0, [2, 3]);
        assert!(told(&[(VIAS, "no"), (PADS, "no")]).is_err());
        assert_eq!(told(&[(VIAS, "yes"), (PADS, "yes"), (ONLY, "yes")]).unwrap_err(), "Nothing selected has a layer to go without");
        f.selected = [91, 1].into();
        set(&mut f, WHAT, REMOVE);
        f.settle();
        let Edit::SetProperties { changes } = f.edit().unwrap().0 else { panic!() };
        assert_eq!(changes.iter().map(|c| c.0).collect::<Vec<_>>(), [1, 91]);
        assert!(f.outcome().unwrap().starts_with("Changes 1 via and 1 pad: copper"));
        assert!(f.unused.rings.iter().filter(|r| chosen(&[3].into(), r)).count() == 2);
        // A selection without any such via or pad is not the whole board.
        let mut f = blank(Kind::Unused);
        (f.unused.rings, f.selected) = (vec![ring(1, 0, Some(Keep::All))], [7].into());
        f.lay_out_unused();
        f.settle();
        assert_eq!(f.edit().unwrap_err(), "Nothing selected has a layer to go without");
    }
}
