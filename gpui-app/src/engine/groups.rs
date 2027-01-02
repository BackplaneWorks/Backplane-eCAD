//! PCB groups have UUIDs and locks but no geometry. Keep the visible item
//! selectable by its own id, and resolve inherited locks to the group that
//! owns them so Unlock doesn't rewrite an unrelated member property.
use super::*;
use super::board_edits::{Batch, identity};
use std::collections::HashSet;
use crate::editors::sexpr::{Sexpr, list, quote};

#[derive(Clone, Debug)]
pub(super) struct SchGroupMeta {
    pub(super) hi: u64,
    pub(super) lo: u64,
    pub(super) name: String,
    pub(super) locked: bool,
}

#[derive(Clone, Default)]
pub(super) struct Groups {
    parent: HashMap<u64, u64>,
    count: HashMap<u64, usize>,
    /// The groups that have a tuning pattern or via stack in them, by its UUID. As those are not drawn,
    /// their tracks and vias count as members of the group.
    made: HashMap<(u64, u64), u64>,
    /// Schematic `(group ...)` metadata synthesized from serialized text (since `kicad_scene`
    /// only emits `KB_ITEM_GROUP` for boards, not schematics).
    sch_meta: HashMap<u64, SchGroupMeta>,
}

impl Groups {
    pub(super) fn read(doc: &mut Doc) -> R<Self> {
        let mut groups = Self::default();
        if doc.kind == KB_DOC_SCHEMATIC {
            // Fast check: skip S-expression parse when the schematic has no `(group ...)` nodes.
            let has_group = read(0, |p, n, r| unsafe {
                api().kb_doc_serialize(doc.h, p, n, r)
            })
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .is_some_and(|s| s.contains("(group"));
            if !has_group {
                return Ok(groups);
            }
            let (exprs, _) = doc.existing_group_map()?;
            // Pass 1: assign stable IDs and record metadata for every schematic group.
            let mut sch_ids: HashMap<String, u64> = HashMap::new();
            for (u, node) in &exprs {
                let Some((hi, lo)) = uuid_words(u) else { continue };
                let next = doc.stable.len() as u64 + 1;
                let id = *doc.stable.entry((hi, lo)).or_insert(next);
                sch_ids.insert(u.clone(), id);
                groups.sch_meta.insert(
                    id,
                    SchGroupMeta {
                        hi,
                        lo,
                        name: node.arg(0),
                        locked: node.flag("locked"),
                    },
                );
            }
            // Pass 2: link live member IDs (drawn items in `doc.index` or nested schematic groups).
            for (u, node) in &exprs {
                let Some(&id) = sch_ids.get(u) else { continue };
                let Some(members) = node.get("members") else { continue };
                let mut all = HashSet::new();
                for j in 1..members.items().len() {
                    let Some(key) = uuid_words(&members.arg(j - 1)) else { continue };
                    if let Some(&m) = doc.stable.get(&key)
                        && m != id
                        && (doc.index.contains_key(&m) || groups.sch_meta.contains_key(&m))
                    {
                        all.insert(key);
                        groups.parent.insert(m, id);
                    }
                }
                groups.count.insert(id, all.len());
            }
            return Ok(groups);
        }
        for (i, &raw) in doc.items.iter().enumerate() {
            if raw.kind != KB_ITEM_GROUP
                || raw.parent != KB_NONE
                || (raw.uuid_hi, raw.uuid_lo) == (0, 0)
            {
                continue;
            }
            let id = doc.ids[i];
            let node = doc.expression(raw)?;
            let Some(members) = node.get("members") else {
                continue;
            };
            // Some files name the tracks of a pattern next to it.
            let mut all = HashSet::new();
            for j in 1..members.items().len() {
                let Some(key) = uuid_words(&members.arg(j - 1)) else { continue };
                let drawn = |k: &(u64, u64)| doc.stable.get(k).copied().filter(|m| *m != id && doc.index.contains_key(m));
                if let Some(n) = doc.made_node(key) {
                    let within = via_stacks::members(&n);
                    all.extend(within.iter().copied());
                    groups.parent.extend(within.iter().filter_map(drawn).map(|m| (m, id)));
                    groups.made.insert(key, id);
                    if crate::editors::stitching::is(&n) {
                        // It is drawn itself, beside its vias.
                        all.insert(key);
                        groups.parent.extend(drawn(&key).map(|m| (m, id)));
                    }
                } else {
                    all.insert(key);
                    groups.parent.extend(drawn(&key).map(|m| (m, id)));
                }
            }
            groups.count.insert(id, all.len());
        }
        Ok(groups)
    }

