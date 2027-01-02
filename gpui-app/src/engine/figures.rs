//! The points of a zone or a drawing on a board, read from the item and put back into it.
use super::board_edits::Batch;
use super::dimensions::Dimension;
use super::*;
use crate::editors::{
    corners::Figure,
    sexpr::{Sexpr, atom, list, num},
};

/// A figure as its item draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    pub figure: Figure,
    pub layer: String,
    /// Of its line; a zone has none.
    pub width: f64,
}

/// Read-only tangent sources. The footprint stays a single selectable item.
/// Back-side graphics in a saved board already have their coordinates flipped.
pub(super) fn footprint_curves(fp: &Sexpr, layer: &str) -> R<Vec<Figure>> {
    let place = pads::Place::of(fp)?;
    let out = |p| place.out(p);
    Ok(fp.items().iter().filter(|n| {
        matches!(n.key(), "fp_line" | "fp_arc" | "fp_poly" | "fp_curve")
            && (layer.is_empty() || n.get("layer").is_some_and(|l| l.arg(0) == layer))
    }).filter_map(|n| Some(match drawing(n)? {
        Figure::Line(a, b) => Figure::Line(out(a), out(b)),
        Figure::Arc(a, m, b) => Figure::Arc(out(a), out(m), out(b)),
        Figure::Curve(points) => Figure::Curve(points.map(out)),
        Figure::Poly(rings) => Figure::Poly(rings.into_iter().map(|ring| ring.into_iter().map(out).collect()).collect()),
        _ => return None,
    })).collect())
}


/// A zone, for what goes before what.
#[derive(Clone, Debug, PartialEq)]
pub struct ZoneLine {
    pub id: u64,
    pub priority: u32,
    /// By name, one by one.
    pub layers: Vec<String>,
    /// The outline and the holes after it. An arc has only its three points here.
    pub outline: Vec<Vec<XY>>,
    /// It keeps things out and has no copper itself.
    pub rule: bool,
    pub filled: bool,
}

/// The board's zones as they were last read, by item, as long as they do not change. `None` for a teardrop.
#[derive(Default)]
pub(super) struct ZoneLines {
    rev: u64,
    known: HashMap<(u64, u64), Option<ZoneLine>>,
}
impl ZoneLines {
    /// The document is read anew at `rev`. `since` has the revision it was read at before and which items changed
    /// after that, if that can be told.
    pub fn follow(&mut self, rev: u64, since: Option<(u64, impl Fn((u64, u64)) -> bool)>) {
        match since {
            Some((was, changed)) if was == self.rev => self.known.retain(|id, _| !changed(*id)),
            _ => self.known.clear(),
        }
        self.rev = rev;
    }
    /// The zone with this id at `rev`, through `read` when it is not known.
    fn line(&mut self, rev: u64, id: (u64, u64), read: impl FnOnce() -> R<Option<ZoneLine>>) -> R<Option<ZoneLine>> {
        // Between a commit and the next read, and without an id of its own, nothing tells what changed.
        if rev != self.rev || id == (0, 0) {
            return read();
        }
        if let Some(line) = self.known.get(&id) {
            return Ok(line.clone());
        }
        let line = read()?;
        self.known.insert(id, line.clone());
        Ok(line)
    }
}

/// Blood gives a zone by its UUID, and some tools write boards where all zones have the nil one. Such a zone is
/// left out, so that the rest can still be had.
fn told(line: R<Option<ZoneLine>>) -> R<Option<ZoneLine>> {
    match line {
        Err(e) if e.ends_with(NOT_FOUND) => Ok(None),
        line => line,
    }
}
/// As `blood::status` has it.
const NOT_FOUND: &str = "item or history entry not found";

