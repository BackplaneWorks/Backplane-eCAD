//! KiCad's Show Footprint Associations (`pcbnew.InspectionTool.ShowFootprintAssociations`,
//! `pcbnew/tools/board_inspection_tool.cpp:2518-2539`,
//! `pcbnew/dialogs/dialog_footprint_associations.cpp:30-106`).
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use crate::engine::resolution::{Kind as LineKind, Page, Part};

fn footprint_prop(fp: &Sexpr, prop_name: &str, legacy_kind: &str) -> String {
    for prop in fp.all("property") {
        let is_private = matches!(prop.items().get(1), Some(Sexpr::Atom(a)) if a == "private");
        let name_idx = if is_private { 2 } else { 1 };
        let val_idx = name_idx + 1;
        if prop
            .items()
            .get(name_idx)
            .is_some_and(|n| n.text() == prop_name)
        {
            return prop
                .items()
                .get(val_idx)
                .map(|v| v.text())
                .unwrap_or_default();
        }
    }
    for t in fp.all("fp_text") {
        if t.arg(0) == legacy_kind {
            return t.arg(1);
        }
    }
    String::new()
}

pub(super) fn split_fpid(fpid: &str) -> (&str, &str) {
    fpid.split_once(':').unwrap_or(("", fpid))
}

fn read_kicad_mod_descr(mod_path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(mod_path).ok()?;
    let tree = sexpr::parse(&text).ok()?;
    let fp = if tree.key() == "kicad_footprint_lib" {
        tree.get("footprint").or_else(|| tree.get("module"))?
    } else {
        &tree
    };
    let descr = fp.get("descr").map(|d| d.arg(0)).unwrap_or_default();
    (!descr.is_empty()).then_some(descr)
}

/// Resolve `(lib_descr, fp_descr)` for `(nickname, fp_name)` by walking `tables` in precedence
/// order (project `fp-lib-table` first, then global `fp-lib-table`s), stopping on the first
/// matching `(lib (name "<nickname>") ...)` row even when its description is blank or disabled.
/// When no table row matches `nickname`, falls back to `stock_dirs` (`<dir>/<nickname>.pretty/<fp_name>.kicad_mod`),
/// matching `engine/placement.rs:396-402,659-674`.
pub(super) fn lookup_fp_descriptions_in_tables(
    tables: &[PathBuf],
    project_dir: &Path,
    stock_dirs: &[PathBuf],
    nickname: &str,
    fp_name: &str,
) -> (Option<String>, Option<String>) {
    if nickname.is_empty() {
        return (None, None);
    }
    let stock = stock_dirs.iter().find(|p| p.is_dir()).map(PathBuf::as_path);
    let vars = crate::editors::lib_tables::load_kicad_common_vars();
    for table_path in tables {
        let Some(root) = std::fs::read_to_string(table_path)
            .ok()
            .and_then(|s| sexpr::parse(&s).ok())
        else {
            continue;
        };
        for lib in root.all("lib") {
            if !lib.get("name").is_some_and(|n| n.arg(0) == nickname) {
                continue;
            }
            let lib_descr = lib
                .get("descr")
                .map(|d| d.arg(0))
                .filter(|s| !s.is_empty());
            let fp_descr = if lib.flag("disabled") || fp_name.is_empty() {
                None
            } else {
                lib.get("uri")
                    .and_then(|u| {
                        crate::editors::lib_tables::resolve(
                            &u.arg(0),
                            Some(project_dir),
                            stock,
                            false,
                            &|k| crate::editors::lib_tables::env_with_settings(&vars, k),
                        )
                    })
                    .map(|dir| dir.join(format!("{fp_name}.kicad_mod")))
                    .filter(|p| p.is_file())
                    .and_then(|p| read_kicad_mod_descr(&p))
            };
            // Stop on the first matching table row even if its description is blank or disabled
            // (registered rows shadow stock directories).
            return (lib_descr, fp_descr);
        }
    }
    // No table row matched `nickname`: fall back to stock `<dir>/<nickname>.pretty/<fp_name>.kicad_mod`.
    let fp_descr = if fp_name.is_empty() {
        None
    } else {
        stock_dirs
            .iter()
            .map(|dir| {
                dir.join(format!("{nickname}.pretty"))
                    .join(format!("{fp_name}.kicad_mod"))
            })
            .find(|p| p.is_file())
            .and_then(|p| read_kicad_mod_descr(&p))
    };
    (None, fp_descr)
}

