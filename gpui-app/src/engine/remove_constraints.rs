//! KiCad's Remove Geometric Constraints (`pcbnew.ConstraintEditor.removeConstraints`,
//! `constraint_edit_tool.cpp:1563-1607`, `pcb_io_kicad_sexpr.cpp:3164-3186`).
//!
//! Removes every top-level board `(constraint ...)` whose `(members ...)` list references any
//! selected item's UUID, in a single undo step. Footprint-internal constraints are left untouched
//! on the PCB Editor (`IsFootprintEditor()` only in KiCad).
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use std::collections::BTreeSet;

/// Collect the UUIDs of all top-level board `(constraint ...)` nodes that reference at least one
/// UUID in `selected_uuids`.
///
/// Only top-level board constraints are inspected; footprint-internal constraints are ignored on
/// the PCB Editor (`constraint_edit_tool.cpp:1592-1598`). Returns `Err` if a matching constraint
/// has no valid `(uuid ...)`.
pub(crate) fn plan_remove_constraints(
    board: &Sexpr,
    selected_uuids: &BTreeSet<String>,
) -> R<Vec<String>> {
    if selected_uuids.is_empty() {
        return Ok(Vec::new());
    }
    let selected_lower: BTreeSet<String> = selected_uuids
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for constraint in board.all("constraint") {
        let Some(members) = constraint.get("members") else {
            continue;
        };
        let referenced = members.all("member").any(|m| {
            let id = m.arg(0);
            !id.is_empty() && selected_lower.contains(&id.to_ascii_lowercase())
        });
        if !referenced {
            continue;
        }
        let uuid = constraint
            .get("uuid")
            .map(|u| u.arg(0))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Matched geometric constraint is missing its UUID.".to_owned())?;
        let norm = uuid.to_ascii_lowercase();
        if seen.insert(norm) {
            out.push(uuid);
        }
    }
    Ok(out)
}

impl Doc {
    /// Remove all top-level board geometric constraints referencing any selected item in `ids`.
    /// When `ids` contains expanded leaves of a group outside `entered_group`, recovers the
    /// selected group via `groups.child_group_in(owner, entered_group)` so selecting a group
    /// outside it tests the group's own UUID rather than its leaves (`constraint_edit_tool.cpp:1563-1586`).
    /// Returns the number of constraints removed (0 = no-op, no undo step added).
    pub(super) fn remove_constraints(
        &mut self,
        actor: &str,
        ids: &[u64],
        entered_group: Option<u64>,
    ) -> R<usize> {
        if self.kind != KB_DOC_BOARD {
            return Err("Remove Geometric Constraints is available on boards only".into());
        }
        let mut selected_uuids = BTreeSet::new();
        for &id in ids {
            let check = Session::owner(self, id).ok().unwrap_or(id);
            let effective = self.groups.child_group_in(check, entered_group).unwrap_or(id);
            let t = self.raw(effective)?;
            if (t.uuid_hi, t.uuid_lo) != (0, 0) {
                selected_uuids.insert(uuid_text(t.uuid_hi, t.uuid_lo));
            }
        }
        if selected_uuids.is_empty() {
            return Ok(0);
        }
        let bytes = self.written_out()?;
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let board = sexpr::parse(&text).map_err(|e| format!("Could not parse board: {e:?}"))?;
        let to_remove = plan_remove_constraints(&board, &selected_uuids)?;
        if to_remove.is_empty() {
            return Ok(0);
        }
        let mut gone = Vec::with_capacity(to_remove.len());
        for u in &to_remove {
            let (uuid_hi, uuid_lo) = uuid_words(u)
                .ok_or_else(|| format!("Invalid constraint UUID '{u}'."))?;
            gone.push(Raw {
                uuid_hi,
                uuid_lo,
                ..Raw::default()
            });
        }
        let count = gone.len();
        self.commit_batch(
            actor,
            "Remove Geometric Constraints",
            Batch {
                gone,
                ..Batch::default()
            },
        )?;
        Ok(count)
    }

