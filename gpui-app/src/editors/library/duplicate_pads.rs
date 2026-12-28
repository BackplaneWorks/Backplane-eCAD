//! KiCad's Footprint Editor Duplicate and Increment Pad Numbers
//! (`pcbnew.InteractiveEdit.duplicateIncrementPads`,
//! `pcbnew/tools/edit_tool.cpp:4107,4193-4295`, `pcbnew/footprint.cpp:4162-4179`,
//! `pcbnew/pad.h:589`, `pcbnew/pad.cpp:536`, `pcbnew/constraints/constraint_copy.cpp:59-84`).
use crate::editors::{
    library::{id as lib_id, transform, uuid as fresh_uuid},
    sexpr::{Sexpr, list, quote},
};
use std::collections::{HashMap, HashSet};

fn is_field_node(node: &Sexpr) -> bool {
    match node.key() {
        "property" => true,
        "fp_text" => matches!(node.arg(0).as_str(), "reference" | "value"),
        _ => false,
    }
}

fn is_copper_layer(layer: &str) -> bool {
    layer.ends_with(".Cu")
}

/// KiCad `PAD::IsAperturePad()` (`pcbnew/pad.h:589-592`): true when the pad has no copper layers.
fn is_aperture_pad(pad: &Sexpr) -> bool {
    if let Some(layers) = pad.get("layers") {
        if layers
            .items()
            .iter()
            .skip(1)
            .any(|a| is_copper_layer(&a.text()))
        {
            return false;
        }
    }
    if let Some(ps) = pad.get("padstack") {
        if ps
            .all("layer")
            .any(|l| is_copper_layer(&l.arg(0)))
        {
            return false;
        }
    }
    true
}

/// KiCad `PAD::CanHaveNumber()` (`pcbnew/pad.cpp:536-548`):
/// aperture pads (no copper layers) and NPTH pads cannot have pad numbers.
/// Empty-number copper pads DO qualify.
fn pad_can_have_number(pad: &Sexpr) -> bool {
    if pad.arg(1) == "np_thru_hole" {
        return false;
    }
    !is_aperture_pad(pad)
}

fn item_uuid(node: &Sexpr) -> Option<String> {
    node.get("uuid")
        .or_else(|| node.get("tstamp"))
        .or_else(|| (node.key() == "group").then(|| node.get("id")).flatten())
        .map(|u| u.arg(0))
        .filter(|s| !s.is_empty())
}

fn collect_used_uuids(cell: &Sexpr) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut stack: Vec<&Sexpr> = vec![cell];
    while let Some(node) = stack.pop() {
        if let Some(u) = item_uuid(node) {
            out.insert(u.to_ascii_lowercase());
        }
        for child in node.items().iter().skip(1) {
            if matches!(child, Sexpr::List(_)) {
                stack.push(child);
            }
        }
    }
    out
}

fn next_unique_uuid(used: &mut HashSet<String>) -> String {
    loop {
        let atom = fresh_uuid();
        let text = atom.text();
        if !text.is_empty() && used.insert(text.to_ascii_lowercase()) {
            return text;
        }
    }
}

fn set_fresh_uuid(node: &mut Sexpr, used: &mut HashSet<String>) -> String {
    let fresh = next_unique_uuid(used);
    let key = if node.key() == "group" && node.get("uuid").is_none() && node.get("id").is_some() {
        "id"
    } else {
        "uuid"
    };
    if let Some(u) = node.items_mut().iter_mut().find(|c| c.key() == key) {
        *u = list(key, [quote(&fresh)]);
    } else if node.items().iter().any(|c| c.key() == "tstamp") {
        node.items_mut().retain(|c| c.key() != "tstamp");
        node.items_mut().push(list("uuid", [quote(&fresh)]));
    } else {
        node.items_mut().push(list("uuid", [quote(&fresh)]));
    }
    fresh
}

