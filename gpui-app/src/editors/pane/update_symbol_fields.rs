//! KiCad's Update Symbol Fields for derived symbols in the Symbol Editor
//! (`eeschema.SymbolLibraryControl.updateSymbolFields`,
//! `symbol_editor_edit_tool.cpp:1479-1499`,
//! `dialog_update_symbol_fields.cpp`,
//! `lib_symbol.cpp:1916-2012`).
use super::*;
use crate::editors::library::flatten_symbol;
use crate::editors::sexpr::{self, Sexpr, list, quote};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The five mandatory symbol fields in KiCad's dialog order (`MANDATORY_FIELDS`,
/// `template_fieldnames.h:57`, `dialog_update_symbol_fields.cpp:41`).
const MANDATORY_FIELDS: [&str; 5] = [
    "Reference",
    "Value",
    "Footprint",
    "Datasheet",
    "Description",
];

/// Internal KiCad metadata properties that are not `SCH_FIELD` objects
/// (`sch_io_kicad_sexpr_parser.cpp:1529-1556`). Note: `ki_description` is a legacy
/// alias for the mandatory `Description` field (`:1536`), not metadata.
const META_PROPERTIES: [&str; 3] = ["ki_keywords", "ki_fp_filters", "ki_locked"];

const OPT_REMOVE_EXTRA: &str = "Remove fields if not in parent symbol";
const OPT_RESET_EMPTY: &str = "Reset fields if empty in parent symbol";
const OPT_RESET_TEXT: &str = "Update/reset field text";
const OPT_RESET_VISIBILITY: &str = "Update/reset field visibilities";
const OPT_RESET_EFFECTS: &str = "Update/reset field sizes and styles";
const OPT_RESET_POSITIONS: &str = "Update/reset field positions";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SyncFieldOptions {
    pub selected_fields: BTreeSet<String>,
    pub remove_extra_fields: bool,
    pub reset_empty_text: bool,
    pub reset_text: bool,
    pub reset_visibility: bool,
    pub reset_effects: bool,
    pub reset_positions: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct UpdateSymbolFieldsPlan {
    pub updated_symbol: Sexpr,
    pub updated_count: usize,
    pub added_count: usize,
    pub removed_count: usize,
}

impl UpdateSymbolFieldsPlan {
    pub(super) fn changed(&self) -> bool {
        self.updated_count > 0 || self.added_count > 0 || self.removed_count > 0
    }

    pub(super) fn summary(&self) -> String {
        if !self.changed() {
            return "No field changes.".into();
        }
        let mut parts = Vec::new();
        if self.updated_count > 0 {
            parts.push(format!("updates {}", counted(self.updated_count, "field")));
        }
        if self.added_count > 0 {
            parts.push(format!("adds {}", counted(self.added_count, "field")));
        }
        if self.removed_count > 0 {
            parts.push(format!("removes {}", counted(self.removed_count, "field")));
        }
        let joined = parts.join(", ");
        let mut chars = joined.chars();
        match chars.next() {
            Some(c) => format!("{}{}.", c.to_uppercase(), chars.as_str()),
            None => "No field changes.".into(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct UpdateSymbolFieldsForm {
    pub captured_origin: PathBuf,
    pub captured_mark: (u64, u64),
    pub captured_cell: usize,
    pub source_name: String,
    pub parent_name: String,
    pub field_names: Vec<String>,
    pub field_start_idx: usize,
    pub opt_start_idx: usize,
    pub child_cell: Option<Sexpr>,
    pub flattened_parent: Option<Sexpr>,
    pub parent_version: u32,
    pub child_version: u32,
}

fn canonical_mandatory(name: &str) -> Option<&'static str> {
    if name == "ki_description" {
        return Some("Description");
    }
    MANDATORY_FIELDS
        .iter()
        .copied()
        .find(|m| m.eq_ignore_ascii_case(name))
}

fn is_mandatory(name: &str) -> bool {
    canonical_mandatory(name).is_some()
}

fn is_meta_property(name: &str) -> bool {
    META_PROPERTIES.contains(&name)
}

fn same_field(a: &str, b: &str) -> bool {
    if let (Some(ca), Some(cb)) = (canonical_mandatory(a), canonical_mandatory(b)) {
        ca == cb
    } else {
        a == b
    }
}

/// Index of the property name: 1 if preceded by bare atom `private`, else 0.
/// A quoted `"private"` is a field name, not the visibility modifier.
fn prop_name_at(prop: &Sexpr) -> usize {
    usize::from(matches!(prop.items().get(1), Some(Sexpr::Atom(a)) if a == "private"))
}

fn prop_name(prop: &Sexpr) -> Option<String> {
    (prop.key() == "property").then(|| prop.arg(prop_name_at(prop)))
}

fn prop_value(prop: &Sexpr) -> String {
    prop.arg(prop_name_at(prop) + 1)
}

fn set_prop_value(prop: &mut Sexpr, value: &str) {
    let idx = prop_name_at(prop) + 2;
    let items = prop.items_mut();
    if idx < items.len() {
        items[idx] = quote(value);
    }
}

fn parse_version_in_cells(cells: &[Sexpr]) -> u32 {
    cells
        .iter()
        .find(|c| c.key() == "version")
        .and_then(|v| v.arg(0).parse::<u32>().ok())
        .unwrap_or(0)
}

fn is_hide_child(node: &Sexpr) -> bool {
    node.key() == "hide" || matches!(node, Sexpr::Atom(a) if a == "hide")
}

fn prop_hide_flag(node: &Sexpr) -> Option<bool> {
    if let Some(hide) = node.get("hide") {
        let val = hide.arg(0);
        return Some(val.is_empty() || val == "yes");
    }
    if node
        .items()
        .iter()
        .skip(1)
        .any(|c| matches!(c, Sexpr::Atom(a) if a == "hide"))
    {
        return Some(true);
    }
    None
}

fn prop_is_hidden(prop: &Sexpr) -> bool {
    if let Some(h) = prop_hide_flag(prop) {
        return h;
    }
    prop.get("effects")
        .and_then(prop_hide_flag)
        .unwrap_or(false)
}

fn set_prop_hidden(prop: &mut Sexpr, hidden: bool) {
    // Strip legacy `(hide ...)` and bare `hide` inside `(effects ...)` so visibility is
    // represented cleanly once.
    if let Some(effects) = prop.get_mut("effects") {
        effects.items_mut().retain(|c| !is_hide_child(c));
    }
    prop.items_mut().retain(|c| !is_hide_child(c));
    if hidden {
        prop.items_mut()
            .push(list("hide", vec![Sexpr::Atom("yes".into())]));
    }
}

fn prop_name_shown(prop: &Sexpr) -> bool {
    let Some(sn) = prop.get("show_name") else {
        return false;
    };
    let val = sn.arg(0);
    val.is_empty() || val == "yes"
}

fn set_prop_name_shown(prop: &mut Sexpr, shown: bool) {
    prop.items_mut().retain(|c| c.key() != "show_name");
    if shown {
        prop.items_mut().push(list("show_name", vec![]));
    }
}

/// Extract `(x_node, y_node, angle_node)` from `(at x y [angle])`.
fn prop_at_parts(prop: &Sexpr) -> (Sexpr, Sexpr, Sexpr) {
    if let Some(at) = prop.get("at") {
        let items = at.items();
        let x = items
            .get(1)
            .cloned()
            .unwrap_or_else(|| Sexpr::Atom("0".into()));
        let y = items
            .get(2)
            .cloned()
            .unwrap_or_else(|| Sexpr::Atom("0".into()));
        let a = items
            .get(3)
            .cloned()
            .unwrap_or_else(|| Sexpr::Atom("0".into()));
        (x, y, a)
    } else {
        (
            Sexpr::Atom("0".into()),
            Sexpr::Atom("0".into()),
            Sexpr::Atom("0".into()),
        )
    }
}

fn set_prop_at(prop: &mut Sexpr, x: Sexpr, y: Sexpr, angle: Sexpr) {
    let new_at = list("at", vec![x, y, angle]);
    if let Some(existing) = prop.get_mut("at") {
        *existing = new_at;
    } else {
        let insert_at = (prop_name_at(prop) + 3).min(prop.items().len());
        prop.items_mut().insert(insert_at, new_at);
    }
}

fn replace_prop_effects_preserving_hide(child: &mut Sexpr, parent: &Sexpr) {
    let was_hidden = prop_is_hidden(child);
    let mut new_effects = parent
        .get("effects")
        .cloned()
        .unwrap_or_else(|| list("effects", vec![]));
    // Visibility is controlled separately from effects (`lib_symbol.cpp:1968-1975`).
    new_effects.items_mut().retain(|c| !is_hide_child(c));
    if let Some(existing) = child.get_mut("effects") {
        *existing = new_effects;
    } else {
        child.items_mut().push(new_effects);
    }
    // If child previously carried (hide yes) only inside (effects ...), preserve it directly.
    if was_hidden && !prop_is_hidden(child) {
        set_prop_hidden(child, true);
    }
}

/// Normalize parent field text for `< 20250318` where `"~"` means empty
/// (`sch_io_kicad_sexpr_parser.cpp:1460`).
fn effective_parent_text(raw: &str, parent_version: u32) -> &str {
    if parent_version < 20250318 && raw == "~" {
        ""
    } else {
        raw
    }
}

/// Build the ordered list of field names shown in KiCad's Update Symbol Fields dialog:
/// the 5 mandatory fields first, followed by the sorted union of non-mandatory,
/// non-metadata (`ki_*`) fields from both flattened parent and child
/// (`dialog_update_symbol_fields.cpp:41-106`).
pub(super) fn collect_update_field_names(flattened_parent: &Sexpr, child: &Sexpr) -> Vec<String> {
    let mut names: Vec<String> = MANDATORY_FIELDS.iter().map(|s| (*s).to_owned()).collect();
    let mut custom = BTreeSet::new();
    for sym in [flattened_parent, child] {
        for prop in sym.all("property") {
            if let Some(name) = prop_name(prop)
                && !name.is_empty()
                && !is_mandatory(&name)
                && !is_meta_property(&name)
            {
                custom.insert(name);
            }
        }
    }
    names.extend(custom);
    names
}

fn is_field_selected(name: &str, selected: &BTreeSet<String>) -> bool {
    if let Some(canon) = canonical_mandatory(name) {
        selected.contains(canon) || selected.iter().any(|s| s.eq_ignore_ascii_case(canon))
    } else {
        selected.contains(name)
    }
}

fn find_parent_property<'a>(flattened_parent: &'a Sexpr, name: &str) -> Option<&'a Sexpr> {
    if let Some(canon) = canonical_mandatory(name) {
        // Prefer modern canonical name (e.g. `Description`) over legacy `ki_description` if both exist.
        flattened_parent
            .all("property")
            .find(|p| prop_name(p).is_some_and(|pn| pn.eq_ignore_ascii_case(canon)))
            .or_else(|| {
                flattened_parent
                    .all("property")
                    .find(|p| prop_name(p).is_some_and(|pn| same_field(&pn, name)))
            })
    } else {
        flattened_parent
            .all("property")
            .find(|p| prop_name(p).is_some_and(|pn| pn == name))
    }
}

fn default_mandatory_property(canon: &str) -> Sexpr {
    let mut items = vec![
        quote(canon),
        quote(""),
        list(
            "at",
            vec![
                Sexpr::Atom("0".into()),
                Sexpr::Atom("0".into()),
                Sexpr::Atom("0".into()),
            ],
        ),
        list(
            "effects",
            vec![list(
                "font",
                vec![list(
                    "size",
                    vec![Sexpr::Atom("1.27".into()), Sexpr::Atom("1.27".into())],
                )],
            )],
        ),
    ];
    // `LIB_SYMBOL` constructor (`lib_symbol.cpp:288-302`) defaults Footprint, Datasheet,
    // and Description hidden, while Reference and Value default visible.
    if matches!(canon, "Footprint" | "Datasheet" | "Description") {
        items.push(list("hide", vec![Sexpr::Atom("yes".into())]));
    }
    list("property", items)
}

fn apply_parent_to_field(
    child_prop: &Sexpr,
    parent_prop: &Sexpr,
    is_mand: bool,
    parent_version: u32,
    options: &SyncFieldOptions,
) -> Sexpr {
    let mut edited = child_prop.clone();
    let raw_parent = prop_value(parent_prop);
    let eff = effective_parent_text(&raw_parent, parent_version);
    // `SCH_FIELD::SetText` trims mandatory fields on parse before `SyncFieldsFromParent`
    // checks `GetText().IsEmpty()` (`sch_field.cpp:1181`, `lib_symbol.cpp:1950`).
    let parent_text = if is_mand { eff.trim() } else { eff };

    let do_reset_text = if parent_text.is_empty() {
        options.reset_empty_text
    } else {
        options.reset_text
    };
    if do_reset_text {
        set_prop_value(&mut edited, parent_text);
    }

    if options.reset_visibility {
        set_prop_hidden(&mut edited, prop_is_hidden(parent_prop));
        set_prop_name_shown(&mut edited, prop_name_shown(parent_prop));
    }

    if options.reset_effects {
        replace_prop_effects_preserving_hide(&mut edited, parent_prop);
        let (cx, cy, _) = prop_at_parts(&edited);
        let (_, _, pa) = prop_at_parts(parent_prop);
        set_prop_at(&mut edited, cx, cy, pa);
    }

    if options.reset_positions {
        let (_, _, ca) = prop_at_parts(&edited);
        let (px, py, _) = prop_at_parts(parent_prop);
        set_prop_at(&mut edited, px, py, ca);
    }

    edited
}

/// Pure planner implementing KiCad's `LIB_SYMBOL::SyncFieldsFromParent`
/// (`lib_symbol.cpp:1916-2012`).
pub(super) fn plan_update_symbol_fields(
    child: &Sexpr,
    flattened_parent: &Sexpr,
    parent_version: u32,
    options: &SyncFieldOptions,
) -> UpdateSymbolFieldsPlan {
    let mut result = child.clone();
    let mut updated_count = 0usize;
    let mut added_count = 0usize;
    let mut removed_count = 0usize;

    let mut existing_names: Vec<String> = Vec::new();
    let mut new_items: Vec<Sexpr> = Vec::with_capacity(result.items().len());

    for (idx, item) in result.items().iter().enumerate() {
        if idx == 0 || item.key() != "property" {
            new_items.push(item.clone());
            continue;
        }
        let Some(name) = prop_name(item) else {
            new_items.push(item.clone());
            continue;
        };
        if is_meta_property(&name) {
            new_items.push(item.clone());
            continue;
        }

        if !is_field_selected(&name, &options.selected_fields) {
            existing_names.push(name);
            new_items.push(item.clone());
            continue;
        }

        if let Some(parent_prop) = find_parent_property(flattened_parent, &name) {
            let edited = apply_parent_to_field(
                item,
                parent_prop,
                is_mandatory(&name),
                parent_version,
                options,
            );
            if edited.compact() != item.compact() {
                updated_count += 1;
            }
            existing_names.push(name);
            new_items.push(edited);
        } else if let Some(canon) = canonical_mandatory(&name) {
            // In KiCad, every LIB_SYMBOL holds all 5 mandatory fields (with default visibility,
            // position, and effects if omitted from the file), so mandatory fields are never
            // removed as extra and reconcile against KiCad's default mandatory field.
            let default_parent = default_mandatory_property(canon);
            let edited =
                apply_parent_to_field(item, &default_parent, true, parent_version, options);
            if edited.compact() != item.compact() {
                updated_count += 1;
            }
            existing_names.push(name);
            new_items.push(edited);
        } else if options.remove_extra_fields {
            removed_count += 1;
        } else {
            existing_names.push(name);
            new_items.push(item.clone());
        }
    }

    // Append selected fields present in the flattened parent but missing from the child
    // (`lib_symbol.cpp:1990-2009`).
    let mut to_add: Vec<Sexpr> = Vec::new();
    for parent_prop in flattened_parent.all("property") {
        let Some(pname) = prop_name(parent_prop) else {
            continue;
        };
        if is_meta_property(&pname) || !is_field_selected(&pname, &options.selected_fields) {
            continue;
        }
        if existing_names.iter().any(|en| same_field(en, &pname)) {
            continue;
        }
        if let Some(canon) = canonical_mandatory(&pname) {
            // In KiCad, every LIB_SYMBOL already holds all 5 mandatory fields (empty by default
            // when omitted from the file), so missing mandatory fields go through the
            // option-controlled update path rather than unconditional copy-whole.
            let default_prop = default_mandatory_property(canon);
            let updated =
                apply_parent_to_field(&default_prop, parent_prop, true, parent_version, options);
            existing_names.push(pname);
            if updated.compact() != default_prop.compact() {
                to_add.push(updated);
                added_count += 1;
            }
            continue;
        }
        let mut added = parent_prop.clone();
        // `lib_symbol.cpp:2001-2007` creates a fresh SCH_FIELD without copying `private`.
        if prop_name_at(&added) == 1 {
            added.items_mut().remove(1);
        }
        let raw_parent = prop_value(&added);
        let parent_text = effective_parent_text(&raw_parent, parent_version);
        if parent_text != raw_parent {
            set_prop_value(&mut added, parent_text);
        }
        existing_names.push(pname);
        to_add.push(added);
        added_count += 1;
    }

    if !to_add.is_empty() {
        let insert_pos = new_items
            .iter()
            .rposition(|c| c.key() == "property")
            .map(|i| i + 1)
            .unwrap_or_else(|| {
                new_items
                    .iter()
                    .position(|c| c.key() == "symbol")
                    .unwrap_or(new_items.len())
            });
        new_items.splice(insert_pos..insert_pos, to_add);
    }

    *result.items_mut() = new_items;

    UpdateSymbolFieldsPlan {
        updated_symbol: result,
        updated_count,
        added_count,
        removed_count,
    }
}

// Saving preserves the library version. A literal tilde would reopen as empty
// in a legacy child, even when the stored token already reads "~".
fn checked_update(
    child: &Sexpr,
    parent: &Sexpr,
    child_version: u32,
    parent_version: u32,
    options: &SyncFieldOptions,
) -> Result<UpdateSymbolFieldsPlan, String> {
    let plan = plan_update_symbol_fields(child, parent, parent_version, options);
    if child_version < 20250318 && parent_version >= 20250318 {
        for prop in plan.updated_symbol.all("property") {
            let Some(name) = prop_name(prop) else { continue };
            if is_meta_property(&name) || !is_field_selected(&name, &options.selected_fields)
                || prop_value(prop) != "~"
            {
                continue;
            }
            // New custom fields copy text even when Reset Text is off.
            let added = !is_mandatory(&name) && find_parent_property(child, &name).is_none();
            if (added || options.reset_text)
                && let Some(source) = find_parent_property(parent, &name)
            {
                let value = prop_value(source);
                if value == "~" || (is_mandatory(&name) && value.trim() == "~") {
                    return Err(format!(
                        "This library reads '~' as empty. Deselect '{name}' or upgrade the child library."
                    ));
                }
            }
        }
    }
    Ok(plan)
}

/// Collect the current library's cells plus `.kicad_symdir` sibling cells (preferring live open
/// buffers when a sibling is open in another tab or pane), and flatten `parent_name`.
fn resolve_flattened_parent(
    current_cells: &[Sexpr],
    origin_path: &Path,
    parent_name: &str,
    live_siblings: &HashMap<PathBuf, Vec<Sexpr>>,
) -> Result<(Sexpr, u32), String> {
    let mut combined: Vec<Sexpr> = current_cells.to_vec();
    let mut sym_versions: HashMap<String, u32> = HashMap::new();
    let cur_ver = parse_version_in_cells(current_cells);
    let mut seen_names: HashSet<String> = HashSet::new();
    for cell in current_cells {
        if cell.key() == "symbol" {
            let n = cell.arg(0);
            seen_names.insert(n.clone());
            sym_versions.insert(n, cur_ver);
        }
    }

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
            let sib_ver = parse_version_in_cells(&sib_cells);
            for cell in sib_cells {
                if cell.key() == "symbol" {
                    let n = cell.arg(0);
                    if seen_names.insert(n.clone()) {
                        sym_versions.insert(n, sib_ver);
                        combined.push(cell);
                    }
                }
            }
        }
    }

    let parent_idx = combined
        .iter()
        .position(|c| c.key() == "symbol" && c.arg(0) == parent_name)
        .ok_or_else(|| format!("Parent symbol '{parent_name}' was not found in this library."))?;
    let parent_ver = sym_versions.get(parent_name).copied().unwrap_or(cur_ver);
    // A base parent already contains its fields. Flatten only derived parents.
    if combined[parent_idx].get("extends").is_none() {
        return Ok((combined.swap_remove(parent_idx), parent_ver));
    }
    // Flatten interprets all symbols using one file version. Decode legacy
    // empty fields in their own source format first, preserving modern literal "~".
    for cell in &mut combined {
        if cell.key() != "symbol" {
            continue;
        }
        let version = sym_versions.get(&cell.arg(0)).copied().unwrap_or(cur_ver);
        if version < 20250318 {
            for field in cell.items_mut() {
                if field.key() == "property" && prop_value(field) == "~" {
                    set_prop_value(field, "");
                }
            }
        }
    }
    combined.insert(0, list("version", [sexpr::atom("20250318")]));
    let flattened = flatten_symbol::flatten_library_symbol(&combined, parent_idx + 1)?;
    Ok((flattened, 20250318))
}

