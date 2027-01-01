//! Smart alignment guides (`common.Control.smartGuidesToggle`, `Shift+G`), ported from
//! KiCad 17.4 (`smart_guides.h`, `smart_guides.cpp`, `pcb_grid_helper.cpp`, `snap_settings.h`).
//!
//! Board and footprint editors only (never schematics). During a move, resting the cursor on a
//! stationary pad, via, footprint or shape for 120 ms acquires it as a reference (LRU capacity 3).
//! Guides then run through each reference and the midpoint of each pair, plus 45° lines and lines
//! along and across a pair (holding Alt puts those oblique guides first).

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::canvas::{self, Shape, XY};
use crate::editors::sexpr::Sexpr;

use super::KicadBloodPane;

pub(crate) const DEFAULT_CAPACITY: usize = 3;
pub(crate) const DEFAULT_DWELL: Duration = Duration::from_millis(120);
pub(crate) const TOLERANCE_MIN_PX: i32 = 2;
pub(crate) const TOLERANCE_MAX_PX: i32 = 40;
pub(crate) const DEFAULT_TOLERANCE_PX: i32 = 10;

// Affinity ranking from smart_guides.cpp (lower = higher priority).
const SMART_GUIDE_AFFINITY: i32 = -3;
const SMART_DIAGONAL_AFFINITY: i32 = -2;
const SMART_TWO_POINT_AFFINITY: i32 = -1;
const SMART_PREFERRED_DIAGONAL_AFFINITY: i32 = -5;
const SMART_PREFERRED_TWO_POINT_AFFINITY: i32 = -4;

// Pairs closer than 2° to a multiple of 45° add nothing beyond the single-point guides.
const TWO_POINT_MIN_ANGLE_DEGREES: f64 = 2.0;

// An oblique guide may pin a crossing only within 3x the snap radius along itself.
const OBLIQUE_REACH: f64 = 3.0;

/// Feature indices matching `PCB_GRID_HELPER::SmartGuideReferences` (`pcb_grid_helper.cpp:665`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub(crate) enum RefFeature {
    Position = 0,
    BoundsCenter = 1,
    BoundsLeft = 2,
    BoundsRight = 3,
    BoundsTop = 4,
    BoundsBottom = 5,
    SegmentStart = 6,
    SegmentEnd = 7,
    ArcCenter = 8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ReferenceId {
    pub(crate) target: u64,
    pub(crate) feature: RefFeature,
}

/// A point on a stationary object picked up as an alignment reference.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SmartGuideReference {
    pub(crate) id: ReferenceId,
    pub(crate) position: XY,
}

/// Whether acquired references also offer 45° and two-point oblique guides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SmartGuideDiagonals {
    Off,
    On,
    Preferred,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GuideKind {
    SmartGuideX,
    SmartGuideY,
    SmartMidpointX,
    SmartMidpointY,
    SmartGuideDiagonal,
    SmartGuideCollinear,
    SmartGuidePerpendicular,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GuideLine {
    pub(crate) start: XY,
    pub(crate) end: XY,
    pub(crate) is_span: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SmartGuideSettings {
    pub(crate) enabled: bool,
    pub(crate) diagonals: bool,
    pub(crate) tolerance_px: i32,
}

impl Default for SmartGuideSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            diagonals: true,
            tolerance_px: DEFAULT_TOLERANCE_PX,
        }
    }
}

impl SmartGuideSettings {
    pub(crate) fn clamped_tolerance_px(&self) -> i32 {
        self.tolerance_px.clamp(TOLERANCE_MIN_PX, TOLERANCE_MAX_PX)
    }
}

