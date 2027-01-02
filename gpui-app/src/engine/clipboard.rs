//! Copy and paste, in the text KiCad's own editors put on the clipboard: a small board whose
//! origin is the place it was copied from, or a sheet's symbol definitions and items where they were.
use super::*;
use crate::canvas::Item;
use crate::editors::sexpr::{Sexpr, atom, list, num, quote};
use crate::editors::{text_style, tools::Numbers};
use super::board_edits::identity;
use crate::editors::stitching;
use std::collections::{HashMap, HashSet};

#[path = "append_board.rs"]
pub(crate) mod append_board;
#[path = "import_sheet.rs"]
pub(crate) mod import_sheet;
#[path = "excerpt.rs"]
pub(super) mod excerpt;

/// What a clipboard holds.
#[derive(Debug, Default)]
pub(super) struct Clip {
    board: bool,
    version: Option<Sexpr>,
    layers: Option<Sexpr>,
    properties: Vec<(String, String)>,
    embedded_files: Vec<Sexpr>,
    embedded_fonts: bool,
    net_chains: Vec<Sexpr>,
    variants: Vec<Sexpr>,
    definitions: Vec<Sexpr>,
    items: Vec<Sexpr>,
    /// Paste Special: only power symbols are numbered.
    pub as_written: bool,
    /// Design block placement with Keep off + Auto-annotate on: start numbering from sheet start
    /// (matching KiCad's `AnnotateSymbols(..., aResetAnnotation = true)`) while keeping multi-unit
    /// symbols grouped by their original reference.
    pub reset_annotations: bool,
    /// A whole board, whose layers come along.
    appended: bool,
    /// Append Board: apply incoming custom layer aliases onto existing destination layers.
    take_layer_names: bool,
    /// Custom undo step label (e.g. `"Place Design Block"`).
    undo_label: Option<String>,
    /// Pre-renew UUID of an outer group that should be selected after paste.
    select_group: Option<String>,
}

/// What a clipboard holds, as it looks.
pub struct Glimpse {
    pub board: bool,
    pub shapes: Vec<Item>,
}

impl Clip {
    pub fn parse(text: &str) -> R<Self> {
        const NOTHING: &str = "There is nothing on the clipboard that can be pasted here";
        if !text.trim_start().starts_with('(') {
            return Err(NOTHING.into());
        }
        // A sheet's clipboard is several expressions, not one.
        let all = sexpr::parse(&format!("(clip {text}\n)")).map_err(|_| NOTHING)?;
        let mut clip = Self::default();
        let (mut nets, mut items) = (HashMap::new(), vec![]);
        let mut take = |n: &Sexpr| match n.key() {
            "version" => clip.version = Some(n.clone()),
            paste_special::NOTE => clip.as_written = true,
            import_sheet::RESET_ANNOTATIONS => clip.reset_annotations = true,
            append_board::NOTE => clip.appended = true,
            append_board::TAKE_NAMES_NOTE => clip.take_layer_names = true,
            append_board::UNDO_LABEL_NOTE => {
                let s = n.arg(0);
                if !s.is_empty() {
                    clip.undo_label = Some(s);
                }
            }
            append_board::SELECT_GROUP_NOTE => {
                let s = n.arg(0);
                if !s.is_empty() {
                    clip.select_group = Some(s);
                }
            }
            "layers" => clip.layers = Some(n.clone()),
            "property" if n.items().len() == 3 => clip.properties.push((n.arg(0), n.arg(1))),
            "embedded_files" => clip.embedded_files.extend(n.all("file").cloned()),
            "embedded_fonts" => {
                if n.arg(0) == "yes" {
                    clip.embedded_fonts = true;
                }
            }
            "net_chains" => clip.net_chains.extend(n.all("net_chain").cloned()),
            "variants" => clip.variants.extend(n.all("variant").cloned()),
            "lib_symbols" => clip.definitions.extend(n.all("symbol").cloned()),
            "net" => {
                nets.insert(n.arg(0), n.arg(1));
            }
            // As in KiCad, these do not come along: they are fitted anew to the pads and vias that have them on.
            "zone" if n.at(&["attr", "teardrop"]).is_some() => {}
            _ if identity(n).is_some() => {
                let mut item = n.clone();
                board_edits::by_uuid(&mut item);
                items.push(item);
            }
            _ => {}
        };
        for root in all.items().iter().skip(1) {
            match root.key() {
                "kicad_pcb" | "kicad_sch" => root.items().iter().for_each(&mut take),
                _ => take(root),
            }
        }
        clip.items = items;
        clip.board = all.items().iter().any(|n| matches!(n.key(), "kicad_pcb" | "footprint"));
        if clip.items.is_empty() {
            return Err(NOTHING.into());
        }
        if clip.board {
            clip.items.iter_mut().for_each(|n| name_nets(n, &nets));
            clip.net_chains.iter_mut().for_each(|n| name_nets(n, &nets));
        }
        Ok(clip)
    }
    /// A document of its own, for the engine to draw.
    fn document(&self) -> String {
        let version = self.version.clone().unwrap_or_else(|| list("version", [atom("20260306")]));
        let mut n = vec![version, list("generator", [quote("kicad-blood")])];
        if self.board {
            n.extend(self.layers.clone());
        } else {
            n.extend([placement::fresh(), list("paper", [quote("A4")]), list("lib_symbols", self.definitions.iter().cloned())]);
        }
        n.extend(self.items.iter().cloned());
        list(if self.board { "kicad_pcb" } else { "kicad_sch" }, n).to_file()
    }
}

/// Older boards number their nets, and list the names. Newer ones have only the names.
fn name_nets(n: &mut Sexpr, nets: &HashMap<String, String>) {
    let Sexpr::List(children) = n else { return };
    for child in children.iter_mut() {
        if child.key() != "net" {
            name_nets(child, nets);
            continue;
        }
        let numbered = matches!(child.items().get(1), Some(Sexpr::Atom(a)) if !a.starts_with('"'));
        if numbered {
            let name = child.items().get(2).map(|_| child.arg(1)).or_else(|| nets.get(&child.arg(0)).cloned());
            *child = list("net", [quote(&name.unwrap_or_default())]);
        }
    }
    children.retain(|c| c.key() != "net" || !c.arg(0).is_empty());
}

/// Older boards refer to a board-local net table. Never reuse source codes.
fn number_nets(item: &mut Sexpr, codes: &HashMap<String, u32>) -> R<()> {
    // Zone keepouts on older boards carry an explicit unconnected net.
    if item.key() == "zone" && item.get("net").is_none() {
        item.items_mut().push(list("net", [atom("0")]));
        return Ok(());
    }
    let pad = item.key() == "pad";
    let Sexpr::List(children) = item else { return Ok(()) };
    for child in children {
        if child.key() == "net" {
            let name = child.arg(0);
            let code = codes.get(&name).ok_or_else(|| format!("No net {name} on this board"))?;
            let mut args = vec![atom(&code.to_string())];
            if pad { args.push(quote(&name)); }
            *child = list("net", args);
        } else {
            number_nets(child, codes)?;
        }
    }
    Ok(())
}

/// A pasted zone of an older board, which has its net by number and by name.
fn number_zone(zone: &mut Sexpr, codes: &HashMap<String, u32>) {
    let name = zone.get("net").filter(|n| n.num(0).is_none()).map(|n| n.arg(0)).unwrap_or_default();
    let Some(code) = codes.get(&name).filter(|_| !name.is_empty()) else { return };
    zone.items_mut().retain(|c| !matches!(c.key(), "net" | "net_name"));
    zone.items_mut().insert(1, list("net", [atom(&code.to_string())]));
    zone.items_mut().insert(2, list("net_name", [quote(&name)]));
}

/// A footprint's place as KiCad 10.99 writes it, or as KiCad 10 does. Beside it only the outlines of its zones and its points differ.
pub(super) fn placed_as(n: &mut Sexpr, newer: bool) -> R<()> {
    let Some(i) = n.items().iter().position(|c| matches!(c.key(), "at" | "transform")) else {
        return Err("A footprint without a place".into());
    };
    let old = n.items()[i].clone();
    let new = match (old.key(), newer) {
        ("at", true) => {
            let [x, y, angle] = [0, 1, 2].map(|i| old.num(i).unwrap_or(0.));
            let back = board_edits::rotate_ccw([0.; 2], -angle);
            board_edits::map_zones(n, &|p| back([p[0] - x, p[1] - y]));
            list("transform", [list("translate", [num(x), num(y)]), list("rotate", [num(angle)]), list("scale", [num(1.), num(1.)])])
        }
        ("transform", false) => {
            let [x, y] = old.xy("translate").ok_or("A footprint without a place")?;
            if old.xy("scale").is_some_and(|s| s != [1.; 2]) {
                return Err("This footprint is scaled, which the board's older format cannot hold".into());
            }
            let angle = old.get("rotate").and_then(|r| r.num(0)).filter(|a| *a != 0.);
            let there = board_edits::rotate_ccw([0.; 2], angle.unwrap_or(0.));
            board_edits::map_zones(n, &|p| { let [dx, dy] = there(p); [x + dx, y + dy] });
            list("at", [x, y].into_iter().chain(angle).map(num))
        }
        _ => return Ok(()),
    };
    n.items_mut()[i] = new;
    Ok(())
}

/// The part of the schematic that a footprint belongs to, in one spelling: as KiCad reads a path, without empty steps,
/// with ids in either case and those of old files short.
fn link_of(footprint: &Sexpr) -> Option<String> {
    link_at(&footprint.get("path")?.arg(0))
}
fn link_at(path: &str) -> Option<String> {
    let path = path.to_ascii_lowercase();
    let short = |step: &str| step.len() <= 8 && step.bytes().all(|b| b.is_ascii_hexdigit());
    let steps: Vec<String> = path.split('/').filter(|s| !s.is_empty())
        .map(|s| if short(s) { format!("00000000-0000-0000-0000-{s:0>12}") } else { s.to_owned() }).collect();
    (!steps.is_empty()).then(|| steps.join("/"))
}

/// New UUIDs throughout. What names another item of the same clipboard, as a group its members,
/// names the new one. Returns the map from lowercased old UUID to fresh UUID node.
fn renew(items: &mut [Sexpr]) -> HashMap<String, Sexpr> {
    fn each(n: &mut Sexpr, new: &mut HashMap<String, Sexpr>) {
        if matches!(n.key(), "uuid" | "tstamp") {
            let old = n.arg(0).to_lowercase();
            *n = new.entry(old).or_insert_with(placement::fresh).clone();
        } else if let Sexpr::List(children) = n {
            children.iter_mut().for_each(|c| each(c, new));
        }
    }
    let mut new = HashMap::new();
    items.iter_mut().for_each(|n| each(n, &mut new));
    fn reconnect(n: &mut Sexpr, new: &HashMap<String, Sexpr>) {
        if let Some(members) = n.get_mut("members") {
            let kept: Vec<_> = (0..members.items().len() - 1)
                .filter_map(|i| match &members.items()[i + 1] {
                    // A constraint also tells which point of the item. One that is not here stays named, as in KiCad.
                    Sexpr::List(_) => {
                        let mut member = members.items()[i + 1].clone();
                        if let Some(id) = new.get(&member.arg(0).to_lowercase()) {
                            member.items_mut()[1] = quote(&id.arg(0));
                        }
                        Some(member)
                    }
                    _ => Some(quote(&new.get(&members.arg(i).to_lowercase())?.arg(0))),
                }).collect();
            *members = list("members", kept);
        }
        if let Sexpr::List(children) = n {
            children.iter_mut().for_each(|c| reconnect(c, new));
        }
    }
    items.iter_mut().for_each(|n| reconnect(n, &new));
    new
}

