//! KiCad's Drill Groups dialog (`pcbnew.InteractiveDrawing.showDrillGroups`,
//! `dialog_drill_groups.cpp:42-359`, `drill_symbol_assigner.cpp`, `pcb_io_kicad_sexpr.cpp:808-843`):
//! enumerates all board drill groups (plated/NPTH pads, vias, backdrills/tertiary drills),
//! displays their resolved symbols, sizes, plating, layer spans, operation counts, and site counts,
//! and lets the user toggle `freeze_assignments` and customize per-group mark mode (`Shape`,
//! `Letter`, `Hole size text`), shape index (`0..=63`), letter, and description in `(setup
//! (drill_symbol_profile ...))` in one undoable step.
use super::*;
use crate::editors::sexpr::{self, Sexpr, atom, list, num, quote};
use std::collections::{BTreeMap, BTreeSet, HashSet};

const FREEZE_LABEL: &str = "Freeze assignments";
const MARK_SHAPE: &str = "Shape";
const MARK_LETTER: &str = "Letter";
const MARK_SIZE_TEXT: &str = "Hole size text";

/// Number of curated distinct marker shapes in `drill_markers.cpp`.
const CURATED_SHAPES: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DrillMark {
    Shape(u32),
    Letter(String),
    SizeText,
}

impl DrillMark {
    fn mode_index(&self) -> usize {
        match self {
            Self::Shape(_) => 0,
            Self::Letter(_) => 1,
            Self::SizeText => 2,
        }
    }

    fn shape_index(&self) -> u32 {
        match self {
            Self::Shape(i) => *i,
            _ => 0,
        }
    }

    fn letter(&self) -> &str {
        match self {
            Self::Letter(s) => s.as_str(),
            _ => "",
        }
    }

