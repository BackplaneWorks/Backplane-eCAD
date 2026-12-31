//! Interactive routing. While a track is drawn, the engine answers from the board as it stands and
//! the project's own rules: whether the way is clear, how to go round, what would have to give way.
//! Poured copper does not count, since it is poured again afterwards.
use super::board_edits::Batch;
use super::*;
use crate::editors::sexpr::{Sexpr, num};
#[cfg(test)]
use crate::editors::tools::Leg;
use crate::editors::tools::{Lead, Pushed, Span, Start, Way};
use crate::editors::track_corners::{Bend, Curve, chords};
use serde_json::json;
use std::path::Path as FilePath;

/// The project's settings and custom rules, read when a route is started.
#[derive(Default, Clone)]
pub(super) struct Rules {
    pub(super) project: String,
    dru: String,
    clearance: f64,
    /// The engine could not use them, so only the net class's clearance is kept.
    refused: bool,
    /// The least track width in nm. The engine finds no way for a thinner track, but says what is in its way.
    least_width: i64,
    /// They have been used once, so a later refusal is about the route.
    pub(super) proven: bool,
    /// What sort of via is being asked about, when it is not one that goes through.
    pub(super) via: Option<&'static str>,
    /// With nothing short of a clearance let pass.
    pub(super) exact: bool,
}

#[derive(Clone, Copy)]
pub struct Sizes {
    pub width: f64,
    pub via: f64,
    pub drill: f64,
}

/// A net and the tracks and vias drawn on it.
pub(super) type Path<'a> = (&'a str, &'a [Value]);

pub(super) fn at_nm(p: XY) -> R<Value> {
    Ok(json!({ "x": units(p[0])?, "y": units(p[1])? }))
}
fn point_of(v: &Value) -> Option<XY> {
    Some(xy(v["x"].as_i64()?, v["y"].as_i64()?))
}
fn away(a: XY, b: XY) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}
/// The nearest point to `p` on the run from `a` to `b`.
fn onto(p: XY, a: XY, b: XY) -> XY {
    let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
    let len = dx * dx + dy * dy;
    if len < 1e-12 {
        return a;
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len).clamp(0., 1.);
    [a[0] + t * dx, a[1] + t * dy]
}
/// The corners of a track after its start, and those of its legs that are arcs.
type Legs = (Vec<XY>, Vec<Curve>);
/// What a track may join at the pointer.
#[derive(Clone, Default)]
pub struct Joining {
    /// How far from the pointer.
    pub step: f64,
    /// A via comes at the end, which joins copper of any layer, though that of the layer in hand first.
    pub to_via: bool,
    /// That via goes beside what is in its way.
    pub aside: bool,
    /// What it is, if it does not go all the way through with the usual size.
    pub span: Option<Span>,
    /// Layers that are not shown. What is only on those is not there.
    pub hidden: Vec<i32>,
    /// Other layers than the one in hand are dimmed. What is on those is not joined, but right under the pointer it
    /// still keeps what is only near from being taken.
    pub dimmed: bool,
    /// Tracks leave and enter pads straight along the pad's axes.
    pub square_pads: bool,
    /// The track starts here, rather than going on from a corner or a via of its own.
    pub at_start: bool,
    /// Copper without a net is there too.
    pub bare: bool,
    /// What is in the way does not matter.
    pub free: bool,
    /// A track without a net joins only copper without one.
    pub apart: bool,
}

impl From<f64> for Joining {
    fn from(step: f64) -> Self {
        Self { step, ..Self::default() }
    }
}

/// What a track joins, and where.
pub(super) struct Picked {
    pub(super) net: String,
    pub(super) at: XY,
    /// The pad, via or track.
    pub(super) item: Raw,
    /// It is the via that KiCad's router has at the end of that track, and not the track.
    pub(super) no_item: bool,
}
/// A track, or with a `mid` an arc.
pub(super) struct Run {
    pub(super) a: XY,
    pub(super) mid: Option<XY>,
    pub(super) b: XY,
    pub(super) width: f64,
    /// Whether its solder mask is open, and by how much.
    pub(super) bare: (bool, Option<f64>),
    pub(super) locked: bool,
}

impl Run {
    /// Its nearer end where `at` is on that, or else the nearest of its ends to `at` and its crossings with the grid to `grid`.
    fn snapped(&self, at: XY, grid: Option<XY>) -> XY {
        let (near, far) = if away(at, self.a) < away(at, self.b) { (self.a, away(at, self.a)) } else { (self.b, away(at, self.b)) };
        if far < self.width / 2. {
            return near;
        }
        let Some(grid) = grid else { return if self.mid.is_some() { near } else { onto(at, self.a, self.b) } };
        let cross = match self.mid {
            Some(mid) => crossing_arc(grid, self.a, mid, self.b),
            None => crossing(grid, self.a, self.b),
        };
        cross.filter(|c| away(*c, grid) < far).unwrap_or(near)
    }
}

/// The middle of the circle through three points. None if they are on a line.
pub(super) fn middle(a: XY, mid: XY, b: XY) -> Option<XY> {
    let (p, q) = ([mid[0] - a[0], mid[1] - a[1]], [b[0] - a[0], b[1] - a[1]]);
    let twice = 2. * (p[0] * q[1] - p[1] * q[0]);
    if twice.abs() < 1e-12 {
        return None;
    }
    let (pp, qq) = (p[0] * p[0] + p[1] * p[1], q[0] * q[0] + q[1] * q[1]);
    Some([a[0] + (q[1] * pp - p[1] * qq) / twice, a[1] + (p[0] * qq - q[0] * pp) / twice])
}

/// `CalcArcCenter`, all in nanometres: a round place close by, if that is as far from all three points to within one.
pub(super) fn whole_middle(a: XY, mid: XY, b: XY) -> Option<XY> {
    let c = middle(a, mid, b)?;
    let agrees = |c: &XY| {
        let r = [a, mid, b].map(|p| away(p, *c));
        r.into_iter().fold(f64::MIN, f64::max) - r.into_iter().fold(f64::MAX, f64::min) <= 1.
    };
    let round = |grid: f64| c.map(|v| (v / grid + 0.5).floor() * grid);
    Some([round(100.), round(10.)].into_iter().find(agrees).unwrap_or(c).map(f64::round))
}

