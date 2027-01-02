//! Pure planners for quick interactive edits:
//! - `pcbnew.InteractiveEdit.{toggleExcludeFromBOM, toggleExcludeFromPosFiles, toggleExcludeFromSim}`
//!   (`pcbnew/tools/edit_tool.cpp:1245-1310`)
//! - `eeschema.InteractiveEdit.toggleDeMorgan` ("Cycle Body Style",
//!   `eeschema/tools/sch_edit_tool.cpp:2892-2914`)
use super::board_edits::Batch;
use super::*;
use crate::editors::sexpr::{Sexpr, atom, list, num};
use std::collections::HashSet;

/// Footprint exclusion attribute toggled by `pcbnew.InteractiveEdit.toggleExcludeFrom*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FootprintAttr {
    ExcludeFromBom,
    ExcludeFromPosFiles,
    ExcludeFromSim,
}

impl FootprintAttr {
    pub(crate) fn atom_name(self) -> &'static str {
        match self {
            Self::ExcludeFromBom => "exclude_from_bom",
            Self::ExcludeFromPosFiles => "exclude_from_pos_files",
            Self::ExcludeFromSim => "exclude_from_sim",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::ExcludeFromBom => "Exclude from BOM",
            Self::ExcludeFromPosFiles => "Exclude from Position Files",
            Self::ExcludeFromSim => "Exclude from Simulation",
        }
    }
}

/// Whether `footprint` currently has `flag` set inside its `(attr ...)` list.
pub(crate) fn has_fp_attr(footprint: &Sexpr, flag: FootprintAttr) -> bool {
    let want = flag.atom_name();
    let Some(attr) = footprint.get("attr") else {
        return false;
    };
    attr.items()
        .iter()
        .skip(1)
        .any(|child| child.text() == want)
}

/// Give a footprint without an `attr` one. It has to stand before the variants: KiCad takes what a variant does not say from the
/// marks it has read by then.
pub(crate) fn add_attr(footprint: &mut Sexpr, flag: &str) {
    let items = footprint.items_mut();
    let pos = items
        .iter()
        .position(|c| c.key().starts_with("fp_") || matches!(c.key(), "pad" | "zone" | "group" | "image" | "barcode" | "dimension" | "table" | "variant" | "model" | "embedded_fonts" | "embedded_files"))
        .unwrap_or(items.len());
    items.insert(pos, list("attr", [atom(flag)]));
}

/// Apply `enable` to `flag` on a single footprint S-expression, preserving mount type and all
/// other attributes in order. Returns `true` if the footprint changed.
fn set_fp_attr(footprint: &mut Sexpr, flag: FootprintAttr, enable: bool) -> bool {
    let want = flag.atom_name();
    let currently = has_fp_attr(footprint, flag);
    if currently == enable {
        return false;
    }
    if enable {
        if let Some(attr) = footprint.get_mut("attr") {
            attr.items_mut().push(atom(want));
        } else {
            add_attr(footprint, want);
        }
    } else if let Some(attr_idx) = footprint.items().iter().position(|c| c.key() == "attr") {
        let attr = &mut footprint.items_mut()[attr_idx];
        attr.items_mut().retain(|c| c.text() != want);
        if attr.items().len() <= 1 {
            footprint.items_mut().remove(attr_idx);
        }
    }
    true
}

/// Unicode case-insensitive variant name comparison (matching KiCad 17.4's `CmpNoCase` /
/// `CASE_INSENSITIVE_MAP` in `footprint.h:1407` and `schematic.cpp:3696`).
pub(crate) fn same_variant_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// KiCad 17.4's reserved default variant name (`"< Default >"`, `common/string_utils.cpp:56`).
pub(crate) fn is_default_variant_name(name: &str) -> bool {
    let t = name.trim();
    t.is_empty() || same_variant_name(t, "< Default >")
}

fn variant_name(v: &Sexpr) -> Option<String> {
    v.get("name").map(|n| n.arg(0)).filter(|s| !s.is_empty())
}

/// Effective boolean value of `flag` on `footprint`, honoring `active_variant` override if set
/// (`edit_tool.cpp:1249-1266`, `pcb_io_kicad_sexpr.cpp:1858-1874`).
pub(crate) fn effective_fp_attr(
    footprint: &Sexpr,
    flag: FootprintAttr,
    active_variant: Option<&str>,
) -> bool {
    let want = flag.atom_name();
    if let Some(vname) = active_variant.filter(|s| !s.is_empty()) {
        for v in footprint.all("variant") {
            if variant_name(v).is_some_and(|n| same_variant_name(&n, vname)) {
                if let Some(entry) = v.get(want) {
                    return entry.arg(0) == "yes";
                }
                break;
            }
        }
    }
    has_fp_attr(footprint, flag)
}

/// Set or clear `flag` inside `(variant (name "<vname>") ...)` on `footprint` without modifying
/// base `(attr ...)` (`pcb_io_kicad_sexpr.cpp:1858-1874`). Omits the override child when it
/// matches the base attribute, and drops the `(variant ...)` node if no other overrides remain.
/// Returns `true` if the footprint changed.
fn set_fp_variant_attr(
    footprint: &mut Sexpr,
    flag: FootprintAttr,
    vname: &str,
    enable: bool,
) -> bool {
    let want = flag.atom_name();
    let base = has_fp_attr(footprint, flag);
    let val = if enable { "yes" } else { "no" };
    if let Some(v_idx) = footprint
        .items()
        .iter()
        .position(|c| c.key() == "variant" && variant_name(c).is_some_and(|n| same_variant_name(&n, vname)))
    {
        if enable == base {
            let v = &mut footprint.items_mut()[v_idx];
            let before = v.items().len();
            v.items_mut().retain(|c| c.key() != want);
            if v.items().len() == before {
                return false;
            }
            // Drop the variant node only if `(name ...)` is its sole remaining child.
            if v.items().len() <= 2 {
                footprint.items_mut().remove(v_idx);
            }
            return true;
        }
        let v = &mut footprint.items_mut()[v_idx];
        if v.get(want).is_some_and(|e| e.arg(0) == val) {
            return false;
        }
        v.set(list(want, [atom(val)]));
        return true;
    }
    if enable == base {
        return false;
    }
    footprint.items_mut().push(list(
        "variant",
        [
            list("name", [crate::editors::sexpr::quote(vname)]),
            list(want, [atom(val)]),
        ],
    ));
    true
}

/// Pure planner for `EDIT_TOOL::ToggleFootprintAttribute` (`edit_tool.cpp:1245-1310`):
/// if ANY selected footprint lacks `flag` (in `active_variant` or base), enable it on all;
/// otherwise clear it on all. When `active_variant` is `Some`, writes only variant overrides
/// and leaves base `(attr ...)` untouched. Returns `(new_state, modified_footprints)`.
pub(crate) fn plan_toggle_footprint_attr(
    footprints: &[Sexpr],
    flag: FootprintAttr,
    active_variant: Option<&str>,
) -> R<(bool, Vec<Sexpr>)> {
    if footprints.is_empty() {
        return Err(format!("{}: select at least one footprint", flag.label()));
    }
    let active_variant = active_variant.filter(|s| !s.is_empty());
    let new_state = footprints
        .iter()
        .any(|fp| !effective_fp_attr(fp, flag, active_variant));
    let mut updated = Vec::new();
    for fp in footprints {
        let mut copy = fp.clone();
        let changed = match active_variant {
            Some(vname) => set_fp_variant_attr(&mut copy, flag, vname, new_state),
            None => set_fp_attr(&mut copy, flag, new_state),
        };
        if changed {
            updated.push(copy);
        }
    }
    Ok((new_state, updated))
}

/// Count how many body styles (`1..=N`) a symbol's library definition defines in `lib_symbols`,
/// following `(extends ...)` if present.
pub(crate) fn library_body_style_count(sheet_root: &Sexpr, lib_id: &str) -> u32 {
    library_body_style_count_with_ns(sheet_root, lib_id, None)
}

fn library_body_style_count_with_ns(
    sheet_root: &Sexpr,
    lib_id: &str,
    fallback_ns: Option<&str>,
) -> u32 {
    let Some(lib_symbols) = sheet_root.get("lib_symbols") else {
        return 1;
    };
    let find_lib = |name: &str| {
        lib_symbols
            .all("symbol")
            .find(|s| s.arg(0) == name)
    };
    let mut max_style = 1u32;
    let mut visited = HashSet::new();
    let mut current = lib_id.to_owned();
    let lib_prefix = lib_id.split_once(':').map(|(l, _)| l).or(fallback_ns);
    for _ in 0..16 {
        if !visited.insert(current.clone()) {
            break;
        }
        let Some(def) = find_lib(&current) else {
            break;
        };
        for sub in def.all("symbol") {
            let sub_name = sub.arg(0);
            let mut parts = sub_name.rsplitn(3, '_');
            if let (Some(style_str), Some(unit_str)) = (parts.next(), parts.next())
                && unit_str.parse::<u32>().is_ok()
                && let Ok(style) = style_str.parse::<u32>()
                && style >= 1
            {
                max_style = max_style.max(style);
            }
        }
        if let Some(ext) = def.get("extends") {
            let base = ext.arg(0);
            if base.is_empty() {
                break;
            }
            // Prefer the current/fallback library namespace for relative extends before bare fallback.
            current = if base.contains(':') {
                base
            } else if let Some(prefix) = current.split_once(':').map(|(l, _)| l).or(lib_prefix) {
                let qualified = format!("{prefix}:{base}");
                if find_lib(&qualified).is_some() {
                    qualified
                } else {
                    base
                }
            } else {
                base
            };
        } else {
            break;
        }
    }
    max_style
}

/// Preferred library symbol key and namespace fallback for a schematic `(symbol ...)`:
/// KiCad 17.4 (`sch_symbol.cpp:1139-1145`, `sch_screen.cpp:783`) prefers a non-empty
/// `(lib_name ...)` over `(lib_id ...)`, while relative `(extends ...)` on a bare pasted alias
/// like `(lib_id "Lib:MY") (lib_name "MY_1")` still resolves within `lib_id`'s namespace.
fn symbol_lib_key_and_ns(symbol: &Sexpr) -> (String, Option<String>) {
    let lib_name = symbol.get("lib_name").map(|n| n.arg(0)).unwrap_or_default();
    let lib_id = symbol.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
    let key = if !lib_name.is_empty() {
        lib_name
    } else {
        lib_id.clone()
    };
    let ns = key
        .split_once(':')
        .or_else(|| lib_id.split_once(':'))
        .map(|(l, _)| l.to_owned());
    (key, ns)
}

