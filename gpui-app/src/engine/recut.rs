//! Trim Shape and Extend Line or Arc on a board: which drawings a shape is cut by, and the cut written.
use super::board_edits::{Batch, identity};
use super::corner_cuts::{mm_of, nm};
use super::*;
use crate::canvas::class::{BACK, FRONT};
use crate::editors::recut::{Lead, No, Piece, Recut};
use crate::editors::sexpr::{Sexpr, atom, list, num};

fn read_piece(n: &Sexpr) -> Option<Piece> {
    let xy = |k: &str| n.xy(k).map(nm);
    Some(match n.key() {
        "gr_line" => Piece::Line([xy("start")?, xy("end")?]),
        "gr_rect" => Piece::Rect([xy("start")?, xy("end")?]),
        "gr_arc" => Piece::Arc([xy("start")?, xy("mid")?, xy("end")?]),
        "gr_circle" => {
            let (c, e) = (xy("center")?, xy("end")?);
            Piece::Circle(c, (e[0] - c[0]).hypot(e[1] - c[1]).round())
        }
        _ => return None,
    })
}
/// The drawing `n` with another shape. One that is opened, or closed, has nothing in it.
fn reshaped(n: &Sexpr, piece: &Piece) -> Sexpr {
    let (key, points) = match *piece {
        Piece::Line([a, b]) => ("gr_line", vec![("start", a), ("end", b)]),
        Piece::Rect([a, b]) => ("gr_rect", vec![("start", a), ("end", b)]),
        Piece::Arc([a, m, b]) => ("gr_arc", vec![("start", a), ("mid", m), ("end", b)]),
        Piece::Circle(c, r) => ("gr_circle", vec![("center", c), ("end", [c[0] + r, c[1]])]),
    };
    let mut out = n.clone();
    let other = n.key() != key;
    let items = out.items_mut();
    items[0] = atom(key);
    items.retain(|c| !(matches!(c.key(), "start" | "mid" | "end" | "center" | "radius") || other && c.key() == "fill"));
    items.splice(1..1, points.into_iter().map(|(k, p)| list(k, mm_of(p).map(num))));
    if other && key == "gr_circle" {
        let at = items.iter().position(|c| c.key() == "stroke").map_or(items.len(), |i| i + 1);
        items.insert(at, list("fill", [atom("no")]));
    }
    out
}

/// The drawings of a board that a shape can be cut by, read once for every state of it.
#[derive(Default)]
pub(super) struct Cutters {
    revision: Option<u64>,
    /// Which item each is, or is a part of.
    all: Vec<(usize, Piece)>,
}

