//! KiCad's Zones Manager (`pcbnew.Control.zonesManager`, `global_edit_tool.cpp:238-295`,
//! `zone_settings_bag.cpp:28-62`, `zone.cpp:545-556`):
//! lists all copper zones (excluding rule areas, teardrops, copper thieving, and non-copper
//! zones), sorted by descending priority then descending UUID, lets the user edit each zone's
//! name, fill priority (`0..=65535`), or mark zones for deletion, commits all modifications and
//! deletions in one undo step (rolling back rewrites if deletion fails), and optionally repours.
use super::*;
use crate::editors::sexpr::{self, Sexpr, atom, list, quote};
use std::collections::{HashMap, HashSet};

const REPOUR: &str = "Repour all zones on Apply";
const KEEP: &str = "keep";
const DELETE: &str = "delete";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ManagedZone {
    pub uuid: String,
    pub net_name: String,
    pub layers: String,
    pub name: String,
    pub priority: u32,
    pub locked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ZoneEdit {
    pub name: String,
    pub priority: u32,
    pub delete: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ZonesManagerPlan {
    pub modified: Vec<Sexpr>,
    pub deleted_uuids: Vec<String>,
    pub priority_or_delete_changed: bool,
    pub renamed: Vec<(String, String)>,
}

fn is_teardrop_zone(node: &Sexpr) -> bool {
    node.get("teardrop").is_some()
        || node.get("attr").is_some_and(|a| {
            a.items()
                .iter()
                .skip(1)
                .any(|c| c.key() == "teardrop" || c.text() == "teardrop")
        })
}

fn is_thieving_zone(node: &Sexpr) -> bool {
    node.get("fill")
        .and_then(|f| f.get("mode"))
        .is_some_and(|m| m.arg(0) == "thieving")
}

fn is_copper_layer_token(tok: &str) -> bool {
    matches!(tok, "F.Cu" | "B.Cu" | "*.Cu" | "F&B.Cu")
        || tok
            .strip_prefix("In")
            .and_then(|r| r.strip_suffix(".Cu"))
            .is_some_and(|n| n.parse::<u32>().is_ok_and(|v| (1..=30).contains(&v)))
}

fn zone_layer_tokens(node: &Sexpr) -> Vec<String> {
    if let Some(l) = node.get("layer") {
        let t = l.arg(0);
        return if t.is_empty() { vec![] } else { vec![t] };
    }
    if let Some(ls) = node.get("layers") {
        return ls
            .items()
            .iter()
            .skip(1)
            .map(|c| c.text())
            .filter(|s| !s.is_empty())
            .collect();
    }
    vec![]
}

fn zone_has_copper_layer(node: &Sexpr) -> bool {
    zone_layer_tokens(node)
        .iter()
        .any(|t| is_copper_layer_token(t))
}

fn node_is_locked(node: &Sexpr) -> bool {
    node.get("locked")
        .is_some_and(|l| l.items().len() == 1 || l.arg(0) == "yes")
}

/// Read the zone's net name from v8/v9 `(net_name "GND")` or v10 `(net "GND")`
/// (`pcb_writer_v10.cpp:2497`), distinguishing quoted v10 names like `(net "0")` / `(net "123")`
/// from unquoted legacy numeric indices like `(net 123)` (`swap_pad_nets.rs:54`).
fn zone_net_name(node: &Sexpr) -> String {
    if let Some(n) = node.get("net_name").map(|n| n.arg(0)).filter(|s| !s.is_empty()) {
        return n;
    }
    if let Some(net) = node.get("net") {
        let is_quoted =
            matches!(net.items().get(1), Some(Sexpr::Atom(raw)) if raw.starts_with('"'));
        let arg = net.arg(0);
        if is_quoted {
            return arg;
        }
        // Unquoted `(net 123)` is a legacy numeric net code, not a net name.
        if !arg.is_empty() && !arg.bytes().all(|b| b.is_ascii_digit()) {
            return arg;
        }
    }
    String::new()
}

/// Collect all copper zones from `tree`, excluding rule areas (`keepout`), teardrops, copper
/// thieving (`(fill (mode thieving))`), and non-copper zones (`zone_settings_bag.cpp:28-62`).
/// Sorted by descending priority, then descending UUID (`zone.cpp:545-556`).
pub(super) fn collect_managed_zones(
    tree: &Sexpr,
    inherited_locks: &HashMap<String, bool>,
) -> Vec<ManagedZone> {
    let mut out = Vec::new();
    for node in tree.all("zone") {
        if node.get("keepout").is_some()
            || is_teardrop_zone(node)
            || is_thieving_zone(node)
            || !zone_has_copper_layer(node)
        {
            continue;
        }
        let Some(uuid) = node.get("uuid").map(|u| u.arg(0)).filter(|u| !u.is_empty()) else {
            continue;
        };
        let net_name = zone_net_name(node);
        let layers_vec = zone_layer_tokens(node);
        let layers = if layers_vec.is_empty() {
            "none".to_owned()
        } else {
            layers_vec.join(", ")
        };
        let name = node.get("name").map(|n| n.arg(0)).unwrap_or_default();
        let priority = node
            .get("priority")
            .and_then(|p| p.arg(0).parse::<u32>().ok())
            .unwrap_or(0);
        let locked =
            node_is_locked(node) || inherited_locks.get(&uuid).copied().unwrap_or(false);
        out.push(ManagedZone {
            uuid,
            net_name,
            layers,
            name,
            priority,
            locked,
        });
    }
    // `zone.cpp:545-556`: descending priority, then descending UUID regardless of layer/net.
    out.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| b.uuid.cmp(&a.uuid))
    });
    out
}

