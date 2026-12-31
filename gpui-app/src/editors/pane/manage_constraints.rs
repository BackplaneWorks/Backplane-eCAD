//! KiCad's Manage Geometric Constraints (`pcbnew.ConstraintEditor.manageConstraints`,
//! `constraint_edit_tool.cpp:839-867`, `constraint_list_view.cpp:39-106`,
//! `constraint_builder.cpp:840-874`, `pcb_constraint.cpp:44-92`).
//!
//! Lists all top-level board `(constraint ...)` nodes with their type, value, first two member
//! labels (+N for additional members), and missing-item state, allowing the user to delete
//! selected constraints in a single undo step.
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use std::collections::{BTreeSet, HashMap};

const KEEP: &str = "Keep";
const DELETE: &str = "Delete";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ManagedConstraint {
    pub uuid: String,
    pub label: String,
    pub members_summary: String,
    pub member_count: usize,
    pub missing_items: usize,
}

fn constraint_type_label(ty: &str) -> String {
    match ty {
        "parallel" => "Parallel".into(),
        "perpendicular" => "Perpendicular".into(),
        "equal_length" => "Equal Length".into(),
        "collinear" => "Collinear".into(),
        "angular_dimension" => "Angular Dimension".into(),
        "tangent" => "Tangent".into(),
        "horizontal" => "Horizontal".into(),
        "vertical" => "Vertical".into(),
        "fixed_length" => "Fixed Length".into(),
        "concentric" => "Concentric".into(),
        "equal_radius" => "Equal Radius".into(),
        "fixed_radius" => "Fixed Radius".into(),
        "arc_angle" => "Arc Angle".into(),
        "coincident" => "Coincident".into(),
        "point_on_line" => "Point on Line".into(),
        "midpoint" => "Midpoint".into(),
        "symmetric" => "Symmetric".into(),
        "fixed_position" => "Fixed Position".into(),
        other if other.is_empty() => "Constraint".into(),
        other => other.to_owned(),
    }
}

/// Format a constraint value according to `ConstraintValueIsLength` (`pcb_constraint.cpp:81-92`):
/// `fixed_length` and `fixed_radius` are lengths in the active `unit`; `angular_dimension` and
/// `arc_angle` are angles (°).
fn format_constraint_value(ty: &str, raw: &str, unit: LengthUnit) -> String {
    match ty {
        "fixed_length" | "fixed_radius" => raw
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|mm| tool_options::shown(mm, unit))
            .unwrap_or_else(|| format!("{raw} mm")),
        "angular_dimension" | "arc_angle" => format!("{raw}°"),
        _ => raw.to_owned(),
    }
}

fn shape_kind_label(key: &str) -> Option<&'static str> {
    match key {
        "gr_line" | "fp_line" => Some("Line"),
        "gr_rect" | "fp_rect" => Some("Rect"),
        "gr_circle" | "fp_circle" => Some("Circle"),
        "gr_arc" | "fp_arc" => Some("Arc"),
        "gr_poly" | "fp_poly" => Some("Poly"),
        "gr_curve" | "fp_curve" => Some("Curve"),
        "dimension" => Some("Dimension"),
        _ => None,
    }
}

fn item_label(node: &Sexpr, fp_ref: Option<&str>, kind: &str) -> String {
    let layer = node.get("layer").map(|l| l.arg(0)).unwrap_or_default();
    match (fp_ref, layer.is_empty()) {
        (Some(r), false) => format!("{r}.{kind} ({layer})"),
        (Some(r), true) => format!("{r}.{kind}"),
        (None, false) => format!("{kind} ({layer})"),
        (None, true) => kind.to_owned(),
    }
}

/// Candidate member description + whether the item is a rectangle (so `vertex N` renders as
/// `corner N+1` per `pcb_constraint.cpp:427-436`).
struct MemberCandidate {
    label: String,
    is_rect: bool,
}

fn format_member_anchor(member: &Sexpr, is_rect: bool) -> String {
    let anchor = member.arg(1);
    match anchor.as_str() {
        "" | "whole" | "shape" => String::new(),
        "start" | "end" | "mid" | "center" | "radius" => anchor,
        "vertex" => {
            if let Ok(idx) = member.arg(2).parse::<i64>()
                && idx >= 0
            {
                let ord = i128::from(idx) + 1;
                if is_rect {
                    format!("corner {ord}")
                } else {
                    format!("vertex {ord}")
                }
            } else {
                "vertex".into()
            }
        }
        other => other.to_owned(),
    }
}