    fn display(&self, diameter_nm: i64) -> String {
        match self {
            Self::Shape(i) => format!("Shape {}", i + 1),
            Self::Letter(s) => s.clone(),
            Self::SizeText => format!("{:.2}", diameter_nm as f64 / 1e6),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DrillGroupEntry {
    pub symbol_key: String,
    pub diameter_nm: i64,
    pub size_nm: [i64; 2],
    pub is_slot: bool,
    pub plated: bool,
    pub top_layer: String,
    pub bottom_layer: String,
    pub ops: usize,
    pub sites: usize,
    pub mark: DrillMark,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DrillGroupEdit {
    pub mark: DrillMark,
    pub description: String,
}

#[derive(Clone, Debug, Default)]
pub(super) struct DrillGroupsForm {
    pub mark: Option<crate::engine::Mark>,
    pub profile_name: String,
    pub freeze: bool,
    pub groups: Vec<DrillGroupEntry>,
}

#[derive(Clone, Debug)]
struct Hole {
    at_nm: [i64; 2],
    size: [i64; 2],
    slot: bool,
    plated: bool,
    ends: [usize; 2],
    kind: u8,
    function: u8,
    protection: [bool; 8],
    machining: [[i64; 4]; 2],
    top_layer: String,
    bottom_layer: String,
}

impl Hole {
    fn diameter(&self) -> i64 {
        self.size[0].min(self.size[1])
    }
}

struct ProfileSpec {
    name: String,
    by: HashSet<String>,
    policy: String,
    freeze: bool,
    known: BTreeMap<String, DrillMark>,
    descriptions: BTreeMap<String, String>,
}

fn nm(v: f64) -> i64 {
    (v * 1e6).round() as i64
}

fn ordinal(layer: &str) -> usize {
    match layer {
        "F.Cu" => 0,
        "B.Cu" => 31,
        _ => layer
            .strip_prefix("In")
            .and_then(|n| n.strip_suffix(".Cu"))
            .and_then(|n| n.parse().ok())
            .unwrap_or(0),
    }
}

/// KiCad numeric `PCB_LAYER_ID` (`layer_ids.h`: `F_Cu = 0`, `B_Cu = 2`, `In1_Cu = 4`, ...),
/// used by `DRILL_SPAN::operator<` (`drill_span.h:110-127`).
fn pcb_layer_id(layer: &str) -> u32 {
    match layer {
        "F.Cu" => 0,
        "B.Cu" => 2,
        _ => layer
            .strip_prefix("In")
            .and_then(|n| n.strip_suffix(".Cu"))
            .and_then(|n| n.parse::<u32>().ok())
            .map_or(0, |n| 2 + 2 * n),
    }
}

fn physical_span(a: String, b: String) -> (String, String, [usize; 2]) {
    let oa = ordinal(&a);
    let ob = ordinal(&b);
    if oa <= ob {
        (a, b, [oa, ob])
    } else {
        (b, a, [ob, oa])
    }
}

fn yes(n: Option<&Sexpr>) -> bool {
    n.is_some_and(|n| n.arg(0) == "yes")
}

fn told(v: &str) -> Option<bool> {
    match v {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

fn side(n: Option<&Sexpr>, key: &str) -> Option<bool> {
    let n = n?;
    let plain = n
        .items()
        .iter()
        .skip(1)
        .any(|i| i.key().is_empty() && i.text() == key);
    n.get(key)
        .and_then(|v| told(&v.arg(0)))
        .or(plain.then_some(true))
}

impl ProfileSpec {
    fn read(setup: Option<&Sexpr>) -> Self {
        let n = setup.and_then(|s| s.get("drill_symbol_profile"));
        let name = n
            .and_then(|n| n.get("name"))
            .map(|v| v.arg(0))
            .unwrap_or_default();
        let by = match n.and_then(|n| n.get("group_by")) {
            Some(keys) => keys.items().iter().skip(1).map(Sexpr::text).collect(),
            None => ["size", "slot", "plating", "span", "operation", "post_machining"]
                .map(String::from)
                .into(),
        };
        let mut known = BTreeMap::new();
        let mut descriptions = BTreeMap::new();
        for a in n.into_iter().flat_map(|n| n.all("assignment")) {
            let Some(key) = a.get("key").map(|k| k.arg(0)) else {
                continue;
            };
            if let Some(m) = a.get("mark") {
                let mark = match m.arg(0).as_str() {
                    "letter" => Some(DrillMark::Letter(m.arg(1))),
                    "size_text" => Some(DrillMark::SizeText),
                    _ => m.num(1).map(|v| DrillMark::Shape(v.max(0.0) as u32)),
                };
                if let Some(mark) = mark {
                    known.insert(key.clone(), mark);
                }
            }
            if let Some(d) = a.get("descr") {
                descriptions.insert(key, d.arg(0));
            }
        }
        Self {
            name,
            by,
            policy: n
                .and_then(|n| n.get("default_marks"))
                .map_or("shapes_then_letters".into(), |p| p.arg(0)),
            freeze: n
                .and_then(|n| n.get("freeze_assignments"))
                .is_none_or(|f| f.arg(0) == "yes"),
            known,
            descriptions,
        }
    }

    fn key(&self, h: &Hole) -> String {
        let mut key = "v1".to_owned();
        let mut add = |by: &str, text: String| {
            if self.by.contains(by) {
                key += &text;
            }
        };
        add("size", format!("|d{}", h.diameter()));
        add(
            "slot",
            if h.slot {
                format!("|s{}x{}", h.size[0], h.size[1])
            } else {
                "|s-".into()
            },
        );
        add("plating", format!("|p{}", u8::from(h.plated)));
        add("span", format!("|L{}-{}", h.ends[0], h.ends[1]));
        add("operation", format!("|k{}", h.kind));
        add("hole_function", format!("|a{}", h.function));
        add(
            "protection",
            format!(
                "|r{}",
                h.protection.map(|p| if p { "1" } else { "0" }).concat()
            ),
        );
        let side = |m: [i64; 4]| m.map(|v| v.to_string()).join(":");
        add(
            "post_machining",
            format!("|m{}/{}", side(h.machining[0]), side(h.machining[1])),
        );
        key
    }

    fn assign<'a>(&self, holes: impl Iterator<Item = &'a Hole>) -> BTreeMap<String, DrillMark> {
        let groups: BTreeSet<(bool, i64, String)> = holes
            .map(|h| (!h.plated, h.diameter(), self.key(h)))
            .collect();
        let mut out: BTreeMap<String, DrillMark> = BTreeMap::new();
        if self.freeze {
            out.extend(
                groups
                    .iter()
                    .filter_map(|g| Some((g.2.clone(), self.known.get(&g.2)?.clone()))),
            );
        }
        let mut used: Vec<DrillMark> = out.values().cloned().collect();
        for (_, _, key) in groups {
            if out.contains_key(&key) {
                continue;
            }
            let shape = (0..CURATED_SHAPES as u32)
                .map(DrillMark::Shape)
                .find(|m| !used.contains(m));
            let letter = || {
                let name = |i: u8| {
                    if i < 26 {
                        char::from(b'A' + i).to_string()
                    } else {
                        String::new()
                    }
                };
                let two = (0..26)
                    .flat_map(|a| (0..26).map(move |b| (a, b)))
                    .map(|(a, b)| name(a) + &name(b));
                (0..26)
                    .map(name)
                    .chain(two)
                    .map(DrillMark::Letter)
                    .find(|m| !used.contains(m))
                    .unwrap_or_else(|| DrillMark::Letter("?".into()))
            };
            let mark = match self.policy.as_str() {
                "size_text" => DrillMark::SizeText,
                "letters" => letter(),
                "shapes" => shape.unwrap_or(DrillMark::Shape(0)),
                _ => shape.unwrap_or_else(letter),
            };
            used.push(mark.clone());
            out.insert(key, mark);
        }
        out
    }
}

fn holes_of_item(n: &Sexpr, at: [f64; 2], setup: Option<&Sexpr>) -> Vec<Hole> {
    let blank = Hole {
        at_nm: [nm(at[0]), nm(at[1])],
        size: [0; 2],
        slot: false,
        plated: true,
        ends: [0, 31],
        kind: 0,
        function: 1,
        protection: [false; 8],
        machining: [[0; 4]; 2],
        top_layer: "F.Cu".into(),
        bottom_layer: "B.Cu".into(),
    };
    let Some(drill) = n.get("drill") else {
        return vec![];
    };
    if n.key() == "pad" {
        let oval = drill.arg(0) == "oval";
        let first = usize::from(oval);
        let Some(x) = drill.num(first).map(nm).filter(|x| *x > 0) else {
            return vec![];
        };
        let y = drill.num(first + 1).filter(|_| oval).map_or(x, nm);
        let plated = n.arg(1) != "np_thru_hole";
        let function = match n.get("property").map(|p| p.arg(0)).as_deref() {
            _ if !plated => 7,
            Some("pad_prop_castellated") => 5,
            Some("pad_prop_pressfit") => 6,
            _ => 4,
        };
        return vec![Hole {
            size: [x, y],
            slot: oval && x != y,
            plated,
            function,
            ..blank
        }];
    }

    let mut out = vec![];
    let ends = n
        .get("layers")
        .map(|l| [l.arg(0), l.arg(1)])
        .unwrap_or(["F.Cu".into(), "B.Cu".into()]);
    if let Some(d) = drill.num(0).map(nm).filter(|d| *d > 0) {
        let usual = |what: &str, key: &str| -> bool {
            let own = n.get(what);
            if key.is_empty() {
                return own
                    .and_then(|o| told(&o.arg(0)))
                    .unwrap_or_else(|| yes(setup.and_then(|s| s.get(what))));
            }
            side(own, key).or_else(|| match setup?.get(what) {
                None => (what == "tenting").then_some(true),
                all => side(all, key),
            }) == Some(true)
        };
        let mut protection = [
            usual("filling", ""),
            usual("capping", ""),
            false,
            false,
            false,
            false,
            false,
            false,
        ];
        for (i, what) in ["covering", "plugging", "tenting"].into_iter().enumerate() {
            protection[2 + 2 * i] = ends[0] == "F.Cu" && usual(what, "front");
            protection[3 + 2 * i] = ends[1] == "B.Cu" && usual(what, "back");
        }
        let machined = |key: &str| {
            let Some(m) = n.get(key) else {
                return [0; 4];
            };
            let of = |k: &str| m.get(k).and_then(|v| v.num(0));
            let mode = if m.arg(0) == "countersink" { 3 } else { 2 };
            [
                mode,
                of("size").map_or(0, nm),
                of("depth").map_or(0, nm),
                of("angle").map_or(0, |a| (a * 10.).round() as i64),
            ]
        };
        let (top_layer, bottom_layer, ord) = physical_span(ends[0].clone(), ends[1].clone());
        let straight = ord == [0, 31];
        out.push(Hole {
            size: [d; 2],
            ends: ord,
            function: if straight { 1 } else { 2 },
            protection,
            machining: [
                machined("front_post_machining"),
                machined("back_post_machining"),
            ],
            top_layer,
            bottom_layer,
            ..blank.clone()
        });
    }
    for (kind, key) in [(1, "backdrill"), (2, "tertiary_drill")] {
        let Some(back) = n.get(key) else {
            continue;
        };
        let (Some(d), Some(l)) = (
            back.get("size").and_then(|s| s.num(0)).map(nm).filter(|d| *d > 0),
            back.get("layers"),
        ) else {
            continue;
        };
        let (top_layer, bottom_layer, ord) = physical_span(l.arg(0), l.arg(1));
        out.push(Hole {
            size: [d; 2],
            plated: false,
            kind,
            function: 3,
            ends: ord,
            top_layer,
            bottom_layer,
            ..blank.clone()
        });
    }
    out
}

fn holes_of_board(board: &Sexpr, setup: Option<&Sexpr>) -> Vec<Hole> {
    let mut out = Vec::new();
    for node in board.items().iter().skip(1) {
        match node.key() {
            "via" => {
                let at = node.xy("at").unwrap_or_default();
                out.extend(holes_of_item(node, at, setup));
            }
            "footprint" | "module" => {
                let new = node.get("transform");
                let at = new
                    .and_then(|t| t.xy("translate"))
                    .or_else(|| node.xy("at"))
                    .unwrap_or_default();
                let turn = new
                    .and_then(|t| t.get("rotate").and_then(|r| r.num(0)))
                    .or_else(|| node.get("at").and_then(|a| a.num(2)))
                    .unwrap_or(0.0);
                let [wide, high] = new.and_then(|t| t.xy("scale")).unwrap_or([1.0, 1.0]);
                let (s, c) = turn.to_radians().sin_cos();
                for pad in node.all("pad") {
                    let pos = pad.xy("at").map_or(at, |[x, y]| {
                        [
                            at[0] + x * wide * c + y * high * s,
                            at[1] - x * wide * s + y * high * c,
                        ]
                    });
                    out.extend(holes_of_item(pad, pos, setup));
                }
            }
            _ => {}
        }
    }
    out
}

/// Enumerate drill groups and resolved symbols from a parsed `.kicad_pcb` board tree.
pub(super) fn collect_drill_groups(board: &Sexpr) -> (String, bool, Vec<DrillGroupEntry>) {
    let setup = board.get("setup");
    let profile = ProfileSpec::read(setup);
    let mut holes = holes_of_board(board, setup);
    // Match KiCad's deterministic enumeration order (`drill_enumerator.cpp:342-352`,
    // `drill_span.h:110-127`, `drill_chart_model.cpp:134-144`): through-hole F.Cu–B.Cu first,
    // then `DRILL_SPAN::operator<` by KiCad numeric PCB_LAYER_ID (Top, Bottom, backdrill first on
    // tie), and plated before NPTH within each span.
    holes.sort_by_key(|h| {
        let is_through = h.kind == 0 && h.ends == [0, 31];
        let is_backdrill = h.kind != 0;
        (
            !is_through,
            pcb_layer_id(&h.top_layer),
            pcb_layer_id(&h.bottom_layer),
            !is_backdrill,
            !h.plated,
        )
    });
    let assigned = profile.assign(holes.iter());

    struct Acc<'a> {
        hole: &'a Hole,
        ops: usize,
        sites: BTreeSet<[i64; 2]>,
    }
    let mut by: BTreeMap<String, Acc<'_>> = BTreeMap::new();
    for h in &holes {
        let key = profile.key(h);
        let acc = by.entry(key).or_insert(Acc {
            hole: h,
            ops: 0,
            sites: BTreeSet::new(),
        });
        acc.ops += 1;
        acc.sites.insert(h.at_nm);
    }

    let mut groups: Vec<DrillGroupEntry> = by
        .into_iter()
        .map(|(key, acc)| {
            let mark = assigned
                .get(&key)
                .cloned()
                .unwrap_or(DrillMark::Shape(0));
            let description = profile.descriptions.get(&key).cloned().unwrap_or_default();
            DrillGroupEntry {
                symbol_key: key,
                diameter_nm: acc.hole.diameter(),
                size_nm: acc.hole.size,
                is_slot: acc.hole.slot,
                plated: acc.hole.plated,
                top_layer: acc.hole.top_layer.clone(),
                bottom_layer: acc.hole.bottom_layer.clone(),
                ops: acc.ops,
                sites: acc.sites.len(),
                mark,
                description,
            }
        })
        .collect();
    groups.sort_by(|a, b| {
        (!a.plated, a.diameter_nm, a.symbol_key.as_str()).cmp(&(
            !b.plated,
            b.diameter_nm,
            b.symbol_key.as_str(),
        ))
    });

    (profile.name, profile.freeze, groups)
}

pub(super) fn parse_shape_index(raw: &str) -> Result<u32, String> {
    let s = raw.trim();
    let v: u32 = s
        .parse()
        .map_err(|_| format!("Shape index '{s}' must be a whole number from 0 to 63."))?;
    if v > 63 {
        return Err(format!("Shape index '{s}' must be between 0 and 63."));
    }
    Ok(v)
}

fn assignment_sexpr(key: &str, mark: &DrillMark, description: &str) -> Sexpr {
    let mark_args = match mark {
        DrillMark::Shape(i) => vec![atom("shape"), num(*i as f64)],
        DrillMark::Letter(l) => vec![atom("letter"), quote(l)],
        DrillMark::SizeText => vec![atom("size_text")],
    };
    let mut children = vec![list("key", [quote(key)]), list("mark", mark_args)];
    if !description.is_empty() {
        children.push(list("descr", [quote(description)]));
    }
    list("assignment", children)
}

/// Apply drill group edits to `(setup ...)`. Returns `Ok(None)` when nothing changed
/// (unedited resolved symbols are never written back as explicit assignments).
pub(super) fn plan_drill_groups_setup(
    setup: &Sexpr,
    was_freeze: bool,
    new_freeze: bool,
    entries: &[DrillGroupEntry],
    edits: &[DrillGroupEdit],
) -> Result<Option<Sexpr>, String> {
    if entries.len() != edits.len() {
        return Err("Drill group list mismatch.".into());
    }
    let mut changed_assignments: BTreeMap<String, (&DrillMark, &str)> = BTreeMap::new();
    for (entry, edit) in entries.iter().zip(edits) {
        if edit.mark != entry.mark || edit.description != entry.description {
            changed_assignments.insert(
                entry.symbol_key.clone(),
                (&edit.mark, edit.description.as_str()),
            );
        }
    }
    if was_freeze == new_freeze && changed_assignments.is_empty() {
        return Ok(None);
    }

    let mut next_setup = setup.clone();
    let had_profile = next_setup.get("drill_symbol_profile").is_some();
    let mut profile = next_setup
        .get("drill_symbol_profile")
        .cloned()
        .unwrap_or_else(|| {
            let by = ["size", "slot", "plating", "span", "operation", "post_machining"].map(atom);
            list(
                "drill_symbol_profile",
                [
                    list("group_by", by),
                    list("default_marks", [atom("shapes_then_letters")]),
                    list("size", [num(1.5)]),
                    list("width", [num(0.15)]),
                    list(
                        "freeze_assignments",
                        [atom(if new_freeze { "yes" } else { "no" })],
                    ),
                ],
            )
        });

    let freeze_node = list(
        "freeze_assignments",
        [atom(if new_freeze { "yes" } else { "no" })],
    );
    if profile.get("freeze_assignments").is_some() {
        profile.set(freeze_node);
    } else {
        let insert_at = profile
            .items()
            .iter()
            .position(|c| c.key() == "assignment")
            .unwrap_or(profile.items().len());
        profile.items_mut().insert(insert_at, freeze_node);
    }

    // Preserve all existing unrelated assignments; update or insert only changed keys.
    for (key, (mark, descr)) in &changed_assignments {
        let node = assignment_sexpr(key, mark, descr);
        if let Some(pos) = profile
            .items()
            .iter()
            .position(|c| c.key() == "assignment" && c.get("key").is_some_and(|k| k.arg(0) == *key))
        {
            profile.items_mut()[pos] = node;
        } else {
            profile.items_mut().push(node);
        }
    }

    if had_profile {
        next_setup.set(profile);
    } else {
        let items = next_setup.items_mut();
        let at = items
            .iter()
            .position(|c| c.key() == "pcbplotparams")
            .unwrap_or(items.len());
        items.insert(at, profile);
    }
    Ok(Some(next_setup))
}

impl Form {
    pub(super) fn lay_out_drill_groups(&mut self, data: DrillGroupsForm) {
        let freeze_label = if data.profile_name.is_empty() {
            FREEZE_LABEL.to_owned()
        } else {
            format!("{FREEZE_LABEL} (Profile: {})", data.profile_name)
        };
        self.tick(freeze_label, data.freeze);
        for (i, g) in data.groups.iter().enumerate() {
            let size = if g.is_slot {
                format!(
                    "{:.3} x {:.3} mm",
                    g.size_nm[0] as f64 / 1e6,
                    g.size_nm[1] as f64 / 1e6
                )
            } else {
                format!("{:.3} mm", g.diameter_nm as f64 / 1e6)
            };
            let plated = if g.plated { "Plated" } else { "NPTH" };
            let sym = g.mark.display(g.diameter_nm);
            self.head(&format!(
                "{}. {} | {} | {} | {} / {} | {} ops, {} sites",
                i + 1,
                sym,
                size,
                plated,
                g.top_layer,
                g.bottom_layer,
                g.ops,
                g.sites
            ));
            self.fields.push(Field::new(
                format!("{}. Mark", i + 1),
                Value::One(
                    vec![
                        MARK_SHAPE.into(),
                        MARK_LETTER.into(),
                        MARK_SIZE_TEXT.into(),
                    ],
                    g.mark.mode_index(),
                ),
            ));
            self.text(
                &format!("{}. Shape (0-63)", i + 1),
                g.mark.shape_index().to_string(),
            );
            self.text(&format!("{}. Letter", i + 1), g.mark.letter().to_owned());
            self.text(&format!("{}. Description", i + 1), g.description.clone());
        }
        self.drill_groups = data;
        self.active = if self.fields.len() > 2 { 2 } else { 0 };
    }

    pub(super) fn drill_groups_freeze(&self) -> bool {
        matches!(self.fields.first().map(|f| &f.value), Some(Value::Tick(true)))
    }

    fn parsed_drill_group_edits(&self) -> Result<Vec<DrillGroupEdit>, String> {
        let mut out = Vec::with_capacity(self.drill_groups.groups.len());
        for (i, _) in self.drill_groups.groups.iter().enumerate() {
            let base = 1 + i * 5;
            let mode = match self.fields.get(base + 1).map(|f| &f.value) {
                Some(Value::One(all, idx)) => all.get(*idx).map(String::as_str).unwrap_or(MARK_SHAPE),
                _ => return Err(format!("Drill group {} mark field missing.", i + 1)),
            };
            let shape_raw = match self.fields.get(base + 2).map(|f| &f.value) {
                Some(Value::Text(tb)) => tb.text.as_str(),
                _ => return Err(format!("Drill group {} shape field missing.", i + 1)),
            };
            let letter = match self.fields.get(base + 3).map(|f| &f.value) {
                Some(Value::Text(tb)) => tb.text.clone(),
                _ => return Err(format!("Drill group {} letter field missing.", i + 1)),
            };
            let description = match self.fields.get(base + 4).map(|f| &f.value) {
                Some(Value::Text(tb)) => tb.text.clone(),
                _ => return Err(format!("Drill group {} description field missing.", i + 1)),
            };
            let mark = match mode {
                MARK_LETTER => DrillMark::Letter(letter),
                MARK_SIZE_TEXT => DrillMark::SizeText,
                _ => DrillMark::Shape(
                    parse_shape_index(shape_raw)
                        .map_err(|e| format!("Drill group {}: {e}", i + 1))?,
                ),
            };
            out.push(DrillGroupEdit { mark, description });
        }
        Ok(out)
    }

    pub(super) fn drill_groups_said(&self) -> Result<String, String> {
        let edits = self.parsed_drill_group_edits()?;
        let freeze_changed = self.drill_groups_freeze() != self.drill_groups.freeze;
        let modified = self
            .drill_groups
            .groups
            .iter()
            .zip(&edits)
            .filter(|(g, e)| e.mark != g.mark || e.description != g.description)
            .count();
        if !freeze_changed && modified == 0 {
            return Ok("No drill group changes".into());
        }
        let mut parts = Vec::new();
        if freeze_changed {
            parts.push(if self.drill_groups_freeze() {
                "freeze assignments".to_owned()
            } else {
                "unfreeze assignments".to_owned()
            });
        }
        if modified > 0 {
            parts.push(format!(
                "update {modified} drill group{}",
                if modified == 1 { "" } else { "s" }
            ));
        }
        Ok(format!("Will {}", parts.join(" and ")))
    }
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn open_drill_groups(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Drill Groups is only available on boards.".into());
        }
        let sheet = self.board()?.0;
        let text = sheet.doc.text()?;
        let tree = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let (profile_name, freeze, groups) = collect_drill_groups(&tree);
        if groups.is_empty() {
            return Err("This board has no drill holes.".into());
        }
        let mark = Some(sheet.doc.mark());
        let doc_path = sheet.doc.path().to_owned();
        let revision = sheet.doc.revision();

        let mut form = Form::new(Kind::DrillGroups, doc_path, revision);
        form.lay_out_drill_groups(DrillGroupsForm {
            mark,
            profile_name,
            freeze,
            groups,
        });
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_drill_groups(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else {
            return Ok(());
        };
        let edits = form.parsed_drill_group_edits()?;
        let data = form.drill_groups.clone();
        let path = form.path.clone();
        let new_freeze = form.drill_groups_freeze();

        let _turn = crate::engine::person_turn();
        let sheet = self.board()?.0;
        if sheet.doc.path() != path {
            return Err("Another board is open now. Close this and open it again.".into());
        }
        if data.mark.is_some_and(|m| sheet.doc.mark() != m) {
            return Err(
                "The board changed while Drill Groups was open. Close and reopen it.".into(),
            );
        }
        let setup = sheet.doc.section("setup")?;
        let Some(next_setup) =
            plan_drill_groups_setup(&setup, data.freeze, new_freeze, &data.groups, &edits)?
        else {
            self.message = Some("No drill group changes".into());
            return Ok(());
        };
        sheet.doc.put_sections("Drill Groups", &[next_setup])?;
        sheet.refresh()?;
        self.message = Some("Updated drill groups".into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn collects_groups_with_resolved_marks_and_sites_and_skips_noop_write() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (setup (pcbplotparams (layerselection 0x00010_80000001)))
                (via (at 10 10) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu"))
                (via (at 20 10) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu"))
                (footprint "Demo:FP" (layer "F.Cu") (at 30 10 90)
                    (pad "1" thru_hole circle (at 0 0) (size 1.5 1.5) (drill 0.8) (layers "*.Cu"))
                    (pad "2" np_thru_hole oval (at 5 0) (size 1.0 2.0) (drill oval 0.5 1.2) (layers "*.Cu"))))"#,
        )
        .unwrap();

        let (name, freeze, groups) = collect_drill_groups(&board);
        assert!(name.is_empty());
        assert!(freeze);
        assert_eq!(groups.len(), 3);
        // Plated smaller first: 0.3 mm via (2 ops, 2 sites), 0.8 mm pad, then NPTH slot 0.5x1.2.
        assert_eq!(groups[0].diameter_nm, 300_000);
        assert_eq!(groups[0].ops, 2);
        assert_eq!(groups[0].sites, 2);
        assert_eq!(groups[0].mark, DrillMark::Shape(0));
        assert_eq!(groups[1].diameter_nm, 800_000);
        assert_eq!(groups[1].mark, DrillMark::Shape(1));
        assert!(!groups[2].plated);
        assert!(groups[2].is_slot);
        assert_eq!(groups[2].mark, DrillMark::Shape(2));

        // Unedited Apply produces None (no-op, no undo step, no explicit assignments written).
        let setup = board.get("setup").unwrap();
        let noop_edits: Vec<DrillGroupEdit> = groups
            .iter()
            .map(|g| DrillGroupEdit {
                mark: g.mark.clone(),
                description: g.description.clone(),
            })
            .collect();
        assert!(plan_drill_groups_setup(setup, freeze, freeze, &groups, &noop_edits)
            .unwrap()
            .is_none());

        // Editing only group 0 writes only group 0's assignment (leaving 1 & 2 unassigned)
        // and inserts drill_symbol_profile before pcbplotparams.
        let mut edits = noop_edits;
        edits[0] = DrillGroupEdit {
            mark: DrillMark::Letter("V1".into()),
            description: "Signal via".into(),
        };
        let next = plan_drill_groups_setup(setup, freeze, false, &groups, &edits)
            .unwrap()
            .expect("should produce updated setup");
        let prof_idx = next
            .items()
            .iter()
            .position(|c| c.key() == "drill_symbol_profile")
            .unwrap();
        let plot_idx = next
            .items()
            .iter()
            .position(|c| c.key() == "pcbplotparams")
            .unwrap();
        assert!(prof_idx < plot_idx);
        let prof = next.get("drill_symbol_profile").unwrap();
        assert_eq!(prof.get("freeze_assignments").unwrap().arg(0), "no");
        let assigns: Vec<&Sexpr> = prof.all("assignment").collect();
        assert_eq!(assigns.len(), 1);
        assert_eq!(assigns[0].get("key").unwrap().arg(0), groups[0].symbol_key);
        assert_eq!(assigns[0].get("mark").unwrap().arg(0), "letter");
        assert_eq!(assigns[0].get("mark").unwrap().arg(1), "V1");
        assert_eq!(assigns[0].get("descr").unwrap().arg(0), "Signal via");
    }

    #[test]
    fn preserves_unrelated_assignments_and_validates_shape_index() {
        let setup = sexpr::parse(
            r#"(setup
                (drill_symbol_profile
                    (name "FabA")
                    (group_by size plating)
                    (default_marks letters)
                    (size 1.5)
                    (width 0.15)
                    (freeze_assignments yes)
                    (assignment (key "v1|d999000|p1") (mark shape 5) (descr "Keep me"))))"#,
        )
        .unwrap();
        let board = sexpr::parse(
            r#"(kicad_pcb
                (setup
                    (drill_symbol_profile
                        (name "FabA")
                        (group_by size plating)
                        (default_marks letters)
                        (size 1.5)
                        (width 0.15)
                        (freeze_assignments yes)
                        (assignment (key "v1|d999000|p1") (mark shape 5) (descr "Keep me"))))
                (via (at 0 0) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu")))"#,
        )
        .unwrap();
        let (name, freeze, groups) = collect_drill_groups(&board);
        assert_eq!(name, "FabA");
        assert!(freeze);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].mark, DrillMark::Letter("A".into()));

        let edits = vec![DrillGroupEdit {
            mark: DrillMark::SizeText,
            description: String::new(),
        }];
        let next = plan_drill_groups_setup(&setup, true, true, &groups, &edits)
            .unwrap()
            .unwrap();
        let prof = next.get("drill_symbol_profile").unwrap();
        assert_eq!(prof.get("name").unwrap().arg(0), "FabA");
        let assigns: Vec<&Sexpr> = prof.all("assignment").collect();
        assert_eq!(assigns.len(), 2);
        assert!(assigns
            .iter()
            .any(|a| a.get("key").unwrap().arg(0) == "v1|d999000|p1"));
        let updated = assigns
            .iter()
            .find(|a| a.get("key").unwrap().arg(0) == groups[0].symbol_key)
            .unwrap();
        assert_eq!(updated.get("mark").unwrap().arg(0), "size_text");
        assert!(updated.get("descr").is_none());

        assert_eq!(parse_shape_index("0").unwrap(), 0);
        assert_eq!(parse_shape_index("63").unwrap(), 63);
        assert!(parse_shape_index("64").is_err());
        assert!(parse_shape_index("-1").is_err());
        assert!(parse_shape_index("abc").is_err());
    }

    #[test]
    fn stacked_vias_count_unique_sites_and_freeze_toggle_retains_stored_assignments() {
        // (group_by size): 3 operations of 0.30 mm at 2 distinct XYs (two stacked vias with
        // different spans at (10,10), one at (20,10)) -> 1 row, Ops 3, Sites 2, first span.
        let stacked = sexpr::parse(
            r#"(kicad_pcb
                (setup (drill_symbol_profile (group_by size) (default_marks letters) (freeze_assignments yes)))
                (via (at 10 10) (size 0.5) (drill 0.3) (layers "F.Cu" "In1.Cu"))
                (via (at 10 10) (size 0.5) (drill 0.3) (layers "In1.Cu" "B.Cu"))
                (via (at 20 10) (size 0.5) (drill 0.3) (layers "F.Cu" "B.Cu")))"#,
        )
        .unwrap();
        let (_, _, sgroups) = collect_drill_groups(&stacked);
        assert_eq!(sgroups.len(), 1);
        assert_eq!(sgroups[0].ops, 3);
        assert_eq!(sgroups[0].sites, 2);
        // Through-hole F.Cu–B.Cu is always enumerated first regardless of file order.
        assert_eq!(sgroups[0].top_layer, "F.Cu");
        assert_eq!(sgroups[0].bottom_layer, "B.Cu");

        // Reversing blind vs through file order produces the exact same representative span.
        let blind_first = sexpr::parse(
            r#"(kicad_pcb
                (setup (drill_symbol_profile (group_by size) (default_marks letters) (freeze_assignments yes)))
                (via (at 1 1) (size 0.5) (drill 0.3) (layers "F.Cu" "In1.Cu"))
                (via (at 2 2) (size 0.5) (drill 0.3) (layers "F.Cu" "B.Cu")))"#,
        )
        .unwrap();
        let through_first = sexpr::parse(
            r#"(kicad_pcb
                (setup (drill_symbol_profile (group_by size) (default_marks letters) (freeze_assignments yes)))
                (via (at 2 2) (size 0.5) (drill 0.3) (layers "F.Cu" "B.Cu"))
                (via (at 1 1) (size 0.5) (drill 0.3) (layers "F.Cu" "In1.Cu")))"#,
        )
        .unwrap();
        let (_, _, g1) = collect_drill_groups(&blind_first);
        let (_, _, g2) = collect_drill_groups(&through_first);
        assert_eq!(g1, g2);
        assert_eq!(g1[0].top_layer, "F.Cu");
        assert_eq!(g1[0].bottom_layer, "B.Cu");
        assert_eq!(g1[0].ops, 2);
        assert_eq!(g1[0].sites, 2);

        // KiCad numeric PCB_LAYER_ID ordering (B.Cu=2 < In2.Cu=6) and physical Top/Bottom
        // display on backdrills (`drill_span.h:110-127`, `drill_enumerator.cpp:69-70`).
        let in1_in2_vs_in1_b = sexpr::parse(
            r#"(kicad_pcb
                (setup (drill_symbol_profile (group_by size)))
                (via (at 1 1) (size 0.5) (drill 0.3) (layers "In1.Cu" "In2.Cu"))
                (via (at 2 2) (size 0.5) (drill 0.3) (layers "In1.Cu" "B.Cu")))"#,
        )
        .unwrap();
        let (_, _, ga) = collect_drill_groups(&in1_in2_vs_in1_b);
        assert_eq!(ga[0].top_layer, "In1.Cu");
        assert_eq!(ga[0].bottom_layer, "B.Cu");