pub(super) fn parse_priority(raw: &str) -> Result<u32, String> {
    let s = raw.trim();
    let v: u32 = s
        .parse()
        .map_err(|_| format!("Priority '{s}' must be a whole number from 0 to 65535."))?;
    if v > 65_535 {
        return Err(format!("Priority '{s}' must be between 0 and 65535."));
    }
    Ok(v)
}

/// Plan zone modifications and deletions against `tree`. Refuses editing or deleting locked zones.
/// Renaming a zone alone preserves its `(filled_polygon ...)` fills; changing priority clears stale fills.
pub(super) fn plan_zones_manager(
    tree: &Sexpr,
    entries: &[ManagedZone],
    edits: &[ZoneEdit],
) -> Result<ZonesManagerPlan, String> {
    if entries.len() != edits.len() {
        return Err("Zone list mismatch.".into());
    }
    let by_uuid: HashMap<String, &Sexpr> = tree
        .all("zone")
        .filter_map(|z| Some((z.get("uuid")?.arg(0), z)))
        .collect();
    let managed_uuids: HashSet<&str> = entries.iter().map(|e| e.uuid.as_str()).collect();

    // Seed `used` with names that stay fixed after OK:
    // 1. All unmanaged top-level board zones (rule areas, non-copper zones, teardrops, thieving).
    // 2. Managed zones that are kept AND whose name was not changed by the user.
    // Deleted zones free their name, and changed zones are checked against post-edit names
    // so swapping two rows' names (A <-> B) needs no `_1` suffix.
    let mut used: HashSet<String> = HashSet::new();
    for z in tree.all("zone") {
        let uuid = z.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
        if !managed_uuids.contains(uuid.as_str()) {
            let name = z.get("name").map(|n| n.arg(0)).unwrap_or_default();
            if !name.is_empty() {
                used.insert(name);
            }
        }
    }
    for (entry, edit) in entries.iter().zip(edits) {
        if !edit.delete && edit.name == entry.name && !entry.name.is_empty() {
            used.insert(entry.name.clone());
        }
    }

    let mut plan = ZonesManagerPlan::default();
    for (i, (entry, edit)) in entries.iter().zip(edits).enumerate() {
        let name_changed = edit.name != entry.name;
        let prio_changed = edit.priority != entry.priority;
        if !edit.delete && !name_changed && !prio_changed {
            continue;
        }
        if entry.locked {
            return Err(format!(
                "Zone {} ({}) is locked and cannot be modified or deleted.",
                i + 1,
                if entry.name.is_empty() {
                    &entry.layers
                } else {
                    &entry.name
                }
            ));
        }
        let &node = by_uuid
            .get(&entry.uuid)
            .ok_or_else(|| format!("Zone {} no longer exists on the board.", i + 1))?;
        if edit.delete {
            plan.deleted_uuids.push(entry.uuid.clone());
            plan.priority_or_delete_changed = true;
            continue;
        }
        let mut next = node.clone();
        if name_changed {
            if edit.name.is_empty() {
                next.items_mut().retain(|n| n.key() != "name");
            } else {
                let actual = crate::engine::Document::make_unique_zone_name(&edit.name, &mut used);
                if actual != edit.name {
                    plan.renamed.push((edit.name.clone(), actual.clone()));
                }
                next.set(list("name", [quote(&actual)]));
            }
        }
        if prio_changed {
            let p_str = edit.priority.to_string();
            next.set(list("priority", [atom(&p_str)]));
            next.items_mut().retain(|n| n.key() != "filled_polygon");
            plan.priority_or_delete_changed = true;
        }
        plan.modified.push(next);
    }
    Ok(plan)
}

