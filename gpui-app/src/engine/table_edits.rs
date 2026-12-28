//! Interactive table editing (`common.TableEditor.*`), matching KiCad 17.4
//! `EDIT_TABLE_TOOL_BASE` (`include/tool/edit_table_tool_base.h`, `pcb_edit_table_tool.cpp`,
//! `sch_edit_table_tool.cpp`) for both PCB and Schematic `(table ...)` items.

use super::board_edits::Batch;
use super::{Doc, KB_NONE, R, plates};
use crate::editors::library::uuid;
use crate::editors::sexpr::{Sexpr, list, num, quote};

/// Structure edit operation on a selected `(table ...)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TableOp {
    AddRowAbove,
    AddRowBelow,
    AddColBefore,
    AddColAfter,
    DeleteRow,
    DeleteCol,
    UnmergeCell,
    MergeCells { from: (usize, usize), to: (usize, usize) },
}

impl TableOp {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::AddRowAbove => "Add Row Above",
            Self::AddRowBelow => "Add Row Below",
            Self::AddColBefore => "Add Column Before",
            Self::AddColAfter => "Add Column After",
            Self::DeleteRow => "Delete Row",
            Self::DeleteCol => "Delete Column",
            Self::UnmergeCell => "Unmerge Cell",
            Self::MergeCells { .. } => "Merge Cells",
        }
    }

    pub(crate) fn format_cell_ref(row: usize, col: usize, is_pcb: bool) -> String {
        format_cell_ref(row, col, is_pcb)
    }

    pub(crate) fn column_letters(col: usize) -> String {
        column_letters(col)
    }

    pub(crate) fn parse_cell_ref(raw: &str, is_pcb: bool) -> R<(usize, usize)> {
        parse_cell_ref(raw, is_pcb)
    }

    pub(crate) fn expand_merge_bounds(
        table: &Sexpr,
        from: (usize, usize),
        to: (usize, usize),
    ) -> R<(usize, usize, usize, usize)> {
        expand_merge_bounds(table, from, to)
    }

    pub(crate) fn default_merge_range(
        table: &Sexpr,
        cursor: Option<[f64; 2]>,
    ) -> R<((usize, usize), (usize, usize), usize, usize)> {
        default_merge_range(table, cursor)
    }

    pub(crate) fn extract_edit_data(
        table: &Sexpr,
    ) -> R<(Vec<(usize, usize, usize, String)>, Vec<f64>, Vec<f64>)> {
        extract_table_edit_data(table)
    }

    pub(crate) fn plan_edit_table(
        table: &Sexpr,
        is_pcb: bool,
        cell_texts: &[(usize, String)],
        col_widths: &[f64],
        row_heights: &[f64],
    ) -> R<Option<(Sexpr, usize, usize, usize)>> {
        plan_edit_table(table, is_pcb, cell_texts, col_widths, row_heights)
    }
}

/// Outcome of a pure table structure edit.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TableEditOutcome {
    Updated(Sexpr),
    /// Deleting the last remaining row or column deletes the table itself
    /// (`edit_table_tool_base.h:379, 464`).
    DeleteTable,
}

fn table_cols(table: &Sexpr) -> usize {
    table
        .get("column_count")
        .and_then(|c| c.num(0))
        .map_or(1, |c| (c as usize).max(1))
}

fn table_cells(table: &Sexpr) -> Vec<&Sexpr> {
    table
        .get("cells")
        .map(|c| c.all("table_cell").collect())
        .unwrap_or_default()
}

fn cell_span(cell: &Sexpr) -> (usize, usize) {
    let Some(s) = cell.get("span") else { return (1, 1) };
    let w = s.num(0).unwrap_or(1.0).max(0.0) as usize;
    let h = s.num(1).unwrap_or(1.0).max(0.0) as usize;
    (w, h)
}

fn is_covered(cell: &Sexpr) -> bool {
    let (w, h) = cell_span(cell);
    w == 0 || h == 0
}

fn set_span(cell: &mut Sexpr, w: usize, h: usize) {
    if w == 1 && h == 1 {
        cell.items_mut().retain(|n| n.key() != "span");
    } else {
        cell.set(list("span", [num(w as f64), num(h as f64)]));
    }
    cell.items_mut().retain(|n| n.key() != "render_cache");
}

/// Index of the cell text atom inside `(table_cell [locked] <text> ...)`:
/// a bare `locked` atom (not quoted `"locked"`) sits at index 1 ahead of the text
/// (`pcb_io_kicad_sexpr_parser.cpp:5014-5048`).
fn cell_text_index(cell: &Sexpr) -> usize {
    if matches!(cell.items().get(1), Some(Sexpr::Atom(a)) if a == "locked") {
        2
    } else {
        1
    }
}

fn cell_text(cell: &Sexpr) -> String {
    let idx = cell_text_index(cell);
    cell.items().get(idx).map(|n| n.text()).unwrap_or_default()
}

fn set_cell_text(cell: &mut Sexpr, text: &str) {
    let idx = cell_text_index(cell);
    if let Some(slot) = cell.items_mut().get_mut(idx)
        && matches!(slot, Sexpr::Atom(_))
    {
        *slot = quote(text);
    }
    cell.items_mut().retain(|n| n.key() != "render_cache");
}

fn copy_cell_blank(src: &Sexpr, covered: bool) -> Sexpr {
    let mut cell = src.clone();
    set_cell_text(&mut cell, "");
    if cell.get("uuid").is_some() {
        cell.set(list("uuid", [uuid()]));
    }
    if covered {
        set_span(&mut cell, 0, 0);
    } else {
        set_span(&mut cell, 1, 1);
    }
    cell.items_mut().retain(|n| n.key() != "render_cache");
    cell
}

fn read_sizes(table: &Sexpr, key: &str) -> R<Vec<f64>> {
    let s = table.get(key).ok_or("Missing table sizes")?;
    let mut out = Vec::with_capacity(s.items().len().saturating_sub(1));
    for i in 0..s.items().len().saturating_sub(1) {
        let v = s.num(i).ok_or("Invalid table size")?;
        if v <= 0.0 {
            return Err("Invalid table size".into());
        }
        out.push(v);
    }
    if out.is_empty() {
        return Err("Missing table sizes".into());
    }
    Ok(out)
}

