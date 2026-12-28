//! Which net each wire, junction and label of a schematic is on, in the copy of the sheet shown.
use super::*;
use crate::editors::{schematic_review::SheetConnectivity, sexpr::Sexpr};
use std::collections::HashSet;

#[path = "sheet_buses.rs"]
mod sheet_buses;
pub(super) use sheet_buses::{Buses, on};

/// The revision and the copy that nets were read for, the sheets of the project as they were on disk, and the
/// other open ones: a document opened anew can be at the same revision as one before.
type Key = (u64, Option<(String, String)>, Vec<Option<Stamp>>, Vec<(PathBuf, u64, u64)>);

#[derive(Default)]
pub(super) struct SheetNets {
    key: Option<Key>,
    of: HashMap<u64, String>,
    items: BTreeMap<String, Vec<u64>>,
    /// How many pins of parts on this sheet each has.
    pins: HashMap<String, usize>,
    /// Each bus and its labels, with the nets in it.
    pub(super) buses: Vec<(Vec<u64>, Vec<String>)>,
    /// The nets in each of those as the sheet's labels have them.
    inside: Vec<Vec<String>>,
    /// Every net of the project.
    all: Vec<String>,
    /// What each of those is called, on its sheet and in the project.
    bus_names: Vec<[String; 2]>,
    /// Each bus entry with its net.
    pub(super) entries: Vec<(u64, String)>,
    /// The nets of each sheet pin, by UUID as it is no item of its own, and whether it is on a bus.
    pub(super) sheet_pins: HashMap<(u64, u64), (Vec<String>, bool)>,
    /// The net of each pin of the project, by its part and number.
    of_pins: HashMap<(String, String), String>,
    /// The files the bus aliases came from, as they were before they were read.
    sources: Vec<(PathBuf, Option<Stamp>)>,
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
        self.buses.iter().position(|b| b.0.contains(&bus)).map_or(vec![], |i| self.inside[i].clone())
    }
}