/// Whether KiCad finds the arc with nothing but the point `at`: `SHAPE_ARC::NearestPoints` for a circle without a size.
/// The round cap beyond an end belongs to it only if `sliceContainsPoint` has that end, which at the second one
/// is up to the last bit of the angles. They are worked out as there, in whole nanometres.
fn under_arc(at: XY, a: XY, mid: XY, b: XY, width: f64) -> bool {
    let nm = |p: XY| p.map(|v| (v * 1e6).round());
    let (at, a, mid, b) = (nm(at), nm(a), nm(mid), nm(b));
    let Some(c) = whole_middle(a, mid, b) else { return true };
    // EDA_ANGLE of a vector, in degrees.
    let angle = |p: XY| match [p[0] - c[0], p[1] - c[1]] {
        [0., 0.] => 0.,
        [x, 0.] => if x >= 0. { 0. } else { -180. },
        [0., y] => if y >= 0. { 90. } else { -90. },
        [x, y] if x == y => if x >= 0. { 45. } else { -135. },
        [x, y] if x == -y => if x >= 0. { -45. } else { 135. },
        [x, y] => y.atan2(x) / (std::f64::consts::PI / 180.),
    };
    let whole = |d: f64| if d < 0. { d + 360. } else { d };
    let mut sweep = angle(b) - angle(a);
    let left = (mid[0] - a[0]) * (b[1] - a[1]) - (mid[1] - a[1]) * (b[0] - a[0]) > 0.;
    if left && sweep < 0. {
        sweep += 360.;
    } else if !left && sweep > 0. {
        sweep -= 360.;
    }
    let from = whole(angle(a));
    let to = from + sweep;
    let holds = |p: XY| {
        let mut phi = whole(angle(p));
        if sweep >= 0. {
            if phi < from {
                phi += 360.;
            }
            phi <= to
        } else {
            if phi > from {
                phi -= 360.;
            }
            phi >= to
        }
    };
    let far = away(at, c);
    let r = away(a, c);
    let near = if far > 0. { nm([0, 1].map(|k| (c[k] + (at[k] - c[k]) * r / far) / 1e6)) } else { a };
    let half = (width * 1e6 / 2.).floor();
    [a, b, near].into_iter().any(|p| holds(p) && away(at, p) < half)
}

/// The same as `crossing` for an arc: `PCB_GRID_HELPER::AlignToArc`.
fn crossing_arc(grid: XY, a: XY, mid: XY, b: XY) -> Option<XY> {
    let Some(c) = middle(a, mid, b) else { return crossing(grid, a, b) };
    let q = [b[0] - a[0], b[1] - a[1]];
    let r = away(a, c);
    // On the arc is what lies on the same side of its chord as its middle.
    let side = |v: XY| q[0] * (v[1] - a[1]) - q[1] * (v[0] - a[0]);
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let mut spots = vec![];
    for [x, y] in [[1., 0.], [0., 1.], [half, half], [half, -half]] {
        let along = (c[0] - grid[0]) * x + (c[1] - grid[1]) * y;
        let off = away([grid[0] + along * x, grid[1] + along * y], c);
        if off <= r {
            let reach = (r * r - off * off).sqrt();
            spots.extend([along - reach, along + reach].map(|t| [grid[0] + t * x, grid[1] + t * y]));
        }
    }
    spots.into_iter().filter(|s| side(*s) * side(mid) >= 0.).min_by(|s, t| away(*s, grid).total_cmp(&away(*t, grid)))
}

/// Where the lines of the grid through `grid`, or its diagonals, cross the run from `a` to `b`: the nearest place, as
/// KiCad's `PCB_GRID_HELPER::AlignToSegment`.
pub(super) fn crossing(grid: XY, a: XY, b: XY) -> Option<XY> {
    let d = [b[0] - a[0], b[1] - a[1]];
    let at = |[x, y]: XY| {
        let by = d[0] * y - d[1] * x;
        let t = ((grid[0] - a[0]) * y - (grid[1] - a[1]) * x) / by;
        // KiCad takes a crossing up to 2 nm beyond an end.
        let slack = 2e-6 / away(a, b);
        (by.abs() > 1e-9 && (-slack..=1. + slack).contains(&t)).then(|| [a[0] + t * d[0], a[1] + t * d[1]])
    };
    [[1., 0.], [0., 1.], [1., 1.], [1., -1.]].into_iter().filter_map(at).min_by(|p, q| away(*p, grid).total_cmp(&away(*q, grid)))
}

impl Rules {
    pub(super) fn clearance(&self) -> f64 {
        self.clearance
    }
    /// The project's settings and custom rules, or nothing when the engine could not use them.
    pub(super) fn texts(&self) -> (&str, &str) {
        if self.refused { ("", "") } else { (&self.project, &self.dru) }
    }
}

impl Doc {
    pub(super) fn mask(&self, layer: &str) -> R<u64> {
        let l = self.layers.iter().find(|l| l.copper && l.name == layer).ok_or("Tracks run on copper layers")?;
        if (0..64).contains(&l.id) { Ok(1 << l.id) } else { Err("Unknown copper layer".into()) }
    }
    fn all_copper(&self) -> u64 {
        self.layers.iter().filter(|l| l.copper && (0..64).contains(&l.id)).map(|l| 1u64 << l.id).sum()
    }

