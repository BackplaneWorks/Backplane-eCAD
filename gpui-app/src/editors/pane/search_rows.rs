//! What the Search panel lists: KiCad's tabs and columns (`search_handlers.cpp` of both editors), and which rows a
//! query is for (`EDA_COMBINED_MATCHER`).
use super::find::Place;
use super::schematic_hierarchy::HierarchyTree;
use super::symbol_fields;
use crate::editors::sexpr::Sexpr;
use crate::engine::{LengthUnit, NetRow, evaluate_text, expand_text, net_shown, of_project, part_field};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Tab {
    Footprints,
    Zones,
    Nets,
    Ratsnest,
    Text,
    Groups,
    Drills,
    Symbols,
    Power,
    SheetText,
    Labels,
    SheetGroups,
}
use Tab::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Side {
    Left,
    Middle,
    Right,
}
use Side::*;

impl Tab {
    pub(super) const BOARD: [Self; 7] = [Footprints, Zones, Nets, Ratsnest, Text, Groups, Drills];
    pub(super) const SHEET: [Self; 5] = [Symbols, Power, SheetText, Labels, SheetGroups];
    pub(super) fn label(self) -> &'static str {
        match self {
            Footprints => "Footprints",
            Zones => "Zones",
            Nets => "Nets",
            Ratsnest => "Ratsnest",
            Text | SheetText => "Text",
            Groups | SheetGroups => "Groups",
            Drills => "Drills",
            Symbols => "Symbols",
            Power => "Power",
            Labels => "Labels",
        }
    }
    /// Heading, share of the width and where the text stands.
    pub(super) fn columns(self) -> &'static [(&'static str, f32, Side)] {
        match self {
            Footprints => &[("Reference", 2., Left), ("Value", 6., Left), ("Layer", 2., Middle), ("X", 3., Middle), ("Y", 3., Middle), ("Library Link", 8., Left), ("Library Description", 10., Left)],
            Zones => &[("Name", 6., Left), ("Net", 6., Left), ("Layer", 3., Middle), ("Priority", 2., Middle), ("X", 3., Middle), ("Y", 3., Middle), ("Area", 3., Right)],
            Nets | Ratsnest => &[("Name", 6., Left), ("Class", 6., Left)],
            Text => &[("Type", 2., Left), ("Text", 12., Left), ("Layer", 3., Middle), ("X", 3., Middle), ("Y", 3., Middle)],
            Groups => &[("Type", 2., Left), ("Name", 6., Left), ("X", 3., Middle), ("Y", 3., Middle)],
            Drills => &[("Count", 2., Right), ("Shape", 3., Left), ("X Size", 3., Middle), ("Y Size", 3., Middle), ("Plated", 2., Middle), ("Via/Pad", 2., Middle), ("Start Layer", 4., Middle), ("Stop Layer", 4., Middle)],
            Symbols => &[
                ("Reference", 2., Left), ("Value", 6., Left), ("Footprint", 10., Left), ("Page", 1., Middle), ("X", 3., Middle), ("Y", 3., Middle), ("Excl. Sim", 2., Middle),
                ("Excl. BOM", 2., Middle), ("Excl. Board", 2., Middle), ("Excl. Pos Files", 2., Middle), ("DNP", 2., Middle), ("Library Link", 8., Left), ("Library Description", 10., Left),
            ],
            Power => &[("Reference", 2., Left), ("Value", 6., Left), ("Page", 1., Middle), ("X", 3., Middle), ("Y", 3., Middle)],
            SheetText => &[("Type", 2., Left), ("Text", 12., Left), ("Page", 1., Middle), ("X", 3., Middle), ("Y", 3., Middle)],
            Labels => &[("Type", 2., Left), ("Name", 6., Left), ("Page", 2., Middle), ("X", 3., Middle), ("Y", 3., Middle)],
            SheetGroups => &[("Name", 6., Left), ("Page", 2., Middle), ("X", 3., Middle), ("Y", 3., Middle)],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Cell {
    Text(String),
    /// In mm.
    Long(f64),
    /// In mm².
    Area(f64),
    Count(usize),
}
impl Cell {
    pub(super) fn shown(&self, unit: LengthUnit) -> String {
        use crate::engine::statistics::Unit;
        match self {
            Self::Text(t) => t.split_whitespace().collect::<Vec<_>>().join(" "),
            Self::Long(mm) => crate::ui::format_coord(*mm, unit),
            Self::Area(mm) => match unit {
                LengthUnit::Mm => Unit::Mm,
                LengthUnit::Mil => Unit::Mils,
                LengthUnit::In => Unit::Inch,
            }
            .area(*mm),
            Self::Count(n) => n.to_string(),
        }
    }
    fn order(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (Self::Long(a), Self::Long(b)) | (Self::Area(a), Self::Area(b)) => a.total_cmp(b),
            (Self::Count(a), Self::Count(b)) => a.cmp(b),
            (Self::Text(a), Self::Text(b)) => super::export_rpt::natural_cmp_nocase(a, b),
            _ => std::cmp::Ordering::Equal,
        }
    }
}
fn text(t: impl Into<String>) -> Cell {
    Cell::Text(t.into())
}
fn at(p: Option<[f64; 2]>) -> [Cell; 2] {
    p.map_or([text(""), text("")], |p| p.map(Cell::Long))
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub cells: Vec<Cell>,
    pub place: Place,
    /// What a query looks at: always, with hidden fields, and with the data of the library.
    says: Vec<String>,
    hidden: Vec<String>,
    library: Vec<String>,
}
pub(super) type Rows = HashMap<Tab, Vec<Row>>;

/// Which texts a query is for. KiCad tries them all: `/regular/` or `^expression$`, `*` and `?`, `key>value`, and the
/// text as it is.
pub(super) struct Wanted {
    all: bool,
    part: String,
    patterns: Vec<regex::Regex>,
    figure: Option<(String, String, Option<f64>)>,
}
fn power(unit: &str) -> Option<f64> {
    Some(match unit.to_lowercase().as_str() {
        "p" => 1e-12,
        "n" => 1e-9,
        "u" => 1e-6,
        "m" => 1e-3,
        "" => 1.,
        "k" => 1e3,
        "meg" => 1e6,
        "g" => 1e9,
        "t" => 1e12,
        "ki" => 1024.,
        "mi" => 1048576.,
        "gi" => 1073741824.,
        "ti" => 1099511627776.,
        _ => return None,
    })
}
impl Wanted {
    pub(super) fn new(query: &str) -> Self {
        let build = |p: &str| regex::RegexBuilder::new(p).case_insensitive(true).build().ok();
        let own = if query.len() > 1 && query.starts_with('^') && query.ends_with('$') {
            build(query)
        } else {
            query.strip_prefix('/').map(|p| p.strip_suffix('/').unwrap_or(p)).filter(|p| !p.is_empty()).and_then(build)
        };
        let wild = query.contains(['*', '?']).then(|| build(&regex::escape(query).replace(r"\*", ".*").replace(r"\?", "."))).flatten();
        let figure = build(r"^(\w+)(<=|>=|<|=|>)([-+]?[\d.]*)(\w*)$").and_then(|r| {
            let c = r.captures(query)?;
            let unit = power(&c[4])?;
            let value = if c[3].is_empty() { None } else { Some(c[3].parse::<f64>().ok()? * unit) };
            Some((c[1].to_lowercase(), c[2].to_owned(), value))
        });
        Self { all: query.is_empty(), part: query.to_lowercase(), patterns: own.into_iter().chain(wild).collect(), figure }
    }
    fn is(&self, text: &str) -> bool {
        self.all || text.to_lowercase().contains(&self.part) || self.patterns.iter().any(|p| p.is_match(text)) || self.figure.as_ref().is_some_and(|f| has_figure(text, f))
    }
    fn fits(&self, row: &Row, hidden: bool, library: bool) -> bool {
        self.all || row.says.iter().chain(row.hidden.iter().filter(|_| hidden)).chain(row.library.iter().filter(|_| library)).any(|t| self.is(t))
    }
}
/// Whether the text has `key=value` or `key:value` with such a value.
fn has_figure(text: &str, (key, sign, value): &(String, String, Option<f64>)) -> bool {
    text.split_whitespace().any(|word| {
        let Some((name, rest)) = word.split_once(['=', ':']) else { return false };
        if name.rsplit(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or_default().to_lowercase() != *key {
            return false;
        }
        let end = rest.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))).unwrap_or(rest.len());
        let unit: String = rest[end..].chars().take_while(|c| c.is_alphanumeric()).collect();
        let Ok(now) = rest[..end].parse::<f64>() else { return false };
        let now = now * power(&unit).unwrap_or(1.);
        value.is_none_or(|v| match sign.as_str() {
            "<" => now < v,
            "<=" => now <= v,
            "=" => now == v,
            ">=" => now >= v,
            _ => now > v,
        })
    })
}

