//! GPUI drawing surface. Input belongs to the embedding pane so that menus,
//! keyboard focus and tools can share one editor state.
mod anchors;
mod paint;
pub(crate) mod pictures;
mod places;
mod raster_tiles;
mod tiles;
pub(crate) mod worksheet;
mod presence;
pub(crate) mod plan;
mod review;
mod text;
pub use paint::{LivePerfStats, Prepared, capture_png, capture_png_transparent, live_perf_stats, prepare};
pub(crate) use paint::BULK;
#[cfg(test)]
pub(crate) use paint::{profile_mesh, profile_overlays};
pub use presence::Presence;
pub(crate) use review::REVIEW_LAYER;
pub use review::{Review, ReviewCallout, ReviewNet};
/// Newstroke advance in multiples of the requested text height.
pub use text::{letter_lines, text_width};
mod view;
use gpui::{ContentMask, IntoElement, Styled, canvas};
pub use view::{CrosshairMode, FrameStats, Rect, Viewport, XY};

/// Per-endpoint copper layer bitmask, owning item ID, pad piece ID (`0` if not a pad), and `net_key` for one ratsnest airwire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AirwireMeta {
    pub layers: [u64; 2],
    pub owners: [u64; 2],
    pub pads: [u64; 2],
    pub net: u64,
}

/// Net color override mode (`pcbnew.Control.netColorMode`, matching KiCad `NET_COLOR_MODE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NetColorMode {
    /// Apply net/netclass colors to copper items and ratsnest airwires.
    All,
    /// Apply net/netclass colors to ratsnest airwires only (KiCad default).
    #[default]
    Ratsnest,
    /// Disable net/netclass color overrides.
    Off,
}
impl NetColorMode {
    /// KiCad `PCB_CONTROL::NetColorModeCycle`: `All -> Ratsnest -> Off -> All`.
    pub fn cycle(self) -> Self {
        match self {
            Self::All => Self::Ratsnest,
            Self::Ratsnest => Self::Off,
            Self::Off => Self::All,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Ratsnest => "Ratsnest",
            Self::Off => "Off",
        }
    }
}

/// Zone fill display mode (`pcbnew.Control.zoneDisplay*`, matching KiCad `ZONE_DISPLAY_MODE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ZoneDisplayMode {
    #[default]
    Filled,
    Outlines,
    Fractured,
    Triangulated,
}
impl ZoneDisplayMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Filled => "Filled",
            Self::Outlines => "Outlines",
            Self::Fractured => "Fracture borders",
            Self::Triangulated => "Triangulation",
        }
    }
}

/// Ratsnest layer filter (`pcbnew.Control.ratsnestModeCycle`); global on/off is `class::RATSNEST` veil.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RatsnestMode {
    #[default]
    All,
    Visible,
}
impl RatsnestMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All layers",
            Self::Visible => "Visible layers",
        }
    }
}

/// High-contrast inactive-layer display mode (`common.Control.highContrastMode*`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HighContrastMode {
    #[default]
    Normal,
    Dimmed,
    Hidden,
}
impl HighContrastMode {
    /// Two-state toggle (`common.Control.highContrastMode`): Normal <-> Dimmed (Hidden also returns to Normal).
    pub fn toggle(self) -> Self {
        match self {
            Self::Normal => Self::Dimmed,
            Self::Dimmed | Self::Hidden => Self::Normal,
        }
    }
    /// Three-state cycle (`common.Control.highContrastModeCycle`, hotkey `H`): Normal -> Dimmed -> Hidden -> Normal.
    pub fn cycle(self) -> Self {
        match self {
            Self::Normal => Self::Dimmed,
            Self::Dimmed => Self::Hidden,
            Self::Hidden => Self::Normal,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Dimmed => "Dimmed",
            Self::Hidden => "Hidden",
        }
    }
}

pub fn render(view: &Viewport, scene: &Scene) -> impl IntoElement + use<> {
    surface(view, scene, 0x10161e, false)
}

/// Draw with the host's current theme, without changing document layer colours.
pub fn render_themed(view: &Viewport, scene: &Scene, theme: &crate::theme::Theme) -> impl IntoElement + use<> {
    surface(view, scene, theme.canvas_bg, theme.canvas_is_light())
}

fn surface(view: &Viewport, scene: &Scene, background: u32, light: bool) -> impl IntoElement + use<> {
    let measured = view.clone();
    let view = view.clone();
    let scene = scene.clone();
    canvas(
        move |bounds, _, _| {
            let frame = [
                bounds.origin.x,
                bounds.origin.y,
                bounds.size.width,
                bounds.size.height,
            ]
            .map(|p| f32::from(p) as f64);
            measured.measure(frame);
            frame
        },
        move |bounds, frame, w, cx| {
            w.with_content_mask(Some(ContentMask { bounds }), |w| {
                w.paint_quad(gpui::fill(bounds, gpui::rgb(background)));
                paint::draw(w, cx, &view, &scene, frame, background, light);
            });
        },
    )
    .size_full()
}

use crate::{id_hash::{IdMap, IdSet}, tracked::Tracked};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// Generated footprint labels keep the pad ID for picking and selection.
/// Their display layer lets the painter contrast them against the pad fill.
pub(crate) const PAD_NUMBER_LAYER: i32 = i32::MIN;
/// The same for the hole of such a pad, which stays in sight when the pad is selected.
pub(crate) const PAD_HOLE_LAYER: i32 = i32::MIN + 1;
/// Its ink. On paper it is dark as well, as the white number goes over it.
pub(crate) const PAD_HOLE: u32 = 0x0a0e15ff;
/// Sentinel color identifying through-hole pad copper rings so themes can render them in
/// `pad_through_hole` color (e.g. gold in Studio, teal in American Embedded) without changing
/// single-layer SMD pad colors.
pub(crate) const TH_PAD_COLOR: u32 = 0xecb028fe;

/// Kind of copper item carrying a zoom-adaptive KiCad net name overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetLabelKind {
    Pad,
    Track,
    Via,
}

/// Net name label drawn dynamically on pads, tracks, and vias when zoomed in enough to read.
#[derive(Clone, Debug, PartialEq)]
pub struct NetLabel {
    pub kind: NetLabelKind,
    /// Board layer id for single-layer items, or `-1` for multi-layer through-hole pads/vias.
    pub layer: i32,
    /// Owner item id (footprint/track/via) for selection/highlight contrast.
    pub item_id: u64,
    /// World center in mm.
    pub pos: XY,
    /// Pad: `[width, height]` mm; Track: `[length, width]` mm; Via: `[outer_diameter, drill]` mm.
    pub size: XY,
    /// Rotation angle in degrees (counter-clockwise, KiCad convention).
    pub angle: f64,
    /// Net name text (interned across items sharing a net).
    pub text: Arc<str>,
    /// Precomputed Newstroke width (`text_width(&text).max(0.75)`) so per-frame painting never rescans text.
    pub text_w: f64,
}
/// Signed-zero width sentinel on `Shape::Polygon` marking a filled ink polygon (outline-font
/// glyphs and knockout text plates). `-0.0 == 0.0` keeps every geometric/measurement consumer
/// treating it as a normal zero-width filled polygon, while `is_ink_fill` lets Light mode and
/// transparent RGBA export darken it via `paper_ink` instead of preserving it as a user fill.
pub(crate) const INK_FILL: f64 = -0.0;

#[inline]
pub(crate) fn is_ink_fill(w: f64) -> bool {
    w == 0.0 && w.is_sign_negative()
}

/// PCB outline/sketch display flags (`pcbnew.Control.{track,via,pad}DisplayMode`, `{graphic,text}Outlines`).
pub mod sketch {
    pub const TRACKS: u8 = 1;
    pub const VIAS: u8 = 1 << 1;
    pub const PADS: u8 = 1 << 2;
    pub const GRAPHICS: u8 = 1 << 3;
    pub const TEXT: u8 = 1 << 4;
}

/// What a shape belongs to, for showing and hiding. A pad of a part on the back is both.
pub mod class {
    pub const TRACKS: u16 = 1;
    pub const VIAS: u16 = 1 << 1;
    pub const PADS: u16 = 1 << 2;
    pub const ZONES: u16 = 1 << 3;
    pub const FRONT: u16 = 1 << 4;
    pub const BACK: u16 = 1 << 5;
    pub const REFERENCES: u16 = 1 << 6;
    pub const VALUES: u16 = 1 << 7;
    pub const TEXT: u16 = 1 << 8;
    // Drawn over the document rather than part of it.
    pub const RATSNEST: u16 = 1 << 9;
    pub const MARKERS: u16 = 1 << 10;
    pub const GRID: u16 = 1 << 11;
    pub const IMAGES: u16 = 1 << 12;
    /// On a sheet, which has no tracks: the marks of pins with alternates.
    pub const PIN_ICONS: u16 = TRACKS;
    /// On a sheet: its directive labels, and the rule areas that are there for them alone.
    pub const DIRECTIVES: u16 = 1 << 13;
    /// See `Scene::unseen`.
    pub const HIDDEN_PINS: u16 = 1 << 14;
    pub const HIDDEN_FIELDS: u16 = 1 << 15;
    pub const OVER: u16 = RATSNEST | MARKERS | GRID | HIDDEN_PINS | HIDDEN_FIELDS;
}

