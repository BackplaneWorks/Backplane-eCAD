//! KiCad Show Footprint Users (`pcbnew.ModuleEditor.showFootprintUsers`,
//! `footprint_editor_control.cpp:1136-1147`, `eeschema.cpp:178-335`,
//! `dialog_footprint_users.cpp:230-275`).
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use crate::engine::resolution::{Kind as LineKind, Page, Part};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FootprintUserMatch {
    pub library: String,
    pub symbol: String,
    pub pin_count: usize,
    pub is_derived: bool,
    pub matched_filter: Option<String>,
    pub matches_footprint_field: bool,
    pub matched_pin_maps: Vec<String>,
}

/// Anchored case-insensitive wildcard match (`*` = 0+ chars, `?` = 1 char), matching KiCad's
/// `EDA_PATTERN_MATCH_WILDCARD_ANCHORED`.
pub(super) fn wildcard_match_ci(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Split an optional `Lib:Item` reference into `(lib_nickname, item_name)`.
fn split_lib_id(raw: &str) -> (&str, &str) {
    match raw.split_once(':') {
        Some((lib, item)) => (lib, item),
        None => ("", raw),
    }
}

/// Mirror `eeschema.cpp:178-198` (`footprintReferenceMatches`):
/// item names must match case-insensitively; if both sides have a library nickname, they must
/// also match case-insensitively; an unqualified reference matches any library nickname.
pub(super) fn footprint_reference_matches(reference: &str, fp_lib: &str, fp_name: &str) -> bool {
    let reference = reference.trim();
    if reference.is_empty() || fp_name.is_empty() {
        return false;
    }
    let (ref_lib, ref_name) = split_lib_id(reference);
    if ref_name.is_empty() || ref_name.to_lowercase() != fp_name.to_lowercase() {
        return false;
    }
    if !ref_lib.is_empty()
        && !fp_lib.is_empty()
        && ref_lib.to_lowercase() != fp_lib.to_lowercase()
    {
        return false;
    }
    true
}

/// Mirror `FootprintFilterMatchesName` (`eeschema.cpp:218`):
/// if `filter` contains `:`, match `lib_pat:name_pat` against `(fp_lib, fp_name)`;
/// otherwise match `filter` against `fp_name`.
pub(super) fn footprint_filter_matches_name(filter: &str, fp_lib: &str, fp_name: &str) -> bool {
    if filter.is_empty() || fp_name.is_empty() {
        return false;
    }
    if let Some((pat_lib, pat_name)) = filter.split_once(':') {
        wildcard_match_ci(pat_lib, fp_lib) && wildcard_match_ci(pat_name, fp_name)
    } else {
        wildcard_match_ci(filter, fp_name)
    }
}

fn prop_name_and_value(p: &Sexpr) -> Option<(String, String)> {
    if p.key() != "property" {
        return None;
    }
    if matches!(p.items().get(1), Some(Sexpr::Atom(tok)) if tok == "private") {
        Some((p.arg(1), p.arg(2)))
    } else {
        Some((p.arg(0), p.arg(1)))
    }
}

fn own_property(sym: &Sexpr, key: &str) -> Option<String> {
    sym.items()
        .iter()
        .skip(2)
        .filter_map(prop_name_and_value)
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

fn defines_own_pin_map_bundle(sym: &Sexpr) -> bool {
    sym.get("pin_maps")
        .is_some_and(|n| n.all("pin_map").next().is_some())
        || sym
            .get("associated_footprints")
            .is_some_and(|n| n.all("footprint").next().is_some())
}

fn sub_style(sub: &Sexpr) -> Option<u32> {
    let name = sub.arg(0);
    let mut parts = name.rsplitn(3, '_');
    let style: u32 = parts.next()?.parse().ok()?;
    let _unit: u32 = parts.next()?.parse().ok()?;
    Some(style)
}

fn stacked_pin_count(raw: &str) -> usize {
    let Some(inner) = raw.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return 1;
    };
    if inner.is_empty() {
        return 1;
    }
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            cur.push('\\');
            if let Some(next) = chars.next() {
                cur.push(next);
            }
        } else if c == ',' {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    parts.push(cur);

    let mut total = 0usize;
    for part in parts {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        // Check for unescaped `-` range like `1-3` or `µ1-µ3`.
        let mut dash = None;
        let mut escaped = false;
        for (idx, ch) in p.char_indices() {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '-' {
                if dash.is_some() {
                    return 1;
                }
                dash = Some(idx);
            }
        }
        if let Some(pos) = dash {
            let lhs = p[..pos].trim();
            let rhs = p[pos + 1..].trim();
            fn split_prefix(s: &str) -> Option<(&str, i64)> {
                let prefix = s.trim_end_matches(|c: char| c.is_ascii_digit());
                let digits = &s[prefix.len()..];
                if digits.is_empty() {
                    return None;
                }
                let n: i64 = digits.parse().ok()?;
                Some((prefix, n))
            }
            let Some((pl, nl)) = split_prefix(lhs) else {
                return 1;
            };
            let Some((pr, nr)) = split_prefix(rhs) else {
                return 1;
            };
            if pl != pr || nr < nl {
                return 1;
            }
            total += (nr - nl + 1) as usize;
        } else {
            total += 1;
        }
    }
    total.max(1)
}

/// Mirror `LIB_SYMBOL::GetPinCount()` (`lib_symbol.cpp:173-179`):
/// sum stacked logical pin counts across all units in body styles 0 and 1 only.
fn symbol_pin_count(root: &Sexpr) -> usize {
    let mut total = 0usize;
    for sub in root.all("symbol") {
        if let Some(style) = sub_style(sub)
            && style > 1
        {
            continue;
        }
        for pin in sub.all("pin") {
            let num = pin.get("number").map(|n| n.arg(0)).unwrap_or_default();
            total += stacked_pin_count(&num);
        }
    }
    total
}

/// Natural case-insensitive comparison (`StrNumCmp` in `dialog_footprint_users.cpp:237-244`).
fn cmp_natural_ci(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ia = a.chars().peekable();
    let mut ib = b.chars().peekable();
    loop {
        match (ia.peek(), ib.peek()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(&ca), Some(&cb)) if ca.is_ascii_digit() && cb.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(&c) = ia.peek() {
                    if c.is_ascii_digit() {
                        na.push(c);
                        ia.next();
                    } else {
                        break;
                    }
                }
                let mut nb = String::new();
                while let Some(&c) = ib.peek() {
                    if c.is_ascii_digit() {
                        nb.push(c);
                        ib.next();
                    } else {
                        break;
                    }
                }
                let va = na.trim_start_matches('0');
                let vb = nb.trim_start_matches('0');
                let ord = va.len().cmp(&vb.len()).then_with(|| va.cmp(vb));
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
            (Some(_), Some(_)) => {
                // Fold to uppercase matching KiCad `StrNumCmp` (`common/string_utils.cpp:950-991`)
                // so letters (`'A'` = 0x41) sort before `'_'` (0x5F).
                let ca = ia.next().unwrap().to_uppercase();
                let cb = ib.next().unwrap().to_uppercase();
                let ord = ca.cmp(cb);
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

/// Find all symbols in `symbols` (belonging to library `lib_nickname`) that use `(fp_lib, fp_name)`,
/// evaluating all three independent KiCad predicates (`eeschema.cpp:208-335`) with `(extends ...)`
/// inheritance.
pub(super) fn find_footprint_users_in_symbols(
    lib_nickname: &str,
    symbols: &[Sexpr],
    fp_lib: &str,
    fp_name: &str,
) -> Vec<FootprintUserMatch> {
    let by_name: HashMap<String, &Sexpr> = symbols
        .iter()
        .filter(|s| s.key() == "symbol")
        .map(|s| (s.arg(0), s))
        .collect();

    let mut out = Vec::new();
    for sym in symbols.iter().filter(|s| s.key() == "symbol") {
        let sym_name = sym.arg(0);
        if sym_name.is_empty() {
            continue;
        }
        let is_derived = sym.get("extends").is_some();

        // Build inheritance chain [sym, parent, grandparent, ...] with cycle guard.
        let mut chain: Vec<&Sexpr> = Vec::new();
        let mut seen = HashSet::new();
        let mut cur = Some(sym);
        while let Some(node) = cur {
            let n = node.arg(0);
            if !seen.insert(n) || chain.len() >= 16 {
                break;
            }
            chain.push(node);
            cur = node
                .get("extends")
                .map(|e| e.arg(0))
                .and_then(|parent_name| by_name.get(&parent_name).copied());
        }

        // 1. Effective Footprint field (nearest non-empty in chain).
        let eff_fp = chain
            .iter()
            .find_map(|s| own_property(s, "Footprint").filter(|v| !v.trim().is_empty()))
            .unwrap_or_default();
        let matches_footprint_field = footprint_reference_matches(&eff_fp, fp_lib, fp_name);

        // 2. Effective ki_fp_filters (nearest non-empty in chain).
        let eff_filters = chain
            .iter()
            .find_map(|s| own_property(s, "ki_fp_filters").filter(|v| !v.trim().is_empty()))
            .unwrap_or_default();
        let matched_filter = eff_filters
            .split_whitespace()
            .find(|f| footprint_filter_matches_name(f, fp_lib, fp_name))
            .map(str::to_owned);

        // 3. Effective associated_footprints / pin_maps bundle (nearest level defining either).
        let mut matched_pin_maps = Vec::new();
        if let Some(bundle_owner) = chain.iter().find(|s| defines_own_pin_map_bundle(s))
            && let Some(assoc) = bundle_owner.get("associated_footprints")
        {
            for fp_node in assoc.all("footprint") {
                let fp_ref = fp_node.arg(0);
                if footprint_reference_matches(&fp_ref, fp_lib, fp_name) {
                    let map_name = fp_node
                        .get("map")
                        .map(|m| m.arg(0))
                        .unwrap_or_default();
                    matched_pin_maps.push(if map_name.is_empty() {
                        "<default>".to_owned()
                    } else {
                        map_name
                    });
                }
            }
        }

        if matched_filter.is_none() && !matches_footprint_field && matched_pin_maps.is_empty() {
            continue;
        }

        let root = chain.last().copied().unwrap_or(sym);
        out.push(FootprintUserMatch {
            library: lib_nickname.to_owned(),
            symbol: sym_name,
            pin_count: symbol_pin_count(root),
            is_derived,
            matched_filter,
            matches_footprint_field,
            matched_pin_maps,
        });
    }

    out.sort_by(|a, b| {
        cmp_natural_ci(&a.library, &b.library).then_with(|| cmp_natural_ci(&a.symbol, &b.symbol))
    });
    out
}

fn load_symbols_from_source(path: &Path) -> Vec<Sexpr> {
    let mut out = Vec::new();
    if path.is_dir() {
        let Ok(rd) = std::fs::read_dir(path) else {
            return out;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("kicad_sym"))
                && let Ok(text) = std::fs::read_to_string(&p)
                && let Ok(tree) = sexpr::parse(&text)
            {
                out.extend(tree.all("symbol").cloned());
            }
        }
    } else if let Ok(text) = std::fs::read_to_string(path)
        && let Ok(tree) = sexpr::parse(&text)
    {
        out.extend(tree.all("symbol").cloned());
    }
    out
}

fn resolve_fp_nickname_from_tables(
    fp_dir: &Path,
    tables: &[std::path::PathBuf],
    project_dir: Option<&Path>,
    stock: Option<&Path>,
) -> Option<String> {
    let target = std::fs::canonicalize(fp_dir).unwrap_or_else(|_| fp_dir.to_path_buf());
    let mut seen = std::collections::HashSet::<String>::new();
    let vars = crate::editors::lib_tables::load_kicad_common_vars();
    for table_path in tables {
        let Some(root) = std::fs::read_to_string(table_path)
            .ok()
            .and_then(|s| sexpr::parse(&s).ok())
        else {
            continue;
        };
        for lib in root.all("lib") {
            let Some(name) = lib
                .get("name")
                .map(|n| n.arg(0))
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            // Reserve the first occurrence of each nickname (project shadows global,
            // even when the earlier entry points elsewhere or is disabled),
            // matching `engine/placement.rs:677-680`.
            if !seen.insert(name.clone()) {
                continue;
            }
            if lib.flag("disabled") {
                continue;
            }
            let Some(uri) = lib.get("uri").map(|u| u.arg(0)) else {
                continue;
            };
            let Some(dir) = crate::editors::lib_tables::resolve(
                &uri,
                project_dir,
                stock,
                false,
                &|k| crate::editors::lib_tables::env_with_settings(&vars, k),
            ) else {
                continue;
            };
            let cand = std::fs::canonicalize(&dir).unwrap_or(dir);
            if cand == target {
                return Some(name);
            }
        }
    }
    None
}

fn footprint_lib_and_name(
    fp_path: &Path,
    fp_cell: &Sexpr,
    tables: &[std::path::PathBuf],
    project_dir: Option<&Path>,
    stock: Option<&Path>,
) -> (String, String) {
    let raw = fp_cell.arg(0);
    let (cell_lib, cell_name) = split_lib_id(&raw);
    // KiCad's footprint loader (`pcb_io_kicad_sexpr.cpp:261-269`) takes the footprint name
    // from the `.kicad_mod` file stem and the library from the table / `.pretty` folder,
    // using the internal `(footprint ...)` node only as a fallback.
    let path_stem = fp_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty());
    let name = path_stem
        .map(str::to_owned)
        .unwrap_or_else(|| cell_name.to_owned());
    let parent_lib = fp_path.parent().filter(|p| !p.as_os_str().is_empty()).and_then(|parent| {
        resolve_fp_nickname_from_tables(parent, tables, project_dir, stock).or_else(|| {
            if parent
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pretty"))
            {
                parent.file_stem()
            } else {
                parent.file_name()
            }
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
        })
    });
    let lib = parent_lib.unwrap_or_else(|| cell_lib.to_owned());
    (lib, name)
}

fn footprint_pin_count(fp_cell: &Sexpr) -> usize {
    let mut unique = HashSet::new();
    for pad in fp_cell.all("pad") {
        let num = pad.arg(0);
        if !num.is_empty() {
            unique.insert(num);
        }
    }
    unique.len()
}

pub(super) fn build_footprint_users_pages(
    fp_lib: &str,
    fp_name: &str,
    fp_pins: usize,
    matches: &[FootprintUserMatch],
) -> Vec<Page> {
    let title_id = if fp_lib.is_empty() {
        fp_name.to_owned()
    } else {
        format!("{fp_lib}:{fp_name}")
    };
    let mut lines: Vec<(LineKind, String)> = Vec::new();
    lines.push((
        LineKind::Head,
        format!("Footprint Users — {title_id} ({fp_pins} pad{})", if fp_pins == 1 { "" } else { "s" }),
    ));
    lines.push((LineKind::Gap, String::new()));

    if matches.is_empty() {
        lines.push((
            LineKind::Text,
            "No symbols in configured libraries reference this footprint.".into(),
        ));
    } else {
        lines.push((
            LineKind::Head,
            format!(
                "Matching Symbols ({})",
                matches.len()
            ),
        ));
        for m in matches {
            let mut reasons = Vec::new();
            if m.matches_footprint_field {
                reasons.push("Footprint field".to_owned());
            }
            if let Some(ref f) = m.matched_filter {
                reasons.push(format!("Filter: {f}"));
            }
            if !m.matched_pin_maps.is_empty() {
                reasons.push(format!("Pin maps: {}", m.matched_pin_maps.join(", ")));
            }
            let derived = if m.is_derived { ", derived" } else { "" };
            lines.push((
                LineKind::Item,
                format!(
                    "{}:{} ({} pin{}{}) — {}",
                    m.library,
                    m.symbol,
                    m.pin_count,
                    if m.pin_count == 1 { "" } else { "s" },
                    derived,
                    reasons.join("; ")
                ),
            ));
        }
    }

    vec![Page {
        title: "Footprint Users".into(),
        parts: vec![Part {
            name: String::new(),
            lines,
        }],
    }]
}

impl KicadBloodPane {
    pub(super) fn show_footprint_users(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Footprint {
            return Err("Show Footprint Users is only available in the Footprint Editor.".into());
        }
        let lib = self
            .libraries
            .get(&EditorMode::Footprint)
            .ok_or("No footprint library is open.")?;
        let (fp_cell, fp_path) = {
            let ed = lib.read(cx);
            let (cell, _) = ed
                .current_symbol_for_check()
                .ok_or("No footprint is open in the Footprint Editor.")?;
            (cell, ed.doc.path.clone())
        };
        let project_dir = self
            .sheets
            .values()
            .next()
            .and_then(|s| s.doc.path().parent().map(Path::to_path_buf))
            .or_else(|| fp_path.parent().and_then(|p| p.parent()).map(Path::to_path_buf));

        let mut fp_tables = Vec::new();
        if let Some(ref pdir) = project_dir {
            let proj_tbl = pdir.join("fp-lib-table");
            if proj_tbl.is_file() {
                fp_tables.push(proj_tbl);
            }
        }
        fp_tables.extend(crate::editors::symbol_browser::global_lib_tables(
            "fp-lib-table",
            crate::editors::symbol_browser::HostPlatform::current(),
            &|k| std::env::var(k).ok(),
        ));
        let stock_dirs = crate::editors::symbol_browser::library_folders("footprints");
        let stock = stock_dirs.iter().find(|p| p.is_dir()).map(std::path::PathBuf::as_path);

        let (fp_lib, fp_name) = footprint_lib_and_name(
            &fp_path,
            &fp_cell,
            &fp_tables,
            project_dir.as_deref(),
            stock,
        );
        let fp_pins = footprint_pin_count(&fp_cell);

        let sources = crate::editors::symbol_browser::discover_libraries(project_dir.as_deref());
        let mut all_matches = Vec::new();
        for src in &sources {
            let syms = load_symbols_from_source(&src.path);
            all_matches.extend(find_footprint_users_in_symbols(
                &src.nickname,
                &syms,
                &fp_lib,
                &fp_name,
            ));
        }
        all_matches.sort_by(|a, b| {
            cmp_natural_ci(&a.library, &b.library).then_with(|| cmp_natural_ci(&a.symbol, &b.symbol))
        });

        let pages = build_footprint_users_pages(&fp_lib, &fp_name, fp_pins, &all_matches);
        self.resolution = Some(resolution::Report::static_report("Footprint Users", pages));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn matches_footprint_field_filters_pin_maps_and_inheritance() {
        let lib = sexpr::parse(
            r#"(kicad_symbol_lib (version 20261130)
                (symbol "R_Base"
                    (property "Reference" "R")
                    (property "Footprint" "Resistor_SMD:R_0603_1608Metric")
                    (property "ki_fp_filters" "R_* *0603*")
                    (associated_footprints
                        (footprint "Resistor_SMD:R_0603_1608Metric" (map "Std2Pin")))
                    (symbol "R_Base_1_1"
                        (pin passive line (at 0 2 270) (length 1) (name "~") (number "1"))
                        (pin passive line (at 0 -2 90) (length 1) (name "~") (number "2"))))
                (symbol "R_Derived" (extends "R_Base")
                    (property "Reference" "R")
                    (property "Footprint" ""))
                (symbol "C_FilterOnly"
                    (property "Reference" "C")
                    (property "Footprint" "")
                    (property "ki_fp_filters" "Resistor_SMD:R_06??_*")
                    (symbol "C_FilterOnly_1_1"
                        (pin passive line (at 0 2 270) (length 1) (name "~") (number "1"))
                        (pin passive line (at 0 -2 90) (length 1) (name "~") (number "2"))))
                (symbol "U_Unrelated"
                    (property "Reference" "U")
                    (property "Footprint" "Package_SO:SOIC-8")
                    (property "ki_fp_filters" "SOIC*")
                    (symbol "U_Unrelated_1_1"
                        (pin passive line (at 0 0 0) (length 1) (name "A") (number "1")))))"#,
        )
        .unwrap();
        let syms: Vec<Sexpr> = lib.all("symbol").cloned().collect();

        let matches = find_footprint_users_in_symbols(
            "Device",
            &syms,
            "Resistor_SMD",
            "R_0603_1608Metric",
        );
        assert_eq!(matches.len(), 3);
        assert_eq!(matches[0].symbol, "C_FilterOnly");
        assert!(!matches[0].matches_footprint_field);
        assert_eq!(matches[0].matched_filter.as_deref(), Some("Resistor_SMD:R_06??_*"));
        assert!(matches[0].matched_pin_maps.is_empty());

        assert_eq!(matches[1].symbol, "R_Base");
        assert!(matches[1].matches_footprint_field);
        assert_eq!(matches[1].matched_filter.as_deref(), Some("R_*"));
        assert_eq!(matches[1].matched_pin_maps, vec!["Std2Pin"]);
        assert_eq!(matches[1].pin_count, 2);
        assert!(!matches[1].is_derived);

        // Derived symbol inherits non-empty Footprint, ki_fp_filters, and associated_footprints!
        assert_eq!(matches[2].symbol, "R_Derived");
        assert!(matches[2].is_derived);
        assert!(matches[2].matches_footprint_field);
        assert_eq!(matches[2].matched_filter.as_deref(), Some("R_*"));
        assert_eq!(matches[2].matched_pin_maps, vec!["Std2Pin"]);
        assert_eq!(matches[2].pin_count, 2);

        // Unqualified reference matches any library nickname; mismatched library nickname is rejected.
        assert!(footprint_reference_matches("R_0603_1608Metric", "Resistor_SMD", "r_0603_1608metric"));
        assert!(!footprint_reference_matches("OtherLib:R_0603_1608Metric", "Resistor_SMD", "R_0603_1608Metric"));
        assert!(footprint_reference_matches("Other:QFN8", "", "QFN8"));
        assert!(!footprint_reference_matches("Other:QFN8", "L", "QFN8"));
    }

    #[test]
    fn stacked_pin_counts_filter_precedence_and_natural_sort_match_kicad() {
        let lib = sexpr::parse(
            r#"(kicad_symbol_lib (version 20261130)
                (symbol "U10"
                    (property "Footprint" "")
                    (property "ki_fp_filters" "L* qfn? L:Q*")
                    (symbol "U10_0_1"
                        (pin passive line (at 0 0 0) (length 1) (name "P") (number "[1-3]")))
                    (symbol "U10_1_1"
                        (pin passive line (at 0 2 0) (length 1) (name "A") (number "4")))
                    (symbol "U10_2_1"
                        (pin passive line (at 0 4 0) (length 1) (name "B") (number "4")))
                    (symbol "U10_1_2"
                        (pin passive line (at 0 6 0) (length 1) (name "ALT") (number "5"))))
                (symbol "U2" (extends "U10")
                    (property "Footprint" "")))"#,
        )
        .unwrap();
        let syms: Vec<Sexpr> = lib.all("symbol").cloned().collect();
        let mut matches = find_footprint_users_in_symbols("L10", &syms, "L", "QFN8");
        matches.extend(find_footprint_users_in_symbols("L2", &syms, "L", "QFN8"));
        matches.sort_by(|a, b| {
            cmp_natural_ci(&a.library, &b.library).then_with(|| cmp_natural_ci(&a.symbol, &b.symbol))
        });

        assert_eq!(matches.len(), 4);
        // Natural sort: L2 before L10, U2 before U10.
        assert_eq!(
            matches
                .iter()
                .map(|m| (m.library.as_str(), m.symbol.as_str()))
                .collect::<Vec<_>>(),
            vec![("L2", "U2"), ("L2", "U10"), ("L10", "U2"), ("L10", "U10")]
        );
        // Filter precedence: L* fails on QFN8 (no colon), qfn? matches first before L:Q*.
        for m in &matches {
            assert_eq!(m.matched_filter.as_deref(), Some("qfn?"));
            // Pin count: [1-3] (3) + unit 1 pin 4 (1) + unit 2 pin 4 (1) = 5 (style 2 pin 5 excluded).
            assert_eq!(m.pin_count, 5);
        }

        // UTF-8 stacked pins, empty stacked pieces, UTF-8 folder names, and StrNumCmp edge cases.
        assert_eq!(stacked_pin_count("[µ1-µ3]"), 3);
        assert_eq!(stacked_pin_count("[1,,3]"), 2);
        let fp = sexpr::parse(r#"(footprint "QFN8")"#).unwrap();
        assert_eq!(
            footprint_lib_and_name(Path::new("/tmp/µ123456/QFN8.kicad_mod"), &fp, &[], None, None),
            ("µ123456".into(), "QFN8".into())
        );
        assert_eq!(
            footprint_lib_and_name(Path::new("/tmp/µLib.PRETTY/QFN8.kicad_mod"), &fp, &[], None, None),
            ("µLib".into(), "QFN8".into())
        );
        assert_eq!(cmp_natural_ci("U01A", "U1B"), std::cmp::Ordering::Less);
        assert_eq!(cmp_natural_ci("U1A", "U1_"), std::cmp::Ordering::Less);

        // fp-lib-table nickname alias: Vendor.pretty registered as "Local" resolves to "Local".
        let dir = std::env::temp_dir().join(format!("bp-fp-users-nick-{}", std::process::id()));
        let vendor = dir.join("Vendor.pretty");
        let other = dir.join("Other.pretty");
        let _ = std::fs::create_dir_all(&vendor);
        let _ = std::fs::create_dir_all(&other);
        let global_tbl = dir.join("global-fp-lib-table");
        std::fs::write(
            &global_tbl,
            r#"(fp_lib_table (lib (name "Local")(type "KiCad")(uri "${KIPRJMOD}/Vendor.pretty")(options "")(descr "")))"#,
        )
        .unwrap();
        let (nick, fname) = footprint_lib_and_name(
            &vendor.join("QFN8.kicad_mod"),
            &fp,
            std::slice::from_ref(&global_tbl),
            Some(&dir),
            None,
        );
        assert_eq!((nick.as_str(), fname.as_str()), ("Local", "QFN8"));

        // File stem + table nickname take precedence over internal `(footprint "Old:Other" ...)`
        // (`pcb_io_kicad_sexpr.cpp:261-269`).
        let fp_old = sexpr::parse(r#"(footprint "Old:Other")"#).unwrap();
        let (nick_mine, fname_mine) = footprint_lib_and_name(
            &vendor.join("Mine.kicad_mod"),
            &fp_old,
            std::slice::from_ref(&global_tbl),
            Some(&dir),
            None,
        );
        assert_eq!((nick_mine.as_str(), fname_mine.as_str()), ("Local", "Mine"));

        // Project entry Local -> Other.pretty shadows global Local -> Vendor.pretty:
        // Vendor.pretty must NOT resolve to "Local" (falls back to folder stem "Vendor").
        let proj_other = dir.join("proj-other-fp-lib-table");
        std::fs::write(
            &proj_other,
            r#"(fp_lib_table (lib (name "Local")(type "KiCad")(uri "${KIPRJMOD}/Other.pretty")(options "")(descr "")))"#,
        )
        .unwrap();
        let (nick_shadowed, _) = footprint_lib_and_name(
            &vendor.join("QFN8.kicad_mod"),
            &fp,
            &[proj_other, global_tbl.clone()],
            Some(&dir),
            None,
        );
        assert_eq!(nick_shadowed, "Vendor");

        // Disabled project entry Local also shadows global Local -> Vendor.pretty.
        let proj_disabled = dir.join("proj-disabled-fp-lib-table");
        std::fs::write(
            &proj_disabled,
            r#"(fp_lib_table (lib (name "Local")(type "KiCad")(uri "${KIPRJMOD}/Vendor.pretty")(options "")(descr "")(disabled)))"#,
        )
        .unwrap();
        let (nick_disabled, _) = footprint_lib_and_name(
            &vendor.join("QFN8.kicad_mod"),
            &fp,
            &[proj_disabled, global_tbl],
            Some(&dir),
            None,
        );
        assert_eq!(nick_disabled, "Vendor");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
