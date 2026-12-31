//! KiCad's Edit Vertices (`pcbnew.InteractiveEdit.editVertices`, `edit_tool.cpp:100-132,2468-2494`,
//! `vertex_editor_pane.cpp:148-255`):
//! edits the `(xy x y)` vertices of a single unlocked PCB `gr_poly` or non-teardrop `zone`
//! (outer outline and any sibling `(polygon ...)` / `(hole ...)` contours) in one undo step,
//! using exact integer nanometre (`i32`) coordinates so 1 nm digits and `i32::MIN..=i32::MAX`
//! bounds (`-2147.483648..=+2147.483647` mm) are handled without floating-point drift.
use super::*;
use crate::editors::sexpr::{self, Sexpr, atom, list};
use std::path::PathBuf;

/// One editable `(xy x y)` vertex inside a `gr_poly` or `zone`, stored in exact `i32` nanometres.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VertexEntry {
    /// Index of the contour (`0` = outer outline, `1..` = holes).
    pub contour: usize,
    /// Index of this `(xy ...)` within that contour's `(pts ...)` list (skipping key `"pts"`).
    pub pts_child_idx: usize,
    /// 1-based display index within the contour.
    pub number: usize,
    pub x_nm: i32,
    pub y_nm: i32,
}

impl VertexEntry {
    fn field_name(&self, multi_contour: bool) -> String {
        if multi_contour {
            if self.contour == 0 {
                format!("Outline V{}", self.number)
            } else {
                format!("Hole {} V{}", self.contour, self.number)
            }
        } else {
            format!("V{}", self.number)
        }
    }
}

fn is_teardrop_zone(node: &Sexpr) -> bool {
    if node.key() != "zone" {
        return false;
    }
    if node.get("attr").is_some_and(|a| {
        a.items()
            .iter()
            .skip(1)
            .any(|c| c.key() == "teardrop" || c.text() == "teardrop")
    }) {
        return true;
    }
    node.get("teardrop").is_some()
}

fn node_is_locked(node: &Sexpr) -> bool {
    node.get("locked")
        .is_some_and(|l| l.items().len() == 1 || l.arg(0) == "yes")
}

/// Format an exact `i32` nanometre coordinate as mm (trimming trailing zeros, preserving 1 nm digits).
pub(super) fn format_nm(nm: i32) -> String {
    if nm == 0 {
        return "0".to_owned();
    }
    let neg = nm < 0;
    let abs = (nm as i64).unsigned_abs();
    let whole = abs / 1_000_000;
    let frac = abs % 1_000_000;
    let sign = if neg { "-" } else { "" };
    if frac == 0 {
        format!("{sign}{whole}")
    } else {
        let frac_str = format!("{frac:06}");
        let trimmed = frac_str.trim_end_matches('0');
        format!("{sign}{whole}.{trimmed}")
    }
}

fn ends_with_ascii_mm(s: &str) -> bool {
    s.len() >= 2 && s.as_bytes()[s.len() - 2..].eq_ignore_ascii_case(b"mm")
}

