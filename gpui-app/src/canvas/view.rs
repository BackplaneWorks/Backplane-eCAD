use gpui::{Pixels, Point};
use std::{cell::Cell, rc::Rc};

pub type XY = [f64; 2];
pub type Rect = [f64; 4];

/// Crosshair cursor style (`common.Control.cursor*Crosshairs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CrosshairMode {
    Small,
    #[default]
    Full,
    Diag45,
}
impl CrosshairMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::Full => "Full-window",
            Self::Diag45 => "45-degree",
        }
    }
}

/// Measurements are shared with the deferred GPUI canvas prepaint callback.
/// Screen coordinates are window-relative logical pixels, model coordinates
/// are millimetres in KiCad's +Y down convention.
#[derive(Clone, Debug)]
pub struct Viewport {
    pub(super) cache: Rc<std::cell::RefCell<Option<super::paint::Cache>>>,
    /// The shapes of a review, apart, so that asking for one does not redraw the document.
    pub(super) review: Rc<std::cell::RefCell<Option<super::paint::Cache>>>,
    /// Cached GPU-resident net name label batch so panning/slight zooming never rebuilds label geometry.
    pub(super) labels: Rc<std::cell::RefCell<Option<super::paint::LabelCache>>>,
    /// Cached GPU-resident selection/highlight + carry ghost geometry so mass-select and drag run at 120 FPS.
    pub(super) selection: Rc<std::cell::RefCell<Option<super::paint::SelectionCache>>>,
    /// The next of `selection`, while it is made.
    pub(super) selecting: Rc<std::cell::RefCell<Option<super::paint::Drawing>>>,
    /// Pictures of what `cache` and `review` have, so that a frame in which only the camera moved draws a few quads.
    pub(super) board: Rc<std::cell::RefCell<super::paint::Board<gpui::RetainedTile>>>,
    pub(super) review_board: Rc<std::cell::RefCell<super::paint::Board<gpui::RetainedTile>>>,
    pub(super) stats: Rc<Cell<FrameStats>>,
    /// The pictures handed to the graphics card for this view.
    pub(super) prints: Rc<std::cell::RefCell<Vec<std::sync::Arc<gpui::RenderImage>>>>,
    frame: Rc<Cell<Rect>>,
    center: XY,
    scale: f64,
    auto_fit: Option<Rect>,
    pub grid_mm: f64,
    pub mil: bool,
    /// Display coordinates in inches (`common.Control.imperialUnits`).
    pub use_inches: bool,
    pub lines: bool,
    pub cursor: Option<XY>,
    pub origin: XY,
    /// Where the grid starts and where drill files count from, on a board.
    pub grid_at: XY,
    pub drill_at: XY,
    /// Where a click goes when that is not the nearest grid point.
    pub magnet: Option<XY>,
    /// True after keyboard cursor stepping until the pointer moves; preserves the exact stepped target
    /// without re-snapping to `active_grid_mm()`.
    pub keyboard_cursor: bool,
    /// Mirror X around the viewport center (`pcbnew.Control.flipBoard`).
    pub flipped: bool,
    /// Crosshair style (`common.Control.cursor*Crosshairs`).
    pub crosshair: CrosshairMode,
    /// Always show crosshairs even when idle (`common.Control.toggleCursor`).
    pub force_cursor: bool,
    /// Whether an interactive drawing/editing tool is currently active.
    pub tool_active: bool,
    /// Magnetic snapping across all visible layers (`true`) or active layer only (`false`).
    pub snap_all_layers: bool,
    /// Item-specific grid overrides (`common.Control.toggleGridOverrides`).
    pub grid_overrides: bool,
    /// Current tool-specific override grid in mm when `grid_overrides` is enabled.
    pub grid_override_mm: Option<f64>,
    /// Fast grid presets (`common.Control.gridFast1`, `gridFast2`, `gridFastCycle`).
    pub fast_grid_1: f64,
    pub fast_grid_2: f64,
    /// Display relative coordinates as polar `(d, θ)` (`common.Control.togglePolarCoords`).
    pub polar_coords: bool,
    /// Camera history for `common.Control.undoZoom` / `redoZoom`.
    zoom_undo: Vec<(XY, f64)>,
    zoom_redo: Vec<(XY, f64)>,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            cache: Default::default(),
            review: Default::default(),
            labels: Default::default(),
            selection: Default::default(),
            selecting: Default::default(),
            board: Default::default(),
            review_board: Default::default(),
            stats: Default::default(),
            prints: Default::default(),
            frame: Rc::new(Cell::new([0.; 4])),
            center: [0.; 2],
            scale: 8.,
            auto_fit: None,
            grid_mm: 0.5,
            mil: false,
            use_inches: false,
            lines: false,
            cursor: None,
            origin: [0.; 2],
            grid_at: [0.; 2],
            drill_at: [0.; 2],
            magnet: None,
            keyboard_cursor: false,
            flipped: false,
            crosshair: CrosshairMode::Full,
            force_cursor: true,
            tool_active: false,
            snap_all_layers: true,
            grid_overrides: false,
            grid_override_mm: None,
            fast_grid_1: 0.5,
            fast_grid_2: 0.25,
            polar_coords: false,
            zoom_undo: Vec::new(),
            zoom_redo: Vec::new(),
        }
    }
}

