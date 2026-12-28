//! `pcbnew.InteractiveEdit.swapPadNets` ("Swap Pad Nets"), matching KiCad 17.4
//! `EDIT_TOOL::SwapPadNets` (`pcbnew/tools/edit_tool_move_fct.cpp:109-150,274-435`):
//! - Cyclic net rotation in selection order (`new_net[i] = orig_net[(i + 1) % n]`).
//! - Propagates new nets to connected tracks, arcs, vias, and copper shapes (excluding zones).
//! - Refuses if any item would receive conflicting target nets (`ScheduleNetSwap`).
//! - Refuses if any changing pad (or its footprint) or changing connected copper is locked
//!   (`ValidateNetSwapLocks`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::editors::sexpr::{Sexpr, list, num, quote};
use super::{Batch, Doc, KB_ITEM_FOOTPRINT, KB_NONE, R};

/// Canonical net identity for a board item. `code == 0` and empty `name` represent unconnected.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct NetId {
    pub(crate) code: i32,
    pub(crate) name: String,
}

impl NetId {
    pub(crate) fn is_unconnected(&self) -> bool {
        self.code == 0 && self.name.is_empty()
    }
}

/// Lookup table from board top-level `(net <code> "<name>")` declarations so `(net <code>)` and
/// `(net "<name>")` on tracks/vias/pads resolve to the same `NetId`.
#[derive(Clone, Debug, Default)]
pub(crate) struct NetTable {
    by_code: HashMap<i32, String>,
    by_name: HashMap<String, i32>,
}

impl NetTable {
    pub(crate) fn from_board_root(root: &Sexpr) -> Self {
        let mut t = Self::default();
        for n in root.all("net") {
            if let Ok(code) = n.arg(0).parse::<i32>() {
                let name = n.arg(1);
                t.by_code.insert(code, name.clone());
                if !name.is_empty() {
                    t.by_name.insert(name, code);
                }
            }
        }
        t
    }

    pub(crate) fn read_item_net(&self, item: &Sexpr) -> NetId {
        let Some(net) = item.get("net") else {
            return NetId::default();
        };
        let is_quoted = matches!(net.items().get(1), Some(Sexpr::Atom(raw)) if raw.starts_with('"'));
        let a0 = net.arg(0);
        if is_quoted {
            // Quoted `(net "0")` or `(net "SIG")` is always a named net, never unconnected code 0.
            if a0.is_empty() {
                return NetId::default();
            }
            let code = self.by_name.get(&a0).copied().unwrap_or(0);
            return NetId { code, name: a0 };
        }
        if let Ok(code) = a0.parse::<i32>() {
            let name = {
                let a1 = net.arg(1);
                if !a1.is_empty() {
                    a1
                } else {
                    self.by_code.get(&code).cloned().unwrap_or_default()
                }
            };
            return NetId { code, name };
        }
        if !a0.is_empty() {
            let code = self.by_name.get(&a0).copied().unwrap_or(0);
            return NetId { code, name: a0 };
        }
        NetId::default()
    }
}

/// Write `net` onto a pad or board copper item (`segment`, `arc`, `via`, `gr_*`), preserving
/// whether the document uses `(net <code> "<name>")` (pads) or `(net "<name>")` / `(net <code>)`.
fn set_item_net(item: &mut Sexpr, net: &NetId, is_pad: bool) -> bool {
    let uses_name_only = item
        .get("net")
        .is_some_and(|n| {
            n.items().len() == 2
                && matches!(n.items().get(1), Some(Sexpr::Atom(raw)) if raw.starts_with('"'))
        });

    if net.is_unconnected() {
        let had = item.get("net").is_some();
        if had {
            item.items_mut().retain(|c| c.key() != "net");
        }
        return had;
    }

    let new_node = if uses_name_only && !net.name.is_empty() {
        list("net", [quote(&net.name)])
    } else if is_pad {
        list("net", [num(f64::from(net.code)), quote(&net.name)])
    } else if net.code > 0 {
        list("net", [num(f64::from(net.code))])
    } else {
        list("net", [quote(&net.name)])
    };

    if item.get("net") == Some(&new_node) {
        return false;
    }
    item.set(new_node);
    true
}

fn is_locked(node: &Sexpr) -> bool {
    node.get("locked").is_some_and(|l| l.arg(0) != "no")
}

/// Identifier for an item participating in a net swap (either a pad identified by
/// `(fp_index, pad_index)` or a top-level copper item identified by its index in `copper`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum SwapTarget {
    Pad { fp: usize, pad: usize },
    Copper(usize),
}

fn is_swappable_copper_key(key: &str) -> bool {
    matches!(
        key,
        "segment" | "arc" | "via" | "gr_line" | "gr_arc" | "gr_circle" | "gr_rect" | "gr_poly" | "gr_curve"
    )
}

fn schedule(
    target: SwapTarget,
    new_net: &NetId,
    scheduled: &mut BTreeMap<SwapTarget, NetId>,
) -> R<()> {
    if let Some(prev) = scheduled.get(&target) {
        if prev != new_net {
            return Err("Cannot swap nets: connected items would receive conflicting nets.".into());
        }
        return Ok(());
    }
    scheduled.insert(target, new_net.clone());
    Ok(())
}

fn footprint_ref(fp: &Sexpr) -> String {
    for p in fp.all("property") {
        if p.arg(0) == "Reference" {
            return p.arg(1);
        }
    }
    for t in fp.all("fp_text") {
        if t.arg(0) == "reference" {
            return t.arg(1);
        }
    }
    String::new()
}

/// Inspect a proposed `SwapPadNets` BEFORE prompting the user (`edit_tool_move_fct.cpp:304-390`).
/// Runs conflict detection first (so `A1, A2, B` sharing a trace returns `Err` before any prompt),
/// and returns the deduplicated list of unique non-selected connected pad labels (`"Ref:Number"`).
pub(crate) fn inspect_swap_pad_nets(
    nets: &NetTable,
    footprints: &[Sexpr],
    copper: &[Sexpr],
    selected_pads: &[(usize, usize)],
    connected_per_selected: &[Vec<SwapTarget>],
) -> R<Vec<String>> {
    if selected_pads.len() < 2 {
        return Err("Swap Pad Nets: select at least two pads".into());
    }
    if connected_per_selected.len() != selected_pads.len() {
        return Err("Swap Pad Nets: mismatched connectivity list".into());
    }
    let get_pad = |fp_i: usize, pad_i: usize| -> R<&Sexpr> {
        footprints
            .get(fp_i)
            .and_then(|fp| fp.all("pad").nth(pad_i))
            .ok_or_else(|| "Swap Pad Nets: pad not found".into())
    };
    let mut orig_nets = Vec::with_capacity(selected_pads.len());
    let mut selected_set = BTreeSet::new();
    for &(fp_i, pad_i) in selected_pads {
        let pad = get_pad(fp_i, pad_i)?;
        orig_nets.push(nets.read_item_net(pad));
        selected_set.insert(SwapTarget::Pad { fp: fp_i, pad: pad_i });
    }
    if orig_nets.iter().all(|n| n == &orig_nets[0]) {
        return Ok(Vec::new());
    }
    let count = selected_pads.len();
    let mut scheduled: BTreeMap<SwapTarget, NetId> = BTreeMap::new();
    for (i, &(fp_i, pad_i)) in selected_pads.iter().enumerate() {
        let to_net = &orig_nets[(i + 1) % count];
        schedule(SwapTarget::Pad { fp: fp_i, pad: pad_i }, to_net, &mut scheduled)?;
    }
    let mut seen_pads = BTreeSet::new();
    let mut non_selected_labels = Vec::new();
    for (i, connected) in connected_per_selected.iter().enumerate() {
        let from_net = &orig_nets[i];
        let to_net = &orig_nets[(i + 1) % count];
        if from_net.is_unconnected() {
            continue;
        }
        for &target in connected {
            let item_net = match target {
                SwapTarget::Pad { fp, pad } => nets.read_item_net(get_pad(fp, pad)?),
                SwapTarget::Copper(ci) => {
                    let Some(c) = copper.get(ci) else { continue };
                    if !is_swappable_copper_key(c.key()) {
                        continue;
                    }
                    nets.read_item_net(c)
                }
            };
            if &item_net != from_net {
                continue;
            }
            schedule(target, to_net, &mut scheduled)?;
            if let SwapTarget::Pad { fp, pad } = target
                && !selected_set.contains(&target)
                && seen_pads.insert(target)
            {
                let r = footprint_ref(&footprints[fp]);
                let num = get_pad(fp, pad)?.arg(0);
                let label = if r.is_empty() { num } else { format!("{r}:{num}") };
                if !non_selected_labels.contains(&label) {
                    non_selected_labels.push(label);
                }
            }
        }
    }
    Ok(non_selected_labels)
}

/// Indices of footprints and top-level copper items that inherit a lock from an enclosing group
/// (`board_item.cpp:147-158`, `pad.cpp:580-585`).
#[derive(Clone, Debug, Default)]
pub(crate) struct InheritedLocks {
    pub(crate) footprints: BTreeSet<usize>,
    pub(crate) copper: BTreeSet<usize>,
}

