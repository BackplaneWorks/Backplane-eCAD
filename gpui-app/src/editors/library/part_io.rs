//! KiCad's Library Editor Symbol & Footprint Import/Export
//! (`eeschema.SymbolLibraryControl.exportSymbol`, `symbol_editor.cpp:1120-1160`;
//! `eeschema.SymbolLibraryControl.importSymbol`, `symbol_editor_import_export.cpp:37`;
//! `pcbnew.ModuleEditor.exportFootprint`, `footprint_libraries_utils.cpp:254`;
//! `pcbnew.ModuleEditor.importFootprint`, `footprint_libraries_utils.cpp:84`).
use super::flatten_symbol;
use crate::editors::sexpr::{self, Sexpr, atom, list, quote};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Remembers `(trimmed_text, source_version)` from our own `copy_symbol` so pasting bare
/// `(symbol ...)` text back into a library enforces the exact same version-bucket & downgrade
/// guard as wrapped `.kicad_sym` imports (`sch_io_kicad_sexpr_parser.cpp:1460`).
static COPIED_SYMBOL_VERSION: Mutex<Option<(String, u32)>> = Mutex::new(None);

pub(super) fn remember_copied_symbol_version(text: &str, source_version: Option<u32>) {
    if let Ok(mut slot) = COPIED_SYMBOL_VERSION.lock() {
        *slot = Some((text.trim().to_owned(), source_version.unwrap_or(20241209)));
    }
}

fn remembered_copied_symbol_version(trimmed: &str) -> Option<u32> {
    COPIED_SYMBOL_VERSION
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().filter(|(t, _)| t == trimmed).map(|(_, v)| *v))
}

