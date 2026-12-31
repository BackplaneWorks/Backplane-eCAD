//! Deterministic priority-based snap resolver ported from KiCad 17.4
//! (`include/snap/snap_resolver.h`, `libs/snap/snap_resolver.cpp`).
//!
//! Coordinates are represented in integer nanometers (`[i64; 2]`, where 1 mm = 1_000_000 nm)
//! so exact axis checks, rounding and stable IDs match KiCad's integer-IU resolver.

use std::cmp::Ordering;
use std::time::{Duration, Instant};

use crate::canvas::XY;

/// Screen-space radius (px) inside which a candidate is snappable.
pub(crate) const SNAP_SCREEN_RADIUS: f64 = 25.0;

/// Default ranking stickiness, as a fraction of `SNAP_SCREEN_RADIUS`.
pub(crate) const SNAP_DEFAULT_RANKING_HYSTERESIS: f64 = 5.0 / SNAP_SCREEN_RADIUS;

/// Exactness tolerance (nm) for non-axis linear/manifold constraints (`LINE_TOLERANCE_IU`).
pub(crate) const LINE_TOLERANCE_IU: f64 = 2.0;

const RANK_EPSILON: f64 = 1e-12;

pub(crate) fn mm_to_iu(mm: f64) -> i64 {
    (mm * 1_000_000.0).round() as i64
}

pub(crate) fn iu_to_mm(iu: i64) -> f64 {
    iu as f64 / 1_000_000.0
}

pub(crate) fn xy_to_iu(p: XY) -> [i64; 2] {
    [mm_to_iu(p[0]), mm_to_iu(p[1])]
}

