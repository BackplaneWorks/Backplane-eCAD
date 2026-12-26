//! KiCad-parity interactive group editing (`common/tool/group_tool.cpp`,
//! `pcbnew/tools/pcb_group_tool.cpp`, `eeschema/tools/sch_group_tool.cpp`):
//! Group Items, Ungroup Items, Add Items to Group, Remove Items from Group.
use super::board_edits::{Batch, identity};
use super::*;
use crate::editors::library::uuid;
use crate::editors::sexpr::{Sexpr, atom, list, quote};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Interactive group edit operation dispatched through `Document::group_op`.
#[derive(Clone, Debug)]
pub(crate) enum GroupOp {
    Group(Vec<u64>),
    Ungroup(Vec<u64>, Option<u64>),
    Add(Vec<u64>, Option<u64>),
    Remove(Vec<u64>),
}

/// Pure group-edit output: S-expressions to create/update (`put`) and group UUIDs to delete (`gone`).
#[derive(Debug, Default)]
pub(crate) struct GroupPlan {
    pub put: Vec<Sexpr>,
    pub gone_uuids: Vec<String>,
}

fn member_uuids(group: &Sexpr) -> Vec<String> {
    let Some(m) = group.get("members") else { return vec![] };
    (1..m.items().len()).map(|j| m.arg(j - 1)).collect()
}

fn group_uuid(group: &Sexpr) -> Option<String> {
    identity(group).map(|u| u.arg(0)).filter(|s| !s.is_empty())
}

fn set_members(group: &mut Sexpr, mut members: Vec<String>) {
    members.sort();
    members.dedup();
    group.set(list("members", members.iter().map(|m| quote(m))));
}

/// Build a `member_uuid -> group_uuid` map from all existing `(group ...)` nodes.
fn parent_by_uuid(groups: &HashMap<String, Sexpr>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for (g_uuid, g_node) in groups {
        for m in member_uuids(g_node) {
            out.insert(m, g_uuid.clone());
        }
    }
    out
}

/// Cascade-remove any group UUIDs in `plan.gone_uuids` from their outer parent groups so no
/// parent group is left with a dangling member UUID (deleting any parent that becomes empty).
fn cascade_deleted_groups(existing_groups: &HashMap<String, Sexpr>, plan: &mut GroupPlan) {
    let parents = parent_by_uuid(existing_groups);
    let mut gone_set: HashSet<String> = plan.gone_uuids.iter().cloned().collect();
    let mut queue: Vec<String> = plan.gone_uuids.clone();
    while let Some(deleted) = queue.pop() {
        let Some(outer_uuid) = parents.get(&deleted) else { continue };
        if gone_set.contains(outer_uuid) {
            continue;
        }
        let put_idx = plan
            .put
            .iter()
            .position(|n| group_uuid(n).as_deref() == Some(outer_uuid.as_str()));
        let base = match put_idx {
            Some(i) => plan.put[i].clone(),
            None => match existing_groups.get(outer_uuid) {
                Some(orig) => orig.clone(),
                None => continue,
            },
        };
        let kept: Vec<String> = member_uuids(&base)
            .into_iter()
            .filter(|m| !gone_set.contains(m))
            .collect();
        if kept.is_empty() {
            if let Some(i) = put_idx {
                plan.put.remove(i);
            }
            gone_set.insert(outer_uuid.clone());
            plan.gone_uuids.push(outer_uuid.clone());
            queue.push(outer_uuid.clone());
        } else {
            let mut updated = base;
            set_members(&mut updated, kept);
            match put_idx {
                Some(i) => plan.put[i] = updated,
                None => plan.put.push(updated),
            }
        }
    }
    plan.gone_uuids.sort();
    plan.gone_uuids.dedup();
}

