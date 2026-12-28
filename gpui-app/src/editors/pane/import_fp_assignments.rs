//! KiCad's Import Footprint Assignments (`eeschema.EditorControl.importFPAssignments`,
//! `assign_footprints.cpp:118-243`).
use super::*;
use crate::editors::sexpr::{self, Sexpr, atom, list, num, quote};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

const VISIBILITY_FIELD: &str = "Footprint field visibility";
const VIS_KEEP: &str = "Keep existing footprint field visibility";
const VIS_SHOW: &str = "Show all footprint fields";
const VIS_HIDE: &str = "Hide all footprint fields";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum FootprintVisibility {
    #[default]
    Keep,
    ShowAll,
    HideAll,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ImportFpAssignmentsForm {
    pub files: Vec<(PathBuf, Sexpr)>,
    pub paths_by_file: HashMap<PathBuf, Vec<String>>,
    pub cmp_path: PathBuf,
    pub assignments: Vec<(String, String)>,
    pub project: Option<String>,
}

/// Result of planning `ImportFPAssignments` across one or more schematic sheets.
#[derive(Clone, Debug, Default)]
pub(super) struct ImportFpHierarchyPlan {
    pub edits_by_file: HashMap<PathBuf, Vec<Sexpr>>,
    pub updated_symbols: usize,
    pub matched_symbols: usize,
    pub unmatched_refs: usize,
}

/// Parse a KiCad `.cmp` component-to-footprint link file (`assign_footprints.cpp:142-178`).
///
/// Each `BeginCmp` .. `EndCmp` block extracts `Reference = ...;` and `IdModule = ...;`.
/// Preserves file order so later duplicate references win when applied.
pub(super) fn parse_cmp_assignments(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut saw_block = false;
    let mut in_block = false;
    let mut reference = String::new();
    let mut footprint = String::new();

    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if !in_block {
            if line.starts_with("BeginCmp") {
                saw_block = true;
                in_block = true;
                reference.clear();
                footprint.clear();
            }
            continue;
        }
        if line.starts_with("EndCmp") {
            in_block = false;
            if !reference.is_empty() {
                out.push((std::mem::take(&mut reference), std::mem::take(&mut footprint)));
            }
            continue;
        }
        let Some((_, after_eq)) = line.split_once('=') else {
            continue;
        };
        let value = match after_eq.rsplit_once(';') {
            Some((before_semi, _)) => before_semi.trim(),
            None => "",
        };
        if line.starts_with("Reference") {
            reference = value.to_owned();
        } else if line.starts_with("IdModule") {
            footprint = value.to_owned();
        }
    }

    if !saw_block {
        return Err("No component assignments (BeginCmp ... EndCmp) found in .cmp file.".into());
    }
    Ok(out)
}

fn norm_sheet_path(p: &str) -> &str {
    let trimmed = p.trim_end_matches('/');
    if trimmed.is_empty() && p.starts_with('/') {
        "/"
    } else {
        trimmed
    }
}

fn prop_indices(p: &Sexpr) -> Option<(usize, usize)> {
    if p.key() != "property" {
        return None;
    }
    let shifted = matches!(p.items().get(1), Some(Sexpr::Atom(a)) if a == "private");
    Some(if shifted { (1, 2) } else { (0, 1) })
}

fn is_lib_symbol_power(lib_id: &str, defs: &HashMap<String, &Sexpr>) -> bool {
    let lib_prefix = lib_id.split_once(':').map(|(l, _)| l);
    let mut cur_key = lib_id.to_owned();
    let mut visited: HashSet<String> = HashSet::new();
    while visited.insert(cur_key.clone()) {
        let Some(&def) = defs.get(&cur_key) else {
            break;
        };
        if def.get("power").is_some() {
            return true;
        }
        let Some(ext) = def.get("extends") else {
            break;
        };
        let parent = ext.arg(0);
        if parent.is_empty() {
            break;
        }
        cur_key = if parent.contains(':') {
            parent
        } else if let Some(prefix) = lib_prefix {
            format!("{prefix}:{parent}")
        } else {
            parent
        };
    }
    false
}

