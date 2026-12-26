//! KiCad's Mirror on boards: items mirrored where they are, on the layer they have. Text stays readable, and
//! footprints cannot be mirrored, only flipped.
use super::board_edits::{map_angle, move_to};
use super::*;
use crate::editors::sexpr::{Sexpr, atom, list, num};
use crate::editors::tools::Mirror;

/// What a mirror leaves alone.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Skipped {
    pub footprints: usize,
    pub groups: usize,
    pub others: usize,
}

pub(super) fn over(center: XY, how: Mirror) -> impl Fn(XY) -> XY {
    move |p| match how {
        Mirror::Horizontal => [2. * center[0] - p[0], p[1]],
        Mirror::Vertical => [p[0], 2. * center[1] - p[1]],
    }
}
/// An angle seen in the mirror.
fn reflected(a: f64, how: Mirror) -> f64 {
    if how == Mirror::Horizontal { 180. - a } else { -a }
}
/// `PCB_TEXT::Mirror`: its place and its justification, not the letters.
pub(super) fn text(n: &mut Sexpr, center: XY, how: Mirror) {
    move_to(n, &over(center, how));
    let was = n.get("at").and_then(|a| a.num(2)).unwrap_or(0.);
    let mut angle = reflected(was, how).rem_euclid(360.);
    if angle > 90. && angle <= 270. {
        angle -= 180.;
        if let Some(justify) = n.get_mut("effects").and_then(|e| e.get_mut("justify")) {
            for word in justify.items_mut().iter_mut().skip(1) {
                match word.text().as_str() {
                    "left" => *word = atom("right"),
                    "right" => *word = atom("left"),
                    _ => {}
                }
            }
        }
    }
    map_angle(n, |_| angle);
    n.items_mut().retain(|c| c.key() != "render_cache");
}
fn whole(a: f64) -> f64 {
    ((a * 1e6).round() / 1e6).rem_euclid(360.)
}
/// The angle of a box's text, which the file has before the layer when there is one.
fn put_angle(n: &mut Sexpr, angle: f64) {
    n.items_mut().retain(|c| c.key() != "angle");
    if whole(angle) != 0. {
        let at = n.items().iter().position(|c| c.key() == "layer").unwrap_or(n.items().len());
        n.items_mut().insert(at, list("angle", [num(whole(angle))]));
    }
}
fn angle_of(n: &Sexpr) -> f64 {
    n.get("angle").and_then(|a| a.num(0)).unwrap_or(0.)
}
/// `ZONE::Mirror`, for its hatching.
fn hatching(zone: &mut Sexpr, how: Mirror) {
    let Some(fill) = zone.get_mut("fill") else { return };
    let turn = |n: &mut Sexpr| n.items_mut()[1] = num(whole(reflected(n.num(0).unwrap_or(0.), how)));
    if let Some(h) = fill.get_mut("hatch_orientation") {
        turn(h);
    }
    if let Some(o) = fill.get_mut("thieving").and_then(|t| t.get_mut("orientation")) {
        turn(o);
    }
}
/// The mirror of an ellipse whose centre has been moved. Its angles then count the other way.
fn ellipse(n: &mut Sexpr, how: Mirror) {
    let Some(mut o) = ellipses::read(n) else { return };
    o.turn = whole(reflected(o.turn, how));
    o.part = o.part.map(|[from, to]| [-to, -from]);
    ellipses::write(n, &o);
}
/// `PCB_TEXTBOX::Mirror`. A box that is a rectangle only moves.
fn text_box(n: &mut Sexpr, center: XY, how: Mirror) {
    move_to(n, &over(center, how));
    if let (Some(a), Some(b)) = (n.xy("start"), n.xy("end")) {
        n.set(list("start", [a[0].min(b[0]), a[1].min(b[1])].map(num)));
        n.set(list("end", [a[0].max(b[0]), a[1].max(b[1])].map(num)));
    }
    put_angle(n, reflected(angle_of(n), how));
    n.items_mut().retain(|c| c.key() != "render_cache");
}
/// `PCB_TABLE::Mirror`: flipped, and its cells put back on their layer. From top to bottom it is turned by half before.
fn table(n: &mut Sexpr, center: XY, how: Mirror, chart: bool) {
    move_to(n, &over(center, how));
    if how == Mirror::Vertical && let Some(cells) = n.get_mut("cells") {
        for cell in cells.items_mut().iter_mut().filter(|c| c.key() == "table_cell") {
            put_angle(cell, angle_of(cell) + 180.);
        }
    }
    if chart { drill_charts::flip(n) } else { plates::flip(n) }
    if let Some(cells) = n.get_mut("cells") {
        cells.items_mut().iter_mut().filter(|c| c.key() == "table_cell").for_each(board_edits::flip_text);
    }
}
/// Whether KiCad mirrors such an item by itself.
fn goes(kind: &str) -> bool {
    !matches!(kind, "footprint" | "target" | "dimension" | "barcode" | "group" | "generated")
}
pub(super) fn item(n: &mut Sexpr, center: XY, how: Mirror) -> R<bool> {
    let kind = n.key().to_string();
    if !goes(&kind) {
        return Ok(false);
    }
    match kind.as_str() {
        "gr_text" => text(n, center, how),
        "gr_text_box" => text_box(n, center, how),
        "table" | "drill_chart" | "stackup_table" => table(n, center, how, kind != "table"),
        _ => {
            move_to(n, &over(center, how));
            match kind.as_str() {
                "gr_arc" => board_edits::swap_ends(n),
                "gr_ellipse" | "gr_ellipse_arc" => ellipse(n, how),
                "image" if how == Mirror::Horizontal => pictures::flip_in_footprint(n)?,
                "image" => pictures::mirror(n, how)?,
                "zone" => hatching(n, how),
                _ => {}
            }
        }
    }
    Ok(true)
}

