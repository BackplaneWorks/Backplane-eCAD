//! New Library & Add Library (`common.Control.newLibrary`, `common.Control.addLibrary`,
//! `symbol_edit_frame.cpp:1434-1510`) for both Symbol Editor (`.kicad_sym` / `.kicad_symdir`)
//! and Footprint Editor (`.pretty`).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use super::*;
use crate::editors::lib_tables;

const EMPTY_SYMBOL_LIB: &str = "\
(kicad_symbol_lib
\t(version 20251024)
\t(generator \"kicad_symbol_editor\")
\t(generator_version \"10.0\")
)
";

#[derive(Clone, Debug, Default)]
pub(super) struct NewLibraryForm {
    pub create_new: bool,
    pub symbols: bool,
    pub project_dir: Option<PathBuf>,
    pub global_table: PathBuf,
    pub project_table: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PlannedLibrary {
    pub nickname: String,
    pub target_path: PathBuf,
    pub table_path: PathBuf,
    pub uri: String,
    pub use_global: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AddedLibrary {
    pub nickname: String,
    pub path: PathBuf,
    pub table_path: PathBuf,
    pub uri: String,
    pub used_global: bool,
}

fn validate_nickname(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Library nickname cannot be empty.".into());
    }
    if trimmed.contains(':')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err("Library nickname cannot contain ':', path separators, or control characters.".into());
    }
    Ok(trimmed.to_string())
}

/// Normalize a user-entered path for creating a new library, resolving relative paths against
/// `project_dir` (never process cwd) and appending `.kicad_sym` or `.pretty` when missing.
fn normalize_new_library_path(
    raw: &str,
    symbols: bool,
    project_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a library path.".into());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("Library path cannot contain control characters.".into());
    }
    let ext = if symbols { "kicad_sym" } else { "pretty" };
    let mut path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        let base = project_dir.ok_or_else(|| {
            "Enter an absolute library path when no project is open.".to_string()
        })?;
        path = base.join(path);
    }
    let has_expected_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext));
    if !has_expected_ext {
        let mut os = path.into_os_string();
        os.push(".");
        os.push(ext);
        path = PathBuf::from(os);
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .unwrap_or("");
    if stem.is_empty() {
        return Err("Library file name cannot be empty.".into());
    }
    Ok(path)
}

/// Resolve a `${VAR}` / `$(VAR)` URI using `project` (`None` when no project is open) and
/// `get` (env + `kicad_common.json` vars), refusing non-absolute expansions when `project` is
/// `None` so relative values never fall back to process cwd.
fn resolve_var_uri_with(
    raw: &str,
    project: Option<&Path>,
    symbols: bool,
    get: &dyn Fn(&str) -> Option<String>,
) -> Option<PathBuf> {
    let dirs = if raw.contains("KICAD") {
        crate::editors::symbol_browser::library_folders(if symbols { "SYMBOL" } else { "FOOTPRINT" })
    } else {
        vec![]
    };
    let stock = dirs.iter().find(|p| p.is_dir()).map(PathBuf::as_path);
    let resolved = lib_tables::resolve(raw, project, stock, symbols, get)?;
    if project.is_none() && !resolved.is_absolute() {
        return None;
    }
    Some(resolved)
}

fn paths_match(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    let canon = |p: &Path| {
        fs::canonicalize(p).ok().or_else(|| {
            let parent = fs::canonicalize(p.parent()?).ok()?;
            Some(parent.join(p.file_name()?))
        })
    };
    match (canon(a), canon(b)) {
        (Some(ca), Some(cb)) => ca == cb,
        _ => false,
    }
}

