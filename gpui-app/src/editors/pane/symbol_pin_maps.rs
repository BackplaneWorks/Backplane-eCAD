//! Symbol Editor Pin Maps dialog (`eeschema.InteractiveEdit.editSymbolPinMaps`,
//! `symbol_editor_edit_tool.cpp:1066-1095`, `panel_symbol_pin_map.cpp`,
//! `sch_io_kicad_sexpr_lib_cache.cpp:664-712`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::*;
use super::super::symbol_checker::expand_stacked_pin_numbers;
use crate::editors::library::flatten_symbol::flatten_library_symbol;
use crate::editors::sexpr::{self, Sexpr, list, quote};

pub(super) const NEW_PIN_MAP_OPTION: &str = "(New pin map)";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PinMap {
    pub name: String,
    pub entries: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AssociatedFootprint {
    pub footprint: String,
    pub map: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct SymbolPinMapsForm {
    pub symbol_name: String,
    pub pin_numbers: Vec<String>,
    pub maps: Vec<PinMap>,
    pub associations: Vec<AssociatedFootprint>,
    pub captured_origin: PathBuf,
    pub captured_mark: (u64, u64),
    pub captured_cell: usize,
    pub source_cell: Option<Sexpr>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PinMapEdit {
    /// `Some(old_name)` when editing an existing map; `None` when creating a new map.
    pub selected_existing: Option<String>,
    pub map_name: String,
    pub footprint: String,
    pub remove: bool,
    pub pin_pads: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct SymbolPinMapsPlan {
    pub updated_symbol: Sexpr,
    pub summary: String,
    pub changed: bool,
}

/// Collect unique logical pin numbers in order across all sub-symbols of `sym`,
/// expanding stacked pin numbers (`[1-3]`, `[A1,A2]`) matching `LIB_SYMBOL::GetLogicalPins(0, 0)`.
pub(super) fn collect_logical_pin_numbers(sym: &Sexpr) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for sub in sym.all("symbol") {
        for pin in sub.all("pin") {
            let num = pin.get("number").map(|n| n.arg(0)).unwrap_or_default();
            if num.is_empty() {
                continue;
            }
            for n in expand_stacked_pin_numbers(&num) {
                if !n.is_empty() && seen.insert(n.clone()) {
                    out.push(n);
                }
            }
        }
    }
    out
}

/// Parse a symbol's own `(pin_maps ...)` and `(associated_footprints ...)` alongside its
/// effective logical pin numbers (from `pins_source`, which is the flattened symbol for derived
/// symbols so inherited pins appear).
pub(super) fn parse_symbol_pin_maps(cell: &Sexpr, pins_source: &Sexpr) -> SymbolPinMapsForm {
    let symbol_name = cell.arg(0);
    let pin_numbers = collect_logical_pin_numbers(pins_source);

    // Parse own `(pin_maps (pin_map "<name>" (entry "<pin>" "<pad>") ...) ...)` with last-wins
    // deduplication matching `PIN_MAP_SET::AddOrReplace` and `PIN_MAP::SetEntry`.
    let mut maps: Vec<PinMap> = Vec::new();
    if let Some(pm_node) = cell.get("pin_maps") {
        for pm in pm_node.all("pin_map") {
            let name = pm.arg(0);
            if name.is_empty() {
                continue;
            }
            let mut entries: Vec<(String, String)> = Vec::new();
            for entry in pm.all("entry") {
                let pin_num = entry.arg(0);
                let pad_num = entry.arg(1);
                if pin_num.is_empty() {
                    continue;
                }
                if let Some(existing) = entries.iter_mut().find(|(p, _)| p == &pin_num) {
                    existing.1 = pad_num;
                } else {
                    entries.push((pin_num, pad_num));
                }
            }
            if let Some(existing) = maps.iter_mut().find(|m| m.name == name) {
                existing.entries = entries;
            } else {
                maps.push(PinMap { name, entries });
            }
        }
    }

    // Parse own `(associated_footprints (footprint "<lib_id>" [(map "<name>")]) ...)`.
    let mut associations: Vec<AssociatedFootprint> = Vec::new();
    if let Some(af_node) = cell.get("associated_footprints") {
        for fp in af_node.all("footprint") {
            let footprint = fp.arg(0);
            if footprint.is_empty() {
                continue;
            }
            let map = fp
                .get("map")
                .map(|m| m.arg(0))
                .filter(|s| !s.is_empty());
            associations.push(AssociatedFootprint { footprint, map });
        }
    }

    SymbolPinMapsForm {
        symbol_name,
        pin_numbers,
        maps,
        associations,
        captured_origin: PathBuf::new(),
        captured_mark: (0, 0),
        captured_cell: 0,
        source_cell: Some(cell.clone()),
    }
}

/// Generate a unique default pin map name (`map1`, `map2`, ...) matching
/// `PANEL_SYMBOL_PIN_MAP::makeUniqueMapName` (`panel_symbol_pin_map.cpp:640-650`).
pub(super) fn make_unique_map_name(maps: &[PinMap]) -> String {
    let mut suffix = 1usize;
    loop {
        let candidate = format!("map{suffix}");
        if !maps.iter().any(|m| m.name == candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

/// Validate a footprint LIB_ID (`<library>:<footprint>`) or empty string to clear association.
pub(super) fn validate_footprint_lib_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("Footprint identifier cannot contain control characters.".into());
    }
    let Some((lib, fp)) = trimmed.split_once(':') else {
        return Err("Footprint identifier must be in 'Library:Footprint' form.".into());
    };
    let lib = lib.trim();
    let fp = fp.trim();
    if lib.is_empty() || fp.is_empty() || fp.contains(':') || lib.contains('/') || lib.contains('\\') {
        return Err("Invalid footprint identifier (expected 'Library:Footprint').".into());
    }
    Ok(format!("{lib}:{fp}"))
}

fn build_associated_footprints_sexpr(associations: &[AssociatedFootprint]) -> Option<Sexpr> {
    if associations.is_empty() {
        return None;
    }
    let mut children = Vec::with_capacity(associations.len());
    for assoc in associations {
        let mut items = vec![quote(&assoc.footprint)];
        if let Some(map_name) = &assoc.map
            && !map_name.is_empty()
        {
            items.push(list("map", [quote(map_name)]));
        }
        children.push(list("footprint", items));
    }
    Some(list("associated_footprints", children))
}

fn build_pin_maps_sexpr(maps: &[PinMap]) -> Option<Sexpr> {
    if maps.is_empty() {
        return None;
    }
    let mut children = Vec::with_capacity(maps.len());
    for map in maps {
        let mut items = Vec::with_capacity(1 + map.entries.len());
        items.push(quote(&map.name));
        for (pin, pad) in &map.entries {
            items.push(list("entry", [quote(pin), quote(pad)]));
        }
        children.push(list("pin_map", items));
    }
    Some(list("pin_maps", children))
}

/// Rebuild `cell` with the updated `(associated_footprints ...)` and `(pin_maps ...)` blocks
/// placed right after the last `(property ...)` (before sub-`(symbol ...)`, `(embedded_fonts ...)`,
/// or `(embedded_files ...)`), matching `sch_io_kicad_sexpr_lib_cache.cpp:540-544, 612-620`.
fn rewrite_symbol_pin_map_blocks(
    cell: &Sexpr,
    associations: &[AssociatedFootprint],
    maps: &[PinMap],
) -> Sexpr {
    let mut items: Vec<Sexpr> = cell
        .items()
        .iter()
        .enumerate()
        .filter(|(idx, child)| {
            *idx == 0 || !matches!(child.key(), "associated_footprints" | "pin_maps")
        })
        .map(|(_, child)| child.clone())
        .collect();

    let insert_pos = items
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, c)| matches!(c.key(), "symbol" | "embedded_fonts" | "embedded_files"))
        .map_or(items.len(), |(i, _)| i);

    let mut to_insert = Vec::new();
    if let Some(af) = build_associated_footprints_sexpr(associations) {
        to_insert.push(af);
    }
    if let Some(pm) = build_pin_maps_sexpr(maps) {
        to_insert.push(pm);
    }

    for (offset, node) in to_insert.into_iter().enumerate() {
        items.insert(insert_pos + offset, node);
    }

    Sexpr::List(items)
}

/// Plan a single pin-map add/edit/rename/remove operation against `cell` and `state`.
pub(super) fn plan_symbol_pin_maps_edit(
    cell: &Sexpr,
    state: &SymbolPinMapsForm,
    edit: &PinMapEdit,
) -> Result<SymbolPinMapsPlan, String> {
    let mut maps = state.maps.clone();
    let mut associations = state.associations.clone();

    let summary = if edit.remove {
        let Some(old_name) = edit.selected_existing.as_deref() else {
            return Err("Select an existing pin map to remove.".into());
        };
        let before = maps.len();
        maps.retain(|m| m.name != old_name);
        if maps.len() == before {
            return Err(format!("Pin map '{old_name}' no longer exists."));
        }
        associations.retain(|a| a.map.as_deref() != Some(old_name));
        format!("Removed pin map '{old_name}'")
    } else {
        let new_name = edit.map_name.trim();
        if new_name.is_empty() {
            return Err("Map name cannot be empty.".into());
        }
        if new_name.chars().any(char::is_control) {
            return Err("Map name cannot contain control characters.".into());
        }
        let fp = validate_footprint_lib_id(&edit.footprint)?;

        // Check duplicate map name against every other map.
        let old_name_opt = edit.selected_existing.as_deref();
        if maps
            .iter()
            .any(|m| m.name == new_name && Some(m.name.as_str()) != old_name_opt)
        {
            return Err(format!("A pin map named '{new_name}' already exists."));
        }

        // Determine the displayed (first) footprint association for an existing map so we only
        // modify associations when the user actually changed the Footprint field.
        let initial_fp = old_name_opt
            .and_then(|old_name| {
                associations
                    .iter()
                    .find(|a| a.map.as_deref() == Some(old_name))
                    .map(|a| a.footprint.clone())
            })
            .unwrap_or_default();
        let fp_changed = old_name_opt.is_none() || fp != initial_fp;

        // Check duplicate footprint assignment against any existing entry (mapped or unmapped).
        if !fp.is_empty() && fp_changed {
            for assoc in &associations {
                if assoc.footprint == fp {
                    return match &assoc.map {
                        Some(other) if Some(other.as_str()) == old_name_opt => Err(format!(
                            "Footprint '{fp}' is already associated with pin map '{other}'."
                        )),
                        Some(other) => Err(format!(
                            "Footprint '{fp}' is already assigned to pin map '{other}'."
                        )),
                        None => Err(format!(
                            "Footprint '{fp}' is already listed in associated footprints."
                        )),
                    };
                }
            }
        }

        // Validate pad strings and build the map of grid-edited pins.
        let mut grid_entries: Vec<(String, Option<String>)> =
            Vec::with_capacity(edit.pin_pads.len());
        let mut grid_map: HashMap<&str, Option<&str>> = HashMap::new();
        for (pin, raw_pad) in &edit.pin_pads {
            let pad = raw_pad.trim();
            if pad.chars().any(char::is_control) {
                return Err(format!("Pad for pin '{pin}' cannot contain control characters."));
            }
            let val = (!pad.is_empty() && pad != pin).then_some(pad);
            grid_map.insert(pin.as_str(), val);
            grid_entries.push((pin.clone(), val.map(str::to_owned)));
        }

        let summary = if let Some(old_name) = old_name_opt {
            let Some(slot) = maps.iter_mut().find(|m| m.name == old_name) else {
                return Err(format!("Pin map '{old_name}' no longer exists."));
            };
            // Preserve entries for pins absent from the grid in their original relative order
            // so an untouched OK gives `changed == false` and unused entries are not silently lost.
            let mut merged: Vec<(String, String)> = Vec::new();
            let mut emitted: HashSet<String> = HashSet::new();
            for (pin, old_pad) in &slot.entries {
                if let Some(edited) = grid_map.get(pin.as_str()) {
                    emitted.insert(pin.clone());
                    if let Some(new_pad) = edited {
                        merged.push((pin.clone(), (*new_pad).to_owned()));
                    }
                } else {
                    merged.push((pin.clone(), old_pad.clone()));
                }
            }
            for (pin, maybe_pad) in grid_entries {
                if emitted.insert(pin.clone())
                    && let Some(pad) = maybe_pad
                {
                    merged.push((pin, pad));
                }
            }
            slot.name = new_name.to_owned();
            slot.entries = merged;

            // Cascade rename to every association referencing `old_name`
            // (`panel_symbol_pin_map.cpp:501-506`), preserving secondary associations.
            for assoc in &mut associations {
                if assoc.map.as_deref() == Some(old_name) {
                    assoc.map = Some(new_name.to_owned());
                }
            }
            if fp_changed {
                if let Some(pos) = associations
                    .iter()
                    .position(|a| a.map.as_deref() == Some(new_name) && a.footprint == initial_fp)
                {
                    if fp.is_empty() {
                        associations.remove(pos);
                    } else {
                        associations[pos].footprint = fp;
                    }
                } else if !fp.is_empty() {
                    associations.push(AssociatedFootprint {
                        footprint: fp,
                        map: Some(new_name.to_owned()),
                    });
                }
            }

            if old_name != new_name {
                format!("Renamed pin map '{old_name}' to '{new_name}'")
            } else {
                format!("Updated pin map '{new_name}'")
            }
        } else {
            let entries: Vec<(String, String)> = grid_entries
                .into_iter()
                .filter_map(|(pin, pad)| pad.map(|p| (pin, p)))
                .collect();
            maps.push(PinMap {
                name: new_name.to_owned(),
                entries,
            });
            if !fp.is_empty() {
                associations.push(AssociatedFootprint {
                    footprint: fp,
                    map: Some(new_name.to_owned()),
                });
            }
            format!("Added pin map '{new_name}'")
        };
        summary
    };

    let updated_symbol = rewrite_symbol_pin_map_blocks(cell, &associations, &maps);
    let changed = updated_symbol.compact() != cell.compact();
    Ok(SymbolPinMapsPlan {
        updated_symbol,
        summary,
        changed,
    })
}

/// Resolve the effective symbol for pin discovery: flattens derived symbols across the current
/// library and `.kicad_symdir` siblings (preferring live open buffers), propagating any flatten
/// error (missing parent, inheritance cycle) instead of silently dropping inherited pins.
fn resolve_pins_source(
    current_cells: &[Sexpr],
    current_idx: usize,
    origin_path: &Path,
    live_siblings: &HashMap<PathBuf, Vec<Sexpr>>,
) -> Result<Sexpr, String> {
    let cell = current_cells
        .get(current_idx)
        .ok_or_else(|| "There is no active symbol.".to_owned())?;
    let is_derived = cell
        .get("extends")
        .map(|e| e.arg(0))
        .is_some_and(|s| !s.is_empty());
    if !is_derived {
        return Ok(cell.clone());
    }

    let mut combined: Vec<Sexpr> = current_cells.to_vec();
    let mut seen_names: HashSet<String> = current_cells
        .iter()
        .filter(|c| c.key() == "symbol")
        .map(|c| c.arg(0))
        .collect();

    if let Some(dir) = origin_path.parent()
        && dir
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("kicad_symdir"))
    {
        let mut sibling_paths: Vec<PathBuf> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("kicad_sym"))
                    && p != origin_path
                {
                    sibling_paths.push(p);
                }
            }
        }
        sibling_paths.sort();
        for sib in sibling_paths {
            let sib_cells = if let Some(live) = live_siblings.get(&sib) {
                live.clone()
            } else if let Ok(canon) = std::fs::canonicalize(&sib)
                && let Some(live) = live_siblings.get(&canon)
            {
                live.clone()
            } else {
                let Ok(text) = std::fs::read_to_string(&sib) else {
                    continue;
                };
                let Ok(root) = sexpr::parse(&text) else {
                    continue;
                };
                root.items().iter().skip(1).cloned().collect()
            };
            for c in sib_cells {
                if c.key() == "symbol" && seen_names.insert(c.arg(0)) {
                    combined.push(c);
                }
            }
        }
    }

    flatten_library_symbol(&combined, current_idx)
}

