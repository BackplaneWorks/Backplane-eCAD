//! KiCad's Edit Footprint Fields (`pcbnew.EditorControl.editFootprintFields`,
//! `pcbnew/tools/board_editor_control.cpp:618-634`,
//! `pcbnew/dialogs/footprint_fields_data_model.cpp:162-174,359-418,584-670`).
use super::*;
use crate::editors::board_setup::TextBox;
use crate::editors::sexpr::{self, Sexpr, atom, list, num, quote};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FootprintFieldRow {
    pub uuid: String,
    pub fpid: String,
    pub layer: String,
    pub locked: bool,
    /// Read-only identifier (`fields_table_data_model.cpp:486`).
    pub reference: String,
    pub value: String,
    pub datasheet: String,
    pub description: String,
    pub dnp: bool,
    pub exclude_bom: bool,
    pub exclude_pos: bool,
    pub exclude_sim: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct FootprintFieldsForm {
    pub mark: Option<crate::engine::Mark>,
    pub active_variant: Option<String>,
    pub orig: Vec<FootprintFieldRow>,
    pub rows: Vec<FootprintFieldRow>,
    pub selected: usize,
    pub custom_edits: BTreeMap<String, (String, String)>,
}

pub(super) fn is_reserved_custom_field(name: &str) -> bool {
    let t = name.trim();
    matches!(
        t,
        "Reference" | "Value" | "Footprint" | "Datasheet" | "Description"
    ) || t.starts_with("ki_")
}

impl FootprintFieldsForm {
    fn row_label(row: &FootprintFieldRow) -> String {
        let r = if row.reference.is_empty() {
            "[NoRef]"
        } else {
            row.reference.as_str()
        };
        let lock = if row.locked { " [locked]" } else { "" };
        if row.value.is_empty() {
            format!("{r} ({}){lock}", row.fpid)
        } else {
            format!("{r} — {} ({}){lock}", row.value, row.fpid)
        }
    }
}

fn is_private_prop(prop: &Sexpr) -> bool {
    matches!(prop.items().get(1), Some(Sexpr::Atom(a)) if a == "private")
}

/// Read a public footprint property, skipping `(property private ...)` per
/// `footprint_fields_data_model.cpp:162-174`. Falls back to legacy `(fp_text ...)` when given.
fn read_public_fp_prop(fp: &Sexpr, prop_name: &str, legacy_kind: Option<&str>) -> String {
    for prop in fp.all("property") {
        if is_private_prop(prop) {
            continue;
        }
        if prop.arg(0) == prop_name {
            return prop.arg(1);
        }
    }
    if let Some(legacy) = legacy_kind {
        for t in fp.all("fp_text") {
            if t.arg(0) == legacy {
                return t.arg(1);
            }
        }
    }
    String::new()
}

fn variant_node_name(v: &Sexpr) -> String {
    v.get("name").map(|n| n.arg(0)).unwrap_or_else(|| v.arg(0))
}

fn find_variant<'a>(fp: &'a Sexpr, variant: &str) -> Option<&'a Sexpr> {
    fp.all("variant")
        .find(|v| crate::engine::same_variant_name(&variant_node_name(v), variant))
}

fn read_variant_field(v: &Sexpr, prop_name: &str) -> Option<String> {
    for f in v.all("field") {
        let name = f.get("name").map(|n| n.arg(0)).unwrap_or_else(|| f.arg(0));
        if name == prop_name {
            let val = f
                .get("value")
                .map(|n| n.arg(0))
                .unwrap_or_else(|| f.arg(1));
            return Some(val);
        }
    }
    None
}

fn read_variant_bool_attr(v: &Sexpr, attr: &str) -> Option<bool> {
    if let Some(n) = v.get(attr) {
        return match n.arg(0).as_str() {
            "yes" | "true" | "1" | "" => Some(true),
            "no" | "false" | "0" => Some(false),
            _ => None,
        };
    }
    if v.flag(attr) {
        return Some(true);
    }
    None
}

fn fp_has_attr(fp: &Sexpr, attr: &str) -> bool {
    fp.get("attr")
        .is_some_and(|a| a.items().iter().skip(1).any(|it| it.text() == attr))
}

fn fp_bool_flag(fp: &Sexpr, key: &str) -> bool {
    fp.get(key)
        .is_some_and(|n| matches!(n.arg(0).as_str(), "yes" | "true" | "1"))
}

fn read_effective_prop(
    fp: &Sexpr,
    active_variant: Option<&str>,
    prop_name: &str,
    legacy_kind: Option<&str>,
) -> String {
    if let Some(vname) = active_variant.filter(|s| !s.is_empty())
        && let Some(v) = find_variant(fp, vname)
        && let Some(val) = read_variant_field(v, prop_name)
    {
        return val;
    }
    read_public_fp_prop(fp, prop_name, legacy_kind)
}