    /// Strict direct parent group of `id` (never returning `id` itself even when `id` is a group).
    pub(super) fn direct_parent(&self, id: u64) -> Option<u64> {
        self.parent.get(&id).copied()
    }

    /// True if `ancestor` is a strict ancestor group of `descendant`.
    pub(super) fn is_ancestor(&self, ancestor: u64, descendant: u64) -> bool {
        let mut cur = descendant;
        for _ in 0..=self.count.len() {
            let Some(&p) = self.parent.get(&cur) else {
                return false;
            };
            if p == ancestor {
                return true;
            }
            cur = p;
        }
        false
    }

    pub(super) fn sch_uuid(&self, id: u64) -> Option<(u64, u64)> {
        self.sch_meta.get(&id).map(|m| (m.hi, m.lo))
    }

    pub(super) fn sch_locked(&self, id: u64) -> Option<bool> {
        self.sch_meta.get(&id).map(|m| m.locked)
    }

    /// Find the nearest group containing the entire selection. When expanding
    /// an already selected group, step out by one nesting level.
    pub(super) fn enclosing(&self, ids: &[u64], expand: bool) -> R<Option<(u64, Vec<u64>)>> {
        let Some(&first) = ids.first() else {
            return Ok(None);
        };
        if self.count.is_empty() {
            return Ok(None);
        }
        let selected: BTreeSet<_> = ids.iter().copied().collect();
        let mut children: HashMap<u64, Vec<u64>> = HashMap::new();
        for (&member, &parent) in &self.parent {
            children.entry(parent).or_default().push(member);
        }
        let mut current = if self.count.contains_key(&first) {
            Some(first)
        } else {
            self.parent.get(&first).copied()
        };
        let mut visited = BTreeSet::new();
        let mut last = None;
        while let Some(group) = current {
            if !visited.insert(group) {
                return Err("Circular group membership".into());
            }
            let mut pending = vec![group];
            let mut all = BTreeSet::new();
            let mut leaves = vec![];
            while let Some(id) = pending.pop() {
                if !all.insert(id) {
                    return Err("Circular group membership".into());
                }
                if let Some(&count) = self.count.get(&id) {
                    let direct = children.get(&id).map(Vec::as_slice).unwrap_or_default();
                    if direct.len() != count {
                        return Err("This group has missing members".into());
                    }
                    pending.extend_from_slice(direct);
                } else {
                    leaves.push(id);
                }
            }
            if selected.is_subset(&all) {
                leaves.sort_unstable();
                let complete = leaves.iter().all(|id| selected.contains(id));
                if !expand || !complete {
                    return Ok(Some((group, leaves)));
                }
                last = Some((group, leaves));
            }
            current = self.parent.get(&group).copied();
        }
        Ok(last)
    }

    /// Delete the non-drawing owners of fully selected groups in the same
    /// transaction. Explicitly included owners (Cut) are only sent once.
    pub(super) fn deletion(&self, ids: &[u64]) -> Vec<u64> {
        if self.count.is_empty() {
            return ids.to_vec();
        }
        let mut selected = BTreeSet::new();
        let mut out: Vec<_> = ids
            .iter()
            .copied()
            .filter(|&id| selected.insert(id))
            .collect();
        let mut pending = out.clone();
        let mut remaining = self.count.clone();
        while let Some(id) = pending.pop() {
            if let Some(parent) = self.parent.get(&id)
                && let Some(n) = remaining.get_mut(parent)
            {
                *n = n.saturating_sub(1);
                if *n == 0 && selected.insert(*parent) {
                    pending.push(*parent);
                    out.push(*parent);
                }
            }
        }
        out
    }