/// Returns `true` if `symbol`'s library definition (following `(extends ...)`) carries a
/// `(power)` / `(power global)` / `(power local)` flag (`sch_symbol.cpp:5070-5094`).
pub(crate) fn is_power_symbol(sheet_root: &Sexpr, symbol: &Sexpr) -> bool {
    if symbol.key() != "symbol" {
        return false;
    }
    let Some(lib_symbols) = sheet_root.get("lib_symbols") else {
        return false;
    };
    let (lib_key, fallback_ns) = symbol_lib_key_and_ns(symbol);
    if lib_key.is_empty() {
        return false;
    }
    let find_lib = |name: &str| lib_symbols.all("symbol").find(|s| s.arg(0) == name);
    let mut visited = HashSet::new();
    let mut current = lib_key;
    for _ in 0..16 {
        if !visited.insert(current.clone()) {
            break;
        }
        let Some(def) = find_lib(&current) else {
            break;
        };
        if def.get("power").is_some() {
            return true;
        }
        if let Some(ext) = def.get("extends") {
            let base = ext.arg(0);
            if base.is_empty() {
                break;
            }
            // Prefer the current/fallback library namespace for relative extends before bare fallback.
            current = if base.contains(':') {
                base
            } else if let Some(prefix) = current
                .split_once(':')
                .map(|(l, _)| l)
                .or(fallback_ns.as_deref())
            {
                let qualified = format!("{prefix}:{base}");
                if find_lib(&qualified).is_some() {
                    qualified
                } else {
                    base
                }
            } else {
                base
            };
        } else {
            break;
        }
    }
    false
}

/// Pure planner for `SCH_EDIT_TOOL::CycleBodyStyle` (`eeschema.InteractiveEdit.toggleDeMorgan`,
/// `sch_edit_tool.cpp:2892-2914`). Returns `Ok(None)` when the symbol has only 1 body style.
pub(crate) fn plan_cycle_body_style(
    sheet_root: &Sexpr,
    symbol: &Sexpr,
) -> R<Option<(u32, Sexpr)>> {
    if symbol.key() != "symbol" {
        return Err("Cycle Body Style: select a schematic symbol".into());
    }
    let (lib_key, fallback_ns) = symbol_lib_key_and_ns(symbol);
    if lib_key.is_empty() {
        return Err("Cycle Body Style: symbol has no lib_id".into());
    }
    let count = library_body_style_count_with_ns(sheet_root, &lib_key, fallback_ns.as_deref());
    if count <= 1 {
        return Ok(None);
    }
    let (key, cur) = if let Some(bs) = symbol.get("body_style") {
        ("body_style", bs.arg(0).parse::<u32>().unwrap_or(1))
    } else if let Some(cv) = symbol.get("convert") {
        ("convert", cv.arg(0).parse::<u32>().unwrap_or(1))
    } else {
        ("body_style", 1)
    };
    let next = if cur >= count { 1 } else { cur + 1 };
    let mut updated = symbol.clone();
    let new_node = list(key, [num(f64::from(next))]);
    if updated.get(key).is_some() {
        updated.set(new_node);
    } else {
        let pos = updated
            .items()
            .iter()
            .position(|c| c.key() == "unit")
            .map(|i| i + 1)
            .unwrap_or(updated.items().len());
        updated.items_mut().insert(pos, new_node);
    }
    Ok(Some((next, updated)))
}

/// Schematic attribute flags toggled by `eeschema.EditorControl.{setDNP,setExcludeFromBOM,
/// setExcludeFromBoard,setExcludeFromSimulation,setExcludeFromPosFiles}` (`sch_edit_tool.cpp:4028-4120`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SymbolAttr {
    Dnp,
    ExcludeFromBom,
    ExcludeFromBoard,
    ExcludeFromSim,
    ExcludeFromPosFiles,
}

impl SymbolAttr {
    /// S-expression key in `.kicad_sch` (`sch_writer_v10.cpp:980-984, 1286-1289, 1538-1541`).
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Dnp => "dnp",
            Self::ExcludeFromBom => "in_bom",
            Self::ExcludeFromBoard => "on_board",
            Self::ExcludeFromSim => "exclude_from_sim",
            Self::ExcludeFromPosFiles => "in_pos_files",
        }
    }

    /// True when the `.kicad_sch` flag is stored inverted (`in_bom`, `on_board`, `in_pos_files`
    /// default to `yes` when included and `no` when excluded).
    pub(crate) fn inverted(self) -> bool {
        matches!(self, Self::ExcludeFromBom | Self::ExcludeFromBoard | Self::ExcludeFromPosFiles)
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Dnp => "Do Not Populate",
            Self::ExcludeFromBom => "Exclude from BOM",
            Self::ExcludeFromBoard => "Exclude from Board",
            Self::ExcludeFromSim => "Exclude from Simulation",
            Self::ExcludeFromPosFiles => "Exclude from Position Files",
        }
    }

    fn accepts_key(self, key: &str) -> bool {
        match self {
            Self::ExcludeFromPosFiles => key == "symbol",
            _ => matches!(key, "symbol" | "sheet" | "rule_area"),
        }
    }

    /// Whether `item_key` stores per-variant overrides for `self` in KiCad 17.4
    /// (`sch_symbol.cpp:2325`, `sch_sheet.h:513-523`, `sch_rule_area.h:141-151`,
    /// `sch_writer_v10.cpp:1169-1181, 1406-1412`).
    fn uses_variant_on(self, item_key: &str) -> bool {
        match item_key {
            "symbol" => true,
            "sheet" => matches!(self, Self::Dnp | Self::ExcludeFromBom | Self::ExcludeFromSim),
            _ => false, // `rule_area` always edits base
        }
    }
}

pub(crate) fn has_symbol_attr(item: &Sexpr, attr: SymbolAttr) -> bool {
    let raw = item.get(attr.key()).map(|n| n.arg(0));
    if attr.inverted() {
        // Absent defaults to `yes` (included), so excluded iff explicitly `"no"`.
        raw.as_deref() == Some("no")
    } else {
        // Absent defaults to `no` (not excluded/DNP), so enabled iff explicitly `"yes"`.
        raw.as_deref() == Some("yes")
    }
}

fn norm_instance_path(p: &str) -> &str {
    let trimmed = p.trim_end_matches('/');
    if trimmed.is_empty() && p.starts_with('/') {
        "/"
    } else {
        trimmed
    }
}

fn find_instance_path_loc(
    item: &Sexpr,
    project: Option<&str>,
    sheet_path: Option<&str>,
) -> R<Option<(usize, usize)>> {
    let Some(inst) = item.get("instances") else {
        return Ok(None);
    };
    let project = project.filter(|p| !p.is_empty());
    let mut all: Vec<(String, String, (usize, usize))> = Vec::new();
    for (pi, proj) in inst.items().iter().enumerate() {
        if proj.key() != "project" {
            continue;
        }
        let pname = proj.arg(0);
        for (ki, p) in proj.items().iter().enumerate() {
            if p.key() != "path" {
                continue;
            }
            all.push((pname.clone(), p.arg(0), (pi, ki)));
        }
    }
    if let Some(want) = sheet_path {
        let want_norm = norm_instance_path(want);
        all.retain(|a| norm_instance_path(&a.1) == want_norm);
        if let Some(proj) = project
            && let Some(hit) = all.iter().find(|a| a.0 == proj)
        {
            return Ok(Some(hit.2));
        }
        return match all.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(one.2)),
            many => Err(format!(
                "Symbol has {} project entries for sheet path '{want}'; open the active project first",
                many.len()
            )),
        };
    }
    if let Some(proj) = project
        && all.iter().any(|a| a.0 == proj)
    {
        all.retain(|a| a.0 == proj);
    }
    match all.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one.2)),
        many => Err(format!(
            "Symbol has {} sheet instances; open the sheet from the hierarchy first",
            many.len()
        )),
    }
}

fn find_instance_path<'a>(
    item: &'a Sexpr,
    project: Option<&str>,
    sheet_path: Option<&str>,
) -> Option<&'a Sexpr> {
    let (pi, ki) = find_instance_path_loc(item, project, sheet_path).ok()??;
    let inst = item.get("instances")?;
    Some(&inst.items()[pi].items()[ki])
}

fn find_instance_path_mut<'a>(
    item: &'a mut Sexpr,
    project: Option<&str>,
    sheet_path: Option<&str>,
) -> R<Option<&'a mut Sexpr>> {
    let Some((pi, ki)) = find_instance_path_loc(item, project, sheet_path)? else {
        return Ok(None);
    };
    let inst = item.get_mut("instances").unwrap();
    Ok(Some(&mut inst.items_mut()[pi].items_mut()[ki]))
}

pub(crate) fn effective_symbol_attr(
    item: &Sexpr,
    attr: SymbolAttr,
    sheet_path: Option<&str>,
    active_variant: Option<&str>,
) -> bool {
    effective_symbol_attr_in(item, attr, None, sheet_path, active_variant)
}

pub(crate) fn effective_symbol_attr_in(
    item: &Sexpr,
    attr: SymbolAttr,
    project: Option<&str>,
    sheet_path: Option<&str>,
    active_variant: Option<&str>,
) -> bool {
    if let Some(vname) = active_variant.filter(|s| !s.is_empty())
        && attr.uses_variant_on(item.key())
        && let Some(path_node) = find_instance_path(item, project, sheet_path)
        && let Some(v) = path_node
            .all("variant")
            .find(|v| variant_name(v).as_deref() == Some(vname))
        && let Some(entry) = v.get(attr.key())
    {
        return if attr.inverted() {
            entry.arg(0) == "no"
        } else {
            entry.arg(0) == "yes"
        };
    }
    has_symbol_attr(item, attr)
}

fn set_symbol_attr(item: &mut Sexpr, attr: SymbolAttr, excluded: bool) -> bool {
    let want_val = if attr.inverted() {
        if excluded { "no" } else { "yes" }
    } else if excluded {
        "yes"
    } else {
        "no"
    };
    if item.get(attr.key()).is_some_and(|n| n.arg(0) == want_val) {
        return false;
    }
    let node = list(attr.key(), [atom(want_val)]);
    if item.get(attr.key()).is_some() {
        item.set(node);
    } else {
        let pos = item
            .items()
            .iter()
            .position(|c| matches!(c.key(), "property" | "pin" | "instances" | "uuid"))
            .unwrap_or(item.items().len());
        item.items_mut().insert(pos, node);
    }
    true
}

fn set_symbol_variant_attr(
    item: &mut Sexpr,
    attr: SymbolAttr,
    project: Option<&str>,
    sheet_path: Option<&str>,
    vname: &str,
    excluded: bool,
) -> R<bool> {
    if !attr.uses_variant_on(item.key()) {
        return Ok(set_symbol_attr(item, attr, excluded));
    }
    let base = has_symbol_attr(item, attr);
    let Some(path_node) = find_instance_path_mut(item, project, sheet_path)? else {
        return Err(format!(
            "{}: symbol has no instance for the active sheet",
            attr.label()
        ));
    };
    let want_val = if attr.inverted() {
        if excluded { "no" } else { "yes" }
    } else if excluded {
        "yes"
    } else {
        "no"
    };
    if let Some(v_idx) = path_node
        .items()
        .iter()
        .position(|c| c.key() == "variant" && variant_name(c).as_deref() == Some(vname))
    {
        if excluded == base {
            let v = &mut path_node.items_mut()[v_idx];
            let before = v.items().len();
            v.items_mut().retain(|c| c.key() != attr.key());
            if v.items().len() == before {
                return Ok(false);
            }
            if v.items().len() <= 2 {
                path_node.items_mut().remove(v_idx);
            }
            return Ok(true);
        }
        let v = &mut path_node.items_mut()[v_idx];
        if v.get(attr.key()).is_some_and(|e| e.arg(0) == want_val) {
            return Ok(false);
        }
        v.set(list(attr.key(), [atom(want_val)]));
        return Ok(true);
    }
    if excluded == base {
        return Ok(false);
    }
    path_node.items_mut().push(list(
        "variant",
        [
            list("name", [crate::editors::sexpr::quote(vname)]),
            list(attr.key(), [atom(want_val)]),
        ],
    ));
    Ok(true)
}