/// Which rows are listed, in order.
pub(super) fn arranged(rows: &[Row], tab: Tab, query: &str, [hidden, library]: [bool; 2], (column, down): (usize, bool), unit: LengthUnit) -> Vec<usize> {
    let wanted = Wanted::new(query);
    let low = query.to_lowercase();
    let fits = |r: &Row| match tab {
        // Holes have no text but what the list says.
        Drills => query.is_empty() || r.cells.iter().any(|c| c.shown(unit).to_lowercase().contains(&low)),
        _ => wanted.fits(r, hidden, library),
    };
    let mut out: Vec<usize> = (0..rows.len()).filter(|&i| fits(&rows[i])).collect();
    out.sort_by(|&a, &b| {
        let order = rows[a].cells[column].order(&rows[b].cells[column]);
        if down { order.reverse() } else { order }
    });
    out
}

/// What the variables of a file say.
struct Words {
    names: HashMap<String, String>,
    file: PathBuf,
    /// The fields that every symbol is offered.
    templates: Vec<(String, bool)>,
}
impl Words {
    fn of(tree: &Sexpr, file: &Path, project: &Value, name: &str, variant: &str) -> Self {
        let mut names: HashMap<String, String> = of_project(project).into_iter().collect();
        let block = tree.get("title_block");
        for (key, name) in [("title", "TITLE"), ("date", "ISSUE_DATE"), ("rev", "REVISION"), ("company", "COMPANY")] {
            names.insert(name.into(), block.and_then(|b| b.get(key)).map(|v| v.arg(0)).unwrap_or_default());
        }
        names.extend((1..=9).map(|i| (format!("COMMENT{i}"), String::new())));
        names.extend(block.into_iter().flat_map(|b| b.all("comment")).map(|c| (format!("COMMENT{}", c.arg(0)), c.arg(1))));
        names.insert("PROJECTNAME".into(), name.into());
        names.insert("FILENAME".into(), file.file_name().unwrap_or_default().to_string_lossy().into_owned());
        names.insert("FILEPATH".into(), file.display().to_string());
        names.insert("CURRENT_DATE".into(), crate::engine::today());
        for name in ["VARIANT", "VARIANTNAME"] {
            names.insert(name.into(), variant.into());
        }
        Self { names, file: file.to_owned(), templates: if tree.key() == "kicad_sch" { crate::engine::field_templates(project) } else { vec![] } }
    }
    fn say(&self, raw: &str, own: &dyn Fn(&str) -> Option<String>) -> String {
        if !raw.contains("${") && !raw.contains("@{") {
            return net_shown(raw);
        }
        let said = expand_text(raw, &|name| own(name).or_else(|| self.names.get(name).cloned()));
        net_shown(&evaluate_text(said, &self.file))
    }
}
/// `REF:FIELD` of another part.
fn of_other(name: &str, parts: &HashMap<String, &Sexpr>) -> Option<String> {
    let (part, field) = name.split_once(':')?;
    part_field(parts.get(&part.to_lowercase())?, None, field)
}
fn uuid(n: &Sexpr) -> Vec<String> {
    n.get("uuid").or_else(|| n.get("tstamp")).map(|u| u.arg(0)).into_iter().collect()
}
fn is_hidden(property: &Sexpr) -> bool {
    property.flag("hide") || property.get("effects").is_some_and(|e| e.flag("hide"))
}
/// The texts of these fields that show, and those that are hidden, each as it is written and as it reads.
fn field_texts<'a>(node: &'a Sexpr, value: &dyn Fn(&str, String) -> String, say: &dyn Fn(&str) -> String) -> [Vec<String>; 2] {
    let mut out = [vec![], vec![]];
    for p in node.all("property") {
        let raw = value(&p.arg(0), p.arg(1));
        let shown = say(&raw);
        let to = &mut out[usize::from(is_hidden(p))];
        if raw != shown {
            to.push(raw);
        }
        to.push(shown);
    }
    out
}

