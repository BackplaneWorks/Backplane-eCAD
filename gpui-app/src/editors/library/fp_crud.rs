//! KiCad's Footprint Library Editor CRUD helpers:
//! - `pcbnew.ModuleEditor.duplicateFootprint` (`footprint_editor_control.cpp:466-485`,
//!   `footprint_libraries_utils.cpp:919-958`)
//! - `pcbnew.ModuleEditor.renameFootprint` (`footprint_editor_control.cpp:488-595`,
//!   `footprint_libraries_utils.cpp:848-871`)
//! - `pcbnew.ModuleEditor.deleteFootprint` (`footprint_editor_control.cpp:599-615`,
//!   `footprint_libraries_utils.cpp:631-680`)
use crate::editors::sexpr::{Sexpr, quote};
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Process-wide internal footprint clipboard matching KiCad's `FOOTPRINT_EDITOR_CONTROL::m_copiedFootprint`
/// (`footprint_editor_control.cpp:422-463`): stores `(sexpr_text, live_file_stem)` so Paste uses
/// the live `.kicad_mod` filename stem (`pcb_io_kicad_sexpr.cpp:261-269`), survives closing the
/// source editor on Cut, and leaves the OS system clipboard untouched.
static COPIED_FOOTPRINT: Mutex<Option<(String, String)>> = Mutex::new(None);

pub(super) fn set_copied_footprint(text: String, base_name: String) {
    if let Ok(mut slot) = COPIED_FOOTPRINT.lock() {
        *slot = Some((text, base_name));
    }
}

pub(super) fn get_copied_footprint() -> Option<(String, String)> {
    COPIED_FOOTPRINT.lock().ok().and_then(|slot| slot.clone())
}

fn ensure_extension(mut path: PathBuf, ext: &str) -> (PathBuf, bool) {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
    {
        (path, false)
    } else {
        path.as_mut_os_string().push(format!(".{ext}"));
        (path, true)
    }
}

fn is_same_file_path(src: &Path, dest: &Path) -> bool {
    if src == dest {
        return true;
    }
    match (std::fs::canonicalize(src), std::fs::canonicalize(dest)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Validate a footprint name for use as a `.kicad_mod` stem, matching `LibDoc::create_footprint`
/// and guarding against Windows trailing-dot/space filename stripping.
pub(super) fn validate_footprint_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty()
        || name.trim() != name
        || name.starts_with('.')
        || name.ends_with('.')
        || name.contains([':', '/', '\\', '"', '<', '>', '|', '?', '*'])
        || name.chars().any(char::is_control)
    {
        return Err("Choose a valid footprint name.".into());
    }
    Ok(())
}

/// Extract the bare footprint item name (stripping any `lib:` prefix) from a footprint node.
pub(super) fn footprint_item_name(fp: &Sexpr) -> String {
    let raw = fp.arg(0);
    match raw.rsplit_once(':') {
        Some((_, item)) => item.to_owned(),
        None => raw,
    }
}

fn find_footprint_node(root: &Sexpr) -> Result<&Sexpr, String> {
    match root.key() {
        "footprint" | "module" => Ok(root),
        "kicad_footprint_lib" => root
            .all("footprint")
            .next()
            .ok_or_else(|| "Library wrapper contains no footprint.".into()),
        other => Err(format!("Not a footprint document ({other:?}).")),
    }
}

pub(super) fn rewrite_single_footprint(
    fp: &Sexpr,
    old_item_name: &str,
    new_name: &str,
) -> Result<Sexpr, String> {
    validate_footprint_name(new_name)?;
    let Sexpr::List(items) = fp else {
        return Err("Footprint node is not a list.".into());
    };
    if items.len() < 2 || !matches!(fp.key(), "footprint" | "module") {
        return Err("Malformed footprint node.".into());
    }
    let mut out = Vec::with_capacity(items.len());
    out.push(items[0].clone());
    out.push(quote(new_name));
    for child in &items[2..] {
        if !old_item_name.is_empty() && child.key() == "property" && child.arg(0) == "Value" {
            if let Sexpr::List(p) = child
                && p.len() >= 3
                && child.arg(1) == old_item_name
            {
                let mut np = p.clone();
                np[2] = quote(new_name);
                out.push(Sexpr::List(np));
                continue;
            }
        } else if !old_item_name.is_empty() && child.key() == "fp_text" && child.arg(0) == "value" {
            if let Sexpr::List(p) = child {
                let val_idx = if matches!(p.get(2), Some(Sexpr::Atom(a)) if a == "locked")
                    && matches!(p.get(3), Some(Sexpr::Atom(_)))
                {
                    3
                } else {
                    2
                };
                if p.len() > val_idx && child.arg(val_idx - 1) == old_item_name {
                    let mut np = p.clone();
                    np[val_idx] = quote(new_name);
                    out.push(Sexpr::List(np));
                    continue;
                }
            }
        }
        out.push(child.clone());
    }
    Ok(Sexpr::List(out))
}

/// Rewrite the footprint name (and matching `Value` property / legacy `fp_text value`) in either
/// a direct `(footprint ...)`/`(module ...)` or a `(kicad_footprint_lib ...)` wrapper.
pub(super) fn rewrite_footprint_name(
    root: &Sexpr,
    old_item_name: &str,
    new_name: &str,
) -> Result<Sexpr, String> {
    validate_footprint_name(new_name)?;
    match root.key() {
        "footprint" | "module" => rewrite_single_footprint(root, old_item_name, new_name),
        "kicad_footprint_lib" => {
            let Sexpr::List(items) = root else {
                return Err("Malformed footprint library wrapper.".into());
            };
            let mut replaced = false;
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                if !replaced && matches!(item.key(), "footprint" | "module") {
                    out.push(rewrite_single_footprint(item, old_item_name, new_name)?);
                    replaced = true;
                } else {
                    out.push(item.clone());
                }
            }
            if !replaced {
                return Err("Library wrapper contains no footprint.".into());
            }
            Ok(Sexpr::List(out))
        }
        other => Err(format!("Not a footprint document ({other:?}).")),
    }
}