fn next_pad_number_from_used(used: &HashSet<String>, last_pad_number: &str) -> String {
    // Mirror `UTIL::GetRefDesPrefix` (`common/refdes_utils.cpp:31-41`): strip trailing ASCII
    // digits and `?`. Mirror `GetTrailingInt` (`common/string_utils.cpp:1448-1469`): parse
    // trailing ASCII digits (defaulting to 0, including for `""` or `"A?"`).
    let prefix = last_pad_number.trim_end_matches(|c: char| c.is_ascii_digit() || c == '?');
    let digits_start = last_pad_number
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .len();
    let digits = &last_pad_number[digits_start..];
    let mut n: u128 = digits.parse().unwrap_or(0);
    loop {
        let cand = format!("{prefix}{n}");
        if !used.contains(&cand) {
            return cand;
        }
        n = n.checked_add(1).unwrap_or(0);
    }
}

/// KiCad `FOOTPRINT::GetNextPadNumber` (`pcbnew/footprint.cpp:4162-4179`):
/// splits `last` into `(prefix, trailing_int)` (UTF-8-safe) and finds the smallest
/// integer `>= trailing_int` whose `"{prefix}{n}"` is not used by any pad in `cell`.
#[allow(dead_code)]
pub(super) fn next_pad_number(cell: &Sexpr, last: &str) -> String {
    let used: HashSet<String> = cell
        .all("pad")
        .map(|p| p.arg(0))
        .filter(|s| !s.is_empty())
        .collect();
    next_pad_number_from_used(&used, last)
}

struct DupCtx<'a> {
    cell: &'a Sexpr,
    uuid_to_idx: HashMap<String, usize>,
    used_uuids: HashSet<String>,
    used_pads: HashSet<String>,
    /// Original lowercased UUID -> duplicated UUID.
    id_map: HashMap<String, String>,
    /// Original top-level child indices already duplicated.
    visited_orig: HashSet<usize>,
    /// Active `PAD_TOOL::GetLastPadNumber()` seed.
    last_pad: String,
    out: Sexpr,
    new_ids: Vec<u64>,
}