/// Resolve which `(row, col)` cell of `table` contains `cursor` (handling rotated tables).
pub(crate) fn cell_at_cursor(table: &Sexpr, cursor: Option<[f64; 2]>) -> Option<(usize, usize)> {
    let p = cursor?;
    let bx = plates::table_box(table)?;
    let dx = p[0] - bx.origin[0];
    let dy = p[1] - bx.origin[1];
    let (sin, cos) = bx.angle.to_radians().sin_cos();
    let lx = cos * dx - sin * dy;
    let ly = sin * dx + cos * dy;
    if lx < 0.0 || ly < 0.0 {
        return None;
    }
    let mut x = 0.0;
    let mut col = None;
    for (c, &w) in bx.widths.iter().enumerate() {
        if lx <= x + w {
            col = Some(c);
            break;
        }
        x += w;
    }
    let mut y = 0.0;
    let mut row = None;
    for (r, &h) in bx.heights.iter().enumerate() {
        if ly <= y + h {
            row = Some(r);
            break;
        }
        y += h;
    }
    Some((row?, col?))
}

/// Find the owning `(r0, c0, w, h)` merged cell covering `(row, col)`, if any.
fn owner_of(cells: &[&Sexpr], rows: usize, cols: usize, row: usize, col: usize) -> Option<(usize, usize, usize, usize)> {
    for r in 0..rows {
        for c in 0..cols {
            let (w, h) = cell_span(cells[r * cols + c]);
            if w > 0 && h > 0 && row >= r && row < r + h && col >= c && col < c + w {
                return Some((r, c, w, h));
            }
        }
    }
    None
}

fn replace_cells_and_sizes(
    table: &mut Sexpr,
    old_box: Option<crate::editors::corners::TableBox>,
    new_cols: usize,
    new_widths: &[f64],
    new_heights: &[f64],
    new_cells: Vec<Sexpr>,
) -> R<()> {
    table.set(list("column_count", [num(new_cols as f64)]));
    table.set(list("cells", new_cells));
    if let Some(bx) = old_box {
        // Restore the table's original visual origin/angle before normalizing (`edit_table_tool_base.h:380-412`,
        // `sch_table.cpp:216-221`) so deleting row 0 / col 0 keeps the table anchored in place.
        if let Some(first) = table
            .get_mut("cells")
            .and_then(|c| c.items_mut().iter_mut().find(|n| n.key() == "table_cell"))
            && first.get("at").is_some()
        {
            first.set(list("at", [num(bx.origin[0]), num(bx.origin[1]), num(bx.angle)]));
            table.set(list("column_widths", new_widths.iter().map(|&v| num(v))));
            table.set(list("row_heights", new_heights.iter().map(|&v| num(v))));
            return plates::layout_table(table, None);
        }
        return plates::write_table_box(
            table,
            &crate::editors::corners::TableBox {
                origin: bx.origin,
                angle: bx.angle,
                widths: new_widths.to_vec(),
                heights: new_heights.to_vec(),
            },
        );
    }
    table.set(list("column_widths", new_widths.iter().map(|&v| num(v))));
    table.set(list("row_heights", new_heights.iter().map(|&v| num(v))));
    plates::layout_table(table, None)
}

