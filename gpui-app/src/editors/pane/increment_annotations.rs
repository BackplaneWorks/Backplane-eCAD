//! KiCad's Increment Annotations (`eeschema.EditorControl.incrementAnnotations`):
//! increments symbol reference designators matching the start reference's prefix
//! and `>= start_num` by `1..=64` on the current sheet instance or across all
//! sheets in one undo step (`sch_editor_control.cpp:3492-3547`).
use super::*;
use crate::editors::board_setup::project_of;
use crate::editors::sexpr::{self, Sexpr, atom, list, quote};
use crate::engine::reference_unit;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

const START_REF: &str = "Start reference designator";
const INCREMENT_BY: &str = "Increment by";
const SCOPE: &str = "Scope";
const CURRENT_SHEET: &str = "Current sheet only";
const ALL_SHEETS: &str = "All sheets";

/// KiCad `SCH_REFERENCE::IsSplitNeeded()` + `SCH_REFERENCE::Split()` + `atoi(GetRefNumber())`
/// (`sch_reference_list.cpp:1251-1310`, `sch_reference_list.h:209-215`).
///
/// Returns `Some((prefix, number))` when `raw` ends in `'?'` (threshold `0`) or an ASCII digit.
pub(super) fn split_reference(raw: &str) -> Option<(String, i64)> {
    let last = raw.chars().last()?;
    if last != '?' && !last.is_ascii_digit() {
        return None;
    }
    if last == '?' {
        return Some((raw[..raw.len() - 1].to_owned(), 0));
    }
    let bytes = raw.as_bytes();
    let mut ll = bytes.len() as isize - 1;
    while ll >= 0 {
        let b = bytes[ll as usize];
        if b <= b' ' || b.is_ascii_digit() {
            ll -= 1;
        } else {
            let split_at = (ll + 1) as usize;
            let num_str = &raw[split_at..];
            let num = if num_str.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                let digits: String = num_str.chars().take_while(char::is_ascii_digit).collect();
                digits.parse::<i64>().unwrap_or(0)
            } else {
                0
            };
            return Some((raw[..split_at].to_owned(), num));
        }
    }
    // All characters were digits or spaces (matches `SCH_REFERENCE::Split` leaving `m_numRefStr` empty).
    Some((raw.to_owned(), 0))
}

/// Resolve a library symbol's unit count from `tree`'s `(lib_symbols ...)`, preferring
/// `(lib_name ...)` over `(lib_id ...)` and following `(extends ...)` chains with cycle protection.
fn symbol_unit_count(tree: &Sexpr, sym: &Sexpr) -> usize {
    let Some(lib_syms) = tree.get("lib_symbols") else {
        return 1;
    };
    let lib_name = sym.get("lib_name").map(|n| n.arg(0)).unwrap_or_default();
    let lib_id = sym.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
    let start = if !lib_name.is_empty() { lib_name } else { lib_id.clone() };
    if start.is_empty() {
        return 1;
    }
    let fallback_ns = start
        .split_once(':')
        .or_else(|| lib_id.split_once(':'))
        .map(|(l, _)| l.to_owned());
    let defs: HashMap<String, &Sexpr> = lib_syms
        .all("symbol")
        .map(|s| (s.arg(0), s))
        .collect();

    let mut units: HashSet<u32> = HashSet::new();
    let mut visited: HashSet<String> = HashSet::new();
    let mut cur = start;
    while visited.insert(cur.clone()) {
        let Some(&def) = defs.get(&cur) else {
            break;
        };
        for sub in def.all("symbol") {
            let sub_name = sub.arg(0);
            let mut parts = sub_name.rsplitn(3, '_');
            let _style = parts.next();
            if let Some(u_str) = parts.next()
                && let Ok(u) = u_str.parse::<u32>()
                && u > 0
            {
                units.insert(u);
            }
        }
        let Some(ext) = def.get("extends").map(|n| n.arg(0)) else {
            break;
        };
        if ext.is_empty() {
            break;
        }
        if ext.contains(':') {
            if defs.contains_key(&ext) {
                cur = ext;
            } else {
                break;
            }
        } else if let Some(lib_prefix) = cur
            .split_once(':')
            .map(|(l, _)| l)
            .or(fallback_ns.as_deref())
        {
            let qualified = format!("{lib_prefix}:{ext}");
            if defs.contains_key(&qualified) {
                cur = qualified;
            } else if defs.contains_key(&ext) {
                cur = ext;
            } else {
                break;
            }
        } else if defs.contains_key(&ext) {
            cur = ext;
        } else {
            break;
        }
    }
    units.len().max(1)
}