/// Execute rewrite + delete atomically: if `rewrite` succeeds and `delete` fails, invoke
/// `rollback` (`doc.take_back()`) so partial modifications never remain committed.
pub(super) fn commit_zones_manager_steps<C>(
    ctx: &mut C,
    has_modified: bool,
    has_deleted: bool,
    mut rewrite: impl FnMut(&mut C) -> Result<(), String>,
    mut delete: impl FnMut(&mut C) -> Result<(), String>,
    mut rollback: impl FnMut(&mut C) -> Result<(), String>,
) -> Result<(), String> {
    if has_modified {
        rewrite(ctx)?;
    }
    if has_deleted
        && let Err(e) = delete(ctx)
    {
        if has_modified {
            if let Err(rb_err) = rollback(ctx) {
                return Err(format!("{e} (and rollback failed: {rb_err})"));
            }
        }
        return Err(e);
    }
    Ok(())
}

#[derive(Clone, Debug, Default)]
pub(super) struct ZonesManagerForm {
    pub mark: Option<crate::engine::Mark>,
    pub zones: Vec<ManagedZone>,
}

impl Form {
    pub(super) fn lay_out_zones_manager(&mut self, data: ZonesManagerForm) {
        self.tick(REPOUR, false);
        for (i, z) in data.zones.iter().enumerate() {
            let role = if z.net_name.is_empty() {
                "No net".to_owned()
            } else {
                z.net_name.clone()
            };
            let lock_tag = if z.locked { " [locked]" } else { "" };
            self.head(&format!("{}. {role} on {}{lock_tag}", i + 1, z.layers));
            self.text(&format!("{}. Name", i + 1), z.name.clone());
            self.text(&format!("{}. Priority", i + 1), z.priority.to_string());
            self.fields.push(Field::new(
                format!("{}. Action", i + 1),
                Value::One(vec![KEEP.into(), DELETE.into()], 0),
            ));
        }
        self.zones_manager = data;
        self.active = if self.fields.len() > 2 { 2 } else { 0 };
    }

    pub(super) fn zones_manager_repour(&self) -> bool {
        matches!(self.fields.first().map(|f| &f.value), Some(Value::Tick(true)))
    }