    /// Where a track would join copper on `layer` at `at`, or on any without one: the middle of a pad or via, or the end
    /// of a track. On the middle of a track it is where the grid at `grid` crosses that.
    pub(super) fn joint(&mut self, at: XY, grid: Option<XY>, layer: Option<&str>, reach: f64, net: Option<&str>) -> R<Option<(String, XY, i32)>> {
        Ok(self.picked(at, grid, layer, layer.is_some(), &reach.into(), net)?.map(|p| (p.net, p.at, p.item.layer)))
    }
    /// KiCad's `TOOL_BASE::pickSingleItem` and `snapToItem`: what is right under `at`, and only if nothing is, what is within
    /// `reach`. Of that a pad or via goes before a track however near that is, and the layer `top` before others; then
    /// it is the nearest middle of a pad or via, or the nearest end of a track. With `only` nothing else than `top` will
    /// do, but copper of another layer right under `at` still keeps what is only near from being taken.
    /// A track without a net joins anything, unless it is to stay `apart`.
    pub(super) fn picked(&mut self, at: XY, grid: Option<XY>, top: Option<&str>, only: bool, reach: &Joining, net: Option<&str>) -> R<Option<Picked>> {
        let ids = |name: Option<&str>| -> Vec<i32> { self.layers.iter().filter(|l| l.copper && name.is_none_or(|n| n == l.name)).map(|l| l.id).collect() };
        let (mut all, above) = (ids(None), ids(top));
        all.retain(|l| !reach.hidden.contains(l));
        let bare = reach.bare || net == Some("");
        let apart = reach.apart && net == Some("");
        let net = net.filter(|n| !n.is_empty());
        let (x, y) = (units(at[0])?, units(at[1])?);
        for near in [0, units(reach.step)?] {
            let hits = |on: &[i32]| read(16, |p, n, want| unsafe { api().kb_hit_test(self.h, x, y, near, on.as_ptr(), on.len(), p, n, want) });
            let high = hits(&above)?;
            // By rank and then by distance. Of two that are as near KiCad takes the one at the lower address in memory. Here a
            // straight track goes before an arc, which a pair cannot start from, and then it is the first.
            let mut best: Option<(usize, f64, Raw, Option<XY>)> = None;
            let mut on_arc = false;
            for i in hits(&all)? {
                let t = self.items[i as usize];
                if t.net_len == 0 && !bare || !matches!(t.kind, KB_ITEM_PAD | KB_ITEM_TRACK | KB_ITEM_VIA) {
                    continue;
                }
                if apart && t.net_len > 0 || net.is_some_and(|n| self.text_at(t.net_off, t.net_len).is_ok_and(|name| name != n)) {
                    continue;
                }
                let other = if high.contains(&i) { 0 } else { 2 };
                let mut found = vec![];
                let run = self.ends_of(t)?;
                let arc = run.as_ref().is_some_and(|r| r.mid.is_some());
                match run {
                    Some(run) => {
                        if near == 0 && run.mid.is_some_and(|m| !under_arc(at, run.a, m, run.b, run.width)) {
                            continue;
                        }
                        found.push((1 + other, away(at, run.a).min(away(at, run.b)), None));
                        // KiCad gives these no clearance, so one that is only near is not found.
                        for (p, radius) in self.virtual_vias(t, &run)? {
                            if away(at, p) <= radius {
                                found.push((other, away(at, p), Some(p)));
                            }
                        }
                    }
                    None => found.push((other, away(at, xy(t.at_x, t.at_y)), None)),
                }
                for (rank, far, fixed) in found {
                    if best.is_none_or(|b| (rank, far, arc) < (b.0, b.1, on_arc)) {
                        best = Some((rank, far, t, fixed));
                        on_arc = arc;
                    }
                }
            }
            let Some((rank, _, t, fixed)) = best else { continue };
            if (only || reach.dimmed) && rank > 1 {
                return Ok(None);
            }
            let name = self.text_at(t.net_off, t.net_len)?.to_owned();
            let to = match (fixed, self.ends_of(t)?) {
                (Some(p), _) => p,
                (_, Some(run)) => run.snapped(at, grid),
                _ => xy(t.at_x, t.at_y),
            };
            // On the nanometre, where tracks end.
            return Ok(Some(Picked { net: name, at: [mm(units(to[0])?), mm(units(to[1])?)], item: t, no_item: fixed.is_some() }));
        }
        Ok(None)
    }
    pub(super) fn ends_of(&self, t: Raw) -> R<Option<Run>> {
        if t.kind != KB_ITEM_TRACK {
            return Ok(None);
        }
        let s = self.expression(t)?;
        let spot = |k: &str| s.get(k).and_then(|p| Some([p.num(0)?, p.num(1)?]));
        let (Some(a), Some(b)) = (spot("start"), spot("end")) else { return Ok(None) };
        let mid = if s.key() == "arc" { spot("mid") } else { None };
        let bare = (s.get("layers").is_some(), s.get("solder_mask_margin").and_then(|m| m.num(0)));
        let locked = s.get("locked").is_some_and(|l| l.arg(0) != "no");
        Ok(Some(Run { a, mid, b, width: s.get("width").and_then(|w| w.num(0)).unwrap_or(0.), bare, locked }))
    }
    /// `NODE::FixupVirtualVias`: where straight tracks of different sorts meet without a pad or via, and at both ends of
    /// a locked one, KiCad's router has a via that is not on the board. Those of track `t`, with their radius.
    fn virtual_vias(&self, t: Raw, run: &Run) -> R<Vec<(XY, f64)>> {
        let mut out = vec![];
        if run.mid.is_some() {
            return Ok(out);
        }
        for (p, other) in [(run.a, run.b), (run.b, run.a)] {
            let hits = read(16, |q, n, want| unsafe { api().kb_hit_test(self.h, units(p[0]).unwrap_or(0), units(p[1]).unwrap_or(0), 0, &t.layer, 1, q, n, want) })?;
            let (mut wide, mut changes, mut held) = (run.width, false, false);
            for i in hits {
                let near = self.items[i as usize];
                match near.kind {
                    KB_ITEM_PAD | KB_ITEM_VIA => held |= away(p, xy(near.at_x, near.at_y)) < 1e-6,
                    KB_ITEM_TRACK if near.net_len > 0 && self.text_at(near.net_off, near.net_len)? == self.text_at(t.net_off, t.net_len)? => {
                        let Some(it) = self.ends_of(near)?.filter(|r| r.mid.is_none() && (away(r.a, p) < 1e-6 || away(r.b, p) < 1e-6)) else { continue };
                        wide = wide.max(it.width);
                        changes |= it.width != run.width || it.bare != run.bare;
                    }
                    _ => {}
                }
            }
            if !held && (changes || run.locked) {
                // PNS_HULL_MARGIN is 10 nm.
                let radius = wide / 2. + 1e-5;
                out.push((p, radius));
                if run.locked {
                    out.push((other, radius));
                }
            }
        }
        Ok(out)
    }