/// `R12` where that is free, else the first number that is. `R?` stays.
fn numbered(name: &str, used: &HashSet<String>) -> String {
    let prefix = name.trim_end_matches(|c: char| c.is_ascii_digit());
    if prefix == name || !used.contains(name) {
        return name.to_owned();
    }
    // Power symbols count with leading zeros.
    let wide = name.len() - prefix.len();
    let wide = if name[prefix.len()..].starts_with('0') { wide } else { 0 };
    (1u64..).map(|n| format!("{prefix}{n:0wide$}")).find(|n| !used.contains(n)).expect("endless numbers")
}

/// Match KiCad's `BOARD::MakeUniqueZoneName` (`pcbnew/board.cpp:1512`):
/// empty stays empty; an unused name stays as-is; otherwise strip a trailing
/// `_<digits>` suffix so repeated copies increment the root (`foo_1` -> `foo_2`)
/// instead of stacking (`foo_1_1`), and return the first free `<root>_<n>` (`n >= 1`).
pub(crate) fn make_unique_zone_name(base: &str, used: &mut HashSet<String>) -> String {
    if base.is_empty() {
        return String::new();
    }
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    let root = match base.rsplit_once('_') {
        Some((prefix, suffix)) if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) => prefix,
        _ => base,
    };
    for i in 1u64.. {
        let candidate = format!("{root}_{i}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    unreachable!("endless numbers")
}

/// If `zone` is a top-level `zone` node with a non-empty `(name ...)`,
/// update its name to a unique one via `make_unique_zone_name`.
pub(super) fn deduplicate_zone_name(zone: &mut Sexpr, used: &mut HashSet<String>) {
    if zone.key() != "zone" {
        return;
    }
    let Some(cur) = zone.get("name").map(|nm| nm.arg(0)).filter(|s| !s.is_empty()) else {
        return;
    };
    let next = make_unique_zone_name(&cur, used);
    if next != cur
        && let Some(nm) = zone.get_mut("name")
    {
        *nm = list("name", [quote(&next)]);
    }
}

/// `R12` is `R` and 12, `#PWR01` is `#PWR` and 1, and `R?` has no number.
pub(super) fn split(name: &str) -> (&str, Option<u64>) {
    let prefix = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '?');
    (prefix, name[prefix.len()..].parse().ok())
}
/// Number new symbols in every copy of their sheet in this project, as KiCad does. Those that
/// have a number keep it where it is free, or else count on from it. Fields say what they are `here`.
pub(super) fn number(symbols: &mut [&mut Sexpr], project: &str, here: Option<&str>, numbers: &Numbers) {
    number_with_defs(symbols, project, here, numbers, &[], false);
}

fn number_with_defs(
    symbols: &mut [&mut Sexpr],
    project: &str,
    here: Option<&str>,
    numbers: &Numbers,
    definitions: &[Sexpr],
    reset_numbers: bool,
) {
    let mut used: HashSet<(String, u64)> = numbers.taken.iter().filter_map(|t| split(t).1.map(|n| (split(t).0.to_owned(), n))).collect();
    let mut occupied: HashMap<(String, u64), Vec<(String, String, u32)>> = HashMap::new();
    for (reference, lib, value, unit) in &numbers.parts {
        let (prefix, Some(n)) = split(reference) else { continue };
        occupied.entry((prefix.to_owned(), n)).or_default().push((lib.clone(), value.clone(), *unit));
    }
    let names: Vec<String> = symbols.iter().map(|s| reference_of(s).unwrap_or_default()).collect();
    let always_power: Vec<bool> = symbols.iter().map(|s| paste_special::always(s, definitions)).collect();
    let metas: Vec<(String, String, u32)> = symbols.iter().map(|s| {
        let lib = s.get("lib_id").map(|l| l.arg(0)).unwrap_or_default();
        let val = s.all("property").find(|p| p.arg(0) == "Value").map(|p| p.arg(1)).unwrap_or_default();
        let unit = s.get("unit").and_then(|u| u.num(0)).unwrap_or(1.).round().max(1.) as u32;
        (lib, val, unit)
    }).collect();
    let coords: Vec<(i64, i64)> = symbols
        .iter()
        .map(|s| {
            let (x, y) = s
                .get("at")
                .map(|a| (a.num(0).unwrap_or(0.0), a.num(1).unwrap_or(0.0)))
                .unwrap_or((0.0, 0.0));
            ((x * 1000.0).round() as i64, (y * 1000.0).round() as i64)
        })
        .collect();
    let mut order: Vec<usize> = (0..symbols.len()).filter(|&i| !names[i].is_empty()).collect();
    if reset_numbers {
        // Match KiCad's `AnnotateSymbols` (`sch_drawing_tools.cpp:952`, `schematic_settings.cpp:239`):
        // sort per prefix by X then Y (sort_order=0) or Y then X (sort_order=1).
        order.sort_by_key(|&i| {
            let (x, y) = coords[i];
            let (p, s) = if numbers.sort_by_y { (y, x) } else { (x, y) };
            (split(&names[i]).0, p, s, split(&names[i]).1.unwrap_or(u64::MAX))
        });
    } else {
        order.sort_by_key(|&i| (split(&names[i]).0, split(&names[i]).1.unwrap_or(u64::MAX)));
    }
    // Some converted schematics give each gate its own library ID (sonde xilinx).
    // Keep a numbered package together only when its units are unambiguous.
    // An empty grouping key also prevents attaching it to an existing package.
    let mut packages = HashMap::new();
    for &i in &order {
        let (lib, val, unit) = &metas[i];
        if split(&names[i]).1.is_some() && !val.is_empty() {
            let (first, mixed, units, unique) = packages.entry((&names[i], val))
                .or_insert_with(|| (lib, false, HashSet::new(), true));
            *mixed |= *first != lib;
            *unique &= units.insert(*unit);
        }
    }
    let package = |i: usize| {
        let (lib, val, _) = &metas[i];
        match packages.get(&(&names[i], val)) {
            Some((_, true, _, true)) => "",
            _ => lib.as_str(),
        }
    };
    let mut given: Vec<Vec<String>> = vec![vec![]; symbols.len()];
    for (_, after) in &numbers.copies {
        // The units of a part stay together.
        let mut parts: HashMap<(&str, &str, &str), String> = HashMap::new();
        for &i in &order {
            let name = &*names[i];
            let (lib, val, unit) = &metas[i];
            let (prefix, own) = split(name);
            let hash_pad = name.starts_with('#');
            let power = hash_pad || always_power[i] || numbers.power_only;
            if let Some(new) = parts.get(&(name, package(i), val.as_str())).filter(|_| own.is_some()) {
                if let Some(n) = split(new).1 {
                    occupied.entry((prefix.to_owned(), n)).or_default().push((lib.clone(), val.clone(), *unit));
                }
                given[i].push(new.clone());
                continue;
            }
            let group_units: Vec<u32> = if own.is_some() {
                order.iter().copied().filter(|&j| names[j] == name && package(j) == package(i) && metas[j].1 == *val).map(|j| metas[j].2).collect()
            } else {
                vec![*unit]
            };
            let unique_units = {
                let mut u = group_units.clone();
                u.sort_unstable();
                u.dedup();
                u.len() == group_units.len()
            };
            let fits = |n: u64, used: &HashSet<(String, u64)>, occupied: &HashMap<(String, u64), Vec<(String, String, u32)>>| {
                let key = (prefix.to_owned(), n);
                if !used.contains(&key) {
                    return true;
                }
                if power || package(i).is_empty() || !unique_units {
                    return false;
                }
                occupied.get(&key).is_some_and(|existing| {
                    !existing.is_empty()
                        && existing.iter().all(|(el, ev, eu)| el == lib && ev == val && !group_units.contains(eu))
                })
            };
            let from = if reset_numbers {
                after + 1
            } else {
                own.filter(|n| *n > 0 && !numbers.by_page).unwrap_or(after + 1)
            };
            let new = match given[i].first() {
                Some(first) if numbers.shared && !power => first.clone(),
                _ => {
                    let n = (from..).find(|&n| fits(n, &used, &occupied)).expect("endless numbers");
                    match own == Some(n) {
                        true => name.to_owned(),
                        false => format!("{prefix}{}{n}", if hash_pad { "0" } else { "" }),
                    }
                }
            };
            if let Some(n) = split(&new).1 {
                let key = (prefix.to_owned(), n);
                used.insert(key.clone());
                occupied.entry(key).or_default().push((lib.clone(), val.clone(), *unit));
            }
            parts.insert((name, package(i), val.as_str()), new.clone());
            given[i].push(new);
        }
    }
    let same = |path: &str| here.is_some_and(|h| h.trim_end_matches('/') == path.trim_end_matches('/'));
    let shown = numbers.copies.iter().position(|c| same(&c.0)).unwrap_or(0);
    for i in order {
        let Some(now) = given[i].get(shown) else { continue };
        let unit = symbols[i].get("unit").and_then(|u| u.num(0)).unwrap_or(1.);
        let paths = numbers.copies.iter().zip(&given[i]).map(|((path, _), r)| list("path", [quote(path), list("reference", [quote(r)]), list("unit", [num(unit)])]));
        let own = list("instances", [list("project", std::iter::once(quote(project)).chain(paths))]);
        name(symbols[i], now);
        symbols[i].items_mut().retain(|c| c.key() != "instances");
        symbols[i].items_mut().push(own);
    }
}
/// What the symbol's field says.
pub(super) fn name(symbol: &mut Sexpr, reference: &str) {
    if let Some(p) = symbol.items_mut().iter_mut().find(|p| p.key() == "property" && p.arg(0) == "Reference") {
        p.items_mut()[2] = quote(reference);
    }
}

pub(super) fn reference_of(symbol: &Sexpr) -> Option<String> {
    symbol.all("property").find(|p| p.arg(0) == "Reference").map(|p| p.arg(1))
}
/// All references a sheet's symbols have, in every copy of it.
pub(crate) fn references(sheet: &Sexpr) -> Vec<String> {
    let mut out = vec![];
    for symbol in sheet.all("symbol") {
        out.extend(reference_of(symbol));
        let paths = symbol.get("instances").into_iter().flat_map(|i| i.all("project")).flat_map(|p| p.all("path"));
        out.extend(paths.filter_map(|p| p.get("reference")).map(|r| r.arg(0)));
    }
    out
}

/// Placed `(reference, lib_id, value, unit)` slots of every symbol on `sheet`, across all copies.
pub(crate) fn part_units(sheet: &Sexpr) -> Vec<(String, String, String, u32)> {
    let mut out = vec![];
    for symbol in sheet.all("symbol") {
        let lib = symbol.get("lib_id").map(|l| l.arg(0)).unwrap_or_default();
        let val = symbol.all("property").find(|p| p.arg(0) == "Value").map(|p| p.arg(1)).unwrap_or_default();
        let base_unit = symbol.get("unit").and_then(|u| u.num(0)).unwrap_or(1.).round().max(1.) as u32;
        let mut had_instance = false;
        for path in symbol.get("instances").into_iter().flat_map(|i| i.all("project")).flat_map(|p| p.all("path")) {
            if let Some(reference) = path.get("reference").map(|r| r.arg(0)) {
                let unit = path.get("unit").and_then(|u| u.num(0)).map(|u| u.round().max(1.) as u32).unwrap_or(base_unit);
                out.push((reference, lib.clone(), val.clone(), unit));
                had_instance = true;
            }
        }
        if !had_instance && let Some(reference) = reference_of(symbol) {
            out.push((reference, lib, val, base_unit));
        }
    }
    out
}

