//! KiCad's Schematic Design Variant management actions (`sch_edit_frame.cpp:3335-3625`,
//! `schematic.cpp:3735-3855`, `schematic_settings.cpp:282-320`):
//! - `eeschema.EditorControl.addVariant`
//! - `eeschema.EditorControl.removeVariant`
//! - `eeschema.EditorControl.editVariantDescription`
//! - `eeschema.EditorControl.renameVariant`
//! - `eeschema.EditorControl.copyVariant`
use super::*;
use crate::editors::board_setup::{change_project, project_of};
use crate::editors::sexpr::{self, Sexpr, list, quote};
use serde_json::{Value as JsonValue, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

const DEFAULT_VARIANT_NAME: &str = "<default>";
const VARIANT_PICK: &str = "Variant";
const NEW_NAME: &str = "Variant name";
const DESCRIPTION: &str = "Description";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(in crate::editors::pane) enum VariantOp {
    #[default]
    Add,
    Remove,
    EditDescription,
    Rename,
    Copy,
}

impl VariantOp {
    pub(super) fn title(self) -> (&'static str, &'static str) {
        match self {
            Self::Add => ("Add Design Variant", "Add"),
            Self::Remove => ("Remove Design Variant", "Remove"),
            Self::EditDescription => ("Edit Variant Description", "Save"),
            Self::Rename => ("Rename Design Variant", "Rename"),
            Self::Copy => ("Copy Design Variant", "Copy"),
        }
    }
}

/// Read `schematic.variants` from `.kicad_pro` into a sorted `name -> description` map.
pub(super) fn read_project_variants(project: &JsonValue) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for entry in project["schematic"]["variants"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if let Some(name) = entry["name"].as_str()
            && !name.is_empty()
        {
            let desc = entry["description"].as_str().unwrap_or_default().to_owned();
            out.insert(name.to_owned(), desc);
        }
    }
    out
}

/// Write `name -> description` back to `project["schematic"]["variants"]`, omitting empty
/// `"description"` fields (matching `schematic_settings.cpp:287-296`).
pub(super) fn write_project_variants(project: &mut JsonValue, variants: &BTreeMap<String, String>) {
    if !project["schematic"].is_object() {
        project["schematic"] = json!({});
    }
    let arr: Vec<JsonValue> = variants
        .iter()
        .map(|(name, desc)| {
            if desc.is_empty() {
                json!({ "name": name })
            } else {
                json!({ "name": name, "description": desc })
            }
        })
        .collect();
    project["schematic"]["variants"] = JsonValue::Array(arr);
}

/// Discover every `(variant (name ...))` referenced by `symbol`, `sheet`, or `rule_area`
/// instances across `sheets` (matching `SCHEMATIC::LoadVariants()`).
pub(super) fn collect_sheet_variant_names(sheets: &[(PathBuf, Sexpr)]) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for (_, tree) in sheets {
        for item in tree.items().iter().skip(1) {
            if !is_variant_owner(item) {
                continue;
            }
            for project in item.get("instances").into_iter().flat_map(|i| i.all("project")) {
                for path in project.all("path") {
                    for variant in path.all("variant") {
                        if let Some(n) = variant.get("name").map(|n| n.arg(0))
                            && !n.is_empty()
                        {
                            names.insert(n);
                        }
                    }
                }
            }
        }
    }
    names
}

fn is_variant_owner(item: &Sexpr) -> bool {
    match item.key() {
        "symbol" => item.get("lib_id").is_some(),
        "sheet" | "rule_area" => true,
        _ => false,
    }
}

/// Apply `mutate` to `project["schematic"]["variants"]` only if the current on-disk map still
/// equals `expected` (captured before validation / sheet rewrites), preventing silent overwrites
/// of concurrent edits (e.g., another program adding `QA` with its own description).
pub(super) fn update_project_variants_checked(
    project: &mut JsonValue,
    expected: &BTreeMap<String, String>,
    mutate: impl FnOnce(&mut BTreeMap<String, String>) -> Result<(), String>,
) -> Result<(), String> {
    let mut current = read_project_variants(project);
    if &current != expected {
        return Err(
            "Design variants in the project file changed meanwhile; close this and try again."
                .into(),
        );
    }
    mutate(&mut current)?;
    write_project_variants(project, &current);
    Ok(())
}
/// Merge `.kicad_pro` variants with any sheet-only variants (registering unknown ones with
/// empty description, matching `SCHEMATIC::LoadVariants()`).
pub(super) fn merged_variants(
    project: &JsonValue,
    sheets: &[(PathBuf, Sexpr)],
) -> BTreeMap<String, String> {
    let mut map = read_project_variants(project);
    for name in collect_sheet_variant_names(sheets) {
        map.entry(name).or_default();
    }
    map
}