impl Form {
    pub(super) fn lay_out_update_symbol_fields(&mut self, mut data: UpdateSymbolFieldsForm) {
        let mut fields = Vec::new();
        fields.push(Field::new(
            format!("Parent symbol: {}", data.parent_name),
            Value::Head,
        ));
        fields.push(Field::new("Update/reset Fields", Value::Head));
        data.field_start_idx = fields.len();
        for name in &data.field_names {
            fields.push(Field::new(name.clone(), Value::Tick(true)));
        }
        fields.push(Field::new("Update Options", Value::Head));
        data.opt_start_idx = fields.len();
        fields.push(Field::new(OPT_REMOVE_EXTRA, Value::Tick(false)));
        fields.push(Field::new(OPT_RESET_EMPTY, Value::Tick(false)));
        fields.push(Field::new(OPT_RESET_TEXT, Value::Tick(true)));
        fields.push(Field::new(OPT_RESET_VISIBILITY, Value::Tick(true)));
        fields.push(Field::new(OPT_RESET_EFFECTS, Value::Tick(true)));
        fields.push(Field::new(OPT_RESET_POSITIONS, Value::Tick(true)));

        self.active = data.field_start_idx;
        self.fields = fields;
        self.update_sym_fields = data;
    }

    pub(super) fn update_symbol_fields_options(&self) -> SyncFieldOptions {
        let d = &self.update_sym_fields;
        let tick_at = |idx: usize| -> bool {
            self.fields
                .get(idx)
                .map(|f| matches!(f.value, Value::Tick(true)))
                .unwrap_or(false)
        };
        let mut selected_fields = BTreeSet::new();
        for (offset, name) in d.field_names.iter().enumerate() {
            if tick_at(d.field_start_idx + offset) {
                selected_fields.insert(name.clone());
            }
        }
        SyncFieldOptions {
            selected_fields,
            remove_extra_fields: tick_at(d.opt_start_idx),
            reset_empty_text: tick_at(d.opt_start_idx + 1),
            reset_text: tick_at(d.opt_start_idx + 2),
            reset_visibility: tick_at(d.opt_start_idx + 3),
            reset_effects: tick_at(d.opt_start_idx + 4),
            reset_positions: tick_at(d.opt_start_idx + 5),
        }
    }