/// A unique hierarchical sheet name: keeps `name` if unused, increments a trailing number
/// (e.g. `Channel 1` -> `Channel 2`), or appends `_1`, `_2`, ... when there is no trailing number.
fn unique_sheet_name(name: &str, used: &HashSet<String>) -> String {
    if !used.contains(name) {
        return name.to_owned();
    }
    let prefix = name.trim_end_matches(|c: char| c.is_ascii_digit());
    if prefix != name {
        return numbered(name, used);
    }
    (1u64..)
        .map(|n| format!("{name}_{n}"))
        .find(|cand| !used.contains(cand))
        .expect("endless numbers")
}

/// Check that pasting a `(sheet ...)` referencing `sheetfile` into a schematic with UUID `dest_uuid`
/// in `dest_folder` will not create a direct or indirect recursive sheet hierarchy (A -> A or A -> B -> A).
fn check_sheet_cycle(
    lookup: &crate::editors::schematic_hierarchy::SheetPaths,
    sheetfile: &str,
    dest_folder: &std::path::Path,
    dest_uuid: &str,
    dest_file: Option<&std::path::Path>,
) -> R<()> {
    if sheetfile.is_empty() || dest_folder.as_os_str().is_empty() {
        return Ok(());
    }
    let canon = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let dest_canon = dest_file
        .filter(|p| !p.as_os_str().is_empty())
        .map(canon);
    if dest_canon.is_none() && dest_uuid.is_empty() {
        return Ok(());
    }
    let mut stack = vec![canon(&dest_folder.join(lookup.resolve(sheetfile)))];
    let mut visited = HashSet::new();
    while let Some(cur) = stack.pop() {
        if !visited.insert(cur.clone()) {
            continue;
        }
        if let Some(ref df) = dest_canon
            && cur == *df
        {
            return Err(format!(
                "Cannot paste sheet \"{sheetfile}\": it would create a recursive sheet hierarchy"
            ));
        }
        let Ok(text) = std::fs::read_to_string(&cur) else { continue };
        let Ok(parsed) = sexpr::parse(&text) else { continue };
        if dest_canon.is_none() && parsed.get("uuid").is_some_and(|u| u.arg(0) == dest_uuid) {
            return Err(format!(
                "Cannot paste sheet \"{sheetfile}\": it would create a recursive sheet hierarchy"
            ));
        }
        let base = cur.parent().unwrap_or_else(|| std::path::Path::new("."));
        for child in parsed.all("sheet") {
            if let Some(sf) = child.sheet_file() {
                stack.push(canon(&base.join(lookup.resolve(&sf))));
            }
        }
    }
    Ok(())
}

/// Fit pasted hierarchical `(sheet ...)` items to the destination schematic:
/// reject recursive sheet cycles, preserve an unused sheet UUID in its original parent (so cut+paste
/// back into the same parent keeps child symbol instance paths and PCB links intact), deduplicate
/// `Sheetname` on collision, keep `Sheetfile`, and rewrite `(instances ...)` to `paths`.
pub(super) fn fit_pasted_sheets(
    items: &mut [Sexpr],
    target: &Sexpr,
    paths: &Sexpr,
    dest_folder: &std::path::Path,
    original_sheets: &HashMap<usize, Sexpr>,
) -> R<()> {
    fit_pasted_sheets_for(items, target, paths, dest_folder, None, &Default::default(), original_sheets, None)
}

pub(super) fn fit_pasted_sheets_for(
    items: &mut [Sexpr],
    target: &Sexpr,
    paths: &Sexpr,
    dest_folder: &std::path::Path,
    dest_file: Option<&std::path::Path>,
    lookup: &crate::editors::schematic_hierarchy::SheetPaths,
    original_sheets: &HashMap<usize, Sexpr>,
    suffixes: Option<&ref_suffix::Suffixes>,
) -> R<()> {
    let dest_uuid = target.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
    let mut existing_uuids: HashSet<String> = target
        .items()
        .iter()
        .filter_map(|n| n.get("uuid").map(|u| u.arg(0)))
        .collect();
    existing_uuids.extend(target.all("sheet").flat_map(|s| s.all("pin"))
        .filter_map(|pin| pin.get("uuid").map(|u| u.arg(0))));
    if !dest_uuid.is_empty() {
        existing_uuids.insert(dest_uuid.clone());
    }
    let mut used_names: HashSet<String> = target
        .all("sheet")
        .filter_map(|s| s.sheet_name())
        .collect();
    let mut used_pages: HashSet<String> = target
        .all("sheet")
        .flat_map(|s| s.get("instances").into_iter())
        .flat_map(|i| i.all("project"))
        .flat_map(|p| p.all("path"))
        .filter_map(|p| p.get("page"))
        .map(|p| p.arg(0))
        .filter(|p| !p.is_empty())
        .collect();
    used_pages.insert("1".into());

    let mut suffixes = suffixes.cloned();
    let mut order: Vec<(String, usize)> = items.iter().enumerate().filter(|(_, n)| n.key() == "sheet").map(|(i, n)| (n.sheet_name().unwrap_or_default(), i)).collect();
    order.sort_by(|a, b| ref_suffix::by_name(&a.0, &b.0));
    for (_, idx) in order {
        let n = &mut items[idx];
        if let Some(all) = &mut suffixes {
            all.settle(n, dest_folder, lookup);
        }
        if let Some(sf) = n.sheet_file() {
            check_sheet_cycle(lookup, &sf, dest_folder, &dest_uuid, dest_file)?;
        }
        // An unused UUID alone does not establish a move: the clipboard may
        // have come from an entirely different parent or project.
        if let Some(original) = original_sheets.get(&idx)
            && let Some(owners) = original.get("instances")
            && let Some(id) = original.get("uuid").map(|u| u.arg(0))
            && uuid_words(&id).is_some()
            && !existing_uuids.contains(&id)
            && owners.all("project").any(|p| p.all("path").any(|old| {
                paths.all("project").any(|dest| dest.arg(0) == p.arg(0)
                    && dest.all("path").any(|path| path.arg(0) == old.arg(0)))
            }))
        {
            *n.get_mut("uuid").ok_or("Missing sheet UUID")? = list("uuid", [quote(&id)]);
            existing_uuids.insert(id);
            for (pin, old) in n.items_mut().iter_mut().filter(|p| p.key() == "pin").zip(original.all("pin")) {
                if let (Some(u), Some(original_id)) = (pin.get_mut("uuid"), old.get("uuid")) {
                    let key = original_id.arg(0);
                    if uuid_words(&key).is_some() && existing_uuids.insert(key) {
                        *u = original_id.clone();
                    }
                }
            }
        }
        if let Some(p) = n.items_mut().iter_mut().find(|p| p.key() == "property" && sexpr::is_sheet_name(&p.arg(0))) {
            let old = p.arg(1);
            let new = unique_sheet_name(&old, &used_names);
            used_names.insert(new.clone());
            p.items_mut()[2] = quote(&new);
        }
        let orig_page = n
            .get("instances")
            .and_then(|i| i.all("project").next())
            .and_then(|p| p.all("path").next())
            .and_then(|p| p.get("page"))
            .map(|p| p.arg(0))
            .unwrap_or_default();
        let mut own = paths.clone();
        for path in own
            .items_mut()
            .iter_mut()
            .filter(|p| p.key() == "project")
            .flat_map(|p| p.items_mut())
            .filter(|p| p.key() == "path")
        {
            let orig_page = n.get("instances").into_iter().flat_map(|o| o.all("project"))
                .flat_map(|p| p.all("path")).find(|old| old.arg(0) == path.arg(0))
                .and_then(|old| old.get("page")).map(|p| p.arg(0)).unwrap_or_else(|| orig_page.clone());
            let page = if !orig_page.is_empty() && !used_pages.contains(&orig_page) {
                orig_page.clone()
            } else {
                (2u64..)
                    .map(|k| k.to_string())
                    .find(|p| !used_pages.contains(p))
                    .expect("endless pages")
            };
            used_pages.insert(page.clone());
            *path = list("path", [quote(&path.arg(0)), list("page", [quote(&page)])]);
        }
        n.items_mut().retain(|c| c.key() != "instances");
        n.items_mut().push(own);
    }
    Ok(())
}

/// The definition under another name, with the drawings inside that repeat it.
pub(super) fn renamed(def: &Sexpr, name: &str) -> Sexpr {
    let mut out = def.clone();
    let old = def.arg(0);
    let old = old.rsplit(':').next().unwrap_or_default();
    out.items_mut()[1] = quote(name);
    for unit in out.items_mut().iter_mut().filter(|n| n.key() == "symbol") {
        if let Some(rest) = unit.arg(0).strip_prefix(old) {
            unit.items_mut()[1] = quote(&format!("{name}{rest}"));
        }
    }
    out
}

/// Include descendants of selected groups and the metadata of every completely
/// selected group or tuning pattern. A partial selection never pulls in an unselected sibling.
/// The vias of a stitching area are chosen one by one, so all of them are still not the area.
fn include_groups(groups: &[Sexpr], items: &mut Vec<Sexpr>, find: impl Fn(&str) -> R<Option<Sexpr>>) -> R<()> {
    let uuid = |n: &Sexpr| identity(n).map(|u| u.arg(0));
    let groups: Vec<_> = groups.iter().filter_map(|g| {
        let members = g.get("members")?;
        let names: Vec<_> = (1..members.items().len()).map(|i| members.arg(i-1)).collect();
        Some((uuid(g)?, g, names))
    }).collect();
    if groups.is_empty() { return Ok(()); }
    let mut selected: HashSet<_> = items.iter().filter_map(uuid).collect();
    loop {
        let before = selected.len();
        for (id, group, members) in &groups {
            if selected.contains(id) {
                for name in members {
                    if selected.insert(name.clone()) {
                        // Most are groups themselves or were asked for by name.
                        let node = groups.iter().find(|g| g.0 == *name).map(|g| g.1.clone());
                        items.push(node.map_or_else(|| find(name), |n| Ok(Some(n)))?.ok_or_else(|| format!("Missing group member {name}"))?);
                    }
                }
            } else if !members.is_empty() && !stitching::is(group) && members.iter().all(|m| selected.contains(m)) {
                selected.insert(id.clone());
                items.push((*group).clone());
            }
        }
        if before == selected.len() { return Ok(()); }
    }
}

/// The groups and all that is generated on a board at one revision, groups first, in the order of the file.
struct Grouped {
    of: std::sync::Weak<Open>,
    rev: u64,
    groups: std::sync::Arc<Vec<Sexpr>>,
}
static GROUPED: std::sync::Mutex<Vec<Grouped>> = std::sync::Mutex::new(vec![]);

/// The groups and generated items at the top of a board's text.
fn groups_in(text: &str) -> R<Vec<Sexpr>> {
    let mut out = [vec![], vec![]];
    let found = |key: &str| text.match_indices(key).filter(|(i, k)| text.as_bytes().get(i + k.len()).is_some_and(|c| c.is_ascii_whitespace() || *c == b'(')).map(|(i, _)| i).collect::<Vec<_>>();
    let at = [found("(group"), found("(generated")];
    if at.iter().all(Vec::is_empty) {
        return Ok(vec![]);
    }
    // The items of a board stand one step in, and what is in them further. Without lines like that all of it is read.
    let before = |i: usize| text[..i].rfind('\n').map(|n| &text[n + 1..i]);
    let step = text.find("(layers").and_then(before).filter(|s| matches!(*s, "\t" | "  "));
    for (kind, i) in at.iter().enumerate().flat_map(|(k, all)| all.iter().map(move |i| (k, *i))) {
        let blank = before(i).filter(|s| !s.is_empty() && s.bytes().all(|b| b == b'\t') | s.bytes().all(|b| b == b' '));
        let (Some(_), Some(blank)) = (step, blank) else {
            let whole = sexpr::parse(text).map_err(|e| e.to_string())?;
            return Ok(whole.all("group").chain(whole.all("generated")).cloned().collect());
        };
        if !matches!(blank, "\t" | "  ") {
            continue;
        }
        let (mut depth, mut quoted, mut escaped) = (0, false, false);
        let end = text[i..].bytes().position(|c| {
            match c {
                _ if escaped => { escaped = false; return false }
                b'\\' if quoted => escaped = true,
                b'"' => quoted = !quoted,
                b'(' if !quoted => depth += 1,
                b')' if !quoted => depth -= 1,
                _ => {}
            }
            depth == 0
        }).ok_or("The board ends within a group")?;
        out[kind].push(sexpr::parse(&text[i..=i + end]).map_err(|e| e.to_string())?);
    }
    Ok(out.into_iter().flatten().collect())
}

