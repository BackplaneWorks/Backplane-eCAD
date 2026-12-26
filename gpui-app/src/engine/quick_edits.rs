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
            let items = footprint.items_mut();
            let pos = items
                .iter()
                .position(|c| matches!(c.key(), "pad" | "fp_line" | "fp_rect" | "fp_circle" | "fp_arc" | "fp_poly" | "model" | "zone"))
                .unwrap_or(items.len());
            items.insert(pos, list("attr", [atom(want)]));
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
            if variant_name(v).as_deref() == Some(vname) {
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
        .position(|c| c.key() == "variant" && variant_name(c).as_deref() == Some(vname))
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
    let lib_prefix = lib_id.split_once(':').map(|(l, _)| l);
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
            current = if base.contains(':') {
                base
            } else if let Some(prefix) = lib_prefix {
                format!("{prefix}:{base}")
            } else {
                base
            };
        } else {
            break;
        }
    }
    max_style
}

/// Preferred library symbol key for a schematic `(symbol ...)`: KiCad 17.4 (`sch_symbol.cpp:1139-1145`,
/// `sch_screen.cpp:783`) prefers a non-empty `(lib_name ...)` over `(lib_id ...)`.
fn symbol_lib_key(symbol: &Sexpr) -> String {
    let lib_name = symbol.get("lib_name").map(|n| n.arg(0)).unwrap_or_default();
    if !lib_name.is_empty() {
        return lib_name;
    }
    symbol.get("lib_id").map(|n| n.arg(0)).unwrap_or_default()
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
    let lib_id = symbol_lib_key(symbol);
    if lib_id.is_empty() {
        return false;
    }
    let mut visited = HashSet::new();
    let mut current = lib_id.clone();
    let lib_prefix = lib_id.split_once(':').map(|(l, _)| l);
    for _ in 0..16 {
        if !visited.insert(current.clone()) {
            break;
        }
        let Some(def) = lib_symbols.all("symbol").find(|s| s.arg(0) == current) else {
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
            current = if base.contains(':') {
                base
            } else if let Some(prefix) = lib_prefix {
                format!("{prefix}:{base}")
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
    let lib_id = symbol_lib_key(symbol);
    if lib_id.is_empty() {
        return Err("Cycle Body Style: symbol has no lib_id".into());
    }
    let count = library_body_style_count(sheet_root, &lib_id);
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

fn find_instance_path<'a>(item: &'a Sexpr, sheet_path: Option<&str>) -> Option<&'a Sexpr> {
    let inst = item.get("instances")?;
    for proj in inst.all("project") {
        for p in proj.all("path") {
            match sheet_path {
                Some(want) if p.arg(0) == want => return Some(p),
                Some(_) => {}
                None => return Some(p),
            }
        }
    }
    None
}

fn find_instance_path_mut<'a>(item: &'a mut Sexpr, sheet_path: Option<&str>) -> Option<&'a mut Sexpr> {
    let inst = item.get_mut("instances")?;
    let mut found: Option<(usize, usize)> = None;
    'outer: for (pi, proj) in inst.items().iter().enumerate() {
        if proj.key() != "project" {
            continue;
        }
        for (ki, p) in proj.items().iter().enumerate() {
            if p.key() != "path" {
                continue;
            }
            match sheet_path {
                Some(want) if p.arg(0) == want => {
                    found = Some((pi, ki));
                    break 'outer;
                }
                Some(_) => {}
                None => {
                    found = Some((pi, ki));
                    break 'outer;
                }
            }
        }
    }
    let (pi, ki) = found?;
    Some(&mut inst.items_mut()[pi].items_mut()[ki])
}