fn read_effective_attr(fp: &Sexpr, active_variant: Option<&str>, attr: &str) -> bool {
    if let Some(vname) = active_variant.filter(|s| !s.is_empty())
        && let Some(v) = find_variant(fp, vname)
        && let Some(b) = read_variant_bool_attr(v, attr)
    {
        return b;
    }
    fp_has_attr(fp, attr) || (attr == "dnp" && fp_bool_flag(fp, "dnp"))
}

/// Extract all `(footprint ...)` and legacy `(module ...)` rows from a board S-expr, honoring
/// `active_variant` overrides and sorted naturally by Reference (UUID tie-break).
pub(super) fn collect_footprint_field_rows(
    board: &Sexpr,
    active_variant: Option<&str>,
) -> Vec<FootprintFieldRow> {
    let mut rows = Vec::new();
    for fp in board
        .items()
        .iter()
        .skip(1)
        .filter(|n| matches!(n.key(), "footprint" | "module"))
    {
        let raw_uuid = fp
            .get("uuid")
            .or_else(|| fp.get("tstamp"))
            .map(|u| u.arg(0))
            .unwrap_or_default();
        if raw_uuid.is_empty() {
            continue;
        }
        let uuid = super::super::export_cmp::normalize_kiid(&raw_uuid);
        let locked = fp.flag("locked")
            || fp
                .get("locked")
                .is_some_and(|l| matches!(l.arg(0).as_str(), "yes" | "true" | "1"));
        rows.push(FootprintFieldRow {
            uuid,
            fpid: fp.arg(0),
            layer: fp.get("layer").map(|l| l.arg(0)).unwrap_or_default(),
            locked,
            reference: read_public_fp_prop(fp, "Reference", Some("reference")),
            value: read_effective_prop(fp, active_variant, "Value", Some("value")),
            datasheet: read_effective_prop(fp, active_variant, "Datasheet", None),
            description: read_effective_prop(fp, active_variant, "Description", None),
            dnp: read_effective_attr(fp, active_variant, "dnp"),
            exclude_bom: read_effective_attr(fp, active_variant, "exclude_from_bom"),
            exclude_pos: read_effective_attr(fp, active_variant, "exclude_from_pos_files"),
            exclude_sim: read_effective_attr(fp, active_variant, "exclude_from_sim"),
        });
    }
    rows.sort_by(|a, b| {
        super::super::export_rpt::natural_cmp_nocase(&a.reference, &b.reference)
            .then_with(|| a.uuid.cmp(&b.uuid))
    });
    rows
}

/// Set a base footprint property matching `footprint_fields_data_model.cpp:359-418,584-670`:
/// - Case-sensitive property name match (`MPN` != `mpn`).
/// - If a public `(property ...)` exists, update it in place.
/// - If a `(property private ...)` exists: leave it untouched on empty `new_val`; promote it
///   to public (remove `private`) and set `new_val` on non-empty `new_val`.
/// - Otherwise update legacy `(fp_text ...)` if present, or append a new hidden property on
///   `F.Fab`/`B.Fab` at local `(0, 0)` when `new_val` is non-empty.
fn set_base_fp_prop(fp: &mut Sexpr, prop_name: &str, legacy_kind: Option<&str>, new_val: &str) {
    // 1. Existing public `(property "<name>" ...)`
    for child in fp.items_mut().iter_mut().skip(1) {
        if child.key() == "property"
            && !is_private_prop(child)
            && child.arg(0) == prop_name
            && child.items().len() >= 3
        {
            child.items_mut()[2] = quote(new_val);
            return;
        }
    }
    // 2. Existing `(property private "<name>" ...)`
    for child in fp.items_mut().iter_mut().skip(1) {
        if child.key() == "property"
            && is_private_prop(child)
            && child.items().get(2).is_some_and(|n| n.text() == prop_name)
        {
            if new_val.is_empty() {
                // Leave private field alone on empty input.
                return;
            }
            // Promote to public on non-empty input.
            child.items_mut().remove(1);
            if child.items().len() >= 3 {
                child.items_mut()[2] = quote(new_val);
            }
            return;
        }
    }
    // 3. Existing legacy `(fp_text value ...)`
    if let Some(legacy) = legacy_kind {
        for child in fp.items_mut().iter_mut().skip(1) {
            if child.key() == "fp_text"
                && child.arg(0) == legacy
                && child.items().len() >= 3
            {
                child.items_mut()[2] = quote(new_val);
                return;
            }
        }
    }
    // 4. Do not insert an empty non-existent property.
    if new_val.is_empty() {
        return;
    }
    let layer = if fp.get("layer").is_some_and(|l| l.arg(0) == "B.Cu") {
        "B.Fab"
    } else {
        "F.Fab"
    };
    let prop = list(
        "property",
        [
            quote(prop_name),
            quote(new_val),
            list("at", [num(0.0), num(0.0), num(0.0)]),
            list("layer", [quote(layer)]),
            list("hide", [atom("yes")]),
            list(
                "effects",
                [list(
                    "font",
                    [
                        list("size", [num(1.0), num(1.0)]),
                        list("thickness", [num(0.15)]),
                    ],
                )],
            ),
        ],
    );
    fp.items_mut().push(prop);
}

