//! Local sub-grids (`grid_item`, `pcbnew.GridItem.place`): draw, edit, render and snap
//! to rotated rectangular (`xy`) and polar (`polar`) sub-grids as in KiCad 17.4.

use std::path::{Path, PathBuf};

use crate::canvas::{self, Shape, XY};
use crate::editors::sexpr::{self, Sexpr, atom, list, num, quote};

use super::KicadBloodPane;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SubGridKind {
    Xy,
    Polar,
}

impl SubGridKind {
    pub(crate) fn as_atom(self) -> &'static str {
        match self {
            Self::Xy => "xy",
            Self::Polar => "polar",
        }
    }

    pub(crate) fn from_atom(s: &str) -> Self {
        if s.eq_ignore_ascii_case("polar") {
            Self::Polar
        } else {
            Self::Xy
        }
    }
}

/// A parsed `(grid_item ...)` on a board.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SubGrid {
    pub(crate) uuid: String,
    pub(crate) kind: SubGridKind,
    pub(crate) center: XY,
    /// Half-extents `[rx, ry]` in mm (for `polar`, `extent[0]` is radius).
    pub(crate) extent: [f64; 2],
    /// Grid spacing `[sx, sy]` in mm (for `polar`, `[radial_mm, angular_deg]`).
    pub(crate) spacing: [f64; 2],
    /// Counter-clockwise board angle in degrees.
    pub(crate) angle_deg: f64,
    pub(crate) priority: i32,
    pub(crate) locked: bool,
}

impl SubGrid {
    pub(crate) fn parse(node: &Sexpr) -> Option<Self> {
        if node.key() != "grid_item" {
            return None;
        }
        let kind = match node.items().get(1) {
            Some(Sexpr::List(_)) | None => SubGridKind::Xy,
            Some(other) => SubGridKind::from_atom(&other.text()),
        };
        let center = node.xy("at")?;
        let extent = node.xy("extent").unwrap_or([0.0, 0.0]);
        let spacing = node.xy("spacing").unwrap_or([1.0, 1.0]);
        let angle_deg = node.get("angle").and_then(|a| a.num(0)).unwrap_or(0.0);
        let priority = node
            .get("priority")
            .and_then(|p| p.num(0))
            .map(|v| v.round() as i32)
            .unwrap_or(0);
        let locked = node
            .get("locked")
            .is_some_and(|l| l.items().len() == 1 || l.arg(0) != "no");
        let uuid = node
            .get("uuid")
            .or_else(|| node.get("tstamp"))
            .map(|u| u.arg(0))
            .unwrap_or_default();
        Some(Self {
            uuid,
            kind,
            center,
            extent,
            spacing,
            angle_deg,
            priority,
            locked,
        })
    }

    pub(crate) fn to_sexpr(&self) -> Sexpr {
        let round6 = |v: f64| (v * 1e6).round() / 1e6;
        let mut children = vec![
            atom(self.kind.as_atom()),
            list("at", [num(round6(self.center[0])), num(round6(self.center[1]))]),
            list(
                "extent",
                [
                    num(round6(self.extent[0].abs())),
                    num(round6(self.extent[1].abs())),
                ],
            ),
            list(
                "spacing",
                [
                    num(round6(self.spacing[0].abs().max(1e-4))),
                    num(round6(self.spacing[1].abs().max(1e-4))),
                ],
            ),
        ];
        let a = round6(self.angle_deg).rem_euclid(360.0);
        if a.abs() > 1e-6 && (360.0 - a).abs() > 1e-6 {
            children.push(list("angle", [num(a)]));
        }
        children.push(list("priority", [num(f64::from(self.priority))]));
        children.push(list(
            "affects",
            [
                list("cursor", [atom("yes")]),
                list("routing", [atom("yes")]),
                list("placement", [atom("yes")]),
            ],
        ));
        if self.locked {
            children.push(list("locked", [atom("yes")]));
        }
        if !self.uuid.is_empty() {
            children.push(list("uuid", [quote(&self.uuid)]));
        }
        list("grid_item", children)
    }

