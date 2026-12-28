//! Push Pad Properties dialog: the form for `engine/pad_tools.rs` (`pcbnew.PadTool.PushPadSettings`),
//! matching KiCad 17.4 `DIALOG_PUSH_PAD_PROPERTIES_BASE` (`dialog_push_pad_properties_base.cpp:26-42`,
//! `pad_tool.cpp:647-660`). All five filter checkboxes default to ON, and nothing is written until
//! the user confirms Apply (Cancel leaves the board untouched).

use super::*;
use crate::engine::PushPadFilter;

const SCOPE: &str = "Apply to";
const CURRENT_FP: &str = "Current footprint";
const IDENTICAL_FPS: &str = "Identical footprints";
const SHAPE: &str = "Pad shape";
const SIZE: &str = "Pad size";
const ORIENT: &str = "Pad orientation";
const LAYERS: &str = "Pad layers";
const TYPE: &str = "Pad type";

const CONNECTED: &str = "Connected pads";
const IGNORE_CONNECTED: &str = "Ignore connected pads";
const SWAP_ALL_CONNECTED: &str = "Swap all connected pads";

const GROUP_NAME: &str = "Name";
const GROUP_LOCKED: &str = "Locked";
const GROUP_LIB_ID: &str = "Design block link";
const GROUP_MEMBERS_HEAD: &str = "Members";

/// Net-highlight history matching KiCad 17.4 `BOARD_INSPECTION_TOOL`
/// (`pcbnew/tools/board_inspection_tool.cpp:2827-2962,3094-3115`):
/// tracks the currently visible net(s) (`active`), the remembered net(s) for `toggleNetHighlight`
/// (`current`), and the previous net(s) for `toggleLastNetHighlight` (`last`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::editors::pane) struct HighlightMemory {
    active: Vec<String>,
    current: Vec<String>,
    last: Vec<String>,
}

impl HighlightMemory {
    /// Highlight the net under the cursor (toggles off when clicking the already-active single net;
    /// clears `active` & `current` over empty space while remembering the previous active net(s)).
    pub(in crate::editors::pane) fn highlight_cursor(&mut self, net: Option<&str>) -> &[String] {
        match net {
            Some(n) if self.active.len() == 1 && self.active[0] == n => {
                self.last = std::mem::take(&mut self.active);
                self.current.clear();
            }
            Some(n) => {
                if !self.active.is_empty() {
                    self.last = std::mem::take(&mut self.active);
                }
                self.active = vec![n.to_owned()];
                self.current = self.active.clone();
            }
            None => {
                if !self.active.is_empty() {
                    self.last = std::mem::take(&mut self.active);
                }
                self.current.clear();
            }
        }
        &self.active
    }

    /// Highlight an explicit single net (e.g. Nets panel, Find, IPC), preserving previous active
    /// net(s) in `last`, or clear all history when `net` is `None`.
    pub(in crate::editors::pane) fn highlight_explicit(&mut self, net: Option<&str>) -> &[String] {
        match net {
            Some(n) => self.highlight_explicit_many(&[n.to_owned()]),
            None => {
                self.clear();
                &self.active
            }
        }
    }

    /// Highlight one or more explicit nets (e.g. `show_frame.rs` multi-net highlight),
    /// preserving any previous non-empty active net(s) in `last`. Compares set membership
    /// (ignoring order, matching `board_inspection_tool.cpp:2909,2949-2956`) before replacing
    /// `last`, while keeping the incoming order for panel display.
    pub(in crate::editors::pane) fn highlight_explicit_many(&mut self, nets: &[String]) -> &[String] {
        let mut next = Vec::with_capacity(nets.len());
        for n in nets {
            if !n.is_empty() && !next.contains(n) {
                next.push(n.clone());
            }
        }
        if next.is_empty() {
            self.clear();
        } else {
            let same_set = self.active.len() == next.len()
                && self.active.iter().all(|a| next.contains(a));
            if !same_set && !self.active.is_empty() {
                self.last = std::mem::take(&mut self.active);
            }
            self.active = next;
            self.current = self.active.clone();
        }
        &self.active
    }

    /// `pcbnew.EditorControl.toggleLastNetHighlight` (`board_inspection_tool.cpp:2949-2956`):
    /// swaps the currently visible highlight with `last` and sets `current` to the newly visible set.
    pub(in crate::editors::pane) fn toggle_last(&mut self) -> &[String] {
        let prev = std::mem::take(&mut self.active);
        self.active = std::mem::take(&mut self.last);
        self.current = self.active.clone();
        self.last = prev;
        &self.active
    }

