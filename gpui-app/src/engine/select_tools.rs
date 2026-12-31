//! Pure planners for KiCad-parity Selection & Find tools (`pcb_selection_tool.cpp`):
//! - `SelectSameSheet` / `SelectOnSheet` (footprints on sheet path + layer-aware connected
//!   tracks/vias up to next pad + all local-net tracks/vias/copper shapes, matching `selectConnections`)
//! - `SelectNetChain` (all tracks/vias on every net sharing a net chain, fallback to single net)
//! - `FilterSelection` (filter selected items by kind and lock state)
//! - `selectSetLasso` (polygon lasso hit testing)
use super::*;
use crate::editors::sexpr::Sexpr;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

fn nm_key(p: XY) -> (i64, i64) {
    ((p[0] * 1e6).round() as i64, (p[1] * 1e6).round() as i64)
}

/// Canonical copper layer order: `F.Cu` = 0, `In1.Cu`..=`In30.Cu` = 1..=30, `B.Cu` = 31.
fn copper_rank(name: &str) -> Option<u8> {
    if name == "F.Cu" {
        return Some(0);
    }
    if name == "B.Cu" {
        return Some(31);
    }
    let rest = name.strip_prefix("In")?.strip_suffix(".Cu")?;
    let n: u8 = rest.parse().ok()?;
    (1..=30).contains(&n).then_some(n)
}

fn collect_board_copper_layers(all_items: &[(u64, Sexpr)]) -> Vec<String> {
    let mut ranks: BTreeMap<u8, String> = BTreeMap::from([
        (0, "F.Cu".to_owned()),
        (31, "B.Cu".to_owned()),
    ]);
    let mut record = |name: &str| {
        if let Some(r) = copper_rank(name) {
            ranks.entry(r).or_insert_with(|| name.to_owned());
        }
    };
    for (_, n) in all_items {
        if let Some(l) = n.get("layer") {
            record(&l.arg(0));
        }
        if let Some(ls) = n.get("layers") {
            for j in 1..ls.items().len() {
                record(&ls.arg(j - 1));
            }
        }
        for pad in n.all("pad") {
            if let Some(ls) = pad.get("layers") {
                for j in 1..ls.items().len() {
                    record(&ls.arg(j - 1));
                }
            }
        }
    }
    ranks.into_values().collect()
}

fn pad_copper_layers(pad: &Sexpr, board_copper: &[String]) -> Vec<String> {
    let Some(ls) = pad.get("layers") else { return vec![] };
    let mut out = Vec::new();
    for j in 1..ls.items().len() {
        let tok = ls.arg(j - 1);
        if tok == "*.Cu" {
            return board_copper.to_vec();
        }
        if tok == "F&B.Cu" {
            for side in ["F.Cu", "B.Cu"] {
                if !out.iter().any(|x| x == side) {
                    out.push(side.to_owned());
                }
            }
            continue;
        }
        if copper_rank(&tok).is_some() && !out.contains(&tok) {
            out.push(tok);
        }
    }
    out
}

fn via_copper_layers(via: &Sexpr, board_copper: &[String]) -> Vec<String> {
    let Some(ls) = via.get("layers") else { return board_copper.to_vec() };
    let (a, b) = (ls.arg(0), ls.arg(1));
    let (Some(ra), Some(rb)) = (copper_rank(&a), copper_rank(&b)) else {
        return board_copper.to_vec();
    };
    let (lo, hi) = (ra.min(rb), ra.max(rb));
    board_copper
        .iter()
        .filter(|name| copper_rank(name).is_some_and(|r| r >= lo && r <= hi))
        .cloned()
        .collect()
}

/// Extract the parent sheet path from a footprint's `(path "/sheet/uuid")` field,
/// matching KiCad `footprint->GetPath().AsString().BeforeLast('/')` (or `"/"` if empty).
pub(crate) fn footprint_sheet_path(fp: &Sexpr) -> Option<String> {
    let raw = fp.get("path")?.arg(0);
    if raw.is_empty() {
        return None;
    }
    let before = match raw.rfind('/') {
        Some(0) | None => "/",
        Some(i) => &raw[..i],
    };
    Some(before.to_owned())
}