/// Build the read-only Footprint Associations report pages matching KiCad's
/// `DIALOG_FOOTPRINT_ASSOCIATIONS::TransferDataToWindow` (`dialog_footprint_associations.cpp:47-106`).
pub(super) fn build_footprint_associations_pages(
    fp: &Sexpr,
    lib_descr: Option<&str>,
    fp_descr: Option<&str>,
) -> Vec<Page> {
    let reference = footprint_prop(fp, "Reference", "reference");
    let value = footprint_prop(fp, "Value", "value");
    let fpid = fp.arg(0);
    let (lib_name, fp_name) = split_fpid(&fpid);

    let mut lines: Vec<(LineKind, String)> = Vec::new();
    let header = match (reference.is_empty(), value.is_empty()) {
        (false, false) => format!("{reference} ({value})"),
        (false, true) => reference.clone(),
        (true, false) => format!("[NoRef] ({value})"),
        (true, true) => "[NoRef]".to_owned(),
    };
    lines.push((LineKind::Head, header));
    lines.push((LineKind::Gap, String::new()));

    lines.push((LineKind::Head, "Library Association".into()));
    let lib_line = match lib_descr.filter(|d| !d.is_empty()) {
        Some(d) => format!("Library: {lib_name} — {d}"),
        None => format!("Library: {lib_name}"),
    };
    let fp_line = match fp_descr.filter(|d| !d.is_empty()) {
        Some(d) => format!("Footprint: {fp_name} — {d}"),
        None => format!("Footprint: {fp_name}"),
    };
    lines.push((LineKind::Item, lib_line));
    lines.push((LineKind::Item, fp_line));
    lines.push((LineKind::Gap, String::new()));

    lines.push((LineKind::Head, "Symbol Association".into()));
    let raw_path = fp.get("path").map(|p| p.arg(0)).unwrap_or_default();
    let norm_path = super::export_cmp::normalize_kiid_path(&raw_path);
    let steps: Vec<&str> = norm_path.split('/').filter(|s| !s.is_empty()).collect();
    if steps.is_empty() {
        lines.push((
            LineKind::Text,
            "Not associated with a schematic symbol.".into(),
        ));
    } else {
        for (i, step) in steps.iter().enumerate() {
            let role = if i + 1 == steps.len() {
                "Symbol"
            } else {
                "Sheet"
            };
            lines.push((LineKind::Item, format!("{role}: {step}")));
        }
    }
    let sheetname = fp.get("sheetname").map(|s| s.arg(0)).unwrap_or_default();
    if !sheetname.is_empty() {
        lines.push((LineKind::Text, format!("Sheet Name: {sheetname}")));
    }
    let sheetfile = fp.get("sheetfile").map(|s| s.arg(0)).unwrap_or_default();
    if !sheetfile.is_empty() {
        lines.push((LineKind::Text, format!("Sheet File: {sheetfile}")));
    }

    vec![Page {
        title: "Associations".into(),
        parts: vec![Part {
            name: String::new(),
            lines,
        }],
    }]
}

impl KicadBloodPane {
    pub(super) fn show_footprint_associations(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Show Footprint Associations is only available on boards.".into());
        }
        let sheet = self.board()?.0;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        let ordered = sheet.tools.ordered();
        if ordered.len() != 1 {
            return Err("Select a footprint for a footprint associations report.".into());
        }
        let id = ordered[0];
        if crate::engine::is_piece(id) {
            return Err("Select a footprint for a footprint associations report.".into());
        }

        // Acquire `doc.turn()?` before `kind()` so external agent edits are refreshed, then
        // release it right after snapshotting the board text so library I/O never holds the turn.
        let (fp_uuid, board_path, text) = {
            let _turn = sheet.doc.turn()?;
            if sheet.doc.kind(id)?.0 != "footprint" {
                return Err("Select a footprint for a footprint associations report.".into());
            }
            (
                sheet.doc.uuid(id)?,
                sheet.doc.path().to_owned(),
                sheet.doc.text()?,
            )
        };
        let tree =
            sexpr::parse(&text).map_err(|e| format!("{}: {e:?}", board_path.display()))?;
        let want_uuid = super::export_cmp::normalize_kiid(&fp_uuid);
        let fp = tree
            .items()
            .iter()
            .filter(|n| matches!(n.key(), "footprint" | "module"))
            .find(|n| {
                n.get("uuid")
                    .or_else(|| n.get("tstamp"))
                    .is_some_and(|u| super::export_cmp::normalize_kiid(&u.arg(0)) == want_uuid)
            })
            .ok_or("Select a footprint for a footprint associations report.")?;

