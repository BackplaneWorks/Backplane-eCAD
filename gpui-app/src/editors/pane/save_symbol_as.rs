//! KiCad's Save Symbol As / Save Symbol Copy As
//! (`eeschema.SymbolLibraryControl.saveSymbolAs`, `saveSymbolCopyAs`,
//! `symbol_editor.cpp:520-1110`, `symbol_editor_control.cpp:449-452`).
use super::*;
use crate::editors::library::flatten_symbol;
use crate::editors::sexpr::{self, Sexpr, list, quote};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const NAME_FIELD: &str = "Name";
const LIB_FIELD: &str = "Save in library";
const FLATTEN_FIELD: &str = "Flatten inheritance";
const CONFLICT_FIELD: &str = "On conflict";

const CONFLICT_REFUSE: &str = "Refuse (ask)";
const CONFLICT_OVERWRITE: &str = "Overwrite";
const CONFLICT_RENAME: &str = "Rename All";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ConflictStrategy {
    Refuse,
    Overwrite,
    RenameAll,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SymLibTarget {
    pub label: String,
    pub path: PathBuf,
    pub is_current: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct SaveSymbolAsForm {
    pub open_copy: bool,
    pub captured_origin: PathBuf,
    pub captured_mark: (u64, u64),
    pub captured_cell: usize,
    pub source_name: String,
    pub parent_names: Vec<String>,
    pub targets: Vec<SymLibTarget>,
}

#[derive(Clone, Debug)]
pub(super) struct SaveSymbolPlan {
    pub target_symbols: Vec<Sexpr>,
    pub saved_leaf_name: String,
    pub overwritten: Vec<String>,
    pub renamed: Vec<(String, String)>,
    pub affected_dependants: Vec<String>,
}

/// Format compatibility buckets matching KiCad's symbol parser conversions
/// (`sch_io_kicad_sexpr_parser.cpp:1019,1460`).
fn symbol_format_bucket(version: u32) -> u8 {
    if version < 20250318 {
        0
    } else if version < 20260826 {
        1
    } else {
        2
    }
}

fn parse_version_in_cells(cells: &[Sexpr]) -> Option<u32> {
    cells
        .iter()
        .find(|c| c.key() == "version")
        .and_then(|v| v.arg(0).parse::<u32>().ok())
}

fn is_same_file_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

/// Normalize a symbol name as KiCad's `SAVE_SYMBOL_AS_DIALOG::getSymbolName` does
/// (`symbol_editor.cpp:876-880`): trim whitespace, replace spaces with `_`, and reject
/// empty names or names with `/`, `:`, or control characters.
pub(super) fn normalize_symbol_name(raw: &str) -> Result<String, String> {
    let normalized = raw.trim().replace(' ', "_");
    if normalized.is_empty() {
        return Err("Symbol must have a name.".into());
    }
    if normalized.contains(['/', ':']) || normalized.chars().any(char::is_control) {
        return Err("A symbol's name cannot contain /, :, or control characters.".into());
    }
    Ok(normalized)
}

/// Return the `(name, value)` of a `(property ...)` node, accounting for optional bare `private`.
fn prop_name_and_value(p: &Sexpr) -> Option<(String, String)> {
    if p.key() != "property" {
        return None;
    }
    let shifted = matches!(p.items().get(1), Some(Sexpr::Atom(a)) if a == "private");
    let (name_idx, val_idx) = if shifted { (1, 2) } else { (0, 1) };
    Some((p.arg(name_idx), p.arg(val_idx)))
}

fn symbol_own_value(sym: &Sexpr) -> Option<String> {
    sym.all("property")
        .filter_map(prop_name_and_value)
        .find(|(k, _)| k.eq_ignore_ascii_case("Value"))
        .map(|(_, v)| v)
}

fn symdir_siblings(origin_path: &Path) -> Vec<Sexpr> {
    let mut out = Vec::new();
    let Some(dir) = origin_path.parent() else {
        return out;
    };
    if !dir
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("kicad_symdir"))
    {
        return out;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let cur_canon = std::fs::canonicalize(origin_path).ok();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("kicad_sym"))
        {
            continue;
        }
        if p == origin_path
            || (cur_canon.is_some() && std::fs::canonicalize(&p).ok() == cur_canon)
        {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&p)
            && let Ok(tree) = sexpr::parse(&text)
        {
            for sym in tree.all("symbol") {
                out.push(sym.clone());
            }
        }
    }
    out
}

/// Collect `[leaf, parent, ..., root]` starting at `source_idx` in `source_cells`.
/// Resolves parents in `source_cells` first, then in sibling `.kicad_sym` files if
/// `source_origin` is inside a `.kicad_symdir`.
pub(super) fn collect_parent_chain(
    source_cells: &[Sexpr],
    source_idx: usize,
    source_origin: &Path,
) -> Result<Vec<Sexpr>, String> {
    let leaf = source_cells
        .get(source_idx)
        .filter(|c| c.key() == "symbol")
        .ok_or("There is no active symbol to save.")?;
    let mut chain = vec![leaf.clone()];
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(leaf.arg(0).to_lowercase());

    let mut siblings: Option<Vec<Sexpr>> = None;
    let mut cur = leaf.clone();
    loop {
        let Some(ext) = cur.get("extends") else {
            break;
        };
        let parent_name = ext.arg(0);
        if parent_name.is_empty() {
            break;
        }
        if !seen.insert(parent_name.to_lowercase()) {
            return Err(format!(
                "Circular symbol inheritance detected at '{parent_name}'."
            ));
        }
        let found = source_cells
            .iter()
            .find(|c| c.key() == "symbol" && c.arg(0) == parent_name)
            .cloned()
            .or_else(|| {
                let sibs = siblings.get_or_insert_with(|| symdir_siblings(source_origin));
                sibs.iter().find(|s| s.arg(0) == parent_name).cloned()
            })
            .ok_or_else(|| {
                format!(
                    "Parent symbol '{parent_name}' of '{}' was not found in the library.",
                    leaf.arg(0)
                )
            })?;
        cur = found.clone();
        chain.push(found);
    }
    Ok(chain)
}

/// Collect parent names `[parent, ..., root]` (excluding leaf) for UI display.
fn parent_names_for_display(
    source_cells: &[Sexpr],
    source_idx: usize,
    source_origin: &Path,
) -> Vec<String> {
    match collect_parent_chain(source_cells, source_idx, source_origin) {
        Ok(chain) => chain.into_iter().skip(1).map(|s| s.arg(0)).collect(),
        Err(_) => source_cells
            .get(source_idx)
            .and_then(|c| c.get("extends"))
            .map(|e| vec![e.arg(0)])
            .unwrap_or_default(),
    }
}

