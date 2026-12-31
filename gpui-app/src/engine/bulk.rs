//! What a board has, item by item, for changes to many of them at once: KiCad's Edit Track & Via
//! Properties, Global Deletions and Swap Layers.
use super::board_edits::{Batch, depth};
use super::*;
use crate::editors::sexpr::{Sexpr, quote};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Class {
    Track,
    Through,
    Micro,
    Blind,
    Buried,
    Zone,
    Teardrop,
    /// A drawn shape. On `Edge.Cuts` it is part of the outline.
    Shape,
    Text,
    Footprint,
    /// Dimensions, tables, pictures and the like.
    Other,
}
impl Class {
    pub fn via(self) -> bool {
        matches!(self, Self::Through | Self::Micro | Self::Blind | Self::Buried)
    }
}

/// An item of the board itself, not of a footprint.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub id: u64,
    pub class: Class,
    pub net: String,
    /// Rule area / zone name (for `A.insideArea('...')`), empty for other items.
    pub name: String,
    /// The two that a via joins, or those of a zone. A through via has copper on all.
    pub layers: Vec<String>,
    /// The width of a track, or the size of a via.
    pub size: f64,
    pub drill: f64,
    pub locked: bool,
    /// Geometry in mm: `[start, end]` for segments, sampled points for arcs, `[at]` for vias.
    pub pts: Vec<[f64; 2]>,
    /// Polygon rings (outer contour + cutout holes, with `(arc ...)` edges sampled) for zones.
    pub rings: Vec<Vec<[f64; 2]>>,
}
impl Line {
    fn of(id: u64, n: &Sexpr, net: String) -> Self {
        let size = |k: &str| n.get(k).and_then(|s| s.num(0)).unwrap_or(0.);
        let layers: Vec<String> = match n.get("layers").or(n.get("layer")) {
            Some(l) => names(l).collect(),
            None => vec![],
        };
        let class = match n.key() {
            "segment" | "arc" => Class::Track,
            "via" if n.flag("micro") => Class::Micro,
            "via" if n.flag("buried") => Class::Buried,
            // Older files say blind for both.
            "via" if n.flag("blind") => if layers.iter().any(|l| l == "F.Cu" || l == "B.Cu") { Class::Blind } else { Class::Buried },
            "via" => Class::Through,
            "zone" if n.get("attr").is_some_and(|a| a.get("teardrop").is_some()) => Class::Teardrop,
            "zone" => Class::Zone,
            "gr_text" | "gr_text_box" => Class::Text,
            "footprint" => Class::Footprint,
            k if k.starts_with("gr_") => Class::Shape,
            _ => Class::Other,
        };
        let name = if class == Class::Zone {
            n.get("name").map(|s| s.arg(0)).unwrap_or_default()
        } else {
            String::new()
        };
        let xy = |k: &str| n.get(k).and_then(|s| Some([s.num(0)?, s.num(1)?]));
        let pts = match n.key() {
            "segment" => ["start", "end"].into_iter().filter_map(xy).collect(),
            "arc" => match (xy("start"), xy("mid"), xy("end")) {
                (Some(a), Some(b), Some(c)) => sample_arc(a, b, c),
                _ => ["start", "mid", "end"].into_iter().filter_map(xy).collect(),
            },
            "via" => xy("at").into_iter().collect(),
            _ => vec![],
        };
        let rings = if class == Class::Zone { zone_rings(n) } else { vec![] };
        let size = if class == Class::Track { size("width") } else { size("size") };
        let drill = if class.via() { n.get("drill").and_then(|s| s.num(0)).unwrap_or(0.) } else { 0. };
        Self { id, class, net, name, layers, size, drill, locked: n.flag("locked"), pts, rings }
    }
    /// Whether it has anything on the layer.
    pub fn on(&self, layer: &str) -> bool {
        let copper = layer.ends_with(".Cu");
        match self.class {
            Class::Through => copper,
            Class::Micro | Class::Blind | Class::Buried if self.layers.len() == 2 => {
                let (a, b) = (depth(&self.layers[0]), depth(&self.layers[1]));
                copper && (a.min(b)..=a.max(b)).contains(&depth(layer))
            }
            _ => self.layers.iter().any(|l| l == layer || l == "*.Cu" && copper || l == "F&B.Cu" && matches!(layer, "F.Cu" | "B.Cu")),
        }
    }
}

/// The names in `(layer …)` or `(layers …)`. The rest is `knockout` or settings in brackets.
fn names(n: &Sexpr) -> impl Iterator<Item = String> {
    n.items()[1..].iter().filter(|a| is_name(a)).map(Sexpr::text)
}
fn is_name(a: &Sexpr) -> bool {
    matches!(a, Sexpr::Atom(a) if a != "knockout")
}

/// What its net class asks of a net. `None` where neither it nor the default class says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetSizes {
    pub class: String,
    pub width: Option<f64>,
    /// Size and drill.
    pub via: Option<(f64, f64)>,
    pub micro: Option<(f64, f64)>,
    pub clearance: Option<f64>,
}