/// Pure planner for `common.TableEditor.{addRowAbove,addRowBelow,addColBefore,addColAfter,deleteRows,deleteColumns,unmergeCell}`.
pub(crate) fn plan_table_edit(table: &Sexpr, op: TableOp, cursor: Option<[f64; 2]>) -> R<TableEditOutcome> {
    if table.key() != "table" {
        return Err("Cannot edit the structure of a generated table".into());
    }
    let cols = table_cols(table);
    let widths = read_sizes(table, "column_widths")?;
    let heights = read_sizes(table, "row_heights")?;
    let all = table_cells(table);
    let rows = heights.len();
    if widths.len() != cols || all.len() != rows.saturating_mul(cols) {
        return Err("Table dimensions do not match its cells".into());
    }

    let old_box = plates::table_box(table);
    let hit = cell_at_cursor(table, cursor);

    match op {
        TableOp::AddRowAbove | TableOp::AddRowBelow => {
            let below = op == TableOp::AddRowBelow;
            let ref_row = hit.map(|(r, _)| r).unwrap_or(if below { rows - 1 } else { 0 });
            let insert_row = if below { ref_row + 1 } else { ref_row };

            let mut grid: Vec<Vec<Sexpr>> = (0..rows)
                .map(|r| (0..cols).map(|c| all[r * cols + c].clone()).collect())
                .collect();

            // Determine which columns are covered by a merged cell spanning across `insert_row`.
            let mut covered_cols = vec![false; cols];
            for r in 0..rows {
                for c in 0..cols {
                    let (w, h) = cell_span(&grid[r][c]);
                    if w > 0 && h > 1 && r < insert_row && r + h > insert_row {
                        set_span(&mut grid[r][c], w, h + 1);
                        for cc in c..(c + w).min(cols) {
                            covered_cols[cc] = true;
                        }
                    }
                }
            }

            let mut new_row = Vec::with_capacity(cols);
            for c in 0..cols {
                let style_src = if is_covered(all[ref_row * cols + c]) {
                    owner_of(&all, rows, cols, ref_row, c)
                        .map(|(r0, c0, _, _)| all[r0 * cols + c0])
                        .unwrap_or(all[ref_row * cols + c])
                } else {
                    all[ref_row * cols + c]
                };
                new_row.push(copy_cell_blank(style_src, covered_cols[c]));
            }

            grid.insert(insert_row, new_row);
            let mut new_heights = heights;
            new_heights.insert(insert_row, new_heights[ref_row]);

            let mut out = table.clone();
            replace_cells_and_sizes(&mut out, old_box, cols, &widths, &new_heights, grid.into_iter().flatten().collect())?;
            Ok(TableEditOutcome::Updated(out))
        }

        TableOp::AddColBefore | TableOp::AddColAfter => {
            let after = op == TableOp::AddColAfter;
            let ref_col = hit.map(|(_, c)| c).unwrap_or(if after { cols - 1 } else { 0 });
            let insert_col = if after { ref_col + 1 } else { ref_col };

            let mut grid: Vec<Vec<Sexpr>> = (0..rows)
                .map(|r| (0..cols).map(|c| all[r * cols + c].clone()).collect())
                .collect();

            let mut covered_rows = vec![false; rows];
            for r in 0..rows {
                for c in 0..cols {
                    let (w, h) = cell_span(&grid[r][c]);
                    if w > 1 && h > 0 && c < insert_col && c + w > insert_col {
                        set_span(&mut grid[r][c], w + 1, h);
                        for rr in r..(r + h).min(rows) {
                            covered_rows[rr] = true;
                        }
                    }
                }
            }

            for r in 0..rows {
                let style_src = if is_covered(all[r * cols + ref_col]) {
                    owner_of(&all, rows, cols, r, ref_col)
                        .map(|(r0, c0, _, _)| all[r0 * cols + c0])
                        .unwrap_or(all[r * cols + ref_col])
                } else {
                    all[r * cols + ref_col]
                };
                grid[r].insert(insert_col, copy_cell_blank(style_src, covered_rows[r]));
            }

            let mut new_widths = widths;
            new_widths.insert(insert_col, new_widths[ref_col]);

            let mut out = table.clone();
            replace_cells_and_sizes(
                &mut out,
                old_box,
                cols + 1,
                &new_widths,
                &heights,
                grid.into_iter().flatten().collect(),
            )?;
            Ok(TableEditOutcome::Updated(out))
        }

        TableOp::DeleteRow => {
            let Some((del_row, _)) = hit else {
                return Err("Delete Row: point at a cell in the table".into());
            };
            if rows <= 1 {
                return Ok(TableEditOutcome::DeleteTable);
            }
            let mut grid: Vec<Vec<Sexpr>> = (0..rows)
                .map(|r| (0..cols).map(|c| all[r * cols + c].clone()).collect())
                .collect();

            // Adjust any merged cell intersecting `del_row`.
            for r in 0..rows {
                for c in 0..cols {
                    let (w, h) = cell_span(&grid[r][c]);
                    if w > 0 && h > 1 && r <= del_row && r + h > del_row {
                        if r == del_row {
                            // Promote the top-left merged cell down into `del_row + 1`.
                            let mut promoted = grid[r][c].clone();
                            set_span(&mut promoted, w, h - 1);
                            grid[del_row + 1][c] = promoted;
                        } else {
                            set_span(&mut grid[r][c], w, h - 1);
                        }
                    }
                }
            }

            grid.remove(del_row);
            let mut new_heights = heights;
            new_heights.remove(del_row);

            let mut out = table.clone();
            replace_cells_and_sizes(&mut out, old_box, cols, &widths, &new_heights, grid.into_iter().flatten().collect())?;
            Ok(TableEditOutcome::Updated(out))
        }

        TableOp::DeleteCol => {
            let Some((_, del_col)) = hit else {
                return Err("Delete Column: point at a cell in the table".into());
            };
            if cols <= 1 {
                return Ok(TableEditOutcome::DeleteTable);
            }
            let mut grid: Vec<Vec<Sexpr>> = (0..rows)
                .map(|r| (0..cols).map(|c| all[r * cols + c].clone()).collect())
                .collect();

            for r in 0..rows {
                for c in 0..cols {
                    let (w, h) = cell_span(&grid[r][c]);
                    if w > 1 && h > 0 && c <= del_col && c + w > del_col {
                        if c == del_col {
                            let mut promoted = grid[r][c].clone();
                            set_span(&mut promoted, w - 1, h);
                            grid[r][del_col + 1] = promoted;
                        } else {
                            set_span(&mut grid[r][c], w - 1, h);
                        }
                    }
                }
            }

            for row_cells in &mut grid {
                row_cells.remove(del_col);
            }
            let mut new_widths = widths;
            new_widths.remove(del_col);

            let mut out = table.clone();
            replace_cells_and_sizes(
                &mut out,
                old_box,
                cols - 1,
                &new_widths,
                &heights,
                grid.into_iter().flatten().collect(),
            )?;
            Ok(TableEditOutcome::Updated(out))
        }

        TableOp::UnmergeCell => {
            let target = hit
                .and_then(|(r, c)| owner_of(&all, rows, cols, r, c))
                .filter(|&(_, _, w, h)| w > 1 || h > 1);
            let Some((r0, c0, w, h)) = target else {
                return Err("Unmerge Cell: point at a merged cell".into());
            };
            let mut grid: Vec<Vec<Sexpr>> = (0..rows)
                .map(|r| (0..cols).map(|c| all[r * cols + c].clone()).collect())
                .collect();
            for r in r0..(r0 + h).min(rows) {
                for c in c0..(c0 + w).min(cols) {
                    set_span(&mut grid[r][c], 1, 1);
                }
            }
            let mut out = table.clone();
            replace_cells_and_sizes(&mut out, old_box, cols, &widths, &heights, grid.into_iter().flatten().collect())?;
            Ok(TableEditOutcome::Updated(out))
        }

        TableOp::MergeCells { from, to } => {
            let (r_min, r_max, c_min, c_max) = expand_merge_bounds(table, from, to)?;
            let span_w = c_max - c_min + 1;
            let span_h = r_max - r_min + 1;

            let mut grid: Vec<Vec<Sexpr>> = (0..rows)
                .map(|r| (0..cols).map(|c| all[r * cols + c].clone()).collect())
                .collect();

            // Concatenate non-empty cell texts in row-major order joined by `\n` (reading every
            // cell including covered ones, and preserving whitespace-only cells and leading/trailing
            // spaces, matching `wxString::IsEmpty()` in `edit_table_tool_base.h:537-565`), then
            // mark covered cells `(span 0 0)`.
            let mut content = String::new();
            for r in r_min..=r_max {
                for c in c_min..=c_max {
                    let text = cell_text(&grid[r][c]);
                    if !text.is_empty() {
                        if !content.is_empty() {
                            content.push('\n');
                        }
                        content.push_str(&text);
                    }
                    set_span(&mut grid[r][c], 0, 0);
                    set_cell_text(&mut grid[r][c], "");
                }
            }
            set_span(&mut grid[r_min][c_min], span_w, span_h);
            set_cell_text(&mut grid[r_min][c_min], &content);

            let mut out = table.clone();
            replace_cells_and_sizes(
                &mut out,
                old_box,
                cols,
                &widths,
                &heights,
                grid.into_iter().flatten().collect(),
            )?;
            Ok(TableEditOutcome::Updated(out))
        }
    }
}