/// Find groups selected in `selected_uuids`: either directly by group UUID, or (when not
/// currently editing inside that group) when ALL of a group's members are selected.
/// Never infers a group from a partial member selection (matching `group_tool.cpp:155-220`).
fn selected_groups(
    existing_groups: &HashMap<String, Sexpr>,
    selected_uuids: &[String],
    entered_group: Option<&str>,
) -> BTreeSet<String> {
    let sel_set: HashSet<&str> = selected_uuids.iter().map(String::as_str).collect();
    let mut found = BTreeSet::new();
    for u in selected_uuids {
        if existing_groups.contains_key(u) && entered_group != Some(u.as_str()) {
            found.insert(u.clone());
        }
    }
    if !found.is_empty() {
        return found;
    }
    for (g_uuid, g_node) in existing_groups {
        if entered_group == Some(g_uuid.as_str()) {
            continue;
        }
        let ms = member_uuids(g_node);
        if !ms.is_empty() && ms.iter().all(|m| sel_set.contains(m.as_str())) {
            found.insert(g_uuid.clone());
        }
    }
    found
}

/// Pure planner for `common.Interactive.group`: create a new `(group ...)` from `selected_uuids`.
/// Removes moved members from any prior parent group (deleting emptied prior groups) and
/// propagates `(locked yes)` on PCB when any member is locked (matching `pcb_group_tool.cpp:207`).
pub(crate) fn plan_group_items(
    existing_groups: &HashMap<String, Sexpr>,
    selected_uuids: &[String],
    any_locked: bool,
    is_board: bool,
    new_group_uuid: String,
) -> R<GroupPlan> {
    let mut members: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for u in selected_uuids {
        if !u.is_empty() && seen.insert(u.clone()) {
            members.push(u.clone());
        }
    }
    if members.len() < 2 {
        return Err("Group Items requires at least 2 selected items".into());
    }

    let parents = parent_by_uuid(existing_groups);
    let mut removed_from: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    for u in &members {
        if let Some(old_g) = parents.get(u) {
            removed_from.entry(old_g.clone()).or_default().insert(u.clone());
        }
    }

    let mut plan = GroupPlan::default();
    for (old_g_uuid, drop_set) in removed_from {
        if let Some(orig) = existing_groups.get(&old_g_uuid) {
            let kept: Vec<String> = member_uuids(orig)
                .into_iter()
                .filter(|m| !drop_set.contains(m))
                .collect();
            if kept.is_empty() {
                plan.gone_uuids.push(old_g_uuid);
            } else {
                let mut updated = orig.clone();
                set_members(&mut updated, kept);
                plan.put.push(updated);
            }
        }
    }

    members.sort();
    members.dedup();
    let mut children = vec![quote(""), list("uuid", [quote(&new_group_uuid)])];
    if is_board && any_locked {
        children.push(list("locked", [atom("yes")]));
    }
    children.push(list("members", members.iter().map(|m| quote(m))));
    plan.put.push(list("group", children));
    cascade_deleted_groups(existing_groups, &mut plan);
    Ok(plan)
}

/// Pure planner for `common.Interactive.ungroup`: delete selected groups (requires a selected
/// group or complete group selection outside `entered_group`, matching `group_tool.cpp:155-183`).
pub(crate) fn plan_ungroup_items(
    existing_groups: &HashMap<String, Sexpr>,
    selected_uuids: &[String],
    entered_group: Option<&str>,
) -> R<GroupPlan> {
    let targets = selected_groups(existing_groups, selected_uuids, entered_group);
    if targets.is_empty() {
        return Err("Ungroup Items: no group is selected".into());
    }
    let mut plan = GroupPlan {
        put: vec![],
        gone_uuids: targets.into_iter().collect(),
    };
    cascade_deleted_groups(existing_groups, &mut plan);
    Ok(plan)
}

