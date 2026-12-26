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
    /// The two that a via joins, or those of a zone. A through via has copper on all.
    pub layers: Vec<String>,
    /// The width of a track, or the size of a via.
    pub size: f64,
    pub drill: f64,
    pub locked: bool,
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
        let size = if class == Class::Track { size("width") } else { size("size") };
        let drill = if class.via() { n.get("drill").and_then(|s| s.num(0)).unwrap_or(0.) } else { 0. };
        Self { id, class, net, layers, size, drill, locked: n.flag("locked") }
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
    // Wrap in a synthetic root list so sexpr::parse handles multiple top-level forms (`(version 1)` + `(rule ...)`).
    let wrapped = format!("(dru\n{text}\n)");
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
    let bytes = expr.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'(' => {
                out.push(DruTok::LParen);
                i += 1;
            }
            b')' => {
                out.push(DruTok::RParen);
                i += 1;
            }
            b'|' if bytes.get(i + 1) == Some(&b'|') => {
                out.push(DruTok::Or);
                i += 2;
            }
            b'&' if bytes.get(i + 1) == Some(&b'&') => {
                out.push(DruTok::And);
                i += 2;
            }
            b'=' if bytes.get(i + 1) == Some(&b'=') => {
                out.push(DruTok::Eq);
                i += 2;
            }
            b'!' if bytes.get(i + 1) == Some(&b'=') => {
                out.push(DruTok::Ne);
                i += 2;
            }
            b'!' => {
                out.push(DruTok::Not);
                i += 1;
            }
            b'\'' | b'"' => {
                let quote = bytes[i];
                i += 1;
                let mut s = String::new();
                while i < bytes.len() && bytes[i] != quote {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 1;
                    }
                    s.push(bytes[i] as char);
                    i += 1;
                }
                if i >= bytes.len() {
                    return None;
                }
                i += 1;
                out.push(DruTok::Str(s));
            }
            c if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.') => {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.'))
                {
                    i += 1;
                }
                out.push(DruTok::Ident(expr[start..i].to_owned()));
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
            "A.NetClass" => glob_match(&rhs, self.net_class),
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
) -> bool {
    let Some(toks) = tokenize_dru_expr(expr) else {
        return false;
    };
    let mut ev = DruEval { toks: &toks, pos: 0, line, net_class, active_layer };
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
            if !eval_dru_condition(cond, line, net_class, active_layer) {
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
    pub(super) fn net_sizes(&mut self, path: &Path, nets: BTreeSet<String>) -> R<HashMap<String, NetSizes>> {
        let project = path.with_extension("kicad_pro");
        let Ok(text) = std::fs::read(&project) else { return Ok(HashMap::new()) };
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
            out.insert(net, NetSizes { width: size("track_width_nm"), via, micro: micro(&class), class });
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
(rule "Low priority power"
  (priority 1)
  (condition "A.NetClass == 'Power'")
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
(rule "Unsupported area rule"
  (priority 99)
  (condition "A.insideArea('BGA')")
  (constraint track_width (opt 0.1mm)))
"#;
        let rules = parse_dru_rules(dru);
        assert_eq!(rules.len(), 5);
        let two_cu: Vec<String> = ["F.Cu", "B.Cu"].map(String::from).into();
        let four_cu: Vec<String> = ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"].map(String::from).into();
        let gnd_f = Line { id: 1, class: Class::Track, net: "GND".into(), layers: vec!["F.Cu".into()], size: 0.25, drill: 0.0, locked: false };
        let gnd_b = Line { id: 2, class: Class::Track, net: "GND".into(), layers: vec!["B.Cu".into()], size: 0.25, drill: 0.0, locked: false };
        let sig_f = Line { id: 3, class: Class::Track, net: "SIG".into(), layers: vec!["F.Cu".into()], size: 0.25, drill: 0.0, locked: false };
        let via_p = Line { id: 4, class: Class::Through, net: "GND".into(), layers: vec!["F.Cu".into(), "B.Cu".into()], size: 0.6, drill: 0.3, locked: false };
        let no_min = (None, None);
        // High-priority F.Cu GND pins opt=1.2mm to max=1.0mm; unsupported insideArea rule is ignored.
        assert_eq!(resolve_track_width(&rules, &gnd_f, "Power", Some(0.25), None), Some(1.0));
        // B.Cu GND falls through to priority-1 Power rule (opt=0.5mm).
        assert_eq!(resolve_track_width(&rules, &gnd_b, "Power", Some(0.25), None), Some(0.5));
        // Default net with no matching rule falls back to netclass width (0.25mm).
        assert_eq!(resolve_track_width(&rules, &sig_f, "Default", Some(0.25), None), Some(0.25));
        // Power via gets 30mil (0.762mm) diameter and 0.35mm drill.
        let (vd, vh) = resolve_via_size(&rules, &via_p, "Power", Some((0.6, 0.3)), no_min, &two_cu).unwrap();
        assert!((vd - 0.762).abs() < 1e-6 && (vh - 0.35).abs() < 1e-6);

        // Partial rules seed the netclass opt (`drc_engine.cpp:333-336,1128-1149`):
        // (max 0.30mm) caps class 0.50 -> 0.30; (min 0.20mm) keeps class 0.50 -> 0.50.
        let max_only = parse_dru_rules(r#"(version 1) (rule "cap" (constraint track_width (max 0.30mm)))"#);
        let min_only = parse_dru_rules(r#"(version 1) (rule "floor" (constraint track_width (min 0.20mm)))"#);
        assert_eq!(resolve_track_width(&max_only, &sig_f, "Default", Some(0.50), None), Some(0.30));
        assert_eq!(resolve_track_width(&min_only, &sig_f, "Default", Some(0.50), None), Some(0.50));

        // Board minima (`drc_engine.cpp:334-335,408-409,426-427`):
        // class 0.20 mm with board min 0.30 mm pins to 0.30 mm, even with an opt-only 0.25 mm DRU;
        // an explicit DRU min overrides the seeded board min.
        let opt_below_min = parse_dru_rules(r#"(version 1) (rule "narrow" (constraint track_width (opt 0.25mm)))"#);
        let min_override = parse_dru_rules(r#"(version 1) (rule "allow" (constraint track_width (min 0.15mm) (opt 0.25mm)))"#);
        assert_eq!(resolve_track_width(&[], &sig_f, "Default", Some(0.20), Some(0.30)), Some(0.30));
        assert_eq!(resolve_track_width(&opt_below_min, &sig_f, "Default", Some(0.20), Some(0.30)), Some(0.30));
        assert_eq!(resolve_track_width(&min_override, &sig_f, "Default", Some(0.20), Some(0.30)), Some(0.25));
        // Microvia board minima (`min_microvia_diameter`, `min_microvia_drill`) pin independently of normal via minima.
        let micro = Line { id: 8, class: Class::Micro, net: "SIG".into(), layers: vec!["F.Cu".into(), "In1.Cu".into()], size: 0.2, drill: 0.1, locked: false };
        assert_eq!(resolve_via_size(&[], &micro, "Default", Some((0.20, 0.10)), (Some(0.25), Some(0.12)), &four_cu), Some((0.25, 0.12)));

        // Inner-only via min rule distinguishes 2-layer vs 4-layer boards (`pcb_track.cpp:736`).
        let inner_min = parse_dru_rules(r#"(version 1) (rule "inner" (layer inner) (constraint via_diameter (min 0.9mm)))"#);
        assert_eq!(resolve_via_size(&inner_min, &via_p, "Power", Some((0.6, 0.3)), no_min, &two_cu), Some((0.6, 0.3)));
        assert_eq!(resolve_via_size(&inner_min, &via_p, "Power", Some((0.6, 0.3)), no_min, &four_cu), Some((0.9, 0.3)));

        // Class opt is seeded inside each per-layer EvalRules call (`drc_engine.cpp:395-410`)
        // before Merge keeps the FIRST opt (`drc_rule.cpp:121-142`):
        // - inner-only opt 0.9 keeps 0.6 on a 4-layer through via (F.Cu contributes class opt 0.6 first),
        //   but applies 0.9 to a buried In1.Cu..In2.Cu via whose first layer is In1.Cu;
        // - B.Cu-only opt 0.9 with F.Cu unconstrained keeps 0.6 on a through via.
        let inner_opt = parse_dru_rules(r#"(version 1) (rule "inner" (layer inner) (constraint via_diameter (opt 0.9mm)))"#);
        assert_eq!(resolve_via_size(&inner_opt, &via_p, "Power", Some((0.6, 0.3)), no_min, &four_cu), Some((0.6, 0.3)));
        let buried = Line { id: 7, class: Class::Buried, net: "GND".into(), layers: vec!["In1.Cu".into(), "In2.Cu".into()], size: 0.6, drill: 0.3, locked: false };
        assert_eq!(resolve_via_size(&inner_opt, &buried, "Power", Some((0.6, 0.3)), no_min, &four_cu), Some((0.9, 0.3)));
        let back_opt = parse_dru_rules(r#"(version 1) (rule "back" (layer "B.Cu") (constraint via_diameter (opt 0.9mm)))"#);
        assert_eq!(resolve_via_size(&back_opt, &via_p, "Power", Some((0.6, 0.3)), no_min, &two_cu), Some((0.6, 0.3)));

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
        assert_eq!(resolve_via_size(&span_dru, &via_p, "Power", Some((0.6, 0.3)), no_min, &four_cu), Some((0.75, 0.3)));
        let blind_top = Line { id: 5, class: Class::Blind, net: "GND".into(), layers: vec!["F.Cu".into(), "In1.Cu".into()], size: 0.6, drill: 0.3, locked: false };
        assert_eq!(resolve_via_size(&span_dru, &blind_top, "Power", Some((0.6, 0.3)), no_min, &four_cu), Some((0.75, 0.3)));
        let blind_back = Line { id: 6, class: Class::Blind, net: "GND".into(), layers: vec!["In2.Cu".into(), "B.Cu".into()], size: 0.6, drill: 0.3, locked: false };
        assert_eq!(resolve_via_size(&span_dru, &blind_back, "Power", Some((0.6, 0.3)), no_min, &four_cu), Some((0.75, 0.3)));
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