/// Compute the final inclusive `(r_min, r_max, c_min, c_max)` merge rectangle for `from..=to`,
/// expanding to a fixed point so any partially intersected existing merged cell is absorbed
/// (`edit_table_tool_base.h:521-531`). Returns an error if out of bounds, 1×1, or already one
/// single merged cell.
pub(crate) fn expand_merge_bounds(
    table: &Sexpr,
    from: (usize, usize),
    to: (usize, usize),
) -> R<(usize, usize, usize, usize)> {
    if table.key() != "table" {
        return Err("Cannot edit the structure of a generated table".into());
    }
    let cols = table_cols(table);
    let widths = read_sizes(table, "column_widths")?;
    let heights = read_sizes(table, "row_heights")?;
    let all = table_cells(table);
    let rows = heights.len();
    if widths.len() != cols || all.len() != rows.saturating_mul(cols) {
        return Err("Table dimensions do not match its cells".into());
    }
    if from.0 >= rows || from.1 >= cols || to.0 >= rows || to.1 >= cols {
        return Err(format!(
            "Merge Cells: cell out of range (table is {rows}×{cols})"
        ));
    }
    let mut r_min = from.0.min(to.0);
    let mut r_max = from.0.max(to.0);
    let mut c_min = from.1.min(to.1);
    let mut c_max = from.1.max(to.1);

    // Collect every merged rectangle once in O(rows * cols) so expansion is linear even on large
    // tables (`100×100`+) instead of rescanning from cell 0 per coordinate.
    let mut merged: Vec<(usize, usize, usize, usize)> = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            let (w, h) = cell_span(all[r * cols + c]);
            if w > 0 && h > 0 && (w > 1 || h > 1) {
                merged.push((r, c, w, h));
            }
        }
    }

    loop {
        let before = (r_min, r_max, c_min, c_max);
        for &(or, oc, ow, oh) in &merged {
            let or_end = (or + oh).saturating_sub(1).min(rows - 1);
            let oc_end = (oc + ow).saturating_sub(1).min(cols - 1);
            if or <= r_max && or_end >= r_min && oc <= c_max && oc_end >= c_min {
                r_min = r_min.min(or);
                r_max = r_max.max(or_end);
                c_min = c_min.min(oc);
                c_max = c_max.max(oc_end);
            }
        }
        if (r_min, r_max, c_min, c_max) == before {
            break;
        }
    }

    let span_w = c_max - c_min + 1;
    let span_h = r_max - r_min + 1;
    if span_w == 1 && span_h == 1 {
        return Err("Merge Cells: select at least two cells".into());
    }
    if merged.contains(&(r_min, c_min, span_w, span_h)) {
        return Err("Merge Cells: those cells are already merged".into());
    }
    Ok((r_min, r_max, c_min, c_max))
}

/// Format a 0-based `(row, col)` cell coordinate in KiCad's `${ADDR}` notation
/// (`A1` on PCB, `A0` on Schematic).
pub(crate) fn format_cell_ref(row: usize, col: usize, is_pcb: bool) -> String {
    format!("{}{}", column_letters(col), row + usize::from(is_pcb))
}

/// Parse a cell address like `A1` (PCB, 1-based row) or `A0` (Schematic, 0-based row)
/// into 0-based `(row, col)`.
pub(crate) fn parse_cell_ref(raw: &str, is_pcb: bool) -> R<(usize, usize)> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("Enter a cell address (e.g. A1)".into());
    }
    let split = s
        .bytes()
        .position(|b| !b.is_ascii_alphabetic())
        .unwrap_or(s.len());
    let (letters, digits) = s.split_at(split);
    if letters.is_empty() || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        let ex = if is_pcb { "A1" } else { "A0" };
        return Err(format!("Invalid cell address '{s}' (expected e.g. {ex})"));
    }
    let mut col: usize = 0;
    for b in letters.bytes() {
        let d = (b.to_ascii_uppercase() - b'A') as usize + 1;
        col = col
            .checked_mul(26)
            .and_then(|v| v.checked_add(d))
            .ok_or_else(|| format!("Column '{letters}' is too large"))?;
    }
    let col = col - 1;
    let row_num: usize = digits
        .parse()
        .map_err(|_| format!("Row '{digits}' is too large"))?;
    let row = if is_pcb {
        row_num
            .checked_sub(1)
            .ok_or_else(|| "PCB table rows start at 1 (e.g. A1)".to_owned())?
    } else {
        row_num
    };
    Ok((row, col))
}

/// Compute a default `(from, to, rows, cols)` merge range for `table` seeded from `cursor`.
pub(crate) fn default_merge_range(
    table: &Sexpr,
    cursor: Option<[f64; 2]>,
) -> R<((usize, usize), (usize, usize), usize, usize)> {
    if table.key() != "table" {
        return Err("Cannot edit the structure of a generated table".into());
    }
    let cols = table_cols(table);
    let widths = read_sizes(table, "column_widths")?;
    let heights = read_sizes(table, "row_heights")?;
    let all = table_cells(table);
    let rows = heights.len();
    if widths.len() != cols || all.len() != rows.saturating_mul(cols) {
        return Err("Table dimensions do not match its cells".into());
    }
    if rows.saturating_mul(cols) < 2 {
        return Err("Table has only one cell to merge".into());
    }
    let hit = cell_at_cursor(table, cursor).unwrap_or((0, 0));
    let (r0, c0, w, h) = owner_of(&all, rows, cols, hit.0, hit.1).unwrap_or((hit.0, hit.1, 1, 1));
    let neighbor = if c0 + w < cols {
        (r0, c0 + w)
    } else if r0 + h < rows {
        (r0 + h, c0)
    } else if c0 > 0 {
        (r0, c0 - 1)
    } else if r0 > 0 {
        (r0 - 1, c0)
    } else {
        return Err("All cells in this table are already merged".into());
    };
    let from = (r0.min(neighbor.0), c0.min(neighbor.1));
    let to = (r0.max(neighbor.0), c0.max(neighbor.1));
    Ok((from, to, rows, cols))
}

/// Extract editable `(visible_cells, column_widths, row_heights)` from a user `(table ...)`
/// for `pcbnew.TableEditor.editTable` (`pcb_edit_table_tool.cpp:90`, `sch_edit_table_tool.cpp:49`).
/// Each visible cell entry is `(flat_index, row, col, text)`.
pub(crate) fn extract_table_edit_data(
    table: &Sexpr,
) -> R<(Vec<(usize, usize, usize, String)>, Vec<f64>, Vec<f64>)> {
    if table.key() != "table" {
        return Err("Cannot edit the structure of a generated table".into());
    }
    let cols = table_cols(table);
    let widths = read_sizes(table, "column_widths")?;
    let heights = read_sizes(table, "row_heights")?;
    let all = table_cells(table);
    let rows = heights.len();
    if widths.len() != cols || all.len() != rows.saturating_mul(cols) {
        return Err("Table dimensions do not match its cells".into());
    }
    let mut visible = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            let idx = r * cols + c;
            if !is_covered(all[idx]) {
                visible.push((idx, r, c, cell_text(all[idx])));
            }
        }
    }
    Ok((visible, widths, heights))
}

