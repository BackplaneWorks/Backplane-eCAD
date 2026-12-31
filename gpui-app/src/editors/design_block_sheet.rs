//! Step 2b: Place Design Block as a Hierarchical Sheet — file naming, recursion checks,
//! existing-file detection, fresh disk copy with rollback, and hierarchical label extraction.

use super::{
    design_block_io::DesignBlockEntry,
    design_block_write::load_fresh_with_stamp,
    sexpr::{self, Sexpr},
};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs::OpenOptions,
    io::Write,
    path::{Component, Path, PathBuf},
};

/// Normalize path lexically (`a/x/../b` -> `a/b`) without requiring the path to exist on disk.
pub fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir
                if matches!(out.components().next_back(), Some(Component::Normal(_))) =>
            {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// True when two paths refer to the same file (canonicalized if possible, else lexical).
pub fn same_path(a: &Path, b: &Path) -> bool {
    let la = lexical_normalize(a);
    let lb = lexical_normalize(b);
    if la == lb {
        return true;
    }
    match (std::fs::canonicalize(&la), std::fs::canonicalize(&lb)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

/// KiCad 17.4 `UniqueSheetName` (`eeschema/tools/sch_tool_utils.cpp:477`):
/// returns `base` if no existing sheet on the current screen matches (case-insensitive),
/// otherwise tries `base1`, `base2`, ...
pub fn unique_sheet_name(existing: &HashSet<String>, base: &str) -> String {
    let base = base.trim();
    let base = if base.is_empty() { "Sheet" } else { base };
    let lower: HashSet<String> = existing.iter().map(|s| s.to_lowercase()).collect();
    if !lower.contains(&base.to_lowercase()) {
        return base.to_string();
    }
    for n in 1..u32::MAX {
        let candidate = format!("{base}{n}");
        if !lower.contains(&candidate.to_lowercase()) {
            return candidate;
        }
    }
    base.to_string()
}

/// Default `Sheetfile` suggested by KiCad 17.4 (`sch_drawing_tools.cpp:2987-2990`):
/// `<stem>.kicad_sch` where `<stem>` is the design block's schematic filename stem.
pub fn default_sheet_file(entry: &DesignBlockEntry) -> String {
    let stem = entry
        .schematic
        .as_ref()
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&entry.name);
    format!("{stem}.kicad_sch")
}

/// Normalize and validate a user-entered sheet filename (KiCad stores forward slashes and
/// ensures the `.kicad_sch` extension).
pub fn normalize_sheet_file(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return Err("A sheet must have a valid file name.".into());
    }
    if trimmed.chars().any(|c| c.is_control() || c == '\0') {
        return Err("Sheet file name contains invalid control characters.".into());
    }
    if trimmed.ends_with('/') {
        return Err("A sheet must have a valid file name.".into());
    }
    if trimmed.contains("${") {
        // Ensure every `${` has a matching `}` with a non-empty variable name.
        let mut rest = trimmed.as_str();
        while let Some(idx) = rest.find("${") {
            let after = &rest[idx + 2..];
            let Some(close) = after.find('}') else {
                return Err("Sheet file name has an unclosed text variable (${...}).".into());
            };
            if after[..close].trim().is_empty() {
                return Err("Sheet file name has an empty text variable (${}).".into());
            }
            rest = &after[close + 1..];
        }
    }
    let with_ext = if trimmed.to_ascii_lowercase().ends_with(".kicad_sch") {
        trimmed
    } else {
        format!("{trimmed}.kicad_sch")
    };
    let file_name = Path::new(&with_ext)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let stem = file_name
        .strip_suffix(".kicad_sch")
        .or_else(|| {
            file_name
                .len()
                .checked_sub(".kicad_sch".len())
                .map(|i| &file_name[..i])
        })
        .unwrap_or("");
    if stem.is_empty() || stem == "." || stem == ".." {
        return Err("A sheet must have a valid file name.".into());
    }
    Ok(with_ext)
}

/// Resolve `rel_or_abs` against `current_sheet`'s parent directory.
pub fn resolve_sheet_path(current_sheet: &Path, rel_or_abs: &str) -> PathBuf {
    let p = Path::new(rel_or_abs);
    if p.is_absolute() {
        lexical_normalize(p)
    } else {
        let dir = current_sheet.parent().unwrap_or_else(|| Path::new(""));
        lexical_normalize(&dir.join(p))
    }
}

/// Resolve `rel_or_abs` against `current_sheet`'s parent directory after expanding KiCad text
/// variables (`${KIPRJMOD}`, project `text_variables`, environment variables) using
/// `ancestor_files`. Returns an error if any `${...}` variable remains unresolved.
pub fn resolve_sheet_path_with_vars(
    current_sheet: &Path,
    ancestor_files: &[PathBuf],
    rel_or_abs: &str,
) -> Result<PathBuf, String> {
    if !rel_or_abs.contains("${") {
        return Ok(resolve_sheet_path(current_sheet, rel_or_abs));
    }
    let paths = super::schematic_hierarchy::SheetPaths::for_ancestors(ancestor_files);
    let expanded = paths.resolve(rel_or_abs).replace('\\', "/");
    if expanded.contains("${") {
        return Err(format!(
            "Unresolved text variable in sheet file name '{rel_or_abs}'. Define it in Project Text Variables first."
        ));
    }
    let trimmed = expanded.trim();
    if trimmed.is_empty() || trimmed.ends_with('/') {
        return Err("A sheet must have a valid file name.".into());
    }
    Ok(resolve_sheet_path(current_sheet, trimmed))
}

/// Return the actual existing path on disk or in `hierarchy_files` that matches `target_path`
/// (including case-insensitive sibling match in its directory), preserving its real on-disk
/// spelling on both case-sensitive (Linux) and case-insensitive (NTFS/APFS) filesystems.
pub fn find_existing_sheet_file(target_path: &Path, hierarchy_files: &[PathBuf]) -> Option<PathBuf> {
    if let (Some(dir), Some(fname)) = (target_path.parent(), target_path.file_name()) {
        let want_exact = fname;
        let want_lower = fname.to_string_lossy().to_lowercase();
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut exact: Option<PathBuf> = None;
            let mut ci_matches: Vec<PathBuf> = Vec::new();
            for e in entries.flatten() {
                let name = e.file_name();
                if name == want_exact {
                    exact = Some(dir.join(&name));
                    break;
                }
                if name.to_string_lossy().to_lowercase() == want_lower {
                    ci_matches.push(dir.join(name));
                }
            }
            if let Some(found) = exact {
                return Some(found);
            }
            ci_matches.sort();
            if let Some(found) = ci_matches.into_iter().next() {
                return Some(found);
            }
        }
        if target_path.exists() {
            // On APFS (composed/decomposed Unicode accents like Café NFC vs NFD) or other
            // filesystem-level aliases, `target_path.exists()` can be true even when no listed
            // name matched by exact or lowercase comparison. Scan the directory for an entry
            // pointing to the same file (dev+ino on Unix, canonical path on Windows) so we return
            // its real on-disk spelling. If multiple hard links exist, prefer one whose ASCII
            // skeleton matches `fname`.
            if let Ok(entries) = std::fs::read_dir(dir) {
                let mut same_file_matches: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| dir.join(e.file_name()))
                    .filter(|p| super::design_block_write::same_dir(p, target_path))
                    .collect();
                if !same_file_matches.is_empty() {
                    let want_ascii: String = want_lower
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '.')
                        .collect();
                    same_file_matches.sort_by(|a, b| {
                        let score = |p: &Path| {
                            let s: String = p
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .to_lowercase()
                                .chars()
                                .filter(|c| c.is_ascii_alphanumeric() || *c == '.')
                                .collect();
                            s != want_ascii
                        };
                        score(a).cmp(&score(b)).then_with(|| a.cmp(b))
                    });
                    return Some(same_file_matches.remove(0));
                }
            }
            return Some(target_path.to_path_buf());
        }
        if let Some(h) = hierarchy_files.iter().find(|h| same_path(h, target_path)) {
            return Some(h.clone());
        }
        for h in hierarchy_files {
            if h.parent().is_some_and(|hp| same_path(hp, dir))
                && h.file_name()
                    .is_some_and(|hf| hf.to_string_lossy().to_lowercase() == want_lower)
            {
                return Some(h.clone());
            }
        }
        return None;
    }
    if target_path.exists() {
        return Some(target_path.to_path_buf());
    }
    hierarchy_files
        .iter()
        .find(|h| same_path(h, target_path))
        .cloned()
}

