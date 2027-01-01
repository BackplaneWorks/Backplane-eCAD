//! Commands for tracks and vias that are there already, for the sizes and the layer of the next
//! ones, and for locking. What a key steps through is KiCad's: the net class first, then the sizes
//! from Board Setup.
use super::*;
use crate::editors::tools::{Span, ViaSpans};
use crate::engine::Reach;
use std::collections::BTreeSet;

/// The sizes in Board Setup for a setting, after those of the default net class.
pub(super) fn sizes(board: &Path, setting: &str) -> (Option<Vec<f64>>, Vec<Vec<f64>>) {
    let keys: &[&str] = match setting {
        "Track width" => &["track_width"],
        "Via size" => &["via_diameter", "via_drill"],
        _ => &["diff_pair_width", "diff_pair_gap"],
    };
    let project = std::fs::read(board.with_extension("kicad_pro")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let classes = project.as_ref().and_then(|p| p.pointer("/net_settings/classes")).and_then(|c| c.as_array());
    let default = classes.and_then(|c| c.iter().find(|c| c["name"] == "Default"));
    let class = default.and_then(|c| keys.iter().map(|k| c[*k].as_f64().filter(|v| *v > 0.)).collect());
    (class, board_setup::sizes(board, setting))
}

/// The next of the board's own sizes after `now`, round and round.
fn turn(all: &[Vec<f64>], now: Option<&[f64]>, up: bool) -> Option<Vec<f64>> {
    let same = |s: &[f64], t: &[f64]| s.iter().zip(t).all(|(a, b)| (a - b).abs() < 1e-6);
    let i = now.and_then(|now| all.iter().position(|s| same(s, now)));
    let last = all.len().checked_sub(1)?;
    let next = match i {
        Some(i) if up => if i == last { 0 } else { i + 1 },
        Some(i) => i.checked_sub(1).unwrap_or(last),
        None if up => 0,
        None => last,
    };
    Some(all[next].clone())
}

/// The first size in the list wider than `now`, or from its end the first narrower.
fn step<'a>(all: &'a [Vec<f64>], now: f64, up: bool) -> Option<&'a [f64]> {
    let found = if up { all.iter().find(|s| s[0] > now + 1e-6) } else { all.iter().rev().find(|s| s[0] < now - 1e-6) };
    found.map(Vec::as_slice)
}

/// The copper layer after `now`, or before it, among those that show.
fn beside(copper: &[(String, bool)], now: &str, forward: bool) -> Option<String> {
    let n = copper.len();
    let Some(at) = copper.iter().position(|l| l.0 == now) else {
        // From a layer without copper, as KiCad does.
        return if forward { copper.last() } else { copper.first() }.map(|l| l.0.clone());
    };
    let order = (1..n).map(|k| if forward { (at + k) % n } else { (at + n - k) % n });
    order.map(|i| &copper[i]).find(|l| l.1).map(|l| l.0.clone())
}