    /// These, with what is in the groups among them, however deep, in the place of those.
    pub(super) fn leaves(&self, ids: &[u64]) -> Vec<u64> {
        let mut children: HashMap<u64, Vec<u64>> = HashMap::new();
        if ids.iter().any(|id| self.count.contains_key(id)) {
            self.parent.iter().for_each(|(member, group)| children.entry(*group).or_default().push(*member));
        }
        children.values_mut().for_each(|all| all.sort_unstable());
        let (mut seen, mut out) = (HashSet::new(), vec![]);
        let mut pending: Vec<u64> = ids.iter().rev().copied().collect();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            if self.count.contains_key(&id) {
                pending.extend(children.get(&id).into_iter().flatten().rev());
            } else {
                out.push(id);
            }
        }
        out
    }

    pub(super) fn is_group(&self, id: u64) -> bool {
        self.count.contains_key(&id)
    }

    pub(super) fn contains_member(&self, id: u64) -> bool {
        self.parent.contains_key(&id)
    }

    /// The highest group containing `id` strictly below `entered` (whose direct parent is
    /// `entered`, or whose parent is `None` when `entered` is `None`), or `None` if `id` is a
    /// direct member of `entered` or not inside any group below `entered`.
    /// Matches KiCad's `PCB_GROUP::TopLevelGroup(item, m_enteredGroup)`.
    pub(super) fn child_group_in(&self, id: u64, entered: Option<u64>) -> Option<u64> {
        let mut cur = id;
        let mut last_group = None;
        for _ in 0..=self.count.len() {
            let Some(&p) = self.parent.get(&cur) else {
                return if entered.is_none() { last_group } else { None };
            };
            if entered == Some(p) {
                return last_group;
            }
            last_group = Some(p);
            cur = p;
        }
        None
    }

    /// Promote selected items to their highest group strictly below `entered` (outermost group
    /// when `entered` is `None`), expanding each promoted group to its leaf items while leaving
    /// direct members of `entered` (and ungrouped items) as-is.
    /// Deduplicates candidate groups so touching selection of a large group runs in O(N).
    pub(super) fn promote_in_group(
        &self,
        ids: &[u64],
        entered: Option<u64>,
        owner: impl Fn(u64) -> Option<u64>,
    ) -> Vec<u64> {
        if self.count.is_empty() {
            return ids.to_vec();
        }
        let children = self.children_map();
        let mut checked_groups: HashSet<u64> = HashSet::new();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for &id in ids {
            let check = owner(id).unwrap_or(id);
            if let Some(sub) = self.child_group_in(check, entered) {
                if !checked_groups.insert(sub) {
                    continue;
                }
                for (leaf, _) in self.leaves_with_depth_from(&children, sub) {
                    if seen.insert(leaf) {
                        out.push(leaf);
                    }
                }
            } else if seen.insert(id) {
                out.push(id);
            }
        }
        out
    }

    fn children_map(&self) -> HashMap<u64, Vec<u64>> {
        let mut children: HashMap<u64, Vec<u64>> = HashMap::new();
        for (&m, &p) in &self.parent {
            children.entry(p).or_default().push(m);
        }
        children.values_mut().for_each(|v| v.sort_unstable());
        children
    }

    fn leaves_with_depth_from(
        &self,
        children: &HashMap<u64, Vec<u64>>,
        gid: u64,
    ) -> Vec<(u64, usize)> {
        let mut seen = HashSet::new();
        let mut stack = vec![(gid, 0usize)];
        let mut out = Vec::new();
        while let Some((cur, d)) = stack.pop() {
            if !seen.insert(cur) {
                continue;
            }
            if self.count.contains_key(&cur) {
                if let Some(kids) = children.get(&cur) {
                    for &k in kids.iter().rev() {
                        stack.push((k, d + 1));
                    }
                }
            } else {
                out.push((cur, d));
            }
        }
        out
    }

    /// Each leaf under `gid` paired with its ancestor group count up to and including `gid`
    /// (1 for a direct member of `gid`, 2 for a member of a child group of `gid`, etc.) so each
    /// leaf's bounding box can be inflated by `0.25 mm * depth` before merging (`pcb_group.cpp:366-380`).
    #[cfg(test)]
    pub(super) fn leaves_with_depth(&self, gid: u64) -> Vec<(u64, usize)> {
        let children = self.children_map();
        self.leaves_with_depth_from(&children, gid)
    }

    /// Contained (`!touching`) marquee/lasso group filter (`pcb_selection_tool.cpp:1789-1824`):
    /// for any item belonging to a group `G` strictly below `entered`, keep `G`'s leaves ONLY if
    /// every leaf of `G` is present in `ids` AND `group_fits(G, &leaves_with_depth)` holds
    /// (merging each leaf's box inflated by `0.25 mm` per ancestor level); otherwise drop the
    /// item so neither `G` nor a partial member is selected.
    /// Deduplicates each candidate group `G` before traversal so `group_fits` runs at most once
    /// per distinct group (both accepted and rejected).
    pub(super) fn promote_contained_in_group(
        &self,
        ids: &[u64],
        entered: Option<u64>,
        owner: impl Fn(u64) -> Option<u64>,
        group_fits: impl Fn(u64, &[(u64, usize)]) -> bool,
    ) -> Vec<u64> {
        if self.count.is_empty() {
            return ids.to_vec();
        }
        let contained: HashSet<u64> = ids
            .iter()
            .copied()
            .flat_map(|id| [id, owner(id).unwrap_or(id)])
            .collect();
        let children = self.children_map();
        let mut checked_groups: HashSet<u64> = HashSet::new();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for &id in ids {
            let check = owner(id).unwrap_or(id);
            if let Some(sub) = self.child_group_in(check, entered) {
                if !checked_groups.insert(sub) {
                    continue;
                }
                let leaves = self.leaves_with_depth_from(&children, sub);
                if !leaves.is_empty()
                    && leaves.iter().all(|(l, _)| contained.contains(l))
                    && group_fits(sub, &leaves)
                {
                    for (leaf, _) in leaves {
                        if seen.insert(leaf) {
                            out.push(leaf);
                        }
                    }
                }
            } else if seen.insert(id) {
                out.push(id);
            }
        }
        out
    }

    /// Resolve the single group strictly below `entered` to enter for `EnterGroup`.
    /// Handles `Outer = { Inner = { A, B } }` (coincident leaf sets) by entering `Outer` first
    /// when `entered == None`, then `Inner` when `entered == Some(Outer)`.
    pub(super) fn enter_target(&self, ids: &[u64], entered: Option<u64>) -> Option<u64> {
        let &first = ids.first()?;
        let target = if self.is_group(first) && entered != Some(first) {
            self.child_group_in(first, entered).unwrap_or(first)
        } else {
            self.child_group_in(first, entered)?
        };
        let leaves: HashSet<u64> = self.leaves(&[target]).into_iter().collect();
        let selected: HashSet<u64> = ids.iter().copied().collect();
        if !leaves.is_empty()
            && selected.iter().all(|id| *id == target || leaves.contains(id))
            && (selected.contains(&target) || leaves.iter().all(|l| selected.contains(l)))
        {
            Some(target)
        } else {
            None
        }
    }

    fn locked_parent(&self, mut id: u64, locked: impl Fn(u64) -> bool) -> Option<u64> {
        // Cyclic membership in a damaged document must never stall the editor.
        for _ in 0..self.count.len() {
            id = *self.parent.get(&id)?;
            if locked(id) {
                return Some(id);
            }
        }
        None
    }
}

