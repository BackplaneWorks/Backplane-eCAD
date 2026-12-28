//! Library Fields Table actions (`eeschema.SymbolLibraryControl.showLibraryFieldsTable`,
//! `eeschema.SymbolLibraryControl.showRelatedLibraryFieldsTable`, and
//! `pcbnew.ModuleEditor.showLibraryFootprintFieldsTable`).
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use crate::engine::resolution::{Kind as LineKind, Page, Part};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LibraryFieldRow {
    pub name: String,
    pub extends: Option<String>,
    pub reference: String,
    pub value: String,
    pub footprint: String,
    pub datasheet: String,
    pub description: String,
    pub keywords_or_tags: String,
    pub fp_filters_or_attr: String,
    pub extra: BTreeMap<String, String>,
}

/// Extract `(name, value)` for public `(property "Name" "Value" ...)` nodes only,
/// skipping private properties (`(property private "Name" "Value" ...)`) per
/// `lib_fields_data_model.cpp:772`, `dialog_lib_fields_table.cpp:671-687`, and
/// `dialog_lib_footprint_fields_table.cpp:403-418`, while preserving a public field
/// literally named `"private"`.
fn public_prop_name_and_value(p: &Sexpr) -> Option<(String, String)> {
    if p.key() != "property" {
        return None;
    }
    if matches!(p.items().get(1), Some(Sexpr::Atom(tok)) if tok == "private") {
        return None;
    }
    Some((p.arg(0), p.arg(1)))
}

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

fn root_ancestor_name(sym: &Sexpr, by_name: &HashMap<String, &Sexpr>) -> String {
    let mut cur = sym.arg(0);
    let mut seen = HashSet::new();
    while seen.insert(cur.clone()) && seen.len() <= 16 {
        let Some(node) = by_name.get(&cur) else {
            break;
        };
        let Some(parent) = node.get("extends").map(|e| e.arg(0)).filter(|s| !s.is_empty()) else {
            break;
        };
        cur = parent;
    }
    cur
}

/// Collect fields for all symbols in `symbols` (or only those sharing the inheritance root of
/// `related_to` when `related_to` is `Some`), resolving inherited non-empty mandatory fields.
pub(super) fn collect_symbol_fields_rows(
    symbols: &[Sexpr],
    related_to: Option<&str>,
) -> Vec<LibraryFieldRow> {
    let by_name: HashMap<String, &Sexpr> = symbols
        .iter()
        .filter(|s| s.key() == "symbol")
        .map(|s| (s.arg(0), s))
        .collect();

    let target_root = related_to.and_then(|name| {
        by_name
            .get(name)
            .map(|sym| root_ancestor_name(sym, &by_name))
    });

    let mut rows = Vec::new();
    for sym in symbols.iter().filter(|s| s.key() == "symbol") {
        let name = sym.arg(0);
        if name.is_empty() {
            continue;
        }
        if let Some(ref root) = target_root
            && root_ancestor_name(sym, &by_name) != *root
        {
            continue;
        }

        // Build inheritance chain [sym, parent, ...] with cycle guard.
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
                .and_then(|p| by_name.get(&p).copied());
        }

        let eff = |key: &str| -> String {
            chain
                .iter()
                .find_map(|s| {
                    s.items()
                        .iter()
                        .skip(2)
                        .filter_map(public_prop_name_and_value)
                        .find(|(k, v)| k == key && !v.is_empty())
                        .map(|(_, v)| v)
                })
                .unwrap_or_default()
        };

        // Custom fields come from the current symbol only (`lib_fields_data_model.cpp:77-107`
        // inherits only empty mandatory fields & keywords/filters), keeping MPN and mpn separate.
        let mut extra = BTreeMap::new();
        for (k, v) in sym
            .items()
            .iter()
            .skip(2)
            .filter_map(public_prop_name_and_value)
        {
            if matches!(
                k.as_str(),
                "Reference"
                    | "Value"
                    | "Footprint"
                    | "Datasheet"
                    | "Description"
                    | "ki_keywords"
                    | "ki_fp_filters"
            ) {
                continue;
            }
            if !v.is_empty() {
                extra.insert(k, v);
            }
        }

        rows.push(LibraryFieldRow {
            name,
            extends: sym.get("extends").map(|e| e.arg(0)).filter(|s| !s.is_empty()),
            reference: eff("Reference"),
            value: eff("Value"),
            footprint: eff("Footprint"),
            datasheet: eff("Datasheet"),
            description: eff("Description"),
            keywords_or_tags: eff("ki_keywords"),
            fp_filters_or_attr: eff("ki_fp_filters"),
            extra,
        });
    }

    rows.sort_by(|a, b| cmp_natural_ci(&a.name, &b.name));
    rows
}