/// Collect valid constraint member candidate UUIDs and human labels matching
/// `CollectMemberCandidateIds` (`constraint_builder.cpp:840-874`):
/// board/footprint shapes, dimensions, table cells inside `(table (cells ...))`, and footprint pads.
/// Excludes constraints, tracks, vias, zones, groups, footprints themselves, and text items.
fn collect_member_candidates(board: &Sexpr) -> HashMap<String, MemberCandidate> {
    fn visit_drawing(out: &mut HashMap<String, MemberCandidate>, item: &Sexpr, fp_ref: Option<&str>) {
        if let Some(kind) = shape_kind_label(item.key()) {
            if let Some(u) = item.get("uuid").map(|n| n.arg(0)).filter(|s| !s.is_empty()) {
                out.insert(
                    u.to_ascii_lowercase(),
                    MemberCandidate {
                        label: item_label(item, fp_ref, kind),
                        is_rect: matches!(item.key(), "gr_rect" | "fp_rect"),
                    },
                );
            }
            return;
        }
        if item.key() == "table"
            && let Some(cells) = item.get("cells")
        {
            for (idx, cell) in cells.all("table_cell").enumerate() {
                if let Some(u) = cell.get("uuid").map(|n| n.arg(0)).filter(|s| !s.is_empty()) {
                    let lbl = match fp_ref {
                        Some(r) => format!("{r}.Cell {}", idx + 1),
                        None => format!("Table Cell {}", idx + 1),
                    };
                    out.insert(
                        u.to_ascii_lowercase(),
                        MemberCandidate {
                            label: lbl,
                            is_rect: false,
                        },
                    );
                }
            }
        }
    }

    let mut out = HashMap::new();
    for item in board.items().iter().skip(1) {
        if item.key() == "footprint" {
            let fp_ref = item
                .all("property")
                .find(|p| p.arg(0) == "Reference")
                .map(|p| p.arg(1))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| item.arg(0));
            let fp_tag = (!fp_ref.is_empty()).then_some(fp_ref.as_str());
            for child in item.items().iter().skip(1) {
                if child.key() == "pad" {
                    if let Some(u) = child.get("uuid").map(|n| n.arg(0)).filter(|s| !s.is_empty()) {
                        let num = child.arg(0);
                        let lbl = match (fp_tag, num.is_empty()) {
                            (Some(r), false) => format!("{r}.Pad {num}"),
                            (Some(r), true) => format!("{r}.Pad"),
                            (None, false) => format!("Pad {num}"),
                            (None, true) => "Pad".to_owned(),
                        };
                        out.insert(
                            u.to_ascii_lowercase(),
                            MemberCandidate {
                                label: lbl,
                                is_rect: false,
                            },
                        );
                    }
                } else {
                    visit_drawing(&mut out, child, fp_tag);
                }
            }
        } else {
            visit_drawing(&mut out, item, None);
        }
    }
    out
}

/// Collect all top-level board `(constraint ...)` nodes for `ManageConstraints`.
pub(super) fn collect_managed_constraints(board: &Sexpr) -> Vec<ManagedConstraint> {
    collect_managed_constraints_in(board, LengthUnit::Mm)
}

/// Collect all top-level board `(constraint ...)` nodes, formatting length values in `unit`.
pub(super) fn collect_managed_constraints_in(board: &Sexpr, unit: LengthUnit) -> Vec<ManagedConstraint> {
    let candidates = collect_member_candidates(board);
    let mut out = Vec::new();
    for node in board.all("constraint") {
        let Some(uuid) = node.get("uuid").map(|u| u.arg(0)).filter(|s| !s.is_empty()) else {
            continue;
        };
        let ty = node.get("type").map(|t| t.arg(0)).unwrap_or_default();
        let mut label = constraint_type_label(&ty);
        if let Some(val) = node.get("value").map(|v| v.arg(0)).filter(|s| !s.is_empty()) {
            label.push_str(&format!(" ({})", format_constraint_value(&ty, &val, unit)));
        }
        let mut member_labels = Vec::new();
        let mut missing_items = 0usize;
        if let Some(members) = node.get("members") {
            for m in members.all("member") {
                let id = m.arg(0).to_ascii_lowercase();
                if let Some(cand) = candidates.get(&id) {
                    let anchor = format_member_anchor(m, cand.is_rect);
                    if anchor.is_empty() {
                        member_labels.push(cand.label.clone());
                    } else {
                        member_labels.push(format!("{} ({anchor})", cand.label));
                    }
                } else {
                    missing_items += 1;
                    member_labels.push("<missing>".into());
                }
            }
        }
        let member_count = member_labels.len();
        // `constraint_list_view.cpp:66-105`: show first two member labels plus `(+N)` when >2.
        let members_summary = match member_labels.as_slice() {
            [] => "0 members".into(),
            [a] => a.clone(),
            [a, b] => format!("{a}, {b}"),
            [a, b, rest @ ..] => format!("{a}, {b} (+{})", rest.len()),
        };
        out.push(ManagedConstraint {
            uuid,
            label,
            members_summary,
            member_count,
            missing_items,
        });
    }
    out
}