    /// Transform a board point into the sub-grid's local coordinate frame.
    /// KiCad's board angle is CCW in screen coordinates (Y-down), so local-to-board
    /// rotates by `-angle` in standard math coordinates; board-to-local rotates by `+angle`.
    fn to_local(&self, p: XY) -> XY {
        let dx = p[0] - self.center[0];
        let dy = p[1] - self.center[1];
        let rad = self.angle_deg.to_radians();
        let (s, c) = rad.sin_cos();
        [dx * c - dy * s, dx * s + dy * c]
    }

    fn to_board(&self, local: XY) -> XY {
        let rad = self.angle_deg.to_radians();
        let (s, c) = rad.sin_cos();
        [
            self.center[0] + local[0] * c + local[1] * s,
            self.center[1] - local[0] * s + local[1] * c,
        ]
    }

    pub(crate) fn contains(&self, p: XY) -> bool {
        let [lx, ly] = self.to_local(p);
        match self.kind {
            SubGridKind::Xy => {
                self.extent[0] > 0.0
                    && self.extent[1] > 0.0
                    && lx.abs() <= self.extent[0] + 1e-6
                    && ly.abs() <= self.extent[1] + 1e-6
            }
            SubGridKind::Polar => {
                let r = self.extent[0].max(self.extent[1]);
                r > 0.0 && lx.hypot(ly) <= r + 1e-6
            }
        }
    }

    /// Snap a board point to this sub-grid if it lies within the sub-grid's extent.
    pub(crate) fn snap(&self, p: XY) -> Option<XY> {
        if !self.contains(p) {
            return None;
        }
        let [lx, ly] = self.to_local(p);
        match self.kind {
            SubGridKind::Xy => {
                let sx = self.spacing[0].abs();
                let sy = self.spacing[1].abs();
                if sx <= 1e-9 || sy <= 1e-9 {
                    return None;
                }
                let qx = (lx / sx).round() * sx;
                let qy = (ly / sy).round() * sy;
                let clamped = [
                    qx.clamp(-self.extent[0], self.extent[0]),
                    qy.clamp(-self.extent[1], self.extent[1]),
                ];
                Some(self.to_board(clamped))
            }
            SubGridKind::Polar => {
                let dr = self.spacing[0].abs();
                let da_deg = self.spacing[1].abs();
                if dr <= 1e-9 || da_deg <= 1e-9 {
                    return None;
                }
                let max_r = self.extent[0].max(self.extent[1]);
                let r = ((lx.hypot(ly) / dr).round() * dr).clamp(0.0, max_r);
                let ang_deg = ly.atan2(lx).to_degrees();
                let snapped_deg = (ang_deg / da_deg).round() * da_deg;
                let rad = snapped_deg.to_radians();
                Some(self.to_board([r * rad.cos(), r * rad.sin()]))
            }
        }
    }

    /// Compute extent & angle from center to cursor, matching `drawing_tool.cpp:2772-2780`.
    pub(crate) fn size_to_cursor(&mut self, cursor: XY) {
        let dx = cursor[0] - self.center[0];
        let dy = cursor[1] - self.center[1];
        let len = dx.hypot(dy);
        self.extent = [len, len];
        if len > 1e-6 {
            self.angle_deg = (-dy.atan2(dx).to_degrees()).rem_euclid(360.0);
        } else {
            self.angle_deg = 0.0;
        }
    }
}

/// Collect all `(grid_item ...)` entries from a parsed board S-expression.
pub(crate) fn parse_board_sub_grids(board: &Sexpr) -> Vec<SubGrid> {
    board.all("grid_item").filter_map(SubGrid::parse).collect()
}

