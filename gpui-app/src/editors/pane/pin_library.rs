//! Pin / Unpin Library (`common.Control.pinLibrary`, `common.Control.unpinLibrary`,
//! `library_editor_control.cpp:190-240`, `project.cpp:340-400`).
//!
//! Persists and reads pinned symbol/footprint library nicknames in KiCad's settings files:
//! - Active `.kicad_pro` (`libraries.pinned_symbol_libs` / `libraries.pinned_footprint_libs`),
//!   only when a project is open
//! - `kicad_common.json` (`session.pinned_symbol_libs` / `session.pinned_fp_libs`)
//!
//! `SymbolBrowserState` reads these pinned lists to sort pinned libraries first.

use super::*;
use crate::editors::lib_tables;
use crate::editors::sexpr::{self, Sexpr};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Normalize a library editor's document origin path to the library root path
/// (`.kicad_sym` file, `.kicad_symdir` folder, or `.pretty` folder).
pub(crate) fn library_root_for_origin(origin: &Path, symbols: bool) -> PathBuf {
    if symbols {
        if let Some(parent) = origin.parent()
            && parent
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("kicad_symdir"))
        {
            return parent.to_path_buf();
        }
        origin.to_path_buf()
    } else {
        if origin
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("pretty"))
        {
            return origin.to_path_buf();
        }
        if let Some(parent) = origin.parent()
            && parent
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pretty"))
        {
            return parent.to_path_buf();
        }
        origin.to_path_buf()
    }
}

fn canonical_or_lexical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| {
        let mut out = PathBuf::new();
        for comp in p.components() {
            match comp {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    out.pop();
                }
                other => out.push(other.as_os_str()),
            }
        }
        out
    })
}

fn lib_row_is_disabled(lib: &Sexpr) -> bool {
    lib.get("disabled").is_some()
        || lib
            .items()
            .iter()
            .any(|c| matches!(c, Sexpr::Atom(a) if a == "disabled"))
}

const MAX_TABLE_INCLUDE_DEPTH: usize = 16;

fn lib_row_is_table(lib: &Sexpr) -> bool {
    lib.get("type")
        .map(|n| n.arg(0))
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("table"))
}

fn with_stock_template_vars(vars: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut out = vars.clone();
    let stock_template = crate::editors::symbol_browser::library_folders("SYMBOL")
        .into_iter()
        .filter_map(|d| d.parent().map(|p| p.join("template")))
        .find(|p| p.is_dir());
    if let Some(dir) = stock_template {
        let s = dir.to_string_lossy().into_owned();
        for key in [
            "KICAD10_TEMPLATE_DIR",
            "KICAD9_TEMPLATE_DIR",
            "KICAD8_TEMPLATE_DIR",
            "KICAD_TEMPLATE_DIR",
        ] {
            if std::env::var_os(key).is_none() && !out.contains_key(key) {
                out.insert(key.to_string(), s.clone());
            }
        }
    }
    out
}

fn expand_table_include_uri(
    raw: &str,
    containing_table: &Path,
    project_dir: Option<&Path>,
    symbols: bool,
    vars: &BTreeMap<String, String>,
) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let has_kiprjmod = trimmed.contains("${KIPRJMOD}") || trimmed.contains("$(KIPRJMOD)");
    if has_kiprjmod && project_dir.is_none() {
        return None;
    }
    // Expand `${KIPRJMOD}` / `$(KIPRJMOD)` explicitly so we can pass `Path::new("")` to
    // `lib_tables::resolved_with_vars` without it rebasing relative include URIs onto
    // `project_dir`; relative include URIs rebase onto the containing table's directory
    // (`library_manager.cpp:252-257`).
    let pre = if let Some(pd) = project_dir {
        let p = pd.to_string_lossy();
        trimmed
            .replace("${KIPRJMOD}", p.as_ref())
            .replace("$(KIPRJMOD)", p.as_ref())
    } else {
        trimmed.to_string()
    };
    let expanded = lib_tables::resolved_with_vars(&pre, Path::new(""), symbols, vars)?;
    if expanded.as_os_str().is_empty() {
        return None;
    }
    if expanded.is_absolute() {
        Some(expanded)
    } else {
        Some(
            containing_table
                .parent()
                .unwrap_or(Path::new(""))
                .join(expanded),
        )
    }
}