impl Doc {
    /// The largest group that is in this selection with all it has and that this item belongs to.
    fn whole_group(&self, id: u64, chosen: &BTreeSet<u64>) -> Option<(u64, Vec<u64>)> {
        let all_of = |g: &(u64, Vec<u64>)| g.1.iter().all(|m| chosen.contains(m));
        let mut best = self.groups.enclosing(&[id], false).ok().flatten().filter(all_of)?;
        while let Some(next) = self.groups.enclosing(&best.1, true).ok().flatten().filter(all_of).filter(|g| g.0 != best.0) {
            best = next;
        }
        Some(best)
    }
    /// Those of these that a mirror takes, and what it leaves. A group stays together: with something in it that
    /// cannot be mirrored all of it stays.
    pub(super) fn mirrorable(&self, ids: &[u64]) -> R<(Vec<u64>, Skipped)> {
        if self.kind != KB_DOC_BOARD {
            return Err("This works on a board".into());
        }
        let (pieces, whole) = self.split_pieces(ids)?;
        let ids = self.drawn_items(&whole)?;
        let chosen: BTreeSet<u64> = ids.iter().copied().collect();
        let mut kinds = HashMap::new();
        for &id in &ids {
            kinds.insert(id, self.expression(self.get(id)?)?.key().to_string());
        }
        let stays = |id: &u64| !kinds.get(id).is_some_and(|k| goes(k));
        let (mut out, mut skipped, mut groups) = (vec![], Skipped::default(), BTreeSet::new());
        for &id in &ids {
            match self.whole_group(id, &chosen) {
                Some((group, members)) if members.iter().any(stays) => _ = groups.insert(group),
                _ if stays(&id) && kinds[&id] == "footprint" => skipped.footprints += 1,
                _ if stays(&id) => skipped.others += 1,
                _ => out.push(id),
            }
        }
        skipped.groups = groups.len();
        for id in pieces {
            // A pad goes with its footprint, and that is not mirrored.
            if pieces::is_pad(id) { skipped.footprints += 1 } else { out.push(id) }
        }
        Ok((out, skipped))
    }
    /// The items after the mirror.
    pub(super) fn mirrored(&self, ids: &[u64], center: XY, how: Mirror) -> R<Vec<Sexpr>> {
        let (pieces, whole) = self.split_pieces(&self.mirrorable(ids)?.0)?;
        let mut out = vec![];
        if !whole.is_empty() {
            for t in self.owners(&whole)? {
                let mut n = self.expression(t)?;
                if item(&mut n, center, how)? {
                    out.push(n);
                }
            }
            // What holds tuning patterns and stacks of vias together goes with them.
            out.extend(self.stacks_mirrored(&whole, &over(center, how))?);
        }
        out.extend(self.with_pieces(&pieces, &mut |n| {
            text(n, center, how);
            Ok(())
        })?);
        Ok(out)
    }
}

#[cfg(test)]
#[path = "mirrored_tests.rs"]
mod tests;
