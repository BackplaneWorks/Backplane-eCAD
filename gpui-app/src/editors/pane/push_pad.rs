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

    pub(super) fn apply_swap_pad_nets(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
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
        let n = sheet.doc.swap_pad_nets(&pad_ids, include_connected)?;
        sheet.refresh()?;
        self.bulk = None;
        self.sync();
        self.message = Some(format!("Swapped nets on {n} item(s)"));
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
}