/// World units are mm. Angles are in degrees, positive counter-clockwise
/// (KiCad rotation). A zero stroke on a closed contour requests solid fill.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Line(XY, XY, f64),
    Circle(XY, f64, f64),
    /// Closed polygon or filled region. Scenes share the vertices across edits.
    Polygon(Arc<[XY]>, f64),
    Text(XY, String, f64, f64),
    /// Letters as lines for a round pen of this width, their height, and the words. Scenes share the
    /// lines, as an edit leaves most texts alone.
    Strokes(Arc<[Vec<XY>]>, f64, f64, String),
    Rect(XY, XY, f64, f64),
    Arc(XY, f64, f64, f64, f64),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: u64,
    pub layer: i32,
    /// RRGGBBAA
    pub color: u32,
    pub shape: Shape,
}

impl PartialEq for Item {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.layer == other.layer
            && self.color == other.color
            && self.shape == other.shape
            && match (&self.shape, &other.shape) {
                (Shape::Polygon(_, a), Shape::Polygon(_, b)) => is_ink_fill(*a) == is_ink_fill(*b),
                _ => true,
            }
    }
}

fn union([x, y, r, b]: Rect, [a, c, d, e]: Rect) -> Rect {
    [x.min(a), y.min(c), r.max(d), b.max(e)]
}
fn pad([x, y, r, b]: Rect, h: f64) -> Rect {
    [x - h, y - h, r + h, b + h]
}
fn at([x, y]: XY) -> Rect {
    [x, y, x, y]
}
/// A rigid move in the world: a turn about a point, counterclockwise as seen on the board, and then a shift.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuCarryTransform {
    pub delta: XY,
    pub angle_deg: f64,
    pub pivot_world: XY,
}
impl GpuCarryTransform {
    pub fn shift(delta: XY) -> Self {
        Self { delta, angle_deg: 0., pivot_world: [0.; 2] }
    }
    pub fn point(&self, p: XY) -> XY {
        let [x, y] = if self.angle_deg == 0. { p } else { crate::editors::library::spin(p, self.pivot_world, self.angle_deg) };
        [x + self.delta[0], y + self.delta[1]]
    }
    /// The box around a box that was moved.
    pub fn rect(&self, [l, u, r, d]: Rect) -> Rect {
        [[l, u], [r, u], [r, d], [l, d]].map(|p| at(self.point(p))).into_iter().reduce(union).unwrap()
    }
}
impl Shape {
    pub fn is_text(&self) -> bool {
        matches!(self, Shape::Text(..) | Shape::Strokes(..))
    }
}
impl Item {
    pub fn bounds(&self) -> Rect {
        match &self.shape {
            Shape::Line(a, b, w) => pad(union(at(*a), at(*b)), w * 0.5),
            Shape::Circle(p, r, w) => pad(at(*p), r + w * 0.5),
            Shape::Arc([cx, cy], r, start_deg, sweep_deg, w) => {
                if *r <= 0.0 || !r.is_finite() || !cx.is_finite() || !cy.is_finite() {
                    return pad(at([*cx, *cy]), w * 0.5);
                }
                let half = w * 0.5;
                if sweep_deg.abs() >= 360.0 - 1e-4 {
                    return pad(at([*cx, *cy]), r + half);
                }
                let pt = |deg: f64| {
                    let rad = deg.to_radians();
                    [cx + r * rad.cos(), cy - r * rad.sin()]
                };
                let p0 = pt(*start_deg);
                let p1 = pt(*start_deg + *sweep_deg);
                let mut box_r = union(at(p0), at(p1));
                let abs_sweep = sweep_deg.abs();
                for cardinal in [0.0, 90.0, 180.0, 270.0] {
                    let offset = if *sweep_deg >= 0.0 {
                        (cardinal - *start_deg).rem_euclid(360.0)
                    } else {
                        (*start_deg - cardinal).rem_euclid(360.0)
                    };
                    if offset <= abs_sweep + 1e-9 {
                        box_r = union(box_r, at(pt(cardinal)));
                    }
                }
                pad(box_r, half)
            }
            Shape::Polygon(v, w) => pad(
                v.iter().copied().map(at).reduce(union).unwrap_or_default(),
                w * 0.5,
            ),
            Shape::Strokes(lines, w, ..) => {
                pad(lines.iter().flatten().copied().map(at).reduce(union).unwrap_or_default(), w * 0.5)
            }
            Shape::Text(p, s, h, _) => pad(
                at(*p),
                h * (text::text_width(s) * 0.5
                    + 1.
                    + 0.8 * s.lines().count().saturating_sub(1) as f64),
            ),
            Shape::Rect([x, y], [w, h], angle, _) => {
                let (s, c) = angle.to_radians().sin_cos();
                let u = 0.5 * (w * c.abs() + h * s.abs());
                let v = 0.5 * (h * c.abs() + w * s.abs());
                [x - u, y - v, x + u, y + v]
            }
        }
    }
}

/// An ERC/DRC marker has a fixed screen radius and stays legible at board fit.
#[derive(Clone, Copy, Debug)]
pub struct Marker {
    pub at: XY,
    pub color: u32,
}

/// Stable mesh identity follows an unchanged run of primitives even
/// when an insertion before it shifts its display-list indices.
#[derive(Clone, Debug)]
struct Run {
    range: std::ops::Range<usize>,
    key: Arc<()>,
}

fn runs(start: usize, end: usize) -> impl Iterator<Item = Run> {
    (start..end).step_by(paint::CHUNK).map(move |i| Run {
        range: i..(i + paint::CHUNK).min(end),
        key: Arc::new(()),
    })
}

