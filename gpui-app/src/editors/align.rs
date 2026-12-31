//! KiCad Align & Distribute operations for selected PCB and Schematic items.
//!
//! Computes exact millimeter translation deltas (`Edit::Move`) from each selected item's
//! bounding box in the current scene, matching KiCad's six Align and two Distribute actions.

use std::collections::{HashMap, HashSet};

use crate::canvas::{Rect, Scene, XY};
use crate::editors::tools::Edit;
use crate::engine::Spot;

/// KiCad's Align, Distribute, and Align to Grid operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlignOp {
    Left,
    Right,
    Top,
    Bottom,
    /// Align items' vertical centers to the selection's horizontal center line (same Y center).
    CenterHorizontal,
    /// Align items' horizontal centers to the selection's vertical center line (same X center).
    CenterVertical,
    /// Evenly space items horizontally by center X between the leftmost and rightmost items.
    DistributeHorizontally,
    /// Evenly space items vertically by center Y between the topmost and bottommost items.
    DistributeVertically,
    /// The same gap between each two items, by their edges, between the first and the last.
    GapsHorizontally,
    GapsVertically,
    /// Snap each selected item's KiCad anchor position to the active grid.
    ToGrid,
}

impl AlignOp {
    pub fn distributes(self) -> bool {
        matches!(self, Self::DistributeHorizontally | Self::DistributeVertically | Self::GapsHorizontally | Self::GapsVertically)
    }
    pub fn min_items(self) -> usize {
        match self {
            _ if self.distributes() => 3,
            Self::ToGrid => 1,
            _ => 2,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Align Left",
            Self::Right => "Align Right",
            Self::Top => "Align Top",
            Self::Bottom => "Align Bottom",
            Self::CenterHorizontal => "Align to Horizontal Center",
            Self::CenterVertical => "Align to Vertical Center",
            Self::DistributeHorizontally => "Distribute Horizontally",
            Self::DistributeVertically => "Distribute Vertically",
            Self::GapsHorizontally => "Distribute Horizontally with Even Gaps",
            Self::GapsVertically => "Distribute Vertically with Even Gaps",
            Self::ToGrid => "Align Items to Grid",
        }
    }

    pub fn from_palette_id(id: &str) -> Option<Self> {
        match id {
            "align.left" => Some(Self::Left),
            "align.right" => Some(Self::Right),
            "align.top" => Some(Self::Top),
            "align.bottom" => Some(Self::Bottom),
            "align.center_h" => Some(Self::CenterHorizontal),
            "align.center_v" => Some(Self::CenterVertical),
            "distribute.h" => Some(Self::DistributeHorizontally),
            "distribute.v" => Some(Self::DistributeVertically),
            "distribute.gaps_h" => Some(Self::GapsHorizontally),
            "distribute.gaps_v" => Some(Self::GapsVertically),
            "align.grid" => Some(Self::ToGrid),
            _ => None,
        }
    }
}

/// Axis constraint for KiCad's `pcbnew.AlignAndDistribute.centerBetween*` actions
/// (`align_distribute_tool.cpp:52-75`, `pcb_midpoint.h:11-16`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CenterAxis {
    X,
    Y,
    XY,
}

impl CenterAxis {
    pub fn label(self) -> &'static str {
        match self {
            Self::XY => "Center Between Two Items (XY)",
            Self::X => "Center Between Two Items (X)",
            Self::Y => "Center Between Two Items (Y)",
        }
    }

    pub fn from_palette_id(id: &str) -> Option<Self> {
        match id {
            "align.center_between_xy" => Some(Self::XY),
            "align.center_between_x" => Some(Self::X),
            "align.center_between_y" => Some(Self::Y),
            _ => None,
        }
    }
}

/// Convert millimeters to integer nanometers (KiCad's PCB internal unit).
pub fn mm_to_nm_i64(mm: f64) -> i64 {
    (mm * 1_000_000.0).round() as i64
}

/// Exact KiCad `PCB_MIDPOINT::Center` (`pcb_midpoint.h:19-23`): midpoint of two nm points,
/// rounding half-IU ties toward zero independent of acquisition order.
pub fn midpoint_center_nm(first: [i64; 2], second: [i64; 2]) -> [i64; 2] {
    [(first[0] + second[0]) / 2, (first[1] + second[1]) / 2]
}