/// KiCad's `CheckSavingIntoOwnInheritance` (`symbol_editor.cpp:540-590`), case-insensitive.
/// Refuses overwriting either an ancestor of `source` or a descendant of `source` in the
/// same library.
pub(super) fn check_saving_into_own_inheritance(
    source_cells: &[Sexpr],
    source_idx: usize,
    source_origin: &Path,
    new_name: &str,
) -> Result<(), String> {
    let leaf = source_cells
        .get(source_idx)
        .filter(|c| c.key() == "symbol")
        .ok_or("There is no active symbol to save.")?;
    let source_name = leaf.arg(0);
    let source_lower = source_name.to_lowercase();
    let new_lower = new_name.to_lowercase();

    let mut all_syms: Vec<Sexpr> = source_cells
        .iter()
        .filter(|c| c.key() == "symbol")
        .cloned()
        .collect();
    all_syms.extend(symdir_siblings(source_origin));

    // Only applies if a symbol with `new_name` (case-insensitive) exists in the same library.
    let Some(target_sym) = all_syms
        .iter()
        .find(|s| s.arg(0).to_lowercase() == new_lower)
        .cloned()
    else {
        return Ok(());
    };

    let by_lower: HashMap<String, &Sexpr> = all_syms
        .iter()
        .map(|s| (s.arg(0).to_lowercase(), s))
        .collect();

    // 1. Check if `new_name` is in `source`'s ancestry (skipping index 0 = source itself).
    let mut cur = leaf;
    let mut visited = HashSet::new();
    visited.insert(source_lower.clone());
    loop {
        let Some(ext) = cur.get("extends") else {
            break;
        };
        let p_lower = ext.arg(0).to_lowercase();
        if p_lower == new_lower {
            return Err(format!(
                "Symbol '{source_name}' cannot replace another symbol '{new_name}' that it descends from."
            ));
        }
        if !visited.insert(p_lower.clone()) {
            break;
        }
        let Some(&next) = by_lower.get(&p_lower) else {
            break;
        };
        cur = next;
    }

    // 2. Check if `new_name` is a descendant of `source` (skipping index 0 = target itself).
    let mut cur = &target_sym;
    let mut visited = HashSet::new();
    visited.insert(new_lower);
    loop {
        let Some(ext) = cur.get("extends") else {
            break;
        };
        let p_lower = ext.arg(0).to_lowercase();
        if p_lower == source_lower {
            return Err(format!(
                "Symbol '{source_name}' cannot replace another symbol '{new_name}' that is a descendent of it."
            ));
        }
        if !visited.insert(p_lower.clone()) {
            break;
        }
        let Some(&next) = by_lower.get(&p_lower) else {
            break;
        };
        cur = next;
    }

    Ok(())
}

/// Rename a symbol's top-level name, its sub-symbol `<old>_<u_s>` names, and optionally its
/// `Value` property (case-insensitive `"Value"`, handling bare `private` offset) when
/// `update_value` is true.
fn rename_symbol_cell(sym: &mut Sexpr, old_name: &str, new_name: &str, update_value: bool) {
    if old_name == new_name {
        return;
    }
    if sym.items().len() >= 2 {
        sym.items_mut()[1] = quote(new_name);
    }
    let old_prefix = format!("{old_name}_");
    for child in sym.items_mut().iter_mut().skip(2) {
        if child.key() == "symbol" && child.items().len() >= 2 {
            let sub = child.arg(0);
            if let Some(suffix) = sub.strip_prefix(&old_prefix) {
                child.items_mut()[1] = quote(&format!("{new_name}_{suffix}"));
            }
        }
    }
    if update_value {
        for p in sym.items_mut().iter_mut().filter(|c| c.key() == "property") {
            let shifted = matches!(p.items().get(1), Some(Sexpr::Atom(a)) if a == "private");
            let (name_idx, val_idx) = if shifted { (1, 2) } else { (0, 1) };
            if p.arg(name_idx).eq_ignore_ascii_case("Value") && p.arg(val_idx) == old_name {
                if let Some(slot) = p.items_mut().get_mut(val_idx + 1) {
                    *slot = quote(new_name);
                }
            }
        }
    }
}