fn symbol_ref_for_path(sym: &Sexpr, project: Option<&str>, sheet_path: Option<&str>) -> String {
    if let Some(p) = sheet_path.and_then(|sp| find_instance_path(sym, project, Some(sp)))
        && let Some(r) = p.get("reference")
    {
        let s = r.arg(0);
        if !s.is_empty() {
            return s;
        }
    }
    for p in sym.all("property") {
        if p.arg(0) == "Reference" {
            return p.arg(1);
        }
    }
    String::new()
}

fn symbol_unit_for_path(sym: &Sexpr, project: Option<&str>, sheet_path: Option<&str>) -> u32 {
    if let Some(p) = sheet_path.and_then(|sp| find_instance_path(sym, project, Some(sp)))
        && let Some(u) = p.get("unit").and_then(|u| u.arg(0).parse::<u32>().ok())
    {
        return u;
    }
    sym.get("unit")
        .and_then(|u| u.arg(0).parse::<u32>().ok())
        .unwrap_or(1)
}

fn is_annotated_ref(r: &str) -> bool {
    !r.is_empty() && !r.ends_with('?')
}

/// Pure planner for `SCH_EDIT_TOOL::SetAttribute` (`sch_edit_tool.cpp:4028-4120`):
/// - Collects eligible selected items (`symbol`, `sheet`, `rule_area`; or `symbol` only for
///   `ExcludeFromPosFiles`).
/// - Syncs sibling units on the same sheet for annotated non-power symbols sharing
///   `(Reference, lib_id)` with a DIFFERENT `unit` (`sch_collectors.cpp:219-237`).
/// - Follows KiCad's `any(!effective_symbol_attr)` rule: enables on all if any lacks it, else clears all.
pub(crate) fn plan_toggle_symbol_attr(
    sheet_root: Option<&Sexpr>,
    sheet_items: &[Sexpr],
    selected_indices: &[usize],
    attr: SymbolAttr,
    project: Option<&str>,
    sheet_path: Option<&str>,
    active_variant: Option<&str>,
) -> R<(bool, Vec<Sexpr>)> {
    let active_variant = active_variant.filter(|s| !s.is_empty());
    let mut collected: Vec<usize> = Vec::new();
    for &idx in selected_indices {
        let Some(item) = sheet_items.get(idx) else { continue };
        if !attr.accepts_key(item.key()) {
            continue;
        }
        if !collected.contains(&idx) {
            collected.push(idx);
        }
        if item.key() == "symbol" {
            let is_pwr = sheet_root.is_some_and(|root| is_power_symbol(root, item));
            let r = symbol_ref_for_path(item, project, sheet_path);
            let u = symbol_unit_for_path(item, project, sheet_path);
            let lib_id = item.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
            if !is_pwr && is_annotated_ref(&r) && !lib_id.is_empty() {
                for (j, other) in sheet_items.iter().enumerate() {
                    if j != idx
                        && other.key() == "symbol"
                        && symbol_ref_for_path(other, project, sheet_path) == r
                        && symbol_unit_for_path(other, project, sheet_path) != u
                        && other.get("lib_id").map(|n| n.arg(0)).unwrap_or_default() == lib_id
                        && !sheet_root.is_some_and(|root| is_power_symbol(root, other))
                        && !collected.contains(&j)
                    {
                        collected.push(j);
                    }
                }
            }
        }
    }
    if collected.is_empty() {
        return Err(format!("{}: select a schematic symbol", attr.label()));
    }
    let new_state = collected
        .iter()
        .any(|&i| !effective_symbol_attr_in(&sheet_items[i], attr, project, sheet_path, active_variant));
    let mut updated = Vec::new();
    for idx in collected {
        let mut copy = sheet_items[idx].clone();
        let changed = match active_variant {
            Some(vname) => {
                set_symbol_variant_attr(&mut copy, attr, project, sheet_path, vname, new_state)?
            }
            None => set_symbol_attr(&mut copy, attr, new_state),
        };
        if changed {
            updated.push(copy);
        }
    }
    Ok((new_state, updated))
}

fn pin_map_override_is_default(node: &Sexpr) -> bool {
    let mode = node.get("mode").map(|m| m.arg(0)).unwrap_or_default();
    let mode_default = mode.is_empty() || mode == "library_default";
    let has_edits = node.all("edit").next().is_some();
    mode_default && !has_edits
}

/// Mirror `SCH_SYMBOL_VARIANT::HasDifferentials` (`sch_sheet_path.cpp:115-120`) and
/// `SCH_IO_KICAD_SEXPR::saveSymbol` (`sch_io_kicad_sexpr.cpp:1212-1245`).
fn symbol_variant_has_differentials(sym: &Sexpr, variant: &Sexpr) -> bool {
    for c in variant.items().iter().skip(1) {
        match c.key() {
            "name" => {}
            "dnp" => {
                if (c.arg(0) == "yes") != has_symbol_attr(sym, SymbolAttr::Dnp) {
                    return true;
                }
            }
            "exclude_from_sim" => {
                if (c.arg(0) == "yes") != has_symbol_attr(sym, SymbolAttr::ExcludeFromSim) {
                    return true;
                }
            }
            "in_bom" => {
                if (c.arg(0) == "no") != has_symbol_attr(sym, SymbolAttr::ExcludeFromBom) {
                    return true;
                }
            }
            "on_board" => {
                if (c.arg(0) == "no") != has_symbol_attr(sym, SymbolAttr::ExcludeFromBoard) {
                    return true;
                }
            }
            "in_pos_files" => {
                if (c.arg(0) == "no") != has_symbol_attr(sym, SymbolAttr::ExcludeFromPosFiles) {
                    return true;
                }
            }
            "pin_map_override" => {
                if !pin_map_override_is_default(c) {
                    return true;
                }
            }
            "field" | "symbol_override" => return true,
            _ => return true,
        }
    }
    false
}

/// Plan `eeschema.InteractiveEdit.clearVariantSymbol` (`sch_edit_tool.cpp:2851-2893`,
/// `sch_symbol.cpp:5440-5462`): remove `(symbol_override ...)` from the active variant of the
/// symbol's matching instance path, dropping the `(variant ...)` node if no differentials remain
/// (`sch_sheet_path.cpp:115-120`, `sch_io_kicad_sexpr.cpp:1210-1245`). Returns `Ok(None)` when no
/// `symbol_override` is present.
pub(crate) fn plan_clear_variant_symbol(
    sym: &Sexpr,
    project: Option<&str>,
    sheet_path: Option<&str>,
    active_variant: &str,
) -> R<Option<Sexpr>> {
    if active_variant.is_empty() {
        return Err("Clear Variant Symbol requires an active design variant.".into());
    }
    if sym.key() != "symbol" {
        return Err("Clear Variant Symbol: select a schematic symbol".into());
    }
    let mut copy = sym.clone();
    let Some(path_node) = find_instance_path_mut(&mut copy, project, sheet_path)? else {
        return Err("Clear Variant Symbol: symbol has no instance for the active sheet".into());
    };
    let Some(v_idx) = path_node
        .items()
        .iter()
        .position(|c| c.key() == "variant" && variant_name(c).as_deref() == Some(active_variant))
    else {
        return Ok(None);
    };
    let v = &mut path_node.items_mut()[v_idx];
    let before = v.items().len();
    v.items_mut().retain(|c| c.key() != "symbol_override");
    if v.items().len() == before {
        return Ok(None);
    }
    if !symbol_variant_has_differentials(sym, v) {
        path_node.items_mut().remove(v_idx);
    }
    Ok(Some(copy))
}

fn fp_variant_has_attr_key(footprint: &Sexpr, vname: &str, key: &str) -> bool {
    footprint.all("variant").any(|v| {
        variant_name(v).is_some_and(|n| same_variant_name(&n, vname)) && v.get(key).is_some()
    })
}

/// Version-aware wrapper around `plan_toggle_footprint_attr` that enforces KiCad 10's
/// `20260828` cutoff for `exclude_from_sim` while allowing in-app repair of already-present
/// base or variant (`yes`/`no`) keys on older boards.
pub(crate) fn plan_toggle_footprint_attr_for_version(
    footprints: &[Sexpr],
    flag: FootprintAttr,
    active_variant: Option<&str>,
    board_version: i64,
) -> R<(bool, Vec<Sexpr>)> {
    let active_variant = active_variant.filter(|s| !s.is_empty());
    if flag == FootprintAttr::ExcludeFromSim
        && board_version < 20260828
        && let Some(vname) = active_variant
        && !footprints.is_empty()
        && footprints.iter().all(|fp| !has_fp_attr(fp, flag))
        && footprints
            .iter()
            .any(|fp| fp_variant_has_attr_key(fp, vname, flag.atom_name()))
    {
        let mut updated = Vec::new();
        for fp in footprints {
            let mut copy = fp.clone();
            if set_fp_variant_attr(&mut copy, flag, vname, false) {
                updated.push(copy);
            }
        }
        updated
            .iter()
            .try_for_each(|fp| check_exclude_from_sim_edit(fp, active_variant, board_version))?;
        return Ok((false, updated));
    }
    let (new_state, put) = plan_toggle_footprint_attr(footprints, flag, active_variant)?;
    if flag == FootprintAttr::ExcludeFromSim {
        put.iter()
            .try_for_each(|fp| check_exclude_from_sim_edit(fp, active_variant, board_version))?;
    }
    Ok((new_state, put))
}

/// Verify that an `exclude_from_sim` edit on a pre-20260828 board leaves the key absent from
/// the target location (base `(attr ...)` for the default variant, or the active `(variant ...)`
/// child for a named variant). This allows in-app repair/removal of already-present keys while
/// preventing any new or overwritten `exclude_from_sim` token that KiCad 10 cannot load.
pub(crate) fn check_exclude_from_sim_edit(
    updated: &Sexpr,
    active_variant: Option<&str>,
    board_version: i64,
) -> R<()> {
    if board_version >= 20260828 {
        return Ok(());
    }
    match active_variant.filter(|s| !s.is_empty()) {
        None => {
            if updated
                .get("attr")
                .is_some_and(|a| a.items().iter().skip(1).any(|w| w.text() == "exclude_from_sim"))
            {
                return Err(
                    "Setting exclude_from_sim requires board format 20260828 or newer; clearing an existing flag is allowed."
                        .into(),
                );
            }
        }
        Some(vname) => {
            let has_variant_key = updated.all("variant").any(|v| {
                variant_name(v).is_some_and(|n| same_variant_name(&n, vname))
                    && v.get("exclude_from_sim").is_some()
            });
            if has_variant_key {
                return Err(
                    "Cannot write exclude_from_sim in a variant on boards older than 20260828; switch to the default variant to clear an inherited base flag."
                        .into(),
                );
            }
        }
    }
    Ok(())
}