impl Form {
    pub(super) fn lay_out_symbol_pin_maps(&mut self, data: SymbolPinMapsForm) {
        self.sym_pin_maps = data;
        let mut options: Vec<String> = self
            .sym_pin_maps
            .maps
            .iter()
            .map(|m| m.name.clone())
            .collect();
        options.push(NEW_PIN_MAP_OPTION.to_owned());
        let first = options[0].clone();
        let rest = options.into_iter().skip(1);
        self.one("Map", &first, rest);
        self.text("Map name", "");
        self.text("Footprint", "");
        self.tick("Remove map", false);
        self.head("Pin mapping (blank or same as pin = identity)");
        let pins = self.sym_pin_maps.pin_numbers.clone();
        for pin in pins {
            self.text(&format!("Pin {pin}"), pin);
        }
        self.sync_symbol_pin_maps_selection();
        self.active = 0;
    }

    pub(super) fn selected_pin_map_index(&self) -> usize {
        self.fields
            .first()
            .and_then(|f| match &f.value {
                Value::One(_, at) => Some(*at),
                _ => None,
            })
            .unwrap_or(0)
    }

    pub(super) fn sync_symbol_pin_maps_selection(&mut self) {
        let idx = self.selected_pin_map_index();
        let existing = self.sym_pin_maps.maps.get(idx).cloned();
        let (name_val, fp_val) = if let Some(map) = &existing {
            let fp = self
                .sym_pin_maps
                .associations
                .iter()
                .find(|a| a.map.as_deref() == Some(map.name.as_str()))
                .map(|a| a.footprint.clone())
                .unwrap_or_default();
            (map.name.clone(), fp)
        } else {
            (make_unique_map_name(&self.sym_pin_maps.maps), String::new())
        };

        if let Some(f) = self.fields.get_mut(1)
            && let Value::Text(tb) = &mut f.value
        {
            *tb = TextBox::line(name_val);
        }
        if let Some(f) = self.fields.get_mut(2)
            && let Value::Text(tb) = &mut f.value
        {
            *tb = TextBox::line(fp_val);
        }
        if let Some(f) = self.fields.get_mut(3)
            && let Value::Tick(on) = &mut f.value
        {
            *on = false;
        }

        let pins = self.sym_pin_maps.pin_numbers.clone();
        for (offset, pin) in pins.iter().enumerate() {
            let pad = existing
                .as_ref()
                .and_then(|m| m.entries.iter().find(|(p, _)| p == pin))
                .map(|(_, pad)| pad.clone())
                .unwrap_or_else(|| pin.clone());
            if let Some(f) = self.fields.get_mut(5 + offset)
                && let Value::Text(tb) = &mut f.value
            {
                *tb = TextBox::line(pad);
            }
        }
    }