/// Format the URI written to the library table:
/// - In a **Global** table, a variable URI (`${VAR}` / `$(VAR)`) is preserved ONLY when
///   resolving it with `project = None` yields an absolute path equal to `target`. Any
///   project-dependent or relative expansion (`${KIPRJMOD}`, `PARTS=local`, `libs/$(SERIES)/...`)
///   is stored as the resolved absolute path so switching projects never redirects it.
/// - In a **Project** table, paths inside `project_dir` are shortened to `${KIPRJMOD}/...`.
fn format_library_uri_with(
    raw_input: &str,
    target: &Path,
    use_global: bool,
    symbols: bool,
    project_dir: Option<&Path>,
    preserve_var_uri: bool,
    get: &dyn Fn(&str) -> Option<String>,
) -> String {
    let trimmed = raw_input.trim();
    let has_var = trimmed.contains("${") || trimmed.contains("$(");
    if preserve_var_uri && has_var {
        if !use_global {
            return trimmed.to_string();
        }
        if let Some(indep) = resolve_var_uri_with(trimmed, None, symbols, get)
            && indep.is_absolute()
            && paths_match(&indep, target)
        {
            return trimmed.to_string();
        }
    }
    if !use_global
        && let Some(pdir) = project_dir
    {
        let p_canon = fs::canonicalize(pdir).unwrap_or_else(|_| pdir.to_path_buf());
        let t_canon = target
            .parent()
            .and_then(|parent| {
                let c = fs::canonicalize(parent).ok()?;
                Some(c.join(target.file_name()?))
            })
            .unwrap_or_else(|| target.to_path_buf());
        if let Ok(rel) = t_canon.strip_prefix(&p_canon)
            && !rel.as_os_str().is_empty()
        {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            return format!("${{KIPRJMOD}}/{rel_str}");
        }
    }
    target.to_string_lossy().into_owned()
}

/// Validate inputs and produce a deterministic `PlannedLibrary` without touching disk.
pub(super) fn plan_new_or_add_library(
    form: &NewLibraryForm,
    path_raw: &str,
    nickname_raw: &str,
    use_global: bool,
) -> Result<PlannedLibrary, String> {
    let table_path = if use_global {
        form.global_table.clone()
    } else {
        form.project_table
            .clone()
            .ok_or_else(|| "No project is open for a project-specific library table.".to_string())?
    };

    let vars = if path_raw.contains("${") || path_raw.contains("$(") {
        lib_tables::load_kicad_common_vars()
    } else {
        std::collections::BTreeMap::new()
    };
    let get_var = |k: &str| lib_tables::env_with_settings(&vars, k);

    let target_path = if form.create_new {
        let p = normalize_new_library_path(path_raw, form.symbols, form.project_dir.as_deref())?;
        if p.exists() || fs::symlink_metadata(&p).is_ok() {
            return Err(format!(
                "Library '{}' already exists on disk.",
                p.display()
            ));
        }
        let parent = p
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .ok_or_else(|| "Library path must include a parent folder.".to_string())?;
        if !parent.is_dir() {
            return Err(format!("Parent folder '{}' does not exist.", parent.display()));
        }
        p
    } else {
        let trimmed = path_raw.trim();
        if trimmed.is_empty() {
            return Err("Enter the path to an existing library.".into());
        }
        let resolved = if trimmed.contains("${") || trimmed.contains("$(") {
            resolve_var_uri_with(trimmed, form.project_dir.as_deref(), form.symbols, &get_var)
                .ok_or_else(|| {
                    if form.project_dir.is_none() {
                        format!(
                            "Library path '{trimmed}' does not resolve to an absolute path without an open project."
                        )
                    } else {
                        format!("Cannot resolve library path '{trimmed}'.")
                    }
                })?
        } else {
            let p = PathBuf::from(trimmed);
            if p.is_absolute() {
                p
            } else {
                let base = form.project_dir.as_deref().ok_or_else(|| {
                    "Enter an absolute library path when no project is open.".to_string()
                })?;
                base.join(p)
            }
        };
        if form.symbols {
            let ext = resolved.extension().and_then(|e| e.to_str()).unwrap_or("");
            if ext.eq_ignore_ascii_case("kicad_sym") {
                if !resolved.is_file() {
                    return Err(format!(
                        "Symbol library file '{}' does not exist.",
                        resolved.display()
                    ));
                }
                let text = fs::read_to_string(&resolved)
                    .map_err(|e| format!("Cannot read '{}': {e}", resolved.display()))?;
                let parsed = crate::editors::sexpr::parse(&text)
                    .map_err(|e| format!("Invalid symbol library '{}': {e}", resolved.display()))?;
                if parsed.key() != "kicad_symbol_lib" {
                    return Err(format!(
                        "'{}' is not a KiCad symbol library (expected kicad_symbol_lib).",
                        resolved.display()
                    ));
                }
            } else if ext.eq_ignore_ascii_case("kicad_symdir") {
                if !resolved.is_dir() {
                    return Err(format!(
                        "Symbol library folder '{}' does not exist.",
                        resolved.display()
                    ));
                }
            } else {
                return Err(
                    "Symbol library must be a .kicad_sym file or .kicad_symdir folder.".into(),
                );
            }
        } else {
            let ext = resolved.extension().and_then(|e| e.to_str()).unwrap_or("");
            if !ext.eq_ignore_ascii_case("pretty") || !resolved.is_dir() {
                return Err(format!(
                    "Footprint library '{}' must be an existing .pretty folder.",
                    resolved.display()
                ));
            }
        }
        resolved
    };

    let derived_stem = target_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let nickname = if nickname_raw.trim().is_empty() {
        validate_nickname(derived_stem)?
    } else {
        validate_nickname(nickname_raw)?
    };

    // Match KiCad's `adapter->HasLibrary(libName)`: refuse duplicate nicknames in active tables.
    if lib_tables::has_nickname(&table_path, &nickname)? {
        return Err(format!("Library '{nickname}' already exists in this table."));
    }
    if let Some(other) = if use_global {
        form.project_table.as_deref()
    } else {
        Some(form.global_table.as_path())
    } && lib_tables::has_nickname(other, &nickname)?
    {
        return Err(format!(
            "Library '{nickname}' already exists in the {} library table.",
            if use_global { "project" } else { "global" }
        ));
    }

    let uri = format_library_uri_with(
        path_raw,
        &target_path,
        use_global,
        form.symbols,
        form.project_dir.as_deref(),
        !form.create_new,
        &get_var,
    );

    Ok(PlannedLibrary {
        nickname,
        target_path,
        table_path,
        uri,
        use_global,
    })
}