/// True if `target_path` already exists on disk (including case-insensitive sibling match in its
/// directory) OR is already referenced in `hierarchy_files`.
pub fn sheet_file_exists(target_path: &Path, hierarchy_files: &[PathBuf]) -> bool {
    find_existing_sheet_file(target_path, hierarchy_files).is_some()
}

/// Format `actual_path` relative to `current_sheet`'s parent directory (using `/` separators)
/// when it sits inside that directory tree, otherwise return its normalized string.
pub fn relative_sheet_spelling(current_sheet: &Path, actual_path: &Path) -> String {
    let base = lexical_normalize(current_sheet.parent().unwrap_or_else(|| Path::new("")));
    let actual = lexical_normalize(actual_path);
    if let Ok(rel) = actual.strip_prefix(&base) {
        let s = rel.to_string_lossy().replace('\\', "/");
        if !s.is_empty() {
            return s;
        }
    }
    actual.to_string_lossy().replace('\\', "/")
}

/// Collect `target_path` and every descendant sheet file reachable from it (canonicalized where
/// possible), used to check `unsaved_names` before committing/annotating.
pub fn collect_sheet_subtree_files(
    ancestor_files: &[PathBuf],
    target_path: &Path,
    open_texts: &HashMap<PathBuf, String>,
    initial_tree: Option<&Sexpr>,
) -> HashSet<PathBuf> {
    let paths = super::schematic_hierarchy::SheetPaths::for_ancestors(ancestor_files);
    let mut visited: Vec<PathBuf> = Vec::new();
    let mut out: HashSet<PathBuf> = HashSet::new();
    let mut stack: Vec<(PathBuf, Option<Sexpr>)> =
        vec![(lexical_normalize(target_path), initial_tree.cloned())];

    while let Some((file, pre_parsed)) = stack.pop() {
        if visited.iter().any(|v| same_path(v, &file)) {
            continue;
        }
        visited.push(file.clone());
        out.insert(std::fs::canonicalize(&file).unwrap_or_else(|_| file.clone()));

        let tree = match pre_parsed {
            Some(t) => t,
            None => {
                let text = open_texts
                    .iter()
                    .find(|(p, _)| same_path(p, &file))
                    .map(|(_, t)| t.clone())
                    .or_else(|| std::fs::read_to_string(&file).ok());
                let Some(text) = text else { continue };
                match sexpr::parse(&text) {
                    Ok(t) => t,
                    Err(_) => continue,
                }
            }
        };

        let dir = file.parent().unwrap_or_else(|| Path::new(""));
        for sh in tree.all("sheet") {
            let Some(sf) = sh.sheet_file() else { continue };
            let sf = paths.resolve(&sf);
            if sf.is_empty() {
                continue;
            }
            let child = if Path::new(&sf).is_absolute() {
                lexical_normalize(Path::new(&sf))
            } else {
                lexical_normalize(&dir.join(&sf))
            };
            stack.push((child, None));
        }
    }
    out
}

/// Choose the parent sheet's instance path when annotating a newly placed child sheet:
/// prefers the active copy shown on screen (`shown_copy`, then `active_instance`) so a parent
/// instantiated more than once annotates the active copy rather than the first matching node.
pub fn select_parent_instance_path(
    shown_copy: Option<&str>,
    active_instance: Option<&str>,
    fallback_first_match: Option<&str>,
    root_uuid: Option<&str>,
) -> String {
    shown_copy
        .filter(|s| !s.is_empty())
        .or_else(|| active_instance.filter(|s| !s.is_empty()))
        .or_else(|| fallback_first_match.filter(|s| !s.is_empty()))
        .map(str::to_owned)
        .unwrap_or_else(|| format!("/{}", root_uuid.unwrap_or_default()))
}

/// Write every `(path, new_text)` file on disk atomically and all-or-none, matching `Doc::annotate`:
/// each write stages a complete file beside `path` and renames it into place (`engine::write_atomic`),
/// so a failed write never truncates a live file, and every previously written file is put back.
pub fn write_files_all_or_none(files: &[(PathBuf, String)]) -> Result<usize, String> {
    let mut done: Vec<(&Path, Vec<u8>)> = Vec::with_capacity(files.len());
    for (path, new_text) in files {
        let wrote = std::fs::read(path)
            .and_then(|old| crate::engine::write_atomic(path, new_text.as_bytes()).map(|()| old));
        match wrote {
            Ok(old) => done.push((path.as_path(), old)),
            Err(e) => {
                let mut why = format!("Saving {}: {e}. Nothing was annotated", path.display());
                for (prev_path, old_bytes) in &done {
                    if let Err(re) = crate::engine::write_atomic(prev_path, old_bytes) {
                        why = format!(
                            "{why}, but {} could not be put back: {re}",
                            prev_path.display()
                        );
                    }
                }
                return Err(why);
            }
        }
    }
    Ok(done.len())
}

