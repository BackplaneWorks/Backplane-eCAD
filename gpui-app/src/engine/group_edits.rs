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
    Group(Vec<u64>, Option<u64>),
    Ungroup(Vec<u64>, Option<u64>),
    Add(Vec<u64>, Option<u64>),
    /// Explicit target+member add for `common.Groups.selectNewGroupMember`, permitting nesting
    /// another group into `group_id` while refusing ancestor cycles.
    AddMember {
        group_id: u64,
        member_id: u64,
    },
    Remove(Vec<u64>, Option<u64>),
    /// Step 3b: Create a new linked design block group (`"Group Items"`).
    DesignBlockCreate {
        name: String,
        lib_id: String,
        member_uuids: Vec<String>,
    },
    /// Step 3b: Link an existing unlinked group (`"Set Group Design Block Link"`).
    DesignBlockLink {
        group_uuid: String,
        lib_id: String,
    },
    /// Step 3b: Extend a group with extra items and ensure it is linked (`"Update Design Block Group"`).
    DesignBlockExtend {
        group_uuid: String,
        lib_id: String,
        extra_uuids: Vec<String>,
    },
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

/// Strip dead member UUIDs (absent from `live_uuids`) from every group in `groups`.
/// Groups whose live member list becomes empty are kept with an empty `(members)` list so
/// `reduce_selection_in_scope` never promotes them (`!ms.is_empty()`), and any rewrite
/// (`link`/`extend`/`detach`) never writes dead members back.
pub(crate) fn prune_dead_group_members(
    groups: &mut HashMap<String, Sexpr>,
    live_uuids: &HashSet<String>,
) {
    for g in groups.values_mut() {
        let kept: Vec<String> = member_uuids(g)
            .into_iter()
            .filter(|m| live_uuids.contains(m))
            .collect();
        set_members(g, kept);
    }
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

/// Reduce `selected_uuids` to the effective items in the current `entered_group` scope:
/// 1. Exclude `entered_group` and its ancestors from promotion.
/// 2. Bottom-up fixed point: a group is completely covered if explicitly selected or all of its
///    direct members are selected or already covered.
/// 3. Keep only topmost covered groups strictly below `entered_group` (whose parent is not also
///    covered), and replace their descendant leaves with the topmost group UUIDs.
fn reduce_selection_in_scope(
    existing_groups: &HashMap<String, Sexpr>,
    selected_uuids: &[String],
    entered_group: Option<&str>,
) -> Vec<String> {
    let parents = parent_by_uuid(existing_groups);
    let mut forbidden: HashSet<String> = HashSet::new();
    if let Some(mut cur) = entered_group.map(str::to_owned) {
        for _ in 0..=existing_groups.len() {
            if !forbidden.insert(cur.clone()) {
                break;
            }
            let Some(p) = parents.get(&cur) else { break };
            cur = p.clone();
        }
    }

    let sel_set: HashSet<&str> = selected_uuids.iter().map(String::as_str).collect();
    let mut covered: HashSet<String> = HashSet::new();
    for u in selected_uuids {
        if existing_groups.contains_key(u) && !forbidden.contains(u) {
            covered.insert(u.clone());
        }
    }
    for _ in 0..=existing_groups.len() {
        let mut changed = false;
        for (g_uuid, g_node) in existing_groups {
            if forbidden.contains(g_uuid) || covered.contains(g_uuid) {
                continue;
            }
            let ms = member_uuids(g_node);
            if !ms.is_empty()
                && ms
                    .iter()
                    .all(|m| sel_set.contains(m.as_str()) || covered.contains(m))
            {
                covered.insert(g_uuid.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut top_groups: BTreeSet<String> = BTreeSet::new();
    for g in &covered {
        let parent_covered = parents.get(g).is_some_and(|p| covered.contains(p));
        if !parent_covered {
            top_groups.insert(g.clone());
        }
    }

    let mut descendants: HashSet<String> = HashSet::new();
    let mut queue: Vec<String> = top_groups.iter().cloned().collect();
    while let Some(g) = queue.pop() {
        if let Some(node) = existing_groups.get(&g) {
            for m in member_uuids(node) {
                if descendants.insert(m.clone()) && existing_groups.contains_key(&m) {
                    queue.push(m);
                }
            }
        }
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for g in top_groups {
        if seen.insert(g.clone()) {
            out.push(g);
        }
    }
    for u in selected_uuids {
        if !u.is_empty()
            && !descendants.contains(u)
            && !forbidden.contains(u)
            && seen.insert(u.clone())
        {
            out.push(u.clone());
        }
    }
    out
}

/// Pure planner for `common.Interactive.group`: create a new `(group ...)` from the
/// scope-reduced selection (preserving selected sub-groups as nested members per
/// `pcb_group_tool.cpp:187-223`). Removes moved members from any prior parent group and
/// propagates `(locked yes)` on PCB when any member is locked.
pub(crate) fn plan_group_items(
    existing_groups: &HashMap<String, Sexpr>,
    selected_uuids: &[String],
    entered_group: Option<&str>,
    any_locked: bool,
    is_board: bool,
    new_group_uuid: String,
) -> R<GroupPlan> {
    let mut members = reduce_selection_in_scope(existing_groups, selected_uuids, entered_group);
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

/// Pure planner for `common.Interactive.ungroup`: delete selected topmost groups strictly below
/// `entered_group` (`group_tool.cpp:155-183`).
pub(crate) fn plan_ungroup_items(
    existing_groups: &HashMap<String, Sexpr>,
    selected_uuids: &[String],
    entered_group: Option<&str>,
) -> R<GroupPlan> {
    let reduced = reduce_selection_in_scope(existing_groups, selected_uuids, entered_group);
    let targets: BTreeSet<String> = reduced
        .into_iter()
        .filter(|u| existing_groups.contains_key(u))
        .collect();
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
/// single selected target group strictly below `entered_group` (`group_tool.cpp:193-258`).
pub(crate) fn plan_add_to_group(
    existing_groups: &HashMap<String, Sexpr>,
    selected_uuids: &[String],
    entered_group: Option<&str>,
) -> R<GroupPlan> {
    let reduced = reduce_selection_in_scope(existing_groups, selected_uuids, entered_group);
    let groups: Vec<String> = reduced
        .iter()
        .filter(|u| existing_groups.contains_key(*u))
        .cloned()
        .collect();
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

    let to_add: Vec<String> = reduced
        .into_iter()
        .filter(|u| *u != target_group && !current_set.contains(u))
        .collect();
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

/// Pure planner for `common.Interactive.removeFromGroup`: remove scope-reduced selected items
/// (including nested sub-groups when entered in their parent) from their parent groups,
/// deleting any group left with zero members and cascading updates (`group_tool.cpp:262-327`).
pub(crate) fn plan_remove_from_group(
    existing_groups: &HashMap<String, Sexpr>,
    selected_uuids: &[String],
    entered_group: Option<&str>,
) -> R<GroupPlan> {
    let effective = reduce_selection_in_scope(existing_groups, selected_uuids, entered_group);
    let parents = parent_by_uuid(existing_groups);
    let mut drop_by_group: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    for u in &effective {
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
    pub(super) fn existing_group_map(&self) -> R<(HashMap<String, Sexpr>, HashMap<String, Raw>)> {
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
        if self.kind == KB_DOC_SCHEMATIC
            && let Some(tree) = read(0, |p, n, r| unsafe {
                api().kb_doc_serialize(self.h, p, n, r)
            })
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|s| crate::editors::sexpr::parse(&s).ok())
        {
            for node in tree.all("group") {
                if let Some(u) = group_uuid(node)
                    && !exprs.contains_key(&u)
                    && let Some((hi, lo)) = uuid_words(&u)
                {
                    let mut raw: Raw = unsafe { std::mem::zeroed() };
                    raw.kind = KB_ITEM_GROUP;
                    raw.parent = KB_NONE;
                    raw.uuid_hi = hi;
                    raw.uuid_lo = lo;
                    exprs.insert(u.clone(), node.clone());
                    raws.insert(u, raw);
                }
            }
            // Strip dead members (deleted items left behind in older files) from schematic groups
            // so selection promotion (`reduce_selection_in_scope`) recognizes groups whose live
            // members are all selected, groups with only dead members never count as selected,
            // and rewriting a group (link/extend/detach) never writes dead members back.
            let live: HashSet<String> = self
                .items
                .iter()
                .filter(|r| r.parent == KB_NONE && (r.uuid_hi, r.uuid_lo) != (0, 0))
                .map(|r| uuid_text(r.uuid_hi, r.uuid_lo))
                .chain(exprs.keys().cloned())
                .collect();
            prune_dead_group_members(&mut exprs, &live);
        }
        Ok((exprs, raws))
    }

    fn top_level_uuids(&self, ids: &[u64]) -> (Vec<String>, bool) {
        let mut uuids = Vec::new();
        let mut any_locked = false;
        let ids = self.promote_table_cells(ids).unwrap_or_else(|_| ids.to_vec());
        for id in ids {
            if let Ok(raw) = self.get(id) {
                if raw.parent != KB_NONE || (raw.uuid_hi, raw.uuid_lo) == (0, 0) {
                    continue;
                }
                if raw.flags & KB_FLAG_LOCKED != 0 {
                    any_locked = true;
                }
                uuids.push(uuid_text(raw.uuid_hi, raw.uuid_lo));
            } else if let Some((hi, lo)) = self.groups.sch_uuid(id) {
                if self.groups.sch_locked(id).unwrap_or(false) {
                    any_locked = true;
                }
                uuids.push(uuid_text(hi, lo));
            }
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

    pub(super) fn group_items(&self, ids: &[u64], entered: Option<u64>) -> R<Batch> {
        let (exprs, raws) = self.existing_group_map()?;
        let (uuids, any_locked) = self.top_level_uuids(ids);
        let entered_uuid = entered.and_then(|id| self.uuid(id).ok());
        let plan = plan_group_items(
            &exprs,
            &uuids,
            entered_uuid.as_deref(),
            any_locked,
            self.kind == KB_DOC_BOARD,
            uuid().text(),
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

    pub(super) fn add_group_member(&self, group_id: u64, member_id: u64) -> R<Batch> {
        let (exprs, raws) = self.existing_group_map()?;
        let target_uuid = self.uuid(group_id)?;
        let member_uuid = self.uuid(member_id)?;
        let plan = plan_add_group_member(&exprs, &target_uuid, &member_uuid)?;
        Ok(Self::plan_to_batch(plan, &raws))
    }

    pub(super) fn remove_from_group(&self, ids: &[u64], entered: Option<u64>) -> R<Batch> {
        let (exprs, raws) = self.existing_group_map()?;
        let (uuids, _) = self.top_level_uuids(ids);
        let entered_uuid = entered.and_then(|id| self.uuid(id).ok());
        let plan = plan_remove_from_group(&exprs, &uuids, entered_uuid.as_deref())?;
        Ok(Self::plan_to_batch(plan, &raws))
    }

    pub(super) fn inspect_group_properties(&self, ids: &[u64], entered: Option<u64>) -> R<GroupPropertiesInfo> {
        let (exprs, _) = self.existing_group_map()?;
        let (uuids, _) = self.top_level_uuids(ids);
        let entered_uuid = entered.and_then(|id| self.uuid(id).ok());
        let mut info = inspect_group_properties(&exprs, &uuids, entered_uuid.as_deref())?;
        // Resolve human-readable member labels from the live document.
        let mut by_uuid: HashMap<String, Raw> = HashMap::new();
        for &raw in &self.items {
            if raw.parent == KB_NONE && (raw.uuid_hi, raw.uuid_lo) != (0, 0) {
                by_uuid.insert(uuid_text(raw.uuid_hi, raw.uuid_lo), raw);
            }
        }
        info.members = info
            .members
            .into_iter()
            .map(|(u, _)| {
                let label = if let Some(g) = exprs.get(&u) {
                    let gname = g.arg(0);
                    if gname.is_empty() {
                        format!("Group ({})", &u[..u.len().min(8)])
                    } else {
                        format!("Group {gname}")
                    }
                } else if let Some(&raw) = by_uuid.get(&u) {
                    let tag = self
                        .expression(raw)
                        .map(|e| e.key().to_owned())
                        .unwrap_or_else(|_| "item".into());
                    format!("{tag} ({})", &u[..u.len().min(8)])
                } else {
                    u.clone()
                };
                (u, label)
            })
            .collect();
        Ok(info)
    }

    pub(super) fn edit_group_properties(
        &self,
        target_uuid: &str,
        name: &str,
        locked: Option<bool>,
        lib_id: &str,
        keep_members: Option<&[String]>,
    ) -> R<Batch> {
        let (exprs, raws) = self.existing_group_map()?;
        let plan = plan_group_properties(&exprs, target_uuid, name, locked, lib_id, keep_members)?;
        Ok(Self::plan_to_batch(plan, &raws))
    }

    /// Resolve top-level selection UUIDs in `entered` scope (skipping child pins/fields and
    /// promoting completely selected groups to their group UUID).
    pub(super) fn selection_uuids(&self, ids: &[u64], entered: Option<u64>) -> R<Vec<String>> {
        let (exprs, _) = self.existing_group_map()?;
        let (uuids, _) = self.top_level_uuids(ids);
        let entered_uuid = entered.and_then(|id| self.uuid(id).ok());
        Ok(reduce_selection_in_scope(&exprs, &uuids, entered_uuid.as_deref()))
    }

    /// Check that every UUID in `uuids` still exists in the live document (items or groups),
    /// returning an error if any item was deleted while an async library write was running.
    fn verify_uuids_present(&self, uuids: &[String], exprs: &HashMap<String, Sexpr>) -> R<()> {
        let live_item_uuids: HashSet<String> = self
            .items
            .iter()
            .filter(|r| r.parent == KB_NONE && (r.uuid_hi, r.uuid_lo) != (0, 0))
            .map(|r| uuid_text(r.uuid_hi, r.uuid_lo))
            .collect();
        for u in uuids {
            if !live_item_uuids.contains(u) && !exprs.contains_key(u) {
                return Err(format!(
                    "Item '{u}' was deleted while saving the design block; grouping skipped."
                ));
            }
        }
        Ok(())
    }

    pub(super) fn design_block_create_group(
        &self,
        name: &str,
        lib_id: &str,
        member_uuids: &[String],
    ) -> R<Batch> {
        let (exprs, raws) = self.existing_group_map()?;
        self.verify_uuids_present(member_uuids, &exprs)?;
        let plan = plan_design_block_create_group(
            &exprs,
            name,
            lib_id,
            member_uuids,
            uuid().text(),
        )?;
        Ok(Self::plan_to_batch(plan, &raws))
    }

    pub(super) fn design_block_link_group(&self, group_uuid: &str, lib_id: &str) -> R<Batch> {
        let (exprs, raws) = self.existing_group_map()?;
        let plan = plan_design_block_link_group(&exprs, group_uuid, lib_id)?;
        Ok(Self::plan_to_batch(plan, &raws))
    }

    pub(super) fn design_block_extend_group(
        &self,
        group_uuid: &str,
        lib_id: &str,
        extra_uuids: &[String],
    ) -> R<Batch> {
        let (exprs, raws) = self.existing_group_map()?;
        self.verify_uuids_present(extra_uuids, &exprs)?;
        let plan = plan_design_block_extend_group(&exprs, group_uuid, lib_id, extra_uuids)?;
        Ok(Self::plan_to_batch(plan, &raws))
    }

    /// Settle schematic groups for a batch in the same undo step:
    /// - Start from `batch.put[pos]` whenever a group is already modified in `batch.put`
    ///   (including in cascades to outer groups), matching `settle_groups` on boards.
    /// - Items in both `batch.gone` and `batch.put` with the same UUID are replaced in-place,
    ///   not deleted, and stay in their group.
    /// - Items in `batch.born` inherit the group of their original item (matching KiCad 17.4
    ///   `SCH_LINE_WIRE_BUS_TOOL::BreakSegment`), keeping a group alive if its member was
    ///   replaced by pieces.
    /// - Any group that becomes empty is removed and cascaded to enclosing groups, matching
    ///   KiCad 17.4 (`SCH_COMMIT::Remove`).
    pub(super) fn settle_schematic_groups(&self, batch: &mut Batch) -> R<()> {
        if batch.gone.is_empty() && batch.born.is_empty() {
            return Ok(());
        }
        let (exprs, raws) = self.existing_group_map()?;
        if exprs.is_empty() {
            return Ok(());
        }
        let put_uuids: HashSet<String> = batch
            .put
            .iter()
            .filter_map(|n| identity(n).map(|u| u.arg(0)))
            .filter(|s| !s.is_empty())
            .collect();
        batch.born.retain(|(u, _)| put_uuids.contains(u));

        let old_parents = parent_by_uuid(&exprs);
        let mut add_to_group: HashMap<String, Vec<String>> = HashMap::new();
        let mut kept_groups: HashSet<String> = HashSet::new();
        for (new_uuid, from_id) in &batch.born {
            if let Ok(raw) = self.get(*from_id)
                && (raw.uuid_hi, raw.uuid_lo) != (0, 0)
            {
                let from_uuid = uuid_text(raw.uuid_hi, raw.uuid_lo);
                if let Some(g_uuid) = old_parents.get(&from_uuid) {
                    kept_groups.insert(g_uuid.clone());
                    add_to_group
                        .entry(g_uuid.clone())
                        .or_default()
                        .push(new_uuid.clone());
                }
            }
        }
        if !kept_groups.is_empty() {
            batch.gone.retain(|t| {
                (t.uuid_hi, t.uuid_lo) == (0, 0)
                    || !kept_groups.contains(&uuid_text(t.uuid_hi, t.uuid_lo))
            });
        }

        // Items put again with the same UUID in the same batch are replaced, not deleted.
        let deleted: HashSet<String> = batch
            .gone
            .iter()
            .filter(|r| (r.uuid_hi, r.uuid_lo) != (0, 0))
            .map(|r| uuid_text(r.uuid_hi, r.uuid_lo))
            .filter(|u| !put_uuids.contains(u))
            .collect();
        if deleted.is_empty() && add_to_group.is_empty() {
            return Ok(());
        }

        // Overlay any group nodes already modified in `batch.put` so settling and outer
        // cascades never overwrite earlier changes carried by the batch.
        let mut current_groups = exprs;
        for n in &batch.put {
            if n.key() == "group"
                && let Some(u) = group_uuid(n)
            {
                current_groups.insert(u, n.clone());
            }
        }

        let plan = plan_settle_groups(&current_groups, &deleted, &add_to_group);
        for u in plan.gone_uuids {
            if let Some(pos) = batch
                .put
                .iter()
                .position(|n| group_uuid(n).as_deref() == Some(u.as_str()))
            {
                batch.put.remove(pos);
                if !batch.made.is_empty() {
                    batch.made.retain(|&i| i != pos);
                    for i in &mut batch.made {
                        if *i > pos {
                            *i -= 1;
                        }
                    }
                }
            }
            if let Some(&raw) = raws.get(&u)
                && !batch
                    .gone
                    .iter()
                    .any(|g| (g.uuid_hi, g.uuid_lo) == (raw.uuid_hi, raw.uuid_lo))
            {
                batch.gone.push(raw);
            }
        }
        for node in plan.put {
            if let Some(u) = group_uuid(&node) {
                if let Some(pos) = batch
                    .put
                    .iter()
                    .position(|n| group_uuid(n).as_deref() == Some(u.as_str()))
                {
                    batch.put[pos] = node;
                } else {
                    if batch.made.is_empty() && !batch.put.is_empty() {
                        batch.made = (0..batch.put.len()).collect();
                    }
                    batch.put.push(node);
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn plan_settle_groups(
    current_groups: &HashMap<String, Sexpr>,
    deleted_uuids: &HashSet<String>,
    add_to_group: &HashMap<String, Vec<String>>,
) -> GroupPlan {
    let mut plan = GroupPlan::default();
    for (g_uuid, g_node) in current_groups {
        if deleted_uuids.contains(g_uuid) {
            continue;
        }
        let old = member_uuids(g_node);
        let more = add_to_group.get(g_uuid);
        let has_deleted = old.iter().any(|m| deleted_uuids.contains(m));
        let has_added = more.is_some_and(|xs| xs.iter().any(|x| !old.contains(x)));
        if !has_deleted && !has_added {
            continue;
        }
        let mut kept: Vec<String> = old
            .into_iter()
            .filter(|m| !deleted_uuids.contains(m))
            .collect();
        if let Some(extra) = more {
            kept.extend(extra.iter().cloned());
        }
        kept.sort();
        kept.dedup();
        if kept.is_empty() {
            plan.gone_uuids.push(g_uuid.clone());
        } else {
            let mut updated = g_node.clone();
            set_members(&mut updated, kept);
            plan.put.push(updated);
        }
    }
    cascade_deleted_groups(current_groups, &mut plan);
    plan
}

pub(crate) fn plan_design_block_create_group(
    existing_groups: &HashMap<String, Sexpr>,
    name: &str,
    lib_id: &str,
    members_in: &[String],
    new_uuid: String,
) -> Result<GroupPlan, String> {
    let mut members: Vec<String> = members_in
        .iter()
        .filter(|u| !u.is_empty())
        .cloned()
        .collect();
    members.sort();
    members.dedup();
    if members.is_empty() {
        return Err("No groupable items selected.".into());
    }
    let member_set: HashSet<&str> = members.iter().map(String::as_str).collect();
    let mut plan = GroupPlan::default();

    // Detach members from any previous parent group (deleting groups that become empty).
    for (g_uuid, g_node) in existing_groups {
        let old = member_uuids(g_node);
        if old.iter().any(|m| member_set.contains(m.as_str())) {
            let kept: Vec<String> = old
                .into_iter()
                .filter(|m| !member_set.contains(m.as_str()))
                .collect();
            if kept.is_empty() {
                plan.gone_uuids.push(g_uuid.clone());
            } else {
                let mut updated = g_node.clone();
                set_members(&mut updated, kept);
                plan.put.push(updated);
            }
        }
    }
    cascade_deleted_groups(existing_groups, &mut plan);

    let norm_lib = normalize_design_block_lib_id(lib_id);
    let mut children = vec![
        quote(name),
        list("uuid", [quote(&new_uuid)]),
    ];
    if !norm_lib.is_empty() {
        children.push(list("lib_id", [quote(&norm_lib)]));
    }
    children.push(list("members", members.iter().map(|m| quote(m))));
    plan.put.push(list("group", children));
    Ok(plan)
}

pub(crate) fn plan_design_block_link_group(
    existing_groups: &HashMap<String, Sexpr>,
    target_uuid: &str,
    lib_id: &str,
) -> Result<GroupPlan, String> {
    let orig = existing_groups
        .get(target_uuid)
        .ok_or_else(|| "Selected group no longer exists.".to_string())?;
    let mut updated = orig.clone();
    let norm_lib = normalize_design_block_lib_id(lib_id);
    if !norm_lib.is_empty() {
        updated.set(list("lib_id", [quote(&norm_lib)]));
    }
    Ok(GroupPlan {
        put: vec![updated],
        gone_uuids: vec![],
    })
}

pub(crate) fn plan_design_block_extend_group(
    existing_groups: &HashMap<String, Sexpr>,
    target_uuid: &str,
    lib_id: &str,
    extra_uuids: &[String],
) -> Result<GroupPlan, String> {
    let orig = existing_groups
        .get(target_uuid)
        .ok_or_else(|| "Target design block group no longer exists.".to_string())?;
    let mut members = member_uuids(orig);
    let existing_set: HashSet<String> = members.iter().cloned().collect();
    let to_add: Vec<String> = extra_uuids
        .iter()
        .filter(|u| !u.is_empty() && u.as_str() != target_uuid && !existing_set.contains(u.as_str()))
        .cloned()
        .collect();
    let to_add_set: HashSet<&str> = to_add.iter().map(String::as_str).collect();

    let mut plan = GroupPlan::default();
    if !to_add_set.is_empty() {
        for (g_uuid, g_node) in existing_groups {
            if g_uuid == target_uuid {
                continue;
            }
            let old = member_uuids(g_node);
            if old.iter().any(|m| to_add_set.contains(m.as_str())) {
                let kept: Vec<String> = old
                    .into_iter()
                    .filter(|m| !to_add_set.contains(m.as_str()))
                    .collect();
                if kept.is_empty() {
                    plan.gone_uuids.push(g_uuid.clone());
                } else {
                    let mut updated = g_node.clone();
                    set_members(&mut updated, kept);
                    plan.put.push(updated);
                }
            }
        }
        cascade_deleted_groups(existing_groups, &mut plan);
        members.extend(to_add);
    }

    let mut updated = orig.clone();
    set_members(&mut updated, members);
    let cur_lib = updated.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
    if cur_lib.is_empty() {
        let norm_lib = normalize_design_block_lib_id(lib_id);
        if !norm_lib.is_empty() {
            updated.set(list("lib_id", [quote(&norm_lib)]));
        }
    }
    plan.put.push(updated);
    Ok(plan)
}

/// Explicit target+member add for `common.Groups.selectNewGroupMember`
/// (`common/dialogs/dialog_group_properties.cpp:154`):
/// - Permits adding a loose item or nesting another group `member_uuid` into `target_uuid`.
/// - Refuses if `member_uuid` is `target_uuid` or already directly/transitively inside `target_uuid`.
/// - Refuses if `member_uuid` is an ancestor group of `target_uuid` with KiCad's message
///   `"Cannot add this group because it already contains the current group."`.
/// - Detaches `member_uuid` from any previous parent group (preserving its leaves if it is a
///   group, and dissolving an emptied old parent) while preserving `target_uuid`'s metadata.
pub(crate) fn plan_add_group_member(
    existing_groups: &HashMap<String, Sexpr>,
    target_uuid: &str,
    member_uuid: &str,
) -> Result<GroupPlan, String> {
    if !existing_groups.contains_key(target_uuid) {
        return Err("Target group no longer exists.".into());
    }
    if member_uuid.is_empty() {
        return Err("Selected item has no UUID.".into());
    }
    if member_uuid == target_uuid {
        return Err("Item is already in the group.".into());
    }
    let mut parent_of: HashMap<String, String> = HashMap::new();
    for (g_uuid, g_node) in existing_groups {
        for m in member_uuids(g_node) {
            parent_of.insert(m, g_uuid.clone());
        }
    }
    // Ancestor cycle check: walk upward from target_uuid.
    let mut cur = parent_of.get(target_uuid).map(String::as_str);
    let mut seen = HashSet::new();
    while let Some(p) = cur {
        if p == member_uuid {
            return Err("Cannot add this group because it already contains the current group.".into());
        }
        if !seen.insert(p) {
            break;
        }
        cur = parent_of.get(p).map(String::as_str);
    }
    // Already-contained check: walk upward from member_uuid.
    let mut cur = parent_of.get(member_uuid).map(String::as_str);
    let mut seen = HashSet::new();
    while let Some(p) = cur {
        if p == target_uuid {
            return Err("Item is already in the group.".into());
        }
        if !seen.insert(p) {
            break;
        }
        cur = parent_of.get(p).map(String::as_str);
    }
    plan_design_block_extend_group(existing_groups, target_uuid, "", &[member_uuid.to_owned()])
}

/// Snapshot of a single group's editable properties (`common/dialogs/dialog_group_properties.cpp`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GroupPropertiesInfo {
    pub uuid: String,
    pub name: String,
    pub locked: bool,
    pub lib_id: String,
    pub members: Vec<(String, String)>,
}

fn group_is_locked(group: &Sexpr) -> bool {
    if let Some(node) = group.get("locked") {
        let v = node.arg(0);
        return v.is_empty() || v == "yes" || v == "true";
    }
    group
        .items()
        .iter()
        .skip(1)
        .any(|n| matches!(n, Sexpr::Atom(a) if a == "locked"))
}

/// Normalize a design block library link exactly like KiCad 17.4
/// `LIB_ID::Parse(raw, /*aFix=*/true)` + `LIB_ID::Format()` (`common/lib_id.cpp:65-103,205-225`):
/// splits on the first `:` into `(lib, item)` and replaces each illegal item character
/// (`<>\"\\:\t\n\r`) with `_`.
pub(crate) fn normalize_design_block_lib_id(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    const FORBIDDEN: &[char] = &['<', '>', '"', '\\', ':', '\t', '\n', '\r'];
    let fix = |s: &str| -> String {
        s.chars()
            .map(|c| if FORBIDDEN.contains(&c) { '_' } else { c })
            .collect()
    };
    match raw.split_once(':') {
        Some((lib, item)) if !lib.is_empty() => format!("{lib}:{}", fix(item)),
        Some((_, item)) => fix(item),
        None => fix(raw),
    }
}

/// Inspect the single group selected in `entered_group` scope for `common.Groups.groupProperties`.
pub(crate) fn inspect_group_properties(
    existing_groups: &HashMap<String, Sexpr>,
    selected_uuids: &[String],
    entered_group: Option<&str>,
) -> R<GroupPropertiesInfo> {
    let reduced = reduce_selection_in_scope(existing_groups, selected_uuids, entered_group);
    if reduced.len() != 1 {
        return Err("Group Properties: select a single group".into());
    }
    let target_uuid = &reduced[0];
    let Some(node) = existing_groups.get(target_uuid) else {
        return Err("Group Properties: select a single group".into());
    };
    let members = member_uuids(node)
        .into_iter()
        .map(|u| (u.clone(), u))
        .collect();
    Ok(GroupPropertiesInfo {
        uuid: target_uuid.clone(),
        name: node.arg(0),
        locked: group_is_locked(node),
        lib_id: node.get("lib_id").map(|n| n.arg(0)).unwrap_or_default(),
        members,
    })
}

/// Pure planner for `common.Groups.groupProperties`: updates name, optional PCB `locked`,
/// `lib_id` design block link, and optional `keep_members` while preserving `uuid` and custom
/// properties. Passing `locked = None` (Schematic) leaves any existing `locked` child untouched.
/// If `keep_members` is `Some(&[])`, deletes the empty group and cascades to outer parents.
pub(crate) fn plan_group_properties(
    existing_groups: &HashMap<String, Sexpr>,
    target_uuid: &str,
    name: &str,
    locked: Option<bool>,
    lib_id: &str,
    keep_members: Option<&[String]>,
) -> R<GroupPlan> {
    let lib_id = normalize_design_block_lib_id(lib_id);
    let orig = existing_groups
        .get(target_uuid)
        .ok_or_else(|| "Group Properties: group no longer exists".to_string())?;
    let mut plan = GroupPlan::default();
    if let Some(kept) = keep_members
        && kept.is_empty()
    {
        plan.gone_uuids.push(target_uuid.to_owned());
        cascade_deleted_groups(existing_groups, &mut plan);
        return Ok(plan);
    }
    let mut out = orig.clone();
    {
        let items = out.items_mut();
        if matches!(items.get(1), Some(Sexpr::Atom(_))) {
            items[1] = quote(name);
        } else {
            items.insert(1, quote(name));
        }
    }
    if let Some(lock) = locked {
        out.items_mut().retain(|n| {
            n.key() != "locked" && !matches!(n, Sexpr::Atom(a) if a == "locked")
        });
        if lock {
            let at = out
                .items()
                .iter()
                .position(|n| n.key() == "uuid" || n.key() == "id")
                .map(|i| i + 1)
                .unwrap_or(2);
            out.items_mut().insert(at, list("locked", [atom("yes")]));
        }
    }
    out.items_mut().retain(|n| n.key() != "lib_id");
    if !lib_id.is_empty() {
        let at = out
            .items()
            .iter()
            .position(|n| n.key() == "members")
            .unwrap_or(out.items().len());
        out.items_mut().insert(at, list("lib_id", [quote(&lib_id)]));
    }
    if let Some(kept) = keep_members {
        set_members(&mut out, kept.to_vec());
    }
    plan.put.push(out);
    Ok(plan)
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
            None,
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

        // Selecting named Inner={a,b} plus loose d outside all groups creates Outer={inner, d},
        // preserving Inner's UUID and members (pcb_group_tool.cpp:187-223).
        let inner_only = HashMap::from([mk_group("inner", &["a", "b"])]);
        let p_wrap = plan_group_items(
            &inner_only,
            &["a".into(), "b".into(), "d".into()],
            None,
            false,
            true,
            "outer".into(),
        )
        .unwrap();
        assert!(p_wrap.gone_uuids.is_empty());
        assert_eq!(p_wrap.put.len(), 1);
        assert_eq!(group_uuid(&p_wrap.put[0]).as_deref(), Some("outer"));
        assert_eq!(member_uuids(&p_wrap.put[0]), vec!["d", "inner"]);

        // Emptying old group while entered deletes it in the same batch.
        let single = HashMap::from([mk_group("g1", &["u1"])]);
        let plan2 = plan_group_items(&single, &["u1".into(), "u2".into()], Some("g1"), false, false, "g2".into()).unwrap();
        assert_eq!(plan2.gone_uuids, vec!["g1"]);
        assert_eq!(plan2.put.len(), 1);
        assert!(plan2.put[0].get("locked").is_none());

        // Fewer than 2 items refuses.
        assert!(plan_group_items(&existing, &["u1".into()], None, false, true, "g3".into()).is_err());
        assert!(plan_group_items(&existing, &["u1".into(), "u1".into()], None, false, true, "g3".into()).is_err());
    }

    #[test]
    fn nested_group_ungroup_add_and_remove_respect_entered_scope() {
        // Outer = { Inner = { a, b }, d }
        let nested = HashMap::from([
            mk_group("inner", &["a", "b"]),
            mk_group("outer", &["inner", "d"]),
        ]);

        // 1. Outside entered mode, selecting Outer as leaves [a, b, d]:
        //    Ungroup deletes Outer (leaving Inner intact).
        let u_outer = plan_ungroup_items(&nested, &["a".into(), "b".into(), "d".into()], None).unwrap();
        assert_eq!(u_outer.gone_uuids, vec!["outer"]);
        assert!(u_outer.put.is_empty());

        //    Add with loose e targets Outer and adds only e (leaving Inner and d untouched).
        let a_outer = plan_add_to_group(&nested, &["a".into(), "b".into(), "d".into(), "e".into()], None).unwrap();
        assert!(a_outer.gone_uuids.is_empty());
        assert_eq!(a_outer.put.len(), 1);
        assert_eq!(group_uuid(&a_outer.put[0]).as_deref(), Some("outer"));
        assert_eq!(member_uuids(&a_outer.put[0]), vec!["d", "e", "inner"]);

        // 2. Entered in Outer, selecting Inner as leaves [a, b]:
        //    Remove removes Inner from Outer; Inner survives independently and Outer retains d.
        let r_inner = plan_remove_from_group(&nested, &["a".into(), "b".into()], Some("outer")).unwrap();
        assert!(r_inner.gone_uuids.is_empty());
        assert_eq!(r_inner.put.len(), 1);
        assert_eq!(group_uuid(&r_inner.put[0]).as_deref(), Some("outer"));
        assert_eq!(member_uuids(&r_inner.put[0]), vec!["d"]);

        // 3. Entered in Inner, selecting [a, b]:
        //    Remove empties & deletes Inner and cascades Inner out of Outer (Outer retains d).
        let r_leaves = plan_remove_from_group(&nested, &["a".into(), "b".into()], Some("inner")).unwrap();
        assert_eq!(r_leaves.gone_uuids, vec!["inner"]);
        assert_eq!(r_leaves.put.len(), 1);
        assert_eq!(group_uuid(&r_leaves.put[0]).as_deref(), Some("outer"));
        assert_eq!(member_uuids(&r_leaves.put[0]), vec!["d"]);

        // 4. Removing the sole member of a nested group whose outer has only that nested group deletes both.
        let solo = HashMap::from([mk_group("g1", &["a"]), mk_group("outer", &["g1"])]);
        let p2 = plan_remove_from_group(&solo, &["a".into()], Some("g1")).unwrap();
        assert_eq!(p2.gone_uuids, vec!["g1", "outer"]);
        assert!(p2.put.is_empty());

        // 5. Removing ungrouped item refuses.
        assert!(plan_remove_from_group(&nested, &["u9".into()], None).is_err());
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
    fn group_properties_inspect_and_plan_respect_scope_locked_and_lib_id() {
        let g_inner = crate::editors::sexpr::parse(
            r#"(group "InnerName" (uuid "inner") (locked yes) (lib_id "Blocks:Power") (members "a" "b") (property "Role" "PSU"))"#,
        )
        .unwrap();
        let g_outer = crate::editors::sexpr::parse(
            r#"(group "OuterName" (uuid "outer") (members "inner"))"#,
        )
        .unwrap();
        let g_legacy = crate::editors::sexpr::parse(
            r#"(group "" (uuid "legacy") locked (members "x"))"#,
        )
        .unwrap();
        let existing = HashMap::from([
            ("inner".into(), g_inner.clone()),
            ("outer".into(), g_outer),
            ("legacy".into(), g_legacy),
        ]);

        // Outside any entered group: leaves [a, b] promote to Outer (singleton nested group).
        let info_outer = inspect_group_properties(&existing, &["a".into(), "b".into()], None).unwrap();
        assert_eq!(info_outer.uuid, "outer");
        assert_eq!(info_outer.name, "OuterName");
        assert!(!info_outer.locked);
        assert_eq!(info_outer.lib_id, "");
        assert_eq!(info_outer.members.len(), 1);

        // Inside Outer: leaves [a, b] promote to Inner (forbidding Outer).
        let info_inner =
            inspect_group_properties(&existing, &["a".into(), "b".into()], Some("outer")).unwrap();
        assert_eq!(info_inner.uuid, "inner");
        assert_eq!(info_inner.name, "InnerName");
        assert!(info_inner.locked);
        assert_eq!(info_inner.lib_id, "Blocks:Power");
        assert_eq!(info_inner.members.len(), 2);

        // Legacy bare `locked` atom is recognized as locked.
        let info_legacy = inspect_group_properties(&existing, &["x".into()], None).unwrap();
        assert!(info_legacy.locked);

        // Rejects empty, loose item, partial member, group+loose, or two groups.
        assert!(inspect_group_properties(&existing, &[], None).is_err());
        assert!(inspect_group_properties(&existing, &["loose".into()], None).is_err());
        assert!(inspect_group_properties(&existing, &["a".into()], Some("inner")).is_err());
        assert!(inspect_group_properties(&existing, &["a".into(), "b".into(), "loose".into()], None).is_err());
        assert!(inspect_group_properties(&existing, &["outer".into(), "legacy".into()], None).is_err());

        // PCB edit: rename, unlock, change lib_id, drop member "b"; preserves uuid & custom property.
        let plan_pcb = plan_group_properties(
            &existing,
            "inner",
            "Renamed",
            Some(false),
            "MyLib:Reg",
            Some(&["a".into()]),
        )
        .unwrap();
        assert!(plan_pcb.gone_uuids.is_empty());
        let edited_pcb = &plan_pcb.put[0];
        assert_eq!(edited_pcb.arg(0), "Renamed");
        assert!(!group_is_locked(edited_pcb));
        assert!(edited_pcb.get("locked").is_none());
        assert_eq!(edited_pcb.get("lib_id").unwrap().arg(0), "MyLib:Reg");
        assert_eq!(group_uuid(edited_pcb).as_deref(), Some("inner"));
        assert_eq!(member_uuids(edited_pcb), vec!["a"]);
        assert_eq!(edited_pcb.get("property").unwrap().arg(0), "Role");

        // PCB re-lock and clear lib_id.
        let updated_map = HashMap::from([("inner".into(), edited_pcb.clone())]);
        let relocked = &plan_group_properties(&updated_map, "inner", "Relocked", Some(true), "", None)
            .unwrap()
            .put[0];
        assert!(group_is_locked(relocked));
        assert_eq!(relocked.get("locked").unwrap().arg(0), "yes");
        assert!(relocked.get("lib_id").is_none());

        // Schematic edit (`locked = None`) preserves existing `(locked yes)` untouched.
        let edited_sch = &plan_group_properties(&existing, "inner", "SchName", None, "", None)
            .unwrap()
            .put[0];
        assert_eq!(edited_sch.arg(0), "SchName");
        assert!(group_is_locked(edited_sch));
        assert!(edited_sch.get("lib_id").is_none());

        // Removing all members from inner deletes inner and cascades to singleton outer.
        let emptied = plan_group_properties(&existing, "inner", "InnerName", Some(false), "", Some(&[])).unwrap();
        assert_eq!(emptied.gone_uuids, vec!["inner", "outer"]);
        assert!(emptied.put.is_empty());

        // Design block links are normalized like KiCad 17.4 `LIB_ID::Parse(link, true)`.
        let fixed = &plan_group_properties(&existing, "inner", "Ok", Some(false), "Blocks:Power:3V", None)
            .unwrap()
            .put[0];
        assert_eq!(fixed.get("lib_id").unwrap().arg(0), "Blocks:Power_3V");
        assert_eq!(normalize_design_block_lib_id("PlainBlock"), "PlainBlock");
        assert_eq!(normalize_design_block_lib_id(":OnlyItem"), "OnlyItem");
        assert_eq!(normalize_design_block_lib_id("Lib:Bad\"Item<1>"), "Lib:Bad_Item_1_");
        assert_eq!(normalize_design_block_lib_id(""), "");
    }

    #[test]
    fn design_block_create_link_and_extend_plans_detaching_previous_group() {
        let old_g = crate::editors::sexpr::parse(
            r#"(group "Old" (uuid "g-old") (members "s-1" "s-other"))"#,
        )
        .unwrap();
        let target_g = crate::editors::sexpr::parse(
            r#"(group "Stage" (uuid "g-stage") (members "s-2"))"#,
        )
        .unwrap();
        let mut groups = HashMap::new();
        groups.insert("g-old".into(), old_g);
        groups.insert("g-stage".into(), target_g);

        // 1. Create linked group detaches s-1 from g-old and writes lib_id on new group
        let created = plan_design_block_create_group(
            &groups,
            "MyBlk",
            "Demo:MyBlk",
            &["s-1".into(), "w-1".into()],
            "g-new".into(),
        )
        .unwrap();
        assert!(created.gone_uuids.is_empty());
        let new_g = created
            .put
            .iter()
            .find(|n| group_uuid(n).as_deref() == Some("g-new"))
            .unwrap();
        assert_eq!(new_g.arg(0), "MyBlk");
        assert_eq!(new_g.get("lib_id").unwrap().arg(0), "Demo:MyBlk");
        assert_eq!(member_uuids(new_g), vec!["s-1", "w-1"]);
        let updated_old = created
            .put
            .iter()
            .find(|n| group_uuid(n).as_deref() == Some("g-old"))
            .unwrap();
        assert_eq!(member_uuids(updated_old), vec!["s-other"]);

        // 2. Link existing unlinked group sets lib_id without altering members
        let linked = plan_design_block_link_group(&groups, "g-stage", "Demo:Stage").unwrap();
        assert_eq!(linked.put.len(), 1);
        assert_eq!(linked.put[0].get("lib_id").unwrap().arg(0), "Demo:Stage");
        assert_eq!(member_uuids(&linked.put[0]), vec!["s-2"]);

        // 3. Extend unlinked group adds extra s-1 (detaching from g-old) AND sets lib_id
        let extended = plan_design_block_extend_group(
            &groups,
            "g-stage",
            "Demo:Stage",
            &["s-1".into()],
        )
        .unwrap();
        let ext_g = extended
            .put
            .iter()
            .find(|n| group_uuid(n).as_deref() == Some("g-stage"))
            .unwrap();
        assert_eq!(ext_g.get("lib_id").unwrap().arg(0), "Demo:Stage");
        assert_eq!(member_uuids(ext_g), vec!["s-1", "s-2"]);

        // 4. Dead group members: pruning lets selection promote to group, ignores all-dead groups,
        //    and link/extend never write dead members back.
        let mut with_dead = HashMap::new();
        with_dead.insert(
            "g-partial".into(),
            crate::editors::sexpr::parse(
                r#"(group "PreGroup" (uuid "g-partial") (members "s-1" "dead-wire" "s-2"))"#,
            )
            .unwrap(),
        );
        with_dead.insert(
            "g-alldead".into(),
            crate::editors::sexpr::parse(
                r#"(group "Ghost" (uuid "g-alldead") (members "dead-only"))"#,
            )
            .unwrap(),
        );
        let live: HashSet<String> = ["s-1", "s-2", "s-3", "g-partial", "g-alldead"]
            .into_iter()
            .map(String::from)
            .collect();
        prune_dead_group_members(&mut with_dead, &live);
        assert_eq!(
            reduce_selection_in_scope(&with_dead, &["s-1".into(), "s-2".into()], None),
            vec!["g-partial".to_string()]
        );
        // All-dead group never promotes even on empty or unrelated selection.
        assert_eq!(
            reduce_selection_in_scope(&with_dead, &["s-3".into()], None),
            vec!["s-3".to_string()]
        );
        // Link and extend never write dead-wire back.
        let linked_clean = plan_design_block_link_group(&with_dead, "g-partial", "Demo:PreGroup").unwrap();
        assert_eq!(member_uuids(&linked_clean.put[0]), vec!["s-1", "s-2"]);
        let ext_clean =
            plan_design_block_extend_group(&with_dead, "g-partial", "Demo:PreGroup", &["s-3".into()])
                .unwrap();
        assert_eq!(member_uuids(&ext_clean.put[0]), vec!["s-1", "s-2", "s-3"]);
    }

    #[test]
    #[ignore = "Requires libkicad_blood.so (set KICAD_BLOOD_LIB)"]
    fn schematic_group_ungroup_add_remove_empty_group_one_undo_each() {
        let tmp = tempfile::tempdir().unwrap();
        let sch_path = tmp.path().join("g.kicad_sch");
        let u_w1 = "11111111-1111-4111-8111-111111111101";
        let u_w2 = "11111111-1111-4111-8111-111111111102";
        let u_w3 = "11111111-1111-4111-8111-111111111103";
        let u_g0 = "22222222-2222-4222-8222-222222222201";
        let src = format!(
            r#"(kicad_sch
  (version 20261130)
  (generator "eeschema")
  (generator_version "10.0")
  (uuid "00000000-0000-4000-8000-000000000001")
  (paper "A4")
  (lib_symbols)
  (wire (pts (xy 10 10) (xy 20 10)) (stroke (width 0) (type default)) (uuid "{u_w1}"))
  (wire (pts (xy 10 20) (xy 20 20)) (stroke (width 0) (type default)) (uuid "{u_w2}"))
  (wire (pts (xy 10 30) (xy 20 30)) (stroke (width 0) (type default)) (uuid "{u_w3}"))
  (group "Seed" (uuid "{u_g0}") (members "{u_w1}" "{u_w2}"))
  (sheet_instances (path "/" (page "1")))
  (embedded_fonts no)
)
"#
        );
        std::fs::write(&sch_path, &src).unwrap();
        let mut doc = crate::engine::Document::open(&sch_path).unwrap();
        let id_of = |doc: &mut crate::engine::Document, target: &str| -> u64 {
            let scene = doc.scene().unwrap();
            for item in scene.items() {
                if doc.uuid(item.id).ok().as_deref() == Some(target) {
                    return item.id;
                }
            }
            panic!("uuid {target} not found in scene");
        };
        let groups_in = |doc: &mut crate::engine::Document| -> Vec<(String, Vec<String>)> {
            let t = doc.text().unwrap();
            let tree = crate::editors::sexpr::parse(&t).unwrap();
            tree.all("group")
                .map(|g| (g.arg(0), member_uuids(g)))
                .collect()
        };

        let id1 = id_of(&mut doc, u_w1);
        let id2 = id_of(&mut doc, u_w2);
        let id3 = id_of(&mut doc, u_w3);

        // Initial: 1 group "Seed" with [u_w1, u_w2]
        assert_eq!(groups_in(&mut doc).len(), 1);

        // 1. Add u_w3 to existing group Seed -> 3 members, 1 undo restores 2 members
        doc.group_op(GroupOp::Add(vec![id1, id2, id3], None)).unwrap();
        assert_eq!(groups_in(&mut doc)[0].1.len(), 3);
        doc.undo().unwrap();
        assert_eq!(groups_in(&mut doc)[0].1.len(), 2);

        // 2. Remove u_w1 (shrinks Seed to 1 member), 1 undo restores 2 members
        doc.group_op(GroupOp::Remove(vec![id1], None)).unwrap();
        assert_eq!(groups_in(&mut doc)[0].1.len(), 1);
        doc.undo().unwrap();
        assert_eq!(groups_in(&mut doc)[0].1.len(), 2);

        // 3. Ungroup Seed -> deletes Seed via `gone` (synthetic Raw UUID), 1 undo restores Seed
        doc.group_op(GroupOp::Ungroup(vec![id1, id2], None)).unwrap();
        assert!(groups_in(&mut doc).is_empty(), "ungroup must delete Seed");
        doc.undo().unwrap();
        assert_eq!(groups_in(&mut doc).len(), 1, "1 undo restores ungrouped Seed");

        // 4. Take ALL members of Seed (u_w1, u_w2) + u_w3 into NewG -> Seed becomes empty and is
        //    deleted via `gone`, leaving only NewG; 1 undo restores original Seed cleanly!
        doc.group_op(GroupOp::DesignBlockCreate {
            name: "NewG".into(),
            lib_id: "Demo:NewG".into(),
            member_uuids: vec![u_w1.into(), u_w2.into(), u_w3.into()],
        })
        .unwrap();
        let after_create = groups_in(&mut doc);
        assert_eq!(after_create.len(), 1, "empty Seed must be deleted");
        assert_eq!(after_create[0].0, "NewG");
        doc.undo().unwrap();
        let after = groups_in(&mut doc);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].0, "Seed");
        assert_eq!(after[0].1.len(), 2);

        // 5. Deleting a member via Edit::Delete removes it from Seed in the same undo step;
        //    deleting the last member removes Seed itself; one undo restores each cleanly!
        doc.apply(&crate::engine::Edit::Delete { ids: vec![id1] }).unwrap();
        let after_del1 = groups_in(&mut doc);
        assert_eq!(after_del1.len(), 1);
        assert_eq!(after_del1[0].1, vec![u_w2.to_string()]);
        doc.undo().unwrap();
        let after_undo1 = groups_in(&mut doc);
        assert_eq!(after_undo1.len(), 1);
        assert_eq!(after_undo1[0].1.len(), 2);

        doc.apply(&crate::engine::Edit::Delete { ids: vec![id1, id2] }).unwrap();
        assert!(groups_in(&mut doc).is_empty(), "deleting all members must remove the empty group");
        doc.undo().unwrap();
        let after_undo2 = groups_in(&mut doc);
        assert_eq!(after_undo2.len(), 1);
        assert_eq!(after_undo2[0].0, "Seed");
        assert_eq!(after_undo2[0].1.len(), 2);
    }

    #[test]
    fn plan_settle_groups_respects_overlay_and_born_pieces() {
        let mut current: HashMap<String, Sexpr> = [
            // Overlay already updated O -> {w4} and marked S as deleted; settle must not re-add w3.
            mk_group("g-o", &["w4"]),
            mk_group("g-s", &["w1", "w2"]),
            mk_group("g-new", &["w1", "w2", "w3"]),
        ]
        .into_iter()
        .collect();
        let deleted: HashSet<String> = ["g-s".into()].into_iter().collect();
        let plan = plan_settle_groups(&current, &deleted, &HashMap::new());
        assert!(plan.put.is_empty());
        assert!(plan.gone_uuids.is_empty());

        // Sole wire in G replaced by a born piece keeps G alive with the new piece.
        current.clear();
        let single: HashMap<String, Sexpr> = [mk_group("g-sole", &["w-old"])].into_iter().collect();
        let deleted2: HashSet<String> = ["w-old".into()].into_iter().collect();
        let mut add = HashMap::new();
        add.insert("g-sole".into(), vec!["w-new".into()]);
        let plan2 = plan_settle_groups(&single, &deleted2, &add);
        assert!(plan2.gone_uuids.is_empty());
        assert_eq!(plan2.put.len(), 1);
        assert_eq!(member_uuids(&plan2.put[0]), vec!["w-new"]);
    }

    #[test]
    #[ignore = "requires libkicad_blood.so"]
    fn real_engine_nested_design_block_create_same_uuid_replace_and_break_wire() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested_settle.kicad_sch");
        let u_w1 = "11111111-1111-4111-8111-111111111101";
        let u_w2 = "11111111-1111-4111-8111-111111111102";
        let u_w3 = "11111111-1111-4111-8111-111111111103";
        let u_w4 = "11111111-1111-4111-8111-111111111104";
        let u_w5 = "11111111-1111-4111-8111-111111111105";
        let u_s = "22222222-2222-4222-8222-222222222201";
        let u_o = "22222222-2222-4222-8222-222222222202";
        let u_sole = "22222222-2222-4222-8222-222222222203";
        let sch = format!(
            r#"(kicad_sch
  (version 20250114)
  (generator "eeschema")
  (generator_version "10.0")
  (uuid "00000000-0000-4000-8000-000000000001")
  (paper "A4")
  (lib_symbols)
  (wire (pts (xy 10 10) (xy 30 10)) (stroke (width 0) (type default)) (uuid "{u_w1}"))
  (wire (pts (xy 10 20) (xy 30 20)) (stroke (width 0) (type default)) (uuid "{u_w2}"))
  (wire (pts (xy 10 30) (xy 30 30)) (stroke (width 0) (type default)) (uuid "{u_w3}"))
  (wire (pts (xy 10 40) (xy 30 40)) (stroke (width 0) (type default)) (uuid "{u_w4}"))
  (wire (pts (xy 10 50) (xy 30 50)) (stroke (width 0) (type default)) (uuid "{u_w5}"))
  (group "S" (uuid "{u_s}") (members "{u_w1}" "{u_w2}"))
  (group "O" (uuid "{u_o}") (members "{u_s}" "{u_w3}" "{u_w4}"))
  (group "Sole" (uuid "{u_sole}") (members "{u_w5}"))
)
"#
        );
        std::fs::write(&path, sch).unwrap();

        let groups_of_text = |text: &str| -> BTreeMap<String, Vec<String>> {
            let tree = crate::editors::sexpr::parse(text).unwrap();
            tree.all("group")
                .map(|g| {
                    let mut m = member_uuids(g);
                    m.sort();
                    (g.arg(0), m)
                })
                .collect()
        };

        // 1. Nested example: O{S, w3, w4}, S{w1, w2}; DesignBlockCreate with [w1, w2, w3].
        //    Expected: S gone, O -> {w4}, New -> {w1, w2, w3} (w3 must NOT stay in O).
        let mut doc = crate::engine::Document::open_shared(&path).unwrap();
        doc.group_op(GroupOp::DesignBlockCreate {
            name: "New".into(),
            lib_id: "Demo:New".into(),
            member_uuids: vec![u_w1.into(), u_w2.into(), u_w3.into()],
        })
        .unwrap();
        let g = groups_of_text(&doc.text().unwrap());
        assert!(!g.contains_key("S"), "S must be deleted");
        assert_eq!(g.get("O").map(Vec::as_slice), Some(&[u_w4.to_string()][..]), "O must hold only w4, not w3");
        assert_eq!(
            g.get("New").map(Vec::as_slice),
            Some(&[u_w1.to_string(), u_w2.to_string(), u_w3.to_string()][..])
        );
        doc.undo().unwrap();
        let g_undo = groups_of_text(&doc.text().unwrap());
        assert_eq!(g_undo.get("S").map(Vec::as_slice), Some(&[u_w1.to_string(), u_w2.to_string()][..]));
        assert_eq!(
            g_undo.get("O").map(Vec::as_slice),
            Some(&[u_w3.to_string(), u_w4.to_string(), u_s.to_string()][..])
        );

        // 2. BreakWires on grouped wire w1 adds the new half to S in the same undo step.
        let id_w1 = doc
            .scene()
            .unwrap()
            .items()
            .iter()
            .find(|it| doc.uuid(it.id).ok().as_deref() == Some(u_w1))
            .unwrap()
            .id;
        doc.apply(&crate::engine::Edit::BreakWires {
            ids: vec![id_w1],
            at: [20., 10.],
            to: [20., 15.],
            more: vec![],
            slice: false,
        })
        .unwrap();
        let g_break = groups_of_text(&doc.text().unwrap());
        assert_eq!(g_break.get("S").unwrap().len(), 3, "broken wire piece must join S");
        doc.undo().unwrap();
        let g_break_undo = groups_of_text(&doc.text().unwrap());
        assert_eq!(g_break_undo.get("S").map(Vec::as_slice), Some(&[u_w1.to_string(), u_w2.to_string()][..]));

        // 3. Direct commit_batch tests:
        //    (a) Item in BOTH gone and put with the same UUID is replaced, not deleted -> stays in S.
        //    (b) Sole wire replaced by a born piece -> group Sole stays alive with the new piece.
        let mut raw_doc = super::open_doc(&path).unwrap();
        let raw_w1_id = raw_doc.stable[&uuid_words(u_w1).unwrap()];
        let raw_w1 = raw_doc.get(raw_w1_id).unwrap();
        let node_w1 = raw_doc.expression(raw_w1).unwrap();
        let batch_same_uuid = Batch {
            gone: vec![raw_w1],
            put: vec![node_w1],
            ..Default::default()
        };
        raw_doc.commit_batch("", "Replace in place", batch_same_uuid).unwrap();
        let t_same = super::decode_snapshot(raw_doc.render().unwrap()).unwrap();
        let g_same = groups_of_text(&t_same);
        assert_eq!(
            g_same.get("S").map(Vec::as_slice),
            Some(&[u_w1.to_string(), u_w2.to_string()][..]),
            "item in both gone and put with same UUID must stay in its group"
        );

        let raw_w5_id = raw_doc.stable[&uuid_words(u_w5).unwrap()];
        let raw_w5 = raw_doc.get(raw_w5_id).unwrap();
        let mut new_w5 = raw_doc.expression(raw_w5).unwrap();
        let u_w5_born = "11111111-1111-4111-8111-111111111199";
        new_w5.set(list("uuid", [quote(u_w5_born)]));
        let batch_born = Batch {
            gone: vec![raw_w5],
            put: vec![new_w5],
            born: vec![(u_w5_born.to_string(), raw_w5_id)],
            ..Default::default()
        };
        raw_doc.commit_batch("", "Replace wire with piece", batch_born).unwrap();
        let t_born = super::decode_snapshot(raw_doc.render().unwrap()).unwrap();
        let g_born = groups_of_text(&t_born);
        assert_eq!(
            g_born.get("Sole").map(Vec::as_slice),
            Some(&[u_w5_born.to_string()][..]),
            "group whose sole wire was replaced by a born piece must not disappear"
        );
    }

    #[test]
    #[ignore = "requires libkicad_blood.so"]
    fn real_engine_board_delete_last_member_removes_empty_group_one_undo() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("board_group_del.kicad_pcb");
        let u_seg = "33333333-3333-4333-8333-333333333301";
        let u_grp = "44444444-4444-4444-8444-444444444401";
        let pcb = format!(
            r#"(kicad_pcb
  (version 20241229)
  (generator "pcbnew")
  (generator_version "10.0")
  (general (thickness 1.6) (legacy_teardrops no))
  (paper "A4")
  (layers
    (0 "F.Cu" signal)
    (31 "B.Cu" signal)
    (44 "Edge.Cuts" user)
  )
  (setup (pad_to_mask_clearance 0))
  (net 0 "")
  (segment (start 10 10) (end 20 10) (width 0.25) (layer "F.Cu") (net 0) (uuid "{u_seg}"))
  (group "BG" (uuid "{u_grp}") (members "{u_seg}"))
)
"#
        );
        std::fs::write(&path, pcb).unwrap();

        let mut doc = crate::engine::Document::open_shared(&path).unwrap();
        let seg_id = doc
            .scene()
            .unwrap()
            .items()
            .iter()
            .find(|it| doc.uuid(it.id).ok().as_deref() == Some(u_seg))
            .unwrap()
            .id;

        doc.apply(&crate::engine::Edit::Delete { ids: vec![seg_id] }).unwrap();
        let after = doc.text().unwrap();
        let tree_after = crate::editors::sexpr::parse(&after).unwrap();
        assert_eq!(tree_after.all("segment").count(), 0, "segment must be deleted");
        assert_eq!(tree_after.all("group").count(), 0, "empty board group must be deleted in same undo step");

        doc.undo().unwrap();
        let restored = doc.text().unwrap();
        let tree_restored = crate::editors::sexpr::parse(&restored).unwrap();
        assert_eq!(tree_restored.all("segment").count(), 1, "one undo must restore segment");
        let grp = tree_restored.all("group").next().expect("one undo must restore board group");
        assert_eq!(grp.arg(0), "BG");
        assert_eq!(member_uuids(grp), vec![u_seg.to_string()]);
    }

    #[test]
    #[ignore = "requires libkicad_blood.so"]
    fn real_engine_spare_junction_settled_in_group_on_delete_and_move_one_undo() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spare_junction_group.kicad_sch");
        // Three wires meet at (20, 20) with a junction there.
        // Group "TJ" holds {w_branch, junc}. Deleting w_branch (or moving it away) leaves only
        // 2 wires at (20, 20), so `joints()` auto-deletes `junc` as `spare`.
        let u_w1 = "55555555-5555-4555-8555-555555555501";
        let u_w2 = "55555555-5555-4555-8555-555555555502";
        let u_wb = "55555555-5555-4555-8555-555555555503";
        let u_j = "55555555-5555-4555-8555-555555555504";
        let u_g = "66666666-6666-4666-8666-666666666601";
        let sch = format!(
            r#"(kicad_sch
  (version 20250114)
  (generator "eeschema")
  (generator_version "10.0")
  (uuid "00000000-0000-4000-8000-000000000002")
  (paper "A4")
  (lib_symbols)
  (wire (pts (xy 10 20) (xy 20 20)) (stroke (width 0) (type default)) (uuid "{u_w1}"))
  (wire (pts (xy 20 20) (xy 30 20)) (stroke (width 0) (type default)) (uuid "{u_w2}"))
  (wire (pts (xy 20 20) (xy 20 30)) (stroke (width 0) (type default)) (uuid "{u_wb}"))
  (junction (at 20 20) (diameter 0) (color 0 0 0 0) (uuid "{u_j}"))
  (group "TJ" (uuid "{u_g}") (members "{u_wb}" "{u_j}"))
)
"#
        );
        std::fs::write(&path, sch).unwrap();

        let mut doc = crate::engine::Document::open_shared(&path).unwrap();
        let id_wb = doc
            .scene()
            .unwrap()
            .items()
            .iter()
            .find(|it| doc.uuid(it.id).ok().as_deref() == Some(u_wb))
            .unwrap()
            .id;

        // 1. Delete w_branch -> spare junction u_j is auto-deleted -> group TJ becomes empty and is removed.
        doc.apply(&crate::engine::Edit::Delete { ids: vec![id_wb] }).unwrap();
        let after_del = doc.text().unwrap();
        let tree_del = crate::editors::sexpr::parse(&after_del).unwrap();
        assert_eq!(tree_del.all("wire").count(), 2, "branch wire must be deleted");
        assert_eq!(tree_del.all("junction").count(), 0, "spare junction must be auto-deleted");
        assert_eq!(tree_del.all("group").count(), 0, "empty group TJ must be deleted when its spare junction goes");

        // One undo restores all three: w_branch, junction, and group TJ with both members.
        doc.undo().unwrap();
        let restored = doc.text().unwrap();
        let tree_rest = crate::editors::sexpr::parse(&restored).unwrap();
        assert_eq!(tree_rest.all("wire").count(), 3, "1 undo must restore branch wire");
        assert_eq!(tree_rest.all("junction").count(), 1, "1 undo must restore junction");
        let grp = tree_rest.all("group").next().expect("1 undo must restore group TJ");
        assert_eq!(grp.arg(0), "TJ");
        let mut ms = member_uuids(grp);
        ms.sort();
        assert_eq!(ms, vec![u_wb.to_string(), u_j.to_string()]);

        // 2. Move w_branch away -> spare junction u_j is auto-deleted -> TJ shrinks to [u_wb] (no dead u_j).
        let id_wb2 = doc
            .scene()
            .unwrap()
            .items()
            .iter()
            .find(|it| doc.uuid(it.id).ok().as_deref() == Some(u_wb))
            .unwrap()
            .id;
        doc.apply(&crate::engine::Edit::Move {
            ids: vec![id_wb2],
            delta: [0., 10.],
        })
        .unwrap();
        let after_move = doc.text().unwrap();
        let tree_move = crate::editors::sexpr::parse(&after_move).unwrap();
        assert_eq!(tree_move.all("junction").count(), 0, "moving branch away must auto-delete spare junction");
        let grp_move = tree_move.all("group").next().expect("TJ must remain with w_branch");
        assert_eq!(member_uuids(grp_move), vec![u_wb.to_string()]);
        doc.undo().unwrap();
        let restored2 = doc.text().unwrap();
        let tree_rest2 = crate::editors::sexpr::parse(&restored2).unwrap();
        assert_eq!(tree_rest2.all("junction").count(), 1);
        let grp_rest2 = tree_rest2.all("group").next().unwrap();
        let mut ms2 = member_uuids(grp_rest2);
        ms2.sort();
        assert_eq!(ms2, vec![u_wb.to_string(), u_j.to_string()]);

        // 3. `commit_batch` / `commit_keyed` path with `batch.join = true`: moving `w_branch`
        //    away via `commit_batch` auto-deletes `spare` junction `u_j` and removes it from TJ.
        let mut raw_doc = super::open_doc(&path).unwrap();
        let raw_wb_id = raw_doc.stable[&uuid_words(u_wb).unwrap()];
        let mut moved_wb = raw_doc.expression(raw_doc.get(raw_wb_id).unwrap()).unwrap();
        moved_wb.set(super::board_edits::points(&[[20., 30.], [20., 40.]]).unwrap());
        let batch_join = Batch {
            put: vec![moved_wb],
            join: true,
            ..Default::default()
        };
        raw_doc.commit_batch("", "Move branch via batch", batch_join).unwrap();
        let after_batch = super::decode_snapshot(raw_doc.render().unwrap()).unwrap();
        let tree_batch = crate::editors::sexpr::parse(&after_batch).unwrap();
        assert_eq!(tree_batch.all("junction").count(), 0, "commit_keyed must auto-delete spare junction");
        let grp_batch = tree_batch.all("group").next().expect("TJ must remain with w_branch");
        assert_eq!(member_uuids(grp_batch), vec![u_wb.to_string()]);

        // 4. `placement.rs::insert` path (`Edit::BusEntry`): 3 wires + 1 bus + grouped junction at
        //    (50, 50) has `meet(before) == true` (`wires >= 3`); placing a bus_entry at (50, 50)
        //    makes `entries = 1, buses = 2`, so `meet(after) == false` and `joints()` returns
        //    `spare = [u_ja]`. `insert` removes the spare junction and deletes the now-empty group
        //    in one undo step.
        let path_ins = dir.path().join("insert_spare_junction.kicad_sch");
        let u_wa = "77777777-7777-4777-8777-777777777701";
        let u_wb2 = "77777777-7777-4777-8777-777777777704";
        let u_wc = "77777777-7777-4777-8777-777777777705";
        let u_bus = "77777777-7777-4777-8777-777777777706";
        let u_ja = "77777777-7777-4777-8777-777777777702";
        let u_ga = "77777777-7777-4777-8777-777777777703";
        let sch_ins = format!(
            r#"(kicad_sch
  (version 20250114)
  (generator "eeschema")
  (generator_version "10.0")
  (uuid "00000000-0000-4000-8000-000000000003")
  (paper "A4")
  (lib_symbols)
  (wire (pts (xy 40 50) (xy 50 50)) (stroke (width 0) (type default)) (uuid "{u_wa}"))
  (wire (pts (xy 50 50) (xy 60 50)) (stroke (width 0) (type default)) (uuid "{u_wb2}"))
  (wire (pts (xy 50 50) (xy 50 60)) (stroke (width 0) (type default)) (uuid "{u_wc}"))
  (bus (pts (xy 50 40) (xy 50 50)) (stroke (width 0) (type default)) (uuid "{u_bus}"))
  (junction (at 50 50) (diameter 0) (color 0 0 0 0) (uuid "{u_ja}"))
  (group "StrayJ" (uuid "{u_ga}") (members "{u_ja}"))
)
"#
        );
        std::fs::write(&path_ins, sch_ins).unwrap();
        let mut doc_ins = crate::engine::Document::open_shared(&path_ins).unwrap();
        doc_ins
            .apply(&crate::engine::Edit::BusEntry {
                at: [50., 50.],
                size: [2.54, 2.54],
            })
            .unwrap();
        let after_ins = doc_ins.text().unwrap();
        let tree_ins = crate::editors::sexpr::parse(&after_ins).unwrap();
        assert_eq!(tree_ins.all("junction").count(), 0, "insert must auto-delete spare junction");
        assert_eq!(tree_ins.all("group").count(), 0, "empty group StrayJ must be removed in same undo step");
        doc_ins.undo().unwrap();
        let rest_ins = doc_ins.text().unwrap();
        let tree_rest_ins = crate::editors::sexpr::parse(&rest_ins).unwrap();
        assert_eq!(tree_rest_ins.all("junction").count(), 1);
        let g_ins = tree_rest_ins.all("group").next().expect("1 undo must restore StrayJ");
        assert_eq!(member_uuids(g_ins), vec![u_ja.to_string()]);
    }

    #[test]
    #[ignore = "requires libkicad_blood.so"]
    fn real_engine_placement_insert_spare_junction_shrinks_group_extra_put_one_undo() {
        // Exercises `extra_put` in `placement.rs::insert`: grouped junction shares group "KeepJ"
        // with wire `u_wa`; placing `Edit::BusEntry` removes spare junction `u_ja` and shrinks
        // "KeepJ" to `[u_wa]` in the same undo step; 1 undo restores both `u_ja` and `[u_wa, u_ja]`.
        let dir = tempfile::tempdir().unwrap();
        let path_ins = dir.path().join("insert_spare_junction_keep.kicad_sch");
        let u_wa = "88888888-8888-4888-8888-888888888801";
        let u_wb = "88888888-8888-4888-8888-888888888802";
        let u_wc = "88888888-8888-4888-8888-888888888803";
        let u_bus = "88888888-8888-4888-8888-888888888804";
        let u_ja = "88888888-8888-4888-8888-888888888805";
        let u_ga = "88888888-8888-4888-8888-888888888806";
        let sch_ins = format!(
            r#"(kicad_sch
  (version 20250114)
  (generator "eeschema")
  (generator_version "10.0")
  (uuid "00000000-0000-4000-8000-000000000004")
  (paper "A4")
  (lib_symbols)
  (wire (pts (xy 40 50) (xy 50 50)) (stroke (width 0) (type default)) (uuid "{u_wa}"))
  (wire (pts (xy 50 50) (xy 60 50)) (stroke (width 0) (type default)) (uuid "{u_wb}"))
  (wire (pts (xy 50 50) (xy 50 60)) (stroke (width 0) (type default)) (uuid "{u_wc}"))
  (bus (pts (xy 50 40) (xy 50 50)) (stroke (width 0) (type default)) (uuid "{u_bus}"))
  (junction (at 50 50) (diameter 0) (color 0 0 0 0) (uuid "{u_ja}"))
  (group "KeepJ" (uuid "{u_ga}") (members "{u_wa}" "{u_ja}"))
)
"#
        );
        std::fs::write(&path_ins, sch_ins).unwrap();
        let mut doc_ins = crate::engine::Document::open_shared(&path_ins).unwrap();
        doc_ins
            .apply(&crate::engine::Edit::BusEntry {
                at: [50., 50.],
                size: [2.54, 2.54],
            })
            .unwrap();
        let after_ins = doc_ins.text().unwrap();
        let tree_ins = crate::editors::sexpr::parse(&after_ins).unwrap();
        assert_eq!(tree_ins.all("junction").count(), 0, "insert must auto-delete spare junction");
        let g_after = tree_ins.all("group").next().expect("KeepJ must stay with u_wa");
        assert_eq!(g_after.arg(0), "KeepJ");
        assert_eq!(
            member_uuids(g_after),
            vec![u_wa.to_string()],
            "KeepJ must drop spare junction u_ja and keep only u_wa"
        );

        doc_ins.undo().unwrap();
        let rest_ins = doc_ins.text().unwrap();
        let tree_rest = crate::editors::sexpr::parse(&rest_ins).unwrap();
        assert_eq!(tree_rest.all("junction").count(), 1, "1 undo must restore spare junction");
        let g_rest = tree_rest.all("group").next().expect("1 undo must restore KeepJ");
        let mut ms = member_uuids(g_rest);
        ms.sort();
        assert_eq!(ms, vec![u_wa.to_string(), u_ja.to_string()]);
    }

    #[test]
    fn group_op_group_creates_valid_uuid_group_and_undoes_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("group_create.kicad_pcb");
        let u1 = "11111111-1111-4111-8111-111111111101";
        let u2 = "11111111-1111-4111-8111-111111111102";
        let src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (gr_line (start 0 0) (end 10 0) (stroke (width 0.2) (type solid)) (layer "F.SilkS") (uuid "{u1}"))
  (gr_line (start 0 5) (end 10 5) (stroke (width 0.2) (type solid)) (layer "F.SilkS") (uuid "{u2}"))
)
"#
        );
        std::fs::write(&path, &src).unwrap();
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let before = doc.text().unwrap();
        let id1 = doc.find(u1).unwrap();
        let id2 = doc.find(u2).unwrap();
        let created = doc.group_op(GroupOp::Group(vec![id1, id2], None)).unwrap();
        assert!(!created.is_empty());
        let after = doc.text().unwrap();
        let parsed = crate::editors::sexpr::parse(&after).unwrap();
        let grp = parsed.all("group").next().expect("expected new group");
        let gu = group_uuid(grp).expect("expected non-empty group UUID");
        assert_eq!(gu.len(), 36, "expected standard UUID, got {gu:?}");
        let mut ms = member_uuids(grp);
        ms.sort();
        assert_eq!(ms, vec![u1.to_string(), u2.to_string()]);

        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);
    }

    #[test]
    fn plan_add_group_member_nests_sibling_group_refuses_ancestor_and_existing() {
        let mut groups = HashMap::new();
        groups.insert(
            "P".into(),
            crate::editors::sexpr::parse(r#"(group "P" (uuid "P") (members "G" "H"))"#).unwrap(),
        );
        groups.insert(
            "G".into(),
            crate::editors::sexpr::parse(
                r#"(group "G" (uuid "G") (locked yes) (lib_id "Lib:Blk") (members "a1" "a2"))"#,
            )
            .unwrap(),
        );
        groups.insert(
            "H".into(),
            crate::editors::sexpr::parse(r#"(group "H" (uuid "H") (members "b1" "b2"))"#).unwrap(),
        );

        // Nest sibling H into G: P becomes {G}, G gains H (preserving metadata), H keeps b1,b2.
        let plan = plan_add_group_member(&groups, "G", "H").unwrap();
        assert!(plan.gone_uuids.is_empty());
        let p_out = plan
            .put
            .iter()
            .find(|n| group_uuid(n).as_deref() == Some("P"))
            .expect("P must be updated");
        assert_eq!(member_uuids(p_out), vec!["G".to_string()]);
        let g_out = plan
            .put
            .iter()
            .find(|n| group_uuid(n).as_deref() == Some("G"))
            .expect("G must be updated");
        let mut g_mem = member_uuids(g_out);
        g_mem.sort();
        assert_eq!(g_mem, vec!["H".to_string(), "a1".to_string(), "a2".to_string()]);
        assert_eq!(g_out.arg(0), "G");
        assert!(g_out.flag("locked"));
        assert_eq!(g_out.get("lib_id").map(|n| n.arg(0)).as_deref(), Some("Lib:Blk"));
        // H itself is not rewritten or stripped of its leaves.
        assert!(plan.put.iter().all(|n| group_uuid(n).as_deref() != Some("H")));

        // Ancestor cycle: adding P into G must fail with KiCad's exact message.
        let err = plan_add_group_member(&groups, "G", "P").unwrap_err();
        assert_eq!(
            err,
            "Cannot add this group because it already contains the current group."
        );

        // Already-contained direct member and self must fail.
        assert!(plan_add_group_member(&groups, "G", "a1").unwrap_err().contains("already in the group"));
        assert!(plan_add_group_member(&groups, "G", "G").unwrap_err().contains("already in the group"));
        // Indirect descendant (b1 inside H inside P) is already in P.
        assert!(plan_add_group_member(&groups, "P", "b1").unwrap_err().contains("already in the group"));
    }

    #[test]
    fn schematic_groups_are_read_promoted_and_accept_add_member_with_undo() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sch_groups.kicad_sch");
        let u_w1 = "22222222-2222-4222-8222-222222222201";
        let u_w2 = "22222222-2222-4222-8222-222222222202";
        let u_w3 = "22222222-2222-4222-8222-222222222203";
        let u_g1 = "22222222-2222-4222-8222-222222222210";
        let src = format!(
            r#"(kicad_sch
  (version 20250114)
  (generator "eeschema")
  (generator_version "10.0")
  (uuid "00000000-0000-4000-8000-000000000009")
  (paper "A4")
  (lib_symbols)
  (wire (pts (xy 10 10) (xy 20 10)) (stroke (width 0) (type default)) (uuid "{u_w1}"))
  (wire (pts (xy 10 20) (xy 20 20)) (stroke (width 0) (type default)) (uuid "{u_w2}"))
  (wire (pts (xy 10 30) (xy 20 30)) (stroke (width 0) (type default)) (uuid "{u_w3}"))
  (group "G1" (uuid "{u_g1}") (members "{u_w1}" "{u_w2}"))
)
"#
        );
        std::fs::write(&path, &src).unwrap();
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let before = doc.text().unwrap();
        let w1 = doc.find(u_w1).unwrap();
        let w2 = doc.find(u_w2).unwrap();
        let w3 = doc.find(u_w3).unwrap();

        // Clicking a single member promotes to the whole schematic group.
        let mut promoted = doc.promote_in_group(&[w1], None).unwrap();
        promoted.sort_unstable();
        let mut expected = vec![w1, w2];
        expected.sort_unstable();
        assert_eq!(promoted, expected, "schematic group click must promote to all members");

        // Enter Group / Pick New Group Member resolves the schematic group ID, and `find(uuid)`
        // round-trips it while live.
        let gid = doc.enter_group_target(&[w1, w2], None).unwrap().expect("must find G1");
        assert_eq!(doc.find(u_g1).unwrap(), gid);
        assert_eq!(doc.uuid(gid).unwrap(), u_g1);
        assert!(doc.is_group(gid).unwrap());
        assert_eq!(doc.direct_parent_group(gid).unwrap(), None);
        assert_eq!(doc.child_group_in(w1, None).unwrap(), Some(gid));

        // Add loose wire w3 into schematic group G1 via AddMember.
        doc.group_op(GroupOp::AddMember { group_id: gid, member_id: w3 }).unwrap();
        assert_eq!(doc.find(u_g1).unwrap(), gid);
        let mut leaves = doc.group_leaves(&[gid]).unwrap();
        leaves.sort_unstable();
        let mut expected3 = vec![w1, w2, w3];
        expected3.sort_unstable();
        assert_eq!(leaves, expected3, "G1 must now include w3");

        // Ungrouping removes G1 so `find(u_g1)` must refuse it even though `stable` retains keys;
        // Undo restores G1 with the same `gid`.
        doc.group_op(GroupOp::Ungroup(vec![w1, w2, w3], None)).unwrap();
        assert!(doc.find(u_g1).is_err(), "ungrouped schematic group must not be found");
        doc.undo().unwrap();
        assert_eq!(doc.find(u_g1).unwrap(), gid);

        // Second Undo restores exact original schematic text.
        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);
        assert_eq!(doc.find(u_g1).unwrap(), gid);
    }
}