    pub(super) fn update_symbol_fields_said(&self) -> Result<String, String> {
        let d = &self.update_sym_fields;
        let (Some(child), Some(parent)) = (&d.child_cell, &d.flattened_parent) else {
            return Err("No derived symbol loaded.".into());
        };
        let opts = self.update_symbol_fields_options();
        let plan = checked_update(child, parent, d.child_version, d.parent_version, &opts)?;
        Ok(plan.summary())
    }
}

impl KicadBloodPane {
    fn collect_live_sibling_cells(&self, current_lib: &Entity<LibraryEditor>, cx: &App) -> HashMap<PathBuf, Vec<Sexpr>> {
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

    pub(in super::super) fn open_update_symbol_fields(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.mode() != EditorMode::Symbol {
            return Err("Update Symbol Fields is only available in the Symbol Editor.".into());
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

        let (captured_origin, captured_mark, captured_cell, source_name, parent_name, child_cell, cells) = {
            let ed = lib.read(cx);
            let idx = ed.active_cell_index();
            let cell = ed
                .doc
                .cell(idx)
                .filter(|c| c.key() == "symbol")
                .ok_or("There is no active symbol.")?;
            let parent_name = cell
                .get("extends")
                .map(|e| e.arg(0))
                .filter(|s| !s.is_empty())
                .ok_or("Symbol is not derived from another symbol.")?;
            (
                ed.doc.origin_path().to_path_buf(),
                ed.doc.mark(),
                idx,
                cell.arg(0),
                parent_name,
                cell.clone(),
                ed.doc.cells().to_vec(),
            )
        };

        let live_siblings = self.collect_live_sibling_cells(&lib, cx);
        let (flattened_parent, parent_version) =
            resolve_flattened_parent(&cells, &captured_origin, &parent_name, &live_siblings)?;
        let field_names = collect_update_field_names(&flattened_parent, &child_cell);

        let mut form = Form::new(Kind::UpdateSymbolFields, captured_origin.clone(), 0);
        form.lay_out_update_symbol_fields(UpdateSymbolFieldsForm {
            captured_origin,
            captured_mark,
            captured_cell,
            source_name,
            parent_name,
            field_names,
            field_start_idx: 0,
            opt_start_idx: 0,
            child_cell: Some(child_cell),
            flattened_parent: Some(flattened_parent),
            parent_version,
            child_version: parse_version_in_cells(&cells),
        });
        form.settle();
        self.bulk = Some(form);
        cx.notify();
        Ok(())
    }

    pub(super) fn apply_update_symbol_fields(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let data = form.update_sym_fields.clone();
        let options = form.update_symbol_fields_options();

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
                    "The active symbol changed while Update Symbol Fields was open. Close and reopen it."
                        .into(),
                );
            }
        }