/// Custom `.kicad_dru` rule subset relevant to `Edit Tracks & Vias` ("as the net class has it").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DruConstraintKind {
    TrackWidth,
    ViaDiameter,
    HoleSize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DruConstraint {
    pub kind: DruConstraintKind,
    pub min: Option<f64>,
    pub opt: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DruRule {
    pub priority: i32,
    pub order: usize,
    pub layer: Option<String>,
    pub condition: Option<String>,
    pub constraints: Vec<DruConstraint>,
}

/// A named board zone / rule area for `A.insideArea('...')` / `A.intersectsArea('...')` DRU predicates.
#[derive(Clone, Debug, PartialEq)]
pub struct DruArea {
    pub name: String,
    pub layers: Vec<String>,
    /// All polygon rings (outer contour + cutout holes), with `(arc ...)` edges sampled.
    pub rings: Vec<Vec<[f64; 2]>>,
}

/// Parses all `(polygon (pts ...))` rings of a `(zone ...)`, sampling `(arc ...)` vertices.
fn zone_rings(n: &Sexpr) -> Vec<Vec<[f64; 2]>> {
    let xy = |node: &Sexpr, k: &str| node.get(k).and_then(|s| Some([s.num(0)?, s.num(1)?]));
    n.all("polygon")
        .filter_map(|p| p.get("pts"))
        .map(|pts| {
            let mut ring = Vec::new();
            for item in &pts.items()[1..] {
                match item.key() {
                    "arc" => {
                        if let (Some(a), Some(b), Some(c)) = (xy(item, "start"), xy(item, "mid"), xy(item, "end")) {
                            let sampled = sample_arc(a, b, c);
                            if ring.last() == sampled.first() {
                                ring.extend_from_slice(&sampled[1..]);
                            } else {
                                ring.extend(sampled);
                            }
                        }
                    }
                    "xy" => {
                        if let (Some(x), Some(y)) = (item.num(0), item.num(1)) {
                            ring.push([x, y]);
                        }
                    }
                    _ => {}
                }
            }
            ring
        })
        .filter(|r| r.len() >= 3)
        .collect()
}

/// Extracts named zones / rule areas with valid polygon rings from board `Line`s.
pub fn dru_areas_from_lines(lines: &[Line]) -> Vec<DruArea> {
    lines
        .iter()
        .filter(|l| l.class == Class::Zone && !l.name.is_empty() && !l.rings.is_empty())
        .map(|l| DruArea {
            name: l.name.clone(),
            layers: l.layers.clone(),
            rings: l.rings.clone(),
        })
        .collect()
}

/// Strips `# ...` line comments outside double-quoted strings in `.kicad_dru` files.
fn strip_dru_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    let mut in_quote = false;
    let mut escaped = false;
    while let Some(c) = chars.next() {
        if in_quote {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_quote = false;
            }
            continue;
        }
        if c == '"' {
            in_quote = true;
            out.push(c);
        } else if c == '#' {
            for next in chars.by_ref() {
                if next == '\n' {
                    out.push('\n');
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_dru_len_mm(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let (num_str, scale) = if let Some(v) = s.strip_suffix("mm") {
        (v, 1.0)
    } else if let Some(v) = s.strip_suffix("mil") {
        (v, 0.0254)
    } else if let Some(v) = s.strip_suffix("in") {
        (v, 25.4)
    } else if let Some(v) = s.strip_suffix("um").or_else(|| s.strip_suffix("µm")) {
        (v, 1e-3)
    } else {
        (s, 1.0)
    };
    let val = num_str.trim().parse::<f64>().ok()?;
    (val.is_finite() && val >= 0.0).then_some(val * scale)
}

/// Parses `.kicad_dru` custom rules for `track_width`, `via_diameter`, and `hole_size`.
pub fn parse_dru_rules(text: &str) -> Vec<DruRule> {
    // Strip `#` comments outside double quotes, then wrap in a synthetic root list so sexpr::parse
    // handles multiple top-level forms (`(version 1)` + `(rule ...)`).
    let stripped = strip_dru_comments(text);
    let wrapped = format!("(dru\n{stripped}\n)");
    let Ok(root) = crate::editors::sexpr::parse(&wrapped) else {
        return vec![];
    };
    let mut rules = Vec::new();
    for (order, node) in root.all("rule").enumerate() {
        let priority = node
            .get("priority")
            .and_then(|p| p.arg(0).parse::<i32>().ok())
            .unwrap_or(0);
        let layer = node.get("layer").map(|l| l.arg(0)).filter(|s| !s.is_empty());
        let condition = node.get("condition").map(|c| c.arg(0)).filter(|s| !s.is_empty());
        let mut constraints = Vec::new();
        for c in node.all("constraint") {
            let kind = match c.arg(0).as_str() {
                "track_width" => DruConstraintKind::TrackWidth,
                "via_diameter" => DruConstraintKind::ViaDiameter,
                "hole_size" => DruConstraintKind::HoleSize,
                _ => continue,
            };
            let min = c.get("min").and_then(|m| parse_dru_len_mm(&m.arg(0)));
            let opt = c.get("opt").and_then(|m| parse_dru_len_mm(&m.arg(0)));
            let max = c.get("max").and_then(|m| parse_dru_len_mm(&m.arg(0)));
            if min.is_some() || opt.is_some() || max.is_some() {
                constraints.push(DruConstraint { kind, min, opt, max });
            }
        }
        if !constraints.is_empty() {
            rules.push(DruRule { priority, order, layer, condition, constraints });
        }
    }
    rules.sort_by_key(|r| (r.priority, r.order));
    rules
}

fn glob_match(pat: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pat.chars().collect(), text.chars().collect());
    let (mut pi, mut ti) = (0, 0);
    let (mut star_p, mut star_t) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn glob_match_ci(pat: &str, text: &str) -> bool {
    glob_match(&pat.to_lowercase(), &text.to_lowercase())
}

fn area_on_layer(area: &DruArea, layer: &str) -> bool {
    let copper = layer.ends_with(".Cu");
    area.layers.iter().any(|l| {
        l == layer || (l == "*.Cu" && copper) || (l == "F&B.Cu" && matches!(layer, "F.Cu" | "B.Cu"))
    })
}

fn sample_arc(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Vec<[f64; 2]> {
    let d = 2.0 * (a[0] * (b[1] - c[1]) + b[0] * (c[1] - a[1]) + c[0] * (a[1] - b[1]));
    if d.abs() < 1e-9 {
        return vec![a, c];
    }
    let a2 = a[0] * a[0] + a[1] * a[1];
    let b2 = b[0] * b[0] + b[1] * b[1];
    let c2 = c[0] * c[0] + c[1] * c[1];
    let cx = (a2 * (b[1] - c[1]) + b2 * (c[1] - a[1]) + c2 * (a[1] - b[1])) / d;
    let cy = (a2 * (c[0] - b[0]) + b2 * (a[0] - c[0]) + c2 * (b[0] - a[0])) / d;
    let r = (a[0] - cx).hypot(a[1] - cy);
    let ta = (a[1] - cy).atan2(a[0] - cx);
    let tb = (b[1] - cy).atan2(b[0] - cx);
    let tc = (c[1] - cy).atan2(c[0] - cx);
    let norm = |ang: f64| ang.rem_euclid(std::f64::consts::TAU);
    let ccw_b = norm(tb - ta);
    let ccw_c = norm(tc - ta);
    let sweep = if ccw_b <= ccw_c { ccw_c } else { ccw_c - std::f64::consts::TAU };
    let max_sagitta = 0.00005_f64;
    let step_angle = if r > max_sagitta {
        2.0 * (1.0 - max_sagitta / r).clamp(-1.0, 1.0).acos()
    } else {
        std::f64::consts::FRAC_PI_8
    };
    let steps = ((sweep.abs() / step_angle.max(1e-6)).ceil() as usize).clamp(16, 8192);
    (0..=steps)
        .map(|i| {
            let t = ta + sweep * (i as f64 / steps as f64);
            [cx + r * t.cos(), cy + r * t.sin()]
        })
        .collect()
}

fn dist_point_to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-12 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len_sq).clamp(0.0, 1.0);
    (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy))
}

fn point_on_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> bool {
    dist_point_to_segment(p, a, b) <= 1e-6
}

fn segments_strictly_cross(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let cross = |o: [f64; 2], u: [f64; 2], v: [f64; 2]| (u[0] - o[0]) * (v[1] - o[1]) - (u[1] - o[1]) * (v[0] - o[0]);
    let d1 = cross(a, b, c);
    let d2 = cross(a, b, d);
    let d3 = cross(c, d, a);
    let d4 = cross(c, d, b);
    ((d1 > 1e-9 && d2 < -1e-9) || (d1 < -1e-9 && d2 > 1e-9))
        && ((d3 > 1e-9 && d4 < -1e-9) || (d3 < -1e-9 && d4 > 1e-9))
}

fn dist_segment_to_segment(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    if segments_strictly_cross(a, b, c, d) {
        return 0.0;
    }
    dist_point_to_segment(a, c, d)
        .min(dist_point_to_segment(b, c, d))
        .min(dist_point_to_segment(c, a, b))
        .min(dist_point_to_segment(d, a, b))
}

fn point_strictly_in_rings(p: [f64; 2], rings: &[Vec<[f64; 2]>]) -> bool {
    let mut inside_count = 0usize;
    for ring in rings {
        let n = ring.len();
        if n < 3 {
            continue;
        }
        let mut inside = false;
        let mut j = n - 1;
        for i in 0..n {
            let (a, b) = (ring[i], ring[j]);
            if point_on_segment(p, a, b) {
                return false;
            }
            if (a[1] > p[1]) != (b[1] > p[1]) {
                let x_int = (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0];
                if p[0] < x_int {
                    inside = !inside;
                }
            }
            j = i;
        }
        if inside {
            inside_count += 1;
        }
    }
    inside_count % 2 == 1
}

fn pts_bbox(pts: impl Iterator<Item = [f64; 2]>) -> Option<[f64; 4]> {
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    let mut any = false;
    for [x, y] in pts {
        any = true;
        b[0] = b[0].min(x);
        b[1] = b[1].min(y);
        b[2] = b[2].max(x);
        b[3] = b[3].max(y);
    }
    any.then_some(b)
}

fn line_inside_area(
    line: &Line,
    area: &DruArea,
    active_layer: Option<&str>,
    copper_layers: &[String],
) -> bool {
    if area.rings.is_empty() || line.pts.is_empty() {
        return false;
    }
    let layer_ok = match active_layer {
        Some(l) => area_on_layer(area, l),
        None => spanned_copper_layers(line, copper_layers)
            .iter()
            .any(|l| area_on_layer(area, l)),
    };
    if !layer_ok {
        return false;
    }
    let half = line.size.max(line.drill) * 0.5;
    let eps = 0.0005;
    // Fast AABB rejection (expanded by copper half-width) before O(N*M) ring tests.
    let Some(lb) = pts_bbox(line.pts.iter().copied()) else {
        return false;
    };
    let Some(ab) = pts_bbox(area.rings.iter().flat_map(|r| r.iter().copied())) else {
        return false;
    };
    if lb[2] + half < ab[0] || ab[2] + half < lb[0] || lb[3] + half < ab[1] || ab[3] + half < lb[1] {
        return false;
    }
    // 1. Any vertex strictly inside the solid region (odd parity across outer + cutout rings).
    if line.pts.iter().any(|&p| point_strictly_in_rings(p, &area.rings)) {
        return true;
    }
    // 2. Effective copper half-width / via radius overlap with KiCad default DRC epsilon 0.0005 mm
    //    (500 nm, `common/advanced_config.cpp:258`, `pcbexpr_functions.cpp:569,699-702`):
    //    `dist_segment_to_segment` already returns 0.0 on strict crossings, so skip the separate
    //    crossing pass when `half > eps`.
    if half <= eps {
        if line.pts.len() >= 2 {
            for seg in line.pts.windows(2) {
                for ring in &area.rings {
                    let n = ring.len();
                    for i in 0..n {
                        if segments_strictly_cross(seg[0], seg[1], ring[i], ring[(i + 1) % n]) {
                            return true;
                        }
                    }
                }
            }
        }
        return false;
    }
    let limit = half - eps;
    if line.pts.len() == 1 {
        let p = line.pts[0];
        for ring in &area.rings {
            let n = ring.len();
            for i in 0..n {
                if dist_point_to_segment(p, ring[i], ring[(i + 1) % n]) < limit {
                    return true;
                }
            }
        }
    } else {
        for seg in line.pts.windows(2) {
            for ring in &area.rings {
                let n = ring.len();
                for i in 0..n {
                    if dist_segment_to_segment(seg[0], seg[1], ring[i], ring[(i + 1) % n]) < limit {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn dru_layer_matches(rule_layer: &str, active_layer: Option<&str>) -> bool {
    match rule_layer {
        "*" | "*.Cu" => true,
        "outer" => matches!(active_layer, Some("F.Cu" | "B.Cu")),
        "inner" => active_layer.is_some_and(|l| l != "F.Cu" && l != "B.Cu" && l.ends_with(".Cu")),
        other => active_layer == Some(other),
    }
}

fn spanned_copper_layers(line: &Line, copper_layers: &[String]) -> Vec<String> {
    let board_cu: Vec<String> = if copper_layers.is_empty() {
        vec!["F.Cu".into(), "B.Cu".into()]
    } else {
        copper_layers.to_vec()
    };
    match line.class {
        Class::Track => line.layers.first().cloned().into_iter().collect(),
        Class::Through => board_cu,
        Class::Blind | Class::Buried | Class::Micro => {
            if line.layers.len() == 2 {
                let (a, b) = (depth(&line.layers[0]), depth(&line.layers[1]));
                let range = a.min(b)..=a.max(b);
                board_cu.into_iter().filter(|l| range.contains(&depth(l))).collect()
            } else {
                line.layers.clone()
            }
        }
        _ => line.layers.clone(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DruTok {
    Or,
    And,
    Not,
    Eq,
    Ne,
    LParen,
    RParen,
    Str(String),
    Ident(String),
}

fn tokenize_dru_expr(expr: &str) -> Option<Vec<DruTok>> {
    let mut out = Vec::new();
    let mut chars = expr.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            ' ' | '\t' | '\r' | '\n' => {}
            '(' => out.push(DruTok::LParen),
            ')' => out.push(DruTok::RParen),
            '|' if matches!(chars.peek(), Some(&(_, '|'))) => {
                chars.next();
                out.push(DruTok::Or);
            }
            '&' if matches!(chars.peek(), Some(&(_, '&'))) => {
                chars.next();
                out.push(DruTok::And);
            }
            '=' if matches!(chars.peek(), Some(&(_, '='))) => {
                chars.next();
                out.push(DruTok::Eq);
            }
            '!' if matches!(chars.peek(), Some(&(_, '='))) => {
                chars.next();
                out.push(DruTok::Ne);
            }
            '!' => out.push(DruTok::Not),
            '\'' | '"' => {
                let quote = c;
                let mut s = String::new();
                let mut closed = false;
                while let Some((_, ch)) = chars.next() {
                    if ch == quote {
                        closed = true;
                        break;
                    }
                    if ch == '\\' {
                        if let Some((_, esc)) = chars.next() {
                            s.push(esc);
                        } else {
                            return None;
                        }
                    } else {
                        s.push(ch);
                    }
                }
                if !closed {
                    return None;
                }
                out.push(DruTok::Str(s));
            }
            ch if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.') => {
                let mut end = i + ch.len_utf8();
                while let Some(&(ni, nc)) = chars.peek() {
                    if nc.is_ascii_alphanumeric() || matches!(nc, '_' | '.') {
                        end = ni + nc.len_utf8();
                        chars.next();
                    } else {
                        break;
                    }
                }
                out.push(DruTok::Ident(expr[i..end].to_owned()));
            }
            _ => return None,
        }
    }
    Some(out)
}

struct DruEval<'a> {
    toks: &'a [DruTok],
    pos: usize,
    line: &'a Line,
    net_class: &'a str,
    active_layer: Option<&'a str>,
    areas: &'a [DruArea],
    copper_layers: &'a [String],
}

impl<'a> DruEval<'a> {
    fn peek(&self) -> Option<&DruTok> {
        self.toks.get(self.pos)
    }

    fn parse_or(&mut self) -> Option<bool> {
        let mut lhs = self.parse_and()?;
        while self.peek() == Some(&DruTok::Or) {
            self.pos += 1;
            let rhs = self.parse_and()?;
            lhs = lhs || rhs;
        }
        Some(lhs)
    }

    fn parse_and(&mut self) -> Option<bool> {
        let mut lhs = self.parse_unary()?;
        while self.peek() == Some(&DruTok::And) {
            self.pos += 1;
            let rhs = self.parse_unary()?;
            lhs = lhs && rhs;
        }
        Some(lhs)
    }

    fn parse_unary(&mut self) -> Option<bool> {
        if self.peek() == Some(&DruTok::Not) {
            self.pos += 1;
            return Some(!self.parse_unary()?);
        }
        if self.peek() == Some(&DruTok::LParen) {
            self.pos += 1;
            let v = self.parse_or()?;
            if self.peek() != Some(&DruTok::RParen) {
                return None;
            }
            self.pos += 1;
            return Some(v);
        }
        self.parse_atom()
    }

    fn parse_atom(&mut self) -> Option<bool> {
        let ident = match self.peek()? {
            DruTok::Ident(s) => s.clone(),
            _ => return None,
        };
        self.pos += 1;
        // Function call: A.hasNetclass('...')
        if self.peek() == Some(&DruTok::LParen) {
            self.pos += 1;
            let arg = match self.peek()? {
                DruTok::Str(s) => {
                    let s = s.clone();
                    self.pos += 1;
                    s
                }
                _ => return None,
            };
            if self.peek() != Some(&DruTok::RParen) {
                return None;
            }
            self.pos += 1;
            return match ident.as_str() {
                "A.hasNetclass" => Some(glob_match(&arg, self.net_class)),
                "A.insideArea" | "A.intersectsArea" => {
                    let matched = self.areas.iter().any(|area| {
                        glob_match(&arg, &area.name)
                            && line_inside_area(
                                self.line,
                                area,
                                self.active_layer,
                                self.copper_layers,
                            )
                    });
                    Some(matched)
                }
                _ => None,
            };
        }
        // Boolean property: A.Locked
        if !matches!(self.peek(), Some(DruTok::Eq | DruTok::Ne)) {
            return match ident.as_str() {
                "A.Locked" => Some(self.line.locked),
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            };
        }
        let eq = self.peek() == Some(&DruTok::Eq);
        self.pos += 1;
        let rhs = match self.peek()? {
            DruTok::Str(s) => {
                let s = s.clone();
                self.pos += 1;
                s
            }
            _ => return None,
        };
        let matched = match ident.as_str() {
            "A.NetName" => glob_match(&rhs, &self.line.net),
            "A.NetClass" => glob_match_ci(&rhs, self.net_class),
            "A.Type" => {
                let kind = if self.line.class == Class::Track { "Track" } else { "Via" };
                rhs.eq_ignore_ascii_case(kind)
            }
            "A.Layer" => dru_layer_matches(&rhs, self.active_layer),
            _ => return None,
        };
        Some(if eq { matched } else { !matched })
    }
}

fn eval_dru_condition(
    expr: &str,
    line: &Line,
    net_class: &str,
    active_layer: Option<&str>,
    areas: &[DruArea],
    copper_layers: &[String],
) -> bool {
    let Some(toks) = tokenize_dru_expr(expr) else {
        return false;
    };
    let mut ev = DruEval { toks: &toks, pos: 0, line, net_class, active_layer, areas, copper_layers };
    ev.parse_or().filter(|_| ev.pos == ev.toks.len()).unwrap_or(false)
}

#[derive(Clone, Copy, Debug, Default)]
struct DruBounds {
    min: Option<f64>,
    opt: Option<f64>,
    max: Option<f64>,
}

impl DruBounds {
    /// KiCad `MINOPTMAX::Merge` (`drc/drc_rule.cpp:121-142`): largest min, smallest max,
    /// and FIRST available opt.
    fn merge(&mut self, other: Self) {
        self.min = match (self.min, other.min) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        self.max = match (self.max, other.max) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if self.opt.is_none() {
            self.opt = other.opt;
        }
    }

    /// KiCad `MINOPTMAX::PinnedOpt()` (`minoptmax.h`), falling back to `min` when no `opt` exists.
    fn resolve(self) -> Option<f64> {
        if let Some(o) = self.opt {
            let mut pinned = o;
            if let Some(lo) = self.min {
                if pinned < lo {
                    pinned = lo;
                }
            }
            if let Some(hi) = self.max {
                if pinned > hi {
                    pinned = hi;
                }
            }
            (pinned > 0.0).then_some(pinned)
        } else {
            self.min.filter(|&v| v > 0.0)
        }
    }
}

fn eval_dru_bounds_on_layer(
    rules: &[DruRule],
    kind: DruConstraintKind,
    line: &Line,
    net_class: &str,
    active_layer: Option<&str>,
    board_min: Option<f64>,
    class_opt: Option<f64>,
    areas: &[DruArea],
    copper_layers: &[String],
) -> DruBounds {
    let mut bounds = DruBounds {
        min: board_min.filter(|&v| v > 0.0),
        opt: class_opt,
        max: None,
    };
    for rule in rules {
        if let Some(ref layer) = rule.layer {
            if !dru_layer_matches(layer, active_layer) {
                continue;
            }
        }
        if let Some(ref cond) = rule.condition {
            if !eval_dru_condition(cond, line, net_class, active_layer, areas, copper_layers) {
                continue;
            }
        }
        for c in &rule.constraints {
            if c.kind != kind {
                continue;
            }
            if c.min.is_some() {
                bounds.min = c.min;
            }
            if c.opt.is_some() {
                bounds.opt = c.opt;
            }
            if c.max.is_some() {
                bounds.max = c.max;
            }
        }
    }
    bounds
}

/// Resolves `"as the net class has it"` track width, honoring `.kicad_dru` `track_width` rules
/// (KiCad `PCB_EDIT_FRAME::SetTrackSegmentWidth`, `edit_track_width.cpp:38-45` and
/// `drc_engine.cpp:333-336,1128-1149`) with the board minimum and net class width seeded into
/// `EvalRules`.
pub fn resolve_track_width(
    rules: &[DruRule],
    line: &Line,
    net_class: &str,
    class_width: Option<f64>,
    board_min_width: Option<f64>,
    areas: &[DruArea],
) -> Option<f64> {
    let layer = line.layers.first().map(String::as_str);
    let bounds = eval_dru_bounds_on_layer(
        rules,
        DruConstraintKind::TrackWidth,
        line,
        net_class,
        layer,
        board_min_width,
        class_width,
        areas,
        &[],
    );
    bounds.resolve()
}

/// Resolves `"as the net class has it"` via `(diameter, drill)`, honoring `.kicad_dru`
/// `via_diameter` per spanned copper layer (`drc_engine.cpp:395-410,444` seeding board min and
/// class `opt` inside each `EvalRules` call before `pcb_track.cpp:725-766` /
/// `drc_rule.cpp:121-142` merges across layers) and `hole_size` once with `UNDEFINED_LAYER`
/// (`drc_engine.cpp:426-427,462`).
pub fn resolve_via_size(
    rules: &[DruRule],
    line: &Line,
    net_class: &str,
    class_via: Option<(f64, f64)>,
    board_min_via: (Option<f64>, Option<f64>),
    copper_layers: &[String],
    areas: &[DruArea],
) -> Option<(f64, f64)> {
    let spanned = spanned_copper_layers(line, copper_layers);
    let class_dia = class_via.map(|v| v.0);
    let class_drill = class_via.map(|v| v.1);
    let mut dia_bounds = DruBounds::default();
    for layer in &spanned {
        let b = eval_dru_bounds_on_layer(
            rules,
            DruConstraintKind::ViaDiameter,
            line,
            net_class,
            Some(layer.as_str()),
            board_min_via.0,
            class_dia,
            areas,
            copper_layers,
        );
        dia_bounds.merge(b);
    }
    let hole_bounds = eval_dru_bounds_on_layer(
        rules,
        DruConstraintKind::HoleSize,
        line,
        net_class,
        None,
        board_min_via.1,
        class_drill,
        areas,
        copper_layers,
    );
    let dia = dia_bounds.resolve()?;
    let drill = hole_bounds.resolve()?;
    (dia > drill && drill > 0.0).then_some((dia, drill))
}

/// The names of the layers with others in their place. `F&B.Cu` and `*.Cu` stand for several.
/// False when nothing changed.
fn swap(n: &mut Sexpr, to: &BTreeMap<String, String>, copper: &[String]) -> bool {
    let (via, open) = (n.key() == "via", super::exposed::is_open(n) && matches!(n.key(), "segment" | "arc"));
    if open {
        // The mask over it goes along with its copper.
        let Some(new) = super::exposed::copper(n).and_then(|l| to.get(&l).filter(|t| **t != l)) else { return false };
        let margin = super::exposed::margin(n);
        super::exposed::lay(n, new, true, margin);
        return true;
    }
    let Sexpr::List(items) = n else { return false };
    let mut changed = false;
    for c in items.iter_mut() {
        if !matches!(c.key(), "layer" | "layers") {
            changed |= swap(c, to, copper);
            continue;
        }
        let mut was: Vec<String> = vec![];
        for name in names(c) {
            match name.as_str() {
                "*.Cu" => was.extend(copper.iter().cloned()),
                "F&B.Cu" => was.extend(["F.Cu".into(), "B.Cu".into()]),
                _ => was.push(name),
            }
        }
        let mut next: Vec<String> = vec![];
        for name in &was {
            let new = to.get(name).unwrap_or(name);
            if !next.contains(new) {
                next.push(new.clone());
            }
        }
        if was.iter().collect::<BTreeSet<_>>() == next.iter().collect() {
            continue;
        }
        if via {
            next.sort_by_key(|l| depth(l));
        }
        changed = true;
        let rest: Vec<Sexpr> = c.items()[1..].iter().filter(|a| !is_name(a)).cloned().collect();
        let key = c.items()[0].clone();
        *c = Sexpr::List([key].into_iter().chain(next.iter().map(|l| quote(l))).chain(rest).collect());
    }
    changed
}

impl Doc {
    /// Every item of the board, those of footprints left out.
    pub(super) fn lines(&mut self) -> R<Vec<Line>> {
        if self.kind != KB_DOC_BOARD {
            return Err("This works on a board".into());
        }
        let mut seen = std::collections::HashSet::new();
        // Teardrops have no name. Their ids hold until the next change.
        let mut drops: HashMap<u64, Sexpr> = self.made_drops()?.into_iter().collect();
        let mut out = vec![];
        for id in self.ids.iter().copied() {
            if !seen.insert(id) {
                continue;
            }
            let t = self.get(id)?;
            let n = match drops.remove(&id) {
                Some(n) => n,
                None if t.uuid_hi | t.uuid_lo == 0 => continue,
                None => self.expression(t)?,
            };
            let net = if t.net_len > 0 { self.text_at(t.net_off, t.net_len)?.to_owned() } else { String::new() };
            out.push(Line::of(id, &n, net));
        }
        Ok(out)
    }
    /// Named zones / rule areas only (skips tracks, arcs, vias, footprints, and teardrops).
    pub(super) fn dru_areas(&mut self) -> R<Vec<DruArea>> {
        if self.kind != KB_DOC_BOARD {
            return Ok(vec![]);
        }
        let mut seen = std::collections::HashSet::new();
        let mut out = vec![];
        for id in self.ids.iter().copied() {
            if !seen.insert(id) {
                continue;
            }
            let t = self.get(id)?;
            if t.kind != KB_ITEM_ZONE || (t.uuid_hi | t.uuid_lo) == 0 {
                continue;
            }
            let n = self.expression(t)?;
            if n.get("attr").is_some_and(|a| a.get("teardrop").is_some()) {
                continue;
            }
            let name = n.get("name").map(|s| s.arg(0)).unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let rings = zone_rings(&n);
            if rings.is_empty() {
                continue;
            }
            let layers: Vec<String> = match n.get("layers").or(n.get("layer")) {
                Some(l) => names(l).collect(),
                None => vec![],
            };
            out.push(DruArea { name, layers, rings });
        }
        Ok(out)
    }
    pub(super) fn net_sizes(&mut self, path: &Path, nets: BTreeSet<String>) -> R<HashMap<String, NetSizes>> {
        let project = path.with_extension("kicad_pro");
        let Ok(text) = std::fs::read(&project) else {
            // A board on its own has KiCad's built-in class.
            let class = NetSizes { class: "Default".into(), width: Some(0.2), via: Some((0.6, 0.3)), micro: Some((0.3, 0.1)), clearance: Some(0.2) };
            return Ok(nets.into_iter().map(|net| (net, class.clone())).collect());
        };
        let text: Value = serde_json::from_slice(&text).map_err(|e| format!("The project file is damaged: {e}"))?;
        let classes = text.pointer("/net_settings/classes").and_then(Value::as_array).cloned().unwrap_or_default();
        let micro = |class: &str| {
            let of = |name: &str, key: &str| classes.iter().find(|c| c["name"] == name).and_then(|c| c[key].as_f64()).filter(|v| *v > 0.);
            let size = |key| of(class, key).or_else(|| of("Default", key));
            size("microvia_diameter").zip(size("microvia_drill"))
        };
        let mut out = HashMap::new();
        for net in nets {
            let found = dispatch("pcb.query_netclass", &serde_json::json!({ "project": project, "net": net }))?;
            let size = |k: &str| found[k].as_i64().filter(|v| *v > 0).map(mm);
            let class = found["primary"].as_str().unwrap_or("Default").to_owned();
            let via = size("via_diameter_nm").zip(size("via_drill_nm"));
            out.insert(net, NetSizes { width: size("track_width_nm"), via, micro: micro(&class), clearance: size("clearance_nm"), class });
        }
        Ok(out)
    }
    /// Tracks, vias that do not go all the way through, zones and drawings on other layers. Parts
    /// stay as they are, as in KiCad. Zones lose their fill.
    pub(super) fn swap_layers(&mut self, actor: &str, to: &BTreeMap<String, String>) -> R<Vec<u64>> {
        for (from, to) in to {
            self.known_layer(from)?;
            self.known_layer(to)?;
            if from.ends_with(".Cu") != to.ends_with(".Cu") {
                return Err(format!("{from} cannot become {to}: only one of them is copper"));
            }
        }
        let copper: Vec<String> = self.layers.iter().filter(|l| l.copper).map(|l| l.name.clone()).collect();
        let mut batch = Batch::default();
        let mut drops = self.made_drops()?;
        let mut swapped = false;
        for (_, n) in &mut drops {
            swapped |= swap(n, to, &copper);
        }
        for line in self.lines()? {
            if matches!(line.class, Class::Through | Class::Footprint) || drops.iter().any(|d| d.0 == line.id) {
                continue;
            }
            let mut n = self.expression(self.get(line.id)?)?;
            if swap(&mut n, to, &copper) {
                if n.key() == "zone" {
                    n.items_mut().retain(|c| !matches!(c.key(), "filled_polygon" | "fill_segments"));
                }
                if n.key() == "via" && n.get("layers").is_some_and(|l| l.items().len() < 3) {
                    return Err("A via would begin and end on the same layer".into());
                }
                batch.put.push(n);
            }
        }
        if batch.put.is_empty() && !swapped {
            return Err("Nothing is on these layers".into());
        }
        let drops = swapped.then(|| drops.into_iter().map(|d| d.1).collect());
        self.commit_with_drops(actor, "Swap layers", batch, drops)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Line {
        Line::of(1, &sexpr::parse(text).unwrap(), String::new())
    }
    fn swapped(text: &str) -> String {
        let to = [("F.Cu", "In1.Cu"), ("In1.Cu", "F.Cu"), ("F.SilkS", "B.SilkS")].map(|(a, b)| (a.to_owned(), b.to_owned())).into();
        let copper = ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"].map(String::from);
        let mut n = sexpr::parse(text).unwrap();
        if swap(&mut n, &to, &copper) { n.compact() } else { "same".into() }
    }

    #[test]
    fn items_are_told_apart() {
        let track = line(r#"(segment (start 0 0) (end 1 1) (width 0.25) (locked yes) (layer "In1.Cu") (net "A"))"#);
        assert_eq!((track.class, track.size, track.locked), (Class::Track, 0.25, true));
        assert!(track.on("In1.Cu") && !track.on("F.Cu"));
        let through = line(r#"(via (at 0 0) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "A"))"#);
        assert_eq!((through.class, through.size, through.drill), (Class::Through, 0.6, 0.3));
        assert!(through.on("In2.Cu") && !through.on("F.SilkS"));
        let blind = line(r#"(via blind (at 0 0) (size 0.6) (drill 0.3) (layers "F.Cu" "In2.Cu") (net "A"))"#);
        assert!(blind.class == Class::Blind && blind.on("In1.Cu") && !blind.on("B.Cu"));
        assert_eq!(line(r#"(via blind (at 0 0) (size 0.6) (drill 0.3) (layers "In1.Cu" "In2.Cu"))"#).class, Class::Buried);
        assert_eq!(line(r#"(via micro (at 0 0) (size 0.3) (drill 0.1) (layers "F.Cu" "In1.Cu"))"#).class, Class::Micro);
        assert_eq!(line(r#"(zone (net "A") (layer "F.Cu") (attr (teardrop (type padvia))))"#).class, Class::Teardrop);
        assert!(line(r#"(zone (net "A") (layers "F&B.Cu"))"#).on("B.Cu"));
        assert_eq!(line(r#"(gr_line (start 0 0) (end 1 1) (layer "Edge.Cuts"))"#).class, Class::Shape);
        assert_eq!(line(r#"(gr_text "x" (at 0 0) (layer "F.SilkS" knockout))"#).class, Class::Text);
    }

    #[test]
    fn layers_are_swapped_by_name() {
        assert_eq!(swapped(r#"(segment (width 0.2) (layer "F.Cu"))"#), r#"(segment (width 0.2) (layer "In1.Cu"))"#);
        assert_eq!(swapped(r#"(segment (width 0.2) (layer "B.Cu"))"#), "same");
        assert_eq!(swapped(r#"(gr_text "F.Cu" (layer "F.SilkS" knockout))"#), r#"(gr_text "F.Cu" (layer "B.SilkS" knockout))"#);
        // A via's pair stays in order. Both layers changing places is no change to a zone.
        assert_eq!(swapped(r#"(via blind (layers "In1.Cu" "In2.Cu"))"#), r#"(via blind (layers "F.Cu" "In2.Cu"))"#);
        assert_eq!(swapped(r#"(zone (layers "F.Cu" "In1.Cu"))"#), "same");
        assert_eq!(swapped(r#"(zone (layers "F&B.Cu"))"#), r#"(zone (layers "In1.Cu" "B.Cu"))"#);
    }

    #[test]
    fn custom_dru_rules_override_netclass_track_and_via_sizes() {
        let dru = r#"
(version 1)
# Disabled rule and unmatched '(' comment must be ignored:
# (rule "disabled" (constraint track_width (opt 0.99mm)))
# note: (unmatched paren
(rule "Low priority #power"
  (priority 1)
  (condition "A.NetClass == 'pow*'")
  (constraint track_width (min 0.4mm) (opt 0.5mm)))
(rule "High priority F.Cu GND"
  (priority 10)
  (layer "F.Cu")
  (condition "A.NetName == 'GND' && A.Type == 'Track'")
  (constraint track_width (min 0.8mm) (opt 1.2mm) (max 1.0mm)))
(rule "Outer vias"
  (layer "outer")
  (condition "A.hasNetclass('Pow*')")
  (constraint via_diameter (opt 30mil)))
(rule "Power via drill"
  (condition "A.hasNetclass('Pow*')")
  (constraint hole_size (min 0.35mm)))
(rule "BGA neckdown"
  (priority 99)
  (condition "A.insideArea('BGA')")
  (constraint track_width (min 0.1mm) (opt 0.1mm)))
"#;
        let rules = parse_dru_rules(dru);
        assert_eq!(rules.len(), 5);
        let two_cu: Vec<String> = ["F.Cu", "B.Cu"].map(String::from).into();
        let four_cu: Vec<String> = ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"].map(String::from).into();
        let mk = |id, class, net: &str, layers: &[&str], size, drill, pts: Vec<[f64; 2]>| Line {
            id,
            class,
            net: net.into(),
            name: String::new(),
            layers: layers.iter().map(|l| (*l).to_owned()).collect(),
            size,
            drill,
            locked: false,
            pts,
            rings: vec![],
        };
        let bga_zone = line(r#"(zone (name "BGA") (layer "F.Cu") (keepout (tracks allowed)) (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10) (xy 0 10))))"#);
        let areas = dru_areas_from_lines(&[bga_zone]);
        assert_eq!(areas.len(), 1);
        let gnd_f = mk(1, Class::Track, "GND", &["F.Cu"], 0.25, 0.0, vec![[20.0, 20.0], [30.0, 20.0]]);
        let gnd_b = mk(2, Class::Track, "GND", &["B.Cu"], 0.25, 0.0, vec![[5.0, 5.0], [8.0, 5.0]]);
        let sig_f = mk(3, Class::Track, "SIG", &["F.Cu"], 0.25, 0.0, vec![[20.0, 20.0], [30.0, 20.0]]);
        let sig_in_bga = mk(9, Class::Track, "SIG", &["F.Cu"], 0.25, 0.0, vec![[2.0, 2.0], [8.0, 8.0]]);
        let sig_cross_bga = mk(10, Class::Track, "SIG", &["F.Cu"], 0.25, 0.0, vec![[-5.0, 5.0], [15.0, 5.0]]);
        let via_p = mk(4, Class::Through, "GND", &["F.Cu", "B.Cu"], 0.6, 0.3, vec![[20.0, 20.0]]);
        let no_min = (None, None);
        // High-priority F.Cu GND outside BGA pins opt=1.2mm to max=1.0mm.
        assert_eq!(resolve_track_width(&rules, &gnd_f, "Power", Some(0.25), None, &areas), Some(1.0));
        // B.Cu GND inside BGA XY but on B.Cu (BGA is F.Cu only) falls through to case-insensitive 'pow*' rule (0.5mm).
        assert_eq!(resolve_track_width(&rules, &gnd_b, "Power", Some(0.25), None, &areas), Some(0.5));
        // Default net outside BGA falls back to netclass width (0.25mm); inside or crossing BGA on F.Cu takes 0.1mm.
        assert_eq!(resolve_track_width(&rules, &sig_f, "Default", Some(0.25), None, &areas), Some(0.25));
        assert_eq!(resolve_track_width(&rules, &sig_in_bga, "Default", Some(0.25), None, &areas), Some(0.1));
        assert_eq!(resolve_track_width(&rules, &sig_cross_bga, "Default", Some(0.25), None, &areas), Some(0.1));
        // Copper half-width + DRC epsilon (`pcbexpr_functions.cpp:569,699-702`):
        // 0.4 mm track at y=-0.1 overlaps [0..10]^2, tangent y=-0.2 misses; same for 0.6 mm via at y=-0.2 vs -0.3.
        let intersects_dru = parse_dru_rules(
            r#"(version 1)
(rule "BGA track" (condition "A.intersectsArea('BGA')") (constraint track_width (opt 0.12mm)))
(rule "BGA via" (condition "A.intersectsArea('BGA')") (constraint via_diameter (opt 0.45mm)))
"#,
        );
        let trk_over = mk(20, Class::Track, "SIG", &["F.Cu"], 0.4, 0.0, vec![[2.0, -0.1994], [8.0, -0.1994]]);
        let trk_tang = mk(21, Class::Track, "SIG", &["F.Cu"], 0.4, 0.0, vec![[2.0, -0.1998], [8.0, -0.1998]]);
        assert_eq!(resolve_track_width(&intersects_dru, &trk_over, "Default", Some(0.25), None, &areas), Some(0.12));
        assert_eq!(resolve_track_width(&intersects_dru, &trk_tang, "Default", Some(0.25), None, &areas), Some(0.25));
        let via_over = mk(22, Class::Through, "SIG", &["F.Cu", "B.Cu"], 0.6, 0.3, vec![[5.0, -0.2]]);
        let via_tang = mk(23, Class::Through, "SIG", &["F.Cu", "B.Cu"], 0.6, 0.3, vec![[5.0, -0.3]]);
        assert_eq!(resolve_via_size(&intersects_dru, &via_over, "Default", Some((0.6, 0.3)), no_min, &two_cu, &areas), Some((0.45, 0.3)));
        assert_eq!(resolve_via_size(&intersects_dru, &via_tang, "Default", Some((0.6, 0.3)), no_min, &two_cu, &areas), Some((0.6, 0.3)));
        // Circular arc (5,0) via (0,5) to (-5,0): [2.4,2.6]^2 hits chord but misses arc; [3.45,3.6]^2 hits arc.
        let arc_line = line(r#"(arc (start 5 0) (mid 0 5) (end -5 0) (width 0.2) (layer "F.Cu") (net "SIG"))"#);
        let chord_box = DruArea { name: "CHORD".into(), layers: vec!["F.Cu".into()], rings: vec![vec![[2.4, 2.4], [2.6, 2.4], [2.6, 2.6], [2.4, 2.6]]] };
        let arc_box = DruArea { name: "ARC".into(), layers: vec!["F.Cu".into()], rings: vec![vec![[3.45, 3.45], [3.6, 3.45], [3.6, 3.6], [3.45, 3.6]]] };
        let arc_dru = parse_dru_rules(
            r#"(version 1)
(rule "in chord" (condition "A.insideArea('CHORD')") (constraint track_width (opt 0.90mm)))
(rule "in arc" (condition "A.insideArea('ARC')") (constraint track_width (opt 0.15mm)))
"#,
        );
        assert_eq!(resolve_track_width(&arc_dru, &arc_line, "Default", Some(0.25), None, &[chord_box.clone(), arc_box.clone()]), Some(0.15));
        let neg_arc_dru = parse_dru_rules(r#"(version 1) (rule "not chord" (condition "!A.insideArea('CHORD')") (constraint track_width (opt 0.33mm)))"#);
        assert_eq!(resolve_track_width(&neg_arc_dru, &arc_line, "Default", Some(0.25), None, &[chord_box, arc_box]), Some(0.33));
        // Large-radius semicircle (r = 100 mm, width 0.10 mm): 0.04 mm square on true centerline at pi/64 hits.
        let big_arc = line(r#"(arc (start 100 0) (mid 0 100) (end -100 0) (width 0.1) (layer "F.Cu") (net "SIG"))"#);
        let (ax, ay) = (99.879546, 4.906767);
        let tiny_box = DruArea {
            name: "ARC".into(),
            layers: vec!["F.Cu".into()],
            rings: vec![vec![[ax - 0.02, ay - 0.02], [ax + 0.02, ay - 0.02], [ax + 0.02, ay + 0.02], [ax - 0.02, ay + 0.02]]],
        };
        assert_eq!(resolve_track_width(&arc_dru, &big_arc, "Default", Some(0.25), None, &[tiny_box]), Some(0.15));
        // Near-tangent large-radius arc (r=100.5, width=0.4, area at y=100.6994 -> gap 0.1994 < 0.1995 hits).
        let near_arc = line(r#"(arc (start 100.5 0) (mid 0 100.5) (end -100.5 0) (width 0.4) (layer "F.Cu") (net "SIG"))"#);
        let near_box = DruArea {
            name: "ARC".into(),
            layers: vec!["F.Cu".into()],
            rings: vec![vec![[-1.0, 100.6994], [1.0, 100.6994], [1.0, 102.0], [-1.0, 102.0]]],
        };
        assert_eq!(resolve_track_width(&arc_dru, &near_arc, "Default", Some(0.25), None, &[near_box]), Some(0.15));

        // Cutout hole: outer 0..10 with 3..7 hole; track wholly in hole misses, encroaching wall hits.
        let hole_zone = line(
            r#"(zone (name "DONUT") (layer "F.Cu")
                (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10) (xy 0 10)))
                (polygon (pts (xy 3 3) (xy 7 3) (xy 7 7) (xy 3 7))))"#,
        );
        let hole_areas = dru_areas_from_lines(&[hole_zone]);
        let hole_dru = parse_dru_rules(r#"(version 1) (rule "donut" (condition "A.insideArea('DONUT')") (constraint track_width (opt 0.14mm)))"#);
        let in_hole = mk(30, Class::Track, "SIG", &["F.Cu"], 0.2, 0.0, vec![[4.0, 5.0], [6.0, 5.0]]);
        let on_wall = mk(31, Class::Track, "SIG", &["F.Cu"], 0.2, 0.0, vec![[3.05, 4.0], [3.05, 6.0]]);
        let in_rim = mk(32, Class::Track, "SIG", &["F.Cu"], 0.2, 0.0, vec![[1.0, 5.0], [2.0, 5.0]]);
        assert_eq!(resolve_track_width(&hole_dru, &in_hole, "Default", Some(0.25), None, &hole_areas), Some(0.25));
        assert_eq!(resolve_track_width(&hole_dru, &on_wall, "Default", Some(0.25), None, &hole_areas), Some(0.14));
        assert_eq!(resolve_track_width(&hole_dru, &in_rim, "Default", Some(0.25), None, &hole_areas), Some(0.14));

        // Curved zone edge `(arc ...)`: via inside outward semicircular bulge hits, outside misses.
        let bulge_zone = line(
            r#"(zone (name "BULGE") (layer "F.Cu")
                (polygon (pts (xy 0 0) (xy 10 0) (arc (start 10 0) (mid 15 5) (end 10 10)) (xy 0 10))))"#,
        );
        let bulge_areas = dru_areas_from_lines(&[bulge_zone]);
        let bulge_dru = parse_dru_rules(r#"(version 1) (rule "bulge" (condition "A.intersectsArea('BULGE')") (constraint via_diameter (opt 0.48mm)))"#);
        let via_in_bulge = mk(33, Class::Through, "SIG", &["F.Cu", "B.Cu"], 0.6, 0.3, vec![[13.0, 5.0]]);
        let via_out_bulge = mk(34, Class::Through, "SIG", &["F.Cu", "B.Cu"], 0.6, 0.3, vec![[16.0, 5.0]]);
        assert_eq!(resolve_via_size(&bulge_dru, &via_in_bulge, "Default", Some((0.6, 0.3)), no_min, &two_cu, &bulge_areas), Some((0.48, 0.3)));
        assert_eq!(resolve_via_size(&bulge_dru, &via_out_bulge, "Default", Some((0.6, 0.3)), no_min, &two_cu, &bulge_areas), Some((0.6, 0.3)));
        // Power via gets 30mil (0.762mm) diameter and 0.35mm drill.
        let (vd, vh) = resolve_via_size(&rules, &via_p, "Power", Some((0.6, 0.3)), no_min, &two_cu, &areas).unwrap();
        assert!((vd - 0.762).abs() < 1e-6 && (vh - 0.35).abs() < 1e-6);

        // UTF-8 quoted literals (`'+5V_µC'`) and `#` inside quoted strings are preserved verbatim.
        let utf8_dru = parse_dru_rules(
            r#"(version 1)
(rule "Non-uC" (condition "A.NetName != '+5V_µC'") (constraint track_width (opt 0.40mm)))
(rule "Hash net" (condition "A.NetName == '#CS'") (constraint track_width (opt 0.35mm)))
(rule "Outside BGA" (condition "!A.insideArea('BGA') && A.NetName == '+5V_µC'") (constraint track_width (opt 0.30mm)))
"#,
        );
        let uc_in = mk(11, Class::Track, "+5V_µC", &["F.Cu"], 0.25, 0.0, vec![[5.0, 5.0], [6.0, 6.0]]);
        let uc_out = mk(12, Class::Track, "+5V_µC", &["F.Cu"], 0.25, 0.0, vec![[20.0, 20.0], [25.0, 20.0]]);
        let cs_net = mk(13, Class::Track, "#CS", &["F.Cu"], 0.25, 0.0, vec![[20.0, 20.0], [25.0, 20.0]]);
        assert_eq!(resolve_track_width(&utf8_dru, &uc_in, "Default", Some(0.20), None, &areas), Some(0.20));
        assert_eq!(resolve_track_width(&utf8_dru, &uc_out, "Default", Some(0.20), None, &areas), Some(0.30));
        assert_eq!(resolve_track_width(&utf8_dru, &cs_net, "Default", Some(0.20), None, &areas), Some(0.35));

        // Partial rules seed the netclass opt (`drc_engine.cpp:333-336,1128-1149`):
        // (max 0.30mm) caps class 0.50 -> 0.30; (min 0.20mm) keeps class 0.50 -> 0.50.
        let max_only = parse_dru_rules(r#"(version 1) (rule "cap" (constraint track_width (max 0.30mm)))"#);
        let min_only = parse_dru_rules(r#"(version 1) (rule "floor" (constraint track_width (min 0.20mm)))"#);
        assert_eq!(resolve_track_width(&max_only, &sig_f, "Default", Some(0.50), None, &[]), Some(0.30));
        assert_eq!(resolve_track_width(&min_only, &sig_f, "Default", Some(0.50), None, &[]), Some(0.50));

        // Board minima (`drc_engine.cpp:334-335,408-409,426-427`):
        // class 0.20 mm with board min 0.30 mm pins to 0.30 mm, even with an opt-only 0.25 mm DRU;
        // an explicit DRU min overrides the seeded board min.
        let opt_below_min = parse_dru_rules(r#"(version 1) (rule "narrow" (constraint track_width (opt 0.25mm)))"#);
        let min_override = parse_dru_rules(r#"(version 1) (rule "allow" (constraint track_width (min 0.15mm) (opt 0.25mm)))"#);
        assert_eq!(resolve_track_width(&[], &sig_f, "Default", Some(0.20), Some(0.30), &[]), Some(0.30));
        assert_eq!(resolve_track_width(&opt_below_min, &sig_f, "Default", Some(0.20), Some(0.30), &[]), Some(0.30));
        assert_eq!(resolve_track_width(&min_override, &sig_f, "Default", Some(0.20), Some(0.30), &[]), Some(0.25));
        // Microvia board minima (`min_microvia_diameter`, `min_microvia_drill`) pin independently of normal via minima.
        let micro = mk(8, Class::Micro, "SIG", &["F.Cu", "In1.Cu"], 0.2, 0.1, vec![[20.0, 20.0]]);
        assert_eq!(resolve_via_size(&[], &micro, "Default", Some((0.20, 0.10)), (Some(0.25), Some(0.12)), &four_cu, &[]), Some((0.25, 0.12)));

        // Inner-only via min rule distinguishes 2-layer vs 4-layer boards (`pcb_track.cpp:736`).
        let inner_min = parse_dru_rules(r#"(version 1) (rule "inner" (layer inner) (constraint via_diameter (min 0.9mm)))"#);
        assert_eq!(resolve_via_size(&inner_min, &via_p, "Power", Some((0.6, 0.3)), no_min, &two_cu, &[]), Some((0.6, 0.3)));
        assert_eq!(resolve_via_size(&inner_min, &via_p, "Power", Some((0.6, 0.3)), no_min, &four_cu, &[]), Some((0.9, 0.3)));

        // Class opt is seeded inside each per-layer EvalRules call (`drc_engine.cpp:395-410`)
        // before Merge keeps the FIRST opt (`drc_rule.cpp:121-142`):
        // - inner-only opt 0.9 keeps 0.6 on a 4-layer through via (F.Cu contributes class opt 0.6 first),
        //   but applies 0.9 to a buried In1.Cu..In2.Cu via whose first layer is In1.Cu;
        // - B.Cu-only opt 0.9 with F.Cu unconstrained keeps 0.6 on a through via.
        let inner_opt = parse_dru_rules(r#"(version 1) (rule "inner" (layer inner) (constraint via_diameter (opt 0.9mm)))"#);
        assert_eq!(resolve_via_size(&inner_opt, &via_p, "Power", Some((0.6, 0.3)), no_min, &four_cu, &[]), Some((0.6, 0.3)));
        let buried = mk(7, Class::Buried, "GND", &["In1.Cu", "In2.Cu"], 0.6, 0.3, vec![[20.0, 20.0]]);
        assert_eq!(resolve_via_size(&inner_opt, &buried, "Power", Some((0.6, 0.3)), no_min, &four_cu, &[]), Some((0.9, 0.3)));
        let back_opt = parse_dru_rules(r#"(version 1) (rule "back" (layer "B.Cu") (constraint via_diameter (opt 0.9mm)))"#);
        assert_eq!(resolve_via_size(&back_opt, &via_p, "Power", Some((0.6, 0.3)), no_min, &two_cu, &[]), Some((0.6, 0.3)));

        // Per-layer span merge (`drc_rule.cpp:121-142`): largest min, smallest max, FIRST opt.
        // F.Cu opt 0.65, inner min 0.75, B.Cu opt 0.90:
        // - through via & blind_top (F.Cu..In1.Cu) pin F.Cu's 0.65 to inner's min 0.75;
        // - blind_back (In2.Cu..B.Cu) pins In2.Cu's class opt 0.6 to inner's min 0.75 (not B.Cu's 0.90).
        let span_dru = parse_dru_rules(
            r#"(version 1)
(rule "front" (layer "F.Cu") (constraint via_diameter (opt 0.65mm)))
(rule "inner" (layer inner) (constraint via_diameter (min 0.75mm)))
(rule "back"  (layer "B.Cu") (constraint via_diameter (opt 0.90mm)))
"#,
        );
        assert_eq!(resolve_via_size(&span_dru, &via_p, "Power", Some((0.6, 0.3)), no_min, &four_cu, &[]), Some((0.75, 0.3)));
        let blind_top = mk(5, Class::Blind, "GND", &["F.Cu", "In1.Cu"], 0.6, 0.3, vec![[20.0, 20.0]]);
        assert_eq!(resolve_via_size(&span_dru, &blind_top, "Power", Some((0.6, 0.3)), no_min, &four_cu, &[]), Some((0.75, 0.3)));
        let blind_back = mk(6, Class::Blind, "GND", &["In2.Cu", "B.Cu"], 0.6, 0.3, vec![[20.0, 20.0]]);
        assert_eq!(resolve_via_size(&span_dru, &blind_back, "Power", Some((0.6, 0.3)), no_min, &four_cu, &[]), Some((0.75, 0.3)));
    }

    /// On KICAD_TEST_BOARD: F.Cu and B.Cu change places, tracks are deleted, each undone to the
    /// byte. The copies in KICAD_TEST_OUT are for KiCad to read.
    #[test]
    #[ignore = "requires KICAD_TEST_BOARD, KICAD_TEST_OUT and the real Blood library"]
    fn a_whole_board_changes_at_once() {
        let env = |k: &str| PathBuf::from(std::env::var_os(k).unwrap());
        let mut doc = Document::open(&env("KICAD_TEST_BOARD")).unwrap();
        let before = doc.text().unwrap();
        let start = std::time::Instant::now();
        let lines = doc.lines().unwrap();
        let read = start.elapsed();
        let nets: BTreeSet<String> = lines.iter().map(|l| l.net.clone()).filter(|n| !n.is_empty()).collect();
        let sizes = doc.net_sizes(nets).unwrap();
        eprintln!("result: {} items in {read:?}, {} nets in {:?}", lines.len(), sizes.len(), start.elapsed() - read);
        let to: BTreeMap<String, String> = [("F.Cu", "B.Cu"), ("B.Cu", "F.Cu")].map(|(a, b)| (a.into(), b.into())).into();
        doc.apply(&Edit::SwapLayers { to: to.clone() }).unwrap();
        std::fs::write(env("KICAD_TEST_OUT").join("swapped.kicad_pcb"), doc.text().unwrap()).unwrap();
        let tracks = |doc: &mut Document, layer: &str| doc.lines().unwrap().iter().filter(|l| l.class == Class::Track && l.layers == [layer]).count();
        let had = |layer: &str| lines.iter().filter(|l| l.class == Class::Track && l.layers == [layer]).count();
        assert_eq!((tracks(&mut doc, "F.Cu"), tracks(&mut doc, "B.Cu")), (had("B.Cu"), had("F.Cu")));
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == before);
        let ids = lines.iter().filter(|l| l.class == Class::Track || l.class.via()).map(|l| l.id).collect();
        doc.apply(&Edit::Delete { ids }).unwrap();
        assert!(!doc.lines().unwrap().iter().any(|l| l.class == Class::Track || l.class.via()));
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == before);
    }
}