/// Twice nothing: the area inside of an outline, arcs and all.
fn area(pts: &Sexpr) -> f64 {
    let mut line: Vec<[f64; 2]> = vec![];
    for p in pts.items() {
        match p.key() {
            "xy" => line.extend(p.num(0).zip(p.num(1)).map(|(x, y)| [x, y])),
            "arc" => {
                if let (Some(a), Some(m), Some(b)) = (p.xy("start"), p.xy("mid"), p.xy("end")) {
                    line.extend(along(a, m, b));
                }
            }
            _ => {}
        }
    }
    let n = line.len();
    (0..n).map(|i| (line[i], line[(i + 1) % n])).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f64>().abs() / 2.
}
fn along(a: [f64; 2], m: [f64; 2], b: [f64; 2]) -> Vec<[f64; 2]> {
    let d = 2. * (a[0] * (m[1] - b[1]) + m[0] * (b[1] - a[1]) + b[0] * (a[1] - m[1]));
    if d.abs() < 1e-12 {
        return vec![a, m, b];
    }
    let sq = |p: [f64; 2]| p[0] * p[0] + p[1] * p[1];
    let c = [
        (sq(a) * (m[1] - b[1]) + sq(m) * (b[1] - a[1]) + sq(b) * (a[1] - m[1])) / d,
        (sq(a) * (b[0] - m[0]) + sq(m) * (a[0] - b[0]) + sq(b) * (m[0] - a[0])) / d,
    ];
    let turn = |p: [f64; 2]| (p[1] - c[1]).atan2(p[0] - c[0]);
    let (from, r) = (turn(a), (a[0] - c[0]).hypot(a[1] - c[1]));
    let full = std::f64::consts::TAU;
    let (mid, end) = ((turn(m) - from).rem_euclid(full), (turn(b) - from).rem_euclid(full));
    let sweep = if mid <= end { end } else { end - full };
    (0..=128).map(|i| from + sweep * f64::from(i) / 128.).map(|t| [c[0] + r * t.cos(), c[1] + r * t.sin()]).collect()
}