/// Validate a new/renamed variant name (`sch_edit_frame.cpp:3458-3488`):
/// non-empty trimmed, not `<default>` (case-insensitive), and not colliding case-insensitively
/// with any existing variant other than `exclude` (so case-only rename `prod -> Prod` is allowed).
pub(super) fn validate_variant_name(
    raw: &str,
    existing: &BTreeMap<String, String>,
    exclude: Option<&str>,
) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("Variant name cannot be empty.".into());
    }
    if name.eq_ignore_ascii_case(DEFAULT_VARIANT_NAME) {
        return Err(format!("'{DEFAULT_VARIANT_NAME}' is a reserved variant name."));
    }
    for k in existing.keys() {
        if k.eq_ignore_ascii_case(name)
            && exclude.is_none_or(|ex| !k.eq_ignore_ascii_case(ex))
        {
            return Err(format!("Variant '{k}' already exists."));
        }
    }
    Ok(name.to_owned())
}

#[derive(Clone, Copy, Debug)]
pub(super) enum SheetVariantRewrite<'a> {
    Delete(&'a str),
    Rename { old: &'a str, new: &'a str },
    Copy { source: &'a str, new: &'a str },
}

fn variant_has_name(node: &Sexpr, name: &str) -> bool {
    node.key() == "variant" && node.get("name").is_some_and(|n| n.arg(0) == name)
}

/// Rewrite `(variant (name ...))` overrides across all `symbol`, `sheet`, and `rule_area` items
/// on a single schematic `tree` (`sch_screen.cpp:2066-2250`). Returns only changed items.
pub(super) fn rewrite_sheet_variants(
    tree: &Sexpr,
    action: SheetVariantRewrite<'_>,
) -> Vec<Sexpr> {
    let mut changed = Vec::new();
    for item in tree.items().iter().skip(1) {
        if !is_variant_owner(item) {
            continue;
        }
        let mut next = item.clone();
        let mut dirty = false;
        for child in next.items_mut().iter_mut().skip(1) {
            if child.key() != "instances" {
                continue;
            }
            for project in child.items_mut().iter_mut().skip(1) {
                if project.key() != "project" {
                    continue;
                }
                for path in project.items_mut().iter_mut().skip(1) {
                    if path.key() != "path" {
                        continue;
                    }
                    match action {
                        SheetVariantRewrite::Delete(target) => {
                            let before = path.items().len();
                            path.items_mut().retain(|n| !variant_has_name(n, target));
                            if path.items().len() != before {
                                dirty = true;
                            }
                        }
                        SheetVariantRewrite::Rename { old, new } => {
                            for v in path.items_mut().iter_mut().skip(1) {
                                if variant_has_name(v, old) {
                                    v.set(list("name", [quote(new)]));
                                    dirty = true;
                                }
                            }
                        }
                        SheetVariantRewrite::Copy { source, new } => {
                            let already = path.items().iter().any(|n| variant_has_name(n, new));
                            if !already
                                && let Some(src) = path
                                    .items()
                                    .iter()
                                    .find(|n| variant_has_name(n, source))
                                    .cloned()
                            {
                                let mut copy = src;
                                copy.set(list("name", [quote(new)]));
                                path.items_mut().push(copy);
                                dirty = true;
                            }
                        }
                    }
                }
            }
        }
        if dirty {
            changed.push(next);
        }
    }
    changed
}

/// State held by `Form` while a variant management modal is open.
#[derive(Clone, Debug, Default)]
pub(super) struct VariantManageForm {
    pub op: VariantOp,
    pub root: PathBuf,
    pub variants: BTreeMap<String, String>,
}