/// Pure planner for `EDIT_TOOL::SwapPadNets` (`edit_tool_move_fct.cpp:274-435`):
/// - `selected_pads`: ordered list of `(fp_index, pad_index)` in selection order (len >= 2).
/// - `connected_per_selected`: for each selected pad `i`, the list of connected `SwapTarget`s
///   (excluding zones) reachable from pad `i` on its original net.
/// - `include_connected_pads`: whether non-selected pads connected to a selected pad also swap.
/// - `override_locks`: when `false`, refuses if any changing pad (or its footprint) or changing
///   connected copper item is locked (locally or via an enclosing locked group).
///
/// Returns `(modified_footprints, modified_copper_items, changed_item_count)`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn plan_swap_pad_nets(
    nets: &NetTable,
    footprints: &[Sexpr],
    copper: &[Sexpr],
    selected_pads: &[(usize, usize)],
    connected_per_selected: &[Vec<SwapTarget>],
    include_connected_pads: bool,
    override_locks: bool,
) -> R<(Vec<Sexpr>, Vec<Sexpr>, usize)> {
    plan_swap_pad_nets_with_locks(
        nets,
        footprints,
        copper,
        selected_pads,
        connected_per_selected,
        &InheritedLocks::default(),
        include_connected_pads,
        override_locks,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_swap_pad_nets_with_locks(
    nets: &NetTable,
    footprints: &[Sexpr],
    copper: &[Sexpr],
    selected_pads: &[(usize, usize)],
    connected_per_selected: &[Vec<SwapTarget>],
    inherited_locks: &InheritedLocks,
    include_connected_pads: bool,
    override_locks: bool,
) -> R<(Vec<Sexpr>, Vec<Sexpr>, usize)> {
    if selected_pads.len() < 2 {
        return Err("Swap Pad Nets: select at least two pads".into());
    }
    if connected_per_selected.len() != selected_pads.len() {
        return Err("Swap Pad Nets: mismatched connectivity list".into());
    }

    let get_pad = |fp_i: usize, pad_i: usize| -> R<&Sexpr> {
        footprints
            .get(fp_i)
            .and_then(|fp| fp.all("pad").nth(pad_i))
            .ok_or_else(|| "Swap Pad Nets: pad not found".into())
    };

    let mut orig_nets = Vec::with_capacity(selected_pads.len());
    let mut selected_set = BTreeSet::new();
    for &(fp_i, pad_i) in selected_pads {
        let pad = get_pad(fp_i, pad_i)?;
        orig_nets.push(nets.read_item_net(pad));
        selected_set.insert(SwapTarget::Pad { fp: fp_i, pad: pad_i });
    }

    // No-op if all selected pads already share the same net (`edit_tool_move_fct.cpp:304-309`).
    if orig_nets.iter().all(|n| n == &orig_nets[0]) {
        return Ok((Vec::new(), Vec::new(), 0));
    }

    let count = selected_pads.len();
    let mut scheduled: BTreeMap<SwapTarget, NetId> = BTreeMap::new();

    // 1. Schedule the selected pads themselves first (`edit_tool_move_fct.cpp:336-343`).
    for (i, &(fp_i, pad_i)) in selected_pads.iter().enumerate() {
        let to_net = &orig_nets[(i + 1) % count];
        schedule(SwapTarget::Pad { fp: fp_i, pad: pad_i }, to_net, &mut scheduled)?;
    }

    // 2. Schedule connected items on each pad's original net (excluding zones).
    for (i, connected) in connected_per_selected.iter().enumerate() {
        let from_net = &orig_nets[i];
        let to_net = &orig_nets[(i + 1) % count];
        if from_net.is_unconnected() {
            continue;
        }
        for &target in connected {
            let item_net = match target {
                SwapTarget::Pad { fp, pad } => nets.read_item_net(get_pad(fp, pad)?),
                SwapTarget::Copper(ci) => {
                    let Some(c) = copper.get(ci) else { continue };
                    if !is_swappable_copper_key(c.key()) {
                        continue;
                    }
                    nets.read_item_net(c)
                }
            };
            if &item_net != from_net {
                continue;
            }
            schedule(target, to_net, &mut scheduled)?;
        }
    }

    // 3. Validate locks (`ValidateNetSwapLocks`, `edit_tool_move_fct.cpp:126-149`).
    if !override_locks {
        for (&target, new_net) in &scheduled {
            match target {
                SwapTarget::Pad { fp, pad } => {
                    if !include_connected_pads && !selected_set.contains(&target) {
                        continue;
                    }
                    let pad_node = get_pad(fp, pad)?;
                    if &nets.read_item_net(pad_node) == new_net {
                        continue;
                    }
                    if is_locked(pad_node) || is_locked(&footprints[fp]) || inherited_locks.footprints.contains(&fp) {
                        return Err(
                            "Cannot swap nets of locked pads or connected copper.".into(),
                        );
                    }
                }
                SwapTarget::Copper(ci) => {
                    let c = &copper[ci];
                    if &nets.read_item_net(c) == new_net {
                        continue;
                    }
                    if is_locked(c) || inherited_locks.copper.contains(&ci) {
                        return Err(
                            "Cannot swap nets of locked pads or connected copper.".into(),
                        );
                    }
                }
            }
        }
    }

    // 4. Apply scheduled changes to cloned footprints and copper items.
    let mut fp_clones: BTreeMap<usize, Sexpr> = BTreeMap::new();
    let mut copper_out: Vec<Sexpr> = Vec::new();
    let mut changed_count = 0usize;

    for (&target, new_net) in &scheduled {
        match target {
            SwapTarget::Pad { fp, pad } => {
                if !include_connected_pads && !selected_set.contains(&target) {
                    continue;
                }
                let entry = fp_clones.entry(fp).or_insert_with(|| footprints[fp].clone());
                let mut idx = 0usize;
                for child in entry.items_mut().iter_mut() {
                    if child.key() == "pad" {
                        if idx == pad {
                            if set_item_net(child, new_net, true) {
                                changed_count += 1;
                            }
                            break;
                        }
                        idx += 1;
                    }
                }
            }
            SwapTarget::Copper(ci) => {
                let mut copy = copper[ci].clone();
                if set_item_net(&mut copy, new_net, false) {
                    changed_count += 1;
                    copper_out.push(copy);
                }
            }
        }
    }

    let fp_out: Vec<Sexpr> = fp_clones
        .into_iter()
        .filter(|(idx, next)| next != &footprints[*idx])
        .map(|(_, next)| next)
        .collect();

    Ok((fp_out, copper_out, changed_count))
}

fn fp_origin_and_rot(fp: &Sexpr) -> ([f64; 2], f64) {
    let origin = fp
        .at(&["transform", "translate"])
        .and_then(|t| Some([t.num(0)?, t.num(1)?]))
        .or_else(|| fp.xy("at"))
        .unwrap_or([0.0, 0.0]);
    let rot = fp
        .at(&["transform", "rotate"])
        .and_then(|r| r.num(0))
        .or_else(|| fp.get("at")?.num(2))
        .unwrap_or(0.0);
    (origin, rot)
}

fn pad_board_xy(fp: &Sexpr, pad: &Sexpr) -> Option<[f64; 2]> {
    let (origin, angle_deg) = fp_origin_and_rot(fp);
    let pad_at = pad.xy("at")?;
    let rad = -angle_deg.to_radians();
    let (s, c) = rad.sin_cos();
    Some([
        origin[0] + pad_at[0] * c - pad_at[1] * s,
        origin[1] + pad_at[0] * s + pad_at[1] * c,
    ])
}

fn copper_layer_rank(name: &str) -> Option<u8> {
    match name {
        "F.Cu" => Some(0),
        "B.Cu" => Some(31),
        _ => {
            let num = name.strip_prefix("In")?.strip_suffix(".Cu")?.parse::<u8>().ok()?;
            (1..=30).contains(&num).then_some(num)
        }
    }
}

fn rank_to_copper_layer(rank: u8) -> String {
    match rank {
        0 => "F.Cu".into(),
        31 => "B.Cu".into(),
        n => format!("In{n}.Cu"),
    }
}

fn expand_copper_layers(node: &Sexpr) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut add = |tok: &str| match tok {
        "*.Cu" => {
            out.insert("F.Cu".into());
            out.insert("B.Cu".into());
            for i in 1..=30 {
                out.insert(format!("In{i}.Cu"));
            }
        }
        "F&B.Cu" => {
            out.insert("F.Cu".into());
            out.insert("B.Cu".into());
        }
        "*In.Cu" => {
            for i in 1..=30 {
                out.insert(format!("In{i}.Cu"));
            }
        }
        other if other.ends_with(".Cu") => {
            out.insert(other.into());
        }
        _ => {}
    };
    if let Some(l) = node.get("layer") {
        add(&l.arg(0));
    }
    if let Some(ls) = node.get("layers") {
        let toks: Vec<String> = ls.items().iter().skip(1).map(|c| c.text()).collect();
        // KiCad vias specify a copper layer span `(layers "F.Cu" "B.Cu")` that connects every
        // intermediate inner copper layer between the two endpoints.
        if node.key() == "via" && toks.len() == 2
            && let (Some(r0), Some(r1)) = (copper_layer_rank(&toks[0]), copper_layer_rank(&toks[1]))
        {
            for r in r0.min(r1)..=r0.max(r1) {
                out.insert(rank_to_copper_layer(r));
            }
            return out;
        }
        for t in &toks {
            add(t);
        }
    }
    out
}

#[derive(Clone, Copy)]
struct OrientedArea {
    center: [f64; 2],
    hx: f64,
    hy: f64,
    cos: f64,
    sin: f64,
    circle: bool,
}

impl OrientedArea {
    fn to_local(&self, p: [f64; 2]) -> [f64; 2] {
        let dx = p[0] - self.center[0];
        let dy = p[1] - self.center[1];
        [dx * self.cos + dy * self.sin, -dx * self.sin + dy * self.cos]
    }

    fn dist_to_pt(&self, p: [f64; 2]) -> f64 {
        let l = self.to_local(p);
        if self.circle {
            (l[0].hypot(l[1]) - self.hx).max(0.0)
        } else {
            (l[0].abs() - self.hx).max(0.0).hypot((l[1].abs() - self.hy).max(0.0))
        }
    }

    fn dist_to_seg(&self, a: [f64; 2], b: [f64; 2]) -> f64 {
        let la = self.to_local(a);
        let lb = self.to_local(b);
        if self.circle {
            return (pt_seg_dist([0.0, 0.0], la, lb) - self.hx).max(0.0);
        }
        // Check if segment intersects or lies inside axis-aligned box [-hx..hx, -hy..hy].
        let mut t0 = 0.0f64;
        let mut t1 = 1.0f64;
        let dx = lb[0] - la[0];
        let dy = lb[1] - la[1];
        let mut clip = |p: f64, q: f64| -> bool {
            if p.abs() < 1e-12 {
                return q >= 0.0;
            }
            let r = q / p;
            if p < 0.0 {
                if r > t1 { return false; }
                if r > t0 { t0 = r; }
            } else {
                if r < t0 { return false; }
                if r < t1 { t1 = r; }
            }
            true
        };
        if clip(-dx, la[0] + self.hx)
            && clip(dx, self.hx - la[0])
            && clip(-dy, la[1] + self.hy)
            && clip(dy, self.hy - la[1])
        {
            return 0.0;
        }
        let corners = [
            [-self.hx, -self.hy],
            [self.hx, -self.hy],
            [self.hx, self.hy],
            [-self.hx, self.hy],
        ];
        let mut best = self.dist_to_pt(a).min(self.dist_to_pt(b));
        for c in corners {
            best = best.min(pt_seg_dist(c, la, lb));
        }
        best
    }

    fn corners_world(&self) -> [[f64; 2]; 4] {
        let cs = [
            [-self.hx, -self.hy],
            [self.hx, -self.hy],
            [self.hx, self.hy],
            [-self.hx, self.hy],
        ];
        cs.map(|[lx, ly]| [
            self.center[0] + lx * self.cos - ly * self.sin,
            self.center[1] + lx * self.sin + ly * self.cos,
        ])
    }
}

struct CopperGeom {
    target: SwapTarget,
    net: NetId,
    layers: BTreeSet<String>,
    area: Option<OrientedArea>,
    pts: Vec<[f64; 2]>,
    segs: Vec<([f64; 2], [f64; 2])>,
    radius: f64,
}

fn pt_seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let vx = b[0] - a[0];
    let vy = b[1] - a[1];
    let len2 = vx * vx + vy * vy;
    if len2 < 1e-12 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * vx + (p[1] - a[1]) * vy) / len2).clamp(0.0, 1.0);
    (p[0] - (a[0] + t * vx)).hypot(p[1] - (a[1] + t * vy))
}

