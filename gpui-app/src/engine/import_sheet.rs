//! KiCad's Import Sheet: everything on another sheet's file as a clip that the pointer carries. What a sheet says
//! depends on the version of its file (`m_requiredVersion` in `sch_io_kicad_sexpr_parser.cpp`), so it is put in the
//! words of the open one before.
use super::*;
use std::path::{Component, Path, PathBuf};

/// KiCad 8, the first whose sheets this program takes in.
const READ_SINCE: i64 = 20231120;
/// Until then a `~` was a word for nothing.
const TILDE_IS_TEXT: i64 = 20250318;
/// Symbols say how many body styles they have.
const STYLES_SAID: i64 = 20250827;
const PICTURES_MENDED: i64 = 20260623;
/// Groups with a library id. KiCad 9 writes older ones.
const GROUPED_SINCE: i64 = 20250513;
/// Clip header flag: renumber symbols starting from the sheet start while keeping multi-unit packages together.
pub(super) const RESET_ANNOTATIONS: &str = "reset_annotations";

/// A sheet to be put down on another one.
#[derive(Debug)]
pub struct Imported {
    pub clip: String,
    /// KiCad's `designBlockAnchor`: topmost, then leftmost connection point (or item position if none).
    pub anchor: [f64; 2],
    /// How many sheets are on it. The parts in those keep the numbers they have.
    pub sheets: usize,
    /// What a paste has no place for.
    pub left: Vec<String>,
    /// True when `place_as_group` was requested but the open sheet is older than KiCad 9.
    pub group_skipped_old_format: bool,
}

/// Options for placing a schematic design block's contents (Step 2a).
#[derive(Clone, Debug)]
pub struct DesignBlockPlaceOptions {
    pub lib_id: String,
    pub block_name: String,
    pub place_as_group: bool,
    pub keep_annotations: bool,
    pub auto_annotate: bool,
    pub existing_groups: HashSet<String>,
}

/// KiCad's `UniqueGroupName` (`eeschema/tools/sch_tool_utils.cpp:608-629`):
/// returns `base` if unused, else `base1`, `base2`, ...
pub fn unique_group_name(base: &str, existing: &HashSet<String>) -> String {
    if !existing.contains(base) {
        return base.to_string();
    }
    for n in 1u64.. {
        let cand = format!("{base}{n}");
        if !existing.contains(&cand) {
            return cand;
        }
    }
    base.to_string()
}

fn keep_top_left(best: &mut Option<[f64; 2]>, cand: [f64; 2]) {
    let better = match *best {
        None => true,
        Some(b) => cand[1] < b[1] - 1e-9 || ((cand[1] - b[1]).abs() <= 1e-9 && cand[0] < b[0] - 1e-9),
    };
    if better {
        *best = Some(cand);
    }
}

fn symbol_pin_pos(
    sx: f64,
    sy: f64,
    angle_deg: i64,
    mirror_x: bool,
    mirror_y: bool,
    px: f64,
    py: f64,
) -> [f64; 2] {
    let a = angle_deg.rem_euclid(360);
    let (rx, ry) = match a {
        90 => (-py, px),
        180 => (-px, -py),
        270 => (py, -px),
        _ => (px, py),
    };
    let dx = if mirror_y { -rx } else { rx };
    let dy = if mirror_x { ry } else { -ry };
    [sx + dx, sy + dy]
}

fn lib_symbol_pins(lib_symbols: &Sexpr, name: &str, unit: u32, body_style: u32) -> Vec<[f64; 2]> {
    let Some(def) = lib_symbols.all("symbol").find(|d| d.arg(0) == name) else {
        return Vec::new();
    };
    let mut pins = Vec::new();
    if let Some(ext) = def.get("extends").map(|e| e.arg(0)) {
        pins.extend(lib_symbol_pins(lib_symbols, &ext, unit, body_style));
    }
    for sub in def.all("symbol") {
        // Sub-symbol names end in `_<unit>_<style>`, e.g. `R_0_1` or `LM358_1_1`.
        let sub_name = sub.arg(0);
        let mut parts = sub_name.rsplit('_');
        let sub_style = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        let sub_unit = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        let unit_ok = sub_unit == 0 || sub_unit == unit;
        let style_ok = sub_style == 0 || sub_style == body_style;
        if !unit_ok || !style_ok {
            continue;
        }
        for pin in sub.all("pin") {
            if let Some(at) = pin.get("at") {
                if let (Some(px), Some(py)) = (at.num(0), at.num(1)) {
                    pins.push([px, py]);
                }
            }
        }
    }
    pins
}