/// Parse a decimal mm coordinate string directly into exact `i32` nanometres (`-2147.483648` to
/// `+2147.483647` mm inclusive), rejecting blank, non-numeric, or out-of-range inputs with zero
/// `f64` precision loss.
pub(super) fn parse_mm_to_nm(raw: &str) -> Result<i32, String> {
    let s = raw.trim();
    let s = if ends_with_ascii_mm(s) {
        s[..s.len() - 2].trim()
    } else {
        s
    };
    if s.is_empty() {
        return Err("Coordinate cannot be empty.".into());
    }
    let (neg, rest) = if let Some(r) = s.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = s.strip_prefix('+') {
        (false, r)
    } else {
        (false, s)
    };
    if rest.is_empty() {
        return Err(format!("Invalid coordinate '{raw}'."));
    }

    // Scientific notation fallback (rare in S-exprs, e.g. `1e-6`).
    if rest.contains(['e', 'E']) {
        let norm = if s.contains(',') && !s.contains('.') {
            std::borrow::Cow::Owned(s.replacen(',', ".", 1))
        } else {
            std::borrow::Cow::Borrowed(s)
        };
        let v: f64 = norm.parse().map_err(|_| format!("Invalid coordinate '{raw}'."))?;
        if !v.is_finite() {
            return Err(format!("Invalid coordinate '{raw}'."));
        }
        let nm = (v * 1_000_000.0).round() as i128;
        if !(i32::MIN as i128..=i32::MAX as i128).contains(&nm) {
            return Err(format!(
                "Coordinate '{raw}' is out of range (-2147.483648..=2147.483647 mm)."
            ));
        }
        return Ok(nm as i32);
    }

    let mut parts = rest.split(['.', ',']);
    let int_part = parts.next().unwrap_or("");
    let frac_part = parts.next();
    if parts.next().is_some() {
        return Err(format!("Invalid coordinate '{raw}'."));
    }
    if int_part.is_empty() && frac_part.is_none_or(str::is_empty) {
        return Err(format!("Invalid coordinate '{raw}'."));
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.unwrap_or("").bytes().all(|b| b.is_ascii_digit())
    {
        return Err(format!("Invalid coordinate '{raw}'."));
    }

    let whole: i128 = if int_part.is_empty() {
        0
    } else {
        int_part
            .parse::<i128>()
            .map_err(|_| format!("Coordinate '{raw}' is out of range."))?
    };
    let mut frac_nm: i128 = 0;
    if let Some(frac) = frac_part {
        let bytes = frac.as_bytes();
        let mut scale: i128 = 100_000;
        for &b in bytes.iter().take(6) {
            frac_nm += ((b - b'0') as i128) * scale;
            scale /= 10;
        }
        // Round half-up on the 7th fractional digit if present.
        if bytes.len() > 6 && bytes[6] >= b'5' {
            frac_nm += 1;
        }
    }
    let mag = whole
        .checked_mul(1_000_000)
        .and_then(|w| w.checked_add(frac_nm))
        .ok_or_else(|| format!("Coordinate '{raw}' is out of range."))?;
    let signed = if neg { -mag } else { mag };
    if !(i32::MIN as i128..=i32::MAX as i128).contains(&signed) {
        return Err(format!(
            "Coordinate '{raw}' is out of range (-2147.483648..=2147.483647 mm)."
        ));
    }
    Ok(signed as i32)
}

fn unit_word(unit: LengthUnit) -> &'static str {
    match unit {
        LengthUnit::Mm => "mm",
        LengthUnit::Mil => "mil",
        LengthUnit::In => "inches",
    }
}

/// Format a coordinate in nanometres for display in `unit`.
/// Keeps exact 1 nm decimal formatting in `mm` mode and uses `tool_options::shown` in `mil`/`in`.
pub(super) fn format_coord_in(nm: i32, unit: LengthUnit) -> String {
    match unit {
        LengthUnit::Mm => format_nm(nm),
        LengthUnit::Mil | LengthUnit::In => tool_options::shown(nm as f64 / 1_000_000.0, unit),
    }
}

/// Parse one coordinate in `unit` into exact `i32` nanometres (`-2147.483648` to `+2147.483647` mm
/// inclusive). Uses exact decimal parsing for plain `mm` values (bare in `mm` mode, or explicit
/// `mm` suffix in any unit), and KiCad's shared `engine::length_in` parser for `mil`/`in`,
/// other unit suffixes, decimal commas, and expressions.
pub(super) fn parse_coord_to_nm_in(raw: &str, unit: LengthUnit) -> Result<i32, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("Coordinate cannot be empty.".into());
    }
    if unit == LengthUnit::Mm || ends_with_ascii_mm(s) {
        match parse_mm_to_nm(s) {
            Ok(nm) => return Ok(nm),
            Err(e) if e.contains("out of range") => return Err(e),
            Err(_) => {}
        }
    }
    let mm = crate::engine::length_in(s, unit)
        .map_err(|_| format!("Invalid coordinate '{raw}'."))?;
    if !mm.is_finite() || mm.abs() > 2148.0 {
        return Err(format!(
            "Coordinate '{raw}' is out of range (-2147.483648..=2147.483647 mm)."
        ));
    }
    let nm = (mm * 1_000_000.0).round() as i128;
    if !(i32::MIN as i128..=i32::MAX as i128).contains(&nm) {
        return Err(format!(
            "Coordinate '{raw}' is out of range (-2147.483648..=2147.483647 mm)."
        ));
    }
    Ok(nm as i32)
}