fn rewrite_footprint_id_only(root: &Sexpr, new_name: &str) -> Result<Sexpr, String> {
    validate_footprint_name(new_name)?;
    let rewrite_fp = |fp: &Sexpr| -> Result<Sexpr, String> {
        let Sexpr::List(items) = fp else {
            return Err("Footprint node is not a list.".into());
        };
        if items.len() < 2 || !matches!(fp.key(), "footprint" | "module") {
            return Err("Malformed footprint node.".into());
        }
        let mut out = items.clone();
        out[1] = quote(new_name);
        Ok(Sexpr::List(out))
    };
    match root.key() {
        "footprint" | "module" => rewrite_fp(root),
        "kicad_footprint_lib" => {
            let Sexpr::List(items) = root else {
                return Err("Malformed footprint library wrapper.".into());
            };
            let mut replaced = false;
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                if !replaced && matches!(item.key(), "footprint" | "module") {
                    out.push(rewrite_fp(item)?);
                    replaced = true;
                } else {
                    out.push(item.clone());
                }
            }
            if !replaced {
                return Err("Library wrapper contains no footprint.".into());
            }
            Ok(Sexpr::List(out))
        }
        other => Err(format!("Not a footprint document ({other:?}).")),
    }
}

/// Collect lowercased stems of all `.kicad_mod` entries in `dir`, optionally excluding ONLY the
/// exact file `exclude_path` (checked by canonical path identity, never by case-folded name).
fn existing_mod_stems_lower(dir: &Path, exclude_path: Option<&Path>) -> Result<BTreeSet<String>, String> {
    let mut stems = BTreeSet::new();
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("Cannot read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Cannot read entry in {}: {e}", dir.display()))?;
        let p = entry.path();
        if let Some(ex) = exclude_path
            && is_same_file_path(&p, ex)
        {
            continue;
        }
        if p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("kicad_mod"))
            && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
        {
            stems.insert(stem.to_lowercase());
        }
    }
    Ok(stems)
}

/// Pick the next unused `{base_name}_{i}` (`i = 1, 2, ...`) in `dir`, matching case-insensitively
/// (Unicode lowercase) against existing `.kicad_mod` files on disk AND any `reserved_stems_lower`
/// (e.g. pending unsaved rename destinations in open editors) (`footprint_libraries_utils.cpp:945-948`).
pub(super) fn next_duplicate_name(
    dir: &Path,
    base_name: &str,
    reserved_stems_lower: &BTreeSet<String>,
) -> Result<String, String> {
    let mut existing = existing_mod_stems_lower(dir, None)?;
    for s in reserved_stems_lower {
        existing.insert(s.to_lowercase());
    }
    for i in 1u64.. {
        let cand = format!("{base_name}_{i}");
        if !existing.contains(&cand.to_lowercase()) {
            return Ok(cand);
        }
    }
    Err("No free footprint duplicate name available.".into())
}

fn same_dir(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

pub(super) fn check_writable(path: &Path) -> Result<(), String> {
    if path.exists() {
        let meta = std::fs::metadata(path)
            .map_err(|e| format!("Cannot inspect {}: {e}", path.display()))?;
        if meta.permissions().readonly() {
            return Err(format!("{} is read-only.", path.display()));
        }
    }
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let dmeta = std::fs::metadata(dir)
            .map_err(|e| format!("Cannot inspect {}: {e}", dir.display()))?;
        if dmeta.permissions().readonly() {
            return Err(format!("Library folder {} is read-only.", dir.display()));
        }
    }
    Ok(())
}