impl Doc {
    /// Every group lists what a batch leaves of it: without what goes, and with the new pieces of
    /// what was in it. One that has nothing left goes as well.
    pub(super) fn settle_groups(&self, batch: &mut Batch) -> R<()> {
        // A piece may have been dropped again, as a loop or a loose end.
        let there: HashSet<String> = batch.put.iter().filter_map(identity).map(|u| u.arg(0)).collect();
        batch.born.retain(|b| there.contains(&b.0));
        // One that was to go with all that it had stays for the pieces of it.
        let kept: BTreeSet<u64> = batch.born.iter().filter_map(|b| self.groups.parent.get(&b.1).copied()).collect();
        batch.gone.retain(|t| self.stable.get(&(t.uuid_hi, t.uuid_lo)).is_none_or(|id| !kept.contains(id)));
        let mut told: BTreeMap<u64, (Vec<(u64, u64)>, Vec<String>)> = BTreeMap::new();
        for t in &batch.gone {
            let key = (t.uuid_hi, t.uuid_lo);
            if let Some(group) = self.stable.get(&key).and_then(|id| self.groups.parent.get(id)).or_else(|| self.groups.made.get(&key)) {
                told.entry(*group).or_default().0.push(key);
            }
        }
        for (uuid, from) in &batch.born {
            if let Some(group) = self.groups.parent.get(from) {
                told.entry(*group).or_default().1.push(uuid.clone());
            }
        }
        while let Some((group, (less, more))) = told.pop_first() {
            let raw = self.get(group)?;
            let same = |n: &Sexpr| identity(n).and_then(|u| uuid_words(&u.arg(0))) == Some((raw.uuid_hi, raw.uuid_lo));
            let at = batch.put.iter().position(same);
            let mut n = match at {
                Some(i) => batch.put[i].clone(),
                None => self.expression(raw)?,
            };
            let members = n.get("members").ok_or("A group without members")?;
            let mut all: Vec<String> = (1..members.items().len()).map(|j| members.arg(j - 1)).filter(|m| uuid_words(m).is_none_or(|k| !less.contains(&k))).collect();
            all.extend(more);
            // As KiCad files them.
            all.sort();
            all.dedup();
            let going = batch.gone.iter().any(|t| (t.uuid_hi, t.uuid_lo) == (raw.uuid_hi, raw.uuid_lo));
            if going || all.is_empty() {
                if !going {
                    batch.gone.push(raw);
                    if let Some(outer) = self.groups.parent.get(&group) {
                        told.entry(*outer).or_default().0.push((raw.uuid_hi, raw.uuid_lo));
                    }
                }
                continue;
            }
            n.set(list("members", all.iter().map(|m| quote(m))));
            match at {
                Some(i) => batch.put[i] = n,
                None => {
                    // The person holds what was made, not the group.
                    if batch.made.is_empty() {
                        batch.made = (0..batch.put.len()).collect();
                    }
                    batch.put.push(n);
                }
            }
        }
        Ok(())
    }