        let (Some(child), Some(parent)) = (&data.child_cell, &data.flattened_parent) else {
            return Err("No derived symbol loaded.".into());
        };
        // Sibling libraries can change independently of the active document mark.
        let siblings = self.collect_live_sibling_cells(&lib, cx);
        let (current, version) = resolve_flattened_parent(
            lib.read(cx).doc.cells(),
            &data.captured_origin,
            &data.parent_name,
            &siblings,
        )?;
        if &current != parent || version != data.parent_version {
            return Err("The parent symbol changed. Close and reopen Update Symbol Fields.".into());
        }
        let plan = checked_update(child, parent, data.child_version, data.parent_version, &options)?;
        if !plan.changed() {
            self.message = Some(format!(
                "Symbol '{}' fields are already up to date with '{}'.",
                data.source_name, data.parent_name
            ));
            return Ok(());
        }

        let summary = plan.summary();
        lib.update(cx, |editor, cx| {
            editor.save_symbol_in_place(plan.updated_symbol, true, cx)
        })?;
        self.message = Some(format!(
            "Updated '{}' from '{}': {}",
            data.source_name, data.parent_name, summary
        ));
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

    fn all_default_options(parent: &Sexpr, child: &Sexpr) -> SyncFieldOptions {
        SyncFieldOptions {
            selected_fields: collect_update_field_names(parent, child).into_iter().collect(),
            remove_extra_fields: false,
            reset_empty_text: false,
            reset_text: true,
            reset_visibility: true,
            reset_effects: true,
            reset_positions: true,
        }
    }