fn xy(p: Point<Pixels>) -> XY {
    [f32::from(p.x) as f64, f32::from(p.y) as f64]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Transform {
    pub scale: f64,
    pub offset: XY,
    pub flipped: bool,
}

impl Transform {
    /// The same view of what lies further on by this.
    pub fn moved(self, [x, y]: XY) -> Self {
        let sx = if self.flipped { -self.scale } else { self.scale };
        Self { offset: [self.offset[0] + x * sx, self.offset[1] + y * self.scale], ..self }
    }
    pub fn project(self, [x, y]: XY) -> XY {
        let sx = if self.flipped { -self.scale } else { self.scale };
        [
            x * sx + self.offset[0],
            y * self.scale + self.offset[1],
        ]
    }
    pub fn inverse(self, [x, y]: XY) -> XY {
        let sx = if self.flipped { -self.scale } else { self.scale };
        [
            (x - self.offset[0]) / sx,
            (y - self.offset[1]) / self.scale,
        ]
    }
}

/// Monotonic times for a single viewport. GPUI invokes after_present after
/// its platform present/flush, which does not measure physical scan-out.
/// An idle gap is part of the interval; sample it only during active gestures.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStats {
    pub submitted: Option<std::time::Instant>,
    pub last_presented: Option<std::time::Instant>,
    /// First complete display list presented since viewport creation.
    pub first_complete: Option<std::time::Instant>,
    pub present_interval: Option<std::time::Duration>,
    /// Number of the most recent submitted frame to reach present.
    pub presented_frame: u64,
    pub paint_time: std::time::Duration,
    pub complete: bool,
    pub frames: u64,
    pub items: usize,
}
impl FrameStats {
    pub(super) fn record_present(&mut self, frame: u64, at: std::time::Instant) {
        // A later draw can supersede an unpresented one. GPUI drains both
        // callbacks on the same present, so only the newest draw counts.
        if frame != self.frames || frame <= self.presented_frame {
            return;
        }
        self.presented_frame = frame;
        self.present_interval = self
            .last_presented
            .map(|prev| at.saturating_duration_since(prev));
        self.last_presented = Some(at);
        if self.complete {
            self.first_complete.get_or_insert(at);
        }
    }
}

pub(super) fn valid_camera(center: XY, scale: f64) -> bool {
    center.iter().all(|v| v.is_finite() && v.abs() <= 1e9) && (0.001..=100000.).contains(&scale)
}

impl Viewport {
    pub fn frame_stats(&self) -> FrameStats {
        self.stats.get()
    }

    pub(crate) fn measure(&self, frame: Rect) {
        // Minimized windows and collapsed docks have no drawable surface.
        // Retain the last usable measurement until layout supplies a new one.
        if frame[2] > 1. && frame[3] > 1. && frame.iter().all(|v| v.is_finite()) {
            self.frame.set(frame);
        }
    }

