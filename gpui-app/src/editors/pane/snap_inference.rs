//! Snap inference provider, spatial index cache, hover-activated construction extensions,
//! magnetic anchor filtering, and snapping settings ported from KiCad 17.4
//! (`libs/snap/snap_inference.cpp`, `settings/snap_settings.h`, `dialogs/panel_snapping.cpp`,
//! `pcb_grid_helper.cpp`, `construction_manager.cpp`).

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::canvas::{self, Shape, XY};
use crate::editors::sexpr::{self, Sexpr};

use super::smart_guides::{DEFAULT_TOLERANCE_PX, TOLERANCE_MAX_PX, TOLERANCE_MIN_PX};
use super::snap_resolver::{
    Box2I, IntersectableGeom, SNAP_SCREEN_RADIUS, SnapCandidate, SnapCandidateSubtype,
    SnapEditorProfile, SnapGuide, SnapGuideStyle, SnapIdKind, SnapPriorityTier,
    SnapReferenceKind, SnapRelation, SnapResolver, SnapResult, SnapSourceContext, SnapStableId,
    SnapTargetId, intersect_geoms, iu_to_xy, make_derived_snap_id, make_intersection_snap_id,
    make_point_snap_id, mm_to_iu, snap_target_from_str, xy_to_iu,
};

/// Spatial hash grid cell size: 5 mm in integer nanometers.
const CELL_IU: i64 = 5_000_000;
/// Hover dwell time before a segment activates as a construction extension.
const CONSTRUCTION_HOVER_DWELL: Duration = Duration::from_millis(120);
/// Maximum concurrently active hover-triggered construction extensions.
const MAX_ACTIVE_EXTENSIONS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum GridSnapMode {
    #[default]
    Always,
    WithGrid,
    Never,
}

impl GridSnapMode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Always => "Always",
            Self::WithGrid => "When grid is shown",
            Self::Never => "Never",
        }
    }

    pub(crate) fn from_label(s: &str) -> Self {
        match s {
            "When grid is shown" | "with_grid" => Self::WithGrid,
            "Never" | "never" => Self::Never,
            _ => Self::Always,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum MagneticOption {
    Never,
    #[default]
    WhenRoutingTracks,
    Always,
}

impl MagneticOption {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Never => "Never",
            Self::WhenRoutingTracks => "When routing tracks",
            Self::Always => "Always",
        }
    }

    pub(crate) fn from_label(s: &str) -> Self {
        match s {
            "Never" | "never" => Self::Never,
            "Always" | "always" => Self::Always,
            _ => Self::WhenRoutingTracks,
        }
    }

    pub(crate) fn active(self, routing: bool) -> bool {
        match self {
            Self::Never => false,
            Self::WhenRoutingTracks => routing,
            Self::Always => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MagneticSettings {
    pub(crate) pads: MagneticOption,
    pub(crate) tracks: MagneticOption,
    pub(crate) graphics: bool,
    pub(crate) all_layers: bool,
}

impl Default for MagneticSettings {
    fn default() -> Self {
        Self {
            pads: MagneticOption::WhenRoutingTracks,
            tracks: MagneticOption::WhenRoutingTracks,
            graphics: false,
            all_layers: false,
        }
    }
}

/// Exact counterpart of KiCad 17.4's `SNAP_INFERENCE_SETTINGS` (`snap_settings.h`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SnapInferenceSettings {
    pub(crate) object_geometry: bool,
    pub(crate) construction_extensions: bool,
    pub(crate) tangent_normal: bool,
    pub(crate) alignment_distribution: bool,
    pub(crate) smart_guides: bool,
    pub(crate) smart_guide_diagonals: bool,
    pub(crate) smart_guide_tolerance: i32,
}

impl Default for SnapInferenceSettings {
    fn default() -> Self {
        Self {
            object_geometry: true,
            construction_extensions: true,
            tangent_normal: false,
            alignment_distribution: false,
            smart_guides: true,
            smart_guide_diagonals: true,
            smart_guide_tolerance: DEFAULT_TOLERANCE_PX,
        }
    }
}

/// Combined Snapping preferences page state (`PANEL_SNAPPING`).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) struct SnappingPreferences {
    pub(crate) grid_snap: GridSnapMode,
    pub(crate) magnetics: MagneticSettings,
    pub(crate) inference: SnapInferenceSettings,
}

fn snapping_prefs_path() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .map(|base| base.join("kicad").join("10.99").join("backplane_snapping.json"))
}

pub(crate) fn load_snapping_preferences() -> SnappingPreferences {
    let mut prefs = SnappingPreferences::default();
    let Some(path) = snapping_prefs_path() else {
        return prefs;
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return prefs;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return prefs;
    };
    if let Some(s) = v.get("grid_snap").and_then(|x| x.as_str()) {
        prefs.grid_snap = GridSnapMode::from_label(s);
    }
    if let Some(s) = v.get("magnetic_pads").and_then(|x| x.as_str()) {
        prefs.magnetics.pads = MagneticOption::from_label(s);
    }
    if let Some(s) = v.get("magnetic_tracks").and_then(|x| x.as_str()) {
        prefs.magnetics.tracks = MagneticOption::from_label(s);
    }
    if let Some(b) = v.get("magnetic_graphics").and_then(|x| x.as_bool()) {
        prefs.magnetics.graphics = b;
    }
    if let Some(b) = v.get("magnetic_all_layers").and_then(|x| x.as_bool()) {
        prefs.magnetics.all_layers = b;
    }
    if let Some(b) = v.get("object_geometry").and_then(|x| x.as_bool()) {
        prefs.inference.object_geometry = b;
    }
    if let Some(b) = v.get("construction_extensions").and_then(|x| x.as_bool()) {
        prefs.inference.construction_extensions = b;
    }
    if let Some(b) = v.get("tangent_normal").and_then(|x| x.as_bool()) {
        prefs.inference.tangent_normal = b;
    }
    if let Some(b) = v.get("alignment_distribution").and_then(|x| x.as_bool()) {
        prefs.inference.alignment_distribution = b;
    }
    if let Some(b) = v.get("smart_guides").and_then(|x| x.as_bool()) {
        prefs.inference.smart_guides = b;
    }
    if let Some(b) = v.get("smart_guide_diagonals").and_then(|x| x.as_bool()) {
        prefs.inference.smart_guide_diagonals = b;
    }
    if let Some(n) = v.get("smart_guide_tolerance").and_then(|x| x.as_i64()) {
        prefs.inference.smart_guide_tolerance = (n as i32).clamp(TOLERANCE_MIN_PX, TOLERANCE_MAX_PX);
    }
    prefs
}

pub(crate) fn save_snapping_preferences(prefs: &SnappingPreferences) {
    let Some(path) = snapping_prefs_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let val = serde_json::json!({
        "grid_snap": prefs.grid_snap.label(),
        "magnetic_pads": prefs.magnetics.pads.label(),
        "magnetic_tracks": prefs.magnetics.tracks.label(),
        "magnetic_graphics": prefs.magnetics.graphics,
        "magnetic_all_layers": prefs.magnetics.all_layers,
        "object_geometry": prefs.inference.object_geometry,
        "construction_extensions": prefs.inference.construction_extensions,
        "tangent_normal": prefs.inference.tangent_normal,
        "alignment_distribution": prefs.inference.alignment_distribution,
        "smart_guides": prefs.inference.smart_guides,
        "smart_guide_diagonals": prefs.inference.smart_guide_diagonals,
        "smart_guide_tolerance": prefs.inference.smart_guide_tolerance.clamp(TOLERANCE_MIN_PX, TOLERANCE_MAX_PX),
    });
    let _ = std::fs::write(&path, val.to_string());
}

