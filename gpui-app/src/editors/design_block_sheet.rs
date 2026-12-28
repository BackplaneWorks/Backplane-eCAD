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
        return Err(
            "Sheet file names with text variables (${...}) are not yet supported here. Enter a direct file path instead."
                .into(),
        );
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
    target_path: &Path,
    open_texts: &HashMap<PathBuf, String>,
    initial_tree: Option<&Sexpr>,
) -> HashSet<PathBuf> {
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
            let sf = sf.trim().replace('\\', "/");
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
        let resolved = resolve_sheet_path(current_sheet, &candidate);
        if !sheet_file_exists(&resolved, hierarchy_files) {
            return candidate;
        }
    }
    format!("{prefix}{stem}_new.kicad_sch")
}

/// Check that placing/linking `target_path` (with optional parsed `root_sexpr`) on the current
/// sheet will not create a recursive sheet hierarchy with `ancestor_files` (which MUST include
/// the current sheet itself and all of its ancestors up to the root schematic).
pub fn check_sheet_recursion(
    target_path: &Path,
    ancestor_files: &[PathBuf],
    open_texts: &HashMap<PathBuf, String>,
    initial_tree: Option<&Sexpr>,
) -> Result<(), String> {
    if ancestor_files.iter().any(|a| same_path(a, target_path)) {
        return Err(format!(
            "Cannot link '{}' here: it would create a recursive sheet hierarchy.",
            target_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("this file")
        ));
    }
    let mut visited: Vec<PathBuf> = Vec::new();
    let mut stack: Vec<(PathBuf, Option<Sexpr>)> =
        vec![(lexical_normalize(target_path), initial_tree.cloned())];

    while let Some((file, pre_parsed)) = stack.pop() {
        if visited.iter().any(|v| same_path(v, &file)) {
            continue;
        }
        visited.push(file.clone());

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
            let sf = sf.trim().replace('\\', "/");
            if sf.is_empty() {
                continue;
            }
            let child = if Path::new(&sf).is_absolute() {
                lexical_normalize(Path::new(&sf))
            } else {
                lexical_normalize(&dir.join(&sf))
            };
            if ancestor_files.iter().any(|a| same_path(a, &child)) {
                return Err(format!(
                    "Cannot link '{}' here: child sheet '{}' creates a recursive sheet hierarchy.",
                    target_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("this file"),
                    sf
                ));
            }
            stack.push((child, None));
        }
    }
    Ok(())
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
    let target_path = resolve_sheet_path(current_sheet, &rel_file);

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
            block_name: fresh.name.clone(),
            lib_id: fresh.lib_id(),
        });
    }

    // Creating a new child schematic file from the design block's .kicad_sch.
    let src_sch = fresh
        .schematic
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
        block_name: fresh.name.clone(),
        lib_id: fresh.lib_id(),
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
        assert!(normalize_sheet_file("").is_err());
        assert!(normalize_sheet_file(".kicad_sch").is_err());
        assert!(normalize_sheet_file("${SUB}/Amp.kicad_sch").is_err());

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
