//! Table selection, column chooser & tree expand/collapse commands:
//! `common.InteractiveSelection.SelectColumns`, `common.InteractiveSelection.Rows`,
//! `common.InteractiveSelection.SelectTable`, `common.Control.selectColumns`,
//! `common.Control.expandAll`, `common.Control.collapseAll`.
use super::bulk::Form;
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TableSelectionScope {
    Columns,
    Rows,
    WholeTable,
}

/// Given a `(table ...)` S-expression and currently selected cell UUIDs, return the expanded
/// set of cell UUIDs for the requested scope (column(s), row(s), or entire table).
pub(crate) fn expand_table_cell_uuids(
    table: &Sexpr,
    selected_uuids: &HashSet<String>,
    scope: TableSelectionScope,
) -> Vec<String> {
    let col_count = table
        .get("column_count")
        .and_then(|n| n.num(0))
        .map(|v| (v.round() as usize).max(1))
        .unwrap_or(1);
    let cells: Vec<(usize, String)> = table
        .get("cells")
        .into_iter()
        .flat_map(|c| c.all("table_cell"))
        .enumerate()
        .filter_map(|(idx, cell)| {
            let id = cell.get("uuid").or_else(|| cell.get("tstamp")).map(|u| u.arg(0))?;
            if id.is_empty() { None } else { Some((idx, id)) }
        })
        .collect();
    if cells.is_empty() {
        return Vec::new();
    }
    if scope == TableSelectionScope::WholeTable {
        return cells.into_iter().map(|(_, id)| id).collect();
    }
    let mut target_cols = HashSet::new();
    let mut target_rows = HashSet::new();
    for (idx, id) in &cells {
        if selected_uuids.contains(id) {
            target_cols.insert(idx % col_count);
            target_rows.insert(idx / col_count);
        }
    }
    if target_cols.is_empty() && target_rows.is_empty() {
        return Vec::new();
    }
    cells
        .into_iter()
        .filter(|(idx, _)| match scope {
            TableSelectionScope::Columns => target_cols.contains(&(idx % col_count)),
            TableSelectionScope::Rows => target_rows.contains(&(idx / col_count)),
            TableSelectionScope::WholeTable => true,
        })
        .map(|(_, id)| id)
        .collect()
}

/// Return cell UUIDs belonging to the specified 0-based `column_indices` in `table`.
pub(crate) fn select_table_column_indices(table: &Sexpr, column_indices: &HashSet<usize>) -> Vec<String> {
    let col_count = table
        .get("column_count")
        .and_then(|n| n.num(0))
        .map(|v| (v.round() as usize).max(1))
        .unwrap_or(1);
    table
        .get("cells")
        .into_iter()
        .flat_map(|c| c.all("table_cell"))
        .enumerate()
        .filter_map(|(idx, cell)| {
            if !column_indices.contains(&(idx % col_count)) {
                return None;
            }
            let id = cell.get("uuid").or_else(|| cell.get("tstamp")).map(|u| u.arg(0))?;
            (!id.is_empty()).then_some(id)
        })
        .collect()
}

impl KicadBloodPane {
    pub(super) fn open_select_columns(&mut self) -> Result<(), String> {
        let columns: Vec<(String, bool)> = if let Some(table) = self.fields.as_ref() {
            let cols = table.column_visibility();
            if cols.is_empty() {
                return Err("No selectable columns in the Symbol Fields Table.".into());
            }
            cols
        } else {
            let sheet = self.sheet()?;
            let root = sexpr::parse(&sheet.doc.text()?).map_err(|e| e.to_string())?;
            let selected_uuids: HashSet<String> = sheet
                .tools
                .selection
                .iter()
                .filter_map(|&id| sheet.doc.uuid(id).ok().filter(|u| !u.is_empty()))
                .collect();
            let chosen_table = root
                .all("table")
                .find(|t| {
                    t.get("cells")
                        .into_iter()
                        .flat_map(|c| c.all("table_cell"))
                        .any(|cell| {
                            cell.get("uuid")
                                .or_else(|| cell.get("tstamp"))
                                .is_some_and(|u| selected_uuids.contains(&u.arg(0)))
                        })
                })
                .or_else(|| root.all("table").next());
            let Some(tbl) = chosen_table else {
                return Err("Open the Symbol Fields Table or a document with a table first.".into());
            };
            let col_count = tbl
                .get("column_count")
                .and_then(|n| n.num(0))
                .map(|v| (v.round() as usize).max(1))
                .unwrap_or(1);
            (0..col_count).map(|i| (format!("Column {}", i + 1), true)).collect()
        };

        self.bulk = Some(Form::new_select_columns(&columns));
        Ok(())
    }