/// Snap `raw` to the highest-priority local sub-grid containing it.
pub(crate) fn snap_to_sub_grids(raw: XY, grids: &[SubGrid], ignore_uuid: Option<&str>) -> Option<XY> {
    let mut best: Option<(&SubGrid, XY)> = None;
    for grid in grids {
        if ignore_uuid.is_some_and(|u| !u.is_empty() && u == grid.uuid) {
            continue;
        }
        let Some(snapped) = grid.snap(raw) else {
            continue;
        };
        let replace = match best {
            None => true,
            Some((cur, _)) => {
                grid.priority > cur.priority
                    || (grid.priority == cur.priority
                        && grid.spacing[0].min(grid.spacing[1])
                            < cur.spacing[0].min(cur.spacing[1]))
            }
        };
        if replace {
            best = Some((grid, snapped));
        }
    }
    best.map(|(_, p)| p)
}

/// Per-(path, revision) cache of board sub-grids so boards without sub-grids pay zero parsing cost.
#[derive(Clone, Debug, Default)]
pub(crate) struct SubGridCache {
    path: PathBuf,
    revision: u64,
    grids: Vec<SubGrid>,
}

impl SubGridCache {
    /// Goes on to this revision of the board if none of its sub-grids changed since and none was made.
    pub(crate) fn follow(&mut self, path: &Path, revision: u64, since: impl FnOnce(u64) -> Option<std::sync::Arc<crate::engine::Delta>>) {
        if self.path == path && self.revision != revision
            && since(self.revision).is_some_and(|d| d.to == revision && !d.made("grid_item") && !self.grids.iter().any(|g| d.touches_text(&g.uuid)))
        {
            self.revision = revision;
        }
    }

    /// Whether the board is known to have none at this revision.
    pub(crate) fn known_empty(&self, path: &Path, revision: u64) -> bool {
        self.path == path && self.revision == revision && self.grids.is_empty()
    }

    pub(crate) fn grids_for<F>(&mut self, path: &Path, revision: u64, load_text: F) -> &[SubGrid]
    where
        F: FnOnce() -> Result<String, String>,
    {
        if self.path == path && self.revision == revision {
            return &self.grids;
        }
        self.path = path.to_path_buf();
        self.revision = revision;
        self.grids.clear();
        if let Ok(text) = load_text() {
            if text.contains("(grid_item") {
                if let Ok(tree) = sexpr::parse(&text) {
                    self.grids = parse_board_sub_grids(&tree);
                }
            }
        }
        &self.grids
    }
}

/// Interactive two-click placement state for `pcbnew.GridItem.place`.
#[derive(Clone, Debug)]
pub(crate) struct SubGridPlaceState {
    pub(crate) center: Option<XY>,
    pub(crate) cursor: Option<XY>,
    pub(crate) spacing: [f64; 2],
    pub(crate) kind: SubGridKind,
    pub(crate) priority: i32,
}

impl Default for SubGridPlaceState {
    fn default() -> Self {
        Self {
            center: None,
            cursor: None,
            spacing: [1.0, 1.0],
            kind: SubGridKind::Xy,
            priority: 0,
        }
    }
}

impl SubGridPlaceState {
    pub(crate) fn preview_grid(&self) -> Option<SubGrid> {
        let center = self.center?;
        let cursor = self.cursor.unwrap_or(center);
        let mut g = SubGrid {
            uuid: String::new(),
            kind: self.kind,
            center,
            extent: [0.0, 0.0],
            spacing: self.spacing,
            angle_deg: 0.0,
            priority: self.priority,
            locked: false,
        };
        g.size_to_cursor(cursor);
        Some(g)
    }
}

/// Build canvas overlay items for all board sub-grids plus any active placement preview.
pub(crate) fn build_sub_grid_overlay(
    grids: &[SubGrid],
    preview: Option<&SubGrid>,
) -> Vec<canvas::Item> {
    let mut out = Vec::new();
    for g in grids {
        push_grid_overlay(&mut out, g, 0x4a9eff99, 0x4a9eff4d);
    }
    if let Some(p) = preview {
        push_grid_overlay(&mut out, p, 0x00d4ffe0, 0x00d4ff70);
    }
    out
}