pub(super) fn many(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

impl Sheet {
    /// How many of the selection it no longer has, as they are locked. As in KiCad a group with something locked in it
    /// stays as a whole.
    pub(super) fn leave_locked(&mut self, filter: &ui::SelectionFilterState) -> Result<usize, String> {
        const LOCKED: &str = "It is locked. L unlocks it";
        if filter.is_enabled(ui::FilterCategory::LockedItems) {
            return Ok(0);
        }
        let entered = self.entered_group;
        let pointed = self.tools.selection.is_empty();
        let chosen: Vec<u64> = if !pointed {
            self.tools.selection.iter().copied().collect()
        } else if !self.tools.busy() {
            // What is under the cursor would be taken.
            let (tools, mut pick) = self.picking(filter);
            pick.hit(tools.at()).into_iter().collect()
        } else {
            return Ok(0);
        };
        // For a pad its footprint is taken, and for something in a group all of that. A text of a part is by itself.
        let mut stay = BTreeSet::new();
        let mut whole = vec![];
        for &id in &chosen {
            for taken in if crate::engine::is_piece(id) { self.doc.in_place_of_pins(&[id])? } else { vec![id] } {
                if crate::engine::is_piece(taken) {
                    if self.doc.kind(taken)?.1 {
                        stay.insert(id);
                    }
                } else {
                    whole.push((id, taken));
                }
            }
        }
        let taken: Vec<u64> = whole.iter().map(|t| t.1).collect();
        let mut locked = vec![];
        for id in self.doc.promote_in_group(&taken, entered)? {
            if self.doc.kind(id)?.1 {
                locked.push(id);
            }
        }
        let locked: BTreeSet<u64> = self.doc.promote_in_group(&locked, entered)?.into_iter().chain(locked).collect();
        stay.extend(whole.into_iter().filter(|t| locked.contains(&t.1)).map(|t| t.0));
        if pointed {
            return if stay.is_empty() { Ok(0) } else { Err(LOCKED.into()) };
        }
        let free: BTreeSet<u64> = chosen.iter().copied().filter(|id| !stay.contains(id)).collect();
        let left = chosen.len() - free.len();
        if left == 0 {
            return Ok(0);
        }
        if free.is_empty() {
            return Err(LOCKED.into());
        }
        self.tools.selection = free.into();
        Ok(left)
    }
}

impl KicadBloodPane {
    pub(super) fn board(&mut self) -> Result<(&mut Sheet, &ui::SelectionFilterState), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("This works on a board".into());
        }
        self.picked()
    }
    /// The selection, or what is under the cursor.
    pub(super) fn at_hand(&mut self) -> Result<Vec<u64>, String> {
        let (sheet, filter) = self.board()?;
        let (tools, mut pick) = sheet.picking(filter);
        if tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        let ids = tools.asked(&mut pick);
        match pick.error.take() {
            Some(e) => Err(e),
            None if ids.is_empty() => Err("Select a track, a via or a footprint first".into()),
            None => Ok(ids),
        }
    }
    /// The tracks and vias reached from these, without those that the selection filter keeps out.
    fn reached(&mut self, ids: &[u64], reach: Option<Reach>) -> Result<Vec<u64>, String> {
        let (sheet, filter) = self.board()?;
        let mut out = vec![];
        for id in sheet.doc.connection(ids, reach)? {
            let (kind, locked) = sheet.doc.kind(id)?;
            if filter.allows_kind(&kind, locked) {
                out.push(id);
            }
        }
        Ok(out)
    }
    fn is_track(&mut self, id: u64) -> bool {
        self.sheet().is_ok_and(|s| s.doc.kind(id).is_ok_and(|k| k.0 == "track" || k.0 == "via"))
    }

    /// G expands from the item under the pointer or the current selection.
    pub(super) fn select_group(&mut self) -> Result<(), String> {
        let (sheet, filter) = self.board()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        let mut ids = sheet.whole_selection();
        if ids.is_empty() {
            let prompt = "Point at a member of a group";
            let at = sheet.view.cursor.ok_or(prompt)?;
            ids.push(sheet.doc.group_member_at(at, 5. / sheet.view.px_per_mm(), &sheet.scene)?.ok_or(prompt)?);
        }
        let (_, members) = sheet.doc.parent_group(&ids, true)?.ok_or("These items have no common group")?;
        if members.is_empty() { return Err("The group is empty".into()); }
        if !filter.is_enabled(ui::FilterCategory::LockedItems) {
            for &id in &members {
                if sheet.doc.kind(id)?.1 {
                    return Err("The group contains locked items. Enable Locked Items to select it".into());
                }
            }
        }
        sheet.children.clear();
        sheet.tools.selection = members.into_iter().collect();
        self.message = Some(format!("Group selected · {}", many(sheet.tools.selection.len(), "item")));
        Ok(())
    }

    /// `U`: on to the next junction, then to the pads, then everything that hangs on it.
    pub(super) fn select_connection(&mut self) -> Result<(), String> {
        let ids = self.at_hand()?;
        let found = self.reached(&ids, None)?;
        let sheet = self.sheet()?;
        let before = sheet.tools.selection.len();
        sheet.tools.selection.extend(found);
        if sheet.tools.selection.len() == before {
            self.message = Some("Nothing more is connected to it".into());
        }
        Ok(())
    }
    /// `O`: also the footprints that the selected ones are still to be connected to.
    pub(super) fn select_unconnected(&mut self) -> Result<(), String> {
        let ids = self.at_hand()?;
        let (sheet, filter) = self.board()?;
        let mut found = vec![];
        for id in sheet.doc.facing(&ids)? {
            let (kind, locked) = sheet.doc.kind(id)?;
            if filter.allows_kind(&kind, locked) {
                found.push(id);
            }
        }
        let n = found.len();
        sheet.tools.selection.extend(found);
        self.message = Some(if n == 0 { "No other part is at the end of its open connections".into() } else { format!("{} more to connect to", many(n, "part")) });
        Ok(())
    }
    /// Shift+O: for each pad of the selection the nearest part that it is still to be connected to.
    /// They are carried one after another.
    pub(super) fn grab_unconnected(&mut self) -> Result<(), String> {
        let ids = self.at_hand()?;
        let (sheet, filter) = self.board()?;
        let (mut found, mut held) = (vec![], 0);
        for id in sheet.doc.nearest_open(&ids)? {
            let (kind, locked) = sheet.doc.kind(id)?;
            if filter.allows_kind(&kind, locked) { found.push(id) } else { held += 1 }
        }
        if found.is_empty() {
            return Err(if held > 0 { "The parts at its open connections are locked, or the selection filter keeps them out" } else { "No other part is at the end of its open connections" }.into());
        }
        self.carry(found)
    }
    /// Ctrl+M: the selected items one after another.
    pub(super) fn move_each(&mut self) -> Result<(), String> {
        self.at_hand()?;
        self.sheet()?.for_pads_their_parts()?;
        self.leave_locked()?;
        let ids = self.sheet()?.tools.in_order();
        self.carry(ids)
    }
    pub(super) fn carry(&mut self, ids: Vec<u64>) -> Result<(), String> {
        let sheet = self.sheet()?;
        let mut spots = sheet.doc.spots(&ids, false)?;
        spots.sort_by_key(|s| ids.iter().position(|id| *id == s.id));
        if spots.is_empty() {
            return Err("Nothing here can be moved by itself".into());
        }
        let mut line = vec![];
        for s in spots {
            let name = match s.reference.filter(|r| !r.is_empty()) {
                Some(name) => name,
                None => format!("the {}", sheet.doc.kind(s.id)?.0),
            };
            line.push((s.id, s.at, name));
        }
        sheet.tools.carry_each(line);
        Ok(())
    }
    /// All tracks and vias on the nets of the selection, in or out of it.
    pub(super) fn select_net(&mut self, on: bool) -> Result<(), String> {
        let ids = self.at_hand()?;
        let (sheet, filter) = self.board()?;
        let mut nets = BTreeSet::new();
        for id in ids {
            nets.extend(sheet.doc.properties(id)?.into_iter().find(|p| p.0 == "Net").map(|p| p.1).filter(|n| !n.is_empty()));
        }
        if nets.is_empty() {
            return Err("Select a track, a via or a zone on the net".into());
        }
        for net in nets {
            for id in sheet.doc.net_items(&net)? {
                let (kind, locked) = sheet.doc.kind(id)?;
                if !matches!(kind.as_str(), "track" | "via" | "graphic") || !filter.allows_kind(&kind, locked) {
                    continue;
                }
                if on { sheet.tools.selection.insert(id) } else { sheet.tools.selection.remove(&id) };
            }
        }
        Ok(())
    }
    /// The tracks and vias from the selection to the next pads go. Footprints stay, and selected.
    pub(super) fn unroute(&mut self) -> Result<(), String> {
        let ids = self.at_hand()?;
        let gone = self.reached(&ids, Some(Reach::Pad))?;
        if gone.is_empty() {
            return Err("No tracks are connected to it".into());
        }
        self.remove(gone, vec![])
    }
    /// Backspace: the selected tracks go, and what they were joined to is selected, so that the
    /// next press goes on from there. False when no tracks are selected.
    pub(super) fn unroute_segment(&mut self) -> Result<bool, String> {
        let sheet = self.sheet()?;
        if sheet.tools.busy() || *sheet.tools.mode() != Mode::Select {
            return Ok(false);
        }
        if sheet.tools.selection.is_empty() || self.mode() != EditorMode::Pcb {
            return Ok(false);
        }
        self.leave_locked()?;
        let mut ids: Vec<u64> = self.sheet()?.tools.selection.iter().copied().collect();
        ids.retain(|id| self.is_track(*id));
        if ids.is_empty() {
            return Ok(false);
        }
        let mut next = self.reached(&ids, Some(Reach::Next))?;
        next.retain(|id| !ids.contains(id));
        self.remove(ids, next)?;
        Ok(true)
    }
    /// Shift+Delete: the selected tracks with all of their connection to the next junction.
    pub(super) fn delete_full(&mut self) -> Result<(), String> {
        let (sheet, filter) = self.board()?;
        let (tools, mut pick) = sheet.picking(filter);
        if tools.widen_pads(&mut pick) {
            return Err(pick.error.take().unwrap_or_default());
        }
        self.leave_locked()?;
        let ids = self.at_hand()?;
        let mut ids = self.sheet()?.doc.in_place_of_pins(&ids)?;
        if ids.iter().any(|id| self.is_track(*id)) {
            ids.extend(self.reached(&ids.clone(), None)?);
            ids.sort_unstable();
            ids.dedup();
        }
        self.remove(ids, vec![])
    }
    /// Delete these. What else was selected stays so, with `next`.
    fn remove(&mut self, ids: Vec<u64>, next: Vec<u64>) -> Result<(), String> {
        let held = std::mem::take(&mut self.sheet()?.tools.selection);
        self.apply(&[Edit::Delete { ids: ids.clone() }])?;
        let keep = held.iter().copied().chain(next).filter(|id| !ids.contains(id));
        self.sheet()?.tools.selection = keep.collect();
        self.message = Some(format!("Removed {}", many(ids.len(), "item")));
        Ok(())
    }

    /// `L`: lock what is selected, or unlock it when any of it is locked. `on` asks for one.
    pub(super) fn lock(&mut self, on: Option<bool>) -> Result<(), String> {
        let (sheet, _) = self.board()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        let mut ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
        if ids.is_empty() {
            // The selection filter may keep locked items out, which must not stop unlocking them.
            let at = sheet.view.cursor.ok_or("Select what to lock")?;
            ids.extend(sheet.doc.hit_seen(at, 5. / sheet.view.px_per_mm(), &sheet.scene)?);
        }
        // A pad has no lock of its own; locking a table cell locks its parent table.
        ids = sheet.doc.in_place_of_pins(&ids)?;
        if ids.iter().any(|id| crate::engine::is_table_cell(*id)) {
            let mut promoted = Vec::with_capacity(ids.len());
            for id in ids {
                let id = if crate::engine::is_table_cell(id) { sheet.doc.owner(id)? } else { id };
                if !promoted.contains(&id) {
                    promoted.push(id);
                }
            }
            ids = promoted;
        }
        // A complete group gets a single group lock. Leave individual member
        // locks intact, including when the group itself is unlocked later.
        if let Some((owner, members)) = sheet.doc.parent_group(&ids, false)?
            && members.len() == ids.len() && members.iter().all(|id| sheet.tools.selection.contains(id)) {
            ids = vec![owner];
        }
        let mut locked = vec![];
        for id in &ids {
            locked.push(sheet.doc.kind(*id)?.1);
        }
        let on = on.unwrap_or(!locked.contains(&true));
        let ids: Vec<u64> = ids.into_iter().zip(locked).filter(|(_, l)| *l != on).map(|i| i.0).collect();
        if ids.is_empty() {
            return Err(format!("Nothing here to {}", if on { "lock" } else { "unlock" }));
        }
        let n = ids.len();
        let value = if on { "yes" } else { "no" };
        self.apply(&[Edit::SetProperties { changes: ids.into_iter().map(|id| (id, "Locked".into(), value.into())).collect() }])?;
        self.message = Some(format!("{} {}", if on { "Locked" } else { "Unlocked" }, many(n, "item")));
        Ok(())
    }
    /// Before the selection is moved or deleted: what is locked stays where it is, unless the
    /// selection filter lets locked items through.
    pub(super) fn leave_locked(&mut self) -> Result<(), String> {
        let (sheet, filter) = self.picked()?;
        let left = sheet.leave_locked(filter)?;
        if left > 0 {
            self.message = Some(format!("{} locked and left alone", if left == 1 { "1 item is".into() } else { format!("{left} items are") }));
        }
        Ok(())
    }

    /// `W` and `Shift+W`, `'` and `\`: selected tracks or vias step to the next size, or else the
    /// tool in hand does.
    pub(super) fn step_size(&mut self, via: bool, up: bool) -> Result<(), String> {
        let unit = self.ui.status_bar.unit();
        let (sheet, _) = self.board()?;
        let board = sheet.doc.path().to_owned();
        let idle = !sheet.tools.busy() && *sheet.tools.mode() == Mode::Select;
        let ids: Vec<u64> = sheet.tools.selection.iter().copied().filter(|_| idle).collect();
        let kinds = ids.iter().map(|id| Ok(sheet.doc.kind(*id)?.0)).collect::<Result<Vec<_>, String>>()?;
        if !ids.is_empty() && kinds.iter().all(|k| k == "track" || k == "via") {
            let (class, own) = sizes(&board, if via { "Via size" } else { "Track width" });
            let all: Vec<Vec<f64>> = class.into_iter().chain(own).collect();
            let (kind, key) = if via { ("via", "Size") } else { ("track", "Width") };
            let (mut changes, mut last) = (vec![], None);
            for id in ids.into_iter().zip(&kinds).filter(|i| i.1 == kind).map(|i| i.0) {
                let fields = sheet.doc.properties(id)?;
                let is = |key: &str| fields.iter().find(|p| p.0 == key).and_then(|p| crate::engine::length(&p.1).ok());
                let Some(next) = is(key).and_then(|now| step(&all, now, up)) else { continue };
                match next.get(1) {
                    Some(drill) => changes.extend(super::bulk::via_sizes(id, is("Drill").unwrap_or(0.), next[0], *drill)),
                    None => changes.push((id, key.to_owned(), format!("{} mm", next[0]))),
                }
                last = Some(tool_options::shown(next[0], unit));
            }
            let Some(last) = last else {
                let what = if via { "via size" } else { "track width" };
                return Err(format!("No {} {what} in Board Setup", if up { "larger" } else { "smaller" }));
            };
            self.apply(&[Edit::SetProperties { changes }])?;
            self.message = Some(last);
            return Ok(());
        }
        let pair = !via && *sheet.tools.mode() == Mode::Pair;
        let (setting, name) = if via { ("Via size", "via sizes") } else if pair { ("Pair width", "pair sizes") } else { ("Track width", "track widths") };
        let own = sizes(&board, setting).1;
        let next = apply_step_size(&mut sheet.tools, &own, via, pair, up, name)?;
        let shown: Vec<String> = next.iter().map(|mm| tool_options::shown(*mm, unit)).collect();
        self.message = Some(format!("{setting} {}", shown.join(" / ")));
        self.guide_on()
    }
    /// KiCad's `autoTrackWidth`: tracks are as wide as the one they start on, or as the size that is set. Sizes that are
    /// typed and not from Board Setup go, and then it is always on.
    pub(super) fn turn_starting_width(&mut self) -> Result<(), String> {
        let sheet = self.board()?.0;
        let r = &sheet.tools.rules;
        let has = |setting, now: &[f64]| {
            let (class, own) = sizes(sheet.doc.path(), setting);
            class.iter().chain(&own).any(|s| s.iter().zip(now).all(|(a, b)| (a - b).abs() < 1e-6))
        };
        let typed = sheet.tools.own_sizes && !(has("Track width", &[r.width]) && has("Via size", &[r.via_size, r.via_drill]));
        let on = sheet.tools.turn_starting_width(typed);
        self.message = Some(if on { "New tracks are as wide as the one they start on" } else { "New tracks have the width that is set" }.into());
        Ok(())
    }
    /// KiCad's `routerOrthogonalPadEntry`. A track in hand is drawn anew at once.
    pub(super) fn turn_square_pads(&mut self) -> Result<(), String> {
        let tools = &mut self.board()?.0.tools;
        tools.square_pads = !tools.square_pads;
        let on = tools.square_pads;
        self.message = Some(if on { "Tracks leave and enter pads straight along the pad's axes" } else { "Tracks leave and enter pads in any direction" }.into());
        self.guide_on()
    }
    /// KiCad's `ViaSpanMode` actions: which via a change of layer makes while routing. None: the next of the three.
    pub(super) fn turn_via_spans(&mut self, to: Option<ViaSpans>) -> Result<(), String> {
        let tools = &mut self.board()?.0.tools;
        tools.via_spans = to.unwrap_or(tools.via_spans.next());
        self.message = Some(format!("Via span on layer change: {}", tools.via_spans.label()));
        Ok(())
    }
    /// What is being drawn, again with the settings as they are now.
    pub(super) fn guide_on(&mut self) -> Result<(), String> {
        let (sheet, filter) = self.picked()?;
        let cursor = sheet.view.cursor.unwrap_or_default();
        let (tools, mut pick) = sheet.picking(filter);
        if tools.guided() {
            tools.guide(cursor, &mut pick);
        }
        pick.error.take().map_or(Ok(()), Err)
    }
    /// The copper layers from the front to the back.
    fn copper(&self) -> Vec<String> {
        let Some(sheet) = self.sheets.get(&EditorMode::Pcb) else { return vec![] };
        let mut copper: Vec<_> = sheet.layers.iter().filter(|l| l.copper).collect();
        copper.sort_by_key(|l| (l.name == BACK, l.name != FRONT, l.id));
        copper.into_iter().map(|l| l.name.clone()).collect()
    }
    pub(super) fn other_copper(&self) -> Vec<String> {
        let now = self.sheets.get(&EditorMode::Pcb).map(|s| s.tools.leg_layer().to_owned());
        self.copper().into_iter().filter(|l| Some(l) != now.as_ref()).collect()
    }
    /// `<`: ask which layer the track goes on to.
    pub(super) fn ask_via(&mut self, sort: Sort) -> Result<(), String> {
        let (sheet, _) = self.board()?;
        if !sheet.tools.routing() {
            return Err(NO_TRACK.into());
        }
        let (raw, at) = (sheet.view.cursor.unwrap_or_default(), sheet.tools.spot());
        self.ask(Ask::ViaTo { sort, raw, at }, "");
        Ok(())
    }
    /// The via comes where the cursor was when the question was asked.
    pub(super) fn via_answer(&mut self, sort: Sort, raw: XY, at: XY, layer: &str) -> Result<(), String> {
        let layer = self.other_copper().into_iter().find(|l| l.eq_ignore_ascii_case(layer)).ok_or(format!("{layer} is not another copper layer"))?;
        self.board()?.0.tools.point(at);
        self.via_from(sort, Some(&layer), raw)
    }
    /// A via of this sort at the end of the track being drawn, which goes on at its other end.
    pub(super) fn via_by(&mut self, sort: Sort, to: Option<&str>) -> Result<(), String> {
        let raw = self.board()?.0.view.cursor.unwrap_or_default();
        self.via_from(sort, to, raw)
    }
    fn via_from(&mut self, sort: Sort, to: Option<&str>, raw: XY) -> Result<(), String> {
        let copper = self.copper();
        let (sheet, filter) = self.picked()?;
        if !sheet.tools.routing() {
            return Err(NO_TRACK.into());
        }
        let now = sheet.tools.leg_layer().to_owned();
        let next = match to {
            Some(to) => to.to_owned(),
            None => onward(&copper, &now, &sheet.tools.rules.pair, sort).ok_or("There is no other copper layer")?,
        };
        let r = &sheet.tools.rules;
        let (size, drill) = if sort == Sort::Micro { r.micro } else { (r.via_size, r.via_drill) };
        let whole = |a: &str, b: &str| copper.first().is_some_and(|f| f == a) && copper.last().is_some_and(|l| l == b);
        let span = (sort != Sort::Through && !whole(&now, &next) && !whole(&next, &now))
            .then(|| Span { ends: [now, next.clone()], micro: sort == Sort::Micro, size, drill, stack: None });
        let (tools, mut pick) = sheet.picking(filter);
        tools.go_through(next, span, raw, &mut pick);
        pick.error.take().map_or(Ok(()), Err)
    }
    /// `+` and `-`: the next copper layer that shows. A track being drawn goes there by a via.
    pub(super) fn step_layer(&mut self, forward: bool) -> Result<(), String> {
        let panel = &self.ui.layers;
        let mode = self.ui.toolbar.mode;
        let sheet = self.sheets.get_mut(&mode).filter(|_| mode == EditorMode::Pcb).ok_or("This works on a board")?;
        let mut copper: Vec<_> = sheet.layers.iter().filter(|l| l.copper).collect();
        // The back is last whatever its number.
        copper.sort_by_key(|l| (l.name == BACK, l.name != FRONT, l.id));
        let copper: Vec<(String, bool)> = copper.into_iter().map(|l| (l.name.clone(), panel.is_layer_visible(&l.name))).collect();
        let next = beside(&copper, &sheet.tools.layer, forward).ok_or("No other copper layer shows")?;
        let cursor = sheet.view.cursor.unwrap_or_default();
        let (tools, mut pick) = sheet.picking(&self.ui.selection_filter);
        if tools.routing() {
            tools.go_to(next, cursor, &mut pick);
        } else {
            tools.layer = next;
        }
        pick.error.take().map_or(Ok(()), Err)
    }
}