/// Exact KiCad `BOX2I::Centre` (`box2.h:100`): `low + (high - low) / 2` in integer nm.
/// Differs from `midpoint_center_nm` on negative odd-width spans (e.g. `[-4, -1]` -> `-3`).
pub fn box_center_nm(b: [i64; 4]) -> [i64; 2] {
    [b[0] + (b[2] - b[0]) / 2, b[1] + (b[3] - b[1]) / 2]
}

/// Center of a millimeter bounding box `[x1, y1, x2, y2]` in integer nm (`BOX2I::Centre`).
pub fn rect_center_nm(r: Rect) -> [i64; 2] {
    box_center_nm([
        mm_to_nm_i64(r[0]),
        mm_to_nm_i64(r[1]),
        mm_to_nm_i64(r[2]),
        mm_to_nm_i64(r[3]),
    ])
}

/// Exact circle center of a 3-point arc (`gr_arc` / `arc`, `common/eda_shape.cpp:1400`) in nm.
/// Returns `None` if the three points are collinear.
pub fn arc_center_nm(a: XY, m: XY, b: XY) -> Option<[i64; 2]> {
    let d = 2.0 * (a[0] * (m[1] - b[1]) + m[0] * (b[1] - a[1]) + b[0] * (a[1] - m[1]));
    if d.abs() < 1e-12 {
        return None;
    }
    let a2 = a[0] * a[0] + a[1] * a[1];
    let m2 = m[0] * m[0] + m[1] * m[1];
    let b2 = b[0] * b[0] + b[1] * b[1];
    let cx = (a2 * (m[1] - b[1]) + m2 * (b[1] - a[1]) + b2 * (a[1] - m[1])) / d;
    let cy = (a2 * (b[0] - m[0]) + m2 * (a[0] - b[0]) + b2 * (m[0] - a[0])) / d;
    (cx.is_finite() && cy.is_finite()).then(|| [mm_to_nm_i64(cx), mm_to_nm_i64(cy)])
}

/// Union bounding box of `rects` in integer nm `[min_x, min_y, max_x, max_y]`.
pub fn union_bounds_nm(rects: &[Rect]) -> Option<[i64; 4]> {
    let mut b = [i64::MAX, i64::MAX, i64::MIN, i64::MIN];
    for r in rects {
        if !r.iter().all(|v| v.is_finite()) {
            continue;
        }
        b[0] = b[0].min(mm_to_nm_i64(r[0]));
        b[1] = b[1].min(mm_to_nm_i64(r[1]));
        b[2] = b[2].max(mm_to_nm_i64(r[2]));
        b[3] = b[3].max(mm_to_nm_i64(r[3]));
    }
    (b[0] <= b[2] && b[1] <= b[3]).then_some(b)
}

/// Exact KiCad `midpointMove` (`align_distribute_tool.cpp:277-299` + `pcb_midpoint.h:26-44`):
/// returns the integer-nm translation delta `[dx, dy]`, refusing deltas or resulting
/// `moving_bounds` edges that exceed signed 32-bit nm range.
pub fn midpoint_delta_nm(
    origin: [i64; 2],
    first: [i64; 2],
    second: [i64; 2],
    axis: CenterAxis,
    moving_bounds: [i64; 4],
) -> Result<[i64; 2], String> {
    let target = midpoint_center_nm(first, second);
    let dx = match axis {
        CenterAxis::X | CenterAxis::XY => target[0].checked_sub(origin[0]),
        CenterAxis::Y => Some(0),
    }
    .ok_or_else(|| "The move exceeds the coordinate range.".to_string())?;
    let dy = match axis {
        CenterAxis::Y | CenterAxis::XY => target[1].checked_sub(origin[1]),
        CenterAxis::X => Some(0),
    }
    .ok_or_else(|| "The move exceeds the coordinate range.".to_string())?;
    let lo = i32::MIN as i64;
    let hi = i32::MAX as i64;
    if dx < lo
        || dx > hi
        || dy < lo
        || dy > hi
        || moving_bounds[0].saturating_add(dx) < lo
        || moving_bounds[2].saturating_add(dx) > hi
        || moving_bounds[1].saturating_add(dy) < lo
        || moving_bounds[3].saturating_add(dy) > hi
    {
        return Err("The move exceeds the coordinate range.".into());
    }
    Ok([dx, dy])
}