    /// Read all zone rows in O(N) via direct field indexing (`1 + i * 4 + offset`).
    fn parsed_zone_edits(&self) -> Result<Vec<ZoneEdit>, String> {
        let mut out = Vec::with_capacity(self.zones_manager.zones.len());
        for (i, _) in self.zones_manager.zones.iter().enumerate() {
            let base = 1 + i * 4;
            let name = match self.fields.get(base + 1).map(|f| &f.value) {
                Some(Value::Text(tb)) => tb.text.clone(),
                _ => return Err(format!("Zone {} name field missing.", i + 1)),
            };
            let priority = match self.fields.get(base + 2).map(|f| &f.value) {
                Some(Value::Text(tb)) => parse_priority(&tb.text)
                    .map_err(|e| format!("Zone {}: {e}", i + 1))?,
                _ => return Err(format!("Zone {} priority field missing.", i + 1)),
            };
            let delete = match self.fields.get(base + 3).map(|f| &f.value) {
                Some(Value::One(all, idx)) => all.get(*idx).is_some_and(|s| s == DELETE),
                _ => false,
            };
            out.push(ZoneEdit {
                name,
                priority,
                delete,
            });
        }
        Ok(out)
    }

    pub(super) fn zones_manager_said(&self) -> Result<String, String> {
        let edits = self.parsed_zone_edits()?;
        let mut modified = 0usize;
        let mut deleted = 0usize;
        for (i, (z, e)) in self.zones_manager.zones.iter().zip(&edits).enumerate() {
            let changed = e.delete || e.name != z.name || e.priority != z.priority;
            if changed && z.locked {
                return Err(format!("Zone {} is locked and cannot be changed.", i + 1));
            }
            if e.delete {
                deleted += 1;
            } else if changed {
                modified += 1;
            }
        }
        if modified == 0 && deleted == 0 {
            return Ok(if self.zones_manager_repour() {
                "No zone properties changed; will repour all zones".into()
            } else {
                "No zones changed".into()
            });
        }
        let mut parts = Vec::new();
        if modified > 0 {
            parts.push(format!(
                "update {modified} zone{}",
                if modified == 1 { "" } else { "s" }
            ));
        }
        if deleted > 0 {
            parts.push(format!(
                "delete {deleted} zone{}",
                if deleted == 1 { "" } else { "s" }
            ));
        }
        let repour = if self.zones_manager_repour() {
            " and repour"
        } else {
            ""
        };
        Ok(format!("Will {}{repour}", parts.join(", ")))
    }
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn open_zones_manager(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Zones Manager is only available on boards.".into());
        }
        let sheet = self.board()?.0;
        let text = sheet.doc.text()?;
        let tree = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;

        let mut zones = collect_managed_zones(&tree, &HashMap::new());
        if zones.is_empty() {
            return Err("This board has no copper zones.".into());
        }
        // Resolve local + group-inherited locks for every managed copper zone UUID via
        // `doc.find` + `doc.kind`, propagating lookup errors rather than silently unlocking.
        for z in &mut zones {
            let id = sheet
                .doc
                .find(&z.uuid)
                .map_err(|e| format!("Zone '{}' could not be resolved: {e}", z.uuid))?;
            if sheet.doc.kind(id)?.1 {
                z.locked = true;
            }
        }
        let mark = Some(sheet.doc.mark());
        let doc_path = sheet.doc.path().to_owned();
        let revision = sheet.doc.revision();