/// For the status line while routing: which via a change of layer makes, and the last one that it made.
pub(super) fn span_said(tools: &Tools) -> String {
    if tools.via_spans == ViaSpans::Through {
        return String::new();
    }
    let last = tools.last_span().map_or(String::new(), |s| {
        let outer = s.ends.iter().any(|l| l == FRONT || l == BACK);
        let sort = if s.micro { "Microvia" } else if outer { "Blind" } else { "Buried" };
        format!(" ({sort} {} - {})", s.ends[0], s.ends[1])
    });
    format!("  Via span: {}{last}", tools.via_spans.label())
}

fn apply_step_size(
    tools: &mut Tools,
    presets: &[Vec<f64>],
    via: bool,
    pair: bool,
    up: bool,
    name: &str,
) -> Result<Vec<f64>, String> {
    let r = &mut tools.rules;
    let now = if via {
        vec![r.via_size, r.via_drill]
    } else if pair {
        vec![r.pair_width, r.pair_gap]
    } else {
        vec![r.width]
    };
    let custom = if pair { tools.own_pair_sizes } else { tools.own_sizes };
    let next = turn(presets, custom.then_some(&now[..]), up)
        .ok_or_else(|| format!("Board Setup has no {name} to choose from"))?
        .to_vec();
    match next[..] {
        [size, drill] if via => (r.via_size, r.via_drill) = (size, drill),
        [width, gap] => (r.pair_width, r.pair_gap) = (width, gap),
        _ => r.width = next[0],
    }
    if via {
        tools.own_sizes = true;
    } else if pair {
        tools.choose_pair_sizes();
    } else {
        tools.choose_sizes();
    }
    Ok(next)
}