fn set_base_fp_attr_flag(fp: &mut Sexpr, flag: &str, enabled: bool) {
    if flag == "dnp" {
        fp.items_mut().retain(|n| n.key() != "dnp");
    }
    if let Some(attr) = fp.items_mut().iter_mut().find(|n| n.key() == "attr") {
        let has = attr.items().iter().skip(1).any(|it| it.text() == flag);
        if enabled && !has {
            attr.items_mut().push(atom(flag));
        } else if !enabled && has {
            let mut kept = vec![attr.items()[0].clone()];
            for it in attr.items().iter().skip(1) {
                if it.text() != flag {
                    kept.push(it.clone());
                }
            }
            if kept.len() == 1 {
                fp.items_mut().retain(|n| n.key() != "attr");
            } else {
                *attr = Sexpr::List(kept);
            }
        }
    } else if enabled {
        fp.items_mut().push(list("attr", [atom(flag)]));
    }
}

fn ensure_variant_mut<'a>(fp: &'a mut Sexpr, variant: &str) -> &'a mut Sexpr {
    if let Some(idx) = fp
        .items()
        .iter()
        .position(|n| n.key() == "variant" && crate::engine::same_variant_name(&variant_node_name(n), variant))
    {
        return &mut fp.items_mut()[idx];
    }
    // `pcb_io_kicad_sexpr_parser.cpp:597-619,680`: PCB footprint variants use `(variant (name "V") ...)`.
    fp.items_mut()
        .push(list("variant", [list("name", [quote(variant)])]));
    fp.items_mut().last_mut().unwrap()
}

fn prune_empty_variant(fp: &mut Sexpr, variant: &str) {
    fp.items_mut().retain(|n| {
        if n.key() != "variant" || !crate::engine::same_variant_name(&variant_node_name(n), variant) {
            return true;
        }
        // Keep if it has any field or attribute override beyond its header/name.
        n.items()
            .iter()
            .skip(1)
            .any(|c| c.key() != "" && c.key() != "name")
    });
}

fn set_variant_field(
    fp: &mut Sexpr,
    variant: &str,
    prop_name: &str,
    legacy_kind: Option<&str>,
    new_val: &str,
) {
    let base_val = read_public_fp_prop(fp, prop_name, legacy_kind);
    if new_val == base_val {
        if let Some(v) = fp
            .items_mut()
            .iter_mut()
            .find(|n| n.key() == "variant" && crate::engine::same_variant_name(&variant_node_name(n), variant))
        {
            v.items_mut().retain(|c| {
                !(c.key() == "field"
                    && c.get("name")
                        .map(|n| n.arg(0))
                        .unwrap_or_else(|| c.arg(0))
                        == prop_name)
            });
        }
        prune_empty_variant(fp, variant);
        return;
    }
    let v = ensure_variant_mut(fp, variant);
    let field_node = list(
        "field",
        [
            list("name", [quote(prop_name)]),
            list("value", [quote(new_val)]),
        ],
    );
    if let Some(existing) = v.items_mut().iter_mut().find(|c| {
        c.key() == "field"
            && c.get("name")
                .map(|n| n.arg(0))
                .unwrap_or_else(|| c.arg(0))
                == prop_name
    }) {
        *existing = field_node;
    } else {
        v.items_mut().push(field_node);
    }
}

fn set_variant_attr(fp: &mut Sexpr, variant: &str, attr: &str, enabled: bool) {
    let base_enabled = fp_has_attr(fp, attr) || (attr == "dnp" && fp_bool_flag(fp, "dnp"));
    if enabled == base_enabled {
        if let Some(v) = fp
            .items_mut()
            .iter_mut()
            .find(|n| n.key() == "variant" && crate::engine::same_variant_name(&variant_node_name(n), variant))
        {
            v.items_mut()
                .retain(|c| c.key() != attr && c.text() != attr);
        }
        prune_empty_variant(fp, variant);
        return;
    }
    let v = ensure_variant_mut(fp, variant);
    v.items_mut()
        .retain(|c| c.key() != attr && c.text() != attr);
    v.items_mut()
        .push(list(attr, [atom(if enabled { "yes" } else { "no" })]));
}