fn prop_reference(sym: &Sexpr) -> String {
    sym.all("property")
        .find(|p| p.arg(0) == "Reference")
        .map(|p| p.arg(1))
        .unwrap_or_default()
}

fn sym_base_unit(sym: &Sexpr) -> u32 {
    sym.get("unit")
        .and_then(|u| u.arg(0).parse::<u32>().ok())
        .unwrap_or(1)
}

/// Set `(reference "<new_ref>")` on `(instances (project "<project>" (path "<path>" ...)))`,
/// matching paths with trailing `'/'` trimmed (as `instances::place` does) and creating missing
/// containers when needed while preserving `(unit ...)` and other fields.
fn set_instance_reference(sym: &mut Sexpr, project: &str, path: &str, new_ref: &str, unit: u32) {
    fn trim_path(p: &str) -> &str {
        p.trim_end_matches('/')
    }
    let unit_str = unit.to_string();
    let instances_idx = sym.items().iter().position(|n| n.key() == "instances");
    if instances_idx.is_none() {
        let path_node = list(
            "path",
            [
                quote(path),
                list("reference", [quote(new_ref)]),
                list("unit", [atom(&unit_str)]),
            ],
        );
        let proj_node = list("project", [quote(project), path_node]);
        sym.items_mut().push(list("instances", [proj_node]));
        return;
    }
    let instances = &mut sym.items_mut()[instances_idx.unwrap()];
    let proj_idx = instances
        .items()
        .iter()
        .position(|n| n.key() == "project" && n.arg(0) == project);
    let proj = if let Some(idx) = proj_idx {
        &mut instances.items_mut()[idx]
    } else {
        let path_node = list(
            "path",
            [
                quote(path),
                list("reference", [quote(new_ref)]),
                list("unit", [atom(&unit_str)]),
            ],
        );
        instances
            .items_mut()
            .push(list("project", [quote(project), path_node]));
        return;
    };
    let path_idx = proj
        .items()
        .iter()
        .position(|n| n.key() == "path" && trim_path(&n.arg(0)) == trim_path(path));
    if let Some(idx) = path_idx {
        let path_node = &mut proj.items_mut()[idx];
        path_node.set(list("reference", [quote(new_ref)]));
    } else {
        proj.items_mut().push(list(
            "path",
            [
                quote(path),
                list("reference", [quote(new_ref)]),
                list("unit", [atom(&unit_str)]),
            ],
        ));
    }
}

fn set_property_reference(sym: &mut Sexpr, new_ref: &str) {
    if let Some(prop) = sym
        .items_mut()
        .iter_mut()
        .find(|n| n.key() == "property" && n.arg(0) == "Reference")
        && let Some(val) = prop.items_mut().get_mut(2)
    {
        *val = quote(new_ref);
    }
}