/// See `Scene::held`.
#[derive(Clone, Debug, Default)]
pub struct Held {
    whole: IdSet,
    places: IdSet<u32>,
}
impl Held {
    pub fn has(&self, i: usize, item: &Item) -> bool {
        self.has_whole(item.id) || self.has_place(i)
    }
    /// Whether all shapes of this item are among them.
    pub(crate) fn has_whole(&self, id: u64) -> bool {
        self.whole.contains(&id)
    }
    /// Whether this shape is there by itself, as a piece of its item.
    pub(crate) fn has_place(&self, i: usize) -> bool {
        !self.places.is_empty() && self.places.contains(&(i as u32))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Scene {
    worksheet: Arc<[Item]>,
    logos: Arc<[pictures::Picture]>,
    /// Those placed in the document, under everything else that is drawn.
    pub(crate) pictures: Arc<[pictures::Picture]>,
    page_source: Option<Arc<worksheet::PageSource>>,
    paper: Option<Rect>,
    items: Arc<[Item]>,
    // Stable across edits of one document. Never reuse a previous document's mesh.
    document: Arc<()>,
    revisions: Arc<[Run]>,

    boxes: Arc<[Rect]>,
    /// Of `items` and `boxes` as they are, once somebody asked.
    places: Arc<std::sync::OnceLock<places::Places>>,
    bounds: Option<Rect>,
    /// Names this list of items, 0 for one without a name.
    state: u64,
    /// The list this one was made from by changing the items at `dirty`, all others and their places the same.
    base: u64,
    dirty: Arc<[usize]>,
    pub hidden: HashSet<i32>,
    /// One set of `class` bits for each item, or empty when nothing can be told apart.
    pub(crate) classes: Arc<[u16]>,
    /// The net of each item as `net_key` has it, 0 without one, on a board.
    pub(crate) nets: Arc<[u64]>,
    /// The classes that are not shown.
    pub veiled: u16,
    /// Connections still to be made.
    pub airwires: Arc<[[XY; 2]]>,
    /// Per-endpoint copper layer bitmasks and owner IDs parallel to `airwires`.
    pub airwire_meta: Arc<[AirwireMeta]>,
    /// Where a route or a carried part is heading.
    pub guides: Vec<[XY; 2]>,
    /// Shapes of what can be picked by itself though it is drawn as a part of something: by place, its own number.
    pub(crate) pieces: Arc<[(u32, u64)]>,
    /// Selectable table cells: `(cell_piece_id, [corner0, corner1, corner2, corner3])`.
    pub(crate) cell_boxes: Arc<[(u64, [[f64; 2]; 4])]>,
    /// The texts of footprints on a board that are drawn.
    pub(crate) tethers: Arc<[Tether]>,
    pub selected: Tracked<IdSet>,
    pub highlighted: Tracked<IdSet>,
    /// Nets that stand out, by `net_key`: a pad does without the rest of its footprint.
    pub lit_nets: Tracked<IdSet>,
    // A probe comes from another view. It never changes the local selection or routing highlight.
    probe: Option<Arc<Probe>>,
    pub markers: Vec<Marker>,
    /// Host review markers (`SetHostMarkers`): independent of DRC/ERC markers and never veiled by `class::MARKERS`.
    pub host_markers: Vec<Marker>,
    pub presence: Vec<Presence>,
    pub overlay: Vec<Item>,
    /// Where `selected` is carried to, when the GPU can show it there with the vertices it has: nothing is cloned or
    /// tessellated for a move of the mouse or a turn.
    pub carry: Option<GpuCarryTransform>,
    /// What was dropped and where, while the document is still being changed: it is shown there, and the board keeps
    /// what it had until it has the new shapes.
    pub(crate) dropped: Option<Dropped>,
    /// How this was looked at when all that could be seen was moved and something hidden was not.
    pub(crate) left: Option<Sight>,
    /// What was only moved when this was last brought up to date: what was drawn of it is good further on.
    brought: Option<Arc<Brought>>,
    /// How far from where its items are the document is shown. All of it was moved, which the items do not know yet.
    pub(crate) shift: XY,
    /// How far all of it was moved since `revisions` began, which are still good for it elsewhere.
    travel: XY,
    /// The net labels there are, and those that they were before they only moved.
    labels_moved: Option<[Arc<[NetLabel]>; 2]>,
    /// The hidden pins and fields of a sheet and the marks of its pins with alternates, while they are to be shown.
    pub unseen: Arc<[Item]>,
    /// What someone is asked to look at. Everything else is dimmed.
    pub review: Option<Arc<Review>>,
    /// The routing plan, over the board and under what is selected.
    pub plan: Option<Arc<crate::plan::View>>,
    pub colors: HashMap<i32, u32>,
    /// Override color (`0xRRGGBBAA`) for through-via copper rings (KiCad `via_through`).
    pub via_color: Option<u32>,
    /// Override color (`0xRRGGBBAA`) for through-hole pad copper rings (KiCad `pad_through_hole`).
    pub th_pad_color: Option<u32>,
    /// Optional `(dot_rgba, line_rgba)` override for the canvas grid.
    pub grid_colors: Option<(u32, u32)>,
    /// Zoom-adaptive KiCad net name labels for pads, tracks, and vias on a PCB.
    pub(crate) net_labels: Arc<[NetLabel]>,
    /// High-contrast inactive-layer display mode.
    pub high_contrast: HighContrastMode,
    /// Active layer ID for high-contrast dimming/hiding.
    pub active_layer: Option<i32>,
    /// PCB sketch/outline display bitfield (`canvas::sketch::*`).
    pub sketch: u8,
    /// Per-layer opacity multiplier (`51..=255`, absent = 255 / 100%), scaling each item's own alpha.
    pub layer_alpha: HashMap<i32, u8>,
    /// Draw PCB ratsnest airwires as curved lines (`pcbnew.Control.ratsnestLineMode`).
    pub curved_ratsnest: bool,
    /// Ratsnest layer filter (`All` or `Visible`); global on/off is `class::RATSNEST` veil.
    pub ratsnest_mode: RatsnestMode,
    /// Item IDs whose ratsnest visibility is inverted from global (`pcbnew.Control.localRatsnestTool`).
    pub local_ratsnest_ids: IdSet,
    /// Net color override mode (`pcbnew.Control.netColorMode`).
    pub net_color_mode: NetColorMode,
    /// Per-net override colors keyed by `net_key(net_name)` (RRGGBBAA).
    pub net_colors: IdMap<u64, u32>,
    /// Layer IDs that are copper (`LayerInfo::copper`), used to scope `NetColorMode::All`.
    pub copper_layers: IdSet<i32>,
    /// Zone fill display mode (`pcbnew.Control.zoneDisplay*`).
    pub zone_display: ZoneDisplayMode,
    /// Preserve user-chosen fill colours (rather than darkening via `paper_ink`) on Light canvas
    /// and transparent RGBA capture. Opt-in for schematics and symbols only; false for boards,
    /// footprints, footprint previews, and Gerber layers.
    pub keep_fills: bool,
    /// Debug overlay drawing visible item bounding boxes (`common.Control.toggleBoundingBoxes`).
    pub draw_bounding_boxes: bool,
}
/// From this many shapes on, what goes over all of them is worth a thread.
pub(crate) const LARGE: usize = 20_000;
/// A text of a footprint: the place of its first shape, where it stands and where its footprint does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tether {
    pub shape: u32,
    pub text: XY,
    pub home: XY,
}
#[derive(Clone, Debug, Default)]
struct Probe {
    ids: IdSet,
    nets: IdSet,
    // In painter order. Resolve piece IDs once per change, never on every pan frame.
    indices: Vec<usize>,
}

impl Probe {
    fn resolve(&mut self, scene: &Scene) {
        self.indices.clear();
        let held = scene.held(&self.ids);
        if held.whole.is_empty() && self.nets.is_empty() {
            self.indices.extend(held.places.into_iter().map(|i| i as usize));
            self.indices.sort_unstable();
            return;
        }
        // Hover usually names one component or one net. Avoid hashing every primitive
        // on a large board for those two cases.
        if self.ids.is_empty() && self.nets.len() == 1 {
            let key = *self.nets.iter().next().unwrap();
            self.indices.extend(scene.nets.iter().enumerate().filter_map(|(i, &n)| (n == key).then_some(i)));
        } else if self.nets.is_empty() && self.ids.len() == 1 {
            let id = *self.ids.iter().next().unwrap();
            self.indices.extend(scene.items.iter().enumerate().filter_map(|(i, item)| (item.id == id).then_some(i)));
        } else {
            for (i, item) in scene.items.iter().enumerate() {
                if held.has(i, item) || scene.nets.get(i).is_some_and(|n| self.nets.contains(n)) {
                    self.indices.push(i);
                }
            }
        }
    }
}
/// Items that were dropped while the document is still being changed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Dropped {
    pub ids: Tracked<IdSet>,
    /// What was selected then, which is all of them or only what they came along with.
    pub chosen: Tracked<IdSet>,
    pub by: XY,
}
/// What decides which shapes are seen.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sight {
    hidden: HashSet<i32>,
    veiled: u16,
    /// The layer that is seen alone.
    only: Option<i32>,
}
/// Items that are `by` further on in the revisions of `now` than in those before, and otherwise as they were.
#[derive(Debug)]
struct Brought {
    /// Held, so that no other list gets its place in memory.
    was: Arc<[Run]>,
    now: Arc<[Run]>,
    ids: Tracked<IdSet>,
    by: XY,
}
/// What another thread made ready for `Scene::land`.
#[derive(Debug)]
pub(crate) struct Ready {
    /// The scene it was made for.
    of: (Arc<()>, Arc<[Run]>, u64),
    next: Scene,
    moved: Option<XY>,
    /// Something hidden stayed, so this is only good for who still does not see it.
    left: Option<Sight>,
    /// What only moved, when that is not all.
    part: Option<(Tracked<IdSet>, XY)>,
    revisions: Arc<[Run]>,
}
impl Ready {
    pub(crate) fn moved(&self) -> bool {
        self.moved.is_some()
    }
}
/// A board has whole nanometres, and less than a tenth of a micrometre is not seen.
const SAME: f64 = 1e-4;
fn near(a: XY, b: XY) -> bool {
    is_past(a, b, [0.; 2])
}
fn is_past(a: XY, b: XY, by: XY) -> bool {
    (a[0] - b[0] - by[0]).abs() < SAME && (a[1] - b[1] - by[1]).abs() < SAME
}
impl Shape {
    /// Whether this is `old` further on by this, and otherwise as it was.
    fn is_moved(&self, old: &Shape, by: XY) -> bool {
        let at = |a: &XY, b: &XY| is_past(*a, *b, by);
        let like = |a: f64, b: f64| (a - b).abs() < SAME;
        let all = |a: &[XY], b: &[XY]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| at(a, b));
        match (self, old) {
            (Shape::Line(a, b, w), Shape::Line(c, d, v)) => at(a, c) && at(b, d) && like(*w, *v),
            (Shape::Circle(a, r, w), Shape::Circle(b, s, v)) => at(a, b) && like(*r, *s) && like(*w, *v),
            (Shape::Arc(a, r, f, s, w), Shape::Arc(b, q, g, t, v)) => at(a, b) && like(*r, *q) && like(*f, *g) && like(*s, *t) && like(*w, *v),
            (Shape::Rect(a, s, t, r), Shape::Rect(b, q, u, v)) => at(a, b) && near(*s, *q) && like(*t, *u) && like(*r, *v),
            // A width of -0 says something else than one of 0.
            (Shape::Polygon(a, w), Shape::Polygon(b, v)) => w.to_bits() == v.to_bits() && all(a, b),
            (Shape::Text(a, s, h, f), Shape::Text(b, t, g, e)) => s == t && at(a, b) && like(*h, *g) && like(*f, *e),
            (Shape::Strokes(a, w, h, s), Shape::Strokes(b, v, g, t)) => s == t && like(*w, *v) && like(*h, *g) && a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| all(a, b)),
            _ => false,
        }
    }
}
/// How a scene tells nets apart.
pub fn net_key(name: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    name.hash(&mut h);
    h.finish().max(1)
}
fn state() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
impl Scene {
    pub fn new(items: Vec<Item>) -> Self {
        let boxes = items.iter().map(Item::bounds).collect();
        Self::boxed(items, boxes)
    }
    /// `new` for items whose bounds are known.
    pub(crate) fn boxed(items: Vec<Item>, boxes: Vec<Rect>) -> Self {
        let boxes: Arc<[Rect]> = boxes.into();
        let bounds = boxes.iter().copied().reduce(union);
        Self {
            revisions: runs(0, items.len()).collect(),
            items: items.into(),
            boxes,
            bounds,
            state: state(),
            ..Self::default()
        }
    }
    /// The scene with other shapes in some places and nothing else moved. `older` is the one this was made from: when
    /// nobody shows it any more, its lists are brought up to date instead of copying all of this one's.
    pub(crate) fn patched(&self, mut changes: Vec<(usize, Item)>, older: Option<Self>) -> Self {
        changes.retain(|(i, item)| self.items[*i] != *item);
        // The same shapes belong together, only elsewhere.
        let known = self.places.get().filter(|_| changes.iter().all(|(i, item)| (self.items[*i].id, self.items[*i].layer) == (item.id, item.layer)));
        let mut lists = older.filter(|old| self.base != 0 && self.base == old.state).map(|old| (old.items, old.boxes));
        if let Some((items, boxes)) = &mut lists
            && let (Some(items), Some(boxes)) = (Arc::get_mut(items), Arc::get_mut(boxes))
        {
            for &i in self.dirty.iter() {
                items[i] = self.items[i].clone();
                boxes[i] = self.boxes[i];
            }
        } else {
            lists = None;
        }
        let (mut items, mut boxes) = lists.unwrap_or_else(|| (self.items.clone(), self.boxes.clone()));
        let dirty: Arc<[usize]> = changes.iter().map(|(i, _)| *i).collect();
        let mut bounds = self.bounds;
        if !changes.is_empty() {
            let (items, boxes) = (Arc::make_mut(&mut items), Arc::make_mut(&mut boxes));
            // What reached the edge may have been all that did.
            let inside = |b: Rect| self.bounds.is_some_and(|a| b[0] > a[0] && b[1] > a[1] && b[2] < a[2] && b[3] < a[3]);
            let safe = changes.iter().all(|(i, _)| inside(self.boxes[*i]));
            for (i, item) in changes {
                boxes[i] = item.bounds();
                bounds = bounds.map(|b| union(b, boxes[i]));
                items[i] = item;
            }
            if !safe {
                bounds = boxes.iter().copied().reduce(union);
            }
        }
        let places = known.map(|p| p.patched(dirty.iter().map(|&i| items[i].id), &boxes).into()).unwrap_or_default();
        Self {
            revisions: runs(0, items.len()).collect(),
            bounds,
            items,
            boxes,
            places: Arc::new(places),
            pictures: self.pictures.clone(),
            classes: self.classes.clone(),
            nets: self.nets.clone(),
            state: state(),
            base: self.state,
            dirty,
            ..Self::default()
        }
    }
    /// What tells this list of items from every other one. `None` after a change that gave it no name.
    pub(crate) fn named_state(&self) -> Option<u64> {
        (self.state != 0).then_some(self.state)
    }
    /// Where the shapes of each item are.
    pub(crate) fn places(&self) -> &places::Places {
        self.places.get_or_init(|| places::Places::new(&self.items, &self.boxes))
    }
    /// What can be picked by itself, as long as one of `ids` is no whole item: with many parts these are many.
    pub(crate) fn pieces_if(&self, mut ids: impl Iterator<Item = u64>) -> IdSet {
        let any = ids.any(|id| self.places().around(id).is_none());
        if any { self.pieces.iter().map(|p| p.1).collect() } else { IdSet::default() }
    }
    /// What can be picked by itself at this place.
    pub(crate) fn piece_at(&self, i: usize) -> Option<u64> {
        let next = self.pieces.partition_point(|p| (p.0 as usize) < i);
        self.pieces.get(next).filter(|p| p.0 as usize == i).map(|p| p.1)
    }
    fn veils(&self, i: usize) -> bool {
        self.veiled != 0 && self.classes.get(i).is_some_and(|c| c & self.veiled != 0)
    }
    /// The same for what is selected: a directive label stays in sight as long as it is.
    fn veils_chosen(&self, i: usize) -> bool {
        self.classes.get(i).is_some_and(|c| c & self.veiled & !class::DIRECTIVES != 0)
    }
    pub(super) fn stands_out_held(&self, i: usize, item: &Item, lit_held: &Held) -> bool {
        lit_held.has(i, item) || self.on_lit_net(i)
    }
    pub(crate) fn on_lit_net(&self, i: usize) -> bool {
        !self.lit_nets.is_empty() && self.nets.get(i).is_some_and(|n| *n != 0 && self.lit_nets.contains(n))
    }
    /// Adjust a layer's opacity multiplier by KiCad's 5% step (`ALPHA_STEP = 0.05`, clamped to `[20%, 100%]`).
    /// Leaves the layer untouched at 100% (`255`) so per-item alpha (e.g. filled zones) is preserved.
    pub fn step_layer_alpha(&mut self, layer: i32, _default_color: u32, inc: bool) -> u8 {
        const STEP: i32 = 13; // ~5% of 255
        const MIN: i32 = 51;  // 20% of 255 (KiCad ALPHA_MIN = 0.2)
        const MAX: i32 = 255;
        let current = i32::from(self.layer_alpha.get(&layer).copied().unwrap_or(255));
        let next = if inc { (current + STEP).min(MAX) } else { (current - STEP).max(MIN) } as u8;
        if next == 255 {
            self.layer_alpha.remove(&layer);
        } else {
            self.layer_alpha.insert(layer, next);
        }
        next
    }
    /// Whether item `i` is on a visible layer and of a visible class.
    pub(crate) fn shows(&self, i: usize) -> bool {
        !self.veils(i)
            && self.items.get(i).is_some_and(|item| {
                !self.hidden.contains(&item.layer)
                    && (self.high_contrast != HighContrastMode::Hidden
                        || item.layer < 0
                        || self.active_layer.is_none_or(|a| item.layer == a))
            })
    }
    pub(crate) fn sight(&self) -> Sight {
        let only = self.active_layer.filter(|_| self.high_contrast == HighContrastMode::Hidden);
        Sight { hidden: self.hidden.clone(), veiled: self.veiled, only }
    }
    /// Whether what is seen now is something else than when the hidden rest was left where it is.
    pub(crate) fn sees_what_was_left(&self) -> bool {
        self.left.as_ref().is_some_and(|left| *left != self.sight())
    }
    /// Shows the items where they are.
    pub(crate) fn put_back(&mut self) {
        (self.shift, self.dropped, self.left) = ([0.; 2], None, None);
    }
    /// Shows these, which were moved by this in the document that is still to come, where they will be.
    pub(crate) fn drop_at(&mut self, ids: IdSet, by: XY) {
        let by = match &self.dropped {
            Some(before) => [before.by[0] + by[0], before.by[1] + by[1]],
            None => by,
        };
        let chosen = self.selected.clone();
        let ids = if *chosen == ids { chosen.clone() } else { ids.into() };
        self.dropped = Some(Dropped { ids, chosen, by });
    }
    /// Where a box of an item is, as the document will have it once what was dropped is there.
    pub(crate) fn dropped_box(&self, id: u64, [l, u, r, b]: Rect) -> Rect {
        let [x, y] = self.dropped.as_ref().filter(|d| d.ids.contains(&id)).map_or([0.; 2], |d| d.by);
        [l + x, u + y, r + x, b + y]
    }
    /// What is drawn apart from the board: what was dropped there, and otherwise what is selected.
    fn apart(&self) -> &Tracked<IdSet> {
        self.dropped.as_ref().map_or(&self.selected, |d| &d.ids)
    }
    /// How far from its shapes that is shown: where it was dropped, and from there where it is carried.
    fn goes(&self) -> Option<GpuCarryTransform> {
        let Some(Dropped { by, .. }) = self.dropped else { return self.carry };
        Some(self.carry.map_or(GpuCarryTransform::shift(by), |c| GpuCarryTransform {
            delta: [c.delta[0] + by[0], c.delta[1] + by[1]],
            pivot_world: [c.pivot_world[0] - by[0], c.pivot_world[1] - by[1]],
            ..c
        }))
    }
    /// Whether the net label is out of sight, whatever is selected.
    fn hides_label(&self, label: &NetLabel) -> bool {
        let class = match label.kind {
            NetLabelKind::Pad => class::PADS,
            NetLabelKind::Track => class::TRACKS,
            NetLabelKind::Via => class::VIAS,
        };
        self.veiled & class != 0 || label.layer >= 0 && self.hidden.contains(&label.layer)
    }
    /// Merge the confirmed display list for this same document, preserving
    /// camera-independent state. Do not pass a router's speculative world.
    /// Matching full slices guards against stale or incomplete dirty bounds.
    /// The pictures to be seen: the title block's, and the document's own on layers that are shown.
    fn prints(&self) -> impl Iterator<Item = &pictures::Picture> {
        self.logos.iter().chain(self.own_prints())
    }
    /// The document's own.
    fn own_prints(&self) -> impl Iterator<Item = &pictures::Picture> {
        self.pictures.iter().filter(|p| self.veiled & class::IMAGES == 0 && !self.hidden.contains(&p.layer))
    }
    pub fn refresh_from(&mut self, next: Scene) {
        self.refresh_with(next, None);
    }
    /// What `refresh_from` needs the time for, done on another thread: `next` is this scene, as it was there, once the
    /// document was changed. `by` is how far what was asked for moves all of it.
    pub(crate) fn ready(&self, next: Scene, by: Option<XY>) -> Ready {
        let found = by.and_then(|by| Some((by, next.is_moved(self, by)?)));
        let (moved, left) = (found.map(|f| f.0), found.filter(|f| f.1).map(|_| self.sight()));
        let revisions = if moved.is_some() { self.revisions.clone() } else { self.revised(&next) };
        Ready { of: (self.document.clone(), self.revisions.clone(), self.state), next, moved, left, part: None, revisions }
    }
    /// The same for moves of `ids` alone.
    pub(crate) fn ready_part(&self, next: Scene, ids: Tracked<IdSet>, by: XY) -> Ready {
        let part = next.has_moved(self, &ids, by).then_some((ids, by));
        let revisions = self.revised(&next);
        Ready { of: (self.document.clone(), self.revisions.clone(), self.state), next, moved: None, left: None, part, revisions }
    }
    fn revised(&self, next: &Scene) -> Arc<[Run]> {
        let mut all = self.clone();
        all.refresh_from(next.clone());
        all.revisions
    }
    /// Takes in what another thread made ready. Says whether all of the document only moved, so that what was drawn of
    /// it is still good.
    pub(crate) fn land(&mut self, ready: Ready) -> bool {
        let Ready { of: (document, revisions, state), next, moved, left, part, revisions: now } = ready;
        let seen = left.is_some_and(|left| left != self.sight());
        if !Arc::ptr_eq(&document, &self.document) || !Arc::ptr_eq(&revisions, &self.revisions) || state != self.state || seen {
            self.refresh_from(next);
            return false;
        }
        self.brought = part.map(|(ids, by)| Arc::new(Brought { was: revisions, now: now.clone(), ids, by }));
        let labels = self.net_labels.clone();
        self.refresh_with(next, Some((now, moved.is_some())));
        let Some(by) = moved else { return false };
        let origin = self.labels_moved.take().filter(|m| Arc::ptr_eq(&m[0], &labels)).map_or(labels, |[_, origin]| origin);
        self.labels_moved = Some([self.net_labels.clone(), origin]);
        self.travel = [self.travel[0] + by[0], self.travel[1] + by[1]];
        true
    }
    /// Names the net labels for as long as they only move.
    fn labels_key(&self) -> usize {
        let labels = self.labels_moved.as_ref().filter(|m| Arc::ptr_eq(&m[0], &self.net_labels)).map_or(&self.net_labels, |m| &m[1]);
        labels.as_ptr() as usize
    }
    /// Whether all shapes of `ids` are what they are in `old`, only further on by this, and in the same order.
    fn has_moved(&self, old: &Scene, ids: &IdSet, by: XY) -> bool {
        // Of what is no whole item it would take more to know.
        if self.items.len() != old.items.len() || self.classes.len() != old.classes.len() || self.nets.len() != old.nets.len() || ids.iter().any(|id| crate::engine::is_piece(*id)) {
            return false;
        }
        let mut last = (0, ids.contains(&0));
        self.items.iter().zip(old.items.iter()).enumerate().all(|(i, (a, b))| {
            if a.id != b.id {
                return !ids.contains(&a.id) && !ids.contains(&b.id);
            }
            if last.0 != a.id {
                last = (a.id, ids.contains(&a.id));
            }
            !last.1 || (a.layer, a.color, self.classes.get(i), self.nets.get(i)) == (b.layer, b.color, old.classes.get(i), old.nets.get(i)) && a.shape.is_moved(&b.shape, by)
        })
    }
    /// Whether this is what `old` is, only further on by this; if so, whether something that `old` hides stayed.
    fn is_moved(&self, old: &Scene, by: XY) -> Option<bool> {
        if (self.items.len(), self.pictures.len(), self.net_labels.len(), self.cell_boxes.len()) != (old.items.len(), old.pictures.len(), old.net_labels.len(), old.cell_boxes.len())
            || self.classes != old.classes
            || self.nets != old.nets
            || !self.pictures.is_empty()
        {
            return None;
        }
        let left = std::sync::atomic::AtomicBool::new(false);
        let stays = |hidden: bool| {
            if hidden {
                left.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            hidden
        };
        let labels = self.net_labels.iter().zip(old.net_labels.iter()).all(|(a, b)| {
            (a.kind, a.layer, a.item_id, &a.text) == (b.kind, b.layer, b.item_id, &b.text) && near(a.size, b.size) && (a.angle - b.angle).abs() < 1e-6
                && (is_past(a.pos, b.pos, by) || near(a.pos, b.pos) && stays(old.hides_label(b)))
        });
        let same = |at: usize, end: usize| {
            self.items[at..end].iter().zip(&old.items[at..end]).enumerate().all(|(i, (a, b))| {
                (a.id, a.layer, a.color) == (b.id, b.layer, b.color)
                    && (a.shape.is_moved(&b.shape, by) || a.shape.is_moved(&b.shape, [0.; 2]) && stays(!old.shows(at + i)))
            })
        };
        let count = self.items.len();
        if count < LARGE {
            return (labels && same(0, count)).then(|| left.into_inner());
        }
        let share = count.div_ceil(std::thread::available_parallelism().map_or(1, usize::from).clamp(1, 8));
        let all = labels && std::thread::scope(|scope| {
            let parts: Vec<_> = (0..count).step_by(share).map(|at| { let same = &same; scope.spawn(move || same(at, (at + share).min(count))) }).collect();
            parts.into_iter().all(|part| part.join().unwrap_or(false))
        });
        all.then(|| left.into_inner())
    }
    /// `known` are the revisions and whether nothing but the places of the items is another.
    fn refresh_with(&mut self, next: Scene, known: Option<(Arc<[Run]>, bool)>) {
        self.worksheet = next.worksheet.clone();
        self.logos = next.logos.clone();
        self.pictures = next.pictures.clone();
        self.page_source = next.page_source.clone();
        self.paper = next.paper;
        self.keep_fills = next.keep_fills;
        let classes = std::mem::replace(&mut self.classes, next.classes.clone());
        // A veiled class is not in the mesh, so items of another class are drawn anew though they look the same.
        let reclassed = |old: std::ops::Range<usize>, now: std::ops::Range<usize>| {
            !Arc::ptr_eq(&classes, &next.classes) && classes.get(old) != next.classes.get(now)
        };
        self.nets = next.nets.clone();
        self.net_labels = next.net_labels.clone();
        self.pieces = next.pieces.clone();
        self.cell_boxes = next.cell_boxes.clone();
        self.tethers = next.tethers.clone();
        if let Some(probe) = &mut self.probe {
            Arc::make_mut(probe).resolve(&next);
        }
        let last = std::mem::replace(&mut self.state, next.state);
        if let Some((revisions, only_moved)) = known {
            self.revisions = revisions;
            self.items = next.items;
            self.boxes = next.boxes;
            self.places = next.places;
            self.bounds = next.bounds;
            if !only_moved {
                self.forget_gone();
            }
            return;
        }
        if next.base != 0 && next.base == last {
            let mut revisions = self.revisions.to_vec();
            for i in next.dirty.iter() {
                let run = revisions.partition_point(|run| run.range.end <= *i);
                revisions[run].key = Arc::new(());
            }
            for run in &mut revisions {
                if reclassed(run.range.clone(), run.range.clone()) {
                    run.key = Arc::new(());
                }
            }
            self.revisions = revisions.into();
            self.items = next.items;
            self.boxes = next.boxes;
            self.places = next.places;
            self.bounds = next.bounds;
            return;
        }
        if self.items == next.items && !reclassed(0..classes.len(), 0..next.classes.len()) {
            return;
        }
        let mut revisions = Vec::new();
        let mut cursor = 0;
        let mut shift = 0isize;
        // Anchor old runs by parent id. A parent can have several primitives,
        // so check the predicted index first, then its first occurrence.
        let mut anchors = IdMap::default();
        if self.items.len() != next.items.len()
            || self
                .revisions
                .iter()
                .any(|run| self.items[run.range.start].id != next.items[run.range.start].id)
        {
            for run in self.revisions.iter() {
                anchors.insert(self.items[run.range.start].id, None);
            }
            for (i, item) in next.items.iter().enumerate() {
                if let Some(slot) = anchors.get_mut(&item.id) {
                    slot.get_or_insert(i);
                }
            }
        }
        for run in self.revisions.iter() {
            let old = &self.items[run.range.clone()];
            let predicted = run.range.start.checked_add_signed(shift);
            let first = anchors.get(&old[0].id).copied().flatten();
            let Some(at) = [predicted, first, Some(run.range.start)]
                .into_iter()
                .flatten()
                .find(|&i| i >= cursor && next.items.get(i..i + old.len()) == Some(old))
            else {
                continue;
            };
            // Fold small old runs into the next dirty span to avoid a new
            // tiny batch per appended primitive during continuous routing.
            if old.len() < paint::CHUNK / 2 && at + old.len() != next.items.len() {
                continue;
            }
            revisions.extend(runs(cursor, at));
            cursor = at + old.len();
            revisions.push(Run {
                range: at..cursor,
                key: if reclassed(run.range.clone(), at..cursor) { Arc::new(()) } else { run.key.clone() },
            });
            shift = at as isize - run.range.start as isize;
        }
        revisions.extend(runs(cursor, next.items.len()));
        self.revisions = revisions.into();
        self.items = next.items;
        self.boxes = next.boxes;
        self.places = next.places;
        self.bounds = next.bounds;
        self.forget_gone();
    }
    /// Nothing is selected or highlighted that is not there any more.
    fn forget_gone(&mut self) {
        if !self.selected.is_empty() || !self.highlighted.is_empty() {
            let mut apart = self.pieces_if(self.selected.iter().chain(self.highlighted.iter()).copied());
            apart.extend(self.cell_boxes.iter().map(|c| c.0));
            let places = self.places.clone();
            let places = places.get_or_init(|| places::Places::new(&self.items, &self.boxes));
            let live = |id: &u64| places.around(*id).is_some() || apart.contains(id);
            self.selected.retain(live);
            self.highlighted.retain(live);
        }
    }

    /// Replace all primitives belonging to each changed parent id. Existing
    /// slots keep painter order, new primitives append in engine order. A
    /// replacement wins if its id also appears in the deletion list.
    pub fn apply_delta(&mut self, removed_ids: &[u64], replacements: Vec<Item>) {
        use std::collections::VecDeque;
        if removed_ids.is_empty() && replacements.is_empty() {
            return;
        }
        self.state = 0;
        self.places = Default::default();
        let mut edits: IdMap<u64, VecDeque<usize>> = removed_ids
            .iter()
            .map(|id| (*id, VecDeque::new()))
            .collect();
        for (i, item) in replacements.iter().enumerate() {
            edits.entry(item.id).or_default().push_back(i);
        }
        let mut deleted_ids: IdSet = removed_ids.iter().copied().collect();
        for item in &replacements {
            deleted_ids.remove(&item.id);
        }
        let mut pending: Vec<_> = replacements.into_iter().map(Some).collect();
        let mut remove = Vec::new();
        let mut changed = Vec::new();
        for (i, item) in self.items.iter().enumerate() {
            if let Some(queue) = edits.get_mut(&item.id) {
                if let Some(j) = queue.pop_front() {
                    changed.push((i, pending[j].take().unwrap()));
                } else {
                    remove.push(i);
                }
            }
        }
        let mut revisions = self.revisions.to_vec();
        if !changed.is_empty() {
            let items = Arc::make_mut(&mut self.items);
            let boxes = Arc::make_mut(&mut self.boxes);
            for (i, item) in changed {
                boxes[i] = item.bounds();
                items[i] = item;
                let index = revisions.partition_point(|run| run.range.end <= i);
                revisions[index].key = Arc::new(());
            }
        }
        if !remove.is_empty() || pending.iter().any(Option::is_some) {
            let mut deleted = remove.into_iter().peekable();
            let mut items = Vec::with_capacity(self.items.len() + pending.len());
            let mut boxes = Vec::with_capacity(items.capacity());
            for (i, item) in self.items.iter().enumerate() {
                if deleted.next_if_eq(&i).is_none() {
                    items.push(item.clone());
                    boxes.push(self.boxes[i]);
                }
            }
            for item in pending.into_iter().flatten() {
                boxes.push(item.bounds());
                items.push(item);
            }
            self.revisions = revisions.into();
            let bounds = boxes.iter().copied().reduce(union);
            self.refresh_from(Scene {
                worksheet: self.worksheet.clone(),
                logos: self.logos.clone(),
                pictures: self.pictures.clone(),
                page_source: self.page_source.clone(),
                paper: self.paper,
                keep_fills: self.keep_fills,
                items: items.into(),
                boxes: boxes.into(),
                bounds,
                ..Scene::default()
            });
            return;
        }
        self.revisions = revisions.into();
        self.bounds = self.boxes.iter().copied().reduce(union);
        for id in deleted_ids {
            self.selected.remove(&id);
            self.highlighted.remove(&id);
        }
    }
    /// The bounds of each item.
    pub(crate) fn boxes(&self) -> &[Rect] {
        &self.boxes
    }
    pub fn items(&self) -> &[Item] {
        &self.items
    }
    pub fn bounds(&self) -> Rect {
        match (self.content_bounds(), self.paper) {
            (Some(content), Some(page)) => union(content, page),
            (content, page) => content.or(page).unwrap_or([-50., -50., 50., 50.]),
        }
    }
    pub fn content_bounds(&self) -> Option<Rect> {
        self.bounds.map(|b| self.shown(b))
    }
    /// Where a box around items is shown.
    pub(crate) fn shown(&self, [l, u, r, d]: Rect) -> Rect {
        let [x, y] = self.shift;
        [l + x, u + y, r + x, d + y]
    }
    /// Which place among the items is shown here.
    pub(crate) fn under(&self, [x, y]: XY) -> XY {
        [x - self.shift[0], y - self.shift[1]]
    }
    pub fn hide_paper(&mut self) {
        self.paper = None;
    }
    pub fn into_items(self) -> Vec<Item> {
        self.items.to_vec()
    }
    /// Highlight a probe from a sibling view. Two empty slices clear it.
    /// Returns whether the targets changed, so repeated pointer events need no repaint.
    pub fn set_probe(&mut self, ids: &[u64], nets: &[String]) -> bool {
        let ids: IdSet = ids.iter().copied().collect();
        let nets: IdSet = nets.iter().filter(|n| !n.is_empty()).map(|n| net_key(n)).collect();
        if ids.is_empty() && nets.is_empty() {
            return self.probe.take().is_some();
        }
        if self.probe.as_ref().is_some_and(|p| p.ids == ids && p.nets == nets) {
            return false;
        }
        let mut probe = Probe { ids, nets, indices: Vec::new() };
        probe.resolve(self);
        self.probe = Some(Arc::new(probe));
        true
    }
    /// Fit the visible probe alone, even while another net is highlighted locally.
    pub fn probe_bounds(&self) -> Option<Rect> {
        self.probe.as_ref()?.indices.iter().copied().filter(|&i| self.shows(i))
            .filter_map(|i| self.boxes.get(i).copied()).reduce(union).map(|b| self.shown(b))
    }
    /// Around all that stands out: of a part that is only its lit pads or highlighted pieces.
    pub fn lit_bounds(&self) -> Option<Rect> {
        let lit_held = self.held(&self.highlighted);
        self.items
            .iter()
            .enumerate()
            .filter(|(i, item)| self.stands_out_held(*i, item, &lit_held))
            .filter_map(|(i, _)| self.boxes.get(i).copied())
            .reduce(union)
            .map(|b| self.shown(b))
    }
    /// Which shapes belong to these: all of an item, or only what is drawn of a piece.
    pub fn held(&self, ids: &IdSet) -> Held {
        // A copy of the whole set is much less work than another set of the same.
        if !ids.iter().any(|id| crate::engine::is_piece(*id)) {
            return Held { whole: ids.clone(), places: IdSet::default() };
        }
        let whole = ids.iter().copied().filter(|id| !crate::engine::is_piece(*id)).collect();
        Held { whole, places: self.pieces.iter().filter(|p| ids.contains(&p.1)).map(|p| p.0).collect() }
    }
    /// The shapes of these, each with its place.
    pub fn among(&self, ids: &IdSet) -> impl Iterator<Item = (usize, &Item)> {
        let held = self.held(ids);
        self.items.iter().enumerate().filter(move |(i, item)| held.has(*i, item))
    }
    pub fn bounds_of(&self, ids: &[u64]) -> Option<Rect> {
        let set: IdSet = ids.iter().copied().collect();
        let whole = set.iter().filter_map(|&id| self.places().around(id).map(|b| self.dropped_box(id, b)));
        let apart = if set.iter().any(|id| crate::engine::is_piece(*id)) { &self.pieces[..] } else { &[] };
        let pieces = apart.iter().filter(|p| set.contains(&p.1)).filter_map(|p| self.boxes.get(p.0 as usize).copied());
        let shapes = whole.chain(pieces);
        let cells = self
            .cell_boxes
            .iter()
            .filter(|c| set.contains(&c.0))
            .map(|&(_, corners)| quad_rect(corners));
        shapes.chain(cells).reduce(union).map(|b| self.shown(b))
    }
    pub fn selection_bounds(&self) -> Option<Rect> {
        let shapes = self.among(&self.selected).map(|(i, _)| self.boxes[i]);
        let cells = self
            .cell_boxes
            .iter()
            .filter(|c| self.selected.contains(&c.0))
            .map(|&(_, corners)| quad_rect(corners));
        shapes.chain(cells).reduce(union).map(|b| self.shown(b))
    }
}

pub(crate) fn rotated_cell_corners(center: [f64; 2], half: [f64; 2], angle_deg: f64) -> [[f64; 2]; 4] {
    let (s, c) = angle_deg.to_radians().sin_cos();
    let local = [
        [-half[0], -half[1]],
        [half[0], -half[1]],
        [half[0], half[1]],
        [-half[0], half[1]],
    ];
    local.map(|[lx, ly]| [center[0] + lx * c + ly * s, center[1] - lx * s + ly * c])
}

fn quad_rect(pts: [[f64; 2]; 4]) -> Rect {
    let mut r = at(pts[0]);
    for p in &pts[1..] {
        r = union(r, at(*p));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lit_bounds_are_of_the_net_and_not_of_the_whole_part() {
        let item = |x| Item { id: 1, layer: 0, color: 0xffffffff, shape: Shape::Circle([x, 0.], 1., 0.) };
        let mut scene = Scene::new(vec![item(1.), item(6.)]);
        scene.nets = [net_key("A"), net_key("B")].into();
        assert_eq!(scene.lit_bounds(), None);
        scene.lit_nets.insert(net_key("B"));
        assert_eq!(scene.lit_bounds(), Some([5., -1., 7., 1.]));
        scene.highlighted.insert(1);
        assert_eq!(scene.lit_bounds(), Some([0., -1., 7., 1.]));
    }
    #[test]
    fn probing_a_piece_survives_reordering_without_touching_local_state() {
        let item = |id, x| Item { id, layer: 0, color: 0xffffffff, shape: Shape::Circle([x, 0.], 1., 0.) };
        let pin = (1 << 51) | 3;
        let mut scene = Scene::new(vec![item(1, 0.), item(1, 5.), item(1, 7.), item(2, 30.)]);
        scene.pieces = [(1, pin), (2, pin)].into();
        scene.selected.insert(2);
        scene.highlighted.insert(1);
        let original = scene.clone();
        assert!(scene.set_probe(&[pin], &[]));
        assert!(!scene.set_probe(&[pin, pin], &[]));
        assert_eq!(scene.probe_bounds(), Some([4., -1., 8., 1.]));
        assert_eq!(original.probe_bounds(), None);
        let mut next = Scene::new(vec![item(1, 9.), item(2, 30.), item(1, 40.)]);
        next.pieces = [(0, pin)].into();
        next.nets = [0, net_key("A"), net_key("B")].into();
        scene.refresh_from(next);
        assert_eq!(scene.probe_bounds(), Some([8., -1., 10., 1.]));
        assert!(scene.set_probe(&[], &["A".into()]));
        assert_eq!(scene.probe_bounds(), Some([29., -1., 31., 1.]));
        assert!(scene.set_probe(&[pin], &["A".into()]));
        assert_eq!(scene.probe_bounds(), Some([8., -1., 31., 1.]));
        scene.hidden.insert(0);
        assert_eq!(scene.probe_bounds(), None);
        scene.hidden.clear();
        assert!(scene.set_probe(&[1], &[]));
        assert_eq!(scene.probe_bounds(), Some([8., -1., 41., 1.]));
        assert!(scene.set_probe(&[], &[]));
        assert!(!scene.set_probe(&[], &[]));
        assert_eq!(scene.selected, original.selected);
        assert_eq!(scene.highlighted, original.highlighted);
    }
    #[test]
    fn highlighting_a_piece_survives_reordering_and_leaves_parent_dark() {
        let item = |id, x| Item { id, layer: 0, color: 0xffffffff, shape: Shape::Circle([x, 0.], 1., 0.) };
        let pin = (1 << 51) | 3;
        let other_pin = (1 << 51) | 4;
        let mut scene = Scene::new(vec![item(1, 0.), item(1, 5.), item(1, 7.), item(1, 30.)]);
        scene.pieces = [(1, pin), (2, pin), (3, other_pin)].into();
        scene.highlighted.insert(pin);
        assert_eq!(scene.lit_bounds(), Some([4., -1., 8., 1.]));
        let mut next = Scene::new(vec![item(1, 9.), item(1, 30.), item(1, 40.)]);
        next.pieces = [(0, pin), (1, other_pin)].into();
        scene.refresh_from(next);
        assert_eq!(scene.lit_bounds(), Some([8., -1., 10., 1.]));
    }
    #[test]
    fn selection_includes_every_piece_of_a_pad() {
        let item = |shape| Item {
            id: 1,
            layer: 0,
            color: 0xffffffff,
            shape,
        };
        let mut scene = Scene::new(vec![
            item(Shape::Rect([2., 3.], [4., 2.], 90., 0.2)),
            item(Shape::Circle([2., 3.], 0.5, 0.)),
        ]);
        assert!(scene.selection_bounds().is_none());
        scene.selected.insert(1);
        let b = scene.selection_bounds().unwrap();
        for (x, want) in b.into_iter().zip([1., 1., 3., 5.]) {
            assert!((x - want).abs() < 1e-8);
        }
    }
}

/// Isolated process only, as GPUI's headless platform switch is global.
/// Exercises actual GPUI layout and paint, without any GPU presentation.
#[cfg(all(test, target_os = "linux"))]
#[test]
#[ignore = "run separately with --ignored and a temporary HOME"]
fn headless_camera_stream() {
    use gpui::{
        AnyWindowHandle, AppContext, Application, Bounds, WindowBounds, WindowOptions, point, px,
        size,
    };
    use std::time::{Duration, Instant};
    struct Surface(Viewport, Scene);
    impl gpui::Render for Surface {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            render(&self.0, &self.1)
        }
    }
    gpui::enable_headless_windows();
    Application::headless().run(|cx| {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1280.), px(800.)));
        let scene = Scene::new(
            (0..2049)
                .map(|i| Item {
                    id: i,
                    layer: 0,
                    color: 0xc83434ff,
                    shape: Shape::Rect([(i % 64) as f64, (i / 64) as f64], [0.8, 0.6], 45., 0.1),
                })
                .collect(),
        );
        // Optionally exercise a real Blood scene on the document thread.
        let (scene, prepared) = std::thread::spawn(move || {
            let scene = if let Some(path) = std::env::var_os("KB_TEST_BOARD") {
                crate::engine::Document::open(std::path::Path::new(&path))
                    .unwrap()
                    .scene()
                    .unwrap()
            } else {
                scene
            };
            let start = Instant::now();
            let prepared = prepare(&scene, [0., 0., 1280., 800.]);
            eprintln!(
                "Prepared {} items in {:?}",
                scene.items.len(),
                start.elapsed()
            );
            (scene, prepared)
        })
        .join()
        .unwrap();
        let count = scene.items.len();
        assert!(count > 0);
        let mut view = Viewport::default();
        view.adopt(prepared);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| Surface(view.clone(), scene)),
            )
            .unwrap();
        AnyWindowHandle::from(window)
            .update(cx, |_, w, cx| {
                w.refresh();
                w.draw(cx).clear();
            })
            .unwrap();
        assert!(
            view.frame_stats().complete,
            "prepared view streamed on first draw"
        );
        assert_eq!(view.frame_stats().items, count);
        let mut samples = Vec::new();
        let mut elapsed = Vec::new();
        for i in 0..25 {
            window
                .update(cx, |s, _, _| {
                    if i % 5 == 0 {
                        s.0.zoom(point(px(430.), px(260.)), 1.08);
                    } else {
                        s.0.pan([4., -2.]);
                    }
                })
                .unwrap();
            let before = view.frame_stats().frames;
            let start = Instant::now();
            loop {
                AnyWindowHandle::from(window)
                    .update(cx, |_, w, cx| {
                        w.refresh();
                        w.draw(cx).clear();
                    })
                    .unwrap();
                let stats = view.frame_stats();
                assert!(stats.frames > before);
                if stats.complete {
                    assert_eq!(stats.items, count);
                    samples.push(stats.paint_time);
                    elapsed.push(start.elapsed());
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::yield_now();
            }
        }
        samples.sort();
        elapsed.sort();
        eprintln!(
            "Time to complete headless draw p50 {:?}, p95 {:?}",
            elapsed[12], elapsed[23]
        );
        eprintln!("CPU paint p50 {:?}, p95 {:?}", samples[12], samples[23]);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
    });
}

