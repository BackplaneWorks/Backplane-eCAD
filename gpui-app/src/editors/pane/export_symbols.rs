//! KiCad's Export Symbols to Library (`eeschema.EditorControl.exportSymbolsToLibrary`,
//! `sch_editor_control.cpp:750-870`):
//! collects all placed symbols across every sheet in the schematic hierarchy (excluding power
//! symbols, including derived `(extends ...)` power symbols, by default), flattens `(extends ...)`
//! inheritance so exported definitions are self-contained, checks format-version compatibility
//! across sheets and existing libraries, refuses conflicting definitions for the same exported
//! name, and merges into a compatible existing `.kicad_sym` library (preserving unrelated symbols
//! and header) or writes a new one.
use super::*;
use crate::editors::sexpr::{self, Sexpr, atom, list, quote};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Current KiCad 10.99 symbol library format version for newly created `.kicad_sym` files.
pub(super) const CURRENT_SYM_LIB_VERSION: u32 = 20261130;

/// Valid symbol library file versions in ascending order (`eeschema/sch_file_versions.h:34-71`).
const SYMBOL_LIB_VERSIONS: &[u32] = &[
    20200126, 20200820, 20200827, 20200908, 20201005, 20210619, 20211014, 20220101, 20220102,
    20220126, 20220328, 20220331, 20220914, 20230620, 20231120, 20240529, 20240819, 20241209,
    20250318, 20250324, 20250829, 20250901, 20250925, 20251024, 20260508, 20260622, 20260629,
    20260710, 20260826, 20260830, 20261015, 20261106, 20261123, 20261130,
];

/// Map a schematic file version to the newest valid `.kicad_sym` library version not above it
/// (e.g. KiCad 10 sheet `20260306 -> 20251024`, KiCad 9 sheet `20250114 -> 20241209`) so exported
/// libraries remain loadable by the KiCad version that wrote the schematic.
pub(super) fn sheet_to_lib_version(sheet_version: u32) -> u32 {
    SYMBOL_LIB_VERSIONS
        .iter()
        .copied()
        .rfind(|&v| v <= sheet_version)
        .unwrap_or(SYMBOL_LIB_VERSIONS[0])
}

/// Format-compatibility bucket for KiCad symbol parsing boundaries:
/// - `< 20250318`: legacy `"~"` property value migration (`sch_io_kicad_sexpr_parser.cpp:1460`)
/// - `< 20260826`: legacy bold stroke width migration (`sch_io_kicad_sexpr_parser.cpp:1019`)
/// - `>= 20260826`: current format
fn format_bucket(version: u32) -> u8 {
    if version < 20250318 {
        0
    } else if version < 20260826 {
        1
    } else {
        2
    }
}

/// Extract the bare symbol item name from `"Lib:Item"` or `"Item"`.
fn bare_symbol_name(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, item)| item)
}

/// Extract the library nickname prefix from `"Lib:Item"`, if present.
fn lib_namespace(name: &str) -> Option<&str> {
    name.split_once(':').map(|(ns, _)| ns).filter(|ns| !ns.is_empty())
}

/// Resolve a parent `(extends "...")` target in `defs`, preferring `"{ns}:{parent}"` before bare
/// `"{parent}"` when `parent` is unqualified.
fn lookup_parent<'a>(
    defs: &'a HashMap<String, &'a Sexpr>,
    current_ns: Option<&str>,
    parent: &str,
) -> Option<(&'a str, &'a Sexpr)> {
    if parent.contains(':') {
        return defs.get_key_value(parent).map(|(k, v)| (k.as_str(), *v));
    }
    if let Some(ns) = current_ns {
        let qualified = format!("{ns}:{parent}");
        if let Some((k, v)) = defs.get_key_value(&qualified) {
            return Some((k.as_str(), *v));
        }
    }
    defs.get_key_value(parent).map(|(k, v)| (k.as_str(), *v))
}