impl Doc {
    pub(super) fn toggle_footprint_attr(
        &mut self,
        actor: &str,
        ids: &[u64],
        flag: FootprintAttr,
        active_variant: Option<&str>,
    ) -> R<bool> {
        let mut fps = Vec::new();
        for &id in ids {
            let Ok(raw) = self.get(id) else { continue };
            if raw.kind == KB_ITEM_FOOTPRINT && raw.parent == KB_NONE {
                fps.push(self.expression(raw)?);
            }
        }
        let ver = self.file_version()?;
        let (new_state, put) =
            plan_toggle_footprint_attr_for_version(&fps, flag, active_variant, ver)?;
        if !put.is_empty() {
            let batch = Batch { put, ..Batch::default() };
            self.commit_batch(actor, "Toggle Attribute", batch)?;
        }
        Ok(new_state)
    }

    pub(super) fn cycle_body_style(&mut self, actor: &str, id: u64) -> R<Option<u32>> {
        let raw = self.get(id)?;
        let sym = self.expression(raw)?;
        let bytes = self.written_out()?;
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let root = sexpr::parse(&text).map_err(|e| e.to_string())?;
        let Some((next, updated)) = plan_cycle_body_style(&root, &sym)? else {
            return Ok(None);
        };
        let batch = Batch {
            put: vec![updated],
            ..Batch::default()
        };
        self.commit_batch(actor, "Cycle Body Style", batch)?;
        Ok(Some(next))
    }

    pub(super) fn clear_variant_symbol(
        &mut self,
        actor: &str,
        id: u64,
        sheet_path: Option<&str>,
        active_variant: &str,
    ) -> R<bool> {
        if active_variant.is_empty() {
            return Err("Clear Variant Symbol requires an active design variant.".into());
        }
        let raw = self.get(id)?;
        if raw.kind != KB_ITEM_SYMBOL {
            return Err("Clear Variant Symbol: select a schematic symbol".into());
        }
        let sym = self.expression(raw)?;
        let project = {
            let p = self.copy().0;
            (!p.is_empty()).then_some(p.to_owned())
        };
        let Some(updated) =
            plan_clear_variant_symbol(&sym, project.as_deref(), sheet_path, active_variant)?
        else {
            return Ok(false);
        };
        let batch = Batch {
            put: vec![updated],
            ..Batch::default()
        };
        self.commit_batch(actor, "Clear Variant Symbol", batch)?;
        Ok(true)
    }

    pub(super) fn is_power_symbol(&mut self, id: u64) -> R<bool> {
        let raw = self.get(id)?;
        let sym = self.expression(raw)?;
        let bytes = self.written_out()?;
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let root = sexpr::parse(&text).map_err(|e| e.to_string())?;
        Ok(is_power_symbol(&root, &sym))
    }

    pub(super) fn toggle_symbol_attr(
        &mut self,
        actor: &str,
        ids: &[u64],
        attr: SymbolAttr,
        sheet_path: Option<&str>,
        active_variant: Option<&str>,
    ) -> R<bool> {
        let bytes = self.written_out()?;
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let root = sexpr::parse(&text).map_err(|e| e.to_string())?;
        let mut sheet_items = Vec::new();
        let mut id_to_idx = std::collections::HashMap::new();
        for (i, &t) in self.items.iter().enumerate() {
            if t.parent != KB_NONE {
                continue;
            }
            let Ok(expr) = self.expression(t) else { continue };
            if matches!(expr.key(), "symbol" | "sheet" | "rule_area") {
                id_to_idx.insert(self.ids[i], sheet_items.len());
                sheet_items.push(expr);
            }
        }
        let mut selected_indices = Vec::new();
        for &id in ids {
            if let Some(&idx) = id_to_idx.get(&id)
                && !selected_indices.contains(&idx)
            {
                selected_indices.push(idx);
            }
        }
        let project = {
            let p = self.copy().0;
            (!p.is_empty()).then_some(p.to_owned())
        };
        let (new_state, put) = plan_toggle_symbol_attr(
            Some(&root),
            &sheet_items,
            &selected_indices,
            attr,
            project.as_deref(),
            sheet_path,
            active_variant,
        )?;
        if !put.is_empty() {
            let batch = Batch { put, ..Batch::default() };
            self.commit_batch(actor, "Toggle Attribute", batch)?;
        }
        Ok(new_state)
    }
}

/// Horizontal text justification (`common.Control.{left,center,right}Justify`,
/// `sch_edit_tool.cpp:3705-3785`, `edit_tool.cpp:3496-3565`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HorizJustify {
    Left,
    Center,
    Right,
}

impl HorizJustify {
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Left Justify",
            Self::Center => "Center Justify",
            Self::Right => "Right Justify",
        }
    }
    fn token(self) -> Option<&'static str> {
        match self {
            Self::Left => Some("left"),
            Self::Center => None,
            Self::Right => Some("right"),
        }
    }
}

/// Update `(effects ... (justify ...))` on `node` to `horiz`, preserving vertical alignment
/// (`top`/`bottom`) and `mirror`, removing an empty `(justify)` node, and returning `true` iff
/// `node` changed.
pub(crate) fn set_effects_horiz_justify(node: &mut Sexpr, horiz: HorizJustify) -> bool {
    let before = node.clone();
    let mut vert: Option<String> = None;
    let mut mirror = false;

    if let Some(effects) = node.get("effects")
        && let Some(just) = effects.get("justify")
    {
        for tok in just.items().iter().skip(1) {
            match tok.text().as_str() {
                "top" | "bottom" => vert = Some(tok.text()),
                "mirror" => mirror = true,
                _ => {}
            }
        }
    }

    let mut new_tokens: Vec<Sexpr> = Vec::new();
    if let Some(h) = horiz.token() {
        new_tokens.push(atom(h));
    }
    if let Some(v) = vert {
        new_tokens.push(atom(&v));
    }
    if mirror {
        new_tokens.push(atom("mirror"));
    }

    if let Some(eff_idx) = node.items().iter().position(|n| n.key() == "effects") {
        let effects = &mut node.items_mut()[eff_idx];
        if new_tokens.is_empty() {
            effects.items_mut().retain(|n| n.key() != "justify");
        } else {
            effects.set(list("justify", new_tokens));
        }
    } else if !new_tokens.is_empty() {
        node.items_mut()
            .push(list("effects", [list("justify", new_tokens)]));
    }

    *node != before
}

fn is_horizontal_angle(node: &Sexpr) -> bool {
    let angle = node.get("at").and_then(|a| a.num(2)).unwrap_or(0.0);
    let norm = angle.rem_euclid(360.0);
    (norm - 0.0).abs() < 1e-6 || (norm - 180.0).abs() < 1e-6 || (norm - 360.0).abs() < 1e-6
}

fn node_is_locked(node: &Sexpr) -> bool {
    node.get("locked")
        .is_some_and(|l| l.items().len() == 1 || l.arg(0) == "yes")
}

fn set_at_angle(node: &mut Sexpr, angle_deg: &str) {
    if let Some(at_idx) = node.items().iter().position(|n| n.key() == "at") {
        let at = &mut node.items_mut()[at_idx];
        match at.items().len() {
            3 => at.items_mut().push(atom(angle_deg)),
            4.. => at.items_mut()[3] = atom(angle_deg),
            _ => {}
        }
    }
}

/// Apply `horiz` to a top-level PCB or Schematic item node (`gr_text`, `gr_text_box`, `text`,
/// `text_box`, or horizontal local `label`). Returns `true` iff the node is justifiable and changed.
pub(crate) fn apply_justify_top_level(node: &mut Sexpr, is_pcb: bool, horiz: HorizJustify) -> bool {
    if is_pcb {
        if node_is_locked(node) {
            return false;
        }
        if !matches!(node.key(), "gr_text" | "gr_text_box") {
            return false;
        }
        set_effects_horiz_justify(node, horiz)
    } else {
        match node.key() {
            "text" | "text_box" => set_effects_horiz_justify(node, horiz),
            "label" if is_horizontal_angle(node) => {
                // KiCad `sch_label.cpp:471-488` + `sch_writer_v10.cpp:1608-1619`:
                // Right-justified horizontal local labels use LEFT spin (180°); Left and Center use 0°.
                let before = node.clone();
                set_effects_horiz_justify(node, horiz);
                let target_angle = match horiz {
                    HorizJustify::Right => "180",
                    HorizJustify::Left | HorizJustify::Center => "0",
                };
                set_at_angle(node, target_angle);
                *node != before
            }
            _ => false,
        }
    }
}

/// Apply `horiz` to a child field/text at `child_idx` inside `parent` (footprint `property`/`fp_text`,
/// or schematic symbol/sheet/label `property`). On schematic, unconditionally strips
/// `(fields_autoplaced ...)` from `parent` (`sch_edit_tool.cpp:3741-3746`). Returns `true` iff modified.
pub(crate) fn apply_justify_child(
    parent: &mut Sexpr,
    child_idx: usize,
    is_pcb: bool,
    horiz: HorizJustify,
) -> bool {
    let Some(child) = parent.items_mut().get_mut(child_idx) else {
        return false;
    };
    if is_pcb {
        if node_is_locked(child) || !matches!(child.key(), "property" | "fp_text") {
            return false;
        }
        set_effects_horiz_justify(child, horiz)
    } else {
        if child.key() != "property" {
            return false;
        }
        let changed = set_effects_horiz_justify(child, horiz);
        let before_len = parent.items().len();
        parent
            .items_mut()
            .retain(|n| n.key() != "fields_autoplaced");
        changed || parent.items().len() != before_len
    }
}