        let mut form = Form::new(Kind::ZonesManager, doc_path, revision);
        form.lay_out_zones_manager(ZonesManagerForm { mark, zones });
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_zones_manager(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let edits = form.parsed_zone_edits()?;
        let data = form.zones_manager.clone();
        let path = form.path.clone();
        let repour = form.zones_manager_repour();
        let sheet = self.board()?.0;
        if sheet.doc.path() != path {
            return Err("Another board is open now. Close this and open it again.".into());
        }
        if data.mark.is_some_and(|m| sheet.doc.mark() != m) {
            return Err("The board changed while Zones Manager was open. Close and reopen it.".into());
        }
        let text = sheet.doc.text()?;
        let tree = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let plan = plan_zones_manager(&tree, &data.zones, &edits)?;

        if plan.modified.is_empty() && plan.deleted_uuids.is_empty() {
            self.message = Some(if repour {
                "Repouring all zones".into()
            } else {
                "No zones changed".into()
            });
            return Ok(());
        }

        // Resolve every modified and deleted zone UUID under the turn; fail loudly on any
        // unresolved UUID or local/inherited lock before mutating the document.
        for node in &plan.modified {
            let u = node
                .get("uuid")
                .map(|n| n.arg(0))
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Modified zone is missing its UUID.".to_owned())?;
            let id = sheet
                .doc
                .find(&u)
                .map_err(|_| format!("Zone '{u}' could not be resolved for modification."))?;
            if sheet.doc.kind(id)?.1 {
                return Err(format!("Zone '{u}' is locked and cannot be modified."));
            }
        }
        let mut delete_ids = Vec::with_capacity(plan.deleted_uuids.len());
        for u in &plan.deleted_uuids {
            let id = sheet
                .doc
                .find(u)
                .map_err(|_| format!("Zone '{u}' could not be resolved for deletion."))?;
            if sheet.doc.kind(id)?.1 {
                return Err(format!("Zone '{u}' is locked and cannot be deleted."));
            }
            delete_ids.push(id);
        }

        let mod_count = plan.modified.len();
        let del_count = delete_ids.len();
        let has_mod = !plan.modified.is_empty();
        let has_del = !delete_ids.is_empty();
        crate::engine::steps::together(|| -> Result<(), String> {
            commit_zones_manager_steps(
                &mut sheet.doc,
                has_mod,
                has_del,
                |doc| doc.rewrite("Zones Manager", &plan.modified),
                |doc| doc.apply(&Edit::Delete { ids: delete_ids.clone() }).map(|_| ()),
                |doc| doc.take_back(),
            )
        })?;
        sheet.refresh()?;
        let mut parts = Vec::new();
        if mod_count > 0 {
            parts.push(format!(
                "updated {mod_count} zone{}",
                if mod_count == 1 { "" } else { "s" }
            ));
        }
        if del_count > 0 {
            parts.push(format!(
                "deleted {del_count} zone{}",
                if del_count == 1 { "" } else { "s" }
            ));
        }
        let suffix = if repour {
            "; repouring"
        } else if plan.priority_or_delete_changed {
            ". Press B to refill"
        } else {
            ""
        };
        let base_msg = format!("Zones Manager: {}{suffix}", parts.join(", "));
        self.message = Some(match super::zones::format_zone_rename_note(&plan.renamed) {
            Some(note) => format!("{base_msg}. {note}"),
            None => base_msg,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn filters_to_copper_zones_supports_v10_net_sorts_by_desc_priority_and_desc_uuid() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (zone (net "GND") (layer "B.Cu") (uuid "22222222-0000-0000-0000-000000000000") (priority 2)
                    (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10)))
                    (filled_polygon (layer "B.Cu") (pts (xy 0 0) (xy 10 0) (xy 10 10))))
                (zone (net 2) (net_name "VCC") (layers "F.Cu" "In1.Cu") (uuid "99999999-0000-0000-0000-000000000000") (name "Power") (priority 2)
                    (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10)))
                    (filled_polygon (layer "F.Cu") (pts (xy 0 0) (xy 10 0) (xy 10 10))))
                (zone (net 1) (layer "F.Cu") (uuid "z-td") (attr (teardrop (type padvia)))
                    (polygon (pts (xy 0 0) (xy 1 0) (xy 0 1))))
                (zone (net 0) (layer "F.Cu") (uuid "z-keepout") (keepout (tracks not_allowed))
                    (polygon (pts (xy 0 0) (xy 5 0) (xy 5 5))))
                (zone (net 0) (layer "F.SilkS") (uuid "z-silk")
                    (polygon (pts (xy 0 0) (xy 5 0) (xy 5 5))))
                (zone (net 0) (layer "F.Cu") (uuid "z-thief") (fill (mode thieving))
                    (polygon (pts (xy 0 0) (xy 5 0) (xy 5 5))))
                (zone (net 1) (net_name "LOCK") (layer "F.Cu") (uuid "11111111-0000-0000-0000-000000000000") (locked yes) (priority 0)
                    (polygon (pts (xy 0 0) (xy 5 0) (xy 5 5))))
            )"#,
        )
        .unwrap();

        let zones = collect_managed_zones(&board, &HashMap::new());
        // Excludes teardrop, keepout, F.SilkS, and thieving zones!
        // Equal-priority ties broken by descending UUID: 9999... (VCC), 2222... (GND), 1111... (LOCK).
        assert_eq!(zones.len(), 3);
        assert_eq!(zones[0].uuid, "99999999-0000-0000-0000-000000000000");
        assert_eq!(zones[0].net_name, "VCC");
        assert_eq!(zones[1].uuid, "22222222-0000-0000-0000-000000000000");
        assert_eq!(zones[1].net_name, "GND");
        assert_eq!(zones[2].uuid, "11111111-0000-0000-0000-000000000000");
        assert!(zones[2].locked);

        // Renaming VCC alone preserves its filled_polygon; changing GND priority clears its fill.
        let edits = vec![
            ZoneEdit { name: "MainPower".into(), priority: 2, delete: false },
            ZoneEdit { name: "".into(), priority: 5, delete: false },
            ZoneEdit { name: "".into(), priority: 0, delete: false },
        ];
        let plan = plan_zones_manager(&board, &zones, &edits).unwrap();
        assert_eq!(plan.modified.len(), 2);
        assert!(plan.modified[0].get("filled_polygon").is_some());
        assert!(plan.modified[1].get("filled_polygon").is_none());

        // Deleting locked zone is refused.
        let bad_edits = vec![
            ZoneEdit { name: "Power".into(), priority: 2, delete: false },
            ZoneEdit { name: "".into(), priority: 2, delete: false },
            ZoneEdit { name: "".into(), priority: 0, delete: true },
        ];
        assert!(plan_zones_manager(&board, &zones, &bad_edits).is_err());
    }

    #[test]
    fn failed_delete_after_rewrite_rolls_back_rewrite() {
        let mut state = (false, false);
        let err = commit_zones_manager_steps(
            &mut state,
            true,
            true,
            |s| {
                s.0 = true;
                Ok(())
            },
            |_| Err("delete refused".into()),
            |s| {
                s.1 = true;
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(err, "delete refused");
        assert!(state.0);
        assert!(state.1);
    }

    #[test]
    fn preserves_untrimmed_zone_names_and_quoted_numeric_v10_nets() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (zone (net "0") (layer "F.Cu") (uuid "aaaaaaaa-0000-0000-0000-000000000000") (name " GND ") (locked yes) (priority 3)
                    (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10))))
                (zone (net "123") (layer "B.Cu") (uuid "bbbbbbbb-0000-0000-0000-000000000000") (name "Old") (priority 2)
                    (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10))))
                (zone (net 123) (layer "F.Cu") (uuid "cccccccc-0000-0000-0000-000000000000") (priority 1)
                    (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10))))
            )"#,
        )
        .unwrap();

        let zones = collect_managed_zones(&board, &HashMap::new());
        assert_eq!(zones.len(), 3);
        assert_eq!(zones[0].net_name, "0");
        assert_eq!(zones[0].name, " GND ");
        assert!(zones[0].locked);
        assert_eq!(zones[1].net_name, "123");
        assert_eq!(zones[2].net_name, "");

        // Leaving locked `" GND "` untouched while renaming the second zone must succeed
        // and only modify the second zone.
        let edits = vec![
            ZoneEdit { name: " GND ".into(), priority: 3, delete: false },
            ZoneEdit { name: "New".into(), priority: 2, delete: false },
            ZoneEdit { name: "".into(), priority: 1, delete: false },
        ];
        let plan = plan_zones_manager(&board, &zones, &edits).unwrap();
        assert_eq!(plan.modified.len(), 1);
        assert_eq!(
            plan.modified[0].get("uuid").unwrap().arg(0),
            "bbbbbbbb-0000-0000-0000-000000000000"
        );
        assert_eq!(plan.modified[0].get("name").unwrap().arg(0), "New");

        // Same check through `Form::zones_manager_said`.
        let mut form = Form::new(Kind::ZonesManager, PathBuf::from("test.kicad_pcb"), 1);
        form.lay_out_zones_manager(ZonesManagerForm { mark: None, zones });
        if let Value::Text(tb) = &mut form.fields[1 + 4 + 1].value {
            tb.text = "New".into();
        }
        assert_eq!(form.zones_manager_said().unwrap(), "Will update 1 zone");
    }

    #[test]
    fn priority_parser_validates_bounds() {
        assert_eq!(parse_priority("0").unwrap(), 0);
        assert_eq!(parse_priority(" 65535 ").unwrap(), 65_535);
        assert!(parse_priority("65536").is_err());
        assert!(parse_priority("-1").is_err());
        assert!(parse_priority("abc").is_err());
    }

    #[test]
    fn zones_manager_deduplicates_changed_names_respects_deletes_swaps_and_unchanged_dups() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (zone (net "GND") (layer "F.Cu") (uuid "11111111-0000-0000-0000-000000000001") (name "A") (priority 4)
                    (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10))))
                (zone (net "GND") (layer "F.Cu") (uuid "11111111-0000-0000-0000-000000000002") (name "B") (priority 3)
                    (polygon (pts (xy 20 0) (xy 30 0) (xy 30 10))))
                (zone (net "GND") (layer "F.Cu") (uuid "11111111-0000-0000-0000-000000000003") (name "OLD_DUP") (priority 2)
                    (polygon (pts (xy 40 0) (xy 50 0) (xy 50 10))))
                (zone (net "GND") (layer "F.Cu") (uuid "11111111-0000-0000-0000-000000000004") (name "OLD_DUP") (priority 1)
                    (polygon (pts (xy 60 0) (xy 70 0) (xy 70 10))))
                (zone (net 0) (net_name "") (layer "F.Cu") (uuid "11111111-0000-0000-0000-000000000099") (name "RULE_X")
                    (keepout (tracks not_allowed) (vias allowed) (pads allowed) (copperpour allowed) (footprints allowed))
                    (polygon (pts (xy 80 0) (xy 90 0) (xy 90 10))))
            )"#,
        )
        .unwrap();
        let zones = collect_managed_zones(&board, &HashMap::new());
        assert_eq!(zones.len(), 4);

        // 1. Two rows changed to one name ("RULE_X", also on unmanaged rule area) -> RULE_X_1, RULE_X_2;
        //    unchanged OLD_DUP rows stay untouched.
        let edits = vec![
            ZoneEdit { name: "RULE_X".into(), priority: 4, delete: false },
            ZoneEdit { name: "RULE_X".into(), priority: 3, delete: false },
            ZoneEdit { name: "OLD_DUP".into(), priority: 2, delete: false },
            ZoneEdit { name: "OLD_DUP".into(), priority: 1, delete: false },
        ];
        let plan = plan_zones_manager(&board, &zones, &edits).unwrap();
        assert_eq!(plan.modified.len(), 2);
        assert_eq!(plan.modified[0].get("name").unwrap().arg(0), "RULE_X_1");
        assert_eq!(plan.modified[1].get("name").unwrap().arg(0), "RULE_X_2");
        assert_eq!(
            plan.renamed,
            vec![
                ("RULE_X".to_string(), "RULE_X_1".to_string()),
                ("RULE_X".to_string(), "RULE_X_2".to_string()),
            ]
        );

        // 2. Row takes the name of a deleted zone (delete A, rename B -> A): no `_1`, no rename note.
        let edits = vec![
            ZoneEdit { name: "A".into(), priority: 4, delete: true },
            ZoneEdit { name: "A".into(), priority: 3, delete: false },
            ZoneEdit { name: "OLD_DUP".into(), priority: 2, delete: false },
            ZoneEdit { name: "OLD_DUP".into(), priority: 1, delete: false },
        ];
        let plan = plan_zones_manager(&board, &zones, &edits).unwrap();
        assert_eq!(plan.deleted_uuids, vec!["11111111-0000-0000-0000-000000000001"]);
        assert_eq!(plan.modified.len(), 1);
        assert_eq!(plan.modified[0].get("name").unwrap().arg(0), "A");
        assert!(plan.renamed.is_empty());

        // 3. Swap A <-> B in one OK: exact swap, no `_1`, no rename note.
        let edits = vec![
            ZoneEdit { name: "B".into(), priority: 4, delete: false },
            ZoneEdit { name: "A".into(), priority: 3, delete: false },
            ZoneEdit { name: "OLD_DUP".into(), priority: 2, delete: false },
            ZoneEdit { name: "OLD_DUP".into(), priority: 1, delete: false },
        ];
        let plan = plan_zones_manager(&board, &zones, &edits).unwrap();
        assert_eq!(plan.modified.len(), 2);
        assert_eq!(plan.modified[0].get("name").unwrap().arg(0), "B");
        assert_eq!(plan.modified[1].get("name").unwrap().arg(0), "A");
        assert!(plan.renamed.is_empty());
    }

    #[test]
    #[ignore = "requires the real Blood library"]
    fn real_engine_zones_manager_dedup_and_delete_is_one_undo_step() {
        let dir = tempfile::tempdir().unwrap();
        let pcb = dir.path().join("zm_d3.kicad_pcb");
        std::fs::write(
            &pcb,
            r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0")
              (general (thickness 1.6)) (paper "A4")
              (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
              (setup (pad_to_mask_clearance 0))
              (zone (net 0) (net_name "") (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000001") (name "A") (priority 3)
                (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2)
                (fill (thermal_gap 0.5) (thermal_bridge_width 0.5))
                (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10) (xy 0 10))))
              (zone (net 0) (net_name "") (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000002") (name "B") (priority 2)
                (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2)
                (fill (thermal_gap 0.5) (thermal_bridge_width 0.5))
                (polygon (pts (xy 20 0) (xy 30 0) (xy 30 10) (xy 20 10))))
              (zone (net 0) (net_name "") (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000003") (name "C") (priority 1)
                (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2)
                (fill (thermal_gap 0.5) (thermal_bridge_width 0.5))
                (polygon (pts (xy 40 0) (xy 50 0) (xy 50 10) (xy 40 10)))))"#,
        )
        .unwrap();
        let mut doc = crate::engine::Document::open(&pcb).unwrap();
        let before = doc.text().unwrap();
        let tree = sexpr::parse(&before).unwrap();
        let zones = collect_managed_zones(&tree, &HashMap::new());
        // Delete A, rename both B and C to "A" -> B gets "A" (freed by delete), C gets "A_1".
        let edits = vec![
            ZoneEdit { name: "A".into(), priority: 3, delete: true },
            ZoneEdit { name: "A".into(), priority: 2, delete: false },
            ZoneEdit { name: "A".into(), priority: 1, delete: false },
        ];
        let plan = plan_zones_manager(&tree, &zones, &edits).unwrap();
        assert_eq!(plan.renamed, vec![("A".to_string(), "A_1".to_string())]);
        let delete_ids: Vec<u64> = plan.deleted_uuids.iter().map(|u| doc.find(u).unwrap()).collect();
        crate::engine::steps::together(|| -> Result<(), String> {
            commit_zones_manager_steps(
                &mut doc,
                !plan.modified.is_empty(),
                !delete_ids.is_empty(),
                |d| d.rewrite("Zones Manager", &plan.modified),
                |d| d.apply(&Edit::Delete { ids: delete_ids.clone() }).map(|_| ()),
                |d| d.take_back(),
            )
        })
        .unwrap();
        let mut names: Vec<String> = doc.board_zone_names_by_id().unwrap().into_iter().map(|(_, n)| n).collect();
        names.sort();
        assert_eq!(names, vec!["A", "A_1"]);
        // Both rewrite and delete share one step ID under `steps::together`, so one Ctrl+Z
        // undoes both and restores exact original bytes (including deleted A).
        let step = doc.history().last().expect("step recorded");
        let mut undone = 0;
        while doc.history().last() == Some(step) {
            doc.undo().unwrap();
            undone += 1;
        }
        assert_eq!(undone, 2, "rewrite and delete must share one undo step");
        assert_eq!(doc.text().unwrap(), before);
    }
}
