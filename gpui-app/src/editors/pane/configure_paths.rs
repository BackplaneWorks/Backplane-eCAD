//! KiCad's Configure Paths dialog (`common.SuiteControl.configurePaths`,
//! `common/tool/common_control.cpp:85-108`, `common/dialogs/dialog_configure_paths.cpp`,
//! `common/settings/common_settings.cpp:175-230,1017-1035`, `common/env_vars.cpp:36-65`,
//! `common/validators.cpp:71-140`).
use super::*;
use serde_json::{Map, Value as JsonValue};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Predefined KiCad 10 path variables (`common/env_vars.cpp:36-49`,
/// `common/settings/common_settings.cpp:1017-1035`).
const PREDEFINED_ENV_VARS: &[&str] = &[
    "KIPRJMOD",
    "KICAD10_SYMBOL_DIR",
    "KICAD10_3DMODEL_DIR",
    "KICAD10_FOOTPRINT_DIR",
    "KICAD10_TEMPLATE_DIR",
    "KICAD10_DESIGN_BLOCK_DIR",
    "KICAD_USER_TEMPLATE_DIR",
    "KICAD_TEAM_LIBRARIES",
    "KICAD10_3RD_PARTY",
    "BACKPLANE_KICAD_LIBRARY",
];

const ADD_NAME_FIELD: &str = "New variable name";
const ADD_PATH_FIELD: &str = "New variable path";
const REMOVE_FIELD: &str = "Remove variable";
const REMOVE_NONE: &str = "none";

pub(super) fn is_immutable_env_var(name: &str) -> bool {
    PREDEFINED_ENV_VARS.contains(&name)
}

/// Extract `${VAR}` and `$(VAR)` references from `(lib ... (uri "..."))` entries in a KiCad
/// library table, ignoring `(descr ...)` and `(options ...)` and excluding `KIPRJMOD`
/// (`dialog_configure_paths.cpp:134-189`).
pub(super) fn extract_uri_env_vars(table_text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let Ok(root) = crate::editors::sexpr::parse(table_text) else {
        return found;
    };
    for lib in root.all("lib") {
        let Some(uri_node) = lib.get("uri") else {
            continue;
        };
        let uri = uri_node.arg(0);
        let mut rest = uri.as_str();
        while let Some(i) = rest.find('$') {
            rest = &rest[i + 1..];
            let close = match rest.as_bytes().first() {
                Some(b'{') => '}',
                Some(b'(') => ')',
                _ => continue,
            };
            let Some((var, next)) = rest[1..].split_once(close) else {
                break;
            };
            rest = next;
            let name = var.trim();
            if !name.is_empty()
                && name != "KIPRJMOD"
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                found.insert(name.to_owned());
            }
        }
    }
    found
}

/// Scan project and global symbol, footprint, and design-block library tables for `${VAR}` / `$(VAR)`.
fn discover_table_env_vars(project_dir: Option<&Path>) -> BTreeSet<String> {
    let mut vars = BTreeSet::new();
    let table_names = [
        crate::editors::lib_tables::SYM,
        crate::editors::lib_tables::FP,
        "design-block-lib-table",
    ];
    for table in table_names {
        let mut paths = Vec::new();
        if let Some(dir) = project_dir {
            paths.push(dir.join(table));
        }
        paths.extend(crate::editors::lib_tables::globals(table));
        for p in paths {
            if let Ok(text) = std::fs::read_to_string(&p) {
                vars.extend(extract_uri_env_vars(&text));
            }
        }
    }
    vars
}