fn segs_intersect(a0: [f64; 2], a1: [f64; 2], b0: [f64; 2], b1: [f64; 2]) -> bool {
    let cross = |o: [f64; 2], u: [f64; 2], v: [f64; 2]| {
        (u[0] - o[0]) * (v[1] - o[1]) - (u[1] - o[1]) * (v[0] - o[0])
    };
    let d1 = cross(a0, a1, b0);
    let d2 = cross(a0, a1, b1);
    let d3 = cross(b0, b1, a0);
    let d4 = cross(b0, b1, a1);
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

fn seg_seg_dist(a0: [f64; 2], a1: [f64; 2], b0: [f64; 2], b1: [f64; 2]) -> f64 {
    if segs_intersect(a0, a1, b0, b1) {
        return 0.0;
    }
    pt_seg_dist(a0, b0, b1)
        .min(pt_seg_dist(a1, b0, b1))
        .min(pt_seg_dist(b0, a0, a1))
        .min(pt_seg_dist(b1, a0, a1))
}

fn areas_touch(a: &OrientedArea, b: &OrientedArea, tol: f64) -> bool {
    if a.circle && b.circle {
        return (a.center[0] - b.center[0]).hypot(a.center[1] - b.center[1]) <= a.hx + b.hx + tol;
    }
    if a.circle {
        return b.dist_to_pt(a.center) <= a.hx + tol;
    }
    if b.circle {
        return a.dist_to_pt(b.center) <= b.hx + tol;
    }
    let ca = a.corners_world();
    let cb = b.corners_world();
    for i in 0..4 {
        if a.dist_to_seg(cb[i], cb[(i + 1) % 4]) <= tol {
            return true;
        }
        if b.dist_to_seg(ca[i], ca[(i + 1) % 4]) <= tol {
            return true;
        }
    }
    false
}

fn geoms_touch(a: &CopperGeom, b: &CopperGeom) -> bool {
    if a.layers.is_disjoint(&b.layers) {
        return false;
    }
    let eps = 0.02;
    if let (Some(aa), Some(ab)) = (&a.area, &b.area) {
        return areas_touch(aa, ab, eps);
    }
    if let Some(aa) = &a.area {
        let tol = b.radius + eps;
        if b.pts.iter().any(|&p| aa.dist_to_pt(p) <= tol) {
            return true;
        }
        if b.segs.iter().any(|&(s0, s1)| aa.dist_to_seg(s0, s1) <= tol) {
            return true;
        }
        return false;
    }
    if let Some(ab) = &b.area {
        let tol = a.radius + eps;
        if a.pts.iter().any(|&p| ab.dist_to_pt(p) <= tol) {
            return true;
        }
        if a.segs.iter().any(|&(s0, s1)| ab.dist_to_seg(s0, s1) <= tol) {
            return true;
        }
        return false;
    }
    let tol = a.radius + b.radius + eps;
    for &pa in &a.pts {
        for &pb in &b.pts {
            if (pa[0] - pb[0]).hypot(pa[1] - pb[1]) <= tol {
                return true;
            }
        }
        for &(sb0, sb1) in &b.segs {
            if pt_seg_dist(pa, sb0, sb1) <= tol {
                return true;
            }
        }
    }
    for &pb in &b.pts {
        for &(sa0, sa1) in &a.segs {
            if pt_seg_dist(pb, sa0, sa1) <= tol {
                return true;
            }
        }
    }
    for &(sa0, sa1) in &a.segs {
        for &(sb0, sb1) in &b.segs {
            if seg_seg_dist(sa0, sa1, sb0, sb1) <= tol {
                return true;
            }
        }
    }
    false
}

fn tessellate_arc(start: [f64; 2], mid: [f64; 2], end: [f64; 2], steps: usize) -> Vec<([f64; 2], [f64; 2])> {
    let ax = start[0];
    let ay = start[1];
    let bx = mid[0];
    let by = mid[1];
    let cx = end[0];
    let cy = end[1];
    let d = 2.0 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if d.abs() < 1e-9 {
        return vec![(start, mid), (mid, end)];
    }
    let a2 = ax * ax + ay * ay;
    let b2 = bx * bx + by * by;
    let c2 = cx * cx + cy * cy;
    let ux = (a2 * (by - cy) + b2 * (cy - ay) + c2 * (ay - by)) / d;
    let uy = (a2 * (cx - bx) + b2 * (ax - cx) + c2 * (bx - ax)) / d;
    let r = (ax - ux).hypot(ay - uy);
    let a0 = (ay - uy).atan2(ax - ux);
    let am = (by - uy).atan2(bx - ux);
    let a1 = (cy - uy).atan2(cx - ux);
    let norm = |t: f64| t.rem_euclid(std::f64::consts::TAU);
    let ccw_m = norm(am - a0);
    let ccw_1 = norm(a1 - a0);
    let sweep = if ccw_m <= ccw_1 { ccw_1 } else { ccw_1 - std::f64::consts::TAU };
    let n = steps.max(4);
    let mut prev = start;
    let mut segs = Vec::with_capacity(n);
    for i in 1..=n {
        let p = if i == n {
            end
        } else {
            let ang = a0 + sweep * (i as f64 / n as f64);
            [ux + r * ang.cos(), uy + r * ang.sin()]
        };
        segs.push((prev, p));
        prev = p;
    }
    segs
}

fn is_shape_filled(item: &Sexpr) -> bool {
    item.get("fill")
        .is_some_and(|f| matches!(f.arg(0).as_str(), "yes" | "solid"))
}

/// Build connected `SwapTarget` lists for each selected pad via layer-aware geometric BFS over
/// pads, tracks (`segment`/`arc`), vias, and copper `gr_*` shapes (never traversing zones).
fn connected_copper_islands(
    nets: &NetTable,
    footprints: &[Sexpr],
    copper: &[Sexpr],
    selected_pads: &[(usize, usize)],
) -> Vec<Vec<SwapTarget>> {
    let mut nodes: Vec<CopperGeom> = Vec::new();
    let mut target_to_node: HashMap<SwapTarget, usize> = HashMap::new();

    for (fp_i, fp) in footprints.iter().enumerate() {
        for (pad_i, pad) in fp.all("pad").enumerate() {
            let net = nets.read_item_net(pad);
            if net.is_unconnected() {
                continue;
            }
            let layers = expand_copper_layers(pad);
            if layers.is_empty() {
                continue;
            }
            let Some(xy) = pad_board_xy(fp, pad) else { continue };
            let (hx, hy) = pad
                .get("size")
                .and_then(|s| Some((0.5 * s.num(0)?, 0.5 * s.num(1)?)))
                .unwrap_or((0.25, 0.25));
            let rot_deg = pad.get("at").and_then(|a| a.num(2)).unwrap_or(0.0);
            let rad = -rot_deg.to_radians();
            let (sin, cos) = rad.sin_cos();
            let area = OrientedArea {
                center: xy,
                hx,
                hy,
                cos,
                sin,
                circle: pad.arg(2) == "circle",
            };
            let target = SwapTarget::Pad { fp: fp_i, pad: pad_i };
            target_to_node.insert(target, nodes.len());
            nodes.push(CopperGeom {
                target,
                net,
                layers,
                area: Some(area),
                pts: vec![],
                segs: vec![],
                radius: 0.0,
            });
        }
    }

    for (ci, item) in copper.iter().enumerate() {
        if !is_swappable_copper_key(item.key()) {
            continue;
        }
        let net = nets.read_item_net(item);
        if net.is_unconnected() {
            continue;
        }
        let layers = expand_copper_layers(item);
        if layers.is_empty() {
            continue;
        }
        let mut area = None;
        let mut pts = Vec::new();
        let mut segs = Vec::new();
        let stroke_half = item
            .get("width")
            .and_then(|w| w.num(0))
            .or_else(|| item.at(&["stroke", "width"]).and_then(|w| w.num(0)))
            .map(|w| 0.5 * w)
            .unwrap_or(0.1);
        let mut radius = stroke_half;
        match item.key() {
            "segment" | "gr_line" => {
                if let (Some(a), Some(b)) = (item.xy("start"), item.xy("end")) {
                    pts.push(a);
                    pts.push(b);
                    segs.push((a, b));
                }
            }
            "arc" | "gr_arc" => {
                if let (Some(a), Some(m), Some(b)) =
                    (item.xy("start"), item.xy("mid"), item.xy("end"))
                {
                    segs = tessellate_arc(a, m, b, 24);
                    pts.push(a);
                    pts.push(m);
                    pts.push(b);
                }
            }
            "via" => {
                if let Some(at) = item.xy("at") {
                    pts.push(at);
                }
                radius = item.get("size").and_then(|s| s.num(0)).map(|s| 0.5 * s).unwrap_or(0.3);
            }
            "gr_circle" => {
                if let (Some(c), Some(e)) = (item.xy("center"), item.xy("end")) {
                    let r = (e[0] - c[0]).hypot(e[1] - c[1]);
                    if is_shape_filled(item) {
                        area = Some(OrientedArea {
                            center: c,
                            hx: r + stroke_half,
                            hy: r + stroke_half,
                            cos: 1.0,
                            sin: 0.0,
                            circle: true,
                        });
                    } else {
                        let n = 32usize;
                        let mut prev = [c[0] + r, c[1]];
                        for i in 1..=n {
                            let ang = std::f64::consts::TAU * (i as f64 / n as f64);
                            let p = [c[0] + r * ang.cos(), c[1] + r * ang.sin()];
                            segs.push((prev, p));
                            prev = p;
                        }
                    }
                }
            }
            "gr_rect" => {
                if let (Some(a), Some(b)) = (item.xy("start"), item.xy("end")) {
                    let min_x = a[0].min(b[0]);
                    let max_x = a[0].max(b[0]);
                    let min_y = a[1].min(b[1]);
                    let max_y = a[1].max(b[1]);
                    if is_shape_filled(item) {
                        area = Some(OrientedArea {
                            center: [0.5 * (min_x + max_x), 0.5 * (min_y + max_y)],
                            hx: 0.5 * (max_x - min_x) + stroke_half,
                            hy: 0.5 * (max_y - min_y) + stroke_half,
                            cos: 1.0,
                            sin: 0.0,
                            circle: false,
                        });
                    } else {
                        let c0 = [min_x, min_y];
                        let c1 = [max_x, min_y];
                        let c2 = [max_x, max_y];
                        let c3 = [min_x, max_y];
                        segs.extend([(c0, c1), (c1, c2), (c2, c3), (c3, c0)]);
                    }
                }
            }
            "gr_poly" | "gr_curve" => {
                if let Some(ps) = item.get("pts") {
                    for p in ps.all("xy") {
                        if let (Some(x), Some(y)) = (p.num(0), p.num(1)) {
                            pts.push([x, y]);
                        }
                    }
                    for w in pts.windows(2) {
                        segs.push((w[0], w[1]));
                    }
                }
            }
            _ => {}
        }
        if area.is_none() && pts.is_empty() && segs.is_empty() {
            continue;
        }
        let target = SwapTarget::Copper(ci);
        target_to_node.insert(target, nodes.len());
        nodes.push(CopperGeom { target, net, layers, area, pts, segs, radius });
    }

    let mut result = Vec::with_capacity(selected_pads.len());
    for &(fp_i, pad_i) in selected_pads {
        let start_target = SwapTarget::Pad { fp: fp_i, pad: pad_i };
        let Some(&start_idx) = target_to_node.get(&start_target) else {
            result.push(Vec::new());
            continue;
        };
        let want_net = nodes[start_idx].net.clone();
        let mut visited = vec![false; nodes.len()];
        visited[start_idx] = true;
        let mut queue = std::collections::VecDeque::new();
        queue.push_back(start_idx);
        let mut island = Vec::new();
        while let Some(u) = queue.pop_front() {
            for v in 0..nodes.len() {
                if !visited[v] && nodes[v].net == want_net && geoms_touch(&nodes[u], &nodes[v]) {
                    visited[v] = true;
                    island.push(nodes[v].target);
                    queue.push_back(v);
                }
            }
        }
        result.push(island);
    }
    result
}

impl Doc {
    #[allow(clippy::type_complexity)]
    fn gather_swap_context(
        &mut self,
        pad_ids: &[u64],
    ) -> R<(NetTable, Vec<Sexpr>, Vec<Sexpr>, Vec<(usize, usize)>, Vec<Vec<SwapTarget>>, InheritedLocks)> {
        if pad_ids.len() < 2 {
            return Err("Swap Pad Nets: select at least two pads".into());
        }
        let bytes = self.written_out()?;
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let root = crate::editors::sexpr::parse(&text).map_err(|e| e.to_string())?;
        let nets = NetTable::from_board_root(&root);

        let mut footprints = Vec::new();
        let mut fp_id_to_idx: HashMap<u64, usize> = HashMap::new();
        let mut copper = Vec::new();
        let mut inherited_locks = InheritedLocks::default();

        for (i, &t) in self.items.iter().enumerate() {
            if t.parent != KB_NONE {
                continue;
            }
            let id = self.ids[i];
            if t.kind == KB_ITEM_FOOTPRINT {
                let expr = self.expression(t)?;
                let idx = footprints.len();
                fp_id_to_idx.insert(id, idx);
                if self.inherited_lock(id).is_some() {
                    inherited_locks.footprints.insert(idx);
                }
                footprints.push(expr);
            } else {
                let Ok(expr) = self.expression(t) else { continue };
                if is_swappable_copper_key(expr.key()) {
                    let ci = copper.len();
                    if self.inherited_lock(id).is_some() {
                        inherited_locks.copper.insert(ci);
                    }
                    copper.push(expr);
                }
            }
        }

        let mut selected_pads = Vec::with_capacity(pad_ids.len());
        for &pid in pad_ids {
            let (fp_id, place, _) = self.pad_in_file(self.piece_at(pid)?)?;
            let &fp_idx = fp_id_to_idx
                .get(&fp_id)
                .ok_or("Swap Pad Nets: footprint not found")?;
            selected_pads.push((fp_idx, place));
        }

        let connected_per_selected =
            connected_copper_islands(&nets, &footprints, &copper, &selected_pads);
        Ok((nets, footprints, copper, selected_pads, connected_per_selected, inherited_locks))
    }

    /// Check for net conflicts and list unique non-selected connected pads (`"Ref:Number"`)
    /// before prompting the user.
    pub(super) fn inspect_swap_pad_nets(&mut self, pad_ids: &[u64]) -> R<Vec<String>> {
        let (nets, footprints, copper, selected_pads, connected_per_selected, _) =
            self.gather_swap_context(pad_ids)?;
        inspect_swap_pad_nets(&nets, &footprints, &copper, &selected_pads, &connected_per_selected)
    }

    /// Execute `pcbnew.InteractiveEdit.swapPadNets` on `pad_ids` (in selection order) in one undo
    /// step, propagating nets to connected tracks/arcs/vias/copper shapes (excluding zones).
    pub(super) fn swap_pad_nets(
        &mut self,
        actor: &str,
        pad_ids: &[u64],
        include_connected_pads: bool,
    ) -> R<usize> {
        let (nets, footprints, copper, selected_pads, connected_per_selected, inherited_locks) =
            self.gather_swap_context(pad_ids)?;
        let (fp_put, copper_put, changed) = plan_swap_pad_nets_with_locks(
            &nets,
            &footprints,
            &copper,
            &selected_pads,
            &connected_per_selected,
            &inherited_locks,
            include_connected_pads,
            false,
        )?;
        let mut put = fp_put;
        put.extend(copper_put);
        if !put.is_empty() {
            let batch = Batch { put, ..Batch::default() };
            self.commit_batch(actor, "Swap Pad Nets", batch)?;
        }
        Ok(changed)
    }

    #[allow(clippy::type_complexity)]
    fn gather_gate_swap_context(
        &mut self,
        pad_ids: &[u64],
    ) -> R<(NetTable, Vec<Sexpr>, Vec<Sexpr>, Vec<(usize, usize)>, InheritedLocks)> {
        if pad_ids.len() < 2 {
            return Err(GATE_SWAP_SCOPE_ERR.into());
        }
        let bytes = self.written_out()?;
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let root = crate::editors::sexpr::parse(&text).map_err(|e| e.to_string())?;
        let nets = NetTable::from_board_root(&root);

        let mut footprints = Vec::new();
        let mut fp_id_to_idx: HashMap<u64, usize> = HashMap::new();
        let mut copper = Vec::new();
        let mut inherited_locks = InheritedLocks::default();

        for (i, &t) in self.items.iter().enumerate() {
            if t.parent != KB_NONE {
                continue;
            }
            let id = self.ids[i];
            if t.kind == KB_ITEM_FOOTPRINT {
                let expr = self.expression(t)?;
                let idx = footprints.len();
                fp_id_to_idx.insert(id, idx);
                if self.inherited_lock(id).is_some() {
                    inherited_locks.footprints.insert(idx);
                }
                footprints.push(expr);
            } else {
                let Ok(expr) = self.expression(t) else { continue };
                if is_swappable_copper_key(expr.key()) {
                    let ci = copper.len();
                    if self.inherited_lock(id).is_some() {
                        inherited_locks.copper.insert(ci);
                    }
                    copper.push(expr);
                }
            }
        }

        let mut selected_pads = Vec::with_capacity(pad_ids.len());
        for &pid in pad_ids {
            let (fp_id, place, _) = self.pad_in_file(self.piece_at(pid)?)?;
            let &fp_idx = fp_id_to_idx
                .get(&fp_id)
                .ok_or(GATE_SWAP_SCOPE_ERR)?;
            selected_pads.push((fp_idx, place));
        }

        Ok((nets, footprints, copper, selected_pads, inherited_locks))
    }

    /// Pre-prompt check for `pcbnew.InteractiveEdit.swapGateNets`: validates multi-gate footprint,
    /// equal pin counts, non-identical nets, and schedule conflicts, then returns unique
    /// `"Ref:Number"` labels for non-gate connected pads.
    pub(super) fn inspect_swap_gate_nets(&mut self, pad_ids: &[u64]) -> R<Vec<String>> {
        let (nets, footprints, copper, selected_pads, _) = self.gather_gate_swap_context(pad_ids)?;
        inspect_swap_gate_nets(&nets, &footprints, &copper, &selected_pads)
    }

    /// Execute `pcbnew.InteractiveEdit.swapGateNets` on `pad_ids` (in selection order) in one undo
    /// step (`edit_tool_move_fct.cpp:440-715`).
    pub(super) fn swap_gate_nets(
        &mut self,
        actor: &str,
        pad_ids: &[u64],
        include_connected_pads: bool,
    ) -> R<usize> {
        let (nets, footprints, copper, selected_pads, inherited_locks) =
            self.gather_gate_swap_context(pad_ids)?;
        let (fp_put, copper_put, changed) = plan_swap_gate_nets_with_locks(
            &nets,
            &footprints,
            &copper,
            &selected_pads,
            &inherited_locks,
            include_connected_pads,
            false,
        )?;
        let mut put = fp_put;
        put.extend(copper_put);
        if !put.is_empty() {
            let batch = Batch { put, ..Batch::default() };
            self.commit_batch(actor, "Swap Gate Nets", batch)?;
        }
        Ok(changed)
    }
}

const GATE_SWAP_SCOPE_ERR: &str =
    "Gate swapping must be performed on pads within one multi-gate footprint.";

/// Parsed `(units (unit (name "...") (pins ...)))` entry on a KiCad 17.4 footprint
/// (`pcb_io_kicad_sexpr.cpp:1662-1679`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FpUnitInfo {
    pub(crate) name: String,
    pub(crate) pins: Vec<String>,
}