/// Suggest the first free filename `<stem>_1.kicad_sch`, `<stem>_2.kicad_sch`, ... in the same
/// folder as `requested` that does not exist on disk or in `hierarchy_files`.
pub fn suggest_free_sheet_file(
    current_sheet: &Path,
    hierarchy_files: &[PathBuf],
    requested: &str,
) -> String {
    suggest_free_sheet_file_with_vars(current_sheet, &[current_sheet.to_path_buf()], hierarchy_files, requested)
}

/// Suggest the first free filename `<stem>_1.kicad_sch`, `<stem>_2.kicad_sch`, ... preserving any
/// `${...}` text-variable prefix in `requested` while expanding variables to check disk existence.
pub fn suggest_free_sheet_file_with_vars(
    current_sheet: &Path,
    ancestor_files: &[PathBuf],
    hierarchy_files: &[PathBuf],
    requested: &str,
) -> String {
    let norm = normalize_sheet_file(requested).unwrap_or_else(|_| requested.to_string());
    let (prefix, fname) = match norm.rsplit_once('/') {
        Some((dir, f)) => (format!("{dir}/"), f),
        None => (String::new(), norm.as_str()),
    };
    let stem = fname
        .len()
        .checked_sub(".kicad_sch".len())
        .filter(|&i| fname[i..].eq_ignore_ascii_case(".kicad_sch"))
        .map(|i| &fname[..i])
        .unwrap_or(fname);
    for n in 1..u32::MAX {
        let candidate = format!("{prefix}{stem}_{n}.kicad_sch");
        let resolved = resolve_sheet_path_with_vars(current_sheet, ancestor_files, &candidate)
            .unwrap_or_else(|_| resolve_sheet_path(current_sheet, &candidate));
        if !sheet_file_exists(&resolved, hierarchy_files) {
            return candidate;
        }
    }
    format!("{prefix}{stem}_new.kicad_sch")
}

/// Check that placing/linking `target_path` (with optional parsed `root_sexpr`) on the current
/// sheet will not create a recursive sheet hierarchy with `ancestor_files` (which MUST include
/// the current sheet itself and all of its ancestors up to the root schematic) or within the
/// placed subtree itself (`A -> A`, `A -> B -> A`, `A -> B -> B`), while still allowing repeated
/// sibling instances of a valid child (`A -> [B, B]`).
pub fn check_sheet_recursion(
    target_path: &Path,
    ancestor_files: &[PathBuf],
    open_texts: &HashMap<PathBuf, String>,
    initial_tree: Option<&Sexpr>,
) -> Result<(), String> {
    let target_name = target_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("this file");
    if ancestor_files.iter().any(|a| same_path(a, target_path)) {
        return Err(format!(
            "Cannot link '{target_name}' here: it would create a recursive sheet hierarchy."
        ));
    }
    let paths = super::schematic_hierarchy::SheetPaths::for_ancestors(ancestor_files);
    let mut active: Vec<PathBuf> = ancestor_files.iter().map(|p| lexical_normalize(p)).collect();
    let mut completed: Vec<PathBuf> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn visit(
        file: PathBuf,
        pre_parsed: Option<Sexpr>,
        target_name: &str,
        paths: &super::schematic_hierarchy::SheetPaths,
        open_texts: &HashMap<PathBuf, String>,
        active: &mut Vec<PathBuf>,
        completed: &mut Vec<PathBuf>,
    ) -> Result<(), String> {
        if completed.iter().any(|v| same_path(v, &file)) {
            return Ok(());
        }
        active.push(file.clone());

        let tree = match pre_parsed {
            Some(t) => Some(t),
            None => open_texts
                .iter()
                .find(|(p, _)| same_path(p, &file))
                .map(|(_, t)| t.clone())
                .or_else(|| std::fs::read_to_string(&file).ok())
                .and_then(|text| sexpr::parse(&text).ok()),
        };

        if let Some(tree) = tree {
            let dir = file.parent().unwrap_or_else(|| Path::new(""));
            for sh in tree.all("sheet") {
                let Some(sf) = sh.sheet_file() else { continue };
                let sf = paths.resolve(&sf);
                if sf.is_empty() {
                    continue;
                }
                let child = if Path::new(&sf).is_absolute() {
                    lexical_normalize(Path::new(&sf))
                } else {
                    lexical_normalize(&dir.join(&sf))
                };
                if active.iter().any(|a| same_path(a, &child)) {
                    active.pop();
                    return Err(format!(
                        "Cannot link '{target_name}' here: child sheet '{sf}' creates a recursive sheet hierarchy."
                    ));
                }
                visit(child, None, target_name, paths, open_texts, active, completed)?;
            }
        }

        active.pop();
        completed.push(file);
        Ok(())
    }

    visit(
        lexical_normalize(target_path),
        initial_tree.cloned(),
        target_name,
        &paths,
        open_texts,
        &mut active,
        &mut completed,
    )
}

