//! Read-only discovery, metadata parsing, and real-engine preview for KiCad Design Blocks
//! (`.kicad_blocks` libraries containing `<Name>.kicad_block/` folders with optional
//! `<Name>.kicad_sch`, `<Name>.kicad_pcb`, and `<Name>.json` metadata).

use super::{
    lib_tables,
    sexpr::{self, Sexpr},
};
use crate::canvas;
use serde_json::{Map as JsonMap, Value as JsonValue};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

pub const LIB_EXT: &str = "kicad_blocks";
pub const BLOCK_EXT: &str = "kicad_block";

#[derive(Clone, Debug, PartialEq)]
pub struct DesignBlockEntry {
    pub lib_name: String,
    pub name: String,
    pub dir: PathBuf,
    /// True if `<Name>.kicad_block` is a symlinked directory (listed as in KiCad 17.4,
    /// but Step 1b refuses to delete or rename symlinks).
    pub symlinked: bool,
    pub schematic: Option<PathBuf>,
    pub board: Option<PathBuf>,
    pub metadata_path: PathBuf,
    pub description: String,
    pub keywords: String,
    /// Ordered `(key, display_value)` pairs for UI display (order preserved via `serde_json/preserve_order`).
    pub fields: Vec<(String, String)>,
    /// Original JSON values for `fields` so non-string values are preserved unchanged on save (Step 1b).
    pub raw_fields: JsonMap<String, JsonValue>,
    /// Original non-string JSON values for `description` / `keywords` if present (never duplicated in `extra_json`).
    pub raw_description: Option<JsonValue>,
    pub raw_keywords: Option<JsonValue>,
    /// Unknown top-level JSON keys preserved for non-destructive writes in Step 1b.
    pub extra_json: JsonMap<String, JsonValue>,
    /// Non-fatal error reading or parsing `<name>.json`; the block remains listed.
    pub metadata_error: Option<String>,
}

impl DesignBlockEntry {
    pub fn lib_id(&self) -> String {
        format!("{}:{}", self.lib_name, self.name)
    }

    pub fn has_schematic(&self) -> bool {
        self.schematic.is_some()
    }

    pub fn has_board(&self) -> bool {
        self.board.is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.schematic.is_none() && self.board.is_none()
    }