fn split_xy_pair(raw: &str, unit: LengthUnit) -> Result<(&str, &str), String> {
    let trimmed = raw.trim();
    let uw = unit_word(unit);
    if trimmed.is_empty() {
        return Err(format!("Coordinate cannot be empty (expected 'x, y' in {uw})."));
    }
    let parts: Vec<&str> = if trimmed.contains(';') {
        trimmed.split(';').map(str::trim).collect()
    } else if trimmed.contains(',') {
        trimmed.split(',').map(str::trim).collect()
    } else {
        trimmed.split_whitespace().collect()
    };
    if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
        return Err(format!("Expected 'x, y' in {uw}, got '{trimmed}'."));
    }
    Ok((parts[0], parts[1]))
}

/// Parse an `"x, y"`, `"x; y"`, or `"x y"` coordinate pair in `unit` into exact `(i32, i32)`
/// nanometres (`vertex_editor_pane.cpp:219-252`). When `;` is present, split only on `;` so
/// decimal commas (`1,5mm; -0,5mm`) are preserved.
pub(super) fn parse_xy_pair_in(raw: &str, unit: LengthUnit) -> Result<(i32, i32), String> {
    let (px, py) = split_xy_pair(raw, unit)?;
    Ok((
        parse_coord_to_nm_in(px, unit)?,
        parse_coord_to_nm_in(py, unit)?,
    ))
}

/// Parse an `"x, y"` (or `"x y"`) mm coordinate pair into exact `(i32, i32)` nanometres
/// (`vertex_editor_pane.cpp:219-252`).
pub(super) fn parse_xy_pair(raw: &str) -> Result<(i32, i32), String> {
    parse_xy_pair_in(raw, LengthUnit::Mm)
}

fn xy_nm_of(pt: &Sexpr) -> Option<(i32, i32)> {
    if pt.key() != "xy" {
        return None;
    }
    let x = parse_mm_to_nm(&pt.arg(0)).ok()?;
    let y = parse_mm_to_nm(&pt.arg(1)).ok()?;
    Some((x, y))
}

/// Collect all editable `(xy x y)` vertices from a PCB `gr_poly` or non-teardrop `zone`.
/// Refuses locked items, teardrop zones, non-polygon items, and items with no `(xy ...)` vertices.
pub(super) fn extract_editable_vertices(node: &Sexpr) -> Result<Vec<VertexEntry>, String> {
    if node_is_locked(node) {
        return Err("Selected item is locked.".into());
    }
    let mut out = Vec::new();
    match node.key() {
        "gr_poly" => {
            if let Some(pts) = node.get("pts") {
                let mut num = 0usize;
                for (idx, child) in pts.items().iter().enumerate().skip(1) {
                    if let Some((x_nm, y_nm)) = xy_nm_of(child) {
                        num += 1;
                        out.push(VertexEntry {
                            contour: 0,
                            pts_child_idx: idx,
                            number: num,
                            x_nm,
                            y_nm,
                        });
                    }
                }
            }
        }
        "zone" => {
            if is_teardrop_zone(node) {
                return Err("Teardrop zones do not support Edit Vertices.".into());
            }
            let mut contour = 0usize;
            for child in node.items().iter().skip(1) {
                if matches!(child.key(), "polygon" | "hole")
                    && let Some(pts) = child.get("pts")
                {
                    let mut num = 0usize;
                    for (idx, pt) in pts.items().iter().enumerate().skip(1) {
                        if let Some((x_nm, y_nm)) = xy_nm_of(pt) {
                            num += 1;
                            out.push(VertexEntry {
                                contour,
                                pts_child_idx: idx,
                                number: num,
                                x_nm,
                                y_nm,
                            });
                        }
                    }
                    contour += 1;
                }
            }
        }
        _ => {
            return Err("Edit Vertices requires a single selected polygon or zone.".into());
        }
    }
    if out.is_empty() {
        return Err("Selected item has no editable vertices.".into());
    }
    Ok(out)
}