impl<'a> DupCtx<'a> {
    fn duplicate_index(&mut self, idx: usize, increment_pads: bool) -> Option<String> {
        let orig = self.cell.items().get(idx)?;
        if orig.items().is_empty() || is_field_node(orig) || orig.key() == "constraint" {
            return None;
        }
        if !self.visited_orig.insert(idx) {
            return item_uuid(orig)
                .and_then(|u| self.id_map.get(&u.to_ascii_lowercase()).cloned());
        }

        if orig.key() == "group" {
            // Deep-copy member children first (`PCB_GROUP::DeepDuplicate`), remapping `(members ...)`.
            let orig_members: Vec<String> = orig
                .get("members")
                .map(|m| {
                    m.items()
                        .iter()
                        .skip(1)
                        .map(Sexpr::text)
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();

            let mut new_members = Vec::with_capacity(orig_members.len());
            for member_uuid in orig_members {
                let key = member_uuid.to_ascii_lowercase();
                if let Some(mapped) = self.id_map.get(&key).cloned() {
                    new_members.push(mapped);
                } else if let Some(&member_idx) = self.uuid_to_idx.get(&key) {
                    if let Some(mapped) = self.duplicate_index(member_idx, false) {
                        new_members.push(mapped);
                    }
                }
            }

            let mut dupe = orig.clone();
            let fresh = set_fresh_uuid(&mut dupe, &mut self.used_uuids);
            if let Some(m) = dupe.get_mut("members") {
                *m = list("members", new_members.iter().map(|u| quote(u)));
            }
            if let Some(orig_u) = item_uuid(orig) {
                self.id_map.insert(orig_u.to_ascii_lowercase(), fresh.clone());
            }
            let new_idx = self.out.items().len();
            self.out.items_mut().push(dupe);
            self.new_ids.push(lib_id(0, new_idx));
            return Some(fresh);
        }

        let mut dupe = orig.clone();
        let fresh = set_fresh_uuid(&mut dupe, &mut self.used_uuids);
        if dupe.key() == "table" {
            // `PCB_TABLE::Duplicate` (`pcb_table.cpp:129-138`): every child `table_cell` gets a
            // fresh UUID and is recorded in `id_map` so constraints on cells remap cleanly.
            if let Some(cells) = dupe.get_mut("cells") {
                for cell_node in cells.items_mut().iter_mut().skip(1) {
                    if cell_node.key() == "table_cell" {
                        let orig_cell_u = item_uuid(cell_node);
                        let fresh_cell_u = set_fresh_uuid(cell_node, &mut self.used_uuids);
                        if let Some(ou) = orig_cell_u {
                            self.id_map.insert(ou.to_ascii_lowercase(), fresh_cell_u);
                        }
                    }
                }
            }
        }
        if increment_pads && dupe.key() == "pad" && pad_can_have_number(&dupe) {
            let next_num = next_pad_number_from_used(&self.used_pads, &self.last_pad);
            self.used_pads.insert(next_num.clone());
            self.last_pad = next_num.clone();
            if dupe.items().len() >= 2 {
                dupe.items_mut()[1] = quote(&next_num);
            }
        }
        if let Some(orig_u) = item_uuid(orig) {
            self.id_map.insert(orig_u.to_ascii_lowercase(), fresh.clone());
        }
        let new_idx = self.out.items().len();
        self.out.items_mut().push(dupe);
        self.new_ids.push(lib_id(0, new_idx));
        Some(fresh)
    }

    fn clone_fully_selected_constraints(&mut self) {
        let mut cloned = Vec::new();
        for node in self.cell.all("constraint") {
            let Some(members) = node.get("members") else {
                continue;
            };
            let member_nodes: Vec<&Sexpr> = members.all("member").collect();
            if member_nodes.is_empty() {
                continue;
            }
            let all_copied = member_nodes.iter().all(|m| {
                let u = m.arg(0).to_ascii_lowercase();
                !u.is_empty() && self.id_map.contains_key(&u)
            });
            if !all_copied {
                continue;
            }
            let mut copy = node.clone();
            set_fresh_uuid(&mut copy, &mut self.used_uuids);
            if let Some(m_list) = copy.get_mut("members") {
                for m in m_list.items_mut().iter_mut().skip(1) {
                    if m.key() == "member" && m.items().len() >= 2 {
                        let key = m.arg(0).to_ascii_lowercase();
                        if let Some(mapped) = self.id_map.get(&key) {
                            m.items_mut()[1] = quote(mapped);
                        }
                    }
                }
            }
            cloned.push(copy);
        }
        // Constraints are added to the footprint commit but excluded from the new selection
        // (`edit_tool.cpp:4261-4273`).
        for c in cloned {
            self.out.items_mut().push(c);
        }
    }
}

/// Duplicate selected items in a footprint `cell`, assigning collision-free fresh UUIDs,
/// deep-copying selected `(group ...)` children, cloning fully-selected `(constraint ...)` nodes
/// with remapped member UUIDs (excluded from the returned selection), and incrementing numbered
/// pads (skipping NPTH and aperture pads) seeded from `last_pad_number` (`PAD_TOOL::GetLastPadNumber`).
///
/// Updates `last_pad_number` in place only on success.
pub(super) fn plan_duplicate_increment_pads(
    cell: &Sexpr,
    selected: &[u64],
    last_pad_number: &mut String,
) -> Result<(Sexpr, Vec<u64>), String> {
    if selected.is_empty() {
        return Err("Select one or more footprint items to duplicate.".into());
    }

    let mut uuid_to_idx = HashMap::new();
    for (idx, child) in cell.items().iter().enumerate().skip(1) {
        if let Some(u) = item_uuid(child) {
            uuid_to_idx.entry(u.to_ascii_lowercase()).or_insert(idx);
        }
    }

    let used_pads: HashSet<String> = cell
        .all("pad")
        .map(|p| p.arg(0))
        .filter(|s| !s.is_empty())
        .collect();

    let mut ordered_indices: Vec<usize> = selected
        .iter()
        .filter_map(|&id| {
            let outer = (id >> 32) as usize;
            let inner = id as u32 as usize;
            (outer == 0 && inner > 0 && inner < cell.items().len()).then_some(inner)
        })
        .collect();
    ordered_indices.sort_unstable();
    ordered_indices.dedup();

    let mut ctx = DupCtx {
        cell,
        uuid_to_idx,
        used_uuids: collect_used_uuids(cell),
        used_pads,
        id_map: HashMap::new(),
        visited_orig: HashSet::new(),
        last_pad: last_pad_number.clone(),
        out: cell.clone(),
        new_ids: Vec::new(),
    };

    for idx in ordered_indices {
        ctx.duplicate_index(idx, true);
    }

    if ctx.new_ids.is_empty() {
        return Err("Selected items cannot be duplicated.".into());
    }

    ctx.clone_fully_selected_constraints();
    *last_pad_number = ctx.last_pad;
    Ok((ctx.out, ctx.new_ids))
}

/// Translate the duplicated items identified by `ids` in `cell` by `delta` (`[dx, dy]`).
pub(super) fn shift_items(cell: &mut Sexpr, ids: &[u64], delta: [f64; 2]) {
    if delta == [0.0, 0.0] {
        return;
    }
    for &id in ids {
        let outer = (id >> 32) as usize;
        let inner = id as u32 as usize;
        if outer == 0 && inner > 0 && inner < cell.items().len() {
            let node = &mut cell.items_mut()[inner];
            if node.key() == "table" {
                transform(node, &|[x, y]| [x + delta[0], y + delta[1]], 0.0);
                if let Some(cells) = node.get_mut("cells") {
                    for cell_node in cells.items_mut().iter_mut().skip(1) {
                        if cell_node.key() == "table_cell" {
                            transform(cell_node, &|[x, y]| [x + delta[0], y + delta[1]], 0.0);
                        }
                    }
                }
            } else if !matches!(node.key(), "group" | "constraint") {
                transform(node, &|[x, y]| [x + delta[0], y + delta[1]], 0.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr;

    #[test]
    fn seed_from_last_pad_number_independent_of_selected_pad() {
        let fp = sexpr::parse(
            r#"(footprint "Demo"
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "00000000-0000-0000-0000-000000000001"))
                (pad "3" smd rect (at 2 0) (size 1 1) (layers "F.Cu") (uuid "00000000-0000-0000-0000-000000000002"))
                (pad "A9" smd rect (at 4 0) (size 1 1) (layers "F.Cu") (uuid "00000000-0000-0000-0000-000000000003"))
            )"#,
        )
        .unwrap();
        // Model reload resets seed to "1". Duplicating A9 (index 4) yields "2", then again yields "4".
        let mut last = "1".to_owned();
        let (fp1, ids1) = plan_duplicate_increment_pads(&fp, &[lib_id(0, 4)], &mut last).unwrap();
        assert_eq!(last, "2");
        assert_eq!(ids1.len(), 1);
        let (fp2, ids2) = plan_duplicate_increment_pads(&fp1, &[lib_id(0, 4)], &mut last).unwrap();
        assert_eq!(last, "4");
        assert_eq!(ids2.len(), 1);
        let nums: Vec<String> = fp2.all("pad").map(|p| p.arg(0)).collect();
        assert_eq!(nums, vec!["1", "3", "A9", "2", "4"]);
    }

    #[test]
    fn next_pad_number_strips_leading_zeros_question_marks_empty_and_u64_max() {
        let fp = sexpr::parse(&format!(
            r#"(footprint "Demo"
                (pad "A009" smd rect (at 0 0) (size 1 1) (layers "F.Cu"))
                (pad "µ1" smd rect (at 2 0) (size 1 1) (layers "F.Cu"))
                (pad "{}" smd rect (at 4 0) (size 1 1) (layers "F.Cu"))
            )"#,
            u64::MAX
        ))
        .unwrap();
        assert_eq!(next_pad_number(&fp, "A009"), "A9");
        assert_eq!(next_pad_number(&fp, "µ1"), "µ2");
        assert_eq!(next_pad_number(&fp, ""), "0");
        assert_eq!(next_pad_number(&fp, "A?"), "A0");
        assert_eq!(
            next_pad_number(&fp, &u64::MAX.to_string()),
            (u64::MAX as u128 + 1).to_string()
        );
    }

    #[test]
    fn empty_copper_pad_qualifies_while_aperture_and_npth_do_not_consume_numbers() {
        let fp = sexpr::parse(
            r#"(footprint "Demo"
                (property "Reference" "REF**" (uuid "00000000-0000-0000-0000-000000000001"))
                (pad "" smd rect (at 0 0) (size 1 1) (layers "F.Cu" "F.Paste") (uuid "00000000-0000-0000-0000-000000000002"))
                (pad "" smd rect (at 2 0) (size 1 1) (layers "F.Paste") (uuid "00000000-0000-0000-0000-000000000003"))
                (pad "" np_thru_hole circle (at 4 0) (size 1 1) (drill 1) (layers "*.Cu") (uuid "00000000-0000-0000-0000-000000000004"))
            )"#,
        )
        .unwrap();
        // Select Reference (2), empty copper pad (3), paste-only aperture pad (4), NPTH pad (5).
        let sel = [lib_id(0, 2), lib_id(0, 3), lib_id(0, 4), lib_id(0, 5)];
        let mut last = "1".to_owned();
        let (out, new_ids) = plan_duplicate_increment_pads(&fp, &sel, &mut last).unwrap();
        assert_eq!(new_ids.len(), 3);
        assert_eq!(last, "1");
        let nums: Vec<String> = out.all("pad").map(|p| p.arg(0)).collect();
        assert_eq!(nums, vec!["", "", "", "1", "", ""]);
    }

    #[test]
    fn group_deep_copies_children_and_clones_only_fully_selected_constraints() {
        let fp = sexpr::parse(
            r#"(footprint "Demo"
                (fp_line (start 0 0) (end 5 0) (layer "F.SilkS") (uuid "11111111-1111-1111-1111-111111111111"))
                (fp_line (start 0 2) (end 5 2) (layer "F.SilkS") (uuid "22222222-2222-2222-2222-222222222222"))
                (fp_line (start 0 4) (end 5 4) (layer "F.SilkS") (uuid "33333333-3333-3333-3333-333333333333"))
                (group "G" (uuid "44444444-4444-4444-4444-444444444444")
                    (members "11111111-1111-1111-1111-111111111111" "22222222-2222-2222-2222-222222222222"))
                (constraint (type parallel) (uuid "55555555-5555-5555-5555-555555555555")
                    (members (member "11111111-1111-1111-1111-111111111111") (member "22222222-2222-2222-2222-222222222222")))
                (constraint (type parallel) (uuid "66666666-6666-6666-6666-666666666666")
                    (members (member "11111111-1111-1111-1111-111111111111") (member "33333333-3333-3333-3333-333333333333")))
            )"#,
        )
        .unwrap();
        // Select only the group (index 5).
        let mut last = "1".to_owned();
        let (mut out, new_ids) =
            plan_duplicate_increment_pads(&fp, &[lib_id(0, 5)], &mut last).unwrap();
        // 2 deep-copied lines + 1 duplicated group = 3 selected items; cloned constraint excluded from selection.
        assert_eq!(new_ids.len(), 3);
        assert_eq!(out.all("fp_line").count(), 5);
        assert_eq!(out.all("group").count(), 2);
        // Only the first constraint (both members in group) was cloned; the second (referencing line 3) was not.
        let constraints: Vec<&Sexpr> = out.all("constraint").collect();
        assert_eq!(constraints.len(), 3);
        let cloned_c = constraints[2];
        assert_ne!(
            cloned_c.get("uuid").unwrap().arg(0),
            "55555555-5555-5555-5555-555555555555"
        );
        let new_group = out.all("group").nth(1).unwrap();
        let new_group_members: Vec<String> = new_group
            .get("members")
            .unwrap()
            .items()
            .iter()
            .skip(1)
            .map(Sexpr::text)
            .collect();
        let cloned_c_members: Vec<String> = cloned_c
            .get("members")
            .unwrap()
            .all("member")
            .map(|m| m.arg(0))
            .collect();
        assert_eq!(cloned_c_members, new_group_members);
        assert!(!new_group_members.contains(&"11111111-1111-1111-1111-111111111111".to_owned()));

        // Shifting moves only the duplicated lines, not the originals.
        shift_items(&mut out, &new_ids, [10.0, 5.0]);
        let lines: Vec<&Sexpr> = out.all("fp_line").collect();
        assert_eq!(lines[0].get("start").unwrap().num(0), Some(0.0));
        assert_eq!(lines[3].get("start").unwrap().num(0), Some(10.0));
        assert_eq!(lines[3].get("start").unwrap().num(1), Some(5.0));
    }