/// The layers of a board, from the front to the back and then the others: the name in the file and the one it goes by.
fn layers(tree: &Sexpr) -> Vec<(String, String)> {
    let all: Vec<(String, String)> = tree.get("layers").into_iter().flat_map(|l| l.items().iter().skip(1)).filter(|l| l.items().len() > 2)
        .map(|l| (l.arg(0), if l.items().len() > 3 && !matches!(l.arg(2).as_str(), "" | "hide") { l.arg(2) } else { l.arg(0) })).collect();
    let place = |name: &str| match name {
        "F.Cu" => (0, 0),
        "B.Cu" => (2, 0),
        _ => match name.strip_prefix("In").and_then(|n| n.strip_suffix(".Cu")).and_then(|n| n.parse::<u32>().ok()) {
            Some(n) => (1, n),
            None => (3, 0),
        },
    };
    let mut all = all;
    all.sort_by_key(|l| place(&l.0));
    all
}
/// Those that a list of layers names, with its `*` and `F&B`.
fn on(node: &Sexpr, all: &[(String, String)]) -> Vec<(String, String)> {
    let named: Vec<String> = match node.get("layers") {
        Some(l) => (0..l.items().len().saturating_sub(1)).map(|i| l.arg(i)).collect(),
        None => node.get("layer").map(|l| l.arg(0)).into_iter().collect(),
    };
    let is = |layer: &str| named.iter().any(|n| {
        n == layer || n.strip_prefix('*').is_some_and(|end| layer.ends_with(end)) || n.strip_prefix("F&B").is_some_and(|end| layer.strip_prefix(['F', 'B']) == Some(end))
    });
    all.iter().filter(|l| is(&l.0)).cloned().collect()
}
fn at_of(n: &Sexpr) -> Option<[f64; 2]> {
    n.get("transform").and_then(|t| t.xy("translate")).or_else(|| n.xy("at"))
}
fn first_corner(n: &Sexpr) -> Option<[f64; 2]> {
    let p = n.items().iter().find(|p| matches!(p.key(), "xy" | "arc"))?;
    if p.key() == "arc" { p.xy("start") } else { p.num(0).zip(p.num(1)).map(|(x, y)| [x, y]) }
}