#[derive(Clone, Copy, Debug)]
enum CandidateGeom {
    AxisX(f64),
    AxisY(f64),
    Line {
        origin: XY,
        unit: XY,
        domain_start: f64,
        domain_end: f64,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct GuideCandidate {
    pub(crate) kind: GuideKind,
    geom: CandidateGeom,
    affinity: i32,
    residual: f64,
    pub(crate) guides: Vec<GuideLine>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SmartGuideSnap {
    pub(crate) position: XY,
    pub(crate) accepted: Vec<GuideKind>,
    pub(crate) guides: Vec<GuideLine>,
    pub(crate) references: Vec<XY>,
}

#[derive(Clone, Copy, Debug)]
struct Pending {
    id: ReferenceId,
    since: Instant,
}

/// Faithful port of `SNAP_SMART_GUIDES` (`smart_guides.h` / `smart_guides.cpp`).
#[derive(Clone, Debug)]
pub(crate) struct SmartGuides {
    capacity: usize,
    dwell: Duration,
    references: Vec<SmartGuideReference>,
    pending: Option<Pending>,
    pub(crate) allowed: bool,
    pub(crate) snap_enabled: bool,
    pub(crate) diagonals_forced: bool,
    pub(crate) hint_shown: bool,
}

impl Default for SmartGuides {
    fn default() -> Self {
        Self {
            capacity: DEFAULT_CAPACITY,
            dwell: DEFAULT_DWELL,
            references: Vec::new(),
            pending: None,
            allowed: false,
            snap_enabled: true,
            diagonals_forced: false,
            hint_shown: false,
        }
    }
}

impl SmartGuides {
    pub(crate) fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity;
        if self.references.len() > self.capacity {
            self.references.truncate(self.capacity);
        }
    }

    pub(crate) fn set_dwell(&mut self, dwell: Duration) {
        self.dwell = dwell;
    }

    pub(crate) fn set_allowed(&mut self, allow: bool) {
        self.allowed = allow;
        if !allow {
            self.clear();
        }
    }

    pub(crate) fn clear(&mut self) {
        self.references.clear();
        self.pending = None;
        self.hint_shown = false;
    }

    pub(crate) fn references(&self) -> &[SmartGuideReference] {
        &self.references
    }

    /// Acquire a reference immediately, making it the most recent one (LRU).
    pub(crate) fn acquire(&mut self, reference: SmartGuideReference) -> bool {
        if self.capacity == 0 {
            return false;
        }
        if let Some(idx) = self.references.iter().position(|r| r.id == reference.id) {
            let changed = idx != 0 || self.references[idx].position != reference.position;
            self.references.remove(idx);
            self.references.insert(0, reference);
            return changed;
        }
        self.references.insert(0, reference);
        if self.references.len() > self.capacity {
            self.references.truncate(self.capacity);
        }
        true
    }

    /// Report raw cursor position and nearby stationary reference points.
    /// Acquires the nearest point within `capture_radius_mm` once hovered for `dwell` (120 ms).
    pub(crate) fn brush(
        &mut self,
        cursor: XY,
        nearby: &[SmartGuideReference],
        capture_radius_mm: f64,
        now: Instant,
    ) -> bool {
        let limit_sq = capture_radius_mm * capture_radius_mm;
        let mut nearest: Option<(&SmartGuideReference, f64)> = None;
        for reference in nearby {
            let dx = reference.position[0] - cursor[0];
            let dy = reference.position[1] - cursor[1];
            let dist_sq = dx * dx + dy * dy;
            if dist_sq > limit_sq {
                continue;
            }
            let better = match nearest {
                None => true,
                Some((cur, cur_sq)) => {
                    dist_sq < cur_sq - 1e-12
                        || ((dist_sq - cur_sq).abs() <= 1e-12 && reference.id < cur.id)
                }
            };
            if better {
                nearest = Some((reference, dist_sq));
            }
        }
        let Some((nearest, _)) = nearest else {
            self.pending = None;
            return false;
        };

        let already_held = self.references.iter().any(|r| r.id == nearest.id);
        if !already_held && !self.dwell.is_zero() {
            match self.pending {
                Some(p) if p.id == nearest.id => {
                    if now.saturating_duration_since(p.since) < self.dwell {
                        return false;
                    }
                }
                _ => {
                    self.pending = Some(Pending {
                        id: nearest.id,
                        since: now,
                    });
                    return false;
                }
            }
        }
        self.pending = None;
        self.acquire(*nearest)
    }

    /// Midpoint matching KiCad's integer-nm truncation toward zero.
    pub(crate) fn midpoint(a: XY, b: XY) -> XY {
        let to_nm = |v: f64| (v * 1e6).round() as i64;
        let mx = (to_nm(a[0]) + to_nm(b[0])) / 2;
        let my = (to_nm(a[1]) + to_nm(b[1])) / 2;
        [mx as f64 / 1e6, my as f64 / 1e6]
    }

    /// Collect all smart guide candidates within `radius_mm` of `moving_points`.
    pub(crate) fn collect(
        &self,
        source_point: XY,
        moving_targets: &HashSet<u64>,
        moving_points: &[XY],
        radius_mm: f64,
        overshoot_mm: f64,
        midpoints: bool,
        diagonals: SmartGuideDiagonals,
    ) -> Vec<GuideCandidate> {
        let mut result = Vec::new();
        if self.references.is_empty() || radius_mm < 0.0 {
            return result;
        }

        let mut unique_points: Vec<XY> = Vec::new();
        let raw_pts: Vec<XY> = if moving_points.is_empty() {
            vec![source_point]
        } else {
            moving_points.to_vec()
        };
        for p in raw_pts {
            if !unique_points
                .iter()
                .any(|q| (q[0] - p[0]).abs() < 1e-6 && (q[1] - p[1]).abs() < 1e-6)
            {
                unique_points.push(p);
            }
        }

        struct Target {
            id: ReferenceId,
            position: XY,
            midpoint: bool,
            span: Option<GuideLine>,
        }

        let mut targets: Vec<Target> = Vec::new();
        for r in &self.references {
            if moving_targets.contains(&r.id.target) {
                continue;
            }
            targets.push(Target {
                id: r.id,
                position: r.position,
                midpoint: false,
                span: None,
            });
        }

        let direct_count = targets.len();
        if midpoints {
            for first in 0..direct_count {
                for second in (first + 1)..direct_count {
                    let a = targets[first].position;
                    let b = targets[second].position;
                    if (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6 {
                        continue;
                    }
                    targets.push(Target {
                        id: targets[first].id,
                        position: Self::midpoint(a, b),
                        midpoint: true,
                        span: Some(GuideLine {
                            start: a,
                            end: b,
                            is_span: true,
                        }),
                    });
                }
            }
        }

        let divisor = radius_mm.max(1e-6);

        // Horizontal and vertical guides through every reference and pair midpoint.
        for target in &targets {
            for &moving in &unique_points {
                for vertical in [true, false] {
                    let target_c = if vertical { target.position[0] } else { target.position[1] };
                    let moving_c = if vertical { moving[0] } else { moving[1] };
                    let source_c = if vertical { source_point[0] } else { source_point[1] };
                    let disp = target_c - moving_c;
                    if disp.abs() > radius_mm {
                        continue;
                    }
                    let resolved = source_c + disp;
                    let kind = match (target.midpoint, vertical) {
                        (false, true) => GuideKind::SmartGuideX,
                        (false, false) => GuideKind::SmartGuideY,
                        (true, true) => GuideKind::SmartMidpointX,
                        (true, false) => GuideKind::SmartMidpointY,
                    };
                    let ref_along = if vertical { target.position[1] } else { target.position[0] };
                    let mov_along = if vertical { moving[1] } else { moving[0] };
                    let low = ref_along.min(mov_along) - overshoot_mm;
                    let high = ref_along.max(mov_along) + overshoot_mm;
                    let main_line = if vertical {
                        GuideLine {
                            start: [target_c, low],
                            end: [target_c, high],
                            is_span: false,
                        }
                    } else {
                        GuideLine {
                            start: [low, target_c],
                            end: [high, target_c],
                            is_span: false,
                        }
                    };
                    let mut guides = vec![main_line];
                    if let Some(span) = target.span {
                        guides.push(span);
                    }
                    result.push(GuideCandidate {
                        kind,
                        geom: if vertical {
                            CandidateGeom::AxisX(resolved)
                        } else {
                            CandidateGeom::AxisY(resolved)
                        },
                        affinity: SMART_GUIDE_AFFINITY,
                        residual: disp.abs() / divisor,
                        guides,
                    });
                }
            }
        }

        if diagonals == SmartGuideDiagonals::Off {
            return result;
        }

        let preferred = diagonals == SmartGuideDiagonals::Preferred;
        let diagonal_affinity = if preferred {
            SMART_PREFERRED_DIAGONAL_AFFINITY
        } else {
            SMART_DIAGONAL_AFFINITY
        };
        let two_point_affinity = if preferred {
            SMART_PREFERRED_TWO_POINT_AFFINITY
        } else {
            SMART_TWO_POINT_AFFINITY
        };

        let mut offer_line =
            |kind: GuideKind, through: XY, dir: XY, affinity: i32, span: Option<GuideLine>| {
                let len = dir[0].hypot(dir[1]);
                if len <= 1e-9 {
                    return;
                }
                let unit = [dir[0] / len, dir[1] / len];
                for &moving in &unique_points {
                    let ox = moving[0] - through[0];
                    let oy = moving[1] - through[1];
                    let dist = (ox * unit[1] - oy * unit[0]).abs();
                    if dist > radius_mm {
                        continue;
                    }
                    let origin = [
                        through[0] + source_point[0] - moving[0],
                        through[1] + source_point[1] - moving[1],
                    ];
                    let along = ox * unit[0] + oy * unit[1];
                    let reach = OBLIQUE_REACH * divisor;
                    let low = along.min(0.0) - overshoot_mm;
                    let high = along.max(0.0) + overshoot_mm;
                    let point_at =
                        |t: f64| [through[0] + unit[0] * t, through[1] + unit[1] * t];
                    let mut guides = vec![GuideLine {
                        start: point_at(low),
                        end: point_at(high),
                        is_span: false,
                    }];
                    if let Some(sp) = span {
                        guides.push(sp);
                    }
                    result.push(GuideCandidate {
                        kind,
                        geom: CandidateGeom::Line {
                            origin,
                            unit,
                            domain_start: along - reach,
                            domain_end: along + reach,
                        },
                        affinity,
                        residual: dist / divisor,
                        guides,
                    });
                }
            };

        // 45° lines through each reference.
        for target in &targets[..direct_count] {
            offer_line(
                GuideKind::SmartGuideDiagonal,
                target.position,
                [1.0, 1.0],
                diagonal_affinity,
                None,
            );
            offer_line(
                GuideKind::SmartGuideDiagonal,
                target.position,
                [1.0, -1.0],
                diagonal_affinity,
                None,
            );
        }

        // Collinear and perpendicular lines for each pair not near a 45° multiple.
        for first in 0..direct_count {
            for second in (first + 1)..direct_count {
                let swap = targets[second].id < targets[first].id;
                let a = if swap { &targets[second] } else { &targets[first] };
                let b = if swap { &targets[first] } else { &targets[second] };
                let joining = [b.position[0] - a.position[0], b.position[1] - a.position[1]];
                if joining[0].abs() < 1e-9 && joining[1].abs() < 1e-9 {
                    continue;
                }
                let deg = joining[1].atan2(joining[0]).to_degrees();
                let rem = deg - (deg / 45.0).round() * 45.0;
                if rem.abs() < TWO_POINT_MIN_ANGLE_DEGREES {
                    continue;
                }
                let across = [-joining[1], joining[0]];
                let span = GuideLine {
                    start: a.position,
                    end: b.position,
                    is_span: true,
                };
                offer_line(
                    GuideKind::SmartGuideCollinear,
                    a.position,
                    joining,
                    two_point_affinity,
                    None,
                );
                offer_line(
                    GuideKind::SmartGuidePerpendicular,
                    a.position,
                    across,
                    two_point_affinity,
                    Some(span),
                );
                offer_line(
                    GuideKind::SmartGuidePerpendicular,
                    b.position,
                    across,
                    two_point_affinity,
                    Some(span),
                );
            }
        }

        result
    }

    /// Resolve candidates into a snapped position + active guides, matching KiCad's snap resolver:
    /// lowest affinity first, then lowest residual; combines a second orthogonal/crossing guide
    /// when within reach so two guides can pin both axes simultaneously.
    pub(crate) fn resolve(
        &mut self,
        settings: &SmartGuideSettings,
        raw_cursor: XY,
        nearby: &[SmartGuideReference],
        moving_targets: &HashSet<u64>,
        moving_points: &[XY],
        px_per_mm: f64,
        now: Instant,
    ) -> Option<SmartGuideSnap> {
        if !self.allowed || !settings.enabled {
            return None;
        }
        if !self.snap_enabled {
            // Holding Shift suspends snapping and hides guides, while keeping acquired references.
            return None;
        }
        let px_per_mm = px_per_mm.max(1e-3);
        let tol_mm = f64::from(settings.clamped_tolerance_px()) / px_per_mm;
        let overshoot_mm = 24.0 / px_per_mm;

        self.brush(raw_cursor, nearby, tol_mm, now);

        let refs: Vec<XY> = self.references.iter().map(|r| r.position).collect();
        if refs.is_empty() {
            return None;
        }

        let diagonals = if self.diagonals_forced {
            SmartGuideDiagonals::Preferred
        } else if settings.diagonals {
            SmartGuideDiagonals::On
        } else {
            SmartGuideDiagonals::Off
        };

        let mut cands = self.collect(
            raw_cursor,
            moving_targets,
            moving_points,
            tol_mm,
            overshoot_mm,
            true,
            diagonals,
        );
        if cands.is_empty() {
            return Some(SmartGuideSnap {
                position: raw_cursor,
                accepted: Vec::new(),
                guides: Vec::new(),
                references: refs,
            });
        }

        cands.sort_by(|a, b| {
            a.affinity
                .cmp(&b.affinity)
                .then_with(|| a.residual.total_cmp(&b.residual))
        });

        let primary = &cands[0];
        let mut pos = project_onto(raw_cursor, &primary.geom);
        let mut accepted = vec![primary.kind];
        let mut guides = primary.guides.clone();

        // Try to intersect with the best compatible second guide.
        for second in &cands[1..] {
            if let Some(cross) = intersect_geoms(&primary.geom, &second.geom) {
                let dx = cross[0] - raw_cursor[0];
                let dy = cross[1] - raw_cursor[1];
                if dx.hypot(dy) <= OBLIQUE_REACH * tol_mm + 1e-6 {
                    pos = cross;
                    accepted.push(second.kind);
                    guides.extend(second.guides.iter().copied());
                    break;
                }
            }
        }

        Some(SmartGuideSnap {
            position: pos,
            accepted,
            guides,
            references: refs,
        })
    }
}

fn project_onto(p: XY, geom: &CandidateGeom) -> XY {
    match *geom {
        CandidateGeom::AxisX(x) => [x, p[1]],
        CandidateGeom::AxisY(y) => [p[0], y],
        CandidateGeom::Line { origin, unit, .. } => {
            let t = (p[0] - origin[0]) * unit[0] + (p[1] - origin[1]) * unit[1];
            [origin[0] + unit[0] * t, origin[1] + unit[1] * t]
        }
    }
}

fn intersect_geoms(a: &CandidateGeom, b: &CandidateGeom) -> Option<XY> {
    match (*a, *b) {
        (CandidateGeom::AxisX(x), CandidateGeom::AxisY(y))
        | (CandidateGeom::AxisY(y), CandidateGeom::AxisX(x)) => Some([x, y]),
        (
            CandidateGeom::AxisX(x),
            CandidateGeom::Line {
                origin,
                unit,
                domain_start,
                domain_end,
            },
        )
        | (
            CandidateGeom::Line {
                origin,
                unit,
                domain_start,
                domain_end,
            },
            CandidateGeom::AxisX(x),
        ) => {
            if unit[0].abs() < 1e-6 {
                return None;
            }
            let t = (x - origin[0]) / unit[0];
            if t < domain_start || t > domain_end {
                return None;
            }
            Some([x, origin[1] + unit[1] * t])
        }
        (
            CandidateGeom::AxisY(y),
            CandidateGeom::Line {
                origin,
                unit,
                domain_start,
                domain_end,
            },
        )
        | (
            CandidateGeom::Line {
                origin,
                unit,
                domain_start,
                domain_end,
            },
            CandidateGeom::AxisY(y),
        ) => {
            if unit[1].abs() < 1e-6 {
                return None;
            }
            let t = (y - origin[1]) / unit[1];
            if t < domain_start || t > domain_end {
                return None;
            }
            Some([origin[0] + unit[0] * t, y])
        }
        (
            CandidateGeom::Line {
                origin: o1,
                unit: u1,
                domain_start: s1,
                domain_end: e1,
            },
            CandidateGeom::Line {
                origin: o2,
                unit: u2,
                domain_start: s2,
                domain_end: e2,
            },
        ) => {
            let det = u1[0] * u2[1] - u1[1] * u2[0];
            if det.abs() < 1e-4 {
                return None;
            }
            let dx = o2[0] - o1[0];
            let dy = o2[1] - o1[1];
            let t1 = (dx * u2[1] - dy * u2[0]) / det;
            let t2 = (dx * u1[1] - dy * u1[0]) / det;
            if t1 < s1 || t1 > e1 || t2 < s2 || t2 > e2 {
                return None;
            }
            Some([o1[0] + u1[0] * t1, o1[1] + u1[1] * t1])
        }
        _ => None,
    }
}

fn hash_uuid(u: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in u.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Extract acquirable reference points from a parsed board S-expression, matching
/// `PCB_GRID_HELPER::SmartGuideReferences` (`pcb_grid_helper.cpp:660-740`).
pub(crate) fn extract_board_references(
    board: &Sexpr,
    skip_uuids: &HashSet<String>,
    inside_footprint: bool,
) -> Vec<SmartGuideReference> {
    let mut out = Vec::new();
    let push_unique = |refs: &mut Vec<SmartGuideReference>,
                       start_len: usize,
                       target: u64,
                       feature: RefFeature,
                       pos: XY| {
        if refs[start_len..]
            .iter()
            .any(|r| (r.position[0] - pos[0]).abs() < 1e-6 && (r.position[1] - pos[1]).abs() < 1e-6)
        {
            return;
        }
        refs.push(SmartGuideReference {
            id: ReferenceId { target, feature },
            position: pos,
        });
    };
    let push_bounds = |refs: &mut Vec<SmartGuideReference>,
                       start_len: usize,
                       target: u64,
                       [x0, y0, x1, y1]: [f64; 4]| {
        if (x1 - x0).abs() <= 1e-6 && (y1 - y0).abs() <= 1e-6 {
            return;
        }
        let cx = 0.5 * (x0 + x1);
        let cy = 0.5 * (y0 + y1);
        push_unique(refs, start_len, target, RefFeature::BoundsCenter, [cx, cy]);
        push_unique(refs, start_len, target, RefFeature::BoundsLeft, [x0, cy]);
        push_unique(refs, start_len, target, RefFeature::BoundsRight, [x1, cy]);
        push_unique(refs, start_len, target, RefFeature::BoundsTop, [cx, y0]);
        push_unique(refs, start_len, target, RefFeature::BoundsBottom, [cx, y1]);
    };

    for child in board.items().iter().skip(1) {
        let uuid = child
            .get("uuid")
            .or_else(|| child.get("tstamp"))
            .map(|u| u.arg(0))
            .unwrap_or_default();
        if !uuid.is_empty() && skip_uuids.contains(&uuid) {
            continue;
        }
        let target = hash_uuid(&uuid);
        let start_len = out.len();
        match child.key() {
            "via" => {
                if let Some(at) = child.xy("at") {
                    push_unique(&mut out, start_len, target, RefFeature::Position, at);
                }
            }
            "footprint" => {
                let fp_at = child.xy("at").unwrap_or([0.0, 0.0]);
                let fp_rot = child
                    .get("at")
                    .and_then(|a| a.num(2))
                    .unwrap_or(0.0)
                    .to_radians();
                let (s, c) = fp_rot.sin_cos();
                if !inside_footprint {
                    push_unique(&mut out, start_len, target, RefFeature::Position, fp_at);
                }
                for pad in child.all("pad") {
                    let pad_uuid = pad
                        .get("uuid")
                        .map(|u| u.arg(0))
                        .unwrap_or_else(|| format!("{uuid}:pad:{}", pad.arg(0)));
                    if skip_uuids.contains(&pad_uuid) {
                        continue;
                    }
                    if let Some(pat) = pad.xy("at") {
                        let world = [
                            fp_at[0] + pat[0] * c + pat[1] * s,
                            fp_at[1] - pat[0] * s + pat[1] * c,
                        ];
                        let pad_start = out.len();
                        push_unique(
                            &mut out,
                            pad_start,
                            hash_uuid(&pad_uuid),
                            RefFeature::Position,
                            world,
                        );
                    }
                }
            }
            "gr_line" => {
                if let (Some(a), Some(b)) = (child.xy("start"), child.xy("end")) {
                    push_unique(&mut out, start_len, target, RefFeature::SegmentStart, a);
                    push_unique(&mut out, start_len, target, RefFeature::SegmentEnd, b);
                    push_unique(
                        &mut out,
                        start_len,
                        target,
                        RefFeature::BoundsCenter,
                        [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])],
                    );
                }
            }
            "gr_circle" => {
                if let (Some(center), Some(end)) = (child.xy("center"), child.xy("end")) {
                    let r = (end[0] - center[0]).hypot(end[1] - center[1]);
                    push_unique(&mut out, start_len, target, RefFeature::Position, center);
                    push_bounds(
                        &mut out,
                        start_len,
                        target,
                        [center[0] - r, center[1] - r, center[0] + r, center[1] + r],
                    );
                }
            }
            "gr_arc" => {
                if let (Some(a), Some(m), Some(b)) =
                    (child.xy("start"), child.xy("mid"), child.xy("end"))
                {
                    if let Some(center) = arc_center(a, m, b) {
                        push_unique(&mut out, start_len, target, RefFeature::ArcCenter, center);
                    }
                    push_unique(&mut out, start_len, target, RefFeature::SegmentStart, a);
                    push_unique(&mut out, start_len, target, RefFeature::SegmentEnd, b);
                }
            }
            "gr_rect" => {
                if let (Some(a), Some(b)) = (child.xy("start"), child.xy("end")) {
                    push_bounds(
                        &mut out,
                        start_len,
                        target,
                        [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])],
                    );
                }
            }
            "gr_poly" => {
                if let Some(pts) = child.get("pts") {
                    let mut xs = Vec::new();
                    let mut ys = Vec::new();
                    for p in pts.all("xy") {
                        if let (Some(x), Some(y)) = (p.num(0), p.num(1)) {
                            xs.push(x);
                            ys.push(y);
                        }
                    }
                    if let (Some(&x0), Some(&x1), Some(&y0), Some(&y1)) = (
                        xs.iter().min_by(|a, b| a.total_cmp(b)),
                        xs.iter().max_by(|a, b| a.total_cmp(b)),
                        ys.iter().min_by(|a, b| a.total_cmp(b)),
                        ys.iter().max_by(|a, b| a.total_cmp(b)),
                    ) {
                        push_bounds(&mut out, start_len, target, [x0, y0, x1, y1]);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn arc_center(a: XY, m: XY, b: XY) -> Option<XY> {
    let d = 2.0 * (a[0] * (m[1] - b[1]) + m[0] * (b[1] - a[1]) + b[0] * (a[1] - m[1]));
    if d.abs() < 1e-9 {
        return None;
    }
    let a2 = a[0] * a[0] + a[1] * a[1];
    let m2 = m[0] * m[0] + m[1] * m[1];
    let b2 = b[0] * b[0] + b[1] * b[1];
    let ux = (a2 * (m[1] - b[1]) + m2 * (b[1] - a[1]) + b2 * (a[1] - m[1])) / d;
    let uy = (a2 * (b[0] - m[0]) + m2 * (a[0] - b[0]) + b2 * (m[0] - a[0])) / d;
    Some([ux, uy])
}

/// Convert acquired references and active smart guide lines into canvas overlay items.
pub(crate) fn build_smart_guide_overlay(
    references: &[XY],
    guides: &[GuideLine],
) -> Vec<canvas::Item> {
    let mut out = Vec::new();
    let ref_color = 0x00d4ffe0;
    let guide_color = 0xe040fbd8;
    let span_color = 0xffc107b8;

    for &r in references {
        out.push(canvas::Item {
            id: 0,
            layer: 0,
            color: ref_color,
            shape: Shape::Circle(r, 0.35, 0.08),
        });
    }
    for g in guides {
        out.push(canvas::Item {
            id: 0,
            layer: 0,
            color: if g.is_span { span_color } else { guide_color },
            shape: Shape::Line(g.start, g.end, if g.is_span { 0.04 } else { 0.06 }),
        });
    }
    out
}

fn smart_guides_prefs_path() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .map(|base| base.join("kicad").join("10.99").join("backplane_smart_guides.json"))
}

pub(crate) fn load_smart_guide_settings() -> SmartGuideSettings {
    let Some(path) = smart_guides_prefs_path() else {
        return SmartGuideSettings::default();
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return SmartGuideSettings::default();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return SmartGuideSettings::default();
    };
    let def = SmartGuideSettings::default();
    SmartGuideSettings {
        enabled: v
            .get("smart_guides")
            .and_then(|b| b.as_bool())
            .unwrap_or(def.enabled),
        diagonals: v
            .get("smart_guide_diagonals")
            .and_then(|b| b.as_bool())
            .unwrap_or(def.diagonals),
        tolerance_px: v
            .get("smart_guide_tolerance")
            .and_then(|n| n.as_i64())
            .map(|n| (n as i32).clamp(TOLERANCE_MIN_PX, TOLERANCE_MAX_PX))
            .unwrap_or(def.tolerance_px),
    }
}

pub(crate) fn save_smart_guide_settings(settings: &SmartGuideSettings) {
    let Some(path) = smart_guides_prefs_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let val = serde_json::json!({
        "smart_guides": settings.enabled,
        "smart_guide_diagonals": settings.diagonals,
        "smart_guide_tolerance": settings.clamped_tolerance_px(),
    });
    let _ = std::fs::write(&path, val.to_string());
}

impl KicadBloodPane {
    /// Toggle `common.Control.smartGuidesToggle` (`Shift+G`) in the board editor only.
    pub(super) fn toggle_smart_guides(&mut self) {
        if self.mode() != super::EditorMode::Pcb {
            return;
        }
        self.smart_guide_settings.enabled = !self.smart_guide_settings.enabled;
        save_smart_guide_settings(&self.smart_guide_settings);
        if !self.smart_guide_settings.enabled {
            self.smart_guides_state.clear();
            self.active_smart_guides.clear();
            self.active_smart_guide_refs.clear();
        }
        self.message = Some(
            if self.smart_guide_settings.enabled {
                "Smart guides enabled"
            } else {
                "Smart guides disabled"
            }
            .into(),
        );
    }

    /// Update KiCad-style brushed-reference smart guides during a board move.
    /// Never runs in the schematic editor.
    pub(super) fn apply_smart_guides(
        &mut self,
        raw: XY,
        at: &mut XY,
        shift_held: bool,
        alt_held: bool,
    ) {
        let _span = crate::profiler::scope("edit", "smart_guides");
        self.active_smart_guides.clear();
        self.active_smart_guide_refs.clear();
        if !self.smart_guide_settings.enabled || self.mode() != super::EditorMode::Pcb {
            self.smart_guides_state.set_allowed(false);
            return;
        }
        const MAX_SMART_GUIDE_SELECTION: usize = 256;
        let moving = self.sheets.get(&super::EditorMode::Pcb).is_some_and(|s| {
            (s.tools.carried().is_some() || s.tools.drags())
                && !s.tools.selection.is_empty()
                && s.tools.selection.len() <= MAX_SMART_GUIDE_SELECTION
        });
        if !moving {
            self.smart_guides_state.set_allowed(false);
            return;
        }
        self.smart_guides_state.set_allowed(true);
        self.smart_guides_state.snap_enabled = !shift_held;
        self.smart_guides_state.diagonals_forced = alt_held;

        let Some(sheet) = self.sheets.get_mut(&super::EditorMode::Pcb) else {
            return;
        };
        let sel: Vec<u64> = sheet.tools.selection.iter().copied().collect();
        let Some(base_box) = sheet.scene.bounds_of(&sel) else {
            return;
        };
        let px_per_mm = sheet.view.px_per_mm();
        let from = sheet.tools.began();
        let delta = [raw[0] - from[0], raw[1] - from[1]];
        let cx = 0.5 * (base_box[0] + base_box[2]) + delta[0];
        let cy = 0.5 * (base_box[1] + base_box[3]) + delta[1];
        let moving_points = [raw, [cx, cy]];
        let moving_targets: HashSet<u64> = sel.iter().copied().collect();

        let path = sheet.doc.path().to_owned();
        let rev = sheet.doc.revision();
        let radius_mm = (f64::from(self.smart_guide_settings.clamped_tolerance_px())
            / px_per_mm.max(1e-6))
            .max(1.0);
        let nearby = SCENE_SMART_GUIDE_CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            if cache.as_ref().is_none_or(|c| c.path != path || c.rev != rev) {
                *cache = Some(SceneSmartGuideIndex::build(&path, rev, &sheet.scene));
            }
            cache.as_ref().unwrap().query(raw, radius_mm, &moving_targets)
        });

        if let Some(snap) = self.smart_guides_state.resolve(
            &self.smart_guide_settings,
            raw,
            &nearby,
            &moving_targets,
            &moving_points,
            px_per_mm,
            Instant::now(),
        ) {
            if !self.smart_guides_state.hint_shown && !self.smart_guides_state.references().is_empty()
            {
                self.smart_guides_state.hint_shown = true;
                self.message = Some("Shift: move freely  |  Alt: diagonal guides".into());
            }
            if !snap.accepted.is_empty() {
                *at = snap.position;
            }
            self.active_smart_guides = snap.guides;
            self.active_smart_guide_refs = snap.references;
        }
    }
}

/// Per-revision spatial hash index of stationary smart-guide references built directly from
/// `canvas::Scene` (zero `doc.text()`, zero `sexpr::parse()`, O(1) cursor neighborhood lookup).
struct SceneSmartGuideIndex {
    path: PathBuf,
    rev: u64,
    cell_mm: f64,
    cells: std::collections::HashMap<(i32, i32), Vec<(u64, SmartGuideReference)>>,
}

thread_local! {
    static SCENE_SMART_GUIDE_CACHE: std::cell::RefCell<Option<SceneSmartGuideIndex>> =
        const { std::cell::RefCell::new(None) };
}

impl SceneSmartGuideIndex {
    fn build(path: &std::path::Path, rev: u64, scene: &canvas::Scene) -> Self {
        let cell_mm = 4.0;
        let mut cells: std::collections::HashMap<(i32, i32), Vec<(u64, SmartGuideReference)>> =
            std::collections::HashMap::new();
        let mut fp_bounds: std::collections::HashMap<u64, [f64; 4]> =
            std::collections::HashMap::new();
        let mut seen_vias: HashSet<(u64, i64, i64)> = HashSet::new();
        let mut push = |item_id: u64, feature: RefFeature, pos: XY| {
            let cx = (pos[0] / cell_mm).floor() as i32;
            let cy = (pos[1] / cell_mm).floor() as i32;
            cells.entry((cx, cy)).or_default().push((
                item_id,
                SmartGuideReference {
                    id: ReferenceId { target: item_id, feature },
                    position: pos,
                },
            ));
        };
        let classes = &scene.classes;
        for (i, item) in scene.items().iter().enumerate() {
            if item.id == 0 || item.layer < 0 {
                continue;
            }
            let cls = classes.get(i).copied().unwrap_or(0);
            if cls & canvas::class::ZONES != 0 || cls & canvas::class::TRACKS != 0 {
                continue;
            }
            if cls & canvas::class::VIAS != 0 {
                if let Shape::Circle(at, _, _) = item.shape {
                    let k = (item.id, (at[0] * 1e4).round() as i64, (at[1] * 1e4).round() as i64);
                    if seen_vias.insert(k) {
                        push(item.id, RefFeature::Position, at);
                    }
                }
                continue;
            }
            if cls & canvas::class::PADS != 0 {
                let pos = match item.shape {
                    Shape::Circle(c, _, _) | Shape::Rect(c, _, _, _) => Some(c),
                    _ => None,
                };
                if let Some(pos) = pos {
                    push(item.id, RefFeature::Position, pos);
                }
            }
            if cls & (canvas::class::FRONT | canvas::class::BACK) != 0 {
                let b = scene.boxes().get(i).copied().unwrap_or_else(|| item.bounds());
                fp_bounds
                    .entry(item.id)
                    .and_modify(|a| {
                        a[0] = a[0].min(b[0]);
                        a[1] = a[1].min(b[1]);
                        a[2] = a[2].max(b[2]);
                        a[3] = a[3].max(b[3]);
                    })
                    .or_insert(b);
                continue;
            }
            if cls == 0 {
                match item.shape {
                    Shape::Line(a, b, _) => {
                        push(item.id, RefFeature::SegmentStart, a);
                        push(item.id, RefFeature::SegmentEnd, b);
                        push(item.id, RefFeature::BoundsCenter, [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])]);
                    }
                    Shape::Circle(c, _, _) => push(item.id, RefFeature::Position, c),
                    Shape::Arc(c, _, _, _, _) => push(item.id, RefFeature::ArcCenter, c),
                    Shape::Rect(c, _, _, _) => push(item.id, RefFeature::BoundsCenter, c),
                    _ => {}
                }
            }
        }
        for (id, [x0, y0, x1, y1]) in fp_bounds {
            push(id, RefFeature::BoundsCenter, [0.5 * (x0 + x1), 0.5 * (y0 + y1)]);
        }
        Self { path: path.to_path_buf(), rev, cell_mm, cells }
    }

    fn query(&self, raw: XY, radius_mm: f64, skip_ids: &HashSet<u64>) -> Vec<SmartGuideReference> {
        let span = ((radius_mm / self.cell_mm).ceil() as i32).clamp(1, 3);
        let cx = (raw[0] / self.cell_mm).floor() as i32;
        let cy = (raw[1] / self.cell_mm).floor() as i32;
        let mut out = Vec::new();
        for dx in -span..=span {
            for dy in -span..=span {
                if let Some(bucket) = self.cells.get(&(cx + dx, cy + dy)) {
                    for &(id, r) in bucket {
                        if !skip_ids.contains(&id) {
                            out.push(r);
                        }
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fixture mirroring `SMART_GUIDE_FIXTURE` in KiCad's `test_pcb_snap_pipeline.cpp`.
    struct Fixture {
        sg: SmartGuides,
        settings: SmartGuideSettings,
        first: XY,
        second: XY,
        nearby: Vec<SmartGuideReference>,
        moving_target: u64,
        px_per_mm: f64,
        nudge: f64,
        now: Instant,
    }

    impl Fixture {
        fn new() -> Self {
            let mut sg = SmartGuides::default();
            sg.set_dwell(Duration::ZERO);
            let first = [10.0, 10.0];
            let second = [20.0, 13.0];
            let nearby = vec![
                SmartGuideReference {
                    id: ReferenceId {
                        target: 1,
                        feature: RefFeature::Position,
                    },
                    position: first,
                },
                SmartGuideReference {
                    id: ReferenceId {
                        target: 2,
                        feature: RefFeature::Position,
                    },
                    position: second,
                },
            ];
            Self {
                sg,
                settings: SmartGuideSettings::default(),
                first,
                second,
                nearby,
                moving_target: 99,
                px_per_mm: 50.0, // 10 px = 0.2 mm
                nudge: 0.08,     // 4 px (< 10 px default tolerance)
                now: Instant::now(),
            }
        }

        fn drag_to(&mut self, cursor: XY) -> Option<SmartGuideSnap> {
            let mut moving_targets = HashSet::new();
            moving_targets.insert(self.moving_target);
            // Moving segment starts at cursor and has centre 0.5mm to the right (matching KiCad fixture).
            let moving_points = [cursor, [cursor[0] + 0.5, cursor[1]]];
            self.sg.resolve(
                &self.settings,
                cursor,
                &self.nearby,
                &moving_targets,
                &moving_points,
                self.px_per_mm,
                self.now,
            )
        }

        fn brush_both_pads(&mut self) {
            let _ = self.drag_to(self.first);
            let _ = self.drag_to(self.second);
        }
    }

    #[test]
    fn smart_guides_need_the_caller_to_ask_for_them() {
        let mut f = Fixture::new();
        assert!(f.settings.enabled);
        f.brush_both_pads();
        let res = f.drag_to([f.first[0] + f.nudge, 30.0]);
        assert!(f.sg.references().is_empty());
        assert!(res.is_none());
    }

    #[test]
    fn smart_guides_honour_the_preference() {
        let mut f = Fixture::new();
        f.sg.set_allowed(true);
        f.settings.enabled = false;
        f.brush_both_pads();
        let res = f.drag_to([f.first[0] + f.nudge, 30.0]);
        assert!(f.sg.references().is_empty());
        assert!(res.is_none());
    }

    #[test]
    fn brushed_pads_offer_guides_far_from_themselves() {
        let mut f = Fixture::new();
        f.sg.set_allowed(true);
        f.brush_both_pads();

        assert_eq!(f.sg.references().len(), 2);
        assert_eq!(f.sg.references()[0].position, f.second);
        assert_eq!(f.sg.references()[1].position, f.first);

        // Vertical far below first pad
        let vertical = f.drag_to([f.first[0] + f.nudge, 30.0]).unwrap();
        assert!(vertical.accepted.contains(&GuideKind::SmartGuideX));
        assert!((vertical.position[0] - f.first[0]).abs() < 1e-6);

        // Horizontal far to the right
        let horizontal = f.drag_to([40.0, f.first[1] - f.nudge]).unwrap();
        assert!(horizontal.accepted.contains(&GuideKind::SmartGuideY));
        assert!((horizontal.position[1] - f.first[1]).abs() < 1e-6);

        // Crossing of pad1's vertical and pad2's horizontal
        let crossing = f.drag_to([f.first[0] - f.nudge, f.second[1] + f.nudge]).unwrap();
        assert!(crossing.accepted.contains(&GuideKind::SmartGuideX));
        assert!(crossing.accepted.contains(&GuideKind::SmartGuideY));
        assert!((crossing.position[0] - f.first[0]).abs() < 1e-6);
        assert!((crossing.position[1] - f.second[1]).abs() < 1e-6);
    }

    #[test]
    fn brushed_pads_offer_their_midpoint() {
        let mut f = Fixture::new();
        f.sg.set_allowed(true);
        f.brush_both_pads();

        let mid = SmartGuides::midpoint(f.first, f.second);
        let vertical = f.drag_to([mid[0] + f.nudge, 30.0]).unwrap();
        assert!(vertical.accepted.contains(&GuideKind::SmartMidpointX));
        assert!((vertical.position[0] - mid[0]).abs() < 1e-6);

        let both = f.drag_to([mid[0] - f.nudge, mid[1] + f.nudge]).unwrap();
        assert!(both.accepted.contains(&GuideKind::SmartMidpointX));
        assert!(both.accepted.contains(&GuideKind::SmartMidpointY));
        assert!((both.position[0] - mid[0]).abs() < 1e-6);
        assert!((both.position[1] - mid[1]).abs() < 1e-6);
    }

    #[test]
    fn smart_guide_overlay_shows_references_and_the_active_guide() {
        let mut f = Fixture::new();
        f.sg.set_allowed(true);
        f.brush_both_pads();

        // Away from every guide: references marked, 0 guide lines
        let away = f.drag_to([20.0 + f.nudge * 20.0, 33.0]).unwrap();
        assert_eq!(away.references.len(), 2);
        assert!(away.guides.is_empty());

        // On vertical guide along x = first.x
        let on = f.drag_to([f.first[0] + f.nudge, 30.0]).unwrap();
        assert_eq!(on.guides.len(), 1);
        let g = on.guides[0];
        assert!(!g.is_span);
        assert!((g.start[0] - f.first[0]).abs() < 1e-6);
        assert!((g.end[0] - f.first[0]).abs() < 1e-6);
        assert!(g.start[1].min(g.end[1]) <= f.first[1]);
        assert!(g.start[1].max(g.end[1]) >= 30.0);

        // On midpoint guide: span between the two pads is drawn too
        let mid = SmartGuides::midpoint(f.first, f.second);
        let on_mid = f.drag_to([mid[0] + f.nudge, 30.0]).unwrap();
        assert!(on_mid.guides.iter().any(|l| l.is_span));

        assert!(!build_smart_guide_overlay(&on_mid.references, &on_mid.guides).is_empty());
    }

    #[test]
    fn suspending_snap_hides_guides_but_keeps_references() {
        let mut f = Fixture::new();
        f.sg.set_allowed(true);
        f.brush_both_pads();

        // Holding Shift
        f.sg.snap_enabled = false;
        assert!(f.drag_to([f.first[0] + f.nudge, 30.0]).is_none());
        assert_eq!(f.sg.references().len(), 2);

        // Releasing Shift
        f.sg.snap_enabled = true;
        let resumed = f.drag_to([f.first[0] + f.nudge, 30.0]).unwrap();
        assert!(resumed.accepted.contains(&GuideKind::SmartGuideX));
        assert!((resumed.position[0] - f.first[0]).abs() < 1e-6);
    }

    #[test]
    fn diagonal_smart_guides_follow_the_preference_and_alt() {
        let mut f = Fixture::new();
        f.sg.set_allowed(true);
        assert!(f.settings.diagonals);
        f.brush_both_pads();

        let cursor = [20.0 + f.nudge, 20.0];
        let on = f.drag_to(cursor).unwrap();
        assert!(on.accepted.contains(&GuideKind::SmartGuideDiagonal));
        assert!(((on.position[0] - f.first[0]) - (on.position[1] - f.first[1])).abs() < 1e-5);

        f.settings.diagonals = false;
        let off = f.drag_to(cursor).unwrap();
        assert!(!off.accepted.contains(&GuideKind::SmartGuideDiagonal));

        // Alt forces oblique guides on even when preference is off
        f.sg.diagonals_forced = true;
        let forced = f.drag_to(cursor).unwrap();
        assert!(forced.accepted.contains(&GuideKind::SmartGuideDiagonal));

        // Shift still suspends everything
        f.sg.snap_enabled = false;
        assert!(f.drag_to(cursor).is_none());
    }

    #[test]
    fn two_point_smart_guide_aligns_with_the_line_through_two_pads() {
        let mut f = Fixture::new();
        f.sg.set_allowed(true);
        f.brush_both_pads();

        let on_line = [
            f.first[0] + (f.second[0] - f.first[0]) * 2.0,
            f.first[1] + (f.second[1] - f.first[1]) * 2.0,
        ];
        let res = f.drag_to([on_line[0], on_line[1] + f.nudge]).unwrap();
        assert!(res.accepted.contains(&GuideKind::SmartGuideCollinear));

        let j = [f.second[0] - f.first[0], f.second[1] - f.first[1]];
        let j_len = j[0].hypot(j[1]);
        let off_line = |p: XY| {
            ((j[0] * (p[1] - f.first[1]) - j[1] * (p[0] - f.first[0])).abs()) / j_len
        };
        let off = off_line(res.position).min(off_line([res.position[0] + 0.5, res.position[1]]));
        assert!(off < 1e-4, "expected point on collinear line, off={off}");
    }

    #[test]
    fn smart_guide_tolerance_follows_the_preference() {
        let mut f = Fixture::new();
        f.sg.set_allowed(true);
        f.brush_both_pads();

        // 12 px away from first.x
        let cursor = [f.first[0] + 12.0 / f.px_per_mm, 30.0];

        f.settings.tolerance_px = TOLERANCE_MIN_PX;
        let tight = f.drag_to(cursor).unwrap();
        assert!(tight.accepted.is_empty());

        f.settings.tolerance_px = TOLERANCE_MAX_PX;
        let loose = f.drag_to(cursor).unwrap();
        assert!(loose.accepted.contains(&GuideKind::SmartGuideX));
        assert!((loose.position[0] - f.first[0]).abs() < 1e-6);
    }

    #[test]
    fn moving_items_own_points_are_not_acquired_and_dwell_and_capacity_work() {
        let mut sg = SmartGuides::default();
        assert_eq!(sg.capacity, 3);
        assert_eq!(sg.dwell, Duration::from_millis(120));
        let t0 = Instant::now();
        let make_ref = |target, x| SmartGuideReference {
            id: ReferenceId {
                target,
                feature: RefFeature::Position,
            },
            position: [x, 0.0],
        };
        let refs = vec![make_ref(1, 0.0), make_ref(2, 10.0), make_ref(3, 20.0), make_ref(4, 30.0)];

        // Sweeping across ref 1 for 50ms (< 120ms) does NOT acquire it.
        assert!(!sg.brush([0.0, 0.0], &refs, 0.5, t0));
        assert!(!sg.brush([0.0, 0.0], &refs, 0.5, t0 + Duration::from_millis(50)));
        assert!(sg.references().is_empty());

        // Resting >= 120ms acquires ref 1.
        assert!(sg.brush([0.0, 0.0], &refs, 0.5, t0 + Duration::from_millis(125)));
        assert_eq!(sg.references().len(), 1);

        // Acquiring 3 more keeps at most 3 (LRU drops ref 1).
        sg.set_dwell(Duration::ZERO);
        assert!(sg.brush([10.0, 0.0], &refs, 0.5, t0));
        assert!(sg.brush([20.0, 0.0], &refs, 0.5, t0));
        assert!(sg.brush([30.0, 0.0], &refs, 0.5, t0));
        assert_eq!(sg.references().len(), 3);
        let ids: Vec<u64> = sg.references().iter().map(|r| r.id.target).collect();
        assert_eq!(ids, vec![4, 3, 2]);
    }

    #[test]
    #[ignore = "requires libkicad_blood.so"]
    fn real_board_move_snaps_to_brushed_via_reference() {
        use crate::editors::tools::Edit;
        use crate::engine::Document;
        let dir = std::env::temp_dir().join(format!("bp_sg_real_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let pcb = dir.join("sg.kicad_pcb");
        const REF_VIA: &str = "aaaaaaaa-0000-4000-8000-000000000001";
        const MOV_VIA: &str = "bbbbbbbb-0000-4000-8000-000000000002";
        std::fs::write(
            &pcb,
            format!(
                r#"(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0")
  (general (thickness 1.6)) (paper "A4")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (setup (pad_to_mask_clearance 0))
  (net 0 "")
  (via (at 10 10) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net 0) (uuid "{REF_VIA}"))
  (via (at 25 30) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net 0) (uuid "{MOV_VIA}"))
)
"#
            ),
        )
        .unwrap();

        let mut doc = Document::open(&pcb).unwrap();
        let mov_id = doc.find(MOV_VIA).unwrap();
        let board = crate::editors::sexpr::parse(&doc.text().unwrap()).unwrap();
        let mut skip = HashSet::new();
        skip.insert(MOV_VIA.to_string());
        let nearby = extract_board_references(&board, &skip, false);
        assert_eq!(nearby.len(), 1);
        assert_eq!(nearby[0].position, [10.0, 10.0]);

        let mut sg = SmartGuides::default();
        sg.set_allowed(true);
        let t0 = Instant::now();
        let settings = SmartGuideSettings::default();
        let mut moving_targets = HashSet::new();
        moving_targets.insert(hash_uuid(MOV_VIA));

        // Dwell 130ms over REF_VIA to acquire it.
        let _ = sg.resolve(&settings, [10.0, 10.0], &nearby, &moving_targets, &[[10.0, 10.0]], 50.0, t0);
        let _ = sg.resolve(
            &settings,
            [10.0, 10.0],
            &nearby,
            &moving_targets,
            &[[10.0, 10.0]],
            50.0,
            t0 + Duration::from_millis(130),
        );
        assert_eq!(sg.references().len(), 1);

        // Move MOV_VIA near x = 10.0 + 0.08mm, y = 30.0 -> snaps X cleanly to 10.0!
        let snap = sg
            .resolve(
                &settings,
                [10.08, 30.0],
                &nearby,
                &moving_targets,
                &[[10.08, 30.0]],
                50.0,
                t0 + Duration::from_millis(160),
            )
            .unwrap();
        assert!(snap.accepted.contains(&GuideKind::SmartGuideX));
        assert!((snap.position[0] - 10.0).abs() < 1e-6);

        let delta = [snap.position[0] - 25.0, snap.position[1] - 30.0];
        doc.apply(&Edit::Move {
            ids: vec![mov_id],
            delta,
        })
        .unwrap();
        let after = crate::editors::sexpr::parse(&doc.text().unwrap()).unwrap();
        let moved = after
            .all("via")
            .find(|v| v.get("uuid").is_some_and(|u| u.arg(0) == MOV_VIA))
            .unwrap();
        let at = moved.xy("at").unwrap();
        assert!((at[0] - 10.0).abs() < 1e-4 && (at[1] - 30.0).abs() < 1e-4);
    }
}