const NO_TRACK: &str = "Draw a track first. The via comes at its end";

/// The sorts of via that a track can go through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Through,
    /// Or buried, when neither end is on the outside.
    Blind,
    Micro,
}
impl Sort {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Through => "Through via",
            Self::Blind => "Blind or buried via",
            Self::Micro => "Micro via",
        }
    }
}

/// Where a via leads when nobody says: to the other layer of the pair, a micro via one layer that way.
fn onward(copper: &[String], now: &str, pair: &[String; 2], sort: Sort) -> Option<String> {
    let other = if now == pair[0] { &pair[1] } else { &pair[0] };
    if sort != Sort::Micro {
        return (other != now).then(|| other.clone());
    }
    let place = |name: &str| copper.iter().position(|l| l == name);
    let (from, to) = (place(now)?, place(other)?);
    match from.cmp(&to) {
        std::cmp::Ordering::Less => copper.get(from + 1).cloned(),
        std::cmp::Ordering::Greater => copper.get(from - 1).cloned(),
        std::cmp::Ordering::Equal => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{beside, onward, step, turn, Sort};

    #[test]
    fn a_via_leads_where_it_does_in_kicad() {
        let copper = ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"].map(String::from);
        let pair = ["F.Cu", "B.Cu"].map(String::from);
        let to = |now, sort| onward(&copper, now, &pair, sort).unwrap();
        assert_eq!(["F.Cu", "In1.Cu", "B.Cu"].map(|l| to(l, Sort::Micro)), ["In1.Cu", "F.Cu", "In2.Cu"]);
        assert_eq!(["F.Cu", "In1.Cu", "B.Cu"].map(|l| to(l, Sort::Blind)), ["B.Cu", "F.Cu", "F.Cu"]);
        assert_eq!(onward(&copper, "F.Cu", &["F.Cu", "F.Cu"].map(String::from), Sort::Micro), None);
    }

    #[test]
    fn sizes_step_as_in_kicad() {
        // The class width first, then the board's own, which need not be in order.
        let all = [[0.2], [0.5], [0.3], [1.0]].map(|s| s.to_vec());
        assert_eq!(step(&all, 0.2, true), Some(&[0.5][..]));
        assert_eq!(step(&all, 1.0, false), Some(&[0.3][..]));
        assert_eq!(step(&all, 1.0, true), None);
        assert_eq!(step(&all, 0.2, false), None);
        let own = &all[1..];
        assert_eq!(turn(own, None, true), Some(vec![0.5]));
        assert_eq!(turn(own, None, false), Some(vec![1.0]));
        assert_eq!(turn(own, Some(&[1.0]), true), Some(vec![0.5]));
        assert_eq!(turn(own, Some(&[0.5]), false), Some(vec![1.0]));
        assert_eq!(turn(&[], None, true), None);
    }
    #[test]
    fn layers_step_over_hidden_ones() {
        let copper: Vec<(String, bool)> = [("F.Cu", true), ("In1.Cu", false), ("In2.Cu", true), ("B.Cu", true)].map(|l| (l.0.into(), l.1)).to_vec();
        let at = |now, on| beside(&copper, now, on).unwrap();
        assert_eq!(at("F.Cu", true), "In2.Cu");
        assert_eq!(at("B.Cu", true), "F.Cu");
        assert_eq!(at("F.Cu", false), "B.Cu");
        assert_eq!(at("In2.Cu", false), "F.Cu");
        assert_eq!(at("F.SilkS", true), "B.Cu");
        assert_eq!(at("F.SilkS", false), "F.Cu");
        assert_eq!(beside(&copper[..1], "F.Cu", true), None);
    }
    #[test]
    #[ignore = "requires the real Blood library"]
    fn a_group_with_something_locked_stays_whole() {
        use crate::editors::tools::Picker;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("b.kicad_pcb");
        let uuid = |n: usize| format!("40000000-0000-4000-8000-{n:012}");
        let line = |n: usize, more: &str| format!("(gr_line (start {n}0 10) (end {n}4 13) {more}(stroke (width 0.2) (type solid)) (layer \"F.SilkS\") (uuid \"{}\"))", uuid(n));
        let text = format!(
            "(kicad_pcb (version 20260206) (generator \"pcbnew\") (generator_version \"10.0\") (general (thickness 1.6)) (paper \"A4\") (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal) (5 \"F.SilkS\" user) (25 \"Edge.Cuts\" user)) (setup (pad_to_mask_clearance 0)) {} {} {} (group \"G\" (uuid \"{}\") (members \"{}\" \"{}\")))",
            line(1, ""), line(2, "(locked yes) "), line(3, ""), uuid(9), uuid(1), uuid(2)
        );
        let part = |n: usize, more: &str| format!("(footprint \"x:y\" {more}(layer \"F.Cu\") (uuid \"{}\") (at {n}0 10) (pad \"1\" smd rect (at 0 0) (size 2 2) (layers \"F.Cu\") (uuid \"{}\")))", uuid(n), uuid(n + 10));
        let parts = [part(5, "(locked yes) "), part(6, "(locked yes) "), part(7, ""), part(8, "")].join(" ");
        let text = text.replace("(group \"G\"", &format!("{parts} (group \"P\" (uuid \"{}\") (members \"{}\" \"{}\")) (group \"G\"", uuid(30), uuid(6), uuid(7)));
        std::fs::write(&file, text).unwrap();
        let mut sheet = super::Sheet::new(super::Sheet::load(&file, None).unwrap());
        let [a, b, c, group] = [1, 2, 3, 9].map(|n| sheet.doc.find(&uuid(n)).unwrap());
        let mut filter = crate::ui::SelectionFilterState::default();
        if filter.is_enabled(crate::ui::FilterCategory::LockedItems) {
            filter.toggle(crate::ui::FilterCategory::LockedItems);
        }
        // Also when only the unlocked one of the two is chosen.
        for chosen in [vec![a, b, c], vec![a, c]] {
            let n = chosen.len() - 1;
            sheet.tools.choose(&chosen);
            assert_eq!(sheet.leave_locked(&filter), Ok(n));
            assert_eq!(sheet.tools.selection, [c].into());
        }
        // Only under the cursor.
        sheet.tools.selection.clear();
        sheet.tools.point([10., 10.]);
        assert!(sheet.leave_locked(&filter).is_err());
        sheet.tools.point([30., 10.]);
        assert_eq!(sheet.leave_locked(&filter), Ok(0));
        // A pad stands for its footprint: locked itself, or in a group with one that is.
        for (x, stays) in [(50., true), (60., true), (70., true), (80., false)] {
            sheet.tools.selection.clear();
            sheet.tools.point([x, 10.]);
            let hit = {
                let (tools, mut pick) = sheet.picking(&filter);
                pick.hit(tools.at()).expect("a part or its pad")
            };
            // A locked footprint is only hit by its pad.
            assert!(crate::engine::is_pad(hit) || x > 60.);
            let pad = sheet.doc.hits_seen([x, 10.], 0.1, &sheet.scene).unwrap().into_iter().find(|id| crate::engine::is_pad(*id)).unwrap();
            assert_eq!(sheet.leave_locked(&filter).is_err(), stays, "under the cursor at {x}");
            sheet.tools.choose(&[pad, c]);
            assert_eq!(sheet.leave_locked(&filter), Ok(usize::from(stays)), "selected at {x}");
        }
        // Another tool in hand takes what is under the cursor just the same.
        sheet.tools.selection.clear();
        sheet.tools.set_mode(super::Mode::Route);
        for (at, stays) in [([10., 10.], true), ([50., 10.], true), ([30., 10.], false)] {
            sheet.tools.point(at);
            assert_eq!(sheet.leave_locked(&filter).is_err(), stays, "with a tool at {at:?}");
        }
        // While a new part is placed, Delete does not take what is under it.
        sheet.tools.set_mode(super::Mode::PlaceFootprint("x:y".into()));
        sheet.tools.point([30., 10.]);
        let (tools, mut pick) = sheet.picking(&filter);
        assert!(tools.places() && tools.delete(&mut pick).is_empty());
        sheet.tools.set_mode(super::Mode::Select);
        // Inside the group each is by itself.
        sheet.entered_group = Some(group);
        sheet.tools.choose(&[a, b]);
        assert_eq!(sheet.leave_locked(&filter), Ok(1));
        assert_eq!(sheet.tools.selection, [a].into());
    }

    #[test]
    fn step_size_in_pair_mode_uses_own_pair_sizes_and_keeps_own_sizes_untouched() {
        let presets = vec![vec![0.15, 0.18], vec![0.20, 0.22], vec![0.25, 0.27]];
        let mut t = super::Tools::default();
        t.rules.pair_width = 0.15;
        t.rules.pair_gap = 0.18;
        t.own_pair_sizes = true;
        t.own_sizes = false;
        t.running = Some(0.4);
        t.lent_pair = Some((0.30, 0.30));

        // W in Pair mode advances from 0.15/0.18 -> 0.20/0.22, clears lent_pair, and
        // preserves own_sizes = false and running = Some(0.4).
        let next = super::apply_step_size(&mut t, &presets, false, true, true, "pair sizes").unwrap();
        assert_eq!(next, vec![0.20, 0.22]);
        assert!(t.own_pair_sizes);
        assert!(!t.own_sizes);
        assert_eq!(t.running, Some(0.4));
        assert!(t.lent_pair.is_none());

        // Shift+W steps back to 0.15/0.18, still keeping own_sizes = false.
        let prev = super::apply_step_size(&mut t, &presets, false, true, false, "pair sizes").unwrap();
        assert_eq!(prev, vec![0.15, 0.18]);
        assert!(t.own_pair_sizes);
        assert!(!t.own_sizes);
    }
}