#[test]
fn a_changed_scene_is_the_same_as_a_new_one() {
    let dot = |id: u64, x: f64| Item { id, layer: 0, color: 1, shape: Shape::Circle([x, 0.], 1., 0.) };
    let like = |scene: &Scene| {
        let whole = Scene::new(scene.items().to_vec());
        assert!(scene.boxes() == whole.boxes() && scene.bounds == whole.bounds);
    };
    let first = Scene::new((0..3000).map(|i| dot(i, i as f64)).collect());
    let mut shown = first.clone();
    let key = |scene: &Scene, run: usize| Arc::as_ptr(&scene.revisions[run].key);
    let keys: Vec<_> = (0..3).map(|run| key(&shown, run)).collect();
    // The last one was the edge: the bounds shrink. The first says nothing new.
    let second = first.patched(vec![(0, dot(0, 0.)), (2999, dot(2999, 5.))], None);
    like(&second);
    assert_eq!(second.dirty[..], [2999]);
    shown.refresh_from(second.clone());
    assert!(shown.items() == second.items() && shown.bounds == second.bounds);
    assert_eq!([0, 1].map(|run| key(&shown, run)), keys[..2]);
    assert!(key(&shown, 2) != keys[2]);
    // Nobody has the first any more, so its memory is taken, with what the second changed put right.
    let memory = first.items.as_ptr();
    let third = second.patched(vec![(7, dot(7, 9000.))], Some(first));
    like(&third);
    assert_eq!(third.items.as_ptr(), memory);
    assert!(third.items()[2999] == dot(2999, 5.) && third.items()[7] == dot(7, 9000.));
    // The second is still on show and stays as it is.
    let fourth = third.patched(vec![(8, dot(8, 1.))], Some(second.clone()));
    like(&fourth);
    assert!(fourth.items.as_ptr() != second.items.as_ptr() && shown.items() == second.items());
    // A list that is not the next after what is shown is compared, not trusted.
    shown.refresh_from(fourth.clone());
    assert!(shown.items() == fourth.items() && shown.bounds == fourth.bounds);
    shown.apply_delta(&[], vec![dot(3, 2.)]);
    let fifth = fourth.patched(vec![(9, dot(9, 1.))], None);
    shown.refresh_from(fifth.clone());
    assert!(shown.items() == fifth.items());
}

