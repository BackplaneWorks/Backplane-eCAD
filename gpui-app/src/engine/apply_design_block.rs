//! Apply Design Block Layout (`pcbnew.InteractiveDrawing.applyDesignBlockLayout`, Step 5b).
//!
//! Pure, selection-independent core (so Step 5c "Update PCB from Schematic" can call it directly
//! for newly added linked groups without touching selection).
//!
//! Reuses `append_board` for layer matching, format cutoffs (`fits_on`, `CONSTRAINED_SINCE`,
//! `zone_settings::fits`, `footprint_format::holds`/`lighten`, `grown::grown_with_names`),
//! calls `board.replicate_layout` in `design_block_mode: true` via `blood::dispatch`,
//! prunes orphan nets once at the end, and produces a minimal diff for one undo step.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;

use super::clipboard::append_board::{self, AppendBoardOptions};
use super::{R, board_edits, fill, footprint_format, placement, zone_settings};
use crate::editors::board_setup::grown;
use crate::editors::design_block_io::DesignBlockEntry;
use crate::editors::design_block_write::ContainerIndex;
use crate::editors::sexpr::{self, Sexpr, atom, list, quote};

/// Extract lowercase UUID string from a top-level board item S-expression.
fn item_uuid(node: &Sexpr) -> Option<String> {
    board_edits::identity(node).map(|u| u.arg(0).to_lowercase())
}

/// One target group for Apply Design Block Layout (always identified by UUID, never by name).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyGroupTarget {
    pub group_uuid: String,
    pub group_name: String,
    pub lib_id: String,
}

/// Per-group failure recorded while remaining groups continue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyGroupFailure {
    pub group_uuid: String,
    pub group_name: String,
    pub reason: String,
}

/// Minimal diff between the pre-apply board and the post-apply board, for a single undo commit.
/// Unrelated items (including unsaved edits) never appear in `delete_ids` or `put_items`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ApplyBoardDiff {
    pub put_sections: Vec<Sexpr>,
    pub delete_ids: Vec<String>,
    pub put_items: Vec<(String, Sexpr)>,
}

impl ApplyBoardDiff {
    pub fn is_empty(&self) -> bool {
        self.put_sections.is_empty() && self.delete_ids.is_empty() && self.put_items.is_empty()
    }
}

/// Result of applying design block layouts to one or more target groups.
#[derive(Clone, Debug)]
pub struct ApplyDesignBlockOutcome {
    pub applied: usize,
    pub total: usize,
    pub failures: Vec<ApplyGroupFailure>,
    pub netless_copper_placed: bool,
    pub diff: ApplyBoardDiff,
    #[allow(dead_code)]
    pub final_board_text: String,
}

const TRACKED_SECTIONS: &[&str] = &[
    "general",
    "layers",
    "setup",
    "embedded_fonts",
    "embedded_files",
    "net_chains",
    "variants",
];

/// Collect selected `(group ...)` targets for Apply Design Block Layout:
/// - Explicit group UUIDs in `selected_uuids` are always included.
/// - Remaining leaf UUIDs are matched to outermost non-forbidden groups whose leaf set is
///   contained in the selection (sharing `ContainerIndex` with Steps 4b/5a).
/// - Linked groups go into the returned `Vec<ApplyGroupTarget>` (in board/selection order,
///   deduplicated by lowercase UUID); unlinked selected groups increment `skipped_no_link`.
///   Loose non-group items do NOT increment `skipped_no_link` (matching KiCad 17.4).
pub fn collect_selected_groups_for_apply(
    board_text: &str,
    selected_uuids: &[String],
    entered_group_uuid: Option<&str>,
) -> R<(Vec<ApplyGroupTarget>, usize)> {
    if selected_uuids.is_empty() {
        return Ok((vec![], 0));
    }
    let root = sexpr::parse(board_text)
        .map_err(|e| format!("Cannot parse board S-expression: {e}"))?;
    let cidx = ContainerIndex::build(root.items().iter().skip(1), entered_group_uuid);

    let mut chosen_uuids: Vec<String> = vec![];
    let mut chosen_set: HashSet<String> = HashSet::new();
    let mut non_group_sel: Vec<String> = vec![];

    for raw in selected_uuids {
        let low = raw.to_lowercase();
        if let Some((_node, is_gen)) = cidx.containers.get(&low) {
            if !*is_gen && chosen_set.insert(low.clone()) {
                chosen_uuids.push(low);
            }
        } else {
            non_group_sel.push(low);
        }
    }

    if !non_group_sel.is_empty()
        && let Ok(sel_leaves) = cidx.expand_to_leaves(&non_group_sel)
        && !sel_leaves.is_empty()
    {
        // Find all non-forbidden non-generator groups whose non-empty leaf set is a subset of
        // `sel_leaves`, then keep the outermost ones (not strictly contained in another match).
        let mut covered: Vec<(&String, &HashSet<String>)> = cidx
            .containers
            .iter()
            .filter(|(u, (_, is_gen))| !*is_gen && !cidx.forbidden.contains(*u))
            .filter_map(|(u, _)| {
                let leaves = cidx.leaves_by_group.get(u)?;
                (!leaves.is_empty() && leaves.is_subset(&sel_leaves)).then_some((u, leaves))
            })
            .collect();
        covered.sort_by(|a, b| a.0.cmp(b.0));

        // Preserve board document order for deterministic multi-group apply.
        let covered_map: HashMap<&str, &HashSet<String>> =
            covered.iter().map(|(u, l)| (u.as_str(), *l)).collect();
        for node in root.items().iter().skip(1) {
            if node.key() != "group" {
                continue;
            }
            let Some(u) = node.get("uuid").map(|n| n.arg(0).to_lowercase()) else {
                continue;
            };
            let Some(my_leaves) = covered_map.get(u.as_str()) else {
                continue;
            };
            let dominated = covered.iter().any(|(other_u, other_leaves)| {
                other_u.as_str() != u.as_str()
                    && my_leaves.is_subset(other_leaves)
                    && (other_leaves.len() > my_leaves.len()
                        || cidx.ancestors(&u).contains(*other_u))
            });
            if !dominated && chosen_set.insert(u.clone()) {
                chosen_uuids.push(u);
            }
        }
    }

    // If both an outer group and a nested descendant group are selected, keep only the outer
    // group (matching KiCad 17.4's selection invariant where a group and its child group cannot
    // both be targeted simultaneously).
    chosen_uuids.retain(|u| !cidx.ancestors(u).iter().any(|anc| chosen_set.contains(anc)));

    let mut linked = vec![];
    let mut skipped_no_link = 0usize;
    for u in chosen_uuids {
        let Some((node, is_gen)) = cidx.containers.get(&u) else {
            continue;
        };
        if *is_gen {
            continue;
        }
        let name = node.arg(0);
        let lib_id = node.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
        if lib_id.trim().is_empty() {
            skipped_no_link += 1;
        } else {
            linked.push(ApplyGroupTarget {
                group_uuid: u,
                group_name: name,
                lib_id,
            });
        }
    }
    Ok((linked, skipped_no_link))
}