/// Plan which constraint UUIDs to delete against the live `board`, failing if any requested
/// constraint UUID is no longer present on the board.
pub(super) fn plan_manage_constraints(
    board: &Sexpr,
    entries: &[ManagedConstraint],
    delete_flags: &[bool],
) -> Result<Vec<String>, String> {
    if entries.len() != delete_flags.len() {
        return Err("Constraint list mismatch.".into());
    }
    let live: BTreeSet<String> = board
        .all("constraint")
        .filter_map(|c| {
            c.get("uuid")
                .map(|u| u.arg(0).to_ascii_lowercase())
                .filter(|s| !s.is_empty())
        })
        .collect();
    let mut out = Vec::new();
    for (i, (entry, &del)) in entries.iter().zip(delete_flags).enumerate() {
        if !del {
            continue;
        }
        if !live.contains(&entry.uuid.to_ascii_lowercase()) {
            return Err(format!(
                "Constraint {} ({}) no longer exists on the board.",
                i + 1,
                entry.label
            ));
        }
        out.push(entry.uuid.clone());
    }
    Ok(out)
}

#[derive(Clone, Debug, Default)]
pub(super) struct ManageConstraintsForm {
    pub mark: Option<crate::engine::Mark>,
    pub constraints: Vec<ManagedConstraint>,
}

impl Form {
    pub(super) fn lay_out_manage_constraints(&mut self, data: ManageConstraintsForm) {
        for (i, c) in data.constraints.iter().enumerate() {
            let state = if c.missing_items > 0 {
                " [missing item]"
            } else {
                ""
            };
            self.fields.push(Field::new(
                format!("{}. {}: {}{state}", i + 1, c.label, c.members_summary),
                Value::One(vec![KEEP.into(), DELETE.into()], 0),
            ));
        }
        self.manage_constraints = data;
        self.active = 0;
    }

    fn manage_constraints_delete_flags(&self) -> Result<Vec<bool>, String> {
        let mut flags = Vec::with_capacity(self.manage_constraints.constraints.len());
        for i in 0..self.manage_constraints.constraints.len() {
            let del = match self.fields.get(i).map(|f| &f.value) {
                Some(Value::One(all, idx)) => all.get(*idx).is_some_and(|s| s == DELETE),
                _ => return Err(format!("Constraint {} action field missing.", i + 1)),
            };
            flags.push(del);
        }
        Ok(flags)
    }

    pub(super) fn manage_constraints_said(&self) -> Result<String, String> {
        let flags = self.manage_constraints_delete_flags()?;
        let count = flags.iter().filter(|&&d| d).count();
        if count == 0 {
            Ok("No constraints marked for deletion".into())
        } else {
            Ok(format!(
                "Will delete {count} geometric constraint{}",
                if count == 1 { "" } else { "s" }
            ))
        }
    }
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn open_manage_constraints(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Manage Geometric Constraints is only available on boards.".into());
        }
        let unit = self.ui.status_bar.unit();
        let sheet = self.board()?.0;
        let text = sheet.doc.text()?;
        let tree = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let constraints = collect_managed_constraints_in(&tree, unit);
        if constraints.is_empty() {
            return Err("This board has no geometric constraints.".into());
        }
        let mark = Some(sheet.doc.mark());
        let doc_path = sheet.doc.path().to_owned();
        let revision = sheet.doc.revision();