/// Pure planner for `pcbnew.TableEditor.editTable`: updates cell texts (preserving bare `locked`
/// tokens and exact whitespace), column widths, and row heights, then relayouts the table.
/// Returns `Ok(None)` when nothing changed, or `Ok(Some((updated, cells, cols, rows)))`.
pub(crate) fn plan_edit_table(
    table: &Sexpr,
    is_pcb: bool,
    cell_texts: &[(usize, String)],
    col_widths: &[f64],
    row_heights: &[f64],
) -> R<Option<(Sexpr, usize, usize, usize)>> {
    if table.key() != "table" {
        return Err("Cannot edit the structure of a generated table".into());
    }
    let cols = table_cols(table);
    let old_widths = read_sizes(table, "column_widths")?;
    let old_heights = read_sizes(table, "row_heights")?;
    let all = table_cells(table);
    let rows = old_heights.len();
    if old_widths.len() != cols || all.len() != rows.saturating_mul(cols) {
        return Err("Table dimensions do not match its cells".into());
    }
    if col_widths.len() != cols || row_heights.len() != rows {
        return Err("Table dimension count mismatch".into());
    }
    for (i, &w) in col_widths.iter().enumerate() {
        if !w.is_finite() || w <= 0.0 {
            return Err(format!(
                "Column {} width must be a positive number in mm.",
                column_letters(i)
            ));
        }
    }
    let row_base = usize::from(is_pcb);
    for (i, &h) in row_heights.iter().enumerate() {
        if !h.is_finite() || h <= 0.0 {
            return Err(format!(
                "Row {} height must be a positive number in mm.",
                i + row_base
            ));
        }
    }

    let mut cells: Vec<Sexpr> = all.into_iter().cloned().collect();
    let mut changed_cells = 0usize;
    for (idx, new_text) in cell_texts {
        let cell = cells
            .get_mut(*idx)
            .ok_or_else(|| format!("Cell index {idx} out of range"))?;
        if cell_text(cell) != *new_text {
            set_cell_text(cell, new_text);
            changed_cells += 1;
        }
    }
    let changed_cols = old_widths
        .iter()
        .zip(col_widths)
        .filter(|(a, b)| num(**a) != num(**b))
        .count();
    let changed_rows = old_heights
        .iter()
        .zip(row_heights)
        .filter(|(a, b)| num(**a) != num(**b))
        .count();
    if changed_cells == 0 && changed_cols == 0 && changed_rows == 0 {
        return Ok(None);
    }

    let old_box = plates::table_box(table);
    let mut out = table.clone();
    replace_cells_and_sizes(&mut out, old_box, cols, col_widths, row_heights, cells)?;
    Ok(Some((out, changed_cells, changed_cols, changed_rows)))
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_owned()
    }
}

fn column_letters(mut col: usize) -> String {
    let mut letters = String::new();
    loop {
        letters.insert(0, char::from(b'A' + (col % 26) as u8));
        if col < 26 {
            return letters;
        }
        col = col / 26 - 1;
    }
}

/// Format any KiCad table (`table`, `drill_chart`, `stackup_table`) as RFC 4180 CSV
/// (`common.TableEditor.exportTableCSV`), expanding per-cell `${ROW}`, `${COL}`, `${ADDR}`
/// (`pcb_tablecell.cpp:189-208`, `sch_tablecell.cpp:234-248`) and document/project text
/// variables via `expand(raw, layer)` before CSV escaping.
pub(crate) fn export_table_csv_with(
    table: &Sexpr,
    is_pcb: bool,
    mut expand: impl FnMut(&str, &str) -> String,
) -> R<String> {
    if !matches!(table.key(), "table" | "drill_chart" | "stackup_table") {
        return Err("Export Table to CSV: select a table first".into());
    }
    let cols = table_cols(table);
    let all = table_cells(table);
    if all.is_empty() || all.len() % cols != 0 {
        return Err("Table dimensions do not match its cells".into());
    }
    let table_layer = table.get("layer").map(|l| l.arg(0)).unwrap_or_default();
    let rows = all.len() / cols;
    // Schematic tables index `${ROW}/${COL}/${ADDR}` from 0 (`0/0/A0`, `sch_tablecell.cpp:234-248`);
    // PCB tables index them from 1 (`1/1/A1`, `pcb_tablecell.cpp:189-208`).
    let base = usize::from(is_pcb);
    let mut out = String::new();
    for r in 0..rows {
        for c in 0..cols {
            if c > 0 {
                out.push(',');
            }
            let cell = all[r * cols + c];
            if !is_covered(cell) {
                let row_s = (r + base).to_string();
                let col_s = (c + base).to_string();
                let addr_s = format!("{}{}", column_letters(c), r + base);
                let cell_expanded = super::text_vars::expand(&cell_text(cell), &|var| match var {
                    "ROW" => Some(row_s.clone()),
                    "COL" => Some(col_s.clone()),
                    "ADDR" => Some(addr_s.clone()),
                    _ => None,
                });
                let layer = cell
                    .get("layer")
                    .map(|l| l.arg(0))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| table_layer.clone());
                let shown = expand(&cell_expanded, &layer);
                out.push_str(&csv_escape(&shown));
            }
        }
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) fn export_table_csv(table: &Sexpr) -> R<String> {
    export_table_csv_with(table, true, |s, _| s.to_owned())
}

impl Doc {
    fn single_selected_table(&self, ids: &[u64]) -> R<(super::Raw, Sexpr)> {
        if ids.len() != 1 {
            return Err("Select a single table first".into());
        }
        let raw = self.get(ids[0])?;
        if raw.parent != KB_NONE {
            return Err("Select a single table first".into());
        }
        let expr = self.expression(raw)?;
        if !matches!(expr.key(), "table" | "drill_chart" | "stackup_table") {
            return Err("Select a table first".into());
        }
        Ok((raw, expr))
    }

    pub(super) fn edit_table(&mut self, actor: &str, ids: &[u64], op: TableOp, cursor: Option<[f64; 2]>) -> R<bool> {
        let (raw, expr) = self.single_selected_table(ids)?;
        let batch = match plan_table_edit(&expr, op, cursor)? {
            TableEditOutcome::Updated(next) => Batch { put: vec![next], ..Batch::default() },
            TableEditOutcome::DeleteTable => Batch { gone: vec![raw], ..Batch::default() },
        };
        let deleted = !batch.gone.is_empty();
        self.commit_batch(actor, op.label(), batch)?;
        Ok(deleted)
    }