/// Apply updated `(x_nm, y_nm)` coordinates to `node`, returning `Ok(Some((updated_node, changed_count)))`
/// when at least one vertex moved, or `Ok(None)` when all coordinates are unchanged (preserving
/// zone fills and adding no undo step). Strips all `(filled_polygon ...)` on modified zones.
pub(super) fn apply_vertex_edits(
    node: &Sexpr,
    entries: &[VertexEntry],
    new_coords: &[(i32, i32)],
) -> Result<Option<(Sexpr, usize)>, String> {
    if entries.len() != new_coords.len() {
        return Err("Vertex count mismatch.".into());
    }
    let mut changed = 0usize;
    for (entry, &(nx, ny)) in entries.iter().zip(new_coords) {
        if entry.x_nm != nx || entry.y_nm != ny {
            changed += 1;
        }
    }
    if changed == 0 {
        return Ok(None);
    }

    let mut next = node.clone();
    match next.key() {
        "gr_poly" => {
            let pts_idx = next
                .items()
                .iter()
                .position(|n| n.key() == "pts")
                .ok_or("Polygon has no pts list.")?;
            let pts = &mut next.items_mut()[pts_idx];
            for (entry, &(nx, ny)) in entries.iter().zip(new_coords) {
                if (entry.x_nm != nx || entry.y_nm != ny)
                    && let Some(slot) = pts.items_mut().get_mut(entry.pts_child_idx)
                    && slot.key() == "xy"
                {
                    *slot = list("xy", [atom(&format_nm(nx)), atom(&format_nm(ny))]);
                }
            }
        }
        "zone" => {
            let mut contour = 0usize;
            for child in next.items_mut().iter_mut().skip(1) {
                if matches!(child.key(), "polygon" | "hole") {
                    if let Some(pts_idx) = child.items().iter().position(|n| n.key() == "pts") {
                        let pts = &mut child.items_mut()[pts_idx];
                        for (entry, &(nx, ny)) in entries.iter().zip(new_coords) {
                            if entry.contour == contour
                                && (entry.x_nm != nx || entry.y_nm != ny)
                                && let Some(slot) = pts.items_mut().get_mut(entry.pts_child_idx)
                                && slot.key() == "xy"
                            {
                                *slot = list("xy", [atom(&format_nm(nx)), atom(&format_nm(ny))]);
                            }
                        }
                    }
                    contour += 1;
                }
            }
            // Clear all stale fills across all layers on a modified zone (`m_zone->UnFill()`).
            next.items_mut().retain(|n| n.key() != "filled_polygon");
        }
        _ => return Err("Unsupported item for Edit Vertices.".into()),
    }
    Ok(Some((next, changed)))
}

/// State held by `Form` while the Edit Vertices modal is open.
#[derive(Clone, Debug, Default)]
pub(super) struct EditVerticesForm {
    pub uuid: String,
    pub is_zone: bool,
    pub mark: Option<crate::engine::Mark>,
    pub entries: Vec<VertexEntry>,
    /// Initial formatted `(x, y)` strings for each vertex row, so untouched rows (and untouched
    /// individual axes when only X or Y is edited) preserve exact original `i32` nanometres even
    /// when rounded for `mil`/`in` display.
    pub initial_xy: Vec<(String, String)>,
}