/// Collect all composed references for `sym` across `allowed_paths` (or all instance paths for
/// `project` when `allowed_paths` is empty), falling back to `(property "Reference" ...)`.
fn symbol_references_for_sheet(
    sym: &Sexpr,
    project: Option<&str>,
    allowed_paths: &[String],
) -> Vec<String> {
    let mut refs: Vec<String> = Vec::new();
    if let Some(inst) = sym.get("instances") {
        let proj_filter = project.filter(|p| !p.is_empty());
        let allowed_norm: Vec<&str> = allowed_paths
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| norm_sheet_path(s))
            .collect();

        let mut all_entries: Vec<(String, String, String)> = Vec::new();
        for proj in inst.all("project") {
            let pname = proj.arg(0);
            for path in proj.all("path") {
                let pstr = path.arg(0);
                if let Some(r) = path.get("reference").map(|r| r.arg(0))
                    && !r.is_empty()
                {
                    all_entries.push((pname.clone(), pstr, r));
                }
            }
        }
        if !allowed_norm.is_empty() {
            all_entries.retain(|e| allowed_norm.contains(&norm_sheet_path(&e.1)));
        }
        if let Some(pf) = proj_filter
            && all_entries.iter().any(|e| e.0 == pf)
        {
            all_entries.retain(|e| e.0 == pf);
        }
        for (_, _, r) in all_entries {
            if !refs.contains(&r) {
                refs.push(r);
            }
        }
    }
    if refs.is_empty()
        && let Some(prop_ref) = sym
            .all("property")
            .find_map(|p| {
                let (ki, vi) = prop_indices(p)?;
                p.arg(ki).eq_ignore_ascii_case("Reference").then(|| p.arg(vi))
            })
            .filter(|r| !r.is_empty())
    {
        refs.push(prop_ref);
    }
    refs
}

/// Apply forced visibility to a `(property ...)` node.
///
/// KiCad's parser (`sch_io_kicad_sexpr_parser.cpp:2916-2923`) reads both direct `(hide ...)`
/// on the property and `(hide ...)` / bare `hide` inside `(effects ...)` in file order, so
/// forced visibility clears both before writing one definitive `(effects ... (hide yes))`
/// when hiding (or leaving neither when showing). `Keep` leaves the property untouched.
fn set_property_visibility(prop: &mut Sexpr, vis: FootprintVisibility) {
    if vis == FootprintVisibility::Keep {
        return;
    }
    let Some((_, val_idx)) = prop_indices(prop) else {
        return;
    };
    let header_len = val_idx + 2;
    let show = vis == FootprintVisibility::ShowAll;

    // 1. Strip any direct `(hide ...)` or bare `hide` children after the property key/value.
    let items = prop.items_mut();
    let mut i = header_len;
    while i < items.len() {
        let is_direct_hide = match &items[i] {
            Sexpr::Atom(a) => a == "hide",
            Sexpr::List(_) => items[i].key() == "hide",
            _ => false,
        };
        if is_direct_hide {
            items.remove(i);
        } else {
            i += 1;
        }
    }

    // 2. Strip `(hide ...)` / bare `hide` inside `(effects ...)` and write definitive `(hide yes)` if hiding.
    if let Some(effects) = prop.get_mut("effects") {
        effects.items_mut().retain(|item| match item {
            Sexpr::Atom(a) => a != "hide",
            Sexpr::List(_) => item.key() != "hide",
            _ => true,
        });
        if !show {
            effects.items_mut().push(list("hide", [atom("yes")]));
        }
    } else if !show {
        prop.items_mut()
            .push(list("effects", [list("hide", [atom("yes")])]));
    }
}