    pub(super) fn export_table_csv(&self, ids: &[u64], _sheet_path: Option<&str>) -> R<String> {
        let (_, expr) = self.single_selected_table(ids)?;
        let vars = std::cell::OnceCell::new();
        // Pass `None` as the 3rd arg to `spelled` so schematic `${SHEETNAME}` resolves the
        // current sheet (`text_vars.rs:116-125`), and pass each cell/table's actual layer for `${LAYER}`.
        export_table_csv_with(&expr, self.kind == super::KB_DOC_BOARD, |raw, layer| {
            self.spelled(raw, layer, None, &vars)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;

    fn sample_board_table() -> Sexpr {
        parse(
            r#"(table
                (column_count 2)
                (column_widths 10 20)
                (row_heights 5 8)
                (cells
                    (table_cell "A1" (start 0 0) (end 10 5) (uuid "c1"))
                    (table_cell "B1" (start 10 0) (end 30 5) (uuid "c2"))
                    (table_cell "A2" (start 0 5) (end 10 13) (uuid "c3"))
                    (table_cell "B2, \"quoted\"" (start 10 5) (end 30 13) (uuid "c4"))
                )
            )"#,
        )
        .unwrap()
    }

    #[test]
    fn table_add_delete_rows_cols_and_csv_export_work_on_board_and_rotated_tables() {
        let tbl = sample_board_table();
        // Cursor at (15, 7) hits row 1, col 1.
        assert_eq!(cell_at_cursor(&tbl, Some([15.0, 7.0])), Some((1, 1)));
        assert_eq!(cell_at_cursor(&tbl, Some([50.0, 7.0])), None);

        // Add row above row 1 -> 3 rows, heights [5, 8, 8], new row 1 is blank.
        let TableEditOutcome::Updated(t1) = plan_table_edit(&tbl, TableOp::AddRowAbove, Some([15.0, 7.0])).unwrap() else {
            panic!("expected updated");
        };
        assert_eq!(read_sizes(&t1, "row_heights").unwrap(), vec![5.0, 8.0, 8.0]);
        assert_eq!(table_cells(&t1).len(), 6);
        assert_eq!(table_cells(&t1)[2].arg(0), "");
        assert_eq!(table_cells(&t1)[4].arg(0), "A2");

        // Add col after col 0 -> 3 cols, widths [10, 10, 20].
        let TableEditOutcome::Updated(t2) = plan_table_edit(&tbl, TableOp::AddColAfter, Some([2.0, 2.0])).unwrap() else {
            panic!("expected updated");
        };
        assert_eq!(table_cols(&t2), 3);
        assert_eq!(read_sizes(&t2, "column_widths").unwrap(), vec![10.0, 10.0, 20.0]);
        assert_eq!(table_cells(&t2)[1].arg(0), "");
        assert_eq!(table_cells(&t2)[2].arg(0), "B1");

        // Delete row 0 preserves table origin (0, 0) on both PCB and Schematic;
        // destructive deletes refuse without a cursor hit inside the table!
        assert!(plan_table_edit(&tbl, TableOp::DeleteRow, None).is_err());
        assert!(plan_table_edit(&tbl, TableOp::DeleteCol, Some([50.0, 7.0])).is_err());
        let TableEditOutcome::Updated(t3) = plan_table_edit(&tbl, TableOp::DeleteRow, Some([2.0, 2.0])).unwrap() else {
            panic!("expected updated");
        };
        assert_eq!(read_sizes(&t3, "row_heights").unwrap(), vec![8.0]);
        assert_eq!(table_cells(&t3)[0].arg(0), "A2");
        assert_eq!(table_cells(&t3)[0].xy("start"), Some([0.0, 0.0]));
        assert!(plan_table_edit(&t3, TableOp::DeleteRow, None).is_err());
        assert_eq!(
            plan_table_edit(&t3, TableOp::DeleteRow, Some([2.0, 2.0])).unwrap(),
            TableEditOutcome::DeleteTable
        );

        // Schematic table: deleting row 0 moves A2 from (0, 5) back to (0, 0).
        let sch_tbl = parse(
            r#"(table (column_count 2) (column_widths 10 20) (row_heights 5 8)
                (cells
                    (table_cell "A1" (at 0 0 0) (size 10 5))
                    (table_cell "B1" (at 10 0 0) (size 20 5))
                    (table_cell "A2" (at 0 5 0) (size 10 8))
                    (table_cell "B2" (at 10 5 0) (size 20 8))))"#,
        )
        .unwrap();
        let TableEditOutcome::Updated(sch_after) =
            plan_table_edit(&sch_tbl, TableOp::DeleteRow, Some([2.0, 2.0])).unwrap()
        else {
            panic!("expected updated");
        };
        assert_eq!(table_cells(&sch_after)[0].arg(0), "A2");
        assert_eq!(table_cells(&sch_after)[0].xy("at"), Some([0.0, 0.0]));

        // CSV export escapes commas and quotes properly, including after variable expansion.
        assert_eq!(
            export_table_csv(&tbl).unwrap(),
            "A1,B1\nA2,\"B2, \"\"quoted\"\"\"\n"
        );
        let with_var = parse(
            r#"(table (column_count 2) (column_widths 10 10) (row_heights 5 5)
                (cells
                    (table_cell "${SHEETNAME}" (at 0 0 0) (size 10 5) (layer "F.SilkS"))
                    (table_cell "${LAYER}" (at 10 0 0) (size 10 5) (layer "F.SilkS"))
                    (table_cell "Plain" (at 0 5 0) (size 10 5) (layer "F.SilkS"))
                    (table_cell "${ROW}/${COL}/${ADDR}" (at 10 5 0) (size 10 5) (layer "F.SilkS"))))"#,
        )
        .unwrap();
        let expanded_pcb = export_table_csv_with(&with_var, true, |s, layer| {
            s.replace("${SHEETNAME}", "Power, Rail A").replace("${LAYER}", layer)
        })
        .unwrap();
        assert_eq!(expanded_pcb, "\"Power, Rail A\",F.SilkS\nPlain,2/2/B2\n");
        let expanded_sch = export_table_csv_with(&with_var, false, |s, layer| {
            s.replace("${SHEETNAME}", "Power, Rail A").replace("${LAYER}", layer)
        })
        .unwrap();
        assert_eq!(expanded_sch, "\"Power, Rail A\",F.SilkS\nPlain,1/1/B1\n");
        assert_eq!(column_letters(26), "AA");
    }

    #[test]
    fn table_edits_adjust_merged_spans_unmerge_and_block_generated_tables() {
        let merged = parse(
            r#"(table
                (column_count 2)
                (column_widths 10 10)
                (row_heights 5 5)
                (cells
                    (table_cell "TopSpan" (start 0 0) (end 10 10) (span 1 2) (uuid "c1"))
                    (table_cell "B1" (start 10 0) (end 20 5) (uuid "c2"))
                    (table_cell "" (start 0 5) (end 10 10) (span 0 0) (uuid "c3"))
                    (table_cell "B2" (start 10 5) (end 20 10) (uuid "c4"))
                )
            )"#,
        )
        .unwrap();