/// Write `text` atomically into `dir` and persist without clobbering `dest`.
/// Copies permissions from `mode_from` or falls back to `fallback_mode` (defaulting to `0o644`
/// on Unix so newly created/recreated files never inherit `NamedTempFile`'s `0600`), ensures the
/// owner write bit, and calls `sync_all()` before persisting.
fn write_temp_with_perms(
    dir: &Path,
    text: &str,
    mode_from: Option<&Path>,
    fallback_mode: Option<u32>,
) -> Result<tempfile::NamedTempFile, String> {
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    tmp.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    let mut applied = false;
    if let Some(src) = mode_from
        && let Ok(meta) = std::fs::metadata(src)
    {
        let mut perms = meta.permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            perms.set_mode(perms.mode() | 0o200);
        }
        #[cfg(not(unix))]
        if perms.readonly() {
            perms.set_readonly(false);
        }
        let _ = tmp.as_file().set_permissions(perms);
        applied = true;
    }
    #[cfg(unix)]
    if !applied {
        use std::os::unix::fs::PermissionsExt;
        let mode = fallback_mode.unwrap_or(0o644) | 0o200;
        let _ = tmp.as_file().set_permissions(std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = (applied, fallback_mode);
    tmp.as_file().sync_all().map_err(|e| e.to_string())?;
    Ok(tmp)
}

fn write_atomic_noclobber(
    dir: &Path,
    dest: &Path,
    text: &str,
    mode_from: Option<&Path>,
    fallback_mode: Option<u32>,
) -> Result<(), String> {
    let tmp = write_temp_with_perms(dir, text, mode_from, fallback_mode)?;
    tmp.persist_noclobber(dest)
        .map_err(|e| format!("Cannot save {}: {}", dest.display(), e.error))?;
    Ok(())
}

/// Duplicate the open footprint (preserving unsaved in-memory edits in `root`) into the same
/// directory as `origin_path` under the next free `{live_stem}_{i}.kicad_mod`.
/// Seeds naming from `live_path` (so a pending rename `A -> A_1` duplicates to `A_1_1` instead of
/// colliding with `A_1`), keeps `origin_path` for folder & permissions, and reserves both
/// `live_path`/`origin_path` and any `reserved_stems_lower` from other open editors in the folder.
pub(super) fn duplicate_footprint_to_dir(
    root: &Sexpr,
    live_path: &Path,
    origin_path: &Path,
    reserved_stems_lower: &BTreeSet<String>,
    fallback_mode: Option<u32>,
) -> Result<(PathBuf, String), String> {
    let fp = find_footprint_node(root)?;
    let dir = origin_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| live_path.parent().filter(|p| !p.as_os_str().is_empty()))
        .ok_or_else(|| format!("Cannot determine library folder for {}.", origin_path.display()))?;
    if !dir.is_dir() {
        return Err(format!("Library folder does not exist: {}.", dir.display()));
    }
    let stem = live_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| footprint_item_name(fp));
    if stem.is_empty() {
        return Err("Cannot determine footprint name to duplicate.".into());
    }
    let old_item = {
        let item = footprint_item_name(fp);
        if item.is_empty() { stem.clone() } else { item }
    };
    let mut reserved = reserved_stems_lower.clone();
    reserved.insert(stem.to_lowercase());
    if let Some(orig_stem) = origin_path.file_stem().and_then(|s| s.to_str()) {
        reserved.insert(orig_stem.to_lowercase());
    }
    let new_name = next_duplicate_name(dir, &stem, &reserved)?;
    let rewritten = rewrite_footprint_name(root, &old_item, &new_name)?;
    let text = rewritten.to_file();
    let dest = dir.join(format!("{new_name}.kicad_mod"));
    let mode_src = origin_path.exists().then_some(origin_path);
    write_atomic_noclobber(dir, &dest, &text, mode_src, fallback_mode)?;
    Ok((dest, new_name))
}

/// Paste a `.kicad_mod` footprint from the internal buffer into `target_dir`, using `preferred_name`
/// (the source `.kicad_mod` live file stem per `pcb_io_kicad_sexpr.cpp:261-269`, falling back to
/// the node's item name only when empty), appending `_copy` until unused across disk entries and
/// `reserved_stems_lower` (`footprint_editor_control.cpp:443-463`).
/// Updates only the footprint ID (`SetFPID`) and writes atomically without clobbering.
pub(super) fn paste_footprint_to_dir(
    clip_text: &str,
    preferred_name: Option<&str>,
    target_dir: &Path,
    reserved_stems_lower: &BTreeSet<String>,
    fallback_mode: Option<u32>,
) -> Result<(PathBuf, String), String> {
    let trimmed = clip_text.trim();
    if trimmed.is_empty() {
        return Err("No copied footprint to paste.".into());
    }
    let root = crate::editors::sexpr::parse(trimmed)
        .map_err(|_| "Copied buffer does not contain a KiCad footprint.".to_owned())?;
    let fp = find_footprint_node(&root)
        .map_err(|_| "Copied buffer does not contain a KiCad footprint.".to_owned())?;
    if !target_dir.is_dir() {
        return Err(format!("Library folder does not exist: {}.", target_dir.display()));
    }
    let dmeta = std::fs::metadata(target_dir)
        .map_err(|e| format!("Cannot inspect {}: {e}", target_dir.display()))?;
    if dmeta.permissions().readonly() {
        return Err(format!("Library folder {} is read-only.", target_dir.display()));
    }
    let base_name = preferred_name
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| footprint_item_name(fp));
    validate_footprint_name(&base_name)?;
    let mut existing = existing_mod_stems_lower(target_dir, None)?;
    for s in reserved_stems_lower {
        existing.insert(s.to_lowercase());
    }
    let mut new_name = base_name;
    while existing.contains(&new_name.to_lowercase()) {
        new_name.push_str("_copy");
    }
    let rewritten = rewrite_footprint_id_only(&root, &new_name)?;
    let text = rewritten.to_file();
    let dest = target_dir.join(format!("{new_name}.kicad_mod"));
    write_atomic_noclobber(target_dir, &dest, &text, None, fallback_mode)?;
    Ok((dest, new_name))
}