/// Validate and normalize an environment variable name per KiCad's `ENV_VAR_NAME_VALIDATOR`
/// (`common/validators.cpp:71-140`): ASCII uppercase letters, digits (not first), and `_`,
/// rejecting empty names and `KIPRJMOD`.
pub(super) fn validate_env_var_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Environment variable name cannot be empty.".into());
    }
    let upper = trimmed.to_ascii_uppercase();
    let mut chars = upper.chars();
    let Some(first) = chars.next() else {
        return Err("Environment variable name cannot be empty.".into());
    };
    if !(first.is_ascii_uppercase() || first == '_') {
        return Err(
            "Environment variable name must start with a letter (A-Z) or underscore (_).".into(),
        );
    }
    if !chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') {
        return Err(
            "Environment variable name may only contain letters (A-Z), digits (0-9), and underscores (_)."
                .into(),
        );
    }
    if upper == "KIPRJMOD" {
        return Err("KIPRJMOD is managed per project and cannot be added here.".into());
    }
    Ok(upper)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct EnvVarRow {
    pub name: String,
    pub value: String,
    pub settings_value: Option<String>,
    pub defined_externally: bool,
    pub immutable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ConfigurePathsPlan {
    pub json_text: String,
    pub updated: usize,
    pub added: usize,
    pub removed: usize,
}

impl ConfigurePathsPlan {
    pub(super) fn changed(&self) -> bool {
        self.updated > 0 || self.added > 0 || self.removed > 0
    }

    pub(super) fn summary(&self) -> String {
        if !self.changed() {
            return "No path changes.".into();
        }
        let mut parts = Vec::new();
        if self.updated > 0 {
            parts.push(format!("updates {}", counted(self.updated, "path")));
        }
        if self.added > 0 {
            parts.push(format!("adds {}", counted(self.added, "path")));
        }
        if self.removed > 0 {
            parts.push(format!("removes {}", counted(self.removed, "path")));
        }
        let joined = parts.join(", ");
        let mut chars = joined.chars();
        match chars.next() {
            Some(c) => format!("{}{}.", c.to_uppercase(), chars.as_str()),
            None => "No path changes.".into(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct ConfigurePathsForm {
    pub settings_path: PathBuf,
    pub original_bytes: Option<Vec<u8>>,
    pub original_json: String,
    pub rows: Vec<EnvVarRow>,
    pub editable_indices: Vec<(usize, usize)>,
    pub remove_idx: Option<usize>,
    pub removable_names: Vec<String>,
    pub new_name_idx: usize,
    pub new_path_idx: usize,
}

fn parse_kicad_common_vars(root: &JsonValue) -> Result<BTreeMap<String, String>, String> {
    let Some(root_obj) = root.as_object() else {
        return Err("kicad_common.json root must be a JSON object.".into());
    };
    let Some(env_val) = root_obj.get("environment") else {
        return Ok(BTreeMap::new());
    };
    let Some(env_obj) = env_val.as_object() else {
        return Err("kicad_common.json 'environment' must be a JSON object.".into());
    };
    let Some(vars_val) = env_obj.get("vars") else {
        return Ok(BTreeMap::new());
    };
    let Some(vars_obj) = vars_val.as_object() else {
        return Err("kicad_common.json 'environment.vars' must be a JSON object.".into());
    };
    let mut out = BTreeMap::new();
    for (k, v) in vars_obj {
        let Some(s) = v.as_str() else {
            return Err(format!(
                "kicad_common.json 'environment.vars.{k}' must be a string."
            ));
        };
        out.insert(k.clone(), s.to_owned());
    }
    Ok(out)
}

/// Load path variables from `kicad_common.json` text, library-table URI references, and external
/// environment lookup. Distinguishes an externally defined empty value `Some("")` from unset
/// `None` (`dialog_configure_paths.cpp:176-180`).
pub(super) fn load_env_vars(
    json_text: &str,
    table_vars: &BTreeSet<String>,
    ext_env: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<EnvVarRow>, String> {
    let root: JsonValue = if json_text.trim().is_empty() {
        JsonValue::Object(Map::new())
    } else {
        serde_json::from_str(json_text)
            .map_err(|e| format!("Could not parse kicad_common.json: {e}"))?
    };
    let json_vars = parse_kicad_common_vars(&root)?;

    let mut rows = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for &name in PREDEFINED_ENV_VARS {
        if name == "KIPRJMOD" {
            continue;
        }
        seen.insert(name.to_owned());
        let external_val = ext_env(name);
        let settings_val = json_vars.get(name).cloned();
        let defined_externally = external_val.is_some();
        let value = external_val
            .or_else(|| settings_val.clone())
            .unwrap_or_default();
        rows.push(EnvVarRow {
            name: name.to_owned(),
            value,
            settings_value: settings_val,
            defined_externally,
            immutable: true,
        });
    }

    let mut extra_names: BTreeSet<String> = json_vars.keys().cloned().collect();
    extra_names.extend(table_vars.iter().cloned());

    for name in extra_names {
        if name == "KIPRJMOD" || !seen.insert(name.clone()) {
            continue;
        }
        let external_val = ext_env(&name);
        let settings_val = json_vars.get(&name).cloned();
        let defined_externally = external_val.is_some();
        let value = external_val
            .or_else(|| settings_val.clone())
            .unwrap_or_default();
        rows.push(EnvVarRow {
            name: name.clone(),
            value,
            settings_value: settings_val,
            defined_externally,
            immutable: is_immutable_env_var(&name),
        });
    }

    Ok(rows)
}

/// Plan an update to `environment.vars` inside `kicad_common.json`, preserving all other keys
/// and respecting KiCad's rules (`dialog_configure_paths.cpp:239-284`,
/// `common_settings.cpp:187-216`):
/// - Externally defined vars keep their previously stored JSON value if any, never persisting
///   external-only values.
/// - Named non-external rows that already have a value cannot be silently deleted by clearing
///   their path; removal is explicit via `remove_name` (and immutable predefined vars cannot be
///   removed).
/// - Unset default/table-only rows left empty are skipped (not persisted).
pub(super) fn plan_update_kicad_common_vars(
    original_json: &str,
    rows: &[EnvVarRow],
    edited_values: &[String],
    remove_name: Option<&str>,
    new_name: &str,
    new_path: &str,
    ext_env: &dyn Fn(&str) -> Option<String>,
) -> Result<ConfigurePathsPlan, String> {
    let mut root: JsonValue = if original_json.trim().is_empty() {
        JsonValue::Object(Map::new())
    } else {
        serde_json::from_str(original_json)
            .map_err(|e| format!("Could not parse kicad_common.json: {e}"))?
    };
    // Validate existing `environment` and `environment.vars` structure so malformed shapes or
    // non-string entries are never silently dropped on save.
    let _ = parse_kicad_common_vars(&root)?;

    if let Some(rm) = remove_name
        && is_immutable_env_var(rm)
    {
        return Err(format!("Predefined variable '{rm}' cannot be removed."));
    }

    let mut new_vars: Map<String, JsonValue> = Map::new();
    let mut updated = 0usize;
    let mut added = 0usize;
    let mut removed = 0usize;

    for (i, row) in rows.iter().enumerate() {
        if row.defined_externally {
            if let Some(sv) = &row.settings_value {
                new_vars.insert(row.name.clone(), JsonValue::String(sv.clone()));
            }
            continue;
        }
        if remove_name == Some(row.name.as_str()) {
            if row.settings_value.is_some() {
                removed += 1;
            }
            continue;
        }
        let edited = edited_values
            .get(i)
            .map(String::as_str)
            .unwrap_or(row.value.as_str())
            .trim();
        if edited.is_empty() {
            if row.settings_value.is_some() {
                return Err(format!(
                    "Environment variable path for '{}' cannot be empty.",
                    row.name
                ));
            }
            // Default / unset predefined or table-discovered var stays omitted from JSON.
            continue;
        }
        if row.settings_value.as_deref() != Some(edited) {
            updated += 1;
        }
        new_vars.insert(row.name.clone(), JsonValue::String(edited.to_owned()));
    }

    let new_name_trimmed = new_name.trim();
    let new_path_trimmed = new_path.trim();
    if !new_name_trimmed.is_empty() || !new_path_trimmed.is_empty() {
        let norm_name = validate_env_var_name(new_name_trimmed)?;
        if new_path_trimmed.is_empty() {
            return Err("Environment variable path cannot be empty.".into());
        }
        if rows.iter().any(|r| r.name == norm_name && remove_name != Some(r.name.as_str())) {
            return Err(format!(
                "Path variable '{norm_name}' already exists; edit it in the list above."
            ));
        }
        if ext_env(&norm_name).is_some() {
            return Err(format!(
                "Path variable '{norm_name}' is already defined externally."
            ));
        }
        new_vars.insert(norm_name, JsonValue::String(new_path_trimmed.to_owned()));
        added += 1;
    }

    let root_obj = root
        .as_object_mut()
        .ok_or("kicad_common.json root must be a JSON object.")?;
    let env_entry = root_obj
        .entry("environment")
        .or_insert_with(|| JsonValue::Object(Map::new()));
    if !env_entry.is_object() {
        *env_entry = JsonValue::Object(Map::new());
    }
    if let Some(env_obj) = env_entry.as_object_mut() {
        env_obj.insert("vars".into(), JsonValue::Object(new_vars));
    }

    let mut json_text = serde_json::to_string_pretty(&root)
        .map_err(|e| format!("Could not serialize kicad_common.json: {e}"))?;
    json_text.push('\n');

    Ok(ConfigurePathsPlan {
        json_text,
        updated,
        added,
        removed,
    })
}

fn write_kicad_common_atomic(
    path: &Path,
    expected_original: Option<&[u8]>,
    new_text: &str,
) -> Result<(), String> {
    let current = match std::fs::read(path) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("Could not read {}: {e}", path.display())),
    };
    if current.as_deref() != expected_original {
        return Err(
            "kicad_common.json changed on disk while Configure Paths was open. Close and reopen it."
                .into(),
        );
    }

    let parent = path
        .parent()
        .ok_or_else(|| format!("Invalid settings path: {}", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;

    let existing_perms = std::fs::metadata(path).ok().map(|m| m.permissions());
    let mut tmp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("Could not create temp file in {}: {e}", parent.display()))?;
    tmp.write_all(new_text.as_bytes())
        .map_err(|e| format!("Could not write temp file: {e}"))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| format!("Could not sync temp file: {e}"))?;
    if let Some(perms) = existing_perms {
        let _ = std::fs::set_permissions(tmp.path(), perms);
    }
    if expected_original.is_none() {
        tmp.persist_noclobber(path).map_err(|e| {
            if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                "kicad_common.json was created on disk while Configure Paths was open. Close and reopen it."
                    .into()
            } else {
                format!("Could not save {}: {}", path.display(), e.error)
            }
        })?;
    } else {
        let recheck = match std::fs::read(path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("Could not read {}: {e}", path.display())),
        };
        if recheck.as_deref() != expected_original {
            return Err(
                "kicad_common.json changed on disk while Configure Paths was open. Close and reopen it."
                    .into(),
            );
        }
        tmp.persist(path)
            .map_err(|e| format!("Could not save {}: {}", path.display(), e.error))?;
    }
    Ok(())
}

impl Form {
    pub(super) fn lay_out_configure_paths(&mut self, mut data: ConfigurePathsForm) {
        let mut fields = Vec::new();
        fields.push(Field::new("Environment Variables", Value::Head));
        data.editable_indices.clear();
        data.removable_names.clear();
        data.remove_idx = None;

        let mut external_rows = Vec::new();
        for (row_idx, row) in data.rows.iter().enumerate() {
            if row.defined_externally {
                external_rows.push(row);
            } else {
                let field_idx = fields.len();
                fields.push(Field::new(
                    row.name.clone(),
                    Value::Text(TextBox::line(row.value.clone())),
                ));
                data.editable_indices.push((row_idx, field_idx));
                if !row.immutable && row.settings_value.is_some() {
                    data.removable_names.push(row.name.clone());
                }
            }
        }

        if !data.removable_names.is_empty() {
            let mut choices = vec![REMOVE_NONE.to_owned()];
            choices.extend(data.removable_names.iter().cloned());
            data.remove_idx = Some(fields.len());
            fields.push(Field::new(REMOVE_FIELD, Value::One(choices, 0)));
        }

        fields.push(Field::new("Add Variable", Value::Head));
        data.new_name_idx = fields.len();
        fields.push(Field::new(
            ADD_NAME_FIELD,
            Value::Text(TextBox::line(String::new())),
        ));
        data.new_path_idx = fields.len();
        fields.push(Field::new(
            ADD_PATH_FIELD,
            Value::Text(TextBox::line(String::new())),
        ));

        if !external_rows.is_empty() {
            fields.push(Field::new("Externally Defined (read-only)", Value::Head));
            for row in external_rows {
                fields.push(Field::new(
                    format!("{} = {}", row.name, row.value),
                    Value::Head,
                ));
            }
        }

        self.active = data
            .editable_indices
            .first()
            .map(|&(_, fi)| fi)
            .unwrap_or(data.new_name_idx);
        self.fields = fields;
        self.configure_paths = data;
    }

    pub(super) fn configure_paths_plan(&self) -> Result<ConfigurePathsPlan, String> {
        let d = &self.configure_paths;
        let mut edited: Vec<String> = d.rows.iter().map(|r| r.value.clone()).collect();
        for &(row_idx, field_idx) in &d.editable_indices {
            if let Some(Value::Text(tb)) = self.fields.get(field_idx).map(|f| &f.value) {
                edited[row_idx] = tb.text.clone();
            }
        }
        let remove_name = d.remove_idx.and_then(|idx| {
            let Value::One(_, at) = self.fields.get(idx)?.value else {
                return None;
            };
            (at > 0)
                .then(|| d.removable_names.get(at - 1).map(String::as_str))
                .flatten()
        });
        let new_name = self
            .fields
            .get(d.new_name_idx)
            .and_then(|f| match &f.value {
                Value::Text(tb) => Some(tb.text.as_str()),
                _ => None,
            })
            .unwrap_or("");
        let new_path = self
            .fields
            .get(d.new_path_idx)
            .and_then(|f| match &f.value {
                Value::Text(tb) => Some(tb.text.as_str()),
                _ => None,
            })
            .unwrap_or("");
        plan_update_kicad_common_vars(
            &d.original_json,
            &d.rows,
            &edited,
            remove_name,
            new_name,
            new_path,
            &|k| std::env::var(k).ok(),
        )
    }

    pub(super) fn configure_paths_said(&self) -> Result<String, String> {
        self.configure_paths_plan().map(|p| p.summary())
    }
}

impl KicadBloodPane {
    pub(in super::super) fn open_configure_paths(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let settings_dir =
            crate::engine::kicad_settings().ok_or("Cannot find the KiCad settings folder.")?;
        let settings_path = settings_dir.join("kicad_common.json");
        let (original_bytes, original_json) = match std::fs::read(&settings_path) {
            Ok(bytes) => {
                let text = String::from_utf8(bytes.clone())
                    .map_err(|e| format!("kicad_common.json is not valid UTF-8: {e}"))?;
                (Some(bytes), text)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (None, String::new()),
            Err(e) => return Err(format!("Could not read {}: {e}", settings_path.display())),
        };

        let proj_dir = self
            .project
            .read(cx)
            .project()
            .and_then(|p| p.file.parent().map(Path::to_path_buf))
            .or_else(|| {
                self.sheets
                    .values()
                    .next()
                    .and_then(|s| s.doc.path().parent().map(Path::to_path_buf))
            });
        let table_vars = discover_table_env_vars(proj_dir.as_deref());
        let rows = load_env_vars(&original_json, &table_vars, &|k| std::env::var(k).ok())?;

        let mut form = Form::new(Kind::ConfigurePaths, settings_path.clone(), 0);
        form.lay_out_configure_paths(ConfigurePathsForm {
            settings_path,
            original_bytes,
            original_json,
            rows,
            editable_indices: Vec::new(),
            remove_idx: None,
            removable_names: Vec::new(),
            new_name_idx: 0,
            new_path_idx: 0,
        });
        form.settle();
        self.bulk = Some(form);
        cx.notify();
        Ok(())
    }

    pub(super) fn apply_configure_paths(&mut self) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let plan = form.configure_paths_plan()?;
        if !plan.changed() {
            self.message = Some("No path changes to save.".into());
            return Ok(());
        }
        let d = &form.configure_paths;
        write_kicad_common_atomic(
            &d.settings_path,
            d.original_bytes.as_deref(),
            &plan.json_text,
        )?;
        self.message = Some(format!(
            "Saved {} ({})",
            d.settings_path.display(),
            plan.summary()
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn validate_env_var_name_and_extract_uri_vars_match_kicad() {
        assert_eq!(validate_env_var_name("my_lib_1").unwrap(), "MY_LIB_1");
        assert_eq!(validate_env_var_name("_LOCAL").unwrap(), "_LOCAL");
        assert!(validate_env_var_name("").is_err());
        assert!(validate_env_var_name("   ").is_err());
        assert!(validate_env_var_name("1ABC").is_err());
        assert!(validate_env_var_name("MY-LIB").is_err());
        assert!(validate_env_var_name("MY LIB").is_err());
        assert!(validate_env_var_name("KIPRJMOD").is_err());

        let table = r#"(sym_lib_table
            (lib (name "A") (uri "${KIPRJMOD}/A.kicad_sym") (options "$(OPTS_ONLY)") (descr "Example ${DOC_ONLY}"))
            (lib (name "B") (uri "${GOOD}/$(SUB)/B.kicad_sym") (descr "${IGNORED_DESCR}"))
        )"#;
        let vars = extract_uri_env_vars(table);
        assert_eq!(
            vars,
            ["GOOD".to_owned(), "SUB".to_owned()].into_iter().collect()
        );
        let fp_table = r#"(fp_lib_table
            (lib (name "F") (uri "${KIPRJMOD}/A.pretty") (options "$(OPTS_ONLY)"))
        )"#;
        assert!(extract_uri_env_vars(fp_table).is_empty());
    }

    #[test]
    fn load_and_plan_preserves_json_external_vars_and_requires_explicit_removal() {
        let src = r#"{
  "system": { "text_editor": "code -w" },
  "environment": {
    "other_key": 42,
    "vars": {
      "KICAD10_SYMBOL_DIR": "/stored/sym",
      "CUSTOM_LIB": "/old/custom"
    }
  }
}
"#;
        let table_vars: BTreeSet<String> = ["MY_PARTS".to_owned()].into_iter().collect();
        let ext = |k: &str| match k {
            "KICAD10_SYMBOL_DIR" => Some("/ext/sym".into()),
            "KICAD10_FOOTPRINT_DIR" => Some("/ext/fp".into()),
            "EMPTY_EXT" => Some(String::new()),
            "OUTSIDE_EXT" => Some("/outside".into()),
            _ => None,
        };
        let src_with_empty = r#"{
  "system": { "text_editor": "code -w" },
  "environment": {
    "other_key": 42,
    "vars": {
      "KICAD10_SYMBOL_DIR": "/stored/sym",
      "EMPTY_EXT": "/stored/fallback",
      "CUSTOM_LIB": "/old/custom"
    }
  }
}
"#;
        let rows = load_env_vars(src_with_empty, &table_vars, &ext).unwrap();

        assert!(rows.iter().any(|r| r.name == "KICAD10_DESIGN_BLOCK_DIR"));
        assert!(rows.iter().any(|r| r.name == "BACKPLANE_KICAD_LIBRARY"));
        assert!(rows.iter().any(|r| r.name == "MY_PARTS"));

        // Externally defined empty value `Some("")` is distinct from unset `None` and preserves
        // its stored JSON fallback across unrelated edits (`dialog_configure_paths.cpp:176-180`).
        let empty_ext_row = rows.iter().find(|r| r.name == "EMPTY_EXT").unwrap();
        assert!(empty_ext_row.defined_externally);
        assert_eq!(empty_ext_row.value, "");
        assert_eq!(
            empty_ext_row.settings_value.as_deref(),
            Some("/stored/fallback")
        );

        let sym_row = rows.iter().find(|r| r.name == "KICAD10_SYMBOL_DIR").unwrap();
        assert!(sym_row.defined_externally);
        assert_eq!(sym_row.value, "/ext/sym");
        assert_eq!(sym_row.settings_value.as_deref(), Some("/stored/sym"));

        let fp_row = rows
            .iter()
            .find(|r| r.name == "KICAD10_FOOTPRINT_DIR")
            .unwrap();
        assert!(fp_row.defined_externally);
        assert!(fp_row.settings_value.is_none());

        // Edit CUSTOM_LIB -> "/new/custom", add "vendor_dir" -> "/opt/vendor".
        let mut edited: Vec<String> = rows.iter().map(|r| r.value.clone()).collect();
        let custom_idx = rows.iter().position(|r| r.name == "CUSTOM_LIB").unwrap();
        edited[custom_idx] = "/new/custom".into();

        let plan = plan_update_kicad_common_vars(
            src_with_empty,
            &rows,
            &edited,
            None,
            "vendor_dir",
            "/opt/vendor",
            &ext,
        )
        .unwrap();
        assert_eq!(plan.updated, 1);
        assert_eq!(plan.added, 1);
        assert_eq!(plan.removed, 0);

        let parsed: JsonValue = serde_json::from_str(&plan.json_text).unwrap();
        assert_eq!(parsed["system"]["text_editor"], "code -w");
        assert_eq!(parsed["environment"]["other_key"], 42);
        assert_eq!(
            parsed["environment"]["vars"]["KICAD10_SYMBOL_DIR"],
            "/stored/sym"
        );
        assert_eq!(
            parsed["environment"]["vars"]["EMPTY_EXT"],
            "/stored/fallback"
        );
        assert!(parsed["environment"]["vars"]
            .get("KICAD10_FOOTPRINT_DIR")
            .is_none());
        assert_eq!(parsed["environment"]["vars"]["CUSTOM_LIB"], "/new/custom");
        assert_eq!(parsed["environment"]["vars"]["VENDOR_DIR"], "/opt/vendor");

        // Adding a variable already defined externally refuses.
        assert!(plan_update_kicad_common_vars(
            src_with_empty,
            &rows,
            &edited,
            None,
            "outside_ext",
            "/try",
            &ext,
        )
        .is_err());

        // Malformed environment.vars (non-string value or non-object) refuses instead of dropping.
        let bad_json = r#"{"environment":{"vars":{"NUM":123}}}"#;
        assert!(load_env_vars(bad_json, &BTreeSet::new(), &|_| None).is_err());
        assert!(plan_update_kicad_common_vars(
            bad_json,
            &[],
            &[],
            None,
            "A",
            "/a",
            &|_| None,
        )
        .is_err());

        // Clearing CUSTOM_LIB without explicit removal MUST refuse (no silent delete).
        edited[custom_idx].clear();
        assert!(plan_update_kicad_common_vars(
            src_with_empty,
            &rows,
            &edited,
            None,
            "",
            "",
            &ext,
        )
        .is_err());

        // Explicit removal removes CUSTOM_LIB cleanly, while removing immutable vars refuses.
        let rm_plan = plan_update_kicad_common_vars(
            src_with_empty,
            &rows,
            &edited,
            Some("CUSTOM_LIB"),
            "",
            "",
            &ext,
        )
        .unwrap();
        assert_eq!(rm_plan.removed, 1);
        let parsed_rm: JsonValue = serde_json::from_str(&rm_plan.json_text).unwrap();
        assert!(parsed_rm["environment"]["vars"].get("CUSTOM_LIB").is_none());

        assert!(plan_update_kicad_common_vars(
            src_with_empty,
            &rows,
            &edited,
            Some("KICAD10_SYMBOL_DIR"),
            "",
            "",
            &ext,
        )
        .is_err());

        // Duplicate and empty new path refuse.
        edited[custom_idx] = "/old/custom".into();
        assert!(plan_update_kicad_common_vars(
            src_with_empty,
            &rows,
            &edited,
            None,
            "CUSTOM_LIB",
            "/x",
            &ext,
        )
        .is_err());
        assert!(plan_update_kicad_common_vars(
            src_with_empty,
            &rows,
            &edited,
            None,
            "NEW_VAR",
            "   ",
            &ext,
        )
        .is_err());

        // Integration: updating MY_PARTS in JSON resolves `${MY_PARTS}/Parts.kicad_sym` via
        // `lib_tables::resolve` without mutating process environment.
        let my_idx = rows.iter().position(|r| r.name == "MY_PARTS").unwrap();
        edited[my_idx] = "/v2/parts".into();
        let upd = plan_update_kicad_common_vars(
            src_with_empty,
            &rows,
            &edited,
            None,
            "",
            "",
            &ext,
        )
        .unwrap();
        let upd_root: JsonValue = serde_json::from_str(&upd.json_text).unwrap();
        let upd_vars = parse_kicad_common_vars(&upd_root).unwrap();
        let resolved = crate::editors::lib_tables::resolve(
            "${MY_PARTS}/Parts.kicad_sym",
            None,
            None,
            true,
            &|k| upd_vars.get(k).cloned(),
        )
        .unwrap();
        assert_eq!(resolved, PathBuf::from("/v2/parts/Parts.kicad_sym"));
    }

    #[test]
    fn atomic_save_refuses_concurrent_external_edit() {
        let dir = std::env::temp_dir().join(format!("kb_cfg_paths_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("kicad_common.json");
        let orig = b"{\"environment\":{\"vars\":{}}}\n";
        std::fs::write(&file, orig).unwrap();

        std::fs::write(&file, b"{\"system\":{\"changed\":true}}\n").unwrap();
        assert!(write_kicad_common_atomic(&file, Some(orig), "{}\n").is_err());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "{\"system\":{\"changed\":true}}\n"
        );

        // Matching original succeeds.
        let cur = std::fs::read(&file).unwrap();
        write_kicad_common_atomic(&file, Some(&cur), "{\"ok\":true}\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"ok\":true}\n");

        // Absent original (`None`) refuses to clobber a file created meanwhile.
        assert!(write_kicad_common_atomic(&file, None, "{\"clobber\":true}\n").is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"ok\":true}\n");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