/// Plan one atomic `Edit::Move` centering `target_ids` (anchored at `origin_nm` with combined
/// `moving_bounds_nm`) between `first_nm` and `second_nm` along `axis`. Returns empty `Vec`
/// when the required delta is zero.
pub fn plan_center_between(
    target_ids: &[u64],
    origin_nm: [i64; 2],
    moving_bounds_nm: [i64; 4],
    first_nm: [i64; 2],
    second_nm: [i64; 2],
    axis: CenterAxis,
) -> Result<Vec<Edit>, String> {
    if target_ids.is_empty() {
        return Err(format!("{} requires at least 1 selected item", axis.label()));
    }
    let [dx, dy] = midpoint_delta_nm(origin_nm, first_nm, second_nm, axis, moving_bounds_nm)?;
    if dx == 0 && dy == 0 {
        return Ok(Vec::new());
    }
    Ok(vec![Edit::Move {
        ids: target_ids.to_vec(),
        delta: [dx as f64 / 1_000_000.0, dy as f64 / 1_000_000.0],
    }])
}

/// Compute combined bounding box `[min_x, min_y, max_x, max_y]` per selected item ID from `scene`.
pub fn item_bounds(scene: &Scene, ids: &[u64]) -> Vec<(u64, Rect)> {
    let mut map: HashMap<u64, Rect> = HashMap::with_capacity(ids.len());
    for &id in ids {
        map.entry(id).or_insert([
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ]);
    }
    for item in scene.items() {
        if let Some(b) = map.get_mut(&item.id) {
            let r = item.bounds();
            b[0] = b[0].min(r[0]);
            b[1] = b[1].min(r[1]);
            b[2] = b[2].max(r[2]);
            b[3] = b[3].max(r[3]);
        }
    }
    ids.iter()
        .filter_map(|&id| {
            let b = *map.get(&id)?;
            b.iter().all(|v| v.is_finite()).then_some((id, b))
        })
        .collect()
}