    /// Take up a route on the copper at `at`. A pad that is only on another layer changes to it.
    pub(super) fn route_start(&mut self, path: &FilePath, at: XY, grid: Option<XY>, layer: &str, reach: impl Into<Joining>) -> R<Start> {
        let reach = Joining { bare: true, ..reach.into() };
        let found = self.picked(at, grid, Some(layer), false, &reach, None)?;
        let raw = at;
        let nowhere = found.is_none();
        let (net, at, layer) = match found {
            Some(Picked { net, at, item, .. }) => {
                let same = self.joint(at, None, Some(layer), 1e-3, Some(&net))?.is_some();
                let own = self.layers.iter().find(|l| !same && l.id == item.layer && l.copper);
                (net, at, own.map_or_else(|| layer.to_owned(), |l| l.name.clone()))
            }
            // Out of nowhere, without a net, as in KiCad.
            None => {
                self.layers.iter().find(|l| l.copper && l.name == layer).ok_or("Tracks go on copper layers only")?;
                (String::new(), grid.unwrap_or(at), layer.to_owned())
            }
        };
        let mut start = Start { net, at, layer, ..Start::default() };
        let class = self.load_rules(path, &start.net)?;
        let size = |k: &str| class[k].as_i64().filter(|&v| v > 0).map(mm);
        start.width = size("track_width_nm");
        start.via_size = size("via_diameter_nm");
        start.via_drill = size("via_drill_nm");
        if let Some(ruled) = self.ruled_sizes(&start.net, None, &start.layer, start.at, false, None)? {
            (start.width, start.via_size, start.via_drill) = (ruled.width, ruled.via, ruled.drill);
        }
        let one = std::iter::once(start.net.clone()).collect();
        start.micro = self.net_sizes(path, one)?.remove(&start.net).and_then(|s| s.micro);
        start.running = self.running_width(&start, raw)?;
        if nowhere && !reach.free {
            // `ROUTER::isStartingPointRoutable`: one that is only too wide there may be made narrower later.
            let mask = self.mask(&start.layer)?;
            let widths = [start.width.unwrap_or(0.25), mm(self.rules.least_width.max(1))];
            let mut fits = false;
            for width in widths {
                fits = fits || self.clear("", &self.legs(&[start.at; 2], width, mask)?, start.via_drill.unwrap_or(0.3))?;
            }
            if !fits {
                return Err("A track cannot start here: it is too near to other copper".into());
            }
        }
        Ok(start)
    }
    /// What the project's own rules, and the class of the net after them, want of a route that starts
    /// here, as KiCad's router asks, or that comes here from another layer (`later`). `via` is the kind of via it goes on with. None without a project or where Blood cannot tell.
    pub(super) fn ruled_sizes(&mut self, net: &str, mate: Option<&str>, layer: &str, at: XY, later: bool, via: Option<&Span>) -> R<Option<Ruled>> {
        if self.rules.project.is_empty() {
            return Ok(None);
        }
        let (sort, spanned) = match via {
            Some(span) => (self.sort(span)?.unwrap_or("through"), self.spanned(span)?.iter().map(|l| 1u64 << l.0).sum()),
            None => ("", 0),
        };
        let input = json!({
            "net": net, "mate": mate.unwrap_or_default(), "layers": self.mask(layer)?, "at": at_nm(at)?, "project": self.rules.project, "rules": self.rules.dru, "later": later, "via": sort, "via_layers": spanned,
        });
        let Ok(text) = self.zone_read("route.sizes", &input) else { return Ok(None) };
        let found: Value = serde_json::from_str(&text).map_err(|e| format!("Invalid Blood reply: {e}"))?;
        let size = |k: &str| found[k].as_i64().filter(|&v| v > 0).map(mm);
        let within = |k: usize| Some([mm(found["within"][k].as_i64()?), mm(found["within"][k + 1].as_i64()?)]);
        Ok(Some(Ruled { width: size("width"), via: size("via"), drill: size("drill"), pair_width: size("pair_width"), pair_gap: size("pair_gap"), via_gap: size("via_gap"), width_within: within(0), gap_within: within(2) }))
    }
    /// Read the project's rules afresh. Gives the class of `net`, or null without a project.
    pub(super) fn load_rules(&mut self, path: &FilePath, net: &str) -> R<Value> {
        let beside = |e| std::fs::read_to_string(path.with_extension(e)).unwrap_or_default();
        let mut rules = Rules { project: beside("kicad_pro"), dru: beside("kicad_dru"), clearance: 0.2, ..Rules::default() };
        let mut class = Value::Null;
        if !rules.project.is_empty() {
            let set: Value = serde_json::from_str(&rules.project).unwrap_or_default();
            rules.least_width = set.pointer("/board/design_settings/rules/min_track_width").and_then(Value::as_f64).and_then(|w| units(w).ok()).unwrap_or(0);
            class = dispatch("pcb.query_netclass", &json!({ "project": path.with_extension("kicad_pro"), "net": net }))?;
            rules.clearance = class["clearance_nm"].as_i64().filter(|&v| v > 0).map_or(rules.clearance, mm);
        }
        self.rules = rules;
        Ok(class)
    }

    pub(super) fn ask_route(&mut self, op: &str, net: &str, path: &[Value], drill: f64) -> R<Value> {
        self.ask_route_within(op, net, path, drill, None, None)
    }
    /// What gives way to one track, both halves of a pair or more tracks at once. Null when nothing can.
    /// `going` are tracks that are taken away with it, which are not in the way.
    fn ask_shove(&mut self, halves: &[Path], drill: f64, going: &[String], yields: Option<Way>) -> R<Value> {
        let (first, more) = halves.split_first().ok_or("Nothing to push for")?;
        // As many as the engine takes.
        if more.len() > 256 {
            return Ok(Value::Null);
        }
        let found = self.ask_route_within("route.board_hits", first.0, first.1, drill, Some((more, going, yields)), None)?;
        // An engine that only knows single tracks would leave the other half out.
        let all: usize = halves.iter().map(|h| h.1.len()).sum();
        if yields.is_none() && !found.is_null() && found["path"].as_array().is_none_or(|p| p.len() != all) {
            return Ok(Value::Null);
        }
        Ok(found)
    }
    /// `room` widens the search for a way round: how far aside, in mm, and how many steps.
    fn ask_route_within(&mut self, op: &str, net: &str, path: &[Value], drill: f64, push: Option<(&[Path], &[String], Option<Way>)>, room: Option<(f64, u32)>) -> R<Value> {
        self.ask_route_with(op, net, path, drill, push, room, None)
    }
    /// `pads` puts the ends of the path right where they are on pads, and the answer is that path.
    #[allow(clippy::too_many_arguments)]
    fn ask_route_with(&mut self, op: &str, net: &str, path: &[Value], drill: f64, push: Option<(&[Path], &[String], Option<Way>)>, room: Option<(f64, u32)>, pads: Option<&Value>) -> R<Value> {
        let shove = push.is_some();
        let rules = self.rules.clone();
        // Tracks thinner than the project allows find room by their net class, and only they.
        let plain = op == "route.board_hits" && !shove;
        let thin = |p: &[Value]| !plain && p.iter().any(|l| l["trace"]["width"].as_i64().is_some_and(|w| w < rules.least_width));
        let ruled = !rules.project.is_empty() && !rules.refused && !thin(path) && !push.is_some_and(|p| p.0.iter().any(|h| thin(h.1)));
        let gap = if ruled { 0 } else { units(rules.clearance)? };
        let mut input = json!({
            "net": net, "path": path, "copper": gap, "edge": gap, "hole": gap, "cached_pours": false, "shove": shove,
        });
        if plain {
            // As much short of a clearance as KiCad's router lets pass: its DRC epsilon, in nm.
            input["slack"] = json!(if rules.exact { 0 } else { 500 });
        }
        if let Some((_, going, _)) = push.filter(|p| !p.1.is_empty()) {
            input["moving"] = json!(going);
        }
        if shove {
            input["curves"] = json!(true);
            input["as_kicad"] = json!(true);
            input["yields"] = json!(push.is_some_and(|p| p.2.is_some()));
            input["still"] = json!(push.is_some_and(|p| p.2 == Some(Way::Walk)));
        }
        match push.map(|p| p.0) {
            Some([(mate, path)]) if *mate != net => {
                input["mate_net"] = json!(mate);
                input["mate_path"] = json!(path);
            }
            Some(more) if !more.is_empty() => {
                input["mates"] = more.iter().map(|(net, path)| json!({ "net": net, "path": path })).collect();
            }
            _ => {}
        }
        if let Some((aside, steps)) = room {
            input["margin"] = json!(units(aside)?);
            input["budget"] = json!(steps);
        }
        if let Some(pads) = pads {
            input["pads"] = pads.clone();
        }
        if ruled {
            input["project"] = json!(rules.project);
            input["rules"] = json!(rules.dru);
            if let Some(sort) = rules.via {
                input["via_kind"] = json!(sort);
            }
            input["drill"] = json!(units(drill)?);
        } else if shove {
            // The kind says which layers the via may have.
            if let Some(sort) = rules.via {
                input["via_kind"] = json!(sort);
            }
            input["drill"] = json!(units(drill)?);
        }
        match self.zone_read(op, &input) {
            Ok(text) => {
                self.rules.proven |= ruled;
                serde_json::from_str(&text).map_err(|e| format!("Invalid Blood reply: {e}"))
            }
            // How Blood says that there is no room to push.
            Err(_) if shove && (rules.proven || !ruled) => Ok(Value::Null),
            Err(_) if ruled && !rules.proven => {
                self.rules.refused = true;
                self.ask_route_with(op, net, path, drill, push, room, pads)
            }
            Err(e) => Err(e),
        }
    }
    pub(super) fn legs(&self, points: &[XY], width: f64, mask: u64) -> R<Vec<Value>> {
        points
            .windows(2)
            .map(|p| {
                Ok(json!({ "a": at_nm(p[0])?, "b": at_nm(p[1])?, "trace": { "net": 1, "width": units(width)?, "layers": mask } }))
            })
            .collect()
    }
    /// The way on from `from`, its arc in short pieces.
    fn bent(&self, from: XY, (points, arcs): &Legs, width: f64, mask: u64) -> R<Vec<Value>> {
        let line: Vec<XY> = std::iter::once(from).chain(points.iter().copied()).collect();
        let mut out = vec![];
        for w in line.windows(2) {
            match arcs.iter().find(|a| away(a[0], w[0]) < 1e-6 && away(a[2], w[1]) < 1e-6) {
                Some(&arc) => {
                    let (pieces, extra) = chords(arc);
                    out.extend(self.legs(&pieces, width + extra, mask)?);
                }
                None => out.extend(self.legs(w, width, mask)?),
            }
        }
        Ok(out)
    }
    pub(super) fn clear(&mut self, net: &str, path: &[Value], drill: f64) -> R<bool> {
        Ok(path.is_empty() || self.ask_route("route.board_hits", net, path, drill)?.as_array().is_some_and(|a| a.is_empty()))
    }