impl Form {
    pub(super) fn lay_out_edit_vertices(&mut self, mut data: EditVerticesForm) {
        let multi_contour = data.entries.iter().any(|e| e.contour > 0);
        let kind_word = if data.is_zone { "Zone" } else { "Polygon" };
        self.head(&format!(
            "{kind_word} vertices (x, y in {} — {} total)",
            unit_word(self.unit),
            data.entries.len()
        ));
        data.initial_xy.clear();
        data.initial_xy.reserve(data.entries.len());
        for entry in &data.entries {
            let sx = format_coord_in(entry.x_nm, self.unit);
            let sy = format_coord_in(entry.y_nm, self.unit);
            let shown = format!("{sx}, {sy}");
            data.initial_xy.push((sx, sy));
            self.text(&entry.field_name(multi_contour), shown);
        }
        self.edit_vertices = data;
        self.active = 1;
    }

    fn parsed_vertex_coords(&self) -> Result<Vec<(i32, i32)>, String> {
        // Vertex fields are laid out contiguously at `self.fields[1..=entries.len()]` in exact
        // `entries` order — index directly in O(N) instead of O(N^2) `self.typed(&name)` scans.
        let mut coords = Vec::with_capacity(self.edit_vertices.entries.len());
        for (i, entry) in self.edit_vertices.entries.iter().enumerate() {
            let field = self
                .fields
                .get(i + 1)
                .ok_or("Vertex field missing from form.")?;
            let Value::Text(tb) = &field.value else {
                return Err(format!("{}: expected coordinate text field.", field.name));
            };
            let (px, py) = split_xy_pair(&tb.text, self.unit)
                .map_err(|e| format!("{}: {e}", field.name))?;
            let init = self.edit_vertices.initial_xy.get(i);
            let nx = if init.is_some_and(|(ix, _)| px == ix.as_str()) {
                entry.x_nm
            } else {
                parse_coord_to_nm_in(px, self.unit)
                    .map_err(|e| format!("{}: {e}", field.name))?
            };
            let ny = if init.is_some_and(|(_, iy)| py == iy.as_str()) {
                entry.y_nm
            } else {
                parse_coord_to_nm_in(py, self.unit)
                    .map_err(|e| format!("{}: {e}", field.name))?
            };
            coords.push((nx, ny));
        }
        Ok(coords)
    }

    pub(super) fn edit_vertices_said(&self) -> Result<String, String> {
        let coords = self.parsed_vertex_coords()?;
        let changed = self
            .edit_vertices
            .entries
            .iter()
            .zip(&coords)
            .filter(|(e, (nx, ny))| e.x_nm != *nx || e.y_nm != *ny)
            .count();
        if changed == 0 {
            Ok("No vertices changed".into())
        } else {
            Ok(format!(
                "Update {} vertex{}",
                changed,
                if changed == 1 { "" } else { "es" }
            ))
        }
    }
}