    pub fn matches_query(&self, q_lower: &str) -> bool {
        if q_lower.is_empty() {
            return true;
        }
        self.name.to_lowercase().contains(q_lower)
            || self.lib_name.to_lowercase().contains(q_lower)
            || self.description.to_lowercase().contains(q_lower)
            || self.keywords.to_lowercase().contains(q_lower)
            || self.fields.iter().any(|(k, v)| {
                k.to_lowercase().contains(q_lower) || v.to_lowercase().contains(q_lower)
            })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DesignBlockLibrary {
    pub name: String,
    pub uri: String,
    pub path: Option<PathBuf>,
    pub description: String,
    pub missing: bool,
    pub error: Option<String>,
    pub blocks: Vec<DesignBlockEntry>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DesignBlockCatalog {
    pub libraries: Vec<DesignBlockLibrary>,
}

impl DesignBlockCatalog {
    /// Load global and project `design-block-lib-table` entries. Project rows override global rows
    /// with the same nickname, matching KiCad's `DESIGN_BLOCK_LIB_TABLE`.
    pub fn load_for_project(project_dir: Option<&Path>) -> Self {
        let mut tables = lib_tables::globals(lib_tables::DESIGN_BLOCK);
        if let Some(dir) = project_dir {
            let proj_table = dir.join(lib_tables::DESIGN_BLOCK);
            if proj_table.exists() {
                tables.push(proj_table);
            }
        }
        Self::load_from_tables(&tables, project_dir)
    }

    /// Load from an explicit ordered list of `design-block-lib-table` files (later tables override
    /// earlier ones by nickname). Unreadable or unparseable tables (including nested `"Table"` rows)
    /// are reported as error entries instead of being silently dropped.
    pub fn load_from_tables(tables: &[PathBuf], project_dir: Option<&Path>) -> Self {
        let mut by_name: HashMap<String, usize> = HashMap::new();
        let mut rows: Vec<(String, String, String, Option<PathBuf>)> = Vec::new();
        let mut table_errors: Vec<DesignBlockLibrary> = Vec::new();
        let mut visited: HashSet<PathBuf> = HashSet::new();

        for table_path in tables {
            collect_table_rows(
                table_path,
                None,
                project_dir,
                &mut visited,
                &mut by_name,
                &mut rows,
                &mut table_errors,
            );
        }

        let mut libraries: Vec<DesignBlockLibrary> = rows
            .into_iter()
            .map(|(name, uri, descr, path)| load_library_dir(&name, &uri, &descr, path))
            .collect();
        libraries.extend(table_errors);
        libraries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Self { libraries }
    }

    pub fn block_count(&self) -> usize {
        self.libraries.iter().map(|l| l.blocks.len()).sum()
    }

    pub fn find(&self, lib: &str, name: &str) -> Option<&DesignBlockEntry> {
        self.libraries
            .iter()
            .find(|l| l.name == lib)
            .and_then(|l| l.blocks.iter().find(|b| b.name == name))
    }
}

fn push_table_error(
    table_errors: &mut Vec<DesignBlockLibrary>,
    label: Option<&str>,
    table_path: &Path,
    reason: String,
) {
    let name = label
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            table_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("design-block-lib-table")
                .to_string()
        });
    table_errors.push(DesignBlockLibrary {
        name,
        uri: table_path.display().to_string(),
        path: Some(table_path.to_path_buf()),
        description: String::new(),
        missing: !table_path.exists(),
        error: Some(reason),
        blocks: Vec::new(),
    });
}

fn collect_table_rows(
    table_path: &Path,
    label: Option<&str>,
    project_dir: Option<&Path>,
    visited: &mut HashSet<PathBuf>,
    by_name: &mut HashMap<String, usize>,
    rows: &mut Vec<(String, String, String, Option<PathBuf>)>,
    table_errors: &mut Vec<DesignBlockLibrary>,
) {
    let canonical = fs::canonicalize(table_path).unwrap_or_else(|_| table_path.to_path_buf());
    if !visited.insert(canonical) {
        return;
    }
    let text = match fs::read_to_string(table_path) {
        Ok(t) => t,
        Err(e) => {
            push_table_error(
                table_errors,
                label,
                table_path,
                format!("Cannot read library table {}: {e}", table_path.display()),
            );
            return;
        }
    };
    let root = match sexpr::parse(&text) {
        Ok(r) => r,
        Err(e) => {
            push_table_error(
                table_errors,
                label,
                table_path,
                format!("Cannot parse library table {}: {e}", table_path.display()),
            );
            return;
        }
    };
    if root.key() != "design_block_lib_table" {
        push_table_error(
            table_errors,
            label,
            table_path,
            format!(
                "Invalid library table {}: expected design_block_lib_table, found {}",
                table_path.display(),
                root.key()
            ),
        );
        return;
    }
    for lib in root.all("lib") {
        let disabled = lib.all("disabled").next().is_some()
            || lib
                .items()
                .iter()
                .any(|n| matches!(n, Sexpr::Atom(a) if a == "disabled"));
        if disabled {
            continue;
        }
        let name = lib.get("name").map(|n| n.arg(0)).unwrap_or_default();
        let kind_s = lib
            .get("type")
            .map(|n| n.arg(0))
            .unwrap_or_else(|| "KiCad".to_string());
        let kind = kind_s.as_str();
        let uri = lib.get("uri").map(|n| n.arg(0)).unwrap_or_default();
        let descr = lib.get("descr").map(|n| n.arg(0)).unwrap_or_default();
        if name.is_empty() && !kind.eq_ignore_ascii_case("Table") {
            continue;
        }
        let resolved = resolve_uri(&uri, table_path.parent(), project_dir);
        if kind.eq_ignore_ascii_case("Table") {
            match resolved {
                Some(nested) => collect_table_rows(
                    &nested,
                    Some(&name),
                    project_dir,
                    visited,
                    by_name,
                    rows,
                    table_errors,
                ),
                None => push_table_error(
                    table_errors,
                    Some(&name),
                    Path::new(&uri),
                    format!("Unresolved nested library table path: {uri}"),
                ),
            }
            continue;
        }
        if let Some(&idx) = by_name.get(&name) {
            rows[idx] = (name, uri, descr, resolved);
        } else {
            let idx = rows.len();
            by_name.insert(name.clone(), idx);
            rows.push((name, uri, descr, resolved));
        }
    }
}

fn resolve_uri(uri: &str, table_dir: Option<&Path>, project_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = lib_tables::resolved_design_block(uri, project_dir) {
        return Some(p);
    }
    let trimmed = uri.trim();
    if trimmed.is_empty() || trimmed.contains('$') {
        return None;
    }
    let p = PathBuf::from(trimmed);
    if p.is_absolute() {
        Some(p)
    } else if let Some(base) = project_dir.or(table_dir) {
        Some(base.join(p))
    } else {
        Some(p)
    }
}

pub fn load_library_dir(
    name: &str,
    uri: &str,
    description: &str,
    path: Option<PathBuf>,
) -> DesignBlockLibrary {
    let Some(dir) = path else {
        return DesignBlockLibrary {
            name: name.to_string(),
            uri: uri.to_string(),
            path: None,
            description: description.to_string(),
            missing: true,
            error: Some(format!("Unresolved library path: {uri}")),
            blocks: Vec::new(),
        };
    };
    if !dir.is_dir() {
        return DesignBlockLibrary {
            name: name.to_string(),
            uri: uri.to_string(),
            path: Some(dir.clone()),
            description: description.to_string(),
            missing: true,
            error: Some(format!("Library folder not found: {}", dir.display())),
            blocks: Vec::new(),
        };
    }

    let read_dir = match fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) => {
            return DesignBlockLibrary {
                name: name.to_string(),
                uri: uri.to_string(),
                path: Some(dir),
                description: description.to_string(),
                missing: false,
                error: Some(format!("Cannot read library folder: {e}")),
                blocks: Vec::new(),
            };
        }
    };

    let mut blocks = Vec::new();
    for entry in read_dir.flatten() {
        let p = entry.path();
        let symlinked = fs::symlink_metadata(&p)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        // Follow symlinks when checking directory status (matches KiCad 17.4 wxDIR_DIRS).
        if !p.is_dir() {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(block_name) = fname
            .strip_suffix(&format!(".{BLOCK_EXT}"))
            .map(str::to_string)
        else {
            continue;
        };
        if block_name.is_empty() {
            continue;
        }
        blocks.push(load_block_entry(name, &block_name, p, symlinked));
    }

    blocks.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    DesignBlockLibrary {
        name: name.to_string(),
        uri: uri.to_string(),
        path: Some(dir),
        description: description.to_string(),
        missing: false,
        error: None,
        blocks,
    }
}