pub(crate) fn iu_to_xy(p: [i64; 2]) -> XY {
    [iu_to_mm(p[0]), iu_to_mm(p[1])]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum SnapEditorProfile {
    PointEdit,
    ConstrainedMove,
    Draw,
    RigidPlacement,
    Picker,
    Viewer,
    Measurement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum SnapPriorityTier {
    AuthoredIntrinsic = 0,
    Angle = 1,
    Object = 2,
    Grid = 3,
    Cursor = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum SnapCandidateSubtype {
    IntrinsicAnchor,
    ConstructedPoint,
    Intersection,
    TangentNormal,
    BboxLayout,
    FiniteManifold,
    ActiveExtension,
    AngleBranch,
    GridAxis,
    Cursor,
}

fn subtype_rank(s: SnapCandidateSubtype) -> i32 {
    match s {
        SnapCandidateSubtype::IntrinsicAnchor => 0,
        SnapCandidateSubtype::ConstructedPoint | SnapCandidateSubtype::Intersection => 1,
        SnapCandidateSubtype::TangentNormal => 2,
        SnapCandidateSubtype::BboxLayout => 3,
        SnapCandidateSubtype::FiniteManifold => 4,
        SnapCandidateSubtype::ActiveExtension => 5,
        SnapCandidateSubtype::AngleBranch
        | SnapCandidateSubtype::GridAxis
        | SnapCandidateSubtype::Cursor => 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum SnapRelation {
    Coincidence,
    XCoordinate,
    YCoordinate,
    PointOnLine,
    PointOnRay,
    PointOnSegment,
    PointOnCircle,
    PointOnArc,
    Angle,
    Tangent,
    Normal,
    BboxAlignment,
    BboxEqualGap,
    GridX,
    GridY,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SnapResultStatus {
    Success,
    BaseConflict,
    Incompatible,
    Nonconvergent,
    InvalidGeometry,
    BudgetExhausted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(i32)]
pub(crate) enum SnapIdKind {
    ItemGeometry = 0,
    IntrinsicAnchor = 1,
    ConstructedAnchor = 2,
    SelfSegment = 3,
    SelfEndpoint = 4,
    SelfPoint = 5,
    Construction = 6,
    Intersection = 7,
    Tangent = 8,
    Normal = 9,
    AngleBranch = 10,
    BoundsX = 11,
    BoundsY = 12,
    AnchorPointX = 13,
    AnchorPointY = 14,
    EqualGapX = 15,
    EqualGapY = 16,
    CopyGapX = 17,
    CopyGapY = 18,
    GridX = 19,
    GridY = 20,
    SmartGuideX = 21,
    SmartGuideY = 22,
    SmartMidpointX = 23,
    SmartMidpointY = 24,
    SmartGuideDiagonal = 25,
    SmartGuideCollinear = 26,
    SmartGuidePerpendicular = 27,
}

pub(crate) type SnapTargetId = [u8; 16];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct SnapStableId {
    pub(crate) kind: SnapIdKind,
    pub(crate) target: SnapTargetId,
    pub(crate) feature_index: i32,
    pub(crate) solution_branch: i32,
}

impl Default for SnapStableId {
    fn default() -> Self {
        Self {
            kind: SnapIdKind::ItemGeometry,
            target: [0; 16],
            feature_index: 0,
            solution_branch: 0,
        }
    }
}

/// Deterministic 128-bit FNV-1a-based digest for stable snap IDs (order-sensitive over input stream).
struct Hash128 {
    h1: u64,
    h2: u64,
}

impl Hash128 {
    fn new(seed: u32) -> Self {
        Self {
            h1: 0xcbf29ce484222325 ^ u64::from(seed),
            h2: 0x84222325cbf29ce4 ^ (u64::from(seed).rotate_left(17)),
        }
    }

    fn add_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.h1 ^= u64::from(b);
            self.h1 = self.h1.wrapping_mul(0x100000001b3);
            self.h2 ^= u64::from(b).wrapping_add(0x9e);
            self.h2 = self.h2.wrapping_mul(0x100000001b3).rotate_left(7);
        }
    }

    fn add_i32(&mut self, v: i32) {
        self.add_bytes(&v.to_le_bytes());
    }

    fn add_i64(&mut self, v: i64) {
        self.add_bytes(&v.to_le_bytes());
    }

    fn finish(self) -> SnapTargetId {
        let mut out = [0u8; 16];
        out[..8].copy_from_slice(&self.h1.to_le_bytes());
        out[8..].copy_from_slice(&self.h2.to_le_bytes());
        out
    }
}

pub(crate) fn snap_target_from_str(s: &str) -> SnapTargetId {
    let mut h = Hash128::new(0x534e5447);
    h.add_bytes(s.as_bytes());
    h.finish()
}

fn id_fingerprint(id: &SnapStableId) -> SnapTargetId {
    let mut h = Hash128::new(0x53494446);
    h.add_bytes(&id.target);
    h.add_i32(id.kind as i32);
    h.add_i32(id.feature_index);
    h.add_i32(id.solution_branch);
    h.finish()
}

fn pair_target(first: &SnapTargetId, second: &SnapTargetId) -> SnapTargetId {
    let mut h = Hash128::new(0x53494450);
    h.add_bytes(first);
    h.add_bytes(second);
    h.finish()
}

pub(crate) fn make_derived_snap_id(
    kind: SnapIdKind,
    source: &SnapStableId,
    feature_index: i32,
    solution_branch: i32,
) -> SnapStableId {
    SnapStableId {
        kind,
        target: id_fingerprint(source),
        feature_index,
        solution_branch,
    }
}

pub(crate) fn make_intersection_snap_id(
    first: &SnapStableId,
    second: &SnapStableId,
    solution_branch: i32,
) -> SnapStableId {
    let (a, b) = if second < first {
        (second, first)
    } else {
        (first, second)
    };
    SnapStableId {
        kind: SnapIdKind::Intersection,
        target: pair_target(&id_fingerprint(a), &id_fingerprint(b)),
        feature_index: 0,
        solution_branch,
    }
}

pub(crate) fn make_point_snap_id(
    kind: SnapIdKind,
    point: [i64; 2],
    feature_index: i32,
) -> SnapStableId {
    let mut h = Hash128::new(0x534e4150);
    h.add_i32(kind as i32);
    h.add_i64(point[0]);
    h.add_i64(point[1]);
    h.add_i32(feature_index);
    SnapStableId {
        kind,
        target: h.finish(),
        feature_index,
        solution_branch: 0,
    }
}

pub(crate) fn make_composite_snap_id(
    kind: SnapIdKind,
    targets: &[SnapTargetId],
    feature_index: i32,
) -> SnapStableId {
    let mut sorted = targets.to_vec();
    sorted.sort();
    let mut h = Hash128::new(0x53494443);
    h.add_i32(kind as i32);
    h.add_i32(sorted.len() as i32);
    for t in &sorted {
        h.add_bytes(t);
    }
    h.add_i32(feature_index);
    SnapStableId {
        kind,
        target: h.finish(),
        feature_index,
        solution_branch: 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SnapGuideStyle {
    SnapLine,
    DimensionBracket,
    InferenceLine,
    InferenceSpan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SnapGuide {
    pub(crate) start: [i64; 2],
    pub(crate) end: [i64; 2],
    pub(crate) style: SnapGuideStyle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum SnapReferenceKind {
    #[default]
    None,
    BoundsFeature,
    AnchorPoint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SnapReferencePreference {
    pub(crate) kind: SnapReferenceKind,
    pub(crate) horizontal_feature: i32,
    pub(crate) vertical_feature: i32,
}

impl Default for SnapReferencePreference {
    fn default() -> Self {
        Self {
            kind: SnapReferenceKind::None,
            horizontal_feature: -1,
            vertical_feature: -1,
        }
    }
}

/// Axis-aligned bounding box in integer nanometers `[min_x, min_y, max_x, max_y]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Box2I {
    pub(crate) min_x: i64,
    pub(crate) min_y: i64,
    pub(crate) max_x: i64,
    pub(crate) max_y: i64,
}

impl Box2I {
    pub(crate) fn new(x0: i64, y0: i64, x1: i64, y1: i64) -> Self {
        Self {
            min_x: x0.min(x1),
            min_y: y0.min(y1),
            max_x: x0.max(x1),
            max_y: y0.max(y1),
        }
    }

    pub(crate) fn width(self) -> i64 {
        self.max_x - self.min_x
    }

    pub(crate) fn height(self) -> i64 {
        self.max_y - self.min_y
    }

    pub(crate) fn centre(self) -> [i64; 2] {
        [(self.min_x + self.max_x) / 2, (self.min_y + self.max_y) / 2]
    }

    pub(crate) fn offset(self, delta: [i64; 2]) -> Self {
        Self {
            min_x: self.min_x + delta[0],
            min_y: self.min_y + delta[1],
            max_x: self.max_x + delta[0],
            max_y: self.max_y + delta[1],
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SnapSourceContext {
    pub(crate) profile: SnapEditorProfile,
    pub(crate) source_point: [i64; 2],
    pub(crate) stationary_source_leg: Option<[i64; 2]>,
    pub(crate) moving_features: Vec<SnapStableId>,
    pub(crate) stationary_self_features: Vec<SnapStableId>,
    pub(crate) moving_item: Option<SnapStableId>,
    pub(crate) moving_bounds: Option<Box2I>,
    pub(crate) moving_reference_point: Option<[i64; 2]>,
    pub(crate) reference_preference: SnapReferencePreference,
}

impl Default for SnapSourceContext {
    fn default() -> Self {
        Self {
            profile: SnapEditorProfile::Picker,
            source_point: [0, 0],
            stationary_source_leg: None,
            moving_features: Vec::new(),
            stationary_self_features: Vec::new(),
            moving_item: None,
            moving_bounds: None,
            moving_reference_point: None,
            reference_preference: SnapReferencePreference::default(),
        }
    }
}

/// Geometry primitives participating in object-geometry snapping and manifold intersections.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum IntersectableGeom {
    Seg([i64; 2], [i64; 2]),
    Line([i64; 2], [i64; 2]),
    HalfLine([i64; 2], [i64; 2]),
    Circle {
        center: [i64; 2],
        radius: i64,
    },
    Arc {
        center: [i64; 2],
        radius: i64,
        start: [i64; 2],
        mid: [i64; 2],
        end: [i64; 2],
    },
}

fn sq_dist(a: [i64; 2], b: [i64; 2]) -> f64 {
    let dx = (a[0] - b[0]) as f64;
    let dy = (a[1] - b[1]) as f64;
    dx * dx + dy * dy
}

fn dist(a: [i64; 2], b: [i64; 2]) -> f64 {
    sq_dist(a, b).sqrt()
}

fn point_on_arc_span(
    center: [i64; 2],
    start: [i64; 2],
    mid: [i64; 2],
    end: [i64; 2],
    p: [i64; 2],
) -> bool {
    let a0 = ((start[1] - center[1]) as f64).atan2((start[0] - center[0]) as f64);
    let am = ((mid[1] - center[1]) as f64).atan2((mid[0] - center[0]) as f64);
    let a1 = ((end[1] - center[1]) as f64).atan2((end[0] - center[0]) as f64);
    let ap = ((p[1] - center[1]) as f64).atan2((p[0] - center[0]) as f64);
    let norm = |x: f64| x.rem_euclid(std::f64::consts::TAU);
    let dm = norm(am - a0);
    let d1 = norm(a1 - a0);
    let dp = norm(ap - a0);
    let eps = 1e-5;
    if dm <= d1 {
        dp <= d1 + eps || dp >= std::f64::consts::TAU - eps
    } else {
        dp >= d1 - eps || dp <= eps
    }
}

impl IntersectableGeom {
    pub(crate) fn nearest_point(&self, p: [i64; 2]) -> [i64; 2] {
        match *self {
            Self::Seg(a, b) => {
                let dx = (b[0] - a[0]) as f64;
                let dy = (b[1] - a[1]) as f64;
                let len2 = dx * dx + dy * dy;
                if len2 <= RANK_EPSILON {
                    return a;
                }
                let t = (((p[0] - a[0]) as f64 * dx + (p[1] - a[1]) as f64 * dy) / len2)
                    .clamp(0.0, 1.0);
                [
                    (a[0] as f64 + dx * t).round() as i64,
                    (a[1] as f64 + dy * t).round() as i64,
                ]
            }
            Self::Line(a, b) => {
                let dx = (b[0] - a[0]) as f64;
                let dy = (b[1] - a[1]) as f64;
                let len2 = dx * dx + dy * dy;
                if len2 <= RANK_EPSILON {
                    return a;
                }
                let t = ((p[0] - a[0]) as f64 * dx + (p[1] - a[1]) as f64 * dy) / len2;
                [
                    (a[0] as f64 + dx * t).round() as i64,
                    (a[1] as f64 + dy * t).round() as i64,
                ]
            }
            Self::HalfLine(a, b) => {
                let dx = (b[0] - a[0]) as f64;
                let dy = (b[1] - a[1]) as f64;
                let len2 = dx * dx + dy * dy;
                if len2 <= RANK_EPSILON {
                    return a;
                }
                let t = (((p[0] - a[0]) as f64 * dx + (p[1] - a[1]) as f64 * dy) / len2).max(0.0);
                [
                    (a[0] as f64 + dx * t).round() as i64,
                    (a[1] as f64 + dy * t).round() as i64,
                ]
            }
            Self::Circle { center, radius } => {
                let dx = (p[0] - center[0]) as f64;
                let dy = (p[1] - center[1]) as f64;
                let len = dx.hypot(dy);
                if len <= RANK_EPSILON {
                    return [center[0] + radius, center[1]];
                }
                let scale = radius as f64 / len;
                [
                    (center[0] as f64 + dx * scale).round() as i64,
                    (center[1] as f64 + dy * scale).round() as i64,
                ]
            }
            Self::Arc {
                center,
                radius,
                start,
                mid,
                end,
            } => {
                let on_circle = (Self::Circle { center, radius }).nearest_point(p);
                if point_on_arc_span(center, start, mid, end, on_circle) {
                    on_circle
                } else if sq_dist(p, start) <= sq_dist(p, end) {
                    start
                } else {
                    end
                }
            }
        }
    }

    pub(crate) fn distance(&self, p: [i64; 2]) -> f64 {
        match *self {
            Self::Circle { center, radius } => {
                let d = ((p[0] - center[0]) as f64).hypot((p[1] - center[1]) as f64);
                (d - radius as f64).abs()
            }
            _ => dist(self.nearest_point(p), p),
        }
    }

    pub(crate) fn arc_contains(&self, p: [i64; 2], tol: f64) -> bool {
        match *self {
            Self::Arc {
                center,
                radius,
                start,
                mid,
                end,
            } => {
                let d = ((p[0] - center[0]) as f64).hypot((p[1] - center[1]) as f64);
                (d - radius as f64).abs() <= tol
                    && point_on_arc_span(center, start, mid, end, p)
            }
            _ => self.distance(p) <= tol,
        }
    }
}

fn linear_endpoints(g: &IntersectableGeom) -> Option<([i64; 2], [i64; 2], bool, bool)> {
    match *g {
        IntersectableGeom::Seg(a, b) => Some((a, b, true, true)),
        IntersectableGeom::HalfLine(a, b) => Some((a, b, true, false)),
        IntersectableGeom::Line(a, b) => Some((a, b, false, false)),
        _ => None,
    }
}

fn circle_params(g: &IntersectableGeom) -> Option<([i64; 2], i64, Option<([i64; 2], [i64; 2], [i64; 2])>)> {
    match *g {
        IntersectableGeom::Circle { center, radius } => Some((center, radius, None)),
        IntersectableGeom::Arc {
            center,
            radius,
            start,
            mid,
            end,
        } => Some((center, radius, Some((start, mid, end)))),
        _ => None,
    }
}

/// Compute exact intersections between any two `IntersectableGeom` manifolds.
pub(crate) fn intersect_geoms(first: &IntersectableGeom, second: &IntersectableGeom) -> Vec<[i64; 2]> {
    let mut out = Vec::new();
    match (linear_endpoints(first), linear_endpoints(second)) {
        (Some((a1, b1, min1, max1)), Some((a2, b2, min2, max2))) => {
            let d1x = (b1[0] - a1[0]) as f64;
            let d1y = (b1[1] - a1[1]) as f64;
            let d2x = (b2[0] - a2[0]) as f64;
            let d2y = (b2[1] - a2[1]) as f64;
            let det = d1x * d2y - d1y * d2x;
            if det.abs() <= RANK_EPSILON {
                return out;
            }
            let rx = (a2[0] - a1[0]) as f64;
            let ry = (a2[1] - a1[1]) as f64;
            let t1 = (rx * d2y - ry * d2x) / det;
            let t2 = (rx * d1y - ry * d1x) / det;
            let eps = 1e-9;
            if (min1 && t1 < -eps) || (max1 && t1 > 1.0 + eps) {
                return out;
            }
            if (min2 && t2 < -eps) || (max2 && t2 > 1.0 + eps) {
                return out;
            }
            let x = a1[0] as f64 + d1x * t1;
            let y = a1[1] as f64 + d1y * t1;
            if x.is_finite() && y.is_finite() && x.abs() <= i64::MAX as f64 / 4.0 && y.abs() <= i64::MAX as f64 / 4.0 {
                out.push([x.round() as i64, y.round() as i64]);
            }
        }
        (Some(lin), None) => {
            if let Some(circ) = circle_params(second) {
                intersect_linear_circle(lin, circ, &mut out);
            }
        }
        (None, Some(lin)) => {
            if let Some(circ) = circle_params(first) {
                intersect_linear_circle(lin, circ, &mut out);
            }
        }
        (None, None) => {
            if let (Some(c1), Some(c2)) = (circle_params(first), circle_params(second)) {
                intersect_circle_circle(c1, c2, &mut out);
            }
        }
    }
    out
}

fn intersect_linear_circle(
    (a, b, min_t, max_t): ([i64; 2], [i64; 2], bool, bool),
    (center, radius, arc): ([i64; 2], i64, Option<([i64; 2], [i64; 2], [i64; 2])>),
    out: &mut Vec<[i64; 2]>,
) {
    let dx = (b[0] - a[0]) as f64;
    let dy = (b[1] - a[1]) as f64;
    let div = dx * dx + dy * dy;
    if div <= RANK_EPSILON {
        return;
    }
    let cx = (center[0] - a[0]) as f64;
    let cy = (center[1] - a[1]) as f64;
    let t_proj = (cx * dx + cy * dy) / div;
    let px = a[0] as f64 + dx * t_proj;
    let py = a[1] as f64 + dy * t_proj;
    let perp_sq = (px - center[0] as f64).powi(2) + (py - center[1] as f64).powi(2);
    let r_sq = (radius as f64).powi(2);
    if perp_sq > r_sq {
        return;
    }
    let dt = ((r_sq - perp_sq).max(0.0) / div).sqrt();
    let eps = 1e-9;
    for t in [t_proj + dt, t_proj - dt] {
        if (min_t && t < -eps) || (max_t && t > 1.0 + eps) {
            continue;
        }
        let pt = [
            (a[0] as f64 + dx * t).round() as i64,
            (a[1] as f64 + dy * t).round() as i64,
        ];
        if let Some((start, mid, end)) = arc {
            if !point_on_arc_span(center, start, mid, end, pt) {
                continue;
            }
        }
        out.push(pt);
    }
}

fn intersect_circle_circle(
    (c1, r1, arc1): ([i64; 2], i64, Option<([i64; 2], [i64; 2], [i64; 2])>),
    (c2, r2, arc2): ([i64; 2], i64, Option<([i64; 2], [i64; 2], [i64; 2])>),
    out: &mut Vec<[i64; 2]>,
) {
    let dx = (c2[0] - c1[0]) as f64;
    let dy = (c2[1] - c1[1]) as f64;
    let d = dx.hypot(dy);
    let r1f = r1 as f64;
    let r2f = r2 as f64;
    if d <= RANK_EPSILON || d > r1f + r2f + 1.0 || d < (r1f - r2f).abs() - 1.0 {
        return;
    }
    let a = (r1f * r1f - r2f * r2f + d * d) / (2.0 * d);
    let h = (r1f * r1f - a * a).max(0.0).sqrt();
    let mx = c1[0] as f64 + a * dx / d;
    let my = c1[1] as f64 + a * dy / d;
    let rx = -dy * (h / d);
    let ry = dx * (h / d);
    for sign in [1.0, -1.0] {
        let pt = [(mx + sign * rx).round() as i64, (my + sign * ry).round() as i64];
        if let Some((s, m, e)) = arc1 {
            if !point_on_arc_span(c1, s, m, e, pt) {
                continue;
            }
        }
        if let Some((s, m, e)) = arc2 {
            if !point_on_arc_span(c2, s, m, e, pt) {
                continue;
            }
        }
        out.push(pt);
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SnapCandidate {
    pub(crate) id: SnapStableId,
    pub(crate) priority: SnapPriorityTier,
    pub(crate) subtype: SnapCandidateSubtype,
    pub(crate) relation: SnapRelation,
    pub(crate) origin: [f64; 2],
    pub(crate) direction: [f64; 2],
    pub(crate) normalized_screen_residual: f64,
    pub(crate) reference_affinity: i32,
    pub(crate) consumed_dof: i32,
    pub(crate) finite: bool,
    pub(crate) domain_start: f64,
    pub(crate) domain_end: f64,
    pub(crate) guides: Vec<SnapGuide>,
    pub(crate) manifold: Option<IntersectableGeom>,
}

impl SnapCandidate {
    pub(crate) fn point(
        id: SnapStableId,
        priority: SnapPriorityTier,
        subtype: SnapCandidateSubtype,
        point: [i64; 2],
        residual: f64,
    ) -> Self {
        Self {
            id,
            priority,
            subtype,
            relation: SnapRelation::Coincidence,
            origin: [point[0] as f64, point[1] as f64],
            direction: [0.0, 0.0],
            normalized_screen_residual: residual,
            reference_affinity: 0,
            consumed_dof: 2,
            finite: false,
            domain_start: 0.0,
            domain_end: 0.0,
            guides: Vec::new(),
            manifold: None,
        }
    }

    pub(crate) fn line(
        id: SnapStableId,
        priority: SnapPriorityTier,
        subtype: SnapCandidateSubtype,
        origin: [i64; 2],
        direction: [f64; 2],
        residual: f64,
    ) -> Self {
        Self {
            id,
            priority,
            subtype,
            relation: if priority == SnapPriorityTier::Angle {
                SnapRelation::Angle
            } else {
                SnapRelation::PointOnLine
            },
            origin: [origin[0] as f64, origin[1] as f64],
            direction,
            normalized_screen_residual: residual,
            reference_affinity: 0,
            consumed_dof: 1,
            finite: false,
            domain_start: 0.0,
            domain_end: 0.0,
            guides: Vec::new(),
            manifold: None,
        }
    }

    pub(crate) fn axis_x(
        id: SnapStableId,
        priority: SnapPriorityTier,
        subtype: SnapCandidateSubtype,
        coordinate: i64,
        residual: f64,
    ) -> Self {
        Self {
            id,
            priority,
            subtype,
            relation: if priority == SnapPriorityTier::Grid {
                SnapRelation::GridX
            } else {
                SnapRelation::XCoordinate
            },
            origin: [coordinate as f64, 0.0],
            direction: [1.0, 0.0],
            normalized_screen_residual: residual,
            reference_affinity: 0,
            consumed_dof: 1,
            finite: false,
            domain_start: 0.0,
            domain_end: 0.0,
            guides: Vec::new(),
            manifold: None,
        }
    }

    pub(crate) fn axis_y(
        id: SnapStableId,
        priority: SnapPriorityTier,
        subtype: SnapCandidateSubtype,
        coordinate: i64,
        residual: f64,
    ) -> Self {
        Self {
            id,
            priority,
            subtype,
            relation: if priority == SnapPriorityTier::Grid {
                SnapRelation::GridY
            } else {
                SnapRelation::YCoordinate
            },
            origin: [0.0, coordinate as f64],
            direction: [0.0, 1.0],
            normalized_screen_residual: residual,
            reference_affinity: 0,
            consumed_dof: 1,
            finite: false,
            domain_start: 0.0,
            domain_end: 0.0,
            guides: Vec::new(),
            manifold: None,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SnapResult {
    pub(crate) status: SnapResultStatus,
    pub(crate) accepted: Vec<SnapStableId>,
    pub(crate) position: [i64; 2],
    pub(crate) remaining_dof: i32,
    pub(crate) quantized_residuals: Vec<f64>,
    pub(crate) guides: Vec<SnapGuide>,
}

impl Default for SnapResult {
    fn default() -> Self {
        Self {
            status: SnapResultStatus::Success,
            accepted: Vec::new(),
            position: [0, 0],
            remaining_dof: 2,
            quantized_residuals: Vec::new(),
            guides: Vec::new(),
        }
    }
}

impl SnapResult {
    pub(crate) fn accepted(&self, id: &SnapStableId) -> bool {
        self.accepted.contains(id)
    }
}

fn layout_axis(c: &SnapCandidate) -> Option<bool> {
    if c.subtype != SnapCandidateSubtype::BboxLayout {
        return None;
    }
    if c.direction[0] != 0.0 && c.direction[1] != 0.0 {
        return None;
    }
    Some(c.direction[0].abs() >= c.direction[1].abs())
}

#[derive(Clone, Copy)]
struct Equation {
    a: f64,
    b: f64,
    c: f64,
    exact: bool,
}

fn equation_line(eq: Equation) -> IntersectableGeom {
    let origin = if eq.a.abs() > eq.b.abs() {
        [eq.c / eq.a, 0.0]
    } else {
        [0.0, eq.c / eq.b]
    };
    let len = eq.b.hypot(-eq.a);
    let dx = eq.b * (1_000_000.0 / len);
    let dy = -eq.a * (1_000_000.0 / len);
    IntersectableGeom::Line(
        [origin[0].round() as i64, origin[1].round() as i64],
        [(origin[0] + dx).round() as i64, (origin[1] + dy).round() as i64],
    )
}

fn build_equations(candidates: &[SnapCandidate]) -> Vec<Equation> {
    let mut out = Vec::new();
    for c in candidates {
        match c.relation {
            SnapRelation::Coincidence | SnapRelation::Tangent | SnapRelation::Normal => {
                out.push(Equation { a: 1.0, b: 0.0, c: c.origin[0], exact: true });
                out.push(Equation { a: 0.0, b: 1.0, c: c.origin[1], exact: true });
            }
            SnapRelation::XCoordinate | SnapRelation::GridX => {
                out.push(Equation { a: 1.0, b: 0.0, c: c.origin[0], exact: true });
            }
            SnapRelation::YCoordinate | SnapRelation::GridY => {
                out.push(Equation { a: 0.0, b: 1.0, c: c.origin[1], exact: true });
            }
            SnapRelation::BboxAlignment | SnapRelation::BboxEqualGap => {
                if c.direction[0] != 0.0 {
                    out.push(Equation { a: 1.0, b: 0.0, c: c.origin[0], exact: true });
                } else if c.direction[1] != 0.0 {
                    out.push(Equation { a: 0.0, b: 1.0, c: c.origin[1], exact: true });
                }
            }
            SnapRelation::PointOnLine
            | SnapRelation::PointOnRay
            | SnapRelation::PointOnSegment
            | SnapRelation::Angle => {
                let a = -c.direction[1];
                let b = c.direction[0];
                out.push(Equation {
                    a,
                    b,
                    c: a * c.origin[0] + b * c.origin[1],
                    exact: false,
                });
            }
            _ => {}
        }
    }
    out
}

fn solve_candidates(
    ctx: &SnapSourceContext,
    candidates: &[SnapCandidate],
) -> Option<([i64; 2], i32, Vec<f64>)> {
    let constraints = build_equations(candidates);
    let mut nonlinear: Vec<&IntersectableGeom> = Vec::new();
    for c in candidates {
        if let Some(ref m) = c.manifold {
            if matches!(
                m,
                IntersectableGeom::Circle { .. } | IntersectableGeom::Arc { .. }
            ) {
                nonlinear.push(m);
            }
        }
    }

    let mut first: Option<Equation> = None;
    let mut second: Option<Equation> = None;
    for &eq in &constraints {
        if eq.a.hypot(eq.b) <= RANK_EPSILON {
            return None;
        }
        if first.is_none() {
            first = Some(eq);
            continue;
        }
        let f = first.unwrap();
        let det = f.a * eq.b - eq.a * f.b;
        if det.abs() > RANK_EPSILON {
            second = Some(eq);
            break;
        }
    }

    let mut x = ctx.source_point[0] as f64;
    let mut y = ctx.source_point[1] as f64;
    let mut remaining_dof;

    if let (Some(f), Some(s)) = (first, second) {
        let det = f.a * s.b - s.a * f.b;
        x = (f.c * s.b - s.c * f.b) / det;
        y = (f.a * s.c - s.a * f.c) / det;
        remaining_dof = 0;
    } else if let Some(f) = first {
        let div = f.a * f.a + f.b * f.b;
        let delta = (f.c - f.a * x - f.b * y) / div;
        x += delta * f.a;
        y += delta * f.b;
        remaining_dof = 1;
    } else {
        remaining_dof = 2;
    }

    if second.is_none() && !nonlinear.is_empty() {
        let mut pts = if let Some(f) = first {
            let line = equation_line(f);
            intersect_geoms(&line, nonlinear[0])
        } else if nonlinear.len() >= 2 {
            intersect_geoms(nonlinear[0], nonlinear[1])
        } else {
            vec![nonlinear[0].nearest_point(ctx.source_point)]
        };
        pts.sort_by(|a, b| {
            sq_dist(*a, ctx.source_point)
                .total_cmp(&sq_dist(*b, ctx.source_point))
                .then_with(|| a[0].cmp(&b[0]))
                .then_with(|| a[1].cmp(&b[1]))
        });
        pts.dedup();
        let best = *pts.first()?;
        x = best[0] as f64;
        y = best[1] as f64;
        remaining_dof = if first.is_some() || nonlinear.len() >= 2 {
            0
        } else {
            1
        };
    }

    // Reject near-parallel intersections outside 32-bit IU coordinate bounds (matching KiCad).
    if !x.is_finite()
        || !y.is_finite()
        || x.abs() > i32::MAX as f64
        || y.abs() > i32::MAX as f64
    {
        return None;
    }

    let pos = [x.round() as i64, y.round() as i64];
    let mut residuals = Vec::with_capacity(constraints.len());

    for &eq in &constraints {
        let res = (eq.a * pos[0] as f64 + eq.b * pos[1] as f64 - eq.c).abs() / eq.a.hypot(eq.b);
        residuals.push(res);
        if eq.exact {
            if res != 0.0 {
                return None;
            }
        } else if res > LINE_TOLERANCE_IU {
            return None;
        }
    }

    for c in candidates {
        if let Some(ref m) = c.manifold {
            if m.distance(pos) > LINE_TOLERANCE_IU {
                return None;
            }
        }
        if !c.finite {
            continue;
        }
        let ox = pos[0] as f64 - c.origin[0];
        let oy = pos[1] as f64 - c.origin[1];
        let div = c.direction[0] * c.direction[0] + c.direction[1] * c.direction[1];
        if div <= RANK_EPSILON {
            return None;
        }
        let param = (ox * c.direction[0] + oy * c.direction[1]) / div;
        if param < c.domain_start || param > c.domain_end {
            return None;
        }
    }

    Some((pos, remaining_dof, residuals))
}

pub(crate) type FeasibilityCallback =
    Box<dyn Fn(&SnapSourceContext, &[SnapCandidate]) -> SnapResult>;
pub(crate) type ClockCallback = Box<dyn Fn() -> Instant>;

/// Deterministic priority-based snap resolver (`SNAP_RESOLVER`).
pub(crate) struct SnapResolver {
    candidates: Vec<SnapCandidate>,
    retained_candidate: Option<SnapStableId>,
    sticky_candidates: Vec<SnapStableId>,
    ranking_hysteresis: f64,
    feasibility_callback: Option<FeasibilityCallback>,
    clock: Option<ClockCallback>,
    deadline: Option<Duration>,
}

impl Default for SnapResolver {
    fn default() -> Self {
        Self {
            candidates: Vec::new(),
            retained_candidate: None,
            sticky_candidates: Vec::new(),
            ranking_hysteresis: SNAP_DEFAULT_RANKING_HYSTERESIS,
            feasibility_callback: None,
            clock: None,
            deadline: None,
        }
    }
}

impl SnapResolver {
    pub(crate) fn add_candidate(&mut self, candidate: SnapCandidate) {
        self.candidates.push(candidate);
    }

    pub(crate) fn add_candidates(&mut self, candidates: impl IntoIterator<Item = SnapCandidate>) {
        self.candidates.extend(candidates);
    }

    pub(crate) fn clear(&mut self) {
        self.candidates.clear();
    }

    pub(crate) fn set_retained_candidate(&mut self, id: Option<SnapStableId>) {
        self.retained_candidate = id;
    }

    pub(crate) fn set_sticky_candidates(&mut self, ids: Vec<SnapStableId>) {
        self.sticky_candidates = ids;
    }

    pub(crate) fn set_ranking_hysteresis(&mut self, normalized_residual: f64) {
        self.ranking_hysteresis = normalized_residual.max(0.0);
    }

    pub(crate) fn set_feasibility_callback(&mut self, cb: FeasibilityCallback) {
        self.feasibility_callback = Some(cb);
    }

    pub(crate) fn set_clock(&mut self, cb: ClockCallback) {
        self.clock = Some(cb);
    }

    pub(crate) fn set_deadline(&mut self, deadline: Duration) {
        self.deadline = Some(deadline);
    }

    fn has_hysteresis(&self, id: &SnapStableId) -> bool {
        if self.retained_candidate.as_ref() == Some(id) {
            return true;
        }
        self.sticky_candidates.contains(id)
    }

    fn now(&self) -> Instant {
        self.clock.as_ref().map_or_else(Instant::now, |c| c())
    }

    pub(crate) fn resolve(&self, ctx: &SnapSourceContext) -> SnapResult {
        struct Ranked<'a> {
            candidate: &'a SnapCandidate,
            subtype_rank: i32,
            hysteresis: bool,
            effective_residual: f64,
        }

        let mut ranked: Vec<Ranked<'_>> = self
            .candidates
            .iter()
            .map(|c| {
                let hyst = self.has_hysteresis(&c.id);
                let eff = (c.normalized_screen_residual
                    - if hyst { self.ranking_hysteresis } else { 0.0 })
                .max(0.0);
                Ranked {
                    candidate: c,
                    subtype_rank: subtype_rank(c.subtype),
                    hysteresis: hyst,
                    effective_residual: eff,
                }
            })
            .collect();

        ranked.sort_by(|l, r| {
            let lc = l.candidate;
            let rc = r.candidate;
            lc.priority
                .cmp(&rc.priority)
                .then_with(|| l.subtype_rank.cmp(&r.subtype_rank))
                .then_with(|| (-lc.consumed_dof).cmp(&(-rc.consumed_dof)))
                .then_with(|| lc.reference_affinity.cmp(&rc.reference_affinity))
                .then_with(|| {
                    l.effective_residual
                        .partial_cmp(&r.effective_residual)
                        .unwrap_or(Ordering::Equal)
                })
                .then_with(|| (!l.hysteresis).cmp(&(!r.hysteresis)))
                .then_with(|| lc.id.cmp(&rc.id))
        });

        let mut result = SnapResult {
            position: ctx.source_point,
            ..SnapResult::default()
        };
        let mut accepted_candidates: Vec<SnapCandidate> = Vec::with_capacity(5);
        let mut processed = vec![false; ranked.len()];
        let start = self.now();
        let mut budget_exhausted = false;

        if let Some(ref cb) = self.feasibility_callback {
            let base = cb(ctx, &[]);
            if base.status != SnapResultStatus::Success {
                return base;
            }
            result = base;
        }

        let trial = |cand: &SnapCandidate, accepted: &mut Vec<SnapCandidate>| -> Option<SnapResult> {
            accepted.push(cand.clone());
            let outcome = if let Some(ref cb) = self.feasibility_callback {
                let tr = cb(ctx, accepted);
                (tr.status == SnapResultStatus::Success).then_some(tr)
            } else {
                solve_candidates(ctx, accepted).map(|(pos, dof, residuals)| SnapResult {
                    status: SnapResultStatus::Success,
                    accepted: Vec::new(),
                    position: pos,
                    remaining_dof: dof,
                    quantized_residuals: residuals,
                    guides: Vec::new(),
                })
            };
            accepted.pop();
            outcome
        };

        // 1. Authored intrinsic constraints (mandatory prefix).
        for i in 0..ranked.len() {
            if result.remaining_dof <= 0 {
                break;
            }
            if ranked[i].candidate.priority == SnapPriorityTier::AuthoredIntrinsic {
                if let Some(tr) = trial(ranked[i].candidate, &mut accepted_candidates) {
                    accepted_candidates.push(ranked[i].candidate.clone());
                    result = tr;
                }
                processed[i] = true;
            }
        }

        // 2. Angle branches (tried from common base, first feasible wins).
        let mut accepted_angle: Option<(usize, SnapResult)> = None;
        for i in 0..ranked.len() {
            if result.remaining_dof <= 0 {
                break;
            }
            if ranked[i].candidate.priority != SnapPriorityTier::Angle {
                continue;
            }
            if let Some(tr) = trial(ranked[i].candidate, &mut accepted_candidates) {
                if accepted_angle.is_none() {
                    accepted_angle = Some((i, tr));
                }
            }
            processed[i] = true;
        }
        if let Some((idx, tr)) = accepted_angle {
            accepted_candidates.push(ranked[idx].candidate.clone());
            result = tr;
        }

        // 3. Best intrinsic anchor.
        for i in 0..ranked.len() {
            if result.remaining_dof <= 0 {
                break;
            }
            if !processed[i]
                && ranked[i].candidate.subtype == SnapCandidateSubtype::IntrinsicAnchor
            {
                if let Some(tr) = trial(ranked[i].candidate, &mut accepted_candidates) {
                    accepted_candidates.push(ranked[i].candidate.clone());
                    result = tr;
                }
                processed[i] = true;
                break;
            }
        }

        // 4. Retained candidate.
        if let Some(ref retained) = self.retained_candidate {
            for i in 0..ranked.len() {
                if result.remaining_dof <= 0 {
                    break;
                }
                if !processed[i] && &ranked[i].candidate.id == retained {
                    if let Some(tr) = trial(ranked[i].candidate, &mut accepted_candidates) {
                        accepted_candidates.push(ranked[i].candidate.clone());
                        result = tr;
                    }
                    processed[i] = true;
                    break;
                }
            }
        }

        // 5. Remaining candidates (with deadline guard allowing 1 late GridX + 1 late GridY).
        let mut late_grid_x = false;
        let mut late_grid_y = false;
        for i in 0..ranked.len() {
            if processed[i] {
                continue;
            }
            if result.remaining_dof <= 0 {
                break;
            }
            let cand = ranked[i].candidate;
            if let Some(dl) = self.deadline {
                if self.now().saturating_duration_since(start) >= dl {
                    let slot = match cand.relation {
                        SnapRelation::GridX => Some(&mut late_grid_x),
                        SnapRelation::GridY => Some(&mut late_grid_y),
                        _ => None,
                    };
                    match slot {
                        Some(used) if !*used => *used = true,
                        _ => {
                            budget_exhausted = true;
                            continue;
                        }
                    }
                }
            }

            let axis = layout_axis(cand);
            if axis.is_some() && accepted_candidates.iter().any(|a| layout_axis(a) == axis) {
                processed[i] = true;
                continue;
            }

            if let Some(tr) = trial(cand, &mut accepted_candidates) {
                accepted_candidates.push(cand.clone());
                result = tr;
            }
            processed[i] = true;
        }

        for cand in &accepted_candidates {
            result.accepted.push(cand.id);
            result.guides.extend(cand.guides.iter().copied());
        }
        if budget_exhausted {
            result.status = SnapResultStatus::BudgetExhausted;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    fn target(n: u8) -> SnapTargetId {
        let mut t = [0u8; 16];
        t[0] = n;
        t
    }

    fn sid(kind: SnapIdKind, n: u8) -> SnapStableId {
        SnapStableId {
            kind,
            target: target(n),
            feature_index: 0,
            solution_branch: 0,
        }
    }

    #[test]
    fn stable_identities_are_order_independent_and_collision_free() {
        let a = sid(SnapIdKind::ItemGeometry, 1);
        let b = sid(SnapIdKind::ItemGeometry, 2);
        assert_ne!(a, b);
        assert_eq!(
            make_intersection_snap_id(&a, &b, 0),
            make_intersection_snap_id(&b, &a, 0)
        );
        assert_ne!(
            make_point_snap_id(SnapIdKind::IntrinsicAnchor, [10, 20], 0),
            make_point_snap_id(SnapIdKind::IntrinsicAnchor, [20, 10], 0)
        );
        // Composite identity is order-independent and does not XOR-cancel duplicates.
        let c1 = make_composite_snap_id(SnapIdKind::IntrinsicAnchor, &[target(1), target(2)], 0);
        let c2 = make_composite_snap_id(SnapIdKind::IntrinsicAnchor, &[target(2), target(1)], 0);
        assert_eq!(c1, c2);
        let dup = make_composite_snap_id(SnapIdKind::IntrinsicAnchor, &[target(1), target(1)], 0);
        let empty = make_composite_snap_id(SnapIdKind::IntrinsicAnchor, &[], 0);
        assert_ne!(dup, empty);
    }

    #[test]
    fn authored_relation_wins_every_transient_tier() {
        let mut r = SnapResolver::default();
        let authored = sid(SnapIdKind::IntrinsicAnchor, 1);
        let grid = sid(SnapIdKind::GridX, 2);
        r.add_candidate(SnapCandidate::axis_x(
            grid,
            SnapPriorityTier::Grid,
            SnapCandidateSubtype::GridAxis,
            1000,
            0.0,
        ));
        r.add_candidate(SnapCandidate::point(
            authored,
            SnapPriorityTier::AuthoredIntrinsic,
            SnapCandidateSubtype::IntrinsicAnchor,
            [500, 500],
            0.8,
        ));
        let res = r.resolve(&SnapSourceContext {
            source_point: [510, 510],
            ..Default::default()
        });
        assert!(res.accepted(&authored));
        assert!(!res.accepted(&grid));
        assert_eq!(res.position, [500, 500]);
    }

    #[test]
    fn angle_rejects_incompatible_object_and_compatible_axes_compose() {
        let mut r = SnapResolver::default();
        let angle_id = sid(SnapIdKind::AngleBranch, 1);
        let bad_pt = sid(SnapIdKind::IntrinsicAnchor, 2);
        let x_id = sid(SnapIdKind::BoundsX, 3);
        r.add_candidate(SnapCandidate::line(
            angle_id,
            SnapPriorityTier::Angle,
            SnapCandidateSubtype::AngleBranch,
            [0, 0],
            [1.0, 0.0],
            0.1,
        ));
        r.add_candidate(SnapCandidate::point(
            bad_pt,
            SnapPriorityTier::Object,
            SnapCandidateSubtype::IntrinsicAnchor,
            [100, 500],
            0.05,
        ));
        r.add_candidate(SnapCandidate::axis_x(
            x_id,
            SnapPriorityTier::Object,
            SnapCandidateSubtype::BboxLayout,
            250,
            0.2,
        ));
        let res = r.resolve(&SnapSourceContext {
            source_point: [240, 10],
            ..Default::default()
        });
        assert!(res.accepted(&angle_id));
        assert!(!res.accepted(&bad_pt));
        assert!(res.accepted(&x_id));
        assert_eq!(res.position, [250, 0]);
        assert_eq!(res.remaining_dof, 0);
    }

    #[test]
    fn sticky_candidate_holds_within_hysteresis_and_releases_beyond() {
        let a = sid(SnapIdKind::BoundsX, 1);
        let b = sid(SnapIdKind::BoundsX, 2);
        let mut r = SnapResolver::default();
        r.set_sticky_candidates(vec![a]);
        r.set_ranking_hysteresis(0.2);

        // Within hysteresis (0.25 - 0.20 = 0.05 < 0.15): sticky `a` holds.
        r.add_candidate(SnapCandidate::axis_x(
            a,
            SnapPriorityTier::Object,
            SnapCandidateSubtype::BboxLayout,
            100,
            0.25,
        ));
        r.add_candidate(SnapCandidate::axis_x(
            b,
            SnapPriorityTier::Object,
            SnapCandidateSubtype::BboxLayout,
            200,
            0.15,
        ));
        let hold = r.resolve(&SnapSourceContext {
            source_point: [160, 0],
            ..Default::default()
        });
        assert!(hold.accepted(&a) && !hold.accepted(&b));

        // Beyond hysteresis (0.45 - 0.20 = 0.25 > 0.10): `b` takes over.
        r.clear();
        r.add_candidate(SnapCandidate::axis_x(
            a,
            SnapPriorityTier::Object,
            SnapCandidateSubtype::BboxLayout,
            100,
            0.45,
        ));
        r.add_candidate(SnapCandidate::axis_x(
            b,
            SnapPriorityTier::Object,
            SnapCandidateSubtype::BboxLayout,
            200,
            0.10,
        ));
        let release = r.resolve(&SnapSourceContext {
            source_point: [190, 0],
            ..Default::default()
        });
        assert!(release.accepted(&b) && !release.accepted(&a));
    }

    #[test]
    fn deadline_allows_late_grid_axes_and_reports_budget_exhausted() {
        let t0 = Instant::now();
        let tick = Rc::new(Cell::new(0u64));
        let tick_c = tick.clone();
        let mut r = SnapResolver::default();
        r.set_clock(Box::new(move || {
            let n = tick_c.get();
            tick_c.set(n + 1);
            t0 + Duration::from_millis(n * 10)
        }));
        r.set_deadline(Duration::from_millis(5));
        let opt = sid(SnapIdKind::BoundsX, 1);
        let gx = sid(SnapIdKind::GridX, 2);
        let gy = sid(SnapIdKind::GridY, 3);
        r.add_candidate(SnapCandidate::axis_x(
            opt,
            SnapPriorityTier::Object,
            SnapCandidateSubtype::BboxLayout,
            123,
            0.1,
        ));
        r.add_candidate(SnapCandidate::axis_x(
            gx,
            SnapPriorityTier::Grid,
            SnapCandidateSubtype::GridAxis,
            100,
            0.2,
        ));
        r.add_candidate(SnapCandidate::axis_y(
            gy,
            SnapPriorityTier::Grid,
            SnapCandidateSubtype::GridAxis,
            200,
            0.2,
        ));
        let res = r.resolve(&SnapSourceContext {
            source_point: [110, 210],
            ..Default::default()
        });
        assert_eq!(res.status, SnapResultStatus::BudgetExhausted);
        assert!(!res.accepted(&opt));
        assert!(res.accepted(&gx) && res.accepted(&gy));
        assert_eq!(res.position, [100, 200]);
    }
}