/// Flatten `table_path` in KiCad's `LIBRARY_MANAGER::listRows` order (expanding enabled
/// `(type "Table")` includes in place) into `(nickname, Option<canonical_path>)`, where `None`
/// marks a disabled or unresolvable entry that still reserves its nickname.
fn collect_table_rows(
    table_path: &Path,
    project_dir: Option<&Path>,
    symbols: bool,
    vars: &BTreeMap<String, String>,
    visited: &mut HashSet<PathBuf>,
    depth: usize,
    out: &mut Vec<(String, Option<PathBuf>)>,
) -> Result<(), String> {
    if depth > MAX_TABLE_INCLUDE_DEPTH {
        return Ok(());
    }
    let table_canon = canonical_or_lexical(table_path);
    if !visited.insert(table_canon) {
        return Ok(());
    }
    let text = std::fs::read_to_string(table_path)
        .map_err(|e| format!("Cannot read library table {}: {e}", table_path.display()))?;
    let root = sexpr::parse(&text)
        .map_err(|e| format!("Cannot parse library table {}: {e}", table_path.display()))?;
    let expected_head = if symbols {
        "sym_lib_table"
    } else {
        "fp_lib_table"
    };
    if root.key() != expected_head {
        return Err(format!(
            "Expected ({expected_head} ...) in {}, got ({} ...).",
            table_path.display(),
            root.key()
        ));
    }
    for lib in root.all("lib") {
        let disabled = lib_row_is_disabled(lib);
        if lib_row_is_table(lib) {
            if disabled {
                continue;
            }
            let uri = lib.get("uri").map(|n| n.arg(0)).unwrap_or_default();
            if let Some(nested_path) =
                expand_table_include_uri(&uri, table_path, project_dir, symbols, vars)
                && nested_path.is_file()
            {
                collect_table_rows(
                    &nested_path,
                    project_dir,
                    symbols,
                    vars,
                    visited,
                    depth + 1,
                    out,
                )?;
            }
            continue;
        }
        let name = lib.get("name").map(|n| n.arg(0)).unwrap_or_default();
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        if disabled {
            out.push((name.to_string(), None));
            continue;
        }
        let uri = lib.get("uri").map(|n| n.arg(0)).unwrap_or_default();
        let resolved = if uri.trim().is_empty() || (project_dir.is_none() && uri.contains("KIPRJMOD"))
        {
            None
        } else {
            lib_tables::resolved_with_vars(
                &uri,
                project_dir.unwrap_or(Path::new("")),
                symbols,
                vars,
            )
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| canonical_or_lexical(&p))
        };
        out.push((name.to_string(), resolved));
    }
    Ok(())
}

/// Resolve the KiCad library nickname for an open library origin path using KiCad's
/// `LIBRARY_MANAGER::listRows` precedence (`library_manager.cpp:1024-1088`): flatten global
/// then project tables (expanding enabled `(type "Table")` includes in place, rebasing relative
/// include URIs against each containing table's directory) with **last definition wins** per
/// nickname (including disabled rows). Falls back to the file stem only if unshadowed.
pub(crate) fn resolve_library_nickname(
    origin: &Path,
    symbols: bool,
    project_table: Option<&Path>,
    global_table: Option<&Path>,
    project_dir: Option<&Path>,
) -> Result<String, String> {
    let lib_root = library_root_for_origin(origin, symbols);
    let target_canon = canonical_or_lexical(&lib_root);
    let vars = with_stock_template_vars(&lib_tables::load_kicad_common_vars());
    let mut flat: Vec<(String, Option<PathBuf>)> = Vec::new();
    let mut visited = HashSet::new();

    // Global first, then project, matching `LIBRARY_MANAGER::listRows` so later rows override
    // earlier rows with the same nickname while preserving first-seen order. Each root gets its
    // own `visited` set (`library_manager.cpp:203, 235-244`) so a project Table re-including a
    // table already visited under global still overrides earlier global rows.
    if let Some(gt) = global_table
        && gt.exists()
    {
        collect_table_rows(gt, project_dir, symbols, &vars, &mut visited, 0, &mut flat)?;
    }
    visited.clear();
    if let Some(pt) = project_table
        && pt.exists()
    {
        collect_table_rows(pt, project_dir, symbols, &vars, &mut visited, 0, &mut flat)?;
    }

    let mut order: Vec<String> = Vec::new();
    let mut effective: std::collections::HashMap<String, Option<PathBuf>> =
        std::collections::HashMap::new();
    for (name, path) in flat {
        if !effective.contains_key(&name) {
            order.push(name.clone());
        }
        effective.insert(name, path);
    }

    for name in &order {
        if effective.get(name).and_then(|p| p.as_ref()) == Some(&target_canon) {
            return Ok(name.clone());
        }
    }

    let stem = lib_root
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Could not determine the active library's nickname.".to_string())?;
    if effective.contains_key(stem) {
        return Err(format!(
            "Cannot pin '{}': nickname '{stem}' is shadowed by another library table entry.",
            lib_root.display()
        ));
    }
    Ok(stem.to_string())
}