impl crate::engine::Document {
    /// What goes with a cut: groups have no shape, and those that are cut whole go with what is in them.
    /// One that loses only some of its members keeps the rest, as when they are deleted.
    pub(crate) fn cut_ids(&mut self, text: &str, ids: &[u64]) -> R<Vec<u64>> {
        if !text.trim_start().starts_with("(kicad_pcb") { return Ok(ids.to_vec()); }
        let _turn = self.turn()?;
        let (cells, others): (Vec<u64>, Vec<u64>) = ids.iter().copied().partition(|id| pieces::is_table_cell(*id));
        if others.is_empty() {
            return Ok(cells);
        }
        let cell_owners: HashSet<u64> = cells.iter().filter_map(|&id| self.owner(id).ok()).collect();
        let clip = Clip::parse(text)?;
        let mut cut = cells;
        for n in &clip.items {
            let name = n.get("uuid").ok_or("Missing clipboard UUID")?.arg(0);
            let found = self.find(&name)?;
            if !cell_owners.contains(&found) || others.contains(&found) {
                cut.push(found);
            }
        }
        Ok(cut)
    }
}

impl Doc {
    /// The id of an owner of items that the engine does not draw, until the next refresh.
    pub(super) fn known(&mut self, key: (u64, u64)) -> u64 {
        let next = self.stable.len() as u64 + 1;
        let id = *self.stable.entry(key).or_insert(next);
        if let std::collections::hash_map::Entry::Vacant(slot) = self.index.entry(id) {
            slot.insert(self.items.len());
            self.ids.push(id);
            self.items.push(Raw { uuid_hi: key.0, uuid_lo: key.1, parent: KB_NONE, ..Raw::default() });
        }
        id
    }

    pub(super) fn drawn_from(bytes: &[u8]) -> R<Self> {
        library()?;
        let mut doc = Doc::default();
        status("read the clipboard", unsafe { api().kb_doc_open_bytes(bytes.as_ptr(), bytes.len(), &mut doc.h) })?;
        doc.drills.keep = true;
        doc.refresh()?;
        Ok(doc)
    }

    /// What an edit would add, as it looks after the flips and turns that follow it.
    pub(super) fn ghost(&mut self, edits: &[Edit]) -> R<Vec<Item>> {
        let (edit, then) = edits.split_first().ok_or("Nothing to draw")?;
        self.apart(edit)?.seen_after(then)
    }
    /// All that is in it, as it looks after these flips and turns.
    fn seen_after(mut self, then: &[Edit]) -> R<Vec<Item>> {
        for edit in then {
            let mut all: Vec<u64> = self.scene.as_ref().ok_or("This cannot be drawn")?.items().iter().map(|i| i.id).collect();
            all.sort();
            all.dedup();
            let edit = match edit.clone() {
                Edit::Flip { center, mirror, .. } => Edit::Flip { ids: all, center, mirror },
                Edit::Rotate { center, degrees, .. } => Edit::Rotate { ids: all, center, degrees },
                Edit::SwapPlaces { .. } => Edit::SwapPlaces { ids: self.as_written()? },
                _ => return Err("Only a flip, a turn or a swap can follow".into()),
            };
            Session::apply(&mut self, "", &edit)?;
        }
        Ok(self.scene.take().ok_or("This cannot be drawn")?.items().to_vec())
    }
    /// The items in the order of the text.
    fn as_written(&mut self) -> R<Vec<u64>> {
        let whole = sexpr::parse(&decode_snapshot(self.render()?)?).map_err(|e| e.to_string())?;
        let keys = whole.items().iter().filter_map(|n| uuid_words(&n.get("uuid")?.arg(0)));
        Ok(keys.filter_map(|k| self.stable.get(&k).copied()).collect())
    }
    /// What an edit would add, in a document of its own.
    fn apart(&mut self, edit: &Edit) -> R<Doc> {
        let board = self.kind == KB_DOC_BOARD;
        if let (Edit::Paste { text, numbers: Some(numbers), .. }, false) = (edit, board) {
            // As it is on the clipboard, with the numbers its parts will have.
            let mut clip = Clip::parse(text)?;
            let sheet = sexpr::parse(&decode_snapshot(self.render()?)?).map_err(|e| e.to_string())?;
            self.renumber_clip(&mut clip, numbers, &sheet, &[])?;
            return Doc::drawn_from(clip.document().as_bytes());
        }
        let mut clip = Clip { board, ..Clip::default() };
        match self.rewrite(edit)? {
            Some(batch) => clip.items = batch.put,
            None => {
                let (nodes, definition) = self.made(edit)?;
                clip.items = nodes;
                clip.definitions.extend(definition.map(|d| d.0));
            }
        }
        if board {
            let [version, layers] = self.board_head()?;
            (clip.version, clip.layers) = (Some(version), Some(layers));
        } else if clip.definitions.is_empty() {
            let whole = sexpr::parse(&decode_snapshot(self.render()?)?).map_err(|e| e.to_string())?;
            let used: HashSet<String> = clip.items.iter().filter_map(name_of).collect();
            clip.definitions = whole.get("lib_symbols").into_iter().flat_map(|l| l.all("symbol")).filter(|d| used.contains(&d.arg(0))).cloned().collect();
        }
        Doc::drawn_from(clip.document().as_bytes())
    }

    /// The items as KiCad copies them. `from` is the place on a board they will be held by.
    /// A text of a footprint as one of the board's own, looking as it did: those know no upright.
    fn copied_piece(&self, id: u64) -> R<Sexpr> {
        if pieces::is_pad(id) {
            return self.copied_pad(id);
        }
        let mut n = self.node_of(id)?;
        plates::words::disown(&mut n);
        if !text_style::is_free(&n)
            && let Some(at) = n.get_mut("at")
        {
            let angle = at.num(2).unwrap_or(0.).rem_euclid(360.);
            if angle > 90. && angle <= 270. {
                at.items_mut().truncate(3);
                at.items_mut().push(num((angle + 180.) % 360.));
            }
        }
        text_style::stand(&mut n, true);
        text_style::show(&mut n, true, false);
        let name = match n.arg(0).as_str() {
            "${REFERENCE}" => "REFERENCE",
            "${VALUE}" => "VALUE",
            _ => return Ok(n),
        };
        let owner = self.expression(self.get(self.owner(id)?)?)?;
        if let Some(said) = text_vars::of_part(&owner, None, name) {
            n.items_mut()[1] = quote(&said);
        }
        Ok(n)
    }

    /// What these say as they are shown, a line for each, as KiCad's Copy as Text has it. The cells of a
    /// table are parted by tabs. What says nothing is left out.
    pub(super) fn said(&mut self, ids: &[u64]) -> R<String> {
        let vars = std::cell::OnceCell::new();
        // What is drawn has these filled in, and lines broken where a box ends.
        let mut prims = vec![];
        let turn = self.shown_scene();
        read_into(&mut prims, 1, |p, n, r| unsafe { api().kb_scene_prims(self.h, p, n, r) })?;
        drop(turn);
        prims.retain(|p: &kicad_scene_Prim| p.kind == KB_PRIM_TEXT);
        let mut out = vec![];
        let mut cell_rows: BTreeMap<(u64, usize), Vec<(usize, String)>> = BTreeMap::new();
        for &id in ids {
            if let Some(c) = self.table_cell(id) {
                let spelled = self.spelled(&text_vars::plain(&c.text), "", None, &vars);
                cell_rows.entry((c.owner, c.row)).or_default().push((c.col, spelled.trim().to_owned()));
                continue;
            }
            let t = self.raw(id)?;
            if t.kind == KB_ITEM_PAD {
                continue;
            }
            let text = if matches!(t.kind, KB_ITEM_PIN | KB_ITEM_SHEET_PIN) {
                Session::properties(self, id)?.into_iter().find(|p| p.0 == "Name").map(|p| p.1).filter(|n| n != "~").unwrap_or_default()
            } else if pieces::is_piece(id) {
                self.lettered(&prims, self.pieces.of.iter().position(|p| *p == id), &vars)?
            } else {
                let n = self.expression(t)?;
                match n.key() {
                    "table" | "drill_chart" | "stackup_table" => {
                        let across = n.get("column_count").and_then(|c| c.num(0)).map_or(1, |c| (c as usize).max(1));
                        let cells: Vec<String> = n.get("cells").into_iter().flat_map(|c| c.all("table_cell"))
                            .map(|c| self.spelled(&text_vars::plain(&c.arg(0)), &c.get("layer").map(|l| l.arg(0)).unwrap_or_default(), None, &vars)).collect();
                        cells.chunks(across).map(|row| row.join("\t")).collect::<Vec<_>>().join("\n")
                    }
                    "gr_text" | "gr_text_box" | "dimension" | "text" | "text_box" | "label" | "global_label" | "hierarchical_label" => {
                        self.lettered(&prims, self.index.get(&id).copied(), &vars)?
                    }
                    _ => continue,
                }
            };
            out.push(text.trim().to_owned());
        }
        for (_, mut cols) in cell_rows {
            cols.sort_by_key(|(c, _)| *c);
            let line = cols.into_iter().map(|(_, s)| s).collect::<Vec<_>>().join("\t");
            if !line.trim().is_empty() {
                out.push(line);
            }
        }
        out.retain(|t| !t.is_empty());
        if out.is_empty() { Err("Nothing selected has a text to copy".into()) } else { Ok(out.join("\n")) }
    }
    /// The words drawn for the item at this place.
    fn lettered(&self, prims: &[kicad_scene_Prim], at: Option<usize>, vars: &std::cell::OnceCell<text_vars::Vars>) -> R<String> {
        let mut lines: Vec<String> = vec![];
        for p in prims.iter().filter(|p| Some(p.item as usize) == at) {
            let text = text_vars::plain(self.text_at(p.first, p.count)?);
            let text = self.spelled_on(&text, p.layer, p.item, vars);
            // One on several layers is drawn once on each.
            if !lines.contains(&text) {
                lines.push(text);
            }
        }
        Ok(lines.join("\n"))
    }