/// Plan `Edit::Move` edits to align or distribute `items` (`(id, [x1, y1, x2, y2])`).
/// Items whose required delta is below `1e-6` mm are omitted.
pub fn plan_align(op: AlignOp, items: &[(u64, Rect)]) -> Result<Vec<Edit>, String> {
    let need = op.min_items();
    if items.len() < need {
        return Err(format!(
            "{} requires at least {} selected items (have {})",
            op.label(),
            need,
            items.len()
        ));
    }

    let cx = |r: Rect| 0.5 * (r[0] + r[2]);
    let cy = |r: Rect| 0.5 * (r[1] + r[3]);
    let eps = 1e-6;
    let mut edits = Vec::new();

    match op {
        AlignOp::Left => {
            let target = items.iter().map(|(_, r)| r[0]).fold(f64::INFINITY, f64::min);
            for &(id, r) in items {
                let dx = target - r[0];
                if dx.abs() > eps {
                    edits.push(Edit::Move { ids: vec![id], delta: [dx, 0.0] });
                }
            }
        }
        AlignOp::Right => {
            let target = items.iter().map(|(_, r)| r[2]).fold(f64::NEG_INFINITY, f64::max);
            for &(id, r) in items {
                let dx = target - r[2];
                if dx.abs() > eps {
                    edits.push(Edit::Move { ids: vec![id], delta: [dx, 0.0] });
                }
            }
        }
        AlignOp::Top => {
            let target = items.iter().map(|(_, r)| r[1]).fold(f64::INFINITY, f64::min);
            for &(id, r) in items {
                let dy = target - r[1];
                if dy.abs() > eps {
                    edits.push(Edit::Move { ids: vec![id], delta: [0.0, dy] });
                }
            }
        }
        AlignOp::Bottom => {
            let target = items.iter().map(|(_, r)| r[3]).fold(f64::NEG_INFINITY, f64::max);
            for &(id, r) in items {
                let dy = target - r[3];
                if dy.abs() > eps {
                    edits.push(Edit::Move { ids: vec![id], delta: [0.0, dy] });
                }
            }
        }
        AlignOp::CenterHorizontal => {
            let min_y = items.iter().map(|(_, r)| r[1]).fold(f64::INFINITY, f64::min);
            let max_y = items.iter().map(|(_, r)| r[3]).fold(f64::NEG_INFINITY, f64::max);
            let target = 0.5 * (min_y + max_y);
            for &(id, r) in items {
                let dy = target - cy(r);
                if dy.abs() > eps {
                    edits.push(Edit::Move { ids: vec![id], delta: [0.0, dy] });
                }
            }
        }
        AlignOp::CenterVertical => {
            let min_x = items.iter().map(|(_, r)| r[0]).fold(f64::INFINITY, f64::min);
            let max_x = items.iter().map(|(_, r)| r[2]).fold(f64::NEG_INFINITY, f64::max);
            let target = 0.5 * (min_x + max_x);
            for &(id, r) in items {
                let dx = target - cx(r);
                if dx.abs() > eps {
                    edits.push(Edit::Move { ids: vec![id], delta: [dx, 0.0] });
                }
            }
        }
        AlignOp::DistributeHorizontally => {
            let mut sorted: Vec<(u64, Rect)> = items.to_vec();
            sorted.sort_by(|a, b| cx(a.1).total_cmp(&cx(b.1)).then_with(|| a.0.cmp(&b.0)));
            let first = cx(sorted[0].1);
            let last = cx(sorted[sorted.len() - 1].1);
            let step = (last - first) / (sorted.len() - 1) as f64;
            for (idx, &(id, r)) in sorted.iter().enumerate().skip(1).take(sorted.len() - 2) {
                let target = first + step * idx as f64;
                let dx = target - cx(r);
                if dx.abs() > eps {
                    edits.push(Edit::Move { ids: vec![id], delta: [dx, 0.0] });
                }
            }
        }
        AlignOp::DistributeVertically => {
            let mut sorted: Vec<(u64, Rect)> = items.to_vec();
            sorted.sort_by(|a, b| cy(a.1).total_cmp(&cy(b.1)).then_with(|| a.0.cmp(&b.0)));
            let first = cy(sorted[0].1);
            let last = cy(sorted[sorted.len() - 1].1);
            let step = (last - first) / (sorted.len() - 1) as f64;
            for (idx, &(id, r)) in sorted.iter().enumerate().skip(1).take(sorted.len() - 2) {
                let target = first + step * idx as f64;
                let dy = target - cy(r);
                if dy.abs() > eps {
                    edits.push(Edit::Move { ids: vec![id], delta: [0.0, dy] });
                }
            }
        }
        AlignOp::GapsHorizontally | AlignOp::GapsVertically => {
            let axis = usize::from(op == AlignOp::GapsVertically);
            let nm = |v: f64| (v * 1e6).round() as i64;
            let mut spans: Vec<(u64, i64, i64)> = items.iter().map(|(id, r)| (*id, nm(r[axis]), nm(r[axis + 2]))).collect();
            spans.sort_by_key(|s| (s.1, s.0));
            for (id, by) in even_gaps(&spans) {
                let mut delta = [0.0; 2];
                delta[axis] = by as f64 / 1e6;
                edits.push(Edit::Move { ids: vec![id], delta });
            }
        }
        AlignOp::ToGrid => {
            return Err("Align Items to Grid requires item anchor positions and grid settings".into());
        }
    }

    Ok(edits)
}

/// How far each of these `(id, start, end)`, in order, goes for even gaps, in nanometres. The first and last stay. The
/// rounding is that of KiCad's `GetDeltasForDistributeByGaps`.
fn even_gaps(spans: &[(u64, i64, i64)]) -> Vec<(u64, i64)> {
    let [first, inner @ .., last] = spans else { return vec![] };
    let free = last.1 - first.2 - inner.iter().map(|s| s.2 - s.1).sum::<i64>();
    let gap = free as f64 / (inner.len() + 1) as f64;
    let mut to = first.2;
    let mut out = vec![];
    for (i, (id, start, end)) in inner.iter().enumerate() {
        let by = to - start + ((i + 1) as f64 * gap).round() as i64;
        if by != 0 {
            out.push((*id, by));
        }
        to += end - start;
    }
    out
}