pub fn load_block_entry(
    lib_name: &str,
    block_name: &str,
    dir: PathBuf,
    symlinked: bool,
) -> DesignBlockEntry {
    let sch_path = dir.join(format!("{block_name}.kicad_sch"));
    let pcb_path = dir.join(format!("{block_name}.kicad_pcb"));
    let metadata_path = dir.join(format!("{block_name}.json"));

    let schematic = sch_path.is_file().then_some(sch_path);
    let board = pcb_path.is_file().then_some(pcb_path);

    let mut description = String::new();
    let mut keywords = String::new();
    let mut fields = Vec::new();
    let mut raw_fields = JsonMap::new();
    let mut raw_description = None;
    let mut raw_keywords = None;
    let mut extra_json = JsonMap::new();
    let mut metadata_error = None;

    if metadata_path.exists() {
        match fs::read_to_string(&metadata_path) {
            Ok(raw) => match serde_json::from_str::<JsonValue>(&raw) {
                Ok(JsonValue::Object(obj)) => {
                    for (k, v) in obj {
                        match k.as_str() {
                            "description" => {
                                if let Some(s) = v.as_str() {
                                    description = s.to_string();
                                } else if !v.is_null() {
                                    raw_description = Some(v);
                                }
                            }
                            "keywords" => {
                                if let Some(s) = v.as_str() {
                                    keywords = s.to_string();
                                } else if !v.is_null() {
                                    raw_keywords = Some(v);
                                }
                            }
                            "fields" => {
                                if let Some(fmap) = v.as_object() {
                                    for (fk, fv) in fmap {
                                        let display = fv
                                            .as_str()
                                            .map(str::to_string)
                                            .unwrap_or_else(|| fv.to_string());
                                        fields.push((fk.clone(), display));
                                        raw_fields.insert(fk.clone(), fv.clone());
                                    }
                                } else if !v.is_null() {
                                    extra_json.insert(k, v);
                                }
                            }
                            _ => {
                                extra_json.insert(k, v);
                            }
                        }
                    }
                }
                Ok(_) => {
                    metadata_error = Some("Metadata JSON must be an object".to_string());
                }
                Err(e) => {
                    metadata_error = Some(format!("Unreadable metadata JSON: {e}"));
                }
            },
            Err(e) => {
                metadata_error = Some(format!("Cannot read metadata file: {e}"));
            }
        }
    }

    DesignBlockEntry {
        lib_name: lib_name.to_string(),
        name: block_name.to_string(),
        dir,
        symlinked,
        schematic,
        board,
        metadata_path,
        description,
        keywords,
        fields,
        raw_fields,
        raw_description,
        raw_keywords,
        extra_json,
        metadata_error,
    }
}

