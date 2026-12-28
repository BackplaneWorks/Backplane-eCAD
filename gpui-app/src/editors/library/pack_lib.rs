//! KiCad's Save Library As Packed / Unpacked
//! (`eeschema.SymbolLibraryControl.saveLibraryAsPacked`, `saveLibraryAsUnpacked`,
//! `symbol_editor.cpp:1667-1745`, `sch_io_kicad_sexpr_lib_cache.cpp:65-78,255-355`,
//! `common/string_utils.cpp:341-362`).
use super::part_io::{is_same_file_path, symbol_format_bucket};
use crate::editors::sexpr::{self, Sexpr, atom, list, quote};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Collected symbol library contents ready for packing or unpacking.
#[derive(Clone, Debug)]
pub(super) struct CollectedLibrary {
    pub version: u32,
    pub extra_headers: Vec<Sexpr>,
    pub symbols: Vec<Sexpr>,
}

/// Metadata about another open `LibraryEditor` tab or pane, used to guard against packing stale
/// disk copies of dirty/renamed siblings or overwriting open libraries.
#[derive(Clone, Debug)]
pub struct OpenLibInfo {
    pub origin_path: PathBuf,
    pub path: PathBuf,
    pub dirty: bool,
}

/// True when `path` is a `.kicad_sym` file inside an unpacked `.kicad_symdir` directory.
pub(super) fn is_unpacked_symdir_file(path: &Path) -> bool {
    path.parent()
        .and_then(|d| d.extension())
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("kicad_symdir"))
}

fn parse_version_in_cells(cells: &[Sexpr]) -> Option<u32> {
    cells
        .iter()
        .find(|c| c.key() == "version")
        .and_then(|v| v.arg(0).parse::<u32>().ok())
}

fn collect_top_level_headers(cells: &[Sexpr], out: &mut Vec<Sexpr>, source_label: &str) -> Result<(), String> {
    for c in cells {
        match c.key() {
            "" | "kicad_symbol_lib" | "version" | "generator" | "generator_version" | "symbol" => {}
            "embedded_fonts" => {
                if !out.iter().any(|h| h.key() == "embedded_fonts") {
                    out.push(c.clone());
                }
            }
            other => {
                return Err(format!(
                    "Refusing to pack/unpack {source_label}: unsupported top-level entry '({other} ...)' would be lost."
                ));
            }
        }
    }
    Ok(())
}

/// Refuse packing/unpacking if any sibling file in the same `.kicad_symdir` has unsaved edits or
/// a pending rename in another open tab or pane.
pub(super) fn check_no_dirty_open_siblings(
    open_origin: &Path,
    others: &[OpenLibInfo],
) -> Result<(), String> {
    if !is_unpacked_symdir_file(open_origin) {
        return Ok(());
    }
    let Some(dir) = open_origin.parent() else {
        return Ok(());
    };
    for other in others {
        let in_same_dir = other
            .origin_path
            .parent()
            .is_some_and(|d| is_same_file_path(d, dir));
        if in_same_dir && (other.dirty || other.origin_path != other.path) {
            let name = other
                .origin_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("sibling");
            return Err(format!(
                "Cannot save library: sibling '{name}' has unsaved edits or a pending rename in another tab or pane. Save or close it first."
            ));
        }
    }
    Ok(())
}