    pub fn size_px(&self) -> Option<XY> {
        let [_, _, w, h] = self.frame.get();
        (w > 1. && h > 1.).then_some([w, h])
    }
    /// Apply an absolute remote camera atomically. Invalid inputs leave
    /// auto-fit and the local pointer unchanged.
    pub fn set_camera(&mut self, center: XY, scale: f64) -> bool {
        if !valid_camera(center, scale) {
            return false;
        }
        self.auto_fit = None;
        self.center = center;
        self.scale = scale;
        self.cursor = None;
        true
    }
    /// The area of the window it was last drawn in.
    pub(crate) fn frame(&self) -> Option<Rect> {
        self.size_px().map(|_| self.frame.get())
    }
    /// What it shows all of, however large the canvas is.
    pub(crate) fn fitted(&self) -> Option<Rect> {
        self.auto_fit
    }
    /// It shows a whole area, however large the canvas is.
    pub fn is_fitted(&self) -> bool {
        self.auto_fit.is_some()
    }
    pub fn camera(&self) -> (XY, f64) {
        if let Some([x, y, r, b]) = self.auto_fit {
            let center = [(x + r) * 0.5, (y + b) * 0.5];
            let Some([w, h]) = self.size_px() else {
                return (center, self.scale);
            };
            let scale = 0.9 * (w / (r - x).abs().max(0.01)).min(h / (b - y).abs().max(0.01));
            (center, scale.clamp(0.001, 100000.))
        } else {
            (self.center, self.scale)
        }
    }
    pub(super) fn transform(&self) -> Transform {
        let [x, y, w, h] = self.frame.get();
        let ([cx, cy], scale) = self.camera();
        let sx = if self.flipped { -scale } else { scale };
        Transform {
            scale,
            offset: [x + w * 0.5 - cx * sx, y + h * 0.5 - cy * scale],
            flipped: self.flipped,
        }
    }
    /// Where a place of the window is now that showed the same of the document when this was the camera.
    pub fn as_seen_from(&self, camera: (XY, f64), p: Point<Pixels>) -> Point<Pixels> {
        let (now, [x, y, w, h], ([cx, cy], scale)) = (self.transform(), self.frame.get(), camera);
        let sx = if self.flipped { -scale } else { scale };
        let then = Transform { scale, offset: [x + w * 0.5 - cx * sx, y + h * 0.5 - cy * scale], flipped: self.flipped };
        let [x, y] = now.project(then.inverse(xy(p)));
        gpui::point(gpui::px(x as f32), gpui::px(y as f32))
    }
    /// Where a point of the document is drawn, from the top left of the view.
    pub fn seen_at(&self, p: XY) -> XY {
        let ([x, y, ..], q) = (self.frame.get(), self.transform().project(p));
        [q[0] - x, q[1] - y]
    }
    pub fn px_per_mm(&self) -> f64 {
        self.camera().1
    }
    pub fn world(&self, p: Point<Pixels>) -> XY {
        self.transform().inverse(xy(p))
    }
    pub fn pointer(&mut self, p: Point<Pixels>) -> XY {
        let q = self.world(p);
        self.cursor = Some(q);
        q
    }
    /// Effective grid spacing in mm, honouring `grid_overrides` when active.
    pub fn active_grid_mm(&self) -> f64 {
        if self.grid_overrides {
            self.grid_override_mm.unwrap_or(self.grid_mm)
        } else {
            self.grid_mm
        }
    }
    pub fn set_fast_grid_1(&mut self) -> f64 {
        self.grid_mm = self.fast_grid_1;
        self.grid_mm
    }
    pub fn set_fast_grid_2(&mut self) -> f64 {
        self.grid_mm = self.fast_grid_2;
        self.grid_mm
    }
    /// Matches KiCad `COMMON_TOOLS::GridFastCycle`: if currently on fast_grid_1, switch to fast_grid_2; otherwise fast_grid_1.
    pub fn cycle_fast_grid(&mut self) -> f64 {
        if (self.grid_mm - self.fast_grid_1).abs() < 1e-9 {
            self.set_fast_grid_2()
        } else {
            self.set_fast_grid_1()
        }
    }
    pub fn snap(&self, p: XY) -> XY {
        self.snap_to(p, 1.)
    }
    /// On this part of the grid: 0.5 also takes the points halfway.
    pub fn snap_to(&self, p: XY, part: f64) -> XY {
        let g = self.active_grid_mm() * part;
        if g.is_finite() && g > 0. {
            std::array::from_fn(|i| ((p[i] - self.grid_at[i]) / g).round() * g + self.grid_at[i])
        } else {
            p
        }
    }
    /// Record the current camera before a discrete zoom/fit/center change.
    pub fn record_zoom(&mut self) {
        let now = self.camera();
        let same = self.zoom_undo.last().is_some_and(|&(c, s)| {
            (c[0] - now.0[0]).abs() < 1e-6 && (c[1] - now.0[1]).abs() < 1e-6 && (s - now.1).abs() < 1e-6
        });
        if !same {
            if self.zoom_undo.len() >= 64 {
                self.zoom_undo.remove(0);
            }
            self.zoom_undo.push(now);
            self.zoom_redo.clear();
        }
    }
    /// Center the viewport on the current cursor position (`common.Control.zoomCenter`), keeping scale.
    pub fn center_on_cursor(&mut self) -> bool {
        let Some(at) = self.cursor else { return false };
        let (_, s) = self.camera();
        self.record_zoom();
        self.auto_fit = None;
        self.center = at;
        self.scale = s;
        true
    }
    /// Cursor position shown in crosshairs and status bar: honors `magnet`, preserves the exact
    /// keyboard-stepped target while `keyboard_cursor` is active, otherwise snaps to `active_grid_mm()`.
    pub fn display_cursor(&self) -> Option<XY> {
        let c = self.cursor?;
        Some(self.magnet.unwrap_or_else(|| if self.keyboard_cursor { c } else { self.snap(c) }))
    }
    /// Step the canvas cursor by 1x or 10x `active_grid_mm()` (`common.Control.cursor{Up,Down,Left,Right}{,Fast}`,
    /// matching KiCad `COMMON_TOOLS::CursorControl`), inverting horizontal world direction when `self.flipped`
    /// and recentering the viewport if the destination crosses outside the measured canvas (`wx_view_controls.cpp:999-1060`).
    pub fn step_cursor(&mut self, dx: i8, dy: i8, fast: bool) -> XY {
        self.step_cursor_by(dx, dy, fast, self.active_grid_mm())
    }
    /// Step the canvas cursor using an explicit grid size in mm (e.g. selection-override grid).
    pub fn step_cursor_by(&mut self, dx: i8, dy: i8, fast: bool, grid_mm: f64) -> XY {
        let step = if grid_mm.is_finite() && grid_mm > 0. { grid_mm } else { 0.5 } * if fast { 10. } else { 1. };
        let [x, y] = self.cursor.unwrap_or_else(|| self.camera().0);
        let sx = if self.flipped { -f64::from(dx) } else { f64::from(dx) };
        let next = [x + sx * step, y + f64::from(dy) * step];
        self.cursor = Some(next);
        if let Some([w, h]) = self.size_px() {
            let (center, scale) = self.camera();
            let px_x = (next[0] - center[0]) * if self.flipped { -scale } else { scale } + w * 0.5;
            let px_y = (next[1] - center[1]) * scale + h * 0.5;
            if px_x < 0. || px_x > w || px_y < 0. || px_y > h {
                self.auto_fit = None;
                self.center = next;
                self.scale = scale;
            }
        }
        next
    }
    /// Return to the previous camera in the zoom history (`common.Control.undoZoom`).
    pub fn undo_zoom(&mut self) -> bool {
        let Some((center, scale)) = self.zoom_undo.pop() else { return false };
        let now = self.camera();
        self.zoom_redo.push(now);
        self.auto_fit = None;
        self.center = center;
        self.scale = scale;
        true
    }
    /// Re-apply an undone camera in the zoom history (`common.Control.redoZoom`).
    pub fn redo_zoom(&mut self) -> bool {
        let Some((center, scale)) = self.zoom_redo.pop() else { return false };
        let now = self.camera();
        self.zoom_undo.push(now);
        self.auto_fit = None;
        self.center = center;
        self.scale = scale;
        true
    }
    /// Zoom in (left drag, `zoom_out = false`: `scale / ratio`) or zoom out (right drag, `zoom_out = true`: `scale * ratio`)
    /// around a dragged world rectangle (`common.Control.zoomTool`, matching KiCad `ZOOM_TOOL::selectRegion`), recording zoom history.
    /// Returns `false` for zero-area rectangles or before layout has measured the viewport.
    pub fn zoom_to_rect(&mut self, rect: Rect, zoom_out: bool) -> bool {
        let [l, u, r, d] = [rect[0].min(rect[2]), rect[1].min(rect[3]), rect[0].max(rect[2]), rect[1].max(rect[3])];
        let (bw, bh) = (r - l, d - u);
        if !bw.is_finite() || !bh.is_finite() || bw <= 1e-6 || bh <= 1e-6 {
            return false;
        }
        let Some([w, h]) = self.size_px() else { return false };
        let (_, cur_scale) = self.camera();
        let (sw, sh) = (w / cur_scale, h / cur_scale);
        let ratio = (bw / sw).max(bh / sh);
        if !ratio.is_finite() || ratio <= 0. {
            return false;
        }
        let scale = if zoom_out { cur_scale * ratio } else { cur_scale / ratio }.clamp(0.001, 100000.);
        self.record_zoom();
        self.auto_fit = None;
        self.center = [(l + r) * 0.5, (u + d) * 0.5];
        self.scale = scale;
        true
    }
    pub fn fit(&mut self, bounds: Rect) {
        if bounds.iter().all(|v| v.is_finite()) {
            if self.size_px().is_some() {
                self.record_zoom();
            }
            self.auto_fit = Some(bounds);
            self.cursor = None;
        }
    }
    pub fn pan(&mut self, [dx, dy]: XY) {
        let ([x, y], s) = self.camera();
        let sx = if self.flipped { -s } else { s };
        self.auto_fit = None;
        self.scale = s;
        self.center = [x - dx / sx, y - dy / s];
    }
    pub fn zoom(&mut self, p: Point<Pixels>, factor: f64) {
        if !factor.is_finite() || factor <= 0. {
            return;
        }
        self.record_zoom();
        let anchor = self.world(p);
        let (c, s) = self.camera();
        self.auto_fit = None;
        self.scale = (s * factor).clamp(0.001, 100000.);
        self.center = std::array::from_fn(|i| anchor[i] + (c[i] - anchor[i]) * s / self.scale);
        self.cursor = Some(anchor);
    }
    pub fn status(&self) -> String {
        let (unit, k) = if self.use_inches {
            ("in", 1. / 25.4)
        } else if self.mil {
            ("mil", 1. / 0.0254)
        } else {
            ("mm", 1.)
        };
        let [x, y] = self.cursor.unwrap_or(self.origin);
        let [dx, dy] = [x - self.origin[0], y - self.origin[1]];
        if self.polar_coords {
            let ro = dx.hypot(dy);
            let theta = (-dy).atan2(dx).to_degrees();
            format!(
                "X {:.3}   Y {:.3}    d {:.3}   θ {:.3}°    Grid {:.4} {}",
                x * k,
                y * k,
                ro * k,
                theta,
                self.active_grid_mm() * k,
                unit
            )
        } else {
            format!(
                "X {:.3}   Y {:.3}    ΔX {:.3}   ΔY {:.3}    Grid {:.4} {}",
                x * k,
                y * k,
                dx * k,
                dy * k,
                self.active_grid_mm() * k,
                unit
            )
        }
    }
    // Keep the displayed lattice nested in the actual snap grid at any zoom.
    pub(super) fn grid_step(&self) -> Option<f64> {
        let mut step = self.active_grid_mm() * self.px_per_mm();
        if !step.is_finite() || step <= 0. {
            return None;
        }
        while step < 14. {
            step *= if self.mil || self.use_inches { 2. } else { 5. };
        }
        Some(step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};
    #[test]
    fn fit_before_layout_then_zoom_and_pan() {
        let mut v = Viewport::default();
        v.fit([-5., 30., 35., 50.]);
        v.clone().measure([200., 100., 800., 600.]);
        assert_eq!(v.world(point(px(600.), px(400.))), [15., 40.]);
        assert_eq!(v.px_per_mm(), 18.);
        let p = point(px(330.), px(202.));
        let q = v.world(p);
        v.zoom(p, 2.);
        v.pan([36., -72.]);
        assert_eq!(v.world(point(px(366.), px(130.))), q);
    }
    #[test]
    fn flipped_viewport_mirrors_x_and_preserves_pan_and_zoom() {
        let mut v = Viewport::default();
        v.measure([100., 50., 800., 600.]);
        v.set_camera([10., 20.], 10.);
        // Center [10, 20] maps to screen center [500, 350] whether flipped or not.
        assert_eq!(v.transform().project([10., 20.]), [500., 350.]);
        assert_eq!(v.transform().project([12., 20.]), [520., 350.]);
        v.flipped = true;
        assert_eq!(v.transform().project([10., 20.]), [500., 350.]);
        assert_eq!(v.transform().project([12., 20.]), [480., 350.]);
        // Zoom keeps world point under cursor fixed; pan shifts it by the drag delta.
        let p = point(px(330.), px(202.));
        let q = v.world(p);
        v.zoom(p, 2.);
        let after_zoom = v.world(p);
        assert!((after_zoom[0] - q[0]).abs() < 1e-9 && (after_zoom[1] - q[1]).abs() < 1e-9);
        v.pan([36., -72.]);
        let after_pan = v.world(point(px(366.), px(130.)));
        assert!((after_pan[0] - q[0]).abs() < 1e-9 && (after_pan[1] - q[1]).abs() < 1e-9);
    }
    #[test]
    fn collapsed_frame_never_fits_to_one_pixel() {
        let mut view = Viewport::default();
        view.fit([0., 0., 600., 420.]);
        view.measure([0., 0., 1., 1.]);
        assert_eq!(view.size_px(), None);
        assert_eq!(view.camera(), ([300., 210.], 8.));
        view.measure([0., 0., 600., 500.]);
        assert_eq!(view.px_per_mm(), 0.9);
        view.measure([0., 0., 0., 300.]);
        assert_eq!(view.px_per_mm(), 0.9);
        view.measure([0., 0., 300., 500.]);
        assert_eq!(view.px_per_mm(), 0.45);
    }

    #[test]
    fn negative_snap_and_units() {
        let mut v = Viewport::default();
        assert_eq!(v.snap([-1.26, 0.25]), [-1.5, 0.5]);
        assert_eq!(v.grid_step(), Some(20.));
        v.grid_at = [0.1, -0.2];
        assert_eq!(v.snap([-1.26, 0.25]), [-1.4, 0.3]);
        v.mil = true;
        v.grid_mm = 0.254;
        assert!(v.status().contains("10.0000 mil"));
        v.mil = false;
        v.use_inches = true;
        v.grid_mm = 2.54;
        assert!(v.status().contains("0.1000 in"));
        v.use_inches = false;
        // Grid overrides replace snap spacing only while enabled.
        v.grid_at = [0., 0.];
        v.grid_mm = 1.0;
        v.grid_override_mm = Some(0.25);
        assert_eq!(v.snap([0.26, 0.]), [0., 0.]);
        v.grid_overrides = true;
        assert_eq!(v.snap([0.26, 0.]), [0.25, 0.]);
        v.grid_overrides = false;
        // Fast grids and cycling match KiCad COMMON_TOOLS::GridFastCycle.
        v.fast_grid_1 = 0.5;
        v.fast_grid_2 = 0.1;
        v.grid_mm = 2.0;
        assert_eq!(v.cycle_fast_grid(), 0.5);
        assert_eq!(v.cycle_fast_grid(), 0.1);
        assert_eq!(v.cycle_fast_grid(), 0.5);
        assert_eq!(v.set_fast_grid_2(), 0.1);
        assert_eq!(v.set_fast_grid_1(), 0.5);
        // Polar coordinates match KiCad's atan2(-dy, dx) convention.
        v.origin = [0., 0.];
        v.cursor = Some([3., -4.]);
        v.polar_coords = true;
        let polar = v.status();
        assert!(polar.contains("d 5.000") && polar.contains("θ 53.130°"), "{polar}");
        v.polar_coords = false;
        v.grid_mm = 0.;
        assert_eq!(v.grid_step(), None);
    }

    #[test]
    fn zoom_center_and_zoom_history_undo_redo() {
        let mut v = Viewport::default();
        v.measure([0., 0., 800., 600.]);
        v.set_camera([10., 20.], 10.);
        assert!(!v.undo_zoom());
        assert!(!v.center_on_cursor());
        v.cursor = Some([25., 35.]);
        assert!(v.center_on_cursor());
        assert_eq!(v.camera(), ([25., 35.], 10.));
        v.zoom(point(px(400.), px(300.)), 2.);
        assert_eq!(v.camera(), ([25., 35.], 20.));
        assert!(v.undo_zoom());
        assert_eq!(v.camera(), ([25., 35.], 10.));
        assert!(v.undo_zoom());
        assert_eq!(v.camera(), ([10., 20.], 10.));
        assert!(!v.undo_zoom());
        assert!(v.redo_zoom());
        assert_eq!(v.camera(), ([25., 35.], 10.));
        assert!(v.redo_zoom());
        assert_eq!(v.camera(), ([25., 35.], 20.));
        assert!(!v.redo_zoom());
        // Zoom to dragged rectangle: zero-area ignored, valid rect fits and records history.
        assert!(!v.zoom_to_rect([10., 10., 10., 20.], false));
        assert!(v.zoom_to_rect([0., 0., 40., 20.], false));
        assert_eq!(v.camera(), ([20., 10.], 20.));
        assert!(v.undo_zoom());
        assert_eq!(v.camera(), ([25., 35.], 20.));
    }
}

#[test]
fn remote_camera_validates_before_replacing() {
    let mut view = Viewport::default();
    assert!(view.set_camera([-17., 0.1], 3.));
    assert!(!view.set_camera([f64::NAN, 0.], 11.));
    assert!(!view.set_camera([0., 1.], 0.));
    assert_eq!(view.camera(), ([-17., 0.1], 3.));
}

#[test]
fn presentation_skips_superseded_and_incomplete_draws() {
    use std::time::{Duration, Instant};
    let t = Instant::now();
    let mut stats = FrameStats {
        frames: 2,
        ..Default::default()
    };
    stats.record_present(1, t);
    assert_eq!(stats.last_presented, None);
    stats.record_present(2, t);
    assert_eq!(stats.last_presented, Some(t));
    assert_eq!(stats.first_complete, None);
    let dt = Duration::from_millis(8);
    stats.frames = 3;
    stats.complete = true;
    stats.record_present(3, t + dt);
    assert_eq!(stats.present_interval, Some(dt));
    stats.frames = 4;
    stats.record_present(4, t + dt * 2);
    assert_eq!(stats.first_complete, Some(t + dt));
    assert_eq!(stats.presented_frame, 4);
}

#[test]
fn zoom_to_rect_doubles_on_left_and_halves_on_right() {
    let mut view = Viewport::default();
    view.measure([0., 0., 200., 100.]);
    assert!(view.set_camera([0., 0.], 2.0));
    // Viewport world size is 100 x 50 mm; half-width x half-height drag is 50 x 25 mm centered at (15, 10).
    assert!(view.zoom_to_rect([-10., -2.5, 40., 22.5], false));
    let (c, s) = view.camera();
    assert!((c[0] - 15.).abs() < 1e-9 && (c[1] - 10.).abs() < 1e-9);
    assert!((s - 4.0).abs() < 1e-9, "left half-size drag should double scale, got {s}");
    // Reset to scale 2.0 and right-drag the same half-size rectangle: should halve scale and center on rect.
    assert!(view.set_camera([0., 0.], 2.0));
    assert!(view.zoom_to_rect([-10., -2.5, 40., 22.5], true));
    let (c, s) = view.camera();
    assert!((c[0] - 15.).abs() < 1e-9 && (c[1] - 10.).abs() < 1e-9);
    assert!((s - 1.0).abs() < 1e-9, "right half-size drag should halve scale, got {s}");
}

#[test]
fn step_cursor_honors_grid_fast_and_flipped_x() {
    let mut v = Viewport::default();
    v.grid_mm = 0.5;
    v.cursor = Some([10., 20.]);
    assert_eq!(v.step_cursor(1, 0, false), [10.5, 20.]);
    assert_eq!(v.step_cursor(0, -1, true), [10.5, 15.]);
    assert_eq!(v.step_cursor(-1, 0, false), [10., 15.]);
    // Flipped board view mirrors horizontal cursor steps (KiCad `mirroredX`).
    v.flipped = true;
    assert_eq!(v.step_cursor(1, 0, false), [9.5, 15.]);
    assert_eq!(v.step_cursor(-1, 0, true), [14.5, 15.]);
    // Stepping across the measured canvas edge recenters on the destination (`wx_view_controls.cpp:999-1060`).
    v.flipped = false;
    v.measure([0., 0., 100., 100.]);
    assert!(v.set_camera([0., 0.], 10.0)); // visible world span is [-5, 5] x [-5, 5]
    v.cursor = Some([3., 0.]);
    assert_eq!(v.step_cursor(1, 0, true), [8., 0.]); // crosses x = 5 edge
    assert_eq!(v.camera().0, [8., 0.]);
    // With keyboard_cursor active, display_cursor preserves the exact target (e.g. 5.2 on 0.2 track grid)
    // instead of re-snapping to current grid 0.5 (5.0).
    v.grid_mm = 0.5;
    v.cursor = Some([5.2, 0.]);
    v.keyboard_cursor = true;
    assert_eq!(v.display_cursor(), Some([5.2, 0.]));
    v.keyboard_cursor = false;
    assert_eq!(v.display_cursor(), Some([5.0, 0.]));
}