/// Inspect `target_path` (using `initial_tree` when provided, e.g. before writing a copied file)
/// and its reachable descendant sub-sheets, returning any child `Sheetfile` entries that cannot be
/// found or parsed as valid `(kicad_sch ...)` documents from the destination folder.
/// Matches KiCad 17.4's `SCH_IO_KICAD_SEXPR::loadHierarchy` partial-load warning without rewriting
/// sub-sheet paths.
pub fn find_missing_subsheets(
    target_path: &Path,
    ancestor_files: &[PathBuf],
    open_texts: &HashMap<PathBuf, String>,
    initial_tree: Option<&Sexpr>,
) -> Vec<String> {
    let paths = super::schematic_hierarchy::SheetPaths::for_ancestors(ancestor_files);
    let mut visited: Vec<PathBuf> = Vec::new();
    let mut missing_paths: Vec<PathBuf> = Vec::new();
    let mut missing: Vec<String> = Vec::new();

    let root_tree = match initial_tree {
        Some(t) => t.clone(),
        None => {
            let norm = lexical_normalize(target_path);
            let Some(text) = open_texts
                .iter()
                .find(|(p, _)| same_path(p, &norm))
                .map(|(_, t)| t.clone())
                .or_else(|| std::fs::read_to_string(&norm).ok())
            else {
                return missing;
            };
            let Ok(t) = sexpr::parse(&text) else {
                return missing;
            };
            t
        }
    };

    let mut queue: std::collections::VecDeque<(PathBuf, Sexpr)> =
        std::collections::VecDeque::from([(lexical_normalize(target_path), root_tree)]);

    while let Some((file, tree)) = queue.pop_front() {
        if visited.iter().any(|v| same_path(v, &file)) {
            continue;
        }
        visited.push(file.clone());

        let dir = file.parent().unwrap_or_else(|| Path::new(""));
        for sh in tree.all("sheet") {
            let Some(sf_raw) = sh.sheet_file() else {
                continue;
            };
            let sf = paths.resolve(&sf_raw);
            if sf.is_empty() {
                continue;
            }
            let child = if Path::new(&sf).is_absolute() {
                lexical_normalize(Path::new(&sf))
            } else {
                lexical_normalize(&dir.join(&sf))
            };
            if visited.iter().any(|v| same_path(v, &child)) {
                continue;
            }
            let text = open_texts
                .iter()
                .find(|(p, _)| same_path(p, &child))
                .map(|(_, t)| t.clone())
                .or_else(|| std::fs::read_to_string(&child).ok());
            match text {
                None => {
                    if !missing_paths.iter().any(|m| same_path(m, &child)) {
                        let shown = relative_sheet_spelling(target_path, &child);
                        missing_paths.push(child);
                        missing.push(shown);
                    }
                }
                Some(t) => match sexpr::parse(&t) {
                    Ok(child_tree) if child_tree.key() == "kicad_sch" => {
                        queue.push_back((child, child_tree));
                    }
                    _ => {
                        if !missing_paths.iter().any(|m| same_path(m, &child)) {
                            let shown = relative_sheet_spelling(target_path, &child);
                            missing_paths.push(child);
                            missing.push(format!("{shown} (invalid schematic)"));
                        }
                    }
                },
            }
        }
    }
    missing
}

/// Count how many direct `(sheet ...)` children of `root_tree` resolve to a readable, valid
/// `(kicad_sch ...)` at `target_path` (`linked`) vs are missing or unreadable (`missing`).
/// Used so status hints never claim a missing child sheet "stays linked".
pub fn count_direct_linked_and_missing_sheets(
    target_path: &Path,
    ancestor_files: &[PathBuf],
    open_texts: &HashMap<PathBuf, String>,
    root_tree: &Sexpr,
) -> (usize, usize) {
    let paths = super::schematic_hierarchy::SheetPaths::for_ancestors(ancestor_files);
    let dir = target_path.parent().unwrap_or_else(|| Path::new(""));
    let mut linked = 0usize;
    let mut missing = 0usize;
    for sh in root_tree.all("sheet") {
        let Some(sf_raw) = sh.sheet_file() else {
            missing += 1;
            continue;
        };
        let sf = paths.resolve(&sf_raw);
        if sf.is_empty() {
            missing += 1;
            continue;
        }
        let child = if Path::new(&sf).is_absolute() {
            lexical_normalize(Path::new(&sf))
        } else {
            lexical_normalize(&dir.join(&sf))
        };
        let text = open_texts
            .iter()
            .find(|(p, _)| same_path(p, &child))
            .map(|(_, t)| t.clone())
            .or_else(|| std::fs::read_to_string(&child).ok());
        match text.and_then(|t| sexpr::parse(&t).ok()) {
            Some(tree) if tree.key() == "kicad_sch" => linked += 1,
            _ => missing += 1,
        }
    }
    (linked, missing)
}

/// Extract unique `(name, shape)` pairs for every `hierarchical_label` in `tree`, sorted by name.
pub fn extract_hierarchical_labels(tree: &Sexpr) -> Vec<(String, String)> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out: Vec<(String, String)> = tree
        .all("hierarchical_label")
        .filter_map(|l| {
            let name = l.arg(0);
            if name.is_empty() || !seen.insert(name.clone()) {
                return None;
            }
            let shape = l
                .get("shape")
                .map(|s| s.arg(0))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "input".to_string());
            Some((name, shape))
        })
        .collect();
    out.sort();
    out
}

/// Result of preparing the child schematic file on disk (or linking an existing one) before
/// committing `Edit::SheetFromDesignBlock`.
#[derive(Clone, Debug)]
pub struct PreparedBlockSheet {
    pub target_path: PathBuf,
    /// `Some(path)` if THIS operation created the file on disk (must be deleted on rollback);
    /// `None` if linking to an already-existing file (never deleted on rollback).
    pub created_file: Option<PathBuf>,
    /// Hidden user fields from the design block JSON (`(name, value)`).
    pub fields: Vec<(String, String)>,
    /// Auto-placed sheet pins `(name, shape)` extracted from the child schematic's hierarchical labels.
    pub pins: Vec<(String, String)>,
    /// Normalized relative (or absolute) path to store in `(property "Sheetfile" ...)`.
    pub rel_file: String,
    /// Fresh block name & lib_id from the disk read.
    pub block_name: String,
    pub lib_id: String,
}