pub(crate) fn parse_footprint_units(fp: &Sexpr) -> Vec<FpUnitInfo> {
    let Some(units) = fp.get("units") else { return vec![] };
    let mut out = Vec::new();
    for unit in units.all("unit") {
        let name = unit.get("name").map(|n| n.arg(0)).unwrap_or_default();
        let pins = unit
            .get("pins")
            .map(|p| (1..p.items().len()).map(|j| p.arg(j - 1)).collect())
            .unwrap_or_default();
        out.push(FpUnitInfo { name, pins });
    }
    out
}

struct GateSwapSchedule {
    swap_pads: BTreeSet<SwapTarget>,
    scheduled: BTreeMap<SwapTarget, NetId>,
    non_selected_labels: Vec<String>,
}

fn schedule_gate_swap(
    nets: &NetTable,
    footprints: &[Sexpr],
    copper: &[Sexpr],
    selected_pads: &[(usize, usize)],
) -> R<GateSwapSchedule> {
    if selected_pads.len() < 2 {
        return Err(GATE_SWAP_SCOPE_ERR.into());
    }
    let fp_idx = selected_pads[0].0;
    if selected_pads.iter().any(|&(fi, _)| fi != fp_idx) {
        return Err(GATE_SWAP_SCOPE_ERR.into());
    }
    let fp = footprints.get(fp_idx).ok_or(GATE_SWAP_SCOPE_ERR)?;
    let units = parse_footprint_units(fp);
    if units.len() < 2 {
        return Err(GATE_SWAP_SCOPE_ERR.into());
    }

    let mut unit_hit = vec![false; units.len()];
    let mut unit_order = Vec::new();
    for &(_, pad_i) in selected_pads {
        let pad = fp.all("pad").nth(pad_i).ok_or(GATE_SWAP_SCOPE_ERR)?;
        let pad_num = pad.arg(0);
        // Shared pin picks the first containing unit (`edit_tool_move_fct.cpp:506-521`).
        if let Some(ui) = units.iter().position(|u| u.pins.iter().any(|p| p == &pad_num)) {
            if !unit_hit[ui] {
                unit_hit[ui] = true;
                unit_order.push(ui);
            }
        }
    }
    if unit_order.len() < 2 {
        return Err(GATE_SWAP_SCOPE_ERR.into());
    }

    let pin_count = units[unit_order[0]].pins.len();
    if pin_count == 0 || unit_order.iter().any(|&ui| units[ui].pins.len() != pin_count) {
        return Err("Gate swapping must be performed on gates with equal pin counts.".into());
    }

    let unit_count = unit_order.len();
    let mut unit_pads: Vec<Vec<(usize, usize)>> = vec![Vec::with_capacity(pin_count); unit_count];
    let mut unit_nets: Vec<Vec<NetId>> = vec![Vec::with_capacity(pin_count); unit_count];
    let mut swap_pads = BTreeSet::new();
    let mut flat_pads = Vec::with_capacity(unit_count * pin_count);

    for (u_pos, &ui) in unit_order.iter().enumerate() {
        for pin_num in &units[ui].pins {
            // Duplicate pad numbers resolve to the first pad in file order (`footprint.cpp:3071`).
            let (pad_i, pad) = fp
                .all("pad")
                .enumerate()
                .find(|(_, p)| p.arg(0) == *pin_num)
                .ok_or("Gate swapping failed: pad in unit missing from footprint.")?;
            let pair = (fp_idx, pad_i);
            unit_pads[u_pos].push(pair);
            unit_nets[u_pos].push(nets.read_item_net(pad));
            swap_pads.insert(SwapTarget::Pad { fp: fp_idx, pad: pad_i });
            flat_pads.push(pair);
        }
    }

    if unit_nets.iter().all(|v| v == &unit_nets[0]) {
        return Err("Gate swapping has no effect: all selected gates have identical nets.".into());
    }

    let islands = connected_copper_islands(nets, footprints, copper, &flat_pads);
    let mut scheduled: BTreeMap<SwapTarget, NetId> = BTreeMap::new();

    // 1. Schedule all gate unit pads first (detecting shared-pin conflicts before prompting).
    for pi in 0..pin_count {
        for ui in 0..unit_count {
            let to_ui = (ui + 1) % unit_count;
            let (fi, pad_i) = unit_pads[ui][pi];
            schedule(SwapTarget::Pad { fp: fi, pad: pad_i }, &unit_nets[to_ui][pi], &mut scheduled)?;
        }
    }

    // 2. Schedule connected copper & pads (excluding zones), collecting non-gate connected pads.
    let get_pad = |fi: usize, pad_i: usize| -> R<&Sexpr> {
        footprints
            .get(fi)
            .and_then(|f| f.all("pad").nth(pad_i))
            .ok_or_else(|| "Swap Gate Nets: pad not found".into())
    };
    let mut seen_pads = BTreeSet::new();
    let mut non_selected_labels = Vec::new();
    for pi in 0..pin_count {
        for ui in 0..unit_count {
            let to_ui = (ui + 1) % unit_count;
            let from_net = &unit_nets[ui][pi];
            let to_net = &unit_nets[to_ui][pi];
            if from_net.is_unconnected() {
                continue;
            }
            let flat_idx = ui * pin_count + pi;
            for &target in &islands[flat_idx] {
                let item_net = match target {
                    SwapTarget::Pad { fp: fi, pad: pad_i } => nets.read_item_net(get_pad(fi, pad_i)?),
                    SwapTarget::Copper(ci) => {
                        let Some(c) = copper.get(ci) else { continue };
                        if !is_swappable_copper_key(c.key()) {
                            continue;
                        }
                        nets.read_item_net(c)
                    }
                };
                if &item_net != from_net {
                    continue;
                }
                schedule(target, to_net, &mut scheduled)?;
                if let SwapTarget::Pad { fp: fi, pad: pad_i } = target
                    && !swap_pads.contains(&target)
                    && seen_pads.insert(target)
                {
                    let r = footprint_ref(&footprints[fi]);
                    let num = get_pad(fi, pad_i)?.arg(0);
                    let label = if r.is_empty() { num } else { format!("{r}:{num}") };
                    if !non_selected_labels.contains(&label) {
                        non_selected_labels.push(label);
                    }
                }
            }
        }
    }

    Ok(GateSwapSchedule { swap_pads, scheduled, non_selected_labels })
}

