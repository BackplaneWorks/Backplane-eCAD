//! Nets whose missing connections are not shown: KiCad's Hide Net in Ratsnest, and the eyes in its list of nets.
use super::*;
use std::collections::BTreeSet;

/// What to do with the lines of nets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lines {
    /// Those of the selection.
    Hide,
    Show,
    ShowAll,
    /// All but those of the selection.
    HideOthers,
}

fn after(how: Lines, mut hidden: BTreeSet<String>, named: BTreeSet<String>, all: impl Iterator<Item = String>) -> BTreeSet<String> {
    match how {
        Lines::Hide => hidden.extend(named),
        Lines::Show => hidden.retain(|n| !named.contains(n)),
        Lines::ShowAll => hidden.clear(),
        Lines::HideOthers => return all.filter(|n| !named.contains(n)).collect(),
    }
    hidden
}

impl Sheet {
    /// The nets of the tracks, vias, pads, zones and copper shapes in the selection. Footprints have none of their own.
    fn chosen_nets(&mut self) -> Result<BTreeSet<String>, String> {
        let ids: Vec<u64> = self.tools.selection.iter().copied().collect();
        ids.into_iter().filter_map(|id| self.doc.class_net(id).transpose()).collect()
    }
    fn hide_nets(&mut self, how: Lines, named: BTreeSet<String>) -> Result<(), String> {
        let all = self.doc.nets()?.into_iter().map(|n| n.0);
        self.hidden_nets = after(how, std::mem::take(&mut self.hidden_nets), named, all);
        // The lines of what is in the hand are found again too.
        self.carried = None;
        self.show_unrouted(Default::default());
        self.show_guides()
    }
}
impl KicadBloodPane {
    pub(super) fn hide_chosen_nets(&mut self, how: Lines) -> Result<(), String> {
        let sheet = self.board()?.0;
        let named = if how == Lines::ShowAll { Default::default() } else { sheet.chosen_nets()? };
        if named.is_empty() && how != Lines::ShowAll {
            return Err("Select a pad, a track, a via or a zone with a net first".into());
        }
        let said = named.iter().map(|n| crate::engine::net_shown(n)).collect::<Vec<_>>().join(", ");
        sheet.hide_nets(how, named)?;
        self.message = Some(match how {
            Lines::Hide => format!("The ratsnest of {said} is hidden"),
            Lines::Show => format!("The ratsnest of {said} is shown"),
            Lines::ShowAll => "The ratsnest of all nets is shown".into(),
            Lines::HideOthers => format!("Only the ratsnest of {said} is shown"),
        });
        self.mark_hidden_nets();
        Ok(())
    }
    /// The eye beside a net in the list.
    pub(super) fn turn_net(&mut self, net: &str) -> Result<(), String> {
        let sheet = self.board()?.0;
        let how = if sheet.hidden_nets.contains(net) { Lines::Show } else { Lines::Hide };
        sheet.hide_nets(how, BTreeSet::from([net.to_owned()]))?;
        self.mark_hidden_nets();
        Ok(())
    }
    /// Says in the list of nets which of them are hidden. Sheets have no ratsnest.
    pub(super) fn mark_hidden_nets(&mut self) {
        let mode = self.mode();
        let hidden = self.sheets.get(&mode).filter(|_| mode == EditorMode::Pcb).map(|s| &s.hidden_nets);
        for net in &mut self.ui.layers.nets {
            net.hidden = hidden.map(|h| h.contains(&net.name));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Lines, after};
    use std::collections::BTreeSet;

    #[test]
    fn nets_are_hidden_and_shown_by_themselves_or_all_but_them() {
        let set = |names: &str| -> BTreeSet<String> { names.split_whitespace().map(str::to_owned).collect() };
        let run = |how, hidden, named| after(how, set(hidden), set(named), set("A B C D").into_iter());
        assert_eq!(run(Lines::Hide, "A", "A C"), set("A C"));
        assert_eq!(run(Lines::Show, "A B", "B D"), set("A"));
        assert_eq!(run(Lines::ShowAll, "A B", ""), set(""));
        // What was hidden before does not matter then, as in KiCad.
        assert_eq!(run(Lines::HideOthers, "B", "B"), set("A C D"));
    }
}