        // Inserting row above row 1 splits through (span 1 2) -> becomes (span 1 3) with covered cell in new row 1.
        let TableEditOutcome::Updated(grown) = plan_table_edit(&merged, TableOp::AddRowAbove, Some([15.0, 7.0])).unwrap() else {
            panic!("expected updated");
        };
        assert_eq!(cell_span(table_cells(&grown)[0]), (1, 3));
        assert!(is_covered(table_cells(&grown)[2]));
        assert!(is_covered(table_cells(&grown)[4]));

        // Deleting row 0 promotes TopSpan down to new row 0 with span (1, 1).
        let TableEditOutcome::Updated(promoted) = plan_table_edit(&merged, TableOp::DeleteRow, Some([2.0, 2.0])).unwrap() else {
            panic!("expected updated");
        };
        assert_eq!(table_cells(&promoted)[0].arg(0), "TopSpan");
        assert_eq!(cell_span(table_cells(&promoted)[0]), (1, 1));

        // Unmerge refuses on ordinary unmerged cell B2 (15,7), outside cursor, or None;
        // succeeds on covered cell A2 (2,7) by resolving its owning merge A1:A2.
        assert!(plan_table_edit(&merged, TableOp::UnmergeCell, Some([15.0, 7.0])).is_err());
        assert!(plan_table_edit(&merged, TableOp::UnmergeCell, Some([50.0, 7.0])).is_err());
        assert!(plan_table_edit(&merged, TableOp::UnmergeCell, None).is_err());
        let TableEditOutcome::Updated(split) = plan_table_edit(&merged, TableOp::UnmergeCell, Some([2.0, 7.0])).unwrap() else {
            panic!("expected updated");
        };
        assert_eq!(cell_span(table_cells(&split)[0]), (1, 1));
        assert_eq!(cell_span(table_cells(&split)[2]), (1, 1));
        assert_eq!(table_cells(&split)[0].arg(0), "TopSpan");