    pub(super) fn symbol_pin_maps_shows(&self, i: usize) -> bool {
        let is_existing = self.selected_pin_map_index() < self.sym_pin_maps.maps.len();
        let removing = is_existing && self.is("Remove map");
        match i {
            0 => true,
            3 => is_existing,
            1 | 2 => !removing,
            _ => !removing,
        }
    }

    pub(super) fn symbol_pin_maps_edit(&self) -> PinMapEdit {
        let idx = self.selected_pin_map_index();
        let selected_existing = self.sym_pin_maps.maps.get(idx).map(|m| m.name.clone());
        let remove = selected_existing.is_some() && self.is("Remove map");
        let map_name = self
            .fields
            .get(1)
            .and_then(|f| match &f.value {
                Value::Text(tb) => Some(tb.text.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let footprint = self
            .fields
            .get(2)
            .and_then(|f| match &f.value {
                Value::Text(tb) => Some(tb.text.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let mut pin_pads = Vec::with_capacity(self.sym_pin_maps.pin_numbers.len());
        for (offset, pin) in self.sym_pin_maps.pin_numbers.iter().enumerate() {
            let pad = self
                .fields
                .get(5 + offset)
                .and_then(|f| match &f.value {
                    Value::Text(tb) => Some(tb.text.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            pin_pads.push((pin.clone(), pad));
        }
        PinMapEdit {
            selected_existing,
            map_name,
            footprint,
            remove,
            pin_pads,
        }
    }

    pub(super) fn symbol_pin_maps_said(&self) -> Result<String, String> {
        let Some(cell) = self.sym_pin_maps.source_cell.as_ref() else {
            return Err("No active symbol loaded.".into());
        };
        let edit = self.symbol_pin_maps_edit();
        let plan = plan_symbol_pin_maps_edit(cell, &self.sym_pin_maps, &edit)?;
        if !plan.changed {
            return Err("No pin map changes".into());
        }
        Ok(format!(
            "{} on '{}' ({} pin{})",
            plan.summary,
            self.sym_pin_maps.symbol_name,
            self.sym_pin_maps.pin_numbers.len(),
            if self.sym_pin_maps.pin_numbers.len() == 1 { "" } else { "s" }
        ))
    }
}

impl KicadBloodPane {
    fn collect_live_pin_map_siblings(
        &self,
        current_lib: &gpui::Entity<crate::editors::library::LibraryEditor>,
        cx: &gpui::App,
    ) -> HashMap<PathBuf, Vec<Sexpr>> {
        let mut map = HashMap::new();
        for l in self.open_libraries() {
            if l == current_lib {
                continue;
            }
            let doc = &l.read(cx).doc;
            let cells = doc.cells().to_vec();
            map.insert(doc.path.clone(), cells.clone());
            map.insert(doc.origin_path().to_path_buf(), cells.clone());
            if let Ok(c) = std::fs::canonicalize(doc.origin_path()) {
                map.insert(c, cells);
            }
        }
        for peer in self.other_panes() {
            let p = peer.read(cx);
            for l in p.open_libraries() {
                if l == current_lib {
                    continue;
                }
                let doc = &l.read(cx).doc;
                let cells = doc.cells().to_vec();
                map.entry(doc.path.clone()).or_insert_with(|| cells.clone());
                map.entry(doc.origin_path().to_path_buf())
                    .or_insert_with(|| cells.clone());
                if let Ok(c) = std::fs::canonicalize(doc.origin_path()) {
                    map.entry(c).or_insert(cells);
                }
            }
        }
        map
    }

    pub(in super::super) fn open_symbol_pin_maps(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.mode() != EditorMode::Symbol {
            return Err("Edit Symbol Pin Maps is only available in the Symbol Editor.".into());
        }
        let lib = self
            .libraries
            .get(&EditorMode::Symbol)
            .ok_or("No symbol library is open.")?
            .clone();
        if lib.read(cx).busy() {
            return Err("Finish or cancel the active edit in the Symbol Editor first.".into());
        }
        lib.update(cx, |editor, cx| editor.commit_typed(cx))?;

        let (captured_origin, captured_mark, captured_cell, cell, cells) = {
            let ed = lib.read(cx);
            let idx = ed.active_cell_index();
            let cell = ed
                .doc
                .cell(idx)
                .filter(|c| c.key() == "symbol")
                .ok_or("There is no active symbol.")?;
            (
                ed.doc.origin_path().to_path_buf(),
                ed.doc.mark(),
                idx,
                cell.clone(),
                ed.doc.cells().to_vec(),
            )
        };

        let siblings = self.collect_live_pin_map_siblings(&lib, cx);
        let pins_source = resolve_pins_source(&cells, captured_cell, &captured_origin, &siblings)?;
        let mut data = parse_symbol_pin_maps(&cell, &pins_source);
        data.captured_origin = captured_origin.clone();
        data.captured_mark = captured_mark;
        data.captured_cell = captured_cell;

        let mut form = Form::new(Kind::EditSymbolPinMaps, captured_origin, 0);
        form.lay_out_symbol_pin_maps(data);
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_symbol_pin_maps(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let data = form.sym_pin_maps.clone();
        let edit = form.symbol_pin_maps_edit();

        let lib = self
            .libraries
            .get(&EditorMode::Symbol)
            .ok_or("No symbol library is open.")?
            .clone();

        {
            let ed = lib.read(cx);
            if ed.busy() {
                return Err("Finish or cancel the active edit in the Symbol Editor first.".into());
            }
            if ed.doc.origin_path() != data.captured_origin
                || ed.doc.mark() != data.captured_mark
                || ed.active_cell_index() != data.captured_cell
            {
                return Err(
                    "The active symbol changed while Edit Symbol Pin Maps was open. Close and reopen it."
                        .into(),
                );
            }
        }

        let Some(cell) = data.source_cell.as_ref() else {
            return Err("No active symbol loaded.".into());
        };
        // Sibling libraries in a `.kicad_symdir` can change without bumping the child's mark.
        if cell
            .get("extends")
            .map(|e| e.arg(0))
            .is_some_and(|s| !s.is_empty())
        {
            let siblings = self.collect_live_pin_map_siblings(&lib, cx);
            let current_cells = lib.read(cx).doc.cells().to_vec();
            let current_pins_source = resolve_pins_source(
                &current_cells,
                data.captured_cell,
                &data.captured_origin,
                &siblings,
            )?;
            if collect_logical_pin_numbers(&current_pins_source) != data.pin_numbers {
                return Err(
                    "The parent symbol's pins changed while Edit Symbol Pin Maps was open. Close and reopen it."
                        .into(),
                );
            }
        }
        let plan = plan_symbol_pin_maps_edit(cell, &data, &edit)?;
        if !plan.changed {
            self.message = Some(format!(
                "No pin map changes for '{}'.",
                data.symbol_name
            ));
            return Ok(());
        }

        let summary = plan.summary.clone();
        lib.update(cx, |editor, cx| {
            editor.save_symbol_in_place(plan.updated_symbol, false, cx)
        })?;
        self.message = Some(format!("{} on '{}'.", summary, data.symbol_name));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn parse_sym(src: &str) -> Sexpr {
        sexpr::parse(src).expect("valid symbol sexpr")
    }

    #[test]
    fn parse_add_rename_and_remove_symbol_pin_maps() {
        let sym = parse_sym(
            r#"(symbol "U_Test"
                (property "Reference" "U" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (property "Value" "U_Test" (at 0 -2 0) (effects (font (size 1.27 1.27))))
                (associated_footprints
                    (footprint "Pkg:SOIC-8" (map "STD-8"))
                    (footprint "Pkg:DIP-8"))
                (pin_maps
                    (pin_map "STD-8" (entry "1" "1") (entry "2" "4") (entry "3" "[3,9]")))
                (symbol "U_Test_1_1"
                    (pin passive line (at -5 0 0) (length 2.54) (name "A") (number "1"))
                    (pin passive line (at -5 -2.54 0) (length 2.54) (name "B") (number "2"))
                    (pin passive line (at 5 0 180) (length 2.54) (name "C") (number "3")))
                (embedded_fonts no))"#,
        );

        let state = parse_symbol_pin_maps(&sym, &sym);
        assert_eq!(state.symbol_name, "U_Test");
        assert_eq!(state.pin_numbers, vec!["1", "2", "3"]);
        assert_eq!(state.maps.len(), 1);
        assert_eq!(state.maps[0].name, "STD-8");
        assert_eq!(state.associations.len(), 2);
        assert_eq!(make_unique_map_name(&state.maps), "map1");

        // 1. Add a new pin map "QFN-16" with identity pin 1 omitted and pad list on pin 3.
        let added = plan_symbol_pin_maps_edit(
            &sym,
            &state,
            &PinMapEdit {
                selected_existing: None,
                map_name: "QFN-16".into(),
                footprint: "Pkg:QFN-16".into(),
                remove: false,
                pin_pads: vec![
                    ("1".into(), "1".into()),
                    ("2".into(), "5".into()),
                    ("3".into(), "[7,17]".into()),
                ],
            },
        )
        .unwrap();
        assert!(added.changed);
        // Must sit after properties and before sub-symbol / embedded_fonts.
        let keys: Vec<&str> = added.updated_symbol.items().iter().skip(1).map(|c| c.key()).collect();
        let last_prop = keys.iter().rposition(|&k| k == "property").unwrap();
        let af_pos = keys.iter().position(|&k| k == "associated_footprints").unwrap();
        let pm_pos = keys.iter().position(|&k| k == "pin_maps").unwrap();
        let sub_pos = keys.iter().position(|&k| k == "symbol").unwrap();
        assert!(last_prop < af_pos && af_pos < pm_pos && pm_pos < sub_pos);

        let state2 = parse_symbol_pin_maps(&added.updated_symbol, &added.updated_symbol);
        assert_eq!(state2.maps.len(), 2);
        assert_eq!(state2.maps[1].name, "QFN-16");
        // Pin "1" -> "1" was identity and omitted.
        assert_eq!(
            state2.maps[1].entries,
            vec![("2".into(), "5".into()), ("3".into(), "[7,17]".into())]
        );
        // Unmapped DIP-8 association preserved alongside STD-8 and QFN-16.
        assert_eq!(state2.associations.len(), 3);
        assert!(state2.associations.iter().any(|a| a.footprint == "Pkg:DIP-8" && a.map.is_none()));
        assert!(state2
            .associations
            .iter()
            .any(|a| a.footprint == "Pkg:QFN-16" && a.map.as_deref() == Some("QFN-16")));

        // 2. Rename STD-8 -> SOIC-8 cascades to associated_footprints.
        let renamed = plan_symbol_pin_maps_edit(
            &added.updated_symbol,
            &state2,
            &PinMapEdit {
                selected_existing: Some("STD-8".into()),
                map_name: "SOIC-8".into(),
                footprint: "Pkg:SOIC-8".into(),
                remove: false,
                pin_pads: vec![
                    ("1".into(), "".into()),
                    ("2".into(), "4".into()),
                    ("3".into(), "[3,9]".into()),
                ],
            },
        )
        .unwrap();
        let state3 = parse_symbol_pin_maps(&renamed.updated_symbol, &renamed.updated_symbol);
        assert!(state3.maps.iter().any(|m| m.name == "SOIC-8"));
        assert!(!state3.maps.iter().any(|m| m.name == "STD-8"));
        assert!(state3
            .associations
            .iter()
            .any(|a| a.footprint == "Pkg:SOIC-8" && a.map.as_deref() == Some("SOIC-8")));

        // 3. Duplicate footprint across different maps is refused; unmapped duplicate is refused.
        assert!(plan_symbol_pin_maps_edit(
            &renamed.updated_symbol,
            &state3,
            &PinMapEdit {
                selected_existing: Some("SOIC-8".into()),
                map_name: "SOIC-8".into(),
                footprint: "Pkg:QFN-16".into(),
                remove: false,
                pin_pads: vec![],
            },
        )
        .is_err());
        assert!(plan_symbol_pin_maps_edit(
            &renamed.updated_symbol,
            &state3,
            &PinMapEdit {
                selected_existing: Some("SOIC-8".into()),
                map_name: "SOIC-8".into(),
                footprint: "Pkg:DIP-8".into(),
                remove: false,
                pin_pads: vec![],
            },
        )
        .is_err());

        // 4. Duplicate map name and invalid footprint lib_id are refused.
        assert!(plan_symbol_pin_maps_edit(
            &renamed.updated_symbol,
            &state3,
            &PinMapEdit {
                selected_existing: Some("SOIC-8".into()),
                map_name: "QFN-16".into(),
                footprint: String::new(),
                remove: false,
                pin_pads: vec![],
            },
        )
        .is_err());
        assert!(validate_footprint_lib_id("NoColon").is_err());
        assert!(validate_footprint_lib_id("Lib:").is_err());
        assert!(validate_footprint_lib_id(":Fp").is_err());
        assert!(validate_footprint_lib_id("Lib:Fp:Extra").is_err());
        assert_eq!(validate_footprint_lib_id("  Lib:Fp  ").unwrap(), "Lib:Fp");

        // 5. Removing SOIC-8 removes its map and its footprint association, keeping QFN-16 & DIP-8.
        let removed = plan_symbol_pin_maps_edit(
            &renamed.updated_symbol,
            &state3,
            &PinMapEdit {
                selected_existing: Some("SOIC-8".into()),
                map_name: String::new(),
                footprint: String::new(),
                remove: true,
                pin_pads: vec![],
            },
        )
        .unwrap();
        let state4 = parse_symbol_pin_maps(&removed.updated_symbol, &removed.updated_symbol);
        assert_eq!(state4.maps.len(), 1);
        assert_eq!(state4.maps[0].name, "QFN-16");
        assert!(!state4.associations.iter().any(|a| a.footprint == "Pkg:SOIC-8"));
        assert!(state4.associations.iter().any(|a| a.footprint == "Pkg:DIP-8" && a.map.is_none()));
    }

    #[test]
    fn derived_symbol_resolves_parent_pins_without_copying_parent_maps() {
        let parent = parse_sym(
            r#"(symbol "BaseOpAmp"
                (property "Reference" "U" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (pin_maps (pin_map "PARENT_MAP" (entry "1" "2")))
                (symbol "BaseOpAmp_1_1"
                    (pin input line (at -5 2.54 0) (length 2.54) (name "+") (number "3"))
                    (pin input line (at -5 -2.54 0) (length 2.54) (name "-") (number "2"))
                    (pin output line (at 5 0 180) (length 2.54) (name "OUT") (number "1"))))"#,
        );
        let child = parse_sym(
            r#"(symbol "FastOpAmp"
                (extends "BaseOpAmp")
                (property "Reference" "U" (at 0 0 0) (effects (font (size 1.27 1.27)))))"#,
        );
        let cells = vec![parent, child.clone()];
        let pins_source = resolve_pins_source(&cells, 1, Path::new("lib.kicad_sym"), &HashMap::new())
            .expect("derived symbol flattens cleanly");
        let state = parse_symbol_pin_maps(&child, &pins_source);
        // Inherits logical pins 3, 2, 1 from BaseOpAmp, but owns zero pin_maps initially.
        assert_eq!(state.pin_numbers, vec!["3", "2", "1"]);
        assert!(state.maps.is_empty());
        assert!(state.associations.is_empty());

        // Missing parent and self-cycle propagate flatten errors instead of opening with zero pins.
        let orphan = parse_sym(
            r#"(symbol "Orphan"
                (extends "MissingParent")
                (pin_maps (pin_map "M" (entry "1" "A"))))"#,
        );
        assert!(resolve_pins_source(&[orphan], 0, Path::new("lib.kicad_sym"), &HashMap::new()).is_err());

        let cyclic = parse_sym(
            r#"(symbol "SelfCycle"
                (extends "SelfCycle")
                (pin_maps (pin_map "M" (entry "1" "A"))))"#,
        );
        assert!(resolve_pins_source(&[cyclic], 0, Path::new("lib.kicad_sym"), &HashMap::new()).is_err());
    }

    #[test]
    fn stacked_pins_multi_footprint_associations_and_unmapped_create_guard() {
        let sym = parse_sym(
            r#"(symbol "X"
                (property "Reference" "U" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (associated_footprints
                    (footprint "L:A" (map "M"))
                    (footprint "L:B" (map "M"))
                    (footprint "L:C"))
                (pin_maps
                    (pin_map "M" (entry "1" "A") (entry "2" "B") (entry "4" "9")))
                (symbol "X_1_1"
                    (pin passive line (at -5 0 0) (length 2.54) (name "P") (number "[1-3]"))
                    (pin passive line (at 5 0 180) (length 2.54) (name "Q") (number "4"))))"#,
        );

        let state = parse_symbol_pin_maps(&sym, &sym);
        // Stacked pin "[1-3]" expands to 1, 2, 3 alongside 4.
        assert_eq!(state.pin_numbers, vec!["1", "2", "3", "4"]);

        // 1. No-edit submit on a multi-footprint map gives changed == false and keeps L:A + L:B.
        let noop = plan_symbol_pin_maps_edit(
            &sym,
            &state,
            &PinMapEdit {
                selected_existing: Some("M".into()),
                map_name: "M".into(),
                footprint: "L:A".into(),
                remove: false,
                pin_pads: vec![
                    ("1".into(), "A".into()),
                    ("2".into(), "B".into()),
                    ("3".into(), "3".into()),
                    ("4".into(), "9".into()),
                ],
            },
        )
        .unwrap();
        assert!(!noop.changed);

        // 2. Rename M -> N with displayed L:A preserves entries 1->A, 2->B, 4->10 AND both L:A and L:B.
        let renamed = plan_symbol_pin_maps_edit(
            &sym,
            &state,
            &PinMapEdit {
                selected_existing: Some("M".into()),
                map_name: "N".into(),
                footprint: "L:A".into(),
                remove: false,
                pin_pads: vec![
                    ("1".into(), "A".into()),
                    ("2".into(), "B".into()),
                    ("3".into(), "3".into()),
                    ("4".into(), "10".into()),
                ],
            },
        )
        .unwrap();
        assert!(renamed.changed);
        let state2 = parse_symbol_pin_maps(&renamed.updated_symbol, &renamed.updated_symbol);
        assert_eq!(state2.maps.len(), 1);
        assert_eq!(state2.maps[0].name, "N");
        assert_eq!(
            state2.maps[0].entries,
            vec![
                ("1".into(), "A".into()),
                ("2".into(), "B".into()),
                ("4".into(), "10".into()),
            ]
        );
        assert_eq!(
            state2.associations,
            vec![
                AssociatedFootprint { footprint: "L:A".into(), map: Some("N".into()) },
                AssociatedFootprint { footprint: "L:B".into(), map: Some("N".into()) },
                AssociatedFootprint { footprint: "L:C".into(), map: None },
            ]
        );

        // 3. Creating a new map with unmapped L:C is refused (no duplicate L:C written).
        assert!(plan_symbol_pin_maps_edit(
            &sym,
            &state,
            &PinMapEdit {
                selected_existing: None,
                map_name: "NewMap".into(),
                footprint: "L:C".into(),
                remove: false,
                pin_pads: vec![],
            },
        )
        .is_err());

        // 4. Entries for pins absent from the symbol are preserved in original position.
        let sparse = parse_sym(
            r#"(symbol "Sparse"
                (property "Reference" "U" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (pin_maps (pin_map "M" (entry "1" "A") (entry "2" "B")))
                (symbol "Sparse_1_1"
                    (pin passive line (at -5 0 0) (length 2.54) (name "P") (number "1"))))"#,
        );
        let sparse_state = parse_symbol_pin_maps(&sparse, &sparse);
        assert_eq!(sparse_state.pin_numbers, vec!["1"]);
        let sparse_noop = plan_symbol_pin_maps_edit(
            &sparse,
            &sparse_state,
            &PinMapEdit {
                selected_existing: Some("M".into()),
                map_name: "M".into(),
                footprint: String::new(),
                remove: false,
                pin_pads: vec![("1".into(), "A".into())],
            },
        )
        .unwrap();
        assert!(!sparse_noop.changed);

        let sparse_rename = plan_symbol_pin_maps_edit(
            &sparse,
            &sparse_state,
            &PinMapEdit {
                selected_existing: Some("M".into()),
                map_name: "N".into(),
                footprint: String::new(),
                remove: false,
                pin_pads: vec![("1".into(), "A".into())],
            },
        )
        .unwrap();
        assert!(sparse_rename.changed);
        let sparse_after =
            parse_symbol_pin_maps(&sparse_rename.updated_symbol, &sparse_rename.updated_symbol);
        assert_eq!(
            sparse_after.maps[0].entries,
            vec![("1".into(), "A".into()), ("2".into(), "B".into())]
        );
    }
}