/// Extract a human-friendly label for a footprint's sheet (`Sheetname` / `Sheetfile` property).
fn footprint_sheet_label(fp: &Sexpr) -> Option<String> {
    for prop in fp.all("property") {
        if prop.arg(0) == "Sheetname" {
            let v = prop.arg(1);
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    for prop in fp.all("property") {
        if prop.arg(0) == "Sheetfile" {
            let v = prop.arg(1);
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    None
}

/// List all unique `(sheet_path, display_label)` pairs present on the board's footprints, sorted.
pub(crate) fn board_sheet_paths(all_items: &[(u64, Sexpr)]) -> Vec<(String, String)> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for (_, n) in all_items {
        if n.key() != "footprint" {
            continue;
        }
        let Some(path) = footprint_sheet_path(n) else { continue };
        let label = footprint_sheet_label(n).unwrap_or_else(|| path.clone());
        map.entry(path).or_insert(label);
    }
    map.into_iter().collect()
}

/// Resolve an item's net key across both KiCad 10/17.4 `(net "SIG")` and legacy
/// `(net 1 "SIG")` / `(net 1)` encodings. Returns `None` for unconnected / net 0.
pub(crate) fn item_net_key(n: &Sexpr, net_names: &HashMap<i32, String>) -> Option<String> {
    let net = n.get("net")?;
    let items = net.items();
    if items.len() < 2 {
        return None;
    }
    if let Some(code) = net.num(0).map(|v| v.round() as i32) {
        if code <= 0 {
            return None;
        }
        if items.len() >= 3 {
            let name = net.arg(1);
            if !name.is_empty() {
                return Some(name);
            }
        }
        return Some(
            net_names
                .get(&code)
                .cloned()
                .unwrap_or_else(|| format!("#{code}")),
        );
    }
    let name = net.arg(0);
    (!name.is_empty()).then_some(name)
}

/// Transform a footprint-local pad `(at x y)` into board coordinates using the footprint's
/// `(at fx fy [angle])`.
fn pad_board_xy(fp: &Sexpr, pad: &Sexpr) -> Option<XY> {
    let fp_at = fp.xy("at").unwrap_or([0.0, 0.0]);
    let angle_deg = fp.get("at").and_then(|a| a.num(2)).unwrap_or(0.0);
    let pad_at = pad.xy("at")?;
    let rad = -angle_deg.to_radians();
    let (s, c) = rad.sin_cos();
    Some([
        fp_at[0] + pad_at[0] * c - pad_at[1] * s,
        fp_at[1] + pad_at[0] * s + pad_at[1] * c,
    ])
}

/// Collect `(net_key, board_xy, copper_layers)` for every connected pad on a footprint.
fn footprint_pads(
    fp: &Sexpr,
    net_names: &HashMap<i32, String>,
    board_copper: &[String],
) -> Vec<(String, Option<XY>, Vec<String>)> {
    fp.all("pad")
        .filter_map(|pad| {
            let net = item_net_key(pad, net_names)?;
            let layers = pad_copper_layers(pad, board_copper);
            Some((net, pad_board_xy(fp, pad), layers))
        })
        .collect()
}

fn is_board_shape(key: &str) -> bool {
    matches!(
        key,
        "gr_line" | "gr_arc" | "gr_rect" | "gr_circle" | "gr_poly" | "gr_curve"
    )
}

type LayerPt = (String, String, (i64, i64));

/// Select all footprints on `sheet_path`, plus:
/// 1. Layer-aware connected tracks/arcs/vias walked from the sheet's pads up to the next pad
///    on the same copper layer (`STOP_AT_PAD`, `pcb_selection_tool.cpp:2550-2673, 3247`);
/// 2. All tracks, arcs, vias, and copper shapes (`PCB_SHAPE_T`) on nets whose pads belong
///    exclusively to footprints on `sheet_path` (`pcb_selection_tool.cpp:3250-3285`).
pub(crate) fn select_on_sheet(
    all_items: &[(u64, Sexpr)],
    sheet_path: &str,
    net_names: &HashMap<i32, String>,
) -> Vec<u64> {
    let board_copper = collect_board_copper_layers(all_items);
    let mut selected_set: HashSet<u64> = HashSet::new();
    let mut out: Vec<u64> = Vec::new();
    let mut sheet_nets: HashSet<String> = HashSet::new();
    let mut other_nets: HashSet<String> = HashSet::new();
    let mut start_points: HashSet<LayerPt> = HashSet::new();
    let mut stop_pad_points: HashSet<LayerPt> = HashSet::new();

    for (id, n) in all_items {
        if n.key() != "footprint" {
            continue;
        }
        let on_sheet = footprint_sheet_path(n).as_deref() == Some(sheet_path);
        if on_sheet && selected_set.insert(*id) {
            out.push(*id);
        }
        for (net, xy, layers) in footprint_pads(n, net_names, &board_copper) {
            if on_sheet {
                sheet_nets.insert(net.clone());
                if let Some(p) = xy {
                    let k = nm_key(p);
                    for layer in layers {
                        start_points.insert((net.clone(), layer, k));
                    }
                }
            } else {
                other_nets.insert(net.clone());
                if let Some(p) = xy {
                    let k = nm_key(p);
                    for layer in layers {
                        stop_pad_points.insert((net.clone(), layer, k));
                    }
                }
            }
        }
    }

    // 1. Layer-aware walk of connected tracks/arcs/vias from sheet pads, stopping at pads on the same layer.
    if !start_points.is_empty() {
        let mut by_point: HashMap<LayerPt, Vec<(u64, Vec<LayerPt>)>> = HashMap::new();
        for (id, n) in all_items {
            let Some(net) = item_net_key(n, net_names) else { continue };
            if !sheet_nets.contains(&net) {
                continue;
            }
            match n.key() {
                "segment" | "arc" | "gr_line" | "gr_arc" => {
                    let Some(layer) = n.get("layer").map(|l| l.arg(0)) else { continue };
                    if copper_rank(&layer).is_none() {
                        continue;
                    }
                    let (Some(a), Some(b)) = (n.xy("start"), n.xy("end")) else { continue };
                    let pa = (net.clone(), layer.clone(), nm_key(a));
                    let pb = (net, layer, nm_key(b));
                    by_point.entry(pa.clone()).or_default().push((*id, vec![pb.clone()]));
                    by_point.entry(pb).or_default().push((*id, vec![pa]));
                }
                "via" => {
                    let Some(at) = n.xy("at") else { continue };
                    let k = nm_key(at);
                    let span = via_copper_layers(n, &board_copper);
                    let nodes: Vec<LayerPt> = span
                        .into_iter()
                        .map(|layer| (net.clone(), layer, k))
                        .collect();
                    for node in &nodes {
                        let others: Vec<LayerPt> = nodes
                            .iter()
                            .filter(|o| *o != node)
                            .cloned()
                            .collect();
                        by_point.entry(node.clone()).or_default().push((*id, others));
                    }
                }
                _ => {}
            }
        }

        let mut queue: VecDeque<LayerPt> = start_points.iter().cloned().collect();
        let mut visited: HashSet<LayerPt> = start_points.clone();
        while let Some(key) = queue.pop_front() {
            let Some(neighbors) = by_point.get(&key) else { continue };
            for (id, nexts) in neighbors {
                if selected_set.insert(*id) {
                    out.push(*id);
                }
                for next in nexts {
                    if stop_pad_points.contains(next) || start_points.contains(next) {
                        continue;
                    }
                    if visited.insert(next.clone()) {
                        queue.push_back(next.clone());
                    }
                }
            }
        }
    }

    // 2. Include all tracks, arcs, vias, and copper shapes on strictly local nets.
    let local_nets: HashSet<String> = sheet_nets.difference(&other_nets).cloned().collect();
    if !local_nets.is_empty() {
        for (id, n) in all_items {
            if (matches!(n.key(), "segment" | "arc" | "via") || is_board_shape(n.key()))
                && let Some(net) = item_net_key(n, net_names)
                && local_nets.contains(&net)
                && selected_set.insert(*id)
            {
                out.push(*id);
            }
        }
    }
    out
}

/// Select all footprints and connected/local copper on the same hierarchical sheet as the first
/// selected footprint (`PCB_SELECTION_TOOL::selectSameSheet`).
pub(crate) fn select_same_sheet(
    all_items: &[(u64, Sexpr)],
    selected: &[u64],
    net_names: &HashMap<i32, String>,
) -> R<Vec<u64>> {
    let Some(&first) = selected.first() else {
        return Err("Select Same Sheet: select a footprint first".into());
    };
    let Some((_, fp)) = all_items.iter().find(|(id, _)| *id == first) else {
        return Err("Select Same Sheet: selected item not found".into());
    };
    if fp.key() != "footprint" {
        return Err("Select Same Sheet: first selected item must be a footprint".into());
    }
    let Some(sheet_path) = footprint_sheet_path(fp) else {
        return Err("Select Same Sheet: selected footprint has no sheet path".into());
    };
    Ok(select_on_sheet(all_items, &sheet_path, net_names))
}

/// Select all tracks & vias belonging to every net in the same net chain(s) as the selected
/// connected items; falls back to single-net selection when a net has no chain
/// (`PCB_SELECTION_TOOL::selectNetChain`).
/// Parse top-level `(net <code> "<name>")` declarations from a `.kicad_pcb` root S-expression.
pub(crate) fn parse_board_nets(root: &Sexpr) -> HashMap<i32, String> {
    let mut out = HashMap::new();
    for net in root.all("net") {
        let code = net.arg(0);
        let name = net.arg(1);
        if let Ok(c) = code.parse::<i32>()
            && !name.is_empty()
        {
            out.insert(c, name);
        }
    }
    out
}

/// Parse KiCad 17.4 `(net_chains (net_chain (name "...") (members ...)))` from a `.kicad_pcb`
/// root S-expression. Supports both `(net "<name>")` / `(net <code>)` and legacy
/// `(member (net ...))` entries (`pcb_io_kicad_sexpr_parser.cpp:3654`).
pub(crate) fn parse_board_net_chains(
    root: &Sexpr,
    net_names: &HashMap<i32, String>,
) -> HashMap<String, Vec<String>> {
    let mut chains: HashMap<String, Vec<String>> = HashMap::new();
    let resolve_net = |n: &Sexpr| -> Option<String> {
        let raw = n.arg(0);
        if raw.is_empty() {
            return None;
        }
        if let Ok(code) = raw.parse::<i32>() {
            if let Some(mapped) = net_names.get(&code) {
                return Some(mapped.clone());
            }
        }
        Some(raw)
    };
    for block in root.all("net_chains") {
        for chain in block.all("net_chain") {
            let Some(name_node) = chain.get("name") else { continue };
            let name = name_node.arg(0);
            if name.is_empty() {
                continue;
            }
            let Some(members) = chain.get("members") else { continue };
            let mut nets = Vec::new();
            for item in members.items().iter().skip(1) {
                match item.key() {
                    "net" => {
                        if let Some(n) = resolve_net(item) {
                            nets.push(n);
                        }
                    }
                    "member" => {
                        if let Some(net_node) = item.get("net")
                            && let Some(n) = resolve_net(net_node)
                        {
                            nets.push(n);
                        }
                    }
                    _ => {}
                }
            }
            if !nets.is_empty() {
                chains.entry(name).or_default().extend(nets);
            }
        }
    }
    chains
}

/// `pcbnew.InteractiveSelection.SelectNetChain`:
/// Given selected items (plus any extra nets resolved from selected pads) and the board's
/// `net_chains`, select all copper tracks/arcs/vias/shapes (`PCB_TRACE_T`, `PCB_ARC_T`,
/// `PCB_VIA_T`, `PCB_SHAPE_T`) belonging to any net in the same net chain(s). If a selected
/// net is not in any chain, falls back to selecting all items on that single net (matching
/// KiCad `pcb_selection_tool.cpp:3125`).
pub(crate) fn select_net_chain(
    all_items: &[(u64, Sexpr)],
    selected: &[u64],
    extra_selected_nets: &[String],
    net_names: &HashMap<i32, String>,
    net_chains: &HashMap<String, Vec<String>>,
) -> R<Vec<u64>> {
    if selected.is_empty() && extra_selected_nets.is_empty() {
        return Err("Select Net Chain: select a track, via, or pad first".into());
    }
    let by_id: HashMap<u64, &Sexpr> = all_items.iter().map(|(id, n)| (*id, n)).collect();

    let mut chain_of_net: HashMap<&str, &str> = HashMap::new();
    for (chain, members) in net_chains {
        for m in members {
            chain_of_net.insert(m.as_str(), chain.as_str());
        }
    }

    let mut target_nets: HashSet<String> = HashSet::new();
    let mut add_net = |net: String| {
        if let Some(&chain) = chain_of_net.get(net.as_str())
            && let Some(members) = net_chains.get(chain)
        {
            for m in members {
                target_nets.insert(m.clone());
            }
        } else {
            target_nets.insert(net);
        }
    };
    for &id in selected {
        let Some(&node) = by_id.get(&id) else { continue };
        if let Some(net) = item_net_key(node, net_names) {
            add_net(net);
        }
    }
    for net in extra_selected_nets {
        if !net.is_empty() {
            add_net(net.clone());
        }
    }
    if target_nets.is_empty() {
        return Err("Select Net Chain: no connected net in selection".into());
    }
    let out: Vec<u64> = all_items
        .iter()
        .filter(|(_, n)| {
            matches!(
                n.key(),
                "segment" | "arc" | "via" | "gr_line" | "gr_arc" | "gr_rect" | "gr_circle" | "gr_poly" | "gr_curve"
            ) && item_net_key(n, net_names).is_some_and(|name| target_nets.contains(&name))
        })
        .map(|(id, _)| *id)
        .collect();
    Ok(out)
}

/// Board-level selection operation executed by `Document::board_select`.
#[derive(Clone, Debug)]
pub(crate) enum BoardSelectOp {
    SameSheet(Vec<u64>),
    OnSheet(String),
    NetChain(Vec<u64>),
    Filter(Vec<u64>, Picks),
}

/// What Filter Selected Items leaves selected: `DIALOG_FILTER_SELECTION::OPTIONS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Picks {
    pub footprints: bool,
    pub locked_footprints: bool,
    pub tracks: bool,
    pub vias: bool,
    pub zones: bool,
    pub drawings: bool,
    pub outline: bool,
    pub texts: bool,
}
impl Default for Picks {
    fn default() -> Self {
        Self { footprints: true, locked_footprints: true, tracks: true, vias: true, zones: true, drawings: true, outline: true, texts: true }
    }
}
impl Picks {
    /// `itemIsIncludedByFilter`. What it does not name, as pads, groups, pictures and barcodes, does not stay.
    pub(crate) fn keep(self, n: &Sexpr) -> bool {
        match n.key() {
            "footprint" => self.footprints && (self.locked_footprints || !n.flag("locked")),
            "segment" | "arc" => self.tracks,
            "via" => self.vias,
            "zone" => self.zones,
            "gr_text" | "gr_text_box" | "fp_text" | "fp_text_box" | "property" | "table" | "table_cell" | "drill_chart" | "drill_map" | "stackup_table" => self.texts,
            "target" | "dimension" if n.get("layer").is_some_and(|l| l.arg(0) == "Edge.Cuts") => self.outline,
            "target" | "dimension" | "grid" => self.drawings,
            k if k.starts_with("gr_") || k.starts_with("fp_") => {
                if n.get("layer").is_some_and(|l| l.arg(0) == "Edge.Cuts") { self.outline } else { self.drawings }
            }
            _ => false,
        }
    }
}

/// Ray-casting point-in-polygon test for `common.Interactive.selectSetLasso`.
pub(crate) fn point_in_polygon(p: XY, poly: &[XY]) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (xi, yi) = (poly[i][0], poly[i][1]);
        let (xj, yj) = (poly[j][0], poly[j][1]);
        if ((yi > p[1]) != (yj > p[1]))
            && (p[0] < (xj - xi) * (p[1] - yi) / (yj - yi) + xi)
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn orient2d(a: XY, b: XY, c: XY) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn on_segment(a: XY, b: XY, p: XY) -> bool {
    const EPS: f64 = 1e-9;
    p[0] >= a[0].min(b[0]) - EPS
        && p[0] <= a[0].max(b[0]) + EPS
        && p[1] >= a[1].min(b[1]) - EPS
        && p[1] <= a[1].max(b[1]) + EPS
}

fn segments_intersect(a: XY, b: XY, c: XY, d: XY) -> bool {
    const EPS: f64 = 1e-9;
    let o1 = orient2d(a, b, c);
    let o2 = orient2d(a, b, d);
    let o3 = orient2d(c, d, a);
    let o4 = orient2d(c, d, b);
    if ((o1 > EPS && o2 < -EPS) || (o1 < -EPS && o2 > EPS))
        && ((o3 > EPS && o4 < -EPS) || (o3 < -EPS && o4 > EPS))
    {
        return true;
    }
    (o1.abs() <= EPS && on_segment(a, b, c))
        || (o2.abs() <= EPS && on_segment(a, b, d))
        || (o3.abs() <= EPS && on_segment(c, d, a))
        || (o4.abs() <= EPS && on_segment(c, d, b))
}

/// KiCad `pcb_selection_tool.cpp:1597-1604`: clockwise polygon (positive signed area in Y-down
/// world coordinates) selects enclosed items (`false`), counterclockwise or zero area selects
/// touching items (`true`), reversing nonzero area when the board view is flipped (`IsMirroredX`).
pub(crate) fn lasso_touching(poly: &[XY], flipped: bool) -> bool {
    if poly.len() < 3 {
        return true;
    }
    let mut area2 = 0.0;
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        area2 += a[0] * b[1] - b[0] * a[1];
    }
    let mut is_clockwise = area2 > 0.0;
    if flipped && area2 != 0.0 {
        is_clockwise = !is_clockwise;
    }
    !is_clockwise
}

fn point_to_segment_dist(p: XY, a: XY, b: XY) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-18 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
    (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy))
}