    /// Round what is in the way of the straight run in `whole`, as the corners after its start.
    pub(super) fn walk(&mut self, net: &str, whole: &[Value], drill: f64, room: Option<(f64, u32)>) -> R<Option<Vec<XY>>> {
        let found = self.ask_route_within("route.board_walk", net, whole, drill, None, room)?;
        Ok(found.as_array().and_then(|a| a.iter().map(|s| point_of(&s["b"])).collect()))
    }

    /// The same way with its ends straight out of the pads they are on, as KiCad's `PAD_ENTRY`. Where only a way that hits
    /// something is found, that is taken with `colliding` and otherwise none. None leaves it as it is.
    #[allow(clippy::too_many_arguments)]
    fn squared(&mut self, net: &str, from: XY, run: &Legs, sizes: Sizes, mask: u64, bend: Bend, reach: &Joining, colliding: bool) -> R<Option<Legs>> {
        if !reach.square_pads || run.0.is_empty() || (reach.to_via && !reach.at_start) {
            return Ok(None);
        }
        let line: Vec<XY> = std::iter::once(from).chain(run.0.iter().copied()).collect();
        let path = self.legs(&line, sizes.width, mask)?;
        let Some(trace) = path.first().map(|l| l["trace"].clone()) else { return Ok(None) };
        let spot = |p: XY| -> R<Value> { Ok(json!({ "x": units(p[0])?, "y": units(p[1])? })) };
        let mut arcs = vec![];
        for [a, mid, b] in run.1.iter().copied() {
            arcs.push(json!({ "a": spot(a)?, "mid": spot(mid)?, "b": spot(b)?, "trace": trace }));
        }
        let pads = json!({
            "leaves": reach.at_start, "enters": !reach.to_via, "colliding": colliding, "right": bend.corners.right(), "round": bend.corners.round(), "arcs": arcs,
        });
        let found = self.ask_route_with("route.board_hits", net, &path, sizes.drill, None, None, Some(&pads))?;
        let Some(path) = found["path"].as_array() else { return Ok(None) };
        let points: Option<Vec<XY>> = path.iter().map(|l| point_of(&l["b"])).collect();
        let arcs: Option<Vec<Curve>> = found["arcs"].as_array().ok_or("Invalid pad entry")?.iter().map(|a| Some([point_of(&a["a"])?, point_of(&a["mid"])?, point_of(&a["b"])?])).collect();
        Ok(Some((points.ok_or("Invalid pad entry")?, arcs.ok_or("Invalid pad entry")?)))
    }