    /// The version and the layers of a board, as its text has them.
    fn board_head(&mut self) -> R<[Sexpr; 2]> {
        let layers = match self.section("layers") {
            Ok(layers) => layers,
            Err(_) => {
                let whole = sexpr::parse(&decode_snapshot(self.render()?)?).map_err(|e| e.to_string())?;
                whole.get("layers").cloned().ok_or("The board has no layers")?
            }
        };
        Ok([list("version", [atom(&self.file_version()?.to_string())]), layers])
    }
    /// The groups and generated items of the board, groups first. Blood lists only some of them, so the text of the
    /// board is gone through, and again once one of them or something in one was changed.
    fn board_groups(&mut self) -> R<std::sync::Arc<Vec<Sexpr>>> {
        let whose = self.whose();
        let last = whose.as_ref().and_then(|own| {
            let mut all = GROUPED.lock().unwrap_or_else(|e| e.into_inner());
            all.retain(|g| g.of.strong_count() > 0);
            all.iter().find(|g| g.of.ptr_eq(own)).map(|g| (g.rev, g.groups.clone()))
        });
        let groups = match last {
            Some((rev, groups)) if rev == self.rev || self.left_groups(rev, &groups) => groups,
            _ => std::sync::Arc::new(groups_in(&decode_snapshot(self.render()?)?)?),
        };
        if let Some(of) = whose {
            let mut all = GROUPED.lock().unwrap_or_else(|e| e.into_inner());
            all.retain(|g| !g.of.ptr_eq(&of));
            if all.len() > 1 {
                all.remove(0);
            }
            all.push(Grouped { of, rev: self.rev, groups: groups.clone() });
        }
        Ok(groups)
    }
    /// Whether nothing since `rev` has to do with these groups, or may have made another.
    fn left_groups(&mut self, rev: u64, groups: &[Sexpr]) -> bool {
        let Ok(log) = self.changes(rev, 4096) else { return false };
        let Some(all) = log["changes"].as_array() else { return false };
        // One after the other, with none left out.
        let steps = all.iter().map(|c| c["revision"].as_u64());
        if rev > self.rev || !steps.eq((rev + 1..=self.rev).map(Some)) {
            return false;
        }
        let members = groups.iter().filter_map(|g| g.get("members")).flat_map(|m| (1..m.items().len()).map(|i| m.arg(i - 1)));
        let own: HashSet<(u64, u64)> = groups.iter().filter_map(|g| Some(identity(g)?.arg(0))).chain(members).filter_map(|u| uuid_words(&u)).collect();
        // What was made and is gone again does not count.
        let mut made = HashSet::new();
        for c in all {
            for (kind, there) in [("created", true), ("modified", true), ("deleted", false)] {
                for u in c[kind].as_array().into_iter().flatten() {
                    let Some(key) = u.as_str().and_then(uuid_words) else { return false };
                    if own.contains(&key) {
                        return false;
                    }
                    if there { made.insert(key); } else { made.remove(&key); }
                }
            }
        }
        made.iter().all(|k| {
            let t = self.stable.get(k).and_then(|id| self.index.get(id)).and_then(|i| self.items.get(*i));
            t.is_some_and(|t| t.kind != 0 && !matches!(t.kind, KB_ITEM_GROUP | KB_ITEM_STITCHING))
        })
    }
    /// The names of the nets that these items have by number, as on older boards.
    fn nets_of(&mut self, items: &[Sexpr]) -> R<HashMap<String, String>> {
        fn bare(n: &Sexpr, out: &mut Vec<String>) {
            for c in n.items() {
                match c {
                    Sexpr::List(_) if c.key() == "net" => if c.items().len() == 2 && matches!(&c.items()[1], Sexpr::Atom(a) if !a.starts_with('"')) { out.push(c.arg(0)) },
                    Sexpr::List(_) => bare(c, out),
                    _ => {}
                }
            }
        }
        let mut nets: HashMap<String, String> = HashMap::new();
        for n in items {
            let mut codes = vec![];
            bare(n, &mut codes);
            codes.sort();
            codes.dedup();
            if codes.is_empty() {
                continue;
            }
            // An item with one net has its name in the list. Only the board's table tells any others.
            let named = (|| {
                let t = self.items.get(*self.index.get(self.stable.get(&uuid_words(&identity(n)?.arg(0))?)?)?)?;
                let name = self.text_at(t.net_off, t.net_len).ok()?.to_owned();
                let fits = codes.len() == 1 && !matches!(t.kind, KB_ITEM_FOOTPRINT) && (codes[0] == "0") == name.is_empty();
                (fits && nets.get(&codes[0]).is_none_or(|n| *n == name)).then_some(name)
            })();
            let Some(name) = named else {
                let whole = sexpr::parse(&decode_snapshot(self.render()?)?).map_err(|e| e.to_string())?;
                return Ok(whole.all("net").map(|n| (n.arg(0), n.arg(1))).collect());
            };
            nets.insert(codes.remove(0), name);
        }
        Ok(nets)
    }
    /// The numbers that an older board has for the nets of these items, from what is on them. `None` when that does not tell.
    fn codes_of(&self, items: &[Sexpr]) -> R<Option<HashMap<String, u32>>> {
        fn names(n: &Sexpr, out: &mut HashSet<String>) {
            for c in n.items().iter().filter(|c| matches!(c, Sexpr::List(_))) {
                if c.key() == "net" { out.insert(c.arg(0)); } else { names(c, out) }
            }
        }
        let mut wanted = HashSet::new();
        items.iter().filter(|n| n.key() != "zone").for_each(|n| names(n, &mut wanted));
        if wanted.contains("") {
            return Ok(None);
        }
        items.iter().filter(|n| n.key() == "zone").for_each(|n| names(n, &mut wanted));
        wanted.remove("");
        if wanted.is_empty() {
            return Ok(None);
        }
        let mut codes = HashMap::new();
        for pads in [false, true] {
            for t in self.items.iter().filter(|t| t.net_len > 0 && if pads { t.kind == KB_ITEM_PAD } else { matches!(t.kind, KB_ITEM_TRACK | KB_ITEM_VIA) }) {
                if wanted.is_empty() {
                    break;
                }
                let name = self.text_at(t.net_off, t.net_len)?;
                if !wanted.contains(name) {
                    continue;
                }
                let found: Vec<(String, u32)> = if pads {
                    let Some(owner) = self.items.get(t.parent as usize) else { continue };
                    excerpt::net_codes(&self.source(*owner)?).into_iter().filter_map(|(code, name)| Some((name?, code))).collect()
                } else {
                    excerpt::net_codes(&self.source(*t)?).into_iter().map(|(code, _)| (name.to_owned(), code)).collect()
                };
                for (name, code) in found {
                    if wanted.remove(&name) {
                        codes.insert(name, code);
                    }
                }
            }
        }
        codes.insert(String::new(), 0);
        Ok(wanted.is_empty().then_some(codes))
    }
    /// Which of these links to the schematic a footprint of the board has. `first` are likely ones.
    fn taken_links(&self, mut wanted: HashSet<String>, first: &[(u64, u64)]) -> R<HashSet<String>> {
        let mut taken = HashSet::new();
        let likely = first.iter().filter_map(|k| self.items.get(*self.index.get(self.stable.get(k)?)?));
        for t in likely.chain(&self.items).filter(|t| t.kind == KB_ITEM_FOOTPRINT) {
            if wanted.is_empty() {
                break;
            }
            let text = self.source(*t)?;
            // Nearly always the one path in it is plain to see, and not all of the footprint has to be taken apart.
            let mut paths = text.match_indices("(path").map(|(i, k)| &text[i + k.len()..]);
            let link = match (paths.next(), paths.next()) {
                (None, _) => None,
                (Some(rest), None) if let Some((path, _)) = rest.strip_prefix(" \"").and_then(|r| r.split_once('"')).filter(|p| !p.0.contains('\\')) => link_at(path),
                _ => link_of(&sexpr::parse(&text).map_err(|e| format!("Item parse: {e:?}"))?),
            };
            if let Some(link) = link && wanted.remove(&link) {
                taken.insert(link);
            }
        }
        Ok(taken)
    }

    pub(super) fn copy_out(&mut self, ids: &[u64], from: XY) -> R<String> {
        if ids.is_empty() {
            return Err("No items selected".into());
        }
        // Group selected table cells by their parent table; Copy trims regular tables to the
        // selected cells' row/col bounding box and copies generated tables whole (KiCad 17.4).
        let mut cell_groups: Vec<(u64, Vec<u64>)> = Vec::new();
        let mut non_cells: Vec<u64> = Vec::new();
        for &id in ids {
            if pieces::is_table_cell(id) {
                let owner = self.owner(id)?;
                if let Some((_, list)) = cell_groups.iter_mut().find(|(o, _)| *o == owner) {
                    list.push(id);
                } else {
                    cell_groups.push((owner, vec![id]));
                }
            } else {
                non_cells.push(id);
            }
        }
        // A text goes with its footprint when that is chosen too.
        let (alone, whole) = if self.kind == KB_DOC_BOARD { self.split_pieces(&non_cells)? } else { (vec![], non_cells) };
        let mut items = alone.into_iter().map(|id| self.copied_piece(id)).collect::<R<Vec<_>>>()?;
        for (owner, cids) in &cell_groups {
            if !whole.contains(owner) {
                items.push(self.trim_table_for_cells(*owner, cids)?);
            }
        }
        for id in whole {
            let mut n = self.expression(self.get(id)?)?;
            match n.key() {
                "group" if self.kind != KB_DOC_BOARD => return Err("Only board groups can be copied".into()),
                _ => {}
            }
            if n.key() == "symbol" {
                self.show_unit(&mut n);
            }
            if let Some(name) = self.reference(&n) {
                if let Some(p) = n.items_mut().iter_mut().find(|p| p.key() == "property" && p.arg(0) == "Reference") {
                    p.items_mut()[2] = quote(&name);
                }
            }
            items.push(n);
        }
        let used: HashSet<String> = items.iter().filter_map(name_of).collect();
        if self.kind == KB_DOC_BOARD {
            include_groups(&self.board_groups()?, &mut items, |name| match uuid_words(name) {
                Some((uuid_hi, uuid_lo)) => Ok(self.expression(Raw { uuid_hi, uuid_lo, ..Raw::default() }).ok()),
                None => Err(format!("Missing group member {name}")),
            })?;
            // Older Blood scenes omit non-drawing group owners. Index only
            // copied groups, until the next refresh, so Cut can delete by UUID.
            for group in items.iter_mut().filter(|n| matches!(n.key(), "group" | "generated")) {
                board_edits::by_uuid(group);
                let key = group.get("uuid").and_then(|u| uuid_words(&u.arg(0))).ok_or("Invalid group UUID")?;
                self.known(key);
            }
            for n in &mut items {
                board_edits::shift(n, [-from[0], -from[1]]);
            }
            let nets = self.nets_of(&items)?;
            items.iter_mut().for_each(|n| name_nets(n, &nets));
            let [version, layers] = self.board_head()?;
            let mut n = vec![version, list("generator", [quote("kicad-blood")]), layers];
            n.extend(items);
            return Ok(list("kicad_pcb", n).to_file());
        }
        // Without symbols there is nothing on the sheet to look up.
        let whole = if used.is_empty() { list("kicad_sch", []) } else {
            sexpr::parse(&decode_snapshot(self.render()?)?).map_err(|e| e.to_string())?
        };
        let own = whole.get("lib_symbols").into_iter().flat_map(|l| l.all("symbol")).filter(|d| used.contains(&d.arg(0)));
        let mut out = list("lib_symbols", own.cloned()).to_file();
        items.iter().for_each(|n| out.push_str(&n.to_file()));
        Ok(out)
    }