/// Pure planner for `common.Interactive.addToGroup`: add non-member selected items to the
/// single selected target group (requires explicit group or complete group selection outside
/// `entered_group`, matching `group_tool.cpp:193-258`).
pub(crate) fn plan_add_to_group(
    existing_groups: &HashMap<String, Sexpr>,
    selected_uuids: &[String],
    entered_group: Option<&str>,
) -> R<GroupPlan> {
    let groups = selected_groups(existing_groups, selected_uuids, entered_group);
    if groups.is_empty() {
        return Err("Add Items to Group: select one group and at least one item to add".into());
    }
    if groups.len() > 1 {
        return Err("Add Items to Group: select only one target group".into());
    }
    let target_group = groups.into_iter().next().unwrap();
    let Some(target_node) = existing_groups.get(&target_group) else {
        return Err("Add Items to Group: target group not found".into());
    };
    let mut current_members = member_uuids(target_node);
    let current_set: HashSet<String> = current_members.iter().cloned().collect();

    let mut to_add: Vec<String> = Vec::new();
    let mut seen_add = HashSet::new();
    for u in selected_uuids {
        if u.is_empty()
            || *u == target_group
            || current_set.contains(u)
            || !seen_add.insert(u.clone())
        {
            continue;
        }
        to_add.push(u.clone());
    }
    if to_add.is_empty() {
        return Err("Add Items to Group: select at least one item not already in the group".into());
    }

    let parents = parent_by_uuid(existing_groups);
    let mut removed_from: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    for u in &to_add {
        if let Some(old_g) = parents.get(u)
            && *old_g != target_group
        {
            removed_from.entry(old_g.clone()).or_default().insert(u.clone());
        }
    }

    let mut plan = GroupPlan::default();
    for (old_g_uuid, drop_set) in removed_from {
        if let Some(orig) = existing_groups.get(&old_g_uuid) {
            let kept: Vec<String> = member_uuids(orig)
                .into_iter()
                .filter(|m| !drop_set.contains(m))
                .collect();
            if kept.is_empty() {
                plan.gone_uuids.push(old_g_uuid);
            } else {
                let mut updated = orig.clone();
                set_members(&mut updated, kept);
                plan.put.push(updated);
            }
        }
    }

    current_members.extend(to_add);
    let mut updated_target = target_node.clone();
    set_members(&mut updated_target, current_members);
    plan.put.push(updated_target);
    cascade_deleted_groups(existing_groups, &mut plan);
    Ok(plan)
}

/// Pure planner for `common.Interactive.removeFromGroup`: remove selected members from their
/// parent groups, deleting any group left with zero members and cascading updates to outer
/// parent groups (`group_tool.cpp:262-327`).
pub(crate) fn plan_remove_from_group(
    existing_groups: &HashMap<String, Sexpr>,
    selected_uuids: &[String],
) -> R<GroupPlan> {
    let parents = parent_by_uuid(existing_groups);
    let mut drop_by_group: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    for u in selected_uuids {
        if let Some(parent) = parents.get(u) {
            drop_by_group.entry(parent.clone()).or_default().insert(u.clone());
        }
    }
    if drop_by_group.is_empty() {
        return Err("Remove Items from Group: no selected item belongs to a group".into());
    }

    let mut plan = GroupPlan::default();
    for (g_uuid, drop_set) in drop_by_group {
        if let Some(orig) = existing_groups.get(&g_uuid) {
            let kept: Vec<String> = member_uuids(orig)
                .into_iter()
                .filter(|m| !drop_set.contains(m))
                .collect();
            if kept.is_empty() {
                plan.gone_uuids.push(g_uuid);
            } else {
                let mut updated = orig.clone();
                set_members(&mut updated, kept);
                plan.put.push(updated);
            }
        }
    }
    cascade_deleted_groups(existing_groups, &mut plan);
    Ok(plan)
}

impl Doc {
    fn existing_group_map(&self) -> R<(HashMap<String, Sexpr>, HashMap<String, Raw>)> {
        let mut exprs = HashMap::new();
        let mut raws = HashMap::new();
        for &raw in &self.items {
            if raw.kind != KB_ITEM_GROUP
                || raw.parent != KB_NONE
                || (raw.uuid_hi, raw.uuid_lo) == (0, 0)
            {
                continue;
            }
            let node = self.expression(raw)?;
            if let Some(u) = group_uuid(&node) {
                exprs.insert(u.clone(), node);
                raws.insert(u, raw);
            }
        }
        Ok((exprs, raws))
    }

    fn top_level_uuids(&self, ids: &[u64]) -> (Vec<String>, bool) {
        let mut uuids = Vec::new();
        let mut any_locked = false;
        for &id in ids {
            let Ok(raw) = self.get(id) else { continue };
            if raw.parent != KB_NONE || (raw.uuid_hi, raw.uuid_lo) == (0, 0) {
                continue;
            }
            if raw.flags & KB_FLAG_LOCKED != 0 {
                any_locked = true;
            }
            uuids.push(uuid_text(raw.uuid_hi, raw.uuid_lo));
        }
        (uuids, any_locked)
    }