    /// The way from `from` to `to`, or onto copper of its own net within `reach` of `raw`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn route_lead(
        &mut self, net: &str, layer: &str, sizes: Sizes, from: XY, to: XY, raw: XY, bend: Bend, way: Way, reach: Joining,
    ) -> R<Lead> {
        // Only where tracks may go anywhere does one without a net take that of what it is put on, as in KiCad.
        let reach = Joining { apart: way != Way::Free, ..reach };
        let mask = self.mask(layer)?;
        let joint = self.picked(raw, Some(to), Some(layer), !reach.to_via, &reach, Some(net))?.map(|j| j.at);
        let to = joint.unwrap_or(to);
        let mut to = to;
        if reach.to_via && reach.aside && way != Way::Free && !(net.is_empty() && reach.at_start && self.via_joins(to, from, layer)?) {
            let corner = bend.trace(from, to).0.iter().rev().nth(1).copied().unwrap_or(from);
            let span = reach.span.as_ref();
            // What can be pushed is not in its way, if there is room to push it.
            let firm = way == Way::Shove;
            let mut place = self.via_aside(net, to, from, corner, sizes, span, firm)?;
            if firm && let Some(at) = place && !self.via_pushes(net, at, sizes, span)? {
                place = self.via_aside(net, to, from, corner, sizes, span, false)?;
            }
            to = place.unwrap_or(to);
        }
        let joint = joint.filter(|p| away(*p, to) < 1e-6);
        // Back on its own start the track has nothing to join yet.
        let joint = joint.filter(|p| away(*p, from) > 1e-6);
        let lead = |(points, arcs), clear, pushed| Lead { points, arcs, clear, joined: joint.is_some(), pushed };
        if away(from, to) < 1e-6 {
            return Ok(lead((vec![], vec![]), true, vec![]));
        }
        // Straight out of the pads first, and in shove mode also where something has to give way for that.
        if reach.square_pads {
            for push in [false, true] {
                for turn in [bend, bend.turned()] {
                    if push && way != Way::Shove {
                        break;
                    }
                    let run = turn.trace(from, to);
                    let run = self.squared(net, from, &run, sizes, mask, bend, &reach, true)?.unwrap_or(run);
                    let path = self.bent(from, &run, sizes.width, mask)?;
                    if !push && self.clear(net, &path, sizes.drill)? {
                        return Ok(lead(run, true, vec![]));
                    }
                    if push && let Some(pushed) = self.push_aside(&[(net, &path)], sizes.drill, &[])? {
                        return Ok(lead(run, true, pushed));
                    }
                }
            }
        }
        for turn in [bend, bend.turned()] {
            let run = turn.trace(from, to);
            if self.clear(net, &self.bent(from, &run, sizes.width, mask)?, sizes.drill)? {
                return Ok(lead(run, true, vec![]));
            }
        }
        match way {
            Way::Free => {}
            Way::Walk | Way::Shove => {
                for turn in [bend, bend.turned()] {
                    if way == Way::Walk {
                        break;
                    }
                    let run = turn.trace(from, to);
                    let path = self.bent(from, &run, sizes.width, mask)?;
                    if let Some(pushed) = self.push_aside(&[(net, &path)], sizes.drill, &[])? {
                        return Ok(lead(run, true, pushed));
                    }
                }
                // Then the track itself gives way too, or goes around what cannot, as near to the place as it gets.
                let mut short = None;
                for turn in [bend, bend.turned()] {
                    let path = self.bent(from, &turn.trace(from, to), sizes.width, mask)?;
                    let found = self.ask_shove(&[(net, &path)], sizes.drill, &[], Some(way))?;
                    let Some(now) = found["path"].as_array() else { continue };
                    let points: Option<Vec<XY>> = now.iter().map(|s| point_of(&s["b"])).collect();
                    let points = points.ok_or("Invalid shove")?;
                    // Laid later as any other track, so that has to work, and shows what moves then.
                    let pushed = if way == Way::Walk || self.clear(net, now, sizes.drill)? { Some(vec![]) } else { self.push_aside(&[(net, now)], sizes.drill, &[])? };
                    let Some(pushed) = pushed else { continue };
                    if points.last().is_some_and(|l| away(*l, to) < 2e-6) {
                        return Ok(lead((points, vec![]), true, pushed));
                    }
                    short.get_or_insert(Lead { points, arcs: vec![], clear: true, joined: false, pushed });
                }
                // Round what does not give way.
                let whole = self.legs(&[from, to], sizes.width, mask)?;
                let points = self.walk(net, &whole, sizes.drill, None)?;
                if let Some(points) = points.filter(|p| p.last().is_some_and(|l| away(*l, to) < 2e-6)) {
                    let mut run = (points, vec![]);
                    if let Some(better) = self.squared(net, from, &run, sizes, mask, bend, &reach, false)?
                        && self.clear(net, &self.bent(from, &better, sizes.width, mask)?, sizes.drill)?
                    {
                        run = better;
                    }
                    return Ok(lead(run, true, vec![]));
                }
                if let Some(short) = short {
                    return Ok(short);
                }
            }
        }
        let run = bend.trace(from, to);
        let run = self.squared(net, from, &run, sizes, mask, bend, &reach, true)?.unwrap_or(run);
        Ok(lead(run, false, vec![]))
    }
    pub(super) fn push_aside(&mut self, halves: &[Path], drill: f64, going: &[String]) -> R<Option<Vec<Pushed>>> {
        let found = self.ask_shove(halves, drill, going, None)?;
        if found.is_null() { Ok(None) } else { self.pushed(&found).map(Some) }
    }
    fn pushed(&self, found: &Value) -> R<Vec<Pushed>> {
        let mut out = vec![];
        for s in found["displaced"].as_array().ok_or("Invalid shove")?.iter().chain(reshaped(found)) {
            let bits = s["trace"]["layers"].as_u64().ok_or("Invalid shove layer")?;
            let layer = self.layers.iter().find(|l| l.copper && (0..64).contains(&l.id) && bits & (1 << l.id) != 0);
            let layer = layer.ok_or("Invalid shove layer")?;
            let width = mm(s["trace"]["width"].as_i64().ok_or("Invalid shove width")?);
            let (from, to) = (point_of(&s["a"]).ok_or("Invalid shove")?, point_of(&s["b"]).ok_or("Invalid shove")?);
            out.push(Pushed { layer: layer.name.clone(), from, mid: point_of(&s["mid"]), to, width });
        }
        Ok(out)
    }

    /// Where a route joins the middle of a track, make that two tracks that end at the join, as
    /// KiCad does. Otherwise its rules check calls the new end loose.
    pub(super) fn split_at_joints(&mut self, net: &str, legs: &[crate::editors::tools::Leg], vias: &[XY], spans: &[Option<Span>], batch: &mut Batch) -> R<()> {
        let mut joints: Vec<(XY, Vec<i32>)> = vec![];
        let on = |layer: Option<&str>| -> Vec<i32> { self.layers.iter().filter(|l| l.copper && layer.is_none_or(|n| n == l.name)).map(|l| l.id).collect() };
        for leg in legs {
            for p in [leg.points.first(), leg.points.last()].into_iter().flatten() {
                joints.push((*p, on(Some(&leg.layer))));
            }
        }
        for (i, at) in vias.iter().enumerate() {
            let layers = match spans.get(i).and_then(Option::as_ref) {
                Some(span) => self.spanned(span)?.iter().map(|l| l.0).collect(),
                None => on(None),
            };
            joints.push((*at, layers));
        }
        let mut cut: HashMap<(u64, u64), (Raw, Vec<XY>)> = HashMap::new();
        for (at, layers) in joints {
            let hits = read(16, |p, n, want| unsafe {
                api().kb_hit_test(self.h, units(at[0]).unwrap_or(0), units(at[1]).unwrap_or(0), 1, layers.as_ptr(), layers.len(), p, n, want)
            })?;
            for i in hits {
                let t = self.items[i as usize];
                if t.kind == KB_ITEM_TRACK && self.text_at(t.net_off, t.net_len)? == net {
                    let points = &mut cut.entry((t.uuid_hi, t.uuid_lo)).or_insert((t, vec![])).1;
                    if !points.iter().any(|p| away(*p, at) < 2e-6) {
                        points.push(at);
                    }
                }
            }
        }
        for (_, (t, mut points)) in cut {
            let s = self.expression(t)?;
            let end = |k: &str| s.get(k).and_then(|p| Some([p.num(0)?, p.num(1)?]));
            let (Some(a), Some(b)) = (end("start"), end("end")) else { continue };
            // A point off the middle of the track touches only its edge.
            points.retain(|p| away(*p, a) > 2e-6 && away(*p, b) > 2e-6 && away(onto(*p, a, b), *p) < 2e-6);
            if s.key() != "segment" || points.is_empty() || batch.gone.iter().any(|g| (g.uuid_hi, g.uuid_lo) == (t.uuid_hi, t.uuid_lo)) {
                continue;
            }
            points.sort_by(|p, q| away(*p, a).total_cmp(&away(*q, a)));
            points.insert(0, a);
            points.push(b);
            for (i, run) in points.windows(2).enumerate() {
                let mut part = s.clone();
                *part.get_mut("start").ok_or("A track without ends")? = place("start", run[0]);
                *part.get_mut("end").ok_or("A track without ends")? = place("end", run[1]);
                if i > 0 {
                    super::placement::renew(&mut part);
                    let from = self.stable.get(&(t.uuid_hi, t.uuid_lo)).copied();
                    batch.born.extend(super::board_edits::identity(&part).map(|u| u.arg(0)).zip(from));
                }
                batch.put.push(part);
            }
        }
        Ok(())
    }

    pub(super) fn via(&self, at: XY, size: f64) -> R<Value> {
        Ok(json!({ "a": at_nm(at)?, "b": at_nm(at)?, "trace": { "net": 1, "width": units(size)?, "layers": self.all_copper() } }))
    }
    /// Whether a through via fits here.
    pub(super) fn via_fits(&mut self, net: &str, at: XY, sizes: Sizes) -> R<bool> {
        let via = self.via(at, sizes.via)?;
        let fits = self.clear(net, &[via], sizes.drill);
        self.allowed(fits, sizes.via, sizes.drill)
    }

    /// Whether a via fits here once what can be pushed has given way.
    pub(super) fn via_pushes(&mut self, net: &str, at: XY, sizes: Sizes, span: Option<&Span>) -> R<bool> {
        let (via, drill) = match span {
            Some(s) => (self.span_copper(at, s)?, s.drill),
            None => (self.via(at, sizes.via)?, sizes.drill),
        };
        self.rules.via = span.map(|s| self.sort(s)).transpose()?.flatten();
        let pushed = self.push_aside(&[(net, &[via])], drill, &[]);
        self.rules.via = None;
        Ok(pushed?.is_some())
    }
    /// The route in `path` with what it pushes aside: the new places of what moves, and what goes.
    pub(super) fn shove(&mut self, halves: &[Path], drill: f64, going: &[String], mut put: Vec<Sexpr>) -> R<Batch> {
        let mut batch = Batch::default();
        let mut clear = true;
        for (net, path) in halves {
            clear = clear && self.clear(net, path, drill)?;
        }
        if clear {
            batch.made = (0..put.len()).collect();
            batch.put = put;
            return Ok(batch);
        }
        let found = self.ask_shove(halves, drill, going, None)?;
        if found.is_null() {
            return Err("Nothing here can be pushed out of the way".into());
        }
        // What was there, with the points it hung on. Those stay where they were.
        let (mut old, mut nets_of) = (vec![], HashMap::new());
        for uuid in found["replaced"].as_array().ok_or("Invalid shove")? {
            let uuid = uuid.as_str().ok_or("Invalid shove")?;
            let id = uuid_words(uuid).and_then(|k| self.stable.get(&k)).ok_or("Something moved meanwhile")?;
            let raw = self.get(*id)?;
            // An older board numbers its nets in the file. The engine answers with their names.
            nets_of.insert((raw.uuid_hi, raw.uuid_lo), self.text_at(raw.net_off, raw.net_len)?.to_owned());
            old.push((raw, self.expression(raw)?));
        }
        batch.made = (0..put.len()).collect();
        let spot = |n: &Sexpr, k: &str| n.get(k).and_then(|p| Some([p.num(0)?, p.num(1)?]));
        let near = |a: Option<XY>, b: XY| a.is_some_and(|a| away(a, b) < 2e-6);
        let name = |t: &Raw| nets_of[&(t.uuid_hi, t.uuid_lo)].clone();
        let moved = found["displaced"].as_array().ok_or("Invalid shove")?;
        let mut kept = std::collections::HashSet::new();
        // The engine numbers nets its own way. It says which is which, or an end that stayed put does.
        let named = found["names"].as_array().into_iter().flatten();
        let mut nets: HashMap<i64, String> =
            named.filter_map(|n| Some((n["net"].as_i64()?, n["name"].as_str()?.to_owned()))).collect();
        for s in moved {
            let code = s["trace"]["net"].as_i64().ok_or("Invalid shove net")?;
            for p in [&s["a"], &s["b"]] {
                let p = point_of(p).ok_or("Invalid shove")?;
                if let Some((t, _)) = old.iter().find(|(_, n)| near(spot(n, "start"), p) || near(spot(n, "end"), p)) {
                    nets.entry(code).or_insert_with(|| name(t));
                }
            }
        }
        for s in moved {
            let code = s["trace"]["net"].as_i64().unwrap_or(0);
            let net = nets.get(&code).ok_or("Blood pushed a track without saying which")?;
            let (a, b) = (point_of(&s["a"]).ok_or("Invalid shove")?, point_of(&s["b"]).ok_or("Invalid shove")?);
            let width = mm(s["trace"]["width"].as_i64().ok_or("Invalid shove width")?);
            let bits = s["trace"]["layers"].as_u64().ok_or("Invalid shove layer")?;
            let mut like: Vec<_> = old.iter().filter(|(t, _)| name(t) == *net).collect();
            if a == b {
                like.retain(|(t, n)| n.key() == "via" && !kept.contains(&(t.uuid_hi, t.uuid_lo)));
                like.sort_by(|x, y| {
                    let d = |n: &Sexpr| spot(n, "at").map_or(f64::MAX, |p| away(p, a));
                    d(&x.1).total_cmp(&d(&y.1))
                });
                let (t, via) = like.first().ok_or("Blood pushed an unknown via")?;
                kept.insert((t.uuid_hi, t.uuid_lo));
                let mut via = via.clone();
                *via.get_mut("at").ok_or("A via without a place")? = place("at", a);
                put.push(via);
                continue;
            }
            let layer = self.layers.iter().find(|l| l.copper && (0..64).contains(&l.id) && bits & (1 << l.id) != 0);
            let layer = layer.ok_or("Invalid shove layer")?.name.clone();
            let alike = |n: &Sexpr| {
                super::exposed::copper(n).is_some_and(|l| l == layer)
                    && n.get("width").and_then(|w| w.num(0)).is_some_and(|w| (w - width).abs() < 2e-6)
            };
            like.retain(|(_, n)| n.key() == "segment" && alike(n));
            // A pushed via gets a new one that goes on from a track that stays. Only such a one: another
            // of the net may be in a group or have its mask open.
            let mut others = vec![];
            if like.is_empty() {
                let ends: Vec<XY> = moved.iter().filter(|m| m["trace"]["net"] == s["trace"]["net"] && m["trace"]["layers"] == s["trace"]["layers"])
                    .flat_map(|m| [point_of(&m["a"]), point_of(&m["b"])]).flatten().collect();
                for (_, t) in self.on_net(net, &[KB_ITEM_TRACK])? {
                    let n = self.expression(t)?;
                    if alike(&n) && ends.iter().any(|p| near(spot(&n, "start"), *p) || near(spot(&n, "end"), *p)) {
                        others.push((t, n));
                    }
                }
                like = others.iter().collect();
            }
            // Of several the one that ran nearest: the solder mask may be open over some of them.
            let mut track = super::exposed::nearest([a, b], like.iter().map(|l| &l.1)).ok_or("Blood pushed an unknown track")?.clone();
            if track.key() == "arc" {
                track = super::track_drag::straight(track);
            }
            for (key, value) in [("start", place("start", a)), ("end", place("end", b))] {
                *track.get_mut(key).ok_or("A track without ends")? = value;
            }
            let from = super::board_edits::identity(&track).and_then(|u| self.stable.get(&uuid_words(&u.arg(0))?)).copied();
            super::placement::renew(&mut track);
            batch.born.extend(super::board_edits::identity(&track).map(|u| u.arg(0)).zip(from));
            put.push(track);
        }
        // Curves with another radius and the tracks at their ends stay what they are, elsewhere.
        for s in reshaped(&found) {
            let id = s["uuid"].as_str().and_then(uuid_words).and_then(|k| self.stable.get(&k)).ok_or("Something moved meanwhile")?;
            let mut n = self.expression(self.get(*id)?)?;
            if s["mid"].is_object() != (n.key() == "arc") {
                return Err("Blood bent another kind of track".into());
            }
            for (key, at) in [("start", "a"), ("mid", "mid"), ("end", "b")] {
                if s[at].is_object() {
                    n.set(place(key, point_of(&s[at]).ok_or("Invalid shove")?));
                }
            }
            put.push(n);
        }
        batch.gone = old.iter().filter(|(t, _)| !kept.contains(&(t.uuid_hi, t.uuid_lo))).map(|o| o.0).collect();
        batch.put = put;
        Ok(batch)
    }
}
/// What an answer to a shove says of curves, and of the tracks they run on into.
fn reshaped(found: &Value) -> impl Iterator<Item = &Value> {
    found["reshaped"].as_array().into_iter().flatten()
}
pub(super) fn place(key: &str, p: XY) -> Sexpr {
    sexpr::list(key, p.map(num))
}