/// True if `def` is a power symbol directly or via `(extends ...)`.
fn is_power_def(
    defs: &HashMap<String, &Sexpr>,
    def_key: &str,
    fallback_ns: Option<&str>,
    def: &Sexpr,
) -> bool {
    let mut visited = HashSet::new();
    let mut cur_key = def_key;
    let mut cur_ns = lib_namespace(def_key).or(fallback_ns);
    let mut cur = def;
    loop {
        if cur.get("power").is_some() {
            return true;
        }
        if !visited.insert(cur_key.to_owned()) {
            return false;
        }
        let Some(ext) = cur.get("extends").map(|e| e.arg(0)).filter(|s| !s.is_empty()) else {
            return false;
        };
        let Some((next_key, next_def)) = lookup_parent(defs, cur_ns, &ext) else {
            return false;
        };
        cur_key = next_key;
        cur_ns = lib_namespace(next_key).or(cur_ns);
        cur = next_def;
    }
}

/// Where a field's name is: after the bare word `private`, if it has one. A quoted "private" is a name.
fn name_at(prop: &Sexpr) -> usize {
    usize::from(matches!(prop.items().get(1), Some(Sexpr::Atom(a)) if a == "private"))
}

/// The fields every symbol has. KiCad knows them without regard to case; `MPN` and `mpn` are two fields
/// (`sch_io_kicad_sexpr_parser.cpp:1441-1450`).
const STANDARD: [&str; 5] = ["Reference", "Value", "Footprint", "Datasheet", "Description"];

fn is_standard(name: &str) -> bool {
    STANDARD.iter().any(|s| s.eq_ignore_ascii_case(name))
}

/// Whether two field names are of one field.
fn same_field(a: &str, b: &str) -> bool {
    a == b || is_standard(a) && a.eq_ignore_ascii_case(b)
}

/// Whether a derived symbol leaves this field to its parent, as it does by having it empty
/// (`lib_symbol.cpp:960-965`, `1009-1020`, `1040-1045`). Before 20250318 `~` is empty, and footprint filters
/// are words with space between them (`sch_io_kicad_sexpr_parser.cpp:1460`, `1541`).
fn left_to_parent(name: &str, value: &str, version: u32) -> bool {
    let value = if version < 20250318 && value == "~" { "" } else { value };
    match name {
        "ki_fp_filters" => value.trim_matches([' ', '\t', '\r', '\n']).is_empty(),
        "ki_keywords" => value.is_empty(),
        _ => is_standard(name) && value.is_empty(),
    }
}

/// Flatten `(extends ...)` inheritance into a self-contained `(symbol "<export_name>" ...)` node.
/// Each sub-symbol is renamed at most once from its own definition's bare name to `export_name`.
fn flatten_symbol_def(
    defs: &HashMap<String, &Sexpr>,
    def_key: &str,
    fallback_ns: Option<&str>,
    def: &Sexpr,
    export_name: &str,
    version: u32,
    visited: &mut HashSet<String>,
) -> Sexpr {
    let cur_ns = lib_namespace(def_key).or(fallback_ns);
    let mut merged: Vec<Sexpr> = Vec::new();

    if visited.insert(def_key.to_owned()) {
        if let Some(ext) = def.get("extends").map(|e| e.arg(0)).filter(|s| !s.is_empty()) {
            if let Some((parent_key, parent_def)) = lookup_parent(defs, cur_ns, &ext) {
                let flat_parent = flatten_symbol_def(
                    defs,
                    parent_key,
                    cur_ns,
                    parent_def,
                    export_name,
                    version,
                    visited,
                );
                merged.extend(flat_parent.items().iter().skip(2).cloned());
            }
        }
    }

    let own_bare = bare_symbol_name(def_key);
    for child in def.items().iter().skip(2) {
        if child.key() == "extends" {
            continue;
        }
        let mut node = child.clone();
        if node.key() == "symbol" && node.items().len() >= 2 {
            if own_bare != export_name {
                let sub = node.arg(0);
                let sub_bare = bare_symbol_name(&sub);
                if let Some(suffix) = sub_bare.strip_prefix(own_bare) {
                    if suffix.starts_with('_') {
                        node.items_mut()[1] = quote(&format!("{export_name}{suffix}"));
                    }
                }
            }
            // Replace inherited sub-symbol with same unit/style name if present.
            let sub_name = node.arg(0);
            merged.retain(|m| !(m.key() == "symbol" && m.arg(0) == sub_name));
            merged.push(node);
        } else if node.key() == "property" {
            // `MPN` and `mpn` are two fields, as in KiCad.
            let pname = node.arg(name_at(&node));
            if let Some(pos) = merged
                .iter()
                .position(|m| m.key() == "property" && same_field(&m.arg(name_at(m)), &pname))
            {
                if !left_to_parent(&pname, &node.arg(name_at(&node) + 1), version) {
                    merged[pos] = node;
                }
            } else {
                merged.push(node);
            }
        } else {
            // Single-valued symbol attributes override inherited ones.
            if matches!(
                node.key(),
                "pin_numbers"
                    | "pin_names"
                    | "exclude_from_sim"
                    | "in_bom"
                    | "on_board"
                    | "power"
                    | "duplicate_pin_numbers_are_jumpers"
                    | "embedded_fonts"
            ) {
                let k = node.key().to_owned();
                merged.retain(|m| m.key() != k);
            }
            merged.push(node);
        }
    }

    let mut out = Vec::with_capacity(merged.len() + 1);
    out.push(quote(export_name));
    out.extend(merged);
    list("symbol", out)
}