    #[test]
    fn update_fields_resolves_base_and_derived_parents() {
        let lib = parse_sym(
            r#"(kicad_symbol_lib (version 20251024)
                (symbol "Base" (property "Datasheet" "base.pdf"))
                (symbol "Child" (extends "Base") (property "Datasheet" "child.pdf"))
                (symbol "Leaf" (extends "Child")))"#,
        );
        let resolve = |name: &str| {
            resolve_flattened_parent(lib.items(), Path::new("Parts.kicad_sym"), name, &HashMap::new())
        };
        for (name, expected) in [("Base", "base.pdf"), ("Child", "child.pdf")] {
            let (parent, version) = resolve(name).unwrap();
            assert!(version >= 20250318);
            assert!(parent.get("extends").is_none());
            assert_eq!(parent.get("property").unwrap().arg(1), expected);
        }
        assert!(resolve("Missing").is_err());
    }

    #[test]
    fn legacy_child_rejects_only_literal_tildes_it_would_copy() {
        let parent = parse_sym(r#"(symbol "Base" (property "Datasheet" "~") (property private "Vendor" "~"))"#);
        let child = parse_sym(r#"(symbol "Child" (extends "Base") (property "Datasheet" "~"))"#);
        let mut opts = all_default_options(&parent, &child);
        let check = |o: &SyncFieldOptions| checked_update(&child, &parent, 20250317, 20250318, o);
        assert!(checked_update(&child, &parent, 20250318, 20250318, &opts).is_ok());
        assert!(checked_update(&child, &parent, 20250317, 20250317, &opts).is_ok());
        opts.selected_fields = BTreeSet::from(["Datasheet".into()]);
        assert!(check(&opts).is_err());
        opts.reset_text = false;
        assert!(check(&opts).is_ok());
        opts.selected_fields.insert("Vendor".into());
        assert!(check(&opts).is_err());
        opts.selected_fields.clear();
        assert!(check(&opts).is_ok());
    }

    #[test]
    fn sibling_fields_use_each_source_version_and_follow_live_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Test.kicad_symdir");
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("Child.kicad_sym");
        let mid = dir.join("Mid.kicad_sym");
        let child = parse_sym(r#"(kicad_symbol_lib (version 20251024) (symbol "Child" (extends "Mid")))"#);
        let legacy = r#"(kicad_symbol_lib (version 20241209)
            (symbol "Mid" (extends "Base") (property "Datasheet" "~")))"#;
        std::fs::write(&mid, legacy).unwrap();
        std::fs::write(
            dir.join("Base.kicad_sym"),
            r#"(kicad_symbol_lib (version 20241209) (symbol "Base" (property "Datasheet" "parent.pdf")))"#,
        ).unwrap();
        let resolve = |live: &HashMap<PathBuf, Vec<Sexpr>>| {
            resolve_flattened_parent(child.items(), &path, "Mid", live).unwrap()
        };
        let saved = resolve(&HashMap::new());
        assert_eq!(saved.0.get("property").unwrap().arg(1), "parent.pdf");
        let modern = parse_sym(&legacy.replace("20241209", "20251024"));
        let live = resolve(&HashMap::from([(mid, modern.items().to_vec())]));
        assert_ne!(saved, live);
        assert_eq!(live.0.get("property").unwrap().arg(1), "~");
    }

    #[test]
    fn collect_fields_puts_mandatory_first_and_skips_ki_metadata() {
        let parent = parse_sym(
            r#"(symbol "Base"
                (property "Reference" "U" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (property "Value" "Base" (at 0 -2 0) (effects (font (size 1.27 1.27))))
                (property "Footprint" "SOIC-8" (at 0 -4 0) (effects (font (size 1.27 1.27))))
                (property "Datasheet" "base.pdf" (at 0 -6 0) (effects (font (size 1.27 1.27))))
                (property "Description" "OpAmp" (at 0 -8 0) (effects (font (size 1.27 1.27))))
                (property "ki_keywords" "opamp" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (property "ki_fp_filters" "SO*" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (property "ki_locked" "" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (property private "Vendor" "ACME" (at 0 -10 0) (effects (font (size 1.27 1.27))))
                (property "MPN" "B-1" (at 0 -12 0) (effects (font (size 1.27 1.27))))
            )"#,
        );
        let child = parse_sym(
            r#"(symbol "Child" (extends "Base")
                (property "Reference" "U" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (property "Value" "Child" (at 0 -2 0) (effects (font (size 1.27 1.27))))
                (property "mpn" "lower" (at 0 -14 0) (effects (font (size 1.27 1.27))))
                (property "private" "literal" (at 0 -16 0) (effects (font (size 1.27 1.27))))
            )"#,
        );
        let names = collect_update_field_names(&parent, &child);
        assert_eq!(
            names,
            vec![
                "Reference",
                "Value",
                "Footprint",
                "Datasheet",
                "Description",
                "MPN",
                "Vendor",
                "mpn",
                "private",
            ]
        );
    }

    #[test]
    fn sync_fields_respects_all_six_options_and_preserves_metadata_and_private() {
        let parent = parse_sym(
            r#"(symbol "Base"
                (property "Reference" "U" (at 1 2 90) (effects (font (size 2 2) bold)))
                (property "Value" "BaseVal" (at 3 4 0) (effects (font (size 1.27 1.27))))
                (property "Footprint" "" (at 5 6 0) (effects (font (size 1.27 1.27))))
                (property "Datasheet" "base.pdf" (at 7 8 0) (show_name) (hide yes) (effects (font (size 1.5 1.5))))
                (property "Description" "Desc" (at 9 10 0) (effects (font (size 1.27 1.27))))
                (property "MPN" "P-100" (at 11 12 0) (effects (font (size 1.27 1.27))))
                (property private "Secret" "S1" (at 13 14 0) (effects (font (size 1.27 1.27))))
            )"#,
        );
        let child = parse_sym(
            r#"(symbol "Child" (extends "Base")
                (property "Reference" "IC" (at 10 20 0) (effects (font (size 1 1)) (hide yes)))
                (property "Value" "ChildVal" (at 0 0 0) (effects (font (size 1 1))))
                (property "Footprint" "QFN-16" (at 0 0 0) (effects (font (size 1 1))))
                (property "datasheet" "old.pdf" (at 0 0 0) (effects (font (size 1 1))))
                (property "Description" "Old" (at 0 0 0) (effects (font (size 1 1))))
                (property "Extra" "DropMe" (at 0 0 0) (effects (font (size 1 1))))
                (property "ki_keywords" "keep-me" (at 0 0 0) (effects (font (size 1 1))))
            )"#,
        );

        // Effects only (no visibility, no positions, no text): Reference gets parent font & 90° angle,
        // keeps its (10, 20) position AND its hidden state (migrated out of effects).
        let mut opts = SyncFieldOptions {
            selected_fields: ["Reference".to_owned()].into_iter().collect(),
            reset_effects: true,
            ..Default::default()
        };
        let plan = plan_update_symbol_fields(&child, &parent, 20251024, &opts);
        let ref_prop = plan
            .updated_symbol
            .all("property")
            .find(|p| prop_name(p).as_deref() == Some("Reference"))
            .unwrap();
        assert_eq!(prop_value(ref_prop), "IC");
        assert!(prop_is_hidden(ref_prop), "visibility must be preserved");
        assert_eq!(ref_prop.get("at").unwrap().compact(), "(at 10 20 90)");
        assert!(ref_prop.get("effects").unwrap().compact().contains("bold"));

        // Full sync with remove_extra_fields=true, reset_empty_text=false:
        // Footprint stays "QFN-16" because parent Footprint is empty and reset_empty_text=false;
        // datasheet matches Datasheet case-insensitively and gets show_name + hide;
        // Extra is removed; ki_keywords is kept; MPN and Secret are added (Secret without bare private).
        opts = all_default_options(&parent, &child);
        opts.remove_extra_fields = true;
        opts.reset_empty_text = false;
        let plan2 = plan_update_symbol_fields(&child, &parent, 20251024, &opts);
        assert_eq!(plan2.removed_count, 1);
        assert_eq!(plan2.added_count, 2);

        let fp = plan2
            .updated_symbol
            .all("property")
            .find(|p| prop_name(p).as_deref() == Some("Footprint"))
            .unwrap();
        assert_eq!(prop_value(fp), "QFN-16");

        let ds = plan2
            .updated_symbol
            .all("property")
            .find(|p| prop_name(p).is_some_and(|n| n.eq_ignore_ascii_case("Datasheet")))
            .unwrap();
        assert_eq!(prop_value(ds), "base.pdf");
        assert!(prop_is_hidden(ds));
        assert!(prop_name_shown(ds));

        assert!(plan2
            .updated_symbol
            .all("property")
            .any(|p| prop_name(p).as_deref() == Some("ki_keywords")));
        assert!(!plan2
            .updated_symbol
            .all("property")
            .any(|p| prop_name(p).as_deref() == Some("Extra")));
        let secret = plan2
            .updated_symbol
            .all("property")
            .find(|p| prop_name(p).as_deref() == Some("Secret"))
            .unwrap();
        assert_eq!(prop_name_at(secret), 0);
        assert_eq!(prop_value(secret), "S1");
    }

    #[test]
    fn legacy_tilde_treated_as_empty_before_20250318_only() {
        let parent = parse_sym(
            r#"(symbol "Base"
                (property "Datasheet" "~" (at 0 0 0) (effects (font (size 1.27 1.27))))
            )"#,
        );
        let child = parse_sym(
            r#"(symbol "Child" (extends "Base")
                (property "Datasheet" "keep.pdf" (at 0 0 0) (effects (font (size 1.27 1.27))))
            )"#,
        );
        let opts = SyncFieldOptions {
            selected_fields: ["Datasheet".to_owned()].into_iter().collect(),
            reset_text: true,
            reset_empty_text: false,
            ..Default::default()
        };
        // Pre-20250318: "~" is empty -> reset_empty_text=false leaves child's "keep.pdf" alone.
        let old_plan = plan_update_symbol_fields(&child, &parent, 20241209, &opts);
        assert!(!old_plan.changed());
        // Post-20250318: "~" is literal non-empty -> reset_text=true overwrites child with "~".
        let new_plan = plan_update_symbol_fields(&child, &parent, 20251024, &opts);
        assert!(new_plan.changed());
        let ds = new_plan.updated_symbol.get("property").unwrap();
        assert_eq!(prop_value(ds), "~");
    }

    #[test]
    fn planner_handles_whitespace_mandatory_bare_hide_ki_description_and_missing_mandatory() {
        // 1. Whitespace-only mandatory parent Datasheet ("   ") is empty after trim, so
        // ResetText=true / ResetEmpty=false leaves child's "Old" intact, while custom
        // whitespace ("   ") is non-empty and overwrites child custom field.
        let parent_ws = parse_sym(
            r#"(symbol "Base"
                (property "Datasheet" "   " (at 0 0 0) (effects (font (size 1.27 1.27))))
                (property "Notes" "   " (at 0 0 0) (effects (font (size 1.27 1.27))))
            )"#,
        );
        let child_ws = parse_sym(
            r#"(symbol "Child" (extends "Base")
                (property "Datasheet" "Old" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (property "Notes" "OldNote" (at 0 0 0) (effects (font (size 1.27 1.27))))
            )"#,
        );
        let opts_ws = SyncFieldOptions {
            selected_fields: ["Datasheet".to_owned(), "Notes".to_owned()]
                .into_iter()
                .collect(),
            reset_text: true,
            reset_empty_text: false,
            ..Default::default()
        };
        let plan_ws = plan_update_symbol_fields(&child_ws, &parent_ws, 20251024, &opts_ws);
        let ds = plan_ws
            .updated_symbol
            .all("property")
            .find(|p| prop_name(p).as_deref() == Some("Datasheet"))
            .unwrap();
        let notes = plan_ws
            .updated_symbol
            .all("property")
            .find(|p| prop_name(p).as_deref() == Some("Notes"))
            .unwrap();
        assert_eq!(prop_value(ds), "Old");
        assert_eq!(prop_value(notes), "   ");

        // 2. Bare atom `hide` inside `(effects ... hide)` works in both directions.
        let parent_bh = parse_sym(
            r#"(symbol "Base"
                (property "MPN" "P1" (at 0 0 0) (effects (font (size 2 2)) hide))
                (property "Alt" "A1" (at 0 0 0) (effects (font (size 2 2))))
            )"#,
        );
        let child_bh = parse_sym(
            r#"(symbol "Child" (extends "Base")
                (property "MPN" "C1" (at 0 0 0) (effects (font (size 1 1))))
                (property "Alt" "C2" (at 0 0 0) (effects (font (size 1 1)) hide))
            )"#,
        );
        let vis_only = SyncFieldOptions {
            selected_fields: ["MPN".to_owned(), "Alt".to_owned()].into_iter().collect(),
            reset_visibility: true,
            ..Default::default()
        };
        let p_vis = plan_update_symbol_fields(&child_bh, &parent_bh, 20251024, &vis_only);
        assert!(prop_is_hidden(
            p_vis
                .updated_symbol
                .all("property")
                .find(|p| prop_name(p).as_deref() == Some("MPN"))
                .unwrap()
        ));
        assert!(!prop_is_hidden(
            p_vis
                .updated_symbol
                .all("property")
                .find(|p| prop_name(p).as_deref() == Some("Alt"))
                .unwrap()
        ));
        let eff_only = SyncFieldOptions {
            selected_fields: ["MPN".to_owned(), "Alt".to_owned()].into_iter().collect(),
            reset_effects: true,
            ..Default::default()
        };
        let p_eff = plan_update_symbol_fields(&child_bh, &parent_bh, 20251024, &eff_only);
        assert!(!prop_is_hidden(
            p_eff
                .updated_symbol
                .all("property")
                .find(|p| prop_name(p).as_deref() == Some("MPN"))
                .unwrap()
        ));
        assert!(prop_is_hidden(
            p_eff
                .updated_symbol
                .all("property")
                .find(|p| prop_name(p).as_deref() == Some("Alt"))
                .unwrap()
        ));

        // 3. Legacy `ki_description` aliases `Description` without duplicating.
        let parent_kd = parse_sym(
            r#"(symbol "Base"
                (property "Description" "P" (at 0 0 0) (effects (font (size 1.27 1.27))))
            )"#,
        );
        let child_kd = parse_sym(
            r#"(symbol "Child" (extends "Base")
                (property "ki_description" "C" (at 0 0 0) (effects (font (size 1.27 1.27))))
            )"#,
        );
        let opts_kd = SyncFieldOptions {
            selected_fields: ["Description".to_owned()].into_iter().collect(),
            reset_text: true,
            ..Default::default()
        };
        let plan_kd = plan_update_symbol_fields(&child_kd, &parent_kd, 20241209, &opts_kd);
        assert_eq!(plan_kd.updated_count, 1);
        assert_eq!(plan_kd.added_count, 0);
        assert_eq!(plan_kd.updated_symbol.all("property").count(), 1);
        assert_eq!(prop_value(plan_kd.updated_symbol.get("property").unwrap()), "P");

        // 4. Missing mandatory Description in child obeys options (with all reset flags off,
        // Description is NOT added, whereas custom parent-only MPN still copies whole).
        let parent_miss = parse_sym(
            r#"(symbol "Base"
                (property "Description" "P" (at 1 2 0) (effects (font (size 1.27 1.27))))
                (property "MPN" "M1" (at 3 4 0) (effects (font (size 1.27 1.27))))
            )"#,
        );
        let child_miss = parse_sym(r#"(symbol "Child" (extends "Base"))"#);
        let opts_none = SyncFieldOptions {
            selected_fields: ["Description".to_owned(), "MPN".to_owned()]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let plan_none = plan_update_symbol_fields(&child_miss, &parent_miss, 20251024, &opts_none);
        assert_eq!(plan_none.added_count, 1);
        assert!(plan_none
            .updated_symbol
            .all("property")
            .any(|p| prop_name(p).as_deref() == Some("MPN")));
        assert!(!plan_none
            .updated_symbol
            .all("property")
            .any(|p| prop_name(p).as_deref() == Some("Description")));

        // 5. Default mandatory visibility (`lib_symbol.cpp:288-302`): child omits Datasheet,
        // parent has hidden "P", text-only produces hidden "P"; reverse: parent omits Datasheet,
        // child has visible "C" at (1, 2), visibility+positions resets to hidden at (0, 0).
        let parent_ds = parse_sym(
            r#"(symbol "Base"
                (property "Datasheet" "P" (at 0 0 0) (hide yes) (effects (font (size 1.27 1.27))))
            )"#,
        );
        let child_no_ds = parse_sym(r#"(symbol "Child" (extends "Base"))"#);
        let text_only = SyncFieldOptions {
            selected_fields: ["Datasheet".to_owned()].into_iter().collect(),
            reset_text: true,
            ..Default::default()
        };
        let p_ds = plan_update_symbol_fields(&child_no_ds, &parent_ds, 20251024, &text_only);
        let added_ds = p_ds
            .updated_symbol
            .all("property")
            .find(|p| prop_name(p).as_deref() == Some("Datasheet"))
            .unwrap();
        assert_eq!(prop_value(added_ds), "P");
        assert!(prop_is_hidden(added_ds));

        let parent_no_ds = parse_sym(r#"(symbol "Base")"#);
        let child_vis_ds = parse_sym(
            r#"(symbol "Child" (extends "Base")
                (property "Datasheet" "C" (at 1 2 0) (effects (font (size 1.27 1.27))))
            )"#,
        );
        let vis_pos = SyncFieldOptions {
            selected_fields: ["Datasheet".to_owned()].into_iter().collect(),
            reset_visibility: true,
            reset_positions: true,
            ..Default::default()
        };
        let p_rev = plan_update_symbol_fields(&child_vis_ds, &parent_no_ds, 20251024, &vis_pos);
        let rev_ds = p_rev.updated_symbol.get("property").unwrap();
        assert_eq!(prop_value(rev_ds), "C");
        assert!(prop_is_hidden(rev_ds));
        assert_eq!(rev_ds.get("at").unwrap().compact(), "(at 0 0 0)");
    }
}