/// Apply edited fields and attributes from `edited` (compared against `orig`) plus optional
/// `custom` `(name, value)` updates onto a cloned footprint S-expr, writing to `(variant ...)`
/// when `active_variant` is non-empty and preserving base and other variants.
/// Returns `None` if nothing changed.
pub(super) fn apply_footprint_field_edits(
    fp: &Sexpr,
    active_variant: Option<&str>,
    orig: &FootprintFieldRow,
    edited: &FootprintFieldRow,
    custom: &[(String, String)],
) -> Option<Sexpr> {
    let variant = active_variant.filter(|s| !s.is_empty());
    let before = fp.compact();
    let mut out = fp.clone();

    if edited.value != orig.value {
        match variant {
            Some(v) => set_variant_field(&mut out, v, "Value", Some("value"), &edited.value),
            None => set_base_fp_prop(&mut out, "Value", Some("value"), &edited.value),
        }
    }
    if edited.datasheet != orig.datasheet {
        match variant {
            Some(v) => set_variant_field(&mut out, v, "Datasheet", None, &edited.datasheet),
            None => set_base_fp_prop(&mut out, "Datasheet", None, &edited.datasheet),
        }
    }
    if edited.description != orig.description {
        match variant {
            Some(v) => set_variant_field(&mut out, v, "Description", None, &edited.description),
            None => set_base_fp_prop(&mut out, "Description", None, &edited.description),
        }
    }
    for (attr, o, e) in [
        ("dnp", orig.dnp, edited.dnp),
        ("exclude_from_bom", orig.exclude_bom, edited.exclude_bom),
        (
            "exclude_from_pos_files",
            orig.exclude_pos,
            edited.exclude_pos,
        ),
        ("exclude_from_sim", orig.exclude_sim, edited.exclude_sim),
    ] {
        if e != o {
            match variant {
                Some(v) => set_variant_attr(&mut out, v, attr, e),
                None => set_base_fp_attr_flag(&mut out, attr, e),
            }
        }
    }
    for (name, val) in custom {
        let trimmed = name.trim();
        if trimmed.is_empty() || is_reserved_custom_field(trimmed) {
            continue;
        }
        match variant {
            Some(v) => set_variant_field(&mut out, v, trimmed, None, val),
            None => set_base_fp_prop(&mut out, trimmed, None, val),
        }
    }

    (out.compact() != before).then_some(out)
}

impl Form {
    fn read_selected_row_from_fields(
        &self,
        base: &FootprintFieldRow,
    ) -> (FootprintFieldRow, Option<(String, String)>) {
        let text = |i: usize| match self.fields.get(i).map(|f| &f.value) {
            Some(Value::Text(tb)) => tb.text.clone(),
            _ => String::new(),
        };
        let tick =
            |i: usize| matches!(self.fields.get(i).map(|f| &f.value), Some(Value::Tick(true)));
        let mut row = base.clone();
        row.value = text(1);
        row.datasheet = text(2);
        row.description = text(3);
        row.dnp = tick(4);
        row.exclude_bom = tick(5);
        row.exclude_pos = tick(6);
        row.exclude_sim = tick(7);
        let cname = text(8);
        let cval = text(9);
        let custom = (!cname.trim().is_empty()).then_some((cname, cval));
        (row, custom)
    }

    fn load_row_into_fields(&mut self, row: &FootprintFieldRow, pending_custom: Option<&(String, String)>) {
        let set_text = |fields: &mut [Field], i: usize, v: &str| {
            if let Some(Field {
                value: Value::Text(tb),
                ..
            }) = fields.get_mut(i)
            {
                *tb = TextBox::line(v.to_owned());
            }
        };
        let set_tick = |fields: &mut [Field], i: usize, v: bool| {
            if let Some(Field {
                value: Value::Tick(b),
                ..
            }) = fields.get_mut(i)
            {
                *b = v;
            }
        };
        set_text(&mut self.fields, 1, &row.value);
        set_text(&mut self.fields, 2, &row.datasheet);
        set_text(&mut self.fields, 3, &row.description);
        set_tick(&mut self.fields, 4, row.dnp);
        set_tick(&mut self.fields, 5, row.exclude_bom);
        set_tick(&mut self.fields, 6, row.exclude_pos);
        set_tick(&mut self.fields, 7, row.exclude_sim);
        let (cn, cv) = pending_custom
            .map(|(n, v)| (n.as_str(), v.as_str()))
            .unwrap_or(("", ""));
        set_text(&mut self.fields, 8, cn);
        set_text(&mut self.fields, 9, cv);
    }

    pub(super) fn sync_footprint_fields_selection(&mut self) {
        if self.kind != Kind::FootprintFields {
            return;
        }
        let next_idx = match self.fields.first().map(|f| &f.value) {
            Some(Value::One(_, idx)) => *idx,
            _ => return,
        };
        let prev_idx = self.footprint_fields.selected;
        if next_idx == prev_idx || next_idx >= self.footprint_fields.rows.len() {
            return;
        }
        if let Some(prev_base) = self.footprint_fields.rows.get(prev_idx).cloned() {
            let (updated, custom) = self.read_selected_row_from_fields(&prev_base);
            if let Some((cn, cv)) = custom {
                self.footprint_fields
                    .custom_edits
                    .insert(updated.uuid.clone(), (cn, cv));
            } else {
                self.footprint_fields.custom_edits.remove(&updated.uuid);
            }
            self.footprint_fields.rows[prev_idx] = updated;
        }
        self.footprint_fields.selected = next_idx;
        let next_row = self.footprint_fields.rows[next_idx].clone();
        let next_custom = self
            .footprint_fields
            .custom_edits
            .get(&next_row.uuid)
            .cloned();
        self.load_row_into_fields(&next_row, next_custom.as_ref());
    }