fn unwrap_footprint(root: &Sexpr) -> Option<&Sexpr> {
    if matches!(root.key(), "footprint" | "module") {
        Some(root)
    } else if root.key() == "kicad_footprint_lib" {
        root.items()
            .iter()
            .skip(1)
            .find(|n| matches!(n.key(), "footprint" | "module"))
    } else {
        None
    }
}

fn fp_text_value(n: &Sexpr) -> String {
    // Legacy `(fp_text <type> [locked] <text> ...)`: skip bare `locked` if present.
    if matches!(n.items().get(2), Some(Sexpr::Atom(tok)) if tok == "locked") {
        n.arg(2)
    } else {
        n.arg(1)
    }
}

fn footprint_row_from_cell(file_stem: &str, fp: &Sexpr) -> LibraryFieldRow {
    // KiCad names a footprint from its `.kicad_mod` file stem (`pcb_io_kicad_sexpr.cpp:261-269`),
    // using the internal `(footprint ...)` node only as a fallback.
    let name = if !file_stem.is_empty() {
        file_stem.to_owned()
    } else {
        fp.arg(0)
    };
    let mut reference = String::new();
    let mut value = String::new();
    let mut datasheet = String::new();
    let mut description = fp.get("descr").map(|d| d.arg(0)).unwrap_or_default();
    let tags = fp.get("tags").map(|t| t.arg(0)).unwrap_or_default();
    let attrs: Vec<String> = fp
        .all("attr")
        .flat_map(|a| a.items().iter().skip(1).map(|t| t.text()))
        .collect();
    let mut extra = BTreeMap::new();

    for child in fp.items().iter().skip(1) {
        if let Some((k, v)) = public_prop_name_and_value(child) {
            match k.as_str() {
                "Reference" => reference = v,
                "Value" => value = v,
                "Datasheet" => datasheet = v,
                "Description" => {
                    if !v.is_empty() {
                        description = v;
                    }
                }
                _ if !v.is_empty() => {
                    extra.insert(k, v);
                }
                _ => {}
            }
        } else if child.key() == "fp_text" {
            match child.arg(0).as_str() {
                "reference" if reference.is_empty() => reference = fp_text_value(child),
                "value" if value.is_empty() => value = fp_text_value(child),
                _ => {}
            }
        }
    }

    LibraryFieldRow {
        name,
        extends: None,
        reference,
        value,
        footprint: String::new(),
        datasheet,
        description,
        keywords_or_tags: tags,
        fp_filters_or_attr: attrs.join(" "),
        extra,
    }
}

