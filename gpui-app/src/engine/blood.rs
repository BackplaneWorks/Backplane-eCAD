//! Blood owns the document. All arrays below are owned copies, valid for one
//! revision. Handles never escape this module or have concurrent callers.
use super::*;
use crate::canvas::{Item, Shape, text_width};
use kicad_blood_sys::*;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ffi::CStr,
    sync::OnceLock,
};

#[path = "by_id.rs"]
mod by_id;
#[path = "children.rs"]
mod children;
pub use children::Child;
#[path = "review.rs"]
mod review;
#[path = "placement.rs"]
pub(crate) mod placement;
#[path = "board_edits.rs"]
pub(crate) mod board_edits;
use board_edits::Batch;
#[path = "fill.rs"]
mod fill;
#[path = "drag_shapes.rs"]
mod drag_shapes;
#[path = "mirrored.rs"]
pub mod mirrored;
#[path = "exposed.rs"]
mod exposed;
#[path = "shape_looks.rs"]
mod shape_looks;
#[path = "new_ids.rs"]
mod new_ids;
#[path = "routing.rs"]
mod routing;
#[path = "arc_drag.rs"]
mod arc_drag;
#[path = "router_drag.rs"]
mod router_drag;
#[path = "track_drag.rs"]
pub(super) mod track_drag;
#[path = "plates.rs"]
pub(crate) mod plates;
#[path = "via_spans.rs"]
mod via_spans;
#[path = "pair.rs"]
mod pair;
#[path = "pair_ends.rs"]
mod pair_ends;
#[path = "via_aside.rs"]
mod via_aside;
#[path = "pair_gateways.rs"]
mod pair_gateways;
#[path = "nets.rs"]
mod nets;
#[path = "align_grid.rs"]
mod align_grid;
#[path = "net_numbers.rs"]
mod net_numbers;
#[path = "sections.rs"]
mod sections;
#[path = "change_symbol.rs"]
pub(crate) mod change_symbol;
#[path = "arrange.rs"]
pub(crate) mod arrange;
#[path = "bulk.rs"]
pub(crate) mod bulk;
#[path = "cleanup.rs"]
pub(crate) mod cleanup;
#[path = "reannotate.rs"]
pub(crate) mod reannotate;
#[path = "unused_pads.rs"]
pub(crate) mod unused_pads;
#[path = "tidy_drawings.rs"]
pub(crate) mod tidy_drawings;
#[path = "dimensions.rs"]
pub(crate) mod dimensions;
#[path = "drills.rs"]
pub(crate) mod drills;
#[path = "drill_charts.rs"]
mod drill_charts;
#[path = "stackup_table.rs"]
mod stackup_table;
#[path = "statistics.rs"]
pub mod statistics;
#[path = "resolution.rs"]
pub mod resolution;
#[path = "pads.rs"]
pub mod pads;
#[path = "pad_pieces.rs"]
mod pad_pieces;
#[path = "padstack.rs"]
pub mod padstack;
#[path = "teardrops.rs"]
pub mod teardrops;
#[path = "pictures.rs"]
pub(crate) mod pictures;
#[path = "figures.rs"]
pub(crate) mod figures;
#[path = "ellipses.rs"]
pub(crate) mod ellipses;
#[path = "pivots.rs"]
pub mod pivots;
#[path = "sheet_drag.rs"]
pub mod sheet_drag;
#[path = "sheet_pin_slide.rs"]
pub mod sheet_pin_slide;
#[path = "sheet_figures.rs"]
mod sheet_figures;
#[path = "convert.rs"]
mod convert;
#[path = "mend.rs"]
mod mend;
#[path = "late_places.rs"]
mod late_places;
#[path = "table_ids.rs"]
mod table_ids;
#[path = "older_words.rs"]
pub(super) mod older_words;
#[path = "via_stacks.rs"]
pub mod via_stacks;
#[path = "stitching.rs"]
pub mod stitching;
#[path = "outset.rs"]
pub mod outset;
#[path = "recut.rs"]
mod recut;
#[path = "paint.rs"]
mod paint;
#[path = "corner_cuts.rs"]
pub(crate) mod corner_cuts;
#[path = "zone_settings.rs"]
mod zone_settings;
#[path = "zone_shapes.rs"]
pub(crate) mod zone_shapes;
#[path = "connection.rs"]
pub(crate) mod connection;
#[path = "groups.rs"]
mod groups;
#[path = "group_edits.rs"]
mod group_edits;
#[path = "select_tools.rs"]
pub(crate) mod select_tools;
#[path = "quick_edits.rs"]
pub(crate) mod quick_edits;
#[path = "pad_tools.rs"]
pub(crate) mod pad_tools;
#[path = "swap_pad_nets.rs"]
pub(crate) mod swap_pad_nets;
#[path = "table_edits.rs"]
pub(crate) mod table_edits;
#[path = "chamfer_corner.rs"]
pub(crate) mod chamfer_corner;
#[path = "remove_constraints.rs"]
pub(crate) mod remove_constraints;
pub(crate) use group_edits::{GroupOp, GroupPropertiesInfo};
pub(crate) use table_edits::TableOp;
pub(crate) use pad_tools::{PadSettings, PushPadFilter};
pub(crate) use quick_edits::{
    FootprintAttr, HorizJustify, SymbolAttr, is_default_variant_name, same_variant_name,
};
pub(crate) use select_tools::{BoardSelectOp, Picks};
#[path = "new_copies.rs"]
pub(crate) mod new_copies;
#[path = "clipboard.rs"]
pub(crate) mod clipboard;
#[path = "apply_design_block.rs"]
pub(crate) mod apply_design_block;
#[path = "instances.rs"]
pub(crate) mod instances;
#[path = "sheet_nets.rs"]
pub(crate) mod sheet_nets;
#[path = "net_names.rs"]
mod net_names;
pub use sheet_nets::{NetsKey, NetsReader};
pub use nets::NetRow;
#[path = "tune.rs"]
mod tune;
#[path = "tuning.rs"]
pub mod tuning;
#[path = "running_width.rs"]
mod running_width;
#[path = "part_names.rs"]
pub mod part_names;
#[path = "ratsnest.rs"]
mod ratsnest;
#[path = "pieces.rs"]
pub mod pieces;
#[path = "delta.rs"]
pub(crate) mod delta;
#[path = "recycle.rs"]
mod recycle;
pub use ratsnest::{Loose, RouteTarget, Unrouted};
#[path = "board_text.rs"]
mod board_text;
#[path = "look.rs"]
pub(crate) mod look;
#[path = "joints.rs"]
mod joints;
#[path = "sheet_symbols.rs"]
mod sheet_symbols;
#[path = "sheet_rule_area.rs"]
mod sheet_rule_area;
pub(crate) use back_annotate::letter as unit_letter;
#[path = "units.rs"]
pub mod units;
#[path = "unseen.rs"]
mod unseen;
#[path = "paste_special.rs"]
pub mod paste_special;
#[path = "pin_icons.rs"]
mod pin_icons;
#[path = "net_tree.rs"]
pub mod net_tree;
#[path = "sheet_fields.rs"]
mod sheet_fields;
#[path = "sheet_settings.rs"]
pub(crate) mod sheet_settings;
#[path = "autoplace.rs"]
mod autoplace;
use joints::Doing;
#[path = "junctions.rs"]
mod junctions;
#[path = "text_vars.rs"]
pub(crate) mod text_vars;
#[path = "footprint_format.rs"]
mod footprint_format;
#[path = "old_footprint.rs"]
mod old_footprint;
#[path = "change_footprint.rs"]
mod change_footprint;
pub use change_footprint::{FootprintLine, FootprintPlan, PadChanges, Placed, Shelf, Taking, apply_mod_to_board_footprint};
#[path = "update_pcb.rs"]
mod update_pcb;
#[path = "update_pcb_groups.rs"]
mod update_pcb_groups;
#[path = "back_annotate.rs"]
mod back_annotate;
#[path = "ref_suffix.rs"]
pub(crate) mod ref_suffix;
#[path = "renew.rs"]
pub(crate) mod renew;
#[path = "pin_swaps.rs"]
pub(crate) mod pin_swaps;
#[path = "on_pins.rs"]
pub mod on_pins;
#[path = "loose_ends.rs"]
pub(crate) mod loose_ends;
#[path = "back_nets.rs"]
pub(crate) mod back_nets;
pub use back_annotate::{BackKind, BackLine, BackOptions, SchematicUpdate, plan_back_annotation};
pub use update_pcb::{BoardUpdate, Sheets, UpdateKind, UpdateLine, UpdateOptions, import_netlist_default_options};
pub(crate) use update_pcb::sheets_ready;
pub use board_edits::length;
pub use track_drag::optimize::Tally as OptimizedTracks;
pub use routing::{Joining, Ruled, Sizes};
pub use fill::{Fill, Filled, STALE as FILL_STALE};

pub(super) type R<T> = Result<T, String>;
type Raw = kicad_scene_Item;
pub(super) type Api = &'static Blood;

// The runtime installs thread exit hooks, so never unload it while worker
// threads still exist. A failed load may be retried.
static LIB: OnceLock<Blood> = OnceLock::new();
struct Thread(Api);
impl Drop for Thread {
    fn drop(&mut self) {
        unsafe { self.0.blood_thread_leave() }
    }
}
thread_local! { static THREAD: Thread = Thread(LIB.get().unwrap()); }