    pub(super) fn inherited_lock(&self, id: u64) -> Option<u64> {
        self.groups.locked_parent(id, |owner| {
            self.get(owner).is_ok_and(|t| t.flags & KB_FLAG_LOCKED != 0)
                || self.groups.sch_locked(owner).unwrap_or(false)
        })
    }

    fn group_label(&self, id: u64) -> R<String> {
        if let Some(meta) = self.groups.sch_meta.get(&id) {
            return Ok(if meta.name.is_empty() {
                format!("Unnamed · {:08x}", meta.hi >> 32)
            } else {
                meta.name.clone()
            });
        }
        let raw = self.get(id)?;
        let name = self.text_at(raw.name_off, raw.name_len)?;
        Ok(if name.is_empty() {
            format!("Unnamed · {:08x}", raw.uuid_hi >> 32)
        } else {
            name.to_owned()
        })
    }

    pub(super) fn group_fields(&self, id: u64, fields: &mut Properties) -> R<()> {
        if let Some(count) = self.groups.count.get(&id) {
            fields.retain(|f| !matches!(f.0.as_str(), "X" | "Y" | "Angle" | "Net"));
            if let Some(name) = fields.iter_mut().find(|f| f.0 == "Name") {
                name.1 = self.group_label(id)?;
            }
            fields.push(("Members".into(), count.to_string(), false));
        }
        if let Some(&parent) = self.groups.parent.get(&id) {
            let label = self.group_label(parent)?;
            fields.push(("Group".into(), label, false));
            if self.inherited_lock(id).is_some() {
                if let Some(lock) = fields.iter_mut().find(|f| f.0 == "Locked") {
                    lock.1 = "yes".into();
                }
                fields.push(("Locked by".into(), "Group".into(), false));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_selection_walks_outwards_without_splitting_groups() {
        let mut g = Groups {
            parent: HashMap::from([(1, 10), (2, 10), (10, 11), (3, 11)]),
            count: HashMap::from([(10, 2), (11, 2)]),
            ..Default::default()
        };
        assert_eq!(g.enclosing(&[1], true).unwrap(), Some((10, vec![1, 2])));
        assert_eq!(
            g.enclosing(&[1, 2], true).unwrap(),
            Some((11, vec![1, 2, 3]))
        );
        assert_eq!(g.enclosing(&[1, 2], false).unwrap(), Some((10, vec![1, 2])));
        assert_eq!(g.enclosing(&[1, 4], true).unwrap(), None);
        assert_eq!(g.deletion(&[1, 2, 3]), [1, 2, 3, 10, 11]);
        assert_eq!(g.deletion(&[1]), [1]);
        g.parent.insert(11, 10);
        assert!(g.enclosing(&[1], true).is_err());
    }

    #[test]
    fn groups_stand_for_what_is_in_them() {
        let groups = Groups { parent: [(1, 10), (2, 10), (10, 20), (3, 20), (30, 30)].into(), count: [(10, 2), (20, 2), (30, 1)].into(), ..Default::default() };
        assert_eq!(groups.leaves(&[20, 4]), [3, 1, 2, 4]);
        assert_eq!(groups.leaves(&[2, 10]), [2, 1]);
        assert_eq!(groups.leaves(&[4, 1]), [4, 1]);
        assert!(groups.leaves(&[30]).is_empty(), "a group in itself does not hang");
    }
    #[test]
    fn nearest_group_lock_and_cycles() {
        let mut g = Groups {
            parent: HashMap::from([(1, 2), (2, 3)]),
            count: HashMap::from([(2, 1), (3, 1)]),
            ..Default::default()
        };
        assert_eq!(g.locked_parent(1, |id| id == 3), Some(3));
        assert_eq!(g.locked_parent(1, |_| true), Some(2));
        g.parent.insert(3, 2);
        assert_eq!(g.locked_parent(1, |_| false), None);
    }

    #[test]
    fn nested_group_promotion_respects_entered_group_and_owner() {
        // Outer(20) = { Inner(10) = { A(1), B(2) }, D(3) }, loose C(4)
        let mut g = Groups {
            parent: HashMap::from([(1, 10), (2, 10), (10, 20), (3, 20)]),
            count: HashMap::from([(10, 2), (20, 2)]),
            ..Default::default()
        };
        assert!(g.is_group(10));
        assert!(g.is_group(20));
        assert!(!g.is_group(1));
        assert!(!g.is_group(99));

        // Outside any entered group (None): clicking A(1) or D(3) promotes to Outer(20) -> [1, 2, 3].
        assert_eq!(g.child_group_in(1, None), Some(20));
        assert_eq!(g.child_group_in(3, None), Some(20));
        assert_eq!(g.child_group_in(4, None), None);
        let mut top_a = g.promote_in_group(&[1], None, |_| None);
        top_a.sort_unstable();
        assert_eq!(top_a, vec![1, 2, 3]);
        assert_eq!(g.promote_in_group(&[4], None, |_| None), vec![4]);
        assert_eq!(g.enter_target(&[1, 2, 3], None), Some(20));

        // Inside Outer(20): clicking A(1) promotes to Inner(10) -> [1, 2]; clicking D(3) stays [3].
        assert_eq!(g.child_group_in(1, Some(20)), Some(10));
        assert_eq!(g.child_group_in(3, Some(20)), None);
        assert_eq!(g.child_group_in(4, Some(20)), None);
        assert_eq!(g.promote_in_group(&[1], Some(20), |_| None), vec![1, 2]);
        assert_eq!(g.promote_in_group(&[3], Some(20), |_| None), vec![3]);
        assert_eq!(g.enter_target(&[1, 2], Some(20)), Some(10));
        // Pad 101 owned by A(1) inside Outer(20) also promotes to Inner(10) -> [1, 2].
        assert_eq!(
            g.promote_in_group(&[101], Some(20), |id| (id == 101).then_some(1)),
            vec![1, 2]
        );
        // Inside Inner(10): clicking A(1) stays [1].
        assert_eq!(g.child_group_in(1, Some(10)), None);
        assert_eq!(g.promote_in_group(&[1], Some(10), |_| None), vec![1]);
        assert_eq!(g.enter_target(&[1, 2], Some(10)), None);

        // Coincident leaf sets: Outer(20) = { Inner(10) = { A(1), B(2) } }.
        let solo = Groups {
            parent: HashMap::from([(1, 10), (2, 10), (10, 20)]),
            count: HashMap::from([(10, 2), (20, 1)]),
            ..Default::default()
        };
        assert_eq!(solo.enter_target(&[1, 2], None), Some(20));
        assert_eq!(solo.enter_target(&[1, 2], Some(20)), Some(10));
        assert_eq!(solo.enter_target(&[1, 2], Some(10)), None);

        // Contained marquee/lasso mode (`pcb_selection_tool.cpp:1789-1824`):
        // Per-leaf ancestor depth: A(1), B(2) under Outer(20) have depth 2; direct D(3) has depth 1.
        let mut depths = g.leaves_with_depth(20);
        depths.sort_unstable();
        assert_eq!(depths, vec![(1, 2), (2, 2), (3, 1)]);
        assert_eq!(g.promote_contained_in_group(&[1], None, |_| None, |_, _| true), Vec::<u64>::new());
        assert_eq!(g.promote_contained_in_group(&[1, 2], None, |_| None, |_, _| true), Vec::<u64>::new());
        assert_eq!(g.promote_contained_in_group(&[1, 4], None, |_| None, |_, _| true), vec![4]);
        let mut full_outer = g.promote_contained_in_group(&[1, 2, 3], None, |_| None, |_, _| true);
        full_outer.sort_unstable();
        assert_eq!(full_outer, vec![1, 2, 3]);
        // Even if all leaves are inside a concave lasso, if the inflated group box crosses a notch
        // (`group_fits` returns false), the group is excluded.
        assert_eq!(g.promote_contained_in_group(&[1, 2, 3], None, |_| None, |_, _| false), Vec::<u64>::new());
        // Inside Outer(20): {A, B} is full Inner -> kept; {A} alone is partial Inner -> dropped; D is direct -> kept.
        assert_eq!(g.promote_contained_in_group(&[1], Some(20), |_| None, |_, _| true), Vec::<u64>::new());
        assert_eq!(g.promote_contained_in_group(&[1, 2], Some(20), |_| None, |_, _| true), vec![1, 2]);
        assert_eq!(g.promote_contained_in_group(&[3], Some(20), |_| None, |_, _| true), vec![3]);

        // 500-member group invokes `group_fits` exactly once (both accepted and rejected).
        let big_ids: Vec<u64> = (1..=500).collect();
        let big = Groups {
            parent: big_ids.iter().map(|&id| (id, 9000)).collect(),
            count: HashMap::from([(9000, 500)]),
            ..Default::default()
        };
        let calls_accept = std::cell::Cell::new(0usize);
        let got_big = big.promote_contained_in_group(&big_ids, None, |_| None, |_, _| {
            calls_accept.set(calls_accept.get() + 1);
            true
        });
        assert_eq!(got_big.len(), 500);
        assert_eq!(calls_accept.get(), 1);
        let calls_reject = std::cell::Cell::new(0usize);
        let got_rej = big.promote_contained_in_group(&big_ids, None, |_| None, |_, _| {
            calls_reject.set(calls_reject.get() + 1);
            false
        });
        assert!(got_rej.is_empty());
        assert_eq!(calls_reject.get(), 1);

        // Cyclic group does not hang.
        g.parent.insert(20, 10);
        assert_eq!(g.child_group_in(1, Some(999)), None);
        assert_eq!(g.child_group_in(1, None), None);
    }

    #[test]
    #[ignore = "KICAD_TEST_GROUP_BOARD points to multichannel_mixer and Blood supports group owners"]
    fn group_owner_locks_members_and_unlocks_as_one() {
        let mut doc = Document::open(&PathBuf::from(
            std::env::var_os("KICAD_TEST_GROUP_BOARD").unwrap(),
        ))
        .unwrap();
        let before = doc.text().unwrap();
        let root = sexpr::parse(&before).unwrap();
        let g = root.all("group").next().unwrap();
        let owner = doc.find(&g.get("uuid").unwrap().arg(0)).unwrap();
        let members = g.get("members").unwrap();
        let ids: Vec<_> = (1..members.items().len())
            .map(|j| doc.find(&members.arg(j - 1)).unwrap())
            .collect();
        let (parent, selection) = doc.parent_group(&ids[..1], true).unwrap().unwrap();
        assert_eq!(owner, parent);
        assert_eq!(
            selection.iter().copied().collect::<BTreeSet<_>>(),
            ids.iter().copied().collect()
        );
        doc.apply(&Edit::Move {
            ids: selection.clone(),
            delta: [1., 2.],
        })
        .unwrap();
        assert_eq!(
            doc.parent_group(&selection, false).unwrap(),
            Some((owner, selection.clone()))
        );
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == before);
        doc.apply(&Edit::Delete { ids: selection }).unwrap();
        assert!(doc.find(&g.get("uuid").unwrap().arg(0)).is_err());
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == before);
        assert_eq!(doc.kind(owner).unwrap(), ("group".into(), false));
        assert!(
            doc.properties(owner)
                .unwrap()
                .iter()
                .any(|f| f.0 == "Members" && f.1 == ids.len().to_string())
        );
        assert!(clipboard::Clip::parse(&doc.copy_out(&[owner], [0.; 2]).unwrap()).is_ok());
        doc.apply(&Edit::SetProperty {
            id: owner,
            key: "Locked".into(),
            value: "yes".into(),
        })
        .unwrap();
        assert!(doc.kind(owner).unwrap().1);
        assert!(ids.iter().all(|&i| doc.kind(i).unwrap().1));
        assert!(
            doc.properties(ids[0])
                .unwrap()
                .iter()
                .any(|f| f.0 == "Locked by")
        );
        doc.apply(&Edit::SetProperties {
            changes: ids
                .iter()
                .map(|&i| (i, "Locked".into(), "no".into()))
                .collect(),
        })
        .unwrap();
        assert!(!doc.kind(owner).unwrap().1);
        assert!(ids.iter().all(|&i| !doc.kind(i).unwrap().1));
        doc.undo().unwrap();
        assert!(doc.kind(owner).unwrap().1);
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == before);
    }