fn push_grid_overlay(out: &mut Vec<canvas::Item>, g: &SubGrid, color: u32, subtle: u32) {
    let [ex, ey] = g.extent;
    if ex <= 1e-6 && ey <= 1e-6 {
        return;
    }
    let line = |a: XY, b: XY, w: f64, col: u32| canvas::Item {
        id: 0,
        layer: 0,
        color: col,
        shape: Shape::Line(a, b, w),
    };
    match g.kind {
        SubGridKind::Xy => {
            let corners = [
                g.to_board([-ex, -ey]),
                g.to_board([ex, -ey]),
                g.to_board([ex, ey]),
                g.to_board([-ex, ey]),
            ];
            for i in 0..4 {
                out.push(line(corners[i], corners[(i + 1) % 4], 0.08, color));
            }
            // Draw interior grid lines (capped at 40 per axis for fast rendering).
            let sx = g.spacing[0].abs().max(1e-3);
            let sy = g.spacing[1].abs().max(1e-3);
            let nx = ((ex / sx).floor() as i32).min(40);
            let ny = ((ey / sy).floor() as i32).min(40);
            for ix in -nx..=nx {
                let x = f64::from(ix) * sx;
                out.push(line(g.to_board([x, -ey]), g.to_board([x, ey]), 0.03, subtle));
            }
            for iy in -ny..=ny {
                let y = f64::from(iy) * sy;
                out.push(line(g.to_board([-ex, y]), g.to_board([ex, y]), 0.03, subtle));
            }
        }
        SubGridKind::Polar => {
            let max_r = ex.max(ey);
            out.push(canvas::Item {
                id: 0,
                layer: 0,
                color,
                shape: Shape::Circle(g.center, max_r, 0.08),
            });
            let dr = g.spacing[0].abs().max(1e-3);
            let rings = ((max_r / dr).floor() as i32).min(24);
            for i in 1..rings {
                out.push(canvas::Item {
                    id: 0,
                    layer: 0,
                    color: subtle,
                    shape: Shape::Circle(g.center, f64::from(i) * dr, 0.03),
                });
            }
            let da = g.spacing[1].abs().max(5.0);
            let spokes = ((360.0 / da).floor() as i32).clamp(1, 72);
            for i in 0..spokes {
                let rad = (f64::from(i) * da).to_radians();
                let end = g.to_board([max_r * rad.cos(), max_r * rad.sin()]);
                out.push(line(g.center, end, 0.03, subtle));
            }
        }
    }
    // Center cross
    out.push(line(
        g.to_board([-0.4, 0.0]),
        g.to_board([0.4, 0.0]),
        0.08,
        color,
    ));
    out.push(line(
        g.to_board([0.0, -0.4]),
        g.to_board([0.0, 0.4]),
        0.08,
        color,
    ));
}

/// Update an existing sub-grid on a board `Document` by UUID (for editing spacing/extent/angle/priority).
pub(crate) fn update_sub_grid_in_doc(
    doc: &mut crate::engine::Document,
    updated: &SubGrid,
) -> Result<(), String> {
    doc.put_items("Edit Sub-grid", vec![updated.to_sexpr()], &[])?;
    Ok(())
}

impl KicadBloodPane {
    pub(super) fn snap_to_board_sub_grid(&mut self, raw: XY, suppress: bool) -> Option<XY> {
        if suppress || self.mode() != super::EditorMode::Pcb || self.sub_grid_place.is_some() {
            return None;
        }
        self.follow_board();
        let Ok(sheet) = self.sheets.get_mut(&super::EditorMode::Pcb).ok_or(()) else {
            return None;
        };
        let path = sheet.doc.path().to_owned();
        let rev = sheet.doc.revision();
        let grids = self.sub_grid_cache.grids_for(&path, rev, || sheet.doc.text());
        snap_to_sub_grids(raw, grids, None)
    }