/// Collect all symbols from the open `LibDoc` plus (when inside a `.kicad_symdir`) every sibling
/// `.kicad_sym` file in that directory.
///
/// Refuses unparseable sibling files, unknown top-level entries that would be dropped,
/// cross-bucket format version mixes (`20250318`/`20260826`), case-insensitive duplicate symbol
/// names, and inheritance cycles. Takes the maximum format `version` within the bucket.
pub(super) fn collect_library_symbols(
    open_cells: &[Sexpr],
    open_origin: &Path,
) -> Result<CollectedLibrary, String> {
    let mut max_ver = parse_version_in_cells(open_cells).unwrap_or(20241209);
    let base_bucket = symbol_format_bucket(max_ver);
    let mut extra_headers: Vec<Sexpr> = Vec::new();
    collect_top_level_headers(
        open_cells,
        &mut extra_headers,
        &open_origin.display().to_string(),
    )?;

    let mut syms: Vec<Sexpr> = open_cells
        .iter()
        .filter(|c| c.key() == "symbol")
        .cloned()
        .collect();

    if is_unpacked_symdir_file(open_origin)
        && let Some(dir) = open_origin.parent()
    {
        let mut sibling_paths: Vec<PathBuf> = Vec::new();
        for entry in std::fs::read_dir(dir)
            .map_err(|e| format!("Cannot read {}: {e}", dir.display()))?
        {
            let entry = entry
                .map_err(|e| format!("Cannot read entry in {}: {e}", dir.display()))?;
            let p = entry.path();
            if p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("kicad_sym"))
            {
                sibling_paths.push(p);
            }
        }
        sibling_paths.sort();

        let cur_canon = std::fs::canonicalize(open_origin).ok();
        for p in sibling_paths {
            if p == open_origin
                || (cur_canon.is_some() && std::fs::canonicalize(&p).ok() == cur_canon)
            {
                continue;
            }
            let text = std::fs::read_to_string(&p)
                .map_err(|e| format!("Cannot read sibling library {}: {e}", p.display()))?;
            let tree = sexpr::parse(&text)
                .map_err(|e| format!("Cannot parse sibling library {}: {e}", p.display()))?;
            if tree.key() != "kicad_symbol_lib" {
                return Err(format!(
                    "Sibling file {} is not a (kicad_symbol_lib ...) library.",
                    p.display()
                ));
            }
            collect_top_level_headers(
                &tree.items()[1..],
                &mut extra_headers,
                &p.display().to_string(),
            )?;
            let sib_ver = parse_version_in_cells(tree.items()).unwrap_or(20241209);
            if symbol_format_bucket(sib_ver) != base_bucket {
                return Err(format!(
                    "Cannot combine symbols across incompatible format versions ({max_ver} vs {sib_ver} in {}).",
                    p.display()
                ));
            }
            if sib_ver > max_ver {
                max_ver = sib_ver;
            }
            for sym in tree.all("symbol") {
                syms.push(sym.clone());
            }
        }
    }

    if syms.is_empty() {
        return Err("There are no symbols to save.".into());
    }

    // Refuse exact duplicate symbol names across the collected library (leaving case-folded
    // filename grouping to `plan_unpacked_files` per filesystem case sensitivity).
    let mut by_name: HashMap<String, usize> = HashMap::with_capacity(syms.len());
    for (idx, sym) in syms.iter().enumerate() {
        let name = sym.arg(0);
        if by_name.insert(name.clone(), idx).is_some() {
            return Err(format!("Duplicate symbol name '{name}' in library."));
        }
    }

    // Compute inheritance depth for every symbol with an unbounded visited-set walk
    // (`sch_io_kicad_sexpr_lib_cache.cpp:277-288`), refusing cycles and unresolved parents.
    let mut depths: Vec<(usize, usize)> = Vec::with_capacity(syms.len());
    for (idx, sym) in syms.iter().enumerate() {
        let mut depth = 0usize;
        let mut visited: HashSet<String> = HashSet::new();
        visited.insert(sym.arg(0));
        let mut cur = sym;
        loop {
            let Some(ext) = cur.get("extends") else {
                break;
            };
            let parent_name = ext.arg(0);
            if parent_name.is_empty() {
                return Err(format!(
                    "Symbol '{}' has an empty (extends \"\") parent.",
                    cur.arg(0)
                ));
            }
            if !visited.insert(parent_name.clone()) {
                return Err(format!(
                    "Circular symbol inheritance detected at '{parent_name}'."
                ));
            }
            let Some(&p_idx) = by_name.get(&parent_name) else {
                return Err(format!(
                    "Symbol '{}' extends missing parent '{parent_name}'.",
                    cur.arg(0)
                ));
            };
            depth += 1;
            cur = &syms[p_idx];
        }
        depths.push((depth, idx));
    }

    depths.sort_by(|&(da, ia), &(db, ib)| {
        da.cmp(&db).then_with(|| syms[ia].arg(0).cmp(&syms[ib].arg(0)))
    });
    let ordered: Vec<Sexpr> = depths.into_iter().map(|(_, i)| syms[i].clone()).collect();
    Ok(CollectedLibrary {
        version: max_ver,
        extra_headers,
        symbols: ordered,
    })
}

/// Format a packed `(kicad_symbol_lib ...)` document from `version`, `extra_headers`, and
/// `ordered_symbols`.
pub(super) fn build_packed_library_text(
    version: u32,
    extra_headers: &[Sexpr],
    ordered_symbols: &[Sexpr],
) -> String {
    let header = [
        list("version", [atom(&version.to_string())]),
        list("generator", [quote("kicad_blood")]),
        list("generator_version", [quote("10.0")]),
    ];
    list(
        "kicad_symbol_lib",
        header
            .into_iter()
            .chain(extra_headers.iter().cloned())
            .chain(ordered_symbols.iter().cloned()),
    )
    .to_file()
}