    #[test]
    fn table_duplicate_in_group_refreshes_cell_uuids_remaps_constraints_and_shifts_cells() {
        let fp = sexpr::parse(
            r#"(footprint "Demo"
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"))
                (table
                    (column_count 1)
                    (cells
                        (table_cell "A" (start 1 2) (end 3 4) (uuid "cccccccc-cccc-cccc-cccc-cccccccccccc"))
                    )
                    (uuid "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb")
                )
                (group "G" (uuid "dddddddd-dddd-dddd-dddd-dddddddddddd")
                    (members "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa" "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"))
                (constraint (type horizontal) (uuid "eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee")
                    (members (member "cccccccc-cccc-cccc-cccc-cccccccccccc")))
            )"#,
        )
        .unwrap();
        // Select only the group (index 4).
        let mut last = "1".to_owned();
        let (mut out, new_ids) =
            plan_duplicate_increment_pads(&fp, &[lib_id(0, 4)], &mut last).unwrap();
        assert_eq!(new_ids.len(), 3); // pad + table + group; constraint excluded
        shift_items(&mut out, &new_ids, [10.0, 20.0]);

        let tables: Vec<&Sexpr> = out.all("table").collect();
        assert_eq!(tables.len(), 2);
        let orig_cell = tables[0].get("cells").unwrap().all("table_cell").next().unwrap();
        let dupe_cell = tables[1].get("cells").unwrap().all("table_cell").next().unwrap();