    #[test]
    fn direct_parent_returns_strict_enclosing_group_for_top_and_nested_groups() {
        let mut g = Groups::default();
        // Top-level P=20 containing nested G=10 and sibling C=3; G=10 contains A=1, B=2.
        g.count.insert(10, 2);
        g.count.insert(20, 2);
        g.parent.insert(1, 10);
        g.parent.insert(2, 10);
        g.parent.insert(10, 20);
        g.parent.insert(3, 20);
        assert_eq!(g.direct_parent(20), None, "top-level group has no direct parent");
        assert_eq!(g.direct_parent(10), Some(20), "nested group G returns strict parent P, not G");
        assert_eq!(g.direct_parent(1), Some(10));
        assert_eq!(g.direct_parent(3), Some(20));

        // Verify `plan_add_to_group` succeeds with `direct_parent` scope for both top-level and
        // nested entered groups (adding sibling C=3 into nested G=10 without promoting to P=20).
        let mut exprs = HashMap::new();
        exprs.insert(
            "g-uuid".to_string(),
            crate::editors::sexpr::parse(r#"(group "G" (uuid "g-uuid") (members "a" "b"))"#).unwrap(),
        );
        let top_plan = group_edits::plan_add_to_group(
            &exprs,
            &["g-uuid".into(), "c".into()],
            None,
        )
        .expect("top-level entered G adds loose C");
        assert_eq!(top_plan.put.len(), 1);
        assert!(top_plan.put[0].compact().contains("\"c\""));

        exprs.insert(
            "p-uuid".to_string(),
            crate::editors::sexpr::parse(r#"(group "P" (uuid "p-uuid") (members "g-uuid" "c"))"#)
                .unwrap(),
        );
        let nested_plan = group_edits::plan_add_to_group(
            &exprs,
            &["g-uuid".into(), "c".into()],
            Some("p-uuid"),
        )
        .expect("nested entered G inside P adds sibling C without promoting to P");
        assert!(
            nested_plan
                .put
                .iter()
                .any(|n| n.get("uuid").is_some_and(|u| u.arg(0) == "g-uuid")
                    && n.compact().contains("\"c\"")),
            "nested G must gain C: {:?}",
            nested_plan.put
        );
    }
}