/// Validate a rename destination path in the same directory as `origin_path`, checking case-folded
/// collisions against every sibling `.kicad_mod` (excluding ONLY the exact `origin_path` file)
/// AND any `reserved_stems_lower` from other open editors in the same folder.
/// Returns `(normalized_dest, new_name, changed_vs_current)`.
pub(super) fn validate_rename_target(
    origin_path: &Path,
    current_path: &Path,
    chosen_dest: PathBuf,
    reserved_stems_lower: &BTreeSet<String>,
) -> Result<(PathBuf, String, bool), String> {
    check_writable(origin_path)?;
    let old_dir = origin_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| format!("Cannot determine library folder for {}.", origin_path.display()))?;
    let (dest, _) = ensure_extension(chosen_dest, "kicad_mod");
    let dest_dir = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| "Choose a valid footprint name.".to_owned())?;
    if !same_dir(old_dir, dest_dir) {
        return Err("Rename Footprint must stay in the same library directory.".into());
    }
    let new_name = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "Choose a valid footprint name.".to_owned())?;
    validate_footprint_name(new_name)?;
    let cur_stem = current_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if new_name == cur_stem {
        return Ok((current_path.to_owned(), new_name.to_owned(), false));
    }
    let mut existing = existing_mod_stems_lower(old_dir, Some(origin_path))?;
    for s in reserved_stems_lower {
        existing.insert(s.to_lowercase());
    }
    if existing.contains(&new_name.to_lowercase()) {
        return Err(format!("Footprint '{new_name}' already exists in this library."));
    }
    let final_dest = old_dir.join(format!("{new_name}.kicad_mod"));
    Ok((final_dest, new_name.to_owned(), true))
}

/// Persist a deferred footprint rename on Save (`footprint_libraries_utils.cpp:848-871`).
/// - On a case-insensitive volume where `origin_path` and `dest_path` refer to the same file,
///   atomically replaces `origin_path` with the temp file (never leaving zero copies) and then
///   renames `origin_path` to `dest_path` to update casing.
/// - Otherwise writes `dest_path` via `persist_noclobber` BEFORE removing `origin_path`, and
///   refuses `AlreadyExists` without ever deleting `origin_path`.
/// Returns `Ok(None)` on full success, or `Ok(Some(warning))` if `dest_path` was safely saved
/// on disk but removing the leftover `origin_path` failed.
pub(super) fn persist_renamed_footprint(
    origin_path: &Path,
    dest_path: &Path,
    text: &str,
    fallback_mode: Option<u32>,
) -> Result<Option<String>, String> {
    check_writable(origin_path)?;
    let dir = origin_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| format!("Cannot determine library folder for {}.", origin_path.display()))?;
    let new_name = dest_path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "Choose a valid footprint name.".to_owned())?;
    validate_footprint_name(new_name)?;
    let existing = existing_mod_stems_lower(dir, Some(origin_path))?;
    if existing.contains(&new_name.to_lowercase()) {
        return Err(format!("Footprint '{new_name}' already exists in this library."));
    }
    if is_same_file_path(origin_path, dest_path) {
        let tmp = write_temp_with_perms(dir, text, Some(origin_path), fallback_mode)?;
        tmp.persist(origin_path)
            .map_err(|e| format!("Cannot save {}: {}", origin_path.display(), e.error))?;
        if origin_path != dest_path {
            std::fs::rename(origin_path, dest_path).map_err(|e| {
                format!(
                    "Saved {} but could not rename to {}: {e}",
                    origin_path.display(),
                    dest_path.display()
                )
            })?;
        }
        return Ok(None);
    }
    write_atomic_noclobber(dir, dest_path, text, Some(origin_path), fallback_mode)?;
    if origin_path.exists() {
        if let Err(e) = std::fs::remove_file(origin_path) {
            return Ok(Some(format!(
                "Saved {}, but could not remove old file {}: {e}",
                dest_path.display(),
                origin_path.display()
            )));
        }
    }
    Ok(None)
}

