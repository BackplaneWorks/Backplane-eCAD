//! Which net each wire, junction and label of a schematic is on, in the copy of the sheet shown.
use super::*;
use crate::editors::{schematic_review::{PinNets, SheetConnectivity}, sexpr::Sexpr};
use std::collections::HashSet;

#[path = "sheet_buses.rs"]
mod sheet_buses;
pub(super) use sheet_buses::{Buses, on};
use super::net_names::{self, SheetCopies, SheetCopy, SheetNames};

/// The revision and the copy that nets were read for, the sheets of the project as they were on disk, and the
/// other open ones: a document opened anew can be at the same revision as one before. Last, the folder of the
/// project it is shown in: two versions of a project can have the same names and numbers.
type Key = (u64, Option<(String, String)>, Vec<Option<Stamp>>, Vec<(PathBuf, u64, u64)>, Option<PathBuf>);

/// Key for a cached parsed sheet `Sexpr`: disk modification stamp or open-editor handle + revision.
#[derive(Clone, PartialEq, Eq)]
enum ParsedKey {
    Disk(Option<Stamp>),
    Open(u64, u64),
}

/// Cached parsed sheet: what `for_names` keeps of it as an `Arc<Sexpr>` (shared without deep-cloning) plus a minimal stub
/// containing only `uuid`, `sheet_instances`, and `sheet` nodes for `HierarchyTree::read`.
#[derive(Clone)]
struct CachedSheet {
    key: ParsedKey,
    tree: std::sync::Arc<Sexpr>,
    stub: Sexpr,
}

fn hierarchy_stub(tree: &Sexpr) -> Sexpr {
    let mut items = vec![sexpr::atom("kicad_sch")];
    for child in tree.items().iter().skip(1) {
        if matches!(child.key(), "uuid" | "sheet_instances" | "sheet") {
            items.push(child.clone());
        }
    }
    Sexpr::List(items)
}

/// A sheet without what no net name comes from: how things look, the drawings of library symbols, and all fields of
/// symbols but the reference and value. Every copy of a sheet has a tree of its own while names are looked up.
fn for_names(tree: &Sexpr) -> Sexpr {
    fn kept(node: &Sexpr, keep: &dyn Fn(&Sexpr) -> bool) -> Sexpr {
        match node {
            Sexpr::List(items) => Sexpr::List(items.iter().filter(|n| !matches!(n.key(), "effects" | "stroke" | "fill") && keep(n)).map(|n| kept(n, &|_| true)).collect()),
            atom => atom.clone(),
        }
    }
    let Sexpr::List(items) = tree else { return tree.clone() };
    let sheet = items.iter().filter(|n| !matches!(n.key(), "image" | "text" | "text_box" | "table" | "embedded_files" | "title_block"));
    Sexpr::List(sheet.map(|n| match (n, n.key()) {
        (Sexpr::List(library), "lib_symbols") => Sexpr::List(library.iter().map(|symbol| match symbol {
            Sexpr::List(parts) if symbol.key() == "symbol" => Sexpr::List(parts.iter().filter(|p| p.key() != "property").map(|unit| {
                kept(unit, &|n| unit.key() != "symbol" || matches!(n, Sexpr::Atom(_)) || n.key() == "pin")
            }).collect()),
            other => other.clone(),
        }).collect()),
        (_, "symbol") => kept(n, &|f| f.key() != "property" || matches!(f.arg(0).as_str(), "Reference" | "Value")),
        _ => kept(n, &|_| true),
    }).collect())
}

/// True when `tree` needs `only_this_copy` to rewrite or strip `(instances ...)` for `(project, here)`.
fn needs_only_this_copy(tree: &Sexpr, project: &str, here: Option<&str>) -> bool {
    for symbol in tree.all("symbol") {
        let Some(inst) = symbol.get("instances") else { continue };
        let mut path_count = 0usize;
        for proj in inst.all("project") {
            path_count += proj.all("path").count();
            if path_count > 1 {
                return true;
            }
        }
        if let Some((own, unit)) = instances::reference_unit(symbol, project, here) {
            let cur_ref = symbol
                .all("property")
                .find(|p| p.arg(0) == "Reference")
                .and_then(|p| p.items().get(2))
                .map(Sexpr::text)
                .unwrap_or_default();
            if cur_ref != own {
                return true;
            }
            if let Some(u) = unit {
                let cur_u = symbol.get("unit").and_then(|n| n.arg(0).parse::<u32>().ok());
                if cur_u != Some(u) {
                    return true;
                }
            }
        } else if path_count > 0 {
            return true;
        }
    }
    false
}

#[derive(Default)]
pub(super) struct SheetNets {
    key: Option<Key>,
    /// The copy of the sheet that all this is for.
    copy: Option<String>,
    of: HashMap<u64, String>,
    items: BTreeMap<String, Vec<u64>>,
    /// How many pins of parts on this sheet each has.
    pins: HashMap<String, usize>,
    /// Each bus and its labels, with the nets in it.
    pub(super) buses: Vec<(Vec<u64>, Vec<String>)>,
    /// Each bus as it is drawn, with the nets in it as its own label has them.
    inside: Vec<(Vec<u64>, Vec<String>)>,
    /// Every net of the project.
    all: Vec<String>,
    /// What each of those is called in the project, which no other bus is, and as it is drawn on the sheet.
    bus_names: Vec<[String; 2]>,
    /// Each bus entry with its net.
    pub(super) entries: Vec<(u64, String)>,
    /// The nets of each sheet pin, by UUID as it is no item of its own, and whether it is on a bus.
    pub(super) sheet_pins: HashMap<(u64, u64), (Vec<String>, bool)>,
    /// Exact bus index in `buses` for each bus sheet pin UUID (disambiguates overlapping buses like `D[0..1]` vs `D[1..2]`).
    pub(super) bus_sheet_pins: HashMap<(u64, u64), usize>,
    /// The net of each pin of the project.
    of_pins: PinNets,
    /// The files the bus aliases came from, as they were before they were read.
    sources: Vec<(PathBuf, Option<Stamp>)>,
    /// Every sheet of the project. An open one counts as it is there.
    reached: HashSet<PathBuf>,
    /// Whether the schematic that this sheet belongs to is among them.
    rooted: bool,
    /// The same, and it has a project: no file that is saved beside can be the one it belongs to.
    settled: bool,
    /// Cached raw parsed `Arc<Sexpr>`s + hierarchy stubs of untouched sibling/child sheets across edits.
    parsed_cache: HashMap<PathBuf, CachedSheet>,
    /// The classes that labels on this sheet give to nets.
    pub(super) flags: Vec<(String, String)>,
    /// Nets that have a driver with priority >= SHEET_PIN (label, global/hier label, sheet pin, or power symbol).
    pub(super) labeled_nets: HashSet<String>,
    /// Stable IDs of power `(symbol ...)` items on this sheet (via `quick_edits::is_power_symbol`).
    pub(super) power_owners: HashSet<u64>,
    /// Stable IDs of `(bus_entry ...)` items on this sheet.
    pub(super) bus_entries: HashSet<u64>,
}

/// Classification of a selected schematic item for `eeschema.InteractiveEdit.createBusAlias`
/// (`sch_editor_control.cpp:1592-1639`), derived directly from `SheetNets` without wildcard
/// or string-prefix heuristics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BusAliasItem {
    /// Item belongs to a bus (bus wire, bus label, bus sheet pin).
    Bus,
    /// Item has an electrical connection whose driver priority is below `SHEET_PIN`.
    Unlabeled,
    /// Item has a labeled non-bus connection with its raw local net name (before `UnescapeString`).
    Labeled(String),
}

/// Prefix for schematic bus highlight keys passed to `net_items`, disjoint from real net names.
pub const SCH_BUS_KEY_PREFIX: &str = "\x1fbus:";

/// Resolved schematic highlight target under the cursor (`sch_editor_control.cpp:1228-1298`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchHighlightTarget {
    /// A scalar net (wire, label, junction, pin, power symbol or its field, scalar sheet pin),
    /// plus any parent bus keys carrying it (`aIncludeBusParents = true`, `sch_editor_control.cpp:1740`).
    Scalar { net: String, parent_buses: Vec<String> },
    /// A bus (bus wire, bus label, bus sheet pin) with its highlight key, display name, and member nets.
    Bus { key: String, display: String, members: Vec<String> },
}

fn bus_highlight_key_and_display(index: usize, bus_names: &[[String; 2]]) -> (String, String) {
    let raw = bus_names
        .get(index)
        .map(|pair| pair[0].as_str())
        .unwrap_or("");
    if raw.is_empty() {
        (format!("{SCH_BUS_KEY_PREFIX}idx:{index}"), "Bus".to_owned())
    } else {
        (format!("{SCH_BUS_KEY_PREFIX}name:{raw}"), raw.to_owned())
    }
}