/// Plan a `Save Symbol As` / `Save Symbol Copy As` operation purely in memory.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_save_symbol_as(
    source_cells: &[Sexpr],
    source_idx: usize,
    source_origin: &Path,
    source_version: Option<u32>,
    target_cells: &[Sexpr],
    target_version: Option<u32>,
    same_lib: bool,
    new_name_raw: &str,
    flatten: bool,
    strategy: ConflictStrategy,
) -> Result<SaveSymbolPlan, String> {
    let new_name = normalize_symbol_name(new_name_raw)?;
    let leaf = source_cells
        .get(source_idx)
        .filter(|c| c.key() == "symbol")
        .ok_or("There is no active symbol to save.")?;
    let source_name = leaf.arg(0);

    // 1. Version-bucket & downgrade guard across libraries.
    if !same_lib {
        let src_ver = source_version.unwrap_or(20241209);
        let dst_ver = target_version.unwrap_or(20241209);
        if symbol_format_bucket(src_ver) != symbol_format_bucket(dst_ver) || src_ver > dst_ver {
            return Err(format!(
                "Cannot save symbol from format version {src_ver} into library version {dst_ver}."
            ));
        }
    }

    // 2. Same-library ancestry / descendant cycle check (`symbol_editor.cpp:964-982`).
    if same_lib {
        check_saving_into_own_inheritance(source_cells, source_idx, source_origin, &new_name)?;
    }

    // 3. Determine effective `value_follows_name` on the leaf (`symbol_editor.cpp:928`).
    let leaf_effective_value = symbol_own_value(leaf);
    let value_follows_name = leaf_effective_value.as_deref() == Some(source_name.as_str());

    // 4. Resolve the chain of symbols to emit (`[leaf, parent, ..., root]`).
    let chain_leaf_first: Vec<Sexpr> = if flatten {
        if leaf.get("extends").is_some() {
            let full_chain = collect_parent_chain(source_cells, source_idx, source_origin)?;
            // Build a self-contained cell slice containing version + chain for `flatten_library_symbol`.
            let mut flat_cells = Vec::with_capacity(full_chain.len() + 1);
            if let Some(v) = source_cells.iter().find(|c| c.key() == "version") {
                flat_cells.push(v.clone());
            }
            let leaf_pos = flat_cells.len();
            flat_cells.extend(full_chain);
            vec![flatten_symbol::flatten_library_symbol(&flat_cells, leaf_pos)?]
        } else {
            vec![leaf.clone()]
        }
    } else if same_lib {
        vec![leaf.clone()]
    } else {
        collect_parent_chain(source_cells, source_idx, source_origin)?
    };

    // 5. Conflict detection (`CheckForParentalChainConflicts`, `symbol_editor.cpp:600-638`)
    // plus incoming-chain internal name collision check (e.g. Base <- Mid <- Leaf saved as "Mid"
    // into an empty destination with flatten off must never produce `(symbol "Mid" (extends "Mid"))`).
    let mut existing_lower: HashSet<String> = target_cells
        .iter()
        .filter(|c| c.key() == "symbol")
        .map(|c| c.arg(0).to_lowercase())
        .collect();
    let mut symdir_sibling_names: HashMap<String, String> = HashMap::new();
    if same_lib {
        for sib in symdir_siblings(source_origin) {
            let name = sib.arg(0);
            let lower = name.to_lowercase();
            existing_lower.insert(lower.clone());
            symdir_sibling_names.entry(lower).or_insert(name);
        }
    }

    if same_lib
        && strategy == ConflictStrategy::Overwrite
        && let Some(sib_name) = symdir_sibling_names.get(&new_name.to_lowercase())
    {
        return Err(format!(
            "Cannot overwrite sibling symbol '{sib_name}' in another file of this .kicad_symdir library. Choose another name or Rename All."
        ));
    }

    let mut has_internal_collision = false;
    if !flatten && !same_lib && chain_leaf_first.len() > 1 {
        let leaf_lower = new_name.to_lowercase();
        if let Some(ancestor) = chain_leaf_first
            .iter()
            .skip(1)
            .find(|a| a.arg(0).to_lowercase() == leaf_lower)
        {
            has_internal_collision = true;
            if strategy != ConflictStrategy::RenameAll {
                return Err(format!(
                    "Symbol name '{new_name}' collides with ancestor '{}' in the copied inheritance chain. Choose another name, Rename All, or enable Flatten.",
                    ancestor.arg(0)
                ));
            }
        }
    }

    let mut conflicts: Vec<String> = Vec::new();
    for (i, sym) in chain_leaf_first.iter().enumerate() {
        let proposed = if i == 0 { new_name.clone() } else { sym.arg(0) };
        if existing_lower.contains(&proposed.to_lowercase()) {
            conflicts.push(proposed);
        }
    }

    if !conflicts.is_empty() && strategy == ConflictStrategy::Refuse {
        if conflicts.len() == 1 && conflicts[0] == new_name {
            return Err(format!(
                "Symbol '{new_name}' already exists in target library. Set On conflict to Overwrite or Rename All."
            ));
        }
        return Err(format!(
            "Inheritance chain conflict(s) in target library: {}. Set On conflict to Overwrite or Rename All.",
            conflicts.join(", ")
        ));
    }

    // 6. Emit root-first (`SYMBOL_SAVE_AS_HANDLER::DoSave`, `symbol_editor.cpp:706-750`).
    // In KiCad, `CONFLICT_STRATEGY::RENAME` is only activated when a conflict was detected
    // (`symbol_editor.cpp:901-904,1039`); when nothing conflicts, keep the proposed names as-is.
    let should_suffix_all =
        strategy == ConflictStrategy::RenameAll && (!conflicts.is_empty() || has_internal_collision);
    let mut used_lower = existing_lower;
    let mut target_symbols = Vec::with_capacity(chain_leaf_first.len());
    let mut overwritten = Vec::new();
    let mut renamed = Vec::new();
    let mut prev_parent_name: Option<String> = None;

    for (i, orig) in chain_leaf_first.iter().enumerate().rev() {
        let old_name = orig.arg(0);
        let proposed = if i == 0 { new_name.clone() } else { old_name.clone() };
        let proposed_lower = proposed.to_lowercase();

        let resolved = match strategy {
            ConflictStrategy::Overwrite => {
                if used_lower.contains(&proposed_lower) {
                    overwritten.push(proposed.clone());
                }
                used_lower.insert(proposed_lower);
                proposed
            }
            ConflictStrategy::RenameAll if should_suffix_all => {
                // Match KiCad's `SYMBOL_SAVE_AS_HANDLER::resolveConflict` (`symbol_editor.cpp:760-776`):
                // suffix every symbol in the chain starting at `_1` until unused.
                let mut suffix = 1u32;
                let picked = loop {
                    let cand = format!("{proposed}_{suffix}");
                    if !used_lower.contains(&cand.to_lowercase()) {
                        break cand;
                    }
                    suffix = suffix
                        .checked_add(1)
                        .ok_or("Could not find a free renamed symbol name.")?;
                };
                renamed.push((proposed, picked.clone()));
                used_lower.insert(picked.to_lowercase());
                picked
            }
            ConflictStrategy::RenameAll | ConflictStrategy::Refuse => {
                used_lower.insert(proposed_lower);
                proposed
            }
        };

        let mut sym = orig.clone();
        let update_val = if i == 0 {
            value_follows_name
        } else {
            symbol_own_value(orig).as_deref() == Some(old_name.as_str())
        };
        rename_symbol_cell(&mut sym, &old_name, &resolved, update_val);

        // Rewire `(extends ...)` to the (possibly renamed) parent in cross-library non-flattened saves.
        if !flatten && !same_lib {
            if let Some(parent_name) = &prev_parent_name {
                sym.set(list("extends", [quote(parent_name)]));
            }
        }
        prev_parent_name = Some(resolved);
        target_symbols.push(sym);
    }

    let saved_leaf_name = prev_parent_name.unwrap_or(new_name);
    let overwritten_lower: HashSet<String> =
        overwritten.iter().map(|s| s.to_lowercase()).collect();
    let affected_dependants: Vec<String> = if overwritten_lower.is_empty() {
        Vec::new()
    } else {
        target_cells
            .iter()
            .filter(|c| c.key() == "symbol")
            .filter_map(|c| {
                let name = c.arg(0);
                if overwritten_lower.contains(&name.to_lowercase()) {
                    return None;
                }
                let ext = c.get("extends")?.arg(0);
                overwritten_lower
                    .contains(&ext.to_lowercase())
                    .then_some(name)
            })
            .collect()
    };
    Ok(SaveSymbolPlan {
        target_symbols,
        saved_leaf_name,
        overwritten,
        renamed,
        affected_dependants,
    })
}

/// Apply `plan` to a target `.kicad_sym` file's text (replacing matching symbols case-insensitively
/// in place or appending new symbols in root-to-leaf order).
pub(super) fn apply_plan_to_library_text(
    target_text: &str,
    plan: &SaveSymbolPlan,
) -> Result<String, String> {
    let mut root = sexpr::parse(target_text)
        .map_err(|e| format!("Target library is not a valid .kicad_sym file: {e}"))?;
    if root.key() != "kicad_symbol_lib" {
        return Err("Target file is not a (kicad_symbol_lib ...) library.".into());
    }
    let mut case_renames: Vec<(String, String)> = Vec::new();
    for sym in &plan.target_symbols {
        let new_name = sym.arg(0);
        let want_lower = new_name.to_lowercase();
        let mut replaced = false;
        for child in root.items_mut().iter_mut().skip(1) {
            if child.key() == "symbol" && child.arg(0).to_lowercase() == want_lower {
                let old_name = child.arg(0);
                if old_name != new_name {
                    case_renames.push((old_name, new_name.clone()));
                }
                *child = sym.clone();
                replaced = true;
                break;
            }
        }
        if !replaced {
            root.items_mut().push(sym.clone());
        }
    }
    if !case_renames.is_empty() {
        for child in root.items_mut().iter_mut().skip(1) {
            if child.key() != "symbol" {
                continue;
            }
            if let Some(ext) = child.get("extends") {
                let ext_name = ext.arg(0);
                if let Some((_, new_parent)) = case_renames
                    .iter()
                    .find(|(old_parent, _)| old_parent == &ext_name)
                {
                    child.set(list("extends", [quote(new_parent)]));
                }
            }
        }
    }
    Ok(root.to_file())
}