    pub(super) fn footprint_fields_said(&self) -> Result<String, String> {
        let mut rows = self.footprint_fields.rows.clone();
        let mut custom = self.footprint_fields.custom_edits.clone();
        if let Some(base) = rows.get(self.footprint_fields.selected).cloned() {
            let (cur, c) = self.read_selected_row_from_fields(&base);
            if let Some((cn, cv)) = c {
                custom.insert(cur.uuid.clone(), (cn, cv));
            } else {
                custom.remove(&cur.uuid);
            }
            rows[self.footprint_fields.selected] = cur;
        }
        let mut changed = 0usize;
        for (orig, edited) in self.footprint_fields.orig.iter().zip(&rows) {
            let custom_pair = custom.get(&orig.uuid);
            if let Some((cn, _)) = custom_pair
                && is_reserved_custom_field(cn)
            {
                return Err(format!(
                    "Custom field name '{}' is reserved; edit standard fields directly.",
                    cn.trim()
                ));
            }
            if orig != edited || custom_pair.is_some() {
                if orig.locked {
                    let r = if orig.reference.is_empty() {
                        orig.uuid.as_str()
                    } else {
                        orig.reference.as_str()
                    };
                    return Err(format!("Footprint {r} is locked and cannot be changed."));
                }
                changed += 1;
            }
        }
        let variant_note = self
            .footprint_fields
            .active_variant
            .as_deref()
            .filter(|v| !v.is_empty())
            .map(|v| format!(" (variant '{v}')"))
            .unwrap_or_default();
        if changed == 0 {
            Ok(format!("No footprint fields changed{variant_note}"))
        } else {
            Ok(format!(
                "Will update {changed} footprint{}{variant_note}",
                if changed == 1 { "" } else { "s" }
            ))
        }
    }
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn open_footprint_fields(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Edit Footprint Fields is only available on boards.".into());
        }
        let sheet = self.board()?.0;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        let selected_id = sheet.tools.ordered().into_iter().next();
        let (rows, mark, doc_path, revision, initial_idx, active_variant) = {
            let _turn = sheet.doc.turn()?;
            let active_variant = crate::engine::agents::current_variant(sheet.doc.handle(), 3)?;
            let text = sheet.doc.text()?;
            let tree = sexpr::parse(&text)
                .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
            let mut rows = collect_footprint_field_rows(&tree, active_variant.as_deref());
            if rows.is_empty() {
                return Err("This board has no footprints.".into());
            }
            for row in &mut rows {
                let id = sheet
                    .doc
                    .find(&row.uuid)
                    .map_err(|e| format!("Footprint '{}' could not be resolved: {e}", row.uuid))?;
                if sheet.doc.kind(id)?.1 {
                    row.locked = true;
                }
            }
            let sel_uuid = selected_id.and_then(|id| {
                let owner = if crate::engine::is_piece(id) {
                    sheet.doc.owner(id).ok()?
                } else {
                    id
                };
                if sheet.doc.kind(owner).ok()?.0 == "footprint" {
                    Some(super::super::export_cmp::normalize_kiid(&sheet.doc.uuid(owner).ok()?))
                } else {
                    None
                }
            });
            let idx = sel_uuid
                .and_then(|u| rows.iter().position(|r| r.uuid == u))
                .unwrap_or(0);
            (
                rows,
                Some(sheet.doc.mark()),
                sheet.doc.path().to_owned(),
                sheet.doc.revision(),
                idx,
                active_variant,
            )
        };

        let labels: Vec<String> = rows.iter().map(FootprintFieldsForm::row_label).collect();
        let first = &rows[initial_idx];
        let fields = vec![
            Field::new("Footprint", Value::One(labels, initial_idx)),
            Field::new("Value", Value::Text(TextBox::line(first.value.clone()))),
            Field::new("Datasheet", Value::Text(TextBox::line(first.datasheet.clone()))),
            Field::new("Description", Value::Text(TextBox::line(first.description.clone()))),
            Field::new("Do not populate (DNP)", Value::Tick(first.dnp)),
            Field::new("Exclude from BOM", Value::Tick(first.exclude_bom)),
            Field::new("Exclude from POS", Value::Tick(first.exclude_pos)),
            Field::new("Exclude from simulation", Value::Tick(first.exclude_sim)),
            Field::new("Custom field name", Value::Text(TextBox::line(String::new()))),
            Field::new("Custom field value", Value::Text(TextBox::line(String::new()))),
        ];

        let mut form = Form::new(Kind::FootprintFields, doc_path, revision);
        form.fields = fields;
        form.footprint_fields = FootprintFieldsForm {
            mark,
            active_variant,
            orig: rows.clone(),
            rows,
            selected: initial_idx,
            custom_edits: BTreeMap::new(),
        };
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(in crate::editors::pane) fn apply_footprint_fields(&mut self) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let mut rows = form.footprint_fields.rows.clone();
        let mut custom = form.footprint_fields.custom_edits.clone();
        if let Some(base) = rows.get(form.footprint_fields.selected).cloned() {
            let (cur, c) = form.read_selected_row_from_fields(&base);
            if let Some((cn, cv)) = c {
                custom.insert(cur.uuid.clone(), (cn, cv));
            } else {
                custom.remove(&cur.uuid);
            }
            rows[form.footprint_fields.selected] = cur;
        }
        let orig = form.footprint_fields.orig.clone();
        let expected_mark = form.footprint_fields.mark;
        let expected_variant = form.footprint_fields.active_variant.clone();
        let path = form.path.clone();