impl Doc {
    fn read_cutters(&mut self) -> R<()> {
        if self.cutters.revision == Some(self.rev) {
            return Ok(());
        }
        let h = self.h;
        let drawn = (
            read(1 << 16, |p, n, want| unsafe { api().kb_scene_prims(h, p, n, want) })?,
            read(1 << 16, |p, n, want| unsafe { api().kb_scene_points(h, p, n, want) })?,
        );
        let mut all = vec![];
        for (i, t) in self.items.iter().enumerate().filter(|(_, t)| t.kind == KB_ITEM_GRAPHIC) {
            all.extend(self.pieces_drawn(&drawn, t)?.into_iter().map(|p| (i, p)));
        }
        self.cutters = Cutters { revision: Some(self.rev), all };
        Ok(())
    }
    /// What the drawing `t` is made of, where it stands on the board. As in KiCad an outline or a curve cuts nothing.
    fn pieces_drawn(&self, (prims, points): &(Vec<kicad_scene_Prim>, Vec<kicad_scene_Pt>), t: &Raw) -> R<Vec<Piece>> {
        let own = slice(prims, t.first_prim, t.prim_count)?;
        let p = |x: i64, y: i64| [x as f64, y as f64];
        let mut out = vec![];
        for q in own {
            match q.kind {
                KB_PRIM_LINE => out.push(Piece::Line([p(q.x0, q.y0), p(q.x1, q.y1)])),
                KB_PRIM_ARC => out.push(Piece::Arc([p(q.x0, q.y0), p(q.x1, q.y1), p(q.x2, q.y2)])),
                KB_PRIM_CIRCLE => out.push(Piece::Circle(p(q.x0, q.y0), q.x1 as f64)),
                KB_PRIM_POLYGON => {
                    // A rectangle is drawn as an outline, and only its text tells. One of a footprint at a slant is an
                    // outline to KiCad too.
                    let v: Vec<XY> = slice(points, q.first, q.count)?.iter().map(|q| p(q.x, q.y)).collect();
                    let side = |i: &usize| {
                        let (a, b) = (v[*i], v[(i + 1) % v.len()]);
                        [(a[0] - b[0]).abs(), (a[1] - b[1]).abs()]
                    };
                    let longest = (0..v.len()).max_by(|i, j| f64::total_cmp(&side(i)[0].hypot(side(i)[1]), &side(j)[0].hypot(side(j)[1])));
                    let straight = longest.is_some_and(|i| side(&i).into_iter().any(|d| d <= 1.));
                    if straight {
                        let by = |f: fn(f64, f64) -> f64| v.iter().copied().reduce(|a, b| [f(a[0], b[0]), f(a[1], b[1])]).unwrap_or_default();
                        out.push(Piece::Rect([by(f64::min), by(f64::max)]));
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }
    /// Whether what looks like a rectangle is one.
    fn is_rect(&self, t: &Raw) -> R<bool> {
        if t.parent == KB_NONE {
            return Ok(self.expression(*t)?.key() == "gr_rect");
        }
        // A footprint has the text of its drawings.
        let owner = self.expression(*self.items.get(t.parent as usize).ok_or("Invalid Blood parent")?)?;
        let own = uuid_text(t.uuid_hi, t.uuid_lo);
        Ok(owner.all("fp_rect").any(|n| identity(n).is_some_and(|u| u.arg(0).eq_ignore_ascii_case(&own))))
    }
    fn recut(&mut self, id: u64, source: Piece, at: XY, how: Recut, unseen: u16) -> R<Lead> {
        self.read_cutters()?;
        let index = *self.index.get(&id).ok_or("Unknown item")?;
        let layer = self.items[index].layer;
        let back = self.layers.iter().find(|l| l.name == "B.Cu").map(|l| l.id);
        let mut others = vec![];
        if let Some([x0, y0, x1, y1]) = source.reach(how, at) {
            for &(i, piece) in &self.cutters.all {
                let t = &self.items[i];
                // The side counts for all of a footprint, whatever layer a drawing of it is on.
                let hidden = self.items.get(t.parent as usize).is_some_and(|o| unseen & if Some(o.layer) == back { BACK } else { FRONT } != 0);
                if hidden {
                    continue;
                }
                // A box may be drawn a little smaller than what it is around.
                let near = t.x0 as f64 - 10. <= x1 && t.x1 as f64 + 10. >= x0 && t.y0 as f64 - 10. <= y1 && t.y1 as f64 + 10. >= y0;
                if i != index && t.layer == layer && near && (!matches!(piece, Piece::Rect(_)) || self.is_rect(t)?) {
                    others.push(piece);
                }
            }
        }
        let outcome = source.recut(how, at, &others);
        let by = outcome.iter().flat_map(|o| &o.by).map(|i| others[*i]).collect();
        Ok(Lead { id, source, outcome, by, unseen })
    }
    /// What a click at `at` would do to the one of these whose line is nearest.
    pub(super) fn recut_lead(&mut self, ids: &[u64], at: XY, how: Recut, unseen: u16) -> R<Option<Lead>> {
        if self.kind != KB_DOC_BOARD {
            return Ok(None);
        }
        let at = nm(at);
        let mut best: Option<(f64, u64, Piece)> = None;
        for &id in ids.iter().filter(|id| !pieces::is_piece(**id)) {
            let t = self.get(id)?;
            if t.kind != KB_ITEM_GRAPHIC || t.parent != KB_NONE {
                continue;
            }
            let Some(piece) = read_piece(&self.expression(t)?) else { continue };
            let fits = how == Recut::Trim || matches!(piece, Piece::Line(_) | Piece::Arc(_));
            let off = piece.off(at);
            if fits && best.is_none_or(|b| off < b.0) {
                best = Some((off, id, piece));
            }
        }
        let Some((_, id, piece)) = best else { return Ok(None) };
        // It is found all the same, so that one hears why.
        if Session::kind(self, id)?.1 {
            return Ok(Some(Lead { id, source: piece, outcome: Err(No::Locked), by: vec![], unseen }));
        }
        self.recut(id, piece, at, how, unseen).map(Some)
    }
    pub(super) fn recut_batch(&mut self, id: u64, at: XY, how: Recut, unseen: u16) -> R<Batch> {
        let lead = self.recut_lead(&[id], at, how, unseen)?.ok_or("Only drawn lines, arcs, circles and rectangles can be cut")?;
        let done = lead.outcome.map_err(|no| no.why(how))?;
        let n = self.expression(self.get(id)?)?;
        let mut batch = Batch::default();
        for (i, piece) in done.left.iter().enumerate() {
            let mut n = reshaped(&n, piece);
            if i > 0 {
                placement::renew(&mut n);
                batch.born.extend(identity(&n).map(|u| (u.arg(0).to_owned(), id)));
            }
            batch.put.push(n);
        }
        if batch.put.is_empty() {
            for id in self.groups.deletion(&[id]) {
                batch.gone.push(self.get(id)?);
            }
        }
        Ok(batch)
    }
}

impl Document {
    pub fn recut_lead(&mut self, ids: &[u64], at: XY, how: Recut, unseen: u16) -> Result<Option<Lead>, String> {
        let _turn = self.turn()?;
        self.engine.recut_lead(ids, at, how, unseen)
    }
}

#[cfg(test)]
#[path = "recut_tests.rs"]
mod tests;