/// Create (when `create_new`) and register the library in the selected table, rolling back
/// any newly created empty file/folder if table registration fails.
pub(super) fn execute_new_or_add_library(
    form: &NewLibraryForm,
    path_raw: &str,
    nickname_raw: &str,
    use_global: bool,
) -> Result<AddedLibrary, String> {
    execute_with_register(form, path_raw, nickname_raw, use_global, |table, name, uri| {
        lib_tables::register_library(table, name, uri, "KiCad")
    })
}

fn execute_with_register(
    form: &NewLibraryForm,
    path_raw: &str,
    nickname_raw: &str,
    use_global: bool,
    register: impl FnOnce(&Path, &str, &str) -> Result<(), String>,
) -> Result<AddedLibrary, String> {
    let plan = plan_new_or_add_library(form, path_raw, nickname_raw, use_global)?;
    if form.create_new {
        if form.symbols {
            let parent = plan
                .target_path
                .parent()
                .ok_or_else(|| "Missing parent directory.".to_string())?;
            let mut tmp = tempfile::NamedTempFile::new_in(parent)
                .map_err(|e| format!("Cannot create temp file in {}: {e}", parent.display()))?;
            tmp.as_file_mut()
                .write_all(EMPTY_SYMBOL_LIB.as_bytes())
                .and_then(|_| tmp.as_file_mut().sync_all())
                .map_err(|e| format!("Failed writing symbol library: {e}"))?;
            tmp.persist_noclobber(&plan.target_path).map_err(|e| {
                format!("Could not create '{}': {}", plan.target_path.display(), e.error)
            })?;
        } else {
            fs::create_dir(&plan.target_path).map_err(|e| {
                format!(
                    "Could not create footprint library folder '{}': {e}",
                    plan.target_path.display()
                )
            })?;
        }
    }

    if let Err(err) = register(&plan.table_path, &plan.nickname, &plan.uri) {
        if form.create_new {
            if form.symbols {
                // Only remove the newly created file if it still holds the exact empty library we wrote.
                match fs::read(&plan.target_path) {
                    Ok(bytes) if bytes == EMPTY_SYMBOL_LIB.as_bytes() => {
                        let _ = fs::remove_file(&plan.target_path);
                    }
                    _ => {
                        return Err(format!(
                            "{err} (kept modified library file '{}')",
                            plan.target_path.display()
                        ));
                    }
                }
            } else {
                // `remove_dir` only removes an empty directory, protecting any files added externally.
                let _ = fs::remove_dir(&plan.target_path);
            }
        }
        return Err(err);
    }

    Ok(AddedLibrary {
        nickname: plan.nickname,
        path: plan.target_path,
        table_path: plan.table_path,
        uri: plan.uri,
        used_global: plan.use_global,
    })
}

