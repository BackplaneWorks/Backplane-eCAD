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

/// Parse a decimal mm coordinate string directly into exact `i32` nanometres (`-2147.483648` to
/// `+2147.483647` mm inclusive), rejecting blank, non-numeric, or out-of-range inputs with zero
/// `f64` precision loss.
pub(super) fn parse_mm_to_nm(raw: &str) -> Result<i32, String> {
    let s = raw.trim();
    let s = s.strip_suffix("mm").map(str::trim).unwrap_or(s);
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
        let v: f64 = s.parse().map_err(|_| format!("Invalid coordinate '{raw}'."))?;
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

    let mut parts = rest.split('.');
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

/// Parse an `"x, y"` (or `"x y"`) mm coordinate pair into exact `(i32, i32)` nanometres
/// (`vertex_editor_pane.cpp:219-252`).
pub(super) fn parse_xy_pair(raw: &str) -> Result<(i32, i32), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Coordinate cannot be empty (expected 'x, y' in mm).".into());
    }
    let parts: Vec<&str> = if trimmed.contains(',') {
        trimmed.split(',').map(str::trim).collect()
    } else {
        trimmed.split_whitespace().collect()
    };
    if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
        return Err(format!("Expected 'x, y' in mm, got '{trimmed}'."));
    }
    Ok((parse_mm_to_nm(parts[0])?, parse_mm_to_nm(parts[1])?))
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
}

impl Form {
    pub(super) fn lay_out_edit_vertices(&mut self, data: EditVerticesForm) {
        let multi_contour = data.entries.iter().any(|e| e.contour > 0);
        let kind_word = if data.is_zone { "Zone" } else { "Polygon" };
        self.head(&format!(
            "{kind_word} vertices (x, y in mm — {} total)",
            data.entries.len()
        ));
        for entry in &data.entries {
            self.text(
                &entry.field_name(multi_contour),
                format!("{}, {}", format_nm(entry.x_nm), format_nm(entry.y_nm)),
            );
        }
        self.edit_vertices = data;
        self.active = 1;
    }

    fn parsed_vertex_coords(&self) -> Result<Vec<(i32, i32)>, String> {
        // Vertex fields are laid out contiguously at `self.fields[1..=entries.len()]` in exact
        // `entries` order — index directly in O(N) instead of O(N^2) `self.typed(&name)` scans.
        let mut coords = Vec::with_capacity(self.edit_vertices.entries.len());
        for (i, _entry) in self.edit_vertices.entries.iter().enumerate() {
            let field = self
                .fields
                .get(i + 1)
                .ok_or("Vertex field missing from form.")?;
            let Value::Text(tb) = &field.value else {
                return Err(format!("{}: expected coordinate text field.", field.name));
            };
            let xy = parse_xy_pair(&tb.text).map_err(|e| format!("{}: {e}", field.name))?;
            coords.push(xy);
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
        form.lay_out_edit_vertices(EditVerticesForm {
            uuid,
            is_zone,
            mark,
            entries,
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
}