impl Form {
    pub(super) fn lay_out_variant_manage(&mut self, data: VariantManageForm) {
        let names: Vec<String> = data.variants.keys().cloned().collect();
        match data.op {
            VariantOp::Add => {
                self.text(NEW_NAME, String::new());
                self.active = 0;
            }
            VariantOp::Remove => {
                self.fields
                    .push(Field::new(VARIANT_PICK, Value::One(names, 0)));
                self.active = 0;
            }
            VariantOp::EditDescription => {
                let first_desc = names
                    .first()
                    .and_then(|n| data.variants.get(n))
                    .cloned()
                    .unwrap_or_default();
                self.fields
                    .push(Field::new(VARIANT_PICK, Value::One(names, 0)));
                self.text(DESCRIPTION, first_desc);
                self.active = 1;
            }
            VariantOp::Rename => {
                let first = names.first().cloned().unwrap_or_default();
                self.fields
                    .push(Field::new(VARIANT_PICK, Value::One(names, 0)));
                self.text(NEW_NAME, first);
                self.active = 1;
            }
            VariantOp::Copy => {
                let default_copy = names
                    .first()
                    .map(|n| format!("{n}_copy"))
                    .unwrap_or_default();
                self.fields
                    .push(Field::new(VARIANT_PICK, Value::One(names, 0)));
                self.text(NEW_NAME, default_copy);
                self.active = 1;
            }
        }
        self.variant_manage = data;
    }

    pub(super) fn variant_manage_said(&self) -> Result<String, String> {
        let data = &self.variant_manage;
        match data.op {
            VariantOp::Add => {
                let name = validate_variant_name(self.typed(NEW_NAME)?, &data.variants, None)?;
                Ok(format!("Add design variant '{name}'"))
            }
            VariantOp::Remove => {
                let chosen = self
                    .chosen(VARIANT_PICK)
                    .ok_or_else(|| "Select a variant to remove.".to_owned())?;
                Ok(format!(
                    "Remove design variant '{chosen}' and its sheet overrides"
                ))
            }
            VariantOp::EditDescription => {
                let chosen = self
                    .chosen(VARIANT_PICK)
                    .ok_or_else(|| "Select a variant to edit.".to_owned())?;
                let desc = self.typed(DESCRIPTION)?.trim();
                if desc.is_empty() {
                    Ok(format!("Clear description for variant '{chosen}'"))
                } else {
                    Ok(format!("Set description for variant '{chosen}'"))
                }
            }
            VariantOp::Rename => {
                let old = self
                    .chosen(VARIANT_PICK)
                    .ok_or_else(|| "Select a variant to rename.".to_owned())?;
                let raw = self.typed(NEW_NAME)?.trim();
                if raw == old {
                    return Ok(format!("Keep variant name '{old}' unchanged"));
                }
                let new = validate_variant_name(raw, &data.variants, Some(old))?;
                Ok(format!("Rename design variant '{old}' to '{new}'"))
            }
            VariantOp::Copy => {
                let src = self
                    .chosen(VARIANT_PICK)
                    .ok_or_else(|| "Select a variant to copy.".to_owned())?;
                let new = validate_variant_name(self.typed(NEW_NAME)?, &data.variants, None)?;
                Ok(format!("Copy design variant '{src}' to '{new}'"))
            }
        }
    }
}

impl KicadBloodPane {
    fn live_schematic_sheets(&mut self, form_path: &Path) -> Result<Vec<(PathBuf, Sexpr)>, String> {
        if self.hierarchy.tree.is_some() {
            self.reread_tree()?;
            self.sheets_now()
        } else {
            let sheet = self.sheet()?;
            let text = sheet.doc.text()?;
            let parsed = sexpr::parse(&text)
                .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
            Ok(vec![(form_path.to_owned(), parsed)])
        }
    }