    /// `pcbnew.EditorControl.toggleNetHighlight` (`board_inspection_tool.cpp:2957-2962`):
    /// turns the remembered `current` net highlight on when off, or off when on, preserving `current`.
    pub(in crate::editors::pane) fn toggle_current(&mut self) -> &[String] {
        let turn_on = self.active.is_empty() && !self.current.is_empty();
        self.active = if turn_on { self.current.clone() } else { Vec::new() };
        &self.active
    }

    /// `pcbnew.EditorControl.clearHighlight` (`board_inspection_tool.cpp:3094-3100`):
    /// clears visible highlight, `current`, and `last`.
    pub(in crate::editors::pane) fn clear(&mut self) {
        self.active.clear();
        self.current.clear();
        self.last.clear();
    }
}

impl Form {
    pub(super) fn lay_out_push_pad(&mut self) {
        self.one(SCOPE, CURRENT_FP, [IDENTICAL_FPS.to_owned()]);
        self.tick(SHAPE, true);
        self.tick(SIZE, true);
        self.tick(ORIENT, true);
        self.tick(LAYERS, true);
        self.tick(TYPE, true);
    }

    pub(super) fn push_pad_filter(&self) -> PushPadFilter {
        PushPadFilter {
            same_footprints: self.chosen(SCOPE) == Some(IDENTICAL_FPS),
            match_shape: self.is(SHAPE),
            match_size: self.is(SIZE),
            match_orient: self.is(ORIENT),
            match_layers: self.is(LAYERS),
            match_type: self.is(TYPE),
        }
    }

    pub(super) fn push_pad_said(&self) -> String {
        let f = self.push_pad_filter();
        let scope = if f.same_footprints {
            "matching pads on identical footprints"
        } else {
            "matching pads on this footprint"
        };
        let mut req = Vec::new();
        if f.match_shape {
            req.push("shape");
        }
        if f.match_size {
            req.push("size");
        }
        if f.match_orient {
            req.push("orientation");
        }
        if f.match_layers {
            req.push("layers");
        }
        if f.match_type {
            req.push("type");
        }
        if req.is_empty() {
            format!("Pushes pad settings to all {scope}")
        } else {
            format!("Pushes pad settings to {scope} (matching {})", req.join(", "))
        }
    }

    pub(super) fn lay_out_swap_pad_nets(&mut self) {
        self.one(CONNECTED, IGNORE_CONNECTED, [SWAP_ALL_CONNECTED.to_owned()]);
    }

    pub(super) fn swap_include_connected_pads(&self) -> bool {
        self.chosen(CONNECTED) == Some(SWAP_ALL_CONNECTED)
    }

    pub(super) fn swap_pad_nets_said(&self) -> String {
        let list = if self.swap_connected.is_empty() {
            String::new()
        } else {
            format!(" ({})", self.swap_connected.join(", "))
        };
        if self.swap_include_connected_pads() {
            format!("Swaps selected pads, connected copper, and connected pads{list}")
        } else {
            format!("Swaps selected pads and connected copper; ignores connected pads{list}")
        }
    }

    pub(super) fn lay_out_group_props(&mut self, info: &crate::engine::GroupPropertiesInfo, is_board: bool) {
        self.text(GROUP_NAME, info.name.clone());
        if is_board {
            self.tick(GROUP_LOCKED, info.locked);
        }
        self.text(GROUP_LIB_ID, info.lib_id.clone());
        if !info.members.is_empty() {
            self.head(GROUP_MEMBERS_HEAD);
            for (idx, (_, label)) in info.members.iter().enumerate() {
                self.tick(format!("{}. {label}", idx + 1), true);
            }
        }
    }

    fn group_props_kept_members(&self) -> Vec<String> {
        let Some((info, _)) = &self.group_props else { return vec![] };
        info.members
            .iter()
            .enumerate()
            .filter_map(|(idx, (uuid, label))| {
                self.is(&format!("{}. {label}", idx + 1)).then(|| uuid.clone())
            })
            .collect()
    }

