//! Which side panels are docked. As in `KiCad`'s embedded editors the drawing keeps most of the pane: the least needed
//! panel goes first and comes back last, and one that the person opened is theirs until the pane is closed.
//! Without a docked place a panel can still be opened over the drawing.
use super::KicadBloodPane;

const RAIL: f32 = 44.;
const TREE: f32 = 216.;
const INSPECTOR: f32 = 248.;
/// `EDA_BASE_FRAME::EmbedAutoPanels`, in whole pixels.
fn share(width: f32) -> f32 {
    (width * 6. / 10.).floor()
}
/// What the drawing needs beside panels that the person opened.
const LEAST: f32 = 360.;
/// Panes beside each other leave this much more room to their drawings.
const BESIDE: f32 = 200.;

/// The hierarchy and the column with layers, properties and the filter.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Sides {
    pub tree: bool,
    pub inspector: bool,
}

/// Those of `open` that are docked in a pane of this width. `own` are the person's.
pub(super) fn docked(width: f32, open: Sides, own: Sides, split: bool, rail: bool) -> Sides {
    let mut now = open;
    let rail_w = if rail { RAIL } else { 0. };
    let canvas = |s: Sides| width - rail_w - if s.tree { TREE } else { 0. } - if s.inspector { INSPECTOR } else { 0. };
    let beside = if split { BESIDE } else { 0. };
    let enough = |s: Sides| canvas(s) >= share(width).max(LEAST + beside);
    if !enough(now) && !own.tree {
        now.tree = false;
    }
    if !enough(now) && !own.inspector {
        now.inspector = false;
    }
    if canvas(now) < LEAST {
        now.tree = false;
    }
    if canvas(now) < LEAST {
        now.inspector = false;
    }
    now
}

impl KicadBloodPane {
    pub(super) fn docked_sides(&self, schematic: bool, editing: bool) -> Sides {
        let open = Sides { tree: schematic && self.hierarchy.sidebar_open, inspector: editing };
        docked(self.pane_width.get(), open, self.own_sides, self.group.is_split(), editing && self.chrome.side_toolbars)
    }
    /// The hierarchy, in its place or over the drawing.
    pub(super) fn toggle_tree(&mut self) {
        if self.docked_sides(true, true).tree {
            self.hierarchy.sidebar_open = false;
            return;
        }
        self.hierarchy.sidebar_open = true;
        self.own_sides.tree = true;
        let floats = !self.docked_sides(true, true).tree;
        self.compact_inspector &= !floats;
        self.compact_tree = floats && !self.compact_tree;
    }
    /// Layers and properties where they are not docked.
    pub(super) fn toggle_inspector(&mut self, schematic: bool) {
        self.own_sides.inspector = true;
        let floats = !self.docked_sides(schematic, true).inspector;
        self.compact_tree &= !floats;
        self.compact_inspector = floats && !self.compact_inspector;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    const BOTH: Sides = Sides { tree: true, inspector: true };
    const NONE: Sides = Sides { tree: false, inspector: false };
    const TREE_ONLY: Sides = Sides { tree: true, inspector: false };
    const SIDE_ONLY: Sides = Sides { tree: false, inspector: true };

    #[test]
    fn the_drawing_keeps_its_share_and_the_hierarchy_goes_first() {
        let at = |w| docked(w, BOTH, NONE, false, true);
        assert_eq!([1600., 1268., 1267., 728., 727., 300.].map(at), [BOTH, BOTH, SIDE_ONLY, SIDE_ONLY, NONE, NONE]);
        // Alone the hierarchy has the room of both.
        assert_eq!([648., 647.].map(|w| docked(w, TREE_ONLY, NONE, false, true)), [TREE_ONLY, NONE]);
        for w in (200..2000).map(|w| w as f32) {
            let s = at(w);
            let used = RAIL + if s.tree { TREE } else { 0. } + if s.inspector { INSPECTOR } else { 0. };
            assert!(s == NONE || w - used >= share(w), "{w}");
        }
    }

    #[test]
    fn what_the_person_opened_stays_while_the_drawing_can_be_used() {
        assert_eq!([869., 867.].map(|w| docked(w, BOTH, BOTH, false, true)), [BOTH, SIDE_ONLY]);
        assert_eq!([653., 651.].map(|w| docked(w, BOTH, BOTH, false, true)), [SIDE_ONLY, NONE]);
        // The other one makes room for it.
        assert_eq!(docked(1000., BOTH, TREE_ONLY, false, true), TREE_ONLY);
        // Closed ones stay closed.
        assert_eq!(docked(1600., SIDE_ONLY, BOTH, false, true), SIDE_ONLY);
    }

    #[test]
    fn panes_beside_each_other_leave_more_room() {
        assert_eq!([851., 853.].map(|w| docked(w, SIDE_ONLY, NONE, true, true)), [NONE, SIDE_ONLY]);
        assert_eq!(docked(700., SIDE_ONLY, SIDE_ONLY, true, true), SIDE_ONLY);
    }

    #[test]
    fn hiding_the_tool_rail_frees_width_for_docking() {
        // At 700 px unsplit: 700 - 44 - 248 = 408 < 420 (60%) with rail,
        // but 700 - 248 = 452 >= 420 when SetChrome hides side_toolbars.
        assert_eq!(docked(700., SIDE_ONLY, NONE, false, true), NONE);
        assert_eq!(docked(700., SIDE_ONLY, NONE, false, false), SIDE_ONLY);
    }
}
