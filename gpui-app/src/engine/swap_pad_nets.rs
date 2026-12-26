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

/// Pure planner for `EDIT_TOOL::SwapPadNets` (`edit_tool_move_fct.cpp:274-435`):
/// - `selected_pads`: ordered list of `(fp_index, pad_index)` in selection order (len >= 2).
/// - `connected_per_selected`: for each selected pad `i`, the list of connected `SwapTarget`s
///   (excluding zones) reachable from pad `i` on its original net.
/// - `include_connected_pads`: whether non-selected pads connected to a selected pad also swap.
/// - `override_locks`: when `false`, refuses if any changing pad (or its footprint) or changing
///   connected copper item is locked.
///
/// Returns `(modified_footprints, modified_copper_items, changed_item_count)`.
pub(crate) fn plan_swap_pad_nets(
    nets: &NetTable,
    footprints: &[Sexpr],
    copper: &[Sexpr],
    selected_pads: &[(usize, usize)],
    connected_per_selected: &[Vec<SwapTarget>],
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
                    if is_locked(pad_node) || is_locked(&footprints[fp]) {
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
                    if is_locked(c) {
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
        for c in ls.items().iter().skip(1) {
            add(&c.text());
        }
    }
    out
}

struct CopperGeom {
    target: SwapTarget,
    net: NetId,
    layers: BTreeSet<String>,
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

fn geoms_touch(a: &CopperGeom, b: &CopperGeom) -> bool {
    if a.layers.is_disjoint(&b.layers) {
        return false;
    }
    let tol = a.radius.max(b.radius) + 0.02;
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
    false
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
            let radius = pad
                .get("size")
                .and_then(|s| Some(0.5 * s.num(0)?.max(s.num(1)?)))
                .unwrap_or(0.25);
            let target = SwapTarget::Pad { fp: fp_i, pad: pad_i };
            target_to_node.insert(target, nodes.len());
            nodes.push(CopperGeom {
                target,
                net,
                layers,
                pts: vec![xy],
                segs: vec![],
                radius,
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
        let mut pts = Vec::new();
        let mut segs = Vec::new();
        let mut radius = 0.05;
        match item.key() {
            "segment" | "gr_line" => {
                if let (Some(a), Some(b)) = (item.xy("start"), item.xy("end")) {
                    pts.push(a);
                    pts.push(b);
                    segs.push((a, b));
                }
                radius = item
                    .get("width")
                    .and_then(|w| w.num(0))
                    .or_else(|| item.at(&["stroke", "width"]).and_then(|w| w.num(0)))
                    .map(|w| 0.5 * w)
                    .unwrap_or(0.1);
            }
            "arc" | "gr_arc" => {
                if let Some(a) = item.xy("start") {
                    pts.push(a);
                }
                if let Some(m) = item.xy("mid") {
                    pts.push(m);
                }
                if let Some(b) = item.xy("end") {
                    pts.push(b);
                }
                if pts.len() >= 2 {
                    segs.push((pts[0], *pts.last().unwrap()));
                }
            }
            "via" => {
                if let Some(at) = item.xy("at") {
                    pts.push(at);
                }
                radius = item.get("size").and_then(|s| s.num(0)).map(|s| 0.5 * s).unwrap_or(0.3);
            }
            "gr_rect" | "gr_circle" => {
                if let Some(a) = item.xy("start").or_else(|| item.xy("center")) {
                    pts.push(a);
                }
                if let Some(b) = item.xy("end") {
                    pts.push(b);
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
        if pts.is_empty() {
            continue;
        }
        let target = SwapTarget::Copper(ci);
        target_to_node.insert(target, nodes.len());
        nodes.push(CopperGeom { target, net, layers, pts, segs, radius });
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
    ) -> R<(NetTable, Vec<Sexpr>, Vec<Sexpr>, Vec<(usize, usize)>, Vec<Vec<SwapTarget>>)> {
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

        for (i, &t) in self.items.iter().enumerate() {
            if t.parent != KB_NONE {
                continue;
            }
            let id = self.ids[i];
            if t.kind == KB_ITEM_FOOTPRINT {
                let expr = self.expression(t)?;
                fp_id_to_idx.insert(id, footprints.len());
                footprints.push(expr);
            } else {
                let Ok(expr) = self.expression(t) else { continue };
                if is_swappable_copper_key(expr.key()) {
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
        Ok((nets, footprints, copper, selected_pads, connected_per_selected))
    }

    /// Check for net conflicts and list unique non-selected connected pads (`"Ref:Number"`)
    /// before prompting the user.
    pub(super) fn inspect_swap_pad_nets(&mut self, pad_ids: &[u64]) -> R<Vec<String>> {
        let (nets, footprints, copper, selected_pads, connected_per_selected) =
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
        let (nets, footprints, copper, selected_pads, connected_per_selected) =
            self.gather_swap_context(pad_ids)?;
        let (fp_put, copper_put, changed) = plan_swap_pad_nets(
            &nets,
            &footprints,
            &copper,
            &selected_pads,
            &connected_per_selected,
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
}