    pub(super) fn group_props_said(&self) -> Result<String, String> {
        let Some((info, is_board)) = &self.group_props else {
            return Err("Group Properties: no group loaded".into());
        };
        let kept = self.group_props_kept_members().len();
        if kept == 0 {
            return Ok("Removes all members and deletes the empty group".into());
        }
        let name = self.typed(GROUP_NAME).unwrap_or("");
        let display = if name.is_empty() { "(unnamed)" } else { name };
        let lock_note = if *is_board && self.is(GROUP_LOCKED) { ", locked" } else { "" };
        Ok(format!(
            "Group {display}{lock_note} ({kept}/{} member{})",
            info.members.len(),
            if info.members.len() == 1 { "" } else { "s" }
        ))
    }
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn open_push_pad(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Push Pad Settings is available on boards only".into());
        }
        let (sheet, _) = self.picked()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first".into());
        }
        // Validate exact original selection size before opening so Cancel never mutates selection
        // (`pad_tool.cpp:633-641`).
        if sheet.tools.selection.len() != 1 {
            return Err("Push Pad Settings: select a single pad".into());
        }
        let pad_id = *sheet.tools.selection.iter().next().unwrap();
        if !crate::engine::is_pad(pad_id) {
            return Err("Push Pad Settings: select a single pad".into());
        }
        let mut form = Form::new(Kind::PushPad, sheet.doc.path().to_owned(), sheet.doc.revision());
        form.selected.insert(pad_id);
        form.push_pad_mark = Some(sheet.doc.mark());
        form.lay_out_push_pad();
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_push_pad(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let filter = form.push_pad_filter();
        let path = form.path.clone();
        let opened_mark = form.push_pad_mark;
        let Some(&pad_id) = form.selected.iter().next() else {
            return Err("Push Pad Settings: select a single pad".into());
        };
        let (sheet, sel_filter) = self.picked()?;
        if sheet.doc.path() != path {
            return Err("Another document is open now. Close this and open it again".into());
        }
        // Catch up under the person's turn so whole-board replacements (which can reuse revision
        // numbers) update `doc.mark()` before we compare against `opened_mark`.
        {
            let _turn = sheet.doc.turn()?;
            if opened_mark.is_some_and(|m| m != sheet.doc.mark()) {
                return Err("The document changed since this dialog opened. Close it and open it again".into());
            }
        }
        sheet.leave_locked(sel_filter)?;
        let n = sheet.doc.push_pad_settings_from(pad_id, filter)?;
        sheet.refresh()?;
        self.bulk = None;
        self.sync();
        self.message = Some(format!("Pushed pad settings to {n} pad(s)"));
        Ok(())
    }

    pub(in crate::editors::pane) fn run_swap_pad_nets(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Swap Pad Nets is available on boards only".into());
        }
        let (sheet, _) = self.picked()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first".into());
        }
        let pad_ids = sheet.tools.ordered();
        if pad_ids.len() < 2 || !pad_ids.iter().all(|&id| crate::engine::is_pad(id)) {
            return Err("Swap Pad Nets: select at least two pads".into());
        }
        // Check for conflicting nets BEFORE prompting (`edit_tool_move_fct.cpp:336-385`).
        let connected = sheet.doc.inspect_swap_pad_nets(&pad_ids)?;
        if connected.is_empty() {
            let n = sheet.doc.swap_pad_nets(&pad_ids, false)?;
            if n == 0 {
                self.message = Some("Selected pads already share the same net".into());
            } else {
                sheet.refresh()?;
                self.sync();
                self.message = Some(format!("Swapped nets on {n} item(s)"));
            }
            return Ok(());
        }
        let mut form = Form::new(Kind::SwapPadNets, sheet.doc.path().to_owned(), sheet.doc.revision());
        form.swap_pad_ids = pad_ids;
        form.swap_connected = connected;
        form.push_pad_mark = Some(sheet.doc.mark());
        form.lay_out_swap_pad_nets();
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(in crate::editors::pane) fn run_swap_gate_nets(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Swap Gate Nets is available on boards only".into());
        }
        let (sheet, _) = self.picked()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first".into());
        }
        let pad_ids = sheet.tools.ordered();
        if pad_ids.len() < 2 || !pad_ids.iter().all(|&id| crate::engine::is_pad(id)) {
            return Err("Gate swapping must be performed on pads within one multi-gate footprint.".into());
        }
        let connected = sheet.doc.inspect_swap_gate_nets(&pad_ids)?;
        if connected.is_empty() {
            let n = sheet.doc.swap_gate_nets(&pad_ids, false)?;
            sheet.refresh()?;
            self.sync();
            self.message = Some(if n == 0 {
                "Selected gates already have identical nets".into()
            } else {
                format!("Swapped gate nets on {n} item(s)")
            });
            return Ok(());
        }
        let mut form = Form::new(Kind::SwapGateNets, sheet.doc.path().to_owned(), sheet.doc.revision());
        form.push_pad_mark = Some(sheet.doc.mark());
        form.swap_pad_ids = pad_ids;
        form.swap_connected = connected;
        form.lay_out_swap_pad_nets();
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_swap_pad_nets(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let is_gate = form.kind == Kind::SwapGateNets;
        let include_connected = form.swap_include_connected_pads();
        let path = form.path.clone();
        let opened_mark = form.push_pad_mark;
        let pad_ids = form.swap_pad_ids.clone();
        let (sheet, _) = self.picked()?;
        if sheet.doc.path() != path {
            return Err("Another document is open now. Close this and open it again".into());
        }
        {
            let _turn = sheet.doc.turn()?;
            if opened_mark.is_some_and(|m| m != sheet.doc.mark()) {
                return Err("The document changed since this dialog opened. Close it and open it again".into());
            }
        }
        let n = if is_gate {
            sheet.doc.swap_gate_nets(&pad_ids, include_connected)?
        } else {
            sheet.doc.swap_pad_nets(&pad_ids, include_connected)?
        };
        sheet.refresh()?;
        self.bulk = None;
        self.sync();
        self.message = Some(if is_gate {
            format!("Swapped gate nets on {n} item(s)")
        } else {
            format!("Swapped nets on {n} item(s)")
        });
        Ok(())
    }

    pub(in crate::editors::pane) fn open_group_props(&mut self) -> Result<(), String> {
        let is_board = self.mode() == EditorMode::Pcb;
        let (sheet, _) = self.picked()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first".into());
        }
        let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
        let entered = sheet.entered_group;
        let info = sheet.doc.inspect_group_properties(&ids, entered)?;
        let mut form = Form::new(Kind::GroupProperties, sheet.doc.path().to_owned(), sheet.doc.revision());
        form.push_pad_mark = Some(sheet.doc.mark());
        form.lay_out_group_props(&info, is_board);
        form.group_props = Some((info, is_board));
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_group_props(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let Some((info, is_board)) = form.group_props.clone() else {
            return Err("Group Properties: no group loaded".into());
        };
        let name = form.typed(GROUP_NAME).unwrap_or("").to_owned();
        let locked = if is_board { Some(form.is(GROUP_LOCKED)) } else { None };
        let lib_id = form.typed(GROUP_LIB_ID).unwrap_or("").to_owned();
        let kept = form.group_props_kept_members();
        let path = form.path.clone();
        let opened_mark = form.push_pad_mark;
        let (sheet, _) = self.picked()?;
        if sheet.doc.path() != path {
            return Err("Another document is open now. Close this and open it again".into());
        }
        {
            let _turn = sheet.doc.turn()?;
            if opened_mark.is_some_and(|m| m != sheet.doc.mark()) {
                return Err("The document changed since this dialog opened. Close it and open it again".into());
            }
        }
        let made = sheet.doc.edit_group_properties(&info.uuid, &name, locked, &lib_id, Some(&kept))?;
        sheet.refresh()?;
        // Reselect the edited group (`dialog_group_properties.cpp:121`), or clear if deleted.
        sheet.tools.selection.clear();
        if !kept.is_empty() {
            if let Some(&gid) = made.first() {
                let members = sheet.doc.group_leaves(&[gid]).unwrap_or_default();
                if members.is_empty() {
                    sheet.tools.selection.insert(gid);
                } else {
                    sheet.tools.selection.extend(members);
                }
            }
        }
        self.bulk = None;
        self.sync();
        self.message = Some(if kept.is_empty() {
            "Removed all group members and deleted group".into()
        } else if name.is_empty() {
            "Updated group properties".into()
        } else {
            format!("Updated group '{name}'")
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{blank, set};
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn push_pad_form_defaults_all_five_filters_on_and_tracks_scope() {
        let mut f = blank(Kind::PushPad);
        f.lay_out_push_pad();
        assert_eq!(f.push_pad_filter(), PushPadFilter::kicad_default());
        assert!(!f.push_pad_filter().same_footprints);
        assert!(f.push_pad_filter().match_shape);
        assert!(f.push_pad_filter().match_size);
        assert!(f.push_pad_filter().match_orient);
        assert!(f.push_pad_filter().match_layers);
        assert!(f.push_pad_filter().match_type);

        set(&mut f, SCOPE, IDENTICAL_FPS);
        set(&mut f, SIZE, "no");
        let got = f.push_pad_filter();
        assert!(got.same_footprints);
        assert!(!got.match_size);
        assert!(got.match_shape && got.match_orient && got.match_layers && got.match_type);
        f.settle();
        assert!(f.outcome().unwrap().contains("identical footprints"));
    }

    #[test]
    fn swap_pad_nets_form_defaults_to_ignore_and_lists_connected_pads() {
        let mut f = blank(Kind::SwapPadNets);
        f.swap_connected = vec!["R2:1".into()];
        f.lay_out_swap_pad_nets();
        assert!(!f.swap_include_connected_pads());
        f.settle();
        assert!(f.outcome().unwrap().contains("ignores connected pads (R2:1)"));
        set(&mut f, CONNECTED, SWAP_ALL_CONNECTED);
        assert!(f.swap_include_connected_pads());
        f.settle();
        assert!(f.outcome().unwrap().contains("and connected pads (R2:1)"));
    }

    #[test]
    fn group_properties_form_hides_locked_on_schematic_and_tracks_members() {
        let info = crate::engine::GroupPropertiesInfo {
            uuid: "g1".into(),
            name: "Power".into(),
            locked: true,
            lib_id: "Blocks:PSU".into(),
            members: vec![
                ("m1".into(), "footprint (m1)".into()),
                ("m2".into(), "segment (m2)".into()),
            ],
        };
        // PCB form includes Locked checkbox and all members initially ticked.
        let mut pcb = blank(Kind::GroupProperties);
        pcb.lay_out_group_props(&info, true);
        pcb.group_props = Some((info.clone(), true));
        assert!(pcb.fields.iter().any(|f| f.name == GROUP_LOCKED));
        assert!(pcb.is(GROUP_LOCKED));
        assert_eq!(pcb.group_props_kept_members(), vec!["m1", "m2"]);
        pcb.settle();
        assert!(pcb.outcome().unwrap().contains("Group Power, locked (2/2 members)"));

        // Unchecking a member drops it from kept_members.
        set(&mut pcb, "2. segment (m2)", "no");
        assert_eq!(pcb.group_props_kept_members(), vec!["m1"]);
        pcb.settle();
        assert!(pcb.outcome().unwrap().contains("(1/2 members)"));

        // Schematic form hides Locked checkbox (`dialog_group_properties.cpp:50`).
        let mut sch = blank(Kind::GroupProperties);
        sch.lay_out_group_props(&info, false);
        sch.group_props = Some((info, false));
        assert!(!sch.fields.iter().any(|f| f.name == GROUP_LOCKED));
        sch.settle();
        assert!(sch.outcome().unwrap().contains("Group Power (2/2 members)"));
    }

    #[test]
    fn highlight_memory_matches_kicad_toggle_last_toggle_current_and_clear() {
        let mut h = HighlightMemory::default();
        // Highlight A, then B -> active=[B], current=[B], last=[A].
        assert_eq!(h.highlight_cursor(Some("A")), ["A"]);
        assert_eq!(h.highlight_cursor(Some("B")), ["B"]);
        // Toggle off (Alt+`) -> active=[], current=[B], last=[A].
        assert!(h.toggle_current().is_empty());
        // Toggle Last twice -> [A] (swaps visible empty with last A), then [] (swaps A with empty).
        assert_eq!(h.toggle_last(), ["A"]);
        assert!(h.toggle_last().is_empty());
        // Toggle Last again restores A; Toggle Current turns off and back on.
        assert_eq!(h.toggle_last(), ["A"]);
        assert!(h.toggle_current().is_empty());
        assert_eq!(h.toggle_current(), ["A"]);
        // Find -> net B updates memory so toggleNetHighlight twice restores B, and Last restores A.
        assert_eq!(h.highlight_explicit(Some("B")), ["B"]);
        assert!(h.toggle_current().is_empty());
        assert_eq!(h.toggle_current(), ["B"]);
        assert_eq!(h.toggle_last(), ["A"]);
        // Multi-net highlight (e.g. show_frame) preserves previous net in last and toggles whole set;
        // repeating the same net set in a different order ([C,B] after [B,C]) does NOT overwrite last.
        assert_eq!(h.highlight_explicit_many(&["B".into(), "C".into()]), ["B", "C"]);
        assert_eq!(h.highlight_explicit_many(&["C".into(), "B".into()]), ["C", "B"]);
        assert!(h.toggle_current().is_empty());
        assert_eq!(h.toggle_current(), ["C", "B"]);
        assert_eq!(h.toggle_last(), ["A"]);
        assert_eq!(h.toggle_last(), ["C", "B"]);
        // Clear (~) wipes both current and last.
        h.clear();
        assert!(h.toggle_current().is_empty());
        assert!(h.toggle_last().is_empty());
    }
}