        let in1_in2_vs_backdrill = sexpr::parse(
            r#"(kicad_pcb
                (setup (drill_symbol_profile (group_by size)))
                (via (at 1 1) (size 0.5) (drill 0.3) (layers "In1.Cu" "In2.Cu"))
                (via (at 2 2) (size 0.5) (drill 0.2) (layers "F.Cu" "B.Cu")
                    (backdrill (size 0.3) (layers "F.Cu" "In1.Cu"))))"#,
        )
        .unwrap();
        let (_, _, gb) = collect_drill_groups(&in1_in2_vs_backdrill);
        let g30 = gb.iter().find(|g| g.diameter_nm == 300_000).unwrap();
        assert_eq!(g30.top_layer, "F.Cu");
        assert_eq!(g30.bottom_layer, "In1.Cu");

        let reversed_backdrill = sexpr::parse(
            r#"(kicad_pcb
                (setup (drill_symbol_profile (group_by size)))
                (via (at 2 2) (size 0.5) (drill 0.2) (layers "F.Cu" "B.Cu")
                    (backdrill (size 0.3) (layers "B.Cu" "In2.Cu"))))"#,
        )
        .unwrap();
        let (_, _, gc) = collect_drill_groups(&reversed_backdrill);
        let g30c = gc.iter().find(|g| g.diameter_nm == 300_000).unwrap();
        assert_eq!(g30c.top_layer, "In2.Cu");
        assert_eq!(g30c.bottom_layer, "B.Cu");

        // default_marks letters, freeze yes, A reserved on largest live group (0.8),
        // B reserved on absent group (2.0). Smaller live groups (0.3, 0.5) get B and C.
        let board_str = r#"(kicad_pcb
            (setup
                (drill_symbol_profile
                    (group_by size)
                    (default_marks letters)
                    (size 1.5)
                    (width 0.15)
                    (freeze_assignments yes)
                    (assignment (key "v1|d800000") (mark letter "A") (descr "Large"))
                    (assignment (key "v1|d2000000") (mark letter "B") (descr "Absent"))))
            (via (at 0 0) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu"))
            (via (at 5 0) (size 0.8) (drill 0.5) (layers "F.Cu" "B.Cu"))
            (via (at 10 0) (size 1.2) (drill 0.8) (layers "F.Cu" "B.Cu")))"#;
        let board = sexpr::parse(board_str).unwrap();
        let (_, freeze, groups) = collect_drill_groups(&board);
        assert!(freeze);
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].mark, DrillMark::Letter("B".into()));
        assert_eq!(groups[1].mark, DrillMark::Letter("C".into()));
        assert_eq!(groups[2].mark, DrillMark::Letter("A".into()));
        assert_eq!(groups[2].description, "Large");

        // Toggle freeze off alone: retains both stored assignments and descriptions,
        // and reassigns A/B/C in sorted order; re-enabling freeze restores B/C/A.
        let edits: Vec<DrillGroupEdit> = groups
            .iter()
            .map(|g| DrillGroupEdit {
                mark: g.mark.clone(),
                description: g.description.clone(),
            })
            .collect();
        let setup = board.get("setup").unwrap();
        let unfrozen_setup = plan_drill_groups_setup(setup, true, false, &groups, &edits)
            .unwrap()
            .expect("freeze toggle should update setup");
        let mut unfrozen_board = board.clone();
        unfrozen_board.set(unfrozen_setup.clone());
        let (_, freeze2, groups2) = collect_drill_groups(&unfrozen_board);
        assert!(!freeze2);
        assert_eq!(groups2[0].mark, DrillMark::Letter("A".into()));
        assert_eq!(groups2[1].mark, DrillMark::Letter("B".into()));
        assert_eq!(groups2[2].mark, DrillMark::Letter("C".into()));
        assert_eq!(groups2[2].description, "Large");

        // Both stored assignments survived in setup.
        let assigns: Vec<&Sexpr> = unfrozen_setup
            .get("drill_symbol_profile")
            .unwrap()
            .all("assignment")
            .collect();
        assert_eq!(assigns.len(), 2);

        // Freezing again restores B/C/A.
        let edits2: Vec<DrillGroupEdit> = groups2
            .iter()
            .map(|g| DrillGroupEdit {
                mark: g.mark.clone(),
                description: g.description.clone(),
            })
            .collect();
        let refrozen_setup =
            plan_drill_groups_setup(&unfrozen_setup, false, true, &groups2, &edits2)
                .unwrap()
                .unwrap();
        let mut refrozen_board = board.clone();
        refrozen_board.set(refrozen_setup);
        let (_, freeze3, groups3) = collect_drill_groups(&refrozen_board);
        assert!(freeze3);
        assert_eq!(groups3[0].mark, DrillMark::Letter("B".into()));
        assert_eq!(groups3[1].mark, DrillMark::Letter("C".into()));
        assert_eq!(groups3[2].mark, DrillMark::Letter("A".into()));
    }
}