#[test]
fn an_item_of_another_class_is_drawn_anew() {
    let dots = |n: u64| (0..n).map(|id| Item { id, layer: 0, color: 1, shape: Shape::Circle([id as f64, 0.], 1., 0.) }).collect::<Vec<_>>();
    let classes = |n: usize, text: usize| -> Arc<[u16]> { (0..n).map(|i| if i == text { class::TEXT } else { class::VALUES }).collect() };
    let keys = |scene: &Scene| scene.revisions.iter().map(|run| Arc::as_ptr(&run.key)).collect::<Vec<_>>();
    let differ = |a: &[*const ()], b: &[*const ()]| a.iter().zip(b).map(|(a, b)| a != b).collect::<Vec<_>>();
    let mut first = Scene::new(dots(3000));
    first.classes = classes(3000, 5);
    let mut shown = first.clone();
    // Changed in place, with the same shapes.
    let old = shown.clone();
    let mut next = first.patched(vec![], None);
    next.classes = classes(3000, 2999);
    shown.refresh_from(next);
    assert_eq!(differ(&keys(&old), &keys(&shown)), [true, false, true]);
    // A list made anew, with the same shapes.
    let old = shown.clone();
    let mut next = Scene::new(dots(3000));
    next.classes = classes(3000, 1500);
    shown.refresh_from(next);
    assert_eq!(differ(&keys(&old), &keys(&shown)), [false, true, true]);
    // And with one more at the end.
    let old = shown.clone();
    let mut next = Scene::new(dots(3001));
    next.classes = classes(3001, 0);
    shown.refresh_from(next);
    assert_eq!(differ(&keys(&old), &keys(&shown))[..2], [true, true]);
    // The same classes in another list change nothing.
    let old = shown.clone();
    let mut next = Scene::new(dots(3001));
    next.classes = classes(3001, 0);
    shown.refresh_from(next);
    assert_eq!(keys(&old), keys(&shown));
}