/// Ensure `path` ends with `.<ext>` (case-insensitive). Uses `OsString::push` instead of
/// `set_extension` so filenames containing dots (e.g. `LM1117-3.3`) become `LM1117-3.3.<ext>`
/// instead of being misread as already having an extension. Returns `(normalized, appended)`.
pub(super) fn ensure_extension(mut path: PathBuf, ext: &str) -> (PathBuf, bool) {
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

/// True when `dest` refers to the same file as `src` (canonicalized when both exist, or raw
/// normalized comparison otherwise).
pub(super) fn is_same_file_path(src: &Path, dest: &Path) -> bool {
    if src == dest {
        return true;
    }
    match (std::fs::canonicalize(src), std::fs::canonicalize(dest)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Format compatibility buckets matching KiCad's symbol parser conversions
/// (`sch_io_kicad_sexpr_parser.cpp:1019,1460`):
/// - `< 20250318`: legacy `"~"` empty-property semantics & baked bold strokes.
/// - `20250318..20260826`: literal `"~"` properties, baked bold strokes.
/// - `>= 20260826`: literal `"~"` properties, unbaked bold strokes (1.6x).
pub(super) fn symbol_format_bucket(version: u32) -> u8 {
    if version < 20250318 {
        0
    } else if version < 20260826 {
        1
    } else {
        2
    }
}

fn parse_version_attr(node: &Sexpr) -> Option<u32> {
    node.get("version")
        .and_then(|v| v.arg(0).parse::<u32>().ok())
}

/// Sanitize a symbol or footprint name into a default `<name>.<ext>` filename.
pub(super) fn default_export_filename(part_name: &str, ext: &str) -> String {
    let sanitized: String = part_name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let base = sanitized.trim().trim_matches('.');
    if base.is_empty() {
        format!("export.{ext}")
    } else {
        format!("{base}.{ext}")
    }
}

/// Rename a symbol's top-level name and its sub-symbol `<old>_<u_s>` names to `<new>_<u_s>`.
fn rename_symbol_node(sym: &mut Sexpr, old_name: &str, new_name: &str) {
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
}

/// Export the symbol at `current_idx` in `cells` to `.kicad_sym` text.
/// Flattens derived (`(extends ...)`) symbols so the exported symbol is self-contained
/// (`SYMBOL_EDIT_FRAME::ExportSymbol`, `symbol_editor.cpp:1152`).
/// Preserves `source_version` on standalone exports, and refuses merging across incompatible
/// KiCad symbol format version buckets (`20250318`, `20260826`).
pub(super) fn export_symbol_to_library_text(
    cells: &[Sexpr],
    current_idx: usize,
    source_version: Option<u32>,
    existing_target: Option<&str>,
) -> Result<String, String> {
    let cell = cells
        .get(current_idx)
        .filter(|c| c.key() == "symbol")
        .ok_or("No symbol to export.")?;
    let exported = if cell.get("extends").is_some() {
        flatten_symbol::flatten_library_symbol(cells, current_idx)?
    } else {
        cell.clone()
    };
    let name = exported.arg(0);
    let src_ver = source_version.unwrap_or(20241209);

    let lib = if let Some(existing_text) = existing_target {
        let mut root = sexpr::parse(existing_text)
            .map_err(|e| format!("Target library is not a valid .kicad_sym file: {e}"))?;
        if root.key() != "kicad_symbol_lib" {
            return Err("Target file is not a (kicad_symbol_lib ...) library.".into());
        }
        let dst_ver = parse_version_attr(&root).unwrap_or(20241209);
        if symbol_format_bucket(src_ver) != symbol_format_bucket(dst_ver) || src_ver > dst_ver {
            return Err(format!(
                "Cannot merge symbol from format version {src_ver} into library version {dst_ver}."
            ));
        }
        let mut replaced = false;
        for child in root.items_mut().iter_mut().skip(1) {
            if child.key() == "symbol" && child.arg(0) == name {
                *child = exported.clone();
                replaced = true;
                break;
            }
        }
        if !replaced {
            root.items_mut().push(exported);
        }
        root
    } else {
        list(
            "kicad_symbol_lib",
            [
                list("version", [atom(&src_ver.to_string())]),
                list("generator", [quote("kicad_blood")]),
                list("generator_version", [quote("10.0")]),
                exported,
            ],
        )
    };

    Ok(lib.to_file())
}

/// Parse a `.kicad_sym` file and prepare all top-level `(symbol ...)` nodes for insertion into
/// a library of `target_version` whose existing symbol names are `existing_names`.
/// Refuses incompatible KiCad format version buckets (`20250318`, `20260826`).
/// Reserves all incoming names before picking collision suffixes (`<name>_1`, `<name>_2`, ...),
/// renames sub-symbols `<old>_<u_s>`, and remaps internal `(extends ...)` references.
pub(super) fn prepare_imported_symbols(
    src_text: &str,
    target_version: Option<u32>,
    existing_names: &BTreeSet<String>,
) -> Result<Vec<Sexpr>, String> {
    let root = sexpr::parse(src_text)
        .map_err(|e| format!("Failed to parse symbol library: {e}"))?;
    if root.key() != "kicad_symbol_lib" {
        return Err("Selected file is not a valid .kicad_sym library.".into());
    }
    let src_ver = parse_version_attr(&root).unwrap_or(20241209);
    let dst_ver = target_version.unwrap_or(20241209);
    if symbol_format_bucket(src_ver) != symbol_format_bucket(dst_ver) || src_ver > dst_ver {
        return Err(format!(
            "Cannot import symbols from format version {src_ver} into library version {dst_ver}."
        ));
    }

    let raw_syms: Vec<Sexpr> = root
        .items()
        .iter()
        .skip(1)
        .filter(|n| n.key() == "symbol" && !n.arg(0).is_empty())
        .cloned()
        .collect();
    if raw_syms.is_empty() {
        return Err("Selected .kicad_sym file contains no symbols.".into());
    }

    // Reserve all incoming names up front so a collision suffix never steals another incoming
    // symbol's name (e.g. existing `X` + incoming `X`, `X_1`, `Derived -> X_1`).
    let mut taken = existing_names.clone();
    for sym in &raw_syms {
        taken.insert(sym.arg(0));
    }

    let mut rename_map: HashMap<String, String> = HashMap::new();
    let mut planned_names: Vec<(String, String)> = Vec::with_capacity(raw_syms.len());
    let mut claimed_incoming: BTreeSet<String> = BTreeSet::new();

    for sym in &raw_syms {
        let orig = sym.arg(0);
        let chosen = if !existing_names.contains(&orig) && claimed_incoming.insert(orig.clone()) {
            orig.clone()
        } else {
            let mut n = 1u32;
            loop {
                let cand = format!("{orig}_{n}");
                if !taken.contains(&cand) {
                    taken.insert(cand.clone());
                    claimed_incoming.insert(cand.clone());
                    break cand;
                }
                n += 1;
            }
        };
        rename_map.entry(orig.clone()).or_insert_with(|| chosen.clone());
        planned_names.push((orig, chosen));
    }

    let mut out = Vec::with_capacity(raw_syms.len());
    for (mut sym, (orig, chosen)) in raw_syms.into_iter().zip(planned_names) {
        rename_symbol_node(&mut sym, &orig, &chosen);
        if let Some(ext) = sym.get_mut("extends") {
            let parent = ext.arg(0);
            if let Some(mapped) = rename_map.get(&parent) {
                if mapped != &parent && ext.items().len() >= 2 {
                    ext.items_mut()[1] = quote(mapped);
                }
            }
        }
        out.push(sym);
    }
    Ok(out)
}

/// Format an active `(footprint ...)` or legacy `(module ...)` cell for `.kicad_mod` export.
/// When `wrapper_version` is `Some(ver)`, wraps it in `(kicad_footprint_lib (version <ver>) ...)`
/// per `pcb_io_kicad_sexpr.cpp:460-471`.
pub(super) fn export_footprint_text(
    cell: &Sexpr,
    wrapper_version: Option<u32>,
) -> Result<String, String> {
    if !matches!(cell.key(), "footprint" | "module") {
        return Err("No footprint to export.".into());
    }
    if let Some(ver) = wrapper_version {
        let wrapped = list(
            "kicad_footprint_lib",
            [
                list("version", [atom(&ver.to_string())]),
                list("generator", [quote("kicad_blood")]),
                list("generator_version", [quote("10.0")]),
                cell.clone(),
            ],
        );
        return Ok(wrapped.to_file());
    }
    Ok(cell.to_file())
}

/// Convert in a private directory before the user chooses a destination.
pub(super) fn read_footprint_source(source: &Path) -> Result<String, String> {
    if !source.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("dra")) {
        return std::fs::read_to_string(source).map_err(|e| e.to_string());
    }
    let cli = crate::editors::multiboard::find_blood_cli()
        .ok_or("The Backplane-eCAD CLI is required to import Allegro drawings.")?;
    let scratch = tempfile::tempdir().map_err(|e| e.to_string())?;
    let library = scratch.path().join("drawing.pretty");
    let mut command = std::process::Command::new(cli);
    command.args(["fp", "upgrade", "-o"]).arg(&library).arg(source)
        .env("BLOOD_KICAD_NO_BRIDGE", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let result = command.output().map_err(|e| e.to_string())?;
    if !result.status.success() {
        let reason = String::from_utf8_lossy(&result.stderr);
        return Err(format!("Allegro conversion failed ({}). {}", result.status, reason.trim()));
    }
    let name = source.file_name().ok_or("Missing drawing filename")?;
    std::fs::read_to_string(library.join(name).with_extension("kicad_mod"))
        .map_err(|e| e.to_string())
}

/// Validate a `.kicad_mod` file (`(footprint ...)`, legacy `(module ...)`, or
/// `(kicad_footprint_lib ... (footprint ...))`).
pub(super) fn validate_imported_footprint(src_text: &str) -> Result<String, String> {
    let root = sexpr::parse(src_text)
        .map_err(|e| format!("Failed to parse footprint file: {e}"))?;
    match root.key() {
        "footprint" | "module" => Ok(root.arg(0)),
        "kicad_footprint_lib" => root
            .all("footprint")
            .next()
            .map(|fp| fp.arg(0))
            .ok_or_else(|| "Selected .kicad_mod wrapper contains no footprint.".to_owned()),
        _ => Err("Selected file is not a valid .kicad_mod footprint.".into()),
    }
}

/// Write `text` to `path`. When `must_create_new` is true (e.g. an extension was appended),
/// refuses to overwrite an existing file atomically via `create_new(true)`. Otherwise writes
/// via a sibling temp file and atomic rename.
pub(super) fn write_file_safe(
    path: &Path,
    text: &str,
    must_create_new: bool,
) -> Result<(), String> {
    use std::io::Write as _;
    if must_create_new {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    format!("Refusing to overwrite existing file {}", path.display())
                } else {
                    format!("Failed creating {}: {e}", path.display())
                }
            })?;
        file.write_all(text.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|e| format!("Failed writing {}: {e}", path.display()))?;
        return Ok(());
    }

    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("export");
    let pid = std::process::id();
    let mut tmp = None;
    for attempt in 0..32u32 {
        let candidate = parent.join(format!(".{stem}.tmp-{pid}-{attempt}"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                if let Err(e) = file.write_all(text.as_bytes()).and_then(|_| file.sync_all()) {
                    let _ = std::fs::remove_file(&candidate);
                    return Err(format!("Failed writing {}: {e}", path.display()));
                }
                tmp = Some(candidate);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Failed creating {}: {e}", path.display())),
        }
    }
    let tmp = tmp.ok_or_else(|| format!("Failed creating temporary file for {}", path.display()))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Failed saving {}: {e}", path.display()));
    }
    Ok(())
}