        let orig_cell_uuid = orig_cell.get("uuid").unwrap().arg(0);
        let dupe_cell_uuid = dupe_cell.get("uuid").unwrap().arg(0);
        assert_eq!(orig_cell_uuid, "cccccccc-cccc-cccc-cccc-cccccccccccc");
        assert!(!dupe_cell_uuid.is_empty());
        assert_ne!(dupe_cell_uuid, orig_cell_uuid);

        // Original cell coordinates untouched; duplicated cell shifted by [10, 20].
        assert_eq!(orig_cell.get("start").unwrap().num(0), Some(1.0));
        assert_eq!(orig_cell.get("start").unwrap().num(1), Some(2.0));
        assert_eq!(orig_cell.get("end").unwrap().num(0), Some(3.0));
        assert_eq!(orig_cell.get("end").unwrap().num(1), Some(4.0));
        assert_eq!(dupe_cell.get("start").unwrap().num(0), Some(11.0));
        assert_eq!(dupe_cell.get("start").unwrap().num(1), Some(22.0));
        assert_eq!(dupe_cell.get("end").unwrap().num(0), Some(13.0));
        assert_eq!(dupe_cell.get("end").unwrap().num(1), Some(24.0));

        // Constraint referencing the table_cell was cloned and remapped to the new cell UUID.
        let constraints: Vec<&Sexpr> = out.all("constraint").collect();
        assert_eq!(constraints.len(), 2);
        assert_eq!(
            constraints[1]
                .get("members")
                .unwrap()
                .all("member")
                .next()
                .unwrap()
                .arg(0),
            dupe_cell_uuid
        );
    }
}