/// Prepare the child schematic file for Step 2b:
/// - Always reads `entry` fresh from disk with a verified stamp (`load_fresh_with_stamp`).
/// - Validates filename and checks recursion against `ancestor_files`.
/// - When `link_existing == true`: does NOT overwrite `target_path`; reads & validates existing
///   content, checks nested recursion, and extracts hierarchical labels.
/// - When `link_existing == false`: reads & validates the block's `.kicad_sch`, checks nested
///   recursion, extracts hierarchical labels, and writes `target_path` exclusively (`create_new`).
pub fn prepare_block_sheet_file(
    entry: &DesignBlockEntry,
    current_sheet: &Path,
    ancestor_files: &[PathBuf],
    open_texts: &HashMap<PathBuf, String>,
    raw_file: &str,
    link_existing: bool,
) -> Result<PreparedBlockSheet, String> {
    let rel_file = normalize_sheet_file(raw_file)?;
    let target_path = resolve_sheet_path_with_vars(current_sheet, ancestor_files, &rel_file)?;

    let is_plain_file = entry.lib_name.is_empty();
    let (block_name, lib_id, src_sch_opt, fields) = if is_plain_file {
        // Plain `drawSheetFromFile`: read the exact selected file directly with empty fields
        // and empty `lib_id` (never reloading a sibling `<stem>.json` as design-block metadata).
        (
            entry.name.clone(),
            String::new(),
            entry.schematic.clone(),
            Vec::new(),
        )
    } else {
        // Always read the block fresh from disk so fields and schematic path are never stale.
        let (fresh, _stamp) = load_fresh_with_stamp(entry)?;
        let fields: Vec<(String, String)> = fresh
            .fields
            .iter()
            .filter(|(k, _)| {
                let kt = k.trim();
                !kt.is_empty()
                    && !kt.eq_ignore_ascii_case("Sheetname")
                    && !kt.eq_ignore_ascii_case("Sheetfile")
            })
            .cloned()
            .collect();
        (fresh.name.clone(), fresh.lib_id(), fresh.schematic, fields)
    };

    if link_existing {
        let text = open_texts
            .iter()
            .find(|(p, _)| same_path(p, &target_path))
            .map(|(_, t)| t.clone())
            .map(Ok)
            .unwrap_or_else(|| {
                std::fs::read_to_string(&target_path)
                    .map_err(|e| format!("{}: {e}", target_path.display()))
            })?;
        let tree = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e}", target_path.display()))?;
        if tree.key() != "kicad_sch" {
            return Err(format!(
                "'{}' is not a valid KiCad schematic file.",
                target_path.display()
            ));
        }
        check_sheet_recursion(&target_path, ancestor_files, open_texts, Some(&tree))?;
        let pins = extract_hierarchical_labels(&tree);
        return Ok(PreparedBlockSheet {
            target_path,
            created_file: None,
            fields,
            pins,
            rel_file,
            block_name,
            lib_id,
        });
    }

    // Creating a new child schematic file from the source .kicad_sch.
    let src_sch = src_sch_opt
        .as_ref()
        .ok_or_else(|| "Design block has no schematic to place.".to_string())?;
    let src_bytes =
        std::fs::read(src_sch).map_err(|e| format!("{}: {e}", src_sch.display()))?;
    let src_text = std::str::from_utf8(&src_bytes)
        .map_err(|e| format!("{}: invalid UTF-8: {e}", src_sch.display()))?;
    let tree = sexpr::parse(src_text)
        .map_err(|e| format!("{}: {e}", src_sch.display()))?;
    if tree.key() != "kicad_sch" {
        return Err(format!(
            "'{}' is not a valid KiCad schematic file.",
            src_sch.display()
        ));
    }
    check_sheet_recursion(&target_path, ancestor_files, open_texts, Some(&tree))?;
    let pins = extract_hierarchical_labels(&tree);

    if let Some(parent) = target_path.parent()
        && !parent.as_os_str().is_empty()
        && !parent.exists()
    {
        return Err(format!(
            "Folder '{}' does not exist.",
            parent.display()
        ));
    }

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target_path)
        .map_err(|e| format!("Failed to create '{}': {e}", target_path.display()))?;
    if let Err(e) = file.write_all(&src_bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&target_path);
        return Err(format!("Failed to write '{}': {e}", target_path.display()));
    }

    Ok(PreparedBlockSheet {
        target_path: target_path.clone(),
        created_file: Some(target_path),
        fields,
        pins,
        rel_file,
        block_name,
        lib_id,
    })
}

