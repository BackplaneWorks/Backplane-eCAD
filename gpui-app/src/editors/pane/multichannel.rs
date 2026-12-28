//! Multichannel layout replication (`pcbnew.Multichannel.repeatLayout` and
//! `pcbnew.Multichannel.updateLinkedLayouts`), wired to Blood's oracle-verified
//! `kiapi.backplane.ReplicateLayout` engine RPC (`pkg/kicad_ipc/src/replicate_lib.blood`).
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use crate::engine::agents;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub(super) const REPLICATE_RPC: &str = "kiapi.backplane.ReplicateLayout";
pub(super) const LINKED_PLACEMENT_SINCE: i64 = 20261018;

pub(super) fn check_link_areas_version(link_areas: bool, board_version: i64) -> Result<(), String> {
    if link_areas && board_version < LINKED_PLACEMENT_SINCE {
        return Err(
            "Linked placement rule areas require board format 20261018 or newer. Turn off Link rule areas or save the board in the newest KiCad first."
                .into(),
        );
    }
    Ok(())
}

/// Channel kind constants matching `pkg/pcbnew/src/replicate.blood`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u64)]
pub(super) enum ChannelKind {
    Auto = 0,
    RuleArea = 1,
    Sheet = 2,
    Group = 3,
    Class = 4,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ChannelInfo {
    pub name: String,
    pub kind: ChannelKind,
    pub label: String,
    pub uuid: Option<String>,
    pub rule_area_bbox: Option<[f64; 4]>,
    pub rule_area_origin: Option<String>,
}

impl ChannelInfo {
    /// Identifier passed to `kiapi.backplane.ReplicateLayout`.
    /// For placement rule areas, uses the UUID when present (`replicate.blood:688`
    /// resolves UUID first, avoiding ambiguity when two rule areas share a name).
    pub(super) fn rpc_target(&self) -> String {
        if self.kind == ChannelKind::RuleArea
            && let Some(u) = self.uuid.as_deref().filter(|s| !s.is_empty())
        {
            return u.to_owned();
        }
        self.name.clone()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReplicateRequestSpec {
    pub source: String,
    pub source_kind: u64,
    pub targets: Vec<(String, u64)>,
    pub copy_placement: bool,
    pub copy_tracks: bool,
    pub copy_zones: bool,
    pub copy_drawings: bool,
    pub connected_routing_only: bool,
    pub include_locked: bool,
    pub group_items: bool,
    pub link_areas: bool,
    pub create_rule_areas: bool,
    pub anchor_id: Option<String>,
    pub dry_run: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct TargetSummary {
    pub target: String,
    pub ok: bool,
    pub error_message: String,
    pub footprints_moved: u64,
    pub tracks_created: u64,
    pub zones_created: u64,
    pub drawings_created: u64,
    pub items_removed: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ReplicateSummary {
    pub source: String,
    pub all_succeeded: bool,
    pub succeeded_count: u64,
    pub failed_count: u64,
    pub results: Vec<TargetSummary>,
}

impl ReplicateSummary {
    /// Replace any echoed rule-area UUIDs in `source` and `results[].target` with
    /// their human-readable names/labels before formatting user-facing status messages.
    pub(super) fn remap_display_names(&mut self, names: &HashMap<String, String>) {
        if let Some(display) = names.get(&self.source) {
            self.source = display.clone();
        }
        for r in &mut self.results {
            if let Some(display) = names.get(&r.target) {
                r.target = display.clone();
            }
        }
    }

    pub(super) fn format_status(&self) -> Result<String, String> {
        if self.succeeded_count == 0 && self.failed_count == 0 {
            return Err("No matching target channels were found to replicate onto.".into());
        }
        if self.succeeded_count == 0 {
            let detail = self
                .results
                .iter()
                .find(|r| !r.ok && !r.error_message.is_empty())
                .map(|r| format!("{}: {}", r.target, r.error_message))
                .unwrap_or_else(|| "all target channels failed".into());
            return Err(format!("Repeat layout failed ({detail})"));
        }

        let moved: u64 = self.results.iter().filter(|r| r.ok).map(|r| r.footprints_moved).sum();
        let tracks: u64 = self.results.iter().filter(|r| r.ok).map(|r| r.tracks_created).sum();
        let zones: u64 = self.results.iter().filter(|r| r.ok).map(|r| r.zones_created).sum();
        let drawings: u64 = self.results.iter().filter(|r| r.ok).map(|r| r.drawings_created).sum();
        let removed: u64 = self.results.iter().filter(|r| r.ok).map(|r| r.items_removed).sum();

        let mut parts = Vec::new();
        if moved > 0 {
            parts.push(format!("{moved} footprint{} moved", if moved == 1 { "" } else { "s" }));
        }
        if tracks > 0 {
            parts.push(format!("{tracks} track{}", if tracks == 1 { "" } else { "s" }));
        }
        if zones > 0 {
            parts.push(format!("{zones} zone{}", if zones == 1 { "" } else { "s" }));
        }
        if drawings > 0 {
            parts.push(format!("{drawings} drawing{}", if drawings == 1 { "" } else { "s" }));
        }
        if removed > 0 {
            parts.push(format!("{removed} item{} removed", if removed == 1 { "" } else { "s" }));
        }
        let detail = if parts.is_empty() {
            "no changes needed".to_owned()
        } else {
            parts.join(", ")
        };
        let mut msg = format!(
            "Replicated '{}' to {} channel{}: {detail}",
            self.source,
            self.succeeded_count,
            if self.succeeded_count == 1 { "" } else { "s" }
        );
        if self.failed_count > 0 {
            let first_err = self
                .results
                .iter()
                .find(|r| !r.ok && !r.error_message.is_empty())
                .map(|r| format!(": {}: {}", r.target, r.error_message))
                .unwrap_or_default();
            msg.push_str(&format!(" ({} failed{first_err})", self.failed_count));
        }
        Ok(msg)
    }
}

fn footprint_sheet(fp: &Sexpr) -> Option<String> {
    if let Some(s) = fp.get("sheetname").map(|n| n.arg(0)).filter(|s| !s.is_empty()) {
        return Some(s);
    }
    for prop in fp.all("property") {
        let key = prop.arg(0);
        if key == "Sheetname" || key == "Sheet name" {
            let val = prop.arg(1);
            if !val.is_empty() {
                return Some(val);
            }
        }
    }
    None
}

fn is_placement_rule_area(zone: &Sexpr) -> bool {
    zone.get("placement")
        .and_then(|p| p.get("enabled"))
        .map(|e| e.arg(0))
        == Some("yes".into())
}

fn zone_polygon_bbox(zone: &Sexpr) -> Option<[f64; 4]> {
    let pts = zone.get("polygon")?.get("pts")?;
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut any = false;
    for pt in pts.all("xy") {
        if let (Some(x), Some(y)) = (pt.num(0), pt.num(1)) {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
            any = true;
        }
    }
    any.then_some([min_x, min_y, max_x, max_y])
}

fn zone_placement_origin(zone: &Sexpr) -> Option<String> {
    let p = zone.get("placement")?;
    p.get("group")
        .or_else(|| p.get("component_class"))
        .or_else(|| p.get("sheetname"))
        .map(|n| n.arg(0))
        .filter(|s| !s.is_empty())
}

fn footprint_pos(fp: &Sexpr) -> Option<[f64; 2]> {
    if let Some(tr) = fp.at(&["transform", "translate"])
        && let (Some(x), Some(y)) = (tr.num(0), tr.num(1))
    {
        return Some([x, y]);
    }
    let at = fp.get("at")?;
    Some([at.num(0)?, at.num(1)?])
}

fn extend_bbox(acc: &mut Option<[f64; 4]>, b: [f64; 4]) {
    match acc {
        Some(cur) => {
            cur[0] = cur[0].min(b[0]);
            cur[1] = cur[1].min(b[1]);
            cur[2] = cur[2].max(b[2]);
            cur[3] = cur[3].max(b[3]);
        }
        None => *acc = Some(b),
    }
}

fn extend_bbox_pt(acc: &mut Option<[f64; 4]>, p: [f64; 2]) {
    // Include a small 0.5 mm footprint pad/courtyard margin around footprint origins so
    // interleaved single-row sheets still produce a non-degenerate bounding box.
    extend_bbox(acc, [p[0] - 0.5, p[1] - 0.5, p[0] + 0.5, p[1] + 0.5]);
}

/// Discover candidate channels (placement rule areas, hierarchical sheets, named groups,
/// component classes) from the open PCB S-expression, matching `pkg/pcbnew/src/replicate.blood`.
pub(super) fn discover_channels(board: &Sexpr) -> Vec<ChannelInfo> {
    let mut out = Vec::new();
    let mut seen: HashSet<(ChannelKind, String)> = HashSet::new();
    let group_hierarchy = GroupHierarchy::from_board(board);

    // 1. Placement rule areas (keep duplicate-named areas distinct via UUID)
    let mut rule_areas = Vec::new();
    let mut seen_rule_uuids: HashSet<String> = HashSet::new();
    let mut rule_name_counts: HashMap<String, usize> = HashMap::new();
    let mut area_bbox_by_origin: HashMap<String, [f64; 4]> = HashMap::new();
    for z in board.all("zone") {
        if !is_placement_rule_area(z) {
            continue;
        }
        let uuid = z.get("uuid").map(|u| u.arg(0)).filter(|s| !s.is_empty());
        let name = z
            .get("name")
            .map(|n| n.arg(0))
            .filter(|s| !s.is_empty())
            .or_else(|| uuid.clone());
        let Some(name) = name else { continue };
        if let Some(u) = &uuid {
            if !seen_rule_uuids.insert(u.clone()) {
                continue;
            }
        } else if !seen.insert((ChannelKind::RuleArea, name.clone())) {
            continue;
        }
        *rule_name_counts.entry(name.clone()).or_insert(0) += 1;
        let bbox = zone_polygon_bbox(z);
        let origin = zone_placement_origin(z);
        if let (Some(orig), Some(bb)) = (&origin, bbox) {
            let mut acc = area_bbox_by_origin.get(orig).copied();
            extend_bbox(&mut acc, bb);
            if let Some(merged) = acc {
                area_bbox_by_origin.insert(orig.clone(), merged);
            }
        }
        rule_areas.push(ChannelInfo {
            label: format!("Rule Area: {name}"),
            name,
            kind: ChannelKind::RuleArea,
            uuid,
            rule_area_bbox: bbox,
            rule_area_origin: origin,
        });
    }
    // Use 8-char UUID prefixes for duplicate-named rule areas, falling back to full UUID
    // whenever two areas with the same name share the same 8-char prefix.
    let mut short_prefix_counts: HashMap<(String, String), usize> = HashMap::new();
    for area in &rule_areas {
        if rule_name_counts.get(&area.name).copied().unwrap_or(0) > 1
            && let Some(u) = &area.uuid
        {
            let short: String = u.chars().take(8).collect();
            *short_prefix_counts
                .entry((area.name.clone(), short))
                .or_insert(0) += 1;
        }
    }
    for area in &mut rule_areas {
        if rule_name_counts.get(&area.name).copied().unwrap_or(0) > 1
            && let Some(u) = &area.uuid
        {
            let short: String = u.chars().take(8).collect();
            let tag = if short_prefix_counts
                .get(&(area.name.clone(), short.clone()))
                .copied()
                .unwrap_or(0)
                > 1
            {
                u.as_str()
            } else {
                short.as_str()
            };
            area.label = format!("Rule Area: {} ({tag})", area.name);
        }
    }
    rule_areas.sort_by(|a, b| a.label.cmp(&b.label));
    out.extend(rule_areas);

    // 2. Hierarchical sheets, component classes, and footprint bounds per sheet/group/class
    let mut sheets = Vec::new();
    let mut classes = Vec::new();
    let mut sheet_bboxes: HashMap<String, Option<[f64; 4]>> = HashMap::new();
    let mut group_bboxes: HashMap<String, Option<[f64; 4]>> = HashMap::new();
    let mut class_bboxes: HashMap<String, Option<[f64; 4]>> = HashMap::new();
    for fp in board.all("footprint") {
        let pos = footprint_pos(fp);
        if let Some(u) = fp.get("uuid").map(|n| n.arg(0)).filter(|s| !s.is_empty())
            && let Some(p) = pos
        {
            for gname in group_hierarchy.ancestor_names(&u) {
                extend_bbox_pt(group_bboxes.entry(gname.to_owned()).or_insert(None), p);
            }
        }
        if let Some(sheet) = footprint_sheet(fp) {
            if sheet != "/" {
                if let Some(p) = pos {
                    extend_bbox_pt(sheet_bboxes.entry(sheet.clone()).or_insert(None), p);
                }
                if seen.insert((ChannelKind::Sheet, sheet.clone())) {
                    sheets.push(ChannelInfo {
                        label: format!("Sheet: {sheet}"),
                        name: sheet.clone(),
                        kind: ChannelKind::Sheet,
                        uuid: None,
                        rule_area_bbox: None,
                        rule_area_origin: None,
                    });
                }
            }
            let steps: Vec<&str> = sheet.split('/').filter(|s| !s.is_empty()).collect();
            let mut prefix = "/".to_owned();
            for (i, step) in steps.iter().enumerate() {
                if i + 1 == steps.len() {
                    break;
                }
                prefix.push_str(step);
                prefix.push('/');
                if let Some(p) = pos {
                    extend_bbox_pt(sheet_bboxes.entry(prefix.clone()).or_insert(None), p);
                }
                if seen.insert((ChannelKind::Sheet, prefix.clone())) {
                    sheets.push(ChannelInfo {
                        label: format!("Sheet: {prefix}"),
                        name: prefix.clone(),
                        kind: ChannelKind::Sheet,
                        uuid: None,
                        rule_area_bbox: None,
                        rule_area_origin: None,
                    });
                }
            }
        }
        if let Some(cc) = fp.get("component_classes") {
            for c in cc.all("class") {
                let cname = c.arg(0);
                if !cname.is_empty() {
                    if let Some(p) = pos {
                        extend_bbox_pt(class_bboxes.entry(cname.clone()).or_insert(None), p);
                    }
                    if seen.insert((ChannelKind::Class, cname.clone())) {
                        classes.push(ChannelInfo {
                            label: format!("Class: {cname}"),
                            name: cname,
                            kind: ChannelKind::Class,
                            uuid: None,
                            rule_area_bbox: None,
                            rule_area_origin: None,
                        });
                    }
                }
            }
        }
    }
    for s in &mut sheets {
        let mut acc = sheet_bboxes.get(&s.name).copied().flatten();
        if let Some(&area_bb) = area_bbox_by_origin.get(&s.name) {
            extend_bbox(&mut acc, area_bb);
        }
        s.rule_area_bbox = acc;
    }
    sheets.sort_by(|a, b| a.name.cmp(&b.name));
    out.extend(sheets);

    // 3. Named groups
    let mut groups = Vec::new();
    for g in board.all("group") {
        let name = g.arg(0);
        if name.is_empty() {
            continue;
        }
        let uuid = g.get("uuid").map(|u| u.arg(0)).filter(|s| !s.is_empty());
        if seen.insert((ChannelKind::Group, name.clone())) {
            let bbox = group_bboxes.get(&name).copied().flatten();
            groups.push(ChannelInfo {
                label: format!("Group: {name}"),
                name,
                kind: ChannelKind::Group,
                uuid,
                rule_area_bbox: bbox,
                rule_area_origin: None,
            });
        }
    }
    groups.sort_by(|a, b| a.name.cmp(&b.name));
    out.extend(groups);

    // 4. Component classes
    for c in &mut classes {
        c.rule_area_bbox = class_bboxes.get(&c.name).copied().flatten();
    }
    classes.sort_by(|a, b| a.name.cmp(&b.name));
    out.extend(classes);

    out
}

/// Infer the best default source channel index from the currently selected item UUIDs.
pub(super) fn infer_source_channel(
    board: &Sexpr,
    selected_uuids: &HashSet<String>,
    channels: &[ChannelInfo],
) -> usize {
    if channels.is_empty() || selected_uuids.is_empty() {
        return 0;
    }
    // 1. Direct UUID match on a placement rule area or group.
    for (idx, ch) in channels.iter().enumerate() {
        if let Some(u) = &ch.uuid
            && selected_uuids.contains(u)
        {
            return idx;
        }
    }
    // 2. Selected footprint -> match its sheet or component class.
    for fp in board.all("footprint") {
        let Some(u) = fp.get("uuid").map(|n| n.arg(0)) else { continue };
        if !selected_uuids.contains(&u) {
            continue;
        }
        if let Some(sheet) = footprint_sheet(fp)
            && let Some(idx) = channels
                .iter()
                .position(|c| c.kind == ChannelKind::Sheet && c.name == sheet)
        {
            return idx;
        }
        if let Some(cc) = fp.get("component_classes") {
            for c in cc.all("class") {
                let cname = c.arg(0);
                if let Some(idx) = channels
                    .iter()
                    .position(|ch| ch.kind == ChannelKind::Class && ch.name == cname)
                {
                    return idx;
                }
            }
        }
    }
    0
}

#[derive(Clone, Debug)]
struct LinkedArea {
    name: String,
    uuid: String,
    link_id: String,
    copy_placement: bool,
    copy_tracks: bool,
    connected_routing_only: bool,
    other_items: bool,
    group_items: bool,
    include_locked: bool,
    anchor_id: Option<String>,
    parts: HashSet<String>,
}

/// Match a footprint sheet path against a placement rule's `sheetname`, matching
/// `pkg/pcbnew/src/replicate.blood:521-539` (`under()`): root `"/"` matches all sheets,
/// and non-root rules match per path component using `wild_match`.
fn sheet_under(fp_sheet: &str, rule_sheet: &str) -> bool {
    if rule_sheet.is_empty() {
        return false;
    }
    let r = rule_sheet.strip_suffix('/').unwrap_or(rule_sheet);
    let r_parts: Vec<&str> = r.split('/').filter(|s| !s.is_empty()).collect();
    if r_parts.is_empty() {
        // Root "/" matches every sheet.
        return true;
    }
    let f = fp_sheet.strip_suffix('/').unwrap_or(fp_sheet);
    let f_parts: Vec<&str> = f.split('/').filter(|s| !s.is_empty()).collect();
    if r_parts.len() > f_parts.len() {
        return false;
    }
    r_parts
        .iter()
        .zip(&f_parts)
        .all(|(rp, fp)| wild_match(rp, fp))
}

/// Wildcard matcher (`*` matches any sequence, `?` matches one character),
/// matching `pcbnew.rules.wild` / `pkg/kicad_doc/netclass.blood:171`.
fn wild_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] != '*' && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, ti));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

struct GroupHierarchy {
    /// Child UUID -> direct enclosing group UUID.
    parent_of: HashMap<String, String>,
    /// Group UUID -> group name.
    name_of: HashMap<String, String>,
    /// Group UUID -> direct member UUIDs.
    members_of: HashMap<String, Vec<String>>,
}

impl GroupHierarchy {
    fn from_board(board: &Sexpr) -> Self {
        let mut parent_of = HashMap::new();
        let mut name_of = HashMap::new();
        let mut members_of = HashMap::new();
        for g in board.all("group") {
            let Some(guuid) = g.get("uuid").map(|u| u.arg(0)).filter(|s| !s.is_empty()) else {
                continue;
            };
            name_of.insert(guuid.clone(), g.arg(0));
            let mut members = Vec::new();
            if let Some(m) = g.get("members") {
                for item in m.items().iter().skip(1) {
                    let child = item.text();
                    if !child.is_empty() {
                        parent_of.entry(child.clone()).or_insert_with(|| guuid.clone());
                        members.push(child);
                    }
                }
            }
            members_of.insert(guuid, members);
        }
        Self { parent_of, name_of, members_of }
    }