fn bytes_digest(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

fn check_writable(target: &Path) -> Result<(), String> {
    if let Ok(meta) = std::fs::metadata(target)
        && meta.permissions().readonly()
    {
        return Err(format!("Library '{}' is read-only.", target.display()));
    }
    Ok(())
}

fn write_library_atomic(
    target: &Path,
    text: &str,
    expected_digest: Option<u64>,
) -> Result<(), String> {
    use std::io::Write;
    check_writable(target)?;
    if let Some(want) = expected_digest {
        let current_bytes = std::fs::read(target)
            .map_err(|e| format!("Cannot re-read {}: {e}", target.display()))?;
        if bytes_digest(&current_bytes) != want {
            return Err(format!(
                "Target library '{}' changed on disk before writing; save cancelled.",
                target.display()
            ));
        }
    }
    let dir = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    #[cfg(unix)]
    let existing_perms = std::fs::metadata(target).ok().map(|m| m.permissions());

    let mut file = tempfile::NamedTempFile::new_in(dir)
        .map_err(|e| format!("Cannot create temp file in {}: {e}", dir.display()))?;
    file.write_all(text.as_bytes())
        .map_err(|e| format!("Cannot write {}: {e}", target.display()))?;
    #[cfg(unix)]
    if let Some(perms) = existing_perms {
        let _ = file.as_file().set_permissions(perms);
    }
    file.as_file()
        .sync_all()
        .map_err(|e| format!("Cannot sync {}: {e}", target.display()))?;
    file.persist(target)
        .map_err(|e| format!("Cannot save {}: {}", target.display(), e.error))?;
    Ok(())
}

/// Collect target `.kicad_sym` libraries from `sym-lib-table` (project then global, with
/// first-nickname shadowing) plus the current open library.
pub(super) fn collect_symbol_libraries_from_tables(
    current_path: &Path,
    project_dir: Option<&Path>,
    tables: &[PathBuf],
) -> Vec<SymLibTarget> {
    let mut seen_nicknames: HashSet<String> = HashSet::new();
    let mut table_entries: Vec<(String, PathBuf)> = Vec::new();
    let env_dir = project_dir.unwrap_or_else(|| {
        current_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    });
    let vars = crate::editors::lib_tables::load_kicad_common_vars();

    for table_path in tables {
        let Ok(text) = std::fs::read_to_string(table_path) else {
            continue;
        };
        let Ok(tree) = sexpr::parse(&text) else {
            continue;
        };
        for lib in tree.all("lib") {
            let name = lib.get("name").map(|n| n.arg(0)).unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            // First occurrence of a nickname reserves it even if disabled or missing.
            if !seen_nicknames.insert(name.clone()) {
                continue;
            }
            if lib.get("disabled").is_some() {
                continue;
            }
            let uri = lib.get("uri").map(|u| u.arg(0)).unwrap_or_default();
            if uri.is_empty() {
                continue;
            }
            if let Some(resolved) =
                crate::editors::lib_tables::resolved_with_vars(&uri, env_dir, true, &vars)
                && resolved.is_file()
                && resolved
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("kicad_sym"))
            {
                table_entries.push((name, resolved));
            }
        }
    }

    let mut out: Vec<SymLibTarget> = Vec::new();
    let mut current_nick: Option<String> = None;
    for (nick, path) in &table_entries {
        if is_same_file_path(path, current_path) {
            current_nick = Some(nick.clone());
            break;
        }
    }
    let cur_stem = current_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Library")
        .to_owned();
    let cur_label = match current_nick {
        Some(n) => format!("{n} (current)"),
        None => format!("{cur_stem} (current)"),
    };
    out.push(SymLibTarget {
        label: cur_label,
        path: current_path.to_path_buf(),
        is_current: true,
    });

    for (nick, path) in table_entries {
        if is_same_file_path(&path, current_path) {
            continue;
        }
        out.push(SymLibTarget {
            label: nick,
            path,
            is_current: false,
        });
    }
    out
}

fn collect_symbol_libraries(current_path: &Path, project_dir: Option<&Path>) -> Vec<SymLibTarget> {
    let mut tables: Vec<PathBuf> = Vec::new();
    if let Some(dir) = project_dir {
        tables.push(dir.join(crate::editors::lib_tables::SYM));
    }
    tables.extend(crate::editors::lib_tables::globals(
        crate::editors::lib_tables::SYM,
    ));
    collect_symbol_libraries_from_tables(current_path, project_dir, &tables)
}

impl Form {
    pub(super) fn lay_out_save_symbol_as(&mut self, data: SaveSymbolAsForm) {
        let lib_choices: Vec<String> = data.targets.iter().map(|t| t.label.clone()).collect();
        let initial_name = data.source_name.clone();
        let has_parents = !data.parent_names.is_empty();
        let flatten_label = if has_parents {
            format!(
                "{FLATTEN_FIELD} (parents: {})",
                data.parent_names.join(", ")
            )
        } else {
            FLATTEN_FIELD.to_string()
        };
        self.save_sym_as = data;
        let mut fields = vec![
            Field::new(NAME_FIELD, Value::Text(TextBox::line(initial_name))),
            Field::new(LIB_FIELD, Value::One(lib_choices, 0)),
        ];
        if has_parents {
            fields.push(Field::new(flatten_label, Value::Tick(false)));
        }
        fields.push(Field::new(
            CONFLICT_FIELD,
            Value::One(
                vec![
                    CONFLICT_REFUSE.into(),
                    CONFLICT_OVERWRITE.into(),
                    CONFLICT_RENAME.into(),
                ],
                0,
            ),
        ));
        self.fields = fields;
        self.active = 0;
    }