/// Plan `(symbol ...)` rewrites for `ImportFPAssignments` on a single schematic tree.
///
/// Applies matching `.cmp` entries in file order (matching `assign_footprints.cpp:178-193`),
/// skipping power symbols (`SYMBOL_FILTER_NON_POWER`) and updating every matching unit.
pub(super) fn plan_import_fp_assignments_sheet(
    tree: &Sexpr,
    assignments: &[(String, String)],
    visibility: FootprintVisibility,
    project: Option<&str>,
    allowed_paths: &[String],
    matched_refs: &mut HashSet<String>,
) -> (Vec<Sexpr>, usize) {
    let mut lib_defs: HashMap<String, &Sexpr> = HashMap::new();
    if let Some(lib_syms) = tree.get("lib_symbols") {
        for def in lib_syms.all("symbol") {
            lib_defs.insert(def.arg(0), def);
        }
    }

    let mut changed: Vec<Sexpr> = Vec::new();
    let mut matched_symbols = 0usize;

    for sym in tree.all("symbol") {
        let lib_id = sym.get("lib_id").map(|l| l.arg(0)).unwrap_or_default();
        if !lib_id.is_empty() && is_lib_symbol_power(&lib_id, &lib_defs) {
            continue;
        }
        let refs = symbol_references_for_sheet(sym, project, allowed_paths);
        let non_power_refs: Vec<&str> = refs
            .iter()
            .map(String::as_str)
            .filter(|r| !r.starts_with('#'))
            .collect();
        if non_power_refs.is_empty() {
            continue;
        }

        // Apply matching `.cmp` entries in file order so the last matching assignment wins
        // (matching `assign_footprints.cpp:178-193`, including multi-path shared sub-sheets).
        let mut winning_fp: Option<&str> = None;
        for (cmp_ref, cmp_fp) in assignments {
            if non_power_refs.contains(&cmp_ref.as_str()) {
                matched_refs.insert(cmp_ref.clone());
                winning_fp = Some(cmp_fp.as_str());
            }
        }
        let Some(new_fp) = winning_fp else {
            continue;
        };
        matched_symbols += 1;

        let mut updated = sym.clone();
        let mut found_prop = false;
        for child in updated.items_mut().iter_mut().skip(1) {
            if let Some((ki, vi)) = prop_indices(child)
                && child.arg(ki).eq_ignore_ascii_case("Footprint")
            {
                if let Some(slot) = child.items_mut().get_mut(vi + 1) {
                    *slot = quote(new_fp);
                }
                set_property_visibility(child, visibility);
                found_prop = true;
                break;
            }
        }
        if !found_prop {
            let mut effects_children = vec![list("font", [list("size", [num(1.27), num(1.27)])])];
            if visibility != FootprintVisibility::ShowAll {
                effects_children.push(list("hide", [atom("yes")]));
            }
            updated.items_mut().push(list(
                "property",
                [
                    quote("Footprint"),
                    quote(new_fp),
                    list("at", [num(0.0), num(0.0), num(0.0)]),
                    list("effects", effects_children),
                ],
            ));
        }

        if updated != *sym {
            changed.push(updated);
        }
    }

    (changed, matched_symbols)
}

/// Plan `ImportFPAssignments` across every sheet file in the hierarchy (`assign_footprints.cpp:128`).
pub(super) fn plan_import_fp_assignments_hierarchy(
    files: &[(PathBuf, Sexpr)],
    assignments: &[(String, String)],
    visibility: FootprintVisibility,
    project: Option<&str>,
    paths_by_file: &HashMap<PathBuf, Vec<String>>,
) -> ImportFpHierarchyPlan {
    let mut plan = ImportFpHierarchyPlan::default();
    let mut matched_refs: HashSet<String> = HashSet::new();

    for (file, tree) in files {
        let allowed = paths_by_file
            .get(file)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let (items, matched) = plan_import_fp_assignments_sheet(
            tree,
            assignments,
            visibility,
            project,
            allowed,
            &mut matched_refs,
        );
        plan.matched_symbols += matched;
        if !items.is_empty() {
            plan.updated_symbols += items.len();
            plan.edits_by_file.insert(file.clone(), items);
        }
    }

    let unique_cmp_refs: HashSet<&str> = assignments
        .iter()
        .map(|(r, _)| r.as_str())
        .filter(|r| !r.starts_with('#'))
        .collect();
    plan.unmatched_refs = unique_cmp_refs
        .iter()
        .filter(|&&r| !matched_refs.contains(r))
        .count();
    plan
}

impl Form {
    pub(super) fn lay_out_import_fp_assignments(&mut self, data: ImportFpAssignmentsForm) {
        self.import_fp = data;
        self.fields = vec![Field::new(
            VISIBILITY_FIELD,
            Value::One(
                vec![VIS_KEEP.into(), VIS_SHOW.into(), VIS_HIDE.into()],
                0,
            ),
        )];
        self.active = 0;
    }

    pub(super) fn import_fp_visibility(&self) -> FootprintVisibility {
        self.fields
            .iter()
            .find(|f| f.name == VISIBILITY_FIELD)
            .map(|f| match &f.value {
                Value::One(_, 1) => FootprintVisibility::ShowAll,
                Value::One(_, 2) => FootprintVisibility::HideAll,
                _ => FootprintVisibility::Keep,
            })
            .unwrap_or(FootprintVisibility::Keep)
    }
}