/// Sizes from the rules, in mm.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ruled {
    pub width: Option<f64>,
    pub via: Option<f64>,
    pub drill: Option<f64>,
    pub pair_width: Option<f64>,
    pub pair_gap: Option<f64>,
    /// The clearance between the two vias of a pair, when asked about a via.
    pub via_gap: Option<f64>,
    /// The least and the greatest width that a new layer allows, and gap of a pair.
    pub width_within: Option<[f64; 2]>,
    pub gap_within: Option<[f64; 2]>,
}

impl Ruled {
    /// `size` where the limits allow it, or else what the rules want there. Without limits it stays.
    pub fn or_ruled(size: f64, within: Option<[f64; 2]>, ruled: Option<f64>) -> f64 {
        // To the nanometre, as KiCad compares.
        match (within, ruled) {
            (Some([least, most]), Some(ruled)) if size < least - 5e-7 || size > most + 5e-7 => ruled,
            _ => size,
        }
    }
}

impl Document {
    pub fn route_start(&mut self, at: XY, layer: &str, reach: impl Into<Joining>) -> Result<Start, String> {
        self.route_start_on(at, None, layer, reach)
    }
    /// The same with the place on the grid that is nearest to `at`.
    pub fn route_start_on(&mut self, at: XY, grid: Option<XY>, layer: &str, reach: impl Into<Joining>) -> Result<Start, String> {
        let _turn = agents::person();
        self.engine.route_start(&self.path, at, grid, layer, reach.into())
    }
    #[allow(clippy::too_many_arguments)]
    pub fn route_lead(
        &mut self, net: &str, layer: &str, sizes: [f64; 3], from: XY, to: XY, raw: XY, bend: impl Into<Bend>, way: Way, reach: impl Into<Joining>,
    ) -> Result<Lead, String> {
        let _turn = agents::person();
        let sizes = Sizes { width: sizes[0], via: sizes[1], drill: sizes[2] };
        self.engine.route_lead(net, layer, sizes, from, to, raw, bend.into(), way, reach.into())
    }
    /// What a route in hand, or both halves of a pair, becomes on the layer it goes on to. Asks the
    /// rules that were read when it started. None where they say nothing.
    pub fn sizes_on(&mut self, net: &str, mate: Option<&str>, layer: &str, at: XY) -> Result<Option<Ruled>, String> {
        let _turn = agents::person();
        self.engine.sizes_on(net, mate, layer, at)
    }
    /// The size and hole that the rules want of such a via on `net` at `at`. None where they say nothing.
    pub fn via_sizes(&mut self, net: &str, layer: &str, at: XY, span: &Span) -> Result<Option<[f64; 2]>, String> {
        let _turn = agents::person();
        self.engine.via_sizes(net, layer, at, span)
    }
    /// The same where what can be pushed gives way.
    pub fn via_pushes(&mut self, net: &str, at: XY, sizes: [f64; 3], span: Option<&Span>) -> Result<bool, String> {
        let _turn = agents::person();
        self.engine.via_pushes(net, at, Sizes { width: sizes[0], via: sizes[1], drill: sizes[2] }, span)
    }
    /// A via of `sizes` that goes all the way through, or else `span`.
    pub fn via_fits(&mut self, net: &str, at: XY, sizes: [f64; 3], span: Option<&Span>) -> Result<bool, String> {
        let _turn = agents::person();
        if let Some(span) = span {
            return self.engine.span_fits(net, at, span);
        }
        self.engine.via_fits(net, at, Sizes { width: sizes[0], via: sizes[1], drill: sizes[2] })
    }
}

#[cfg(test)]
#[path = "routing_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "bare_route_tests.rs"]
pub(crate) mod bare_route_tests;