/// Everything on a board. Where groups are is told by the drawing, so it is left out here.
pub(super) fn on_board(tree: &Sexpr, file: &Path, project: &Value, variant: &str, nets: Vec<NetRow>) -> Rows {
    let all = layers(tree);
    let named = |name: &str| all.iter().find(|l| l.0 == name).map_or(name.to_owned(), |l| l.1.clone());
    let words = Words::of(tree, file, project, &file.file_stem().unwrap_or_default().to_string_lossy(), variant);
    let mut parts: HashMap<String, &Sexpr> = HashMap::new();
    for f in tree.all("footprint").chain(tree.all("module")) {
        for name in part_field(f, None, "REFERENCE").into_iter().chain(uuid(f)) {
            parts.entry(name.to_lowercase()).or_insert(f);
        }
    }
    let mut out: Rows = Tab::BOARD.map(|t| (t, vec![])).into_iter().collect();
    let numbers: HashMap<String, String> = tree.all("net").filter(|n| n.items().len() > 2).map(|n| (n.arg(0), n.arg(1))).collect();
    let mut add = |tab: Tab, cells: Vec<Cell>, place: Vec<String>, [says, hidden, library]: [Vec<String>; 3]| {
        out.get_mut(&tab).expect("a tab of the board").push(Row { cells, place: Place::Items(None, place), says, hidden, library });
    };
    let mut holes: Vec<(Vec<Cell>, usize, Vec<String>)> = vec![];
    let mut hole = |cells: Vec<Cell>, id: Vec<String>| match holes.iter_mut().find(|h| h.0 == cells) {
        Some(h) => {
            h.1 += 1;
            h.2.extend(id);
        }
        None => holes.push((cells, 1, id)),
    };
    for n in tree.items() {
        let layer = n.get("layer").map(|l| named(&l.arg(0))).unwrap_or_default();
        let say = |raw: &str| words.say(raw, &|name| if name == "LAYER" { Some(layer.clone()) } else { of_other(name, &parts) });
        match n.key() {
            "footprint" | "module" => {
                let other = n.all("variant").find(|v| v.get("name").is_some_and(|x| !variant.is_empty() && x.arg(0).eq_ignore_ascii_case(variant)));
                let value = |name: &str, was: String| other.into_iter().flat_map(|v| v.all("field")).find(|f| f.get("name").is_some_and(|x| x.arg(0) == name)).and_then(|f| f.get("value")).map_or(was, |v| v.arg(0));
                let of = |name: &str| part_field(n, None, name).map(|v| value(if name == "REFERENCE" { "Reference" } else { "Value" }, v)).unwrap_or_default();
                let say = |raw: &str| words.say(raw, &|name| match name {
                    "LAYER" => Some(layer.clone()),
                    _ => of_other(name, &parts).or_else(|| part_field(n, None, name)),
                });
                let [says, hidden] = field_texts(n, &value, &say);
                let (link, about) = (n.arg(0), n.get("descr").map(|d| d.arg(0)).unwrap_or_default());
                let tags = n.get("tags").map(|d| d.arg(0)).unwrap_or_default();
                let [x, y] = at(at_of(n));
                add(Footprints, vec![text(say(&of("REFERENCE"))), text(say(&of("VALUE"))), text(&layer), x, y, text(&link), text(&about)], uuid(n), [says, hidden, vec![link, about, tags]]);
                for pad in n.all("pad") {
                    let Some(drill) = pad.get("drill") else { continue };
                    let slot = drill.arg(0) == "oval";
                    let first = usize::from(slot);
                    let Some(w) = drill.num(first).filter(|w| *w > 0.) else { continue };
                    let h = drill.num(first + 1).unwrap_or(w);
                    let copper: Vec<_> = on(pad, &all).into_iter().filter(|l| l.0.ends_with(".Cu")).collect();
                    let end = |l: Option<&(String, String)>| text(l.map_or("N/A", |l| l.1.as_str()));
                    let plated = pad.arg(1) != "np_thru_hole";
                    hole(vec![text(if slot { "Slot" } else { "Round" }), Cell::Long(w), Cell::Long(h), text(if plated { "PTH" } else { "NPTH" }), text("Pad"), end(copper.first()), end(copper.last())], uuid(pad));
                }
            }
            "via" => {
                let Some(d) = n.get("drill").and_then(|d| d.num(0)).filter(|d| *d > 0.) else { continue };
                let ends = n.get("layers").map(|l| [l.arg(0), l.arg(1)]).unwrap_or_default();
                let place = |name: &str| all.iter().position(|l| l.0 == name);
                let [a, b] = if place(&ends[0]) <= place(&ends[1]) { [0, 1] } else { [1, 0] }.map(|i: usize| text(named(&ends[i])));
                hole(vec![text("Round"), Cell::Long(d), Cell::Long(d), text("PTH"), text("Via"), a, b], uuid(n));
            }
            "zone" => {
                let name = n.get("name").map(|x| x.arg(0)).unwrap_or_default();
                let net = n.get("net_name").map(|x| x.arg(0)).or_else(|| n.get("net").map(|x| numbers.get(&x.arg(0)).cloned().unwrap_or_else(|| x.arg(0)))).filter(|n| n != "0").unwrap_or_default();
                let on: Vec<String> = on(n, &all).into_iter().map(|l| l.1).collect();
                let outlines: Vec<&Sexpr> = n.all("polygon").filter_map(|p| p.get("pts")).collect();
                let size = if n.get("keepout").is_some() {
                    outlines.iter().enumerate().map(|(i, p)| if i == 0 { area(p) } else { -area(p) }).sum::<f64>()
                } else {
                    n.all("filled_polygon").filter_map(|p| p.get("pts")).map(area).sum()
                };
                let priority = n.get("priority").and_then(|p| p.num(0)).unwrap_or(0.) as usize;
                let [x, y] = at(outlines.first().and_then(|p| first_corner(p)));
                add(Zones, vec![text(&name), text(net_shown(&net)), text(on.join(",")), Cell::Count(priority), x, y, Cell::Area(size)], uuid(n), [vec![name], vec![], vec![]]);
            }
            "gr_text" | "gr_text_box" => {
                let raw = n.arg(0);
                let shown = say(&raw);
                let [x, y] = at(at_of(n).or_else(|| n.xy("start")).or_else(|| n.get("pts").and_then(first_corner)));
                add(Text, vec![text(if n.key() == "gr_text" { "Text" } else { "Textbox" }), text(&shown), text(&layer), x, y], uuid(n), [vec![raw, shown], vec![], vec![]]);
            }
            "dimension" => {
                let raw = n.get("gr_text").map(|t| t.arg(0)).unwrap_or_default();
                let shown = say(&raw);
                let [x, y] = at(n.get("pts").and_then(first_corner));
                add(Text, vec![text("Dimension"), text(&shown), text(&layer), x, y], uuid(n), [vec![raw, shown], vec![], vec![]]);
            }
            "table" => for cell in n.get("cells").into_iter().flat_map(|c| c.all("table_cell")) {
                let raw = cell.arg(0);
                let shown = say(&raw);
                let [x, y] = at(cell.xy("start"));
                add(Text, vec![text("Table cell"), text(&shown), text(&layer), x, y], uuid(cell), [vec![raw, shown], vec![], vec![]]);
            },
            "group" => {
                let name = net_shown(&n.arg(0));
                add(Groups, vec![text("Group"), text(&name), text(""), text("")], uuid(n), [vec![name], vec![], vec![]]);
            }
            _ => {}
        }
    }
    for (cells, count, ids) in holes {
        add(Drills, std::iter::once(Cell::Count(count)).chain(cells).collect(), ids, [vec![], vec![], vec![]]);
    }
    for net in nets.into_iter().filter(|n| !n.name.is_empty()) {
        let shown = net_shown(&net.name);
        let row = Row { cells: vec![text(&shown), text(&net.class)], says: vec![net.name.clone(), shown], place: Place::Net(net.name), hidden: vec![], library: vec![] };
        if net.open > 0 {
            out.get_mut(&Ratsnest).expect("a tab of the board").push(row.clone());
        }
        out.get_mut(&Nets).expect("a tab of the board").push(row);
    }
    out
}