/// Plan symbol reference increments on a single schematic `tree`.
///
/// - `screen_paths`: every hierarchical instance path of this screen in the project (at least one).
/// - `target_paths`: the subset of `screen_paths` in scope (one path for `"Current sheet only"`,
///   or all `screen_paths` for `"All sheets"`).
/// - `reused_sheet_suffixes`: `schematic.annotation.reused_sheet_suffixes` from `.kicad_pro`.
///
/// Computes all updates from the **initial** references before applying any mutation so a shared
/// base under `All sheets` + `reused_sheet_suffixes=true` is never incremented twice.
/// Returns `(changed_symbols, updated_instance_count)`.
pub(super) fn plan_increment_sheet(
    tree: &Sexpr,
    project: &str,
    screen_paths: &[String],
    target_paths: &[String],
    start_prefix: &str,
    start_num: i64,
    increment: i64,
    reused_sheet_suffixes: bool,
) -> (Vec<Sexpr>, usize) {
    let mut changed_symbols = Vec::new();
    let mut updated_instances = 0usize;

    for sym in tree.all("symbol") {
        // Skip library definitions (only placed schematic symbols have `(lib_id ...)`).
        if sym.get("lib_id").is_none() {
            continue;
        }
        let unit_count = symbol_unit_count(tree, sym);
        let base_ref = prop_reference(sym);
        let base_unit = sym_base_unit(sym);
        let had_instances = sym.get("instances").is_some();

        // Snapshot initial (ref, unit) for every copy of this screen BEFORE mutating anything.
        let initial: Vec<(String, String, u32)> = screen_paths
            .iter()
            .map(|p| {
                let (r, u) = reference_unit(sym, project, Some(p))
                    .map(|(r, u)| (r, u.unwrap_or(base_unit)))
                    .unwrap_or_else(|| (base_ref.clone(), base_unit));
                (p.clone(), r, u)
            })
            .collect();

        // Compute updates strictly from `initial` (matches `SCH_SYMBOL::SetUserRef` propagation).
        let mut updates: BTreeMap<String, (String, u32)> = BTreeMap::new();
        for target in target_paths {
            let Some((_, orig_ref, orig_unit)) = initial.iter().find(|(p, _, _)| p == target) else {
                continue;
            };
            let Some((prefix, num)) = split_reference(orig_ref) else {
                continue;
            };
            if prefix != start_prefix || num < start_num {
                continue;
            }
            let new_ref = format!("{prefix}{}", num + increment);
            updates.insert(target.clone(), (new_ref.clone(), *orig_unit));

            if reused_sheet_suffixes && screen_paths.len() > 1 {
                // `sch_symbol.cpp:1762-1788`: propagate to all copies of the same screen unless
                // `GetUnitCount() > 1` and ANY copy selects a different unit.
                let any_different_unit = unit_count > 1
                    && initial
                        .iter()
                        .any(|(p, _, u)| p != target && *u != *orig_unit);
                if !any_different_unit {
                    for (other_path, _, other_unit) in &initial {
                        if other_path != target {
                            updates.insert(other_path.clone(), (new_ref.clone(), *other_unit));
                        }
                    }
                }
            }
        }

        if updates.is_empty() {
            continue;
        }

        let mut next_sym = sym.clone();
        for (path, (new_ref, unit)) in &updates {
            if had_instances || screen_paths.len() > 1 {
                set_instance_reference(&mut next_sym, project, path, new_ref, *unit);
            }
        }
        // Keep base `(property "Reference" ...)` in sync for single-copy screens or when every
        // copy received the same reference (e.g. reused_sheet_suffixes propagation).
        if screen_paths.len() <= 1 || updates.len() == screen_paths.len() {
            if let Some((_, (first_ref, _))) = updates.iter().next() {
                set_property_reference(&mut next_sym, first_ref);
            }
        }

        updated_instances += updates.len();
        changed_symbols.push(next_sym);
    }

    (changed_symbols, updated_instances)
}

fn parse_increment_args(start_raw: &str, inc_raw: &str) -> Result<(String, i64, i64), String> {
    let start = start_raw.trim();
    if start.is_empty() {
        return Err("Enter a start reference designator (e.g. R10).".into());
    }
    let Some((prefix, start_num)) = split_reference(start) else {
        return Err("Start reference must end in a number or '?' (e.g. R10 or R?).".into());
    };
    let inc = inc_raw
        .trim()
        .parse::<i64>()
        .map_err(|_| "Increment must be a whole number from 1 to 64.".to_owned())?;
    if !(1..=64).contains(&inc) {
        return Err("Increment must be between 1 and 64.".into());
    }
    Ok((prefix, start_num, inc))
}

impl Form {
    pub(super) fn lay_out_increment_annotations(&mut self) {
        self.text(START_REF, String::new());
        self.text(INCREMENT_BY, "1".to_owned());
        self.fields.push(Field::new(
            SCOPE,
            Value::One(vec![CURRENT_SHEET.into(), ALL_SHEETS.into()], 0),
        ));
        self.active = 0;
    }