/// Flatten a single embedded `(lib_symbols (symbol "<def_key>" ...))` from a schematic into a
/// self-contained `(symbol "<export_name>" ...)` node, resolving any `(extends ...)` chain.
pub(super) fn flatten_embedded_symbol(
    sch: &Sexpr,
    def_key: &str,
    fallback_ns: Option<&str>,
    export_name: &str,
) -> Option<Sexpr> {
    let lib_symbols = sch.get("lib_symbols")?;
    let defs: HashMap<String, &Sexpr> = lib_symbols
        .all("symbol")
        .map(|s| (s.arg(0), s))
        .collect();
    let def = defs.get(def_key).copied()?;
    let version = sch
        .get("version")
        .and_then(|v| v.arg(0).parse::<u32>().ok())
        .unwrap_or(CURRENT_SYM_LIB_VERSION);
    let mut visited = HashSet::new();
    Some(flatten_symbol_def(
        &defs,
        def_key,
        fallback_ns,
        def,
        export_name,
        version,
        &mut visited,
    ))
}

/// Collect and flatten all exported symbol definitions across `sheets`, returning
/// `(export_version, exported_by_name)`.
///
/// - Processes every placed `(lib_id, def_key)` across all sheets (preserving both `L:X` and
///   aliased `lib_name = "X_1"` placements regardless of order).
/// - Refuses conflicting definitions for the same exported name (across libraries or across sheets)
///   while deduplicating identical flattened definitions.
/// - Refuses mixing sheets whose `(version ...)` values cross KiCad's format migration boundaries
///   (`20250318`, `20260826`).
pub(super) fn collect_exported_symbols(
    sheets: &[(PathBuf, Sexpr)],
    include_power: bool,
) -> Result<(u32, BTreeMap<String, Sexpr>), String> {
    let mut sheet_version: Option<u32> = None;
    let mut exported: BTreeMap<String, (String, Sexpr)> = BTreeMap::new();

    for (path, sheet) in sheets {
        let raw_ver = sheet
            .get("version")
            .and_then(|v| v.arg(0).parse::<u32>().ok())
            .unwrap_or(CURRENT_SYM_LIB_VERSION);
        let ver = sheet_to_lib_version(raw_ver);
        if let Some(prev_ver) = sheet_version {
            if format_bucket(prev_ver) != format_bucket(ver) {
                return Err(format!(
                    "Cannot export symbols from sheets with incompatible KiCad format versions ({prev_ver} vs {ver} in '{}'). Save all sheets in the same format first.",
                    path.display()
                ));
            }
            sheet_version = Some(prev_ver.max(ver));
        } else {
            sheet_version = Some(ver);
        }

        let mut defs: HashMap<String, &Sexpr> = HashMap::new();
        if let Some(lib_syms) = sheet.get("lib_symbols") {
            for sym in lib_syms.all("symbol") {
                let key = sym.arg(0);
                if !key.is_empty() {
                    defs.insert(key, sym);
                }
            }
        }

        for placed in sheet.all("symbol") {
            let lib_id = placed.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
            let lib_name = placed
                .get("lib_name")
                .map(|n| n.arg(0))
                .filter(|s| !s.is_empty());
            let def_key = lib_name.as_deref().unwrap_or(lib_id.as_str());
            if def_key.is_empty() {
                continue;
            }
            let Some(&def) = defs.get(def_key) else {
                continue;
            };
            let fallback_ns = lib_namespace(&lib_id);
            if !include_power && is_power_def(&defs, def_key, fallback_ns, def) {
                continue;
            }
            let export_name = bare_symbol_name(def_key).to_owned();
            if export_name.is_empty() {
                continue;
            }
            let origin_label = match (&lib_name, lib_id.is_empty()) {
                (Some(alias), false) if alias != &lib_id => format!("{lib_id} ({alias})"),
                _ if !lib_id.is_empty() => lib_id.clone(),
                _ => def_key.to_owned(),
            };
            let mut visited = HashSet::new();
            let flat =
                flatten_symbol_def(&defs, def_key, fallback_ns, def, &export_name, raw_ver, &mut visited);

            if let Some((prev_label, prev_flat)) = exported.get(&export_name) {
                if prev_flat.compact() != flat.compact() {
                    return Err(format!(
                        "Conflicting symbol name '{export_name}' from '{prev_label}' and '{origin_label}'."
                    ));
                }
                continue;
            }
            exported.insert(export_name, (origin_label, flat));
        }
    }

    let version = sheet_version.unwrap_or(CURRENT_SYM_LIB_VERSION);
    let map = exported
        .into_iter()
        .map(|(name, (_, node))| (name, node))
        .collect();
    Ok((version, map))
}