/// Collect newly added linked board groups from the freshly updated board text in
/// `added_group_uuids` creation order (Step 5c Part B, `dialog_update_pcb.cpp:119-129`).
/// Unlike Step 5b's selection collector, nested inner linked groups are NOT dropped: every
/// newly added group with a non-empty `lib_id` is applied in creation order.
pub fn collect_added_groups_for_apply(
    board_text: &str,
    added_group_uuids: &[String],
) -> R<Vec<ApplyGroupTarget>> {
    let root = sexpr::parse(board_text)
        .map_err(|e| format!("Cannot parse board S-expression: {e}"))?;
    let mut by_uuid: HashMap<String, (String, String)> = HashMap::new();
    for node in root.items().iter().skip(1) {
        if node.key() == "group"
            && let Some(u) = item_uuid(node)
        {
            let name = node.arg(0);
            let lib_id = node.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
            by_uuid.insert(u, (name, lib_id));
        }
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw_u in added_group_uuids {
        let u = raw_u.to_lowercase();
        if !seen.insert(u.clone()) {
            continue;
        }
        if let Some((name, lib_id)) = by_uuid.get(&u)
            && !lib_id.trim().is_empty()
        {
            out.push(ApplyGroupTarget {
                group_uuid: u,
                group_name: name.clone(),
                lib_id: lib_id.clone(),
            });
        }
    }
    Ok(out)
}

/// True if any group in `group_uuids` or any recursive member inside it has `(locked yes)`.
/// Matches KiCad 17.4 `ApplyDesignBlockLayout` (`pcb_control.cpp:1545-1575`), which checks ALL
/// selected linked groups before doing any work.
pub fn any_group_has_locked_item(board_text: &str, group_uuids: &[String]) -> R<bool> {
    let root = sexpr::parse(board_text)
        .map_err(|e| format!("Cannot parse board S-expression: {e}"))?;
    Ok(any_group_has_locked_item_in_root(&root, group_uuids))
}

fn any_group_has_locked_item_in_root(root: &Sexpr, group_uuids: &[String]) -> bool {
    let mut by_uuid: HashMap<String, &Sexpr> = HashMap::new();
    for node in root.items().iter().skip(1) {
        if let Some(u) = item_uuid(node) {
            by_uuid.insert(u, node);
        }
    }
    let mut stack: Vec<String> = group_uuids.iter().map(|u| u.to_lowercase()).collect();
    let mut visited: HashSet<String> = HashSet::new();
    while let Some(u) = stack.pop() {
        if !visited.insert(u.clone()) {
            continue;
        }
        let Some(node) = by_uuid.get(&u) else {
            continue;
        };
        if node.flag("locked") {
            return true;
        }
        if matches!(node.key(), "group" | "generated")
            && let Some(members) = node.get("members")
        {
            for i in 1..members.items().len() {
                let m = members.arg(i - 1).to_lowercase();
                if !m.is_empty() {
                    stack.push(m);
                }
            }
        }
    }
    false
}

/// Collect all net names referenced anywhere in `root` (both `(net N "name")` headers and item nets).
fn collect_board_net_names(root: &Sexpr) -> (HashMap<String, String>, HashSet<String>) {
    let mut code_to_name: HashMap<String, String> = HashMap::new();
    let mut names: HashSet<String> = HashSet::new();
    for c in root.items().iter().skip(1) {
        if c.key() == "net" && c.items().len() >= 3 {
            let code = c.arg(0);
            let name = c.arg(1);
            code_to_name.insert(code, name.clone());
            if !name.is_empty() {
                names.insert(name);
            }
        }
    }
    fn walk(n: &Sexpr, code_to_name: &HashMap<String, String>, names: &mut HashSet<String>) {
        if n.key() == "net" && n.items().len() >= 2 {
            let raw = n.arg(0);
            let resolved = if n.items().len() >= 3 {
                n.arg(1)
            } else {
                code_to_name.get(&raw).cloned().unwrap_or(raw)
            };
            if !resolved.is_empty() && resolved != "0" {
                names.insert(resolved);
            }
            return;
        }
        if n.key() == "net_name" && n.items().len() >= 2 {
            let s = n.arg(0);
            if !s.is_empty() {
                names.insert(s);
            }
            return;
        }
        for c in n.items().iter().skip(1) {
            walk(c, code_to_name, names);
        }
    }
    for c in root.items().iter().skip(1) {
        if c.key() != "net" {
            walk(c, &code_to_name, &mut names);
        }
    }
    (code_to_name, names)
}

/// Collect all net names referenced by connected items (pads, tracks, arcs, vias, zones, copper
/// graphics) in `root`.
fn collect_used_net_names(root: &Sexpr, code_to_name: &HashMap<String, String>) -> HashSet<String> {
    let mut used: HashSet<String> = HashSet::new();
    fn walk(n: &Sexpr, code_to_name: &HashMap<String, String>, used: &mut HashSet<String>) {
        if n.key() == "net" && n.items().len() >= 2 {
            let raw = n.arg(0);
            let resolved = if n.items().len() >= 3 {
                n.arg(1)
            } else {
                code_to_name.get(&raw).cloned().unwrap_or(raw)
            };
            if !resolved.is_empty() && resolved != "0" {
                used.insert(resolved);
            }
            return;
        }
        if n.key() == "net_name" && n.items().len() >= 2 {
            let s = n.arg(0);
            if !s.is_empty() {
                used.insert(s);
            }
            return;
        }
        for c in n.items().iter().skip(1) {
            walk(c, code_to_name, used);
        }
    }
    for c in root.items().iter().skip(1) {
        if c.key() != "net" {
            walk(c, code_to_name, &mut used);
        }
    }
    used
}

/// Remove top-level `(net N "name")` declarations unused by any item on the board (`PruneOrphanNets`).
/// Keeps `(net 0 "")`.
pub fn prune_orphan_nets(root: &mut Sexpr) {
    let (code_to_name, _) = collect_board_net_names(root);
    let used = collect_used_net_names(root, &code_to_name);
    if let Sexpr::List(children) = root {
        children.retain(|c| {
            if c.key() != "net" || c.items().len() < 3 {
                return true;
            }
            let code = c.arg(0);
            let name = c.arg(1);
            code == "0" || name.is_empty() || used.contains(&name)
        });
    }
}

fn is_auto_net_name(name: &str) -> bool {
    name.starts_with("Net-(") || name.starts_with("unconnected-")
}

/// Rewrite nets on appended block items:
/// - Auto-generated nets (`Net-(...)`, `unconnected-...`) are isolated to fresh `__dbapply_<n>`
///   names (matching KiCad 17.4 `MULTICHANNEL_TOOL::IsolateDesignBlockAutoNets`) and added to
///   `temporary_nets`.
/// - Any other net not already present on the target board (`existing_nets`) is also added to
///   `temporary_nets` (matching `pcb_control.cpp:1772-1776`).
fn isolate_block_nets(
    items: &mut [Sexpr],
    existing_nets: &HashSet<String>,
) -> Vec<String> {
    let mut auto_remap: HashMap<String, String> = HashMap::new();
    let mut temp_nets: Vec<String> = vec![];
    let mut temp_set: HashSet<String> = HashSet::new();
    let mut used_names: HashSet<String> = existing_nets.clone();
    let mut counter: usize = 0;

    let mut resolve_net = |name: &str| -> String {
        if name.is_empty() || name == "0" {
            return String::new();
        }
        if is_auto_net_name(name) {
            if let Some(mapped) = auto_remap.get(name) {
                return mapped.clone();
            }
            let mut fresh = format!("__dbapply_{counter}");
            counter += 1;
            while used_names.contains(&fresh) {
                fresh = format!("__dbapply_{counter}");
                counter += 1;
            }
            used_names.insert(fresh.clone());
            auto_remap.insert(name.to_string(), fresh.clone());
            if temp_set.insert(fresh.clone()) {
                temp_nets.push(fresh.clone());
            }
            fresh
        } else {
            if !existing_nets.contains(name) && temp_set.insert(name.to_string()) {
                temp_nets.push(name.to_string());
            }
            name.to_string()
        }
    };

    fn rewrite(node: &mut Sexpr, resolve: &mut impl FnMut(&str) -> String) {
        if node.key() == "net" && node.items().len() >= 2 {
            let name = if node.items().len() >= 3 {
                node.arg(1)
            } else {
                node.arg(0)
            };
            let mapped = resolve(&name);
            *node = list("net", [quote(&mapped)]);
            return;
        }
        if node.key() == "net_name" && node.items().len() >= 2 {
            let name = node.arg(0);
            let mapped = resolve(&name);
            *node = list("net_name", [quote(&mapped)]);
            return;
        }
        if let Sexpr::List(children) = node {
            for c in children.iter_mut().skip(1) {
                rewrite(c, resolve);
            }
        }
    }

    for item in items.iter_mut() {
        rewrite(item, &mut resolve_net);
    }
    temp_nets
}

/// Assign fresh UUIDs to every appended block item (and rewrite internal `(members ...)`
/// references inside block groups/generators). Returns the list of top-level item UUIDs.
fn renew_block_uuids(items: &mut [Sexpr]) -> Vec<String> {
    let mut map: HashMap<String, String> = HashMap::new();
    let mut fresh_for = |old: &str| -> String {
        let key = old.to_lowercase();
        if let Some(u) = map.get(&key) {
            return u.clone();
        }
        let u = placement::fresh().arg(0);
        map.insert(key, u.clone());
        u
    };

    for item in items.iter() {
        if let Some(u) = item_uuid(item) {
            let _ = fresh_for(&u);
        }
    }

    fn rewrite(node: &mut Sexpr, fresh_for: &mut impl FnMut(&str) -> String) {
        if node.key() == "uuid" && node.items().len() >= 2 {
            let old = node.arg(0);
            let u = fresh_for(&old);
            *node = list("uuid", [quote(&u)]);
            return;
        }
        if node.key() == "members"
            && let Sexpr::List(children) = node
        {
            for c in children.iter_mut().skip(1) {
                let old = c.arg(0);
                let u = if old.is_empty() {
                    fresh_for(&c.text())
                } else {
                    fresh_for(&old)
                };
                *c = quote(&u);
            }
            return;
        }
        if let Sexpr::List(children) = node {
            for c in children.iter_mut().skip(1) {
                rewrite(c, fresh_for);
            }
        }
    }

    let mut top_ids = vec![];
    for item in items.iter_mut() {
        rewrite(item, &mut fresh_for);
        if let Some(u) = item_uuid(item) {
            top_ids.push(u);
        }
    }
    top_ids
}

/// True if `item` is a connected copper item (track/arc/via/copper zone/copper drawing).
fn is_connected_copper_item(item: &Sexpr) -> bool {
    match item.key() {
        "segment" | "arc" | "via" => true,
        "zone" => item.get("keepout").is_none(),
        k if k.starts_with("gr_") => {
            item.get("layer")
                .is_some_and(|l| l.arg(0).ends_with(".Cu"))
        }
        _ => false,
    }
}

/// Replace or insert a top-level section in `root`.
fn upsert_section(root: &mut Sexpr, section: Sexpr) {
    let key = section.key().to_string();
    if let Sexpr::List(children) = root {
        if let Some(pos) = children.iter().position(|c| c.key() == key) {
            children[pos] = section;
        } else {
            // Insert before the first item with a UUID (or at the end).
            let pos = children
                .iter()
                .enumerate()
                .skip(1)
                .find(|(_, c)| board_edits::identity(c).is_some())
                .map(|(i, _)| i)
                .unwrap_or(children.len());
            children.insert(pos, section);
        }
    }
}

/// Compute the minimal diff between `initial` and `final_root`.
/// Unrelated items whose S-expression is unchanged never appear in `delete_ids` or `put_items`.
pub fn diff_boards(initial: &Sexpr, final_root: &Sexpr) -> ApplyBoardDiff {
    let mut diff = ApplyBoardDiff::default();

    for &sec in TRACKED_SECTIONS {
        let before = initial.get(sec);
        let after = final_root.get(sec);
        if let Some(after_node) = after
            && before != Some(after_node)
        {
            diff.put_sections.push(after_node.clone());
        }
    }

    let mut before_items: HashMap<String, &Sexpr> = HashMap::new();
    for c in initial.items().iter().skip(1) {
        if let Some(u) = item_uuid(c) {
            before_items.insert(u, c);
        }
    }

    let mut after_seen: HashSet<String> = HashSet::new();
    for c in final_root.items().iter().skip(1) {
        if let Some(u) = item_uuid(c) {
            after_seen.insert(u.clone());
            match before_items.get(&u) {
                Some(prev) if *prev == c => {}
                _ => diff.put_items.push((u, c.clone())),
            }
        }
    }

    for c in initial.items().iter().skip(1) {
        if let Some(u) = item_uuid(c) {
            if !after_seen.contains(&u) {
                diff.delete_ids.push(u);
            }
        }
    }

    diff
}

/// Validate a block's items against the open board's format version (matching `clipboard.rs:984-998`).
fn check_and_prepare_block_for_version(
    block_text: &str,
    block_name: &str,
    board_version: i64,
    cur_general: &Sexpr,
    cur_layers: &Sexpr,
    cur_setup: &Sexpr,
    cur_files: Option<&Sexpr>,
    cur_chains: Option<&Sexpr>,
    cur_variants: Option<&Sexpr>,
) -> R<(Vec<Sexpr>, Vec<Sexpr>)> {
    append_board::fits_on(board_version)?;

    // Quick parse check to distinguish unreadable/malformed files from genuinely empty boards.
    let raw_root = sexpr::parse(block_text)
        .map_err(|_| "the design block's board file could not be read".to_string())?;
    if raw_root.key() != "kicad_pcb" {
        return Err("the design block's board file could not be read".into());
    }
    let has_any_item = raw_root
        .items()
        .iter()
        .skip(1)
        .any(|n| board_edits::identity(n).is_some() && !(n.key() == "zone" && n.at(&["attr", "teardrop"]).is_some()));
    if !has_any_item {
        return Err("the design block's board layout is empty".into());
    }

    let opts = AppendBoardOptions {
        place_as_group: false,
        design_block_lib_id: None,
        undo_label: None,
        select_group: false,
    };
    let appended = append_board::appended_with_options(
        block_text,
        block_name,
        cur_layers,
        None,
        cur_files,
        cur_chains,
        cur_variants,
        None,
        &opts,
    )?;

    let clip_root = sexpr::parse(&appended.clip)
        .map_err(|_| "the design block's board file could not be read".to_string())?;
    let clip_ver = clip_root.get("version").and_then(|v| v.num(0));
    let clip_layers = clip_root.get("layers");
    let take_names = clip_root
        .get("appended_take_layer_names")
        .is_some_and(|n| n.arg(0) == "yes");

    let mut items: Vec<Sexpr> = clip_root
        .items()
        .iter()
        .skip(1)
        .filter(|n| board_edits::identity(n).is_some())
        .cloned()
        .collect();
    if items.is_empty() {
        return Err("the design block's board layout is empty".into());
    }

    // Format cutoffs matching `clipboard.rs:984-998` and `append_board.rs:567`.
    if board_version < append_board::CONSTRAINED_SINCE
        && items.iter().any(|n| n.key() == "constraint")
    {
        return Err("That board has geometric constraints, which this board's older format cannot hold. Use Upgrade File Format on this board first".into());
    }
    if clip_ver.is_some_and(|v| v >= fill::UNSTROKED_SINCE as f64)
        && board_version < fill::UNSTROKED_SINCE
    {
        for n in items.iter_mut().filter(|n| n.key() == "zone") {
            fill::unstroked(n);
        }
    }
    items
        .iter()
        .try_for_each(|n| zone_settings::fits(n, board_version))?;
    items
        .iter()
        .try_for_each(|n| footprint_format::holds(n, "kicad_pcb", board_version))?;
    for n in &mut items {
        footprint_format::lighten(n, board_version);
    }

    let mut grown_sections = vec![];
    if let Some(theirs) = clip_layers {
        let own = [cur_general.clone(), cur_layers.clone(), cur_setup.clone()];
        if let Some(next) = grown::grown_with_names(own.clone(), theirs, take_names)? {
            for (new_sec, old_sec) in next.into_iter().zip(own) {
                if new_sec != old_sec {
                    grown_sections.push(new_sec);
                }
            }
        }
    }

    Ok((items, grown_sections))
}

/// Apply design block layouts sequentially to `targets` on `initial_board_text`, returning a
/// minimal diff ready for a single undo commit.
///
/// Selection-independent so both Step 5b (selection) and Step 5c (Update PCB from Schematic)
/// can call it directly.
pub fn apply_design_blocks_to_board_text<F, P>(
    initial_board_text: &str,
    board_version: i64,
    targets: &[ApplyGroupTarget],
    resolve_block: F,
    cancelled: &AtomicBool,
    on_progress: P,
) -> R<ApplyDesignBlockOutcome>
where
    F: Fn(&str) -> R<DesignBlockEntry>,
    P: Fn(usize, usize),
{
    apply_design_blocks_to_board_text_with_locks(
        initial_board_text,
        board_version,
        targets,
        false,
        resolve_block,
        cancelled,
        on_progress,
    )
}

/// Variant with optional per-group lock refusal (`check_locks_per_group = true` for Step 5c Part B
/// when `Override locks` is OFF: a locked group fails with a summary line while remaining groups
/// still apply, matching 17.4's per-group loop in `dialog_update_pcb.cpp:119-129`).
pub fn apply_design_blocks_to_board_text_with_locks<F, P>(
    initial_board_text: &str,
    board_version: i64,
    targets: &[ApplyGroupTarget],
    check_locks_per_group: bool,
    resolve_block: F,
    cancelled: &AtomicBool,
    on_progress: P,
) -> R<ApplyDesignBlockOutcome>
where
    F: Fn(&str) -> R<DesignBlockEntry>,
    P: Fn(usize, usize),
{
    let initial_root = sexpr::parse(initial_board_text)
        .map_err(|e| format!("Cannot parse open board: {e}"))?;
    let mut working_root = initial_root.clone();
    let mut failures: Vec<ApplyGroupFailure> = vec![];
    let mut applied: usize = 0;
    let mut netless_copper_placed = false;

    for (idx, target) in targets.iter().enumerate() {
        if cancelled.load(Ordering::Relaxed) {
            return Err("Apply design block layout cancelled.".into());
        }
        on_progress(idx, targets.len());

        let record_fail = |failures: &mut Vec<ApplyGroupFailure>, reason: String| {
            failures.push(ApplyGroupFailure {
                group_uuid: target.group_uuid.clone(),
                group_name: target.group_name.clone(),
                reason,
            });
        };

        // 0. Per-group lock check (Step 5c Part B when Override locks is OFF).
        if check_locks_per_group
            && any_group_has_locked_item_in_root(&working_root, &[target.group_uuid.clone()])
        {
            record_fail(
                &mut failures,
                "Selection contains locked items. Enable 'Override locks' to operate on them."
                    .into(),
            );
            continue;
        }

        // 1. Resolve block from catalog (exact match, catalog's own error).
        let entry = match resolve_block(&target.lib_id) {
            Ok(e) => e,
            Err(reason) => {
                record_fail(&mut failures, reason);
                continue;
            }
        };

        // 2. Block must have a board file.
        let Some(board_path) = entry.board.as_ref() else {
            record_fail(
                &mut failures,
                "the design block has no saved board layout".into(),
            );
            continue;
        };

        // 3. Read block's board file fresh from disk.
        let block_text = match std::fs::read_to_string(board_path) {
            Ok(t) => t,
            Err(_) => {
                record_fail(
                    &mut failures,
                    "the design block's board file could not be read".into(),
                );
                continue;
            }
        };
        // An older or a newer one means the same in this board's format.
        let block_text = match crate::editors::board_format::fitted(block_text, board_version) {
            Ok((text, _)) => text,
            Err(why) => {
                record_fail(&mut failures, why);
                continue;
            }
        };

        // 4. Prepare via existing `append_board` (layer matching + format cutoffs + empty check).
        let cur_general = working_root
            .get("general")
            .cloned()
            .unwrap_or_else(|| list("general", []));
        let cur_layers = match working_root.get("layers").cloned() {
            Some(l) => l,
            None => {
                record_fail(&mut failures, "the open board has no layers".into());
                continue;
            }
        };
        let cur_setup = working_root
            .get("setup")
            .cloned()
            .unwrap_or_else(|| list("setup", []));
        let (mut block_items, grown_sections) = match check_and_prepare_block_for_version(
            &block_text,
            &entry.name,
            board_version,
            &cur_general,
            &cur_layers,
            &cur_setup,
            working_root.get("embedded_files"),
            working_root.get("net_chains"),
            working_root.get("variants"),
        ) {
            Ok(v) => v,
            Err(reason) => {
                record_fail(&mut failures, reason);
                continue;
            }
        };

        // 5. Check target group exists and has items.
        let target_uuid_low = target.group_uuid.to_lowercase();
        let group_has_items = working_root.items().iter().skip(1).any(|n| {
            n.key() == "group"
                && n.get("uuid")
                    .is_some_and(|u| u.arg(0).to_lowercase() == target_uuid_low)
                && n.get("members")
                    .is_some_and(|m| m.items().len() > 1)
        });
        if !group_has_items {
            record_fail(&mut failures, "the group has no items".into());
            continue;
        }

        // Track footprint-free copper for the post-apply banner.
        let block_has_fps = block_items.iter().any(|n| n.key() == "footprint");
        let this_netless = !block_has_fps && block_items.iter().any(is_connected_copper_item);

        // 6. Isolate auto-nets and track temporary nets (both isolated auto-nets and newly added nets).
        let (_, existing_nets) = collect_board_net_names(&working_root);
        let temp_nets = isolate_block_nets(&mut block_items, &existing_nets);
        let source_ids = renew_block_uuids(&mut block_items);

        // 7. Build scratch board (working board + grown sections + appended block items).
        let mut scratch_root = working_root.clone();
        for sec in &grown_sections {
            upsert_section(&mut scratch_root, sec.clone());
        }
        // If the working board uses top-level `(net ...)` declarations, add temporary ones so
        // `pcbnew.board.parse` sees consistent net numbers during replication.
        let has_net_table = scratch_root.items().iter().skip(1).any(|c| c.key() == "net");
        if has_net_table && !temp_nets.is_empty() {
            let mut max_code: i64 = scratch_root
                .items()
                .iter()
                .skip(1)
                .filter(|c| c.key() == "net")
                .filter_map(|c| c.arg(0).parse::<i64>().ok())
                .max()
                .unwrap_or(0);
            if let Sexpr::List(children) = &mut scratch_root {
                for tn in &temp_nets {
                    max_code += 1;
                    children.push(list("net", [atom(&max_code.to_string()), quote(tn)]));
                }
            }
        }
        if let Sexpr::List(children) = &mut scratch_root {
            children.extend(block_items);
        }

        let seed = format!("db5b-{idx}-{}", target_uuid_low);
        let req = json!({
            "board": scratch_root.to_file(),
            "source": target.lib_id,
            "design_block_mode": true,
            "source_item_ids": source_ids,
            "target_group_id": target_uuid_low,
            "temporary_nets": temp_nets,
            "seed": seed,
        });

        let reply = match super::dispatch("board.replicate_layout", &req) {
            Ok(v) => v,
            Err(reason) => {
                record_fail(&mut failures, reason);
                continue;
            }
        };

        let top_err = reply
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let all_ok = reply
            .get("all_succeeded")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let res_err = reply
            .get("results")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|r| r.get("error_message"))
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let new_board_str = reply
            .get("board")
            .and_then(|v| v.as_str())
            .unwrap_or_default();

        if !all_ok || !top_err.is_empty() || new_board_str.is_empty() {
            let msg = if !top_err.is_empty() {
                top_err.to_string()
            } else if !res_err.is_empty() {
                res_err.to_string()
            } else {
                "the layout could not be copied onto the group".to_string()
            };
            record_fail(&mut failures, msg);
            continue;
        }

        // 8. Strip temporary source items, assert no kept item still uses a temporary net,
        //    and strip temporary `(net ...)` declarations.
        let mut next_root = sexpr::parse(new_board_str)
            .map_err(|e| format!("Cannot parse replicated board: {e}"))?;
        let src_set: HashSet<&str> = source_ids.iter().map(String::as_str).collect();
        let temp_set: HashSet<&str> = temp_nets.iter().map(String::as_str).collect();
        if let Sexpr::List(children) = &mut next_root {
            children.retain(|c| {
                if let Some(u) = item_uuid(c)
                    && src_set.contains(u.as_str())
                {
                    return false;
                }
                true
            });
        }
        let (next_codes, _) = collect_board_net_names(&next_root);
        let kept_used = collect_used_net_names(&next_root, &next_codes);
        for tn in &temp_nets {
            if kept_used.contains(tn) {
                return Err(format!(
                    "Internal error: temporary net '{tn}' is still referenced after applying '{}'",
                    target.lib_id
                ));
            }
        }
        if let Sexpr::List(children) = &mut next_root {
            children.retain(|c| {
                !(c.key() == "net" && c.items().len() >= 3 && temp_set.contains(c.arg(1).as_str()))
            });
        }

        working_root = next_root;
        applied += 1;
        if this_netless {
            netless_copper_placed = true;
        }
    }

    if cancelled.load(Ordering::Relaxed) {
        return Err("Apply design block layout cancelled.".into());
    }

    if applied > 0 {
        prune_orphan_nets(&mut working_root);
    }

    let diff = if applied > 0 {
        diff_boards(&initial_root, &working_root)
    } else {
        ApplyBoardDiff::default()
    };
    let final_board_text = if applied > 0 {
        working_root.to_file()
    } else {
        initial_board_text.to_string()
    };

    Ok(ApplyDesignBlockOutcome {
        applied,
        total: targets.len(),
        failures,
        netless_copper_placed,
        diff,
        final_board_text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample_board(body: &str) -> String {
        format!(
            r#"(kicad_pcb (version 20260206) (generator "pcbnew") (general (thickness 1.6)) (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (9 "F.Fab" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {body})"#
        )
    }

    fn fp(ref_name: &str, id: &str, path: &str, x: &str, y: &str, a: &str, b: &str) -> String {
        format!(
            r#"(footprint "R:R" (layer "F.Cu") (uuid "{id}") (at {x} {y}) (path "{path}") (property "Reference" "{ref_name}" (at 0 0) (layer "F.SilkS")) (property "Value" "1k" (at 0 0) (layer "F.Fab")) (pad "1" smd rect (at -1 0) (size 0.5 0.5) (layers "F.Cu") (net "{a}")) (pad "2" smd rect (at 1 0) (size 0.5 0.5) (layers "F.Cu") (net "{b}")))"#
        )
    }

    #[test]
    fn collect_selected_groups_counts_only_unlinked_groups_not_loose_items() {
        let f1 = "11111111-1111-4111-8111-111111111101";
        let f2 = "11111111-1111-4111-8111-111111111102";
        let loose = "11111111-1111-4111-8111-111111111103";
        let g_linked = "22222222-2222-4222-8222-222222222201";
        let g_unlinked = "22222222-2222-4222-8222-222222222202";
        let board = sample_board(&format!(
            "{} {} (segment (start 0 0) (end 5 0) (width 0.2) (layer \"F.Cu\") (net \"N1\") (uuid \"{loose}\")) \
             (group \"L\" (uuid \"{g_linked}\") (lib_id \"Lib:Blk\") (members \"{f1}\")) \
             (group \"U\" (uuid \"{g_unlinked}\") (members \"{f2}\"))",
            fp("R1", f1, "/s1/aa", "10", "10", "A1", "A2"),
            fp("R2", f2, "/s2/bb", "30", "10", "B1", "B2"),
        ));

        let (linked, skipped) = collect_selected_groups_for_apply(
            &board,
            &[f1.into(), f2.into(), loose.into()],
            None,
        )
        .unwrap();
        assert_eq!(linked.len(), 1);
        assert_eq!(linked[0].group_uuid, g_linked);
        assert_eq!(linked[0].lib_id, "Lib:Blk");
        assert_eq!(skipped, 1, "only unlinked group counts, not the loose segment");
    }

    #[test]
    fn collect_selected_groups_keeps_only_outer_when_nested_group_also_selected() {
        let f1 = "11111111-1111-4111-8111-111111111101";
        let f2 = "11111111-1111-4111-8111-111111111102";
        let g_in = "22222222-2222-4222-8222-222222222201";
        let g_out = "22222222-2222-4222-8222-222222222202";
        let board = sample_board(&format!(
            "{} {} (group \"Inner\" (uuid \"{g_in}\") (lib_id \"Lib:Blk\") (members \"{f1}\")) \
             (group \"Outer\" (uuid \"{g_out}\") (lib_id \"Lib:Blk\") (members \"{f2}\" \"{g_in}\"))",
            fp("R1", f1, "/s1/aa", "10", "10", "A1", "A2"),
            fp("R2", f2, "/s2/aa", "30", "10", "B1", "B2"),
        ));
        let (linked, skipped) =
            collect_selected_groups_for_apply(&board, &[g_out.into(), g_in.into()], None).unwrap();
        assert_eq!(skipped, 0);
        assert_eq!(linked.len(), 1);
        assert_eq!(linked[0].group_uuid, g_out);
    }

    #[test]
    fn lock_check_recurses_into_nested_groups() {
        let f1 = "11111111-1111-4111-8111-111111111101";
        let seg = "11111111-1111-4111-8111-111111111102";
        let g_inner = "22222222-2222-4222-8222-222222222201";
        let g_outer = "22222222-2222-4222-8222-222222222202";
        let board = sample_board(&format!(
            "{} (segment (start 0 0) (end 5 0) (width 0.2) (layer \"F.Cu\") (locked yes) (uuid \"{seg}\")) \
             (group \"Inner\" (uuid \"{g_inner}\") (members \"{seg}\")) \
             (group \"Outer\" (uuid \"{g_outer}\") (lib_id \"Lib:Blk\") (members \"{f1}\" \"{g_inner}\"))",
            fp("R1", f1, "/s1/aa", "10", "10", "A1", "A2"),
        ));
        assert!(any_group_has_locked_item(&board, &[g_outer.into()]).unwrap());
    }

    #[test]
    fn prune_orphan_nets_removes_unused_declarations_including_preexisting() {
        let f1 = "11111111-1111-4111-8111-111111111101";
        let board = sample_board(&format!(
            "(net 0 \"\") (net 1 \"USED\") (net 2 \"ORPHAN_BEFORE\") (net 3 \"ORPHAN_AFTER\") {}",
            fp("R1", f1, "/s1/aa", "10", "10", "USED", "")
        ));
        let mut root = sexpr::parse(&board).unwrap();
        prune_orphan_nets(&mut root);
        let text = root.to_file();
        assert!(text.contains("(net 0 \"\")"));
        assert!(text.contains("(net 1 \"USED\")"));
        assert!(!text.contains("ORPHAN_BEFORE"));
        assert!(!text.contains("ORPHAN_AFTER"));
    }

    #[test]
    fn diff_boards_omits_unrelated_unchanged_items() {
        let f1 = "11111111-1111-4111-8111-111111111101";
        let seg_keep = "11111111-1111-4111-8111-111111111102";
        let seg_del = "11111111-1111-4111-8111-111111111103";
        let seg_new = "11111111-1111-4111-8111-111111111104";
        let before = sexpr::parse(&sample_board(&format!(
            "{} (segment (start 0 0) (end 5 0) (width 0.2) (layer \"F.Cu\") (uuid \"{seg_keep}\")) \
             (segment (start 10 0) (end 15 0) (width 0.2) (layer \"F.Cu\") (uuid \"{seg_del}\"))",
            fp("R1", f1, "/s1/aa", "10", "10", "A1", "A2"),
        )))
        .unwrap();
        let after = sexpr::parse(&sample_board(&format!(
            "{} (segment (start 0 0) (end 5 0) (width 0.2) (layer \"F.Cu\") (uuid \"{seg_keep}\")) \
             (segment (start 20 0) (end 25 0) (width 0.2) (layer \"F.Cu\") (uuid \"{seg_new}\"))",
            fp("R1", f1, "/s1/aa", "10", "10", "A1", "A2"),
        )))
        .unwrap();
        let diff = diff_boards(&before, &after);
        assert!(diff.put_sections.is_empty());
        assert_eq!(diff.delete_ids, vec![seg_del.to_string()]);
        assert_eq!(diff.put_items.len(), 1);
        assert_eq!(diff.put_items[0].0, seg_new);
    }

    #[test]
    fn failure_order_matches_kicad_174_exact_messages() {
        let tmp = tempfile::tempdir().unwrap();
        let empty_pcb = tmp.path().join("Empty.kicad_pcb");
        std::fs::write(&empty_pcb, sample_board("")).unwrap();
        let bad_pcb = tmp.path().join("Bad.kicad_pcb");
        std::fs::write(&bad_pcb, "not a kicad board").unwrap();
        let good_pcb = tmp.path().join("Good.kicad_pcb");
        std::fs::write(
            &good_pcb,
            sample_board(&fp("R1", "11111111-1111-4111-8111-111111111199", "/s/aa", "10", "10", "A1", "A2")),
        )
        .unwrap();

        let mk_entry = |name: &str, board: Option<PathBuf>| DesignBlockEntry {
            lib_name: "Lib".into(),
            name: name.into(),
            dir: tmp.path().to_path_buf(),
            schematic: None,
            board,
            metadata_path: tmp.path().join(format!("{name}.json")),
            description: String::new(),
            keywords: String::new(),
            fields: vec![],
            raw_fields: Default::default(),
            raw_description: None,
            raw_keywords: None,
            extra_json: Default::default(),
            symlinked: false,
            metadata_error: None,
        };

        let f1 = "11111111-1111-4111-8111-111111111101";
        let g1 = "22222222-2222-4222-8222-222222222201";
        let g_empty = "22222222-2222-4222-8222-222222222202";
        let board = sample_board(&format!(
            "{} (group \"G1\" (uuid \"{g1}\") (lib_id \"Lib:X\") (members \"{f1}\")) \
             (group \"GEmpty\" (uuid \"{g_empty}\") (lib_id \"Lib:Good\") (members))",
            fp("R1", f1, "/s2/aa", "40", "10", "B1", "B2"),
        ));

        let targets = vec![
            ApplyGroupTarget { group_uuid: g1.into(), group_name: "Missing".into(), lib_id: "Lib:Missing".into() },
            ApplyGroupTarget { group_uuid: g1.into(), group_name: "NoBoard".into(), lib_id: "Lib:NoBoard".into() },
            ApplyGroupTarget { group_uuid: g1.into(), group_name: "Unreadable".into(), lib_id: "Lib:Unreadable".into() },
            ApplyGroupTarget { group_uuid: g1.into(), group_name: "EmptyLayout".into(), lib_id: "Lib:Empty".into() },
            ApplyGroupTarget { group_uuid: g_empty.into(), group_name: "EmptyGrp".into(), lib_id: "Lib:Good".into() },
        ];
        let cancel = AtomicBool::new(false);
        let out = apply_design_blocks_to_board_text(
            &board,
            20260206,
            &targets,
            |id| match id {
                "Lib:Missing" => Err("Design block 'Lib:Missing' not found in design block libraries.".into()),
                "Lib:NoBoard" => Ok(mk_entry("NoBoard", None)),
                "Lib:Unreadable" => Ok(mk_entry("Unreadable", Some(bad_pcb.clone()))),
                "Lib:Empty" => Ok(mk_entry("Empty", Some(empty_pcb.clone()))),
                "Lib:Good" => Ok(mk_entry("Good", Some(good_pcb.clone()))),
                _ => Err("unexpected".into()),
            },
            &cancel,
            |_, _| {},
        )
        .unwrap();

        assert_eq!(out.applied, 0);
        assert_eq!(out.failures.len(), 5);
        assert!(out.failures[0].reason.contains("not found"));
        assert_eq!(out.failures[1].reason, "the design block has no saved board layout");
        assert_eq!(out.failures[2].reason, "the design block's board file could not be read");
        assert_eq!(out.failures[3].reason, "the design block's board layout is empty");
        assert_eq!(out.failures[4].reason, "the group has no items");
    }

    #[test]
    fn on_progress_reports_each_group_index_in_order() {
        let board = sample_board("");
        let targets = vec![
            ApplyGroupTarget { group_uuid: "22222222-2222-4222-8222-222222222201".into(), group_name: "G1".into(), lib_id: "Lib:A".into() },
            ApplyGroupTarget { group_uuid: "22222222-2222-4222-8222-222222222202".into(), group_name: "G2".into(), lib_id: "Lib:B".into() },
            ApplyGroupTarget { group_uuid: "22222222-2222-4222-8222-222222222203".into(), group_name: "G3".into(), lib_id: "Lib:C".into() },
        ];
        let cancel = AtomicBool::new(false);
        let seen = std::sync::Mutex::new(Vec::new());
        let _ = apply_design_blocks_to_board_text(
            &board,
            20260206,
            &targets,
            |_| Err("missing".into()),
            &cancel,
            |idx, total| seen.lock().unwrap().push((idx, total)),
        )
        .unwrap();
        assert_eq!(*seen.lock().unwrap(), vec![(0, 3), (1, 3), (2, 3)]);
    }

    #[test]
    #[ignore = "requires real libkicad_blood.so"]
    fn real_engine_apply_design_block_minimal_diff_undo_redo_and_4layer_growth() {
        let tmp = tempfile::tempdir().unwrap();
        let blk_path = tmp.path().join("Blk4L.kicad_pcb");
        let blk_text = format!(
            r#"(kicad_pcb (version 20260206) (generator "pcbnew") (general (thickness 1.6)) (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (9 "F.Fab" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {} (segment (start 9 10) (end 11 10) (width 0.2) (layer "In1.Cu") (net "A1") (uuid "11111111-1111-4111-8111-111111111113")))"#,
            fp("R1", "11111111-1111-4111-8111-111111111111", "/s1/aa", "10", "10", "A1", "A2"),
        );
        std::fs::write(&blk_path, &blk_text).unwrap();

        let t_fp = "22222222-2222-4222-8222-222222222201";
        let t_grp = "22222222-2222-4222-8222-222222222210";
        let unrelated = "33333333-3333-4333-8333-333333333301";
        let board_path = tmp.path().join("demo.kicad_pcb");
        let initial_text = sample_board(&format!(
            "{} (segment (start 80 80) (end 90 80) (width 0.3) (layer \"F.Cu\") (net \"OTHER\") (uuid \"{unrelated}\")) \
             (group \"T\" (uuid \"{t_grp}\") (lib_id \"Lib:Blk4L\") (members \"{t_fp}\"))",
            fp("R3", t_fp, "/s2/aa", "40", "10", "B1", "B2"),
        ));
        std::fs::write(&board_path, &initial_text).unwrap();

        let mut doc = crate::engine::Document::open(&board_path).unwrap();
        let before_bytes = doc.text().unwrap();
        let target = ApplyGroupTarget {
            group_uuid: t_grp.into(),
            group_name: "T".into(),
            lib_id: "Lib:Blk4L".into(),
        };
        let entry = DesignBlockEntry {
            lib_name: "Lib".into(),
            name: "Blk4L".into(),
            dir: tmp.path().to_path_buf(),
            schematic: None,
            board: Some(blk_path),
            metadata_path: tmp.path().join("Blk4L.json"),
            description: String::new(),
            keywords: String::new(),
            fields: vec![],
            raw_fields: Default::default(),
            raw_description: None,
            raw_keywords: None,
            extra_json: Default::default(),
            symlinked: false,
            metadata_error: None,
        };
        let cancel = AtomicBool::new(false);
        let outcome = apply_design_blocks_to_board_text(
            &before_bytes,
            doc.board_version().unwrap(),
            &[target],
            |_| Ok(entry.clone()),
            &cancel,
            |_, _| {},
        )
        .unwrap();
        assert_eq!(outcome.applied, 1);
        assert!(
            !outcome.diff.put_items.iter().any(|(id, _)| id == unrelated),
            "unrelated item must not be put"
        );
        assert!(
            !outcome.diff.delete_ids.iter().any(|id| id == unrelated),
            "unrelated item must not be deleted"
        );
        assert!(
            outcome.diff.put_sections.iter().any(|s| s.key() == "layers"),
            "4-layer block must grow 2-layer board's layers section"
        );

        doc.commit_apply_design_block(&outcome.diff).unwrap();
        let applied_bytes = doc.text().unwrap();
        assert!(applied_bytes.contains("In1.Cu"));
        assert!(applied_bytes.contains("In2.Cu"));

        // Single Undo must revert BOTH the copied segment AND the grown inner copper layers!
        doc.undo().unwrap();
        let undone_bytes = doc.text().unwrap();
        assert_eq!(undone_bytes, before_bytes);
        assert!(!undone_bytes.contains("In1.Cu"));

        // Redo must restore the exact applied state!
        doc.redo().unwrap();
        assert_eq!(doc.text().unwrap(), applied_bytes);
    }

    #[test]
    fn collect_added_groups_for_apply_preserves_order_and_nested_inner_linked_groups() {
        let board = r#"(kicad_pcb (version 20260206)
          (group "Inner" (uuid "aaaaaaaa-0000-4000-8000-000000000001") (lib_id "Lib:In") (members "11111111-0000-4000-8000-000000000001"))
          (group "Unlinked" (uuid "aaaaaaaa-0000-4000-8000-000000000002") (members "11111111-0000-4000-8000-000000000002"))
          (group "Outer" (uuid "aaaaaaaa-0000-4000-8000-000000000003") (lib_id "Lib:Out") (members "aaaaaaaa-0000-4000-8000-000000000001"))
        )"#;
        let added = vec![
            "aaaaaaaa-0000-4000-8000-000000000001".to_string(),
            "aaaaaaaa-0000-4000-8000-000000000002".to_string(),
            "aaaaaaaa-0000-4000-8000-000000000003".to_string(),
        ];
        let targets = collect_added_groups_for_apply(board, &added).unwrap();
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].group_name, "Inner");
        assert_eq!(targets[0].lib_id, "Lib:In");
        assert_eq!(targets[1].group_name, "Outer");
        assert_eq!(targets[1].lib_id, "Lib:Out");
    }

    #[test]
    #[ignore = "requires the real Blood library"]
    fn real_engine_step5c_part_b_summary_per_group_locks_no_empty_undo_and_two_step_undo() {
        use crate::engine::{Document, UpdateOptions};
        let dir = tempfile::tempdir().unwrap();

        // Block with R1 at (10,10) + silkscreen line.
        let blk_pcb = r#"(kicad_pcb (version 20260206) (generator "pcbnew") (general (thickness 1.6)) (paper "A4")
          (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (9 "F.Fab" user))
          (setup (pad_to_mask_clearance 0)) (net 0 "") (net 1 "A1") (net 2 "A2")
          (footprint "R:R" (layer "F.Cu") (uuid "11000000-0000-4000-8000-000000000001") (at 10 10)
            (property "Reference" "R1" (at 0 -1.5 0) (layer "F.SilkS") (uuid "11000000-0000-4000-8000-0000000000a1") (effects (font (size 1 1) (thickness 0.15))))
            (property "Value" "1k" (at 0 1.5 0) (layer "F.Fab") (uuid "11000000-0000-4000-8000-0000000000a2") (effects (font (size 1 1) (thickness 0.15))))
            (path "/s1/00000000-0000-4000-8000-0000000000aa")
            (pad "1" smd rect (at -1 0) (size 0.5 0.5) (layers "F.Cu") (net 1 "A1") (uuid "11000000-0000-4000-8000-0000000000b1"))
            (pad "2" smd rect (at 1 0) (size 0.5 0.5) (layers "F.Cu") (net 2 "A2") (uuid "11000000-0000-4000-8000-0000000000b2"))
          )
          (gr_line (start 8 8) (end 12 8) (stroke (width 0.15) (type solid)) (layer "F.SilkS") (uuid "11000000-0000-4000-8000-000000000002"))
        )"#;
        let blk_path = dir.path().join("B1.kicad_pcb");
        std::fs::write(&blk_path, blk_pcb).unwrap();
        let entry = DesignBlockEntry {
            lib_name: "TestLib".into(),
            name: "B1".into(),
            dir: dir.path().to_path_buf(),
            schematic: None,
            board: Some(blk_path),
            metadata_path: dir.path().join("B1.json"),
            description: String::new(),
            keywords: String::new(),
            fields: vec![],
            raw_fields: Default::default(),
            raw_description: None,
            raw_keywords: None,
            extra_json: Default::default(),
            symlinked: false,
            metadata_error: None,
        };

        let r1_s = "11111111-0000-4000-8000-000000000001";
        let r2_s = "11111111-0000-4000-8000-000000000002";
        let r3_s = "11111111-0000-4000-8000-000000000003";
        let r1_f = "33333333-0000-4000-8000-000000000001";
        let r2_f = "33333333-0000-4000-8000-000000000002";
        let r3_f = "33333333-0000-4000-8000-000000000003";
        let g_ok = "22222222-0000-4000-8000-000000000001";
        let g_miss = "22222222-0000-4000-8000-000000000002";
        let g_lock = "22222222-0000-4000-8000-000000000003";

        let pcb = format!(
            r#"(kicad_pcb (version 20260206) (generator "pcbnew") (general (thickness 1.6)) (paper "A4")
              (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (9 "F.Fab" user))
              (setup (pad_to_mask_clearance 0)) (net 0 "") (net 1 "B1") (net 2 "B2")
              (footprint "R:R" (layer "F.Cu") (uuid "{r1_f}") (at 40 10)
                (property "Reference" "R1" (at 0 -1.5 0) (layer "F.SilkS") (uuid "33333333-0000-4000-8000-0000000000a1") (effects (font (size 1 1) (thickness 0.15))))
                (property "Value" "1k" (at 0 1.5 0) (layer "F.Fab") (uuid "33333333-0000-4000-8000-0000000000a2") (effects (font (size 1 1) (thickness 0.15))))
                (path "/{r1_s}")
                (pad "1" smd rect (at -1 0) (size 0.5 0.5) (layers "F.Cu") (net 1 "B1") (uuid "33333333-0000-4000-8000-0000000000b1"))
                (pad "2" smd rect (at 1 0) (size 0.5 0.5) (layers "F.Cu") (net 2 "B2") (uuid "33333333-0000-4000-8000-0000000000b2"))
              )
              (footprint "R:R" (layer "F.Cu") (uuid "{r2_f}") (at 60 10)
                (property "Reference" "R2" (at 0 -1.5 0) (layer "F.SilkS") (uuid "33333333-0000-4000-8000-0000000000a3") (effects (font (size 1 1) (thickness 0.15))))
                (property "Value" "1k" (at 0 1.5 0) (layer "F.Fab") (uuid "33333333-0000-4000-8000-0000000000a4") (effects (font (size 1 1) (thickness 0.15))))
                (path "/{r2_s}")
                (pad "1" smd rect (at -1 0) (size 0.5 0.5) (layers "F.Cu") (net 1 "B1") (uuid "33333333-0000-4000-8000-0000000000b3"))
                (pad "2" smd rect (at 1 0) (size 0.5 0.5) (layers "F.Cu") (net 2 "B2") (uuid "33333333-0000-4000-8000-0000000000b4"))
              )
              (footprint "R:R" (layer "F.Cu") (locked yes) (uuid "{r3_f}") (at 80 10)
                (property "Reference" "R3" (at 0 -1.5 0) (layer "F.SilkS") (uuid "33333333-0000-4000-8000-0000000000a5") (effects (font (size 1 1) (thickness 0.15))))
                (property "Value" "1k" (at 0 1.5 0) (layer "F.Fab") (uuid "33333333-0000-4000-8000-0000000000a6") (effects (font (size 1 1) (thickness 0.15))))
                (path "/{r3_s}")
                (pad "1" smd rect (at -1 0) (size 0.5 0.5) (layers "F.Cu") (net 1 "B1") (uuid "33333333-0000-4000-8000-0000000000b5"))
                (pad "2" smd rect (at 1 0) (size 0.5 0.5) (layers "F.Cu") (net 2 "B2") (uuid "33333333-0000-4000-8000-0000000000b6"))
              )
            )"#
        );
        let net = format!(
            r#"(export (version "E")
              (components
                (comp (ref "R1") (value "1k") (footprint "R:R") (tstamps "/{r1_s}"))
                (comp (ref "R2") (value "1k") (footprint "R:R") (tstamps "/{r2_s}"))
                (comp (ref "R3") (value "1k") (footprint "R:R") (tstamps "/{r3_s}"))
              )
              (groups
                (group (name "OkG") (uuid "/{g_ok}") (lib_id "TestLib:B1") (members (member (uuid "/{r1_s}"))))
                (group (name "MissG") (uuid "/{g_miss}") (lib_id "TestLib:Missing") (members (member (uuid "/{r2_s}"))))
                (group (name "LockG") (uuid "/{g_lock}") (lib_id "TestLib:B1") (members (member (uuid "/{r3_s}"))))
              )
              (nets
                (net (code "1") (name "B1") (node (ref "R1") (pin "1")) (node (ref "R2") (pin "1")) (node (ref "R3") (pin "1")))
                (net (code "2") (name "B2") (node (ref "R1") (pin "2")) (node (ref "R2") (pin "2")) (node (ref "R3") (pin "2")))
              )
            )"#
        );
        let pcb_path = dir.path().join("demo.kicad_pcb");
        let net_path = dir.path().join("demo.net");
        std::fs::write(&pcb_path, &pcb).unwrap();
        std::fs::write(&net_path, &net).unwrap();

        let mut doc = Document::open(&pcb_path).unwrap();
        let initial_bytes = doc.text().unwrap();

        // Step 1: Update PCB commits the 3 newly added linked groups.
        let plan = doc
            .plan_netlist_import(
                &net_path,
                UpdateOptions {
                    replace: true,
                    transfer_groups: true,
                    apply_design_block_layouts: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(plan.added_groups.len(), 3);
        let added = plan.added_groups.clone();
        doc.update_board(plan).unwrap();
        let after_update_bytes = doc.text().unwrap();

        // Step 2: Apply design block layouts with per-group lock checks (Override locks OFF).
        let targets = collect_added_groups_for_apply(&after_update_bytes, &added).unwrap();
        assert_eq!(targets.len(), 3);
        let cancel = AtomicBool::new(false);
        let outcome = apply_design_blocks_to_board_text_with_locks(
            &after_update_bytes,
            20260206,
            &targets,
            true,
            |lib_id| {
                if lib_id == "TestLib:B1" {
                    Ok(entry.clone())
                } else {
                    Err(format!("Design block '{lib_id}' not found in design block libraries."))
                }
            },
            &cancel,
            |_, _| {},
        )
        .unwrap();
        // 1 applied (OkG), 2 failed (MissG + LockG)!
        assert_eq!(outcome.applied, 1);
        assert_eq!(outcome.total, 3);
        assert_eq!(outcome.failures.len(), 2);
        assert!(outcome.failures.iter().any(|f| f.group_name == "MissG" && f.reason.contains("not found")));
        assert!(outcome.failures.iter().any(|f| f.group_name == "LockG" && f.reason.contains("locked")));
        assert!(!outcome.diff.is_empty());

        doc.commit_apply_design_block(&outcome.diff).unwrap();
        let after_apply_bytes = doc.text().unwrap();
        assert!(after_apply_bytes.contains("(gr_line"));

        // 1st Undo brings back the EXACT post-Update-PCB board text!
        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), after_update_bytes);

        // 2nd Undo brings back the EXACT initial board text!
        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), initial_bytes);

        // Point 2: All failing -> applied == 0 and diff is empty (no empty Undo step committed).
        let all_fail = apply_design_blocks_to_board_text_with_locks(
            &after_update_bytes,
            20260206,
            &targets[1..], // MissG + LockG only
            true,
            |_| Err("missing".into()),
            &cancel,
            |_, _| {},
        )
        .unwrap();
        assert_eq!(all_fail.applied, 0);
        assert!(all_fail.diff.is_empty());
    }
}