    /// Start `pcbnew.GridItem.place`: two-click local sub-grid placement on the board.
    pub(super) fn start_place_sub_grid(&mut self) -> Result<(), String> {
        if self.mode() != super::EditorMode::Pcb {
            return Err("Sub-grids can only be placed on a board".into());
        }
        let spacing = self
            .sheet()
            .map(|s| s.view.active_grid_mm())
            .unwrap_or(1.0)
            .max(0.1);
        self.sub_grid_place = Some(SubGridPlaceState {
            spacing: [spacing, spacing],
            ..SubGridPlaceState::default()
        });
        self.message = Some("Click center of local sub-grid (Esc to cancel)".into());
        Ok(())
    }

    pub(super) fn handle_sub_grid_move(&mut self, at: XY) -> bool {
        let Some(state) = self.sub_grid_place.as_mut() else {
            return false;
        };
        state.cursor = Some(at);
        true
    }

    pub(super) fn handle_sub_grid_click(&mut self, at: XY) -> bool {
        let Some(state) = self.sub_grid_place.as_mut() else {
            return false;
        };
        if state.center.is_none() {
            state.center = Some(at);
            state.cursor = Some(at);
            self.message = Some("Click to set sub-grid extent and angle (Esc to restart)".into());
            return true;
        }
        state.cursor = Some(at);
        let Some(mut grid) = state.preview_grid() else {
            return true;
        };
        if grid.extent[0] < 1e-4 {
            grid.extent = [grid.spacing[0] * 5.0, grid.spacing[1] * 5.0];
        }
        grid.uuid = crate::editors::library::uuid().text();
        let node = grid.to_sexpr();
        let res = self.sheet().and_then(|s| {
            s.doc.put_items("Place Sub-grid", vec![node], &[])?;
            s.refresh()
        });
        match res {
            Ok(()) => {
                if let Some(st) = self.sub_grid_place.as_mut() {
                    st.center = None;
                    st.cursor = None;
                }
                self.message = Some("Placed local sub-grid (click next center or Esc to finish)".into());
            }
            Err(e) => {
                self.message = Some(format!("Place sub-grid failed: {e}"));
            }
        }
        true
    }