/// Merge `exported` symbols into an existing `.kicad_sym` library (keeping its header and all
/// unrelated symbols, replacing only symbols whose names are in `exported`), or create a fresh
/// `(kicad_symbol_lib ...)` at `export_version` when `existing` is `None`.
///
/// Refuses to merge into an existing library whose `(version ...)` is in a different KiCad format
/// migration bucket (`< 20250318`, `< 20260826`, `>= 20260826`) so symbols from incompatible
/// formats are never mixed.
pub(super) fn merge_symbol_library(
    existing: Option<&str>,
    export_version: u32,
    exported: &BTreeMap<String, Sexpr>,
) -> Result<String, String> {
    let Some(existing_text) = existing else {
        let mut items = vec![
            list("version", [atom(&export_version.to_string())]),
            list("generator", [quote("kicad_blood")]),
            list("generator_version", [quote("10.99")]),
        ];
        items.extend(exported.values().cloned());
        return Ok(list("kicad_symbol_lib", items).to_file());
    };

    let parsed = sexpr::parse(existing_text)
        .map_err(|e| format!("Existing library file is not valid S-expression: {e}"))?;
    if parsed.key() != "kicad_symbol_lib" {
        return Err("Existing file is not a KiCad symbol library (kicad_symbol_lib).".into());
    }

    let existing_ver = parsed
        .get("version")
        .and_then(|v| v.arg(0).parse::<u32>().ok())
        .unwrap_or(0);
    if format_bucket(existing_ver) != format_bucket(export_version) {
        return Err(format!(
            "Existing library uses KiCad format version {existing_ver}, which is incompatible with the schematic's format version {export_version}. Upgrade the library or export to a new .kicad_sym file."
        ));
    }

    let merged_ver = existing_ver.max(export_version);
    let mut remaining: BTreeMap<&str, &Sexpr> = exported
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    let mut items = Vec::with_capacity(parsed.items().len() + exported.len());
    for child in parsed.items().iter().skip(1) {
        if child.key() == "version" {
            items.push(list("version", [atom(&merged_ver.to_string())]));
            continue;
        }
        if child.key() == "symbol" {
            let name = child.arg(0);
            if let Some(replacement) = remaining.remove(name.as_str()) {
                items.push(replacement.clone());
                continue;
            }
        }
        items.push(child.clone());
    }
    for (_, added) in remaining {
        items.push(added.clone());
    }
    Ok(list("kicad_symbol_lib", items).to_file())
}

/// Normalize a user-chosen `.kicad_sym` output path. Returns `(path, appended_extension)`.
pub(super) fn normalize_sym_path(path: PathBuf) -> (PathBuf, bool) {
    let has_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("kicad_sym"));
    if has_ext {
        (path, false)
    } else {
        let mut os = path.into_os_string();
        os.push(".kicad_sym");
        (PathBuf::from(os), true)
    }
}