    fn plan_to_batch(plan: GroupPlan, raws: &HashMap<String, Raw>) -> Batch {
        let gone: Vec<Raw> = plan
            .gone_uuids
            .iter()
            .filter_map(|u| raws.get(u).copied())
            .collect();
        Batch {
            put: plan.put,
            gone,
            ..Batch::default()
        }
    }

    pub(super) fn group_items(&self, ids: &[u64]) -> R<Batch> {
        let (exprs, raws) = self.existing_group_map()?;
        let (uuids, any_locked) = self.top_level_uuids(ids);
        let plan = plan_group_items(
            &exprs,
            &uuids,
            any_locked,
            self.kind == KB_DOC_BOARD,
            uuid().arg(0),
        )?;
        Ok(Self::plan_to_batch(plan, &raws))
    }

    pub(super) fn ungroup_items(&self, ids: &[u64], entered: Option<u64>) -> R<Batch> {
        let (exprs, raws) = self.existing_group_map()?;
        let (uuids, _) = self.top_level_uuids(ids);
        let entered_uuid = entered.and_then(|id| self.uuid(id).ok());
        let plan = plan_ungroup_items(&exprs, &uuids, entered_uuid.as_deref())?;
        Ok(Self::plan_to_batch(plan, &raws))
    }

    pub(super) fn add_to_group(&self, ids: &[u64], entered: Option<u64>) -> R<Batch> {
        let (exprs, raws) = self.existing_group_map()?;
        let (uuids, _) = self.top_level_uuids(ids);
        let entered_uuid = entered.and_then(|id| self.uuid(id).ok());
        let plan = plan_add_to_group(&exprs, &uuids, entered_uuid.as_deref())?;
        Ok(Self::plan_to_batch(plan, &raws))
    }

