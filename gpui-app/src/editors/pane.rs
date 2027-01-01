//! `KicadBloodPane`: the whole editor as one GPUI view, for the standalone window and for embedding
//! in Backplane. Keys, menus and IPC requests all end in the same methods here.
use super::align::{self, AlignOp};
use super::board_setup::{self, BoardSetup};
use super::keymap::{self, Command, Kind};
use super::library::{LibDoc, LibraryEditor, LibraryEvent};
use super::import_project::{self, ImportProject};
use super::older_version::{self, OlderVersion};
use super::project::{self, ProjectManager};
use super::rotation::Pressed;
use super::schematic_dialogs::{
    self, AnnotateAction, AnnotateDialogState, SpiceCancel, SpiceRunGuard, SpiceSimAction,
    SpiceSimState, UpdatePcbAction, UpdatePcbDialogState,
};
use super::schematic_hierarchy::{self, Followed, HierarchyAction, HierarchyNavState, HierarchyTree};
use super::shared::{self, Shared};
use super::design_block_panel::{
    self, BlockDeleteDialog, BlockPropertiesDialog, DesignBlockPanelAction, DesignBlockPanelState,
};
use super::design_block_write::{self, WriteError};
use super::symbol_browser::{self, SymbolBrowserAction, SymbolBrowserState};
use super::arc_draw::{self, ArcDraw};
use super::arc_edit::ArcEdit;
use super::line_modes::Lines;
use super::track_corners::Corners;
use super::tools::{Becomes, Helper, PutOn, Edit, GraphicKind, Plate, Keepout, LabelKind, Lead, Mirror, Mode, Mods, Picker, Start, Starts, Tools, ViaSpans, elbow45};
use crate::canvas::{self, Rect, Scene, Viewport, XY};
use crate::editors::tune::{self, Tuned};
use crate::editors::pair::{PairLead, PairLeg, PairStart, Two};
use crate::engine::LengthUnit;
use crate::engine::{BoardUpdate, Child, Document, FILL_STALE, is_pad, is_sheet_field, LayerInfo, Numbering, Loose, Pivot, dimensions, Report, Unrouted, agents::{self, Claim}};
use crate::coedit::{ActorPresence, HUMAN_ACTOR_ID, actor_color_rgb};
use crate::ipc::{Address, IpcBridge, IpcClient, IpcCommand, IpcEnvelope};
use crate::nng::progress::{self, Job};
use crate::theme::Theme;
use crate::tracked::Tracked;
use crate::ui::{self, ChromeMode, EditorMode, ToolKind, UiAction, UiCallback, UiState};
use crate::viewer3d;
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[path = "notices.rs"]
mod notices;
#[path = "pane/actions.rs"]
mod actions;
#[path = "pane/autoplace.rs"]
mod autoplace;
#[path = "pane/datasheet.rs"]
mod datasheet;
#[path = "pane/edit_in_library.rs"]
mod edit_in_library;
#[path = "pane/comment.rs"]
pub mod comment;
#[path = "pane/events.rs"]
mod events;
mod host_events;
/// Files that someone else changes while they are open.
mod watch;
/// Further windows of the system, with panes of their own.
pub mod windows;
#[path = "pane/graphics.rs"]
pub mod graphics;
#[path = "pane/change_footprint.rs"]
mod change_footprint;
#[path = "pane/back_annotate.rs"]
mod back_annotate;
#[path = "pane/change_symbol.rs"]
mod change_symbol;
#[path = "pane/clipboard.rs"]
mod clipboard;
#[path = "pane/new_copies.rs"]
mod new_copies;
#[path = "pane/pin_library.rs"]
mod pin_library;
#[path = "pane/sheet_clipboard.rs"]
mod sheet_clipboard;
#[path = "pane/routing.rs"]
mod routing;
#[path = "pane/spread.rs"]
mod spread;

mod retrack;
mod unseen;
mod net_tree;
pub use routing::Sort as ViaSort;
#[cfg(test)]
#[path = "pane/board_setup_window_tests.rs"]
mod board_setup_window_tests;
#[cfg(test)]
#[path = "pane/rule_matches_window_tests.rs"]
mod rule_matches_window_tests;
#[path = "pane/bulk.rs"]
mod bulk;
#[path = "pane/schematic_setup.rs"]
mod schematic_setup;
#[path = "pane/multichannel.rs"]
mod multichannel;
#[path = "pane/symbol_fields.rs"]
mod symbol_fields;
#[path = "pane/print.rs"]
mod print;
#[path = "pane/side_panels.rs"]
mod side_panels;
#[path = "pane/staged.rs"]
mod staged;
#[path = "pane/statistics.rs"]
mod statistics;
mod append_board;
mod import_sheet;
mod export_cmp;
mod export_rpt;
mod footprint_associations;
mod library_diff;
mod symbol_checker;
mod footprint_checker;
mod footprint_users;
mod library_fields_table;
mod compare_file;
mod syntax_help;
mod hotkeys_help;
mod export_footprints;
mod export_symbols;
mod characteristics_table;
mod board_structure;
mod microwave;
mod remote_symbols;
mod team_library;
mod net_chain_edit;
mod footprint_wizard;
mod api_plugins;
mod embedded_files;
#[path = "pane/table_select.rs"]
mod table_select;
#[path = "pane/models_3d_embed.rs"]
mod models_3d_embed;
#[path = "pane/load_board_fp.rs"]
mod load_board_fp;
#[path = "pane/board_bom_fields.rs"]
mod board_bom_fields;
mod net_chain_highlight;
mod terminal_pad;
mod sim_exclusions;
mod geometric_constraints;
mod smart_guides;
mod snap_inference;
mod snap_resolver;
mod sub_grids;
mod constraint_solver;
mod op_overlay;
mod repair_board;
#[path = "pane/rule_matches.rs"]
mod rule_matches;
#[path = "pane/resolution.rs"]
mod resolution;
#[path = "pane/em_sim.rs"]
pub(crate) mod em_sim;
#[path = "pane/em_sim_view.rs"]
mod em_sim_view;
#[path = "pane/em_plot.rs"]
mod em_plot;
#[path = "pane/sync_pins.rs"]
mod sync_pins;
#[path = "pane/text_variables.rs"]
mod text_variables;
#[path = "pane/sheet_pages.rs"]
mod sheet_pages;
#[path = "pane/chosen_footprint.rs"]
mod chosen_footprint;
#[path = "pane/placing.rs"]
mod placing;
#[path = "pane/several.rs"]
mod several;
#[path = "pane/net_classes.rs"]
mod net_classes;
#[path = "pane/relabel.rs"]
mod relabel;
#[path = "pane/sheet_tools.rs"]
mod sheet_tools;
#[path = "pane/optimize_tracks.rs"]
mod optimize_tracks;
#[path = "pane/corner_modes.rs"]
mod corner_modes;
#[path = "pane/custom_sizes.rs"]
mod custom_sizes;
#[path = "pane/line_width.rs"]
mod line_width;
#[path = "pane/sketch_route.rs"]
mod sketch_route;
#[path = "pane/finish_route.rs"]
pub(crate) mod finish_route;
#[path = "pane/history.rs"]
mod history;
#[path = "pane/reshape.rs"]
mod reshape;
#[path = "pane/whole.rs"]
mod whole;
#[path = "pane/zones.rs"]
mod zones;
#[path = "pane/origins.rs"]
mod origins;
#[path = "pane/hidden_nets.rs"]
pub(super) mod hidden_nets;
#[path = "pane/mirror_axis.rs"]
mod mirror_axis;
mod interactive_offset;
mod by_reference;
mod increment;
#[cfg(all(test, target_os = "linux"))]
mod increment_tests;
mod pack;
#[path = "pane/cross_probe.rs"]
mod cross_probe;
mod find;
mod show_frame;
#[path = "pane/live_probe.rs"]
pub mod live_probe;
#[path = "pane/revert.rs"]
mod revert;
#[path = "pane/upgrade_format.rs"]
mod upgrade_format;
#[path = "pane/saving.rs"]
mod saving;
#[cfg(test)]
#[path = "pane/save_older_engine_tests.rs"]
mod save_older_engine_tests;
#[path = "pane/tabs.rs"]
pub mod tabs;
mod replace;
mod page_settings;
#[path = "pane/transactions.rs"]
mod transactions;
mod idf;
#[path = "pane/plan.rs"]
mod plan;
#[path = "pane/help_links.rs"]
mod help_links;
#[path = "pane/local_history.rs"]
mod local_history;
#[path = "pane/rescue_autosave.rs"]
mod rescue_autosave;
#[path = "pane/version_control.rs"]
mod version_control;
#[path = "pane/choices.rs"]
mod choices;
#[path = "pane/kept_router.rs"]
mod kept_router;
#[path = "pane/first_key.rs"]
mod first_key;
#[path = "pane/search_rows.rs"]
mod search_rows;
#[path = "pane/search_panel.rs"]
mod search_panel;
#[path = "pane/review_ipc.rs"]
mod review_ipc;
#[path = "tool_options.rs"]
mod tool_options;
pub(super) fn shown_length(mm: f64, unit: LengthUnit) -> String {
    tool_options::shown(mm, unit)
}
use tool_options::Opt;

pub struct Options {
    /// Process start, the zero of every startup timing.
    pub started: Instant,
    /// A `.kicad_pro`, `.kicad_sch` or `.kicad_pcb` to open.
    pub path: Option<PathBuf>,
    /// Unix socket to serve IPC on; in-process clients work without one.
    pub socket: Option<PathBuf>,
    /// Print each startup timing to stderr as a JSON line.
    pub timings: bool,
}

/// Action mapped to a scroll wheel input (`wheel`, `shift-wheel`, `ctrl-wheel`, `alt-wheel`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollAction {
    None,
    Zoom,
    Pan,
    PanH,
    PanV,
}

/// Host-configurable mouse wheel & trackpad gesture preferences (matching Backplane's `mousecfg::plot()`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanvasInputPrefs {
    /// Two-finger trackpad scroll (`ScrollDelta::Pixels`) pans; with Ctrl/Cmd it zooms.
    pub scroll_pans: bool,
    /// Trackpad pinch (`PinchEvent`) zooms at the pointer.
    pub pinch_zoom: bool,
    /// Invert zoom direction on wheel and pinch.
    pub invert_zoom: bool,
    /// Invert pan direction on trackpad and wheel pan.
    pub invert_pan: bool,
    pub wheel: ScrollAction,
    pub shift_wheel: ScrollAction,
    pub ctrl_wheel: ScrollAction,
    pub alt_wheel: ScrollAction,
}

impl Default for CanvasInputPrefs {
    fn default() -> Self {
        // KiCad 10 defaults: wheel zooms, Shift+wheel pans vertically, Ctrl/Cmd+wheel pans horizontally,
        // trackpad two-finger scroll pans, trackpad pinch zooms.
        Self {
            scroll_pans: true,
            pinch_zoom: true,
            invert_zoom: false,
            invert_pan: false,
            wheel: ScrollAction::Zoom,
            shift_wheel: ScrollAction::PanV,
            ctrl_wheel: ScrollAction::PanH,
            alt_wheel: ScrollAction::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ScrollStep {
    None,
    Pan([f64; 2]),
    Zoom(f64),
}

fn scroll_zoom_factor(wheel: bool, y: f64, invert: bool) -> f64 {
    let sign = if invert { -1.0 } else { 1.0 };
    let d = if wheel { y * 16.0 } else { y } * sign;
    (1.0 + d * 0.0015).clamp(0.5, 2.0)
}

fn resolve_scroll(
    prefs: CanvasInputPrefs,
    shift: bool,
    ctrl: bool,
    alt: bool,
    wheel: bool,
    dx: f64,
    dy: f64,
) -> ScrollStep {
    const PAN_LINE: f64 = 40.0;
    let pan_sign = if prefs.invert_pan { -1.0 } else { 1.0 };
    if !wheel && prefs.scroll_pans {
        return if ctrl {
            ScrollStep::Zoom(scroll_zoom_factor(false, dy, prefs.invert_zoom))
        } else {
            ScrollStep::Pan([dx * pan_sign, dy * pan_sign])
        };
    }
    let action = if shift {
        prefs.shift_wheel
    } else if ctrl {
        prefs.ctrl_wheel
    } else if alt {
        prefs.alt_wheel
    } else {
        prefs.wheel
    };
    let k = if wheel { PAN_LINE } else { 1.0 };
    match action {
        ScrollAction::Zoom => ScrollStep::Zoom(scroll_zoom_factor(wheel, dy, prefs.invert_zoom)),
        ScrollAction::Pan => ScrollStep::Pan([dx * k * pan_sign, dy * k * pan_sign]),
        ScrollAction::PanH => ScrollStep::Pan([(if dx != 0.0 { dx } else { dy }) * k * pan_sign, 0.0]),
        ScrollAction::PanV => ScrollStep::Pan([0.0, (if dy != 0.0 { dy } else { dx }) * k * pan_sign]),
        ScrollAction::None => ScrollStep::None,
    }
}

fn resolve_pinch(prefs: CanvasInputPrefs, delta: f32) -> Option<f64> {
    if !prefs.pinch_zoom || !delta.is_finite() {
        return None;
    }
    let raw = (1.0 + f64::from(delta)).clamp(0.5, 2.0);
    let factor = if prefs.invert_zoom { 1.0 / raw } else { raw };
    if (factor - 1.0).abs() < 1e-6 {
        None
    } else {
        Some(factor)
    }
}

/// The parts, nets and number of zones that `studio_outline` read last.
type Outlined = (Rc<Vec<ui::OutlinePart>>, Rc<Vec<String>>, usize);
/// What they were read of: the page, the document, its revision and the use of the sheet.
type OutlineOf = (EditorMode, u64, u64, String);
/// The lists as they are kept, not copies of them, when `fits` says so of what they are of.
fn outlined(kept: &Option<(OutlineOf, Outlined)>, fits: impl FnOnce(&OutlineOf) -> bool) -> Option<Outlined> {
    kept.as_ref().filter(|k| fits(&k.0)).map(|k| k.1.clone())
}

/// The person wants another page than the one that the host keeps the pane on (`KicadBloodPane::lock_page`). The host
/// shows its own view of that page, or lets the pane go there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageWanted(pub EditorMode);
impl EventEmitter<PageWanted> for KicadBloodPane {}

/// The page to show when `to` is asked for, and the one to tell the host of when that is another.
fn page_for(locked: Option<EditorMode>, to: EditorMode) -> (EditorMode, Option<EditorMode>) {
    match locked {
        Some(kept) if kept != to => (kept, Some(to)),
        _ => (to, None),
    }
}

/// Which of its own bars and panels a pane draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Bars {
    tabs: bool,
    top: bool,
    crumbs: bool,
    rail: bool,
    /// Hierarchy, layers, properties, filter, checks, nets and plan: those that `UiState` or the outline tells of.
    panels: bool,
    status: bool,
}
impl Bars {
    /// `own_window`: in a further window that the editor opened itself, where the host draws nothing.
    fn of(mode: ChromeMode, own_window: bool, asked: crate::nng::chrome::Chrome) -> Self {
        let own = mode == ChromeMode::Standalone || own_window;
        Self { tabs: own, top: own && asked.top_toolbar, crumbs: own, rail: own && asked.side_toolbars, panels: own, status: own && asked.status_bar }
    }
}

/// What stands out: items by id, and nets by `canvas::net_key`.
type Lit = (Tracked<HashSet<u64>>, Tracked<HashSet<u64>>);
/// What was asked to stand out: nets by name, or items. It is the same before and after the names on a sheet are known.
type LitFor = (std::collections::BTreeSet<String>, std::collections::BTreeSet<u64>);

/// A drag of many items on a board, as far as the panels depend on it.
#[derive(Clone, Debug, PartialEq)]
struct Carrying {
    doc: u64,
    /// That of the document, and the one on the canvas.
    revisions: [u64; 2],
    /// Its `rev`.
    selection: u64,
    mode: Mode,
    /// It rings when an agent did something.
    bell: u64,
}
impl Carrying {
    /// Whether what was shown for it `age` ago holds but for where the items are. Not for long: what changes without
    /// any of these is then seen a moment later.
    fn goes_on(&self, now: &Self, age: Duration) -> bool {
        age < Duration::from_millis(250) && self == now && now.revisions[0] == now.revisions[1]
    }
}

/// Whether a claim in Blood still says what the lease of the same number does: whose it is, of which items and where.
/// Of what is `moving` the place does not count, or every move of the mouse would release and claim all of it again.
fn still_claimed(was: &Region, (actor, ids, area): (&str, &[u64], Rect), age: Duration, moving: bool) -> bool {
    age < CLAIM / 2 && was.1 == actor && (was.3 == area || moving && !ids.is_empty()) && was.2 == ids
}

/// One open document and everything the person has set on it.
struct Sheet {
    review: notices::Review,
    review_focus: Option<crate::review_focus::ReviewFocus>,
    focus_revision: u64,
    doc: Document,
    scene: Scene,
    view: Viewport,
    tools: Tools,
    layers: Vec<LayerInfo>,
    shared: Shared,
    /// Which items are zones, as they are asked about.
    zones: HashMap<u64, bool>,
    /// Currently entered group for individual member editing (`common.Interactive.groupEnter`).
    entered_group: Option<u64>,
    /// Drawn like selected ones: what was or would be picked while a click is awaited.
    bright: Vec<u64>,
    /// Net highlight history for `toggleNetHighlight` / `toggleLastNetHighlight` / `clearHighlight`.
    highlight_mem: bulk::HighlightMemory,
    /// Structured active/current/last schematic highlight history (bus keys, parent buses, chain state).
    sch_highlight: net_chain_highlight::SchHighlightHistory,
    /// Active highlighted net chain name (`pcbnew.EditorControl.highlightNetChain`).
    highlighted_net_chain: Option<String>,
    /// Active highlighted schematic connection (`eeschema.EditorControl.highlightNet`).
    highlighted_sch_conn: Option<String>,
    /// Whether repeated schematic highlight toggles bus members (`m_highlightBusMembers`).
    highlight_bus_members: bool,
    /// These nets are to stand out as soon as the names on the sheet are known.
    lit_later: Option<Vec<String>>,
    lit_for: LitFor,
    /// Cached `LAYER_EXCLUDED_FROM_SIM` overlay markers (`eeschema.EditorControl.markSimExclusions`).
    sim_exclusions: sim_exclusions::SimExclusionCache,
    /// The selection last published, and its area, so a mouse move does not measure it again.
    held: (bool, Tracked<std::collections::BTreeSet<u64>>, Option<Rect>),
    /// What `scene.selected` was last made from, and what it was then: the selection by its `rev`, and `bright`.
    marked: (u64, u64, Vec<u64>),
    /// Changed since the panels last read it.
    stale: bool,
    /// Agents may have claimed or released something since the claims were read.
    look: bool,
    /// The revision on the canvas.
    shown: u64,
    field_sources: Option<sheet_pages::FieldSources>,
    /// The line that the selection is to be mirrored about, while it is drawn.
    axis: Option<[XY; 2]>,
    inductor_preview: bool,
    /// The nets whose missing connections are not shown.
    hidden_nets: std::collections::BTreeSet<String>,
    /// The layer pair last chosen by hand, which stays among the presets of `Shift+V`.
    manual_pair: Option<[String; 2]>,
    /// The step that the track in hand goes on with, and what Route Selected has left.
    joins: Option<crate::engine::steps::Joinable>,
    queue: Option<finish_route::Queue>,
    /// Blood's copies of the regions in `shared`, by lease: the token and when, and what was claimed.
    mirrored: HashMap<u64, ((u64, Instant), Region)>,
    /// What KiCad API agents hold, and where that is.
    others: Vec<(Claim, Option<Rect>)>,
    /// What still misses connections, and the lines a carried part or a route is drawn with, for as
    /// long as they hold.
    unrouted: Vec<Unrouted>,
    carried: Option<(u64, Vec<u64>, Vec<Loose>)>,
    /// Move delta (`tools.carried()`) at which `pcbnew.Control.hideDynamicRatsnest` hid carried lines.
    /// Sketch Route while it is in hand.
    sketch: Option<sketch_route::Sketch>,
    dynamic_ratsnest_hidden: Option<XY>,
    /// The revision and the item that the tools' figure was read from.
    figured: Option<(u64, u64, usize)>,
    /// What the tools' ghost was drawn from.
    ghosted: Vec<Edit>,
    /// What is being pasted, with the numbers its parts will have.
    pasting: Option<Edit>,
    /// The revision and the twist that the shapes in the hand were drawn for.
    laid: Option<(u64, super::rotation::Twist)>,
    /// What a new symbol's number has to fit in with, and the sheets it was read from.
    foreseen: Option<(Vec<(PathBuf, u64)>, Option<super::tools::Numbers>)>,
    aim: Option<RouteAim>,
    /// The free ends on the sheet, as of this revision and copy of it.
    free_ends: FreeEnds,
    /// The nets being drawn, and what stood out before.
    lit: Option<(Vec<String>, Lit)>,
    /// Pads and pins a caller pointed out. Apart from the selection, so that no key edits their part.
    construction: Option<board_structure::Drawing>,
    children: Vec<Child>,
    /// The routing plan beside the board, and what of the board it was last checked against.
    plan: crate::plan::PlanFile,
    planned: Option<plan::Planned>,
    /// Per-tool grid overrides (`common.Control.editGrids`).
    grid_overrides: bulk::GridOverrides,
    /// Cached `.kicad_pro` PCB net-color rules keyed by `(len, mtime)` and already-resolved net keys.
    net_color_cache: Option<((u64, Option<std::time::SystemTime>), canvas::PcbNetColorRules, HashSet<u64>)>,
    /// True when `MarkersSet` installed custom canvas markers that ERC visibility toggles must not overwrite.
    custom_markers: bool,
    /// Last `(markers_gen, doc_handle, root_path, active_kicad, root_uuid, vis)` reflected in `scene.markers`.
    erc_stamp: Option<ErcCanvasStamp>,
    /// Last canvas theme preset synced onto `scene` (`colors`, `via_color`, `th_pad_color`, `grid_colors`).
    theme_preset: Option<crate::theme::ThemePreset>,
}
/// A lease's number, holder, items and area.
type Region = (u64, String, Vec<u64>, Rect);
/// How long Blood keeps a region whose owner here has gone. This side ends them itself.
const CLAIM: Duration = Duration::from_secs(600);

type RouteAim = (u64, String, XY, Vec<crate::engine::RouteTarget>);

fn nearest_target(aim: &RouteAim, head: XY) -> Option<crate::engine::RouteTarget> {
    let distance = |p: XY| (head[0] - p[0]).powi(2) + (head[1] - p[1]).powi(2);
    // Island iteration order varies. Break ties by position, then prefer the
    // widest bore at a shared endpoint so a track cannot hide a through via.
    let coord = |a: f64, b: f64| if a == b { std::cmp::Ordering::Equal } else { a.total_cmp(&b) };
    aim.3.iter().min_by(|a, b| {
        distance(a.at).total_cmp(&distance(b.at))
            .then_with(|| coord(a.at[0], b.at[0]))
            .then_with(|| coord(a.at[1], b.at[1]))
            .then_with(|| b.hole_layers.count_ones().cmp(&a.hole_layers.count_ones()))
            .then_with(|| b.layers.count_ones().cmp(&a.layers.count_ones()))
            .then_with(|| (a.layers, a.hole_layers).cmp(&(b.layers, b.hole_layers)))
    }).copied()
}

/// Which revision and which copy of a sheet, and its free ends.
type FreeEnds = Option<((u64, Option<(String, String)>), Vec<crate::engine::LooseEnd>)>;

fn nearest_first(ends: &mut [crate::engine::LooseEnd], raw: XY, at: XY) {
    let far = |p: XY, q: XY| (p[0] - q[0]).hypot(p[1] - q[1]);
    ends.sort_by(|a, b| (far(a.at, at) >= 1e-4).cmp(&(far(b.at, at) >= 1e-4)).then(far(a.at, raw).total_cmp(&far(b.at, raw))));
}

struct Pick<'a> {
    free_ends: &'a mut FreeEnds,
    aim: Option<&'a RouteAim>,
    doc: &'a mut Document,
    scene: &'a Scene,
    filter: &'a ui::SelectionFilterState,
    tolerance: f64,
    /// Visible canvas size in board mm, for KiCad's oversized-footprint last-resort penalty.
    view_mm: Option<XY>,
    /// How far from the pointer a track looks for copper to join: a step of the grid, as in KiCad.
    grid: f64,
    unit: LengthUnit,
    entered_group: Option<u64>,
    entered_members: Option<std::collections::HashSet<u64>>,
    error: Option<String>,
}
fn keep_first_error(slot: &mut Option<String>, msg: impl FnOnce() -> String) {
    slot.get_or_insert_with(msg);
}

impl Pick<'_> {
    fn ok<T: Default>(&mut self, result: Result<T, String>) -> T {
        result.unwrap_or_else(|e| {
            keep_first_error(&mut self.error, || e);
            T::default()
        })
    }
    fn in_entered_scope(&mut self, id: u64) -> bool {
        let Some(members) = &self.entered_members else {
            return true;
        };
        let check = self.doc.owner(id).unwrap_or(id);
        members.contains(&check)
    }
    fn allowed(&mut self, id: u64) -> bool {
        if !self.in_entered_scope(id) {
            return false;
        }
        let kind = self.doc.kind(id);
        let (kind, locked) = self.ok(kind);
        // Teardrops are made with the pours: they have no name, and nothing to edit.
        self.error.is_none() && self.filter.allows_kind(&kind, locked) && (kind != "zone" || self.doc.uuid(id).is_ok())
    }
}
impl Pick<'_> {
    /// What is under the pointer and may be picked, the best first.
    fn hits_allowed(&mut self, at: XY) -> Vec<u64> {
        let _span = crate::profiler::scope("edit", "hit_test");
        // What the filter keeps out does not hide what lies under it.
        let found = self.doc.hits_seen(at, self.tolerance, self.scene);
        // As in KiCad a click takes the pad of a locked footprint, which stays where it is.
        // Scope check runs before the pad exception so an outside footprint's pad cannot hide a member underneath.
        let pads = self.filter.allows_kind("pad", false);
        let filtered: Vec<u64> = self
            .ok(found)
            .into_iter()
            .filter(|&id| self.in_entered_scope(id) && (pads && is_pad(id) || self.allowed(id)))
            .collect();
        if !filtered.is_empty() {
            let ranked = self.doc.prefer_active_layer_hits(
                &filtered,
                at,
                self.tolerance,
                self.view_mm,
                self.scene,
            );
            return self.ok(ranked);
        }
        filtered
    }
    /// The free ends at `at`, or as close to `raw` as the pointer reaches: the one on the grid point first,
    /// then the nearest.
    fn ends_at(&mut self, raw: XY, at: XY) -> Vec<crate::engine::LooseEnd> {
        let now = (self.doc.revision(), self.doc.shown_copy());
        if self.free_ends.as_ref().is_none_or(|f| f.0 != now) {
            let found = self.doc.free_ends();
            *self.free_ends = Some((now, self.ok(found)));
        }
        let far = |p: XY, q: XY| (p[0] - q[0]).hypot(p[1] - q[1]);
        let near = |e: &&crate::engine::LooseEnd| far(e.at, at) < 1e-4 || far(e.at, raw) <= self.tolerance;
        let mut found: Vec<_> = self.free_ends.iter().flat_map(|f| &f.1).filter(near).cloned().collect();
        nearest_first(&mut found, raw, at);
        found
    }
    /// The free end a click here would start from.
    fn start_at(&mut self, raw: XY, at: XY) -> Option<(XY, Starts)> {
        let ends = self.ends_at(raw, at);
        // Only near one is it worth asking what lies under the pointer.
        let item = if ends.is_empty() { None } else { self.hit(raw) }?;
        self.loose_end(item, raw, at)
    }
}
impl Pick<'_> {
    /// What a track may join, as the board is shown.
    fn reach(&self, to_via: bool) -> crate::engine::Joining {
        let dimmed = self.scene.high_contrast != crate::canvas::HighContrastMode::Normal;
        crate::engine::Joining { step: self.grid, to_via, hidden: self.scene.hidden.iter().copied().collect(), dimmed, ..Default::default() }
    }
}

impl Picker for Pick<'_> {
    fn table_cell_range(&self, a: u64, b: u64) -> Option<Vec<u64>> {
        self.doc.table_cell_range(a, b)
    }
    fn loose_end(&mut self, item: u64, raw: XY, at: XY) -> Option<(XY, Starts)> {
        // The end of a pin goes by its symbol.
        let item = self.doc.owner(item).unwrap_or(item);
        self.ends_at(raw, at).into_iter().find(|e| e.owner == item).map(|e| (e.at, e.starts))
    }
    fn workable(&mut self, ids: Vec<u64>) -> Vec<u64> {
        let whole = self.doc.in_place_of_pins(&ids);
        self.ok(whole)
    }
    fn as_chosen(&mut self, ids: Vec<u64>) -> Vec<u64> {
        if ids.iter().any(|id| is_pad(*id)) { ids } else { self.workable(ids) }
    }
    fn hit(&mut self, at: XY) -> Option<u64> {
        self.hits_allowed(at).into_iter().next()
    }
    fn within(&mut self, area: Rect, touching: bool) -> Vec<u64> {
        let _span = crate::profiler::scope("edit", "marquee_within");
        let pins = self.scene.pieces.iter().find(|p| !is_sheet_field(p.1)).is_some_and(|p| self.doc.kind(p.1).is_ok_and(|k| k.0.ends_with("pin")));
        within(self.scene, area, touching, pins, &mut |id| self.allowed(id))
    }
    fn within_lasso(&mut self, polygon: &[XY], touching: bool) -> Vec<u64> {
        let _span = crate::profiler::scope("edit", "marquee_within");
        let mut hits: HashMap<u64, (bool, bool)> = HashMap::new();
        for (i, item) in self.scene.items().iter().enumerate() {
            if !self.scene.shows(i) {
                continue;
            }
            let h = crate::engine::select_tools::lasso_hits_shape(
                &item.shape,
                item.bounds(),
                polygon,
                touching,
            );
            hits.entry(item.id)
                .and_modify(|(any_h, all_h)| {
                    *any_h |= h;
                    *all_h &= h;
                })
                .or_insert((h, h));
        }
        let mut out = Vec::new();
        for (id, (any_h, all_h)) in hits {
            if (if touching { any_h } else { all_h }) && self.allowed(id) {
                out.push(id);
            }
        }
        out
    }
    fn route_start(&mut self, raw: XY, at: XY, layer: &str, way: super::tools::Way) -> Option<Start> {
        let mut reach = self.reach(false);
        reach.free = way == super::tools::Way::Free;
        match self.doc.route_start_on(raw, Some(at), layer, reach) {
            Ok(start) => Some(start),
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }
    fn route_lead(&mut self, tools: &Tools, raw: XY, from: XY, to: XY, straight_first: bool) -> Lead {
        // Over copper of its own net it is pulled there; elsewhere it keeps to the grid.
        let r = &tools.rules;
        let sizes = [tools.track_width(), r.via_size, r.via_drill];
        let mut reach = self.reach(tools.to_via);
        (reach.aside, reach.span) = (tools.via_ahead.is_some(), tools.via_ahead.clone().flatten());
        (reach.square_pads, reach.at_start) = (tools.square_pads, tools.at_start());
        let layer = tools.leg_layer().to_owned();
        match self.doc.route_lead(&tools.net, &layer, sizes, from, to, raw, tools.bend(straight_first), tools.way, reach) {
            Ok(lead) => lead,
            Err(e) => {
                self.error = Some(e);
                let (points, arcs) = tools.bend(straight_first).trace(from, to);
                Lead { points, arcs, ..Lead::default() }
            }
        }
    }
    fn spread_start(&mut self, raw: XY, at: XY) -> Option<(u64, XY)> {
        let found = self.doc.hits_seen(raw, self.tolerance, self.scene);
        let found = self.ok(found);
        let root = found.into_iter().find(|id| self.doc.kind(*id).is_ok_and(|k| k.0 == "track"))?;
        // Where the grid crosses it, as a drag takes hold of it.
        let from = self.doc.grab_point(&[root], raw, at);
        Some((root, self.ok(from)))
    }
    fn spread_lead(&mut self, root: u64, ids: &[u64], from: XY, to: XY, distance: f64) -> Option<crate::engine::Dragged> {
        let lead = self.doc.spread_lead(root, ids, from, to, distance);
        lead.map_err(|e| self.error = Some(e)).ok()
    }
    fn recut_lead(&mut self, raw: XY, how: super::recut::Recut) -> Option<super::recut::Lead> {
        let found = self.doc.hits_seen(raw, self.tolerance, self.scene);
        let mut ids = self.ok(found);
        ids.retain(|id| self.allowed(*id));
        let lead = self.doc.recut_lead(&ids, raw, how, self.scene.veiled);
        self.ok(lead)
    }
    fn arc_seed(&mut self, at: XY, layer: &str) -> Option<arc_draw::Seed> {
        let found = self.doc.hits_seen(at, self.tolerance, self.scene);
        self.ok(found).into_iter().find_map(|id| {
            let kind = self.doc.kind(id);
            match self.ok(kind).0.as_str() {
                "footprint" => {
                    let curves = self.doc.footprint_curves(id, layer);
                    let distance = |s: &arc_draw::Seed| (s.at[0] - at[0]).hypot(s.at[1] - at[1]);
                    return self.ok(curves).iter().filter_map(|f| arc_draw::Seed::on(f, at, self.tolerance))
                        .min_by(|a, b| distance(a).total_cmp(&distance(b)));
                }
                "graphic" => {}
                _ => return None,
            }
            let drawn = self.doc.figure(id);
            let drawn = self.ok(drawn).filter(|d| layer.is_empty() || d.layer == layer)?;
            arc_draw::Seed::on(&drawn.figure, at, self.tolerance)
        })
    }
    fn match_family(&mut self, id: u64) -> Option<&'static str> {
        // Reading a large footprint takes a while, and it has nothing to give.
        if self.doc.kind(id).ok()?.0 == "footprint" {
            return None;
        }
        crate::editors::match_properties::family(&self.doc.properties(id).ok()?)
    }
    fn under(&mut self, raw: XY) -> Vec<u64> {
        self.hits_allowed(raw)
    }
    fn drawn(&mut self, ids: &[u64]) -> Vec<crate::canvas::Item> {
        self.scene.among(&ids.iter().copied().collect()).filter(|(i, _)| self.scene.shows(*i)).map(|(_, item)| item.clone()).collect()
    }
    fn match_edit(&mut self, source: u64, to: &[u64], on: &crate::editors::match_properties::Keys) -> Option<Edit> {
        let edit = bulk::match_properties::edit(self.doc, source, to, on);
        self.ok(edit.map(Some))
    }
    fn tune_start(&mut self, tools: &Tools, raw: XY) -> Option<Tuned> {
        let found = self.doc.tune_start(raw, &tools.layer, self.tolerance, &tools.tune);
        self.ok(found)
    }
    fn tune_lead(&mut self, tools: &Tools, start: &Tuned, raw: XY) -> Option<Tuned> {
        let found = self.doc.tune_lead(start, raw, &tools.tune);
        self.ok(found.map(Some))
    }
    fn retune_lead(&mut self, ids: &[u64], pattern: &str) -> Option<Tuned> {
        let found = self.doc.retune_lead(ids, pattern);
        self.ok(found.map(Some))
    }
    fn sizes_on(&mut self, net: &str, mate: Option<&str>, layer: &str, at: XY) -> Option<crate::engine::Ruled> {
        self.doc.sizes_on(net, mate, layer, at).unwrap_or_else(|e| {
            self.error = Some(e);
            None
        })
    }
    fn via_sizes(&mut self, net: &str, layer: &str, at: XY, span: &super::tools::Span) -> Option<[f64; 2]> {
        self.doc.via_sizes(net, layer, at, span).unwrap_or_else(|e| {
            self.error = Some(e);
            None
        })
    }
    fn pair_start(&mut self, raw: XY, at: XY, layer: &str) -> Option<PairStart> {
        match self.doc.pair_start_on(raw, Some(at), layer, self.reach(false)) {
            Ok(start) => Some(start),
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }
    fn pair_lead(&mut self, tools: &Tools, nets: &Two<String>, leg: &PairLeg, raw: XY, to: XY, vias: Option<&super::tools::Span>) -> PairLead {
        let reach = self.reach(false);
        match self.doc.pair_lead(nets, leg, tools.pair_sizes(), to, raw, tools.straight(), tools.way, reach, vias) {
            Ok(lead) => lead,
            Err(e) => {
                self.error = Some(e);
                PairLead::default()
            }
        }
    }
    fn check_layer_change(&mut self, tools: &Tools, next: &str, toggle: bool, span: Option<&super::tools::Span>, at: XY) -> Result<String, String> {
        let anchor = self.aim.and_then(|aim| {
            let (net, from, _) = tools.heading()?;
            if !toggle || aim.0 != self.doc.revision() || aim.1 != net || aim.2 != from {
                return None;
            }
            nearest_target(aim, at)
        });
        self.doc.check_layer_change(tools.leg_layer(), next, toggle.then_some(&tools.rules.pair), span, at, anchor)
    }
    fn layer_span(&mut self, tools: &Tools, next: &str, at: XY) -> Result<Option<super::tools::Span>, String> {
        let r = &tools.rules;
        self.doc.layer_span(tools.leg_layer(), next, at, tools.via_spans, [(r.via_size, r.via_drill), r.micro])
    }
    fn via_fits(&mut self, tools: &Tools, at: XY, span: Option<&super::tools::Span>) -> bool {
        // A via dropped alone is checked where it lands.
        if !tools.busy() {
            return true;
        }
        let r = &tools.rules;
        let sizes = [tools.track_width(), r.via_size, r.via_drill];
        let mut fits = self.doc.via_fits(&tools.net, at, sizes, span);
        if fits == Ok(false) && tools.way == super::tools::Way::Shove {
            fits = self.doc.via_pushes(&tools.net, at, sizes, span);
        }
        self.ok(fits)
    }
    fn stack_footing(&mut self, stack: &super::via_stacks::Stack, raw: XY, at: XY) -> Option<crate::engine::via_stacks::Footing> {
        self.doc.stack_footing(stack, raw, at, self.tolerance).map_err(|e| self.error = Some(e)).ok()
    }
    fn stack_fits(&mut self, net: &str, stack: &super::via_stacks::Stack, steps: usize) -> bool {
        let fits = self.doc.stack_fits(net, stack, steps);
        self.ok(fits)
    }
    fn whole(&mut self, ids: Vec<u64>) -> Vec<u64> {
        let mut all = match self.doc.whole_stacks(&ids) {
            Ok(all) => all,
            Err(e) => {
                self.error = Some(e);
                ids
            }
        };
        match self.doc.promote_in_group(&all, self.entered_group) {
            Ok(promoted) => all = promoted,
            Err(e) => keep_first_error(&mut self.error, || e),
        }
        all
    }
    fn whole_contained_rect(&mut self, ids: Vec<u64>, area: Rect) -> Vec<u64> {
        let all = match self.doc.whole_stacks(&ids) {
            Ok(all) => all,
            Err(e) => {
                self.error = Some(e);
                ids
            }
        };
        let item_bounds = cached_item_bounds(self.scene);
        let fits = |_gid: u64, leaves: &[(u64, usize)]| -> bool {
            let mut merged: Option<Rect> = None;
            for &(leaf, depth) in leaves {
                let Some(&[x0, y0, x1, y1]) = item_bounds.get(&leaf) else { continue };
                let pad = 0.25 * (depth as f64);
                let b = [x0 - pad, y0 - pad, x1 + pad, y1 + pad];
                merged = Some(merged.map_or(b, |m| shared::union(m, b)));
            }
            let Some([x0, y0, x1, y1]) = merged else { return false };
            x0 >= area[0] && x1 <= area[2] && y0 >= area[1] && y1 <= area[3]
        };
        match self.doc.promote_contained_in_group(&all, self.entered_group, &fits) {
            Ok(promoted) => promoted,
            Err(e) => {
                keep_first_error(&mut self.error, || e);
                all
            }
        }
    }
    fn whole_contained_lasso(&mut self, ids: Vec<u64>, polygon: &[XY]) -> Vec<u64> {
        let all = match self.doc.whole_stacks(&ids) {
            Ok(all) => all,
            Err(e) => {
                self.error = Some(e);
                ids
            }
        };
        let item_bounds = cached_item_bounds(self.scene);
        let fits = |_gid: u64, leaves: &[(u64, usize)]| -> bool {
            let mut merged: Option<Rect> = None;
            for &(leaf, depth) in leaves {
                let Some(&[x0, y0, x1, y1]) = item_bounds.get(&leaf) else { continue };
                let pad = 0.25 * (depth as f64);
                let b = [x0 - pad, y0 - pad, x1 + pad, y1 + pad];
                merged = Some(merged.map_or(b, |m| shared::union(m, b)));
            }
            let Some(b) = merged else { return false };
            crate::engine::select_tools::lasso_hits_box(b, polygon, false)
        };
        match self.doc.promote_contained_in_group(&all, self.entered_group, &fits) {
            Ok(promoted) => promoted,
            Err(e) => {
                keep_first_error(&mut self.error, || e);
                all
            }
        }
    }
    fn reach(&self) -> f64 {
        self.tolerance
    }
    fn unit(&self) -> LengthUnit {
        self.unit
    }
    fn refuse(&mut self, why: &str) {
        keep_first_error(&mut self.error, || why.into());
    }
    fn mirrorable(&mut self, ids: Vec<u64>) -> (Vec<u64>, Option<String>) {
        let found = self.doc.mirrorable(&ids, false);
        let (ids, left) = self.ok(found);
        let why = match mirror_axis::left_alone(left, false) {
            None if left.others > 0 && ids.is_empty() => Some("This cannot be mirrored"),
            why => why,
        };
        (ids, why.map(str::to_owned))
    }
    fn out_of_sheet(&mut self, at: XY) -> Option<f64> {
        let way = self.doc.out_of_sheet(at);
        self.ok(way)
    }
    fn connects(&mut self, at: XY) -> bool {
        let found = self.doc.connects(at);
        self.ok(found)
    }
}

/// Precompute per-item bounding boxes in a single O(S) pass using `Scene::boxes()`,
/// including hidden shapes just as `Scene::among()` does for whole IDs.
fn cached_item_bounds(scene: &Scene) -> HashMap<u64, Rect> {
    let mut out: HashMap<u64, Rect> = HashMap::new();
    for (item, &b) in scene.items().iter().zip(scene.boxes()) {
        out.entry(item.id)
            .and_modify(|cur| *cur = shared::union(*cur, b))
            .or_insert(b);
    }
    out
}

/// Resolve and guard `Edit::Delete` edits produced by `Mode::Delete` clicks (`pcb_control.cpp:856-891`):
/// - Resolves clicked pads/pins to their owning footprint/symbol (`in_place_of_pins`) before group
///   promotion (`promote_in_group`), emitting board-level/group IDs rather than raw pad IDs.
/// - Always refuses if any target item or member of its enclosing group is locked, even when
///   `LockedItems` is enabled in the selection filter.
fn guard_delete_locked(
    sheet: &mut Sheet,
    edits: Vec<Edit>,
) -> Result<Vec<Edit>, String> {
    if !edits.iter().any(|e| matches!(e, Edit::Delete { .. })) {
        return Ok(edits);
    }
    let entered = sheet.entered_group;
    let mut out = Vec::with_capacity(edits.len());
    for edit in edits {
        match edit {
            Edit::Delete { ids } => {
                let mut whole = Vec::new();
                let mut piece_ids = Vec::new();
                for id in ids {
                    for taken in if crate::engine::is_piece(id) {
                        sheet.doc.in_place_of_pins(&[id])?
                    } else {
                        vec![id]
                    } {
                        if crate::engine::is_piece(taken) {
                            if sheet.doc.kind(taken)?.1 {
                                return Err("It is locked. L unlocks it".into());
                            }
                            piece_ids.push(taken);
                        } else {
                            whole.push(taken);
                        }
                    }
                }
                let mut resolved = sheet.doc.promote_in_group(&whole, entered)?;
                for &id in &resolved {
                    if sheet.doc.kind(id)?.1 {
                        return Err("It is locked. L unlocks it".into());
                    }
                }
                resolved.extend(piece_ids);
                out.push(Edit::Delete { ids: resolved });
            }
            other => out.push(other),
        }
    }
    Ok(out)
}

/// Ids whose combined visible outline lies in `area`, or overlaps it when `touching`.
fn overlap(a: Rect, b: Rect) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// `allowed` has the last word. As in KiCad the texts of a footprint do not count for where it is, and are
/// taken by themselves when it is not. Pads do count, and are taken when there is nothing else, from the top.
///
/// `pins`: the pieces that are no fields of a schematic are pins, which are only taken when there is nothing else.
fn within(scene: &Scene, area: Rect, touching: bool, pins: bool, allowed: &mut dyn FnMut(u64) -> bool) -> Vec<u64> {
    let grow = |a: &mut Option<Rect>, b: Rect| *a = Some(a.map_or(b, |a| shared::union(a, b)));
    // What an item has by itself, and with its pieces.
    let mut boxes: HashMap<u64, [Option<Rect>; 2]> = HashMap::new();
    // A pin is inside when its line is, whatever its name and number do.
    let lines = pins && !touching;
    let mut parts: HashMap<u64, (u64, [Option<Rect>; 2])> = HashMap::new();
    let mut next = scene.pieces.iter().peekable();
    let scene_boxes = scene.boxes();
    for (i, item) in scene.items().iter().enumerate() {
        while next.next_if(|p| (p.0 as usize) < i).is_some() {}
        let piece = next.peek().filter(|p| p.0 as usize == i).map(|p| p.1);
        if !scene.shows(i) {
            continue;
        }
        let b = scene_boxes.get(i).copied().unwrap_or_else(|| item.bounds());
        let all = boxes.entry(item.id).or_default();
        grow(&mut all[1], b);
        match piece {
            Some(piece) => {
                if is_pad(piece) {
                    grow(&mut all[0], b);
                }
                let part = &mut parts.entry(piece).or_insert((item.id, [None; 2])).1;
                grow(&mut part[1], b);
                if !lines || is_sheet_field(piece) || !item.shape.is_text() {
                    grow(&mut part[0], b);
                }
            }
            None => grow(&mut all[0], b),
        }
    }
    let [x, y, r, b] = area;
    let holds = |i: Option<Rect>| i.is_some_and(|i| if touching { i[0] <= r && i[2] >= x && i[1] <= b && i[3] >= y } else { i[0] >= x && i[1] >= y && i[2] <= r && i[3] <= b });
    let mut ids: Vec<u64> = boxes.into_iter().filter(|(id, [own, all])| holds(own.or(*all)) && allowed(*id)).map(|(id, _)| id).collect();
    let id_set: HashSet<u64> = ids.iter().copied().collect();
    let (pads, parts): (Vec<_>, Vec<_>) = parts.into_iter().partition(|p| is_pad(p.0));
    let texts: Vec<u64> = parts.into_iter().filter(|(id, (owner, [own, all]))| holds(own.or(*all)) && !id_set.contains(owner) && allowed(*id)).map(|(id, _)| id).collect();
    let (fields, texts): (Vec<u64>, Vec<u64>) = texts.into_iter().partition(|id| is_sheet_field(*id));
    ids.extend(fields);
    if !pins || ids.is_empty() {
        ids.extend(texts);
    }
    if ids.is_empty() {
        ids.extend(pads.into_iter().filter(|(id, (_, [own, _]))| holds(*own) && allowed(*id)).map(|p| p.0));
    }
    ids.sort_unstable();
    ids
}

/// What the reading thread hands over.
type Read = (Document, Scene, Vec<LayerInfo>, Vec<Unrouted>, Option<canvas::Prepared>);

impl Sheet {
    /// All copper of the board, from the front.
    fn copper(&self) -> Vec<String> {
        let mut all: Vec<String> = self.layers.iter().filter(|l| l.copper).map(|l| l.name.clone()).collect();
        all.sort_by_key(|l| if l == FRONT { 0 } else { l.trim_start_matches("In").trim_end_matches(".Cu").parse().unwrap_or(usize::MAX) });
        all
    }
    /// The part of opening that runs off the UI thread.
    /// With the canvas's `frame` it also builds the picture, so the first frame shows all of it.
    fn load(path: &Path, frame: Option<Rect>) -> Result<Read, String> {
        Self::read(Document::join(path)?, frame)
    }
    fn read(mut doc: Document, frame: Option<Rect>) -> Result<Read, String> {
        let prof = std::env::var_os("KB_PROFILE_GPU").is_some();
        let t0 = std::time::Instant::now();
        let scene = doc.scene()?;
        let t_scene = t0.elapsed();
        let layers = doc.layers()?;
        let t_layers = t0.elapsed();
        // The missing connections take as long as the picture, so both are worked out at once.
        let (unrouted, picture) = std::thread::scope(|scope| {
            let picture = scope.spawn(|| frame.map(|frame| canvas::prepare(&scene, frame)));
            (doc.unrouted(), picture.join())
        });
        let (unrouted, picture) = (unrouted?, picture.map_err(|_| "Drawing the file failed unexpectedly")?);
        if prof {
            eprintln!(
                "sheet read {:?}: scene={:.1}ms layers={:.1}ms unrouted+prepare={:.1}ms total={:.1}ms items={} net_labels={} airwires={}",
                doc.path().file_name().unwrap_or_default(),
                t_scene.as_secs_f64() * 1000.0,
                (t_layers - t_scene).as_secs_f64() * 1000.0,
                (t0.elapsed() - t_layers).as_secs_f64() * 1000.0,
                t0.elapsed().as_secs_f64() * 1000.0,
                scene.items().len(),
                scene.net_labels.len(),
                unrouted.len(),
            );
        }
        Ok((doc, scene, layers, unrouted, picture))
    }
    fn new((doc, scene, layers, unrouted, picture): Read) -> Self {
        let shown = doc.revision();
        let mut view = Viewport::default();
        view.fit(scene.bounds());
        if let Some(picture) = picture {
            view.adopt(picture);
        }
        let is_sch = doc.path().extension().is_some_and(|e| e == "kicad_sch");
        let grid_overrides = bulk::GridOverrides::for_mode(if is_sch { EditorMode::Schematic } else { EditorMode::Pcb });
        if is_sch {
            // Those of a board are the view's own. Edit Grids changes them.
            (view.fast_grid_1, view.fast_grid_2) = (1.27, 0.635);
        }
        let mut sheet = Self { unrouted, sketch: None, carried: None, dynamic_ratsnest_hidden: None, figured: None, ghosted: vec![], pasting: None, laid: None, foreseen: None, aim: None, free_ends: None, lit: None, review_focus: None, focus_revision: 0, review: notices::Review::default(), doc, scene, view, tools: Tools::default(), layers, shared: Shared::default(), zones: HashMap::new(), entered_group: None, bright: vec![], highlight_mem: Default::default(), sch_highlight: Default::default(), highlighted_net_chain: None, highlighted_sch_conn: None, highlight_bus_members: false, lit_later: None, lit_for: Default::default(), sim_exclusions: sim_exclusions::SimExclusionCache::default(), held: Default::default(), marked: Default::default(), stale: true, look: true, shown, axis: None, inductor_preview: false, hidden_nets: Default::default(), manual_pair: Some([FRONT, BACK].map(String::from)), joins: None, queue: None, field_sources: None, mirrored: HashMap::new(), others: vec![], construction: None, children: vec![], plan: Default::default(), planned: None, grid_overrides, net_color_cache: None, custom_markers: false, erc_stamp: None, theme_preset: None };
        if is_sch {
            sheet.tools.layer = super::tools::NOTES.into();
            sheet.tools.graphic_width = 0.;
            sheet.scene.veiled |= unseen::veil();
            sheet.show_unseen();
        }
        sheet.refresh_net_colors();
        sheet.show_unrouted(Default::default());
        sheet.show_origins();
        sheet
    }
    /// Refresh copper layer IDs and cached `.kicad_pro` PCB net/netclass colors on the scene.
    fn refresh_net_colors(&mut self) {
        self.scene.copper_layers = self.layers.iter().filter(|l| l.copper).map(|l| l.id).collect();
        if self.scene.net_color_mode == canvas::NetColorMode::Off
            || !self.doc.path().extension().is_some_and(|e| e == "kicad_pcb")
        {
            return;
        }
        let pro = self.doc.path().with_extension("kicad_pro");
        let Ok(meta) = std::fs::metadata(&pro) else {
            self.net_color_cache = None;
            self.scene.net_colors.clear();
            return;
        };
        let stamp = (meta.len(), meta.modified().ok());
        let reload = self.net_color_cache.as_ref().is_none_or(|(s, _, _)| *s != stamp);
        if reload {
            let rules = std::fs::read_to_string(&pro)
                .map(|text| canvas::PcbNetColorRules::parse(&text))
                .unwrap_or_default();
            self.scene.net_colors.clear();
            self.net_color_cache = Some((stamp, rules, HashSet::new()));
        }
        if let Some((_, rules, resolved)) = self.net_color_cache.as_mut() {
            if rules.is_empty() {
                return;
            }
            let names: Vec<String> = self.doc.nets().unwrap_or_default().into_iter().map(|n| n.0).collect();
            rules.resolve_missing(&names, resolved, &mut self.scene.net_colors);
        }
    }
    /// Fresh geometry from the engine under the same camera, selection and visibility.
    fn refresh(&mut self) -> Result<(), String> {
        let _span = crate::profiler::scope("edit", "sheet_refresh");
        self.shown = self.doc.revision();
        self.scene.refresh_from(self.doc.scene()?);
        self.unrouted = self.doc.unrouted()?;
        self.layers = self.doc.layers()?;
        self.theme_preset = None;
        self.refresh_net_colors();
        self.show_origins();
        self.show_unrouted(Default::default());
        self.show_unseen();
        self.stale = true;
        self.tools.recut = None;
        self.tools.matching.forget();
        self.tools.spreading.lead = None;
        // A variable of the project can have changed what a label is called.
        self.free_ends = None;
        let live: std::collections::HashSet<u64> = self.scene.items().iter().map(|i| i.id).chain(self.scene.pieces.iter().map(|p| p.1)).collect();
        self.tools.selection.retain(|id| live.contains(id));
        if let Some(gid) = self.entered_group
            && !self.doc.is_group(gid).unwrap_or(false)
        {
            self.entered_group = None;
        }
        let doc = &mut self.doc;
        self.children = self.children.drain(..).filter_map(|c| doc.child(&c.address).ok()).collect();
        self.refresh_review_focus()
    }
    /// Apply a canvas theme preset's layer colors, via/through-hole pad overrides, and grid colors.
    fn apply_theme(&mut self, preset: crate::theme::ThemePreset) {
        if self.theme_preset == Some(preset) {
            return;
        }
        self.theme_preset = Some(preset);
        let (via, th_pad, dot, line) = crate::theme::special_colors(preset);
        self.scene.via_color = via;
        self.scene.th_pad_color = th_pad;
        self.scene.grid_colors = dot.zip(line);
        match preset {
            crate::theme::ThemePreset::BackplaneStudio
            | crate::theme::ThemePreset::AmericanEmbeddedDark => {
                self.scene.colors.clear();
                for l in &self.layers {
                    let rgb = crate::theme::layer_color_for_preset(preset, &l.name);
                    self.scene.colors.insert(l.id, (rgb << 8) | 0xff);
                }
            }
            _ => {
                self.scene.colors.clear();
            }
        }
        self.stale = true;
    }

    /// The layers for the panel beside the canvas.
    fn layer_entries(&self) -> Vec<ui::LayerEntry> {
        self
            .layers
            .iter()
            .map(|l| {
                let mut entry =
                    ui::LayerEntry::new(&l.name, l.copper, l.name.starts_with("F."), l.name.starts_with("B."));
                entry.color = self.scene.colors.get(&l.id).copied().unwrap_or(l.color) >> 8;
                entry.visible = !self.scene.hidden.contains(&l.id);
                entry
            })
            .collect()
    }
    /// Take in what agents did through the KiCad API. True when the canvas changed.
    fn catch_up(&mut self) -> Result<bool, String> {
        let news = self.doc.take_news();
        let changed = self.doc.take_redrawn() | (self.doc.revision() != self.shown);
        if changed {
            self.refresh()?;
        }
        for c in news.into_iter().filter(|c| !c.actor.is_empty()) {
            let op = if c.redo { "redo" } else if c.undo { "undo" } else if c.label.is_empty() { "edit" } else { &c.label };
            self.shared.record(&c.actor, op, c.ids);
            self.shared.mark(&c.actor, c.area);
        }
        self.receive_focus()?;
        Ok(changed)
    }
    /// Keep Blood's claims equal to the regions held here, so that KiCad API agents respect them
    /// and the other way round. An agent refused there loses its region here. Gives the agents
    /// the person took over.
    fn mirror(&mut self) -> (Vec<String>, Result<(), String>) {
        if !self.doc.served() {
            return (vec![], Ok(()));
        }
        let _span = crate::profiler::scope("edit", "mirror");
        // Something carried is claimed by what it is. Where it is over just now matters once that is where an agent works.
        let moving = self.scene.carry_offset.is_some() || self.tools.carried().is_some();
        let others = &self.others;
        let free = |area: Rect| !others.iter().any(|(c, _)| c.areas.iter().any(|a| overlap(*a, area)));
        let gone: Vec<u64> = self.mirrored.iter().filter(|(id, (token, was))| {
            !self.shared.claims().any(|l| {
                l.lease_id == **id
                    && still_claimed(was, (&l.actor_id, &l.item_ids, l.bbox_mm), token.1.elapsed(), moving && l.actor_id == HUMAN_ACTOR_ID && free(l.bbox_mm))
            })
        }).map(|m| *m.0).collect();
        for id in gone {
            let Some((token, was)) = self.mirrored.remove(&id) else { continue };
            // It may have been taken over already.
            let _ = self.doc.release(Some(was.1.as_str()).filter(|a| *a != HUMAN_ACTOR_ID), token.0);
        }
        // The ids of tens of thousands of items are copied only for a claim that is new.
        let wanted: Vec<Region> = self
            .shared
            .claims()
            .filter(|l| !self.mirrored.contains_key(&l.lease_id))
            .map(|l| (l.lease_id, l.actor_id.clone(), l.item_ids.clone(), l.bbox_mm))
            .collect();
        let (mut taken, mut refused) = (vec![], Ok(()));
        for one in wanted {
            let (id, actor, ids, area) = &one;
            let who = Some(actor.as_str()).filter(|a| *a != HUMAN_ACTOR_ID);
            let ids: Vec<u64> = ids.iter().copied().filter(|&i| self.doc.uuid(i).is_ok()).collect();
            let areas: Vec<Rect> = Some(*area).filter(|a| a.iter().all(|v| v.is_finite())).into_iter().collect();
            if ids.is_empty() && areas.is_empty() {
                continue;
            }
            match self.doc.claim(who, &ids, &areas, CLAIM.as_millis() as u64) {
                Ok(token) => {
                    if who.is_none() {
                        let names: Vec<String> = ids.iter().filter_map(|&i| self.doc.uuid(i).ok()).collect();
                        let hit = |(c, _): &(Claim, Option<Rect>)| {
                            c.uuids.iter().any(|u| names.contains(u))
                                || c.areas.iter().any(|a| areas.iter().any(|b| overlap(*a, *b)))
                        };
                        let (lost, kept) = std::mem::take(&mut self.others).into_iter().partition(hit);
                        self.others = kept;
                        let lost: Vec<(Claim, Option<Rect>)> = lost;
                        self.doc.forget_claims(&lost.iter().map(|l| l.0.token).collect::<Vec<_>>());
                        taken.extend(lost.into_iter().map(|l| l.0.actor));
                    }
                    self.mirrored.insert(*id, ((token, Instant::now()), one));
                }
                Err(e) if who.is_some() => {
                    self.shared.coedit.leases.remove(id);
                    refused = Err(e);
                }
                Err(e) => refused = Err(e),
            }
        }
        (taken, refused)
    }
    /// The regions KiCad API agents hold.
    fn see_claims(&mut self) {
        let own: Vec<u64> = self.mirrored.values().map(|m| m.0.0).collect();
        let claims = self.doc.claims().into_iter().filter(|c| !c.human && !own.contains(&c.token));
        self.others = claims.collect::<Vec<_>>().into_iter().map(|c| {
            let ids: Vec<u64> = c.uuids.iter().filter_map(|u| self.doc.find(u).ok()).collect();
            let area = c.areas.iter().copied().chain(self.bounds_of(&ids)).reduce(shared::union);
            (c, area)
        }).collect();
    }
    fn others_presence(&mut self) -> Vec<canvas::Presence> {
        let now = Instant::now();
        self.others.retain(|(c, _)| c.expires > now);
        let color = |c: &Claim| actor_color_rgb(&c.actor) << 8 | 0xff;
        self.others
            .iter()
            .filter_map(|(c, area)| {
                Some(canvas::Presence { actor: c.actor.clone(), bounds: (*area)?, color: color(c), active: true })
            })
            .collect()
    }
    /// The items a caller names, all of them or an error.
    fn resolve(&mut self, named: Vec<Address>) -> Result<Vec<u64>, String> {
        named
            .into_iter()
            .map(|a| match a {
                // Asking for its kind is how an unknown number is caught.
                Address::Id(id) => self.doc.kind(id).map(|_| id),
                Address::Name(name) => self.doc.find(&name),
            })
            .collect()
    }
    /// Select what a caller names, all of it or nothing. A pad or pin is outlined and its part left alone.
    fn select(&mut self, named: Vec<Address>) -> Result<(), String> {
        let (mut ids, mut children) = (Vec::new(), Vec::new());
        for a in named {
            match self.resolve(vec![a.clone()]) {
                Ok(id) => ids.extend(id),
                Err(e) => match &a {
                    Address::Name(name) => children.push(self.doc.child(name).map_err(|_| e)?),
                    Address::Id(_) => return Err(e),
                },
            }
        }
        self.tools.choose(&ids);
        self.children = children;
        Ok(())
    }
    /// The footprints, or the symbols but for those of power, by reference.
    fn outline_parts(&mut self, board: bool) -> Vec<ui::OutlinePart> {
        let _span = crate::profiler::scope("edit", "outline_parts");
        let mut parts = if board { self.footprint_lines() } else { self.symbol_lines() };
        parts.sort_by_cached_key(|p| (super::library::natural(&p.reference), p.id));
        parts
    }
    /// Neither asks the engine what the document is now: that builds its scene anew, and there are thousands of parts.
    fn footprint_lines(&mut self) -> Vec<ui::OutlinePart> {
        self.doc.part_lines(&self.scene).unwrap_or_default().into_iter().map(|p| ui::OutlinePart {
            id: p.id,
            reference: p.reference,
            value: p.value,
            layer: p.back.map(|back| if back { "B.Cu" } else { "F.Cu" }.to_owned()),
        }).collect()
    }
    fn symbol_lines(&mut self) -> Vec<ui::OutlinePart> {
        let ids: std::collections::BTreeSet<u64> = self.scene.items().iter().map(|i| i.id).collect();
        ids.into_iter().filter_map(|id| {
            let fields = self.doc.word_of(id).is_ok_and(|k| k == "symbol").then(|| self.doc.properties_now(id, false).ok()).flatten()?;
            let field = |key: &str| fields.iter().find(|f| f.0 == key).map(|f| f.1.clone());
            let reference = field("Reference").unwrap_or_default();
            (!reference.starts_with('#')).then(|| ui::OutlinePart { id, value: field("Value").unwrap_or_default(), layer: None, reference })
        }).collect()
    }
    /// The same items by UUID, which outlive this session; null for one that has none.
    fn uuids(&self, ids: &[u64]) -> Vec<Option<String>> {
        ids.iter().map(|&id| self.doc.uuid(id).ok()).collect()
    }
    fn zone(&mut self, id: u64) -> bool {
        let doc = &mut self.doc;
        *self.zones.entry(id).or_insert_with(|| doc.kind(id).is_ok_and(|k| k.0 == "zone"))
    }
    /// Where these items are, for keeping out of each other's way. A pour can span the board while
    /// others work inside it, so zones are guarded by id and add no area.
    fn bounds_of(&mut self, ids: &[u64]) -> Option<Rect> {
        if ids.is_empty() {
            return None;
        }
        if ids.len() > 512 {
            return self.scene.bounds_of(ids);
        }
        let ids: std::collections::HashSet<u64> = ids.iter().copied().filter(|&id| !self.zone(id)).collect();
        if ids.is_empty() {
            return None;
        }
        let scene_boxes = self.scene.boxes();
        self.scene.among(&ids).map(|(idx, i)| scene_boxes.get(idx).copied().unwrap_or_else(|| i.bounds())).reduce(shared::union)
    }
    /// The items an edit changes and the area it covers.
    fn reach(&mut self, edit: &Edit) -> (Vec<u64>, Option<Rect>) {
        let ids = shared::touches(edit).0;
        let area = shared::area(edit, self.bounds_of(&ids));
        (ids, area)
    }
    /// Tell the others what the person holds or is drawing.
    fn publish(&mut self) -> Option<String> {
        let _span = crate::profiler::scope("edit", "publish");
        let editing = self.tools.busy() && !self.tools.selecting();
        let same_held = !self.stale
            && self.held.0 == editing
            && self.held.1 == self.tools.selection;
        if !same_held {
            let ids: Vec<u64> = self.tools.selection.iter().copied().collect();
            self.held = (editing, self.tools.selection.clone(), self.bounds_of(&ids));
        }
        let mut area = self.held.2;
        // What is being drawn, or where a carried part would land.
        if editing && (area.is_some() || self.held.1.is_empty()) {
            if let Some(d) = self.scene.carry_offset {
                if let Some([x0, y0, x1, y1]) = area {
                    area = Some([x0 + d[0], y0 + d[1], x1 + d[0], y1 + d[1]]);
                }
            } else {
                area = self.scene.overlay.iter().map(|i| i.bounds()).reduce(shared::union).or(area);
            }
        }
        let held = area.is_some() || !self.held.1.is_empty();
        // Fast path during active bulk drag when no remote actor holds a lease: update the
        // human lease bbox in place without cloning tens of thousands of item IDs every frame.
        let taken = if same_held
            && editing
            && held
            && self.held.1.len() > 256
            && self.shared.coedit.leases.len() <= 1
            && let Some(hid) = self.shared.coedit.human_lease_id
            && let Some(lease) = self.shared.coedit.leases.get_mut(&hid)
        {
            lease.bbox_mm = area.unwrap_or(shared::NOWHERE);
            lease.updated_at = Instant::now();
            vec![]
        } else {
            let ids = if held { self.held.1.iter().copied().collect() } else { Vec::new() };
            self.shared.person(held.then(|| (area.unwrap_or(shared::NOWHERE), ids)), editing)
        };
        let (also, refused) = self.mirror();
        if let Err(e) = refused {
            eprintln!("A region could not be claimed: {e}");
        }
        self.scene.presence = self.shared.presence();
        let others = self.others_presence();
        self.scene.presence.extend(others);
        taken.into_iter().map(|t| t.displaced_actor_id).chain(also).chain(self.doc.take_displaced()).next()
    }
    /// Has what is dragged on a board follow the cursor.
    fn drag_along(&mut self) -> Result<(), String> {
        let _span = crate::profiler::scope("edit", "drag_along");
        if let Some((ids, at, free)) = self.tools.to_hold() {
            // Left-dragging a large marquee selection is a bulk move, never a parallel-track drag.
            if !self.tools.drags() && ids.len() > 64 {
                self.tools.take_hold(None);
                return Ok(());
            }
            let at = self.doc.grab_point(&ids, at, self.tools.began()).unwrap_or(at);
            self.tools.grab_at(at);
            let held = self.doc.hold_track(&ids, at, free, self.tools.alone);
            // Footprints, and vias and tracks together.
            let held = match held {
                Ok(None) if self.tools.drags() => self.doc.hold_block(&ids, at, free),
                held => held,
            };
            // What cannot be dragged with its tracks is not torn off them either.
            match held {
                Ok(held) => {
                    let stays = held.as_ref().map_or(0, |h| h.stays());
                    self.tools.take_hold(held);
                    if stays > 0 {
                        return Err(format!("{} there: both ends are held", if stays == 1 { "A selected curve stays".into() } else { format!("{stays} selected curves stay") }));
                    }
                }
                Err(why) => {
                    self.tools.let_go();
                    return Err(why);
                }
            }
        }
        if let Some(held) = self.tools.has_hold() {
            let lead = self.doc.drag_lead(held, self.tools.at(), self.tools.way)?;
            self.tools.led(lead);
        }
        Ok(())
    }
    fn picking<'a>(&'a mut self, filter: &'a ui::SelectionFilterState) -> (&'a mut Tools, Pick<'a>) {
        let tolerance = 5. / self.view.px_per_mm();
        let view_mm = self
            .view
            .size_px()
            .map(|wh| wh.map(|n| n / self.view.px_per_mm()));
        let grid = Some(self.view.active_grid_mm()).filter(|g| g.is_finite() && *g > 0.).unwrap_or(tolerance);
        // The view has it from the status bar.
        let unit = if self.view.use_inches { LengthUnit::In } else if self.view.mil { LengthUnit::Mil } else { LengthUnit::Mm };
        let entered_group = self
            .entered_group
            .filter(|&gid| self.doc.is_group(gid).unwrap_or(false));
        let entered_members = entered_group.and_then(|gid| {
            self.doc
                .group_leaves(&[gid])
                .ok()
                .map(|v| v.into_iter().collect())
        });
        (&mut self.tools, Pick { free_ends: &mut self.free_ends, aim: self.aim.as_ref(), doc: &mut self.doc, scene: &self.scene, filter, tolerance, view_mm, grid, unit, entered_group, entered_members, error: None })
    }
    /// What these turn about, or mirror at.
    fn pivot(&mut self, ids: &[u64], turn: bool) -> Result<Option<XY>, String> {
        Ok(match self.doc.pivot(ids, turn)? {
            Pivot::At(p) => Some(p),
            Pivot::Near(p) => Some(self.view.snap_to(p, 0.5)),
            Pivot::Middle(ids, part) => {
                self.scene.bounds_of(&ids).map(|[x, y, r, b]| self.view.snap_to([(x + r) / 2., (y + b) / 2.], part))
            }
        })
    }
    /// How far around the pointer the simulator's probe looks.
    fn probe_reach(&self) -> f64 {
        (5.0 / self.view.px_per_mm()).max(self.tools.grid * std::f64::consts::SQRT_2)
    }
    /// Highlight a net; its name again, or `None`, clears it.
    fn highlight(&mut self, net: Option<&str>) -> Result<(), String> {
        self.highlight_many(&net.map(str::to_owned).into_iter().collect::<Vec<_>>())
    }
    /// Highlight zero, one, or many nets on the canvas.
    fn highlight_many(&mut self, nets: &[String]) -> Result<(), String> {
        self.highlighted_net_chain = None;
        self.highlighted_sch_conn = None;
        self.highlight_bus_members = false;
        self.lit_for = (nets.iter().cloned().collect(), Default::default());
        if nets.is_empty() {
            self.light(Default::default());
        } else if self.doc.nets_wanted().is_some() {
            // What is on them is not known yet: `light_waiting` goes on when it is.
            self.lit_later = Some(nets.to_vec());
            return Ok(());
        } else {
            let lit = self.lit_by(nets)?;
            self.light(lit);
        }
        self.lit_later = None;
        Ok(())
    }
    /// Clear net highlighting and wipe both current and last highlight history (`~`).
    fn clear_highlight(&mut self) -> Result<(), String> {
        self.highlight_mem.clear();
        self.sch_highlight.clear();
        self.highlight(None)
    }
    /// While a track is drawn its own net stands out, and this waits.
    fn light(&mut self, lit: Lit) {
        match &mut self.lit {
            Some((_, after)) => *after = lit,
            None => (self.scene.highlighted, self.scene.lit_nets) = lit,
        }
    }
    /// What stands out for `nets`. On a board a pad does so alone, not with its whole footprint.
    fn lit_by(&mut self, nets: &[String]) -> Result<Lit, String> {
        if self.scene.nets.is_empty() {
            let mut ids = HashSet::new();
            for net in nets {
                ids.extend(self.doc.net_items(net)?);
            }
            return Ok((ids.into(), Default::default()));
        }
        Ok((Default::default(), nets.iter().map(|n| canvas::net_key(n)).collect()))
    }
    fn color(layers: &[LayerInfo], name: &str) -> u32 {
        layers
            .iter()
            .find(|l| l.name == name)
            .map_or((crate::theme::layer_color_u32(name) << 8) | 0xff, |l| l.color)
    }
    /// The missing connections, without those that end on something being carried.
    fn show_unrouted(&mut self, moving: HashSet<[u64; 2]>) {
        let still = |line: &[XY; 2]| moving.is_empty() || !line.iter().any(|p| moving.contains(&p.map(f64::to_bits)));
        let (mut lines, mut meta) = (Vec::new(), Vec::new());
        for u in self.unrouted.iter().filter(|u| !self.hidden_nets.contains(&u.net)) {
            for (i, line) in u.lines.iter().enumerate() {
                if still(line) {
                    lines.push(*line);
                    meta.push(
                        u.meta
                            .get(i)
                            .copied()
                            .unwrap_or(canvas::AirwireMeta { layers: [u64::MAX; 2], owners: [0; 2], pads: [0; 2], net: 0 }),
                    );
                }
            }
        }
        self.scene.airwires = lines.into();
        self.scene.airwire_meta = meta.into();
    }
    /// The nets being drawn stand out until they are done. Then what stood out before does again.
    fn light_drawn_nets(&mut self) -> Result<(), String> {
        let nets: Vec<String> = self.tools.drawing().into_iter().map(str::to_owned).collect();
        if self.lit.as_ref().map_or(nets.is_empty(), |l| l.0 == nets) {
            return Ok(());
        }
        let before = self.lit.take().map_or_else(|| (self.scene.highlighted.clone(), self.scene.lit_nets.clone()), |l| l.1);
        if nets.is_empty() {
            (self.scene.highlighted, self.scene.lit_nets) = before;
            return Ok(());
        }
        (self.scene.highlighted, self.scene.lit_nets) = self.lit_by(&nets)?;
        self.lit = Some((nets, before));
        Ok(())
    }
    /// Clear temporary dynamic ratsnest move lines and restore suppressed anchors
    /// (`pcbnew.Control.hideDynamicRatsnest`, `connectivity_data.cpp:402-415`),
    /// leaving per-pad `local_ratsnest_ids` and active routing guides untouched.
    fn hide_dynamic_ratsnest(&mut self) {
        self.dynamic_ratsnest_hidden = self.tools.carried();
        if self.carried.take().is_some() {
            self.show_unrouted(Default::default());
        }
    }
    /// Where the carried items connect, and what the drawn track still has to reach.
    fn show_guides(&mut self) -> Result<(), String> {
        let _span = crate::profiler::scope("edit", "show_guides");
        self.scene.guides.clear();
        self.light_drawn_nets()?;
        let (revision, far) = (self.doc.revision(), |a: XY, b: XY| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2));
        const MAX_DYNAMIC_RATSNEST_ITEMS: usize = 256;
        let carried_now = self.tools.carried();
        let suppressed = dynamic_ratsnest_suppressed(&mut self.dynamic_ratsnest_hidden, carried_now)
            || self.tools.selection.len() > MAX_DYNAMIC_RATSNEST_ITEMS;
        if carried_now.is_some() && !suppressed {
            if !self.carried.as_ref().is_some_and(|c| c.0 == revision && c.1.iter().eq(&self.tools.selection)) {
                let ids: Vec<u64> = self.tools.selection.iter().copied().collect();
                let mut loose = self.doc.loose(&ids)?;
                // Sort stationary endpoints by X once so per-mouse-move nearest lookup prunes via dx^2 >= best.
                for l in &mut loose {
                    l.there.sort_by(|a, b| a[0].total_cmp(&b[0]));
                }
                self.show_unrouted(loose.iter().flat_map(|l| &l.here).map(|p| p.map(f64::to_bits)).collect());
                self.carried = Some((revision, ids, loose));
            }
            for l in self.carried.iter().flat_map(|c| &c.2).filter(|l| !self.hidden_nets.contains(&l.net)) {
                if self.tools.is_spread() || l.there.is_empty() {
                    continue;
                }
                let mut best: Option<(f64, [XY; 2])> = None;
                for &raw_a in &l.here {
                    let a = self.tools.lands(raw_a);
                    let mid = l.there.partition_point(|b| b[0] < a[0]);
                    for &b in &l.there[mid..] {
                        let dx = b[0] - a[0];
                        if best.is_some_and(|(d2, _)| dx * dx >= d2) {
                            break;
                        }
                        let d2 = far(a, b);
                        if best.is_none_or(|(cur, _)| d2 < cur) {
                            best = Some((d2, [a, b]));
                        }
                    }
                    for &b in l.there[..mid].iter().rev() {
                        let dx = a[0] - b[0];
                        if best.is_some_and(|(d2, _)| dx * dx >= d2) {
                            break;
                        }
                        let d2 = far(a, b);
                        if best.is_none_or(|(cur, _)| d2 < cur) {
                            best = Some((d2, [a, b]));
                        }
                    }
                }
                self.scene.guides.extend(best.map(|n| n.1));
            }
        } else if self.carried.take().is_some() {
            self.show_unrouted(Default::default());
        }
        match self.tools.heading() {
            Some((net, from, head)) => {
                if !self.aim.as_ref().is_some_and(|a| a.0 == revision && a.1 == net && a.2 == from) {
                    self.aim = Some((revision, net.into(), from, self.doc.route_targets(net, from, self.tools.began_on())?));
                }
                let nearest = self.aim.as_ref().and_then(|a| nearest_target(a, head));
                self.scene.guides.extend(nearest.map(|p| [head, p.at]));
            }
            None => (self.aim, self.joins) = (None, None),
        }
        Ok(())
    }
    /// The points of the one selected item, unless it is locked.
    fn show_figure(&mut self) -> Result<(), String> {
        let (first, count) = (self.tools.selection.first().copied(), self.tools.selection.len());
        let one = first.filter(|_| count == 1);
        let now = first.map(|id| (self.doc.revision(), id, count));
        if self.figured != now {
            self.figured = now;
            let ids: Vec<u64> = self.tools.selection.iter().copied().collect();
            let tuning = self.doc.tuning_box(&ids)?.map(|b| (ids[0], crate::engine::Drawn { figure: crate::editors::corners::Figure::Tuning(Box::new(b)), layer: String::new(), width: 0. }));
            let figure = match one {
                _ if tuning.is_some() => tuning,
                Some(id) if !self.doc.kind(id)?.1 => self.doc.figure(id)?.map(|f| (id, f)),
                _ => None,
            };
            self.tools.set_figure(figure);
        }
        Ok(())
    }
    fn sync_sim_exclusions(
        &mut self,
        enabled: bool,
        project: Option<&str>,
        sheet_path: Option<&str>,
        variant_root: Option<&Path>,
    ) {
        if !enabled {
            self.sim_exclusions.clear();
            return;
        }
        let active_variant = match match variant_root {
            Some(root) => crate::engine::agents::current_variant_for_path(root, 1),
            None => crate::engine::agents::current_variant(self.doc.handle(), 1),
        } {
            Ok(v) => v.unwrap_or_default(),
            // Engine busy or variant unconfirmed: keep currently displayed markers instead of
            // flashing back to the base variant.
            Err(_) => return,
        };
        let revision = self.doc.revision();
        let shown_copy = self.doc.shown_copy();
        let sheet_path_str = sheet_path.unwrap_or("");
        let doc = &mut self.doc;
        let scene = &self.scene;
        self.sim_exclusions.sync(
            enabled,
            revision,
            shown_copy,
            sheet_path_str,
            &active_variant,
            || {
                let Ok(text) = doc.text() else {
                    return Vec::new();
                };
                if !sim_exclusions::may_have_sim_exclusions(&text) {
                    return Vec::new();
                }
                let Ok(sch_root) = super::sexpr::parse(&text) else {
                    return Vec::new();
                };
                let body_map = sim_exclusions::symbol_body_bounds(
                    scene,
                    kicad_blood_sys::KB_LAYER_SYMBOL as i32,
                );
                let var_opt = (!active_variant.is_empty()).then_some(active_variant.as_str());
                sim_exclusions::collect_sim_exclusion_markers(
                    &sch_root,
                    project,
                    sheet_path,
                    var_opt,
                    |uuid| doc.find(uuid).ok().and_then(|id| body_map.get(&id).copied()),
                )
            },
        );
    }

    fn show_tools(&mut self) -> Result<(), String> {
        let _span = crate::profiler::scope("edit", "show_tools");
        self.show_figure()?;
        self.show_ghost();
        let layers = &self.layers;
        let carry = self.tools.gpu_carry_offset();
        self.scene.carry_offset = carry;
        if (self.marked.0, self.marked.1) != (self.tools.selection.rev(), self.scene.selected.rev()) || self.marked.2 != self.bright {
            let same = self.scene.selected.len() == self.tools.selection.len() + self.bright.len()
                && self.tools.selection.iter().chain(&self.bright).all(|id| self.scene.selected.contains(id));
            if !same {
                self.scene.selected = self.tools.selection.iter().chain(&self.bright).copied().collect();
            }
            self.marked = (self.tools.selection.rev(), self.scene.selected.rev(), self.bright.clone());
        }
        self.scene.overlay =
            self.tools.preview_scene(&self.scene, self.view.px_per_mm(), &|name| Self::color(layers, name), carry.is_some());
        self.scene.overlay.extend(self.sim_exclusions.items().iter().cloned());
        board_structure::overlay(self);
        let gap = 2. / self.view.px_per_mm();
        self.scene.overlay.extend(self.children.iter().map(|c| {
            let [x, y, r, b] = [c.bounds[0] - gap, c.bounds[1] - gap, c.bounds[2] + gap, c.bounds[3] + gap];
            let outline = canvas::Shape::Polygon([[x, y], [r, y], [r, b], [x, b]].into(), gap);
            canvas::Item { id: 0, layer: 0, color: CHILD, shape: outline }
        }));
        if self.inductor_preview {
            if let Some([from, to]) = self.axis {
                self.scene.overlay.extend(microwave::inductor_preview_items(
                    from,
                    to,
                    self.view.px_per_mm(),
                ));
            }
        } else {
            self.scene.overlay.extend(self.axis_line());
        }
        self.scene.overlay.extend(self.sketched());
        self.show_guides()
    }
}

/// The outline around a pad or pin a caller pointed out.
const CHILD: u32 = 0xffe066ff;

/// What the one-line prompt is collecting.
#[derive(Clone, Debug, PartialEq)]
enum Ask {
    ChangeSheet(Vec<(String, String, PathBuf)>),
    Wizard(footprint_wizard::Question),
    RemoteProvider,
    Team(Box<team_library::Question>),
    Chain(net_chain_edit::Question),
    Structure(Box<board_structure::Form>),
    Label(LabelKind),
    SheetName,
    SheetFile { name: String },
    TopSheetName,
    TopSheetFile { name: String },
    /// The labels inside the sheet that have no pin yet, with their shapes.
    SheetPin { inside: Vec<(String, String)> },
    /// The footprint to carry, out of all on the board as the list shows them.
    PartToMove { parts: Vec<String> },
    /// The pattern of nets that get a class, out of all of these.
    ClassNets { nets: Vec<String> },
    ClassName { pattern: String },
    /// One of the nets in the bus at `at`.
    Unfold { at: XY, nets: Vec<String> },
    /// The pin whose place, or whose label, `from` gets, out of all these.
    SwapPin { from: crate::engine::Swappable, with: Vec<(String, crate::engine::Swappable)>, labels: bool },
    Text,
    /// The file of a picture, when there is no file chooser to ask.
    Picture,
    /// The file of a board to append, in the same case.
    Board,
    ImportSheet,
    DrawSheetFromFile,
    Part,
    /// Another footprint for these parts, which go by `names`.
    Footprint { names: String },
    SaveAs,
    SaveCopy,
    /// The page of this copy of a sheet.
    SheetPage { instance: String, name: String },
    Find,
    /// All the text there is to replace in.
    Replace(Vec<replace::Line>),
    With { old: String, lines: Vec<replace::Line> },
    /// The item's editable properties, and which one is showing. Tab moves on.
    Property { id: u64, fields: Vec<(String, String)>, index: usize },
    /// A setting of the tool in hand.
    Option(Opt),
    /// What a corridor or plane just drawn is for, and a note on the routing plan.
    PlanNets { layer: String, path: Vec<XY> },
    PlanNet { layer: String, outline: Vec<XY> },
    PlanNote { layer: String, at: XY, target: String },
    /// The note of a comment to Backplane. It may have several lines.
    Comment(Box<comment::Draft>),
    PlanSplit { id: String },
    /// The version of the local history to compare with.
    Version { of: PathBuf, versions: Vec<local_history::Version> },
    /// The layer the picked items of the plan go to.
    PlanLayer { ids: std::collections::BTreeSet<String> },
    /// A commit message, a branch, a name: what the Version Control panel needs.
    VersionControl(version_control::Question),
    /// How large the corners become.
    Corner(super::tools::Corner),
    /// The layer a via goes to, from where the cursor was: as pointed at, and on the grid.
    ViaTo { sort: routing::Sort, raw: XY, at: XY },
    /// The preset of a microvia stack to place, or for the end of a track as `ViaTo`.
    Stack { routed: Option<(XY, XY)> },
    /// How near counts, or how far around.
    Mend(super::tools::Mend),
    /// How far apart Spread Tracks moves tracks.
    SpreadDistance,
    /// Pick a hierarchical sheet to select on the board.
    SelectOnSheet(Vec<(String, String)>),
    /// Size prompt for `pcbnew.MicrowaveTool.createGap` / `createStub` / `createStubArc`.
    MicrowaveSize(microwave::MicrowaveKind),
    /// Second prompt (angle in degrees) for `pcbnew.MicrowaveTool.createStubArc`.
    MicrowaveArcAngle { radius_nm: i64 },
    /// Length prompt for `pcbnew.MicrowaveTool.createLine` (`mw_inductor`).
    MicrowaveInductorLength {
        start_nm: (i64, i64),
        end_nm: (i64, i64),
        track_width_nm: i64,
    },
    /// Component value prompt for `pcbnew.MicrowaveTool.createLine` (`mw_inductor`).
    MicrowaveInductorValue {
        start_nm: (i64, i64),
        end_nm: (i64, i64),
        length_nm: i64,
        track_width_nm: i64,
    },
    /// Confirmation prompt when a Specctra `.ses` import has skipped items, unknown nets,
    /// or would wipe unlocked routing while adding zero routes/vias.
    ConfirmSpecctraImport {
        board_path: PathBuf,
        revision: u64,
        ses_text: String,
        prompt: String,
    },
}
struct Prompt {
    ask: Ask,
    value: String,
    /// What it can be, when that is known: nets, layers.
    choices: Vec<String>,
    /// Typing narrows the choices; the value it opened with does not.
    typed: bool,
    /// The choice reached with the arrow keys.
    at: Option<usize>,
}
impl Prompt {
    /// Whether the choices are nets of the board, which are shown as they are read.
    fn of_nets(&self) -> bool {
        !self.choices.is_empty() && match &self.ask {
            Ask::Option(Opt::Net) | Ask::PlanNet { .. } | Ask::PlanNets { .. } | Ask::PlanSplit { .. } => true,
            Ask::Property { fields, index, .. } => fields[*index].0 == "Net",
            _ => false,
        }
    }
    fn said(&self, text: &str) -> String {
        if self.of_nets() { crate::engine::net_shown(text) } else { text.to_owned() }
    }
    fn matches(&self) -> Vec<&String> {
        match &self.ask {
            Ask::Find if self.typed => return find::ranked(&self.choices, &self.value),
            Ask::Part | Ask::Footprint { .. } if self.typed => return change_footprint::named(&self.choices, &self.value),
            Ask::Replace(lines) => {
                let old = self.value.trim();
                return lines.iter().zip(&self.choices).filter(|(l, _)| l.text.contains(old)).map(|(_, c)| c).collect();
            }
            Ask::With { .. } | Ask::ClassNets { .. } => return self.choices.iter().collect(),
            _ => {}
        }
        let want = if self.typed { self.said(self.value.trim()).to_lowercase() } else { String::new() };
        self.choices.iter().filter(|c| self.said(c).to_lowercase().contains(&want)).collect()
    }
    /// Whether it may have several lines. Those are shown below its title.
    fn is_long(&self) -> bool {
        matches!(&self.ask, Ask::Comment(_)) || matches!(&self.ask, Ask::VersionControl(q) if q.is_long())
    }
    fn is_secret(&self) -> bool {
        matches!(&self.ask, Ask::VersionControl(q) if q.is_secret())
    }
    /// The net that is typed and not there yet, offered below those that are, as in KiCad.
    fn new_net(&self) -> Option<&str> {
        let takes = match &self.ask {
            Ask::Option(Opt::Net) => true,
            Ask::Property { fields, index, .. } => fields[*index].0 == "Net",
            _ => false,
        };
        let name = self.value.trim();
        let known = || self.choices.iter().any(|c| *c == name || crate::engine::net_shown(c) == name);
        (takes && self.typed && !name.is_empty() && !known()).then_some(name)
    }
    /// Whether Enter makes a new net.
    fn makes_net(&self) -> bool {
        self.new_net().is_some() && self.choice() == Some(self.matches().len())
    }
    /// The choice Enter takes. Emptied, it means none at all.
    fn choice(&self) -> Option<usize> {
        if matches!(self.ask, Ask::Replace(_) | Ask::With { .. } | Ask::ClassNets { .. }) {
            return None;
        }
        let value = self.value.trim();
        let found = self.matches();
        let rows = found.len() + usize::from(self.new_net().is_some());
        self.at.filter(|&i| i < rows).or_else(|| found.iter().position(|c| *c == value)).or_else(|| found.iter().position(|c| self.said(c) == self.said(value))).or_else(|| {
            // A figure, a message or a new name is meant as it is typed, whatever it is the beginning of.
            let figure = matches!(&self.ask, Ask::Option(o) if o.is_size()) || matches!(&self.ask, Ask::VersionControl(_));
            (self.typed && !figure && !value.is_empty() && rows > 0).then_some(0)
        })
    }
    fn answer(&self) -> String {
        self.choice().and_then(|i| self.matches().get(i).map(|c| c.to_string())).unwrap_or_else(|| self.value.trim().to_string())
    }
    /// What would become of each text, as the new one is typed.
    fn preview(&mut self) {
        if let Ask::ClassNets { nets } = &self.ask {
            self.choices = net_classes::matching(nets, self.value.trim());
        }
        if let Ask::With { old, lines } = &self.ask {
            let new = self.value.trim();
            self.choices = lines.iter().map(|l| l.changed(old, new)).collect();
        }
    }
    fn step(&mut self, by: isize) {
        let n = (self.matches().len() + usize::from(self.new_net().is_some())) as isize;
        if n > 0 {
            let next = self.choice().map_or(if by > 0 { 0 } else { n - 1 }, |i| (i as isize + by).rem_euclid(n));
            self.at = Some(next as usize);
        }
    }
}

/// A staged schematic edit belongs to a file and an instance, regardless of
/// which sheet is visible when EndCommit arrives.
struct PendingEdit {
    path: PathBuf,
    instance: Option<(String, String)>,
    revision: u64,
    edit: Edit,
}

struct Transaction {
    actor: String,
    mode: EditorMode,
    /// The document it began on, which its pane may not show any more when it ends.
    on: u64,
    path: PathBuf,
    edits: usize,
    pending: Vec<PendingEdit>,
}

/// Key for `GetMarkers` results shared across split panes on `self.group.main`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum MarkerKey {
    /// Board handle (automatically invalidated on reload, which creates a new handle).
    Pcb(u64),
    /// Canonical schematic root path (preserved across sheet switches within the same project).
    Schematic(PathBuf),
}

/// Key for `SetHostMarkers` overlay state shared across split panes on `self.group.main`.
/// Uses canonical document paths so host review markers survive board reloads and sheet switches
/// (matching KiCad `HOST_MARKERS_TOOL::Reset`), while remaining isolated per board/project.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum HostMarkerKey {
    Pcb(PathBuf),
    Schematic(PathBuf),
}

/// One resolved host review marker (`kiapi.backplane.embed.HostMarker`).
#[derive(Clone, Debug, PartialEq)]
struct HostMarkerEntry {
    set: String,
    id: String,
    title: String,
    detail: String,
    severity: u8,
    at_nm: [i64; 2],
    at_mm: XY,
    items: Vec<String>,
    sheet_path: String,
    layer: String,
}

impl HostMarkerEntry {
    fn to_embed_json(&self, mode: EditorMode) -> Value {
        let severity = match self.severity {
            2 => "error",
            1 => "warning",
            _ => "info",
        };
        let mut obj = serde_json::json!({
            "type": "host",
            "severity": severity,
            "message": self.title,
            "x_nm": self.at_nm[0],
            "y_nm": self.at_nm[1],
            "items": self.items,
            "host": {
                "set": self.set,
                "id": self.id,
            },
        });
        if mode == EditorMode::Pcb && !self.layer.is_empty() {
            obj["layer"] = Value::String(self.layer.clone());
        }
        if mode == EditorMode::Schematic && !self.sheet_path.is_empty() {
            obj["sheet_path"] = Value::String(self.sheet_path.clone());
        }
        obj
    }
}

/// Private per-row DRC/ERC exclusion identity stored on `KicadBloodPane`, keyed by `ViolationEntry::id`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ExclusionTarget {
    code: String,
    message: String,
    marker_id: Option<String>,
    item_uuids: Vec<String>,
    pos_nm: Option<[i64; 2]>,
    canonical_layer: Option<String>,
    layer_unresolvable: bool,
    items_missing_from_board: bool,
    sheet_path: Option<String>,
}

fn normalized_uuid_set(uuids: &[String]) -> Vec<String> {
    let mut out: Vec<String> = uuids
        .iter()
        .map(|u| u.trim().to_ascii_lowercase())
        .filter(|u| !u.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

fn mark_stored_marker_excluded(
    stored: &mut [Value],
    target: &ExclusionTarget,
    pos_nm: [i64; 2],
    layer: Option<&str>,
) -> bool {
    let want_items = normalized_uuid_set(&target.item_uuids);
    let found = stored.iter_mut().find(|m| {
        if m["excluded"].as_bool().unwrap_or(false) {
            return false;
        }
        if let Some(id) = target.marker_id.as_deref() {
            if m["id"].as_str() != Some(id) {
                return false;
            }
        }
        let same_pos =
            m["x_nm"].as_i64() == Some(pos_nm[0]) && m["y_nm"].as_i64() == Some(pos_nm[1]);
        let same_type = m["type"]
            .as_str()
            .unwrap_or("")
            .eq_ignore_ascii_case(&target.code);
        let same_layer = match layer {
            Some(l) => m["layer"].as_str().unwrap_or("") == l,
            None => true,
        };
        let same_sheet = match target.sheet_path.as_deref() {
            Some(sp) => m["sheet_path"].as_str().unwrap_or("") == sp,
            None => true,
        };
        if !(same_pos && same_type && same_layer && same_sheet) {
            return false;
        }
        let got_items: Vec<String> = m["items"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|u| u.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        normalized_uuid_set(&got_items) == want_items
    });
    if let Some(m) = found {
        m["excluded"] = json!(true);
        m["severity"] = json!("exclusion");
        true
    } else {
        false
    }
}

fn resolve_exclusion_target<'a>(
    violations: &'a [ui::ViolationEntry],
    targets: &'a HashMap<u64, ExclusionTarget>,
    selected_id: u64,
) -> Result<(usize, &'a ui::ViolationEntry, &'a ExclusionTarget), String> {
    let idx = violations
        .iter()
        .position(|v| v.id == selected_id)
        .ok_or_else(|| "Selected violation is no longer present.".to_owned())?;
    let v = &violations[idx];
    let target = targets
        .get(&v.id)
        .ok_or_else(|| "Selected violation metadata is missing; rerun DRC first.".to_owned())?;
    if target.code != v.code || target.message != v.message {
        return Err("Selected violation no longer matches the active report; rerun DRC first.".into());
    }
    Ok((idx, v, target))
}

/// Notes remain addressable through IPC, without a canvas glyph or mouse target.
fn host_marker_color(severity: u8) -> Option<u32> {
    match severity {
        2 => Some(0xed459eff), // error: magenta (0.93, 0.27, 0.62)
        1 => Some(0xfaa82eff), // warning: amber (0.98, 0.66, 0.18)
        _ => None,
    }
}

/// Normalize host marker coordinates to editor internal units: PCB is exact 1 nm, while
/// KiCad's schematic editor uses 100 nm internal units (`api_handler_sch.cpp:3500,3740`).
fn normalize_host_marker_nm(mode: EditorMode, x_nm: i64, y_nm: i64) -> ([i64; 2], XY) {
    let [x, y] = if mode == EditorMode::Schematic {
        [
            ((x_nm as f64 / 100.0).round() as i64) * 100,
            ((y_nm as f64 / 100.0).round() as i64) * 100,
        ]
    } else {
        [x_nm, y_nm]
    };
    ([x, y], [x as f64 / 1e6, y as f64 / 1e6])
}

/// Return true if `sheet` contains any schematic item (or sheet pin) with the given UUID.
fn sexpr_has_item_uuid(sheet: &super::sexpr::Sexpr, uuid: &str) -> bool {
    for child in sheet.items().iter().skip(1) {
        let key = child.key();
        if matches!(
            key,
            "version" | "generator" | "generator_version" | "uuid" | "paper" | "title_block" | "lib_symbols" | "sheet_instances" | "symbol_instances"
        ) {
            continue;
        }
        if child.get("uuid").is_some_and(|u| u.arg(0).eq_ignore_ascii_case(uuid)) {
            return true;
        }
        if key == "sheet"
            && child
                .all("pin")
                .any(|pin| pin.get("uuid").is_some_and(|u| u.arg(0).eq_ignore_ascii_case(uuid)))
        {
            return true;
        }
    }
    false
}

/// Infer a schematic host marker's KIID `sheet_path` in item order then hierarchy order
/// (`api_handler_sch.cpp:3480–3495`), independent of which sheet is currently displayed
/// and decoupled from geometry extraction.
fn infer_schematic_sheet_path(
    items: &[String],
    tree_copies: &[(String, &super::sexpr::Sexpr)],
) -> Option<String> {
    for uuid in items {
        for (copy_path, sexpr) in tree_copies {
            if sexpr_has_item_uuid(sexpr, uuid) {
                return Some(copy_path.clone());
            }
        }
    }
    None
}

/// True when a schematic tab `(file, instance)` belongs to `tree` (mirroring `tabs.rs:369–383`).
fn schematic_tab_in_tree(
    tree: &super::schematic_hierarchy::HierarchyTree,
    file: &Path,
    instance: Option<&str>,
) -> bool {
    (is_file(file, &tree.root_file) && matches!(instance, None | Some("/")))
        || tree.nodes.iter().any(|n| {
            is_file(&n.file, file) && instance.is_none_or(|inst| inst == n.instance_path)
        })
}

/// Retain only host marker sets whose canonical board or schematic root is still open in some pane.
fn prune_host_markers(
    map: &mut HashMap<HostMarkerKey, std::collections::BTreeMap<String, Vec<HostMarkerEntry>>>,
    live: &HashSet<HostMarkerKey>,
) {
    map.retain(|k, _| live.contains(k));
}

fn host_sheet_matches(marker_path: &str, active_kicad_path: &str, root_uuid: &str) -> bool {
    if marker_path.is_empty() {
        return true;
    }
    if marker_path == "/" {
        if active_kicad_path == "/" {
            return true;
        }
        return !root_uuid.is_empty()
            && active_kicad_path
                .trim_end_matches('/')
                .eq_ignore_ascii_case(&format!("/{root_uuid}"));
    }
    marker_path
        .trim_end_matches('/')
        .eq_ignore_ascii_case(active_kicad_path.trim_end_matches('/'))
}

fn parse_xy_pair(node: &super::sexpr::Sexpr) -> Option<XY> {
    let x: f64 = node.arg(0).parse().ok()?;
    let y: f64 = node.arg(1).parse().ok()?;
    Some([x, y])
}

/// Extract a best-effort world-space (mm) bounding box for a schematic item by UUID from a parsed `Sexpr`.
fn sexpr_item_bounds(sheet: &super::sexpr::Sexpr, uuid: &str) -> Option<canvas::Rect> {
    let mut bounds: Option<canvas::Rect> = None;
    let merge_pt = |acc: &mut Option<canvas::Rect>, [x, y]: XY| {
        let r = [x, y, x, y];
        *acc = Some(match *acc {
            Some(prev) => shared::union(prev, r),
            None => r,
        });
    };
    for child in sheet.items().iter().skip(1) {
        let key = child.key();
        if matches!(
            key,
            "version" | "generator" | "generator_version" | "uuid" | "paper" | "title_block" | "lib_symbols" | "sheet_instances" | "symbol_instances"
        ) {
            continue;
        }
        let matches_self = child
            .get("uuid")
            .is_some_and(|u| u.arg(0).eq_ignore_ascii_case(uuid));
        if matches_self {
            if let Some(pts) = child.get("pts") {
                for xy in pts.all("xy") {
                    if let Some(p) = parse_xy_pair(xy) {
                        merge_pt(&mut bounds, p);
                    }
                }
            }
            for tag in ["start", "mid", "end"] {
                if let Some(node) = child.get(tag) && let Some(p) = parse_xy_pair(node) {
                    merge_pt(&mut bounds, p);
                }
            }
            if let Some(center) = child.get("center") && let Some([cx, cy]) = parse_xy_pair(center) {
                let r = child.get("radius").and_then(|n| n.num(0)).unwrap_or(0.0).abs();
                merge_pt(&mut bounds, [cx - r, cy - r]);
                merge_pt(&mut bounds, [cx + r, cy + r]);
            }
            if let Some(at) = child.get("at") && let Some([x, y]) = parse_xy_pair(at) {
                merge_pt(&mut bounds, [x, y]);
                if let Some(sz) = child.get("size") && let Some([w, h]) = parse_xy_pair(sz) {
                    merge_pt(&mut bounds, [x + w, y + h]);
                }
            }
            continue;
        }
        if key == "sheet" {
            for pin in child.all("pin") {
                if pin.get("uuid").is_some_and(|u| u.arg(0).eq_ignore_ascii_case(uuid))
                    && let Some(at) = pin.get("at")
                    && let Some(p) = parse_xy_pair(at)
                {
                    merge_pt(&mut bounds, p);
                }
            }
        }
    }
    bounds
}

fn hit_host_marker<'a>(
    sets: &'a std::collections::BTreeMap<String, Vec<HostMarkerEntry>>,
    mode: EditorMode,
    active_kicad_path: &str,
    root_uuid: &str,
    at: XY,
    radius: f64,
) -> Option<&'a HostMarkerEntry> {
    let mut best: Option<(&HostMarkerEntry, f64)> = None;
    for markers in sets.values() {
        for m in markers {
            if host_marker_color(m.severity).is_none() {
                continue;
            }
            if mode == EditorMode::Schematic && !host_sheet_matches(&m.sheet_path, active_kicad_path, root_uuid) {
                continue;
            }
            let dist = (m.at_mm[0] - at[0]).hypot(m.at_mm[1] - at[1]);
            if dist <= radius && best.is_none_or(|(_, d)| dist < d) {
                best = Some((m, dist));
            }
        }
    }
    best.map(|(m, _)| m)
}

/// Whether dynamic move ratsnest lines stay suppressed for the current `tools.carried()` delta.
/// Clears suppression automatically when the move ends (`None`) or advances to a new delta.
fn dynamic_ratsnest_suppressed(hidden: &mut Option<XY>, carried: Option<XY>) -> bool {
    match (*hidden, carried) {
        (Some(h), Some(c)) if h == c => true,
        _ => {
            *hidden = None;
            false
        }
    }
}

/// Starting cursor position for `CursorStep` before stepping by `(dx, dy)`:
/// - In idle Select (`!busy`) when transitioning from pointer motion (`!keyboard_cursor`) with a
///   selection, recenter on the selection's bounding-box center (KiCad `common_tools.cpp:120-123`).
/// - While any tool is active (`busy`, e.g. dragging a track after moving the mouse to `y=1.0`),
///   preserve the live cursor so the first arrow step advances from `y=1.0` to `y=1.5`.
fn cursor_step_start_point(
    cursor: Option<XY>,
    keyboard_cursor: bool,
    busy: bool,
    sel_bounds: Option<[f64; 4]>,
) -> Option<XY> {
    if !keyboard_cursor && !busy && let Some([x0, y0, x1, y1]) = sel_bounds {
        Some([(x0 + x1) * 0.5, (y0 + y1) * 0.5])
    } else {
        cursor
    }
}

/// Where a click by key is: right under the mouse, or on the cursor, which keeps to the grid.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Mouse,
    Cursor,
}

/// Compute `(raw, at)` for `common.Control.cursorClick` / `cursorDblClick`:
/// - Uses the current cursor if set, otherwise viewport center.
/// - When `keyboard_cursor` is active (e.g. after arrow-key stepping to `X = 5.2` on a `0.2`
///   track grid while current grid is `0.5`), preserves `raw` verbatim without re-snapping via `meant()`.
fn resolve_cursor_click_point(
    cursor: Option<XY>,
    keyboard_cursor: bool,
    center: XY,
    snap: impl FnOnce(XY) -> XY,
) -> (XY, XY) {
    let raw = cursor.unwrap_or(center);
    let at = if keyboard_cursor { raw } else { snap(raw) };
    (raw, at)
}

/// Cache stamp for schematic ERC canvas markers so `alone()` skips `canonicalize()` and vector
/// rebuilds on unchanged frames (e.g. panning/zooming), while invalidating on report changes,
/// root switches (including copied roots with identical UUIDs), instance switches, or visibility toggles.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ErcCanvasStamp {
    markers_gen: u64,
    doc_handle: u64,
    root_path: Option<PathBuf>,
    active_kicad: String,
    root_uuid: String,
    vis: ErcVisibility,
}

/// Update schematic canvas ERC markers only when `stamp` differs from `cached_stamp`.
/// Clears non-custom markers on cache miss (`lookup() == None`) and preserves custom markers.
fn sync_erc_canvas_markers(
    scene_markers: &mut Vec<canvas::Marker>,
    custom_markers: bool,
    cached_stamp: &mut Option<ErcCanvasStamp>,
    stamp: ErcCanvasStamp,
    lookup: impl FnOnce() -> Option<Vec<canvas::Marker>>,
) -> bool {
    if custom_markers {
        return false;
    }
    if cached_stamp.as_ref() == Some(&stamp) {
        return false;
    }
    match lookup() {
        Some(rebuilt) => *scene_markers = rebuilt,
        None => scene_markers.clear(),
    }
    *cached_stamp = Some(stamp);
    true
}

/// Schematic ERC marker visibility flags (`eeschema_settings.cpp:213-220`, `sch_editor_control.cpp:3552-3581`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ErcVisibility {
    errors: bool,
    warnings: bool,
    exclusions: bool,
}
impl Default for ErcVisibility {
    fn default() -> Self {
        Self { errors: true, warnings: true, exclusions: false }
    }
}

/// Resolve the canvas color for one schematic ERC marker under `vis` (`sch_marker.cpp:335-348`):
/// - Report-only `unresolved_sheet_path` rows never appear on the canvas.
/// - `excluded` takes precedence over severity (`show_erc_exclusions`).
/// - `"ignore"` has no layer and is never drawn.
fn erc_marker_color(m: &Value, vis: ErcVisibility) -> Option<u32> {
    if m["unresolved_sheet_path"].as_str().is_some_and(|s| !s.is_empty()) {
        return None;
    }
    if m["excluded"].as_bool().unwrap_or(false) {
        return vis.exclusions.then_some(0x8e98a8cc);
    }
    match m["severity"].as_str().unwrap_or_default() {
        "error" => vis.errors.then_some(0xff5c5cff),
        "ignore" => None,
        _ => vis.warnings.then_some(0xf2b84bff),
    }
}

/// Build schematic canvas markers from stored `last_markers` using the exact same `host_sheet_matches`
/// and `erc_marker_color` rules as `hit_drc_marker_filtered`.
fn erc_canvas_markers(
    markers: &[Value],
    active_kicad_path: &str,
    root_uuid: &str,
    vis: ErcVisibility,
) -> Vec<canvas::Marker> {
    markers
        .iter()
        .filter_map(|m| {
            let color = erc_marker_color(m, vis)?;
            let sp = m["sheet_path"].as_str().unwrap_or_default();
            if !sp.is_empty() && !host_sheet_matches(sp, active_kicad_path, root_uuid) {
                return None;
            }
            let x_mm = m["x_nm"].as_i64().unwrap_or(0) as f64 / 1e6;
            let y_mm = m["y_nm"].as_i64().unwrap_or(0) as f64 / 1e6;
            Some(canvas::Marker { at: [x_mm, y_mm], color })
        })
        .collect()
}

fn hit_drc_marker<'a>(
    markers: &'a [Value],
    mode: EditorMode,
    active_kicad_path: &str,
    root_uuid: &str,
    at: XY,
    radius: f64,
) -> Option<&'a Value> {
    hit_drc_marker_filtered(markers, mode, active_kicad_path, root_uuid, ErcVisibility::default(), at, radius)
}

fn hit_drc_marker_filtered<'a>(
    markers: &'a [Value],
    mode: EditorMode,
    active_kicad_path: &str,
    root_uuid: &str,
    vis: ErcVisibility,
    at: XY,
    radius: f64,
) -> Option<&'a Value> {
    let mut best: Option<(&Value, f64)> = None;
    for m in markers {
        if mode == EditorMode::Schematic {
            if erc_marker_color(m, vis).is_none() {
                continue;
            }
            let sp = m["sheet_path"].as_str().unwrap_or_default();
            if !sp.is_empty() && !host_sheet_matches(sp, active_kicad_path, root_uuid) {
                continue;
            }
        } else if m["excluded"].as_bool().unwrap_or(false) {
            continue;
        }
        let x_mm = m["x_nm"].as_i64().unwrap_or(0) as f64 / 1e6;
        let y_mm = m["y_nm"].as_i64().unwrap_or(0) as f64 / 1e6;
        let dist = (x_mm - at[0]).hypot(y_mm - at[1]);
        if dist <= radius && best.is_none_or(|(_, d)| dist < d) {
            best = Some((m, dist));
        }
    }
    best.map(|(m, _)| m)
}

/// Assign deterministic UUIDv5-format `id` strings to cached DRC/ERC markers that lack one,
/// so `GetMarkers` populates field 9 (`Marker.id`) and `ClickMarker{marker: id}` round-trips.
fn stamp_marker_ids(markers: &mut [Value]) {
    use std::hash::{Hash as _, Hasher as _};
    for (idx, m) in markers.iter_mut().enumerate() {
        // Report-only exclusions for removed/re-keyed sheets carry no marker ID in KiCad
        // (`api_handler_sch.cpp:3961–3983`) and must remain non-clickable in `GetMarkers`.
        if m["unresolved_sheet_path"].as_str().is_some_and(|s| !s.is_empty()) {
            continue;
        }
        if m["id"].as_str().is_some_and(|s| !s.is_empty()) {
            continue;
        }
        let mut h1 = std::collections::hash_map::DefaultHasher::new();
        idx.hash(&mut h1);
        m["type"].as_str().unwrap_or_default().hash(&mut h1);
        m["severity"].as_str().unwrap_or_default().hash(&mut h1);
        m["group"].as_str().unwrap_or_default().hash(&mut h1);
        m["x_nm"].as_i64().unwrap_or(0).hash(&mut h1);
        m["y_nm"].as_i64().unwrap_or(0).hash(&mut h1);
        let hi = h1.finish();

        let mut h2 = std::collections::hash_map::DefaultHasher::new();
        0x9e37_79b9_7f4a_7c15u64.hash(&mut h2);
        idx.hash(&mut h2);
        m["sheet_path"].as_str().unwrap_or_default().hash(&mut h2);
        m["message"].as_str().unwrap_or_default().hash(&mut h2);
        m["layer"].as_str().unwrap_or_default().hash(&mut h2);
        let lo = h2.finish();

        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&hi.to_be_bytes());
        bytes[8..].copy_from_slice(&lo.to_be_bytes());
        bytes[6] = (bytes[6] & 0x0f) | 0x50; // version 5
        bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
        let uuid = format!(
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            bytes[0], bytes[1], bytes[2], bytes[3],
            bytes[4], bytes[5], bytes[6], bytes[7],
            bytes[8], bytes[9], bytes[10], bytes[11],
            bytes[12], bytes[13], bytes[14], bytes[15],
        );
        m["id"] = Value::String(uuid);
    }
}

/// Find a host review marker by `(set, id)` across all sets.
fn find_host_marker<'a>(
    sets: &'a std::collections::BTreeMap<String, Vec<HostMarkerEntry>>,
    set: &str,
    id: &str,
) -> Option<&'a HostMarkerEntry> {
    sets.get(set)?.iter().find(|m| m.id == id)
}

/// Find a DRC/ERC marker by `id` (case-insensitive), preferring the currently displayed schematic
/// sheet instance first on shared screens (matching KiCad `api_handler_sch.cpp:3617–3637`).
fn find_drc_marker<'a>(
    markers: &'a [Value],
    mode: EditorMode,
    active_kicad_path: &str,
    root_uuid: &str,
    id: &str,
) -> Option<&'a Value> {
    if id.is_empty() {
        return None;
    }
    let matches_id = |m: &&Value| m["id"].as_str().is_some_and(|u| u.eq_ignore_ascii_case(id));
    if mode == EditorMode::Schematic {
        if let Some(m) = markers.iter().find(|m| {
            matches_id(m)
                && host_sheet_matches(
                    m["sheet_path"].as_str().unwrap_or_default(),
                    active_kicad_path,
                    root_uuid,
                )
        }) {
            return Some(m);
        }
    }
    markers.iter().find(matches_id)
}

/// Outcome of resolving a schematic ERC marker's `sheet_path` against the current hierarchy.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ErcClickTarget {
    /// `(file, instance_path)` to switch to, or `None` if the active instance already displays the screen.
    switch_to: Option<(PathBuf, String)>,
    /// The chosen KIID `sheet_path` to emit in `ET_MARKER_CLICKED`.
    chosen_sheet_path: String,
    /// Sheet identity hints (KIID path, instance path, human name/path) for matching `erc_drc.violations`.
    sheet_hints: Vec<String>,
}

fn resolve_erc_click_sheet(
    tree: &super::schematic_hierarchy::HierarchyTree,
    active_instance_path: &str,
    marker_sheet_path: &str,
) -> Option<ErcClickTarget> {
    let active_node = tree
        .find_by_path(active_instance_path)
        .or_else(|| tree.nodes.first());
    let active_kicad = active_node
        .map(|n| tree.kicad_instance_path(n))
        .unwrap_or_else(|| format!("/{}", tree.root_uuid));
    let node_hints = |n: &super::schematic_hierarchy::SheetNode| -> Vec<String> {
        let mut hints = vec![tree.kicad_instance_path(n), n.instance_path.clone()];
        let np = tree.name_path(&n.instance_path);
        if !np.is_empty() {
            hints.push(np);
        }
        if !n.name.is_empty() {
            hints.push(n.name.clone());
            hints.push(format!("/{}/", n.name));
        }
        hints
    };
    if marker_sheet_path.is_empty() {
        return Some(ErcClickTarget {
            switch_to: None,
            chosen_sheet_path: active_kicad,
            sheet_hints: active_node.map(node_hints).unwrap_or_default(),
        });
    }
    let target = tree.nodes.iter().find(|n| {
        host_sheet_matches(marker_sheet_path, &tree.kicad_instance_path(n), &tree.root_uuid)
    })?;
    if let Some(active) = active_node {
        // Shared-screen parity (`api_handler_sch.cpp:3617–3645`): if the active sheet displays the
        // same `.kicad_sch` file as the marker's sheet, stay on the active instance without
        // switching away, and emit the active instance's KIID path in `ET_MARKER_CLICKED`.
        if is_file(&active.file, &target.file) {
            return Some(ErcClickTarget {
                switch_to: None,
                chosen_sheet_path: active_kicad,
                sheet_hints: node_hints(active),
            });
        }
    }
    Some(ErcClickTarget {
        switch_to: Some((target.file.clone(), target.instance_path.clone())),
        chosen_sheet_path: tree.kicad_instance_path(target),
        sheet_hints: node_hints(target),
    })
}

fn select_panel_violation(
    violations: &[ui::ViolationEntry],
    message: &str,
    x_mm: f64,
    y_mm: f64,
    chosen_sheet_hints: &[String],
    is_active_sheet: bool,
) -> Option<u64> {
    let matches_pos = |v: &&ui::ViolationEntry| {
        if (v.x_mm - x_mm).abs() >= 1e-4 || (v.y_mm - y_mm).abs() >= 1e-4 {
            return false;
        }
        if v.message == message {
            return true;
        }
        if let Some(sheet) = v.sheet.as_deref()
            && v.message
                .strip_prefix(sheet)
                .and_then(|rest| rest.strip_prefix(' '))
                == Some(message)
        {
            return true;
        }
        chosen_sheet_hints.iter().any(|h| {
            !h.is_empty()
                && v.message
                    .strip_prefix(h.as_str())
                    .and_then(|rest| rest.strip_prefix(' '))
                    == Some(message)
        })
    };
    let matches_hint = |s: &str| {
        let s_trim = s.trim_matches('/');
        chosen_sheet_hints.iter().any(|h| {
            let h_trim = h.trim_matches('/');
            !h_trim.is_empty() && s_trim.eq_ignore_ascii_case(h_trim)
        })
    };
    if let Some(v) = violations
        .iter()
        .find(|v| matches_pos(v) && v.sheet.as_deref().is_some_and(matches_hint))
    {
        return Some(v.id);
    }
    if is_active_sheet
        && let Some(v) = violations.iter().find(|v| matches_pos(v) && v.sheet.is_none())
    {
        return Some(v.id);
    }
    violations.iter().find(matches_pos).map(|v| v.id)
}

pub struct KicadBloodPane {
    /// The file that is read back after it was changed as a whole, and what was done to it.
    reworked: Option<(PathBuf, String)>,
    options: Options,
    me: WeakEntity<KicadBloodPane>,
    /// The panes beside this one, and the main one's own picture while there are any.
    group: Rc<super::split::Group>,
    own: Option<Entity<super::split::Own>>,
    tabs: tabs::Tabs,
    wanted: Option<tabs::Wanted>,
    /// A file that a view of another kind asked for: who, whether beside it, and the pane that has it.
    asked: Option<(EntityId, PathBuf, bool, Option<EntityId>)>,
    /// The state of the open files that the other panes know of.
    told: Vec<(PathBuf, crate::engine::Mark)>,
    /// Files being written by a save.
    saving: Option<saving::Run>,
    seen_tree: u64,
    hover: Option<u64>,
    /// Where the pointer went since the last picture, to be looked up once for the next.
    hover_at: Option<XY>,
    /// What the other panes light up.
    probed: (tabs::Shown, Option<u64>),
    probe_from: Option<(Option<EntityId>, live_probe::ProbeEvent)>,
    probe_clear: Option<live_probe::ProbeEvent>,
    names: live_probe::Names,
    focus: FocusHandle,
    theme: Theme,
    ui: UiState,
    sheets: HashMap<EditorMode, Sheet>,
    /// Other open `.kicad_sch` sheets kept alive (preserving dirty edits, undo stacks, viewports,
    /// and Blood handles) so switching or editing across a multi-sheet hierarchy never refuses.
    parked_schematics: HashMap<PathBuf, Sheet>,
    /// The symbol and footprint editors, which bring their own chrome and keys.
    libraries: HashMap<EditorMode, Entity<LibraryEditor>>,
    /// Project `.kicad_pro` captured when a library editor was opened via Edit in Library
    /// (`Some(None)` when opened from a standalone schematic/board without a `.kicad_pro`).
    library_project: HashMap<EntityId, Option<PathBuf>>,
    /// The other libraries and footprints that are open, each with a tab.
    parked_libraries: Vec<Entity<LibraryEditor>>,
    project: Entity<ProjectManager>,
    /// Give the keyboard back to the view on screen once no overlay has it.
    refocus: bool,
    /// A host brings an editor up here and keeps the keyboard.
    keep_focus: bool,
    /// What the open prompt asks, as it is drawn.
    prompt_title: String,
    /// Optional exit callback installed by the standalone app (`main.rs`) for `Close(FK_UNKNOWN)`.
    /// Left `None` in embedded panes so whole-app `Close` never quits the host application.
    on_exit: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
    /// True only when `enable_standalone_exit` was called by standalone `main.rs`, allowing
    /// `Close(FK_UNKNOWN)` to hold the agents' turn until process exit.
    standalone_exit: bool,
    /// UTF-16 length of the active IME preedit/composition string (0 when not composing).
    ime_marked_utf16: usize,
    watching_plan: bool,
    /// What the mouse is doing to the routing plan.
    plan_hand: Option<plan::Hand>,
    /// Where the mouse last was on the canvas, for a note.
    plan_at: XY,
    corners: reshape::Last,
    /// What the outset form was last given, by the names of its rows.
    outset_kept: Vec<(String, String)>,
    /// The same for Create from Selection.
    convert_kept: Vec<(String, String)>,
    /// The ticks of Filter Selected Items.
    filter_picks: crate::engine::Picks,
    editing: super::editing::Editing,
    /// The preset of the last microvia stack.
    stack_kept: String,
    /// For Repeat Last Item: what was last drawn on a sheet.
    last_made: Option<Edit>,
    /// Buffer for Copy / Apply Pad Settings (`pcbnew.PadTool.{Copy,Apply}PadSettings`).
    pad_settings: Option<crate::engine::PadSettings>,
    viewer: Option<Entity<viewer3d::Viewer3dView>>,
    prompt: Option<Prompt>,
    /// While sizes are asked for with `Q`: what they were, for Esc.
    sizes_before: Option<custom_sizes::Sizes>,
    found: find::Found,
    navigator: net_tree::Navigator,
    ipc: IpcBridge,
    /// The hosts on the socket are told by this, also of a pane beside the main one.
    events: crate::nng::events::Teller,
    /// What the hosts know to be chosen on the board and on the sheet.
    chosen: HashMap<EditorMode, (String, Arc<Vec<u64>>)>,
    /// A drag of many items as `sync` last left it, and when.
    carried_on: Option<(Carrying, Instant)>,
    /// The open files that someone else has changed.
    outside: HashMap<PathBuf, watch::Outside>,
    transactions: HashMap<u64, Transaction>,
    /// Zones are being poured on another thread.
    filling: bool,
    /// The same as the hosts see it.
    fill_job: Option<Job>,
    /// What Edit Grids set, for schematics and for boards: it holds on every sheet that is shown here.
    kept_grids: KeptGrids,
    /// DRC or ERC is running on another thread.
    checking: bool,
    /// Last DRC/ERC markers stored on `self.group.main`, keyed by board handle or canonical schematic root.
    last_markers: HashMap<MarkerKey, Vec<Value>>,
    /// Document path that produced the currently displayed `self.ui.erc_drc` report.
    erc_drc_checked_doc: Option<PathBuf>,
    /// Per-row exclusion identity keyed by `ViolationEntry::id` for `self.ui.erc_drc.violations`.
    erc_drc_targets: HashMap<u64, ExclusionTarget>,
    /// Monotonic generation bumped on `self.group.main` whenever `last_markers` is inserted or removed.
    markers_gen: u64,
    /// Schematic ERC canvas/hit-test visibility flags (`eeschema.EditorControl.showERC*`).
    erc_vis: ErcVisibility,
    /// Schematic automatic annotation toggle (`eeschema.EditorControl.annotateAutomatically`, default `true`).
    auto_annotate: bool,
    /// Host review markers (`SetHostMarkers`) stored on `self.group.main`, keyed by canonical board/root path
    /// and then by independent named set (`BTreeMap` for deterministic `GetMarkers` ordering).
    host_markers: HashMap<HostMarkerKey, std::collections::BTreeMap<String, Vec<HostMarkerEntry>>>,
    /// A timer is waiting to clear marks and expired regions.
    expiring: bool,
    /// The canvas is behind the document.
    behind: bool,
    /// What the review banner was last filled from.
    reviewed: Option<Arc<canvas::Review>>,
    /// Another thread is reading it.
    reading: bool,
    /// The board changed since the 3D page last drew it.
    stale_3d: bool,
    studio_generation: u64,
    /// Board path whose 3D viewer has been opened on this pane, even if hidden before first load finishes.
    viewer_3d_opened: Option<PathBuf>,
    message: Option<String>,
    /// True when `message` is a clean confirmation (green, auto-dismisses) rather than a warning/error.
    message_ok: bool,
    /// Monotonic counter for cancelling stale message auto-dismiss timers.
    message_gen: u64,
    /// Host-configurable scroll/trackpad/pinch preferences matching Backplane's `mousecfg`.
    input_prefs: CanvasInputPrefs,
    loading: Option<PathBuf>,
    /// Counts what was asked to be read: one file can be asked for twice.
    load_seq: u64,
    panning: Option<Point<Pixels>>,
    right_press: Option<Point<Pixels>>,
    comment_menu: Option<Point<Pixels>>,
    /// True while a left mouse press started on this pane's canvas (guards `on_mouse_up_out`).
    canvas_down: bool,
    painted: bool,
    /// When the document now on its way to the screen was asked for, and its read time in ms.
    /// When a document still to be shown was asked for, its read time, and whether that was launch.
    opening: Option<(Instant, f64, bool)>,
    launching: bool,
    /// Where the canvas was last laid out, in the window.
    canvas_frame: Rc<Cell<Option<Rect>>>,
    pane_width: Rc<Cell<f32>>,
    compact_tree: bool,
    compact_inspector: bool,
    chrome: crate::nng::chrome::Chrome,
    chrome_mode: ChromeMode,
    /// The host keeps the pane on this page.
    page_lock: Option<EditorMode>,
    /// See `StudioState::zone_stale`.
    zone_stale: bool,
    /// The parts of the document on screen for the host's outline, and what they were read from.
    outlined: Option<(OutlineOf, Outlined)>,
    /// The side panels that the person opened.
    own_sides: side_panels::Sides,
    /// Multi-sheet schematic hierarchy navigation state.
    hierarchy: HierarchyNavState,
    /// Sheets that agents changed and nobody has open, and where the change bell stood then.
    apart: (Option<u64>, Vec<PathBuf>),
    /// Searchable Place Symbol / Place Power library browser modal.
    symbol_browser: SymbolBrowserState,
    /// Docked Design Blocks browser panel (schematic & board).
    design_blocks: DesignBlockPanelState,
    show_constraints: bool,
    auto_constraints: bool,
    constraint_pick: Option<geometric_constraints::ConstraintPickState>,
    last_constraint_value: HashMap<geometric_constraints::ConstraintKind, (f64, bool)>,
    constraint_cache: constraint_solver::ConstraintBoardCache,
    sub_grid_cache: sub_grids::SubGridCache,
    sub_grid_place: Option<sub_grids::SubGridPlaceState>,
    smart_guide_settings: smart_guides::SmartGuideSettings,
    smart_guides_state: smart_guides::SmartGuides,
    snapping_prefs: snap_inference::SnappingPreferences,
    active_snap_guides: Vec<snap_resolver::SnapGuide>,
    active_smart_guides: Vec<smart_guides::GuideLine>,
    active_smart_guide_refs: Vec<crate::canvas::XY>,
    footprints: chosen_footprint::Footprints,
    wizard: footprint_wizard::State,
    pictured: chosen_footprint::Pictured,
    /// Schematic Annotate dialog state.
    annotate_dialog: AnnotateDialogState,
    /// Interactive BOM editor modal state.
    fields: Option<symbol_fields::Table>,
    board_fp_links: HashMap<PathBuf, load_board_fp::BoardFootprintLink>,
    sheet_sym_links: HashMap<PathBuf, load_board_fp::SheetSymbolLink>,
    assign: Option<symbol_fields::assign::Assign>,
    variables: Option<text_variables::Variables>,
    sync_pins: Option<sync_pins::Sync>,
    printing: Option<print::Printing>,
    /// The window for a copy for an older KiCad.
    older: Option<Entity<OlderVersion>>,
    /// The window for the files of another program.
    importing: Option<Entity<ImportProject>>,
    print_choice: print::Choice,
    /// The pages of the last preview, which its viewer may still read.
    print_preview: Option<tempfile::TempDir>,
    statistics: Option<statistics::Counted>,
    resolution: Option<resolution::Report>,
    version_control: Option<version_control::Panel>,
    search: search_panel::Panel,
    /// The board whose tools have it, and how the router is set.
    kept_router: Option<(u64, kept_router::Kept)>,
    /// Whether the key of a tool also starts at the cursor, when it has been asked for.
    immediate_keys: Option<bool>,
    /// How many resolution reports were asked for.
    questions: u64,
    count_options: crate::engine::statistics::Options,
    /// The open schematic file and its sheets when the tree was last compared with them.
    seen_sheets: Option<(PathBuf, u64)>,
    /// Update PCB from Schematic (F8) & Import Netlist dialog state.
    update_pcb_dialog: UpdatePcbDialogState,
    /// Saved F8 Update PCB options so toggling options in Import Netlist never carries over to F8.
    update_pcb_f8_options: crate::engine::UpdateOptions,
    /// The sheets its list was made from.
    update_from: u64,
    back_annotation: Option<back_annotate::BackAnnotation>,
    /// SPICE simulation runner & waveform viewer modal state.
    spice_sim: SpiceSimState,
    /// Schematic root path whose SPICE simulator was hidden via `HideFrame(FK_SIMULATOR)`.
    spice_sim_hidden: Option<PathBuf>,
    spice_run_seq: u64,
    /// Sequence number of a run explicitly halted by Stop so its partial log still reaches the console.
    spice_stopped_seq: Option<u64>,
    spice_cancel: SpiceRunGuard,
    page_settings: Option<page_settings::Page>,
    /// The next click puts this origin.
    placing: Option<origins::Waits>,
    microwave_polygon: Option<(String, microwave::PolygonShapeFile)>,
    bulk: Option<bulk::Form>,
    board_setup: BoardSetup,
    /// `eeschema.EditorControl.markSimExclusions` (default `true`, `eeschema_settings.cpp:222`).
    mark_sim_exclusions: bool,
    /// `eeschema.EditorControl.showOperatingPointVoltages` (default `true`, `eeschema_settings.cpp:225`).
    show_op_voltages: bool,
    /// `eeschema.EditorControl.showOperatingPointCurrents` (default `true`, `eeschema_settings.cpp:228`).
    show_op_currents: bool,
    /// `(root_path, sheet_revision)` of the last completed Operating Point simulation run,
    /// so stale OP badges from another schematic, analysis, or pre-edit revision are never shown.
    op_result_meta: Option<(PathBuf, Option<u64>)>,
    fp_auto_zoom: bool,
    sync_pins_mode: bool,
}

enum Loaded {
    Sheet(Box<Read>),
    Library(LibDoc),
}
/// What was read, and how long reading took in ms.
type Reading = std::thread::JoinHandle<(Vec<Result<(EditorMode, Loaded), String>>, f64)>;

/// A document being read on its own thread. The program starts this before the window exists, so
/// the file is ready by the time the GPU is.
pub struct Preload {
    path: PathBuf,
    paths: Vec<PathBuf>,
    asked: Instant,
    thread: Reading,
}
impl Preload {
    /// A project means its schematic and its board.
    /// `frame` is where the canvas will be, once a window has shown one.
    pub fn start(path: PathBuf, frame: Option<Rect>) -> Self {
        let paths: Vec<PathBuf> = if path.extension().is_some_and(|e| e == "kicad_pro") {
            ["kicad_sch", "kicad_pcb"].map(|e| path.with_extension(e)).into_iter().filter(|p| p.is_file()).collect()
        } else {
            vec![path.clone()]
        };
        let work = paths.clone();
        let read = move |p: &PathBuf| {
            let mode = editor_for(p)?;
            let loaded = match mode {
                EditorMode::Symbol | EditorMode::Footprint => LibDoc::open(p).map(Loaded::Library),
                _ => Sheet::load(p, frame).map(|s| Loaded::Sheet(Box::new(s))),
            };
            loaded.map(|l| (mode, l)).map_err(|e| format!("{}: {e}", p.display()))
        };
        let thread = std::thread::spawn(move || {
            if work.is_empty() {
                return (vec![Err("The project has no schematic or board".to_string())], 0.);
            }
            let began = Instant::now();
            // The board and the schematic do not wait for each other.
            let read = std::thread::scope(|scope| {
                let all: Vec<_> = work.iter().map(|p| scope.spawn(move || read(p))).collect();
                all.into_iter()
                    .map(|t| t.join().unwrap_or_else(|_| Err("Reading the file failed unexpectedly".into())))
                    .collect()
            });
            (read, began.elapsed().as_secs_f64() * 1e3)
        });
        Self { path, paths, asked: Instant::now(), thread }
    }
}

const FRONT: &str = "F.Cu";
const BACK: &str = "B.Cu";

/// An edit's name on the wire.
fn op_name(edit: &Edit) -> &'static str {
    match edit {
        Edit::Move { .. } | Edit::MovePad { .. } => "move",
        Edit::Drag { .. } => "drag",
        Edit::DragFree { .. } => "drag_free",
        Edit::DragTurned { .. } => "drag_turned",
        Edit::DragTrack { .. } => "drag_track",
        Edit::SpreadTracks { .. } => "spread_tracks",
        Edit::Rotate { .. } => "rotate",
        Edit::Flip { .. } => "flip",
        Edit::Mirrored { .. } | Edit::MirroredAbout { .. } => "mirror",
        Edit::Delete { .. } => "delete",
        Edit::Duplicate { .. } => "duplicate",
        Edit::Paste { .. } => "paste",
        Edit::PlaceSymbol { .. } => "place_symbol",
        Edit::PlaceUnit { .. } => "place_unit",
        Edit::RenewFootprints { to: Some(_), .. } => "change_footprint",
        Edit::RenewFootprints { .. } => "update_footprints",
        Edit::PlaceFootprint { .. } => "place_footprint",
        Edit::Wire { .. } => "wire",
        Edit::Junction { .. } => "junction",
        Edit::NoConnect { .. } => "no_connect",
        Edit::Label { .. } => "label",
        Edit::BusEntry { .. } => "bus_entry",
        Edit::Unfold { .. } => "unfold_bus",
        Edit::ChangeText { .. } => "change_text",
        Edit::SwapPlaces { .. } => "swap",
        Edit::AlignToGrid { .. } => "align_to_grid",
        Edit::SwapPins { .. } => "swap_pins",
        Edit::PutOn { .. } => "pin_helper",
        Edit::SwapLabels { .. } => "swap_labels",
        Edit::Sheet { .. } => "sheet",
        Edit::SheetFromDesignBlock { .. } => "sheet_from_design_block",
        Edit::SheetPin { .. } => "sheet_pin",
        Edit::SheetPins { .. } => "sheet_pins",
        Edit::DropPins { .. } => "drop_sheet_pins",
        Edit::Route { .. } => "route",
        Edit::RoutePair { .. } => "route_pair",
        Edit::Tune { .. } => "tune",
        Edit::Retune { .. } => "retune",
        Edit::Zone { .. } => "zone",
        Edit::Graphic { .. } => "graphic",
        Edit::Text { .. } => "text",
        Edit::Plate { .. } => "text_box",
        Edit::SetProperty { .. } => "set_property",
        Edit::SetProperties { .. } => "set_properties",
        Edit::SwapLayers { .. } => "swap_layers",
        Edit::Arrange { .. } => "arrange",
        Edit::Redraw { .. } => "redraw",
        Edit::Unfill { .. } => "unfill",
        Edit::BreakTrack { .. } => "break_track",
        Edit::BreakWires { .. } => "break_wires",
        Edit::Autoplace { .. } => "autoplace_fields",
        Edit::CutCorners { .. } => "cut_corners",
        Edit::PutTogether { .. } => "put_together",
        Edit::Recut { .. } => "recut",
        Edit::OptimizeTracks { .. } => "optimize_tracks",
        Edit::Convert { .. } => "convert",
        Edit::Mend { .. } => "mend",
        Edit::Outset { .. } => "outset",
        Edit::Stack { .. } | Edit::StackFrom { .. } => "microvia_stack",
        Edit::Stitching { .. } => "via_stitching",
        Edit::LeaveOut { .. } => "exclude_stitching_via",
        Edit::GiveBack { .. } => "clear_stitching_exclusions",
        Edit::Rebuild { .. } => "regenerate",
        Edit::MergeZones { .. } => "merge_zones",
        Edit::CutZone { .. } => "cut_zone",
        Edit::CopyZone { .. } => "copy_zone",
        Edit::CleanUp { .. } => "clean_up",
        Edit::TidyDrawings { .. } => "clean_up_graphics",
        Edit::Teardrops { .. } => "edit_teardrops",
        Edit::Pad { .. } => "edit_pad",
        Edit::Dimension { .. } => "dimension",
        Edit::Annotate => "annotate",
        Edit::FillZones => "fill_zones",
        Edit::UpdateFromSchematic { .. } => "update_from_schematic",
    }
}

/// The project file beside `path`, unless the folder has several.
fn only_project(path: &Path) -> Option<PathBuf> {
    let files = path.parent()?.read_dir().ok()?.flatten().map(|f| f.path());
    let mut projects = files.filter(|p| p.extension().is_some_and(|e| e == "kicad_pro"));
    projects.next().filter(|_| projects.next().is_none())
}
fn check_kind(mode: EditorMode) -> Option<ui::ViolationKind> {
    match mode {
        EditorMode::Schematic => Some(ui::ViolationKind::Erc),
        EditorMode::Pcb => Some(ui::ViolationKind::Drc),
        _ => None,
    }
}
fn editor_for(path: &Path) -> Result<EditorMode, String> {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("kicad_pcb") => Ok(EditorMode::Pcb),
        Some("kicad_sch") => Ok(EditorMode::Schematic),
        Some("kicad_sym") => Ok(EditorMode::Symbol),
        Some("kicad_mod") => Ok(EditorMode::Footprint),
        _ => Err(format!("{} is not a KiCad file this editor opens", path.display())),
    }
}

/// Whether both paths lead to the same file.
fn is_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

impl KicadBloodPane {
    pub fn new(options: Options, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let early = options.path.clone().map(|p| Preload::start(p, None));
        Self::preloaded(options, early, window, cx)
    }
    /// The same for a host that draws the bars and panels itself (`ChromeMode::Host`). `Options` has no field for this,
    /// as programs write it out whole.
    pub fn with_chrome(options: Options, chrome: ChromeMode, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut pane = Self::new(options, window, cx);
        pane.chrome_mode = chrome;
        pane
    }
    /// The person is in the pane whose drawing has the keyboard. A window tells only of its own.
    fn watch_focus(focus: &FocusHandle, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_focus_in(focus, window, |this, _, cx| {
            let (group, me) = (this.group.clone(), this.me.entity_id());
            if group.active.replace(me) != me {
                App::notify(cx, group.main.entity_id());
            }
        })
        .detach();
    }
    /// With the first document already on its way, read while the window was being made.
    pub fn preloaded(
        options: Options,
        early: Option<Preload>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let project = cx.new(ProjectManager::new);
        cx.subscribe(&project, |this, _, open: &project::Open, cx| this.open(open.0.clone(), None, cx)).detach();
        cx.subscribe(&project, |this, _, _: &project::Typing, cx| this.enter(EditorMode::Project, cx)).detach();
        cx.subscribe(&project, |this, _, _: &project::ImportForeign, cx| this.open_import_project(cx)).detach();
        cx.subscribe(&project, |this, _, _: &project::ExportOlder, cx| {
            let opened = this.open_older(cx);
            this.say(opened);
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window);
        let (mut ipc, mut message) = (IpcBridge::in_process(), None);
        if options.socket.is_some() {
            match IpcBridge::start(options.socket.clone()) {
                Ok(bridge) => ipc = bridge,
                Err(e) => message = Some(format!("IPC is off: {e}")),
            }
        }
        let (wake, woken) = async_channel::bounded(1);
        ipc.set_waker(Arc::new(move || {
            let _ = wake.try_send(());
        }));
        cx.spawn_in(window, async move |this, cx| {
            while woken.recv().await.is_ok() {
                if this.update_in(cx, |this, window, cx| this.serve(window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self::watch_focus(&focus, window, cx);
        let me = cx.weak_entity();
        let mut ui = UiState::default();
        let kept_grids = KeptGrids::kept();
        kept_grids.apply_to_status_bar(&mut ui.status_bar);
        let mut pane = Self {
            group: super::split::Group::new(me.clone()),
            me,
            own: None,
            tabs: Default::default(),
            wanted: None,
            asked: None,
            told: vec![],
            seen_tree: 0,
            saving: None,
            hover: None,
            hover_at: None,
            probed: Default::default(),
            probe_from: None,
            probe_clear: None,
            names: Default::default(),
            focus,
            theme: Theme::default(),
            ui,
            sheets: HashMap::new(),
            parked_schematics: HashMap::new(),
            libraries: HashMap::new(),
            library_project: HashMap::new(),
            parked_libraries: vec![],
            project,
            refocus: false,
            keep_focus: false,
            prompt_title: String::new(),
            on_exit: None,
            standalone_exit: false,
            ime_marked_utf16: 0,
            watching_plan: false,
            plan_hand: None,
            plan_at: [0.; 2],
            corners: reshape::Last::default(),
            outset_kept: vec![],
            convert_kept: vec![],
            filter_picks: Default::default(),
            editing: super::editing::Editing::kept(),
            stack_kept: String::new(),
            last_made: None,
            pad_settings: None,
            viewer: None,
            prompt: None,
            sizes_before: None,
            found: Default::default(),
            navigator: Default::default(),
            events: crate::nng::events::Teller::new(ipc.events()),
            chosen: HashMap::new(),
            outside: HashMap::new(),
            carried_on: None,
            reworked: None,
            ipc,
            transactions: HashMap::new(),
            filling: false,
            fill_job: None,
            kept_grids,
            checking: false,
            last_markers: HashMap::new(),
            erc_drc_checked_doc: None,
            erc_drc_targets: HashMap::new(),
            markers_gen: 0,
            erc_vis: ErcVisibility::default(),
            auto_annotate: true,
            host_markers: HashMap::new(),
            expiring: false,
            behind: false,
            reviewed: None,
            reading: false,
            stale_3d: false,
            studio_generation: 0,
            viewer_3d_opened: None,
            message,
            message_ok: false,
            message_gen: 0,
            input_prefs: CanvasInputPrefs::default(),
            loading: None,
            load_seq: 0,
            panning: None,
            right_press: None,
            comment_menu: None,
            canvas_down: false,
            painted: false,
            opening: None,
            launching: false,
            canvas_frame: Default::default(),
            pane_width: Default::default(),
            compact_tree: false,
            compact_inspector: false,
            chrome: crate::nng::chrome::Chrome::default(),
            chrome_mode: ChromeMode::default(),
            page_lock: None,
            zone_stale: false,
            outlined: None,
            own_sides: Default::default(),
            hierarchy: HierarchyNavState::default(),
            apart: (None, vec![]),
            symbol_browser: SymbolBrowserState::default(),
            design_blocks: DesignBlockPanelState::default(),
            show_constraints: geometric_constraints::load_constraint_prefs().0,
            auto_constraints: geometric_constraints::load_constraint_prefs().1,
            constraint_pick: None,
            last_constraint_value: HashMap::new(),
            constraint_cache: constraint_solver::ConstraintBoardCache::default(),
            sub_grid_cache: sub_grids::SubGridCache::default(),
            sub_grid_place: None,
            smart_guide_settings: smart_guides::load_smart_guide_settings(),
            smart_guides_state: smart_guides::SmartGuides::default(),
            snapping_prefs: snap_inference::load_snapping_preferences(),
            active_snap_guides: Vec::new(),
            active_smart_guides: Vec::new(),
            active_smart_guide_refs: Vec::new(),
            footprints: Default::default(),
            wizard: Default::default(),
            pictured: Default::default(),
            annotate_dialog: AnnotateDialogState::default(),
            fields: None,
            board_fp_links: HashMap::new(),
            sheet_sym_links: HashMap::new(),
            assign: None,
            printing: None,
            older: None,
            importing: None,
            print_choice: Default::default(),
            print_preview: None,
            statistics: None,
            resolution: None,
            version_control: None,
            search: Default::default(),
            kept_router: None,
            immediate_keys: None,
            questions: 0,
            count_options: Default::default(),
            variables: None,
            sync_pins: None,
            seen_sheets: None,
            update_pcb_dialog: UpdatePcbDialogState::default(),
            update_pcb_f8_options: crate::engine::UpdateOptions { replace: true, ..Default::default() },
            update_from: 0,
            back_annotation: None,
            page_settings: None,
            placing: None,
            microwave_polygon: None,
            bulk: None,
            board_setup: BoardSetup::default(),
            mark_sim_exclusions: true,
            show_op_voltages: true,
            show_op_currents: true,
            op_result_meta: None,
            fp_auto_zoom: true,
            sync_pins_mode: true,
            spice_sim: SpiceSimState::default(),
            spice_sim_hidden: None,
            spice_run_seq: 0,
            spice_stopped_seq: None,
            spice_cancel: SpiceRunGuard::default(),
            options,
        };
        pane.ui.status_bar.timings.t_window_ms = Some(pane.elapsed());
        pane.ui.status_bar.timings.t_ipc_ready_ms = Some(pane.elapsed());
        *pane.group.keys.borrow_mut() = Some(pane.events.key_forwarder());
        pane.report("window", pane.elapsed());
        pane.watch_files(cx);
        // Tests say themselves when it is time.
        #[cfg(not(test))]
        pane.watch_unsaved(cx);
        if let Some((asked, path)) = early.as_ref().and_then(|e| Some((e.path.clone(), super::split::guest_file(&e.path)?))) {
            // Beside the page with all the files of the project.
            pane.ui.apply_local(&UiAction::SwitchMode(EditorMode::Project));
            pane.ui.toolbar.project_title = asked.file_name().unwrap_or_default().to_string_lossy().into_owned();
            pane.project.update(cx, |p, cx| p.load(asked, cx));
            pane.asked = Some((pane.id(), path, true, None));
        } else if let Some(early) = early {
            pane.launching = true;
            pane.receive(early, None, cx);
        }
        pane
    }

    /// Calls the editor directly, for a host in the same process.
    pub fn client(&self) -> IpcClient {
        self.ipc.in_process_client()
    }
    /// Installs an explicit exit handler for `kiapi.backplane.embed.Close(FK_UNKNOWN)`.
    /// Embedders that handle their own project close should use this (never leaks `TURNS`).
    pub fn set_exit_handler(&mut self, handler: impl Fn(&mut Window, &mut App) + 'static) {
        self.on_exit = Some(Rc::new(handler));
        self.standalone_exit = false;
    }
    /// Enables standalone process exit on `kiapi.backplane.embed.Close(FK_UNKNOWN)` (called only by `main.rs`).
    pub fn enable_standalone_exit(&mut self) {
        self.on_exit = Some(Rc::new(|_, cx| cx.quit()));
        self.standalone_exit = true;
    }
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }
    /// Documents with unsaved changes, in all panes.
    pub fn unsaved(&mut self, cx: &mut Context<Self>) -> Vec<PathBuf> {
        let mut all = self.unsaved_here(cx);
        for pane in self.other_panes() {
            all.extend(pane.update(cx, |p, cx| p.unsaved_here(cx)));
        }
        all.extend(self.group.all_guests().iter().filter(|g| g.unsaved(cx)).map(|g| g.path(cx)));
        let mut seen = HashSet::new();
        all.retain(|p| seen.insert(p.canonicalize().unwrap_or_else(|_| p.clone())));
        all
    }
    pub fn save_all(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.save_here(cx)?;
        for pane in self.other_panes() {
            pane.update(cx, |p, cx| p.save_here(cx))?;
        }
        self.group.all_guests().iter().try_for_each(|g| if g.unsaved(cx) { g.save(cx) } else { Ok(()) })
    }
    fn unsaved_sheets(&mut self) -> Vec<PathBuf> {
        let saved = self.settle_saves();
        self.say(saved);
        self
            .sheets
            .values_mut()
            .chain(self.parked_schematics.values_mut())
            .filter_map(|s| {
                // It may have been saved in another pane.
                s.doc.unsaved_now().then(|| s.doc.path().to_owned())
            })
            .collect()
    }
    fn unsaved_here(&mut self, cx: &App) -> Vec<PathBuf> {
        let libraries: Vec<_> = self.open_libraries().map(|l| l.read(cx)).filter(|l| l.dirty()).map(|l| l.doc.path.clone()).collect();
        self.unsaved_sheets().into_iter().chain(self.unsaved_apart()).chain(libraries).collect()
    }
    fn save_here(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.settle_saves()?;
        self.make_sheets()?;
        let files: Vec<PathBuf> = self.sheets.values_mut().chain(self.parked_schematics.values_mut()).filter_map(|s| s.doc.unsaved_now().then(|| s.doc.path().to_owned())).collect();
        Document::save_each(self.sheets.values_mut().chain(self.parked_schematics.values_mut()).map(|s| &mut s.doc))?;
        // The window may close right after.
        self.keep_saves(files, true);
        self.save_apart(&self.apart_everywhere())?;
        self.save_libraries(None, cx)
    }
    /// Every sheet of the schematic that is open, the one on screen first.
    fn open_schematics(&mut self) -> impl Iterator<Item = &mut Sheet> {
        self.sheets.get_mut(&EditorMode::Schematic).into_iter().chain(self.parked_schematics.values_mut())
    }
    /// Unsaved changes in what is on screen. A schematic is all of its sheets.
    fn dirty(&mut self, mode: EditorMode) -> bool {
        match mode {
            EditorMode::Schematic => self.open_schematics().any(|s| s.doc.dirty()),
            _ => self.sheets.get_mut(&mode).is_some_and(|s| s.doc.dirty()),
        }
    }
    fn unsaved_in(&mut self, mode: EditorMode) -> bool {
        let saved = self.settle_saves();
        self.say(saved);
        self.sheets.get_mut(&mode).is_some_and(|s| s.doc.alone() && s.doc.unsaved_now())
    }

    fn elapsed(&self) -> f64 {
        self.options.started.elapsed().as_secs_f64() * 1e3
    }
    fn report(&self, event: &str, ms: f64) {
        if self.options.timings {
            eprintln!("{}", json!({ "timing": event, "ms": ms }));
        }
    }
    fn mode(&self) -> EditorMode {
        self.ui.toolbar.mode
    }
    /// The sheet with the selection filter beside it, for picking.
    fn picked(&mut self) -> Result<(&mut Sheet, &ui::SelectionFilterState), String> {
        let mode = self.mode();
        let sheet = self.sheets.get_mut(&mode).ok_or_else(|| format!("No {} is open", mode.label()))?;
        Ok((sheet, &self.ui.selection_filter))
    }
    fn sheet(&mut self) -> Result<&mut Sheet, String> {
        let mode = self.mode();
        self.sheets.get_mut(&mode).ok_or_else(|| format!("No {} is open", mode.label()))
    }
    fn say(&mut self, result: Result<(), String>) {
        if let Err(e) = result {
            self.message = Some(e);
        }
    }

    // Documents

    /// Swap an already-open parked `.kicad_sch` into the active `EditorMode::Schematic` slot
    /// without dropping or refusing unsaved edits on the previously active sheet.
    fn activate_parked_schematic(&mut self, path: &Path, instance: Option<&str>) -> bool {
        if self
            .sheets
            .get(&EditorMode::Schematic)
            .is_some_and(|s| s.doc.path() == path)
        {
            // Written by someone else: it is read again when nothing is lost by it.
            if self.sheets.get_mut(&EditorMode::Schematic).is_some_and(|s| s.doc.written_elsewhere() && !s.doc.dirty()) {
                return false;
            }
            self.follow_schematic(path, instance);
            return true;
        }
        let key = self
            .parked_schematics
            .keys()
            .find(|k| k.as_path() == path || k.file_name() == path.file_name() && path.parent().is_none())
            .cloned();
        let Some(key) = key else {
            return false;
        };
        // Its file was written by someone else, and nothing here is lost by reading it again.
        if self.parked_schematics.get_mut(&key).is_some_and(|s| s.doc.written_elsewhere() && !s.doc.dirty()) {
            if let Some(mut old) = self.parked_schematics.remove(&key) {
                old.doc.withdraw();
            }
            return false;
        }
        if let Some(next) = self.parked_schematics.remove(&key) {
            if let Some(prev) = self.sheets.insert(EditorMode::Schematic, next) {
                let prev_path = prev.doc.path().to_path_buf();
                self.parked_schematics.insert(prev_path, prev);
            }
            self.follow_schematic(path, instance);
            return true;
        }
        false
    }
    /// The tree of the schematic `path`, which is on screen now, with what is unsaved. What works on
    /// the whole project takes its files from there.
    fn follow_schematic(&mut self, path: &Path, instance: Option<&str>) {
        match self.hierarchy.follow(path, instance) {
            Followed::Here => {}
            Followed::Back => {
                let read = self.reread_tree();
                self.say(read);
            }
            Followed::Nowhere => {
                // A sheet opened by itself still belongs to its schematic.
                let root = std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| crate::engine::root_sheet(path, &t));
                match root.and_then(|r| HierarchyTree::from_root(&r)) {
                    Ok(tree) if !tree.find_by_file(path).is_empty() => {
                        self.hierarchy.show_tree(tree);
                        self.hierarchy.sync_open_file(path);
                    }
                    _ => _ = self.hierarchy.load_root(path),
                }
            }
        }
    }

    /// Synchronously activate (or load and park the previous) `.kicad_sch` sheet for cross-probing.
    fn activate_schematic_sync(
        &mut self,
        path: &Path,
        instance_path: Option<&str>,
    ) -> Result<(), String> {
        if !self.activate_parked_schematic(path, instance_path) {
            let loaded = Sheet::load(path, self.canvas_frame.get())?;
            if let Some(prev) = self.sheets.insert(EditorMode::Schematic, Sheet::new(loaded)) {
                let prev_path = prev.doc.path().to_path_buf();
                if prev_path != path {
                    self.parked_schematics.insert(prev_path, prev);
                }
            }
            self.follow_schematic(path, instance_path);
        }
        if let Some(inst) = instance_path {
            let _ = self.hierarchy.enter_sheet(inst);
        }
        self.follow_tab();
        Ok(())
    }

    /// Opens off the UI thread. A project opens its schematic and its board.
    pub fn open(&mut self, path: PathBuf, reply: Option<IpcEnvelope>, cx: &mut Context<Self>) {
        if path.extension().is_some_and(|e| e == "kicad_sch") && self.activate_parked_schematic(&path, None) {
            self.message = None;
            self.enter(EditorMode::Schematic, cx);
            if let Some(reply) = reply {
                reply.reply_ok(json!({ "path": path }));
            }
            return cx.notify();
        }
        if let Some(shown) = super::split::guest_file(&path) {
            if shown != path {
                // A project: its files are listed beside the system.
                self.message = None;
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                self.project.update(cx, |p, cx| p.load(path, cx));
                self.enter(EditorMode::Project, cx);
                self.ui.toolbar.project_title = name;
            }
            self.asked = Some((self.id(), shown, true, None));
            return cx.notify();
        }
        if self.show_library(&path, cx) {
            self.message = None;
            if let Ok(mode) = editor_for(&path) {
                if let Some(lib) = self.libraries.get(&mode) {
                    self.library_project.remove(&lib.entity_id());
                }
                self.enter(mode, cx);
            }
            if let Some(reply) = reply {
                reply.reply_ok(json!({ "path": path }));
            }
            return cx.notify();
        }
        // The board that is open here already is only read again when someone else wrote it.
        let same = |s: &mut Sheet| is_file(s.doc.path(), &path) && (s.doc.dirty() || !s.doc.written_elsewhere());
        if editor_for(&path) == Ok(EditorMode::Pcb) && self.sheets.get_mut(&EditorMode::Pcb).is_some_and(same) {
            self.enter(EditorMode::Pcb, cx);
            if let Some(reply) = reply {
                reply.reply_ok(json!({ "path": path }));
            }
            return cx.notify();
        }
        self.receive(Preload::start(path, self.canvas_frame.get()), reply, cx);
    }
    /// Reload an already-open library tab after an external disk edit without discarding the
    /// project context captured when it was opened via Edit in Library.
    fn reload_library_tab(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.receive_with_library_project(Preload::start(path, self.canvas_frame.get()), None, true, cx);
    }
    fn receive(&mut self, early: Preload, reply: Option<IpcEnvelope>, cx: &mut Context<Self>) {
        self.receive_with_library_project(early, reply, false, cx);
    }
    fn receive_with_library_project(
        &mut self,
        early: Preload,
        reply: Option<IpcEnvelope>,
        keep_library_project: bool,
        cx: &mut Context<Self>,
    ) {
        let Preload { path, paths, asked, thread } = early;
        let modes: Vec<_> = paths.iter().filter_map(|p| editor_for(p).ok()).collect();
        // Sheets and libraries stay open beside each other, so only a board has to make room.
        let unsaved = modes
            .into_iter()
            .find(|&m| m != EditorMode::Schematic && self.unsaved_in(m));
        if let Some(mode) = unsaved {
            let e = format!("Save the open {} first", mode.label());
            self.message = Some(e.clone());
            if let Some(reply) = reply {
                reply.reply_err(e);
            }
            return cx.notify();
        }
        self.message = None;
        self.loading = Some(path.clone());
        self.load_seq += 1;
        let seq = self.load_seq;
        let title = format!("Loading {}", path.file_name().unwrap_or(path.as_os_str()).to_string_lossy());
        let job = self.events.job(None, &title, true);
        let task = cx.background_executor().spawn(async move {
            thread.join().unwrap_or_else(|_| (vec![Err("Reading the file failed unexpectedly".into())], 0.))
        });
        cx.spawn(async move |this, cx| {
            let (loaded, read_ms) = task.await;
            let _ = this.update(cx, |this, cx| {
                let withdraw_loaded = |items: Vec<Result<(EditorMode, Loaded), String>>, cx: &mut Context<Self>| {
                    for one in items {
                        if let Ok((_, Loaded::Sheet(mut sheet))) = one {
                            sheet.0.withdraw();
                            cx.background_executor().spawn(async move { drop(sheet.0) }).detach();
                        }
                    }
                };
                if this.loading.as_ref() != Some(&path) || this.load_seq != seq {
                    withdraw_loaded(loaded, cx);
                    drop(job);
                    // A later open took over.
                    if let Some(reply) = reply {
                        reply.reply_err("Another file was opened meanwhile");
                    }
                    return;
                }
                this.loading = None;
                if !job.keep() {
                    withdraw_loaded(loaded, cx);
                    drop(job);
                    let msg = "Loading was cancelled";
                    match reply {
                        Some(reply) => reply.reply_err(msg),
                        None => this.message = Some(msg.into()),
                    }
                    return cx.notify();
                }
                let mut errors = Vec::new();
                let mut last = None;
                for one in loaded {
                    match one {
                        Ok((mode, Loaded::Library(doc))) => {
                            if this.open_libraries().map(|l| l.read(cx)).any(|l| (l.dirty() || l.busy()) && is_file(&l.doc.path, &doc.path)) {
                                errors.push(format!("{} was changed here meanwhile, so it was not read again", doc.path.display()));
                                continue;
                            }
                            // Open already: it keeps its part, unit and view.
                            let open = this.open_libraries().find(|l| is_file(&l.read(cx).doc.path, &doc.path)).cloned();
                            if let Some(open) = open {
                                open.update(cx, |l, cx| l.take(doc, cx));
                                if !keep_library_project {
                                    this.library_project.remove(&open.entity_id());
                                }
                                this.put_library(mode, open);
                                last = Some(mode);
                                continue;
                            }
                            let editor = cx.new(|cx| LibraryEditor::new(doc, cx));
                            let (theme, chrome, forwarder, fp_auto_zoom, sync_pins_mode, length_unit) = (
                                this.theme,
                                this.chrome,
                                this.events.key_forwarder(),
                                this.fp_auto_zoom,
                                this.sync_pins_mode,
                                this.ui.status_bar.unit(),
                            );
                            editor.update(cx, |l, cx| {
                                l.set_theme(theme, cx);
                                l.set_chrome(chrome, cx);
                                l.set_key_forwarder(forwarder);
                                l.set_fp_auto_zoom(fp_auto_zoom);
                                l.set_synced_pins_mode(sync_pins_mode);
                                l.set_length_unit(length_unit, cx);
                            });
                            cx.subscribe(&editor, |this, emitter, event: &LibraryEvent, cx| {
                                match event {
                                    LibraryEvent::Created(path) => this.open(path.clone(), None, cx),
                                    LibraryEvent::Saved(path) => this.library_saved(path.clone(), cx),
                                    LibraryEvent::Renamed { from, to } => {
                                        this.library_renamed(from.clone(), to.clone(), cx);
                                    }
                                    LibraryEvent::Deleted(path) => {
                                        this.library_deleted(emitter, path.clone(), cx);
                                    }
                                    LibraryEvent::Datasheet => this.show_datasheet(cx),
                                    LibraryEvent::Changed => {}
                                }
                                this.title(cx);
                                cx.notify();
                            })
                            .detach();
                            this.library_project.remove(&editor.entity_id());
                            this.add_library(mode, editor, cx);
                            last = Some(mode);
                        }
                        Ok((mode, Loaded::Sheet(loaded))) => {
                            let new_path = loaded.0.path().to_path_buf();
                            // Another pane went over to a newer file while this one was being drawn.
                            let loaded = if loaded.0.superseded() {
                                match Document::join(&new_path).and_then(|doc| Sheet::read(doc, None)) {
                                    Ok(read) => Box::new(read),
                                    Err(e) => {
                                        errors.push(e);
                                        continue;
                                    }
                                }
                            } else {
                                loaded
                            };
                            if mode == EditorMode::Schematic {
                                let has_open_sheet_in_tree = |pane: &Self| {
                                    let open_tabs = pane.tabs.schematic_tabs();
                                    let open: Vec<(&Path, Option<&str>)> = if !open_tabs.is_empty() {
                                        open_tabs
                                    } else {
                                        pane.sheets
                                            .get(&EditorMode::Schematic)
                                            .into_iter()
                                            .map(|s| {
                                                let inst = (!pane.hierarchy.active_path.is_empty())
                                                    .then_some(pane.hierarchy.active_path.as_str());
                                                (s.doc.path(), inst)
                                            })
                                            .chain(pane.parked_schematics.values().map(|s| (s.doc.path(), None)))
                                            .collect()
                                    };
                                    if open.iter().any(|(p, inst)| {
                                        is_file(p, &new_path) && matches!(*inst, None | Some("/"))
                                    }) {
                                        return true;
                                    }
                                    pane.hierarchy.trees().any(|t| {
                                        (is_file(&t.root_file, &new_path) || !t.find_by_file(&new_path).is_empty())
                                            && open.iter().any(|(p, inst)| schematic_tab_in_tree(t, p, *inst))
                                    })
                                };
                                let reopened_fresh = !has_open_sheet_in_tree(this)
                                    && !this.other_panes().iter().any(|p| has_open_sheet_in_tree(p.read(cx)));
                                if reopened_fresh {
                                    this.forget_markers_for(EditorMode::Schematic, &new_path, None, cx);
                                    this.forget_host_markers_for(EditorMode::Schematic, &new_path, cx);
                                }
                                // Park any other open schematic sheet instead of refusing dirty edits.
                                if let Some(old) = this.sheets.remove(&EditorMode::Schematic) {
                                    let old_path = old.doc.path().to_path_buf();
                                    if old_path != new_path {
                                        this.parked_schematics.insert(old_path, old);
                                    } else {
                                        let mut old = old;
                                        old.doc.withdraw();
                                        cx.background_executor().spawn(async move { drop(old.doc) }).detach();
                                    }
                                }
                                this.parked_schematics.remove(&new_path);
                                this.sheets.insert(mode, Sheet::new(*loaded));
                            } else {
                                // An agent may have worked on it while the new one was being read.
                                if this.unsaved_in(mode) {
                                    errors.push(format!("Save the open {} first: it was changed meanwhile", mode.label()));
                                    continue;
                                }
                                if mode == EditorMode::Pcb {
                                    let has_open_pcb = |pane: &Self| {
                                        pane.sheets
                                            .get(&EditorMode::Pcb)
                                            .is_some_and(|s| is_file(s.doc.path(), &new_path))
                                    };
                                    let reopened_fresh = !has_open_pcb(this)
                                        && !this.other_panes().iter().any(|p| has_open_pcb(p.read(cx)));
                                    if reopened_fresh {
                                        this.forget_host_markers_for(EditorMode::Pcb, &new_path, cx);
                                    }
                                }
                                if let Some(old) = this.sheets.get_mut(&mode) {
                                    old.doc.withdraw();
                                }
                                if let Some(old) = this.sheets.insert(mode, Sheet::new(*loaded)) {
                                    // Freeing a large document is slow enough to miss a frame.
                                    cx.background_executor().spawn(async move { drop(old.doc) }).detach();
                                }
                            }
                            if mode == EditorMode::Pcb {
                                this.viewer = None;
                                this.viewer_3d_opened = None;
                            }
                            if mode == EditorMode::Schematic {
                                if let Some(sch_sheet) = this.sheets.get(&EditorMode::Schematic) {
                                    let sch_path = sch_sheet.doc.path().to_path_buf();
                                    this.follow_schematic(&sch_path, None);
                                }
                            }
                            // Findings about the document this one replaced.
                            if let Some(kind) = check_kind(mode) {
                                this.ui.forget_check(kind);
                            }
                            last = Some(mode);
                        }
                        Err(e) => errors.push(e),
                    }
                }
                // A project brings its schematic and its board: a pane that is kept on one shows that.
                let whole = path.extension().is_some_and(|e| e == "kicad_pro");
                let kept = this.page_lock.filter(|m| whole && this.sheets.contains_key(m));
                if let Some(mode) = last.map(|m| kept.unwrap_or(m)) {
                    let project = path.with_extension("kicad_pro");
                    if project.is_file() && this.project.read(cx).project().is_none_or(|p| p.file != project) {
                        this.project.update(cx, |p, cx| p.load(project, cx));
                    }
                    this.enter(mode, cx);
                    this.as_wanted(cx);
                    if this.sheets.contains_key(&mode) {
                        this.opening = Some((asked, read_ms, std::mem::take(&mut this.launching)));
                    }
                }
                if last.is_none() && this.sheets.is_empty() && this.libraries.is_empty() {
                    this.ui.toolbar.project_title =
                        path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                }
                if !errors.is_empty() {
                    this.message = Some(errors.join("; "));
                }
                // What was repaired and has to be looked at, beside what went wrong.
                let told: Vec<String> = this.sheets.values_mut().filter_map(|s| s.doc.take_notice()).collect();
                if !told.is_empty() {
                    this.message = Some((!errors.is_empty()).then(|| errors.join("; ")).into_iter().chain(told).collect::<Vec<_>>().join(". "));
                }
                if last == Some(EditorMode::Pcb) {
                    this.announce_plan();
                }
                if let Some(reply) = reply {
                    if errors.is_empty() {
                        reply.reply_ok(json!({ "path": path }));
                    } else {
                        reply.reply_err(errors.join("; "));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        // Most files are up before a notice could be read, and drawing one delays them.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
            let _ = this.update(cx, |this, cx| {
                if this.loading.is_some() {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn enter(&mut self, mode: EditorMode, cx: &mut Context<Self>) {
        let (mode, elsewhere) = page_for(self.page_lock, mode);
        if let Some(wanted) = elsewhere {
            // A pane that the host gives back only brings its file.
            if self.group.docking.borrow().is_empty() {
                cx.emit(PageWanted(wanted));
            }
            if mode == self.mode() {
                return;
            }
        }
        self.prompt = None;
        let back = self.put_sizes_back();
        self.say(back);
        self.drop_reread(cx);
        self.refocus = true;
        self.studio_generation += 1;
        if mode != EditorMode::Viewer3D {
            if let Some(viewer) = &self.viewer {
                viewer.update(cx, |v, _| v.hide());
            }
        }
        self.ui.apply_local(&UiAction::SwitchMode(mode));
        self.follow_tab();
        if let Some(kind) = check_kind(mode) {
            self.ui.show_check(kind);
        }
        self.open_partner(mode, cx);
        self.title(cx);
        if let Some(sheet) = self.sheets.get_mut(&mode) {
            self.ui.layers.layers = sheet.layer_entries();
            self.ui.layers.active_layer = sheet.tools.layer.clone();
            self.ui.layers.objects = ui::layers_panel::objects(mode == EditorMode::Pcb, sheet.scene.veiled);
            self.ui.layers.nets.clear();
            self.list_nets();
            self.count_unrouted();
        }
        if mode == EditorMode::Viewer3D {
            self.viewer_3d_opened = self.sheets.get(&EditorMode::Pcb).map(|s| s.doc.path().to_path_buf());
            self.open_3d(cx);
        }
        self.sync();
    }

    /// Opens the project's schematic or board when its page is shown and nothing is open there.
    fn open_partner(&mut self, mode: EditorMode, cx: &mut Context<Self>) {
        let (other, extension) = match mode {
            EditorMode::Schematic => (EditorMode::Pcb, "kicad_sch"),
            EditorMode::Pcb => (EditorMode::Schematic, "kicad_pcb"),
            _ => return,
        };
        if self.sheets.contains_key(&mode) || self.loading.is_some() {
            return;
        }
        let open = self.sheets.get(&other).map(|s| s.doc.path().to_owned());
        // A sub-sheet has no board of its own name. Its project does.
        let project = match &open {
            Some(open) => only_project(open),
            // All tabs are closed. The project that is still listed is meant.
            None => self.project.read(cx).project().map(|p| p.file.clone()),
        };
        let found = [open, project].into_iter().flatten().map(|p| p.with_extension(extension)).find(|p| p.is_file());
        if let Some(path) = found {
            self.open(path, None, cx);
        }
    }

    /// Counting nets walks the whole board, so it waits until the Nets tab is on screen.
    fn list_nets(&mut self) {
        if self.ui.layers.tab != ui::AppearanceTab::Nets || !self.ui.layers.nets.is_empty() {
            return;
        }
        match self.sheet().and_then(|s| s.doc.nets()) {
            Ok(nets) => {
                self.ui.layers.nets =
                    nets.into_iter().map(|(name, pad_count)| ui::NetEntry { name, pad_count, color: None, unrouted: 0, hidden: None }).collect();
                self.count_unrouted();
            }
            Err(e) => self.message = Some(e),
        }
    }

    fn count_unrouted(&mut self) {
        let mode = self.mode();
        let Some(sheet) = self.sheets.get(&mode) else { return };
        let open: HashMap<&str, usize> = sheet.unrouted.iter().map(|u| (u.net.as_str(), u.lines.len())).collect();
        self.ui.status_bar.unrouted = (mode == EditorMode::Pcb).then(|| open.values().sum());
        for net in &mut self.ui.layers.nets {
            net.unrouted = open.get(net.name.as_str()).copied().unwrap_or_default();
        }
        self.mark_hidden_nets();
        self.inspect_nets();
    }

    /// The net inspector's figures, while it is open.
    fn inspect_nets(&mut self) {
        if !self.ui.nets.is_open || self.mode() != EditorMode::Pcb {
            return;
        }
        let rows = self.sheets.get_mut(&EditorMode::Pcb).map_or(Ok(vec![]), |s| s.doc.net_rows());
        match rows {
            Ok(rows) => self.ui.nets.set_rows(rows),
            Err(e) => self.message = Some(e),
        }
    }

    /// The name and unsaved mark of what is on screen.
    fn title(&mut self, cx: &App) {
        let mode = self.mode();
        let project = self.project.read(cx).project().map(|p| p.file.clone());
        let (path, dirty) = match (self.sheets.get_mut(&mode), self.libraries.get(&mode)) {
            (Some(sheet), _) => (Some(sheet.doc.path().to_owned()), false),
            (_, Some(library)) => (Some(library.read(cx).doc.path.clone()), library.read(cx).dirty()),
            _ => (project, false),
        };
        if let Some(name) = path.as_deref().and_then(Path::file_name) {
            self.ui.toolbar.project_title = name.to_string_lossy().into_owned();
        }
        // What Save would write: not another schematic in a tab here.
        let shown = &self.hierarchy;
        let others = mode == EditorMode::Schematic
            && (tabs::has_apart(shown, &self.apart.1) || self.parked_schematics.iter_mut().any(|(f, s)| s.doc.dirty() && tabs::on_screen(shown, f)));
        self.ui.toolbar.dirty = dirty || others || self.sheets.get_mut(&mode).is_some_and(|s| s.doc.dirty());
    }

    /// The board as it stands, unsaved edits included.
    fn board_3d(&mut self) -> Result<impl FnOnce() -> Result<viewer3d::Board3dSummary, String> + Send + use<>, String> {
        let sheet = self.sheets.get_mut(&EditorMode::Pcb).ok_or("No board is open")?;
        let highlight = sheet.whole_selection().first().copied()
            .and_then(|id| sheet.doc.properties(id).ok())
            .and_then(|props| props.into_iter().find(|p| p.0 == "Reference").map(|p| p.1));
        let (text, path) = (sheet.doc.text()?, sheet.doc.path().to_owned());
        Ok(move || {
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let mut board = viewer3d::Board3dSummary::from_text_named(&name, &text, Some(path))?;
            board.highlight = highlight;
            Ok(board)
        })
    }
    fn open_3d(&mut self, cx: &mut Context<Self>) {
        self.stale_3d = false;
        let generation = self.studio_generation;
        let read = match self.board_3d() {
            Ok(read) => read,
            Err(e) => return self.message = Some(format!("3D: {e}")),
        };
        let task = cx.background_executor().spawn(async move { read() });
        cx.spawn(async move |this, cx| {
            let board = task.await;
            let _ = this.update(cx, |this, cx| {
                if generation != this.studio_generation { return; }
                match board {
                    Ok(board) => match &this.viewer {
                        Some(viewer) => {
                            viewer.update(cx, |v, cx| v.sync_board_live(board, cx));
                        }
                        None => {
                            let forwarder = this.events.key_forwarder();
                            let parent_focus = this.focus.clone();
                            this.viewer = Some(cx.new(|_| {
                                let mut view = viewer3d::Viewer3dView::new(board);
                                view.set_key_forwarder(forwarder);
                                view.set_parent_focus(parent_focus);
                                view
                            }));
                        }
                    },
                    Err(e) => this.message = Some(format!("3D: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// After a change, while the 3D page is showing. A burst of edits makes one update.
    fn update_3d(&mut self, cx: &mut Context<Self>) {
        if self.mode() != EditorMode::Viewer3D || !std::mem::take(&mut self.stale_3d) {
            return;
        }
        self.studio_generation += 1;
        let generation = self.studio_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
            let _ = this.update(cx, |this, cx| {
                if generation == this.studio_generation { this.open_3d(cx); }
            });
        })
        .detach();
    }

    /// Open-to-screen time, once every item of a newly opened document has been presented.
    fn time_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = self.mode();
        let (Some((asked, read_ms, launch)), Some(sheet)) = (self.opening, self.sheets.get(&mode)) else { return };
        let Some(shown) = sheet.view.frame_stats().first_complete else {
            // The canvas streams a dense board over several frames.
            return window.request_animation_frame();
        };
        self.opening = None;
        // At launch the wait began with the program; in a running editor, with the request.
        let (event, from) = if launch { ("launch_to_document", self.options.started) } else { ("document_shown", asked) };
        let ms = shown.duration_since(from).as_secs_f64() * 1e3;
        self.ui.status_bar.timings.t_board_loaded_ms = Some(ms);
        self.report("document_read", read_ms);
        self.report(event, ms);
        cx.notify();
    }

    // Edits

    /// Expand any group IDs in `ids` to their visible leaf members so selection
    /// survives `Sheet::refresh()` (which retains only visible scene items) and
    /// matches Blood's group-selection representation across every edit.
    fn expand_group_selection(doc: &mut Document, ids: &[u64]) -> Vec<u64> {
        let mut out = Vec::with_capacity(ids.len());
        for &id in ids {
            if doc.is_group(id).unwrap_or(false) {
                match doc.group_leaves(&[id]) {
                    Ok(leaves) if !leaves.is_empty() => out.extend(leaves),
                    _ => out.push(id),
                }
            } else {
                out.push(id);
            }
        }
        out
    }

    /// The person's edits. An agent's region under one is taken over.
    fn apply_edits(&mut self, edits: &[Edit]) -> Result<Vec<u64>, String> {
        if edits.is_empty() {
            return Ok(vec![]);
        }
        let edits = &*self.numbered(edits)?;
        let mode = self.mode();
        let sheet = self.sheets.get_mut(&mode).ok_or_else(|| format!("No {} is open", mode.label()))?;
        let (mut changed, mut failed, mut displaced) = (vec![], None, None);
        for edit in edits {
            let (ids, area) = sheet.reach(edit);
            match sheet.doc.apply(edit) {
                Ok(made) => {
                    if matches!(edit, Edit::Dimension { .. } | Edit::Duplicate { .. } | Edit::Paste { .. } | Edit::Arrange { .. } | Edit::BreakTrack { .. } | Edit::BreakWires { .. } | Edit::ChangeText { .. } | Edit::PutTogether { .. } | Edit::Convert { .. } | Edit::Outset { .. } | Edit::Stack { .. } | Edit::Stitching { .. } | Edit::MergeZones { .. } | Edit::CutZone { .. } | Edit::CopyZone { .. }) {
                        sheet.tools.selection = Self::expand_group_selection(&mut sheet.doc, &made).into_iter().collect();
                    }
                    if let Edit::PutOn { what, .. } = edit {
                        // As in KiCad crosses are left alone, the rest is there to be moved on.
                        let chosen = if *what == PutOn::NoConnects { vec![] } else { Self::expand_group_selection(&mut sheet.doc, &made) };
                        sheet.tools.choose(&chosen);
                    }
                    if matches!(edit, Edit::CutCorners { .. }) {
                        // What could not be cut stays selected too.
                        sheet.tools.selection.extend(Self::expand_group_selection(&mut sheet.doc, &made));
                    }
                    if mode == EditorMode::Schematic {
                        if let Some(last) = Self::to_repeat(sheet, edit, &made) {
                            self.last_made = Some(last);
                        }
                    }
                    Self::drew(sheet, edit, &made, &mut self.hierarchy.new_files);
                    let taken = sheet.shared.person_edited(&ids, area);
                    sheet.shared.record(HUMAN_ACTOR_ID, op_name(edit), made.clone());
                    changed.extend(made);
                    displaced = displaced.or(taken.first().map(|t| t.displaced_actor_id.clone()));
                }
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        if let Some(actor) = displaced {
            self.ui.status_bar.takeover_banner = Some(format!("Took over {actor}'s region"));
        }
        // Even after a failure, show what the document now holds.
        let refreshed = self.refresh(mode);
        failed.map_or(refreshed.map(|_| changed), Err)
    }
    /// An agent's edit, on the document it named, whatever the person has on screen.
    fn apply_agent(
        &mut self,
        mode: EditorMode,
        actor: &str,
        tx: Option<u64>,
        edit: &Edit,
    ) -> Result<Vec<u64>, String> {
        let on = self.sheets.get(&mode).ok_or("That document is not open")?.doc.handle();
        let open = self.open_transaction(actor, mode, on);
        if open != tx {
            return Err(match open {
                Some(id) => format!("Transaction {id} is open; pass its tx_id"),
                None => "No such transaction".into(),
            });
        }
        let sheet = self.sheets.get_mut(&mode).ok_or("That document is not open")?;
        let _turn = sheet.doc.turn()?;
        let (ids, area) = sheet.reach(edit);
        sheet.shared.allows(actor, &ids, area)?;
        if mode == EditorMode::Schematic && let Some(id) = tx {
            if matches!(edit, Edit::Annotate | Edit::UpdateFromSchematic { .. }) {
                return Err("Run project-wide operations outside the sheet transaction".into());
            }
            let transaction = self.transactions.get_mut(&id).ok_or("No such transaction")?;
            transaction.pending.push(PendingEdit {
                path: sheet.doc.path().to_owned(),
                instance: self.hierarchy.active_instance(),
                revision: sheet.doc.revision(),
                edit: edit.clone(),
            });
            transaction.edits += 1;
            return Ok(ids);
        }
        let before = sheet.doc.revision();
        let made = sheet.doc.apply_actor(actor, edit)?;
        // What changed nothing has no step to take back.
        let step = sheet.doc.revision() != before;
        sheet.shared.record(actor, op_name(edit), made.clone());
        if step && let Some(tx) = tx.and_then(|id| self.transactions.get_mut(&id)) {
            tx.edits += 1;
        }
        self.refresh(mode)?;
        let sheet = self.sheets.get_mut(&mode).ok_or("That document is not open")?;
        let after = sheet.bounds_of(&made);
        sheet.shared.mark(actor, after.or(area));
        Ok(made)
    }
    fn refresh(&mut self, mode: EditorMode) -> Result<(), String> {
        self.stale_3d |= mode == EditorMode::Pcb;
        let sheet = self.sheets.get_mut(&mode).ok_or("That document is not open")?;
        sheet.refresh()?;
        // The board may have more or fewer of them now.
        if mode == self.ui.toolbar.mode && !self.ui.layers.layers.iter().map(|l| &l.name).eq(sheet.layers.iter().map(|l| &l.name)) {
            self.ui.layers.layers = sheet.layer_entries();
            if mode == EditorMode::Pcb && !sheet.layers.iter().any(|l| l.name == sheet.tools.layer) {
                sheet.tools.layer = "F.Cu".into();
            }
            self.ui.layers.active_layer = sheet.tools.layer.clone();
        }
        Ok(())
    }
    fn commit(&mut self, mut edits: Vec<Edit>) {
        let _span = crate::profiler::scope("edit", "commit");
        // The outline is drawn. What it is filled with is asked for before there is anything of it on the board.
        if let [Edit::Stitching { area, was: None, .. }] = &edits[..] {
            let asked = self.open_drafted(area.clone());
            return self.say(asked);
        }
        let zone_note = match self.deduplicate_person_zone_names(&mut edits) {
            Ok(note) => note,
            Err(e) => {
                self.say(Err(e));
                return;
            }
        };
        let may_auto_constrain = self.mode() == EditorMode::Pcb
            && self.auto_constraints
            && edits.iter().any(|e| matches!(e, Edit::Graphic { .. }));
        let may_solve_constraints = self.mode() == EditorMode::Pcb
            && !may_auto_constrain
            && edits.iter().any(|e| {
                matches!(
                    e,
                    Edit::Move { .. }
                        | Edit::Drag { .. }
                        | Edit::DragFree { .. }
                        | Edit::Rotate { .. }
                        | Edit::Flip { .. }
                        | Edit::Mirrored { .. }
                        | Edit::MirroredAbout { .. }
                        | Edit::Redraw { .. }
                        | Edit::SetProperty { .. }
                )
            });
        let run_commit = |pane: &mut Self| {
            let result = pane.apply(&edits);
            let done = result.is_ok();
            let made = result.as_deref().map(<[u64]>::to_vec).unwrap_or_default();
            pane.say(result.map(|_| ()));
            if let Err(e) = pane.go_on(&edits, &made) {
                pane.message = Some(e);
            }
            // Its copper is as before until it is filled again.
            if let (true, [Edit::Redraw { id, .. }]) = (done, &edits[..]) {
                if pane.sheet().is_ok_and(|s| s.doc.kind(*id).is_ok_and(|k| k.0 == "zone")) {
                    pane.message = Some("Zone changed. B fills it again".into());
                }
            }
            if done {
                let pure_geom = edits.iter().all(|e| {
                    matches!(
                        e,
                        Edit::Move { .. }
                            | Edit::MovePad { .. }
                            | Edit::Drag { .. }
                            | Edit::DragFree { .. }
                            | Edit::DragTrack { .. }
                            | Edit::Rotate { .. }
                            | Edit::Flip { .. }
                            | Edit::Mirrored { .. }
                            | Edit::MirroredAbout { .. }
                            | Edit::Delete { .. }
                    )
                });
                if pure_geom && let Ok(sheet) = pane.sheet() {
                    let p = sheet.doc.path().to_owned();
                    let r = sheet.doc.revision();
                    pane.sub_grid_cache.keep_empty(&p, r);
                    pane.constraint_cache.keep_empty(&p, r);
                }
                if may_auto_constrain && !made.is_empty() {
                    pane.apply_auto_constraints_for_ids(&made);
                } else if may_solve_constraints {
                    pane.resolve_constraints_after_edits(&edits);
                }
            }
            done
        };
        let done = if may_auto_constrain || may_solve_constraints {
            crate::engine::steps::together(|| run_commit(self))
        } else {
            run_commit(self)
        };
        if done {
            let matched_block = self
                .design_blocks
                .placing_block
                .as_ref()
                .and_then(|(entry, held_text)| {
                    edits
                        .iter()
                        .any(|e| matches!(e, Edit::Paste { text, .. } if text == held_text))
                        .then(|| entry.clone())
                });
            if let Some(entry) = matched_block {
                self.design_blocks.placing_block = None;
                if self.design_blocks.repeated_placement {
                    self.design_blocks.rearm_repeat = Some(entry);
                }
            } else if !self.sheet().is_ok_and(|s| s.tools.holding()) {
                self.design_blocks.placing_block = None;
            }
            if let Some(said) = self.net_kept(&edits) {
                self.message = Some(said);
            }
            if let Some(note) = zone_note {
                self.message = Some(match self.message.take() {
                    Some(prev) if !prev.is_empty() => format!("{prev} {note}"),
                    _ => note,
                });
            }
            self.after_zone(&edits);
        }
    }
    fn change_corner(&mut self, add: bool) -> Result<(), String> {
        let (sheet, filter) = self.picked()?;
        let (tools, pick) = sheet.picking(filter);
        if tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        let edits = if add { tools.add_corner() } else { tools.remove_corner(pick.tolerance) }?;
        self.commit(edits);
        Ok(())
    }
    fn run_group_op(&mut self, which: u8) -> Result<(), String> {
        let mode = self.mode();
        if !matches!(mode, EditorMode::Pcb | EditorMode::Schematic) {
            return Err("Group commands are available on boards and schematics".into());
        }
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first".into());
        }
        let ids = sheet.tools.ordered();
        let entered = sheet.entered_group;
        let op = match which {
            0 => crate::engine::GroupOp::Group(ids.clone(), entered),
            1 => crate::engine::GroupOp::Ungroup(ids.clone(), entered),
            2 => crate::engine::GroupOp::Add(ids.clone(), entered),
            _ => crate::engine::GroupOp::Remove(ids.clone(), entered),
        };
        sheet.doc.group_op(op)?;
        if which == 3 {
            sheet.tools.selection.clear();
        }
        sheet.refresh()?;
        self.sync();
        self.message = Some(match which {
            0 => "Grouped selected items".into(),
            1 => "Ungrouped selection".into(),
            2 => "Added items to group".into(),
            _ => "Removed items from group".into(),
        });
        Ok(())
    }

    fn enter_group(&mut self) -> Result<(), String> {
        let sheet = self.sheet()?;
        let ids = sheet.tools.ordered();
        let Some(gid) = sheet.doc.enter_group_target(&ids, sheet.entered_group)? else {
            return Err("Enter Group: select a single group".into());
        };
        sheet.entered_group = Some(gid);
        sheet.tools.selection.clear();
        self.sync();
        self.message = Some("Entered group".into());
        Ok(())
    }

    /// Start KiCad's interactive `common.Groups.selectNewGroupMember` picker
    /// (`pcb_group_tool.cpp:68-130`, `sch_group_tool.cpp:76-125`).
    fn begin_pick_group_member(&mut self) -> Result<(), String> {
        let mode = self.mode();
        if !matches!(mode, EditorMode::Pcb | EditorMode::Schematic) {
            return Err("Pick New Group Member is available on boards and schematics".into());
        }
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first".into());
        }
        let ids = sheet.tools.ordered();
        let group_id = sheet
            .doc
            .enter_group_target(&ids, sheet.entered_group)?
            .or(sheet.entered_group)
            .ok_or_else(|| "Pick New Group Member: select or enter a group first".to_string())?;
        let revision = sheet.doc.revision();
        sheet.tools.set_mode(Mode::Select);
        self.begin_wait(origins::Waits::GroupMember(origins::GroupMemberPick {
            mode,
            group_id,
            revision,
        }));
        self.message = Some("Click on new group member (Esc cancels)".into());
        Ok(())
    }

    /// Hover or click handler for `Waits::GroupMember`.
    pub(super) fn aim_pick_group_member(
        &mut self,
        pick_state: origins::GroupMemberPick,
        raw: XY,
        click: bool,
    ) -> Result<(), String> {
        let (sheet, filter) = self.picked()?;
        if sheet.doc.revision() != pick_state.revision || sheet.doc.behind()? {
            self.drop_origin();
            return Ok(());
        }
        // When targeting the currently entered group, use its strict direct parent group (or
        // `None` for a top-level group) as scope.
        let targeting_entered = sheet.entered_group == Some(pick_state.group_id);
        let pick_scope = if targeting_entered {
            sheet.doc.direct_parent_group(pick_state.group_id)?
        } else {
            sheet.entered_group
        };
        let hits = {
            let (_, mut pick) = sheet.picking(filter);
            if targeting_entered {
                pick.entered_members = None;
            }
            pick.hits_allowed(raw)
        };
        let mut candidate: Option<u64> = None;
        let mut already_in_group = false;
        for id in hits {
            let top = sheet.doc.owner(id).unwrap_or(id);
            let kind = sheet.doc.kind(top)?.0;
            if kind == "marker" {
                continue;
            }
            // Promote to the highest group strictly below `pick_scope` (or outermost group if
            // `top` lies outside `pick_scope`), matching KiCad `FilterCollectorForHierarchy`.
            let promoted = if let Some(scope) = pick_scope {
                if sheet.doc.is_group_ancestor(scope, top)? {
                    sheet.doc.child_group_in(top, Some(scope))?.unwrap_or(top)
                } else {
                    sheet.doc.child_group_in(top, None)?.unwrap_or(top)
                }
            } else {
                sheet.doc.child_group_in(top, None)?.unwrap_or(top)
            };
            // If the top selectable hit is already in the target group, stop immediately rather
            // than falling through to a zone or track underneath.
            if promoted == pick_state.group_id
                || sheet.doc.is_group_ancestor(pick_state.group_id, promoted)?
            {
                already_in_group = true;
                break;
            }
            candidate = Some(promoted);
            break;
        }
        sheet.bright = match candidate {
            Some(id) if sheet.doc.is_group(id)? => sheet.doc.group_leaves(&[id])?,
            Some(id) => vec![id],
            None => Vec::new(),
        };
        if !click {
            return Ok(());
        }
        if already_in_group {
            self.message = Some("Item is already in the group".into());
            return Ok(());
        }
        let Some(picked_id) = candidate else {
            return Ok(());
        };
        sheet.doc.group_op(crate::engine::GroupOp::AddMember {
            group_id: pick_state.group_id,
            member_id: picked_id,
        })?;
        sheet.refresh()?;
        let keep_selected = sheet.entered_group != Some(pick_state.group_id);
        let group_leaves = if keep_selected {
            sheet.doc.group_leaves(&[pick_state.group_id])?
        } else {
            Vec::new()
        };
        self.drop_origin();
        if keep_selected && !group_leaves.is_empty() {
            if let Ok(sheet) = self.sheet() {
                sheet.tools.selection = group_leaves.into_iter().collect();
            }
        }
        self.sync();
        self.message = Some("Added item to group".into());
        Ok(())
    }

    fn quick_edit_symbol_field(&mut self, field_key: &str) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err(format!("Edit {field_key} is available on schematics only"));
        }
        let (sheet, filter) = self.picked()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first".into());
        }
        let raw_id = if sheet.tools.selection.len() == 1 {
            *sheet.tools.selection.iter().next().unwrap()
        } else if sheet.tools.selection.is_empty() {
            let (tools, mut pick) = sheet.picking(filter);
            pick.hit(tools.at())
                .ok_or_else(|| format!("Edit {field_key}: select or hover over a symbol"))?
        } else {
            return Err(format!("Edit {field_key}: select a single symbol"));
        };
        let target = if crate::engine::is_piece(raw_id) {
            sheet.doc.owner(raw_id).unwrap_or(raw_id)
        } else {
            raw_id
        };
        let (kind, _) = sheet.doc.kind(target)?;
        if kind != "symbol" {
            return Err(format!("Edit {field_key}: select a schematic symbol"));
        }
        if field_key == "Footprint" && sheet.doc.is_power_symbol(target)? {
            return Err("Edit Footprint: power symbols do not have a Footprint".into());
        }
        let props = sheet.doc.properties_now(target, false)?;
        let Some((k, v, _)) = props.into_iter().find(|(k, _, editable)| k == field_key && *editable)
        else {
            return Err(format!("Edit {field_key}: field not editable on this symbol"));
        };
        self.ask(Ask::Property { id: target, fields: vec![(k, v.clone())], index: 0 }, v);
        Ok(())
    }

    fn run_quick_edit(&mut self, action: QuickAction, cx: &mut Context<Self>) -> Result<(), String> {
        match action {
            QuickAction::CycleBodyStyle => {
                if self.mode() != EditorMode::Schematic {
                    return Err("Cycle Body Style is available on schematics only".into());
                }
                let (sheet, filter) = self.picked()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first".into());
                }
                let raw_id = if let Some(&first) = sheet.tools.ordered().first() {
                    first
                } else {
                    let (tools, mut pick) = sheet.picking(filter);
                    pick.hit(tools.at())
                        .ok_or("Cycle Body Style: select or hover over a symbol")?
                };
                let target = if crate::engine::is_piece(raw_id) {
                    sheet.doc.owner(raw_id).unwrap_or(raw_id)
                } else {
                    raw_id
                };
                match sheet.doc.cycle_body_style(target)? {
                    Some(next) => {
                        sheet.refresh()?;
                        self.sync();
                        self.message = Some(format!("Body style set to {next}"));
                    }
                    None => {
                        self.message = Some("Symbol has only one body style".into());
                    }
                }
            }
            QuickAction::ClearVariantSymbol => {
                if self.mode() != EditorMode::Schematic {
                    return Err("Clear Variant Symbol is available on schematics only".into());
                }
                let active_sheet = self.active_kicad_sheet_path().0;
                let sheet_path = (!active_sheet.is_empty()).then_some(active_sheet.as_str());
                let variant_root = self.hierarchy.tree.as_ref().map(|t| t.root_file.clone());
                let (sheet, filter) = self.picked()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first".into());
                }
                // `sch_edit_tool.cpp:2853-2876`: first selected symbol in selection order only
                // (or hovered symbol if nothing is selected).
                let raw_id = if let Some(&first) = sheet.tools.ordered().first() {
                    first
                } else {
                    let (tools, mut pick) = sheet.picking(filter);
                    pick.hit(tools.at())
                        .ok_or("Clear Variant Symbol: select or hover over a symbol")?
                };
                let target = if crate::engine::is_piece(raw_id) {
                    sheet.doc.owner(raw_id).unwrap_or(raw_id)
                } else {
                    raw_id
                };
                let cleared = sheet.doc.clear_variant_symbol(
                    target,
                    sheet_path,
                    variant_root.as_deref(),
                    None,
                )?;
                if cleared {
                    sheet.refresh()?;
                    self.sync();
                    self.message = Some("Cleared variant symbol override".into());
                } else {
                    self.message =
                        Some("Symbol has no variant override for the active variant".into());
                }
            }
            QuickAction::AddConstraint(kind) => {
                self.add_geometric_constraint(kind)?;
                cx.notify();
            }
            QuickAction::ShowConstraints(always) => {
                self.set_show_constraints(always)?;
                cx.notify();
            }
            QuickAction::ToggleAutoConstraints => {
                self.toggle_auto_constraints()?;
                cx.notify();
            }
            QuickAction::PlaceSubGrid => {
                self.start_place_sub_grid()?;
                cx.notify();
            }
            QuickAction::RemoveConstraints => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Remove Geometric Constraints is available on boards only".into());
                }
                let (sheet, _) = self.picked()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first".into());
                }
                // `constraint_edit_tool.cpp:1563`: uses `GetSelection()` (no hover fallback).
                let ids = sheet.tools.ordered();
                if ids.is_empty() {
                    self.message = Some("No items selected".into());
                    return Ok(());
                }
                let entered = sheet.entered_group;
                let removed = sheet.doc.remove_constraints(&ids, entered)?;
                if removed > 0 {
                    sheet.refresh()?;
                    self.sync();
                    self.message = Some(format!(
                        "Removed {removed} geometric constraint{}",
                        if removed == 1 { "" } else { "s" }
                    ));
                } else {
                    self.message = Some("No geometric constraints on selection".into());
                }
            }
            QuickAction::ToggleFpAttr(flag) => {
                if self.mode() != EditorMode::Pcb {
                    return Err(format!("{} is available on boards only", flag.label()));
                }
                let (sheet, filter) = self.picked()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first".into());
                }
                sheet.leave_locked(filter)?;
                let raw_ids = if !sheet.tools.selection.is_empty() {
                    sheet.tools.ordered()
                } else {
                    let (tools, mut pick) = sheet.picking(filter);
                    pick.hit(tools.at()).into_iter().collect()
                };
                let mut fp_ids = Vec::new();
                for id in raw_ids {
                    let resolved = if crate::engine::is_piece(id) {
                        sheet.doc.in_place_of_pins(&[id])?
                    } else {
                        vec![id]
                    };
                    for r in resolved {
                        if !fp_ids.contains(&r) {
                            fp_ids.push(r);
                        }
                    }
                }
                let new_state = sheet.doc.toggle_footprint_attr(&fp_ids, flag, None)?;
                sheet.refresh()?;
                self.sync();
                self.message = Some(format!(
                    "{}: {}",
                    flag.label(),
                    if new_state { "excluded" } else { "included" }
                ));
            }
            QuickAction::CopyPadSettings => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Copy Pad Settings is available on boards only".into());
                }
                let (sheet, _) = self.picked()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first".into());
                }
                if sheet.tools.selection.len() != 1 {
                    return Err("Copy Pad Settings: select a single pad".into());
                }
                let pad_id = *sheet.tools.selection.iter().next().unwrap();
                if !crate::engine::is_pad(pad_id) {
                    return Err("Copy Pad Settings: select a single pad".into());
                }
                let copied = sheet.doc.copy_pad_settings(pad_id)?;
                self.pad_settings = Some(copied);
                self.message = Some("Copied pad settings".into());
            }
            QuickAction::ApplyPadSettings => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Apply Pad Settings is available on boards only".into());
                }
                let Some(src) = self.pad_settings.clone() else {
                    return Err("Apply Pad Settings: copy pad settings first".into());
                };
                let (sheet, filter) = self.picked()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first".into());
                }
                sheet.leave_locked(filter)?;
                let pad_ids: Vec<u64> = sheet
                    .tools
                    .ordered()
                    .into_iter()
                    .filter(|&id| crate::engine::is_pad(id))
                    .collect();
                if pad_ids.is_empty() {
                    return Err("Apply Pad Settings: select one or more pads".into());
                }
                let n = sheet.doc.apply_pad_settings_to(&pad_ids, &src)?;
                sheet.refresh()?;
                self.sync();
                self.message = Some(format!("Applied pad settings to {n} pad(s)"));
            }
            QuickAction::PushPadSettings => {
                self.open_push_pad()?;
            }
            QuickAction::SwapPadNets => {
                self.run_swap_pad_nets()?;
            }
            QuickAction::Table(op) => {
                let (sheet, _) = self.picked()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first".into());
                }
                let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
                let cursor = sheet.view.cursor;
                let deleted = sheet.doc.edit_table(&ids, op, cursor)?;
                if deleted {
                    sheet.tools.selection.clear();
                }
                sheet.refresh()?;
                self.sync();
                self.message = Some(if deleted {
                    "Deleted table".into()
                } else {
                    op.label().into()
                });
            }
            QuickAction::ChamferCorner => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Chamfer Corner is available on boards only".into());
                }
                let (sheet, _) = self.picked()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first".into());
                }
                let Some(cursor) = sheet.view.cursor else {
                    return Err("Chamfer Corner: point at a corner of the polygon or zone".into());
                };
                let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
                sheet.doc.chamfer_corner(&ids, cursor)?;
                sheet.refresh()?;
                self.sync();
                self.message = Some("Chamfered corner".into());
            }
            QuickAction::JustifyText(horiz) => {
                if !matches!(self.mode(), EditorMode::Pcb | EditorMode::Schematic) {
                    return Err("Text justification is available in PCB and Schematic editors".into());
                }
                let (sheet, filter) = self.picked()?;
                if sheet.tools.routing() {
                    return Err("Finish or cancel routing first".into());
                }
                let hover_pick = sheet.tools.selection.is_empty();
                if hover_pick && !sheet.tools.busy() {
                    let (tools, mut pick) = sheet.picking(filter);
                    tools.asked(&mut pick);
                }
                let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
                if hover_pick {
                    sheet.tools.selection.clear();
                }
                if ids.is_empty() {
                    return Err("Select or point at text to justify".into());
                }
                let n = sheet.doc.justify_text(&ids, horiz)?;
                if n > 0 {
                    sheet.refresh()?;
                    self.sync();
                    self.message = Some(format!("{}: {n} item{}", horiz.label(), if n == 1 { "" } else { "s" }));
                } else {
                    self.message = Some(format!("{}: no justifiable text changed", horiz.label()));
                }
            }
            QuickAction::ExportTableCsv => {
                let (sheet, _) = self.picked()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first".into());
                }
                let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
                let csv = sheet.doc.export_table_csv(&ids, None)?;
                let doc_path = sheet.doc.path().to_path_buf();
                let stem = doc_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("table");
                let dir = doc_path.parent().unwrap_or_else(|| std::path::Path::new("."));
                let prompt = cx.prompt_for_new_path(dir, Some(&format!("{stem}_table.csv")));
                cx.spawn(async move |this, cx| {
                    let note = match prompt.await {
                        Ok(Ok(None)) => return,
                        Ok(Ok(Some(chosen))) => {
                            let has_csv = chosen
                                .extension()
                                .is_some_and(|e| e.eq_ignore_ascii_case("csv"));
                            let (final_path, appended) = if has_csv {
                                (chosen, false)
                            } else {
                                let mut os = chosen.into_os_string();
                                os.push(".csv");
                                (std::path::PathBuf::from(os), true)
                            };
                            let shown = final_path.display().to_string();
                            match cx
                                .background_executor()
                                .spawn(async move {
                                    if appended {
                                        use std::io::Write;
                                        let mut f = std::fs::OpenOptions::new()
                                            .write(true)
                                            .create_new(true)
                                            .open(&final_path)?;
                                        f.write_all(csv.as_bytes())
                                    } else {
                                        std::fs::write(&final_path, csv)
                                    }
                                })
                                .await
                            {
                                Ok(()) => format!("Exported table CSV to {shown}"),
                                Err(e) if appended && e.kind() == std::io::ErrorKind::AlreadyExists => format!(
                                    "Export Table to CSV: {shown} already exists — select it with .csv to overwrite"
                                ),
                                Err(e) => format!("Export Table to CSV failed ({shown}): {e}"),
                            }
                        }
                        Ok(Err(e)) => format!("Export Table to CSV failed: {e}"),
                        Err(e) => format!("Export Table to CSV failed: {e}"),
                    };
                    let _ = this.update(cx, |this, cx| {
                        this.message = Some(note);
                        cx.notify();
                    });
                })
                .detach();
            }
            QuickAction::ToggleSymAttr(attr) => {
                if self.mode() != EditorMode::Schematic {
                    return Err(format!("{} is available on schematics only", attr.label()));
                }
                let active_sheet = self.active_kicad_sheet_path().0;
                let sheet_path = (!active_sheet.is_empty()).then_some(active_sheet.as_str());
                let variant_root = self.hierarchy.tree.as_ref().map(|t| t.root_file.clone());
                let (sheet, filter) = self.picked()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first".into());
                }
                let raw_ids = if !sheet.tools.selection.is_empty() {
                    sheet.tools.ordered()
                } else {
                    let (tools, mut pick) = sheet.picking(filter);
                    pick.hit(tools.at()).into_iter().collect()
                };
                let mut target_ids = Vec::new();
                for id in raw_ids {
                    let resolved = if crate::engine::is_piece(id) {
                        sheet.doc.owner(id).unwrap_or(id)
                    } else {
                        id
                    };
                    if !target_ids.contains(&resolved) {
                        target_ids.push(resolved);
                    }
                }
                let new_state = sheet.doc.toggle_symbol_attr(
                    &target_ids,
                    attr,
                    sheet_path,
                    variant_root.as_deref(),
                    None,
                )?;
                sheet.refresh()?;
                self.sync();
                self.message = Some(format!(
                    "{}: {}",
                    attr.label(),
                    if new_state { "on" } else { "off" }
                ));
            }
        }
        Ok(())
    }

    fn leave_group(&mut self) -> Result<(), String> {
        let sheet = self.sheet()?;
        let Some(gid) = sheet.entered_group.take() else {
            self.message = Some("Not inside a group".into());
            return Ok(());
        };
        if !sheet.doc.is_group(gid)? {
            self.sync();
            self.message = Some("Left group".into());
            return Ok(());
        }
        let leaves = sheet.doc.group_leaves(&[gid])?;
        sheet.tools.selection = leaves.into_iter().collect();
        self.sync();
        self.message = Some("Left group".into());
        Ok(())
    }

    fn run_board_select(&mut self, action: SelectAction) -> Result<(), String> {
        match action {
            SelectAction::Rect => {
                let sheet = self.sheet()?;
                sheet.tools.lasso = false;
                sheet.tools.set_mode(Mode::Select);
                self.sync();
                self.message = Some("Selection mode: Rectangle".into());
                return Ok(());
            }
            SelectAction::Lasso => {
                let sheet = self.sheet()?;
                sheet.tools.lasso = true;
                sheet.tools.set_mode(Mode::Select);
                self.sync();
                self.message = Some("Selection mode: Lasso".into());
                return Ok(());
            }
            SelectAction::DeleteTool => {
                let sheet = self.sheet()?;
                sheet.tools.set_mode(Mode::Delete);
                self.sync();
                self.message = Some("Delete tool: click items to delete, Esc to exit".into());
                return Ok(());
            }
            _ => {}
        }
        if self.mode() != EditorMode::Pcb {
            return Err("This selection command is available on boards only".into());
        }
        match action {
            SelectAction::SameSheet => {
                let sheet = self.sheet()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first".into());
                }
                let ids = sheet.tools.ordered();
                let found = sheet.doc.board_select(crate::engine::BoardSelectOp::SameSheet(ids))?;
                let n = found.len();
                sheet.tools.selection = found.into_iter().collect();
                self.sync();
                self.message = Some(format!("Selected {n} item{} on same sheet", if n == 1 { "" } else { "s" }));
            }
            SelectAction::OnSheet => {
                let sheet = self.sheet()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first".into());
                }
                let sheets = sheet.doc.board_sheet_paths()?;
                if sheets.is_empty() {
                    return Err("Select on Sheet: no schematic sheet paths found on board".into());
                }
                if sheets.len() == 1 {
                    let path = sheets[0].0.clone();
                    let found = sheet.doc.board_select(crate::engine::BoardSelectOp::OnSheet(path.clone()))?;
                    let n = found.len();
                    if let Some(area) = sheet.scene.bounds_of(&found) {
                        sheet.view.fit(area);
                    }
                    sheet.tools.selection = found.into_iter().collect();
                    self.sync();
                    self.message = Some(format!("Selected {n} item{} on sheet {path}", if n == 1 { "" } else { "s" }));
                } else {
                    let choices: Vec<String> = sheets
                        .iter()
                        .map(|(p, name)| {
                            if name.is_empty() || name == p {
                                p.clone()
                            } else {
                                format!("{p}  ({name})")
                            }
                        })
                        .collect();
                    self.prompt = Some(Prompt {
                        ask: Ask::SelectOnSheet(sheets),
                        value: String::new(),
                        choices,
                        typed: false,
                        at: Some(0),
                    });
                }
            }
            SelectAction::NetChain => {
                let (sheet, filter) = self.picked()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first".into());
                }
                if sheet.tools.selection.is_empty() {
                    let (tools, mut pick) = sheet.picking(filter);
                    if let Some(hit) = pick.hit(tools.at()) {
                        let whole = pick.whole(vec![hit]);
                        tools.selection.extend(whole);
                    }
                }
                let ids = sheet.tools.ordered();
                let found = sheet.doc.board_select(crate::engine::BoardSelectOp::NetChain(ids))?;
                let mut added = 0usize;
                for id in found {
                    if let Ok((kind, locked)) = sheet.doc.kind(id)
                        && filter.allows_kind(&kind, locked)
                        && sheet.tools.selection.insert(id)
                    {
                        added += 1;
                    }
                }
                let total = sheet.tools.selection.len();
                self.sync();
                self.message = Some(format!(
                    "Selected net chain (+{added}, {total} item{} selected)",
                    if total == 1 { "" } else { "s" }
                ));
            }
            SelectAction::Filter => self.open_filter_items()?,
            SelectAction::Rect | SelectAction::Lasso | SelectAction::DeleteTool => unreachable!(),
        }
        Ok(())
    }

    fn select_on_sheet_answer(&mut self, sheets: &[(String, String)], answer: &str) -> Result<(), String> {
        let trimmed = answer.trim();
        let chosen_path = sheets
            .iter()
            .find(|(p, name)| {
                let label = if name.is_empty() || name == p {
                    p.clone()
                } else {
                    format!("{p}  ({name})")
                };
                trimmed == label || trimmed == p || trimmed == name
            })
            .map(|(p, _)| p.clone())
            .unwrap_or_else(|| trimmed.split("  (").next().unwrap_or(trimmed).to_owned());
        let sheet = self.sheet()?;
        let found = sheet.doc.board_select(crate::engine::BoardSelectOp::OnSheet(chosen_path.clone()))?;
        let n = found.len();
        if let Some(area) = sheet.scene.bounds_of(&found) {
            sheet.view.fit(area);
        }
        sheet.tools.selection = found.into_iter().collect();
        self.sync();
        self.message = Some(format!("Selected {n} item{} on sheet {chosen_path}", if n == 1 { "" } else { "s" }));
        Ok(())
    }

    fn align_selection(&mut self, op: AlignOp) {
        let mode = self.mode();
        if !matches!(mode, EditorMode::Pcb | EditorMode::Schematic) {
            self.message = Some("Align and Distribute are available on boards and schematics".into());
            return;
        }
        // As in KiCad nothing is spread out when something of it is locked.
        if op.distributes() && mode == EditorMode::Pcb {
            let left = self.picked().and_then(|(sheet, filter)| sheet.leave_locked(filter));
            if left != Ok(0) {
                return self.message = Some(left.err().unwrap_or_else(|| "Something selected is locked. L unlocks it".into()));
            }
        }
        let planned = match self.sheet() {
            Ok(sheet) if op == AlignOp::ToGrid && mode == EditorMode::Schematic => {
                let ids = sheet.tools.ordered();
                if ids.is_empty() {
                    Err("Align Items to Grid requires at least 1 selected item (have 0)".into())
                } else {
                    Ok(vec![Edit::AlignToGrid {
                        ids,
                        grid_mm: sheet.view.grid_mm,
                        grid_origin: sheet.view.grid_at,
                    }])
                }
            }
            Ok(sheet) if op == AlignOp::ToGrid => {
                let ids = sheet.tools.ordered();
                sheet.doc.spots(&ids, false).and_then(|spots| {
                    align::plan_align_to_grid(&ids, &spots, sheet.view.grid_mm, sheet.view.grid_at, is_pad)
                })
            }
            Ok(sheet) => {
                let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
                sheet.edges(&ids, mode == EditorMode::Pcb).and_then(|units| {
                    let boxes: Vec<(u64, Rect)> = units.iter().map(|u| (u.0[0], u.1)).collect();
                    // For Distribute on a board, pads move alone as in KiCad's DistributeItems.
                    // For Align, a pad comes to the line with its footprint, and one of them moves that.
                    let mut moved = HashSet::new();
                    let mut out = vec![];
                    for edit in align::plan_align(op, &boxes)? {
                        let Edit::Move { ids, delta } = edit else { continue };
                        let pad_alone = op.distributes() && mode == EditorMode::Pcb && is_pad(ids[0]);
                        let mut ids = match units.iter().find(|u| u.0[0] == ids[0]) {
                            Some((unit, _)) if unit.len() > 1 => unit.clone(),
                            _ if pad_alone => ids,
                            _ => sheet.doc.in_place_of_pins(&ids)?,
                        };
                        // What stands at an end or between two others cannot take one of those along.
                        if op.distributes() && sheet.takes_another(&units, &ids)? {
                            return Err("Select only one pad of a footprint that is to move".into());
                        }
                        ids.retain(|id| moved.insert(*id));
                        if !ids.is_empty() {
                            out.push(if pad_alone { Edit::MovePad { ids, delta } } else { Edit::Move { ids, delta } });
                        }
                    }
                    Ok(out)
                })
            }
            Err(e) => Err(e),
        };
        match planned {
            Ok(edits) if edits.is_empty() => {
                self.message = Some(format!("{}: selection already aligned", op.label()));
            }
            Ok(edits) => {
                let moved = edits.len();
                match self.apply(&edits) {
                    Ok(_) => {
                        self.message = Some(format!(
                            "{}: moved {} item{}",
                            op.label(),
                            moved,
                            if moved == 1 { "" } else { "s" }
                        ));
                    }
                    Err(e) => self.message = Some(e),
                }
            }
            Err(e) => self.message = Some(e),
        }
    }

    fn selection_fingerprint(ids: &[u64]) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        for &id in ids {
            for b in id.to_le_bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x100000001b3);
            }
        }
        h
    }

    /// Start KiCad's interactive 2-pick `pcbnew.AlignAndDistribute.centerBetween{XY,X,Y}` tool
    /// (`align_distribute_tool.cpp:382-590`).
    fn begin_center_between(&mut self, axis: align::CenterAxis) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Center Between is available on boards".into());
        }
        if self.board()?.0.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        let ids = self.board()?.0.tools.ordered();
        if ids.is_empty() {
            return Err(format!("{}: select at least one item first", axis.label()));
        }
        let left = self.picked().and_then(|(sheet, filter)| sheet.leave_locked(filter));
        if left != Ok(0) {
            return Err(left.err().unwrap_or_else(|| "Something selected is locked. L unlocks it".into()));
        }
        let revision = self.board()?.0.doc.revision();
        let selection_hash = Self::selection_fingerprint(&ids);
        self.board()?.0.tools.set_mode(Mode::Select);
        self.begin_wait(origins::Waits::CenterBetween(origins::CenterPick {
            axis,
            first: None,
            revision,
            selection_hash,
        }));
        self.message = Some(format!("{}: pick the first reference pad or item (Esc cancels)", axis.label()));
        Ok(())
    }

    /// Hover or click handler for `Waits::CenterBetween`.
    pub(super) fn aim_center_between(
        &mut self,
        pick_state: origins::CenterPick,
        raw: XY,
        click: bool,
    ) -> Result<(), String> {
        let (sheet, filter) = self.board()?;
        let selected = sheet.tools.ordered();
        // Cancel cleanly if selection changed or an undo/redo/edit happened between picks
        // (`align_distribute_tool.cpp:477-481`, including `doc.behind()` check).
        if selected.is_empty()
            || sheet.doc.revision() != pick_state.revision
            || sheet.doc.behind()?
            || Self::selection_fingerprint(&selected) != pick_state.selection_hash
        {
            self.drop_origin();
            return Ok(());
        }
        // Resolve pads to their parent footprints (deduplicated) while keeping selected pads'
        // own bounds/positions as the anchor origin (`align_distribute_tool.cpp:409-435`).
        let mut targets: Vec<u64> = Vec::new();
        let mut moving_set: HashSet<u64> = HashSet::new();
        for &id in &selected {
            moving_set.insert(id);
            for t in sheet.doc.in_place_of_pins(&[id])? {
                if !targets.contains(&t) {
                    targets.push(t);
                }
                moving_set.insert(t);
                if sheet.doc.is_group(t)? {
                    for leaf in sheet.doc.group_leaves(&[t])? {
                        moving_set.insert(leaf);
                    }
                }
            }
        }
        let mut pick = sheet.picking(filter).1;
        let hits = pick.hits_allowed(raw);
        if let Some(e) = pick.error.take() {
            return Err(e);
        }
        // Filter out moving items, ALL children of moving footprints (pads + reference/value text
        // via `doc.owner`), parent groups containing moving items, and markers; prefer pads/copper
        // over footprints when overlapping so individual pads can be picked.
        let mut candidates: Vec<(u64, String)> = Vec::new();
        for id in hits {
            if moving_set.contains(&id) {
                continue;
            }
            if sheet.doc.owner(id).is_ok_and(|owner| moving_set.contains(&owner)) {
                continue;
            }
            if sheet.doc.in_place_of_pins(&[id])?.iter().any(|p| moving_set.contains(p)) {
                continue;
            }
            if sheet.doc.is_group(id)?
                && sheet.doc.group_leaves(&[id])?.iter().any(|l| moving_set.contains(l))
            {
                continue;
            }
            let kind = sheet.doc.kind(id)?.0;
            if kind == "marker" {
                continue;
            }
            candidates.push((id, kind));
        }
        let has_pad_or_copper = candidates
            .iter()
            .any(|(_, k)| matches!(k.as_str(), "pad" | "via" | "track" | "zone"));
        let item = candidates
            .iter()
            .find(|(_, k)| !(has_pad_or_copper && k == "footprint"))
            .map(|(id, _)| *id);

        let mut bright = Vec::new();
        for id in pick_state.first.into_iter().chain(item) {
            if sheet.doc.is_group(id)? {
                bright.extend(sheet.doc.group_leaves(&[id])?);
            } else {
                bright.push(id);
            }
        }
        sheet.bright = bright;
        if !click {
            return Ok(());
        }
        let Some(hit_id) = item else {
            return Ok(());
        };
        let Some(first_id) = pick_state.first else {
            self.placing = Some(origins::Waits::CenterBetween(origins::CenterPick {
                first: Some(hit_id),
                ..pick_state
            }));
            self.message = Some(format!(
                "{}: pick the second reference pad or item (Esc cancels)",
                pick_state.axis.label()
            ));
            return Ok(());
        };
        if hit_id == first_id {
            return Ok(());
        }

        // Compute integer-nm centers matching KiCad 17.4 (`align_distribute_tool.cpp:419,434`,
        // `pad.h:329`, `eda_shape.cpp:1400`, `pcb_track.h:311`, `footprint.h:353`, `box2.h:100`):
        // - Single pad or routed track arc (`key == "arc"`): `doc.spots` (`PAD::GetPosition()`
        //   without copper offset; `PCB_ARC::GetCenter()` = `CalcArcCenter`).
        // - `gr_arc` / `gr_circle`: circle center via `doc.figure`.
        // - Footprints & other items: text-free `Sheet::edges` center via `BOX2I::Centre`.
        let center_of = |s: &mut Sheet, id: u64| -> Result<[i64; 2], String> {
            let is_routed_arc = s.doc.filed(id).is_ok_and(|f| f.key == "arc");
            if (is_pad(id) || is_routed_arc)
                && let Some(spot) = s.doc.spots(&[id], false)?.into_iter().find(|sp| sp.id == id)
            {
                return Ok([align::mm_to_nm_i64(spot.at[0]), align::mm_to_nm_i64(spot.at[1])]);
            }
            if let Ok(Some(drawn)) = s.doc.figure(id) {
                match drawn.figure {
                    crate::editors::corners::Figure::Arc(a, m, b) => {
                        if let Some(c) = align::arc_center_nm(a, m, b) {
                            return Ok(c);
                        }
                    }
                    crate::editors::corners::Figure::Circle(c, _) => {
                        return Ok([align::mm_to_nm_i64(c[0]), align::mm_to_nm_i64(c[1])]);
                    }
                    _ => {}
                }
            }
            let rects: Vec<Rect> = s.edges(&[id], true)?.into_iter().map(|(_, r)| r).collect();
            let u = align::union_bounds_nm(&rects)
                .ok_or_else(|| "Reference item has no measurable bounds".to_string())?;
            Ok(align::box_center_nm(u))
        };

        let anchor_rects: Vec<Rect> = sheet.edges(&selected, true)?.into_iter().map(|(_, r)| r).collect();
        let anchor_union = align::union_bounds_nm(&anchor_rects)
            .ok_or_else(|| "Selection has no measurable bounds".to_string())?;
        let origin_nm = if selected.len() == 1 {
            center_of(sheet, selected[0])?
        } else {
            align::box_center_nm(anchor_union)
        };

        // Overflow range guard uses the union of:
        // - `edges(&targets, true)` (covering standalone footprint text `scene.pieces`, routed
        //   arc inflation, and nested group 0.25 mm/level margins, `pcb_group.cpp:366-380`), and
        // - full post-promotion drawn bounds including footprint text (`item_bounds`).
        let mut moving_leaf_ids: Vec<u64> = Vec::new();
        for &t in &targets {
            if sheet.doc.is_group(t)? {
                moving_leaf_ids.extend(sheet.doc.group_leaves(&[t])?);
            } else {
                moving_leaf_ids.push(t);
            }
        }
        let mut moving_rects: Vec<Rect> = sheet.edges(&targets, true)?.into_iter().map(|(_, r)| r).collect();
        moving_rects.extend(
            align::item_bounds(&sheet.scene, &moving_leaf_ids)
                .into_iter()
                .map(|(_, r)| r),
        );
        let moving_bounds_nm = align::union_bounds_nm(&moving_rects).unwrap_or(anchor_union);
        let first_nm = center_of(sheet, first_id)?;
        let second_nm = center_of(sheet, hit_id)?;

        let edits = align::plan_center_between(
            &targets,
            origin_nm,
            moving_bounds_nm,
            first_nm,
            second_nm,
            pick_state.axis,
        )?;
        self.drop_origin();
        if edits.is_empty() {
            self.message = Some(format!("{}: selection already centered", pick_state.axis.label()));
            return Ok(());
        }
        let moved = targets.len();
        self.apply(&edits)?;
        self.message = Some(format!(
            "{}: moved {} item{}",
            pick_state.axis.label(),
            moved,
            if moved == 1 { "" } else { "s" }
        ));
        Ok(())
    }
    /// The person's own undo and redo. Agents' work stays.
    fn history_agent(&mut self, mode: EditorMode, actor: &str, redo: bool) -> Result<(), String> {
        let sheet = self.sheets.get_mut(&mode).ok_or("That document is not open")?;
        if redo { sheet.doc.redo_actor(actor)? } else { sheet.doc.undo_actor(actor)? }
        sheet.shared.record(actor, if redo { "redo" } else { "undo" }, vec![]);
        self.refresh(mode)
    }

    /// Clears marks and expired regions when they are due, without a running clock.
    fn expire_later(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let Some(wait) = self.sheets.values().filter_map(|s| {
            let claims = s.others.iter().map(|o| o.0.expires.saturating_duration_since(now).max(Duration::from_millis(50)));
            s.shared.next_expiry(now).into_iter().chain(claims).min()
        }).min() else { return };
        if std::mem::replace(&mut self.expiring, true) {
            return;
        }
        // A newer mark can fall due before a long region does.
        let wait = wait.min(shared::MARK);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                this.expiring = false;
                let now = Instant::now();
                let mut changed = false;
                for sheet in this.sheets.values_mut() {
                    changed |= sheet.shared.expire(now) || sheet.others.iter().any(|o| o.0.expires <= now);
                }
                if changed {
                    this.sync();
                    cx.notify();
                }
                this.expire_later(cx);
            });
        })
        .detach();
    }

    /// What helps to place things: constraints, grids of their own, and the lines of what the pointer snaps to.
    fn show_helpers(&mut self, mode: EditorMode) {
        let Some(sheet) = self.sheets.get_mut(&mode) else { return };
        if mode == EditorMode::Pcb && (self.show_constraints || self.hover.is_some()) {
            let hovered_uuid = self.hover.and_then(|id| sheet.doc.uuid(id).ok());
            let path = sheet.doc.path().to_owned();
            let rev = sheet.doc.revision();
            if let Some(board) = self
                .constraint_cache
                .board_if_constrained(&path, rev, || sheet.doc.text())
            {
                sheet.scene.overlay.extend(constraint_solver::build_constraint_overlay(
                    board,
                    self.show_constraints,
                    hovered_uuid.as_deref(),
                ));
            }
        }
        if mode == EditorMode::Pcb {
            let path = sheet.doc.path().to_owned();
            let rev = sheet.doc.revision();
            let grids = self.sub_grid_cache.grids_for(&path, rev, || sheet.doc.text());
            let preview = self.sub_grid_place.as_ref().and_then(|s| s.preview_grid());
            if !grids.is_empty() || preview.is_some() {
                sheet.scene.overlay.extend(sub_grids::build_sub_grid_overlay(grids, preview.as_ref()));
            }
        }
        if !self.active_snap_guides.is_empty() {
            sheet.scene.overlay.extend(snap_inference::build_snap_inference_overlay(
                &self.active_snap_guides,
            ));
        }
        if mode == EditorMode::Pcb
            && (!self.active_smart_guides.is_empty() || !self.active_smart_guide_refs.is_empty())
        {
            sheet.scene.overlay.extend(smart_guides::build_smart_guide_overlay(
                &self.active_smart_guide_refs,
                &self.active_smart_guides,
            ));
        }
    }
    /// What a drag of many items on a board was last shown with, when that is what goes on.
    fn carrying(&self) -> Option<Carrying> {
        let sheet = self.sheets.get(&EditorMode::Pcb).filter(|_| self.mode() == EditorMode::Pcb)?;
        let tools = &sheet.tools;
        let calm = !sheet.stale && !sheet.look && tools.left.is_empty() && sheet.sketch.is_none() && sheet.axis.is_none() && sheet.construction.is_none() && sheet.queue.is_none();
        (calm && tools.selection.len() > canvas::BULK && tools.gpu_carry_offset().is_some()).then(|| Carrying {
            doc: sheet.doc.handle(),
            revisions: [sheet.doc.revision(), sheet.shown],
            selection: tools.selection.rev(),
            mode: tools.mode().clone(),
            bell: agents::bell(),
        })
    }
    /// The same as `sync` while many items follow the pointer and nothing else is new: where they are, and what the
    /// pointer and agents have to know of it. False when there is more to do.
    fn sync_carry(&mut self) -> bool {
        let Some(now) = self.carrying() else { return false };
        if !self.carried_on.as_ref().is_some_and(|(was, at)| was.goes_on(&now, at.elapsed())) {
            return false;
        }
        let _span = crate::profiler::scope("edit", "sync_carry");
        let mode = EditorMode::Pcb;
        let Some(sheet) = self.sheets.get_mut(&mode) else { return false };
        let Some(_turn) = sheet.doc.turn_now() else { return false };
        if sheet.show_tools().is_err() {
            return false;
        }
        self.show_helpers(mode);
        let Some(sheet) = self.sheets.get_mut(&mode) else { return false };
        if let Some(actor) = sheet.publish() {
            self.ui.status_bar.takeover_banner = Some(format!("Took over {actor}'s region"));
        }
        let status = &mut self.ui.status_bar;
        status.cursor_mm = sheet.view.display_cursor().unwrap_or(status.cursor_mm);
        true
    }

    /// Bring the panels and the canvas in line with the document and the tools.
    fn sync(&mut self) {
        let _span = crate::profiler::scope("edit", "sync");
        self.carried_on = None;
        self.sync_all();
        // Without the engine's turn not all of it was done.
        if !self.behind {
            self.carried_on = self.carrying().map(|c| (c, Instant::now()));
        }
    }
    fn sync_all(&mut self) {
        let left = self.sheet().map(|s| std::mem::take(&mut s.tools.left)).unwrap_or_default();
        if !left.is_empty() {
            self.commit(left);
        }
        let mode = self.mode();
        if mode == EditorMode::Pcb {
            self.show_plan();
        }
        if matches!(mode, EditorMode::Schematic | EditorMode::Pcb) {
            self.ui.status_bar.show_grid_of(mode == EditorMode::Schematic);
        }
        if mode == EditorMode::Schematic {
            self.follow_sheets();
            let _ = self.see_apart();
        }
        self.foresee();
        let place = self.hierarchy.tree.as_ref().and_then(|t| sheet_pages::place(t, &self.hierarchy.active_path));
        let sheet_steps = (mode == EditorMode::Schematic).then(|| self.sheet_steps());
        let copy = self.hierarchy.active_node().map(|n| n.file.clone()).zip(self.hierarchy.active_instance());
        let mark_sim_exclusions = self.mark_sim_exclusions;
        let sim_sheet_path = (mode == EditorMode::Schematic).then(|| self.active_kicad_sheet_path().0);
        let sim_variant_root = self.hierarchy.tree.as_ref().map(|t| t.root_file.clone());
        let sim_project = sim_variant_root
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .map(str::to_string);
        let Some(sheet) = self.sheets.get_mut(&mode) else {
            self.ui.properties.clear();
            return;
        };
        sheet.apply_theme(self.theme.canvas_preset);
        sheet.view.grid_mm = self.ui.status_bar.grid_mm;
        self.kept_grids.put_on(sheet, mode);
        sheet.view.grid_override_mm = sheet.grid_overrides.for_tool(mode, sheet.tools.mode());
        sheet.tools.grid = sheet.view.active_grid_mm();
        sheet.tools.follow_layer();
        sheet.tools.flipped = sheet.view.flipped;
        sheet.view.mil = self.ui.status_bar.use_mils;
        sheet.view.use_inches = self.ui.status_bar.use_inches;
        sheet.view.polar_coords = self.ui.status_bar.polar_coords;
        sheet.view.lines = self.ui.status_bar.grid_style == ui::GridStyle::Lines;
        // Drawing and the mouse never wait for an agent's request, nor for reading what it did.
        let turn = sheet.doc.turn_now();
        let mut caught = Ok(());
        if turn.is_some() {
            match sheet.catch_up() {
                Ok(changed) => self.stale_3d |= changed && mode == EditorMode::Pcb,
                Err(e) => caught = Err(e),
            }
            // While another file is still being opened, this one keeps the copy it shows.
            if let Some((_, (project, path))) = copy.filter(|(file, _)| mode == EditorMode::Schematic && is_file(file, sheet.doc.path())) {
                // All of these read what was done elsewhere first. That is for `follow_later`, off this thread,
                // unless another copy is wanted now.
                let wait = sheet.doc.behind().unwrap_or(false)
                    && sheet.doc.shown_copy().is_some_and(|now| now.0 == project && now.1 == path);
                if !wait {
                    match sheet.doc.show_copy(&project, &path) {
                        Ok(true) => caught = caught.and(sheet.refresh()),
                        Ok(false) => {}
                        Err(e) => caught = Err(e),
                    }
                    match place.map(|p| sheet.doc.show_place(p)) {
                        Some(Ok(true)) => caught = caught.and(sheet.refresh()),
                        Some(Err(e)) => caught = Err(e),
                        _ => {}
                    }
                    if let Some(tree) = self.hierarchy.tree.as_ref() {
                        caught = caught.and(sheet_pages::follow_fields(tree, &project, sheet, &mut self.parked_schematics));
                    }
                }
                // An edit made elsewhere meanwhile may have come along without a word.
                if sheet.doc.revision() != sheet.shown {
                    caught = caught.and(sheet.catch_up().map(|_| ()));
                }
                sheet.scene.set_page_instance(&self.hierarchy);
            }
            match sheet.doc.behind() {
                Ok(behind) => self.behind = behind || sheet.doc.classes_stale(),
                Err(e) => caught = Err(e),
            }
        } else {
            self.behind = true;
        }
        if mode == EditorMode::Schematic && turn.is_some() {
            let sp = sim_sheet_path
                .as_deref()
                .filter(|s| !s.is_empty());
            sheet.sync_sim_exclusions(
                mark_sim_exclusions,
                sim_project.as_deref(),
                sp,
                sim_variant_root.as_deref(),
            );
        }
        if let Err(e) = sheet.show_tools() {
            caught = Err(e);
        }
        self.show_helpers(mode);
        let Some(sheet) = self.sheets.get_mut(&mode) else { return };
        if turn.is_some() {
            if std::mem::take(&mut sheet.look) {
                sheet.see_claims();
                sheet.review.update(sheet.doc.merge_history());
            }
            if let Some(actor) = sheet.publish() {
                self.ui.status_bar.takeover_banner = Some(format!("Took over {actor}'s region"));
            }
            let others = mode == EditorMode::Schematic
                && (tabs::has_apart(&self.hierarchy, &self.apart.1) || self.parked_schematics.iter_mut().any(|(f, s)| s.doc.dirty() && tabs::on_screen(&self.hierarchy, f)));
            self.ui.toolbar.dirty = sheet.doc.dirty() || others;
        }
        (self.ui.toolbar.can_undo, self.ui.toolbar.can_redo) = sheet_steps.unwrap_or_else(|| sheet.doc.steps());
        let check = &mut self.ui.erc_drc;
        if check_kind(mode) == Some(check.kind) {
            // An agent's change to a sheet nobody has open rings the bell.
            let bell = crate::engine::agents::bell();
            if turn.is_some() && check.checked.is_some() && check.apart_at != Some(bell)
                && let Some(apart) = crate::engine::Document::changed_apart(&check.checked_deps, false)
            {
                (check.apart, check.apart_at) = (apart, Some(bell));
            }
            check.outdated = check.checked.is_some_and(|r| {
                sheet.doc.changed_since(r)
                    || crate::engine::Document::deps_outdated(&check.checked_deps)
                    || check.apart
            });
        }
        if let Err(e) = caught {
            self.message = Some(e);
        }
        self.ui.status_bar.active_actors = sheet
            .shared
            .coedit
            .remote_actor_badges()
            .into_iter()
            .map(|b| ui::status_bar::StatusActorPill { label: b.label, op_label: b.op_label, color_rgb: b.color_rgb })
            .collect();
        for (c, _) in &sheet.others {
            if !self.ui.status_bar.active_actors.iter().any(|a| a.label == c.actor) {
                self.ui.status_bar.active_actors.push(ui::status_bar::StatusActorPill {
                    label: c.actor.clone(),
                    op_label: String::new(),
                    color_rgb: actor_color_rgb(&c.actor),
                });
            }
        }
        self.ui.toolbar.active_tool = match sheet.tools.mode() {
            Mode::Select => ToolKind::Select,
            Mode::Wire { bus: false } | Mode::BusEntry | Mode::Unfold { .. } | Mode::Junction | Mode::NoConnect => ToolKind::Wire,
            Mode::Wire { bus: true } => ToolKind::Bus,
            Mode::Route => ToolKind::RouteTrack,
            Mode::Pair => ToolKind::RoutePair,
            Mode::Tune => ToolKind::TuneLength,
            Mode::Via | Mode::Stack(_) => ToolKind::PlaceVia,
            Mode::Zone if sheet.tools.zone.keepout.is_some() => ToolKind::RuleArea,
            Mode::Zone | Mode::ZoneFrom { .. } | Mode::Stitching => ToolKind::DrawZone,
            Mode::Graphic(_) => ToolKind::DrawGraphic,
            Mode::Text(_) | Mode::Plate(..) => ToolKind::PlaceText,
            Mode::Label { .. } | Mode::Inside { .. } => ToolKind::Label,
            Mode::Sheet { .. } | Mode::BlockSheet | Mode::SheetPin { .. } => ToolKind::Sheet,
            Mode::PlaceSymbol(_) | Mode::PlaceUnit { .. } => ToolKind::PlaceSymbol,
            Mode::PlaceFootprint(_) => ToolKind::PlaceFootprint,
            Mode::Measure => ToolKind::Measure,
            Mode::Dimension(_) => ToolKind::Dimension,
            Mode::Delete | Mode::ZoomArea | Mode::Recut(_) | Mode::Match(_) | Mode::Spread(_) => ToolKind::Select,
        };
        let status = &mut self.ui.status_bar;
        status.active_tool = match sheet.tools.measured() {
            Some((mm, angle)) => format!("{}  {angle:.1}°", ui::format_coord(mm, status.unit())),
            None => match sheet.tools.routed() {
                Some((net, mm)) => format!("{net}  {}{}  V via, / bend, Enter stop, Esc cancel", ui::format_coord(mm, status.unit()), routing::span_said(&sheet.tools)),
                None if matches!(sheet.tools.mode(), Mode::Stack(_)) => match sheet.tools.stepping() {
                    Some((n, of)) => format!("Microvia stack: click for via {} of {of} · Ctrl any direction, Backspace takes one back, Esc cancel", n + 1),
                    None => "Microvia stack: click where it starts, Esc to stop".into(),
                },
                None if sheet.tools.in_line().is_some() => {
                    let (name, at, of) = sheet.tools.in_line().expect("just looked");
                    format!("Click to place {name} ({at} of {of}) · Tab skip, Enter or double-click stop, Esc leave the rest")
                }
                None if sheet.tools.tuned().is_some() => {
                    let t = sheet.tools.tuned().expect("just looked");
                    let unit = status.unit();
                    bulk::tuning::said(t, sheet.tools.tunes(), &|v| ui::format_coord(v, unit))
                }
                None => match sheet.tools.paired() {
                    Some((nets, [p, n])) => format!(
                        "{} {}  {} {}  skew {}{}  V vias, / bend, Enter stop, Esc cancel",
                        nets[0], ui::format_coord(p, status.unit()), nets[1], ui::format_coord(n, status.unit()),
                        ui::format_coord(p - n, status.unit()), routing::span_said(&sheet.tools)
                    ),
                    None => match sheet.tools.mode() {
                        Mode::Graphic(GraphicKind::Arc) => format!("Arc: {} · {}", sheet.tools.arc_way().label(), sheet.tools.arc_hint()),
                        Mode::BusEntry => "Bus entry · Click where the bus is, R turns".into(),
                        Mode::Unfold { net, .. } => format!("{} · Click where its label goes, R turns it, then draw on", net.replace("{slash}", "/")),
                        Mode::Inside { left } if !left.is_empty() => format!("{} · Click where this label goes, R turns it ({} to place)", left[0].0.replace("{slash}", "/"), left.len()),
                        Mode::Plate(Plate::Table, _) => "Table · Click opposite corners, then edit cells in Properties".into(),
                        Mode::Plate(Plate::TextBox, _) => "Text box · Click opposite corners".into(),
                        Mode::Plate(Plate::Point, _) => "Point · Click where it goes".into(),
                        Mode::Zone if mode == EditorMode::Schematic => "Rule area · Click corners, double-click or End to close".into(),
                        Mode::ZoneFrom { cut: true, .. } => "Zone cutout · Click outline vertices, double-click or End to close".into(),
                        Mode::Stitching => "Via stitching area · Click outline vertices, double-click or End to close".into(),
                        Mode::ZoneFrom { .. } => "Similar zone · Click outline vertices, double-click or End to close".into(),
                        _ => match sheet.tools.turning() {
                            Some(t) => format!("θ {:.2}°  Δθ {:+.2}°  type an angle, R next 90°, click or Enter done, Esc cancel", t.orientation(), t.delta()),
                            None if sheet.sketch.is_some() => "Sketch Route (Shift+K)".into(),
                            None => self.ui.toolbar.active_tool.status_hint().to_string(),
                        },
                    },
                },
            },
        };
        if mode == EditorMode::Pcb {
            self.ui.layers.active_layer = sheet.tools.layer.clone();
            status.active_layer = sheet.tools.layer.clone();
            sheet.scene.active_layer = sheet.layers.iter().find(|l| l.name == sheet.tools.layer).map(|l| l.id);
        }
        if mode == EditorMode::Pcb && self.chrome_mode == ChromeMode::Host && turn.is_some() {
            let (id, now) = (sheet.doc.handle(), sheet.doc.revision());
            let known = self.group.poured.borrow().get(&id).copied();
            let poured = known.unwrap_or_else(|| {
                // First seen: the copper in the file is taken to be of this board, where there is any.
                let bare = sheet.doc.zones().is_ok_and(|all| all.iter().any(|z| !z.rule && !z.filled));
                let at = (!bare).then_some(now);
                self.group.poured.borrow_mut().insert(id, at);
                at
            });
            self.zone_stale = poured != Some(now) && sheet.scene.classes.iter().any(|c| c & canvas::class::ZONES != 0);
        }
        sheet.view.tool_active = !matches!(sheet.tools.mode(), Mode::Select) || sheet.sketch.is_some();
        status.cursor_mm = sheet.view.display_cursor().unwrap_or(status.cursor_mm);
        status.origin_mm = sheet.view.origin;
        status.zoom_pct = sheet.view.px_per_mm() / 4. * 100.;

        let shown = self.ui.properties.selected.as_ref().is_some_and(|s| s.selection.iter().eq(&sheet.tools.selection));
        let first = sheet.tools.selection.first().copied();
        let changed = !(shown || first.is_none() && self.ui.properties.selected.is_none()) || sheet.stale;
        if changed && turn.is_some() {
            let _span = crate::profiler::scope("edit", "properties_panel");
            let edited = std::mem::take(&mut sheet.stale);
            let fields = first.map(|id| (id, several::fields_typed(sheet)));
            self.names.in_panel = matches!(&fields, Some((_, Ok((_, true)))));
            match fields {
                None => self.ui.properties.clear(),
                Some((id, Ok((fields, _)))) => {
                    let title = fields.iter().find(|f| f.0 == "Reference").map_or(String::new(), |f| f.1.clone());
                    let raw_fields: Vec<(String, String, bool)> = fields.iter().map(|(k, v, e, _)| (k.clone(), v.clone(), *e)).collect();
                    self.ui.properties.set_selection(
                        ui::SelectedItemSummary {
                            id,
                            kind: heading(&raw_fields),
                            title,
                            selection_count: sheet.tools.selection.len(),
                            selection: sheet.tools.selection.iter().copied().collect(),
                        },
                        fields
                            .into_iter()
                            .map(|(key, value, editable, is_length)| {
                                let val = several::held(&key, value, is_length);
                                ui::PropertyField {
                                    group: "Properties".into(),
                                    label: key.clone(),
                                    key,
                                    value: val,
                                    read_only: !editable,
                                }
                            })
                            .collect(),
                    );
                }
                Some((_, Err(e))) => {
                    self.ui.properties.clear();
                    self.message = Some(e);
                }
            }
            if edited {
                self.count_unrouted();
            }
        }
    }

    /// Pours every zone on a copy of the board, then puts the copper in as one step.
    /// `actor` is the agent that asked, or `None` for the person.
    fn fill_zones(&mut self, actor: Option<String>, reply: Option<IpcEnvelope>, tries: u32, cx: &mut Context<Self>) {
        self.fill_zones_scoped(actor, reply, None, None, tries, cx);
    }
    /// The same after an edit of the person, as a part of that step when nothing was done since.
    fn fill_zones_onto(&mut self, joins: Option<crate::engine::steps::Joinable>, cx: &mut Context<Self>) {
        let redo = self.sheets.get(&EditorMode::Pcb).and_then(|s| s.doc.history().at(true));
        self.fill_zones_scoped(None, None, None, Some(AfterEdit { joins, redo, around: None }), 0, cx);
    }

    fn fill_selected_zones(&mut self, cx: &mut Context<Self>) {
        if self.mode() != EditorMode::Pcb {
            self.message = Some("Fill Selected Zones is only available in the PCB Editor.".into());
            return;
        }
        if self.filling {
            self.message = Some("The zones are already being filled".into());
            return;
        }
        let only = (|| -> Result<Vec<String>, String> {
            let sheet = self.sheets.get_mut(&EditorMode::Pcb).ok_or("No board is open")?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool before filling zones.".into());
            }
            let selected: std::collections::HashSet<String> = sheet
                .tools
                .selection
                .iter()
                .filter_map(|&id| sheet.doc.uuid(id).ok())
                .collect();
            if selected.is_empty() {
                return Err("Select one or more zones to fill.".into());
            }
            let text = sheet.doc.text()?;
            let board = super::sexpr::parse(&text).map_err(|e| e.to_string())?;
            let only = crate::engine::Fill::selected_zone_uuids(&board, &selected);
            if only.is_empty() {
                return Err("Select one or more zones to fill.".into());
            }
            Ok(only)
        })();
        match only {
            Ok(only) => self.fill_zones_scoped(None, None, Some(only), None, 0, cx),
            Err(e) => self.message = Some(e),
        }
    }

    fn exclude_selected_marker(&mut self, cx: &mut Context<Self>) -> Result<String, String> {
        let mode = self.mode();
        let schematic = match mode {
            EditorMode::Schematic => {
                return Err(
                    "Exclude ERC violations in KiCad for now (pending engine exclusion_entry support)."
                        .into(),
                );
            }
            EditorMode::Pcb => false,
            _ => {
                return Err(
                    "Exclude Marker is only available in the PCB Editor.".into(),
                );
            }
        };
        let expected_kind = if schematic {
            ui::ViolationKind::Erc
        } else {
            ui::ViolationKind::Drc
        };
        if self.ui.erc_drc.kind != expected_kind || self.ui.erc_drc.violations.is_empty() {
            return Err("Run ERC/DRC and select a violation to exclude.".into());
        }
        let current_doc = if schematic {
            self.schematic_root_path().or_else(|| {
                self.sheets
                    .get(&EditorMode::Schematic)
                    .map(|s| s.doc.path().to_path_buf())
            })
        } else {
            self.sheets
                .get(&EditorMode::Pcb)
                .map(|s| s.doc.path().to_path_buf())
        };
        let Some(checked_doc) = self.erc_drc_checked_doc.as_ref() else {
            return Err("Run DRC on this board before excluding a violation.".into());
        };
        if current_doc.as_ref().is_none_or(|p| !is_file(p, checked_doc)) {
            return Err("DRC results belong to another document; run checks again first.".into());
        }
        let stale = self.ui.erc_drc.outdated
            || self.ui.erc_drc.apart
            || self.ui.erc_drc.checked.is_none_or(|rev| {
                self.sheets
                    .get(&mode)
                    .is_none_or(|s| s.doc.changed_since(rev))
            })
            || Document::deps_outdated(&self.ui.erc_drc.checked_deps);
        if stale {
            return Err("Document changed since the last check; run DRC again before excluding.".into());
        }
        let selected_id = self
            .ui
            .erc_drc
            .selected_id
            .ok_or("Select a DRC violation to exclude.")?;
        let (idx, v, target) = {
            let (idx, v, target) = resolve_exclusion_target(
                &self.ui.erc_drc.violations,
                &self.erc_drc_targets,
                selected_id,
            )?;
            (idx, v.clone(), target.clone())
        };
        if v.severity == ui::ViolationSeverity::Excluded {
            return Ok("Violation is already excluded.".into());
        }
        if target.items_missing_from_board {
            return Err(
                "Save the board first: one or more violation items have no stored UUID in the board file."
                    .into(),
            );
        }
        let pos_nm = target
            .pos_nm
            .ok_or("Selected violation has no exact marker position; rerun DRC first.")?;
        let unresolvable_label = target
            .layer_unresolvable
            .then(|| format!("unresolvable:{}", v.layer.as_deref().unwrap_or("")));
        let exclusion_layer = if target.layer_unresolvable {
            unresolvable_label.as_deref()
        } else {
            target.canonical_layer.as_deref().or(v.layer.as_deref())
        };
        let entry = crate::engine::build_exclusion_entry(
            &v.code,
            pos_nm,
            &target.item_uuids,
            exclusion_layer,
            target.sheet_path.as_deref(),
            v.severity == ui::ViolationSeverity::Warning,
            schematic,
        )?;
        let pro_base = current_doc
            .filter(|p| p.with_extension("kicad_pro").is_file())
            .ok_or("No sibling project file (.kicad_pro) found for this board to save the exclusion.")?;

        let mut added = false;
        super::board_setup::change_project(&pro_base, |root| {
            added = crate::engine::add_project_exclusion_value(root, &entry, schematic)?;
            Ok(())
        })?;
        if added {
            self.project_written(cx);
        }

        // Update panel row and canvas markers immediately.
        self.ui.erc_drc.violations[idx].severity = ui::ViolationSeverity::Excluded;
        if let Some(key) = self.marker_key(mode) {
            if self.group.main.entity_id() == self.id() {
                let erc_ctx = schematic.then(|| self.active_kicad_sheet_path());
                let erc_vis = self.erc_vis;
                let mut updated_erc_markers = None;
                let mut changed_stored = false;
                if let Some(stored) = self.last_markers.get_mut(&key) {
                    changed_stored =
                        mark_stored_marker_excluded(stored, &target, pos_nm, v.layer.as_deref());
                    if let Some((active_kicad, root_uuid)) = erc_ctx {
                        updated_erc_markers =
                            Some(erc_canvas_markers(stored, &active_kicad, &root_uuid, erc_vis));
                    }
                }
                if let Some(markers) = updated_erc_markers {
                    if let Some(sheet) = self.sheets.get_mut(&EditorMode::Schematic) {
                        sheet.scene.markers = markers;
                    }
                }
                if changed_stored {
                    self.markers_gen = self.markers_gen.wrapping_add(1);
                }
            } else {
                let main = self.group.main.clone();
                let target_for_main = target.clone();
                let layer_for_main = v.layer.clone();
                cx.defer(move |cx| {
                    let _ = main.update(cx, |m, cx| {
                        if let Some(stored) = m.last_markers.get_mut(&key) {
                            if mark_stored_marker_excluded(
                                stored,
                                &target_for_main,
                                pos_nm,
                                layer_for_main.as_deref(),
                            ) {
                                m.markers_gen = m.markers_gen.wrapping_add(1);
                                cx.notify();
                            }
                        }
                    });
                });
            }
        }
        if !schematic {
            if let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) {
                sheet.scene.markers = self
                    .ui
                    .erc_drc
                    .violations
                    .iter()
                    .filter(|r| {
                        r.sheet.is_none() && r.severity != ui::ViolationSeverity::Excluded
                    })
                    .map(|r| canvas::Marker {
                        at: [r.x_mm, r.y_mm],
                        color: if r.severity == ui::ViolationSeverity::Error {
                            0xff5c5cff
                        } else {
                            0xf2b84bff
                        },
                    })
                    .collect();
            }
        }
        Ok(if added {
            format!("Excluded violation ({})", v.code)
        } else {
            format!("Violation ({}) already excluded in project.", v.code)
        })
    }

    fn export_drawing_to_clipboard(&mut self, cx: &mut Context<Self>) -> Result<String, String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Export Drawing to Clipboard is only available on schematics.".into());
        }
        let sheet = self
            .sheets
            .get_mut(&EditorMode::Schematic)
            .ok_or("No schematic is open.")?;
        let paper_mm = sheet
            .doc
            .text()
            .ok()
            .and_then(|src| sheet_clipboard::paper_dimensions_from_source(&src));
        let png = sheet_clipboard::render_sheet_to_clipboard_png(&sheet.scene, paper_mm)?;
        cx.write_to_clipboard(ClipboardItem::new_image(&gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            png,
        )));
        Ok("Copied schematic drawing to clipboard".into())
    }

    fn fill_completion_warning(
        scoped: bool,
        ruled: bool,
        overlap_warning: Option<&str>,
    ) -> String {
        if let Some(w) = overlap_warning {
            if ruled {
                format!("{w} Run DRC afterwards.")
            } else {
                format!(
                    "{w} Filled without project clearance rules. Refill in KiCad and run DRC before fabrication."
                )
            }
        } else if scoped {
            if ruled {
                "Selected zone(s) filled.".to_owned()
            } else {
                "Selected zone(s) filled without project clearance rules. Refill in KiCad and run DRC before fabrication."
                    .to_owned()
            }
        } else if ruled {
            "Zones filled.".to_owned()
        } else {
            "Zones filled without project clearance rules. Refill in KiCad and run DRC before fabrication."
                .to_owned()
        }
    }

    /// Show a clean confirmation message that automatically clears after a short delay.
    fn flash_ok(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.message_gen = self.message_gen.wrapping_add(1);
        let seq = self.message_gen;
        self.message = Some(text.into());
        self.message_ok = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(3200)).await;
            let _ = this.update(cx, |this, cx| {
                if this.message_gen == seq && this.message_ok {
                    this.message = None;
                    this.message_ok = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn fill_zones_scoped(
        &mut self,
        actor: Option<String>,
        reply: Option<IpcEnvelope>,
        only: Option<Vec<String>>,
        after: Option<AfterEdit>,
        tries: u32,
        cx: &mut Context<Self>,
    ) {
        const FILLING: &str = "Filling zones...";
        fn may(sheet: &mut Sheet, actor: &Option<String>) -> Result<(), String> {
            let Some(actor) = actor else { return Ok(()) };
            let (ids, area) = sheet.reach(&Edit::FillZones);
            sheet.shared.allows(actor, &ids, area)
        }
        let started = if tries == 0 && self.filling { Err("The zones are already being filled".to_string()) } else { Ok(()) }
            .and_then(|_| {
                let sheet = self.sheets.get_mut(&EditorMode::Pcb).ok_or("No board is open")?;
                may(sheet, &actor)?;
                let mut fill = sheet.doc.start_fill()?;
                if let Some(only) = &only {
                    fill = fill.with_only_zones(only.clone());
                }
                Ok((fill, sheet.doc.path().to_owned()))
            });
        let (fill, path) = match started {
            Ok(started) => started,
            Err(e) => {
                self.filling &= tries == 0;
                if tries > 0 { self.fill_job = None }
                return match reply {
                    Some(reply) => reply.reply_err(e),
                    None => self.message = Some(e),
                };
            }
        };
        let scoped = only.is_some();
        self.filling = true;
        self.message = Some(FILLING.into());
        cx.notify();
        if tries == 0 {
            let frame = self.frame_at(&path, cx);
            let label = if scoped { "Fill Selected Zones" } else { "Fill All Zones" };
            self.fill_job = Some(self.events.job(frame, label, true));
        }
        let task = cx.background_executor().spawn(async move { fill.run() });
        cx.spawn(async move |this, cx| {
            let filled = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.message.as_deref() == Some(FILLING) {
                    this.message = None;
                }
                let ruled = filled.as_ref().is_ok_and(|f| f.ruled);
                let overlap_warning = filled.as_ref().ok().and_then(|f| f.warning.clone());
                let of_board = |this: &Self| this.sheets.get(&EditorMode::Pcb).map(|s| (s.doc.handle(), s.doc.revision()));
                let current = of_board(this).is_some_and(|(id, now)| this.group.poured.borrow().get(&id) == Some(&Some(now)));
                // The engine pours to the end. What was cancelled meanwhile is not used.
                let job = this.fill_job.take();
                let result = if job.as_ref().is_none_or(Job::keep) { filled } else { Err("Filling the zones was cancelled".into()) }.and_then(|filled| {
                    let open = this.sheets.get_mut(&EditorMode::Pcb).filter(|s| s.doc.path() == path);
                    let sheet = open.ok_or("The board was closed while its zones were being filled")?;
                    may(sheet, &actor)?;
                    let (joins, around) = after.as_ref().map_or((None, false), |a| (a.joins.clone(), a.around.is_some()));
                    onto_step(&mut sheet.doc, joins, |doc| if around { doc.finish_around(actor.as_deref(), filled) } else { doc.finish_fill_first(actor.as_deref(), filled) })
                });
                // Someone was quicker. Pour what the board is now (preserving original UUID set).
                let stale = result.as_ref().is_err_and(|e| e == FILL_STALE);
                // Something was undone since the edit that this fill was for. A fill of what is there now would be a
                // new step, after which nothing could be redone.
                let undone = stale && after.as_ref().is_some_and(|a| {
                    let open = this.sheets.get(&EditorMode::Pcb).filter(|s| s.doc.path() == path);
                    open.is_some_and(|s| a.undone_since(s.doc.history().at(true)))
                });
                if undone {
                    this.filling = false;
                    this.message = Some("Undone while the zones were being filled, so they were not. Press B to fill them".into());
                    this.sync();
                    return cx.notify();
                }
                if stale && tries < 3 {
                    job.iter().for_each(Job::again);
                    this.fill_job = job;
                    return this.fill_zones_scoped(actor, reply, only, after, tries + 1, cx);
                }
                this.filling = false;
                // Some zones of a board whose others were out of date leave those so.
                if result.is_ok() && (!scoped || current) && let Some((id, now)) = of_board(this) {
                    this.group.poured.borrow_mut().insert(id, Some(now));
                }
                let told = after.as_ref().and_then(|a| a.around.clone());
                // New stitching vias are in other zones now. These are poured in the same step.
                if let Some(sheet) = this.sheets.get_mut(&EditorMode::Pcb).filter(|_| result.is_ok() && told.is_none()) {
                    let rest = sheet.doc.take_repour();
                    if !rest.is_empty() {
                        let (joins, redo) = (sheet.doc.history().last_group(), sheet.doc.history().at(true));
                        let around = Some(Self::fill_completion_warning(scoped, ruled, overlap_warning.as_deref()));
                        let shown = this.refresh(EditorMode::Pcb);
                        this.say(shown);
                        return this.fill_zones_scoped(actor, reply, Some(rest), Some(AfterEdit { joins, redo, around }), 0, cx);
                    }
                }
                let result = result.and_then(|made| {
                    let who = actor.as_deref().unwrap_or(HUMAN_ACTOR_ID);
                    if let Some(sheet) = this.sheets.get_mut(&EditorMode::Pcb) {
                        sheet.shared.record(who, "fill_zones", made.clone());
                    }
                    this.refresh(EditorMode::Pcb)?;
                    Ok(made)
                });
                let clean_ok = ruled && overlap_warning.is_none() && told.is_none();
                let warning = told.unwrap_or_else(|| Self::fill_completion_warning(scoped, ruled, overlap_warning.as_deref()));
                match (reply, result) {
                    (Some(reply), Ok(ids)) => {
                        let uuids = this.sheets.get(&EditorMode::Pcb).map(|s| s.uuids(&ids));
                        reply.reply_ok(json!({ "ids": ids, "uuids": uuids, "project_rules": ruled, "warning": warning }));
                    }
                    (Some(reply), Err(e)) => reply.reply_err(e),
                    (None, Err(e)) => {
                        this.message_ok = false;
                        this.message = Some(e);
                    }
                    (None, Ok(_)) if clean_ok => this.flash_ok(warning, cx),
                    (None, Ok(_)) => {
                        this.message_ok = false;
                        this.message = Some(warning);
                    }
                }
                this.sync();
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs KiCad's rules on a copy of the document, off the UI thread: it takes seconds.
    fn check(&mut self, mode: EditorMode, reply: Option<IpcEnvelope>, cx: &mut Context<Self>) {
        const CHECKING: &str = "Checking the design rules...";
        if self.checking {
            let e = if mode == EditorMode::Pcb { "DRC is already running" } else { "ERC is already running" };
            return match reply {
                Some(reply) => reply.reply_err(e),
                None => self.message = Some(e.into()),
            };
        }
        let taken = if mode == EditorMode::Schematic { self.take_in_sheets() } else { Ok(()) };
        let started = self
            .sheets
            .get_mut(&mode)
            .ok_or_else(|| format!("No {} is open", mode.label()))
            .and_then(|sheet| taken.map(|()| sheet))
            .and_then(|sheet| Ok((sheet.doc.start_check()?, sheet.doc.path().to_owned(), sheet.doc.handle())));
        let (check, path, handle) = match started {
            Ok(started) => started,
            Err(e) => {
                return match reply {
                    Some(reply) => reply.reply_err(e),
                    None => self.message = Some(e),
                };
            }
        };
        self.checking = true;
        self.message = Some(CHECKING.into());
        cx.notify();
        let frame = self.frame_at(&path, cx);
        let job = self.events.job(frame, if mode == EditorMode::Pcb { "Running DRC" } else { "Running ERC" }, true);
        let stop = job.stop();
        let task = cx.background_executor().spawn(async move { check.run_until(&stop) });
        cx.spawn(async move |this, cx| {
            let report = task.await;
            let _ = this.update(cx, |this, cx| {
                this.checking = false;
                if this.message.as_deref() == Some(CHECKING) {
                    this.message = None;
                }
                let result = if job.keep() { report } else { Err("The check was cancelled".into()) }.and_then(|report| {
                    let open = this.sheets.get(&mode).filter(|s| s.doc.handle() == handle && s.doc.path() == path);
                    let outdated = open.ok_or("The document was closed during the check")?.doc.outdates(&report);
                    let count = this.show_report(mode, &report, cx)?;
                    if outdated {
                        this.message = Some("The document changed during the check; run it again".into());
                    }
                    let found: Vec<_> = this
                        .ui
                        .erc_drc
                        .violations
                        .iter()
                        .map(|v| json!({ "message": v.message, "at": [v.x_mm, v.y_mm], "severity": format!("{:?}", v.severity) }))
                        .collect();
                    Ok(json!({ "count": count, "violations": found, "outdated": outdated }))
                });
                match (reply, result) {
                    (Some(reply), Ok(found)) => reply.reply_ok(found),
                    (Some(reply), Err(e)) => reply.reply_err(e),
                    (None, Err(e)) => this.message = Some(e),
                    (None, Ok(_)) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn marker_key(&self, mode: EditorMode) -> Option<MarkerKey> {
        let sheet = self.sheets.get(&mode)?;
        match mode {
            EditorMode::Pcb => Some(MarkerKey::Pcb(sheet.doc.handle())),
            EditorMode::Schematic => {
                let root = self.schematic_root_path().unwrap_or_else(|| sheet.doc.path().to_path_buf());
                let canon = root.canonicalize().unwrap_or(root);
                Some(MarkerKey::Schematic(canon))
            }
            _ => None,
        }
    }
    fn host_marker_key(&self, mode: EditorMode) -> Option<HostMarkerKey> {
        let sheet = self.sheets.get(&mode)?;
        match mode {
            EditorMode::Pcb => {
                let p = sheet.doc.path().to_path_buf();
                Some(HostMarkerKey::Pcb(p.canonicalize().unwrap_or(p)))
            }
            EditorMode::Schematic => {
                let root = self.schematic_root_path().unwrap_or_else(|| sheet.doc.path().to_path_buf());
                let canon = root.canonicalize().unwrap_or(root);
                Some(HostMarkerKey::Schematic(canon))
            }
            _ => None,
        }
    }
    fn open_host_marker_keys(&self) -> Vec<HostMarkerKey> {
        let mut keys = Vec::new();
        if let Some(sheet) = self.sheets.get(&EditorMode::Pcb) {
            let p = sheet.doc.path().to_path_buf();
            keys.push(HostMarkerKey::Pcb(p.canonicalize().unwrap_or(p)));
        }
        let open_tabs = self.tabs.schematic_tabs();
        let open_sch: Vec<(&Path, Option<&str>)> = if !open_tabs.is_empty() {
            open_tabs
        } else {
            self.sheets
                .get(&EditorMode::Schematic)
                .into_iter()
                .map(|s| {
                    let inst = (!self.hierarchy.active_path.is_empty())
                        .then_some(self.hierarchy.active_path.as_str());
                    (s.doc.path(), inst)
                })
                .chain(self.parked_schematics.values().map(|s| (s.doc.path(), None)))
                .collect()
        };
        for (p, inst) in open_sch {
            let mut matched = false;
            for tree in self.hierarchy.trees() {
                if schematic_tab_in_tree(tree, p, inst) {
                    let root = tree.root_file.canonicalize().unwrap_or_else(|_| tree.root_file.clone());
                    keys.push(HostMarkerKey::Schematic(root));
                    matched = true;
                }
            }
            if !matched {
                let root = self.schematic_root_path().unwrap_or_else(|| p.to_path_buf());
                keys.push(HostMarkerKey::Schematic(root.canonicalize().unwrap_or(root)));
            }
        }
        keys
    }
    fn forget_host_markers_for(&mut self, mode: EditorMode, path: &Path, cx: &mut Context<Self>) {
        let mut keys = Vec::new();
        match mode {
            EditorMode::Pcb => {
                keys.push(HostMarkerKey::Pcb(path.canonicalize().unwrap_or_else(|_| path.to_path_buf())));
            }
            EditorMode::Schematic => {
                for tree in self.hierarchy.trees() {
                    if is_file(&tree.root_file, path) || !tree.find_by_file(path).is_empty() {
                        let root = tree.root_file.canonicalize().unwrap_or_else(|_| tree.root_file.clone());
                        keys.push(HostMarkerKey::Schematic(root));
                    }
                }
                keys.push(HostMarkerKey::Schematic(path.canonicalize().unwrap_or_else(|_| path.to_path_buf())));
            }
            _ => return,
        }
        if self.group.main.entity_id() == self.id() {
            for key in keys {
                self.host_markers.remove(&key);
            }
        } else {
            let main = self.group.main.clone();
            cx.defer(move |cx| {
                let _ = main.update(cx, |m, _| {
                    for key in keys {
                        m.host_markers.remove(&key);
                    }
                });
            });
        }
    }
    fn prune_closed_host_markers(&mut self, cx: &App) {
        if self.host_markers.is_empty() {
            return;
        }
        let mut live: HashSet<HostMarkerKey> = self.open_host_marker_keys().into_iter().collect();
        for peer in self.other_panes() {
            live.extend(peer.read(cx).open_host_marker_keys());
        }
        prune_host_markers(&mut self.host_markers, &live);
    }
    fn active_kicad_sheet_path(&self) -> (String, String) {
        let Some(tree) = self.hierarchy.tree.as_ref() else {
            return (String::new(), String::new());
        };
        let active = tree
            .find_by_path(&self.hierarchy.active_path)
            .map(|n| tree.kicad_instance_path(n))
            .unwrap_or_else(|| format!("/{}", tree.root_uuid));
        (active, tree.root_uuid.clone())
    }
    fn sync_host_markers_overlay(
        &mut self,
        map: &HashMap<HostMarkerKey, std::collections::BTreeMap<String, Vec<HostMarkerEntry>>>,
    ) {
        let (active_kicad, root_uuid) = self.active_kicad_sheet_path();
        for mode in [EditorMode::Pcb, EditorMode::Schematic] {
            let key = self.host_marker_key(mode);
            let Some(sheet) = self.sheets.get_mut(&mode) else { continue };
            let mut overlay = Vec::new();
            if let Some(sets) = key.and_then(|k| map.get(&k)) {
                for markers in sets.values() {
                    for m in markers {
                        if mode == EditorMode::Schematic
                            && !host_sheet_matches(&m.sheet_path, &active_kicad, &root_uuid)
                        {
                            continue;
                        }
                        if let Some(color) = host_marker_color(m.severity) {
                            overlay.push(canvas::Marker { at: m.at_mm, color });
                        }
                    }
                }
            }
            sheet.scene.host_markers = overlay;
        }
    }
    pub(super) fn forget_markers_for(&mut self, mode: EditorMode, path: &Path, old_handle: Option<u64>, cx: &mut Context<Self>) {
        let mut keys = Vec::new();
        match mode {
            EditorMode::Pcb => {
                if let Some(handle) = old_handle.or_else(|| self.sheets.get(&EditorMode::Pcb).map(|s| s.doc.handle())) {
                    keys.push(MarkerKey::Pcb(handle));
                }
            }
            EditorMode::Schematic => {
                for tree in self.hierarchy.trees() {
                    if is_file(&tree.root_file, path) || !tree.find_by_file(path).is_empty() {
                        let root = tree.root_file.canonicalize().unwrap_or_else(|_| tree.root_file.clone());
                        keys.push(MarkerKey::Schematic(root));
                    }
                }
                let self_canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
                keys.push(MarkerKey::Schematic(self_canon));
            }
            _ => return,
        }
        if keys.is_empty() {
            return;
        }
        if self.group.main.entity_id() == self.id() {
            for key in keys {
                self.last_markers.remove(&key);
            }
            self.markers_gen = self.markers_gen.wrapping_add(1);
        } else {
            let main = self.group.main.clone();
            cx.defer(move |cx| {
                let _ = main.update(cx, |m, cx| {
                    for key in keys {
                        m.last_markers.remove(&key);
                    }
                    m.markers_gen = m.markers_gen.wrapping_add(1);
                    cx.notify();
                });
            });
        }
    }
    fn show_report(&mut self, mode: EditorMode, report: &Report, cx: &mut Context<Self>) -> Result<usize, String> {
        let kind = check_kind(mode).ok_or("Only schematics and boards are checked")?;
        let sheet = self.sheets.get_mut(&mode).ok_or_else(|| format!("No {} is open", mode.label()))?;
        let found = sheet.doc.markers(report)?;
        let excluded = sheet.doc.excluded_markers(report)?;
        sheet.custom_markers = false;
        let mut stored = report.embed_markers();
        stamp_marker_ids(&mut stored);
        let sch_context = if mode == EditorMode::Schematic {
            let (active_kicad, root_uuid) = self.active_kicad_sheet_path();
            let root_path = self.schematic_root_path();
            if let Some(sheet) = self.sheets.get_mut(&mode) {
                sheet.scene.markers = erc_canvas_markers(&stored, &active_kicad, &root_uuid, self.erc_vis);
            }
            Some((root_path, active_kicad, root_uuid))
        } else {
            if let Some(sheet) = self.sheets.get_mut(&mode) {
                sheet.scene.markers = found
                    .iter()
                    .filter(|m| m.sheet.is_none())
                    .map(|m| canvas::Marker { at: m.at, color: if m.severity == "error" { 0xff5c5cff } else { 0xf2b84bff } })
                    .collect();
            }
            None
        };
        let sheet = self.sheets.get_mut(&mode).ok_or_else(|| format!("No {} is open", mode.label()))?;
        let doc_handle = sheet.doc.handle();
        let count = found.len();
        let outdated = sheet.doc.outdates(report);
        self.ui.show_check(kind);
        let checked_doc = if mode == EditorMode::Schematic {
            sch_context
                .as_ref()
                .and_then(|(rp, _, _)| rp.clone())
                .unwrap_or_else(|| sheet.doc.path().to_path_buf())
        } else {
            sheet.doc.path().to_path_buf()
        };
        self.ui.erc_drc.checked = Some(report.revision);
        self.erc_drc_checked_doc = Some(checked_doc);
        self.ui.erc_drc.checked_deps = report.consumed_deps.clone();
        self.ui.erc_drc.outdated = outdated;
        (self.ui.erc_drc.apart, self.ui.erc_drc.apart_at) = (outdated, None);
        self.ui.erc_drc.selected_id = None;
        let stored_ordered: Vec<&Value> = stored
            .iter()
            .filter(|m| !m["excluded"].as_bool().unwrap_or(false))
            .chain(stored.iter().filter(|m| m["excluded"].as_bool().unwrap_or(false)))
            .collect();
        self.erc_drc_targets.clear();
        let mut next_targets = HashMap::new();
        self.ui.erc_drc.violations = found
            .into_iter()
            .chain(excluded)
            .enumerate()
            .map(|(i, m)| {
                let id = i as u64;
                let meta = stored_ordered.get(i).copied();
                let code = meta
                    .and_then(|v| v["type"].as_str())
                    .unwrap_or("")
                    .to_owned();
                let layer = meta
                    .and_then(|v| v["layer"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let marker_id = meta
                    .and_then(|v| v["id"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let item_uuids = meta
                    .and_then(|v| v["items"].as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|u| u.as_str().filter(|s| !s.is_empty()).map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let pos_nm = meta
                    .and_then(|v| v.get("marker_pos_nm")?.as_array())
                    .and_then(|arr| Some([arr.first()?.as_i64()?, arr.get(1)?.as_i64()?]));
                let canonical_layer = meta
                    .and_then(|v| v["canonical_layer"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let layer_unresolvable = meta
                    .and_then(|v| v["layer_unresolvable"].as_bool())
                    .unwrap_or(false);
                let items_missing_from_board = meta
                    .and_then(|v| v["items_missing_from_board"].as_bool())
                    .unwrap_or(false);
                let sheet_path = meta
                    .and_then(|v| v["sheet_path"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                next_targets.insert(
                    id,
                    ExclusionTarget {
                        code: code.clone(),
                        message: m.message.clone(),
                        marker_id,
                        item_uuids,
                        pos_nm,
                        canonical_layer,
                        layer_unresolvable,
                        items_missing_from_board,
                        sheet_path,
                    },
                );
                ui::ViolationEntry {
                    id,
                    severity: match m.severity.as_str() {
                        "error" => ui::ViolationSeverity::Error,
                        "unconnected" => ui::ViolationSeverity::Unconnected,
                        "excluded" => ui::ViolationSeverity::Excluded,
                        _ => ui::ViolationSeverity::Warning,
                    },
                    code,
                    message: m.message,
                    x_mm: m.at[0],
                    y_mm: m.at[1],
                    layer,
                    sheet: m.sheet,
                }
            })
            .collect();
        self.erc_drc_targets = next_targets;
        self.ui.show_erc_drc = true;
        let stamped_gen = if let Some(key) = self.marker_key(mode) {
            if self.group.main.entity_id() == self.id() {
                self.last_markers.insert(key, stored);
                self.markers_gen = self.markers_gen.wrapping_add(1);
                self.markers_gen
            } else {
                let cur_gen = self.group.main.upgrade().map_or(self.markers_gen, |m| m.read(cx).markers_gen);
                let main = self.group.main.clone();
                cx.defer(move |cx| {
                    let _ = main.update(cx, |m, cx| {
                        m.last_markers.insert(key, stored);
                        m.markers_gen = m.markers_gen.wrapping_add(1);
                        cx.notify();
                    });
                });
                cur_gen
            }
        } else {
            self.group.main.upgrade().map_or(self.markers_gen, |m| m.read(cx).markers_gen)
        };
        if let Some((root_path, active_kicad, root_uuid)) = sch_context
            && let Some(sheet) = self.sheets.get_mut(&EditorMode::Schematic)
        {
            sheet.erc_stamp = Some(ErcCanvasStamp {
                markers_gen: stamped_gen,
                doc_handle,
                root_path,
                active_kicad,
                root_uuid,
                vis: self.erc_vis,
            });
        }
        Ok(count)
    }

    /// Rebuild schematic canvas ERC markers from `last_markers` only when `ErcCanvasStamp` changes,
    /// clearing non-custom overlays on cache miss and preserving custom markers installed via `MarkersSet`.
    fn refresh_erc_canvas_markers(&mut self, cx: &Context<Self>) {
        if self.mode() != EditorMode::Schematic {
            return;
        }
        let Some((custom_markers, doc_handle, cached_stamp)) = self
            .sheets
            .get(&EditorMode::Schematic)
            .map(|s| (s.custom_markers, s.doc.handle(), s.erc_stamp.clone()))
        else {
            return;
        };
        if custom_markers {
            return;
        }
        let main = (self.group.main.entity_id() != self.id()).then(|| self.group.main.upgrade()).flatten();
        let markers_gen = main.as_ref().map_or(self.markers_gen, |m| m.read(cx).markers_gen);
        let root_path = self.schematic_root_path();
        let (active_kicad, root_uuid) = self.active_kicad_sheet_path();
        let stamp = ErcCanvasStamp { markers_gen, doc_handle, root_path, active_kicad, root_uuid, vis: self.erc_vis };
        if cached_stamp.as_ref() == Some(&stamp) {
            return;
        }
        let rebuilt = self.marker_key(EditorMode::Schematic).and_then(|key| {
            let drc_map = main.as_ref().map_or(&self.last_markers, |m| &m.read(cx).last_markers);
            drc_map.get(&key).map(|ms| erc_canvas_markers(ms, &stamp.active_kicad, &stamp.root_uuid, stamp.vis))
        });
        if let Some(sheet) = self.sheets.get_mut(&EditorMode::Schematic) {
            sync_erc_canvas_markers(&mut sheet.scene.markers, sheet.custom_markers, &mut sheet.erc_stamp, stamp, || {
                rebuilt
            });
        }
    }

    fn resolve_host_markers(&mut self, mode: EditorMode, set: &str, raw_markers: &[Value]) -> Vec<HostMarkerEntry> {
        let mut resolved = Vec::new();
        let sch_sheets = if mode == EditorMode::Schematic {
            self.sheets_now().ok().unwrap_or_default()
        } else {
            Vec::new()
        };
        let (active_kicad, _) = self.active_kicad_sheet_path();
        let tree_copies: Vec<(String, &super::sexpr::Sexpr)> = if mode == EditorMode::Schematic {
            self.hierarchy
                .tree
                .as_ref()
                .map(|tree| {
                    tree.nodes
                        .iter()
                        .filter_map(|n| {
                            let (_, sexpr) = sch_sheets.iter().find(|s| s.0 == n.file)?;
                            Some((tree.kicad_instance_path(n), sexpr))
                        })
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        for m in raw_markers {
            let id = m["id"].as_str().unwrap_or_default().to_owned();
            let title = m["title"].as_str().unwrap_or_default().to_owned();
            let detail = m["detail"].as_str().unwrap_or_default().to_owned();
            let severity = m["severity"].as_u64().unwrap_or(0).min(2) as u8;
            let has_at_nm = m["has_at_nm"].as_bool().unwrap_or(false);
            let mut sheet_path = m["sheet_path"].as_str().unwrap_or_default().to_owned();
            let layer = m["layer"].as_str().unwrap_or_default().to_owned();
            let items: Vec<String> = m["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();

            let mut item_bounds: Option<canvas::Rect> = None;
            let merge = |acc: &mut Option<canvas::Rect>, r: canvas::Rect| {
                *acc = Some(match *acc {
                    Some(prev) => shared::union(prev, r),
                    None => r,
                });
            };
            if mode == EditorMode::Pcb {
                if !has_at_nm && !items.is_empty() && let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) {
                    let mut ids = Vec::new();
                    for uuid in &items {
                        if let Ok(item_id) = sheet.doc.find(uuid)
                            && sheet.doc.uuid(item_id).is_ok_and(|u| u.eq_ignore_ascii_case(uuid))
                        {
                            ids.push(item_id);
                        } else if !uuid.contains('.') && let Ok(child) = sheet.doc.child(uuid) {
                            merge(&mut item_bounds, child.bounds);
                        }
                    }
                    if let Some(b) = sheet.scene.bounds_of(&ids) {
                        merge(&mut item_bounds, b);
                    }
                }
            } else if !items.is_empty() && (!has_at_nm || sheet_path.is_empty()) {
                // Use the currently loaded schematic sheet only for exact rendered geometry;
                // sheet_path inference follows item order then hierarchy order (`api_handler_sch.cpp:3480–3495`).
                let mut found_here = false;
                if !has_at_nm && let Some(sheet) = self.sheets.get_mut(&EditorMode::Schematic) {
                    let mut ids = Vec::new();
                    for uuid in &items {
                        if let Ok(item_id) = sheet.doc.find(uuid)
                            && sheet.doc.uuid(item_id).is_ok_and(|u| u.eq_ignore_ascii_case(uuid))
                        {
                            ids.push(item_id);
                            found_here = true;
                        } else if !uuid.contains('.') && let Ok(child) = sheet.doc.child(uuid) {
                            merge(&mut item_bounds, child.bounds);
                            found_here = true;
                        }
                    }
                    if let Some(b) = sheet.scene.bounds_of(&ids) {
                        merge(&mut item_bounds, b);
                    }
                }
                if sheet_path.is_empty() {
                    if let Some(inferred) = infer_schematic_sheet_path(&items, &tree_copies) {
                        sheet_path = inferred;
                    } else if tree_copies.is_empty() && found_here && !active_kicad.is_empty() {
                        sheet_path = active_kicad.clone();
                    }
                }
                if !has_at_nm {
                    for uuid in &items {
                        for (copy_path, sexpr) in &tree_copies {
                            if let Some(b) = sexpr_item_bounds(sexpr, uuid) {
                                if copy_path != &active_kicad || item_bounds.is_none() {
                                    merge(&mut item_bounds, b);
                                }
                            }
                        }
                    }
                }
            }

            let (at_nm, at_mm) = if has_at_nm {
                let x_nm = m["x_nm"].as_i64().unwrap_or(0);
                let y_nm = m["y_nm"].as_i64().unwrap_or(0);
                normalize_host_marker_nm(mode, x_nm, y_nm)
            } else if let Some([x0, y0, x1, y1]) = item_bounds {
                let cx = (x0 + x1) * 0.5;
                let cy = (y0 + y1) * 0.5;
                normalize_host_marker_nm(mode, (cx * 1e6).round() as i64, (cy * 1e6).round() as i64)
            } else {
                // Nowhere to draw it (matches KiCad `api_handler_pcb.cpp:3733` / `api_handler_sch.cpp:3506`).
                continue;
            };

            resolved.push(HostMarkerEntry {
                set: set.to_owned(),
                id,
                title,
                detail,
                severity,
                at_nm,
                at_mm,
                items,
                sheet_path,
                layer,
            });
        }
        resolved
    }

    fn apply_host_markers_store(
        &mut self,
        host_key: HostMarkerKey,
        set: String,
        entries: Vec<HostMarkerEntry>,
        cx: &mut Context<Self>,
    ) -> usize {
        let count = entries.len();
        if entries.is_empty() {
            if let Some(sets) = self.host_markers.get_mut(&host_key) {
                sets.remove(&set);
                if sets.is_empty() {
                    self.host_markers.remove(&host_key);
                }
            }
        } else {
            self.host_markers.entry(host_key).or_default().insert(set, entries);
        }
        let snapshot = self.host_markers.clone();
        self.sync_host_markers_overlay(&snapshot);
        cx.notify();
        let peers = self.other_panes();
        if !peers.is_empty() {
            cx.defer(move |cx| {
                for peer in peers {
                    peer.update(cx, |p, cx| {
                        p.sync_host_markers_overlay(&snapshot);
                        cx.notify();
                    });
                }
            });
        }
        count
    }

    fn route_set_host_markers(&mut self, request: IpcEnvelope, window: &mut Window, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let kind = params["kind"].as_u64().unwrap_or(0) as u8;
        let mode = match kind {
            1 => EditorMode::Pcb,
            2 => EditorMode::Schematic,
            _ => return request.reply_ok(json!({"status": 5, "error": ""})),
        };
        let set = params["set"].as_str().unwrap_or_default().to_owned();
        let raw_markers = params["markers"].as_array().cloned().unwrap_or_default();
        match self.pane_with(mode, cx) {
            None => request.reply_ok(json!({"status": 5, "error": ""})),
            Some(None) => {
                let Some(host_key) = self.host_marker_key(mode) else {
                    return request.reply_ok(json!({"status": 5, "error": ""}));
                };
                let entries = self.resolve_host_markers(mode, &set, &raw_markers);
                if self.group.main.entity_id() == self.id() {
                    let count = self.apply_host_markers_store(host_key, set, entries, cx);
                    request.reply_ok(json!({"status": 0, "count": count}));
                } else {
                    let main = self.group.main.clone();
                    window.defer(cx, move |_, cx| {
                        let count = main
                            .upgrade()
                            .map(|m| m.update(cx, |m, cx| m.apply_host_markers_store(host_key, set, entries, cx)))
                            .unwrap_or(0);
                        request.reply_ok(json!({"status": 0, "count": count}));
                    });
                }
            }
            Some(Some(peer)) => {
                let main = self.group.main.clone();
                window.defer(cx, move |_, cx| {
                    let resolved = peer.update(cx, |p, _| {
                        let host_key = p.host_marker_key(mode)?;
                        let entries = p.resolve_host_markers(mode, &set, &raw_markers);
                        Some((host_key, entries))
                    });
                    let Some((host_key, entries)) = resolved else {
                        return request.reply_ok(json!({"status": 5, "error": ""}));
                    };
                    let count = main
                        .upgrade()
                        .map(|m| m.update(cx, |m, cx| m.apply_host_markers_store(host_key, set, entries, cx)))
                        .unwrap_or(0);
                    request.reply_ok(json!({"status": 0, "count": count}));
                });
            }
        }
    }

    fn route_markers(&mut self, request: IpcEnvelope, window: &mut Window, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let kind = params["kind"].as_u64().unwrap_or(0) as u8;
        let include_host = params["include_host"].as_bool().unwrap_or(false);
        let mode = match kind {
            1 => EditorMode::Pcb,
            2 => EditorMode::Schematic,
            _ => return request.reply_ok(json!({"status": 5, "error": ""})),
        };
        let (key, host_key) = match self.pane_with(mode, cx) {
            None => return request.reply_ok(json!({"status": 5, "error": ""})),
            Some(Some(peer)) => {
                let p = peer.read(cx);
                (p.marker_key(mode), p.host_marker_key(mode))
            }
            Some(None) => (self.marker_key(mode), self.host_marker_key(mode)),
        };
        let Some(key) = key else {
            return request.reply_ok(json!({"status": 5, "error": ""}));
        };
        let collect = move |m: &KicadBloodPane| {
            let mut markers = m.last_markers.get(&key).cloned().unwrap_or_default();
            if include_host && let Some(sets) = host_key.as_ref().and_then(|k| m.host_markers.get(k)) {
                for entries in sets.values() {
                    for entry in entries {
                        markers.push(entry.to_embed_json(mode));
                    }
                }
            }
            markers
        };
        if self.group.main.entity_id() == self.id() {
            let markers = collect(self);
            request.reply_ok(json!({"status": 0, "markers": markers}));
        } else {
            let main = self.group.main.clone();
            window.defer(cx, move |_, cx| {
                let markers = main.upgrade().map(|m| collect(m.read(cx))).unwrap_or_default();
                request.reply_ok(json!({"status": 0, "markers": markers}));
            });
        }
    }

    fn route_click_marker(&mut self, request: IpcEnvelope, window: &mut Window, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let kind = params["kind"].as_u64().unwrap_or(0) as u8;
        let mode = match kind {
            1 => EditorMode::Pcb,
            2 => EditorMode::Schematic,
            _ => return request.reply_ok(json!({"status": 5, "error": ""})),
        };
        match self.pane_with(mode, cx) {
            None => request.reply_ok(json!({"status": 5, "error": ""})),
            Some(None) => self.click_marker_local(request, mode, cx),
            Some(Some(peer)) => {
                window.defer(cx, move |_, cx| {
                    peer.update(cx, |p, cx| p.click_marker_local(request, mode, cx));
                });
            }
        }
    }

    fn click_marker_local(&mut self, request: IpcEnvelope, mode: EditorMode, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let simulator = std::mem::take(&mut self.spice_sim.is_open);
        let modal = self.overlaid();
        self.spice_sim.is_open = simulator;
        let at_work = self.plan_hand.is_some() && mode == EditorMode::Pcb
            || self.sheets.get(&mode).is_some_and(|s| s.tools.busy() || s.tools.turning().is_some() || s.sketching());
        if modal || at_work {
            return request.reply_ok(json!({"status": 7, "error": actions::OCCUPIED}));
        }
        let editor_name = if mode == EditorMode::Pcb {
            "the PCB editor"
        } else {
            "the schematic editor"
        };
        let zoom = params["zoom"].as_bool().unwrap_or(false);
        let has_host = params["has_host"].as_bool().unwrap_or(false);
        let host_set = params["host_set"].as_str().unwrap_or_default().to_owned();
        let host_id = params["host_id"].as_str().unwrap_or_default().to_owned();
        let marker_id = params["marker"].as_str().unwrap_or_default().to_owned();

        let main = (self.group.main.entity_id() != self.id())
            .then(|| self.group.main.upgrade())
            .flatten();

        // Nonempty `host.id` always takes precedence over `marker` with no fallback
        // (matching KiCad `api_handler_pcb.cpp:3821` / `api_handler_sch.cpp:3589`).
        if has_host && !host_id.is_empty() {
            let found = {
                let host_key = self.host_marker_key(mode);
                let host_map = main.as_ref().map_or(&self.host_markers, |m| &m.read(cx).host_markers);
                host_key
                    .as_ref()
                    .and_then(|k| host_map.get(k))
                    .and_then(|sets| find_host_marker(sets, &host_set, &host_id))
                    .cloned()
            };
            let Some(found) = found else {
                return request.reply_ok(json!({
                    "status": 3,
                    "error": format!("ClickMarker: no marker {host_set}/{host_id} in {editor_name}"),
                }));
            };
            if zoom && let Some(sheet) = self.sheets.get_mut(&mode) {
                let scale = sheet.view.camera().1;
                sheet.view.set_camera(found.at_mm, scale);
            }
            let path = self.sheets.get(&mode).map(|s| s.doc.path().to_path_buf());
            let frame = path.as_deref().and_then(|p| self.frame_at(p, cx));
            let seq = self.events.marker_clicked(frame.as_ref(), &host_set, &host_id, None);
            cx.notify();
            return request.reply_ok(json!({"status": 0, "event_seq": seq}));
        }

        let (active_kicad, root_uuid) = self.active_kicad_sheet_path();
        let found = {
            let marker_key = self.marker_key(mode);
            let drc_map = main.as_ref().map_or(&self.last_markers, |m| &m.read(cx).last_markers);
            marker_key
                .as_ref()
                .and_then(|k| drc_map.get(k))
                .and_then(|ms| find_drc_marker(ms, mode, &active_kicad, &root_uuid, &marker_id))
                .cloned()
        };
        let Some(found) = found else {
            return request.reply_ok(json!({
                "status": 3,
                "error": format!("ClickMarker: no marker {marker_id} in {editor_name}"),
            }));
        };

        let mut found = found;
        let mut sheet_hints: Vec<String> = Vec::new();
        let mut is_active_sheet = true;

        // For ERC markers: stay on the active instance if it displays the same shared `.kicad_sch`
        // screen file (`api_handler_sch.cpp:3617–3645`), otherwise switch sheets (even when
        // `zoom == false`, without bringing a hidden frame to the front). Propagate any load error
        // before mutating selection, camera, or emitting `ET_MARKER_CLICKED`.
        if mode == EditorMode::Schematic {
            let target_sp = found["sheet_path"].as_str().unwrap_or_default().to_owned();
            if !target_sp.is_empty() {
                let Some(resolved) = self
                    .hierarchy
                    .tree
                    .as_ref()
                    .and_then(|tree| resolve_erc_click_sheet(tree, &self.hierarchy.active_path, &target_sp))
                else {
                    return request.reply_ok(json!({
                        "status": 3,
                        "error": format!("ClickMarker: no marker {marker_id} in {editor_name}"),
                    }));
                };
                sheet_hints = resolved.sheet_hints;
                if let Some((file, inst)) = resolved.switch_to {
                    if let Err(why) = self.activate_schematic_sync(&file, Some(&inst)) {
                        return request.reply_ok(json!({"status": 9, "error": why}));
                    }
                    is_active_sheet = false;
                }
                found["sheet_path"] = Value::String(resolved.chosen_sheet_path);
            }
        }

        // Clear item selection (as KiCad's selection tool does when clicking a marker) and highlight
        // the matching violation row in the DRC/ERC panel if present.
        if let Some(sheet) = self.sheets.get_mut(&mode) {
            sheet.tools.choose(&[]);
            sheet.scene.selected.clear();
            sheet.children.clear();
            if zoom {
                let at_mm = [
                    found["x_nm"].as_i64().unwrap_or(0) as f64 / 1e6,
                    found["y_nm"].as_i64().unwrap_or(0) as f64 / 1e6,
                ];
                let scale = sheet.view.camera().1;
                sheet.view.set_camera(at_mm, scale);
            }
        }
        let msg = found["message"].as_str().unwrap_or_default();
        let fx = found["x_nm"].as_i64().unwrap_or(0) as f64 / 1e6;
        let fy = found["y_nm"].as_i64().unwrap_or(0) as f64 / 1e6;
        if let Some(id) = select_panel_violation(
            &self.ui.erc_drc.violations,
            msg,
            fx,
            fy,
            &sheet_hints,
            is_active_sheet,
        ) {
            self.ui.erc_drc.selected_id = Some(id);
        }

        let path = self.sheets.get(&mode).map(|s| s.doc.path().to_path_buf());
        let frame = path.as_deref().and_then(|p| self.frame_at(p, cx));
        let encoded = crate::nng::checks::encode_marker(&found);
        let seq = self.events.marker_clicked(frame.as_ref(), "", "", Some(&encoded));
        cx.notify();
        request.reply_ok(json!({"status": 0, "event_seq": seq}));
    }

    fn route_checks(&mut self, request: IpcEnvelope, window: &mut Window, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let kind = params["kind"].as_u64().unwrap_or(0) as u8;
        let refill_zones = params["refill_zones"].as_bool().unwrap_or(false);
        let parity = params["parity"].as_bool().unwrap_or(false);
        let min_canvas_idle_ms = params["min_canvas_idle_ms"].as_u64().unwrap_or(0);
        let mode = match kind {
            1 => EditorMode::Pcb,
            2 => EditorMode::Schematic,
            _ => return request.reply_ok(json!({"status": 3, "error": "RunChecks requires frame kind FK_PCB (1) or FK_SCH (2)"})),
        };
        match self.pane_with(mode, cx) {
            None => request.reply_ok(json!({"status": 3, "error": format!("No {} is open", mode.label())})),
            Some(Some(peer)) => {
                window.defer(cx, move |_, cx| {
                    peer.update(cx, |p, cx| p.run_checks(request, mode, kind, refill_zones, parity, min_canvas_idle_ms, cx))
                });
            }
            Some(None) => self.run_checks(request, mode, kind, refill_zones, parity, min_canvas_idle_ms, cx),
        }
    }

    /// KiCad's `RunChecks`: returns a `progress_id` at once, emits `ET_PROGRESS` (cancellable via
    /// `CancelProgress`), and finishes with `ET_CHECKS_DONE`.
    fn run_checks(
        &mut self,
        request: IpcEnvelope,
        mode: EditorMode,
        kind: u8,
        refill_zones: bool,
        parity: bool,
        min_canvas_idle_ms: u64,
        cx: &mut Context<Self>,
    ) {
        const CHECKING: &str = "Checking the design rules...";
        if self.overlaid() {
            return request.reply_ok(json!({"status": 7, "error": "a dialog or prompt is open"}));
        }
        if min_canvas_idle_ms > 0 {
            let inputs = self.events.active_inputs();
            let mut sch_busy = self
                .sheets
                .get(&EditorMode::Schematic)
                .is_some_and(|s| s.tools.busy() || s.tools.turning().is_some());
            for peer in self.other_panes() {
                let p = peer.read(cx);
                if p.sheets
                    .get(&EditorMode::Schematic)
                    .is_some_and(|s| s.tools.busy() || s.tools.turning().is_some())
                {
                    sch_busy = true;
                }
            }
            if let Some(why) = canvas_in_use(&inputs, Instant::now(), min_canvas_idle_ms) {
                return request.reply_ok(json!({"status": 7, "error": why}));
            }
            if mode == EditorMode::Pcb && parity && sch_busy {
                return request.reply_ok(json!({"status": 7, "error": "a tool is active in the schematic editor"}));
            }
        }
        if self.loading.is_some() {
            return request.reply_ok(json!({"status": 7, "error": "a document is loading"}));
        }
        if self.checking {
            let why = if mode == EditorMode::Pcb { "DRC is already running" } else { "ERC is already running" };
            return request.reply_ok(json!({"status": 7, "error": why}));
        }
        if self.filling || self.plan_hand.is_some() || !self.transactions.is_empty() {
            return request.reply_ok(json!({"status": 7, "error": "another task is already running"}));
        }
        let Some(sheet) = self.sheets.get_mut(&mode) else {
            return request.reply_ok(json!({"status": 3, "error": format!("No {} is open", mode.label())}));
        };
        if sheet.tools.busy() || sheet.tools.turning().is_some() || sheet.sketching() {
            let why = if mode == EditorMode::Pcb {
                "a tool is active in the PCB editor"
            } else {
                "a tool is active in the schematic editor"
            };
            return request.reply_ok(json!({"status": 7, "error": why}));
        }
        // The check of a board alone reads no sheets.
        if (mode == EditorMode::Schematic || parity) && let Err(why) = self.take_in_sheets() {
            return request.reply_ok(json!({"status": 7, "error": why}));
        }
        let Some(sheet) = self.sheets.get_mut(&mode) else {
            return request.reply_ok(json!({"status": 3, "error": format!("No {} is open", mode.label())}));
        };
        let path = sheet.doc.path().to_owned();
        let handle = sheet.doc.handle();
        let initial_modified = sheet.doc.dirty();
        let initial = if mode == EditorMode::Pcb && refill_zones {
            sheet.doc.start_fill().map(Err)
        } else {
            sheet.doc.start_check().and_then(|c| c.with_parity(parity)).map(Ok)
        };
        let initial = match initial {
            Ok(work) => work,
            Err(e) => return request.reply_ok(json!({"status": 9, "error": e})),
        };
        let frame = self.frame_at(&path, cx);
        let title = if mode == EditorMode::Pcb { "Running DRC" } else { "Running ERC" };
        let job = self.events.job(frame.clone(), title, true);
        let progress_id = job.id();
        let stop = job.stop();
        self.checking = true;
        self.message = Some(CHECKING.into());
        request.reply_ok(json!({"status": 0, "progress_id": progress_id}));
        cx.notify();

        let finish_path = path.clone();
        let finish = move |this: &mut Self,
                           job: Job,
                           result: Result<crate::engine::Report, String>,
                           cx: &mut Context<Self>| {
            this.checking = false;
            if this.message.as_deref() == Some(CHECKING) {
                this.message = None;
            }
            let kept = job.keep();
            let document_modified = this
                .sheets
                .get_mut(&mode)
                .filter(|s| s.doc.handle() == handle)
                .map_or(initial_modified, |s| s.doc.dirty());
            let mut summary = crate::nng::events::Checks {
                kind,
                cancelled: !kept,
                progress_id,
                document_modified,
                ..Default::default()
            };
            if kept {
                let applied = result.and_then(|report| {
                    let open = this.sheets.get(&mode).filter(|s| s.doc.handle() == handle && s.doc.path() == finish_path);
                    let outdated = open.ok_or("The document was closed during the check")?.doc.outdates(&report);
                    this.show_report(mode, &report, cx)?;
                    if outdated {
                        this.message = Some("The document changed during the check; run it again".into());
                    }
                    Ok(())
                });
                match applied {
                    Ok(()) => {
                        for v in &this.ui.erc_drc.violations {
                            match v.severity {
                                ui::ViolationSeverity::Error => summary.errors += 1,
                                ui::ViolationSeverity::Warning => summary.warnings += 1,
                                ui::ViolationSeverity::Unconnected => summary.unconnected += 1,
                                ui::ViolationSeverity::Excluded => summary.exclusions += 1,
                            }
                        }
                    }
                    Err(e) => {
                        this.message = Some(e.clone());
                        summary.error = e;
                    }
                }
            }
            // Drop job first so ET_PROGRESS(done=true) precedes ET_CHECKS_DONE.
            drop(job);
            this.events.checks_done(frame.as_ref(), &summary);
            cx.notify();
        };

        cx.spawn(async move |this, cx| {
            let check = match initial {
                Ok(check) => Ok(check),
                Err(fill) => {
                    job.update(-1., "Refilling all zones...");
                    let filled = cx.background_executor().spawn(async move { fill.run() }).await;
                    let mut next = Err("The editor closed during the check".to_string());
                    let _ = this.update(cx, |this, cx| {
                        if stop.asked() {
                            next = Err(crate::nng::progress::STOPPED.into());
                            return;
                        }
                        next = filled.and_then(|filled| {
                            let sheet = this
                                .sheets
                                .get_mut(&EditorMode::Pcb)
                                .filter(|s| s.doc.handle() == handle && s.doc.path() == path)
                                .ok_or("The board was closed while its zones were being filled")?;
                            let made = sheet.doc.finish_fill(None, filled)?;
                            sheet.shared.record(HUMAN_ACTOR_ID, "fill_zones", made);
                            this.refresh(EditorMode::Pcb)?;
                            this.sync();
                            this.sheets
                                .get_mut(&EditorMode::Pcb)
                                .filter(|s| s.doc.handle() == handle && s.doc.path() == path)
                                .ok_or("The board was closed during the check")?
                                .doc
                                .start_check()
                                .and_then(|c| c.with_parity(parity))
                        });
                        cx.notify();
                    });
                    next
                }
            };
            let report = match check {
                Ok(check) => cx.background_executor().spawn(async move { check.run_until(&stop) }).await,
                Err(e) => Err(e),
            };
            let _ = this.update(cx, |this, cx| finish(this, job, report, cx));
        })
        .detach();
    }

    /// Runs the Blood command-line exporter on the saved file.
    fn export(&mut self, format: ui::ExportFormat, dir: PathBuf, reply: Option<IpcEnvelope>, cx: &mut Context<Self>) {
        use ui::ExportFormat::*;
        let mode = match format {
            // The exporter reads one schematic file, so only the board has every sheet's parts.
            BomCsv if !self.sheets.contains_key(&EditorMode::Pcb) => EditorMode::Schematic,
            SchNetlist => EditorMode::Schematic,
            Pdf | Svg | Dxf if self.mode() == EditorMode::Schematic => EditorMode::Schematic,
            _ => EditorMode::Pcb,
        };
        let started = (|| {
            let root_sch = if mode == EditorMode::Schematic {
                self.schematic_root_path()
            } else {
                None
            };
            let hierarchy_files: Vec<PathBuf> = if mode == EditorMode::Schematic {
                self.hierarchy
                    .tree
                    .as_ref()
                    .map(|t| t.nodes.iter().map(|n| n.file.clone()).collect())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let sheet = self.sheets.get_mut(&mode).ok_or_else(|| format!("No {} is open", mode.label()))?;
            if sheet.doc.unsaved_now() {
                return Err("Save before exporting".to_string());
            }
            let layers = fabrication_layers(sheet.layers.iter().map(|l| (l.name.as_str(), l.copper)));
            let path = if mode == EditorMode::Schematic {
                root_sch.unwrap_or_else(|| sheet.doc.path().to_owned())
            } else {
                sheet.doc.path().to_owned()
            };
            if mode == EditorMode::Schematic {
                let text = schematic_text(&path)?;
                let (target_set, has_subsheets) = sheets_now_in(&path, Some((&path, &text)), &hierarchy_files);
                if let Some(names) = unsaved_names(&target_set)? {
                    return Err(format!("Save the schematic before exporting. Unsaved: {names}"));
                }
                if !matches!(format, Dxf | SchNetlist) && has_subsheets {
                    return Err("Open the board too: the schematic export would leave out the sub-sheets".into());
                }
            }
            let rel_dir = if dir.as_os_str().is_empty() {
                PathBuf::from(format.default_subdir())
            } else {
                dir
            };
            let dir = path.parent().unwrap_or(Path::new(".")).join(rel_dir);
            let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let domain = if mode == EditorMode::Pcb { "pcb" } else { "sch" };
            let (verb, out, is_dir_output) = export_output_target(format, domain, &stem, &dir);
            Ok((path, dir, out, domain, verb, layers, is_dir_output))
        })();
        let (path, dir, out, domain, verb, layers, is_dir_output) = match started {
            Ok(v) => v,
            Err(e) => {
                self.ui.export_dialog.last_status = Some(e.clone());
                if let Some(reply) = reply {
                    reply.reply_err(e);
                }
                return cx.notify();
            }
        };
        self.ui.export_dialog.busy = true;
        self.ui.export_dialog.last_status = None;
        let made = out.clone();
        let shown = self.sheets.get(&if domain == "pcb" { EditorMode::Pcb } else { EditorMode::Schematic }).map(|s| s.doc.path().to_owned());
        let frame = shown.and_then(|p| self.frame_at(&p, cx));
        let job = self.events.job(frame, &format!("Export {}", format.label()), true);
        let task = cx.background_executor().spawn(async move {
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            if verb == "render" {
                let parent = out.parent().unwrap_or(Path::new("."));
                let staging = tempfile::Builder::new()
                    .prefix(".kb-render-")
                    .tempdir_in(parent)
                    .map_err(|e| format!("Cannot create render staging dir: {e}"))?;
                let staged = staging.path().join("sexy.png");
                let sexy_err = match viewer3d::Board3dSummary::from_kicad_pcb(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|board| {
                        viewer3d::Viewer3dView::new(board)
                            .capture_png(&staged, 1920, 1200)
                            .map_err(|e| e.to_string())
                    })
                    .and_then(|_| validate_and_persist_png(&staged, &out, 1920, 1200, &job))
                {
                    Ok(()) => return Ok(Vec::new()),
                    // The picture was good, and its place is not: another renderer would not help.
                    Err(e) if job.kept() => return Err(e),
                    Err(e) => e,
                };
                job.stop().check()?;
                let cli = crate::editors::multiboard::require_blood_cli().map_err(|e| {
                    format!("3D render failed (SexyRendr: {sexy_err}; {e})")
                })?;
                return run_blood_pcb_render(&cli, &path, &out, 1920, 1200, &job)
                    .map_err(|cli_err| {
                        if job.stop().asked() {
                            return cli_err;
                        }
                        format!("3D render failed (SexyRendr: {sexy_err}; software fallback: {cli_err})")
                    });
            }
            let cli = crate::editors::multiboard::require_blood_cli()?;
            let cli = std::path::absolute(&cli).unwrap_or(cli);
            let mut warnings = Vec::new();
            let mut export_to = |staged_out: &Path| {
                let mut cmd = std::process::Command::new(&cli);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x08000000);
                }
                let extra = export_cli_extra_args(domain, verb, &layers);
                cmd.args([domain, "export", verb, "-o"])
                    .arg(staged_out)
                    .args(extra)
                    .env("BLOOD_KICAD_NO_BRIDGE", "1");
                name_board(&mut cmd, format, &path);
                let run = run_until(&mut cmd, &cli, &job.stop())?;
                // The exporter reports a failure on stderr but can still exit 0, so ask for the output too.
                let said = String::from_utf8_lossy(&run.stderr);
                let written = export_written(staged_out, is_dir_output, format);
                if run.status.success() && !said.contains("exited with status") && written {
                    warnings = export_stderr_warnings(&said);
                    if format == SpecctraDsn {
                        let dsn = std::fs::read_to_string(staged_out)
                            .map_err(|e| format!("Specctra DSN read failed: {e}"))?;
                        let fixed = rewrite_specctra_dsn_header(&dsn, &out);
                        if fixed != dsn {
                            std::fs::write(staged_out, fixed)
                                .map_err(|e| format!("Specctra DSN rewrite failed: {e}"))?;
                        }
                        let stdout = String::from_utf8_lossy(&run.stdout);
                        warnings.extend(specctra_stdout_warnings(&stdout));
                    }
                    Ok(())
                } else {
                    Err(format!("{domain} export {verb} failed: {}", said.lines().next().unwrap_or("nothing was written")))
                }
            };
            let res = if verb == "idf" {
                idf::export(&out, |to| {
                    export_to(to)?;
                    if job.keep() { Ok(()) } else { Err(progress::STOPPED.into()) }
                })
            } else if is_dir_output {
                staged::export(&out, &job, export_to)
            } else {
                staged::export(&dir, &job, |to| export_to(&to.join(out.file_name().unwrap_or_default())))
            };
            res.map(|()| warnings)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.ui.export_dialog.busy = false;
                this.ui.export_dialog.last_status = Some(match &result {
                    Ok(warnings) => format_export_status(&made, warnings),
                    Err(e) => e.clone(),
                });
                cx.notify();
            });
            if let Some(reply) = reply {
                match result {
                    Ok(warnings) => reply.reply_ok(json!({ "path": made, "warnings": warnings })),
                    Err(e) => reply.reply_err(e),
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn start_import_netlist(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Import Netlist is only available in the PCB Editor.".into());
        }
        let expected_board = {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
            sheet.doc.turn()?;
            sheet.doc.path().to_owned()
        };
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import Netlist (.net)".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = match prompt.await {
                Ok(Ok(Some(mut paths))) => paths.pop(),
                _ => None,
            };
            let Some(path) = chosen else { return };
            let _ = this.update(cx, |this, cx| {
                if this.mode() != EditorMode::Pcb
                    || this
                        .sheet()
                        .map(|s| s.doc.path() != expected_board.as_path())
                        .unwrap_or(true)
                {
                    return;
                }
                this.open_import_netlist_dialog(path);
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }

    fn open_import_netlist_dialog(&mut self, path: PathBuf) {
        self.update_pcb_dialog.is_open = true;
        self.update_pcb_dialog.netlist_path = Some(path);
        // Keep `delete_extra` off by default so importing a partial netlist never removes footprints unexpectedly.
        // KiCad 17.4 (`dialog_import_netlist_base.cpp:61`) defaults `m_cbTransferGroups` to true for Import Netlist.
        self.update_pcb_dialog.options = crate::engine::import_netlist_default_options();
        self.refresh_update_preview();
    }

    fn start_import_specctra_session(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Import Specctra Session is only available in the PCB Editor.".into());
        }
        let expected_board = {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
            sheet.doc.turn()?;
            sheet.doc.path().to_owned()
        };
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import Specctra Session (.ses)".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = match prompt.await {
                Ok(Ok(Some(mut paths))) => paths.pop(),
                _ => None,
            };
            let Some(path) = chosen else { return };
            let text = std::fs::read_to_string(&path);
            let _ = this.update(cx, |this, cx| {
                if this.mode() != EditorMode::Pcb
                    || this
                        .sheet()
                        .map(|s| s.doc.path() != expected_board.as_path())
                        .unwrap_or(true)
                {
                    return;
                }
                let res = match text {
                    Ok(contents) => this.import_specctra_session_text(&contents, false),
                    Err(e) => Err(format!("Could not read {}: {e}", path.display())),
                };
                this.say(res);
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }

    fn import_specctra_session_text(&mut self, ses_text: &str, confirmed: bool) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Import Specctra Session is only available in the PCB Editor.".into());
        }
        let _turn = crate::engine::person_turn();
        let (plan, edits, board_path, revision, ask_prompt) = {
            let sheet = self.sheet()?;
            if sheet.doc.behind()? {
                return Err(
                    "The board changed in another turn; refresh before importing a Specctra session."
                        .into(),
                );
            }
            let board_path = sheet.doc.path().to_owned();
            let revision = sheet.doc.revision();
            let board_text = sheet.doc.text()?;
            let board_sexpr = crate::editors::sexpr::parse(&board_text)
                .map_err(|e| format!("Could not parse board S-expression: {e}"))?;
            let board_version = sheet
                .doc
                .board_version()
                .ok()
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(20261031);
            let (default_drill_nm, net_drills) =
                crate::engine::specctra_ses::load_project_via_drills(sheet.doc.path());
            let plan = crate::engine::specctra_ses::plan_specctra_session_import(
                &board_sexpr,
                ses_text,
                default_drill_nm,
                &net_drills,
            )?;
            if !confirmed && plan.needs_confirmation() {
                let prompt = plan.confirmation_prompt();
                (plan, Vec::new(), board_path, revision, Some(prompt))
            } else {
                if plan.removed_without_uuid > 0 {
                    return Err(
                        "Board contains unlocked tracks/vias without UUIDs; save and reload the board before importing a Specctra session."
                            .into(),
                    );
                }
                let mut edits = Vec::new();
                let mut delete_ids = Vec::with_capacity(plan.removed_uuids.len());
                for u in &plan.removed_uuids {
                    let id = sheet
                        .doc
                        .find(u)
                        .map_err(|e| format!("Could not resolve unlocked item {u}: {e}"))?;
                    delete_ids.push(id);
                }
                if !delete_ids.is_empty() {
                    edits.push(Edit::Delete { ids: delete_ids });
                }
                for mv in &plan.footprint_moves {
                    if mv.uuid.is_empty() {
                        return Err(format!(
                            "Footprint '{}' has no UUID; save and reload the board before importing a Specctra session.",
                            mv.reference
                        ));
                    }
                    let fp_id = sheet
                        .doc
                        .find(&mv.uuid)
                        .map_err(|e| format!("Could not resolve footprint '{}': {e}", mv.reference))?;
                    let dx = (mv.pos_nm.0 - mv.current_pos_nm.0) as f64 / 1e6;
                    let dy = (mv.pos_nm.1 - mv.current_pos_nm.1) as f64 / 1e6;
                    if dx.abs() > 1e-9 || dy.abs() > 1e-9 {
                        edits.push(Edit::Move {
                            ids: vec![fp_id],
                            delta: [dx, dy],
                        });
                    }
                    let center = [mv.pos_nm.0 as f64 / 1e6, mv.pos_nm.1 as f64 / 1e6];
                    if mv.flip_needed {
                        edits.push(Edit::Flip {
                            ids: vec![fp_id],
                            center,
                            mirror: Default::default(),
                        });
                    }
                    let after_rot = if mv.flip_needed {
                        (180.0 - mv.current_rot_deg).rem_euclid(360.0)
                    } else {
                        mv.current_rot_deg.rem_euclid(360.0)
                    };
                    let delta_rot = (mv.rotation_deg.rem_euclid(360.0) - after_rot).rem_euclid(360.0);
                    if delta_rot > 1e-6 && (360.0 - delta_rot) > 1e-6 {
                        edits.push(Edit::Rotate {
                            ids: vec![fp_id],
                            center,
                            degrees: delta_rot,
                        });
                    }
                }
                if plan.total_added() > 0 {
                    let clip =
                        crate::engine::specctra_ses::build_routes_clip(&plan, board_version);
                    edits.push(Edit::Paste {
                        text: clip,
                        from: [0.; 2],
                        to: [0.; 2],
                        numbers: None,
                    });
                }
                (plan, edits, board_path, revision, None)
            }
        };
        if let Some(prompt) = ask_prompt {
            self.ask(
                Ask::ConfirmSpecctraImport {
                    board_path,
                    revision,
                    ses_text: ses_text.to_owned(),
                    prompt,
                },
                "yes",
            );
            return Ok(());
        }
        let saved_selection = self.sheet().ok().map(|s| s.tools.selection.clone());
        if let Ok(sheet) = self.sheet() {
            sheet.tools.selection.clear();
        }
        if !edits.is_empty() {
            if let Err(e) = self.apply_together(&edits) {
                if let (Some(chosen), Ok(sheet)) = (saved_selection, self.sheet()) {
                    sheet.tools.selection = chosen;
                }
                return Err(e);
            }
        }
        self.message = Some(plan.summary());
        Ok(())
    }

    fn start_convert_image_to_outlines(&mut self) -> Result<(), String> {
        let mode = self.mode();
        let board = match mode {
            EditorMode::Pcb => true,
            EditorMode::Schematic => false,
            _ => {
                return Err(
                    "Convert Image to Outlines is only available in the PCB and Schematic editors."
                        .into(),
                );
            }
        };
        let sheet = self.sheet()?;
        if sheet.tools.selection.len() != 1 {
            return Err("Select a single reference image to convert to outlines.".into());
        }
        let image_id = *sheet.tools.selection.iter().next().unwrap();
        let image_uuid = sheet.doc.uuid(image_id)?;
        let doc_path = sheet.doc.path().to_owned();
        let revision = sheet.doc.revision();
        let text = sheet.doc.text()?;
        let root = crate::editors::sexpr::parse(&text)
            .map_err(|e| format!("Could not parse document S-expression: {e}"))?;
        let img_node = root
            .all("image")
            .find(|n| {
                n.get("uuid")
                    .is_some_and(|u| u.arg(0).eq_ignore_ascii_case(&image_uuid))
            })
            .ok_or("Select a single reference image to convert to outlines.")?;
        let legacy_dpi = board
            && root
                .get("version")
                .and_then(|v| v.arg(0).parse::<i64>().ok())
                .is_some_and(|v| v < 20260623);
        let parsed =
            crate::engine::image_outlines::parse_image_node_with_dpi(img_node, legacy_dpi)?;
        let (layer_entries, default_layer_idx) = if board {
            let entries = crate::engine::image_outlines::board_layer_table(&root);
            if entries.is_empty() {
                return Err("Board has no layers defined in its (layers ...) table.".into());
            }
            let preferred = parsed.layer.as_deref().unwrap_or("F.SilkS");
            let idx = entries
                .iter()
                .position(|(canon, _)| canon == preferred)
                .or_else(|| entries.iter().position(|(canon, _)| canon == "F.SilkS"))
                .unwrap_or(0);
            (entries, idx)
        } else {
            (Vec::new(), 0)
        };
        self.bulk = Some(bulk::Form::convert_image_to_outlines_form(
            board,
            doc_path,
            revision,
            image_uuid,
            layer_entries,
            default_layer_idx,
        ));
        Ok(())
    }

    fn apply_convert_image_to_outlines(&mut self) -> Result<(), String> {
        let _turn = crate::engine::person_turn();
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let Some((board, expected_path, expected_rev, image_uuid)) =
            form.convert_image_to_outlines_meta()
        else {
            return Err("No Convert Image to Outlines form is open.".into());
        };
        let (threshold_fraction, invert, chosen_layer) =
            form.convert_image_to_outlines_values()?;
        let expected_mode = if board {
            EditorMode::Pcb
        } else {
            EditorMode::Schematic
        };
        if self.mode() != expected_mode {
            return Err("Active editor changed; reopen Convert Image to Outlines.".into());
        }
        let (image_id, clip, outline_count) = {
            let sheet = self.sheet()?;
            if sheet.doc.path() != expected_path.as_path()
                || sheet.doc.revision() != expected_rev
                || sheet.doc.behind()?
            {
                return Err(
                    "The document changed while Convert Image to Outlines was open; reopen and retry."
                        .into(),
                );
            }
            let image_id = sheet
                .doc
                .find(&image_uuid)
                .map_err(|_| "The selected image is no longer present in the document.".to_string())?;
            if !sheet.doc.uuid(image_id)?.eq_ignore_ascii_case(&image_uuid) {
                return Err("The selected image UUID no longer matches.".into());
            }
            let text = sheet.doc.text()?;
            let root = crate::editors::sexpr::parse(&text)
                .map_err(|e| format!("Could not parse document S-expression: {e}"))?;
            let img_node = root
                .all("image")
                .find(|n| {
                    n.get("uuid")
                        .is_some_and(|u| u.arg(0).eq_ignore_ascii_case(&image_uuid))
                })
                .ok_or("The selected image is no longer present in the document.")?;
            let legacy_dpi = board && sheet.doc.board_version().is_ok_and(|v| v < 20260623);
            let parsed =
                crate::engine::image_outlines::parse_image_node_with_dpi(img_node, legacy_dpi)?;
            let traced = crate::engine::image_outlines::trace_image_to_outlines(
                &parsed,
                threshold_fraction,
                invert,
            )?;
            if traced.outlines.is_empty() {
                return Err("No shapes to trace at this threshold.".into());
            }
            let clip = if board {
                let valid_layers = crate::engine::image_outlines::board_layer_table(&root);
                let layer = chosen_layer
                    .as_deref()
                    .ok_or("No valid board layer selected.")?;
                if !valid_layers.iter().any(|(canon, _)| canon == layer) {
                    return Err(format!(
                        "Layer '{layer}' is not defined in this board's (layers ...) table."
                    ));
                }
                let board_version = sheet
                    .doc
                    .board_version()
                    .ok()
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(20261031);
                crate::engine::image_outlines::build_pcb_outlines_clip(
                    &traced.outlines,
                    layer,
                    board_version,
                )?
            } else {
                crate::engine::image_outlines::build_sch_outlines_clip(&traced.outlines)?
            };
            (image_id, clip, traced.outlines.len())
        };
        let edits = vec![
            Edit::Delete {
                ids: vec![image_id],
            },
            Edit::Paste {
                text: clip,
                from: [0.0, 0.0],
                to: [0.0, 0.0],
                numbers: None,
            },
        ];
        let saved_selection = self.sheet().ok().map(|s| s.tools.selection.clone());
        if let Ok(sheet) = self.sheet() {
            sheet.tools.selection.clear();
        }
        if let Err(e) = self.apply_together(&edits) {
            if let (Some(chosen), Ok(sheet)) = (saved_selection, self.sheet()) {
                sheet.tools.selection = chosen;
            }
            return Err(e);
        }
        self.message = Some(format!(
            "Added {} shape{}.",
            outline_count,
            if outline_count == 1 { "" } else { "s" }
        ));
        Ok(())
    }

    fn start_copper_thieving_zone(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Draw Copper Thieving Zone is only available in the PCB Editor.".into());
        }
        let sheet = self.sheet()?;
        if !sheet.tools.layer.ends_with(".Cu") {
            return Err("Copper thieving needs a copper layer — switch to a copper layer first.".into());
        }
        if let Ok(ver) = sheet.doc.board_version() {
            if ver < 20260513 {
                return Err(
                    "This board's file is from before copper thieving. Use Upgrade File Format first."
                        .into(),
                );
            }
        }
        sheet.tools.follow_board(dimensions::Style::of(sheet.doc.path()));
        sheet.tools.zone.keepout = None;
        sheet.tools.zone.thieving = true;
        sheet.tools.set_mode(Mode::Zone);
        if sheet.scene.veiled & canvas::class::ZONES != 0 {
            sheet.scene.veiled &= !canvas::class::ZONES;
            if let Some(obj) = self.ui.layers.objects.iter_mut().find(|o| o.name == "Zones") {
                obj.visible = true;
            }
        }
        self.message =
            Some("Copper thieving zone · Click corners, double-click or End to close".into());
        Ok(())
    }

    /// Apply a sequence of board edits as a single atomic Undo/Redo step, rolling back all
    /// prior edits in the batch if any step fails.
    fn apply_together(&mut self, edits: &[Edit]) -> Result<(), String> {
        if edits.is_empty() {
            return Ok(());
        }
        let _turn = crate::engine::person_turn();
        let mode = self.mode();
        let earlier = self.sheet()?.doc.history().last();
        let (last, chosen) = (
            self.last_made.clone(),
            self.sheet()?.tools.selection.clone(),
        );
        crate::engine::steps::together(|| {
            for edit in edits {
                if let Err(e) = self.apply_edits(std::slice::from_ref(edit)) {
                    if let Ok(sheet) = self.sheet() {
                        if rollback_together_step(&mut sheet.doc, earlier)? {
                            sheet.refresh()?;
                        }
                    }
                    self.last_made = last;
                    if let Ok(sheet) = self.sheet() {
                        sheet.tools.selection = chosen;
                    }
                    let _ = self.refresh(mode);
                    return Err(e);
                }
            }
            Ok(())
        })
    }

    // Input

    fn ask(&mut self, ask: Ask, value: impl Into<String>) {
        self.sizes_before = None;
        let choices = match &ask {
            Ask::Structure(form) => form.choices(),
            Ask::Property { id, fields, index } if self.mode() == EditorMode::Schematic => {
                let (key, now) = &fields[*index];
                self.sheet().map(|s| s.doc.sheet_choices(*id, key, now)).unwrap_or_default()
            }
            Ask::Property { id, fields, index } => {
                let key = &fields[*index].0;
                let own = if is_pad(*id) { crate::engine::pads::pad_choices(key) } else { vec![] };
                if own.is_empty() { self.choices(key) } else { own }
            }
            Ask::Option(Opt::Another) => self.sheet().map(|s| tool_options::other_layers(&s.tools, &s.layers)).unwrap_or_default(),
            Ask::Option(o) => self.choices(o.label()),
            Ask::PlanNets { .. } => self.plan_groups().into_iter().map(|g| g.0).chain(self.choices("Net")).collect(),
            Ask::PlanNet { .. } => self.choices("Net"),
            Ask::ViaTo { .. } => self.other_copper(),
            Ask::Stack { .. } => self.stack_names(),
            Ask::Label(LabelKind::Flag) => self.class_names(),
            Ask::SheetFile { .. } | Ask::TopSheetFile { .. } => self.sheet_files(),
            Ask::Unfold { nets, .. } => nets.clone(),
            Ask::ChangeSheet(rows) => rows.iter().map(|r| r.0.clone()).collect(),
            Ask::Wizard(q) => q.choices.clone(),
            Ask::RemoteProvider => remote_symbols::providers(),
            Ask::Team(q) => q.choices.clone(),
            Ask::Chain(q) => q.choices.clone(),
            Ask::PartToMove { parts } => parts.clone(),
            Ask::SwapPin { with, .. } => with.iter().map(|w| w.0.clone()).collect(),
            Ask::ClassName { .. } => self.class_names().into_iter().chain(["Default".to_owned()]).collect(),
            Ask::SheetPin { inside } => inside.iter().map(|l| l.0.clone()).collect(),
            Ask::PlanSplit { id } => self.plan_nets(id),
            Ask::PlanLayer { ids } => self.plan_layers(ids),
            Ask::VersionControl(q) => q.choices(),
            Ask::Version { versions, .. } => versions.iter().map(|v| v.label.clone()).collect(),
            Ask::Part | Ask::Footprint { .. } => self.footprints(),
            _ => vec![],
        };
        self.prompt = Some(Prompt { ask, value: value.into(), choices, typed: false, at: None });
    }
    /// What a setting of this name can be.
    fn choices(&mut self, key: &str) -> Vec<String> {
        let board = self.mode() == EditorMode::Pcb;
        let unit = self.ui.status_bar.unit();
        let Ok(sheet) = self.sheet() else { return vec![] };
        match key {
            "Track width" | "Via size" | "Pair width" if board => board_setup::sizes(sheet.doc.path(), key)
                .into_iter()
                .map(|sizes| sizes.into_iter().map(|mm| tool_options::shown(mm, unit)).collect::<Vec<_>>().join(" / "))
                .collect(),
            "Net" if board => {
                let mut nets: Vec<String> = sheet.doc.nets().unwrap_or_default().into_iter().map(|n| n.0).collect();
                nets.retain(|n| !n.is_empty());
                nets.sort();
                nets
            }
            "Guarded Net" if board => self.choices("Net"),
            "Mode" if board => ["Stitch", "Guard"].map(String::from).to_vec(),
            "Layout" if board => super::stitching::Pattern::ALL.map(|p| p.name().to_owned()).to_vec(),
            "Layer" if board => sheet.layers.iter().map(|l| l.name.clone()).collect(),
            "Pad connection" => {
                ["thermal", "solid", "thermal for through holes", "none"].map(String::from).to_vec()
            }
            _ => {
                let mut own = crate::engine::plate_choices(key);
                if own.is_empty() && board {
                    own = crate::engine::pads::via_choices(key, &sheet.copper());
                }
                if own.is_empty() { crate::engine::Dimension::choices(key).iter().map(|c| c.to_string()).collect() } else { own }
            }
        }
    }
    /// A click on a setting of the tool in hand.
    fn option(&mut self, option: Opt, window: &mut Window, cx: &mut Context<Self>) {
        self.message = None;
        self.focus.focus(window);
        let unit = self.ui.status_bar.unit();
        if option == Opt::StartingWidth {
            // The check box is the same as the command, which knows the sizes in Board Setup.
            let done = self.turn_starting_width();
            self.say(done);
        } else if option == Opt::SquarePads {
            let done = self.turn_square_pads();
            self.say(done);
        } else if let Opt::Spans(to) = option {
            let done = self.turn_via_spans(Some(to));
            self.say(done);
        } else if let Opt::ArcBy(by) = option {
            let done = self.draw_arcs(Some(by), window, cx);
            self.say(done);
        } else if let Ok(sheet) = self.sheet() {
            if option.press(&mut sheet.tools) {
                self.prompt = None;
            } else {
                let value = option.value(&mut sheet.tools, unit);
                self.ask(Ask::Option(option), value);
            }
        }
        self.sync();
        cx.notify();
    }
    /// The sizes in Board Setup for new texts and lines, as they are now.
    fn board_sizes(&mut self) -> Result<(), String> {
        let sheet = self.sheet()?;
        sheet.tools.follow_board(dimensions::Style::of(sheet.doc.path()));
        sheet.tools.follow_layer();
        Ok(())
    }
    /// Whether it was taken.
    fn set_option(&mut self, option: &Opt, value: &str) -> bool {
        let unit = self.ui.status_bar.unit();
        let result = self.sheet().and_then(|s| {
            if *option == Opt::Another && !value.is_empty() && !tool_options::other_layers(&s.tools, &s.layers).iter().any(|l| l == value) {
                return Err(format!("{value} is not another layer without copper"));
            }
            option.set(&mut s.tools, value, unit)
        });
        // What is being drawn may fit now, or not any more.
        let result = result.and_then(|_| self.sized_anew());
        let taken = result.is_ok();
        self.say(result);
        taken
    }
    fn answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.prompt.take() else { return };
        let before = self.sizes_before.take();
        let new_net = prompt.makes_net();
        let (value, typed, ask) = (prompt.answer(), prompt.value, prompt.ask);
        if value.is_empty()
            && !matches!(
                ask,
                Ask::Property { .. }
                    | Ask::Wizard(_)
                    | Ask::Option(_)
                    | Ask::With { .. }
                    | Ask::MicrowaveInductorLength { .. }
                    | Ask::MicrowaveInductorValue { .. }
            )
        {
            return;
        }
        let place = if self.mode() == EditorMode::Schematic { Mode::PlaceSymbol } else { Mode::PlaceFootprint };
        let mode = match ask {
            Ask::Structure(form) => {
                let result = self.answer_structure(*form, &value);
                return self.say(result);
            }
            Ask::Label(kind) => Mode::Label { text: value, kind },
            Ask::Text => Mode::Text(value),
            Ask::Comment(draft) => {
                let result = self.send_comment(*draft, value, cx);
                return self.say(result);
            }
            Ask::ClassNets { .. } => return self.ask_class_name(value),
            Ask::ChangeSheet(rows) => {
                if let Some((_, instance_path, file)) = rows.into_iter().find(|r| r.0 == value)
                    && self.hierarchy.tree.as_ref().and_then(|t| t.find_by_path(&instance_path)).is_some_and(|n| n.file == file)
                {
                    self.handle_hierarchy_action(HierarchyAction::NavigateTo { instance_path, file }, window, cx);
                }
                return;
            }
            Ask::Wizard(q) => {
                let result = self.wizard_answer(q, value, window, cx);
                return self.say(result);
            }
            Ask::RemoteProvider => {
                let result = self.remote_symbols(value, window, cx);
                return self.say(result);
            }
            Ask::Team(q) => {
                let result = self.team_answer(*q, value, cx);
                return self.say(result);
            }
            Ask::Chain(q) => {
                let result = self.chain_answer(q, value);
                return self.say(result);
            }
            Ask::PartToMove { .. } => {
                let result = self.carry_part(&value);
                return self.say(result);
            }
            Ask::ClassName { pattern } => {
                let result = self.assign_class(&pattern, &value);
                if result.is_ok() {
                    self.project_written(cx);
                }
                return self.say(result);
            }
            Ask::Picture => {
                let result = self.hold_picture(std::path::Path::new(value.trim()));
                return self.say(result);
            }
            Ask::Board => {
                let result = self.append_file(PathBuf::from(value.trim()), cx);
                return self.say(result);
            }
            Ask::ImportSheet => {
                let result = self.import_sheet_file(PathBuf::from(value.trim()), cx);
                return self.say(result);
            }
            Ask::DrawSheetFromFile => {
                let result = self.begin_draw_sheet_from_file(PathBuf::from(value.trim()));
                return self.say(result);
            }
            Ask::MicrowaveSize(kind) => {
                let result = self.finish_microwave_size(kind, &value);
                return self.say(result);
            }
            Ask::MicrowaveArcAngle { radius_nm } => {
                let result = self.finish_microwave_arc_angle(radius_nm, &value);
                return self.say(result);
            }
            Ask::MicrowaveInductorLength {
                start_nm,
                end_nm,
                track_width_nm,
            } => {
                let result = self.finish_microwave_inductor_length(
                    start_nm,
                    end_nm,
                    track_width_nm,
                    &value,
                );
                return self.say(result);
            }
            Ask::MicrowaveInductorValue {
                start_nm,
                end_nm,
                length_nm,
                track_width_nm,
            } => {
                let result = self.finish_microwave_inductor_value(
                    start_nm,
                    end_nm,
                    length_nm,
                    track_width_nm,
                    &value,
                );
                return self.say(result);
            }
            Ask::ConfirmSpecctraImport {
                board_path,
                revision,
                ses_text,
                ..
            } => {
                let confirmed = value.trim().eq_ignore_ascii_case("yes")
                    || value.trim().eq_ignore_ascii_case("y");
                if !confirmed {
                    self.message = Some("Specctra session import cancelled.".into());
                    return;
                }
                let _turn = crate::engine::person_turn();
                let still_same = self
                    .sheet()
                    .map(|s| {
                        s.doc.path() == board_path.as_path()
                            && s.doc.revision() == revision
                            && !s.doc.behind().unwrap_or(true)
                    })
                    .unwrap_or(false);
                if !still_same {
                    return self.say(Err(
                        "The board changed while waiting for confirmation; import cancelled.".into(),
                    ));
                }
                let result = self.import_specctra_session_text(&ses_text, true);
                return self.say(result);
            }
            Ask::Unfold { nets, .. } if !nets.contains(&value) => return self.say(Err(format!("{value} is not in this bus"))),
            Ask::SwapPin { from, with, labels } => {
                let result = self.swap_with(from, with, labels, &value);
                return self.say(result);
            }
            Ask::Unfold { at, .. } => {
                if let Ok(sheet) = self.sheet() {
                    sheet.tools.selection.clear();
                }
                Mode::Unfold { net: value, at, label: None }
            }
            Ask::SheetName => return self.ask_sheet_file(value),
            Ask::SheetFile { name } => {
                let result = self.draw_sheet(name, &value);
                return self.say(result);
            }
            Ask::TopSheetName => return self.ask_top_sheet_file(value),
            Ask::TopSheetFile { name } => {
                let result = self.add_top_sheet(&name, &value);
                if let Ok(created) = &result {
                    if let Some(instance_path) = self
                        .hierarchy
                        .tree
                        .as_ref()
                        .and_then(|t| t.find_by_file(created).into_iter().find(|n| n.depth == 0).map(|n| n.instance_path.clone()))
                    {
                        let _ = self.hierarchy.enter_sheet(&instance_path);
                    }
                    self.open(created.clone(), None, cx);
                }
                return self.say(result.map(|_| ()));
            }
            Ask::SheetPin { inside } => {
                let result = self.place_sheet_pins(value, inside);
                return self.say(result);
            }
            Ask::Part => place(value),
            Ask::Footprint { .. } => {
                let result = self.open_parts(Some(value));
                return self.say(result);
            }
            Ask::Option(option) => {
                if !self.set_option(&option, &value) && before.is_some() {
                    self.ask_again(option, value, before);
                }
                return;
            }
            Ask::Replace(lines) => {
                let result = self.ask_with(value, lines);
                return self.say(result);
            }
            Ask::With { old, lines } => {
                let result = self.replace(&old, &value, &lines);
                return self.say(result);
            }
            Ask::Find => {
                let result = self.find(typed, value, cx);
                return self.say(result);
            }
            Ask::PlanNets { .. } | Ask::PlanNet { .. } | Ask::PlanNote { .. } | Ask::PlanSplit { .. } => return self.plan_answer(ask, value),
            Ask::PlanLayer { ids } => return self.plan_layer_answer(ids, value),
            Ask::VersionControl(q) => {
                let value = if q.is_secret() { typed } else { value };
                return self.vc_answer(q, value, cx);
            }
            Ask::Version { of, versions } => return self.version_answer(of, versions, value, cx),
            Ask::Mend(how) => {
                let result = self.mend_answer(how, &value);
                return self.say(result);
            }
            Ask::SpreadDistance => {
                let result = self.spread_answer(&value);
                return self.say(result);
            }
            Ask::SelectOnSheet(sheets) => {
                let result = self.select_on_sheet_answer(&sheets, &value);
                return self.say(result);
            }
            Ask::ViaTo { sort, raw, at } => {
                let result = self.via_answer(sort, raw, at, &value);
                return self.say(result);
            }
            Ask::Stack { routed } => {
                let result = self.stack_answer(routed, &value);
                return self.say(result);
            }
            Ask::Corner(corner) => {
                let result = self.corner_answer(corner, &value);
                return self.say(result);
            }
            Ask::SheetPage { instance, .. } => {
                let result = self.set_page(&instance, &value);
                return self.say(result);
            }
            Ask::SaveAs => {
                let result = self.save_under(PathBuf::from(value));
                return self.say(result);
            }
            Ask::SaveCopy => {
                let result = self.save_copy_under(PathBuf::from(value));
                return self.say(result);
            }
            Ask::Property { id, fields, index } => {
                if fields[index].1 != value {
                    let key = if new_net { crate::engine::NEW_NET.to_owned() } else { fields[index].0.clone() };
                    self.set_property_in_unit(id, key, value);
                }
                return;
            }
        };
        if let Ok(sheet) = self.sheet() {
            sheet.tools.set_mode(mode);
        }
        let _ = (window, cx);
    }
    /// Asks for the new name in the system's dialog. Without one it is typed in.
    fn ask_save_as(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let mode = self.mode();
        let old = self.sheet()?.doc.path().to_owned();
        let answer = cx.prompt_for_new_path(old.parent().unwrap_or(Path::new(".")), old.file_name().and_then(|n| n.to_str()));
        cx.spawn(async move |this, cx| {
            let chosen = project::chosen(answer.await.map(|r| r.map(|p| p.map(|p| vec![p]))));
            let _ = this.update(cx, |this, cx| {
                // Another document may have come up meanwhile.
                let same = this.mode() == mode && this.sheet().is_ok_and(|s| s.doc.path() == old);
                match chosen {
                    Ok(None) => return,
                    _ if !same => this.message = Some(format!("{} is no longer shown, so it was not saved under another name", old.display())),
                    Ok(Some(path)) => {
                        let result = this.save_under(path);
                        this.say(result);
                        this.sync();
                    }
                    Err(e) => {
                        this.ask(Ask::SaveAs, old.to_string_lossy());
                        this.message = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
    /// Saves the shown document under the name a person gave, which may leave out its ending.
    fn save_under(&mut self, path: PathBuf) -> Result<(), String> {
        let path = with_ending_of(path, self.sheet()?.doc.path());
        self.save_as(self.mode(), path)
    }
    fn save_as(&mut self, mode: EditorMode, path: PathBuf) -> Result<(), String> {
        self.settle_saves()?;
        let sheet = self.sheets.get_mut(&mode).ok_or("That document is not open")?;
        // By the name it has now, which another view may have changed.
        let _turn = sheet.doc.turn()?;
        let path = sheet.doc.path().parent().unwrap_or(Path::new(".")).join(path);
        if path.exists() && path != sheet.doc.path() {
            return Err(format!("{} exists, and Save As does not replace files. Choose another name", path.display()));
        }
        let old = sheet.doc.path().to_owned();
        sheet.doc.save_as(&path)?;
        super::recovery::copy_companions(&old, &path)
            .map_err(|e| format!("Saved, but not all that belongs to it: {e}"))?;
        if mode == self.mode() {
            self.ui.toolbar.project_title = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        }
        Ok(())
    }

    fn new_footprint(&mut self, cx: &mut Context<Self>) {
        let dir = self.project.read(cx).project().and_then(|p| p.file.parent().map(Path::to_owned))
            .or_else(|| std::env::current_dir().ok()).unwrap_or_else(|| ".".into());
        let prompt = LibraryEditor::choose_footprint(&dir, cx);
        cx.spawn(async move |this, cx| {
            let choice = prompt.await;
            let _ = this.update(cx, |this, cx| {
                if this.mode() != EditorMode::Footprint || this.libraries.contains_key(&EditorMode::Footprint) { return; }
                match choice.and_then(|path| path.map(LibDoc::create_footprint).transpose()) {
                    Ok(Some(doc)) => this.open(doc.path, None, cx),
                    Ok(None) => return,
                    Err(e) => this.message = Some(e),
                }
                cx.notify();
            });
        }).detach();
    }

    fn ime_marked_range(&self) -> Option<std::ops::Range<usize>> {
        (self.accepts_text_input() && self.ime_marked_utf16 > 0)
            .then_some(0..self.ime_marked_utf16)
    }

    fn set_ime_marked(&mut self, text: &str) {
        self.ime_marked_utf16 = if self.accepts_text_input() {
            text.encode_utf16().count()
        } else {
            0
        };
    }

    fn clear_ime_marked(&mut self) {
        self.ime_marked_utf16 = 0;
    }

    fn accepts_text_input(&self) -> bool {
        self.page_settings.is_some()
            || self.variables.is_some()
            || self.bulk.is_some()
            || self.prompt.is_some()
            || self.ui.command_palette.is_open
            || self.symbol_browser.is_open
            || (self.ui.nets.is_open && self.ui.nets.typing && self.mode() == EditorMode::Pcb)
            || (self.design_blocks.is_open && self.design_blocks.search_focused && matches!(self.mode(), EditorMode::Schematic | EditorMode::Pcb))
            || self.design_blocks.properties_dialog.is_some()
            || self.design_blocks.sheet_dialog.is_some()
            || self.design_blocks.content_missing_dialog.is_some()
            || self.design_blocks.save_sheet_dialog.is_some()
            || (self.navigator.typing() && self.mode() == EditorMode::Schematic)
            || self.fields.is_some()
            || self.assign.is_some()
            || self.printing.is_some()
            || self.board_setup.is_open
            || self.search.typing(self.mode())
            || self.sheets.get(&self.mode()).is_some_and(|s| s.tools.turning().is_some())
    }

    /// Routes committed text from GPUI's platform input handler (`WM_CHAR` / `VK_PACKET` on
    /// Windows, IME / key-repeat / dictation on macOS & Linux) into the active chooser or dialog.
    fn insert_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let clean = filter_ime_text(text);
        if clean.is_empty() || !self.accepts_text_input() {
            return false;
        }
        for ch in clean.chars() {
            let s = ch.to_string();
            if self.page_settings.is_some() {
                self.page_key("", false, false, Some(&s), cx);
            } else if let Some(dlg) = &mut self.design_blocks.properties_dialog {
                let _ = dlg.key("", false, Some(&s));
            } else if let Some(dlg) = &mut self.design_blocks.sheet_dialog {
                let _ = dlg.key("", Some(&s), false);
            } else if let Some(dlg) = &mut self.design_blocks.save_sheet_dialog {
                let _ = dlg.key("", Some(&s), false);
            } else if self.variables.is_some() {
                self.variables_key("", false, false, Some(&s), cx);
            } else if self.bulk.is_some() {
                self.bulk_key("", false, false, Some(&s), cx);
            } else if self.prompt.is_some() {
                self.prompt_key("", Some(s), window, cx);
            } else if self.ui.command_palette.is_open {
                self.palette_key("", Some(s), window, cx);
            } else if self.symbol_browser.is_open {
                self.symbol_browser_key("", Some(s), window, cx);
            } else if self.ui.nets.is_open && self.ui.nets.typing && self.mode() == EditorMode::Pcb {
                let _ = self.ui.nets.key("", Some(&s));
            } else if self.design_blocks.is_open && self.design_blocks.search_focused && matches!(self.mode(), EditorMode::Schematic | EditorMode::Pcb) {
                let (_, sel_changed) = self.design_blocks.key("", Some(&s));
                if sel_changed {
                    self.spawn_design_block_preview(cx);
                }
            } else if self.navigator.typing() && self.mode() == EditorMode::Schematic {
                let _ = self.navigator.key("", Some(&s));
            } else if self.fields.is_some() {
                self.fields_key("", false, false, Some(&s), cx);
            } else if self.assign.is_some() {
                self.assign_key("", false, false, Some(&s), cx);
            } else if self.printing.is_some() {
                self.print_key("", false, false, Some(&s), cx);
            } else if self.board_setup.is_open {
                let (action, _) = self.board_setup.key("", false, false, Some(&s));
                if let Some(action) = action {
                    self.handle_board_setup(action, cx);
                }
            } else if self.search.typing(self.mode()) {
                self.search_key("", false, false, Some(&s), cx);
            } else {
                let _ = self.turn_key("", false, false, Some(&s));
            }
        }
        cx.notify();
        true
    }

    fn note_canvas_input(&mut self) {
        let kind = match self.mode() {
            EditorMode::Pcb => Some(1u8),
            EditorMode::Schematic => Some(2u8),
            EditorMode::Symbol => Some(3u8),
            EditorMode::Footprint => Some(4u8),
            EditorMode::Viewer3D => Some(5u8),
            _ => None,
        };
        if let Some(kind) = kind {
            self.events.canvas_input(kind, Instant::now());
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let _span = crate::profiler::scope("input", "key_down");
        if !self.overlaid() {
            self.note_canvas_input();
        }
        let k = &event.keystroke;
        let m = k.modifiers;
        let cmd = keymap::primary(m);
        let foreign = keymap::foreign(m);
        let typed = keymap::typed(k);
        cx.stop_propagation();
        cx.notify();
        if self.comment_menu.take().is_some() {
            match k.key.as_str() {
                "escape" => return,
                "enter" => return self.run(Command::Comment, window, cx),
                _ => {}
            }
        }
        if self.page_settings.is_some() {
            return self.page_key(&k.key, cmd, m.shift, typed.as_deref(), cx);
        }
        if let Some(dlg) = &mut self.design_blocks.properties_dialog {
            if let Some(save) = dlg.key(&k.key, m.shift, typed.as_deref()) {
                if save {
                    self.save_design_block_properties(cx);
                } else {
                    self.design_blocks.properties_dialog = None;
                    self.refocus = true;
                }
            }
            return;
        }
        if let Some(dlg) = &self.design_blocks.delete_dialog {
            if !dlg.busy {
                match k.key.as_str() {
                    "escape" => {
                        self.design_blocks.delete_dialog = None;
                        self.refocus = true;
                    }
                    "enter" => self.confirm_design_block_delete(cx),
                    _ => {}
                }
            }
            return;
        }
        if let Some(dlg) = &mut self.design_blocks.sheet_dialog {
            if let Some(action) = dlg.key(&k.key, typed.as_deref(), m.shift) {
                self.handle_design_block_panel_action(action, window, cx);
            }
            return;
        }
        if let Some(dlg) = &self.design_blocks.content_missing_dialog {
            if let Some(action) = dlg.key(&k.key) {
                self.handle_design_block_panel_action(action, window, cx);
            }
            return;
        }
        if let Some(dlg) = &mut self.design_blocks.save_sheet_dialog {
            if let Some(action) = dlg.key(&k.key, typed.as_deref(), m.shift) {
                self.handle_design_block_panel_action(action, window, cx);
            }
            return;
        }
        if self.design_blocks.apply_progress.is_some() {
            if k.key == "escape" {
                self.handle_design_block_panel_action(
                    DesignBlockPanelAction::CancelApplyLayout,
                    window,
                    cx,
                );
            }
            return;
        }
        if self.design_blocks.apply_summary.is_some() {
            if matches!(k.key.as_str(), "escape" | "enter") {
                self.handle_design_block_panel_action(
                    DesignBlockPanelAction::CloseApplySummary,
                    window,
                    cx,
                );
            }
            return;
        }
        if self.sync_pins.is_some() {
            return self.sync_key(&k.key, cmd, m.shift, cx);
        }
        if self.variables.is_some() {
            return self.variables_key(&k.key, cmd, m.shift, typed.as_deref(), cx);
        }
        if self.bulk.is_some() {
            return self.bulk_key(&k.key, cmd, m.shift, typed.as_deref(), cx);
        }
        if let Some(prompt) = &mut self.prompt {
            if k.key == "enter" && m.shift && prompt.is_long() {
                return prompt.value.push('\n');
            }
            return self.prompt_key(&k.key, typed, window, cx);
        }
        if self.ui.command_palette.is_open {
            return self.palette_key(&k.key, typed, window, cx);
        }
        if self.ui.export_dialog.is_open {
            if k.key == "escape" {
                self.ui.apply_local(&UiAction::CloseExportDialog);
            }
            return;
        }
        if self.symbol_browser.is_open {
            return self.symbol_browser_key(&k.key, typed, window, cx);
        }
        // Keys it has no use for are the drawing's, as Ctrl+G and Undo.
        if !self.overlaid() && self.search_key(&k.key, cmd, m.shift, typed.as_deref(), cx) {
            return;
        }
        if self.ui.nets.is_open && self.ui.nets.typing && self.mode() == EditorMode::Pcb && self.ui.nets.key(&k.key, typed.as_deref()) {
            return;
        }
        if self.design_blocks.is_open
            && self.design_blocks.search_focused
            && matches!(self.mode(), EditorMode::Schematic | EditorMode::Pcb)
        {
            let (handled, sel_changed) = self.design_blocks.key(&k.key, typed.as_deref());
            if sel_changed {
                self.spawn_design_block_preview(cx);
            }
            if handled {
                return;
            }
        }
        if self.navigator.typing() && self.mode() == EditorMode::Schematic && self.navigator.key(&k.key, typed.as_deref()) {
            return;
        }
        if self.annotate_dialog.is_open {
            if k.key == "escape" {
                self.annotate_dialog.is_open = false;
                self.refocus = true;
            }
            return;
        }
        if self.fields.is_some() {
            return self.fields_key(&k.key, cmd, m.shift, typed.as_deref(), cx);
        }
        if self.assign.is_some() {
            return self.assign_key(&k.key, cmd, m.shift, typed.as_deref(), cx);
        }
        if self.printing.is_some() {
            return self.print_key(&k.key, cmd, m.shift, typed.as_deref(), cx);
        }
        if self.statistics.is_some() {
            return self.statistics_key(&k.key, cmd, cx);
        }
        if self.resolution.is_some() {
            return self.resolution_key(&k.key, cmd, cx);
        }
        if self.back_annotation.is_some() {
            return self.back_annotation_key(&k.key, cx);
        }
        if self.update_pcb_dialog.is_open {
            if k.key == "escape" {
                self.update_pcb_dialog.is_open = false;
                self.refocus = true;
            }
            return;
        }
        if self.board_setup.is_open {
            self.setup_key(&k.key, cmd, m.shift, typed.as_deref(), cx);
            return;
        }
        if self.spice_sim.is_open {
            if k.key == "escape" {
                self.cancel_spice_simulation();
                self.spice_sim.is_open = false;
                self.refocus = true;
                cx.notify();
            } else if (m.control || m.platform) && !m.alt && k.key.eq_ignore_ascii_case("k") {
                self.ui.command_palette.open_scoped("sim.");
                cx.notify();
            }
            return;
        }
        if !self.libraries.contains_key(&self.mode()) {
            let path = self.sheet().ok().map(|s| s.doc.path().to_owned());
            let frame = path
                .as_deref()
                .and_then(|p| self.frame_at(p, cx))
                .or_else(|| {
                    (self.mode() == EditorMode::Viewer3D)
                        .then(|| self.frames(cx).into_iter().find(|f| f.kind == 5 && f.shown))
                        .flatten()
                });
            if self.events.forward_reserved_key(frame.as_ref(), &k.key, m.control, m.alt, m.shift, m.platform) {
                return;
            }
        }
        if self.mode() == EditorMode::Schematic {
            if m.alt && k.key == "backspace" {
                if let Some(parent_file) = self.hierarchy.leave_sheet() {
                    self.open(parent_file, None, cx);
                }
                return;
            }
            if !cmd && !m.alt && !m.shift && k.key == "p" {
                self.open_symbol_browser(true, cx);
                return;
            }
        }
        if self.mode() == EditorMode::Footprint && !self.libraries.contains_key(&EditorMode::Footprint)
            && cmd && !m.shift && !m.alt && k.key == "n" {
            return self.new_footprint(cx);
        }
        if !foreign && !m.alt && self.turn_key(&k.key, cmd, m.shift, typed.as_deref()) {
            return;
        }
        if !foreign && !m.alt && self.plan_key(&k.key, cmd, m.shift, cx) {
            return;
        }
        let kind = if self.mode() == EditorMode::Schematic { Kind::Schematic } else { Kind::Pcb };
        // The other pages have keys of their own.
        let drawing = matches!(self.mode(), EditorMode::Schematic | EditorMode::Pcb);
        let busy = self.sheet().is_ok_and(|s| s.tools.busy() || *s.tools.mode() != Mode::Select);
        let mut command = keymap::pressed(kind, k, busy);
        if kind == Kind::Pcb && self.sheet().is_ok_and(|s| s.tools.routing()) {
            // These mean something else while a track is drawn.
            command = command.map(|c| match c {
                Command::Flip => Command::AttemptFinish,
                Command::EditInEditor | Command::Export => Command::RouteFromEnd,
                c => c,
            });
        }
        if kind == Kind::Pcb && self.sheet().is_ok_and(|s| s.tools.draws_lines()) {
            command = command.map(|c| line_width::while_drawing(c, cmd));
        }
        if kind == Kind::Pcb && drawing && !(cmd || m.shift || m.alt) && self.sheet().is_ok_and(|s| matches!(s.tools.mode(), Mode::Spread(_))) {
            command = spread::while_spreading(&k.key).or(command);
        }
        if kind == Kind::Pcb && drawing && self.sheet().is_ok_and(|s| matches!(s.tools.mode(), Mode::Route | Mode::Pair)) {
            command = corner_modes::while_routing(&k.key, cmd, m.shift, m.alt).or(command);
        }
        if kind == Kind::Pcb && drawing && cmd && k.key == "," && self.sheet().is_ok_and(|s| matches!(s.tools.mode(), Mode::Match(_))) {
            let opened = self.open_matching();
            self.say(opened);
            self.sync();
            return cx.notify();
        }
        // Esc first ends what the person is doing, then the review.
        if command == Some(Command::Cancel) && drawing && (self.step_back_axis() || self.step_back_interactive_offset() || self.step_back_inductor() || self.drop_origin_on_escape()) {
            self.sync();
            return cx.notify();
        }
        if command == Some(Command::Cancel) && drawing && self.review_is_last() && self.sheet().is_ok_and(|s| s.sketch.is_none()) {
            return self.dismiss_review(cx);
        }
        match command {
            Some(command) if drawing || command.of_panes() || matches!(command, Command::Palette | Command::Page(_)) => self.run_by_key(command, window, cx),
            _ => cx.propagate(),
        }
    }
    /// Keys while something is turned by hand. False for those that mean what they always do.
    fn turn_key(&mut self, key: &str, cmd: bool, shift: bool, typed: Option<&str>) -> bool {
        let Ok(sheet) = self.sheet() else { return false };
        let Some(turn) = sheet.tools.turning_mut() else { return false };
        match turn.key(key, cmd, shift, typed) {
            Pressed::Pass => return false,
            Pressed::Edit => {}
            Pressed::Cancel => sheet.tools.cancel(),
            Pressed::Accept => {
                let edits = sheet.tools.end_turn();
                self.commit(edits);
            }
        }
        self.sync();
        true
    }
    fn prompt_key(&mut self, key: &str, typed: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = &mut self.prompt else { return };
        self.pictured.over = None;
        match key {
            "escape" => {
                let cancelled = self.prompt.take();
                if matches!(
                    cancelled.as_ref().map(|p| &p.ask),
                    Some(Ask::MicrowaveInductorLength { .. } | Ask::MicrowaveInductorValue { .. })
                ) {
                    self.begin_wait(origins::Waits::Inductor(microwave::InductorPick::default()));
                    self.message = Some(microwave::INDUCTOR_FIRST.into());
                } else if matches!(
                    cancelled.as_ref().map(|p| &p.ask),
                    Some(Ask::MicrowaveSize(_) | Ask::MicrowaveArcAngle { .. })
                ) {
                    self.message = None;
                }
                let back = self.put_sizes_back();
                self.say(back);
                self.sync();
            }
            "enter" => {
                self.answer(window, cx);
                self.sync();
            }
            "backspace" => {
                prompt.value = prompt.said(&prompt.value);
                prompt.value.pop();
                (prompt.typed, prompt.at) = (true, None);
                prompt.preview();
            }
            "down" => prompt.step(1),
            "up" => prompt.step(-1),
            "tab" => {
                if let Ask::Option(option) = prompt.ask.clone() {
                    let value = prompt.answer();
                    let before = self.sizes_before.take();
                    if !self.set_option(&option, &value) && before.is_some() {
                        self.ask_again(option, value, before);
                        return self.sync();
                    }
                    let (board, unit) = (self.mode() == EditorMode::Pcb, self.ui.status_bar.unit());
                    let Ok(sheet) = self.sheet() else { return };
                    let all = tool_options::typed(&sheet.tools, board);
                    let next = all.iter().position(|o| *o == option).map_or(0, |i| (i + 1) % all.len());
                    if let Some(next) = all.get(next).cloned() {
                        let value = next.value(&mut sheet.tools, unit);
                        self.ask(Ask::Option(next), value);
                        self.sizes_before = before;
                    }
                    self.sync();
                } else if let Ask::Property { id, fields, index } = prompt.ask.clone() {
                    let (value, new_net) = (prompt.answer(), prompt.makes_net());
                    let mut fields = fields;
                    if fields[index].1 != value {
                        let key = if new_net { crate::engine::NEW_NET.to_owned() } else { fields[index].0.clone() };
                        if self.set_property_in_unit(id, key, value.clone()) {
                            fields[index].1 = value;
                        }
                    }
                    let index = (index + 1) % fields.len();
                    let value = fields[index].1.clone();
                    self.ask(Ask::Property { id, fields, index }, value);
                    self.sync();
                }
            }
            _ => {
                if let Some(typed) = typed {
                    // The first key replaces the value there was. Backspace edits it instead.
                    if matches!(
                        prompt.ask,
                        Ask::Option(_)
                            | Ask::Property { .. }
                            | Ask::SheetPage { .. }
                            | Ask::SheetFile { .. }
                            | Ask::TopSheetFile { .. }
                            | Ask::SheetPin { .. }
                            | Ask::Unfold { .. }
                            | Ask::SwapPin { .. }
                            | Ask::ClassName { .. }
                            | Ask::MicrowaveSize(_)
                            | Ask::MicrowaveArcAngle { .. }
                            | Ask::MicrowaveInductorLength { .. }
                            | Ask::MicrowaveInductorValue { .. }
                    ) && !prompt.typed
                    {
                        prompt.value.clear();
                    }
                    prompt.value.push_str(&typed);
                    (prompt.typed, prompt.at) = (true, None);
                    prompt.preview();
                }
            }
        }
    }
    fn palette_key(&mut self, key: &str, typed: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let palette = &mut self.ui.command_palette;
        let count = palette.filtered().len();
        match key {
            "escape" => {
                palette.close();
                self.refocus = true;
            }
            "enter" => {
                let id = palette.filtered().get(palette.selected_index).map(|c| c.id.clone());
                if let Some(id) = id {
                    self.act(UiAction::ExecuteCommand(id), window, cx);
                }
            }
            "down" if count > 0 => palette.selected_index = (palette.selected_index + 1) % count,
            "up" if count > 0 => palette.selected_index = (palette.selected_index + count - 1) % count,
            "backspace" => {
                let mut query = palette.query.clone();
                query.pop();
                palette.set_query(query);
            }
            _ => {
                if let Some(c) = typed {
                    palette.set_query(format!("{}{c}", palette.query));
                }
            }
        }
    }

    pub fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        self.message = None;
        self.ui.status_bar.takeover_banner = None;
        // Anything but a step or a look around gives up a turn by hand.
        let goes_on = matches!(command, Command::Rotate | Command::RotateBack | Command::RotateFreely | Command::ZoomIn | Command::ZoomOut | Command::Fit
            | Command::FitSelection | Command::GridNext | Command::GridPrevious | Command::Units | Command::ResetOrigin | Command::Comment | Command::LineMode(_) | Command::ArcMode(_) | Command::TurnArc | Command::DrawArcs(None));
        if !goes_on {
            self.forget_waiting();
        }
        if !goes_on && let Ok(sheet) = self.sheet() && sheet.tools.turning().is_some() {
            sheet.tools.cancel();
        }
        let drawn = self.sheet().is_ok_and(|s| s.tools.routing());
        let result = match self.sketch_command(command, cx) {
            Some(done) => done,
            None => self.run_inner(command, window, cx),
        };
        self.tend_sketch(cx);
        let on = self.keep_routing(command, drawn);
        self.say(result.and(on));
        self.sync();
        cx.notify();
    }
    fn run_inner(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        use Command::*;
        if let Some(library) = self.libraries.get(&self.mode()).cloned() {
            match command {
                Save => return {
                    // It shows its own reason when it cannot.
                    library.update(cx, |l, cx| l.save(cx));
                    Ok(())
                },
                Undo => return {
                    library.update(cx, |l, cx| l.undo(cx));
                    Ok(())
                },
                Redo => return {
                    library.update(cx, |l, cx| l.redo(cx));
                    Ok(())
                },
                TurnArc => return {
                    library.update(cx, |l, cx| l.turn_arc(cx));
                    Ok(())
                },
                ImportGraphics => return {
                    library.update(cx, |l, cx| l.open_import(cx));
                    Ok(())
                },
                _ => {}
            }
        }
        match command {
            Palette => {
                self.focus.focus(window);
                self.ui.command_palette.open();
            }
            ListHotkeys => self.show_hotkeys_help(window, cx),
            Print => self.open_print(cx)?,
            Export => {
                self.ui.apply_local(&UiAction::OpenExportDialog);
            }
            Units => {
                self.ui.apply_local(&UiAction::ToggleUnits);
                self.sync_library_units(cx);
            }
            ImperialUnits => {
                self.ui.status_bar.set_unit(LengthUnit::In);
                self.sync_library_units(cx);
                self.message = Some("Units: inches".into());
            }
            GridNext => {
                self.ui.status_bar.cycle_grid();
                if let Err(why) = self.remember_grids() {
                    self.message = Some(super::editing::said("Grid changed", Err(why)));
                }
            }
            LineMode(to) => self.choose_lines(to)?,
            ArcMode(to) => self.choose_arcs(to, cx)?,
            DrawArcs(to) => self.draw_arcs(to, window, cx)?,
            SwitchArrows => {
                let said = self.board()?.0.tools.switch_arrows()?;
                self.message = Some(said.into());
            }
            GridPrevious => {
                self.ui.status_bar.step_grid(false);
                if let Err(why) = self.remember_grids() {
                    self.message = Some(super::editing::said("Grid changed", Err(why)));
                }
            }
            GridFast1 | GridFast2 | GridFastCycle => {
                let sheet = self.sheet()?;
                let next = match command {
                    GridFast1 => sheet.view.set_fast_grid_1(),
                    GridFast2 => sheet.view.set_fast_grid_2(),
                    _ => sheet.view.cycle_fast_grid(),
                };
                self.ui.status_bar.grid_mm = next;
                let said = format!("Grid: {}", ui::status_bar::format_grid(next, self.ui.status_bar.unit()));
                let kept = self.remember_grids();
                self.message = Some(super::editing::said(&said, kept));
            }
            Search => self.toggle_search(cx)?,
            ToggleGridOverrides => {
                let sheet = self.sheet()?;
                sheet.view.grid_overrides = !sheet.view.grid_overrides;
                let said = if sheet.view.grid_overrides { "Grid overrides: on" } else { "Grid overrides: off" };
                let kept = self.remember_grids();
                self.message = Some(super::editing::said(said, kept));
            }
            ToggleSmartGuides => {
                self.toggle_smart_guides();
            }
            TogglePolarCoords => {
                self.ui.status_bar.polar_coords = !self.ui.status_bar.polar_coords;
                self.message = Some(
                    if self.ui.status_bar.polar_coords { "Coordinates: polar" } else { "Coordinates: cartesian" }.into(),
                );
            }
            ZoomCenter => {
                if !self.sheet()?.view.center_on_cursor() {
                    self.message = Some("Move pointer over the canvas first".into());
                }
            }
            ZoomTool => {
                let sheet = self.sheet()?;
                if *sheet.tools.mode() == Mode::ZoomArea {
                    sheet.tools.set_mode(Mode::Select);
                } else {
                    sheet.tools.set_mode(Mode::ZoomArea);
                    self.message = Some("Zoom to area · Drag a rectangle, Esc to cancel".into());
                }
            }
            UndoZoom => {
                if !self.sheet()?.view.undo_zoom() {
                    self.message = Some("No previous zoom".into());
                }
            }
            RedoZoom => {
                if !self.sheet()?.view.redo_zoom() {
                    self.message = Some("No zoom to redo".into());
                }
            }
            MagneticSnapActiveLayer | MagneticSnapAllLayers | MagneticSnapToggle => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Magnetic snapping layer mode is only in the board editor".into());
                }
                let sheet = self.sheet()?;
                sheet.view.snap_all_layers = match command {
                    MagneticSnapActiveLayer => false,
                    MagneticSnapAllLayers => true,
                    _ => !sheet.view.snap_all_layers,
                };
                self.message = Some(
                    if sheet.view.snap_all_layers { "Snap: all visible layers" } else { "Snap: active layer only" }.into(),
                );
            }
            Page(mode) => self.enter(mode, cx),
            SplitRight | SplitDown => self.show_beside(tabs::Beside::Same, command == SplitDown, window, cx)?,
            Beside(mode) => self.show_beside(tabs::Beside::Partner(mode), false, window, cx)?,
            NewWindow => self.open_in_window(tabs::Beside::Same, cx)?,
            InWindow(mode) => self.open_in_window(tabs::Beside::Partner(mode), cx)?,
            ClosePane => {
                let id = self.id();
                self.close_leaf(id, window, cx);
            }
            NextPane => self.next_pane(window, cx),
            NextTab | PreviousTab => self.step_tab(command == PreviousTab, cx),
            CloseTab => {
                let at = self.tab_at();
                self.close_tab(at, window, cx);
            }
            Undo => {
                if self.design_blocks.placing_block.is_some()
                    && self.sheet().is_ok_and(|s| s.tools.holding())
                {
                    if let Ok(sheet) = self.sheet() {
                        sheet.tools.cancel();
                        sheet.pasting = None;
                    }
                    self.design_blocks.placing_block = None;
                    self.design_blocks.rearm_repeat = None;
                    self.design_blocks.place_gen = self.design_blocks.place_gen.wrapping_add(1);
                    self.message = None;
                    return Ok(());
                }
                if self.design_blocks.placing_sheet.is_some()
                    && self.sheet().is_ok_and(|s| *s.tools.mode() == Mode::BlockSheet && s.tools.busy())
                {
                    if let Ok(sheet) = self.sheet() {
                        sheet.tools.cancel();
                    }
                    return Ok(());
                }
                // As in KiCad, meanders that are being drawn are given up first.
                if let Ok(sheet) = self.sheet() && sheet.tools.tunes() {
                    sheet.tools.cancel();
                    return Ok(());
                }
                self.history(false)?
            }
            Redo => self.history(true)?,
            Open => self.project.update(cx, |p, cx| p.ask_file(cx)),
            Save => self.save_behind(cx)?,
            SaveAs => self.ask_save_as(cx)?,
            SaveCopy => self.ask_save_copy(cx)?,
            Revert => self.ask_revert(window, cx)?,
            UpgradeFormat => self.ask_upgrade_format(window, cx)?,
            Cut | Copy => {
                self.copy(command == Cut, cx)?;
            }
            CopyText => self.copy_text(cx)?,
            SelectGroup => self.select_group()?,
            SelectConnection => self.select_connection()?,
            SelectUnconnected => self.select_unconnected()?,
            RepeatLast => self.repeat_last()?,
            AutoplaceFields => self.autoplace_fields()?,
            GrabUnconnected => self.grab_unconnected()?,
            MoveEach => self.move_each()?,
            MoveByPoint => self.take_reference(false)?,
            CopyByPoint => self.take_reference(true)?,
            MirrorAbout => self.take_axis()?,
            StartingWidth => self.turn_starting_width()?,
            FirstKey => self.turn_first_key(),
            SquarePads => self.turn_square_pads()?,
            ViaSpan(to) => self.turn_via_spans(to)?,
            SpreadTracks => self.start_spreading()?,
            SpreadDistance(step) => self.change_spreading(step)?,
            NextLayerPair => self.next_pair()?,
            CustomSizes => self.ask_sizes()?,
            TrackCorners(to) => self.bend_tracks(to)?,
            LineWidth { up } => self.step_line_width(up)?,
            BumpStep { spacing, up } => self.step_meanders(spacing, up)?,
            AttemptFinish => _ = self.attempt_finish()?,
            RouteFromEnd => self.route_from_end()?,
            RouteSelected(how) => self.route_selected(how)?,
            SketchRoute => self.sketch_route(false, cx)?,
            SketchSelected => self.sketch_route(true, cx)?,
            NetLines(how) => self.hide_chosen_nets(how)?,
            FindToMove => self.ask_part_to_move()?,
            OptimizeTracks => self.optimize_tracks()?,
            MatchProperties => self.match_properties()?,
            PackToMove => self.pack_to_move()?,
            UnfillAll => self.unfill(true)?,
            MergeZones => self.merge_zones()?,
            CutZone | SimilarZone => self.zone_from(command == CutZone)?,
            CopyZone => self.copy_zone()?,
            AddCorner | RemoveCorner => self.change_corner(command == AddCorner)?,
            MoveExactly => self.open_bulk(bulk::Kind::Move)?,
            PositionRelative => self.open_bulk(bulk::Kind::Relative)?,
            CreateArray => self.open_bulk(bulk::Kind::Array)?,
            ImportGraphics => {
                self.open_bulk(bulk::Kind::Import)?;
                self.ask_drawing(cx);
            }
            SelectNet | DeselectNet => self.select_net(command == SelectNet)?,
            Unroute => self.unroute()?,
            DeleteFull => self.delete_full()?,
            ToggleLock => self.lock(None)?,
            Lock | Unlock => self.lock(Some(command == Lock))?,
            WidthNext | WidthPrevious => self.step_size(false, command == WidthNext)?,
            ViaNext | ViaPrevious => self.step_size(true, command == ViaNext)?,
            LayerNext | LayerPrevious => self.step_layer(command == LayerNext)?,
            TracksToNext | TracksToPrevious => self.step_tracks(command == TracksToNext)?,
            TracksSized => self.size_tracks()?,
            // Ctrl+V is the micro via while a track is drawn, as in KiCad.
            Paste | MicroVia if self.sheet()?.tools.routing() => self.via_by(routing::Sort::Micro, None)?,
            MicroVia | BlindVia => self.via_by(if command == BlindVia { routing::Sort::Blind } else { routing::Sort::Micro }, None)?,
            ViaTo(sort) => self.ask_via(sort)?,
            PasteSpecial if self.sheet()?.tools.routing() => self.stack_at_end()?,
            PasteSpecial => self.open_special(cx)?,
            NetNavigator => self.toggle_net_tree()?,
            FindNet => self.find_net()?,
            NetItem(forward) => self.net_item(forward, cx)?,
            StackHere => self.stack_at_end()?,
            StackPlace => self.place_stack()?,
            StackFrom => self.stack_from()?,
            StitchExclude => self.stitch_exclude()?,
            StitchClear => self.stitch_clear()?,
            RebuildAll => self.rebuild(bulk::stitching::Which::All)?,
            RebuildTuning => self.rebuild(bulk::stitching::Which::Tuning)?,
            RebuildSelected => self.rebuild(bulk::stitching::Which::Selected)?,
            TerminalPad { second } => self.set_terminal_pad(second)?,
            Paste => self.paste(cx)?,
            Label => self.ask(Ask::Label(LabelKind::Local), ""),
            GlobalLabel => self.ask(Ask::Label(LabelKind::Global), ""),
            HierLabel => self.ask(Ask::Label(LabelKind::Hier), ""),
            ClassFlag => self.ask(Ask::Label(LabelKind::Flag), ""),
            Sheet => self.ask_sheet()?,
            SheetPin => self.ask_sheet_pin()?,
            AllSheetPins => self.all_sheet_pins()?,
            CleanSheetPins => self.clean_sheet_pins()?,
            SyncSheetPins => self.open_sync()?,
            NetClass => self.ask_class()?,
            NextUnit => self.place_next_unit()?,
            BusEntry => {
                self.schematic_only()?;
                self.sheet()?.tools.set_mode(Mode::BusEntry);
            }
            Unfold => self.ask_unfold()?,
            SwapPlaces => self.swap_places()?,
            SwapPins => self.ask_swap(false)?,
            OnPins(what) => self.put_on_pins(what)?,
            Delete if self.drop_sheet_pins()? => {}
            SwapPinLabels => self.ask_swap(true)?,
            SwapUnitLabels => self.swap_unit_labels()?,
            ChangeText(to) => self.change_texts(to)?,
            Text => {
                self.board_sizes()?;
                self.ask(Ask::Text, "");
            }
            Picture => self.ask_picture(cx)?,
            DrillMap => self.add_drill_map()?,
            DrillChart => self.hold_table("drill_chart", "drill chart")?,
            StackupTable => self.hold_table("stackup_table", "stackup table")?,
            TextBox | Table | Barcode | Point => {
                match self.mode() {
                    EditorMode::Pcb => self.board_sizes()?,
                    EditorMode::Schematic if !matches!(command, Barcode | Point) => { self.sheet()?; }
                    _ => return Err("Open a board first".into()),
                }
                match command {
                    Table => self.sheet()?.tools.set_mode(Mode::Plate(Plate::Table, String::new())),
                    Point => self.sheet()?.tools.set_mode(Mode::Plate(Plate::Point, String::new())),
                    TextBox => self.ask(Ask::Option(Opt::Written(Some(Plate::TextBox))), ""),
                    _ => self.ask(Ask::Option(Opt::Written(Some(Plate::Barcode))), ""),
                }
            }
            Place => {
                self.sheet()?;
                if self.mode() == EditorMode::Schematic {
                    self.open_symbol_browser(false, cx);
                } else {
                    self.ask(Ask::Part, "");
                }
            }
            UpdatePcb => self.open_update_pcb_dialog(),
            UpdateSchematic => self.open_back_annotation(),
            PlanView => self.plan_action(UiAction::TogglePlanView, cx),
            Comment => self.comment_key(cx)?,
            Find => self.open_find()?,
            FindNext => self.find_next(cx)?,
            FindPrevious => self.find_prev(cx)?,
            GroupItems => self.run_group_op(0)?,
            UngroupItems => self.run_group_op(1)?,
            HighContrastMode => {
                if self.mode() != EditorMode::Pcb {
                    return Err("High contrast mode is only in the board editor".into());
                }
                let sheet = self.sheet()?;
                sheet.scene.active_layer = sheet.layers.iter().find(|l| l.name == sheet.tools.layer).map(|l| l.id);
                sheet.scene.high_contrast = sheet.scene.high_contrast.toggle();
                self.message = Some(format!("High contrast: {}", sheet.scene.high_contrast.label()));
            }
            HighContrastModeCycle => {
                if self.mode() != EditorMode::Pcb {
                    return Err("High contrast mode is only in the board editor".into());
                }
                let sheet = self.sheet()?;
                sheet.scene.active_layer = sheet.layers.iter().find(|l| l.name == sheet.tools.layer).map(|l| l.id);
                sheet.scene.high_contrast = sheet.scene.high_contrast.cycle();
                self.message = Some(format!("High contrast: {}", sheet.scene.high_contrast.label()));
            }
            FlipBoard => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Flip board view is only in the board editor".into());
                }
                let sheet = self.sheet()?;
                sheet.view.flipped = !sheet.view.flipped;
                sheet.tools.flipped = sheet.view.flipped;
                self.message = Some(if sheet.view.flipped { "Board view: flipped" } else { "Board view: normal" }.into());
            }
            TrackDisplayMode | ViaDisplayMode | PadDisplayMode | GraphicOutlines | TextOutlines => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Outline display modes are only in the board editor".into());
                }
                let (bit, name) = match command {
                    TrackDisplayMode => (canvas::sketch::TRACKS, "tracks"),
                    ViaDisplayMode => (canvas::sketch::VIAS, "vias"),
                    PadDisplayMode => (canvas::sketch::PADS, "pads"),
                    GraphicOutlines => (canvas::sketch::GRAPHICS, "graphics"),
                    _ => (canvas::sketch::TEXT, "text"),
                };
                let sheet = self.sheet()?;
                sheet.scene.sketch ^= bit;
                let on = sheet.scene.sketch & bit != 0;
                self.message = Some(format!("Sketch {name}: {}", if on { "on" } else { "off" }));
            }
            LayerAlphaInc | LayerAlphaDec => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Layer opacity is only in the board editor".into());
                }
                let sheet = self.sheet()?;
                let layer_name = sheet.tools.layer.clone();
                let layer_id = sheet
                    .layers
                    .iter()
                    .find(|l| l.name == layer_name)
                    .map(|l| l.id)
                    .ok_or("No active layer")?;
                let default_color = (crate::theme::layer_color_u32(&layer_name) << 8) | 0xff;
                let alpha = sheet.scene.step_layer_alpha(layer_id, default_color, command == LayerAlphaInc);
                let pct = (u32::from(alpha) * 100 + 127) / 255;
                self.message = Some(format!("{layer_name} opacity: {pct}%"));
            }
            RatsnestLineMode => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Ratsnest line mode is only in the board editor".into());
                }
                let sheet = self.sheet()?;
                sheet.scene.curved_ratsnest = !sheet.scene.curved_ratsnest;
                self.message = Some(
                    if sheet.scene.curved_ratsnest { "Ratsnest lines: curved" } else { "Ratsnest lines: straight" }.into(),
                );
            }
            RatsnestModeCycle => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Ratsnest mode is only in the board editor".into());
                }
                let sheet = self.sheet()?;
                let (show_global, label) = if sheet.scene.veiled & canvas::class::RATSNEST != 0 {
                    sheet.scene.veiled &= !canvas::class::RATSNEST;
                    sheet.scene.ratsnest_mode = canvas::RatsnestMode::All;
                    (true, canvas::RatsnestMode::All.label())
                } else if sheet.scene.ratsnest_mode == canvas::RatsnestMode::All {
                    sheet.scene.ratsnest_mode = canvas::RatsnestMode::Visible;
                    (true, canvas::RatsnestMode::Visible.label())
                } else {
                    // Retain Visible when cycled off (pcb_control.cpp:454-464) so showRatsnest restores Visible.
                    sheet.scene.veiled |= canvas::class::RATSNEST;
                    (false, "Off")
                };
                if let Some(obj) = self.ui.layers.objects.iter_mut().find(|o| o.name == "Ratsnest") {
                    obj.visible = show_global;
                }
                self.message = Some(format!("Ratsnest: {label}"));
            }
            LocalRatsnestTool => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Local ratsnest is only in the board editor".into());
                }
                let sheet = self.sheet()?;
                if sheet.tools.selection.is_empty() {
                    if !sheet.scene.local_ratsnest_ids.is_empty() {
                        sheet.scene.local_ratsnest_ids.clear();
                        self.message = Some("Local ratsnest: cleared".into());
                    } else {
                        self.message = Some("Select items to toggle local ratsnest".into());
                    }
                } else {
                    // Match KiCad `BOARD_INSPECTION_TOOL::LocalRatsnestTool`: store strictly per-pad
                    // flags in `local_ratsnest_ids`, expanding a footprint body click to all of its
                    // pads ordered by file index (`Document::pad_place`) and setting every pad to
                    // the inverse of pad 0.
                    let selection: Vec<u64> = sheet.tools.selection.iter().copied().collect();
                    let mut changed = false;
                    for id in selection {
                        if crate::engine::is_pad(id) {
                            if !sheet.scene.local_ratsnest_ids.remove(&id) {
                                sheet.scene.local_ratsnest_ids.insert(id);
                            }
                            changed = true;
                        } else {
                            let items = sheet.scene.items();
                            let mut pads: Vec<(usize, u64)> = Vec::new();
                            let mut seen = HashSet::new();
                            for &(shape_idx, piece_id) in sheet.scene.pieces.iter() {
                                if !crate::engine::is_pad(piece_id) || !seen.insert(piece_id) {
                                    continue;
                                }
                                if items.get(shape_idx as usize).is_some_and(|it| it.id == id) {
                                    let file_idx = sheet.doc.pad_place(piece_id).map(|(_, idx)| idx).unwrap_or(usize::MAX);
                                    pads.push((file_idx, piece_id));
                                }
                            }
                            pads.sort_by_key(|&(file_idx, pid)| (file_idx, pid));
                            if let Some(&(_, first_pad)) = pads.first() {
                                let enable = !sheet.scene.local_ratsnest_ids.contains(&first_pad);
                                for &(_, pid) in &pads {
                                    if enable {
                                        sheet.scene.local_ratsnest_ids.insert(pid);
                                    } else {
                                        sheet.scene.local_ratsnest_ids.remove(&pid);
                                    }
                                }
                                changed = true;
                            }
                        }
                    }
                    if changed {
                        self.message = Some("Local ratsnest: toggled for selection".into());
                    }
                }
            }
            NetColorModeCycle => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Net color mode is only in the board editor".into());
                }
                let sheet = self.sheet()?;
                let next = sheet.scene.net_color_mode.cycle();
                sheet.scene.net_color_mode = next;
                sheet.refresh_net_colors();
                self.message = Some(format!("Net colors: {}", next.label()));
            }
            ZoneDisplayFilled
            | ZoneDisplayOutlines
            | ZoneDisplayFractured
            | ZoneDisplayTriangulated
            | ZoneDisplayToggle => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Zone display mode is only in the board editor".into());
                }
                let sheet = self.sheet()?;
                let next = match command {
                    ZoneDisplayFilled => canvas::ZoneDisplayMode::Filled,
                    ZoneDisplayOutlines => canvas::ZoneDisplayMode::Outlines,
                    ZoneDisplayFractured => canvas::ZoneDisplayMode::Fractured,
                    ZoneDisplayTriangulated => canvas::ZoneDisplayMode::Triangulated,
                    ZoneDisplayToggle => {
                        if sheet.scene.zone_display == canvas::ZoneDisplayMode::Filled {
                            canvas::ZoneDisplayMode::Outlines
                        } else {
                            canvas::ZoneDisplayMode::Filled
                        }
                    }
                    _ => unreachable!(),
                };
                sheet.scene.zone_display = next;
                self.message = Some(format!("Zones: {}", next.label()));
            }
            CursorStep { dx, dy, fast } => {
                let mode = self.mode();
                let sheet = self.sheet()?;
                let sel_ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
                let step_grid = if mode == EditorMode::Schematic {
                    schematic_selection_cursor_grid(
                        &mut sheet.doc,
                        &sel_ids,
                        sheet.grid_overrides,
                        sheet.view.grid_overrides,
                        sheet.view.active_grid_mm(),
                    )
                } else {
                    selection_cursor_grid(
                        mode,
                        &sheet.scene,
                        &sel_ids,
                        sheet.grid_overrides,
                        sheet.view.grid_overrides,
                        sheet.view.active_grid_mm(),
                    )
                };
                sheet.view.magnet = None;
                let sel_bounds = (!sheet.view.keyboard_cursor && !sheet.tools.busy() && !sel_ids.is_empty())
                    .then(|| sheet.scene.bounds_of(&sel_ids))
                    .flatten();
                sheet.view.cursor = cursor_step_start_point(
                    sheet.view.cursor,
                    sheet.view.keyboard_cursor,
                    sheet.tools.busy(),
                    sel_bounds,
                );
                sheet.view.keyboard_cursor = true;
                let raw_next = sheet.view.step_cursor_by(dx, dy, fast, step_grid);
                let target = if step_grid.is_finite() && step_grid > 0. {
                    std::array::from_fn(|i| {
                        ((raw_next[i] - sheet.view.grid_at[i]) / step_grid).round() * step_grid
                            + sheet.view.grid_at[i]
                    })
                } else {
                    raw_next
                };
                sheet.view.cursor = Some(target);
                let threshold = 4. / sheet.view.px_per_mm();
                sheet.tools.moved_to(target, target, threshold);
                let drag_err = (mode != EditorMode::Schematic).then(|| sheet.drag_along().err()).flatten();
                let guided = sheet.tools.guided();
                if let Some(why) = drag_err {
                    self.message = Some(why);
                }
                if guided
                    && let Ok((sheet, filter)) = self.picked()
                {
                    let (tools, mut pick) = sheet.picking(filter);
                    tools.guide(target, &mut pick);
                    if pick.error.is_some() {
                        self.message = pick.error;
                    }
                }
            }
            CursorClick => self.cursor_click(false, cx)?,
            CursorDblClick => self.cursor_click(true, cx)?,
            ShowDatasheet => self.show_datasheet(cx),
            EditInEditor => self.edit_in_editor(cx),
            EditInLibrary => self.edit_in_library_editor(cx),
            ClearLocalRatsnest => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Dynamic ratsnest is only in the PCB editor".into());
                }
                let sheet = self.sheet()?;
                sheet.hide_dynamic_ratsnest();
                self.message = Some("Dynamic ratsnest hidden".into());
            }
            ToggleBoundingBoxes => {
                let sheet = self.sheet()?;
                sheet.scene.draw_bounding_boxes = !sheet.scene.draw_bounding_boxes;
                self.message = Some(
                    if sheet.scene.draw_bounding_boxes { "Bounding boxes: on" } else { "Bounding boxes: off" }.into(),
                );
            }
            ShowErcErrors | ShowErcWarnings | ShowErcExclusions => {
                if self.mode() != EditorMode::Schematic {
                    return Err("ERC marker visibility is only in the schematic editor".into());
                }
                let (label, on) = match command {
                    ShowErcErrors => {
                        self.erc_vis.errors = !self.erc_vis.errors;
                        ("ERC errors", self.erc_vis.errors)
                    }
                    ShowErcWarnings => {
                        self.erc_vis.warnings = !self.erc_vis.warnings;
                        ("ERC warnings", self.erc_vis.warnings)
                    }
                    _ => {
                        self.erc_vis.exclusions = !self.erc_vis.exclusions;
                        ("ERC exclusions", self.erc_vis.exclusions)
                    }
                };
                self.refresh_erc_canvas_markers(cx);
                self.message = Some(format!("{label}: {}", if on { "shown" } else { "hidden" }));
            }
            AnnotateAuto => {
                if self.mode() != EditorMode::Schematic {
                    return Err("Automatic annotation is only in the schematic editor".into());
                }
                self.auto_annotate = !self.auto_annotate;
                if let Ok(sheet) = self.sheet() {
                    sheet.foreseen = None;
                }
                self.message = Some(
                    if self.auto_annotate { "Annotate automatically: on" } else { "Annotate automatically: off" }.into(),
                );
            }
            ToggleCursor => {
                let sheet = self.sheet()?;
                sheet.view.force_cursor = !sheet.view.force_cursor;
                self.message = Some(
                    if sheet.view.force_cursor { "Crosshairs: always shown" } else { "Crosshairs: active tool only" }.into(),
                );
            }
            CursorSmall | CursorFull | Cursor45 => {
                let mode = match command {
                    CursorSmall => canvas::CrosshairMode::Small,
                    Cursor45 => canvas::CrosshairMode::Diag45,
                    _ => canvas::CrosshairMode::Full,
                };
                let sheet = self.sheet()?;
                sheet.view.crosshair = mode;
                self.message = Some(format!("Crosshairs: {}", mode.label()));
            }
            AddToGroup => self.run_group_op(2)?,
            RemoveFromGroup => self.run_group_op(3)?,
            EnterGroup => self.enter_group()?,
            LeaveGroup => self.leave_group()?,
            EditReference => self.quick_edit_symbol_field("Reference")?,
            EditValue => self.quick_edit_symbol_field("Value")?,
            EditFootprint => self.quick_edit_symbol_field("Footprint")?,
            Replace => self.open_replace()?,
            ChangeSymbol => self.open_change_symbol(cx)?,
            UpdateSymbols => self.open_symbols(None)?,
            ChangeFootprint => self.open_change_footprint()?,
            UpdateFootprints => self.open_parts(None)?,
            PlanCorridor => self.plan_action(UiAction::DrawPlan { plane: false }, cx),
            PlanPlane => self.plan_action(UiAction::DrawPlan { plane: true }, cx),
            Highlight => {
                if self.mode() == EditorMode::Schematic {
                    let at = self.sheet()?.view.cursor;
                    self.highlight_on_sheet(at)?;
                } else {
                    let sheet = self.sheet()?;
                    let tol = 5. / sheet.view.px_per_mm();
                    let net = match sheet.view.cursor {
                        Some(at) => match sheet.doc.hit_seen(at, tol, &sheet.scene)? {
                            Some(id) => sheet
                                .doc
                                .properties(id)?
                                .into_iter()
                                .find(|p| p.0 == "Net")
                                .map(|p| p.1)
                                .filter(|s| !s.is_empty()),
                            None => None,
                        },
                        None => None,
                    };
                    let shown = sheet.highlight_mem.highlight_cursor(net.as_deref()).to_vec();
                    sheet.highlight_many(&shown)?;
                    self.ui.layers.highlighted_net = shown.first().cloned();
                }
            }
            ToggleNetHighlight => {
                if self.mode() == EditorMode::Schematic {
                    let entry = self.sheet()?.sch_highlight.toggle_current().cloned();
                    self.apply_sch_highlight_entry(entry.as_ref())?;
                } else {
                    let sheet = self.sheet()?;
                    let shown = sheet.highlight_mem.toggle_current().to_vec();
                    sheet.highlight_many(&shown)?;
                    self.ui.layers.highlighted_net = shown.first().cloned();
                }
            }
            ToggleLastNetHighlight => {
                if self.mode() == EditorMode::Schematic {
                    let entry = self.sheet()?.sch_highlight.toggle_last().cloned();
                    self.apply_sch_highlight_entry(entry.as_ref())?;
                } else {
                    let sheet = self.sheet()?;
                    let shown = sheet.highlight_mem.toggle_last().to_vec();
                    sheet.highlight_many(&shown)?;
                    self.ui.layers.highlighted_net = shown.first().cloned();
                }
            }
            ClearHighlight => {
                self.sheet()?.clear_highlight()?;
                self.ui.layers.highlighted_net = None;
            }
            FillZones => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Only a board has zones".into());
                }
                self.fill_zones(None, None, 0, cx);
            }
            Properties => self.open_bulk(bulk::Kind::Own)?,
            Increment { by, place } => self.increment(by, place)?,
            _ => {
                if command == StepBack && self.unroute_segment()? {
                    return Ok(());
                }
                let turns = matches!(command, Rotate | RotateBack | RotateFreely | Flip | FlipVertical);
                // A new part that is being placed is turned itself, whatever lies under it.
                let taken = turns && !self.sheet()?.tools.places() || matches!(command, Delete | Move | Drag | DragFree | MirrorAcross | MirrorDown);
                if taken {
                    self.leave_locked()?;
                }
                let edits = self.tool_command(command, window)?;
                if matches!(command, Cancel)
                    || !self.sheet().is_ok_and(|s| s.tools.holding())
                {
                    self.design_blocks.placing_block = None;
                    self.design_blocks.rearm_repeat = None;
                    if matches!(command, Cancel) {
                        self.design_blocks.place_gen = self.design_blocks.place_gen.wrapping_add(1);
                    }
                }
                if matches!(command, Cancel)
                    || !self.sheet().is_ok_and(|s| *s.tools.mode() == Mode::BlockSheet)
                {
                    self.design_blocks.placing_sheet = None;
                }
                self.apply(&edits)?;
                self.after_zone(&edits);
            }
        }
        Ok(())
    }
    /// Commands that act on the open sheet's tools or camera.
    fn tool_command(&mut self, command: Command, window: &Window) -> Result<Vec<Edit>, String> {
        use Command::*;
        if command == Cancel && self.constraint_pick.take().is_some() {
            self.message = Some("Cancelled geometric constraint".into());
            return Ok(vec![]);
        }
        if command == Cancel && self.cancel_sub_grid_place() {
            return Ok(vec![]);
        }
        let schematic = self.mode() == EditorMode::Schematic;
        // A symbol has only quarter turns.
        let own = if schematic { Default::default() } else { self.editing };
        let (sheet, filter) = self.picked()?;
        let turn = matches!(command, Rotate | RotateBack | RotateFreely);
        let mut stands = None;
        let center = if (turn || matches!(command, Flip | FlipVertical | MirrorAcross | MirrorDown)) && *sheet.tools.mode() == Mode::Select && !sheet.tools.holding() && sheet.tools.turning().is_none() {
            if schematic && matches!(command, Flip | FlipVertical) && let Some(dragged) = sheet.tools.dragged() {
                if let Ok(pulled) = sheet.doc.pulled(&dragged) {
                    sheet.tools.pull(pulled);
                }
            }
            let pulled_for_mirror = if schematic && matches!(command, Flip | FlipVertical) {
                sheet.tools.pulled_ids().map(|s| s.to_vec())
            } else {
                None
            };
            let (tools, mut pick) = sheet.picking(filter);
            let ids = tools.chosen(&mut pick);
            let ordered = tools.in_order();
            if turn && !schematic && !ids.is_empty() {
                stands = Some(sheet.doc.orientation(&ordered)?);
            }
            let pivot_ids = pulled_for_mirror.as_deref().unwrap_or(&ids);
            if pivot_ids.is_empty() { None } else { sheet.pivot(pivot_ids, turn)? }
        } else {
            None
        };
        if command == Command::Cancel {
            sheet.children.clear();
            sheet.construction = None;
        }
        let net = match sheet.tools.selection.first().copied().filter(|_| matches!(command, Zone | StitchArea)) {
            Some(id) => sheet.doc.properties(id)?.into_iter().find(|p| p.0 == "Net").map(|p| p.1).filter(|n| !n.is_empty()),
            None => None,
        };
        if matches!(command, Flip | FlipVertical) {
            let other = |l: &str| l.strip_prefix("F.").map(|r| format!("B.{r}")).or_else(|| Some(format!("F.{}", l.strip_prefix("B.")?)));
            sheet.tools.far = sheet.layers.iter().filter_map(|l| {
                let far = other(&l.name)?;
                Some((l.id, sheet.layers.iter().find(|l| l.name == far)?.color))
            }).collect();
        }
        let (seen, near) = (sheet.view.cursor, 3. / sheet.view.px_per_mm());
        let cursor = seen.unwrap_or_default();
        let style = matches!(command, Dimension | Line | Zone | RuleArea).then(|| dimensions::Style::of(sheet.doc.path()));
        let direct_layer = (!schematic && matches!(command, FrontLayer | BackLayer | InnerLayer(_)))
            .then(|| direct_copper_layer_target(command, &sheet.layers));
        let (tools, mut pick) = sheet.picking(filter);
        let (mut edits, mut left_alone) = (vec![], None);
        match command {
            Cancel if tools.bending() => edits = tools.finish(),
            Cancel => tools.cancel(),
            Finish => edits = tools.finish_here(&mut pick),
            StepBack => tools.step_back(),
            Skip => _ = tools.skip(),
            Delete => edits = tools.delete(&mut pick),
            Move => tools.pick_up(false, false, &mut pick),
            Drag => tools.pick_up(true, false, &mut pick),
            DragFree => tools.pick_up_free(&mut pick),
            Duplicate => tools.pick_up(false, true, &mut pick),
            Rotate => edits = tools.rotate(own.step, center, stands, &mut pick),
            RotateBack => edits = tools.rotate(-own.step, center, stands, &mut pick),
            RotateFreely => {
                if let (Some(pivot), Some(at)) = (center, stands) {
                    // Nearer than that a pixel would swing it wildly.
                    tools.turn_freely(pivot, at, seen.filter(|p| (p[0] - pivot[0]).hypot(p[1] - pivot[1]) > near));
                }
            }
            Flip => edits = tools.flip(center, own.flip, &mut pick),
            FlipVertical => edits = tools.flip(center, Mirror::Vertical, &mut pick),
            MirrorAcross | MirrorDown if schematic => return Err("X and Y mirror on a sheet".into()),
            MirrorAcross | MirrorDown => {
                let how = if command == MirrorAcross { Mirror::Horizontal } else { Mirror::Vertical };
                (edits, left_alone) = tools.mirror(center, how, &mut pick);
            }
            Wire => tools.set_mode(Mode::Wire { bus: false }),
            Bus => tools.set_mode(Mode::Wire { bus: true }),
            Junction => tools.set_mode(Mode::Junction),
            NoConnect => tools.set_mode(Mode::NoConnect),
            Route => tools.set_mode(Mode::Route),
            RoutePair => tools.set_mode(Mode::Pair),
            TuneLength | TunePair | TuneSkew => {
                if !tools.tune.known {
                    tools.tune.take_up(&bulk::tuning::project_of(pick.doc.path()).unwrap_or_default());
                }
                tools.tune.kind = match command {
                    TunePair => tune::Kind::Pair,
                    TuneSkew => tune::Kind::Skew,
                    _ => tune::Kind::Single,
                };
                tools.set_mode(Mode::Tune);
                tools.guide(cursor, &mut pick);
            }
            Via => tools.via(cursor, &mut pick),
            // While a track is drawn the key puts a via and goes on, as in KiCad.
            LayerToggle if tools.routing() => tools.via(cursor, &mut pick),
            LayerToggle => tools.layer = tools.rules.other_of_pair(&tools.layer),
            TurnArc => tools.turn_arc(),
            Posture => {
                tools.swap_posture();
                tools.guide(cursor, &mut pick);
            }
            RuleArea if schematic => {
                tools.zone.thieving = false;
                tools.zone.keepout = Some(Keepout::default());
                tools.set_mode(Mode::Zone);
            }
            StitchArea => {
                tools.zone.net = net.unwrap_or_else(|| std::mem::take(&mut tools.zone.net));
                tools.set_mode(Mode::Stitching);
            }
            Zone | RuleArea => {
                tools.follow_board(style.unwrap_or_default());
                // On the active layer, whatever it is. On copper it takes the net of what is selected.
                tools.zone.thieving = false;
                tools.zone.layers.retain(|l| *l != tools.layer);
                if command == Zone {
                    tools.zone.net = net.unwrap_or_else(|| std::mem::take(&mut tools.zone.net));
                }
                tools.zone.keepout = (command == RuleArea).then(|| tools.zone.keepout.take().unwrap_or_else(Keepout::default));
                tools.set_mode(Mode::Zone);
            }
            Line => {
                tools.follow_board(style.unwrap_or_default());
                tools.follow_layer();
                tools.set_mode(Mode::Graphic(GraphicKind::Line));
            }
            Measure => tools.set_mode(Mode::Measure),
            Dimension => {
                tools.follow_board(style.unwrap_or_default());
                tools.set_mode(Mode::Dimension(dimensions::Kind::Aligned));
            }
            FrontLayer | BackLayer | InnerLayer(_) if schematic => return Err("This works on a board".into()),
            FrontLayer | BackLayer | InnerLayer(_) => match direct_layer {
                Some(Ok(next)) => {
                    if tools.routing() {
                        tools.go_to(next, cursor, &mut pick);
                    } else {
                        tools.layer = next;
                    }
                }
                Some(Err(why)) => left_alone = Some(why),
                None => {}
            },
            SelectAll => {
                let all = [f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY];
                tools.selection = pick.within(all, true).into_iter().collect();
            }
            _ => {}
        }
        if let Some(e) = pick.error.take() {
            return Err(e);
        }
        match command {
            Fit => sheet.view.fit(sheet.scene.bounds()),
            FitSelection => sheet.view.fit(sheet.scene.selection_bounds().unwrap_or(sheet.scene.bounds())),
            ZoomIn | ZoomOut => {
                let factor = if command == ZoomIn { 1.3 } else { 1. / 1.3 };
                sheet.view.zoom(window.mouse_position(), factor);
            }
            ResetOrigin => sheet.view.origin = sheet.view.cursor.map_or([0.; 2], |c| sheet.view.snap(c)),
            _ => {}
        }
        if left_alone.is_some() {
            self.message = left_alone;
        }
        Ok(edits)
    }

    /// A click in the chrome.
    fn act(&mut self, action: UiAction, window: &mut Window, cx: &mut Context<Self>) {
        self.message = None;
        if !matches!(action, UiAction::ZoomIn | UiAction::ZoomOut) {
            self.forget_waiting();
        }
        self.focus.focus(window);
        self.refocus = true;
        match action {
            UiAction::SwitchMode(mode) => self.enter(mode, cx),
            UiAction::SelectTool(tool) => return self.run(tool_command(tool), window, cx),
            UiAction::ExecuteCommand(id) => {
                self.ui.command_palette.close();
                if self.spice_sim.is_open && !id.starts_with("sim.") {
                    self.say(Err(
                        "Close the SPICE Simulator before running canvas commands.".into(),
                    ));
                    cx.notify();
                    return;
                }
                match id.as_str() {
                    id if id.starts_with("api.plugin.") => {
                        let result = self.invoke_plugin(id, window, cx);
                        self.say(result);
                        cx.notify();
                        return;
                    }
                    "sch.place_power" => {
                        self.open_symbol_browser(true, cx);
                        cx.notify();
                        return;
                    }
                    "sch.hierarchy" => {
                        self.toggle_tree();
                        cx.notify();
                        return;
                    }
                    _ => {}
                }
                match palette(&id) {
                    Some(Entry::Spice) => {
                        self.open_simulator(cx);
                        cx.notify();
                        return;
                    }
                    Some(Entry::PageSettings) => return self.open_page(cx),
                    Some(Entry::Fields) => {
                        let opened = self.open_fields();
                        self.say(opened);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ImportForeign) => return self.open_import_project(cx),
                    Some(Entry::OlderVersion) => {
                        let opened = self.open_older(cx);
                        self.say(opened);
                        cx.notify();
                        return;
                    }
                    Some(Entry::AppendBoard) => {
                        let res = self.append_board(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ImportSheet) => {
                        let res = self.import_sheet(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DrawSheetFromFile) => {
                        let res = self.draw_sheet_from_file(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ExportCmp) => {
                        let res = self.export_footprint_associations(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ImportFpAssignments) => {
                        let res = self.open_import_fp_assignments(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ExportRpt) => {
                        let res = self.export_footprint_report(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::FootprintAssociations) => {
                        let res = self.show_footprint_associations();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DiffFootprint) => {
                        let res = self.diff_footprint();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DiffSymbol) => {
                        let res = self.diff_symbol();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::CheckSymbol) => {
                        let res = self.check_symbol(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::CheckFootprint) => {
                        let res = self.check_footprint(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ShowFootprintUsers) => {
                        let res = self.show_footprint_users(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::LibrarySymbolFields { related_only }) => {
                        let res = self.show_symbol_fields_table(related_only, cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::LibraryFootprintFields) => {
                        let res = self.show_footprint_fields_table(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::FootprintFields { export_tab }) => {
                        let res = self.open_board_fields(export_tab);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ExportBomLegacy) => {
                        let res = self.export_bom_legacy();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::CompareFile(kind)) => {
                        let res = self.compare_with_file_prompt(kind, cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Autoplace { selected_only }) => {
                        let res = self.run_autoplace(selected_only);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::LibraryNav(nav)) => {
                        let res = self.run_library_nav(nav, window, cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ManageLibTable(file)) => {
                        let res = self.open_library_table(file, cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DesignBlocks) => {
                        self.toggle_design_blocks_panel(cx);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DesignBlockProperties) => {
                        let res = self.open_design_block_properties(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DesignBlockDelete) => {
                        let res = self.open_design_block_delete(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DesignBlockPlace) => {
                        let res = self.place_selected_design_block(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DesignBlockPlaceAsSheet) => {
                        let res = self.place_selected_design_block_as_sheet(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DesignBlockSaveSheet) => {
                        let res = self.open_save_sheet_as_design_block(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DesignBlockUpdateFromSheet) => {
                        let res = self.open_update_design_block_from_sheet(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DesignBlockSaveSelection) => {
                        let res = self.open_save_selection_as_design_block(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DesignBlockUpdateFromSelection) => {
                        let res = self.open_update_design_block_from_selection(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DesignBlockPlaceLinked) => {
                        let res = self.place_linked_design_block(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DesignBlockSaveToLinked) => {
                        let res = self.save_to_linked_design_block(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DesignBlockApplyLayout) => {
                        let res = self.apply_design_block_layout(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ConfigurePaths) => {
                        let res = self.open_configure_paths(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ChangeSheet) => {
                        if let Some(tree) = &self.hierarchy.tree {
                            let rows = tree.in_page_order().into_iter().filter(|n| !n.looped && !n.missing)
                                .map(|n| (format!("{} · {}", n.printed_page(), tree.name_path(&n.instance_path)), n.instance_path.clone(), n.file.clone()))
                                .collect();
                            self.ask(Ask::ChangeSheet(rows), "");
                        } else {
                            self.message = Some("Open a schematic first".into());
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SymbolLinks(rescue)) => {
                        let result = self.remap_or_rescue(rescue, window, cx);
                        self.say(result);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Wizard(action)) => {
                        let result = self.wizard_action(action, window, cx);
                        self.say(result);
                        cx.notify();
                        return;
                    }
                    Some(Entry::RemoteSymbols) => {
                        let result = self.ask_remote_symbols();
                        self.say(result);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Team(op)) => {
                        let result = self.team_begin(op);
                        self.say(result);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Chain(op)) => {
                        let result = self.edit_chain(op);
                        self.say(result);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Plugins(show)) => {
                        let result = self.refresh_plugins(show, cx);
                        self.say(result);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Embedded(op)) => {
                        let res = self.embedded_file(op, window, cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Migrate3DModels) => {
                        let res = self.open_migrate_3d_models(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::RouterSettings) => {
                        let res = self.open_router_settings();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::DiffPairDimensions) => {
                        let res = self.open_diff_pair_dimensions();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::TuneSettings) => {
                        let res = self.open_tune_settings();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::SchematicSetup) => {
                        let res = self.open_schematic_setup();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::BusSyntaxHelp) => {
                        let res = self.show_bus_syntax_help();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ListHotkeys) => {
                        self.show_hotkeys_help(window, cx);
                        return;
                    }
                    Some(Entry::CompareHistory) => {
                        let res = self.compare_with_history(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Search) => {
                        let res = self.toggle_search(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::VersionControl) => {
                        let res = self.toggle_version_control(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Rescue) => {
                        let res = self.rescue_autosave(window, cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Help(link)) => {
                        self.open_help(link, cx);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Plan(choice)) => {
                        let res = self.plan_choice(choice, cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::About) => {
                        self.show_about_dialog(window, cx);
                        return;
                    }
                    Some(Entry::ExportFootprints) => {
                        self.export_board_footprints(cx);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ExportSymbols) => {
                        let res = self.export_symbols_to_library(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ExportDrawingToClipboard) => {
                        match self.export_drawing_to_clipboard(cx) {
                            Ok(msg) => self.message = Some(msg),
                            Err(err) => self.say(Err(err)),
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::ExcludeMarker) => {
                        match self.exclude_selected_marker(cx) {
                            Ok(msg) => self.message = Some(msg),
                            Err(err) => self.say(Err(err)),
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::CharacteristicsTable) => {
                        let res = self.place_characteristics_table();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Structure(tool)) => {
                        let result = self.start_structure(tool);
                        self.say(result);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Microwave(kind)) => {
                        let res = self.start_microwave_prompt(kind);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::MicrowaveInductor) => {
                        let res = self.start_microwave_inductor();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::MicrowavePolygon) => {
                        let res = self.start_microwave_polygon(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ConvertImageToOutlines) => {
                        let res = self.start_convert_image_to_outlines();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::CopperThievingZone) => {
                        let res = self.start_copper_thieving_zone();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::RepeatLayout) => {
                        let res = self.open_repeat_layout();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::UpdateLinkedLayouts) => {
                        let res = self.update_linked_layouts();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::UnlinkLayout) => {
                        let res = self.unlink_layout();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::GeneratePlacementRuleAreas) => {
                        let res = self.open_generate_placement_rule_areas();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ExpandToMatchingTopology) => {
                        let res = self.expand_selection_to_topology(false);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ExpandToLargestTopology) => {
                        let res = self.expand_selection_to_topology(true);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ImportSpecctraSession) => {
                        let res = self.start_import_specctra_session(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ImportNetlist) => {
                        let res = self.start_import_netlist(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::HighlightNetChain) => {
                        let res = self.highlight_net_chain();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::ClearHighlight) => {
                        let res = self.clear_highlight();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::UpdateNetHighlighting) => {
                        let res = self.update_net_highlighting();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::MarkSimExclusions) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err(
                                "Mark Items Excluded from Simulation is available on schematics only."
                                    .into(),
                            ));
                        } else {
                            self.mark_sim_exclusions = !self.mark_sim_exclusions;
                            self.sync();
                            self.message = Some(format!(
                                "Mark items excluded from simulation: {}",
                                if self.mark_sim_exclusions { "on" } else { "off" }
                            ));
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::ShowOpVoltages) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err(
                                "Show Operating Point Voltages is available on schematics only."
                                    .into(),
                            ));
                        } else {
                            self.show_op_voltages = !self.show_op_voltages;
                            self.message = Some(format!(
                                "Operating point voltages: {}",
                                if self.show_op_voltages { "shown" } else { "hidden" }
                            ));
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::ShowOpCurrents) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err(
                                "Show Operating Point Currents is available on schematics only."
                                    .into(),
                            ));
                        } else {
                            self.show_op_currents = !self.show_op_currents;
                            self.message = Some(format!(
                                "Operating point currents: {}",
                                if self.show_op_currents { "shown" } else { "hidden" }
                            ));
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimToggleLegend) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else {
                            let on = self.spice_sim.toggle_legend();
                            self.message = Some(format!(
                                "Simulator legend: {}",
                                if on { "shown" } else { "hidden" }
                            ));
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimToggleCursors) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else {
                            let on = self.spice_sim.toggle_cursors();
                            self.message = Some(format!(
                                "Simulator cursors: {}",
                                if on { "shown" } else { "hidden" }
                            ));
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimToggleTrackCursor) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else {
                            let on = self.spice_sim.toggle_track_cursor();
                            self.message = Some(format!(
                                "Simulator track cursor: {}",
                                if on { "on" } else { "off" }
                            ));
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimToggleSmithChart) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else {
                            match self.spice_sim.toggle_smith_chart() {
                                Ok(on) => {
                                    self.message = Some(format!(
                                        "Simulator Smith chart: {}",
                                        if on { "on" } else { "off" }
                                    ));
                                }
                                Err(e) => self.say(Err(e)),
                            }
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimEditAnalysis) => {
                        let res = self.open_sim_analysis();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimUserDefinedSignals) => {
                        let res = self.open_sim_user_signals();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimToggleDottedSecondary) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else {
                            let on = self.spice_sim.toggle_dotted_secondary();
                            self.message = Some(format!(
                                "Simulator secondary traces: {}",
                                if on { "dotted" } else { "solid" }
                            ));
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimToggleDarkModePlots) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else {
                            let on = self.spice_sim.toggle_dark_mode_plots();
                            self.message = Some(format!(
                                "Simulator plots: {}",
                                if on { "dark mode" } else { "light mode" }
                            ));
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimRun) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else {
                            if !self.spice_sim.is_open {
                                self.open_simulator(cx);
                            }
                            self.run_spice_simulation(cx);
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimStop) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else if self.spice_sim.running {
                            self.stop_spice_simulation();
                            self.message = Some("SPICE simulation stopped.".into());
                        } else {
                            self.message = Some("No SPICE simulation is running.".into());
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimProbe) => {
                        let res = self.start_sim_probe(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimTune) => {
                        let res = self.start_sim_tune(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimExportCsv) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else if self.spice_sim.source_schematic.as_ref()
                            != self.schematic_root_path().as_ref()
                        {
                            self.say(Err(
                                "Run simulation on the active schematic before exporting.".into(),
                            ));
                        } else {
                            match self.spice_sim.export_csv() {
                                Ok(path) => {
                                    self.message = Some(format!("Exported {}", path.display()));
                                }
                                Err(err) => self.say(Err(err)),
                            }
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimExportPng) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else if self.spice_sim.source_schematic.as_ref()
                            != self.schematic_root_path().as_ref()
                        {
                            self.say(Err(
                                "Run simulation on the active schematic before exporting.".into(),
                            ));
                        } else {
                            match self.spice_sim.export_png() {
                                Ok(path) => {
                                    self.message = Some(format!("Exported {}", path.display()));
                                }
                                Err(err) => self.say(Err(err)),
                            }
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimExportToClipboard) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else if self.spice_sim.source_schematic.as_ref()
                            != self.schematic_root_path().as_ref()
                        {
                            self.say(Err(
                                "Run simulation on the active schematic before exporting.".into(),
                            ));
                        } else {
                            match self.spice_sim.render_plot_png_bytes() {
                                Ok(bytes) => {
                                    cx.write_to_clipboard(ClipboardItem::new_image(
                                        &gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes),
                                    ));
                                    let msg = "Copied plot PNG to clipboard".to_string();
                                    self.spice_sim.set_export_notice(true, msg.clone());
                                    self.message = Some(msg);
                                }
                                Err(err) => self.say(Err(err)),
                            }
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimExportPlotToSchematic) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else if self.spice_sim.source_schematic.as_ref()
                            != self.schematic_root_path().as_ref()
                        {
                            self.say(Err(
                                "Run simulation on the active schematic before exporting.".into(),
                            ));
                        } else if self.sheet().is_ok_and(|s| sheet_busy_for_insert(&s.tools)) {
                            self.say(Err("Finish the active schematic tool first.".into()));
                        } else {
                            match self.spice_sim.render_plot_png_bytes() {
                                Ok(bytes) => {
                                    let sexpr = crate::editors::schematic_dialogs::spice_plot_to_schematic_image_sexpr(&bytes);
                                    cx.write_to_clipboard(ClipboardItem::new_string(sexpr.clone()));
                                    match self.hold_clip(sexpr) {
                                        Ok(()) => {
                                            self.spice_sim.is_open = false;
                                            self.cancel_spice_simulation();
                                            self.message = Some(
                                                "Click on the schematic to place the exported plot."
                                                    .into(),
                                            );
                                        }
                                        Err(err) => {
                                            self.spice_sim.set_export_notice(false, err.clone());
                                            self.say(Err(err));
                                        }
                                    }
                                }
                                Err(err) => self.say(Err(err)),
                            }
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimToggleSidePanel) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else {
                            let was_open = self.spice_sim.is_open;
                            if !was_open {
                                self.open_simulator(cx);
                            }
                            let on = if was_open {
                                self.spice_sim.toggle_side_panel()
                            } else {
                                self.spice_sim.set_side_panel(true);
                                true
                            };
                            self.message = Some(format!(
                                "Simulator side panel: {}",
                                if on { "shown" } else { "hidden" }
                            ));
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimZoomInX) => {
                        if self.mode() != EditorMode::Schematic || !self.spice_sim.is_open {
                            self.say(Err("Open the SPICE Simulator on a schematic first.".into()));
                        } else {
                            self.spice_sim.zoom_in_x();
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimZoomOutX) => {
                        if self.mode() != EditorMode::Schematic || !self.spice_sim.is_open {
                            self.say(Err("Open the SPICE Simulator on a schematic first.".into()));
                        } else {
                            self.spice_sim.zoom_out_x();
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimZoomInY) => {
                        if self.mode() != EditorMode::Schematic || !self.spice_sim.is_open {
                            self.say(Err("Open the SPICE Simulator on a schematic first.".into()));
                        } else {
                            self.spice_sim.zoom_in_y();
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimZoomOutY) => {
                        if self.mode() != EditorMode::Schematic || !self.spice_sim.is_open {
                            self.say(Err("Open the SPICE Simulator on a schematic first.".into()));
                        } else {
                            self.spice_sim.zoom_out_y();
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimUndoZoom) => {
                        if self.mode() != EditorMode::Schematic || !self.spice_sim.is_open {
                            self.say(Err("Open the SPICE Simulator on a schematic first.".into()));
                        } else if !self.spice_sim.undo_zoom() {
                            self.message = Some("No previous simulator zoom state.".into());
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimRedoZoom) => {
                        if self.mode() != EditorMode::Schematic || !self.spice_sim.is_open {
                            self.say(Err("Open the SPICE Simulator on a schematic first.".into()));
                        } else if !self.spice_sim.redo_zoom() {
                            self.message = Some("No undone simulator zoom state.".into());
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimOpenWorkbook) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                            cx.notify();
                            return;
                        }
                        if !self.spice_sim.is_open {
                            self.open_simulator(cx);
                        }
                        let expected_root = self.schematic_root_path();
                        let prompt = cx.prompt_for_paths(PathPromptOptions {
                            files: true,
                            directories: false,
                            multiple: false,
                            prompt: Some("Open SPICE Workbook (.wbk)".into()),
                        });
                        cx.spawn(async move |this, cx| {
                            let chosen = match prompt.await {
                                Ok(Ok(Some(mut paths))) => paths.pop(),
                                _ => None,
                            };
                            let Some(path) = chosen else { return };
                            let text = std::fs::read_to_string(&path);
                            let _ = this.update(cx, |this, cx| {
                                if this.mode() != EditorMode::Schematic
                                    || this.schematic_root_path() != expected_root
                                {
                                    return;
                                }
                                match text {
                                    Ok(contents) => {
                                        match this.spice_sim.load_workbook_json(&contents) {
                                            Ok(msg) => {
                                                this.cancel_spice_simulation();
                                                this.spice_sim.workbook_path = Some(path);
                                                this.message = Some(msg);
                                            }
                                            Err(e) => this.say(Err(e)),
                                        }
                                    }
                                    Err(e) => this.say(Err(format!(
                                        "Cannot read workbook {}: {e}",
                                        path.display()
                                    ))),
                                }
                                cx.notify();
                            });
                        })
                        .detach();
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimSaveWorkbook) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                            cx.notify();
                            return;
                        }
                        if let Some(target) = self.spice_sim.default_workbook_path() {
                            let json = self.spice_sim.save_workbook_json();
                            let expected = self.spice_sim.workbook_expected_bytes(&target).map(|b| b.to_vec());
                            match crate::editors::schematic_dialogs::write_spice_workbook(
                                &target,
                                &json,
                                expected.as_deref(),
                                false,
                            ) {
                                Ok(saved) => {
                                    let msg = format!("Saved workbook {}", saved.display());
                                    self.spice_sim.record_workbook_saved(saved, &json);
                                    self.spice_sim.set_export_notice(true, msg.clone());
                                    self.message = Some(msg);
                                }
                                Err(e) => {
                                    self.spice_sim.set_export_notice(false, e.clone());
                                    self.say(Err(e));
                                }
                            }
                            cx.notify();
                            return;
                        }
                        self.prompt_save_spice_workbook(cx);
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimSaveWorkbookAs) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                            cx.notify();
                            return;
                        }
                        self.prompt_save_spice_workbook(cx);
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimToggleProbes) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else {
                            let was_open = self.spice_sim.is_open;
                            if !was_open {
                                self.open_simulator(cx);
                            }
                            let on = if was_open {
                                self.spice_sim.toggle_probes()
                            } else {
                                self.spice_sim.set_probes(true);
                                true
                            };
                            self.message = Some(format!(
                                "Simulator probes panel: {}",
                                if on { "shown" } else { "hidden" }
                            ));
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimToggleTuner) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else {
                            let was_open = self.spice_sim.is_open;
                            if !was_open {
                                self.open_simulator(cx);
                            }
                            let on = if was_open {
                                self.spice_sim.toggle_tuner()
                            } else {
                                self.spice_sim.set_tuner(true);
                                true
                            };
                            self.message = Some(format!(
                                "Simulator component tuner: {}",
                                if on { "shown" } else { "hidden" }
                            ));
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimShowNetlist) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else {
                            let was_open = self.spice_sim.is_open;
                            if !was_open {
                                self.open_simulator(cx);
                            }
                            let on = if was_open {
                                self.spice_sim.toggle_netlist()
                            } else {
                                self.spice_sim.set_netlist(true);
                                true
                            };
                            self.message = Some(format!(
                                "Simulator SPICE netlist: {}",
                                if on { "shown" } else { "hidden" }
                            ));
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::SimToggleConsole) => {
                        if self.mode() != EditorMode::Schematic {
                            self.say(Err("SPICE Simulator is available on schematics only.".into()));
                        } else {
                            let was_open = self.spice_sim.is_open;
                            if !was_open {
                                self.open_simulator(cx);
                            }
                            let on = if was_open {
                                self.spice_sim.toggle_console()
                            } else {
                                self.spice_sim.set_console(true);
                                true
                            };
                            self.message = Some(format!(
                                "Simulator ngspice console: {}",
                                if on { "shown" } else { "hidden" }
                            ));
                        }
                        cx.notify();
                        return;
                    }
                    Some(Entry::NewLibrary) => {
                        self.open_new_library(true, cx);
                        return;
                    }
                    Some(Entry::AddLibrary) => {
                        self.open_new_library(false, cx);
                        return;
                    }
                    Some(Entry::PinLibrary { pin }) => {
                        self.pin_active_library(pin, cx);
                        return;
                    }
                    Some(Entry::UpdateLocalRatsnest) => {
                        let res = if self.mode() != EditorMode::Pcb {
                            Err("Update Local Ratsnest is only available on boards.".into())
                        } else {
                            self.sheet().and_then(|s| {
                                s.carried = None;
                                s.dynamic_ratsnest_hidden = None;
                                if s.tools.carried().is_none() {
                                    s.show_unrouted(Default::default());
                                }
                                s.show_guides()
                            })
                        };
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::RehatchShapes) => {
                        let res = if self.mode() != EditorMode::Pcb {
                            Err("Rehatch Shapes is only available on boards.".into())
                        } else {
                            self.refresh(EditorMode::Pcb)
                        };
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::RepairBoard) => {
                        let res = self.repair_board(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::TableSelect(scope)) => {
                        let res = self.expand_table_selection(scope);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::TableChooseColumns) => {
                        let res = self.open_select_columns();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::TreeExpandAll) => {
                        let res = self.tree_expand_all();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::TreeCollapseAll) => {
                        let res = self.tree_collapse_all();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::LoadFootprintFromBoard) => {
                        let res = self.load_footprint_from_board(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Collect3DModels) => {
                        let res = self.collect_3d_models();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Extract3DModels) => {
                        let res = self.extract_3d_models();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::EditAssembly) => {
                        let res = self.edit_assembly(cx);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Calculator) => {
                        self.refocus = false;
                        let guest = crate::editors::split::calculator_guest(self.theme, cx);
                        self.group.put(self.id(), false, crate::editors::split::Leaf::Guest(guest), cx);
                        let (group, shown) = (self.group.clone(), self.group.active.get());
                        window.defer(cx, move |window, cx| group.focus(shown, window, cx));
                        cx.notify();
                        return;
                    }
                    Some(Entry::EmSimulator { chosen }) => {
                        let opened = self.open_em_sim(chosen, window, cx);
                        self.say(opened);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Statistics) => {
                        let opened = self.open_statistics(cx);
                        self.say(opened);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Resolution { pair }) => {
                        let opened = self.open_resolution(pair, cx);
                        self.say(opened);
                        self.sync();
                        cx.notify();
                        return;
                    }
                    Some(Entry::Assign) => {
                        let opened = self.open_assign(cx);
                        self.say(opened);
                        cx.notify();
                        return;
                    }
                    Some(Entry::SheetPage) => {
                        let asked = self.ask_page(None);
                        self.say(asked);
                        cx.notify();
                        return;
                    }
                    Some(Entry::AddTopSheet) => {
                        let asked = self.ask_top_sheet();
                        self.say(asked);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Variables) => {
                        let opened = self.open_variables();
                        self.say(opened);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Bulk(bulk::Kind::Point)) if self.mode() == EditorMode::Footprint => {
                        let opened = self.libraries.get(&EditorMode::Footprint)
                            .ok_or_else(|| "No footprint library is open.".to_string())
                            .and_then(|lib| lib.update(cx, |editor, cx| editor.open_move_point(cx)));
                        self.say(opened);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Bulk(kind)) => {
                        let opened = self.open_bulk(kind);
                        self.say(opened);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Origin(origin, back)) => {
                        let done = if back { self.put_origin(origin, [0.; 2]) } else { self.take_origin(origin) };
                        self.say(done);
                        self.sync();
                        cx.notify();
                        return;
                    }
                    Some(Entry::Reshape(act)) => {
                        let done = self.reshape(act);
                        self.say(done);
                        self.sync();
                        cx.notify();
                        return;
                    }
                    Some(Entry::FillSelectedZones) => {
                        self.fill_selected_zones(cx);
                        self.sync();
                        cx.notify();
                        return;
                    }
                    Some(entry @ (Entry::Zone(_) | Entry::Unfill)) => {
                        let done = if let Entry::Zone(to) = entry { self.order_zone(to) } else { self.unfill(false) };
                        self.say(done);
                        self.sync();
                        cx.notify();
                        return;
                    }
                    Some(Entry::Select(action)) => {
                        let done = self.run_board_select(action);
                        self.say(done);
                        self.sync();
                        cx.notify();
                        return;
                    }
                    Some(Entry::QuickEdit(action)) => {
                        let done = self.run_quick_edit(action, cx);
                        self.say(done);
                        self.sync();
                        cx.notify();
                        return;
                    }
                    Some(Entry::Align(op)) => {
                        self.align_selection(op);
                        cx.notify();
                        return;
                    }
                    Some(Entry::CenterBetween(axis)) => {
                        let res = self.begin_center_between(axis);
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::PickGroupMember) => {
                        let res = self.begin_pick_group_member();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::InteractiveOffset) => {
                        let res = self.take_interactive_offset();
                        self.say(res);
                        cx.notify();
                        return;
                    }
                    Some(Entry::Run(command)) => return self.run(command, window, cx),
                    Some(Entry::Act(action)) => return self.act(action, window, cx),
                    None => self.message = Some(format!("{id} is not available")),
                }
            }
            UiAction::Undo => return self.run(Command::Undo, window, cx),
            UiAction::Redo => return self.run(Command::Redo, window, cx),
            UiAction::Save => return self.run(Command::Save, window, cx),
            UiAction::SaveAs => return self.run(Command::SaveAs, window, cx),
            UiAction::ZoomFit => return self.run(Command::Fit, window, cx),
            UiAction::UpdatePcbFromSchematic => {
                self.open_update_pcb_dialog();
                cx.notify();
                return;
            }
            UiAction::NextTheme => {
                let preset = self.theme.preset.next();
                self.apply_theme_all(Theme::from_preset(preset), cx);
                self.events.theme_changed(0, "kicad");
                self.message = Some(match preset.remember() {
                    Ok(()) => format!("{} theme", preset.label()),
                    Err(why) => format!("{} theme, for now only: {why}", preset.label()),
                });
                return;
            }
            UiAction::CrossProbe => {
                self.cross_probe(cx);
                cx.notify();
                return;
            }
            UiAction::OpenBoardSetup => {
                self.open_board_setup();
                cx.notify();
                return;
            }
            UiAction::ZoomIn | UiAction::ZoomOut => {
                if let Ok(sheet) = self.sheet() {
                    let ([x, y], scale) = sheet.view.camera();
                    let factor = if action == UiAction::ZoomIn { 1.3 } else { 1. / 1.3 };
                    sheet.view.set_camera([x, y], scale * factor);
                }
            }
            UiAction::Annotate => {
                self.open_annotate_dialog();
                cx.notify();
                return;
            }
            UiAction::RunErc | UiAction::RunDrc => {
                let mode = if action == UiAction::RunErc { EditorMode::Schematic } else { EditorMode::Pcb };
                self.enter(mode, cx);
                self.check(mode, None, cx);
            }
            UiAction::Export(format) => {
                self.ui.export_dialog.is_open = true;
                return self.export(format, PathBuf::from(self.ui.export_dialog.output_dir.clone()), None, cx);
            }
            UiAction::SetProperty { item_id, key, value } => {
                let value = value.display(crate::engine::LengthUnit::Mm);
                self.set_property(item_id, key, value);
            }
            UiAction::ToggleNetLines(ref net) => {
                let done = self.turn_net(net);
                self.say(done);
            }
            UiAction::HighlightNet(ref net) => {
                let is_sch = self.mode() == EditorMode::Schematic;
                let result = self.sheet().and_then(|s| {
                    let shown = s.highlight_mem.highlight_explicit(net.as_deref()).to_vec();
                    if is_sch {
                        match net.as_deref().filter(|n| !n.is_empty()) {
                            Some(n) => s.sch_highlight.set(net_chain_highlight::SchHighlightEntry::scalar(n)),
                            None => s.sch_highlight.clear(),
                        }
                    }
                    s.highlight_many(&shown)?;
                    if is_sch && let Some(n) = net.as_deref().filter(|n| !n.is_empty()) {
                        s.highlighted_sch_conn = Some(n.to_owned());
                    }
                    Ok(())
                });
                if result.is_ok() {
                    self.ui.apply_local(&action);
                }
                self.say(result);
            }
            UiAction::EditProperty { item_id, key, value } => {
                let value = if value == several::DIFFERENT { String::new() } else { value };
                let ask = Ask::Property { id: item_id, fields: vec![(key, value.clone())], index: 0 };
                self.ask(ask, value);
            }
            UiAction::FocusViolation { id, x_mm, y_mm } => {
                self.ui.apply_local(&action);
                let panel = &self.ui.erc_drc;
                let mode = if panel.kind == ui::ViolationKind::Erc { EditorMode::Schematic } else { EditorMode::Pcb };
                if let Some(sheet) = panel.violations.iter().find(|v| v.id == id).and_then(|v| v.sheet.as_ref()) {
                    self.message = Some(format!("This is on sheet {sheet}: open it from the Project page"));
                    return cx.notify();
                }
                if self.mode() != mode {
                    self.enter(mode, cx);
                }
                if let Some(sheet) = self.sheets.get_mut(&mode) {
                    let scale = sheet.view.px_per_mm().max(20.);
                    sheet.view.set_camera([x_mm, y_mm], scale);
                }
            }
            UiAction::ClearReviewFocus
            | UiAction::ZoomToReviewFocus
            | UiAction::CycleReviewDim
            | UiAction::ToggleReviewNet(_)
            | UiAction::FocusReviewCallout { .. } => self.review_action(action, cx),
            UiAction::TogglePlanView | UiAction::PickPlanItem { .. } | UiAction::DecidePlan(_) | UiAction::DrawPlan { .. } | UiAction::AddPlanNote
            | UiAction::SplitPlanGroup | UiAction::StepPlan { .. } | UiAction::RunPlan(_) => self.plan_action(action, cx),
            UiAction::SetActiveLayer(ref name) => {
                if let Ok(sheet) = self.sheet() {
                    sheet.tools.layer = name.clone();
                }
                self.ui.apply_local(&action);
            }
            _ => {
                self.ui.apply_local(&action);
                if matches!(action, UiAction::ToggleUnits) {
                    self.sync_library_units(cx);
                }
                if matches!(action, UiAction::CycleGrid) {
                    if let Err(why) = self.remember_grids() {
                        self.message = Some(super::editing::said("Grid changed", Err(why)));
                    }
                }
                self.list_nets();
                if matches!(action, UiAction::TogglePanel(ui::PanelId::NetInspector)) {
                    self.inspect_nets();
                }
                self.watch_plan(cx);
                if matches!(action, UiAction::ToggleObjectVisibility(_)) {
                    let veiled = ui::layers_panel::veiled(&self.ui.layers.objects);
                    if let Ok(sheet) = self.sheet() {
                        sheet.scene.veiled = veiled;
                    }
                    if self.mode() == EditorMode::Schematic {
                        self.veil_sheets(veiled);
                    }
                }
                if matches!(action, UiAction::ToggleLayerVisibility(_) | UiAction::ApplyLayerPreset(_)) {
                    let panel = &self.ui.layers;
                    let mode = self.ui.toolbar.mode;
                    if let Some(sheet) = self.sheets.get_mut(&mode) {
                        sheet.scene.hidden = sheet
                            .layers
                            .iter()
                            .filter(|l| !panel.is_layer_visible(&l.name))
                            .map(|l| l.id)
                            .collect();
                    }
                }
            }
        }
        self.sync();
        cx.notify();
    }

    /// Keeps agents out from finding what is under the mouse until it has been changed, and starts
    /// from what is really there.
    fn my_turn(&mut self) -> Option<agents::Turn> {
        let _span = crate::profiler::scope("edit", "my_turn");
        let sheet = self.sheet().ok()?;
        let result = sheet.doc.turn().and_then(|turn| Ok((turn, sheet.catch_up()?)));
        match result {
            Ok((turn, changed)) => {
                self.stale_3d |= changed && self.mode() == EditorMode::Pcb;
                Some(turn)
            }
            Err(e) => {
                self.message = Some(e);
                None
            }
        }
    }
    /// Bring the canvas up to date with agents' edits, off this thread.
    fn follow_later(&mut self, cx: &mut Context<Self>) {
        let mode = self.mode();
        if self.reading || !std::mem::take(&mut self.behind) {
            return;
        }
        let Some(sheet) = self.sheets.get_mut(&mode) else { return };
        // Net class colours can wait until the person has finished an edit.
        let colours_only = !sheet.doc.behind().unwrap_or(true);
        self.reading = true;
        cx.spawn(async move |this, cx| {
            if colours_only {
                cx.background_executor().timer(Duration::from_millis(250)).await;
            }
            let Ok(Some(reader)) = this.update(cx, |this, _| {
                let sheet = this.sheets.get(&mode);
                this.reading = sheet.is_some();
                sheet.map(|s| s.doc.reader())
            }) else { return };
            let began = Instant::now();
            let read = cx.background_executor().spawn(async move { reader.read() }).await;
            let took = began.elapsed();
            let _ = this.update(cx, |this, cx| {
                match (read, this.sheets.get_mut(&mode)) {
                    (Ok(read), Some(sheet)) => sheet.doc.install(read),
                    // Closed meanwhile, or the next look says what is wrong.
                    (Err(e), _) => eprintln!("Reading agents' edits: {e}"),
                    _ => {}
                }
                this.sync();
                this.update_3d(cx);
                this.expire_later(cx);
                cx.notify();
            });
            // Agents waited for the read; leave them as long again.
            cx.background_executor().timer(took.max(Duration::from_millis(4))).await;
            let _ = this.update(cx, |this, cx| {
                this.reading = false;
                this.follow_later(cx);
            });
        })
        .detach();
    }
    fn emit_marker_click_at(&mut self, raw: XY, cx: &App) {
        let mode = self.mode();
        if !matches!(mode, EditorMode::Pcb | EditorMode::Schematic) {
            return;
        }
        // In plan view a click belongs to the plan: no marker under it is clicked as well.
        if mode == EditorMode::Pcb && self.ui.plan.is_open && self.ui.plan.alone {
            return;
        }
        let Some(sheet) = self.sheets.get(&mode) else { return };
        let radius = 10.0 / sheet.view.px_per_mm().max(1e-6);
        let drc_visible = sheet.scene.review.as_ref().is_none_or(|r| r.markers)
            && sheet.scene.veiled & canvas::class::MARKERS == 0;
        let path = sheet.doc.path().to_path_buf();
        let host_key = self.host_marker_key(mode);
        let marker_key = self.marker_key(mode);
        let (active_kicad, root_uuid) = self.active_kicad_sheet_path();
        let main = (self.group.main.entity_id() != self.id())
            .then(|| self.group.main.upgrade())
            .flatten();
        let host_hit = {
            let host_map = main.as_ref().map_or(&self.host_markers, |m| &m.read(cx).host_markers);
            host_key
                .as_ref()
                .and_then(|k| host_map.get(k))
                .and_then(|sets| hit_host_marker(sets, mode, &active_kicad, &root_uuid, raw, radius))
                .map(|m| (m.set.clone(), m.id.clone()))
        };
        if let Some((set, id)) = host_hit {
            let frame = self.frame_at(&path, cx);
            self.events.marker_clicked(frame.as_ref(), &set, &id, None);
            return;
        }
        if !drc_visible {
            return;
        }
        let drc_hit = {
            let drc_map = main.as_ref().map_or(&self.last_markers, |m| &m.read(cx).last_markers);
            marker_key
                .as_ref()
                .and_then(|k| drc_map.get(k))
                .and_then(|ms| hit_drc_marker_filtered(ms, mode, &active_kicad, &root_uuid, self.erc_vis, raw, radius))
                .map(crate::nng::checks::encode_marker)
        };
        if let Some(encoded) = drc_hit {
            let frame = self.frame_at(&path, cx);
            self.events.marker_clicked(frame.as_ref(), "", "", Some(&encoded));
        }
    }
    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let _span = crate::profiler::scope("input", "mouse_down");
        if self.overlaid() {
            return;
        }
        self.note_canvas_input();
        self.leave_search();
        self.focus.focus(window);
        cx.notify();
        self.right_press = None;
        if e.button != MouseButton::Left {
            if e.button == MouseButton::Right && let Ok(sheet) = self.sheet() {
                if sheet.tools.turning().is_some() {
                    sheet.tools.cancel();
                    return self.sync();
                }
                if *sheet.tools.mode() == Mode::ZoomArea {
                    let raw = sheet.view.pointer(e.position);
                    sheet.tools.start_zoom_out(raw);
                    return self.sync();
                }
                if !sheet.tools.busy() && matches!(self.mode(), EditorMode::Pcb | EditorMode::Schematic)
                    && self.comments_available(cx)
                {
                    self.right_press = Some(e.position);
                }
            }
            self.panning = Some(e.position);
            return;
        }
        self.canvas_down = true;
        let _turn = self.my_turn();
        let Ok(sheet) = self.sheet() else { return };
        let raw = sheet.view.pointer(e.position);
        let mut at = sheet.meant(raw, Mods { shift: e.modifiers.shift, ctrl: e.modifiers.secondary() });
        if let Some(snapped) = self.snap_to_board_sub_grid(raw, e.modifiers.shift) {
            at = snapped;
        }
        self.apply_snap_inference(raw, &mut at, e.modifiers.shift, e.modifiers.secondary());
        self.apply_smart_guides(raw, &mut at, e.modifiers.shift, e.modifiers.alt);
        let Ok(sheet) = self.sheet() else { return };
        let mods = Mods { shift: e.modifiers.shift, ctrl: e.modifiers.secondary() };
        sheet.children.clear();
        if self.structure_click(at, e.click_count >= 2) {
            self.canvas_down = false;
            return;
        }
        if self.aim_origin(raw, mods, true, cx) {
            return self.sync();
        }
        if self.sketch_down(raw, mods.shift, e.click_count, cx) {
            return self.sync();
        }
        if self.click_plan(raw, at, mods.shift, e.click_count) {
            return self.sync();
        }
        if self.constraint_pick.is_some() {
            let res = self.handle_constraint_pick_click(raw);
            if let Err(err) = res {
                self.message = Some(err);
            }
            self.sync();
            return cx.notify();
        }
        if self.sub_grid_place.is_some() && self.handle_sub_grid_click(at) {
            self.sync();
            return cx.notify();
        }
        self.emit_marker_click_at(raw, cx);
        self.fit_lines(mods.ctrl);
        let Ok((sheet, filter)) = self.picked() else { return };
        if let Some(gid) = sheet.entered_group
            && !sheet.tools.busy()
        {
            let tol = 5. / sheet.view.px_per_mm();
            let inside = sheet.doc.is_group(gid).unwrap_or(false)
                && sheet
                    .doc
                    .group_leaves(&[gid])
                    .ok()
                    .and_then(|leaves| sheet.scene.bounds_of(&leaves))
                    .is_some_and(|[x0, y0, x1, y1]| {
                        raw[0] >= x0 - tol && raw[0] <= x1 + tol && raw[1] >= y0 - tol && raw[1] <= y1 + tol
                    });
            if !inside {
                sheet.entered_group = None;
            }
        }
        let (tools, mut pick) = sheet.picking(filter);
        let edits = tools.down(raw, at, e.click_count, mods, &mut pick);
        let block_sheet_rect = tools.take_block_sheet_rect();
        let mut error = pick.error;
        let edits = match guard_delete_locked(sheet, edits) {
            Ok(edits) => edits,
            Err(why) => {
                error.get_or_insert(why);
                vec![]
            }
        };
        self.message = error;
        self.commit(edits);
        if let Some((corner, size)) = block_sheet_rect {
            self.open_block_sheet_dialog(corner, size);
        }
        self.point_again();
        let on = self.go_on_routing();
        self.say(on);
        self.sync();
    }
    /// Synthesize a left click (`dbl == false`) or left double-click (`dbl == true`) at the active
    /// cursor (`common.Control.cursorClick` / `cursorDblClick`, `common_tools.cpp:150-177`).
    /// While actively routing or pairing (`tools.routing()`), preserves `Finish` behavior for `Enter`/`End`;
    /// all other phases (idle `Select`, `Phase::Path` wires/shapes, `Phase::Carry` Move, `Phase::Paste` Ctrl+V)
    /// take the real `down` + `up` click at the cursor.
    fn cursor_click(&mut self, dbl: bool, cx: &mut Context<Self>) -> Result<(), String> {
        self.click_from(dbl, Place::Mouse, cx)
    }
    fn click_from(&mut self, dbl: bool, place: Place, cx: &mut Context<Self>) -> Result<(), String> {
        let routing = self.sheet()?.tools.routing();
        if routing {
            let (sheet, filter) = self.picked()?;
            let (tools, mut pick) = sheet.picking(filter);
            let edits = tools.finish_here(&mut pick);
            let mut error = pick.error;
            let edits = match guard_delete_locked(sheet, edits) {
                Ok(edits) => edits,
                Err(why) => {
                    error.get_or_insert(why);
                    vec![]
                }
            };
            self.message = error;
            self.commit(edits);
            let on = self.go_on_routing();
            self.say(on);
            self.sync();
            return Ok(());
        }
        let clicks = if dbl { 2 } else { 1 };
        let mods = Mods::default();
        let (raw, at) = {
            let sheet = self.sheet()?;
            let center = sheet.view.camera().0;
            let (raw, at) = resolve_cursor_click_point(sheet.view.cursor, sheet.view.keyboard_cursor, center, |p| {
                sheet.meant(p, mods)
            });
            sheet.children.clear();
            (if place == Place::Cursor { at } else { raw }, at)
        };
        if self.structure_click(at, dbl) { return Ok(()); }
        if self.aim_origin(raw, mods, true, cx) {
            self.sync();
            return Ok(());
        }
        if self.click_plan(raw, at, mods.shift, clicks) {
            self.sync();
            return Ok(());
        }
        self.emit_marker_click_at(raw, cx);
        self.fit_lines(mods.ctrl);
        let (sheet, filter) = self.picked()?;
        if let Some(gid) = sheet.entered_group
            && !sheet.tools.busy()
        {
            let tol = 5. / sheet.view.px_per_mm();
            let inside = sheet.doc.is_group(gid).unwrap_or(false)
                && sheet
                    .doc
                    .group_leaves(&[gid])
                    .ok()
                    .and_then(|leaves| sheet.scene.bounds_of(&leaves))
                    .is_some_and(|[x0, y0, x1, y1]| {
                        raw[0] >= x0 - tol && raw[0] <= x1 + tol && raw[1] >= y0 - tol && raw[1] <= y1 + tol
                    });
            if !inside {
                sheet.entered_group = None;
            }
        }
        let (tools, mut pick) = sheet.picking(filter);
        let edits = if dbl { tools.end_here(raw, at, mods, &mut pick) } else { tools.down(raw, at, 1, mods, &mut pick) };
        let mut error = pick.error;
        let edits = match guard_delete_locked(sheet, edits) {
            Ok(edits) => edits,
            Err(why) => {
                error.get_or_insert(why);
                vec![]
            }
        };
        self.message = error;
        self.commit(edits);
        let on = self.go_on_routing();
        self.say(on);
        if let Ok((sheet, filter)) = self.picked() {
            let (tools, mut pick) = sheet.picking(filter);
            tools.set_box_end(raw);
            let edits_up = tools.up(at, &mut pick);
            let zoom_rect = tools.take_zoom_rect();
            let block_sheet_rect = tools.take_block_sheet_rect();
            let err = pick.error;
            if let Some((rect, zoom_out)) = zoom_rect {
                sheet.view.zoom_to_rect(rect, zoom_out);
            }
            if err.is_some() {
                self.message = err;
            }
            self.commit(edits_up);
            if let Some((corner, size)) = block_sheet_rect {
                self.open_block_sheet_dialog(corner, size);
            }
            self.point_again();
            self.say_pins();
        }
        self.sync();
        Ok(())
    }
    fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let _span = crate::profiler::scope("input", "mouse_move");
        if self.overlaid() {
            self.panning = None;
            return;
        }
        if e.pressed_button.is_some() {
            self.note_canvas_input();
        }
        if let Some(start) = self.right_press {
            if e.pressed_button == Some(MouseButton::Right) && comment::is_click(start, e.position) {
                return;
            }
            self.right_press = None;
        }
        let zoom_right = e.pressed_button == Some(MouseButton::Right)
            && self.sheets.get(&self.mode()).is_some_and(|s| *s.tools.mode() == Mode::ZoomArea);
        let from = if !zoom_right && matches!(e.pressed_button, Some(MouseButton::Middle | MouseButton::Right)) {
            self.panning.replace(e.position)
        } else {
            self.panning = None;
            None
        };
        let Ok(sheet) = self.sheet() else { return };
        sheet.view.keyboard_cursor = false;
        if let Some(from) = from {
            let d = e.position - from;
            sheet.view.pan([f32::from(d.x) as f64, f32::from(d.y) as f64]);
            self.sync_camera();
            return cx.notify();
        }
        let raw = sheet.view.pointer(e.position);
        let mut at = sheet.meant(raw, Mods { shift: e.modifiers.shift, ctrl: e.modifiers.secondary() });
        if let Some(snapped) = self.snap_to_board_sub_grid(raw, e.modifiers.shift) {
            at = snapped;
        }
        if self.sub_grid_place.is_some() && self.handle_sub_grid_move(at) {
            self.sync();
            return cx.notify();
        }
        self.apply_snap_inference(raw, &mut at, e.modifiers.shift, e.modifiers.secondary());
        self.apply_smart_guides(raw, &mut at, e.modifiers.shift, e.modifiers.alt);
        let Ok(sheet) = self.sheet() else { return };
        if let Some(draft) = sheet.construction.as_mut() {
            draft.hover(at);
            self.sync();
            return cx.notify();
        }
        let threshold = 4. / sheet.view.px_per_mm();
        if self.aim_origin(raw, Mods { shift: e.modifiers.shift, ctrl: e.modifiers.secondary() }, false, cx) {
            self.sync();
            return cx.notify();
        }
        if self.sketch_move(raw, e.pressed_button == Some(MouseButton::Left)) {
            self.sync();
            return cx.notify();
        }
        if self.drag_plan(raw, at, threshold, e.pressed_button == Some(MouseButton::Left)) {
            self.sync();
            return cx.notify();
        }
        let schematic = self.mode() == EditorMode::Schematic;
        let Ok(sheet) = self.sheet() else { return };
        self.fit_lines(e.modifiers.secondary());
        self.see_start(raw, at, Mods { shift: e.modifiers.shift, ctrl: e.modifiers.secondary() }, e.pressed_button.is_none());
        let Ok((sheet, filter)) = self.picked() else { return };
        sheet.tools.moved_to(raw, at, threshold);
        let dragged_cells = {
            let (tools, mut pick) = sheet.picking(filter);
            tools.drag_cells(&mut pick)
        };
        if dragged_cells {
            sheet.scene.selected = sheet.tools.selection.iter().copied().collect();
        }
        if let Some(turn) = sheet.tools.turning_mut() {
            turn.point(raw);
        }
        if let Some(ids) = sheet.tools.dragged() {
            match sheet.doc.pulled(&ids) {
                Ok(pulled) => sheet.tools.pull(pulled),
                Err(why) => self.message = Some(why),
            }
        }
        let Ok(sheet) = self.sheet() else { return };
        if !schematic && let Err(why) = sheet.drag_along() {
            self.message = Some(why);
        }
        let Ok(sheet) = self.sheet() else { return };
        if sheet.tools.guided() {
            if let Ok((sheet, filter)) = self.picked() {
                let (tools, mut pick) = sheet.picking(filter);
                tools.any_way = e.modifiers.secondary();
                tools.guide(raw, &mut pick);
                if pick.error.is_some() {
                    self.message = pick.error;
                }
            }
        }
        self.see_hover(raw, e.pressed_button.is_none());
        if !self.sync_carry() {
            self.sync();
        }
        cx.notify();
    }
    /// Shows where a click would start a wire.
    fn see_start(&mut self, raw: XY, at: XY, mods: Mods, up: bool) {
        let on = self.editing.start_wires && self.mode() == EditorMode::Schematic;
        let Ok((sheet, filter)) = self.picked() else { return };
        let (tools, mut pick) = sheet.picking(filter);
        tools.self_starting = on;
        let idle = on && up && mods == Mods::default() && tools.mode() == &Mode::Select && !tools.busy() && !tools.on_grip(raw, pick.tolerance);
        tools.start = if idle { pick.start_at(raw, at) } else { None };
    }
    fn mouse_up(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let _span = crate::profiler::scope("input", "mouse_up");
        let was_down = std::mem::take(&mut self.canvas_down);
        if self.overlaid() || !was_down {
            return;
        }
        self.note_canvas_input();
        let raw = self.sheet().map(|s| s.view.pointer(e.position));
        if let Ok(raw) = raw && self.sketch_up(raw, cx) {
            self.sync();
            return cx.notify();
        }
        if self.drop_plan() {
            self.sync();
            return cx.notify();
        }
        let _turn = self.my_turn();
        let Ok(sheet) = self.sheet() else { return };
        let raw = sheet.view.pointer(e.position);
        let mods = Mods { shift: e.modifiers.shift, ctrl: e.modifiers.secondary() };
        if self.drop_axis(raw, mods) || self.drop_interactive_offset(raw, mods) || self.drop_inductor(raw, mods) {
            self.sync();
            return cx.notify();
        }
        let Ok((sheet, filter)) = self.picked() else { return };
        let at = sheet.meant(raw, mods);
        let (tools, mut pick) = sheet.picking(filter);
        tools.set_box_end(raw);
        let edits = tools.up(at, &mut pick);
        let zoom_rect = tools.take_zoom_rect();
        let block_sheet_rect = tools.take_block_sheet_rect();
        let err = pick.error;
        if let Some((rect, zoom_out)) = zoom_rect {
            sheet.view.zoom_to_rect(rect, zoom_out);
        }
        if err.is_some() {
            self.message = err;
        }
        self.commit(edits);
        if let Some((corner, size)) = block_sheet_rect {
            self.open_block_sheet_dialog(corner, size);
        }
        self.point_again();
        self.say_pins();
        self.sync();
        cx.notify();
    }
    fn mouse_up_out(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.canvas_down {
            self.mouse_up(e, window, cx);
        }
    }
    fn finish_zoom_out(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        let Ok((sheet, filter)) = self.picked() else { return };
        let raw = sheet.view.pointer(e.position);
        let at = sheet.meant(raw, Mods { shift: e.modifiers.shift, ctrl: e.modifiers.secondary() });
        let (tools, mut pick) = sheet.picking(filter);
        tools.set_box_end(raw);
        let _ = tools.up(at, &mut pick);
        if let Some((rect, zoom_out)) = tools.take_zoom_rect() {
            sheet.view.zoom_to_rect(rect, zoom_out);
        }
        self.sync();
        cx.notify();
    }
    fn pan_up(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.button == MouseButton::Right
            && self.sheets.get(&self.mode()).is_some_and(|s| s.tools.zooming_out())
        {
            return self.finish_zoom_out(e, cx);
        }
        self.panning = None;
        if let Some(start) = self.right_press.take()
            && e.button == MouseButton::Right && comment::is_click(start, e.position)
        {
            self.select_for_comment(start);
            self.comment_menu = Some(e.position);
            cx.notify();
        }
        self.note_canvas_input();
    }
    fn pan_up_out(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.button == MouseButton::Right
            && self.sheets.get(&self.mode()).is_some_and(|s| s.tools.zooming_out())
        {
            return self.finish_zoom_out(e, cx);
        }
        self.right_press = None;
        if self.panning.take().is_some() {
            self.note_canvas_input();
        }
    }
    /// The angle of what is turned by hand, beside it. A click marks it to type another.
    fn angle_field(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let sheet = self.sheets.get(&self.mode())?;
        let turn = sheet.tools.turning()?;
        let theme = &self.theme;
        let [w, h] = sheet.view.size_px()?;
        let at = sheet.view.seen_at(turn.pivot);
        // As far off as what turns reaches at any angle, so that the field stays where it is.
        let far = sheet.scene.bounds_of(&turn.ids).map_or(0., |[x, y, r, b]| {
            [[x, y], [r, y], [r, b], [x, b]].iter().map(|c| (c[0] - turn.pivot[0]).hypot(c[1] - turn.pivot[1])).fold(0., f64::max)
        });
        let off = (far * sheet.view.px_per_mm() / 2f64.sqrt() + 8.).clamp(32., 144.);
        let place = |at: f64, wide: f64, all: f64| {
            let most = (all - wide - 2.).max(2.);
            let first = if at + off > most && at > all / 2. { at - off - wide } else { at + off };
            first.round().clamp(2., most)
        };
        let text = div().flex().items_center().text_color(theme.text());
        let text = match turn.parts() {
            // The first digit takes the place of the angle shown.
            None => text.child(crate::ui::caret::text(turn.readout(), 0)),
            Some([before, marked, after]) => {
                let caret = || div().w(px(1.)).h(px(16.)).relative().bg(theme.accent()).child(crate::ui::caret::mark());
                text.child(before)
                    .child(if marked.is_empty() { caret() } else { {
                        let at = if turn.caret_first() { 0 } else { marked.len() };
                        div().bg(theme.accent()).text_color(theme.on_accent()).child(crate::ui::caret::text(marked, at))
                    } })
                    .child(after)
            }
        };
        Some(
            div()
                .id("angle-field")
                .absolute()
                .left(px(place(at[0], 88., w) as f32))
                .top(px(place(at[1], 28., h) as f32))
                .min_w(px(88.))
                .h(px(28.))
                .px_2()
                .flex()
                .items_center()
                .justify_center()
                .occlude()
                .cursor_text()
                .bg(theme.raise())
                .border_1()
                .border_color(if turn.valid() && !turn.typing() { theme.line() } else if turn.valid() { theme.accent() } else { theme.warn() })
                .child(text.child("°"))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    if let Ok(sheet) = this.sheet() && let Some(turn) = sheet.tools.turning_mut() {
                        turn.select_all();
                    }
                    cx.notify();
                })),
        )
    }
    /// Fast camera-only status update for 120 Hz trackpad pan/zoom/pinch gestures:
    /// pure viewport motion does not alter the document, selection, tools, constraints, or DRC.
    fn sync_camera(&mut self) {
        let _span = crate::profiler::scope("edit", "sync_camera");
        if let Some(sheet) = self.sheets.get(&self.mode()) {
            self.ui.status_bar.zoom_pct = sheet.view.px_per_mm() / 4. * 100.;
        }
    }

    /// Scroll / trackpad pan & zoom following `self.input_prefs` (KiCad defaults, synced with Backplane's `mousecfg`).
    fn scroll(&mut self, e: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let _span = crate::profiler::scope("input", "scroll");
        if self.overlaid() {
            return;
        }
        let t0 = std::time::Instant::now();
        self.note_canvas_input();
        let prefs = self.input_prefs;
        let Ok(sheet) = self.sheet() else { return };
        let (dx, dy, wheel) = match e.delta {
            ScrollDelta::Lines(d) => (d.x as f64, d.y as f64, true),
            ScrollDelta::Pixels(d) => (f32::from(d.x) as f64, f32::from(d.y) as f64, false),
        };
        let ctrl = e.modifiers.control || (cfg!(target_os = "macos") && e.modifiers.platform);
        let step = resolve_scroll(prefs, e.modifiers.shift, ctrl, e.modifiers.alt, wheel, dx, dy);
        match step {
            ScrollStep::Pan(delta) => sheet.view.pan(delta),
            ScrollStep::Zoom(factor) => sheet.view.zoom(e.position, factor),
            ScrollStep::None => return,
        }
        self.sync_camera();
        let dt = t0.elapsed();
        if std::env::var_os("KB_PROFILE_GPU").is_some() && dt.as_micros() > 500 {
            eprintln!("pane scroll step={step:?} total={:.2}ms", dt.as_secs_f64() * 1000.0);
        }
        cx.notify();
    }

    /// Trackpad magnify/pinch gesture (macOS AppKit `PinchEvent`): zoom smoothly at the pointer.
    fn pinch(&mut self, e: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        let _span = crate::profiler::scope("input", "pinch");
        if self.overlaid() {
            return;
        }
        let Some(factor) = resolve_pinch(self.input_prefs, e.delta) else {
            return;
        };
        self.note_canvas_input();
        let Ok(sheet) = self.sheet() else { return };
        sheet.view.zoom(e.position, factor);
        self.sync_camera();
        cx.notify();
    }

    // IPC

    fn serve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let requests = self.ipc.drain_requests();
        // Redrawing the old document would hold up the new one.
        let only_opening =
            !requests.is_empty() && requests.iter().all(|r| matches!(r.command, IpcCommand::Open { .. }));
        for request in requests {
            if self.group.exiting.get() {
                match &request.command {
                    IpcCommand::Raw { .. } => request.reply_ok(json!({"status": 7, "error": "KiCad is closing"})),
                    _ => request.reply_err("KiCad is closing"),
                }
                continue;
            }
            self.handle(request, window, cx);
        }
        if only_opening {
            return;
        }
        for sheet in self.sheets.values_mut() {
            sheet.look = true;
        }
        self.sync();
        self.expire_later(cx);
        self.update_3d(cx);
        cx.notify();
        // Agents may have changed what another pane shows.
        let peers = self.other_panes();
        cx.defer(move |cx| peers.iter().for_each(|p| p.update(cx, |p, cx| p.look_again(cx))));
    }
    fn prompt_save_spice_workbook(&mut self, cx: &mut Context<Self>) {
        let default_path = self.spice_sim.default_workbook_path();
        let dir = default_path
            .as_deref()
            .and_then(Path::parent)
            .filter(|p| p.is_dir())
            .map(Path::to_path_buf)
            .or_else(|| {
                self.schematic_root_path()
                    .and_then(|p| p.parent().map(Path::to_path_buf))
            })
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let suggested = default_path
            .as_deref()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .unwrap_or("simulation.wbk")
            .to_string();
        let expected_root = self.schematic_root_path();
        let json = self.spice_sim.save_workbook_json();
        let prompt = cx.prompt_for_new_path(&dir, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let chosen = match prompt.await {
                Ok(Ok(Some(p))) => p,
                _ => return,
            };
            // Only allow overwrite if the user picked a path that already ended in `.wbk`
            // (so the OS save dialog already confirmed overwriting that exact target). If we
            // have to append `.wbk`, refuse to silently overwrite a pre-existing `<name>.wbk`.
            let had_wbk_ext = chosen
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("wbk"));
            let _ = this.update(cx, |this, cx| {
                if this.mode() != EditorMode::Schematic
                    || this.schematic_root_path() != expected_root
                {
                    return;
                }
                match crate::editors::schematic_dialogs::write_spice_workbook(
                    &chosen,
                    &json,
                    None,
                    had_wbk_ext,
                ) {
                    Ok(saved) => {
                        let msg = format!("Saved workbook {}", saved.display());
                        this.spice_sim.record_workbook_saved(saved, &json);
                        this.spice_sim.set_export_notice(true, msg.clone());
                        this.message = Some(msg);
                    }
                    Err(e) => {
                        this.spice_sim.set_export_notice(false, e.clone());
                        this.say(Err(e));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The circuit simulator, with the schematic that is open.
    fn open_simulator(&mut self, cx: &mut Context<Self>) {
        self.spice_sim_hidden = None;
        let root = self.schematic_root_path();
        if self.spice_sim.switch_root(root) {
            self.cancel_spice_simulation();
            self.op_result_meta = None;
        }
        if self.spice_sim.open() {
            let check = cx.background_executor().spawn(async { SpiceSimState::check_ngspice() });
            cx.spawn(async move |this, cx| {
                let ready = check.await;
                let _ = this.update(cx, |this, cx| {
                    this.spice_sim.checked(ready);
                    if this.spice_sim.is_open {
                        cx.notify();
                    }
                });
            }).detach();
        }
    }
    /// A dialog, a list or a question is over the page.
    fn overlaid(&self) -> bool {
        self.overlaid_except_simulator() || self.spice_sim.is_open
    }

    /// True when any modal other than the SPICE simulator is open (used so `sim.*` IPC
    /// actions such as `stopSimulation` remain reachable while the simulator is open).
    fn overlaid_except_simulator(&self) -> bool {
        self.prompt.is_some()
            || self.ui.command_palette.is_open
            || self.ui.export_dialog.is_open
            || self.symbol_browser.is_open
            || self.annotate_dialog.is_open
            || self.fields.is_some()
            || self.assign.is_some()
            || self.printing.is_some()
            || self.older.is_some()
            || self.importing.is_some()
            || self.statistics.is_some()
            || self.resolution.is_some()
            || self.update_pcb_dialog.is_open
            || self.back_annotation.is_some()
            || self.page_settings.is_some()
            || self.bulk.is_some()
            || self.variables.is_some()
            || self.sync_pins.is_some()
            || self.board_setup.is_open
            || self.design_blocks.has_modal()
    }
    fn handle(&mut self, request: IpcEnvelope, window: &mut Window, cx: &mut Context<Self>) {
        if self.group.exiting.get() {
            return match &request.command {
                IpcCommand::Raw { .. } => request.reply_ok(json!({"status": 7, "error": "KiCad is closing"})),
                _ => request.reply_err("KiCad is closing"),
            };
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if matches!(cmd.as_str(), "plan.select" | "plan.view_state")) {
            return self.route_plan(request, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd == "action.run") {
            return self.route_action(request, window, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd.starts_with("em.")) {
            return self.em_request(request, window, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd == "comment.capture") {
            return self.route_comment(request, window, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd == "document.reload") {
            return self.route_reload(request, window, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd == "checks.run") {
            return self.route_checks(request, window, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd == "checks.markers") {
            return self.route_markers(request, window, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd == "checks.set_host_markers") {
            return self.route_set_host_markers(request, window, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd == "checks.click_marker") {
            return self.route_click_marker(request, window, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd.starts_with("window.")) {
            return self.route_window(request, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd == "frame.show") {
            return self.route_show(request, window, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd == "frame.hide") {
            return self.route_hide(request, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd == "frame.close") {
            return self.route_close(request, window, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd == "items.select") {
            return self.route_select(request, window, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd == "embed.set_theme") {
            return self.route_set_theme(request, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd == "embed.set_chrome") {
            return self.route_set_chrome(request, cx);
        }
        if matches!(&request.command, IpcCommand::Raw { cmd, .. } if cmd == "embed.open_gerbers") {
            return self.route_open_gerbers(request, window, cx);
        }
        if let IpcCommand::Raw { cmd, params } = &request.command
            && let Some(cmd) = crate::ipc::review::command(cmd)
        {
            return self.review_request(cmd, params.clone(), request, cx);
        }
        let Some((request, settled)) = self.for_transaction(request, window, cx) else { return };
        // A document that only another pane has open.
        if !settled
            && let Some(name) = request.document.as_deref()
            && self.target(Some(name), false).is_err()
            && let Some(pane) = self.other_panes().into_iter().find(|p| p.read(cx).target(Some(name), false).is_ok())
        {
            return self.group.in_window_of(pane.entity_id(), window, cx, move |window, cx| pane.update(cx, |p, cx| p.handle(request, window, cx)));
        }
        let result = match request.command.clone() {
            IpcCommand::Open { path } => return self.open(path, Some(request), cx),
            IpcCommand::Export { format, output_dir } => {
                let Some(format) = export_format(&format) else {
                    return request.reply_err(format!("Unknown export format {format}"));
                };
                return self.export(format, output_dir, Some(request), cx);
            }
            // Pouring takes seconds, so nobody waits for it unless it belongs to a transaction.
            IpcCommand::EditApply { op, .. } if op == "fill_zones" && request.tx_id.is_none() => {
                let actor = request.actor.clone().unwrap_or_else(|| "agent".into());
                if self.target(request.document.as_deref(), true) == Ok(EditorMode::Pcb) && actor != HUMAN_ACTOR_ID {
                    return self.fill_zones(Some(actor), Some(request), 0, cx);
                }
                let from = (request.actor.clone(), request.document.clone(), None);
                self.answer_ipc(request.command.clone(), from)
            }
            IpcCommand::RunErc => return self.check(EditorMode::Schematic, Some(request), cx),
            IpcCommand::RunDrc => return self.check(EditorMode::Pcb, Some(request), cx),
            IpcCommand::RenderCapture { mode, out_path, width, height } => {
                return self.capture(&mode, out_path, width, height, request, cx);
            }
            // It tells the nets, too.
            IpcCommand::Raw { cmd, .. } if cmd == "items.get" && self.target(request.document.as_deref(), true) == Ok(EditorMode::Schematic)
                && !self.sheet_names_known(cx) && self.looking_up() =>
            {
                return cx.spawn_in(window, async move |this, cx| {
                    while this.update(cx, |p, _| p.looking_up()).unwrap_or(false) {
                        cx.background_executor().timer(Duration::from_millis(20)).await;
                    }
                    let _ = this.update_in(cx, |p, window, cx| p.handle(request, window, cx));
                }).detach();
            }
            command => {
                let from = (request.actor.clone(), request.document.clone(), request.tx_id);
                self.answer_ipc(command, from)
            }
        };
        match result {
            Ok(value) => request.reply_ok(value),
            Err(e) => request.reply_err(e),
        }
    }
    /// Hold the same reentrant turn as the native IPC bridge across all sheets.
    /// A person may have edited a sheet or taken a lease since staging.
    fn commit_sheets(&mut self, tx: &Transaction) -> Result<(), String> {
        if tx.pending.is_empty() {
            return Ok(());
        }
        let _turn = self.sheets.get_mut(&EditorMode::Schematic).ok_or("Schematic closed")?.doc.turn()?;
        let mut sheets: HashMap<_, _> = self.open_schematics()
            .map(|s| (s.doc.path().to_owned(), s)).collect();
        for p in &tx.pending {
            let sheet = sheets.get_mut(&p.path).ok_or("A transaction sheet was closed")?;
            let _guard = sheet.doc.turn()?;
            if sheet.doc.revision() != p.revision || sheet.doc.written_elsewhere() {
                return Err(format!("{} changed during the transaction", p.path.display()));
            }
            let (ids, area) = sheet.reach(&p.edit);
            sheet.shared.allows(&tx.actor, &ids, area)?;
        }
        let mut applied = Vec::new();
        let result = (|| -> Result<(), String> {
            for p in &tx.pending {
                let sheet = sheets.get_mut(&p.path).unwrap();
                if let Some((project, instance)) = &p.instance {
                    sheet.doc.show_copy(project, instance)?;
                }
                let before = sheet.doc.revision();
                let made = sheet.doc.apply_actor(&tx.actor, &p.edit)?;
                // A no-op created no history entry. Undoing it would pop an earlier edit.
                if sheet.doc.revision() != before {
                    applied.push((p, made));
                }
            }
            Ok(())
        })();
        let mut failures = Vec::new();
        if let Err(reason) = result {
            failures.push(reason);
            for (p, _) in applied.iter().rev() {
                if let Err(e) = sheets.get_mut(&p.path).unwrap().doc.undo_actor(&tx.actor) {
                    failures.push(format!("Rollback failed on {}: {e}", p.path.display()));
                }
            }
        } else {
            for (p, made) in applied {
                let sheet = sheets.get_mut(&p.path).unwrap();
                let area = sheet.reach(&p.edit).1;
                sheet.shared.record(&tx.actor, op_name(&p.edit), made);
                sheet.shared.mark(&tx.actor, area);
            }
        }
        for path in tx.pending.iter().map(|p| &p.path).collect::<HashSet<_>>() {
            if let Err(e) = sheets.get_mut(path).unwrap().refresh() {
                failures.push(format!("Refresh failed on {}: {e}", path.display()));
            }
        }
        if failures.is_empty() { Ok(()) } else { Err(failures.join("; ")) }
    }
    fn close(&mut self, id: u64, actor: &str) -> Result<Transaction, String> {
        match self.transactions.get(&id) {
            Some(tx) if tx.actor == actor => Ok(self.transactions.remove(&id).expect("just found")),
            _ => Err("No such transaction".into()),
        }
    }
    /// The document a request means. One that changes a document must name it when two are open,
    /// so an agent never edits whichever tab the person has turned to.
    fn target(&self, document: Option<&str>, changes: bool) -> Result<EditorMode, String> {
        let modes = [EditorMode::Schematic, EditorMode::Pcb];
        let open = |m: &EditorMode| self.sheets.contains_key(m);
        if let Some(name) = document {
            return modes
                .into_iter()
                .filter(open)
                .find(|m| {
                    let path = self.sheets[m].doc.path();
                    Path::new(name) == path
                        || path.file_name().is_some_and(|f| f == name)
                        || match m {
                            EditorMode::Pcb => matches!(name, "pcb" | "board"),
                            _ => matches!(name, "sch" | "schematic"),
                        }
                })
                .ok_or_else(|| format!("{name} is not open"));
        }
        let mut found = modes.into_iter().filter(open);
        match (found.next(), found.next()) {
            (None, _) => Err("No document is open".into()),
            (Some(only), None) => Ok(only),
            _ if changes => Err("Two documents are open: name one in \"document\"".into()),
            _ if open(&self.mode()) => Ok(self.mode()),
            _ => Ok(EditorMode::Pcb),
        }
    }
    fn answer_ipc(
        &mut self,
        command: IpcCommand,
        (actor, document, tx): (Option<String>, Option<String>, Option<u64>),
    ) -> Result<Value, String> {
        use IpcCommand::*;
        let done = || Ok(json!({}));
        let changes = !matches!(
            command,
            CameraGet | CameraSet { .. } | CameraFit | SelectionGet | SelectionSet { .. } | HighlightSet { .. }
                | HighlightClear | MarkersSet { .. } | MarkersClear | SubscribeEvents { .. }
        );
        // Resolve only known hierarchy nodes, never a caller-supplied file on disk.
        let mut document = document;
        if let EditApply { params, .. } = &command
            && let Some(path) = params.get("sheet_path")
        {
            let path = path.as_str().ok_or("Expected a schematic sheet path")?;
            let tree = self.hierarchy.tree.as_ref().ok_or("No schematic hierarchy is open")?;
            let mut matches = tree.nodes.iter().filter(|n| n.instance_path == path
                || tree.kicad_instance_path(n) == path || n.name == path || n.file == Path::new(path)
                || n.file.file_name().is_some_and(|f| f == path));
            let node = matches.next().ok_or("Unknown schematic sheet")?;
            if matches.next().is_some() {
                return Err("Ambiguous sheet name, specify the instance path".into());
            }
            if let Some(name) = document.as_deref()
                && !sheet_document_matches(tree, node, name)
            {
                return Err("The sheet does not match the requested document".into());
            }
            let (file, instance) = (node.file.clone(), node.instance_path.clone());
            self.activate_schematic_sync(&file, Some(&instance))?;
            document = Some(file.to_string_lossy().into_owned());
        }
        // If IPC names a parked schematic sheet, swap it into the active Schematic slot transparently.
        if let Some(doc_name) = document.as_deref() {
            let parked_match = self
                .parked_schematics
                .keys()
                .find(|p| Path::new(doc_name) == p.as_path() || p.file_name().is_some_and(|f| f == doc_name))
                .cloned();
            if let Some(parked_path) = parked_match {
                let _ = self.activate_parked_schematic(&parked_path, None);
            }
        }
        let target = self.target(document.as_deref(), changes);
        macro_rules! sheet {
            () => {{
                let mode = target.clone()?;
                self.sheets.get_mut(&mode).ok_or("That document is not open")?
            }};
        }
        // An agent that gives no name still has its own undo, apart from the person's.
        let actor = actor.unwrap_or_else(|| "agent".into());
        if actor == HUMAN_ACTOR_ID {
            return Err("\"human\" is the person at the editor; use another actor name".into());
        }
        match command {
            Ping => Ok(json!("pong")),
            Version => Ok(json!({ "editor": env!("CARGO_PKG_VERSION"), "format": 10, "capabilities": ["review-view"] })),
            Timings => {
                let t = self.ui.status_bar.timings;
                Ok(json!({
                    "window_ms": t.t_window_ms, "first_frame_ms": t.t_first_frame_ms,
                    "loaded_ms": t.t_board_loaded_ms, "ipc_ready_ms": t.t_ipc_ready_ms,
                }))
            }
            Save => sheet!().doc.save_changed().and_then(|_| done()),
            SaveAs { path } => {
                let mode = target?;
                self.save_as(mode, path).and_then(|_| done())
            }
            CameraGet => {
                let view = &sheet!().view;
                let (center, scale) = view.camera();
                Ok(json!({ "center_mm": center, "px_per_mm": scale, "viewport_px": view.size_px() }))
            }
            CameraSet { center_mm, px_per_mm } => {
                if sheet!().view.set_camera(center_mm, px_per_mm) {
                    done()
                } else {
                    Err("The camera is out of range".into())
                }
            }
            CameraFit => {
                let sheet = sheet!();
                sheet.view.fit(sheet.scene.bounds());
                done()
            }
            SelectionGet => {
                let sheet = sheet!();
                let ids = sheet.tools.in_order();
                let children: Vec<_> = sheet.children.iter()
                    .map(|c| json!({ "uuid": c.uuid, "number": c.number, "parent": sheet.doc.uuid(c.parent).ok() })).collect();
                Ok(json!({ "uuids": sheet.uuids(&ids), "ids": ids, "children": children }))
            }
            SelectionSet { ids } => {
                let mode = target?;
                let first_try = self
                    .sheets
                    .get_mut(&mode)
                    .ok_or("That document is not open")?
                    .select(ids.clone());
                if let Err(err) = first_try {
                    // Root-to-child schematic cross-probing (including multi-instance sheets):
                    if mode == EditorMode::Schematic && ids.len() == 1 {
                        if let Address::Name(raw) = &ids[0] {
                            let (ref_part, _pin_part) = raw
                                .split_once('.')
                                .map_or((raw.as_str(), None), |(r, p)| (r, Some(p)));
                            let found = self
                                .hierarchy
                                .tree
                                .as_ref()
                                .and_then(|t| t.resolve_reference(ref_part).into_iter().next());
                            if let Some(loc) = found {
                                self.activate_schematic_sync(&loc.sheet_file, Some(&loc.instance_path))?;
                                let sheet = self
                                    .sheets
                                    .get_mut(&EditorMode::Schematic)
                                    .ok_or("That document is not open")?;
                                // Try original address first, then symbol UUID fallback for multi-instance refs.
                                let selected = sheet.select(ids.clone()).or_else(|_| {
                                    sheet.select(vec![Address::Name(loc.symbol_uuid.clone())])
                                });
                                selected?;
                                if let Some(bounds) = sheet.scene.selection_bounds() {
                                    sheet.view.fit(bounds);
                                }
                                return done();
                            }
                        }
                    }
                    return Err(err);
                }
                done()
            }
            HighlightSet { net: Some(net), .. } => {
                let is_sch = self.mode() == EditorMode::Schematic;
                let sheet = sheet!();
                let shown = sheet.highlight_mem.highlight_explicit(Some(&net)).to_vec();
                if is_sch {
                    sheet.sch_highlight.set(net_chain_highlight::SchHighlightEntry::scalar(&net));
                }
                sheet.highlight_many(&shown)?;
                if is_sch {
                    sheet.highlighted_sch_conn = Some(net.clone());
                }
                self.ui.layers.highlighted_net = shown.first().cloned();
                done()
            }
            HighlightSet { ids, net: None } => {
                let sheet = sheet!();
                let ids: HashSet<u64> = sheet.resolve(ids)?.into_iter().collect();
                sheet.lit_later = None;
                sheet.lit_for = (Default::default(), ids.iter().copied().collect());
                sheet.light((ids.into(), Default::default()));
                done()
            }
            HighlightClear => {
                sheet!().clear_highlight()?;
                self.ui.layers.highlighted_net = None;
                done()
            }
            MarkersSet { markers } => {
                let s = sheet!();
                s.custom_markers = true;
                s.erc_stamp = None;
                s.scene.markers =
                    markers.iter().map(|m| canvas::Marker { at: m.at, color: m.color }).collect();
                done()
            }
            MarkersClear => {
                let s = sheet!();
                s.custom_markers = false;
                s.scene.markers.clear();
                done()
            }
            TxBegin { .. } => {
                let mode = target?;
                let doc = &self.sheets.get(&mode).ok_or("That document is not open")?.doc;
                let (on, path) = (doc.handle(), doc.path().to_owned());
                if self.open_transaction(&actor, mode, on).is_some() {
                    return Err(format!("{actor} already has a transaction open"));
                }
                let id = transactions::next_number();
                self.transactions.insert(id, Transaction { actor, mode, on, path, edits: 0, pending: Vec::new() });
                Ok(json!({ "tx_id": id }))
            }
            TxCommit { tx_id } => {
                let tx = self.close(if tx_id == 0 { tx.unwrap_or(0) } else { tx_id }, &actor)?;
                self.commit_sheets(&tx)?;
                Ok(json!({ "edits": tx.edits }))
            }
            TxRollback { tx_id } => {
                let tx = self.close(if tx_id == 0 { tx.unwrap_or(0) } else { tx_id }, &actor)?;
                // Schematic edits are still pending. Only board edits have live history.
                if tx.mode != EditorMode::Schematic {
                    for _ in 0..tx.edits {
                        self.history_agent(tx.mode, &actor, false)?;
                    }
                }
                Ok(json!({ "undone": tx.edits }))
            }
            UndoActor { actor_id } | RedoActor { actor_id } if actor_id != actor => {
                Err(format!("{actor} cannot undo {actor_id}'s work"))
            }
            Undo | UndoActor { .. } | Redo | RedoActor { .. } => {
                let mode = target?;
                self.history_free(mode, &actor)?;
                self.history_agent(mode, &actor, matches!(command, Redo | RedoActor { .. }))?;
                done()
            }
            SubscribeEvents { since_seq } => Ok(sheet!().shared.since(since_seq)),
            LeaseAcquire { label, bbox_mm, item_ids, op_label, .. } => {
                let sheet = sheet!();
                let ids = sheet.resolve(item_ids)?;
                let id = sheet.shared.lease(&actor, &label, bbox_mm, ids, &op_label)?;
                sheet.mirror().1?;
                Ok(json!({ "lease_id": id, "seconds": shared::LEASE.as_secs() }))
            }
            LeaseRelease { .. } => Ok(json!({ "released": sheet!().shared.coedit.release_lease(None, Some(&actor)) })),
            PresenceUpdate { label, cursor_mm, op_label, .. } => {
                sheet!().shared.cursor(ActorPresence {
                    actor_id: actor,
                    label,
                    cursor_mm,
                    op_label,
                    color_rgb: None,
                    updated_at: Instant::now(),
                });
                done()
            }
            // The document changed underneath, through the engine's own server.
            DeltaApply { op, added_ids, updated_ids, removed_ids, affected_bbox_mm, .. } => {
                let mode = target?;
                self.refresh(mode)?;
                let sheet = self.sheets.get_mut(&mode).ok_or("That document is not open")?;
                let ids = sheet.resolve(added_ids.into_iter().chain(updated_ids).collect())?;
                // These are gone, so only their old numbers can still mean anything.
                let removed = removed_ids.into_iter().filter_map(|a| if let Address::Id(id) = a { Some(id) } else { None });
                let area = affected_bbox_mm.or_else(|| sheet.bounds_of(&ids));
                sheet.shared.mark(&actor, area);
                sheet.shared.record(&actor, &op, ids.into_iter().chain(removed).collect());
                done()
            }
            EditApply { op, mut params } => {
                let fields = params.as_object_mut().ok_or("params must be an object")?;
                fields.insert("op".into(), op.into());
                let mode = target?;
                let sheet = self.sheets.get_mut(&mode).ok_or("That document is not open")?;
                if mode == EditorMode::Schematic && let Some((project, path)) = self.hierarchy.active_instance() {
                    sheet.doc.show_copy(&project, &path)?;
                }
                let bad = |e: serde_json::Error| e.to_string();
                if let Some(ids) = fields.get_mut("ids") {
                    *ids = json!(sheet.resolve(serde_json::from_value(ids.take()).map_err(bad)?)?);
                }
                if let Some(id) = fields.get_mut("id") {
                    *id = json!(sheet.resolve(vec![serde_json::from_value(id.take()).map_err(bad)?])?[0]);
                }
                let edit: Edit = serde_json::from_value(params).map_err(bad)?;
                let ids = self.apply_agent(mode, &actor, tx, &edit)?;
                let uuids = self.sheets.get(&mode).map(|s| s.uuids(&ids));
                let mut reply = json!({ "ids": ids, "uuids": uuids });
                if tx.is_some() && mode == EditorMode::Schematic {
                    reply["staged"] = json!(true);
                }
                Ok(reply)
            }
            // What and where the named items are.
            Raw { cmd, params } if cmd == "items.get" => {
                let sheet = sheet!();
                let named = params.get("ids").cloned().unwrap_or_default();
                let ids = sheet.resolve(serde_json::from_value(named).map_err(|e| e.to_string())?)?;
                let mut found = Vec::new();
                for id in ids {
                    let (kind, locked) = sheet.doc.kind(id)?;
                    let fields: serde_json::Map<String, Value> =
                        sheet.doc.properties(id)?.into_iter().map(|(k, v, _)| (k, v.into())).collect();
                    let area = sheet.scene.items().iter().filter(|i| i.id == id).map(|i| i.bounds());
                    let uuid = sheet.doc.uuid(id).ok();
                    found.push(json!({
                        "id": id, "uuid": uuid, "kind": kind, "locked": locked,
                        "bbox_mm": area.reduce(shared::union), "properties": fields,
                    }));
                }
                Ok(json!({ "items": found }))
            }
            Raw { cmd, .. } => Err(format!("Unknown command {cmd}")),
            Open { .. } | Export { .. } | RenderCapture { .. } | RunErc | RunDrc => unreachable!("answered in handle"),
        }
    }
    fn capture(
        &mut self,
        mode: &str,
        out: PathBuf,
        width: u32,
        height: u32,
        request: IpcEnvelope,
        cx: &mut Context<Self>,
    ) {
        if mode == "3d" {
            let read = match self.board_3d() {
                Ok(read) => read,
                Err(e) => return request.reply_err(e),
            };
            cx.background_executor()
                .spawn(async move {
                    let made = read().and_then(|b| viewer3d::Viewer3dView::new(b).capture_png(&out, width, height));
                    match made {
                        Ok(_) => request.reply_ok(json!({ "path": out })),
                        Err(e) => request.reply_err(e),
                    }
                })
                .detach();
            return;
        }
        let shown = self.target(request.document.as_deref(), false).map(|m| &self.sheets[&m]);
        let (scene, camera) = match shown {
            Ok(sheet) => (sheet.scene.clone(), sheet.view.camera()),
            Err(e) => return request.reply_err(e),
        };
        cx.background_executor()
            .spawn(async move {
                let made = canvas::capture_png(&scene, camera, width, height)
                    .and_then(|png| std::fs::write(&out, png).map_err(|e| format!("{}: {e}", out.display())));
                match made {
                    Ok(()) => request.reply_ok(json!({ "path": out })),
                    Err(e) => request.reply_err(e),
                }
            })
            .detach();
    }

    fn note(&self) -> Option<String> {
        if let Some(path) = &self.loading {
            return Some(format!("Opening {}", path.display()));
        }
        match self.mode() {
            EditorMode::Schematic | EditorMode::Pcb if !self.sheets.contains_key(&self.mode()) => {
                Some(format!("No {} is open", self.mode().label()))
            }
            EditorMode::Viewer3D if self.viewer.is_none() => Some("No board is open".into()),
            EditorMode::Symbol | EditorMode::Footprint if !self.libraries.contains_key(&self.mode()) => {
                let kind = if self.mode() == EditorMode::Symbol { "symbol library" } else { "footprint" };
                Some(format!("Open a {kind} from the Project page"))
            }
            _ => None,
        }
    }
}

/// `path` with the ending of `old`, unless it has that already.
fn with_ending_of(mut path: PathBuf, old: &Path) -> PathBuf {
    if let Some(ending) = old.extension().filter(|e| path.extension() != Some(e)) {
        path.as_mut_os_string().push(".");
        path.as_mut_os_string().push(ending);
    }
    path
}

fn tool_command(tool: ToolKind) -> Command {
    match tool {
        ToolKind::Select => Command::Cancel,
        ToolKind::Move => Command::Move,
        ToolKind::Drag => Command::Drag,
        ToolKind::Rotate => Command::Rotate,
        ToolKind::Flip => Command::Flip,
        ToolKind::Delete => Command::Delete,
        ToolKind::PlaceSymbol | ToolKind::PlaceFootprint => Command::Place,
        ToolKind::Wire => Command::Wire,
        ToolKind::Bus => Command::Bus,
        ToolKind::Label => Command::Label,
        ToolKind::Sheet => Command::Sheet,
        ToolKind::RouteTrack => Command::Route,
        ToolKind::RoutePair => Command::RoutePair,
        ToolKind::TuneLength => Command::TuneLength,
        ToolKind::PlaceVia => Command::Via,
        ToolKind::DrawZone => Command::Zone,
        ToolKind::RuleArea => Command::RuleArea,
        ToolKind::FillZones => Command::FillZones,
        ToolKind::DrawGraphic => Command::Line,
        ToolKind::PlaceText => Command::Text,
        ToolKind::Duplicate => Command::Duplicate,
        ToolKind::Properties => Command::Properties,
        ToolKind::Measure => Command::Measure,
        ToolKind::Dimension => Command::Dimension,
    }
}

enum Entry {
    Structure(board_structure::Tool),
    Spice,
    PageSettings,
    Fields,
    Assign,
    OlderVersion,
    AppendBoard,
    ImportSheet,
    DrawSheetFromFile,
    ExportCmp,
    ImportFpAssignments,
    ExportRpt,
    FootprintAssociations,
    DiffFootprint,
    DiffSymbol,
    CheckSymbol,
    CompareFile(compare_file::CompareKind),
    Autoplace { selected_only: bool },
    LibraryNav(LibraryNav),
    ManageLibTable(&'static str),
    DesignBlocks,
    DesignBlockProperties,
    DesignBlockDelete,
    DesignBlockPlace,
    DesignBlockPlaceAsSheet,
    DesignBlockSaveSheet,
    DesignBlockUpdateFromSheet,
    DesignBlockSaveSelection,
    DesignBlockUpdateFromSelection,
    DesignBlockPlaceLinked,
    DesignBlockSaveToLinked,
    DesignBlockApplyLayout,
    ConfigurePaths,
    ChangeSheet,
    SymbolLinks(bool),
    Wizard(footprint_wizard::Action),
    RemoteSymbols,
    Team(team_library::Action),
    Chain(net_chain_edit::Action),
    Plugins(bool),
    Embedded(embedded_files::Operation),
    Migrate3DModels,
    RouterSettings,
    DiffPairDimensions,
    TuneSettings,
    SchematicSetup,
    FillSelectedZones,
    BusSyntaxHelp,
    ListHotkeys,
    About,
    CompareHistory,
    Rescue,
    VersionControl,
    Search,
    Help(help_links::Link),
    Plan(plan::menu::Choice),
    ExportFootprints,
    ExportSymbols,
    ExportDrawingToClipboard,
    ExcludeMarker,
    CenterBetween(align::CenterAxis),
    PickGroupMember,
    InteractiveOffset,
    CharacteristicsTable,
    Microwave(microwave::MicrowaveKind),
    MicrowaveInductor,
    MicrowavePolygon,
    ConvertImageToOutlines,
    CopperThievingZone,
    RepeatLayout,
    UpdateLinkedLayouts,
    UnlinkLayout,
    GeneratePlacementRuleAreas,
    ExpandToMatchingTopology,
    ExpandToLargestTopology,
    ImportSpecctraSession,
    ImportNetlist,
    HighlightNetChain,
    ClearHighlight,
    UpdateNetHighlighting,
    MarkSimExclusions,
    ShowOpVoltages,
    ShowOpCurrents,
    SimToggleLegend,
    SimToggleCursors,
    SimToggleTrackCursor,
    SimToggleSmithChart,
    SimEditAnalysis,
    SimUserDefinedSignals,
    SimToggleDottedSecondary,
    SimToggleDarkModePlots,
    SimRun,
    SimStop,
    SimProbe,
    SimTune,
    SimExportCsv,
    SimExportPng,
    SimExportToClipboard,
    SimExportPlotToSchematic,
    SimToggleProbes,
    SimToggleTuner,
    SimShowNetlist,
    SimToggleConsole,
    SimToggleSidePanel,
    SimZoomInX,
    SimZoomOutX,
    SimZoomInY,
    SimZoomOutY,
    SimUndoZoom,
    SimRedoZoom,
    SimOpenWorkbook,
    SimSaveWorkbook,
    SimSaveWorkbookAs,
    NewLibrary,
    AddLibrary,
    PinLibrary { pin: bool },
    UpdateLocalRatsnest,
    RehatchShapes,
    RepairBoard,
    TableSelect(table_select::TableSelectionScope),
    TableChooseColumns,
    TreeExpandAll,
    TreeCollapseAll,
    LoadFootprintFromBoard,
    Collect3DModels,
    Extract3DModels,
    EditAssembly,
    CheckFootprint,
    ShowFootprintUsers,
    LibrarySymbolFields { related_only: bool },
    LibraryFootprintFields,
    FootprintFields { export_tab: bool },
    ExportBomLegacy,
    ImportForeign,
    Calculator,
    /// The field simulator, of the whole board or of what is chosen.
    EmSimulator { chosen: bool },
    Statistics,
    /// What limits an item, or two of them.
    Resolution { pair: bool },
    Bulk(bulk::Kind),
    Variables,
    SheetPage,
    AddTopSheet,
    Zone(zones::Order),
    Reshape(reshape::Act),
    /// Put an origin with the next click, or back in the corner.
    Origin(origins::Origin, bool),
    Unfill,
    Select(SelectAction),
    QuickEdit(QuickAction),
    Align(AlignOp),
    Run(Command),
    Act(UiAction),
}
#[derive(Clone, Copy)]
enum QuickAction {
    CycleBodyStyle,
    ClearVariantSymbol,
    RemoveConstraints,
    AddConstraint(geometric_constraints::ConstraintKind),
    ShowConstraints(bool),
    ToggleAutoConstraints,
    PlaceSubGrid,
    ToggleFpAttr(crate::engine::FootprintAttr),
    CopyPadSettings,
    ApplyPadSettings,
    PushPadSettings,
    SwapPadNets,
    ToggleSymAttr(crate::engine::SymbolAttr),
    Table(crate::engine::TableOp),
    ExportTableCsv,
    ChamferCorner,
    JustifyText(crate::engine::HorizJustify),
}
/// Resolve a symbol editor file (`sym_path`) + symbol name (`sym_name`) to a `Nickname:Name`
/// library ID using the exact same ancestor `sym-lib-table` + `discover_libraries` lookup that
/// `engine/placement.rs:701-702` uses. Refuses unregistered or shadowed libraries instead of
/// falling back to a potentially conflicting stem.
fn resolve_symbol_lib_id_for_sheet(
    sch_dir: &Path,
    sym_path: &Path,
    sym_name: &str,
) -> Result<String, String> {
    let project = sch_dir
        .ancestors()
        .take(3)
        .find(|dir| dir.join("sym-lib-table").is_file())
        .unwrap_or(sch_dir);
    let listed = crate::editors::symbol_browser::discover_libraries(Some(project));
    let lib_target = sym_path
        .parent()
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("kicad_symdir"))
        })
        .unwrap_or(sym_path);
    let target = std::fs::canonicalize(lib_target).unwrap_or_else(|_| lib_target.to_path_buf());
    for entry in &listed {
        let cand = std::fs::canonicalize(&entry.path).unwrap_or_else(|_| entry.path.clone());
        if cand == target {
            return Ok(format!("{}:{sym_name}", entry.nickname));
        }
    }
    Err(format!(
        "Library '{}' is not registered in the symbol library table (or its nickname is shadowed).",
        lib_target.display()
    ))
}

/// Canonicalize a flattened symbol definition for exact placement-equivalence checks:
/// - strips `Lib:` prefix from top-level and sub-symbol names,
/// - preserves max unit count (minimum 1) while dropping empty sub-symbols like `(symbol "PWR_FLAG_1_1")`,
/// - strips legacy property `(id N)` and `(uuid ...)` children,
/// - normalizes `"~"` to `""` on every property value and pin name/number when `version < 20250318`,
/// - normalizes KiCad default flags (`in_bom`, `on_board`, `in_pos_files`, `exclude_from_sim`,
///   `dnp`, `duplicate_pin_numbers_are_jumpers`, `embedded_fonts`), `(power)` == `(power global)`,
///   property defaults (`show_name no`, `do_not_autoplace no`, `hide no`), and lifts `hide` from
///   `(effects ...)` to property-level `(hide yes)`,
/// - sorts top-level, property trailing, and sub-symbol children canonically.
fn canonical_symbol_for_placement(sym: &super::sexpr::Sexpr, version: u32) -> String {
    use super::sexpr::{Sexpr, atom, list, quote};

    fn normalize_prop(p: &Sexpr, version: u32) -> Sexpr {
        let items = p.items();
        let is_private = matches!(items.get(1), Some(Sexpr::Atom(tok)) if tok == "private");
        let name_idx = if is_private { 2 } else { 1 };
        let val_idx = name_idx + 1;
        let mut head = Vec::with_capacity(val_idx + 1);
        let mut tail: Vec<String> = Vec::new();
        let mut has_hide = false;
        for (idx, child) in items.iter().enumerate() {
            if idx <= val_idx {
                if idx == val_idx && version < 20250318 && child.text() == "~" {
                    head.push(quote(""));
                } else {
                    head.push(child.clone());
                }
                continue;
            }
            match child {
                Sexpr::Atom(tok) if tok == "hide" => {
                    has_hide = true;
                }
                Sexpr::List(_) => match child.key() {
                    "id" | "uuid" => continue,
                    "show_name" | "do_not_autoplace" if child.arg(0) == "no" => continue,
                    "hide" => {
                        if child.arg(0) != "no" {
                            has_hide = true;
                        }
                    }
                    "effects" => {
                        let mut eff_items = Vec::with_capacity(child.items().len());
                        for (ei, ec) in child.items().iter().enumerate() {
                            if ei == 0 {
                                eff_items.push(ec.clone());
                                continue;
                            }
                            match ec {
                                Sexpr::Atom(tok) if tok == "hide" => {
                                    has_hide = true;
                                }
                                Sexpr::List(_) if ec.key() == "hide" => {
                                    if ec.arg(0) != "no" {
                                        has_hide = true;
                                    }
                                }
                                _ => eff_items.push(ec.clone()),
                            }
                        }
                        tail.push(Sexpr::List(eff_items).compact());
                    }
                    _ => tail.push(child.compact()),
                },
                _ => tail.push(child.compact()),
            }
        }
        if has_hide {
            tail.push(list("hide", [atom("yes")]).compact());
        }
        tail.sort();
        for t in tail {
            if let Ok(parsed) = super::sexpr::parse(&t) {
                head.push(parsed);
            }
        }
        Sexpr::List(head)
    }

    fn normalize_sub(sub: &Sexpr, base_name: &str, version: u32) -> (u32, Option<Sexpr>) {
        let raw = sub.arg(0);
        let suffix = raw.rsplitn(3, '_').collect::<Vec<_>>();
        let (unit_num, norm_name) = if suffix.len() == 3
            && suffix[0].chars().all(|c| c.is_ascii_digit())
            && suffix[1].chars().all(|c| c.is_ascii_digit())
        {
            (
                suffix[1].parse::<u32>().unwrap_or(0),
                format!("{base_name}_{}_{}", suffix[1], suffix[0]),
            )
        } else {
            (0, raw)
        };
        let mut children: Vec<String> = sub
            .items()
            .iter()
            .skip(2)
            .filter(|c| c.key() != "uuid")
            .map(|c| {
                // Strip any nested `(uuid ...)` inside pins/graphics, and normalize
                // pre-20250318 pin `(name "~")` / `(number "~")` to `""` (parser :2170, :2207).
                let mut cloned = c.clone();
                if let Sexpr::List(ref mut inner) = cloned {
                    let is_pin = inner.first().is_some_and(|k| k.text() == "pin");
                    inner.retain(|x| x.key() != "uuid");
                    if is_pin && version < 20250318 {
                        for item in inner.iter_mut() {
                            if let Sexpr::List(sub_items) = item
                                && matches!(sub_items.first().map(Sexpr::text).as_deref(), Some("name" | "number"))
                                && sub_items.get(1).is_some_and(|v| v.text() == "~")
                            {
                                sub_items[1] = quote("");
                            }
                        }
                    }
                }
                cloned.compact()
            })
            .collect();
        if children.is_empty() {
            return (unit_num, None);
        }
        children.sort();
        let mut out = vec![atom("symbol"), quote(&norm_name)];
        for c in children {
            if let Ok(parsed) = super::sexpr::parse(&c) {
                out.push(parsed);
            }
        }
        (unit_num, Some(Sexpr::List(out)))
    }

    let raw_name = sym.arg(0);
    let base_name = raw_name.split_once(':').map_or(raw_name.as_str(), |(_, n)| n);

    let mut max_unit: u32 = 1;
    let mut children: Vec<String> = Vec::new();

    for child in sym.items().iter().skip(2) {
        match child.key() {
            "uuid" => continue,
            "in_bom" | "on_board" | "in_pos_files" if child.arg(0) == "yes" => continue,
            "exclude_from_sim"
            | "dnp"
            | "duplicate_pin_numbers_are_jumpers"
            | "embedded_fonts"
                if child.arg(0) == "no" =>
            {
                continue;
            }
            "power" => {
                if child.items().len() <= 1 || child.arg(0) == "global" {
                    children.push(list("power", [atom("global")]).compact());
                } else {
                    children.push(child.compact());
                }
            }
            "property" => {
                children.push(normalize_prop(child, version).compact());
            }
            "symbol" => {
                let (u, norm) = normalize_sub(child, base_name, version);
                if u > max_unit {
                    max_unit = u;
                }
                if let Some(sub_expr) = norm {
                    children.push(sub_expr.compact());
                }
            }
            _ => children.push(child.compact()),
        }
    }
    children.push(format!("(unit_count {max_unit})"));
    children.sort();
    format!("(symbol {} {})", quote(base_name).compact(), children.join(" "))
}

/// Refuse `addSymbolToSchematic` when the open schematic's `lib_symbols` already embeds a
/// different copy of `lib_id` (since `engine/placement.rs` prefers the embedded copy over disk).
fn check_embedded_symbol_matches(
    sch_root: &super::sexpr::Sexpr,
    lib_id: &str,
    lib_flat: &super::sexpr::Sexpr,
    lib_version: u32,
) -> Result<(), String> {
    let Some(lib_symbols) = sch_root.get("lib_symbols") else {
        return Ok(());
    };
    let Some(embedded) = lib_symbols.all("symbol").find(|s| s.arg(0) == lib_id) else {
        return Ok(());
    };
    let sch_version = sch_root
        .get("version")
        .and_then(|v| v.arg(0).parse::<u32>().ok())
        .unwrap_or(0);
    let default_ns = lib_id.split_once(':').map(|(ns, _)| ns);
    let emb_flat = library_diff::flatten_symbol_in_container(lib_symbols, lib_id, default_ns)
        .unwrap_or_else(|| embedded.clone());
    if canonical_symbol_for_placement(&emb_flat, sch_version)
        != canonical_symbol_for_placement(lib_flat, lib_version)
    {
        return Err(format!(
            "The schematic already embeds a different copy of '{lib_id}'; update symbols from library first."
        ));
    }
    Ok(())
}

/// Resolve an open Footprint Editor `.kicad_mod` file to a `Nickname:Name` footprint ID using
/// `engine/placement.rs`'s exact `footprint_files(pcb_dir)` lookup. Refuses unregistered or
/// shadowed footprints instead of falling back to the folder stem.
fn resolve_footprint_lib_id_for_board(
    pcb_dir: &Path,
    fp_path: &Path,
) -> Result<String, String> {
    let target = std::fs::canonicalize(fp_path).unwrap_or_else(|_| fp_path.to_path_buf());
    for (fp_id, path) in crate::engine::footprint_files(pcb_dir) {
        let cand = std::fs::canonicalize(&path).unwrap_or(path);
        if cand == target {
            return Ok(fp_id);
        }
    }
    Err(format!(
        "Footprint '{}' is not registered in the footprint library table (or its library nickname is shadowed).",
        fp_path.display()
    ))
}

#[derive(Clone, Copy)]
enum LibraryNav {
    PrevUnit,
    NextUnit,
    PrevPart,
    NextPart,
    OpenDirectory,
    OpenWithTextEditor,
    ConvertStackedPins,
    ExplodeStackedPin,
    FlattenSymbol,
    PushPinLength,
    PushPinNameSize,
    PushPinNumSize,
    RepairFootprint,
    DuplicateIncrementPads,
    ExportSymbolSvg,
    ExportSymbolView,
    SaveLibraryAs,
    SaveLibraryAsPacked,
    SaveLibraryAsUnpacked,
    SaveSymbolAs,
    SaveSymbolCopyAs,
    UpdateSymbolFields,
    EditSymbolPinMaps,
    ExplodePad,
    RecombinePad,
    AddSymbolToSchematic,
    InsertFootprintToBoard,
    ExportFootprintSvg,
    NextSymbolTab,
    PrevSymbolTab,
    CloseSymbolTab,
    NextFootprintTab,
    PrevFootprintTab,
    CloseFootprintTab,
    ExportSymbol,
    ImportSymbol,
    ExportFootprint,
    ImportFootprint,
    TogglePinNumbers,
    ToggleHiddenPins,
    ToggleHiddenFields,
    ToggleElectricalTypes,
    TogglePinAltIcons,
    ToggleSyncedPinsMode,
    ToggleLibraryTree,
    HideLibraryTree,
    FocusTreeSearch,
    TogglePadNumbers,
    TogglePadDisplayMode,
    ToggleGraphicOutlines,
    ToggleTextOutlines,
    ToggleFpAutoZoom,
    FootprintPlaceAnchor,
    NewSymbol,
    DuplicateSymbol,
    DeriveSymbol,
    RenameSymbol,
    DeleteSymbol,
    CopySymbol,
    CutSymbol,
    PasteSymbol,
    SymbolTool(super::library::Tool),
    EditPart,
    PinTable,
    NewFootprint,
    DuplicateFootprint,
    RenameFootprint,
    DeleteFootprint,
    FootprintProperties,
    CopyFootprint,
    CutFootprint,
    PasteFootprint,
    PadTable,
    RenumberPads,
    PlacePad(Option<super::library::place_pads::PadType>),
}

/// True when a target sheet already has an active tool or an uncommitted part placement in hand
/// (`tools.set_mode(Mode::Place*)` stays `Phase::Idle` until the first click).
fn sheet_busy_for_insert(tools: &Tools) -> bool {
    tools.busy()
        || matches!(
            tools.mode(),
            Mode::PlaceFootprint(_) | Mode::PlaceSymbol(_) | Mode::PlaceUnit { .. }
        )
}

impl KicadBloodPane {
    /// Open the active Symbol Editor symbol for placement in the open Schematic Editor
    /// (`eeschema.SymbolLibraryControl.addSymbolToSchematic`, `symbol_editor_control.cpp:1025-1085`).
    fn add_symbol_to_schematic(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Symbol {
            return Err("Add Symbol to Schematic is only available in the Symbol Editor.".into());
        }
        if !self.sheets.contains_key(&EditorMode::Schematic) {
            return Err("No schematic currently open.".into());
        }
        if self
            .sheets
            .get(&EditorMode::Schematic)
            .is_some_and(|s| sheet_busy_for_insert(&s.tools))
        {
            return Err("Finish or cancel the active tool on the schematic first.".into());
        }
        let lib = self
            .libraries
            .get(&EditorMode::Symbol)
            .ok_or("No symbol library is open.")?
            .clone();
        let (sym_name, sym_path, unit, dirty, lib_flat, lib_version) = {
            let ed = lib.read(cx);
            let (cell, _) = ed
                .current_symbol_for_check()
                .ok_or("No symbol to add to schematic.")?;
            let name = cell.arg(0);
            if name.is_empty() {
                return Err("No symbol to add to schematic.".into());
            }
            let ver = ed
                .doc
                .cells()
                .iter()
                .find(|c| c.key() == "version")
                .and_then(|v| v.arg(0).parse::<u32>().ok())
                .unwrap_or(0);
            (
                name,
                ed.doc.origin_path().to_path_buf(),
                ed.current_unit(),
                ed.dirty(),
                cell,
                ver,
            )
        };
        if dirty {
            return Err("Save the symbol library before adding to schematic.".into());
        }
        let sch_dir = self
            .sheets
            .get(&EditorMode::Schematic)
            .and_then(|s| s.doc.path().parent().map(Path::to_path_buf))
            .ok_or("No schematic currently open.")?;
        let lib_id = resolve_symbol_lib_id_for_sheet(&sch_dir, &sym_path, &sym_name)?;
        let sch_text = self
            .sheets
            .get_mut(&EditorMode::Schematic)
            .ok_or("No schematic currently open.")?
            .doc
            .text()?;
        if let Ok(sch_root) = super::sexpr::parse(&sch_text) {
            check_embedded_symbol_matches(&sch_root, &lib_id, &lib_flat, lib_version)?;
        }
        self.enter(EditorMode::Schematic, cx);
        if let Ok(sheet) = self.sheet() {
            sheet.tools.set_mode(Mode::PlaceSymbol(lib_id.clone()));
            sheet.tools.part.unit = unit.number;
            sheet.tools.part.style = unit.style;
        }
        self.message = Some(format!("Place {lib_id}"));
        Ok(())
    }

    /// Open the active Footprint Editor footprint for placement in the open PCB Editor
    /// (`pcbnew.ModuleEditor.saveFootprintToBoard`, `pcb_actions.cpp:1656-1661`).
    fn insert_footprint_to_board(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Footprint {
            return Err(
                "Insert Footprint into PCB is only available in the Footprint Editor.".into(),
            );
        }
        if !self.sheets.contains_key(&EditorMode::Pcb) {
            return Err("No board currently open.".into());
        }
        if self
            .sheets
            .get(&EditorMode::Pcb)
            .is_some_and(|s| sheet_busy_for_insert(&s.tools))
        {
            return Err("Finish or cancel the active tool on the board first.".into());
        }
        let lib = self
            .libraries
            .get(&EditorMode::Footprint)
            .ok_or("No footprint is open.")?
            .clone();
        let (fp_path, dirty) = {
            let ed = lib.read(cx);
            if ed.current_symbol_for_check().is_none() {
                return Err("No footprint to insert into PCB.".into());
            }
            (ed.doc.origin_path().to_path_buf(), ed.dirty())
        };
        if dirty {
            return Err("Save the footprint before inserting into PCB.".into());
        }
        let pcb_dir = self
            .sheets
            .get(&EditorMode::Pcb)
            .and_then(|s| s.doc.path().parent().map(Path::to_path_buf))
            .ok_or("No board currently open.")?;
        let fp_id = resolve_footprint_lib_id_for_board(&pcb_dir, &fp_path)?;
        self.enter(EditorMode::Pcb, cx);
        if let Ok(sheet) = self.sheet() {
            sheet.tools.set_mode(Mode::PlaceFootprint(fp_id.clone()));
        }
        self.message = Some(format!("Place {fp_id}"));
        Ok(())
    }

    fn reserved_footprint_stems(
        &self,
        dir: &Path,
        exclude: Option<&Entity<LibraryEditor>>,
        cx: &App,
    ) -> std::collections::BTreeSet<String> {
        let mut reserved = std::collections::BTreeSet::new();
        let mut collect_from = |l: &Entity<LibraryEditor>| {
            if exclude.is_some_and(|ex| ex == l) {
                return;
            }
            let doc = &l.read(cx).doc;
            if doc.symbols {
                return;
            }
            for p in [&doc.path, doc.origin_path()] {
                if p.parent().is_some_and(|d| is_file(d, dir))
                    && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                {
                    reserved.insert(stem.to_lowercase());
                }
            }
        };
        for l in self.open_libraries() {
            collect_from(l);
        }
        for peer in self.other_panes() {
            let peer_libs: Vec<Entity<LibraryEditor>> =
                peer.read(cx).open_libraries().cloned().collect();
            for l in &peer_libs {
                collect_from(l);
            }
        }
        reserved
    }

    fn run_library_nav(
        &mut self,
        nav: LibraryNav,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mode = self.mode();
        match nav {
            LibraryNav::PrevUnit
            | LibraryNav::NextUnit
            | LibraryNav::ConvertStackedPins
            | LibraryNav::ExplodeStackedPin
            | LibraryNav::FlattenSymbol
            | LibraryNav::PushPinLength
            | LibraryNav::PushPinNameSize
            | LibraryNav::PushPinNumSize
            | LibraryNav::ExportSymbolSvg
            | LibraryNav::ExportSymbolView
            | LibraryNav::SaveLibraryAs
            | LibraryNav::SaveLibraryAsPacked
            | LibraryNav::SaveLibraryAsUnpacked
            | LibraryNav::SaveSymbolAs
            | LibraryNav::SaveSymbolCopyAs
            | LibraryNav::UpdateSymbolFields
            | LibraryNav::EditSymbolPinMaps
            | LibraryNav::AddSymbolToSchematic
            | LibraryNav::ExportSymbol
            | LibraryNav::ImportSymbol
            | LibraryNav::TogglePinNumbers
            | LibraryNav::ToggleHiddenPins
            | LibraryNav::ToggleHiddenFields
            | LibraryNav::ToggleElectricalTypes
            | LibraryNav::TogglePinAltIcons
            | LibraryNav::ToggleSyncedPinsMode
            | LibraryNav::ToggleLibraryTree
            | LibraryNav::HideLibraryTree
            | LibraryNav::FocusTreeSearch
            | LibraryNav::NewSymbol
            | LibraryNav::DuplicateSymbol
            | LibraryNav::DeriveSymbol
            | LibraryNav::RenameSymbol
            | LibraryNav::DeleteSymbol
            | LibraryNav::CopySymbol
            | LibraryNav::CutSymbol
            | LibraryNav::PasteSymbol
            | LibraryNav::SymbolTool(_)
            | LibraryNav::PinTable => {
                if mode != EditorMode::Symbol {
                    return Err("This action is only available in the Symbol Editor.".into());
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Symbol)
                    .ok_or("No symbol library is open.")?
                    .clone();
                match nav {
                    LibraryNav::NextUnit => lib.update(cx, |editor, cx| editor.step_unit(1, cx)),
                    LibraryNav::PrevUnit => lib.update(cx, |editor, cx| editor.step_unit(-1, cx)),
                    LibraryNav::ConvertStackedPins => {
                        lib.update(cx, |editor, cx| editor.convert_stacked_pins(cx))
                    }
                    LibraryNav::ExplodeStackedPin => {
                        lib.update(cx, |editor, cx| editor.explode_stacked_pin(cx))
                    }
                    LibraryNav::FlattenSymbol => {
                        lib.update(cx, |editor, cx| editor.flatten_symbol(cx))
                    }
                    LibraryNav::PushPinLength => {
                        lib.update(cx, |editor, cx| editor.push_pin_length(cx))
                    }
                    LibraryNav::PushPinNameSize => {
                        lib.update(cx, |editor, cx| editor.push_pin_name_size(cx))
                    }
                    LibraryNav::PushPinNumSize => {
                        lib.update(cx, |editor, cx| editor.push_pin_num_size(cx))
                    }
                    LibraryNav::ExportSymbolSvg => {
                        lib.update(cx, |editor, cx| editor.export_svg(cx))
                    }
                    LibraryNav::ExportSymbolView => {
                        let project_dir = self
                            .sheets
                            .values()
                            .next()
                            .and_then(|s| s.doc.path().parent().map(Path::to_path_buf));
                        lib.update(cx, |editor, cx| editor.export_view_png(project_dir, cx))
                    }
                    LibraryNav::SaveLibraryAs => {
                        let pane_weak = cx.weak_entity();
                        let lib_for_check = lib.clone();
                        let open_others = Box::new(move |cx: &App| {
                            let mut paths = Vec::new();
                            let Some(pane) = pane_weak.upgrade() else {
                                return paths;
                            };
                            let mut collect = |l: &Entity<LibraryEditor>| {
                                if l == &lib_for_check {
                                    return;
                                }
                                let doc = &l.read(cx).doc;
                                paths.push(doc.path.clone());
                                paths.push(doc.origin_path().to_path_buf());
                            };
                            let p = pane.read(cx);
                            for l in p.open_libraries() {
                                collect(l);
                            }
                            for peer in p.other_panes() {
                                let peer_libs: Vec<Entity<LibraryEditor>> =
                                    peer.read(cx).open_libraries().cloned().collect();
                                for l in &peer_libs {
                                    collect(l);
                                }
                            }
                            paths
                        });
                        lib.update(cx, |editor, cx| editor.save_library_as(open_others, cx))
                    }
                    LibraryNav::SaveLibraryAsPacked | LibraryNav::SaveLibraryAsUnpacked => {
                        let packed = matches!(nav, LibraryNav::SaveLibraryAsPacked);
                        let pane_weak = cx.weak_entity();
                        let lib_for_check = lib.clone();
                        let open_others = Box::new(move |cx: &App| {
                            let mut infos = Vec::new();
                            let Some(pane) = pane_weak.upgrade() else {
                                return infos;
                            };
                            let mut collect = |l: &Entity<LibraryEditor>| {
                                if l == &lib_for_check {
                                    return;
                                }
                                let ed = l.read(cx);
                                infos.push((
                                    ed.doc.origin_path().to_path_buf(),
                                    ed.doc.path.clone(),
                                    ed.dirty(),
                                ));
                            };
                            let p = pane.read(cx);
                            for l in p.open_libraries() {
                                collect(l);
                            }
                            for peer in p.other_panes() {
                                let peer_libs: Vec<Entity<LibraryEditor>> =
                                    peer.read(cx).open_libraries().cloned().collect();
                                for l in &peer_libs {
                                    collect(l);
                                }
                            }
                            infos
                        });
                        lib.update(cx, |editor, cx| {
                            if packed {
                                editor.save_library_as_packed(open_others, cx)
                            } else {
                                editor.save_library_as_unpacked(open_others, cx)
                            }
                        })
                    }
                    LibraryNav::SaveSymbolAs => self.open_save_symbol_as(true, cx),
                    LibraryNav::SaveSymbolCopyAs => self.open_save_symbol_as(false, cx),
                    LibraryNav::UpdateSymbolFields => self.open_update_symbol_fields(cx),
                    LibraryNav::EditSymbolPinMaps => self.open_symbol_pin_maps(cx),
                    LibraryNav::AddSymbolToSchematic => self.add_symbol_to_schematic(cx),
                    LibraryNav::ExportSymbol => {
                        lib.update(cx, |editor, cx| editor.export_symbol(cx))
                    }
                    LibraryNav::ImportSymbol => {
                        lib.update(cx, |editor, cx| editor.import_symbol(cx))
                    }
                    LibraryNav::TogglePinNumbers => {
                        lib.update(cx, |editor, cx| editor.toggle_pin_numbers(cx))
                    }
                    LibraryNav::ToggleHiddenPins => {
                        lib.update(cx, |editor, cx| editor.toggle_hidden_pins(cx))
                    }
                    LibraryNav::ToggleHiddenFields => {
                        lib.update(cx, |editor, cx| editor.toggle_hidden_fields(cx))
                    }
                    LibraryNav::ToggleElectricalTypes => {
                        lib.update(cx, |editor, cx| editor.toggle_electrical_types(cx))
                    }
                    LibraryNav::TogglePinAltIcons => {
                        lib.update(cx, |editor, cx| editor.toggle_pin_alt_icons(cx))
                    }
                    LibraryNav::ToggleSyncedPinsMode => {
                        self.sync_pins_mode = !self.sync_pins_mode;
                        let on = self.sync_pins_mode;
                        let libs: Vec<Entity<LibraryEditor>> =
                            self.open_libraries().cloned().collect();
                        for l in libs {
                            l.update(cx, |editor, _| editor.set_synced_pins_mode(on));
                        }
                        self.message = Some(format!(
                            "Synchronized Pins Mode: {}",
                            if on { "on" } else { "off" }
                        ));
                        Ok(())
                    }
                    LibraryNav::ToggleLibraryTree => {
                        lib.update(cx, |editor, cx| editor.toggle_library_tree(cx))
                    }
                    LibraryNav::HideLibraryTree => {
                        lib.update(cx, |editor, cx| editor.hide_library_tree(cx))
                    }
                    LibraryNav::FocusTreeSearch => {
                        let res = lib.update(cx, |editor, cx| editor.focus_library_tree_search(cx));
                        if res.is_ok() {
                            self.refocus = true;
                        }
                        res
                    }
                    LibraryNav::NewSymbol => {
                        lib.update(cx, |editor, cx| editor.new_symbol(cx))
                    }
                    LibraryNav::DuplicateSymbol => {
                        lib.update(cx, |editor, cx| editor.duplicate_symbol(cx))
                    }
                    LibraryNav::DeriveSymbol => {
                        lib.update(cx, |editor, cx| editor.derive_symbol(cx))
                    }
                    LibraryNav::RenameSymbol => {
                        lib.update(cx, |editor, cx| editor.rename_symbol(cx))
                    }
                    LibraryNav::DeleteSymbol => {
                        lib.update(cx, |editor, cx| editor.delete_symbol(cx))
                    }
                    LibraryNav::CopySymbol => {
                        lib.update(cx, |editor, cx| editor.copy_symbol(cx))
                    }
                    LibraryNav::CutSymbol => {
                        lib.update(cx, |editor, cx| editor.cut_symbol(cx))
                    }
                    LibraryNav::PasteSymbol => {
                        lib.update(cx, |editor, cx| editor.paste_symbol(cx))
                    }
                    LibraryNav::SymbolTool(tool) => {
                        lib.update(cx, |editor, cx| editor.pick_tool(tool, cx))
                    }
                    LibraryNav::PinTable => {
                        lib.update(cx, |editor, cx| editor.toggle_table(cx))
                    }
                    _ => unreachable!(),
                }
            }
            LibraryNav::RepairFootprint => {
                if mode != EditorMode::Footprint {
                    return Err("Repair Footprint is only available in the Footprint Editor.".into());
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                let msg = lib.update(cx, |editor, cx| editor.repair_footprint(cx))?;
                self.message = Some(msg);
                Ok(())
            }
            LibraryNav::DuplicateIncrementPads => {
                if mode != EditorMode::Footprint {
                    return Err(
                        "Duplicate and Increment Pad Numbers is only available in the Footprint Editor."
                            .into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                lib.update(cx, |editor, cx| editor.duplicate_increment_pads(cx))
            }
            LibraryNav::ExplodePad => {
                if mode != EditorMode::Footprint {
                    return Err("Explode Pad is only available in the Footprint Editor.".into());
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                lib.update(cx, |editor, cx| editor.explode_pad(cx))
            }
            LibraryNav::RecombinePad => {
                if mode != EditorMode::Footprint {
                    return Err("Recombine Pad is only available in the Footprint Editor.".into());
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                lib.update(cx, |editor, cx| editor.recombine_pad(cx))
            }
            LibraryNav::NextSymbolTab => {
                if mode != EditorMode::Symbol {
                    return Err("Next Symbol Tab is only available in the Symbol Editor.".into());
                }
                self.step_mode_tab(EditorMode::Symbol, false, cx);
                Ok(())
            }
            LibraryNav::PrevSymbolTab => {
                if mode != EditorMode::Symbol {
                    return Err("Previous Symbol Tab is only available in the Symbol Editor.".into());
                }
                self.step_mode_tab(EditorMode::Symbol, true, cx);
                Ok(())
            }
            LibraryNav::CloseSymbolTab => {
                if mode != EditorMode::Symbol {
                    return Err("Close Symbol Tab is only available in the Symbol Editor.".into());
                }
                self.close_mode_tab(EditorMode::Symbol, window, cx);
                Ok(())
            }
            LibraryNav::NextFootprintTab => {
                if mode != EditorMode::Footprint {
                    return Err("Next Footprint Tab is only available in the Footprint Editor.".into());
                }
                self.step_mode_tab(EditorMode::Footprint, false, cx);
                Ok(())
            }
            LibraryNav::PrevFootprintTab => {
                if mode != EditorMode::Footprint {
                    return Err("Previous Footprint Tab is only available in the Footprint Editor.".into());
                }
                self.step_mode_tab(EditorMode::Footprint, true, cx);
                Ok(())
            }
            LibraryNav::CloseFootprintTab => {
                if mode != EditorMode::Footprint {
                    return Err("Close Footprint Tab is only available in the Footprint Editor.".into());
                }
                self.close_mode_tab(EditorMode::Footprint, window, cx);
                Ok(())
            }
            LibraryNav::InsertFootprintToBoard => self.insert_footprint_to_board(cx),
            LibraryNav::ExportFootprintSvg => {
                if mode != EditorMode::Footprint {
                    return Err(
                        "Export Footprint as SVG is only available in the Footprint Editor.".into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                lib.update(cx, |editor, cx| editor.export_svg(cx))
            }
            LibraryNav::TogglePadNumbers
            | LibraryNav::TogglePadDisplayMode
            | LibraryNav::ToggleGraphicOutlines
            | LibraryNav::ToggleTextOutlines
            | LibraryNav::ToggleFpAutoZoom
            | LibraryNav::FootprintPlaceAnchor => {
                if mode != EditorMode::Footprint {
                    return Err(
                        "Footprint display toggles are only available in the Footprint Editor."
                            .into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                match nav {
                    LibraryNav::TogglePadNumbers => {
                        lib.update(cx, |editor, cx| editor.toggle_pad_numbers(cx))
                    }
                    LibraryNav::TogglePadDisplayMode => {
                        lib.update(cx, |editor, cx| editor.toggle_pad_display_mode(cx))
                    }
                    LibraryNav::ToggleGraphicOutlines => {
                        lib.update(cx, |editor, cx| editor.toggle_graphic_outlines(cx))
                    }
                    LibraryNav::ToggleTextOutlines => {
                        lib.update(cx, |editor, cx| editor.toggle_text_outlines(cx))
                    }
                    LibraryNav::ToggleFpAutoZoom => {
                        self.fp_auto_zoom = !self.fp_auto_zoom;
                        let on = self.fp_auto_zoom;
                        let libs: Vec<Entity<LibraryEditor>> =
                            self.open_libraries().cloned().collect();
                        for l in libs {
                            l.update(cx, |editor, _| editor.set_fp_auto_zoom(on));
                        }
                        self.message = Some(if on {
                            "Automatic zoom on footprint change: on".into()
                        } else {
                            "Automatic zoom on footprint change: off".into()
                        });
                        cx.notify();
                        Ok(())
                    }
                    LibraryNav::FootprintPlaceAnchor => {
                        lib.update(cx, |editor, cx| {
                            editor.pick_tool(crate::editors::library::Tool::Origin, cx)
                        })
                    }
                    _ => unreachable!(),
                }
            }
            LibraryNav::ExportFootprint => {
                if mode != EditorMode::Footprint {
                    return Err(
                        "Export Footprint is only available in the Footprint Editor.".into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                lib.update(cx, |editor, cx| editor.export_footprint(cx))
            }
            LibraryNav::ImportFootprint => {
                if mode != EditorMode::Footprint {
                    return Err(
                        "Import Footprint is only available in the Footprint Editor.".into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                lib.update(cx, |editor, cx| editor.import_footprint(cx))
            }
            LibraryNav::NewFootprint => {
                if mode != EditorMode::Footprint {
                    return Err("New Footprint is only available in the Footprint Editor.".into());
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                lib.update(cx, |editor, cx| editor.new_footprint_action(cx))
            }
            LibraryNav::DuplicateFootprint => {
                if mode != EditorMode::Footprint {
                    return Err(
                        "Duplicate Footprint is only available in the Footprint Editor.".into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                let reserved = lib
                    .read(cx)
                    .doc
                    .origin_path()
                    .parent()
                    .map(|dir| self.reserved_footprint_stems(dir, None, cx))
                    .unwrap_or_default();
                lib.update(cx, |editor, cx| editor.duplicate_footprint(&reserved, cx))
            }
            LibraryNav::RenameFootprint => {
                if mode != EditorMode::Footprint {
                    return Err(
                        "Rename Footprint is only available in the Footprint Editor.".into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                let dir = lib
                    .read(cx)
                    .doc
                    .origin_path()
                    .parent()
                    .map(Path::to_path_buf);
                let pane_weak = cx.weak_entity();
                let lib_for_check = lib.clone();
                let reserved_fn = Box::new(move |cx: &App| {
                    let Some(ref dir) = dir else {
                        return std::collections::BTreeSet::new();
                    };
                    pane_weak
                        .upgrade()
                        .map(|pane| pane.read(cx).reserved_footprint_stems(dir, Some(&lib_for_check), cx))
                        .unwrap_or_default()
                });
                lib.update(cx, |editor, cx| editor.rename_footprint(reserved_fn, cx))
            }
            LibraryNav::DeleteFootprint => {
                if mode != EditorMode::Footprint {
                    return Err(
                        "Delete Footprint is only available in the Footprint Editor.".into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                lib.update(cx, |editor, cx| editor.delete_footprint(window, cx))
            }
            LibraryNav::CopyFootprint => {
                if mode != EditorMode::Footprint {
                    return Err(
                        "Copy Footprint is only available in the Footprint Editor.".into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                lib.update(cx, |editor, cx| editor.copy_footprint(cx))
            }
            LibraryNav::CutFootprint => {
                if mode != EditorMode::Footprint {
                    return Err("Cut Footprint is only available in the Footprint Editor.".into());
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                lib.update(cx, |editor, cx| editor.cut_footprint(window, cx))
            }
            LibraryNav::PasteFootprint => {
                if mode != EditorMode::Footprint {
                    return Err(
                        "Paste Footprint is only available in the Footprint Editor.".into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                let reserved = lib
                    .read(cx)
                    .doc
                    .origin_path()
                    .parent()
                    .map(|dir| self.reserved_footprint_stems(dir, None, cx))
                    .unwrap_or_default();
                lib.update(cx, |editor, cx| editor.paste_footprint(&reserved, cx))
            }
            LibraryNav::EditPart => {
                if !matches!(mode, EditorMode::Symbol | EditorMode::Footprint) {
                    return Err("Edit Symbol / Footprint is only available in a Library Editor.".into());
                }
                let lib = self
                    .libraries
                    .get(&mode)
                    .ok_or("No library is open.")?
                    .clone();
                lib.update(cx, |editor, cx| editor.edit_part(cx))
            }
            LibraryNav::FootprintProperties => {
                if mode != EditorMode::Footprint {
                    return Err(
                        "Footprint Properties is only available in the Footprint Editor.".into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                lib.update(cx, |editor, cx| editor.footprint_properties(cx))
            }
            LibraryNav::PadTable => {
                if mode != EditorMode::Footprint {
                    return Err("Pad Table is only available in the Footprint Editor.".into());
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint library is open.")?
                    .clone();
                lib.update(cx, |editor, cx| editor.toggle_table(cx))
            }
            LibraryNav::RenumberPads => {
                if mode != EditorMode::Footprint {
                    return Err("Open a footprint in the Footprint Editor first".into());
                }
                let lib = self.libraries.get(&mode).ok_or("No footprint is open")?.clone();
                lib.update(cx, |editor, cx| editor.renumber_pads(cx))
            }
            LibraryNav::PlacePad(kind) => {
                if mode != EditorMode::Footprint {
                    return Err("Open a footprint in the Footprint Editor first".into());
                }
                let lib = self.libraries.get(&mode).ok_or("No footprint is open")?.clone();
                lib.update(cx, |editor, cx| editor.place_pads(kind, cx))
            }
            LibraryNav::PrevPart | LibraryNav::NextPart => {
                if !matches!(mode, EditorMode::Symbol | EditorMode::Footprint) {
                    return Err(
                        "Library part navigation is only available in the Symbol or Footprint Editor."
                            .into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&mode)
                    .ok_or("No library is open.")?
                    .clone();
                let delta = if matches!(nav, LibraryNav::NextPart) { 1 } else { -1 };
                lib.update(cx, |editor, cx| editor.step_part(delta, cx))
            }
            LibraryNav::OpenDirectory | LibraryNav::OpenWithTextEditor => {
                if !matches!(mode, EditorMode::Symbol | EditorMode::Footprint) {
                    return Err(
                        "This action is only available in the Symbol or Footprint Editor.".into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&mode)
                    .ok_or("No library is open.")?
                    .clone();
                let (origin, dirty) = {
                    let ed = lib.read(cx);
                    (ed.doc.origin_path().to_path_buf(), ed.dirty())
                };
                let is_dir = matches!(nav, LibraryNav::OpenDirectory);
                let target = resolve_library_open_target(&origin, is_dir)?;
                if is_dir {
                    let url = datasheet::path_to_file_url(&target);
                    cx.open_url(&url);
                    self.message = Some(format!("Opened {}", target.display()));
                    Ok(())
                } else {
                    let kicad_ed = read_kicad_text_editor();
                    let visual = std::env::var("VISUAL").ok();
                    let editor = std::env::var("EDITOR").ok();
                    let (prog, args) = resolve_text_editor_command(
                        kicad_ed.as_deref(),
                        visual.as_deref(),
                        editor.as_deref(),
                        super::symbol_browser::HostPlatform::current(),
                    )?;
                    let mut child = std::process::Command::new(&prog)
                        .args(&args)
                        .arg(&target)
                        .spawn()
                        .map_err(|e| format!("Could not start text editor '{prog}': {e}"))?;
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                    let unsaved = if dirty {
                        " (unsaved edits in this tab are not on disk yet)"
                    } else {
                        ""
                    };
                    self.message = Some(format!(
                        "Opened {} in {prog}{unsaved}",
                        target.display()
                    ));
                    Ok(())
                }
            }
        }
    }

    fn open_library_table(
        &mut self,
        file: &'static str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let sheet_dir = self
            .sheets
            .get(&self.mode())
            .or_else(|| self.sheets.values().next())
            .and_then(|s| s.doc.path().parent().map(Path::to_path_buf));
        let proj_dir = self
            .project
            .read(cx)
            .project()
            .and_then(|p| p.file.parent().map(Path::to_path_buf))
            .filter(|d| !d.as_os_str().is_empty() && d.is_dir());
        let lib_origin = self
            .libraries
            .get(&self.mode())
            .or_else(|| self.libraries.values().next())
            .map(|l| l.read(cx).doc.origin_path().to_path_buf());
        let path = resolve_library_table_path(
            file,
            sheet_dir.as_deref(),
            proj_dir.as_deref(),
            lib_origin.as_deref(),
            || super::lib_tables::default_global(file),
        )?;
        self.open(path, None, cx);
        Ok(())
    }
}

fn dir_has_kicad_pro(dir: &Path) -> bool {
    std::fs::read_dir(dir).ok().is_some_and(|rd| {
        rd.flatten().any(|e| {
            let p = e.path();
            p.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("kicad_pro"))
                && p.is_file()
        })
    })
}

fn nearest_kicad_pro_dir(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|d| d.is_dir() && dir_has_kicad_pro(d))
        .map(Path::to_path_buf)
}

/// Persisted grid state for one editor mode (Schematic or PCB).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Kept {
    grid_mm: f64,
    fast: [f64; 2],
    on: bool,
    overrides: bulk::GridOverrides,
}

impl Kept {
    fn valid_len(v: f64) -> bool {
        v.is_finite() && (0.001..=1000.0).contains(&v)
    }

    fn sanitized(mut self) -> Option<Self> {
        if !Self::valid_len(self.grid_mm)
            || !Self::valid_len(self.fast[0])
            || !Self::valid_len(self.fast[1])
        {
            return None;
        }
        let clean = |o: Option<f64>| o.filter(|&v| Self::valid_len(v));
        self.overrides.tracks = clean(self.overrides.tracks);
        self.overrides.vias = clean(self.overrides.vias);
        self.overrides.connected = clean(self.overrides.connected);
        self.overrides.text = clean(self.overrides.text);
        self.overrides.graphics = clean(self.overrides.graphics);
        self.overrides.wires = clean(self.overrides.wires);
        Some(self)
    }
}

/// Persisted grid settings for Schematic (`schematic`) and PCB (`pcb`) editors, saved in
/// `theme::settings_file("grids.json")` so choices survive restarts without touching KiCad's
/// own settings files.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct KeptGrids {
    schematic: Option<Kept>,
    pcb: Option<Kept>,
}

impl KeptGrids {
    fn file_from(is_test: bool, test_dir: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
        if is_test {
            return test_dir
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|d| d.join("grids.json"));
        }
        crate::theme::settings_file("grids.json")
    }

    fn file() -> Option<PathBuf> {
        let test_dir = std::env::var_os("BACKPLANE_ECAD_SETTINGS_DIR");
        Self::file_from(cfg!(test), test_dir.as_deref())
    }

    fn read(file: &Path) -> Option<Self> {
        let raw: Self = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        Some(Self {
            schematic: raw.schematic.and_then(Kept::sanitized),
            pcb: raw.pcb.and_then(Kept::sanitized),
        })
    }

    fn write(&self, file: &Path) -> Result<(), String> {
        let shown = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
        std::fs::create_dir_all(file.parent().unwrap_or(Path::new("."))).map_err(|e| shown(&e))?;
        let text = serde_json::to_vec_pretty(self).map_err(|e| shown(&e))?;
        crate::engine::write_atomic(file, &text).map_err(|e| shown(&e))
    }

    fn kept() -> Self {
        Self::file().and_then(|f| Self::read(&f)).unwrap_or_default()
    }

    fn slot_mut(&mut self, mode: EditorMode) -> Option<&mut Option<Kept>> {
        match mode {
            EditorMode::Schematic => Some(&mut self.schematic),
            EditorMode::Pcb => Some(&mut self.pcb),
            _ => None,
        }
    }

    fn slot(&self, mode: EditorMode) -> Option<Kept> {
        match mode {
            EditorMode::Schematic => self.schematic,
            EditorMode::Pcb => self.pcb,
            _ => None,
        }
    }

    fn take_from(&mut self, sheet: &Sheet, mode: EditorMode, base_grid_mm: f64) -> Result<(), String> {
        let Some(slot) = self.slot_mut(mode) else { return Ok(()) };
        let v = &sheet.view;
        let kept = Kept {
            grid_mm: if Kept::valid_len(base_grid_mm) { base_grid_mm } else { v.grid_mm },
            fast: [v.fast_grid_1, v.fast_grid_2],
            on: v.grid_overrides,
            overrides: sheet.grid_overrides,
        };
        let Some(kept) = kept.sanitized() else { return Ok(()) };
        *slot = Some(kept);
        let Some(file) = Self::file() else {
            return if cfg!(test) { Ok(()) } else { Err("There is no settings folder".into()) };
        };
        let mut merged = Self::read(&file).unwrap_or(*self);
        if let Some(dst) = merged.slot_mut(mode) {
            *dst = Some(kept);
        }
        merged.write(&file)
    }

    fn put_on(&self, sheet: &mut Sheet, mode: EditorMode) {
        let Some(k) = self.slot(mode) else { return };
        [sheet.view.fast_grid_1, sheet.view.fast_grid_2] = k.fast;
        sheet.view.grid_overrides = k.on;
        sheet.grid_overrides = k.overrides;
    }

    fn apply_to_status_bar(&self, bar: &mut ui::StatusBarState) {
        if let Some(s) = self.schematic {
            bar.show_grid_of(true);
            bar.grid_mm = s.grid_mm;
        }
        bar.show_grid_of(false);
        if let Some(p) = self.pcb {
            bar.grid_mm = p.grid_mm;
        }
    }
}

/// For a fill that comes by itself after an edit of the person.
#[derive(Clone)]
struct AfterEdit {
    /// The step of that edit. None when it was only in the project.
    joins: Option<crate::engine::steps::Joinable>,
    /// What could be redone when the fill began.
    redo: Option<u64>,
    /// These are the zones that stitching vias went into when others were poured, and what is told of the whole.
    around: Option<String>,
}
impl AfterEdit {
    fn undone_since(&self, redo: Option<u64>) -> bool {
        redo.is_some() && redo != self.redo
    }
}

/// Puts a refill in as a part of the step `joins`, or as one of its own when that is not the last any more.
pub(crate) fn finish_fill_onto(doc: &mut Document, joins: Option<crate::engine::steps::Joinable>, actor: Option<&str>, filled: crate::engine::Filled) -> Result<Vec<u64>, String> {
    onto_step(doc, joins, |doc| doc.finish_fill(actor, filled))
}
fn onto_step<T>(doc: &mut Document, joins: Option<crate::engine::steps::Joinable>, work: impl FnOnce(&mut Document) -> Result<T, String>) -> Result<T, String> {
    match joins.filter(|j| doc.history().last_group().as_ref() == Some(j)) {
        Some(j) => crate::engine::steps::onto(Some(j), || work(doc)),
        None => work(doc),
    }
}

/// Take back the grouped step recorded after `earlier`, leaving no Redo entry for the failed batch.
fn rollback_together_step(doc: &mut Document, earlier: Option<u64>) -> Result<bool, String> {
    let step = doc.history().last().filter(|s| Some(*s) != earlier);
    let mut any = false;
    while step.is_some() && doc.history().last() == step {
        doc.take_back()?;
        any = true;
    }
    Ok(any)
}

fn resolve_design_block_project_dir(
    proj_file: Option<&Path>,
    sheet_path: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(dir) = proj_file
        .and_then(Path::parent)
        .filter(|d| !d.as_os_str().is_empty() && d.is_dir())
    {
        return Some(dir.to_path_buf());
    }
    let sheet_dir = sheet_path.and_then(Path::parent)?;
    nearest_kicad_pro_dir(sheet_dir).or_else(|| Some(sheet_dir.to_path_buf()))
}

fn resolve_library_table_path(
    file: &str,
    sheet_dir: Option<&Path>,
    project_dir: Option<&Path>,
    lib_origin: Option<&Path>,
    global_fallback: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<PathBuf, String> {
    resolve_library_table_path_with(
        file,
        sheet_dir,
        project_dir,
        lib_origin,
        nearest_kicad_pro_dir,
        global_fallback,
    )
}

fn resolve_library_table_path_with(
    file: &str,
    sheet_dir: Option<&Path>,
    project_dir: Option<&Path>,
    lib_origin: Option<&Path>,
    nearest_project: impl Fn(&Path) -> Option<PathBuf>,
    global_fallback: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<PathBuf, String> {
    let valid_proj = project_dir.filter(|d| d.is_dir());
    if let Some(sdir) = sheet_dir.filter(|d| d.is_dir()) {
        if let Some(pdir) = valid_proj
            && sdir.starts_with(pdir)
        {
            return Ok(pdir.join(file));
        }
        if let Some(found) = nearest_project(sdir) {
            return Ok(found.join(file));
        }
        return Ok(sdir.join(file));
    }
    if let Some(pdir) = valid_proj {
        return Ok(pdir.join(file));
    }
    if let Some(origin) = lib_origin
        && let Some(found) = origin.parent().and_then(|d| nearest_project(d))
    {
        return Ok(found.join(file));
    }
    global_fallback()
}

fn read_kicad_text_editor() -> Option<String> {
    let path = crate::engine::kicad_settings()?.join("kicad_common.json");
    let text = std::fs::read_to_string(path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&text).ok()?;
    let ed = val.get("system")?.get("text_editor")?.as_str()?.trim();
    (!ed.is_empty()).then(|| ed.to_owned())
}

fn split_command_line(raw: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quote_ch: Option<char> = None;
    for ch in raw.chars() {
        match quote_ch {
            Some(q) if ch == q => quote_ch = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => quote_ch = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    parts.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
}

fn strip_matching_quotes(s: &str) -> &str {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"'))
            || (s.starts_with('\'') && s.ends_with('\'')))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn resolve_text_editor_command(
    kicad_setting: Option<&str>,
    visual_env: Option<&str>,
    editor_env: Option<&str>,
    platform: super::symbol_browser::HostPlatform,
) -> Result<(String, Vec<String>), String> {
    let candidates = [
        (kicad_setting, true),
        (visual_env, false),
        (editor_env, false),
    ];
    for (raw, from_kicad_setting) in candidates {
        let Some(raw) = raw else { continue };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let unquoted = strip_matching_quotes(trimmed);
        // On Windows, KiCad stores `system.text_editor` as a bare executable path (e.g.
        // `C:\Program Files\Notepad++\notepad++.exe`) and executes it whole without splitting
        // (`common/gestfich.cpp:176-245`). Also accept any unsplit existing file path whole.
        if (from_kicad_setting && platform == super::symbol_browser::HostPlatform::Windows)
            || Path::new(unquoted).is_file()
        {
            return Ok((unquoted.to_owned(), Vec::new()));
        }
        let mut parts = split_command_line(trimmed);
        if !parts.is_empty() {
            let prog = parts.remove(0);
            return Ok((prog, parts));
        }
    }
    match platform {
        super::symbol_browser::HostPlatform::MacOs => {
            Ok(("/usr/bin/open".into(), vec!["-e".into()]))
        }
        super::symbol_browser::HostPlatform::Windows => Ok(("notepad.exe".into(), Vec::new())),
        super::symbol_browser::HostPlatform::Linux => Err(
            "No text editor is configured. Set system.text_editor in KiCad preferences or $EDITOR."
                .into(),
        ),
    }
}

fn resolve_library_open_target(origin: &Path, directory: bool) -> Result<PathBuf, String> {
    if directory {
        let dir = origin
            .parent()
            .filter(|d| d.is_dir())
            .ok_or("Save the library to disk before opening its directory.")?;
        Ok(dir.to_path_buf())
    } else if origin.is_file() {
        Ok(origin.to_path_buf())
    } else {
        Err("Save the library to disk before opening it in a text editor.".into())
    }
}
#[derive(Clone, Copy)]
enum SelectAction {
    SameSheet,
    OnSheet,
    NetChain,
    Filter,
    Rect,
    Lasso,
    DeleteTool,
}
/// The command palette's ids.
/// Resolves a direct copper layer switch command (`FrontLayer`, `BackLayer`, `InnerLayer(1..=30)`)
/// against the board's enabled copper layers (`PCB_EDIT_FRAME::SwitchLayer`, `pcb_edit_frame.cpp:3682-3698`).
fn direct_copper_layer_target(command: Command, layers: &[LayerInfo]) -> Result<String, String> {
    let target = match command {
        Command::FrontLayer => FRONT.to_owned(),
        Command::BackLayer => BACK.to_owned(),
        Command::InnerLayer(n) if (1..=30).contains(&n) => format!("In{n}.Cu"),
        Command::InnerLayer(n) => return Err(format!("Inner layer {n} is out of range (1..=30)")),
        _ => return Err("Not a direct copper layer command".into()),
    };
    if layers.iter().any(|l| l.copper && l.name == target) {
        Ok(target)
    } else {
        Err(format!("{target} is not enabled on this board"))
    }
}

fn palette(id: &str) -> Option<Entry> {
    use Entry::*;
    if let Some(op) = AlignOp::from_palette_id(id) {
        return Some(Align(op));
    }
    if let Some(axis) = align::CenterAxis::from_palette_id(id) {
        return Some(CenterBetween(axis));
    }
    let mode = |m| Some(Act(UiAction::SwitchMode(m)));
    let export = |f| Some(Act(UiAction::Export(f)));
    Some(Run(match id {
        "file.open" => Command::Open,
        "file.save" => Command::Save,
        "file.save_as" => Command::SaveAs,
        "file.save_copy" => Command::SaveCopy,
        "file.revert" => Command::Revert,
        "file.upgrade_format" => Command::UpgradeFormat,
        "tools.bom" => return Some(Fields),
        "tools.assign_footprints" => return Some(Assign),
        "file.export_older" => return Some(OlderVersion),
        "file.append_board" => return Some(AppendBoard),
        "file.import_sheet" => return Some(ImportSheet),
        "sheet.draw_from_file" => return Some(DrawSheetFromFile),
        "file.export_cmp" => return Some(ExportCmp),
        "file.import_fp_assignments" => return Some(ImportFpAssignments),
        "file.export_rpt" => return Some(ExportRpt),
        "inspect.footprint_associations" => return Some(FootprintAssociations),
        "inspect.diff_footprint" => return Some(DiffFootprint),
        "inspect.diff_symbol" => return Some(DiffSymbol),
        "inspect.check_symbol" => return Some(CheckSymbol),
        "library.check_footprint" => return Some(CheckFootprint),
        "library.show_footprint_users" => return Some(ShowFootprintUsers),
        "library.symbol_fields_table" => {
            return Some(LibrarySymbolFields { related_only: false })
        }
        "library.related_symbol_fields_table" => {
            return Some(LibrarySymbolFields { related_only: true })
        }
        "library.footprint_fields_table" => return Some(LibraryFootprintFields),
        "inspect.compare_board_with_file" => return Some(CompareFile(compare_file::CompareKind::Board)),
        "inspect.compare_schematic_with_file" => return Some(CompareFile(compare_file::CompareKind::Schematic)),
        "inspect.compare_library_with_file" => return Some(CompareFile(compare_file::CompareKind::SymbolLibrary)),
        "inspect.compare_footprint_library_with_file" => return Some(CompareFile(compare_file::CompareKind::FootprintLibrary)),
        "edit.autoplace_offboard" => return Some(Autoplace { selected_only: false }),
        "edit.autoplace_selected" => return Some(Autoplace { selected_only: true }),
        "library.prev_unit" => return Some(LibraryNav(self::LibraryNav::PrevUnit)),
        "library.next_unit" => return Some(LibraryNav(self::LibraryNav::NextUnit)),
        "library.prev_part" => return Some(LibraryNav(self::LibraryNav::PrevPart)),
        "library.next_part" => return Some(LibraryNav(self::LibraryNav::NextPart)),
        "library.open_directory" => return Some(LibraryNav(self::LibraryNav::OpenDirectory)),
        "library.new_library" => return Some(NewLibrary),
        "library.add_library" => return Some(AddLibrary),
        "library.pin_library" => return Some(PinLibrary { pin: true }),
        "library.unpin_library" => return Some(PinLibrary { pin: false }),
        "library.open_with_text_editor" => {
            return Some(LibraryNav(self::LibraryNav::OpenWithTextEditor))
        }
        "tools.manage_symbol_libraries" => {
            return Some(ManageLibTable(super::lib_tables::SYM))
        }
        "tools.manage_footprint_libraries" => {
            return Some(ManageLibTable(super::lib_tables::FP))
        }
        "tools.manage_design_block_libraries" => {
            return Some(ManageLibTable(super::lib_tables::DESIGN_BLOCK))
        }
        "view.design_blocks" => return Some(DesignBlocks),
        "design_blocks.properties" => return Some(DesignBlockProperties),
        "design_blocks.delete" => return Some(DesignBlockDelete),
        "design_blocks.place" => return Some(DesignBlockPlace),
        "design_blocks.place_as_sheet" => return Some(DesignBlockPlaceAsSheet),
        "design_blocks.save_sheet" | "design_blocks.save_board" => return Some(DesignBlockSaveSheet),
        "design_blocks.update_from_sheet" | "design_blocks.update_from_board" => {
            return Some(DesignBlockUpdateFromSheet)
        }
        "design_blocks.save_selection" => return Some(DesignBlockSaveSelection),
        "design_blocks.update_from_selection" => return Some(DesignBlockUpdateFromSelection),
        "design_blocks.place_linked" => return Some(DesignBlockPlaceLinked),
        "design_blocks.save_to_linked" => return Some(DesignBlockSaveToLinked),
        "design_blocks.apply_layout" => return Some(DesignBlockApplyLayout),
        "tools.configure_paths" => return Some(ConfigurePaths),
        "sch.rescue_symbols" => return Some(SymbolLinks(true)),
        "sch.remap_symbols" => return Some(SymbolLinks(false)),
        "sch.change_sheet" => return Some(ChangeSheet),
        "team.checkin" => return Some(Team(team_library::Action::CheckIn)),
        "team.update" => return Some(Team(team_library::Action::Update)),
        "team.partcheckin" => return Some(Team(team_library::Action::PartCheckIn)),
        "team.revise" => return Some(Team(team_library::Action::Revise)),
        "team.cancel" => return Some(Team(team_library::Action::Cancel)),
        "team.unlock" => return Some(Team(team_library::Action::Unlock)),
        "team.release" => return Some(Team(team_library::Action::Release)),
        "team.transition" => return Some(Team(team_library::Action::Transition)),
        "team.history" => return Some(Team(team_library::Action::History)),
        "wizard.show" => return Some(Wizard(footprint_wizard::Action::Show)),
        "wizard.reset" => return Some(Wizard(footprint_wizard::Action::Reset)),
        "wizard.export" => return Some(Wizard(footprint_wizard::Action::Export)),
        "sch.remote_symbols" => return Some(RemoteSymbols),
        "team.assign" => return Some(Team(team_library::Action::Assign)),
        "team.upgrade" => return Some(Team(team_library::Action::Upgrade)),
        "sch.net_chain_create" => return Some(Chain(net_chain_edit::Action::Create)),
        "sch.net_chain_between" => return Some(Chain(net_chain_edit::Action::Between)),
        "sch.net_chain_rename" => return Some(Chain(net_chain_edit::Action::Rename)),
        "sch.net_chain_remove" => return Some(Chain(net_chain_edit::Action::Remove)),
        "sch.net_chain_replace" => return Some(Chain(net_chain_edit::Action::Replace)),
        "api.reload" => return Some(Plugins(false)),
        "api.folder" => return Some(Plugins(true)),
        "file.embed_add" => return Some(Embedded(embedded_files::Operation::Add)),
        "file.embed_extract" => return Some(Embedded(embedded_files::Operation::Extract)),
        "file.embed_remove" => return Some(Embedded(embedded_files::Operation::Remove)),
        "tools.migrate_3d_models" => return Some(Migrate3DModels),
        "route.settings" => return Some(RouterSettings),
        "route.diff_pair_dimensions" => return Some(DiffPairDimensions),
        "tune.settings" => return Some(TuneSettings),
        "edit.convert_stacked_pins" => return Some(LibraryNav(self::LibraryNav::ConvertStackedPins)),
        "edit.explode_stacked_pin" => return Some(LibraryNav(self::LibraryNav::ExplodeStackedPin)),
        "library.flatten_symbol" => return Some(LibraryNav(self::LibraryNav::FlattenSymbol)),
        "library.push_pin_length" => return Some(LibraryNav(self::LibraryNav::PushPinLength)),
        "library.push_pin_name_size" => return Some(LibraryNav(self::LibraryNav::PushPinNameSize)),
        "library.push_pin_num_size" => return Some(LibraryNav(self::LibraryNav::PushPinNumSize)),
        "library.repair_footprint" => return Some(LibraryNav(self::LibraryNav::RepairFootprint)),
        "library.duplicate_increment_pads" => {
            return Some(LibraryNav(self::LibraryNav::DuplicateIncrementPads))
        }
        "library.export_symbol_svg" => return Some(LibraryNav(self::LibraryNav::ExportSymbolSvg)),
        "library.export_symbol_view" => return Some(LibraryNav(self::LibraryNav::ExportSymbolView)),
        "library.save_library_as" => return Some(LibraryNav(self::LibraryNav::SaveLibraryAs)),
        "library.save_library_as_packed" => {
            return Some(LibraryNav(self::LibraryNav::SaveLibraryAsPacked))
        }
        "library.save_library_as_unpacked" => {
            return Some(LibraryNav(self::LibraryNav::SaveLibraryAsUnpacked))
        }
        "library.save_symbol_as" => return Some(LibraryNav(self::LibraryNav::SaveSymbolAs)),
        "library.save_symbol_copy_as" => {
            return Some(LibraryNav(self::LibraryNav::SaveSymbolCopyAs))
        }
        "library.update_symbol_fields" => {
            return Some(LibraryNav(self::LibraryNav::UpdateSymbolFields))
        }
        "library.edit_symbol_pin_maps" => {
            return Some(LibraryNav(self::LibraryNav::EditSymbolPinMaps))
        }
        "library.explode_pad" => return Some(LibraryNav(self::LibraryNav::ExplodePad)),
        "library.recombine_pad" => return Some(LibraryNav(self::LibraryNav::RecombinePad)),
        "library.add_symbol_to_schematic" => {
            return Some(LibraryNav(self::LibraryNav::AddSymbolToSchematic))
        }
        "library.insert_footprint_to_board" => {
            return Some(LibraryNav(self::LibraryNav::InsertFootprintToBoard))
        }
        "library.export_footprint_svg" => {
            return Some(LibraryNav(self::LibraryNav::ExportFootprintSvg))
        }
        "library.next_symbol_tab" => return Some(LibraryNav(self::LibraryNav::NextSymbolTab)),
        "library.prev_symbol_tab" => return Some(LibraryNav(self::LibraryNav::PrevSymbolTab)),
        "library.close_symbol_tab" => return Some(LibraryNav(self::LibraryNav::CloseSymbolTab)),
        "library.next_footprint_tab" => return Some(LibraryNav(self::LibraryNav::NextFootprintTab)),
        "library.prev_footprint_tab" => return Some(LibraryNav(self::LibraryNav::PrevFootprintTab)),
        "library.close_footprint_tab" => {
            return Some(LibraryNav(self::LibraryNav::CloseFootprintTab))
        }
        "library.export_symbol" => return Some(LibraryNav(self::LibraryNav::ExportSymbol)),
        "library.import_symbol" => return Some(LibraryNav(self::LibraryNav::ImportSymbol)),
        "library.export_footprint" => return Some(LibraryNav(self::LibraryNav::ExportFootprint)),
        "library.import_footprint" => return Some(LibraryNav(self::LibraryNav::ImportFootprint)),
        "library.toggle_pin_numbers" => {
            return Some(LibraryNav(self::LibraryNav::TogglePinNumbers))
        }
        "library.toggle_hidden_pins" => {
            return Some(LibraryNav(self::LibraryNav::ToggleHiddenPins))
        }
        "library.toggle_hidden_fields" => {
            return Some(LibraryNav(self::LibraryNav::ToggleHiddenFields))
        }
        "library.toggle_electrical_types" => {
            return Some(LibraryNav(self::LibraryNav::ToggleElectricalTypes))
        }
        "library.toggle_pin_alt_icons" => {
            return Some(LibraryNav(self::LibraryNav::TogglePinAltIcons))
        }
        "library.toggle_synced_pins_mode" => {
            return Some(LibraryNav(self::LibraryNav::ToggleSyncedPinsMode))
        }
        "library.toggle_library_tree" => {
            return Some(LibraryNav(self::LibraryNav::ToggleLibraryTree))
        }
        "library.hide_library_tree" => {
            return Some(LibraryNav(self::LibraryNav::HideLibraryTree))
        }
        "library.focus_tree_search" => {
            return Some(LibraryNav(self::LibraryNav::FocusTreeSearch))
        }
        "library.toggle_pad_numbers" => {
            return Some(LibraryNav(self::LibraryNav::TogglePadNumbers))
        }
        "library.toggle_pad_display_mode" => {
            return Some(LibraryNav(self::LibraryNav::TogglePadDisplayMode))
        }
        "library.toggle_graphic_outlines" => {
            return Some(LibraryNav(self::LibraryNav::ToggleGraphicOutlines))
        }
        "library.toggle_text_outlines" => {
            return Some(LibraryNav(self::LibraryNav::ToggleTextOutlines))
        }
        "library.toggle_fp_auto_zoom" => {
            return Some(LibraryNav(self::LibraryNav::ToggleFpAutoZoom))
        }
        "library.footprint_place_anchor" => {
            return Some(LibraryNav(self::LibraryNav::FootprintPlaceAnchor))
        }
        "library.new_symbol" => return Some(LibraryNav(self::LibraryNav::NewSymbol)),
        "library.duplicate_symbol" => return Some(LibraryNav(self::LibraryNav::DuplicateSymbol)),
        "library.derive_symbol" => return Some(LibraryNav(self::LibraryNav::DeriveSymbol)),
        "library.rename_symbol" => return Some(LibraryNav(self::LibraryNav::RenameSymbol)),
        "library.delete_symbol" => return Some(LibraryNav(self::LibraryNav::DeleteSymbol)),
        "library.edit_part" => return Some(LibraryNav(self::LibraryNav::EditPart)),
        "library.footprint_properties" => return Some(LibraryNav(self::LibraryNav::FootprintProperties)),
        "library.copy_symbol" => return Some(LibraryNav(self::LibraryNav::CopySymbol)),
        "library.cut_symbol" => return Some(LibraryNav(self::LibraryNav::CutSymbol)),
        "library.paste_symbol" => return Some(LibraryNav(self::LibraryNav::PasteSymbol)),
        "library.symbol_draw_lines" => {
            return Some(LibraryNav(self::LibraryNav::SymbolTool(super::library::Tool::Line)))
        }
        "library.symbol_draw_polygon" => {
            return Some(LibraryNav(self::LibraryNav::SymbolTool(super::library::Tool::Polygon)))
        }
        "library.symbol_place_pin" => {
            return Some(LibraryNav(self::LibraryNav::SymbolTool(super::library::Tool::Pin)))
        }
        "library.symbol_place_text" => {
            return Some(LibraryNav(self::LibraryNav::SymbolTool(super::library::Tool::Text)))
        }
        "library.symbol_draw_text_box" => {
            return Some(LibraryNav(self::LibraryNav::SymbolTool(super::library::Tool::TextBox)))
        }
        "library.symbol_place_anchor" => {
            return Some(LibraryNav(self::LibraryNav::SymbolTool(super::library::Tool::Origin)))
        }
        "library.pin_table" => return Some(LibraryNav(self::LibraryNav::PinTable)),
        "library.new_footprint" => return Some(LibraryNav(self::LibraryNav::NewFootprint)),
        "library.duplicate_footprint" => return Some(LibraryNav(self::LibraryNav::DuplicateFootprint)),
        "library.rename_footprint" => return Some(LibraryNav(self::LibraryNav::RenameFootprint)),
        "library.delete_footprint" => return Some(LibraryNav(self::LibraryNav::DeleteFootprint)),
        "library.copy_footprint" => return Some(LibraryNav(self::LibraryNav::CopyFootprint)),
        "library.cut_footprint" => return Some(LibraryNav(self::LibraryNav::CutFootprint)),
        "library.paste_footprint" => return Some(LibraryNav(self::LibraryNav::PasteFootprint)),
        "library.pad_table" => return Some(LibraryNav(self::LibraryNav::PadTable)),
        "library.renumber_pads" => return Some(LibraryNav(self::LibraryNav::RenumberPads)),
        "library.place_pad" => return Some(LibraryNav(self::LibraryNav::PlacePad(None))),
        "library.place_tht_pad" => return Some(LibraryNav(self::LibraryNav::PlacePad(Some(super::library::place_pads::PadType::Through)))),
        "library.place_smd_pad" => return Some(LibraryNav(self::LibraryNav::PlacePad(Some(super::library::place_pads::PadType::Surface)))),
        "library.place_npth_pad" => return Some(LibraryNav(self::LibraryNav::PlacePad(Some(super::library::place_pads::PadType::Unplated)))),
        "library.place_paste_pad" => return Some(LibraryNav(self::LibraryNav::PlacePad(Some(super::library::place_pads::PadType::Paste)))),
        "help.bus_syntax" => return Some(BusSyntaxHelp),
        "help.list_hotkeys" => return Some(ListHotkeys),
        "help.about" => return Some(About),
        "inspect.compare_with_history" => return Some(CompareHistory),
        "file.rescue_autosave" => return Some(Rescue),
        "view.version_control" => return Some(VersionControl),
        "view.search" => return Some(Search),
        "help.getting_started" => return Some(Help(help_links::Link::GettingStarted)),
        "help.manual" => return Some(Help(help_links::Link::Manual)),
        "help.get_involved" => return Some(Help(help_links::Link::GetInvolved)),
        "help.donate" => return Some(Help(help_links::Link::Donate)),
        "help.report_bug" => return Some(Help(help_links::Link::ReportBug)),
        "plan.accept" => return Some(Plan(plan::menu::Choice::Accept)),
        "plan.reject" => return Some(Plan(plan::menu::Choice::Reject)),
        "plan.move_to_layer" => return Some(Plan(plan::menu::Choice::MoveToLayer)),
        "plan.approve_layer" => return Some(Plan(plan::menu::Choice::ApproveLayer)),
        "plan.reject_layer" => return Some(Plan(plan::menu::Choice::RejectLayer)),
        "file.export_footprints" => return Some(ExportFootprints),
        "file.export_symbols" => return Some(ExportSymbols),
        "file.export_drawing_to_clipboard" => return Some(ExportDrawingToClipboard),
        "inspect.exclude_marker" => return Some(ExcludeMarker),
        "tool.characteristics_table" => return Some(CharacteristicsTable),
        "board_structure.editFeature" => return Some(Structure(board_structure::Tool::Edit)),
        "board_structure.drawBoundary" => return Some(Structure(board_structure::Tool::DrawBoundary)),
        "board_structure.assignStack" => return Some(Structure(board_structure::Tool::Assign)),
        "board_structure.editBoundary" => return Some(Structure(board_structure::Tool::EditBoundary)),
        "board_structure.drawRegion" => return Some(Structure(board_structure::Tool::Region)),
        "board_structure.drawRigidRegion" => return Some(Structure(board_structure::Tool::Rigid)),
        "board_structure.drawFlexRegion" => return Some(Structure(board_structure::Tool::Flex)),
        "board_structure.drawBend" => return Some(Structure(board_structure::Tool::Bend)),
        "board_structure.drawStiffener" => return Some(Structure(board_structure::Tool::Stiffener)),
        "tool.microwave_gap" => return Some(Microwave(microwave::MicrowaveKind::Gap)),
        "tool.microwave_stub" => return Some(Microwave(microwave::MicrowaveKind::Stub)),
        "tool.microwave_stub_arc" => return Some(Microwave(microwave::MicrowaveKind::StubArc)),
        "tool.microwave_inductor" => return Some(MicrowaveInductor),
        "tool.microwave_polygon" => return Some(MicrowavePolygon),
        "edit.convert_image_to_outlines" => return Some(ConvertImageToOutlines),
        "tool.copper_thieving_zone" => return Some(CopperThievingZone),
        "multichannel.repeat_layout" => return Some(RepeatLayout),
        "multichannel.update_linked_layouts" => return Some(UpdateLinkedLayouts),
        "multichannel.unlink_layout" => return Some(UnlinkLayout),
        "multichannel.generate_placement_rule_areas" => return Some(GeneratePlacementRuleAreas),
        "multichannel.expand_to_matching_topology" => return Some(ExpandToMatchingTopology),
        "multichannel.expand_to_largest_topology" => return Some(ExpandToLargestTopology),
        "view.highlight_net_chain" => return Some(HighlightNetChain),
        "view.clear_highlight" => return Some(ClearHighlight),
        "view.update_net_highlighting" => return Some(UpdateNetHighlighting),
        "view.mark_sim_exclusions" => return Some(MarkSimExclusions),
        "view.show_op_voltages" => return Some(ShowOpVoltages),
        "view.show_op_currents" => return Some(ShowOpCurrents),
        "view.update_local_ratsnest" => return Some(UpdateLocalRatsnest),
        "view.rehatch_shapes" => return Some(RehatchShapes),
        "tools.repair_board" => return Some(RepairBoard),
        "table.select_columns" => return Some(TableSelect(table_select::TableSelectionScope::Columns)),
        "table.select_rows" => return Some(TableSelect(table_select::TableSelectionScope::Rows)),
        "table.select_table" => return Some(TableSelect(table_select::TableSelectionScope::WholeTable)),
        "table.choose_columns" => return Some(TableChooseColumns),
        "tree.expand_all" => return Some(TreeExpandAll),
        "tree.collapse_all" => return Some(TreeCollapseAll),
        "footprint.load_from_board" => return Some(LoadFootprintFromBoard),
        "board.collect_3d_models" => return Some(Collect3DModels),
        "board.extract_3d_models" => return Some(Extract3DModels),
        "board.edit_assembly" => return Some(EditAssembly),
        "file.import_foreign" => return Some(ImportForeign),
        "tools.em_simulator" => return Some(EmSimulator { chosen: false }),
        "tools.em_simulate_selected" => return Some(EmSimulator { chosen: true }),
        "tools.board_statistics" => return Some(Statistics),
        "tools.text_variables" => return Some(Variables),
        "tools.spice" | "sch.spice" => return Some(Spice),
        "sim.run" => return Some(SimRun),
        "sim.stop" => return Some(SimStop),
        "sim.probe" => return Some(SimProbe),
        "sim.tune" => return Some(SimTune),
        "sim.export_csv" => return Some(SimExportCsv),
        "sim.export_png" => return Some(SimExportPng),
        "sim.export_to_clipboard" => return Some(SimExportToClipboard),
        "sim.export_plot_to_schematic" => return Some(SimExportPlotToSchematic),
        "sim.toggle_legend" => return Some(SimToggleLegend),
        "sim.toggle_cursors" => return Some(SimToggleCursors),
        "sim.toggle_track_cursor" => return Some(SimToggleTrackCursor),
        "sim.toggle_smith_chart" => return Some(SimToggleSmithChart),
        "sim.edit_analysis" => return Some(SimEditAnalysis),
        "sim.user_defined_signals" => return Some(SimUserDefinedSignals),
        "sim.toggle_dotted_secondary" => return Some(SimToggleDottedSecondary),
        "sim.toggle_dark_mode_plots" => return Some(SimToggleDarkModePlots),
        "sim.toggle_probes" => return Some(SimToggleProbes),
        "sim.toggle_tuner" => return Some(SimToggleTuner),
        "sim.show_netlist" => return Some(SimShowNetlist),
        "sim.toggle_console" => return Some(SimToggleConsole),
        "sim.toggle_side_panel" => return Some(SimToggleSidePanel),
        "sim.zoom_in_x" => return Some(SimZoomInX),
        "sim.zoom_out_x" => return Some(SimZoomOutX),
        "sim.zoom_in_y" => return Some(SimZoomInY),
        "sim.zoom_out_y" => return Some(SimZoomOutY),
        "sim.undo_zoom" => return Some(SimUndoZoom),
        "sim.redo_zoom" => return Some(SimRedoZoom),
        "sim.open_workbook" => return Some(SimOpenWorkbook),
        "sim.save_workbook" => return Some(SimSaveWorkbook),
        "sim.save_workbook_as" => return Some(SimSaveWorkbookAs),
        "tools.pcb_calculator" => return Some(Calculator),
        "edit.sheet_page" => return Some(SheetPage),
        "edit.add_top_sheet" => return Some(AddTopSheet),
        "file.print" => Command::Print,
        "file.export" => Command::Export,
        "file.export_gerbers" => return export(ui::ExportFormat::Gerbers),
        "file.export_drill" => return export(ui::ExportFormat::ExcellonDrill),
        "file.export_bom" => return export(ui::ExportFormat::BomCsv),
        "file.export_bom_legacy" => return Some(Entry::ExportBomLegacy),
        "file.export_pos" => return export(ui::ExportFormat::PositionCpl),
        "file.export_ipc2581" => return export(ui::ExportFormat::Ipc2581),
        "file.export_ipcd356" => return export(ui::ExportFormat::IpcD356),
        "file.export_gencad" => return export(ui::ExportFormat::GenCad),
        "file.export_odb" => return export(ui::ExportFormat::Odb),
        "file.export_hyperlynx" => return export(ui::ExportFormat::Hyperlynx),
        "file.export_specctra_dsn" => return export(ui::ExportFormat::SpecctraDsn),
        "file.import_specctra_ses" => return Some(ImportSpecctraSession),
        "file.import_netlist" => return Some(ImportNetlist),
        "file.export_dxf" => return export(ui::ExportFormat::Dxf),
        "file.export_stats" => return export(ui::ExportFormat::Stats),
        "file.export_stackup" => return export(ui::ExportFormat::Stackup),
        "file.export_netlist" => return export(ui::ExportFormat::SchNetlist),
        "file.export_step" => return export(ui::ExportFormat::Step3d),
        "file.export_vrml" => return export(ui::ExportFormat::Vrml),
        "file.export_glb" => return export(ui::ExportFormat::Glb),
        "file.export_brep" => return export(ui::ExportFormat::Brep),
        "file.export_stl" => return export(ui::ExportFormat::Stl),
        "file.export_ply" => return export(ui::ExportFormat::Ply),
        "file.export_xao" => return export(ui::ExportFormat::Xao),
        "file.export_idf" => return export(ui::ExportFormat::Idf),
        "edit.undo" => Command::Undo,
        "edit.redo" => Command::Redo,
        "view.fit" => Command::Fit,
        "view.3d" => Command::Page(EditorMode::Viewer3D),
        "view.split_right" => Command::SplitRight,
        "view.split_down" => Command::SplitDown,
        "view.schematic_beside" => Command::Beside(EditorMode::Schematic),
        "view.board_beside" => Command::Beside(EditorMode::Pcb),
        "view.3d_beside" => Command::Beside(EditorMode::Viewer3D),
        "view.new_window" => Command::NewWindow,
        "view.schematic_window" => Command::InWindow(EditorMode::Schematic),
        "view.board_window" => Command::InWindow(EditorMode::Pcb),
        "view.3d_window" => Command::InWindow(EditorMode::Viewer3D),
        "view.close_pane" => Command::ClosePane,
        "view.next_pane" => Command::NextPane,
        "view.next_tab" => Command::NextTab,
        "view.previous_tab" => Command::PreviousTab,
        "view.close_tab" => Command::CloseTab,
        "view.nets" => return Some(Act(UiAction::TogglePanel(ui::PanelId::NetInspector))),
        "view.plan" => return Some(Act(UiAction::TogglePanel(ui::PanelId::Plan))),
        "view.plan_view" => Command::PlanView,
        "plan.corridor" => Command::PlanCorridor,
        "plan.plane" => Command::PlanPlane,
        "file.page_settings" => return Some(PageSettings),
        "select.unconnected" => Command::SelectUnconnected,
        "edit.repeat" => Command::RepeatLast,
        "edit.autoplace" => Command::AutoplaceFields,
        "select.grab" => Command::GrabUnconnected,
        "tool.move_each" => Command::MoveEach,
        "tool.move_by_point" => Command::MoveByPoint,
        "edit.copy_by_point" => Command::CopyByPoint,
        "tool.find_to_move" => Command::FindToMove,
        "tool.pack_to_move" => Command::PackToMove,
        "layer.toggle" => Command::LayerToggle,
        "layer.pair" => return Some(Bulk(bulk::Kind::Pairs)),
        "layer.next_pair" => Command::NextLayerPair,
        "via.blind" => Command::BlindVia,
        "via.micro" => Command::MicroVia,
        "via.stack" => Command::StackPlace,
        "via.stack_here" => Command::StackHere,
        "via.stack_from" => Command::StackFrom,
        "stitch.area" => Command::StitchArea,
        "stitch.exclude" => Command::StitchExclude,
        "stitch.clear" => Command::StitchClear,
        "generators.rebuild_all" => Command::RebuildAll,
        "generators.rebuild_tuning" => Command::RebuildTuning,
        "net_chain.terminal_a" => Command::TerminalPad { second: false },
        "net_chain.terminal_b" => Command::TerminalPad { second: true },
        "generators.rebuild_selected" => Command::RebuildSelected,
        "generators.manager" => return Some(Bulk(bulk::Kind::Generators)),
        "via.to" => Command::ViaTo(routing::Sort::Through),
        "via.blind_to" => Command::ViaTo(routing::Sort::Blind),
        "via.micro_to" => Command::ViaTo(routing::Sort::Micro),
        "board.drill_origin" => return Some(Entry::Origin(origins::Origin::Drill, false)),
        "board.drill_origin_reset" => return Some(Entry::Origin(origins::Origin::Drill, true)),
        "board.grid_origin" => return Some(Entry::Origin(origins::Origin::Grid, false)),
        "board.grid_origin_reset" => return Some(Entry::Origin(origins::Origin::Grid, true)),
        "route.break" => return Some(Reshape(reshape::Act::Break)),
        "wire.slice" => return Some(Reshape(reshape::Act::Slice)),
        "shape.to_polygon" => return Some(Reshape(reshape::Act::Convert(reshape::To::Polygon))),
        "shape.to_outline" => return Some(Reshape(reshape::Act::Convert(reshape::To::Outline))),
        "shape.to_zone" => return Some(Reshape(reshape::Act::Convert(reshape::To::Zone))),
        "shape.to_rule_area" => return Some(Reshape(reshape::Act::Convert(reshape::To::RuleArea))),
        "shape.to_lines" => return Some(Reshape(reshape::Act::Convert(reshape::To::Lines))),
        "shape.to_tracks" => return Some(Reshape(reshape::Act::Convert(reshape::To::Tracks))),
        "shape.to_arc" => return Some(Reshape(reshape::Act::Convert(reshape::To::Arc))),
        "shape.simplify" => return Some(Reshape(reshape::Act::Mend(crate::editors::tools::Mend::Simplify { tolerance: 0.1 }))),
        "shape.heal" => return Some(Reshape(reshape::Act::Mend(crate::editors::tools::Mend::Heal { tolerance: 0.5 }))),
        "shape.create" => return Some(Bulk(bulk::Kind::Convert)),
        "shape.outset" => return Some(Bulk(bulk::Kind::Outset)),
        "shape.keep" => return Some(Reshape(reshape::Act::Keep)),
        "shape.fillet" => return Some(Reshape(reshape::Act::Corner(crate::editors::tools::Corner::Fillet { radius: 1. }))),
        "shape.chamfer" => return Some(Reshape(reshape::Act::Corner(crate::editors::tools::Corner::Chamfer { setback: 1. }))),
        "shape.dogbone" => return Some(Reshape(reshape::Act::Corner(crate::editors::tools::Corner::Dogbone { radius: 1. }))),
        "shape.trim" => return Some(Reshape(reshape::Act::Point(crate::editors::recut::Recut::Trim))),
        "shape.extend_to" => return Some(Reshape(reshape::Act::Point(crate::editors::recut::Recut::Extend))),
        "shape.extend" => return Some(Reshape(reshape::Act::Corner(crate::editors::tools::Corner::Extend))),
        "shape.merge" => return Some(Reshape(reshape::Act::Together(crate::editors::tools::Together::Merge))),
        "shape.subtract" => return Some(Reshape(reshape::Act::Together(crate::editors::tools::Together::Subtract))),
        "shape.intersect" => return Some(Reshape(reshape::Act::Together(crate::editors::tools::Together::Intersect))),
        "zone.raise" => return Some(Entry::Zone(zones::Order::Raise)),
        "zone.lower" => return Some(Entry::Zone(zones::Order::Lower)),
        "zone.top" => return Some(Entry::Zone(zones::Order::Top)),
        "zone.bottom" => return Some(Entry::Zone(zones::Order::Bottom)),
        "zone.fill" => return Some(Entry::FillSelectedZones),
        "zone.unfill" => return Some(Entry::Unfill),
        "zone.unfill_all" => Command::UnfillAll,
        "zone.merge" => Command::MergeZones,
        "zone.cutout" => Command::CutZone,
        "zone.similar" => Command::SimilarZone,
        "zone.duplicate" => Command::CopyZone,
        "edit.add_corner" => Command::AddCorner,
        "edit.remove_corner" => Command::RemoveCorner,
        "edit.move_exactly" => Command::MoveExactly,
        "edit.position_relative" => Command::PositionRelative,
        "edit.interactive_offset" => return Some(Entry::InteractiveOffset),
        "edit.array" => Command::CreateArray,
        "file.import_graphics" => Command::ImportGraphics,
        "edit.array_circle" => return Some(Bulk(bulk::Kind::Ring)),
        "edit.tracks_vias" => return Some(Bulk(bulk::Kind::Tracks)),
        "edit.text_graphics" => return Some(Bulk(bulk::Kind::Ink)),
        "edit.global_delete" => return Some(Bulk(bulk::Kind::Delete)),
        "tools.reannotate" => return Some(Bulk(bulk::Kind::Numbers)),
        "edit.cleanup_graphics" => return Some(Bulk(bulk::Kind::Neaten)),
        "edit.cleanup_tracks" => return Some(Bulk(bulk::Kind::CleanUp)),
        "edit.pad" => return Some(Bulk(bulk::Kind::Pad)),
        "edit.teardrops" => return Some(Bulk(bulk::Kind::Drops)),
        "edit.unused_pads" => return Some(Bulk(bulk::Kind::Unused)),
        "edit.swap_layers" => return Some(Bulk(bulk::Kind::Layers)),
        "edit.match_settings" => return Some(Bulk(bulk::Kind::Matching)),
        "file.editing_options" => return Some(Bulk(bulk::Kind::Options)),
        "view.edit_grids" => return Some(Bulk(bulk::Kind::Grids)),
        "file.board_setup" => return Some(Act(UiAction::OpenBoardSetup)),
        "file.schematic_setup" => return Some(SchematicSetup),
        "edit.find" => Command::Find,
        "edit.find_next" => Command::FindNext,
        "edit.find_prev" => Command::FindPrevious,
        "group.create" => Command::GroupItems,
        "group.ungroup" => Command::UngroupItems,
        "group.add" => Command::AddToGroup,
        "group.remove" => Command::RemoveFromGroup,
        "group.enter" => Command::EnterGroup,
        "group.leave" => Command::LeaveGroup,
        "group.properties" => return Some(Entry::Bulk(bulk::Kind::GroupProperties)),
        "group.pick_member" => return Some(Entry::PickGroupMember),
        "edit.create_bus_alias" => return Some(Entry::Bulk(bulk::Kind::BusAlias)),
        "tools.increment_annotations" => return Some(Entry::Bulk(bulk::Kind::IncrementAnnotations)),
        "tools.edit_symbol_library_links" => return Some(Entry::Bulk(bulk::Kind::EditLibLinks)),
        "sch.variant_add" => return Some(Entry::Bulk(bulk::Kind::VariantManage(bulk::VariantOp::Add))),
        "sch.variant_remove" => return Some(Entry::Bulk(bulk::Kind::VariantManage(bulk::VariantOp::Remove))),
        "sch.variant_description" => return Some(Entry::Bulk(bulk::Kind::VariantManage(bulk::VariantOp::EditDescription))),
        "sch.variant_rename" => return Some(Entry::Bulk(bulk::Kind::VariantManage(bulk::VariantOp::Rename))),
        "sch.variant_copy" => return Some(Entry::Bulk(bulk::Kind::VariantManage(bulk::VariantOp::Copy))),
        "table.add_row_above" => return Some(Entry::QuickEdit(QuickAction::Table(crate::engine::TableOp::AddRowAbove))),
        "table.add_row_below" => return Some(Entry::QuickEdit(QuickAction::Table(crate::engine::TableOp::AddRowBelow))),
        "table.add_col_before" => return Some(Entry::QuickEdit(QuickAction::Table(crate::engine::TableOp::AddColBefore))),
        "table.add_col_after" => return Some(Entry::QuickEdit(QuickAction::Table(crate::engine::TableOp::AddColAfter))),
        "table.delete_rows" => return Some(Entry::QuickEdit(QuickAction::Table(crate::engine::TableOp::DeleteRow))),
        "table.delete_columns" => return Some(Entry::QuickEdit(QuickAction::Table(crate::engine::TableOp::DeleteCol))),
        "table.merge_cells" => return Some(Entry::Bulk(bulk::Kind::MergeTableCells)),
        "table.unmerge_cell" => return Some(Entry::QuickEdit(QuickAction::Table(crate::engine::TableOp::UnmergeCell))),
        "table.edit_table" => return Some(Entry::Bulk(bulk::Kind::EditTable)),
        "table.export_csv" => return Some(Entry::QuickEdit(QuickAction::ExportTableCsv)),
        "view.toggle_net_highlight" => Command::ToggleNetHighlight,
        "view.toggle_last_net_highlight" => Command::ToggleLastNetHighlight,
        "edit.reference" => Command::EditReference,
        "edit.value" => Command::EditValue,
        "edit.footprint" => Command::EditFootprint,
        "edit.cycle_body_style" => return Some(Entry::QuickEdit(QuickAction::CycleBodyStyle)),
        "edit.clear_variant_symbol" => return Some(Entry::QuickEdit(QuickAction::ClearVariantSymbol)),
        "edit.set_variant_symbol" => return Some(Entry::Bulk(bulk::Kind::SetVariantSymbol)),
        "edit.remove_constraints" => return Some(Entry::QuickEdit(QuickAction::RemoveConstraints)),
        "edit.constraint_parallel" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::Parallel))),
        "edit.constraint_perpendicular" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::Perpendicular))),
        "edit.constraint_equal_length" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::EqualLength))),
        "edit.constraint_collinear" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::Collinear))),
        "edit.constraint_angular" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::Angular))),
        "edit.constraint_tangent" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::Tangent))),
        "edit.constraint_horizontal" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::Horizontal))),
        "edit.constraint_vertical" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::Vertical))),
        "edit.constraint_fixed_length" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::FixedLength))),
        "edit.constraint_concentric" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::Concentric))),
        "edit.constraint_equal_radius" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::EqualRadius))),
        "edit.constraint_fixed_radius" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::FixedRadius))),
        "edit.constraint_arc_angle" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::ArcAngle))),
        "edit.constraint_fixed_position" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::FixedPosition))),
        "edit.constraint_coincident" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::Coincident))),
        "edit.constraint_point_on_line" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::PointOnLine))),
        "edit.constraint_midpoint" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::Midpoint))),
        "edit.constraint_symmetric" => return Some(Entry::QuickEdit(QuickAction::AddConstraint(geometric_constraints::ConstraintKind::Symmetric))),
        "view.constraints_show" => return Some(Entry::QuickEdit(QuickAction::ShowConstraints(true))),
        "view.constraints_hide" => return Some(Entry::QuickEdit(QuickAction::ShowConstraints(false))),
        "edit.toggle_auto_constraints" => return Some(Entry::QuickEdit(QuickAction::ToggleAutoConstraints)),
        "tool.place_sub_grid" => return Some(Entry::QuickEdit(QuickAction::PlaceSubGrid)),
        "edit.toggle_exclude_bom" => {
            return Some(Entry::QuickEdit(QuickAction::ToggleFpAttr(
                crate::engine::FootprintAttr::ExcludeFromBom,
            )));
        }
        "edit.toggle_exclude_pos" => {
            return Some(Entry::QuickEdit(QuickAction::ToggleFpAttr(
                crate::engine::FootprintAttr::ExcludeFromPosFiles,
            )));
        }
        "edit.toggle_exclude_sim" => {
            return Some(Entry::QuickEdit(QuickAction::ToggleFpAttr(
                crate::engine::FootprintAttr::ExcludeFromSim,
            )));
        }
        "edit.copy_pad_settings" => return Some(Entry::QuickEdit(QuickAction::CopyPadSettings)),
        "edit.apply_pad_settings" => return Some(Entry::QuickEdit(QuickAction::ApplyPadSettings)),
        "edit.push_pad_settings" => return Some(Entry::QuickEdit(QuickAction::PushPadSettings)),
        "edit.swap_pad_nets" => return Some(Entry::QuickEdit(QuickAction::SwapPadNets)),
        "edit.swap_gate_nets" => return Some(Entry::Bulk(bulk::Kind::SwapGateNets)),
        "edit.chamfer_corner" => return Some(Entry::QuickEdit(QuickAction::ChamferCorner)),
        "edit.vertices" => return Some(Entry::Bulk(bulk::Kind::EditVertices)),
        "tools.zones_manager" => return Some(Entry::Bulk(bulk::Kind::ZonesManager)),
        "tool.drill_groups" => return Some(Entry::Bulk(bulk::Kind::DrillGroups)),
        "tools.footprint_fields" => return Some(Entry::FootprintFields { export_tab: false }),
        "tools.footprint_bom" => return Some(Entry::FootprintFields { export_tab: true }),
        "tools.manage_constraints" => return Some(Entry::Bulk(bulk::Kind::ManageConstraints)),
        "edit.find_by_properties" => return Some(Entry::Bulk(bulk::Kind::FindByProperties)),
        "edit.justify_left" => {
            return Some(Entry::QuickEdit(QuickAction::JustifyText(
                crate::engine::HorizJustify::Left,
            )));
        }
        "edit.justify_center" => {
            return Some(Entry::QuickEdit(QuickAction::JustifyText(
                crate::engine::HorizJustify::Center,
            )));
        }
        "edit.justify_right" => {
            return Some(Entry::QuickEdit(QuickAction::JustifyText(
                crate::engine::HorizJustify::Right,
            )));
        }
        "edit.sch_toggle_dnp" => {
            return Some(Entry::QuickEdit(QuickAction::ToggleSymAttr(
                crate::engine::SymbolAttr::Dnp,
            )));
        }
        "edit.sch_toggle_exclude_bom" => {
            return Some(Entry::QuickEdit(QuickAction::ToggleSymAttr(
                crate::engine::SymbolAttr::ExcludeFromBom,
            )));
        }
        "edit.sch_toggle_exclude_board" => {
            return Some(Entry::QuickEdit(QuickAction::ToggleSymAttr(
                crate::engine::SymbolAttr::ExcludeFromBoard,
            )));
        }
        "edit.sch_toggle_exclude_sim" => {
            return Some(Entry::QuickEdit(QuickAction::ToggleSymAttr(
                crate::engine::SymbolAttr::ExcludeFromSim,
            )));
        }
        "edit.sch_toggle_exclude_pos" => {
            return Some(Entry::QuickEdit(QuickAction::ToggleSymAttr(
                crate::engine::SymbolAttr::ExcludeFromPosFiles,
            )));
        }
        "edit.replace" => Command::Replace,
        "edit.change_symbol" => Command::ChangeSymbol,
        "tools.update_symbols" => Command::UpdateSymbols,
        "edit.change_footprint" => Command::ChangeFootprint,
        "tools.update_footprints" => Command::UpdateFootprints,
        "view.cross_probe" => return Some(Act(UiAction::CrossProbe)),
        "view.theme" => return Some(Act(UiAction::NextTheme)),
        "view.units" => Command::Units,
        "view.grid_style" => return Some(Act(UiAction::ToggleGridStyle)),
        "view.high_contrast" => Command::HighContrastMode,
        "view.high_contrast_cycle" => Command::HighContrastModeCycle,
        "view.flip_board" => Command::FlipBoard,
        "view.toggle_cursor" => Command::ToggleCursor,
        "view.cursor_small" => Command::CursorSmall,
        "view.cursor_full" => Command::CursorFull,
        "view.cursor_45" => Command::Cursor45,
        "view.imperial_units" => Command::ImperialUnits,
        "view.grid_fast_1" => Command::GridFast1,
        "view.grid_fast_2" => Command::GridFast2,
        "view.grid_fast_cycle" => Command::GridFastCycle,
        "view.grid_overrides" => Command::ToggleGridOverrides,
        "view.smart_guides" => Command::ToggleSmartGuides,
        "view.snap_active_layer" => Command::MagneticSnapActiveLayer,
        "view.snap_all_layers" => Command::MagneticSnapAllLayers,
        "view.snap_toggle" => Command::MagneticSnapToggle,
        "view.polar_coords" => Command::TogglePolarCoords,
        "view.zoom_center" => Command::ZoomCenter,
        "view.zoom_area" => Command::ZoomTool,
        "view.undo_zoom" => Command::UndoZoom,
        "view.redo_zoom" => Command::RedoZoom,
        "view.sketch_tracks" => Command::TrackDisplayMode,
        "view.sketch_vias" => Command::ViaDisplayMode,
        "view.sketch_pads" => Command::PadDisplayMode,
        "view.sketch_graphics" => Command::GraphicOutlines,
        "view.sketch_text" => Command::TextOutlines,
        "view.layer_alpha_inc" => Command::LayerAlphaInc,
        "view.layer_alpha_dec" => Command::LayerAlphaDec,
        "view.pin_icons" => return Some(Act(UiAction::ToggleObjectVisibility("Alternate pin icons".into()))),
        "view.hidden_pins" => return Some(Act(UiAction::ToggleObjectVisibility("Hidden pins".into()))),
        "view.hidden_fields" => return Some(Act(UiAction::ToggleObjectVisibility("Hidden fields".into()))),
        "view.directive_labels" => return Some(Act(UiAction::ToggleObjectVisibility("Directive labels".into()))),
        "view.ratsnest_curved" => Command::RatsnestLineMode,
        "view.ratsnest_mode_cycle" => Command::RatsnestModeCycle,
        "view.local_ratsnest" => Command::LocalRatsnestTool,
        "view.net_color_mode" => Command::NetColorModeCycle,
        "view.hide_net" => Command::NetLines(hidden_nets::Lines::Hide),
        "view.show_net" => Command::NetLines(hidden_nets::Lines::Show),
        "view.show_all_nets" => Command::NetLines(hidden_nets::Lines::ShowAll),
        "view.hide_other_nets" => Command::NetLines(hidden_nets::Lines::HideOthers),
        "view.zone_filled" => Command::ZoneDisplayFilled,
        "view.zone_outlines" => Command::ZoneDisplayOutlines,
        "view.zone_fractured" => Command::ZoneDisplayFractured,
        "view.zone_triangulated" => Command::ZoneDisplayTriangulated,
        "view.zone_toggle" => Command::ZoneDisplayToggle,
        "view.toggle_bounding_boxes" => Command::ToggleBoundingBoxes,
        "view.show_erc_errors" => Command::ShowErcErrors,
        "view.show_erc_warnings" => Command::ShowErcWarnings,
        "view.show_erc_exclusions" => Command::ShowErcExclusions,
        "edit.annotate_automatically" => Command::AnnotateAuto,
        "view.cursor_click" => Command::CursorClick,
        "view.cursor_dbl_click" => Command::CursorDblClick,
        "view.show_datasheet" => Command::ShowDatasheet,
        "view.clear_local_ratsnest" => Command::ClearLocalRatsnest,
        "edit.symbol_in_editor" => Command::EditInEditor,
        "edit.footprint_in_editor" => Command::EditInEditor,
        "edit.lib_symbol" => Command::EditInLibrary,
        "edit.lib_footprint" => Command::EditInLibrary,
        "mode.project" => return mode(EditorMode::Project),
        "mode.schematic" => return mode(EditorMode::Schematic),
        "mode.pcb" => return mode(EditorMode::Pcb),
        "mode.symbol" => return mode(EditorMode::Symbol),
        "mode.footprint" => return mode(EditorMode::Footprint),
        "edit.increment" => Command::Increment { by: 1, place: 0 },
        "edit.decrement" => Command::Increment { by: -1, place: 0 },
        "edit.increment_secondary" => Command::Increment { by: 1, place: 1 },
        "edit.decrement_secondary" => Command::Increment { by: -1, place: 1 },
        "tool.select" => Command::Cancel,
        "tool.move" => Command::Move,
        "tool.drag" => Command::Drag,
        "tool.drag_free" => Command::DragFree,
        "tool.rotate" => Command::Rotate,
        "tool.rotate_freely" => Command::RotateFreely,
        "tool.flip" => Command::Flip,
        "tool.delete" => Command::Delete,
        "tool.place" => Command::Place,
        "tool.wire" => Command::Wire,
        "tool.label" => Command::Label,
        "tool.global_label" => Command::GlobalLabel,
        "tool.hier_label" => Command::HierLabel,
        "tool.class_flag" => Command::ClassFlag,
        "tool.sheet" => Command::Sheet,
        "tool.sheet_pin" => Command::SheetPin,
        "tool.sheet_pins" => Command::AllSheetPins,
        "edit.clean_sheet_pins" => Command::CleanSheetPins,
        "edit.sync_sheet_pins" => Command::SyncSheetPins,
        "edit.net_class" => Command::NetClass,
        "tool.next_unit" => Command::NextUnit,
        "tool.bus_entry" => Command::BusEntry,
        "tool.unfold_bus" => Command::Unfold,
        "edit.swap" => Command::SwapPlaces,
        "edit.swap_pins" => Command::SwapPins,
        "edit.swap_pin_labels" => Command::SwapPinLabels,
        "edit.swap_unit_labels" => Command::SwapUnitLabels,
        "pins.wire" => Command::OnPins(Helper::Wires),
        "pins.no_connect" => Command::OnPins(Helper::NoConnects),
        "pins.label" => Command::OnPins(Helper::Labels(LabelKind::Local)),
        "pins.hier_label" => Command::OnPins(Helper::Labels(LabelKind::Hier)),
        "pins.global_label" => Command::OnPins(Helper::Labels(LabelKind::Global)),
        "edit.to_label" => Command::ChangeText(Becomes::Label(LabelKind::Local)),
        "edit.to_global_label" => Command::ChangeText(Becomes::Label(LabelKind::Global)),
        "edit.to_hier_label" => Command::ChangeText(Becomes::Label(LabelKind::Hier)),
        "edit.to_class_flag" => Command::ChangeText(Becomes::Label(LabelKind::Flag)),
        "edit.to_text" => Command::ChangeText(Becomes::Text),
        "edit.to_text_box" => Command::ChangeText(Becomes::TextBox),
        "tool.bus" => Command::Bus,
        "tool.route" => Command::Route,
        "tool.route_pair" => Command::RoutePair,
        "tool.tune_length" => Command::TuneLength,
        "tool.tune_pair" => Command::TunePair,
        "tool.tune_skew" => Command::TuneSkew,
        "tool.via" => Command::Via,
        "tool.zone" => Command::Zone,
        "tool.rule_area" => Command::RuleArea,
        "tool.fill_zones" => Command::FillZones,
        "tool.graphic" => Command::Line,
        "tool.text" => Command::Text,
        "tool.text_box" => Command::TextBox,
        "tool.table" => Command::Table,
        "tool.barcode" => Command::Barcode,
        "tool.point" => Command::Point,
        "tool.drill_map" => Command::DrillMap,
        "tool.drill_chart" => Command::DrillChart,
        "tool.stackup_table" => Command::StackupTable,
        "tool.picture" => Command::Picture,
        "tool.duplicate" => Command::Duplicate,
        "edit.cut" => Command::Cut,
        "edit.copy" => Command::Copy,
        "edit.copy_text" => Command::CopyText,
        "edit.paste" => Command::Paste,
        "edit.paste_special" => Command::PasteSpecial,
        "view.net_navigator" => Command::NetNavigator,
        "view.find_net" => Command::FindNet,
        "view.next_net_item" => Command::NetItem(true),
        "view.previous_net_item" => Command::NetItem(false),
        "select.group" => Command::SelectGroup,
        "select.connection" => Command::SelectConnection,
        "select.net" => Command::SelectNet,
        "select.not_net" => Command::DeselectNet,
        "select.same_sheet" => return Some(Entry::Select(SelectAction::SameSheet)),
        "select.on_sheet" => return Some(Entry::Select(SelectAction::OnSheet)),
        "select.net_chain" => return Some(Entry::Select(SelectAction::NetChain)),
        "select.filter" => return Some(Entry::Select(SelectAction::Filter)),
        "select.rect" => return Some(Entry::Select(SelectAction::Rect)),
        "select.lasso" => return Some(Entry::Select(SelectAction::Lasso)),
        "tool.delete_tool" => return Some(Entry::Select(SelectAction::DeleteTool)),
        "route.unroute" => Command::Unroute,
        "route.optimize" => Command::OptimizeTracks,
        "edit.match_properties" => Command::MatchProperties,
        "route.delete_full" => Command::DeleteFull,
        "edit.toggle_lock" => Command::ToggleLock,
        "edit.lock" => Command::Lock,
        "edit.unlock" => Command::Unlock,
        "route.width_next" => Command::WidthNext,
        "route.width_previous" => Command::WidthPrevious,
        "route.via_next" => Command::ViaNext,
        "route.via_previous" => Command::ViaPrevious,
        "view.layer_next" => Command::LayerNext,
        "route.to_next_layer" => Command::TracksToNext,
        "route.to_previous_layer" => Command::TracksToPrevious,
        "route.apply_size" => Command::TracksSized,
        "view.layer_previous" => Command::LayerPrevious,
        "view.layer_top" => Command::FrontLayer,
        "view.layer_bottom" => Command::BackLayer,
        id if id.starts_with("view.layer_inner_") => {
            let n = id.strip_prefix("view.layer_inner_")?;
            let idx = n.parse::<u8>().ok().filter(|i| (1..=30).contains(i) && i.to_string() == n)?;
            Command::InnerLayer(idx)
        }
        "tool.measure" => Command::Measure,
        "tool.dimension" => Command::Dimension,
        "tool.mirror_vertical" => Command::FlipVertical,
        "edit.mirror_across" => Command::MirrorAcross,
        "edit.mirror_down" => Command::MirrorDown,
        "edit.mirror_about" => Command::MirrorAbout,
        "route.starting_width" => Command::StartingWidth,
        "edit.first_key" => Command::FirstKey,
        "route.square_pads" => Command::SquarePads,
        "route.via_span_next" => Command::ViaSpan(None),
        "route.via_span_through" => Command::ViaSpan(Some(ViaSpans::Through)),
        "route.via_span_board" => Command::ViaSpan(Some(ViaSpans::Board)),
        "route.via_span_smallest" => Command::ViaSpan(Some(ViaSpans::Smallest)),
        "route.spread" => Command::SpreadTracks,
        "route.spread_distance" => Command::SpreadDistance(None),
        "route.spread_further" => Command::SpreadDistance(Some(true)),
        "route.spread_closer" => Command::SpreadDistance(Some(false)),
        "route.custom_sizes" => Command::CustomSizes,
        "route.corners_next" => Command::TrackCorners(None),
        "route.corners_45" => Command::TrackCorners(Some(Corners::Sharp45)),
        "route.corners_round_45" => Command::TrackCorners(Some(Corners::Round45)),
        "route.corners_90" => Command::TrackCorners(Some(Corners::Sharp90)),
        "route.corners_round_90" => Command::TrackCorners(Some(Corners::Round90)),
        "draw.thicker" => Command::LineWidth { up: true },
        "draw.thinner" => Command::LineWidth { up: false },
        "tune.wider" => Command::BumpStep { spacing: true, up: true },
        "tune.narrower" => Command::BumpStep { spacing: true, up: false },
        "tune.higher" => Command::BumpStep { spacing: false, up: true },
        "tune.lower" => Command::BumpStep { spacing: false, up: false },
        "route.attempt_finish" => Command::AttemptFinish,
        "route.from_end" => Command::RouteFromEnd,
        "route.selected" => Command::RouteSelected(finish_route::Taking::Near),
        "route.selected_from_end" => Command::RouteSelected(finish_route::Taking::Far),
        "route.selected_alone" => Command::RouteSelected(finish_route::Taking::Alone),
        "route.sketch" => Command::SketchRoute,
        "route.sketch_selected" => Command::SketchSelected,
        "tool.posture" => Command::Posture,
        "tool.lines_next" => Command::LineMode(None),
        "tool.lines_free" => Command::LineMode(Some(Lines::Free)),
        "tool.lines_right" => Command::LineMode(Some(Lines::Right)),
        "tool.lines_eighth" => Command::LineMode(Some(Lines::Eighth)),
        "tool.arc_next" => Command::DrawArcs(None),
        "tool.arc_center" => Command::DrawArcs(Some(ArcDraw::Center)),
        "tool.arc_ends_middle" => Command::DrawArcs(Some(ArcDraw::EndsMiddle)),
        "tool.arc_ends_center" => Command::DrawArcs(Some(ArcDraw::EndsCenter)),
        "tool.arc_tangent" => Command::DrawArcs(Some(ArcDraw::Tangent)),
        "tool.arc_direction" => Command::DrawArcs(Some(ArcDraw::Direction)),
        "tool.arc_turn" => Command::TurnArc,
        "tool.arcs_next" => Command::ArcMode(None),
        "tool.arcs_center" => Command::ArcMode(Some(ArcEdit::Center)),
        "tool.arcs_radius" => Command::ArcMode(Some(ArcEdit::Radius)),
        "tool.arcs_ends" => Command::ArcMode(Some(ArcEdit::Ends)),
        "tool.dimension_arrows" => Command::SwitchArrows,
        "edit.move_point" => return Some(Entry::Bulk(bulk::Kind::Point)),
        "tool.properties" => Command::Properties,
        "tools.annotate" => return Some(Act(UiAction::Annotate)),
        "tools.update_pcb" => Command::UpdatePcb,
        "tools.update_schematic" => Command::UpdateSchematic,
        "inspect.erc" => return Some(Act(UiAction::RunErc)),
        "inspect.clearance" => return Some(Resolution { pair: true }),
        "inspect.constraints" => return Some(Resolution { pair: false }),
        "inspect.drc" => return Some(Act(UiAction::RunDrc)),
        "review.clear_focus" => return Some(Act(UiAction::ClearReviewFocus)),
        "review.zoom_focus" => return Some(Act(UiAction::ZoomToReviewFocus)),
        "review.cycle_dim" => return Some(Act(UiAction::CycleReviewDim)),
        "review.toggle_callouts" => return Some(Act(UiAction::ToggleReviewCallouts)),
        _ => return None,
    }))
}

/// Every layer a fab needs: all copper, and both sides' mask, paste and silkscreen.
fn fabrication_layers<'a>(layers: impl Iterator<Item = (&'a str, bool)>) -> String {
    let made = |name: &str| name == "Edge.Cuts" || [".Mask", ".Paste", ".SilkS"].iter().any(|e| name.ends_with(e));
    layers.filter(|(name, copper)| *copper || made(name)).map(|l| l.0).collect::<Vec<_>>().join(",")
}

fn export_output_target(
    format: ui::ExportFormat,
    domain: &str,
    stem: &str,
    dir: &Path,
) -> (&'static str, PathBuf, bool) {
    use ui::ExportFormat::*;
    match format {
        Gerbers => ("gerbers", dir.to_path_buf(), true),
        ExcellonDrill => ("drill", dir.to_path_buf(), true),
        BomCsv => ("bom", dir.join(format!("{stem}.csv")), false),
        PositionCpl => ("pos", dir.join(format!("{stem}.pos")), false),
        Ipc2581 => ("ipc2581", dir.join(format!("{stem}.xml")), false),
        IpcD356 => ("ipcd356", dir.join(format!("{stem}.d356")), false),
        GenCad => ("gencad", dir.join(format!("{stem}.cad")), false),
        Odb => ("odb", dir.join(format!("{stem}-odb.zip")), false),
        Hyperlynx => ("hyperlynx", dir.join(format!("{stem}.hyp")), false),
        SpecctraDsn => ("specctra", dir.join(format!("{stem}.dsn")), false),
        Pdf => (
            "pdf",
            if domain == "pcb" {
                dir.join(format!("{stem}.pcb.pdf"))
            } else {
                dir.join(format!("{stem}.pdf"))
            },
            false,
        ),
        Svg => {
            if domain == "pcb" {
                ("svg", dir.join(format!("{stem}.pcb.svg")), false)
            } else {
                ("svg", dir.to_path_buf(), true)
            }
        }
        Dxf => {
            if domain == "pcb" {
                ("dxf", dir.join(format!("{stem}.pcb.dxf")), false)
            } else {
                ("dxf", dir.to_path_buf(), true)
            }
        }
        Stats => ("stats", dir.join(format!("{stem}.stats.json")), false),
        Stackup => ("stackup", dir.join(format!("{stem}.stackup.csv")), false),
        SchNetlist => ("netlist", dir.join(format!("{stem}.net")), false),
        Step3d => ("step", dir.join(format!("{stem}.step")), false),
        Vrml => ("vrml", dir.join(format!("{stem}.wrl")), false),
        Glb => ("glb", dir.join(format!("{stem}.glb")), false),
        Brep => ("brep", dir.join(format!("{stem}.brep")), false),
        Stl => ("stl", dir.join(format!("{stem}.stl")), false),
        Ply => ("ply", dir.join(format!("{stem}.ply")), false),
        Xao => ("xao", dir.join(format!("{stem}.xao")), false),
        Idf => ("idf", dir.join(format!("{stem}.emn")), false),
        Render3dPng => ("render", dir.join(format!("{stem}.png")), false),
    }
}

/// The files of the project as they are now: on disk, but for the sheet `own` with its live text. The `remembered`
/// ones count only when a sheet cannot be read, as the tree on screen can be older than the files. And whether there
/// is more than one sheet, also when the files of the others are not there.
fn sheets_now_in(root: &Path, own: Option<(&Path, &str)>, remembered: &[PathBuf]) -> (std::collections::HashSet<PathBuf>, bool) {
    let mut unread = false;
    let tree = schematic_hierarchy::HierarchyTree::read(root, &mut |file| {
        let text = match own {
            Some((path, text)) if is_file(file, path) => text.to_owned(),
            _ => std::fs::read_to_string(file).unwrap_or_default(),
        };
        parse_schematic(&text).inspect_err(|_| unread = true)
    });
    let whole = !unread && tree.as_ref().is_ok_and(|t| t.nodes.iter().all(|n| !n.missing));
    let several = tree.as_ref().is_ok_and(|t| t.nodes.len() > 1);
    let files = tree.map_or_else(|_| vec![root.to_owned()], |t| t.unique_files());
    let more = if whole { &[] } else { remembered };
    (files.into_iter().chain(more.iter().cloned()).map(|p| std::fs::canonicalize(&p).unwrap_or(p)).collect(), several)
}

fn parse_schematic(text: &str) -> Result<super::sexpr::Sexpr, String> {
    let tree = super::sexpr::parse(text).map_err(|e| e.to_string())?;
    if tree.key() == "kicad_sch" { Ok(tree) } else { Err("it is not a schematic".into()) }
}
/// The text of a schematic, or why it cannot be read.
fn schematic_text(root: &Path) -> Result<String, String> {
    let read = std::fs::read_to_string(root).map_err(|e| e.to_string()).and_then(|t| parse_schematic(&t).map(|_| t));
    read.map_err(|e| format!("Cannot read {}: {e}", root.display()))
}

fn those_in(target_set: &std::collections::HashSet<PathBuf>, unsaved: Vec<PathBuf>) -> Vec<PathBuf> {
    unsaved.into_iter().filter(|p| target_set.contains(&std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()))).collect()
}
/// The names of those of these sheets that are unsaved, in any pane or by an agent in a sheet nobody has open,
/// for the person to save first. An error when the engine cannot tell.
fn unsaved_names(target_set: &std::collections::HashSet<PathBuf>) -> Result<Option<String>, String> {
    let open = those_in(target_set, crate::engine::unsaved_files()).into_iter().filter(|p| Document::still_unsaved(p));
    let apart = crate::engine::unsaved_apart().map_err(|e| format!("Cannot tell whether an agent has changed a sheet: {e}. Try again"))?;
    let mut names: Vec<_> = open
        .chain(those_in(target_set, apart))
        .map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names.dedup();
    Ok((!names.is_empty()).then(|| names.join(", ")))
}

/// Normalize a filesystem path matching `pkg/kicad_cli/src/paths.blood:7-21`:
/// convert `\` to `/` and strip Windows verbatim `\\?\` / `\\?\UNC\` prefixes.
fn portable_dsn_path(path: &Path) -> String {
    let p = path.to_string_lossy().replace('\\', "/");
    if let Some(rest) = p.strip_prefix("//?/") {
        if rest.len() >= 4
            && rest.as_bytes()[..3].eq_ignore_ascii_case(b"UNC")
            && rest.as_bytes()[3] == b'/'
        {
            return format!("//{}", &rest[4..]);
        }
        let b = rest.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return rest.to_owned();
        }
    }
    p
}

/// Quote a Specctra DSN token matching `pkg/kicad_cli/src/specctra.blood:166-179,1448`.
fn quote_specctra_dsn_path(path: &Path) -> String {
    let clean = portable_dsn_path(path)
        .replace('"', "''")
        .replace(['\n', '\r'], " ");
    let needs_quote = clean.is_empty()
        || clean.starts_with('#')
        || clean.bytes().enumerate().any(|(i, c)| {
            matches!(c, b' ' | b'\t' | b'(' | b')' | b'%' | b'{' | b'}') || (i > 0 && c == b'-')
        });
    if needs_quote {
        format!("\"{clean}\"")
    } else {
        clean
    }
}

/// The file to export, as the command's last argument. HyperLynx and GenCAD files name their board as the command was given it, and
/// go to others: they get the file's name alone, so the person's folders stay out of it.
fn name_board(cmd: &mut std::process::Command, format: ui::ExportFormat, path: &Path) {
    match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) if matches!(format, ui::ExportFormat::Hyperlynx | ui::ExportFormat::GenCad) && path.is_absolute() => cmd.current_dir(folder).arg(name),
        _ => cmd.arg(path),
    };
}

/// Replace the staged temp path on line 1 `(pcb ...)` of a Specctra `.dsn` with `final_path`.
fn rewrite_specctra_dsn_header(text: &str, final_path: &Path) -> String {
    if !text.starts_with("(pcb ") {
        return text.to_owned();
    }
    let header = format!("(pcb {}", quote_specctra_dsn_path(final_path));
    match text.find('\n') {
        Some(nl) => {
            let cr = nl > 0 && text.as_bytes()[nl - 1] == b'\r';
            if cr {
                format!("{header}\r{}", &text[nl..])
            } else {
                format!("{header}{}", &text[nl..])
            }
        }
        None => header,
    }
}

/// Extract warning lines printed on stdout by `pcb export specctra` (excluding the success line).
fn specctra_stdout_warnings(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && *line != "Successfully created Specctra DSN file")
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
#[core::prelude::v1::test]
fn specctra_dsn_header_rewrite_and_stdout_warnings() {
    let staged = "(pcb \"/tmp/out/.kb-export-123/board.dsn\"\n  (parser\n  )\n)\n";
    let final_path = Path::new("/work/my dir/board.dsn");
    let rewritten = rewrite_specctra_dsn_header(staged, final_path);
    assert_eq!(
        rewritten,
        "(pcb \"/work/my dir/board.dsn\"\n  (parser\n  )\n)\n"
    );
    let simple_path = Path::new("/work/board.dsn");
    assert_eq!(
        rewrite_specctra_dsn_header(staged, simple_path).lines().next(),
        Some("(pcb /work/board.dsn")
    );
    assert_eq!(
        quote_specctra_dsn_path(Path::new(r"foo\carrier.dsn")),
        "foo/carrier.dsn"
    );
    assert_eq!(
        quote_specctra_dsn_path(Path::new(r"\\?\C:\my dir\board.dsn")),
        "\"C:/my dir/board.dsn\""
    );
    assert_eq!(
        quote_specctra_dsn_path(Path::new(r"\\?\UNC\srv\share\board.dsn")),
        "//srv/share/board.dsn"
    );
    let warns = specctra_stdout_warnings(
        "Board outline is malformed. Run DRC for a full analysis.\nSuccessfully created Specctra DSN file\n",
    );
    assert_eq!(
        warns,
        vec!["Board outline is malformed. Run DRC for a full analysis."]
    );
}

fn export_cli_extra_args<'a>(domain: &str, verb: &str, layers: &'a str) -> Vec<&'a str> {
    match (domain, verb) {
        // Left to itself gerbers writes outer copper only.
        ("pcb", "gerbers") => vec!["--layers", layers],
        // PCB PDF writes one inspectable layer per page into a single .pcb.pdf.
        ("pcb", "pdf") => vec!["--mode-multipage", "--layers", layers],
        // Explicit --mode-single keeps .pcb.svg / .pcb.dxf as single files rather than directories.
        ("pcb", "svg" | "dxf") => vec!["--mode-single", "--layers", layers],
        // Boards whose footprints reference .wrl models fail non-mesh/solid 3D export without --subst-models.
        ("pcb", "step" | "brep" | "stl" | "ply" | "xao") => vec!["--subst-models"],
        ("pcb", "stats") => vec!["--format", "json"],
        ("pcb", "stackup") => vec!["--format", "csv"],
        ("pcb", "odb") => vec!["--compression", "zip"],
        ("sch", "netlist") => vec!["--format", "kicadsexpr"],
        _ => vec![],
    }
}

fn export_matches_ext(format: ui::ExportFormat, path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match format {
        ui::ExportFormat::Gerbers => {
            matches!(
                ext.as_str(),
                "gbr" | "gbrjob" | "gtl" | "gbl" | "gts" | "gbs" | "gto" | "gbo" | "gtp" | "gbp"
            ) || ext
                .strip_prefix("gm")
                .or_else(|| ext.strip_prefix('g'))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        }
        ui::ExportFormat::ExcellonDrill => matches!(ext.as_str(), "drl" | "xln" | "txt"),
        ui::ExportFormat::Svg => ext == "svg",
        ui::ExportFormat::Dxf => ext == "dxf",
        _ => true,
    }
}

/// Whether an export wrote a file of its kind. `out` was not there before it ran, or was empty.
fn export_written(out: &Path, is_dir: bool, format: ui::ExportFormat) -> bool {
    if !is_dir {
        return out.is_file();
    }
    let files = std::fs::read_dir(out).into_iter().flatten().flatten().map(|e| e.path());
    files.into_iter().any(|p| p.is_file() && export_matches_ext(format, &p))
}

fn export_stderr_warnings(stderr: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in stderr.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let msg = trimmed
            .strip_prefix("warning:")
            .or_else(|| trimmed.strip_prefix("Warning:"))
            .or_else(|| trimmed.strip_prefix("WARNING:"))
            .unwrap_or(trimmed)
            .trim();
        if !msg.is_empty() && !out.iter().any(|prev| prev == msg) {
            out.push(msg.to_owned());
        }
    }
    out
}

fn format_export_status(made: &Path, warnings: &[String]) -> String {
    if warnings.is_empty() {
        format!("Wrote {}", made.display())
    } else {
        format!("Wrote {} (warning: {})", made.display(), warnings.join("; "))
    }
}

/// Runs the exporter until it ends or its job is cancelled.
fn run_until(cmd: &mut std::process::Command, cli: &Path, stop: &progress::Stop) -> Result<std::process::Output, String> {
    progress::output(cmd, stop).map_err(|e| if stop.asked() { e } else { format!("{}: {e}", cli.display()) })
}

fn validate_and_persist_png(
    png: &Path,
    out: &Path,
    width: u32,
    height: u32,
    job: &Job,
) -> Result<(), String> {
    let bytes = std::fs::read(png)
        .map_err(|_| "render failed: no output PNG was written".to_string())?;
    let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .map_err(|e| format!("render produced invalid PNG: {e}"))?;
    if img.width() != width || img.height() != height {
        return Err(format!(
            "render produced {}x{} PNG, expected {}x{}",
            img.width(),
            img.height(),
            width,
            height
        ));
    }
    if !job.keep() {
        return Err(progress::STOPPED.into());
    }
    staged::real(out)
        .and_then(|to| staged::put(png, &to))
        .map_err(|e| format!("Cannot move rendered PNG to {}: {e}", out.display()))
}

fn run_blood_pcb_render(
    cli: &Path,
    board: &Path,
    out: &Path,
    width: u32,
    height: u32,
    job: &Job,
) -> Result<Vec<String>, String> {
    let mut cmd = std::process::Command::new(cli);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    run_blood_pcb_render_cmd(&mut cmd, cli, board, out, width, height, job)
}

fn run_blood_pcb_render_cmd(
    cmd: &mut std::process::Command,
    cli_label: &Path,
    board: &Path,
    out: &Path,
    width: u32,
    height: u32,
    job: &Job,
) -> Result<Vec<String>, String> {
    let parent = out.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let staging = tempfile::Builder::new()
        .prefix(".kb-render-")
        .tempdir_in(parent)
        .map_err(|e| format!("Cannot create render staging dir: {e}"))?;
    let staged = staging.path().join("render.png");

    let w = width.to_string();
    let h = height.to_string();
    cmd.args(["pcb", "render", "-o"])
        .arg(&staged)
        .args(["--width", &w, "--height", &h])
        .arg(board)
        .env("BLOOD_KICAD_NO_BRIDGE", "1");
    let run = run_until(cmd, cli_label, &job.stop())?;
    let said = String::from_utf8_lossy(&run.stderr);
    if !run.status.success() || said.contains("exited with status") {
        return Err(format!(
            "pcb render failed: {}",
            said.lines().next().unwrap_or("non-zero exit")
        ));
    }
    validate_and_persist_png(&staged, out, width, height, job)?;
    Ok(export_stderr_warnings(&said))
}

fn export_format(name: &str) -> Option<ui::ExportFormat> {
    use ui::ExportFormat::*;
    Some(match name {
        "gerbers" | "gerber" => Gerbers,
        "drill" | "excellon" => ExcellonDrill,
        "bom" => BomCsv,
        "pos" => PositionCpl,
        "ipc2581" | "ipc-2581" => Ipc2581,
        "ipcd356" | "ipc-d-356" | "d356" => IpcD356,
        "gencad" | "cad" => GenCad,
        "odb" | "odb++" | "odbpp" => Odb,
        "hyperlynx" | "hyp" => Hyperlynx,
        "specctra" | "dsn" => SpecctraDsn,
        "pdf" => Pdf,
        "svg" => Svg,
        "dxf" => Dxf,
        "stats" => Stats,
        "stackup" => Stackup,
        "netlist" | "net" => SchNetlist,
        "step" => Step3d,
        "vrml" | "wrl" => Vrml,
        "glb" | "gltf" => Glb,
        "brep" => Brep,
        "stl" => Stl,
        "ply" => Ply,
        "xao" => Xao,
        "idf" | "emn" => Idf,
        "render" | "png" => Render3dPng,
        _ => return None,
    })
}

impl EntityInputHandler for KicadBloodPane {
    fn text_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        _: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        self.accepts_text_input()
            .then_some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        self.ime_marked_range()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.ime_marked_utf16 > 0 {
            self.clear_ime_marked();
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_ime_marked();
        self.insert_text(text, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        new_text: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_ime_marked(new_text);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(crate::ui::caret::within(window, element_bounds))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

fn filter_ime_text(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

impl Render for KicadBloodPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.draw_group(window, cx)
    }
}
impl KicadBloodPane {
    /// This pane without those beside it.
    pub(super) fn alone(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let _span = crate::profiler::scope("render", "pane_render");
        self.keep_up(cx);
        let shown = cx.weak_entity();
        window.after_present(move |window, cx| _ = shown.update(cx, |this, cx| this.tell_host(window, cx)));
        self.tend_sketch(cx);
        self.fill_net_row(cx);
        if let Some(entry) = self.design_blocks.rearm_repeat.take() {
            let allow_partial = self.design_blocks.repeat_allow_partial;
            let res = self.place_design_block_with_partial(entry, allow_partial, cx);
            self.say(res);
        } else if self.design_blocks.placing_block.is_some()
            && (!matches!(self.mode(), EditorMode::Schematic | EditorMode::Pcb)
                || !self.sheet().is_ok_and(|s| s.tools.holding()))
        {
            self.design_blocks.placing_block = None;
        }
        self.refresh_erc_canvas_markers(cx);
        if !self.painted {
            self.painted = true;
            self.tell_graphics(window, cx);
            let weak = cx.weak_entity();
            window.after_present(move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    let ms = this.elapsed();
                    this.ui.status_bar.timings.t_first_frame_ms = Some(ms);
                    this.report("first_frame", ms);
                    cx.notify();
                });
            });
        }
        self.time_document(window, cx);
        self.follow_later(cx);
        self.keep_router();
        if let Some(sheet) = self.sheets.get(&self.mode()) {
            // A document just opened has not been on the canvas, so it does not know the size yet.
            if let Some(frame) = self.canvas_frame.get() {
                sheet.view.measure(frame);
            }
            self.ui.status_bar.zoom_pct = sheet.view.px_per_mm() / 4. * 100.;
        }
        self.show_review();
        let overlay = self.overlaid();
        if let Some(older) = self.older.as_ref().map(|o| o.focus_handle(cx)).filter(|o| !o.contains_focused(window, cx)) {
            older.focus(window);
        }
        if let Some(form) = self.importing.as_ref().map(|f| f.focus_handle(cx)).filter(|f| !f.contains_focused(window, cx)) {
            form.focus(window);
        }
        // In a host's window a pane beside this one may have the keyboard by the time that a file is open here.
        let taken = self.refocus && self.chrome_mode == ChromeMode::Host && self.group.active.get() != self.id()
            && self.other_panes().iter().any(|p| p.read(cx).focus.contains_focused(window, cx));
        if !overlay && std::mem::take(&mut self.refocus) && !self.keep_focus && !taken {
            match (self.mode(), self.libraries.get(&self.mode())) {
                (EditorMode::Project, _) => self.project.focus_handle(cx).focus(window),
                (EditorMode::Viewer3D, _) => {
                    if let Some(handle) = self.viewer.as_ref().and_then(|v| v.read(cx).focus_handle()) {
                        handle.focus(window);
                    } else {
                        self.focus.focus(window);
                    }
                }
                (_, Some(library)) => library.focus_handle(cx).focus(window),
                _ => self.focus.focus(window),
            }
        }
        self.ui.status_bar.drawing = matches!(self.mode(), EditorMode::Schematic | EditorMode::Pcb);
        // The main pane answers for all.
        let answers = if self.group.main.entity_id() == self.id() { None } else { self.group.main.upgrade() };
        if answers.is_none() {
            self.prune_closed_host_markers(cx);
        }
        let has_any_host = answers
            .as_ref()
            .map_or(!self.host_markers.is_empty(), |m| !m.read(cx).host_markers.is_empty());
        if has_any_host || self.sheets.values().any(|s| !s.scene.host_markers.is_empty()) {
            let map = answers
                .as_ref()
                .map_or_else(|| self.host_markers.clone(), |m| m.read(cx).host_markers.clone());
            self.sync_host_markers_overlay(&map);
        }
        self.ui.status_bar.ipc = match answers.as_ref().map_or(&self.ipc, |p| &p.read(cx).ipc).socket_path() {
            Some(p) => ui::status_bar::IpcStatus::Listening {
                socket: p.display().to_string(),
                tx_count: self.ipc.tx_count(),
            },
            None => ui::status_bar::IpcStatus::Disconnected,
        };
        let weak = cx.weak_entity();
        let cb: UiCallback = Rc::new(move |action, window, cx| {
            let _ = weak.update(cx, |this, cx| this.act(action, window, cx));
        });
        let bars = Bars::of(self.chrome_mode, self.group.is_apart(self.id()), self.chrome);
        let tab_row = (bars.tabs && (self.tab_count() > 0 || self.in_split())).then(|| self.tab_row(cx));
        let net_tree = (self.navigator.open && self.mode() == EditorMode::Schematic).then(|| self.net_tree_panel(cx));
        let op_badges = self.op_overlay_badges();
        let theme = self.theme;
        let search = self.draw_search(&theme, cx);
        let theme = &self.theme;
        let mode = self.mode();
        let strip = |text: String, color: Rgba| {
            div().px_2().py_1().bg(theme.raise()).border_1().border_color(theme.line()).text_color(color).child(text)
        };
        let mut middle = div().relative().flex_1().h_full().overflow_hidden().bg(theme.canvas_bg());
        if matches!(mode, EditorMode::Schematic | EditorMode::Pcb) {
            let frame = self.canvas_frame.clone();
            let measure = move |b: Bounds<Pixels>, window: &mut Window, _: &mut App| {
                let [x, y, w, h] = [b.origin.x, b.origin.y, b.size.width, b.size.height].map(|p| f32::from(p) as f64);
                // The zoom readout follows a fitted view, whose scale is known once this has a size.
                if frame.replace(Some([x, y, w, h])) != Some([x, y, w, h]) {
                    window.on_next_frame(|window, _| window.refresh());
                }
            };
            middle = middle.child(gpui::canvas(measure, |_, _, _, _| {}).absolute().size_full());
        }
        if let (EditorMode::Viewer3D, Some(viewer)) = (mode, &self.viewer) {
            // A native child surface would otherwise cover GPUI dialogs.
            viewer.update(cx, |v, _| {
                v.theme = *theme;
                if overlay { v.hide(); }
            });
            if !overlay {
                middle = middle.child(viewer.clone());
            }
        } else if mode == EditorMode::Project {
            middle = middle.child(self.project.clone());
        } else if let Some(library) = self.libraries.get(&mode) {
            // The library's own bar is at the top, so the question goes above it.
            middle = match self.conflict_bar(cx) {
                Some(bar) => middle.child(div().size_full().flex().flex_col().child(div().flex_none().w_full().child(bar)).child(div().flex_1().min_h_0().w_full().child(library.clone()))),
                None => middle.child(library.clone()),
            };
        } else if let Some(sheet) = self.sheets.get(&mode) {
            middle = middle
                .cursor(CursorStyle::Crosshair)
                .child(canvas::render_themed(&sheet.view, &sheet.scene, theme))
                .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
                .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
                .on_mouse_move(cx.listener(Self::mouse_move))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
                .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up_out))
                .on_mouse_up(MouseButton::Middle, cx.listener(Self::pan_up))
                .on_mouse_up(MouseButton::Right, cx.listener(Self::pan_up))
                .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::pan_up_out))
                .on_mouse_up_out(MouseButton::Right, cx.listener(Self::pan_up_out))
                .on_scroll_wheel(cx.listener(Self::scroll))
                .on_pinch(cx.listener(Self::pinch));
        }
        if !overlay {
            if let Some(at) = self.comment_menu {
                middle = middle.child(self.comment_menu(at, cx));
            }
            if let Some(panel) = self.sheets.get(&mode).and_then(|s| s.review.panel(mode, theme, cx)) {
                middle = middle.child(panel);
            }
        }
        if let Some(note) = self.note() {
            middle = middle.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.dim())
                    .flex_col()
                    .gap_2()
                    .child(note)
                    .when(mode == EditorMode::Footprint && self.loading.is_none(), |d| {
                        d.child(div().id("new-footprint").flex().items_center().gap_2().px_3().py_2()
                            .bg(theme.raise()).text_color(theme.text()).cursor_pointer()
                            .hover(|d| d.bg(theme.hover()))
                            .tooltip(ui::icons::tooltip("New footprint", "Ctrl+N", theme))
                            .child(ui::icons::icon(ui::icons::Icon::New).text_color(theme.accent()))
                            .child("New footprint")
                            .on_click(cx.listener(|this, _, _, cx| this.new_footprint(cx))))
                    }),
            );
        }
        if let Some(message) = &self.message {
            let ok = self.message_ok;
            let color = if ok { theme.ok() } else { theme.warn() };
            middle = middle.child(
                div()
                    .absolute()
                    .left_2()
                    .bottom_2()
                    .max_w(px(560.))
                    .child(
                        div()
                            .id("canvas-message-strip")
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .bg(theme.raise())
                            .border_1()
                            .border_color(if ok { theme.ok() } else { theme.line() })
                            .text_color(color)
                            .child(message.clone())
                            .child(
                                div()
                                    .id("canvas-message-dismiss")
                                    .px_1()
                                    .cursor_pointer()
                                    .text_color(theme.dim())
                                    .hover(|s| s.text_color(theme.text()))
                                    .child("×")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.message = None;
                                        this.message_ok = false;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        // Over the canvas, so that the drawing does not move under the pointer when a tool starts.
        let unit = self.ui.status_bar.unit();
        let weak_opt = cx.weak_entity();
        let cb_opt: tool_options::OptCallback = Rc::new(move |option, window, cx| {
            let _ = weak_opt.update(cx, |this, cx| this.option(option, window, cx));
        });
        let options = self.chrome.top_toolbar.then(|| {
            self.sheets.get_mut(&mode).and_then(|s| {
                tool_options::render(&mut s.tools, &s.layers, mode == EditorMode::Pcb, unit, theme, &cb_opt)
            })
        }).flatten();
        middle = middle.children(self.sketch_words());
        middle = middle.children(self.angle_field(cx));
        middle = middle.children(op_badges);
        let mut top = div().absolute().top_0().left_0().right_0().children(self.sheets.contains_key(&mode).then(|| self.conflict_bar(cx)).flatten()).children(options).children(self.sketch_bar());
        if self.ui.review_banner.active && matches!(mode, EditorMode::Schematic | EditorMode::Pcb) {
            top = top.child(div().occlude().child(ui::render_review_banner(&self.ui.review_banner, unit, theme, &cb)));
        }
        if let Some(prompt) = &self.prompt {
            let title = match &prompt.ask {
                Ask::Label(LabelKind::Local) => "Label".to_string(),
                Ask::Label(LabelKind::Global) => "Global label".to_string(),
                Ask::Label(LabelKind::Hier) => "Hierarchical label".to_string(),
                Ask::Label(LabelKind::Flag) => "Net class for the net it stands on".to_string(),
                Ask::SheetName => "Name of the sheet".to_string(),
                Ask::SheetFile { name } => format!("File of {name}"),
                Ask::TopSheetName => "Name of the top-level sheet".to_string(),
                Ask::TopSheetFile { name } => format!("File of top-level sheet {name}"),
                Ask::SheetPin { .. } => "Pin of the sheet".to_string(),
                Ask::ClassNets { .. } => format!("Nets for a net class · {} match", prompt.choices.len()),
                Ask::ClassName { pattern } => format!("Net class for {pattern}"),
                Ask::Unfold { .. } => "Net to lead out of the bus".to_string(),
                Ask::ChangeSheet(_) => "Change sheet".into(),
                Ask::Wizard(q) => q.title.clone(),
                Ask::RemoteProvider => "Remote symbol provider URL".into(),
                Ask::Team(q) => q.title.clone(),
                Ask::Chain(q) => q.title.clone(),
                Ask::PartToMove { .. } => "Footprint to move".to_string(),
                Ask::SwapPin { from, labels: true, .. } => format!("Swap the label of {} pin {} with that of", from.reference, from.number),
                Ask::SwapPin { from, .. } => format!("Swap pin {} of {} with", from.number, from.reference),
                Ask::Text => "Text".to_string(),
                Ask::Picture => "Picture file".to_string(),
                Ask::Board => "Board file".to_string(),
                Ask::ImportSheet => "Schematic file".to_string(),
                Ask::DrawSheetFromFile => "Schematic file to draw as sheet".to_string(),
                Ask::Structure(form) => form.label(),
                Ask::MicrowaveSize(kind) => kind.prompt_label().to_string(),
                Ask::MicrowaveArcAngle { .. } => "Arc Stub Angle in degrees (5–180)".to_string(),
                Ask::MicrowaveInductorLength { .. } => "Length of track (mm, mil, in, um)".to_string(),
                Ask::MicrowaveInductorValue { .. } => "Component value".to_string(),
                Ask::ConfirmSpecctraImport { prompt, .. } => prompt.clone(),
                Ask::Part if mode == EditorMode::Schematic => "Symbol (library:name)".to_string(),
                Ask::Part => "Footprint".to_string(),
                Ask::Footprint { names } => format!("Another footprint for {names}"),
                Ask::SheetPage { name, .. } => format!("Page of {name}"),
                Ask::SaveAs => "Save as".to_string(),
                Ask::SaveCopy => "Save a copy as".to_string(),
                Ask::Find => "Find".to_string(),
                Ask::Replace(_) => "Replace (capitals count)".to_string(),
                Ask::With { old, lines } => format!("Replace {old} in {} place{} with", lines.len(), if lines.len() == 1 { "" } else { "s" }),
                Ask::Property { fields, index, .. } => fields[*index].0.clone(),
                Ask::Option(option) => option.label().to_string(),
                Ask::PlanNets { .. } => "Corridor for a group, or for nets like DDR_DQ*".to_string(),
                Ask::PlanNet { .. } => "Net of the plane".to_string(),
                Ask::Corner(corner) => reshape::asks(*corner).to_string(),
                Ask::Stack { .. } => "Microvia stack".to_string(),
                Ask::ViaTo { sort, .. } => format!("{} to layer", sort.name()),
                Ask::Mend(how) => reshape::mend_asks(*how).to_string(),
                Ask::SpreadDistance => "Spreading distance, 0 to 10 mm".to_string(),
                Ask::SelectOnSheet(_) => "Select items on schematic sheet".to_string(),
                Ask::PlanNote { .. } => "Note for the agent".to_string(),
                Ask::Comment(draft) => format!("Comment to Backplane · {}. Enter sends, Shift+Enter starts a new line", draft.about()),
                Ask::PlanSplit { .. } => "Nets for a corridor of their own, like *_N".to_string(),
                Ask::PlanLayer { .. } => "Move to layer".to_string(),
                Ask::Version { .. } => "Compare with version".to_string(),
                Ask::VersionControl(q) => q.title(&prompt.value),
            };
            // Without what changes while one types.
            self.prompt_title = title.split(" · ").next().unwrap_or_default().to_owned();
            let (found, chosen) = (prompt.matches(), prompt.choice());
            let pictures = mode == EditorMode::Pcb && matches!(prompt.ask, Ask::Part | Ask::Footprint { .. }) && self.pane_width.get() > 640.;
            if pictures {
                self.pictured.show(chosen.and_then(|i| found.get(i).copied()));
            }
            // A window of the list that keeps the chosen one in it.
            const ROWS: usize = 12;
            let names: Vec<String> = found.iter().map(|n| prompt.said(n)).chain(prompt.new_net().map(|n| format!("Create net: {n}"))).collect();
            let from = chosen.unwrap_or(0).saturating_sub(ROWS / 2).min(names.len().saturating_sub(ROWS));
            let listed = !names.is_empty() || !prompt.choices.is_empty();
            let more = names.len().saturating_sub(ROWS);
            let list = names.into_iter().enumerate().skip(from).take(ROWS).map(|(i, name)| {
                let looked = name.clone();
                div()
                    .id(("choice", i))
                    .when(pictures, |d| d.on_hover(cx.listener(move |this, on: &bool, _, cx| {
                        if *on {
                            this.pictured.over = Some(looked.clone());
                        } else if this.pictured.over.as_ref() == Some(&looked) {
                            this.pictured.over = None;
                        }
                        cx.notify();
                    })))
                    .px_2()
                    .py(px(2.))
                    .cursor_pointer()
                    .when(chosen == Some(i), |d| d.bg(theme.active()).text_color(theme.accent()))
                    .hover(|d| d.bg(theme.hover()))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        let Some(prompt) = &mut this.prompt else { return };
                        // These rows only show what would change.
                        if matches!(prompt.ask, Ask::Replace(_) | Ask::With { .. } | Ask::ClassNets { .. }) {
                            return;
                        }
                        prompt.at = Some(i);
                        this.answer(window, cx);
                        this.sync();
                        cx.notify();
                    }))
                    .child(name)
            });
            let list = div()
                .bg(theme.raise())
                .border_1()
                .border_color(theme.line())
                .text_color(theme.text())
                .children(list)
                .when(more > 0, |d| {
                    d.child(div().px_2().py(px(2.)).text_color(theme.faint()).child(format!("{more} more. Type to narrow the list")))
                });
            top = top.child(
                div().occlude().px_2().pt_2().child(
                    if prompt.is_long() {
                        // A note may be long: it goes below.
                        strip(title, theme.dim()).child(div().text_color(theme.text()).child(crate::ui::caret::text(format!("{}|", prompt.value), prompt.value.len())))
                    } else {
                        strip(String::new(), theme.text())
                            .flex()
                            .gap_2()
                            .child(div().text_color(theme.dim()).child(title))
                            .child({
                                let said = if prompt.is_secret() { "•".repeat(prompt.value.chars().count()) } else { prompt.said(&prompt.value) };
                                let end = said.len();
                                crate::ui::caret::text(format!("{said}|"), end)
                            })
                    },
                )
                .when(listed, |d| d.child(if matches!(&prompt.ask, Ask::Wizard(q) if q.preview) {
                    div().flex().items_start().child(list.flex_1().min_w_0()).child(self.wizard.preview.view(theme))
                } else if pictures {
                    div().flex().items_start().child(list.flex_1().min_w_0()).child(self.pictured.view(theme))
                } else {
                    list
                })),
            );
        }
        middle = middle.child(top);
        let editing = matches!(mode, EditorMode::Schematic | EditorMode::Pcb);
        let panels = editing && bars.panels;
        // Measure the host allocation, not the enclosing desktop window.
        // Compact panels float above the drawing without changing its camera.
        let width = self.pane_width.get();
        let schematic = mode == EditorMode::Schematic;
        let side_panels::Sides { tree: dock_tree, inspector: dock_inspector } =
            if bars.panels { self.docked_sides(schematic, editing) } else { Default::default() };
        if dock_tree || !schematic || !panels {
            self.compact_tree = false;
        }
        if dock_inspector || !panels {
            self.compact_inspector = false;
        }
        let pane_width = self.pane_width.clone();
        let measure_width = gpui::canvas(move |b: Bounds<Pixels>, window: &mut Window, _: &mut App| {
            let w = f32::from(b.size.width);
            if pane_width.replace(w) != w {
                window.on_next_frame(|window, _| window.refresh());
            }
        }, |_, _, _, _| {}).absolute().size_full();
        let mut side = div().flex().flex_col().h_full().overflow_hidden();
        if panels && self.ui.show_layers {
            side = side.child(ui::layers_panel::render_layers_panel(&self.ui.layers, theme, &cb));
        }
        if panels && self.ui.show_properties {
            side = side.child(ui::properties_panel::render_properties_panel(&self.ui.properties, unit, theme, &cb));
        }
        if panels && self.ui.show_selection_filter {
            side =
                side.child(ui::selection_filter::render_selection_filter(&self.ui.selection_filter, mode, theme, &cb));
        }
        if panels && !dock_inspector {
            let button = ui::icons::icon_button("compact-inspector", ui::icons::Icon::PanelRight,
                "Layers and properties", "", self.compact_inspector, theme)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_inspector(schematic);
                    cx.notify();
                }));
            middle = middle.child(div().absolute().bottom_2().right_2().occlude().bg(theme.panel()).child(button));
        }
        let weak_hier = cx.weak_entity();
        let cb_hier: schematic_hierarchy::HierarchyCallback = Rc::new(move |action, window, cx| {
            let _ = weak_hier.update(cx, |this, cx| this.handle_hierarchy_action(action, window, cx));
        });
        let weak_sym = cx.weak_entity();
        let cb_sym: symbol_browser::SymbolBrowserCallback = Rc::new(move |action, window, cx| {
            let _ = weak_sym.update(cx, |this, cx| this.handle_symbol_browser_action(action, window, cx));
        });
        let weak_db = cx.weak_entity();
        let cb_db: design_block_panel::DesignBlockPanelCallback = Rc::new(move |action, window, cx| {
            let _ = weak_db.update(cx, |this, cx| this.handle_design_block_panel_action(action, window, cx));
        });
        let weak_ann = cx.weak_entity();
        let cb_ann: schematic_dialogs::AnnotateCallback = Rc::new(move |action, window, cx| {
            let _ = weak_ann.update(cx, |this, cx| this.handle_annotate_action(action, window, cx));
        });
        let weak_upd = cx.weak_entity();
        let cb_upd: schematic_dialogs::UpdatePcbCallback = Rc::new(move |action, window, cx| {
            let _ = weak_upd.update(cx, |this, cx| this.handle_update_pcb_action(action, window, cx));
        });
        let weak_setup = cx.weak_entity();
        let cb_setup: board_setup::SetupCallback = Rc::new(move |action, window, cx| {
            let _ = weak_setup.update(cx, |this, cx| {
                let next = if let board_setup::Action::Elsewhere(id) = action { Some(id) } else { None };
                this.handle_board_setup(action, cx);
                if let Some(id) = next.filter(|_| !this.board_setup.is_open) {
                    this.act(UiAction::ExecuteCommand(id.into()), window, cx);
                }
            });
        });
        let weak_spice = cx.weak_entity();
        let cb_spice: schematic_dialogs::SpiceSimCallback = Rc::new(move |action, window, cx| {
            let _ = weak_spice.update(cx, |this, cx| this.handle_spice_action(action, window, cx));
        });

        let ime_focus = self.focus.clone();
        let ime_entity = cx.entity();
        let ime_hook = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                crate::ui::caret::begin(window, bounds);
                window.handle_input(
                    &ime_focus,
                    ElementInputHandler::new(bounds, ime_entity.clone()),
                    cx,
                );
            },
        )
        .absolute()
        .size_full();

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(theme.bg())
            .text_color(theme.text())
            .text_size(px(12.))
            .track_focus(&self.focus)
            .child(ime_hook)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let [x, y] = [e.position.x, e.position.y].map(|p| f32::from(p) as f64);
                let inside = this.canvas_frame.get().is_some_and(|[l, t, w, h]| x >= l && y >= t && x < l + w && y < t + h);
                if !inside && (this.hover_at.take().is_some() | this.hover.take().is_some()) {
                    cx.notify();
                }
            }))
            .children(tab_row)
            .when(bars.top, |d| d.child(ui::toolbar::top_bar(&self.ui.toolbar, theme, &cb, width)))
            .when(mode == EditorMode::Schematic && bars.crumbs, |d| {
                d.child(schematic_hierarchy::breadcrumb_bar(&self.hierarchy, theme, &cb_hier, width))
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(measure_width)
                    .when(editing && bars.rail, |d| d.child(ui::toolbar::render_tool_rail(&self.ui.toolbar, theme, &cb)))
                    .when(dock_tree, |d| {
                        d.child(schematic_hierarchy::render_hierarchy_sidebar(&self.hierarchy, theme, &cb_hier))
                    })
                    .when(editing && self.design_blocks.is_open, |d| {
                        d.child(design_block_panel::render_design_block_panel(&self.design_blocks, mode, theme, &cb_db))
                    })
                    .child(middle)
                    .when(dock_inspector || self.compact_inspector, |d| {
                        d.child(side.when(!dock_inspector, |s| s.absolute().top_0().right_0().bottom(px(44.)).h_auto().occlude().bg(theme.panel())))
                    })
                    .when(self.compact_tree, |d| {
                        d.child(div().absolute().left(px(if editing && bars.rail { 44. } else { 0. })).top_0().h_full().occlude()
                            .child(schematic_hierarchy::render_hierarchy_sidebar(&self.hierarchy, theme, &cb_hier)))
                    }),
            )
            .when(panels && self.ui.show_erc_drc, |d| {
                d.child(ui::erc_drc_panel::render_erc_drc_panel(&self.ui.erc_drc, unit, theme, &cb))
            })
            .when(panels && mode == EditorMode::Pcb && self.ui.nets.is_open, |d| {
                let lit = self.ui.layers.highlighted_net.as_deref();
                d.child(ui::net_inspector::render_net_inspector(&self.ui.nets, lit, unit, theme, &cb))
            })
            .children(net_tree)
            .when(panels && mode == EditorMode::Pcb && self.ui.plan.is_open, |d| {
                d.child(ui::plan_panel::render_plan_panel(&self.ui.plan, theme, &cb))
            })
            .when_some(self.version_control.as_ref(), |d, p| d.child(version_control::render(p, theme, cx)))
            .children(search)
            .when(bars.status, |d| d.child(ui::status_bar::status_bar(&self.ui.status_bar, theme, &cb, width)))
            .child(ui::export_dialog::render_export_dialog(&self.ui.export_dialog, theme, &cb))
            .when(self.symbol_browser.is_open, |d| {
                d.child(symbol_browser::render_symbol_browser(&self.symbol_browser, self.footprint_views(theme, cx), theme, &cb_sym))
            })
            .when(self.annotate_dialog.is_open, |d| {
                d.child(schematic_dialogs::render_annotate_dialog(&self.annotate_dialog, theme, &cb_ann))
            })
            .when_some(self.fields.as_ref(), |d, table| d.child(symbol_fields::render(table, theme, cx)))
            .children(self.older.clone())
            .children(self.importing.clone())
            .when_some(self.printing.as_ref(), |d, p| d.child(print::render(p, &self.print_choice, theme, cx)))
            .when_some(self.statistics.as_ref(), |d, s| d.child(statistics::render(s, self.count_options, unit, theme, cx)))
            .when_some(self.resolution.as_ref(), |d, r| d.child(resolution::render(r, theme, cx)))
            .when_some(self.assign.as_ref(), |d, a| d.child(symbol_fields::assign_view::render(a, theme, cx)))
            .when(self.update_pcb_dialog.is_open, |d| {
                d.child(schematic_dialogs::render_update_pcb_dialog(&self.update_pcb_dialog, theme, &cb_upd))
            })
            .when_some(self.back_annotation.as_ref(), |d, b| d.child(back_annotate::render(b, theme, cx)))
            .when_some(self.page_settings.as_ref(), |d, page| d.child(page_settings::render(page, theme, cx)))
            .when_some(self.variables.as_ref(), |d, v| d.child(text_variables::render(v, theme, cx)))
            .when_some(self.sync_pins.as_ref(), |d, v| d.child(sync_pins::render(v, theme, cx)))
            .when(self.board_setup.is_open, |d| d.child(board_setup::render(&self.board_setup, theme, &cb_setup, window)))
            .when(self.spice_sim.is_open, |d| {
                d.child(schematic_dialogs::render_spice_sim_dialog(&self.spice_sim, theme, &cb_spice))
            })
            .when_some(self.bulk.as_ref(), |d, form| d.child(bulk::render(form, theme, cx)))
            .when_some(self.design_blocks.properties_dialog.as_ref(), |d, dlg| {
                d.child(design_block_panel::render_properties_dialog(dlg, theme, &cb_db))
            })
            .when_some(self.design_blocks.delete_dialog.as_ref(), |d, dlg| {
                d.child(design_block_panel::render_delete_dialog(dlg, theme, &cb_db))
            })
            .when_some(self.design_blocks.sheet_dialog.as_ref(), |d, dlg| {
                d.child(design_block_panel::render_block_sheet_dialog(dlg, theme, &cb_db))
            })
            .when_some(self.design_blocks.content_missing_dialog.as_ref(), |d, dlg| {
                d.child(design_block_panel::render_content_missing_subsheets_dialog(dlg, theme, &cb_db))
            })
            .when_some(self.design_blocks.save_sheet_dialog.as_ref(), |d, dlg| {
                d.child(design_block_panel::render_save_sheet_dialog(dlg, theme, &cb_db))
            })
            .when_some(self.design_blocks.apply_progress.as_ref(), |d, dlg| {
                d.child(design_block_panel::render_apply_progress_dialog(dlg, theme, &cb_db))
            })
            .when_some(self.design_blocks.apply_summary.as_ref(), |d, dlg| {
                d.child(design_block_panel::render_apply_summary_dialog(dlg, theme, &cb_db))
            })
            .child(ui::command_palette::render_command_palette(&self.ui.command_palette, theme, &cb))
    }
}

impl KicadBloodPane {
    /// The files of another program become a new project, which opens here.
    fn open_import_project(&mut self, cx: &mut Context<Self>) {
        let (me, theme) = (self.me.clone(), self.theme);
        let begin = std::rc::Rc::new(move |title: &str, cx: &mut App| me.update(cx, |p, _| p.events.job(None, title, true)).ok());
        let view = cx.new(|cx| ImportProject::new(theme, begin, cx));
        cx.subscribe(&view, |this, view, event: &import_project::Event, cx| {
            let wanted = if let import_project::Event::Open(project) = event { Some(project.clone()) } else { None };
            // Its board would take the place of the one that is open.
            if let Some(project) = wanted.as_ref().filter(|p| p.with_extension("kicad_pcb").is_file()) && this.unsaved_in(EditorMode::Pcb) {
                return view.update(cx, |v, cx| v.wait_for_save(project, cx));
            }
            this.importing = None;
            this.refocus = true;
            match wanted {
                Some(project) => this.open(project, None, cx),
                None => if let Some(project) = view.read(cx).made() {
                    this.message = Some(format!("Imported to {}", project.display()));
                },
            }
            cx.notify();
        })
        .detach();
        self.importing = Some(view);
        cx.notify();
    }
    /// A copy of what is shown here, for people with an older KiCad.
    fn open_older(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        use older_version::What;
        let path = match self.mode() {
            EditorMode::Project => self.project.read(cx).project().map(|p| p.file.clone()).filter(|p| What::of(p) == Some(What::Project)),
            EditorMode::Schematic => self.schematic_root_path(),
            EditorMode::Symbol => self.libraries.get(&EditorMode::Symbol).map(|l| l.read(cx).doc.path.clone()),
            EditorMode::Footprint => self.libraries.get(&EditorMode::Footprint).and_then(|l| l.read(cx).doc.path.parent().map(Path::to_owned)),
            mode => self.sheets.get(&mode).map(|s| s.doc.path().to_owned()),
        };
        let path = path.ok_or("Open a project, schematic, board or library first")?;
        let what = What::of(&path).ok_or_else(|| format!("{} cannot be exported for an older KiCad", path.display()))?;
        // The main pane knows of all that is open.
        let main = self.group.main.upgrade().map_or(self.me.clone(), |p| p.downgrade());
        let of = main.clone();
        let unsaved = std::rc::Rc::new(move |cx: &mut App| of.update(cx, |p, cx| p.unsaved(cx)).unwrap_or_default());
        let save = std::rc::Rc::new(move |cx: &mut App| main.update(cx, |p, cx| p.save_all(cx)).unwrap_or(Ok(())));
        let theme = self.theme;
        let view = cx.new(|cx| OlderVersion::new(what, path, theme, unsaved, save, cx));
        cx.subscribe(&view, |this, _, _: &older_version::Close, cx| {
            this.older = None;
            this.refocus = true;
            cx.notify();
        })
        .detach();
        self.older = Some(view);
        cx.notify();
        Ok(())
    }
    fn schematic_root_path(&self) -> Option<PathBuf> {
        self.hierarchy
            .tree
            .as_ref()
            .map(|t| t.root_file.clone())
            .or_else(|| self.sheets.get(&EditorMode::Schematic).map(|s| s.doc.path().to_path_buf()))
    }

    fn schematic_project_file(&self) -> Option<PathBuf> {
        self.schematic_root_path()
            .map(|r| r.with_extension("kicad_pro"))
            .filter(|p| p.is_file())
    }

    fn open_symbol_browser(&mut self, power_only: bool, cx: &mut Context<Self>) {
        let root = self.schematic_root_path();
        let project_file = self.schematic_project_file();
        let (scan_id, rest) = self.symbol_browser.load_libraries_for(
            root.as_deref().and_then(Path::parent),
            project_file.as_deref(),
        );
        self.symbol_browser.open(power_only);
        self.read_footprints(cx);
        if rest.is_empty() {
            return;
        }
        let scanned = rest.clone();
        let task = cx.background_executor().spawn(async move { crate::editors::symbol_browser::scan(&rest) });
        cx.spawn(async move |this, cx| {
            let symbols = task.await;
            let _ = this.update(cx, |this, cx| {
                this.symbol_browser.finish_scan(scan_id, &scanned, symbols);
                this.fit_footprints();
                cx.notify();
            });
        }).detach();
    }

    fn symbol_browser_key(
        &mut self,
        key: &str,
        typed: Option<String>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self
            .symbol_browser
            .filtered(crate::editors::symbol_browser::SYMBOL_BROWSER_VISIBLE_LIMIT)
            .len();
        match key {
            "escape" => {
                self.symbol_browser.close();
                self.refocus = true;
            }
            "enter" => {
                if let Some(sym) = self.symbol_browser.selected_symbol().cloned() {
                    self.use_symbol(sym.lib_id, self.chosen_part());
                }
            }
            "down" if count > 0 => {
                let next = (self.symbol_browser.selected_idx + 1) % count;
                self.symbol_browser.select_index(next);
            }
            "up" if count > 0 => {
                let prev = (self.symbol_browser.selected_idx + count - 1) % count;
                self.symbol_browser.select_index(prev);
            }
            "left" => self.footprints.step(-1),
            "right" => self.footprints.step(1),
            "tab" => self.symbol_browser.next_unit(),
            "backspace" => {
                let mut q = self.symbol_browser.query.clone();
                q.pop();
                self.symbol_browser.set_query(q);
            }
            _ => {
                if let Some(c) = typed {
                    let q = format!("{}{c}", self.symbol_browser.query);
                    self.symbol_browser.set_query(q);
                }
            }
        }
        self.fit_footprints();
        cx.notify();
    }

    /// What a click in the list of sheets or above the sheet does, also for a host that draws these itself.
    pub fn handle_hierarchy_action(
        &mut self,
        action: HierarchyAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(action, HierarchyAction::ToggleSidebar) {
            self.compact_tree = false;
        }
        match action {
            HierarchyAction::NavigateTo { instance_path, file } => {
                let made = self.make_sheet(&file);
                self.say(made);
                let _ = self.hierarchy.enter_sheet(&instance_path);
                if file.is_file() {
                    self.open(file, None, cx);
                } else {
                    self.message = Some(format!("Sheet file not found: {}", file.display()));
                }
            }
            HierarchyAction::OpenBeside { instance_path, file } => {
                let made = self.make_sheet(&file);
                self.say(made);
                let shown = self.show_beside(tabs::Beside::File(file, Some(instance_path)), false, window, cx);
                self.say(shown);
            }
            HierarchyAction::EditPage { instance_path } => {
                let asked = self.ask_page(Some(instance_path));
                self.say(asked);
            }
            HierarchyAction::AddTopSheet => {
                let asked = self.ask_top_sheet();
                self.say(asked);
            }
            HierarchyAction::LeaveSheet => {
                if let Some(file) = self.hierarchy.leave_sheet() {
                    self.open(file, None, cx);
                }
            }
            HierarchyAction::GoBack => {
                if let Some(file) = self.hierarchy.go_back() {
                    self.open(file, None, cx);
                }
            }
            HierarchyAction::GoForward => {
                if let Some(file) = self.hierarchy.go_forward() {
                    self.open(file, None, cx);
                }
            }
            HierarchyAction::ToggleSidebar => {
                self.toggle_tree();
            }
            HierarchyAction::PlaceSheet => {
                let asked = self.ask_sheet();
                self.say(asked);
            }
            HierarchyAction::PlaceSheetPin => {
                let asked = self.ask_sheet_pin();
                self.say(asked);
            }
        }
        cx.notify();
    }

    fn design_block_project_dir(&self, cx: &Context<Self>) -> Option<PathBuf> {
        let proj_file = self
            .project
            .read(cx)
            .project()
            .map(|p| p.file.clone());
        let sheet_path = self
            .sheets
            .get(&self.mode())
            .or_else(|| self.sheets.values().next())
            .map(|s| s.doc.path().to_path_buf());
        resolve_design_block_project_dir(proj_file.as_deref(), sheet_path.as_deref())
    }

    fn spawn_design_block_refresh(&mut self, cx: &mut Context<Self>) {
        let ticket = self.design_blocks.begin_refresh();
        let proj_dir = self.design_block_project_dir(cx);
        cx.spawn(async move |this, cx| {
            let catalog = cx
                .background_executor()
                .spawn(async move {
                    super::design_block_io::DesignBlockCatalog::load_for_project(
                        proj_dir.as_deref(),
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mode = this.mode();
                if this.design_blocks.finish_refresh(ticket, catalog, mode) {
                    this.spawn_design_block_preview(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn spawn_design_block_preview(&mut self, cx: &mut Context<Self>) {
        let Some((ticket, path, is_sch)) = self.design_blocks.begin_preview(self.mode()) else {
            return;
        };
        let path_bg = path.clone();
        cx.spawn(async move |this, cx| {
            let items = cx
                .background_executor()
                .spawn(async move {
                    super::design_block_io::load_engine_preview_items(&path_bg)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let result = items.and_then(|it| {
                    super::design_block_io::BlockPreview::from_items(it, is_sch)
                });
                if this.design_blocks.finish_preview(ticket, path, result) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle_design_blocks_panel(&mut self, cx: &mut Context<Self>) {
        self.design_blocks.is_open = !self.design_blocks.is_open;
        if self.design_blocks.is_open {
            self.spawn_design_block_refresh(cx);
        } else {
            self.design_blocks.search_focused = false;
        }
    }

    fn handle_design_block_panel_action(
        &mut self,
        action: DesignBlockPanelAction,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            DesignBlockPanelAction::Close => {
                self.design_blocks.is_open = false;
                self.design_blocks.search_focused = false;
            }
            DesignBlockPanelAction::Refresh => {
                self.spawn_design_block_refresh(cx);
            }
            DesignBlockPanelAction::ToggleLib(name) => {
                self.design_blocks.toggle_lib(&name);
            }
            DesignBlockPanelAction::Select(lib, name) => {
                self.design_blocks.select(lib, name);
                self.spawn_design_block_preview(cx);
            }
            DesignBlockPanelAction::SetPreviewHalf(half) => {
                self.design_blocks.set_preview_half(half);
                self.spawn_design_block_preview(cx);
            }
            DesignBlockPanelAction::FocusSearch(focused) => {
                self.design_blocks.search_focused = focused;
            }
            DesignBlockPanelAction::ClearSearch => {
                self.design_blocks.query.clear();
                self.design_blocks.rebuild_rows();
            }
            DesignBlockPanelAction::DismissError => {
                self.design_blocks.panel_error = None;
            }
            DesignBlockPanelAction::OpenProperties => {
                let res = self.open_design_block_properties(cx);
                self.say(res);
            }
            DesignBlockPanelAction::OpenDelete => {
                let res = self.open_design_block_delete(cx);
                self.say(res);
            }
            DesignBlockPanelAction::PropsFocus(f) => {
                if let Some(dlg) = &mut self.design_blocks.properties_dialog {
                    dlg.focus = f;
                }
            }
            DesignBlockPanelAction::PropsAddField => {
                if let Some(dlg) = &mut self.design_blocks.properties_dialog {
                    let idx = dlg.fields.len();
                    dlg.fields.push((String::new(), String::new()));
                    dlg.focus = design_block_panel::BlockPropFocus::FieldKey(idx);
                }
            }
            DesignBlockPanelAction::PropsRemoveField(idx) => {
                if let Some(dlg) = &mut self.design_blocks.properties_dialog {
                    if idx < dlg.fields.len() {
                        dlg.fields.remove(idx);
                        dlg.focus = design_block_panel::BlockPropFocus::Name;
                    }
                }
            }
            DesignBlockPanelAction::PropsToggleReplaceDamaged => {
                if let Some(dlg) = &mut self.design_blocks.properties_dialog {
                    dlg.replace_damaged = !dlg.replace_damaged;
                    dlg.error = None;
                }
            }
            DesignBlockPanelAction::PropsToggleAllowOverwrite => {
                if let Some(dlg) = &mut self.design_blocks.properties_dialog {
                    dlg.allow_overwrite = !dlg.allow_overwrite;
                    dlg.error = None;
                }
            }
            DesignBlockPanelAction::PropsReload => {
                if let Some(dlg) = &mut self.design_blocks.properties_dialog {
                    if !dlg.busy {
                        dlg.reload_from_disk();
                    }
                }
            }
            DesignBlockPanelAction::PropsSave => {
                self.save_design_block_properties(cx);
            }
            DesignBlockPanelAction::PropsCancel => {
                if !self.design_blocks.properties_dialog.as_ref().is_some_and(|d| d.busy) {
                    self.design_blocks.properties_dialog = None;
                    self.refocus = true;
                }
            }
            DesignBlockPanelAction::DeleteConfirm => {
                self.confirm_design_block_delete(cx);
            }
            DesignBlockPanelAction::DeleteCancel => {
                if !self.design_blocks.delete_dialog.as_ref().is_some_and(|d| d.busy) {
                    self.design_blocks.delete_dialog = None;
                    self.refocus = true;
                }
            }
            DesignBlockPanelAction::SheetFocus(f) => {
                if let Some(dlg) = &mut self.design_blocks.sheet_dialog {
                    dlg.focus = f;
                }
            }
            DesignBlockPanelAction::SheetConfirm => {
                self.confirm_block_sheet_dialog();
            }
            DesignBlockPanelAction::SheetCancel => {
                self.design_blocks.sheet_dialog = None;
                self.refocus = true;
                // Nothing written; if repeated placement is off, leave Mode::BlockSheet only when
                // user presses Esc on canvas (matches KiCad 17.4: cancel dialog stays in sheet tool).
            }
            DesignBlockPanelAction::SheetLinkExisting => {
                if let Some(dlg) = &mut self.design_blocks.sheet_dialog
                    && let Some(prompt) = dlg.existing_prompt.take()
                {
                    // Always link using the actual on-disk spelling (fixes case-only mismatch on Linux).
                    dlg.sheet_file = prompt.display_file;
                    dlg.error = None;
                }
                self.commit_block_sheet_dialog(true);
            }
            DesignBlockPanelAction::SheetUseNewFile => {
                if let Some(dlg) = &mut self.design_blocks.sheet_dialog
                    && let Some(prompt) = dlg.existing_prompt.take()
                {
                    dlg.sheet_file = prompt.suggested_new_file;
                    dlg.error = None;
                }
                self.commit_block_sheet_dialog(false);
            }
            DesignBlockPanelAction::SheetExistingBack => {
                if let Some(dlg) = &mut self.design_blocks.sheet_dialog {
                    dlg.existing_prompt = None;
                    dlg.error = None;
                }
            }
            DesignBlockPanelAction::SheetMissingProceed => {
                let link_existing = self
                    .design_blocks
                    .sheet_dialog
                    .as_mut()
                    .and_then(|dlg| dlg.missing_subsheets_prompt.take())
                    .map(|p| p.link_existing);
                if let Some(link) = link_existing {
                    self.commit_block_sheet_dialog_inner(link, true);
                }
            }
            DesignBlockPanelAction::SheetMissingCancel => {
                self.design_blocks.sheet_dialog = None;
                self.refocus = true;
            }
            DesignBlockPanelAction::ContentMissingProceed => {
                self.confirm_content_missing_subsheets();
            }
            DesignBlockPanelAction::ContentMissingCancel => {
                self.cancel_content_missing_subsheets();
            }
            DesignBlockPanelAction::SaveSheet => {
                let res = self.open_save_sheet_as_design_block(cx);
                self.say(res);
            }
            DesignBlockPanelAction::UpdateFromSheet => {
                let res = self.open_update_design_block_from_sheet(cx);
                self.say(res);
            }
            DesignBlockPanelAction::SaveSelection => {
                let res = self.open_save_selection_as_design_block(cx);
                self.say(res);
            }
            DesignBlockPanelAction::UpdateFromSelection => {
                let res = self.open_update_design_block_from_selection(cx);
                self.say(res);
            }
            DesignBlockPanelAction::SaveSheetFocus(f) => {
                if let Some(dlg) = &mut self.design_blocks.save_sheet_dialog {
                    dlg.focus = f;
                }
            }
            DesignBlockPanelAction::SaveSheetAddField => {
                if let Some(dlg) = &mut self.design_blocks.save_sheet_dialog {
                    let idx = dlg.fields.len();
                    dlg.fields.push((String::new(), String::new()));
                    dlg.focus = design_block_panel::BlockPropFocus::FieldKey(idx);
                }
            }
            DesignBlockPanelAction::SaveSheetRemoveField(idx) => {
                if let Some(dlg) = &mut self.design_blocks.save_sheet_dialog
                    && idx < dlg.fields.len()
                {
                    dlg.fields.remove(idx);
                    dlg.focus = if dlg.is_update {
                        design_block_panel::BlockPropFocus::Keywords
                    } else {
                        design_block_panel::BlockPropFocus::Name
                    };
                }
            }
            DesignBlockPanelAction::SaveSheetToggleReplaceDamaged => {
                if let Some(dlg) = &mut self.design_blocks.save_sheet_dialog {
                    dlg.replace_damaged = !dlg.replace_damaged;
                    dlg.error = None;
                }
            }
            DesignBlockPanelAction::SaveSheetReload => {
                self.reload_save_sheet_dialog();
            }
            DesignBlockPanelAction::SaveSheetConfirmOverwrite => {
                self.confirm_save_sheet_overwrite(cx);
            }
            DesignBlockPanelAction::SaveSheetCancelMissing => {
                if !self
                    .design_blocks
                    .save_sheet_dialog
                    .as_ref()
                    .is_some_and(|d| d.busy)
                {
                    self.design_blocks.save_sheet_dialog = None;
                    self.message = Some("Cancelled saving design block.".into());
                    self.refocus = true;
                }
            }
            DesignBlockPanelAction::SaveSheetProceedMissing => {
                if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut()
                    && !dlg.busy
                {
                    if let Some(shown) = dlg.missing_subsheets.take() {
                        for name in shown {
                            dlg.accepted_missing_subsheets.insert(name);
                        }
                    }
                    self.execute_save_sheet_dialog(cx);
                }
            }
            DesignBlockPanelAction::SaveSheetSubmit => {
                self.submit_save_sheet_dialog(cx);
            }
            DesignBlockPanelAction::SaveSheetCancel => {
                if !self
                    .design_blocks
                    .save_sheet_dialog
                    .as_ref()
                    .is_some_and(|d| d.busy)
                {
                    self.design_blocks.save_sheet_dialog = None;
                    self.refocus = true;
                }
            }
            DesignBlockPanelAction::PlaceSelected => {
                let res = self.place_selected_design_block(cx);
                self.say(res);
            }
            DesignBlockPanelAction::ToggleRepeated => {
                self.design_blocks.repeated_placement = !self.design_blocks.repeated_placement;
                let _ = super::editing::Editing::remember_design_block_options(
                    self.design_blocks.repeated_placement,
                    self.design_blocks.place_as_group,
                    self.design_blocks.place_as_sheet,
                    self.design_blocks.keep_annotations,
                );
            }
            DesignBlockPanelAction::ToggleAsGroup => {
                self.design_blocks.place_as_group = !self.design_blocks.place_as_group;
                let _ = super::editing::Editing::remember_design_block_options(
                    self.design_blocks.repeated_placement,
                    self.design_blocks.place_as_group,
                    self.design_blocks.place_as_sheet,
                    self.design_blocks.keep_annotations,
                );
            }
            DesignBlockPanelAction::ToggleAsSheet => {
                self.design_blocks.place_as_sheet = !self.design_blocks.place_as_sheet;
                let _ = super::editing::Editing::remember_design_block_options(
                    self.design_blocks.repeated_placement,
                    self.design_blocks.place_as_group,
                    self.design_blocks.place_as_sheet,
                    self.design_blocks.keep_annotations,
                );
            }
            DesignBlockPanelAction::ToggleKeepAnnotations => {
                self.design_blocks.keep_annotations = !self.design_blocks.keep_annotations;
                let _ = super::editing::Editing::remember_design_block_options(
                    self.design_blocks.repeated_placement,
                    self.design_blocks.place_as_group,
                    self.design_blocks.place_as_sheet,
                    self.design_blocks.keep_annotations,
                );
            }
            DesignBlockPanelAction::CancelApplyLayout => {
                self.design_blocks.cancel_apply_layout();
                self.message = Some("Apply design block layout cancelled.".into());
            }
            DesignBlockPanelAction::CloseApplySummary => {
                self.design_blocks.apply_summary = None;
            }
        }
        cx.notify();
    }

    fn open_design_block_properties(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.design_blocks.is_open = true;
        self.design_blocks.search_focused = false;
        self.design_blocks.panel_error = None;
        let Some(entry) = self.design_blocks.selected_entry().cloned() else {
            let msg = "Select a design block in the Design Blocks panel first.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            self.spawn_design_block_refresh(cx);
            return Err(msg);
        };
        let Some(lib_dir) = self.design_blocks.selected_library_dir() else {
            let msg = format!("Library folder for '{}' is unavailable.", entry.lib_name);
            self.design_blocks.panel_error = Some(msg.clone());
            return Err(msg);
        };
        let dlg = match BlockPropertiesDialog::open_fresh(lib_dir, &entry) {
            Ok(d) => d,
            Err(msg) => {
                self.design_blocks.panel_error = Some(msg.clone());
                return Err(msg);
            }
        };
        if dlg.entry.symlinked {
            let msg = format!(
                "Cannot modify linked (symlinked) design block '{}'.",
                dlg.entry.lib_id()
            );
            self.design_blocks.panel_error = Some(msg.clone());
            return Err(msg);
        }
        self.design_blocks.delete_dialog = None;
        self.design_blocks.properties_dialog = Some(dlg);
        Ok(())
    }

    fn open_design_block_delete(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.design_blocks.is_open = true;
        self.design_blocks.search_focused = false;
        self.design_blocks.panel_error = None;
        let Some(entry) = self.design_blocks.selected_entry().cloned() else {
            let msg = "Select a design block in the Design Blocks panel first.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            self.spawn_design_block_refresh(cx);
            return Err(msg);
        };
        let fresh = design_block_write::reload_block_entry(&entry);
        if fresh.symlinked {
            let msg = format!(
                "Cannot delete linked (symlinked) design block '{}'.",
                fresh.lib_id()
            );
            self.design_blocks.panel_error = Some(msg.clone());
            return Err(msg);
        }
        let Some(lib_dir) = self.design_blocks.selected_library_dir() else {
            let msg = format!("Library folder for '{}' is unavailable.", fresh.lib_name);
            self.design_blocks.panel_error = Some(msg.clone());
            return Err(msg);
        };
        self.design_blocks.properties_dialog = None;
        self.design_blocks.delete_dialog = Some(BlockDeleteDialog {
            lib_dir,
            entry: fresh,
            busy: false,
            error: None,
        });
        Ok(())
    }

    fn save_design_block_properties(&mut self, cx: &mut Context<Self>) {
        let Some(dlg) = self.design_blocks.properties_dialog.as_mut() else {
            return;
        };
        if dlg.busy {
            return;
        }
        let lib_dir = dlg.lib_dir.clone();
        let entry = dlg.entry.clone();
        let req = dlg.to_request();
        let stamp = dlg.stamp.clone();
        let renaming = dlg.is_renaming();
        dlg.busy = true;
        dlg.error = None;
        // Drop any cached/in-flight preview before renaming so no handle or stale render lingers.
        if renaming {
            self.design_blocks.drop_preview();
        }
        cx.notify();

        let req_name = req.new_name.clone();
        let lib_name = entry.lib_name.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    design_block_write::save_block_properties(&lib_dir, &entry, &req, &stamp)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(outcome) => {
                        this.design_blocks.properties_dialog = None;
                        this.design_blocks.panel_error = if outcome.warnings.is_empty() {
                            None
                        } else {
                            Some(outcome.warnings.join("; "))
                        };
                        this.design_blocks.selected =
                            Some((lib_name.clone(), outcome.final_name.clone()));
                        this.design_blocks.drop_preview();
                        this.refocus = true;
                        let mut msg = match outcome.backup_path {
                            Some(bak) => format!(
                                "Saved {}:{} (damaged metadata backed up to {})",
                                lib_name,
                                outcome.final_name,
                                bak.display()
                            ),
                            None => format!("Saved {}:{}", lib_name, outcome.final_name),
                        };
                        if !outcome.warnings.is_empty() {
                            msg.push_str(&format!(" — warning: {}", outcome.warnings.join("; ")));
                        }
                        this.message = Some(msg);
                        this.spawn_design_block_refresh(cx);
                    }
                    Err(err) => {
                        if let Some(active) = &mut this.design_blocks.properties_dialog {
                            active.busy = false;
                            match &err {
                                WriteError::ExternalConflict(_) => active.external_conflict = true,
                                WriteError::TargetExists(_) => {
                                    active.needs_overwrite_confirm = true;
                                    active.allow_overwrite = false;
                                    active.overwrite_target_name = Some(req_name);
                                }
                                _ => {}
                            }
                            active.error = Some(err.message());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_design_block_delete(&mut self, cx: &mut Context<Self>) {
        let Some(dlg) = self.design_blocks.delete_dialog.as_mut() else {
            return;
        };
        if dlg.busy {
            return;
        }
        let lib_dir = dlg.lib_dir.clone();
        let entry = dlg.entry.clone();
        dlg.busy = true;
        dlg.error = None;
        // Drop any cached/in-flight preview before deleting.
        self.design_blocks.drop_preview();
        cx.notify();

        let id = entry.lib_id();
        let key = (entry.lib_name.clone(), entry.name.clone());
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { design_block_write::delete_block(&lib_dir, &entry) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        this.design_blocks.delete_dialog = None;
                        this.design_blocks.panel_error = None;
                        if this.design_blocks.selected.as_ref() == Some(&key) {
                            this.design_blocks.selected = None;
                        }
                        this.refocus = true;
                        this.message = Some(format!("Deleted design block {id}"));
                        this.spawn_design_block_refresh(cx);
                    }
                    Err(err) => {
                        if let Some(active) = &mut this.design_blocks.delete_dialog {
                            active.busy = false;
                            active.error = Some(err.message());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn handle_symbol_browser_action(
        &mut self,
        action: SymbolBrowserAction,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            SymbolBrowserAction::Close => {
                self.symbol_browser.close();
                self.refocus = true;
            }
            SymbolBrowserAction::SetQuery(q) => self.symbol_browser.set_query(q),
            SymbolBrowserAction::TogglePowerOnly => {
                let next = !self.symbol_browser.power_only;
                self.symbol_browser.open(next);
            }
            SymbolBrowserAction::SelectIndex(idx) => self.symbol_browser.select_index(idx),
            SymbolBrowserAction::SelectUnit(u) => {
                self.symbol_browser.selected_unit = u;
                self.symbol_browser.preview_lib_id = None;
                self.symbol_browser.refresh_preview();
            }
            SymbolBrowserAction::AllUnits => self.symbol_browser.one_unit = !self.symbol_browser.one_unit,
            SymbolBrowserAction::PlaceSymbol { lib_id, .. } => {
                self.use_symbol(lib_id, self.chosen_part());
            }
            SymbolBrowserAction::QuickPower(rail) => {
                self.use_symbol(format!("power:{rail}"), Default::default());
            }
        }
        self.fit_footprints();
        cx.notify();
    }

    fn open_annotate_dialog(&mut self) {
        self.annotate_dialog.is_open = true;
        self.annotate_dialog.status_message = None;
        self.refresh_annotate_preview();
    }

    /// The project's root sheet, the ways it spells the open sheet's file, and the choices made.
    fn annotation_scope(&self) -> Result<(PathBuf, Vec<PathBuf>, Numbering), String> {
        let sheet = self.sheets.get(&EditorMode::Schematic).ok_or("Open the schematic first")?;
        let own = sheet.doc.path().to_owned();
        let Some(tree) = &self.hierarchy.tree else {
            return Ok((own.clone(), vec![own], self.annotate_dialog.numbering(None)));
        };
        let names = tree.nodes.iter().map(|n| n.file.clone()).filter(|f| {
            is_file(f, &own)
        });
        let current = self.hierarchy.active_node().ok_or("The active sheet is missing")?;
        let here = tree.kicad_instance_path(current);
        Ok((tree.root_file.clone(), names.collect(), self.annotate_dialog.numbering(Some(here))))
    }

    fn refresh_annotate_preview(&mut self) {
        let made = self.annotation_scope().and_then(|(root, names, how)| -> Result<_, String> {
            let doc = &mut self.sheets.get_mut(&EditorMode::Schematic).ok_or("Open the schematic first")?.doc;
            let plan = doc.plan_annotation(&root, &names, &how)?;
            let elsewhere: Vec<String> = plan
                .elsewhere(doc.path())
                .iter()
                .map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned())
                .collect();
            Ok((plan, elsewhere))
        });
        let dialog = &mut self.annotate_dialog;
        (dialog.plan, dialog.elsewhere, dialog.status_message) = match made {
            Ok((plan, elsewhere)) => (plan, elsewhere, None),
            Err(why) => (Default::default(), vec![], Some(why)),
        };
    }

    /// Carry out the list on screen. The dialog stays, with the reason, when that is refused.
    fn annotate(&mut self) -> Result<(), String> {
        // No agent changes a sheet between this reading and the writing below.
        let _turn = crate::engine::person_turn();
        let (root, names, how) = self.annotation_scope()?;
        let plan = self.annotate_dialog.plan.clone();
        if plan.changes.is_empty() {
            return Err("There is nothing to annotate".into());
        }
        // The other sheets of the project are read from their files and changed there, whatever pane they are open in.
        let files = self.hierarchy.tree.as_ref().map(|t| t.unique_files()).unwrap_or_default();
        let doc = &mut self.sheets.get_mut(&EditorMode::Schematic).ok_or("Open the schematic first")?.doc;
        let (own, text) = (doc.path().to_owned(), doc.text()?);
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        let mut others = sheets_now_in(&root, Some((&own, &text)), &files).0;
        others.extend(plan.elsewhere(&own).into_iter().map(real));
        others.remove(&real(&own));
        if let Some(names) = unsaved_names(&others)? {
            return Err(format!("Save the schematic first. Other sheets with unsaved changes: {names}"));
        }
        let sheet = self.sheets.get_mut(&EditorMode::Schematic).ok_or("Open the schematic first")?;
        let others = sheet.doc.annotate(&root, &names, &how, &plan)?;
        sheet.shared.record(HUMAN_ACTOR_ID, "annotate", vec![]);
        self.refresh(EditorMode::Schematic)?;
        let n = plan.changes.len();
        self.message = Some(match others {
            0 => format!("{n} references changed. Save to keep them"),
            _ => format!("{n} references changed. {others} other sheets are saved; save this one too"),
        });
        Ok(())
    }

    fn handle_annotate_action(
        &mut self,
        action: AnnotateAction,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            AnnotateAction::Close => {
                self.annotate_dialog.is_open = false;
                self.refocus = true;
            }
            AnnotateAction::SetScope(s) => {
                self.annotate_dialog.scope = s;
                self.refresh_annotate_preview();
            }
            AnnotateAction::SetOrder(o) => {
                self.annotate_dialog.order = o;
                self.refresh_annotate_preview();
            }
            AnnotateAction::SetNumbering(n) => {
                self.annotate_dialog.numbering = n;
                self.refresh_annotate_preview();
            }
            AnnotateAction::ApplyAnnotate => {
                match self.annotate() {
                    Ok(()) => {
                        self.annotate_dialog.is_open = false;
                        self.refocus = true;
                    }
                    Err(why) => {
                        self.refresh_annotate_preview();
                        self.annotate_dialog.status_message = Some(why);
                    }
                }
            }
        }
        cx.notify();
    }

    /// Dress the whole pane anew. A host calls this when its own theme changes.
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        for sheet in self.sheets.values_mut() {
            sheet.apply_theme(theme.canvas_preset);
        }
        self.project.update(cx, |p, cx| p.set_theme(theme, cx));
        for library in self.open_libraries() {
            library.update(cx, |l, cx| l.set_theme(theme, cx));
        }
        if let Some(older) = &self.older {
            older.update(cx, |o, cx| o.set_theme(theme, cx));
        }
        if let Some(form) = &self.importing {
            form.update(cx, |f, cx| f.set_theme(theme, cx));
        }
        if self.group.main.entity_id() == self.id() {
            self.group.guests().iter().for_each(|g| g.set_theme(theme, cx));
            for parked in self.group.parked_gerbviews() {
                parked.update(cx, |v, cx| v.set_theme(theme, cx));
            }
            for parked in self.group.parked_em_sims() {
                parked.update(cx, |v, cx| v.set_theme(theme, cx));
            }
            let peers = self.other_panes();
            cx.defer(move |cx| peers.iter().for_each(|p| p.update(cx, |p, cx| p.set_theme(theme, cx))));
        }
        cx.notify();
    }
    fn apply_theme_all(&mut self, theme: Theme, cx: &mut Context<Self>) {
        if self.group.main.entity_id() == self.id() {
            self.set_theme(theme, cx);
        } else {
            self.set_theme(theme, cx);
            let main = self.group.main.clone();
            cx.defer(move |cx| {
                let _ = main.update(cx, |m, cx| m.set_theme(theme, cx));
            });
        }
    }
    fn route_set_theme(&mut self, request: IpcEnvelope, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { return };
        let mode = params["mode"].as_u64().unwrap_or(0);
        let color_theme = params["color_theme"].as_str().unwrap_or_default();
        let applied = match crate::nng::theme::resolve_theme(mode, color_theme, Theme::default().preset) {
            Ok(applied) => applied,
            Err(why) => {
                request.reply_ok(serde_json::json!({ "status": 3, "error": why }));
                return;
            }
        };
        let theme = Theme::with_canvas(applied.chrome_preset, applied.canvas_preset);
        self.apply_theme_all(theme, cx);
        self.events.theme_changed(applied.mode, applied.detail);
        request.reply_ok(serde_json::json!({
            "status": 0,
            "mode": applied.mode,
            "gtk_dark": applied.gtk_dark,
            "color_theme": applied.color_theme,
            "icon_theme": applied.icon_theme,
        }));
    }
    pub(super) fn sync_library_units(&self, cx: &mut Context<Self>) {
        let unit = self.ui.status_bar.unit();
        for library in self.open_libraries() {
            library.update(cx, |l, cx| l.set_length_unit(unit, cx));
        }
        for (gerbview, _) in self.group.gerbviews() {
            gerbview.update(cx, |v, cx| v.set_unit(unit, cx));
        }
    }
    pub(super) fn set_chrome(&mut self, chrome: crate::nng::chrome::Chrome, cx: &mut Context<Self>) {
        self.chrome = chrome;
        self.group.chrome.set(chrome);
        for library in self.open_libraries() {
            library.update(cx, |l, cx| l.set_chrome(chrome, cx));
        }
        if self.group.main.entity_id() == self.id() {
            self.group.guests().iter().for_each(|g| g.set_chrome(chrome, cx));
            for parked in self.group.parked_gerbviews() {
                parked.update(cx, |v, cx| v.set_chrome(chrome, cx));
            }
            let peers = self.other_panes();
            cx.defer(move |cx| peers.iter().for_each(|p| p.update(cx, |p, cx| p.set_chrome(chrome, cx))));
        }
        cx.notify();
    }
    fn route_set_chrome(&mut self, request: IpcEnvelope, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { return };
        let patch = crate::nng::chrome::ChromePatch {
            menubar: params["menubar"].as_bool(),
            top_toolbar: params["top_toolbar"].as_bool(),
            side_toolbars: params["side_toolbars"].as_bool(),
            status_bar: params["status_bar"].as_bool(),
        };
        let mut chrome = self.chrome;
        chrome.apply(patch);
        if self.group.main.entity_id() == self.id() {
            self.set_chrome(chrome, cx);
        } else {
            self.set_chrome(chrome, cx);
            let main = self.group.main.clone();
            cx.defer(move |cx| {
                let _ = main.update(cx, |m, cx| m.set_chrome(chrome, cx));
            });
        }
        request.reply_ok(serde_json::json!({
            "status": 0,
            "menubar": chrome.menubar,
            "top_toolbar": chrome.top_toolbar,
            "side_toolbars": chrome.side_toolbars,
            "status_bar": chrome.status_bar,
        }));
    }

    // For a host that draws the bars and panels itself

    /// Update mouse/trackpad scroll and pinch gesture preferences (synced with Backplane's `mousecfg`).
    pub fn set_input_prefs(&mut self, prefs: CanvasInputPrefs, cx: &mut Context<Self>) {
        if self.input_prefs == prefs {
            return;
        }
        self.input_prefs = prefs;
        if self.group.main.entity_id() == self.id() {
            let peers = self.other_panes();
            cx.defer(move |cx| peers.iter().for_each(|p| p.update(cx, |p, cx| p.set_input_prefs(prefs, cx))));
        }
    }

    pub fn chrome_mode(&self) -> ChromeMode {
        self.chrome_mode
    }
    /// For all panes of the group when asked of the main one, as `set_theme`. Views of other kinds of files and the
    /// symbol and footprint editors keep their own bars: a host has no way to work those.
    pub fn set_chrome_mode(&mut self, mode: ChromeMode, cx: &mut Context<Self>) {
        self.chrome_mode = mode;
        if self.group.main.entity_id() == self.id() {
            let peers = self.other_panes();
            cx.defer(move |cx| peers.iter().for_each(|p| p.update(cx, |p, cx| p.set_chrome_mode(mode, cx))));
        }
        self.sync();
        cx.notify();
    }
    /// Keeps this pane, and no other, on one page: a tab of the host's is the board's or the schematic's. Whatever
    /// wants another page, a key, a click or a command, emits `PageWanted`. `None` lets it go again.
    pub fn lock_page(&mut self, page: Option<EditorMode>, cx: &mut Context<Self>) {
        self.page_lock = page;
        // One that is still being read comes up by itself.
        if let Some(page) = page.filter(|p| *p != self.mode() && self.sheets.contains_key(p)) {
            self.enter(page, cx);
        }
        cx.notify();
    }
    /// Everything that the editor's own bars and panels are drawn from.
    pub fn ui_state(&self) -> &UiState {
        &self.ui
    }
    pub fn studio_state(&self) -> ui::StudioState {
        let (mode, bar, status, layers) = (self.mode(), &self.ui.toolbar, &self.ui.status_bar, &self.ui.layers);
        // The 3D view is of the board.
        let of = if mode == EditorMode::Viewer3D { EditorMode::Pcb } else { mode };
        ui::StudioState {
            mode,
            locked: self.page_lock,
            title: bar.project_title.clone(),
            path: self.sheets.get(&of).map(|s| s.doc.path().to_owned()),
            loading: self.loading.is_some(),
            dirty: bar.dirty,
            can_undo: bar.can_undo,
            can_redo: bar.can_redo,
            tool: bar.active_tool,
            tool_hint: status.active_tool.clone(),
            active_layer: layers.active_layer.clone(),
            layers: layers.layers.clone(),
            contrast: self.sheets.get(&mode).map(|s| s.scene.high_contrast).unwrap_or_default(),
            objects: layers.objects.clone(),
            highlighted_net: layers.highlighted_net.clone(),
            selection: self.ui.properties.selected.clone(),
            properties: self.ui.properties.fields.clone(),
            grid_mm: status.grid_mm,
            grid_style: status.grid_style,
            unit: status.unit(),
            cursor_mm: status.cursor_mm,
            origin_mm: status.origin_mm,
            zoom_pct: status.zoom_pct,
            unrouted: status.unrouted,
            zone_stale: mode == EditorMode::Pcb && self.zone_stale,
            zones_filling: self.filling,
            checking: self.checking,
            message: self.message.clone(),
        }
    }
    /// The sheets and parts of what is on screen. The parts are read when the document has changed, which takes a
    /// while on a large board, so a host asks this only while it shows them.
    pub fn studio_outline(&mut self) -> ui::StudioOutline {
        let mode = self.mode();
        let active = self.hierarchy.active_path.clone();
        let sheets = self.hierarchy.tree.iter().filter(|_| mode == EditorMode::Schematic).flat_map(|t| &t.nodes).map(|n| ui::OutlineSheet {
            name: n.name.clone(),
            page: n.page.clone(),
            instance_path: n.instance_path.clone(),
            file: n.file.clone(),
            depth: n.depth,
            active: n.instance_path == active,
            missing: n.missing,
        }).collect();
        let Some(sheet) = self.sheets.get_mut(&mode) else { return ui::StudioOutline { sheets, ..Default::default() } };
        // The same file has other references in another use of it.
        let of = (mode, sheet.doc.handle(), sheet.doc.revision(), active);
        let known = outlined(&self.outlined, |was| *was == of);
        let mut behind = false;
        let (parts, nets, zones) = match known {
            Some(known) => known,
            // The engine is at an agent's request, which drawing does not wait for: the last lists, if of this document.
            None if sheet.doc.turn_now().is_none() => {
                behind = true;
                outlined(&self.outlined, |was| (was.0, was.1) == (of.0, of.1)).unwrap_or_default()
            }
            None => {
                let parts = Rc::new(sheet.outline_parts(mode == EditorMode::Pcb));
                let mut nets: Vec<_> = sheet.doc.nets().unwrap_or_default().into_iter().map(|n| n.0).filter(|n| !n.is_empty()).collect();
                nets.sort_by_cached_key(|n| super::library::natural(n));
                let zones = if mode == EditorMode::Pcb { sheet.doc.zones().unwrap_or_default().iter().filter(|z| !z.rule).count() } else { 0 };
                let read: Outlined = (parts, Rc::new(nets), zones);
                self.outlined = Some((of, read.clone()));
                read
            }
        };
        ui::StudioOutline { sheets, parts, nets, zones, behind }
    }
    /// Selects an item and brings it into view, as a click on a part in an outline does.
    pub fn show_item(&mut self, id: u64, cx: &mut Context<Self>) {
        let shown = self.sheet().and_then(|s| {
            if s.tools.busy() {
                return Err("Finish or cancel the drawing first".into());
            }
            s.go_to(vec![Address::Id(id)])
        });
        self.say(shown);
        self.sync();
        cx.notify();
    }
    /// Does what a click in the editor's own bars and panels does. Commands without an action of their own go by
    /// `UiAction::ExecuteCommand` with their name in the command palette, or by `run`. The keyboard goes to the drawing.
    pub fn dispatch(&mut self, action: UiAction, window: &mut Window, cx: &mut Context<Self>) {
        self.act(action, window, cx);
    }
    /// Files of the design were written by another program, such as an agent's tool. Every pane compares what it has
    /// with the disk at its next look, within a second and a half: a file without unsaved changes is read again where
    /// it is, with its view, selection and layers. About one with changes the person is asked.
    pub fn check_external_writes(&mut self, cx: &mut Context<Self>) {
        self.files_written(cx);
    }
    /// Forces a save of the current document over an external disk modification after explicit user confirmation.
    pub fn save_overwrite(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.settle_saves()?;
        let mode = self.mode();
        let sheet = self.sheets.get_mut(&mode).ok_or("That document is not open")?;
        let _turn = sheet.doc.turn()?;
        sheet.doc.resolve_conflict(crate::engine::ConflictResolution::Overwrite)?;
        self.sync();
        cx.notify();
        Ok(())
    }

    fn open_board_setup(&mut self) {
        let opened = match self.sheets.get(&EditorMode::Pcb) {
            Some(board) => BoardSetup::open(&board.doc, self.ui.status_bar.unit()),
            None => Err("Open the board first".into()),
        };
        match opened {
            Ok(setup) => self.board_setup = setup,
            Err(why) => self.message = Some(why),
        }
    }
    fn handle_board_setup(&mut self, action: board_setup::Action, cx: &mut Context<Self>) {
        if action == board_setup::Action::PickBoard {
            return self.pick_board_for_setup(cx);
        }
        match action {
            board_setup::Action::Matches(rule) => return self.ask_rules(Some(rule), cx),
            board_setup::Action::CheckRules => return self.ask_rules(None, cx),
            _ => {}
        }
        if let board_setup::Action::Press(key) = action {
            // Delete takes what is selected, and nothing without that.
            if key == "delete" && self.board_setup.rules.selected().is_empty() {
                return self.handle_board_setup(board_setup::Action::Menu(None), cx);
            }
            self.handle_board_setup(board_setup::Action::Menu(None), cx);
            return self.setup_key(key, key != "delete", false, None, cx);
        }
        if self.board_setup.is_schematic() {
            return self.handle_schematic_setup(action, cx);
        }
        let saving = action == board_setup::Action::Save;
        let Some(board) = self.sheets.get_mut(&EditorMode::Pcb) else { return };
        let redraw = self.board_setup.act(action, &mut board.doc);
        if !self.board_setup.is_open {
            self.refocus = true;
        }
        if redraw {
            board.shared.record(HUMAN_ACTOR_ID, "board setup", vec![]);
            let result = self.refresh(EditorMode::Pcb);
            self.say(result);
        }
        if saving && !self.board_setup.is_open {
            // The classes may be others now.
            self.inspect_nets();
            self.sync();
        }
        cx.notify();
    }

    /// The board that Board Setup takes settings from, or the project for Schematic Setup.
    fn pick_board_for_setup(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(if self.board_setup.is_schematic() { "Import Settings From (.kicad_pro)" } else { "Import Settings From (.kicad_pcb)" }.into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = prompt.await else { return };
            _ = this.update(cx, |this, cx| {
                if this.board_setup.is_open {
                    this.board_setup.pick(paths.into_iter().next());
                    cx.notify();
                }
            });
        })
        .detach();
    }
    /// The schematic's own board, read when it is not open yet.
    fn bring_board(&mut self) -> Result<(), String> {
        if self.sheets.contains_key(&EditorMode::Pcb) {
            return Ok(());
        }
        let root = self.schematic_root_path().ok_or("Open the schematic first")?;
        let board = root.with_extension("kicad_pcb");
        if !board.is_file() {
            return Err("This schematic has no board beside it".into());
        }
        let loaded = Sheet::load(&board, self.canvas_frame.get())?;
        self.sheets.insert(EditorMode::Pcb, Sheet::new(loaded));
        self.viewer = None;
        self.viewer_3d_opened = None;
        Ok(())
    }
    fn open_update_pcb_dialog(&mut self) {
        self.update_pcb_dialog.is_open = true;
        self.update_pcb_dialog.netlist_path = None;
        self.update_pcb_dialog.options = self.update_pcb_f8_options;
        if let Err(why) = self.bring_board() {
            let dialog = &mut self.update_pcb_dialog;
            (dialog.lines, dialog.warnings, dialog.status) = (vec![], vec![], Some(why));
            return;
        }
        self.refresh_update_preview();
    }

    /// What the update would do to the board, from the schematic as it stands in any pane (or from
    /// the selected standalone `.net` file when importing a netlist).
    fn plan_board_update(&mut self) -> Result<BoardUpdate, String> {
        if let Some(net_path) = self.update_pcb_dialog.netlist_path.clone() {
            let options = self.update_pcb_dialog.options;
            let board = self.sheets.get_mut(&EditorMode::Pcb).ok_or("Open the board first")?;
            return board.doc.plan_netlist_import(&net_path, options);
        }
        if self.mode() == EditorMode::Schematic {
            self.same_project()?;
        }
        let board = self.sheets.get(&EditorMode::Pcb).ok_or("Open the board first")?;
        // The board's own schematic, open or not. One that is not saved yet is only open.
        let root = board.doc.path().with_extension("kicad_sch");
        if !root.is_file() && self.same_project().is_err() {
            return Err("This board has no schematic beside it".into());
        }
        self.take_in_sheets()?;
        let options = self.update_pcb_dialog.options;
        let board = self.sheets.get_mut(&EditorMode::Pcb).ok_or("Open the board too")?;
        board.doc.plan_update(&root, options)
    }
    fn refresh_update_preview(&mut self) {
        let made = self.plan_board_update();
        self.update_from = made.as_ref().map_or(0, |plan| plan.sheets);
        let dialog = &mut self.update_pcb_dialog;
        (dialog.lines, dialog.warnings, dialog.status, dialog.has_new_linked_groups) = match made {
            Ok(plan) => {
                let linked = plan.has_new_linked_groups();
                (plan.lines, plan.warnings, None, linked)
            }
            Err(why) => (vec![], vec![], Some(why), false),
        };
    }

    /// Carry out the list on screen. The dialog stays, with the reason, when that is refused.
    fn update_board(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        // No agent changes the board or a sheet between this list and the writing below.
        let _turn = crate::engine::person_turn();
        let is_netlist = self.update_pcb_dialog.netlist_path.is_some();
        let plan = self.plan_board_update()?;
        if plan.lines != self.update_pcb_dialog.lines || plan.sheets != self.update_from {
            return Err(if is_netlist {
                "The board or the netlist changed. Look at the new list, then import".into()
            } else {
                "The board or the schematic changed. Look at the new list, then update".into()
            });
        }
        if plan.lines.is_empty() {
            return Err(if is_netlist {
                "The board matches the netlist".into()
            } else {
                "The board matches the schematic".into()
            });
        }
        let added_groups = plan.added_groups.clone();
        let should_apply_blocks = !is_netlist
            && self.update_pcb_dialog.options.transfer_groups
            && self.update_pcb_dialog.options.apply_design_block_layouts
            && !added_groups.is_empty();
        let board = self.sheets.get_mut(&EditorMode::Pcb).ok_or("Open the board too")?;
        let made = board.doc.update_board(plan)?;
        board.shared.record(
            HUMAN_ACTOR_ID,
            if is_netlist { "import netlist" } else { "update from schematic" },
            vec![],
        );
        board.tools.set_mode(Mode::Select);
        board.tools.selection = made.into_iter().collect();
        self.message = Some(format!(
            "{}: {}",
            if is_netlist { "Netlist imported" } else { "Board updated" },
            self.update_pcb_dialog.summary()
        ));
        self.enter(EditorMode::Pcb, cx);
        let res = self.refresh(EditorMode::Pcb);
        if res.is_ok() && should_apply_blocks {
            self.apply_design_block_layouts_to_added_groups(&added_groups, cx);
        }
        res
    }

    fn handle_update_pcb_action(
        &mut self,
        action: UpdatePcbAction,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let options = &mut self.update_pcb_dialog.options;
        match action {
            UpdatePcbAction::Close => {
                self.update_pcb_dialog.is_open = false;
                self.refocus = true;
            }
            UpdatePcbAction::ToggleRelinkByRef => {
                options.relink = !options.relink;
                if self.update_pcb_dialog.netlist_path.is_none() {
                    self.update_pcb_f8_options = self.update_pcb_dialog.options;
                }
                self.refresh_update_preview();
            }
            UpdatePcbAction::ToggleDeleteExtra => {
                options.delete_extra = !options.delete_extra;
                if self.update_pcb_dialog.netlist_path.is_none() {
                    self.update_pcb_f8_options = self.update_pcb_dialog.options;
                }
                self.refresh_update_preview();
            }
            UpdatePcbAction::ToggleReplaceFootprints => {
                options.replace = !options.replace;
                if self.update_pcb_dialog.netlist_path.is_none() {
                    self.update_pcb_f8_options = self.update_pcb_dialog.options;
                }
                self.refresh_update_preview();
            }
            UpdatePcbAction::ToggleTransferGroups => {
                options.transfer_groups = !options.transfer_groups;
                if !options.transfer_groups {
                    options.apply_design_block_layouts = false;
                }
                if self.update_pcb_dialog.netlist_path.is_none() {
                    self.update_pcb_f8_options = self.update_pcb_dialog.options;
                }
                self.refresh_update_preview();
            }
            UpdatePcbAction::ToggleApplyDesignBlockLayouts => {
                if options.transfer_groups && self.update_pcb_dialog.netlist_path.is_none() {
                    options.apply_design_block_layouts = !options.apply_design_block_layouts;
                    self.update_pcb_f8_options = self.update_pcb_dialog.options;
                }
            }
            UpdatePcbAction::RunUpdatePcb => match self.update_board(cx) {
                Ok(()) => {
                    self.update_pcb_dialog.is_open = false;
                    self.refocus = true;
                    self.sync();
                }
                Err(why) => {
                    self.refresh_update_preview();
                    self.update_pcb_dialog.status = Some(why);
                }
            },
        }
        cx.notify();
    }

    fn collect_unsaved_schematic_sheets(&self, root: &Path) -> Result<Vec<(PathBuf, String)>, String> {
        let Some(root_dir) = root.parent() else {
            return Ok(Vec::new());
        };
        let canonical_root = std::fs::canonicalize(root_dir).unwrap_or_else(|_| root_dir.to_path_buf());
        let mut out = Vec::new();
        for p in crate::engine::unsaved_files() {
            let is_sch = p
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("kicad_sch"));
            if !is_sch {
                continue;
            }
            let in_project = p.starts_with(root_dir)
                || std::fs::canonicalize(&p)
                    .ok()
                    .is_some_and(|c| c.starts_with(&canonical_root));
            if !in_project {
                continue;
            }
            let text = crate::engine::text_of(&p)
                .map_err(|e| format!("Cannot read unsaved schematic {}: {e}", p.display()))?;
            out.push((p, text));
        }
        Ok(out)
    }

    fn cancel_spice_simulation(&mut self) {
        self.spice_stopped_seq = None;
        self.spice_cancel.cancel();
        self.spice_sim.running = false;
        self.spice_run_seq = self.spice_run_seq.wrapping_add(1);
    }

    fn stop_spice_simulation(&mut self) {
        let stopped_seq = self.spice_run_seq;
        self.cancel_spice_simulation();
        self.spice_stopped_seq = Some(stopped_seq);
    }

    fn handle_spice_action(
        &mut self,
        action: SpiceSimAction,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            SpiceSimAction::Close => {
                self.cancel_spice_simulation();
                self.spice_sim.is_open = false;
                self.refocus = true;
            }
            SpiceSimAction::SetAnalysis(a) => {
                self.spice_sim.set_analysis(a);
                if self.spice_sim.running {
                    self.cancel_spice_simulation();
                }
            }
            SpiceSimAction::EditAnalysis => {
                let res = self.open_sim_analysis();
                self.say(res);
            }
            SpiceSimAction::EditUserSignals => {
                let res = self.open_sim_user_signals();
                self.say(res);
            }
            SpiceSimAction::StartProbe => {
                let res = self.start_sim_probe(cx);
                self.say(res);
            }
            SpiceSimAction::StartTune => {
                let res = self.start_sim_tune(cx);
                self.say(res);
            }
            SpiceSimAction::ToggleTrace(idx) => {
                if let Some(res) = self.spice_sim.result.as_mut() {
                    if let Some(wf) = res.waveforms.get_mut(idx) {
                        wf.visible = !wf.visible;
                    }
                }
            }
            SpiceSimAction::ToggleSmithChart => {
                match self.spice_sim.toggle_smith_chart() {
                    Ok(on) => {
                        self.message = Some(format!(
                            "Simulator Smith chart: {}",
                            if on { "on" } else { "off" }
                        ));
                    }
                    Err(e) => self.say(Err(e)),
                }
            }
            SpiceSimAction::RunSimulation => {
                self.run_spice_simulation(cx);
                return;
            }
            SpiceSimAction::StopSimulation => {
                if self.spice_sim.running {
                    self.stop_spice_simulation();
                    self.message = Some("SPICE simulation stopped.".into());
                }
            }
        }
        cx.notify();
    }

    fn start_sim_probe(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Probe Schematic is available on schematics only.".into());
        }
        if self.spice_sim.running {
            return Err("Stop the running simulation before probing the schematic.".into());
        }
        self.open_simulator(cx);
        self.spice_sim.is_open = false;
        if let Ok(sheet) = self.sheet() {
            sheet.tools.cancel();
            sheet.tools.set_mode(Mode::Select);
            sheet.tools.selection.clear();
        }
        self.begin_wait(origins::Waits::SimProbe);
        self.message = Some(
            "Probe Schematic: click a wire, label, junction, or symbol pin (Esc to return to Simulator)"
                .into(),
        );
        Ok(())
    }

    fn start_sim_tune(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Add Tuned Value is available on schematics only.".into());
        }
        if self.spice_sim.running {
            return Err("Stop the running simulation before adding a tuned value.".into());
        }
        self.open_simulator(cx);
        self.spice_sim.is_open = false;
        if let Ok(sheet) = self.sheet() {
            sheet.tools.cancel();
            sheet.tools.set_mode(Mode::Select);
            sheet.tools.selection.clear();
        }
        self.begin_wait(origins::Waits::SimTune);
        self.message = Some(
            "Add Tuned Value: click a schematic R, C, or L symbol (Esc to return to Simulator)"
                .into(),
        );
        Ok(())
    }

    pub(super) fn aim_sim_probe(&mut self, raw: XY, click: bool) -> Result<(), String> {
        let near = self.sheet()?.probe_reach();
        self.aim_sim_probe_near(raw, near, click)
    }
    /// `near` is how far from an item it still means that item.
    pub(super) fn aim_sim_probe_near(&mut self, raw: XY, max_tol: f64, click: bool) -> Result<(), String> {
        let deck = self.spice_sim.deck.clone();
        let candidate: Option<(u64, Result<String, String>)> = {
            let sheet = self.sheet()?;
            // Match KiCad `SCH_SELECTION_TOOL::GetNode` (`sch_selection_tool.cpp:3317-3336`):
            // search progressively at 0, max/4, max/2, max so the item directly under the cursor
            // wins over a nearby pin.
            let mut found: Option<(u64, Result<String, String>)> = None;
            for tol in [0.0, max_tol * 0.25, max_tol * 0.5, max_tol] {
                let hits = sheet.doc.hits_seen(raw, tol, &sheet.scene)?;
                let mut power_pin_fallback: Option<(u64, Result<String, String>)> = None;
                // 1. Prefer non-power symbol pins for current probes (`sch_editor_control.cpp:935-987`).
                for &id in &hits {
                    let kind = sheet.doc.kind(id).map(|k| k.0).unwrap_or_default();
                    if kind != "pin" {
                        continue;
                    }
                    let owner = sheet.doc.owner(id).unwrap_or(id);
                    if !sheet.doc.kind(owner).is_ok_and(|k| k.0 == "symbol") {
                        continue;
                    }
                    let props = sheet.doc.properties(owner).unwrap_or_default();
                    let field = |key: &str| props.iter().find(|(k, _, _)| k == key)
                        .map(|(_, value, _)| value.as_str()).unwrap_or_default();
                    let refdes = field("Reference");
                    if refdes.trim().starts_with('#') {
                        // Power-symbol pin: keep as voltage fallback after checking ordinary pins & nets.
                        if power_pin_fallback.is_none()
                            && let Some(net_name) =
                                sheet.doc.class_net(id).ok().flatten().filter(|s| !s.is_empty())
                        {
                            power_pin_fallback = Some((
                                owner,
                                schematic_dialogs::format_spice_voltage_probe(&net_name),
                            ));
                        }
                        continue;
                    }
                    found = Some((
                        owner,
                        schematic_dialogs::current_probe_for_pin(
                            &deck, refdes, &sheet.doc.pin_name(id).unwrap_or_default(), field("Sim.Pins"),
                        ),
                    ));
                    break;
                }
                // 2. Scalar voltage probe items (skipping bus items).
                if found.is_none() {
                    for &id in &hits {
                        let kind = sheet.doc.kind(id).map(|k| k.0).unwrap_or_default();
                        if !matches!(
                            kind.as_str(),
                            "wire"
                                | "junction"
                                | "label"
                                | "global_label"
                                | "hierarchical_label"
                                | "sheet_pin"
                        ) {
                            continue;
                        }
                        if matches!(
                            sheet.doc.bus_alias_item(id).ok().flatten(),
                            Some(crate::engine::BusAliasItem::Bus)
                        ) {
                            continue;
                        }
                        let net = sheet
                            .doc
                            .class_net(id)
                            .ok()
                            .flatten()
                            .filter(|s| !s.is_empty())
                            .or_else(|| {
                                sheet
                                    .doc
                                    .properties(id)
                                    .ok()
                                    .and_then(|props| {
                                        props
                                            .into_iter()
                                            .find(|(k, _, _)| k == "Net")
                                            .map(|(_, v, _)| v)
                                    })
                                    .filter(|s| !s.is_empty())
                            });
                        if let Some(net_name) = net {
                            found = Some((
                                id,
                                schematic_dialogs::format_spice_voltage_probe(&net_name),
                            ));
                            break;
                        }
                    }
                }
                // 3. Standalone power-symbol pin voltage fallback (`#PWR` on +3V3 / GND).
                if found.is_none() {
                    found = power_pin_fallback;
                }
                if found.is_some() {
                    break;
                }
            }
            sheet.bright.clear();
            if let Some((hl, _)) = &found {
                sheet.bright.push(*hl);
            }
            found
        };
        if !click {
            return Ok(());
        }
        let Some((_, sig_res)) = candidate else {
            self.message = Some(
                "No wire, label, junction, or symbol pin at cursor (Esc to return to Simulator)"
                    .into(),
            );
            return Ok(());
        };
        let sig = sig_res?;
        let added = self.spice_sim.add_probe_signal(&sig)?;
        self.message = Some(if added {
            format!("Added probe {sig} (click another, or Esc to return to Simulator)")
        } else {
            format!("Probe {sig} already active (Esc to return to Simulator)")
        });
        Ok(())
    }

    pub(super) fn aim_sim_tune(&mut self, raw: XY, click: bool) -> Result<(), String> {
        let candidate: Option<(u64, String, String)> = {
            let sheet = self.sheet()?;
            let tol = 8.0 / sheet.view.px_per_mm();
            let hits = sheet.doc.hits_seen(raw, tol, &sheet.scene)?;
            let mut found: Option<(u64, String, String)> = None;
            for &id in &hits {
                let owner = if crate::engine::is_piece(id) {
                    sheet.doc.owner(id).unwrap_or(id)
                } else {
                    id
                };
                if sheet.doc.kind(owner).is_ok_and(|k| k.0 == "symbol") {
                    let props = sheet.doc.properties_now(owner, false).unwrap_or_default();
                    let refdes = props
                        .iter()
                        .find(|(k, _, _)| k == "Reference")
                        .map(|(_, v, _)| v.clone())
                        .unwrap_or_default();
                    let value = props
                        .iter()
                        .find(|(k, _, _)| k == "Value")
                        .map(|(_, v, _)| v.clone())
                        .unwrap_or_default();
                    found = Some((owner, refdes, value));
                    break;
                }
            }
            sheet.bright.clear();
            if let Some((hl, _, _)) = &found {
                sheet.bright.push(*hl);
            }
            found
        };
        if !click {
            return Ok(());
        }
        let Some((_, refdes, value)) = candidate else {
            self.message = Some(
                "No schematic symbol at cursor (Esc to return to Simulator)".into(),
            );
            return Ok(());
        };
        let added = self.spice_sim.add_tuner_for_symbol(&refdes, &value)?;
        self.message = Some(if added {
            format!("Added tuner for {refdes} ({value}) (click another, or Esc to return to Simulator)")
        } else {
            format!("{refdes} is already in the tuner (Esc to return to Simulator)")
        });
        Ok(())
    }

    fn run_spice_simulation(&mut self, cx: &mut Context<Self>) {
        self.cancel_spice_simulation();
        let Some(root) = self.schematic_root_path() else {
            self.spice_sim.set_load_error(
                None,
                "Open a schematic first to run SPICE simulation.".into(),
            );
            cx.notify();
            return;
        };
        if self.spice_sim.switch_root(Some(root.clone())) {
            self.op_result_meta = None;
        }
        let unsaved = match self.take_in_sheets().and_then(|()| self.collect_unsaved_schematic_sheets(&root)) {
            Ok(sheets) => sheets,
            Err(err) => {
                self.spice_sim.set_load_error(Some(root), err);
                cx.notify();
                return;
            }
        };
        let cli = find_blood_cli();
        let mode_override = self.spice_sim.analysis_overridden.then_some(self.spice_sim.analysis);
        let fallback_analysis = self.spice_sim.analysis;
        let tuner_overrides = self.spice_sim.tuner_overrides();
        let custom_probes = self.spice_sim.run_probes();
        let pending_current_probes = self.spice_sim.pending_current_probes();
        let user_defined_signals = self.spice_sim.user_defined_signals.clone();
        let workbook_directive = self.spice_sim.workbook_directive.clone();
        let workbook_extra_directives = self.spice_sim.workbook_extra_directives.clone();
        let seq = self.spice_run_seq;
        let cancel = SpiceCancel::new();
        let cancel_bg = cancel.clone();
        self.spice_cancel.set(cancel);
        let run_rev = self.sheets.get(&EditorMode::Schematic).map(|s| s.doc.revision());
        self.spice_sim.source_schematic = Some(root.clone());
        self.op_result_meta = None;
        self.spice_sim.running = true;
        self.spice_sim.error = None;

        let work = cx.background_executor().spawn(async move {
            let raw_deck = schematic_dialogs::export_schematic_spice_deck(
                &root,
                &unsaved,
                cli.as_deref(),
            )?;
            let (final_analysis, deck) = schematic_dialogs::prepare_run_deck(
                &raw_deck,
                mode_override,
                fallback_analysis,
                workbook_directive.as_deref(),
                &workbook_extra_directives,
            );
            let run_deck = schematic_dialogs::apply_tuner_and_probes_with_pending(
                &deck,
                final_analysis,
                &tuner_overrides,
                &custom_probes,
                &user_defined_signals,
                &pending_current_probes,
            );
            let compat = schematic_dialogs::NgspiceCompatMode::from_project_path(
                &root.with_extension("kicad_pro"),
            );
            let run_outcome = schematic_dialogs::run_ngspice_cancellable_with_compat(
                &run_deck,
                root.parent(),
                compat,
                Some(&cancel_bg),
            );
            Ok::<_, String>((root, final_analysis, raw_deck, deck, run_outcome))
        });
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.spice_run_seq != seq {
                    if this.spice_stopped_seq == Some(seq) {
                        this.spice_stopped_seq = None;
                        if let Ok((root, _, _, _, run_outcome)) = outcome
                            && this.spice_sim.source_schematic.as_ref() == Some(&root)
                        {
                            this.spice_sim.last_log = run_outcome.combined_log;
                            cx.notify();
                        }
                    }
                    return;
                }
                this.spice_cancel.clear();
                match outcome {
                    Ok((root, final_analysis, raw_deck, deck, run_outcome)) => {
                        this.op_result_meta = (final_analysis
                            == schematic_dialogs::SpiceAnalysis::OperatingPoint
                            && run_outcome.result.is_ok())
                        .then(|| (root.clone(), run_rev));
                        this.spice_sim.source_schematic = Some(root);
                        this.spice_sim.analysis = final_analysis;
                        this.spice_sim.raw_deck = raw_deck;
                        this.spice_sim.deck = deck;
                        this.spice_sim.set_run_outcome(run_outcome);
                    }
                    Err(err) => {
                        this.spice_sim.set_load_error(
                            this.spice_sim.source_schematic.clone(),
                            err,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// The primary file addresses the project. Other roots address only their own subtree.
fn sheet_document_matches(tree: &schematic_hierarchy::HierarchyTree, node: &schematic_hierarchy::SheetNode, name: &str) -> bool {
    let matches_file = |file: &Path| file == Path::new(name) || file.file_name().is_some_and(|f| f == name);
    matches!(name, "sch" | "schematic") || matches_file(&tree.root_file) || matches_file(&node.file)
        || tree.breadcrumbs(&node.instance_path).first().is_some_and(|root| root.depth == 0 && matches_file(&root.file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{Item, Shape};
    // gpui exports a `test` macro of its own.
    use core::prelude::v1::test;

    #[test]
    fn a_host_draws_the_bars_only_where_it_is_asked_to() {
        use crate::nng::chrome::Chrome;
        let all = Bars { tabs: true, top: true, crumbs: true, rail: true, panels: true, status: true };
        let none = Bars { tabs: false, top: false, crumbs: false, rail: false, panels: false, status: false };
        assert_eq!(ChromeMode::default(), ChromeMode::Standalone);
        assert_eq!(Bars::of(ChromeMode::default(), false, Chrome::default()), all);
        assert_eq!(Bars::of(ChromeMode::Host, false, Chrome::default()), none);
        // The editor's own further windows have no host around them.
        assert_eq!(Bars::of(ChromeMode::Host, true, Chrome::default()), all);
        // What is hidden over the socket stays so, and is not the same as having a host.
        let asked = Chrome { top_toolbar: false, status_bar: false, ..Chrome::default() };
        assert_eq!(Bars::of(ChromeMode::Standalone, false, asked), Bars { top: false, status: false, ..all });
        assert_eq!(Bars::of(ChromeMode::Host, false, asked), none);
    }

    #[test]
    fn a_kept_pane_stays_on_its_page_and_tells_what_was_wanted() {
        use EditorMode::{Pcb, Schematic, Viewer3D};
        assert_eq!(page_for(None, Schematic), (Schematic, None));
        assert_eq!(page_for(Some(Pcb), Pcb), (Pcb, None));
        assert_eq!(page_for(Some(Pcb), Schematic), (Pcb, Some(Schematic)));
        assert_eq!(page_for(Some(Schematic), Viewer3D), (Schematic, Some(Viewer3D)));
    }

    #[test]
    fn a_new_name_gets_the_ending_of_the_document() {
        let named = |new: &str| with_ending_of(new.into(), Path::new("/a/old.kicad_pcb"));
        assert_eq!(named("/a/new"), Path::new("/a/new.kicad_pcb"));
        assert_eq!(named("/a/rev1.2"), Path::new("/a/rev1.2.kicad_pcb"));
        assert_eq!(named("new.kicad_pcb"), Path::new("new.kicad_pcb"));
    }

    #[test]
    #[ignore = "KICAD_TEST_FILE pointing to KiCad issue23403.kicad_sch"]
    fn separate_project_roots_scope_ipc_documents() {
        let file = std::env::var_os("KICAD_TEST_FILE").unwrap();
        let tree = schematic_hierarchy::HierarchyTree::from_root(Path::new(&file)).unwrap();
        let second = tree.nodes.iter().find(|n| n.depth == 0 && n.instance_path != "/").unwrap();
        let child = tree.children_of(&second.instance_path)[0];
        let first_copy = tree.children_of("/")[0];
        assert_eq!(child.file, first_copy.file);
        let name = second.file.file_name().unwrap().to_str().unwrap();
        for doc in [name, second.file.to_str().unwrap()] {
            assert!(sheet_document_matches(&tree, child, doc));
            assert!(!sheet_document_matches(&tree, first_copy, doc));
        }
        for doc in ["sch", "schematic", tree.root_file.to_str().unwrap(), child.file.to_str().unwrap()] {
            assert!(sheet_document_matches(&tree, child, doc));
        }
        assert!(!sheet_document_matches(&tree, child, "unrelated.kicad_sch"));
    }

    #[test]
    fn the_free_end_on_the_grid_point_comes_first() {
        let end = |x: f64| crate::engine::LooseEnd { owner: 1, at: [x, 10.], starts: Starts::Wire };
        // Zoomed out both ends of a short wire are within reach.
        for mut ends in [[end(10.), end(11.)], [end(11.), end(10.)]] {
            nearest_first(&mut ends, [11., 10.], [11., 10.]);
            assert_eq!(ends[0], end(11.));
            // Neither is on the grid: the nearer one.
            nearest_first(&mut ends, [10.4, 10.], [10.5, 10.]);
            assert_eq!(ends[0], end(10.));
            nearest_first(&mut ends, [10.4, 10.], [11., 10.]);
            assert_eq!(ends[0], end(11.));
        }
    }
    #[test]
    fn routing_guide_and_toggle_follow_the_same_nearest_endpoint() {
        use crate::engine::RouteTarget;
        let back = RouteTarget { at: [6., 0.], layers: 4, hole_layers: 0 };
        let inner = RouteTarget { at: [0., 2.], layers: 16, hole_layers: 0 };
        let mut aim: RouteAim = (1, "N".into(), [0.; 2], vec![back, inner]);
        assert_eq!(nearest_target(&aim, [5., 0.]), Some(back));
        assert_eq!(nearest_target(&aim, [0., 1.]), Some(inner));
        let through = RouteTarget { at: [6., -0.], layers: 85, hole_layers: 85 };
        let blind = RouteTarget { layers: 68, hole_layers: 68, ..back };
        aim.3.extend([blind, through]);
        for _ in 0..2 {
            assert_eq!(nearest_target(&aim, [6., 0.]), Some(through));
            assert_eq!(nearest_target(&aim, [3., 1.]), Some(inner));
            aim.3.reverse();
        }
        aim.3.clear();
        assert_eq!(nearest_target(&aim, [0.; 2]), None);
    }

    #[test]
    fn via_keys_are_those_of_kicad() {
        let on = |key, cmd, shift, alt| keymap::command(Kind::Pcb, key, cmd, shift, alt);
        assert_eq!(on("v", false, true, true), Some(Command::BlindVia));
        for (key, shift) in [("<", false), ("<", true), (",", true)] {
            assert_eq!(on(key, false, shift, false), Some(Command::ViaTo(ViaSort::Through)));
            assert_eq!(on(key, false, shift, true), Some(Command::ViaTo(ViaSort::Blind)));
        }
    }
    #[test]
    fn arc_keys_are_those_of_kicad() {
        for kind in [Kind::Schematic, Kind::Pcb] {
            assert_eq!(keymap::command(kind, "/", false, false, false), Some(Command::Posture));
            assert_eq!(keymap::command(kind, "/", false, false, true), Some(Command::DrawArcs(None)));
        }
    }
    #[test]
    fn every_palette_command_is_wired() {
        for command in ui::default_commands() {
            let entry = palette(&command.id);
            assert!(entry.is_some(), "{} does nothing", command.id);
            // A page's key must open that page.
            if let Some(key) = command.shortcut.strip_prefix("Alt+").filter(|_| {
                !command.id.starts_with("via.")
                    && !command.id.starts_with("edit.")
                    // Only while the tool that draws tracks is in hand.
                    && !command.id.starts_with("route.corners")
                    && command.id != "tool.arc_next"
                    // Alt+R on a Mac, where Ctrl+R is another key.
                    && command.id != "tool.rotate_freely"
                    && command.id != "view.toggle_net_highlight"
            }) {
                let (Some(Entry::Act(UiAction::SwitchMode(mode))) | Some(Entry::Run(Command::Page(mode)))) = entry else {
                    panic!("{} is not a page", command.id)
                };
                assert_eq!(keymap::command(Kind::Pcb, key, false, false, true), Some(Command::Page(mode)));
            }
        }
        for command in ui::default_commands().iter().filter(|c| c.id.starts_with("route.corners")) {
            let parts: Vec<&str> = command.shortcut.split('+').collect();
            let (key, held) = parts.split_last().unwrap();
            let found = corner_modes::while_routing(&key.to_lowercase(), held.contains(&"Ctrl"), held.contains(&"Shift"), held.contains(&"Alt"));
            assert!(matches!((palette(&command.id), found), (Some(Entry::Run(a)), Some(b)) if a == b), "{}", command.id);
        }
        assert_eq!(keymap::command(Kind::Pcb, "`", false, false, true), Some(Command::ToggleNetHighlight));
        assert_eq!(keymap::command(Kind::Pcb, "~", false, false, false), Some(Command::ClearHighlight));
    }

    #[test]
    fn a_tool_names_the_key_that_starts_it() {
        for (mode, kind) in [(EditorMode::Pcb, Kind::Pcb), (EditorMode::Schematic, Kind::Schematic)] {
            for &tool in ToolKind::tools_for_mode(mode) {
                let keys = tool.hotkey(mode);
                let key = keys.rsplit('+').next().unwrap().to_lowercase();
                let key = match key.as_str() { "esc" => "escape", "del" => "delete", k => k };
                let command = keymap::command(kind, key, keys.contains("Ctrl+"), keys.contains("Shift+"), false);
                assert_eq!(command, Some(tool_command(tool)), "{tool:?} in {mode:?}");
            }
        }
    }

    #[test]
    fn a_net_that_is_not_there_can_be_made() {
        let of = |ask: Ask, value: &str, typed| Prompt { ask, value: value.into(), choices: ["GND", "GNDA", "/A{slash}B"].map(String::from).to_vec(), typed, at: None };
        let net = || Ask::Property { id: 1, fields: vec![("Net".into(), "GND".into(), )], index: 0 };
        // The nets there are come first, and only what none of them is called is new.
        let mut p = of(net(), "gn", true);
        assert_eq!((p.new_net(), p.answer().as_str(), p.makes_net()), (Some("gn"), "GND", false));
        p.step(-1);
        assert_eq!((p.answer().as_str(), p.makes_net()), ("gn", true));
        p.step(1);
        assert_eq!((p.answer().as_str(), p.makes_net()), ("GND", false));
        for (value, typed) in [("GND", true), ("/A/B", true), ("", true), ("GND", false), ("other", false)] {
            assert!(of(net(), value, typed).new_net().is_none(), "{value}");
        }
        let p = of(net(), " VBAT ", true);
        assert_eq!((p.answer().as_str(), p.makes_net()), ("VBAT", true));
        assert!(of(Ask::Option(Opt::Net), "VBAT", true).makes_net());
        // The routing plan only takes what is on the board.
        assert!(of(Ask::PlanNet { layer: String::new(), outline: vec![] }, "VBAT", true).new_net().is_none());
        let width = Ask::Property { id: 1, fields: vec![("Width".into(), "0.2".into())], index: 0 };
        assert!(of(width, "0.3", true).new_net().is_none());
    }
    #[test]
    fn a_choice_is_narrowed_by_typing_and_can_be_emptied() {
        let choices = ["GND", "GNDA", "VCC"].map(String::from).to_vec();
        let mut p = Prompt { ask: Ask::Option(Opt::Net), value: "VCC".into(), choices, typed: false, at: None };
        assert_eq!((p.matches().len(), p.answer().as_str()), (3, "VCC"));
        p.step(1);
        assert_eq!(p.answer(), "GND");
        (p.value, p.typed, p.at) = ("gnda".into(), true, None);
        assert_eq!(p.answer(), "GNDA");
        p.value = "GND".into();
        assert_eq!(p.answer(), "GND");
        p.value = String::new();
        assert_eq!(p.answer(), "");
        // A slash of the net's own name is typed as it is read. The answer is the net as the file has it.
        let choices = ["/VPP{slash}MCLR", "/VPP{slash}MCLR2", "GND"].map(String::from).to_vec();
        let mut p = Prompt { ask: Ask::Option(Opt::Net), value: "/VPP{slash}MCLR".into(), choices, typed: false, at: None };
        assert_eq!((p.said(&p.value), p.answer()), ("/VPP/MCLR".into(), "/VPP{slash}MCLR".into()));
        for typed in ["vpp/mclr", "/VPP/MCLR", "/VPP{slash}MCLR"] {
            (p.value, p.typed, p.at) = (typed.into(), true, None);
            assert_eq!((p.matches().len(), p.answer().as_str()), (2, "/VPP{slash}MCLR"), "{typed}");
        }
        // 0.1 is not the beginning of 0.15.
        let choices = ["0.15 mm", "0.2 mm"].map(String::from).to_vec();
        let mut p = Prompt { ask: Ask::Option(Opt::TrackWidth), value: "0.1".into(), choices, typed: true, at: None };
        assert_eq!(p.answer(), "0.1");
        p.step(1);
        assert_eq!(p.answer(), "0.15 mm");
    }

    #[test]
    fn a_box_takes_pins_by_their_line_and_symbols_by_their_body() {
        let item = |layer, shape| Item { id: 1, layer, color: 0, shape };
        let text = |x: f64| Shape::Strokes(vec![vec![[x, 0.], [x + 1., 0.]]].into(), 0.1, 1., "P".into());
        // A body from 0 to 4, its pin from 4 to 6 with the name in the body, and a field above it.
        let mut scene = Scene::new(vec![item(0, Shape::Rect([2., 0.], [4., 4.], 0., 0.)), item(1, Shape::Line([4., 0.], [6., 0.], 0.)), item(2, text(2.)), item(3, Shape::Line([0., -9.], [4., -9.], 0.))]);
        let field = 3 << 50;
        assert!(is_sheet_field(field));
        scene.pieces = vec![(1, 7), (2, 7), (3, field)].into();
        let mut all = |area, touching| within(&scene, area, touching, true, &mut |_| true);
        assert_eq!(all([3.5, -1., 7., 1.], false), [7], "wholly around the line");
        assert_eq!(all([5., -1., 7., 1.], false), [0u64; 0]);
        assert_eq!(all([5., -1., 7., 1.], true), [7]);
        assert_eq!(all([-1., -3., 5., 3.], false), [1], "the body alone, without pin and field");
        assert_eq!(all([-1., -3., 7., 3.], false), [1], "a pin only when there is nothing else");
        assert_eq!(all([-1., -10., 7., -8.], true), [field], "a field is not its symbol");
        assert_eq!(all([-1., -10., 7., 3.], false), [1], "and goes with it");
        assert_eq!(all([5., -10., 7., 3.], true), [7]);
        assert_eq!(all([3.5, -10., 7., -8.], true), [field]);
    }

    #[test]
    fn a_box_takes_pads_when_there_is_nothing_else() {
        let pad = |id, x| Item { id, layer: 0, color: 0, shape: Shape::Circle([x, 0.], 1., 0.) };
        let mut scene = Scene::new(vec![pad(1, 0.), pad(1, 10.), pad(2, 20.)]);
        let [a, b] = [0, 1].map(|n| 5 << 49 | n);
        assert!(is_pad(a) && !is_sheet_field(a) && !is_pad(3 << 50));
        scene.pieces = vec![(0, a), (1, b)].into();
        let all = |area, touching, but: u64| within(&scene, area, touching, false, &mut |id| id != but);
        assert_eq!(all([-2., -2., 5., 2.], false, 0), [a]);
        assert_eq!(all([-2., -2., 5., 2.], true, 0), [1], "touched, the part itself is taken");
        assert_eq!(all([-2., -2., 12., 2.], false, 0), [1]);
        assert_eq!(all([-2., -2., 12., 2.], true, 1), [a, b], "without footprints in the filter");
        assert_eq!(all([8., -2., 22., 2.], false, 0), [2], "something else comes first");
    }

    #[test]
    fn a_part_is_inside_only_when_all_of_it_is_and_hidden_layers_do_not_count() {
        let pad = |id, layer, x| Item { id, layer, color: 0, shape: Shape::Circle([x, 0.], 1., 0.) };
        let mut scene = Scene::new(vec![pad(1, 0, 0.), pad(1, 0, 10.), pad(2, 1, 0.)]);
        let left = [-2., -2., 5., 2.];
        assert_eq!(within(&scene, left, false, false, &mut |_| true), [2]);
        assert_eq!(within(&scene, left, true, false, &mut |_| true), [1, 2]);
        scene.hidden.insert(1);
        assert_eq!(within(&scene, left, true, false, &mut |_| true), [1]);
    }

    #[test]
    fn gerbers_include_inner_copper_and_leave_out_drawings() {
        let layers = [("F.Cu", true), ("In1.Cu", true), ("B.Cu", true), ("F.Paste", false), ("F.Fab", false)];
        let all = layers.into_iter().chain([("Edge.Cuts", false), ("User.1", false)]);
        assert_eq!(fabrication_layers(all), "F.Cu,In1.Cu,B.Cu,F.Paste,Edge.Cuts");
    }

    #[test]
    fn ipc_edits_have_a_stable_wire_form() {
        let edit: Edit = serde_json::from_value(json!({ "op": "move", "ids": [7], "delta": [1.0, 0.0] })).unwrap();
        assert_eq!(edit, Edit::Move { ids: vec![7], delta: [1., 0.] });
        let label = json!({ "op": "label", "at": [0.0, 0.0], "text": "VCC", "kind": "global" });
        assert!(matches!(serde_json::from_value(label).unwrap(), Edit::Label { kind: LabelKind::Global, .. }));
    }

    #[test]
    fn hyperlynx_and_gencad_files_are_not_told_the_folder_of_their_board() {
        let path = std::env::temp_dir().join("some one").join("b.kicad_pcb");
        let told = |format| {
            let mut cmd = std::process::Command::new("cli");
            name_board(&mut cmd, format, &path);
            (cmd.get_args().map(PathBuf::from).collect::<Vec<_>>(), cmd.get_current_dir().map(Path::to_path_buf))
        };
        for format in [ui::ExportFormat::Hyperlynx, ui::ExportFormat::GenCad] {
            assert_eq!(told(format), (vec!["b.kicad_pcb".into()], path.parent().map(Path::to_path_buf)));
        }
        assert_eq!(told(ui::ExportFormat::Step3d), (vec![path.clone()], None));
    }

    #[test]
    fn filter_ime_text_drops_control_chars_and_preserves_unicode() {
        assert_eq!(filter_ime_text("R\r\n10\tμΩ\x1b\x08"), "R10μΩ");
        assert_eq!(filter_ime_text("\r\n\x08"), "");
        assert_eq!(filter_ime_text("STM32F4"), "STM32F4");
        // Verify UTF-16 code unit counts for BMP CJK and non-BMP surrogate pairs.
        assert_eq!("抵抗".encode_utf16().count(), 2);
        assert_eq!("𐐷".encode_utf16().count(), 2);
    }

    #[test]
    fn export_cli_extra_args_passes_required_layers_and_subst_models() {
        let layers = "F.Cu,B.Cu,Edge.Cuts";
        assert_eq!(export_cli_extra_args("pcb", "gerbers", layers), vec!["--layers", layers]);
        assert_eq!(
            export_cli_extra_args("pcb", "pdf", layers),
            vec!["--mode-multipage", "--layers", layers]
        );
        assert_eq!(
            export_cli_extra_args("pcb", "svg", layers),
            vec!["--mode-single", "--layers", layers]
        );
        assert_eq!(
            export_cli_extra_args("pcb", "dxf", layers),
            vec!["--mode-single", "--layers", layers]
        );
        assert_eq!(export_cli_extra_args("pcb", "step", layers), vec!["--subst-models"]);
        assert_eq!(export_cli_extra_args("pcb", "brep", layers), vec!["--subst-models"]);
        assert_eq!(export_cli_extra_args("pcb", "odb", layers), vec!["--compression", "zip"]);
        assert_eq!(
            export_output_target(ui::ExportFormat::Odb, "pcb", "demo", Path::new("/out")),
            ("odb", PathBuf::from("/out/demo-odb.zip"), false)
        );
        assert_eq!(export_format("odb"), Some(ui::ExportFormat::Odb));
        assert_eq!(export_format("odb++"), Some(ui::ExportFormat::Odb));
        assert!(export_stderr_warnings("  \n\t\n").is_empty());
        let warnings = export_stderr_warnings(
            "warning: 10 3D models skipped; component heights may be missing\n\
             warning: 10 3D models skipped; component heights may be missing\n\
             Warning: fallback font used\n",
        );
        assert_eq!(
            warnings,
            vec![
                "10 3D models skipped; component heights may be missing",
                "fallback font used",
            ]
        );
        assert_eq!(
            format_export_status(Path::new("/out/demo-odb.zip"), &[]),
            "Wrote /out/demo-odb.zip"
        );
        assert_eq!(
            format_export_status(Path::new("/out/demo-odb.zip"), &warnings[..1]),
            "Wrote /out/demo-odb.zip (warning: 10 3D models skipped; component heights may be missing)"
        );
        for verb in ["drill", "bom", "pos", "ipc2581", "ipcd356", "gencad", "vrml", "glb"] {
            assert!(
                export_cli_extra_args("pcb", verb, layers).is_empty(),
                "unexpected extra args for pcb {verb}"
            );
        }
        for verb in ["pdf", "svg", "dxf", "bom"] {
            assert!(
                export_cli_extra_args("sch", verb, layers).is_empty(),
                "unexpected extra args for sch {verb}"
            );
        }
    }

    #[test]
    fn export_targets_avoid_collisions_and_require_fresh_directory_files() {
        let out_dir = Path::new("/tmp/project/mfg/docs");
        let (_, bom_out, bom_dir) = export_output_target(ui::ExportFormat::BomCsv, "pcb", "amp", out_dir);
        let (_, pos_out, pos_dir) = export_output_target(ui::ExportFormat::PositionCpl, "pcb", "amp", out_dir);
        assert!(!bom_dir && !pos_dir);
        assert_ne!(bom_out, pos_out, "BOM and POS must not overwrite each other");
        assert!(bom_out.ends_with("amp.csv"));
        assert!(pos_out.ends_with("amp.pos"));

        let (_, pcb_pdf, _) = export_output_target(ui::ExportFormat::Pdf, "pcb", "amp", out_dir);
        let (_, sch_pdf, _) = export_output_target(ui::ExportFormat::Pdf, "sch", "amp", out_dir);
        assert_ne!(pcb_pdf, sch_pdf, "PCB and Schematic PDFs must not collide");
        assert!(pcb_pdf.ends_with("amp.pcb.pdf"));
        assert!(sch_pdf.ends_with("amp.pdf"));

        let (_, pcb_svg, pcb_svg_dir) = export_output_target(ui::ExportFormat::Svg, "pcb", "amp", out_dir);
        let (_, sch_svg, sch_svg_dir) = export_output_target(ui::ExportFormat::Svg, "sch", "amp", out_dir);
        assert!(!pcb_svg_dir && sch_svg_dir);
        assert!(pcb_svg.ends_with("amp.pcb.svg"));
        assert_eq!(sch_svg, out_dir);

        let (_, pcb_dxf, pcb_dxf_dir) = export_output_target(ui::ExportFormat::Dxf, "pcb", "amp", out_dir);
        let (_, sch_dxf, sch_dxf_dir) = export_output_target(ui::ExportFormat::Dxf, "sch", "amp", out_dir);
        assert!(!pcb_dxf_dir && sch_dxf_dir);
        assert!(pcb_dxf.ends_with("amp.pcb.dxf"));
        assert_ne!(pcb_dxf, out_dir.join("amp-pcb.dxf"), "must not collide with child sheet named pcb");
        assert_eq!(sch_dxf, out_dir);

        let (v_stl, p_stl, d_stl) = export_output_target(ui::ExportFormat::Stl, "pcb", "amp", out_dir);
        let (v_ply, p_ply, d_ply) = export_output_target(ui::ExportFormat::Ply, "pcb", "amp", out_dir);
        let (v_xao, p_xao, d_xao) = export_output_target(ui::ExportFormat::Xao, "pcb", "amp", out_dir);
        let (v_idf, p_idf, d_idf) = export_output_target(ui::ExportFormat::Idf, "pcb", "amp", out_dir);
        let (v_stats, p_stats, d_stats) = export_output_target(ui::ExportFormat::Stats, "pcb", "amp", out_dir);
        let (v_stackup, p_stackup, d_stackup) = export_output_target(ui::ExportFormat::Stackup, "pcb", "amp", out_dir);
        let (v_net, p_net, d_net) = export_output_target(ui::ExportFormat::SchNetlist, "sch", "amp", out_dir);
        assert!(!d_stl && !d_ply && !d_xao && !d_idf && !d_stats && !d_stackup && !d_net);
        assert_eq!((v_stl, p_stl.file_name().unwrap().to_str().unwrap()), ("stl", "amp.stl"));
        assert_eq!((v_ply, p_ply.file_name().unwrap().to_str().unwrap()), ("ply", "amp.ply"));
        assert_eq!((v_xao, p_xao.file_name().unwrap().to_str().unwrap()), ("xao", "amp.xao"));
        assert_eq!((v_idf, p_idf.file_name().unwrap().to_str().unwrap()), ("idf", "amp.emn"));
        assert_eq!((v_stats, p_stats.file_name().unwrap().to_str().unwrap()), ("stats", "amp.stats.json"));
        assert_eq!((v_stackup, p_stackup.file_name().unwrap().to_str().unwrap()), ("stackup", "amp.stackup.csv"));
        assert_eq!((v_net, p_net.file_name().unwrap().to_str().unwrap()), ("netlist", "amp.net"));
        for verb in ["stl", "ply", "xao"] {
            assert_eq!(export_cli_extra_args("pcb", verb, "F.Cu"), vec!["--subst-models"]);
        }
        assert_eq!(export_cli_extra_args("pcb", "stats", "F.Cu"), vec!["--format", "json"]);
        assert_eq!(export_cli_extra_args("pcb", "stackup", "F.Cu"), vec!["--format", "csv"]);
        assert_eq!(export_cli_extra_args("sch", "netlist", "F.Cu"), vec!["--format", "kicadsexpr"]);
        assert_eq!(export_format("stl"), Some(ui::ExportFormat::Stl));
        assert_eq!(export_format("ply"), Some(ui::ExportFormat::Ply));
        assert_eq!(export_format("xao"), Some(ui::ExportFormat::Xao));
        assert_eq!(export_format("idf"), Some(ui::ExportFormat::Idf));
        assert_eq!(export_format("stats"), Some(ui::ExportFormat::Stats));
        assert_eq!(export_format("stackup"), Some(ui::ExportFormat::Stackup));
        assert_eq!(export_format("netlist"), Some(ui::ExportFormat::SchNetlist));

        let sch_dir = tempfile::Builder::new().prefix("kb-sch-dirty-").tempdir().unwrap();
        let root_sch = sch_dir.path().join("root.kicad_sch");
        let sub_sch = sch_dir.path().join("sub.kicad_sch");
        let leaf_sch = sch_dir.path().join("leaf.kicad_sch");
        let other_sch = sch_dir.path().join("other.kicad_sch");
        std::fs::write(
            &root_sch,
            "(kicad_sch (version 20250114) (sheet (at 0 0) (size 10 10) (uuid \"11111111-1111-1111-1111-111111111111\") (property \"Sheetname\" \"Sub\" (at 0 0 0)) (property \"Sheetfile\" \"sub.kicad_sch\" (at 0 0 0))))\n",
        )
        .unwrap();
        std::fs::write(
            &sub_sch,
            "(kicad_sch (version 20250114) (sheet (at 0 0) (size 10 10) (uuid \"22222222-2222-2222-2222-222222222222\") (property \"Sheetname\" \"Leaf\" (at 0 0 0)) (property \"Sheetfile\" \"leaf.kicad_sch\" (at 0 0 0))))\n",
        )
        .unwrap();
        std::fs::write(&leaf_sch, "(kicad_sch (version 20250114))\n").unwrap();
        std::fs::write(&other_sch, "(kicad_sch (version 20250114))\n").unwrap();

        // What is on disk counts, not what the tree on screen was made from.
        let targets = sheets_now_in(&root_sch, None, &[]).0;
        assert_eq!(targets.len(), 3);
        assert_eq!(sheets_now_in(&root_sch, None, &[root_sch.clone()]).0, targets);
        assert_eq!(sheets_now_in(&root_sch, None, &[other_sch.clone()]).0, targets);
        // Only a real sheet is one more, be its file there or not. So is another top sheet.
        let several = |text: &str| sheets_now_in(&root_sch, Some((&root_sch, text)), &[]).1;
        assert!(!several(r#"(kicad_sch (text "Sheetfile" (at 0 0 0)) (symbol (property "Sheetfile" "Other.kicad_sch")) (sheet_instances (path "/")))"#));
        assert!(several(r#"(kicad_sch (sheet (property "Sheetfile" "gone.kicad_sch")))"#));
        let project = root_sch.with_extension("kicad_pro");
        std::fs::write(&project, r#"{"meta": {"version": 3}, "schematic": {"top_level_sheets": [{"filename": "root.kicad_sch", "uuid": "a"}, {"filename": "gone.kicad_sch", "uuid": "b"}]}}"#).unwrap();
        assert!(several("(kicad_sch)"));
        std::fs::remove_file(&project).unwrap();
        // A root that is gone or broken is told by its path.
        assert!(schematic_text(&root_sch).is_ok());
        let gone = sch_dir.path().join("gone.kicad_sch");
        assert!(schematic_text(&gone).unwrap_err().contains("gone.kicad_sch"));
        for wrong in ["(kicad_sch", "()", "(kicad_pcb)"] {
            std::fs::write(&gone, wrong).unwrap();
            assert!(schematic_text(&gone).unwrap_err().contains("gone.kicad_sch"), "{wrong}");
        }
        // The open sheet counts as it is on screen, here without the one inside, or with another.
        assert_eq!(sheets_now_in(&root_sch, Some((&sub_sch, "(kicad_sch)")), &[]).0.len(), 2);
        let with_other = std::fs::read_to_string(&sub_sch).unwrap().replace("leaf.", "other.");
        let live = sheets_now_in(&root_sch, Some((&sub_sch, &with_other)), &[]).0;
        assert_eq!(those_in(&live, vec![other_sch.clone(), leaf_sch.clone()]), [other_sch.clone()]);
        // With one that cannot be read, those known before are the best guess.
        assert_eq!(sheets_now_in(&root_sch, Some((&sub_sch, "(kicad")), &[leaf_sch.clone()]).0.len(), 3);
        assert_eq!(those_in(&targets, vec![other_sch.clone(), sub_sch.clone(), leaf_sch.clone()]), [sub_sch, leaf_sch]);
        assert!(those_in(&targets, vec![other_sch]).is_empty());

        let tmp = tempfile::Builder::new().prefix("kb-export-check-").tempdir().unwrap();
        std::fs::write(tmp.path().join("amp-F_Cu.gbr"), "%FSLAX46Y46*%\n").unwrap();
        let drill = || export_written(tmp.path(), true, ui::ExportFormat::ExcellonDrill);
        assert!(!drill(), "a Gerber must not count as a drill export");
        std::fs::write(tmp.path().join("amp-NPTH.drl"), "M48\nT1C0.8\nM30\n").unwrap();
        assert!(drill());
    }

    #[cfg(unix)]
    #[test]
    fn blood_pcb_render_fallback_validates_png_and_rejects_empty_runs() {
        let tmp = tempfile::Builder::new().prefix("kb-render-fb-").tempdir().unwrap();
        let job = crate::nng::events::Teller::new(Default::default()).job(None, "Export", true);
        let board = tmp.path().join("board.kicad_pcb");
        std::fs::write(&board, "(kicad_pcb)\n").unwrap();
        let out_png = tmp.path().join("board.png");

        // Pre-seed a valid sentinel PNG so we can verify failed runs never overwrite it.
        let sentinel_path = tmp.path().join("sentinel.png");
        image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]))
            .save(&sentinel_path)
            .unwrap();
        let sentinel_bytes = std::fs::read(&sentinel_path).unwrap();
        std::fs::write(&out_png, &sentinel_bytes).unwrap();

        // Run stand-in CLI scripts via `/bin/sh -c` so concurrent test forks
        // cannot hit ETXTBSY on a freshly written executable file.
        let run_standin = |body: &str| {
            let mut cmd = std::process::Command::new("/bin/sh");
            cmd.args(["-c", body, "fake-cli"]);
            run_blood_pcb_render_cmd(&mut cmd, Path::new("fake-cli"), &board, &out_png, 32, 24, &job)
        };

        // 1. Zero-exit CLI that writes nothing must fail and leave out_png intact
        let err = run_standin("exit 0").unwrap_err();
        assert!(err.contains("no output PNG was written"), "unexpected error: {err}");
        assert_eq!(std::fs::read(&out_png).unwrap(), sentinel_bytes);

        // 2. Truncated PNG (signature + FAKE) must fail and leave out_png intact
        let err = run_standin(
            "out=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  case \"$1\" in -o) out=\"$2\"; shift 2 ;; *) shift ;; esac\ndone\nprintf '\\211PNG\\r\\n\\032\\nFAKE' > \"$out\"\n",
        )
        .unwrap_err();
        assert!(err.contains("render produced invalid PNG"), "unexpected error: {err}");
        assert_eq!(std::fs::read(&out_png).unwrap(), sentinel_bytes);

        // 3. Valid PNG with wrong dimensions (1x1 instead of 32x24) must fail and leave out_png intact
        let wrong_size = tmp.path().join("1x1.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]))
            .save(&wrong_size)
            .unwrap();
        let err = run_standin(&format!(
            "out=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  case \"$1\" in -o) out=\"$2\"; shift 2 ;; *) shift ;; esac\ndone\ncp '{}' \"$out\"\n",
            wrong_size.display()
        ))
        .unwrap_err();
        assert!(err.contains("1x1 PNG, expected 32x24"), "unexpected error: {err}");
        assert_eq!(std::fs::read(&out_png).unwrap(), sentinel_bytes);

        // 4. Positive control: CLI verifies `pcb render`, `--width 32`, `--height 24`, and writes a real 32x24 PNG
        let good_src = tmp.path().join("32x24.png");
        image::RgbaImage::from_pixel(32, 24, image::Rgba([40, 180, 90, 255]))
            .save(&good_src)
            .unwrap();
        let good_bytes = std::fs::read(&good_src).unwrap();
        let warnings = run_standin(&format!(
            "if [ \"$1\" != \"pcb\" ] || [ \"$2\" != \"render\" ]; then exit 2; fi\nout=\"\"; w=\"\"; h=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  case \"$1\" in\n    -o) out=\"$2\"; shift 2 ;;\n    --width) w=\"$2\"; shift 2 ;;\n    --height) h=\"$2\"; shift 2 ;;\n    *) shift ;;\n  esac\ndone\nif [ \"$w\" != \"32\" ] || [ \"$h\" != \"24\" ]; then exit 3; fi\necho 'warning: skipped missing 3D model' >&2\necho 'warning: skipped missing 3D model' >&2\ncp '{}' \"$out\"\n",
            good_src.display()
        ))
        .unwrap();
        assert_eq!(warnings, vec!["skipped missing 3D model"]);
        assert_eq!(std::fs::read(&out_png).unwrap(), good_bytes);
    }

    #[test]
    fn pick_refuse_preserves_prior_engine_error_over_no_room() {
        let mut err: Option<String> = None;
        let fits: Result<bool, String> = Err("zone read failed".into());
        let ok = fits.unwrap_or_else(|e| {
            keep_first_error(&mut err, || e);
            false
        });
        assert!(!ok);
        keep_first_error(&mut err, || "There is no room for this stack here".into());
        assert_eq!(err.as_deref(), Some("zone read failed"));

        let mut no_room: Option<String> = None;
        let fits: Result<bool, String> = Ok(false);
        let ok = fits.unwrap_or_else(|e| {
            keep_first_error(&mut no_room, || e);
            false
        });
        assert!(!ok);
        keep_first_error(&mut no_room, || "There is no room for this stack here".into());
        assert_eq!(no_room.as_deref(), Some("There is no room for this stack here"));
    }
}

fn find_blood_cli() -> Option<PathBuf> {
    crate::editors::multiboard::find_blood_cli()
}

/// The kind of an item as a heading: "no_connect" is "No connect".
fn heading(fields: &[(String, String, bool)]) -> String {
    let kind = fields.iter().find(|f| f.0 == "Kind").map_or("item".into(), |f| f.1.replace('_', " "));
    kind[..1].to_uppercase() + &kind[1..]
}

/// Returns a `canvas in use: ...` reason when any open pane had canvas input within `min_idle_ms`.
fn canvas_in_use(last_inputs: &[Option<Instant>], now: Instant, min_idle_ms: u64) -> Option<String> {
    if min_idle_ms == 0 {
        return None;
    }
    let min_idle = Duration::from_millis(min_idle_ms);
    for input in last_inputs.iter().flatten() {
        let elapsed = now.saturating_duration_since(*input);
        if elapsed < min_idle {
            return Some(format!(
                "canvas in use: input {}ms ago (need {}ms idle)",
                elapsed.as_millis(),
                min_idle_ms
            ));
        }
    }
    None
}

#[cfg(test)]
mod run_checks_idle_tests {
    use super::{Duration, Instant, canvas_in_use};

    #[test]
    fn canvas_in_use_checks_every_pane_and_respects_zero() {
        let now = Instant::now();
        let recent = now - Duration::from_millis(200);
        let old = now - Duration::from_millis(2000);
        // Zero disables the check even with fresh input.
        assert_eq!(canvas_in_use(&[Some(recent)], now, 0), None);
        // Any recent pane (e.g. a split schematic panned 200 ms ago) blocks a 1000 ms idle requirement.
        assert!(canvas_in_use(&[Some(old), Some(recent)], now, 1000).is_some());
        // Once all panes exceed the idle window (or have no input), the check passes.
        assert_eq!(canvas_in_use(&[None, Some(old)], now, 1000), None);
    }

    #[test]
    fn host_marker_sheet_matching_hit_testing_and_sexpr_bounds() {
        use super::{
            EditorMode, HostMarkerEntry, hit_drc_marker, hit_host_marker, host_sheet_matches,
            sexpr_item_bounds,
        };
        use crate::editors::sexpr;
        use std::collections::BTreeMap;

        let root = "11111111-2222-3333-4444-555555555555";
        let child = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        assert!(host_sheet_matches("", &format!("/{root}/{child}"), root));
        assert!(host_sheet_matches("/", &format!("/{root}"), root));
        assert!(!host_sheet_matches("/", &format!("/{root}/{child}"), root));
        assert!(host_sheet_matches(&format!("/{root}/{child}/"), &format!("/{root}/{child}"), root));
        assert!(!host_sheet_matches(&format!("/{root}/{child}"), &format!("/{root}"), root));

        let mut sets: BTreeMap<String, Vec<HostMarkerEntry>> = BTreeMap::new();
        sets.insert(
            "review".into(),
            vec![
                HostMarkerEntry {
                    set: "review".into(),
                    id: "m-root".into(),
                    title: "Root issue".into(),
                    detail: String::new(),
                    severity: 2,
                    at_nm: [10_000_000, 20_000_000],
                    at_mm: [10.0, 20.0],
                    items: vec![],
                    sheet_path: format!("/{root}"),
                    layer: String::new(),
                },
                HostMarkerEntry {
                    set: "review".into(),
                    id: "m-child".into(),
                    title: "Child issue".into(),
                    detail: String::new(),
                    severity: 1,
                    at_nm: [10_100_000, 20_000_000],
                    at_mm: [10.1, 20.0],
                    items: vec![],
                    sheet_path: format!("/{root}/{child}"),
                    layer: String::new(),
                },
            ],
        );
        // On root sheet, only m-root is hit even though m-child is closer to [10.1, 20.0].
        let hit = hit_host_marker(&sets, EditorMode::Schematic, &format!("/{root}"), root, [10.1, 20.0], 1.0).unwrap();
        assert_eq!(hit.id, "m-root");
        // On child sheet, only m-child is hit.
        let hit = hit_host_marker(&sets, EditorMode::Schematic, &format!("/{root}/{child}"), root, [10.0, 20.0], 1.0).unwrap();
        assert_eq!(hit.id, "m-child");
        // Outside radius returns None.
        assert!(hit_host_marker(&sets, EditorMode::Pcb, "", "", [50.0, 50.0], 1.0).is_none());

        // A closer note must neither intercept a warning nor leave a hidden target.
        let mut note = sets["review"][0].clone();
        note.severity = 0;
        note.id = "info".into();
        assert_eq!(super::host_marker_color(note.severity), None);
        sets.insert("notes".into(), vec![note]);
        assert!(super::find_host_marker(&sets, "notes", "info").is_some());
        sets.get_mut("review").unwrap().remove(0);
        assert_eq!(hit_host_marker(&sets, EditorMode::Pcb, "", "", [10.0, 20.0], 1.0).unwrap().id, "m-child");
        assert!(hit_host_marker(&sets, EditorMode::Schematic, &format!("/{root}"), root, [10.0, 20.0], 1.0).is_none());

        // Excluded DRC markers are not hit.
        let drc = vec![
            serde_json::json!({"type": "clearance", "severity": "exclusion", "excluded": true, "x_nm": 10_000_000, "y_nm": 20_000_000}),
            serde_json::json!({"type": "clearance", "severity": "error", "excluded": false, "x_nm": 10_200_000, "y_nm": 20_000_000}),
        ];
        let dh = hit_drc_marker(&drc, EditorMode::Pcb, "", "", [10.0, 20.0], 1.0).unwrap();
        assert_eq!(dh["severity"], "error");

        // Schematic S-expr bounds resolution for symbol, wire, and sheet pin.
        let sch = sexpr::parse(
            r#"(kicad_sch
                (symbol (lib_id "Device:R") (at 25.4 50.8 0) (uuid "11111111-1111-1111-1111-111111111111"))
                (wire (pts (xy 10 20) (xy 30 40)) (uuid "22222222-2222-2222-2222-222222222222"))
                (sheet (at 100 200) (size 20 10) (uuid "33333333-3333-3333-3333-333333333333")
                    (pin "VCC" input (at 100 205 180) (uuid "44444444-4444-4444-4444-444444444444")))
                (circle (center 12 8) (radius 2) (uuid "55555555-5555-5555-5555-555555555555"))
                (custom_item (uuid "66666666-6666-6666-6666-666666666666"))
            )"#,
        )
        .unwrap();
        assert_eq!(sexpr_item_bounds(&sch, "11111111-1111-1111-1111-111111111111"), Some([25.4, 50.8, 25.4, 50.8]));
        assert_eq!(sexpr_item_bounds(&sch, "22222222-2222-2222-2222-222222222222"), Some([10.0, 20.0, 30.0, 40.0]));
        assert_eq!(sexpr_item_bounds(&sch, "33333333-3333-3333-3333-333333333333"), Some([100.0, 200.0, 120.0, 210.0]));
        assert_eq!(sexpr_item_bounds(&sch, "44444444-4444-4444-4444-444444444444"), Some([100.0, 205.0, 100.0, 205.0]));
        assert_eq!(sexpr_item_bounds(&sch, "55555555-5555-5555-5555-555555555555"), Some([10.0, 6.0, 14.0, 10.0]));
        // Sheet inference decouples UUID membership from geometry extraction.
        assert_eq!(sexpr_item_bounds(&sch, "66666666-6666-6666-6666-666666666666"), None);
        assert!(super::sexpr_has_item_uuid(&sch, "66666666-6666-6666-6666-666666666666"));

        // Shared Common.kicad_sch under A (/uuidA) and B (/uuidB): tab instance distinguishes owning tree.
        let tmp = tempfile::tempdir().unwrap();
        let common = tmp.path().join("Common.kicad_sch");
        std::fs::write(&common, "(kicad_sch (version 20231120) (uuid \"cccc0000-0000-0000-0000-000000000000\"))\n").unwrap();
        let a_path = tmp.path().join("A.kicad_sch");
        let b_path = tmp.path().join("B.kicad_sch");
        let write_root = |path: &std::path::Path, root_id: &str, sheet_id: &str| {
            std::fs::write(
                path,
                format!(
                    "(kicad_sch (version 20231120) (uuid \"{root_id}\")\n\
                     (sheet (at 0 0) (size 10 10) (uuid \"{sheet_id}\")\n\
                       (property \"Sheetname\" \"Common\")\n\
                       (property \"Sheetfile\" \"Common.kicad_sch\")))\n"
                ),
            )
            .unwrap();
        };
        write_root(&a_path, "aaaa0000-0000-0000-0000-000000000000", "11110000-0000-0000-0000-000000000001");
        write_root(&b_path, "bbbb0000-0000-0000-0000-000000000000", "22220000-0000-0000-0000-000000000002");
        let tree_a = crate::editors::schematic_hierarchy::HierarchyTree::from_root(&a_path).unwrap();
        let tree_b = crate::editors::schematic_hierarchy::HierarchyTree::from_root(&b_path).unwrap();
        let inst_a = tree_a.nodes.iter().find(|n| n.depth == 1).unwrap().instance_path.clone();
        let inst_b = tree_b.nodes.iter().find(|n| n.depth == 1).unwrap().instance_path.clone();
        assert_ne!(inst_a, inst_b);
        assert!(!super::schematic_tab_in_tree(&tree_a, &common, Some(&inst_b)));
        assert!(super::schematic_tab_in_tree(&tree_b, &common, Some(&inst_b)));
        assert!(super::schematic_tab_in_tree(&tree_a, &common, Some(&inst_a)));

        // Schematic at_nm rounds to 100 nm IU; PCB stays exact.
        assert_eq!(
            super::normalize_host_marker_nm(EditorMode::Schematic, 149, -151).0,
            [100, -200]
        );
        assert_eq!(
            super::normalize_host_marker_nm(EditorMode::Pcb, 149, -151).0,
            [149, -151]
        );

        // Shared child instances A then B: infer_schematic_sheet_path always picks A in hierarchy order.
        let copies = vec![
            (format!("/{root}/inst-a"), &sch),
            (format!("/{root}/inst-b"), &sch),
        ];
        assert_eq!(
            super::infer_schematic_sheet_path(&["11111111-1111-1111-1111-111111111111".into()], &copies),
            Some(format!("/{root}/inst-a"))
        );

        // Overlap tie order: set Z inserted before A at identical coordinates; A's first id wins.
        let mut tie_sets: BTreeMap<String, Vec<HostMarkerEntry>> = BTreeMap::new();
        let mk = |set: &str, id: &str| HostMarkerEntry {
            set: set.into(),
            id: id.into(),
            title: id.into(),
            detail: String::new(),
            severity: 2,
            at_nm: [5_000_000, 5_000_000],
            at_mm: [5.0, 5.0],
            items: vec![],
            sheet_path: String::new(),
            layer: String::new(),
        };
        tie_sets.insert("Z".into(), vec![mk("Z", "z1")]);
        tie_sets.insert("A".into(), vec![mk("A", "a1"), mk("A", "a2")]);
        let winner = hit_host_marker(&tie_sets, EditorMode::Schematic, "", root, [5.0, 5.0], 1.0).unwrap();
        assert_eq!((winner.set.as_str(), winner.id.as_str()), ("A", "a1"));

        // Frame-lifetime pruning drops closed boards while keeping open ones.
        let mut store = std::collections::HashMap::new();
        let k_a = super::HostMarkerKey::Pcb(std::path::PathBuf::from("/p/a.kicad_pcb"));
        let k_b = super::HostMarkerKey::Pcb(std::path::PathBuf::from("/p/b.kicad_pcb"));
        store.insert(k_a.clone(), tie_sets.clone());
        store.insert(k_b.clone(), tie_sets);
        let live: std::collections::HashSet<_> = [k_b.clone()].into_iter().collect();
        super::prune_host_markers(&mut store, &live);
        assert!(!store.contains_key(&k_a));
        assert!(store.contains_key(&k_b));

        // Shared-screen ERC ClickMarker on unmodified `stamp_marker_ids` output over a real
        // HierarchyTree where Common.kicad_sch is instantiated twice (ChildA and ChildB).
        let shared_root = tmp.path().join("SharedRoot.kicad_sch");
        std::fs::write(
            &shared_root,
            "(kicad_sch (version 20231120) (uuid \"rrrr0000-0000-0000-0000-000000000000\")\n\
             (sheet (at 0 0) (size 10 10) (uuid \"aaaa1111-0000-0000-0000-000000000001\")\n\
               (property \"Sheetname\" \"ChildA\") (property \"Sheetfile\" \"Common.kicad_sch\"))\n\
             (sheet (at 20 0) (size 10 10) (uuid \"bbbb2222-0000-0000-0000-000000000002\")\n\
               (property \"Sheetname\" \"ChildB\") (property \"Sheetfile\" \"Common.kicad_sch\")))\n",
        )
        .unwrap();
        let shared_tree = crate::editors::schematic_hierarchy::HierarchyTree::from_root(&shared_root).unwrap();
        let node_a = shared_tree.nodes.iter().find(|n| n.name == "ChildA").unwrap();
        let node_b = shared_tree.nodes.iter().find(|n| n.name == "ChildB").unwrap();
        let kicad_a = shared_tree.kicad_instance_path(node_a);
        let kicad_b = shared_tree.kicad_instance_path(node_b);

        let mut stamped = vec![
            serde_json::json!({"type": "pin_not_connected", "severity": "error", "group": "violation", "x_nm": 1_000_000, "y_nm": 2_000_000, "sheet_path": kicad_a, "message": "Pin unconnected"}),
            serde_json::json!({"type": "pin_not_connected", "severity": "error", "group": "violation", "x_nm": 1_000_000, "y_nm": 2_000_000, "sheet_path": kicad_b, "message": "Pin unconnected"}),
        ];
        super::stamp_marker_ids(&mut stamped);
        let id_a = stamped[0]["id"].as_str().unwrap().to_owned();
        let id_b = stamped[1]["id"].as_str().unwrap().to_owned();
        assert_eq!(id_a.len(), 36);
        assert_ne!(id_a, id_b);

        // Viewing ChildB and clicking ChildA's marker stays on ChildB (same shared screen file)
        // and emits ChildB's instance path.
        let found_a = super::find_drc_marker(&stamped, EditorMode::Schematic, &kicad_b, &shared_tree.root_uuid, &id_a).unwrap();
        let res_stay = super::resolve_erc_click_sheet(&shared_tree, &node_b.instance_path, found_a["sheet_path"].as_str().unwrap()).unwrap();
        assert_eq!(res_stay.switch_to, None);
        assert_eq!(res_stay.chosen_sheet_path, kicad_b);

        // Viewing Root and clicking ChildB's marker switches to ChildB and selects ChildB's panel row (not ChildA's).
        let found_b = super::find_drc_marker(&stamped, EditorMode::Schematic, &format!("/{}", shared_tree.root_uuid), &shared_tree.root_uuid, &id_b).unwrap();
        let res_switch = super::resolve_erc_click_sheet(&shared_tree, "/", found_b["sheet_path"].as_str().unwrap()).unwrap();
        assert_eq!(res_switch.switch_to.as_ref().map(|(_, inst)| inst.as_str()), Some(node_b.instance_path.as_str()));
        assert_eq!(res_switch.chosen_sheet_path, kicad_b);

        // Stale/vanished non-empty sheet path returns None (ClickMarker replies AS_BAD_REQUEST before side effects).
        assert_eq!(
            super::resolve_erc_click_sheet(
                &shared_tree,
                "/",
                &format!("/{}/deadbeef-0000-0000-0000-000000000000", shared_tree.root_uuid),
            ),
            None
        );

        let panel_rows = vec![
            crate::ui::ViolationEntry {
                id: 10,
                severity: crate::ui::ViolationSeverity::Error,
                code: String::new(),
                message: "/ChildA/ Pin unconnected".into(),
                x_mm: 1.0,
                y_mm: 2.0,
                layer: None,
                sheet: Some("/ChildA/".into()),
            },
            crate::ui::ViolationEntry {
                id: 11,
                severity: crate::ui::ViolationSeverity::Error,
                code: String::new(),
                message: "/ChildB/ Pin unconnected".into(),
                x_mm: 1.0,
                y_mm: 2.0,
                layer: None,
                sheet: Some("/ChildB/".into()),
            },
        ];
        assert_eq!(
            super::select_panel_violation(&panel_rows, "Pin unconnected", 1.0, 2.0, &res_switch.sheet_hints, false),
            Some(11)
        );
        assert!(super::find_drc_marker(&stamped, EditorMode::Pcb, "", "", "").is_none());

        // Report-only unresolved exclusions keep no field-9 ID, while real exclusions remain stamped/clickable.
        let mut excl = vec![
            serde_json::json!({"type": "pin_not_connected", "severity": "exclusion", "excluded": true, "group": "violation", "x_nm": 100, "y_nm": 200, "sheet_path": "/", "unresolved_sheet_path": "/removed/", "message": "Stale"}),
            serde_json::json!({"type": "pin_not_connected", "severity": "exclusion", "excluded": true, "group": "violation", "x_nm": 100, "y_nm": 200, "sheet_path": "/", "unresolved_sheet_path": "", "message": "Real"}),
        ];
        super::stamp_marker_ids(&mut excl);
        assert!(excl[0].get("id").is_none());
        let real_excl_id = excl[1]["id"].as_str().unwrap();
        assert_eq!(real_excl_id.len(), 36);
        assert!(super::find_drc_marker(&excl, EditorMode::Schematic, "/", &shared_tree.root_uuid, real_excl_id).is_some());

        // find_host_marker looks up exact (set, id).
        assert_eq!(super::find_host_marker(&sets, "review", "m-child").map(|m| m.id.as_str()), Some("m-child"));
        assert!(super::find_host_marker(&sets, "review", "missing").is_none());
        assert!(super::find_host_marker(&sets, "other", "m-child").is_none());
    }

    #[test]
    fn exclude_target_lookup_uses_entry_id_and_verifies_identity() {
        let rows = vec![
            crate::ui::ViolationEntry {
                id: 0,
                severity: crate::ui::ViolationSeverity::Warning,
                code: "track_dangling".into(),
                message: "Track A has unconnected end".into(),
                x_mm: 10.0,
                y_mm: 10.0,
                layer: Some("F.Cu".into()),
                sheet: None,
            },
            crate::ui::ViolationEntry {
                id: 1,
                severity: crate::ui::ViolationSeverity::Error,
                code: "track_dangling".into(),
                message: "Track B has unconnected end".into(),
                x_mm: 20.0,
                y_mm: 30.0,
                layer: Some("B.Cu".into()),
                sheet: None,
            },
        ];
        let mut targets = std::collections::HashMap::new();
        targets.insert(
            0,
            super::ExclusionTarget {
                code: "track_dangling".into(),
                message: "Track A has unconnected end".into(),
                marker_id: Some("id-0".into()),
                item_uuids: vec!["11111111-1111-4111-8111-111111111111".into()],
                pos_nm: Some([10_000_000, 10_000_000]),
                canonical_layer: Some("F.Cu".into()),
                layer_unresolvable: false,
                items_missing_from_board: false,
                sheet_path: None,
            },
        );
        targets.insert(
            1,
            super::ExclusionTarget {
                code: "track_dangling".into(),
                message: "Track B has unconnected end".into(),
                marker_id: Some("id-1".into()),
                item_uuids: vec!["22222222-2222-4222-8222-222222222222".into()],
                pos_nm: Some([20_000_000, 30_000_000]),
                canonical_layer: Some("B.Cu".into()),
                layer_unresolvable: false,
                items_missing_from_board: false,
                sheet_path: None,
            },
        );
        // Even if row 0 is filtered out of a visible subset, selecting id 1 resolves row 1's UUID + pos.
        let filtered = vec![rows[1].clone()];
        let (idx, v, t) = super::resolve_exclusion_target(&filtered, &targets, 1).unwrap();
        assert_eq!(idx, 0);
        assert_eq!(v.id, 1);
        assert_eq!(t.item_uuids, vec!["22222222-2222-4222-8222-222222222222"]);
        assert_eq!(t.pos_nm, Some([20_000_000, 30_000_000]));

        // Overlapping clearance pairs A/B and A/C at the same position/layer: excluding A/C
        // marks ONLY A/C excluded in GetMarkers cache (`last_markers`), leaving A/B untouched.
        let mut stored = vec![
            serde_json::json!({
                "id": "m-ab",
                "type": "clearance",
                "severity": "error",
                "excluded": false,
                "x_nm": 10_000_000,
                "y_nm": 10_000_000,
                "layer": "F.Cu",
                "items": ["aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"]
            }),
            serde_json::json!({
                "id": "m-ac",
                "type": "clearance",
                "severity": "error",
                "excluded": false,
                "x_nm": 10_000_000,
                "y_nm": 10_000_000,
                "layer": "F.Cu",
                "items": ["aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", "cccccccc-cccc-4ccc-8ccc-cccccccccccc"]
            }),
        ];
        let target_ac = super::ExclusionTarget {
            code: "clearance".into(),
            message: "Clearance A/C".into(),
            marker_id: Some("m-ac".into()),
            item_uuids: vec![
                "cccccccc-cccc-4ccc-8ccc-cccccccccccc".into(),
                "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into(),
            ],
            pos_nm: Some([10_000_000, 10_000_000]),
            canonical_layer: Some("F.Cu".into()),
            layer_unresolvable: false,
            items_missing_from_board: false,
            sheet_path: None,
        };
        assert!(super::mark_stored_marker_excluded(
            &mut stored,
            &target_ac,
            [10_000_000, 10_000_000],
            Some("F.Cu"),
        ));
        assert_eq!(stored[0]["excluded"], false);
        assert_eq!(stored[0]["severity"], "error");
        assert_eq!(stored[1]["excluded"], true);
        assert_eq!(stored[1]["severity"], "exclusion");

        // Missing or mismatched metadata is refused.
        assert!(super::resolve_exclusion_target(&rows, &targets, 99).is_err());
        targets.get_mut(&1).unwrap().message = "Stale message".into();
        assert!(super::resolve_exclusion_target(&rows, &targets, 1).is_err());
    }

    #[test]
    #[ignore = "needs libkicad_blood"]
    fn entered_group_scopes_pick_box_pad_overlap_nested_promotion_and_refresh() {
        use crate::editors::tools::Picker;
        let dir = tempfile::tempdir().unwrap();
        let board = dir.path().join("groups.kicad_pcb");
        // Outer = { Inner = { A(at 10 10), B(at 30 10) }, D(at 20 30) }
        // Loose C(at 20 10) sits inside Outer's & Inner's box, with a pad overlapping A at (10, 10).
        let text = r#"(kicad_pcb
            (version 20241229)
            (generator "pcbnew")
            (generator_version "9.0")
            (general (thickness 1.6))
            (paper "A4")
            (layers
                (0 "F.Cu" signal)
                (31 "B.Cu" signal)
                (44 "Edge.Cuts" user)
            )
            (setup (pad_to_mask_clearance 0))
            (net 0 "")
            (footprint "R" (layer "F.Cu") (uuid "11111111-1111-4111-8111-111111111111") (at 10 10)
                (pad "1" smd rect (at 0 0) (size 2 2) (layers "F.Cu") (uuid "11111111-1111-4111-8111-111111111112"))
            )
            (footprint "R" (layer "F.Cu") (uuid "22222222-2222-4222-8222-222222222222") (at 30 10)
                (pad "1" smd rect (at 0 0) (size 2 2) (layers "F.Cu") (uuid "22222222-2222-4222-8222-222222222223"))
            )
            (footprint "R" (layer "F.Cu") (uuid "33333333-3333-4333-8333-333333333333") (at 20 10)
                (pad "1" smd rect (at -10 0) (size 3 3) (layers "F.Cu") (uuid "33333333-3333-4333-8333-333333333334"))
            )
            (footprint "R" (layer "F.Cu") (uuid "44444444-4444-4444-8444-444444444444") (at 20 30)
                (pad "1" smd rect (at 0 0) (size 2 2) (layers "F.Cu") (uuid "44444444-4444-4444-8444-444444444445"))
            )
            (gr_line (start 50 50) (end 55 50) (stroke (width 0.5) (type solid)) (layer "F.Cu") (uuid "55555555-5555-4555-8555-555555555555"))
            (group "Inner" (uuid "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")
                (members "11111111-1111-4111-8111-111111111111" "22222222-2222-4222-8222-222222222222")
            )
            (group "Outer" (uuid "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb")
                (members "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa" "44444444-4444-4444-8444-444444444444")
            )
        )"#;
        std::fs::write(&board, text).unwrap();

        let mut sheet = super::Sheet::new(super::Sheet::load(&board, None).unwrap());
        let id_a = sheet.doc.find("11111111-1111-4111-8111-111111111111").unwrap();
        let id_b = sheet.doc.find("22222222-2222-4222-8222-222222222222").unwrap();
        let id_c = sheet.doc.find("33333333-3333-4333-8333-333333333333").unwrap();
        let id_d = sheet.doc.find("44444444-4444-4444-8444-444444444444").unwrap();
        let gid_inner = sheet.doc.find("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa").unwrap();
        let gid_outer = sheet.doc.find("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb").unwrap();

        let filter = crate::ui::SelectionFilterState::default();

        // 0. Before Enter (entered == None): picking A promotes to Outer ({A, B, D}), and
        //    enter_group_target selects Outer.
        {
            let (_, mut pick) = sheet.picking(&filter);
            let mut promoted = pick.whole(vec![id_a]);
            promoted.sort_unstable();
            let mut want_outer = vec![id_a, id_b, id_d];
            want_outer.sort_unstable();
            assert_eq!(promoted, want_outer);
            assert_eq!(pick.whole(vec![id_c]), vec![id_c]);
        }
        assert_eq!(sheet.doc.enter_group_target(&[id_a, id_b, id_d], None).unwrap(), Some(gid_outer));

        // 1. Enter Inner = {A, B}: box-select covering A, B, and loose C excludes C.
        sheet.entered_group = Some(gid_inner);
        {
            let (_, mut pick) = sheet.picking(&filter);
            let mut boxed = pick.within([0.0, 0.0, 40.0, 20.0], true);
            boxed.sort_unstable();
            assert!(boxed.contains(&id_a) && boxed.contains(&id_b));
            assert!(!boxed.contains(&id_c), "loose C inside G's box must be excluded while entered");

            // 2. Loose C's pad overlaps A at (10, 10): Pick::hit skips C's pad and hits A (or A's pad).
            let hit = pick.hit([10.0, 10.0]).expect("A must remain hittable underneath loose C's pad");
            let owner = pick.doc.owner(hit).unwrap_or(hit);
            assert_eq!(owner, id_a, "must not hit loose C or C's overlapping pad");
        }

        // 3. Enter Outer = {Inner={A, B}, D}: clicking A promotes to Inner ({A, B}), while D stays {D}.
        sheet.entered_group = Some(gid_outer);
        {
            let (_, mut pick) = sheet.picking(&filter);
            let mut promoted_a = pick.whole(vec![id_a]);
            promoted_a.sort_unstable();
            let mut want_inner = vec![id_a, id_b];
            want_inner.sort_unstable();
            assert_eq!(promoted_a, want_inner);
            assert_eq!(pick.whole(vec![id_d]), vec![id_d]);
        }
        assert_eq!(sheet.doc.enter_group_target(&[id_a, id_b], Some(gid_outer)).unwrap(), Some(gid_inner));

        // 4. Nested Ungroup / Add / Remove with real-engine undo round-trip.
        let baseline = sheet.doc.text().unwrap();
        // 4a. Outside entered mode, Ungroup on Outer's leaves deletes Outer and keeps Inner intact.
        sheet.doc.group_op(crate::engine::GroupOp::Ungroup(vec![id_a, id_b, id_d], None)).unwrap();
        assert!(!sheet.doc.is_group(gid_outer).unwrap());
        assert!(sheet.doc.is_group(gid_inner).unwrap());
        sheet.doc.undo().unwrap();
        assert_eq!(sheet.doc.text().unwrap(), baseline);

        // 4b. Outside entered mode, Add on Outer's leaves + loose C adds only C to Outer.
        sheet.doc.group_op(crate::engine::GroupOp::Add(vec![id_a, id_b, id_d, id_c], None)).unwrap();
        assert!(sheet.doc.is_group(gid_inner).unwrap());
        let mut outer_after_add = sheet.doc.group_leaves(&[gid_outer]).unwrap();
        outer_after_add.sort_unstable();
        let mut want_all = vec![id_a, id_b, id_c, id_d];
        want_all.sort_unstable();
        assert_eq!(outer_after_add, want_all);
        sheet.doc.undo().unwrap();
        assert_eq!(sheet.doc.text().unwrap(), baseline);

        // 4c. Entered in Outer, Remove on Inner's leaves removes Inner from Outer; Inner survives independently.
        sheet.doc.group_op(crate::engine::GroupOp::Remove(vec![id_a, id_b], Some(gid_outer))).unwrap();
        assert!(sheet.doc.is_group(gid_inner).unwrap());
        assert_eq!(sheet.doc.group_leaves(&[gid_outer]).unwrap(), vec![id_d]);
        sheet.doc.undo().unwrap();
        assert_eq!(sheet.doc.text().unwrap(), baseline);

        // 5. Contained marquee/lasso drops partial groups and checks concave lasso group box;
        //    diagonal track touching lasso uses exact segment geometry.
        {
            sheet.entered_group = None;
            let (_, mut pick) = sheet.picking(&filter);
            // Marquee containing only B (at 30,10) with A & D outside must select nothing.
            let partial_rect = [25.0, 5.0, 35.0, 15.0];
            let in_rect = pick.within(partial_rect, false);
            assert!(in_rect.contains(&id_b));
            assert!(
                pick.whole_contained_rect(in_rect, partial_rect).is_empty(),
                "contained marquee with only B of Outer must not promote or keep partial member"
            );
            // CW lasso containing only B drops B as well.
            let partial_cw = [[25.0, 5.0], [35.0, 5.0], [35.0, 15.0], [25.0, 15.0]];
            let in_lasso = pick.within_lasso(&partial_cw, false);
            assert!(pick.whole_contained_lasso(in_lasso, &partial_cw).is_empty());
        }

        // 6. Mode::Delete always refuses locked items/groups (both LockedItems off AND on),
        //    and resolves pad clicks to their owning footprint ID (pcb_control.cpp:856-891).
        {
            use crate::editors::tools::{Edit, Mode};
            sheet.entered_group = None;
            sheet.doc.apply(&Edit::SetProperty { id: id_b, key: "Locked".into(), value: "yes".into() }).unwrap();
            sheet.refresh().unwrap();
            let mut no_locked = crate::ui::SelectionFilterState::default();
            if no_locked.is_enabled(crate::ui::FilterCategory::LockedItems) {
                no_locked.toggle(crate::ui::FilterCategory::LockedItems);
            }
            let mut with_locked = no_locked.clone();
            with_locked.toggle(crate::ui::FilterCategory::LockedItems);
            assert!(!no_locked.is_enabled(crate::ui::FilterCategory::LockedItems));
            assert!(with_locked.is_enabled(crate::ui::FilterCategory::LockedItems));
            sheet.tools.set_mode(Mode::Delete);
            for flt in [&no_locked, &with_locked] {
                // Unlocked member D at (20, 30) in group with locked B must be refused.
                let edits_d = {
                    let (tools, mut pick) = sheet.picking(flt);
                    tools.down([20.0, 30.0], [20.0, 30.0], 1, Default::default(), &mut pick)
                };
                assert!(!edits_d.is_empty());
                assert!(
                    super::guard_delete_locked(&mut sheet, edits_d).is_err(),
                    "Mode::Delete on unlocked D in group with locked B must refuse"
                );
                // Locked footprint B's pad at (30, 10) must also be refused.
                let edits_b = {
                    let (tools, mut pick) = sheet.picking(flt);
                    tools.down([30.0, 10.0], [30.0, 10.0], 1, Default::default(), &mut pick)
                };
                assert!(!edits_b.is_empty());
                assert!(
                    super::guard_delete_locked(&mut sheet, edits_b).is_err(),
                    "Mode::Delete on locked footprint pad must refuse"
                );
            }
            // Locked non-pad graphic line E at (50..55, 50) is only pickable when LockedItems is ON,
            // and guard_delete_locked must still refuse deleting it.
            let id_e = sheet.doc.find("55555555-5555-4555-8555-555555555555").unwrap();
            sheet.doc.apply(&Edit::SetProperty { id: id_e, key: "Locked".into(), value: "yes".into() }).unwrap();
            sheet.refresh().unwrap();
            let edits_e_off = {
                let (tools, mut pick) = sheet.picking(&no_locked);
                tools.down([52.0, 50.0], [52.0, 50.0], 1, Default::default(), &mut pick)
            };
            assert!(edits_e_off.is_empty(), "locked graphic must not pick with LockedItems off");
            let edits_e_on = {
                let (tools, mut pick) = sheet.picking(&with_locked);
                tools.down([52.0, 50.0], [52.0, 50.0], 1, Default::default(), &mut pick)
            };
            assert!(!edits_e_on.is_empty(), "locked graphic should pick with LockedItems on");
            assert!(
                super::guard_delete_locked(&mut sheet, edits_e_on).is_err(),
                "Mode::Delete on locked non-pad graphic must still refuse when LockedItems is on"
            );
            sheet.doc.undo().unwrap();
            sheet.refresh().unwrap();
            // Loose unlocked graphic line at (50..55, 50) is still deletable.
            let edits_e = {
                let (tools, mut pick) = sheet.picking(&no_locked);
                tools.down([52.0, 50.0], [52.0, 50.0], 1, Default::default(), &mut pick)
            };
            let ok_e = super::guard_delete_locked(&mut sheet, edits_e).unwrap();
            assert!(matches!(ok_e.as_slice(), [Edit::Delete { ids }] if ids == &[id_e]));
            // Raw pad edit resolves to its owning footprint ID (never a raw pad ID).
            let pad_c = sheet
                .scene
                .pieces
                .iter()
                .map(|p| p.1)
                .find(|&id| crate::engine::is_pad(id) && sheet.doc.owner(id).ok() == Some(id_c))
                .unwrap();
            let ok_pad = super::guard_delete_locked(&mut sheet, vec![Edit::Delete { ids: vec![pad_c] }]).unwrap();
            assert!(matches!(ok_pad.as_slice(), [Edit::Delete { ids }] if ids == &[id_c]));
            sheet.tools.set_mode(Mode::Select);
            sheet.doc.undo().unwrap();
            sheet.refresh().unwrap();
        }

        // 7. Removing both members of Inner while entered in Inner clears entered_group on refresh.
        sheet.entered_group = Some(gid_inner);
        sheet.doc.group_op(crate::engine::GroupOp::Remove(vec![id_a, id_b], Some(gid_inner))).unwrap();
        sheet.refresh().unwrap();
        assert_eq!(sheet.entered_group, None, "deleted entered group must be cleared on refresh");
        assert!(!sheet.doc.is_group(gid_inner).unwrap());
    }

    #[test]
    fn selection_cursor_grid_takes_max_effective_spacing_without_fallthrough() {
        use super::{EditorMode, Scene, bulk, canvas};
        let mut scene = Scene::new(vec![
            canvas::Item { id: 1, layer: 0, color: 0, shape: canvas::Shape::Line([0., 0.], [10., 0.], 0.25) },
            canvas::Item { id: 2, layer: 0, color: 0, shape: canvas::Shape::Circle([5., 5.], 0.4, 0.) },
        ]);
        scene.classes = [canvas::class::TRACKS, canvas::class::VIAS].into();
        let mut ov = bulk::GridOverrides::for_mode(EditorMode::Pcb);
        ov.tracks = Some(0.2);
        ov.vias = Some(0.4);
        ov.graphics = Some(0.1);
        assert_eq!(super::selection_cursor_grid(EditorMode::Pcb, &scene, &[], ov, true, 0.5), 0.5);
        assert_eq!(super::selection_cursor_grid(EditorMode::Pcb, &scene, &[1], ov, true, 0.5), 0.2);
        assert_eq!(super::selection_cursor_grid(EditorMode::Pcb, &scene, &[1, 2], ov, true, 0.5), 0.4);
        assert_eq!(super::selection_cursor_grid(EditorMode::Pcb, &scene, &[2, 1], ov, true, 0.5), 0.4);
        assert_eq!(super::selection_cursor_grid(EditorMode::Pcb, &scene, &[1, 2], ov, false, 0.5), 0.5);
        // Reversed spacings (track 0.4, via 0.2): max is still 0.4 in both orders (`grid_helper.cpp:494-507`).
        ov.tracks = Some(0.4);
        ov.vias = Some(0.2);
        assert_eq!(super::selection_cursor_grid(EditorMode::Pcb, &scene, &[1, 2], ov, true, 0.5), 0.4);
        assert_eq!(super::selection_cursor_grid(EditorMode::Pcb, &scene, &[2, 1], ov, true, 0.5), 0.4);
        // Blank via contributes current 0.5; lone blank track contributes current 0.5 (never falls through to graphics 0.1).
        ov.tracks = Some(0.2);
        ov.vias = None;
        assert_eq!(super::selection_cursor_grid(EditorMode::Pcb, &scene, &[1, 2], ov, true, 0.5), 0.5);
        ov.tracks = None;
        assert_eq!(super::selection_cursor_grid(EditorMode::Pcb, &scene, &[1], ov, true, 0.5), 0.5);
        // Schematic filed-key grid mapping (`ee_grid_helper.cpp:823-857,881`).
        let mut sch_ov = bulk::GridOverrides::for_mode(EditorMode::Schematic);
        sch_ov.wires = Some(0.254);
        sch_ov.connected = Some(1.27);
        sch_ov.text = Some(0.254);
        sch_ov.graphics = Some(0.635);
        assert_eq!(super::schematic_key_grid("wire", sch_ov, 0.5), 0.254);
        assert_eq!(super::schematic_key_grid("bus_entry", sch_ov, 0.5), 0.254);
        assert_eq!(super::schematic_key_grid("symbol", sch_ov, 0.5), 1.27);
        assert_eq!(super::schematic_key_grid("directive_label", sch_ov, 0.5), 1.27);
        assert_eq!(super::schematic_key_grid("rule_area", sch_ov, 0.5), 1.27);
        assert_eq!(super::schematic_key_grid("text", sch_ov, 0.5), 0.254);
        assert_eq!(super::schematic_key_grid("property", sch_ov, 0.5), 0.254);
        assert_eq!(super::schematic_key_grid("text_box", sch_ov, 0.5), 0.635);
        assert_eq!(super::schematic_key_grid("polyline", sch_ov, 0.5), 0.635);
        assert_eq!(super::schematic_key_grid("line", sch_ov, 0.5), 0.635);
        assert_eq!(super::schematic_key_grid("image", sch_ov, 0.5), 0.635);
        assert_eq!(super::schematic_key_grid("table", sch_ov, 0.5), 0.5);
    }

    #[test]
    fn erc_visibility_filters_canvas_and_hit_testing_with_exclusion_precedence() {
        use super::{ErcVisibility, EditorMode, erc_canvas_markers, hit_drc_marker_filtered};
        use serde_json::json;
        let markers = vec![
            // Hidden error nearer the click (10.1, 20.0) than visible warning (10.4, 20.0).
            json!({"id": "e1", "severity": "error", "excluded": false, "sheet_path": "/root/a/", "x_nm": 10_100_000, "y_nm": 20_000_000}),
            json!({"id": "w1", "severity": "warning", "excluded": false, "sheet_path": "/root/a/", "x_nm": 10_400_000, "y_nm": 20_000_000}),
            // Excluded error: governed by exclusions, NOT errors (sch_marker.cpp:335-348).
            json!({"id": "x1", "severity": "error", "excluded": true, "sheet_path": "/root/a/", "x_nm": 10_000_000, "y_nm": 20_000_000}),
            // Ignored severity gets no layer.
            json!({"id": "i1", "severity": "ignore", "excluded": false, "sheet_path": "/root/a/", "x_nm": 10_000_000, "y_nm": 20_000_000}),
            // Shared child B instance at identical XY must only appear when /root/b/ is active.
            json!({"id": "b1", "severity": "error", "excluded": false, "sheet_path": "/root/b/", "x_nm": 10_100_000, "y_nm": 20_000_000}),
        ];
        // Default: errors + warnings on, exclusions off -> canvas has e1 + w1 on /root/a/ only.
        let def = ErcVisibility::default();
        assert_eq!(erc_canvas_markers(&markers, "/root/a/", "root", def).len(), 2);
        assert_eq!(erc_canvas_markers(&markers, "/root/b/", "root", def).len(), 1);
        // Hide errors: nearer error e1 must not shadow farther warning w1 in hit testing!
        let no_err = ErcVisibility { errors: false, warnings: true, exclusions: false };
        assert_eq!(erc_canvas_markers(&markers, "/root/a/", "root", no_err).len(), 1);
        let hit = hit_drc_marker_filtered(&markers, EditorMode::Schematic, "/root/a/", "root", no_err, [10.0, 20.0], 1.0).unwrap();
        assert_eq!(hit["id"], "w1");
        // Show exclusions alone (errors off, warnings off): excluded error x1 is both drawn and clickable!
        let only_ex = ErcVisibility { errors: false, warnings: false, exclusions: true };
        let ex_drawn = erc_canvas_markers(&markers, "/root/a/", "root", only_ex);
        assert_eq!(ex_drawn.len(), 1);
        assert_eq!(ex_drawn[0].color, 0x8e98a8cc);
        let ex_hit = hit_drc_marker_filtered(&markers, EditorMode::Schematic, "/root/a/", "root", only_ex, [10.0, 20.0], 1.0).unwrap();
        assert_eq!(ex_hit["id"], "x1");
    }

    #[test]
    fn erc_canvas_stamp_skips_unchanged_clears_cache_miss_and_splits_dual_roots() {
        use super::{ErcCanvasStamp, ErcVisibility, sync_erc_canvas_markers};
        use crate::canvas;
        use std::path::PathBuf;

        let warn = canvas::Marker { at: [1.0, 2.0], color: 0xf2b84bff };
        let err = canvas::Marker { at: [3.0, 4.0], color: 0xff5c5cff };
        let custom = canvas::Marker { at: [9.0, 9.0], color: 0x00ff00ff };
        let mut scene_markers = vec![];
        let mut cached = None;
        let vis = ErcVisibility::default();
        let stamp_a = ErcCanvasStamp {
            markers_gen: 1,
            doc_handle: 42,
            root_path: Some(PathBuf::from("/proj_a/root.kicad_sch")),
            active_kicad: "/root/child/".into(),
            root_uuid: "root".into(),
            vis,
        };
        // Initial populate for Root A.
        let mut lookups = 0usize;
        assert!(sync_erc_canvas_markers(&mut scene_markers, false, &mut cached, stamp_a.clone(), || {
            lookups += 1;
            Some(vec![warn])
        }));
        assert_eq!(lookups, 1);
        assert_eq!(scene_markers.len(), 1);
        // Same stamp (pan/zoom paint): must skip lookup completely.
        assert!(!sync_erc_canvas_markers(&mut scene_markers, false, &mut cached, stamp_a.clone(), || {
            lookups += 1;
            Some(vec![err])
        }));
        assert_eq!(lookups, 1);
        // Copied Root B with identical UUIDs, sheet path, handle and gen: lexical root_path differs -> rebuilds!
        let stamp_b = ErcCanvasStamp {
            root_path: Some(PathBuf::from("/proj_b/root.kicad_sch")),
            ..stamp_a.clone()
        };
        assert!(sync_erc_canvas_markers(&mut scene_markers, false, &mut cached, stamp_b.clone(), || {
            lookups += 1;
            Some(vec![err])
        }));
        assert_eq!(lookups, 2);
        assert_eq!(scene_markers[0].color, err.color);
        // Cache miss after Child reload forgets last_markers (gen bumped, lookup returns None): clears stale markers!
        let stamp_miss = ErcCanvasStamp { markers_gen: 2, ..stamp_b };
        assert!(sync_erc_canvas_markers(&mut scene_markers, false, &mut cached, stamp_miss.clone(), || {
            lookups += 1;
            None
        }));
        assert_eq!(lookups, 3);
        assert!(scene_markers.is_empty());
        // Custom markers survive stamp changes and cache misses untouched.
        scene_markers.push(custom);
        let stamp_custom = ErcCanvasStamp { markers_gen: 3, ..stamp_miss };
        assert!(!sync_erc_canvas_markers(&mut scene_markers, true, &mut cached, stamp_custom, || {
            lookups += 1;
            None
        }));
        assert_eq!(lookups, 3);
        assert_eq!(scene_markers.len(), 1);
        assert_eq!(scene_markers[0].color, custom.color);
    }

    #[test]
    fn cursor_click_preserves_keyboard_step_target_without_resnapping() {
        use super::resolve_cursor_click_point;
        let snap_half = |p: [f64; 2]| [(p[0] / 0.5).round() * 0.5, (p[1] / 0.5).round() * 0.5];
        // Keyboard cursor at X=5.2 (track grid 0.2) with current grid 0.5 must NOT re-snap to 5.0!
        let (raw, at) = resolve_cursor_click_point(Some([5.2, 0.0]), true, [10.0, 10.0], snap_half);
        assert_eq!(raw, [5.2, 0.0]);
        assert_eq!(at, [5.2, 0.0]);
        // Pointer cursor (keyboard_cursor == false) still snaps through meant().
        let (raw_p, at_p) = resolve_cursor_click_point(Some([5.2, 0.0]), false, [10.0, 10.0], snap_half);
        assert_eq!(raw_p, [5.2, 0.0]);
        assert_eq!(at_p, [5.0, 0.0]);
        // Missing cursor falls back to viewport center.
        let (raw_c, at_c) = resolve_cursor_click_point(None, false, [10.2, 4.0], snap_half);
        assert_eq!(raw_c, [10.2, 4.0]);
        assert_eq!(at_c, [10.0, 4.0]);
    }

    #[test]
    fn cursor_click_dispatches_wire_move_and_paste_instead_of_dropping() {
        use crate::editors::tools::{Edit, Mode, Mods, Picker, Tools};
        use crate::canvas::XY;
        struct StubPicker;
        impl Picker for StubPicker {
            fn hit(&mut self, _: XY) -> Option<u64> { None }
            fn within(&mut self, _: [f64; 4], _: bool) -> Vec<u64> { vec![] }
            fn connects(&mut self, _: XY) -> bool { false }
        }
        let mut pick = StubPicker;
        let mods = Mods::default();
        let click = |t: &mut Tools, at: XY, clicks: usize, pick: &mut dyn Picker| -> Vec<Edit> {
            assert!(!t.routing());
            let mut edits = t.down(at, at, clicks, mods, pick);
            edits.extend(t.up(at, pick));
            edits
        };

        // 1. Wire (Phase::Path): Enter places a bend instead of dropping the 1-point wire; End finishes it.
        let mut wire = Tools::default();
        wire.set_mode(Mode::Wire { bus: false });
        assert!(click(&mut wire, [0.0, 0.0], 1, &mut pick).is_empty());
        assert!(wire.busy() && !wire.routing());
        wire.moved_to([10.0, 0.0], [10.0, 0.0], 0.1);
        assert!(click(&mut wire, [10.0, 0.0], 1, &mut pick).is_empty());
        assert!(wire.busy(), "Enter on Phase::Path must place a bend and continue drawing");
        wire.moved_to([10.0, 10.0], [10.0, 10.0], 0.1);
        let wire_edits = click(&mut wire, [10.0, 10.0], 2, &mut pick);
        assert!(!wire.busy());
        assert!(wire_edits.iter().any(|e| matches!(e, Edit::Wire { points, .. } if points.len() >= 2)));

        // 2. Move (Phase::Carry): M -> arrow to [5.2, 0.0] -> Enter commits Edit::Move instead of dropping.
        let mut moving = Tools::default();
        moving.selection.insert(7);
        moving.moved_to([0.0, 0.0], [0.0, 0.0], 0.1);
        moving.pick_up(false, false, &mut pick);
        assert!(moving.busy() && !moving.routing());
        moving.moved_to([5.2, 0.0], [5.2, 0.0], 0.1);
        let move_edits = click(&mut moving, [5.2, 0.0], 1, &mut pick);
        assert!(!moving.busy());
        assert!(
            move_edits.iter().any(|e| matches!(e, Edit::Move { ids, delta } if ids == &[7] && (delta[0] - 5.2).abs() < 1e-6)),
            "expected Edit::Move by 5.2, got {move_edits:?}"
        );

        // 3. Paste (Phase::Paste): Ctrl+V -> arrow to [5.2, 0.0] -> Enter commits Edit::Paste instead of dropping.
        let mut pasting = Tools::default();
        pasting.hold("(wire (pts (xy 0 0) (xy 1 0)))".into(), vec![], [0.0, 0.0]);
        assert!(pasting.busy() && !pasting.routing());
        pasting.moved_to([5.2, 0.0], [5.2, 0.0], 0.1);
        let paste_edits = click(&mut pasting, [5.2, 0.0], 1, &mut pick);
        assert!(!pasting.busy());
        assert!(
            paste_edits.iter().any(|e| matches!(e, Edit::Paste { to, .. } if (to[0] - 5.2).abs() < 1e-6)),
            "expected Edit::Paste at 5.2, got {paste_edits:?}"
        );

        // 4. Route (Phase::Routing): start at (0, 0), move to (5, 0), Right (+0.5) to (5.5, 0) with guide(),
        //    then Enter (finish_here) commits endpoint (5.5, 0) instead of stale (5.0, 0).
        let mut route = Tools::default();
        route.set_mode(Mode::Route);
        assert!(route.down([0.0, 0.0], [0.0, 0.0], 1, mods, &mut pick).is_empty());
        assert!(route.routing() && route.guided());
        route.moved_to([5.0, 0.0], [5.0, 0.0], 0.1);
        route.guide([5.0, 0.0], &mut pick);
        // Simulate CursorStep Right (+0.5 mm) -> moved_to + guide:
        route.moved_to([5.5, 0.0], [5.5, 0.0], 0.1);
        route.guide([5.5, 0.0], &mut pick);
        let route_edits = route.finish_here(&mut pick);
        assert!(!route.routing());
        let end_pt = route_edits.iter().find_map(|e| match e {
            Edit::Route { legs, .. } => legs.last().and_then(|l| l.points.last().copied()),
            _ => None,
        });
        assert_eq!(end_pt, Some([5.5, 0.0]));

        // 5. Idle vs busy selection recentering:
        //    Idle with selection recenters to selection bounds center; active drag preserves mouse y=1.0.
        assert_eq!(
            super::cursor_step_start_point(Some([5.0, 1.0]), false, false, Some([0.0, 0.0, 10.0, 0.0])),
            Some([5.0, 0.0])
        );
        assert_eq!(
            super::cursor_step_start_point(Some([5.0, 1.0]), false, true, Some([0.0, 0.0, 10.0, 0.0])),
            Some([5.0, 1.0])
        );
    }

    #[test]
    fn dynamic_ratsnest_suppressed_holds_across_sync_and_clears_on_motion() {
        let mut hidden = Some([2.0, 3.0]);
        // Repeated syncs at the same carried delta stay suppressed.
        assert!(super::dynamic_ratsnest_suppressed(&mut hidden, Some([2.0, 3.0])));
        assert!(super::dynamic_ratsnest_suppressed(&mut hidden, Some([2.0, 3.0])));
        assert_eq!(hidden, Some([2.0, 3.0]));
        // Moving to a new delta clears suppression so dynamic lines resume.
        assert!(!super::dynamic_ratsnest_suppressed(&mut hidden, Some([2.5, 3.0])));
        assert_eq!(hidden, None);
        // Ending the move clears suppression too, including when evaluated via the combined show_guides condition
        // (Hide at (0,0) -> Esc (None) -> new move at (0,0) must not stay hidden).
        let show_carried = |hidden: &mut Option<[f64; 2]>, carried: Option<[f64; 2]>| {
            let suppressed = super::dynamic_ratsnest_suppressed(hidden, carried);
            carried.is_some() && !suppressed
        };
        hidden = Some([0.0, 0.0]);
        assert!(!show_carried(&mut hidden, Some([0.0, 0.0])));
        assert!(!show_carried(&mut hidden, None));
        assert_eq!(hidden, None);
        assert!(show_carried(&mut hidden, Some([0.0, 0.0])));
    }

    #[test]
    #[ignore = "real Blood library"]
    fn real_engine_cursor_step_drag_track_advances_from_mouse_position() {
        use super::cursor_step_start_point;
        use crate::editors::tools::{Edit, Mods, Picker, Tools};
        use crate::canvas::XY;
        struct StubPicker;
        impl Picker for StubPicker {
            fn hit(&mut self, _: XY) -> Option<u64> { None }
            fn within(&mut self, _: [f64; 4], _: bool) -> Vec<u64> { vec![] }
            fn connects(&mut self, _: XY) -> bool { false }
        }
        let dir = std::env::temp_dir().join(format!("bp-cursor-drag-track-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("drag.kicad_pcb");
        let pcb = r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (general (thickness 1.6))
  (paper "A4")
  (layers
    (0 "F.Cu" signal)
    (2 "B.Cu" signal)
    (44 "Edge.Cuts" user)
  )
  (setup (pad_to_mask_clearance 0))
  (net 0 "")
  (net 1 "SIG")
  (segment (start 0 0) (end 10 0) (width 0.25) (layer "F.Cu") (net 1) (uuid "00000000-0000-0000-0000-000000000010"))
)"#;
        std::fs::write(&path, pcb).unwrap();
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let scene = doc.scene().unwrap();
        let seg_id = scene.items().iter().map(|i| i.id).find(|&id| id != 0).expect("segment id");
        let sel_bounds = scene.bounds_of(&[seg_id]);

        let mut pick = StubPicker;
        let mods = Mods::default();
        let mut tools = Tools::default();
        tools.selection.insert(seg_id);
        tools.moved_to([5.0, 0.0], [5.0, 0.0], 0.1);
        tools.pick_up(true, false, &mut pick);
        assert!(tools.busy() && tools.drags() && !tools.routing());

        // Mouse moves down 1.0 mm (clearing keyboard_cursor) and drag_along holds & leads at y=1.0:
        tools.moved_to([5.0, 1.0], [5.0, 1.0], 0.1);
        let (ids, at, free) = tools.to_hold().expect("to_hold");
        let held = doc.hold_track(&ids, at, free, tools.alone).unwrap();
        assert!(held.is_some(), "real engine must hold the horizontal F.Cu track");
        tools.take_hold(held);
        let lead1 = doc.drag_lead(tools.has_hold().unwrap(), tools.at(), tools.way).unwrap();
        tools.led(lead1);

        // CursorStep Down (+0.5 mm) after mouse motion: busy=true must NOT jump back to y=0.0!
        let start = cursor_step_start_point(Some([5.0, 1.0]), false, tools.busy(), sel_bounds).unwrap();
        assert_eq!(start, [5.0, 1.0]);
        let target = [start[0], start[1] + 0.5];
        tools.moved_to(target, target, 0.1);
        let lead2 = doc.drag_lead(tools.has_hold().unwrap(), tools.at(), tools.way).unwrap();
        tools.led(lead2);

        // Enter (`cursorClick`) commits Edit::DragTrack to y=1.5 (NOT y=0.5 or generic Edit::Drag):
        let mut edits = tools.down(target, target, 1, mods, &mut pick);
        edits.extend(tools.up(target, &mut pick));
        assert!(!tools.busy());
        assert!(
            edits.iter().any(|e| matches!(e, Edit::DragTrack { to, .. } if (to[1] - 1.5).abs() < 1e-6)),
            "expected Edit::DragTrack to y=1.5, got {edits:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The mouse goes down 0.2 mm beside a corner that lies on the grid: as in KiCad the corner comes along.
    #[test]
    #[ignore = "real Blood library"]
    fn real_engine_mouse_takes_a_track_where_the_grid_does() {
        use crate::editors::tools::{Edit, Mods};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grab.kicad_pcb");
        std::fs::write(&path, r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
            (segment (start 5 10) (end 10 10) (width 0.2) (layer "F.Cu") (net "A") (uuid "50000000-0000-4000-8000-000000000001"))
            (segment (start 10 10) (end 14 14) (width 0.2) (layer "F.Cu") (net "A") (uuid "50000000-0000-4000-8000-000000000002")))"#).unwrap();
        let mut sheet = super::Sheet::new(super::Sheet::load(&path, None).unwrap());
        let filter = crate::ui::SelectionFilterState::default();
        for (mouse, taken) in [([9.8, 10.02], [10., 10.]), ([7.6, 10.02], [7.5, 10.])] {
            let grid = mouse.map(|v: f64| (v * 2.).round() / 2.);
            let (tools, mut pick) = sheet.picking(&filter);
            assert!(tools.down(mouse, grid, 1, Mods::default(), &mut pick).is_empty());
            sheet.tools.moved_to([mouse[0], 11.], [grid[0], 11.], 0.1);
            sheet.drag_along().unwrap();
            let (tools, mut pick) = sheet.picking(&filter);
            let edits = tools.up([grid[0], 11.], &mut pick);
            assert!(matches!(&edits[..], [Edit::DragTrack { from, to, .. }] if *from == taken && *to == [grid[0], 11.]), "{edits:?}");
        }
    }

    #[test]
    #[ignore = "real Blood library"]
    fn real_engine_schematic_cursor_grid_uses_filed_keys() {
        use super::{EditorMode, bulk};
        let dir = std::env::temp_dir().join(format!("bp-sch-cursor-grid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("top.kicad_sch");
        let sch = r#"(kicad_sch
  (version 20250114)
  (generator "eeschema")
  (uuid "00000000-0000-0000-0000-000000000001")
  (paper "A4")
  (lib_symbols
    (symbol "Device:R"
      (property "Reference" "R" (at 0 0 0) (effects (font (size 1.27 1.27))))
      (property "Value" "R" (at 0 -2 0) (effects (font (size 1.27 1.27))))
      (symbol "R_1_1"
        (rectangle (start -1 -2) (end 1 2) (stroke (width 0.254) (type default)) (fill (type none)))
        (pin passive line (at 0 3.81 270) (length 1.81) (name "~" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
      )
    )
  )
  (wire (pts (xy 10 10) (xy 20 10)) (stroke (width 0) (type default)) (uuid "00000000-0000-0000-0000-000000000010"))
  (bus_entry (at 20 10) (size 2.54 2.54) (stroke (width 0) (type default)) (uuid "00000000-0000-0000-0000-000000000011"))
  (symbol (lib_id "Device:R") (at 40 20 0) (unit 1) (in_bom yes) (on_board yes) (uuid "00000000-0000-0000-0000-000000000012")
    (property "Reference" "R1" (at 42 18 0) (effects (font (size 1.27 1.27))))
    (property "Value" "10k" (at 42 22 0) (effects (font (size 1.27 1.27))))
  )
  (netclass_flag "Power" (at 15 10 0) (length 2.54) (effects (font (size 1.27 1.27))) (uuid "00000000-0000-0000-0000-000000000013")
    (property "Netclass" "Power" (at 15 8 0) (effects (font (size 1.27 1.27))))
  )
  (rule_area (polyline (pts (xy 5 5) (xy 25 5) (xy 25 15) (xy 5 15) (xy 5 5)) (stroke (width 0.15) (type dash)) (fill (type none)) (uuid "00000000-0000-0000-0000-000000000014")))
  (polyline (pts (xy 60 10) (xy 70 10) (xy 70 20)) (stroke (width 0.2) (type default)) (uuid "00000000-0000-0000-0000-000000000015"))
)"#;
        std::fs::write(&path, sch).unwrap();
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let scene = doc.scene().unwrap();
        let mut ids: std::collections::BTreeSet<u64> = scene.items().iter().map(|i| i.id).filter(|&id| id != 0).collect();
        ids.extend(scene.pieces.iter().map(|p| p.1));
        let find_key = |doc: &mut crate::engine::Document, want: &str| {
            ids.iter().copied().find(|&id| doc.filed(id).ok().is_some_and(|f| f.key == want))
        };
        let wire_id = find_key(&mut doc, "wire").expect("wire");
        let bus_entry_id = find_key(&mut doc, "bus_entry").expect("bus_entry");
        let sym_id = find_key(&mut doc, "symbol").expect("symbol");
        let prop_id = find_key(&mut doc, "property").expect("property (Reference field)");
        let dir_id = find_key(&mut doc, "netclass_flag").or_else(|| find_key(&mut doc, "directive_label")).expect("directive");
        let area_id = find_key(&mut doc, "rule_area").expect("rule_area");
        let poly_id = find_key(&mut doc, "polyline").expect("polyline");
        let mut ov = bulk::GridOverrides::for_mode(EditorMode::Schematic);
        ov.wires = Some(0.254);
        ov.connected = Some(1.27);
        ov.text = Some(0.254);
        ov.graphics = Some(0.635);
        assert_eq!(super::schematic_selection_cursor_grid(&mut doc, &[wire_id], ov, true, 1.27), 0.254);
        assert_eq!(super::schematic_selection_cursor_grid(&mut doc, &[bus_entry_id], ov, true, 1.27), 0.254);
        assert_eq!(super::schematic_selection_cursor_grid(&mut doc, &[sym_id], ov, true, 1.27), 1.27);
        assert_eq!(super::schematic_selection_cursor_grid(&mut doc, &[prop_id], ov, true, 1.27), 0.254);
        assert_eq!(super::schematic_selection_cursor_grid(&mut doc, &[dir_id], ov, true, 1.27), 1.27);
        assert_eq!(super::schematic_selection_cursor_grid(&mut doc, &[area_id], ov, true, 1.27), 1.27);
        assert_eq!(super::schematic_selection_cursor_grid(&mut doc, &[poly_id], ov, true, 1.27), 0.635);
        assert_eq!(super::schematic_selection_cursor_grid(&mut doc, &[wire_id, sym_id], ov, true, 1.27), 1.27);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Map a schematic item's file key (`Document::filed(id)?.key`) to its effective grid override
/// (`ee_grid_helper.cpp:823-857,881`).
fn schematic_key_grid(key: &str, overrides: bulk::GridOverrides, current_mm: f64) -> f64 {
    match key {
        "wire" | "bus" | "bus_entry" | "junction" => overrides.wires.unwrap_or(current_mm),
        "symbol" | "pin" | "label" | "global_label" | "hierarchical_label" | "netclass_flag"
        | "directive_label" | "rule_area" | "sheet" | "no_connect" => {
            overrides.connected.unwrap_or(current_mm)
        }
        "text" | "property" => overrides.text.unwrap_or(current_mm),
        "text_box" | "polyline" | "line" | "rectangle" | "circle" | "arc" | "bezier" | "image" => {
            overrides.graphics.unwrap_or(current_mm)
        }
        _ => current_mm,
    }
}

/// Resolve the schematic keyboard cursor grid from real `Document::filed(id)?.key` values,
/// taking the maximum effective spacing across selected items.
fn schematic_selection_cursor_grid(
    doc: &mut Document,
    selection: &[u64],
    overrides: bulk::GridOverrides,
    overrides_on: bool,
    current_mm: f64,
) -> f64 {
    if !overrides_on || selection.is_empty() {
        return current_mm;
    }
    let mut best: f64 = 0.0;
    for &id in selection {
        let g = doc
            .filed(id)
            .ok()
            .map(|f| schematic_key_grid(&f.key, overrides, current_mm))
            .unwrap_or(current_mm);
        best = best.max(g);
    }
    if best > 0.0 { best } else { current_mm }
}

/// Resolve the grid step for keyboard cursor control from the active selection when grid overrides
/// are enabled (`grid_helper.cpp:494-507`), taking the maximum effective spacing across selected items
/// (where a disabled/blank category override contributes `current_mm` and never falls through).
fn selection_cursor_grid(
    mode: EditorMode,
    scene: &Scene,
    selection: &[u64],
    overrides: bulk::GridOverrides,
    overrides_on: bool,
    current_mm: f64,
) -> f64 {
    if !overrides_on || selection.is_empty() {
        return current_mm;
    }
    let sel: HashSet<u64> = selection.iter().copied().collect();
    let mut by_id: HashMap<u64, u16> = HashMap::new();
    let items = scene.items();
    for (i, item) in items.iter().enumerate() {
        if sel.contains(&item.id) {
            *by_id.entry(item.id).or_default() |= scene.classes.get(i).copied().unwrap_or(0);
        }
    }
    for &(shape_idx, piece_id) in scene.pieces.iter() {
        if sel.contains(&piece_id) {
            *by_id.entry(piece_id).or_default() |= scene.classes.get(shape_idx as usize).copied().unwrap_or(0);
        }
    }
    if by_id.is_empty() {
        return current_mm;
    }
    let mut best: f64 = 0.0;
    for cls in by_id.into_values() {
        let item_grid = if mode == EditorMode::Pcb {
            if cls & canvas::class::VIAS != 0 {
                overrides.vias.unwrap_or(current_mm)
            } else if cls & canvas::class::TRACKS != 0 {
                overrides.tracks.unwrap_or(current_mm)
            } else if cls & (canvas::class::PADS | canvas::class::FRONT | canvas::class::BACK) != 0 {
                overrides.connected.unwrap_or(current_mm)
            } else if cls & (canvas::class::TEXT | canvas::class::REFERENCES | canvas::class::VALUES) != 0 {
                overrides.text.unwrap_or(current_mm)
            } else if cls & canvas::class::ZONES != 0 {
                current_mm
            } else {
                overrides.graphics.unwrap_or(current_mm)
            }
        } else if cls & (canvas::class::TEXT | canvas::class::REFERENCES | canvas::class::VALUES | canvas::class::DIRECTIVES) != 0 {
            overrides.text.unwrap_or(current_mm)
        } else if cls & canvas::class::TRACKS != 0 {
            overrides.wires.unwrap_or(current_mm)
        } else if cls & (canvas::class::FRONT | canvas::class::BACK | canvas::class::PADS) != 0 {
            overrides.connected.unwrap_or(current_mm)
        } else {
            overrides.graphics.unwrap_or(current_mm)
        };
        best = best.max(item_grid);
    }
    if best > 0.0 { best } else { current_mm }
}

#[cfg(test)]
mod editor_for_tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn editor_for_matches_kicad_extensions_case_insensitively() {
        assert_eq!(editor_for(Path::new("LM1117-3.3.KICAD_MOD")), Ok(EditorMode::Footprint));
        assert_eq!(editor_for(Path::new("X.KiCad_Sym")), Ok(EditorMode::Symbol));
        assert_eq!(editor_for(Path::new("board.KICAD_PCB")), Ok(EditorMode::Pcb));
        assert_eq!(editor_for(Path::new("sheet.KiCad_Sch")), Ok(EditorMode::Schematic));
        assert!(editor_for(Path::new("LM1117-3.3")).is_err());
    }

    #[test]
    fn resolve_symbol_lib_id_for_sheet_handles_ancestors_shadowing_and_embedded_diff() {
        let dir = std::env::temp_dir().join(format!("bp-add-sym-libid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sub = dir.join("sub");
        let outside = dir.join("outside");
        let symdir = dir.join("Pack.kicad_symdir");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&symdir).unwrap();
        let packed = dir.join("Vendor.kicad_sym");
        let unreg = outside.join("Unregistered.kicad_sym");
        let unpacked_leaf = symdir.join("Leaf.kicad_sym");
        std::fs::write(&packed, "(kicad_symbol_lib)").unwrap();
        std::fs::write(&unreg, "(kicad_symbol_lib)").unwrap();
        std::fs::write(&unpacked_leaf, "(kicad_symbol_lib)").unwrap();

        // Project sym-lib-table in ancestor dir `dir/` is found from child sheet dir `dir/sub/`.
        std::fs::write(
            dir.join("sym-lib-table"),
            r#"(sym_lib_table
                (lib (name "Local")(type "KiCad")(uri "${KIPRJMOD}/Vendor.kicad_sym")(options "")(descr ""))
                (lib (name "TeamPack")(type "KiCad")(uri "${KIPRJMOD}/Pack.kicad_symdir")(options "")(descr ""))
            )"#,
        )
        .unwrap();

        assert_eq!(
            resolve_symbol_lib_id_for_sheet(&sub, &packed, "R_Small").unwrap(),
            "Local:R_Small"
        );
        assert_eq!(
            resolve_symbol_lib_id_for_sheet(&sub, &unpacked_leaf, "Leaf").unwrap(),
            "TeamPack:Leaf"
        );
        // Unregistered library must be refused (no silent stem fallback).
        assert!(resolve_symbol_lib_id_for_sheet(&sub, &unreg, "X").is_err());

        // Embedded older copy vs newer saved library -> refused; identical copy -> ok.
        let old_sch = crate::editors::sexpr::parse(
            r#"(kicad_sch (version 20241209) (lib_symbols
                (symbol "Local:R_Small"
                    (in_bom yes)
                    (on_board yes)
                    (property "Reference" "R" (at 0 0 0) (id 0))
                    (property "Value" "R_Small" (at 0 0 0) (id 1))
                    (property "Datasheet" "~" (at 0 0 0) (id 2))
                    (property "Vendor" "~" (at 0 0 0) (id 3))
                    (symbol "R_Small_1_1"
                        (pin passive line (at 0 2.54 270) (length 1.27) (name "~") (number "1"))
                    )
                )
            ))"#,
        )
        .unwrap();
        // Equivalent modern library: "~" on every field (including custom) and pin name/number
        // in <20250318 schematic equals "" in 20261130 library; missing default flags match.
        let same_lib = crate::editors::sexpr::parse(
            r#"(symbol "R_Small"
                (in_pos_files yes)
                (duplicate_pin_numbers_are_jumpers no)
                (embedded_fonts no)
                (property "Reference" "R" (at 0 0 0) (show_name no) (do_not_autoplace no) (hide no))
                (property "Value" "R_Small" (at 0 0 0))
                (property "Datasheet" "" (at 0 0 0))
                (property "Vendor" "" (at 0 0 0))
                (symbol "R_Small_1_1"
                    (pin passive line (at 0 2.54 270) (length 1.27) (name "") (number "1"))
                )
            )"#,
        )
        .unwrap();
        assert!(check_embedded_symbol_matches(&old_sch, "Local:R_Small", &same_lib, 20261130).is_ok());

        // KiCad-saved PWR_FLAG with empty PWR_FLAG_1_1, (power global), and property-level (hide yes)
        // must match stock (power) with effects-level hide and no empty unit.
        let pwr_sch = crate::editors::sexpr::parse(
            r##"(kicad_sch (version 20261130) (lib_symbols
                (symbol "power:PWR_FLAG"
                    (power global)
                    (in_bom yes)
                    (on_board yes)
                    (in_pos_files yes)
                    (embedded_fonts no)
                    (property "Reference" "#FLG" (at 0 0 0) (effects (font (size 1.27 1.27))) (hide yes))
                    (symbol "PWR_FLAG_0_1"
                        (pin power_out line (at 0 0 90) (length 0) (name "pwr") (number "1"))
                    )
                    (symbol "PWR_FLAG_1_1")
                )
            ))"##,
        )
        .unwrap();
        let pwr_lib = crate::editors::sexpr::parse(
            r##"(symbol "PWR_FLAG"
                (power)
                (property "Reference" "#FLG" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
                (symbol "PWR_FLAG_0_1"
                    (pin power_out line (at 0 0 90) (length 0) (name "pwr") (number "1"))
                )
            )"##,
        )
        .unwrap();
        assert!(check_embedded_symbol_matches(&pwr_sch, "power:PWR_FLAG", &pwr_lib, 20261130).is_ok());

        // Empty unit 2 (`X_2_1`) changes unit count from 1 to 2 and MUST refuse against a 1-unit embedded copy.
        let one_unit_sch = crate::editors::sexpr::parse(
            r#"(kicad_sch (version 20261130) (lib_symbols
                (symbol "Local:X"
                    (symbol "X_0_1" (pin passive line (at 0 0 0) (length 1) (name "A") (number "1")))
                )
            ))"#,
        )
        .unwrap();
        let two_unit_lib = crate::editors::sexpr::parse(
            r#"(symbol "X"
                (symbol "X_0_1" (pin passive line (at 0 0 0) (length 1) (name "A") (number "1")))
                (symbol "X_2_1")
            )"#,
        )
        .unwrap();
        assert!(check_embedded_symbol_matches(&one_unit_sch, "Local:X", &two_unit_lib, 20261130).is_err());

        // Every placement-relevant change must be refused:
        // Reference R -> U, in_bom yes -> no, deleted Vendor, hidden pin 1, literal "~" in modern lib.
        for changed in [
            r#"(symbol "R_Small" (property "Reference" "U" (at 0 0 0)) (property "Value" "R_Small" (at 0 0 0)) (property "Datasheet" "" (at 0 0 0)) (property "Vendor" "" (at 0 0 0)) (symbol "R_Small_1_1" (pin passive line (at 0 2.54 270) (length 1.27) (name "") (number "1"))))"#,
            r#"(symbol "R_Small" (in_bom no) (property "Reference" "R" (at 0 0 0)) (property "Value" "R_Small" (at 0 0 0)) (property "Datasheet" "" (at 0 0 0)) (property "Vendor" "" (at 0 0 0)) (symbol "R_Small_1_1" (pin passive line (at 0 2.54 270) (length 1.27) (name "") (number "1"))))"#,
            r#"(symbol "R_Small" (property "Reference" "R" (at 0 0 0)) (property "Value" "R_Small" (at 0 0 0)) (property "Datasheet" "" (at 0 0 0)) (symbol "R_Small_1_1" (pin passive line (at 0 2.54 270) (length 1.27) (name "") (number "1"))))"#,
            r#"(symbol "R_Small" (property "Reference" "R" (at 0 0 0)) (property "Value" "R_Small" (at 0 0 0)) (property "Datasheet" "" (at 0 0 0)) (property "Vendor" "" (at 0 0 0)) (symbol "R_Small_1_1" (pin passive line (at 0 2.54 270) (length 1.27) (hide yes) (name "") (number "1"))))"#,
            r#"(symbol "R_Small" (property "Reference" "R" (at 0 0 0)) (property "Value" "R_Small" (at 0 0 0)) (property "Datasheet" "" (at 0 0 0)) (property "Vendor" "" (at 0 0 0)) (symbol "R_Small_1_1" (pin passive line (at 0 2.54 270) (length 1.27) (name "~") (number "1"))))"#,
        ] {
            let parsed = crate::editors::sexpr::parse(changed).unwrap();
            assert!(
                check_embedded_symbol_matches(&old_sch, "Local:R_Small", &parsed, 20261130).is_err(),
                "expected mismatch for {changed}"
            );
        }
        assert!(check_embedded_symbol_matches(&old_sch, "Local:Other", &same_lib, 20261130).is_ok());

        // Footprint board-insert table lookup: registered resolves, unregistered outside table refuses.
        let pretty = dir.join("MyFp.pretty");
        let outside_pretty = outside.join("Unreg.pretty");
        std::fs::create_dir_all(&pretty).unwrap();
        std::fs::create_dir_all(&outside_pretty).unwrap();
        let fp_reg = pretty.join("QFN8.kicad_mod");
        let fp_unreg = outside_pretty.join("Loose.kicad_mod");
        std::fs::write(&fp_reg, r#"(footprint "QFN8")"#).unwrap();
        std::fs::write(&fp_unreg, r#"(footprint "Loose")"#).unwrap();
        std::fs::write(
            dir.join("fp-lib-table"),
            r#"(fp_lib_table (lib (name "LocalFp")(type "KiCad")(uri "${KIPRJMOD}/MyFp.pretty")(options "")(descr "")))"#,
        )
        .unwrap();
        assert_eq!(
            resolve_footprint_lib_id_for_board(&dir, &fp_reg).unwrap(),
            "LocalFp:QFN8"
        );
        assert!(resolve_footprint_lib_id_for_board(&dir, &fp_unreg).is_err());

        // Active placement mode must block a second insert even before the first click,
        // and allow insert again after Esc/cancel.
        let mut tools = Tools::default();
        assert!(!sheet_busy_for_insert(&tools));
        tools.set_mode(Mode::PlaceFootprint("LocalFp:QFN8".into()));
        assert!(sheet_busy_for_insert(&tools));
        tools.cancel();
        assert!(!sheet_busy_for_insert(&tools));
        tools.set_mode(Mode::PlaceSymbol("Local:R_Small".into()));
        assert!(sheet_busy_for_insert(&tools));
        tools.cancel();
        assert!(!sheet_busy_for_insert(&tools));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_library_table_and_open_targets_handles_project_global_and_unsaved() {
        let root = std::env::temp_dir().join(format!(
            "kb_lib_table_open_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let pretty = proj.join("Local.pretty");
        let standalone = root.join("standalone");
        std::fs::create_dir_all(&pretty).unwrap();
        std::fs::create_dir_all(&standalone).unwrap();
        std::fs::write(proj.join("demo.kicad_pro"), "{}").unwrap();
        let fp = pretty.join("R.kicad_mod");
        std::fs::write(&fp, "(footprint \"R\")").unwrap();
        let loose = standalone.join("Parts.kicad_sym");
        std::fs::write(&loose, "(kicad_symbol_lib)").unwrap();
        let global_path = root.join("global").join("sym-lib-table");

        let bounded_nearest = |dir: &Path| {
            dir.ancestors()
                .take_while(|d| d.starts_with(&root))
                .find(|d| dir_has_kicad_pro(d))
                .map(Path::to_path_buf)
        };

        // Sheet in subfolder of loaded project resolves to project root, NOT subfolder.
        let sub = proj.join("sheets");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(
            resolve_library_table_path_with(
                "sym-lib-table",
                Some(&sub),
                Some(&proj),
                None,
                bounded_nearest,
                || Ok(global_path.clone()),
            )
            .unwrap(),
            proj.join("sym-lib-table")
        );
        // Sheet opened from ANOTHER project outside loaded project resolves to that project's root.
        let other_proj = root.join("other_proj");
        let other_sub = other_proj.join("sub");
        std::fs::create_dir_all(&other_sub).unwrap();
        std::fs::write(other_proj.join("other.kicad_pro"), "{}").unwrap();
        assert_eq!(
            resolve_library_table_path_with(
                "sym-lib-table",
                Some(&other_sub),
                Some(&proj),
                None,
                bounded_nearest,
                || Ok(global_path.clone()),
            )
            .unwrap(),
            other_proj.join("sym-lib-table")
        );
        // Library inside a project folder (grandparent has .kicad_pro) picks project table.
        assert_eq!(
            resolve_library_table_path_with(
                "fp-lib-table",
                None,
                None,
                Some(&fp),
                bounded_nearest,
                || Ok(global_path.clone()),
            )
            .unwrap(),
            proj.join("fp-lib-table")
        );
        // Standalone library with no .kicad_pro file (even if a directory ends in .kicad_pro)
        // falls back to global table, immune to stray .kicad_pro files above `root`.
        std::fs::create_dir_all(standalone.join("fake.kicad_pro")).unwrap();
        assert_eq!(
            resolve_library_table_path_with(
                "sym-lib-table",
                None,
                None,
                Some(&loose),
                bounded_nearest,
                || Ok(global_path.clone()),
            )
            .unwrap(),
            global_path
        );

        // Text editor command resolution respects KiCad setting, $VISUAL/$EDITOR, and platform defaults.
        use super::symbol_browser::HostPlatform;
        assert_eq!(
            resolve_text_editor_command(
                Some("/usr/bin/open -e"),
                Some("vim"),
                None,
                HostPlatform::Linux
            )
            .unwrap(),
            ("/usr/bin/open".into(), vec!["-e".into()])
        );
        assert_eq!(
            resolve_text_editor_command(
                Some("\"/opt/My Editor/ed\" --wait"),
                None,
                None,
                HostPlatform::Linux
            )
            .unwrap(),
            ("/opt/My Editor/ed".into(), vec!["--wait".into()])
        );
        assert_eq!(
            resolve_text_editor_command(
                Some(r"C:\Program Files\Notepad++\notepad++.exe"),
                None,
                None,
                HostPlatform::Windows
            )
            .unwrap(),
            (r"C:\Program Files\Notepad++\notepad++.exe".into(), Vec::new())
        );
        // Existing file path with spaces stays unsplit on Linux/macOS too.
        let spaced_ed = root.join("my editor");
        std::fs::write(&spaced_ed, "#!/bin/sh\n").unwrap();
        let spaced_str = spaced_ed.to_string_lossy().into_owned();
        assert_eq!(
            resolve_text_editor_command(Some(&spaced_str), None, None, HostPlatform::Linux)
                .unwrap(),
            (spaced_str, Vec::new())
        );
        assert_eq!(
            resolve_text_editor_command(None, None, Some("code -w"), HostPlatform::Linux).unwrap(),
            ("code".into(), vec!["-w".into()])
        );
        assert_eq!(
            resolve_text_editor_command(None, None, None, HostPlatform::MacOs).unwrap(),
            ("/usr/bin/open".into(), vec!["-e".into()])
        );
        assert_eq!(
            resolve_text_editor_command(None, None, None, HostPlatform::Windows).unwrap(),
            ("notepad.exe".into(), Vec::new())
        );
        assert!(resolve_text_editor_command(None, None, None, HostPlatform::Linux).is_err());

        // Open Directory / Open With Text Editor resolve existing paths and refuse unsaved ones.
        assert_eq!(resolve_library_open_target(&fp, true).unwrap(), pretty);
        assert_eq!(resolve_library_open_target(&fp, false).unwrap(), fp);
        let unsaved = root.join("missing").join("New.kicad_sym");
        assert!(resolve_library_open_target(&unsaved, true).is_err());
        assert!(resolve_library_open_target(&unsaved, false).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn direct_copper_layer_switch_checks_stack_and_palette_ids() {
        let two_layer = vec![
            LayerInfo { id: 0, name: "F.Cu".into(), color: 0, copper: true },
            LayerInfo { id: 2, name: "B.Cu".into(), color: 0, copper: true },
            LayerInfo { id: 32, name: "F.SilkS".into(), color: 0, copper: false },
        ];
        assert_eq!(direct_copper_layer_target(Command::FrontLayer, &two_layer), Ok("F.Cu".into()));
        assert_eq!(direct_copper_layer_target(Command::BackLayer, &two_layer), Ok("B.Cu".into()));
        assert!(direct_copper_layer_target(Command::InnerLayer(1), &two_layer).is_err());
        assert!(direct_copper_layer_target(Command::InnerLayer(0), &two_layer).is_err());
        assert!(direct_copper_layer_target(Command::InnerLayer(31), &two_layer).is_err());

        let four_layer = vec![
            LayerInfo { id: 0, name: "F.Cu".into(), color: 0, copper: true },
            LayerInfo { id: 4, name: "In1.Cu".into(), color: 0, copper: true },
            LayerInfo { id: 6, name: "In2.Cu".into(), color: 0, copper: true },
            LayerInfo { id: 2, name: "B.Cu".into(), color: 0, copper: true },
            // Non-copper layer with a colliding name must not match.
            LayerInfo { id: 99, name: "In3.Cu".into(), color: 0, copper: false },
        ];
        assert_eq!(direct_copper_layer_target(Command::InnerLayer(1), &four_layer), Ok("In1.Cu".into()));
        assert_eq!(direct_copper_layer_target(Command::InnerLayer(2), &four_layer), Ok("In2.Cu".into()));
        assert!(direct_copper_layer_target(Command::InnerLayer(3), &four_layer).is_err());

        // Palette IDs map to FrontLayer, BackLayer, and InnerLayer(1..=30).
        assert!(matches!(palette("view.layer_top"), Some(Entry::Run(Command::FrontLayer))));
        assert!(matches!(palette("view.layer_bottom"), Some(Entry::Run(Command::BackLayer))));
        assert!(matches!(palette("view.layer_inner_1"), Some(Entry::Run(Command::InnerLayer(1)))));
        assert!(matches!(palette("view.layer_inner_30"), Some(Entry::Run(Command::InnerLayer(30)))));
        for bad in ["view.layer_inner_0", "view.layer_inner_01", "view.layer_inner_31", "view.layer_inner_x"] {
            assert!(palette(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_new_sheet_has_the_fast_grids_of_its_kind() {
        let dir = tempfile::tempdir().unwrap();
        let of = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            super::Sheet::new(super::Sheet::load(&path, None).unwrap())
        };
        let mut sch = of("a.kicad_sch", r#"(kicad_sch (version 20250114) (generator "eeschema") (uuid "00000000-0000-4000-8000-000000000001") (paper "A4") (lib_symbols))"#);
        assert_eq!((sch.view.fast_grid_1, sch.view.fast_grid_2), (1.27, 0.635));
        assert_eq!([sch.view.cycle_fast_grid(), sch.view.cycle_fast_grid()], [1.27, 0.635]);
        // What was set on one sheet holds on the next, and not on a board.
        let mut kept = super::KeptGrids::default();
        let mut other = of("b.kicad_sch", r#"(kicad_sch (version 20250114) (generator "eeschema") (uuid "00000000-0000-4000-8000-000000000002") (paper "A4") (lib_symbols))"#);
        let mut board = of("b.kicad_pcb", r#"(kicad_pcb (version 20261031) (generator "pcbnew") (layers (0 "F.Cu" signal) (2 "B.Cu" signal)))"#);
        kept.put_on(&mut other, EditorMode::Schematic);
        assert_eq!((other.view.fast_grid_1, other.view.fast_grid_2), (1.27, 0.635));
        (other.view.fast_grid_1, other.view.fast_grid_2, other.view.grid_overrides) = (0.254, 0.508, true);
        other.grid_overrides.wires = Some(0.3);
        kept.take_from(&other, EditorMode::Schematic, other.view.grid_mm).unwrap();
        let mut next = of("c.kicad_sch", r#"(kicad_sch (version 20250114) (generator "eeschema") (uuid "00000000-0000-4000-8000-000000000003") (paper "A4") (lib_symbols))"#);
        kept.put_on(&mut next, EditorMode::Schematic);
        assert_eq!((next.view.fast_grid_1, next.view.fast_grid_2, next.view.grid_overrides), (0.254, 0.508, true));
        assert_eq!(next.grid_overrides, other.grid_overrides);
        kept.put_on(&mut board, EditorMode::Pcb);
        assert_eq!((board.view.fast_grid_1, board.view.fast_grid_2, board.view.grid_overrides), (0.5, 0.25, false));
        // Edit Grids changes them, and they stay when the file is read again.
        (sch.view.fast_grid_1, sch.view.fast_grid_2, sch.view.grid_overrides) = (0.254, 0.508, true);
        sch.grid_overrides.wires = Some(0.3);
        let read = super::Sheet::load(sch.doc.path(), None).unwrap();
        sch.take_over(read);
        assert_eq!([sch.view.cycle_fast_grid(), sch.view.cycle_fast_grid()], [0.254, 0.508]);
        assert!(sch.view.grid_overrides && sch.grid_overrides.wires == Some(0.3));
        let pcb = of("a.kicad_pcb", r#"(kicad_pcb (version 20261031) (generator "pcbnew") (layers (0 "F.Cu" signal) (2 "B.Cu" signal)))"#);
        assert_eq!((pcb.view.fast_grid_1, pcb.view.fast_grid_2), (0.5, 0.25));
    }

    #[test]
    fn a_fill_after_an_edit_gives_way_to_an_undo_only() {
        // `joins` is None for teardrops of tracks alone, and that makes no difference.
        let after = |redo| super::AfterEdit { joins: None, redo, around: None };
        assert!(!after(None).undone_since(None) && after(None).undone_since(Some(4)));
        // It could be redone before, and still can or no longer: nothing was undone.
        assert!(!after(Some(4)).undone_since(Some(4)) && !after(Some(4)).undone_since(None));
        assert!(after(Some(4)).undone_since(Some(3)));
    }

    #[test]
    fn fill_completion_warning_preserves_unruled_caution() {
        let ov = "Filled selected zone(s). B on F.Cu now overlaps it. Select those too, or use Fill All Zones.";
        let both = KicadBloodPane::fill_completion_warning(true, false, Some(ov));
        assert!(both.starts_with(ov));
        assert!(both.contains("Filled without project clearance rules. Refill in KiCad and run DRC before fabrication."));
        assert_eq!(
            KicadBloodPane::fill_completion_warning(true, true, Some(ov)),
            format!("{ov} Run DRC afterwards.")
        );
        assert!(KicadBloodPane::fill_completion_warning(true, true, None).contains("Selected zone(s) filled."));
        assert!(KicadBloodPane::fill_completion_warning(true, false, None).contains("without project clearance rules"));
        assert!(KicadBloodPane::fill_completion_warning(false, true, None).contains("Zones filled."));
        assert!(KicadBloodPane::fill_completion_warning(false, false, None).contains("without project clearance rules"));
    }

    #[test]
    fn trackpad_pinch_and_scroll_follow_input_prefs() {
        let prefs = CanvasInputPrefs::default();
        // Trackpad two-finger scroll pans with GPUI pixel deltas directly (natural scrolling preserved).
        assert_eq!(resolve_scroll(prefs, false, false, false, false, 18.0, -24.0), ScrollStep::Pan([18.0, -24.0]));
        // Ctrl/Cmd + trackpad scroll zooms smoothly.
        let ScrollStep::Zoom(z_in) = resolve_scroll(prefs, false, true, false, false, 0.0, 20.0) else {
            panic!("expected Zoom on ctrl+trackpad scroll");
        };
        assert!(z_in > 1.0 && z_in < 1.1);
        // Trackpad pinch zooms in for positive delta, out for negative delta, and respects invert_zoom / pinch_zoom.
        assert!(resolve_pinch(prefs, 0.12).unwrap() > 1.1);
        assert!(resolve_pinch(prefs, -0.12).unwrap() < 0.9);
        assert_eq!(resolve_pinch(CanvasInputPrefs { pinch_zoom: false, ..prefs }, 0.2), None);
        let inv = CanvasInputPrefs { invert_zoom: true, invert_pan: true, ..prefs };
        assert!(resolve_pinch(inv, 0.2).unwrap() < 1.0);
        assert_eq!(resolve_scroll(inv, false, false, false, false, 18.0, -24.0), ScrollStep::Pan([-18.0, 24.0]));
        // Mouse wheel lines: plain zooms, Shift pans vertically (even when OS converts Shift+wheel to horizontal x), Ctrl pans horizontally.
        assert!(matches!(resolve_scroll(prefs, false, false, false, true, 0.0, 1.0), ScrollStep::Zoom(f) if f > 1.0));
        assert_eq!(resolve_scroll(prefs, true, false, false, true, -1.0, 0.0), ScrollStep::Pan([0.0, -40.0]));
        assert_eq!(resolve_scroll(prefs, false, true, false, true, 0.0, 2.0), ScrollStep::Pan([80.0, 0.0]));
    }

    #[test]
    fn design_block_project_dir_finds_parent_kicad_pro_from_subfolder_sheet() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("proj");
        let sub = proj.join("sheets/power");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(proj.join("demo.kicad_pro"), "{}").unwrap();
        let child = sub.join("reg.kicad_sch");
        std::fs::write(&child, "(kicad_sch)").unwrap();

        assert_eq!(
            resolve_design_block_project_dir(None, Some(&child)),
            Some(proj.clone())
        );
        assert_eq!(
            resolve_design_block_project_dir(Some(&proj.join("demo.kicad_pro")), Some(&child)),
            Some(proj)
        );
    }

    #[test]
    #[ignore = "requires the real Blood library"]
    fn real_engine_expand_group_selection_survives_refresh_and_keeps_only_group_leaves() {
        let dir = tempfile::tempdir().unwrap();
        let pcb = dir.path().join("sel_group.kicad_pcb");
        std::fs::write(
            &pcb,
            r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0")
              (general (thickness 1.6)) (paper "A4")
              (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user))
              (setup (pad_to_mask_clearance 0))
              (segment (start 10 10) (end 20 10) (width 0.25) (layer "F.Cu") (net 0) (uuid "11111111-0000-4000-8000-000000000001"))
              (segment (start 10 15) (end 20 15) (width 0.25) (layer "F.Cu") (net 0) (uuid "11111111-0000-4000-8000-000000000002"))
              (segment (start 10 25) (end 20 25) (width 0.25) (layer "F.Cu") (net 0) (uuid "11111111-0000-4000-8000-000000000003"))
              (group "G" (uuid "11111111-0000-4000-8000-000000000099")
                (members "11111111-0000-4000-8000-000000000001" "11111111-0000-4000-8000-000000000002")))"#,
        )
        .unwrap();
        let mut sheet = super::Sheet::new(super::Sheet::load(&pcb, None).unwrap());
        let id1 = sheet.doc.find("11111111-0000-4000-8000-000000000001").unwrap();
        let id2 = sheet.doc.find("11111111-0000-4000-8000-000000000002").unwrap();
        let id3 = sheet.doc.find("11111111-0000-4000-8000-000000000003").unwrap();
        let gid = sheet.doc.find("11111111-0000-4000-8000-000000000099").unwrap();

        // Group ID in `made`: expands to group's visible leaves and survives Sheet::refresh().
        sheet.tools.selection = KicadBloodPane::expand_group_selection(&mut sheet.doc, &[gid]).into_iter().collect();
        sheet.refresh().unwrap();
        assert_eq!(sheet.tools.selection.len(), 2);
        assert!(sheet.tools.selection.contains(&id1) && sheet.tools.selection.contains(&id2));
        assert!(!sheet.tools.selection.contains(&id3) && !sheet.tools.selection.contains(&gid));

        // Non-group item ID in `made`: stays unchanged.
        sheet.tools.selection = KicadBloodPane::expand_group_selection(&mut sheet.doc, &[id3]).into_iter().collect();
        sheet.refresh().unwrap();
        assert_eq!(sheet.tools.selection.len(), 1);
        assert!(sheet.tools.selection.contains(&id3));
    }

    #[test]
    fn specctra_import_together_single_undo_and_atomic_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ses_undo.kicad_pcb");
        let pcb = r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (general (thickness 1.6))
  (paper "A4")
  (layers
    (0 "F.Cu" signal)
    (2 "B.Cu" signal)
    (44 "Edge.Cuts" user)
  )
  (setup (pad_to_mask_clearance 0))
  (net 0 "")
  (net 1 "SIG")
  (footprint "R_0603"
    (layer "F.Cu")
    (uuid "00000000-0000-0000-0000-000000000001")
    (at 10 10)
    (property "Reference" "R1" (at 0 0 0) (layer "F.SilkS") (uuid "00000000-0000-0000-0000-000000000002"))
    (property "Value" "10k" (at 0 1 0) (layer "F.Fab") (uuid "00000000-0000-0000-0000-000000000003"))
  )
  (segment (start 0 0) (end 10 0) (width 0.25) (layer "F.Cu") (net 1) (uuid "00000000-0000-0000-0000-000000000010"))
)"#;
        std::fs::write(&path, pcb).unwrap();
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let fp_id = doc.find("00000000-0000-0000-0000-000000000001").unwrap();
        let seg_id = doc.find("00000000-0000-0000-0000-000000000010").unwrap();
        let orig_text = doc.text().unwrap();
        let orig_last = doc.history().last();

        // 1. Delete + Move + Rotate + Paste inside steps::together -> ONE Undo restores all, ONE Redo reapplies all.
        let paste_clip = "(kicad_pcb (version 20261031) (segment (start 1 2) (end 5 2) (width 0.25) (layer \"F.Cu\") (net \"SIG\") (uuid \"00000000-0000-0000-0000-000000000020\")))".to_string();
        let batch = vec![
            Edit::Delete { ids: vec![seg_id] },
            Edit::Move { ids: vec![fp_id], delta: [2.0, 1.0] },
            Edit::Rotate { ids: vec![fp_id], center: [12.0, 11.0], degrees: 90.0 },
            Edit::Paste { text: paste_clip, from: [0.; 2], to: [0.; 2], numbers: None },
        ];
        {
            let _turn = crate::engine::person_turn();
            crate::engine::steps::together(|| {
                for edit in &batch {
                    doc.apply(edit).unwrap();
                }
            });
        }
        let after_import = doc.text().unwrap();
        assert_ne!(after_import, orig_text);
        assert!(after_import.contains("(start 1 2)") && after_import.contains("(end 5 2)"));
        assert!(!after_import.contains("00000000-0000-0000-0000-000000000010"));

        let step = doc.history().at(false).expect("grouped step id");
        assert_ne!(Some(step), orig_last);
        // Simulate pane/history.rs single Undo action (undoes all entries sharing `step`).
        while doc.history().at(false) == Some(step) {
            doc.undo().unwrap();
        }
        assert_eq!(doc.text().unwrap(), orig_text, "one Undo step must restore the entire pre-import board");
        assert_eq!(doc.history().last(), orig_last);

        // Simulate pane/history.rs single Redo action (reapplies all entries sharing `step`).
        assert_eq!(doc.history().at(true), Some(step));
        while doc.history().at(true) == Some(step) {
            doc.redo().unwrap();
        }
        assert_eq!(doc.text().unwrap(), after_import, "one Redo step must reapply the entire import");

        // Undo back to clean baseline before testing mid-batch error rollback.
        while doc.history().at(false) == Some(step) {
            doc.undo().unwrap();
        }
        assert_eq!(doc.text().unwrap(), orig_text);
        let baseline_last = doc.history().last();

        // 2. Forced error after Delete + Move -> rollback restores original text, selection,
        //    history().last(), and leaves no Redo of the failed import.
        let fp_id = doc.find("00000000-0000-0000-0000-000000000001").unwrap();
        let seg_id = doc.find("00000000-0000-0000-0000-000000000010").unwrap();
        let mut selection: std::collections::HashSet<u64> = [fp_id].into_iter().collect();
        let saved_selection = selection.clone();
        selection.clear();
        let failing_batch = vec![
            Edit::Delete { ids: vec![seg_id] },
            Edit::Move { ids: vec![fp_id], delta: [3.0, -2.0] },
            Edit::Move { ids: vec![999_999_999], delta: [1.0, 0.0] },
        ];
        let err = {
            let _turn = crate::engine::person_turn();
            crate::engine::steps::together(|| {
                for edit in &failing_batch {
                    if let Err(e) = doc.apply(edit) {
                        rollback_together_step(&mut doc, baseline_last).unwrap();
                        selection = saved_selection.clone();
                        return Err(e);
                    }
                }
                Ok(())
            })
        };
        assert!(err.is_err(), "invalid item id must fail mid-batch");
        assert_eq!(doc.text().unwrap(), orig_text, "failed batch must restore original board text");
        assert_eq!(doc.history().last(), baseline_last, "failed batch must restore history().last()");
        assert_eq!(doc.history().at(true), None, "take_back must leave no Redo of the failed import");
        assert_eq!(selection, [fp_id].into_iter().collect(), "failed batch must restore pre-import selection");
    }

    #[test]
    fn convert_image_to_outlines_form_maps_aliases_to_canonical_and_rejects_empty() {
        let brd = crate::editors::sexpr::parse(
            r#"(kicad_pcb (layers (0 "F.Cu" signal) (5 "F.SilkS" user "F.Silkscreen") (36 "B.SilkS" user)))"#,
        )
        .unwrap();
        let entries = crate::engine::image_outlines::board_layer_table(&brd);
        assert!(
            !entries
                .iter()
                .any(|(c, d)| c == "Holes" || d == "Holes" || c == "Zone outlines" || d == "Zone outlines")
        );
        let form = bulk::Form::convert_image_to_outlines_form(
            true,
            PathBuf::from("demo.kicad_pcb"),
            1,
            "00000000-0000-0000-0000-000000000001".into(),
            entries,
            1,
        );
        let (frac, inv, layer) = form.convert_image_to_outlines_values().unwrap();
        assert!((frac - 0.5).abs() < 1e-9);
        assert!(!inv);
        // Display alias is "F.Silkscreen", but serialized canonical layer MUST be "F.SilkS".
        assert_eq!(layer.as_deref(), Some("F.SilkS"));

        // Empty layer table on a board must refuse cleanly instead of falling back to an unchecked layer.
        let empty_form = bulk::Form::convert_image_to_outlines_form(
            true,
            PathBuf::from("demo.kicad_pcb"),
            1,
            "00000000-0000-0000-0000-000000000001".into(),
            vec![],
            0,
        );
        assert!(empty_form.convert_image_to_outlines_values().is_err());
    }

    #[test]
    fn copper_thieving_zone_builds_on_current_board_and_refuses_older_or_non_copper() {
        let dir = tempfile::tempdir().unwrap();
        let corners = vec![[5.0, 5.0], [25.0, 5.0], [25.0, 20.0], [5.0, 20.0]];
        let mut spec = crate::editors::tools::ZoneSpec::default();
        spec.thieving = true;
        spec.net = "GND".into();
        spec.name = "PowerPour".into();
        spec.solid = true;
        spec.layers = vec!["B.Cu".into()];
        spec.priority = 7;

        // 1. Current 20261031 board: creates single-layer non-electrical thieving zone, Undo/Redo exact.
        let modern_path = dir.path().join("thieving_new.kicad_pcb");
        std::fs::write(
            &modern_path,
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (general (thickness 1.6))
  (paper "A4")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (37 "F.SilkS" user))
  (setup (pad_to_mask_clearance 0))
  (net 0 "")
  (net 1 "GND")
)"#,
        )
        .unwrap();
        let mut doc = crate::engine::Document::open(&modern_path).unwrap();
        let before = doc.text().unwrap();
        let made = doc
            .apply(&Edit::Zone {
                layer: "F.Cu".into(),
                points: corners.clone(),
                spec: spec.clone(),
            })
            .unwrap();
        assert_eq!(made.len(), 1);
        let after = doc.text().unwrap();
        assert!(after.contains("(mode thieving)"));
        assert!(after.contains("(thieving"));
        assert!(after.contains("(connect_pads no"));
        assert!(after.contains("(layer \"F.Cu\")"));
        assert!(!after.contains("(layers \"F.Cu\" \"B.Cu\")"));
        assert!(!after.contains("(net_name \"GND\")"));
        assert!(!after.contains("(name \"PowerPour\")"));
        assert!(!after.contains("(priority 7)"));

        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);
        doc.redo().unwrap();
        assert_eq!(doc.text().unwrap(), after);

        // Non-copper layer must be refused cleanly.
        assert!(
            doc.apply(&Edit::Zone {
                layer: "F.SilkS".into(),
                points: corners.clone(),
                spec: spec.clone(),
            })
            .is_err()
        );

        // 2. Older KiCad 10 (20260206) board: refused cleanly, board unchanged.
        let old_path = dir.path().join("thieving_old.kicad_pcb");
        std::fs::write(
            &old_path,
            r#"(kicad_pcb
  (version 20260206)
  (generator "pcbnew")
  (general (thickness 1.6))
  (paper "A4")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (setup (pad_to_mask_clearance 0))
  (net 0 "")
)"#,
        )
        .unwrap();
        let mut old_doc = crate::engine::Document::open(&old_path).unwrap();
        let old_before = old_doc.text().unwrap();
        assert!(
            old_doc
                .apply(&Edit::Zone {
                    layer: "F.Cu".into(),
                    points: corners,
                    spec,
                })
                .is_err()
        );
        assert_eq!(old_doc.text().unwrap(), old_before);
    }

    #[test]
    fn copper_thieving_zone_assigns_first_unused_copper_priority_per_creation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("thieving_priority.kicad_pcb");
        // B.Cu pour with no priority (defaults to 0), F.Cu pour at priority 2,
        // rule area at priority 1, and teardrop zone at priority 1.
        // First F.Cu thieving zone must get priority 1; second draw with the same cloned spec must get 3.
        std::fs::write(
            &path,
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (general (thickness 1.6))
  (paper "A4")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (setup (pad_to_mask_clearance 0))
  (net 0 "")
  (net 1 "GND")
  (zone
    (net 1)
    (net_name "GND")
    (layer "B.Cu")
    (uuid "11111111-1111-1111-1111-111111111111")
    (hatch edge 0.5)
    (connect_pads (clearance 0.5))
    (min_thickness 0.25)
    (fill (thermal_gap 0.5) (thermal_bridge_width 0.5))
    (polygon (pts (xy 0 0) (xy 40 0) (xy 40 40) (xy 0 40)))
  )
  (zone
    (net 1)
    (net_name "GND")
    (layer "F.Cu")
    (uuid "22222222-2222-2222-2222-222222222222")
    (hatch edge 0.5)
    (priority 2)
    (connect_pads (clearance 0.5))
    (min_thickness 0.25)
    (fill (thermal_gap 0.5) (thermal_bridge_width 0.5))
    (polygon (pts (xy 0 0) (xy 40 0) (xy 40 40) (xy 0 40)))
  )
  (zone
    (net 0)
    (net_name "")
    (layer "F.Cu")
    (uuid "33333333-3333-3333-3333-333333333333")
    (hatch full 0.5)
    (priority 1)
    (connect_pads (clearance 0))
    (min_thickness 0.25)
    (keepout (tracks allowed) (vias allowed) (pads allowed) (copperpour not_allowed) (footprints allowed))
    (fill (thermal_gap 0.5) (thermal_bridge_width 0.5))
    (polygon (pts (xy 50 0) (xy 60 0) (xy 60 10) (xy 50 10)))
  )
  (zone
    (net 1)
    (net_name "GND")
    (layer "F.Cu")
    (uuid "44444444-4444-4444-4444-444444444444")
    (hatch edge 0.5)
    (priority 1)
    (attr (teardrop (type padvia)))
    (connect_pads (clearance 0.2))
    (min_thickness 0.25)
    (fill (thermal_gap 0.5) (thermal_bridge_width 0.5))
    (polygon (pts (xy 70 0) (xy 75 0) (xy 75 5) (xy 70 5)))
  )
)"#,
        )
        .unwrap();

        let mut doc = crate::engine::Document::open(&path).unwrap();
        let mut spec = crate::editors::tools::ZoneSpec::default();
        spec.thieving = true;
        spec.net = "GND".into();
        spec.name = "ShouldNotCarry".into();
        spec.solid = true;
        spec.layers = vec!["B.Cu".into()];
        spec.priority = 0;

        let first = doc
            .apply(&Edit::Zone {
                layer: "F.Cu".into(),
                points: vec![[5.0, 5.0], [15.0, 5.0], [15.0, 15.0], [5.0, 15.0]],
                spec: spec.clone(),
            })
            .unwrap();
        assert_eq!(first.len(), 1);
        let first_text = doc.text().unwrap();
        let first_root = crate::editors::sexpr::parse(&first_text).unwrap();
        let thieving_priorities = |root: &crate::editors::sexpr::Sexpr| -> Vec<u32> {
            root.all("zone")
                .filter(|z| z.get("fill").and_then(|f| f.get("mode")).map(|m| m.arg(0)) == Some("thieving".into()))
                .map(|z| {
                    z.get("priority")
                        .and_then(|p| p.num(0))
                        .map(|v| v.round() as u32)
                        .unwrap_or(0)
                })
                .collect()
        };
        assert_eq!(thieving_priorities(&first_root), vec![1]);

        let second = doc
            .apply(&Edit::Zone {
                layer: "F.Cu".into(),
                points: vec![[20.0, 20.0], [30.0, 20.0], [30.0, 30.0], [20.0, 30.0]],
                spec,
            })
            .unwrap();
        assert_eq!(second.len(), 1);
        let second_text = doc.text().unwrap();
        let second_root = crate::editors::sexpr::parse(&second_text).unwrap();
        assert_eq!(thieving_priorities(&second_root), vec![1, 3]);
        assert!(!second_text.contains("ShouldNotCarry"));
    }

    #[test]
    fn kept_grids_persists_both_modes_overrides_and_blank_entries() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("grids.json");
        let saved = super::KeptGrids {
            pcb: Some(super::Kept {
                grid_mm: 0.25,
                fast: [0.254, 0.508],
                on: true,
                overrides: super::bulk::GridOverrides {
                    tracks: Some(0.1),
                    vias: None,
                    connected: None,
                    text: Some(0.05),
                    graphics: None,
                    wires: None,
                },
            }),
            schematic: Some(super::Kept {
                grid_mm: 0.508,
                fast: [0.508, 1.27],
                on: true,
                overrides: super::bulk::GridOverrides {
                    tracks: None,
                    vias: None,
                    connected: Some(1.27),
                    text: None,
                    graphics: Some(0.635),
                    wires: Some(0.3),
                },
            }),
        };
        saved.write(&file).unwrap();
        let loaded = super::KeptGrids::read(&file).unwrap();
        assert_eq!(loaded, saved);

        // Status bar restores each mode's base grid independently.
        let mut bar = super::ui::StatusBarState::default();
        loaded.apply_to_status_bar(&mut bar);
        bar.show_grid_of(false);
        assert_eq!(bar.grid_mm, 0.25);
        bar.show_grid_of(true);
        assert_eq!(bar.grid_mm, 0.508);

        // Corrupt or out-of-range values are rejected cleanly.
        std::fs::write(
            &file,
            r#"{"pcb":{"grid_mm":0.0,"fast":[0.5,0.25],"on":false,"overrides":{"tracks":null,"vias":null,"connected":null,"text":null,"graphics":null,"wires":null}}}"#,
        )
        .unwrap();
        let bad = super::KeptGrids::read(&file).unwrap();
        assert_eq!(bad.pcb, None);

        // Test settings path requires an explicit absolute directory in `cfg!(test)`.
        assert_eq!(super::KeptGrids::file_from(true, None), None);
        assert_eq!(super::KeptGrids::file_from(true, Some(std::ffi::OsStr::new(""))), None);
        assert_eq!(super::KeptGrids::file_from(true, Some(std::ffi::OsStr::new("rel/dir"))), None);
        assert_eq!(
            super::KeptGrids::file_from(true, Some(dir.path().as_os_str())),
            Some(dir.path().join("grids.json"))
        );

        // Save failures (parent blocked by regular file, or target blocked by a directory) return
        // an error that formats cleanly through `editing::said`.
        let blocking_file = dir.path().join("not-a-dir");
        std::fs::write(&blocking_file, b"x").unwrap();
        let err_parent = saved.write(&blocking_file.join("grids.json")).unwrap_err();
        assert!(crate::editors::editing::said("Grid: 0.250 mm", Err(err_parent)).contains("for now only:"));

        let blocking_dir = dir.path().join("grids-as-dir");
        std::fs::create_dir(&blocking_dir).unwrap();
        let err_target = saved.write(&blocking_dir).unwrap_err();
        assert!(crate::editors::editing::said("Grid changed", Err(err_target)).contains("for now only:"));
    }

    #[test]
    fn a_claim_stays_while_what_it_is_for_is_carried() {
        use super::{CLAIM, Region, still_claimed};
        use std::time::Duration;
        let was: Region = (7, "human".into(), (0..20_000).collect(), [0., 0., 10., 10.]);
        let ids: Vec<u64> = was.2.clone();
        let (fresh, here, there) = (Duration::from_secs(1), was.3, [5., 5., 15., 15.]);
        assert!(still_claimed(&was, ("human", &ids, here), fresh, false));
        // Every move of the mouse has it somewhere else.
        assert!(still_claimed(&was, ("human", &ids, there), fresh, true));
        // Put down, or over what an agent holds, it is claimed where it is.
        assert!(!still_claimed(&was, ("human", &ids, there), fresh, false));
        // Other items, another actor, or one that soon runs out.
        assert!(!still_claimed(&was, ("human", &ids[1..], there), fresh, true));
        assert!(!still_claimed(&was, ("agent", &ids, here), fresh, true));
        assert!(!still_claimed(&was, ("human", &ids, here), CLAIM / 2, true));
        // What is being drawn has no items yet, and is claimed by its place alone.
        let drawn: Region = (7, "human".into(), vec![], here);
        assert!(still_claimed(&drawn, ("human", &[], here), fresh, true));
        assert!(!still_claimed(&drawn, ("human", &[], there), fresh, true));
    }

    #[test]
    fn a_drag_goes_on_until_anything_else_is_new() {
        use super::{Carrying, Mode, Tracked};
        use std::{collections::BTreeSet, time::Duration};
        let mut ids: Tracked<BTreeSet<u64>> = (0..1000).collect();
        let was = Carrying { doc: 1, revisions: [4, 4], selection: ids.rev(), mode: Mode::Select, bell: 9 };
        let soon = Duration::from_millis(10);
        assert!(was.goes_on(&Carrying { selection: ids.clone().rev(), ..was.clone() }, soon));
        assert!(!was.goes_on(&was, Duration::from_secs(1)));
        ids.remove(&5);
        for other in [
            Carrying { selection: ids.rev(), ..was.clone() },
            Carrying { doc: 2, ..was.clone() },
            Carrying { revisions: [5, 4], ..was.clone() },
            Carrying { mode: Mode::Route, ..was.clone() },
            Carrying { bell: 10, ..was.clone() },
        ] {
            assert!(!was.goes_on(&other, soon), "{other:?}");
        }
        // The canvas is behind the document.
        let behind = Carrying { revisions: [5, 4], ..was };
        assert!(!behind.goes_on(&behind, soon));
    }

    #[test]
    fn an_outline_is_read_once_for_a_revision() {
        use super::{EditorMode, OutlineOf, Outlined, outlined};
        use std::rc::Rc;
        let of: OutlineOf = (EditorMode::Pcb, 3, 8, "/".into());
        let part = super::ui::OutlinePart { id: 1, reference: "R1".into(), value: "4k7".into(), layer: Some("F.Cu".into()) };
        let read: Outlined = (Rc::new(vec![part]), Rc::new(vec!["GND".into()]), 2);
        let kept = Some((of.clone(), read.clone()));
        let again = outlined(&kept, |was| *was == of).unwrap();
        assert!(Rc::ptr_eq(&again.0, &read.0) && Rc::ptr_eq(&again.1, &read.1) && again.2 == 2);
        for other in [(EditorMode::Pcb, 3, 9, "/".into()), (EditorMode::Pcb, 4, 8, "/".into()), (EditorMode::Schematic, 3, 8, "/".into()), (EditorMode::Pcb, 3, 8, "/a".into())] {
            assert!(outlined(&kept, |was| *was == other).is_none());
        }
        assert!(outlined(&None, |_| true).is_none());
    }

    #[test]
    #[ignore = "real Blood library and KB_TEST_BOARD: marquee select, move, commit, and via drag timing"]
    fn profile_mass_select_and_move() {
        let src = std::path::PathBuf::from(std::env::var_os("KB_TEST_BOARD").unwrap());
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join(src.file_name().unwrap());
        std::fs::copy(&src, &copy).unwrap();
        if let Some(stem) = src.file_stem() {
            for ext in ["kicad_pro", "kicad_dru"] {
                let p = src.with_file_name(format!("{}.{ext}", stem.to_string_lossy()));
                if p.exists() {
                    let _ = std::fs::copy(&p, copy.with_extension(ext));
                }
            }
        }

        let t0 = std::time::Instant::now();
        let mut sheet = Sheet::new(Sheet::load(&copy, Some([0., 0., 1400., 900.])).unwrap());
        let frame = [0., 0., 1400., 900.];
        sheet.view.measure(frame);
        let bounds = sheet.scene.bounds();
        eprintln!(
            "LOAD: {:.1}ms | items={} bounds={bounds:?}",
            t0.elapsed().as_secs_f64() * 1000.0,
            sheet.scene.items().len()
        );

        let filter = ui::SelectionFilterState::default();
        // 1. Marquee select entire board
        let t_marquee = std::time::Instant::now();
        let all_ids = {
            let (_tools, mut pick) = sheet.picking(&filter);
            pick.within(bounds, true)
        };
        let d_marquee = t_marquee.elapsed();
        eprintln!("1. MARQUEE within(all): {:.1}ms -> {} ids", d_marquee.as_secs_f64() * 1000.0, all_ids.len());

        // 2. Apply selection & measure show_tools + overlays
        sheet.tools.choose(&all_ids);
        let t_show_sel = std::time::Instant::now();
        sheet.show_tools().unwrap();
        let d_show_sel = t_show_sel.elapsed();
        let t_over_sel = std::time::Instant::now();
        let (sel_paths, sel_verts) = crate::canvas::profile_overlays(&sheet.scene, &sheet.view, frame);
        let d_over_sel = t_over_sel.elapsed();
        let t_pub_sel = std::time::Instant::now();
        let _ = sheet.publish();
        let d_pub_sel = t_pub_sel.elapsed();
        let t_props = std::time::Instant::now();
        let _ = several::fields_typed(&mut sheet);
        let d_props = t_props.elapsed();
        let t_names = std::time::Instant::now();
        let (ev_names, _) = comment::collect_names(&mut sheet, true);
        let d_names = t_names.elapsed();
        let t_comm = std::time::Instant::now();
        let (ck, _) = comment::collect(&mut sheet, true);
        let d_comm = t_comm.elapsed();
        eprintln!(
            "2. SELECTED FRAME: show_tools={:.1}ms overlays={:.1}ms ({sel_paths}p, {sel_verts}v) publish={:.1}ms props={:.1}ms event_names={:.1}ms (r={} n={}) comment_collect={:.1}ms (items={})",
            d_show_sel.as_secs_f64() * 1000.0,
            d_over_sel.as_secs_f64() * 1000.0,
            d_pub_sel.as_secs_f64() * 1000.0,
            d_props.as_secs_f64() * 1000.0,
            d_names.as_secs_f64() * 1000.0,
            ev_names.references.len(),
            ev_names.nets.len(),
            d_comm.as_secs_f64() * 1000.0,
            ck.items.len(),
        );

        // 3. Start Move (M) on entire selection and move mouse by (5.0, 2.0) mm
        let center = [(bounds[0] + bounds[2]) * 0.5, (bounds[1] + bounds[3]) * 0.5];
        let t_pickup = std::time::Instant::now();
        {
            let (tools, mut pick) = sheet.picking(&filter);
            tools.point(center);
            tools.pick_up(false, false, &mut pick);
        }
        let d_pickup = t_pickup.elapsed();
        let to = [center[0] + 5.0, center[1] + 2.0];
        let t_move1 = std::time::Instant::now();
        sheet.tools.moved_to(to, to, 0.1);
        let d_moved_to = t_move1.elapsed();
        let t_show_move1 = std::time::Instant::now();
        sheet.show_tools().unwrap();
        let d_show_move1 = t_show_move1.elapsed();
        let t_pub_move1 = std::time::Instant::now();
        let _ = sheet.publish();
        let d_pub_move1 = t_pub_move1.elapsed();
        let t_over_move1 = std::time::Instant::now();
        let (mv_paths, mv_verts) = crate::canvas::profile_overlays(&sheet.scene, &sheet.view, frame);
        let d_over_move1 = t_over_move1.elapsed();
        eprintln!(
            "3. MOVE ALL (1st mouse_move): pickup={:.1}ms moved_to={:.2}ms show_tools={:.1}ms (overlay_items={}) publish={:.1}ms overlays={:.1}ms ({mv_paths}p, {mv_verts}v)",
            d_pickup.as_secs_f64() * 1000.0,
            d_moved_to.as_secs_f64() * 1000.0,
            d_show_move1.as_secs_f64() * 1000.0,
            sheet.scene.overlay.len(),
            d_pub_move1.as_secs_f64() * 1000.0,
            d_over_move1.as_secs_f64() * 1000.0,
        );
        let to_next = [center[0] + 6.5, center[1] + 2.5];
        let t_m2 = std::time::Instant::now();
        sheet.tools.moved_to(to_next, to_next, 0.1);
        sheet.show_tools().unwrap();
        let d_show_m2 = t_m2.elapsed();
        let t_p2 = std::time::Instant::now();
        let _ = sheet.publish();
        let d_pub_m2 = t_p2.elapsed();
        let t_o2 = std::time::Instant::now();
        let (mv2_paths, mv2_verts) = crate::canvas::profile_overlays(&sheet.scene, &sheet.view, frame);
        let d_over_m2 = t_o2.elapsed();
        eprintln!(
            "3a. MOVE ALL (2nd mouse_move / steady 120Hz): show_tools={:.2}ms publish={:.2}ms overlays={:.2}ms ({mv2_paths}p, {mv2_verts}v)",
            d_show_m2.as_secs_f64() * 1000.0,
            d_pub_m2.as_secs_f64() * 1000.0,
            d_over_m2.as_secs_f64() * 1000.0,
        );

        // 3b. Second mouse move with HALF the board selected (exercises loose() + show_guides!)
        let half_ids: Vec<u64> = all_ids.iter().step_by(2).copied().collect();
        sheet.tools.cancel();
        sheet.tools.choose(&half_ids);
        {
            let (tools, mut pick) = sheet.picking(&filter);
            tools.point(center);
            tools.pick_up(false, false, &mut pick);
        }
        sheet.tools.moved_to(to, to, 0.1);
        let t_half1 = std::time::Instant::now();
        sheet.show_tools().unwrap();
        let d_half1 = t_half1.elapsed();
        let to2 = [center[0] + 6.0, center[1] + 2.5];
        sheet.tools.moved_to(to2, to2, 0.1);
        let t_half2 = std::time::Instant::now();
        sheet.show_tools().unwrap();
        let d_half2 = t_half2.elapsed();
        eprintln!(
            "3b. MOVE HALF ({} ids): 1st show_tools={:.1}ms 2nd show_tools={:.1}ms (guides={})",
            half_ids.len(),
            d_half1.as_secs_f64() * 1000.0,
            d_half2.as_secs_f64() * 1000.0,
            sheet.scene.guides.len(),
        );

        // 4. Single via drag (D) — find a signal via and a GND via
        sheet.tools.cancel();
        let mut sig_via = None;
        let mut gnd_via = None;
        for &id in &all_ids {
            if let Ok((kind, locked)) = sheet.doc.kind(id) && kind == "via" && !locked {
                if let Ok(props) = sheet.doc.properties_now(id, false) {
                    let net = props.iter().find(|p| p.0 == "Net").map(|p| p.1.as_str()).unwrap_or("");
                    let x = props.iter().find(|p| p.0 == "X").and_then(|p| p.1.parse::<f64>().ok());
                    let y = props.iter().find(|p| p.0 == "Y").and_then(|p| p.1.parse::<f64>().ok());
                    if let (Some(x), Some(y)) = (x, y) {
                        if net == "GND" && gnd_via.is_none() {
                            gnd_via = Some((id, [x, y], net.to_string()));
                        } else if !net.is_empty() && net != "GND" && sig_via.is_none() {
                            sig_via = Some((id, [x, y], net.to_string()));
                        }
                    }
                }
                if sig_via.is_some() && gnd_via.is_some() {
                    break;
                }
            }
        }
        for (label, via) in [("SIG_VIA", sig_via), ("GND_VIA", gnd_via)] {
            if let Some((id, at, net)) = via {
                let t_hold = std::time::Instant::now();
                let held = sheet.doc.hold_track(&[id], at, false, false).unwrap();
                let d_hold = t_hold.elapsed();
                if let Some(mut held) = held {
                    let to_v = [at[0] + 0.15, at[1] + 0.15];
                    held.went(to_v);
                    let t_lead1 = std::time::Instant::now();
                    let lead1 = sheet.doc.drag_lead(&held, to_v, crate::editors::tools::Way::Shove);
                    let d_lead1 = t_lead1.elapsed();
                    let to_v2 = [at[0] + 0.25, at[1] + 0.25];
                    held.went(to_v2);
                    let t_lead2 = std::time::Instant::now();
                    let lead2 = sheet.doc.drag_lead(&held, to_v2, crate::editors::tools::Way::Shove);
                    let d_lead2 = t_lead2.elapsed();
                    eprintln!(
                        "4. {label} ({net}): hold_track={:.1}ms lead1={:.1}ms (ok={} clear={}) lead2={:.1}ms (ok={} clear={})",
                        d_hold.as_secs_f64() * 1000.0,
                        d_lead1.as_secs_f64() * 1000.0,
                        lead1.is_ok(),
                        lead1.as_ref().is_ok_and(|l| l.clear),
                        d_lead2.as_secs_f64() * 1000.0,
                        lead2.is_ok(),
                        lead2.as_ref().is_ok_and(|l| l.clear),
                    );
                } else {
                    eprintln!("4. {label} ({net}): hold_track={:.1}ms -> None", d_hold.as_secs_f64() * 1000.0);
                }
            }
        }

        // 5. Commit Edit::Move of ALL selected items by (5.0, 2.0) mm
        let t_apply = std::time::Instant::now();
        let res = sheet.doc.apply(&Edit::Move { ids: all_ids.clone(), delta: [5.0, 2.0] });
        let d_apply = t_apply.elapsed();
        let t_refresh = std::time::Instant::now();
        sheet.refresh().unwrap();
        let d_refresh = t_refresh.elapsed();
        eprintln!(
            "5. COMMIT Edit::Move(all {} ids): doc.apply={:.1}ms (ok={}) sheet.refresh={:.1}ms",
            all_ids.len(),
            d_apply.as_secs_f64() * 1000.0,
            res.is_ok(),
            d_refresh.as_secs_f64() * 1000.0,
        );
    }
}