/// Parse a KiCad `.kicad_pro` CSS color (`rgb(r, g, b)` or `rgba(r, g, b, a)`) into RRGGBBAA,
/// returning `None` for unspecified/transparent colors (`a == 0`).
fn parse_kicad_css_color(text: &str) -> Option<u32> {
    let inside = text.split_once('(')?.1.split_once(')')?.0;
    let parts: Vec<f64> = inside.split(',').map(|s| s.trim().parse()).collect::<Result<_, _>>().ok()?;
    let r = parts.first()?.clamp(0., 255.).round() as u32;
    let g = parts.get(1)?.clamp(0., 255.).round() as u32;
    let b = parts.get(2)?.clamp(0., 255.).round() as u32;
    let a = (parts.get(3).copied().unwrap_or(1.).clamp(0., 1.) * 255.).round() as u32;
    (a > 0).then_some((r << 24) | (g << 16) | (b << 8) | a)
}

/// Parsed `.kicad_pro` PCB net/netclass color rules, cached across refreshes by file stamp.
#[derive(Clone, Debug, Default)]
pub struct PcbNetColorRules {
    explicit: HashMap<String, u32>,
    classes: Vec<(String, i64, Option<u32>)>,
    assigned: HashMap<String, Vec<String>>,
    patterns: Vec<(String, regex::Regex)>,
}