/// Test a line/track segment `(a, b)` with half-width `half_w` directly against a lasso polygon.
/// In touching mode (`crossing`), a lasso over an empty corner of a diagonal segment's AABB
/// returns `false` (matching KiCad `pcb_track.cpp:3117`).
pub(crate) fn lasso_hits_segment(a: XY, b: XY, half_w: f64, poly: &[XY], crossing: bool) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let edge_hits = (0..poly.len()).any(|i| {
        let p0 = poly[i];
        let p1 = poly[(i + 1) % poly.len()];
        segments_intersect(a, b, p0, p1)
    });
    if !crossing {
        if !point_in_polygon(a, poly) || !point_in_polygon(b, poly) || edge_hits {
            return false;
        }
        if half_w > 0.0 {
            const EPS: f64 = 1e-9;
            for i in 0..poly.len() {
                let p0 = poly[i];
                let p1 = poly[(i + 1) % poly.len()];
                if point_to_segment_dist(p0, a, b) < half_w - EPS
                    || point_to_segment_dist(a, p0, p1) < half_w - EPS
                    || point_to_segment_dist(b, p0, p1) < half_w - EPS
                {
                    return false;
                }
            }
        }
        true
    } else {
        if point_in_polygon(a, poly) || point_in_polygon(b, poly) || edge_hits {
            return true;
        }
        if half_w > 0.0 {
            if poly.iter().any(|&v| point_to_segment_dist(v, a, b) <= half_w) {
                return true;
            }
            if (0..poly.len()).any(|i| {
                let p0 = poly[i];
                let p1 = poly[(i + 1) % poly.len()];
                point_to_segment_dist(a, p0, p1) <= half_w
                    || point_to_segment_dist(b, p0, p1) <= half_w
            }) {
                return true;
            }
        }
        false
    }
}