/// Escape a symbol name into a `.kicad_sym` filename matching KiCad's
/// `EscapeString(name, CTX_FILENAME)` (`common/string_utils.cpp:341-362`), plus Windows
/// reserved-character / device-name guards while preserving the real symbol name inside the file.
pub(super) fn escape_symbol_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '/' => out.push_str("{slash}"),
            '\\' => out.push_str("{backslash}"),
            '"' => out.push_str("{dblquote}"),
            '<' => out.push_str("{lt}"),
            '>' => out.push_str("{gt}"),
            '|' => out.push_str("{bar}"),
            ':' => out.push_str("{colon}"),
            '\t' => out.push_str("{tab}"),
            '\n' | '\r' => out.push_str("{return}"),
            '*' | '?' => out.push('_'),
            c if c.is_control() => out.push('_'),
            c => out.push(c),
        }
    }
    let trimmed = out.trim().trim_matches('.');
    let mut stem = if trimmed.is_empty() {
        "symbol".to_string()
    } else {
        trimmed.to_string()
    };
    let upper = stem.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        stem.push('_');
    }
    format!("{stem}.kicad_sym")
}

/// Probe whether `dir` is on a case-sensitive filesystem (`sch_io_kicad_sexpr_lib_cache.cpp:65-78`).
pub(super) fn is_folder_case_sensitive(dir: &Path) -> bool {
    let probe_upper = dir.join(format!(".kb_case_probe_{}_A", std::process::id()));
    let probe_lower = dir.join(format!(".kb_case_probe_{}_a", std::process::id()));
    if std::fs::write(&probe_upper, b"").is_err() {
        return cfg!(target_os = "linux");
    }
    let sensitive = !probe_lower.exists();
    let _ = std::fs::remove_file(&probe_upper);
    sensitive
}

/// Plan the `(filename, content)` pairs for an unpacked `.kicad_symdir` directory.
/// Symbols whose escaped filenames collide (under `case_sensitive`) are grouped into one
/// inheritance-depth-ordered file (`sch_io_kicad_sexpr_lib_cache.cpp:318-358`), preserving
/// every original symbol name inside.
pub(super) fn plan_unpacked_files(
    version: u32,
    extra_headers: &[Sexpr],
    ordered_symbols: &[Sexpr],
    case_sensitive: bool,
) -> Vec<(String, String)> {
    let mut groups: BTreeMap<String, (String, Vec<Sexpr>)> = BTreeMap::new();
    for sym in ordered_symbols {
        let filename = escape_symbol_filename(&sym.arg(0));
        let key = if case_sensitive {
            filename.clone()
        } else {
            filename.to_lowercase()
        };
        groups
            .entry(key)
            .or_insert_with(|| (filename, Vec::new()))
            .1
            .push(sym.clone());
    }
    groups
        .into_values()
        .map(|(filename, syms)| {
            (
                filename,
                build_packed_library_text(version, extra_headers, &syms),
            )
        })
        .collect()
}

/// Verify that reparsed symbol count and every `(extends ...)` target match `expected_symbols`.
fn verify_written_symbols(
    written_symbols: &[Sexpr],
    expected_symbols: &[Sexpr],
) -> Result<(), String> {
    if written_symbols.len() != expected_symbols.len() {
        return Err(format!(
            "Verification failed: expected {} symbols, wrote {}.",
            expected_symbols.len(),
            written_symbols.len()
        ));
    }
    let expected_map: HashMap<String, Option<String>> = expected_symbols
        .iter()
        .map(|s| (s.arg(0), s.get("extends").map(|e| e.arg(0))))
        .collect();
    let written_map: HashMap<String, Option<String>> = written_symbols
        .iter()
        .map(|s| (s.arg(0), s.get("extends").map(|e| e.arg(0))))
        .collect();
    if expected_map != written_map {
        return Err("Verification failed: written symbol names or (extends ...) links do not match source.".into());
    }
    Ok(())
}