    /// Ancestor group names of `uuid`, walking up `parent_of` with cycle protection.
    fn ancestor_names(&self, uuid: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut cur = self.parent_of.get(uuid).map(String::as_str);
        while let Some(gid) = cur {
            if !seen.insert(gid) {
                break;
            }
            if let Some(name) = self.name_of.get(gid)
                && !name.is_empty()
            {
                out.push(name.as_str());
            }
            cur = self.parent_of.get(gid).map(String::as_str);
        }
        out
    }

    /// Walk up from `uuid` (checking `uuid` itself if it is a group) to the first group
    /// that directly contains at least one UUID in `linked_uuids` (`multichannel_tool.cpp:384-398`).
    fn linked_areas_for(&self, uuid: &str, linked_uuids: &HashSet<&str>) -> Vec<String> {
        if linked_uuids.contains(uuid) {
            return vec![uuid.to_owned()];
        }
        let mut seen = HashSet::new();
        let mut cur = if self.members_of.contains_key(uuid) {
            Some(uuid)
        } else {
            self.parent_of.get(uuid).map(String::as_str)
        };
        while let Some(gid) = cur {
            if !seen.insert(gid) {
                break;
            }
            if let Some(members) = self.members_of.get(gid) {
                let found: Vec<String> = members
                    .iter()
                    .filter(|m| linked_uuids.contains(m.as_str()))
                    .cloned()
                    .collect();
                if !found.is_empty() {
                    return found;
                }
            }
            cur = self.parent_of.get(gid).map(String::as_str);
        }
        Vec::new()
    }
}

fn area_footprint_uuids(
    board: &Sexpr,
    placement: &Sexpr,
    groups: &GroupHierarchy,
) -> HashSet<String> {
    let mut parts = HashSet::new();
    let (kind, origin) = if let Some(g) = placement.get("group").map(|n| n.arg(0)).filter(|s| !s.is_empty()) {
        (ChannelKind::Group, g)
    } else if let Some(c) = placement.get("component_class").map(|n| n.arg(0)).filter(|s| !s.is_empty()) {
        (ChannelKind::Class, c)
    } else if let Some(s) = placement.get("sheetname").map(|n| n.arg(0)).filter(|s| !s.is_empty()) {
        (ChannelKind::Sheet, s)
    } else {
        return parts;
    };

    for fp in board.all("footprint") {
        let Some(u) = fp.get("uuid").map(|n| n.arg(0)).filter(|s| !s.is_empty()) else {
            continue;
        };
        let matched = match kind {
            ChannelKind::Sheet => footprint_sheet(fp).is_some_and(|s| sheet_under(&s, &origin)),
            ChannelKind::Class => fp
                .get("component_classes")
                .is_some_and(|cc| cc.all("class").any(|c| wild_match(&origin, &c.arg(0)))),
            ChannelKind::Group => groups
                .ancestor_names(&u)
                .into_iter()
                .any(|gname| wild_match(&origin, gname)),
            _ => false,
        };
        if matched {
            parts.insert(u);
        }
    }
    parts
}

fn collect_linked_areas(
    board: &Sexpr,
    groups: &GroupHierarchy,
) -> (Vec<LinkedArea>, HashSet<String>) {
    let mut linked = Vec::new();
    let mut unlinked_uuids = HashSet::new();
    for z in board.all("zone") {
        if !is_placement_rule_area(z) {
            continue;
        }
        let uuid = z.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
        let name = z
            .get("name")
            .map(|n| n.arg(0))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| uuid.clone());
        let Some(placement) = z.get("placement") else {
            continue;
        };
        let Some(link) = placement.get("link") else {
            if !uuid.is_empty() {
                unlinked_uuids.insert(uuid);
            }
            continue;
        };
        let link_id = link.arg(0);
        if link_id.is_empty() || name.is_empty() {
            if !uuid.is_empty() {
                unlinked_uuids.insert(uuid);
            }
            continue;
        }
        let flag = |key: &str, default: bool| -> bool {
            link.get(key)
                .map(|n| n.arg(0))
                .map(|v| if default { v != "no" } else { v == "yes" })
                .unwrap_or(default)
        };
        let anchor_id = link
            .get("anchor")
            .map(|a| a.arg(0))
            .filter(|s| !s.is_empty());
        let parts = area_footprint_uuids(board, placement, groups);
        linked.push(LinkedArea {
            name,
            uuid,
            link_id,
            copy_placement: flag("placement", true),
            copy_tracks: flag("routing", true),
            connected_routing_only: flag("connected_routing", false),
            other_items: flag("other_items", true),
            group_items: flag("group_items", false),
            include_locked: flag("locked_items", false),
            anchor_id,
            parts,
        });
    }
    (linked, unlinked_uuids)
}

/// Build the `ReplicateLayout` request for `pcbnew.Multichannel.updateLinkedLayouts`
/// from the currently selected linked placement rule area (or an enclosing group containing one).
/// Returns `(request, skipped_sibling_names)`.
pub(super) fn plan_update_linked_layouts(
    board: &Sexpr,
    selected_uuids: &HashSet<String>,
) -> Result<(ReplicateRequestSpec, Vec<String>), String> {
    let groups = GroupHierarchy::from_board(board);
    let (linked, unlinked_uuids) = collect_linked_areas(board, &groups);
    if linked.is_empty() {
        return Err(
            "No linked placement rule areas found on this board. Run Repeat Layout with Link rule areas enabled first."
                .into(),
        );
    }

    let linked_uuid_set: HashSet<&str> = linked
        .iter()
        .filter(|a| !a.uuid.is_empty())
        .map(|a| a.uuid.as_str())
        .collect();
    let mut resolved_selected: HashSet<String> = HashSet::new();
    for sel in selected_uuids {
        for area_uuid in groups.linked_areas_for(sel, &linked_uuid_set) {
            resolved_selected.insert(area_uuid);
        }
    }

    let selected_linked: Vec<&LinkedArea> = linked
        .iter()
        .filter(|a| !a.uuid.is_empty() && resolved_selected.contains(&a.uuid))
        .collect();
    let source = match selected_linked.as_slice() {
        [one] => *one,
        [] => {
            if selected_uuids.iter().any(|u| unlinked_uuids.contains(u)) {
                return Err(
                    "The selected placement rule area is not linked to any other layout. Run Repeat Layout with Link rule areas enabled first."
                        .into(),
                );
            }
            return Err("Select a linked placement rule area to update its linked layouts.".into());
        }
        _ => {
            return Err(
                "Select a single linked placement rule area as the source for Update Linked Layouts."
                    .into(),
            );
        }
    };

    let siblings: Vec<&LinkedArea> = linked
        .iter()
        .filter(|a| a.link_id == source.link_id && a.uuid != source.uuid)
        .collect();
    if siblings.is_empty() {
        return Err("This placement rule area has no other linked rule areas to update.".into());
    }

    // Count footprint membership across ALL linked placement rule areas (including siblings
    // and the source itself), matching KiCad `multichannel_tool.cpp:2914-3050`.
    let mut part_counts: HashMap<&str, usize> = HashMap::new();
    for area in &linked {
        for p in &area.parts {
            *part_counts.entry(p.as_str()).or_insert(0) += 1;
        }
    }
    if source
        .parts
        .iter()
        .any(|p| part_counts.get(p.as_str()).copied().unwrap_or(0) > 1)
    {
        return Err(
            "Cannot update linked layout: the source rule area shares footprints with another linked rule area."
                .into(),
        );
    }

    let mut name_counts: HashMap<&str, usize> = HashMap::new();
    for a in &linked {
        *name_counts.entry(a.name.as_str()).or_insert(0) += 1;
    }
    let area_rpc_id = |a: &LinkedArea| -> String {
        if !a.uuid.is_empty() { a.uuid.clone() } else { a.name.clone() }
    };
    let area_display = |a: &LinkedArea| -> String {
        if name_counts.get(a.name.as_str()).copied().unwrap_or(0) > 1 && !a.uuid.is_empty() {
            let short: String = a.uuid.chars().take(8).collect();
            format!("{} ({short})", a.name)
        } else {
            a.name.clone()
        }
    };
    let mut targets = Vec::new();
    let mut skipped = Vec::new();
    for t in siblings {
        if t.parts
            .iter()
            .any(|p| part_counts.get(p.as_str()).copied().unwrap_or(0) > 1)
        {
            skipped.push(area_display(t));
        } else {
            targets.push((area_rpc_id(t), ChannelKind::RuleArea as u64));
        }
    }
    if targets.is_empty() {
        return Err(
            "All linked target rule areas share footprints with another linked rule area and were skipped."
                .into(),
        );
    }

    Ok((
        ReplicateRequestSpec {
            source: area_rpc_id(source),
            source_kind: ChannelKind::RuleArea as u64,
            targets,
            copy_placement: source.copy_placement,
            copy_tracks: source.copy_tracks,
            copy_zones: source.other_items,
            copy_drawings: source.other_items,
            connected_routing_only: source.connected_routing_only,
            include_locked: source.include_locked,
            group_items: source.group_items,
            // Keep existing link IDs intact instead of regenerating them on partial failures.
            link_areas: false,
            create_rule_areas: false,
            anchor_id: source.anchor_id.clone(),
            dry_run: false,
        },
        skipped,
    ))
}

fn encode_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut b = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

fn put_uint(out: &mut Vec<u8>, field: u32, v: u64) {
    encode_varint(out, u64::from(field) << 3);
    encode_varint(out, v);
}

fn put_bool(out: &mut Vec<u8>, field: u32, v: bool) {
    put_uint(out, field, u64::from(v));
}

fn put_bytes(out: &mut Vec<u8>, field: u32, data: &[u8]) {
    encode_varint(out, (u64::from(field) << 3) | 2);
    encode_varint(out, data.len() as u64);
    out.extend_from_slice(data);
}

/// Encode a `kiapi.backplane.ReplicateLayout` protobuf request matching
/// `pkg/kicad_ipc/src/replicate_lib.blood:295-324`.
pub(super) fn encode_replicate_layout(board_path: &Path, spec: &ReplicateRequestSpec) -> Vec<u8> {
    let mut out = agents::field(1, &agents::board_spec(board_path));
    put_bytes(&mut out, 2, spec.source.as_bytes());
    if spec.source_kind != 0 {
        put_uint(&mut out, 3, spec.source_kind);
    }
    for (name, kind) in &spec.targets {
        let mut tb = Vec::new();
        put_bytes(&mut tb, 1, name.as_bytes());
        if *kind != 0 {
            put_uint(&mut tb, 2, *kind);
        }
        put_bytes(&mut out, 4, &tb);
    }
    put_bool(&mut out, 5, spec.copy_placement);
    put_bool(&mut out, 6, spec.copy_tracks);
    put_bool(&mut out, 7, spec.copy_zones);
    put_bool(&mut out, 8, spec.copy_drawings);
    put_bool(&mut out, 9, spec.connected_routing_only);
    put_bool(&mut out, 10, spec.include_locked);
    put_bool(&mut out, 11, spec.group_items);
    put_bool(&mut out, 12, spec.link_areas);
    put_bool(&mut out, 13, spec.create_rule_areas);
    if let Some(anchor) = spec.anchor_id.as_deref().filter(|s| !s.is_empty()) {
        let mut id_msg = Vec::new();
        put_bytes(&mut id_msg, 1, anchor.as_bytes());
        put_bytes(&mut out, 15, &id_msg);
    }
    if spec.dry_run {
        put_bool(&mut out, 16, true);
    }
    out
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val = 0u64;
    let mut shift = 0u32;
    while *pos < buf.len() {
        let b = buf[*pos];
        *pos += 1;
        val |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(val);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
    None
}

fn read_field<'a>(buf: &'a [u8], pos: &mut usize) -> Option<(u32, u8, u64, &'a [u8])> {
    let tag = read_varint(buf, pos)?;
    let field = (tag >> 3) as u32;
    let wire = (tag & 7) as u8;
    match wire {
        0 => {
            let v = read_varint(buf, pos)?;
            Some((field, wire, v, &[]))
        }
        1 => {
            if *pos + 8 > buf.len() {
                return None;
            }
            let slice = &buf[*pos..*pos + 8];
            *pos += 8;
            Some((field, wire, 0, slice))
        }
        2 => {
            let len = read_varint(buf, pos)? as usize;
            if *pos + len > buf.len() {
                return None;
            }
            let slice = &buf[*pos..*pos + len];
            *pos += len;
            Some((field, wire, 0, slice))
        }
        5 => {
            if *pos + 4 > buf.len() {
                return None;
            }
            let slice = &buf[*pos..*pos + 4];
            *pos += 4;
            Some((field, wire, 0, slice))
        }
        _ => None,
    }
}

fn decode_target_result(buf: &[u8]) -> TargetSummary {
    let mut out = TargetSummary::default();
    let mut pos = 0;
    while let Some((field, wire, v, slice)) = read_field(buf, &mut pos) {
        match (field, wire) {
            (1, 2) => out.target = String::from_utf8_lossy(slice).into_owned(),
            (3, 0) => out.ok = v != 0,
            (4, 2) => out.error_message = String::from_utf8_lossy(slice).into_owned(),
            (9, 0) => out.footprints_moved = v,
            (10, 0) => out.tracks_created = v,
            (11, 0) => out.zones_created = v,
            (12, 0) => out.drawings_created = v,
            (13, 0) => out.items_removed = v,
            _ => {}
        }
    }
    out
}

/// Decode a `kiapi.backplane.ReplicateLayoutResponse` protobuf payload.
pub(super) fn decode_replicate_layout_response(buf: &[u8]) -> ReplicateSummary {
    let mut out = ReplicateSummary::default();
    let mut pos = 0;
    while let Some((field, wire, v, slice)) = read_field(buf, &mut pos) {
        match (field, wire) {
            (1, 2) => out.source = String::from_utf8_lossy(slice).into_owned(),
            (4, 0) => out.all_succeeded = v != 0,
            (5, 0) => out.succeeded_count = v,
            (6, 0) => out.failed_count = v,
            (7, 2) => out.results.push(decode_target_result(slice)),
            _ => {}
        }
    }
    out
}

/// Resolve user-entered comma-separated target names against discovered channels.
/// Only an actually blank string (`raw.trim().is_empty()`) means "all matching channels";
/// malformed nonblank lists (e.g. `", ,"`) and ambiguous bare names (e.g. `Rule Area: B`
/// colliding with `Group: B`, or duplicate-named rule areas) are refused cleanly.
pub(super) fn parse_target_list(
    raw: &str,
    channels: &[ChannelInfo],
) -> Result<Vec<(String, u64)>, String> {
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let tokens: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() {
        return Err(
            "Enter target channel names separated by commas, or leave blank for all matching channels."
                .into(),
        );
    }

    let mut out = Vec::with_capacity(tokens.len());
    for tok in tokens {
        let by_label: Vec<&ChannelInfo> = channels.iter().filter(|c| c.label == tok).collect();
        if let [one] = by_label.as_slice() {
            out.push((one.rpc_target(), one.kind as u64));
            continue;
        }
        if let Some(bare) = tok.strip_prefix("Rule Area: ") {
            let dup_areas: Vec<&ChannelInfo> = channels
                .iter()
                .filter(|c| c.kind == ChannelKind::RuleArea && c.name == bare)
                .collect();
            if dup_areas.len() > 1 {
                let choices = dup_areas
                    .iter()
                    .map(|c| c.label.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!(
                    "Target '{tok}' is ambiguous — specify the full label ({choices})."
                ));
            }
        }
        let by_uuid: Vec<&ChannelInfo> = channels
            .iter()
            .filter(|c| c.kind == ChannelKind::RuleArea && c.uuid.as_deref() == Some(tok))
            .collect();
        if let [one] = by_uuid.as_slice() {
            out.push((one.rpc_target(), one.kind as u64));
            continue;
        }
        let by_name: Vec<&ChannelInfo> = channels.iter().filter(|c| c.name == tok).collect();
        match by_name.as_slice() {
            [one] => out.push((one.rpc_target(), one.kind as u64)),
            [] => out.push((tok.to_owned(), ChannelKind::Auto as u64)),
            many => {
                let choices = many
                    .iter()
                    .map(|c| c.label.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!(
                    "Target '{tok}' is ambiguous — specify the full label ({choices})."
                ));
            }
        }
    }
    Ok(out)
}

fn target_matches_channel(target: &str, kind: u64, ch: &ChannelInfo) -> bool {
    if kind != ChannelKind::Auto as u64 && kind != ch.kind as u64 {
        return false;
    }
    if target == ch.rpc_target() || target == ch.name {
        return true;
    }
    if kind == ChannelKind::Auto as u64 {
        let t = target.trim_matches('/');
        if ch.kind == ChannelKind::RuleArea
            && let Some(origin) = ch.rule_area_origin.as_deref()
        {
            let o = origin.trim_matches('/');
            if target == origin || (!t.is_empty() && (t == o || o.rsplit('/').next() == Some(t))) {
                return true;
            }
        }
        if ch.kind == ChannelKind::Sheet {
            let n = ch.name.trim_matches('/');
            if !t.is_empty() && (t == n || n.rsplit('/').next() == Some(t)) {
                return true;
            }
        }
    }
    false
}

/// Names of target channels (placement rule areas, sheets, groups, or classes) whose
/// bounding box overlaps the source channel (warning before replication that source routing
/// inside the overlap may be removed).
pub(super) fn overlapping_rule_area_targets(
    source_idx: usize,
    targets: &[(String, u64)],
    channels: &[ChannelInfo],
) -> Vec<String> {
    let Some(source) = channels.get(source_idx) else {
        return Vec::new();
    };
    let Some([sx0, sy0, sx1, sy1]) = source.rule_area_bbox else {
        return Vec::new();
    };
    let overlaps = |b: [f64; 4]| sx0 < b[2] && b[0] < sx1 && sy0 < b[3] && b[1] < sy1;
    let source_id = source.rpc_target();

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (i, c) in channels.iter().enumerate() {
        if i == source_idx || (c.kind == source.kind && c.rpc_target() == source_id) {
            continue;
        }
        let selected = if targets.is_empty() {
            // Blank targets replicate onto other channels of the same kind (`replicate.blood:1906-1919`).
            c.kind == source.kind
        } else {
            targets
                .iter()
                .any(|(t, k)| target_matches_channel(t, *k, c))
        };
        if selected && c.rule_area_bbox.is_some_and(overlaps) && seen.insert(c.name.clone()) {
            out.push(c.name.clone());
        }
    }
    out
}

impl KicadBloodPane {
    fn selected_board_uuids(&self) -> HashSet<String> {
        let Ok(sheet) = self.sheets.get(&EditorMode::Pcb).ok_or(()) else {
            return HashSet::new();
        };
        sheet
            .tools
            .selection
            .iter()
            .filter_map(|&id| sheet.doc.uuid(id).ok())
            .collect()
    }