impl KicadBloodPane {
    pub(in super::super) fn open_import_fp_assignments(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err(
                "Import Footprint Assignments is only available in the Schematic Editor.".into(),
            );
        }
        let sheet = self.sheet()?;
        let doc_path = sheet.doc.path().to_owned();
        let revision = sheet.doc.revision();
        let files = self.sheets_now()?;
        let project = self
            .hierarchy
            .tree
            .as_ref()
            .and_then(|t| t.root_file.file_stem().and_then(|s| s.to_str()))
            .or_else(|| doc_path.file_stem().and_then(|s| s.to_str()))
            .map(ToOwned::to_owned);
        let mut paths_by_file: HashMap<PathBuf, Vec<String>> = HashMap::new();
        if let Some(tree) = self.hierarchy.tree.as_ref() {
            for (file, _) in &files {
                let paths: Vec<String> = tree
                    .find_by_file(file)
                    .into_iter()
                    .map(|n| tree.kicad_instance_path(n))
                    .filter(|p| !p.is_empty())
                    .collect();
                if !paths.is_empty() {
                    paths_by_file.insert(file.clone(), paths);
                }
            }
        }

        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Load Symbol Footprint Link File (.cmp)".into()),
        });
        cx.spawn(async move |this, cx| {
            let choice = prompt
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = this.update(cx, |this, cx| {
                match choice {
                    Ok(Some(paths)) => {
                        let Some(cmp_path) = paths.into_iter().next() else {
                            return;
                        };
                        match std::fs::read_to_string(&cmp_path)
                            .map_err(|e| format!("Failed to open '{}': {e}", cmp_path.display()))
                            .and_then(|text| parse_cmp_assignments(&text))
                        {
                            Ok(assignments) => {
                                let mut form =
                                    Form::new(Kind::ImportFpAssignments, doc_path, revision);
                                form.lay_out_import_fp_assignments(ImportFpAssignmentsForm {
                                    files,
                                    paths_by_file,
                                    cmp_path,
                                    assignments,
                                    project,
                                });
                                form.settle();
                                this.bulk = Some(form);
                            }
                            Err(e) => this.message = Some(e),
                        }
                    }
                    Ok(None) => return,
                    Err(e) => this.message = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }

    pub(super) fn apply_import_fp_assignments(&mut self) -> Result<(), String> {
        let files = self.sheets_now()?;
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let visibility = form.import_fp_visibility();
        let data = form.import_fp.clone();
        if files != data.files {
            return Err(
                "The schematic changed while Import Footprint Assignments was open. Reopen it."
                    .into(),
            );
        }

        let plan = plan_import_fp_assignments_hierarchy(
            &files,
            &data.assignments,
            visibility,
            data.project.as_deref(),
            &data.paths_by_file,
        );
        let unmatched_note = if plan.unmatched_refs > 0 {
            format!(" ({} in .cmp not found)", plan.unmatched_refs)
        } else {
            String::new()
        };
        if plan.edits_by_file.is_empty() {
            self.message = Some(if plan.matched_symbols == 0 {
                format!(
                    "No matching symbols found across {}{unmatched_note}.",
                    counted(files.len(), "sheet")
                )
            } else {
                format!(
                    "All {} matched already have those footprint assignments{unmatched_note}.",
                    counted(plan.matched_symbols, "symbol")
                )
            });
            return Ok(());
        }

        let names: Vec<PathBuf> = files
            .into_iter()
            .map(|(p, _)| p)
            .filter(|p| plan.edits_by_file.contains_key(p))
            .collect();
        let sheet_count = names.len();
        self.on_sheets(&names, |file, doc| {
            doc.rewrite_without(
                "Import Footprint Assignments",
                &plan.edits_by_file[file],
                &[],
            )
        })?;
        self.message = Some(format!(
            "Updated footprint assignments on {} across {} from {}{unmatched_note}",
            counted(plan.updated_symbols, "symbol"),
            counted(sheet_count, "sheet"),
            data.cmp_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(".cmp")
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    const SAMPLE_CMP: &str = r#"Cmp-Mod V01 Created by KiCad

BeginCmp
TimeStamp = /11111111-1111-1111-1111-111111111111;
Path = /11111111-1111-1111-1111-111111111111;
Reference = R1;
ValeurCmp = 10k;
IdModule  = Resistor_SMD:R_0603_1608Metric;
EndCmp

BeginCmp
Reference = U1;
IdModule  = Package_SO:SOIC-8_3.9x4.9mm_P1.27mm;
EndCmp

BeginCmp
Reference = #PWR01;
IdModule  = ShouldNotApply:Power;
EndCmp

BeginCmp
Reference = R1;
IdModule  = Resistor_SMD:R_0402_1005Metric;
EndCmp
"#;

    const SAMPLE_SCH: &str = r##"(kicad_sch
        (version 20250114)
        (lib_symbols
            (symbol "Device:R"
                (property "Reference" "R")
            )
            (symbol "Amplifier:DualOpAmp"
                (property "Reference" "U")
            )
            (symbol "power:GND"
                (power)
                (property "Reference" "#PWR")
            )
        )
        (symbol (lib_id "Device:R") (at 10 10 0) (unit 1) (uuid "a1")
            (property "Reference" "R1" (at 10 8 0) (effects (font (size 1.27 1.27))))
            (property "Footprint" "Resistor_SMD:R_0805" (at 10 12 0) (effects (font (size 1.27 1.27)) (hide yes)))
        )
        (symbol (lib_id "Amplifier:DualOpAmp") (at 30 10 0) (unit 1) (uuid "u1a")
            (property "Reference" "U1" (at 30 8 0) (effects (font (size 1.27 1.27))))
            (property "Footprint" "" (at 30 12 0) (effects (font (size 1.27 1.27)) hide))
        )
        (symbol (lib_id "Amplifier:DualOpAmp") (at 50 10 0) (unit 2) (uuid "u1b")
            (property "Reference" "U1" (at 50 8 0) (effects (font (size 1.27 1.27))))
            (property "Footprint" "" (at 50 12 0) (effects (font (size 1.27 1.27)) (hide yes)))
        )
        (symbol (lib_id "power:GND") (at 70 10 0) (unit 1) (uuid "p1")
            (property "Reference" "#PWR01" (at 70 8 0) (effects (font (size 1.27 1.27))))
            (property "Footprint" "" (at 70 12 0) (effects (font (size 1.27 1.27)) (hide yes)))
        )
    )"##;

    #[test]
    fn parses_cmp_blocks_and_refuses_empty_file() {
        let parsed = parse_cmp_assignments(SAMPLE_CMP).unwrap();
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[0], ("R1".into(), "Resistor_SMD:R_0603_1608Metric".into()));
        assert_eq!(parsed[3], ("R1".into(), "Resistor_SMD:R_0402_1005Metric".into()));
        assert!(parse_cmp_assignments("not a cmp file").is_err());
    }

    #[test]
    fn updates_all_units_skips_power_and_clears_direct_and_effects_hide() {
        let assignments = parse_cmp_assignments(SAMPLE_CMP).unwrap();
        let tree = sexpr::parse(SAMPLE_SCH).unwrap();
        let mut matched_refs = HashSet::new();

        // Keep visibility: updates R1 (last entry R_0402 wins) and BOTH U1 units, skips #PWR01.
        let (changed, matched) = plan_import_fp_assignments_sheet(
            &tree,
            &assignments,
            FootprintVisibility::Keep,
            None,
            &[],
            &mut matched_refs,
        );
        assert_eq!(matched, 3);
        assert_eq!(changed.len(), 3);
        let r1 = changed.iter().find(|s| s.get("uuid").unwrap().arg(0) == "a1").unwrap();
        let r1_fp = r1.all("property").find(|p| p.arg(0) == "Footprint").unwrap();
        assert_eq!(r1_fp.arg(1), "Resistor_SMD:R_0402_1005Metric");
        assert!(r1_fp.get("effects").unwrap().get("hide").is_some());

        // Direct `(hide yes)` with unchanged footprint "A" + ShowAll -> clears direct hide.
        let direct_hide_yes = sexpr::parse(
            r#"(kicad_sch (version 20250114)
                (lib_symbols (symbol "Device:R" (property "Reference" "R")))
                (symbol (lib_id "Device:R") (at 0 0 0) (unit 1) (uuid "d1")
                    (property "Reference" "R1" (at 0 0 0))
                    (property "Footprint" "A" (at 0 0 0) (effects (font (size 1 1))) (hide yes))
                )
            )"#,
        )
        .unwrap();
        let same_a = vec![("R1".into(), "A".into())];
        // Keep leaves direct (hide yes) untouched -> 0 changes.
        let (keep_c, keep_m) = plan_import_fp_assignments_sheet(
            &direct_hide_yes,
            &same_a,
            FootprintVisibility::Keep,
            None,
            &[],
            &mut HashSet::new(),
        );
        assert_eq!((keep_c.len(), keep_m), (0, 1));
        // ShowAll clears direct (hide yes) -> 1 update, no direct or effects hide.
        let (show_c, _) = plan_import_fp_assignments_sheet(
            &direct_hide_yes,
            &same_a,
            FootprintVisibility::ShowAll,
            None,
            &[],
            &mut HashSet::new(),
        );
        assert_eq!(show_c.len(), 1);
        let fp = show_c[0].all("property").find(|p| p.arg(0) == "Footprint").unwrap();
        assert!(fp.get("hide").is_none());
        assert!(fp.get("effects").unwrap().get("hide").is_none());

        // Direct `(hide no)` with unchanged footprint "A" + HideAll -> strips `(hide no)`, sets `(effects ... (hide yes))`.
        let direct_hide_no = sexpr::parse(
            r#"(kicad_sch (version 20250114)
                (lib_symbols (symbol "Device:R" (property "Reference" "R")))
                (symbol (lib_id "Device:R") (at 0 0 0) (unit 1) (uuid "d2")
                    (property "Reference" "R1" (at 0 0 0))
                    (property "Footprint" "A" (at 0 0 0) (effects (font (size 1 1))) (hide no))
                )
            )"#,
        )
        .unwrap();
        let (hide_c, _) = plan_import_fp_assignments_sheet(
            &direct_hide_no,
            &same_a,
            FootprintVisibility::HideAll,
            None,
            &[],
            &mut HashSet::new(),
        );
        assert_eq!(hide_c.len(), 1);
        let fp = hide_c[0].all("property").find(|p| p.arg(0) == "Footprint").unwrap();
        assert!(fp.get("hide").is_none());
        assert_eq!(fp.get("effects").unwrap().get("hide").unwrap().arg(0), "yes");
    }

    #[test]
    fn updates_whole_hierarchy_including_shared_subsheet_and_counts_unmatched() {
        let root_path = PathBuf::from("root.kicad_sch");
        let child_path = PathBuf::from("child.kicad_sch");
        let root_tree = sexpr::parse(
            r#"(kicad_sch (version 20250114)
                (lib_symbols (symbol "Device:R" (property "Reference" "R")))
                (symbol (lib_id "Device:R") (at 0 0 0) (unit 1) (uuid "r1")
                    (property "Reference" "R1" (at 0 0 0))
                    (property "Footprint" "" (at 0 0 0))
                )
            )"#,
        )
        .unwrap();
        let child_tree = sexpr::parse(
            r#"(kicad_sch (version 20250114)
                (lib_symbols (symbol "Device:R" (property "Reference" "R")))
                (symbol (lib_id "Device:R") (at 0 0 0) (unit 1) (uuid "c1")
                    (property "Reference" "R?" (at 0 0 0))
                    (property "Footprint" "" (at 0 0 0))
                    (instances
                        (project "proj"
                            (path "/root/A" (reference "R101") (unit 1))
                            (path "/root/B" (reference "R201") (unit 1))
                        )
                    )
                )
            )"#,
        )
        .unwrap();
        let files = vec![(root_path.clone(), root_tree), (child_path.clone(), child_tree)];
        let mut paths_by_file = HashMap::new();
        paths_by_file.insert(root_path.clone(), vec!["/root".into()]);
        paths_by_file.insert(
            child_path.clone(),
            vec!["/root/A".into(), "/root/B".into()],
        );
        let assignments = vec![
            ("R1".into(), "Resistor_SMD:R_0603".into()),
            ("R201".into(), "Resistor_SMD:R_0402".into()),
            ("R999".into(), "Resistor_SMD:R_0805".into()),
        ];

        let plan = plan_import_fp_assignments_hierarchy(
            &files,
            &assignments,
            FootprintVisibility::Keep,
            Some("proj"),
            &paths_by_file,
        );
        assert_eq!(plan.updated_symbols, 2);
        assert_eq!(plan.matched_symbols, 2);
        assert_eq!(plan.edits_by_file.len(), 2);
        assert_eq!(plan.unmatched_refs, 1);
    }
}