impl PcbNetColorRules {
    pub fn parse(project_json: &str) -> Self {
        let Ok(val) = crate::engine::jsonc::parse(project_json.as_bytes()) else {
            return Self::default();
        };
        let Some(ns) = val.get("net_settings") else {
            return Self::default();
        };
        let mut explicit = HashMap::new();
        if let Some(obj) = ns.get("net_colors").and_then(|v| v.as_object()) {
            for (name, c) in obj {
                if let Some(rgba) = c.as_str().and_then(parse_kicad_css_color) {
                    explicit.insert(name.clone(), rgba);
                }
            }
        }
        let mut classes = Vec::new();
        if let Some(arr) = ns.get("classes").and_then(|v| v.as_array()) {
            for c in arr {
                let Some(name) = c.get("name").and_then(|v| v.as_str()) else { continue };
                let prio = c.get("priority").and_then(|v| v.as_i64()).unwrap_or(0);
                let color = c.get("pcb_color").and_then(|v| v.as_str()).and_then(parse_kicad_css_color);
                classes.push((name.to_owned(), prio, color));
            }
        }
        classes.sort_by(|a, b| {
            let a_def = a.0 == "Default";
            let b_def = b.0 == "Default";
            a_def.cmp(&b_def).then_with(|| a.1.cmp(&b.1)).then_with(|| a.0.cmp(&b.0))
        });
        let mut assigned = HashMap::new();
        if let Some(obj) = ns.get("netclass_assignments").and_then(|v| v.as_object()) {
            for (name, list) in obj {
                if let Some(arr) = list.as_array() {
                    let items: Vec<String> = arr.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
                    if !items.is_empty() {
                        assigned.insert(name.clone(), items);
                    }
                }
            }
        }
        let mut patterns = Vec::new();
        if let Some(arr) = ns.get("netclass_patterns").and_then(|v| v.as_array()) {
            for p in arr {
                if let (Some(pat), Some(nc)) = (
                    p.get("pattern").and_then(|v| v.as_str()),
                    p.get("netclass").and_then(|v| v.as_str()),
                ) && let Some(re) = crate::engine::net_pattern(pat)
                {
                    patterns.push((nc.to_owned(), re));
                }
            }
        }
        Self { explicit, classes, assigned, patterns }
    }