pub(crate) fn effective_symbol_attr(
    item: &Sexpr,
    attr: SymbolAttr,
    sheet_path: Option<&str>,
    active_variant: Option<&str>,
) -> bool {
    if let Some(vname) = active_variant.filter(|s| !s.is_empty())
        && attr.uses_variant_on(item.key())
        && let Some(path_node) = find_instance_path(item, sheet_path)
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
    sheet_path: Option<&str>,
    vname: &str,
    excluded: bool,
) -> R<bool> {
    if !attr.uses_variant_on(item.key()) {
        return Ok(set_symbol_attr(item, attr, excluded));
    }
    let base = has_symbol_attr(item, attr);
    let Some(path_node) = find_instance_path_mut(item, sheet_path) else {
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

fn symbol_ref_for_path(sym: &Sexpr, sheet_path: Option<&str>) -> String {
    if let Some(p) = sheet_path.and_then(|sp| find_instance_path(sym, Some(sp)))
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

fn symbol_unit_for_path(sym: &Sexpr, sheet_path: Option<&str>) -> u32 {
    if let Some(p) = sheet_path.and_then(|sp| find_instance_path(sym, Some(sp)))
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
            let r = symbol_ref_for_path(item, sheet_path);
            let u = symbol_unit_for_path(item, sheet_path);
            let lib_id = item.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
            if !is_pwr && is_annotated_ref(&r) && !lib_id.is_empty() {
                for (j, other) in sheet_items.iter().enumerate() {
                    if j != idx
                        && other.key() == "symbol"
                        && symbol_ref_for_path(other, sheet_path) == r
                        && symbol_unit_for_path(other, sheet_path) != u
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
        .any(|&i| !effective_symbol_attr(&sheet_items[i], attr, sheet_path, active_variant));
    let mut updated = Vec::new();
    for idx in collected {
        let mut copy = sheet_items[idx].clone();
        let changed = match active_variant {
            Some(vname) => set_symbol_variant_attr(&mut copy, attr, sheet_path, vname, new_state)?,
            None => set_symbol_attr(&mut copy, attr, new_state),
        };
        if changed {
            updated.push(copy);
        }
    }
    Ok((new_state, updated))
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
        let (new_state, put) = plan_toggle_footprint_attr(&fps, flag, active_variant)?;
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
        let (new_state, put) = plan_toggle_symbol_attr(
            Some(&root),
            &sheet_items,
            &selected_indices,
            attr,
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
        let (dnp_on, dnp_put) = plan_toggle_symbol_attr(None, &items, &[0], SymbolAttr::Dnp, None, None).unwrap();
        assert!(dnp_on);
        assert_eq!(dnp_put.len(), 1);
        assert_eq!(dnp_put[0].get("unit").unwrap().arg(0), "2");
        assert_eq!(dnp_put[0].get("dnp").unwrap().arg(0), "yes");
        let mut items_both_dnp = items.clone();
        items_both_dnp[1] = dnp_put[0].clone();
        let (dnp_off, dnp_put2) = plan_toggle_symbol_attr(None, &items_both_dnp, &[0], SymbolAttr::Dnp, None, None).unwrap();
        assert!(!dnp_off);
        assert_eq!(dnp_put2.len(), 2);
        assert_eq!(dnp_put2[0].get("dnp").unwrap().arg(0), "no");
        assert_eq!(dnp_put2[1].get("dnp").unwrap().arg(0), "no");

        let (bom_ex, bom_put) = plan_toggle_symbol_attr(None, &items, &[0], SymbolAttr::ExcludeFromBom, None, None).unwrap();
        assert!(bom_ex);
        assert_eq!(bom_put.len(), 2);
        assert_eq!(bom_put[0].get("in_bom").unwrap().arg(0), "no");
        assert_eq!(bom_put[1].get("in_bom").unwrap().arg(0), "no");

        let (pos_ex, pos_put) = plan_toggle_symbol_attr(None, &items, &[0], SymbolAttr::ExcludeFromPosFiles, None, None).unwrap();
        assert!(pos_ex);
        assert_eq!(pos_put.len(), 2);
        assert_eq!(pos_put[0].get("in_pos_files").unwrap().arg(0), "no");

        // Unannotated `U?` does NOT sync to another `U?`.
        let (uq_sim, uq_put) = plan_toggle_symbol_attr(None, &items, &[3], SymbolAttr::ExcludeFromSim, None, None).unwrap();
        assert!(uq_sim);
        assert_eq!(uq_put.len(), 1);
        assert_eq!(uq_put[0].get("exclude_from_sim").unwrap().arg(0), "yes");

        // `ExcludeFromPosFiles` rejects sheet and rule_area, while `Dnp` accepts both.
        assert!(plan_toggle_symbol_attr(None, &items, &[5, 6], SymbolAttr::ExcludeFromPosFiles, None, None).is_err());
        let (sa_dnp, sa_put) = plan_toggle_symbol_attr(None, &items, &[5, 6], SymbolAttr::Dnp, None, None).unwrap();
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
        let (_, put_diff) = plan_toggle_symbol_attr(None, &[sh_a, sh_b], &[0], SymbolAttr::Dnp, Some("/r/c"), None).unwrap();
        assert_eq!(put_diff.len(), 1);

        // (2) Different base refs U1A/U9B, same instance ref U2A/U2B -> toggling U2A syncs U2B.
        let sh_c = parse(r#"(symbol (lib_id "Amp:LM358") (unit 1) (dnp no) (property "Reference" "U1") (instances (project "p" (path "/r/c" (reference "U2") (unit 1)))))"#).unwrap();
        let sh_d = parse(r#"(symbol (lib_id "Amp:LM358") (unit 2) (dnp no) (property "Reference" "U9") (instances (project "p" (path "/r/c" (reference "U2") (unit 2)))))"#).unwrap();
        let (_, put_same) = plan_toggle_symbol_attr(None, &[sh_c, sh_d], &[0], SymbolAttr::Dnp, Some("/r/c"), None).unwrap();
        assert_eq!(put_same.len(), 2);

        // Explicit missing sheet path `/B` when only `/A` exists: reads base ref/unit (`U1`, 1)
        // and refuses variant writes before commit rather than mutating `/A` or base!
        let only_a = parse(r#"(symbol (lib_id "Amp:LM358") (unit 1) (dnp no) (property "Reference" "U1") (instances (project "p" (path "/A" (reference "U9") (unit 2)))))"#).unwrap();
        assert_eq!(symbol_ref_for_path(&only_a, Some("/B")), "U1");
        assert_eq!(symbol_unit_for_path(&only_a, Some("/B")), 1);
        assert!(plan_toggle_symbol_attr(None, &[only_a], &[0], SymbolAttr::Dnp, Some("/B"), Some("V")).is_err());

        // Symbol with no `(instances ...)` at all also refuses variant writes rather than mutating base.
        let no_inst = parse(r#"(symbol (lib_id "Amp:LM358") (unit 1) (dnp no) (property "Reference" "U1"))"#).unwrap();
        assert!(plan_toggle_symbol_attr(None, &[no_inst], &[0], SymbolAttr::Dnp, Some("/B"), Some("V")).is_err());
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
}