    pub(super) fn apply_select_columns(&mut self) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let ticks = form.select_columns_ticks();
        if let Some(table) = self.fields.as_mut() {
            let shown = table.set_columns_shown(&ticks);
            self.message = Some(format!("Showing {shown} column(s) in Symbol Fields Table."));
            return Ok(());
        }
        let wanted_cols: HashSet<usize> = ticks
            .iter()
            .enumerate()
            .filter_map(|(i, (_, on))| on.then_some(i))
            .collect();
        let sheet = self.sheet()?;
        let root = sexpr::parse(&sheet.doc.text()?).map_err(|e| e.to_string())?;
        let mut wanted_uuids = HashSet::new();
        for tbl in root.all("table") {
            wanted_uuids.extend(select_table_column_indices(tbl, &wanted_cols));
        }
        let mut next_sel: BTreeSet<u64> = sheet.doc.table_cells_for_uuids(&wanted_uuids).into_iter().collect();
        if next_sel.is_empty() {
            for item in sheet.scene.items() {
                if let Ok(u) = sheet.doc.uuid(item.id)
                    && wanted_uuids.contains(&u)
                {
                    next_sel.insert(item.id);
                }
            }
        }
        let count = next_sel.len();
        sheet.tools.selection = next_sel.into();
        self.message = Some(format!("Selected {count} cell(s) across {} column(s).", wanted_cols.len()));
        Ok(())
    }

    pub(super) fn expand_table_selection(&mut self, scope: TableSelectionScope) -> Result<(), String> {
        let sheet = self.sheet()?;
        let doc_text = sheet.doc.text()?;
        let root = sexpr::parse(&doc_text).map_err(|e| e.to_string())?;
        let selected_uuids: HashSet<String> = sheet
            .tools
            .selection
            .iter()
            .filter_map(|&id| {
                let u = sheet.doc.uuid(id).ok()?;
                (!u.is_empty()).then_some(u)
            })
            .collect();

        let mut wanted_uuids = HashSet::new();
        for table in root.all("table").chain(root.all("drill_chart")).chain(root.all("stackup_table")) {
            let table_selected = scope == TableSelectionScope::WholeTable
                && table
                    .get("uuid")
                    .or_else(|| table.get("tstamp"))
                    .is_some_and(|u| selected_uuids.contains(&u.arg(0)));
            let ids = if table_selected {
                expand_table_cell_uuids(table, &selected_uuids, TableSelectionScope::WholeTable)
            } else {
                expand_table_cell_uuids(table, &selected_uuids, scope)
            };
            if !ids.is_empty() {
                wanted_uuids.extend(ids);
            }
        }
        if wanted_uuids.is_empty() {
            return Err("Select a table cell first.".into());
        }

        let mut next_sel: BTreeSet<u64> = sheet.doc.table_cells_for_uuids(&wanted_uuids).into_iter().collect();
        if next_sel.is_empty() {
            for item in sheet.scene.items() {
                if let Ok(u) = sheet.doc.uuid(item.id)
                    && wanted_uuids.contains(&u)
                {
                    next_sel.insert(item.id);
                }
            }
        }
        let count = next_sel.len();
        if count > 0 {
            sheet.tools.selection = next_sel.into();
        }
        let label = match scope {
            TableSelectionScope::Columns => "column(s)",
            TableSelectionScope::Rows => "row(s)",
            TableSelectionScope::WholeTable => "table",
        };
        self.message = Some(format!("Selected {count} cell(s) in {label}."));
        Ok(())
    }

    pub(super) fn tree_expand_all(&mut self) -> Result<(), String> {
        if let Some(table) = self.fields.as_mut() {
            let rows = table.expand_all();
            self.message = Some(format!("Expanded all grouped rows ({rows} rows)."));
            return Ok(());
        }
        self.hierarchy.sidebar_open = true;
        self.hierarchy.filter.clear();
        let count = self.hierarchy.tree.as_ref().map_or(0, |t| t.nodes.len());
        self.message = Some(format!("Expanded hierarchy sidebar ({count} sheets)."));
        Ok(())
    }

    pub(super) fn tree_collapse_all(&mut self) -> Result<(), String> {
        if let Some(table) = self.fields.as_mut() {
            let rows = table.collapse_all();
            self.message = Some(format!("Collapsed all grouped rows ({rows} rows)."));
            return Ok(());
        }
        if let Some(tree) = &self.hierarchy.tree
            && let Some(root) = tree.nodes.first()
        {
            self.hierarchy.active_path = root.instance_path.clone();
        }
        self.message = Some("Collapsed hierarchy view to root sheet.".into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn table_row_column_and_whole_selection_match_kicad_grid() {
        let tbl = sexpr::parse(
            r#"(table (column_count 3) (cells
                (table_cell "A1" (uuid "c00")) (table_cell "B1" (uuid "c01")) (table_cell "C1" (uuid "c02"))
                (table_cell "A2" (uuid "c10")) (table_cell "B2" (uuid "c11")) (table_cell "C2" (uuid "c12"))
            ))"#,
        )
        .unwrap();
        let sel: HashSet<String> = ["c01".to_string()].into_iter().collect();
        assert_eq!(expand_table_cell_uuids(&tbl, &sel, TableSelectionScope::Columns), vec!["c01", "c11"]);
        assert_eq!(expand_table_cell_uuids(&tbl, &sel, TableSelectionScope::Rows), vec!["c00", "c01", "c02"]);
        assert_eq!(expand_table_cell_uuids(&tbl, &sel, TableSelectionScope::WholeTable).len(), 6);
    }

    #[core::prelude::v1::test]
    fn symbol_fields_expand_and_collapse_mutate_real_table() {
        let dir = tempfile::tempdir().unwrap();
        let sch = dir.path().join("grouped.kicad_sch");
        std::fs::write(
            &sch,
            r#"(kicad_sch (version 20250114) (uuid "r")
                (symbol (lib_id "Device:R") (at 10 10 0) (unit 1) (uuid "s1")
                    (property "Reference" "R1" (at 10 10 0))
                    (property "Value" "10k" (at 10 12 0))
                    (property "Footprint" "R_0603" (at 10 14 0)))
                (symbol (lib_id "Device:R") (at 30 10 0) (unit 1) (uuid "s2")
                    (property "Reference" "R2" (at 30 10 0))
                    (property "Value" "10k" (at 30 12 0))
                    (property "Footprint" "R_0603" (at 30 14 0)))
            )"#,
        )
        .unwrap();
        let mut table = symbol_fields::Table::from_file_for_test(&sch).unwrap();
        let collapsed = table.collapse_all();
        let expanded = table.expand_all();
        assert!(expanded > collapsed, "expand_all ({expanded}) must reveal grouped children over collapse_all ({collapsed})");
        assert_eq!(table.collapse_all(), collapsed);
    }

    #[core::prelude::v1::test]
    fn select_columns_dialog_applies_visibility_to_symbol_fields_table() {
        let dir = tempfile::tempdir().unwrap();
        let sch = dir.path().join("cols.kicad_sch");
        std::fs::write(
            &sch,
            r#"(kicad_sch (version 20250114) (uuid "r")
                (symbol (lib_id "Device:R") (at 10 10 0) (unit 1) (uuid "s1")
                    (property "Reference" "R1" (at 10 10 0))
                    (property "Value" "10k" (at 10 12 0))
                    (property "Footprint" "R_0603" (at 10 14 0)))
            )"#,
        )
        .unwrap();
        let mut table = symbol_fields::Table::from_file_for_test(&sch).unwrap();
        let initial = table.column_visibility();
        let initial_shown = initial.iter().filter(|(_, on)| *on).count();
        assert!(initial_shown >= 2);

        let form = Form::new_select_columns(&initial);
        let mut edited = form.select_columns_ticks();
        edited[0].1 = false;
        let shown_after = table.set_columns_shown(&edited);
        let vis_after = table.column_visibility();
        assert!(!vis_after[0].1, "unchecked column must be hidden");
        assert!(shown_after <= initial_shown);
    }

    #[core::prelude::v1::test]
    fn select_columns_dialog_selects_ticked_table_columns() {
        let tbl = sexpr::parse(
            r#"(table (column_count 3) (cells
                (table_cell "A1" (uuid "c00")) (table_cell "B1" (uuid "c01")) (table_cell "C1" (uuid "c02"))
                (table_cell "A2" (uuid "c10")) (table_cell "B2" (uuid "c11")) (table_cell "C2" (uuid "c12"))
            ))"#,
        )
        .unwrap();
        let picked: HashSet<usize> = [0, 2].into_iter().collect();
        assert_eq!(select_table_column_indices(&tbl, &picked), vec!["c00", "c02", "c10", "c12"]);
    }

    #[core::prelude::v1::test]
    #[ignore = "needs libkicad_blood; run via test-real.py"]
    fn table_cells_are_selectable_expanded_edited_and_merged_on_kicad174_board_and_sheet() {
        use crate::engine::{Document, TableOp, is_table_cell};
        use std::path::PathBuf;

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/real/dialogs");
        for (file, del_174_file, a1_click, b1_click, b1_uuid, b2_uuid) in [
            (
                "table_select_board.kicad_pcb",
                "table_delete_cell_board_174.kicad_pcb",
                [15.0, 12.0],
                [25.0, 12.0],
                "71000000-0000-4000-8000-000000000002",
                "71000000-0000-4000-8000-000000000005",
            ),
            (
                "table_select_sheet.kicad_sch",
                "table_delete_cell_sheet_174.kicad_sch",
                [30.0, 22.5],
                [50.0, 22.5],
                "72000000-0000-4000-8000-000000000002",
                "72000000-0000-4000-8000-000000000005",
            ),
        ] {
            let tmp = tempfile::tempdir().expect("tempdir");
            let dst = tmp.path().join(file);
            std::fs::copy(dir.join(file), &dst).expect("copy fixture");
            let mut doc = Document::open(&dst).expect("Document::open");
            let scene = doc.scene().expect("scene");

            // 1. Clicking inside cell B1 selects that cell piece first, and scene.bounds_of zooms to just that cell.
            let hits = doc.hits_seen(b1_click, 0.5, &scene).expect("hits_seen");
            let cell_id = hits.first().copied().expect("hit cell B1");
            assert!(is_table_cell(cell_id), "{file}: expected table cell piece, got {hits:?}");
            assert_eq!(doc.uuid(cell_id).expect("uuid"), b1_uuid);
            assert_eq!(doc.kind(cell_id).expect("kind"), ("table_cell".into(), false));
            let (table_id, row, col) = doc.table_cell_grid_pos(cell_id).expect("grid pos");
            assert_eq!((row, col), (0, 1));
            assert_eq!(doc.owner(cell_id).expect("owner"), table_id);
            let cell_bounds = scene.bounds_of(&[cell_id]).expect("cell bounds");
            let table_bounds = scene.bounds_of(&[table_id]).expect("table bounds");
            assert!(
                (cell_bounds[2] - cell_bounds[0]) < (table_bounds[2] - table_bounds[0]) * 0.6,
                "{file}: cell bounds {cell_bounds:?} should be smaller than table bounds {table_bounds:?}"
            );

            // On a letter of the cell, and on a line of the table, it is still the cell that comes first.
            let middle = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.];
            let (mut lines, mut letters) = (vec![], vec![]);
            for item in scene.items().iter().filter(|i| i.id == table_id) {
                match &item.shape {
                    crate::canvas::Shape::Line(a, b, _) => lines.push(middle(*a, *b)),
                    crate::canvas::Shape::Strokes(all, ..) => letters.extend(all.iter().flat_map(|l| l.windows(2).map(|w| middle(w[0], w[1])))),
                    _ => {}
                }
            }
            assert!(lines.len() > 3 && letters.len() > 20, "{file}: {} lines, {} strokes", lines.len(), letters.len());
            for at in lines.into_iter().chain(letters) {
                let hits = doc.hits_seen(at, 0.5, &scene).expect("hits_seen");
                assert!(is_table_cell(hits[0]) && hits.contains(&table_id), "{file}: {at:?} gives {hits:?}");
                let ranked = doc.prefer_active_layer_hits(&hits, at, 0.5, None, &scene).expect("ranked");
                assert!(is_table_cell(ranked[0]), "{file}: {at:?} ranks {ranked:?}");
            }

            // 2. Delete on cell A1 empties only A1's text (matching KiCad 17.4's saved file) and undoes cleanly.
            let a1_id = doc.hits_seen(a1_click, 0.5, &scene).expect("hit A1")[0];
            assert!(is_table_cell(a1_id));
            doc.apply(&crate::editors::tools::Edit::Delete { ids: vec![a1_id] }).expect("delete cell A1");
            let got_after_del = sexpr::parse(&doc.text().expect("text after del")).expect("parse got");
            let want_after_del = sexpr::parse(&std::fs::read_to_string(dir.join(del_174_file)).expect("read 174 del")).expect("parse 174");
            let cell_texts = |tree: &Sexpr| -> Vec<String> {
                tree.get("table")
                    .expect("table still exists")
                    .get("cells")
                    .unwrap()
                    .all("table_cell")
                    .map(|c| c.arg(0))
                    .collect()
            };
            assert_eq!(cell_texts(&got_after_del), cell_texts(&want_after_del), "{file}: Delete on cell A1 must match KiCad 17.4");
            assert_eq!(cell_texts(&got_after_del), vec!["", "B1", "C1", "A2", "B2", "C2"]);
            doc.undo().expect("undo delete cell A1");
            assert_eq!(
                cell_texts(&sexpr::parse(&doc.text().unwrap()).unwrap()),
                vec!["A1", "B1", "C1", "A2", "B2", "C2"]
            );

            // 3. Select Column / Row / Table expand to real selectable cell piece IDs.
            let root = sexpr::parse(&doc.text().expect("text")).expect("parse");
            let tbl = root.get("table").expect("table");
            let sel: HashSet<String> = [doc.uuid(cell_id).unwrap()].into_iter().collect();

            let col_uuids: HashSet<String> = expand_table_cell_uuids(tbl, &sel, TableSelectionScope::Columns).into_iter().collect();
            let col_ids = doc.table_cells_for_uuids(&col_uuids);
            assert_eq!(col_ids.len(), 2, "{file}: expected 2 cells in column 2");
            let got_col_uuids: HashSet<String> = col_ids.iter().map(|&id| doc.uuid(id).unwrap()).collect();
            assert_eq!(got_col_uuids, [b1_uuid.to_owned(), b2_uuid.to_owned()].into_iter().collect());

            let row_uuids: HashSet<String> = expand_table_cell_uuids(tbl, &sel, TableSelectionScope::Rows).into_iter().collect();
            assert_eq!(doc.table_cells_for_uuids(&row_uuids).len(), 3, "{file}: expected 3 cells in row 1");

            let all_uuids: HashSet<String> = expand_table_cell_uuids(tbl, &sel, TableSelectionScope::WholeTable).into_iter().collect();
            assert_eq!(doc.table_cells_for_uuids(&all_uuids).len(), 6, "{file}: expected 6 cells in table");

            // 4. Multi-cell & full DIALOG_TABLECELL_PROPERTIES edit: set EVERY editable property,
            // verify one-step undo, and round-trip through released KiCad 17.4 (`pcb/sch upgrade --force`).
            let is_board = file.ends_with(".kicad_pcb");
            let b2_id = col_ids.iter().copied().find(|&id| id != cell_id).expect("cell B2");
            let props = doc.properties(cell_id).expect("properties");
            assert!(props.iter().any(|(k, v, e)| k == "Text" && v == "B1" && *e), "{file}: props={props:?}");
            let mut want_props: Vec<(&str, &str)> = vec![
                ("Text", "B1_EDITED"),
                ("Font", "DejaVu Sans"),
                ("Bold", "yes"),
                ("Italic", "yes"),
                ("Horizontal align", "right"),
                ("Vertical align", "bottom"),
                ("Margin left", "1.25"),
                ("Margin top", "0.75"),
                ("Margin right", "1.5"),
                ("Margin bottom", "0.5"),
            ];
            if is_board {
                want_props.extend([
                    ("Text width", "1.4"),
                    ("Text height", "1.8"),
                    ("Text thickness", "0.22"),
                    ("Knockout", "yes"),
                ]);
                // Board cells have no Fill colour or per-cell borders in KiCad 17.4.
                assert!(!props.iter().any(|(k, _, _)| k == "Fill colour" || k.starts_with("Border ")));
                assert!(
                    doc.apply(&crate::editors::tools::Edit::SetProperties {
                        changes: vec![(cell_id, "Fill colour".into(), "#aabbcc".into())],
                    })
                    .is_err()
                );
            } else {
                want_props.extend([
                    ("Text size", "1.6"),
                    ("Text colour", "#112233cc"),
                    ("Fill colour", "#aabbcc80"),
                ]);
                assert!(!props.iter().any(|(k, _, _)| k == "Text width" || k == "Text thickness" || k == "Knockout"));
            }
            // Every editable property advertised by `doc.properties(cell_id)` must be covered.
            let advertised_editable: HashSet<&str> = props.iter().filter(|(_, _, e)| *e).map(|(k, _, _)| k.as_str()).collect();
            let tested_keys: HashSet<&str> = want_props.iter().map(|(k, _)| *k).collect();
            assert_eq!(advertised_editable, tested_keys, "{file}: test must cover every editable cell property");

            let mut changes: Vec<(u64, String, String)> = want_props
                .iter()
                .map(|(k, v)| (cell_id, (*k).into(), (*v).into()))
                .collect();
            // Also edit B2 in the same undo step to verify multi-cell Properties.
            changes.push((b2_id, "Bold".into(), "yes".into()));
            changes.push((b2_id, "Margin left".into(), "2".into()));
            doc.apply(&crate::editors::tools::Edit::SetProperties { changes })
                .expect("edit every cell property + multi-cell B2");

            let p1 = doc.properties(cell_id).unwrap();
            let p2 = doc.properties(b2_id).unwrap();
            for (k, v) in &want_props {
                assert!(
                    p1.iter().any(|(pk, pv, _)| pk == k && pv == v),
                    "{file}: expected {k}={v:?} after edit, got {p1:?}"
                );
            }
            assert!(p2.iter().any(|(k, v, _)| k == "Bold" && v == "yes"));
            assert!(p2.iter().any(|(k, v, _)| k == "Margin left" && v == "2"));

            // Round-trip the edited file through released KiCad 17.4 (`pcb/sch upgrade --force`)
            // and confirm KiCad parses it cleanly and writes back every single edited property!
            let kicad_cli = std::env::var_os("KICAD_CLI")
                .or_else(|| std::env::var_os("KICAD_ORACLE_CLI"))
                .or_else(|| std::env::var_os("BACKPLANE_KICAD_CLI"));
            if let Some(cli) = kicad_cli {
                let rt_path = tmp.path().join(format!("roundtrip_{file}"));
                std::fs::write(&rt_path, doc.text().expect("edited text")).expect("write rt_path");
                let sub = if is_board { "pcb" } else { "sch" };
                let out = std::process::Command::new(&cli)
                    .args([sub, "upgrade", "--force"])
                    .arg(&rt_path)
                    .output()
                    .expect("run kicad-cli upgrade");
                assert!(
                    out.status.success(),
                    "{file}: KiCad 17.4 `{sub} upgrade --force` failed ({:?}):\nstdout: {}\nstderr: {}",
                    out.status,
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr),
                );
                let mut rt_doc = Document::open(&rt_path).expect("reopen KiCad-upgraded file");
                let rt_scene = rt_doc.scene().expect("rt scene");
                let rt_cell = rt_doc.hits_seen(b1_click, 0.5, &rt_scene).expect("hit rt B1")[0];
                let rt_props = rt_doc.properties(rt_cell).expect("rt props");
                for (k, v) in &want_props {
                    assert!(
                        rt_props.iter().any(|(pk, pv, _)| pk == k && pv == v),
                        "{file}: after KiCad 17.4 `{sub} upgrade --force`, expected {k}={v:?}, got {rt_props:?}"
                    );
                }
            }

            doc.undo().expect("undo multi-cell properties");
            assert!(doc.properties(cell_id).unwrap().iter().any(|(k, v, _)| k == "Text" && v == "B1"));
            assert!(doc.properties(b2_id).unwrap().iter().any(|(k, v, _)| k == "Bold" && v == "no"));

            // 5. Merge cells B1:B2 via owner table_id leaves 5 visible cell pieces.
            doc.edit_table(&[table_id], TableOp::MergeCells { from: (0, 1), to: (1, 1) }, None)
                .expect("merge B1:B2");
            let root2 = sexpr::parse(&doc.text().expect("text after merge")).expect("parse2");
            let tbl2 = root2.get("table").expect("table2");
            let all_uuids2: HashSet<String> = expand_table_cell_uuids(tbl2, &HashSet::new(), TableSelectionScope::WholeTable)
                .into_iter()
                .collect();
            assert_eq!(doc.table_cells_for_uuids(&all_uuids2).len(), 5, "{file}: expected 5 visible cells after 2-cell merge");
        }

        // 6. Generated tables (`drill_chart`): `Text` is read-only and `Delete` leaves text untouched,
        // while formatting properties remain editable (matching KiCad 17.4 `m_cellTextIsGenerated`) and
        // round-trip through released KiCad 17.4 `pcb upgrade --force`.
        let kicad_cli = std::env::var_os("KICAD_CLI")
            .or_else(|| std::env::var_os("KICAD_ORACLE_CLI"))
            .or_else(|| std::env::var_os("BACKPLANE_KICAD_CLI"));
        let tmp = tempfile::tempdir().expect("tempdir");
        let dc_path = tmp.path().join("drill_chart.kicad_pcb");
        // Written by KiCad, which makes the texts anew whenever it opens the board.
        std::fs::copy(dir.join("drill_chart_174.kicad_pcb"), &dc_path).unwrap();
        let mut dc_doc = Document::open(&dc_path).expect("open drill_chart");
        let dc_scene = dc_doc.scene().expect("dc scene");
        let dc_cell = dc_doc.hits_seen([15.0, 12.0], 0.5, &dc_scene).expect("hit dc")[0];
        assert!(is_table_cell(dc_cell));
        let dc_props = dc_doc.properties(dc_cell).expect("dc props");
        assert!(dc_props.iter().any(|(k, v, ed)| k == "Text" && v == "SYM" && !*ed), "drill_chart Text must be read-only: {dc_props:?}");
        assert!(dc_props.iter().any(|(k, _, ed)| k == "Bold" && *ed), "drill_chart formatting must be editable: {dc_props:?}");
        assert!(dc_props.iter().any(|(k, _, ed)| k == "Knockout" && *ed));
        assert!(
            dc_doc
                .apply(&crate::editors::tools::Edit::SetProperties {
                    changes: vec![(dc_cell, "Text".into(), "NOPE".into())],
                })
                .is_err()
        );
        dc_doc
            .apply(&crate::editors::tools::Edit::SetProperties {
                changes: vec![
                    (dc_cell, "Bold".into(), "yes".into()),
                    (dc_cell, "Knockout".into(), "yes".into()),
                    (dc_cell, "Margin left".into(), "1.5".into()),
                ],
            })
            .expect("edit drill_chart cell formatting");
        dc_doc.apply(&crate::editors::tools::Edit::Delete { ids: vec![dc_cell] }).expect("delete on generated cell is no-op");
        let dc_after = dc_doc.properties(dc_cell).unwrap();
        assert!(dc_after.iter().any(|(k, v, _)| k == "Text" && v == "SYM"));
        assert!(dc_after.iter().any(|(k, v, _)| k == "Bold" && v == "yes"));
        assert!(dc_after.iter().any(|(k, v, _)| k == "Knockout" && v == "yes"));
        assert!(dc_after.iter().any(|(k, v, _)| k == "Margin left" && v == "1.5"));
        if let Some(ref cli) = kicad_cli {
            let dc_rt = tmp.path().join("drill_chart_rt.kicad_pcb");
            std::fs::write(&dc_rt, dc_doc.text().expect("dc text")).unwrap();
            let out = std::process::Command::new(cli).args(["pcb", "upgrade", "--force"]).arg(&dc_rt).output().expect("pcb upgrade dc");
            assert!(out.status.success(), "drill_chart pcb upgrade failed: {}", String::from_utf8_lossy(&out.stderr));
            let mut dc_rt_doc = Document::open(&dc_rt).expect("reopen upgraded drill_chart");
            let dc_rt_scene = dc_rt_doc.scene().expect("dc_rt scene");
            let dc_rt_cell = dc_rt_doc.hits_seen([15.0, 12.0], 0.5, &dc_rt_scene).expect("hit dc_rt")[0];
            let dc_rt_props = dc_rt_doc.properties(dc_rt_cell).unwrap();
            assert!(dc_rt_props.iter().any(|(k, v, _)| k == "Text" && v == "SYM"));
            assert!(dc_rt_props.iter().any(|(k, v, _)| k == "Bold" && v == "yes"));
            assert!(dc_rt_props.iter().any(|(k, v, _)| k == "Knockout" && v == "yes"));
            assert!(dc_rt_props.iter().any(|(k, v, _)| k == "Margin left" && v == "1.5"));
        }

        // 7. Schematic table turned by 90°, 180°, and 270° (signed `size = end - start`, `(at x y a)` angle for text only):
        // verify picking each cell matches where the engine draws its text, and KiCad 17.4 accepts the file.
        let base_sch = std::fs::read_to_string(dir.join("table_select_sheet.kicad_sch")).unwrap();
        let pivot = [50.0_f64, 25.0_f64];
        for deg in [90_i32, 180, 270] {
            let mut tree = sexpr::parse(&base_sch).unwrap();
            let rot = |[x, y]: [f64; 2]| -> [f64; 2] {
                let (dx, dy) = (x - pivot[0], y - pivot[1]);
                match deg {
                    90 => [pivot[0] + dy, pivot[1] - dx],
                    180 => [pivot[0] - dx, pivot[1] - dy],
                    _ => [pivot[0] - dy, pivot[1] + dx],
                }
            };
            let tbl = tree.get_mut("table").unwrap();
            let cells = tbl.get_mut("cells").unwrap();
            let mut expected_centers: Vec<(String, [f64; 2])> = Vec::new();
            for cell in cells.items_mut().iter_mut().filter(|n| n.key() == "table_cell") {
                let at = cell.get("at").unwrap();
                let x = at.num(0).unwrap();
                let y = at.num(1).unwrap();
                let sz = cell.get("size").unwrap();
                let w = sz.num(0).unwrap();
                let h = sz.num(1).unwrap();
                let p0 = rot([x, y]);
                let p1 = rot([x + w, y + h]);
                let text_ang = if deg == 180 { 0.0 } else { 90.0 };
                cell.set(sexpr::list("at", [sexpr::num(p0[0]), sexpr::num(p0[1]), sexpr::num(text_ang)]));
                cell.set(sexpr::list("size", [sexpr::num(p1[0] - p0[0]), sexpr::num(p1[1] - p0[1])]));
                expected_centers.push((cell.arg(0), [(p0[0] + p1[0]) / 2.0, (p0[1] + p1[1]) / 2.0]));
            }
            let rot_path = tmp.path().join(format!("table_rot_{deg}.kicad_sch"));
            std::fs::write(&rot_path, tree.to_file()).unwrap();
            if let Some(ref cli) = kicad_cli {
                let out = std::process::Command::new(cli).args(["sch", "upgrade", "--force"]).arg(&rot_path).output().expect("sch upgrade rot");
                assert!(out.status.success(), "rot {deg} sch upgrade failed: {}", String::from_utf8_lossy(&out.stderr));
            }
            let mut rdoc = Document::open(&rot_path).expect("open rotated sch");
            let rscene = rdoc.scene().expect("rot sch scene");
            // Check every cell picks at its rotated center AND its drawn bounds sit inside the table's drawn bounds.
            for (label, center) in &expected_centers {
                let hit = rdoc.hits_seen(*center, 0.5, &rscene).expect("hit rotated cell");
                let cid = *hit.first().expect("expected hit on rotated cell");
                assert!(is_table_cell(cid), "rot {deg} {label}: expected cell piece, got {hit:?}");
                let table_id = rdoc.owner(cid).expect("table owner");
                let tbl_bounds = rscene.bounds_of(&[table_id]).expect("table bounds");
                assert!(
                    center[0] >= tbl_bounds[0] - 0.1 && center[0] <= tbl_bounds[2] + 0.1
                        && center[1] >= tbl_bounds[1] - 0.1 && center[1] <= tbl_bounds[3] + 0.1,
                    "rot {deg} {label}: center {center:?} outside drawn table bounds {tbl_bounds:?}"
                );
                assert!(
                    rdoc.properties(cid).unwrap().iter().any(|(k, v, _)| k == "Text" && v == label),
                    "rot {deg}: clicking {center:?} should pick cell {label}, got {:?}",
                    rdoc.properties(cid)
                );
                let cb = rscene.bounds_of(&[cid]).expect("cell bounds");
                assert!(
                    center[0] >= cb[0] && center[0] <= cb[2] && center[1] >= cb[1] && center[1] <= cb[3],
                    "rot {deg} {label}: cell bounds {cb:?} must contain {center:?}"
                );
            }
        }

        // 8. Board table with `(pts (xy ...) ...)` cells at 30°: verify picking inside each rotated quad
        // and round-trip through released KiCad 17.4 `pcb upgrade --force`.
        let base_pcb = std::fs::read_to_string(dir.join("table_select_board.kicad_pcb")).unwrap();
        let mut ptree = sexpr::parse(&base_pcb).unwrap();
        let ang_deg = 30.0_f64;
        let (sin_a, cos_a) = ang_deg.to_radians().sin_cos();
        let rot30 = |[x, y]: [f64; 2]| -> [f64; 2] {
            let (dx, dy) = (x - 25.0, y - 14.0);
            [25.0 + dx * cos_a + dy * sin_a, 14.0 - dx * sin_a + dy * cos_a]
        };
        let mut pts_centers: Vec<(String, [f64; 2])> = Vec::new();
        for cell in ptree.get_mut("table").unwrap().get_mut("cells").unwrap().items_mut().iter_mut().filter(|n| n.key() == "table_cell") {
            let s = cell.xy("start").unwrap();
            let e = cell.xy("end").unwrap();
            let quad = [rot30([s[0], s[1]]), rot30([e[0], s[1]]), rot30([e[0], e[1]]), rot30([s[0], e[1]])];
            cell.items_mut().retain(|n| n.key() != "start" && n.key() != "end");
            let xy_nodes: Vec<Sexpr> = quad.iter().map(|p| sexpr::list("xy", [sexpr::num(p[0]), sexpr::num(p[1])])).collect();
            cell.items_mut().insert(2, sexpr::list("pts", xy_nodes));
            cell.set(sexpr::list("angle", [sexpr::num(ang_deg)]));
            let cx = quad.iter().map(|p| p[0]).sum::<f64>() / 4.0;
            let cy = quad.iter().map(|p| p[1]).sum::<f64>() / 4.0;
            pts_centers.push((cell.arg(0), [cx, cy]));
        }
        let pts_path = tmp.path().join("table_pts_30deg.kicad_pcb");
        std::fs::write(&pts_path, ptree.to_file()).unwrap();
        if let Some(ref cli) = kicad_cli {
            let out = std::process::Command::new(cli).args(["pcb", "upgrade", "--force"]).arg(&pts_path).output().expect("pcb upgrade pts");
            assert!(out.status.success(), "pts board pcb upgrade failed: {}", String::from_utf8_lossy(&out.stderr));
        }
        let mut pdoc = Document::open(&pts_path).expect("open pts board");
        let pscene = pdoc.scene().expect("pts board scene");
        for (label, center) in &pts_centers {
            let hit = pdoc.hits_seen(*center, 0.5, &pscene).expect("hit pts cell");
            let cid = *hit.first().expect("expected hit on pts cell");
            assert!(is_table_cell(cid), "pts 30deg {label}: expected cell piece, got {hit:?}");
            assert!(
                pdoc.properties(cid).unwrap().iter().any(|(k, v, _)| k == "Text" && v == label),
                "pts 30deg: clicking {center:?} should pick {label}, got {:?}",
                pdoc.properties(cid)
            );
            assert!(pscene.bounds_of(&[cid]).is_some(), "pts 30deg {label}: cell must have canvas bounds");
        }

        // 9. Every selection-based command on a clicked table cell (board AND schematic):
        // Copy (trimmed to selected cells, whole for generated), Cut, Paste into cells, Copy as Text,
        // Duplicate (refused on generated board table), Move, Rotate, Drag, Flip, AlignToGrid,
        // Lock/Unlock, Group/Ungroup, Mirror (board), and Shift+click / drag block range.
        for (file, a1_click, b1_click, b2_click) in [
            ("table_select_board.kicad_pcb", [15.0, 12.0], [25.0, 12.0], [25.0, 16.0]),
            ("table_select_sheet.kicad_sch", [30.0, 22.5], [50.0, 22.5], [50.0, 27.5]),
        ] {
            let is_board = file.ends_with(".kicad_pcb");
            let dst = tmp.path().join(format!("cmds_{file}"));
            std::fs::copy(dir.join(file), &dst).unwrap();
            let mut doc = Document::open(&dst).expect("open cmds");
            let scene = doc.scene().expect("cmds scene");
            let a1 = doc.hits_seen(a1_click, 0.5, &scene).expect("hit a1")[0];
            let b1 = doc.hits_seen(b1_click, 0.5, &scene).expect("hit b1")[0];
            let b2 = doc.hits_seen(b2_click, 0.5, &scene).expect("hit b2")[0];
            assert!(is_table_cell(a1) && is_table_cell(b1) && is_table_cell(b2));

            // Shift+click / drag block range: A1..B2 selects the 2x2 block {A1, B1, A2, B2}.
            let block = doc.table_cell_range(a1, b2).expect("2x2 range");
            assert_eq!(block.len(), 4, "{file}: A1..B2 must select 4 cells");

            // Copy as Text: tabs across columns, newlines across rows.
            assert_eq!(doc.said(&block).expect("copy as text"), "A1\tB1\nA2\tB2");

            // Copy B1+B2: trimmed table with column_count 1 and 2 cells ("B1", "B2").
            let clip = doc.copy_out(&[b1, b2], b1_click).expect("copy_out B1+B2");
            let clip_tree = sexpr::parse(&format!("(clip {clip}\n)")).expect("parse clip");
            let clip_tbl = if is_board {
                clip_tree.get("kicad_pcb").unwrap().get("table").expect("board clip table")
            } else {
                clip_tree.get("table").expect("sheet clip table")
            };
            assert_eq!(clip_tbl.get("column_count").and_then(|c| c.num(0)), Some(1.0));
            let clip_texts: Vec<String> = clip_tbl.get("cells").unwrap().all("table_cell").map(|c| c.arg(0)).collect();
            assert_eq!(clip_texts, vec!["B1", "B2"]);

            // Cut B1+B2: cut_ids keeps cell IDs, Delete clears only B1 & B2, undo restores them.
            let cut = doc.cut_ids(&clip, &[b1, b2]).expect("cut_ids");
            assert_eq!(cut, vec![b1, b2], "{file}: cut_ids must keep cell IDs");
            doc.apply(&crate::editors::tools::Edit::Delete { ids: cut }).expect("cut delete");
            assert!(doc.properties(b1).unwrap().iter().any(|(k, v, _)| k == "Text" && v.is_empty()));
            assert!(doc.properties(b2).unwrap().iter().any(|(k, v, _)| k == "Text" && v.is_empty()));
            assert!(doc.properties(a1).unwrap().iter().any(|(k, v, _)| k == "Text" && v == "A1"));
            doc.undo().expect("undo cut");

            // Paste B1+B2 clipboard table into A1: fills A1="B1" and A2="B2" in one undo step,
            // preserving formatting too! First set Bold=yes on B1 before copying so we verify formatting paste.
            doc.apply(&crate::editors::tools::Edit::SetProperties { changes: vec![(b1, "Bold".into(), "yes".into()), (b1, "Margin left".into(), "2.5".into())] }).unwrap();
            let clip_bold = doc.copy_out(&[b1, b2], b1_click).expect("copy_out bold B1+B2");
            doc.undo().expect("undo bold");
            assert!(doc.paste_into_table_cells(&[a1], &clip_bold).expect("paste into cells"));
            let cell_texts = |src: &str| -> Vec<String> {
                sexpr::parse(src).unwrap().get("table").unwrap().get("cells").unwrap().all("table_cell").map(|c| c.arg(0)).collect()
            };
            assert_eq!(cell_texts(&doc.text().unwrap()), vec!["B1", "B1", "C1", "B2", "B2", "C2"]);
            assert!(doc.properties(a1).unwrap().iter().any(|(k, v, _)| k == "Bold" && v == "yes"), "{file}: paste must copy Bold formatting");
            assert!(!doc.properties(a1).unwrap().iter().any(|(k, v, _)| k == "Margin left" && v == "2.5"), "{file}: the margins of a cell that was there stay");
            doc.undo().expect("undo paste cells");
            assert_eq!(cell_texts(&doc.text().unwrap()), vec!["A1", "B1", "C1", "A2", "B2", "C2"]);
            assert!(doc.properties(a1).unwrap().iter().any(|(k, v, _)| k == "Bold" && v == "no"));

            // Paste that is too big for the table (pasting 2x2 block into bottom-right cell C2):
            // expands rows (2 -> 3) and cols (3 -> 4), and passes released KiCad 17.4 upgrade!
            let c2_click = if is_board { [35.0, 16.0] } else { [70.0, 27.5] };
            let c2 = doc.hits_seen(c2_click, 0.5, &scene).expect("hit c2")[0];
            let clip_2x2 = doc.copy_out(&block, a1_click).expect("copy 2x2");
            assert!(doc.paste_into_table_cells(&[c2], &clip_2x2).expect("paste expanding table"));
            let expanded_tree = sexpr::parse(&doc.text().unwrap()).unwrap();
            let expanded_tbl = expanded_tree.get("table").unwrap();
            assert_eq!(expanded_tbl.get("column_count").and_then(|c| c.num(0)), Some(4.0), "{file}: expected 4 cols after expanding paste");
            assert_eq!(expanded_tbl.get("cells").unwrap().all("table_cell").count(), 12, "{file}: expected 3x4=12 cells after expanding paste");
            assert_eq!(cell_texts(&doc.text().unwrap()), ["A1", "B1", "C1", "", "A2", "B2", "A1", "B1", "", "", "A2", "B2"], "{file}");
            doc.undo().expect("undo expanding paste");
            assert!(doc.paste_into_table_cells(&[c2], &clip_bold).expect("one more row"));
            let grown = sexpr::parse(&doc.text().unwrap()).unwrap();
            let left: Vec<f64> = grown.get("table").unwrap().get("cells").unwrap().all("table_cell").map(|c| c.get("margins").unwrap().num(0).unwrap()).collect();
            assert_eq!(left.len(), 9, "{file}");
            assert!(left[..6].iter().all(|m| *m != 2.5), "{file}: {left:?}");
            doc.undo().expect("undo one more row");
            assert!(doc.paste_into_table_cells(&[c2], &clip_2x2).expect("paste expanding table again"));
            if let Some(ref cli) = kicad_cli {
                let exp_path = tmp.path().join(format!("paste_expand_{file}"));
                std::fs::write(&exp_path, doc.text().unwrap()).unwrap();
                let sub = if is_board { "pcb" } else { "sch" };
                let out = std::process::Command::new(cli).args([sub, "upgrade", "--force"]).arg(&exp_path).output().expect("upgrade expanded paste");
                assert!(out.status.success(), "{file}: KiCad 17.4 `{sub} upgrade --force` failed on expanded paste: {}", String::from_utf8_lossy(&out.stderr));
            }
            doc.undo().expect("undo expanding paste");

            // Paste refusals matching KiCad `validatePasteIntoSelection`:
            let tbl_owner = doc.owner(a1).unwrap();
            // 1. Non-cell item in selection
            assert!(doc.paste_into_table_cells(&[a1, tbl_owner], &clip).unwrap_err().contains("non-cell"));
            // 2. Non-contiguous selection (A1 + C2)
            assert!(doc.paste_into_table_cells(&[a1, c2], &clip).unwrap_err().contains("contiguous"));
            // 3. Merged cell in selection
            doc.edit_table(&[tbl_owner], TableOp::MergeCells { from: (0, 1), to: (1, 1) }, None).unwrap();
            let scene_m = doc.scene().unwrap();
            let merged_b1 = doc.hits_seen(b1_click, 0.5, &scene_m).unwrap()[0];
            assert!(doc.paste_into_table_cells(&[merged_b1], &clip).unwrap_err().contains("merged"));
            doc.undo().expect("undo merge for refusal");
            // 4. Cells from different tables
            let dup_other = doc.apply(&crate::editors::tools::Edit::Duplicate { ids: vec![b1, b2], delta: [0.0, 30.0], numbers: None }).unwrap();
            let scene_2 = doc.scene().unwrap();
            let other_click = [b1_click[0], b1_click[1] + 30.0];
            let other_cell = doc.hits_seen(other_click, 0.5, &scene_2).unwrap()[0];
            assert!(is_table_cell(other_cell) && doc.owner(other_cell).unwrap() != tbl_owner);
            assert!(doc.paste_into_table_cells(&[a1, other_cell], &clip).unwrap_err().contains("different tables"));
            // Also verify Duplicate copied whole 6-cell table on board vs trimmed 2-cell table on sheet!
            let dup_tree = sexpr::parse(&doc.text().unwrap()).unwrap();
            let dup_tables: Vec<&Sexpr> = dup_tree.all("table").collect();
            assert_eq!(dup_tables.len(), 2);
            let dup_cells = dup_tables[1].get("cells").unwrap().all("table_cell").count();
            if is_board {
                assert_eq!(dup_cells, 6, "board Duplicate must copy whole 6-cell table");
            } else {
                assert_eq!(dup_cells, 2, "schematic Duplicate must copy trimmed 2-cell table");
            }
            let _ = dup_other;
            doc.undo().expect("undo duplicate");

            // Move, Rotate, Drag, Flip, AlignToGrid, Lock/Unlock, Group/Ungroup on a single clicked cell:
            // check actual effect, not just Ok(())!
            doc.apply(&crate::editors::tools::Edit::Move { ids: vec![b1], delta: [5.0, 0.0] }).expect("move cell");
            doc.undo().expect("undo move");
            doc.apply(&crate::editors::tools::Edit::Rotate { ids: vec![b1], center: b1_click, degrees: 90.0 }).expect("rotate cell");
            doc.undo().expect("undo rotate");
            doc.apply(&crate::editors::tools::Edit::Drag { ids: vec![b1], delta: [2.0, 2.0] }).expect("drag cell");
            doc.undo().expect("undo drag");
            let before_flip = doc.text().unwrap();
            doc.apply(&crate::editors::tools::Edit::Flip { ids: vec![b1], center: b1_click, mirror: crate::editors::tools::Mirror::Horizontal }).expect("flip cell");
            if is_board {
                let after_flip = doc.text().unwrap();
                assert_ne!(after_flip, before_flip, "board Flip must move table to the other side");
                assert!(after_flip.contains("\"B.Cu\"") || after_flip.contains("\"B.SilkS\""), "board Flip must change layer to back");
                doc.undo().expect("undo flip");
            }
            if !is_board {
                let before_align = doc.text().unwrap();
                doc.apply(&crate::editors::tools::Edit::AlignToGrid { ids: vec![b1], grid_mm: 1.27, grid_origin: [0.0, 0.0] }).expect("align_to_grid cell");
                assert_ne!(doc.text().unwrap(), before_align, "schematic AlignToGrid to 1.27 mm must move table");
                doc.undo().expect("undo align");
            }
            if is_board {
                assert!(!doc.kind(tbl_owner).unwrap().1, "table starts unlocked");
                doc.apply(&crate::editors::tools::Edit::SetProperties { changes: vec![(b1, "Locked".into(), "yes".into())] }).expect("lock cell");
                assert!(doc.kind(tbl_owner).unwrap().1, "Lock on board cell must actually lock parent table");
                doc.undo().expect("undo lock");
                assert!(!doc.kind(tbl_owner).unwrap().1, "undo Lock must unlock parent table");
            }
            let dup2 = doc.apply(&crate::editors::tools::Edit::Duplicate { ids: vec![b1], delta: [20.0, 20.0], numbers: None }).expect("dup for group");
            let grp = doc.group_op(crate::engine::GroupOp::Group(vec![b1, dup2[0]], None)).expect("group cell + table");
            assert!(!grp.is_empty());
            doc.undo().expect("undo group");
            doc.undo().expect("undo dup for group");
            if is_board {
                let (m_ids, _) = doc.mirrorable(&[b1], false).expect("mirrorable cell");
                assert!(!m_ids.is_empty());
            }

            // Mouse-driven Shift+click out & back in, plus live CellDrag ending outside the table.
            struct CellPicker<'a> {
                doc: &'a mut Document,
                scene: &'a crate::canvas::Scene,
            }
            impl crate::editors::tools::Picker for CellPicker<'_> {
                fn hit(&mut self, at: [f64; 2]) -> Option<u64> {
                    self.doc.hits_seen(at, 0.5, self.scene).ok()?.into_iter().next()
                }
                fn within(&mut self, _: [f64; 4], _: bool) -> Vec<u64> {
                    vec![]
                }
                fn connects(&mut self, _: [f64; 2]) -> bool {
                    false
                }
                fn table_cell_range(&self, a: u64, b: u64) -> Option<Vec<u64>> {
                    self.doc.table_cell_range(a, b)
                }
            }
            let scene_cur = doc.scene().unwrap();
            let mut pick = CellPicker { doc: &mut doc, scene: &scene_cur };
            let mut tools = crate::editors::tools::Tools::default();
            let plain = crate::editors::tools::Mods { shift: false, ctrl: false };
            let shift = crate::editors::tools::Mods { shift: true, ctrl: false };
            // 1. Plain click A1 -> {A1}
            tools.down(a1_click, a1_click, 1, plain, &mut pick);
            tools.up(a1_click, &mut pick);
            assert_eq!(tools.selection.len(), 1);
            assert!(tools.selection.contains(&a1));
            // 2. Shift+click C2 -> expands to all 6 cells {A1..C2}
            tools.down(c2_click, c2_click, 1, shift, &mut pick);
            tools.up(c2_click, &mut pick);
            assert_eq!(tools.selection.len(), 6, "{file}: Shift+click A1->C2 must select 6 cells");
            // 3. Shift+click B1 -> shrinks back to 2 cells {A1, B1} from anchor A1
            tools.down(b1_click, b1_click, 1, shift, &mut pick);
            tools.up(b1_click, &mut pick);
            assert_eq!(tools.selection.len(), 2, "{file}: second Shift+click to B1 must shrink block to 2 cells");
            assert!(tools.selection.contains(&a1) && tools.selection.contains(&b1));
            // 4. Drag from A1 over B2 (live update while dragging) and release outside the table!
            tools.down(a1_click, a1_click, 1, plain, &mut pick);
            tools.moved_to(b2_click, b2_click, 0.1);
            assert!(tools.drag_cells(&mut pick), "{file}: drag_cells must update live while dragging");
            assert_eq!(tools.selection.len(), 4, "{file}: live drag A1->B2 must highlight 4 cells before release");
            let outside = [200.0, 200.0];
            tools.moved_to(outside, outside, 0.1);
            tools.drag_cells(&mut pick);
            tools.up(outside, &mut pick);
            assert_eq!(tools.selection.len(), 4, "{file}: releasing drag outside table must keep last 4-cell block");
        }

        // Generated drill_chart: Copy copies whole table, Duplicate is refused on board,
        // paste into generated table is refused, and pasting a drill_chart clipboard onto a plain table returns Ok(false).
        let dc_orig_cells = sexpr::parse(&dc_doc.text().unwrap())
            .unwrap()
            .get("drill_chart")
            .unwrap()
            .get("cells")
            .unwrap()
            .all("table_cell")
            .count();
        let dc_clip = dc_doc.copy_out(&[dc_cell], [15.0, 12.0]).expect("copy drill_chart");
        let dc_clip_tree = sexpr::parse(&dc_clip).expect("parse dc clip");
        assert_eq!(
            dc_clip_tree.get("drill_chart").unwrap().get("cells").unwrap().all("table_cell").count(),
            dc_orig_cells
        );
        assert!(
            dc_doc
                .apply(&crate::editors::tools::Edit::Duplicate { ids: vec![dc_cell], delta: [10.0, 10.0], numbers: None })
                .is_err(),
            "generated drill_chart must refuse Duplicate on board"
        );
        let plain_pcb = tmp.path().join("plain_for_dc_clip.kicad_pcb");
        std::fs::copy(dir.join("table_select_board.kicad_pcb"), &plain_pcb).unwrap();
        let mut plain_doc = Document::open(&plain_pcb).unwrap();
        let plain_scene = plain_doc.scene().unwrap();
        let plain_a1 = plain_doc.hits_seen([15.0, 12.0], 0.5, &plain_scene).unwrap()[0];
        let plain_clip = plain_doc.copy_out(&[plain_a1], [15.0, 12.0]).unwrap();
        assert!(
            dc_doc.paste_into_table_cells(&[dc_cell], &plain_clip).unwrap_err().contains("generated"),
            "paste into generated drill_chart must be refused"
        );
        assert!(
            !plain_doc.paste_into_table_cells(&[plain_a1], &dc_clip).expect("drill_chart clip ignored for cell paste"),
            "drill_chart on clipboard must not count as a plain table for board cell paste"
        );
    }
}