/// Write exported symbols into `path`:
/// - When `.kicad_sym` was appended (not explicitly confirmed), uses atomic `create_new(true)` so
///   an unconfirmed existing file is never modified.
/// - When explicitly chosen and already existing, merges exported symbols into the existing
///   `kicad_symbol_lib` (if format-compatible) so unrelated symbols in that library are preserved.
pub(super) fn write_symbol_library_file(
    path: &Path,
    appended_ext: bool,
    export_version: u32,
    exported: &BTreeMap<String, Sexpr>,
) -> Result<(), String> {
    if appended_ext {
        let content = merge_symbol_library(None, export_version, exported)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    format!(
                        "'{}' already exists. Choose it explicitly with the .kicad_sym extension to merge into it.",
                        path.display()
                    )
                } else {
                    format!("Cannot write '{}': {e}", path.display())
                }
            })?;
        file.write_all(content.as_bytes())
            .map_err(|e| format!("Cannot write '{}': {e}", path.display()))
    } else {
        let existing = match fs::read_to_string(path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("Cannot read existing '{}': {e}", path.display())),
        };
        let content = merge_symbol_library(existing.as_deref(), export_version, exported)?;
        fs::write(path, content).map_err(|e| format!("Cannot write '{}': {e}", path.display()))
    }
}

impl KicadBloodPane {
    /// Export placed non-power symbols from the schematic hierarchy into a `.kicad_sym` library
    /// (`eeschema.EditorControl.exportSymbolsToLibrary`).
    pub(super) fn export_symbols_to_library(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Export Symbols to Library is only available in the schematic editor.".into());
        }
        {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
        }

        self.reread_tree()?;
        let sheets = self.sheets_now()?;
        let (export_version, exported) = collect_exported_symbols(&sheets, false)?;
        let count = exported.len();
        if count == 0 {
            return Err("No non-power symbols to export.".into());
        }

        let root_path = self
            .schematic_root_path()
            .or_else(|| sheets.first().map(|(p, _)| p.clone()))
            .unwrap_or_else(|| PathBuf::from("symbols.kicad_sch"));
        let dir = root_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let stem = root_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("symbols");
        let default_name = format!("{stem}.kicad_sym");
        let prompt = cx.prompt_for_new_path(&dir, Some(&default_name));