    /// Remove specific top-level board `(constraint ...)` nodes by UUID in one undo step.
    /// Verifies each requested UUID still exists as a top-level board constraint before committing.
    pub(super) fn remove_constraint_uuids(&mut self, actor: &str, uuids: &[String]) -> R<usize> {
        if self.kind != KB_DOC_BOARD {
            return Err("Remove Geometric Constraints is available on boards only".into());
        }
        if uuids.is_empty() {
            return Ok(0);
        }
        let bytes = self.written_out()?;
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let board = sexpr::parse(&text).map_err(|e| format!("Could not parse board: {e:?}"))?;
        let live: BTreeSet<String> = board
            .all("constraint")
            .filter_map(|c| {
                c.get("uuid")
                    .map(|u| u.arg(0).to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
            })
            .collect();
        let mut gone = Vec::with_capacity(uuids.len());
        let mut seen = BTreeSet::new();
        for u in uuids {
            let norm = u.to_ascii_lowercase();
            if !live.contains(&norm) {
                return Err(format!("Constraint '{u}' no longer exists on the board."));
            }
            if !seen.insert(norm) {
                continue;
            }
            let (uuid_hi, uuid_lo) = uuid_words(u)
                .ok_or_else(|| format!("Invalid constraint UUID '{u}'."))?;
            gone.push(Raw {
                uuid_hi,
                uuid_lo,
                ..Raw::default()
            });
        }
        let count = gone.len();
        self.commit_batch(
            actor,
            "Remove Geometric Constraints",
            Batch {
                gone,
                ..Batch::default()
            },
        )?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn removes_only_matching_top_level_board_constraints() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (gr_line (start 0 0) (end 10 0) (layer "F.SilkS") (uuid "11111111-0000-0000-0000-000000000001"))
                (gr_line (start 0 5) (end 10 5) (layer "F.SilkS") (uuid "11111111-0000-0000-0000-000000000002"))
                (gr_line (start 0 10) (end 10 10) (layer "F.SilkS") (uuid "11111111-0000-0000-0000-000000000003"))
                (footprint "R"
                    (uuid "22222222-0000-0000-0000-000000000001")
                    (constraint (type parallel)
                        (uuid "cccccccc-0000-0000-0000-000000000099")
                        (members
                            (member "11111111-0000-0000-0000-000000000001" shape)
                            (member "11111111-0000-0000-0000-000000000002" shape))))
                (constraint (type parallel)
                    (uuid "cccccccc-0000-0000-0000-000000000001")
                    (members
                        (member "11111111-0000-0000-0000-000000000001" shape)
                        (member "11111111-0000-0000-0000-000000000002" shape)))
                (constraint (type coincident)
                    (uuid "cccccccc-0000-0000-0000-000000000002")
                    (members
                        (member "11111111-0000-0000-0000-000000000002" vertex 1)
                        (member "11111111-0000-0000-0000-000000000003" start)))
                (constraint (type fixed_length)
                    (uuid "cccccccc-0000-0000-0000-000000000003")
                    (members
                        (member "11111111-0000-0000-0000-000000000003" shape))
                    (value 10))
            )"#,
        )
        .unwrap();

        // Empty selection -> empty result.
        assert!(plan_remove_constraints(&board, &BTreeSet::new()).unwrap().is_empty());

        // Selecting line 1 removes only top-level constraint 1 (not constraint 2, 3, or footprint constraint 99).
        let sel1: BTreeSet<String> = ["11111111-0000-0000-0000-000000000001".into()].into();
        assert_eq!(
            plan_remove_constraints(&board, &sel1).unwrap(),
            vec!["cccccccc-0000-0000-0000-000000000001"]
        );