        // Generated tables refuse structure edits but allow CSV export.
        let drill = parse(
            r#"(drill_chart
                (column_count 2)
                (column_widths 10 10)
                (row_heights 5)
                (cells
                    (table_cell "Dia" (start 0 0) (end 10 5))
                    (table_cell "Count" (start 10 0) (end 20 5))
                )
            )"#,
        )
        .unwrap();
        assert!(plan_table_edit(&drill, TableOp::AddRowBelow, None).is_err());
        assert_eq!(export_table_csv(&drill).unwrap(), "Dia,Count\n");
    }

    #[test]
    fn table_merge_cells_concatenates_expands_overlapping_merges_and_validates_refs() {
        // Cell reference parsing & formatting: PCB is 1-based, Schematic is 0-based.
        assert_eq!(parse_cell_ref("a1", true).unwrap(), (0, 0));
        assert_eq!(parse_cell_ref("AA12", true).unwrap(), (11, 26));
        assert!(parse_cell_ref("A0", true).is_err());
        assert_eq!(parse_cell_ref("A0", false).unwrap(), (0, 0));
        assert_eq!(parse_cell_ref("B2", false).unwrap(), (2, 1));
        assert!(parse_cell_ref("1A", true).is_err());
        assert!(parse_cell_ref("A1x", true).is_err());
        assert_eq!(format_cell_ref(0, 0, true), "A1");
        assert_eq!(format_cell_ref(0, 0, false), "A0");

        // 2x2 merge concatenates non-empty texts row-major with '\n', clears covered cells,
        // and updates top-left span + geometry.
        let t = sample_board_table();
        let TableEditOutcome::Updated(m) = plan_table_edit(
            &t,
            TableOp::MergeCells { from: (0, 0), to: (1, 1) },
            None,
        )
        .unwrap()
        else {
            panic!("expected updated");
        };
        let cells = table_cells(&m);
        assert_eq!(cell_span(cells[0]), (2, 2));
        assert_eq!(cells[0].arg(0), "A1\nB1\nA2\nB2, \"quoted\"");
        for idx in 1..4 {
            assert_eq!(cell_span(cells[idx]), (0, 0));
            assert_eq!(cells[idx].arg(0), "");
        }
        // Re-merging an already merged exact rectangle is refused, as is a 1x1 selection.
        assert!(plan_table_edit(&m, TableOp::MergeCells { from: (0, 0), to: (1, 1) }, None).is_err());
        assert!(plan_table_edit(&t, TableOp::MergeCells { from: (0, 0), to: (0, 0) }, None).is_err());
        assert!(default_merge_range(&m, None).is_err());

        // Fixed-point expansion: 2x3 table where (0,1)+(0,2) are already merged (span 2 1);
        // merging (0,0)..(1,1) absorbs (0,2) and expands to the full 2x3 rectangle.
        let three_col = parse(
            r#"(table
                (column_count 3)
                (column_widths 10 10 10)
                (row_heights 5 5)
                (cells
                    (table_cell "L" (start 0 0) (end 10 5))
                    (table_cell "M" (start 10 0) (end 30 5) (span 2 1))
                    (table_cell "" (start 20 0) (end 30 5) (span 0 0))
                    (table_cell "" (start 0 5) (end 10 10))
                    (table_cell "B" (start 10 5) (end 20 10))
                    (table_cell "R" (start 20 5) (end 30 10))
                )
            )"#,
        )
        .unwrap();
        let TableEditOutcome::Updated(expanded) = plan_table_edit(
            &three_col,
            TableOp::MergeCells { from: (0, 0), to: (1, 1) },
            None,
        )
        .unwrap()
        else {
            panic!("expected updated");
        };
        let ec = table_cells(&expanded);
        assert_eq!(cell_span(ec[0]), (3, 2));
        assert_eq!(ec[0].arg(0), "L\nM\nB\nR");
        for idx in 1..6 {
            assert_eq!(cell_span(ec[idx]), (0, 0));
            assert_eq!(cell_text(ec[idx]), "");
        }

        // Bare `locked` token before text, quoted `"locked"`, bare numeric atom `001`,
        // and whitespace-only / padded text preservation (`pcb_io_kicad_sexpr_parser.cpp:5014-5048`).
        let locked_row = parse(
            r#"(table
                (column_count 4)
                (column_widths 10 10 10 10)
                (row_heights 5)
                (cells
                    (table_cell locked "A" (start 0 0) (end 10 5))
                    (table_cell "locked" (start 10 0) (end 20 5))
                    (table_cell 001 (start 20 0) (end 30 5))
                    (table_cell "  " (start 30 0) (end 40 5))
                )
            )"#,
        )
        .unwrap();
        let TableEditOutcome::Updated(lm) = plan_table_edit(
            &locked_row,
            TableOp::MergeCells { from: (0, 0), to: (0, 3) },
            None,
        )
        .unwrap()
        else {
            panic!("expected updated");
        };
        let lc = table_cells(&lm);
        assert!(matches!(lc[0].items().get(1), Some(Sexpr::Atom(a)) if a == "locked"));
        assert_eq!(cell_text(lc[0]), "A\nlocked\n001\n  ");
        assert_eq!(cell_span(lc[0]), (4, 1));
        assert_eq!(
            export_table_csv(&locked_row).unwrap(),
            "A,locked,001,  \n"
        );

        // 3x3 chained fixed-point expansion: A1:B1 and A2:A3 already merged; B1:B2 -> A1:B3.
        let chained = parse(
            r#"(table
                (column_count 3)
                (column_widths 10 10 10)
                (row_heights 5 5 5)
                (cells
                    (table_cell "A1" (start 0 0) (end 20 5) (span 2 1))
                    (table_cell "" (start 10 0) (end 20 5) (span 0 0))
                    (table_cell "C1" (start 20 0) (end 30 5))
                    (table_cell "A2" (start 0 5) (end 10 15) (span 1 2))
                    (table_cell "B2" (start 10 5) (end 20 10))
                    (table_cell "C2" (start 20 5) (end 30 10))
                    (table_cell "" (start 0 10) (end 10 15) (span 0 0))
                    (table_cell "B3" (start 10 10) (end 20 15))
                    (table_cell "C3" (start 20 10) (end 30 15))
                )
            )"#,
        )
        .unwrap();
        assert_eq!(
            expand_merge_bounds(&chained, (0, 1), (1, 1)).unwrap(),
            (0, 2, 0, 1)
        );
        let TableEditOutcome::Updated(cm) = plan_table_edit(
            &chained,
            TableOp::MergeCells { from: (0, 1), to: (1, 1) },
            None,
        )
        .unwrap()
        else {
            panic!("expected updated");
        };
        let cc = table_cells(&cm);
        assert_eq!(cell_span(cc[0]), (2, 3));
        assert_eq!(cell_text(cc[0]), "A1\nA2\nB2\nB3");
        assert_eq!(cell_span(cc[2]), (1, 1));
        assert_eq!(cell_text(cc[2]), "C1");

        // Covered cell holding text must NOT be dropped on merge (`edit_table_tool_base.h:537-565`).
        let covered_text = parse(
            r#"(table
                (column_count 3)
                (column_widths 10 10 10)
                (row_heights 5)
                (cells
                    (table_cell "A" (start 0 0) (end 20 5) (span 2 1))
                    (table_cell "hidden" (start 10 0) (end 20 5) (span 0 0))
                    (table_cell "C" (start 20 0) (end 30 5))
                )
            )"#,
        )
        .unwrap();
        let TableEditOutcome::Updated(ctm) = plan_table_edit(
            &covered_text,
            TableOp::MergeCells { from: (0, 0), to: (0, 2) },
            None,
        )
        .unwrap()
        else {
            panic!("expected updated");
        };
        assert_eq!(cell_text(table_cells(&ctm)[0]), "A\nhidden\nC");
        assert_eq!(cell_span(table_cells(&ctm)[0]), (3, 1));
    }

    #[test]
    fn table_edit_updates_cells_widths_heights_preserves_locked_and_reflows() {
        let tbl = parse(
            r#"(table
                (column_count 2)
                (column_widths 10 20)
                (row_heights 5 8)
                (cells
                    (table_cell locked "A1" (start 0 0) (end 10 5))
                    (table_cell "B1" (start 10 0) (end 30 5))
                    (table_cell "A2" (start 0 5) (end 10 13))
                    (table_cell "B2" (start 10 5) (end 30 13))
                )
            )"#,
        )
        .unwrap();
        let (vis, w, h) = extract_table_edit_data(&tbl).unwrap();
        assert_eq!(vis.len(), 4);
        assert_eq!(vis[0], (0, 0, 0, "A1".to_owned()));
        assert_eq!(w, vec![10.0, 20.0]);
        assert_eq!(h, vec![5.0, 8.0]);

        // Unchanged returns None.
        assert!(
            plan_edit_table(
                &tbl,
                true,
                &[(0, "A1".into()), (1, "B1".into()), (2, "A2".into()), (3, "B2".into())],
                &[10.0, 20.0],
                &[5.0, 8.0],
            )
            .unwrap()
            .is_none()
        );
        // Non-positive dimensions refused (with 1-based Row on PCB and 0-based Row on Schematic).
        assert!(plan_edit_table(&tbl, true, &[], &[0.0, 20.0], &[5.0, 8.0]).is_err());
        let pcb_err = plan_edit_table(&tbl, true, &[], &[10.0, 20.0], &[0.0, 8.0]).unwrap_err();
        assert!(pcb_err.contains("Row 1"), "{pcb_err}");
        let sch_err = plan_edit_table(&tbl, false, &[], &[10.0, 20.0], &[0.0, 8.0]).unwrap_err();
        assert!(sch_err.contains("Row 0"), "{sch_err}");

        // 1 nm change at 10 mm (`10.0 -> 10.000001`) must count as changed at serialization precision.
        let (_, _, nm_cw, _) = plan_edit_table(
            &tbl,
            true,
            &[(0, "A1".into()), (1, "B1".into()), (2, "A2".into()), (3, "B2".into())],
            &[10.000_001, 20.0],
            &[5.0, 8.0],
        )
        .unwrap()
        .unwrap();
        assert_eq!(nm_cw, 1);

        // Edit A1 (locked) + column A width 10 -> 15 + row 2 height 8 -> 12.
        let (next, cc, cw, ch) = plan_edit_table(
            &tbl,
            true,
            &[(0, "  New  ".into()), (1, "B1".into()), (2, "A2".into()), (3, "B2".into())],
            &[15.0, 20.0],
            &[5.0, 12.0],
        )
        .unwrap()
        .unwrap();
        assert_eq!((cc, cw, ch), (1, 1, 1));
        let cells = table_cells(&next);
        assert!(matches!(cells[0].items().get(1), Some(Sexpr::Atom(a)) if a == "locked"));
        assert_eq!(cell_text(cells[0]), "  New  ");
        assert_eq!(cells[1].xy("start"), Some([15.0, 0.0]));
        assert_eq!(cells[3].xy("end"), Some([35.0, 17.0]));
    }
}