    pub(super) fn remove_from_group(&self, ids: &[u64]) -> R<Batch> {
        let (exprs, raws) = self.existing_group_map()?;
        let (uuids, _) = self.top_level_uuids(ids);
        let plan = plan_remove_from_group(&exprs, &uuids)?;
        Ok(Self::plan_to_batch(plan, &raws))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;

    fn mk_group(id: &str, members: &[&str]) -> (String, Sexpr) {
        let ms: String = members.iter().map(|m| format!(" \"{m}\"")).collect();
        let node = parse(&format!(r#"(group "" (uuid "{id}") (members{ms}))"#)).unwrap();
        (id.to_owned(), node)
    }

    #[test]
    fn group_items_creates_sorted_group_propagates_board_lock_and_updates_old_group() {
        let existing = HashMap::from([mk_group("g1", &["u1", "u2"])]);
        let plan = plan_group_items(
            &existing,
            &["u3".into(), "u2".into()],
            true,
            true,
            "g_new".into(),
        )
        .unwrap();
        assert!(plan.gone_uuids.is_empty());
        assert_eq!(plan.put.len(), 2);
        let old = plan.put.iter().find(|n| group_uuid(n).as_deref() == Some("g1")).unwrap();
        assert_eq!(member_uuids(old), vec!["u1"]);
        let new = plan.put.iter().find(|n| group_uuid(n).as_deref() == Some("g_new")).unwrap();
        assert_eq!(member_uuids(new), vec!["u2", "u3"]);
        assert_eq!(new.get("locked").map(|l| l.arg(0)), Some("yes".into()));

        // Emptying old group deletes it in the same batch.
        let single = HashMap::from([mk_group("g1", &["u1"])]);
        let plan2 = plan_group_items(&single, &["u1".into(), "u2".into()], false, false, "g2".into()).unwrap();
        assert_eq!(plan2.gone_uuids, vec!["g1"]);
        assert_eq!(plan2.put.len(), 1);
        assert!(plan2.put[0].get("locked").is_none());

        // Fewer than 2 items refuses.
        assert!(plan_group_items(&existing, &["u1".into()], false, true, "g3".into()).is_err());
        assert!(plan_group_items(&existing, &["u1".into(), "u1".into()], false, true, "g3".into()).is_err());

        // Grouping a child group together with its parent detaches the child so no item has two parents.
        let nested = HashMap::from([mk_group("g1", &["u1"]), mk_group("g2", &["g1", "u2"])]);
        let p_nest = plan_group_items(&nested, &["g1".into(), "g2".into()], false, true, "g3".into()).unwrap();
        let g2_upd = p_nest.put.iter().find(|n| group_uuid(n).as_deref() == Some("g2")).unwrap();
        assert_eq!(member_uuids(g2_upd), vec!["u2"]);
        let g3_new = p_nest.put.iter().find(|n| group_uuid(n).as_deref() == Some("g3")).unwrap();
        assert_eq!(member_uuids(g3_new), vec!["g1", "g2"]);
    }

    #[test]
    fn ungroup_and_add_require_selected_group_not_partial_member_or_entered_group() {
        let existing = HashMap::from([mk_group("g1", &["a", "b"]), mk_group("g2", &["c", "d"])]);

        // Partial member selection (`a` alone) must refuse both Ungroup and AddToGroup!
        assert!(plan_ungroup_items(&existing, &["a".into()], None).is_err());
        assert!(plan_ungroup_items(&existing, &["a".into()], Some("g1")).is_err());
        assert!(plan_add_to_group(&existing, &["a".into(), "loose".into()], None).is_err());
        assert!(plan_add_to_group(&existing, &["a".into(), "loose".into()], Some("g1")).is_err());

        // Even with all members selected, if g1 is currently entered, Ungroup/Add must not target g1.
        assert!(plan_ungroup_items(&existing, &["a".into(), "b".into()], Some("g1")).is_err());
        assert!(plan_add_to_group(&existing, &["a".into(), "b".into(), "loose".into()], Some("g1")).is_err());

        // Outside entered mode, complete group selection `{a, b}` or explicit `g1` succeeds.
        let u1 = plan_ungroup_items(&existing, &["a".into(), "b".into()], None).unwrap();
        assert_eq!(u1.gone_uuids, vec!["g1"]);
        let u2 = plan_ungroup_items(&existing, &["g1".into(), "g2".into()], None).unwrap();
        assert_eq!(u2.gone_uuids, vec!["g1", "g2"]);

        let a1 = plan_add_to_group(&existing, &["g1".into(), "loose".into()], None).unwrap();
        assert_eq!(member_uuids(&a1.put[0]), vec!["a", "b", "loose"]);
        let a2 = plan_add_to_group(&existing, &["a".into(), "b".into(), "loose".into()], None).unwrap();
        assert_eq!(member_uuids(&a2.put[0]), vec!["a", "b", "loose"]);

        // Two groups or no new items refuses.
        assert!(plan_add_to_group(&existing, &["g1".into(), "g2".into(), "loose".into()], None).is_err());
        assert!(plan_add_to_group(&existing, &["g1".into(), "a".into()], None).is_err());
    }

    #[test]
    fn remove_from_group_cascades_deleted_nested_group_out_of_outer_group() {
        let nested = HashMap::from([
            mk_group("g1", &["a", "b"]),
            mk_group("outer", &["g1", "d"]),
        ]);
        // Removing both a and b empties g1 -> deletes g1 AND updates outer to ["d"] (no dangling UUID).
        let p = plan_remove_from_group(&nested, &["a".into(), "b".into()]).unwrap();
        assert_eq!(p.gone_uuids, vec!["g1"]);
        assert_eq!(p.put.len(), 1);
        assert_eq!(group_uuid(&p.put[0]).as_deref(), Some("outer"));
        assert_eq!(member_uuids(&p.put[0]), vec!["d"]);

        // Removing the sole member of a nested group whose outer has only that nested group deletes both.
        let solo = HashMap::from([mk_group("g1", &["a"]), mk_group("outer", &["g1"])]);
        let p2 = plan_remove_from_group(&solo, &["a".into()]).unwrap();
        assert_eq!(p2.gone_uuids, vec!["g1", "outer"]);
        assert!(p2.put.is_empty());

        // Removing ungrouped item refuses.
        assert!(plan_remove_from_group(&nested, &["u9".into()]).is_err());
    }
}