    /// Paste a clipboard `(table ...)` into selected table cells starting at the top-left
    /// selected cell `(min_row, min_col)` in one undo step `"Paste Cells"` (matching KiCad 17.4
    /// `include/tool/edit_table_tool_base.h`: `validatePasteIntoSelection` & `pasteCellsIntoSelection`).
    ///
    /// - Copies the text, its look and the fill. New cells take margins and knockout from the clipboard too.
    /// - Expands rows and columns with the clipboard's `row_heights`/`column_widths` when the pasted
    ///   block extends past the target table's bounds.
    /// - Refuses non-cell items, mixed tables, generated tables, merged cells, and non-contiguous selections.
    /// - On boards, only a plain `(table ...)` on the clipboard counts (not `drill_chart`/`stackup_table`).
    /// - Returns `Ok(false)` if no table cells are selected or the clipboard holds no compatible table.
    pub(super) fn paste_into_table_cells(&mut self, actor: &str, cell_ids: &[u64], clip_text: &str) -> R<bool> {
        if !cell_ids.iter().any(|id| pieces::is_table_cell(*id)) {
            return Ok(false);
        }
        let Ok(clip) = Clip::parse(clip_text) else {
            return Ok(false);
        };
        let board = self.kind == KB_DOC_BOARD;
        if clip.board != board {
            return Ok(false);
        }
        let Some(src_table) = clip.items.iter().find(|n| n.key() == "table") else {
            return Ok(false);
        };
        // Validate selection matching KiCad `validatePasteIntoSelection`.
        if cell_ids.iter().any(|id| !pieces::is_table_cell(*id)) {
            return Err("Selection contains non-cell items".into());
        }
        let mut cells = Vec::with_capacity(cell_ids.len());
        for &id in cell_ids {
            cells.push(self.table_cell(id).ok_or_else(|| format!("Unknown table cell {id}"))?);
        }
        let owner = cells[0].owner;
        if cells[0].generated {
            return Err("Cannot paste into a table whose cells are generated".into());
        }
        if cells.iter().any(|c| c.owner != owner) {
            return Err("Selected cells are from different tables".into());
        }
        let mut dst_node = self.expression(self.get(owner)?)?;
        let dst_cols_init = dst_node
            .get("column_count")
            .and_then(|c| c.num(0))
            .map(|v| (v.round() as usize).max(1))
            .unwrap_or(1);
        let dst_cell_nodes: Vec<&Sexpr> = dst_node
            .get("cells")
            .into_iter()
            .flat_map(|c| c.all("table_cell"))
            .collect();
        for c in &cells {
            if let Some(node) = dst_cell_nodes.get(c.cell_idx)
                && let Some(span) = node.get("span")
            {
                let cs = span.num(0).map(|v| v.round() as i64).unwrap_or(1);
                let rs = span.num(1).map(|v| v.round() as i64).unwrap_or(1);
                if cs > 1 || rs > 1 {
                    return Err("Cannot paste into merged cells".into());
                }
            }
        }
        let mut coords: HashSet<(usize, usize)> = HashSet::with_capacity(cells.len());
        let (mut min_r, mut max_r, mut min_c, mut max_c) = (usize::MAX, 0usize, usize::MAX, 0usize);
        for c in &cells {
            min_r = min_r.min(c.row);
            max_r = max_r.max(c.row);
            min_c = min_c.min(c.col);
            max_c = max_c.max(c.col);
            coords.insert((c.row, c.col));
        }
        if (max_r - min_r + 1) * (max_c - min_c + 1) != coords.len() {
            return Err("Selected cells must form a contiguous block".into());
        }
        let src_cols = src_table
            .get("column_count")
            .and_then(|c| c.num(0))
            .map(|v| (v.round() as usize).max(1))
            .unwrap_or(1);
        let src_cells: Vec<&Sexpr> = src_table
            .get("cells")
            .into_iter()
            .flat_map(|c| c.all("table_cell"))
            .collect();
        if src_cells.is_empty() {
            return Ok(false);
        }
        let src_rows = (src_cells.len() + src_cols - 1) / src_cols;
        let src_widths: Vec<f64> = src_table
            .get("column_widths")
            .map(|n| n.items().iter().skip(1).filter_map(|v| v.text().parse::<f64>().ok()).collect())
            .unwrap_or_default();
        let src_heights: Vec<f64> = src_table
            .get("row_heights")
            .map(|n| n.items().iter().skip(1).filter_map(|v| v.text().parse::<f64>().ok()).collect())
            .unwrap_or_default();

        // Expand target table rows/columns when the pasted block extends past current bounds.
        let mut dst_rows = dst_cell_nodes.len() / dst_cols_init;
        let mut dst_cols = dst_cols_init;
        let need_rows = (min_r + src_rows).saturating_sub(dst_rows);
        let need_cols = (min_c + src_cols).saturating_sub(dst_cols);
        if need_rows > 0 || need_cols > 0 {
            for _ in 0..need_rows {
                if let super::table_edits::TableEditOutcome::Updated(next) =
                    super::table_edits::plan_table_edit(&dst_node, super::TableOp::AddRowBelow, None)?
                {
                    dst_node = next;
                    dst_rows += 1;
                }
            }
            for _ in 0..need_cols {
                if let super::table_edits::TableEditOutcome::Updated(next) =
                    super::table_edits::plan_table_edit(&dst_node, super::TableOp::AddColAfter, None)?
                {
                    dst_node = next;
                    dst_cols += 1;
                }
            }
            // Apply clipboard column widths / row heights for newly added columns / rows and relayout.
            let mut widths: Vec<f64> = dst_node
                .get("column_widths")
                .map(|n| n.items().iter().skip(1).filter_map(|v| v.text().parse::<f64>().ok()).collect())
                .unwrap_or_default();
            let mut heights: Vec<f64> = dst_node
                .get("row_heights")
                .map(|n| n.items().iter().skip(1).filter_map(|v| v.text().parse::<f64>().ok()).collect())
                .unwrap_or_default();
            for i in 0..need_cols {
                let dst_c = dst_cols - need_cols + i;
                let src_c = dst_c.saturating_sub(min_c);
                if let (Some(slot), Some(&w)) = (widths.get_mut(dst_c), src_widths.get(src_c))
                    && w > 0.0
                {
                    *slot = w;
                }
            }
            for i in 0..need_rows {
                let dst_r = dst_rows - need_rows + i;
                let src_r = dst_r.saturating_sub(min_r);
                if let (Some(slot), Some(&h)) = (heights.get_mut(dst_r), src_heights.get(src_r))
                    && h > 0.0
                {
                    *slot = h;
                }
            }
            if widths.len() == dst_cols
                && heights.len() == dst_rows
                && let Some((laid, _, _, _)) = super::table_edits::plan_edit_table(&dst_node, board, &[], &widths, &heights)?
            {
                dst_node = laid;
            }
        }

        // A new cell is a copy of one on the clipboard, and what is pasted into a cell is its text, the look of the text
        // and the fill. Margins and knockout of a cell that was there stay.
        let dst_cells = dst_node.get_mut("cells").ok_or("Target table has no cells")?;
        let take = |to: &mut Sexpr, from: &Sexpr, keys: &[&str]| {
            for key in keys {
                match from.get(key) {
                    Some(n) => to.set(n.clone()),
                    None => to.items_mut().retain(|n| n.key() != *key),
                }
            }
        };
        let (old_rows, old_cols) = (dst_rows - need_rows, dst_cols - need_cols);
        for (i, cell) in dst_cells.items_mut().iter_mut().filter(|n| n.key() == "table_cell").enumerate() {
            let (row, col) = (i / dst_cols, i % dst_cols);
            let from = if col >= old_cols {
                Some((if row < src_rows { row } else { 0 }, col - min_c))
            } else if row >= old_rows {
                // KiCad puts each cell of a new row before the one it put last.
                let turned = old_cols - 1 - col;
                Some((row - min_r, if turned < src_cols { turned } else { 0 }))
            } else {
                None
            };
            if let Some(model) = from.and_then(|(r, c)| src_cells.get(r * src_cols + c)) {
                take(cell, model, &["margins", "effects", "fill", "knockout"]);
            }
            let Some(source) = row.checked_sub(min_r).zip(col.checked_sub(min_c)).filter(|(r, c)| *r < src_rows && *c < src_cols).and_then(|(r, c)| src_cells.get(r * src_cols + c)) else { continue };
            let words = quote(&source.arg(0));
            if cell.items().len() > 1 { cell.items_mut()[1] = words } else { cell.items_mut().push(words) }
            take(cell, source, &["effects", "fill"]);
        }
        let batch = Batch { put: vec![dst_node], ..Batch::default() };
        self.commit_batch(actor, "Paste Cells", batch)?;
        Ok(true)
    }

    /// Bring in what `copy_out` or KiCad copied, moved by `delta`. `numbers` tells what the
    /// project has; without it symbols lose their numbers. The numbers of symbols
    /// whose own are free stay, so that cut and paste moves a part.
    pub(super) fn paste(&mut self, actor: &str, text: &str, delta: XY, numbers: Option<&Numbers>) -> R<Vec<u64>> {
        let mut clip = Clip::parse(text)?;
        let board = self.kind == KB_DOC_BOARD;
        if clip.board != board {
            return Err(wrong_kind(clip.board));
        }
        let original_sheets: HashMap<usize, Sexpr> = clip
            .items
            .iter()
            .enumerate()
            .filter(|(_, n)| n.key() == "sheet")
            .map(|(i, n)| (i, n.clone()))
            .collect();
        let renewed = renew(&mut clip.items);
        for chain in &mut clip.net_chains {
            if let Sexpr::List(children) = chain {
                for child in children.iter_mut() {
                    if child.key() == "terminal_pad"
                        && let Some(fresh) = renewed.get(&child.arg(0).to_lowercase())
                    {
                        *child = list("terminal_pad", [quote(&fresh.arg(0))]);
                    }
                }
            }
        }
        clip.items.iter_mut().for_each(|n| board_edits::shift(n, delta));
        let mut batch = Batch { join: !board, ..Batch::default() };
        let mut keys = vec![];
        if board {
            // Modern clipboard polygons already include the edge thickness.
            if clip.version.as_ref().and_then(|v| v.num(0)).is_some_and(|v| v >= fill::UNSTROKED_SINCE as f64)
                && clip.items.iter().any(|n| n.key() == "zone") && self.file_version()? < fill::UNSTROKED_SINCE
            {
                for n in clip.items.iter_mut().filter(|n| n.key() == "zone") {
                    fill::unstroked(n);
                }
            }
            let version = self.file_version()?;
            clip.items.iter().try_for_each(|n| zone_settings::fits(n, version))?;
            clip.items
                .iter()
                .try_for_each(|n| footprint_format::holds(n, "kicad_pcb", version))?;
            for n in &mut clip.items {
                footprint_format::lighten(n, version);
            }
            let clip_from = clip
                .version
                .as_ref()
                .and_then(|v| v.num(0))
                .map(|v| v.round() as i64);
            convert_clip_items_for_version(&mut clip.items, clip_from, version);
            let grown = self.grown_for(&clip)?;
            let layers = clip.layers.as_ref().filter(|_| clip.appended);
            // What was copied here is often still here, and tells at once that its link is taken.
            let before: Vec<_> = renewed.keys().filter_map(|k| uuid_words(k)).collect();
            self.fit_board(&mut clip.items, layers, !clip.appended, &before)?;
            for n in grown {
                keys.push(sections::section_id(n.key())?);
                batch.put.push(n);
            }
        } else {
            for (name, def) in self.fit_sheet(&mut clip, numbers, &original_sheets)? {
                let (mut hi, mut lo) = (0, 0);
                status("symbol definition ID", unsafe { api().kb_definition_id(name.as_ptr(), name.len(), &mut hi, &mut lo) })?;
                keys.push((hi, lo));
                batch.put.push(def);
            }
        }
        let select_group_uuid = clip
            .select_group
            .as_deref()
            .and_then(|old| renewed.get(&old.to_lowercase()))
            .map(|u| u.arg(0));
        // An area comes with vias of its own, which are worked out anew where it lands.
        let stitched: HashSet<String> = clip.items.iter().filter(|n| stitching::is(n)).filter_map(|n| n.get("members"))
            .flat_map(|m| (1..m.items().len()).map(|i| m.arg(i - 1).to_lowercase())).collect();
        for n in clip.items {
            let item_uuid = n.get("uuid").ok_or("The item has no UUID")?.arg(0);
            keys.push(uuid_words(&item_uuid).ok_or("Invalid item UUID")?);
            if let Some(want) = &select_group_uuid {
                if n.key() == "group" && item_uuid.eq_ignore_ascii_case(want) {
                    batch.made.push(batch.put.len());
                }
            } else if stitching::is(&n) || !matches!(n.key(), "group" | "generated" | "constraint") && !stitched.contains(&item_uuid.to_lowercase()) {
                // A non-drawing group must not be moved a second time with its members.
                batch.made.push(batch.put.len());
            }
            batch.put.push(n);
        }
        let filed = |n: &Sexpr| match n.key() {
            "symbol" => change_symbol::filed(n),
            _ => sections::as_filed(n),
        };
        let label = clip.undo_label.as_deref().unwrap_or("Paste");
        self.commit_keyed(actor, label, batch, keys, if board { append_board::filed } else { filed })
    }