/// Update a pinned-library string array at `<section>.<key>` inside a KiCad JSON settings file
/// (`.kicad_pro` or `kicad_common.json`), preserving all other keys and refusing malformed
/// non-object/non-array/non-string shapes. Returns `(updated_json, changed)`.
pub(crate) fn update_pinned_list_json(
    text: &str,
    section: &str,
    key: &str,
    nickname: &str,
    pin: bool,
) -> Result<(String, bool), String> {
    let nickname = nickname.trim();
    if nickname.is_empty() {
        return Err("Library nickname is empty.".into());
    }
    let mut root: serde_json::Value = if text.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(text).map_err(|e| format!("Could not parse JSON settings: {e}"))?
    };
    let root_obj = root
        .as_object_mut()
        .ok_or("Settings root must be a JSON object.")?;
    let sec_val = root_obj
        .entry(section.to_string())
        .or_insert_with(|| serde_json::json!({}));
    let sec_obj = sec_val
        .as_object_mut()
        .ok_or_else(|| format!("Settings '{section}' must be a JSON object."))?;
    let list_val = sec_obj
        .entry(key.to_string())
        .or_insert_with(|| serde_json::json!([]));
    let list = list_val
        .as_array_mut()
        .ok_or_else(|| format!("Settings '{section}.{key}' must be a JSON array."))?;
    for item in list.iter() {
        if !item.is_string() {
            return Err(format!(
                "Settings '{section}.{key}' contains a non-string entry."
            ));
        }
    }

    let changed = if pin {
        if list.iter().any(|v| v.as_str() == Some(nickname)) {
            false
        } else {
            list.push(serde_json::Value::String(nickname.to_string()));
            true
        }
    } else {
        let before = list.len();
        list.retain(|v| v.as_str() != Some(nickname));
        list.len() != before
    };

    let mut out = serde_json::to_string_pretty(&root)
        .map_err(|e| format!("Could not serialize JSON settings: {e}"))?;
    out.push('\n');
    Ok((out, changed))
}

fn map_replace_error(path: &Path, err: std::io::Error) -> String {
    let msg = err.to_string();
    if msg.contains("Reopen the table") || msg.contains("changed on disk") {
        format!(
            "{} changed on disk while updating pinned libraries; try again.",
            path.display()
        )
    } else {
        format!("Cannot save {}: {msg}", path.display())
    }
}

fn create_json_noclobber(path: &Path, content: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("Invalid settings path: {}", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("Cannot create directory {}: {e}", parent.display()))?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("Cannot create temp file in {}: {e}", parent.display()))?;
    tmp.write_all(content.as_bytes())
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| format!("Cannot sync {}: {e}", path.display()))?;
    tmp.persist_noclobber(path).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            format!(
                "{} was created on disk while updating pinned libraries; try again.",
                path.display()
            )
        } else {
            format!("Cannot save {}: {}", path.display(), e.error)
        }
    })?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PinPersistOutcome {
    pub pro_changed: bool,
    pub common_changed: bool,
    pub common_error: Option<String>,
}