    pub fn is_empty(&self) -> bool {
        self.explicit.is_empty() && self.classes.iter().all(|(_, _, c)| c.is_none())
    }

    pub fn resolve_name(&self, name: &str) -> Option<u32> {
        if name.is_empty() {
            return None;
        }
        if let Some(&c) = self.explicit.get(name) {
            return Some(c);
        }
        let mut member_of: HashSet<&str> = HashSet::new();
        if let Some(list) = self.assigned.get(name) {
            for item in list {
                member_of.insert(item.as_str());
            }
        }
        for (nc, re) in &self.patterns {
            if re.is_match(name) {
                member_of.insert(nc.as_str());
            }
        }
        self.classes
            .iter()
            .find_map(|(nc, _, col)| (nc == "Default" || member_of.contains(nc.as_str())).then_some(*col).flatten())
    }

    /// Resolve only nets not yet present in `resolved`, inserting any resolved color into `out`.
    pub fn resolve_missing(&self, names: &[String], resolved: &mut IdSet, out: &mut IdMap<u64, u32>) {
        for name in names {
            if name.is_empty() {
                continue;
            }
            let key = net_key(name);
            if !resolved.insert(key) {
                continue;
            }
            if let Some(c) = self.resolve_name(name) {
                out.insert(key, c);
            }
        }
    }
}

/// Resolve per-net PCB colors from a `.kicad_pro` JSON document (`pcb_painter.cpp:489-508`):
/// 1. Explicit net override in `net_settings.net_colors[net]`,
/// 2. Effective netclass `pcb_color` (by `netclass_assignments`, `netclass_patterns`, then `Default`),
/// 3. Absent if uncolored (so copper keeps its layer color and ratsnest keeps its default color).
pub fn pcb_net_colors(project_json: &str, net_names: &[String]) -> IdMap<u64, u32> {
    let rules = PcbNetColorRules::parse(project_json);
    let mut resolved = IdSet::default();
    let mut out = IdMap::default();
    rules.resolve_missing(net_names, &mut resolved, &mut out);
    out
}

#[test]
fn pcb_net_colors_resolves_explicit_then_class_and_leaves_uncolored_absent() {
    let pro = r#"{
        // JSONC project comment must not disable net colors
        "net_settings": {
            "classes": [
                { "name": "Default", "priority": 0, "pcb_color": "rgba(0, 0, 0, 0)" },
                { "name": "Red", "priority": 1, "pcb_color": "rgb(255, 0, 0)" },
                { "name": "Blue", "priority": 2, "pcb_color": "rgb(0, 0, 255)" }
            ],
            "net_colors": {
                "VCC": "rgb(0, 255, 0)"
            },
            "netclass_assignments": {
                "VCC": ["Red"],
                "GND": ["Red"]
            },
            "netclass_patterns": [
                { "pattern": "GND", "netclass": "Blue" }
            ]
        }
    }"#;
    let names = vec!["VCC".into(), "GND".into(), "SIG".into()];
    let map = pcb_net_colors(pro, &names);
    assert_eq!(map.get(&net_key("VCC")).copied(), Some(0x00ff00ff)); // explicit override beats class color
    assert_eq!(map.get(&net_key("GND")).copied(), Some(0xff0000ff)); // priority 1 (Red) beats priority 2 (Blue)
    assert_eq!(map.get(&net_key("SIG")).copied(), None); // uncolored stays absent
}

#[test]
fn shape_arc_bounds_use_exact_swept_extrema_instead_of_full_circle() {
    let mk = |c, r, start, sweep, w| Item {
        id: 1,
        layer: 0,
        color: 0,
        shape: Shape::Arc(c, r, start, sweep, w),
    };
    // Quarter-circle from (105, 60) via (103, 64) to (100, 65), center (100, 60), r=5, w=0.2:
    // start=0 deg, sweep=-90 deg (Y-down PCB -> cy - r*sin).
    let q4 = mk([100.0, 60.0], 5.0, 0.0, -90.0, 0.2).bounds();
    assert!((q4[0] - 99.9).abs() < 1e-9 && (q4[2] - 105.1).abs() < 1e-9, "x={q4:?}");
    assert!((q4[1] - 59.9).abs() < 1e-9 && (q4[3] - 65.1).abs() < 1e-9, "y={q4:?}");

    // Positive sweep crossing 90 deg (top of screen: cy - r): 45 deg -> 135 deg, r=10, w=0.
    let top = mk([0.0, 0.0], 10.0, 45.0, 90.0, 0.0).bounds();
    let s45 = 10.0 * std::f64::consts::FRAC_1_SQRT_2;
    assert!((top[0] - (-s45)).abs() < 1e-9 && (top[2] - s45).abs() < 1e-9);
    assert!((top[1] - (-10.0)).abs() < 1e-9 && (top[3] - (-s45)).abs() < 1e-9);

    // Gentle shallow arc around 0 deg (like curved CH4 track): must NOT include x = cx - r.
    let shallow = mk([50.0, 100.0], 50.5, 11.42, -22.84, 0.2).bounds();
    assert!(shallow[0] > 99.0 && shallow[2] < 101.0, "shallow arc must stay tight: {shallow:?}");

    // Full 360 deg arc falls back to full circle bounds.
    let full = mk([10.0, 20.0], 5.0, 0.0, 360.0, 0.4).bounds();
    assert!((full[0] - 4.8).abs() < 1e-9 && (full[2] - 15.2).abs() < 1e-9);
    assert!((full[1] - 14.8).abs() < 1e-9 && (full[3] - 25.2).abs() < 1e-9);
}