    /// Collect `(id, name)` for every top-level board zone (excluding footprint zones and
    /// UUID-less auto-generated teardrop zones).
    pub(crate) fn board_zone_names_by_id(&self) -> R<Vec<(u64, String)>> {
        let mut out = Vec::new();
        for (t, &id) in self.items.iter().zip(&self.ids) {
            if t.kind == KB_ITEM_ZONE && t.parent == KB_NONE && (t.uuid_hi | t.uuid_lo) != 0 {
                let n = sexpr::parse(&figures::without_fills(&self.source(*t)?)).map_err(|e| format!("Item parse: {e:?}"))?;
                let name = n.get("name").map(|nm| nm.arg(0)).unwrap_or_default();
                out.push((id, name));
            }
        }
        Ok(out)
    }

    /// Collect all non-empty names of top-level board zones (excluding footprint zones).
    pub(super) fn board_zone_names(&self) -> R<HashSet<String>> {
        let mut used = HashSet::new();
        for (_, name) in self.board_zone_names_by_id()? {
            if !name.is_empty() {
                used.insert(name);
            }
        }
        Ok(used)
    }

    /// `coming` are the layers that this paste brings.
    /// `unique_zone_names` is true for normal board paste (`isNew` in KiCad's
    /// `placeBoardItems`, `pcb_control.cpp:1978,2068`) and false for Append Board / design blocks.
    /// `before` are the UUIDs that the items had.
    fn fit_board(&mut self, items: &mut [Sexpr], coming: Option<&Sexpr>, unique_zone_names: bool, before: &[(u64, u64)]) -> R<()> {
        for n in items.iter().filter(|n| n.key() != "footprint") {
            for layer in n.all("layer").map(|l| l.arg(0)).chain(n.all("layers").flat_map(|l| (0..l.items().len() - 1).map(|i| l.arg(i)))) {
                if !layer.contains(['*', '&']) && !coming.is_some_and(|c| c.items().iter().skip(1).any(|l| l.arg(0) == layer)) {
                    self.known_layer(&layer)?;
                }
            }
        }
        if items.iter().any(|n| n.key() != "zone" && (n.get("net").is_some() || n.all("pad").any(|p| p.get("net").is_some()))) {
            // A board with only pads can still use a numbered net table.
            let legacy = self.named_nets().is_err() || !self.items.iter().any(|t|
                t.net_len > 0 && matches!(t.kind, KB_ITEM_TRACK | KB_ITEM_VIA | KB_ITEM_ZONE));
            let known = if legacy { self.codes_of(items)? } else { None };
            if let Some(codes) = known {
                for item in items.iter_mut() {
                    if item.key() == "zone" { number_zone(item, &codes) } else { number_nets(item, &codes)? }
                }
            } else if legacy {
                let board = sexpr::parse(&decode_snapshot(self.render()?)?).map_err(|e| e.to_string())?;
                let codes: HashMap<_, _> = board.all("net").filter_map(|n| Some((n.arg(1), n.arg(0).parse::<u32>().ok()?))).collect();
                if !codes.is_empty() {
                    // Top-level zones get both net and net_name in prepare_zones.
                    for item in items.iter_mut().filter(|n| n.key() != "zone") { number_nets(item, &codes)?; }
                }
            }
        }
        let named_zone = |n: &Sexpr| n.key() == "zone" && n.get("net").is_some_and(|net| net.num(0).is_none() && !net.arg(0).is_empty());
        if self.file_version()? < fill::NAMED_NETS_SINCE && items.iter().any(named_zone) && let Some(codes) = self.codes_of(items)? {
            items.iter_mut().filter(|n| n.key() == "zone").for_each(|n| number_zone(n, &codes));
        }
        // One part of the schematic is one footprint: the link goes along only where it is free.
        let (mut linked, mut moved) = (HashSet::new(), None);
        if items.iter().any(|n| n.key() == "footprint") {
            if let Some(t) = self.items.iter().find(|t| t.kind == KB_ITEM_FOOTPRINT) {
                moved = Some(self.expression(*t)?.get("transform").is_some());
            }
            linked = self.taken_links(items.iter().filter(|n| n.key() == "footprint").filter_map(link_of).collect(), before)?;
        }
        // A board without any goes by its version.
        const TRANSFORMED_SINCE: i64 = 20260616;
        if moved.is_none() && items.iter().any(|n| n.key() == "footprint") {
            moved = self.file_version().ok().map(|v| v >= TRANSFORMED_SINCE);
        }
        for n in items.iter_mut().filter(|n| n.key() == "footprint") {
            if let Some(newer) = moved {
                placed_as(n, newer)?;
            }
            n.items_mut().retain(|c| !matches!(c.key(), "version" | "generator" | "generator_version"));
            if link_of(n).is_some_and(|link| !linked.insert(link)) {
                n.items_mut().retain(|c| !matches!(c.key(), "path" | "sheetname" | "sheetfile"));
            }
        }
        let named = |n: &Sexpr| n.key() == "zone" && n.get("name").is_some_and(|name| !name.arg(0).is_empty());
        if unique_zone_names && items.iter().any(named) {
            let mut used_zones = self.board_zone_names()?;
            for n in items.iter_mut() {
                deduplicate_zone_name(n, &mut used_zones);
            }
        }
        Ok(())
    }

    /// Fit symbols and hierarchical sheets to this sheet. Gives the definitions it lacks, with the names they go by here.
    fn fit_sheet(&mut self, clip: &mut Clip, numbers: Option<&Numbers>, original_sheets: &HashMap<usize, Sexpr>) -> R<Vec<(String, Sexpr)>> {
        let sheet = sexpr::parse(&decode_snapshot(self.render()?)?).map_err(|e| e.to_string())?;
        let paths = self.copies(&sheet)?;
        let mut names: HashMap<String, String> = HashMap::new();
        let mut added: Vec<(String, Sexpr)> = vec![];
        for n in clip.items.iter_mut().filter(|n| n.key() == "symbol") {
            let name = name_of(n).ok_or("A symbol without a library name")?;
            let here = match names.get(&name) {
                Some(here) => here.clone(),
                None => {
                    let id = n.get("lib_id").map(|l| l.arg(0)).unwrap_or_default();
                    let here = self.fit_definition(&name, &id, clip.definitions.iter().find(|d| d.arg(0) == name), &sheet, &mut added)?;
                    names.insert(name.clone(), here.clone());
                    here
                }
            };
            if here != name {
                n.items_mut().retain(|c| c.key() != "lib_name");
                n.items_mut().insert(1, list("lib_name", [quote(&here)]));
            }
            if numbers.is_none() {
                placement::unnumber(n);
            }
            let reference = reference_of(n).unwrap_or_default();
            let unit = n.get("unit").and_then(|u| u.num(0)).unwrap_or(1.);
            let mut own = paths.clone();
            for path in own.items_mut().iter_mut().filter(|p| p.key() == "project").flat_map(|p| p.items_mut()).filter(|p| p.key() == "path") {
                *path = list("path", [quote(&path.arg(0)), list("reference", [quote(&reference)]), list("unit", [num(unit)])]);
            }
            n.items_mut().retain(|c| c.key() != "instances");
            n.items_mut().push(own);
        }
        if let Some(numbers) = numbers {
            self.renumber_clip(clip, numbers, &sheet, &added)?;
        }
        self.fit_sheets(&mut clip.items, &sheet, original_sheets, numbers)?;
        Ok(added)
    }
    /// Names, pages and suffixes for the new sheets among `items`, which come to `sheet`.
    pub(super) fn fit_sheets(&self, items: &mut [Sexpr], sheet: &Sexpr, original_sheets: &HashMap<usize, Sexpr>, numbers: Option<&Numbers>) -> R<()> {
        let paths = self.copies(sheet)?;
        let dest_file = (!self.file.as_os_str().is_empty()).then_some(self.file.as_path());
        let lookup = crate::editors::schematic_hierarchy::SheetPaths::load(&self.project_file());
        fit_pasted_sheets_for(items, sheet, &paths, &self.folder, dest_file, &lookup, original_sheets, numbers.and_then(|n| n.suffixes.as_ref()))
    }
    /// Number what is new on `sheet`, beside what the project and the sheet have.
    pub(super) fn renumber(&self, items: &mut [Sexpr], numbers: &Numbers, sheet: &Sexpr) -> R<()> {
        let definitions: Vec<Sexpr> = sheet
            .get("lib_symbols")
            .into_iter()
            .flat_map(|lib| lib.all("symbol").cloned())
            .collect();
        let symbols = partition_duplicate_symbols(items, &definitions, numbers.power_only);
        self.renumber_some(symbols, numbers, sheet, &definitions, false)
    }
    fn renumber_clip(
        &self,
        clip: &mut Clip,
        numbers: &Numbers,
        sheet: &Sexpr,
        added: &[(String, Sexpr)],
    ) -> R<()> {
        let Clip { items, definitions, as_written, reset_annotations, .. } = clip;
        let all_defs = combined_clip_definitions(added, definitions, sheet);
        let meant = |n: &Sexpr| n.key() == "symbol" && (!*as_written || paste_special::always(n, &all_defs));
        self.renumber_some(items.iter_mut().filter(|n| meant(n)).collect(), numbers, sheet, &all_defs, *reset_annotations)
    }
    fn renumber_some(
        &self,
        mut symbols: Vec<&mut Sexpr>,
        numbers: &Numbers,
        sheet: &Sexpr,
        definitions: &[Sexpr],
        reset_numbers: bool,
    ) -> R<()> {
        let mut numbers = numbers.clone();
        numbers.taken.extend(references(sheet));
        let (project, here) = self.copy();
        if numbers.copies.is_empty() {
            let paths = self.copies(sheet)?;
            let own = paths.all("project").find(|p| p.arg(0) == project).or(paths.all("project").next());
            numbers.copies = own.into_iter().flat_map(|p| p.all("path")).map(|p| (p.arg(0), 0)).collect();
        }
        number_with_defs(&mut symbols, project, here, &numbers, definitions, reset_numbers);
        Ok(())
    }
    /// The copies of this sheet, as its symbols list them.
    pub(super) fn copies(&self, sheet: &Sexpr) -> R<Sexpr> {
        if let Some(own) = sheet.all("symbol").find_map(|s| s.get("instances")) {
            return Ok(own.clone());
        }
        let (project, here) = self.copy();
        let path = match here {
            Some(here) => here.to_owned(),
            None => format!("/{}", sheet.get("uuid").ok_or("Missing root sheet UUID")?.arg(0)),
        };
        Ok(list("instances", [list("project", [quote(project), list("path", [quote(&path)])])]))
    }
    /// The name `def` goes by on this sheet: its own, or another where the sheet has a different
    /// drawing under that one.
    fn fit_definition(&self, name: &str, id: &str, def: Option<&Sexpr>, sheet: &Sexpr, added: &mut Vec<(String, Sexpr)>) -> R<String> {
        let own = |name: &str| sheet.get("lib_symbols").and_then(|l| l.all("symbol").find(|d| d.arg(0) == name));
        let found;
        let def = match def {
            Some(def) => def,
            None if own(name).is_some() => return Ok(name.to_owned()),
            None => {
                found = self.definition(id)?;
                &found
            }
        };
        let base = name.rsplit(':').next().unwrap_or(name);
        let others = (1..).map(|n| format!("{base}_{n}"));
        for name in std::iter::once(name.to_owned()).chain(others) {
            let there = own(&name).or_else(|| added.iter().find(|a| a.0 == name).map(|a| &a.1));
            match there {
                Some(there) if change_symbol::drawing(there) == change_symbol::drawing(def) => return Ok(name),
                Some(_) => {}
                None => {
                    let def = if name == def.arg(0) { def.clone() } else { renamed(def, &name) };
                    added.push((name.clone(), def));
                    return Ok(name);
                }
            }
        }
        unreachable!("endless names")
    }
}
/// The definition a placed symbol is drawn from.
pub(super) fn name_of(n: &Sexpr) -> Option<String> {
    n.get("lib_name").or(n.get("lib_id")).map(|l| l.arg(0))
}
fn wrong_kind(board: bool) -> String {
    format!("The clipboard has parts of a {}", if board { "board. Paste them on a board" } else { "schematic. Paste them on a sheet" })
}