/// Write a footprint anew at `dest_path` without clobbering any existing file or case-folded
/// `.kicad_mod` sibling (used when confirming Save after `origin_path` was deleted elsewhere).
pub(super) fn write_new_footprint_noclobber(
    dest_path: &Path,
    text: &str,
    fallback_mode: Option<u32>,
) -> Result<(), String> {
    let dir = dest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| format!("Cannot determine library folder for {}.", dest_path.display()))?;
    if !dir.is_dir() {
        return Err(format!("Library folder does not exist: {}.", dir.display()));
    }
    let dmeta = std::fs::metadata(dir)
        .map_err(|e| format!("Cannot inspect {}: {e}", dir.display()))?;
    if dmeta.permissions().readonly() {
        return Err(format!("Library folder {} is read-only.", dir.display()));
    }
    let new_name = dest_path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "Choose a valid footprint name.".to_owned())?;
    validate_footprint_name(new_name)?;
    let existing = existing_mod_stems_lower(dir, None)?;
    if existing.contains(&new_name.to_lowercase()) {
        return Err(format!("Footprint '{new_name}' already exists in this library."));
    }
    write_atomic_noclobber(dir, dest_path, text, None, fallback_mode)
}

fn bytes_digest(bytes: &[u8]) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// Delete a `.kicad_mod` footprint file from disk after rechecking writability and that the
/// on-disk digest matches `expected_digest` (`pcbnew.ModuleEditor.deleteFootprint`).
pub(super) fn delete_footprint_checked(path: &Path, expected_digest: u64) -> Result<String, String> {
    if !path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("kicad_mod"))
    {
        return Err(format!("{} is not a .kicad_mod footprint file.", path.display()));
    }
    if !path.is_file() {
        return Err(format!("Footprint file does not exist: {}.", path.display()));
    }
    check_writable(path)?;
    let bytes = std::fs::read(path)
        .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    if bytes_digest(&bytes) != expected_digest {
        return Err(format!(
            "{} changed on disk since it was opened; delete cancelled.",
            path.display()
        ));
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_owned();
    std::fs::remove_file(path)
        .map_err(|e| format!("Cannot delete {}: {e}", path.display()))?;
    Ok(stem)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::library::LibDoc;
    use crate::editors::sexpr;

    #[test]
    fn validates_footprint_names() {
        assert!(validate_footprint_name("R_0603_1608Metric").is_ok());
        assert!(validate_footprint_name("LM1117-3.3").is_ok());
        for bad in [
            "",
            "   ",
            " R_0603",
            "R_0603 ",
            ".hidden",
            "bad.",
            "a/b",
            "a\\b",
            "a:b",
            "a*b",
            "a\nb",
        ] {
            assert!(validate_footprint_name(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn rewrites_modern_legacy_locked_and_wrapped_footprints() {
        let modern = sexpr::parse(
            r#"(footprint "R_0603" (layer "F.Cu") (property "Reference" "REF**") (property "Value" "R_0603"))"#,
        )
        .unwrap();
        let out = rewrite_footprint_name(&modern, "R_0603", "R_0603_1").unwrap();
        assert_eq!(out.arg(0), "R_0603_1");
        let val = out.all("property").find(|p| p.arg(0) == "Value").unwrap();
        assert_eq!(val.arg(1), "R_0603_1");

        // Distinct Value is preserved.
        let custom = sexpr::parse(r#"(footprint "R_0603" (property "Value" "10k"))"#).unwrap();
        let out_custom = rewrite_footprint_name(&custom, "R_0603", "R_0603_1").unwrap();
        assert_eq!(out_custom.arg(0), "R_0603_1");
        assert_eq!(
            out_custom.all("property").find(|p| p.arg(0) == "Value").unwrap().arg(1),
            "10k"
        );

        // Legacy module + fp_text value locked.
        let legacy = sexpr::parse(
            r#"(module "MyLib:C_0402" (fp_text value locked "C_0402" (at 0 0)))"#,
        )
        .unwrap();
        let old_item = footprint_item_name(&legacy);
        assert_eq!(old_item, "C_0402");
        let out_leg = rewrite_footprint_name(&legacy, &old_item, "C_0402_New").unwrap();
        assert_eq!(out_leg.arg(0), "C_0402_New");
        let fpt = out_leg.all("fp_text").next().unwrap();
        assert_eq!(fpt.arg(2), "C_0402_New");

        // Wrapped kicad_footprint_lib preserves wrapper & version.
        let wrapped = sexpr::parse(
            r#"(kicad_footprint_lib (version 20261031) (footprint "U1" (property "Value" "U1")))"#,
        )
        .unwrap();
        let out_wrap = rewrite_footprint_name(&wrapped, "U1", "U1_1").unwrap();
        assert_eq!(out_wrap.key(), "kicad_footprint_lib");
        assert_eq!(out_wrap.get("version").unwrap().arg(0), "20261031");
        let inner = out_wrap.all("footprint").next().unwrap();
        assert_eq!(inner.arg(0), "U1_1");
        assert_eq!(inner.all("property").next().unwrap().arg(1), "U1_1");
    }

    #[test]
    fn duplicate_deferred_rename_and_checked_delete_controls() {
        let base = std::env::temp_dir().join(format!("bp-fp-crud-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let pretty = base.join("Test.pretty");
        let other_dir = base.join("Other.pretty");
        std::fs::create_dir_all(&pretty).unwrap();
        std::fs::create_dir_all(&other_dir).unwrap();

        let src = pretty.join("R_0603.kicad_mod");
        let src_text = r#"(footprint "R_0603" (layer "F.Cu") (property "Value" "R_0603"))"#;
        std::fs::write(&src, src_text).unwrap();
        // Pre-populate case-insensitive collision r_0603_1.KICAD_MOD so duplicate skips to _2.
        std::fs::write(pretty.join("r_0603_1.KICAD_MOD"), src_text).unwrap();

        let live = sexpr::parse(
            r#"(footprint "R_0603" (layer "B.Cu") (property "Value" "R_0603"))"#,
        )
        .unwrap();
        let (dup_path, dup_name) =
            duplicate_footprint_to_dir(&live, &src, &src, &BTreeSet::new(), None).unwrap();
        assert_eq!(dup_name, "R_0603_2");
        assert_eq!(dup_path, pretty.join("R_0603_2.kicad_mod"));
        let dup_tree = sexpr::parse(&std::fs::read_to_string(&dup_path).unwrap()).unwrap();
        assert_eq!(dup_tree.arg(0), "R_0603_2");
        assert_eq!(dup_tree.get("layer").unwrap().arg(0), "B.Cu");

        // Deferred rename via LibDoc: Rename -> Discard leaves original untouched.
        let mut doc = LibDoc::open(&dup_path).unwrap();
        assert!(!doc.dirty());
        let (_, changed) = doc.rename_footprint(pretty.join("LM1117-3.3"), &BTreeSet::new()).unwrap();
        assert!(changed);
        assert!(doc.dirty());
        assert_eq!(doc.path, pretty.join("LM1117-3.3.kicad_mod"));
        assert!(dup_path.exists(), "original must remain on disk until Save");
        assert!(!pretty.join("LM1117-3.3.kicad_mod").exists());

        // Failed Save (collision appears before Save) preserves original file on disk.
        std::fs::write(pretty.join("LM1117-3.3.kicad_mod"), src_text).unwrap();
        assert!(doc.save(&mut None).is_err());
        assert!(dup_path.exists(), "original must survive failed Save");
        std::fs::remove_file(pretty.join("LM1117-3.3.kicad_mod")).unwrap();

        // Successful Save writes new file and removes old file.
        doc.save(&mut None).unwrap();
        assert!(!dup_path.exists());
        assert!(pretty.join("LM1117-3.3.kicad_mod").exists());
        assert!(!doc.dirty());
        let saved = sexpr::parse(&std::fs::read_to_string(&doc.path).unwrap()).unwrap();
        assert_eq!(saved.arg(0), "LM1117-3.3");
        assert_eq!(saved.all("property").next().unwrap().arg(1), "LM1117-3.3");

        // Case-sensitive Linux control: distinct foo.kicad_mod and Foo.KICAD_MOD refuse foo -> Foo
        // and preserve both files untouched.
        let foo_lower = pretty.join("foo.kicad_mod");
        let foo_upper = pretty.join("Foo.KICAD_MOD");
        let foo_a = r#"(footprint "foo" (layer "F.Cu") (property "Value" "foo"))"#;
        let foo_b = r#"(footprint "Foo" (layer "B.Cu") (property "Value" "Foo"))"#;
        std::fs::write(&foo_lower, foo_a).unwrap();
        std::fs::write(&foo_upper, foo_b).unwrap();
        if !is_same_file_path(&foo_lower, &foo_upper) {
            let mut foo_doc = LibDoc::open(&foo_lower).unwrap();
            assert!(foo_doc.rename_footprint(pretty.join("Foo.kicad_mod"), &BTreeSet::new()).is_err());
            assert_eq!(std::fs::read_to_string(&foo_lower).unwrap(), foo_a);
            assert_eq!(std::fs::read_to_string(&foo_upper).unwrap(), foo_b);
        }

        // Cross-directory rename is refused.
        assert!(doc.rename_footprint(other_dir.join("Moved.kicad_mod"), &BTreeSet::new()).is_err());

        // Checked delete refuses if file changed externally on disk since captured digest.
        let expected_digest = doc.held();
        std::fs::write(&doc.path, r#"(footprint "LM1117-3.3" (layer "B.Cu"))"#).unwrap();
        assert!(delete_footprint_checked(&doc.path, expected_digest).is_err());
        assert!(doc.path.exists());

        // Checked delete succeeds when on-disk digest matches.
        let fresh_doc = LibDoc::open(&doc.path).unwrap();
        let deleted = delete_footprint_checked(&fresh_doc.path, fresh_doc.held()).unwrap();
        assert_eq!(deleted, "LM1117-3.3");
        assert!(!fresh_doc.path.exists());

        // Read-only (0444) file is refused by both rename and delete, and Unix mode is preserved
        // on duplicate/rename instead of NamedTempFile's 0600.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let ro_path = pretty.join("ReadOnly.kicad_mod");
            std::fs::write(&ro_path, src_text).unwrap();
            std::fs::set_permissions(&ro_path, std::fs::Permissions::from_mode(0o444)).unwrap();
            let mut ro_doc = LibDoc::open(&ro_path).unwrap();
            assert!(ro_doc.rename_footprint(pretty.join("ReadOnlyNew.kicad_mod"), &BTreeSet::new()).is_err());
            assert!(delete_footprint_checked(&ro_path, ro_doc.held()).is_err());
            assert!(ro_path.exists());
            std::fs::set_permissions(&ro_path, std::fs::Permissions::from_mode(0o644)).unwrap();

            // External disk edit after open is refused by deferred-rename Save.
            let mut ext_doc = LibDoc::open(&ro_path).unwrap();
            ext_doc.rename_footprint(pretty.join("RenamedMode.kicad_mod"), &BTreeSet::new()).unwrap();
            std::fs::write(&ro_path, r#"(footprint "ReadOnly" (layer "B.Cu"))"#).unwrap();
            assert!(ext_doc.save(&mut None).is_err());
            assert!(ro_path.exists());

            // Permissions (0644) are preserved on duplicate (not 0600).
            let (dup_ro, _) =
                duplicate_footprint_to_dir(&live, &ro_path, &ro_path, &BTreeSet::new(), None).unwrap();
            let mode = std::fs::metadata(&dup_ro).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o644);

            // Pending rename A -> A_1 (unsaved) + Duplicate: seeds from live stem A_1 -> A_1_1
            // and never collides with A_1; discarding the rename keeps both A and A_1_1 intact.
            let a_path = pretty.join("A.kicad_mod");
            let a_text = r#"(footprint "A" (layer "F.Cu") (property "Value" "A"))"#;
            std::fs::write(&a_path, a_text).unwrap();
            let mut a_doc = LibDoc::open(&a_path).unwrap();
            a_doc.rename_footprint(pretty.join("A_1.kicad_mod"), &BTreeSet::new()).unwrap();
            // Rename collision against another editor's pending stem (reserved) is refused.
            let mut other_pending = BTreeSet::new();
            other_pending.insert("taken_pending".to_owned());
            assert!(a_doc.rename_footprint(pretty.join("Taken_Pending.kicad_mod"), &other_pending).is_err());

            let (a_dup, a_dup_name) = duplicate_footprint_to_dir(
                &a_doc.root_sexpr(),
                &a_doc.path,
                a_doc.origin_path(),
                &BTreeSet::new(),
                a_doc.origin_mode(),
            )
            .unwrap();
            assert_eq!(a_dup_name, "A_1_1");
            assert_eq!(a_dup, pretty.join("A_1_1.kicad_mod"));
            assert!(!pretty.join("A_1.kicad_mod").exists());
            assert!(a_path.exists());
            // Saving the pending rename A -> A_1 still succeeds cleanly!
            a_doc.save(&mut None).unwrap();
            assert!(pretty.join("A_1.kicad_mod").exists());
            assert!(!a_path.exists());

            // Unicode case-folding: über_1 reserved -> Duplicate on Über skips to Über_2.
            let mut uni_reserved = BTreeSet::new();
            uni_reserved.insert("über_1".to_owned());
            assert_eq!(next_duplicate_name(&pretty, "Über", &uni_reserved).unwrap(), "Über_2");

            // Paste footprint uses live file stem (even when inner node ID is invalid like "R*1"
            // or different like "Other"), appends _copy until unused, and preserves Value.
            let (pasted1, p1_name) = paste_footprint_to_dir(
                r#"(footprint "R*1" (layer "F.Cu") (property "Value" "OrigVal"))"#,
                Some("A_1"),
                &pretty,
                &BTreeSet::new(),
                Some(0o644),
            )
            .unwrap();
            assert_eq!(p1_name, "A_1_copy");
            let p1_tree = sexpr::parse(&std::fs::read_to_string(&pasted1).unwrap()).unwrap();
            assert_eq!(p1_tree.arg(0), "A_1_copy");
            assert_eq!(p1_tree.all("property").next().unwrap().arg(1), "OrigVal");
            let p1_mode = std::fs::metadata(&pasted1).unwrap().permissions().mode() & 0o777;
            assert_eq!(p1_mode, 0o644);
            let (pasted2, p2_name) = paste_footprint_to_dir(
                r#"(footprint "Other" (layer "F.Cu"))"#,
                Some("A_1"),
                &pretty,
                &BTreeSet::new(),
                Some(0o644),
            )
            .unwrap();
            assert_eq!(p2_name, "A_1_copy_copy");
            assert!(pasted2.exists());

            // Second-tab pending rename: parked editor reserves "A_1_2", so duplicating A_1 skips to A_1_3.
            let mut reserved = BTreeSet::new();
            reserved.insert("a_1_2".to_owned());
            let (a_dup2, a_dup2_name) = duplicate_footprint_to_dir(
                &a_doc.root_sexpr(),
                &a_doc.path,
                a_doc.origin_path(),
                &reserved,
                a_doc.origin_mode(),
            )
            .unwrap();
            assert_eq!(a_dup2_name, "A_1_3");
            assert!(a_dup2.exists());

            // Deleted-on-disk recovery controls:
            // (a) Stage A -> B, delete A, first Save warns, external B appears -> second Save
            //     refuses, keeps external B byte-identical, and leaves doc dirty.
            // (b) Undo B -> A between Saves -> token for B does NOT confirm A; asks again.
            // (c) A reappears with different content between Saves -> treated as changed on disk.
            std::fs::remove_file(&a_dup2).unwrap();
            let mut del_doc = LibDoc::open(&a_dup).unwrap();
            let b_dest = pretty.join("A_1_1_mod.kicad_mod");
            del_doc.rename_footprint(b_dest.clone(), &BTreeSet::new()).unwrap();
            std::fs::remove_file(&a_dup).unwrap();
            let mut seen = None;
            assert!(del_doc.save(&mut seen).is_err());
            assert!(seen.is_some());

            // (a) External B appears before second Save -> refused, B untouched, doc stays dirty.
            let external_b = r#"(footprint "A_1_1_mod" (layer "B.Cu") (descr "external"))"#;
            std::fs::write(&b_dest, external_b).unwrap();
            assert!(del_doc.save(&mut seen).is_err());
            assert_eq!(std::fs::read_to_string(&b_dest).unwrap(), external_b);
            assert!(del_doc.dirty());
            std::fs::remove_file(&b_dest).unwrap();

            // (b) First Save warns for B, then Undo reverts B -> A -> token must NOT write A!
            let mut seen_undo = None;
            assert!(del_doc.save(&mut seen_undo).is_err());
            assert!(seen_undo.is_some());
            assert!(del_doc.undo());
            assert!(del_doc.save(&mut seen_undo).is_err(), "token for B must not silently recreate A");
            assert!(!a_dup.exists());

            // (c) Re-stage B, first Save warns while A is missing, then A reappears with different
            //     content -> second Save must treat A as changed on disk, not confirmed write.
            assert!(del_doc.redo());
            let mut seen_reappear = None;
            assert!(del_doc.save(&mut seen_reappear).is_err());
            let reborn_a = r#"(footprint "A_1_1" (layer "B.Cu") (descr "reborn"))"#;
            std::fs::write(&a_dup, reborn_a).unwrap();
            let err = del_doc.save(&mut seen_reappear).unwrap_err();
            assert!(err.contains("changed on disk"), "unexpected error: {err}");
            assert!(!b_dest.exists());
            std::fs::remove_file(&a_dup).unwrap();

            // Clean two-step recreation when B does not exist succeeds and preserves origin mode (not 0600).
            let mut seen_ok = None;
            assert!(del_doc.save(&mut seen_ok).is_err());
            del_doc.save(&mut seen_ok).unwrap();
            assert!(b_dest.exists());
            assert!(!del_doc.dirty());
            let b_mode = std::fs::metadata(&b_dest).unwrap().permissions().mode() & 0o777;
            assert_ne!(b_mode, 0o600);

            // Same-file atomic-replace branch (used for case-only rename on case-insensitive FS)
            // updates content in place without removing the file first and preserves mode.
            let updated_text = r#"(footprint "ReadOnly" (layer "F.Cu") (property "Value" "ReadOnly"))"#;
            assert_eq!(persist_renamed_footprint(&ro_path, &ro_path, updated_text, None), Ok(None));
            assert_eq!(std::fs::read_to_string(&ro_path).unwrap(), updated_text);
            let mode_after = std::fs::metadata(&ro_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode_after, 0o644);

            // Undo after staged rename restores both path and clean state.
            let mut undo_doc = LibDoc::open(&ro_path).unwrap();
            assert!(undo_doc.rename_footprint(pretty.join("TempName.kicad_mod"), &BTreeSet::new()).unwrap().1);
            assert!(undo_doc.dirty());
            assert_eq!(undo_doc.path, pretty.join("TempName.kicad_mod"));
            assert!(undo_doc.undo());
            assert!(!undo_doc.dirty());
            assert_eq!(undo_doc.path, ro_path);
        }

        let _ = std::fs::remove_dir_all(&base);
    }
}