    pub(super) fn increment_annotations_said(&self) -> Result<String, String> {
        let (prefix, start_num, inc) =
            parse_increment_args(self.typed(START_REF)?, self.typed(INCREMENT_BY)?)?;
        let all = self.chosen(SCOPE) == Some(ALL_SHEETS);
        let where_text = if all { "all sheets" } else { "the current sheet" };
        Ok(format!(
            "Increment {prefix}{start_num}+ by {inc} on {where_text}"
        ))
    }
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn open_increment_annotations(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Increment Annotations is only available in schematics.".into());
        }
        let sheet = self.sheet()?;
        let mut form = Form::new(
            Kind::IncrementAnnotations,
            sheet.doc.path().to_owned(),
            sheet.doc.revision(),
        );
        form.lay_out_increment_annotations();
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_increment_annotations(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let (prefix, start_num, inc) =
            parse_increment_args(form.typed(START_REF)?, form.typed(INCREMENT_BY)?)?;
        let all_sheets = form.chosen(SCOPE) == Some(ALL_SHEETS);
        let form_path = form.path.clone();
        if self.sheet()?.doc.path() != form_path {
            return Err("Another sheet is open now. Close this and open it again.".into());
        }

        let _turn = crate::engine::person_turn();
        let root = self
            .hierarchy
            .tree
            .as_ref()
            .map(|t| t.root_file.clone())
            .unwrap_or_else(|| form_path.clone());
        let project_name = root
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_owned();
        let reused_sheet_suffixes = project_of(&root)
            .ok()
            .and_then(|p| p["schematic"]["annotation"]["reused_sheet_suffixes"].as_bool())
            .unwrap_or(false);

        // Gather live sheets and their hierarchical instance paths.
        let mut screen_paths_by_file: HashMap<PathBuf, Vec<String>> = HashMap::new();
        let sheets: Vec<(PathBuf, Sexpr)> = if self.hierarchy.tree.is_some() {
            self.reread_tree()?;
            let live = self.sheets_now()?;
            if let Some(tree) = &self.hierarchy.tree {
                for node in &tree.nodes {
                    screen_paths_by_file
                        .entry(node.file.clone())
                        .or_default()
                        .push(tree.kicad_instance_path(node));
                }
            }
            live
        } else {
            let sheet = self.sheet()?;
            let text = sheet.doc.text()?;
            let parsed = sexpr::parse(&text)
                .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
            let root_uuid = parsed.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
            screen_paths_by_file.insert(form_path.clone(), vec![format!("/{root_uuid}")]);
            vec![(form_path.clone(), parsed)]
        };

        let active_kicad_path: Option<String> = self
            .hierarchy
            .tree
            .as_ref()
            .and_then(|t| t.find_by_path(&self.hierarchy.active_path).map(|n| t.kicad_instance_path(n)));

        let mut edits: HashMap<PathBuf, Vec<Sexpr>> = HashMap::new();
        let mut total_instances = 0usize;
        for (file, tree) in &sheets {
            let screen_paths = screen_paths_by_file
                .get(file)
                .cloned()
                .unwrap_or_else(|| {
                    let u = tree.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
                    vec![format!("/{u}")]
                });
            let target_paths: Vec<String> = if all_sheets {
                screen_paths.clone()
            } else {
                if !is_file(file, &form_path) {
                    continue;
                }
                match &active_kicad_path {
                    Some(kp) if screen_paths.contains(kp) => vec![kp.clone()],
                    _ => screen_paths.first().cloned().into_iter().collect(),
                }
            };
            let (changed, count) = plan_increment_sheet(
                tree,
                &project_name,
                &screen_paths,
                &target_paths,
                &prefix,
                start_num,
                inc,
                reused_sheet_suffixes,
            );
            if !changed.is_empty() {
                total_instances += count;
                edits.insert(file.clone(), changed);
            }
        }

        if edits.is_empty() {
            self.message = Some(format!(
                "No references matched {prefix}{start_num}+"
            ));
            return Ok(());
        }

        let files: Vec<PathBuf> = edits.keys().cloned().collect();
        self.on_sheets(&files, |file, doc| {
            doc.rewrite("Increment Annotations", &edits[file])
        })?;
        let s = |n: usize| if n == 1 { "" } else { "s" };
        self.message = Some(format!(
            "Incremented {total_instances} reference{} by {inc} on {} sheet{}",
            s(total_instances),
            files.len(),
            s(files.len()),
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn split_reference_matches_kicad_rules() {
        assert_eq!(split_reference("R009"), Some(("R".into(), 9)));
        assert_eq!(split_reference("r009"), Some(("r".into(), 9)));
        assert_eq!(split_reference("R?"), Some(("R".into(), 0)));
        assert_eq!(split_reference("#PWR01"), Some(("#PWR".into(), 1)));
        assert_eq!(split_reference("IC100"), Some(("IC".into(), 100)));
        assert_eq!(split_reference("R"), None);
        assert_eq!(split_reference(""), None);
    }

    #[test]
    fn start_r009_plus_2_gives_r11_leaves_lowercase_and_question_alone_and_includes_pwr() {
        let tree = sexpr::parse(
            r##"(kicad_sch (uuid "root")
                (symbol (lib_id "Device:R") (uuid "u1") (unit 1)
                    (property "Reference" "R009")
                    (instances (project "p" (path "/root" (reference "R009") (unit 1)))))
                (symbol (lib_id "Device:R") (uuid "u2") (unit 1)
                    (property "Reference" "r009")
                    (instances (project "p" (path "/root" (reference "r009") (unit 1)))))
                (symbol (lib_id "Device:R") (uuid "u3") (unit 1)
                    (property "Reference" "R?")
                    (instances (project "p" (path "/root" (reference "R?") (unit 1)))))
                (symbol (lib_id "power:GND") (uuid "u4") (unit 1)
                    (property "Reference" "#PWR01")
                    (instances (project "p" (path "/root" (reference "#PWR01") (unit 1)))))
            )"##,
        )
        .unwrap();

        let paths = vec!["/root".to_owned()];
        // Start R009, +2 -> R009 becomes R11; r009 and R? stay untouched.
        let (changed, count) = plan_increment_sheet(&tree, "p", &paths, &paths, "R", 9, 2, false);
        assert_eq!(count, 1);
        assert_eq!(changed.len(), 1);
        assert_eq!(reference_unit(&changed[0], "p", Some("/root")).unwrap().0, "R11");
        assert_eq!(prop_reference(&changed[0]), "R11");

        // Start R?, +2 -> threshold 0, so R009 -> R11 AND R? -> R2; r009 still untouched.
        let (changed_q, count_q) = plan_increment_sheet(&tree, "p", &paths, &paths, "R", 0, 2, false);
        assert_eq!(count_q, 2);
        let refs_q: Vec<String> = changed_q
            .iter()
            .map(|s| reference_unit(s, "p", Some("/root")).unwrap().0)
            .collect();
        assert_eq!(refs_q, vec!["R11", "R2"]);

        // SYMBOL_FILTER_ALL includes #PWR: start #PWR01, +2 -> #PWR3.
        let (changed_p, count_p) = plan_increment_sheet(&tree, "p", &paths, &paths, "#PWR", 1, 2, false);
        assert_eq!(count_p, 1);
        assert_eq!(reference_unit(&changed_p[0], "p", Some("/root")).unwrap().0, "#PWR3");
    }

    #[test]
    fn reused_sheet_suffixes_propagates_same_unit_blocks_mixed_unit_and_never_double_increments() {
        let tree = sexpr::parse(
            r#"(kicad_sch (uuid "child")
                (lib_symbols
                    (symbol "Device:R" (symbol "R_1_1"))
                    (symbol "Amp:Dual" (symbol "Dual_1_1") (symbol "Dual_2_1"))
                )
                (symbol (lib_id "Device:R") (uuid "r1") (unit 1)
                    (property "Reference" "R10")
                    (instances (project "p"
                        (path "/root/a" (reference "R10") (unit 1))
                        (path "/root/b" (reference "R10") (unit 1)))))
                (symbol (lib_id "Amp:Dual") (uuid "u1") (unit 1)
                    (property "Reference" "U10")
                    (instances (project "p"
                        (path "/root/a" (reference "U10") (unit 1))
                        (path "/root/b" (reference "U10") (unit 2)))))
            )"#,
        )
        .unwrap();

        let all_paths = vec!["/root/a".to_owned(), "/root/b".to_owned()];
        let only_a = vec!["/root/a".to_owned()];

        // 1. reused_sheet_suffixes = true, Current sheet only (/root/a):
        //    R10 (same unit 1 on both copies) propagates R12 to /root/b!
        let (r_cur, r_cnt) =
            plan_increment_sheet(&tree, "p", &all_paths, &only_a, "R", 10, 2, true);
        assert_eq!(r_cnt, 2);
        assert_eq!(reference_unit(&r_cur[0], "p", Some("/root/a")).unwrap().0, "R12");
        assert_eq!(reference_unit(&r_cur[0], "p", Some("/root/b")).unwrap().0, "R12");

        // 2. reused_sheet_suffixes = true, All sheets:
        //    Computed from initial refs, so R10 becomes R12 ONCE (NOT R14!).
        let (r_all, r_all_cnt) =
            plan_increment_sheet(&tree, "p", &all_paths, &all_paths, "R", 10, 2, true);
        assert_eq!(r_all_cnt, 2);
        assert_eq!(reference_unit(&r_all[0], "p", Some("/root/a")).unwrap().0, "R12");
        assert_eq!(reference_unit(&r_all[0], "p", Some("/root/b")).unwrap().0, "R12");

        // 3. reused_sheet_suffixes = true, Current sheet only (/root/a) on multi-unit U10
        //    where /root/a uses unit 1 and /root/b uses unit 2: /root/b MUST NOT follow!
        let (u_cur, u_cnt) =
            plan_increment_sheet(&tree, "p", &all_paths, &only_a, "U", 10, 2, true);
        assert_eq!(u_cnt, 1);
        assert_eq!(reference_unit(&u_cur[0], "p", Some("/root/a")).unwrap().0, "U12");
        assert_eq!(reference_unit(&u_cur[0], "p", Some("/root/b")).unwrap().0, "U10");

        // 4. reused_sheet_suffixes = false, Current sheet only (/root/a):
        //    R10 updates ONLY /root/a, leaving /root/b at R10.
        let (r_off, r_off_cnt) =
            plan_increment_sheet(&tree, "p", &all_paths, &only_a, "R", 10, 2, false);
        assert_eq!(r_off_cnt, 1);
        assert_eq!(reference_unit(&r_off[0], "p", Some("/root/a")).unwrap().0, "R12");
        assert_eq!(reference_unit(&r_off[0], "p", Some("/root/b")).unwrap().0, "R10");
    }

    #[test]
    fn resolves_lib_name_and_extends_for_unit_count_and_matches_trailing_slash_paths() {
        let tree = sexpr::parse(
            r#"(kicad_sch (uuid "child")
                (lib_symbols
                    (symbol "Lib:One" (symbol "One_1_1"))
                    (symbol "Lib:Two" (symbol "Two_1_1") (symbol "Two_2_1"))
                    (symbol "Lib:Sub" (extends "Two"))
                )
                (symbol (lib_id "Lib:One") (lib_name "Lib:Two") (uuid "u1") (unit 1)
                    (property "Reference" "U1")
                    (instances (project "p"
                        (path "/root/A/" (reference "U1") (unit 1))
                        (path "/root/B" (reference "U9") (unit 2)))))
                (symbol (lib_id "Lib:Sub") (uuid "u2") (unit 1)
                    (property "Reference" "Q1")
                    (instances (project "p"
                        (path "/root/A" (reference "Q1") (unit 1))
                        (path "/root/B" (reference "Q9") (unit 2)))))
            )"#,
        )
        .unwrap();

        let all_paths = vec!["/root/A".to_owned(), "/root/B".to_owned()];
        let only_a = vec!["/root/A".to_owned()];

        // 1. lib_name "Lib:Two" is multi-unit, so /root/B (unit 2) must NOT follow /root/A (unit 1).
        //    Also /root/A/ stored with trailing slash must be updated in place (still 2 paths, not 3!).
        let (changed, cnt) =
            plan_increment_sheet(&tree, "p", &all_paths, &only_a, "U", 1, 1, true);
        assert_eq!(cnt, 1);
        assert_eq!(reference_unit(&changed[0], "p", Some("/root/A")).unwrap().0, "U2");
        assert_eq!(reference_unit(&changed[0], "p", Some("/root/B")).unwrap().0, "U9");
        let path_count = changed[0]
            .at(&["instances", "project"])
            .unwrap()
            .all("path")
            .count();
        assert_eq!(path_count, 2);

        // 2. Derived "Lib:Sub" extending "Two" is also multi-unit, so /root/B (unit 2) does not follow.
        let (changed_q, cnt_q) =
            plan_increment_sheet(&tree, "p", &all_paths, &only_a, "Q", 1, 1, true);
        assert_eq!(cnt_q, 1);
        assert_eq!(reference_unit(&changed_q[0], "p", Some("/root/A")).unwrap().0, "Q2");
        assert_eq!(reference_unit(&changed_q[0], "p", Some("/root/B")).unwrap().0, "Q9");
    }

    #[test]
    fn bare_pasted_lib_name_alias_resolves_multi_unit_count_via_lib_id_namespace() {
        // Unrelated bare `(symbol "Base" ...)` must NOT shadow `Lib:Base` for either `MY_1` or `Lib:MY_1`.
        let tree = sexpr::parse(
            r#"(kicad_sch
                (lib_symbols
                    (symbol "Base"
                        (symbol "Base_1_1"))
                    (symbol "Lib:Base"
                        (symbol "Base_1_1")
                        (symbol "Base_2_1"))
                    (symbol "MY_1" (extends "Base"))
                    (symbol "Lib:MY_1" (extends "Base")))
                (symbol (lib_id "Lib:MY") (lib_name "MY_1") (unit 1))
                (symbol (lib_id "Lib:MY") (lib_name "Lib:MY_1") (unit 1)))"#,
        )
        .unwrap();
        for sym in tree.all("symbol") {
            assert_eq!(symbol_unit_count(&tree, sym), 2);
        }
    }
}
