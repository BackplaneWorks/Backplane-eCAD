//! KiCad's Move with Reference, Copy with Reference, Get and Move Footprint, and Pack and Move Footprints.
use super::*;

/// The selection that waits for the point it is held by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Held {
    pub copy: bool,
    /// It was only under the cursor, and is let go when nothing comes of it.
    pub pointed: bool,
}

/// `R1    ( 10k )` as KiCad's list has it, and what is typed for it.
fn listed(reference: &str, value: &str) -> String {
    format!("{reference}    ( {value} )")
}
fn meant(typed: &str) -> &str {
    typed.split("    ( ").next().unwrap_or_default().trim()
}

impl Sheet {
    /// Select this with the group it is in. As in KiCad an entered group that does not have it is left.
    fn choose_with_group(&mut self, id: u64) -> Result<Vec<u64>, String> {
        if let Some(entered) = self.entered_group
            && !self.doc.group_leaves(&[entered])?.contains(&id)
        {
            self.entered_group = None;
        }
        let whole = self.doc.promote_in_group(&[id], self.entered_group)?;
        self.tools.choose(&whole);
        Ok(whole)
    }
    /// What Align and Distribute move as one, with the box they go by: a group as a whole, and a footprint without its
    /// texts. On a board a pad or text by itself has its own box.
    pub(super) fn edges(&mut self, ids: &[u64], board: bool) -> Result<Vec<(Vec<u64>, Rect)>, String> {
        let ids: Vec<u64> = ids.iter().copied().filter(|id| board || !crate::engine::is_piece(*id)).collect();
        let owners = ids.iter().map(|id| self.doc.owner(*id)).collect::<Result<Vec<_>, _>>()?;
        let whole = self.doc.promote_in_group(&owners, self.entered_group)?;
        // Every group among them, with how deep in it each of its items is.
        let groups = std::cell::RefCell::new(vec![]);
        self.doc.promote_contained_in_group(&whole, self.entered_group, &|_, leaves| {
            groups.borrow_mut().push(leaves.to_vec());
            true
        })?;
        let groups = groups.into_inner();
        let grouped: HashSet<u64> = groups.iter().flatten().map(|l| l.0).collect();
        let single: Vec<u64> = ids.iter().zip(&owners).filter(|(_, owner)| !grouped.contains(owner)).map(|(id, _)| *id).collect();
        let units: Vec<Vec<(u64, usize)>> = groups.into_iter().chain(single.iter().map(|id| vec![(*id, 0)])).collect();
        let mut parts = vec![];
        for id in &single {
            if self.doc.kind(*id)?.0 == "footprint" {
                parts.push(*id);
            }
        }
        let all: Vec<u64> = units.iter().flatten().map(|l| l.0).collect();
        let mut boxes: HashMap<u64, Rect> = crate::editors::align::item_bounds(&self.scene, &all).into_iter().collect();
        boxes.extend(self.bodies(&parts)?.into_iter().map(|p| (p.id, p.area)));
        let chosen: HashSet<u64> = single.iter().copied().filter(|id| crate::engine::is_piece(*id)).collect();
        if !chosen.is_empty() {
            for &(at, id) in self.scene.pieces.iter().filter(|p| chosen.contains(&p.1)) {
                let b = self.scene.boxes()[at as usize];
                boxes.entry(id).and_modify(|a| *a = around(*a, b)).or_insert(b);
            }
        }
        if board {
            // KiCad `PCB_TRACK::GetBoundingBox` (`pcb_track.cpp:1209-1242`) inflates routed `arc`
            // boxes by a second half-width (plus 1 nm on right/bottom) beyond `SHAPE_ARC::BBox`.
            // Applied per leaf before group union/depth inflation so single, multi-selected, and
            // grouped track arcs all match KiCad.
            for (&id, r) in &mut boxes {
                if self.doc.filed(id).is_ok_and(|f| f.key == "arc")
                    && let Some(w) = self.scene.items().iter().find_map(|it| {
                        (it.id == id).then_some(&it.shape).and_then(|sh| match sh {
                            crate::canvas::Shape::Arc(_, _, _, _, w) => Some(*w),
                            _ => None,
                        })
                    })
                {
                    let extra = w * 0.5;
                    r[0] -= extra;
                    r[1] -= extra;
                    r[2] += extra + 1e-6;
                    r[3] += extra + 1e-6;
                }
            }
        }
        Ok(units.into_iter().filter_map(|unit| {
            // A group of KiCad's boards reaches a little further than what is in it, and so does one in another.
            let reach = |(id, depth): &(u64, usize)| {
                let ([x, y, r, b], more) = (*boxes.get(id)?, if board { 0.25 * *depth as f64 } else { 0. });
                Some([x - more, y - more, r + more, b + more])
            };
            let area = unit.iter().filter_map(reach).reduce(around)?;
            Some((unit.into_iter().map(|l| l.0).collect(), area))
        }).collect())
    }
    /// Whether moving a footprint among `ids` takes more than one of these along.
    pub(super) fn takes_another(&self, units: &[(Vec<u64>, Rect)], ids: &[u64]) -> Result<bool, String> {
        for &id in ids {
            let mut held = 0;
            for (unit, _) in units {
                held += usize::from(self.doc.owner(unit[0])? == id);
            }
            if held > 1 {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// These footprints by the boxes around them without texts, as KiCad's `GetBoundingBox( false )`.
    pub(super) fn bodies(&mut self, ids: &[u64]) -> Result<Vec<pack::Part>, String> {
        let notes: Vec<i32> = self.layers.iter().filter(|l| matches!(l.name.as_str(), "Cmts.User" | "Dwgs.User" | "Eco1.User" | "Eco2.User")).map(|l| l.id).collect();
        let texts: HashSet<u32> = self.scene.pieces.iter().filter(|p| !is_pad(p.1)).map(|p| p.0).collect();
        let mut parts: Vec<pack::Part> = self.doc.spots(ids, false)?.into_iter().map(|s| {
            let [x, y] = s.at;
            pack::Part { id: s.id, reference: s.reference.unwrap_or_default(), area: [x - 0.25, y - 0.25, x + 0.25, y + 0.25] }
        }).collect();
        // What is only drawn on those layers has no side, and then they count.
        let mut noted: Vec<(bool, Option<Rect>)> = vec![(true, None); parts.len()];
        let place: HashMap<u64, usize> = parts.iter().enumerate().map(|(i, p)| (p.id, i)).collect();
        for (i, (item, b)) in self.scene.items().iter().zip(self.scene.boxes()).enumerate() {
            if let Some(&at) = place.get(&item.id) && !texts.contains(&(i as u32)) {
                if notes.contains(&item.layer) {
                    noted[at].1 = Some(noted[at].1.map_or(*b, |a| around(a, *b)));
                } else {
                    noted[at].0 = false;
                    parts[at].area = around(parts[at].area, *b);
                }
            }
        }
        for (part, (only, area)) in parts.iter_mut().zip(noted) {
            if let Some(b) = area.filter(|_| only) {
                part.area = around(part.area, b);
            }
        }
        Ok(parts)
    }
}

fn around(a: Rect, b: Rect) -> Rect {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

impl KicadBloodPane {
    /// The next click says by which point the selection is moved or copied.
    pub(super) fn take_reference(&mut self, copy: bool) -> Result<(), String> {
        if self.board()?.0.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        if !copy {
            self.leave_locked()?;
        }
        let (sheet, filter) = self.board()?;
        let pointed = sheet.tools.selection.is_empty();
        let (tools, mut pick) = sheet.picking(filter);
        tools.set_mode(Mode::Select);
        let ids = if copy { tools.asked(&mut pick) } else { tools.chosen(&mut pick) };
        if let Some(e) = pick.error.take() {
            return Err(e);
        }
        if ids.is_empty() {
            return Err(format!("Select what to {}", if copy { "copy" } else { "move" }));
        }
        self.begin_wait(origins::Waits::Reference(Held { copy, pointed }));
        let what = if copy { "copy" } else { "move" };
        self.message = Some(format!("Click the reference point for the {what}. Shift leaves out items, Ctrl the grid, Esc cancels"));
        Ok(())
    }
    /// That point was clicked.
    pub(super) fn hold_by(&mut self, held: Held, at: XY, cx: &mut Context<Self>) -> Result<(), String> {
        self.placing = None;
        self.message = None;
        let (sheet, filter) = self.board()?;
        sheet.view.magnet = None;
        if !held.copy {
            let (tools, mut pick) = sheet.picking(filter);
            tools.pick_up_by(at, &mut pick);
            return pick.error.take().map_or(Ok(()), Err);
        }
        let done = self.copy_by(false, Some(at), cx);
        if held.pointed {
            self.sheet()?.tools.selection.clear();
        }
        done
    }
    /// `T`: a footprint is asked for by its reference.
    pub(super) fn ask_part_to_move(&mut self) -> Result<(), String> {
        let sheet = self.board()?.0;
        if sheet.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        let mut parts = vec![];
        for part in sheet.doc.spots(&[], true)? {
            let value = sheet.doc.properties(part.id)?.into_iter().find(|p| p.0 == "Value").map(|p| p.1).unwrap_or_default();
            parts.push(listed(&part.reference.unwrap_or_default(), &value));
        }
        if parts.is_empty() {
            return Err("There are no footprints on this board".into());
        }
        parts.sort();
        self.ask(Ask::PartToMove { parts }, "");
        Ok(())
    }
    pub(super) fn carry_part(&mut self, typed: &str) -> Result<(), String> {
        let name = meant(typed).to_lowercase();
        let sheet = self.board()?.0;
        let found = sheet.doc.spots(&[], true)?.into_iter().find(|p| p.reference.as_ref().is_some_and(|r| r.to_lowercase() == name));
        let part = found.ok_or_else(|| format!("There is no footprint {}", meant(typed)))?;
        let whole = sheet.choose_with_group(part.id)?;
        self.leave_locked()?;
        if whole.len() == 1 {
            return self.carry(whole);
        }
        let (sheet, filter) = self.board()?;
        let (tools, mut pick) = sheet.picking(filter);
        tools.bring(part.at, &mut pick);
        pick.error.take().map_or(Ok(()), Err)
    }
    /// `P`: the selected footprints lie side by side in the hand.
    pub(super) fn pack_to_move(&mut self) -> Result<(), String> {
        self.at_hand()?;
        self.sheet()?.for_pads_their_parts()?;
        let sheet = self.sheet()?;
        let entered = sheet.entered_group;
        let mut parts = vec![];
        for id in sheet.tools.ordered() {
            // In a group it goes with that, and a group is not packed.
            let loose = sheet.doc.parent_group(&[id], false)?.is_none_or(|g| Some(g.0) == entered);
            if loose && sheet.doc.kind(id)?.0 == "footprint" {
                parts.push(id);
            }
        }
        if parts.is_empty() {
            return Err("Select footprints first. Those in a group stay with it".into());
        }
        sheet.tools.choose(&parts);
        self.leave_locked()?;
        let (sheet, filter) = self.board()?;
        let ids = sheet.tools.ordered();
        let parts = sheet.bodies(&ids)?;
        let spread = pack::packed(&parts);
        let (tools, mut pick) = sheet.picking(filter);
        tools.pick_up_spread(spread, &mut pick);
        pick.error.take().map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::{listed, meant};

    #[test]
    fn a_line_of_the_list_means_its_reference() {
        assert_eq!((meant(&listed("R1", "10k (1%)")), meant(" r1 "), meant("")), ("R1", "r1", ""));
    }

    #[test]
    #[ignore = "requires the real Blood library"]
    fn a_footprint_comes_with_its_group() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("b.kicad_pcb");
        let uuid = |n: usize| format!("40000000-0000-4000-8000-{n:012}");
        let part = |n: usize| format!("(footprint \"x:y\" (layer \"F.Cu\") (uuid \"{}\") (at {n}0 10) (pad \"1\" smd rect (at 0 0) (size 2 2) (layers \"F.Cu\") (uuid \"{}\")))", uuid(n), uuid(n + 10));
        let line = |n: usize, more: &str| format!("(gr_line (start {n}0 20) (end {n}4 23) {more}(stroke (width 0.2) (type solid)) (layer \"F.SilkS\") (uuid \"{}\"))", uuid(n));
        let group = |n: usize, of: [usize; 2]| format!("(group \"G{n}\" (uuid \"{}\") (members \"{}\" \"{}\"))", uuid(n), uuid(of[0]), uuid(of[1]));
        let all = [part(1), part(2), part(3), line(4, "(locked yes) "), line(5, ""), line(6, ""), group(7, [1, 4]), group(8, [2, 5]), group(9, [3, 6])].join(" ");
        std::fs::write(&file, format!("(kicad_pcb (version 20260206) (generator \"pcbnew\") (generator_version \"10.0\") (general (thickness 1.6)) (paper \"A4\") (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal) (5 \"F.SilkS\" user) (25 \"Edge.Cuts\" user)) (setup (pad_to_mask_clearance 0)) {all})")).unwrap();
        let mut sheet = super::Sheet::new(super::Sheet::load(&file, None).unwrap());
        let id: Vec<u64> = (0..10).map(|n| if n == 0 { 0 } else { sheet.doc.find(&uuid(n)).unwrap() }).collect();
        let filter = crate::ui::SelectionFilterState::default();
        let sorted = |mut v: Vec<u64>| {
            v.sort_unstable();
            v
        };
        // Another group is entered: it is left, and what is locked in its own keeps the footprint there.
        sheet.entered_group = Some(id[9]);
        assert_eq!(sorted(sheet.choose_with_group(id[1]).unwrap()), sorted(vec![id[1], id[4]]));
        assert_eq!(sheet.entered_group, None);
        assert!(sheet.leave_locked(&filter).is_err());
        // Nothing locked: all of its group goes.
        sheet.entered_group = Some(id[9]);
        assert_eq!(sorted(sheet.choose_with_group(id[2]).unwrap()), sorted(vec![id[2], id[5]]));
        assert_eq!(sheet.leave_locked(&filter), Ok(0));
        // Inside its own group it is by itself.
        sheet.entered_group = Some(id[7]);
        assert_eq!(sheet.choose_with_group(id[1]).unwrap(), [id[1]]);
        assert_eq!((sheet.leave_locked(&filter), sheet.entered_group), (Ok(0), Some(id[7])));
    }
}