    pub(super) fn save_symbol_as_inputs(&self) -> (String, usize, bool, ConflictStrategy) {
        let name = self
            .fields
            .iter()
            .find(|f| f.name == NAME_FIELD)
            .map(|f| match &f.value {
                Value::Text(s) => s.text.clone(),
                _ => String::new(),
            })
            .unwrap_or_default();
        let lib_idx = self
            .fields
            .iter()
            .find(|f| f.name == LIB_FIELD)
            .map(|f| match &f.value {
                Value::One(_, i) => *i,
                _ => 0,
            })
            .unwrap_or(0);
        let flatten = self
            .fields
            .iter()
            .find(|f| f.name.starts_with(FLATTEN_FIELD))
            .map(|f| match &f.value {
                Value::Tick(v) => *v,
                _ => false,
            })
            .unwrap_or(false);
        let strategy = self
            .fields
            .iter()
            .find(|f| f.name == CONFLICT_FIELD)
            .map(|f| match &f.value {
                Value::One(_, 1) => ConflictStrategy::Overwrite,
                Value::One(_, 2) => ConflictStrategy::RenameAll,
                _ => ConflictStrategy::Refuse,
            })
            .unwrap_or(ConflictStrategy::Refuse);
        (name, lib_idx, flatten, strategy)
    }
}

impl KicadBloodPane {
    pub(in super::super) fn open_save_symbol_as(
        &mut self,
        open_copy: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.mode() != EditorMode::Symbol {
            return Err("Save Symbol As is only available in the Symbol Editor.".into());
        }
        let lib = self
            .libraries
            .get(&EditorMode::Symbol)
            .ok_or("No symbol library is open.")?
            .clone();
        lib.update(cx, |editor, cx| editor.commit_typed(cx))?;

        let (captured_origin, captured_mark, captured_cell, source_name, parent_names) = {
            let ed = lib.read(cx);
            let idx = ed.active_cell_index();
            let cell = ed
                .doc
                .cell(idx)
                .filter(|c| c.key() == "symbol")
                .ok_or("There is no active symbol to save.")?;
            let origin = ed.doc.origin_path().to_path_buf();
            let mark = ed.doc.mark();
            let name = cell.arg(0);
            let parents = parent_names_for_display(ed.doc.cells(), idx, &origin);
            (origin, mark, idx, name, parents)
        };

        let project_dir = self
            .sheets
            .values()
            .next()
            .and_then(|s| s.doc.path().parent().map(Path::to_path_buf))
            .or_else(|| captured_origin.parent().map(Path::to_path_buf));
        let targets = collect_symbol_libraries(&captured_origin, project_dir.as_deref());

        let mut form = Form::new(Kind::SaveSymbolAs(open_copy), captured_origin.clone(), 0);
        form.lay_out_save_symbol_as(SaveSymbolAsForm {
            open_copy,
            captured_origin,
            captured_mark,
            captured_cell,
            source_name,
            parent_names,
            targets,
        });
        form.settle();
        self.bulk = Some(form);
        cx.notify();
        Ok(())
    }