pub(super) fn lay_out_new_library(form: &NewLibraryForm, default_dir: &Path) -> Vec<Field> {
    let default_path = if form.create_new {
        let name = if form.symbols {
            "New_Library.kicad_sym"
        } else {
            "New_Library.pretty"
        };
        default_dir.join(name).to_string_lossy().into_owned()
    } else {
        String::new()
    };
    let mut fields = vec![
        Field::new(
            if form.symbols {
                "Symbol library path"
            } else {
                "Footprint library path (.pretty)"
            },
            Value::Text(TextBox::line(default_path)),
        ),
        Field::new(
            "Nickname (blank = file name)",
            Value::Text(TextBox::line(String::new())),
        ),
    ];
    if form.project_table.is_some() {
        fields.push(Field::new(
            "Library table",
            Value::One(vec!["Global".into(), "Project".into()], 0),
        ));
    } else {
        fields.push(Field::new(
            "Library table",
            Value::One(vec!["Global (no project open)".into()], 0),
        ));
    }
    fields
}

impl Form {
    fn new_library_inputs(&self) -> (String, String, bool) {
        let path = self
            .fields
            .first()
            .and_then(|f| match &f.value {
                Value::Text(tb) => Some(tb.text.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let nick = self
            .fields
            .get(1)
            .and_then(|f| match &f.value {
                Value::Text(tb) => Some(tb.text.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let use_global = match self.fields.get(2).map(|f| &f.value) {
            Some(Value::One(_, idx)) => *idx == 0,
            _ => true,
        };
        (path, nick, use_global)
    }

    pub(super) fn new_library_said(&self) -> Result<String, String> {
        let (path, nick, use_global) = self.new_library_inputs();
        let plan = plan_new_or_add_library(&self.new_lib, &path, &nick, use_global)?;
        let scope = if plan.use_global { "Global" } else { "Project" };
        let verb = if self.new_lib.create_new { "Create" } else { "Add" };
        Ok(format!("{verb} '{}' in {scope} table ({})", plan.nickname, plan.uri))
    }
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn open_new_library(
        &mut self,
        create_new: bool,
        cx: &mut Context<Self>,
    ) {
        let mode = self.mode();
        if !matches!(mode, EditorMode::Symbol | EditorMode::Footprint) {
            self.say(Err(
                "New / Add Library is available in the Symbol Editor and Footprint Editor only."
                    .into(),
            ));
            cx.notify();
            return;
        }
        let symbols = mode == EditorMode::Symbol;
        let table_name = if symbols { "sym-lib-table" } else { "fp-lib-table" };
        let global_table = match lib_tables::default_global(table_name) {
            Ok(p) => p,
            Err(e) => {
                self.say(Err(e));
                cx.notify();
                return;
            }
        };
        let lib_origin = self
            .libraries
            .get(&mode)
            .map(|l| l.read(cx).doc.origin_path().to_path_buf());
        let project_dir = self
            .project
            .read(cx)
            .project()
            .and_then(|p| p.file.parent().map(Path::to_path_buf))
            .filter(|d| !d.as_os_str().is_empty() && d.is_dir())
            .or_else(|| lib_origin.as_deref().and_then(nearest_kicad_pro_dir));
        let project_table = project_dir.as_ref().map(|d| d.join(table_name));
        let default_dir = project_dir
            .clone()
            .or_else(|| lib_origin.as_deref().and_then(|p| p.parent()).map(Path::to_path_buf))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

        let doc_path = lib_origin.unwrap_or_else(|| default_dir.clone());
        let new_lib = NewLibraryForm {
            create_new,
            symbols,
            project_dir,
            global_table,
            project_table,
        };
        let mut form = Form::new(Kind::NewLibrary(create_new), doc_path, 0);
        form.fields = lay_out_new_library(&new_lib, &default_dir);
        form.active = 0;
        form.new_lib = new_lib;
        self.bulk = Some(form);
        cx.notify();
    }

    pub(super) fn apply_new_library(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Err("No active library form.".into());
        };
        let (path, nick, use_global) = form.new_library_inputs();
        let added = execute_new_or_add_library(&form.new_lib, &path, &nick, use_global)?;
        let verb = if form.new_lib.create_new { "Created" } else { "Added" };
        let scope = if added.used_global { "Global" } else { "Project" };
        let open_sym = form.new_lib.symbols && added.path.is_file();
        let sym_path = added.path.clone();
        self.message = Some(format!(
            "{verb} library '{}' in {scope} table ({}).",
            added.nickname, added.uri
        ));
        if open_sym {
            self.open(sym_path, None, cx);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn new_and_add_symbol_and_footprint_libraries_register_shorten_and_rollback() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("proj");
        let cfg = tmp.path().join("cfg");
        fs::create_dir_all(&proj).unwrap();
        fs::create_dir_all(&cfg).unwrap();
        let global_sym = cfg.join("sym-lib-table");
        let proj_sym = proj.join("sym-lib-table");
        let global_fp = cfg.join("fp-lib-table");
        let proj_fp = proj.join("fp-lib-table");

        // 1. Create new symbol library in Project table -> appends .kicad_sym, writes valid file,
        // shortens URI to ${KIPRJMOD}/MyParts.kicad_sym.
        let form = NewLibraryForm {
            create_new: true,
            symbols: true,
            project_dir: Some(proj.clone()),
            global_table: global_sym.clone(),
            project_table: Some(proj_sym.clone()),
        };
        let created = execute_new_or_add_library(
            &form,
            proj.join("MyParts").to_str().unwrap(),
            "",
            false,
        )
        .expect("create symbol lib");
        assert_eq!(created.nickname, "MyParts");
        assert_eq!(created.uri, "${KIPRJMOD}/MyParts.kicad_sym");
        assert!(created.path.is_file());
        let body = fs::read_to_string(&created.path).unwrap();
        assert_eq!(crate::editors::sexpr::parse(&body).unwrap().key(), "kicad_symbol_lib");
        assert!(lib_tables::has_nickname(&proj_sym, "MyParts").unwrap());
        // Verify saved table row has `(uri ...)` and `(type "KiCad")` in the right fields
        // and resolves back to the created file.
        let sym_tbl = crate::editors::sexpr::parse(&fs::read_to_string(&proj_sym).unwrap()).unwrap();
        let row = sym_tbl.all("lib").find(|r| r.get("name").map(|n| n.arg(0)).as_deref() == Some("MyParts")).unwrap();
        assert_eq!(row.get("type").unwrap().arg(0), "KiCad");
        assert_eq!(row.get("uri").unwrap().arg(0), "${KIPRJMOD}/MyParts.kicad_sym");
        assert_eq!(
            lib_tables::resolved(&row.get("uri").unwrap().arg(0), &proj, true).unwrap(),
            created.path
        );

        // 2. Duplicate nickname refused in both Project and Global tables, and existing path refused.
        assert!(execute_new_or_add_library(&form, proj.join("MyParts.kicad_sym").to_str().unwrap(), "", false).is_err());
        assert!(execute_new_or_add_library(&form, proj.join("Other.kicad_sym").to_str().unwrap(), "MyParts", true).is_err());

        // 3. Add existing symbol library to Global table:
        // - invalid S-expr refused
        // - `${KIPRJMOD}/...`, `$(KIPRJMOD)/...`, and bare relative paths resolve against `proj`
        //   and store an absolute URI in Global (never project-dependent `${KIPRJMOD}`)
        let bad_sym = proj.join("NotASym.kicad_sym");
        fs::write(&bad_sym, "(kicad_pcb (version 20240108))\n").unwrap();
        let add_sym = NewLibraryForm {
            create_new: false,
            symbols: true,
            project_dir: Some(proj.clone()),
            global_table: global_sym.clone(),
            project_table: Some(proj_sym.clone()),
        };
        assert!(execute_new_or_add_library(&add_sym, bad_sym.to_str().unwrap(), "", true).is_err());
        let added = execute_new_or_add_library(
            &add_sym,
            "${KIPRJMOD}/MyParts.kicad_sym",
            "MyPartsGlobal",
            true,
        )
        .expect("add existing symbol lib via ${KIPRJMOD} into Global");
        assert_eq!(added.nickname, "MyPartsGlobal");
        assert!(!added.uri.contains("KIPRJMOD"), "Global URI must not contain KIPRJMOD: {}", added.uri);
        assert_eq!(PathBuf::from(&added.uri), created.path);
        assert!(lib_tables::has_nickname(&global_sym, "MyPartsGlobal").unwrap());

        // Bare relative path with no project open is refused instead of reading process cwd.
        let no_proj_form = NewLibraryForm {
            create_new: false,
            symbols: true,
            project_dir: None,
            global_table: global_sym.clone(),
            project_table: None,
        };
        assert!(execute_new_or_add_library(&no_proj_form, "MyParts.kicad_sym", "RelFail", true).is_err());

        // Global variable URIs:
        // - Independent absolute settings variable (`ABS=<abs_libs>`) is preserved.
        // - Relative settings variable (`PARTS=local` -> `${PARTS}/Parts.pretty`) and variable
        //   suffix (`SERIES=local` -> `libs/$(SERIES)/Parts.pretty`) are stored as absolute paths
        //   in Global so switching projects never redirects them.
        // - With no project open, relative variable expansion returns `None` (refused before fs).
        let abs_libs = proj.parent().unwrap().join("opt_libs");
        let abs_libs_str = abs_libs.to_string_lossy().into_owned();
        let env_map = |k: &str| match k {
            "ABS" => Some(abs_libs_str.clone()),
            "PARTS" | "SERIES" => Some("local".to_string()),
            _ => None,
        };
        assert_eq!(
            format_library_uri_with(
                "${ABS}/Shared.kicad_sym",
                &abs_libs.join("Shared.kicad_sym"),
                true,
                true,
                Some(&proj),
                true,
                &env_map,
            ),
            "${ABS}/Shared.kicad_sym"
        );
        let rel_parts_target = proj.join("local/Parts.pretty");
        assert_eq!(
            format_library_uri_with(
                "${PARTS}/Parts.pretty",
                &rel_parts_target,
                true,
                false,
                Some(&proj),
                true,
                &env_map,
            ),
            rel_parts_target.to_string_lossy()
        );
        let rel_series_target = proj.join("libs/local/Parts.pretty");
        assert_eq!(
            format_library_uri_with(
                "libs/$(SERIES)/Parts.pretty",
                &rel_series_target,
                true,
                false,
                Some(&proj),
                true,
                &env_map,
            ),
            rel_series_target.to_string_lossy()
        );
        assert_eq!(
            resolve_var_uri_with("${PARTS}/Parts.pretty", None, false, &env_map),
            None,
            "relative variable expansion without a project must be refused"
        );
        assert_eq!(
            resolve_var_uri_with("${ABS}/Shared.kicad_sym", None, true, &env_map),
            Some(PathBuf::from(format!("{abs_libs_str}/Shared.kicad_sym")))
        );

        // 4. Create new footprint .pretty library in Project table.
        let new_fp = NewLibraryForm {
            create_new: true,
            symbols: false,
            project_dir: Some(proj.clone()),
            global_table: global_fp.clone(),
            project_table: Some(proj_fp.clone()),
        };
        let fp_created = execute_new_or_add_library(
            &new_fp,
            proj.join("CustomFP").to_str().unwrap(),
            "",
            false,
        )
        .expect("create .pretty dir");
        assert_eq!(fp_created.nickname, "CustomFP");
        assert_eq!(fp_created.uri, "${KIPRJMOD}/CustomFP.pretty");
        assert!(fp_created.path.is_dir());
        assert!(lib_tables::has_nickname(&proj_fp, "CustomFP").unwrap());
        let fp_tbl = crate::editors::sexpr::parse(&fs::read_to_string(&proj_fp).unwrap()).unwrap();
        let fp_row = fp_tbl.all("lib").find(|r| r.get("name").map(|n| n.arg(0)).as_deref() == Some("CustomFP")).unwrap();
        assert_eq!(fp_row.get("type").unwrap().arg(0), "KiCad");
        assert_eq!(fp_row.get("uri").unwrap().arg(0), "${KIPRJMOD}/CustomFP.pretty");

        // 5a. Real rollback after file creation: untouched empty symbol file IS removed.
        let orphan = proj.join("ShouldRollback.kicad_sym");
        let rb_err = execute_with_register(
            &form,
            orphan.to_str().unwrap(),
            "",
            true,
            |_, _, _| {
                assert!(orphan.is_file(), "file must exist before register fails");
                Err("simulated table save failure".into())
            },
        )
        .unwrap_err();
        assert!(rb_err.contains("simulated table save failure"));
        assert!(!orphan.exists(), "rollback should remove untouched newly created empty library");

        // 5b. Checked rollback: if the created file was modified before registration failed,
        // keep it and report that it was retained.
        let modified = proj.join("ModifiedRollback.kicad_sym");
        let mod_err = execute_with_register(
            &form,
            modified.to_str().unwrap(),
            "",
            true,
            |_, _, _| {
                fs::write(&modified, "(kicad_symbol_lib (version 20251024) (symbol \"UserWork\"))\n").unwrap();
                Err("simulated table save failure".into())
            },
        )
        .unwrap_err();
        assert!(mod_err.contains("kept modified library file"), "expected retained-file note, got: {mod_err}");
        assert!(modified.is_file(), "rollback must not delete externally modified library");
    }
}