/// Format the active symbol (flattened if derived) as a bare `(symbol ...)` S-expression for
/// the system clipboard (`eeschema.SymbolLibraryControl.copySymbol`, `symbol_editor.cpp:1384-1415`).
pub(super) fn copy_symbol_text(doc: &super::LibDoc, cell_idx: usize) -> Result<String, String> {
    let cell = doc.cell(cell_idx).ok_or("No symbol selected.")?;
    if cell.key() != "symbol" {
        return Err("Selected item is not a symbol.".into());
    }
    let exported = if cell.get("extends").is_some() {
        flatten_symbol::flatten_library_symbol(doc.cells(), cell_idx)?
    } else {
        cell.clone()
    };
    Ok(exported.to_file())
}

/// Parse clipboard text for `eeschema.SymbolLibraryControl.pasteSymbol` (`symbol_editor.cpp:1423`).
/// Accepts either a full `(kicad_symbol_lib ...)` document (preserving format-version bucket
/// guards) or one or more bare `(symbol ...)` nodes as KiCad's `CopySymbolToClipboard` writes.
pub(super) fn paste_symbols_from_clipboard(
    clip_text: &str,
    target_version: Option<u32>,
    existing_names: &BTreeSet<String>,
) -> Result<Vec<Sexpr>, String> {
    let trimmed = clip_text.trim();
    if trimmed.is_empty() {
        return Err("Clipboard does not contain a KiCad symbol.".into());
    }
    if let Ok(root) = sexpr::parse(trimmed)
        && root.key() == "kicad_symbol_lib"
    {
        return prepare_imported_symbols(trimmed, target_version, existing_names);
    }
    let dst_ver = target_version.unwrap_or(20241209);
    let src_ver = remembered_copied_symbol_version(trimmed).unwrap_or(dst_ver);
    let wrapped = format!("(kicad_symbol_lib (version {src_ver}) {trimmed})");
    let parsed = sexpr::parse(&wrapped)
        .map_err(|_| "Clipboard does not contain a KiCad symbol.".to_owned())?;
    let children = &parsed.items()[2..];
    if children.is_empty() || !children.iter().all(|c| c.key() == "symbol") {
        return Err("Clipboard does not contain a KiCad symbol.".into());
    }
    prepare_imported_symbols(&wrapped, target_version, existing_names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires KICAD_BLOOD_CLI and KiCad 11 KICAD_QA"]
    fn import_allegro_package_with_native_cli() {
        let src = PathBuf::from(std::env::var_os("KICAD_QA").unwrap())
            .join("pcbnew/plugins/allegro/footprints/0805.dra");
        let before = std::fs::read(&src).unwrap();
        let text = read_footprint_source(&src).unwrap();
        assert_eq!(validate_imported_footprint(&text).unwrap(), "0805");
        assert_eq!(std::fs::read(src).unwrap(), before);
        assert_eq!(text.matches("(pad ").count(), 2);
    }

    #[test]
    fn export_symbol_preserves_source_version_and_refuses_cross_bucket_merge() {
        let base = sexpr::parse(
            r#"(symbol "Base"
                (property "Reference" "U" (at 0 0 0))
                (property "Value" "Base" (at 0 0 0) (effects (font (size 1.27 1.27) bold)))
                (symbol "Base_1_1"
                    (pin input line (at -2.54 0 0) (length 2.54) (name "A") (number "1"))
                )
            )"#,
        )
        .unwrap();
        let derived = sexpr::parse(
            r#"(symbol "Derived"
                (extends "Base")
                (property "Reference" "U" (at 0 0 0))
                (property "Value" "DerivedVal" (at 0 0 0))
            )"#,
        )
        .unwrap();

        // Standalone export carries source version 20251024 verbatim.
        let standalone =
            export_symbol_to_library_text(&[base.clone(), derived.clone()], 1, Some(20251024), None)
                .unwrap();
        let parsed = sexpr::parse(&standalone).unwrap();
        assert_eq!(parsed.get("version").unwrap().arg(0), "20251024");
        assert!(parsed.all("symbol").next().unwrap().get("extends").is_none());

        // Merging 20251024 into a 20261130 library is refused across format buckets.
        let modern = r#"(kicad_symbol_lib (version 20261130) (generator "kicad")
            (symbol "KeepMe" (property "Reference" "R" (at 0 0 0)))
        )"#;
        assert!(
            export_symbol_to_library_text(&[base.clone(), derived.clone()], 1, Some(20251024), Some(modern))
                .is_err()
        );

        // Same-bucket merge succeeds and preserves unrelated symbols.
        let same_bucket = r#"(kicad_symbol_lib (version 20251024) (generator "kicad")
            (symbol "KeepMe" (property "Reference" "R" (at 0 0 0)))
            (symbol "Derived" (property "Reference" "OLD" (at 0 0 0)))
        )"#;
        let merged =
            export_symbol_to_library_text(&[base, derived], 1, Some(20251024), Some(same_bucket))
                .unwrap();
        let parsed = sexpr::parse(&merged).unwrap();
        let names: Vec<String> = parsed.all("symbol").map(|s| s.arg(0)).collect();
        assert_eq!(names, vec!["KeepMe", "Derived"]);
    }

    #[test]
    fn import_symbols_reserves_incoming_names_and_refuses_cross_bucket() {
        let src = r#"(kicad_symbol_lib (version 20261130)
            (symbol "X" (symbol "X_1_1" (pin input line (at 0 0 0) (length 2.54) (name "A") (number "1"))))
            (symbol "X_1" (symbol "X_1_1_1" (pin input line (at 0 0 0) (length 2.54) (name "B") (number "1"))))
            (symbol "Derived" (extends "X_1"))
        )"#;
        let existing: BTreeSet<String> = ["X"].into_iter().map(str::to_owned).collect();

        // Cross-bucket import (20261130 -> 20241209) is refused.
        assert!(prepare_imported_symbols(src, Some(20241209), &existing).is_err());

        // Same-bucket import reserves X_1 so colliding X becomes X_2, leaving X_1 and Derived intact.
        let imported = prepare_imported_symbols(src, Some(20261130), &existing).unwrap();
        let names: Vec<String> = imported.iter().map(|s| s.arg(0)).collect();
        assert_eq!(names, vec!["X_2", "X_1", "Derived"]);
        assert_eq!(imported[0].all("symbol").next().unwrap().arg(0), "X_2_1_1");
        assert_eq!(imported[2].get("extends").unwrap().arg(0), "X_1");
    }

    #[test]
    fn footprint_wrapper_export_and_import_preserve_version_and_reject_invalid() {
        let fp = sexpr::parse(r#"(footprint "R_0603" (layer "F.Cu"))"#).unwrap();
        let wrapped = export_footprint_text(&fp, Some(20261031)).unwrap();
        let parsed = sexpr::parse(&wrapped).unwrap();
        assert_eq!(parsed.key(), "kicad_footprint_lib");
        assert_eq!(parsed.get("version").unwrap().arg(0), "20261031");
        assert_eq!(validate_imported_footprint(&wrapped).unwrap(), "R_0603");
        assert!(validate_imported_footprint("(kicad_symbol_lib (version 1))").is_err());
    }

    #[test]
    fn refuses_same_bucket_downgrade_and_normalizes_dotted_filenames() {
        let newer = r#"(kicad_symbol_lib (version 20260629)
            (symbol "Part" (property "Reference" "U" (at 0 0 0)))
        )"#;
        // Same bucket (both in 20250318..20260826), but 20260629 > 20251024 must be refused.
        assert!(prepare_imported_symbols(newer, Some(20251024), &BTreeSet::new()).is_err());
        // Older into newer within the same bucket is allowed.
        assert!(prepare_imported_symbols(newer, Some(20260629), &BTreeSet::new()).is_ok());

        let (p, appended) = ensure_extension(PathBuf::from("LM1117-3.3"), "kicad_sym");
        assert!(appended);
        assert_eq!(p, PathBuf::from("LM1117-3.3.kicad_sym"));
        let (p2, appended2) = ensure_extension(PathBuf::from("LM1117-3.3.kicad_sym"), "kicad_sym");
        assert!(!appended2);
        assert_eq!(p2, PathBuf::from("LM1117-3.3.kicad_sym"));
    }

    #[test]
    fn paste_symbols_handles_wrapped_bare_multi_and_invalid() {
        let existing: BTreeSet<String> = ["R"].into_iter().map(str::to_owned).collect();

        // Wrapped library with matching version succeeds and suffixes colliding R -> R_1.
        let wrapped = r#"(kicad_symbol_lib (version 20241209)
            (symbol "R" (property "Reference" "R" (at 0 0 0)))
        )"#;
        let out = paste_symbols_from_clipboard(wrapped, Some(20241209), &existing).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].arg(0), "R_1");

        // Bare multi-symbol clipboard (KiCad 17.4 CopySymbolToClipboard format) succeeds.
        let bare = r#"(symbol "R" (property "Reference" "R" (at 0 0 0)))
                      (symbol "C" (property "Reference" "C" (at 0 0 0)))"#;
        let out_bare = paste_symbols_from_clipboard(bare, Some(20241209), &existing).unwrap();
        let names: Vec<String> = out_bare.iter().map(|s| s.arg(0)).collect();
        assert_eq!(names, vec!["R_1", "C"]);

        // Version-bucket mismatch on wrapped clipboard is refused.
        let newer = r#"(kicad_symbol_lib (version 20261130) (symbol "U" (property "Reference" "U")))"#;
        assert!(paste_symbols_from_clipboard(newer, Some(20241209), &existing).is_err());

        // In-app bare symbol copied from 20261130 is refused when pasted into 20241209.
        let newer_bare = r#"(symbol "U" (property "Reference" "U") (property "Vendor" "~"))"#;
        remember_copied_symbol_version(newer_bare, Some(20261130));
        assert!(paste_symbols_from_clipboard(newer_bare, Some(20241209), &existing).is_err());
        assert!(paste_symbols_from_clipboard(newer_bare, Some(20261130), &existing).is_ok());

        // Non-symbol / empty clipboard is refused.
        assert!(paste_symbols_from_clipboard("", Some(20241209), &existing).is_err());
        assert!(paste_symbols_from_clipboard("(footprint \"R_0603\")", Some(20241209), &existing).is_err());
    }
}