    pub(super) fn open_repeat_layout(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Repeat Layout is only available in the PCB Editor.".into());
        }
        let selected = self.selected_board_uuids();
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        if sheet.doc.behind()? {
            return Err("The board changed outside this window — reload before repeating layout.".into());
        }
        let path = sheet.doc.path().to_owned();
        let revision = sheet.doc.revision();
        let text = sheet.doc.text()?;
        let board = sexpr::parse(&text).map_err(|e| format!("Failed parsing board: {e:?}"))?;
        let channels = discover_channels(&board);
        if channels.is_empty() {
            return Err(
                "No channels found on this board (needs placement rule areas, hierarchical sheets, named groups, or component classes)."
                    .into(),
            );
        }
        let default_idx = infer_source_channel(&board, &selected, &channels);
        self.bulk = Some(bulk::Form::repeat_layout(path, revision, channels, default_idx));
        Ok(())
    }

    pub(super) fn apply_repeat_layout(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Repeat Layout is only available in the PCB Editor.".into());
        }
        let (path, revision, spec, display_names) = {
            let form = self
                .bulk
                .as_ref()
                .ok_or("Repeat Layout form is not open.")?;
            let (path, revision, spec) = form.repeat_layout_values()?;
            let display_names: HashMap<String, String> = form
                .repeat_layout_channels
                .iter()
                .filter_map(|c| {
                    c.uuid
                        .as_ref()
                        .filter(|u| !u.is_empty())
                        .map(|u| (u.clone(), c.name.clone()))
                })
                .collect();
            (path, revision, spec, display_names)
        };
        {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
            if sheet.doc.path() != path || sheet.doc.revision() != revision || sheet.doc.behind()? {
                return Err("The board changed while the form was open — reopen Repeat Layout.".into());
            }
            if spec.link_areas {
                check_link_areas_version(true, sheet.doc.board_version()?)?;
            }
        }
        let body = encode_replicate_layout(&path, &spec);
        let reply = agents::person_call(REPLICATE_RPC, &body)?;
        let mut summary = decode_replicate_layout_response(&reply);
        summary.remap_display_names(&display_names);
        if let Ok(sheet) = self.sheet() {
            let _ = sheet.catch_up();
        }
        self.message = Some(summary.format_status()?);
        Ok(())
    }

    pub(super) fn update_linked_layouts(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Update Linked Layouts is only available in the PCB Editor.".into());
        }
        let selected = self.selected_board_uuids();
        let (path, spec, skipped, display_names) = {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
            if sheet.doc.behind()? {
                return Err("The board changed outside this window — reload first.".into());
            }
            let text = sheet.doc.text()?;
            let board = sexpr::parse(&text).map_err(|e| format!("Failed parsing board: {e:?}"))?;
            let (spec, skipped) = plan_update_linked_layouts(&board, &selected)?;
            let display_names: HashMap<String, String> = discover_channels(&board)
                .into_iter()
                .filter_map(|c| {
                    c.uuid
                        .filter(|u| !u.is_empty())
                        .map(|u| (u, c.name))
                })
                .collect();
            (sheet.doc.path().to_owned(), spec, skipped, display_names)
        };
        let body = encode_replicate_layout(&path, &spec);
        let reply = agents::person_call(REPLICATE_RPC, &body)?;
        let mut summary = decode_replicate_layout_response(&reply);
        summary.remap_display_names(&display_names);
        if let Ok(sheet) = self.sheet() {
            let _ = sheet.catch_up();
        }
        let mut status = summary.format_status()?;
        if !skipped.is_empty() {
            status.push_str(&format!(
                " (skipped {}: shares footprints with another linked rule area)",
                skipped.join(", ")
            ));
        }
        self.message = Some(status);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    const TWO_CHANNEL_BOARD: &str = r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (general (thickness 1.6))
  (paper "A4")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (37 "F.SilkS" user))
  (setup (pad_to_mask_clearance 0))
  (net 0 "")
  (net 1 "/Ch1/SIG")
  (net 2 "/Ch2/SIG")
  (footprint "R:R_0603"
    (layer "F.Cu")
    (uuid "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1")
    (at 10 10)
    (property "Reference" "R1" (at 0 0) (layer "F.SilkS"))
    (property "Value" "10k" (at 0 0) (layer "F.Fab"))
    (path "/11111111-1111-4111-8111-111111111111/aaaa1111-1111-4111-8111-111111111111")
    (sheetname "/Ch1/")
    (pad "1" smd rect (at -0.8 0) (size 0.8 0.8) (layers "F.Cu") (net 1 "/Ch1/SIG"))
    (pad "2" smd rect (at 0.8 0) (size 0.8 0.8) (layers "F.Cu"))
  )
  (footprint "R:R_0603"
    (layer "F.Cu")
    (uuid "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa2")
    (at 20 10)
    (property "Reference" "R2" (at 0 0) (layer "F.SilkS"))
    (property "Value" "10k" (at 0 0) (layer "F.Fab"))
    (path "/11111111-1111-4111-8111-111111111111/aaaa2222-2222-4222-8222-222222222222")
    (sheetname "/Ch1/")
    (pad "1" smd rect (at -0.8 0) (size 0.8 0.8) (layers "F.Cu") (net 1 "/Ch1/SIG"))
    (pad "2" smd rect (at 0.8 0) (size 0.8 0.8) (layers "F.Cu"))
  )
  (segment (start 9.2 10) (end 19.2 10) (width 0.25) (layer "F.Cu") (net 1) (uuid "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb1"))
  (footprint "R:R_0603"
    (layer "F.Cu")
    (uuid "cccccccc-cccc-4ccc-8ccc-ccccccccccc1")
    (at 10 30)
    (property "Reference" "R3" (at 0 0) (layer "F.SilkS"))
    (property "Value" "10k" (at 0 0) (layer "F.Fab"))
    (path "/22222222-2222-4222-8222-222222222222/aaaa1111-1111-4111-8111-111111111111")
    (sheetname "/Ch2/")
    (pad "1" smd rect (at -0.8 0) (size 0.8 0.8) (layers "F.Cu") (net 2 "/Ch2/SIG"))
    (pad "2" smd rect (at 0.8 0) (size 0.8 0.8) (layers "F.Cu"))
  )
  (footprint "R:R_0603"
    (layer "F.Cu")
    (uuid "cccccccc-cccc-4ccc-8ccc-ccccccccccc2")
    (at 50 45)
    (property "Reference" "R4" (at 0 0) (layer "F.SilkS"))
    (property "Value" "10k" (at 0 0) (layer "F.Fab"))
    (path "/22222222-2222-4222-8222-222222222222/aaaa2222-2222-4222-8222-222222222222")
    (sheetname "/Ch2/")
    (pad "1" smd rect (at -0.8 0) (size 0.8 0.8) (layers "F.Cu") (net 2 "/Ch2/SIG"))
    (pad "2" smd rect (at 0.8 0) (size 0.8 0.8) (layers "F.Cu"))
  )
)"#;

    #[test]
    fn discovers_channels_and_infers_source_from_selection() {
        let board = sexpr::parse(TWO_CHANNEL_BOARD).unwrap();
        let channels = discover_channels(&board);
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0].kind, ChannelKind::Sheet);
        assert_eq!(channels[0].name, "/Ch1/");
        assert_eq!(channels[1].name, "/Ch2/");

        let sel = HashSet::from(["cccccccc-cccc-4ccc-8ccc-ccccccccccc1".to_owned()]);
        assert_eq!(infer_source_channel(&board, &sel, &channels), 1);
    }

    #[test]
    fn linked_rule_areas_plan_update_with_saved_options() {
        let src = r#"(kicad_pcb
  (version 20261031)
  (zone
    (name "Ch1Area")
    (uuid "11111111-1111-4111-8111-111111111111")
    (placement (enabled yes) (sheetname "/Ch1/")
      (link "99999999-9999-4999-8999-999999999999"
        (placement yes) (routing yes) (connected_routing yes) (other_items no)
        (group_items yes) (locked_items no) (anchor "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1"))))
  (zone
    (name "Ch2Area")
    (uuid "22222222-2222-4222-8222-222222222222")
    (placement (enabled yes) (sheetname "/Ch2/")
      (link "99999999-9999-4999-8999-999999999999"
        (placement yes) (routing yes) (connected_routing yes) (other_items no)
        (group_items yes) (locked_items no) (anchor "cccccccc-cccc-4ccc-8ccc-ccccccccccc1"))))
)"#;
        let board = sexpr::parse(src).unwrap();
        assert!(plan_update_linked_layouts(&board, &HashSet::new()).is_err());

        let sel = HashSet::from(["11111111-1111-4111-8111-111111111111".to_owned()]);
        let (plan, skipped) = plan_update_linked_layouts(&board, &sel).unwrap();
        assert_eq!(plan.source, "11111111-1111-4111-8111-111111111111");
        assert_eq!(plan.source_kind, ChannelKind::RuleArea as u64);
        assert_eq!(
            plan.targets,
            vec![("22222222-2222-4222-8222-222222222222".into(), ChannelKind::RuleArea as u64)]
        );
        assert!(skipped.is_empty());
        assert!(plan.copy_placement && plan.copy_tracks && plan.connected_routing_only);
        assert!(!plan.copy_zones && !plan.copy_drawings && plan.group_items && !plan.include_locked);
        assert!(!plan.link_areas, "Update Linked Layouts must keep existing link IDs");
        assert_eq!(plan.anchor_id.as_deref(), Some("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1"));
    }

    #[test]
    fn update_linked_refuses_singleton_and_skips_unrelated_shared_footprint_conflicts() {
        // Singleton linked area A next to compatible unlinked area B: must refuse (never expand to B).
        let singleton = r#"(kicad_pcb
  (version 20261031)
  (zone (name "AreaA") (uuid "11111111-1111-4111-8111-111111111111")
    (placement (enabled yes) (sheetname "/Ch1/") (link "99999999-9999-4999-8999-999999999999")))
  (zone (name "AreaB") (uuid "22222222-2222-4222-8222-222222222222")
    (placement (enabled yes) (sheetname "/Ch2/")))
)"#;
        let b1 = sexpr::parse(singleton).unwrap();
        let sel_a = HashSet::from(["11111111-1111-4111-8111-111111111111".to_owned()]);
        assert!(plan_update_linked_layouts(&b1, &sel_a).is_err());

        // Linked set A/B/C where B shares a footprint with unrelated linked D: B is skipped, C remains.
        let conflict = r#"(kicad_pcb
  (version 20261031)
  (footprint "R:R_0603" (uuid "f1") (sheetname "/Ch1/"))
  (footprint "R:R_0603" (uuid "f2") (sheetname "/Ch2/") (component_classes (class "Shared")))
  (footprint "R:R_0603" (uuid "f3") (sheetname "/Ch3/"))
  (zone (name "AreaA") (uuid "11111111-1111-4111-8111-111111111111")
    (placement (enabled yes) (sheetname "/Ch1/") (link "link-1")))
  (zone (name "AreaB") (uuid "22222222-2222-4222-8222-222222222222")
    (placement (enabled yes) (sheetname "/Ch2/") (link "link-1")))
  (zone (name "AreaC") (uuid "33333333-3333-4333-8333-333333333333")
    (placement (enabled yes) (sheetname "/Ch3/") (link "link-1")))
  (zone (name "AreaD") (uuid "44444444-4444-4444-8444-444444444444")
    (placement (enabled yes) (component_class "Shared") (link "link-2")))
)"#;
        let b2 = sexpr::parse(conflict).unwrap();
        let (plan, skipped) = plan_update_linked_layouts(&b2, &sel_a).unwrap();
        assert_eq!(
            plan.targets,
            vec![("33333333-3333-4333-8333-333333333333".into(), ChannelKind::RuleArea as u64)]
        );
        assert_eq!(skipped, vec!["AreaB".to_owned()]);
        assert!(!plan.link_areas);

        // Wildcard class `Sh*` in set2 covering footprints in both B and C blocks both targets.
        let wild_conflict = r#"(kicad_pcb
  (version 20261031)
  (footprint "R:R_0603" (uuid "f1") (sheetname "/Ch1/"))
  (footprint "R:R_0603" (uuid "f2") (sheetname "/Ch2/") (component_classes (class "Shared")))
  (footprint "R:R_0603" (uuid "f3") (sheetname "/Ch3/") (component_classes (class "Shared")))
  (zone (name "AreaA") (uuid "11111111-1111-4111-8111-111111111111")
    (placement (enabled yes) (sheetname "/Ch1/") (link "link-1")))
  (zone (name "AreaB") (uuid "22222222-2222-4222-8222-222222222222")
    (placement (enabled yes) (sheetname "/Ch2/") (link "link-1")))
  (zone (name "AreaC") (uuid "33333333-3333-4333-8333-333333333333")
    (placement (enabled yes) (sheetname "/Ch3/") (link "link-1")))
  (zone (name "AreaD") (uuid "44444444-4444-4444-8444-444444444444")
    (placement (enabled yes) (component_class "Sh*") (link "link-2")))
)"#;
        let b3 = sexpr::parse(wild_conflict).unwrap();
        assert!(plan_update_linked_layouts(&b3, &sel_a).is_err());

        // Same-set sibling D in link-1 sharing class Shared with B and C also blocks B, C, and D.
        let same_set_conflict = wild_conflict
            .replace("component_class \"Sh*\"", "component_class \"Shared\"")
            .replace("(link \"link-2\")", "(link \"link-1\")");
        let b4 = sexpr::parse(&same_set_conflict).unwrap();
        assert!(plan_update_linked_layouts(&b4, &sel_a).is_err());

        // Nested ancestor group + group-walk selection: selecting group G or footprint f1 inside G
        // resolves linked AreaA; wildcard ancestor group `Outer*` detects shared f2 in Inner.
        let grouped = r#"(kicad_pcb
  (version 20261031)
  (footprint "R:R_0603" (uuid "f1") (sheetname "/Ch1/"))
  (footprint "R:R_0603" (uuid "f2") (sheetname "/Ch2/"))
  (footprint "R:R_0603" (uuid "f3") (sheetname "/Ch3/"))
  (group "GrpA" (uuid "g-a") (members "11111111-1111-4111-8111-111111111111" "f1"))
  (group "Inner" (uuid "g-inner") (members "f2"))
  (group "OuterWrap" (uuid "g-outer") (members "g-inner"))
  (zone (name "AreaA") (uuid "11111111-1111-4111-8111-111111111111")
    (placement (enabled yes) (sheetname "/Ch1/") (link "link-1")))
  (zone (name "AreaB") (uuid "22222222-2222-4222-8222-222222222222")
    (placement (enabled yes) (sheetname "/Ch2/") (link "link-1")))
  (zone (name "AreaC") (uuid "33333333-3333-4333-8333-333333333333")
    (placement (enabled yes) (sheetname "/Ch3/") (link "link-1")))
  (zone (name "AreaD") (uuid "44444444-4444-4444-8444-444444444444")
    (placement (enabled yes) (group "Outer*") (link "link-2")))
)"#;
        let b5 = sexpr::parse(grouped).unwrap();
        for sel in [HashSet::from(["g-a".to_owned()]), HashSet::from(["f1".to_owned()])] {
            let (plan, skipped) = plan_update_linked_layouts(&b5, &sel).unwrap();
            assert_eq!(plan.source, "11111111-1111-4111-8111-111111111111");
            assert_eq!(
                plan.targets,
                vec![("33333333-3333-4333-8333-333333333333".into(), ChannelKind::RuleArea as u64)]
            );
            assert_eq!(skipped, vec!["AreaB".to_owned()]);
        }

        // Wildcard literal '*' in text and per-component wildcard / root sheet matching.
        assert!(wild_match("Sh*", "Sh*red"));
        let sheet_wild = r#"(kicad_pcb
  (version 20261031)
  (footprint "R:R_0603" (uuid "f1") (sheetname "/Ch1/"))
  (footprint "R:R_0603" (uuid "f2") (sheetname "/Ch2/Sub/"))
  (footprint "R:R_0603" (uuid "f3") (sheetname "/Ch3/"))
  (zone (name "AreaA") (uuid "11111111-1111-4111-8111-111111111111")
    (placement (enabled yes) (sheetname "/Ch1/") (link "link-1")))
  (zone (name "AreaB") (uuid "22222222-2222-4222-8222-222222222222")
    (placement (enabled yes) (sheetname "/Ch2/") (link "link-1")))
  (zone (name "AreaC") (uuid "33333333-3333-4333-8333-333333333333")
    (placement (enabled yes) (sheetname "/Ch3/") (link "link-1")))
  (zone (name "AreaD") (uuid "44444444-4444-4444-8444-444444444444")
    (placement (enabled yes) (sheetname "/Ch?/Sub/") (link "link-2")))
)"#;
        let b6 = sexpr::parse(sheet_wild).unwrap();
        let (plan6, skipped6) = plan_update_linked_layouts(&b6, &sel_a).unwrap();
        assert_eq!(
            plan6.targets,
            vec![("33333333-3333-4333-8333-333333333333".into(), ChannelKind::RuleArea as u64)]
        );
        assert_eq!(skipped6, vec!["AreaB".to_owned()]);

        let b7 = sexpr::parse(&sheet_wild.replace("/Ch?/Sub/", "/Ch*/Sub/")).unwrap();
        let (plan7, skipped7) = plan_update_linked_layouts(&b7, &sel_a).unwrap();
        assert_eq!(
            plan7.targets,
            vec![("33333333-3333-4333-8333-333333333333".into(), ChannelKind::RuleArea as u64)]
        );
        assert_eq!(skipped7, vec!["AreaB".to_owned()]);

        // Root sheet "/" matches all footprints including source AreaA -> must refuse.
        let b8 = sexpr::parse(&sheet_wild.replace("/Ch?/Sub/", "/")).unwrap();
        assert!(plan_update_linked_layouts(&b8, &sel_a).is_err());

        // Duplicate-named linked targets both named "B" send distinct UUIDs.
        let dup_linked = r#"(kicad_pcb
  (version 20261031)
  (zone (name "A") (uuid "11111111-1111-4111-8111-111111111111")
    (placement (enabled yes) (sheetname "/Ch1/") (link "link-1")))
  (zone (name "B") (uuid "22222222-1111-4222-8222-222222222221")
    (placement (enabled yes) (sheetname "/Ch2/") (link "link-1")))
  (zone (name "B") (uuid "22222222-2222-4222-8222-222222222222")
    (placement (enabled yes) (sheetname "/Ch3/") (link "link-1")))
)"#;
        let b9 = sexpr::parse(dup_linked).unwrap();
        let (plan9, _) = plan_update_linked_layouts(&b9, &sel_a).unwrap();
        assert_eq!(
            plan9.targets,
            vec![
                ("22222222-1111-4222-8222-222222222221".into(), ChannelKind::RuleArea as u64),
                ("22222222-2222-4222-8222-222222222222".into(), ChannelKind::RuleArea as u64),
            ]
        );
        // Same 8-char UUID prefix ("22222222") on both "B" rule areas -> full UUID labels.
        let ch9 = discover_channels(&b9);
        assert!(ch9.iter().any(|c| c.label == "Rule Area: B (22222222-1111-4222-8222-222222222221)"));
        assert!(ch9.iter().any(|c| c.label == "Rule Area: B (22222222-2222-4222-8222-222222222222)"));
        assert_eq!(
            parse_target_list("Rule Area: B (22222222-1111-4222-8222-222222222221)", &ch9).unwrap(),
            vec![("22222222-1111-4222-8222-222222222221".into(), ChannelKind::RuleArea as u64)]
        );
    }

    #[test]
    fn link_areas_version_gate_and_explicit_false_wire_bytes() {
        assert!(check_link_areas_version(true, 20260206).is_err());
        assert!(check_link_areas_version(true, 20261017).is_err());
        assert!(check_link_areas_version(true, 20261018).is_ok());
        assert!(check_link_areas_version(false, 20260206).is_ok());

        let spec = ReplicateRequestSpec {
            source: "/Ch1/".into(),
            source_kind: ChannelKind::Sheet as u64,
            targets: vec![],
            copy_placement: true,
            copy_tracks: false,
            copy_zones: false,
            copy_drawings: false,
            connected_routing_only: false,
            include_locked: false,
            group_items: false,
            link_areas: false,
            create_rule_areas: false,
            anchor_id: None,
            dry_run: false,
        };
        let bytes = encode_replicate_layout(Path::new("/board/test.kicad_pcb"), &spec);
        // Verify explicit false bytes for fields 6 (0x30 0x00), 7 (0x38 0x00), 8 (0x40 0x00), 10 (0x50 0x00).
        for pair in [[0x28u8, 0x01], [0x30, 0x00], [0x38, 0x00], [0x40, 0x00], [0x50, 0x00]] {
            assert!(
                bytes.windows(2).any(|w| w == pair),
                "expected wire pair {:02x} {:02x} in encoded request",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn target_parsing_disambiguation_removal_status_and_overlap_warning() {
        let src = r#"(kicad_pcb
  (version 20261031)
  (zone (name "B") (uuid "11111111-1111-4111-8111-111111111111")
    (placement (enabled yes) (sheetname "/Ch1/"))
    (polygon (pts (xy 0 0) (xy 20 0) (xy 20 20) (xy 0 20))))
  (zone (name "B") (uuid "22222222-2222-4222-8222-222222222222")
    (placement (enabled yes) (sheetname "/Ch2/"))
    (polygon (pts (xy 10 0) (xy 30 0) (xy 30 20) (xy 10 20))))
  (group "B" (uuid "33333333-3333-4333-8333-333333333333") (members))
)"#;
        let board = sexpr::parse(src).unwrap();
        let channels = discover_channels(&board);
        // Two duplicate-named rule areas + one group with the same name -> 3 distinct entries.
        assert_eq!(channels.len(), 3);
        assert_eq!(channels[0].label, "Rule Area: B (11111111)");
        assert_eq!(channels[1].label, "Rule Area: B (22222222)");
        assert_eq!(channels[2].label, "Group: B");
        assert_eq!(channels[0].rpc_target(), "11111111-1111-4111-8111-111111111111");

        // Blank means all matching; malformed nonblank ", ," is refused.
        assert_eq!(parse_target_list("   ", &channels).unwrap(), vec![]);
        assert!(parse_target_list(" , , ", &channels).is_err());
        // Ambiguous bare "B" AND prefixed "Rule Area: B" (without short UUID) are both refused;
        // full labels resolve unambiguously to UUID / group.
        assert!(parse_target_list("B", &channels).is_err());
        assert!(parse_target_list("Rule Area: B", &channels).is_err());
        assert_eq!(
            parse_target_list("Rule Area: B (22222222), Group: B", &channels).unwrap(),
            vec![
                ("22222222-2222-4222-8222-222222222222".into(), ChannelKind::RuleArea as u64),
                ("B".into(), ChannelKind::Group as u64),
            ]
        );

        // Overlapping source/target rule area warning:
        // blank (all), explicit Rule Area, AUTO by origin ("/Ch2/") or leaf ("Ch2") warn;
        // explicit Group: B must NOT warn about unrelated Rule Area B.
        assert_eq!(overlapping_rule_area_targets(0, &[], &channels), vec!["B".to_owned()]);
        let ch2_leaf = parse_target_list("Ch2", &channels).unwrap();
        let ch2_full = parse_target_list("/Ch2/", &channels).unwrap();
        let grp_b = parse_target_list("Group: B", &channels).unwrap();
        assert_eq!(overlapping_rule_area_targets(0, &ch2_leaf, &channels), vec!["B".to_owned()]);
        assert_eq!(overlapping_rule_area_targets(0, &ch2_full, &channels), vec!["B".to_owned()]);
        assert!(overlapping_rule_area_targets(0, &grp_b, &channels).is_empty());

        // Removal-only status + UUID-to-name remapping (never showing raw UUIDs).
        let mut summary = ReplicateSummary {
            source: "11111111-1111-4111-8111-111111111111".into(),
            all_succeeded: true,
            succeeded_count: 1,
            failed_count: 0,
            results: vec![TargetSummary {
                target: "22222222-2222-4222-8222-222222222222".into(),
                ok: true,
                items_removed: 18,
                ..Default::default()
            }],
        };
        let names = HashMap::from([
            ("11111111-1111-4111-8111-111111111111".into(), "CH4".into()),
            ("22222222-2222-4222-8222-222222222222".into(), "CH2".into()),
        ]);
        summary.remap_display_names(&names);
        let status = summary.format_status().unwrap();
        assert!(status.contains("Replicated 'CH4'"), "expected CH4, got: {status}");
        assert!(status.contains("18 items removed"), "unexpected status: {status}");
        assert!(!status.contains("11111111"));
        assert!(!status.contains("no changes needed"));

        // Sheet-to-sheet and interleaved-sheet overlap detection (even with no placement rule areas).
        let interleaved = r#"(kicad_pcb
  (version 20261031)
  (footprint "R:R_0603" (uuid "f1") (at 0 0) (sheetname "/Ch1/"))
  (footprint "R:R_0603" (uuid "f2") (at 20 20) (sheetname "/Ch1/"))
  (footprint "R:R_0603" (uuid "f3") (at 10 10) (sheetname "/Ch2/"))
  (footprint "R:R_0603" (uuid "f4") (at 30 30) (sheetname "/Ch2/"))
)"#;
        let ch_int = discover_channels(&sexpr::parse(interleaved).unwrap());
        assert_eq!(overlapping_rule_area_targets(0, &[], &ch_int), vec!["/Ch2/".to_owned()]);
        let sh2 = parse_target_list("Sheet: /Ch2/", &ch_int).unwrap();
        assert_eq!(overlapping_rule_area_targets(0, &sh2, &ch_int), vec!["/Ch2/".to_owned()]);
        let bare_ch2 = parse_target_list("Ch2", &ch_int).unwrap();
        assert_eq!(overlapping_rule_area_targets(0, &bare_ch2, &ch_int), vec!["/Ch2/".to_owned()]);
    }

    #[test]
    #[ignore = "requires the real Blood library"]
    fn replicates_two_channel_board_via_live_engine_rpc_with_single_undo() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("two_ch.kicad_pcb");
        std::fs::write(&path, TWO_CHANNEL_BOARD).unwrap();

        let mut doc = crate::engine::Document::open(&path).unwrap();
        let before = doc.text().unwrap();
        let spec = ReplicateRequestSpec {
            source: "/Ch1/".into(),
            source_kind: ChannelKind::Sheet as u64,
            targets: vec![],
            copy_placement: true,
            copy_tracks: true,
            copy_zones: true,
            copy_drawings: true,
            connected_routing_only: false,
            include_locked: false,
            group_items: false,
            link_areas: false,
            create_rule_areas: false,
            anchor_id: None,
            dry_run: false,
        };
        let body = encode_replicate_layout(&path, &spec);
        let reply = agents::person_call(REPLICATE_RPC, &body).unwrap();
        let summary = decode_replicate_layout_response(&reply);
        assert!(summary.all_succeeded, "expected all_succeeded: {summary:?}");
        assert_eq!(summary.succeeded_count, 1);
        assert_eq!(summary.failed_count, 0);
        assert!(summary.format_status().unwrap().contains("Replicated '/Ch1/' to 1 channel"));

        let after = doc.text().unwrap();
        assert_ne!(after, before);
        // R4 moved from (50, 45) to (20, 30) and a new track was created on /Ch2/SIG (net 2).
        let parsed = sexpr::parse(&after).unwrap();
        let seg_count = parsed.all("segment").count();
        assert_eq!(seg_count, 2, "expected replicated track on Ch2");
        let fp_pos = |refdes: &str| {
            let fp = parsed
                .all("footprint")
                .find(|f| f.all("property").any(|p| p.arg(0) == "Reference" && p.arg(1) == refdes))
                .unwrap();
            let at = fp.get("at").unwrap();
            (at.num(0).unwrap(), at.num(1).unwrap())
        };
        let (x3, y3) = fp_pos("R3");
        let (x4, y4) = fp_pos("R4");
        // Ch1 has R2 - R1 = (+10, 0); Ch2 must match that exact relative placement regardless of anchor.
        assert!(((x4 - x3) - 10.0).abs() < 1e-4, "expected dx=10, got {}", x4 - x3);
        assert!((y4 - y3).abs() < 1e-4, "expected dy=0, got {}", y4 - y3);

        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);
        doc.redo().unwrap();
        assert_eq!(doc.text().unwrap(), after);
    }
}
