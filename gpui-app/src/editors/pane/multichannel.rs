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
pub(super) const GROUP_PLACEMENT_SINCE: i64 = 20250401;
const NIL_UUID: &str = "00000000-0000-0000-0000-000000000000";

fn is_valid_link_id(s: &str) -> bool {
    !s.is_empty() && s != NIL_UUID
}

pub(super) fn check_link_areas_version(link_areas: bool, board_version: i64) -> Result<(), String> {
    if link_areas && board_version < LINKED_PLACEMENT_SINCE {
        return Err(
            "Linked placement rule areas require board format 20261018 or newer. Turn off Link rule areas or use Upgrade File Format first."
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
    pub matched_count: u64,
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
        self.format_status_with(true)
    }

    pub(super) fn format_status_with(&self, copy_placement: bool) -> Result<String, String> {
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

        let matched: u64 = self.results.iter().filter(|r| r.ok).map(|r| r.matched_count).sum();
        let moved: u64 = self.results.iter().filter(|r| r.ok).map(|r| r.footprints_moved).sum();
        let tracks: u64 = self.results.iter().filter(|r| r.ok).map(|r| r.tracks_created).sum();
        let zones: u64 = self.results.iter().filter(|r| r.ok).map(|r| r.zones_created).sum();
        let drawings: u64 = self.results.iter().filter(|r| r.ok).map(|r| r.drawings_created).sum();
        let removed: u64 = self.results.iter().filter(|r| r.ok).map(|r| r.items_removed).sum();

        let mut parts = Vec::new();
        if copy_placement && matched > 0 && moved < matched {
            parts.push(format!(
                "placed {moved} of {matched} matched footprint{}",
                if matched == 1 { "" } else { "s" }
            ));
        } else if moved > 0 {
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

    /// Ancestor group UUIDs of `uuid` (including unnamed groups), walking up `parent_of`.
    fn ancestor_uuids(&self, uuid: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut cur = self.parent_of.get(uuid).map(String::as_str);
        while let Some(gid) = cur {
            if !seen.insert(gid) {
                break;
            }
            out.push(gid);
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
        if !is_valid_link_id(&link_id) || name.is_empty() {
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
    let mut short_prefix_counts: HashMap<(&str, String), usize> = HashMap::new();
    for a in &linked {
        if name_counts.get(a.name.as_str()).copied().unwrap_or(0) > 1 && !a.uuid.is_empty() {
            let short: String = a.uuid.chars().take(8).collect();
            *short_prefix_counts
                .entry((a.name.as_str(), short))
                .or_insert(0) += 1;
        }
    }
    let area_rpc_id = |a: &LinkedArea| -> String {
        if !a.uuid.is_empty() { a.uuid.clone() } else { a.name.clone() }
    };
    let area_display = |a: &LinkedArea| -> String {
        if name_counts.get(a.name.as_str()).copied().unwrap_or(0) > 1 && !a.uuid.is_empty() {
            let short: String = a.uuid.chars().take(8).collect();
            let tag = if short_prefix_counts
                .get(&(a.name.as_str(), short.clone()))
                .copied()
                .unwrap_or(0)
                > 1
            {
                a.uuid.as_str()
            } else {
                short.as_str()
            };
            format!("{} ({tag})", a.name)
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

#[derive(Clone, Debug)]
pub(super) struct UnlinkPlan {
    pub zones: Vec<Sexpr>,
    pub detached_count: usize,
    pub lone_cleared_count: usize,
}

impl UnlinkPlan {
    pub(super) fn format_status(&self) -> String {
        let total = self.zones.len();
        if self.lone_cleared_count > 0 {
            format!(
                "Unlinked {total} placement rule area{} ({} lone remaining link{} cleared).",
                if total == 1 { "" } else { "s" },
                self.lone_cleared_count,
                if self.lone_cleared_count == 1 { "" } else { "s" }
            )
        } else {
            format!(
                "Unlinked {total} placement rule area{}.",
                if total == 1 { "" } else { "s" }
            )
        }
    }
}

/// Plan `pcbnew.Multichannel.unlinkLayout` (`multichannel_tool.cpp:2883-2911`):
/// strips `(link ...)` from every selected linked rule area (including via enclosing
/// groups or member footprints, independent of `(placement (enabled yes|no))` per
/// `multichannel_tool.cpp:354-366, 2830`), and clears any lone remaining link in an
/// affected link set (`dropLoneLinks`).
pub(super) fn plan_unlink_layouts(
    board: &Sexpr,
    selected_uuids: &HashSet<String>,
) -> Result<UnlinkPlan, String> {
    let groups = GroupHierarchy::from_board(board);
    let mut linked: Vec<(String, String)> = Vec::new();
    for z in board.all("zone") {
        let Some(uuid) = z.get("uuid").map(|u| u.arg(0)).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(link_id) = z
            .get("placement")
            .and_then(|p| p.get("link"))
            .map(|l| l.arg(0))
            .filter(|s| is_valid_link_id(s))
        else {
            continue;
        };
        linked.push((uuid, link_id));
    }
    let linked_uuid_set: HashSet<&str> = linked.iter().map(|(u, _)| u.as_str()).collect();

    let mut detached: HashSet<String> = HashSet::new();
    for sel in selected_uuids {
        for area_uuid in groups.linked_areas_for(sel, &linked_uuid_set) {
            detached.insert(area_uuid);
        }
    }
    if detached.is_empty() {
        return Err("Select a linked Rule Area, or a part of one, to unlink.".into());
    }

    let old_sets: HashSet<&str> = linked
        .iter()
        .filter(|(u, _)| detached.contains(u))
        .map(|(_, lid)| lid.as_str())
        .collect();

    let mut to_strip = detached.clone();
    let mut lone_cleared_count = 0usize;
    for link_id in old_sets {
        let remaining: Vec<&str> = linked
            .iter()
            .filter(|(u, lid)| lid == link_id && !detached.contains(u))
            .map(|(u, _)| u.as_str())
            .collect();
        if let [lone] = remaining.as_slice()
            && to_strip.insert((*lone).to_owned())
        {
            lone_cleared_count += 1;
        }
    }

    let mut zones = Vec::new();
    for z in board.all("zone") {
        let Some(u) = z.get("uuid").map(|n| n.arg(0)) else { continue };
        if !to_strip.contains(&u) {
            continue;
        }
        let mut updated = z.clone();
        if let Some(p) = updated.get_mut("placement") {
            p.items_mut().retain(|c| c.key() != "link");
        }
        zones.push(updated);
    }

    Ok(UnlinkPlan {
        zones,
        detached_count: detached.len(),
        lone_cleared_count,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GenerateRuleAreasKind {
    All,
    Sheets,
    Groups,
    Classes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct GeneratedAreaGroup {
    pub zone_index: usize,
    pub kind: ChannelKind,
    pub footprint_uuids: Vec<String>,
}

#[derive(Clone, Debug)]
pub(super) struct GenerateRuleAreasPlan {
    pub clip: String,
    pub replace_uuids: Vec<String>,
    pub generated_names: Vec<String>,
    pub generated_groups: Vec<GeneratedAreaGroup>,
    pub skipped_existing: usize,
}

/// Discover candidate channels (Sheet / Group / Class) that contain at least one placed footprint,
/// filtered by board format (`Group` requires `>= 20250401`), for the per-channel tick list.
pub(super) fn discover_generate_rule_area_candidates(
    board: &Sexpr,
    board_version: i64,
) -> Vec<ChannelInfo> {
    let groups = GroupHierarchy::from_board(board);
    let mut fp_sheets = Vec::new();
    let mut fp_classes = HashSet::new();
    let mut fp_groups = HashSet::new();
    for fp in board.all("footprint") {
        let Some(uuid) = fp.get("uuid").map(|n| n.arg(0)).filter(|s| !s.is_empty()) else {
            continue;
        };
        if let Some(s) = footprint_sheet(fp) {
            fp_sheets.push(s);
        }
        for cc in fp.get("component_classes").into_iter().flat_map(|c| c.all("class")) {
            let name = cc.arg(0);
            if !name.is_empty() {
                fp_classes.insert(name);
            }
        }
        for g in groups.ancestor_names(&uuid) {
            fp_groups.insert(g.to_owned());
        }
    }
    discover_channels(board)
        .into_iter()
        .filter(|c| match c.kind {
            ChannelKind::Sheet => fp_sheets.iter().any(|s| sheet_under(s, &c.name)),
            ChannelKind::Class => fp_classes.contains(&c.name),
            ChannelKind::Group => {
                board_version >= GROUP_PLACEMENT_SINCE && fp_groups.contains(&c.name)
            }
            ChannelKind::RuleArea | ChannelKind::Auto => false,
        })
        .collect()
}

/// Plan `MULTICHANNEL_TOOL::pruneExistingGroups` (`multichannel_tool.cpp:4330-4368`):
/// removes `fp_uuids` from any existing board group, returning `(ungroup_uuids, rewrite_groups)`
/// where touched groups left with `< 2` members are dissolved (ungrouped without deleting remaining
/// items) and touched groups left with `>= 2` members are rewritten with the remaining members.
pub(super) fn plan_prune_existing_groups(
    board: &Sexpr,
    fp_uuids: &HashSet<String>,
    deleted_uuids: &HashSet<String>,
) -> (Vec<String>, Vec<Sexpr>) {
    let lower: HashSet<String> = fp_uuids
        .iter()
        .chain(deleted_uuids.iter())
        .map(|u| u.to_ascii_lowercase())
        .collect();
    let mut ungroup_uuids = Vec::new();
    let mut rewrite_groups = Vec::new();
    for g in board.all("group") {
        let Some(gu) = g.get("uuid").map(|n| n.arg(0)).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(m) = g.get("members") else { continue };
        let members: Vec<String> = (1..m.items().len())
            .map(|i| m.arg(i - 1))
            .filter(|s| !s.is_empty())
            .collect();
        let kept: Vec<String> = members
            .iter()
            .filter(|u| !lower.contains(&u.to_ascii_lowercase()))
            .cloned()
            .collect();
        if kept.len() == members.len() {
            continue;
        }
        if kept.len() < 2 {
            ungroup_uuids.push(gu);
        } else {
            let mut updated = g.clone();
            updated.set(sexpr::list("members", kept.iter().map(|u| sexpr::quote(u))));
            rewrite_groups.push(updated);
        }
    }
    (ungroup_uuids, rewrite_groups)
}

impl GenerateRuleAreasPlan {
    pub(super) fn format_status(&self) -> String {
        let n = self.generated_names.len();
        let mut msg = format!(
            "Generated {n} placement rule area{}",
            if n == 1 { "" } else { "s" }
        );
        if !self.replace_uuids.is_empty() {
            msg.push_str(&format!(" (replaced {})", self.replace_uuids.len()));
        }
        if self.skipped_existing > 0 {
            msg.push_str(&format!(", skipped {} existing", self.skipped_existing));
        }
        msg.push('.');
        msg
    }
}

fn board_copper_layers(board: &Sexpr) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(layers) = board.get("layers") {
        for entry in layers.items().iter().skip(1) {
            let name = entry.arg(0);
            if name.ends_with(".Cu") && !out.contains(&name) {
                out.push(name);
            }
        }
    }
    if out.is_empty() {
        out.push("F.Cu".into());
        out.push("B.Cu".into());
    }
    out
}

fn is_groupable_board_item(item: &Sexpr) -> bool {
    match item.key() {
        "segment" | "arc" | "via" | "gr_line" | "gr_rect" | "gr_poly" | "gr_circle" | "gr_arc"
        | "gr_curve" | "gr_text" | "gr_text_box" | "gr_bbox" | "dimension" | "table" | "image" => {
            true
        }
        "zone" => !is_placement_rule_area(item),
        _ => false,
    }
}

fn track_or_drawing_bbox(item: &Sexpr) -> Option<[f64; 4]> {
    match item.key() {
        "segment" | "gr_line" => {
            let [x0, y0] = item.xy("start")?;
            let [x1, y1] = item.xy("end")?;
            let r = item
                .get("width")
                .or_else(|| item.at(&["stroke", "width"]))
                .and_then(|w| w.num(0))
                .unwrap_or(0.2)
                * 0.5;
            Some([x0.min(x1) - r, y0.min(y1) - r, x0.max(x1) + r, y0.max(y1) + r])
        }
        "gr_rect" | "gr_text_box" => {
            if let (Some([x0, y0]), Some([x1, y1])) = (item.xy("start"), item.xy("end")) {
                Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
            } else {
                let pts = item.get("pts")?;
                let mut acc = None;
                for pt in pts.all("xy") {
                    if let (Some(x), Some(y)) = (pt.num(0), pt.num(1)) {
                        extend_bbox(&mut acc, [x, y, x, y]);
                    }
                }
                acc
            }
        }
        "gr_circle" => {
            let [cx, cy] = item.xy("center")?;
            let [ex, ey] = item.xy("end")?;
            let r = (ex - cx).hypot(ey - cy);
            Some([cx - r, cy - r, cx + r, cy + r])
        }
        "arc" | "gr_arc" => {
            let [sx, sy] = item.xy("start")?;
            let [mx, my] = item.xy("mid")?;
            let [ex, ey] = item.xy("end")?;
            let w = item
                .get("width")
                .or_else(|| item.at(&["stroke", "width"]))
                .and_then(|n| n.num(0))
                .unwrap_or(0.2);
            // KiCad `PCB_TRACK::GetBoundingBox` inflates routed `arc` by half-width twice
            // (`SHAPE_ARC::BBox` + `PCB_TRACK`), whereas `gr_arc` inflates once (`w * 0.5`).
            let pad = if item.key() == "arc" { w } else { w * 0.5 };
            let mut min_x = sx.min(ex);
            let mut max_x = sx.max(ex);
            let mut min_y = sy.min(ey);
            let mut max_y = sy.max(ey);
            let d = 2.0 * (sx * (my - ey) + mx * (ey - sy) + ex * (sy - my));
            if d.abs() > 1e-12 {
                let s2 = sx * sx + sy * sy;
                let m2 = mx * mx + my * my;
                let e2 = ex * ex + ey * ey;
                let cx = (s2 * (my - ey) + m2 * (ey - sy) + e2 * (sy - my)) / d;
                let cy = (s2 * (ex - mx) + m2 * (sx - ex) + e2 * (mx - sx)) / d;
                let r = (sx - cx).hypot(sy - cy);
                let norm = |a: f64| a.rem_euclid(std::f64::consts::TAU);
                let a0 = norm((sy - cy).atan2(sx - cx));
                let am = norm((my - cy).atan2(mx - cx));
                let a1 = norm((ey - cy).atan2(ex - cx));
                let ccw = norm(am - a0) < norm(a1 - a0);
                let sweep = if ccw { norm(a1 - a0) } else { norm(a0 - a1) };
                for k in 0..4 {
                    let ang = k as f64 * std::f64::consts::FRAC_PI_2;
                    let delta = if ccw { norm(ang - a0) } else { norm(a0 - ang) };
                    if delta <= sweep + 1e-9 {
                        let px = cx + r * ang.cos();
                        let py = cy + r * ang.sin();
                        min_x = min_x.min(px);
                        max_x = max_x.max(px);
                        min_y = min_y.min(py);
                        max_y = max_y.max(py);
                    }
                }
            } else {
                min_x = min_x.min(mx);
                max_x = max_x.max(mx);
                min_y = min_y.min(my);
                max_y = max_y.max(my);
            }
            Some([min_x - pad, min_y - pad, max_x + pad, max_y + pad])
        }
        "gr_poly" | "gr_curve" => {
            let pts = item.get("pts")?;
            let mut acc = None;
            for pt in pts.all("xy") {
                if let (Some(x), Some(y)) = (pt.num(0), pt.num(1)) {
                    extend_bbox(&mut acc, [x, y, x, y]);
                }
            }
            acc
        }
        "gr_text" | "image" => {
            let [x, y] = item.xy("at")?;
            Some([x, y, x, y])
        }
        "zone" => zone_polygon_bbox(item),
        "via" => {
            let [x, y] = item.xy("at")?;
            let r = item.get("size").and_then(|s| s.num(0)).unwrap_or(0.6) * 0.5;
            Some([x - r, y - r, x + r, y + r])
        }
        _ => None,
    }
}

fn turn_nm(o: [i64; 2], a: [i64; 2], b: [i64; 2]) -> i128 {
    i128::from(a[0] - o[0]) * i128::from(b[1] - o[1])
        - i128::from(a[1] - o[1]) * i128::from(b[0] - o[0])
}

fn on_line_nm(p: [i64; 2], a: [i64; 2], b: [i64; 2]) -> bool {
    turn_nm(a, b, p) == 0
        && p[0] >= a[0].min(b[0])
        && p[0] <= a[0].max(b[0])
        && p[1] >= a[1].min(b[1])
        && p[1] <= a[1].max(b[1])
}

/// Build the rectified convex-hull outline of inflated item boxes, matching KiCad 17.4
/// `buildRAOutline` (`multichannel_tool.cpp:917-957`) and `pkg/pcbnew/src/replicate.blood:715-785`.
pub(super) fn build_ra_outline(boxes: &[[f64; 4]], margin_mm: f64) -> Vec<[f64; 2]> {
    let to_nm = |v: f64| (v * 1_000_000.0).round() as i64;
    let m = to_nm(margin_mm);
    let mut pts: Vec<[i64; 2]> = Vec::with_capacity(boxes.len() * 4);
    for &[x0, y0, x1, y1] in boxes {
        if x1 < x0 || y1 < y0 {
            continue;
        }
        let (lx, ty, rx, by) = (to_nm(x0) - m, to_nm(y0) - m, to_nm(x1) + m, to_nm(y1) + m);
        pts.extend([[lx, ty], [rx, ty], [rx, by], [lx, by]]);
    }
    if pts.len() < 2 {
        return Vec::new();
    }
    pts.sort_unstable_by(|a, b| a[0].cmp(&b[0]).then(a[1].cmp(&b[1])));
    pts.dedup();
    if pts.len() < 2 {
        return Vec::new();
    }
    let mut hull: Vec<[i64; 2]> = Vec::with_capacity(pts.len() + 1);
    for &p in &pts {
        while hull.len() >= 2 && turn_nm(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0 {
            hull.pop();
        }
        hull.push(p);
    }
    let floor = hull.len() + 1;
    for &p in pts.iter().rev().skip(1) {
        while hull.len() >= floor && turn_nm(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0 {
            hull.pop();
        }
        hull.push(p);
    }
    if hull.len() > 1 && hull.first() == hull.last() {
        hull.pop();
    }
    if hull.len() < 3 {
        return Vec::new();
    }

    // Rectify every slanted edge (a -> b) via (a.x, b.y), matching KiCad 17.4 & replicate.blood:739.
    let mut q: Vec<[i64; 2]> = Vec::with_capacity(hull.len() * 2);
    for i in 0..hull.len() {
        let a = hull[i];
        let b = hull[(i + 1) % hull.len()];
        for p in [a, [a[0], b[1]]] {
            if q.last().copied() != Some(p) {
                q.push(p);
            }
        }
    }
    while q.len() > 1 && q.first() == q.last() {
        q.pop();
    }
    let n = q.len();
    if n < 3 {
        return q.into_iter().map(|p| [p[0] as f64 / 1e6, p[1] as f64 / 1e6]).collect();
    }

    let mut out: Vec<[i64; 2]> = Vec::with_capacity(n);
    let mut i = 0usize;
    while i < n {
        out.push(q[i]);
        let mut end = (i + 2) % n;
        let mut straight = true;
        while straight && end != i {
            let mut k = (i + 1) % n;
            while k != end {
                if !on_line_nm(q[k], q[i], q[end]) {
                    straight = false;
                    break;
                }
                k = (k + 1) % n;
            }
            if straight {
                end = (end + 1) % n;
            }
        }
        if end == (i + 2) % n {
            i += 1;
        } else {
            let to = (end + n - 1) % n;
            if to <= i {
                break;
            }
            i = to;
        }
    }
    loop {
        let m = out.len();
        if m < 3 {
            break;
        }
        if on_line_nm(out[0], out[m - 1], out[1]) {
            out.remove(0);
        } else if on_line_nm(out[m - 1], out[m - 2], out[0]) {
            out.pop();
        } else {
            break;
        }
    }
    out.into_iter()
        .map(|p| [p[0] as f64 / 1_000_000.0, p[1] as f64 / 1_000_000.0])
        .collect()
}

fn item_net_key(item: &Sexpr) -> Option<String> {
    let net = item.get("net")?;
    // Legacy `(net 0)` / `(net 0 "")` is unconnected, whereas quoted `(net "0")` on named-net
    // boards (`>= 20251028`, `pcb_io_kicad_sexpr_parser.cpp:305-350`) is a real net named `"0"`.
    if matches!(net.items().get(1), Some(Sexpr::Atom(raw)) if raw == "0") {
        return None;
    }
    let a = net.arg(0);
    if a.is_empty() {
        return None;
    }
    Some(a)
}

/// Plan `pcbnew.Multichannel.generatePlacementRuleAreas` (`multichannel_tool.cpp:4370-4530`):
/// computes tight rectangular placement rule areas around candidate Sheet / Group / Class
/// channels (including footprints and channel-local tracks/vias on exclusive nets, expanded
/// by `margin_mm`), skipping or replacing existing matching placement rule areas.
pub(super) fn plan_generate_placement_rule_areas(
    board: &Sexpr,
    board_version: i64,
    kind_filter: GenerateRuleAreasKind,
    margin_mm: f64,
    replace_existing: bool,
    item_bounds: &HashMap<String, [f64; 4]>,
) -> Result<GenerateRuleAreasPlan, String> {
    plan_generate_placement_rule_areas_with_selection(
        board,
        board_version,
        kind_filter,
        None,
        margin_mm,
        replace_existing,
        item_bounds,
    )
}

pub(super) fn plan_generate_placement_rule_areas_for_selection(
    board: &Sexpr,
    board_version: i64,
    selected: &[(ChannelKind, String)],
    margin_mm: f64,
    replace_existing: bool,
    item_bounds: &HashMap<String, [f64; 4]>,
) -> Result<GenerateRuleAreasPlan, String> {
    if selected.is_empty() {
        return Err("Tick at least one channel to generate placement rule areas.".into());
    }
    plan_generate_placement_rule_areas_with_selection(
        board,
        board_version,
        GenerateRuleAreasKind::All,
        Some(selected),
        margin_mm,
        replace_existing,
        item_bounds,
    )
}

fn plan_generate_placement_rule_areas_with_selection(
    board: &Sexpr,
    board_version: i64,
    kind_filter: GenerateRuleAreasKind,
    selected: Option<&[(ChannelKind, String)]>,
    margin_mm: f64,
    replace_existing: bool,
    item_bounds: &HashMap<String, [f64; 4]>,
) -> Result<GenerateRuleAreasPlan, String> {
    if !margin_mm.is_finite() || !(0.0..=100.0).contains(&margin_mm) {
        return Err("Margin must be between 0 and 100 mm.".into());
    }
    let wants_groups = selected.map_or(kind_filter == GenerateRuleAreasKind::Groups, |sel| {
        sel.iter().any(|(k, _)| *k == ChannelKind::Group)
    });
    if wants_groups && board_version < GROUP_PLACEMENT_SINCE {
        return Err(
            "Group placement rule areas require board format 20250401 or newer.".into(),
        );
    }

    let groups = GroupHierarchy::from_board(board);
    let selected_set: Option<HashSet<(ChannelKind, &str)>> = selected.map(|sel| {
        sel.iter()
            .map(|(k, n)| (*k, n.as_str()))
            .collect()
    });
    let channels: Vec<ChannelInfo> = discover_channels(board)
        .into_iter()
        .filter(|c| {
            if let Some(sel) = &selected_set {
                sel.contains(&(c.kind, c.name.as_str()))
            } else {
                match (kind_filter, c.kind) {
                    (GenerateRuleAreasKind::All, ChannelKind::Sheet | ChannelKind::Class) => true,
                    (GenerateRuleAreasKind::All, ChannelKind::Group) => {
                        board_version >= GROUP_PLACEMENT_SINCE
                    }
                    (GenerateRuleAreasKind::Sheets, ChannelKind::Sheet) => true,
                    (GenerateRuleAreasKind::Groups, ChannelKind::Group) => true,
                    (GenerateRuleAreasKind::Classes, ChannelKind::Class) => true,
                    _ => false,
                }
            }
        })
        .collect();
    if channels.is_empty() {
        return Err(
            "Cannot auto-generate placement rule areas: no matching hierarchical sheets, groups, or component classes were found."
                .into(),
        );
    }

    // Index existing enabled placement rule areas by (kind, origin).
    let mut existing: HashMap<(ChannelKind, String), Vec<String>> = HashMap::new();
    for z in board.all("zone") {
        if !is_placement_rule_area(z) {
            continue;
        }
        let Some(u) = z.get("uuid").map(|n| n.arg(0)).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(p) = z.get("placement") else { continue };
        let key = if let Some(g) = p.get("group").map(|n| n.arg(0)).filter(|s| !s.is_empty()) {
            Some((ChannelKind::Group, g))
        } else if let Some(c) = p.get("component_class").map(|n| n.arg(0)).filter(|s| !s.is_empty()) {
            Some((ChannelKind::Class, c))
        } else if let Some(s) = p.get("sheetname").map(|n| n.arg(0)).filter(|s| !s.is_empty()) {
            Some((ChannelKind::Sheet, s))
        } else {
            None
        };
        if let Some(k) = key {
            existing.entry(k).or_default().push(u);
        }
    }

    // Index all footprints and their pad nets so we can find channel-local nets.
    struct FpEntry {
        uuid: String,
        sheet: Option<String>,
        classes: Vec<String>,
        ancestors: Vec<String>,
        ancestor_uuids: Vec<String>,
        nets: HashSet<String>,
        bbox: Option<[f64; 4]>,
    }
    let mut fps = Vec::new();
    for fp in board.all("footprint") {
        let Some(uuid) = fp.get("uuid").map(|n| n.arg(0)).filter(|s| !s.is_empty()) else {
            continue;
        };
        let sheet = footprint_sheet(fp);
        let classes: Vec<String> = fp
            .get("component_classes")
            .into_iter()
            .flat_map(|cc| cc.all("class"))
            .map(|c| c.arg(0))
            .filter(|s| !s.is_empty())
            .collect();
        let ancestors: Vec<String> = groups
            .ancestor_names(&uuid)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let ancestor_uuids: Vec<String> = groups
            .ancestor_uuids(&uuid)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let mut nets = HashSet::new();
        for pad in fp.all("pad") {
            if let Some(nk) = item_net_key(pad) {
                nets.insert(nk);
            }
        }
        let bbox = item_bounds.get(&uuid).copied().or_else(|| {
            let p = footprint_pos(fp)?;
            Some([p[0] - 0.5, p[1] - 0.5, p[0] + 0.5, p[1] + 0.5])
        });
        fps.push(FpEntry { uuid, sheet, classes, ancestors, ancestor_uuids, nets, bbox });
    }

    let copper_layers = board_copper_layers(board);
    let mut generated_zones = Vec::new();
    let mut generated_names = Vec::new();
    let mut generated_groups = Vec::new();
    let mut replace_uuids = Vec::new();
    let mut skipped_existing = 0usize;

    for ch in &channels {
        let mut channel_fps: HashSet<&str> = HashSet::new();
        let mut channel_nets: HashSet<&str> = HashSet::new();
        let mut foreign_nets: HashSet<&str> = HashSet::new();
        let mut fp_ancestor_group_uuids: HashSet<&str> = HashSet::new();
        let mut boxes: Vec<[f64; 4]> = Vec::new();

        for fp in &fps {
            let in_ch = match ch.kind {
                ChannelKind::Sheet => fp.sheet.as_deref().is_some_and(|s| sheet_under(s, &ch.name)),
                ChannelKind::Class => fp.classes.iter().any(|c| c == &ch.name),
                ChannelKind::Group => fp.ancestors.iter().any(|g| g == &ch.name),
                _ => false,
            };
            if in_ch {
                channel_fps.insert(fp.uuid.as_str());
                for n in &fp.nets {
                    channel_nets.insert(n.as_str());
                }
                for g in &fp.ancestor_uuids {
                    fp_ancestor_group_uuids.insert(g.as_str());
                }
                if let Some(bb) = fp.bbox {
                    boxes.push(bb);
                }
            } else {
                for n in &fp.nets {
                    foreign_nets.insert(n.as_str());
                }
            }
        }

        // KiCad `multichannel_tool.cpp:4405`: skip candidate channels with no footprints.
        if channel_fps.is_empty() {
            continue;
        }

        let old = existing.get(&(ch.kind, ch.name.clone()));
        if old.is_some() && !replace_existing {
            skipped_existing += 1;
            continue;
        }

        // For Group channels, include all board items in the group (including drawings/text),
        // without adding unrelated ungrouped tracks on private nets (`multichannel_tool.cpp:4461`).
        // For Sheet/Class channels, include items in ancestor groups of channel footprints
        // (by group UUID, including unnamed groups and sibling member footprints for outline
        // geometry only) plus tracks/vias on nets exclusive to the channel
        // (`multichannel_tool.cpp:4478-4514`).
        if ch.kind == ChannelKind::Group {
            for item in board.items().iter().skip(1) {
                if !is_groupable_board_item(item) {
                    continue;
                }
                if let Some(u) = item.get("uuid").map(|n| n.arg(0))
                    && groups.ancestor_names(&u).iter().any(|g| *g == ch.name)
                    && let Some(bb) = item_bounds
                        .get(&u)
                        .copied()
                        .or_else(|| track_or_drawing_bbox(item))
                {
                    boxes.push(bb);
                }
            }
        } else {
            if !fp_ancestor_group_uuids.is_empty() {
                for fp in &fps {
                    if !channel_fps.contains(fp.uuid.as_str())
                        && fp
                            .ancestor_uuids
                            .iter()
                            .any(|g| fp_ancestor_group_uuids.contains(g.as_str()))
                        && let Some(bb) = fp.bbox
                    {
                        boxes.push(bb);
                    }
                }
            }
            for item in board.items().iter().skip(1) {
                if !is_groupable_board_item(item) {
                    continue;
                }
                let is_track = matches!(item.key(), "segment" | "arc" | "via");
                let u_opt = item.get("uuid").map(|n| n.arg(0)).filter(|s| !s.is_empty());
                let in_enclosing_group = u_opt.as_deref().is_some_and(|u| {
                    groups
                        .ancestor_uuids(u)
                        .iter()
                        .any(|g| fp_ancestor_group_uuids.contains(g))
                });
                let on_exclusive_net = is_track
                    && item_net_key(item).is_some_and(|nk| {
                        channel_nets.contains(nk.as_str()) && !foreign_nets.contains(nk.as_str())
                    });
                if in_enclosing_group || on_exclusive_net {
                    let bb = u_opt
                        .as_deref()
                        .and_then(|u| item_bounds.get(u).copied())
                        .or_else(|| track_or_drawing_bbox(item));
                    if let Some(bb) = bb {
                        boxes.push(bb);
                    }
                }
            }
        }

        let outline = build_ra_outline(&boxes, margin_mm);
        if outline.len() < 3 {
            continue;
        }
        let zone_name = format!("auto-placement-area-{}", ch.name);
        let source_word = match ch.kind {
            ChannelKind::Group => "group",
            ChannelKind::Class => "component_class",
            _ => "sheetname",
        };
        let layer_node = if copper_layers.len() > 1 {
            sexpr::list("layers", copper_layers.iter().map(|l| sexpr::quote(l)))
        } else {
            sexpr::list("layer", [sexpr::quote(&copper_layers[0])])
        };
        let pts = sexpr::list(
            "pts",
            outline
                .iter()
                .map(|&[x, y]| sexpr::list("xy", [sexpr::num(x), sexpr::num(y)])),
        );
        let temp_uuid = format!("00000000-0000-4000-8000-{:012x}", generated_zones.len() + 1);
        let zone = sexpr::list(
            "zone",
            [
                sexpr::list("net", [sexpr::num(0.0)]),
                sexpr::list("net_name", [sexpr::quote("")]),
                layer_node,
                sexpr::list("uuid", [sexpr::quote(&temp_uuid)]),
                sexpr::list("name", [sexpr::quote(&zone_name)]),
                sexpr::list("hatch", [sexpr::atom("none"), sexpr::num(0.5)]),
                sexpr::list("connect_pads", [sexpr::list("clearance", [sexpr::num(0.0)])]),
                sexpr::list("min_thickness", [sexpr::num(0.25)]),
                sexpr::list(
                    "keepout",
                    [
                        sexpr::list("tracks", [sexpr::atom("allowed")]),
                        sexpr::list("vias", [sexpr::atom("allowed")]),
                        sexpr::list("pads", [sexpr::atom("allowed")]),
                        sexpr::list("copperpour", [sexpr::atom("allowed")]),
                        sexpr::list("footprints", [sexpr::atom("allowed")]),
                    ],
                ),
                sexpr::list(
                    "placement",
                    [
                        sexpr::list("enabled", [sexpr::atom("yes")]),
                        sexpr::list(source_word, [sexpr::quote(&ch.name)]),
                    ],
                ),
                sexpr::list(
                    "fill",
                    [
                        sexpr::list("thermal_gap", [sexpr::num(0.5)]),
                        sexpr::list("thermal_bridge_width", [sexpr::num(0.5)]),
                    ],
                ),
                sexpr::list("polygon", [pts]),
            ],
        );
        if let Some(old_uuids) = old {
            replace_uuids.extend(old_uuids.iter().cloned());
        }
        let zone_index = generated_zones.len();
        let mut fp_uuids: Vec<String> = channel_fps.iter().map(|s| (*s).to_owned()).collect();
        fp_uuids.sort();
        generated_groups.push(GeneratedAreaGroup {
            zone_index,
            kind: ch.kind,
            footprint_uuids: fp_uuids,
        });
        generated_zones.push(zone);
        generated_names.push(zone_name);
    }

    if generated_zones.is_empty() {
        return Err(if skipped_existing > 0 {
            format!(
                "All {skipped_existing} matching channel{} already have placement rule areas (enable Replace existing to regenerate).",
                if skipped_existing == 1 { "" } else { "s" }
            )
        } else {
            "No channels with placed footprints were found to generate placement rule areas.".into()
        });
    }

    let ver = if board_version > 0 { board_version } else { 20261031 };
    let layers_node = board.get("layers").cloned().unwrap_or_else(|| {
        sexpr::list(
            "layers",
            [
                sexpr::list("0", [sexpr::quote("F.Cu"), sexpr::atom("signal")]),
                sexpr::list("2", [sexpr::quote("B.Cu"), sexpr::atom("signal")]),
            ],
        )
    });
    let mut clip_items = vec![
        sexpr::list("version", [sexpr::atom(&ver.to_string())]),
        sexpr::list("generator", [sexpr::quote("kicad-blood")]),
        layers_node,
    ];
    clip_items.extend(generated_zones);
    let clip = sexpr::list("kicad_pcb", clip_items).to_file();

    Ok(GenerateRuleAreasPlan {
        clip,
        replace_uuids,
        generated_names,
        generated_groups,
        skipped_existing,
    })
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
            (8, 2) => out.matched_count += 1,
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
        self.message = Some(summary.format_status_with(spec.copy_placement)?);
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
        let mut status = summary.format_status_with(spec.copy_placement)?;
        if !skipped.is_empty() {
            status.push_str(&format!(
                " (skipped {}: shares footprints with another linked rule area)",
                skipped.join(", ")
            ));
        }
        self.message = Some(status);
        Ok(())
    }

    pub(super) fn unlink_layout(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Unlink Layout is only available in the PCB Editor.".into());
        }
        let _turn = crate::engine::person_turn();
        let selected = self.selected_board_uuids();
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        if sheet.doc.behind()? {
            return Err("The board changed outside this window — reload first.".into());
        }
        let text = sheet.doc.text()?;
        let board = sexpr::parse(&text).map_err(|e| format!("Failed parsing board: {e:?}"))?;
        let plan = plan_unlink_layouts(&board, &selected)?;
        sheet.doc.rewrite("Unlink Layout", &plan.zones)?;
        let msg = plan.format_status();
        self.sync();
        self.message = Some(msg);
        Ok(())
    }

    pub(super) fn open_generate_placement_rule_areas(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Generate Placement Rule Areas is only available in the PCB Editor.".into());
        }
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        if sheet.doc.behind()? {
            return Err("The board changed outside this window — reload first.".into());
        }
        let path = sheet.doc.path().to_owned();
        let revision = sheet.doc.revision();
        let ver = sheet.doc.board_version().unwrap_or(20261031);
        let text = sheet.doc.text()?;
        let board = sexpr::parse(&text).map_err(|e| format!("Failed parsing board: {e:?}"))?;
        let candidates = discover_generate_rule_area_candidates(&board, ver);
        if candidates.is_empty() {
            return Err(
                "Cannot auto-generate placement rule areas: the board has no hierarchical sheets, named groups, or component classes with placed footprints."
                    .into(),
            );
        }
        let unit = self.ui.status_bar.unit();
        self.bulk = Some(bulk::Form::generate_placement_rule_areas(
            path, revision, candidates, unit,
        ));
        Ok(())
    }

    pub(super) fn apply_generate_placement_rule_areas(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Generate Placement Rule Areas is only available in the PCB Editor.".into());
        }
        let (path, revision, selected, margin_mm, replace_existing, group_items) = self
            .bulk
            .as_ref()
            .ok_or("Generate Placement Rule Areas form is not open.")?
            .generate_placement_rule_areas_values()?;
        let (plan, delete_ids) = {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
            if sheet.doc.path() != path || sheet.doc.revision() != revision || sheet.doc.behind()? {
                return Err(
                    "The board changed while the form was open — reopen Generate Placement Rule Areas."
                        .into(),
                );
            }
            let ver = sheet.doc.board_version().unwrap_or(20261031);
            let text = sheet.doc.text()?;
            let board = sexpr::parse(&text).map_err(|e| format!("Failed parsing board: {e:?}"))?;
            let mut item_bounds = HashMap::new();
            let mut fp_ids = Vec::new();
            let mut fp_uuid_by_id = HashMap::new();
            for item in board.items().iter().skip(1) {
                let Some(u) = item.get("uuid").map(|n| n.arg(0)).filter(|s| !s.is_empty()) else {
                    continue;
                };
                if item.key() == "footprint" {
                    if let Ok(id) = sheet.doc.find(&u) {
                        fp_ids.push(id);
                        fp_uuid_by_id.insert(id, u);
                    }
                } else if is_groupable_board_item(item)
                    && let Ok(id) = sheet.doc.find(&u)
                    && let Some(mut rect) = sheet.scene.bounds_of(&[id])
                {
                    // KiCad `PCB_TRACK::GetBoundingBox` inflates routed `arc` by half-width a
                    // second time beyond `SHAPE_ARC::BBox` (`pcb_track.cpp:1209-1242`).
                    if item.key() == "arc"
                        && let Some(w) = item.get("width").and_then(|n| n.num(0))
                        && w > 0.0
                    {
                        let r = w * 0.5;
                        rect = [rect[0] - r, rect[1] - r, rect[2] + r, rect[3] + r];
                    }
                    item_bounds.insert(u, rect);
                }
            }
            if !fp_ids.is_empty() {
                for part in sheet.bodies(&fp_ids)? {
                    if let Some(u) = fp_uuid_by_id.get(&part.id) {
                        item_bounds.insert(u.clone(), part.area);
                    }
                }
            }
            let plan = plan_generate_placement_rule_areas_for_selection(
                &board,
                ver,
                &selected,
                margin_mm,
                replace_existing,
                &item_bounds,
            )?;
            let mut delete_ids = Vec::with_capacity(plan.replace_uuids.len());
            for u in &plan.replace_uuids {
                delete_ids.push(sheet.doc.find(u)?);
            }
            (plan, delete_ids)
        };
        let _turn = crate::engine::person_turn();
        let earlier = self.sheet()?.doc.history().last();
        let (last_made, chosen) = (
            self.last_made.clone(),
            self.sheet()?.tools.selection.clone(),
        );
        let deleted_set: HashSet<String> = plan.replace_uuids.iter().cloned().collect();
        let res = crate::engine::steps::together(|| -> Result<(), String> {
            let sheet = self.sheet()?;
            if !delete_ids.is_empty() {
                sheet.doc.apply(&Edit::Delete { ids: delete_ids })?;
            }
            let pasted_zone_ids = sheet.doc.apply(&Edit::Paste {
                text: plan.clip.clone(),
                from: [0.0, 0.0],
                to: [0.0, 0.0],
                numbers: None,
            })?;
            if group_items {
                for area in &plan.generated_groups {
                    // KiCad `dialog_multichannel_generate_rule_areas.cpp:240-263`: never regroup
                    // Group-sourced areas (preserve original group membership).
                    if area.kind == ChannelKind::Group {
                        continue;
                    }
                    let Some(&zone_id) = pasted_zone_ids.get(area.zone_index) else {
                        continue;
                    };
                    let fp_set: HashSet<String> = area.footprint_uuids.iter().cloned().collect();
                    // Dissolve touched groups that would drop below 2 survivors in a fixed-point
                    // loop (deepest subgroups first with explicit parent scope) so cascading
                    // parent dissolution never leaves dead subgroup IDs or <2-member parents.
                    for _ in 0..64 {
                        let cur_text = sheet.doc.text()?;
                        let cur_board = sexpr::parse(&cur_text)
                            .map_err(|e| format!("Failed parsing board: {e:?}"))?;
                        let cur_groups = GroupHierarchy::from_board(&cur_board);
                        let (ungroup_uuids, _) =
                            plan_prune_existing_groups(&cur_board, &fp_set, &deleted_set);
                        if ungroup_uuids.is_empty() {
                            break;
                        }
                        let ungroup_set: HashSet<&str> =
                            ungroup_uuids.iter().map(String::as_str).collect();
                        // Pick leaf groups among `ungroup_uuids` (none of their direct members is
                        // itself in `ungroup_set`), falling back to all if cyclic.
                        let leaves: Vec<String> = ungroup_uuids
                            .iter()
                            .filter(|gu| {
                                !cur_groups
                                    .members_of
                                    .get(gu.as_str())
                                    .is_some_and(|ms| ms.iter().any(|m| ungroup_set.contains(m.as_str())))
                            })
                            .cloned()
                            .collect();
                        let batch = if leaves.is_empty() { ungroup_uuids } else { leaves };
                        let mut any_ungrouped = false;
                        for gu in batch {
                            let parent_id = cur_groups
                                .parent_of
                                .get(&gu)
                                .and_then(|pu| sheet.doc.find(pu).ok());
                            if let Ok(gid) = sheet.doc.find(&gu) {
                                sheet
                                    .doc
                                    .group_op(crate::engine::GroupOp::Ungroup(vec![gid], parent_id))?;
                                any_ungrouped = true;
                            }
                        }
                        if !any_ungrouped {
                            break;
                        }
                    }
                    let zone_uuid = sheet.doc.uuid(zone_id)?;
                    let mut member_uuids = Vec::with_capacity(1 + area.footprint_uuids.len());
                    member_uuids.push(zone_uuid);
                    member_uuids.extend(area.footprint_uuids.iter().cloned());
                    if member_uuids.len() >= 2 {
                        // `DesignBlockCreate` with empty name & lib_id creates a plain unlocked,
                        // unnamed group (never locking the channel when a footprint is locked) and
                        // detaches members cleanly from surviving parents with no stale rewrites.
                        sheet
                            .doc
                            .group_op(crate::engine::GroupOp::DesignBlockCreate {
                                name: String::new(),
                                lib_id: String::new(),
                                member_uuids,
                            })?;
                    }
                }
            }
            Ok(())
        });
        if let Err(e) = res {
            if let Ok(sheet) = self.sheet() {
                if super::rollback_together_step(&mut sheet.doc, earlier).unwrap_or(false) {
                    let _ = sheet.refresh();
                }
                sheet.tools.selection = chosen;
            }
            self.last_made = last_made;
            self.sync();
            return Err(e);
        }
        self.sync();
        self.message = Some(plan.format_status());
        Ok(())
    }

    pub(super) fn expand_selection_to_topology(&mut self, largest: bool) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Expand Selection to Topology is only available in the PCB Editor.".into());
        }
        let selected: Vec<String> = self.selected_board_uuids().into_iter().collect();
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        if sheet.doc.behind()? {
            return Err("The board changed outside this window — reload first.".into());
        }
        let text = sheet.doc.text()?;
        let board = sexpr::parse(&text).map_err(|e| format!("Failed parsing board: {e:?}"))?;
        let expanded_uuids = plan_expand_to_matching_topology(&board, &selected, largest)?;
        let mut ids = std::collections::BTreeSet::new();
        for u in &expanded_uuids {
            if let Ok(id) = sheet.doc.find(u) {
                ids.insert(id);
            }
        }
        if ids.is_empty() {
            return Err("No larger topology repeats elsewhere on the board.".into());
        }
        let count = ids.len();
        sheet.tools.selection = ids.into();
        self.message = Some(format!("Selected {count} parts that repeat elsewhere."));
        Ok(())
    }
}

struct TopoFp {
    uuid: String,
    fpid: String,
    ref_prefix: String,
    path: Vec<String>,
    /// Ordered `(pad_number, net_key)` pairs (empty `net_key` for unconnected pads).
    pads: Vec<(String, String)>,
    /// First pad's `net_key` for each pad number, matching `FOOTPRINT::FindPadByNumber`.
    pad_by_num: HashMap<String, String>,
}

fn fp_ref_prefix(fp: &Sexpr) -> String {
    let raw = fp
        .all("property")
        .find(|p| p.arg(0) == "Reference")
        .map(|p| p.arg(1))
        .or_else(|| {
            fp.all("fp_text")
                .find(|t| t.arg(0) == "reference")
                .map(|t| t.arg(1))
        })
        .unwrap_or_default();
    if raw.eq_ignore_ascii_case("REF**") {
        return String::new();
    }
    let end = raw
        .find(|c: char| c.is_ascii_digit() || c == '?' || c == '*')
        .unwrap_or(raw.len());
    raw[..end].to_owned()
}

fn fp_matches_topo(a: &TopoFp, b: &TopoFp) -> bool {
    let prefix_ok = a.ref_prefix.is_empty() || b.ref_prefix.is_empty() || a.ref_prefix == b.ref_prefix;
    a.fpid == b.fpid && prefix_ok && a.pads.len() == b.pads.len()
}

fn parse_kiid_path(fp: &Sexpr) -> Vec<String> {
    let raw = fp.get("path").map(|p| p.arg(0)).unwrap_or_default();
    raw.split('/')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect()
}

fn topo_is_channel_net(owners: &[usize], channel: &std::collections::BTreeSet<usize>) -> bool {
    owners.iter().filter(|fp| !channel.contains(fp)).count() <= 1
}

fn topo_channel_nets(
    net_owners: &std::collections::BTreeMap<String, Vec<usize>>,
    channel: &std::collections::BTreeSet<usize>,
) -> HashSet<String> {
    let mut nets = HashSet::new();
    for (net, owners) in net_owners {
        if owners.len() > 1
            && topo_is_channel_net(owners, channel)
            && owners.iter().any(|fp| channel.contains(fp))
        {
            nets.insert(net.clone());
        }
    }
    nets
}

fn topo_pad_nets<'a>(fp: &'a TopoFp, among: &HashSet<String>) -> std::collections::BTreeSet<&'a str> {
    let mut nets = std::collections::BTreeSet::new();
    for (_, net) in &fp.pads {
        if !net.is_empty() && among.contains(net) {
            nets.insert(net.as_str());
        }
    }
    nets
}

fn topo_match_sheet_instances(
    fps: &[TopoFp],
    selected: &std::collections::BTreeSet<usize>,
) -> Vec<HashMap<usize, usize>> {
    let mut ref_prefix: Option<Vec<String>> = None;
    for &idx in selected {
        let p = &fps[idx].path;
        if p.len() < 2 {
            return Vec::new();
        }
        match &mut ref_prefix {
            None => ref_prefix = Some(p[..p.len() - 1].to_vec()),
            Some(pref) => {
                let depth = pref.len().min(p.len() - 1);
                let mut same = 0;
                while same < depth && pref[same] == p[same] {
                    same += 1;
                }
                pref.truncate(same);
            }
        }
    }
    let Some(ref_prefix) = ref_prefix.filter(|p| !p.is_empty()) else {
        return Vec::new();
    };
    let depth = ref_prefix.len();
    let mut ref_by_rest: HashMap<&[String], usize> = HashMap::new();
    for &idx in selected {
        ref_by_rest.insert(&fps[idx].path[depth..], idx);
    }
    let mut instances: std::collections::BTreeMap<&[String], HashMap<usize, usize>> =
        std::collections::BTreeMap::new();
    for (idx, fp) in fps.iter().enumerate() {
        if selected.contains(&idx) || fp.path.len() <= depth {
            continue;
        }
        let prefix = &fp.path[..depth];
        if prefix == ref_prefix.as_slice() {
            continue;
        }
        if let Some(&ref_idx) = ref_by_rest.get(&fp.path[depth..])
            && fps[ref_idx].fpid == fp.fpid
        {
            instances.entry(prefix).or_default().insert(ref_idx, idx);
        }
    }
    instances
        .into_values()
        .filter(|m| m.len() == selected.len())
        .collect()
}

struct FlatMatcher<'a> {
    fps: &'a [TopoFp],
    net_owners: &'a std::collections::BTreeMap<String, Vec<usize>>,
    internal: &'a HashSet<String>,
    claimed: &'a std::collections::BTreeSet<usize>,
    order: &'a [usize],
    map: HashMap<usize, usize>,
    used: HashSet<usize>,
    net_map: HashMap<String, String>,
    nets_taken: HashSet<String>,
    budget: i32,
}

impl<'a> FlatMatcher<'a> {
    fn bind(&mut self, ref_idx: usize, target_idx: usize, added: &mut Vec<String>) -> bool {
        let target = &self.fps[target_idx];
        for (pad_num, net) in &self.fps[ref_idx].pads {
            if net.is_empty() || !self.internal.contains(net) {
                continue;
            }
            let Some(peer_net) = target.pad_by_num.get(pad_num) else {
                return false;
            };
            if let Some(mapped) = self.net_map.get(net) {
                if mapped != peer_net {
                    return false;
                }
            } else {
                if peer_net.is_empty() || self.nets_taken.contains(peer_net) {
                    return false;
                }
                self.net_map.insert(net.clone(), peer_net.clone());
                self.nets_taken.insert(peer_net.clone());
                added.push(net.clone());
            }
        }
        true
    }

    fn pair(&mut self, index: usize, choice: usize) -> bool {
        let ref_idx = self.order[index];
        let mut added = Vec::new();
        if self.bind(ref_idx, choice, &mut added) {
            self.map.insert(ref_idx, choice);
            self.used.insert(choice);
            if self.extend(index + 1) {
                return true;
            }
            self.map.remove(&ref_idx);
            self.used.remove(&choice);
        }
        for net in added {
            if let Some(peer) = self.net_map.remove(&net) {
                self.nets_taken.remove(&peer);
            }
        }
        false
    }

    fn extend(&mut self, index: usize) -> bool {
        if index == self.order.len() {
            return true;
        }
        self.budget -= 1;
        if self.budget < 0 {
            return false;
        }
        let ref_idx = self.order[index];
        let mapped_peer = self.fps[ref_idx]
            .pads
            .iter()
            .find_map(|(_, net)| self.net_map.get(net).cloned());
        if let Some(peer_net) = mapped_peer
            && let Some(owners) = self.net_owners.get(&peer_net)
        {
            for &fp in owners {
                if !self.claimed.contains(&fp)
                    && !self.used.contains(&fp)
                    && fp_matches_topo(&self.fps[fp], &self.fps[ref_idx])
                    && self.pair(index, fp)
                {
                    return true;
                }
                if self.budget < 0 {
                    return false;
                }
            }
        }
        false
    }
}

fn topo_verify_non_rail_bijection(
    fps: &[TopoFp],
    net_owners: &std::collections::BTreeMap<String, Vec<usize>>,
    mapping: &HashMap<usize, usize>,
) -> bool {
    let mut both = std::collections::BTreeSet::new();
    for (&r, &t) in mapping {
        both.insert(r);
        both.insert(t);
    }
    let mut rails = HashSet::new();
    for &idx in &both {
        for (_, net) in &fps[idx].pads {
            if !net.is_empty()
                && let Some(owners) = net_owners.get(net)
                && !topo_is_channel_net(owners, &both)
            {
                rails.insert(net.as_str());
            }
        }
    }
    // Count how many pads each non-rail net reaches inside each channel (`IsIsomorphic`).
    let mut ref_net_pads: HashMap<&str, usize> = HashMap::new();
    let mut tgt_net_pads: HashMap<&str, usize> = HashMap::new();
    for (&r, &t) in mapping {
        for (_, rn) in &fps[r].pads {
            if rn.is_empty() || !rails.contains(rn.as_str()) {
                *ref_net_pads.entry(rn.as_str()).or_insert(0) += 1;
            }
        }
        for (_, tn) in &fps[t].pads {
            if tn.is_empty() || !rails.contains(tn.as_str()) {
                *tgt_net_pads.entry(tn.as_str()).or_insert(0) += 1;
            }
        }
    }
    // KiCad `topo_match.cpp:1441-1453`: a net with >= 2 pads in *both* copies is also a rail
    // (covers two-copy boards that have no extra external parts on GND/VCC).
    for (&net, &n) in &ref_net_pads {
        if !net.is_empty() && n >= 2 && tgt_net_pads.get(net).is_some_and(|&m| m >= 2) {
            rails.insert(net);
        }
    }
    let conns = |m: &HashMap<&str, usize>, net: &str| -> usize {
        if net.is_empty() || rails.contains(net) {
            0
        } else {
            m.get(net).copied().unwrap_or(1).saturating_sub(1)
        }
    };
    let mut fwd: HashMap<&str, &str> = HashMap::new();
    for (&r, &t) in mapping {
        let target = &fps[t];
        for (pad_num, r_net) in &fps[r].pads {
            let r_is_rail = !r_net.is_empty() && rails.contains(r_net.as_str());
            let Some(t_net) = target.pad_by_num.get(pad_num) else {
                return false;
            };
            let t_is_rail = !t_net.is_empty() && rails.contains(t_net.as_str());
            // Compare internal pad connection count *before* skipping rails (rails & no-net = 0).
            if conns(&ref_net_pads, r_net) != conns(&tgt_net_pads, t_net) {
                return false;
            }
            // KiCad `topo_match.cpp:186` skips net consistency if *either* side is on a rail,
            // and checks forward `ref -> target` consistency only (including `""` / net 0).
            if r_is_rail || t_is_rail {
                continue;
            }
            if let Some(&mapped) = fwd.get(r_net.as_str()) {
                if mapped != t_net.as_str() {
                    return false;
                }
            } else {
                fwd.insert(r_net.as_str(), t_net.as_str());
            }
        }
    }
    true
}

fn topo_has_twin(
    fps: &[TopoFp],
    net_owners: &std::collections::BTreeMap<String, Vec<usize>>,
    fpid_count: &HashMap<&str, usize>,
    selected: &std::collections::BTreeSet<usize>,
) -> bool {
    if selected.is_empty() {
        return false;
    }
    if !topo_match_sheet_instances(fps, selected).is_empty() {
        return true;
    }
    let internal = topo_channel_nets(net_owners, selected);
    let mut leaves = HashSet::new();
    for &idx in selected {
        if topo_pad_nets(&fps[idx], &internal).len() <= 1 {
            leaves.insert(idx);
        }
    }
    let Some(&seed) = selected.iter().min_by_key(|&&idx| {
        (
            leaves.contains(&idx),
            fpid_count.get(fps[idx].fpid.as_str()).copied().unwrap_or(0),
            idx,
        )
    }) else {
        return false;
    };
    let mut order = vec![seed];
    let mut in_order = HashSet::from([seed]);
    let mut cursor = 0;
    while cursor < order.len() {
        let cur = order[cursor];
        cursor += 1;
        for net in topo_pad_nets(&fps[cur], &internal) {
            if let Some(owners) = net_owners.get(net) {
                for &fp in owners {
                    if selected.contains(&fp) && in_order.insert(fp) {
                        order.push(fp);
                    }
                }
            }
        }
    }
    if order.len() != selected.len() {
        return false;
    }
    for (twin, fp) in fps.iter().enumerate() {
        if selected.contains(&twin) || !fp_matches_topo(fp, &fps[seed]) {
            continue;
        }
        let mut matcher = FlatMatcher {
            fps,
            net_owners,
            internal: &internal,
            claimed: selected,
            order: &order,
            map: HashMap::new(),
            used: HashSet::new(),
            net_map: HashMap::new(),
            nets_taken: HashSet::new(),
            budget: 10_000,
        };
        let ok = matcher.pair(0, twin);
        if matcher.budget < 0 {
            continue;
        }
        if ok
            && matcher.map.len() == selected.len()
            && topo_verify_non_rail_bijection(fps, net_owners, &matcher.map)
        {
            return true;
        }
    }
    false
}

fn collect_board_net_order(board: &Sexpr) -> HashMap<String, usize> {
    fn walk(node: &Sexpr, order: &mut HashMap<String, usize>) {
        let key = node.key();
        if key == "net_chains" {
            // `pcb_io_kicad_sexpr_parser.cpp:3773-3776`: net_chains only looks up existing names.
            return;
        }
        if key == "net" {
            if matches!(node.items().get(1), Some(Sexpr::Atom(raw)) if raw == "0") {
                return;
            }
            let a = node.arg(0);
            if !a.is_empty() {
                let next = order.len();
                order.entry(a).or_insert(next);
            }
            return;
        }
        for child in node.items().iter().skip(1) {
            if matches!(child, Sexpr::List(_)) {
                walk(child, order);
            }
        }
    }
    let mut order = HashMap::new();
    for item in board.items().iter().skip(1) {
        if matches!(item, Sexpr::List(_)) {
            walk(item, &mut order);
        }
    }
    order
}

/// Plan `pcbnew.Multichannel.expandToMatchingTopology` (`largest = false`) and
/// `pcbnew.Multichannel.expandToLargestTopology` (`largest = true`), matching KiCad 17.4
/// `MULTICHANNEL_TOOL::ExpandToMatchingTopology` (`multichannel_tool.cpp:1729-1879`).
pub(super) fn plan_expand_to_matching_topology(
    board: &Sexpr,
    selected_uuids: &[String],
    largest: bool,
) -> Result<Vec<String>, String> {
    let groups = GroupHierarchy::from_board(board);
    let mut fps = Vec::new();
    let mut fp_idx_by_uuid = HashMap::new();
    for fp in board.all("footprint") {
        let Some(uuid) = fp.get("uuid").map(|n| n.arg(0)).filter(|s| !s.is_empty()) else {
            continue;
        };
        let fpid = fp.arg(0);
        let ref_prefix = fp_ref_prefix(fp);
        let path = parse_kiid_path(fp);
        let mut pads = Vec::new();
        let mut pad_by_num = HashMap::new();
        for pad in fp.all("pad") {
            let num = pad.arg(0);
            let net = item_net_key(pad).unwrap_or_default();
            pad_by_num.entry(num.clone()).or_insert_with(|| net.clone());
            pads.push((num, net));
        }
        let idx = fps.len();
        fp_idx_by_uuid.insert(uuid.clone(), idx);
        fps.push(TopoFp { uuid, fpid, ref_prefix, path, pads, pad_by_num });
    }

    // Collect seed footprints from directly selected footprints and selected groups.
    let mut seed = std::collections::BTreeSet::new();
    let mut stack: Vec<String> = selected_uuids.to_vec();
    let mut visited = HashSet::new();
    while let Some(u) = stack.pop() {
        if !visited.insert(u.clone()) {
            continue;
        }
        if let Some(&idx) = fp_idx_by_uuid.get(&u) {
            seed.insert(idx);
        } else if let Some(members) = groups.members_of.get(&u) {
            stack.extend(members.iter().cloned());
        }
    }
    if seed.is_empty() {
        return Err("Select a footprint to expand from.".into());
    }

    let mut net_owners: std::collections::BTreeMap<String, Vec<usize>> =
        std::collections::BTreeMap::new();
    let mut fpid_count: HashMap<&str, usize> = HashMap::new();
    for (idx, fp) in fps.iter().enumerate() {
        *fpid_count.entry(fp.fpid.as_str()).or_insert(0) += 1;
        for (_, net) in &fp.pads {
            if !net.is_empty() {
                let owners = net_owners.entry(net.clone()).or_default();
                if owners.last().copied() != Some(idx) {
                    owners.push(idx);
                }
            }
        }
    }

    let mut budget: i32 = 400;
    let has_twin = |set: &std::collections::BTreeSet<usize>, budget: &mut i32| -> bool {
        *budget -= 1;
        topo_has_twin(&fps, &net_owners, &fpid_count, set)
    };

    let mut result = seed.clone();
    if !has_twin(&result, &mut budget) {
        return Err("No larger topology repeats elsewhere on the board.".into());
    }

    // Fast-path for `largest`: a full sheet instance is the largest set a hierarchical design repeats.
    let first_path = &fps[*seed.iter().next().unwrap()].path;
    if largest && first_path.len() >= 2 {
        let prefix = &first_path[..first_path.len() - 1];
        let mut sheet_set = std::collections::BTreeSet::new();
        for (idx, fp) in fps.iter().enumerate() {
            if fp.path.len() == first_path.len() && &fp.path[..fp.path.len() - 1] == prefix {
                sheet_set.insert(idx);
            }
        }
        if sheet_set.len() > result.len()
            && seed.is_subset(&sheet_set)
            && has_twin(&sheet_set, &mut budget)
        {
            return Ok(sheet_set.into_iter().map(|i| fps[i].uuid.clone()).collect());
        }
    }

    const MAX_OWNERS: usize = 12;
    let net_order = collect_board_net_order(board);
    let mut ordered_owners: Vec<(&String, &Vec<usize>)> = net_owners.iter().collect();
    ordered_owners.sort_by(|(ka, _), (kb, _)| {
        let ra = net_order.get(*ka).copied().unwrap_or(usize::MAX);
        let rb = net_order.get(*kb).copied().unwrap_or(usize::MAX);
        ra.cmp(&rb)
            .then_with(|| {
                ka.parse::<i64>()
                    .unwrap_or(i64::MAX)
                    .cmp(&kb.parse::<i64>().unwrap_or(i64::MAX))
            })
            .then_with(|| ka.cmp(kb))
    });
    let mut rejected = HashSet::new();
    let mut grew = true;
    while grew && budget > 0 {
        grew = false;
        let frontier = result.clone();
        for &(_, owners) in &ordered_owners {
            if owners.len() > MAX_OWNERS || !owners.iter().any(|fp| frontier.contains(fp)) {
                continue;
            }
            for &fp in owners {
                if budget <= 0 {
                    break;
                }
                if result.contains(&fp) || rejected.contains(&fp) {
                    continue;
                }
                let mut trial = result.clone();
                trial.insert(fp);
                if has_twin(&trial, &mut budget) {
                    result = trial;
                    grew = true;
                } else {
                    rejected.insert(fp);
                }
            }
        }
        if grew {
            rejected.clear();
        }
        if !largest {
            break;
        }
    }

    if result.len() == seed.len() {
        return Err("No larger topology repeats elsewhere on the board.".into());
    }
    Ok(result.into_iter().map(|i| fps[i].uuid.clone()).collect())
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
    fn unlink_layout_detaches_selected_drops_lone_links_and_supports_single_undo() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unlink_layout.kicad_pcb");
        // Set 1 has 3 linked areas (A1, A2, A3); Set 2 has 2 linked areas (B1, B2).
        // Group G_B1 wraps B1 and footprint f1.
        std::fs::write(
            &path,
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (general (thickness 1.6))
  (paper "A4")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (setup (pad_to_mask_clearance 0))
  (net 0 "")
  (footprint "R:R_0603" (layer "F.Cu") (at 5 5) (uuid "ffffffff-ffff-4fff-8fff-fffffffffff1") (sheetname "/B1/"))
  (group "G_B1" (uuid "dddddddd-dddd-4ddd-8ddd-ddddddddddd1") (members "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb1" "ffffffff-ffff-4fff-8fff-fffffffffff1"))
  (zone (net 0) (net_name "") (layer "F.Cu") (uuid "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1") (name "A1")
    (hatch full 0.5) (connect_pads (clearance 0)) (min_thickness 0.25)
    (keepout (tracks allowed) (vias allowed) (pads allowed) (copperpour allowed) (footprints allowed))
    (placement (enabled yes) (sheetname "/A1/") (link "11111111-1111-4111-8111-111111111111" (placement yes)))
    (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10) (xy 0 10))))
  (zone (net 0) (net_name "") (layer "F.Cu") (uuid "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa2") (name "A2")
    (hatch full 0.5) (connect_pads (clearance 0)) (min_thickness 0.25)
    (keepout (tracks allowed) (vias allowed) (pads allowed) (copperpour allowed) (footprints allowed))
    (placement (enabled yes) (sheetname "/A2/") (link "11111111-1111-4111-8111-111111111111" (placement yes)))
    (polygon (pts (xy 20 0) (xy 30 0) (xy 30 10) (xy 20 10))))
  (zone (net 0) (net_name "") (layer "F.Cu") (uuid "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa3") (name "A3")
    (hatch full 0.5) (connect_pads (clearance 0)) (min_thickness 0.25)
    (keepout (tracks allowed) (vias allowed) (pads allowed) (copperpour allowed) (footprints allowed))
    (placement (enabled yes) (sheetname "/A3/") (link "11111111-1111-4111-8111-111111111111" (placement yes)))
    (polygon (pts (xy 40 0) (xy 50 0) (xy 50 10) (xy 40 10))))
  (zone (net 0) (net_name "") (layer "F.Cu") (uuid "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb1") (name "B1")
    (hatch full 0.5) (connect_pads (clearance 0)) (min_thickness 0.25)
    (keepout (tracks allowed) (vias allowed) (pads allowed) (copperpour allowed) (footprints allowed))
    (placement (enabled yes) (sheetname "/B1/") (link "22222222-2222-4222-8222-222222222222" (placement yes)))
    (polygon (pts (xy 0 20) (xy 10 20) (xy 10 30) (xy 0 30))))
  (zone (net 0) (net_name "") (layer "F.Cu") (uuid "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb2") (name "B2")
    (hatch full 0.5) (connect_pads (clearance 0)) (min_thickness 0.25)
    (keepout (tracks allowed) (vias allowed) (pads allowed) (copperpour allowed) (footprints allowed))
    (placement (enabled yes) (sheetname "/B2/") (link "22222222-2222-4222-8222-222222222222" (placement yes)))
    (polygon (pts (xy 20 20) (xy 30 20) (xy 30 30) (xy 20 30))))
)"#,
        )
        .unwrap();

        let mut doc = crate::engine::Document::open(&path).unwrap();
        let before = doc.text().unwrap();
        let board = sexpr::parse(&before).unwrap();

        // Empty selection refused.
        assert!(plan_unlink_layouts(&board, &HashSet::new()).is_err());

        // 1. Unlinking A1 from 3-area set leaves A2 and A3 linked (no lone-link cleanup).
        let sel_a1 = HashSet::from(["aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1".to_owned()]);
        let plan1 = plan_unlink_layouts(&board, &sel_a1).unwrap();
        assert_eq!((plan1.detached_count, plan1.lone_cleared_count, plan1.zones.len()), (1, 0, 1));
        doc.rewrite("Unlink Layout", &plan1.zones).unwrap();
        let after1 = doc.text().unwrap();
        let b1 = sexpr::parse(&after1).unwrap();
        let linked_after1: Vec<String> = b1
            .all("zone")
            .filter(|z| z.get("placement").and_then(|p| p.get("link")).is_some())
            .map(|z| z.get("name").unwrap().arg(0))
            .collect();
        assert_eq!(linked_after1, vec!["A2", "A3", "B1", "B2"]);

        // Single Undo restores exact original text.
        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);
        doc.redo().unwrap();
        assert_eq!(doc.text().unwrap(), after1);

        // 2. Selecting footprint f1 inside G_B1 unlinks B1 AND drops lone remaining link B2.
        let sel_f1 = HashSet::from(["ffffffff-ffff-4fff-8fff-fffffffffff1".to_owned()]);
        let plan2 = plan_unlink_layouts(&b1, &sel_f1).unwrap();
        assert_eq!((plan2.detached_count, plan2.lone_cleared_count, plan2.zones.len()), (1, 1, 2));
        doc.rewrite("Unlink Layout", &plan2.zones).unwrap();
        let after2 = doc.text().unwrap();
        let b2 = sexpr::parse(&after2).unwrap();
        let linked_after2: Vec<String> = b2
            .all("zone")
            .filter(|z| z.get("placement").and_then(|p| p.get("link")).is_some())
            .map(|z| z.get("name").unwrap().arg(0))
            .collect();
        assert_eq!(linked_after2, vec!["A2", "A3"]);

        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), after1);

        // 3. Placement (enabled no) with a non-nil (link ...) still counts in unlink & dropLoneLinks:
        // A/B enabled + C disabled -> any single detaches alone (1,0,1), any pair clears all 3 (2,1,3).
        let mixed_enabled = r#"(kicad_pcb
  (version 20261031)
  (zone (uuid "a1") (name "A") (placement (enabled yes) (sheetname "/A/") (link "link-x")))
  (zone (uuid "b1") (name "B") (placement (enabled yes) (sheetname "/B/") (link "link-x")))
  (zone (uuid "c1") (name "C") (placement (enabled no) (sheetname "/C/") (link "link-x")))
)"#;
        let bm = sexpr::parse(mixed_enabled).unwrap();
        for single in ["a1", "b1", "c1"] {
            let p = plan_unlink_layouts(&bm, &HashSet::from([single.to_owned()])).unwrap();
            assert_eq!((p.detached_count, p.lone_cleared_count, p.zones.len()), (1, 0, 1));
        }
        for pair in [["a1", "b1"], ["a1", "c1"], ["b1", "c1"]] {
            let sel = pair.into_iter().map(str::to_owned).collect();
            let p = plan_unlink_layouts(&bm, &sel).unwrap();
            assert_eq!((p.detached_count, p.lone_cleared_count, p.zones.len()), (2, 1, 3));
        }

        // 4. All-zero niluuid link is ignored (treated as unlinked).
        let nil_board = r#"(kicad_pcb
  (version 20261031)
  (zone (uuid "n1") (name "NilArea") (placement (enabled yes) (sheetname "/N/") (link "00000000-0000-0000-0000-000000000000")))
)"#;
        let bn = sexpr::parse(nil_board).unwrap();
        assert!(plan_unlink_layouts(&bn, &HashSet::from(["n1".to_owned()])).is_err());
        assert!(plan_update_linked_layouts(&bn, &HashSet::from(["n1".to_owned()])).is_err());
    }

    #[test]
    fn generate_placement_rule_areas_creates_skips_replaces_and_supports_single_undo() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gen_areas.kicad_pcb");
        std::fs::write(&path, TWO_CHANNEL_BOARD).unwrap();

        let mut doc = crate::engine::Document::open(&path).unwrap();
        let before = doc.text().unwrap();
        let board = sexpr::parse(&before).unwrap();

        let plan = plan_generate_placement_rule_areas(
            &board,
            20261031,
            GenerateRuleAreasKind::Sheets,
            0.5,
            false,
            &HashMap::new(),
        )
        .unwrap();
        assert_eq!(
            plan.generated_names,
            vec!["auto-placement-area-/Ch1/", "auto-placement-area-/Ch2/"]
        );
        assert!(plan.replace_uuids.is_empty());
        assert_eq!(plan.skipped_existing, 0);

        doc.apply(&Edit::Paste {
            text: plan.clip.clone(),
            from: [0.0, 0.0],
            to: [0.0, 0.0],
            numbers: None,
        })
        .unwrap();
        let after = doc.text().unwrap();
        let b_after = sexpr::parse(&after).unwrap();
        let area_names: Vec<String> = b_after
            .all("zone")
            .filter(|z| is_placement_rule_area(z))
            .map(|z| z.get("name").unwrap().arg(0))
            .collect();
        assert_eq!(area_names, vec!["auto-placement-area-/Ch1/", "auto-placement-area-/Ch2/"]);

        // Without replace_existing, all existing channels are skipped (error).
        assert!(
            plan_generate_placement_rule_areas(
                &b_after,
                20261031,
                GenerateRuleAreasKind::Sheets,
                0.5,
                false,
                &HashMap::new(),
            )
            .is_err()
        );
        // With replace_existing, both existing rule areas are queued for replacement.
        let repl = plan_generate_placement_rule_areas(
            &b_after,
            20261031,
            GenerateRuleAreasKind::Sheets,
            1.0,
            true,
            &HashMap::new(),
        )
        .unwrap();
        assert_eq!(repl.replace_uuids.len(), 2);
        assert_eq!(repl.generated_names.len(), 2);

        // Exact Undo / Redo.
        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);
        doc.redo().unwrap();
        assert_eq!(doc.text().unwrap(), after);

        // Stepped hull + rectify outline for L-shaped items (> 4 corners, tighter than bounding box).
        let stepped = build_ra_outline(&[[0.0, 0.0, 20.0, 10.0], [5.0, 10.0, 15.0, 40.0]], 0.0);
        assert!(stepped.len() > 4, "expected stepped polygon, got {stepped:?}");

        // Group source includes distant grouped drawing, ignores ungrouped private-net track.
        let grp_board = r#"(kicad_pcb
  (version 20261031)
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "") (net 1 "PRIV")
  (footprint "R:R_0603" (layer "F.Cu") (at 0 0) (uuid "f1") (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "PRIV")))
  (gr_line (start 30 0) (end 32 0) (stroke (width 0.2) (type solid)) (layer "F.SilkS") (uuid "d1"))
  (segment (start 100 0) (end 120 0) (width 0.25) (layer "F.Cu") (net 1) (uuid "t1"))
  (group "G1" (uuid "g1") (members "f1" "d1"))
)"#;
        let gplan = plan_generate_placement_rule_areas(
            &sexpr::parse(grp_board).unwrap(),
            20261031,
            GenerateRuleAreasKind::Groups,
            0.1,
            false,
            &HashMap::new(),
        )
        .unwrap();
        let gclip = sexpr::parse(&gplan.clip).unwrap();
        let gzone = gclip.all("zone").next().unwrap();
        assert_eq!(gzone.get("hatch").map(|h| h.arg(0)).as_deref(), Some("none"));
        let gbb = zone_polygon_bbox(gzone).unwrap();
        assert!(gbb[2] > 31.0 && gbb[2] < 50.0, "expected grouped drawing included and ungrouped track excluded: {gbb:?}");

        // Empty-footprint group (only gr_text) with an existing placement area must NEVER delete
        // its existing area when replace_existing = true, whether alone or beside a valid group H,
        // and both H (Group) and its enclosing Sheet must include H's gr_line + gr_text bounds.
        let empty_grp_board = r#"(kicad_pcb
  (version 20261031)
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "")
  (gr_text "Art" (at 5 5) (layer "F.SilkS") (uuid "gt1"))
  (group "G" (uuid "gg1") (members "gt1"))
  (zone (net 0) (net_name "") (layer "F.Cu") (uuid "old-g") (name "auto-placement-area-G")
    (placement (enabled yes) (group "G"))
    (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10) (xy 0 10))))
)"#;
        let mut bounds_gt = HashMap::new();
        bounds_gt.insert("gt1".into(), [4.0, 4.0, 8.0, 8.0]);
        assert!(plan_generate_placement_rule_areas(
            &sexpr::parse(empty_grp_board).unwrap(),
            20261031,
            GenerateRuleAreasKind::Groups,
            0.5,
            true,
            &bounds_gt,
        )
        .is_err());

        let mixed_grp_board = r#"(kicad_pcb
  (version 20261031)
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "")
  (gr_text "Art" (at 5 5) (layer "F.SilkS") (uuid "gt1"))
  (group "G" (uuid "gg1") (members "gt1"))
  (zone (net 0) (net_name "") (layer "F.Cu") (uuid "old-g") (name "auto-placement-area-G")
    (placement (enabled yes) (group "G"))
    (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10) (xy 0 10))))
  (footprint "R:R_0603" (layer "F.Cu") (at 2 2) (uuid "fh1") (path "/h/1") (sheetname "ChH"))
  (gr_line (start 2 10) (end 4 11) (stroke (width 0.2) (type solid)) (layer "F.SilkS") (uuid "hl1"))
  (gr_text "Label" (at 2 20) (layer "F.SilkS") (uuid "ht1"))
  (group "H" (uuid "gh1") (members "fh1" "hl1" "ht1"))
)"#;
        let mut bounds_gh = HashMap::new();
        bounds_gh.insert("gt1".into(), [4.0, 4.0, 8.0, 8.0]);
        bounds_gh.insert("hl1".into(), [1.9, 9.9, 4.1, 11.1]);
        bounds_gh.insert("ht1".into(), [1.0, 19.0, 6.0, 21.0]);
        let mixed_parsed = sexpr::parse(mixed_grp_board).unwrap();
        let h_plan = plan_generate_placement_rule_areas(
            &mixed_parsed,
            20261031,
            GenerateRuleAreasKind::Groups,
            0.5,
            true,
            &bounds_gh,
        )
        .unwrap();
        assert_eq!(h_plan.generated_names, vec!["auto-placement-area-H"]);
        assert!(h_plan.replace_uuids.is_empty(), "must preserve old-g: {:?}", h_plan.replace_uuids);
        let h_clip = sexpr::parse(&h_plan.clip).unwrap();
        let h_bb = zone_polygon_bbox(h_clip.all("zone").next().unwrap()).unwrap();
        assert!(h_bb[3] >= 21.49, "expected H group area to include gr_text to y=21+0.5: {h_bb:?}");

        let s_plan = plan_generate_placement_rule_areas(
            &mixed_parsed,
            20261031,
            GenerateRuleAreasKind::Sheets,
            0.5,
            false,
            &bounds_gh,
        )
        .unwrap();
        let s_clip = sexpr::parse(&s_plan.clip).unwrap();
        let s_bb = zone_polygon_bbox(s_clip.all("zone").next().unwrap()).unwrap();
        assert!(s_bb[3] >= 21.49, "expected Sheet ChH area to include ancestor group H gr_text: {s_bb:?}");

        // Unnamed ancestor group ("") still includes grouped drawing/text for Sheet & Class,
        // and sibling member footprints from another sheet are included in outline geometry only
        // (without adding their private-net ungrouped tracks).
        let unnamed_grp_board = r#"(kicad_pcb
  (version 20261031)
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "") (net 1 "N1") (net 2 "N2")
  (footprint "R:R_0603" (layer "F.Cu") (at 10 10) (uuid "fu1") (path "/c1/1") (sheetname "Ch1")
    (component_classes (class "Amp"))
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "N1")))
  (footprint "R:R_0603" (layer "F.Cu") (at 50 50) (uuid "fu2") (path "/c2/1") (sheetname "Ch2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 2 "N2")))
  (gr_line (start 10 10) (end 21 10) (stroke (width 0.2) (type solid)) (layer "F.SilkS") (uuid "ul1"))
  (segment (start 120 120) (end 130 120) (width 0.25) (layer "F.Cu") (net 2) (uuid "ut2"))
  (group "" (uuid "ug1") (members "fu1" "fu2" "ul1"))
)"#;
        let unnamed_parsed = sexpr::parse(unnamed_grp_board).unwrap();
        let u_sheet = plan_generate_placement_rule_areas(
            &unnamed_parsed,
            20261031,
            GenerateRuleAreasKind::Sheets,
            0.1,
            false,
            &HashMap::new(),
        )
        .unwrap();
        let u_sclip = sexpr::parse(&u_sheet.clip).unwrap();
        let ch1_zone = u_sclip
            .all("zone")
            .find(|z| z.get("name").map(|n| n.arg(0)).as_deref() == Some("auto-placement-area-Ch1"))
            .unwrap();
        let ch1_bb = zone_polygon_bbox(ch1_zone).unwrap();
        assert!(ch1_bb[2] >= 50.5 && ch1_bb[3] >= 50.5, "expected sibling member fp in unnamed group included: {ch1_bb:?}");
        assert!(ch1_bb[2] < 100.0, "expected Ch2 ungrouped private track excluded from Ch1: {ch1_bb:?}");
        let u_class = plan_generate_placement_rule_areas(
            &unnamed_parsed,
            20261031,
            GenerateRuleAreasKind::Classes,
            0.1,
            false,
            &HashMap::new(),
        )
        .unwrap();
        let u_cclip = sexpr::parse(&u_class.clip).unwrap();
        let cls_bb = zone_polygon_bbox(u_cclip.all("zone").next().unwrap()).unwrap();
        assert!(cls_bb[2] >= 50.5 && cls_bb[3] >= 50.5, "expected Class Amp to include unnamed group members: {cls_bb:?}");

        // Partial placement status reports "placed 19 of 26 matched footprints" when copy_placement is true.
        let partial = ReplicateSummary {
            source: "CH4".into(),
            all_succeeded: true,
            succeeded_count: 1,
            failed_count: 0,
            results: vec![TargetSummary {
                target: "CH1".into(),
                ok: true,
                matched_count: 26,
                footprints_moved: 19,
                ..Default::default()
            }],
        };
        let p_status = partial.format_status_with(true).unwrap();
        assert!(p_status.contains("placed 19 of 26 matched footprints"), "got: {p_status}");
        let no_place_status = partial.format_status_with(false).unwrap();
        assert!(!no_place_status.contains("placed 19 of 26"), "got: {no_place_status}");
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

    #[test]
    fn expand_to_matching_and_largest_topology_handles_sheets_flat_groups_and_unmatched() {
        // Hierarchical 2-channel board: R1-R2-R3 chain in /s1/ mirrored by R4-R5-R6 in /s2/,
        // plus an unrelated R7 on the root sheet.
        let hier = r#"(kicad_pcb
  (version 20261031)
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "") (net 1 "S1_A") (net 2 "S1_B") (net 3 "S2_A") (net 4 "S2_B") (net 5 "GND")
  (footprint "R:R_0603" (layer "F.Cu") (at 0 0) (uuid "r1") (path "/s1/u1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "S1_A"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net 5 "GND")))
  (footprint "R:R_0603" (layer "F.Cu") (at 10 0) (uuid "r2") (path "/s1/u2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "S1_A"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net 2 "S1_B")))
  (footprint "C:C_0603" (layer "F.Cu") (at 20 0) (uuid "r3") (path "/s1/u3")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 2 "S1_B"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net 5 "GND")))
  (footprint "R:R_0603" (layer "F.Cu") (at 0 30) (uuid "r4") (path "/s2/u1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 3 "S2_A"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net 5 "GND")))
  (footprint "R:R_0603" (layer "F.Cu") (at 10 30) (uuid "r5") (path "/s2/u2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 3 "S2_A"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net 4 "S2_B")))
  (footprint "C:C_0603" (layer "F.Cu") (at 20 30) (uuid "r6") (path "/s2/u3")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 4 "S2_B"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net 5 "GND")))
  (footprint "L:L_0805" (layer "F.Cu") (at 50 0) (uuid "r7") (path "/u7")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 5 "GND")))
  (group "SeedGrp" (uuid "sg1") (members "r1"))
)"#;
        let hp = sexpr::parse(hier).unwrap();
        // Empty selection refused.
        assert!(plan_expand_to_matching_topology(&hp, &[], false).is_err());
        // Unique part with no twin refused.
        assert!(plan_expand_to_matching_topology(&hp, &["r7".into()], true).is_err());
        // Largest from r1 (and via group SeedGrp) selects the whole /s1/ sheet {r1, r2, r3}.
        let largest_s1 = plan_expand_to_matching_topology(&hp, &["r1".into()], true).unwrap();
        assert_eq!(largest_s1, vec!["r1", "r2", "r3"]);
        let via_grp = plan_expand_to_matching_topology(&hp, &["sg1".into()], true).unwrap();
        assert_eq!(via_grp, vec!["r1", "r2", "r3"]);

        // Flat (non-hierarchical) board: single step from f1 grows to {f1, f2} (1 hop),
        // while largest grows to full {f1, f2, f3}.
        let flat = r#"(kicad_pcb
  (version 20261031)
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "") (net 1 "A1") (net 2 "A2") (net 3 "B1") (net 4 "B2") (net 5 "GND") (net 6 "OUT1") (net 7 "OUT2")
  (footprint "R:R_0603" (layer "F.Cu") (at 0 0) (uuid "f1") (path "/f1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "A1"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net 5 "GND")))
  (footprint "R:R_0603" (layer "F.Cu") (at 10 0) (uuid "f2") (path "/f2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "A1"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net 2 "A2")))
  (footprint "C:C_0603" (layer "F.Cu") (at 20 0) (uuid "f3") (path "/f3")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 2 "A2"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net 6 "OUT1")))
  (footprint "R:R_0603" (layer "F.Cu") (at 0 30) (uuid "g1") (path "/g1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 3 "B1"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net 5 "GND")))
  (footprint "R:R_0603" (layer "F.Cu") (at 10 30) (uuid "g2") (path "/g2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 3 "B1"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net 4 "B2")))
  (footprint "C:C_0603" (layer "F.Cu") (at 20 30) (uuid "g3") (path "/g3")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 4 "B2"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net 7 "OUT2")))
)"#;
        let fp = sexpr::parse(flat).unwrap();
        let step1 = plan_expand_to_matching_topology(&fp, &["f1".into()], false).unwrap();
        assert_eq!(step1, vec!["f1", "f2"]);
        let full = plan_expand_to_matching_topology(&fp, &["f1".into()], true).unwrap();
        assert_eq!(full, vec!["f1", "f2", "f3"]);

        // Quoted `(net "0")` is a real net on named-net boards (`>= 20251028`), unlike legacy `(net 0)`,
        // and mixed-case KIID paths match case-insensitively.
        let net_zero = r#"(kicad_pcb
  (version 20261031)
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "") (net 1 "0") (net 2 "A")
  (footprint "R:R_0603" (layer "F.Cu") (at 0 0) (uuid "z1") (path "/AA/u1") (sheetname "Ch1")
    (property "Reference" "R1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "0")))
  (footprint "C:C_0603" (layer "F.Cu") (at 10 0) (uuid "z2") (path "/aa/u2") (sheetname "Ch1")
    (property "Reference" "C1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "0")))
  (footprint "R:R_0603" (layer "F.Cu") (at 0 20) (uuid "z3") (path "/BB/U1") (sheetname "Ch2")
    (property "Reference" "R2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "A")))
  (footprint "C:C_0603" (layer "F.Cu") (at 10 20) (uuid "z4") (path "/bb/U2") (sheetname "Ch2")
    (property "Reference" "C2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "A")))
  (segment (start 0 0) (end 15 0) (width 0.25) (layer "F.Cu") (net "0") (uuid "tz0"))
)"#;
        let zp = sexpr::parse(net_zero).unwrap();
        assert_eq!(
            plan_expand_to_matching_topology(&zp, &["z1".into()], false).unwrap(),
            vec!["z1", "z2"]
        );
        assert_eq!(
            plan_expand_to_matching_topology(&zp, &["z1".into()], true).unwrap(),
            vec!["z1", "z2"]
        );
        // Generate Placement Rule Areas also includes the local track on `(net "0")` (x=15).
        let z_gen = plan_generate_placement_rule_areas(
            &zp,
            20261031,
            GenerateRuleAreasKind::Sheets,
            0.1,
            false,
            &HashMap::new(),
        )
        .unwrap();
        let z_clip = sexpr::parse(&z_gen.clip).unwrap();
        let z_ch1 = z_clip
            .all("zone")
            .find(|z| z.get("name").map(|n| n.arg(0)).as_deref() == Some("auto-placement-area-Ch1"))
            .unwrap();
        let z_bb = zone_polygon_bbox(z_ch1).unwrap();
        assert!(z_bb[2] >= 15.1, "expected local track on quoted net \"0\" included: {z_bb:?}");

        // Flat board with ONLY two copies (no extra external GND parts) and reversed resistor order
        // shared GND has >=2 pads in both copies
        // so it is recognized as a rail, and U1+R1+R2+C1 grows to include D1.
        let rail_swap = r#"(kicad_pcb
  (version 20261031)
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "") (net 1 "A") (net 2 "C") (net 3 "OUT1") (net 4 "A2") (net 5 "C2") (net 6 "OUT2") (net 7 "GND")
  (footprint "U:SOIC8" (layer "F.Cu") (at 0 0) (uuid "u1") (path "/u1") (property "Reference" "U1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "A"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "C")))
  (footprint "R:R_0603" (layer "F.Cu") (at 5 0) (uuid "r1") (path "/r1") (property "Reference" "R1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "A"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "GND")))
  (footprint "R:R_0603" (layer "F.Cu") (at 10 0) (uuid "r2") (path "/r2") (property "Reference" "R2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "A"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "OUT1")))
  (footprint "C:C_0603" (layer "F.Cu") (at 15 0) (uuid "c1") (path "/c1") (property "Reference" "C1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "C"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "GND")))
  (footprint "D:SOD123" (layer "F.Cu") (at 20 0) (uuid "d1") (path "/d1") (property "Reference" "D1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "OUT1"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "GND")))
  (footprint "U:SOIC8" (layer "F.Cu") (at 0 30) (uuid "u2") (path "/u2") (property "Reference" "U2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "A2"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "C2")))
  (footprint "R:R_0603" (layer "F.Cu") (at 10 30) (uuid "r4") (path "/r4") (property "Reference" "R4")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "A2"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "OUT2")))
  (footprint "R:R_0603" (layer "F.Cu") (at 5 30) (uuid "r3") (path "/r3") (property "Reference" "R3")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "A2"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "GND")))
  (footprint "C:C_0603" (layer "F.Cu") (at 15 30) (uuid "c2") (path "/c2") (property "Reference" "C2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "C2"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "GND")))
  (footprint "D:SOD123" (layer "F.Cu") (at 20 30) (uuid "d2") (path "/d2") (property "Reference" "D2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "OUT2"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "GND")))
)"#;
        let rsp = sexpr::parse(rail_swap).unwrap();
        let expanded = plan_expand_to_matching_topology(&rsp, &["u1".into()], true).unwrap();
        assert_eq!(expanded, vec!["u1", "r1", "r2", "c1", "d1"]);
        let from_4 = plan_expand_to_matching_topology(
            &rsp,
            &["u1".into(), "r1".into(), "r2".into(), "c1".into()],
            false,
        )
        .unwrap();
        assert_eq!(from_4, vec!["u1", "r1", "r2", "c1", "d1"]);

        // Rail pad (0 internal connections) must NOT match a pad connected to a channel resistor (1).
        let rail_vs_conn = r#"(kicad_pcb
  (version 20261031)
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "") (net 1 "S1") (net 2 "S2") (net 3 "S3") (net 4 "GND")
  (footprint "U:OPAMP" (layer "F.Cu") (at 0 0) (uuid "ic1") (path "/ic1") (property "Reference" "IC1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "S1"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "GND")))
  (footprint "R:R_0603" (layer "F.Cu") (at 5 0) (uuid "ra1") (path "/ra1") (property "Reference" "R1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "S1"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "GND")))
  (footprint "U:OPAMP" (layer "F.Cu") (at 0 20) (uuid "ic2") (path "/ic2") (property "Reference" "IC2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "S2"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "S3")))
  (footprint "R:R_0603" (layer "F.Cu") (at 5 20) (uuid "ra2") (path "/ra2") (property "Reference" "R2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "S2"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "S3")))
  (footprint "TP:TP" (layer "F.Cu") (at 30 0) (uuid "tp1") (path "/tp1") (property "Reference" "TP1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "GND")))
  (footprint "TP:TP" (layer "F.Cu") (at 35 0) (uuid "tp2") (path "/tp2") (property "Reference" "TP2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "GND")))
)"#;
        let rvc = sexpr::parse(rail_vs_conn).unwrap();
        assert!(plan_expand_to_matching_topology(&rvc, &["ic1".into()], false).is_err());

        // Directional one-way net consistency:
        // U1 pins 2,3 on distinct single-pad nets (N1, N2), U2 pins 2,3 unconnected:
        // from U1 or C1 -> [u1, c1], from U2 or C2 -> refused.
        let one_way = r#"(kicad_pcb
  (version 20261031)
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "") (net 1 "P1") (net 2 "P2") (net 3 "N1") (net 4 "N2")
  (footprint "U:SOIC8" (layer "F.Cu") (at 0 0) (uuid "ou1") (path "/ou1") (property "Reference" "U1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "P1"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "N1"))
    (pad "3" smd rect (at 2 0) (size 1 1) (layers "F.Cu") (net "N2")))
  (footprint "C:C_0603" (layer "F.Cu") (at 5 0) (uuid "oc1") (path "/oc1") (property "Reference" "C1")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "P1")))
  (footprint "U:SOIC8" (layer "F.Cu") (at 0 20) (uuid "ou2") (path "/ou2") (property "Reference" "U2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "P2"))
    (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu"))
    (pad "3" smd rect (at 2 0) (size 1 1) (layers "F.Cu")))
  (footprint "C:C_0603" (layer "F.Cu") (at 5 20) (uuid "oc2") (path "/oc2") (property "Reference" "C2")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "P2")))
)"#;
        let owp = sexpr::parse(one_way).unwrap();
        assert_eq!(
            plan_expand_to_matching_topology(&owp, &["ou1".into()], false).unwrap(),
            vec!["ou1", "oc1"]
        );
        assert_eq!(
            plan_expand_to_matching_topology(&owp, &["oc1".into()], true).unwrap(),
            vec!["ou1", "oc1"]
        );
        assert!(plan_expand_to_matching_topology(&owp, &["ou2".into()], false).is_err());
        assert!(plan_expand_to_matching_topology(&owp, &["oc2".into()], true).is_err());

        // Net order skips `net_chains` and preserves table/first-appearance order (207 before 1210).
        let ord_board = sexpr::parse(
            r#"(kicad_pcb (version 20241229) (net 0 "") (net 207 "A") (net 1210 "B") (net_chains (net_chain (members (net "ZZ")))))"#,
        )
        .unwrap();
        let ord = collect_board_net_order(&ord_board);
        assert!(ord.get("207") < ord.get("1210"));
        assert!(!ord.contains_key("ZZ"));

        // Routed track arc swept bbox uses true arc span (not full circle) + double half-width.
        let arc_sexpr = sexpr::parse(
            r#"(arc (start 100 90) (mid 101 100) (end 100 110) (width 0.3) (layer "F.Cu") (net "N1") (uuid "a1"))"#,
        )
        .unwrap();
        let abb = track_or_drawing_bbox(&arc_sexpr).unwrap();
        assert!((abb[0] - 99.7).abs() < 1e-6, "arc min_x should be ~99.7, not full circle: {abb:?}");
        assert!((abb[2] - 101.3).abs() < 1e-6, "arc max_x should be ~101.3: {abb:?}");

        // Per-channel tick selection + `plan_prune_existing_groups` (dissolving <2 remaining,
        // rewriting >=2 remaining, and leaving unrelated groups intact).
        let nested_board = sexpr::parse(
            r#"(kicad_pcb
  (version 20261031)
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "")
  (footprint "R:R_0603" (layer "F.Cu") (at 0 0) (uuid "nf1") (path "/t/c1/1") (sheetname "/TOP/CH1/"))
  (footprint "R:R_0603" (layer "F.Cu") (at 10 0) (uuid "nf2") (path "/t/c2/1") (sheetname "/TOP/CH2/"))
  (footprint "R:R_0603" (layer "F.Cu") (at 20 0) (uuid "nf3") (path "/other/1") (sheetname "/OTHER/"))
  (footprint "R:R_0603" (layer "F.Cu") (at 30 0) (uuid "nf4") (path "/other/2") (sheetname "/OTHER/"))
  (group "Small" (uuid "g_small") (members "nf1" "nf3"))
  (group "Big" (uuid "g_big") (members "nf2" "nf3" "nf4"))
)"#,
        )
        .unwrap();
        let cands = discover_generate_rule_area_candidates(&nested_board, 20261031);
        assert!(cands.iter().any(|c| c.kind == ChannelKind::Sheet && c.name == "/TOP/CH1/"));
        assert!(cands.iter().any(|c| c.kind == ChannelKind::Sheet && c.name == "/TOP/CH2/"));
        // Pick only /TOP/CH1/ (not /TOP/ or /TOP/CH2/).
        let sel_plan = plan_generate_placement_rule_areas_for_selection(
            &nested_board,
            20261031,
            &[(ChannelKind::Sheet, "/TOP/CH1/".into())],
            0.1,
            false,
            &HashMap::new(),
        )
        .unwrap();
        assert_eq!(sel_plan.generated_names, vec!["auto-placement-area-/TOP/CH1/"]);
        assert_eq!(sel_plan.generated_groups.len(), 1);
        assert_eq!(sel_plan.generated_groups[0].footprint_uuids, vec!["nf1"]);
        // Pruning nf1 + nf2 dissolves Small (1 left: nf3) and rewrites Big (2 left: nf3, nf4).
        let (ungroup, rewrite) = plan_prune_existing_groups(
            &nested_board,
            &HashSet::from(["nf1".to_string(), "nf2".to_string()]),
            &HashSet::new(),
        );
        assert_eq!(ungroup, vec!["g_small"]);
        assert_eq!(rewrite.len(), 1);
        assert_eq!(rewrite[0].get("uuid").map(|u| u.arg(0)).as_deref(), Some("g_big"));
        let kept_m = rewrite[0].get("members").unwrap();
        assert_eq!(kept_m.items().len(), 3); // "members", "nf3", "nf4"

        // End-to-end nested-group prune + DesignBlockCreate with a locked footprint:
        // Outer P={Inner I, a(locked), x, y}, Inner I={b, z}. Grouping {zone, a, b} must:
        // - dissolve I (leaving z loose) and keep P={x, y} with NO dead ID for I,
        // - create an UNLOCKED unnamed group containing {zone, a, b},
        // - undo cleanly in one step.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("group_items_nested.kicad_pcb");
        let ua = "22222222-2222-4222-8222-222222222201";
        let ub = "22222222-2222-4222-8222-222222222202";
        let ux = "22222222-2222-4222-8222-222222222203";
        let uy = "22222222-2222-4222-8222-222222222204";
        let uz = "22222222-2222-4222-8222-222222222205";
        let ui = "22222222-2222-4222-8222-222222222210";
        let up = "22222222-2222-4222-8222-222222222211";
        let src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (footprint "R:R_0603" (layer "F.Cu") (locked yes) (at 0 0) (uuid "{ua}") (path "/ch1/1") (sheetname "Ch1"))
  (footprint "R:R_0603" (layer "F.Cu") (at 10 0) (uuid "{ub}") (path "/ch1/2") (sheetname "Ch1"))
  (gr_line (start 20 0) (end 25 0) (stroke (width 0.2) (type solid)) (layer "F.SilkS") (uuid "{ux}"))
  (gr_line (start 20 5) (end 25 5) (stroke (width 0.2) (type solid)) (layer "F.SilkS") (uuid "{uy}"))
  (gr_line (start 20 10) (end 25 10) (stroke (width 0.2) (type solid)) (layer "F.SilkS") (uuid "{uz}"))
  (group "Inner" (uuid "{ui}") (members "{ub}" "{uz}"))
  (group "Outer" (uuid "{up}") (members "{ui}" "{ua}" "{ux}" "{uy}"))
)
"#
        );
        std::fs::write(&path, &src).unwrap();
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let before = doc.text().unwrap();
        let board = sexpr::parse(&before).unwrap();
        let plan = plan_generate_placement_rule_areas_for_selection(
            &board,
            20261031,
            &[(ChannelKind::Sheet, "Ch1".into())],
            0.1,
            false,
            &HashMap::new(),
        )
        .unwrap();
        crate::engine::steps::together(|| -> Result<(), String> {
            let pasted = doc.apply(&Edit::Paste {
                text: plan.clip.clone(),
                from: [0.0, 0.0],
                to: [0.0, 0.0],
                numbers: None,
            })?;
            let zone_uuid = doc.uuid(pasted[0])?;
            let fp_set: HashSet<String> = plan.generated_groups[0].footprint_uuids.iter().cloned().collect();
            let cur_board = sexpr::parse(&doc.text()?).unwrap();
            let cur_groups = GroupHierarchy::from_board(&cur_board);
            let (ungroup_uuids, _) = plan_prune_existing_groups(&cur_board, &fp_set, &HashSet::new());
            for gu in ungroup_uuids {
                let parent_id = cur_groups.parent_of.get(&gu).and_then(|pu| doc.find(pu).ok());
                let gid = doc.find(&gu)?;
                doc.group_op(crate::engine::GroupOp::Ungroup(vec![gid], parent_id))?;
            }
            let mut members = vec![zone_uuid];
            members.extend(plan.generated_groups[0].footprint_uuids.iter().cloned());
            doc.group_op(crate::engine::GroupOp::DesignBlockCreate {
                name: String::new(),
                lib_id: String::new(),
                member_uuids: members,
            })?;
            Ok(())
        })
        .unwrap();
        let after = doc.text().unwrap();
        let parsed = sexpr::parse(&after).unwrap();
        assert!(parsed.all("group").all(|g| g.get("uuid").map(|u| u.arg(0)).as_deref() != Some(ui)), "Inner must dissolve");
        let outer = parsed.all("group").find(|g| g.get("uuid").map(|u| u.arg(0)).as_deref() == Some(up)).unwrap();
        let outer_m: Vec<String> = (1..outer.get("members").unwrap().items().len())
            .map(|i| outer.get("members").unwrap().arg(i - 1))
            .collect();
        assert_eq!(outer_m, vec![ux.to_string(), uy.to_string()], "Outer must keep only x, y with no dead Inner ID");
        let created = parsed.all("group").find(|g| g.get("uuid").map(|u| u.arg(0)).as_deref() != Some(up)).unwrap();
        assert!(created.get("locked").is_none(), "generated group must NOT inherit locked from footprint");
        // All inner ops share one `steps::together` step ID, so one pane Undo step restores `before`.
        let step = doc.history().last();
        assert!(step.is_some());
        while doc.history().last() == step {
            doc.undo().unwrap();
        }
        assert_eq!(doc.text().unwrap(), before);
    }
}