/// Test a canvas `Shape` against a lasso polygon, using exact segment/polygon geometry for
/// `Shape::Line` and `Shape::Polygon` instead of AABB-only testing.
pub(crate) fn lasso_hits_shape(
    shape: &crate::canvas::Shape,
    bounds: [f64; 4],
    poly: &[XY],
    crossing: bool,
) -> bool {
    match shape {
        crate::canvas::Shape::Line(a, b, w) => {
            lasso_hits_segment(*a, *b, w * 0.5, poly, crossing)
        }
        crate::canvas::Shape::Polygon(verts, w) if verts.len() >= 3 => {
            if poly.len() < 3 {
                return false;
            }
            let any_edge = (0..verts.len()).any(|i| {
                let a = verts[i];
                let b = verts[(i + 1) % verts.len()];
                (0..poly.len()).any(|j| {
                    segments_intersect(a, b, poly[j], poly[(j + 1) % poly.len()])
                })
            });
            if !crossing {
                verts.iter().all(|&v| point_in_polygon(v, poly))
                    && !any_edge
                    && !poly.iter().any(|&p| point_in_polygon(p, verts))
            } else {
                verts.iter().any(|&v| point_in_polygon(v, poly))
                    || any_edge
                    || (*w == 0.0 && poly.iter().any(|&p| point_in_polygon(p, verts)))
            }
        }
        _ => lasso_hits_box(bounds, poly, crossing),
    }
}