/// Write a packed `.kicad_sym` file atomically, preserving Unix permissions (or using `0o644`
/// for new files rather than `0o600`), calling `sync_all()`, and verifying symbol count +
/// `(extends ...)` targets before reporting success.
pub(super) fn write_packed_library_atomic(
    dest: &Path,
    text: &str,
    expected_symbols: &[Sexpr],
    no_clobber: bool,
) -> Result<(), String> {
    use std::io::Write;
    if !no_clobber {
        super::fp_crud::check_writable(dest)?;
    }
    let dir = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    #[cfg(unix)]
    let perms = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(dest)
            .ok()
            .map(|m| m.permissions())
            .unwrap_or_else(|| std::fs::Permissions::from_mode(0o644))
    };

    let mut file = tempfile::NamedTempFile::new_in(dir)
        .map_err(|e| format!("Cannot create temp file in {}: {e}", dir.display()))?;
    file.write_all(text.as_bytes())
        .map_err(|e| format!("Cannot write {}: {e}", dest.display()))?;
    #[cfg(unix)]
    {
        let _ = file.as_file().set_permissions(perms);
    }
    file.as_file()
        .sync_all()
        .map_err(|e| format!("Cannot sync {}: {e}", dest.display()))?;
    if no_clobber {
        file.persist_noclobber(dest)
            .map_err(|e| format!("Cannot create {}: {}", dest.display(), e.error))?;
    } else {
        file.persist(dest)
            .map_err(|e| format!("Cannot save {}: {}", dest.display(), e.error))?;
    }

    let check_text = std::fs::read_to_string(dest)
        .map_err(|e| format!("Cannot verify {}: {e}", dest.display()))?;
    let check_tree = sexpr::parse(&check_text)
        .map_err(|e| format!("Verification parse failed for {}: {e}", dest.display()))?;
    let written: Vec<Sexpr> = check_tree.all("symbol").cloned().collect();
    verify_written_symbols(&written, expected_symbols)?;
    Ok(())
}