/// Everything on the sheets, once for each copy of a sheet.
pub(super) fn on_sheets(sheets: &[(PathBuf, Sexpr)], tree: &HierarchyTree, project: &Value, variant: &str) -> Rows {
    let mut out: Rows = Tab::SHEET.map(|t| (t, vec![])).into_iter().collect();
    let name = tree.root_file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let mut parts: HashMap<String, &Sexpr> = HashMap::new();
    for (_, sheet) in sheets {
        for s in sheet.all("symbol") {
            for name in part_field(s, None, "REFERENCE").into_iter().chain(uuid(s)) {
                parts.entry(name.to_lowercase()).or_insert(s);
            }
        }
    }
    let marks = symbol_fields::Marks::read(sheets, |f| tree.find_by_file(f).into_iter().map(|n| tree.kicad_instance_path(n)).collect(), &name, &project["schematic"], variant);
    for (file, sheet) in sheets {
        let words = Words::of(sheet, file, project, &name, variant);
        let library: HashMap<String, &Sexpr> = sheet.get("lib_symbols").into_iter().flat_map(|l| l.all("symbol")).map(|s| (s.arg(0), s)).collect();
        for node in tree.find_by_file(file).into_iter().filter(|n| !n.looped) {
            let copy = tree.kicad_instance_path(node);
            let spot = super::sheet_pages::place(tree, &node.instance_path);
            let page = || text(&node.page);
            let own = |name: &str| spot.as_ref().and_then(|p| p.says(name, None)).or_else(|| of_other(name, &parts));
            let say = |raw: &str| words.say(raw, &own);
            let mut add = |tab: Tab, cells: Vec<Cell>, n: &Sexpr, [says, hidden, library]: [Vec<String>; 3]| {
                let place = Place::Items(Some((node.file.clone(), node.instance_path.clone())), uuid(n));
                out.get_mut(&tab).expect("a tab of the sheets").push(Row { cells, place, says, hidden, library });
            };
            for n in sheet.items() {
                let [x, y] = at(at_of(n));
                match n.key() {
                    "symbol" => {
                        let id = n.get("lib_id").map(|l| l.arg(0)).unwrap_or_default();
                        let def = library.get(&n.get("lib_name").map_or(id.clone(), |l| l.arg(0))).copied();
                        let seen = marks.seen(file, sheet, n, &copy);
                        let value = |name: &str, was: String| if name == "Reference" { seen.reference.clone() } else { seen.values.get(name).cloned().unwrap_or(was) };
                        let say = |raw: &str| words.say(raw, &|name| own(name).or_else(|| part_field(n, Some(seen.reference.clone()), name)).or_else(|| crate::engine::is_unset(name, &words.templates).then(String::new)));
                        let field = |name: &str| say(seen.values.get(name).map_or("", String::as_str));
                        let [mut says, hidden] = field_texts(n, &value, &say);
                        says.push(seen.full.clone());
                        let about = Some(field("Description")).filter(|d| !d.is_empty()).unwrap_or_else(|| lib_field(def, "Description"));
                        let drawn = def.into_iter().flat_map(|d| d.all("symbol")).flat_map(|u| u.all("text")).map(|t| t.arg(0));
                        let library = [id.clone(), about.clone(), lib_field(def, "ki_keywords")].into_iter().chain(drawn).collect();
                        if def.is_some_and(|d| d.get("power").is_some()) {
                            add(Power, vec![text(&seen.full), text(field("Value")), page(), x, y], n, [says, hidden, library]);
                        } else {
                            let mark = |i: usize| text(if seen.marks[i] { "X" } else { "" });
                            let cells = vec![text(&seen.full), text(field("Value")), text(field("Footprint")), page(), x, y, mark(3), mark(1), mark(2), mark(4), mark(0), text(&id), text(&about)];
                            add(Symbols, cells, n, [says, hidden, library]);
                        }
                    }
                    "text" | "text_box" => {
                        let raw = n.arg(0);
                        let shown = say(&raw);
                        add(SheetText, vec![text(if n.key() == "text" { "Text" } else { "Text Box" }), text(&shown), page(), x, y], n, [vec![raw, shown], vec![], vec![]]);
                    }
                    key @ ("label" | "global_label" | "hierarchical_label" | "directive_label" | "netclass_flag") => {
                        let sort = match key {
                            "label" => "Local",
                            "global_label" => "Global",
                            "hierarchical_label" => "Hierarchical",
                            _ => "Directive",
                        };
                        let raw = net_shown(&n.arg(0));
                        let shown = say(&n.arg(0));
                        add(Labels, vec![text(sort), text(&shown), page(), x, y], n, [vec![raw, shown], vec![], vec![]]);
                    }
                    "group" => {
                        let name = net_shown(&n.arg(0));
                        add(SheetGroups, vec![text(&name), page(), text(""), text("")], n, [vec![name], vec![], vec![]]);
                    }
                    _ => {}
                }
            }
        }
    }
    out
}
fn lib_field(def: Option<&Sexpr>, name: &str) -> String {
    def.into_iter().flat_map(|d| d.all("property")).find(|p| p.arg(0) == name).map(|p| p.arg(1)).unwrap_or_default()
}

#[cfg(test)]
#[path = "search_rows_tests.rs"]
mod tests;
