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

/// The line that something is mirrored about.
#[derive(Clone, Copy, Debug)]
pub(super) struct Axis([XY; 2]);
impl Axis {
    pub(super) fn through(center: XY, how: Mirror) -> Self {
        let [x, y] = center;
        Self([center, if how == Mirror::Horizontal { [x, y + 1.] } else { [x + 1., y] }])
    }
    pub(super) fn between(a: XY, b: XY) -> R<Self> {
        let units = |p: XY| Ok::<_, String>([units(p[0])?, units(p[1])?]);
        if units(a)? == units(b)? {
            return Err("The mirror axis must have a length".into());
        }
        Ok(Self([a, b]))
    }
    /// Which of the two plain mirrors this is, when it is upright or level.
    fn plain(self) -> Option<Mirror> {
        let [a, b] = self.0.map(|p| p.map(|v| (v * 1e6).round()));
        if a[0] == b[0] { Some(Mirror::Horizontal) } else if a[1] == b[1] { Some(Mirror::Vertical) } else { None }
    }
    /// `SEG::ReflectPoint`, which rounds the point on the line.
    pub(super) fn point(self, p: XY) -> XY {
        let [a, b] = self.0;
        match self.plain() {
            Some(Mirror::Horizontal) => return [2. * a[0] - p[0], p[1]],
            Some(Mirror::Vertical) => return [p[0], 2. * a[1] - p[1]],
            None => {}
        }
        let whole = |p: XY| p.map(|v| (v * 1e6).round() as i128);
        let (a, b, p) = (whole(a), whole(b), whole(p));
        let d = [b[0] - a[0], b[1] - a[1]];
        let long = d[0] * d[0] + d[1] * d[1];
        let t = d[0] * (p[0] - a[0]) + d[1] * (p[1] - a[1]);
        let part = |v: i128| (v * t + (v * t).signum() * long / 2) / long;
        [0, 1].map(|i| (2 * (a[i] + part(d[i])) - p[i]) as f64 / 1e6)
    }
    /// Its own angle, counter-clockwise on the screen.
    fn angle(self) -> f64 {
        let [a, b] = self.0;
        match self.plain() {
            Some(Mirror::Horizontal) => 90.,
            Some(Mirror::Vertical) => 0.,
            None => (a[1] - b[1]).atan2(b[0] - a[0]).to_degrees(),
        }
    }
    /// An angle seen in the mirror.
    fn reflected(self, a: f64) -> f64 {
        2. * self.angle() - a
    }
}
/// `PCB_TEXT::Mirror`: its place and its justification, not the letters.
pub(super) fn text(n: &mut Sexpr, axis: Axis) {
    move_to(n, &|p| axis.point(p));
    let was = n.get("at").and_then(|a| a.num(2)).unwrap_or(0.);
    let mut angle = axis.reflected(was).rem_euclid(360.);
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
fn hatching(zone: &mut Sexpr, axis: Axis) {
    let Some(fill) = zone.get_mut("fill") else { return };
    let turn = |n: &mut Sexpr| n.items_mut()[1] = num(whole(axis.reflected(n.num(0).unwrap_or(0.))));
    if let Some(h) = fill.get_mut("hatch_orientation") {
        turn(h);
    }
    if let Some(o) = fill.get_mut("thieving").and_then(|t| t.get_mut("orientation")) {
        turn(o);
    }
}
/// The mirror of an ellipse whose centre has been moved. Its angles then count the other way.
fn ellipse(n: &mut Sexpr, axis: Axis) {
    let Some(mut o) = ellipses::read(n) else { return };
    // Unlike the others this angle grows clockwise.
    o.turn = whole(-axis.reflected(-o.turn));
    o.part = o.part.map(|[from, to]| [-to, -from]);
    ellipses::write(n, &o);
}
/// `PCB_TEXTBOX::Mirror`. A box that is a rectangle only moves.
fn text_box(n: &mut Sexpr, axis: Axis) {
    if let (Some(a), Some(b)) = (n.xy("start"), n.xy("end")) {
        let half = |i: usize| (((a[i] + b[i]) * 1e6).round() / 2.).trunc() / 1e6;
        let middle = [half(0), half(1)];
        let to = axis.point(middle);
        let by = [to[0] - middle[0], to[1] - middle[1]];
        move_to(n, &|p| [p[0] + by[0], p[1] + by[1]]);
    } else {
        move_to(n, &|p| axis.point(p));
    }
    put_angle(n, axis.reflected(angle_of(n)));
    n.items_mut().retain(|c| c.key() != "render_cache");
}
/// A rectangle as the polygon that KiCad makes of it before a slanted mirror.
fn as_polygon(n: &mut Sexpr) {
    let (Some(a), Some(b)) = (n.xy("start"), n.xy("end")) else { return };
    let ([x, y], [r, d]) = ([a[0].min(b[0]), a[1].min(b[1])], [a[0].max(b[0]), a[1].max(b[1])]);
    let round = n.get("radius").and_then(|v| v.num(0)).unwrap_or(0.).clamp(0., ((r - x) / 2.).min((d - y) / 2.));
    let xy = |key: &str, p: XY| list(key, p.map(num));
    let mut all = vec![];
    if round <= 0. {
        all.extend([[x, y], [r, y], [r, d], [x, d]].map(|p| xy("xy", p)));
    } else {
        let (l, u, w, e) = (x + round, y + round, r - round, d - round);
        let whole = |v: f64| (v * 1e6).round() / 1e6;
        let off = whole(round * std::f64::consts::FRAC_1_SQRT_2);
        // As KiCad starts it, from the left or the top. A side that is round all over is one half circle.
        let arcs = match (whole(w - l) > 0., whole(e - u) > 0.) {
            (true, true) => vec![
                [[x, u], [l - off, u - off], [l, y]],
                [[w, y], [w + off, u - off], [r, u]],
                [[r, e], [w + off, e + off], [w, d]],
                [[l, d], [l - off, e + off], [x, e]],
            ],
            (false, true) => vec![[[x, u], [l, y], [r, u]], [[r, e], [l, d], [x, e]]],
            // KiCad makes one arc of a circle, that ends where it starts and so is nothing once it is read again.
            _ => vec![[[l, d], [x, u], [l, y]], [[w, y], [r, u], [w, d]]],
        };
        all.extend(arcs.into_iter().map(|[a, m, b]| list("arc", [xy("start", a), xy("mid", m), xy("end", b)])));
    }
    let items = n.items_mut();
    items[0] = atom("gr_poly");
    items.retain(|c| !matches!(c.key(), "start" | "end" | "radius"));
    items.insert(1, list("pts", all));
}
/// `PCB_GRID_ITEM::Mirror`.
fn grid(n: &mut Sexpr, axis: Axis) {
    let angle = whole(axis.reflected(angle_of(n)));
    let items = n.items_mut();
    items.retain(|c| c.key() != "angle");
    if angle != 0. {
        let at = items.iter().position(|c| c.key() == "spacing").map_or(items.len(), |i| i + 1);
        items.insert(at, list("angle", [num(angle)]));
    }
}
/// `PCB_TABLE::Mirror`: flipped, and its cells put back on their layer. From top to bottom it is turned by half before.
fn table(n: &mut Sexpr, center: XY, how: Mirror, chart: bool) {
    let axis = Axis::through(center, how);
    move_to(n, &|p| axis.point(p));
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
/// Whether KiCad mirrors such an item by itself. A table only stands upright or level.
fn goes(kind: &str, slanted: bool) -> bool {
    !matches!(kind, "footprint" | "target" | "dimension" | "barcode" | "group" | "generated") && !(slanted && is_table(kind))
}
fn is_table(kind: &str) -> bool {
    matches!(kind, "table" | "drill_chart" | "stackup_table")
}
#[cfg(test)]
pub(super) fn item(n: &mut Sexpr, axis: Axis) -> R<bool> {
    item_for(n, axis, None)
}
pub(super) fn item_for(n: &mut Sexpr, axis: Axis, board_version: Option<i64>) -> R<bool> {
    let (kind, plain) = (n.key().to_string(), axis.plain());
    if !goes(&kind, plain.is_none()) {
        return Ok(false);
    }
    match (kind.as_str(), plain) {
        ("gr_text", _) => text(n, axis),
        ("gr_text_box", _) => text_box(n, axis),
        (k, Some(how)) if is_table(k) => table(n, axis.0[0], how, k != "table"),
        _ => {
            if kind == "gr_rect" && plain.is_none() {
                as_polygon(n);
            }
            move_to(n, &|p| axis.point(p));
            match kind.as_str() {
                "gr_arc" => board_edits::swap_ends(n),
                "gr_ellipse" | "gr_ellipse_arc" => ellipse(n, axis),
                "image" => pictures::mirror_about_for(n, axis.angle(), board_version)?,
                "zone" => hatching(n, axis),
                "grid_item" => grid(n, axis),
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
    pub(super) fn mirrorable(&self, ids: &[u64], slanted: bool) -> R<(Vec<u64>, Skipped)> {
        if self.kind != KB_DOC_BOARD {
            return Err("This works on a board".into());
        }
        let promoted = self.promote_table_cells(ids)?;
        let (pieces, whole) = self.split_pieces(&promoted)?;
        let ids = self.drawn_items(&whole)?;
        let chosen: BTreeSet<u64> = ids.iter().copied().collect();
        let mut kinds = HashMap::new();
        for &id in &ids {
            kinds.insert(id, self.expression(self.get(id)?)?.key().to_string());
        }
        let stays = |id: &u64| !kinds.get(id).is_some_and(|k| goes(k, slanted));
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
    pub(super) fn mirrored(&self, ids: &[u64], axis: Axis) -> R<Vec<Sexpr>> {
        let board_version = (self.kind == KB_DOC_BOARD).then(|| self.file_version().ok()).flatten();
        let (pieces, whole) = self.split_pieces(&self.mirrorable(ids, axis.plain().is_none())?.0)?;
        let mut out = vec![];
        if !whole.is_empty() {
            for t in self.owners(&whole)? {
                let mut n = self.expression(t)?;
                if item_for(&mut n, axis, board_version)? {
                    out.push(n);
                }
            }
            // What holds tuning patterns and stacks of vias together goes with them.
            out.extend(self.stacks_mirrored(&whole, &|p| axis.point(p))?);
        }
        out.extend(self.with_pieces(&pieces, &mut |n| {
            text(n, axis);
            Ok(())
        })?);
        Ok(out)
    }
}

#[cfg(test)]
#[path = "mirrored_tests.rs"]
mod tests;