    pub(super) fn apply_save_symbol_as(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let (raw_name, lib_idx, flatten, strategy) = form.save_symbol_as_inputs();
        let data = form.save_sym_as.clone();
        let target = data
            .targets
            .get(lib_idx)
            .ok_or("Choose a target symbol library.")?
            .clone();

        let lib = self
            .libraries
            .get(&EditorMode::Symbol)
            .ok_or("No symbol library is open.")?
            .clone();

        let (source_cells, source_version, source_dirty) = {
            let ed = lib.read(cx);
            if ed.doc.origin_path() != data.captured_origin || ed.doc.mark() != data.captured_mark {
                return Err(
                    "The active symbol library changed while Save Symbol As was open. Close and reopen it."
                        .into(),
                );
            }
            let cells = ed.doc.cells().to_vec();
            let ver = parse_version_in_cells(&cells);
            (cells, ver, ed.dirty())
        };

        let same_lib = target.is_current || is_same_file_path(&target.path, &data.captured_origin);

        if same_lib {
            let plan = plan_save_symbol_as(
                &source_cells,
                data.captured_cell,
                &data.captured_origin,
                source_version,
                &source_cells,
                source_version,
                true,
                &raw_name,
                flatten,
                strategy,
            )?;
            let Some(new_cell) = plan.target_symbols.into_iter().last() else {
                return Err("Nothing to save.".into());
            };
            let saved_name = plan.saved_leaf_name.clone();
            lib.update(cx, |editor, cx| {
                editor.save_symbol_in_place(new_cell, data.open_copy, cx)
            })?;
            self.message = Some(if data.open_copy {
                format!("Updated symbol '{saved_name}' in {} (save library to write to disk)", target.label)
            } else {
                format!("Updated symbol copy '{saved_name}' in {} (save library to write to disk)", target.label)
            });
            return Ok(());
        }

        // Cross-library save: refuse overwriting a library open in another tab or pane.
        let mut open_others: Vec<PathBuf> = Vec::new();
        for l in self.open_libraries() {
            if l == &lib {
                continue;
            }
            let doc = &l.read(cx).doc;
            open_others.push(doc.path.clone());
            open_others.push(doc.origin_path().to_path_buf());
        }
        for peer in self.other_panes() {
            let peer_libs: Vec<Entity<LibraryEditor>> =
                peer.read(cx).open_libraries().cloned().collect();
            for l in &peer_libs {
                if l == &lib {
                    continue;
                }
                let doc = &l.read(cx).doc;
                open_others.push(doc.path.clone());
                open_others.push(doc.origin_path().to_path_buf());
            }
        }
        if open_others
            .iter()
            .any(|p| is_same_file_path(p, &target.path))
        {
            return Err(
                "Cannot save into a library that is open in another tab or pane.".into(),
            );
        }

        check_writable(&target.path)?;
        let target_bytes = std::fs::read(&target.path)
            .map_err(|e| format!("Cannot read {}: {e}", target.path.display()))?;
        let target_digest = bytes_digest(&target_bytes);
        let target_text = String::from_utf8(target_bytes)
            .map_err(|e| format!("Cannot decode {}: {e}", target.path.display()))?;
        let target_root = sexpr::parse(&target_text)
            .map_err(|e| format!("{}: {e}", target.path.display()))?;
        if target_root.key() != "kicad_symbol_lib" {
            return Err("Target file is not a (kicad_symbol_lib ...) library.".into());
        }
        let target_cells = target_root.items();
        let target_version = parse_version_in_cells(target_cells);

        let plan = plan_save_symbol_as(
            &source_cells,
            data.captured_cell,
            &data.captured_origin,
            source_version,
            target_cells,
            target_version,
            false,
            &raw_name,
            flatten,
            strategy,
        )?;
        let updated_text = apply_plan_to_library_text(&target_text, &plan)?;
        write_library_atomic(&target.path, &updated_text, Some(target_digest))?;

        let saved_name = plan.saved_leaf_name.clone();
        let dep_note = if plan.affected_dependants.is_empty() {
            String::new()
        } else {
            format!(
                " (updated base for: {})",
                plan.affected_dependants.join(", ")
            )
        };
        if data.open_copy {
            if source_dirty {
                self.message = Some(format!(
                    "Saved '{saved_name}' to {}{dep_note} (save or discard current library edits to switch to it)",
                    target.label
                ));
            } else {
                self.open(target.path.clone(), None, cx);
                if let Some(ed) = self.libraries.get(&EditorMode::Symbol).cloned() {
                    ed.update(cx, |l, cx| {
                        l.select_part(&saved_name, 1, 1, cx);
                    });
                }
                self.message = Some(format!("Saved '{saved_name}' to {}{dep_note}", target.label));
            }
        } else {
            self.message = Some(format!(
                "Saved copy '{saved_name}' to {}{dep_note}",
                target.label
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    const DERIVED_LIB: &str = r#"(kicad_symbol_lib
        (version 20251024)
        (generator "kicad_blood")
        (symbol "Root"
            (property "Reference" "U" (at 0 0 0))
            (property "Value" "Root" (at 0 0 0))
            (symbol "Root_0_1" (rectangle (start -2 2) (end 2 -2)))
            (symbol "Root_1_1" (pin input line (at -4 0 0) (length 2) (name "IN") (number "1")))
        )
        (symbol "Mid"
            (extends "Root")
            (property "Reference" "U" (at 0 0 0))
            (property "Value" "Mid" (at 0 0 0))
        )
        (symbol "Leaf"
            (extends "Mid")
            (property "Reference" "U" (at 0 0 0))
            (property "Value" "Leaf" (at 0 0 0))
        )
    )"#;

    fn cells_of(text: &str) -> (Vec<Sexpr>, Option<u32>) {
        let root = sexpr::parse(text).unwrap();
        let cells = match root {
            Sexpr::List(v) => v,
            other => vec![other],
        };
        let ver = parse_version_in_cells(&cells);
        (cells, ver)
    }

    fn idx_of(cells: &[Sexpr], name: &str) -> usize {
        cells
            .iter()
            .position(|c| c.key() == "symbol" && c.arg(0) == name)
            .unwrap()
    }

    #[test]
    fn normalizes_and_validates_symbol_names() {
        assert_eq!(normalize_symbol_name("  My OpAmp  ").unwrap(), "My_OpAmp");
        assert!(normalize_symbol_name("   ").is_err());
        assert!(normalize_symbol_name("A/B").is_err());
        assert!(normalize_symbol_name("A:B").is_err());
        assert!(normalize_symbol_name("A\nB").is_err());
    }

    #[test]
    fn refuses_same_library_ancestry_and_descendant_overwrites_case_insensitively() {
        let (cells, ver) = cells_of(DERIVED_LIB);
        let leaf_idx = idx_of(&cells, "Leaf");
        let root_idx = idx_of(&cells, "Root");

        // Leaf -> Mid or root (case-insensitive) refused even with Overwrite or flatten.
        for target in ["Mid", "mid", "Root", "ROOT"] {
            for flatten in [false, true] {
                let err = plan_save_symbol_as(
                    &cells,
                    leaf_idx,
                    Path::new("a.kicad_sym"),
                    ver,
                    &cells,
                    ver,
                    true,
                    target,
                    flatten,
                    ConflictStrategy::Overwrite,
                )
                .unwrap_err();
                assert!(
                    err.contains("descends from"),
                    "expected ancestry error for {target}: {err}"
                );
            }
        }

        // Root -> Mid or leaf (case-insensitive) refused.
        for target in ["Mid", "MID", "Leaf", "leaf"] {
            let err = plan_save_symbol_as(
                &cells,
                root_idx,
                Path::new("a.kicad_sym"),
                ver,
                &cells,
                ver,
                true,
                target,
                false,
                ConflictStrategy::Overwrite,
            )
            .unwrap_err();
            assert!(
                err.contains("descendent of it"),
                "expected descendant error for {target}: {err}"
            );
        }

        // Self overwrite (Leaf -> Leaf with flatten + Overwrite) is allowed.
        let plan = plan_save_symbol_as(
            &cells,
            leaf_idx,
            Path::new("a.kicad_sym"),
            ver,
            &cells,
            ver,
            true,
            "Leaf",
            true,
            ConflictStrategy::Overwrite,
        )
        .unwrap();
        assert_eq!(plan.saved_leaf_name, "Leaf");
        assert_eq!(plan.target_symbols.len(), 1);
        assert!(plan.target_symbols[0].get("extends").is_none());
    }

    #[test]
    fn cross_library_parent_chain_refuse_overwrite_and_rename_all() {
        let (src_cells, src_ver) = cells_of(DERIVED_LIB);
        let leaf_idx = idx_of(&src_cells, "Leaf");
        let target_text = r#"(kicad_symbol_lib
            (version 20251024)
            (symbol "Root" (property "Value" "OldRoot"))
            (symbol "Root_1" (property "Value" "OldRoot1"))
            (symbol "Mid" (property "Value" "OldMid"))
        )"#;
        let (dst_cells, dst_ver) = cells_of(target_text);

        // Refuse reports conflicting parents.
        let err = plan_save_symbol_as(
            &src_cells,
            leaf_idx,
            Path::new("src.kicad_sym"),
            src_ver,
            &dst_cells,
            dst_ver,
            false,
            "NewLeaf",
            false,
            ConflictStrategy::Refuse,
        )
        .unwrap_err();
        assert!(err.contains("Mid") && err.contains("Root"), "got: {err}");

        // Rename All suffixes every symbol in the chain starting at `_1` (`symbol_editor.cpp:760-776`):
        // Root -> Root_2 (skipping Root_1), Mid -> Mid_1, NewLeaf -> NewLeaf_1, and rewires (extends ...).
        let plan = plan_save_symbol_as(
            &src_cells,
            leaf_idx,
            Path::new("src.kicad_sym"),
            src_ver,
            &dst_cells,
            dst_ver,
            false,
            "NewLeaf",
            false,
            ConflictStrategy::RenameAll,
        )
        .unwrap();
        assert_eq!(plan.saved_leaf_name, "NewLeaf_1");
        let names: Vec<String> = plan.target_symbols.iter().map(|s| s.arg(0)).collect();
        assert_eq!(names, vec!["Root_2", "Mid_1", "NewLeaf_1"]);
        // Root_2 sub-symbols and Value updated.
        assert_eq!(
            plan.target_symbols[0].all("symbol").next().unwrap().arg(0),
            "Root_2_0_1"
        );
        assert_eq!(symbol_own_value(&plan.target_symbols[0]).as_deref(), Some("Root_2"));
        // Mid_1 extends Root_2, NewLeaf_1 extends Mid_1.
        assert_eq!(
            plan.target_symbols[1].get("extends").unwrap().arg(0),
            "Root_2"
        );
        assert_eq!(
            plan.target_symbols[2].get("extends").unwrap().arg(0),
            "Mid_1"
        );
        assert_eq!(symbol_own_value(&plan.target_symbols[2]).as_deref(), Some("NewLeaf_1"));

        // With Rename All chosen and NO conflicts in the target library, names stay unsuffixed.
        let clean_rename = plan_save_symbol_as(
            &src_cells,
            leaf_idx,
            Path::new("src.kicad_sym"),
            src_ver,
            &[],
            src_ver,
            false,
            "BrandNew",
            false,
            ConflictStrategy::RenameAll,
        )
        .unwrap();
        let clean_names: Vec<String> = clean_rename
            .target_symbols
            .iter()
            .map(|s| s.arg(0))
            .collect();
        assert_eq!(clean_names, vec!["Root", "Mid", "BrandNew"]);
        assert_eq!(clean_rename.saved_leaf_name, "BrandNew");

        // Flatten ignores Root/Mid conflicts in target and emits only NewLeaf with no extends.
        let flat = plan_save_symbol_as(
            &src_cells,
            leaf_idx,
            Path::new("src.kicad_sym"),
            src_ver,
            &dst_cells,
            dst_ver,
            false,
            "NewLeaf",
            true,
            ConflictStrategy::Refuse,
        )
        .unwrap();
        assert_eq!(flat.target_symbols.len(), 1);
        assert_eq!(flat.target_symbols[0].arg(0), "NewLeaf");
        assert!(flat.target_symbols[0].get("extends").is_none());
        assert_eq!(
            flat.target_symbols[0].all("symbol").next().unwrap().arg(0),
            "NewLeaf_0_1"
        );
        let merged = apply_plan_to_library_text(target_text, &flat).unwrap();
        let parsed = sexpr::parse(&merged).unwrap();
        assert!(parsed.all("symbol").any(|s| s.arg(0) == "NewLeaf"));
        assert!(parsed.all("symbol").any(|s| s.arg(0) == "Root"));
    }

    #[test]
    fn enforces_symbol_version_bucket_and_downgrade_guards() {
        let (src_new, ver_new) = cells_of(
            r#"(kicad_symbol_lib (version 20261130) (symbol "A" (property "Value" "A")))"#,
        );
        let (dst_old, ver_old) = cells_of(
            r#"(kicad_symbol_lib (version 20251024) (symbol "B" (property "Value" "B")))"#,
        );
        let (dst_same_bucket_older, ver_sbo) = cells_of(
            r#"(kicad_symbol_lib (version 20260901) (symbol "B" (property "Value" "B")))"#,
        );
        let (dst_newer, ver_newer) = cells_of(
            r#"(kicad_symbol_lib (version 20261201) (symbol "B" (property "Value" "B")))"#,
        );

        let idx = idx_of(&src_new, "A");
        // Cross-bucket refused.
        assert!(
            plan_save_symbol_as(
                &src_new,
                idx,
                Path::new("s.kicad_sym"),
                ver_new,
                &dst_old,
                ver_old,
                false,
                "A2",
                false,
                ConflictStrategy::Refuse,
            )
            .is_err()
        );
        // Same-bucket downgrade refused.
        assert!(
            plan_save_symbol_as(
                &src_new,
                idx,
                Path::new("s.kicad_sym"),
                ver_new,
                &dst_same_bucket_older,
                ver_sbo,
                false,
                "A2",
                false,
                ConflictStrategy::Refuse,
            )
            .is_err()
        );
        // Same-bucket equal-or-newer allowed.
        assert!(
            plan_save_symbol_as(
                &src_new,
                idx,
                Path::new("s.kicad_sym"),
                ver_new,
                &dst_newer,
                ver_newer,
                false,
                "A2",
                false,
                ConflictStrategy::Refuse,
            )
            .is_ok()
        );
    }

    #[test]
    fn symdir_parent_resolution_and_table_first_nickname_shadowing() {
        let dir = std::env::temp_dir().join(format!(
            "kb_save_sym_as_{}.kicad_symdir",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let base_path = dir.join("Base.kicad_sym");
        let leaf_path = dir.join("Leaf.kicad_sym");
        std::fs::write(
            &base_path,
            r#"(kicad_symbol_lib (version 20251024)
                (symbol "Base"
                    (property "Reference" "U" (at 0 0 0))
                    (property "Value" "Base" (at 0 0 0))
                    (symbol "Base_1_1" (pin input line (at 0 0 0) (length 2) (name "P") (number "1")))
                )
            )"#,
        )
        .unwrap();
        let leaf_text = r#"(kicad_symbol_lib (version 20251024)
            (symbol "Leaf"
                (extends "Base")
                (property "Reference" "U" (at 0 0 0))
                (property "Value" "Leaf" (at 0 0 0))
            )
        )"#;
        std::fs::write(&leaf_path, leaf_text).unwrap();

        let (leaf_cells, ver) = cells_of(leaf_text);
        let idx = idx_of(&leaf_cells, "Leaf");
        // Same-symdir overwrite of sibling ancestor Base is refused.
        assert!(
            plan_save_symbol_as(
                &leaf_cells,
                idx,
                &leaf_path,
                ver,
                &leaf_cells,
                ver,
                true,
                "Base",
                false,
                ConflictStrategy::Overwrite,
            )
            .is_err()
        );
        // Flattening resolves Base from sibling file.
        let flat = plan_save_symbol_as(
            &leaf_cells,
            idx,
            &leaf_path,
            ver,
            &[],
            ver,
            false,
            "FlatLeaf",
            true,
            ConflictStrategy::Refuse,
        )
        .unwrap();
        assert_eq!(flat.target_symbols.len(), 1);
        assert!(flat.target_symbols[0].get("extends").is_none());
        assert_eq!(
            flat.target_symbols[0].all("symbol").next().unwrap().arg(0),
            "FlatLeaf_1_1"
        );

        // First-nickname shadowing in sym-lib-table: disabled project "Dup" hides global "Dup".
        let proj_table = dir.join("proj-sym-lib-table");
        let glob_table = dir.join("glob-sym-lib-table");
        std::fs::write(
            &proj_table,
            format!(
                r#"(sym_lib_table (lib (name "Dup") (type "KiCad") (uri "{}") (disabled)))"#,
                base_path.display()
            ),
        )
        .unwrap();
        std::fs::write(
            &glob_table,
            format!(
                r#"(sym_lib_table (lib (name "Dup") (type "KiCad") (uri "{}")))"#,
                base_path.display()
            ),
        )
        .unwrap();
        let libs =
            collect_symbol_libraries_from_tables(&leaf_path, Some(&dir), &[proj_table, glob_table]);
        assert_eq!(libs.len(), 1);
        assert!(libs[0].is_current);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deep_eleven_symbol_chain_and_incoming_chain_collision_and_digest_guard() {
        // 1. S0 <- S1 <- ... <- S10 (11 symbols, deeper than 8 hops).
        let mut syms = String::from("(kicad_symbol_lib (version 20251024)\n");
        syms.push_str(
            r#"  (symbol "S0" (property "Reference" "U" (at 0 0 0)) (property "Value" "S0" (at 0 0 0)))"#,
        );
        syms.push('\n');
        for i in 1..=10 {
            syms.push_str(&format!(
                r#"  (symbol "S{i}" (extends "S{}") (property "Reference" "U" (at 0 0 0)) (property "Value" "S{i}" (at 0 0 0)))"#,
                i - 1
            ));
            syms.push('\n');
        }
        syms.push(')');
        let (deep_cells, ver) = cells_of(&syms);
        let s0_idx = idx_of(&deep_cells, "S0");
        let s10_idx = idx_of(&deep_cells, "S10");

        // Same-lib S10 over S0 and S0 over S10 both refused.
        assert!(
            plan_save_symbol_as(
                &deep_cells,
                s10_idx,
                Path::new("deep.kicad_sym"),
                ver,
                &deep_cells,
                ver,
                true,
                "S0",
                false,
                ConflictStrategy::Overwrite,
            )
            .unwrap_err()
            .contains("descends from")
        );
        assert!(
            plan_save_symbol_as(
                &deep_cells,
                s0_idx,
                Path::new("deep.kicad_sym"),
                ver,
                &deep_cells,
                ver,
                true,
                "S10",
                false,
                ConflictStrategy::Overwrite,
            )
            .unwrap_err()
            .contains("descendent of it")
        );
        // Cross-library saves all 11 symbols in root-to-leaf order.
        let deep_plan = plan_save_symbol_as(
            &deep_cells,
            s10_idx,
            Path::new("deep.kicad_sym"),
            ver,
            &[],
            ver,
            false,
            "S10Copy",
            false,
            ConflictStrategy::Refuse,
        )
        .unwrap();
        assert_eq!(deep_plan.target_symbols.len(), 11);
        assert_eq!(deep_plan.target_symbols[0].arg(0), "S0");
        assert_eq!(deep_plan.target_symbols[10].arg(0), "S10Copy");

        // 2. Incoming-chain internal collision: Base <- Mid <- Leaf saved as "Mid" into empty target.
        let (src_cells, src_ver) = cells_of(DERIVED_LIB);
        let leaf_idx = idx_of(&src_cells, "Leaf");
        for strat in [ConflictStrategy::Refuse, ConflictStrategy::Overwrite] {
            let err = plan_save_symbol_as(
                &src_cells,
                leaf_idx,
                Path::new("src.kicad_sym"),
                src_ver,
                &[],
                src_ver,
                false,
                "Mid",
                false,
                strat,
            )
            .unwrap_err();
            assert!(err.contains("collides with ancestor"), "got: {err}");
        }
        // Rename All suffixes every symbol in the chain starting at _1 (no self-extends cycle).
        let renamed = plan_save_symbol_as(
            &src_cells,
            leaf_idx,
            Path::new("src.kicad_sym"),
            src_ver,
            &[],
            src_ver,
            false,
            "Mid",
            false,
            ConflictStrategy::RenameAll,
        )
        .unwrap();
        let rnames: Vec<String> = renamed.target_symbols.iter().map(|s| s.arg(0)).collect();
        assert_eq!(rnames, vec!["Root_1", "Mid_1", "Mid_2"]);
        assert_eq!(
            renamed.target_symbols[1].get("extends").unwrap().arg(0),
            "Root_1"
        );
        assert_eq!(
            renamed.target_symbols[2].get("extends").unwrap().arg(0),
            "Mid_1"
        );
        // Flatten on allows a single independent Mid.
        let flat_mid = plan_save_symbol_as(
            &src_cells,
            leaf_idx,
            Path::new("src.kicad_sym"),
            src_ver,
            &[],
            src_ver,
            false,
            "Mid",
            true,
            ConflictStrategy::Refuse,
        )
        .unwrap();
        assert_eq!(flat_mid.target_symbols.len(), 1);
        assert_eq!(flat_mid.target_symbols[0].arg(0), "Mid");
        assert!(flat_mid.target_symbols[0].get("extends").is_none());

        // 3. Case-changing Overwrite (BASE -> Root -> no, BASE -> Base) updates dependant (extends "BASE") -> "Base".
        let dst_case_text = r#"(kicad_symbol_lib (version 20251024)
            (symbol "ROOT" (property "Value" "ROOT"))
            (symbol "ExternalChild" (extends "ROOT") (property "Value" "ExternalChild"))
        )"#;
        let (dst_cells, dst_ver) = cells_of(dst_case_text);
        let root_idx = idx_of(&src_cells, "Root");
        let ov = plan_save_symbol_as(
            &src_cells,
            root_idx,
            Path::new("src.kicad_sym"),
            src_ver,
            &dst_cells,
            dst_ver,
            false,
            "Root",
            false,
            ConflictStrategy::Overwrite,
        )
        .unwrap();
        assert_eq!(ov.affected_dependants, vec!["ExternalChild".to_string()]);
        let merged = apply_plan_to_library_text(dst_case_text, &ov).unwrap();
        let parsed = sexpr::parse(&merged).unwrap();
        let ext_child = parsed
            .all("symbol")
            .find(|s| s.arg(0) == "ExternalChild")
            .unwrap();
        assert_eq!(ext_child.get("extends").unwrap().arg(0), "Root");

        // 3b. Same-library .kicad_symdir refuses overwriting an unrelated symbol living in a sibling file.
        let sdir = std::env::temp_dir().join(format!(
            "kb_save_sym_sib_ov_{}.kicad_symdir",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&sdir);
        std::fs::create_dir_all(&sdir).unwrap();
        let a_path = sdir.join("A.kicad_sym");
        let b_path = sdir.join("B.kicad_sym");
        let a_text = r#"(kicad_symbol_lib (version 20251024) (symbol "A" (property "Value" "A")))"#;
        std::fs::write(&a_path, a_text).unwrap();
        std::fs::write(
            &b_path,
            r#"(kicad_symbol_lib (version 20251024) (symbol "B" (property "Value" "B")))"#,
        )
        .unwrap();
        let (a_cells, a_ver) = cells_of(a_text);
        let err = plan_save_symbol_as(
            &a_cells,
            idx_of(&a_cells, "A"),
            &a_path,
            a_ver,
            &a_cells,
            a_ver,
            true,
            "B",
            false,
            ConflictStrategy::Overwrite,
        )
        .unwrap_err();
        assert!(err.contains("sibling symbol 'B'"), "got: {err}");
        let _ = std::fs::remove_dir_all(&sdir);

        // 4. Stale digest before atomic write refuses without clobbering external edit.
        let dir = std::env::temp_dir().join(format!("kb_save_sym_digest_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("Dest.kicad_sym");
        let initial = "(kicad_symbol_lib (version 20251024))";
        let external = "(kicad_symbol_lib (version 20251024) (symbol \"Other\"))";
        std::fs::write(&target, initial).unwrap();
        let digest = bytes_digest(initial.as_bytes());
        std::fs::write(&target, external).unwrap();
        let err = write_library_atomic(&target, "(kicad_symbol_lib)", Some(digest)).unwrap_err();
        assert!(err.contains("changed on disk"), "got: {err}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), external);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