/// Pre-prompt inspection for `pcbnew.InteractiveEdit.swapGateNets`.
pub(crate) fn inspect_swap_gate_nets(
    nets: &NetTable,
    footprints: &[Sexpr],
    copper: &[Sexpr],
    selected_pads: &[(usize, usize)],
) -> R<Vec<String>> {
    Ok(schedule_gate_swap(nets, footprints, copper, selected_pads)?.non_selected_labels)
}

/// Pure planner for `pcbnew.InteractiveEdit.swapGateNets` (`edit_tool_move_fct.cpp:440-715`).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn plan_swap_gate_nets(
    nets: &NetTable,
    footprints: &[Sexpr],
    copper: &[Sexpr],
    selected_pads: &[(usize, usize)],
    include_connected_pads: bool,
    override_locks: bool,
) -> R<(Vec<Sexpr>, Vec<Sexpr>, usize)> {
    plan_swap_gate_nets_with_locks(
        nets,
        footprints,
        copper,
        selected_pads,
        &InheritedLocks::default(),
        include_connected_pads,
        override_locks,
    )
}

pub(crate) fn plan_swap_gate_nets_with_locks(
    nets: &NetTable,
    footprints: &[Sexpr],
    copper: &[Sexpr],
    selected_pads: &[(usize, usize)],
    inherited_locks: &InheritedLocks,
    include_connected_pads: bool,
    override_locks: bool,
) -> R<(Vec<Sexpr>, Vec<Sexpr>, usize)> {
    let GateSwapSchedule { swap_pads, scheduled, .. } =
        schedule_gate_swap(nets, footprints, copper, selected_pads)?;

    let get_pad = |fi: usize, pad_i: usize| -> R<&Sexpr> {
        footprints
            .get(fi)
            .and_then(|f| f.all("pad").nth(pad_i))
            .ok_or_else(|| "Swap Gate Nets: pad not found".into())
    };

    // Validate locks on every actually-changing item (`ValidateNetSwapLocks`, including group-inherited locks).
    if !override_locks {
        for (&target, new_net) in &scheduled {
            match target {
                SwapTarget::Pad { fp: fi, pad: pad_i } => {
                    if !include_connected_pads && !swap_pads.contains(&target) {
                        continue;
                    }
                    let pad = get_pad(fi, pad_i)?;
                    if &nets.read_item_net(pad) == new_net {
                        continue;
                    }
                    if is_locked(pad) || is_locked(&footprints[fi]) || inherited_locks.footprints.contains(&fi) {
                        return Err("Swap Gate Nets: cannot modify locked pad or footprint".into());
                    }
                }
                SwapTarget::Copper(ci) => {
                    let Some(c) = copper.get(ci) else { continue };
                    if &nets.read_item_net(c) == new_net {
                        continue;
                    }
                    if is_locked(c) || inherited_locks.copper.contains(&ci) {
                        return Err("Swap Gate Nets: cannot modify locked track or via".into());
                    }
                }
            }
        }
    }

    let mut fp_clones: BTreeMap<usize, Sexpr> = BTreeMap::new();
    let mut copper_put: Vec<Sexpr> = Vec::new();
    let mut changed = 0usize;

    for (target, new_net) in scheduled {
        match target {
            SwapTarget::Pad { fp: fi, pad: pad_i } => {
                if !include_connected_pads && !swap_pads.contains(&target) {
                    continue;
                }
                let pad_orig = get_pad(fi, pad_i)?;
                if nets.read_item_net(pad_orig) == new_net {
                    continue;
                }
                let fp = fp_clones.entry(fi).or_insert_with(|| footprints[fi].clone());
                if let Some(pad) = fp.items_mut().iter_mut().filter(|n| n.key() == "pad").nth(pad_i) {
                    if set_item_net(pad, &new_net, true) {
                        changed += 1;
                    }
                }
            }
            SwapTarget::Copper(ci) => {
                let Some(c_orig) = copper.get(ci) else { continue };
                if nets.read_item_net(c_orig) == new_net {
                    continue;
                }
                let mut c = c_orig.clone();
                if set_item_net(&mut c, &new_net, false) {
                    copper_put.push(c);
                    changed += 1;
                }
            }
        }
    }

    Ok((fp_clones.into_values().collect(), copper_put, changed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;

    fn board_nets() -> NetTable {
        let root = parse(
            r#"(kicad_pcb (net 0 "") (net 1 "SIG_A") (net 2 "SIG_B") (net 3 "SIG_C"))"#,
        )
        .unwrap();
        NetTable::from_board_root(&root)
    }

    #[test]
    fn swap_pad_nets_cycles_in_selection_order_and_propagates_to_copper_not_zones() {
        let nets = board_nets();
        let fp = parse(
            r#"(footprint "U1" (at 0 0) (uuid "fp-1")
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "SIG_A") (uuid "p1"))
                (pad "2" smd rect (at 2 0) (size 1 1) (layers "F.Cu") (net 2 "SIG_B") (uuid "p2"))
                (pad "3" smd rect (at 4 0) (size 1 1) (layers "F.Cu") (net 3 "SIG_C") (uuid "p3"))
            )"#,
        )
        .unwrap();
        let trk = parse(r#"(segment (start 0 0) (end 0 5) (width 0.25) (layer "F.Cu") (net 1) (uuid "t1"))"#).unwrap();
        let via = parse(r#"(via (at 0 5) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net 1) (uuid "v1"))"#).unwrap();
        let shp = parse(r#"(gr_line (start 2 0) (end 2 3) (layer "F.Cu") (net "SIG_B") (uuid "s1"))"#).unwrap();
        let zone = parse(r#"(zone (net 1) (net_name "SIG_A") (layer "F.Cu") (uuid "z1"))"#).unwrap();

        // 3-pad cyclic swap: p1(A)->B, p2(B)->C, p3(C)->A.
        let (fps, cop, n) = plan_swap_pad_nets(
            &nets,
            &[fp],
            &[trk, via, shp, zone],
            &[(0, 0), (0, 1), (0, 2)],
            &[
                vec![SwapTarget::Copper(0), SwapTarget::Copper(1), SwapTarget::Copper(3)],
                vec![SwapTarget::Copper(2)],
                vec![],
            ],
            false,
            false,
        )
        .unwrap();
        // 3 pads + trk + via + shp = 6 changed (zone ignored!).
        assert_eq!(n, 6);
        assert_eq!(fps.len(), 1);
        assert_eq!(cop.len(), 3);
        let pads: Vec<_> = fps[0].all("pad").collect();
        assert_eq!(pads[0].get("net").unwrap().arg(1), "SIG_B");
        assert_eq!(pads[1].get("net").unwrap().arg(1), "SIG_C");
        assert_eq!(pads[2].get("net").unwrap().arg(1), "SIG_A");
        // Track & via moved from net 1 -> net 2; gr_line kept name-only `(net "SIG_C")`.
        assert_eq!(cop[0].get("net").unwrap().arg(0), "2");
        assert_eq!(cop[1].get("net").unwrap().arg(0), "2");
        assert_eq!(cop[2].get("net").unwrap().arg(0), "SIG_C");
    }

    #[test]
    fn swap_pad_nets_refuses_conflicts_and_locked_items_and_handles_unconnected() {
        let nets = board_nets();
        let fp = parse(
            r#"(footprint "R1" (at 0 0) (uuid "fp-r")
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "SIG_A") (uuid "p1"))
                (pad "2" smd rect (at 2 0) (size 1 1) (layers "F.Cu") (net 2 "SIG_B") (uuid "p2"))
                (pad "3" smd rect (at 4 0) (size 1 1) (layers "F.Cu") (uuid "p3"))
            )"#,
        )
        .unwrap();
        let locked_trk = parse(r#"(segment (start 0 0) (end 0 5) (width 0.25) (layer "F.Cu") (net 1) (locked yes) (uuid "lt"))"#).unwrap();

        // Locked connected track -> refused.
        assert!(
            plan_swap_pad_nets(
                &nets,
                std::slice::from_ref(&fp),
                std::slice::from_ref(&locked_trk),
                &[(0, 0), (0, 1)],
                &[vec![SwapTarget::Copper(0)], vec![]],
                false,
                false,
            )
            .is_err()
        );

        // Conflicting target nets (same track connected to two pads swapping to different nets) -> refused.
        let shared_trk = parse(r#"(segment (start 0 0) (end 4 0) (width 0.25) (layer "F.Cu") (net 1) (uuid "st"))"#).unwrap();
        let fp_dup = parse(
            r#"(footprint "R2" (at 0 0) (uuid "fp-d")
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "SIG_A") (uuid "p1"))
                (pad "2" smd rect (at 2 0) (size 1 1) (layers "F.Cu") (net 1 "SIG_A") (uuid "p2"))
                (pad "3" smd rect (at 4 0) (size 1 1) (layers "F.Cu") (net 2 "SIG_B") (uuid "p3"))
            )"#,
        )
        .unwrap();
        // p1(A)->A, p2(A)->B, p3(B)->A: shared_trk connected to both p1 and p2 gets conflicting A vs B!
        assert!(
            plan_swap_pad_nets(
                &nets,
                &[fp_dup],
                &[shared_trk],
                &[(0, 0), (0, 1), (0, 2)],
                &[vec![SwapTarget::Copper(0)], vec![SwapTarget::Copper(0)], vec![]],
                false,
                false,
            )
            .is_err()
        );

        // Swapping SIG_A pad with unconnected pad removes `(net ...)` from pad 1 and sets SIG_A on pad 3.
        let (fps_u, _, n_u) = plan_swap_pad_nets(
            &nets,
            &[fp],
            &[],
            &[(0, 0), (0, 2)],
            &[vec![], vec![]],
            false,
            false,
        )
        .unwrap();
        assert_eq!(n_u, 2);
        let pads: Vec<_> = fps_u[0].all("pad").collect();
        assert!(pads[0].get("net").is_none());
        assert_eq!(pads[2].get("net").unwrap().arg(1), "SIG_A");
    }

    #[test]
    fn swap_pad_nets_astra2_controls_unselected_locked_pad_and_pre_prompt_conflict() {
        let nets = board_nets();
        let fp1 = parse(
            r#"(footprint "U1" (at 0 0) (property "Reference" "U1") (uuid "fp-u1")
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "SIG_A") (uuid "p1"))
                (pad "2" smd rect (at 2 0) (size 1 1) (layers "F.Cu") (net 2 "SIG_B") (uuid "p2"))
            )"#,
        )
        .unwrap();
        let fp2 = parse(
            r#"(footprint "R2" (at 10 0) (property "Reference" "R2") (uuid "fp-r2")
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "SIG_A") (locked yes) (uuid "p-r2-1"))
            )"#,
        )
        .unwrap();
        let trk = parse(r#"(segment (start 0 0) (end 10 0) (width 0.25) (layer "F.Cu") (net 1) (uuid "t-a"))"#).unwrap();

        // Inspect reports unique connected pad "R2:1" once (even if reachable twice).
        let labels = inspect_swap_pad_nets(
            &nets,
            &[fp1.clone(), fp2.clone()],
            std::slice::from_ref(&trk),
            &[(0, 0), (0, 1)],
            &[vec![SwapTarget::Copper(0), SwapTarget::Pad { fp: 1, pad: 0 }, SwapTarget::Pad { fp: 1, pad: 0 }], vec![]],
        )
        .unwrap();
        assert_eq!(labels, vec!["R2:1"]);

        // Default Ignore (`include_connected_pads = false`) swaps U1:1, U1:2 and the trace, leaving locked R2:1 alone!
        let (fps_ign, cop_ign, n_ign) = plan_swap_pad_nets(
            &nets,
            &[fp1.clone(), fp2.clone()],
            std::slice::from_ref(&trk),
            &[(0, 0), (0, 1)],
            &[vec![SwapTarget::Copper(0), SwapTarget::Pad { fp: 1, pad: 0 }], vec![]],
            false,
            false,
        )
        .unwrap();
        assert_eq!(n_ign, 3);
        assert_eq!(fps_ign.len(), 1); // Only U1 changed, R2 untouched!
        assert_eq!(cop_ign[0].get("net").unwrap().arg(0), "2");

        // Swap All (`include_connected_pads = true`) refuses because R2:1 is locked.
        assert!(
            plan_swap_pad_nets(
                &nets,
                &[fp1, fp2],
                &[trk],
                &[(0, 0), (0, 1)],
                &[vec![SwapTarget::Copper(0), SwapTarget::Pad { fp: 1, pad: 0 }], vec![]],
                true,
                false,
            )
            .is_err()
        );

        // Pre-prompt conflict: A1, A2, B sharing a trace conflicts in `inspect_swap_pad_nets` BEFORE prompting!
        let fp_dup = parse(
            r#"(footprint "U2" (at 0 0) (property "Reference" "U2") (uuid "fp-u2")
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "SIG_A") (uuid "p1"))
                (pad "2" smd rect (at 2 0) (size 1 1) (layers "F.Cu") (net 1 "SIG_A") (uuid "p2"))
                (pad "3" smd rect (at 4 0) (size 1 1) (layers "F.Cu") (net 2 "SIG_B") (uuid "p3"))
            )"#,
        )
        .unwrap();
        let shared = parse(r#"(segment (start 0 0) (end 2 0) (width 0.25) (layer "F.Cu") (net 1) (uuid "st"))"#).unwrap();
        assert!(
            inspect_swap_pad_nets(
                &nets,
                &[fp_dup],
                &[shared],
                &[(0, 0), (0, 1), (0, 2)],
                &[vec![SwapTarget::Copper(0)], vec![SwapTarget::Copper(0)], vec![]],
            )
            .is_err()
        );

        // Quoted `(net "0")` is a named net, NOT unconnected!
        let root_zero = parse(r#"(kicad_pcb (net 0 "") (net 5 "0") (net 6 "SIG"))"#).unwrap();
        let nets_zero = NetTable::from_board_root(&root_zero);
        let pad_named_zero = parse(r#"(pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "0"))"#).unwrap();
        let pad_unconn = parse(r#"(pad "2" smd rect (at 2 0) (size 1 1) (layers "F.Cu") (net 0))"#).unwrap();
        assert!(!nets_zero.read_item_net(&pad_named_zero).is_unconnected());
        assert_eq!(nets_zero.read_item_net(&pad_named_zero).name, "0");
        assert!(nets_zero.read_item_net(&pad_unconn).is_unconnected());
    }

    #[test]
    fn connected_copper_islands_astra2_four_geometry_controls() {
        let nets = board_nets();
        // (1) Rect 3x0.4 mm at origin must NOT reach a 0.2 mm track from (-5, 1) to (5, 1) across 0.7 mm gap.
        let fp_rect = parse(
            r#"(footprint "U" (at 0 0) (pad "1" smd rect (at 0 0) (size 3 0.4) (layers "F.Cu") (net 1 "SIG_A")))"#,
        )
        .unwrap();
        let trk_far = parse(
            r#"(segment (start -5 1) (end 5 1) (width 0.2) (layer "F.Cu") (net 1))"#,
        )
        .unwrap();
        let isl1 = connected_copper_islands(&nets, &[fp_rect], &[trk_far], &[(0, 0)]);
        assert!(isl1[0].is_empty(), "3x0.4 pad should not reach track at y=1");

        // (2) 1x1 pad at origin must NOT reach semicircle (-5, 0) via (0, 5) to (5, 0).
        let fp_sq = parse(
            r#"(footprint "U" (at 0 0) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "SIG_A")))"#,
        )
        .unwrap();
        let arc = parse(
            r#"(arc (start -5 0) (mid 0 5) (end 5 0) (width 0.2) (layer "F.Cu") (net 1))"#,
        )
        .unwrap();
        let isl2 = connected_copper_islands(&nets, std::slice::from_ref(&fp_sq), &[arc], &[(0, 0)]);
        assert!(isl2[0].is_empty(), "1x1 pad at origin should not reach semicircle arc");

        // (3) 1x1 pad at origin must NOT reach unfilled gr_circle centered at origin, radius 5.
        let circle = parse(
            r#"(gr_circle (center 0 0) (end 5 0) (stroke (width 0.2) (type solid)) (fill none) (layer "F.Cu") (net 1))"#,
        )
        .unwrap();
        let isl3 = connected_copper_islands(&nets, std::slice::from_ref(&fp_sq), &[circle], &[(0, 0)]);
        assert!(isl3[0].is_empty(), "1x1 pad at origin should not reach unfilled circle of radius 5");

        // (4) Through via at origin `(layers "F.Cu" "B.Cu")` MUST reach an In1.Cu trace starting at origin.
        let via = parse(
            r#"(via (at 0 0) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net 1))"#,
        )
        .unwrap();
        let in1_trk = parse(
            r#"(segment (start 0 0) (end 5 0) (width 0.2) (layer "In1.Cu") (net 1))"#,
        )
        .unwrap();
        let isl4 = connected_copper_islands(&nets, &[fp_sq], &[via, in1_trk], &[(0, 0)]);
        assert!(isl4[0].contains(&SwapTarget::Copper(0)), "pad should reach through via");
        assert!(isl4[0].contains(&SwapTarget::Copper(1)), "through via should reach In1.Cu trace");
    }

    #[test]
    #[ignore = "needs libkicad_blood"]
    fn real_engine_swap_pad_nets_reaches_unselected_pad_and_gr_line_not_zone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("swap_test.kicad_pcb");
        let board = r#"(kicad_pcb
	(version 20260206)
	(generator "pcbnew")
	(generator_version "10.0")
	(general (thickness 1.6))
	(paper "A4")
	(layers (0 "F.Cu" signal) (2 "B.Cu" signal))
	(setup)
	(net 0 "")
	(net 1 "SIG_A")
	(net 2 "SIG_B")
	(footprint "U1"
		(layer "F.Cu")
		(uuid "11111111-1111-1111-1111-111111111111")
		(at 10 10)
		(property "Reference" "U1" (at 0 0 0) (layer "F.SilkS"))
		(pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "SIG_A") (uuid "aaaaaaaa-0000-0000-0000-000000000001"))
		(pad "2" smd rect (at 0 5) (size 1 1) (layers "F.Cu") (net 2 "SIG_B") (uuid "bbbbbbbb-0000-0000-0000-000000000002"))
	)
	(footprint "U2"
		(layer "F.Cu")
		(uuid "22222222-2222-2222-2222-222222222222")
		(at 20 10)
		(property "Reference" "U2" (at 0 0 0) (layer "F.SilkS"))
		(pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "SIG_A") (uuid "aaaaaaaa-0000-0000-0000-000000000003"))
	)
	(footprint "U3"
		(layer "F.Cu")
		(uuid "33333333-3333-3333-3333-333333333333")
		(at 50 50)
		(property "Reference" "U3" (at 0 0 0) (layer "F.SilkS"))
		(pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "SIG_A") (uuid "aaaaaaaa-0000-0000-0000-000000000004"))
	)
	(footprint "U4"
		(layer "B.Cu")
		(uuid "44444444-4444-4444-4444-444444444444")
		(at 20 10)
		(property "Reference" "U4" (at 0 0 0) (layer "B.SilkS"))
		(pad "1" smd rect (at 0 0) (size 1 1) (layers "B.Cu") (net 1 "SIG_A") (uuid "aaaaaaaa-0000-0000-0000-000000000005"))
	)
	(segment (start 10 10) (end 20.1 10) (width 0.25) (layer "F.Cu") (net 1) (uuid "cccccccc-0000-0000-0000-000000000001"))
	(gr_line (start 10 10) (end 10 12) (stroke (width 0.2) (type solid)) (layer "F.Cu") (net 1) (uuid "dddddddd-0000-0000-0000-000000000001"))
)
"#;
        std::fs::write(&path, board).unwrap();
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let scene = doc.scene().unwrap();
        let fp_u1 = doc.find("11111111-1111-1111-1111-111111111111").unwrap();
        let mut u1_pads = Vec::new();
        for &(_, pid) in scene.pieces.iter() {
            if crate::engine::is_pad(pid)
                && doc.owner(pid).ok() == Some(fp_u1)
                && !u1_pads.contains(&pid)
            {
                u1_pads.push(pid);
            }
        }
        assert_eq!(u1_pads.len(), 2);

        // 1. Pre-prompt inspection reaches unselected U2:1 (via trace) and does NOT reach isolated U3:1!
        let labels = doc.inspect_swap_pad_nets(&u1_pads).unwrap();
        assert_eq!(labels, vec!["U2:1"]);

        // 2. Swap with `include_connected_pads = false` (Ignore): swaps U1:1, U1:2, trace, and gr_line,
        // leaving U2:1 and U3:1 on SIG_A.
        let n = doc.swap_pad_nets(&u1_pads, false).unwrap();
        assert_eq!(n, 4);
        let root = parse(&doc.text().unwrap()).unwrap();
        let trk = root.all("segment").next().unwrap();
        let gr = root.all("gr_line").next().unwrap();
        let nets = NetTable::from_board_root(&root);
        assert_eq!(nets.read_item_net(trk).name, "SIG_B");
        assert_eq!(nets.read_item_net(gr).name, "SIG_B");
        let fp_u2 = root.all("footprint").find(|f| f.arg(0) == "U2").unwrap();
        assert_eq!(nets.read_item_net(fp_u2.all("pad").next().unwrap()).name, "SIG_A");
    }

    #[test]
    fn swap_gate_nets_covers_shared_pin_conflict_locked_unchanged_prompt_suppression_and_dups() {
        let nets = NetTable::from_board_root(
            &parse(r#"(kicad_pcb (net 0 "") (net 1 "X") (net 2 "Y") (net 3 "Z") (net 4 "W"))"#).unwrap(),
        );

        // 1. Shared pin conflict: A=(1,9), B=(9,2), nets 1=X, 9=X, 2=Y -> 9 gets X and Y -> refuse before prompt.
        let fp_conflict = parse(
            r#"(footprint "U1" (at 0 0) (property "Reference" "U1")
                (units (unit (name "A") (pins "1" "9")) (unit (name "B") (pins "9" "2")))
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "X"))
                (pad "9" smd rect (at 2 0) (size 1 1) (layers "F.Cu") (net 1 "X"))
                (pad "2" smd rect (at 4 0) (size 1 1) (layers "F.Cu") (net 2 "Y")))"#,
        )
        .unwrap();
        assert!(inspect_swap_gate_nets(&nets, &[fp_conflict], &[], &[(0, 0), (0, 2)]).is_err());

        // 2. Shared locked pin unchanged: A=(1,9), B=(2,9), 9 is locked on Z -> must NOT block!
        let fp_shared_ok = parse(
            r#"(footprint "U1" (at 0 0) (property "Reference" "U1")
                (units (unit (name "A") (pins "1" "9")) (unit (name "B") (pins "2" "9")))
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "X"))
                (pad "2" smd rect (at 2 0) (size 1 1) (layers "F.Cu") (net 2 "Y"))
                (pad "9" smd rect (at 4 0) (size 1 1) (layers "F.Cu") (locked yes) (net 3 "Z")))"#,
        )
        .unwrap();
        let (fps, _, changed) =
            plan_swap_gate_nets(&nets, &[fp_shared_ok], &[], &[(0, 0), (0, 1)], false, false).unwrap();
        assert_eq!(changed, 2);
        assert_eq!(nets.read_item_net(fps[0].all("pad").nth(0).unwrap()).name, "Y");
        assert_eq!(nets.read_item_net(fps[0].all("pad").nth(1).unwrap()).name, "X");
        assert_eq!(nets.read_item_net(fps[0].all("pad").nth(2).unwrap()).name, "Z");

        // 3. Selecting only 1 and 2 suppresses prompts for all pads in both units (3, 4), while
        // still prompting for external U2:1 connected via trace to pad 3; also duplicate pad "1"
        // resolves to first in file order.
        let fp_two_gates = parse(
            r#"(footprint "U1" (at 0 0) (property "Reference" "U1")
                (units (unit (name "A") (pins "1" "3")) (unit (name "B") (pins "2" "4")))
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "X"))
                (pad "1" smd rect (at 0 5) (size 1 1) (layers "F.Cu") (net 3 "Z"))
                (pad "2" smd rect (at 2 0) (size 1 1) (layers "F.Cu") (net 2 "Y"))
                (pad "3" smd rect (at 10 0) (size 1 1) (layers "F.Cu") (net 3 "Z"))
                (pad "4" smd rect (at 12 0) (size 1 1) (layers "F.Cu") (net 4 "W")))"#,
        )
        .unwrap();
        let fp_ext = parse(
            r#"(footprint "U2" (at 20 0) (property "Reference" "U2")
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 3 "Z")))"#,
        )
        .unwrap();
        let seg = parse(r#"(segment (start 10 0) (end 20 0) (width 0.25) (layer "F.Cu") (net 3))"#).unwrap();
        let labels = inspect_swap_gate_nets(&nets, &[fp_two_gates.clone(), fp_ext.clone()], &[seg.clone()], &[(0, 0), (0, 2)]).unwrap();
        assert_eq!(labels, vec!["U2:1"]);
        let (fps, cop, changed) = plan_swap_gate_nets(
            &nets,
            &[fp_two_gates, fp_ext],
            &[seg],
            &[(0, 0), (0, 2)],
            false,
            false,
        )
        .unwrap();
        assert_eq!(changed, 5); // pads 1(first), 2, 3, 4 + seg
        assert_eq!(nets.read_item_net(fps[0].all("pad").nth(0).unwrap()).name, "Y");
        assert_eq!(nets.read_item_net(fps[0].all("pad").nth(1).unwrap()).name, "Z"); // duplicate untouched
        assert_eq!(nets.read_item_net(fps[0].all("pad").nth(2).unwrap()).name, "X");
        assert_eq!(nets.read_item_net(fps[0].all("pad").nth(3).unwrap()).name, "W");
        assert_eq!(nets.read_item_net(fps[0].all("pad").nth(4).unwrap()).name, "Z");
        assert_eq!(nets.read_item_net(&cop[0]).name, "W");

        // 4. Inherited group locks (`board_item.cpp:147-158`):
        // (a) Changing connected track locked only by enclosing group refuses both Ignore & Swap All
        //     for both SwapPadNets and SwapGateNets.
        let fp_u1 = parse(
            r#"(footprint "U1" (at 0 0) (property "Reference" "U1")
                (units (unit (name "A") (pins "1" "9")) (unit (name "B") (pins "2" "9")))
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "X"))
                (pad "2" smd rect (at 4 0) (size 1 1) (layers "F.Cu") (net 2 "Y"))
                (pad "9" smd rect (at 8 0) (size 1 1) (layers "F.Cu") (net 3 "Z")))"#,
        )
        .unwrap();
        let seg_x = parse(r#"(segment (start 0 0) (end 0 5) (width 0.25) (layer "F.Cu") (net 1))"#).unwrap();
        let seg_z = parse(r#"(segment (start 8 0) (end 8 5) (width 0.25) (layer "F.Cu") (net 3))"#).unwrap();
        let mut lock_seg_x = InheritedLocks::default();
        lock_seg_x.copper.insert(0);
        for include_connected in [false, true] {
            assert!(
                plan_swap_pad_nets_with_locks(
                    &nets,
                    &[fp_u1.clone()],
                    &[seg_x.clone()],
                    &[(0, 0), (0, 1)],
                    &[vec![SwapTarget::Copper(0)], vec![]],
                    &lock_seg_x,
                    include_connected,
                    false,
                )
                .is_err()
            );
            assert!(
                plan_swap_gate_nets_with_locks(
                    &nets,
                    &[fp_u1.clone()],
                    &[seg_x.clone(), seg_z.clone()],
                    &[(0, 0), (0, 1)],
                    &lock_seg_x,
                    include_connected,
                    false,
                )
                .is_err()
            );
        }

        // (b) Positive control: unchanged connected track in a locked group on unchanged shared pin 9
        //     must NOT block SwapGateNets.
        let mut lock_seg_z = InheritedLocks::default();
        lock_seg_z.copper.insert(1);
        let (_, cop_ok, changed_ok) = plan_swap_gate_nets_with_locks(
            &nets,
            &[fp_u1],
            &[seg_x, seg_z],
            &[(0, 0), (0, 1)],
            &lock_seg_z,
            false,
            false,
        )
        .unwrap();
        assert_eq!(changed_ok, 3); // pad 1, pad 2, seg_x; seg_z unchanged
        assert_eq!(cop_ok.len(), 1);
        assert_eq!(nets.read_item_net(&cop_ok[0]).name, "Y");
    }
}