/// Pure helper for resolving bus highlight item IDs from `nets.buses` + `nets.bus_names`
/// by exact generated key match (no `#` collision with bus names like `#A[0..1]` or `#0`).
fn bus_items_for_key(net: &str, buses: &[(Vec<u64>, Vec<String>)], bus_names: &[[String; 2]]) -> Vec<u64> {
    let mut out = Vec::new();
    for (i, (ids, _)) in buses.iter().enumerate() {
        if bus_highlight_key_and_display(i, bus_names).0 == net {
            out.extend(ids.iter().copied());
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Expand a bus's scalar member nets with any other parent bus keys carrying those members,
/// matching KiCad `CONN_NAVIGATION::HighlightBus` (`conn_navigation.cpp:181-198`):
/// 2nd press on `D[0..1]` lights `D[0..1]`, `D0`, `D1`, and `{D0 CLK}` while leaving `CLK` dark.
fn bus_expanded_members(
    self_key: &str,
    raw_members: &[String],
    buses: &[(Vec<u64>, Vec<String>)],
    bus_names: &[[String; 2]],
) -> Vec<String> {
    let mut out = Vec::new();
    for m in raw_members {
        if !m.is_empty() && !out.contains(m) {
            out.push(m.clone());
        }
    }
    let scalar_count = out.len();
    for (j, (_, other_members)) in buses.iter().enumerate() {
        if other_members.iter().any(|om| out[..scalar_count].iter().any(|m| m == om)) {
            let (other_key, _) = bus_highlight_key_and_display(j, bus_names);
            if other_key != self_key && !out.contains(&other_key) {
                out.push(other_key);
            }
        }
    }
    out
}

/// Union the raw resolved member lists of every bus segment sharing `conn`'s highlight key,
/// so pressing a disconnected segment expands the same member set as `UpdateNetHighlighting`.
fn bus_raw_members_for_key(
    conn: &str,
    buses: &[(Vec<u64>, Vec<String>)],
    bus_names: &[[String; 2]],
) -> Vec<String> {
    let mut raw = Vec::new();
    for (i, (_, members)) in buses.iter().enumerate() {
        if bus_highlight_key_and_display(i, bus_names).0 == conn {
            for m in members {
                if !m.is_empty() && !raw.contains(m) {
                    raw.push(m.clone());
                }
            }
        }
    }
    raw
}

/// Recompute the highlight key list for a saved schematic `conn` + `bus_members` against
/// current `SheetNets` (`UpdateNetHighlighting`, `conn_navigation.cpp:175-198`):
/// - Bus (`\x1fbus:...`): `[conn]` when `!bus_members`, or `[conn, members..., overlapping_parent_buses...]` when `bus_members`.
/// - Scalar net: `[conn, parent_buses...]`.
fn sch_highlight_nets_from_buses(
    conn: &str,
    bus_members: bool,
    buses: &[(Vec<u64>, Vec<String>)],
    bus_names: &[[String; 2]],
) -> Vec<String> {
    if conn.starts_with(SCH_BUS_KEY_PREFIX) {
        let mut out = vec![conn.to_owned()];
        if bus_members {
            let raw = bus_raw_members_for_key(conn, buses, bus_names);
            for m in bus_expanded_members(conn, &raw, buses, bus_names) {
                if !out.contains(&m) {
                    out.push(m);
                }
            }
        }
        return out;
    }
    let mut out = vec![conn.to_owned()];
    for (i, (_, members)) in buses.iter().enumerate() {
        if members.iter().any(|m| m == conn) {
            let (key, _) = bus_highlight_key_and_display(i, bus_names);
            if !out.contains(&key) {
                out.push(key);
            }
        }
    }
    out
}

fn is_escape_token(token: &str) -> bool {
    matches!(
        token,
        "dblquote"
            | "quote"
            | "lt"
            | "gt"
            | "backslash"
            | "slash"
            | "bar"
            | "comma"
            | "colon"
            | "space"
            | "dollar"
            | "tab"
            | "return"
            | "brace"
    )
}

/// True when `text` uses KiCad bus vector (`D[0..7]`) or bus group (`{I2C}`, `USB{DP DM}`) syntax.
/// Formatting/escape braces (`~{RST}`, `${VAR}`, `^{sup}`, `_{sub}`, `{slash}`) are NOT buses.
pub(crate) fn is_bus_syntax(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut prev = '\0';
    while i < chars.len() {
        let ch = chars[i];
        if ch == '[' {
            let mut j = i + 1;
            let mut inside = String::new();
            while j < chars.len() && chars[j] != ']' {
                inside.push(chars[j]);
                j += 1;
            }
            if j < chars.len() && inside.contains("..") {
                return true;
            }
        } else if ch == '{' {
            let mut j = i + 1;
            let mut depth = 1usize;
            let mut inside = String::new();
            while j < chars.len() {
                if chars[j] == '{' {
                    depth += 1;
                } else if chars[j] == '}' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                inside.push(chars[j]);
                j += 1;
            }
            if depth == 0 && !matches!(prev, '$' | '~' | '^' | '_') && !is_escape_token(&inside) {
                return true;
            }
            if depth == 0 {
                prev = '}';
                i = j + 1;
                continue;
            }
        }
        prev = ch;
        i += 1;
    }
    false
}

/// Nets driven by a label, global/hierarchical label, non-bus sheet pin, or power symbol on `tree`.
fn labeled_nets_in(
    tree: &Sexpr,
    ones: &HashMap<&str, String>,
    sheet_pins: &HashMap<(u64, u64), (Vec<String>, bool)>,
) -> HashSet<String> {
    let mut out = HashSet::new();
    for key in ["label", "global_label", "hierarchical_label"] {
        for node in tree.all(key) {
            if let Some(u) = node.get("uuid").map(|u| u.arg(0))
                && let Some(net) = ones.get(u.as_str())
            {
                out.insert(net.clone());
            }
        }
    }
    for sheet in tree.all("sheet") {
        for pin in sheet.all("pin") {
            if let Some(u) = pin.get("uuid").map(|u| u.arg(0))
                && let Some(net) = ones.get(u.as_str())
            {
                out.insert(net.clone());
            }
        }
    }
    for (nets, is_bus) in sheet_pins.values() {
        if !*is_bus {
            out.extend(nets.iter().cloned());
        }
    }
    for sym in tree.all("symbol") {
        if super::quick_edits::is_power_symbol(tree, sym)
            && let Some(u) = sym.get("uuid").map(|u| u.arg(0))
            && let Some(net) = ones.get(u.as_str())
        {
            out.insert(net.clone());
        }
    }
    out
}

impl SheetNets {
    /// The nets in a bus, as a label on this sheet would name them.
    pub(super) fn inside(&self, bus: u64) -> Vec<String> {
        self.inside.iter().find(|b| b.0.contains(&bus)).map_or(vec![], |b| b.1.clone())
    }
}

/// Every symbol as it is in one copy only, so that a wire has one net and not one for each copy.
pub(super) fn only_this_copy(tree: &mut Sexpr, project: &str, here: Option<&str>) {
    for symbol in tree.items_mut().iter_mut().filter(|n| n.key() == "symbol") {
        let own = instances::nearest_reference_unit(symbol, project, here);
        symbol.items_mut().retain(|n| n.key() != "instances");
        // What the symbol says itself counts where nothing is said of any copy.
        let Some((own, unit)) = own else { continue };
        // Copies of a sheet can show different units, which have their pins in other places.
        if let Some(unit) = unit {
            symbol.set(sexpr::list("unit", [sexpr::atom(&unit.to_string())]));
        }
        let field = symbol.items_mut().iter_mut().find(|n| n.key() == "property" && n.arg(0) == "Reference");
        if let Some(value) = field.and_then(|f| f.items_mut().get_mut(2)) {
            *value = sexpr::quote(&own);
        }
    }
}

/// Every `(word …)` directly in a sheet, without reading the rest of it. In a text it is only a text.
fn all_in(text: &str, word: &str) -> Vec<Sexpr> {
    let (mut depth, mut quoted, mut escaped, mut start) = (0, false, false, 0);
    let mut out = vec![];
    for (i, c) in text.bytes().enumerate() {
        match c {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b'(' if !quoted => {
                depth += 1;
                if depth == 2 {
                    start = i;
                }
            }
            b')' if !quoted => {
                let rest = text[start + 1..].trim_start().strip_prefix(word).filter(|_| depth == 2);
                if rest.is_some_and(|r| r.starts_with(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '"'))) {
                    out.extend(sexpr::parse(&text[start..=i]).ok());
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    out
}
fn aliases_in(text: &str) -> Vec<Sexpr> {
    all_in(text, "bus_alias")
}
/// The files of the sheets in a sheet. A part can have a field of that name, too.
fn below(text: &str) -> Vec<String> {
    all_in(text, "sheet").iter().filter_map(Sexpr::sheet_file).collect()
}

/// The bus aliases in the settings of a project, by name. With a list of its own, the project has none of those in
/// its sheets. Older KiCad wrote an empty one without looking at the sheets, which counts from version 4 on (as in
/// `eeschema.schematic.has_bus_table`).
pub(crate) fn project_aliases(settings: &Value) -> Option<Vec<(String, Vec<String>)>> {
    let rows = settings["schematic"]["bus_aliases"].as_object()?;
    if rows.is_empty() && settings["meta"]["version"].as_i64().is_some_and(|v| (1..4).contains(&v)) {
        return None;
    }
    let mut rows: Vec<_> = rows.iter().filter_map(|(name, members)| Some((name, members.as_array()?))).collect();
    rows.sort_by_key(|r| r.0);
    let mut out: Vec<(String, Vec<String>)> = vec![];
    for (name, members) in rows {
        let name = name.trim();
        // Of two that differ in the space around them, the first.
        if !name.is_empty() && !out.iter().any(|a| a.0 == name) {
            let members = members.iter().filter_map(Value::as_str).map(str::trim).filter(|m| !m.is_empty());
            out.push((name.to_owned(), members.map(str::to_owned).collect()));
        }
    }
    Some(out)
}

/// KiCad knows a bus alias on every sheet of a project: those in the project's own list, or else those in its sheets.
/// `tree` is the sheet `file`, whose own come first. Other open sheets have those that they have now. Returns the
/// files of the project that are not open, as they were before: its nets depend on all of them.
fn borrow_aliases(tree: &mut Sexpr, file: &Path, root: &Path, beside: &[OpenSheet], reached: &mut HashSet<PathBuf>) -> Vec<(PathBuf, Option<Stamp>)> {
    let real = |p: &Path| agents::canonical_path(p).unwrap_or_else(|_| p.to_owned());
    let folder = root.parent().unwrap_or(Path::new(""));
    let project = root.with_extension("kicad_pro");
    let mut sources = vec![(project.clone(), Stamp::of(&project))];
    let settings: Value = fs::read(&project).ok().and_then(|b| super::jsonc::parse(&b).ok()).unwrap_or_default();
    let sheet_paths = crate::editors::schematic_hierarchy::SheetPaths::load(root);
    use crate::editors::schematic_hierarchy::top_sheet_file;
    let tops = settings["schematic"]["top_level_sheets"].as_array().into_iter().flatten().filter_map(top_sheet_file);
    let mut next: Vec<PathBuf> = std::iter::once(root.to_owned()).chain(tops.map(|f| folder.join(f))).collect();
    next.reverse();
    let mut found = vec![];
    while let Some(at) = next.pop() {
        let path = real(&at);
        if !reached.insert(path.clone()) {
            continue;
        }
        let inside = if path == real(file) {
            tree.all("sheet").filter_map(Sexpr::sheet_file).collect()
        } else {
            let text = match beside.iter().find(|s| s.path == path) {
                Some(open) => open.origin.text().ok().and_then(|t| String::from_utf8(t).ok()),
                None => {
                    sources.push((path.clone(), Stamp::of(&path)));
                    fs::read_to_string(&path).ok()
                }
            };
            let text = text.unwrap_or_default();
            found.extend(aliases_in(&text));
            below(&text)
        };
        let from = at.parent().unwrap_or(Path::new(""));
        next.extend(inside.iter().rev().map(|f| from.join(sheet_paths.resolve(f))));
    }
    if let Some(listed) = project_aliases(&settings) {
        tree.items_mut().retain(|n| n.key() != "bus_alias");
        found = listed.iter().filter_map(|(name, members)| {
            let members: String = members.iter().map(|m| format!(" {}", sexpr::quote(m).compact())).collect();
            sexpr::parse(&format!("(bus_alias {} (members{members}))", sexpr::quote(name).compact())).ok()
        }).collect();
    }
    // KiCad leaves out the space around a name.
    for alias in tree.items_mut().iter_mut().filter(|n| n.key() == "bus_alias").chain(&mut found) {
        let name = alias.arg(0);
        if let Some(at) = alias.items_mut().get_mut(1) {
            *at = sexpr::quote(name.trim());
        }
    }
    let mut known: HashSet<String> = tree.all("bus_alias").map(|a| a.arg(0)).collect();
    tree.items_mut().extend(found.into_iter().filter(|alias| known.insert(alias.arg(0))));
    sources
}

/// Every sheet of a project with the bus aliases of all of them, or with those that its settings list.
pub(super) fn with_aliases(mut sheets: Vec<(PathBuf, Sexpr)>, settings: &Value) -> Vec<(PathBuf, Sexpr)> {
    let named = |name: &str, members: &[String]| {
        let members = std::iter::once(sexpr::atom("members")).chain(members.iter().map(|m| sexpr::quote(m))).collect();
        sexpr::list("bus_alias", [sexpr::quote(name.trim()), Sexpr::List(members)])
    };
    let mut known = HashSet::new();
    let all: Vec<Sexpr> = match project_aliases(settings) {
        Some(listed) => listed.iter().map(|(name, members)| named(name, members)).collect(),
        None => {
            let written = sheets.iter().flat_map(|s| s.1.all("bus_alias"));
            let texts = |a: &Sexpr| a.get("members").map(|m| m.items().iter().skip(1).map(Sexpr::text).collect::<Vec<_>>()).unwrap_or_default();
            written.map(|a| named(&a.arg(0), &texts(a))).filter(|a| known.insert(a.arg(0))).collect()
        }
    };
    for (_, sheet) in &mut sheets {
        sheet.items_mut().retain(|n| n.key() != "bus_alias");
        sheet.items_mut().extend(all.iter().cloned());
    }
    sheets
}

    #[test]
    fn aliases_are_found_in_a_sheet() {
        let found = aliases_in(r#"(kicad_sch (bus_alias "D)P" (members "A" "B\")")) (wire) (bus_alias "I2C" (members "SCL")))"#);
        assert_eq!(found.iter().map(|a| a.arg(0)).collect::<Vec<_>>(), ["D)P", "I2C"]);
        assert_eq!(found[0].get("members").unwrap().arg(0), "A");
    }

    #[test]
    fn labeled_nets_distinguishes_authored_net_prefix_and_star_from_auto_pin_net() {
        let tree = sexpr::parse(r##"(kicad_sch
            (lib_symbols
                (symbol "power:GND" (power))
                (symbol "power:CHILD" (extends "GND"))
                (symbol "Device:R")
            )
            (label "RST*" (uuid "u-star"))
            (label "Net-(U1-Pad1)" (uuid "u-authored"))
            (symbol (lib_id "Device:R") (uuid "u-r1") (property "Reference" "R1"))
            (symbol (lib_id "Device:R") (lib_name "power:GND") (uuid "u-c") (property "Reference" "PWR1"))
            (symbol (lib_id "power:CHILD") (uuid "u-d") (property "Reference" "PWR2"))
            (symbol (lib_id "power:GND") (lib_name "Device:R") (uuid "u-e") (property "Reference" "#FAKE"))
        )"##).unwrap();
        let ones = HashMap::from([
            ("u-star", "/Sub/RST*".to_owned()),
            ("u-authored", "/Net-(U1-Pad1)".to_owned()),
            ("u-r1", "/Net-(U1-Pad2)".to_owned()),
            ("u-c", "GND_C".to_owned()),
            ("u-d", "GND_D".to_owned()),
            ("u-e", "FAKE_E".to_owned()),
        ]);
        let sheet_pins = HashMap::from([
            ((1, 1), (vec!["/PIN_NET".to_owned()], false)),
            ((2, 2), (vec!["/BUS_NET".to_owned()], true)),
        ]);
        let labeled = labeled_nets_in(&tree, &ones, &sheet_pins);
        assert!(labeled.contains("/Sub/RST*"));
        assert!(labeled.contains("/Net-(U1-Pad1)"));
        assert!(labeled.contains("GND_C"));
        assert!(labeled.contains("GND_D"));
        assert!(labeled.contains("/PIN_NET"));
        assert!(!labeled.contains("FAKE_E"));
        assert!(!labeled.contains("/Net-(U1-Pad2)"));
        assert!(!labeled.contains("/BUS_NET"));
    }

/// Split a bus group's inner member list on whitespace or unquoted commas, honoring quoted
/// strings and backslash-escaped characters, and rejecting literal unformatted nested `{...}`.
fn split_bus_members(inside: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut brace_depth = 0usize;
    let mut chars = inside.chars();
    while let Some(c) = chars.next() {
        if in_quotes {
            match c {
                '\\' => cur.push(chars.next()?),
                '"' => in_quotes = false,
                _ => cur.push(c),
            }
            continue;
        }
        match c {
            '\\' => cur.push(chars.next().unwrap_or('\\')),
            '"' => in_quotes = true,
            '{' => {
                if brace_depth == 0 && !cur.ends_with(['~', '^', '_', '$']) {
                    return None;
                }
                brace_depth += 1;
                cur.push('{');
            }
            '}' => {
                brace_depth = brace_depth.checked_sub(1)?;
                cur.push('}');
            }
            ',' if brace_depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c if c.is_whitespace() && brace_depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if in_quotes || brace_depth != 0 {
        return None;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    (!out.is_empty()).then_some(out)
}

/// Split a KiCad bus group (`PREFIX{MEMBERS}` or `{MEMBERS}`) into its unquoted/unescaped prefix
/// and member list, matching `NET_SETTINGS::ParseBusGroup` (`net_settings.cpp:1752-1835`):
/// preserves markup braces (`~{...}`, `^{...}`, `_{...}`) in the prefix, handles quoted prefixes
/// and `\ ` escaped spaces, and rejects unescaped spaces or `[`/`]` in the prefix.
pub(super) fn bus_group(bus: &str) -> Option<(String, &str)> {
    let trimmed = bus.trim();
    if !trimmed.ends_with('}') {
        return None;
    }
    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let len = chars.len();
    let is_escaped = |idx: usize| -> bool {
        let mut bs = 0usize;
        let mut k = idx;
        while k > 0 && chars[k - 1].1 == '\\' {
            bs += 1;
            k -= 1;
        }
        bs % 2 == 1
    };
    let mut prefix = String::new();
    let mut in_quotes = false;
    let mut brace_nesting = 0usize;
    let mut i = 0usize;
    let mut open_byte = None;

    while i < len {
        let (byte_idx, c) = chars[i];
        if c == '"' && !is_escaped(i) {
            in_quotes = !in_quotes;
            i += 1;
            continue;
        }
        if in_quotes {
            if c == '\\' && i + 1 < len {
                prefix.push(chars[i + 1].1);
                i += 2;
            } else {
                prefix.push(c);
                i += 1;
            }
            continue;
        }
        if c == '{' {
            if i > 0 && matches!(chars[i - 1].1, '^' | '_' | '~' | '$') {
                brace_nesting += 1;
                prefix.push('{');
                i += 1;
                continue;
            }
            open_byte = Some(byte_idx);
            break;
        }
        if c == '}' {
            brace_nesting = brace_nesting.checked_sub(1)?;
            prefix.push('}');
            i += 1;
            continue;
        }
        if c == '\\' && i + 1 < len && chars[i + 1].1 == ' ' {
            prefix.push(' ');
            i += 2;
            continue;
        }
        if c == ' ' || c == '[' || c == ']' {
            return None;
        }
        prefix.push(c);
        i += 1;
    }

    let open = open_byte?;
    if in_quotes || brace_nesting != 0 {
        return None;
    }
    let inside = &trimmed[open + 1..trimmed.len() - 1];
    split_bus_members(inside)?;
    Some((prefix.trim_end_matches([':', '.']).to_owned(), inside))
}

/// The nets in a bus: `D[0..3]`, `{SCL SDA}`, `USB{DP DM}` (its nets are `USB.DP` and `USB.DM`) or
/// a group with an alias in it. Any other name has none.
pub(crate) fn members(bus: &str, aliases: &HashMap<String, Vec<String>>) -> Vec<String> {
    // A member of a bus alias can itself be a vector or another group.
    // Bound both nesting and total work, including empty or cyclic groups.
    fn expand(bus: &str, aliases: &HashMap<String, Vec<String>>, depth: usize, budget: &mut usize) -> Option<Vec<String>> {
        if depth > 32 {
            return None;
        }
        *budget = budget.checked_sub(1)?;
        let Some((prefix, inside)) = bus_group(bus) else {
            let names = vector(bus).unwrap_or_else(|| vec![bus.to_owned()]);
            *budget = budget.checked_sub(names.len())?;
            return Some(names);
        };
        let mut out = Vec::new();
        for name in split_bus_members(inside)? {
            if let Some(names) = aliases.get(&name) {
                for member in names {
                    out.extend(expand(member, aliases, depth + 1, budget)?);
                }
            } else {
                out.extend(expand(&name, aliases, depth + 1, budget)?);
            }
        }
        if !prefix.is_empty() {
            for net in &mut out {
                *net = format!("{prefix}.{net}");
            }
        }
        Some(out)
    }
    if bus_group(bus).is_none() {
        return vector(bus).unwrap_or_default();
    }
    expand(bus, aliases, 0, &mut 65536).unwrap_or_default()
}

#[test]
fn nested_bus_aliases_and_cycles() {
    let aliases = HashMap::from([
        ("DATA".into(), vec!["D[0..1]".into(), "CK".into()]),
        ("LINK".into(), vec!["{DATA}".into(), "EN".into()]),
        ("LOOP".into(), vec!["{LOOP}".into()]),
    ]);
    assert_eq!(members("PORT:{LINK}", &aliases), ["PORT.D0", "PORT.D1", "PORT.CK", "PORT.EN"]);
    assert!(members("{LOOP}", &aliases).is_empty());
}

fn vector(name: &str) -> Option<Vec<String>> {
    // Matches KiCad `NET_SETTINGS::ParseBusVector` (`common/project/net_settings.cpp:1530-1735`).
    let chars: Vec<char> = name.chars().collect();
    let len = chars.len();
    let mut prefix = String::with_capacity(name.len());
    let mut i = 0usize;
    let mut in_quotes = false;
    let mut brace_nesting = 0usize;
    let mut fmt_wraps_name = false;

    let is_escaped = |idx: usize| -> bool {
        let mut bs = 0usize;
        let mut k = idx;
        while k > 0 && chars[k - 1] == '\\' {
            bs += 1;
            k -= 1;
        }
        bs % 2 == 1
    };
    let is_markup = |c: char| matches!(c, '^' | '_' | '~');

    let mut found_bracket = false;
    while i < len {
        let c = chars[i];
        if c == '"' && !is_escaped(i) {
            in_quotes = !in_quotes;
            i += 1;
            continue;
        }
        if in_quotes {
            if c == '\\' && i + 1 < len {
                prefix.push(chars[i + 1]);
                i += 2;
            } else {
                prefix.push(c);
                i += 1;
            }
            continue;
        }
        if c == '{' {
            if i > 0 && is_markup(chars[i - 1]) {
                brace_nesting += 1;
                prefix.push('{');
                i += 1;
                continue;
            }
            return None;
        }
        if c == '}' {
            brace_nesting = brace_nesting.checked_sub(1)?;
            prefix.push('}');
            i += 1;
            continue;
        }
        if c == '\\' && i + 1 < len && chars[i + 1] == ' ' {
            prefix.push(' ');
            i += 2;
            continue;
        }
        if c == ' ' || c == ']' {
            return None;
        }
        if c == '[' {
            if brace_nesting > 0
                && let Some(fmt_start) = prefix.rfind('{')
                && prefix[..fmt_start].chars().next_back().is_some_and(is_markup)
            {
                if fmt_start == prefix.len() - 1 {
                    // `{` immediately precedes `[` (e.g. `D_{[01..02]}`): formatting decorates
                    // only the range indices, not the expanded signal name.
                    prefix.truncate(fmt_start - 1);
                } else {
                    // Name characters exist between `{` and `[` (e.g. `~{BE[0..1]}`): formatting
                    // wraps the signal name.
                    fmt_wraps_name = true;
                }
            }
            found_bracket = true;
            break;
        }
        prefix.push(c);
        i += 1;
    }
    if !found_bracket || in_quotes {
        return None;
    }
    i += 1; // skip '['
    let a_start = i;
    while i < len && chars[i].is_ascii_digit() {
        i += 1;
    }
    if i == a_start || i + 1 >= len || chars[i] != '.' || chars[i + 1] != '.' {
        return None;
    }
    let a_str: String = chars[a_start..i].iter().collect();
    i += 2; // skip ".."
    let b_start = i;
    while i < len && chars[i].is_ascii_digit() {
        i += 1;
    }
    if i == b_start || i >= len || chars[i] != ']' {
        return None;
    }
    let b_str: String = chars[b_start..i].iter().collect();
    i += 1; // skip ']'

    let mut suffix = String::new();
    while i < len {
        let c = chars[i];
        if c == '}' {
            brace_nesting = brace_nesting.checked_sub(1)?;
            if fmt_wraps_name {
                suffix.push('}');
            }
        } else if matches!(c, '+' | '-' | 'P' | 'N') {
            suffix.push(c);
        } else {
            return None;
        }
        i += 1;
    }
    if brace_nesting != 0 {
        return None;
    }
    let (a, b): (u32, u32) = (a_str.parse().ok()?, b_str.parse().ok()?);
    // KiCad rejects single-element ranges (`D[2..2]`) and caps huge mistyped ranges.
    if a == b || a.abs_diff(b) >= 4096 {
        return None;
    }
    // `common/project/net_settings.cpp:1643-1672`: preserve zero-padding width from either endpoint.
    let padded = (a_str.len() > 1 && a_str.starts_with('0'))
        || (b_str.len() > 1 && b_str.starts_with('0'));
    let width = if padded {
        a_str.len().max(b_str.len())
    } else {
        0
    };
    Some(
        (a.min(b)..=a.max(b))
            .map(|n| {
                if width > 0 {
                    format!("{prefix}{n:0>width$}{suffix}")
                } else {
                    format!("{prefix}{n}{suffix}")
                }
            })
            .collect(),
    )
}

#[test]
fn vector_rejects_equal_endpoints_and_preserves_zero_padding() {
    assert_eq!(vector("D[2..2]"), None);
    assert_eq!(
        vector("D[03..1]").unwrap(),
        vec!["D01", "D02", "D03"]
    );
    assert_eq!(
        vector("D[1..03]").unwrap(),
        vec!["D01", "D02", "D03"]
    );
    assert_eq!(
        vector("D[0..2]").unwrap(),
        vec!["D0", "D1", "D2"]
    );
    assert_eq!(
        vector("D[00..2]").unwrap(),
        vec!["D00", "D01", "D02"]
    );
}

#[test]
fn bus_group_handles_quotes_escaped_spaces_and_rejects_invalid_prefixes() {
    let aliases = HashMap::new();
    assert_eq!(
        members(r#""Data Bus"{D[0..1]}"#, &aliases),
        vec!["Data Bus.D0", "Data Bus.D1"]
    );
    assert_eq!(
        members(r#"Data\ Bus{D[0..1]}"#, &aliases),
        vec!["Data Bus.D0", "Data Bus.D1"]
    );
    assert!(members("Data Bus{D[0..1]}", &aliases).is_empty());
    assert!(members("D[0..1]{A B}", &aliases).is_empty());
}

#[test]
fn vector_handles_markup_and_strict_suffixes() {
    assert_eq!(vector("D_{[01..02]}").unwrap(), vec!["D01", "D02"]);
    assert_eq!(vector("D^{[0..1]}").unwrap(), vec!["D0", "D1"]);
    assert_eq!(vector("~{BE[0..1]}").unwrap(), vec!["~{BE0}", "~{BE1}"]);
    assert_eq!(vector("I^{2}C[0..1]").unwrap(), vec!["I^{2}C0", "I^{2}C1"]);
    assert_eq!(vector("D[0..1]+").unwrap(), vec!["D0+", "D1+"]);
    assert_eq!(vector("D[0..1]-").unwrap(), vec!["D0-", "D1-"]);
    assert_eq!(vector("D[0..1]P").unwrap(), vec!["D0P", "D1P"]);
    assert_eq!(vector("D[0..1]N").unwrap(), vec!["D0N", "D1N"]);
    assert_eq!(vector(r#"D\ [0..1]"#).unwrap(), vec!["D 0", "D 1"]);
    assert_eq!(vector(r#""D "[0..1]"#).unwrap(), vec!["D 0", "D 1"]);
    assert_eq!(vector("D[0..1]junk"), None);
    assert_eq!(vector("D[0..1][2..3]"), None);
    assert_eq!(vector("~{BE[0..1]"), None);
    assert_eq!(vector("D[0..1]}"), None);
    assert_eq!(vector("D [0..1]"), None);
    assert_eq!(vector("D{X}[0..1]"), None);
}

/// The pattern for all the nets of a bus.
fn of_bus(name: &str) -> String {
    if let Some((prefix, _)) = bus_group(name) {
        return format!("{prefix}.*");
    }
    match name.find('[') {
        Some(i) => format!("{}*", &name[..i]),
        None => name.to_owned(),
    }
}
#[test]
fn a_bus_has_one_pattern() {
    assert_eq!(
        ["/D[0..7]", "/a/USB{DP DM}", "/M.2/PCIe_{C1x1}{PCIe}", "/M.2/PCIe_{C1x1}.~{CLKREQ}", "/X"].map(of_bus),
        ["/D*", "/a/USB.*", "/M.2/PCIe_{C1x1}.*", "/M.2/PCIe_{C1x1}.~{CLKREQ}", "/X"]
    );
}

/// Align a parent bus's resolved members onto a child sheet pin's bus syntax, matching KiCad 17.4
/// `CONN_BUS::Align` (`connectivity/conn_bus.h:191-197`, `conn_bus.cpp:122-152, 305-337`):
/// - Group-to-group (`bus_group` on both): match ONLY by member name after stripping only the
///   outer group prefix (never by ordinal); unmatched child members keep their child-sheet names.
/// - Otherwise (vector-to-vector, vector-to-group, group-to-vector): pair by ordinal up to the
///   shorter length (`vector()` already sorts ranges ascending).
pub(super) fn align_bus_members(
    parent_bus: &str,
    pin_bus: &str,
    parent_resolved: &[(String, String)],
    aliases: &HashMap<String, Vec<String>>,
) -> HashMap<String, String> {
    let pin_members = members(pin_bus, aliases);
    let mut out = HashMap::new();
    if let (Some((p_prefix, _)), Some((c_prefix, _))) = (bus_group(parent_bus), bus_group(pin_bus)) {
        let strip_outer = |full: &str, prefix: &str| -> String {
            if prefix.is_empty() {
                full.to_owned()
            } else {
                full.strip_prefix(prefix)
                    .and_then(|s| s.strip_prefix('.'))
                    .unwrap_or(full)
                    .to_owned()
            }
        };
        let parent_by_rel: HashMap<String, &String> = parent_resolved
            .iter()
            .map(|(local, resolved)| (strip_outer(local, &p_prefix), resolved))
            .collect();
        for c_local in pin_members {
            let rel = strip_outer(&c_local, &c_prefix);
            if let Some(resolved) = parent_by_rel.get(&rel) {
                out.insert(c_local, (*resolved).clone());
            }
        }
    } else {
        for ((_, resolved), c_local) in parent_resolved.iter().zip(pin_members) {
            out.insert(c_local, resolved.clone());
        }
    }
    out
}

/// What the netlist calls the copy `here` of a sheet.
fn name_of_copy(netlist: &Sexpr, here: &str) -> Option<String> {
    // Without the root's UUID, which the netlist leaves out.
    let Some((_, place)) = here.trim_matches('/').split_once('/') else { return Some("/".into()) };
    let said = |p: &Sexpr, key: &str| p.get(key).map(|n| n.arg(0)).filter(|n| !n.is_empty());
    let at = |p: &&Sexpr| said(p, "tstamps").is_some_and(|t| t.trim_matches('/') == place);
    let sheets = netlist.get("design").into_iter().flat_map(|d| d.all("sheet"));
    let parts = netlist.get("components").into_iter().flat_map(|c| c.all("comp")).filter_map(|c| c.get("sheetpath"));
    sheets.filter(at).find_map(|s| said(s, "name")).or_else(|| parts.filter(at).find_map(|p| said(p, "names")))
}

/// Which label "Unfold from Bus" lists the nets of, as in KiCad 17.4 (`conn_rows.cpp:188-225`,
/// `conn_facade.cpp:419-421`): the bus's own here if it is of the same kind (vector or group) as `schema`, the one
/// that names the bus in the whole project.
fn unfold_bus_syntax<'a>(own: &'a str, schema: &'a str) -> &'a str {
    if bus_group(own).is_some() == bus_group(schema).is_some() { own } else { schema }
}

/// The name of the copy `here`, its path, and what everything on it is called, by all sheets of the project: `current`
/// as it is now, the open ones `beside` it, and the rest from the disk. Without `here` it is the copy that has the
/// references and units that `current` has itself, or else the first. `None` for a sheet that is alone, or whose project
/// cannot be read. `aliases` are those of all sheets.
#[allow(clippy::too_many_arguments)]
fn names_in_project(
    root: &Path,
    current: Option<(&Path, &Sexpr)>,
    project_name: &str,
    here: Option<&str>,
    listed: &HashSet<&str>,
    by_pin: Option<&PinNets>,
    beside: &[OpenSheet],
    aliases: &HashMap<String, Vec<String>>,
    sources: &mut Vec<(PathBuf, Option<Stamp>)>,
    parsed_cache: &mut HashMap<PathBuf, CachedSheet>,
) -> Option<(String, String, SheetNames)> {
    let target_key = here.map(|h| h.trim_matches('/')).filter(|k| !k.is_empty());
    let is_nested = target_key.is_some_and(|k| k.contains('/'));
    let real = |p: &Path| agents::canonical_path(p).unwrap_or_else(|_| p.to_owned());
    if !is_nested && current.is_some_and(|(file, t)| t.all("sheet").next().is_none() && real(file) == real(root)) {
        // Flat single-root top sheet with no child sheets needs no hierarchy walk; any non-empty
        // `top_level_sheets` table can register additional top sheets alongside the implicit root.
        let has_top_table = fs::read(root.with_extension("kicad_pro"))
            .ok()
            .and_then(|b| super::jsonc::parse(&b).ok())
            .and_then(|v| v["schematic"]["top_level_sheets"].as_array().map(|a| !a.is_empty()))
            .unwrap_or(false);
        if !has_top_table {
            return None;
        }
    }
    let current_canon = current.map(|(p, _)| real(p));
    let mut parsed: HashMap<PathBuf, std::sync::Arc<Sexpr>> = HashMap::new();
    let mut stubs: HashMap<PathBuf, Sexpr> = HashMap::new();
    if let (Some(canon), Some((_, tree))) = (&current_canon, current) {
        stubs.insert(canon.clone(), hierarchy_stub(tree));
        parsed.insert(canon.clone(), std::sync::Arc::new(for_names(tree)));
    }
    let mut read_sheet = |path: &Path| -> Result<Sexpr, String> {
        let canon = real(path);
        if let Some(stub) = stubs.get(&canon) {
            return Ok(stub.clone());
        }
        let (cache_key, text_fn): (ParsedKey, Option<&OpenSheet>) = match beside.iter().find(|s| s.path == canon) {
            Some(open) => (ParsedKey::Open(open.origin.handle(), open.revision), Some(open)),
            None => {
                let stamp = Stamp::of(&canon);
                sources.push((canon.clone(), stamp.clone()));
                (ParsedKey::Disk(stamp), None)
            }
        };
        if let Some(cached) = parsed_cache.get(&canon)
            && cached.key == cache_key
        {
            parsed.insert(canon.clone(), std::sync::Arc::clone(&cached.tree));
            stubs.insert(canon, cached.stub.clone());
            return Ok(cached.stub.clone());
        }
        let text = match text_fn {
            Some(open) => open
                .origin
                .text()
                .ok()
                .and_then(|t| String::from_utf8(t).ok())
                .ok_or_else(|| format!("unreadable open sheet {}", path.display()))?,
            None => fs::read_to_string(&canon).map_err(|e| e.to_string())?,
        };
        let whole = sexpr::parse(&text).map_err(|e| format!("{e:?}"))?;
        let stub = hierarchy_stub(&whole);
        let tree = std::sync::Arc::new(for_names(&whole));
        parsed_cache.insert(
            canon.clone(),
            CachedSheet {
                key: cache_key,
                tree: std::sync::Arc::clone(&tree),
                stub: stub.clone(),
            },
        );
        parsed.insert(canon.clone(), tree);
        stubs.insert(canon, stub.clone());
        Ok(stub)
    };
    let Ok(htree) = crate::editors::schematic_hierarchy::HierarchyTree::read(root, &mut read_sheet)
    else {
        return None;
    };
    let target = match target_key {
        Some(key) => htree
            .nodes
            .iter()
            .find(|n| !n.looped && htree.kicad_instance_path(n).trim_matches('/') == key),
        None => current_canon.as_ref().zip(current).and_then(|(cc, (_, own))| {
            let shown = |n: &&crate::editors::schematic_hierarchy::SheetNode| {
                let path = htree.kicad_instance_path(n);
                let same = |s: &&Sexpr| instances::reference_unit(s, project_name, Some(&path)).is_some_and(|(reference, unit)| {
                    reference == update_pcb::said(s, "Reference") && unit.is_none_or(|u| s.get("unit").map_or(Ok(1), |n| n.arg(0).parse()) == Ok(u))
                });
                std::cmp::Reverse(own.all("symbol").filter(same).count())
            };
            htree.nodes.iter().filter(|n| !n.looped && real(&n.file) == *cc).min_by_key(shown)
        }),
    };
    let Some(target) = target else {
        return None;
    };
    let mut copies = SheetCopies::new();
    for node in htree.nodes.iter().filter(|n| !n.looped) {
        let Some(base_tree) = parsed.get(&real(&node.file)) else {
            continue;
        };
        let cur_here = htree.kicad_instance_path(node);
        let mut tree = std::sync::Arc::clone(base_tree);
        if needs_only_this_copy(base_tree.as_ref(), project_name, Some(&cur_here)) {
            only_this_copy(std::sync::Arc::make_mut(&mut tree), project_name, Some(&cur_here));
        }
        if let Ok(sheet) = SheetConnectivity::with_pin_nets(node.file.clone(), project_name.to_owned(), &tree, Some(&cur_here), by_pin) {
            copies.insert(node.instance_path.clone(), SheetCopy::new(net_names::sheet_path(&htree, &node.instance_path), node.depth, tree, sheet));
        }
    }
    let on_it = net_names::names(&copies, aliases, listed).remove(&target.instance_path)?;
    Some((net_names::sheet_path(&htree, &target.instance_path), htree.kicad_instance_path(target), on_it))
}

/// What a sheet's net names were looked up for, to tell whether they were already.
#[derive(Clone, PartialEq)]
pub struct NetsKey(u64, Key);

impl NetsKey {
    /// Whether both are for the same sheet at the same revision, shown as the same copy in the same project.
    pub(crate) fn same_sheet(&self, other: &Self) -> bool {
        let of = |k: &Self| (k.0, k.1.0, k.1.1.clone(), k.1.4.clone());
        of(self) == of(other)
    }
}

/// Looks up the names of the nets on a sheet on another thread. The document is only held for as long as it
/// takes to write out its text: all else is read from copies, while the person and agents go on.
pub struct NetsReader {
    pub(super) doc: Doc,
}
/// How many of the next lookups fail, to test what is done then.
#[cfg(test)]
static FAIL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// The same for the Net Navigator's list.
#[cfg(test)]
pub(super) static FAIL_TREE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// How many open sheets were copied for lookups.
#[cfg(test)]
static COPIES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

impl NetsReader {
    #[cfg(test)]
    pub(crate) fn fail() -> &'static std::sync::atomic::AtomicU32 {
        &FAIL
    }
    #[cfg(test)]
    pub(crate) fn fail_tree() -> &'static std::sync::atomic::AtomicU32 {
        &FAIL_TREE
    }
    pub(super) fn new(of: &Doc) -> Self {
        let mut doc = Doc::default();
        doc.h = of.h;
        doc.view = of.view.clone();
        doc.kind = of.kind;
        doc.rev = of.rev;
        doc.items = of.items.clone();
        doc.ids = of.ids.clone();
        doc.index = of.index.clone();
        doc.stable = of.stable.clone();
        doc.strings = of.strings.clone();
        doc.project = of.project.clone();
        doc.folder = of.folder.clone();
        doc.file = of.file.clone();
        doc.here = of.here.clone();
        doc.place = of.place.clone();
        doc.sheet_nets = of.sheet_nets.clone();
        Self { doc }
    }
    /// `None` when a sheet changed meanwhile, so that the names may be of neither state.
    pub fn read(mut self) -> R<Option<Self>> {
        #[cfg(test)]
        {
            use std::sync::atomic::Ordering::SeqCst;
            if FAIL.fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok() {
                return Err("made to fail".into());
            }
        }
        library()?;
        let doc = &mut self.doc;
        let (key, file, beside, text) = {
            let _turn = agents::background();
            if doc.current()? != doc.rev {
                return Ok(None);
            }
            let (key, file, beside) = doc.nets_key();
            if doc.nets_known(&key) {
                return Ok(Some(self));
            }
            (key, file, beside, doc.written_out()?)
        };
        let own = fill::Copy::open(&decode_snapshot(text)?.into_bytes())?;
        // Of the open sheets, those of the project are enough, as far as it is known.
        let mut only = Some(&doc.sheet_nets).filter(|n| n.rooted).map(|n| n.reached.clone());
        loop {
            let (mut read, mut copies, mut left_out) = (vec![], vec![], vec![]);
            for sheet in &beside {
                if only.as_ref().is_some_and(|only| !only.contains(&sheet.path)) {
                    left_out.push(&sheet.path);
                    continue;
                }
                #[cfg(test)]
                COPIES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let copy = fill::Copy::open(&decode_snapshot(sheet.origin.text()?)?.into_bytes())?;
                read.push(OpenSheet { path: sheet.path.clone(), origin: sheet.origin.clone(), revision: sheet.revision, read_as: Some(copy.handle()) });
                copies.push(copy);
            }
            let live = std::mem::replace(&mut doc.h, own.handle());
            let found = doc.nets_for(key.clone(), file.clone(), read).map(|_| ());
            doc.h = live;
            found?;
            let now = &doc.sheet_nets;
            if left_out.is_empty() || now.rooted && !left_out.iter().any(|p| now.reached.contains(*p)) {
                break;
            }
            // The project has got another sheet, which was read from disk now: once more with all of them.
            only = None;
            doc.sheet_nets = Default::default();
        }
        let _turn = agents::background();
        let same = doc.current()? == doc.rev && doc.nets_wanted().is_none();
        Ok(same.then_some(self))
    }
    pub(super) fn install(&mut self, to: &mut Doc) -> bool {
        let same = std::sync::Arc::ptr_eq(&self.doc.view, &to.view) && (self.doc.rev, &self.doc.here, self.doc.shown_project_dir()) == (to.rev, &to.here, to.shown_project_dir());
        if same {
            to.sheet_nets = std::mem::take(&mut self.doc.sheet_nets);
        }
        same
    }
}

impl Doc {
    /// What the names on this sheet depend on, but for sheets in other folders, and the other open sheets.
    pub(super) fn nets_key(&self) -> (Key, PathBuf, Vec<OpenSheet>) {
        let file = self.folder.join(format!("{}.kicad_sch", self.project));
        let stamps = |dir: Option<&Path>| -> Vec<Option<Stamp>> {
            let files = dir.and_then(|d| d.read_dir().ok()).into_iter().flatten().flatten().map(|f| f.path());
            let mut files: Vec<_> = files.filter(|p| p.extension().is_some_and(|e| e == "kicad_sch")).collect();
            files.sort();
            files.iter().map(|p| Stamp::of(p)).collect()
        };
        // Names come through the other sheets, as they are on disk or in an editor.
        let mut around = stamps(Some(&self.folder));
        around.extend(stamps(self.folder.parent()));
        let beside = sheets_beside(&file);
        let open = beside.iter().map(|s| (s.path.clone(), s.origin.handle(), s.revision)).collect();
        ((self.rev, self.here.clone(), around, open, self.shown_project_dir().map(Path::to_owned)), file, beside)
    }
    fn nets_known(&self, key: &Key) -> bool {
        let known = &self.sheet_nets;
        let Some(was) = &known.key else { return false };
        // What is open of another project does not matter, unless it may be the one this sheet belongs to
        // and that was not found yet. Another version of the project can have the same name.
        let counts = |s: &&(PathBuf, u64, u64)| match &key.1 {
            Some((project, _)) => known.reached.contains(&s.0) || !known.rooted && s.0.file_stem().is_some_and(|n| n == project.as_str()),
            None => true,
        };
        // A sheet of the project can be in any folder.
        (was.0, &was.1, &was.4) == (key.0, &key.1, &key.4) && (known.settled || was.2 == key.2) && was.3.iter().filter(counts).eq(key.3.iter().filter(counts)) && !self.sheet_nets.sources.iter().any(|(p, was)| Stamp::of(p) != *was)
    }
    pub(super) fn nets_wanted(&self) -> Option<NetsKey> {
        if self.kind != KB_DOC_SCHEMATIC {
            return None;
        }
        let key = self.nets_key().0;
        (!self.nets_known(&key)).then_some(NetsKey(self.h, key))
    }
    pub(super) fn sheet_nets(&mut self) -> R<&SheetNets> {
        let (key, file, beside) = self.nets_key();
        self.nets_for(key, file, beside)
    }
    fn nets_for(&mut self, key: Key, file: PathBuf, beside: Vec<OpenSheet>) -> R<&SheetNets> {
        if !self.nets_known(&key) {
            let key = Some(key);
            let (file, own_tree, mut root) = review::sheet_now(self, file)?;
            let mut tree = own_tree.clone();
            // Before the netlist is made, so that a file which is written meanwhile is read again.
            let mut reached = HashSet::new();
            let mut sources = borrow_aliases(&mut tree, &file, &root, &beside, &mut reached);
            // KiCad opens a file that no sheet of the project refers to as a schematic of its own. The project has
            // other parts by the names of those in it.
            let left_over = !reached.contains(&file);
            if left_over {
                (tree, root) = (own_tree, file.clone());
                sources.extend(borrow_aliases(&mut tree, &file, &root, &beside, &mut reached));
            }
            let netlist = review::project_netlist(self, &file, &root, &beside);
            let raw_tree = tree.clone();
            let mut parsed_cache = self.sheet_nets.parsed_cache.clone();
            let (project, here) = self.copy();
            let pin_nets = netlist.as_ref().map(PinNets::of);
            let texts = |n: &Sexpr| n.items().iter().skip(1).map(Sexpr::text).collect::<Vec<_>>();
            let aliases: HashMap<String, Vec<String>> = tree.all("bus_alias").filter_map(|a| Some((a.arg(0), texts(a.get("members")?)))).collect();
            let all: Vec<String> = netlist.as_ref().and_then(|n| n.get("nets")).into_iter().flat_map(|n| n.all("net")).filter_map(|n| n.get("name")).map(|n| n.arg(0)).filter(|n| !n.is_empty()).collect();
            let listed: HashSet<&str> = all.iter().map(String::as_str).collect();
            let current = Some((&*file, &raw_tree));
            let in_project = names_in_project(&root, current, project, here, &listed, pin_nets.as_ref(), &beside, &aliases, &mut sources, &mut parsed_cache);
            // The items are those of the copy that the names are for.
            let itself = || (root == file).then(|| tree.get("uuid").map(|u| format!("/{}", u.arg(0)))).flatten();
            let copy = here.map(str::to_owned).or_else(|| in_project.as_ref().map(|p| p.1.clone())).or_else(itself);
            only_this_copy(&mut tree, project, copy.as_deref());
            let sheet = SheetConnectivity::with_pin_nets(file.clone(), self.project.clone(), &tree, copy.as_deref(), pin_nets.as_ref())?;
            let (sheet_path, names) = in_project.map(|p| (p.0, p.2)).unwrap_or_else(|| {
                let named = netlist.as_ref().and_then(|n| name_of_copy(n, here?)).unwrap_or_else(|| "/".into());
                let copy = SheetCopy::new(named.clone(), 0, std::sync::Arc::new(tree.clone()), sheet.clone());
                let names = net_names::names(&HashMap::from([("/".to_owned(), copy)]), &aliases, &listed).remove("/").unwrap_or_default();
                (named, names)
            });
            let rooted = !left_over && reached.contains(&file) && reached.iter().any(|p| p.file_stem().is_some_and(|n| n == project));
            let settled = rooted && (root != file || file.with_extension("kicad_pro").is_file());
            let mut found = SheetNets { key, copy, sources, reached, rooted, settled, parsed_cache, all, ..Default::default() };
            if let Some(pin_nets) = pin_nets {
                found.of_pins = pin_nets;
            }
            let ones = names.of_items(&sheet);
            let mut parts: HashMap<&str, HashSet<&String>> = HashMap::new();
            for (net, on) in &sheet.net_symbols {
                parts.entry(names.nets.get(net).unwrap_or(net)).or_default().extend(on);
            }
            self.find_buses(&tree, &ones, names.buses, &aliases, &mut found);
            found.labeled_nets = labeled_nets_in(&tree, &ones, &found.sheet_pins);
            for sym in tree.all("symbol") {
                if super::quick_edits::is_power_symbol(&tree, sym)
                    && let Some(u) = sym.get("uuid").map(|u| u.arg(0))
                    && let Some(id) = uuid_words(&u).and_then(|k| self.stable.get(&k)).copied()
                {
                    found.power_owners.insert(id);
                }
            }
            for entry in tree.all("bus_entry") {
                if let Some(u) = entry.get("uuid").map(|u| u.arg(0))
                    && let Some(id) = uuid_words(&u).and_then(|k| self.stable.get(&k)).copied()
                {
                    found.bus_entries.insert(id);
                }
            }
            for (uuid, net) in ones {
                let Some(id) = uuid_words(uuid).and_then(|k| self.stable.get(&k)).copied() else { continue };
                // A sheet's frame touches as many nets as it has pins.
                if self.get(id).is_ok_and(|t| t.kind != KB_ITEM_SHEET) {
                    found.of.insert(id, net.to_owned());
                    found.items.entry(net.to_owned()).or_default().push(id);
                }
            }
            for net in found.items.keys() {
                found.pins.insert(net.clone(), parts.get(net.as_str()).map_or(0, HashSet::len));
            }
            self.sheet_nets = std::sync::Arc::new(found);
        }
        Ok(&self.sheet_nets)
    }
    /// The reference of a symbol on the copy of the sheet that its nets are for.
    fn part_with_nets(&mut self, symbol: &Sexpr) -> R<String> {
        let copy = self.sheet_nets()?.copy.clone();
        let own = instances::nearest_reference_unit(symbol, self.copy().0, copy.as_deref());
        Ok(own.map_or_else(|| update_pcb::said(symbol, "Reference"), |o| o.0))
    }
    pub(super) fn class_net(&mut self, id: u64) -> R<Option<String>> {
        let t = if pieces::is_piece(id) { self.raw(id)? } else { self.get(id)? };
        if self.kind != KB_DOC_SCHEMATIC {
            let net = matches!(t.kind, KB_ITEM_PAD | KB_ITEM_TRACK | KB_ITEM_VIA | KB_ITEM_ZONE | KB_ITEM_GRAPHIC).then(|| self.text_at(t.net_off, t.net_len)).transpose()?;
            return Ok(net.filter(|n| !n.is_empty()).map(str::to_owned));
        }
        if t.kind == KB_ITEM_SHEET {
            return Ok(None);
        }
        if t.kind == KB_ITEM_SYMBOL {
            let nets = self.sheet_nets()?;
            return Ok(nets.power_owners.contains(&id).then(|| nets.of.get(&id).cloned()).flatten());
        }
        if t.kind == KB_ITEM_FIELD {
            let owner = self.owner(id)?;
            let nets = self.sheet_nets()?;
            return Ok(nets.power_owners.contains(&owner).then(|| nets.of.get(&owner).cloned()).flatten());
        }
        if t.kind == KB_ITEM_PIN {
            let (number, owner) = (self.text_at(t.name_off, t.name_len)?.to_owned(), self.owner(id)?);
            let symbol = self.node_of(owner)?;
            let part = self.part_with_nets(&symbol)?;
            let uuid = symbol.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
            let nets = self.sheet_nets()?;
            // The netlist leaves out power symbols, which have one pin.
            let power = || nets.of.get(&owner).filter(|_| part.starts_with('#')).cloned();
            return Ok(nets.of_pins.get(nets.copy.as_deref(), &uuid, &part, &number).cloned().or_else(power));
        }
        let nets = self.sheet_nets()?;
        if let Some(i) = nets.buses.iter().position(|b| b.0.contains(&id)) {
            return Ok(Some(of_bus(&nets.bus_names[i][0])));
        }
        if t.kind == KB_ITEM_SHEET_PIN {
            return Ok(nets.sheet_pins.get(&(t.uuid_hi, t.uuid_lo)).filter(|p| !p.1).and_then(|p| p.0.first().cloned()));
        }
        Ok(nets.of.get(&id).or_else(|| nets.entries.iter().find(|e| e.0 == id).map(|e| &e.1)).cloned())
    }
    /// Exact bus/labeled/local-name classification of a schematic item for Create Bus Alias,
    /// before `class_net` flattens buses into wildcard patterns.
    pub(super) fn bus_alias_item(&mut self, id: u64) -> R<Option<BusAliasItem>> {
        if self.kind != KB_DOC_SCHEMATIC {
            return Ok(None);
        }
        let t = if pieces::is_piece(id) { self.raw(id)? } else { self.get(id)? };
        if matches!(t.kind, KB_ITEM_SYMBOL | KB_ITEM_SHEET | KB_ITEM_FIELD | KB_ITEM_TEXT | KB_ITEM_IMAGE) {
            return Ok(None);
        }
        let local_of = |net: &str| net.rsplit('/').next().unwrap_or(net).to_owned();
        if t.kind == KB_ITEM_PIN {
            let (number, owner) = (self.text_at(t.name_off, t.name_len)?.to_owned(), self.owner(id)?);
            let symbol = self.node_of(owner)?;
            let part = self.part_with_nets(&symbol)?;
            let uuid = symbol.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
            let nets = self.sheet_nets()?;
            let power = || nets.of.get(&owner).filter(|_| nets.power_owners.contains(&owner)).cloned();
            let net = nets.of_pins.get(nets.copy.as_deref(), &uuid, &part, &number).cloned().or_else(power);
            return Ok(Some(match net {
                Some(n) if nets.labeled_nets.contains(&n) => BusAliasItem::Labeled(local_of(&n)),
                _ => BusAliasItem::Unlabeled,
            }));
        }
        let standalone_label = if t.kind == KB_ITEM_LABEL {
            self.node_of(id).ok().map(|n| n.arg(0))
        } else {
            None
        };
        let nets = self.sheet_nets()?;
        if t.kind == KB_ITEM_BUS || nets.buses.iter().any(|b| b.0.contains(&id)) {
            return Ok(Some(BusAliasItem::Bus));
        }
        if t.kind == KB_ITEM_SHEET_PIN {
            return Ok(Some(match nets.sheet_pins.get(&(t.uuid_hi, t.uuid_lo)) {
                Some((_, true)) => BusAliasItem::Bus,
                Some((v, false)) => match v.first() {
                    Some(n) => BusAliasItem::Labeled(local_of(n)),
                    None => BusAliasItem::Unlabeled,
                },
                None => BusAliasItem::Unlabeled,
            }));
        }
        if matches!(t.kind, KB_ITEM_WIRE | KB_ITEM_JUNCTION | KB_ITEM_LABEL)
            || nets.bus_entries.contains(&id)
        {
            let net = nets
                .of
                .get(&id)
                .or_else(|| nets.entries.iter().find(|e| e.0 == id).map(|e| &e.1));
            return Ok(Some(match net {
                Some(n) if nets.labeled_nets.contains(n) => BusAliasItem::Labeled(local_of(n)),
                Some(_) => BusAliasItem::Unlabeled,
                None => match standalone_label.as_deref() {
                    Some(lbl) if is_bus_syntax(lbl) => BusAliasItem::Bus,
                    Some(lbl) if !lbl.trim().is_empty() => BusAliasItem::Labeled(lbl.to_owned()),
                    _ => BusAliasItem::Unlabeled,
                },
            }));
        }
        Ok(None)
    }
    /// Resolve the schematic highlight target (bus or scalar net) for an item under the cursor
    /// (`sch_editor_control.cpp:1228-1298`).
    pub(super) fn sch_highlight_target(&mut self, id: u64) -> R<Option<SchHighlightTarget>> {
        if self.kind != KB_DOC_SCHEMATIC {
            return Ok(None);
        }
        let t = if pieces::is_piece(id) { self.raw(id)? } else { self.get(id)? };
        {
            let nets = self.sheet_nets()?;
            if let Some(i) = nets.buses.iter().position(|b| b.0.contains(&id)) {
                let (key, display) = bus_highlight_key_and_display(i, &nets.bus_names);
                let raw = bus_raw_members_for_key(&key, &nets.buses, &nets.bus_names);
                let members = bus_expanded_members(&key, &raw, &nets.buses, &nets.bus_names);
                return Ok(Some(SchHighlightTarget::Bus { key, display, members }));
            }
            if t.kind == KB_ITEM_SHEET_PIN {
                if let Some(&i) = nets.bus_sheet_pins.get(&(t.uuid_hi, t.uuid_lo)) {
                    let (key, display) = bus_highlight_key_and_display(i, &nets.bus_names);
                    let raw = bus_raw_members_for_key(&key, &nets.buses, &nets.bus_names);
                    let members = bus_expanded_members(&key, &raw, &nets.buses, &nets.bus_names);
                    return Ok(Some(SchHighlightTarget::Bus { key, display, members }));
                }
            }
        }
        if !self.sheet_nets()?.bus_entries.contains(&id)
            && matches!(self.bus_alias_item(id)?, Some(BusAliasItem::Bus))
        {
            return Ok(None);
        }
        let Some(net) = self.class_net(id)?.filter(|n| !n.is_empty()) else {
            return Ok(None);
        };
        let nets = self.sheet_nets()?;
        let mut parent_buses = Vec::new();
        for (i, (_, bus_members)) in nets.buses.iter().enumerate() {
            if bus_members.iter().any(|m| m == &net) {
                let (key, _) = bus_highlight_key_and_display(i, &nets.bus_names);
                if !parent_buses.contains(&key) {
                    parent_buses.push(key);
                }
            }
        }
        Ok(Some(SchHighlightTarget::Scalar { net, parent_buses }))
    }
    /// Recompute the full schematic highlight key list (parent buses / expanded bus members)
    /// for a saved connection key against current `SheetNets` (`UpdateNetHighlighting`).
    pub(super) fn sch_highlight_nets_for(&mut self, conn: &str, bus_members: bool) -> R<Vec<String>> {
        if self.kind != KB_DOC_SCHEMATIC || conn.is_empty() {
            return Ok(vec![]);
        }
        let nets = self.sheet_nets()?;
        Ok(sch_highlight_nets_from_buses(conn, bus_members, &nets.buses, &nets.bus_names))
    }
    pub(super) fn all_nets(&mut self) -> R<Vec<String>> {
        let mut out: Vec<String> = if self.kind == KB_DOC_SCHEMATIC {
            let nets = self.sheet_nets()?;
            nets.all.iter().chain(nets.items.keys()).cloned().collect()
        } else {
            self.items.iter().filter(|t| t.net_len > 0).map(|t| self.text_at(t.net_off, t.net_len).map(str::to_owned)).collect::<R<_>>()?
        };
        out.sort();
        out.dedup();
        Ok(out)
    }
    /// As it was when the names were looked up last.
    pub(super) fn known_net(&self, id: u64) -> Option<String> {
        self.sheet_nets.of.get(&id).cloned()
    }
    pub(super) fn sheet_net(&mut self, id: u64) -> R<Option<String>> {
        Ok(self.sheet_nets()?.of.get(&id).cloned())
    }
    /// The nets of the buses, bus entries and class labels, by way of the wires they lead to.
    fn find_buses(&self, tree: &Sexpr, ones: &HashMap<&str, String>, mut names: HashMap<usize, net_names::BusNames>, aliases: &HashMap<String, Vec<String>>, found: &mut SheetNets) {
        let buses = sheet_buses::Buses::read(tree);
        let id = |uuid: &str| uuid_words(uuid).and_then(|k| self.stable.get(&k)).copied();
        for (i, (uuids, name)) in buses.named.into_iter().enumerate() {
            let mut ids: Vec<u64> = uuids.iter().filter_map(|u| id(u)).collect();
            let net_names::BusNames { schema, called, nets: inside } = names.remove(&i).unwrap_or_default();
            for (on, own) in buses.pieces.iter().filter(|p| p.0.iter().any(|u| uuids.contains(u))) {
                found.inside.push((on.iter().filter_map(|u| id(u)).collect(), members(&unfold_bus_syntax(own, &schema).replace("{slash}", "/"), aliases)));
            }
            let bus_idx = found.buses.len();
            // Pins are the ones that are not known as items.
            for pin in uuids.iter().filter(|u| id(u).is_none()).filter_map(|u| uuid_words(u)) {
                found.sheet_pins.insert(pin, (inside.clone(), true));
                found.bus_sheet_pins.insert(pin, bus_idx);
                if let Some(pid) = self.piece_named(pin) {
                    ids.push(pid);
                }
            }
            found.bus_names.push([called, name]);
            found.buses.push((ids, inside));
        }
        for (entry, wire) in buses.entries {
            found.entries.extend(id(&entry).zip(ones.get(wire.as_str()).cloned()));
        }
        for (pin, wire) in buses.pins {
            if let Some((pin, net)) = uuid_words(&pin).zip(ones.get(wire.as_str())) {
                found.sheet_pins.insert(pin, (vec![net.clone()], false));
            }
        }
        // A pin straight on a part's pin or another sheet's has no wire to ask.
        for pin in tree.all("sheet").flat_map(|s| s.all("pin")).filter_map(|p| p.get("uuid")).map(|u| u.arg(0)) {
            if let Some((pin, net)) = uuid_words(&pin).zip(ones.get(pin.as_str())) {
                found.sheet_pins.entry(pin).or_insert_with(|| (vec![net.clone()], false));
            }
        }
        for (line, class) in buses.flags {
            match (ones.get(line.as_str()), id(&line)) {
                (Some(net), _) => found.flags.push((net.clone(), class)),
                (None, Some(line)) => {
                    let nets = found.buses.iter().filter(|b| b.0.contains(&line)).flat_map(|b| b.1.clone()).collect::<Vec<_>>();
                    found.flags.extend(nets.into_iter().map(|net| (net, class.clone())));
                }
                _ => {}
            }
        }
    }
    /// The nets of this sheet, to be read once more only if something changed.
    pub(super) fn drawn_nets(&mut self) -> R<(&HashMap<u64, String>, &SheetNets)> {
        let nets = self.sheet_nets()?;
        Ok((&nets.of, nets))
    }
    pub(super) fn sheet_item_nets(&mut self) -> R<Vec<(String, String)>> {
        let nets = self.sheet_nets()?;
        let mut all: Vec<(u64, String)> = nets.of.iter().map(|(id, net)| (*id, net.clone())).chain(nets.entries.iter().cloned()).collect();
        for ((ids, _), names) in nets.buses.iter().zip(&nets.bus_names) {
            all.extend(ids.iter().flat_map(|id| names.iter().map(|n| (*id, n.clone()))));
        }
        all.into_iter().map(|(id, net)| Ok((self.uuid(id)?, net))).collect()
    }
    /// The nets of the project's pins, and which copy of the sheet the names are for.
    pub(super) fn nets_of_pins(&mut self) -> R<(String, PinNets)> {
        if self.kind != KB_DOC_SCHEMATIC {
            return Ok(Default::default());
        }
        let nets = self.sheet_nets()?;
        Ok((nets.copy.clone().unwrap_or_default(), nets.of_pins.clone()))
    }
    pub(super) fn sheet_net_items(&mut self, net: &str) -> R<Vec<u64>> {
        let nets = self.sheet_nets()?;
        if net.starts_with(SCH_BUS_KEY_PREFIX) {
            return Ok(bus_items_for_key(net, &nets.buses, &nets.bus_names));
        }
        let mut out = nets.items.get(net).cloned().unwrap_or_default();
        // A bus by its name.
        out.extend(nets.buses.iter().zip(&nets.bus_names).filter(|(_, names)| names[0] == net).flat_map(|(bus, _)| &bus.0));
        for (entry_id, entry_net) in &nets.entries {
            if entry_net == net {
                out.push(*entry_id);
            }
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }
    pub(super) fn sheet_net_list(&mut self) -> R<Vec<(String, usize)>> {
        let nets = self.sheet_nets()?;
        Ok(nets.items.keys().map(|n| (n.clone(), nets.pins.get(n).copied().unwrap_or(0))).collect())
    }
}

#[cfg(test)]
#[test]
fn bus_highlight_keys_never_collide_on_hash_names_and_union_disconnected_segments() {
    let buses = vec![
        (vec![10], vec![]),
        (vec![20], vec!["/#A0".into(), "/#A1".into()]),
        (vec![30], vec!["/#0".into()]),
        (vec![40], vec!["/D1".into(), "/D2".into()]),
        (vec![50], vec!["/D1".into(), "/D2".into()]),
    ];
    let bus_names = vec![
        ["".into(), "".into()],
        ["/#A[0..1]".into(), "#A[0..1]".into()],
        ["/#0".into(), "#0".into()],
        ["/D[1..2]".into(), "D[1..2]".into()],
        ["/D[1..2]".into(), "D[1..2]".into()],
    ];
    let (k_anon, d_anon) = bus_highlight_key_and_display(0, &bus_names);
    let (k_hash_bus, d_hash_bus) = bus_highlight_key_and_display(1, &bus_names);
    let (k_hash_zero, d_hash_zero) = bus_highlight_key_and_display(2, &bus_names);
    let (k_d12, d_d12) = bus_highlight_key_and_display(3, &bus_names);
    assert_eq!(d_anon, "Bus");
    assert_eq!(d_hash_bus, "/#A[0..1]");
    assert_eq!(d_hash_zero, "/#0");
    assert_eq!(d_d12, "/D[1..2]");
    assert_ne!(k_anon, k_hash_zero);
    assert_eq!(bus_items_for_key(&k_anon, &buses, &bus_names), vec![10]);
    assert_eq!(bus_items_for_key(&k_hash_bus, &buses, &bus_names), vec![20]);
    assert_eq!(bus_items_for_key(&k_hash_zero, &buses, &bus_names), vec![30]);
    assert_eq!(bus_items_for_key(&k_d12, &buses, &bus_names), vec![40, 50]);
}

#[cfg(test)]
#[test]
fn bus_expanded_members_includes_overlapping_parent_buses_without_their_unrelated_nets() {
    let buses = vec![
        (vec![10], vec!["/D0".into(), "/D1".into()]),
        (vec![20], vec!["/D0".into(), "/CLK".into()]),
        (vec![30], vec!["/A0".into(), "/A1".into()]),
    ];
    let bus_names = vec![
        ["/D[0..1]".into(), "D[0..1]".into()],
        ["/{D0 CLK}".into(), "{D0 CLK}".into()],
        ["/A[0..1]".into(), "A[0..1]".into()],
    ];
    let (k_d, _) = bus_highlight_key_and_display(0, &bus_names);
    let (k_group, _) = bus_highlight_key_and_display(1, &bus_names);
    let expanded = bus_expanded_members(&k_d, &buses[0].1, &buses, &bus_names);
    assert_eq!(expanded, vec!["/D0".to_owned(), "/D1".to_owned(), k_group]);
    assert!(!expanded.contains(&"/CLK".to_owned()));
}

#[cfg(test)]
#[test]
fn sch_highlight_nets_from_buses_rebuilds_new_parent_and_overlapping_buses_on_update() {
    let buses = vec![
        (vec![10], vec!["/D0".into(), "/D1".into()]),
        (vec![20], vec!["/D0".into(), "/CLK".into()]),
    ];
    let bus_names = vec![
        ["/D[0..1]".into(), "D[0..1]".into()],
        ["/{D0 CLK}".into(), "{D0 CLK}".into()],
    ];
    let k_d = format!("{SCH_BUS_KEY_PREFIX}name:/D[0..1]");
    let k_g = format!("{SCH_BUS_KEY_PREFIX}name:/{{D0 CLK}}");
    assert_eq!(
        sch_highlight_nets_from_buses("/D0", false, &buses, &bus_names),
        vec!["/D0".to_owned(), k_d.clone(), k_g.clone()]
    );
    assert_eq!(
        sch_highlight_nets_from_buses(&k_d, false, &buses, &bus_names),
        vec![k_d.clone()]
    );
    assert_eq!(
        sch_highlight_nets_from_buses(&k_d, true, &buses, &bus_names),
        vec![k_d, "/D0".to_owned(), "/D1".to_owned(), k_g]
    );
}

#[cfg(test)]
#[test]
fn align_bus_members_matches_kicad_174_group_and_vector_rules() {
    let aliases = HashMap::new();
    let mk = |bus: &str| -> Vec<(String, String)> {
        members(bus, &aliases)
            .into_iter()
            .map(|m| (m.clone(), format!("/{m}")))
            .collect()
    };
    let check = |parent: &str, pin: &str, expected: &[(&str, &str)]| {
        let got = align_bus_members(parent, pin, &mk(parent), &aliases);
        let want: HashMap<String, String> = expected
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        assert_eq!(got, want, "{parent} -> {pin}");
    };
    check("DATA[5..4]", "D[0..1]", &[("D0", "/DATA4"), ("D1", "/DATA5")]);
    check("{CLK D0}", "{D0 CLK}", &[("CLK", "/CLK"), ("D0", "/D0")]);
    check("HOST{CLK D0}", "DEV{D0 CLK}", &[("DEV.D0", "/HOST.D0"), ("DEV.CLK", "/HOST.CLK")]);
    check("HOST{CLK D0}", "{D0 CLK}", &[("D0", "/HOST.D0"), ("CLK", "/HOST.CLK")]);
    check("{D[0..1] CLK}", "{CLK D[0..1]}", &[("D0", "/D0"), ("D1", "/D1"), ("CLK", "/CLK")]);
    check("A[0..1]", "{D0 D1}", &[("D0", "/A0"), ("D1", "/A1")]);
    check("{X Y}", "{D0 CLK}", &[]);
    check("{D1 D0 Z}", "{D0 D1 CLK}", &[("D0", "/D0"), ("D1", "/D1")]);
    check("A[0..1]", "B[0..3]", &[("B0", "/A0"), ("B1", "/A1")]);
}

#[test]
fn disconnected_segment_press_matches_update_member_union() {
    let bus_names = vec![
        ["/M/X[0..2]".to_owned(), "X[0..2]".to_owned()],
        ["/M/X[0..2]".to_owned(), "X[0..2]".to_owned()],
    ];
    let buses = vec![
        (
            vec![1, 2],
            vec![
                "/B".to_owned(),
                "/C".to_owned(),
                "/M/A".to_owned(),
                "/M/X2".to_owned(),
                "/M/Y2".to_owned(),
            ],
        ),
        (
            vec![3, 4],
            vec!["/B".to_owned(), "/C".to_owned(), "/M/X2".to_owned()],
        ),
    ];
    let (key, _) = bus_highlight_key_and_display(1, &bus_names);
    let raw = bus_raw_members_for_key(&key, &buses, &bus_names);
    let pressed = bus_expanded_members(&key, &raw, &buses, &bus_names);
    let mut updated = sch_highlight_nets_from_buses(&key, true, &buses, &bus_names);
    updated.remove(0); // strip the bus key itself
    assert_eq!(pressed, updated);
    assert!(pressed.iter().any(|m| m == "/M/A"));
    assert!(pressed.iter().any(|m| m == "/M/Y2"));
}

#[cfg(test)]
#[path = "sheet_nets_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "net_names_tests.rs"]
mod net_names_tests;