/// Every symbol as it is in one copy only, so that a wire has one net and not one for each copy.
pub(super) fn only_this_copy(tree: &mut Sexpr, project: &str, here: Option<&str>) {
    for symbol in tree.items_mut().iter_mut().filter(|n| n.key() == "symbol") {
        let Some(own) = instances::reference(symbol, project, here) else { continue };
        symbol.items_mut().retain(|n| n.key() != "instances");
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
fn borrow_aliases(tree: &mut Sexpr, file: &Path, root: &Path, beside: &[OpenSheet]) -> Vec<(PathBuf, Option<Stamp>)> {
    let real = |p: &Path| agents::canonical_path(p).unwrap_or_else(|_| p.to_owned());
    let folder = root.parent().unwrap_or(Path::new(""));
    let project = root.with_extension("kicad_pro");
    let mut sources = vec![(project.clone(), Stamp::of(&project))];
    let settings: Value = fs::read(&project).ok().and_then(|b| super::jsonc::parse(&b).ok()).unwrap_or_default();
    use crate::editors::schematic_hierarchy::top_sheet_file;
    let tops = settings["schematic"]["top_level_sheets"].as_array().into_iter().flatten().filter_map(top_sheet_file);
    let mut next: Vec<PathBuf> = std::iter::once(root.to_owned()).chain(tops.map(|f| folder.join(f))).collect();
    next.reverse();
    let (mut seen, mut found) = (HashSet::new(), vec![]);
    while let Some(at) = next.pop() {
        let path = real(&at);
        if !seen.insert(path.clone()) {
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
        next.extend(inside.iter().rev().map(|f| from.join(f)));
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

/// What the project calls its nets, and the name of this copy of the sheet as it stands in them.
#[derive(Default)]
pub(super) struct Project {
    nets: HashSet<String>,
    pub(super) sheet: Option<String>,
    /// The nets that go into a sheet on this one as part of a bus, with that sheet's name.
    in_buses: HashMap<String, Vec<String>>,
}
impl Project {
    pub(super) fn new(netlist: &Sexpr, tree: &Sexpr, here: Option<&str>) -> Self {
        let nets = netlist.get("nets").into_iter().flat_map(|n| n.all("net"));
        // Without the root's UUID, which the netlist leaves out.
        let place = here.map(|h| h.trim_matches('/').split_once('/').map_or("", |(_, inside)| inside));
        let paths = netlist.get("components").into_iter().flat_map(|c| c.all("comp")).filter_map(|c| c.get("sheetpath"));
        let named = |p: &Sexpr, key: &str| p.get(key).map(|n| n.arg(0)).unwrap_or_default();
        let sheet = match place {
            Some("") => Some("/".into()),
            Some(place) => paths.into_iter().find(|p| named(p, "tstamps").trim_matches('/') == place).map(|p| named(p, "names")),
            None => None,
        };
        let texts = |n: &Sexpr| n.items().iter().skip(1).map(Sexpr::text).collect::<Vec<_>>();
        let aliases = tree.all("bus_alias").filter_map(|a| Some((a.arg(0), texts(a.get("members")?)))).collect();
        let mut in_buses: HashMap<String, Vec<String>> = HashMap::new();
        for inner in tree.all("sheet") {
            let Some(name) = inner.sheet_name() else { continue };
            for net in inner.all("pin").flat_map(|p| members(&p.arg(0), &aliases)) {
                in_buses.entry(net).or_default().push(name.clone());
            }
        }
        Self { in_buses, nets: nets.filter_map(|n| n.get("name")).map(|n| n.arg(0)).collect(), sheet }
    }
    /// The net meant by a label or sheet pin that leads to no part on this sheet.
    pub(super) fn meant(&self, name: &str) -> Option<String> {
        let within = |name: &str| self.sheet.as_ref().map(|s| format!("{}/{name}", s.trim_end_matches('/')));
        if let Some(net) = within(name).into_iter().chain([name.to_owned()]).find(|n| self.nets.contains(n)) {
            return Some(net);
        }
        // KiCad may name it after a sheet that it goes into in a bus. Two such names would be a guess.
        let inner = self.in_buses.get(name).into_iter().flatten().filter_map(|sheet| within(&format!("{sheet}/{name}")));
        let found: HashSet<String> = inner.filter(|n| self.nets.contains(n)).collect();
        if found.len() == 1 { found.into_iter().next() } else { None }
    }
}

/// The one net of each item. An item is under its label's name too, which on a sheet inside is not
/// the name the project gives the net. A bus is on none.
pub(super) fn one_each<'a>(sheet: &'a SheetConnectivity, project: Option<&Project>) -> HashMap<&'a str, String> {
    let mut names: HashMap<&str, Vec<&str>> = HashMap::new();
    for (name, uuids) in &sheet.net_uuids {
        for uuid in uuids {
            names.entry(uuid).or_default().push(name);
        }
    }
    let by_part = |names: &[&str]| -> Option<String> {
        let of = names.iter().filter_map(|n| sheet.project_names.get(*n)).flatten();
        of.into_iter().find(|n| names.contains(&n.as_str())).cloned()
    };
    let one = |all: Vec<&str>| {
        let Some(project) = project else { return all.first().map(|n| (*n).to_owned()) };
        by_part(&all).or_else(|| {
            // A label of this sheet comes before the pins of the sheets inside it.
            let (pins, labels): (Vec<&str>, Vec<&str>) = all.iter().partition(|n| n.starts_with('/'));
            // The project writes a "/" within a label's name as "{slash}".
            labels.iter().find_map(|n| project.meant(n).or_else(|| project.meant(&n.replace('/', "{slash}")))).or_else(|| pins.iter().find_map(|n| project.meant(n)))
        })
    };
    names.into_iter().filter_map(|(uuid, all)| Some((uuid, one(all)?))).collect()
}

impl Doc {
    pub(super) fn sheet_nets(&mut self) -> R<&SheetNets> {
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
        let key = Some((self.rev, self.here.clone(), around, open));
        // A sheet of the project can be in any folder.
        if self.sheet_nets.key != key || self.sheet_nets.sources.iter().any(|(p, was)| Stamp::of(p) != *was) {
            let (file, mut tree, root) = review::sheet_now(self, file)?;
            // Before the netlist is made, so that a file which is written meanwhile is read again.
            let sources = borrow_aliases(&mut tree, &file, &root, &beside);
            let netlist = review::project_netlist(self, &file, &root, &beside);
            let (project, here) = self.copy();
            only_this_copy(&mut tree, project, here);
            let known = netlist.as_ref().map(|n| Project::new(n, &tree, here));
            let name = self.project.clone();
            let sheet = SheetConnectivity::with_netlist(file, name, &tree, netlist.as_ref())?;
            let mut found = SheetNets { key, sources, ..Default::default() };
            if let Some(nets) = netlist.as_ref().and_then(|n| n.get("nets")) {
                for net in nets.all("net") {
                    let Some(name) = net.get("name").map(|n| n.arg(0)) else { continue };
                    let word = |n: &Sexpr, key: &str| n.get(key).map(|n| n.arg(0)).unwrap_or_default();
                    found.of_pins.extend(net.all("node").map(|n| ((word(n, "ref"), word(n, "pin")), name.clone())));
                }
                found.all = nets.all("net").filter_map(|n| n.get("name")).map(|n| n.arg(0)).filter(|n| !n.is_empty()).collect();
            }
            let ones = one_each(&sheet, known.as_ref());
            self.find_buses(&tree, &sheet, &ones, known.as_ref(), &mut found);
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
                found.pins.insert(net.clone(), sheet.net_symbols.get(net).map_or(0, Vec::len));
            }
            self.sheet_nets = found;
        }
        Ok(&self.sheet_nets)
    }
    pub(super) fn class_net(&mut self, id: u64) -> R<Option<String>> {
        let t = if pieces::is_piece(id) { self.raw(id)? } else { self.get(id)? };
        if self.kind != KB_DOC_SCHEMATIC {
            let net = matches!(t.kind, KB_ITEM_PAD | KB_ITEM_TRACK | KB_ITEM_VIA | KB_ITEM_ZONE | KB_ITEM_GRAPHIC).then(|| self.text_at(t.net_off, t.net_len)).transpose()?;
            return Ok(net.filter(|n| !n.is_empty()).map(str::to_owned));
        }
        if matches!(t.kind, KB_ITEM_SYMBOL | KB_ITEM_SHEET) {
            return Ok(None);
        }
        if t.kind == KB_ITEM_PIN {
            let (number, owner) = (self.text_at(t.name_off, t.name_len)?.to_owned(), self.owner(id)?);
            let symbol = self.node_of(owner)?;
            let part = self.unit_here(&symbol).0.unwrap_or_else(|| update_pcb::said(&symbol, "Reference"));
            let nets = self.sheet_nets()?;
            // The netlist leaves out power symbols, which have one pin.
            let power = || nets.of.get(&owner).filter(|_| part.starts_with('#')).cloned();
            return Ok(nets.of_pins.get(&(part.clone(), number)).cloned().or_else(power));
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
            let part = self.unit_here(&symbol).0.unwrap_or_else(|| update_pcb::said(&symbol, "Reference"));
            let nets = self.sheet_nets()?;
            let power = || nets.of.get(&owner).filter(|_| nets.power_owners.contains(&owner)).cloned();
            let net = nets.of_pins.get(&(part.clone(), number)).cloned().or_else(power);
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
    pub(super) fn pins_on(&mut self, net: &str) -> R<Vec<(String, String)>> {
        if self.kind != KB_DOC_SCHEMATIC {
            return Ok(vec![]);
        }
        Ok(self.sheet_nets()?.of_pins.iter().filter(|p| p.1 == net).map(|p| p.0.clone()).collect())
    }
    pub(super) fn sheet_net(&mut self, id: u64) -> R<Option<String>> {
        Ok(self.sheet_nets()?.of.get(&id).cloned())
    }
    /// The nets of the buses, bus entries and class labels, by way of the wires they lead to.
    fn find_buses(&self, tree: &Sexpr, sheet: &SheetConnectivity, ones: &HashMap<&str, String>, project: Option<&Project>, found: &mut SheetNets) {
        let buses = sheet_buses::Buses::read(tree);
        let id = |uuid: &str| uuid_words(uuid).and_then(|k| self.stable.get(&k)).copied();
        let texts = |n: &Sexpr| n.items().iter().skip(1).map(Sexpr::text).collect::<Vec<_>>();
        let aliases = tree.all("bus_alias").filter_map(|a| Some((a.arg(0), texts(a.get("members")?)))).collect();
        // A net goes by its label's name here, and by the project's name in the classes.
        let net = |name: String| {
            // A sheet's frame is on as many nets as it has pins.
            let one = |u: &String| id(u).is_some_and(|i| self.get(i).is_ok_and(|t| t.kind != KB_ITEM_SHEET));
            let drawn = sheet.net_uuids.get(&name).into_iter().flatten().filter(|u| one(u)).find_map(|u| ones.get(u.as_str()).cloned());
            let within = || project.and_then(|p| p.sheet.as_ref()).map(|s| format!("{}/{name}", s.trim_end_matches('/')));
            drawn.or_else(|| project.and_then(|p| p.meant(&name))).or_else(within).unwrap_or(name.clone())
        };
        for (uuids, name) in buses.named {
            let ids = uuids.iter().filter_map(|u| id(u)).collect();
            let own = members(&name, &aliases);
            found.inside.push(own.clone());
            let inside: Vec<String> = own.into_iter().map(net).collect();
            // Pins are the ones that are not known as items.
            let pins = uuids.iter().filter(|u| id(u).is_none()).filter_map(|u| uuid_words(u));
            found.sheet_pins.extend(pins.map(|p| (p, (inside.clone(), true))));
            let sheet = project.and_then(|p| p.sheet.as_deref()).unwrap_or("/").trim_end_matches('/');
            found.bus_names.push([format!("{sheet}/{name}"), name]);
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
    pub(super) fn sheet_net_items(&mut self, net: &str) -> R<Vec<u64>> {
        Ok(self.sheet_nets()?.items.get(net).cloned().unwrap_or_default())
    }
    pub(super) fn sheet_net_list(&mut self) -> R<Vec<(String, usize)>> {
        let nets = self.sheet_nets()?;
        Ok(nets.items.keys().map(|n| (n.clone(), nets.pins.get(n).copied().unwrap_or(0))).collect())
    }
}

#[cfg(test)]
#[path = "sheet_nets_tests.rs"]
mod tests;