/// Collect field rows for every `.kicad_mod` footprint in `pretty_dir`, substituting
/// `live_cell` for `live_origin` / `live_path` so unsaved in-memory edits and pending renames
/// (`A -> B`) never produce duplicate rows.
pub(super) fn collect_footprint_fields_rows(
    pretty_dir: &Path,
    live_origin: Option<&Path>,
    live_path: Option<&Path>,
    live_cell: Option<&Sexpr>,
) -> Result<Vec<LibraryFieldRow>, String> {
    let mut rows = Vec::new();
    let origin_canon =
        live_origin.map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
    let live_canon =
        live_path.map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
    let mut saw_live = false;

    let rd = std::fs::read_dir(pretty_dir)
        .map_err(|e| format!("Cannot read {}: {e}", pretty_dir.display()))?;
    for entry in rd {
        let entry = entry.map_err(|e| format!("Cannot read {}: {e}", pretty_dir.display()))?;
        let path = entry.path();
        if !path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("kicad_mod"))
        {
            continue;
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let canon = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let matches_live = origin_canon.as_ref().is_some_and(|oc| *oc == canon)
            || live_canon.as_ref().is_some_and(|lc| *lc == canon);
        if matches_live && let Some(cell) = live_cell {
            if !saw_live {
                saw_live = true;
                let live_stem = live_path
                    .and_then(|p| p.file_stem())
                    .and_then(|s| s.to_str())
                    .unwrap_or(stem);
                if let Some(fp) = unwrap_footprint(cell) {
                    rows.push(footprint_row_from_cell(live_stem, fp));
                }
            }
            continue;
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        let tree = sexpr::parse(&text)
            .map_err(|e| format!("Cannot parse {}: {e:?}", path.display()))?;
        let fp = unwrap_footprint(&tree)
            .ok_or_else(|| format!("{} is not a KiCad footprint", path.display()))?;
        rows.push(footprint_row_from_cell(stem, fp));
    }

    if !saw_live
        && let (Some(lp), Some(cell)) = (live_path, live_cell)
        && let Some(fp) = unwrap_footprint(cell)
    {
        let stem = lp.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        rows.push(footprint_row_from_cell(stem, fp));
    }

    rows.sort_by(|a, b| cmp_natural_ci(&a.name, &b.name));
    Ok(rows)
}

pub(super) fn build_library_fields_pages(
    title: &str,
    is_symbol: bool,
    rows: &[LibraryFieldRow],
) -> Vec<Page> {
    let mut lines: Vec<(LineKind, String)> = Vec::new();
    lines.push((LineKind::Head, format!("{title} ({})", rows.len())));
    lines.push((LineKind::Gap, String::new()));

    if rows.is_empty() {
        lines.push((LineKind::Text, "No library items found.".into()));
    } else {
        for r in rows {
            let mut summary = Vec::new();
            if !r.reference.is_empty() {
                summary.push(format!("Ref: {}", r.reference));
            }
            if !r.value.is_empty() {
                summary.push(format!("Val: {}", r.value));
            }
            if is_symbol && !r.footprint.is_empty() {
                summary.push(format!("FP: {}", r.footprint));
            }
            if !r.datasheet.is_empty() && r.datasheet != "~" {
                summary.push(format!("Datasheet: {}", r.datasheet));
            }
            if !r.description.is_empty() {
                summary.push(format!("Desc: {}", r.description));
            }
            if !r.keywords_or_tags.is_empty() {
                let lbl = if is_symbol { "Keywords" } else { "Tags" };
                summary.push(format!("{lbl}: {}", r.keywords_or_tags));
            }
            if !r.fp_filters_or_attr.is_empty() {
                let lbl = if is_symbol { "Filters" } else { "Attr" };
                summary.push(format!("{lbl}: {}", r.fp_filters_or_attr));
            }
            for (k, v) in &r.extra {
                summary.push(format!("{k}: {v}"));
            }
            let ext = r
                .extends
                .as_deref()
                .map(|p| format!(" (extends {p})"))
                .unwrap_or_default();
            lines.push((
                LineKind::Item,
                if summary.is_empty() {
                    format!("{}{ext}", r.name)
                } else {
                    format!("{}{ext} — {}", r.name, summary.join(" | "))
                },
            ));
        }
    }

    vec![Page {
        title: title.to_owned(),
        parts: vec![Part {
            name: String::new(),
            lines,
        }],
    }]
}

impl KicadBloodPane {
    pub(super) fn show_symbol_fields_table(
        &mut self,
        related_only: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.mode() != EditorMode::Symbol {
            return Err("Symbol Fields Table is only available in the Symbol Editor.".into());
        }
        let lib = self
            .libraries
            .get(&EditorMode::Symbol)
            .ok_or("No symbol library is open.")?;
        let (lib_name, symbols, active_name) = {
            let ed = lib.read(cx);
            let lname = ed
                .doc
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Symbol Library")
                .to_owned();
            let active = ed
                .current_symbol_for_check()
                .map(|(s, _)| s.arg(0))
                .filter(|s| !s.is_empty());
            (lname, ed.doc.cells().to_vec(), active)
        };
        let related_to = if related_only {
            Some(
                active_name
                    .as_deref()
                    .ok_or("No symbol is selected in the Symbol Editor.")?,
            )
        } else {
            None
        };
        let rows = collect_symbol_fields_rows(&symbols, related_to);
        let title = if let Some(sym) = related_to {
            format!("Related Symbol Fields (Read-Only) — {lib_name}:{sym}")
        } else {
            format!("Library Symbol Fields (Read-Only) — {lib_name}")
        };
        let pages = build_library_fields_pages(&title, true, &rows);
        let report_title = if related_only {
            "Related Symbol Fields (Read-Only)"
        } else {
            "Library Symbol Fields (Read-Only)"
        };
        self.resolution = Some(resolution::Report::static_report(report_title, pages));
        Ok(())
    }

    pub(super) fn show_footprint_fields_table(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Footprint {
            return Err("Footprint Fields Table is only available in the Footprint Editor.".into());
        }
        let lib = self
            .libraries
            .get(&EditorMode::Footprint)
            .ok_or("No footprint library is open.")?;
        let (pretty_dir, live_origin, live_path, live_cell) = {
            let ed = lib.read(cx);
            let origin = ed.doc.origin_path().to_path_buf();
            let path = ed.doc.path.clone();
            let parent = origin
                .parent()
                .or_else(|| path.parent())
                .ok_or("Active footprint has no library folder.")?
                .to_path_buf();
            let cell = ed.current_symbol_for_check().map(|(c, _)| c);
            (parent, origin, path, cell)
        };
        let rows = collect_footprint_fields_rows(
            &pretty_dir,
            Some(&live_origin),
            Some(&live_path),
            live_cell.as_ref(),
        )?;
        let lib_name = pretty_dir
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Footprint Library");
        let title = format!("Library Footprint Fields (Read-Only) — {lib_name}");
        let pages = build_library_fields_pages(&title, false, &rows);
        self.resolution = Some(resolution::Report::static_report(
            "Library Footprint Fields (Read-Only)",
            pages,
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn collects_symbol_fields_and_related_inheritance_family() {
        let lib = sexpr::parse(
            r#"(kicad_symbol_lib (version 20261130)
                (symbol "Base"
                    (property "Reference" "U")
                    (property "Value" "Base")
                    (property "Footprint" "Package_SO:SOIC-8")
                    (property "MPN" "UPPER")
                    (property "mpn" "lower")
                    (property "private" "PublicPrivate")
                    (property private "Vendor" "SecretAcme"))
                (symbol "Mid" (extends "Base")
                    (property "Value" "Mid"))
                (symbol "Leaf" (extends "Mid")
                    (property "Value" "Leaf")
                    (property "Footprint" ""))
                (symbol "Sibling" (extends "Base")
                    (property "Value" "Sibling")
                    (property "Vendor" "PublicBeta"))
                (symbol "Other"
                    (property "Reference" "R")
                    (property "Value" "Other")))"#,
        )
        .unwrap();
        let syms: Vec<Sexpr> = lib.all("symbol").cloned().collect();

        let all = collect_symbol_fields_rows(&syms, None);
        assert_eq!(
            all.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            vec!["Base", "Leaf", "Mid", "Other", "Sibling"]
        );
        // Base has public MPN, mpn, and quoted "private"; bare private Vendor is skipped.
        assert_eq!(all[0].extra.get("MPN").map(String::as_str), Some("UPPER"));
        assert_eq!(all[0].extra.get("mpn").map(String::as_str), Some("lower"));
        assert_eq!(all[0].extra.get("private").map(String::as_str), Some("PublicPrivate"));
        assert!(!all[0].extra.contains_key("Vendor"));
        // Leaf inherits empty mandatory Footprint from Base, but NOT Base's custom extra fields.
        assert_eq!(all[1].footprint, "Package_SO:SOIC-8");
        assert!(all[1].extra.is_empty());
        // Sibling has its own public Vendor.
        assert_eq!(all[4].extra.get("Vendor").map(String::as_str), Some("PublicBeta"));

        // Related on Leaf includes all four sharing Base (including Sibling), excluding Other.
        let related = collect_symbol_fields_rows(&syms, Some("Leaf"));
        assert_eq!(
            related.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            vec!["Base", "Leaf", "Mid", "Sibling"]
        );
    }

    #[test]
    fn collects_footprint_fields_from_pretty_dir_with_pending_rename_override() {
        let dir = std::env::temp_dir().join(format!("bp-lib-fp-fields-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let fp1 = dir.join("A.kicad_mod");
        let fp2 = dir.join("C_0402.kicad_mod");
        std::fs::write(
            &fp1,
            r#"(footprint "A" (attr smd) (descr "old") (tags "0603") (property "Reference" "R**") (property "Value" "A"))"#,
        )
        .unwrap();
        std::fs::write(
            &fp2,
            r#"(kicad_footprint_lib (version 20261130) (footprint "C_0402" (attr smd) (fp_text reference "C**") (fp_text value locked "C_0402")))"#,
        )
        .unwrap();

        // Pending rename A -> B: disk A is replaced by live B with no duplicate A/B rows,
        // and private properties are omitted.
        let live_b = dir.join("B.kicad_mod");
        let live = sexpr::parse(
            r#"(footprint "B" (attr smd) (descr "Renamed live") (property "Reference" "R**") (property "Value" "B") (property private "Secret" "HideMe"))"#,
        )
        .unwrap();
        let rows =
            collect_footprint_fields_rows(&dir, Some(&fp1), Some(&live_b), Some(&live)).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "B");
        assert_eq!(rows[0].description, "Renamed live");
        assert!(!rows[0].extra.contains_key("Secret"));
        assert_eq!(rows[1].name, "C_0402");
        assert_eq!(rows[1].value, "C_0402");

        // File stem takes precedence over internal `(footprint "Old:Other" ...)`.
        let mismatched = dir.join("Mine.kicad_mod");
        std::fs::write(
            &mismatched,
            r#"(footprint "Old:Other" (property "Reference" "U**") (property "Value" "Mine"))"#,
        )
        .unwrap();
        let rows_with_mine =
            collect_footprint_fields_rows(&dir, None, None, None).unwrap();
        assert!(rows_with_mine.iter().any(|r| r.name == "Mine"));
        assert!(!rows_with_mine.iter().any(|r| r.name == "Old:Other"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
