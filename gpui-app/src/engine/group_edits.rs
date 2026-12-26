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
    Remove(Vec<u64>, Option<u64>),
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
}