/// Fitted real-engine scene preview for a Design Block's `.kicad_sch` or `.kicad_pcb`.
pub struct BlockPreview {
    pub scene: canvas::Scene,
    pub view: canvas::Viewport,
}

impl BlockPreview {
    pub fn from_items(items: Vec<canvas::Item>, is_schematic: bool) -> Result<Self, String> {
        let mut scene = canvas::Scene::new(items);
        scene.keep_fills = is_schematic;
        scene.hide_paper();
        let bounds = scene
            .content_bounds()
            .ok_or_else(|| "No visible graphics in block".to_string())?;
        let mut view = canvas::Viewport::default();
        view.grid_mm = 0.0;
        view.fit(bounds);
        Ok(Self { scene, view })
    }
}

/// Load a block half's `canvas::Item`s through the real Blood engine (`Document::open` + `doc.scene()`).
/// Returns `Send` data so this always runs off the UI thread.
pub fn load_engine_preview_items(path: &Path) -> Result<Vec<canvas::Item>, String> {
    let mut doc = crate::engine::Document::open(path)?;
    let scene = doc.scene()?;
    Ok(scene.into_items())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn write_block(
        lib: &Path,
        name: &str,
        sch: Option<&str>,
        pcb: Option<&str>,
        json: Option<&str>,
    ) {
        let dir = lib.join(format!("{name}.kicad_block"));
        fs::create_dir_all(&dir).unwrap();
        if let Some(s) = sch {
            fs::write(dir.join(format!("{name}.kicad_sch")), s).unwrap();
        }
        if let Some(p) = pcb {
            fs::write(dir.join(format!("{name}.kicad_pcb")), p).unwrap();
        }
        if let Some(j) = json {
            fs::write(dir.join(format!("{name}.json")), j).unwrap();
        }
    }

    #[test]
    fn missing_library_does_not_hide_other_libraries() {
        let tmp = tempfile::tempdir().unwrap();
        let good = tmp.path().join("Good.kicad_blocks");
        fs::create_dir_all(&good).unwrap();
        write_block(
            &good,
            "Reg5V",
            Some("(kicad_sch (version 20250114))"),
            None,
            Some(r#"{"description":"5V LDO"}"#),
        );

        let table = tmp.path().join("design-block-lib-table");
        let uri = |p: &Path| p.to_string_lossy().replace('\\', "/");
        fs::write(
            &table,
            format!(
                "(design_block_lib_table (version 7)\n  (lib (name \"Missing\") (type \"KiCad\") (uri \"{}/NoSuch.kicad_blocks\") (options \"\") (descr \"\"))\n  (lib (name \"Good\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"Power\"))\n)\n",
                uri(tmp.path()),
                uri(&good)
            ),
        )
        .unwrap();

        let cat = DesignBlockCatalog::load_from_tables(&[table], Some(tmp.path()));
        assert_eq!(cat.libraries.len(), 2);
        let good_lib = cat.libraries.iter().find(|l| l.name == "Good").unwrap();
        assert!(!good_lib.missing);
        assert_eq!(good_lib.blocks.len(), 1);
        assert_eq!(good_lib.blocks[0].description, "5V LDO");

        let miss_lib = cat.libraries.iter().find(|l| l.name == "Missing").unwrap();
        assert!(miss_lib.missing);
        assert!(miss_lib.error.is_some());
        assert!(miss_lib.blocks.is_empty());
    }

    #[test]
    fn unreadable_or_corrupt_tables_and_nested_tables_report_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let bad_top = tmp.path().join("bad-top-table");
        fs::write(&bad_top, "(design_block_lib_table (unclosed").unwrap();

        let missing_top = tmp.path().join("missing-top-table");

        let bad_nested = tmp.path().join("bad-nested-table");
        fs::write(&bad_nested, "(wrong_root (version 7))").unwrap();

        let good_top = tmp.path().join("good-top-table");
        fs::write(
            &good_top,
            format!(
                "(design_block_lib_table (version 7)\n  (lib (name \"BadNested\") (type \"Table\") (uri \"{}\") (options \"\") (descr \"\"))\n)\n",
                bad_nested.display()
            ),
        )
        .unwrap();

        let cat = DesignBlockCatalog::load_from_tables(
            &[bad_top, missing_top, good_top],
            Some(tmp.path()),
        );
        assert_eq!(cat.libraries.len(), 3);
        assert!(cat.libraries.iter().all(|l| l.error.is_some()));
        assert!(cat.libraries.iter().any(|l| l.name == "BadNested"));
        assert!(cat.libraries.iter().any(|l| l.name == "bad-top-table"));
        assert!(cat.libraries.iter().any(|l| l.name == "missing-top-table"));
    }

    #[test]
    fn unreadable_json_does_not_hide_block_or_neighbors() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Mixed.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        write_block(&lib, "Broken", Some("(kicad_sch)"), None, Some("{not valid json"));
        write_block(
            &lib,
            "Healthy",
            Some("(kicad_sch)"),
            Some("(kicad_pcb)"),
            Some(r#"{"description":"OK","keywords":"usb"}"#),
        );

        let loaded = load_library_dir("Mixed", &lib.display().to_string(), "", Some(lib));
        assert_eq!(loaded.blocks.len(), 2);
        let broken = loaded.blocks.iter().find(|b| b.name == "Broken").unwrap();
        assert!(broken.metadata_error.is_some());
        assert!(broken.has_schematic());
        assert!(!broken.has_board());

        let healthy = loaded.blocks.iter().find(|b| b.name == "Healthy").unwrap();
        assert!(healthy.metadata_error.is_none());
        assert_eq!(healthy.description, "OK");
        assert!(healthy.has_schematic() && healthy.has_board());
    }

    #[test]
    fn single_half_and_empty_block_folders_load_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Halves.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        write_block(&lib, "SchOnly", Some("(kicad_sch)"), None, None);
        write_block(&lib, "PcbOnly", None, Some("(kicad_pcb)"), None);
        write_block(&lib, "Empty", None, None, None);

        let loaded = load_library_dir("Halves", &lib.display().to_string(), "", Some(lib));
        assert_eq!(loaded.blocks.len(), 3);
        let sch = loaded.blocks.iter().find(|b| b.name == "SchOnly").unwrap();
        assert!(sch.has_schematic() && !sch.has_board() && !sch.is_empty());
        let pcb = loaded.blocks.iter().find(|b| b.name == "PcbOnly").unwrap();
        assert!(!pcb.has_schematic() && pcb.has_board() && !pcb.is_empty());
        let empty = loaded.blocks.iter().find(|b| b.name == "Empty").unwrap();
        assert!(empty.is_empty() && empty.metadata_error.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_block_folder_is_listed_and_marked_linked() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("external.kicad_block");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("Linked.kicad_sch"), "(kicad_sch)").unwrap();
        fs::write(target.join("Linked.json"), r#"{"description":"Linked block"}"#).unwrap();

        let lib = tmp.path().join("Sym.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        write_block(&lib, "Real", Some("(kicad_sch)"), None, None);
        std::os::unix::fs::symlink(&target, lib.join("Linked.kicad_block")).unwrap();

        let loaded = load_library_dir("Sym", &lib.display().to_string(), "", Some(lib));
        assert_eq!(loaded.blocks.len(), 2);
        let linked = loaded.blocks.iter().find(|b| b.name == "Linked").unwrap();
        assert!(linked.symlinked);
        assert!(linked.has_schematic());
        assert_eq!(linked.description, "Linked block");
        let real = loaded.blocks.iter().find(|b| b.name == "Real").unwrap();
        assert!(!real.symlinked);
    }

    #[test]
    fn five_hundred_blocks_enumerate_and_filter_fast() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Big.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        for i in 0..500 {
            let name = format!("Block_{i:03}");
            let meta = format!(r#"{{"description":"Power stage {i}","keywords":"buck ldo {i}"}}"#);
            write_block(&lib, &name, Some("(kicad_sch)"), Some("(kicad_pcb)"), Some(&meta));
        }

        let t0 = Instant::now();
        let loaded = load_library_dir("Big", &lib.display().to_string(), "", Some(lib));
        let elapsed = t0.elapsed();
        assert_eq!(loaded.blocks.len(), 500);
        assert!(elapsed.as_secs() < 5, "500 blocks took too long: {elapsed:?}");

        let matched: Vec<_> = loaded.blocks.iter().filter(|b| b.matches_query("block_42")).collect();
        assert_eq!(matched.len(), 10); // Block_420..Block_429
    }

    #[test]
    fn non_alphabetical_fields_unknown_keys_and_non_string_values_are_preserved() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Meta.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        write_block(
            &lib,
            "Custom",
            Some("(kicad_sch)"),
            None,
            Some(r#"{"description":42,"keywords":["k1","k2"],"fields":{"Zeta":"3","Alpha":100,"Middle":"2"},"custom_vendor_flag":true}"#),
        );

        let loaded = load_library_dir("Meta", &lib.display().to_string(), "", Some(lib));
        let b = &loaded.blocks[0];
        // Non-alphabetical order preserved via serde_json preserve_order:
        assert_eq!(
            b.fields,
            vec![
                ("Zeta".into(), "3".into()),
                ("Alpha".into(), "100".into()),
                ("Middle".into(), "2".into()),
            ]
        );
        // Raw JSON types preserved for non-destructive writes in Step 1b:
        assert_eq!(b.raw_fields.get("Alpha"), Some(&JsonValue::from(100)));
        assert_eq!(b.raw_description, Some(JsonValue::from(42)));
        assert!(b.raw_keywords.is_some());
        assert!(!b.extra_json.contains_key("description"));
        assert!(!b.extra_json.contains_key("keywords"));
        assert_eq!(b.extra_json.get("custom_vendor_flag"), Some(&JsonValue::Bool(true)));
    }

    #[test]
    fn nested_table_and_project_override_work() {
        let tmp = tempfile::tempdir().unwrap();
        let lib_a = tmp.path().join("A.kicad_blocks");
        let lib_b = tmp.path().join("B.kicad_blocks");
        fs::create_dir_all(&lib_a).unwrap();
        fs::create_dir_all(&lib_b).unwrap();
        write_block(&lib_a, "OldBlock", Some("(kicad_sch)"), None, None);
        write_block(&lib_b, "NewBlock", Some("(kicad_sch)"), None, None);

        let uri = |p: &Path| p.to_string_lossy().replace('\\', "/");
        let nested = tmp.path().join("nested-table");
        fs::write(
            &nested,
            format!(
                "(design_block_lib_table (version 7) (lib (name \"Shared\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\")))",
                uri(&lib_a)
            ),
        )
        .unwrap();
        let global = tmp.path().join("global-table");
        fs::write(
            &global,
            format!(
                "(design_block_lib_table (version 7) (lib (name \"Inc\") (type \"Table\") (uri \"{}\") (options \"\") (descr \"\")))",
                uri(&nested)
            ),
        )
        .unwrap();
        let project = tmp.path().join("project-table");
        fs::write(
            &project,
            format!(
                "(design_block_lib_table (version 7) (lib (name \"Shared\") (type \"KiCad\") (uri \"{}\") (options \"\") (descr \"\")))",
                uri(&lib_b)
            ),
        )
        .unwrap();

        let cat = DesignBlockCatalog::load_from_tables(&[global, project], Some(tmp.path()));
        assert_eq!(cat.libraries.len(), 1);
        assert_eq!(cat.libraries[0].name, "Shared");
        assert_eq!(cat.libraries[0].blocks.len(), 1);
        assert_eq!(cat.libraries[0].blocks[0].name, "NewBlock");
    }

    #[test]
    #[ignore = "set KICAD_174_BLOCKS_DIR to a library saved by live KiCad 17.4"]
    fn reads_real_174_saved_library_blocks() {
        let dir = PathBuf::from(
            std::env::var("KICAD_174_BLOCKS_DIR").expect("KICAD_174_BLOCKS_DIR not set"),
        );
        let lib = load_library_dir("From174", &dir.display().to_string(), "", Some(dir));
        assert!(!lib.missing && lib.error.is_none());
        assert_eq!(lib.blocks.len(), 3);

        let both = lib.blocks.iter().find(|b| b.name == "Both174").unwrap();
        assert!(both.has_schematic() && both.has_board());
        assert_eq!(both.description, "Tube amp both halves");
        assert_eq!(both.keywords, "audio tube both");

        let pcb = lib.blocks.iter().find(|b| b.name == "PcbOnly174").unwrap();
        assert!(!pcb.has_schematic() && pcb.has_board());
        assert_eq!(pcb.description, "Tube amp pcb only");
        assert_eq!(pcb.keywords, "audio tube pcb");

        let sch = lib.blocks.iter().find(|b| b.name == "SchOnly174").unwrap();
        assert!(sch.has_schematic() && !sch.has_board());
        assert_eq!(sch.description, "Tube amp sch only");
        assert_eq!(sch.keywords, "audio tube sch");
        assert_eq!(
            sch.fields,
            vec![
                ("Zeta".into(), "3".into()),
                ("Alpha".into(), "1".into()),
                ("Middle".into(), "2".into()),
            ]
        );
    }
}