/// Read the text on a clipboard and draw it, for a `board` or a sheet.
/// Items copied from a sheet as Repeat Last Item puts them down again: with the next number in a label.
pub fn counted_clip(text: &str) -> R<String> {
    let text = paste_special::without_note(text);
    let mut clip = Clip::parse(text)?;
    let labels = clip.items.iter_mut().filter(|n| matches!(n.key(), "label" | "global_label" | "hierarchical_label"));
    let mut out = String::new();
    let mut any = false;
    for n in labels {
        let next = crate::editors::tools::counted_on(&n.arg(0));
        n.items_mut()[1] = quote(&next);
        any = true;
    }
    if !any {
        return Ok(text.into());
    }
    out += &list("lib_symbols", clip.definitions).to_file();
    clip.items.iter().for_each(|n| out.push_str(&n.to_file()));
    Ok(out)
}
/// Whether this is one symbol, which follows the cursor when it is repeated.
pub fn is_symbol_clip(text: &str) -> bool {
    Clip::parse(text).is_ok_and(|c| matches!(&c.items[..], [n] if n.key() == "symbol"))
}

pub fn glimpse(text: &str, board: bool) -> R<Glimpse> {
    glimpse_after(text, board, &[])
}
/// The same once it was flipped and turned.
pub fn glimpse_after(text: &str, board: bool, then: &[Edit]) -> R<Glimpse> {
    let clip = Clip::parse(text)?;
    if clip.board != board {
        return Err(wrong_kind(clip.board));
    }
    let shapes = Doc::drawn_from(clip.document().as_bytes())?.seen_after(then)?;
    Ok(Glimpse { board, shapes })
}

fn combined_clip_definitions(added: &[(String, Sexpr)], clip_defs: &[Sexpr], sheet: &Sexpr) -> Vec<Sexpr> {
    let mut all_defs: Vec<Sexpr> = added.iter().map(|(_, def)| def.clone()).collect();
    all_defs.extend(clip_defs.iter().cloned());
    if let Some(lib) = sheet.get("lib_symbols") {
        all_defs.extend(lib.all("symbol").cloned());
    }
    all_defs
}

fn partition_duplicate_symbols<'a>(
    items: &'a mut [Sexpr],
    definitions: &[Sexpr],
    power_only: bool,
) -> Vec<&'a mut Sexpr> {
    let mut to_number = Vec::new();
    for n in items.iter_mut().filter(|n| n.key() == "symbol") {
        if power_only && !paste_special::always(n, definitions) {
            placement::unnumber(n);
        } else {
            to_number.push(n);
        }
    }
    to_number
}

#[cfg(test)]
mod power_only_duplicate_tests {
    use super::*;

    #[test]
    fn power_only_duplicate_clears_ordinary_ref_and_numbers_power_symbols() {
        let defs = vec![
            sexpr::parse(r#"(symbol "Device:R")"#).unwrap(),
            sexpr::parse(r#"(symbol "power:GND" (power))"#).unwrap(),
            sexpr::parse(r#"(symbol "power:MY_GND" (extends "GND"))"#).unwrap(),
        ];
        let mut items = vec![
            sexpr::parse(
                r#"(symbol (lib_id "Device:R") (unit 1) (property "Reference" "R17") (property "Value" "10k") (instances (project "p" (path "/root" (reference "R17") (unit 1)))))"#,
            )
            .unwrap(),
            sexpr::parse(
                r##"(symbol (lib_id "power:GND") (unit 1) (property "Reference" "#PWR01") (property "Value" "GND") (instances (project "p" (path "/root" (reference "#PWR01") (unit 1)))))"##,
            )
            .unwrap(),
            sexpr::parse(
                r#"(symbol (lib_id "power:MY_GND") (unit 1) (property "Reference" "PWR1") (property "Value" "MY_GND") (instances (project "p" (path "/root" (reference "PWR1") (unit 1)))))"#,
            )
            .unwrap(),
        ];
        let numbers = Numbers {
            taken: vec!["R17".into(), "#PWR01".into(), "PWR1".into()],
            parts: vec![],
            copies: vec![("/root".into(), 0)],
            by_page: false,
            shared: false,
            power_only: true,
            sort_by_y: false,
            suffixes: None,
        };
        let mut to_number = partition_duplicate_symbols(&mut items, &defs, numbers.power_only);
        assert_eq!(to_number.len(), 2, "only #PWR01 and derived PWR1 should be numbered");
        number(&mut to_number, "p", Some("/root"), &numbers);

        assert_eq!(reference_of(&items[0]).as_deref(), Some("R?"));
        assert_eq!(reference_of(&items[1]).as_deref(), Some("#PWR02"));
        assert_eq!(reference_of(&items[2]).as_deref(), Some("PWR2"));

        // Shared sheet copies (`/A`, `/B`) with `shared = true`:
        // Mixed `R17` + derived custom `PWR1` must exempt `PWR1` per-symbol whether `power_only` is
        // `false` (auto-on Duplicate & Paste Unique: `R18`/`R18`, `PWR2`/`PWR3`) OR `true` (`R?`/`R?`, `PWR2`/`PWR3`).
        for power_only in [false, true] {
            let mut shared_items = vec![
                sexpr::parse(
                    r#"(symbol (lib_id "Device:R") (unit 1) (property "Reference" "R17") (property "Value" "10k") (instances (project "p" (path "/A" (reference "R17") (unit 1)) (path "/B" (reference "R17") (unit 1)))))"#,
                )
                .unwrap(),
                sexpr::parse(
                    r#"(symbol (lib_id "power:MY_GND") (unit 1) (property "Reference" "PWR1") (property "Value" "MY_GND") (instances (project "p" (path "/A" (reference "PWR1") (unit 1)) (path "/B" (reference "PWR1") (unit 1)))))"#,
                )
                .unwrap(),
            ];
            let shared_numbers = Numbers {
                taken: vec!["R17".into(), "PWR1".into()],
                parts: vec![],
                copies: vec![("/A".into(), 0), ("/B".into(), 0)],
                by_page: false,
                shared: true,
                power_only,
                sort_by_y: false,
            suffixes: None,
            };
            let mut to_num = partition_duplicate_symbols(&mut shared_items, &defs, shared_numbers.power_only);
            number_with_defs(&mut to_num, "p", Some("/A"), &shared_numbers, &defs, false);
            if power_only {
                assert_eq!(instances::reference(&shared_items[0], "p", Some("/A")).as_deref(), Some("R?"));
                assert_eq!(instances::reference(&shared_items[0], "p", Some("/B")).as_deref(), Some("R?"));
            } else {
                assert_eq!(instances::reference(&shared_items[0], "p", Some("/A")).as_deref(), Some("R18"));
                assert_eq!(instances::reference(&shared_items[0], "p", Some("/B")).as_deref(), Some("R18"));
            }
            assert_eq!(instances::reference(&shared_items[1], "p", Some("/A")).as_deref(), Some("PWR2"));
            assert_eq!(instances::reference(&shared_items[1], "p", Some("/B")).as_deref(), Some("PWR3"));
        }

        // Cross-project Paste alias case: destination already has non-power `power:MY`,
        // `fit_definition` stores incoming power def as `power:MY_1` in `added` and sets `(lib_name "power:MY_1")`.
        let dest_sheet = sexpr::parse(r#"(kicad_sch (lib_symbols (symbol "power:MY")))"#).unwrap();
        let clip_defs = vec![sexpr::parse(r#"(symbol "power:MY" (power))"#).unwrap()];
        let added = vec![("power:MY_1".to_owned(), sexpr::parse(r#"(symbol "power:MY_1" (power))"#).unwrap())];
        let all_defs = combined_clip_definitions(&added, &clip_defs, &dest_sheet);
        let mut aliased = vec![
            sexpr::parse(
                r#"(symbol (lib_name "power:MY_1") (lib_id "power:MY") (unit 1) (property "Reference" "PWR?") (property "Value" "MY") (instances (project "p" (path "/A" (reference "PWR?") (unit 1)) (path "/B" (reference "PWR?") (unit 1)))))"#,
            )
            .unwrap(),
        ];
        assert!(paste_special::always(&aliased[0], &all_defs), "aliased MY_1 power def in added must match always()");
        let paste_numbers = Numbers {
            taken: vec!["PWR1".into()],
            parts: vec![],
            copies: vec![("/A".into(), 0), ("/B".into(), 0)],
            by_page: false,
            shared: true,
            power_only: false,
            sort_by_y: false,
            suffixes: None,
        };
        let mut to_num: Vec<&mut Sexpr> = aliased.iter_mut().collect();
        number_with_defs(&mut to_num, "p", Some("/A"), &paste_numbers, &all_defs, false);
        assert_eq!(instances::reference(&aliased[0], "p", Some("/A")).as_deref(), Some("PWR2"));
        assert_eq!(instances::reference(&aliased[0], "p", Some("/B")).as_deref(), Some("PWR3"));
    }

    #[test]
    fn standalone_footprint_paste_falls_back_to_item_version_without_double_converting() {
        let standalone = r#"(footprint "R:R_0603" (version 20261031) (layer "F.Cu") (uuid "00000000-0000-4000-8000-000000000001")
            (fp_text user "Hi" (at 0 0) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15) (bold yes)))))"#;
        let mut clip = Clip::parse(standalone).unwrap();
        assert!(clip.version.is_none());
        convert_clip_items_for_version(&mut clip.items, None, 20260206);
        let thick = clip.items[0]
            .get("fp_text")
            .unwrap()
            .at(&["effects", "font", "thickness"])
            .unwrap()
            .num(0)
            .unwrap();
        assert!((thick - 0.24).abs() < 1e-4, "expected 0.15 * 1.6 = 0.24, got {thick}");

        // When enclosing clip.version is already 20260206 (e.g. post-fitted()), it is authoritative
        // and does not re-convert even if the item still carries `(version 20261031)`.
        let mut already_converted = Clip::parse(standalone).unwrap();
        convert_clip_items_for_version(&mut already_converted.items, Some(20260206), 20260206);
        let unchanged = already_converted.items[0]
            .get("fp_text")
            .unwrap()
            .at(&["effects", "font", "thickness"])
            .unwrap()
            .num(0)
            .unwrap();
        assert!((unchanged - 0.15).abs() < 1e-4, "expected unchanged 0.15, got {unchanged}");
    }
}

fn convert_clip_items_for_version(items: &mut [Sexpr], clip_from: Option<i64>, version: i64) {
    let thin = crate::editors::text_style::PLAIN_PEN as i64;
    let pic = footprint_format::PICTURE_DPI_SINCE;
    for n in items {
        let from = clip_from.or_else(|| {
            n.get("version")
                .and_then(|v| v.num(0))
                .map(|v| v.round() as i64)
        });
        if let Some(from) = from {
            if (from < thin) != (version < thin) {
                footprint_format::pens(n, version < thin);
            }
            if (from < pic) != (version < pic) {
                footprint_format::pictures(n, version < pic);
            }
        }
    }
}

#[cfg(test)]
#[path = "clipboard_tests.rs"]
mod tests;