        let project_dir = board_path.parent().unwrap_or(Path::new("."));
        let fpid = fp.arg(0);
        let (lib_name, fp_name) = split_fpid(&fpid);
        let tables: Vec<PathBuf> = std::iter::once(project_dir.join(crate::editors::lib_tables::FP))
            .chain(crate::editors::lib_tables::globals(
                crate::editors::lib_tables::FP,
            ))
            .collect();
        let stock_dirs = crate::editors::symbol_browser::library_folders("FOOTPRINT");
        let (lib_descr, fp_descr) =
            lookup_fp_descriptions_in_tables(&tables, project_dir, &stock_dirs, lib_name, fp_name);

        let pages = build_footprint_associations_pages(fp, lib_descr.as_deref(), fp_descr.as_deref());
        self.resolution = Some(resolution::Report::static_report(
            "Footprint Associations",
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
    fn builds_library_and_hierarchical_symbol_association_rows() {
        let fp = sexpr::parse(
            r#"(footprint "Resistor_SMD:R_0603_1608Metric"
                (uuid "11111111-0000-0000-0000-000000000001")
                (path "/5ABCD123//AAAAAAAA-0000-0000-0000-000000000002/BBBBBBBB-0000-0000-0000-000000000003/")
                (sheetname "Power")
                (sheetfile "power.kicad_sch")
                (property "Reference" "R1")
                (property "Value" "10k"))"#,
        )
        .unwrap();

        let pages = build_footprint_associations_pages(
            &fp,
            Some("SMD resistors"),
            Some("Resistor SMD 0603"),
        );
        assert_eq!(pages.len(), 1);
        let lines = &pages[0].parts[0].lines;
        assert!(lines.contains(&(LineKind::Head, "R1 (10k)".into())));
        assert!(lines.contains(&(
            LineKind::Item,
            "Library: Resistor_SMD — SMD resistors".into()
        )));
        assert!(lines.contains(&(
            LineKind::Item,
            "Footprint: R_0603_1608Metric — Resistor SMD 0603".into()
        )));
        assert!(lines.contains(&(
            LineKind::Item,
            "Sheet: 00000000-0000-0000-0000-00005abcd123".into()
        )));
        assert!(lines.contains(&(
            LineKind::Item,
            "Sheet: aaaaaaaa-0000-0000-0000-000000000002".into()
        )));
        assert!(lines.contains(&(
            LineKind::Item,
            "Symbol: bbbbbbbb-0000-0000-0000-000000000003".into()
        )));
        assert!(lines.contains(&(LineKind::Text, "Sheet Name: Power".into())));
        assert!(lines.contains(&(LineKind::Text, "Sheet File: power.kicad_sch".into())));
    }

    #[test]
    fn unlinked_legacy_module_reports_no_symbol_association() {
        let fp = sexpr::parse(
            r#"(module "MountingHole:MH_3.2mm"
                (tstamp 5ABCD123)
                (fp_text reference "H1")
                (fp_text value "MountingHole"))"#,
        )
        .unwrap();
        let pages = build_footprint_associations_pages(&fp, None, None);
        let lines = &pages[0].parts[0].lines;
        assert!(lines.contains(&(LineKind::Head, "H1 (MountingHole)".into())));
        assert!(lines.contains(&(LineKind::Item, "Library: MountingHole".into())));
        assert!(lines.contains(&(LineKind::Item, "Footprint: MH_3.2mm".into())));
        assert!(lines.contains(&(
            LineKind::Text,
            "Not associated with a schematic symbol.".into()
        )));

        // Path "/" gives zero rows, "//5ABC/" gives one Symbol row, and stale board `(descr ...)`
        // is ignored in favor of the library description (or blank when missing).
        let slash_fp = sexpr::parse(
            r#"(footprint "Local:Part" (descr "Stale") (path "/") (property "Reference" "U1"))"#,
        )
        .unwrap();
        let p_slash = build_footprint_associations_pages(&slash_fp, Some("Local"), Some("Fresh"));
        assert!(p_slash[0].parts[0].lines.contains(&(
            LineKind::Item,
            "Footprint: Part — Fresh".into()
        )));
        assert!(p_slash[0].parts[0].lines.contains(&(
            LineKind::Text,
            "Not associated with a schematic symbol.".into()
        )));

        let single_fp = sexpr::parse(
            r#"(footprint "Local:Part" (descr "Stale") (path "//5ABC/") (property "Reference" "U2"))"#,
        )
        .unwrap();
        let p_single = build_footprint_associations_pages(&single_fp, Some("Local"), None);
        assert!(p_single[0].parts[0].lines.contains(&(
            LineKind::Item,
            "Footprint: Part".into()
        )));
        assert!(p_single[0].parts[0].lines.contains(&(
            LineKind::Item,
            "Symbol: 00000000-0000-0000-0000-000000005abc".into()
        )));
        assert!(!p_single[0].parts[0]
            .lines
            .iter()
            .any(|(_, s)| s.contains("Stale")));
    }