/// How often this thread has asked the engine for anything. While another has the document each can be a wait.
#[cfg(test)]
pub(crate) fn asked() -> usize {
    ASKED.get()
}
#[cfg(test)]
thread_local! { static ASKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

pub(super) fn api() -> Api {
    #[cfg(test)]
    ASKED.set(ASKED.get() + 1);
    THREAD.with(|t| t.0)
}

/// What Blood calls a request that cannot be met.
pub(super) const NO_WAY: &str = "invalid operation";
pub(super) fn status(op: &str, code: i32) -> R<()> {
    if code == KB_OK as i32 {
        return Ok(());
    }
    let detail = match code {
        0 => unsafe {
            let msg = api().blood_last_trap_msg();
            if msg.is_null() {
                "runtime trap".into()
            } else {
                CStr::from_ptr(msg).to_string_lossy().into_owned()
            }
        },
        KB_E_CLAIMED => CLAIMED.into(),
        KB_E_DEPENDENCY => "symbol definition is still in use".into(),
        KB_E_BUSY => "document busy".into(),
        KB_E_STALE => "stale edit".into(),
        KB_E_NOT_FOUND => "item or history entry not found".into(),
        KB_E_PARSE => "parse failed".into(),
        KB_E_REFUSED => "edit refused".into(),
        KB_E_INVALID => NO_WAY.into(),
        KB_E_IO => "file I/O error".into(),
        KB_E_LAYERS => "this board has more than 32 copper layers, the most a KiCad board can have".into(),
        _ => format!("status {code}"),
    };
    Err(format!("Blood {op}: {detail}"))
}

// FFI writes to an exclusive allocation and reports element counts. Start
// with doc_info's known length, or retry the size query for variable results.
// Nothing is filled in beforehand, which would take as long as the read itself.
/// A call that comes while another thread has the document, such as the agents' server, changes nothing and is
/// made again. It gives up after two seconds.
pub(super) fn waited(mut call: impl FnMut() -> i32) -> i32 {
    let from = std::time::Instant::now();
    loop {
        let code = call();
        if code != KB_E_BUSY || from.elapsed().as_secs() >= 2 {
            return code;
        }
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
}
pub(super) fn read<T: Default + Clone>(
    size: u64,
    call: impl FnMut(*mut T, usize, *mut u64) -> i32,
) -> R<Vec<T>> {
    let mut out = Vec::new();
    read_into(&mut out, size, call)?;
    Ok(out)
}
/// `read` into memory that is there already: the pages of a large new list take longer to get than to fill.
fn read_into<T: Default + Clone>(
    out: &mut Vec<T>,
    size: u64,
    mut call: impl FnMut(*mut T, usize, *mut u64) -> i32,
) -> R<()> {
    out.clear();
    let mut n = size;
    // The document may grow between two calls, more than once while an agent or a route writes to it.
    for _ in 0..64 {
        let len = usize::try_from(n).map_err(|e| e.to_string())?;
        out.try_reserve(len).map_err(|e| e.to_string())?;
        let code = waited(|| call(out.as_mut_ptr(), len, &mut n));
        if code == KB_E_SMALL && n > len as u64 {
            continue;
        }
        status("read", code)?;
        if n > len as u64 {
            return Err("Blood returned invalid length".into());
        }
        // SAFETY: there is room for `len`, `n` is no more, and the engine has written the first `n`.
        unsafe { out.set_len(n as usize) };
        return Ok(());
    }
    Err("Blood result grew during read".into())
}

fn xy(x: i64, y: i64) -> XY {
    [mm(x), mm(y)]
}
fn units(n: f64) -> R<i64> {
    if !n.is_finite() || n.abs() > 1e10 {
        return Err("Coordinate or angle out of range".into());
    }
    Ok((n * 1e6).round() as i64)
}
fn slice<T>(v: &[T], start: u32, n: u32) -> R<&[T]> {
    v.get(start as usize..)
        .and_then(|s| s.get(..n as usize))
        .ok_or_else(|| "Invalid Blood array range".into())
}

/// What takes long to copy on a large board and is the same in several readings of it: copied only when one is changed.
#[derive(Default, PartialEq)]
struct Lent<T>(std::sync::Arc<T>);
impl<T> Clone for Lent<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> std::ops::Deref for Lent<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}
impl<T: Clone> std::ops::DerefMut for Lent<T> {
    fn deref_mut(&mut self) -> &mut T {
        std::sync::Arc::make_mut(&mut self.0)
    }
}
impl<T: Default> Lent<T> {
    /// Its memory, for something else to be put there. What another still goes by is left alone.
    fn room(&mut self) -> &mut T {
        if std::sync::Arc::get_mut(&mut self.0).is_none() {
            *self = Self::default();
        }
        std::sync::Arc::get_mut(&mut self.0).expect("it is new")
    }
}
impl<'a, T> IntoIterator for &'a Lent<T>
where
    &'a T: IntoIterator,
{
    type Item = <&'a T as IntoIterator>::Item;
    type IntoIter = <&'a T as IntoIterator>::IntoIter;
    fn into_iter(self) -> Self::IntoIter {
        (&*self.0).into_iter()
    }
}
impl<T> From<T> for Lent<T> {
    fn from(all: T) -> Self {
        Self(std::sync::Arc::new(all))
    }
}

#[derive(Default)]
struct Doc {
    h: u64,
    /// Read in other words than the file has, and what was left out for it.
    reworded: Option<Option<String>>,
    fonts: board_text::Fonts,
    looks: look::Looks,
    legacy_dots: Option<bool>,
    /// Wires that are dragged slant instead of bending.
    free_wires: bool,
    /// Closes the handle after the last view of it. A reader has none.
    open: Option<Shown>,
    locked: HashMap<u64, bool>,
    /// Of the file, once asked for: the engine goes through the whole board to say it.
    version: std::cell::Cell<Option<i64>>,
    groups: Lent<groups::Groups>,
    refs: Option<HashMap<String, Option<u64>>>,
    part_names: part_names::PartNames,
    rev: u64,
    /// After a turned drag, at this revision: how many edits are still to come that turn what was dragged.
    turning: Option<(u64, u8)>,
    redo_count: u64,
    kind: u32,
    project: String,
    /// The project a sheet is shown in, which its file name does not tell, and which copy of the
    /// sheet it is: the full path from the root's UUID on.
    here: Option<(String, String)>,
    /// Incremented on `reread_project()` so a pre-refresh `Reader` cannot restore stale project classes.
    project_gen: u64,
    /// Where that copy is, and whether a text on it says so.
    place: text_vars::Place,
    placed: std::cell::Cell<bool>,
    /// How long the text of all of it was when last written out.
    written: std::cell::Cell<u64>,
    remote_keys: std::cell::RefCell<BTreeSet<String>>,
    remote: std::sync::Arc<HashMap<String, String>>,
    // Only detached previews carry a variant and the root project file.
    assembly: Option<(String, PathBuf)>,
    /// Where the file was opened: the project's own libraries are beside it.
    folder: PathBuf,
    /// Full path of the open file (used for file-based sheet recursion checks).
    file: PathBuf,
    items: Lent<Vec<Raw>>,
    /// Memory for the next `items` and `strings`, which a twin of the document takes along, as it does that of the
    /// primitives and points of a board.
    spare: Lent<Vec<Raw>>,
    spare_strings: Lent<Vec<u8>>,
    prims: Vec<kicad_scene_Prim>,
    points: Vec<kicad_scene_Pt>,
    ids: Lent<Vec<u64>>,
    pieces: Lent<pieces::Pieces>,
    /// The pins of the sheet's symbols, for this revision and copy.
    known_pins: Option<((u64, Option<(String, String)>), std::sync::Arc<Vec<pin_swaps::Swappable>>)>,
    index: Lent<by_id::ById>,
    stable: Lent<HashMap<(u64, u64), u64>>,
    strings: Lent<Vec<u8>>,
    layers: Vec<LayerInfo>,
    scene: Option<Scene>,
    /// For the next scene to be made from this one, on a board that allows it.
    keep: Option<recycle::Keep>,
    /// What changed from one reading to the next.
    deltas: delta::Deltas,
    known_dirty: KnownDirty,
    zone_lines: std::cell::RefCell<figures::ZoneLines>,
    layout: Option<std::sync::Arc<crate::canvas::worksheet::Layout>>,
    page: Option<crate::editors::page_settings::PageSettings>,
    /// The record each of the scene's shapes was drawn for.
    owners: Lent<Vec<u32>>,
    /// Cached KiCad laid-out `level_box` `(origin, sin, cos, [x0, y0, x1, y1])` for board texts,
    /// keyed by `(uuid_hi, uuid_lo)` (or `(0, item_idx)` when unkeyed).
    text_boxes: Lent<HashMap<(u64, u64), (XY, f64, f64, [f64; 4])>>,
    /// The dimensions on a board, for drawing them and telling what the mouse is on.
    /// By item: those in a footprint share its id.
    dimensions: Lent<HashMap<u32, dimensions::Dimension>>,
    pictures: pictures::Pictures,
    drills: drills::Drills,
    rules: routing::Rules,
    fans: pair::Fans,
    stacks: via_stacks::Stacks,
    /// Zones that stitching vias were put into since they were poured.
    repour: Vec<String>,
    measured: tune::Measured,
    cutters: recut::Cutters,
    optimized: track_drag::optimize::Tally,
    classes_known: nets::Classes,
    airwires: Lent<ratsnest::Airwires>,
    /// The nets that the scene names, by `net_key`.
    net_names: std::sync::Arc<crate::id_hash::IdMap<u64, crate::canvas::NetName>>,
    bodies: std::cell::RefCell<ratsnest::Bodies>,
    /// The last places of a board that were asked about, by the revision, the place and how near to it, in nanometres.
    picked: std::cell::RefCell<std::collections::VecDeque<((u64, [i64; 3]), Vec<u32>)>>,
    sheet_nets: std::sync::Arc<sheet_nets::SheetNets>,
    /// Which view this is: each numbers its items by itself.
    view: std::sync::Arc<()>,
}
impl Doc {
    /// Another one of the same document as it is now, to work with on another thread. What takes long to copy is shared
    /// until one of the two changes it. Only the one it is made from closes the document.
    ///
    /// Every field is named here, so that a new one has to say whether the other goes on with it. Those left out are
    /// what was looked up for some revision, which is looked up again when it is asked for.
    fn doubled(&mut self) -> Self {
        // On a board nobody asks for the last two. What they hold is not what is taken along, only their memory.
        let (prims, points) = if self.kind == KB_DOC_BOARD { (std::mem::take(&mut self.prims), std::mem::take(&mut self.points)) } else { Default::default() };
        let (spare, spare_strings) = (std::mem::take(&mut self.spare), std::mem::take(&mut self.spare_strings));
        let keep = self.keep.as_mut().map(recycle::Keep::lend);
        let Self {
            h, reworded, fonts, looks, legacy_dots, free_wires, open: _, locked: _, version: _, groups,
            refs: _, part_names: _, rev, turning, redo_count, kind, project, here, project_gen, place,
            placed, written, remote_keys, remote, assembly, folder, file, items, spare: _, spare_strings: _, prims: _,
            points: _, ids, pieces, known_pins: _, index, stable, strings, layers, scene, keep: _, deltas,
            known_dirty: _, zone_lines: _, layout, page, owners, text_boxes, dimensions, pictures,
            drills, rules, fans: _, stacks, repour, measured: _, cutters: _, optimized, classes_known:
            _, airwires, net_names, bodies: _, picked: _, sheet_nets, view,
        } = self;
        Self {
            h: h.clone(), reworded: reworded.clone(), fonts: fonts.clone(), looks: looks.clone(),
            legacy_dots: legacy_dots.clone(), free_wires: free_wires.clone(), groups: groups.clone(),
            rev: rev.clone(), turning: turning.clone(), redo_count: redo_count.clone(), kind:
            kind.clone(), project: project.clone(), here: here.clone(), project_gen:
            project_gen.clone(), place: place.clone(), placed: placed.clone(), written: written.clone(),
            remote_keys: remote_keys.clone(), remote: remote.clone(), assembly: assembly.clone(),
            folder: folder.clone(), file: file.clone(), items: items.clone(), ids: ids.clone(), pieces:
            pieces.clone(), index: index.clone(), stable: stable.clone(), strings: strings.clone(),
            layers: layers.clone(), scene: scene.clone(), keep, prims, points, spare, spare_strings, deltas: deltas.clone(), layout: layout.clone(),
            page: page.clone(), owners: owners.clone(), text_boxes: text_boxes.clone(), dimensions:
            dimensions.clone(), pictures: pictures.clone(), drills: drills.clone(), rules:
            rules.clone(), stacks: stacks.beside(), repour: repour.clone(), optimized: *optimized,
            airwires: airwires.clone(), net_names: net_names.clone(), sheet_nets: sheet_nets.clone(),
            view: view.clone(),
            ..Self::default()
        }
    }
    /// To let go of hundreds of thousands of shapes takes longer than a frame has.
    fn let_go(self) {
        if self.items.len() >= crate::canvas::LARGE || self.owners.len() >= crate::canvas::LARGE {
            _ = std::thread::Builder::new().name("old scene".into()).spawn(move || drop(self));
        }
    }
}
/// An open document, for as long as anything shows it.
struct Open {
    h: u64,
    project: String,
    folder: PathBuf,
    file: PathBuf,
    views: std::sync::atomic::AtomicUsize,
    /// As they were when it was opened, for further views.
    kept: std::sync::Mutex<(via_stacks::Stacks, board_text::Fonts)>,
}
/// One view of it. Freeing a view takes a while, so it counts no longer once it was given up.
struct Shown {
    open: std::sync::Arc<Open>,
    given_up: bool,
}
impl Shown {
    fn give_up(&mut self) {
        if !std::mem::replace(&mut self.given_up, true) {
            self.open.views.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
}
impl Drop for Shown {
    fn drop(&mut self) {
        self.give_up();
    }
}
impl Origin for Open {
    fn view(self: std::sync::Arc<Self>) -> R<Box<dyn Session + Send>> {
        let mut doc = Doc::default();
        doc.h = self.h;
        doc.show(self)?;
        Ok(Box::new(doc))
    }
    fn unsaved(&self) -> R<bool> {
        let mut info = kicad_ffi_Info::default();
        status("info", waited(|| unsafe { api().kb_doc_info(self.h, &mut info) }))?;
        Ok(info.dirty != 0)
    }
    fn revision(&self) -> R<u64> {
        let mut info = kicad_ffi_Info::default();
        status("info", waited(|| unsafe { api().kb_doc_info(self.h, &mut info) }))?;
        Ok(info.revision)
    }
    fn text(&self) -> R<Vec<u8>> {
        let _turn = agents::person();
        read(0, |p, n, r| unsafe { api().kb_doc_serialize(self.h, p, n, r) })
    }
    fn handle(&self) -> u64 {
        self.h
    }
    fn ask(&self, op: &str, input: &Value) -> R<Value> {
        let _turn = agents::person();
        let bytes = serde_json::to_vec(input).map_err(|e| e.to_string())?;
        let reply = read(65536, |p, n, r| unsafe {
            api().kb_doc_engine_dispatch(self.h, op.as_ptr(), op.len(), bytes.as_ptr(), bytes.len(), p, n, r)
        })?;
        serde_json::from_slice(&reply).map_err(|e| format!("Invalid Blood reply: {e}"))
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        agents::withdraw(self.h);
        // An agent's request may have the document; closing it then would do nothing.
        let _turn = agents::person();
        unsafe {
            api().kb_doc_close(self.h);
        }
    }
}

pub(super) fn library() -> R<Api> {
    if LIB.get().is_none() {
        // Only load the installed engine or an explicitly selected developer build.
        let lib = unsafe { load()? };
        if unsafe { lib.kb_abi_version() } != 1 {
            return Err("Unsupported Blood ABI".into());
        }
        let _ = LIB.set(lib);
    }
    Ok(api())
}

/// Run a pure route preview. This function takes no document handle, and can
/// run on a background worker. JSON null denotes a rejected candidate.
pub fn preview(op: &str, input: &Value) -> Result<Value, String> {
    let name = op.strip_prefix("kiapi.backplane.v2.").unwrap_or(op);
    if !name.starts_with("route.")
        && !matches!(
            name,
            "RunInteractiveRoute"
                | "RunSketchRoute"
                | "RunDiffPairRoute"
                | "RunOptimizeTracks"
                | "RunLengthTune"
        )
    {
        return Err(format!("Unsupported routing preview: {op}"));
    }
    dispatch(name, input)
}

/// An engine request that needs no open document, so it can run on a worker.
pub(super) fn dispatch(name: &str, input: &Value) -> Result<Value, String> {
    let a = library()?;
    let bytes = serde_json::to_vec(input).map_err(|e| e.to_string())?;
    let reply = read(4096, |p, n, r| unsafe {
        a.kb_engine_dispatch(
            name.as_ptr(),
            name.len(),
            bytes.as_ptr(),
            bytes.len(),
            p,
            n,
            r,
        )
    })?;
    serde_json::from_slice(&reply).map_err(|e| format!("Invalid Blood reply: {e}"))
}

/// Whether the document was unsaved when it was last asked, with the revision it had and the one on disk then. Asking
/// makes the engine go over the whole scene, and as long as both are the same the answer is too.
#[derive(Default)]
struct KnownDirty(std::cell::Cell<Option<(u64, u64, bool)>>);
impl KnownDirty {
    /// `disk` is what was on disk before `dirty` was asked for. `None` from an engine that cannot tell.
    fn keep(&self, rev: u64, disk: Option<u64>, dirty: bool) {
        self.0.set(disk.map(|disk| (rev, disk, dirty)));
    }
    /// `ask` gives the document's revision and whether it is unsaved.
    fn or_ask(&self, rev: u64, disk: Option<u64>, ask: impl FnOnce() -> R<(u64, bool)>) -> R<bool> {
        if let Some((at, was, dirty)) = self.0.get()
            && (at, Some(was)) == (rev, disk)
        {
            return Ok(dirty);
        }
        let (at, dirty) = ask()?;
        // Of a later revision than the one here it is an answer, but not one to keep.
        self.keep(rev, disk.filter(|_| at == rev), dirty);
        Ok(dirty)
    }
}

struct Profile(Option<std::time::Instant>);
impl Profile {
    fn start() -> Self {
        Self(std::env::var_os("KB_PROFILE_ENGINE").map(|_| std::time::Instant::now()))
    }
    fn mark(&mut self, stage: &str) {
        if let Some(last) = &mut self.0 {
            let now = std::time::Instant::now();
            eprintln!(
                "{{\"timing\":\"{stage}\",\"ms\":{:.3}}}",
                now.duration_since(*last).as_secs_f64() * 1000.
            );
            *last = std::time::Instant::now();
        }
    }
}

pub(super) fn open_session(path: &Path) -> Result<Box<dyn Session + Send>, String> {
    Ok(Box::new(open_doc(path)?))
}

fn open_doc(path: &Path) -> R<Doc> {
    let mut profile = Profile::start();
    library()?;
    profile.mark("engine_load");
    // From before the file is read, so that a change during the read is noticed.
    let stamp = Stamp::of(path);
    let routable = path.extension().is_some_and(|e| e == "kicad_pcb");
    let from_bytes = |bytes: &[u8]| {
        let mut h = 0;
        let code = if routable {
            unsafe { api().kb_doc_open_bytes_routable(bytes.as_ptr(), bytes.len(), &mut h) }
        } else {
            unsafe { api().kb_doc_open_bytes(bytes.as_ptr(), bytes.len(), &mut h) }
        };
        status("open", code).map_err(|e| format!("{}: {e}", path.display())).map(|_| h)
    };
    let mut h = if let Some(name) = path.to_str() {
        if name.contains('\0') {
            return Err("Invalid path".into());
        }
        let mut h = 0;
        let code = if routable {
            unsafe { api().kb_doc_open_routable(name.as_ptr(), name.len(), &mut h) }
        } else {
            unsafe { api().kb_doc_open(name.as_ptr(), name.len(), &mut h) }
        };
        status("open", code).map_err(|e| format!("{}: {e}", path.display()))?;
        h
    } else {
        from_bytes(&fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?)?
    };
    profile.mark("blood_open");
    let shown = |h: u64| {
        let mut doc = Doc::default();
        doc.h = h;
        status("enable co-edit history", unsafe { api().kb_set_coedit_undo(h, 1) })?;
        doc.show(std::sync::Arc::new(Open {
            h,
            views: Default::default(),
            project: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            folder: path.parent().unwrap_or(Path::new("")).to_owned(),
            file: path.to_owned(),
            kept: std::sync::Mutex::new(if routable { (via_stacks::Stacks::of_file(path), board_text::Fonts::of_board(path)) } else { Default::default() }),
        }))?;
        R::Ok(doc)
    };
    let mut doc = shown(h)?;
    let mut anew = older_words::of_file(path).filter(|_| Stamp::of(path) == stamp);
    if let Some((text, lost)) = &mut anew {
        h = from_bytes(text.as_bytes())?;
        doc = shown(h)?;
        doc.reworded = Some(lost.take());
    }
    // An item is edited by its id. Files out of scripts have items without.
    let nameless = |t: &Raw| (t.uuid_hi, t.uuid_lo) == (0, 0) && !matches!(t.kind, KB_ITEM_PIN | KB_ITEM_FIELD);
    if doc.items.iter().any(nameless)
        && let Some(text) = anew.map(|a| a.0).or_else(|| fs::read_to_string(path).ok()).as_deref().and_then(new_ids::filled)
        && Stamp::of(path) == stamp
    {
        h = from_bytes(text.as_bytes())?;
        let reworded = doc.reworded.take();
        doc = shown(h)?;
        doc.reworded = reworded;
    }
    agents::offer(h, path, stamp);
    Ok(doc)
}

impl Doc {
    fn invalidate_project_looks(&mut self) {
        self.layout = None;
        self.project_gen = self.project_gen.wrapping_add(1);
        self.looks = look::Looks::default();
    }
    fn show(&mut self, open: std::sync::Arc<Open>) -> R<()> {
        self.project = open.project.clone();
        self.folder = open.folder.clone();
        self.file = open.file.clone();
        {
            let kept = open.kept.lock().unwrap_or_else(|e| e.into_inner());
            (self.stacks, self.fonts) = (kept.0.beside(), kept.1.clone());
        }
        open.views.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.open = Some(Shown { open, given_up: false });
        self.refresh()?;
        self.fonts.none = false;
        Ok(())
    }
    fn text_at(&self, off: u32, len: u32) -> R<&str> {
        std::str::from_utf8(slice(&self.strings, off, len)?).map_err(|e| e.to_string())
    }
    fn get(&self, id: u64) -> R<Raw> {
        self.index
            .get(&id)
            .map(|&i| self.items[i])
            .ok_or_else(|| format!("Unknown item {id}"))
    }
    /// The text of all of it. With too little room the engine writes everything twice, once only to
    /// find the length, so this asks for a little more than it took before.
    fn written_out(&self) -> R<Vec<u8>> {
        let last = self.written.get();
        let text = read(last + last / 64, |p, n, r| unsafe { api().kb_doc_serialize(self.h, p, n, r) })?;
        self.written.set(text.len() as u64);
        Ok(text)
    }
    fn refresh(&mut self) -> R<()> {
        let _span = crate::profiler::scope("engine", "scene_extract");
        let mut profile = Profile::start();
        let h = self.h;
        let a = api();
        let _turn = self.shown_scene();
        // Asked for before the rest: after a save in between, what is kept goes by another revision and is not used.
        let on_disk = Session::saved_revision(self).ok().flatten();
        let mut info = kicad_ffi_Info::default();
        status("info", waited(|| unsafe { a.kb_doc_info(h, &mut info) }))?;
        profile.mark("blood_info");
        let step = self.step_to(info.revision);
        let before = self.set_aside(info.kind, info.revision, step.as_ref());
        self.zone_lines.get_mut().follow(info.revision, before.as_ref().map(|b| (b.rev(), |id| b.changed(id))));
        self.kind = info.kind;
        self.rev = info.revision;
        self.known_dirty.keep(info.revision, on_disk, info.dirty != 0);
        self.redo_count = info.redo_count;
        self.remote_keys.get_mut().clear();
        // A document that is read anew can be at the same revision as the one before.
        self.cutters = Default::default();
        if before.is_some() {
            self.items = std::mem::take(&mut self.spare);
        }
        read_into(self.items.room(), info.item_count, |p, n, r| unsafe {
            a.kb_scene_items(h, p, n, r)
        })?;
        let strings = std::mem::replace(&mut self.strings, std::mem::take(&mut self.spare_strings));
        self.spare_strings = strings;
        read_into(self.strings.room(), info.string_bytes, |p, n, r| unsafe {
            a.kb_scene_strings(h, p, n, r)
        })?;
        profile.mark("scene_items");
        self.refs = None;
        self.locked.clear();
        self.version.set(None);
        let followed = before.as_ref().zip(step.as_ref()).map(|(b, step)| self.followed(b, step)).transpose()?;
        let (mut steady, before) = match before.map(|b| self.steady(b, info.prim_count as usize)) {
            Some(Ok(steady)) => (Some(steady), None),
            Some(Err(before)) => (None, Some(before)),
            None => (None, None),
        };
        // Lists that are made by looking at every item hold as long as none of their kind changed.
        let calm = |kinds: &[u32]| steady.as_ref().is_some_and(|s| kinds.iter().all(|k| !s.kinds.contains(k)));
        let in_place = steady.is_some() || before.as_ref().is_some_and(|b| self.in_place(b));
        let numbered = if in_place { vec![] } else {
            self.index.clear();
            std::mem::take(&mut *self.ids)
        };
        for (i, t) in self.items.iter().enumerate().filter(|_| !in_place) {
            let id = if t.parent != KB_NONE {
                *self
                    .ids
                    .get(t.parent as usize)
                    .ok_or("Invalid Blood parent")?
            } else {
                let next = self.stable.len() as u64 + 1;
                let id = if let Some(&id) = followed.as_ref().and_then(|f| numbered.get(f.was(i)?)) {
                    id
                } else if (t.uuid_hi, t.uuid_lo) == (0, 0) {
                    (1 << 63) | i as u64
                } else {
                    *self.stable.entry((t.uuid_hi, t.uuid_lo)).or_insert(next)
                };
                self.index.insert(id, i);
                id
            };
            self.ids.push(id)
        }
        profile.mark("scene_ids");
        self.name_nets(followed.as_ref())?;
        self.note_step(info.revision, step.map(|step| delta::Delta { nets: followed.as_ref().map(|f| f.nets.clone()), ..step }));
        profile.mark("scene_step");
        // Which place is a piece holds as long as no part and no text changed.
        let same_pieces = calm(&[KB_ITEM_TEXT, KB_ITEM_FIELD, KB_ITEM_FOOTPRINT, KB_ITEM_PIN, KB_ITEM_SHEET_PIN, KB_ITEM_SYMBOL, KB_ITEM_SHEET]);
        if !same_pieces {
            self.read_pieces(followed.as_ref());
        }
        profile.mark("scene_pieces");
        if self.kind == KB_DOC_SCHEMATIC || !calm(&[KB_ITEM_GROUP]) {
            self.groups = groups::Groups::read(self)?.into();
        }
        let layers = read(info.layer_count, |p, n, r| unsafe {
            a.kb_scene_layers(h, p, n, r)
        })?;
        self.layers.clear();
        for l in layers {
            self.layers.push(LayerInfo::new(
                l.id,
                self.text_at(l.name_off, l.name_len)?.to_owned(),
            ));
        }
        profile.mark("scene_index");
        let mut prims = std::mem::take(&mut self.prims);
        read_into(&mut prims, info.prim_count, |p, n, r| unsafe {
            a.kb_scene_prims(h, p, n, r)
        })?;
        let mut pts = std::mem::take(&mut self.points);
        read_into(&mut pts, info.point_count, |p, n, r| unsafe {
            a.kb_scene_points(h, p, n, r)
        })?;
        profile.mark("scene_arrays");
        let named = self.named()?;
        profile.mark("references");
        self.read_looks()?;
        if !calm(&[KB_ITEM_DIMENSION]) {
            self.dimensions = self.read_dimensions().into();
        }
        let no_pictures = calm(&[KB_ITEM_IMAGE]) && !steady.as_ref().is_some_and(|s| s.before().has_pictures());
        // There were none, and nothing that came is one.
        let no_drills = self.drills.is_empty() && followed.as_ref().is_some_and(|f| f.anew(&self.items).all(|(_, t)| matches!(self.charted(t), Ok(None))));
        let (pictures, frames) = if no_pictures { Default::default() } else { self.read_pictures() };
        let drills = std::mem::take(&mut self.drills);
        let plain = frames.is_empty() && drills.is_empty();
        self.drills = drills;
        steady = steady.filter(|s| plain && prims.len() as u64 == info.prim_count && s.before().same_layers(&self.layers));
        let mut carry = before.filter(|_| plain).and_then(|b| self.carry(b, prims.len()));
        let colors: HashMap<_, _> = self.layers.iter().map(|l| (l.id, l.color)).collect();
        // File order often puts filled zones last, obscuring all traces.
        // Preserve source order within each paint pass.
        let mut passes: [Vec<(Item, u32)>; 9] = Default::default();
        passes[8].extend(frames);
        let layer_id = |name: &str| self.layers.iter().find(|l| l.name == name).map(|l| l.id);
        let front = layer_id("F.Cu");
        let back = layer_id("B.Cu");
        let copper_ids: std::collections::HashSet<i32> = self.layers.iter().filter(|l| l.copper).map(|l| l.id).collect();
        let back_non_copper: std::collections::HashSet<i32> = self
            .layers
            .iter()
            .filter(|l| !l.copper && l.name.starts_with("B."))
            .map(|l| l.id)
            .collect();
        let mut th_pads: Vec<bool> = vec![false; self.items.len()];
        if info.kind == KB_DOC_BOARD {
            // A plated through-hole pad has a drill hole and copper on both outer layers (or >1 copper layer).
            let mut pad_flags: Vec<u8> = vec![0; self.items.len()];
            for p in &prims {
                let idx = p.item as usize;
                if self.items.get(idx).is_some_and(|t| t.kind == KB_ITEM_PAD) {
                    if p.layer == KB_LAYER_HOLE as i32 || p.flags & KB_FLAG_HOLE != 0 {
                        pad_flags[idx] |= 1;
                    } else if Some(p.layer) == front {
                        pad_flags[idx] |= 2;
                    } else if Some(p.layer) == back {
                        pad_flags[idx] |= 4;
                    }
                }
            }
            for (idx, f) in pad_flags.into_iter().enumerate() {
                if f & 0b111 == 0b111 {
                    th_pads[idx] = true;
                }
            }
        }
        let infer = info.kind == KB_DOC_SCHEMATIC && match self.legacy_dots {
            Some(legacy) => legacy,
            None => {
                let legacy = junctions::legacy(&self.render()?);
                self.legacy_dots = Some(legacy);
                legacy
            }
        };
        profile.mark("scene_carry");
        let mut joints = junctions::Contacts::default();
        let vars = std::cell::OnceCell::new();
        let mut drawn = HashMap::new();
        let whole = [0..prims.len()];
        let mut spelled = vec![];
        let fresh = steady.as_ref().map(|s| &s.fresh).or(carry.as_ref().map(|c| &c.fresh));
        if carry.is_none() && steady.is_none() {
            self.text_boxes = Default::default();
        }
        let mut new_text_boxes: Vec<((u64, u64), (XY, f64, f64, [f64; 4]))> = Vec::new();
        let fresh = fresh.map_or(&whole[..], |f| f);
        // On a board nearly all is copper and lines, which needs only these lists to be drawn. The rest is drawn here,
        // each where it comes among them.
        let paint = (info.kind == KB_DOC_BOARD).then(|| paint::Paint {
            items: &self.items,
            ids: &self.ids,
            points: &pts,
            areas: &self.looks.areas,
            colors: &colors,
            copper: &copper_ids,
            back_non_copper: &back_non_copper,
            th_pads: &th_pads,
            front,
            back,
        });
        let mut painted = paint.as_ref().map(|paint| paint.all(fresh, &prims));
        profile.mark("scene_paint");
        let rest: Vec<usize> = painted.as_mut().map_or_else(|| fresh.iter().cloned().flatten().collect(), |p| std::mem::take(&mut p.left));
        self.read_letterings(rest.iter().map(|&i| &prims[i]));
        profile.mark("scene_read");
        for p in rest.into_iter().map(|i| prims[i]) {
            if let Some(painted) = &mut painted {
                painted.up_to_next(&mut passes);
            }
            if p.kind == KB_PRIM_TEXT && slice(&self.strings, p.first, p.count)?.windows(2).any(|w| w == b"${" || w == b"@{") {
                let mut t = self.items[p.item as usize];
                while t.parent != KB_NONE {
                    t = self.items[t.parent as usize];
                }
                spelled.push((t.uuid_hi, t.uuid_lo));
            }
            let id = *self
                .ids
                .get(p.item as usize)
                .ok_or("Invalid Blood primitive owner")?;
            let layer = p.layer;
            let kind = self.items[p.item as usize].kind;
            let color = match &paint {
                Some(paint) => paint.color(&p, kind),
                None if p.flags & (KB_FLAG_HOLE | KB_FLAG_BACKGROUND) != 0 || layer == KB_LAYER_HOLE as i32 => 0x10161eff,
                None => *colors.get(&layer).unwrap_or(&0x9ca3afff),
            };
            let (body, body_face) = if kind == KB_ITEM_SYMBOL && layer == KB_LAYER_SYMBOL as i32 {
                self.looks.of_body(self.items[p.item as usize], p.kind == KB_PRIM_TEXT, &mut drawn)
            } else {
                (None, None)
            };
            let pass = if matches!(info.kind, KB_DOC_SCHEMATIC | KB_DOC_SYMBOL_LIB) {
                match layer as u32 {
                    // The cross over a part or sheet that is not to be fitted.
                    KB_LAYER_NOTES if matches!(kind, KB_ITEM_SYMBOL | KB_ITEM_SHEET) => 6,
                    KB_LAYER_NOTES | KB_LAYER_SHEET => 0,
                    KB_LAYER_WIRE | KB_LAYER_BUS => 1,
                    KB_LAYER_SYMBOL if p.flags & KB_FLAG_BACKGROUND != 0 => 2,
                    KB_LAYER_SYMBOL if p.flags & KB_FLAG_FILLED != 0 && body.is_some_and(|b| b.under) => 2,
                    KB_LAYER_SYMBOL => 3,
                    KB_LAYER_PIN => 4,
                    KB_LAYER_JUNCTION | KB_LAYER_NO_CONNECT => 5,
                    _ => 6,
                }
            } else {
                paint.as_ref().map_or(1, |paint| paint.pass(&p, kind))
            };
            let out = &mut passes[pass];
            if infer && kind == KB_ITEM_WIRE && p.kind == KB_PRIM_POLYLINE {
                for pair in slice(&pts, p.first, p.count)?.windows(2) {
                    joints.wire((pair[0].x, pair[0].y), (pair[1].x, pair[1].y), p.item);
                }
            }
            if p.kind == KB_PRIM_TEXT && kind != KB_ITEM_PAD {
                let mut text = self.text_at(p.first, p.count)?.to_owned();
                if let Some((old, new)) = named.get(&id)
                    && self.is_reference(p.item)?
                    && let Some(unit) = text.strip_prefix(old.as_str())
                {
                    text = format!("{new}{unit}");
                }
                if layer == KB_LAYER_PIN_NAME as i32
                    && let Some(other) = self.looks.alternate(self.items[p.item as usize])
                {
                    text = other.to_owned();
                }
                if text.contains('{') {
                    text = text_vars::plain(&text);
                }
                if text.contains("${") || text.contains("@{") {
                    text = self.spelled_on(&text, layer, p.item, &vars);
                }
                let (shapes, level_box) = self.lettering_with_box(&p, &text, body_face)?;
                if let Some(tb) = level_box {
                    let raw = self.items[p.item as usize];
                    let key = if (raw.uuid_hi, raw.uuid_lo) != (0, 0) {
                        (raw.uuid_hi, raw.uuid_lo)
                    } else {
                        (0, p.item as u64)
                    };
                    new_text_boxes.push((key, tb));
                }
                for (shape, cut) in shapes {
                    for (shape, color) in self.inked(&p, id, if cut { 0x10161eff } else { color }, shape, body) {
                        out.push((Item { id, layer, color, shape }, p.item));
                    }
                }
                continue;
            }
            let a = xy(p.x0, p.y0);
            let b = xy(p.x1, p.y1);
            let w = mm(p.width);
            let stroke = if p.flags & KB_FLAG_FILLED != 0 {
                0.
            } else {
                w.max(0.001)
            };
            // The line around a filled shape. Copper of a zone has none, and a drawing on a sheet that
            // names no width has the usual one.
            let edge = match p.flags & KB_FLAG_FILLED != 0 && p.kind != KB_PRIM_TEXT {
                true if info.kind == KB_DOC_BOARD && kind == KB_ITEM_ZONE => 0.,
                true if w == 0. && matches!(layer as u32, KB_LAYER_SYMBOL | KB_LAYER_NOTES) => look::LINE,
                true => w,
                false => 0.,
            };
            if kind == KB_ITEM_DIMENSION {
                // The engine has the line between the points it measures, not what KiCad draws.
                if let Some(d) = self.dimensions.get(&p.item) {
                    out.extend(d.shapes().into_iter().map(|shape| (Item { id, layer, color, shape }, p.item)));
                    continue;
                }
            }
            // A polyline may have an open outline. Close it only for the fill.
            if self.kind == KB_DOC_SCHEMATIC && w > 0.
                && matches!(p.kind, KB_PRIM_POLYGON | KB_PRIM_POLYLINE | KB_PRIM_CIRCLE)
                && let Some(hatch) = self.hatching(self.items[p.item as usize], body, color)
            {
                let boundary = if p.kind == KB_PRIM_CIRCLE {
                    Shape::Circle(a, b[0], w)
                } else {
                    let vertices: std::sync::Arc<[XY]> = slice(&pts, p.first, p.count)?.iter().map(|pt| xy(pt.x, pt.y)).collect();
                    Shape::Polygon(vertices, w)
                };
                out.extend(hatch(boundary).into_iter().map(|(shape, color)| (Item { id, layer, color, shape }, p.item)));
            }
            let mut edges = vec![];
            let mut emit = |shape: Shape| {
                let border = match &shape {
                    Shape::Polygon(v, _) => Some(Shape::Polygon(v.clone(), edge)),
                    Shape::Circle(c, r, _) => Some(Shape::Circle(*c, *r, edge)),
                    _ => None,
                };
                edges.extend(border.filter(|_| edge > 0.));
                let shapes = self.styled(&p, id, color, shape, body);
                out.extend(shapes.into_iter().map(|(shape, color)| (Item { id, layer, color, shape }, p.item)))
            };
            match p.kind {
                KB_PRIM_LINE => emit(Shape::Line(a, b, w)),
                KB_PRIM_CIRCLE => emit(Shape::Circle(a, b[0], stroke)),
                KB_PRIM_ARC => {
                    let shape = arc(a, b, xy(p.x2, p.y2), if edge > 0. { edge } else { w });
                    if p.flags & KB_FLAG_FILLED != 0 {
                        // Filled as far as the line between its ends, which has no line of its own.
                        if let Some((v, _)) = look::outline(&shape) {
                            emit(Shape::Polygon(v.into(), 0.));
                        }
                        edges.clear();
                        edges.extend((edge > 0.).then_some(shape));
                    } else {
                        emit(shape);
                    }
                }
                KB_PRIM_TEXT => {
                    let mut text = self.text_at(p.first, p.count)?.to_owned();
                    if text.contains("${") || text.contains("@{") {
                        text = self.spelled_on(&text, layer, p.item, &vars);
                    }
                    let angle = mm(p.x2);
                    let (s, c) = angle.to_radians().sin_cos();
                    let shift = |left, right| {
                        if p.flags & left != 0 {
                            0.5
                        } else if p.flags & right != 0 {
                            -0.5
                        } else {
                            0.
                        }
                    };
                    let x = shift(KB_FLAG_LEFT, KB_FLAG_RIGHT) * text_width(&text) * b[1];
                    let y = shift(KB_FLAG_TOP, KB_FLAG_BOTTOM) * b[1];
                    emit(Shape::Text(
                        [a[0] + c * x + s * y, a[1] - s * x + c * y],
                        text,
                        b[1],
                        angle,
                    ));
                }
                KB_PRIM_POLYGON | KB_PRIM_POLYLINE | KB_PRIM_BEZIER => {
                    let v: Vec<_> = slice(&pts, p.first, p.count)?
                        .iter()
                        .map(|pt| xy(pt.x, pt.y))
                        .collect();
                    if p.kind == KB_PRIM_POLYGON {
                        emit(Shape::Polygon(v.into(), stroke))
                    } else if p.kind == KB_PRIM_BEZIER && v.len() == 4 {
                        let curve: Vec<XY> = (0..=32).map(|i| {
                            let t = f64::from(i) / 32.;
                            let u = 1. - t;
                            [0, 1].map(|k| {
                                u * u * u * v[0][k]
                                    + 3. * u * u * t * v[1][k]
                                    + 3. * u * t * t * v[2][k]
                                    + t * t * t * v[3][k]
                            })
                        }).collect();
                        let lines = |w| curve.windows(2).map(|c| Shape::Line(c[0], c[1], w)).collect::<Vec<_>>();
                        if p.flags & KB_FLAG_FILLED != 0 {
                            emit(Shape::Polygon(curve.clone().into(), 0.));
                            edges = if edge > 0. { lines(edge) } else { vec![] };
                        } else {
                            lines(w).into_iter().for_each(emit);
                        }
                    } else {
                        let t = self.items[p.item as usize];
                        if v.len() >= 3 && v.first() != v.last() && self.looks.areas.contains(&(t.uuid_hi, t.uuid_lo)) {
                            emit(Shape::Polygon(v.into(), stroke));
                            continue;
                        }
                        for pair in v.windows(2) {
                            emit(Shape::Line(pair[0], pair[1], w))
                        }
                    }
                }
                k => return Err(format!("Unsupported Blood primitive {k}")),
            }
            if !edges.is_empty() {
                let line = kicad_scene_Prim { flags: p.flags & !(KB_FLAG_FILLED | KB_FLAG_BACKGROUND), ..p };
                let color = *colors.get(&layer).unwrap_or(&0x9ca3afff);
                // Over the fills of the other parts of a symbol too.
                let out = &mut passes[if pass == 2 { 3 } else { pass }];
                for shape in edges {
                    let shapes = self.styled(&line, id, color, shape, body);
                    out.extend(shapes.into_iter().map(|(shape, color)| (Item { id, layer, color, shape }, p.item)));
                }
            }
        }
        if let Some(painted) = painted {
            painted.rest(&mut passes);
        }
        profile.mark("scene_letters");
        // Planes and inner tracks lie as they do in the board, seen from the front.
        let depth: HashMap<i32, usize> = self.layers.iter().filter(|l| l.copper).map(|l| {
            let name = l.name.as_str();
            let inner = name.strip_prefix("In").and_then(|n| n.strip_suffix(".Cu")).and_then(|n| n.parse().ok());
            (l.id, match name {
                "F.Cu" => 0,
                "B.Cu" => usize::MAX - 1,
                _ => inner.unwrap_or(usize::MAX - 2),
            })
        }).collect();
        // Group every board pass deterministically by layer/kind so same-color primitives
        // form long contiguous runs instead of fragmenting into thousands of GPU draw calls.
        let back_silk = self.layers.iter().find(|l| l.name == "B.SilkS").map(|l| l.id);
        let front_silk = self.layers.iter().find(|l| l.name == "F.SilkS").map(|l| l.id);
        let edge_cuts = self.layers.iter().find(|l| l.name == "Edge.Cuts").map(|l| l.id);
        let margin_layer = self.layers.iter().find(|l| l.name == "Margin").map(|l| l.id);
        let front_color = front.and_then(|id| colors.get(&id).copied());
        let rank = |pass: usize, item: &Item| -> usize {
            if info.kind != KB_DOC_BOARD {
                return 0;
            }
            match pass {
                0 => {
                    if let Some(&d) = depth.get(&item.layer) {
                        // Copper is above the rest, also that of the back, which is the deepest.
                        let up = usize::MAX - d;
                        if up < 1000 { 1000 + up } else { up }
                    } else if Some(item.layer) == back_silk {
                        900
                    } else {
                        1 + (item.layer.max(0) as usize).min(800)
                    }
                }
                1 | 2 => depth.get(&item.layer).map_or(0, |&d| usize::MAX - d),
                6 => {
                    if item.color == crate::canvas::TH_PAD_COLOR {
                        1
                    } else if Some(item.layer) == front && Some(item.color) == front_color {
                        0
                    } else {
                        // Group via copper rings by layer so multi-layer vias don't flip color
                        // 10+ times per via across thousands of vias.
                        2 + (item.layer.max(0) as usize)
                    }
                }
                7 => {
                    if Some(item.layer) == edge_cuts {
                        2200
                    } else if Some(item.layer) == margin_layer {
                        2100
                    } else if Some(item.layer) == front_silk {
                        2000
                    } else if item.layer < 0 {
                        3000
                    } else {
                        100 + (item.layer as usize).min(1800)
                    }
                }
                8 => usize::from(item.layer != KB_LAYER_HOLE as i32),
                _ => 0,
            }
        };
        if info.kind == KB_DOC_BOARD {
            let sort = |(n, pass): (usize, &mut Vec<(Item, u32)>)| pass.sort_by_cached_key(|(i, _)| rank(n, i));
            if passes.iter().map(Vec::len).sum::<usize>() < paint::FEW {
                passes.iter_mut().enumerate().for_each(sort);
            } else {
                std::thread::scope(|scope| passes.iter_mut().enumerate().for_each(|pass| _ = scope.spawn(|| sort(pass))));
            }
        }
        profile.mark("scene_sort");
        if infer {
            let dots = joints.dots(&self.items, &passes[1], |id| self.looks.dot(id, None));
            passes[5].extend(dots);
        }
        profile.mark("scene_dots");
        // Texts in fonts that were not looked up yet are drawn anew with the rest.
        if self.lay_out_wanted()? {
            return self.refresh();
        }
        self.fonts.forget_read();
        if info.kind == KB_DOC_BOARD {
            let cuts = self.layers.iter().find(|l| l.name == "Edge.Cuts").map(|l| l.id);
            let edges: Vec<Shape> = passes.iter().flatten().filter(|(i, _)| Some(i.layer) == cuts).map(|(i, _)| i.shape.clone()).collect();
            let drills = if no_drills { vec![] } else { self.read_drills(&edges)? };
            if (carry.is_some() || steady.is_some()) && !self.drills.is_empty() {
                // The first chart or map: it goes by all that is on the board.
                return self.refresh();
            }
            passes[7].retain(|(_, i)| !self.redrawn(*i));
            // Notes are above the holes, or a mark could not be seen in a large one.
            passes[8].extend(drills);
            passes[8].sort_by_key(|(i, _)| rank(8, i));
        }
        if !new_text_boxes.is_empty() {
            self.text_boxes.extend(new_text_boxes);
        }
        profile.mark("scene_draw");
        if let Some(s) = steady {
            match s.patch(self, passes, &rank) {
                Ok(patched) => {
                    let mut scene = patched.scene;
                    self.owners = patched.owners;
                    self.spare = patched.spare;
                    if patched.classes {
                        let classes = self.classes();
                        scene.classes = self.owners.iter().map(|&i| classes[i as usize]).collect();
                    }
                    if patched.nets {
                        let nets = patched.keep.nets();
                        scene.nets = self.owners.iter().map(|&i| nets[i as usize]).collect();
                    }
                    scene.pieces = if same_pieces && !patched.classes { patched.pieces } else { self.drawn_pieces() };
                    scene.cell_boxes = self.drawn_cell_boxes();
                    self.keep = Some(patched.keep.at(info.revision, spelled));
                    (self.prims, self.points) = (prims, pts);
                    profile.mark("scene_patch");
                    return self.finish(scene);
                }
                Err((before, back)) => {
                    passes = back;
                    carry = self.carry(before, prims.len());
                    if carry.is_none() {
                        // Nothing is kept now, so this one is drawn as a whole.
                        return self.refresh();
                    }
                }
            }
        }
        let recycle::Merged { items: out, owners, boxes, ends } = match &carry {
            Some(c) => c.merge(passes, rank),
            None => recycle::Merged::whole(passes),
        };
        self.owners = owners.into();
        profile.mark("scene_merge");
        let classes = self.classes();
        let mut scene = Scene::boxed(out, boxes);
        scene.pictures = pictures.into();
        scene.pieces = self.drawn_pieces();
        scene.cell_boxes = self.drawn_cell_boxes();
        if !classes.is_empty() {
            scene.classes = self.owners.iter().map(|&i| classes[i as usize]).collect();
        }
        if info.kind == KB_DOC_BOARD {
            let mut known: HashMap<(u32, u32), u64> = HashMap::new();
            let mut keys = Vec::with_capacity(self.items.len());
            for (i, t) in self.items.iter().enumerate() {
                if let Some(key) = carry.as_ref().and_then(|c| c.net(i)) {
                    keys.push(key);
                    continue;
                }
                keys.push(match known.get(&(t.net_off as u32, t.net_len as u32)) {
                    Some(&key) => key,
                    None => {
                        let key = if t.net_len == 0 { 0 } else { crate::canvas::net_key(self.text_at(t.net_off, t.net_len)?) };
                        known.insert((t.net_off as u32, t.net_len as u32), key);
                        key
                    }
                });
            }
            scene.nets = self.owners.iter().map(|&i| keys[i as usize]).collect();
            self.keep = (plain && self.drills.is_empty()).then(|| recycle::Keep::new(info.revision, ends, keys, spelled));
        }
        if info.kind == KB_DOC_SCHEMATIC {
            // For `pin_icons`. Those of a board are many, and nobody asks for them.
            (self.prims, self.points) = (prims, pts);
        }
        profile.mark("scene_bounds");
        self.finish(scene)
    }
    /// What a scene has apart from the shapes of the items.
    fn finish(&mut self, mut scene: Scene) -> R<()> {
        let mut profile = Profile::start();
        if self.kind == KB_DOC_BOARD {
            scene.copper_layers = self.layers.iter().filter(|l| l.copper).map(|l| l.id).collect();
            scene.tethers = self.drawn_tethers();
            profile.mark("finish_tethers");
            scene.net_names = self.net_names.clone();
            if scene.items().len() >= paint::FEW {
                // The first click after an edit has the places of all shapes at hand, here and in the engine, which
                // sorts its items when it is first asked where they are. Nothing else asks it meanwhile.
                let h = self.h;
                std::thread::scope(|scope| {
                    scope.spawn(|| _ = scene.places());
                    _ = read(1024, |p, n, r| unsafe { api().kb_hit_test(h, 0, 0, 0, std::ptr::null(), 0, p, n, r) });
                });
            }
            profile.mark("finish_places");
            scene.hidden.extend(
                self.layers
                    .iter()
                    .filter(|layer| {
                        layer.name.rsplit_once('.').is_some_and(|(_, name)| {
                            matches!(name, "Mask" | "Paste" | "CrtYd" | "Courtyard" | "Fab")
                        })
                    })
                    .map(|layer| layer.id),
            );
        }
        scene.keep_fills = self.kind == KB_DOC_SCHEMATIC;
        if matches!(self.kind, KB_DOC_BOARD | KB_DOC_SCHEMATIC) {
            self.worksheet(&mut scene);
        }
        profile.mark("finish_sheet");
        self.scene = Some(scene);
        Ok(())
    }

    /// Spell the nets of what is not as it was, or of everything.
    fn name_nets(&mut self, followed: Option<&recycle::Followed>) -> R<()> {
        use crate::canvas::{NetName, net_key};
        if self.kind != KB_DOC_BOARD {
            return Ok(());
        }
        let mut names = std::mem::take(&mut self.net_names);
        if followed.is_none() {
            names = Default::default();
        }
        let mut seen = std::collections::HashSet::new();
        let anew: Box<dyn Iterator<Item = &Raw>> = match followed {
            Some(f) => Box::new(f.anew(&self.items).map(|(_, t)| t)),
            None => Box::new(self.items.iter()),
        };
        for t in anew.filter(|t| t.net_len != 0) {
            if !seen.insert((t.net_off, t.net_len)) {
                continue;
            }
            let name = self.text_at(t.net_off, t.net_len)?;
            let key = net_key(name);
            if !names.contains_key(&key) {
                std::sync::Arc::make_mut(&mut names).insert(key, NetName::new(name));
            }
        }
        self.net_names = names;
        Ok(())
    }
    fn worksheet(&mut self, scene: &mut Scene) {
        use crate::editors::page_settings::parse_page_settings;
        let schematic = self.kind == KB_DOC_SCHEMATIC;
        let project = self.copy().0;
        if self.layout.as_ref().is_none_or(|layout| layout.project != project) {
            self.layout = Some(std::sync::Arc::new(self.load_layout(schematic)));
        }
        // Paper and title can change independently of every scene item. Read only
        // the two small sections. Older engines expose them only in the snapshot.
        if let Ok(paper) = self.section("paper") {
            let block = self.section("title_block").ok().map(|n| n.compact()).unwrap_or_default();
            let root = if schematic { "kicad_sch" } else { "kicad_pcb" };
            self.page = parse_page_settings(&format!("({root} {} {block})", paper.compact())).ok();
        } else if self.page.is_none() {
            self.page = self.render().ok().and_then(|raw| {
                parse_page_settings(std::str::from_utf8(&raw).ok()?).ok()
            });
        }
        if let (Some(layout), Some(page)) = (&self.layout, &self.page) {
            scene.draw_page(layout, page, schematic);
        }
    }

    pub(super) fn load_layout(&mut self, schematic: bool) -> crate::canvas::worksheet::Layout {
        let project = self.copy().0.to_owned();
        let pro_file = self.project_file();
        let pro_dir = pro_file.parent().unwrap_or(&self.folder);
        let config: Value = fs::read(&pro_file).ok()
            .and_then(|v| serde_json::from_slice(&v).ok()).unwrap_or_default();
        let key = if schematic { "schematic" } else { "pcbnew" };
        let name = config[key]["page_layout_descr_file"].as_str().unwrap_or_default();
        let source = if name.is_empty() {
            None
        } else if let Some(name) = name.strip_prefix("kicad-embed://") {
            self.render().ok().and_then(|bytes| {
                let text = std::str::from_utf8(&bytes).ok()?;
                let reply = dispatch("DecodeWorksheet", &serde_json::json!({"text":text, "name":name})).ok()?;
                Some(reply["worksheet"].as_str()?.to_string())
            })
        } else {
            let path = pro_dir.join(name.strip_prefix("${KIPRJMOD}/").unwrap_or(name));
            path.extension().is_some_and(|x| x=="kicad_wks").then(||fs::read_to_string(path).ok()).flatten()
        };
        let template = source.and_then(|src| sexpr::parse(&src).ok())
            .filter(|n| matches!(n.key(), "page_layout" | "kicad_wks"));
        let ext = if schematic { "kicad_sch" } else { "kicad_pcb" };
        crate::canvas::worksheet::Layout {
            project,
            file: format!("{}.{ext}", self.project),
            template: template.map(crate::canvas::worksheet::Template::new),
            path: "/".into(),
            page: "1".into(),
            count: "1".into(),
            variables: serde_json::from_value(config["text_variables"].clone()).unwrap_or_default(),
        }
    }

    /// The engine's scene as this view has it, until the turn is dropped. The views of a sheet share one
    /// document, and each can show another copy of it, where a symbol can have another unit.
    pub(super) fn shown_scene(&self) -> agents::Turn {
        let turn = agents::person();
        if let Some((project, path)) = &self.here {
            // An older engine does not know the question and draws the unit that the file has first.
            let (op, input) = ("scene.show_copy", serde_json::json!({ "project": project, "sheet_path": path }).to_string());
            let _ = read(64, |p, n, r| unsafe { api().kb_doc_engine_dispatch(self.h, op.as_ptr(), op.len(), input.as_ptr(), input.len(), p, n, r) });
        }
        turn
    }
    fn hits(&self, [x, y]: XY, t: f64) -> R<Vec<u32>> {
        let (x, y, t) = (units(x)?, units(y)?, units(t)?);
        // One click asks about the same place several times. A sheet can look otherwise on each of its copies.
        let asked = (self.rev, [x, y, t]);
        let board = self.kind == KB_DOC_BOARD;
        if board && let Some(known) = self.picked.borrow().iter().find(|p| p.0 == asked) {
            return Ok(known.1.clone());
        }
        let found = self.hits_asked([x, y], t)?;
        if board {
            let mut picked = self.picked.borrow_mut();
            picked.truncate(3);
            picked.push_front((asked, found.clone()));
        }
        Ok(found)
    }
    fn hits_asked(&self, [x, y]: [i64; 2], t: i64) -> R<Vec<u32>> {
        let _turn = self.shown_scene();
        // Over the pours of a large board a hit test takes milliseconds, and one with too little room is made twice.
        let mut found = read(1024, |p, n, r| unsafe {
            api().kb_hit_test(self.h, x, y, t, std::ptr::null(), 0, p, n, r)
        })?;
        if self.kind == KB_DOC_BOARD {
            // A teardrop is made with the pours and has no name to edit it by; what it lies on does.
            found.retain(|&i| !self.items.get(i as usize).is_some_and(|t| t.kind == KB_ITEM_ZONE && t.uuid_hi | t.uuid_lo == 0));
        }
        if !self.dimensions.is_empty() {
            found.retain(|i| !self.dimensions.contains_key(i));
            let on = self.dimensions.iter().filter(|(_, d)| d.touches([mm(x), mm(y)], mm(t)));
            let mut on: Vec<u32> = on.map(|(&i, _)| i).collect();
            on.sort_unstable();
            // One in a footprint stands for the footprint, whose pads and what is on them come first.
            let (inside, free): (Vec<_>, Vec<_>) = on.into_iter().partition(|&i| self.items.get(i as usize).is_some_and(|t| t.parent != KB_NONE));
            found.splice(0..0, free);
            found.extend(inside);
        }
        // What lies on a picture is easier to miss than the picture.
        found.extend(self.drills_at([mm(x), mm(y)], mm(t)));
        found.extend(self.pictures_at([mm(x), mm(y)], mm(t)));
        Ok(found)
    }
}

/// What `Session::changes` gives, for a thread that lets the person go first.
pub(super) fn changes_of(h: u64, since: u64, limit: u32) -> R<Value> {
    let raw = {
        let _turn = agents::background();
        read(1 << 16, |p, n, r| unsafe { api().kb_changes(h, since, limit, p, n, r) })?
    };
    serde_json::from_slice(&raw).map_err(|e| e.to_string())
}

/// Reads a document's present state on another thread. Rebuilding the scene of a large board takes
/// Blood 0.1 s, which the UI thread does not have.
pub struct Reader {
    doc: Doc,
    base: u64,
    changes: Vec<Change>,
    unsaved: bool,
    /// It is from a twin, which has all there is to a document and not only what a reading gives.
    whole: bool,
}
impl Reader {
    /// Agents wait while the sheet or board is read; so does a click. They do not wait for the names of nets.
    pub fn read(mut self) -> R<Self> {
        library()?;
        {
            let _turn = agents::background();
            self.doc.refresh()?;
            self.changes = self.doc.since(self.base)?;
            self.unsaved = self.doc.unsaved_known()?;
        }
        if self.doc.classes_stale() && self.doc.nets_wanted().is_some() {
            match self.doc.nets_reader().read() {
                Ok(Some(mut names)) => _ = names.install(&mut self.doc),
                // A sheet changed meanwhile: the next read has its colours.
                Ok(None) => return Ok(self),
                Err(e) => {
                    log::warn!("Net class colours: {e}");
                    self.doc.give_up_classes();
                    return Ok(self);
                }
            }
        }
        let _turn = agents::background();
        if self.doc.classes_stale() && (self.doc.current()? != self.doc.rev || self.doc.nets_wanted().is_some()) {
            return Ok(self);
        }
        // The sheet is drawn all the same, in the colours known so far.
        if let Err(e) = self.doc.show_classes() {
            log::warn!("Net class colours: {e}");
        }
        Ok(self)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn outline_text(
        at: XY,
        text: &str,
        face: &str,
        wide_mm: f64,
        high_mm: f64,
        angle_deg: f64,
        hjust: i64,
        vjust: i64,
        bold: bool,
        italic: bool,
        mirror: bool,
        spacing: f64,
        files: &str,
    ) -> Option<(Vec<Vec<XY>>, Vec<Vec<XY>>)> {
        board_text::outline_text(at, text, face, wide_mm, high_mm, angle_deg, hjust, vjust, bold, italic, mirror, spacing, files)
    }
}

fn arc(a: XY, b: XY, c: XY, w: f64) -> Shape {
    let [x, y] = [b[0] - a[0], b[1] - a[1]];
    let [u, v] = [c[0] - a[0], c[1] - a[1]];
    let det = 2. * (x * v - u * y);
    if det.abs() < 1e-14 {
        return Shape::Line(a, c, w);
    }
    let (p, q) = (x * x + y * y, u * u + v * v);
    let center = [a[0] + (p * v - q * y) / det, a[1] + (x * q - u * p) / det];
    let angle = |pt: XY| (center[1] - pt[1]).atan2(pt[0] - center[0]).to_degrees();
    let start = angle(a);
    let mut sweep = (angle(c) - start).rem_euclid(360.);
    if (angle(b) - start).rem_euclid(360.) > sweep {
        sweep -= 360.
    }
    Shape::Arc(
        center,
        (a[0] - center[0]).hypot(a[1] - center[1]),
        start,
        sweep,
        w,
    )
}

use crate::editors::sexpr;
use crate::editors::track_corners::Bend;
use crate::editors::via_stacks::Stack;

fn kind_name(t: Raw) -> &'static str {
    match t.kind {
        KB_ITEM_FOOTPRINT => "footprint",
        KB_ITEM_PAD => "pad",
        KB_ITEM_TRACK => "track",
        KB_ITEM_VIA => "via",
        KB_ITEM_ZONE => "zone",
        KB_ITEM_GROUP => "group",
        KB_ITEM_SYMBOL => "symbol",
        KB_ITEM_WIRE => "wire",
        KB_ITEM_BUS => "bus",
        KB_ITEM_JUNCTION => "junction",
        KB_ITEM_LABEL => "label",
        KB_ITEM_FIELD | KB_ITEM_TEXT => "text",
        KB_ITEM_PIN => "pin",
        KB_ITEM_SHEET_PIN => "sheet_pin",
        KB_ITEM_SHEET => "sheet",
        KB_ITEM_NO_CONNECT => "no_connect",
        KB_ITEM_DIMENSION => "dimension",
        KB_ITEM_IMAGE => "picture",
        KB_ITEM_STITCHING => "via_stitching",
        _ => "graphic",
    }
}
impl Doc {
    fn is_reference(&self, item: u32) -> R<bool> {
        let t = self.items.get(item as usize).ok_or("Invalid Blood primitive owner")?;
        Ok(t.kind == KB_ITEM_FIELD && self.text_at(t.name_off, t.name_len)? == "Reference")
    }
    /// The symbols whose reference in the copy shown differs from the property: that, and theirs.
    fn named(&self) -> R<HashMap<u64, (String, String)>> {
        let mut out = HashMap::new();
        if self.kind != KB_DOC_SCHEMATIC || self.here.is_none() {
            return Ok(out);
        }
        for (id, i) in self.index.iter() {
            let t = self.items[i];
            if t.kind != KB_ITEM_SYMBOL || (t.uuid_hi, t.uuid_lo) == (0, 0) {
                continue;
            }
            let node = self.expression(t)?;
            let Some(old) = node.all("property").find(|p| p.arg(0) == "Reference").map(|p| p.arg(1)) else { continue };
            if let Some(new) = self.reference(&node).filter(|new| *new != old) {
                out.insert(id, (old, new));
            }
        }
        Ok(out)
    }
    /// A schematic symbol's reference in the copy of the sheet shown.
    fn reference(&self, node: &sexpr::Sexpr) -> Option<String> {
        if self.kind != KB_DOC_SCHEMATIC {
            return None;
        }
        let (project, here) = self.copy();
        instances::reference(node, project, here)
    }
    fn copy(&self) -> (&str, Option<&str>) {
        self.here.as_ref().map_or((&self.project, None), |(project, path)| (project, Some(path)))
    }
    /// The document's revision and whether it has changes that are not on disk, from the engine.
    fn ask_unsaved(&self) -> R<(u64, bool)> {
        let mut info = kicad_ffi_Info::default();
        status("info", waited(|| unsafe { api().kb_doc_info(self.h, &mut info) }))?;
        Ok((info.revision, info.dirty != 0))
    }
    fn source(&self, t: Raw) -> R<String> {
        // With too little room the engine writes it twice, and these are long.
        let room = if matches!(t.kind, KB_ITEM_FOOTPRINT | KB_ITEM_ZONE) { 1 << 18 } else { 1024 };
        let mut raw = read(room, |p, n, r| unsafe {
            api().kb_item_sexpr(self.h, 0, t.uuid_hi, t.uuid_lo, p, n, r)
        })?;
        raw.shrink_to_fit();
        decode_snapshot(raw)
    }
    fn expression(&self, t: Raw) -> R<sexpr::Sexpr> {
        sexpr::parse(&self.source(t)?).map_err(|e| format!("Item parse: {e:?}"))
    }
    pub(super) fn stage(&self, tx: u64, t: Raw, edit: &Edit) -> R<()> {
        let (h, hi, lo) = (self.h, t.uuid_hi, t.uuid_lo);
        let a = api();
        if let Edit::Rotate { center, degrees, .. } = edit
            && self.kind == KB_DOC_SCHEMATIC && matches!(t.kind, KB_ITEM_LABEL | KB_ITEM_SHEET | KB_ITEM_TEXT) && degrees % 90. == 0.
        {
            let mut n = self.expression(t)?;
            if autoplace::labels::turn(&mut n, *center, (degrees / 90.) as i64, &self.ratios()) {
                let text = sections::as_filed(&n);
                return status("turn", waited(|| unsafe { a.kb_tx_put(h, tx, hi, lo, text.as_ptr(), text.len()) }));
            }
        }
        if let Edit::Rotate { center, degrees, .. } = edit && t.kind == KB_ITEM_IMAGE {
            let mut n = self.expression(t)?;
            let board_version = (self.kind == KB_DOC_BOARD)
                .then(|| self.file_version().ok())
                .flatten();
            pictures::turn_for(&mut n, *center, *degrees, board_version)?;
            let text = if self.kind == KB_DOC_SCHEMATIC { sections::as_filed(&n) } else { sections::board_item(&n) };
            return status("turn", waited(|| unsafe { a.kb_tx_put(h, tx, hi, lo, text.as_ptr(), text.len()) }));
        }
        if let Edit::Rotate { center, degrees, .. } = edit
            && self.kind == KB_DOC_BOARD
            && t.kind == KB_ITEM_FOOTPRINT
            && self.file_version().is_ok_and(|v| v < pictures::PICTURE_TRANSFORM_SINCE)
        {
            let mut n = self.expression(t)?;
            if n.all("image").next().is_some() {
                board_edits::rotate_footprint_with(&mut n, *center, *degrees, self.file_version().ok())?;
                let text = sections::board_item(&n);
                return status("turn", waited(|| unsafe { a.kb_tx_put(h, tx, hi, lo, text.as_ptr(), text.len()) }));
            }
        }
        if t.kind == KB_ITEM_GRAPHIC && t.prim_count == 0 && matches!(edit, Edit::Move { .. } | Edit::Rotate { .. }) {
            let mut n = self.expression(t)?;
            if drills::is_map(&n) {
                // Turning a map does nothing, as its marks are at the holes.
                if let Edit::Move { delta, .. } = edit {
                    drills::shift(&mut n, *delta);
                }
                let text = sections::board_item(&n);
                return status("move", waited(|| unsafe { a.kb_tx_put(h, tx, hi, lo, text.as_ptr(), text.len()) }));
            }
        }
        let code = match edit {
            Edit::Move { delta: [x, y], .. } => {
                let (x, y) = (units(*x)?, units(*y)?);
                waited(|| unsafe { a.kb_tx_move(h, tx, hi, lo, x, y) })
            }
            Edit::Rotate {
                center: [x, y],
                degrees,
                ..
            } => {
                let (by, x, y) = (units(*degrees)?, units(*x)?, units(*y)?);
                waited(|| unsafe { a.kb_tx_rotate(h, tx, hi, lo, by, x, y) })
            }
            Edit::Delete { .. } => waited(|| unsafe { a.kb_tx_delete(h, tx, hi, lo) }),
            _ => return Err("Unsupported edit".into()),
        };
        status("stage", code)
    }
}

/// What the undo history calls an edit.
fn op_label(edit: &Edit) -> &'static str {
    use crate::editors::recut::Recut;
    use crate::editors::tools::{Corner, Form, Mend, Together};
    match edit {
        Edit::DragTrack { .. } => "Drag",
        Edit::SpreadTracks { .. } => "Spread tracks",
        Edit::Tune { .. } => "Tune",
        Edit::Retune { .. } => "Edit tuning pattern",
        Edit::Flip { .. } => "Flip",
        Edit::Mirrored { .. } | Edit::MirroredAbout { .. } => "Mirror",
        Edit::Duplicate { .. } => "Duplicate",
        Edit::Drag { .. } | Edit::DragFree { .. } | Edit::DragTurned { .. } => "Drag",
        Edit::Zone { .. } => "Add zone",
        Edit::Graphic { .. } => "Draw",
        Edit::Redraw { .. } => "Change shape",
        Edit::Dimension { .. } => "Add dimension",
        Edit::Unfill { .. } => "Unfill zones",
        Edit::BreakTrack { .. } => "Break track",
        Edit::Autoplace { .. } => "Autoplace fields",
        Edit::ChangeText { .. } => "Change to",
        Edit::SwapPlaces { .. } => "Swap",
        Edit::AlignToGrid { .. } => "Align to grid",
        Edit::SwapLabels { .. } => "Swap labels",
        Edit::Unfold { .. } => "Unfold from bus",
        Edit::PutOn { what, .. } => match what {
            crate::editors::tools::PutOn::Wires { .. } => "Wire pins",
            crate::editors::tools::PutOn::NoConnects => "No connect pins",
            crate::editors::tools::PutOn::Labels(_) => "Label pins",
        },
        Edit::Sheet { .. } | Edit::SheetFromDesignBlock { .. } => "Draw sheet",
        Edit::SheetPin { .. } => "Add sheet pin",
        Edit::SheetPins { .. } => "Add sheet pins",
        Edit::DropPins { .. } => "Clean up sheet pins",
        Edit::BreakWires { slice, .. } => if *slice { "Slice wire" } else { "Break wire" },
        Edit::CutCorners { how, .. } => match how {
            Corner::Fillet { .. } => "Fillet",
            Corner::Chamfer { .. } => "Chamfer",
            Corner::Dogbone { .. } => "Dogbone corners",
            Corner::Extend => "Extend lines to meet",
        },
        Edit::OptimizeTracks { .. } => "Optimize tracks",
        Edit::Recut { how, .. } => match how {
            Recut::Trim => "Trim shape",
            Recut::Extend => "Extend line or arc",
        },
        Edit::PutTogether { how, .. } => match how {
            Together::Merge => "Merge outlines",
            Together::Subtract => "Subtract outlines",
            Together::Intersect => "Intersect outlines",
        },
        Edit::Convert { to, .. } => match to {
            Form::Polygon { .. } => "Convert to polygon",
            Form::Zone { spec } if spec.keepout.is_some() => "Convert to rule area",
            Form::Zone { .. } => "Convert to zone",
            Form::Lines => "Convert to lines",
            Form::Tracks => "Convert to tracks",
            Form::Arc => "Create arc",
        },
        Edit::Mend { how, .. } => match how {
            Mend::Simplify { .. } => "Simplify outlines",
            Mend::Heal { .. } => "Heal shapes",
        },
        Edit::Outset { .. } => "Outset",
        Edit::Stack { was: None, .. } => "Place microvia stack",
        Edit::Stack { .. } => "Edit microvia stack",
        Edit::StackFrom { .. } => "Create microvia stack",
        Edit::Stitching { was: None, .. } => "Create via stitching",
        Edit::Stitching { .. } => "Edit via stitching",
        Edit::LeaveOut { .. } => "Exclude via from stitching",
        Edit::GiveBack { .. } => "Clear via stitching exclusions",
        Edit::Rebuild { .. } => "Regenerate",
        Edit::Delete { .. } => "Delete",
        Edit::Move { .. } => "Move",
        Edit::Rotate { .. } => "Rotate",
        Edit::MergeZones { .. } => "Merge zones",
        Edit::CutZone { .. } => "Add zone cutout",
        Edit::CopyZone { points, .. } => if points.is_some() { "Add zone" } else { "Duplicate zone" },
        Edit::CleanUp { .. } => "Clean up tracks and vias",
        Edit::TidyDrawings { .. } => "Clean up graphics",
        Edit::Teardrops { .. } => "Edit teardrops",
        Edit::Pad { .. } => "Edit pad",
        Edit::Text { .. } => "Add text",
        Edit::Plate { what, .. } => match what {
            crate::editors::tools::Plate::TextBox => "Draw text box",
            crate::editors::tools::Plate::Table => "Draw table",
            crate::editors::tools::Plate::Barcode => "Add barcode",
            crate::editors::tools::Plate::Point => "Add point",
        },
        Edit::SetProperties { changes } => match changes.first().map(|c| (&*c.1, &*c.2)) {
            Some(("Locked", "yes")) => "Lock",
            Some(("Locked", _)) => "Unlock",
            Some(("Width", _)) => "Track width",
            Some(("Size", _)) => "Via size",
            Some((unused_pads::KEY, _)) => "Unused pads",
            _ => "Edit properties",
        },
        _ => "Edit properties",
    }
}

fn json_result(call: impl FnMut(*mut u8, usize, *mut u64) -> i32) -> R<Value> {
    let bytes = read(4096, call)?;
    serde_json::from_slice(&bytes).map_err(|e| format!("Invalid Blood event data: {e}"))
}

/// Of the circle through three points.
fn centre([ax, ay]: XY, [bx, by]: XY, [cx, cy]: XY) -> Option<XY> {
    let (bx, by, cx, cy) = (bx - ax, by - ay, cx - ax, cy - ay);
    let d = 2. * (bx * cy - by * cx);
    let (b, c) = (bx * bx + by * by, cx * cx + cy * cy);
    (d.abs() > 1e-12).then(|| [ax + (cy * b - by * c) / d, ay + (bx * c - cx * b) / d])
}
fn uuid_text(hi: u64, lo: u64) -> String {
    let d = format!("{hi:016x}{lo:016x}");
    format!("{}-{}-{}-{}-{}", &d[..8], &d[8..12], &d[12..16], &d[16..20], &d[20..])
}
fn uuid_words(address: &str) -> Option<(u64, u64)> {
    let bytes = address.as_bytes();
    if bytes.len() != 36
        || !bytes.iter().enumerate().all(|(i, &b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return None;
    }
    let n = u128::from_str_radix(&address.replace('-', ""), 16).ok()?;
    Some(((n >> 64) as u64, n as u64))
}

impl Doc {
    fn history_result(&mut self, op: &str, actor: &str, code: i32) -> R<()> {
        if code == KB_E_DEPENDENCY {
            let conflict = self.conflict(actor).unwrap_or(Value::Null);
            if conflict["status"] == "DEPENDENCY"
                && let Some(who) = conflict["actor"].as_str().filter(|id| !id.is_empty())
            {
                return Err(format!("Cannot {op} until {who} undoes a dependent edit"));
            }
            return Err(format!("Cannot {op} while another edit depends on this item"));
        }
        status(op, code)?;
        self.refresh()
    }
}

impl Session for Doc {
    fn route_start(&mut self, path: &Path, at: XY, grid: Option<XY>, layer: &str, reach: Joining) -> R<Start> {
        self.route_start(path, at, grid, layer, reach)
    }
    fn hold_track(&mut self, ids: &[u64], at: XY, free: bool, alone: bool) -> R<Option<track_drag::Held>> {
        self.hold_track(ids, at, free, alone)
    }
    fn grab_point(&mut self, ids: &[u64], at: XY, grid: XY) -> R<XY> {
        self.grab_point(ids, at, grid)
    }
    fn hold_block(&mut self, ids: &[u64], at: XY, free: bool) -> R<Option<track_drag::Held>> {
        self.hold_block(ids, at, free)
    }
    fn drag_lead(&mut self, held: &track_drag::Held, to: XY, way: Way) -> R<track_drag::Dragged> {
        self.drag_lead(held, to, way)
    }
    fn spread_lead(&mut self, root: u64, tracks: &[u64], from: XY, to: XY, distance: f64) -> R<track_drag::Dragged> {
        self.spread_lead(root, tracks, from, to, distance)
    }
    fn route_lead(
        &mut self, net: &str, layer: &str, sizes: routing::Sizes, from: XY, to: XY, raw: XY, bend: Bend, way: Way, reach: Joining,
    ) -> R<Lead> {
        self.route_lead(net, layer, sizes, from, to, raw, bend, way, reach)
    }
    fn tune_start(&mut self, path: &Path, at: XY, layer: &str, reach: f64, spec: &TuneSpec) -> R<Option<Tuned>> {
        self.tune_start(path, at, layer, reach, spec)
    }
    fn tune_lead(&mut self, start: &Tuned, pattern: &crate::editors::sexpr::Sexpr) -> R<Tuned> {
        self.tune_lead(start, pattern)
    }
    fn tuning_at(&mut self, ids: &[u64]) -> R<Option<crate::editors::tune::Placed>> {
        self.tuning_at(ids)
    }
    fn tuning_box(&self, ids: &[u64]) -> R<Option<crate::editors::tune::TuningBox>> {
        self.tuning_box(ids)
    }
    fn optimized(&self) -> track_drag::optimize::Tally {
        self.optimized
    }
    fn recut_lead(&mut self, ids: &[u64], at: XY, how: crate::editors::recut::Recut, unseen: u16) -> R<Option<crate::editors::recut::Lead>> {
        self.recut_lead(ids, at, how, unseen)
    }
    fn pair_start(&mut self, path: &Path, at: XY, grid: Option<XY>, layer: &str, reach: Joining) -> R<PairStart> {
        self.pair_start(path, at, grid, layer, reach)
    }
    fn pair_lead(
        &mut self, nets: &Two<String>, leg: &PairLeg, sizes: PairSizes, to: XY, raw: XY, straight: bool, way: Way, reach: Joining, vias: Option<&crate::editors::tools::Span>,
    ) -> R<PairLead> {
        self.pair_lead(nets, leg, sizes, to, raw, straight, way, &reach, vias)
    }
    fn layer_span(&mut self, from: &str, next: &str, at: XY, mode: crate::editors::tools::ViaSpans, sizes: [(f64, f64); 2], presets: Vec<crate::editors::via_stacks::Stack>) -> R<Option<crate::editors::tools::Span>> {
        Doc::layer_span(self, from, next, at, mode, sizes, presets)
    }
    fn check_layer_change(&mut self, from: &str, next: &str, pair: Option<&[String; 2]>, span: Option<&crate::editors::tools::Span>, at: XY, anchor: Option<RouteTarget>) -> R<String> {
        self.check_layer_change(from, next, pair, span, at, anchor)
    }
    fn sizes_on(&mut self, net: &str, mate: Option<&str>, layer: &str, at: XY) -> R<Option<Ruled>> {
        self.ruled_sizes(net, mate, layer, at, true, None)
    }
    fn via_sizes(&mut self, net: &str, layer: &str, at: XY, span: &crate::editors::tools::Span) -> R<Option<[f64; 2]>> {
        Ok(self.ruled_sizes(net, None, layer, at, true, Some(span))?.and_then(|r| Some([r.via?, r.drill?])))
    }
    fn via_fits(&mut self, net: &str, at: XY, sizes: routing::Sizes) -> R<bool> {
        self.via_fits(net, at, sizes)
    }
    fn via_pushes(&mut self, net: &str, at: XY, sizes: routing::Sizes, span: Option<&crate::editors::tools::Span>) -> R<bool> {
        self.via_pushes(net, at, sizes, span)
    }
    fn span_fits(&mut self, net: &str, at: XY, span: &crate::editors::tools::Span) -> R<bool> {
        self.span_fits(net, at, span)
    }
    fn start_fill(&mut self) -> R<Fill> {
        Doc::start_fill(self)
    }
    fn install_fill(&mut self, actor: &str, filled: &Filled) -> R<Vec<u64>> {
        Doc::install_fill(self, actor, filled)
    }
    fn ghost(&mut self, edits: &[Edit]) -> R<Vec<Item>> {
        Doc::ghost(self, edits)
    }
    fn special_clip(&mut self, clip: &str, how: paste_special::References, no_nets: bool) -> R<String> {
        Doc::special_clip(self, clip, how, no_nets)
    }
    fn unseen(&mut self, pins: bool, icons: bool, fields: bool) -> R<Vec<Item>> {
        Doc::unseen(self, pins, icons, fields)
    }
    fn unit_of(&self, id: u64) -> R<units::Unit> {
        Doc::unit_of(self, id)
    }
    fn class_net(&mut self, id: u64) -> R<Option<String>> {
        Doc::class_net(self, id)
    }
    fn bus_alias_item(&mut self, id: u64) -> R<Option<super::BusAliasItem>> {
        Doc::bus_alias_item(self, id)
    }
    fn sch_highlight_target(&mut self, id: u64) -> R<Option<super::SchHighlightTarget>> {
        Doc::sch_highlight_target(self, id)
    }
    fn nets_of_pins(&mut self) -> R<(String, crate::editors::schematic_review::PinNets)> {
        Doc::nets_of_pins(self)
    }
    fn sch_highlight_nets_for(&mut self, conn: &str, bus_members: bool) -> R<Vec<String>> {
        Doc::sch_highlight_nets_for(self, conn, bus_members)
    }
    fn all_nets(&mut self) -> R<Vec<String>> {
        Doc::all_nets(self)
    }
    fn swappable(&mut self) -> R<std::sync::Arc<Vec<pin_swaps::Swappable>>> {
        let now = (self.revision(), self.here.clone());
        if let Some((_, pins)) = self.known_pins.as_ref().filter(|k| k.0 == now) {
            return Ok(pins.clone());
        }
        let pins = std::sync::Arc::new(Doc::swappable(self)?);
        self.known_pins = Some((now, pins.clone()));
        Ok(pins)
    }
    fn pin_icons(&self) -> R<Vec<Item>> {
        Doc::pin_icons(self)
    }
    fn sheet_pin_spots(&mut self) -> R<Vec<(u64, on_pins::PinSpot)>> {
        Doc::sheet_pin_spots(self)
    }
    fn in_place_of_pins(&self, ids: &[u64]) -> R<Vec<u64>> {
        Doc::in_place_of_pins(self, ids)
    }
    fn pin_name(&self, id: u64) -> R<String> {
        let t = self.raw(id)?;
        Ok(self.text_at(t.name_off, t.name_len)?.to_owned())
    }
    fn owner(&self, id: u64) -> R<u64> {
        Doc::owner(self, id)
    }
    fn reference_of(&mut self, id: u64) -> R<Option<String>> {
        Doc::reference_of(self, id)
    }
    fn part_lines(&mut self, scene: &Scene) -> R<Vec<part_names::PartLine>> {
        Doc::part_lines(self, scene)
    }
    fn part_sides(&self, ids: &[u64]) -> HashMap<u64, Option<bool>> {
        Doc::part_sides(self, ids)
    }
    fn word_of(&self, id: u64) -> R<&'static str> {
        Doc::word_of(self, id)
    }
    fn table_cells_for_uuids(&self, uuids: &std::collections::HashSet<String>) -> Vec<u64> {
        Doc::table_cells_for_uuids(self, uuids)
    }
    fn table_cell_grid_pos(&self, id: u64) -> Option<(u64, usize, usize)> {
        Doc::table_cell_grid_pos(self, id)
    }
    fn table_cell_range(&self, a: u64, b: u64) -> Option<Vec<u64>> {
        Doc::table_cell_range(self, a, b)
    }
    fn paste_into_table_cells(&mut self, actor: &str, cell_ids: &[u64], clip_text: &str) -> R<bool> {
        Doc::paste_into_table_cells(self, actor, cell_ids, clip_text)
    }
    fn mirrorable(&self, ids: &[u64], slanted: bool) -> R<(Vec<u64>, super::Skipped)> {
        Doc::mirrorable(self, ids, slanted)
    }
    fn out_of_sheet(&self, at: XY) -> R<Option<f64>> {
        Doc::out_of_sheet(self, at)
    }
    fn free_ends(&mut self) -> R<Vec<loose_ends::LooseEnd>> {
        Doc::free_ends(self)
    }
    fn unit_labels(&mut self, ids: &[u64]) -> R<Vec<Vec<u64>>> {
        Doc::unit_labels(self, ids)
    }
    fn bus_nets(&mut self, id: u64, near: XY) -> R<(XY, Vec<String>)> {
        Doc::bus_nets(self, id, near)
    }
    fn field_templates(&self) -> Vec<(String, bool)> {
        Doc::templates(self)
    }
    fn sheet_choices(&self, id: u64, key: &str, now: &str) -> Vec<String> {
        Doc::choices(self, id, key, now)
    }
    fn filed(&self, id: u64) -> R<super::Filed> {
        let t = self.raw(id)?;
        let n = if pieces::is_pad(id) {
            let (_, at, part) = self.pad_in_file(self.piece_at(id)?)?;
            part.all("pad").nth(at).cloned().ok_or("The pad is not in its footprint")?
        } else if matches!(t.kind, KB_ITEM_PIN | KB_ITEM_SHEET_PIN) {
            // On the sheet these are where the symbol has them, which their own nodes do not say.
            return Ok(super::Filed { key: "pin".into(), at: [mm(t.at_x), mm(t.at_y)], ..Default::default() });
        } else {
            self.node_of(id)?
        };
        // `node_of` gives a part's field as a text on the board.
        let field = pieces::is_piece(id) && !pieces::is_pad(id) && self.kind != KB_DOC_SCHEMATIC && {
            let part = self.expression(self.get(self.owner(id)?)?)?;
            part.items()[self.place_in(&part, id)?].key() == "property"
        };
        let layers = n.get("layers").or(n.get("layer")).map(|l| l.items()[1..].iter().map(|l| l.text()).collect()).unwrap_or_default();
        let round = matches!(n.key(), "gr_arc" | "fp_arc") || self.kind == KB_DOC_SCHEMATIC && n.key() == "arc";
        let bow = || Some([n.xy("start")?, n.xy("mid")?, n.xy("end")?]).and_then(|[a, b, c]| centre(a, b, c));
        let first = || n.get("pts").or_else(|| n.at(&["polygon", "pts"]))?.xy("xy");
        let at = if pieces::is_piece(id) { None } else {
            n.xy("at").or_else(|| if round { bow() } else { None }).or_else(|| n.xy("center")).or_else(|| n.xy("start")).or_else(first)
        };
        Ok(super::Filed {
            // KiCad reads a sheet's polyline of two points as a plain line.
            key: if n.key() == "polyline" && n.get("pts").is_some_and(|p| p.items().len() == 3) { "line" } else if field { "property" } else { n.key() }.to_owned(),
            sort: n.get("type").map(|s| s.arg(0)).unwrap_or_default(),
            layers,
            at: at.unwrap_or([mm(t.at_x), mm(t.at_y)]),
        })
    }
    fn uuid(&self, id: u64) -> R<String> {
        if let Some(c) = self.table_cell(id) {
            if c.uuid_str.is_empty() {
                return Err(format!("Item {id} has no UUID"));
            }
            return Ok(c.uuid_str.clone());
        }
        if let Ok(t) = self.raw(id) {
            if (t.uuid_hi, t.uuid_lo) == (0, 0) {
                return Err(format!("Item {id} has no UUID"));
            }
            return Ok(uuid_text(t.uuid_hi, t.uuid_lo));
        }
        if let Some((hi, lo)) = self.groups.sch_uuid(id) {
            return Ok(uuid_text(hi, lo));
        }
        Err(format!("Item {id} has no UUID"))
    }
    fn has_uuid(&self, id: u64) -> bool {
        if let Some(c) = self.table_cell(id) {
            return !c.uuid_str.is_empty();
        }
        match self.raw(id) {
            Ok(t) => (t.uuid_hi, t.uuid_lo) != (0, 0),
            Err(_) => self.groups.sch_uuid(id).is_some(),
        }
    }
    fn show_copy(&mut self, project: &str, path: &str) -> R<bool> {
        if self.kind != KB_DOC_SCHEMATIC || self.copy() == (project, Some(path)) {
            return Ok(false);
        }
        let before = self.here.replace((project.to_owned(), path.to_owned()));
        if let Err(e) = self.refresh() {
            self.here = before;
            return Err(e);
        }
        Ok(true)
    }
    fn shown_project_dir(&self) -> Option<&Path> {
        self.place.project_file.as_deref().and_then(Path::parent)
    }
    fn shown_copy(&self) -> Option<(String, String)> {
        self.here.clone()
    }
    fn item_nets(&mut self) -> R<Vec<(String, String)>> {
        self.sheet_item_nets()
    }
    fn remote_keys(&self) -> BTreeSet<String> {
        self.remote_keys.borrow().clone()
    }
    fn show_remote(&mut self, fields: HashMap<String, String>) -> R<bool> {
        if *self.remote == fields {
            return Ok(false);
        }
        self.remote = std::sync::Arc::new(fields);
        self.refresh().map(|()| true)
    }
    fn show_place(&mut self, place: text_vars::Place) -> R<bool> {
        if self.kind != KB_DOC_SCHEMATIC || self.place == place {
            return Ok(false);
        }
        let project_changed = self.place.project_file != place.project_file;
        let before = project_changed.then(|| self.root_project_file());
        self.place = place;
        if project_changed {
            self.layout = None;
            // Line widths, colours and dots are those of the project.
            if before != Some(self.root_project_file()) {
                self.invalidate_project_looks();
            }
        }
        if !project_changed && !self.placed.get() {
            return Ok(false);
        }
        self.refresh().map(|()| true)
    }
    fn sheets_mark(&self) -> u64 {
        self.looks.sheets
    }
    fn symbol_and_wire_counts(&self) -> (usize, usize) {
        let (mut symbols, mut wires) = (0, 0);
        for t in &self.items {
            if t.parent == KB_NONE {
                if t.kind == KB_ITEM_SYMBOL {
                    symbols += 1;
                } else if t.kind == KB_ITEM_WIRE {
                    wires += 1;
                }
            }
        }
        (symbols, wires)
    }
    fn reread_project(&mut self) -> R<()> {
        Doc::invalidate_project_looks(self);
        self.refresh()
    }
    fn show_classes(&mut self) -> R<bool> {
        Doc::show_classes(self)
    }
    fn classes_stale(&self) -> bool {
        Doc::classes_stale(self)
    }
    fn take_redrawn(&mut self) -> bool {
        std::mem::take(&mut self.looks.redrawn)
    }
    fn review(&mut self, focus: &ReviewFocus) -> R<Review> {
        Doc::review(self, focus)
    }
    fn placed(&self, ids: &[String]) -> (Vec<u64>, Vec<Child>) {
        Doc::placed(self, ids)
    }
    fn child(&mut self, address: &str) -> R<Child> {
        self.find_child(address)
    }
    fn with_number(&self, part: u64, number: &str) -> R<Vec<u64>> {
        Doc::with_number(self, part, number)
    }
    fn find(&mut self, address: &str) -> R<u64> {
        let address = address.trim();
        if address.is_empty() {
            return Err("Expected a UUID or reference".into());
        }
        if let Some(pair) = uuid_words(address) {
            if let Some(&id) = self
                .stable
                .get(&pair)
                .filter(|id| self.index.contains_key(id) || self.groups.sch_uuid(**id) == Some(pair))
            {
                return Ok(id);
            }
            if let Some(id) = self.piece_named(pair) {
                return Ok(id);
            }
            // Tuning patterns are not drawn, but can be cut with their tracks.
            let own = Raw { uuid_hi: pair.0, uuid_lo: pair.1, ..Raw::default() };
            if self.kind == KB_DOC_BOARD && self.expression(own).is_ok_and(|n| n.key() == "generated") {
                return Ok(self.known(pair));
            }
            return Err(format!("Unknown item UUID {address}"));
        }
        // Fields may be hidden. Read the actual property, never infer an
        // address from a component's value or the visible text primitives.
        if self.refs.is_none() {
            let mut refs = HashMap::new();
            for (id, i) in self.index.iter() {
                let t = self.items[i];
                if !matches!(t.kind, KB_ITEM_FOOTPRINT | KB_ITEM_SYMBOL)
                    || (t.uuid_hi, t.uuid_lo) == (0, 0)
                {
                    continue;
                }
                let node = self.expression(t)?;
                let Some(field) = node
                    .all("property")
                    .find(|p| p.arg(0) == "Reference")
                    .or_else(|| node.all("fp_text").find(|p| p.arg(0) == "reference"))
                else {
                    continue;
                };
                let name = self.reference(&node).unwrap_or_else(|| field.arg(1));
                refs.entry(name.to_ascii_uppercase())
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(id));
            }
            self.refs = Some(refs);
        }
        match self
            .refs
            .as_ref()
            .unwrap()
            .get(&address.to_ascii_uppercase())
        {
            Some(Some(id)) => Ok(*id),
            Some(None) => Err(format!(
                "Ambiguous reference {address}, specify an item UUID"
            )),
            None => Err(format!("Unknown reference {address}")),
        }
    }

    fn claim(&mut self, actor: Actor<'_>, ids: &[u64], areas: &[[f64; 4]], ttl_ms: u64) -> R<u64> {
        let mut items = Vec::with_capacity(ids.len());
        for &id in ids {
            let t = self.get(id)?;
            if (t.uuid_hi, t.uuid_lo) == (0, 0) {
                return Err("Cannot claim an item without a UUID".into());
            }
            items.push(kicad_ffi_Uuid {
                hi: t.uuid_hi,
                lo: t.uuid_lo,
            });
        }
        let mut boxes = Vec::with_capacity(areas.len());
        for &[x0, y0, x1, y1] in areas {
            boxes.push(kicad_ffi_Region {
                x0: units(x0)?,
                y0: units(y0)?,
                x1: units(x1)?,
                y1: units(y1)?,
                layers: u64::MAX,
            });
        }
        let mut token = 0;
        let name = actor.blood_id();
        status("claim", waited(|| unsafe {
            api().kb_claim(
                self.h,
                name.as_ptr(),
                name.len(),
                u32::from(actor == Actor::Person),
                items.as_ptr(),
                items.len(),
                boxes.as_ptr(),
                boxes.len(),
                ttl_ms,
                &mut token,
            )
        }))?;
        Ok(token)
    }
    fn heartbeat(&mut self, actor: &str, token: u64, ttl_ms: u64) -> R<()> {
        status("renew claim", waited(|| unsafe {
            api().kb_claim_heartbeat(self.h, actor.as_ptr(), actor.len(), token, ttl_ms)
        }))
    }
    fn release(&mut self, actor: &str, token: u64) -> R<()> {
        status("release claim", waited(|| unsafe {
            api().kb_claim_release(self.h, actor.as_ptr(), actor.len(), token)
        }))
    }
    fn changes(&mut self, since: u64, limit: u32) -> R<Value> {
        json_result(|p, n, r| unsafe { api().kb_changes(self.h, since, limit, p, n, r) })
    }
    fn conflict(&mut self, actor: &str) -> R<Value> {
        json_result(|p, n, r| unsafe {
            api().kb_conflict(self.h, actor.as_ptr(), actor.len(), p, n, r)
        })
    }
    fn notices(&mut self, actor: &str, clear: bool) -> R<Value> {
        json_result(|p, n, r| unsafe {
            api().kb_notices(
                self.h,
                actor.as_ptr(),
                actor.len(),
                u32::from(clear),
                p,
                n,
                r,
            )
        })
    }
    fn hold(&mut self, id: u64, on: bool) -> R<()> {
        let t = self.get(id)?;
        status("hold", unsafe {
            api().kb_hold(self.h, t.uuid_hi, t.uuid_lo, u32::from(on))
        })
    }

    fn handle(&self) -> u64 {
        self.h
    }
    fn refresh(&mut self) -> R<()> {
        Doc::refresh(self)
    }
    fn current(&mut self) -> R<u64> {
        // Unlike `kb_doc_info`, this does not rebuild the scene.
        self.changes(self.rev, 1)?["revision"].as_u64().ok_or_else(|| "Missing revision".into())
    }
    fn unsaved(&self) -> R<bool> {
        Ok(self.ask_unsaved()?.1)
    }
    fn unsaved_known(&self) -> R<bool> {
        self.known_dirty.or_ask(self.rev, self.saved_revision()?, || self.ask_unsaved())
    }
    fn delta(&self, since: u64) -> Option<std::sync::Arc<delta::Delta>> {
        self.deltas.since(since)
    }
    fn since(&mut self, revision: u64) -> R<Vec<Change>> {
        let log = self.changes(revision, 4096)?;
        let mut changes = Vec::new();
        for c in log["changes"].as_array().into_iter().flatten() {
            let ids = ["created", "modified", "deleted"]
                .iter()
                .flat_map(|k| c[*k].as_array().into_iter().flatten())
                .filter_map(|u| self.stable.get(&uuid_words(u.as_str()?)?).copied())
                .collect();
            let side = |k: &str| c["bounds"][0][k].as_i64().map(mm);
            changes.push(Change {
                revision: c["revision"].as_u64().unwrap_or_default(),
                actor: c["actor"].as_str().unwrap_or_default().into(),
                label: c["label"].as_str().unwrap_or_default().into(),
                undo: c["undo"] == true,
                replay_of: c["replay_of"].as_u64().unwrap_or(0),
                redo: c["redo"] == true,
                redo_cleared: c["redo_cleared"] == true,
                ids,
                area: (|| Some([side("x0")?, side("y0")?, side("x1")?, side("y1")?]))(),
            });
        }
        Ok(changes)
    }
    fn origin(&self) -> std::sync::Weak<dyn Origin> {
        let origin: Option<std::sync::Arc<dyn Origin>> = self.open.as_ref().map(|o| o.open.clone() as _);
        origin.as_ref().map_or(std::sync::Weak::<Open>::new(), std::sync::Arc::downgrade)
    }
    fn views(&self) -> usize {
        self.open.as_ref().map_or(0, |o| o.open.views.load(std::sync::atomic::Ordering::SeqCst))
    }
    fn give_up(&mut self) {
        if let Some(open) = &mut self.open {
            open.give_up();
        }
    }
    fn nets_wanted(&self) -> Option<NetsKey> {
        Doc::nets_wanted(self)
    }
    fn nets_reader(&self) -> NetsReader {
        NetsReader::new(self)
    }
    fn install_nets(&mut self, reader: &mut NetsReader) -> bool {
        reader.install(self)
    }
    fn reader(&self) -> Reader {
        let mut doc = Doc::default();
        doc.h = self.h;
        doc.rev = self.rev;
        doc.deltas = self.deltas.clone();
        doc.stable = self.stable.clone();
        doc.pieces = self.pieces.clone();
        doc.project = self.project.clone();
        doc.folder = self.folder.clone();
        doc.page = self.page.clone();
        doc.layout = self.layout.clone();
        doc.here = self.here.clone();
        doc.project_gen = self.project_gen;
        doc.place = self.place.clone();
        doc.remote = self.remote.clone();
        doc.fonts = self.fonts.clone();
        doc.looks = self.looks.clone();
        doc.pictures = self.pictures.clone();
        doc.drills = self.drills.clone();
        // With names that are known already they need not be looked up for the colours.
        doc.sheet_nets = self.sheet_nets.clone();
        Reader { base: self.rev, unsaved: false, whole: false, changes: vec![], doc }
    }
    fn twin(&mut self) -> Box<dyn Session + Send> {
        Box::new(self.doubled())
    }
    fn read_since(&mut self, base: u64) -> R<Reader> {
        let _turn = agents::person();
        let changes = self.since(base)?;
        let unsaved = self.unsaved_known()?;
        Ok(Reader { base, changes, unsaved, whole: true, doc: std::mem::take(self) })
    }
    fn no_stacks(&self) -> bool {
        self.stacks.none()
    }
    fn movable(&self, ids: &[u64]) -> bool {
        let free = |id: &u64| self.index.get(id).is_some_and(|&i| self.items[i].flags & KB_FLAG_LOCKED == 0) && self.inherited_lock(*id).is_none();
        self.kind == KB_DOC_BOARD && ids.iter().all(free)
    }
    fn install(&mut self, reader: Reader) -> Option<(Vec<Change>, bool)> {
        let Reader { base, unsaved, whole, changes, mut doc } = reader;
        // Item numbers are handed out here too, so a read is only good if nothing was read since.
        if doc.h != self.h
            || base != self.rev
            || doc.here != self.here
            || doc.place != self.place
            || doc.remote != self.remote
            || doc.project_gen != self.project_gen
        {
            return None;
        }
        if whole {
            // This view keeps the document open and says how wires are dragged. A twin has neither to say.
            (doc.open, doc.free_wires) = (self.open.take(), self.free_wires);
            let was = std::mem::replace(self, doc);
            was.let_go();
            return Some((changes, unsaved));
        }
        self.placed.set(doc.placed.get());
        std::mem::swap(&mut self.remote_keys, &mut doc.remote_keys);
        self.locked.clear();
        self.version.set(None);
        self.refs = None;
        self.rev = doc.rev;
        self.redo_count = doc.redo_count;
        self.kind = doc.kind;
        std::mem::swap(&mut self.groups, &mut doc.groups);
        std::mem::swap(&mut self.items, &mut doc.items);
        self.cutters = Default::default();
        std::mem::swap(&mut self.ids, &mut doc.ids);
        std::mem::swap(&mut self.index, &mut doc.index);
        std::mem::swap(&mut self.stable, &mut doc.stable);
        std::mem::swap(&mut self.pieces, &mut doc.pieces);
        std::mem::swap(&mut self.strings, &mut doc.strings);
        std::mem::swap(&mut self.layers, &mut doc.layers);
        std::mem::swap(&mut self.scene, &mut doc.scene);
        std::mem::swap(&mut self.keep, &mut doc.keep);
        std::mem::swap(&mut self.deltas, &mut doc.deltas);
        std::mem::swap(&mut self.known_dirty, &mut doc.known_dirty);
        std::mem::swap(&mut self.zone_lines, &mut doc.zone_lines);
        std::mem::swap(&mut self.owners, &mut doc.owners);
        std::mem::swap(&mut self.text_boxes, &mut doc.text_boxes);
        std::mem::swap(&mut self.dimensions, &mut doc.dimensions);
        std::mem::swap(&mut self.pictures, &mut doc.pictures);
        std::mem::swap(&mut self.drills, &mut doc.drills);
        std::mem::swap(&mut self.fonts, &mut doc.fonts);
        std::mem::swap(&mut self.looks, &mut doc.looks);
        std::mem::swap(&mut self.sheet_nets, &mut doc.sheet_nets);
        self.repour.append(&mut doc.repour);
        if doc.airwires.made() {
            std::mem::swap(&mut self.airwires, &mut doc.airwires);
        }
        std::mem::swap(&mut self.net_names, &mut doc.net_names);
        doc.let_go();
        Some((changes, unsaved))
    }
    fn take_over(&mut self) -> R<String> {
        let c = self.conflict("")?;
        let item = c["item"].as_str().and_then(uuid_words);
        let items: Vec<_> = item.map(|(hi, lo)| kicad_ffi_Uuid { hi, lo }).into_iter().collect();
        let side = |r: &Value, k: &str| r[k].as_i64();
        let areas: Vec<_> = c["area"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| {
                Some(kicad_ffi_Region {
                    x0: side(r, "x0")?,
                    y0: side(r, "y0")?,
                    x1: side(r, "x1")?,
                    y1: side(r, "y1")?,
                    layers: r["layers"].as_u64()?,
                })
            })
            .collect();
        let mut token = 0;
        status("take over", waited(|| unsafe {
            api().kb_claim(self.h, "".as_ptr(), 0, 1, items.as_ptr(), items.len(), areas.as_ptr(), areas.len(), 1000, &mut token)
        }))?;
        self.release("", token)?;
        agents::forget(self.h, &[c["token"].as_u64().unwrap_or_default()]);
        Ok(c["actor"].as_str().unwrap_or_default().into())
    }

    fn mark_saved(&mut self) -> R<()> {
        status("mark saved", waited(|| unsafe { api().kb_doc_mark_saved(self.h) }))
    }
    fn mark_saved_at(&mut self, revision: u64) -> R<()> {
        let mut known = true;
        let code = waited(|| unsafe { api().doc_mark_saved_at(self.h, revision) }.unwrap_or_else(|| {
            known = false;
            KB_OK as i32
        }));
        if known { status("mark saved", code) } else { Err("The engine is older than this app".into()) }
    }
    fn saved_revision(&self) -> R<Option<u64>> {
        let mut revision = 0;
        let mut known = true;
        let code = waited(|| unsafe { api().doc_saved_revision(self.h, &mut revision) }.unwrap_or_else(|| {
            known = false;
            KB_OK as i32
        }));
        if !known {
            return Ok(None);
        }
        status("saved revision", code).map(|()| Some(revision))
    }
    fn saves_behind(&self) -> bool {
        api().can_mark_saved_at()
    }
    fn zone_read(&mut self, op: &str, input: &Value) -> R<String> {
        let bytes = serde_json::to_vec(input).map_err(|e| e.to_string())?;
        let reply = read(65536, |p, n, r| unsafe {
            api().kb_doc_engine_dispatch(
                self.h,
                op.as_ptr(),
                op.len(),
                bytes.as_ptr(),
                bytes.len(),
                p,
                n,
                r,
            )
        })?;
        decode_snapshot(reply)
    }
    fn commit_zones(&mut self, actor: &str, base_seq: u64, replacements: &[Value]) -> R<()> {
        if self.rev != base_seq {
            return Err("Stale zone preview".into());
        }
        let label = "Update zone fills";
        let mut tx = 0;
        status("begin zone transaction", unsafe {
            api().kb_tx_begin(
                self.h,
                actor.as_ptr(),
                actor.len(),
                label.as_ptr(),
                label.len(),
                &mut tx,
            )
        })?;
        let request = serde_json::json!({"tx":tx,"base_seq":base_seq,"replacements":replacements});
        match self.zone_read("zone.commit", &request) {
            Ok(reply) => {
                // Success consumes the transaction even if the response is malformed.
                self.refresh()?;
                let value: Value = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
                if value["ok"] != true {
                    return Err("Unexpected zone commit response".into());
                }
                Ok(())
            }
            Err(e) => {
                status("zone rollback", unsafe { api().kb_tx_rollback(self.h, tx) })?;
                Err(e)
            }
        }
    }
    fn plan_update(&mut self, parts: &sexpr::Sexpr, sheets: update_pcb::Sheets, options: UpdateOptions) -> R<BoardUpdate> {
        self.plan_board_update(parts, sheets, options)
    }
    fn footprint_shelf(&mut self, ids: &[u64], to: Option<&str>) -> R<Shelf> {
        self.shelf(ids, to)
    }
    fn commit_update(&mut self, actor: &str, update: BoardUpdate) -> R<Vec<u64>> {
        if update.revision != self.rev {
            return Err("The board changed since this list was made. Look at the new one".into());
        }
        self.commit_batch(actor, "Update PCB from schematic", update.batch)
    }
    fn section(&self, name: &str) -> R<crate::editors::sexpr::Sexpr> {
        Doc::section(self, name)
    }
    fn mend_places(&mut self, actor: &str, path: &Path) -> R<Option<String>> {
        Doc::mend_places(self, actor, path)
    }
    fn mend_parts(&mut self, actor: &str) -> R<Option<(String, bool)>> {
        Doc::mend_parts(self, actor)
    }
    fn mend_nets(&mut self, actor: &str, path: &Path) -> R<bool> {
        Doc::mend_nets(self, actor, path)
    }
    fn mend_lines(&mut self, actor: &str, path: &Path) -> R<bool> {
        Doc::mend_lines(self, actor, path)
    }
    fn mend_tables(&mut self, actor: &str, path: &Path) -> R<bool> {
        Doc::mend_tables(self, actor, path)
    }
    fn mend_words(&mut self, actor: &str) -> R<Option<(u32, Option<String>)>> {
        Doc::mend_words(self, actor)
    }
    fn board_version(&self) -> R<i64> {
        self.file_version()
    }
    fn put_sections(&mut self, actor: &str, label: &str, sections: &[crate::editors::sexpr::Sexpr]) -> R<()> {
        Doc::put_sections(self, actor, label, sections)
    }
    fn write_charts(&mut self, actor: &str) -> R<()> {
        Doc::write_charts(self, actor)
    }
    fn new_drawing(&self, kind: &str, layer: &str) -> R<(String, String)> {
        Doc::new_drawing(self, kind, layer)
    }
    fn put_items(&mut self, actor: &str, label: &str, items: Vec<crate::editors::sexpr::Sexpr>, spare: &[String]) -> R<()> {
        // A symbol's definition goes by its name, and before what is drawn from it.
        let (defs, items): (Vec<_>, Vec<_>) = items.into_iter().partition(|n| n.key() == "symbol" && n.get("lib_id").is_none());
        if defs.is_empty() && spare.is_empty() {
            return self.commit_batch(actor, label, Batch { put: items, ..Default::default() }).map(|_| ());
        }
        let key = |name: &str| {
            let (mut hi, mut lo) = (0, 0);
            status("symbol definition ID", unsafe { api().kb_definition_id(name.as_ptr(), name.len(), &mut hi, &mut lo) }).map(|_| (hi, lo))
        };
        let mut keys = defs.iter().map(|d| key(&d.arg(0))).collect::<R<Vec<_>>>()?;
        let gone = spare.iter().map(|n| key(n).map(|(uuid_hi, uuid_lo)| Raw { uuid_hi, uuid_lo, ..Default::default() })).collect::<R<_>>()?;
        for n in &items {
            keys.push(uuid_words(&n.get("uuid").ok_or("The item has no UUID")?.arg(0)).ok_or("Invalid item UUID")?);
        }
        let batch = Batch { made: (defs.len()..defs.len() + items.len()).collect(), put: defs.into_iter().chain(items).collect(), gone, ..Default::default() };
        let filed = |n: &crate::editors::sexpr::Sexpr| if n.key() == "symbol" { change_symbol::filed(n) } else { sections::as_filed(n) };
        self.commit_keyed(actor, label, batch, keys, filed).map(|_| ())
    }
    fn has_redo(&self) -> bool {
        self.redo_count != 0
    }
    fn revision(&self) -> u64 {
        self.rev
    }
    fn drawings(&mut self) -> R<tidy_drawings::Drawings> {
        Doc::drawings(self)
    }
    fn numbered(&mut self) -> R<Vec<reannotate::Numbered>> {
        Doc::numbered(self)
    }
    fn rings(&mut self) -> R<Vec<unused_pads::Ring>> {
        Doc::rings(self)
    }
    fn counting(&mut self, path: &Path) -> R<statistics::Counting> {
        Doc::counting(self, path)
    }
    fn counted(&self, ids: &[u64], entered: Option<u64>) -> Vec<u64> {
        Doc::counted(self, ids, entered)
    }
    fn question(&mut self, path: &Path, item: u64, other: Option<u64>, layer: &str, units: &str) -> R<resolution::Question> {
        Doc::question(self, path, item, other, layer, units)
    }
    fn rule_question(&mut self, path: &Path, rules: &str, name: &str) -> R<resolution::Question> {
        Doc::rule_question(self, path, rules, name)
    }
    fn all_copper_pieces(&mut self) -> R<cleanup::Copper> {
        Doc::copper_pieces(self)
    }
    fn looks(&mut self, id: u64) -> R<(Vec<pads::Look>, bool)> {
        Doc::looks(self, id)
    }
    fn pad_at(&mut self, at: XY, t: f64, layer: &str) -> R<Option<(u64, usize)>> {
        Doc::pad_at(self, at, t, layer)
    }
    fn drop_sites(&mut self) -> R<Vec<teardrops::Site>> {
        Doc::drop_sites(self)
    }
    fn lines(&mut self) -> R<Vec<bulk::Line>> {
        Doc::lines(self)
    }
    fn spots(&mut self, ids: &[u64], parts: bool) -> R<Vec<arrange::Spot>> {
        Doc::spots(self, ids, parts)
    }
    fn mending(&mut self, ids: &[u64], how: crate::editors::tools::Mend) -> R<usize> {
        Ok(self.mend(ids, how)?.1)
    }
    fn own_pads(&self, id: u64) -> Vec<u64> {
        Doc::own_pads(self, id)
    }
    fn pad_place(&self, id: u64) -> R<(u64, usize)> {
        Doc::pad_place(self, id)
    }
    fn whole_stacks(&mut self, ids: &[u64]) -> R<Vec<u64>> {
        Doc::whole_stacks(self, ids)
    }
    fn stitch_plan(&mut self, edit: &Edit) -> R<Option<stitching::Plan>> {
        Doc::stitch_plan(self, edit)
    }
    fn restitch(&mut self, actor: &str, label: &str, again: &stitching::Again) -> R<Option<u64>> {
        Doc::restitch(self, actor, label, again)
    }
    fn retune(&mut self, actor: &str, label: &str, again: &tuning::Retune) -> R<tuning::Retuned> {
        Doc::retune(self, actor, label, again)
    }
    fn stitched_after(&mut self, zones: &[String]) -> R<Vec<stitching::Again>> {
        Doc::stitched_after(self, zones)
    }
    fn stitched_among(&mut self, ids: &[u64]) -> R<Vec<stitching::Again>> {
        Doc::stitched_among(self, ids)
    }
    fn stitchings(&mut self) -> R<Vec<stitching::Placed>> {
        Doc::stitchings(self)
    }
    fn stitched_by(&mut self, id: u64) -> R<Option<u64>> {
        Doc::stitched_by(self, id)
    }
    fn drafted(&mut self, area: &crate::editors::stitching::Area, changes: &[(String, String)]) -> R<(crate::editors::stitching::Area, Properties)> {
        Doc::drafted(self, area, changes)
    }
    fn generators(&mut self) -> R<Vec<stitching::Generator>> {
        Doc::generators(self)
    }
    fn take_repour(&mut self) -> Vec<String> {
        std::mem::take(&mut self.repour)
    }
    fn stack_at(&mut self, ids: &[u64]) -> R<Option<via_stacks::Placed>> {
        Doc::stack_at(self, ids)
    }
    fn stack_footing(&mut self, stack: &Stack, at: XY, grid: XY, reach: f64) -> R<via_stacks::Footing> {
        Doc::stack_footing(self, stack, at, grid, reach)
    }
    fn stack_fits(&mut self, net: &str, stack: &Stack, steps: usize) -> R<bool> {
        Doc::stack_fits(self, net, stack, steps)
    }
    fn outset_sources(&mut self, id: u64) -> R<Vec<(String, outset::Source)>> {
        Doc::outset_sources(self, id)
    }
    fn wires(&mut self, ids: &[u64]) -> R<Vec<[XY; 2]>> {
        Ok(self.lines_of(ids)?.into_iter().map(|l| l.1).collect())
    }
    fn wire_labels(&mut self, ids: &[u64]) -> R<Vec<(u64, usize, XY)>> {
        self.labels_on(ids)
    }
    fn corners(&mut self, ids: &[u64], how: crate::editors::tools::Corner) -> R<corner_cuts::Tally> {
        Ok(self.cut_corners(ids, how)?.1)
    }
    fn merging(&mut self, ids: &[u64]) -> R<zone_shapes::Merging> {
        Doc::merging(self, ids)
    }
    fn zones(&mut self) -> R<Vec<figures::ZoneLine>> {
        Doc::zones(self)
    }
    fn board_zone_names_by_id(&self) -> R<Vec<(u64, String)>> {
        Doc::board_zone_names_by_id(self)
    }
    fn slant_wires(&mut self, free: bool) {
        self.free_wires = free;
    }
    fn pulled(&mut self, ids: &[u64]) -> R<sheet_drag::Pulled> {
        Doc::pulled(self, ids)
    }
    fn pivot(&mut self, ids: &[u64], turn: bool) -> R<pivots::Pivot> {
        Doc::pivot(self, ids, turn)
    }
    fn orientation(&mut self, ids: &[u64]) -> R<f64> {
        Doc::orientation(self, ids)
    }
    fn figure(&mut self, id: u64) -> R<Option<figures::Drawn>> {
        if pieces::is_piece(id) { Ok(None) } else { Doc::figure(self, id) }
    }
    fn footprint_curves(&mut self, id: u64, layer: &str) -> R<Vec<crate::editors::corners::Figure>> {
        figures::footprint_curves(&self.expression(self.get(id)?)?, layer)
    }
    fn nearest_open(&mut self, ids: &[u64]) -> R<Vec<u64>> {
        Doc::nearest_open(self, ids)
    }
    fn facing(&mut self, ids: &[u64]) -> R<Vec<u64>> {
        Doc::facing(self, ids)
    }
    fn net_sizes(&mut self, path: &Path, nets: BTreeSet<String>) -> R<HashMap<String, bulk::NetSizes>> {
        Doc::net_sizes(self, path, nets)
    }
    fn group_member_at(&self, at: XY, tolerance: f64, scene: &Scene) -> R<Option<u64>> {
        if let Some(id) = self.hit_matching(at, tolerance, scene, |id| self.groups.contains_member(id))? {
            return Ok(Some(id));
        }
        // The origin of a two-pad part can be in empty space between pads.
        // Accept that anchor only if the footprint has a visible shape.
        let nearby = self.items.iter().zip(&self.ids).filter_map(|(t, &id)| {
            if t.kind != KB_ITEM_FOOTPRINT || !self.groups.contains_member(id) { return None; }
            let distance = (mm(t.at_x) - at[0]).hypot(mm(t.at_y) - at[1]);
            (distance <= tolerance).then_some((distance, id))
        });
        Ok(nearby.filter(|&(_, id)| scene.items().iter().enumerate().any(|(i, item)| item.id == id && scene.shows(i)))
            .min_by(|a,b| a.0.total_cmp(&b.0)).map(|(_,id)| id))
    }
    fn parent_group(&self, ids: &[u64], expand: bool) -> R<Option<(u64, Vec<u64>)>> {
        self.groups.enclosing(ids, expand)
    }
    fn direct_parent_group(&self, id: u64) -> Option<u64> {
        self.groups.direct_parent(id)
    }
    fn child_group_in(&self, id: u64, entered: Option<u64>) -> Option<u64> {
        self.groups.child_group_in(id, entered)
    }
    fn is_group_ancestor(&self, ancestor: u64, descendant: u64) -> bool {
        self.groups.is_ancestor(ancestor, descendant)
    }
    fn is_group(&self, id: u64) -> bool {
        self.groups.is_group(id)
    }
    fn group_leaves(&self, ids: &[u64]) -> Vec<u64> {
        self.groups.leaves(ids)
    }
    fn promote_in_group(&self, ids: &[u64], entered: Option<u64>) -> Vec<u64> {
        self.groups.promote_in_group(ids, entered, |id| self.owner(id).ok())
    }
    fn promote_contained_in_group(
        &self,
        ids: &[u64],
        entered: Option<u64>,
        group_fits: &dyn Fn(u64, &[(u64, usize)]) -> bool,
    ) -> Vec<u64> {
        self.groups.promote_contained_in_group(
            ids,
            entered,
            |id| self.owner(id).ok(),
            |gid, leaves| group_fits(gid, leaves),
        )
    }
    fn enter_group_target(&self, ids: &[u64], entered: Option<u64>) -> Option<u64> {
        self.groups.enter_target(ids, entered)
    }
    fn group_op(&mut self, actor: &str, op: &GroupOp) -> R<Vec<u64>> {
        let (label, batch) = match op {
            GroupOp::Group(ids, entered) => ("Group items", self.group_items(ids, *entered)?),
            GroupOp::Ungroup(ids, entered) => ("Ungroup items", self.ungroup_items(ids, *entered)?),
            GroupOp::Add(ids, entered) => ("Add items to group", self.add_to_group(ids, *entered)?),
            GroupOp::AddMember { group_id, member_id } => {
                ("Add item to group", self.add_group_member(*group_id, *member_id)?)
            }
            GroupOp::Remove(ids, entered) => ("Remove items from group", self.remove_from_group(ids, *entered)?),
            GroupOp::DesignBlockCreate { name, lib_id, member_uuids } => {
                ("Group Items", self.design_block_create_group(name, lib_id, member_uuids)?)
            }
            GroupOp::DesignBlockLink { group_uuid, lib_id } => {
                ("Set Group Design Block Link", self.design_block_link_group(group_uuid, lib_id)?)
            }
            GroupOp::DesignBlockExtend { group_uuid, lib_id, extra_uuids } => {
                ("Update Design Block Group", self.design_block_extend_group(group_uuid, lib_id, extra_uuids)?)
            }
        };
        self.commit_batch(actor, label, batch)
    }
    fn selection_uuids(&self, ids: &[u64], entered: Option<u64>) -> R<Vec<String>> {
        Doc::selection_uuids(self, ids, entered)
    }
    fn inspect_group_properties(&self, ids: &[u64], entered: Option<u64>) -> R<GroupPropertiesInfo> {
        Doc::inspect_group_properties(self, ids, entered)
    }
    fn edit_group_properties(
        &mut self,
        actor: &str,
        target_uuid: &str,
        name: &str,
        locked: Option<bool>,
        lib_id: &str,
        keep_members: Option<&[String]>,
    ) -> R<Vec<u64>> {
        let batch = Doc::edit_group_properties(self, target_uuid, name, locked, lib_id, keep_members)?;
        self.commit_batch(actor, "Edit Group Properties", batch)
    }
    fn toggle_footprint_attr(
        &mut self,
        actor: &str,
        ids: &[u64],
        flag: FootprintAttr,
        active_variant: Option<&str>,
    ) -> R<bool> {
        Doc::toggle_footprint_attr(self, actor, ids, flag, active_variant)
    }
    fn cycle_body_style(&mut self, actor: &str, id: u64) -> R<Option<u32>> {
        Doc::cycle_body_style(self, actor, id)
    }
    fn clear_variant_symbol(
        &mut self,
        actor: &str,
        id: u64,
        sheet_path: Option<&str>,
        active_variant: &str,
    ) -> R<bool> {
        Doc::clear_variant_symbol(self, actor, id, sheet_path, active_variant)
    }
    fn remove_constraints(
        &mut self,
        actor: &str,
        ids: &[u64],
        entered_group: Option<u64>,
    ) -> R<usize> {
        Doc::remove_constraints(self, actor, ids, entered_group)
    }
    fn remove_constraint_uuids(&mut self, actor: &str, uuids: &[String]) -> R<usize> {
        Doc::remove_constraint_uuids(self, actor, uuids)
    }
    fn is_power_symbol(&mut self, id: u64) -> R<bool> {
        Doc::is_power_symbol(self, id)
    }
    fn toggle_symbol_attr(
        &mut self,
        actor: &str,
        ids: &[u64],
        attr: SymbolAttr,
        sheet_path: Option<&str>,
        active_variant: Option<&str>,
    ) -> R<bool> {
        Doc::toggle_symbol_attr(self, actor, ids, attr, sheet_path, active_variant)
    }
    fn justify_text(
        &mut self,
        actor: &str,
        ids: &[u64],
        horiz: HorizJustify,
    ) -> R<usize> {
        Doc::justify_text(self, actor, ids, horiz)
    }
    fn copy_pad_settings(&mut self, pad_id: u64) -> R<PadSettings> {
        Doc::copy_pad_settings(self, pad_id)
    }
    fn apply_pad_settings_to(&mut self, actor: &str, pad_ids: &[u64], src: &PadSettings) -> R<usize> {
        Doc::apply_pad_settings_to(self, actor, pad_ids, src)
    }
    fn push_pad_settings_from(&mut self, actor: &str, pad_id: u64, filter: PushPadFilter) -> R<usize> {
        Doc::push_pad_settings_from(self, actor, pad_id, filter)
    }
    fn inspect_swap_pad_nets(&mut self, pad_ids: &[u64]) -> R<Vec<String>> {
        Doc::inspect_swap_pad_nets(self, pad_ids)
    }
    fn swap_pad_nets(&mut self, actor: &str, pad_ids: &[u64], include_connected_pads: bool) -> R<usize> {
        Doc::swap_pad_nets(self, actor, pad_ids, include_connected_pads)
    }
    fn inspect_swap_gate_nets(&mut self, pad_ids: &[u64]) -> R<Vec<String>> {
        Doc::inspect_swap_gate_nets(self, pad_ids)
    }
    fn swap_gate_nets(&mut self, actor: &str, pad_ids: &[u64], include_connected_pads: bool) -> R<usize> {
        Doc::swap_gate_nets(self, actor, pad_ids, include_connected_pads)
    }
    fn commit_apply_design_block(
        &mut self,
        actor: &str,
        diff: &apply_design_block::ApplyBoardDiff,
    ) -> R<()> {
        if diff.put_sections.is_empty() && diff.delete_ids.is_empty() && diff.put_items.is_empty() {
            return Ok(());
        }
        let mut keys: Vec<(u64, u64)> =
            Vec::with_capacity(diff.put_sections.len() + diff.put_items.len());
        let mut put: Vec<crate::editors::sexpr::Sexpr> =
            Vec::with_capacity(diff.put_sections.len() + diff.put_items.len());
        for sec in &diff.put_sections {
            keys.push(sections::section_id(sec.key())?);
            put.push(sec.clone());
        }
        for (id, item) in &diff.put_items {
            keys.push(uuid_words(id).ok_or_else(|| format!("Invalid item UUID: {id}"))?);
            put.push(item.clone());
        }
        let gone: Vec<Raw> = diff
            .delete_ids
            .iter()
            .map(|id| {
                let (uuid_hi, uuid_lo) =
                    uuid_words(id).ok_or_else(|| format!("Invalid item UUID: {id}"))?;
                Ok(Raw {
                    uuid_hi,
                    uuid_lo,
                    ..Default::default()
                })
            })
            .collect::<R<_>>()?;
        let batch = Batch {
            put,
            gone,
            ..Default::default()
        };
        self.commit_keyed(
            actor,
            "Apply Design Block Layout",
            batch,
            keys,
            clipboard::append_board::filed,
        )
        .map(|_| ())
    }
    fn edit_table(&mut self, actor: &str, ids: &[u64], op: TableOp, cursor: Option<XY>) -> R<bool> {
        Doc::edit_table(self, actor, ids, op, cursor)
    }
    fn export_table_csv(&self, ids: &[u64], sheet_path: Option<&str>) -> R<String> {
        Doc::export_table_csv(self, ids, sheet_path)
    }
    fn chamfer_corner(&mut self, actor: &str, ids: &[u64], cursor: XY) -> R<()> {
        Doc::chamfer_corner(self, actor, ids, cursor)
    }
    fn board_sheet_paths(&mut self) -> R<Vec<(String, String)>> {
        let mut all_items = Vec::new();
        for (i, &t) in self.items.iter().enumerate() {
            if t.parent == KB_NONE {
                all_items.push((self.ids[i], self.expression(t)?));
            }
        }
        Ok(select_tools::board_sheet_paths(&all_items))
    }
    fn board_select(&mut self, op: &BoardSelectOp) -> R<Vec<u64>> {
        if let BoardSelectOp::Filter(selected, picks) = op {
            // A group of a sheet or a piece without text of its own is none of these.
            let keeps = |id: &u64| self.raw(*id).and_then(|t| self.expression(t)).is_ok_and(|n| picks.keep(&n));
            return Ok(selected.iter().copied().filter(keeps).collect());
        }
        let mut all_items = Vec::new();
        for (i, &t) in self.items.iter().enumerate() {
            if t.parent == KB_NONE {
                all_items.push((self.ids[i], self.expression(t)?));
            }
        }
        let parse_root = |doc: &mut Doc| -> R<sexpr::Sexpr> {
            let bytes = doc.written_out()?;
            let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
            sexpr::parse(&text).map_err(|e| e.to_string())
        };
        match op {
            BoardSelectOp::SameSheet(selected) => {
                let root = parse_root(self)?;
                let net_names = select_tools::parse_board_nets(&root);
                let norm: Vec<u64> = selected
                    .iter()
                    .map(|&id| if is_pad(id) { self.owner(id).unwrap_or(id) } else { id })
                    .collect();
                select_tools::select_same_sheet(&all_items, &norm, &net_names)
            }
            BoardSelectOp::OnSheet(sheet_path) => {
                let root = parse_root(self)?;
                let net_names = select_tools::parse_board_nets(&root);
                Ok(select_tools::select_on_sheet(&all_items, sheet_path, &net_names))
            }
            BoardSelectOp::NetChain(selected) => {
                let root = parse_root(self)?;
                let net_names = select_tools::parse_board_nets(&root);
                let chains = select_tools::parse_board_net_chains(&root, &net_names);
                let mut extra_nets = Vec::new();
                for &id in selected {
                    if is_pad(id)
                        && let Ok(props) = self.properties(id)
                        && let Some(net) = props.iter().find(|p| p.0 == "Net").map(|p| p.1.clone())
                        && !net.is_empty()
                    {
                        extra_nets.push(net);
                    }
                }
                select_tools::select_net_chain(&all_items, selected, &extra_nets, &net_names, &chains)
            }
            BoardSelectOp::Filter(..) => unreachable!(),
        }
    }
    fn connection(&mut self, ids: &[u64], reach: Option<Reach>) -> R<Vec<u64>> {
        Doc::connection(self, ids, reach)
    }
    fn copy_out(&mut self, ids: &[u64], from: XY) -> R<String> {
        Doc::copy_out(self, ids, from)
    }
    fn said(&mut self, ids: &[u64]) -> R<String> {
        Doc::said(self, ids)
    }
    fn render(&mut self) -> R<Vec<u8>> {
        self.written_out()
    }
    fn scene(&mut self) -> R<Scene> {
        self.scene
            .clone()
            .ok_or_else(|| "No Blood scene available".into())
    }
    fn hit(&mut self, at: XY, t: f64) -> R<Option<u64>> {
        self.hits(at, t)?
            .first()
            .map(|&i| {
                self.ids
                    .get(i as usize)
                    .copied()
                    .ok_or_else(|| "Invalid Blood hit".into())
            })
            .transpose()
    }
    fn hit_seen(&mut self, at: XY, t: f64, scene: &Scene) -> R<Option<u64>> {
        Doc::hit_seen(self, at, t, scene)
    }
    fn hits_seen(&mut self, at: XY, t: f64, scene: &Scene) -> R<Vec<u64>> {
        Doc::hits_seen(self, at, t, scene)
    }
    fn prefer_active_layer_hits(
        &mut self,
        filtered: &[u64],
        at: XY,
        t: f64,
        view_mm: Option<XY>,
        scene: &Scene,
    ) -> R<Vec<u64>> {
        Doc::prefer_active_layer_hits(self, filtered, at, t, view_mm, scene)
    }
    fn unrouted(&mut self) -> R<Vec<Unrouted>> {
        Doc::unrouted(self)
    }
    fn net_rows(&mut self, path: &Path) -> R<Vec<NetRow>> {
        Doc::net_rows(self, path)
    }
    fn loose(&mut self, ids: &[u64]) -> R<Vec<Loose>> {
        Doc::loose(self, ids)
    }
    fn targets(&mut self, net: &str, from: XY, layer: Option<&str>) -> R<Vec<RouteTarget>> {
        Doc::targets(self, net, from, layer)
    }
    fn connects(&mut self, at: XY) -> R<bool> {
        for i in self.hits(at, 0.01)? {
            let t = self.items.get(i as usize).ok_or("Invalid hit")?;
            if matches!(
                t.kind,
                KB_ITEM_PIN
                    | KB_ITEM_PAD
                    | KB_ITEM_TRACK
                    | KB_ITEM_VIA
                    | KB_ITEM_JUNCTION
                    | KB_ITEM_WIRE
                    | KB_ITEM_SHEET_PIN
            ) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn kind(&mut self, id: u64) -> R<(String, bool)> {
        if pieces::is_table_cell(id) {
            let owner = self.owner(id)?;
            return Ok(("table_cell".into(), self.kind(owner)?.1));
        }
        if pieces::is_piece(id) {
            // What holds its footprint holds it too.
            let (t, owner) = (self.raw(id)?, self.owner(id)?);
            return Ok((kind_name(t).into(), t.flags & KB_FLAG_LOCKED != 0 || self.kind(owner)?.1));
        }
        if let Some(locked) = self.groups.sch_locked(id) {
            return Ok(("group".into(), locked || self.inherited_lock(id).is_some()));
        }
        let t = self.get(id)?;
        let locked = t.flags & KB_FLAG_LOCKED != 0 || self.inherited_lock(id).is_some();
        Ok((kind_name(t).into(), locked))
    }
    fn nets(&mut self) -> R<Vec<(String, usize)>> {
        if self.kind == KB_DOC_SCHEMATIC {
            return self.sheet_net_list();
        }
        // By its place in the strings first: most of a board's copper is of few nets.
        let mut places: HashMap<(u32, u32), usize> = HashMap::new();
        for t in self.items.iter().filter(|t| t.net_len > 0) {
            *places.entry((t.net_off, t.net_len)).or_default() += usize::from(t.kind == KB_ITEM_PAD);
        }
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for ((at, len), pads) in places {
            let name = self.text_at(at, len)?;
            match counts.get_mut(name) {
                Some(count) => *count += pads,
                None => _ = counts.insert(name.to_owned(), pads),
            }
        }
        Ok(counts.into_iter().collect())
    }
    fn pads_of(&mut self, parts: &BTreeSet<String>) -> R<HashMap<(String, String), Vec<XY>>> {
        Doc::pads_of(self, parts)
    }
    fn net_items(&mut self, name: &str) -> R<Vec<u64>> {
        if self.kind == KB_DOC_SCHEMATIC {
            return self.sheet_net_items(name);
        }
        let mut out = Vec::new();
        for (i, t) in self.items.iter().enumerate() {
            if t.net_len > 0 && self.text_at(t.net_off, t.net_len)? == name {
                out.push(self.ids[i])
            }
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }
    fn apply(&mut self, actor: &str, edit: &Edit) -> R<Vec<u64>> {
        if let (Edit::Route { legs, vias, spans, width, via_size, via_drill, shove, keep_loops }, KB_DOC_BOARD) = (edit, self.kind) {
            let (net, path, nodes) = self.route(legs, vias, spans, *width, *via_size, *via_drill, !shove)?;
            let mut batch = if *shove {
                self.shove(&[(&net, &path)], *via_drill, &[], nodes)?
            } else {
                Batch { made: (0..nodes.len()).collect(), put: nodes, ..Batch::default() }
            };
            self.split_at_joints(&net, legs, vias, spans, &mut batch)?;
            if !*keep_loops {
                self.drop_loops(&net, &mut batch)?;
            }
            return self.commit_batch(actor, "Route", batch);
        }
        if let (Edit::DragTrack { ids, from, to, way, free, alone, trail }, KB_DOC_BOARD) = (edit, self.kind) {
            return self.drag_track(actor, ids, *from, *to, *way, *free, *alone, trail);
        }
        if let (Edit::SpreadTracks { ids, around, from, to, distance }, KB_DOC_BOARD) = (edit, self.kind) {
            return self.spread_tracks(actor, *around, ids, *from, *to, *distance);
        }
        if let (Edit::OptimizeTracks { ids, corners }, KB_DOC_BOARD) = (edit, self.kind) {
            let batch = self.optimize_tracks(ids, *corners)?;
            return if batch.put.is_empty() && batch.gone.is_empty() { Ok(vec![]) } else { self.commit_batch(actor, op_label(edit), batch) };
        }
        if let (Edit::RoutePair { halves, width, via_size, via_drill, shove, keep_loops }, KB_DOC_BOARD) = (edit, self.kind) {
            let batch = self.pair_batch(halves, routing::Sizes { width: *width, via: *via_size, drill: *via_drill }, *shove, *keep_loops)?;
            return self.commit_batch(actor, "Route pair", batch);
        }
        // Whole-table edits on selected table cells act on their parent table.
        // Delete keeps cell IDs so staged_pieces empties only the cells' text;
        // Duplicate keeps cell IDs so rewrite() trims or refuses generated tables;
        // SetProperty/SetProperties promotes only "Locked" to the parent table.
        let promoted_edit;
        let edit = if let Some(e) = self.promote_table_cells_in_edit(edit)? {
            promoted_edit = e;
            &promoted_edit
        } else {
            edit
        };
        self.takes_pieces(edit)?;
        if matches!(
            edit,
            Edit::Route { .. }
                | Edit::Wire { .. }
                | Edit::Junction { .. }
                | Edit::NoConnect { .. }
                | Edit::PlaceSymbol { .. }
                | Edit::PlaceUnit { .. }
                | Edit::PlaceFootprint { .. }
                | Edit::Label { .. }
                | Edit::BusEntry { .. }
        ) {
            return self.insert(actor, edit);
        }
        if let Edit::Delete { ids } = edit
            && self.kind == KB_DOC_BOARD
            && ids.iter().any(|id| self.get(*id).is_ok_and(|t| t.kind == KB_ITEM_ZONE && t.uuid_hi | t.uuid_lo == 0))
        {
            return self.delete_drops(actor, ids);
        }
        if let Edit::SwapLayers { to } = edit {
            return self.swap_layers(actor, to);
        }
        if let Edit::Pad { id, pad, to, push } = edit {
            return self.set_pad(actor, *id, *pad, to, *push);
        }
        if let Edit::Teardrops { sites, change } = edit {
            return self.set_teardrops(actor, sites, change);
        }
        if let Edit::Arrange { moves, copies, renumber } = edit {
            return self.arrange(actor, moves, copies, *renumber);
        }
        if let Edit::Paste { text, from, to, numbers } = edit {
            return self.paste(actor, text, [to[0] - from[0], to[1] - from[1]], numbers.as_ref());
        }
        if let Edit::RenewFootprints { ids, to, how } = edit {
            return self.renew_footprints(actor, ids, to.as_deref(), how);
        }
        if matches!(edit, Edit::FillZones) {
            let filled = self.start_fill()?.run()?;
            return self.install_fill(actor, &filled);
        }
        if let Edit::UpdateFromSchematic { path } = edit {
            // The person may be on a sheet inside; a board belongs to the whole schematic.
            let whole = self.folder.join(format!("{}.kicad_sch", self.project));
            let read = update_pcb::schematic(if whole.is_file() { &whole } else { path })?;
            let options = UpdateOptions { replace: true, ..Default::default() };
            let update = self.plan_board_update(&read.netlist, update_pcb::read_sheets(&read), options)?;
            if update.lines.is_empty() {
                return Err(update_pcb::MATCHES.into());
            }
            return self.commit_update(actor, update);
        }
        if let (Edit::SetProperty { id, key, value }, KB_DOC_SCHEMATIC) = (edit, self.kind)
            && let Some(moved) = self.put_at(*id, key, value)?
        {
            return self.apply(actor, &moved);
        }
        if let Edit::SwapPins { id, pins } = edit {
            let items = self.swap_two_pins(*id, pins)?;
            self.put_items(actor, "Swap pins", items, &[])?;
            return Ok(vec![*id]);
        }
        if let Some(mut batch) = self.rewrite(edit)? {
            let placed = |e: &Edit| matches!(e, Edit::SetProperties { changes } if self.kind == KB_DOC_SCHEMATIC && changes.iter().any(|c| matches!(&*c.1, "X" | "Y" | "Angle")));
            // A field is written with its symbol, but no pin goes anywhere.
            let ids = crate::editors::shared::touches(edit).0;
            let fields = !ids.is_empty() && ids.iter().all(|id| pieces::is_sheet_field(*id));
            batch.join = !fields && (placed(edit) || matches!(edit, Edit::Drag { .. } | Edit::DragFree { .. } | Edit::DragTurned { .. } | Edit::Duplicate { .. } | Edit::Flip { .. } | Edit::BreakWires { .. } | Edit::SwapPlaces { .. } | Edit::Unfold { .. } | Edit::PutOn { .. }));
            // The dots of a turned drag were set for where everything is once it is turned.
            let turning = std::mem::take(&mut self.turning).filter(|t| t.0 == self.rev);
            let left = match edit {
                Edit::DragTurned { over, turn, .. } => *over as u8 + (turn.abs() > 5e-7 && !(*over && turn.abs() == 180.)) as u8,
                Edit::Flip { .. } => turning.map_or(0, |t| {
                    batch.join = false;
                    t.1 - 1
                }),
                _ => 0,
            };
            let ids = self.commit_batch(actor, op_label(edit), batch)?;
            self.turning = (left > 0).then_some((self.rev, left));
            return Ok(ids);
        }
        let turning = std::mem::take(&mut self.turning).filter(|t| t.0 == self.rev && matches!(edit, Edit::Rotate { .. }));
        let deletion;
        let asked = crate::editors::shared::touches(edit).0;
        let (pieces, whole) = self.split_pieces(&asked)?;
        let (label, ids): (&str, &[u64]) = match edit {
            Edit::Move { .. } | Edit::MovePad { .. } => ("Move", &whole),
            Edit::Rotate { .. } => ("Rotate", &whole),
            Edit::Delete { .. } if self.kind == KB_DOC_BOARD => {
                let mut all = self.groups.deletion(&whole);
                all.extend(self.stacks_deleted(&whole)?);
                deletion = all;
                ("Delete", &deletion)
            }
            Edit::Delete { .. } => ("Delete", &whole),
            _ => {
                return Err(format!(
                    "Blood does not support {} yet",
                    format!("{edit:?}")
                        .split_whitespace()
                        .next()
                        .unwrap_or("edit")
                ));
            }
        };
        if ids.is_empty() && pieces.is_empty() {
            return Err("No items selected".into());
        }
        let parts = self.staged_pieces(&pieces, edit)?;
        let doing = match edit {
            _ if turning.is_some() => None,
            Edit::Move { delta, .. } => Some(Doing::Move(self.keys_of(ids)?, *delta)),
            Edit::Rotate { center, degrees, .. } => Some(Doing::Rotate(self.keys_of(ids)?, *center, *degrees)),
            Edit::Delete { .. } => Some(Doing::Write(&[], &[], self.keys_of(ids)?, None)),
            _ => None,
        };
        let (dots, spare) = doing.map(|d| self.joints(d)).transpose()?.unwrap_or_default();
        let mut symbols = None;
        let a = api();
        let mut tx = 0;
        status("begin", waited(|| unsafe {
            a.kb_tx_begin(
                self.h,
                actor.as_ptr(),
                actor.len(),
                label.as_ptr(),
                label.len(),
                &mut tx,
            )
        }))?;
        if let Err(e) = self.stage_joints(tx, &dots, &spare) {
            status("rollback", waited(|| unsafe { a.kb_tx_rollback(self.h, tx) }))?;
            return Err(e);
        }
        let prof_move = std::env::var_os("KB_PROFILE_GPU").is_some();
        let t_apply0 = std::time::Instant::now();
        // For bulk PCB moves (> 256 items), avoid the O(N^2) linear scan inside `kb_tx_move`'s
        // `staged()` lookup: stage complex items (footprints/zones/graphics) first while the tx
        // list is small, then shift tracks & vias in parallel and push them via O(1) `kb_tx_put`.
        let stage_res: R<()> = if let Edit::Move { delta, .. } = edit
            && self.kind == KB_DOC_BOARD
            && ids.len() > 256
        {
            let mut complex: Vec<Raw> = Vec::new();
            let mut simple: Vec<Raw> = Vec::new();
            let mut seen_keys: std::collections::HashSet<(u64, u64)> =
                std::collections::HashSet::with_capacity(ids.len());
            let mut ok = Ok(());
            for &id in ids {
                match self.get(id) {
                    Ok(item) => {
                        if !seen_keys.insert((item.uuid_hi, item.uuid_lo)) {
                            continue;
                        }
                        if matches!(item.kind, KB_ITEM_TRACK | KB_ITEM_VIA) {
                            simple.push(item);
                        } else {
                            complex.push(item);
                        }
                    }
                    Err(e) => {
                        ok = Err(e);
                        break;
                    }
                }
            }
            ok.and_then(|()| {
                for item in complex {
                    self.stage(tx, item, edit)?;
                }
                if !simple.is_empty() {
                    let mut sources: Vec<(u64, u64, String)> = Vec::with_capacity(simple.len());
                    for item in simple {
                        sources.push((item.uuid_hi, item.uuid_lo, self.source(item)?));
                    }
                    let delta = *delta;
                    let workers = std::thread::available_parallelism()
                        .map_or(1, usize::from)
                        .clamp(1, 8)
                        .min(sources.len().div_ceil(128).max(1));
                    let shifted: R<Vec<(u64, u64, String)>> = if workers <= 1 {
                        sources
                            .into_iter()
                            .map(|(hi, lo, src)| {
                                let mut n = sexpr::parse(&src).map_err(|e| format!("Item parse: {e:?}"))?;
                                board_edits::shift(&mut n, delta);
                                Ok((hi, lo, n.compact()))
                            })
                            .collect()
                    } else {
                        let chunk_len = sources.len().div_ceil(workers);
                        let chunks: Vec<&[(u64, u64, String)]> = sources.chunks(chunk_len).collect();
                        let results: Vec<std::sync::Mutex<Option<R<Vec<(u64, u64, String)>>>>> =
                            (0..chunks.len()).map(|_| std::sync::Mutex::new(None)).collect();
                        std::thread::scope(|scope| {
                            for (chunk, slot) in chunks.iter().zip(&results) {
                                scope.spawn(move || {
                                    let res: R<Vec<(u64, u64, String)>> = chunk
                                        .iter()
                                        .map(|(hi, lo, src)| {
                                            let mut n = sexpr::parse(src)
                                                .map_err(|e| format!("Item parse: {e:?}"))?;
                                            board_edits::shift(&mut n, delta);
                                            Ok((*hi, *lo, n.compact()))
                                        })
                                        .collect();
                                    *slot.lock().unwrap() = Some(res);
                                });
                            }
                        });
                        let mut out = Vec::with_capacity(sources.len());
                        for slot in results {
                            out.extend(slot.into_inner().unwrap().unwrap()?);
                        }
                        Ok(out)
                    };
                    for (hi, lo, text) in shifted? {
                        status("move", waited(|| unsafe { a.kb_tx_put(self.h, tx, hi, lo, text.as_ptr(), text.len()) }))?;
                    }
                }
                Ok(())
            })
        } else {
            let mut ok = Ok(());
            for &id in ids {
                if let Err(e) = self.get(id).and_then(|item| {
                    self.stage(tx, item, edit)?;
                    if matches!(edit, Edit::Rotate { .. }) { self.settle(tx, item, &mut symbols) } else { Ok(()) }
                }) {
                    ok = Err(e);
                    break;
                }
            }
            ok
        };
        if let Err(e) = stage_res {
            status("rollback", waited(|| unsafe { a.kb_tx_rollback(self.h, tx) }))?;
            return Err(e);
        }
        let t_staged = t_apply0.elapsed();
        // What holds a microvia stack together says where its vias are.
        let held = match edit {
            Edit::Move { delta, .. } => self.stacks_moved(ids, &|p| [p[0] + delta[0], p[1] + delta[1]]),
            Edit::Rotate { center, degrees, .. } => self.stacks_moved(ids, &board_edits::rotate_ccw(*center, *degrees)),
            _ => Ok(vec![]),
        };
        let t_stacks = t_apply0.elapsed();
        let held = held.and_then(|mut all| {
            let mut extra_gone = Vec::new();
            if matches!(self.kind, KB_DOC_BOARD | KB_DOC_SCHEMATIC)
                && (matches!(edit, Edit::Delete { .. })
                    || (self.kind == KB_DOC_SCHEMATIC && !spare.is_empty()))
            {
                let mut gone_init = if matches!(edit, Edit::Delete { .. }) {
                    ids.iter().map(|id| self.get(*id)).collect::<R<Vec<_>>>()?
                } else {
                    Vec::new()
                };
                if self.kind == KB_DOC_SCHEMATIC {
                    for &(hi, lo) in &spare {
                        if !gone_init.iter().any(|g| (g.uuid_hi, g.uuid_lo) == (hi, lo)) {
                            let mut raw: Raw = unsafe { std::mem::zeroed() };
                            raw.uuid_hi = hi;
                            raw.uuid_lo = lo;
                            gone_init.push(raw);
                        }
                    }
                }
                let init_len = gone_init.len();
                let mut batch = board_edits::Batch { gone: gone_init, ..Default::default() };
                if self.kind == KB_DOC_BOARD {
                    self.settle_groups(&mut batch)?;
                } else {
                    self.settle_schematic_groups(&mut batch)?;
                }
                all.extend(batch.put);
                extra_gone.extend(batch.gone.into_iter().skip(init_len));
            }
            for n in all.iter().chain(&parts) {
                if self.kind == KB_DOC_SCHEMATIC {
                    let (hi, lo) = uuid_words(
                        &board_edits::identity(n).ok_or("The item has no UUID")?.arg(0),
                    )
                    .ok_or("Invalid item UUID")?;
                    let text = sections::as_filed(n);
                    status("write", waited(|| unsafe { a.kb_tx_put(self.h, tx, hi, lo, text.as_ptr(), text.len()) }))?;
                } else {
                    self.stage_node(tx, n)?;
                }
            }
            for g in &extra_gone {
                status("delete", waited(|| unsafe { a.kb_tx_delete(self.h, tx, g.uuid_hi, g.uuid_lo) }))?;
            }
            Ok(())
        });
        if let Err(e) = held.and_then(|()| self.stage_drops(tx)) {
            status("rollback", waited(|| unsafe { a.kb_tx_rollback(self.h, tx) }))?;
            return Err(e);
        }
        let t_drops = t_apply0.elapsed();
        status("commit", waited(|| unsafe { a.kb_tx_commit(self.h, tx, &mut self.rev) }))?;
        let t_commit = t_apply0.elapsed();
        self.refresh()?;
        let t_ref = t_apply0.elapsed();
        if prof_move {
            eprintln!(
                "  APPLY BREAKDOWN ({} ids): stage={:.1}ms stacks={:.1}ms drops={:.1}ms commit={:.1}ms doc.refresh={:.1}ms",
                ids.len(),
                t_staged.as_secs_f64() * 1000.0,
                (t_stacks - t_staged).as_secs_f64() * 1000.0,
                (t_drops - t_stacks).as_secs_f64() * 1000.0,
                (t_commit - t_drops).as_secs_f64() * 1000.0,
                (t_ref - t_commit).as_secs_f64() * 1000.0,
            );
        }
        Ok(ids.iter().copied().chain(asked.into_iter().filter(|id| pieces::is_piece(*id))).collect())
    }
    fn undo(&mut self, actor: &str) -> R<()> {
        let code = waited(|| unsafe { api().kb_undo(self.h, actor.as_ptr(), actor.len()) });
        self.history_result("undo", actor, code)
    }
    fn redo(&mut self, actor: &str) -> R<()> {
        let code = waited(|| unsafe { api().kb_redo(self.h, actor.as_ptr(), actor.len()) });
        self.history_result("redo", actor, code)
    }
    fn layers(&mut self) -> R<Vec<LayerInfo>> {
        Ok(self.layers.clone())
    }
    fn tried(&mut self, id: u64, changes: &[(String, String)]) -> R<Properties> {
        self.try_properties(id, changes)
    }
    fn properties_with(&mut self, id: u64, known: Option<bool>) -> R<Properties> {
        if pieces::is_table_cell(id) {
            return self.table_cell_properties(id);
        }
        if pieces::is_pad(id) {
            return self.pad_properties(id);
        }
        let t = self.raw(id)?;
        if pieces::is_sheet_field(id) {
            return self.field_properties(id);
        }
        if pieces::is_piece(id) && self.kind == KB_DOC_SCHEMATIC {
            let say = |k: &str, v: &str| (k.to_owned(), v.to_owned(), false);
            let place = [say("X", &mm(t.at_x).to_string()), say("Y", &mm(t.at_y).to_string())];
            let kind = say("Kind", kind_name(t));
            let own = if t.kind == KB_ITEM_PIN {
                let pins = Session::swappable(self)?;
                let p = pins.iter().find(|p| p.id == Some(id)).ok_or("The pin is not on the sheet")?;
                vec![kind, say("Symbol", &p.reference), say("Number", &p.number), say("Name", &text_vars::plain(&p.name)), say("Type", &p.kind.replace('_', " "))]
            } else {
                let name = text_vars::plain(self.text_at(t.name_off, t.name_len)?);
                vec![kind, say("Name", &name)]
            };
            return Ok(own.into_iter().chain(place).collect());
        }
        let mut fields: Properties = vec![
            ("Kind".into(), kind_name(t).into(), false),
            (
                "Name".into(),
                self.text_at(t.name_off, t.name_len)?.into(),
                false,
            ),
            ("X".into(), mm(t.at_x).to_string(), false),
            ("Y".into(), mm(t.at_y).to_string(), false),
            ("Angle".into(), mm(t.angle.into()).to_string(), false),
            (
                "Net".into(),
                self.text_at(t.net_off, t.net_len)?.into(),
                false,
            ),
        ];
        let power = t.kind == KB_ITEM_SYMBOL && self.text_at(t.name_off, t.name_len)?.starts_with("power:");
        if self.kind == KB_DOC_SCHEMATIC && (power || matches!(t.kind, KB_ITEM_WIRE | KB_ITEM_JUNCTION | KB_ITEM_LABEL)) {
            // Without the project's other sheets there may be no name. The rest is still worth showing.
            let net = match known {
                None => self.sheet_net(id).unwrap_or_default(),
                Some(true) => self.known_net(id),
                Some(false) => Some(NET_LATER.into()),
            };
            if let Some((field, net)) = fields.iter_mut().find(|f| f.0 == "Net").zip(net) {
                field.1 = net;
            }
        }
        if t.uuid_hi != 0 || t.uuid_lo != 0 {
            let node = self.node_of(id)?;
            let mut last = vec![];
            if self.kind == KB_DOC_SCHEMATIC {
                if matches!(node.key(), "table" | "text_box") {
                    let table = node.key() == "table";
                    let first = if table { node.at(&["cells", "table_cell"]) } else { Some(&node) };
                    fields.clear();
                    fields.push(("Kind".into(), if table { "table" } else { "text box" }.into(), false));
                    if let Some(at) = first.and_then(|n| n.get("at")) {
                        fields.push(("X".into(), at.arg(0), false));
                        fields.push(("Y".into(), at.arg(1), false));
                        fields.push(("Angle".into(), at.num(2).unwrap_or(0.).to_string(), false));
                    }
                }
                let (moves, turns) = sheet_settings::free(&node);
                for f in &mut fields {
                    f.2 = moves && matches!(f.0.as_str(), "X" | "Y") || turns && f.0 == "Angle";
                }
                if matches!(node.key(), "label" | "global_label" | "hierarchical_label" | "pin")
                    && let Some(name) = fields.iter_mut().find(|f| f.0 == "Name")
                {
                    name.1 = text_vars::plain(&name.1);
                }
                if node.key() == "rule_area" && let Some(f) = fields.iter_mut().find(|f| f.0 == "Kind") {
                    f.1 = "rule area".into();
                }
                let own = self.sheet_settings(&node);
                if pictures::is(&node) {
                    fields.retain(|f| f.0 != "Angle");
                }
                // A part's fields are what people come for.
                if matches!(node.key(), "symbol" | "sheet") { last = own } else { fields.extend(own) }
            } else {
                let mut own = self.board_properties(&node);
                // Boards from before KiCad 10 have a number there. The name is what people and the net's other items know.
                if let Some(net) = own.iter_mut().find(|f| f.0 == "Net") {
                    net.1 = self.text_at(t.net_off, t.net_len)?.into();
                }
                if t.kind == KB_ITEM_STITCHING {
                    // Its place is that of its outline, and no more its own than its name.
                    fields.clear();
                }
                fields.retain(|f| !own.iter().any(|o| o.0 == f.0));
                if let (Some(name), Some(kind)) = (plates::name(&node), fields.iter_mut().find(|f| f.0 == "Kind")) {
                    kind.1 = name.into();
                }
                fields.extend(own);
                self.group_fields(id, &mut fields)?;
            }
            for f in node.all("property") {
                if f.items().len() > 2 && f.items()[1].items().is_empty() {
                    let own = if f.arg(0) == "Reference" { self.reference(&node) } else { None };
                    fields.push((f.arg(0), own.unwrap_or_else(|| f.arg(1)), true))
                }
            }
            last.retain(|l| !fields.iter().any(|f| f.0 == l.0));
            fields.extend(last);
        }
        Ok(fields)
    }

    fn custom_property_names(&mut self, id: u64) -> Vec<String> {
        if pieces::is_pad(id) || pieces::is_sheet_field(id) || pieces::is_piece(id) {
            return vec![];
        }
        let Ok(t) = self.raw(id) else { return vec![] };
        if t.uuid_hi == 0 && t.uuid_lo == 0 {
            return vec![];
        }
        let Ok(node) = self.node_of(id) else { return vec![] };
        node.all("property")
            .filter(|f| f.items().len() > 2 && f.items()[1].items().is_empty())
            .map(|f| f.arg(0))
            .collect()
    }
}

/// A net's name is shown also where the file has its number, and a name that looks like a number stays one.
#[test]
#[ignore = "requires the real Blood shared library"]
fn nets_go_by_name_in_older_boards() {
    let folder = tempfile::tempdir().unwrap();
    let mut open = |name: &str, version: u32, nets: [&str; 4]| {
        let item = |i: usize, net: &str| {
            let y = 10 + 10 * i;
            format!(r#"(segment (start 10 {y}) (end 30 {y}) (width 0.2) (layer "F.Cu") (net {net}) (uuid "11111111-0000-4000-8000-00000000000{i}"))"#)
        };
        let zone = format!(r#"(zone (net {}) {} (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000009") (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.25) (fill (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts (xy 50 10) (xy 60 10) (xy 60 20) (xy 50 20))))"#,
            nets[3], if version < 20251028 { r#"(net_name "GND")"# } else { "" });
        let items: String = (0..3).map(|i| item(i, nets[i])).collect();
        let file = folder.path().join(name);
        fs::write(&file, format!(r#"(kicad_pcb (version {version}) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (net 0 "") (net 1 "GND") (net 2 "1") {items} {zone})"#)).unwrap();
        Document::open(&file).unwrap()
    };
    let net = |doc: &mut Document, last: u32| {
        let id = doc.find(&format!("11111111-0000-4000-8000-00000000000{last}")).unwrap();
        let all: Vec<_> = doc.properties(id).unwrap().into_iter().filter(|p| p.0 == "Net").map(|p| p.1).collect();
        assert_eq!(all.len(), 1);
        (id, all[0].clone())
    };
    let mut old = open("old.kicad_pcb", 20241229, ["1", "2", "0", "1"]);
    assert_eq!([0, 1, 2, 9].map(|i| net(&mut old, i).1), ["GND", "1", "", "GND"]);
    let zone = net(&mut old, 9).0;
    let mut tried = |key: &str, value: &str| old.tried(zone, &[(key.into(), value.into())]).unwrap().into_iter().find(|p| p.0 == "Net").unwrap().1;
    assert_eq!((tried("Priority", "3"), tried("Net", "1")), ("GND".into(), "1".into()));
    old.apply(&Edit::SetProperty { id: zone, key: "Net".into(), value: "1".into() }).unwrap();
    assert_eq!(net(&mut old, 9).1, "1");
    let node = crate::editors::sexpr::parse(&old.text().unwrap()).unwrap();
    let zone = node.get("zone").unwrap();
    assert_eq!((zone.get("net").unwrap().compact(), zone.get("net_name").unwrap().compact()), ("(net 2)".into(), "(net_name \"1\")".into()));
    let mut new = open("new.kicad_pcb", 20260206, [r#""GND""#, r#""1""#, r#""""#, r#""GND""#]);
    assert_eq!([0, 1, 2, 9].map(|i| net(&mut new, i).1), ["GND", "1", "", "GND"]);
}

#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood shared library"]
fn real_board() {
    let path = PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap());
    let initial = fs::read(&path).unwrap();
    let now = std::time::Instant::now();
    let mut doc = std::thread::spawn(move || Document::open(&path).unwrap())
        .join()
        .unwrap();
    let scene = doc.scene().unwrap();
    eprintln!(
        "{} items in {:?}, {} layers",
        scene.items().len(),
        now.elapsed(),
        doc.layers().unwrap().len()
    );
    assert!(doc.text().unwrap().as_bytes() == initial);
    let part = scene
        .items()
        .iter()
        .find(|item| doc.kind(item.id).is_ok_and(|(kind, _)| kind == "footprint"))
        .unwrap()
        .id;
    let reference = doc
        .properties(part)
        .unwrap()
        .into_iter()
        .find(|p| p.0 == "Reference")
        .unwrap()
        .1;
    assert_eq!(doc.find(&reference).unwrap(), part);
    let uid = doc.uuid(part).unwrap();
    assert_eq!(doc.find(&uid.to_uppercase()).unwrap(), part);
    assert!(doc.find("NOT_A_PART").is_err());
    let mut ids = Vec::new();
    for item in scene.items() {
        let Shape::Line(a, b, _) = item.shape else {
            continue;
        };
        let at = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
        if let Some(id) = doc.hit(at, 0.001).unwrap() {
            if !ids.contains(&id) && doc.kind(id).unwrap() == ("track".into(), false) {
                ids.push(id)
            }
        }
        if ids.len() == 2 {
            break;
        }
    }
    assert_eq!(ids.len(), 2);
    let movement = |id| Edit::Move {
        ids: vec![id],
        delta: [0.25, 0.0],
    };
    let rf = Some("agent-rf");
    let claim = doc.claim(rf, &ids[..1], &[], 30000).unwrap();
    doc.heartbeat(rf, claim, 30000).unwrap();
    assert!(doc.apply_actor("agent-power", &movement(ids[0])).is_err());
    assert_eq!(
        doc.conflict(Some("agent-power")).unwrap()["actor"],
        "agent-rf"
    );
    let human = doc.claim(None, &ids[..1], &[], 30000).unwrap();
    assert!(doc.heartbeat(rf, claim, 30000).is_err());
    doc.release(None, human).unwrap();
    let area = [[1., 1., 2., 2.]];
    let token = doc.claim(rf, &[], &area, 30000).unwrap();
    assert!(doc.claim(Some("agent-power"), &[], &area, 30000).is_err());
    doc.release(rf, token).unwrap();
    doc.hold(ids[0], true).unwrap();
    assert!(doc.apply_actor("agent-power", &movement(ids[0])).is_err());
    doc.hold(ids[0], false).unwrap();
    assert!(doc.notices(rf, true).unwrap().is_array());
    let failed = Edit::Move {
        ids: vec![ids[0], u64::MAX],
        delta: [1., 0.],
    };
    assert!(doc.apply(&failed).is_err());
    assert!(!doc.dirty());
    assert!(doc.text().unwrap().as_bytes() == initial);
    doc.apply(&movement(ids[0])).unwrap();
    let moved = doc.text().unwrap();
    assert!(moved.as_bytes() != initial);
    doc.apply_actor("agent-rf", &movement(ids[1])).unwrap();
    let events = doc.changes(0, 256).unwrap();
    assert_eq!(events["lost"], false);
    assert_eq!(events["changes"][0]["actor"], "");
    assert_eq!(events["changes"][1]["actor"], "agent-rf");
    assert!(events["changes"][1]["bounds"].is_array());
    assert!(events["changes"][1]["nets"].is_array());
    let both = doc.text().unwrap();
    assert!(both != moved);
    doc.undo().unwrap();
    assert!(doc.dirty());
    assert!(doc.text().unwrap().as_bytes() != initial);
    doc.redo().unwrap();
    assert!(doc.text().unwrap() == both);
    doc.undo_actor("agent-rf").unwrap();
    assert!(doc.text().unwrap() == moved);
    doc.undo().unwrap();
    assert!(doc.text().unwrap().as_bytes() == initial);
    assert!(!doc.dirty());
    doc.redo_actor("agent-rf").unwrap();
    assert!(doc.dirty());
    doc.undo_actor("agent-rf").unwrap();
    assert!(!doc.dirty());
}

#[test]
#[ignore = "requires real Blood library"]
fn routing_preview() {
    let request = serde_json::json!({"world":[],"connections":[{"start":{"x":0,"y":0},"finish":{"x":2000000,"y":500000},"trace":{"net":1,"width":150000,"layers":1,"clearance":150000},"offset":{"x":0,"y":0}}]});
    let route = preview("RunSketchRoute", &request).unwrap();
    assert!(!route.as_array().unwrap().is_empty());
    assert!(preview("zone.commit", &request).is_err());
    let mut guarded = request.clone();
    guarded["actor_id"] = serde_json::json!("agent-rf");
    guarded["guards"] = serde_json::json!([{"actor_id":"agent-power","area":{
        "min_x":-100000,"min_y":-100000,"max_x":100000,"max_y":100000},"layers":1}]);
    assert!(preview("RunSketchRoute", &guarded).unwrap().is_null());
    guarded["actor_id"] = serde_json::json!("agent-power");
    assert_eq!(preview("RunSketchRoute", &guarded).unwrap(), route);
}

#[test]
#[ignore = "requires KICAD_TEST_BOARD with a front copper zone and real Blood library"]
fn zone_transaction() {
    let mut doc =
        Document::open(Path::new(&std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let before = doc.text().unwrap();
    let seq = doc.revision();
    let records = doc
        .zone_query(&serde_json::json!({"layer":"F.Cu"}))
        .unwrap();
    let record = records
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["keepout"] == false && r["pours"].as_array().is_some_and(|p| !p.is_empty()))
        .unwrap();
    let replacement =
        serde_json::json!({"uuid":record["uuid"],"layer":record["layer"],"pours":record["pours"]});
    assert!(doc.zone_patch(&replacement).unwrap().starts_with("(zone"));
    assert_eq!(seq, doc.revision());
    assert!(
        doc.commit_zones(
            Some("agent-power"),
            seq + 1,
            std::slice::from_ref(&replacement)
        )
        .is_err()
    );
    assert!(
        doc.commit_zones(Some("agent-power"), seq, &[Value::Null])
            .is_err()
    );
    assert!(doc.text().unwrap() == before);
    doc.commit_zones(Some("agent-power"), seq, &[replacement])
        .unwrap();
    if doc.revision() != seq {
        doc.undo_actor("agent-power").unwrap();
    }
    assert!(doc.text().unwrap() == before);
}

#[test]
#[ignore = "requires KB_PROFILE_ENGINE=1, KICAD_TEST_BOARD and real Blood library"]
fn profile_open() {
    let path = PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap());
    for _ in 0..5 {
        let mut elapsed = Profile::start();
        let mut doc = Document::open(&path).unwrap();
        assert!(!doc.scene().unwrap().items().is_empty());
        elapsed.mark("open_total");
    }
}

#[test]
#[ignore = "requires KICAD_TEST_SHEETS directory and real Blood library"]
fn real_sheets() {
    let mut count = 0;
    for entry in fs::read_dir(std::env::var_os("KICAD_TEST_SHEETS").unwrap()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) != Some("kicad_sch") {
            continue;
        }
        let before = fs::read(&path).unwrap();
        let mut doc = Document::open(&path).unwrap();
        let scene = doc.scene().unwrap();
        assert!(!scene.items().is_empty());
        assert!(doc.text().unwrap().as_bytes() == before);
        let item = scene
            .items()
            .iter()
            .find(|i| {
                matches!(
                    i.layer as u32,
                    KB_LAYER_WIRE | KB_LAYER_SYMBOL | KB_LAYER_SHEET
                )
            })
            .unwrap();
        let id = item.id;
        eprintln!(
            "{}: {} primitives, moving {}",
            path.display(),
            scene.items().len(),
            doc.kind(id).unwrap().0
        );
        doc.apply(&Edit::Move {
            ids: vec![id],
            delta: [1.27, 0.],
        })
        .unwrap();
        assert!(doc.text().unwrap().as_bytes() != before);
        doc.undo().unwrap();
        assert!(doc.text().unwrap().as_bytes() == before);
        count += 1;
    }
    assert!(count > 0);
}

impl Document {
    /// Use the unformatted project references and include unsaved sibling sheets.
    pub(crate) fn chain_netlist(&mut self) -> R<crate::editors::sexpr::Sexpr> {
        let _turn = self.turn()?;
        let (file, _, root) = review::sheet_now(self.engine.as_mut(), self.path.clone())?;
        review::project_netlist(self.engine.as_mut(), &file, &root, &sheets_beside(&file))
            .ok_or_else(|| "Could not read the schematic netlist".into())
    }

    /// Render a transient sheet without registering a second live editor or
    /// changing the selection, revision or history of the editable document.
    pub(crate) fn preview_sheet(text: &str, sheet: &Path, root: &Path, project: &str, path: &str, variant: &str, place: text_vars::Place) -> R<Scene> {
        let a = library()?;
        let mut h = 0;
        status("preview sheet", unsafe { a.kb_doc_open_bytes(text.as_ptr(), text.len(), &mut h) })?;
        let mut doc = Doc::default();
        doc.h = h;
        doc.folder = sheet.parent().unwrap_or(root).into();
        doc.project = sheet.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        doc.place = place;
        doc.assembly = Some((variant.into(), root.join(format!("{project}.kicad_pro"))));
        doc.here = Some((project.into(), path.into()));
        doc.refresh()?;
        doc.scene()
    }
}

#[cfg(test)]
mod project_gen_tests {
    use super::*;

    #[test]
    fn reread_project_invalidates_classes_and_rejects_stale_reader() {
        let mut doc = Doc::default();
        doc.kind = KB_DOC_SCHEMATIC;
        doc.looks.read = Some((doc.rev, doc.here.clone()));

        // Capture a completed Reader before a project-only write (no sheet revision change).
        let stale_reader = doc.reader();
        doc.invalidate_project_looks();
        assert_eq!(doc.looks.read, None);
        assert!(doc.install(stale_reader).is_none());
        assert_eq!(doc.looks.read, None);

        // A Reader created after the project refresh installs cleanly.
        let fresh_reader = doc.reader();
        assert!(doc.install(fresh_reader).is_some());
    }
}

#[cfg(test)]
mod read_tests {
    use super::*;

    /// An engine whose list is longer at each of the first `grows` calls.
    fn growing(grows: u64) -> R<Vec<u8>> {
        let mut calls = 0;
        read(0, |out: *mut u8, len, n| {
            calls += 1;
            let has = 3 + calls.min(grows);
            // SAFETY: `read` gives a place for the count and room for `len`.
            unsafe {
                *n = has;
                if (len as u64) < has {
                    return KB_E_SMALL;
                }
                for i in 0..has as usize {
                    out.add(i).write(7);
                }
            }
            KB_OK as i32
        })
    }

    #[test]
    fn a_list_that_grows_between_calls_is_read() {
        assert_eq!(growing(1).unwrap(), [7; 4]);
        assert_eq!(growing(5).unwrap(), [7; 8]);
        assert!(growing(1000).is_err());
    }

    #[test]
    fn too_small_without_a_larger_count_is_an_error() {
        let mut calls = 0;
        assert!(read(4, |_: *mut u8, _, _| { calls += 1; KB_E_SMALL }).is_err());
        assert_eq!(calls, 1);
    }
}

#[cfg(test)]
mod known_dirty_tests {
    use super::KnownDirty;

    #[test]
    fn it_is_asked_again_after_an_edit_a_save_and_what_an_agent_did() {
        let known = KnownDirty::default();
        // What the engine would say, and how often it was asked.
        let asked = std::cell::Cell::new(0);
        let ask = |rev: u64, disk: Option<u64>, says: (u64, bool)| {
            let was = asked.get();
            let got = known.or_ask(rev, disk, || {
                asked.set(asked.get() + 1);
                Ok(says)
            });
            (got.unwrap(), asked.get() > was)
        };
        // As read with the scene.
        known.keep(5, Some(5), false);
        assert_eq!(ask(5, Some(5), (5, true)), (false, false));
        // An edit, and the same again for each move of the mouse.
        assert_eq!(ask(6, Some(5), (6, true)), (true, true));
        assert_eq!(ask(6, Some(5), (6, false)), (true, false));
        // Saved here or by an agent: the revision stays, the one on disk does not.
        assert_eq!(ask(6, Some(6), (6, false)), (false, true));
        assert_eq!(ask(6, Some(6), (6, true)), (false, false));
        // Undone after that, which is a revision of its own.
        assert_eq!(ask(7, Some(6), (7, true)), (true, true));
        // A file that is saved from an older revision.
        assert_eq!(ask(7, Some(4), (7, true)), (true, true));
        // An agent was faster than this view: the answer is not about what is shown here.
        assert_eq!(ask(8, Some(4), (9, true)), (true, true));
        assert_eq!(ask(8, Some(4), (8, false)), (false, true));
        // An engine that cannot tell what is on disk is asked each time.
        for _ in 0..2 {
            assert_eq!(ask(8, None, (8, true)), (true, true));
        }
        // Nothing is kept of an answer that did not come.
        assert!(known.or_ask(10, Some(4), || Err("busy".into())).is_err());
        assert_eq!(ask(10, Some(4), (10, false)), (false, true));
    }
}