/// Write an unpacked `.kicad_symdir` directory atomically via a sibling staging `TempDir` +
/// post-write verification + `fs::rename`, cleaning up automatically on any error so no
/// half-written `.kicad_symdir` is ever left behind.
pub(super) fn write_unpacked_library_dir(
    dest_dir: &Path,
    lib: &CollectedLibrary,
) -> Result<usize, String> {
    if dest_dir.is_file() {
        return Err(format!(
            "Cannot create unpacked library: '{}' already exists as a file.",
            dest_dir.display()
        ));
    }
    let remove_empty_dest = if dest_dir.is_dir() {
        let mut entries = std::fs::read_dir(dest_dir)
            .map_err(|e| format!("Cannot read {}: {e}", dest_dir.display()))?;
        if entries.next().is_some() {
            return Err(format!(
                "Cannot overwrite non-empty directory '{}'. Choose a new .kicad_symdir path.",
                dest_dir.display()
            ));
        }
        true
    } else {
        false
    };

    let parent = dest_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;

    let stage = tempfile::Builder::new()
        .prefix(".kb_unpack_stage_")
        .tempdir_in(parent)
        .map_err(|e| format!("Cannot create staging directory in {}: {e}", parent.display()))?;

    let case_sensitive = is_folder_case_sensitive(stage.path());
    let files = plan_unpacked_files(lib.version, &lib.extra_headers, &lib.symbols, case_sensitive);

    {
        use std::io::Write;
        for (filename, content) in &files {
            let dest = stage.path().join(filename);
            // No per-file `sync_all()` here: the staging directory is brand new and published
            // atomically via `fs::rename`, avoiding 1000+ fsyncs on large libraries while
            // `create_new(true)` guarantees filesystem-level equivalences (e.g. macOS NFD/NFC)
            // cannot silently truncate an earlier staged file.
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&dest)
                .map_err(|e| format!("Cannot create {}: {e}", dest.display()))?;
            f.write_all(content.as_bytes())
                .map_err(|e| format!("Cannot write {}: {e}", dest.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = f.set_permissions(std::fs::Permissions::from_mode(0o644));
            }
        }
    }

    // Re-read the staged directory after all writes so verification reflects what is actually on
    // disk before atomic rename.
    let mut written_syms: Vec<Sexpr> = Vec::with_capacity(lib.symbols.len());
    for entry in std::fs::read_dir(stage.path())
        .map_err(|e| format!("Cannot verify staging dir: {e}"))?
    {
        let entry = entry.map_err(|e| format!("Cannot verify staging entry: {e}"))?;
        let p = entry.path();
        if !p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("kicad_sym"))
        {
            continue;
        }
        let check_text = std::fs::read_to_string(&p)
            .map_err(|e| format!("Cannot verify {}: {e}", p.display()))?;
        let parsed = sexpr::parse(&check_text)
            .map_err(|e| format!("Verification parse failed for {}: {e}", p.display()))?;
        written_syms.extend(parsed.all("symbol").cloned());
    }
    verify_written_symbols(&written_syms, &lib.symbols)?;

    if remove_empty_dest {
        std::fs::remove_dir(dest_dir)
            .map_err(|e| format!("Cannot replace empty {}: {e}", dest_dir.display()))?;
    }
    let stage_path = stage.keep();
    if let Err(e) = std::fs::rename(&stage_path, dest_dir) {
        let _ = std::fs::remove_dir_all(&stage_path);
        return Err(format!("Cannot publish {}: {e}", dest_dir.display()));
    }
    Ok(files.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells_of(text: &str) -> Vec<Sexpr> {
        match sexpr::parse(text).unwrap() {
            Sexpr::List(v) => v,
            other => vec![other],
        }
    }

    #[test]
    fn packs_symdir_siblings_in_unbounded_depth_order_and_takes_max_version() {
        let dir = std::env::temp_dir().join(format!(
            "kb_pack_symdir_{}.kicad_symdir",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 11-symbol chain S0 <- S1 <- ... <- S10 across separate files; S0 has newer version
        // within the same bucket (20251024 vs 20250401 on S10).
        std::fs::write(
            dir.join("S0.kicad_sym"),
            r#"(kicad_symbol_lib (version 20251024) (embedded_fonts no) (symbol "S0" (property "Value" "S0")))"#,
        )
        .unwrap();
        for i in 1..=10 {
            let ver = if i == 10 { 20250401 } else { 20250601 };
            std::fs::write(
                dir.join(format!("S{i}.kicad_sym")),
                format!(
                    r#"(kicad_symbol_lib (version {ver}) (symbol "S{i}" (extends "S{}") (property "Value" "S{i}")))"#,
                    i - 1
                ),
            )
            .unwrap();
        }
        let open_path = dir.join("S10.kicad_sym");
        let open_cells = cells_of(&std::fs::read_to_string(&open_path).unwrap());
        let collected = collect_library_symbols(&open_cells, &open_path).unwrap();
        assert_eq!(collected.version, 20251024);
        assert_eq!(collected.extra_headers.len(), 1);
        let names: Vec<String> = collected.symbols.iter().map(|s| s.arg(0)).collect();
        let expected: Vec<String> = (0..=10).map(|i| format!("S{i}")).collect();
        assert_eq!(names, expected);

        let packed_text = build_packed_library_text(
            collected.version,
            &collected.extra_headers,
            &collected.symbols,
        );
        let reparsed = sexpr::parse(&packed_text).unwrap();
        assert_eq!(reparsed.all("symbol").count(), 11);
        assert_eq!(reparsed.get("version").unwrap().arg(0), "20251024");
        assert!(reparsed.get("embedded_fonts").is_some());

        // Dirty sibling in another tab/pane must be refused.
        let dirty_err = check_no_dirty_open_siblings(
            &open_path,
            &[OpenLibInfo {
                origin_path: dir.join("S0.kicad_sym"),
                path: dir.join("S0.kicad_sym"),
                dirty: true,
            }],
        )
        .unwrap_err();
        assert!(dirty_err.contains("S0.kicad_sym"), "got: {dirty_err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_cross_bucket_siblings_cycles_and_unknown_top_level_nodes() {
        let dir = std::env::temp_dir().join(format!(
            "kb_pack_err_{}.kicad_symdir",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let p1 = dir.join("A.kicad_sym");
        let p2 = dir.join("B.kicad_sym");
        std::fs::write(
            &p1,
            r#"(kicad_symbol_lib (version 20241209) (symbol "A" (property "Value" "A")))"#,
        )
        .unwrap();
        std::fs::write(
            &p2,
            r#"(kicad_symbol_lib (version 20251024) (symbol "B" (property "Value" "B")))"#,
        )
        .unwrap();
        let cells = cells_of(&std::fs::read_to_string(&p1).unwrap());
        let err = collect_library_symbols(&cells, &p1).unwrap_err();
        assert!(err.contains("incompatible format versions"), "got: {err}");
        let _ = std::fs::remove_dir_all(&dir);

        // Cycle refusal.
        let cyc = cells_of(
            r#"(kicad_symbol_lib (version 20251024)
                (symbol "A" (extends "B"))
                (symbol "B" (extends "A"))
            )"#,
        );
        let err = collect_library_symbols(&cyc, Path::new("cyc.kicad_sym")).unwrap_err();
        assert!(err.contains("Circular symbol inheritance"), "got: {err}");

        // Unknown top-level entry refused rather than silently dropped.
        let unk = cells_of(
            r#"(kicad_symbol_lib (version 20251024) (custom_block 123) (symbol "A"))"#,
        );
        let err = collect_library_symbols(&unk, Path::new("unk.kicad_sym")).unwrap_err();
        assert!(err.contains("custom_block"), "got: {err}");

        // Missing or case-mismatched parent refused before writing.
        let missing = cells_of(
            r#"(kicad_symbol_lib (version 20251024)
                (symbol "Base" (property "Value" "Base"))
                (symbol "Leaf" (extends "BASE"))
            )"#,
        );
        let err = collect_library_symbols(&missing, Path::new("m.kicad_sym")).unwrap_err();
        assert!(err.contains("missing parent 'BASE'"), "got: {err}");

        // Empty (extends "") refused before writing.
        let empty_ext = cells_of(
            r#"(kicad_symbol_lib (version 20251024)
                (symbol "Leaf" (extends ""))
            )"#,
        );
        let err = collect_library_symbols(&empty_ext, Path::new("e.kicad_sym")).unwrap_err();
        assert!(err.contains("empty (extends"), "got: {err}");
    }

    #[test]
    fn unpack_pack_round_trip_and_kicad_filename_escaping_and_case_sensitivity() {
        // 1. A/B and A{slash}B both escape to A{slash}B.kicad_sym and group into one file on Linux too,
        //    preserving both real symbol names inside; CON -> CON_.kicad_sym.
        let cells = cells_of(
            r#"(kicad_symbol_lib (version 20251024) (embedded_fonts no)
                (symbol "A/B" (property "Value" "A/B"))
                (symbol "A{slash}B" (extends "A/B") (property "Value" "A{slash}B"))
                (symbol "CON" (property "Value" "CON"))
            )"#,
        );
        let collected = collect_library_symbols(&cells, Path::new("src.kicad_sym")).unwrap();
        let files = plan_unpacked_files(
            collected.version,
            &collected.extra_headers,
            &collected.symbols,
            true,
        );
        assert_eq!(files.len(), 2);
        let ab = files.iter().find(|(n, _)| n == "A{slash}B.kicad_sym").unwrap();
        let ab_tree = sexpr::parse(&ab.1).unwrap();
        let ab_names: Vec<String> = ab_tree.all("symbol").map(|s| s.arg(0)).collect();
        assert_eq!(ab_names, vec!["A/B", "A{slash}B"]);
        assert!(files.iter().any(|(n, _)| n == "CON_.kicad_sym"));

        // 2. Case sensitivity: A and a pass collection and separate when case_sensitive=true,
        //    grouped when case_sensitive=false.
        let pair_cells = cells_of(
            r#"(kicad_symbol_lib (version 20251024)
                (symbol "A" (property "Value" "A"))
                (symbol "a" (property "Value" "a"))
            )"#,
        );
        let pair_col = collect_library_symbols(&pair_cells, Path::new("pair.kicad_sym")).unwrap();
        assert_eq!(
            plan_unpacked_files(pair_col.version, &[], &pair_col.symbols, true).len(),
            2
        );
        assert_eq!(
            plan_unpacked_files(pair_col.version, &[], &pair_col.symbols, false).len(),
            1
        );

        // 3. Round-trip pack(unpack(lib)) preserves all symbols, extends, and embedded_fonts.
        let out_dir = std::env::temp_dir().join(format!(
            "kb_unpack_rt_{}.kicad_symdir",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&out_dir);
        let count = write_unpacked_library_dir(&out_dir, &collected).unwrap();
        assert_eq!(count, 2);

        // Second call into now non-empty dir must refuse.
        let err = write_unpacked_library_dir(&out_dir, &collected).unwrap_err();
        assert!(err.contains("non-empty directory"), "got: {err}");

        // Pack back from out_dir/CON_.kicad_sym and verify identical symbol set + extends.
        let con_path = out_dir.join("CON_.kicad_sym");
        let con_cells = cells_of(&std::fs::read_to_string(&con_path).unwrap());
        let repacked = collect_library_symbols(&con_cells, &con_path).unwrap();
        verify_written_symbols(&repacked.symbols, &collected.symbols).unwrap();
        assert_eq!(repacked.version, 20251024);
        assert_eq!(repacked.extra_headers.len(), 1);

        let _ = std::fs::remove_dir_all(&out_dir);
    }
}