        cx.spawn(async move |this, cx| {
            let chosen = match prompt.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                Ok(Err(e)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.message = Some(format!("Export Symbols canceled: {e}"));
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let (dest, appended) = normalize_sym_path(chosen);
            let result = cx
                .background_executor()
                .spawn(async move {
                    write_symbol_library_file(&dest, appended, export_version, &exported)?;
                    Ok::<_, String>((count, dest))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((count, dest)) => {
                        this.message = Some(format!(
                            "Exported {count} symbol{} to {}",
                            if count == 1 { "" } else { "s" },
                            dest.display()
                        ));
                    }
                    Err(e) => this.message = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn fields_of_a_derived_symbol_replace_those_of_the_same_name() {
        let sheet = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (lib_symbols
                    (symbol "L:Base"
                        (property "Footprint" "P:SO8") (property private "MPN" "ABC") (property private "Vendor" "Old")
                        (property "private" "kept") (property "mpn" "public"))
                    (symbol "L:Leaf" (extends "Base")
                        (property "Footprint" "") (property private "Vendor" "New") (property private "Stock" "7")))
                (symbol (lib_id "L:Leaf") (uuid "u1")))"#,
        )
        .unwrap();
        let (_, out) = collect_exported_symbols(&[(PathBuf::from("r.kicad_sch"), sheet)], false).unwrap();
        let mut fields: Vec<String> = out["Leaf"].all("property").map(|p| p.compact()).collect();
        fields.sort();
        let mut want = [
            r#"(property "Footprint" "P:SO8")"#,
            r#"(property "mpn" "public")"#,
            r#"(property "private" "kept")"#,
            r#"(property private "MPN" "ABC")"#,
            r#"(property private "Stock" "7")"#,
            r#"(property private "Vendor" "New")"#,
        ];
        want.sort();
        assert_eq!(fields, want);
    }

    #[test]
    fn standard_fields_are_the_same_in_any_case() {
        let sheet = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (lib_symbols
                    (symbol "L:Base" (property "Datasheet" "old.pdf") (property "Footprint" "P:SO8") (property "MPN" "ABC"))
                    (symbol "L:Leaf" (extends "Base")
                        (property "datasheet" "new.pdf") (property "FOOTPRINT" "") (property "mpn" "xyz")))
                (symbol (lib_id "L:Leaf") (uuid "u1")))"#,
        )
        .unwrap();
        let (_, out) = collect_exported_symbols(&[(PathBuf::from("r.kicad_sch"), sheet)], false).unwrap();
        let fields: Vec<String> = out["Leaf"].all("property").map(|p| p.compact()).collect();
        assert_eq!(
            fields,
            [
                r#"(property "datasheet" "new.pdf")"#,
                r#"(property "Footprint" "P:SO8")"#,
                r#"(property "MPN" "ABC")"#,
                r#"(property "mpn" "xyz")"#,
            ]
        );
    }

    #[test]
    fn what_is_empty_depends_on_the_version() {
        let flat = |version: u32| {
            let sheet = sexpr::parse(&format!(
                r#"(kicad_sch (version {version})
                    (lib_symbols
                        (symbol "L:Base" (property "Datasheet" "base.pdf") (property "ki_fp_filters" "SO*"))
                        (symbol "L:Leaf" (extends "Base") (property "Datasheet" "~") (property "ki_fp_filters" "  ")))
                    (symbol (lib_id "L:Leaf") (uuid "u1")))"#
            ))
            .unwrap();
            let (_, out) = collect_exported_symbols(&[(PathBuf::from("r.kicad_sch"), sheet)], false).unwrap();
            out["Leaf"].all("property").map(|p| p.arg(1)).collect::<Vec<_>>()
        };
        assert_eq!(flat(20250114), ["base.pdf", "SO*"]);
        assert_eq!(flat(20260306), ["~", "SO*"]);
    }

    #[test]
    fn exports_non_power_symbols_flattens_extends_and_excludes_derived_power() {
        let sheet = sexpr::parse(
            r##"(kicad_sch (version 20261130)
                (lib_symbols
                    (symbol "Device:X" (in_bom yes) (on_board yes)
                        (property "Reference" "U")
                        (property "Value" "X")
                        (symbol "X_0_1" (rectangle (start -1 2) (end 1 -2)))
                        (symbol "X_1_1" (pin passive line (at 0 3.81 270) (length 1.27))))
                    (symbol "Device:X_1" (extends "X")
                        (property "Value" "X_1"))
                    (symbol "power:GND" (power) (in_bom no)
                        (property "Reference" "#PWR")
                        (symbol "GND_0_1" (polyline (pts (xy 0 0) (xy 0 -1)))))
                    (symbol "power:MY_GND" (extends "GND")
                        (property "Value" "MY_GND")))
                (symbol (lib_id "Device:X_1") (uuid "u1"))
                (symbol (lib_id "power:MY_GND") (uuid "u2")))"##,
        )
        .unwrap();

        let sheets = vec![(PathBuf::from("root.kicad_sch"), sheet)];
        let (ver, exported) = collect_exported_symbols(&sheets, false).unwrap();
        assert_eq!(ver, 20261130);
        assert_eq!(exported.len(), 1, "derived power symbol should be excluded by default");

        let x1 = &exported["X_1"];
        assert_eq!(x1.arg(0), "X_1");
        assert!(x1.get("extends").is_none(), "extends should be flattened away");
        assert_eq!(
            x1.all("property").find(|p| p.arg(0) == "Value").unwrap().arg(1),
            "X_1"
        );
        assert_eq!(
            x1.all("property").find(|p| p.arg(0) == "Reference").unwrap().arg(1),
            "U"
        );
        // X_1 extending X must produce X_1_0_1 and X_1_1_1 (never double-renamed X_1_1_1_1).
        let sub_names: Vec<String> = x1.all("symbol").map(|s| s.arg(0)).collect();
        assert_eq!(sub_names, vec!["X_1_0_1", "X_1_1_1"]);