    #[test]
    fn lookup_reads_global_table_kicad_footprint_lib_wrapper_and_stops_on_blank_first_match() {
        let dir = tempfile::tempdir().unwrap();
        let pretty = dir.path().join("MyLib.pretty");
        std::fs::create_dir_all(&pretty).unwrap();
        std::fs::write(
            pretty.join("X.kicad_mod"),
            r#"(kicad_footprint_lib (footprint "X" (descr "Fresh")))"#,
        )
        .unwrap();

        let global_tbl = dir.path().join("global-fp-lib-table");
        std::fs::write(
            &global_tbl,
            format!(
                r#"(fp_lib_table (lib (name "MyLib") (type "KiCad") (uri "{}") (options "") (descr "Global")))"#,
                pretty.display().to_string().replace('\\', "/")
            ),
        )
        .unwrap();

        // Global-only table returns ("Global", "Fresh") from `(kicad_footprint_lib ...)`.
        let (ld, fd) = lookup_fp_descriptions_in_tables(
            &[global_tbl.clone()],
            dir.path(),
            &[],
            "MyLib",
            "X",
        );
        assert_eq!(ld.as_deref(), Some("Global"));
        assert_eq!(fd.as_deref(), Some("Fresh"));

        // Project table matching "MyLib" with blank descr stops on first match (does not fall
        // through to global "Global").
        let proj_tbl = dir.path().join("fp-lib-table");
        std::fs::write(
            &proj_tbl,
            format!(
                r#"(fp_lib_table (lib (name "MyLib") (type "KiCad") (uri "{}") (options "") (descr "")))"#,
                pretty.display().to_string().replace('\\', "/")
            ),
        )
        .unwrap();
        let (ld2, fd2) = lookup_fp_descriptions_in_tables(
            &[proj_tbl, global_tbl],
            dir.path(),
            &[],
            "MyLib",
            "X",
        );
        assert_eq!(ld2, None);
        assert_eq!(fd2.as_deref(), Some("Fresh"));

        // Stock fallback: (1) `${KICAD10_FOOTPRINT_DIR}/StockLib.pretty` resolves via `stock_dirs`,
        // (2) unregistered `StockLib` falls back to `stock_dirs`, (3) disabled row shadows stock.
        let stock_root = dir.path().join("stock");
        let stock_pretty = stock_root.join("StockLib.pretty");
        std::fs::create_dir_all(&stock_pretty).unwrap();
        std::fs::write(
            stock_pretty.join("Y.kicad_mod"),
            r#"(footprint "Y" (descr "StockFresh"))"#,
        )
        .unwrap();
        let env_tbl = dir.path().join("env-fp-lib-table");
        std::fs::write(
            &env_tbl,
            r#"(fp_lib_table (lib (name "StockLib") (type "KiCad") (uri "${KICAD10_FOOTPRINT_DIR}/StockLib.pretty") (options "") (descr "StockRow")))"#,
        )
        .unwrap();
        let (ls, fs) = lookup_fp_descriptions_in_tables(
            &[env_tbl],
            dir.path(),
            &[stock_root.clone()],
            "StockLib",
            "Y",
        );
        assert_eq!(ls.as_deref(), Some("StockRow"));
        assert_eq!(fs.as_deref(), Some("StockFresh"));

        // Unregistered library falls back to stock_dirs.
        let (lu, fu) = lookup_fp_descriptions_in_tables(
            &[],
            dir.path(),
            &[stock_root.clone()],
            "StockLib",
            "Y",
        );
        assert_eq!(lu, None);
        assert_eq!(fu.as_deref(), Some("StockFresh"));

        // Disabled registered row shadows stock_dirs.
        let dis_tbl = dir.path().join("dis-fp-lib-table");
        std::fs::write(
            &dis_tbl,
            r#"(fp_lib_table (lib (name "StockLib") (type "KiCad") (uri "${KICAD10_FOOTPRINT_DIR}/StockLib.pretty") (options "") (descr "DisRow") (disabled)))"#,
        )
        .unwrap();
        let (ldis, fdis) = lookup_fp_descriptions_in_tables(
            &[dis_tbl],
            dir.path(),
            &[stock_root],
            "StockLib",
            "Y",
        );
        assert_eq!(ldis.as_deref(), Some("DisRow"));
        assert_eq!(fdis, None);
    }
}