        // Selecting line 2 matches both constraint 1 and constraint 2 (vertex member).
        let sel2: BTreeSet<String> = ["11111111-0000-0000-0000-000000000002".into()].into();
        assert_eq!(
            plan_remove_constraints(&board, &sel2).unwrap(),
            vec![
                "cccccccc-0000-0000-0000-000000000001",
                "cccccccc-0000-0000-0000-000000000002",
            ]
        );
    }

    #[test]
    fn matched_constraint_without_uuid_returns_error() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (constraint (type fixed_length)
                    (members (member "11111111-0000-0000-0000-000000000001" shape)))
            )"#,
        )
        .unwrap();
        let sel: BTreeSet<String> = ["11111111-0000-0000-0000-000000000001".into()].into();
        assert!(plan_remove_constraints(&board, &sel).is_err());
    }

    #[test]
    fn matches_member_uuids_case_insensitively() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (gr_line (start 0 0) (end 10 0) (uuid "aabbccdd-0000-4000-8222-123456789abc"))
                (constraint (type fixed_length)
                    (uuid "CCCCCCCC-0000-4000-8222-123456789ABC")
                    (members (member "AABBCCDD-0000-4000-8222-123456789ABC" shape))
                    (value 10))
            )"#,
        )
        .unwrap();
        let sel: BTreeSet<String> = ["aabbccdd-0000-4000-8222-123456789abc".into()].into();
        assert_eq!(
            plan_remove_constraints(&board, &sel).unwrap(),
            vec!["CCCCCCCC-0000-4000-8222-123456789ABC"]
        );
    }

    #[test]
    #[ignore = "real Blood library"]
    fn real_engine_remove_constraints_and_undo() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("constraints.kicad_pcb");
        let original = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(31 "B.Cu" signal)
		(37 "F.SilkS" user "F.Silkscreen")
	)
	(setup (pad_to_mask_clearance 0))
	(net 0 "")
	(gr_line (start 0 0) (end 10 0) (stroke (width 0.12) (type default)) (layer "F.SilkS") (uuid "11111111-0000-0000-0000-000000000001"))
	(gr_line (start 0 5) (end 10 5) (stroke (width 0.12) (type default)) (layer "F.SilkS") (uuid "11111111-0000-0000-0000-000000000002"))
	(gr_line (start 0 10) (end 10 10) (stroke (width 0.12) (type default)) (layer "F.SilkS") (uuid "11111111-0000-0000-0000-000000000003"))
	(group "G"
		(uuid "gggg0000-0000-0000-0000-000000000001")
		(members "11111111-0000-0000-0000-000000000001" "11111111-0000-0000-0000-000000000002"))
	(constraint (type fixed_length)
		(uuid "cccccccc-0000-0000-0000-000000000001")
		(members
			(member "11111111-0000-0000-0000-000000000001" shape))
		(value 10))
	(constraint (type fixed_length)
		(uuid "cccccccc-0000-0000-0000-000000000002")
		(members
			(member "11111111-0000-0000-0000-000000000002" shape))
		(value 10))
	(constraint (type fixed_length)
		(uuid "cccccccc-0000-0000-0000-000000000003")
		(members
			(member "11111111-0000-0000-0000-000000000003" shape))
		(value 10))
)
"#;
        // Use a valid hex UUID for group G.
        let original = original.replace("gggg0000", "aaaaaaaa");
        std::fs::write(&path, &original).unwrap();
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let id1 = doc.find("11111111-0000-0000-0000-000000000001").unwrap();
        let id2 = doc.find("11111111-0000-0000-0000-000000000002").unwrap();
        let id_g = doc.find("aaaaaaaa-0000-0000-0000-000000000001").unwrap();

        // 1. Selecting group G outside G (expanded to [id1, id2], entered = None) tests G's UUID
        //    only, so both leaf constraints on A and B survive.
        assert_eq!(doc.remove_constraints(&[id1, id2], None).unwrap(), 0);
        let after_group = doc.text().unwrap();
        assert!(after_group.contains("cccccccc-0000-0000-0000-000000000001"));
        assert!(after_group.contains("cccccccc-0000-0000-0000-000000000002"));

        // 2. Entering G (entered = Some(id_g)) and selecting A alone removes only A's constraint.
        assert_eq!(doc.remove_constraints(&[id1], Some(id_g)).unwrap(), 1);
        let after_leaf = doc.text().unwrap();
        assert!(!after_leaf.contains("cccccccc-0000-0000-0000-000000000001"));
        assert!(after_leaf.contains("cccccccc-0000-0000-0000-000000000002"));
        assert!(after_leaf.contains("cccccccc-0000-0000-0000-000000000003"));

        // 3. Second call is a no-op.
        assert_eq!(doc.remove_constraints(&[id1], Some(id_g)).unwrap(), 0);

        // 4. Undo restores A's constraint.
        doc.undo().unwrap();
        let undone = doc.text().unwrap();
        assert!(undone.contains("cccccccc-0000-0000-0000-000000000001"));
        assert!(undone.contains("cccccccc-0000-0000-0000-000000000002"));
    }
}