/// Check if an axis-aligned bounding box `[min_x, min_y, max_x, max_y]` is selected by a lasso
/// polygon (`!crossing`: wholly enclosed with no polygon vertex inside or edge crossing the box;
/// `crossing`: any box corner inside the polygon, any polygon vertex inside the box, or any
/// polygon edge intersecting a box edge).
pub(crate) fn lasso_hits_box(bbox: [f64; 4], poly: &[XY], crossing: bool) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let corners = [
        [bbox[0], bbox[1]],
        [bbox[2], bbox[1]],
        [bbox[2], bbox[3]],
        [bbox[0], bbox[3]],
    ];
    let box_edges = [
        (corners[0], corners[1]),
        (corners[1], corners[2]),
        (corners[2], corners[3]),
        (corners[3], corners[0]),
    ];
    let any_edge_hits = (0..poly.len()).any(|i| {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        box_edges.iter().any(|&(c, d)| segments_intersect(a, b, c, d))
    });
    if !crossing {
        let any_vertex_strictly_inside = poly
            .iter()
            .any(|&v| v[0] > bbox[0] && v[0] < bbox[2] && v[1] > bbox[1] && v[1] < bbox[3]);
        corners.iter().all(|&c| point_in_polygon(c, poly))
            && !any_vertex_strictly_inside
            && !any_edge_hits
    } else {
        corners.iter().any(|&c| point_in_polygon(c, poly))
            || poly.iter().any(|&v| {
                v[0] >= bbox[0] && v[0] <= bbox[2] && v[1] >= bbox[1] && v[1] <= bbox[3]
            })
            || any_edge_hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;

    #[test]
    fn select_same_sheet_handles_named_nets_connected_shared_track_and_local_shapes() {
        let items = vec![
            (
                1,
                parse(r#"(footprint "R" (at 10 10) (path "/sub1/u1") (property "Sheetname" "Power") (pad "1" smd rect (at 0 0) (layers "F.Cu") (net "SIG")) (pad "2" smd rect (at 2 0) (layers "F.Cu") (net "GND")))"#).unwrap(),
            ),
            (
                2,
                parse(r#"(footprint "C" (at 20 10) (path "/sub1/u2") (property "Sheetname" "Power") (pad "1" smd rect (at 0 0) (layers "F.Cu") (net "SIG")))"#).unwrap(),
            ),
            (
                3,
                parse(r#"(footprint "U" (at 30 10) (path "/sub2/u3") (property "Sheetname" "MCU") (pad "1" smd rect (at 0 0) (layers "F.Cu") (net "GND")))"#).unwrap(),
            ),
            (4, parse(r#"(segment (start 10 10) (end 15 10) (layer "F.Cu") (net "SIG"))"#).unwrap()),
            (5, parse(r#"(via (at 15 10) (layers "F.Cu" "B.Cu") (net "SIG"))"#).unwrap()),
            (6, parse(r#"(gr_poly (pts (xy 15 10) (xy 16 10) (xy 16 11)) (layer "F.Cu") (net "SIG"))"#).unwrap()),
            (7, parse(r#"(segment (start 12 10) (end 30 10) (layer "F.Cu") (net "GND"))"#).unwrap()),
            (8, parse(r#"(segment (start 30 10) (end 40 10) (layer "F.Cu") (net "GND"))"#).unwrap()),
        ];
        let empty = HashMap::new();
        assert_eq!(
            board_sheet_paths(&items),
            vec![
                ("/sub1".into(), "Power".into()),
                ("/sub2".into(), "MCU".into()),
            ]
        );
        let mut got = select_same_sheet(&items, &[1], &empty).unwrap();
        got.sort_unstable();
        assert_eq!(got, vec![1, 2, 4, 5, 6, 7]);
        assert!(select_same_sheet(&items, &[4], &empty).is_err());
    }

    #[test]
    fn select_same_sheet_stop_at_pad_respects_copper_layers_and_via_spans() {
        let base = vec![
            // Sheet A has F.Cu SMD pad on shared net SIG at (0, 5)
            (1, parse(r#"(footprint "A" (at 0 5) (path "/a/u1") (pad "1" smd rect (at 0 0) (layers "F.Cu") (net "SIG")))"#).unwrap()),
            // Sheet B has B.Cu-only SMD pad on SIG at (5, 5) — must NOT stop F.Cu track passing through (5, 5)!
            (2, parse(r#"(footprint "B" (at 5 5) (path "/b/u2") (pad "1" smd rect (at 0 0) (layers "B.Cu") (net "SIG")))"#).unwrap()),
            // F.Cu track from (0, 5) -> (5, 5), and F.Cu continuation (5, 5) -> (10, 5)
            (10, parse(r#"(segment (start 0 5) (end 5 5) (layer "F.Cu") (net "SIG"))"#).unwrap()),
            (11, parse(r#"(segment (start 5 5) (end 10 5) (layer "F.Cu") (net "SIG"))"#).unwrap()),
            // Unrelated B.Cu track starting at (5, 5) -> (5, 10)
            (12, parse(r#"(segment (start 5 5) (end 5 10) (layer "B.Cu") (net "SIG"))"#).unwrap()),
            // Inner In1.Cu track starting at (5, 5) -> (5, 0)
            (13, parse(r#"(segment (start 5 5) (end 5 0) (layer "In1.Cu") (net "SIG"))"#).unwrap()),
        ];
        let empty = HashMap::new();

        // 1. No via: F.Cu tracks (10, 11) pass past B.Cu-only pad at (5,5); B.Cu (12) and In1.Cu (13) excluded.
        let mut no_via = select_same_sheet(&base, &[1], &empty).unwrap();
        no_via.sort_unstable();
        assert_eq!(no_via, vec![1, 10, 11]);

        // 2. Through via (F.Cu..B.Cu) at (5, 5): reaches F.Cu (10,11), In1.Cu (13), and via (20),
        //    but B.Cu pad at (5,5) is in stop_pad_points on B.Cu so walk stops there before B.Cu track 12.
        //    Without the B.Cu pad at (5,5), through via reaches B.Cu track 12 too!
        let mut thru = base.clone();
        thru.push((20, parse(r#"(via (at 5 5) (layers "F.Cu" "B.Cu") (net "SIG"))"#).unwrap()));
        // Move B's pad away from (5,5) to (99,99) to test through-via vs blind-via cleanly
        thru[1] = (2, parse(r#"(footprint "B" (at 99 99) (path "/b/u2") (pad "1" smd rect (at 0 0) (layers "B.Cu") (net "SIG")))"#).unwrap());
        let mut got_thru = select_same_sheet(&thru, &[1], &empty).unwrap();
        got_thru.sort_unstable();
        assert_eq!(got_thru, vec![1, 10, 11, 12, 13, 20]);

        // 3. Blind via (F.Cu..In1.Cu) at (5, 5): reaches F.Cu (10,11) and In1.Cu (13), NOT B.Cu (12)!
        let mut blind = thru.clone();
        blind[6] = (20, parse(r#"(via (at 5 5) (layers "F.Cu" "In1.Cu") (net "SIG"))"#).unwrap());
        let mut got_blind = select_same_sheet(&blind, &[1], &empty).unwrap();
        got_blind.sort_unstable();
        assert_eq!(got_blind, vec![1, 10, 11, 13, 20]);

        // 4. Pad with (layers "F&B.Cu" "*.Mask") starts walks on F.Cu & B.Cu only (not In1.Cu),
        //    and a shared-net copper gr_line bridges to the segment beyond it.
        let fb_items = vec![
            (1, parse(r#"(footprint "A" (at 0 0) (path "/a/u1") (pad "1" thru_hole circle (at 0 0) (layers "F&B.Cu" "*.Mask") (net "SIG")))"#).unwrap()),
            (2, parse(r#"(footprint "B" (at 50 0) (path "/b/u2") (pad "1" smd rect (at 0 0) (layers "F.Cu") (net "SIG")))"#).unwrap()),
            (10, parse(r#"(gr_line (start 0 0) (end 5 0) (layer "F.Cu") (net "SIG"))"#).unwrap()),
            (11, parse(r#"(segment (start 5 0) (end 10 0) (layer "F.Cu") (net "SIG"))"#).unwrap()),
            (12, parse(r#"(segment (start 0 0) (end 5 0) (layer "B.Cu") (net "SIG"))"#).unwrap()),
            (13, parse(r#"(segment (start 0 0) (end 5 0) (layer "In1.Cu") (net "SIG"))"#).unwrap()),
        ];
        let mut got_fb = select_same_sheet(&fb_items, &[1], &empty).unwrap();
        got_fb.sort_unstable();
        assert_eq!(got_fb, vec![1, 10, 11, 12]);
    }

    #[test]
    fn select_net_chain_expands_named_and_numeric_nets_shapes_and_falls_back() {
        let board = parse(
            r#"(kicad_pcb
                (net 1 "TX_P_PRE")
                (net 2 "TX_P_POST")
                (net 3 "UNRELATED")
                (net_chains
                    (net_chain
                        (name "TX_CHAIN")
                        (members (net "TX_P_PRE") (member (net 2)))
                    )
                )
            )"#,
        )
        .unwrap();
        let net_names = parse_board_nets(&board);
        let chains = parse_board_net_chains(&board, &net_names);
        assert_eq!(
            chains.get("TX_CHAIN"),
            Some(&vec!["TX_P_PRE".to_string(), "TX_P_POST".to_string()])
        );

        let items = vec![
            (1, parse(r#"(segment (start 0 0) (end 1 0) (net "TX_P_PRE"))"#).unwrap()),
            (2, parse(r#"(via (at 1 0) (net 2))"#).unwrap()),
            (4, parse(r#"(gr_line (start 1 0) (end 2 0) (layer "F.Cu") (net "TX_P_POST"))"#).unwrap()),
            (3, parse(r#"(segment (start 2 0) (end 3 0) (net "UNRELATED"))"#).unwrap()),
        ];

        assert_eq!(select_net_chain(&items, &[1], &[], &net_names, &chains).unwrap(), vec![1, 2, 4]);
        // Selecting a pad on TX_P_PRE (passed via extra_selected_nets) also selects the whole chain.
        assert_eq!(
            select_net_chain(&items, &[], &["TX_P_PRE".into()], &net_names, &chains).unwrap(),
            vec![1, 2, 4]
        );
        assert_eq!(select_net_chain(&items, &[3], &[], &net_names, &chains).unwrap(), vec![3]);
    }

    #[test]
    fn filter_selection_and_lasso_hit_tests() {
        let keeps = |p: Picks, text: &str| p.keep(&parse(text).unwrap());
        let all = Picks::default();
        for text in ["(segment)", "(arc)", "(via)", "(zone)", "(dimension)", "(target)", "(gr_ellipse (layer F.SilkS))", "(gr_line (layer Edge.Cuts))", "(table)", "(gr_text x)", "(footprint R (locked yes))"] {
            assert!(keeps(all, text), "{text}");
        }
        for text in ["(pad 1)", "(group g)", "(image)", "(barcode)", "(generated)"] {
            assert!(!keeps(all, text), "{text}");
        }
        assert!(!keeps(Picks { locked_footprints: false, ..all }, "(footprint R (locked yes))") && keeps(Picks { locked_footprints: false, ..all }, "(footprint R)"));
        assert!(!keeps(Picks { outline: false, ..all }, "(gr_line (layer Edge.Cuts))") && keeps(Picks { drawings: false, ..all }, "(gr_line (layer Edge.Cuts))"));
        assert!(!keeps(Picks { drawings: false, ..all }, "(gr_ellipse (layer F.SilkS))") && !keeps(Picks { texts: false, ..all }, "(gr_text x)"));

        let tri = [[0.0, 0.0], [10.0, 0.0], [5.0, 10.0]];
        assert!(point_in_polygon([5.0, 3.0], &tri));
        assert!(!point_in_polygon([0.5, 9.0], &tri));
        assert!(lasso_hits_box([4.0, 1.0, 6.0, 3.0], &tri, false));
        assert!(!lasso_hits_box([4.0, 1.0, 12.0, 3.0], &tri, false));
        assert!(lasso_hits_box([4.0, 1.0, 12.0, 3.0], &tri, true));

        // Crossing rectangles with no corner inside either: touching must return true, enclosing false.
        let v_rect = [[-1.0, -5.0], [1.0, -5.0], [1.0, 5.0], [-1.0, 5.0]];
        assert!(lasso_hits_box([-5.0, -1.0, 5.0, 1.0], &v_rect, true));
        assert!(!lasso_hits_box([-5.0, -1.0, 5.0, 1.0], &v_rect, false));

        // 0..10 square with a top notch x=4..6 down to y=4: all 4 corners of [1,1,9,9] are inside,
        // but the notch cuts into the box so enclosing must return false (touching returns true).
        let notched = [
            [0.0, 0.0],
            [4.0, 0.0],
            [4.0, 4.0],
            [6.0, 4.0],
            [6.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
        ];
        assert!(!lasso_hits_box([1.0, 1.0, 9.0, 9.0], &notched, false));
        assert!(lasso_hits_box([1.0, 1.0, 9.0, 9.0], &notched, true));

        // Signed-area winding mode (Y-down): CW = inside (false), CCW = touching (true),
        // closing back at the start preserves distinct modes, and Flip reverses nonzero area only.
        let cw_closed = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 0.0]];
        let ccw_closed = [[0.0, 0.0], [0.0, 10.0], [10.0, 10.0], [10.0, 0.0], [0.0, 0.0]];
        let zero_area = [[0.0, 0.0], [5.0, 0.0], [10.0, 0.0]];
        assert!(!lasso_touching(&cw_closed, false));
        assert!(lasso_touching(&ccw_closed, false));
        assert!(lasso_touching(&cw_closed, true));
        assert!(!lasso_touching(&ccw_closed, true));
        assert!(lasso_touching(&zero_area, false));
        assert!(lasso_touching(&zero_area, true));

        // Diagonal thin segment (0,0)->(10,10) vs touching lasso around empty corner (1,9):
        // must NOT false-hit via AABB, while crossing the midpoint (5,5) MUST hit.
        let corner_lasso = [[0.5, 8.5], [1.5, 8.5], [1.5, 9.5], [0.5, 9.5]];
        assert!(!lasso_hits_segment([0.0, 0.0], [10.0, 10.0], 0.1, &corner_lasso, true));
        let mid_lasso = [[4.5, 4.5], [5.5, 4.5], [5.5, 5.5], [4.5, 5.5]];
        assert!(lasso_hits_segment([0.0, 0.0], [10.0, 10.0], 0.1, &mid_lasso, true));
        assert!(!lasso_hits_segment([0.0, 0.0], [10.0, 10.0], 0.1, &mid_lasso, false));
        // Enclosing notched polygon cuts across the diagonal segment (1,1)->(9,1): must reject.
        assert!(!lasso_hits_segment([1.0, 1.0], [9.0, 1.0], 0.1, &notched, false));
        assert!(lasso_hits_segment([1.0, 8.0], [9.0, 8.0], 0.1, &notched, false));
        // 1 mm track (0,0)->(10,0) (half_w=0.5) hits touching lasso x=4..6, y=0.3..0.7 even though
        // its centerline misses (pcb_track.cpp:3239-3246).
        let strip = [[4.0, 0.3], [6.0, 0.3], [6.0, 0.7], [4.0, 0.7]];
        assert!(lasso_hits_segment([0.0, 0.0], [10.0, 0.0], 0.5, &strip, true));
        assert!(!lasso_hits_segment([0.0, 0.0], [10.0, 0.0], 0.1, &strip, true));
        // Enclosing mode honors half_w (`geometry_utils.cpp:285-308`): width-1 track (half_w=0.5)
        // is NOT enclosed by y=±0.3, and IS enclosed by y=±0.7.
        let tight = [[-1.0, -0.3], [11.0, -0.3], [11.0, 0.3], [-1.0, 0.3]];
        let roomy = [[-1.0, -0.7], [11.0, -0.7], [11.0, 0.7], [-1.0, 0.7]];
        assert!(!lasso_hits_segment([0.0, 0.0], [10.0, 0.0], 0.5, &tight, false));
        assert!(lasso_hits_segment([0.0, 0.0], [10.0, 0.0], 0.5, &roomy, false));
    }
}