        // With include_power = true, MY_GND is included and flattened too.
        let (_, exported_all) = collect_exported_symbols(&sheets, true).unwrap();
        assert_eq!(exported_all.len(), 2);
    }

    #[test]
    fn exports_both_plain_and_aliased_placements_and_checks_cross_sheet_conflicts() {
        // Two placements sharing lib_id "L:X" where one uses alias lib_name "X_1":
        // both "X" and "X_1" must be exported regardless of placement order.
        let order_a = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (lib_symbols
                    (symbol "L:X" (property "Value" "alpha"))
                    (symbol "X_1" (property "Value" "beta")))
                (symbol (lib_id "L:X") (uuid "u1"))
                (symbol (lib_id "L:X") (lib_name "X_1") (uuid "u2")))"#,
        )
        .unwrap();
        let order_b = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (lib_symbols
                    (symbol "L:X" (property "Value" "alpha"))
                    (symbol "X_1" (property "Value" "beta")))
                (symbol (lib_id "L:X") (lib_name "X_1") (uuid "u2"))
                (symbol (lib_id "L:X") (uuid "u1")))"#,
        )
        .unwrap();
        for s in [order_a, order_b] {
            let (_, map) = collect_exported_symbols(&[(PathBuf::from("r.kicad_sch"), s)], false)
                .unwrap();
            assert_eq!(map.len(), 2);
            assert!(map.contains_key("X") && map.contains_key("X_1"));
        }

        // Same lib_id across two sheets with different definitions must be refused.
        let s1 = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (lib_symbols (symbol "L:X" (property "Value" "alpha")))
                (symbol (lib_id "L:X") (uuid "u1")))"#,
        )
        .unwrap();
        let s2 = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (lib_symbols (symbol "L:X" (property "Value" "beta")))
                (symbol (lib_id "L:X") (uuid "u2")))"#,
        )
        .unwrap();
        let err = collect_exported_symbols(
            &[(PathBuf::from("a.kicad_sch"), s1), (PathBuf::from("b.kicad_sch"), s2)],
            false,
        )
        .unwrap_err();
        assert!(err.contains("Conflicting symbol name 'X'"), "got: {err}");
    }

    #[test]
    fn refuses_conflicting_bare_names_and_deduplicates_identical_ones() {
        let conflict_a_first = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (lib_symbols
                    (symbol "A:X" (property "Value" "alpha"))
                    (symbol "B:X" (property "Value" "beta")))
                (symbol (lib_id "A:X") (uuid "u1"))
                (symbol (lib_id "B:X") (uuid "u2")))"#,
        )
        .unwrap();
        let conflict_b_first = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (lib_symbols
                    (symbol "A:X" (property "Value" "alpha"))
                    (symbol "B:X" (property "Value" "beta")))
                (symbol (lib_id "B:X") (uuid "u2"))
                (symbol (lib_id "A:X") (uuid "u1")))"#,
        )
        .unwrap();

        for s in [conflict_a_first, conflict_b_first] {
            let err = collect_exported_symbols(&[(PathBuf::from("r.kicad_sch"), s)], false)
                .unwrap_err();
            assert!(err.contains("A:X") && err.contains("B:X"), "got: {err}");
        }

        let identical = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (lib_symbols
                    (symbol "A:X" (property "Value" "same"))
                    (symbol "B:X" (property "Value" "same")))
                (symbol (lib_id "A:X") (uuid "u1"))
                (symbol (lib_id "B:X") (uuid "u2")))"#,
        )
        .unwrap();
        let (_, ok) = collect_exported_symbols(&[(PathBuf::from("r.kicad_sch"), identical)], false)
            .unwrap();
        assert_eq!(ok.len(), 1);
        assert!(ok.contains_key("X"));
    }

    #[test]
    fn merges_compatible_library_refuses_incompatible_version_and_guards_appended_path() {
        let dir = tempdir().unwrap();
        let mut exported = BTreeMap::new();
        exported.insert(
            "X".into(),
            sexpr::parse(r#"(symbol "X" (property "Value" "NewX"))"#).unwrap(),
        );
        exported.insert(
            "Y".into(),
            sexpr::parse(r#"(symbol "Y" (property "Value" "AddedY"))"#).unwrap(),
        );

        // Incompatible older library (20231120 vs 20261130) must be refused without modifying it.
        let old_lib = dir.path().join("old.kicad_sym");
        let old_src = r#"(kicad_symbol_lib (version 20231120) (generator "kicad_symbol_editor")
            (symbol "U" (property "Value" "Unrelated")))"#;
        fs::write(&old_lib, old_src).unwrap();
        let err = write_symbol_library_file(&old_lib, false, CURRENT_SYM_LIB_VERSION, &exported)
            .unwrap_err();
        assert!(err.contains("incompatible"), "got: {err}");
        assert_eq!(fs::read_to_string(&old_lib).unwrap(), old_src);

        // Compatible modern library (20260901 + 20261130) merges cleanly, preserving U and header.
        let lib_path = dir.path().join("parts.kicad_sym");
        fs::write(
            &lib_path,
            r#"(kicad_symbol_lib (version 20260901) (generator "kicad_symbol_editor")
                (symbol "U" (property "Value" "Unrelated"))
                (symbol "X" (property "Value" "OldX")))"#,
        )
        .unwrap();

        // Appended extension refuses to touch an existing file without explicit selection.
        let (dest, appended) = normalize_sym_path(dir.path().join("parts"));
        assert!(appended && dest == lib_path);
        let err = write_symbol_library_file(&dest, true, CURRENT_SYM_LIB_VERSION, &exported)
            .unwrap_err();
        assert!(err.contains("already exists"), "got: {err}");

        // Explicit .kicad_sym merges: keeps U, updates version to max in bucket, replaces X, appends Y.
        write_symbol_library_file(&lib_path, false, CURRENT_SYM_LIB_VERSION, &exported).unwrap();
        let merged = sexpr::parse(&fs::read_to_string(&lib_path).unwrap()).unwrap();
        assert_eq!(merged.get("version").unwrap().arg(0), "20261130");
        let by_name: HashMap<String, String> = merged
            .all("symbol")
            .map(|s| {
                (
                    s.arg(0),
                    s.all("property")
                        .find(|p| p.arg(0) == "Value")
                        .unwrap()
                        .arg(1),
                )
            })
            .collect();
        assert_eq!(by_name.get("U").map(String::as_str), Some("Unrelated"));
        assert_eq!(by_name.get("X").map(String::as_str), Some("NewX"));
        assert_eq!(by_name.get("Y").map(String::as_str), Some("AddedY"));

        // Fresh library stamps CURRENT_SYM_LIB_VERSION (20261130).
        let fresh = dir.path().join("fresh.kicad_sym");
        write_symbol_library_file(&fresh, false, CURRENT_SYM_LIB_VERSION, &exported).unwrap();
        let parsed_fresh = sexpr::parse(&fs::read_to_string(&fresh).unwrap()).unwrap();
        assert_eq!(parsed_fresh.get("version").unwrap().arg(0), "20261130");

        // KiCad 10 sheet (20260306) maps to symbol library version 20251024 and merges into a
        // 20251024 library without bumping its version above what KiCad 10 can read.
        assert_eq!(sheet_to_lib_version(20260306), 20251024);
        assert_eq!(sheet_to_lib_version(20250114), 20241209);
        let k10_sheet = sexpr::parse(
            r#"(kicad_sch (version 20260306)
                (lib_symbols (symbol "L:X" (property "Value" "NewX")))
                (symbol (lib_id "L:X") (uuid "u1")))"#,
        )
        .unwrap();
        let (k10_ver, k10_exp) =
            collect_exported_symbols(&[(PathBuf::from("k10.kicad_sch"), k10_sheet)], false).unwrap();
        assert_eq!(k10_ver, 20251024);
        let k10_lib = dir.path().join("k10.kicad_sym");
        fs::write(
            &k10_lib,
            r#"(kicad_symbol_lib (version 20251024) (generator "kicad_symbol_editor")
                (symbol "U" (property "Value" "KeepMe")))"#,
        )
        .unwrap();
        write_symbol_library_file(&k10_lib, false, k10_ver, &k10_exp).unwrap();
        let k10_merged = sexpr::parse(&fs::read_to_string(&k10_lib).unwrap()).unwrap();
        assert_eq!(k10_merged.get("version").unwrap().arg(0), "20251024");
    }
}