        let mut planned: Vec<(
            String,
            FootprintFieldRow,
            FootprintFieldRow,
            Vec<(String, String)>,
        )> = Vec::new();
        for (o, e) in orig.iter().zip(&rows) {
            let ce: Vec<(String, String)> = custom.get(&o.uuid).cloned().into_iter().collect();
            if let Some((cn, _)) = ce.first()
                && is_reserved_custom_field(cn)
            {
                return Err(format!(
                    "Custom field name '{}' is reserved; edit standard fields directly.",
                    cn.trim()
                ));
            }
            if o != e || !ce.is_empty() {
                if o.locked {
                    let r = if o.reference.is_empty() {
                        o.uuid.as_str()
                    } else {
                        o.reference.as_str()
                    };
                    return Err(format!("Footprint {r} is locked and cannot be changed."));
                }
                planned.push((o.uuid.clone(), o.clone(), e.clone(), ce));
            }
        }
        if planned.is_empty() {
            self.message = Some("No footprint fields changed".into());
            return Ok(());
        }

        let _person = crate::engine::person_turn();
        let sheet = self.board()?.0;
        if sheet.doc.path() != path {
            return Err("Another board is open now. Close this and open it again.".into());
        }
        let _turn = sheet.doc.turn()?;
        if expected_mark.is_some_and(|m| sheet.doc.mark() != m) {
            return Err("Board changed while Edit Footprint Fields was open; reopen to apply.".into());
        }
        let live_variant = crate::engine::agents::current_variant(sheet.doc.handle(), 3)?;
        if live_variant != expected_variant {
            return Err(
                "The active design variant changed while Edit Footprint Fields was open; reopen to apply."
                    .into(),
            );
        }
        let text = sheet.doc.text()?;
        let tree =
            sexpr::parse(&text).map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let board_version = tree
            .get("version")
            .and_then(|v| v.arg(0).parse::<i64>().ok())
            .unwrap_or(0);

        let mut rewrites: Vec<Sexpr> = Vec::with_capacity(planned.len());
        for (uuid, o, e, ce) in &planned {
            let id = sheet
                .doc
                .find(uuid)
                .map_err(|err| format!("Footprint '{uuid}' could not be resolved: {err}"))?;
            let (kind_name, locked) = sheet.doc.kind(id)?;
            if kind_name != "footprint" {
                return Err(format!("Item '{uuid}' is no longer a footprint."));
            }
            if locked {
                let r = if o.reference.is_empty() {
                    uuid.as_str()
                } else {
                    o.reference.as_str()
                };
                return Err(format!("Footprint {r} is locked and cannot be changed."));
            }
            let fp_node = tree
                .items()
                .iter()
                .skip(1)
                .filter(|n| matches!(n.key(), "footprint" | "module"))
                .find(|n| {
                    n.get("uuid")
                        .or_else(|| n.get("tstamp"))
                        .is_some_and(|u| super::super::export_cmp::normalize_kiid(&u.arg(0)) == *uuid)
                })
                .ok_or_else(|| format!("Footprint '{uuid}' not found in board text."))?;
            if let Some(updated) =
                apply_footprint_field_edits(fp_node, expected_variant.as_deref(), o, e, ce)
            {
                if e.exclude_sim != o.exclude_sim {
                    check_exclude_from_sim_edit(
                        &updated,
                        expected_variant.as_deref(),
                        board_version,
                    )?;
                }
                rewrites.push(updated);
            }
        }
        if rewrites.is_empty() {
            self.message = Some("No footprint fields changed".into());
            return Ok(());
        }
        let count = rewrites.len();
        sheet.doc.rewrite("Edit Footprint Fields", &rewrites)?;
        sheet.refresh()?;
        self.message = Some(format!(
            "Updated {count} footprint{}",
            if count == 1 { "" } else { "s" }
        ));
        Ok(())
    }
}