/// KiCad's `designBlockAnchor` (`eeschema/tools/sch_drawing_tools.cpp:740-762`):
/// topmost, then leftmost connection point across all non-group items; if there are no connection
/// points, topmost, then leftmost item position.
pub fn design_block_anchor(items: &[Sexpr], lib_symbols: &Sexpr) -> [f64; 2] {
    let mut conn: Option<[f64; 2]> = None;
    let mut pos: Option<[f64; 2]> = None;

    for item in items {
        if item.key() == "group" {
            continue;
        }
        // 1. Item position (fallback if no connection points exist).
        if let Some(at) = item.get("at") {
            if let (Some(x), Some(y)) = (at.num(0), at.num(1)) {
                keep_top_left(&mut pos, [x, y]);
            }
        } else if let Some(pts) = item.get("pts") {
            if let Some(xy) = pts.all("xy").next() {
                if let (Some(x), Some(y)) = (xy.num(0), xy.num(1)) {
                    keep_top_left(&mut pos, [x, y]);
                }
            }
        } else if let Some(st) = item.get("start").or_else(|| item.get("center")) {
            if let (Some(x), Some(y)) = (st.num(0), st.num(1)) {
                keep_top_left(&mut pos, [x, y]);
            }
        }

        // 2. Connection points.
        match item.key() {
            "wire" | "bus" => {
                if let Some(pts) = item.get("pts") {
                    for xy in pts.all("xy") {
                        if let (Some(x), Some(y)) = (xy.num(0), xy.num(1)) {
                            keep_top_left(&mut conn, [x, y]);
                        }
                    }
                }
            }
            "junction" | "no_connect" | "label" | "global_label" | "hierarchical_label"
            | "netclass_flag" => {
                if let Some(at) = item.get("at") {
                    if let (Some(x), Some(y)) = (at.num(0), at.num(1)) {
                        keep_top_left(&mut conn, [x, y]);
                    }
                }
            }
            "bus_entry" => {
                // KiCad's `SCH_BUS_ENTRY_BASE::GetConnectionPoints`: both `at` and `at + size`.
                if let Some(at) = item.get("at") {
                    if let (Some(x), Some(y)) = (at.num(0), at.num(1)) {
                        keep_top_left(&mut conn, [x, y]);
                        if let Some(sz) = item.get("size") {
                            if let (Some(dx), Some(dy)) = (sz.num(0), sz.num(1)) {
                                keep_top_left(&mut conn, [x + dx, y + dy]);
                            }
                        }
                    }
                }
            }
            "sheet" => {
                for pin in item.all("pin") {
                    if let Some(at) = pin.get("at") {
                        if let (Some(x), Some(y)) = (at.num(0), at.num(1)) {
                            keep_top_left(&mut conn, [x, y]);
                        }
                    }
                }
            }
            "symbol" => {
                if let Some(at) = item.get("at") {
                    if let (Some(sx), Some(sy)) = (at.num(0), at.num(1)) {
                        let angle = at.num(2).unwrap_or(0.0).round() as i64;
                        let mirror_x = item.all("mirror").any(|m| m.arg(0) == "x");
                        let mirror_y = item.all("mirror").any(|m| m.arg(0) == "y");
                        let unit = item.get("unit").and_then(|u| u.num(0)).unwrap_or(1.0).round().max(1.0) as u32;
                        let body_style = item
                            .get("body_style")
                            .or_else(|| item.get("convert"))
                            .and_then(|u| u.num(0))
                            .unwrap_or(1.0)
                            .round()
                            .max(1.0) as u32;
                        let def_name = item
                            .get("lib_name")
                            .or_else(|| item.get("lib_id"))
                            .map(|l| l.arg(0))
                            .unwrap_or_default();
                        for [px, py] in lib_symbol_pins(lib_symbols, &def_name, unit, body_style) {
                            keep_top_left(
                                &mut conn,
                                symbol_pin_pos(sx, sy, angle, mirror_x, mirror_y, px, py),
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }

    conn.or(pos).unwrap_or([0.0, 0.0])
}

enum ImportMode<'a> {
    Sheet { renumber: bool },
    DesignBlock(&'a DesignBlockPlaceOptions),
}

fn imported_inner(
    text: &str,
    from: &Path,
    onto: &Path,
    to: i64,
    mode: ImportMode<'_>,
) -> R<Imported> {
    let verb = match mode {
        ImportMode::Sheet { .. } => "import",
        ImportMode::DesignBlock(_) => "place",
    };
    let name = match mode {
        ImportMode::DesignBlock(opts) if !opts.block_name.is_empty() => opts.block_name.clone(),
        _ => from
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    if !text.trim_start().starts_with("(kicad_sch") {
        return Err(format!("{name} is not a KiCad schematic"));
    }
    let mut whole = sexpr::parse(text).map_err(|e| format!("{name}: {e}"))?;
    let version = whole
        .get("version")
        .and_then(|v| v.arg(0).parse::<i64>().ok())
        .unwrap_or(0);
    if version < READ_SINCE {
        return Err(format!(
            "{name} is from before KiCad 8. Save it once in KiCad to {verb} it"
        ));
    }
    if version > to {
        return Err(format!(
            "{name} is in a newer format than this sheet. Save this one once in the KiCad that {name} is from to {verb} it"
        ));
    }
    in_words_of(&mut whole, version, to);
    let mut left: Vec<String> = whole
        .all("bus_alias")
        .map(|a| format!("bus alias {}", a.arg(0)))
        .collect();
    if whole
        .get("embedded_files")
        .is_some_and(|f| f.get("file").is_some())
    {
        left.push("embedded files".into());
    }
    let own = whole
        .get("uuid")
        .map(|u| format!("/{}", u.arg(0)))
        .unwrap_or_default();
    let (theirs, ours) = (folder_of(from), folder_of(onto));
    let clear_refs = match mode {
        ImportMode::Sheet { renumber } => renumber,
        ImportMode::DesignBlock(opts) => !opts.keep_annotations && !opts.auto_annotate,
    };
    let mut items = vec![];
    let mut sheets = 0;
    for n in whole
        .items()
        .iter()
        .filter(|n| n.key() != "uuid" && identity(n).is_some())
    {
        let mut n = n.clone();
        match n.key() {
            "symbol" => {
                as_shown(&mut n, &own);
                if clear_refs {
                    placement::unnumber(&mut n);
                }
            }
            "sheet" => {
                sheets += 1;
                if let Some(file) = n.sheet_file() {
                    let file = file_from(&file, &theirs, &ours);
                    if let Some(p) = n
                        .items_mut()
                        .iter_mut()
                        .find(|p| p.key() == "property" && sexpr::is_sheet_file(&p.arg(0)))
                    {
                        p.items_mut()[2] = quote(&file);
                    }
                }
            }
            _ => {}
        }
        items.push(n);
    }
    if items.is_empty() {
        return Err(format!("There is nothing on {name} that can be {verb}ed"));
    }
    let definitions = whole
        .get("lib_symbols")
        .cloned()
        .unwrap_or_else(|| list("lib_symbols", []));
    let anchor = design_block_anchor(&items, &definitions);

    let mut group_skipped_old_format = false;
    match mode {
        ImportMode::Sheet { .. } => {
            if to >= GROUPED_SINCE {
                let grouped: HashSet<String> = items
                    .iter()
                    .filter_map(|n| n.get("members"))
                    .flat_map(|m| {
                        m.items()[1..]
                            .iter()
                            .map(|i| i.text().to_lowercase())
                            .collect::<Vec<_>>()
                    })
                    .collect();
                let outer: Vec<String> = items
                    .iter()
                    .filter_map(identity)
                    .map(|u| u.arg(0))
                    .filter(|u| !grouped.contains(&u.to_lowercase()))
                    .collect();
                if outer.len() > 1 {
                    items.push(list(
                        "group",
                        [
                            quote(&name),
                            placement::fresh(),
                            list("members", outer.iter().map(|u| quote(u))),
                        ],
                    ));
                }
            }
        }
        ImportMode::DesignBlock(opts) if opts.place_as_group => {
            if to < GROUPED_SINCE {
                group_skipped_old_format = true;
            } else {
                let grouped: HashSet<String> = items
                    .iter()
                    .filter_map(|n| n.get("members"))
                    .flat_map(|m| {
                        m.items()[1..]
                            .iter()
                            .map(|i| i.text().to_lowercase())
                            .collect::<Vec<_>>()
                    })
                    .collect();
                let outer: Vec<String> = items
                    .iter()
                    .filter_map(identity)
                    .map(|u| u.arg(0))
                    .filter(|u| !grouped.contains(&u.to_lowercase()))
                    .collect();
                if !outer.is_empty() {
                    let gname = unique_group_name(&name, &opts.existing_groups);
                    let mut gchildren = vec![quote(&gname), placement::fresh()];
                    if !opts.lib_id.is_empty() {
                        gchildren.push(list("lib_id", [quote(&opts.lib_id)]));
                    }
                    gchildren.push(list("members", outer.iter().map(|u| quote(u))));
                    items.push(list("group", gchildren));
                }
            }
        }
        ImportMode::DesignBlock(_) => {}
    }

    let mut head = vec![
        list("version", [num(to as f64)]),
        list("generator", [quote("kicad-blood")]),
        definitions,
    ];
    if let ImportMode::DesignBlock(opts) = mode {
        if opts.keep_annotations || clear_refs {
            head.push(list(paste_special::NOTE, [atom("yes")]));
        } else if opts.auto_annotate {
            head.push(list(RESET_ANNOTATIONS, [atom("yes")]));
        }
    }
    Ok(Imported {
        clip: list("kicad_sch", head.into_iter().chain(items)).to_file(),
        anchor,
        sheets,
        left,
        group_skipped_old_format,
    })
}

/// Prepare a schematic design block's contents as a clipboard clip for placement (Step 2a).
pub fn imported_design_block(
    text: &str,
    from: &Path,
    onto: &Path,
    to: i64,
    opts: &DesignBlockPlaceOptions,
) -> R<Imported> {
    imported_inner(text, from, onto, to, ImportMode::DesignBlock(opts))
}

/// The sheet in `text`, from the file `from`, to go on the sheet file `onto` of version `to`. All of it becomes a
/// group with the name of the file. `renumber`: no part keeps its number.
pub fn imported(text: &str, from: &Path, onto: &Path, to: i64, renumber: bool) -> R<Imported> {
    imported_inner(text, from, onto, to, ImportMode::Sheet { renumber })
}

/// The number and unit that a symbol has when its sheet is opened by itself.
fn as_shown(symbol: &mut Sexpr, path: &str) {
    let here = symbol.get("instances").into_iter().flat_map(|i| i.all("project")).flat_map(|p| p.all("path")).find(|p| p.arg(0) == path).cloned();
    let Some(here) = here else { return };
    if let Some(reference) = here.get("reference") {
        name(symbol, &reference.arg(0));
    }
    if let Some(unit) = here.get("unit") {
        symbol.set(unit.clone());
    }
}

fn in_words_of(whole: &mut Sexpr, from: i64, to: i64) {
    let crossed = |since: i64| from < since && since <= to;
    if crossed(TILDE_IS_TEXT) {
        tildes(whole);
    }
    if crossed(STYLES_SAID) {
        for def in whole.get_mut("lib_symbols").into_iter().flat_map(|l| l.items_mut()).filter(|d| d.key() == "symbol") {
            let second = |d: &Sexpr| d.all("symbol").any(|part| {
                part.arg(0).rsplit('_').next().and_then(|s| s.parse::<u32>().ok()).is_some_and(|s| s > 1)
                    && part.items().iter().skip(2).any(|c| matches!(c, Sexpr::List(_)))
            });
            if def.get("body_styles").is_none() && second(def) {
                def.items_mut().insert(2, list("body_styles", [atom("demorgan")]));
            }
        }
    }
    if crossed(PICTURES_MENDED) {
        footprint_format::pictures(whole, false);
    }
    if crossed(text_style::PLAIN_PEN as i64) {
        footprint_format::pens(whole, false);
    }
}
/// The words that KiCad reads as nothing when they are a `~`.
fn tildes(n: &mut Sexpr) {
    let at = match n.key() {
        "property" if matches!(n.items().get(1), Some(Sexpr::Atom(a)) if a == "private") => Some(3),
        "property" | "field" => Some(2),
        "name" | "number" | "reference" | "value" | "footprint" => Some(1),
        _ => None,
    };
    if let Some(word) = at.and_then(|i| n.items_mut().get_mut(i)).filter(|w| matches!(w, Sexpr::Atom(_)) && w.text() == "~") {
        *word = quote("");
    }
    n.items_mut().iter_mut().filter(|c| matches!(c, Sexpr::List(_))).for_each(tildes);
}

fn folder_of(file: &Path) -> PathBuf {
    let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    file.parent().map(Path::to_owned).unwrap_or_default()
}
/// `file`, which a sheet in the folder `theirs` names, as one in `ours` has to name it.
fn file_from(file: &str, theirs: &Path, ours: &Path) -> String {
    let windows = file.as_bytes().get(1) == Some(&b':');
    if theirs == ours || file.starts_with(['/', '$', '~']) || windows {
        return file.to_owned();
    }
    let mut there: Vec<Component> = vec![];
    let whole = theirs.join(file);
    for c in whole.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir if matches!(there.last(), Some(Component::Normal(_))) => {
                there.pop();
            }
            c => there.push(c),
        }
    }
    let here: Vec<Component> = ours.components().collect();
    let same = there.iter().zip(&here).take_while(|(a, b)| a == b).count();
    // On another drive.
    let path: PathBuf = if same == 0 { there.iter().collect() } else {
        here[same..].iter().map(|_| Component::ParentDir).chain(there[same..].iter().copied()).collect()
    };
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
#[path = "import_sheet_tests.rs"]
mod tests;