/// Remove a file created during this placement if a subsequent step (commit/load) fails.
/// Never touches pre-existing linked files (`created_file == None`).
pub fn rollback_created_sheet_file(created: &Option<PathBuf>) {
    if let Some(path) = created {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn sample_block(dir: &Path, name: &str, sch_body: &str, json_body: &str) -> DesignBlockEntry {
        let block_dir = dir.join(format!("{name}.kicad_block"));
        std::fs::create_dir_all(&block_dir).unwrap();
        let sch = block_dir.join(format!("{name}.kicad_sch"));
        let json = block_dir.join(format!("{name}.json"));
        std::fs::write(&sch, sch_body).unwrap();
        std::fs::write(&json, json_body).unwrap();
        DesignBlockEntry {
            lib_name: "TestLib".into(),
            name: name.into(),
            dir: block_dir,
            schematic: Some(sch),
            board: None,
            symlinked: false,
            metadata_path: json,
            description: String::new(),
            keywords: String::new(),
            fields: vec![],
            raw_fields: Default::default(),
            raw_description: None,
            raw_keywords: None,
            extra_json: Default::default(),
            metadata_error: None,
        }
    }

    #[test]
    fn unique_sheet_name_matches_174_case_insensitively() {
        let mut used: HashSet<String> = HashSet::new();
        assert_eq!(unique_sheet_name(&used, "Power"), "Power");
        used.insert("power".into());
        assert_eq!(unique_sheet_name(&used, "Power"), "Power1");
        used.insert("POWER1".into());
        assert_eq!(unique_sheet_name(&used, "Power"), "Power2");
    }

    #[test]
    fn normalize_and_suggest_free_sheet_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root.kicad_sch");
        std::fs::write(&root, "(kicad_sch)").unwrap();
        std::fs::write(tmp.path().join("Amp.kicad_sch"), "(kicad_sch)").unwrap();
        std::fs::write(tmp.path().join("amp_1.kicad_sch"), "(kicad_sch)").unwrap();

        assert_eq!(normalize_sheet_file("sub\\Amp").unwrap(), "sub/Amp.kicad_sch");
        assert_eq!(
            normalize_sheet_file("${SUB}\\Amp").unwrap(),
            "${SUB}/Amp.kicad_sch"
        );
        assert!(normalize_sheet_file("").is_err());
        assert!(normalize_sheet_file(".kicad_sch").is_err());
        assert!(normalize_sheet_file("${UNCLOSED/Amp.kicad_sch").is_err());
        assert!(normalize_sheet_file("${}/Amp.kicad_sch").is_err());

        let target = resolve_sheet_path(&root, "amp.kicad_sch");
        let found = find_existing_sheet_file(&target, &[]).expect("case-insensitive match");
        assert_eq!(relative_sheet_spelling(&root, &found), "Amp.kicad_sch");
        assert!(sheet_file_exists(&target, &[]));
        assert_eq!(
            suggest_free_sheet_file(&root, &[], "Amp.kicad_sch"),
            "Amp_2.kicad_sch"
        );
    }

    #[test]
    fn text_variable_sheet_file_resolves_and_preserves_spelling() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("demo.kicad_sch");
        std::fs::write(&root, "(kicad_sch (version 20260306))").unwrap();
        std::fs::write(
            tmp.path().join("demo.kicad_pro"),
            r#"{"meta":{"filename":"demo.kicad_pro","version":1},"text_variables":{"BLOCKS":"blocks"}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(tmp.path().join("blocks")).unwrap();
        let block = sample_block(
            tmp.path(),
            "Amp",
            "(kicad_sch (version 20260306) (hierarchical_label \"OUT\" (shape output) (at 0 0 0)))",
            "{}",
        );

        // Unresolved variable is rejected clearly.
        let err = resolve_sheet_path_with_vars(
            &root,
            std::slice::from_ref(&root),
            "${MISSING}/Amp.kicad_sch",
        )
        .unwrap_err();
        assert!(err.contains("Unresolved text variable"), "{err}");

        // Defined variable expands to disk path while preserving `${BLOCKS}/Amp.kicad_sch` in Sheetfile.
        let prep = prepare_block_sheet_file(
            &block,
            &root,
            std::slice::from_ref(&root),
            &HashMap::new(),
            "${BLOCKS}/Amp",
            false,
        )
        .unwrap();
        assert_eq!(prep.rel_file, "${BLOCKS}/Amp.kicad_sch");
        assert_eq!(prep.target_path, tmp.path().join("blocks/Amp.kicad_sch"));
        assert!(prep.target_path.is_file());
        assert_eq!(prep.pins, vec![("OUT".into(), "output".into())]);

        // Suggesting a free sibling preserves `${BLOCKS}/`.
        assert_eq!(
            suggest_free_sheet_file_with_vars(
                &root,
                std::slice::from_ref(&root),
                &[],
                "${BLOCKS}/Amp.kicad_sch"
            ),
            "${BLOCKS}/Amp_1.kicad_sch"
        );

        // Linking the existing file via `${BLOCKS}/Amp.kicad_sch` succeeds without overwriting.
        let linked = prepare_block_sheet_file(
            &block,
            &root,
            std::slice::from_ref(&root),
            &HashMap::new(),
            "${BLOCKS}/Amp.kicad_sch",
            true,
        )
        .unwrap();
        assert_eq!(linked.rel_file, "${BLOCKS}/Amp.kicad_sch");
        assert!(linked.created_file.is_none());
    }

    #[test]
    fn write_files_all_or_none_restores_previous_files_on_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let f1 = tmp.path().join("first.kicad_sch");
        let dir_as_file = tmp.path().join("not_a_file");
        std::fs::write(&f1, "ORIGINAL_1").unwrap();
        std::fs::create_dir(&dir_as_file).unwrap();

        let err = write_files_all_or_none(&[
            (f1.clone(), "MODIFIED_1".into()),
            (dir_as_file.clone(), "FAIL".into()),
        ])
        .unwrap_err();
        assert!(err.contains("Nothing was annotated"), "{err}");
        assert_eq!(std::fs::read_to_string(&f1).unwrap(), "ORIGINAL_1");
    }

    #[test]
    fn select_parent_instance_path_prefers_active_copy_over_first_match() {
        let copy1 = "/root/sub_a";
        let copy2 = "/root/sub_b";
        // Active copy on screen (shown_copy or hierarchy active_instance) beats first-node fallback.
        assert_eq!(
            select_parent_instance_path(Some(copy2), Some(copy1), Some(copy1), Some("root")),
            copy2
        );
        assert_eq!(
            select_parent_instance_path(None, Some(copy2), Some(copy1), Some("root")),
            copy2
        );
        assert_eq!(
            select_parent_instance_path(None, None, Some(copy1), Some("root")),
            copy1
        );
        assert_eq!(
            select_parent_instance_path(None, None, None, Some("root")),
            "/root"
        );
    }

    #[test]
    fn recursion_check_rejects_self_ancestor_and_nested_cycle() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root.kicad_sch");
        let mid = tmp.path().join("mid.kicad_sch");
        let leaf = tmp.path().join("leaf.kicad_sch");
        std::fs::write(&root, "(kicad_sch (version 20261130))").unwrap();
        std::fs::write(&mid, "(kicad_sch (version 20261130))").unwrap();
        std::fs::write(
            &leaf,
            r#"(kicad_sch (version 20261130)
                (sheet (at 0 0) (size 10 10)
                    (property "Sheetname" "BackToRoot")
                    (property "Sheetfile" "root.kicad_sch")))"#,
        )
        .unwrap();

        let ancestors = vec![root.clone(), mid.clone()];
        let open = HashMap::new();
        assert!(check_sheet_recursion(&mid, &ancestors, &open, None).is_err());
        assert!(check_sheet_recursion(&root, &ancestors, &open, None).is_err());
        assert!(check_sheet_recursion(&leaf, &ancestors, &open, None).is_err());

        let safe = tmp.path().join("safe.kicad_sch");
        std::fs::write(&safe, "(kicad_sch (version 20261130))").unwrap();
        assert!(check_sheet_recursion(&safe, &ancestors, &open, None).is_ok());
    }

    #[test]
    fn recursion_check_rejects_self_and_descendant_cycles_but_allows_sibling_reuse() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root.kicad_sch");
        std::fs::write(&root, "(kicad_sch (version 20261130))").unwrap();
        let ancestors = vec![root];

        let target_a = tmp.path().join("A.kicad_sch");
        let child_b = tmp.path().join("B.kicad_sch");

        // 1. A -> A (self-cycle, even before A exists on disk)
        let self_tree = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (sheet (at 0 0) (size 10 10)
                    (property "Sheetname" "Self")
                    (property "Sheetfile" "A.kicad_sch")))"#,
        )
        .unwrap();
        assert!(
            check_sheet_recursion(&target_a, &ancestors, &HashMap::new(), Some(&self_tree))
                .is_err(),
            "A -> A self-cycle must be refused"
        );

        // 2. A -> B -> A
        let a_to_b = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (sheet (at 0 0) (size 10 10)
                    (property "Sheetname" "B")
                    (property "Sheetfile" "B.kicad_sch")))"#,
        )
        .unwrap();
        std::fs::write(
            &child_b,
            r#"(kicad_sch (version 20261130)
                (sheet (at 0 0) (size 10 10)
                    (property "Sheetname" "BackToA")
                    (property "Sheetfile" "A.kicad_sch")))"#,
        )
        .unwrap();
        assert!(
            check_sheet_recursion(&target_a, &ancestors, &HashMap::new(), Some(&a_to_b)).is_err(),
            "A -> B -> A descendant cycle must be refused"
        );

        // 3. A -> B -> B
        std::fs::write(
            &child_b,
            r#"(kicad_sch (version 20261130)
                (sheet (at 0 0) (size 10 10)
                    (property "Sheetname" "SelfB")
                    (property "Sheetfile" "B.kicad_sch")))"#,
        )
        .unwrap();
        assert!(
            check_sheet_recursion(&target_a, &ancestors, &HashMap::new(), Some(&a_to_b)).is_err(),
            "A -> B -> B descendant self-cycle must be refused"
        );

        // 4. A -> [B, B] (repeated sibling instances of a valid child must pass)
        std::fs::write(&child_b, "(kicad_sch (version 20261130))").unwrap();
        let a_to_two_b = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (sheet (at 0 0) (size 10 10)
                    (property "Sheetname" "B1")
                    (property "Sheetfile" "B.kicad_sch"))
                (sheet (at 20 0) (size 10 10)
                    (property "Sheetname" "B2")
                    (property "Sheetfile" "B.kicad_sch")))"#,
        )
        .unwrap();
        assert!(
            check_sheet_recursion(&target_a, &ancestors, &HashMap::new(), Some(&a_to_two_b))
                .is_ok(),
            "A -> [B, B] repeated sibling instances must be allowed"
        );
    }

    #[test]
    fn find_missing_subsheets_detects_missing_nested_and_invalid_children() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root.kicad_sch");
        std::fs::write(&root, "(kicad_sch (version 20261130))").unwrap();
        let target = tmp.path().join("Deep.kicad_sch");

        let deep_tree = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (sheet (at 0 0) (size 10 10)
                    (property "Sheetname" "Sub1")
                    (property "Sheetfile" "Sub.kicad_sch"))
                (sheet (at 20 0) (size 10 10)
                    (property "Sheetname" "Sub2")
                    (property "Sheetfile" "Sub.kicad_sch")))"#,
        )
        .unwrap();

        // Missing Sub.kicad_sch at destination -> reported once (deduplicated).
        let missing = find_missing_subsheets(
            &target,
            std::slice::from_ref(&root),
            &HashMap::new(),
            Some(&deep_tree),
        );
        assert_eq!(missing, vec!["Sub.kicad_sch".to_string()]);

        // Unreadable / non-schematic Sub.kicad_sch -> reported as invalid schematic.
        std::fs::write(tmp.path().join("Sub.kicad_sch"), "(kicad_pcb (version 20261031))").unwrap();
        let invalid = find_missing_subsheets(
            &target,
            std::slice::from_ref(&root),
            &HashMap::new(),
            Some(&deep_tree),
        );
        assert_eq!(invalid, vec!["Sub.kicad_sch (invalid schematic)".to_string()]);

        // Valid Sub.kicad_sch referencing missing GrandChild.kicad_sch -> reports GrandChild.
        std::fs::write(
            tmp.path().join("Sub.kicad_sch"),
            r#"(kicad_sch (version 20261130)
                (sheet (at 0 0) (size 10 10)
                    (property "Sheetname" "Grand")
                    (property "Sheetfile" "GrandChild.kicad_sch")))"#,
        )
        .unwrap();
        let nested_missing = find_missing_subsheets(
            &target,
            std::slice::from_ref(&root),
            &HashMap::new(),
            Some(&deep_tree),
        );
        assert_eq!(nested_missing, vec!["GrandChild.kicad_sch".to_string()]);

        // Once GrandChild.kicad_sch exists and is valid, nothing is missing.
        std::fs::write(
            tmp.path().join("GrandChild.kicad_sch"),
            "(kicad_sch (version 20261130))",
        )
        .unwrap();
        let ok = find_missing_subsheets(
            &target,
            std::slice::from_ref(&root),
            &HashMap::new(),
            Some(&deep_tree),
        );
        assert!(ok.is_empty());

        // Distinct subfolders each missing their own Sub.kicad_sch must be disambiguated
        // relative to the destination directory: left/Sub.kicad_sch, right/Sub.kicad_sch.
        std::fs::create_dir_all(tmp.path().join("left")).unwrap();
        std::fs::create_dir_all(tmp.path().join("right")).unwrap();
        let b_with_missing_sub = r#"(kicad_sch (version 20261130)
            (sheet (at 0 0) (size 10 10)
                (property "Sheetname" "Sub")
                (property "Sheetfile" "Sub.kicad_sch")))"#;
        std::fs::write(tmp.path().join("left/B.kicad_sch"), b_with_missing_sub).unwrap();
        std::fs::write(tmp.path().join("right/B.kicad_sch"), b_with_missing_sub).unwrap();
        let split_tree = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (sheet (at 0 0) (size 10 10)
                    (property "Sheetname" "Left")
                    (property "Sheetfile" "left/B.kicad_sch"))
                (sheet (at 20 0) (size 10 10)
                    (property "Sheetname" "Right")
                    (property "Sheetfile" "right/B.kicad_sch")))"#,
        )
        .unwrap();
        let disambiguated = find_missing_subsheets(
            &target,
            std::slice::from_ref(&root),
            &HashMap::new(),
            Some(&split_tree),
        );
        assert_eq!(
            disambiguated,
            vec![
                "left/Sub.kicad_sch".to_string(),
                "right/Sub.kicad_sch".to_string()
            ]
        );
    }

    #[test]
    fn find_missing_subsheets_handles_text_variables_and_nested_children_for_content_blocks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("demo.kicad_sch");
        std::fs::write(&root, "(kicad_sch (version 20260306))").unwrap();
        let clip_var = sexpr::parse(
            r#"(kicad_sch (version 20260306)
                (sheet (at 0 0) (size 10 10)
                    (property "Sheetname" "Child")
                    (property "Sheetfile" "${BLOCKS}/sub.kicad_sch")))"#,
        )
        .unwrap();

        // 1. Variable missing (no demo.kicad_pro / BLOCKS unset): warns with unexpanded path.
        std::fs::write(
            tmp.path().join("demo.kicad_pro"),
            r#"{"meta":{"filename":"demo.kicad_pro","version":1},"text_variables":{}}"#,
        )
        .unwrap();
        let m1 = find_missing_subsheets(&root, std::slice::from_ref(&root), &HashMap::new(), Some(&clip_var));
        assert_eq!(m1, vec!["${BLOCKS}/sub.kicad_sch".to_string()]);
        assert_eq!(
            count_direct_linked_and_missing_sheets(&root, std::slice::from_ref(&root), &HashMap::new(), &clip_var),
            (0, 1)
        );

        // 2. Variable set to relative "blocks", but blocks/sub.kicad_sch does not exist yet.
        std::fs::write(
            tmp.path().join("demo.kicad_pro"),
            r#"{"meta":{"filename":"demo.kicad_pro","version":1},"text_variables":{"BLOCKS":"blocks"}}"#,
        )
        .unwrap();
        let m2 = find_missing_subsheets(&root, std::slice::from_ref(&root), &HashMap::new(), Some(&clip_var));
        assert_eq!(m2, vec!["blocks/sub.kicad_sch".to_string()]);
        assert_eq!(
            count_direct_linked_and_missing_sheets(&root, std::slice::from_ref(&root), &HashMap::new(), &clip_var),
            (0, 1)
        );

        // 3. Relative variable resolves and blocks/sub.kicad_sch exists, but its nested child is missing.
        std::fs::create_dir_all(tmp.path().join("blocks")).unwrap();
        std::fs::write(
            tmp.path().join("blocks/sub.kicad_sch"),
            r#"(kicad_sch (version 20260306)
                (sheet (at 0 0) (size 10 10)
                    (property "Sheetname" "Grand")
                    (property "Sheetfile" "grand_missing.kicad_sch")))"#,
        )
        .unwrap();
        let m3 = find_missing_subsheets(&root, std::slice::from_ref(&root), &HashMap::new(), Some(&clip_var));
        assert_eq!(m3, vec!["blocks/grand_missing.kicad_sch".to_string()]);
        assert_eq!(
            count_direct_linked_and_missing_sheets(&root, std::slice::from_ref(&root), &HashMap::new(), &clip_var),
            (1, 0)
        );

        // 4. Relative variable resolves and all nested children exist: no warning!
        std::fs::write(
            tmp.path().join("blocks/grand_missing.kicad_sch"),
            "(kicad_sch (version 20260306))",
        )
        .unwrap();
        let m4 = find_missing_subsheets(&root, std::slice::from_ref(&root), &HashMap::new(), Some(&clip_var));
        assert!(m4.is_empty(), "resolved relative variable should give no warning: {m4:?}");
        assert_eq!(
            count_direct_linked_and_missing_sheets(&root, std::slice::from_ref(&root), &HashMap::new(), &clip_var),
            (1, 0)
        );
    }

    #[test]
    fn prepare_block_sheet_copies_new_links_existing_and_rolls_back() {
        let tmp = tempfile::tempdir().unwrap();
        let lib_dir = tmp.path().join("Lib.kicad_blocks");
        let proj_dir = tmp.path().join("proj");
        std::fs::create_dir_all(&proj_dir).unwrap();
        let root = proj_dir.join("root.kicad_sch");
        std::fs::write(&root, "(kicad_sch (version 20261130))").unwrap();

        let block_sch = r#"(kicad_sch (version 20261130)
            (hierarchical_label "VOUT" (shape output) (at 10 10 0))
            (hierarchical_label "VIN" (shape input) (at 0 10 0))
            (hierarchical_label "VIN" (shape input) (at 0 20 0)))"#;
        let block_json = r#"{"description":"Reg","keywords":"pwr","fields":{"Author":"Alex","Rev":"2"}}"#;
        let entry = sample_block(&lib_dir, "Reg", block_sch, block_json);

        // 1. Copy new file
        let prep = prepare_block_sheet_file(
            &entry,
            &root,
            &[root.clone()],
            &HashMap::new(),
            "Reg.kicad_sch",
            false,
        )
        .unwrap();
        assert_eq!(prep.pins, vec![("VIN".into(), "input".into()), ("VOUT".into(), "output".into())]);
        assert_eq!(prep.fields, vec![("Author".into(), "Alex".into()), ("Rev".into(), "2".into())]);
        assert!(prep.created_file.as_ref().unwrap().is_file());

        // 2. Rollback deletes newly created file
        rollback_created_sheet_file(&prep.created_file);
        assert!(!prep.target_path.exists());

        // 3. Link existing file does NOT overwrite it and rollback does NOT delete it
        let existing_content = r#"(kicad_sch (version 20261130) (hierarchical_label "EXISTING" (shape bidirectional)))"#;
        std::fs::write(&prep.target_path, existing_content).unwrap();
        let linked = prepare_block_sheet_file(
            &entry,
            &root,
            &[root.clone()],
            &HashMap::new(),
            "Reg.kicad_sch",
            true,
        )
        .unwrap();
        assert!(linked.created_file.is_none());
        assert_eq!(linked.pins, vec![("EXISTING".into(), "bidirectional".into())]);
        assert_eq!(std::fs::read_to_string(&prep.target_path).unwrap(), existing_content);
        rollback_created_sheet_file(&linked.created_file);
        assert!(prep.target_path.is_file());
    }

    #[test]
    fn find_existing_sheet_file_preserves_on_disk_spelling_for_unicode_alias() {
        let dir = tempfile::tempdir().unwrap();
        let nfc_name = "Caf\u{00e9}.kicad_sch";
        let nfd_name = "Cafe\u{0301}.kicad_sch";
        let nfc_path = dir.path().join(nfc_name);
        let nfd_path = dir.path().join(nfd_name);
        std::fs::write(&nfc_path, "(kicad_sch)").unwrap();
        // Also place a hard link with an unrelated name to ensure same-file scan prefers the
        // matching name over an unrelated hard link on filesystems that alias NFC/NFD.
        let _ = std::fs::hard_link(&nfc_path, dir.path().join("aaaa_other.kicad_sch"));

        let on_disk_name = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .find(|e| {
                let s = e.file_name().to_string_lossy().into_owned();
                s == nfc_name || s == nfd_name
            })
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .unwrap();

        if nfd_path.exists() && super::super::design_block_write::same_dir(&nfc_path, &nfd_path) {
            // Filesystem aliases NFC and NFD (e.g. macOS APFS): querying the opposite form must
            // return the real on-disk directory entry spelling, not the typed spelling or hard link.
            let found = find_existing_sheet_file(&nfd_path, &[]).expect("alias must resolve");
            assert_eq!(
                found.file_name().unwrap().to_string_lossy(),
                on_disk_name,
                "must return actual on-disk spelling"
            );
        } else {
            // Filesystem treats NFC and NFD as distinct (e.g. Linux ext4, Windows NTFS).
            assert!(find_existing_sheet_file(&nfd_path, &[]).is_none());
            let found = find_existing_sheet_file(&nfc_path, &[]).expect("exact must resolve");
            assert_eq!(found.file_name().unwrap().to_string_lossy(), nfc_name);
        }
    }
}