/// Preflight and apply pin/unpin to the active `.kicad_pro` (if open) and `kicad_common.json`
/// (if present), preserving file modes and symlinks via `crate::engine::replace_unchanged` and
/// using `persist_noclobber` when creating a new `kicad_common.json`.
pub(crate) fn persist_pin_library(
    nickname: &str,
    symbols: bool,
    pin: bool,
    project_file: Option<&Path>,
    common_settings_path: Option<&Path>,
) -> Result<PinPersistOutcome, String> {
    let pro_key = if symbols {
        "pinned_symbol_libs"
    } else {
        "pinned_footprint_libs"
    };
    let common_key = if symbols {
        "pinned_symbol_libs"
    } else {
        "pinned_fp_libs"
    };

    // Preflight both files before writing either.
    let pro_plan = if let Some(pro) = project_file {
        let orig_bytes = std::fs::read(pro)
            .map_err(|e| format!("Cannot read {}: {e}", pro.display()))?;
        let existing = String::from_utf8(orig_bytes.clone())
            .map_err(|e| format!("{} is not valid UTF-8: {e}", pro.display()))?;
        let (updated, changed) =
            update_pinned_list_json(&existing, "libraries", pro_key, nickname, pin)?;
        Some((pro, orig_bytes, updated, changed))
    } else {
        None
    };

    let common_plan = if let Some(common) = common_settings_path {
        let (orig_bytes, existing) = if common.exists() {
            let bytes = std::fs::read(common)
                .map_err(|e| format!("Cannot read {}: {e}", common.display()))?;
            let text = String::from_utf8(bytes.clone())
                .map_err(|e| format!("{} is not valid UTF-8: {e}", common.display()))?;
            (Some(bytes), text)
        } else {
            (None, String::new())
        };
        let (updated, changed) =
            update_pinned_list_json(&existing, "session", common_key, nickname, pin)?;
        Some((common, orig_bytes, updated, changed))
    } else {
        None
    };

    let mut pro_changed = false;
    if let Some((pro, orig_bytes, updated, changed)) = pro_plan
        && changed
    {
        crate::engine::replace_unchanged(pro, &orig_bytes, updated.as_bytes())
            .map_err(|e| map_replace_error(pro, e))?;
        pro_changed = true;
    }

    let mut common_changed = false;
    let mut common_error = None;
    if let Some((common, orig_bytes, updated, changed)) = common_plan
        && changed
    {
        let res = match orig_bytes {
            Some(orig) => crate::engine::replace_unchanged(common, &orig, updated.as_bytes())
                .map_err(|e| map_replace_error(common, e)),
            None => create_json_noclobber(common, &updated),
        };
        match res {
            Ok(()) => common_changed = true,
            Err(err) if pro_changed => common_error = Some(err),
            Err(err) => return Err(err),
        }
    }

    Ok(PinPersistOutcome {
        pro_changed,
        common_changed,
        common_error,
    })
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn pin_active_library(
        &mut self,
        pin: bool,
        cx: &mut Context<Self>,
    ) {
        let mode = self.mode();
        if !matches!(mode, EditorMode::Symbol | EditorMode::Footprint) {
            self.say(Err(
                "Pin / Unpin Library is available in the Symbol Editor and Footprint Editor only."
                    .into(),
            ));
            cx.notify();
            return;
        }
        let Some(lib_origin) = self
            .libraries
            .get(&mode)
            .map(|l| l.read(cx).doc.origin_path().to_path_buf())
        else {
            self.say(Err("Open a symbol or footprint library first.".into()));
            cx.notify();
            return;
        };
        let symbols = mode == EditorMode::Symbol;
        let table_name = if symbols { "sym-lib-table" } else { "fp-lib-table" };
        // Prefer the project file captured when the library editor was opened from a design
        // (`Edit in Library`, including `None` for a standalone schematic/board) so switching
        // between projects never writes to a stale `self.project`.
        let active_lib_id = self.libraries.get(&mode).map(Entity::entity_id);
        let project_file = match active_lib_id.and_then(|id| self.library_project.get(&id)) {
            Some(p) => p.as_ref().filter(|p| p.is_file()).cloned(),
            None => self
                .project
                .read(cx)
                .project()
                .map(|p| p.file.clone())
                .filter(|p| p.is_file()),
        };
        let project_dir = project_file
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        let project_table = project_dir.as_ref().map(|d| d.join(table_name));
        let global_table = lib_tables::default_global(table_name).ok();

        let nickname = match resolve_library_nickname(
            &lib_origin,
            symbols,
            project_table.as_deref(),
            global_table.as_deref(),
            project_dir.as_deref(),
        ) {
            Ok(name) => name,
            Err(e) => {
                self.say(Err(e));
                cx.notify();
                return;
            }
        };

        let common_path = crate::engine::kicad_settings()
            .map(|d| d.join("kicad_common.json"));
        if project_file.is_none() && common_path.is_none() {
            self.say(Err(
                "Neither an open KiCad project nor a KiCad settings folder was found.".into(),
            ));
            cx.notify();
            return;
        }

        match persist_pin_library(
            &nickname,
            symbols,
            pin,
            project_file.as_deref(),
            common_path.as_deref(),
        ) {
            Ok(outcome) => {
                if symbols {
                    let browser_pro = self.schematic_project_file();
                    self.symbol_browser.set_pinned(
                        crate::editors::symbol_browser::read_pinned_libraries(
                            browser_pro.as_deref(),
                            common_path.as_deref(),
                            true,
                        ),
                    );
                }
                if outcome.pro_changed {
                    self.project_written(cx);
                }
                if let Some(err) = outcome.common_error {
                    let verb = if pin { "Pinned" } else { "Unpinned" };
                    self.say(Err(format!(
                        "{verb} '{nickname}' in project settings, but failed to update kicad_common.json: {err}"
                    )));
                } else {
                    let verb = if pin { "Pinned" } else { "Unpinned" };
                    let unchanged = !outcome.pro_changed && !outcome.common_changed;
                    self.message = Some(if unchanged {
                        if pin {
                            format!("Library '{nickname}' is already pinned in KiCad settings.")
                        } else {
                            format!("Library '{nickname}' was not pinned in KiCad settings.")
                        }
                    } else {
                        format!("{verb} library '{nickname}' in KiCad settings.")
                    });
                }
            }
            Err(e) => self.say(Err(e)),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use super::*;

    /// A path as KiCad writes it into a library table: a quoted backslash is doubled.
    fn uri(path: &Path) -> String {
        path.display().to_string().replace('\\', "\\\\")
    }

    #[test]
    fn resolves_nickname_and_blocks_shadowed_global_or_stem() {
        let dir = tempfile::tempdir().unwrap();
        let proj = dir.path().join("proj");
        let a_dir = dir.path().join("A");
        let b_dir = dir.path().join("B");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(a_dir.join("Local.pretty")).unwrap();
        std::fs::create_dir_all(b_dir.join("Local.pretty")).unwrap();
        let fp_b = b_dir.join("Local.pretty").join("X.kicad_mod");
        std::fs::write(&fp_b, "(footprint \"X\")\n").unwrap();

        let sym_a = a_dir.join("Local.kicad_symdir");
        let sym_b = b_dir.join("Local.kicad_symdir");
        std::fs::create_dir_all(&sym_a).unwrap();
        std::fs::create_dir_all(&sym_b).unwrap();
        let sym_b_file = sym_b.join("X.kicad_sym");
        std::fs::write(&sym_b_file, "(kicad_symbol_lib (version 20241209))\n").unwrap();

        // Project maps `Local` -> /A/Local.pretty; Global maps `Local` -> /B/Local.pretty AND
        // `Visible` -> /B/Local.pretty. Opening /B/Local.pretty/X.kicad_mod must return `Visible`.
        let proj_fp_table = proj.join("fp-lib-table");
        std::fs::write(
            &proj_fp_table,
            format!(
                "(fp_lib_table (version 7)\n  (lib (name \"Local\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                uri(&a_dir.join("Local.pretty"))
            ),
        )
        .unwrap();
        let global_fp_with_alias = dir.path().join("global-fp-alias");
        std::fs::write(
            &global_fp_with_alias,
            format!(
                "(fp_lib_table (version 7)\n  (lib (name \"Local\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\"))\n  (lib (name \"Visible\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                uri(&b_dir.join("Local.pretty")),
                uri(&b_dir.join("Local.pretty"))
            ),
        )
        .unwrap();
        assert_eq!(
            resolve_library_nickname(
                &fp_b,
                false,
                Some(&proj_fp_table),
                Some(&global_fp_with_alias),
                Some(&proj),
            )
            .unwrap(),
            "Visible"
        );

        // Without a visible alias, shadowed `Local` (both global match and stem fallback) must refuse.
        let global_fp_shadowed_only = dir.path().join("global-fp-shadowed");
        std::fs::write(
            &global_fp_shadowed_only,
            format!(
                "(fp_lib_table (version 7)\n  (lib (name \"Local\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                uri(&b_dir.join("Local.pretty"))
            ),
        )
        .unwrap();
        assert!(
            resolve_library_nickname(
                &fp_b,
                false,
                Some(&proj_fp_table),
                Some(&global_fp_shadowed_only),
                Some(&proj),
            )
            .is_err()
        );
        assert!(
            resolve_library_nickname(&fp_b, false, Some(&proj_fp_table), None, Some(&proj))
                .is_err()
        );

        // Disabled project `Local` still reserves the name so `/B/Local.kicad_symdir` resolves
        // to `Visible` when present, or refuses otherwise.
        let proj_sym_disabled = proj.join("sym-lib-table");
        std::fs::write(
            &proj_sym_disabled,
            format!(
                "(sym_lib_table (version 7)\n  (lib (name \"Local\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\") (disabled))\n)\n",
                uri(&sym_a)
            ),
        )
        .unwrap();
        let global_sym_alias = dir.path().join("global-sym-alias");
        std::fs::write(
            &global_sym_alias,
            format!(
                "(sym_lib_table (version 7)\n  (lib (name \"Local\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\"))\n  (lib (name \"Visible\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                uri(&sym_b),
                uri(&sym_b)
            ),
        )
        .unwrap();
        assert_eq!(
            resolve_library_nickname(
                &sym_b_file,
                true,
                Some(&proj_sym_disabled),
                Some(&global_sym_alias),
                Some(&proj),
            )
            .unwrap(),
            "Visible"
        );
        assert!(
            resolve_library_nickname(&sym_b_file, true, Some(&proj_sym_disabled), None, Some(&proj))
                .is_err()
        );

        // Unregistered footprint `.kicad_mod` inside `.pretty` with no conflict uses `.pretty` stem.
        let free_dir = proj.join("Connectors.pretty");
        std::fs::create_dir_all(&free_dir).unwrap();
        let free_fp = free_dir.join("J1.kicad_mod");
        std::fs::write(&free_fp, "(footprint \"J1\")\n").unwrap();
        assert_eq!(
            resolve_library_nickname(&free_fp, false, None, None, None).unwrap(),
            "Connectors"
        );
    }

    #[test]
    fn pin_and_unpin_preserve_modes_symlinks_and_idempotency() {
        let dir = tempfile::tempdir().unwrap();
        let pro = dir.path().join("demo.kicad_pro");
        let real_common = dir.path().join("dotfiles_common.json");
        let common_link = dir.path().join("kicad_common.json");
        std::fs::write(&pro, "{\n  \"meta\": { \"version\": 3 }\n}\n").unwrap();
        std::fs::write(
            &real_common,
            "{\n  \"system\": { \"language\": \"default\" }\n}\n",
        )
        .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            std::fs::set_permissions(&pro, std::fs::Permissions::from_mode(0o664)).unwrap();
            std::fs::set_permissions(&real_common, std::fs::Permissions::from_mode(0o644)).unwrap();
            symlink(&real_common, &common_link).unwrap();
        }
        #[cfg(not(unix))]
        std::fs::copy(&real_common, &common_link).unwrap();

        // Pin symbol library: writes both files.
        let out = persist_pin_library("Device", true, true, Some(&pro), Some(&common_link)).unwrap();
        assert_eq!(
            out,
            PinPersistOutcome {
                pro_changed: true,
                common_changed: true,
                common_error: None
            }
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let pro_mode = std::fs::metadata(&pro).unwrap().permissions().mode() & 0o777;
            assert_eq!(pro_mode, 0o664, "expected 0664 preserved on .kicad_pro, got {pro_mode:o}");
            assert!(
                std::fs::symlink_metadata(&common_link)
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "kicad_common.json symlink must remain a symlink"
            );
            let target_mode = std::fs::metadata(&real_common).unwrap().permissions().mode() & 0o777;
            assert_eq!(target_mode, 0o644, "expected 0644 preserved on symlink target");
            let target_val: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&real_common).unwrap()).unwrap();
            assert_eq!(
                target_val["session"]["pinned_symbol_libs"],
                serde_json::json!(["Device"])
            );
        }

        // Re-pinning is idempotent.
        let out2 =
            persist_pin_library("Device", true, true, Some(&pro), Some(&common_link)).unwrap();
        assert!(!out2.pro_changed && !out2.common_changed);

        // Pin footprint library too (separate keys: pinned_footprint_libs vs pinned_fp_libs).
        let out3 =
            persist_pin_library("Resistor_SMD", false, true, Some(&pro), Some(&common_link))
                .unwrap();
        assert!(out3.pro_changed && out3.common_changed);

        // Unpin symbol library removes only Device and leaves Resistor_SMD intact.
        let out4 =
            persist_pin_library("Device", true, false, Some(&pro), Some(&common_link)).unwrap();
        assert!(out4.pro_changed && out4.common_changed);
        let pro_val: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&pro).unwrap()).unwrap();
        assert_eq!(pro_val["libraries"]["pinned_symbol_libs"], serde_json::json!([]));
        assert_eq!(
            pro_val["libraries"]["pinned_footprint_libs"],
            serde_json::json!(["Resistor_SMD"])
        );

        // Without an open project (`project_file: None`), ancestor `.kicad_pro` is untouched.
        let before_pro = std::fs::read(&pro).unwrap();
        let out5 = persist_pin_library("Solo", true, true, None, Some(&common_link)).unwrap();
        assert!(!out5.pro_changed && out5.common_changed);
        assert_eq!(std::fs::read(&pro).unwrap(), before_pro);

        // Creating a missing `kicad_common.json` succeeds via persist_noclobber.
        let fresh_common = dir.path().join("new_cfg").join("kicad_common.json");
        let out6 = persist_pin_library("FreshLib", true, true, None, Some(&fresh_common)).unwrap();
        assert!(!out6.pro_changed && out6.common_changed);
        let fresh_val: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&fresh_common).unwrap()).unwrap();
        assert_eq!(
            fresh_val["session"]["pinned_symbol_libs"],
            serde_json::json!(["FreshLib"])
        );
    }

    #[test]
    fn rejects_malformed_pinned_list_shapes_without_writing_either_file() {
        let dir = tempfile::tempdir().unwrap();
        let pro = dir.path().join("demo.kicad_pro");
        let bad_common = dir.path().join("kicad_common.json");
        let orig_pro = "{\n  \"meta\": { \"version\": 3 }\n}\n";
        std::fs::write(&pro, orig_pro).unwrap();
        std::fs::write(&bad_common, r#"{"session": "oops"}"#).unwrap();

        assert!(
            persist_pin_library("Device", true, true, Some(&pro), Some(&bad_common)).is_err()
        );
        assert_eq!(
            std::fs::read_to_string(&pro).unwrap(),
            orig_pro,
            "project file must stay untouched when kicad_common.json fails preflight"
        );

        let bad = r#"{"libraries": {"pinned_symbol_libs": [123]}}"#;
        assert!(
            update_pinned_list_json(bad, "libraries", "pinned_symbol_libs", "Device", true).is_err()
        );

        // read_pinned_libraries unions project + common settings for symbols and footprints.
        let pro_read = dir.path().join("read.kicad_pro");
        let common_read = dir.path().join("read_common.json");
        std::fs::write(
            &pro_read,
            r#"{"libraries": {"pinned_symbol_libs": ["ProjSym"], "pinned_footprint_libs": ["ProjFp"]}}"#,
        )
        .unwrap();
        std::fs::write(
            &common_read,
            r#"{"session": {"pinned_symbol_libs": ["GlobalSym", "ProjSym"], "pinned_fp_libs": ["GlobalFp"]}}"#,
        )
        .unwrap();
        assert_eq!(
            crate::editors::symbol_browser::read_pinned_libraries(Some(&pro_read), Some(&common_read), true),
            BTreeSet::from(["GlobalSym".into(), "ProjSym".into()])
        );
        assert_eq!(
            crate::editors::symbol_browser::read_pinned_libraries(Some(&pro_read), Some(&common_read), false),
            BTreeSet::from(["GlobalFp".into(), "ProjFp".into()])
        );
        assert!(crate::editors::symbol_browser::read_pinned_libraries(Some(&dir.path().join("missing.kicad_pro")), None, true).is_empty());
    }

    #[test]
    fn follows_nested_table_includes_stops_cycles_and_refuses_corrupt_tables() {
        let dir = tempfile::tempdir().unwrap();
        let stock = dir.path().join("stock");
        let other = dir.path().join("other");
        std::fs::create_dir_all(&stock).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let stock_dev = stock.join("Device.kicad_sym");
        let other_dev = other.join("Device.kicad_sym");
        let kicad_named = other.join("KiCad.kicad_sym");
        std::fs::write(&stock_dev, "(kicad_symbol_lib (version 20241209))\n").unwrap();
        std::fs::write(&other_dev, "(kicad_symbol_lib (version 20241209))\n").unwrap();
        std::fs::write(&kicad_named, "(kicad_symbol_lib (version 20241209))\n").unwrap();

        let nested_table = stock.join("sym-lib-table");
        std::fs::write(
            &nested_table,
            format!(
                "(sym_lib_table (version 7)\n  (lib (name \"Device\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                uri(&stock_dev)
            ),
        )
        .unwrap();
        let global_table = dir.path().join("global-sym-lib-table");
        std::fs::write(
            &global_table,
            format!(
                "(sym_lib_table (version 7)\n  (lib (name \"KiCad\") (type \"Table\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                uri(&nested_table)
            ),
        )
        .unwrap();

        // Opening the stock library through the nested Table resolves to `Device`.
        assert_eq!(
            resolve_library_nickname(&stock_dev, true, None, Some(&global_table), None).unwrap(),
            "Device"
        );
        // Opening an unregistered `/other/Device.kicad_sym` is refused because `Device` is
        // reserved by the nested Table.
        assert!(
            resolve_library_nickname(&other_dev, true, None, Some(&global_table), None).is_err()
        );
        // The Table row's own name (`KiCad`) is NOT reserved as a library nickname.
        assert_eq!(
            resolve_library_nickname(&kicad_named, true, None, Some(&global_table), None).unwrap(),
            "KiCad"
        );

        // Self-referencing Table cycle terminates cleanly.
        let cyclic = dir.path().join("cyclic-sym-lib-table");
        std::fs::write(
            &cyclic,
            format!(
                "(sym_lib_table (version 7)\n  (lib (name \"Loop\") (type \"Table\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                uri(&cyclic)
            ),
        )
        .unwrap();
        assert_eq!(
            resolve_library_nickname(&other_dev, true, None, Some(&cyclic), None).unwrap(),
            "Device"
        );

        // Corrupt existing project table refuses instead of silently skipping the shadow check.
        let corrupt = dir.path().join("corrupt-sym-lib-table");
        std::fs::write(&corrupt, "(sym_lib_table (unterminated").unwrap();
        assert!(
            resolve_library_nickname(&other_dev, true, Some(&corrupt), None, Some(dir.path()))
                .is_err()
        );

        // Last-wins precedence: global Table includes `Device -> /stock`, followed by a direct
        // `Device -> /other` -> `/other` pins as `Device` and `/stock` is refused.
        let global_override = dir.path().join("global-override");
        std::fs::write(
            &global_override,
            format!(
                "(sym_lib_table (version 7)\n  (lib (name \"KiCad\") (type \"Table\") (uri \"{}\") (options \"\") (descr \"\"))\n  (lib (name \"Device\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                uri(&nested_table),
                uri(&other_dev)
            ),
        )
        .unwrap();
        assert_eq!(
            resolve_library_nickname(&other_dev, true, None, Some(&global_override), None).unwrap(),
            "Device"
        );
        assert!(
            resolve_library_nickname(&stock_dev, true, None, Some(&global_override), None).is_err()
        );

        // Relative Table URIs rebase against each containing table's directory (`/cfg/sym-lib-table`
        // -> `sub/one` -> `two` with `/cfg/sub/two` present) + `${KIPRJMOD}` include.
        let cfg = dir.path().join("cfg");
        let sub = cfg.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let proj = dir.path().join("myproj");
        std::fs::create_dir_all(&proj).unwrap();
        let deep_sym = sub.join("Deep.kicad_sym");
        let proj_sym = proj.join("ProjLib.kicad_sym");
        std::fs::write(&deep_sym, "(kicad_symbol_lib (version 20241209))\n").unwrap();
        std::fs::write(&proj_sym, "(kicad_symbol_lib (version 20241209))\n").unwrap();
        std::fs::write(
            sub.join("two"),
            format!(
                "(sym_lib_table (version 7)\n  (lib (name \"DeepNick\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                uri(&deep_sym)
            ),
        )
        .unwrap();
        std::fs::write(
            sub.join("one"),
            "(sym_lib_table (version 7)\n  (lib (name \"Two\") (type \"Table\") (uri \"two\") (options \"\") (descr \"\"))\n)\n",
        )
        .unwrap();
        std::fs::write(
            proj.join("extra-table"),
            format!(
                "(sym_lib_table (version 7)\n  (lib (name \"ProjNick\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                uri(&proj_sym)
            ),
        )
        .unwrap();
        let cfg_table = cfg.join("sym-lib-table");
        std::fs::write(
            &cfg_table,
            "(sym_lib_table (version 7)\n  (lib (name \"One\") (type \"Table\") (uri \"sub/one\") (options \"\") (descr \"\"))\n  (lib (name \"Extra\") (type \"Table\") (uri \"${KIPRJMOD}/extra-table\") (options \"\") (descr \"\"))\n)\n",
        )
        .unwrap();
        assert_eq!(
            resolve_library_nickname(&deep_sym, true, None, Some(&cfg_table), Some(&proj)).unwrap(),
            "DeepNick"
        );
        assert_eq!(
            resolve_library_nickname(&proj_sym, true, None, Some(&cfg_table), Some(&proj)).unwrap(),
            "ProjNick"
        );

        // Project re-including a table already included by global must override an intermediate
        // global direct row (independent `visited` set per root, `library_manager.cpp:203`).
        let shared_inc = dir.path().join("shared-inc-table");
        std::fs::write(
            &shared_inc,
            format!(
                "(sym_lib_table (version 7)\n  (lib (name \"Device\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                uri(&stock_dev)
            ),
        )
        .unwrap();
        let global_reinc = dir.path().join("global-reinc");
        std::fs::write(
            &global_reinc,
            format!(
                "(sym_lib_table (version 7)\n  (lib (name \"Stock\") (type \"Table\") (uri \"{}\") (options \"\") (descr \"\"))\n  (lib (name \"Device\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                uri(&shared_inc),
                uri(&other_dev)
            ),
        )
        .unwrap();
        let proj_reinc = dir.path().join("proj-reinc");
        std::fs::write(
            &proj_reinc,
            format!(
                "(sym_lib_table (version 7)\n  (lib (name \"Stock\") (type \"Table\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                uri(&shared_inc)
            ),
        )
        .unwrap();
        assert_eq!(
            resolve_library_nickname(
                &stock_dev,
                true,
                Some(&proj_reinc),
                Some(&global_reinc),
                Some(dir.path()),
            )
            .unwrap(),
            "Device"
        );
        assert!(
            resolve_library_nickname(
                &other_dev,
                true,
                Some(&proj_reinc),
                Some(&global_reinc),
                Some(dir.path()),
            )
            .is_err()
        );

        // Wrong-kind table (`fp_lib_table` inside `sym-lib-table`) must be refused.
        let wrong_kind = dir.path().join("wrong-kind-sym-lib-table");
        std::fs::write(
            &wrong_kind,
            format!(
                "(fp_lib_table (version 7)\n  (lib (name \"Device\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                uri(&stock_dev)
            ),
        )
        .unwrap();
        assert!(
            resolve_library_nickname(
                &stock_dev,
                true,
                Some(&wrong_kind),
                Some(&global_override),
                Some(dir.path()),
            )
            .is_err()
        );
    }
}