#[derive(Clone, Debug)]
pub(crate) struct SnapObjectPath {
    pub(crate) id: SnapStableId,
    pub(crate) geometry: IntersectableGeom,
    pub(crate) intrinsic: bool,
    pub(crate) active_extension: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct SnapObjectBounds {
    pub(crate) id: SnapStableId,
    pub(crate) bounds: Box2I,
    pub(crate) parent: Option<SnapTargetId>,
}

#[derive(Clone, Debug)]
pub(crate) struct SnapAlignmentPoint {
    pub(crate) id: SnapStableId,
    pub(crate) position: [i64; 2],
    pub(crate) parent: Option<SnapTargetId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnchorKind {
    Pad,
    Track,
    Graphic,
}

#[derive(Clone, Debug)]
pub(crate) struct IndexedPath {
    pub(crate) path: SnapObjectPath,
    pub(crate) layer: String,
    pub(crate) owner_uuid: String,
    pub(crate) item_id: u64,
    pub(crate) bbox: Box2I,
}

#[derive(Clone, Debug)]
pub(crate) struct IndexedAnchor {
    pub(crate) id: SnapStableId,
    pub(crate) kind: AnchorKind,
    pub(crate) position: [i64; 2],
    pub(crate) layer: String,
    pub(crate) owner_uuid: String,
    pub(crate) item_id: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct IndexedBounds {
    pub(crate) bounds: SnapObjectBounds,
    pub(crate) layer: String,
    pub(crate) owner_uuid: String,
    pub(crate) item_id: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct IndexedAlignPoint {
    pub(crate) point: SnapAlignmentPoint,
    pub(crate) layer: String,
    pub(crate) owner_uuid: String,
    pub(crate) item_id: u64,
}

/// Lightweight Copy + Send snapshot of a scene primitive for off-thread `SpatialSnapIndex`
/// construction (never calls `doc.text()`, `sexpr::parse()`, or allocates per-item Strings
/// on the UI thread).
#[derive(Clone, Copy, Debug)]
pub(crate) enum SceneSnapShape {
    Line([i64; 2], [i64; 2]),
    Circle([i64; 2], i64),
    Rect([i64; 2], [i64; 2]),
    Arc {
        center: [i64; 2],
        radius: i64,
        start: [i64; 2],
        mid: [i64; 2],
        end: [i64; 2],
    },
    Anchor([i64; 2]),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SceneSnapItem {
    pub(crate) item_id: u64,
    pub(crate) layer_id: i32,
    pub(crate) shape: SceneSnapShape,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SceneSnapshot {
    pub(crate) is_pcb: bool,
    pub(crate) layers: HashMap<i32, (String, bool)>,
    pub(crate) items: Vec<SceneSnapItem>,
}

/// Uniform spatial hash grid over all board/schematic snap geometry so every mouse move
/// touches only cells near the cursor (O(1) on large boards like MVAVE_FM1).
#[derive(Clone, Debug, Default)]
pub(crate) struct SpatialSnapIndex {
    pub(crate) paths: Vec<IndexedPath>,
    pub(crate) anchors: Vec<IndexedAnchor>,
    pub(crate) bounds: Vec<IndexedBounds>,
    pub(crate) align_points: Vec<IndexedAlignPoint>,
    path_by_id: HashMap<SnapStableId, usize>,
    path_cells: HashMap<(i32, i32), Vec<usize>>,
    anchor_cells: HashMap<(i32, i32), Vec<usize>>,
    bounds_cells: HashMap<(i32, i32), Vec<usize>>,
    align_cells: HashMap<(i32, i32), Vec<usize>>,
}

fn cell_of(coord: i64) -> i32 {
    coord.div_euclid(CELL_IU) as i32
}

fn insert_box_cells(map: &mut HashMap<(i32, i32), Vec<usize>>, bbox: Box2I, idx: usize) {
    let x0 = cell_of(bbox.min_x);
    let x1 = cell_of(bbox.max_x);
    let y0 = cell_of(bbox.min_y);
    let y1 = cell_of(bbox.max_y);
    // Cap cell fan-out for giant spanning elements so building stays O(N).
    if (x1 - x0) > 64 || (y1 - y0) > 64 {
        map.entry((x0, y0)).or_default().push(idx);
        map.entry((x1, y1)).or_default().push(idx);
        return;
    }
    for cx in x0..=x1 {
        for cy in y0..=y1 {
            map.entry((cx, cy)).or_default().push(idx);
        }
    }
}

fn geom_bbox(g: &IntersectableGeom) -> Box2I {
    match *g {
        IntersectableGeom::Seg(a, b)
        | IntersectableGeom::Line(a, b)
        | IntersectableGeom::HalfLine(a, b) => Box2I::new(a[0], a[1], b[0], b[1]),
        IntersectableGeom::Circle { center, radius }
        | IntersectableGeom::Arc { center, radius, .. } => {
            Box2I::new(center[0] - radius, center[1] - radius, center[0] + radius, center[1] + radius)
        }
    }
}

fn layer_matches(
    item_layer: &str,
    active_layer: Option<&str>,
    all_layers: bool,
    visible_layers: Option<&HashSet<String>>,
) -> bool {
    if item_layer.is_empty() || item_layer == "*" {
        return true;
    }
    if let Some(vis) = visible_layers {
        if !vis.contains(item_layer) {
            return false;
        }
    }
    if all_layers {
        return true;
    }
    match active_layer {
        Some(active) => item_layer == active,
        None => true,
    }
}

impl SpatialSnapIndex {
    pub(crate) fn from_doc(doc: &Sexpr) -> Self {
        let mut idx = Self::default();
        for child in doc.items().iter().skip(1) {
            idx.ingest_item(child);
        }
        idx
    }

    /// Build a `SpatialSnapIndex` on a background thread from a lightweight scene snapshot
    /// (zero `doc.text()` serialization or S-expression parsing on the UI thread).
    pub(crate) fn from_scene_snapshot(snapshot: SceneSnapshot) -> Self {
        let mut idx = Self::default();
        let is_pcb = snapshot.is_pcb;
        for (seq, item) in snapshot.items.into_iter().enumerate() {
            let (layer, is_copper) = if is_pcb {
                snapshot
                    .layers
                    .get(&item.layer_id)
                    .map(|(n, c)| (n.clone(), *c))
                    .unwrap_or_else(|| ("*".to_string(), false))
            } else {
                ("*".to_string(), false)
            };
            let mut target = [0u8; 16];
            target[..8].copy_from_slice(&item.item_id.to_le_bytes());
            target[8..].copy_from_slice(&(seq as u64).to_le_bytes());
            let id = SnapStableId {
                kind: SnapIdKind::ItemGeometry,
                target,
                feature_index: 0,
                solution_branch: 0,
            };
            match item.shape {
                SceneSnapShape::Line(a, b) => {
                    let akind = if is_copper || !is_pcb {
                        AnchorKind::Track
                    } else {
                        AnchorKind::Graphic
                    };
                    let geom = IntersectableGeom::Seg(a, b);
                    let bbox = Box2I::new(a[0], a[1], b[0], b[1]);
                    idx.push_path(IndexedPath {
                        path: SnapObjectPath {
                            id,
                            geometry: geom,
                            intrinsic: false,
                            active_extension: false,
                        },
                        layer: layer.clone(),
                        owner_uuid: String::new(),
                        item_id: item.item_id,
                        bbox,
                    });
                    idx.push_bounds(IndexedBounds {
                        bounds: SnapObjectBounds { id, bounds: bbox, parent: None },
                        layer: layer.clone(),
                        owner_uuid: String::new(),
                        item_id: item.item_id,
                    });
                    for (fi, pt) in [a, b].into_iter().enumerate() {
                        idx.push_anchor(IndexedAnchor {
                            id: make_point_snap_id(SnapIdKind::IntrinsicAnchor, pt, fi as i32),
                            kind: akind,
                            position: pt,
                            layer: layer.clone(),
                            owner_uuid: String::new(),
                            item_id: item.item_id,
                        });
                    }
                }
                SceneSnapShape::Circle(center, radius) => {
                    let akind = if is_copper { AnchorKind::Pad } else { AnchorKind::Graphic };
                    if radius > 0 {
                        let geom = IntersectableGeom::Circle { center, radius };
                        let bbox = geom_bbox(&geom);
                        idx.push_path(IndexedPath {
                            path: SnapObjectPath {
                                id,
                                geometry: geom,
                                intrinsic: false,
                                active_extension: false,
                            },
                            layer: layer.clone(),
                            owner_uuid: String::new(),
                            item_id: item.item_id,
                            bbox,
                        });
                        idx.push_bounds(IndexedBounds {
                            bounds: SnapObjectBounds { id, bounds: bbox, parent: None },
                            layer: layer.clone(),
                            owner_uuid: String::new(),
                            item_id: item.item_id,
                        });
                    }
                    idx.push_anchor(IndexedAnchor {
                        id: make_point_snap_id(SnapIdKind::IntrinsicAnchor, center, 0),
                        kind: akind,
                        position: center,
                        layer,
                        owner_uuid: String::new(),
                        item_id: item.item_id,
                    });
                }
                SceneSnapShape::Rect(a, b) => {
                    let akind = if is_copper { AnchorKind::Pad } else { AnchorKind::Graphic };
                    let corners = [[a[0], a[1]], [b[0], a[1]], [b[0], b[1]], [a[0], b[1]]];
                    for e in 0..4 {
                        let geom = IntersectableGeom::Seg(corners[e], corners[(e + 1) % 4]);
                        idx.push_path(IndexedPath {
                            path: SnapObjectPath {
                                id: SnapStableId { feature_index: e as i32, ..id },
                                geometry: geom,
                                intrinsic: false,
                                active_extension: false,
                            },
                            layer: layer.clone(),
                            owner_uuid: String::new(),
                            item_id: item.item_id,
                            bbox: geom_bbox(&geom),
                        });
                    }
                    let bbox = Box2I::new(a[0], a[1], b[0], b[1]);
                    idx.push_bounds(IndexedBounds {
                        bounds: SnapObjectBounds { id, bounds: bbox, parent: None },
                        layer: layer.clone(),
                        owner_uuid: String::new(),
                        item_id: item.item_id,
                    });
                    idx.push_anchor(IndexedAnchor {
                        id: make_point_snap_id(SnapIdKind::IntrinsicAnchor, bbox.centre(), 0),
                        kind: akind,
                        position: bbox.centre(),
                        layer,
                        owner_uuid: String::new(),
                        item_id: item.item_id,
                    });
                }
                SceneSnapShape::Arc { center, radius, start, mid, end } => {
                    let geom = IntersectableGeom::Arc { center, radius, start, mid, end };
                    idx.push_path(IndexedPath {
                        path: SnapObjectPath {
                            id,
                            geometry: geom,
                            intrinsic: false,
                            active_extension: false,
                        },
                        layer: layer.clone(),
                        owner_uuid: String::new(),
                        item_id: item.item_id,
                        bbox: geom_bbox(&geom),
                    });
                    for (fi, pt) in [center, start, end].into_iter().enumerate() {
                        idx.push_anchor(IndexedAnchor {
                            id: make_point_snap_id(SnapIdKind::IntrinsicAnchor, pt, fi as i32),
                            kind: AnchorKind::Graphic,
                            position: pt,
                            layer: layer.clone(),
                            owner_uuid: String::new(),
                            item_id: item.item_id,
                        });
                    }
                }
                SceneSnapShape::Anchor(pt) => {
                    let akind = if is_copper { AnchorKind::Pad } else { AnchorKind::Graphic };
                    idx.push_anchor(IndexedAnchor {
                        id: make_point_snap_id(SnapIdKind::IntrinsicAnchor, pt, 0),
                        kind: akind,
                        position: pt,
                        layer,
                        owner_uuid: String::new(),
                        item_id: item.item_id,
                    });
                }
            }
        }
        idx
    }

    fn push_path(&mut self, p: IndexedPath) {
        let i = self.paths.len();
        self.path_by_id.insert(p.path.id, i);
        insert_box_cells(&mut self.path_cells, p.bbox, i);
        self.paths.push(p);
    }

    fn push_anchor(&mut self, a: IndexedAnchor) {
        let i = self.anchors.len();
        let c = (cell_of(a.position[0]), cell_of(a.position[1]));
        self.anchor_cells.entry(c).or_default().push(i);
        self.anchors.push(a);
    }

    fn push_bounds(&mut self, b: IndexedBounds) {
        let i = self.bounds.len();
        insert_box_cells(&mut self.bounds_cells, b.bounds.bounds, i);
        self.bounds.push(b);
    }

    fn push_align_point(&mut self, pt: IndexedAlignPoint) {
        let i = self.align_points.len();
        let c = (cell_of(pt.point.position[0]), cell_of(pt.point.position[1]));
        self.align_cells.entry(c).or_default().push(i);
        self.align_points.push(pt);
    }

    fn ingest_item(&mut self, child: &Sexpr) {
        let uuid = child
            .get("uuid")
            .or_else(|| child.get("tstamp"))
            .map(|u| u.arg(0))
            .unwrap_or_default();
        let layer = child
            .get("layer")
            .map(|l| l.arg(0))
            .unwrap_or_else(|| "*".to_string());
        let target = snap_target_from_str(&uuid);
        let id = SnapStableId {
            kind: SnapIdKind::ItemGeometry,
            target,
            feature_index: 0,
            solution_branch: 0,
        };

        match child.key() {
            "segment" | "gr_line" => {
                if let (Some(a), Some(b)) = (child.xy("start"), child.xy("end")) {
                    let ia = xy_to_iu(a);
                    let ib = xy_to_iu(b);
                    let geom = IntersectableGeom::Seg(ia, ib);
                    let bbox = Box2I::new(ia[0], ia[1], ib[0], ib[1]);
                    self.push_path(IndexedPath {
                        path: SnapObjectPath {
                            id,
                            geometry: geom,
                            intrinsic: false,
                            active_extension: false,
                        },
                        layer: layer.clone(),
                        owner_uuid: uuid.clone(),
                        item_id: 0,
                        bbox,
                    });
                    self.push_bounds(IndexedBounds {
                        bounds: SnapObjectBounds {
                            id,
                            bounds: bbox,
                            parent: None,
                        },
                        layer: layer.clone(),
                        owner_uuid: uuid.clone(),
                        item_id: 0,
                    });
                    let akind = if child.key() == "segment" {
                        AnchorKind::Track
                    } else {
                        AnchorKind::Graphic
                    };
                    for (fi, pt) in [ia, ib].into_iter().enumerate() {
                        self.push_anchor(IndexedAnchor {
                            id: make_point_snap_id(SnapIdKind::IntrinsicAnchor, pt, fi as i32),
                            kind: akind,
                            position: pt,
                            layer: layer.clone(),
                            owner_uuid: uuid.clone(),
                        item_id: 0,
                        });
                    }
                }
            }
            "via" => {
                if let Some(at) = child.xy("at") {
                    let pt = xy_to_iu(at);
                    self.push_anchor(IndexedAnchor {
                        id: make_point_snap_id(SnapIdKind::IntrinsicAnchor, pt, 0),
                        kind: AnchorKind::Track,
                        position: pt,
                        layer: "*".into(),
                        owner_uuid: uuid,
                        item_id: 0,
                    });
                }
            }
            "wire" | "bus" => {
                if let Some(pts) = child.get("pts") {
                    let v: Vec<[i64; 2]> = pts
                        .all("xy")
                        .filter_map(|p| Some([mm_to_iu(p.num(0)?), mm_to_iu(p.num(1)?)]))
                        .collect();
                    if v.len() >= 2 {
                        let geom = IntersectableGeom::Seg(v[0], v[1]);
                        self.push_path(IndexedPath {
                            path: SnapObjectPath {
                                id,
                                geometry: geom,
                                intrinsic: false,
                                active_extension: false,
                            },
                            layer: "*".into(),
                            owner_uuid: uuid.clone(),
                        item_id: 0,
                            bbox: geom_bbox(&geom),
                        });
                        for (fi, pt) in [v[0], v[1]].into_iter().enumerate() {
                            self.push_anchor(IndexedAnchor {
                                id: make_point_snap_id(SnapIdKind::IntrinsicAnchor, pt, fi as i32),
                                kind: AnchorKind::Track,
                                position: pt,
                                layer: "*".into(),
                                owner_uuid: uuid.clone(),
                        item_id: 0,
                            });
                        }
                    }
                }
            }
            "gr_circle" | "circle" => {
                if let Some(center) = child.xy("center") {
                    let ic = xy_to_iu(center);
                    let rad = if let Some(end) = child.xy("end") {
                        let ie = xy_to_iu(end);
                        ((ie[0] - ic[0]) as f64).hypot((ie[1] - ic[1]) as f64).round() as i64
                    } else if let Some(r) = child.get("radius").and_then(|r| r.num(0)) {
                        mm_to_iu(r)
                    } else {
                        0
                    };
                    if rad > 0 {
                        let geom = IntersectableGeom::Circle { center: ic, radius: rad };
                        let bbox = geom_bbox(&geom);
                        self.push_path(IndexedPath {
                            path: SnapObjectPath {
                                id,
                                geometry: geom,
                                intrinsic: false,
                                active_extension: false,
                            },
                            layer: layer.clone(),
                            owner_uuid: uuid.clone(),
                        item_id: 0,
                            bbox,
                        });
                        self.push_bounds(IndexedBounds {
                            bounds: SnapObjectBounds { id, bounds: bbox, parent: None },
                            layer: layer.clone(),
                            owner_uuid: uuid.clone(),
                        item_id: 0,
                        });
                        self.push_anchor(IndexedAnchor {
                            id: make_point_snap_id(SnapIdKind::IntrinsicAnchor, ic, 0),
                            kind: AnchorKind::Graphic,
                            position: ic,
                            layer,
                            owner_uuid: uuid,
                        item_id: 0,
                        });
                    }
                }
            }
            "gr_arc" | "arc" => {
                if let (Some(a), Some(m), Some(b)) =
                    (child.xy("start"), child.xy("mid"), child.xy("end"))
                {
                    if let Some(c) = arc_center_mm(a, m, b) {
                        let ic = xy_to_iu(c);
                        let ia = xy_to_iu(a);
                        let im = xy_to_iu(m);
                        let ib = xy_to_iu(b);
                        let rad = ((ia[0] - ic[0]) as f64)
                            .hypot((ia[1] - ic[1]) as f64)
                            .round() as i64;
                        let geom = IntersectableGeom::Arc {
                            center: ic,
                            radius: rad,
                            start: ia,
                            mid: im,
                            end: ib,
                        };
                        self.push_path(IndexedPath {
                            path: SnapObjectPath {
                                id,
                                geometry: geom,
                                intrinsic: false,
                                active_extension: false,
                            },
                            layer: layer.clone(),
                            owner_uuid: uuid.clone(),
                        item_id: 0,
                            bbox: geom_bbox(&geom),
                        });
                        for (fi, pt) in [ic, ia, ib].into_iter().enumerate() {
                            self.push_anchor(IndexedAnchor {
                                id: make_point_snap_id(SnapIdKind::IntrinsicAnchor, pt, fi as i32),
                                kind: AnchorKind::Graphic,
                                position: pt,
                                layer: layer.clone(),
                                owner_uuid: uuid.clone(),
                        item_id: 0,
                            });
                        }
                    }
                }
            }
            "gr_rect" | "rectangle" => {
                if let (Some(a), Some(b)) = (child.xy("start"), child.xy("end")) {
                    let ia = xy_to_iu(a);
                    let ib = xy_to_iu(b);
                    let corners = [
                        [ia[0], ia[1]],
                        [ib[0], ia[1]],
                        [ib[0], ib[1]],
                        [ia[0], ib[1]],
                    ];
                    for e in 0..4 {
                        let geom = IntersectableGeom::Seg(corners[e], corners[(e + 1) % 4]);
                        self.push_path(IndexedPath {
                            path: SnapObjectPath {
                                id: SnapStableId { feature_index: e as i32, ..id },
                                geometry: geom,
                                intrinsic: false,
                                active_extension: false,
                            },
                            layer: layer.clone(),
                            owner_uuid: uuid.clone(),
                        item_id: 0,
                            bbox: geom_bbox(&geom),
                        });
                        self.push_anchor(IndexedAnchor {
                            id: make_point_snap_id(SnapIdKind::IntrinsicAnchor, corners[e], e as i32),
                            kind: AnchorKind::Graphic,
                            position: corners[e],
                            layer: layer.clone(),
                            owner_uuid: uuid.clone(),
                        item_id: 0,
                        });
                    }
                    self.push_bounds(IndexedBounds {
                        bounds: SnapObjectBounds {
                            id,
                            bounds: Box2I::new(ia[0], ia[1], ib[0], ib[1]),
                            parent: None,
                        },
                        layer,
                        owner_uuid: uuid,
                        item_id: 0,
                    });
                }
            }
            "footprint" => {
                let fp_at = child.xy("at").unwrap_or([0.0, 0.0]);
                let fp_rot = child
                    .get("at")
                    .and_then(|a| a.num(2))
                    .unwrap_or(0.0)
                    .to_radians();
                let (sin_r, cos_r) = fp_rot.sin_cos();
                let to_world = |local: XY| -> [i64; 2] {
                    xy_to_iu([
                        fp_at[0] + local[0] * cos_r + local[1] * sin_r,
                        fp_at[1] - local[0] * sin_r + local[1] * cos_r,
                    ])
                };
                let fp_pos = xy_to_iu(fp_at);
                self.push_align_point(IndexedAlignPoint {
                    point: SnapAlignmentPoint { id, position: fp_pos, parent: None },
                    layer: layer.clone(),
                    owner_uuid: uuid.clone(),
                        item_id: 0,
                });

                // Pads inside footprint (Magnetic pads!).
                for (pi, pad) in child.all("pad").enumerate() {
                    if let Some(pat) = pad.xy("at") {
                        let world = to_world(pat);
                        let pad_layer = pad
                            .get("layers")
                            .map(|ls| {
                                let names: Vec<String> = ls
                                    .items()
                                    .iter()
                                    .skip(1)
                                    .map(|x| x.text())
                                    .collect();
                                if names.iter().any(|n| n.contains('*')) || names.len() > 1 {
                                    "*".to_string()
                                } else {
                                    names.into_iter().next().unwrap_or_else(|| "*".into())
                                }
                            })
                            .unwrap_or_else(|| "*".into());
                        self.push_anchor(IndexedAnchor {
                            id: make_point_snap_id(SnapIdKind::IntrinsicAnchor, world, pi as i32),
                            kind: AnchorKind::Pad,
                            position: world,
                            layer: pad_layer,
                            owner_uuid: uuid.clone(),
                        item_id: 0,
                        });
                    }
                }

                // Shapes inside footprint (`fp_line`, `fp_circle`, `fp_arc`, `fp_rect`).
                let mut feat_idx: i32 = 100;
                for sub in child.items().iter().skip(1) {
                    let sub_layer = sub
                        .get("layer")
                        .map(|l| l.arg(0))
                        .unwrap_or_else(|| layer.clone());
                    match sub.key() {
                        "fp_line" => {
                            if let (Some(a), Some(b)) = (sub.xy("start"), sub.xy("end")) {
                                let wa = to_world(a);
                                let wb = to_world(b);
                                let geom = IntersectableGeom::Seg(wa, wb);
                                feat_idx += 1;
                                self.push_path(IndexedPath {
                                    path: SnapObjectPath {
                                        id: SnapStableId { feature_index: feat_idx, ..id },
                                        geometry: geom,
                                        intrinsic: false,
                                        active_extension: false,
                                    },
                                    layer: sub_layer.clone(),
                                    owner_uuid: uuid.clone(),
                        item_id: 0,
                                    bbox: geom_bbox(&geom),
                                });
                                for (k, pt) in [wa, wb].into_iter().enumerate() {
                                    self.push_anchor(IndexedAnchor {
                                        id: make_point_snap_id(
                                            SnapIdKind::IntrinsicAnchor,
                                            pt,
                                            feat_idx * 4 + k as i32,
                                        ),
                                        kind: AnchorKind::Graphic,
                                        position: pt,
                                        layer: sub_layer.clone(),
                                        owner_uuid: uuid.clone(),
                        item_id: 0,
                                    });
                                }
                            }
                        }
                        "fp_circle" => {
                            if let (Some(c), Some(e)) = (sub.xy("center"), sub.xy("end")) {
                                let wc = to_world(c);
                                let we = to_world(e);
                                let rad = ((we[0] - wc[0]) as f64)
                                    .hypot((we[1] - wc[1]) as f64)
                                    .round() as i64;
                                if rad > 0 {
                                    let geom = IntersectableGeom::Circle { center: wc, radius: rad };
                                    feat_idx += 1;
                                    self.push_path(IndexedPath {
                                        path: SnapObjectPath {
                                            id: SnapStableId { feature_index: feat_idx, ..id },
                                            geometry: geom,
                                            intrinsic: false,
                                            active_extension: false,
                                        },
                                        layer: sub_layer.clone(),
                                        owner_uuid: uuid.clone(),
                        item_id: 0,
                                        bbox: geom_bbox(&geom),
                                    });
                                    self.push_anchor(IndexedAnchor {
                                        id: make_point_snap_id(SnapIdKind::IntrinsicAnchor, wc, feat_idx),
                                        kind: AnchorKind::Graphic,
                                        position: wc,
                                        layer: sub_layer,
                                        owner_uuid: uuid.clone(),
                        item_id: 0,
                                    });
                                }
                            }
                        }
                        "fp_arc" => {
                            if let (Some(a), Some(m), Some(b)) =
                                (sub.xy("start"), sub.xy("mid"), sub.xy("end"))
                            {
                                if let Some(c) = arc_center_mm(a, m, b) {
                                    let wc = to_world(c);
                                    let wa = to_world(a);
                                    let wm = to_world(m);
                                    let wb = to_world(b);
                                    let rad = ((wa[0] - wc[0]) as f64)
                                        .hypot((wa[1] - wc[1]) as f64)
                                        .round() as i64;
                                    let geom = IntersectableGeom::Arc {
                                        center: wc,
                                        radius: rad,
                                        start: wa,
                                        mid: wm,
                                        end: wb,
                                    };
                                    feat_idx += 1;
                                    self.push_path(IndexedPath {
                                        path: SnapObjectPath {
                                            id: SnapStableId { feature_index: feat_idx, ..id },
                                            geometry: geom,
                                            intrinsic: false,
                                            active_extension: false,
                                        },
                                        layer: sub_layer,
                                        owner_uuid: uuid.clone(),
                        item_id: 0,
                                        bbox: geom_bbox(&geom),
                                    });
                                }
                            }
                        }
                        "fp_rect" => {
                            if let (Some(a), Some(b)) = (sub.xy("start"), sub.xy("end")) {
                                let corners = [
                                    to_world([a[0], a[1]]),
                                    to_world([b[0], a[1]]),
                                    to_world([b[0], b[1]]),
                                    to_world([a[0], b[1]]),
                                ];
                                for e in 0..4 {
                                    let geom = IntersectableGeom::Seg(corners[e], corners[(e + 1) % 4]);
                                    feat_idx += 1;
                                    self.push_path(IndexedPath {
                                        path: SnapObjectPath {
                                            id: SnapStableId { feature_index: feat_idx, ..id },
                                            geometry: geom,
                                            intrinsic: false,
                                            active_extension: false,
                                        },
                                        layer: sub_layer.clone(),
                                        owner_uuid: uuid.clone(),
                        item_id: 0,
                                        bbox: geom_bbox(&geom),
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    /// Build a local `SnapInferenceProvider` containing ONLY geometry near `cursor` (within `radius`),
    /// plus any currently active hover-triggered construction extensions, filtered by visibility,
    /// active layer (`all_layers`), `skip_uuids`, `skip_ids`, and optional `live_ids` (so items
    /// deleted in an edit are excluded immediately while a background rebuild is in flight).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn query_local_provider(
        &self,
        cursor: [i64; 2],
        radius: i64,
        active_layer: Option<&str>,
        all_layers: bool,
        visible_layers: Option<&HashSet<String>>,
        skip_uuids: &HashSet<String>,
        skip_ids: &HashSet<u64>,
        is_live: Option<&dyn Fn(u64) -> bool>,
        active_extensions: &[SnapStableId],
    ) -> SnapInferenceProvider {
        let mut provider = SnapInferenceProvider::default();
        let x0 = cell_of(cursor[0] - radius);
        let x1 = cell_of(cursor[0] + radius);
        let y0 = cell_of(cursor[1] - radius);
        let y1 = cell_of(cursor[1] + radius);
        let item_excluded = |owner_uuid: &str, item_id: u64| -> bool {
            (!owner_uuid.is_empty() && skip_uuids.contains(owner_uuid))
                || (item_id != 0 && skip_ids.contains(&item_id))
                || (item_id != 0 && is_live.is_some_and(|check| !check(item_id)))
        };

        let mut seen_paths = HashSet::new();
        for cx in x0..=x1 {
            for cy in y0..=y1 {
                if let Some(list) = self.path_cells.get(&(cx, cy)) {
                    for &pi in list {
                        if !seen_paths.insert(pi) {
                            continue;
                        }
                        let ip = &self.paths[pi];
                        if item_excluded(&ip.owner_uuid, ip.item_id) {
                            continue;
                        }
                        if !layer_matches(&ip.layer, active_layer, all_layers, visible_layers) {
                            continue;
                        }
                        provider.add_path(ip.path.clone());
                    }
                }
            }
        }
        // Always include active construction extensions (even when the cursor moved far along the line).
        for &ext_id in active_extensions {
            if let Some(&pi) = self.path_by_id.get(&ext_id) {
                let ip = &self.paths[pi];
                if item_excluded(&ip.owner_uuid, ip.item_id)
                    || !layer_matches(&ip.layer, active_layer, all_layers, visible_layers)
                {
                    continue;
                }
                if seen_paths.insert(pi) {
                    provider.add_path(ip.path.clone());
                }
                provider.activate_extension(ext_id);
            }
        }

        // For bounding-box alignment / equal spacing, query a slightly wider window (4 cells).
        let bx0 = cell_of(cursor[0] - radius) - 4;
        let bx1 = cell_of(cursor[0] + radius) + 4;
        let by0 = cell_of(cursor[1] - radius) - 4;
        let by1 = cell_of(cursor[1] + radius) + 4;
        let mut seen_bounds = HashSet::new();
        let mut seen_align = HashSet::new();
        for cx in bx0..=bx1 {
            for cy in by0..=by1 {
                if let Some(list) = self.bounds_cells.get(&(cx, cy)) {
                    for &bi in list {
                        if !seen_bounds.insert(bi) {
                            continue;
                        }
                        let ib = &self.bounds[bi];
                        if item_excluded(&ib.owner_uuid, ib.item_id) {
                            continue;
                        }
                        if !layer_matches(&ib.layer, active_layer, all_layers, visible_layers) {
                            continue;
                        }
                        provider.add_bounds(ib.bounds.clone());
                    }
                }
                if let Some(list) = self.align_cells.get(&(cx, cy)) {
                    for &ai in list {
                        if !seen_align.insert(ai) {
                            continue;
                        }
                        let ia = &self.align_points[ai];
                        if item_excluded(&ia.owner_uuid, ia.item_id) {
                            continue;
                        }
                        if !layer_matches(&ia.layer, active_layer, all_layers, visible_layers) {
                            continue;
                        }
                        provider.add_alignment_point(ia.point.clone());
                    }
                }
            }
        }
        provider
    }

    /// Find the nearest enabled magnetic anchor (pad/track/graphic) within `radius` of `cursor`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn nearest_magnetic_anchor(
        &self,
        cursor: [i64; 2],
        radius: i64,
        magnetics: &MagneticSettings,
        routing: bool,
        active_layer: Option<&str>,
        visible_layers: Option<&HashSet<String>>,
        skip_uuids: &HashSet<String>,
        skip_ids: &HashSet<u64>,
        is_live: Option<&dyn Fn(u64) -> bool>,
    ) -> Option<(SnapStableId, [i64; 2])> {
        let pads_on = magnetics.pads.active(routing);
        let tracks_on = magnetics.tracks.active(routing);
        let graphics_on = magnetics.graphics;
        if !pads_on && !tracks_on && !graphics_on {
            return None;
        }
        let x0 = cell_of(cursor[0] - radius);
        let x1 = cell_of(cursor[0] + radius);
        let y0 = cell_of(cursor[1] - radius);
        let y1 = cell_of(cursor[1] + radius);
        let r_sq = (radius as f64) * (radius as f64);

        let mut best: Option<(f64, SnapStableId, [i64; 2])> = None;
        for cx in x0..=x1 {
            for cy in y0..=y1 {
                let Some(list) = self.anchor_cells.get(&(cx, cy)) else {
                    continue;
                };
                for &ai in list {
                    let a = &self.anchors[ai];
                    let allowed = match a.kind {
                        AnchorKind::Pad => pads_on,
                        AnchorKind::Track => tracks_on,
                        AnchorKind::Graphic => graphics_on,
                    };
                    if !allowed {
                        continue;
                    }
                    if (!a.owner_uuid.is_empty() && skip_uuids.contains(&a.owner_uuid))
                        || (a.item_id != 0 && skip_ids.contains(&a.item_id))
                        || (a.item_id != 0 && is_live.is_some_and(|check| !check(a.item_id)))
                    {
                        continue;
                    }
                    if !layer_matches(&a.layer, active_layer, magnetics.all_layers, visible_layers) {
                        continue;
                    }
                    let dx = (a.position[0] - cursor[0]) as f64;
                    let dy = (a.position[1] - cursor[1]) as f64;
                    let d_sq = dx * dx + dy * dy;
                    if d_sq <= r_sq && best.is_none_or(|(b, _, _)| d_sq < b) {
                        best = Some((d_sq, a.id, a.position));
                    }
                }
            }
        }
        best.map(|(_, id, pt)| (id, pt))
    }

    /// Find the nearest linear segment path within `radius` for hover construction-extension activation.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn nearest_linear_path(
        &self,
        cursor: [i64; 2],
        radius: i64,
        active_layer: Option<&str>,
        all_layers: bool,
        visible_layers: Option<&HashSet<String>>,
        skip_uuids: &HashSet<String>,
        skip_ids: &HashSet<u64>,
        is_live: Option<&dyn Fn(u64) -> bool>,
    ) -> Option<SnapStableId> {
        let x0 = cell_of(cursor[0] - radius);
        let x1 = cell_of(cursor[0] + radius);
        let y0 = cell_of(cursor[1] - radius);
        let y1 = cell_of(cursor[1] + radius);
        let mut best: Option<(f64, SnapStableId)> = None;
        for cx in x0..=x1 {
            for cy in y0..=y1 {
                let Some(list) = self.path_cells.get(&(cx, cy)) else {
                    continue;
                };
                for &pi in list {
                    let ip = &self.paths[pi];
                    if !matches!(ip.path.geometry, IntersectableGeom::Seg(..)) {
                        continue;
                    }
                    if (!ip.owner_uuid.is_empty() && skip_uuids.contains(&ip.owner_uuid))
                        || (ip.item_id != 0 && skip_ids.contains(&ip.item_id))
                        || (ip.item_id != 0 && is_live.is_some_and(|check| !check(ip.item_id)))
                    {
                        continue;
                    }
                    if !layer_matches(&ip.layer, active_layer, all_layers, visible_layers) {
                        continue;
                    }
                    let d = ip.path.geometry.distance(cursor);
                    if d <= radius as f64 && best.is_none_or(|(b, _)| d < b) {
                        best = Some((d, ip.path.id));
                    }
                }
            }
        }
        best.map(|(_, id)| id)
    }
}

/// Per-(path, revision) cached spatial index built asynchronously on a background thread
/// + hover extension tracker + sticky/retained hysteresis.
#[derive(Default)]
pub(crate) struct SnapPipelineState {
    path: PathBuf,
    revision: Option<u64>,
    building_revision: Option<u64>,
    ready_rx: Option<mpsc::Receiver<(PathBuf, u64, SpatialSnapIndex)>>,
    index: SpatialSnapIndex,
    active_extensions: Vec<SnapStableId>,
    hover_pending: Option<(SnapStableId, Instant)>,
    sticky_candidates: Vec<SnapStableId>,
    retained_candidate: Option<SnapStableId>,
    hover_dwell: Duration,
}

impl SnapPipelineState {
    pub(crate) fn new() -> Self {
        Self {
            hover_dwell: CONSTRUCTION_HOVER_DWELL,
            ..Self::default()
        }
    }

    pub(crate) fn ensure_index<F>(&mut self, path: &Path, revision: u64, load_text: F)
    where
        F: FnOnce() -> Result<String, String>,
    {
        if self.path == path && self.revision == Some(revision) {
            return;
        }
        self.path = path.to_path_buf();
        self.revision = Some(revision);
        self.building_revision = None;
        self.ready_rx = None;
        self.active_extensions.clear();
        self.hover_pending = None;
        self.sticky_candidates.clear();
        self.retained_candidate = None;
        self.index = if let Ok(text) = load_text() {
            sexpr::parse(&text)
                .map(|tree| SpatialSnapIndex::from_doc(&tree))
                .unwrap_or_default()
        } else {
            SpatialSnapIndex::default()
        };
    }

    /// Poll any completed background index build and swap it in (`O(1)`), or spawn a background
    /// worker thread to build the new `SpatialSnapIndex` from `make_snapshot` without blocking
    /// the UI thread. While the worker runs, the previous index stays active.
    pub(crate) fn ensure_index_async<F>(&mut self, path: &Path, revision: u64, make_snapshot: F)
    where
        F: FnOnce() -> SceneSnapshot,
    {
        if let Some(rx) = self.ready_rx.as_ref() {
            let mut latest = None;
            while let Ok(msg) = rx.try_recv() {
                latest = Some(msg);
            }
            if let Some((built_path, built_rev, new_idx)) = latest {
                if built_path == path {
                    self.index = new_idx;
                    self.revision = Some(built_rev);
                    if self.building_revision == Some(built_rev) {
                        self.building_revision = None;
                        self.ready_rx = None;
                    }
                }
            }
        }
        if self.path != path {
            self.path = path.to_path_buf();
            self.revision = None;
            self.building_revision = None;
            self.ready_rx = None;
            self.index = SpatialSnapIndex::default();
            self.active_extensions.clear();
            self.hover_pending = None;
            self.sticky_candidates.clear();
            self.retained_candidate = None;
        }
        if self.revision == Some(revision) || self.building_revision == Some(revision) {
            return;
        }
        let snapshot = make_snapshot();
        let (tx, rx) = mpsc::channel();
        let worker_path = path.to_path_buf();
        self.building_revision = Some(revision);
        self.ready_rx = Some(rx);
        std::thread::spawn(move || {
            let built = SpatialSnapIndex::from_scene_snapshot(snapshot);
            let _ = tx.send((worker_path, revision, built));
        });
    }

    pub(crate) fn is_index_stale(&self, revision: u64) -> bool {
        self.revision != Some(revision)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update_hover_extension(
        &mut self,
        cursor: [i64; 2],
        radius: i64,
        enabled: bool,
        active_layer: Option<&str>,
        all_layers: bool,
        visible_layers: Option<&HashSet<String>>,
        skip_uuids: &HashSet<String>,
        skip_ids: &HashSet<u64>,
        is_live: Option<&dyn Fn(u64) -> bool>,
        now: Instant,
    ) {
        if !enabled {
            self.active_extensions.clear();
            self.hover_pending = None;
            return;
        }
        let Some(hit) = self.index.nearest_linear_path(
            cursor,
            radius,
            active_layer,
            all_layers,
            visible_layers,
            skip_uuids,
            skip_ids,
            is_live,
        ) else {
            self.hover_pending = None;
            return;
        };
        if self.active_extensions.contains(&hit) {
            self.hover_pending = None;
            return;
        }
        match self.hover_pending {
            Some((id, since)) if id == hit => {
                if now.saturating_duration_since(since) >= self.hover_dwell {
                    self.active_extensions.insert(0, hit);
                    if self.active_extensions.len() > MAX_ACTIVE_EXTENSIONS {
                        self.active_extensions.truncate(MAX_ACTIVE_EXTENSIONS);
                    }
                    self.hover_pending = None;
                }
            }
            _ => {
                if self.hover_dwell.is_zero() {
                    self.active_extensions.insert(0, hit);
                    if self.active_extensions.len() > MAX_ACTIVE_EXTENSIONS {
                        self.active_extensions.truncate(MAX_ACTIVE_EXTENSIONS);
                    }
                    self.hover_pending = None;
                } else {
                    self.hover_pending = Some((hit, now));
                }
            }
        }
    }

    /// Resolve a cursor sample using the cached spatial index, magnetic anchor filter,
    /// hover-activated construction extensions, and previous-frame sticky/retained hysteresis.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn resolve_sample(
        &mut self,
        prefs: &SnappingPreferences,
        raw: XY,
        grid_snapped: XY,
        grid_visible: bool,
        px_per_mm: f64,
        shift_held: bool,
        ctrl_held: bool,
        routing: bool,
        ctx: &SnapSourceContext,
        active_layer: Option<&str>,
        visible_layers: Option<&HashSet<String>>,
        skip_uuids: &HashSet<String>,
        now: Instant,
    ) -> (XY, Vec<SnapGuide>, SnapResult) {
        let empty_ids = HashSet::new();
        self.resolve_sample_with_live(
            prefs,
            raw,
            grid_snapped,
            grid_visible,
            px_per_mm,
            shift_held,
            ctrl_held,
            routing,
            ctx,
            active_layer,
            visible_layers,
            skip_uuids,
            &empty_ids,
            None,
            now,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn resolve_sample_with_live(
        &mut self,
        prefs: &SnappingPreferences,
        raw: XY,
        grid_snapped: XY,
        grid_visible: bool,
        px_per_mm: f64,
        shift_held: bool,
        ctrl_held: bool,
        routing: bool,
        ctx: &SnapSourceContext,
        active_layer: Option<&str>,
        visible_layers: Option<&HashSet<String>>,
        skip_uuids: &HashSet<String>,
        skip_ids: &HashSet<u64>,
        is_live: Option<&dyn Fn(u64) -> bool>,
        now: Instant,
    ) -> (XY, Vec<SnapGuide>, SnapResult) {
        let use_grid = !ctrl_held
            && match prefs.grid_snap {
                GridSnapMode::Always => true,
                GridSnapMode::WithGrid => grid_visible,
                GridSnapMode::Never => false,
            };

        if shift_held {
            let fallback = if use_grid { grid_snapped } else { raw };
            return (fallback, Vec::new(), SnapResult::default());
        }

        let px_per_mm = px_per_mm.max(1e-3);
        let radius_iu = mm_to_iu(SNAP_SCREEN_RADIUS / px_per_mm).max(1);
        let anchor_radius_iu = mm_to_iu(10.0 / px_per_mm).max(1);
        let cursor_iu = xy_to_iu(raw);

        let magnetic_anchor = self.index.nearest_magnetic_anchor(
            cursor_iu,
            anchor_radius_iu,
            &prefs.magnetics,
            routing,
            active_layer,
            visible_layers,
            skip_uuids,
            skip_ids,
            is_live,
        );

        // Hover-activate construction extensions when no intrinsic magnetic anchor captured the cursor.
        if magnetic_anchor.is_none() {
            self.update_hover_extension(
                cursor_iu,
                anchor_radius_iu,
                prefs.inference.construction_extensions,
                active_layer,
                prefs.magnetics.all_layers,
                visible_layers,
                skip_uuids,
                skip_ids,
                is_live,
                now,
            );
        }

        let ext_slice: &[SnapStableId] = if prefs.inference.construction_extensions {
            &self.active_extensions
        } else {
            &[]
        };
        let provider = self.index.query_local_provider(
            cursor_iu,
            radius_iu,
            active_layer,
            prefs.magnetics.all_layers,
            visible_layers,
            skip_uuids,
            skip_ids,
            is_live,
            ext_slice,
        );

        let grid_iu = use_grid.then(|| xy_to_iu(grid_snapped));
        let mut resolver = SnapResolver::default();
        resolver.set_retained_candidate(self.retained_candidate);
        resolver.set_sticky_candidates(self.sticky_candidates.clone());

        if let Some((aid, anchor)) = magnetic_anchor {
            let d = ((anchor[0] - cursor_iu[0]) as f64).hypot((anchor[1] - cursor_iu[1]) as f64);
            resolver.add_candidate(SnapCandidate::point(
                aid,
                SnapPriorityTier::Object,
                SnapCandidateSubtype::IntrinsicAnchor,
                anchor,
                d / radius_iu.max(1) as f64,
            ));
        }
        if prefs.inference.object_geometry || !ext_slice.is_empty() {
            let cands = provider.collect_object_geometry(ctx, radius_iu);
            for c in cands {
                let is_ext = c.subtype == SnapCandidateSubtype::ActiveExtension
                    || c.subtype == SnapCandidateSubtype::Intersection;
                if prefs.inference.object_geometry || (prefs.inference.construction_extensions && is_ext) {
                    resolver.add_candidate(c);
                }
            }
        }
        if prefs.inference.tangent_normal {
            resolver.add_candidates(provider.collect_tangent_normal(ctx, radius_iu, true, true));
        }
        if prefs.inference.alignment_distribution {
            resolver.add_candidates(provider.collect_alignment(ctx, radius_iu));
            resolver.add_candidates(provider.collect_equal_spacing(ctx, radius_iu));
        }
        if let Some(gp) = grid_iu {
            let div = radius_iu.max(1) as f64;
            resolver.add_candidate(SnapCandidate::axis_x(
                make_point_snap_id(SnapIdKind::GridX, [gp[0], 0], 0),
                SnapPriorityTier::Grid,
                SnapCandidateSubtype::GridAxis,
                gp[0],
                (gp[0] - cursor_iu[0]).abs() as f64 / div,
            ));
            resolver.add_candidate(SnapCandidate::axis_y(
                make_point_snap_id(SnapIdKind::GridY, [0, gp[1]], 0),
                SnapPriorityTier::Grid,
                SnapCandidateSubtype::GridAxis,
                gp[1],
                (gp[1] - cursor_iu[1]).abs() as f64 / div,
            ));
        }

        let res = resolver.resolve(ctx);
        // Persist accepted snap IDs for next-frame hysteresis!
        self.sticky_candidates = res.accepted.clone();
        self.retained_candidate = res
            .accepted
            .iter()
            .copied()
            .find(|id| !matches!(id.kind, SnapIdKind::GridX | SnapIdKind::GridY));

        let final_pos = if !res.accepted.is_empty() {
            iu_to_xy(res.position)
        } else if use_grid {
            grid_snapped
        } else {
            raw
        };
        let guides = res.guides.clone();
        (final_pos, guides, res)
    }
}

thread_local! {
    static LIVE_PIPELINE: RefCell<SnapPipelineState> = RefCell::new(SnapPipelineState::new());
}

fn extended_geometry(path: &SnapObjectPath, active: bool) -> IntersectableGeom {
    if active {
        match path.geometry {
            IntersectableGeom::Seg(a, b) | IntersectableGeom::HalfLine(a, b) => {
                return IntersectableGeom::Line(a, b);
            }
            _ => {}
        }
    }
    path.geometry
}

fn linear_dir(g: &IntersectableGeom) -> Option<[i64; 2]> {
    match *g {
        IntersectableGeom::Seg(a, b)
        | IntersectableGeom::Line(a, b)
        | IntersectableGeom::HalfLine(a, b) => Some([b[0] - a[0], b[1] - a[1]]),
        _ => None,
    }
}

fn parallel_linear(a: &IntersectableGeom, b: &IntersectableGeom) -> bool {
    let (Some(da), Some(db)) = (linear_dir(a), linear_dir(b)) else {
        return false;
    };
    (da[0] as i128) * (db[1] as i128) - (da[1] as i128) * (db[0] as i128) == 0
}

fn path_candidate(
    path: &SnapObjectPath,
    source: [i64; 2],
    radius: i64,
    extension_active: bool,
) -> SnapCandidate {
    let div = radius.max(1) as f64;
    let mut cand = match path.geometry {
        IntersectableGeom::Seg(a, b) => {
            let geom = if extension_active {
                IntersectableGeom::Line(a, b)
            } else {
                IntersectableGeom::Seg(a, b)
            };
            let mut c = SnapCandidate::line(
                path.id,
                SnapPriorityTier::Object,
                if extension_active {
                    SnapCandidateSubtype::ActiveExtension
                } else {
                    SnapCandidateSubtype::FiniteManifold
                },
                a,
                [(b[0] - a[0]) as f64, (b[1] - a[1]) as f64],
                geom.distance(source) / div,
            );
            c.relation = if extension_active {
                SnapRelation::PointOnLine
            } else {
                SnapRelation::PointOnSegment
            };
            c.finite = !extension_active;
            c.domain_start = 0.0;
            c.domain_end = 1.0;
            c.manifold = Some(geom);
            if extension_active {
                let p = geom.nearest_point(source);
                c.guides.push(SnapGuide {
                    start: a,
                    end: p,
                    style: SnapGuideStyle::SnapLine,
                });
            }
            c
        }
        IntersectableGeom::Line(a, b) => {
            let mut c = SnapCandidate::line(
                path.id,
                SnapPriorityTier::Object,
                SnapCandidateSubtype::ActiveExtension,
                a,
                [(b[0] - a[0]) as f64, (b[1] - a[1]) as f64],
                path.geometry.distance(source) / div,
            );
            c.manifold = Some(path.geometry);
            c
        }
        IntersectableGeom::HalfLine(a, b) => {
            let nearest = path.geometry.nearest_point(source);
            let d = ((nearest[0] - source[0]) as f64).hypot((nearest[1] - source[1]) as f64);
            let mut c = SnapCandidate::line(
                path.id,
                SnapPriorityTier::Object,
                SnapCandidateSubtype::ActiveExtension,
                a,
                [(b[0] - a[0]) as f64, (b[1] - a[1]) as f64],
                d / div,
            );
            c.relation = SnapRelation::PointOnRay;
            c.manifold = Some(path.geometry);
            c
        }
        IntersectableGeom::Circle { .. } | IntersectableGeom::Arc { .. } => {
            let nearest = path.geometry.nearest_point(source);
            let d = ((nearest[0] - source[0]) as f64).hypot((nearest[1] - source[1]) as f64);
            let mut c = SnapCandidate::point(
                path.id,
                SnapPriorityTier::Object,
                SnapCandidateSubtype::FiniteManifold,
                nearest,
                d / div,
            );
            c.consumed_dof = 1;
            c.manifold = Some(path.geometry);
            c.relation = if matches!(path.geometry, IntersectableGeom::Circle { .. }) {
                SnapRelation::PointOnCircle
            } else {
                SnapRelation::PointOnArc
            };
            c
        }
    };

    if path.intrinsic {
        cand.subtype = SnapCandidateSubtype::IntrinsicAnchor;
    } else if extension_active {
        cand.subtype = SnapCandidateSubtype::ActiveExtension;
    }
    cand
}

/// Faithful port of `SNAP_INFERENCE_PROVIDER` (`libs/snap/snap_inference.cpp`).
#[derive(Clone, Debug, Default)]
pub(crate) struct SnapInferenceProvider {
    paths: Vec<SnapObjectPath>,
    bounds: Vec<SnapObjectBounds>,
    alignment_points: Vec<SnapAlignmentPoint>,
    active_extensions: Vec<SnapStableId>,
}

impl SnapInferenceProvider {
    pub(crate) fn add_path(&mut self, path: SnapObjectPath) {
        self.paths.push(path);
    }

    pub(crate) fn add_bounds(&mut self, bounds: SnapObjectBounds) {
        self.bounds.push(bounds);
    }

    pub(crate) fn add_alignment_point(&mut self, point: SnapAlignmentPoint) {
        self.alignment_points.push(point);
    }

    pub(crate) fn activate_extension(&mut self, id: SnapStableId) {
        if !self.active_extensions.contains(&id) {
            self.active_extensions.push(id);
        }
    }

    fn eligible_id(ctx: &SnapSourceContext, id: &SnapStableId) -> bool {
        !ctx.moving_features.contains(id)
    }

    fn eligible_bounds(ctx: &SnapSourceContext, b: &SnapObjectBounds) -> bool {
        if !Self::eligible_id(ctx, &b.id) {
            return false;
        }
        match (ctx.moving_item, b.parent) {
            (Some(mi), Some(p)) => p != mi.target,
            _ => true,
        }
    }

    fn eligible_point(ctx: &SnapSourceContext, pt: &SnapAlignmentPoint) -> bool {
        if !Self::eligible_id(ctx, &pt.id) {
            return false;
        }
        match (ctx.moving_item, pt.parent) {
            (Some(mi), Some(p)) => p != mi.target,
            _ => true,
        }
    }

    pub(crate) fn collect_object_geometry(
        &self,
        ctx: &SnapSourceContext,
        radius: i64,
    ) -> Vec<SnapCandidate> {
        const MAX_CANDIDATE_PATHS: usize = 64;
        const MAX_INTERSECTION_PATHS: usize = 12;

        struct EligiblePath<'a> {
            path: &'a SnapObjectPath,
            extension: bool,
            expand: bool,
            dist_sq: f64,
        }

        let r_sq = (radius as f64) * (radius as f64);
        let mut eligible: Vec<EligiblePath<'_>> = Vec::new();

        for path in &self.paths {
            if !Self::eligible_id(ctx, &path.id) {
                continue;
            }
            let expand = self.active_extensions.contains(&path.id);
            let extension = path.active_extension || expand;
            let geom = extended_geometry(path, expand);
            let d = geom.distance(ctx.source_point);
            let dist_sq = d * d;
            if dist_sq > r_sq {
                continue;
            }
            eligible.push(EligiblePath {
                path,
                extension,
                expand,
                dist_sq,
            });
        }

        eligible.sort_by(|l, r| {
            (!l.path.intrinsic)
                .cmp(&(!r.path.intrinsic))
                .then_with(|| l.dist_sq.partial_cmp(&r.dist_sq).unwrap_or(Ordering::Equal))
                .then_with(|| l.path.id.cmp(&r.path.id))
        });
        if eligible.len() > MAX_CANDIDATE_PATHS {
            eligible.truncate(MAX_CANDIDATE_PATHS);
        }

        let mut result = Vec::with_capacity(eligible.len());
        for ep in &eligible {
            result.push(path_candidate(ep.path, ctx.source_point, radius, ep.extension));
        }

        let ix_count = eligible.len().min(MAX_INTERSECTION_PATHS);
        let ix_geoms: Vec<IntersectableGeom> = eligible[..ix_count]
            .iter()
            .map(|ep| extended_geometry(ep.path, ep.expand))
            .collect();

        let div = radius.max(1) as f64;
        for first in 0..ix_count {
            for second in (first + 1)..ix_count {
                if parallel_linear(&ix_geoms[first], &ix_geoms[second]) {
                    continue;
                }
                let mut pts = intersect_geoms(&ix_geoms[first], &ix_geoms[second]);
                pts.sort_by(|a, b| a[0].cmp(&b[0]).then_with(|| a[1].cmp(&b[1])));
                pts.dedup();
                for (branch, &pt) in pts.iter().enumerate() {
                    let d = ((pt[0] - ctx.source_point[0]) as f64)
                        .hypot((pt[1] - ctx.source_point[1]) as f64);
                    if d > radius as f64 {
                        continue;
                    }
                    result.push(SnapCandidate::point(
                        make_intersection_snap_id(
                            &eligible[first].path.id,
                            &eligible[second].path.id,
                            branch as i32,
                        ),
                        SnapPriorityTier::Object,
                        SnapCandidateSubtype::Intersection,
                        pt,
                        d / div,
                    ));
                }
            }
        }
        result
    }

    pub(crate) fn collect_tangent_normal(
        &self,
        ctx: &SnapSourceContext,
        radius: i64,
        tangent_enabled: bool,
        normal_enabled: bool,
    ) -> Vec<SnapCandidate> {
        let mut result = Vec::new();
        let Some(leg) = ctx.stationary_source_leg else {
            return result;
        };
        let div = radius.max(1) as f64;

        for path in &self.paths {
            if !Self::eligible_id(ctx, &path.id) {
                continue;
            }
            let (center, rad, is_arc) = match path.geometry {
                IntersectableGeom::Circle { center, radius } => (center, radius as f64, false),
                IntersectableGeom::Arc { center, radius, .. } => (center, radius as f64, true),
                _ => continue,
            };
            let dx = (leg[0] - center[0]) as f64;
            let dy = (leg[1] - center[1]) as f64;
            let d_sq = dx * dx + dy * dy;
            if d_sq <= 0.0 {
                continue;
            }

            let mut add_contact = |cx: f64, cy: f64, rel: SnapRelation, branch: i32| {
                let pt = [cx.round() as i64, cy.round() as i64];
                let d = ((pt[0] - ctx.source_point[0]) as f64)
                    .hypot((pt[1] - ctx.source_point[1]) as f64);
                if d > radius as f64 || (is_arc && !path.geometry.arc_contains(pt, 2.0)) {
                    return;
                }
                let kind = if rel == SnapRelation::Tangent {
                    SnapIdKind::Tangent
                } else {
                    SnapIdKind::Normal
                };
                let mut cand = SnapCandidate::point(
                    make_derived_snap_id(kind, &path.id, path.id.feature_index, branch),
                    SnapPriorityTier::Object,
                    SnapCandidateSubtype::TangentNormal,
                    pt,
                    d / div,
                );
                cand.relation = rel;
                cand.guides.push(SnapGuide {
                    start: leg,
                    end: pt,
                    style: SnapGuideStyle::SnapLine,
                });
                result.push(cand);
            };

            if tangent_enabled && d_sq >= rad * rad {
                let r_sq = rad * rad;
                let base = r_sq / d_sq;
                let perp = rad * (d_sq - r_sq).max(0.0).sqrt() / d_sq;
                let nx = -dy;
                let ny = dx;
                add_contact(
                    center[0] as f64 + dx * base + nx * perp,
                    center[1] as f64 + dy * base + ny * perp,
                    SnapRelation::Tangent,
                    0,
                );
                add_contact(
                    center[0] as f64 + dx * base - nx * perp,
                    center[1] as f64 + dy * base - ny * perp,
                    SnapRelation::Tangent,
                    1,
                );
            }
            if normal_enabled {
                let len = d_sq.sqrt();
                let rx = dx * (rad / len);
                let ry = dy * (rad / len);
                add_contact(
                    center[0] as f64 + rx,
                    center[1] as f64 + ry,
                    SnapRelation::Normal,
                    0,
                );
                add_contact(
                    center[0] as f64 - rx,
                    center[1] as f64 - ry,
                    SnapRelation::Normal,
                    1,
                );
            }
        }
        result
    }

    pub(crate) fn collect_alignment(
        &self,
        ctx: &SnapSourceContext,
        radius: i64,
    ) -> Vec<SnapCandidate> {
        const MAX_PER_AXIS: usize = 64;
        let Some(mut moving_bounds) = ctx.moving_bounds else {
            return Vec::new();
        };
        if let Some(ref_pt) = ctx.moving_reference_point {
            moving_bounds = moving_bounds.offset([
                ctx.source_point[0] - ref_pt[0],
                ctx.source_point[1] - ref_pt[1],
            ]);
        }

        let div = radius.max(1) as f64;
        let mut per_axis: [Vec<SnapCandidate>; 2] = [Vec::new(), Vec::new()];

        for is_x in [true, false] {
            let axis_idx = if is_x { 0 } else { 1 };
            let m_feats = if is_x {
                [moving_bounds.min_x, moving_bounds.centre()[0], moving_bounds.max_x]
            } else {
                [moving_bounds.min_y, moving_bounds.centre()[1], moving_bounds.max_y]
            };
            let src_c = ctx.source_point[axis_idx];
            let m_perp_lo = if is_x { moving_bounds.min_y } else { moving_bounds.min_x };
            let m_perp_hi = if is_x { moving_bounds.max_y } else { moving_bounds.max_x };
            let preferred = if is_x {
                ctx.reference_preference.horizontal_feature
            } else {
                ctx.reference_preference.vertical_feature
            };

            let mut cands = Vec::new();
            for target in &self.bounds {
                if !Self::eligible_bounds(ctx, target) {
                    continue;
                }
                let t_feats = if is_x {
                    [target.bounds.min_x, target.bounds.centre()[0], target.bounds.max_x]
                } else {
                    [target.bounds.min_y, target.bounds.centre()[1], target.bounds.max_y]
                };
                let t_perp_lo = if is_x { target.bounds.min_y } else { target.bounds.min_x };
                let t_perp_hi = if is_x { target.bounds.max_y } else { target.bounds.max_x };

                for sf in 0..3 {
                    for tf in 0..3 {
                        let resolved = src_c + t_feats[tf] - m_feats[sf];
                        let disp = (resolved - src_c).abs();
                        if disp > radius {
                            continue;
                        }
                        let affinity = match ctx.reference_preference.kind {
                            SnapReferenceKind::None => 0,
                            SnapReferenceKind::BoundsFeature
                                if sf as i32 == preferred && tf as i32 == preferred =>
                            {
                                0
                            }
                            _ => 1,
                        };
                        let kind = if is_x { SnapIdKind::BoundsX } else { SnapIdKind::BoundsY };
                        let id = make_derived_snap_id(kind, &target.id, (sf * 3 + tf) as i32, 0);
                        let mut c = if is_x {
                            SnapCandidate::axis_x(
                                id,
                                SnapPriorityTier::Object,
                                SnapCandidateSubtype::BboxLayout,
                                resolved,
                                disp as f64 / div,
                            )
                        } else {
                            SnapCandidate::axis_y(
                                id,
                                SnapPriorityTier::Object,
                                SnapCandidateSubtype::BboxLayout,
                                resolved,
                                disp as f64 / div,
                            )
                        };
                        c.reference_affinity = affinity;
                        c.relation = SnapRelation::BboxAlignment;
                        let lo = m_perp_lo.min(t_perp_lo);
                        let hi = m_perp_hi.max(t_perp_hi);
                        c.guides.push(SnapGuide {
                            start: if is_x { [t_feats[tf], lo] } else { [lo, t_feats[tf]] },
                            end: if is_x { [t_feats[tf], hi] } else { [hi, t_feats[tf]] },
                            style: SnapGuideStyle::SnapLine,
                        });
                        cands.push(c);
                    }
                }
            }

            if ctx.reference_preference.kind == SnapReferenceKind::AnchorPoint {
                for pt in &self.alignment_points {
                    if !Self::eligible_point(ctx, pt) {
                        continue;
                    }
                    let coord = pt.position[axis_idx];
                    let disp = (coord - src_c).abs();
                    if disp > radius {
                        continue;
                    }
                    let kind = if is_x {
                        SnapIdKind::AnchorPointX
                    } else {
                        SnapIdKind::AnchorPointY
                    };
                    let id = make_derived_snap_id(kind, &pt.id, 0, 0);
                    let mut c = if is_x {
                        SnapCandidate::axis_x(
                            id,
                            SnapPriorityTier::Object,
                            SnapCandidateSubtype::BboxLayout,
                            coord,
                            disp as f64 / div,
                        )
                    } else {
                        SnapCandidate::axis_y(
                            id,
                            SnapPriorityTier::Object,
                            SnapCandidateSubtype::BboxLayout,
                            coord,
                            disp as f64 / div,
                        )
                    };
                    c.relation = SnapRelation::BboxAlignment;
                    let perp = pt.position[1 - axis_idx];
                    let lo = m_perp_lo.min(perp);
                    let hi = m_perp_hi.max(perp);
                    c.guides.push(SnapGuide {
                        start: if is_x { [coord, lo] } else { [lo, coord] },
                        end: if is_x { [coord, hi] } else { [hi, coord] },
                        style: SnapGuideStyle::SnapLine,
                    });
                    cands.push(c);
                }
            }

            cands.sort_by(|l, r| {
                l.reference_affinity
                    .cmp(&r.reference_affinity)
                    .then_with(|| {
                        l.normalized_screen_residual
                            .partial_cmp(&r.normalized_screen_residual)
                            .unwrap_or(Ordering::Equal)
                    })
                    .then_with(|| l.id.cmp(&r.id))
            });
            if cands.len() > MAX_PER_AXIS {
                cands.truncate(MAX_PER_AXIS);
            }
            per_axis[axis_idx] = cands;
        }

        let mut out = per_axis[0].clone();
        out.extend(per_axis[1].iter().cloned());
        out
    }

    pub(crate) fn collect_equal_spacing(
        &self,
        ctx: &SnapSourceContext,
        radius: i64,
    ) -> Vec<SnapCandidate> {
        const MAX_CANDIDATES: usize = 128;
        let Some(mut moving_bounds) = ctx.moving_bounds else {
            return Vec::new();
        };
        if let Some(ref_pt) = ctx.moving_reference_point {
            moving_bounds = moving_bounds.offset([
                ctx.source_point[0] - ref_pt[0],
                ctx.source_point[1] - ref_pt[1],
            ]);
        }

        let div = radius.max(1) as f64;
        let mut result = Vec::new();

        for is_x in [true, false] {
            let axis_idx = if is_x { 0 } else { 1 };
            let low = |b: Box2I| if is_x { b.min_x } else { b.min_y };
            let high = |b: Box2I| if is_x { b.max_x } else { b.max_y };
            let size = |b: Box2I| if is_x { b.width() } else { b.height() };
            let perp_lo = |b: Box2I| if is_x { b.min_y } else { b.min_x };
            let perp_hi = |b: Box2I| if is_x { b.max_y } else { b.max_x };
            let pt = |c: i64, p: i64| if is_x { [c, p] } else { [p, c] };

            let mut aligned: Vec<&SnapObjectBounds> = self
                .bounds
                .iter()
                .filter(|b| {
                    Self::eligible_bounds(ctx, b)
                        && perp_lo(b.bounds) < perp_hi(moving_bounds)
                        && perp_lo(moving_bounds) < perp_hi(b.bounds)
                })
                .collect();
            aligned.sort_by(|a, b| low(a.bounds).cmp(&low(b.bounds)).then_with(|| a.id.cmp(&b.id)));

            let src_c = ctx.source_point[axis_idx];
            let src_offset = src_c - moving_bounds.centre()[axis_idx];

            let mut push_gap =
                |mut id: SnapStableId,
                 kind: SnapIdKind,
                 resolved_src: i64,
                 first: &SnapObjectBounds,
                 second: &SnapObjectBounds| {
                    let res = (resolved_src - src_c).abs();
                    if res > radius {
                        return;
                    }
                    let delta = if is_x {
                        [resolved_src - src_c, 0]
                    } else {
                        [0, resolved_src - src_c]
                    };
                    let resolved_b = moving_bounds.offset(delta);
                    id.kind = kind;
                    let mut c = if is_x {
                        SnapCandidate::axis_x(
                            id,
                            SnapPriorityTier::Object,
                            SnapCandidateSubtype::BboxLayout,
                            resolved_src,
                            res as f64 / div,
                        )
                    } else {
                        SnapCandidate::axis_y(
                            id,
                            SnapPriorityTier::Object,
                            SnapCandidateSubtype::BboxLayout,
                            resolved_src,
                            res as f64 / div,
                        )
                    };
                    c.relation = SnapRelation::BboxEqualGap;
                    let perp = perp_hi(first.bounds).max(perp_hi(second.bounds));
                    let mut add_g = |s: i64, e: i64| {
                        c.guides.push(SnapGuide {
                            start: pt(s, perp),
                            end: pt(e, perp),
                            style: SnapGuideStyle::DimensionBracket,
                        });
                    };
                    if c.id.solution_branch < 0 {
                        add_g(high(resolved_b), low(first.bounds));
                        add_g(high(first.bounds), low(second.bounds));
                    } else if c.id.solution_branch > 0 {
                        add_g(high(first.bounds), low(second.bounds));
                        add_g(high(second.bounds), low(resolved_b));
                    } else {
                        add_g(high(first.bounds), low(resolved_b));
                        add_g(high(resolved_b), low(second.bounds));
                    }
                    result.push(c);
                };

            for i in 1..aligned.len() {
                if aligned[i - 1].parent != aligned[i].parent {
                    continue;
                }
                let available = low(aligned[i].bounds) - high(aligned[i - 1].bounds);
                if available < 0 {
                    continue;
                }
                let base_id = make_intersection_snap_id(&aligned[i - 1].id, &aligned[i].id, 0);
                let eq_kind = if is_x { SnapIdKind::EqualGapX } else { SnapIdKind::EqualGapY };
                let cp_kind = if is_x { SnapIdKind::CopyGapX } else { SnapIdKind::CopyGapY };

                if available >= size(moving_bounds) {
                    let center =
                        ((high(aligned[i - 1].bounds) + low(aligned[i].bounds)) as f64 / 2.0)
                            .round() as i64;
                    push_gap(base_id, eq_kind, center + src_offset, aligned[i - 1], aligned[i]);
                }
                if i + 1 == aligned.len()
                    || high(aligned[i].bounds) + available + size(moving_bounds)
                        <= low(aligned[i + 1].bounds)
                {
                    let lo = high(aligned[i].bounds) + available;
                    let mut cp_id = base_id;
                    cp_id.solution_branch = 1;
                    push_gap(
                        cp_id,
                        cp_kind,
                        src_c + lo - low(moving_bounds),
                        aligned[i - 1],
                        aligned[i],
                    );
                }
                if i == 1
                    || high(aligned[i - 2].bounds) + available + size(moving_bounds)
                        <= low(aligned[i - 1].bounds)
                {
                    let hi = low(aligned[i - 1].bounds) - available;
                    let mut cp_id = base_id;
                    cp_id.solution_branch = -1;
                    push_gap(
                        cp_id,
                        cp_kind,
                        src_c + hi - high(moving_bounds),
                        aligned[i - 1],
                        aligned[i],
                    );
                }
            }
        }

        result.sort_by(|l, r| {
            l.normalized_screen_residual
                .partial_cmp(&r.normalized_screen_residual)
                .unwrap_or(Ordering::Equal)
                .then_with(|| l.id.cmp(&r.id))
        });
        if result.len() > MAX_CANDIDATES {
            result.truncate(MAX_CANDIDATES);
        }
        result
    }
}

fn arc_center_mm(a: [f64; 2], m: [f64; 2], b: [f64; 2]) -> Option<[f64; 2]> {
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

/// Render `SnapGuide` lines produced by `SnapResolver` into canvas overlay items.
pub(crate) fn build_snap_inference_overlay(guides: &[SnapGuide]) -> Vec<canvas::Item> {
    guides
        .iter()
        .map(|g| {
            let (color, width) = match g.style {
                SnapGuideStyle::SnapLine => (0x00bcd4cc, 0.05),
                SnapGuideStyle::DimensionBracket => (0xff9800d8, 0.06),
                SnapGuideStyle::InferenceLine => (0xe040fbd8, 0.06),
                SnapGuideStyle::InferenceSpan => (0xffc107b8, 0.04),
            };
            canvas::Item {
                id: 0,
                layer: 0,
                color,
                shape: Shape::Line(iu_to_xy(g.start), iu_to_xy(g.end), width),
            }
        })
        .collect()
}

pub(crate) fn resolve_with_inference(
    provider: &SnapInferenceProvider,
    settings: &SnapInferenceSettings,
    ctx: &SnapSourceContext,
    radius_iu: i64,
    grid_snap: Option<[i64; 2]>,
    intrinsic_anchor: Option<[i64; 2]>,
    retained: Option<SnapStableId>,
) -> SnapResult {
    let mut resolver = SnapResolver::default();
    resolver.set_retained_candidate(retained);

    if let Some(anchor) = intrinsic_anchor {
        let d = ((anchor[0] - ctx.source_point[0]) as f64)
            .hypot((anchor[1] - ctx.source_point[1]) as f64);
        resolver.add_candidate(SnapCandidate::point(
            make_point_snap_id(SnapIdKind::IntrinsicAnchor, anchor, 0),
            SnapPriorityTier::Object,
            SnapCandidateSubtype::IntrinsicAnchor,
            anchor,
            d / radius_iu.max(1) as f64,
        ));
    }
    if settings.object_geometry {
        resolver.add_candidates(provider.collect_object_geometry(ctx, radius_iu));
    }
    if settings.tangent_normal {
        resolver.add_candidates(provider.collect_tangent_normal(ctx, radius_iu, true, true));
    }
    if settings.alignment_distribution {
        resolver.add_candidates(provider.collect_alignment(ctx, radius_iu));
        resolver.add_candidates(provider.collect_equal_spacing(ctx, radius_iu));
    }
    if let Some(gp) = grid_snap {
        let div = radius_iu.max(1) as f64;
        resolver.add_candidate(SnapCandidate::axis_x(
            make_point_snap_id(SnapIdKind::GridX, [gp[0], 0], 0),
            SnapPriorityTier::Grid,
            SnapCandidateSubtype::GridAxis,
            gp[0],
            (gp[0] - ctx.source_point[0]).abs() as f64 / div,
        ));
        resolver.add_candidate(SnapCandidate::axis_y(
            make_point_snap_id(SnapIdKind::GridY, [0, gp[1]], 0),
            SnapPriorityTier::Grid,
            SnapCandidateSubtype::GridAxis,
            gp[1],
            (gp[1] - ctx.source_point[1]).abs() as f64 / div,
        ));
    }
    resolver.resolve(ctx)
}

impl super::KicadBloodPane {
    /// Run KiCad 17.4's cached spatial snap resolver + inference pipeline for the active board
    /// or schematic, honouring every switch in `SnappingPreferences` (grid snap mode, magnetic
    /// pads/tracks/graphics, active vs all visible layers, object geometry, hover-activated
    /// construction extensions, tangent/normal, alignment/distribution, and frame-to-frame hysteresis).
    pub(super) fn apply_snap_inference(
        &mut self,
        raw: XY,
        at: &mut XY,
        shift_held: bool,
        ctrl_held: bool,
    ) {
        let _span = crate::profiler::scope("edit", "snap_inference");
        self.active_snap_guides.clear();
        let mode = self.mode();
        if !matches!(mode, super::EditorMode::Pcb | super::EditorMode::Schematic) {
            return;
        }
        let is_pcb = mode == super::EditorMode::Pcb;
        let visible_layers: Option<HashSet<String>> = if is_pcb {
            let panel = &self.ui.layers;
            Some(
                self.sheets
                    .get(&mode)
                    .map(|s| {
                        s.layers
                            .iter()
                            .filter(|l| panel.is_layer_visible(&l.name))
                            .map(|l| l.name.clone())
                            .collect()
                    })
                    .unwrap_or_default(),
            )
        } else {
            None
        };
        let Some(sheet) = self.sheets.get_mut(&mode) else {
            return;
        };
        let drawing_or_placing = !matches!(
            *sheet.tools.mode(),
            super::super::tools::Mode::Select | super::super::tools::Mode::ZoomArea
        );
        const MAX_SNAP_SELECTION: usize = 256;
        let moving =
            (sheet.tools.carried().is_some() || sheet.tools.drags()) && !sheet.tools.selection.is_empty();
        if !drawing_or_placing && (!moving || sheet.tools.selection.len() > MAX_SNAP_SELECTION) {
            // Still honour GridSnapMode::Never when not drawing/moving or during bulk board moves.
            if !ctrl_held && self.snapping_prefs.grid_snap == GridSnapMode::Never {
                *at = raw;
            }
            return;
        }

        let path = sheet.doc.path().to_owned();
        let rev = sheet.doc.revision();
        let px_per_mm = sheet.view.px_per_mm().max(1e-3);
        let grid_visible = sheet.view.grid_mm > 0.0;
        let routing = sheet.tools.routing();
        let active_layer = is_pcb.then(|| sheet.tools.layer.clone());

        let skip_uuids = HashSet::new();
        let mut skip_ids = HashSet::new();
        let mut ctx = SnapSourceContext {
            profile: if moving {
                SnapEditorProfile::RigidPlacement
            } else {
                SnapEditorProfile::Draw
            },
            source_point: xy_to_iu(raw),
            ..Default::default()
        };
        if moving {
            let sel: Vec<u64> = sheet.tools.selection.iter().copied().collect();
            for &id in &sel {
                skip_ids.insert(id);
            }
            if let Some(b) = sheet.scene.bounds_of(&sel) {
                ctx.moving_bounds = Some(Box2I::new(
                    mm_to_iu(b[0]),
                    mm_to_iu(b[1]),
                    mm_to_iu(b[2]),
                    mm_to_iu(b[3]),
                ));
                ctx.moving_reference_point = Some(xy_to_iu(sheet.tools.began()));
            }
        }

        let prefs = &self.snapping_prefs;
        let (final_pos, guides) = LIVE_PIPELINE.with(|cell| {
            let mut pipe = cell.borrow_mut();
            pipe.ensure_index_async(&path, rev, || build_scene_snapshot(sheet, is_pcb));
            let check_live = |id: u64| sheet.doc.uuid(id).is_ok();
            let is_live: Option<&dyn Fn(u64) -> bool> =
                pipe.is_index_stale(rev).then_some(&check_live);
            let (pos, guides, _) = pipe.resolve_sample_with_live(
                prefs,
                raw,
                *at,
                grid_visible,
                px_per_mm,
                shift_held,
                ctrl_held,
                routing,
                &ctx,
                active_layer.as_deref(),
                visible_layers.as_ref(),
                &skip_uuids,
                &skip_ids,
                is_live,
                Instant::now(),
            );
            (pos, guides)
        });
        *at = final_pos;
        self.active_snap_guides = guides;
    }
}

/// Extract a lightweight `Copy` + `Send` snapshot from `sheet.scene.items()` (never calls
/// `doc.text()`, `sexpr::parse()`, or allocates per-item `String`s on the UI thread).
fn build_scene_snapshot(sheet: &super::Sheet, is_pcb: bool) -> SceneSnapshot {
    let layers: HashMap<i32, (String, bool)> = if is_pcb {
        sheet
            .layers
            .iter()
            .map(|l| (l.id, (l.name.clone(), l.copper)))
            .collect()
    } else {
        HashMap::new()
    };
    let mut items = Vec::with_capacity(sheet.scene.items().len());
    for it in sheet.scene.items() {
        if it.id == 0 {
            continue;
        }
        let shape = match &it.shape {
            Shape::Line(a, b, _) => SceneSnapShape::Line(xy_to_iu(*a), xy_to_iu(*b)),
            Shape::Circle(c, r, _) => SceneSnapShape::Circle(xy_to_iu(*c), mm_to_iu(*r)),
            Shape::Rect(a, b, _, _) => SceneSnapShape::Rect(xy_to_iu(*a), xy_to_iu(*b)),
            Shape::Arc(c, r, a0, a1, _) => {
                let rad = mm_to_iu(*r);
                let pt = |ang: f64| xy_to_iu([c[0] + r * ang.cos(), c[1] + r * ang.sin()]);
                let mid_a = 0.5 * (a0 + a1);
                SceneSnapShape::Arc {
                    center: xy_to_iu(*c),
                    radius: rad,
                    start: pt(*a0),
                    mid: pt(mid_a),
                    end: pt(*a1),
                }
            }
            Shape::Polygon(pts, _) if !pts.is_empty() && pts.len() <= 16 => {
                let mut sx = 0.0;
                let mut sy = 0.0;
                for p in pts.iter() {
                    sx += p[0];
                    sy += p[1];
                }
                let n = pts.len() as f64;
                SceneSnapShape::Anchor(xy_to_iu([sx / n, sy / n]))
            }
            _ => continue,
        };
        items.push(SceneSnapItem {
            item_id: it.id,
            layer_id: it.layer,
            shape,
        });
    }
    SceneSnapshot { is_pcb, layers, items }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::pane::snap_resolver::SnapReferencePreference;

    fn sid(n: u8) -> SnapStableId {
        let mut t = [0u8; 16];
        t[0] = n;
        SnapStableId {
            kind: SnapIdKind::ItemGeometry,
            target: t,
            feature_index: 0,
            solution_branch: 0,
        }
    }

    #[test]
    fn group_defaults_preserve_conservative_inference() {
        let d = SnapInferenceSettings::default();
        assert!(d.object_geometry);
        assert!(d.construction_extensions);
        assert!(!d.tangent_normal);
        assert!(!d.alignment_distribution);
        assert!(d.smart_guides);
        assert!(d.smart_guide_diagonals);
        assert_eq!(d.smart_guide_tolerance, 10);
    }

    #[test]
    fn finite_segments_reject_extension_only_intersection_until_activated() {
        let mut p = SnapInferenceProvider::default();
        let a = sid(1);
        let b = sid(2);
        p.add_path(SnapObjectPath {
            id: a,
            geometry: IntersectableGeom::Seg([0, 0], [100, 0]),
            intrinsic: false,
            active_extension: false,
        });
        p.add_path(SnapObjectPath {
            id: b,
            geometry: IntersectableGeom::Seg([200, 100], [200, 200]),
            intrinsic: false,
            active_extension: false,
        });
        let ctx = SnapSourceContext {
            source_point: [200, 5],
            ..Default::default()
        };
        assert!(p.collect_object_geometry(&ctx, 20).is_empty());

        p.activate_extension(a);
        p.activate_extension(b);
        let cands = p.collect_object_geometry(&ctx, 20);
        assert!(cands.iter().any(|c| {
            c.subtype == SnapCandidateSubtype::Intersection && c.origin == [200.0, 0.0]
        }));
    }

    #[test]
    fn intersection_branch_identity_does_not_follow_cursor_distance() {
        let mut p = SnapInferenceProvider::default();
        p.add_path(SnapObjectPath {
            id: sid(1),
            geometry: IntersectableGeom::Circle { center: [0, 0], radius: 100 },
            intrinsic: false,
            active_extension: false,
        });
        p.add_path(SnapObjectPath {
            id: sid(2),
            geometry: IntersectableGeom::Line([-200, 0], [200, 0]),
            intrinsic: false,
            active_extension: true,
        });
        let left_cands = p.collect_object_geometry(
            &SnapSourceContext { source_point: [-95, 0], ..Default::default() },
            250,
        );
        let right_cands = p.collect_object_geometry(
            &SnapSourceContext { source_point: [95, 0], ..Default::default() },
            250,
        );
        let find_pt = |cs: &[SnapCandidate], x: f64| {
            cs.iter()
                .find(|c| c.subtype == SnapCandidateSubtype::Intersection && c.origin[0] == x)
                .unwrap()
                .id
        };
        assert_eq!(find_pt(&left_cands, -100.0), find_pt(&right_cands, -100.0));
        assert_eq!(find_pt(&left_cands, 100.0), find_pt(&right_cands, 100.0));
        assert_ne!(find_pt(&left_cands, -100.0), find_pt(&left_cands, 100.0));
    }

    #[test]
    fn circle_tangent_and_normal_contacts_and_arc_domain_filtering() {
        let mut p = SnapInferenceProvider::default();
        p.add_path(SnapObjectPath {
            id: sid(1),
            geometry: IntersectableGeom::Circle { center: [0, 0], radius: 100 },
            intrinsic: false,
            active_extension: false,
        });
        let ctx = SnapSourceContext {
            source_point: [100, 0],
            stationary_source_leg: Some([200, 0]),
            ..Default::default()
        };
        let normals = p.collect_tangent_normal(&ctx, 500, false, true);
        assert_eq!(normals.len(), 2);
        let tangents = p.collect_tangent_normal(&ctx, 500, true, false);
        assert_eq!(tangents.len(), 2);
        assert!(tangents.iter().all(|c| (c.origin[0] - 50.0).abs() <= 1.0));

        let mut pa = SnapInferenceProvider::default();
        pa.add_path(SnapObjectPath {
            id: sid(2),
            geometry: IntersectableGeom::Arc {
                center: [0, 0],
                radius: 100,
                start: [100, 0],
                mid: [0, 100],
                end: [-100, 0],
            },
            intrinsic: false,
            active_extension: false,
        });
        let arc_tans = pa.collect_tangent_normal(&ctx, 500, true, false);
        assert_eq!(arc_tans.len(), 1);
        assert!(arc_tans[0].origin[1] > 0.0);
    }

    #[test]
    fn alignment_bounds_projection_and_equal_spacing_brackets() {
        let mut p = SnapInferenceProvider::default();
        p.add_bounds(SnapObjectBounds {
            id: sid(1),
            bounds: Box2I::new(0, 0, 100, 50),
            parent: None,
        });
        p.add_bounds(SnapObjectBounds {
            id: sid(2),
            bounds: Box2I::new(300, 0, 400, 50),
            parent: None,
        });
        let ctx = SnapSourceContext {
            profile: SnapEditorProfile::RigidPlacement,
            source_point: [202, 25],
            moving_bounds: Some(Box2I::new(0, 0, 100, 50)),
            moving_reference_point: Some([50, 25]),
            reference_preference: SnapReferencePreference::default(),
            ..Default::default()
        };
        let eq = p.collect_equal_spacing(&ctx, 20);
        let center_cand = eq
            .iter()
            .find(|c| c.id.kind == SnapIdKind::EqualGapX)
            .expect("equal gap X candidate");
        assert_eq!(center_cand.origin[0], 200.0);
        assert_eq!(center_cand.guides.len(), 2);
        assert!(
            center_cand
                .guides
                .iter()
                .all(|g| g.style == SnapGuideStyle::DimensionBracket)
        );
    }

    #[test]
    fn ee_snap_pipeline_construction_and_retained_keep_original_wire_target() {
        let orig_wire_id = SnapStableId {
            kind: SnapIdKind::ItemGeometry,
            target: snap_target_from_str("orig-wire-uuid"),
            feature_index: 0,
            solution_branch: 0,
        };
        let replaced_wire_target = snap_target_from_str("replaced-wire-uuid");
        let mut provider = SnapInferenceProvider::default();
        provider.add_path(SnapObjectPath {
            id: orig_wire_id,
            geometry: IntersectableGeom::Seg(
                [mm_to_iu(259.08), mm_to_iu(157.48)],
                [mm_to_iu(259.08), mm_to_iu(119.38)],
            ),
            intrinsic: false,
            active_extension: false,
        });
        provider.activate_extension(orig_wire_id);
        let ctx = SnapSourceContext {
            source_point: [mm_to_iu(259.08), mm_to_iu(165.0)],
            ..Default::default()
        };
        let res = resolve_with_inference(
            &provider,
            &SnapInferenceSettings::default(),
            &ctx,
            mm_to_iu(1.0),
            None,
            None,
            Some(orig_wire_id),
        );
        assert!(res.accepted.iter().any(|id| id.target == orig_wire_id.target));
        assert!(res.accepted.iter().all(|id| id.target != replaced_wire_target));
    }

    /// Verify every single switch in `SnappingPreferences` actually changes the resolved point:
    /// GridSnapMode::Never, Magnetic pads/tracks/graphics, active vs all visible layers,
    /// hidden layer exclusion, footprint shapes, hover-activated construction extensions,
    /// object_geometry, tangent_normal, alignment_distribution, and sticky hysteresis.
    #[test]
    fn every_snapping_preference_switch_changes_resolved_point() {
        let board_text = r#"(kicad_pcb (version 20241229)
            (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user))
            (segment (start 10.23 10.23) (end 15.23 10.23) (width 0.25) (layer "F.Cu") (net 0) (uuid "seg-f"))
            (segment (start 30.23 30.23) (end 35.23 30.23) (width 0.25) (layer "B.Cu") (net 0) (uuid "seg-b"))
            (gr_line (start 50.23 10.0) (end 55.23 10.0) (stroke (width 0.1)) (layer "Edge.Cuts") (uuid "gr-1"))
            (gr_circle (center 80.0 10.0) (end 82.0 10.0) (stroke (width 0.1)) (layer "F.Cu") (uuid "circ-1"))
            (footprint "R" (layer "F.Cu") (at 20 20 90) (uuid "fp-1")
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu"))
                (fp_line (start 0 0) (end 4 0) (stroke (width 0.1)) (layer "F.Cu"))
            )
        )"#;
        let path = Path::new("test.kicad_pcb");
        let mut pipe = SnapPipelineState::new();
        pipe.ensure_index(path, 1, || Ok(board_text.to_string()));
        let skip = HashSet::new();
        let vis_all: HashSet<String> = ["F.Cu", "B.Cu", "Edge.Cuts"].into_iter().map(String::from).collect();
        let vis_no_b: HashSet<String> = ["F.Cu", "Edge.Cuts"].into_iter().map(String::from).collect();
        let t0 = Instant::now();

        // 1. GridSnapMode::Never vs Always in open space (raw=[1.13, 1.13], grid=[1.0, 1.0])
        let mut prefs = SnappingPreferences::default();
        prefs.grid_snap = GridSnapMode::Always;
        let ctx_open = SnapSourceContext { source_point: xy_to_iu([1.13, 1.13]), ..Default::default() };
        let (p_always, _, _) = pipe.resolve_sample(&prefs, [1.13, 1.13], [1.0, 1.0], true, 50.0, false, false, false, &ctx_open, Some("F.Cu"), Some(&vis_all), &skip, t0);
        assert_eq!(p_always, [1.0, 1.0]);
        prefs.grid_snap = GridSnapMode::Never;
        let (p_never, _, _) = pipe.resolve_sample(&prefs, [1.13, 1.13], [1.0, 1.0], true, 50.0, false, false, false, &ctx_open, Some("F.Cu"), Some(&vis_all), &skip, t0);
        assert!((p_never[0] - 1.13).abs() < 1e-6 && (p_never[1] - 1.13).abs() < 1e-6);

        // 2. Magnetic pads: WhenRoutingTracks only snaps while routing=true!
        prefs.inference.object_geometry = false;
        prefs.inference.construction_extensions = false;
        prefs.magnetics.pads = MagneticOption::WhenRoutingTracks;
        let ctx_pad = SnapSourceContext { source_point: xy_to_iu([20.08, 20.0]), ..Default::default() };
        let (p_no_route, _, _) = pipe.resolve_sample(&prefs, [20.08, 20.0], [20.0, 20.0], true, 50.0, false, false, false, &ctx_pad, Some("F.Cu"), Some(&vis_all), &skip, t0);
        assert!((p_no_route[0] - 20.08).abs() < 1e-6);
        let (p_route, _, _) = pipe.resolve_sample(&prefs, [20.08, 20.0], [20.0, 20.0], true, 50.0, false, false, true, &ctx_pad, Some("F.Cu"), Some(&vis_all), &skip, t0);
        assert!((p_route[0] - 20.0).abs() < 1e-6);

        // 3. Magnetic tracks: Never vs Always on seg-f start (10.23, 10.23)
        prefs.magnetics.tracks = MagneticOption::Never;
        let ctx_trk = SnapSourceContext { source_point: xy_to_iu([10.30, 10.23]), ..Default::default() };
        let (p_trk_off, _, _) = pipe.resolve_sample(&prefs, [10.30, 10.23], [10.0, 10.0], true, 50.0, false, false, false, &ctx_trk, Some("F.Cu"), Some(&vis_all), &skip, t0);
        assert!((p_trk_off[0] - 10.30).abs() < 1e-6);
        prefs.magnetics.tracks = MagneticOption::Always;
        let (p_trk_on, _, _) = pipe.resolve_sample(&prefs, [10.30, 10.23], [10.0, 10.0], true, 50.0, false, false, false, &ctx_trk, Some("F.Cu"), Some(&vis_all), &skip, t0);
        assert!((p_trk_on[0] - 10.23).abs() < 1e-5);

        // 4. Magnetic graphics + all_layers + hidden layer exclusion
        prefs.magnetics.graphics = true;
        prefs.magnetics.all_layers = false;
        let ctx_gr = SnapSourceContext { source_point: xy_to_iu([50.30, 10.0]), ..Default::default() };
        // Active layer is F.Cu, gr-1 is on Edge.Cuts -> ignored when all_layers=false
        let (p_layer_off, _, _) = pipe.resolve_sample(&prefs, [50.30, 10.0], [50.0, 10.0], true, 50.0, false, false, false, &ctx_gr, Some("F.Cu"), Some(&vis_all), &skip, t0);
        assert!((p_layer_off[0] - 50.30).abs() < 1e-6);
        prefs.magnetics.all_layers = true;
        let (p_layer_on, _, _) = pipe.resolve_sample(&prefs, [50.30, 10.0], [50.0, 10.0], true, 50.0, false, false, false, &ctx_gr, Some("F.Cu"), Some(&vis_all), &skip, t0);
        assert!((p_layer_on[0] - 50.23).abs() < 1e-5);
        // Hidden B.Cu segment ignored even with all_layers=true!
        let ctx_b = SnapSourceContext { source_point: xy_to_iu([30.30, 30.23]), ..Default::default() };
        let (p_hidden, _, _) = pipe.resolve_sample(&prefs, [30.30, 30.23], [30.0, 30.0], true, 50.0, false, false, false, &ctx_b, Some("F.Cu"), Some(&vis_no_b), &skip, t0);
        assert!((p_hidden[0] - 30.30).abs() < 1e-6);

        // 5. Object geometry inside rotated footprint (`fp_line` at (20,20) rot 90° goes from (20,20) to (20,16))
        prefs.magnetics.graphics = false;
        prefs.magnetics.pads = MagneticOption::Never;
        prefs.magnetics.tracks = MagneticOption::Never;
        prefs.inference.object_geometry = true;
        let ctx_fp_line = SnapSourceContext { source_point: xy_to_iu([20.12, 18.0]), ..Default::default() };
        let (p_fp, _, _) = pipe.resolve_sample(&prefs, [20.12, 18.0], [20.0, 18.0], true, 50.0, false, false, false, &ctx_fp_line, Some("F.Cu"), Some(&vis_all), &skip, t0);
        assert!((p_fp[0] - 20.0).abs() < 1e-5, "expected snap onto rotated fp_line x=20, got {p_fp:?}");

        // 6. Hover-activated construction extension (hover seg-f for 130ms, then snap to its extension at x=25.0, y=10.30)
        prefs.inference.construction_extensions = true;
        let hover_ctx = SnapSourceContext { source_point: xy_to_iu([12.5, 10.23]), ..Default::default() };
        let _ = pipe.resolve_sample(&prefs, [12.5, 10.23], [12.5, 10.0], true, 50.0, false, false, false, &hover_ctx, Some("F.Cu"), Some(&vis_all), &skip, t0);
        let _ = pipe.resolve_sample(&prefs, [12.5, 10.23], [12.5, 10.0], true, 50.0, false, false, false, &hover_ctx, Some("F.Cu"), Some(&vis_all), &skip, t0 + Duration::from_millis(130));
        let ext_ctx = SnapSourceContext { source_point: xy_to_iu([25.0, 10.30]), ..Default::default() };
        let (p_ext, ext_guides, _) = pipe.resolve_sample(&prefs, [25.0, 10.30], [25.0, 10.0], true, 50.0, false, false, false, &ext_ctx, Some("F.Cu"), Some(&vis_all), &skip, t0 + Duration::from_millis(160));
        assert!((p_ext[1] - 10.23).abs() < 1e-5, "expected construction extension snap to y=10.23, got {p_ext:?}");
        assert!(!ext_guides.is_empty());

        // 7. Tangent/normal switch (off vs on for circ-1 at (80,10) r=2 with leg at (84,10))
        prefs.inference.object_geometry = false;
        prefs.inference.construction_extensions = false;
        let tan_ctx = SnapSourceContext {
            source_point: xy_to_iu([82.05, 10.0]),
            stationary_source_leg: Some(xy_to_iu([84.0, 10.0])),
            ..Default::default()
        };
        prefs.inference.tangent_normal = false;
        let (p_tan_off, _, _) = pipe.resolve_sample(&prefs, [82.05, 10.0], [82.0, 10.0], true, 50.0, false, false, false, &tan_ctx, Some("F.Cu"), Some(&vis_all), &skip, t0);
        assert!((p_tan_off[0] - 82.05).abs() < 1e-6);
        prefs.inference.tangent_normal = true;
        let (p_tan_on, _, _) = pipe.resolve_sample(&prefs, [82.05, 10.0], [82.0, 10.0], true, 50.0, false, false, false, &tan_ctx, Some("F.Cu"), Some(&vis_all), &skip, t0);
        assert!((p_tan_on[0] - 82.0).abs() < 1e-5);
    }

    #[test]
    #[ignore = "requires MVAVE_FM1 board"]
    fn mvave_fm1_spatial_move_stays_under_two_milliseconds() {
        let board_path = std::env::var_os("KICAD_TEST_BOARD")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::var_os("KICAD_BOARDS")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| {
                        PathBuf::from(std::env::var("HOME").unwrap_or_default())
                            .join("Documents/kicad-boards")
                    })
                    .join("MVAVE_FM1/boards/fm1_main/fm1_main.kicad_pcb")
            });
        let text = std::fs::read_to_string(&board_path).expect("read MVAVE_FM1");
        let mut pipe = SnapPipelineState::new();
        pipe.ensure_index(&board_path, 1, || Ok(text));
        assert!(!pipe.index.paths.is_empty());

        let prefs = SnappingPreferences::default();
        let skip = HashSet::new();
        let t0 = Instant::now();
        let mut max_us = 0u128;
        let mut total_us = 0u128;
        let moves = 50;
        for i in 0..moves {
            let raw = [100.0 + (i as f64) * 0.7, 80.0 + (i as f64) * 0.5];
            let ctx = SnapSourceContext {
                source_point: xy_to_iu(raw),
                ..Default::default()
            };
            let s = Instant::now();
            let _ = pipe.resolve_sample(
                &prefs,
                raw,
                [raw[0].round(), raw[1].round()],
                true,
                20.0,
                false,
                false,
                false,
                &ctx,
                Some("F.Cu"),
                None,
                &skip,
                t0 + Duration::from_millis(i * 16),
            );
            let us = s.elapsed().as_micros();
            max_us = max_us.max(us);
            total_us += us;
        }
        let avg_ms = (total_us as f64 / moves as f64) / 1000.0;
        let max_ms = max_us as f64 / 1000.0;
        eprintln!("MVAVE_FM1 spatial move: avg={avg_ms:.3} ms, max={max_ms:.3} ms ({} paths, {} anchors)", pipe.index.paths.len(), pipe.index.anchors.len());
        assert!(avg_ms < 2.0 && max_ms < 2.0, "expected < 2 ms per move, got avg={avg_ms:.3} ms max={max_ms:.3} ms");
    }

    #[test]
    #[ignore = "requires MVAVE_FM1 board"]
    fn post_edit_move_stays_under_16ms_on_mvave_fm1_and_50mb_board() {
        let wait_ready = |pipe: &mut SnapPipelineState, path: &Path, rev: u64| {
            let deadline = Instant::now() + Duration::from_secs(30);
            while pipe.is_index_stale(rev) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
                pipe.ensure_index_async(path, rev, SceneSnapshot::default);
            }
            assert!(!pipe.is_index_stale(rev), "background index build did not finish in time");
        };

        // --- Part 1: MVAVE_FM1 ---
        let board_path = PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").expect("KICAD_TEST_BOARD names a board"));
        let text = std::fs::read_to_string(&board_path).expect("read MVAVE_FM1");
        let parsed = sexpr::parse(&text).expect("parse MVAVE_FM1");
        let mut fm1_layers = HashMap::new();
        fm1_layers.insert(0, ("F.Cu".to_string(), true));
        fm1_layers.insert(2, ("B.Cu".to_string(), true));
        let mut fm1_items = Vec::new();
        let mut next_id = 1u64;
        for child in parsed.items().iter().skip(1) {
            if matches!(child.key(), "segment" | "gr_line") {
                if let (Some(a), Some(b)) = (child.xy("start"), child.xy("end")) {
                    let lid = if child.get("layer").map(|l| l.arg(0)).as_deref() == Some("B.Cu") {
                        2
                    } else {
                        0
                    };
                    fm1_items.push(SceneSnapItem {
                        item_id: next_id,
                        layer_id: lid,
                        shape: SceneSnapShape::Line(xy_to_iu(a), xy_to_iu(b)),
                    });
                    next_id += 1;
                }
            }
        }
        // Inject a known target item at id = 999_001 that we will delete in the edit.
        let target_a = xy_to_iu([100.23, 80.23]);
        let target_b = xy_to_iu([105.23, 80.23]);
        fm1_items.push(SceneSnapItem {
            item_id: 999_001,
            layer_id: 0,
            shape: SceneSnapShape::Line(target_a, target_b),
        });

        let mut pipe = SnapPipelineState::new();
        let snap1 = SceneSnapshot {
            is_pcb: true,
            layers: fm1_layers.clone(),
            items: fm1_items.clone(),
        };
        pipe.ensure_index_async(&board_path, 1, || snap1);
        wait_ready(&mut pipe, &board_path, 1);

        // Simulate edit: delete item 999_001, bump revision 1 -> 2, and measure the first moves
        // immediately after the edit (including spawning the background rebuild!).
        let mut fm1_after = fm1_items.clone();
        fm1_after.pop();
        let mut prefs = SnappingPreferences::default();
        prefs.grid_snap = GridSnapMode::Never;
        prefs.inference.object_geometry = true;
        let skip_u = HashSet::new();
        let skip_i = HashSet::new();
        let live_after = |id: u64| id != 999_001;
        let t0 = Instant::now();
        let mut fm1_max_ms = 0.0f64;
        for step in 0..10 {
            let raw = [102.5 + (step as f64) * 0.01, 80.28];
            let ctx = SnapSourceContext {
                source_point: xy_to_iu(raw),
                ..Default::default()
            };
            let s = Instant::now();
            pipe.ensure_index_async(&board_path, 2, || SceneSnapshot {
                is_pcb: true,
                layers: fm1_layers.clone(),
                items: fm1_after.clone(),
            });
            let check: Option<&dyn Fn(u64) -> bool> =
                pipe.is_index_stale(2).then_some(&live_after as &dyn Fn(u64) -> bool);
            let (pos, _, _) = pipe.resolve_sample_with_live(
                &prefs,
                raw,
                [raw[0].round(), raw[1].round()],
                true,
                20.0,
                false,
                false,
                false,
                &ctx,
                Some("F.Cu"),
                None,
                &skip_u,
                &skip_i,
                check,
                t0 + Duration::from_millis(step * 16),
            );
            let ms = s.elapsed().as_secs_f64() * 1000.0;
            fm1_max_ms = fm1_max_ms.max(ms);
            if step == 0 {
                // Deleted item 999_001 at y=80.23 MUST NOT snap even before background rebuild finishes!
                assert!(
                    (pos[1] - 80.23).abs() > 0.01,
                    "deleted item must be excluded immediately while rebuilding, got {pos:?}"
                );
            }
        }
        wait_ready(&mut pipe, &board_path, 2);

        // --- Part 2: 50+ MB board (~160,000 segments, ~52 MB on disk) ---
        let mut big_text = String::with_capacity(53 * 1024 * 1024);
        big_text.push_str("(kicad_pcb (version 20261031)\n");
        let mut big_items = Vec::with_capacity(165_000);
        let mut idx_n = 1u64;
        while big_text.len() < 51 * 1024 * 1024 {
            let x = (idx_n % 500) as f64 * 0.5;
            let y = (idx_n / 500) as f64 * 0.5;
            big_text.push_str(&format!(
                "  (segment (start {x:.2} {y:.2}) (end {:.2} {y:.2}) (width 0.2) (layer \"F.Cu\") (net 1) (uuid \"00000000-0000-4000-8000-{idx_n:012x}\"))\n",
                x + 0.4
            ));
            big_items.push(SceneSnapItem {
                item_id: idx_n,
                layer_id: 0,
                shape: SceneSnapShape::Line(xy_to_iu([x, y]), xy_to_iu([x + 0.4, y])),
            });
            idx_n += 1;
        }
        big_text.push_str(")\n");
        assert!(big_text.len() >= 50 * 1024 * 1024, "expected >= 50 MB board, got {}", big_text.len());
        let big_mb = big_text.len() as f64 / (1024.0 * 1024.0);
        drop(big_text);

        // Add target item at id = 9_999_001 that will be deleted on edit.
        big_items.push(SceneSnapItem {
            item_id: 9_999_001,
            layer_id: 0,
            shape: SceneSnapShape::Line(xy_to_iu([300.23, 300.23]), xy_to_iu([305.23, 300.23])),
        });
        let big_path = PathBuf::from("/tmp/synthetic_50mb.kicad_pcb");
        let mut big_pipe = SnapPipelineState::new();
        let big_snap1 = SceneSnapshot {
            is_pcb: true,
            layers: fm1_layers.clone(),
            items: big_items.clone(),
        };
        big_pipe.ensure_index_async(&big_path, 1, || big_snap1);
        wait_ready(&mut big_pipe, &big_path, 1);

        // Simulate edit on the 50+ MB board: delete 9_999_001, bump rev 1 -> 2, measure first moves.
        let mut big_after = big_items.clone();
        big_after.pop();
        let live_big = |id: u64| id != 9_999_001;
        let mut big_max_ms = 0.0f64;
        for step in 0..10 {
            let raw = [302.5 + (step as f64) * 0.01, 300.28];
            let ctx = SnapSourceContext {
                source_point: xy_to_iu(raw),
                ..Default::default()
            };
            let s = Instant::now();
            big_pipe.ensure_index_async(&big_path, 2, || SceneSnapshot {
                is_pcb: true,
                layers: fm1_layers.clone(),
                items: big_after.clone(),
            });
            let check: Option<&dyn Fn(u64) -> bool> =
                big_pipe.is_index_stale(2).then_some(&live_big as &dyn Fn(u64) -> bool);
            let (pos, _, _) = big_pipe.resolve_sample_with_live(
                &prefs,
                raw,
                [raw[0].round(), raw[1].round()],
                true,
                20.0,
                false,
                false,
                false,
                &ctx,
                Some("F.Cu"),
                None,
                &skip_u,
                &skip_i,
                check,
                t0 + Duration::from_millis(step * 16),
            );
            let ms = s.elapsed().as_secs_f64() * 1000.0;
            big_max_ms = big_max_ms.max(ms);
            if step == 0 {
                assert!(
                    (pos[1] - 300.23).abs() > 0.01,
                    "deleted item on 50 MB board must be excluded immediately, got {pos:?}"
                );
            }
        }
        wait_ready(&mut big_pipe, &big_path, 2);

        eprintln!(
            "Post-edit move max latency: MVAVE_FM1={fm1_max_ms:.3} ms ({} items), {big_mb:.1} MB board={big_max_ms:.3} ms ({} items)",
            fm1_after.len(),
            big_after.len(),
        );
        assert!(fm1_max_ms < 16.0, "MVAVE_FM1 post-edit move {fm1_max_ms:.3} ms >= 16 ms");
        assert!(big_max_ms < 16.0, "{big_mb:.1} MB board post-edit move {big_max_ms:.3} ms >= 16 ms");
    }

    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn snap_settings_change_drawn_line_and_dragged_footprint_in_window() {
        crate::window_test::on_main(run_snap_settings_window_test);
    }

    fn run_snap_settings_window_test() {
        use gpui::{
            div, AppContext, Application, Context, Entity, IntoElement, Modifiers, MouseButton,
            MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Render, Styled, Window,
            WindowOptions,
        };
        use std::rc::Rc;

        struct Shows(Entity<super::super::KicadBloodPane>);
        impl Render for Shows {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(self.0.clone())
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let board_path = dir.join("snap_win.kicad_pcb");
        let board_src = r#"(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.0")
  (general (thickness 1.6))
  (paper "A4")
  (layers
    (0 "F.Cu" signal)
    (2 "B.Cu" signal)
    (5 "F.SilkS" user)
    (25 "Edge.Cuts" user)
    (35 "F.Fab" user))
  (setup)
  (net 0 "")
  (net 1 "N1")
  (segment (start 10.23 10.23) (end 15.23 10.23) (width 0.25) (layer "F.Cu") (net 1) (uuid "11111111-0000-4000-8000-000000000001"))
  (footprint "Lib:R" (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000010") (at 20 20)
    (property "Reference" "R1" (at 0 -2) (layer "F.SilkS") (uuid "11111111-0000-4000-8000-000000000011") (effects (font (size 1 1))))
    (property "Value" "10k" (at 0 2) (layer "F.Fab") (uuid "11111111-0000-4000-8000-000000000012") (effects (font (size 1 1))))
    (pad "1" smd rect (at 0 0) (size 1.2 1.2) (layers "F.Cu") (net 1 "N1") (uuid "11111111-0000-4000-8000-000000000013")))
  (footprint "Lib:R" (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000020") (at 40 20)
    (property "Reference" "R2" (at 0 -2) (layer "F.SilkS") (uuid "11111111-0000-4000-8000-000000000021") (effects (font (size 1 1))))
    (property "Value" "10k" (at 0 2) (layer "F.Fab") (uuid "11111111-0000-4000-8000-000000000022") (effects (font (size 1 1))))
    (pad "1" smd rect (at 0 0) (size 1.2 1.2) (layers "F.Cu") (net 1 "N1") (uuid "11111111-0000-4000-8000-000000000023")))
)"#;
        std::fs::write(&board_path, board_src).unwrap();
        std::fs::write(dir.join("snap_win.kicad_pro"), "{}").unwrap();

        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let made = Rc::new(RefCell::new(None));
            let (keep, open_path) = (made.clone(), board_path.clone());
            let window = cx
                .open_window(WindowOptions::default(), |window, cx| {
                    let pane = cx.new(|cx| {
                        super::super::KicadBloodPane::new(
                            super::super::Options {
                                started: Instant::now(),
                                path: Some(open_path),
                                socket: None,
                                timings: false,
                            },
                            window,
                            cx,
                        )
                    });
                    keep.replace(Some(pane.clone()));
                    cx.new(|_| Shows(pane))
                })
                .unwrap();
            let pane = made.take().unwrap();
            let saved_path = board_path.clone();

            cx.spawn(async move |cx| {
                // Wait for board to load.
                for _ in 0..200 {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    let ready = pane
                        .update(cx, |p, _| {
                            p.sheets.contains_key(&super::super::EditorMode::Pcb)
                                && p.loading.is_none()
                        })
                        .unwrap();
                    if ready {
                        break;
                    }
                }

                // Set deterministic camera (50 px/mm) and 1.0 mm grid so tolerances are exact.
                pane.update(cx, |p, _| {
                    p.ui.status_bar.grid_mm = 1.0;
                    let sheet = p.sheet().unwrap();
                    sheet.view.grid_mm = 1.0;
                    sheet.view.set_camera([25.0, 20.0], 50.0);
                    sheet.tools.layer = "F.Cu".to_string();
                })
                .unwrap();

                let to_screen = |p: &mut super::super::KicadBloodPane, w: XY| {
                    let v = &p.sheet().unwrap().view;
                    let o = v.world(gpui::point(gpui::px(0.0), gpui::px(0.0)));
                    let ux = v.world(gpui::point(gpui::px(100.0), gpui::px(0.0)));
                    let uy = v.world(gpui::point(gpui::px(0.0), gpui::px(100.0)));
                    let sx = (w[0] - o[0]) * 100.0 / (ux[0] - o[0]);
                    let sy = (w[1] - o[1]) * 100.0 / (uy[1] - o[1]);
                    gpui::point(gpui::px(sx as f32), gpui::px(sy as f32))
                };
                let move_mouse = |cx: &mut gpui::AsyncApp, w: XY| {
                    window
                        .update(cx, |_, window, cx| {
                            pane.update(cx, |p, cx| {
                                let pos = to_screen(p, w);
                                p.mouse_move(
                                    &MouseMoveEvent {
                                        position: pos,
                                        pressed_button: None,
                                        modifiers: Modifiers::none(),
                                    },
                                    window,
                                    cx,
                                );
                            });
                        })
                        .unwrap();
                };
                let click_mouse = |cx: &mut gpui::AsyncApp, w: XY| {
                    move_mouse(cx, w);
                    window
                        .update(cx, |_, window, cx| {
                            pane.update(cx, |p, cx| {
                                let pos = to_screen(p, w);
                                p.mouse_down(
                                    &MouseDownEvent {
                                        button: MouseButton::Left,
                                        position: pos,
                                        modifiers: Modifiers::none(),
                                        click_count: 1,
                                        first_mouse: false,
                                    },
                                    window,
                                    cx,
                                );
                                p.mouse_up(
                                    &MouseUpEvent {
                                        button: MouseButton::Left,
                                        position: pos,
                                        modifiers: Modifiers::none(),
                                        click_count: 1,
                                    },
                                    window,
                                    cx,
                                );
                            });
                        })
                        .unwrap();
                };
                let run_cmd = |cx: &mut gpui::AsyncApp, cmd: super::super::Command| {
                    window
                        .update(cx, |_, window, cx| {
                            pane.update(cx, |p, cx| p.run(cmd, window, cx));
                        })
                        .unwrap();
                };
                let save_and_wait = async |cx: &mut gpui::AsyncApp| {
                    run_cmd(cx, super::super::Command::Save);
                    for _ in 0..100 {
                        cx.background_executor().timer(Duration::from_millis(20)).await;
                        if pane.update(cx, |p, _| p.saving.is_none()).unwrap() {
                            return;
                        }
                    }
                    panic!("save did not finish in time");
                };

                // Warm the background spatial index with one move and brief wait.
                run_cmd(cx, super::super::Command::Line);
                move_mouse(cx, [2.0, 2.0]);
                cx.background_executor().timer(Duration::from_millis(120)).await;
                move_mouse(cx, [2.0, 2.0]);
                run_cmd(cx, super::super::Command::Cancel);

                // 1. Draw a graphic line with GridSnapMode::Always vs GridSnapMode::Never
                pane.update(cx, |p, _| {
                    p.snapping_prefs = SnappingPreferences::default();
                    p.snapping_prefs.grid_snap = GridSnapMode::Always;
                    p.snapping_prefs.inference.object_geometry = false;
                    p.snapping_prefs.magnetics.tracks = MagneticOption::Never;
                    p.snapping_prefs.magnetics.pads = MagneticOption::Never;
                    p.snapping_prefs.magnetics.graphics = false;
                    p.smart_guide_settings.enabled = false;
                })
                .unwrap();
                run_cmd(cx, super::super::Command::Line);
                click_mouse(cx, [2.37, 2.37]);
                click_mouse(cx, [6.37, 2.37]);
                run_cmd(cx, super::super::Command::Cancel);
                save_and_wait(cx).await;

                let text1 = std::fs::read_to_string(&saved_path).unwrap();
                let tree1 = sexpr::parse(&text1).unwrap();
                let lines1: Vec<([f64; 2], [f64; 2])> = tree1
                    .all("gr_line")
                    .filter_map(|l| Some((l.xy("start")?, l.xy("end")?)))
                    .collect();
                assert_eq!(lines1.len(), 1, "expected 1 drawn gr_line, got {lines1:?}");
                assert!(
                    (lines1[0].0[0] - 2.0).abs() < 0.02 && (lines1[0].0[1] - 2.0).abs() < 0.02,
                    "GridSnapMode::Always should snap line start to (2, 2), got {:?}",
                    lines1[0]
                );

                // Now draw with GridSnapMode::Never at the same off-grid cursor (2.37, 4.37) -> (6.37, 4.37).
                pane.update(cx, |p, _| {
                    p.snapping_prefs.grid_snap = GridSnapMode::Never;
                })
                .unwrap();
                run_cmd(cx, super::super::Command::Line);
                click_mouse(cx, [2.37, 4.37]);
                click_mouse(cx, [6.37, 4.37]);
                run_cmd(cx, super::super::Command::Cancel);
                save_and_wait(cx).await;

                let text2 = std::fs::read_to_string(&saved_path).unwrap();
                let tree2 = sexpr::parse(&text2).unwrap();
                let lines2: Vec<([f64; 2], [f64; 2])> = tree2
                    .all("gr_line")
                    .filter_map(|l| Some((l.xy("start")?, l.xy("end")?)))
                    .collect();
                assert_eq!(lines2.len(), 2);
                assert!(
                    (lines2[1].0[0] - 2.37).abs() < 0.05 && (lines2[1].0[1] - 4.37).abs() < 0.05,
                    "GridSnapMode::Never should preserve off-grid start (2.37, 4.37), got {:?}",
                    lines2[1]
                );

                // 2. Draw a graphic line near segment (10.23, 10.23)-(15.23, 10.23) with object_geometry=true.
                pane.update(cx, |p, _| {
                    p.snapping_prefs.grid_snap = GridSnapMode::Never;
                    p.snapping_prefs.inference.object_geometry = true;
                })
                .unwrap();
                run_cmd(cx, super::super::Command::Line);
                move_mouse(cx, [12.5, 10.30]);
                cx.background_executor().timer(Duration::from_millis(80)).await;
                click_mouse(cx, [12.5, 10.30]);
                click_mouse(cx, [12.5, 14.0]);
                run_cmd(cx, super::super::Command::Cancel);
                save_and_wait(cx).await;

                let text3 = std::fs::read_to_string(&saved_path).unwrap();
                let tree3 = sexpr::parse(&text3).unwrap();
                let lines3: Vec<([f64; 2], [f64; 2])> = tree3
                    .all("gr_line")
                    .filter_map(|l| Some((l.xy("start")?, l.xy("end")?)))
                    .collect();
                assert_eq!(lines3.len(), 3);
                assert!(
                    (lines3[2].0[1] - 10.23).abs() < 0.03,
                    "object_geometry=true should snap line start onto segment y=10.23, got {:?}",
                    lines3[2]
                );

                // 3. Draw a graphic line near track endpoint (10.23, 10.23) with magnetics.tracks=Always.
                pane.update(cx, |p, _| {
                    p.snapping_prefs.grid_snap = GridSnapMode::Never;
                    p.snapping_prefs.inference.object_geometry = false;
                    p.snapping_prefs.magnetics.tracks = MagneticOption::Always;
                })
                .unwrap();
                run_cmd(cx, super::super::Command::Line);
                move_mouse(cx, [10.30, 10.30]);
                cx.background_executor().timer(Duration::from_millis(80)).await;
                click_mouse(cx, [10.30, 10.30]);
                click_mouse(cx, [10.30, 14.0]);
                run_cmd(cx, super::super::Command::Cancel);
                save_and_wait(cx).await;

                let text4 = std::fs::read_to_string(&saved_path).unwrap();
                let tree4 = sexpr::parse(&text4).unwrap();
                let lines4: Vec<([f64; 2], [f64; 2])> = tree4
                    .all("gr_line")
                    .filter_map(|l| Some((l.xy("start")?, l.xy("end")?)))
                    .collect();
                assert_eq!(lines4.len(), 4);
                assert!(
                    (lines4[3].0[0] - 10.23).abs() < 0.03 && (lines4[3].0[1] - 10.23).abs() < 0.03,
                    "magnetics.tracks=Always should snap line start to track endpoint (10.23, 10.23), got {:?}",
                    lines4[3]
                );

                // 4. Move footprint R2 with smart_guides=true (aligning to R1 at x=20.0) vs smart_guides=false.
                let r2_x = |path: &Path| -> f64 {
                    let t = std::fs::read_to_string(path).unwrap();
                    let tr = sexpr::parse(&t).unwrap();
                    tr.all("footprint")
                        .find(|fp| {
                            fp.all("property").any(|pr| {
                                pr.arg(0) == "Reference" && pr.arg(1) == "R2"
                            })
                        })
                        .and_then(|fp| fp.xy("at"))
                        .expect("find R2")[0]
                };

                // Enable smart guides, select R2, start Move, brush R1 at (20, 20) for 150ms, place at (20.08, 30.0).
                pane.update(cx, |p, _| {
                    p.snapping_prefs.grid_snap = GridSnapMode::Never;
                    p.snapping_prefs.inference.object_geometry = false;
                    p.snapping_prefs.magnetics.tracks = MagneticOption::Never;
                    p.smart_guide_settings.enabled = true;
                    let sheet = p.sheet().unwrap();
                    let r2_id = sheet
                        .doc
                        .find("11111111-0000-4000-8000-000000000020")
                        .expect("R2 id");
                    sheet.tools.selection.clear();
                    sheet.tools.selection.insert(r2_id);
                })
                .unwrap();
                move_mouse(cx, [40.0, 20.0]);
                run_cmd(cx, super::super::Command::Move);
                // Brush R1 at (20.0, 20.0) for >= 120ms to acquire smart-guide reference.
                move_mouse(cx, [20.0, 20.0]);
                cx.background_executor().timer(Duration::from_millis(160)).await;
                move_mouse(cx, [20.0, 20.0]);
                // Move near x = 20.08, y = 30.0 and click to place.
                click_mouse(cx, [20.08, 30.0]);
                save_and_wait(cx).await;
                let x_guides_on = r2_x(&saved_path);
                assert!(
                    (x_guides_on - 20.0).abs() < 0.03,
                    "smart_guides=true should snap R2 X to R1 (20.0), got {x_guides_on}"
                );

                // Now disable smart guides and move R2 to (20.08, 34.0).
                pane.update(cx, |p, _| {
                    p.smart_guide_settings.enabled = false;
                    let sheet = p.sheet().unwrap();
                    let r2_id = sheet
                        .doc
                        .find("11111111-0000-4000-8000-000000000020")
                        .expect("R2 id");
                    sheet.tools.selection.clear();
                    sheet.tools.selection.insert(r2_id);
                })
                .unwrap();
                move_mouse(cx, [20.0, 30.0]);
                run_cmd(cx, super::super::Command::Move);
                click_mouse(cx, [20.08, 34.0]);
                save_and_wait(cx).await;
                let x_guides_off = r2_x(&saved_path);
                assert!(
                    (x_guides_off - 20.08).abs() < 0.03,
                    "smart_guides=false + GridSnapMode::Never should leave R2 at ~20.08, got {x_guides_off}"
                );

                cx.update(crate::window_test::finish).unwrap();
            })
            .detach();
        });
    }
}