/// A zone without the points of its copper, which are nearly all of it. That it has some can still be told.
pub(super) fn without_fills(source: &str) -> String {
    const FILL: &str = "(filled_polygon";
    let (mut out, mut kept) = (String::new(), 0);
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    let mut fill = None;
    for (i, c) in source.bytes().enumerate() {
        match c {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            _ if quoted => {}
            b'(' => {
                depth += 1;
                // Only what belongs to the zone itself.
                if depth == 2 && source[i..].starts_with(FILL) && source.as_bytes().get(i + FILL.len()).is_some_and(|c| !c.is_ascii_alphanumeric() && *c != b'_') {
                    fill = Some(i + FILL.len());
                }
            }
            b')' => {
                if depth == 2 && let Some(from) = fill.take() {
                    out.push_str(&source[kept..from]);
                    kept = i;
                }
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    out.push_str(&source[kept..]);
    out
}

/// Whether a board `gr_text_box` has a quarter-turn angle: `Some(true)` for 90°/270° (swapped
/// axes about the centre), `Some(false)` for 0°/180°, `None` for non-orthogonal angles.
fn textbox_quarter(n: &Sexpr) -> Option<bool> {
    let angle = n.get("angle").and_then(|a| a.num(0)).unwrap_or(0.).rem_euclid(360.);
    let quarter = (angle / 90.).round();
    if (angle - quarter * 90.).abs() >= 1e-6 {
        return None;
    }
    Some((quarter as i64).rem_euclid(2) == 1)
}
fn box_bounds(a: XY, b: XY, swap: bool) -> [XY; 2] {
    let min = [a[0].min(b[0]), a[1].min(b[1])];
    let max = [a[0].max(b[0]), a[1].max(b[1])];
    if !swap {
        return [min, max];
    }
    let c = [(min[0] + max[0]) / 2., (min[1] + max[1]) / 2.];
    let h = [(max[0] - min[0]) / 2., (max[1] - min[1]) / 2.];
    [[c[0] - h[1], c[1] - h[0]], [c[0] + h[1], c[1] + h[0]]]
}
/// The corners of `(pts …)`. None when there are arcs among them.
fn corners(n: &Sexpr) -> Option<Vec<XY>> {
    let points = &n.get("pts")?.items()[1..];
    points.iter().map(|p| if p.key() == "xy" { Some([p.num(0)?, p.num(1)?]) } else { None }).collect()
}
/// An arc of an outline as the points that KiCad has for it, with its end.
fn bent(arc: &Sexpr) -> Option<Vec<XY>> {
    let end = arc.xy("end")?;
    let mut out = zone_shapes::straightened(arc.xy("start")?, arc.xy("mid")?, end);
    out.push(end);
    out.dedup();
    Some(out)
}
/// The corners of a closed `(pts …)`, with every point of its arcs, as KiCad has its handles.
fn ring(n: &Sexpr) -> Option<Vec<XY>> {
    let points = &n.get("pts")?.items()[1..];
    if points.iter().all(|p| p.key() != "arc") {
        return corners(n);
    }
    let mut out = vec![];
    for p in points {
        if p.key() == "arc" { out.extend(bent(p)?) } else { out.push([p.num(0)?, p.num(1)?]) }
    }
    out.dedup();
    if out.len() > 1 && out.first() == out.last() {
        out.pop();
    }
    Some(out)
}
/// Every arc in outlines, with its points. One that is all but flat has only its two ends.
fn arcs<'a>(outlines: impl Iterator<Item = &'a Sexpr>) -> Vec<(Sexpr, Vec<XY>)> {
    let all = outlines.filter_map(|n| n.get("pts")).flat_map(|p| p.all("arc"));
    all.filter_map(|a| Some((a.clone(), bent(a)?))).filter(|a| a.1.len() > 1).collect()
}
/// The outline through these points. An arc that still has all of its own stays one, where KiCad makes
/// straight pieces of every arc as soon as one point is moved.
fn closed(v: &[XY], arcs: &[(Sexpr, Vec<XY>)]) -> Sexpr {
    let n = v.len();
    let mut starts: HashMap<usize, (&Sexpr, usize)> = HashMap::new();
    for (arc, run) in arcs.iter().filter(|a| a.1.len() <= n + 1) {
        let fits = |i: &usize| run.iter().enumerate().all(|(k, p)| v[(i + k) % n] == *p);
        if let Some(i) = (0..n).find(fits) {
            starts.insert(i, (arc, run.len() - 1));
        }
    }
    // The list may begin within an arc, which is written whole.
    let first = starts.iter().find(|(i, (_, sides))| **i + sides > n).map_or(0, |(i, _)| *i);
    let (mut out, mut k, mut ended) = (vec![], 0, false);
    while k < n {
        if let Some((arc, sides)) = starts.get(&((first + k) % n)) {
            out.push((*arc).clone());
            k += sides;
            ended = true;
        } else {
            // An arc before it ends here already.
            if !ended {
                out.push(list("xy", v[(first + k) % n].map(num)));
            }
            k += 1;
            ended = false;
        }
    }
    list("pts", out)
}
fn figure(n: &Sexpr) -> Option<Figure> {
    figure_with(n, false)
}
fn figure_with(n: &Sexpr, legacy_dpi: bool) -> Option<Figure> {
    Some(match n.key() {
        "dimension" => Figure::Dimension(Box::new(Dimension::read(n)?)),
        "gr_line" => Figure::Line(n.xy("start")?, n.xy("end")?),
        "gr_rect" => Figure::RoundedRect(
            n.xy("start")?,
            n.xy("end")?,
            n.get("radius").and_then(|r| r.num(0)).unwrap_or(0.),
        ),
        "gr_text_box" => {
            let swap = textbox_quarter(n)?;
            let [a, b] = box_bounds(n.xy("start")?, n.xy("end")?, swap);
            Figure::Rect(a, b)
        }
        "image" => Figure::Picture(Box::new(pictures::box_of_for(n, legacy_dpi)?)),
        "table" => Figure::Table(Box::new(plates::table_box(n)?)),
        "gr_circle" => Figure::Circle(n.xy("center")?, n.xy("end")?),
        "gr_arc" => Figure::Arc(n.xy("start")?, n.xy("mid")?, n.xy("end")?),
        "gr_curve" => Figure::Curve(corners(n)?.try_into().ok()?),
        "gr_ellipse" | "gr_ellipse_arc" => Figure::Oval(ellipses::read(n)?),
        "gr_poly" => Figure::Poly(vec![ring(n)?]),
        // KiCad draws teardrops itself.
        "zone" if n.get("attr").is_none_or(|a| a.get("teardrop").is_none()) => {
            Figure::Poly(n.all("polygon").map(ring).collect::<Option<Vec<_>>>().filter(|v| !v.is_empty())?)
        }
        "generated" => Figure::Poly(vec![crate::editors::stitching::Area::read(n)?.outline]),
        _ => return None,
    })
}
pub(super) fn pts(v: &[XY]) -> Sexpr {
    list("pts", v.iter().map(|p| list("xy", p.map(num))))
}
/// The item with these points. It keeps what kind it is.
fn put(n: &mut Sexpr, figure: &Figure) -> R<()> {
    if let ("dimension", Figure::Dimension(d)) = (n.key(), figure) {
        d.write(n);
        return Ok(());
    }
    let kind = n.key().to_owned();
    let mut set = |key: &str, p: &XY| n.set(list(key, p.map(num)));
    match (kind.as_str(), figure) {
        ("gr_line", Figure::Line(a, b)) | ("gr_rect", Figure::Rect(a, b)) => {
            set("start", a);
            set("end", b);
        }
        ("gr_text_box", Figure::Rect(a, b)) => {
            let swap = textbox_quarter(n).ok_or("That text box is turned to a non-orthogonal angle")?;
            let [start, end] = box_bounds(*a, *b, swap);
            n.set(list("start", start.map(num)));
            n.set(list("end", end.map(num)));
            n.items_mut().retain(|c| c.key() != "render_cache");
        }
        ("gr_rect", Figure::RoundedRect(a, b, r)) => {
            set("start", a);
            set("end", b);
            if *r > 1e-6 {
                n.set(list("radius", [num(*r)]));
            } else {
                n.items_mut().retain(|c| c.key() != "radius");
            }
        }
        ("image", Figure::Picture(p)) => pictures::write_box(n, p),
        ("table", Figure::Table(t)) => plates::write_table_box(n, t)?,
        ("gr_circle", Figure::Circle(c, e)) => {
            set("center", c);
            set("end", e);
        }
        ("gr_arc", Figure::Arc(a, m, b)) => {
            set("start", a);
            set("mid", m);
            set("end", b);
        }
        ("gr_curve", Figure::Curve(v)) => n.set(pts(v)),
        ("gr_ellipse" | "gr_ellipse_arc", Figure::Oval(o)) => ellipses::write(n, o),
        ("gr_poly", Figure::Poly(all)) if all.len() == 1 => {
            let arcs = arcs(std::iter::once(&*n));
            n.set(closed(&all[0], &arcs));
        }
        ("generated", Figure::Poly(all)) if all.len() == 1 => n.set(list("outline", [pts(&all[0])])),
        ("zone", Figure::Poly(all)) => {
            let arcs = arcs(n.all("polygon"));
            let items = n.items_mut();
            let at = items.iter().position(|c| c.key() == "polygon").ok_or("The zone has no outline")?;
            items.retain(|c| c.key() != "polygon");
            items.splice(at..at, all.iter().map(|v| list("polygon", [closed(v, &arcs)])));
        }
        _ => return Err("That is not a shape for this item".into()),
    }
    Ok(())
}

/// A drawing of a footprint under the name that it has on a board. A symbol's go by the names of a sheet.
fn on_board(n: &Sexpr) -> Option<Sexpr> {
    let key = n.key();
    let name = match key.strip_prefix("fp_") {
        Some(shape) => format!("gr_{shape}"),
        None if matches!(key, "zone" | "image" | "dimension") => key.to_owned(),
        None => return None,
    };
    let mut n = n.clone();
    n.items_mut()[0] = atom(&name);
    Some(n)
}
/// A symbol has its Y up, and a text box in it goes down from its first corner.
fn upright(n: &mut Sexpr) -> bool {
    let (Some(at), Some(size)) = (n.xy("at"), n.xy("size")) else { return false };
    let down = n.key() == "text_box" && size[1] < 0.;
    if down {
        lie(n, at, size);
    }
    down
}
/// The same box from its other end in Y.
fn lie(n: &mut Sexpr, at: XY, size: XY) {
    let turn = n.get("at").and_then(|a| a.num(2));
    n.set(list("at", [at[0], at[1] + size[1]].into_iter().chain(turn).map(num)));
    n.set(list("size", [num(size[0]), num(-size[1])]));
}
/// The points of a drawing in a footprint or a symbol, in the coordinates of its file.
pub(crate) fn drawing(n: &Sexpr) -> Option<Figure> {
    match on_board(n) {
        Some(n) => figure(&n),
        None => {
            let mut n = n.clone();
            upright(&mut n);
            sheet_figures::figure(&n)
        }
    }
}
/// That drawing with other points.
pub(crate) fn drawing_with(n: &Sexpr, new: &Figure) -> R<Sexpr> {
    allowed(new, || drawing(n))?;
    let Some(mut out) = on_board(n) else {
        let mut out = n.clone();
        let down = upright(&mut out);
        sheet_figures::put(&mut out, new)?;
        if let (true, Some(at), Some(size)) = (down, out.xy("at"), out.xy("size")) {
            lie(&mut out, at, size);
        }
        return Ok(out);
    };
    put(&mut out, new)?;
    out.items_mut()[0] = atom(n.key());
    Ok(out)
}
/// Whether an item may get these points.
fn allowed(new: &Figure, was: impl Fn() -> Option<Figure>) -> R<()> {
    for p in new.grips() {
        units(p.1[0])?;
        units(p.1[1])?;
    }
    if new.flat() {
        return Err("Nothing would be left of it".into());
    }
    // One that crosses itself already may be put right step by step.
    if new.crosses() && !was().is_some_and(|f| f.crosses()) {
        return Err("The outline would cross itself".into());
    }
    Ok(())
}

impl Doc {
    /// By item, as those in a footprint all go by its id.
    pub(super) fn read_dimensions(&self) -> HashMap<u32, Dimension> {
        let plain = self.plain_pens();
        let mut out = HashMap::new();
        // Those in a footprint may have no id of their own, or that of another copy, so they are counted off.
        let mut open: Option<(u32, std::vec::IntoIter<Sexpr>)> = None;
        for (i, t) in self.items.iter().enumerate().filter(|(_, t)| self.kind == KB_DOC_BOARD && t.kind == KB_ITEM_DIMENSION) {
            let n = if t.parent == KB_NONE {
                self.expression(*t).ok()
            } else {
                if open.as_ref().is_none_or(|(parent, _)| *parent != t.parent) {
                    let part = self.items.get(t.parent as usize).and_then(|part| self.expression(*part).ok());
                    let inside: Vec<Sexpr> = part.map_or(vec![], |part| part.all("dimension").cloned().collect());
                    open = Some((t.parent, inside.into_iter()));
                }
                open.as_mut().and_then(|(_, inside)| inside.next())
            };
            out.extend(n.and_then(|n| Some((i as u32, Dimension::read_as(&n, plain)?))));
        }
        out
    }
    /// The zones, without the teardrops, which KiCad looks after.
    pub(super) fn zones(&self) -> R<Vec<ZoneLine>> {
        let mut out: Vec<ZoneLine> = vec![];
        let mut known = self.zone_lines.borrow_mut();
        for (t, &id) in self.items.iter().zip(&self.ids) {
            // Those in a footprint are not in the board's own order.
            if self.kind != KB_DOC_BOARD || t.kind != KB_ITEM_ZONE || t.parent != KB_NONE {
                continue;
            }
            let line = known.line(self.rev, (t.uuid_hi, t.uuid_lo), || self.zone_line(*t, id));
            if let Some(line) = told(line)? && !out.iter().any(|z| z.id == id) {
                out.push(line);
            }
        }
        Ok(out)
    }
    /// What the file has of one zone, apart from its copper. `None` for a teardrop.
    fn zone_line(&self, t: Raw, id: u64) -> R<Option<ZoneLine>> {
        let n = sexpr::parse(&without_fills(&self.source(t)?)).map_err(|e| format!("Item parse: {e:?}"))?;
        if n.key() != "zone" || n.get("attr").is_some_and(|a| a.get("teardrop").is_some()) {
            return Ok(None);
        }
        let copper = || self.layers.iter().filter(|l| l.copper).map(|l| l.name.clone());
        let mut layers = vec![];
        for name in n.get("layers").or(n.get("layer")).map_or(&[][..], |l| &l.items()[1..]).iter().map(Sexpr::text) {
            match name.as_str() {
                "*.Cu" => layers.extend(copper()),
                "F&B.Cu" => layers.extend(["F.Cu".into(), "B.Cu".into()]),
                _ => layers.push(name),
            }
        }
        let place = |p: &Sexpr| match p.key() {
            "arc" => ["start", "mid", "end"].iter().filter_map(|k| p.xy(k)).collect(),
            _ => p.num(0).zip(p.num(1)).map(|(x, y)| [x, y]).into_iter().collect::<Vec<XY>>(),
        };
        let outline = n.all("polygon").filter_map(|p| p.get("pts")).map(|p| p.items()[1..].iter().flat_map(place).collect()).collect();
        let priority = n.get("priority").and_then(|p| p.arg(0).parse().ok()).unwrap_or(0);
        Ok(Some(ZoneLine { id, priority, layers, outline, rule: n.get("keepout").is_some(), filled: n.get("filled_polygon").is_some() }))
    }
    pub(super) fn unfill(&self, ids: &[u64]) -> R<Batch> {
        let mut batch = Batch::default();
        for id in ids {
            let mut n = self.expression(self.get(*id)?)?;
            n.items_mut().retain(|c| !matches!(c.key(), "filled_polygon" | "fill_segments"));
            batch.put.push(n);
        }
        Ok(batch)
    }
    /// The points of an item that has some to take hold of.
    pub(super) fn figure(&self, id: u64) -> R<Option<Drawn>> {
        if self.kind != KB_DOC_BOARD {
            return self.sheet_figure(id);
        }
        let n = self.expression(self.get(id)?)?;
        let width = n.get("stroke").and_then(|s| s.get("width")).and_then(|w| w.num(0)).unwrap_or(0.);
        let layer = n.get("layer").or(n.get("layers")).map(|l| l.arg(0)).unwrap_or_default();
        let dimension = Dimension::read_as(&n, self.plain_pens()).map(|d| Figure::Dimension(Box::new(d)));
        let legacy_dpi = self.is_legacy_picture_dpi();
        Ok(dimension.or_else(|| figure_with(&n, legacy_dpi)).map(|figure| Drawn { figure, layer, width }))
    }
    /// New points for an item, and a second one like it with `also`.
    pub(super) fn redraw(&self, id: u64, figure: &Figure, also: Option<&Figure>) -> R<Batch> {
        let mut n = self.expression(self.get(id)?)?;
        let legacy_dpi = self.is_legacy_picture_dpi();
        for new in [Some(figure), also].into_iter().flatten() {
            allowed(new, || figure_with(&n, legacy_dpi))?;
        }
        let mut batch = Batch::default();
        if let Some(also) = also {
            let mut second = n.clone();
            put(&mut second, also)?;
            placement::renew(&mut second);
            batch.put.push(second);
        }
        put(&mut n, figure)?;
        batch.put.insert(0, n);
        Ok(batch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::corners::Grip;

    #[test]
    fn the_copper_of_a_zone_is_left_out_and_nothing_else() {
        let zone = r#"(zone (net 1) (net_name "a\")(filled_polygon") (layers "F.Cu" "B.Cu") (priority 3)
            (fill yes (filled_polygon_x 1) (in (filled_polygon 2)))
            (polygon (pts (xy 1 2) (xy 3 4)))
            (filled_polygon (layer "F.Cu") (island) (pts (xy 1 2) (arc (start 1 1) (mid 2 2) (end 3 3))))
            (filled_polygon
                (layer "B.Cu)") (pts (xy 5 6))) (after yes))"#;
        let want = sexpr::parse(&zone.replace(r#" (layer "F.Cu") (island) (pts (xy 1 2) (arc (start 1 1) (mid 2 2) (end 3 3)))"#, "").replace(r#"(layer "B.Cu)") (pts (xy 5 6))"#, "")).unwrap();
        let got = sexpr::parse(&without_fills(zone)).unwrap();
        assert_eq!(got, want);
        assert_eq!(got.all("filled_polygon").count(), 2);
        for plain in ["(zone)", "(zone (polygon (pts (xy 1 2))))", ""] {
            assert_eq!(without_fills(plain), plain);
        }
    }

    #[test]
    fn a_zone_that_cannot_be_asked_for_is_left_out() {
        let zone = ZoneLine { id: 1, priority: 0, layers: vec![], outline: vec![], rule: false, filled: true };
        let gone = status("read", kicad_blood_sys::KB_E_NOT_FOUND).unwrap_err();
        assert!(matches!(told(Err(gone)), Ok(None)));
        assert!(matches!(told(Ok(Some(zone))), Ok(Some(z)) if z.id == 1));
        // Anything else that is wrong is still said.
        for other in [kicad_blood_sys::KB_E_BUSY, kicad_blood_sys::KB_E_PARSE] {
            assert!(told(Err(status("read", other).unwrap_err())).is_err());
        }
    }
    /// A board whose zones all have the nil UUID, beside one that has its own.
    #[test]
    #[ignore = "requires the real Blood library"]
    fn zones_with_the_nil_uuid_do_not_hide_the_others() {
        let path = std::env::temp_dir().join(format!("nil-zones-{}.kicad_pcb", std::process::id()));
        let zone = |id: &str, x: f64| format!(r#"(zone (net "GND") (net_name "GND") (layer "F.Cu") (uuid "{id}") (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2) (fill yes (thermal_gap 0.3) (thermal_bridge_width 0.3))
            (polygon (pts (xy {x} 0) (xy {} 0) (xy {x} 9))))"#, x + 9.);
        let nil = "00000000-0000-0000-0000-000000000000";
        std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4")
            (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup) {} {} {})"#,
            zone(nil, 0.), zone("11111111-0000-4000-8000-000000000001", 20.), zone(nil, 40.))).unwrap();
        let mut doc = Document::open(&path).unwrap();
        let zones = doc.zones().unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(zones.iter().any(|z| z.outline[0][0] == [20., 0.]), "{zones:?}");
    }

    #[test]
    fn a_zone_is_read_again_only_when_it_changed() {
        let zone = |id: u64| ZoneLine { id, priority: 0, layers: vec!["F.Cu".into()], outline: vec![], rule: false, filled: true };
        let reads = std::cell::Cell::new(0);
        let mut lines = ZoneLines::default();
        let mut ask = |lines: &mut ZoneLines, rev: u64, id: u64| {
            let was = reads.get();
            let line = lines.line(rev, (1, id), || {
                reads.set(reads.get() + 1);
                Ok(Some(zone(id)))
            });
            assert_eq!(line.unwrap().unwrap(), zone(id));
            reads.get() > was
        };
        lines.follow(4, None::<(u64, fn((u64, u64)) -> bool)>);
        assert!(ask(&mut lines, 4, 7) && ask(&mut lines, 4, 8));
        assert!(!ask(&mut lines, 4, 7) && !ask(&mut lines, 4, 8));
        // Something was committed and the document not read since.
        assert!(ask(&mut lines, 5, 7) && ask(&mut lines, 5, 7));
        // Only the one that changed.
        lines.follow(5, Some((4, |id| id == (1, 8))));
        assert!(!ask(&mut lines, 5, 7) && ask(&mut lines, 5, 8) && !ask(&mut lines, 5, 8));
        // Read at another revision than what the changes count from, or nobody can tell what changed.
        lines.follow(7, Some((6, |_| false)));
        assert!(ask(&mut lines, 7, 7));
        lines.follow(8, None::<(u64, fn((u64, u64)) -> bool)>);
        assert!(ask(&mut lines, 8, 7));
        // What has no id, and what cannot be read, is not kept.
        for _ in 0..2 {
            let mut read = false;
            lines.line(8, (0, 0), || { read = true; Ok(None) }).unwrap();
            assert!(read);
            assert!(lines.line(8, (1, 9), || Err("no".into())).is_err());
        }
    }

    #[test]
    fn footprint_curves_seed_tangents_in_board_coordinates() {
        use crate::editors::{arc_draw::Seed, sexpr::parse};
        let fp = parse(r#"(footprint "part" (layer "B.Cu")
            (transform (translate 20 15) (rotate 90) (scale 2 2))
            (fp_line (start 0 1) (end 2 1) (layer "B.SilkS"))
            (fp_arc (start 2 1) (mid 3 2) (end 4 1) (layer "B.SilkS"))
            (fp_curve (pts (xy 0 0) (xy 1 1) (xy 2 1) (xy 3 0)) (layer "F.Fab"))
            (fp_poly (pts (xy 0 0) (xy 1 0) (xy 0 1)) (layer "F.Fab")))"#).unwrap();
        let silk = footprint_curves(&fp, "B.SilkS").unwrap();
        assert_eq!(silk.len(), 2);
        assert_eq!(silk[0], Figure::Line([22., 15.], [22., 11.]));
        assert_eq!(silk[1], Figure::Arc([22., 11.], [24., 9.], [22., 7.]));
        for f in silk {
            assert_eq!(Seed::on(&f, [22.01, 11.], 0.05).unwrap().at, [22., 11.]);
        }
        assert_eq!(footprint_curves(&fp, "").unwrap().len(), 4);
        assert!(footprint_curves(&fp, "F.SilkS").unwrap().is_empty());
    }

    #[test]
    fn points_go_in_and_out() {
        for text in [
            r#"(gr_line (start 0 0) (end 4 0) (stroke (width 0.1)) (layer "Edge.Cuts"))"#,
            r#"(gr_rect (start 0 0) (end 4 3) (radius 1) (layer "F.SilkS"))"#,
            r#"(gr_text_box "notes" (start 0 0) (end 10 6) (layer "F.SilkS"))"#,
            "(gr_circle (center 1 1) (end 3 1) (fill no))",
            "(gr_arc (start 1 0) (mid 0 1) (end -1 0))",
            "(gr_curve (pts (xy 0 0) (xy 1 1) (xy 2 1) (xy 3 0)))",
            "(gr_poly (pts (xy 0 0) (xy 1 1) (xy 2 0)) (fill yes))",
            r#"(zone (net "GND") (polygon (pts (xy 0 0) (xy 9 0) (xy 9 9))) (polygon (pts (xy 5 1) (xy 6 1) (xy 6 2))) (filled_polygon (pts (xy 7 7))))"#,
        ] {
            let was = sexpr::parse(text).unwrap();
            let mut n = was.clone();
            let f = figure(&was).unwrap();
            put(&mut n, &f).unwrap();
            assert_eq!(n.compact(), was.compact());
            let grip = f.grips()[0].0;
            let changed = f.moved(grip, [-2., -1.5]);
            put(&mut n, &changed).unwrap();
            assert_eq!(figure(&n).unwrap(), changed);
            // A line's ends only.
            assert_eq!(n.items().len(), was.items().len());
        }
        for text in [
            "(gr_text \"x\" (at 0 0))",
            r#"(gr_text_box "tilted" (start 0 0) (end 10 6) (angle 45) (layer "F.SilkS"))"#,
            r#"(gr_text_box "pts" (pts (xy 0 0) (xy 10 0) (xy 10 6) (xy 0 6)) (layer "F.SilkS"))"#,
            "(zone (attr (teardrop (type padvia))) (polygon (pts (xy 0 0) (xy 9 0) (xy 9 9))))",
        ] {
            assert_eq!(figure(&sexpr::parse(text).unwrap()), None);
        }
        // Board text box handles use displayed rotated bounds at 90°/270°, swap back on write,
        // normalize start/end, and drop stale render_cache.
        let mut tbox = sexpr::parse(
            r#"(gr_text_box "notes" (start 0 0) (end 20 10) (angle 90) (layer "F.SilkS") (render_cache "KiCad Font" 0 (polygon (pts (xy 0 0)))))"#,
        )
        .unwrap();
        let tf = figure(&tbox).unwrap();
        assert_eq!(tf, Figure::Rect([5., -5.], [15., 15.]));
        let resized = tf.moved(Grip::Side(0, 1), [19., 5.]);
        assert_eq!(resized, Figure::Rect([5., -5.], [19., 15.]));
        put(&mut tbox, &resized).unwrap();
        assert_eq!(tbox.xy("start"), Some([2., -2.]));
        assert_eq!(tbox.xy("end"), Some([22., 12.]));
        assert_eq!(tbox.get("angle").and_then(|a| a.num(0)), Some(90.));
        assert!(tbox.get("render_cache").is_none());

        let small90 = sexpr::parse(r#"(gr_text_box "s" (start 0 0) (end 10 4) (angle 270) (layer "F.SilkS"))"#).unwrap();
        assert_eq!(figure(&small90), Some(Figure::Rect([3., -3.], [7., 7.])));
        assert!(put(&mut sexpr::parse("(gr_line (start 0 0) (end 1 1))").unwrap(), &Figure::Rect([0.; 2], [1.; 2])).is_err());

        // Corner radius handle updates and removes (radius …) on gr_rect.
        let mut rect = sexpr::parse(r#"(gr_rect (start 0 0) (end 10 6) (radius 1) (layer "F.SilkS"))"#).unwrap();
        let f = figure(&rect).unwrap();
        let bigger = f.moved(Grip::Point(1), [8., 0.]);
        put(&mut rect, &bigger).unwrap();
        assert_eq!(rect.get("radius").and_then(|r| r.num(0)), Some(2.));
        let sharp = bigger.moved(Grip::Point(1), [10., 0.]);
        put(&mut rect, &sharp).unwrap();
        assert!(rect.get("radius").is_none());

        // Picture handles read and write (at …) and (scale …).
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(30, 10, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let mut img = sexpr::parse(&format!(r#"(image (at 10 20) (layer "F.SilkS") (data "{b64}"))"#)).unwrap();
        let pf = figure(&img).unwrap();
        let moved = pf.moved(Grip::Point(0), [15., 25.]);
        put(&mut img, &moved).unwrap();
        assert_eq!(img.xy("at"), Some([15., 25.]));
        assert!(img.get("scale").is_none());
        let br = moved.grips()[2].1;
        let tl = moved.grips()[0].1;
        let doubled = moved.moved(Grip::Corner(0, 2), [tl[0] + (br[0] - tl[0]) * 2., tl[1] + (br[1] - tl[1]) * 2.]);
        put(&mut img, &doubled).unwrap();
        assert!((img.get("scale").and_then(|s| s.num(0)).unwrap() - 2.).abs() < 1e-4);

        // Table handles resize columns and rows and re-lay out cells.
        let mut tbl = sexpr::parse(
            r#"(table (column_count 2) (layer "F.SilkS") (column_widths 4 6) (row_heights 2 3)
                (cells
                    (table_cell "A1" (start 0 0) (end 4 2))
                    (table_cell "B1" (start 4 0) (end 10 2))
                    (table_cell "A2" (start 0 2) (end 4 5))
                    (table_cell "B2" (start 4 2) (end 10 5))))"#,
        )
        .unwrap();
        let tf = figure(&tbl).unwrap();
        let resized = tf.moved(Grip::Point(0), [7., 0.]).moved(Grip::Point(2), [0., 4.]);
        put(&mut tbl, &resized).unwrap();
        assert_eq!(tbl.get("column_widths").and_then(|w| w.num(0)), Some(7.));
        assert_eq!(tbl.get("row_heights").and_then(|h| h.num(0)), Some(4.));
        assert_eq!(tbl.get("cells").unwrap().all("table_cell").nth(1).unwrap().xy("start"), Some([7., 0.]));
    }

    #[test]
    fn an_outline_keeps_the_arcs_that_are_not_touched() {
        let of = |pts: &str| sexpr::parse(&format!("(gr_poly (pts {pts}))")).unwrap();
        let (one, two) = ("(arc (start 0 0) (mid 1 -1) (end 2 0))", "(arc (start 2 0) (mid 5 3) (end 2 6))");
        let circle = "(arc (start 0 0) (mid 4 0) (end 0 0))".to_owned();
        for pts in [format!("{one} (xy 1 3)"), format!("{one} {two} (xy 0 6)"), format!("(xy 0 6) {one} {two}"), format!("(xy 9 9) (xy 0 6) {one}"), circle] {
            let was = of(&pts);
            let mut n = was.clone();
            let f = figure(&was).unwrap();
            put(&mut n, &f).unwrap();
            assert_eq!(n.compact(), was.compact());
        }
        // One that ends where the list begins. The corners keep their numbers.
        let mut n = of("(xy 2 0) (xy 1 3) (arc (start 0 0) (mid 1 -1) (end 2 0))");
        let f = figure(&n).unwrap();
        put(&mut n, &f).unwrap();
        assert_eq!((figure(&n).unwrap(), n.get("pts").unwrap().all("arc").count()), (f, 1));

        let was = of(&format!("{one} {two} (xy 0 6)"));
        let f = figure(&was).unwrap();
        let Figure::Poly(all) = &f else { panic!() };
        let at = |p: XY| all[0].iter().position(|q| *q == p).unwrap();
        let after = |grip: Grip, to: XY| {
            let mut n = was.clone();
            let f = f.moved(grip, to);
            put(&mut n, &f).unwrap();
            assert_eq!(figure(&n).unwrap(), f);
            n.get("pts").unwrap().all("arc").count()
        };
        assert_eq!(after(Grip::Corner(0, at([0., 6.])), [-1., 7.]), 2);
        assert_eq!(after(Grip::Corner(0, at([0., 0.]) + 3), [1., -2.]), 1);
        // The point they share.
        assert_eq!(after(Grip::Corner(0, at([2., 0.])), [2.5, 0.5]), 0);
        // An arc so flat that KiCad has only its ends stays too, until one of them is moved.
        let was = of("(arc (start 0 0) (mid 1 -0.0004) (end 2 0)) (xy 2 2) (xy 0 2)");
        for (corner, left) in [(3, 1), (2, 1), (0, 0), (1, 0)] {
            let mut n = was.clone();
            let f = figure(&was).unwrap().moved(Grip::Corner(0, corner), [-1., 3.]);
            put(&mut n, &f).unwrap();
            assert_eq!((figure(&n).unwrap(), n.get("pts").unwrap().all("arc").count()), (f, left));
        }
        // Taking a corner away before them changes where the list begins, not the arcs.
        let mut n = of(&format!("(xy -3 0) (xy -3 6) (xy -4 7) {one} {two}"));
        let Some(crate::editors::corners::Left::Figure(less)) = figure(&n).unwrap().without(Grip::Corner(0, 0)) else { panic!() };
        put(&mut n, &less).unwrap();
        assert_eq!(n.get("pts").unwrap().all("arc").count(), 2);
    }

    /// On KICAD_TEST_BOARD: every zone and drawing has a corner moved, some get or lose one, and
    /// undo gives the same bytes. The board in KICAD_TEST_OUT is for KiCad to read.
    #[test]
    #[ignore = "requires KICAD_TEST_BOARD, KICAD_TEST_OUT and the real Blood library"]
    fn corners_on_a_real_board() {
        let env = |k: &str| PathBuf::from(std::env::var_os(k).unwrap());
        let mut doc = Document::open(&env("KICAD_TEST_BOARD")).unwrap();
        let before = doc.text().unwrap();
        let ids: Vec<u64> = doc.lines().unwrap().iter().filter(|l| matches!(l.class, Class::Zone | Class::Shape)).map(|l| l.id).collect();
        // Emptied and filled is as it was; so is a zone that goes to the top and back by undo.
        let zones = doc.zones().unwrap();
        let filled: Vec<u64> = zones.iter().filter(|z| z.filled).map(|z| z.id).collect();
        if !filled.is_empty() {
            doc.apply(&Edit::Unfill { ids: filled.clone() }).unwrap();
            assert!(!doc.zones().unwrap().iter().any(|z| z.filled));
            doc.undo().unwrap();
        }
        assert!(doc.text().unwrap() == before);
        eprintln!("result: {} zones, {} filled", zones.len(), filled.len());
        let (mut steps, mut refused, mut none, mut slowest) = (0, 0, 0, std::time::Duration::ZERO);
        for (k, &id) in ids.iter().take(60).enumerate() {
            let Some(drawn) = doc.figure(id).unwrap() else {
                none += 1;
                continue;
            };
            let grips = drawn.figure.grips();
            let (grip, at) = grips[k % grips.len()];
            let whole = |v: f64| (v * 1e6).round() / 1e6;
            let mut figure = drawn.figure.moved(grip, [whole(at[0] + 0.25), whole(at[1] - 0.5)]);
            let mut also = None;
            if k % 3 == 1 {
                if let Some(cut) = figure.with_corner(at) {
                    (figure, also) = cut;
                }
            }
            if let (true, Some(crate::editors::corners::Left::Figure(f))) = (k % 3 == 2, figure.without(Grip::Corner(0, 0))) {
                figure = f;
            }
            let start = std::time::Instant::now();
            match doc.apply(&Edit::Redraw { id, figure: figure.clone(), also: also.clone() }) {
                Ok(made) => {
                    steps += 1;
                    assert_eq!(made.len(), 1 + usize::from(also.is_some()));
                    assert_eq!(doc.figure(id).unwrap().unwrap().figure, figure);
                }
                Err(_) => refused += 1,
            }
            slowest = slowest.max(start.elapsed());
        }
        eprintln!("result: {steps} changed, {refused} refused, {none} without points, slowest {slowest:?}");
        assert!(steps > 0);
        std::fs::write(env("KICAD_TEST_OUT").join("corners.kicad_pcb"), doc.text().unwrap()).unwrap();
        for _ in 0..steps {
            doc.undo().unwrap();
        }
        assert!(doc.text().unwrap() == before);
    }
}