    /// Cancel in-progress sub-grid placement (`Esc`): restarts to SET_CENTER if placing extent,
    /// or exits the tool if at SET_CENTER (matching `drawing_tool.cpp:2826-2841`).
    pub(super) fn cancel_sub_grid_place(&mut self) -> bool {
        let Some(state) = self.sub_grid_place.as_mut() else {
            return false;
        };
        if state.center.is_some() {
            state.center = None;
            state.cursor = None;
            self.message = Some("Click center of local sub-grid (Esc to cancel)".into());
        } else {
            self.sub_grid_place = None;
            self.message = None;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sub_grid_round_trip_and_rotated_xy_snap() {
        let g = SubGrid {
            uuid: "11111111-0000-4000-8000-000000000001".into(),
            kind: SubGridKind::Xy,
            center: [10.0, 20.0],
            extent: [5.0, 5.0],
            spacing: [1.0, 1.0],
            angle_deg: 90.0,
            priority: 2,
            locked: false,
        };
        let node = g.to_sexpr();
        let parsed = SubGrid::parse(&node).unwrap();
        assert_eq!(parsed, g);

        // Point inside rotated extent snaps cleanly to nearest 1mm grid point.
        let snapped = parsed.snap([11.2, 18.8]).unwrap();
        assert!((snapped[0] - 11.0).abs() < 1e-6);
        assert!((snapped[1] - 19.0).abs() < 1e-6);
        // Point outside extent returns None.
        assert!(parsed.snap([30.0, 30.0]).is_none());
    }

    #[test]
    fn sub_grid_polar_snap_and_priority_resolution() {
        let low = SubGrid {
            uuid: "aaa".into(),
            kind: SubGridKind::Xy,
            center: [0.0, 0.0],
            extent: [10.0, 10.0],
            spacing: [2.0, 2.0],
            angle_deg: 0.0,
            priority: 0,
            locked: false,
        };
        let high = SubGrid {
            uuid: "bbb".into(),
            kind: SubGridKind::Xy,
            center: [0.0, 0.0],
            extent: [5.0, 5.0],
            spacing: [0.5, 0.5],
            angle_deg: 0.0,
            priority: 5,
            locked: false,
        };
        // Inside both: higher priority (0.5mm) wins.
        let p = snap_to_sub_grids([1.4, 1.6], &[low.clone(), high.clone()], None).unwrap();
        assert!((p[0] - 1.5).abs() < 1e-6 && (p[1] - 1.5).abs() < 1e-6);
        // Outside high, inside low: low (2.0mm) wins.
        let p2 = snap_to_sub_grids([7.2, 0.1], &[low, high], None).unwrap();
        assert!((p2[0] - 8.0).abs() < 1e-6 && (p2[1] - 0.0).abs() < 1e-6);

        // Polar snap: radius step 2mm, angle step 45 deg.
        let polar = SubGrid {
            uuid: "ccc".into(),
            kind: SubGridKind::Polar,
            center: [0.0, 0.0],
            extent: [10.0, 10.0],
            spacing: [2.0, 45.0],
            angle_deg: 0.0,
            priority: 1,
            locked: false,
        };
        let sp = polar.snap([3.9, 0.2]).unwrap();
        assert!((sp[0] - 4.0).abs() < 1e-6 && sp[1].abs() < 1e-6);
    }

    #[test]
    fn size_to_cursor_matches_kicad_extent_and_angle() {
        let mut st = SubGridPlaceState::default();
        st.center = Some([10.0, 10.0]);
        st.cursor = Some([10.0, 5.0]); // straight up (Y-down -> dy = -5 -> angle = +90 deg)
        let g = st.preview_grid().unwrap();
        assert!((g.extent[0] - 5.0).abs() < 1e-6);
        assert!((g.angle_deg - 90.0).abs() < 1e-6);
        let overlay = build_sub_grid_overlay(&[], Some(&g));
        assert!(!overlay.is_empty());
    }
}

#[cfg(test)]
mod follow_tests {
    use super::*;
    use crate::engine::Delta;
    use core::prelude::v1::test;

    /// What is known of the board's sub-grids and constraints holds until an edit has to do with one, whatever the edit is.
    #[test]
    fn what_is_known_of_a_board_goes_on_until_it_changes() {
        use super::super::constraint_solver::ConstraintBoardCache;
        let path = Path::new("a.kicad_pcb");
        let id = |n: u64| (0x1000_0000_0000_4000, 0x8000_0000_0000_0000 | n);
        let text = "(kicad_pcb (grid_item (uuid \"10000000-0000-4000-8000-000000000001\") (at 0 0) (size 10 10)))";
        let step = |from: u64, changed: &[u64], undrawn: &[(u64, &str)]| {
            let (changed, undrawn) = (changed.iter().map(|n| id(*n)).collect(), undrawn.iter().map(|(n, h)| (id(*n), h.to_string())).collect());
            Some(std::sync::Arc::new(Delta { from, to: from + 1, changed, undrawn, ..Delta::default() }))
        };
        let (mut grids, mut limits) = (SubGridCache::default(), ConstraintBoardCache::default());
        let read = |grids: &mut SubGridCache, limits: &mut ConstraintBoardCache, revision: u64| {
            let mut read = [false; 2];
            grids.grids_for(path, revision, || { read[0] = true; Ok(text.into()) });
            limits.board_if_constrained(path, revision, || { read[1] = true; Ok(text.into()) });
            read
        };
        assert_eq!(read(&mut grids, &mut limits, 1), [true; 2]);
        for (from, delta, anew) in [
            (1, step(1, &[5, 6], &[]), [false; 2]),
            (2, step(2, &[1], &[(1, "grid_item")]), [true, false]),
            (3, step(3, &[9], &[(9, "constraint")]), [false, true]),
            // Nobody can tell what happened.
            (4, None, [true; 2]),
            // It tells of another revision.
            (5, step(4, &[], &[]), [true; 2]),
        ] {
            grids.follow(path, from + 1, |_| delta.clone());
            limits.follow(path, from + 1, |_| delta.clone());
            assert_eq!(read(&mut grids, &mut limits, from + 1), anew, "after {from}");
        }
    }
}