/// Verify that an `exclude_from_sim` edit on a pre-20260828 board leaves the key absent from
/// the target location (base `(attr ...)` for the default variant, or the active `(variant ...)`
/// child for a named variant), matching `engine::quick_edits::check_exclude_from_sim_edit`.
fn check_exclude_from_sim_edit(
    updated: &Sexpr,
    active_variant: Option<&str>,
    board_version: i64,
) -> Result<(), String> {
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
                crate::engine::same_variant_name(&variant_node_name(v), vname)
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

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn private_fields_skipped_on_read_preserved_on_empty_and_promoted_on_nonempty() {
        let fp = sexpr::parse(
            r#"(footprint "R:R_0603" (layer "B.Cu") (uuid "00000000-0000-0000-0000-000000000001")
                (property "Reference" "R1")
                (property "Value" "10k")
                (property private "Vendor" "SecretVendor")
                (attr smd)
            )"#,
        )
        .unwrap();
        let rows = collect_footprint_field_rows(&list("kicad_pcb", [fp.clone()]), None);
        assert_eq!(rows.len(), 1);
        assert_eq!(read_public_fp_prop(&fp, "Vendor", None), "");

        // Empty input for Vendor leaves `(property private "Vendor" ...)` untouched (no-op).
        assert!(
            apply_footprint_field_edits(&fp, None, &rows[0], &rows[0], &[("Vendor".into(), "".into())])
                .is_none()
        );

        // Non-empty input promotes Vendor to public, and case-sensitive MPN vs mpn coexist on B.Fab.
        let updated = apply_footprint_field_edits(
            &fp,
            None,
            &rows[0],
            &rows[0],
            &[
                ("Vendor".into(), "PublicVendor".into()),
                ("MPN".into(), "UPPER".into()),
                ("mpn".into(), "lower".into()),
            ],
        )
        .unwrap();
        assert_eq!(read_public_fp_prop(&updated, "Vendor", None), "PublicVendor");

        // Pre-20260828 `exclude_from_sim` recovery vs refusal (`p1798477224`, `p1798477657`):
        // 1. Base ON -> OFF allowed (removes key).
        let fp_base_on = sexpr::parse(
            r#"(footprint "R:R_0603" (uuid "00000000-0000-0000-0000-000000000002") (attr smd exclude_from_sim))"#,
        )
        .unwrap();
        let r_on = collect_footprint_field_rows(&list("kicad_pcb", [fp_base_on.clone()]), None).pop().unwrap();
        let mut r_off = r_on.clone();
        r_off.exclude_sim = false;
        let cleared = apply_footprint_field_edits(&fp_base_on, None, &r_on, &r_off, &[]).unwrap();
        assert!(check_exclude_from_sim_edit(&cleared, None, 20260206).is_ok());

        // 2. Base OFF -> ON refused on 20260206, allowed on 20260828.
        let set_on = apply_footprint_field_edits(&cleared, None, &r_off, &r_on, &[]).unwrap();
        assert!(check_exclude_from_sim_edit(&set_on, None, 20260206).is_err());
        assert!(check_exclude_from_sim_edit(&set_on, None, 20260828).is_ok());

        // 3. Named variant inheriting base ON -> OFF writes `(variant (name "A") (exclude_from_sim no))` -> refused with default-variant hint.
        let r_var_inh = collect_footprint_field_rows(&list("kicad_pcb", [fp_base_on.clone()]), Some("A")).pop().unwrap();
        let mut r_var_off = r_var_inh.clone();
        r_var_off.exclude_sim = false;
        let var_no = apply_footprint_field_edits(&fp_base_on, Some("A"), &r_var_inh, &r_var_off, &[]).unwrap();
        let err = check_exclude_from_sim_edit(&var_no, Some("A"), 20260206).unwrap_err();
        assert!(err.contains("default variant"), "expected default variant hint, got: {err}");

        // 4. Base OFF + variant `yes` -> OFF removes the override cleanly -> allowed on 20260206.
        let fp_var_yes = sexpr::parse(
            r#"(footprint "R:R_0603" (uuid "00000000-0000-0000-0000-000000000003") (attr smd) (variant (name "A") (exclude_from_sim yes)))"#,
        )
        .unwrap();
        let r_vy = collect_footprint_field_rows(&list("kicad_pcb", [fp_var_yes.clone()]), Some("A")).pop().unwrap();
        let mut r_vy_off = r_vy.clone();
        r_vy_off.exclude_sim = false;
        let var_cleared = apply_footprint_field_edits(&fp_var_yes, Some("A"), &r_vy, &r_vy_off, &[]).unwrap();
        assert!(check_exclude_from_sim_edit(&var_cleared, Some("A"), 20260206).is_ok());
        assert!(!updated.compact().contains(r#"(property private "Vendor""#));
        assert_eq!(read_public_fp_prop(&updated, "MPN", None), "UPPER");
        assert_eq!(read_public_fp_prop(&updated, "mpn", None), "lower");
        assert!(updated.compact().contains(r#"(layer "B.Fab")"#));
        assert!(updated.compact().contains("(hide yes)"));
    }

    #[test]
    fn active_variant_edits_only_active_variant_preserving_base_and_other_variants() {
        let fp = sexpr::parse(
            r#"(footprint "R:R_0603" (layer "F.Cu") (uuid "00000000-0000-0000-0000-000000000001")
                (property "Reference" "R1")
                (property "Value" "10k")
                (attr smd)
                (variant "V" (dnp yes) (field (name "Value") (value "22k")))
                (variant "W" (field (name "Value") (value "47k")))
            )"#,
        )
        .unwrap();
        let rows = collect_footprint_field_rows(&list("kicad_pcb", [fp.clone()]), Some("V"));
        assert_eq!(rows[0].value, "22k");
        assert!(rows[0].dnp);

        let mut edited = rows[0].clone();
        edited.value = "33k".into();
        edited.dnp = false;
        let updated = apply_footprint_field_edits(&fp, Some("V"), &rows[0], &edited, &[]).unwrap();

        // Base untouched: Value=10k, dnp=false.
        assert_eq!(read_public_fp_prop(&updated, "Value", None), "10k");
        assert!(!fp_has_attr(&updated, "dnp"));
        // Variant V updated: Value=33k, dnp=false (removed since matches base).
        assert_eq!(read_effective_prop(&updated, Some("V"), "Value", None), "33k");
        assert!(!read_effective_attr(&updated, Some("V"), "dnp"));
        // Variant W preserved: Value=47k.
        assert_eq!(read_effective_prop(&updated, Some("W"), "Value", None), "47k");

        // Creating a brand-new variant V alongside `(variant (name "W") (dnp yes))` emits
        // `(variant (name "V") ...)` rather than a bare string.
        let fp_new_v = sexpr::parse(
            r#"(footprint "R:R_0603" (layer "F.Cu") (uuid "00000000-0000-0000-0000-000000000001")
                (property "Reference" "R1")
                (property "Value" "10k")
                (attr smd)
                (variant (name "W") (dnp yes))
            )"#,
        )
        .unwrap();
        let rows_v = collect_footprint_field_rows(&list("kicad_pcb", [fp_new_v.clone()]), Some("V"));
        let mut edited_v = rows_v[0].clone();
        edited_v.value = "33k".into();
        let updated_v =
            apply_footprint_field_edits(&fp_new_v, Some("V"), &rows_v[0], &edited_v, &[]).unwrap();
        let v_node = updated_v
            .all("variant")
            .find(|v| v.get("name").is_some_and(|n| n.arg(0) == "V"))
            .expect("new variant V must use (variant (name \"V\") ...)");
        assert_eq!(read_variant_field(v_node, "Value").as_deref(), Some("33k"));
        assert!(read_effective_attr(&updated_v, Some("W"), "dnp"));
    }

    #[test]
    fn reserved_names_and_noop_custom_edits_return_none() {
        let fp = sexpr::parse(
            r#"(module "R:R_0603" (layer "F.Cu") (tstamp 5ABCD123)
                (fp_text reference "R1" (at 0 0))
                (fp_text value "10k" (at 0 1))
                (property "MPN" "A")
            )"#,
        )
        .unwrap();
        let rows = collect_footprint_field_rows(&list("kicad_pcb", [fp.clone()]), None);
        // Reserved names rejected.
        for bad in ["Reference", " Reference ", "Value", "Footprint", "Datasheet", "Description", "ki_fp_filters"] {
            assert!(is_reserved_custom_field(bad));
            assert!(
                apply_footprint_field_edits(&fp, None, &rows[0], &rows[0], &[(bad.into(), "X".into())])
                    .is_none()
            );
        }
        // Existing MPN=A -> A and missing Other -> "" both return None (true no-op).
        assert!(
            apply_footprint_field_edits(&fp, None, &rows[0], &rows[0], &[("MPN".into(), "A".into())])
                .is_none()
        );
        assert!(
            apply_footprint_field_edits(&fp, None, &rows[0], &rows[0], &[("Other".into(), "".into())])
                .is_none()
        );
    }

    #[test]
    fn variant_matching_ignores_ascii_and_unicode_case() {
        let fp = sexpr::parse(
            r#"(footprint "R:R2" (layer "F.Cu") (uuid "20000000-0000-4000-8000-000000000001")
                (property "Reference" "R2")
                (property "Value" "10k")
                (variant (name "proto") (dnp yes) (field (name "Value") (value "4.7k")))
                (variant (name "été") (dnp yes))
            )"#,
        )
        .unwrap();
        let board = list("kicad_pcb", [fp]);
        let base = collect_footprint_field_rows(&board, None);
        assert!(!base[0].dnp);
        assert_eq!(base[0].value, "10k");

        let proto = collect_footprint_field_rows(&board, Some("Proto"));
        assert!(proto[0].dnp);
        assert_eq!(proto[0].value, "4.7k");

        let ete = collect_footprint_field_rows(&board, Some("Été"));
        assert!(ete[0].dnp);

        // Pre-20260828 check_exclude_from_sim_edit must match Unicode variant names and normalize Some("").
        let fp_ete_sim = sexpr::parse(
            r#"(footprint "R:R2" (layer "F.Cu") (attr smd)
                (variant (name "Été") (exclude_from_sim yes)))"#,
        )
        .unwrap();
        assert!(check_exclude_from_sim_edit(&fp_ete_sim, Some("été"), 20260206).is_err());
        let fp_base_sim =
            sexpr::parse(r#"(footprint "R:R2" (layer "F.Cu") (attr smd exclude_from_sim))"#)
                .unwrap();
        assert!(check_exclude_from_sim_edit(&fp_base_sim, Some(""), 20260206).is_err());
    }
}