fn snap_to_grid(p: XY, grid_mm: f64, origin: XY) -> XY {
    std::array::from_fn(|i| ((p[i] - origin[i]) / grid_mm).round() * grid_mm + origin[i])
}

/// Plan `Edit::Move` edits to snap each selected item's KiCad anchor position (`Spot::at`) to
/// `grid_mm` relative to `grid_origin`.
///
/// Selection order is preserved (`ids`) and footprint children are deduplicated across three passes:
/// 1. Top-level items (`owner.is_none()`) move by their own anchor.
/// 2. Selected pads (`is_pad(id)`) whose parent footprint wasn't directly selected move their parent
///    footprint by the first selected pad's snap delta.
/// 3. Non-pad footprint pieces (e.g. reference/value text) whose parent wasn't already moved snap
///    independently.
pub fn plan_align_to_grid(
    ids: &[u64],
    spots: &[Spot],
    grid_mm: f64,
    grid_origin: XY,
    is_pad: impl Fn(u64) -> bool,
) -> Result<Vec<Edit>, String> {
    if ids.is_empty() {
        return Err("Align Items to Grid requires at least 1 selected item (have 0)".into());
    }
    if !grid_mm.is_finite() || grid_mm <= 0.0 {
        return Err("Align Items to Grid requires a positive grid size".into());
    }
    let by_id: HashMap<u64, &Spot> = spots.iter().map(|s| (s.id, s)).collect();
    let ordered: Vec<&Spot> = ids.iter().filter_map(|id| by_id.get(id).copied()).collect();
    if ordered.is_empty() {
        return Err("Selected items have no position to align to grid".into());
    }

    let eps = 1e-6;
    let mut moved_owners: HashSet<u64> = HashSet::new();
    let mut edits = Vec::new();

    let push_snap = |target_id: u64, at: XY, edits: &mut Vec<Edit>| {
        let to = snap_to_grid(at, grid_mm, grid_origin);
        let dx = to[0] - at[0];
        let dy = to[1] - at[1];
        if dx.abs() > eps || dy.abs() > eps {
            edits.push(Edit::Move { ids: vec![target_id], delta: [dx, dy] });
        }
    };

    // Pass 1: top-level items (footprints, symbols, vias, tracks, labels, graphics, etc.).
    for spot in &ordered {
        if spot.owner.is_none() && moved_owners.insert(spot.id) {
            push_snap(spot.id, spot.at, &mut edits);
        }
    }
    // Pass 2: standalone selected pads move their parent footprint once (by the first selected pad).
    for spot in &ordered {
        if let Some((parent, _)) = spot.owner
            && is_pad(spot.id)
            && moved_owners.insert(parent)
        {
            push_snap(parent, spot.at, &mut edits);
        }
    }
    // Pass 3: standalone selected footprint texts/fields snap independently when parent wasn't moved.
    let mut moved_pieces: HashSet<u64> = HashSet::new();
    for spot in &ordered {
        if let Some((parent, _)) = spot.owner
            && !is_pad(spot.id)
            && !moved_owners.contains(&parent)
            && moved_pieces.insert(spot.id)
        {
            push_snap(spot.id, spot.at, &mut edits);
        }
    }

    Ok(edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_at(x: f64, y: f64, w: f64, h: f64) -> Rect {
        [x, y, x + w, y + h]
    }

    #[test]
    fn align_six_directions_emit_exact_deltas_and_skip_anchored() {
        let items = vec![
            (1, box_at(10.0, 20.0, 4.0, 6.0)),
            (2, box_at(30.0, 40.0, 8.0, 2.0)),
        ];

        assert_eq!(
            plan_align(AlignOp::Left, &items).unwrap(),
            vec![Edit::Move { ids: vec![2], delta: [-20.0, 0.0] }]
        );
        assert_eq!(
            plan_align(AlignOp::Right, &items).unwrap(),
            vec![Edit::Move { ids: vec![1], delta: [24.0, 0.0] }]
        );
        assert_eq!(
            plan_align(AlignOp::Top, &items).unwrap(),
            vec![Edit::Move { ids: vec![2], delta: [0.0, -20.0] }]
        );
        assert_eq!(
            plan_align(AlignOp::Bottom, &items).unwrap(),
            vec![Edit::Move { ids: vec![1], delta: [0.0, 16.0] }]
        );
        // Combined Y span is 20..42 -> mid 31. Item 1 cy=23 (+8), item 2 cy=41 (-10).
        assert_eq!(
            plan_align(AlignOp::CenterHorizontal, &items).unwrap(),
            vec![
                Edit::Move { ids: vec![1], delta: [0.0, 8.0] },
                Edit::Move { ids: vec![2], delta: [0.0, -10.0] },
            ]
        );
        // Combined X span is 10..38 -> mid 24. Item 1 cx=12 (+12), item 2 cx=34 (-10).
        assert_eq!(
            plan_align(AlignOp::CenterVertical, &items).unwrap(),
            vec![
                Edit::Move { ids: vec![1], delta: [12.0, 0.0] },
                Edit::Move { ids: vec![2], delta: [-10.0, 0.0] },
            ]
        );
    }

    #[test]
    fn distribute_horizontally_and_vertically_space_interior_items_evenly() {
        // Centers X: 5, 11, 25 -> evenly spaced should be 5, 15, 25 (item 2 shifts +4).
        let h_items = vec![
            (3, box_at(24.0, 0.0, 2.0, 2.0)),
            (1, box_at(4.0, 0.0, 2.0, 2.0)),
            (2, box_at(10.0, 0.0, 2.0, 2.0)),
        ];
        assert_eq!(
            plan_align(AlignOp::DistributeHorizontally, &h_items).unwrap(),
            vec![Edit::Move { ids: vec![2], delta: [4.0, 0.0] }]
        );

        // Centers Y: 0, 2, 12, 30 -> evenly spaced: 0, 10, 20, 30 (item 2 +8, item 3 +8).
        let v_items = vec![
            (1, box_at(0.0, -1.0, 2.0, 2.0)),
            (2, box_at(0.0, 1.0, 2.0, 2.0)),
            (3, box_at(0.0, 11.0, 2.0, 2.0)),
            (4, box_at(0.0, 29.0, 2.0, 2.0)),
        ];
        assert_eq!(
            plan_align(AlignOp::DistributeVertically, &v_items).unwrap(),
            vec![
                Edit::Move { ids: vec![2], delta: [0.0, 8.0] },
                Edit::Move { ids: vec![3], delta: [0.0, 8.0] },
            ]
        );
    }

    #[test]
    fn even_gaps_round_as_kicad_does() {
        assert_eq!(even_gaps(&[(1, 0, 6), (2, 1, 5), (3, 9, 10)]), [(2, 4)]);
        // 10 / 3 each: 3.33 and 6.67.
        assert_eq!(even_gaps(&[(1, 0, 10), (2, 10, 20), (3, 20, 30), (4, 40, 50)]), [(2, 3), (3, 7)]);
        // They overlap, and halves go away from zero.
        assert_eq!(even_gaps(&[(1, 0, 10), (2, 8, 20), (3, 19, 30)]), []);
        assert_eq!(even_gaps(&[(1, 0, 10), (2, 10, 20), (3, 25, 30)]), [(2, 3)]);
        assert_eq!(even_gaps(&[(1, 0, 10), (2, 5, 14), (3, 14, 30)]), [(2, 2)]);
        assert_eq!(even_gaps(&[(1, 0, 10), (2, 10, 20)]), []);
        let items = [(3, box_at(0.0, 20.0, 2.0, 1.0)), (1, box_at(0.0, 0.0, 2.0, 2.0)), (2, box_at(9.0, 3.0, 2.0, 4.0))];
        assert_eq!(plan_align(AlignOp::GapsVertically, &items).unwrap(), vec![Edit::Move { ids: vec![2], delta: [0.0, 6.0] }]);
        assert!(plan_align(AlignOp::GapsHorizontally, &items[1..]).is_err());
    }

    #[test]
    fn refuses_too_few_selected_items() {
        let one = vec![(1, box_at(0.0, 0.0, 2.0, 2.0))];
        let two = vec![
            (1, box_at(0.0, 0.0, 2.0, 2.0)),
            (2, box_at(10.0, 0.0, 2.0, 2.0)),
        ];
        assert!(plan_align(AlignOp::Left, &one).is_err());
        assert!(plan_align(AlignOp::DistributeHorizontally, &two).is_err());
        assert!(plan_align(AlignOp::DistributeVertically, &two).is_err());
    }

    #[test]
    fn align_to_grid_snaps_anchors_with_origin_and_deduplicates_footprint_children() {
        let spot = |id, at, owner| Spot { id, at, reference: None, owner };
        let is_pad_id = |id| matches!(id, 101 | 102 | 201);

        // Single off-grid item + already-on-grid item with non-zero grid origin (0.25, -0.5) and grid 1.0 mm.
        let spots = vec![
            spot(1, [1.6, -1.2], None),   // nearest grid: (1.25, -1.5) -> delta (-0.35, -0.3)
            spot(2, [3.25, 0.5], None),   // already on grid -> omitted
        ];
        let edits = plan_align_to_grid(&[1, 2], &spots, 1.0, [0.25, -0.5], is_pad_id).unwrap();
        assert_eq!(edits.len(), 1);
        let Edit::Move { ids, delta } = &edits[0] else { panic!("expected Move") };
        assert_eq!(ids, &[1]);
        assert!((delta[0] - (-0.35)).abs() < 1e-9 && (delta[1] - (-0.3)).abs() < 1e-9);

        // Footprint + its pad + its text selected together (in child-first order): moves footprint once by its own anchor.
        let fp_spots = vec![
            spot(101, [10.4, 20.4], Some((10, [10.2, 20.1]))), // pad
            spot(103, [10.6, 20.6], Some((10, [10.2, 20.1]))), // text
            spot(10, [10.2, 20.1], None),                       // footprint
        ];
        let edits = plan_align_to_grid(&[101, 103, 10], &fp_spots, 0.5, [0.0, 0.0], is_pad_id).unwrap();
        assert_eq!(edits.len(), 1);
        let Edit::Move { ids, delta } = &edits[0] else { panic!("expected Move") };
        assert_eq!(ids, &[10]);
        assert!((delta[0] - (-0.2)).abs() < 1e-9 && (delta[1] - (-0.1)).abs() < 1e-9);

        // Two pads of the same footprint (without footprint selected): first selected pad moves parent once, skips text too.
        let pad_spots = vec![
            spot(102, [10.3, 20.3], Some((10, [10.0, 20.0]))),
            spot(101, [10.1, 20.1], Some((10, [10.0, 20.0]))),
            spot(103, [10.4, 20.4], Some((10, [10.0, 20.0]))),
        ];
        let edits = plan_align_to_grid(&[102, 101, 103], &pad_spots, 0.5, [0.0, 0.0], is_pad_id).unwrap();
        assert_eq!(edits.len(), 1);
        let Edit::Move { ids, delta } = &edits[0] else { panic!("expected Move") };
        assert_eq!(ids, &[10]);
        assert!((delta[0] - 0.2).abs() < 1e-9 && (delta[1] - 0.2).abs() < 1e-9);

        // Standalone footprint text (parent not selected, no pad selected) snaps independently.
        let text_spots = vec![spot(103, [5.15, 2.85], Some((10, [5.0, 3.0])))];
        let edits = plan_align_to_grid(&[103], &text_spots, 0.5, [0.0, 0.0], is_pad_id).unwrap();
        assert_eq!(edits.len(), 1);
        let Edit::Move { ids, delta } = &edits[0] else { panic!("expected Move") };
        assert_eq!(ids, &[103]);
        assert!((delta[0] - (-0.15)).abs() < 1e-9 && (delta[1] - 0.15).abs() < 1e-9);

        // Empty selection and non-positive grid are refused.
        assert!(plan_align_to_grid(&[], &spots, 1.0, [0.0, 0.0], is_pad_id).is_err());
        assert!(plan_align_to_grid(&[1], &spots, 0.0, [0.0, 0.0], is_pad_id).is_err());
        assert_eq!(AlignOp::from_palette_id("align.grid"), Some(AlignOp::ToGrid));
    }

    #[test]
    fn center_between_matches_kicad_midpoint_rounding_axes_and_overflow_guards() {
        assert_eq!(CenterAxis::from_palette_id("align.center_between_xy"), Some(CenterAxis::XY));
        assert_eq!(CenterAxis::from_palette_id("align.center_between_x"), Some(CenterAxis::X));
        assert_eq!(CenterAxis::from_palette_id("align.center_between_y"), Some(CenterAxis::Y));

        // Half-IU ties round toward zero, independent of reference order (`pcb_midpoint.h:18-23`).
        assert_eq!(midpoint_center_nm([0, 0], [1, -1]), [0, 0]);
        assert_eq!(midpoint_center_nm([1, -1], [0, 0]), [0, 0]);
        assert_eq!(midpoint_center_nm([-3, 3], [0, 0]), [-1, 1]);
        assert_eq!(midpoint_center_nm([0, 0], [-3, 3]), [-1, 1]);
        assert_eq!(midpoint_center_nm([-4, 0], [-1, 0]), [-2, 0]);

        // `BOX2I::Centre` (`box2.h:100`) uses `low + (high - low) / 2`, so `[-4, -1]` -> `-3`
        // (distinct from `PCB_MIDPOINT::Center` which gives `-2`).
        assert_eq!(box_center_nm([-4, -4, -1, -1]), [-3, -3]);
        assert_eq!(box_center_nm([1, 1, 4, 4]), [2, 2]);
        assert_eq!(rect_center_nm([-4e-6, 0.0, -1e-6, 0.0]), [-3, 0]);

        // `gr_arc` circle center (`common/eda_shape.cpp:1400`): (5,0) via (3,4) to (0,5) -> (0,0),
        // centered with (10,10) -> target (5,5) mm.
        let arc_c = arc_center_nm([5.0, 0.0], [3.0, 4.0], [0.0, 5.0]).expect("arc center");
        assert_eq!(arc_c, [0, 0]);
        assert_eq!(midpoint_center_nm(arc_c, [10_000_000, 10_000_000]), [5_000_000, 5_000_000]);

        let origin = [2_000_000, 3_000_000]; // (2 mm, 3 mm)
        let bounds = [1_000_000, 2_000_000, 3_000_000, 4_000_000];
        let a = [10_000_000, 20_000_000];
        let b = [20_000_000, 40_000_000]; // midpoint (15 mm, 30 mm) -> delta (13 mm, 27 mm)

        let xy = plan_center_between(&[7, 8], origin, bounds, a, b, CenterAxis::XY).unwrap();
        assert_eq!(xy.len(), 1);
        let Edit::Move { ids, delta } = &xy[0] else { panic!("expected Move") };
        assert_eq!(ids, &[7, 8]);
        assert!((delta[0] - 13.0).abs() < 1e-9 && (delta[1] - 27.0).abs() < 1e-9);

        let x_only = plan_center_between(&[7], origin, bounds, a, b, CenterAxis::X).unwrap();
        let Edit::Move { delta, .. } = &x_only[0] else { panic!("expected Move") };
        assert!((delta[0] - 13.0).abs() < 1e-9 && delta[1] == 0.0);

        let y_only = plan_center_between(&[7], origin, bounds, a, b, CenterAxis::Y).unwrap();
        let Edit::Move { delta, .. } = &y_only[0] else { panic!("expected Move") };
        assert!(delta[0] == 0.0 && (delta[1] - 27.0).abs() < 1e-9);

        // Already centered -> no-op (empty edits, no empty undo step).
        let noop = plan_center_between(&[7], [15_000_000, 30_000_000], bounds, a, b, CenterAxis::XY).unwrap();
        assert!(noop.is_empty());

        // Overflow guard: body right 2147.0 mm accepts +0.2 mm, full-with-text right 2147.4 mm refuses.
        let body_bounds = [2_145_000_000, 0, 2_147_000_000, 100];
        let full_bounds = [2_145_000_000, 0, 2_147_400_000, 100];
        assert!(
            midpoint_delta_nm(
                [2_146_000_000, 0],
                [2_146_100_000, 0],
                [2_146_300_000, 0],
                CenterAxis::X,
                body_bounds,
            )
            .is_ok()
        );
        assert!(
            midpoint_delta_nm(
                [2_146_000_000, 0],
                [2_146_100_000, 0],
                [2_146_300_000, 0],
                CenterAxis::X,
                full_bounds,
            )
            .is_err()
        );

        // Empty selection refused.
        assert!(plan_center_between(&[], origin, bounds, a, b, CenterAxis::XY).is_err());
    }
}