impl Doc {
    /// Apply `common.Control.{left,center,right}Justify` to selected items in one undo step.
    /// Returns the number of modified text items.
    pub(super) fn justify_text(
        &mut self,
        actor: &str,
        ids: &[u64],
        horiz: HorizJustify,
    ) -> R<usize> {
        let is_pcb = self.kind == KB_DOC_BOARD;
        if !is_pcb && self.kind != KB_DOC_SCHEMATIC {
            return Ok(0);
        }
        let mut by_owner: std::collections::BTreeMap<u64, Sexpr> = std::collections::BTreeMap::new();
        let mut count = 0usize;

        for &id in ids {
            if pieces::is_piece(id) {
                if pieces::is_pad(id) {
                    continue;
                }
                let Ok(owner) = self.owner(id) else { continue };
                if is_pcb && super::Session::kind(self, owner).is_ok_and(|k| k.1) {
                    continue;
                }
                let field_name = if pieces::is_sheet_field(id) {
                    let Ok(name) = self.field_name(id) else { continue };
                    Some(name)
                } else {
                    None
                };
                let parent_entry = match by_owner.entry(owner) {
                    std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::btree_map::Entry::Vacant(e) => {
                        let Ok(raw_owner) = self.get(owner) else { continue };
                        let Ok(expr) = self.expression(raw_owner) else { continue };
                        e.insert(expr)
                    }
                };
                let idx = if let Some(ref name) = field_name {
                    // Schematic properties lack UUIDs: match by property name fresh on `parent_entry`
                    // so earlier `fields_autoplaced` removal never shifts indices.
                    let Some(i) = parent_entry
                        .items()
                        .iter()
                        .position(|n| n.key() == "property" && n.arg(0) == *name)
                    else {
                        continue;
                    };
                    i
                } else {
                    let Ok(i) = self.place_in(parent_entry, id) else { continue };
                    i
                };
                if apply_justify_child(parent_entry, idx, is_pcb, horiz) {
                    count += 1;
                }
            } else {
                if is_pcb && super::Session::kind(self, id).is_ok_and(|k| k.1) {
                    continue;
                }
                let Ok(raw) = self.get(id) else { continue };
                let Ok(mut expr) = self.expression(raw) else { continue };
                if apply_justify_top_level(&mut expr, is_pcb, horiz) {
                    by_owner.insert(id, expr);
                    count += 1;
                }
            }
        }

        if count > 0 {
            let put: Vec<Sexpr> = by_owner.into_values().collect();
            let batch = Batch { put, ..Batch::default() };
            self.commit_batch(actor, horiz.label(), batch)?;
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;

    #[test]
    fn toggle_footprint_attr_matches_kicad_any_unset_rule_and_preserves_other_attrs() {
        let fp1 = parse(r#"(footprint "R" (layer "F.Cu") (attr smd dnp) (pad "1" smd rect))"#).unwrap();
        let fp2 = parse(r#"(footprint "C" (layer "F.Cu") (attr smd exclude_from_bom))"#).unwrap();
        let fp3 = parse(r#"(footprint "J" (layer "F.Cu") (pad "1" thru_hole circle))"#).unwrap();

        // Mixed selection (fp1 lacks exclude_from_bom, fp2 has it): enables on all -> only fp1 changes.
        let (state, put) = plan_toggle_footprint_attr(&[fp1.clone(), fp2.clone()], FootprintAttr::ExcludeFromBom, None).unwrap();
        assert!(state);
        assert_eq!(put.len(), 1);
        assert!(has_fp_attr(&put[0], FootprintAttr::ExcludeFromBom));
        // Preserves existing `smd` and `dnp` atoms.
        let attr_atoms: Vec<_> = put[0].get("attr").unwrap().items().iter().skip(1).map(|c| c.text()).collect();
        assert_eq!(attr_atoms, vec!["smd", "dnp", "exclude_from_bom"]);

        // Now all have exclude_from_bom: toggles OFF on both.
        let fp1_set = put[0].clone();
        let (state2, put2) = plan_toggle_footprint_attr(&[fp1_set, fp2.clone()], FootprintAttr::ExcludeFromBom, None).unwrap();
        assert!(!state2);
        assert_eq!(put2.len(), 2);
        assert!(!has_fp_attr(&put2[0], FootprintAttr::ExcludeFromBom));
        assert!(!has_fp_attr(&put2[1], FootprintAttr::ExcludeFromBom));

        // Active variant control: base R1 excluded / R2 included under variant "V1".
        // First toggle sets both excluded in "V1" (only fp1 changes since fp2's base is already
        // excluded), leaving base `(attr ...)` unchanged; second toggle sets both included in "V1".
        let (vs1, vput1) = plan_toggle_footprint_attr(&[fp2.clone(), fp1.clone()], FootprintAttr::ExcludeFromBom, Some("V1")).unwrap();
        assert!(vs1);
        assert_eq!(vput1.len(), 1);
        let fp1_v1 = vput1[0].clone();
        assert_eq!(fp1_v1.all("variant").count(), 1);
        let v1_node = fp1_v1.get("variant").unwrap();
        assert_eq!(v1_node.get("name").unwrap().arg(0), "V1");
        assert_eq!(v1_node.get("exclude_from_bom").unwrap().arg(0), "yes");
        assert!(effective_fp_attr(&fp2, FootprintAttr::ExcludeFromBom, Some("V1")));
        assert!(effective_fp_attr(&fp1_v1, FootprintAttr::ExcludeFromBom, Some("V1")));
        // Switching back to base (None) sees original base attributes untouched!
        assert!(effective_fp_attr(&fp2, FootprintAttr::ExcludeFromBom, None));
        assert!(!effective_fp_attr(&fp1_v1, FootprintAttr::ExcludeFromBom, None));
        let (vs2, vput2) = plan_toggle_footprint_attr(&[fp2.clone(), fp1_v1], FootprintAttr::ExcludeFromBom, Some("V1")).unwrap();
        assert!(!vs2);
        assert_eq!(vput2.len(), 2);
        assert!(!effective_fp_attr(&vput2[0], FootprintAttr::ExcludeFromBom, Some("V1")));
        assert!(!effective_fp_attr(&vput2[1], FootprintAttr::ExcludeFromBom, Some("V1")));
        assert!(effective_fp_attr(&vput2[0], FootprintAttr::ExcludeFromBom, None));
        assert!(!effective_fp_attr(&vput2[1], FootprintAttr::ExcludeFromBom, None));
        // fp2 got `(variant (name "V1") (exclude_from_bom no))`; fp1's now-empty variant was pruned.
        assert_eq!(vput2[0].get("variant").unwrap().get("name").unwrap().arg(0), "V1");
        assert_eq!(vput2[0].get("variant").unwrap().get("exclude_from_bom").unwrap().arg(0), "no");
        assert!(vput2[1].get("variant").is_none());

        // Existing `(variant (name "A") (exclude_from_bom no) (dnp yes))` over base `exclude_from_bom`:
        // toggling BOM on variant "A" keeps exactly one variant node, retains `(dnp yes)`, and
        // makes effective BOM exclusion `true` without altering base `(attr ...)`.
        let fp_var = parse(
            r#"(footprint "R" (layer "F.Cu") (attr smd exclude_from_bom) (variant (name "A") (exclude_from_bom no) (dnp yes)))"#,
        )
        .unwrap();
        assert!(!effective_fp_attr(&fp_var, FootprintAttr::ExcludeFromBom, Some("A")));
        let (va_on, va_put) = plan_toggle_footprint_attr(&[fp_var], FootprintAttr::ExcludeFromBom, Some("A")).unwrap();
        assert!(va_on);
        assert_eq!(va_put.len(), 1);
        assert_eq!(va_put[0].all("variant").count(), 1);
        let va_node = va_put[0].get("variant").unwrap();
        assert_eq!(va_node.get("name").unwrap().arg(0), "A");
        assert_eq!(va_node.get("dnp").unwrap().arg(0), "yes");
        assert!(effective_fp_attr(&va_put[0], FootprintAttr::ExcludeFromBom, Some("A")));
        assert!(effective_fp_attr(&va_put[0], FootprintAttr::ExcludeFromBom, None));

        // Footprint with no `(attr ...)` at all gets `(attr exclude_from_pos_files)` inserted before `(pad ...)`,
        // and toggling it back off removes the now-empty `(attr)` node completely.
        let (s_on, p_on) = plan_toggle_footprint_attr(&[fp3], FootprintAttr::ExcludeFromPosFiles, None).unwrap();
        assert!(s_on);
        assert!(has_fp_attr(&p_on[0], FootprintAttr::ExcludeFromPosFiles));
        let attr_idx = p_on[0].items().iter().position(|c| c.key() == "attr").unwrap();
        let pad_idx = p_on[0].items().iter().position(|c| c.key() == "pad").unwrap();
        assert!(attr_idx < pad_idx);
        let (s_off, p_off) = plan_toggle_footprint_attr(&p_on, FootprintAttr::ExcludeFromPosFiles, None).unwrap();
        assert!(!s_off);
        assert!(p_off[0].get("attr").is_none());

        // Empty selection refuses.
        assert!(plan_toggle_footprint_attr(&[], FootprintAttr::ExcludeFromSim, None).is_err());
    }

    #[test]
    fn cycle_body_style_counts_lib_symbols_including_extends_and_wraps() {
        let sch = parse(
            r#"(kicad_sch
                (lib_symbols
                    (symbol "Logic:NAND"
                        (symbol "NAND_1_1")
                        (symbol "NAND_1_2")
                    )
                    (symbol "Logic:TRI"
                        (symbol "TRI_1_1")
                        (symbol "TRI_1_2")
                        (symbol "TRI_1_3")
                    )
                    (symbol "Logic:NAND_DERIVED"
                        (extends "NAND")
                    )
                    (symbol "Device:R"
                        (symbol "R_0_1")
                        (symbol "R_1_1")
                    )
                )
            )"#,
        )
        .unwrap();

        // Standard 2-style De Morgan symbol: 1 -> 2 -> 1.
        let sym1 = parse(r#"(symbol (lib_id "Logic:NAND") (at 10 10 0) (unit 1) (body_style 1))"#).unwrap();
        let (next, sym2) = plan_cycle_body_style(&sch, &sym1).unwrap().unwrap();
        assert_eq!(next, 2);
        assert_eq!(sym2.get("body_style").unwrap().arg(0), "2");
        let (wrapped, sym3) = plan_cycle_body_style(&sch, &sym2).unwrap().unwrap();
        assert_eq!(wrapped, 1);
        assert_eq!(sym3.get("body_style").unwrap().arg(0), "1");

        // 3-style symbol: 2 -> 3 -> 1.
        let tri2 = parse(r#"(symbol (lib_id "Logic:TRI") (at 15 15 0) (unit 1) (body_style 2))"#).unwrap();
        let (t3, tri3) = plan_cycle_body_style(&sch, &tri2).unwrap().unwrap();
        assert_eq!(t3, 3);
        assert_eq!(tri3.get("body_style").unwrap().arg(0), "3");
        let (t1, tri1) = plan_cycle_body_style(&sch, &tri3).unwrap().unwrap();
        assert_eq!(t1, 1);
        assert_eq!(tri1.get("body_style").unwrap().arg(0), "1");

        // Derived symbol via `(extends "NAND")` also discovers 2 body styles and respects legacy `(convert 1)`.
        let derived = parse(r#"(symbol (lib_id "Logic:NAND_DERIVED") (at 20 20 0) (unit 1) (convert 1))"#).unwrap();
        let (d_next, d_upd) = plan_cycle_body_style(&sch, &derived).unwrap().unwrap();
        assert_eq!(d_next, 2);
        assert_eq!(d_upd.get("convert").unwrap().arg(0), "2");

        // Single-style symbol returns Ok(None) (no-op).
        let single = parse(r#"(symbol (lib_id "Device:R") (at 30 30 0) (unit 1) (body_style 1))"#).unwrap();
        assert!(plan_cycle_body_style(&sch, &single).unwrap().is_none());
    }

    #[test]
    fn is_power_symbol_checks_lib_power_flag_and_extends_not_hash_prefix() {
        let sch = parse(
            r#"(kicad_sch
                (lib_symbols
                    (symbol "power:GND" (power global))
                    (symbol "power:LOCAL_VCC" (power local))
                    (symbol "power:LEGACY_PWR" (power))
                    (symbol "power:DERIVED_GND" (extends "GND"))
                    (symbol "Graphic:LOGO")
                )
            )"#,
        )
        .unwrap();
        // Custom power symbol WITHOUT '#' reference prefix is still a power symbol.
        let custom_pwr = parse(r#"(symbol (lib_id "power:LOCAL_VCC") (property "Reference" "PWR1"))"#).unwrap();
        assert!(is_power_symbol(&sch, &custom_pwr));
        // Global, legacy, and derived power symbols all return true.
        let gnd = parse(r##"(symbol (lib_id "power:GND") (property "Reference" "#PWR01"))"##).unwrap();
        assert!(is_power_symbol(&sch, &gnd));
        let legacy = parse(r##"(symbol (lib_id "power:LEGACY_PWR") (property "Reference" "#PWR02"))"##).unwrap();
        assert!(is_power_symbol(&sch, &legacy));
        let derived = parse(r#"(symbol (lib_id "power:DERIVED_GND") (property "Reference" "V0"))"#).unwrap();
        assert!(is_power_symbol(&sch, &derived));
        // Graphics-only symbol WITH '#' reference prefix but no `(power ...)` flag is NOT a power symbol.
        let graphic = parse(r##"(symbol (lib_id "Graphic:LOGO") (property "Reference" "#G1"))"##).unwrap();
        assert!(!is_power_symbol(&sch, &graphic));

        // Non-empty `(lib_name ...)` takes precedence over `(lib_id ...)` in both directions.
        let sch_ln = parse(
            r#"(kicad_sch
                (lib_symbols
                    (symbol "R" (symbol "R_1_1"))
                    (symbol "R_1" (power local) (symbol "R_1_1_1") (symbol "R_1_1_2"))
                    (symbol "P_BASE" (power global) (symbol "P_BASE_1_1") (symbol "P_BASE_1_2"))
                    (symbol "P_PLAIN" (symbol "P_PLAIN_1_1"))
                )
            )"#,
        )
        .unwrap();
        // lib_name "R_1" has power + 2 body styles, while lib_id "R" has neither.
        let sym_a = parse(r#"(symbol (lib_name "R_1") (lib_id "R") (unit 1) (body_style 1))"#).unwrap();
        assert!(is_power_symbol(&sch_ln, &sym_a));
        assert_eq!(plan_cycle_body_style(&sch_ln, &sym_a).unwrap().unwrap().0, 2);
        // Reverse: lib_name "P_PLAIN" has neither, while lib_id "P_BASE" has power + 2 body styles.
        let sym_b = parse(r#"(symbol (lib_name "P_PLAIN") (lib_id "P_BASE") (unit 1) (body_style 1))"#).unwrap();
        assert!(!is_power_symbol(&sch_ln, &sym_b));
        assert!(plan_cycle_body_style(&sch_ln, &sym_b).unwrap().is_none());
    }

    #[test]
    fn toggle_symbol_attr_handles_inverted_flags_multi_unit_sync_and_pos_files_scope() {
        let u1a = parse(r#"(symbol (lib_id "Amp:LM358") (unit 1) (in_bom yes) (on_board yes) (dnp yes) (property "Reference" "U1") (instances (project "p" (path "/r" (reference "U1")))))"#).unwrap();
        let u1b = parse(r#"(symbol (lib_id "Amp:LM358") (unit 2) (in_bom yes) (on_board yes) (dnp no) (property "Reference" "U1") (instances (project "p" (path "/r" (reference "U1")))))"#).unwrap();
        let u1a_dup = parse(r#"(symbol (lib_id "Amp:LM358") (unit 1) (in_bom yes) (on_board yes) (dnp no) (property "Reference" "U1"))"#).unwrap();
        let uq1 = parse(r#"(symbol (lib_id "Amp:LM358") (unit 1) (property "Reference" "U?"))"#).unwrap();
        let uq2 = parse(r#"(symbol (lib_id "Amp:LM358") (unit 2) (property "Reference" "U?"))"#).unwrap();
        let sheet_node = parse(r#"(sheet (at 0 0) (size 10 10) (in_bom yes) (on_board yes) (dnp no) (instances (project "p" (path "/r" (page "2")))))"#).unwrap();
        let area = parse(r#"(rule_area (in_bom yes) (on_board yes) (dnp no))"#).unwrap();
        let items = vec![u1a, u1b, u1a_dup, uq1, uq2, sheet_node, area];

        // Selecting DNP U1A alone collects U1B (different unit, skips same-unit u1a_dup) BEFORE deciding:
        // first toggle sets BOTH to DNP=yes (only U1B changes since U1A is already yes);
        // next toggle clears BOTH to DNP=no!
        let (dnp_on, dnp_put) = plan_toggle_symbol_attr(None, &items, &[0], SymbolAttr::Dnp, None, None, None).unwrap();
        assert!(dnp_on);
        assert_eq!(dnp_put.len(), 1);
        assert_eq!(dnp_put[0].get("unit").unwrap().arg(0), "2");
        assert_eq!(dnp_put[0].get("dnp").unwrap().arg(0), "yes");
        let mut items_both_dnp = items.clone();
        items_both_dnp[1] = dnp_put[0].clone();
        let (dnp_off, dnp_put2) = plan_toggle_symbol_attr(None, &items_both_dnp, &[0], SymbolAttr::Dnp, None, None, None).unwrap();
        assert!(!dnp_off);
        assert_eq!(dnp_put2.len(), 2);
        assert_eq!(dnp_put2[0].get("dnp").unwrap().arg(0), "no");
        assert_eq!(dnp_put2[1].get("dnp").unwrap().arg(0), "no");

        let (bom_ex, bom_put) = plan_toggle_symbol_attr(None, &items, &[0], SymbolAttr::ExcludeFromBom, None, None, None).unwrap();
        assert!(bom_ex);
        assert_eq!(bom_put.len(), 2);
        assert_eq!(bom_put[0].get("in_bom").unwrap().arg(0), "no");
        assert_eq!(bom_put[1].get("in_bom").unwrap().arg(0), "no");

        let (pos_ex, pos_put) = plan_toggle_symbol_attr(None, &items, &[0], SymbolAttr::ExcludeFromPosFiles, None, None, None).unwrap();
        assert!(pos_ex);
        assert_eq!(pos_put.len(), 2);
        assert_eq!(pos_put[0].get("in_pos_files").unwrap().arg(0), "no");

        // Unannotated `U?` does NOT sync to another `U?`.
        let (uq_sim, uq_put) = plan_toggle_symbol_attr(None, &items, &[3], SymbolAttr::ExcludeFromSim, None, None, None).unwrap();
        assert!(uq_sim);
        assert_eq!(uq_put.len(), 1);
        assert_eq!(uq_put[0].get("exclude_from_sim").unwrap().arg(0), "yes");

        // `ExcludeFromPosFiles` rejects sheet and rule_area, while `Dnp` accepts both.
        assert!(plan_toggle_symbol_attr(None, &items, &[5, 6], SymbolAttr::ExcludeFromPosFiles, None, None, None).is_err());
        let (sa_dnp, sa_put) = plan_toggle_symbol_attr(None, &items, &[5, 6], SymbolAttr::Dnp, None, None, None).unwrap();
        assert!(sa_dnp);
        assert_eq!(sa_put.len(), 2);

        // With variant "A" active, `setExcludeFromBoard` on symbol + sheet + rule_area:
        // ONLY the symbol uses its instance's variant "A" (base `on_board` untouched);
        // sheet and rule_area ALWAYS change base `on_board` (`sch_symbol.cpp:2325`, `sch_sheet.h:513`).
        let (vb_on, vb_put) = plan_toggle_symbol_attr(
            None,
            &items,
            &[0, 5, 6],
            SymbolAttr::ExcludeFromBoard,
            None,
            Some("/r"),
            Some("A"),
        )
        .unwrap();
        assert!(vb_on);
        assert_eq!(vb_put.len(), 4); // U1A, U1B, sheet, rule_area
        // Symbol U1A base `on_board` is still `yes`, variant "A" has `on_board no`.
        assert_eq!(vb_put[0].get("on_board").unwrap().arg(0), "yes");
        assert!(effective_symbol_attr(&vb_put[0], SymbolAttr::ExcludeFromBoard, Some("/r"), Some("A")));
        assert!(!effective_symbol_attr(&vb_put[0], SymbolAttr::ExcludeFromBoard, Some("/r"), None));
        // Sheet & rule_area changed base `on_board` to `no`.
        assert_eq!(vb_put[2].get("on_board").unwrap().arg(0), "no");
        assert_eq!(vb_put[3].get("on_board").unwrap().arg(0), "no");

        // Shared child sheet instance refs override base refs in both directions:
        // (1) Same base U1A/U1B, different instance refs U2A/U3B -> toggling U2A leaves U3B alone.
        let sh_a = parse(r#"(symbol (lib_id "Amp:LM358") (unit 1) (dnp no) (property "Reference" "U1") (instances (project "p" (path "/r/c" (reference "U2") (unit 1)))))"#).unwrap();
        let sh_b = parse(r#"(symbol (lib_id "Amp:LM358") (unit 2) (dnp no) (property "Reference" "U1") (instances (project "p" (path "/r/c" (reference "U3") (unit 2)))))"#).unwrap();
        let (_, put_diff) = plan_toggle_symbol_attr(None, &[sh_a, sh_b], &[0], SymbolAttr::Dnp, Some("p"), Some("/r/c"), None).unwrap();
        assert_eq!(put_diff.len(), 1);

        // (2) Different base refs U1A/U9B, same instance ref U2A/U2B -> toggling U2A syncs U2B.
        let sh_c = parse(r#"(symbol (lib_id "Amp:LM358") (unit 1) (dnp no) (property "Reference" "U1") (instances (project "p" (path "/r/c" (reference "U2") (unit 1)))))"#).unwrap();
        let sh_d = parse(r#"(symbol (lib_id "Amp:LM358") (unit 2) (dnp no) (property "Reference" "U9") (instances (project "p" (path "/r/c" (reference "U2") (unit 2)))))"#).unwrap();
        let (_, put_same) = plan_toggle_symbol_attr(None, &[sh_c, sh_d], &[0], SymbolAttr::Dnp, Some("p"), Some("/r/c"), None).unwrap();
        assert_eq!(put_same.len(), 2);

        // Explicit missing sheet path `/B` when only `/A` exists: reads base ref/unit (`U1`, 1)
        // and refuses variant writes before commit rather than mutating `/A` or base!
        let only_a = parse(r#"(symbol (lib_id "Amp:LM358") (unit 1) (dnp no) (property "Reference" "U1") (instances (project "p" (path "/A" (reference "U9") (unit 2)))))"#).unwrap();
        assert_eq!(symbol_ref_for_path(&only_a, Some("p"), Some("/B")), "U1");
        assert_eq!(symbol_unit_for_path(&only_a, Some("p"), Some("/B")), 1);
        assert!(plan_toggle_symbol_attr(None, &[only_a], &[0], SymbolAttr::Dnp, Some("p"), Some("/B"), Some("V")).is_err());

        // Symbol with no `(instances ...)` at all also refuses variant writes rather than mutating base.
        let no_inst = parse(r#"(symbol (lib_id "Amp:LM358") (unit 1) (dnp no) (property "Reference" "U1"))"#).unwrap();
        assert!(plan_toggle_symbol_attr(None, &[no_inst], &[0], SymbolAttr::Dnp, Some("p"), Some("/B"), Some("V")).is_err());
    }

    #[test]
    fn justify_text_preserves_vertical_and_mirror_skips_vertical_labels_and_strips_autoplaced() {
        // 1. PCB gr_text with `(justify right top mirror)`: Left -> `left top mirror`, Center -> `top mirror`.
        let mut gr = parse(r#"(gr_text "Hi" (at 0 0) (effects (font (size 1 1)) (justify right top mirror)))"#).unwrap();
        assert!(apply_justify_top_level(&mut gr, true, HorizJustify::Left));
        let toks = |n: &Sexpr| -> Vec<String> {
            n.get("effects")
                .and_then(|e| e.get("justify"))
                .map(|j| j.items().iter().skip(1).map(|c| c.text()).collect())
                .unwrap_or_default()
        };
        assert_eq!(toks(&gr), vec!["left", "top", "mirror"]);
        assert!(apply_justify_top_level(&mut gr, true, HorizJustify::Center));
        assert_eq!(toks(&gr), vec!["top", "mirror"]);

        // 2. Center justify with no vertical/mirror removes the empty `(justify)` node completely.
        let mut plain = parse(r#"(text "Note" (at 0 0 0) (effects (font (size 1 1)) (justify left)))"#).unwrap();
        assert!(apply_justify_top_level(&mut plain, false, HorizJustify::Center));
        assert!(plain.get("effects").unwrap().get("justify").is_none());

        // 3. Schematic local labels: horizontal (0° and 180°) justify AND update spin angle
        //    (Right -> 180°, Center/Left -> 0°, anchor unchanged); vertical (90°) and global_label are skipped.
        let mut lbl_h = parse(r#"(label "SIG" (at 10 20 0) (effects (font (size 1 1)) (justify left bottom)))"#).unwrap();
        let mut lbl_v = parse(r#"(label "SIG" (at 0 0 90) (effects (font (size 1 1))))"#).unwrap();
        let mut glbl = parse(r#"(global_label "VCC" (at 0 0 0) (fields_autoplaced yes) (effects (font (size 1 1))) (property "Intersheetrefs" "${INTERSHEET_REFS}" (at 0 0 0) (effects (font (size 1 1)))))"#).unwrap();
        assert!(apply_justify_top_level(&mut lbl_h, false, HorizJustify::Right));
        assert_eq!(toks(&lbl_h), vec!["right", "bottom"]);
        assert_eq!(lbl_h.get("at").unwrap().num(0), Some(10.0));
        assert_eq!(lbl_h.get("at").unwrap().num(1), Some(20.0));
        assert_eq!(lbl_h.get("at").unwrap().num(2), Some(180.0));
        assert!(apply_justify_top_level(&mut lbl_h, false, HorizJustify::Center));
        assert_eq!(toks(&lbl_h), vec!["bottom"]);
        assert_eq!(lbl_h.get("at").unwrap().num(2), Some(0.0));
        assert!(!apply_justify_top_level(&mut lbl_v, false, HorizJustify::Right));
        assert!(!apply_justify_top_level(&mut glbl, false, HorizJustify::Right));
        // A selected property under a global_label IS a SCH_FIELD_T and strips parent fields_autoplaced.
        let glbl_prop = glbl.items().iter().position(|n| n.key() == "property").unwrap();
        assert!(apply_justify_child(&mut glbl, glbl_prop, false, HorizJustify::Right));
        assert!(glbl.get("fields_autoplaced").is_none());
        let glbl_prop_after = glbl.items().iter().position(|n| n.key() == "property").unwrap();
        assert_eq!(toks(&glbl.items()[glbl_prop_after]), vec!["right"]);

        // 4. Schematic symbol fields (no UUIDs): Reference (already left) still strips `(fields_autoplaced yes)`
        //    unconditionally, and Value on the same symbol is found fresh by name after index shift.
        let mut sym = parse(r#"(symbol (lib_id "Device:R") (fields_autoplaced yes) (property "Reference" "R1" (at 0 0 0) (effects (font (size 1 1)) (justify left))) (property "Value" "10k" (at 0 0 0) (effects (font (size 1 1)))))"#).unwrap();
        let ref_idx = sym.items().iter().position(|n| n.key() == "property" && n.arg(0) == "Reference").unwrap();
        assert!(apply_justify_child(&mut sym, ref_idx, false, HorizJustify::Left));
        assert!(sym.get("fields_autoplaced").is_none());
        let val_idx = sym.items().iter().position(|n| n.key() == "property" && n.arg(0) == "Value").unwrap();
        assert!(apply_justify_child(&mut sym, val_idx, false, HorizJustify::Left));
        let ref_after = sym.items().iter().position(|n| n.key() == "property" && n.arg(0) == "Reference").unwrap();
        let val_after = sym.items().iter().position(|n| n.key() == "property" && n.arg(0) == "Value").unwrap();
        assert_eq!(toks(&sym.items()[ref_after]), vec!["left"]);
        assert_eq!(toks(&sym.items()[val_after]), vec!["left"]);

        // 5. Locked PCB text is refused.
        let mut locked = parse(r#"(gr_text "L" (at 0 0) (locked yes) (effects (font (size 1 1))))"#).unwrap();
        assert!(!apply_justify_top_level(&mut locked, true, HorizJustify::Right));
    }

    #[test]
    #[ignore = "needs libkicad_blood"]
    fn real_engine_variant_attr_round_trips_through_pcbnew() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("variant_test.kicad_pcb");
        let board = r#"(kicad_pcb
	(version 20260206)
	(generator "pcbnew")
	(generator_version "10.0")
	(general
		(thickness 1.6)
	)
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(2 "B.Cu" signal)
	)
	(setup)
	(net 0 "")
	(footprint "R"
		(layer "F.Cu")
		(uuid "11111111-1111-1111-1111-111111111111")
		(at 10 10)
		(attr smd)
	)
	(footprint "C"
		(layer "F.Cu")
		(uuid "22222222-2222-2222-2222-222222222222")
		(at 20 10)
		(attr smd exclude_from_bom)
		(variant
			(name "A")
			(exclude_from_bom no)
			(dnp yes)
		)
	)
)
"#;
        std::fs::write(&path, board).unwrap();
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let id_r = doc.find("11111111-1111-1111-1111-111111111111").expect("R");
        let id_c = doc.find("22222222-2222-2222-2222-222222222222").expect("C");

        // 1. Base-only footprint R with absent variant "A" -> creates `(variant (name "A") (exclude_from_bom yes))`.
        let on_r = doc.toggle_footprint_attr(&[id_r], FootprintAttr::ExcludeFromBom, Some("A")).unwrap();
        assert!(on_r);
        // 2. Footprint C with `(attr smd exclude_from_bom) (variant (name "A") (exclude_from_bom no) (dnp yes))` ->
        // toggling BOM on "A" keeps 1 variant, retains `(dnp yes)`, effective yes, base untouched.
        let on_c = doc.toggle_footprint_attr(&[id_c], FootprintAttr::ExcludeFromBom, Some("A")).unwrap();
        assert!(on_c);

        // Save and reopen through real libkicad_blood / pcbnew parser to confirm round-trip validity.
        let out = doc.text().unwrap();
        let path2 = dir.path().join("variant_reopen.kicad_pcb");
        std::fs::write(&path2, &out).unwrap();
        let mut doc2 = crate::engine::Document::open(&path2).unwrap();
        let root = parse(&doc2.text().unwrap()).unwrap();
        let fps: Vec<_> = root.all("footprint").collect();
        assert_eq!(fps.len(), 2);
        let fp_r = fps.iter().find(|f| f.arg(0) == "R").unwrap();
        let fp_c = fps.iter().find(|f| f.arg(0) == "C").unwrap();
        assert!(effective_fp_attr(fp_r, FootprintAttr::ExcludeFromBom, Some("A")));
        assert!(!effective_fp_attr(fp_r, FootprintAttr::ExcludeFromBom, None));
        assert_eq!(fp_r.all("variant").count(), 1);
        assert_eq!(fp_r.get("variant").unwrap().get("name").unwrap().arg(0), "A");

        assert!(effective_fp_attr(fp_c, FootprintAttr::ExcludeFromBom, Some("A")));
        assert!(effective_fp_attr(fp_c, FootprintAttr::ExcludeFromBom, None));
        assert_eq!(fp_c.all("variant").count(), 1);
        assert_eq!(fp_c.get("variant").unwrap().get("name").unwrap().arg(0), "A");
        assert_eq!(fp_c.get("variant").unwrap().get("dnp").unwrap().arg(0), "yes");
    }

    #[test]
    fn clear_variant_symbol_removes_override_preserves_siblings_and_checks_path() {
        let sym = parse(
            r#"(symbol (lib_id "Device:R")
                (instances
                    (project "P"
                        (path "/root/A/"
                            (reference "R1") (unit 1)
                            (variant (name "Prod") (symbol_override "Device:R_Small"))
                            (variant (name "QA") (dnp yes) (symbol_override "Device:R_US"))))
                    (project "Q"
                        (path "/root/B"
                            (reference "R2") (unit 1)
                            (variant (name "Prod") (symbol_override "Device:R_US"))))))"#,
        )
        .unwrap();

        // Empty variant is refused.
        assert!(plan_clear_variant_symbol(&sym, Some("P"), Some("/root/A"), "").is_err());

        // Explicit missing path is refused without touching /root/A or /root/B.
        assert!(plan_clear_variant_symbol(&sym, Some("P"), Some("/root/C"), "Prod").is_err());

        // Trailing-slash normalization: /root/A matches stored /root/A/ and drops empty Prod variant.
        let cleared_prod = plan_clear_variant_symbol(&sym, Some("P"), Some("/root/A"), "Prod")
            .unwrap()
            .expect("Prod override cleared");
        let path_a = find_instance_path(&cleared_prod, Some("P"), Some("/root/A")).unwrap();
        assert!(
            path_a.all("variant").all(|v| variant_name(v).as_deref() != Some("Prod")),
            "empty Prod variant node should be pruned"
        );
        // QA on /root/A and Prod on /root/B must remain intact.
        assert!(
            path_a
                .all("variant")
                .any(|v| variant_name(v).as_deref() == Some("QA") && v.get("symbol_override").is_some())
        );
        let path_b = find_instance_path(&cleared_prod, Some("Q"), Some("/root/B")).unwrap();
        assert!(
            path_b
                .all("variant")
                .any(|v| variant_name(v).as_deref() == Some("Prod") && v.get("symbol_override").is_some())
        );

        // Clearing QA preserves `(dnp yes)` and keeps the variant node.
        let cleared_qa = plan_clear_variant_symbol(&sym, Some("P"), Some("/root/A"), "QA")
            .unwrap()
            .expect("QA override cleared");
        let path_a_qa = find_instance_path(&cleared_qa, Some("P"), Some("/root/A")).unwrap();
        let qa = path_a_qa
            .all("variant")
            .find(|v| variant_name(v).as_deref() == Some("QA"))
            .expect("QA variant kept for dnp");
        assert!(qa.get("symbol_override").is_none());
        assert_eq!(qa.get("dnp").unwrap().arg(0), "yes");

        // Clearing QA a second time is a no-op (Ok(None)).
        assert!(
            plan_clear_variant_symbol(&cleared_qa, Some("P"), Some("/root/A"), "QA")
                .unwrap()
                .is_none()
        );

        // Root path "/" never matches "".
        let root_sym = parse(
            r#"(symbol (lib_id "Device:R")
                (instances (project "P" (path "/" (reference "R1") (unit 1)
                    (variant (name "Prod") (symbol_override "Device:R_Small"))))))"#,
        )
        .unwrap();
        assert!(plan_clear_variant_symbol(&root_sym, Some("P"), Some(""), "Prod").is_err());
        assert!(
            plan_clear_variant_symbol(&root_sym, Some("P"), Some("/"), "Prod")
                .unwrap()
                .is_some()
        );

        // Differential pruning: base `(dnp no)` + variant `(dnp no)` alone drops the variant,
        // whereas `(field ...)` or non-default `(pin_map_override ...)` alone keeps it.
        let diff_sym = parse(
            r#"(symbol (lib_id "Device:R") (dnp no)
                (instances (project "P" (path "/A/" (reference "R1") (unit 1)
                    (variant (name "SameAttr") (dnp no) (symbol_override "Device:R_Small"))
                    (variant (name "WithField") (field (name "Value") (value "10k")) (symbol_override "Device:R_Small"))
                    (variant (name "WithPinMap") (pin_map_override (mode identity)) (symbol_override "Device:R_Small"))
                    (variant (name "DefaultPinMap") (pin_map_override (mode library_default)) (symbol_override "Device:R_Small"))))))"#,
        )
        .unwrap();
        let c1 = plan_clear_variant_symbol(&diff_sym, Some("P"), Some("/A"), "SameAttr").unwrap().unwrap();
        assert!(find_instance_path(&c1, Some("P"), Some("/A")).unwrap().all("variant").all(|v| variant_name(v).as_deref() != Some("SameAttr")));
        let c2 = plan_clear_variant_symbol(&diff_sym, Some("P"), Some("/A"), "WithField").unwrap().unwrap();
        assert!(find_instance_path(&c2, Some("P"), Some("/A")).unwrap().all("variant").any(|v| variant_name(v).as_deref() == Some("WithField") && v.get("field").is_some() && v.get("symbol_override").is_none()));
        let c3 = plan_clear_variant_symbol(&diff_sym, Some("P"), Some("/A"), "WithPinMap").unwrap().unwrap();
        assert!(find_instance_path(&c3, Some("P"), Some("/A")).unwrap().all("variant").any(|v| variant_name(v).as_deref() == Some("WithPinMap") && v.get("pin_map_override").is_some() && v.get("symbol_override").is_none()));
        let c4 = plan_clear_variant_symbol(&diff_sym, Some("P"), Some("/A"), "DefaultPinMap").unwrap().unwrap();
        assert!(find_instance_path(&c4, Some("P"), Some("/A")).unwrap().all("variant").all(|v| variant_name(v).as_deref() != Some("DefaultPinMap")));

        // Save As project-preference control: Old first at `/root/A/` and Current second at `/root/A`.
        // Active project `Current` must target Current:Part for `/root/A`, `/root/A/`, and `None`,
        // leaving Old:Part intact.
        let save_as = parse(
            r#"(symbol (lib_id "Device:R")
                (instances
                    (project "Old"
                        (path "/root/A/" (reference "R1") (unit 1)
                            (variant (name "V") (symbol_override "Old:Part"))))
                    (project "Current"
                        (path "/root/A" (reference "R1") (unit 1)
                            (variant (name "V") (symbol_override "Current:Part"))))))"#,
        )
        .unwrap();
        for sp in [Some("/root/A"), Some("/root/A/"), None] {
            let cleared = plan_clear_variant_symbol(&save_as, Some("Current"), sp, "V")
                .unwrap()
                .expect("Current override cleared");
            let old_p = find_instance_path(&cleared, Some("Old"), Some("/root/A")).unwrap();
            assert_eq!(
                old_p.get("variant").unwrap().get("symbol_override").unwrap().arg(0),
                "Old:Part",
                "Old project override must stay intact for path {sp:?}"
            );
            let cur_p = find_instance_path(&cleared, Some("Current"), Some("/root/A")).unwrap();
            assert!(cur_p.get("variant").is_none(), "Current override must be cleared for path {sp:?}");
        }
        // Ambiguous pathless write when neither project matches active project must be refused.
        assert!(plan_clear_variant_symbol(&save_as, Some("Third"), None, "V").is_err());
        assert!(plan_clear_variant_symbol(&save_as, None, None, "V").is_err());

        // Renamed project with only Old stored retains the sole old-name match.
        let renamed_only_old = parse(
            r#"(symbol (lib_id "Device:R")
                (instances
                    (project "Old"
                        (path "/root/A/" (reference "R1") (unit 1)
                            (variant (name "V") (symbol_override "Old:Part"))))))"#,
        )
        .unwrap();
        assert!(
            plan_clear_variant_symbol(&renamed_only_old, Some("Renamed"), Some("/root/A"), "V")
                .unwrap()
                .is_some()
        );
        assert!(
            plan_clear_variant_symbol(&renamed_only_old, Some("Renamed"), None, "V")
                .unwrap()
                .is_some()
        );

        // `plan_toggle_symbol_attr` also prefers active project `Current` over `Old`.
        let (_, toggled) = plan_toggle_symbol_attr(
            None,
            &[save_as],
            &[0],
            SymbolAttr::Dnp,
            Some("Current"),
            Some("/root/A"),
            Some("V"),
        )
        .unwrap();
        assert!(effective_symbol_attr_in(&toggled[0], SymbolAttr::Dnp, Some("Current"), Some("/root/A"), Some("V")));
        assert!(!effective_symbol_attr_in(&toggled[0], SymbolAttr::Dnp, Some("Old"), Some("/root/A"), Some("V")));
    }

    #[test]
    fn bare_pasted_lib_name_alias_retains_lib_id_namespace_for_extends() {
        // Unrelated bare `(symbol "Base" ...)` must NOT shadow `Lib:Base` for either bare `MY_1`
        // or qualified `Lib:MY_1`.
        let sheet = parse(
            r#"(kicad_sch
                (lib_symbols
                    (symbol "Base"
                        (symbol "Base_1_1"))
                    (symbol "Lib:Base" (power)
                        (symbol "Base_1_1")
                        (symbol "Base_1_2"))
                    (symbol "MY_1" (extends "Base"))
                    (symbol "Lib:MY_1" (extends "Base")))
                (symbol (lib_id "Lib:MY") (lib_name "MY_1") (unit 1))
                (symbol (lib_id "Lib:MY") (lib_name "Lib:MY_1") (unit 1)))"#,
        )
        .unwrap();
        for sym in sheet.all("symbol") {
            assert!(is_power_symbol(&sheet, sym));
            let (next, _) = plan_cycle_body_style(&sheet, sym).unwrap().expect("2 body styles");
            assert_eq!(next, 2);
        }
    }

    #[test]
    fn symbol_variants_match_exact_while_footprint_variants_ignore_case() {
        let sym = parse(
            r#"(symbol (lib_id "Device:R") (unit 1) (dnp no)
                (instances
                    (project "proj"
                        (path "/root"
                            (reference "R1")
                            (unit 1)
                            (variant (name "proto") (dnp yes))))))"#,
        )
        .unwrap();
        // Schematics use std::map (exact match): under "Proto", symbol override "proto" does NOT apply.
        assert!(!effective_symbol_attr_in(&sym, SymbolAttr::Dnp, Some("proj"), Some("/root"), Some("Proto")));
        assert!(effective_symbol_attr_in(&sym, SymbolAttr::Dnp, Some("proj"), Some("/root"), Some("proto")));

        // Footprints use CASE_INSENSITIVE_MAP: under "Proto", footprint override "proto" DOES apply.
        let fp = parse(
            r#"(footprint "R:R_0603" (layer "F.Cu")
                (variant (name "proto") (exclude_from_bom yes)))"#,
        )
        .unwrap();
        assert!(effective_fp_attr(&fp, FootprintAttr::ExcludeFromBom, Some("Proto")));
        assert!(effective_fp_attr(&fp, FootprintAttr::ExcludeFromBom, Some("proto")));
        assert!(!effective_fp_attr(&fp, FootprintAttr::ExcludeFromBom, None));
    }

    #[test]
    fn exclude_from_sim_pre_20260828_unicode_and_stale_no_repair() {
        // Unicode variant mismatch: stored "Été" with active "été" (and "Ω"/"ω") must be refused
        // when setting exclude_from_sim on pre-20260828 boards.
        let fp_ete = parse(
            r#"(footprint "R:R_0603" (layer "F.Cu") (attr smd)
                (variant (name "Été") (dnp yes)))"#,
        )
        .unwrap();
        assert!(
            plan_toggle_footprint_attr_for_version(
                std::slice::from_ref(&fp_ete),
                FootprintAttr::ExcludeFromSim,
                Some("été"),
                20260206,
            )
            .is_err()
        );

        let fp_omega = parse(
            r#"(footprint "R:R_0603" (layer "F.Cu") (attr smd exclude_from_sim)
                (variant (name "Ω") (dnp yes)))"#,
        )
        .unwrap();
        assert!(
            plan_toggle_footprint_attr_for_version(
                std::slice::from_ref(&fp_omega),
                FootprintAttr::ExcludeFromSim,
                Some("ω"),
                20260206,
            )
            .is_err()
        );

        // Some("") normalizes to default variant: setting refused, clearing allowed.
        let fp_clean = parse(r#"(footprint "R:R_0603" (layer "F.Cu") (attr smd))"#).unwrap();
        assert!(
            plan_toggle_footprint_attr_for_version(
                std::slice::from_ref(&fp_clean),
                FootprintAttr::ExcludeFromSim,
                Some(""),
                20260206,
            )
            .is_err()
        );
        let fp_base_set =
            parse(r#"(footprint "R:R_0603" (layer "F.Cu") (attr smd exclude_from_sim))"#).unwrap();
        let (state, repaired_base) = plan_toggle_footprint_attr_for_version(
            std::slice::from_ref(&fp_base_set),
            FootprintAttr::ExcludeFromSim,
            Some(""),
            20260206,
        )
        .unwrap();
        assert!(!state);
        assert!(!has_fp_attr(&repaired_base[0], FootprintAttr::ExcludeFromSim));

        // Stale `(variant (name "A") (exclude_from_sim no))` with base off: toggle repairs it by
        // removing the override (and pruning the empty variant).
        let fp_stale_no = parse(
            r#"(footprint "R:R_0603" (layer "F.Cu") (attr smd)
                (variant (name "A") (exclude_from_sim no)))"#,
        )
        .unwrap();
        let (state_no, repaired_no) = plan_toggle_footprint_attr_for_version(
            std::slice::from_ref(&fp_stale_no),
            FootprintAttr::ExcludeFromSim,
            Some("a"),
            20260206,
        )
        .unwrap();
        assert!(!state_no);
        assert_eq!(repaired_no.len(), 1);
        assert!(repaired_no[0].all("variant").next().is_none());

        // Clean board in variant "A" is still refused.
        assert!(
            plan_toggle_footprint_attr_for_version(
                std::slice::from_ref(&fp_clean),
                FootprintAttr::ExcludeFromSim,
                Some("A"),
                20260206,
            )
            .is_err()
        );
    }
}