fn find_item_by_uuid<'a>(tree: &'a Sexpr, uuid: &str) -> Option<&'a Sexpr> {
    tree.items().iter().skip(1).find(|n| {
        matches!(n.key(), "gr_poly" | "zone")
            && n.get("uuid").is_some_and(|u| u.arg(0) == uuid)
    })
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn open_edit_vertices(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Edit Vertices is only available on boards.".into());
        }
        let (sheet, filter) = self.picked()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        let hover_pick = sheet.tools.selection.is_empty();
        if hover_pick {
            let (tools, mut pick) = sheet.picking(filter);
            tools.asked(&mut pick);
        }
        let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
        if hover_pick {
            sheet.tools.selection.clear();
        }
        if ids.len() != 1 {
            return Err("Select a single polygon or zone to edit its vertices.".into());
        }
        let id = ids[0];
        if sheet.doc.kind(id)?.1 {
            return Err("Selected item is locked.".into());
        }
        let uuid = sheet.doc.uuid(id)?;
        let text = sheet.doc.text()?;
        let tree = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let node = find_item_by_uuid(&tree, &uuid)
            .ok_or("Edit Vertices requires a single selected polygon or zone.")?;
        let entries = extract_editable_vertices(node)?;
        let is_zone = node.key() == "zone";
        let mark = Some(sheet.doc.mark());
        let doc_path = sheet.doc.path().to_owned();
        let revision = sheet.doc.revision();

        let mut form = Form::new(Kind::EditVertices, doc_path, revision);
        form.unit = self.ui.status_bar.unit();
        form.lay_out_edit_vertices(EditVerticesForm {
            uuid,
            is_zone,
            mark,
            entries,
            initial_xy: Vec::new(),
        });
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_edit_vertices(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let coords = form.parsed_vertex_coords()?;
        let data = form.edit_vertices.clone();
        let path = form.path.clone();
        let sheet = self.board()?.0;
        if sheet.doc.path() != path {
            return Err("Another board is open now. Close this and open it again.".into());
        }
        if data.mark.is_some_and(|m| sheet.doc.mark() != m) {
            return Err("The board changed while Edit Vertices was open. Close and reopen it.".into());
        }
        let text = sheet.doc.text()?;
        let tree = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let node = find_item_by_uuid(&tree, &data.uuid)
            .ok_or("The selected polygon or zone no longer exists.")?;
        let Some((updated, changed)) = apply_vertex_edits(node, &data.entries, &coords)? else {
            self.message = Some("No vertices changed".into());
            return Ok(());
        };
        sheet.doc.rewrite("Edit Vertices", &[updated])?;
        sheet.refresh()?;
        self.message = Some(if data.is_zone {
            format!(
                "Updated {changed} zone vertex{}. Press B to refill",
                if changed == 1 { "" } else { "es" }
            )
        } else {
            format!(
                "Updated {changed} polygon vertex{}",
                if changed == 1 { "" } else { "es" }
            )
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn parse_xy_pair_checks_exact_i32_nm_bounds_and_rejects_garbage() {
        assert_eq!(parse_xy_pair("10.5, -2.25").unwrap(), (10_500_000, -2_250_000));
        assert_eq!(parse_xy_pair("0 0").unwrap(), (0, 0));
        assert_eq!(parse_xy_pair("12mm, 3.5 mm").unwrap(), (12_000_000, 3_500_000));
        // Exact i32::MIN and i32::MAX nanometre bounds pass; 1 nm beyond each fails.
        assert_eq!(parse_mm_to_nm("-2147.483648").unwrap(), i32::MIN);
        assert_eq!(parse_mm_to_nm("+2147.483647").unwrap(), i32::MAX);
        assert!(parse_mm_to_nm("-2147.483649").is_err());
        assert!(parse_mm_to_nm("2147.483648").is_err());
        // 1 nm digit preservation + sub-nm rounding (1.0000004 rounds to 1_000_000 nm == 1).
        assert_eq!(format_nm(parse_mm_to_nm("1.000001").unwrap()), "1.000001");
        assert_eq!(parse_mm_to_nm("1.000000").unwrap(), parse_mm_to_nm("1").unwrap());
        assert_eq!(parse_mm_to_nm("1.0000004").unwrap(), parse_mm_to_nm("1").unwrap());
        assert!(parse_xy_pair("").is_err());
        assert!(parse_xy_pair("abc, 1").is_err());
        assert!(parse_xy_pair("10").is_err());
        assert!(parse_xy_pair("NaN, 0").is_err());
    }

    #[test]
    fn two_layer_filled_zone_with_two_sibling_holes_preserves_fills_on_noop_and_clears_both_on_edit() {
        let zone = sexpr::parse(
            r#"(zone (net 1) (layers "F.Cu" "B.Cu") (uuid "z1")
                (polygon (pts (xy 0 0) (xy 30 0) (xy 30 30) (xy 0 30)))
                (polygon (pts (xy 1.000000 1.000001) (xy 5 1) (xy 5 5) (xy 1 5)))
                (polygon (pts (xy 10 10) (xy 15 10) (xy 15 15) (xy 10 15)))
                (filled_polygon (layer "F.Cu") (pts (xy 0 0) (xy 30 0) (xy 30 30)))
                (filled_polygon (layer "B.Cu") (pts (xy 0 0) (xy 30 0) (xy 30 30)))
            )"#,
        )
        .unwrap();

        let zverts = extract_editable_vertices(&zone).unwrap();
        assert_eq!(zverts.len(), 12);
        assert_eq!(zverts[4].contour, 1);
        assert_eq!(zverts[8].contour, 2);
        // Untouched 1 nm digit preserved exactly.
        assert_eq!(zverts[4].y_nm, 1_000_001);

        // 1. Applying unchanged coords (including 1.000000 -> 1) returns Ok(None): preserves both fills!
        let same_coords: Vec<(i32, i32)> = zverts.iter().map(|v| (v.x_nm, v.y_nm)).collect();
        assert!(apply_vertex_edits(&zone, &zverts, &same_coords).unwrap().is_none());

        // 2. Changing only a vertex of the second hole (contour 2) clears BOTH filled_polygon layers
        //    and preserves the untouched 1 nm digit on hole 1!
        let mut edited = same_coords;
        edited[8] = (11_000_000, 11_000_000);
        let (z_up, z_cnt) = apply_vertex_edits(&zone, &zverts, &edited).unwrap().unwrap();
        assert_eq!(z_cnt, 1);
        assert_eq!(z_up.all("filled_polygon").count(), 0);
        let after = extract_editable_vertices(&z_up).unwrap();
        assert_eq!((after[8].x_nm, after[8].y_nm), (11_000_000, 11_000_000));
        assert_eq!(after[4].y_nm, 1_000_001);
    }

    #[test]
    fn polygon_with_arc_preserves_arc_and_refuses_locked_or_teardrop_zones() {
        let poly = sexpr::parse(
            r#"(gr_poly (pts (xy 0 0) (xy 10 0) (arc (start 10 10) (mid 5 12) (end 0 10))) (layer "F.SilkS") (uuid "p1"))"#,
        )
        .unwrap();
        let verts = extract_editable_vertices(&poly).unwrap();
        assert_eq!(verts.len(), 2);
        let (updated, changed) =
            apply_vertex_edits(&poly, &verts, &[(0, 0), (12_500_000, 1_000_000)])
                .unwrap()
                .unwrap();
        assert_eq!(changed, 1);
        assert!(updated.get("pts").unwrap().get("arc").is_some());

        let locked = sexpr::parse(r#"(gr_poly (locked yes) (pts (xy 0 0) (xy 1 0) (xy 0 1)))"#).unwrap();
        assert!(extract_editable_vertices(&locked).is_err());

        for td in [
            r#"(zone (attr (teardrop (type padvia))) (polygon (pts (xy 0 0) (xy 1 0) (xy 0 1))))"#,
            r#"(zone (attr (teardrop (type track_end))) (polygon (pts (xy 0 0) (xy 1 0) (xy 0 1))))"#,
        ] {
            let teardrop = sexpr::parse(td).unwrap();
            assert!(extract_editable_vertices(&teardrop).is_err());
        }

        let rect = sexpr::parse(r#"(gr_rect (start 0 0) (end 10 10))"#).unwrap();
        assert!(extract_editable_vertices(&rect).is_err());
    }

    #[test]
    fn edit_vertices_honors_mm_mil_in_and_preserves_untouched_awkward_coords() {
        // Bare numbers in mil and inches convert to exact nm; explicit units, expressions, and
        // semicolon-separated decimal commas work across all three units.
        assert_eq!(
            parse_xy_pair_in("10, -20", LengthUnit::Mil).unwrap(),
            (254_000, -508_000)
        );
        assert_eq!(
            parse_xy_pair_in("0.01, -0.02", LengthUnit::In).unwrap(),
            (254_000, -508_000)
        );
        assert_eq!(
            parse_xy_pair_in("1mm + 10mil, 0.5in", LengthUnit::Mm).unwrap(),
            (1_254_000, 12_700_000)
        );
        assert_eq!(
            parse_xy_pair_in("1,5mm; -0,5mm", LengthUnit::Mil).unwrap(),
            (1_500_000, -500_000)
        );
        assert!(parse_xy_pair_in("100000000, 0", LengthUnit::Mil).is_err());

        // Exact decimal mm fast path in all three units (both `.` and `,` decimals):
        // ±1.0000025mm rounds half-up to ±1_000_003 nm, half-nm past i32 bounds is rejected,
        // and multi-byte UTF-8 inputs (valid `5µm` or invalid `−1` / `1€`) never panic.
        for unit in [LengthUnit::Mm, LengthUnit::Mil, LengthUnit::In] {
            assert_eq!(
                parse_xy_pair_in("1.0000025mm; -1.0000025mm", unit).unwrap(),
                (1_000_003, -1_000_003)
            );
            assert_eq!(
                parse_xy_pair_in("1,0000025mm; -1,0000025mm", unit).unwrap(),
                (1_000_003, -1_000_003)
            );
            assert_eq!(parse_xy_pair_in("5\u{00b5}m, 0", unit).unwrap(), (5_000, 0));
            assert!(parse_xy_pair_in("\u{2212}1, 2", unit).is_err());
            assert!(parse_xy_pair_in("1\u{20ac}, 0", unit).is_err());
            assert!(parse_coord_to_nm_in("2147.4836475mm", unit).is_err());
            assert!(parse_coord_to_nm_in("-2147.4836485mm", unit).is_err());
        }

        // Awkward 1 nm and i32::MIN/MAX coordinates opened in mil/in stay untouched when not
        // edited, and editing only Y preserves X to the exact nanometre.
        for unit in [LengthUnit::Mm, LengthUnit::Mil, LengthUnit::In] {
            let mut form = Form::new(Kind::EditVertices, PathBuf::from("b.kicad_pcb"), 1);
            form.unit = unit;
            form.lay_out_edit_vertices(EditVerticesForm {
                uuid: "p1".into(),
                is_zone: false,
                mark: None,
                entries: vec![
                    VertexEntry {
                        contour: 0,
                        pts_child_idx: 1,
                        number: 1,
                        x_nm: i32::MIN,
                        y_nm: i32::MAX,
                    },
                    VertexEntry {
                        contour: 0,
                        pts_child_idx: 2,
                        number: 2,
                        x_nm: 1_834_567,
                        y_nm: 2_945_678,
                    },
                ],
                initial_xy: Vec::new(),
            });
            assert_eq!(form.edit_vertices_said().unwrap(), "No vertices changed");
            let untouched = form.parsed_vertex_coords().unwrap();
            assert_eq!(untouched[0], (i32::MIN, i32::MAX));
            assert_eq!(untouched[1], (1_834_567, 2_945_678));

            // Edit ONLY Y on vertex 1 -> X stays exact i32::MIN!
            let init_x0 = form.edit_vertices.initial_xy[0].0.clone();
            if let Value::Text(tb) = &mut form.fields[1].value {
                tb.text = format!("{init_x0}, 0");
            }
            // Edit both axes of vertex 2.
            if let Value::Text(tb) = &mut form.fields[2].value {
                tb.text = match unit {
                    LengthUnit::Mm => "2.54, 5.08".into(),
                    LengthUnit::Mil => "100, 200".into(),
                    LengthUnit::In => "0.1, 0.2".into(),
                };
            }
            assert_eq!(form.edit_vertices_said().unwrap(), "Update 2 vertexes");
            let edited = form.parsed_vertex_coords().unwrap();
            assert_eq!(edited[0], (i32::MIN, 0));
            assert_eq!(edited[1], (2_540_000, 5_080_000));
        }
    }
}