    pub(in crate::editors::pane) fn open_variant_manage(&mut self, op: VariantOp) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Design variant actions are only available in schematics.".into());
        }
        let doc_path = self.sheet()?.doc.path().to_owned();
        let revision = self.sheet()?.doc.revision();
        let root = self
            .hierarchy
            .tree
            .as_ref()
            .map(|t| t.root_file.clone())
            .unwrap_or_else(|| doc_path.clone());

        let project = project_of(&root)?;
        let sheets = self.live_schematic_sheets(&doc_path)?;
        let variants = merged_variants(&project, &sheets);

        if op != VariantOp::Add && variants.is_empty() {
            let msg = match op {
                VariantOp::EditDescription => "No design variants to edit.",
                VariantOp::Remove => "No design variants to remove.",
                VariantOp::Rename => "No variants to rename.",
                VariantOp::Copy => "No variants to copy.",
                VariantOp::Add => unreachable!(),
            };
            return Err(msg.into());
        }

        let mut form = Form::new(Kind::VariantManage(op), doc_path, revision);
        form.lay_out_variant_manage(VariantManageForm { op, root, variants });
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    /// Roll back a just-committed `on_sheets` step on every file in `files` when the subsequent
    /// `.kicad_pro` write fails, leaving both files and undo history unchanged.
    fn rollback_variant_sheets(&mut self, files: &[PathBuf], why: String) -> String {
        let mut msg = why;
        for file in files {
            let undone = self
                .open_schematics()
                .find(|s| is_file(file, s.doc.path()))
                .map(|s| s.doc.take_back().and_then(|_| s.refresh()));
            if let Some(Err(e)) = undone {
                msg = format!("{msg}, but {} could not be put back: {e}", file.display());
            }
        }
        let _ = self.refresh(EditorMode::Schematic);
        msg
    }

    pub(super) fn apply_variant_manage(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let data = form.variant_manage.clone();
        let form_path = form.path.clone();
        let picked = form.chosen(VARIANT_PICK).map(str::to_owned);
        let name_input = form.typed(NEW_NAME).ok().map(str::to_owned);
        let desc_input = form.typed(DESCRIPTION).ok().map(str::to_owned);
        if self.sheet()?.doc.path() != form_path {
            return Err("Another sheet is open now. Close this and open it again.".into());
        }

        let _turn = crate::engine::person_turn();
        let sheets = self.live_schematic_sheets(&form_path)?;
        let live_project = project_of(&data.root)?;
        let expected_proj = read_project_variants(&live_project);
        let live_variants = merged_variants(&live_project, &sheets);

        match data.op {
            VariantOp::Add => {
                let raw = name_input.as_deref().unwrap_or_default();
                let name = validate_variant_name(raw, &live_variants, None)?;
                change_project(&data.root, |project| {
                    update_project_variants_checked(project, &expected_proj, |v| {
                        for k in live_variants.keys() {
                            v.entry(k.clone()).or_default();
                        }
                        validate_variant_name(&name, v, None)?;
                        v.insert(name.clone(), String::new());
                        Ok(())
                    })
                })?;
                crate::engine::agents::set_current_variant_for_path(
                    &data.root,
                    1,
                    Some(&name),
                )?;
                self.message = Some(format!("Added design variant '{name}'"));
            }
            VariantOp::EditDescription => {
                let target = picked.ok_or("Select a variant to edit.")?;
                if !live_variants.contains_key(&target) {
                    return Err(format!("Variant '{target}' no longer exists."));
                }
                let desc = desc_input.as_deref().unwrap_or_default().trim().to_owned();
                change_project(&data.root, |project| {
                    update_project_variants_checked(project, &expected_proj, |v| {
                        for (k, d) in &live_variants {
                            v.entry(k.clone()).or_insert_with(|| d.clone());
                        }
                        v.insert(target.clone(), desc.clone());
                        Ok(())
                    })
                })?;
                self.message = Some(format!("Updated description for variant '{target}'"));
            }
            VariantOp::Remove => {
                let target = picked.ok_or("Select a variant to remove.")?;
                if !live_variants.contains_key(&target) {
                    return Err(format!("Variant '{target}' no longer exists."));
                }
                let was_active =
                    crate::engine::agents::current_variant_for_path(&data.root, 1)?
                        .as_deref()
                        == Some(target.as_str());
                let mut edits: HashMap<PathBuf, Vec<Sexpr>> = HashMap::new();
                for (file, tree) in &sheets {
                    let changed = rewrite_sheet_variants(tree, SheetVariantRewrite::Delete(&target));
                    if !changed.is_empty() {
                        edits.insert(file.clone(), changed);
                    }
                }
                let files: Vec<PathBuf> = edits.keys().cloned().collect();
                if !files.is_empty() {
                    self.on_sheets(&files, |file, doc| {
                        doc.rewrite("Delete Variant", &edits[file])
                    })?;
                }
                if let Err(e) = change_project(&data.root, |project| {
                    update_project_variants_checked(project, &expected_proj, |v| {
                        v.remove(&target);
                        Ok(())
                    })
                }) {
                    return Err(if files.is_empty() {
                        e
                    } else {
                        self.rollback_variant_sheets(&files, e)
                    });
                }
                if was_active {
                    crate::engine::agents::set_current_variant_for_path(&data.root, 1, None)?;
                }
                self.message = Some(format!("Removed design variant '{target}'"));
            }
            VariantOp::Rename => {
                let old = picked.ok_or("Select a variant to rename.")?;
                if !live_variants.contains_key(&old) {
                    return Err(format!("Variant '{old}' no longer exists."));
                }
                let raw = name_input.as_deref().unwrap_or_default().trim();
                if raw == old {
                    self.message = Some(format!("Variant '{old}' unchanged"));
                    return Ok(());
                }
                let new = validate_variant_name(raw, &live_variants, Some(&old))?;
                let was_active =
                    crate::engine::agents::current_variant_for_path(&data.root, 1)?
                        .as_deref()
                        == Some(old.as_str());
                let mut edits: HashMap<PathBuf, Vec<Sexpr>> = HashMap::new();
                for (file, tree) in &sheets {
                    let changed = rewrite_sheet_variants(
                        tree,
                        SheetVariantRewrite::Rename { old: &old, new: &new },
                    );
                    if !changed.is_empty() {
                        edits.insert(file.clone(), changed);
                    }
                }
                let files: Vec<PathBuf> = edits.keys().cloned().collect();
                if !files.is_empty() {
                    self.on_sheets(&files, |file, doc| {
                        doc.rewrite("Rename Variant", &edits[file])
                    })?;
                }
                if let Err(e) = change_project(&data.root, |project| {
                    update_project_variants_checked(project, &expected_proj, |v| {
                        validate_variant_name(&new, v, Some(&old))?;
                        let desc = v
                            .remove(&old)
                            .or_else(|| live_variants.get(&old).cloned())
                            .unwrap_or_default();
                        v.insert(new.clone(), desc);
                        Ok(())
                    })
                }) {
                    return Err(if files.is_empty() {
                        e
                    } else {
                        self.rollback_variant_sheets(&files, e)
                    });
                }
                if was_active {
                    crate::engine::agents::set_current_variant_for_path(
                        &data.root,
                        1,
                        Some(&new),
                    )?;
                }
                self.message = Some(format!("Renamed design variant '{old}' to '{new}'"));
            }
            VariantOp::Copy => {
                let source = picked.ok_or("Select a variant to copy.")?;
                if !live_variants.contains_key(&source) {
                    return Err(format!("Variant '{source}' no longer exists."));
                }
                let raw = name_input.as_deref().unwrap_or_default();
                let new = validate_variant_name(raw, &live_variants, None)?;
                let mut edits: HashMap<PathBuf, Vec<Sexpr>> = HashMap::new();
                for (file, tree) in &sheets {
                    let changed = rewrite_sheet_variants(
                        tree,
                        SheetVariantRewrite::Copy { source: &source, new: &new },
                    );
                    if !changed.is_empty() {
                        edits.insert(file.clone(), changed);
                    }
                }
                let files: Vec<PathBuf> = edits.keys().cloned().collect();
                if !files.is_empty() {
                    self.on_sheets(&files, |file, doc| {
                        doc.rewrite("Copy Variant", &edits[file])
                    })?;
                }
                if let Err(e) = change_project(&data.root, |project| {
                    update_project_variants_checked(project, &expected_proj, |v| {
                        validate_variant_name(&new, v, None)?;
                        let desc = v
                            .get(&source)
                            .cloned()
                            .or_else(|| live_variants.get(&source).cloned())
                            .unwrap_or_default();
                        v.insert(new.clone(), desc);
                        Ok(())
                    })
                }) {
                    return Err(if files.is_empty() {
                        e
                    } else {
                        self.rollback_variant_sheets(&files, e)
                    });
                }
                crate::engine::agents::set_current_variant_for_path(
                    &data.root,
                    1,
                    Some(&new),
                )?;
                self.message = Some(format!("Copied design variant '{source}' to '{new}'"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn validates_variant_names_case_insensitively_and_allows_case_only_rename() {
        let mut existing = BTreeMap::new();
        existing.insert("Prod".to_owned(), "Production".to_owned());

        assert_eq!(
            validate_variant_name("   ", &existing, None).unwrap_err(),
            "Variant name cannot be empty."
        );
        assert_eq!(
            validate_variant_name("<DEFAULT>", &existing, None).unwrap_err(),
            "'<default>' is a reserved variant name."
        );
        assert_eq!(
            validate_variant_name("prod", &existing, None).unwrap_err(),
            "Variant 'Prod' already exists."
        );
        // Case-only rename excluding self is allowed.
        assert_eq!(
            validate_variant_name("prod", &existing, Some("Prod")).unwrap(),
            "prod"
        );
        assert_eq!(
            validate_variant_name(" Proto ", &existing, None).unwrap(),
            "Proto"
        );
    }

    #[test]
    fn project_variants_omit_empty_descriptions_and_round_trip() {
        let mut project = json!({ "meta": { "version": 4 } });
        let mut map = BTreeMap::new();
        map.insert("Prod".to_owned(), String::new());
        map.insert("Proto".to_owned(), "Lab build".to_owned());
        write_project_variants(&mut project, &map);
        assert_eq!(
            project["schematic"]["variants"],
            json!([
                { "name": "Prod" },
                { "name": "Proto", "description": "Lab build" }
            ])
        );
        assert_eq!(read_project_variants(&project), map);
    }

    #[test]
    fn rewrites_symbol_sheet_and_rule_area_variants_for_copy_rename_and_delete() {
        let tree = sexpr::parse(
            r#"(kicad_sch (uuid "root")
                (symbol (lib_id "Device:R") (uuid "s1")
                    (instances (project "p" (path "/root"
                        (reference "R1")
                        (variant (name "Prod") (dnp yes))))))
                (sheet (uuid "sh1")
                    (instances (project "p" (path "/root"
                        (page "2")
                        (variant (name "Prod") (dnp yes))))))
                (rule_area (uuid "ra1")
                    (instances (project "p" (path "/root"
                        (variant (name "Prod") (dnp yes))))))
                (symbol (lib_id "Device:C") (uuid "s2")
                    (instances (project "p" (path "/root" (reference "C1")))))
            )"#,
        )
        .unwrap();

        // 1. Copy Prod -> Proto touches symbol, sheet, rule_area (3 items), leaves s2 untouched.
        let copied = rewrite_sheet_variants(
            &tree,
            SheetVariantRewrite::Copy { source: "Prod", new: "Proto" },
        );
        assert_eq!(copied.len(), 3);
        for item in &copied {
            let path = item.at(&["instances", "project", "path"]).unwrap();
            let names: Vec<String> = path
                .all("variant")
                .filter_map(|v| v.get("name").map(|n| n.arg(0)))
                .collect();
            assert_eq!(names, vec!["Prod", "Proto"]);
        }

        // 2. Rename Prod -> Release updates all 3 items.
        let renamed = rewrite_sheet_variants(
            &tree,
            SheetVariantRewrite::Rename { old: "Prod", new: "Release" },
        );
        assert_eq!(renamed.len(), 3);
        for item in &renamed {
            let path = item.at(&["instances", "project", "path"]).unwrap();
            let names: Vec<String> = path
                .all("variant")
                .filter_map(|v| v.get("name").map(|n| n.arg(0)))
                .collect();
            assert_eq!(names, vec!["Release"]);
        }

        // 3. Delete Prod removes (variant (name "Prod") ...) from all 3 items.
        let deleted = rewrite_sheet_variants(&tree, SheetVariantRewrite::Delete("Prod"));
        assert_eq!(deleted.len(), 3);
        for item in &deleted {
            let path = item.at(&["instances", "project", "path"]).unwrap();
            assert_eq!(path.all("variant").count(), 0);
        }
    }

    #[test]
    fn concurrent_project_variant_insertion_is_rejected_without_overwriting() {
        let mut expected = BTreeMap::new();
        expected.insert("Prod".to_owned(), "Production".to_owned());

        // Another program inserts QA with its own description between validation and write.
        let mut project = json!({
            "schematic": {
                "variants": [
                    { "name": "Prod", "description": "Production" },
                    { "name": "QA", "description": "External QA" }
                ]
            }
        });
        let err = update_project_variants_checked(&mut project, &expected, |v| {
            v.insert("QA".to_owned(), "Overwritten".to_owned());
            Ok(())
        })
        .unwrap_err();
        assert!(err.contains("changed meanwhile"));
        assert_eq!(
            read_project_variants(&project).get("QA").map(String::as_str),
            Some("External QA")
        );
    }
}