        let mut form = Form::new(Kind::ManageConstraints, doc_path, revision);
        form.lay_out_manage_constraints(ManageConstraintsForm { mark, constraints });
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_manage_constraints(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let flags = form.manage_constraints_delete_flags()?;
        let data = form.manage_constraints.clone();
        let path = form.path.clone();
        let sheet = self.board()?.0;
        if sheet.doc.path() != path {
            return Err("Another board is open now. Close this and open it again.".into());
        }
        if data.mark.is_some_and(|m| sheet.doc.mark() != m) {
            return Err(
                "The board changed while Manage Constraints was open. Close and reopen it.".into(),
            );
        }
        let text = sheet.doc.text()?;
        let tree = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let uuids = plan_manage_constraints(&tree, &data.constraints, &flags)?;
        if uuids.is_empty() {
            self.message = Some("No geometric constraints removed".into());
            return Ok(());
        }
        let removed = sheet.doc.remove_constraint_uuids(&uuids)?;
        sheet.refresh()?;
        self.message = Some(format!(
            "Removed {removed} geometric constraint{}",
            if removed == 1 { "" } else { "s" }
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn collects_candidates_labels_members_plus_n_and_flags_constraint_uuid() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (gr_line (start 0 0) (end 10 0) (layer "F.SilkS") (uuid "11111111-0000-0000-0000-000000000001"))
                (table (uuid "11111111-0000-0000-0000-000000000010")
                    (cells
                        (table_cell "A1" (uuid "11111111-0000-0000-0000-000000000011"))))
                (footprint "R_0603" (uuid "22222222-0000-0000-0000-000000000001")
                    (property "Reference" "R1")
                    (fp_line (start 0 0) (end 1 0) (layer "F.Fab") (uuid "22222222-0000-0000-0000-000000000002"))
                    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "22222222-0000-0000-0000-000000000003"))
                    (constraint (type parallel)
                        (uuid "cccccccc-0000-0000-0000-000000000099")
                        (members
                            (member "22222222-0000-0000-0000-000000000002" shape)
                            (member "22222222-0000-0000-0000-000000000003" center))))
                (constraint (type symmetric)
                    (uuid "cccccccc-0000-0000-0000-000000000001")
                    (members
                        (member "22222222-0000-0000-0000-000000000003" center)
                        (member "22222222-0000-0000-0000-000000000002" shape)
                        (member "11111111-0000-0000-0000-000000000011" shape)))
                (constraint (type angular_dimension)
                    (uuid "cccccccc-0000-0000-0000-000000000002")
                    (members
                        (member "11111111-0000-0000-0000-000000000001" shape)
                        (member "cccccccc-0000-0000-0000-000000000001" shape))
                    (value 45))
                (constraint (type fixed_radius)
                    (uuid "cccccccc-0000-0000-0000-000000000003")
                    (members (member "11111111-0000-0000-0000-000000000001" shape))
                    (value 2.5))
            )"#,
        )
        .unwrap();

        let rows = collect_managed_constraints(&board);
        // Only top-level board constraints (footprint-internal constraint 99 excluded).
        assert_eq!(rows.len(), 3);

        // Row 0: pad + fp_line + table_cell all resolve as valid candidates; shows first 2 + (+1).
        assert_eq!(rows[0].label, "Symmetric");
        assert_eq!(rows[0].missing_items, 0);
        assert_eq!(rows[0].members_summary, "R1.Pad 1 (center), R1.Line (F.Fab) (+1)");

        // Row 1: `angular_dimension` uses °; referencing another constraint UUID is flagged missing!
        assert_eq!(rows[1].label, "Angular Dimension (45°)");
        assert_eq!(rows[1].missing_items, 1);
        assert_eq!(rows[1].members_summary, "Line (F.SilkS), <missing>");

        // Row 2: `fixed_radius` uses mm.
        assert_eq!(rows[2].label, "Fixed Radius (2.5 mm)");
        assert_eq!(rows[2].missing_items, 0);

        let del = plan_manage_constraints(&board, &rows, &[false, true, false]).unwrap();
        assert_eq!(del, vec!["cccccccc-0000-0000-0000-000000000002"]);

        let mut form = Form::new(Kind::ManageConstraints, PathBuf::from("b.kicad_pcb"), 1);
        form.lay_out_manage_constraints(ManageConstraintsForm {
            mark: None,
            constraints: rows,
        });
        assert_eq!(
            form.manage_constraints_said().unwrap(),
            "No constraints marked for deletion"
        );
        if let Value::One(_, idx) = &mut form.fields[1].value {
            *idx = 1;
        }
        assert_eq!(
            form.manage_constraints_said().unwrap(),
            "Will delete 1 geometric constraint"
        );
    }

    #[test]
    fn resolves_member_and_constraint_uuids_case_insensitively() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (gr_line (start 0 0) (end 10 0) (layer "F.SilkS") (uuid "aabbccdd-0000-4000-8222-123456789abc"))
                (constraint (type fixed_length)
                    (uuid "CCCCCCCC-0000-4000-8222-123456789ABC")
                    (members (member "AABBCCDD-0000-4000-8222-123456789ABC" shape))
                    (value 10))
            )"#,
        )
        .unwrap();
        let rows = collect_managed_constraints(&board);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].missing_items, 0);
        assert_eq!(rows[0].members_summary, "Line (F.SilkS)");
        let del = plan_manage_constraints(&board, &rows, &[true]).unwrap();
        assert_eq!(del, vec!["CCCCCCCC-0000-4000-8222-123456789ABC"]);
    }

    #[test]
    fn distinguishes_anchors_and_one_based_corners_or_vertices_on_same_item() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (gr_line (start 0 0) (end 10 0) (layer "F.SilkS") (uuid "11111111-0000-0000-0000-000000000001"))
                (gr_rect (start 0 0) (end 10 10) (layer "F.SilkS") (uuid "11111111-0000-0000-0000-000000000002"))
                (gr_poly (pts (xy 0 0) (xy 10 0) (xy 10 10)) (layer "F.SilkS") (uuid "11111111-0000-0000-0000-000000000003"))
                (constraint (type fixed_position) (uuid "c1") (members (member "11111111-0000-0000-0000-000000000001" start)))
                (constraint (type fixed_position) (uuid "c2") (members (member "11111111-0000-0000-0000-000000000001" end)))
                (constraint (type fixed_position) (uuid "c3") (members (member "11111111-0000-0000-0000-000000000002" vertex 0)))
                (constraint (type fixed_position) (uuid "c4") (members (member "11111111-0000-0000-0000-000000000002" vertex 1)))
                (constraint (type fixed_position) (uuid "c5") (members (member "11111111-0000-0000-0000-000000000003" vertex 1)))
                (constraint (type fixed_position) (uuid "c6") (members (member "11111111-0000-0000-0000-000000000003" vertex 2)))
                (constraint (type fixed_position) (uuid "c7") (members (member "11111111-0000-0000-0000-000000000003" vertex 2147483647)))
            )"#,
        )
        .unwrap();
        let rows = collect_managed_constraints(&board);
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[0].members_summary, "Line (F.SilkS) (start)");
        assert_eq!(rows[1].members_summary, "Line (F.SilkS) (end)");
        assert_eq!(rows[2].members_summary, "Rect (F.SilkS) (corner 1)");
        assert_eq!(rows[3].members_summary, "Rect (F.SilkS) (corner 2)");
        assert_eq!(rows[4].members_summary, "Poly (F.SilkS) (vertex 2)");
        assert_eq!(rows[5].members_summary, "Poly (F.SilkS) (vertex 3)");
        assert_eq!(rows[6].members_summary, "Poly (F.SilkS) (vertex 2147483648)");
    }

    #[test]
    fn length_constraints_format_in_mm_mil_and_in_while_angles_stay_degrees() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (gr_line (start 0 0) (end 10 0) (layer "F.SilkS") (uuid "11111111-0000-0000-0000-000000000001"))
                (constraint (type fixed_length) (value 2.54) (uuid "c1") (members (member "11111111-0000-0000-0000-000000000001")))
                (constraint (type fixed_radius) (value 0.254) (uuid "c2") (members (member "11111111-0000-0000-0000-000000000001")))
                (constraint (type angular_dimension) (value 45) (uuid "c3") (members (member "11111111-0000-0000-0000-000000000001")))
            )"#,
        )
        .unwrap();
        let mm_rows = collect_managed_constraints_in(&board, LengthUnit::Mm);
        assert_eq!(mm_rows[0].label, "Fixed Length (2.54 mm)");
        assert_eq!(mm_rows[1].label, "Fixed Radius (0.254 mm)");
        assert_eq!(mm_rows[2].label, "Angular Dimension (45°)");

        let mil_rows = collect_managed_constraints_in(&board, LengthUnit::Mil);
        assert_eq!(mil_rows[0].label, "Fixed Length (100 mil)");
        assert_eq!(mil_rows[1].label, "Fixed Radius (10 mil)");
        assert_eq!(mil_rows[2].label, "Angular Dimension (45°)");

        let in_rows = collect_managed_constraints_in(&board, LengthUnit::In);
        assert_eq!(in_rows[0].label, "Fixed Length (0.1 in)");
        assert_eq!(in_rows[1].label, "Fixed Radius (0.01 in)");
        assert_eq!(in_rows[2].label, "Angular Dimension (45°)");
    }
}
