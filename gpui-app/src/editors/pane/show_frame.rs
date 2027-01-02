//! `ShowFrame` brings an editor to the front, at a sheet, a part or a library part, and `SelectItems`
//! selects what a host names. The bytes of both are in `nng::show`.
use super::*;
use crate::editors::{gerbview::{GerbView, GerbViewEvent}, library::Unit, schematic_hierarchy::SheetNode, sexpr::Sexpr, split::Leaf};
use crate::nng::events::Frame;

const LOST: &str = "KiCad did not open the frame (see its log)";
const DIALOG: &str = "KiCad is showing a dialog; a new frame cannot be opened until it is closed";
/// How long an editor that was not open yet may take to read its file.
const PATIENCE: Duration = Duration::from_secs(60);

type Refused = (u8, String);
const SUPERSEDED: &str = "Something else was selected meanwhile";

fn refuse(request: IpcEnvelope, (status, why): Refused) {
    request.reply_ok(json!({"status": status, "error": why}));
}

/// The page that an editor of KiCad's `FrameKind` is on here.
fn page(kind: u64) -> Option<EditorMode> {
    Some(match kind {
        1 => EditorMode::Pcb,
        2 | 8 => EditorMode::Schematic,
        3 => EditorMode::Symbol,
        4 => EditorMode::Footprint,
        5 => EditorMode::Viewer3D,
        _ => return None,
    })
}

#[derive(Clone)]
struct Asked {
    kind: u64,
    mode: EditorMode,
    document: String,
    item: String,
    focus: bool,
}

// What is named, and where it is

/// The unit of a placed symbol has a pin of that number, as KiCad's `GetPin`.
fn has_pin(sheet: &Sexpr, symbol: &Sexpr, unit: &str, number: &str) -> bool {
    pins_of(sheet, symbol, unit).iter().any(|n| n == number)
}

/// The numbers of the pins that the unit of a placed symbol has.
fn pins_of(sheet: &Sexpr, symbol: &Sexpr, unit: &str) -> Vec<String> {
    let name = symbol.get("lib_name").or(symbol.get("lib_id")).map(|n| n.arg(0)).unwrap_or_default();
    let drawn = sheet.get("lib_symbols").and_then(|l| l.all("symbol").find(|s| s.arg(0) == name));
    let Some(drawn) = drawn else {
        return symbol.all("pin").map(|p| p.arg(0)).collect();
    };
    let of_unit = drawn.all("symbol").filter(|part| {
        let name = part.arg(0);
        let of = name.rsplitn(3, '_').nth(1).unwrap_or_default();
        of == "0" || of == unit
    });
    let mut out: Vec<String> = of_unit.flat_map(|part| part.all("pin")).filter_map(|p| Some(p.get("number")?.arg(0))).collect();
    let mut seen = HashSet::new();
    out.retain(|n| seen.insert(n.clone()));
    out
}

/// A net as people write it: "GND" is also the local "/GND", and the other way round.
fn alike(net: &str, name: &str) -> bool {
    net == name || net.strip_prefix('/') == Some(name) || name.strip_prefix('/') == Some(net)
}

/// The pins on this copy of a sheet that are on a net, as `on_net` says by symbol, reference and number:
/// `<the symbol's UUID>.<number>`.
/// Those of the power symbols among `on`, which have no reference of their own, are with them.
fn pins_named(sheet: &Sexpr, project: &str, copy: &str, on_net: &dyn Fn(&str, &str, &str) -> bool, on: &[String]) -> Vec<String> {
    let mut out = vec![];
    for symbol in sheet.all("symbol") {
        let (reference, unit) = placed(symbol, project, copy);
        let Some(uuid) = symbol.get("uuid") else { continue };
        let uuid = uuid.arg(0);
        let power = reference.starts_with('#') && on.contains(&uuid);
        let own = pins_of(sheet, symbol, &unit).into_iter().filter(|n| power || on_net(&uuid, &reference, n));
        out.extend(own.map(|n| format!("{uuid}.{n}")));
    }
    out
}

/// The reference and the unit of a symbol on one copy of its sheet, as the editor shows them: where the symbol has no
/// entry for that copy, those of the nearest one.
fn placed(symbol: &Sexpr, project: &str, copy: &str) -> (String, String) {
    let entry = crate::engine::reference_unit(symbol, project, Some(copy));
    let (reference, unit) = entry.map_or((None, None), |(reference, unit)| (Some(reference), unit));
    let reference = reference.or_else(|| symbol.all("property").find(|p| p.arg(0) == "Reference").map(|p| p.arg(1)));
    let unit = unit.map(|u| u.to_string()).or_else(|| symbol.get("unit").map(|u| u.arg(0)));
    (reference.unwrap_or_default(), unit.unwrap_or_else(|| "1".into()))
}

/// What a host names in `SelectItems`.
#[derive(Default)]
struct Named {
    references: Vec<String>,
    nets: Vec<String>,
    pins: Vec<String>,
    ids: Vec<String>,
}
/// The same names, apart into those that are there and those that are not.
#[derive(Default)]
struct Answer {
    found: Named,
    lost: Named,
}
impl Answer {
    fn say(&self, kind: u64) -> Value {
        let names = |n: &Named| json!({"references": n.references, "nets": n.nets, "pins": n.pins});
        json!({"status": 0, "kind": kind, "found": names(&self.found), "not_found": names(&self.lost), "ids_not_found": self.lost.ids})
    }
}

impl Named {
    fn is_empty(&self) -> bool {
        [&self.references, &self.nets, &self.pins, &self.ids].iter().all(|n| n.is_empty())
    }
}
/// What stands out on a sheet: the items in their order, the pins or pads, and what is lit.
pub(super) type Hosted = (Vec<u64>, String, super::LitFor);
/// For which request, the file and the copy that were on show before, and what is chosen where it is now.
pub(super) type Went = (u64, (PathBuf, String), Chosen);

/// A request to select on its way through the panes.
struct Turn {
    /// Only the newest one in a schematic goes on.
    number: u64,
    /// The panes to ask when this one has nothing of it, and the first of all again in the end. Until then a pane
    /// without it stays as it is.
    after: Vec<Entity<KicadBloodPane>>,
    /// What was chosen in the schematic of each pane when the request came: a person's choice since then stays.
    seen: Vec<(EntityId, Chosen)>,
}
/// The schematic, the copy of its sheet, the items in their order, the pins, and what is lit.
pub(super) type Chosen = (Option<PathBuf>, String, Vec<u64>, String, super::LitFor);

/// Where the parts, pins and items that a host names are, by the places of the copies of sheets in the tree's order.
struct Found {
    places: Vec<(PathBuf, String)>,
    hits: Vec<(usize, String)>,
    by_id: Vec<(usize, String)>,
    answer: Answer,
    /// The sheet to show, and the one to show when no net says another.
    asked: Option<usize>,
    last: Option<usize>,
}

/// The copy that a host calls `path`: KiCad's path of it, or `/` for the first sheet.
fn copy_named(places: &[(PathBuf, String)], copies: &[(String, &Sexpr)], path: &str) -> Option<usize> {
    let path = if path.len() > 1 { path.trim_end_matches('/') } else { path };
    copies.iter().position(|c| c.0 == path).or_else(|| places.iter().position(|p| path == "/" && p.1 == "/"))
}

/// The parts and pins named on each copy of the sheets, by the place of the copy in `copies`, and the items named
/// by their ids. KiCad has the nets between them.
fn look_up(project: &str, copies: &[(String, &Sexpr)], named: &Named, answer: &mut Answer) -> [Vec<(usize, String)>; 2] {
    let (mut hits, mut by_id) = (vec![], vec![]);
    let parts = |reference: &str| -> Vec<(usize, &Sexpr, String, String)> {
        let mut out = vec![];
        for (at, (copy, sheet)) in copies.iter().enumerate() {
            for symbol in sheet.all("symbol") {
                let (own, unit) = placed(symbol, project, copy);
                if own == reference && let Some(uuid) = symbol.get("uuid") {
                    out.push((at, symbol, unit, uuid.arg(0)));
                }
            }
        }
        out
    };
    let sort = |hits: &mut Vec<(usize, String)>, found: Vec<(usize, String)>, name: &String, yes: &mut Vec<String>, no: &mut Vec<String>| {
        if found.is_empty() { no } else { yes }.push(name.clone());
        hits.extend(found);
    };
    for name in &named.references {
        let found = parts(name).into_iter().map(|(at, _, _, uuid)| (at, uuid)).collect();
        sort(&mut hits, found, name, &mut answer.found.references, &mut answer.lost.references);
    }
    for name in &named.pins {
        let found = name.rsplit_once('.').into_iter().flat_map(|(part, number)| {
            let on = parts(part).into_iter().filter(move |(at, symbol, unit, _)| has_pin(copies[*at].1, symbol, unit, number));
            on.map(move |(at, _, _, uuid)| (at, format!("{uuid}.{number}")))
        });
        sort(&mut hits, found.collect(), name, &mut answer.found.pins, &mut answer.lost.pins);
    }
    for id in &named.ids {
        let on = |sheet: &Sexpr| sheet.items().iter().any(|i| i.get("uuid").is_some_and(|u| u.arg(0).eq_ignore_ascii_case(id)));
        let found = copies.iter().enumerate().filter(|(_, (_, sheet))| on(sheet)).map(|(at, _)| (at, id.clone()));
        sort(&mut by_id, found.collect(), id, &mut answer.found.ids, &mut answer.lost.ids);
    }
    [hits, by_id]
}

/// KiCad's margin about what it zooms to.
fn roomy([x, y, r, b]: Rect, least: f64) -> Rect {
    let by = (r - x).max(b - y) / 5. + least;
    [x - by, y - by, r + by, b + by]
}
/// `fit` leaves a tenth free, which is not wanted about an area that was asked for.
fn exactly([x, y, r, b]: Rect) -> Rect {
    let (w, h) = ((r - x) * 0.05, (b - y) * 0.05);
    [x + w, y + h, r - w, b - h]
}

/// Where a host wants to look.
struct Look {
    zoom: bool,
    at: Option<XY>,
    within: Option<Rect>,
}

impl Sheet {
    /// The footprint of that reference, the first when several have it.
    pub(super) fn footprint(&mut self, reference: &str) -> Option<u64> {
        let is = |s: &mut Self, id: u64| s.doc.kind(id).is_ok_and(|k| k.0 == "footprint")
            && s.doc.properties(id).is_ok_and(|p| p.iter().any(|f| f.0 == "Reference" && f.1 == reference));
        if let Ok(id) = self.doc.find(reference) && is(self, id) {
            return Some(id);
        }
        let mut ids: Vec<u64> = self.scene.items().iter().map(|i| i.id).collect();
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter().find(|&id| is(self, id))
    }
    /// The pins or pads that are chosen without their part.
    fn pins_chosen(&self) -> String {
        self.children.iter().map(|c| format!("{:?} ", c.address)).collect()
    }
    fn standing_out(&self) -> Hosted {
        (self.tools.ordered(), self.pins_chosen(), self.lit_for.clone())
    }
    /// Selects these and has the nets stand out, both instead of what was, and returns where they are.
    pub(super) fn point_out(&mut self, items: Vec<Address>, nets: &[String]) -> Result<Option<Rect>, String> {
        self.select(items)?;
        self.scene.selected = self.tools.selection.iter().copied().collect();
        let lit = self.lit_by(nets)?;
        self.light(lit);
        // Also instead of what still waited for the names.
        self.lit_later = None;
        self.lit_for = (nets.iter().cloned().collect(), Default::default());
        let pins = self.children.iter().map(|c| c.bounds).reduce(shared::union);
        let lit = if nets.is_empty() { None } else { self.scene.lit_bounds() };
        Ok([self.scene.selection_bounds(), pins, lit].into_iter().flatten().reduce(shared::union))
    }
    fn look_at(&mut self, look: &Look, bounds: Option<Rect>, margin: f64) {
        if let Some(area) = look.within {
            self.view.fit(exactly(area));
        } else if let Some(bounds) = bounds.filter(|_| look.zoom) {
            self.view.fit(exactly(roomy(bounds, margin)));
        } else if let Some(at) = look.at {
            let scale = self.view.camera().1;
            self.view.set_camera(at, scale);
        }
    }
}

/// Insert the engine document-ID keys of `tree` using the same root-directory rebasing as
/// `tabs.rs::names`: rebase each `node.file` from `tree.root_file`'s shown parent onto the
/// canonical root's parent, leaving symlinks below the root folder intact.
fn insert_tree_engine_keys(
    tree: &crate::editors::schematic_hierarchy::HierarchyTree,
    out: &mut std::collections::HashSet<String>,
) {
    use crate::engine::agents::{canonical_path, exact_doc_key};
    let root = canonical_path(&tree.root_file).unwrap_or_else(|_| tree.root_file.clone());
    out.insert(exact_doc_key(&root));
    let (Some(shown), Some(real)) = (tree.root_file.parent(), root.parent()) else {
        return;
    };
    for node in &tree.nodes {
        let rebased = node
            .file
            .strip_prefix(shown)
            .map_or_else(|_| node.file.clone(), |f| real.join(f));
        out.insert(exact_doc_key(&rebased));
    }
}

impl KicadBloodPane {
    /// A dialog is over the page. The circuit simulator is a window of its own in KiCad.
    fn modal(&mut self) -> bool {
        let simulator = std::mem::take(&mut self.spice_sim.is_open);
        let over = self.overlaid();
        self.spice_sim.is_open = simulator;
        over
    }
    pub(super) fn at_work(&self, mode: EditorMode) -> bool {
        self.plan_hand.is_some() && mode == EditorMode::Pcb || self.sheets.get(&mode).is_some_and(|s| s.tools.busy() || s.tools.turning().is_some() || s.sketching())
    }
    /// The one Gerber view to be shown: the first there is (shown or parked).
    fn gerbers(&self, cx: &App) -> Option<(Entity<GerbView>, bool, Frame)> {
        self.group.gerbview().map(|(view, shown)| {
            let frame = gerber_frame(view.read(cx), view.entity_id(), shown);
            (view, shown, frame)
        })
    }

    /// A Gerber viewer that is not on the screen yet, with these files or empty.
    fn new_gerbers(&mut self, files: &[PathBuf], cx: &mut Context<Self>) -> (Entity<GerbView>, Vec<String>, Vec<(String, String)>) {
        let (view, loaded, errors) = GerbView::open_files_entity(files, cx);
        let (theme, unit) = (self.theme, self.ui.status_bar.unit());
        view.update(cx, |v, cx| {
            v.set_theme(theme, cx);
            v.set_unit(unit, cx);
        });
        let id = view.entity_id();
        cx.subscribe(&view, move |this, _, GerbViewEvent::Open { path, beside }: &GerbViewEvent, cx| {
            this.open_from(id, path.clone(), *beside, cx);
        })
        .detach();
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        (view, loaded, errors)
    }
    fn bring_up(&self, view: &Entity<GerbView>, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (group, at, id) = (self.group.clone(), self.group.active.get(), view.entity_id());
        let leaf = Leaf::Guest(Rc::new(view.clone()));
        window.defer(cx, move |window, cx| {
            group.put(at, false, leaf, cx);
            if focus {
                group.focus(id, window, cx);
            }
        });
    }

    pub(super) fn route_open_gerbers(&mut self, request: IpcEnvelope, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal() {
            return refuse(request, (7, DIALOG.into()));
        }
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let files: Vec<PathBuf> = params["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(PathBuf::from)
            .collect();
        let show = params["show"] == true;
        let (frame, loaded, errors) = match self.group.gerbview() {
            Some((view, already_shown)) => {
                let (loaded, errors) = view.update(cx, |v, cx| v.replace_files(&files, cx));
                let now_shown = already_shown || show;
                if show {
                    let group = self.group.clone();
                    let id = view.entity_id();
                    if !already_shown {
                        let at = group.active.get();
                        let guest: Rc<dyn crate::editors::split::Guest> = Rc::new(view.clone());
                        window.defer(cx, move |window, cx| {
                            group.restore_guest(at, false, guest, cx);
                            group.focus(id, window, cx);
                        });
                    } else {
                        window.defer(cx, move |window, cx| group.focus(id, window, cx));
                    }
                }
                (gerber_frame(view.read(cx), view.entity_id(), now_shown), loaded, errors)
            }
            None => {
                let (view, loaded, errors) = self.new_gerbers(&files, cx);
                if show {
                    self.bring_up(&view, true, window, cx);
                } else {
                    self.group.park_gerbview(view.clone(), cx);
                }
                (gerber_frame(view.read(cx), view.entity_id(), show), loaded, errors)
            }
        };
        cx.notify();
        let (failed, reasons): (Vec<_>, Vec<_>) = errors.into_iter().unzip();
        request.reply_ok(json!({
            "status": 0,
            "frame": frame,
            "loaded": loaded,
            "failed": failed,
            "errors": reasons,
        }));
    }

    // ShowFrame

    /// The pane to show an editor in: one that has it, or else one with its other half.
    fn home_of(&self, kind: u64, mode: EditorMode, cx: &App) -> Option<Entity<Self>> {
        let active = self.group.active.get();
        let best = |mode: EditorMode| {
            let rank = |pane: &Self| (pane.sheets.contains_key(&mode) || pane.libraries.contains_key(&mode) || pane.mode() == mode && mode == EditorMode::Viewer3D)
                .then(|| (pane.mode() == mode, pane.id() == active));
            let peers = self.other_panes().into_iter().filter_map(|p| Some((rank(p.read(cx))?, Some(p))));
            rank(self).map(|r| (r, None)).into_iter().chain(peers).max_by_key(|(r, _)| *r).map(|(_, p)| p)
        };
        let partner = if kind == 1 { EditorMode::Schematic } else { EditorMode::Pcb };
        best(mode).or_else(|| best(partner)).flatten()
    }

    /// Updates the events teller with fresh frames from this pane and its split peers.
    fn sync_all_frames(&mut self, cx: &mut Context<Self>) {
        let own = self.frames(cx);
        self.events.frames(own);
        for peer in self.other_panes() {
            peer.update(cx, |p, cx| {
                let frames = p.frames(cx);
                p.events.frames(frames);
            });
        }
    }

    fn hide_local(&mut self, kind: u64, cx: &mut Context<Self>) -> bool {
        let Some(mode) = page(kind) else { return false };
        if kind == 8 {
            if self.spice_sim.is_open
                && self.sheets.contains_key(&EditorMode::Schematic)
                && let Some(root) = self.schematic_root_path()
            {
                self.spice_sim.is_open = false;
                self.spice_sim_hidden = Some(root);
                cx.notify();
                return true;
            }
            return self.spice_sim_hidden.is_some();
        }
        let open = match mode {
            EditorMode::Pcb | EditorMode::Schematic => self.sheets.contains_key(&mode),
            EditorMode::Symbol | EditorMode::Footprint => self.libraries.contains_key(&mode),
            EditorMode::Viewer3D => self.sheets.get(&EditorMode::Pcb).is_some_and(|b| {
                self.mode() == EditorMode::Viewer3D
                    || self.viewer_3d_opened.as_deref() == Some(b.doc.path())
                    || self.viewer.is_some()
            }),
            EditorMode::Project => false,
        };
        if !open {
            return false;
        }
        if self.mode() == mode {
            let target = if mode == EditorMode::Viewer3D { EditorMode::Pcb } else { EditorMode::Project };
            self.keep_focus = true;
            self.enter(target, cx);
            self.refocus = false;
            self.keep_focus = false;
            cx.notify();
        }
        true
    }

    pub(super) fn route_hide(&mut self, request: IpcEnvelope, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let kind = params["kind"].as_u64().unwrap_or(0);
        if kind == 7 {
            let Some((view, shown)) = self.group.gerbview() else {
                return refuse(request, (3, "no such frame".into()));
            };
            if shown {
                self.group.park_gerbview(view.clone(), cx);
                self.group.take(view.entity_id(), cx);
            }
            self.sync_all_frames(cx);
            return request.reply_ok(json!({"status": 0}));
        }
        if kind == 9 {
            let Some((first, shown)) = self.group.em_sims().into_iter().next() else {
                return refuse(request, (3, "no such frame".into()));
            };
            if shown {
                self.group.park_em_sim(first.clone());
                self.group.take(first.entity_id(), cx);
            }
            self.sync_all_frames(cx);
            return request.reply_ok(json!({"status": 0}));
        }
        if page(kind).is_none() {
            return refuse(request, (3, "no such frame".into()));
        }
        // Hide the first matching registration in `GetFrames` order.
        let mut found = false;
        if let Some(first_pane) = self.events.first_pane_for(kind as u8) {
            if self.events.pane_id() == first_pane {
                found = self.hide_local(kind, cx);
            } else if let Some(peer) = self.other_panes().into_iter().find(|p| p.read(cx).events.pane_id() == first_pane) {
                found = peer.update(cx, |p, cx| p.hide_local(kind, cx));
            }
        }
        if !found {
            found = self.hide_local(kind, cx);
        }
        if !found {
            for peer in self.other_panes() {
                if peer.update(cx, |p, cx| p.hide_local(kind, cx)) {
                    found = true;
                    break;
                }
            }
        }
        if !found {
            return refuse(request, (3, "no such frame".into()));
        }
        self.sync_all_frames(cx);
        request.reply_ok(json!({"status": 0}));
    }

    fn transaction_targets(&self, cx: &App) -> Vec<(EditorMode, u64, PathBuf)> {
        let mut out: Vec<_> = self
            .transactions
            .values()
            .map(|tx| (tx.mode, tx.on, tx.path.clone()))
            .collect();
        for peer in self.other_panes() {
            out.extend(
                peer.read(cx)
                    .transactions
                    .values()
                    .map(|tx| (tx.mode, tx.on, tx.path.clone())),
            );
        }
        out
    }

    fn has_transaction_for(
        &self,
        mode: EditorMode,
        tx_targets: &[(EditorMode, u64, PathBuf)],
        engine_docs: &crate::engine::agents::EngineDocs,
    ) -> bool {
        if !matches!(mode, EditorMode::Pcb | EditorMode::Schematic) {
            return false;
        }
        let engine_commit = self
            .sheets
            .get(&mode)
            .is_some_and(|s| engine_docs.has_open_commit(s.doc.path()))
            || (mode == EditorMode::Schematic
                && self
                    .parked_schematics
                    .values()
                    .any(|s| engine_docs.has_open_commit(s.doc.path())));
        if engine_commit {
            return true;
        }
        tx_targets.iter().any(|(tx_mode, tx_on, tx_path)| {
            *tx_mode == mode
                && (self.sheets.get(&mode).is_some_and(|s| s.doc.handle() == *tx_on || is_file(s.doc.path(), tx_path))
                    || (mode == EditorMode::Schematic
                        && self.parked_schematics.values().any(|s| s.doc.handle() == *tx_on || is_file(s.doc.path(), tx_path))))
        })
    }

    fn refresh_saved_state(&mut self) {
        for s in self.sheets.values_mut().chain(self.parked_schematics.values_mut()) {
            let _ = s.doc.unsaved_now();
        }
    }

    fn all_open_schematic_paths(&self, cx: &App) -> std::collections::HashSet<String> {
        let mut out: std::collections::HashSet<String> = self
            .sheets
            .values()
            .chain(self.parked_schematics.values())
            .filter_map(|s| crate::engine::agents::attached_only_doc_key(s.doc.handle()))
            .collect();
        for peer in self.other_panes() {
            let p = peer.read(cx);
            for s in p.sheets.values().chain(p.parked_schematics.values()) {
                if let Some(k) = crate::engine::agents::attached_only_doc_key(s.doc.handle()) {
                    out.insert(k);
                }
            }
        }
        out
    }

    /// `(canonical_live_roots, logical_live_member_keys)` of schematic trees that still have at
    /// least one live tab (matched by `(file, instance)` via `schematic_tab_in_tree`, falling back
    /// to open sheets when tabless). Member keys use lexical `exact_doc_key` so cross-project
    /// symlink aliases (`Real` vs `Alias`) never bleed across projects.
    fn live_schematic_roots_and_files(
        &self,
    ) -> (std::collections::HashSet<PathBuf>, std::collections::HashSet<String>) {
        let mut roots = std::collections::HashSet::new();
        let mut files = std::collections::HashSet::new();
        let canon_of = |p: &Path| {
            crate::engine::agents::canonical_path(p).unwrap_or_else(|_| p.to_path_buf())
        };
        let record_tree = |tree: &crate::editors::schematic_hierarchy::HierarchyTree,
                           roots: &mut std::collections::HashSet<PathBuf>,
                           files: &mut std::collections::HashSet<String>| {
            let r = canon_of(&tree.root_file);
            roots.insert(r);
            insert_tree_engine_keys(tree, files);
        };
        let tabs = self.tabs.schematic_tabs();
        if !tabs.is_empty() {
            for tree in self.hierarchy.trees() {
                if tabs
                    .iter()
                    .any(|(file, instance)| schematic_tab_in_tree(tree, file, *instance))
                {
                    record_tree(tree, &mut roots, &mut files);
                }
            }
            if roots.is_empty()
                && self.sheets.contains_key(&EditorMode::Schematic)
                && let Some(r) = self.schematic_root_path()
            {
                let c = canon_of(&r);
                files.insert(crate::engine::agents::exact_doc_key(&r));
                files.insert(crate::engine::agents::exact_doc_key(&c));
                roots.insert(c);
            }
            return (roots, files);
        }
        let live_paths: Vec<PathBuf> = self
            .sheets
            .get(&EditorMode::Schematic)
            .into_iter()
            .chain(self.parked_schematics.values())
            .map(|s| canon_of(s.doc.path()))
            .collect();
        if live_paths.is_empty() {
            return (roots, files);
        }
        for tree in self.hierarchy.trees() {
            let root = canon_of(&tree.root_file);
            let backed = live_paths.iter().any(|lp| {
                *lp == root || tree.nodes.iter().any(|n| canon_of(&n.file) == *lp)
            });
            if backed {
                record_tree(tree, &mut roots, &mut files);
            }
        }
        if roots.is_empty()
            && self.sheets.contains_key(&EditorMode::Schematic)
            && let Some(r) = self.schematic_root_path()
        {
            let c = canon_of(&r);
            files.insert(crate::engine::agents::exact_doc_key(&r));
            files.insert(crate::engine::agents::exact_doc_key(&c));
            roots.insert(c);
        }
        (roots, files)
    }

    fn all_pane_roots(
        &self,
        cx: &App,
    ) -> Vec<(u64, std::collections::HashSet<PathBuf>, std::collections::HashSet<String>)> {
        let (roots, files) = self.live_schematic_roots_and_files();
        let mut out = vec![(self.events.pane_id(), roots, files)];
        for peer in self.other_panes() {
            let p = peer.read(cx);
            let (pr, pf) = p.live_schematic_roots_and_files();
            out.push((p.events.pane_id(), pr, pf));
        }
        out
    }

    fn close_local(
        &mut self,
        kind: u64,
        mode_code: u64,
        tx_targets: &[(EditorMode, u64, PathBuf)],
        all_open_paths: &std::collections::HashSet<String>,
        all_pane_roots: &[(u64, std::collections::HashSet<PathBuf>, std::collections::HashSet<String>)],
        engine_docs: &crate::engine::agents::EngineDocs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Result<Vec<Vec<u8>>, Refused>> {
        let mode = page(kind)?;
        if kind == 8 {
            if !self.spice_sim.is_open && self.spice_sim_hidden.is_none() {
                return None;
            }
            self.cancel_spice_simulation();
            self.spice_sim.is_open = false;
            self.spice_sim_hidden = None;
            cx.notify();
            return Some(Ok(vec![]));
        }
        if mode == EditorMode::Viewer3D {
            let open = self.sheets.get(&EditorMode::Pcb).is_some_and(|b| {
                self.mode() == EditorMode::Viewer3D
                    || self.viewer_3d_opened.as_deref() == Some(b.doc.path())
                    || self.viewer.is_some()
            });
            if !open {
                return None;
            }
            // If the PCB tab was closed leaving only the 3D tab for the board's path, restore the PCB
            // tab first so dropping the 3D tab never withdraws a live/dirty board document.
            let was_mode = self.mode();
            self.viewer = None;
            self.viewer_3d_opened = None;
            if self.sheets.contains_key(&EditorMode::Pcb) {
                self.enter(EditorMode::Pcb, cx);
            }
            self.drop_tabs_of_mode(EditorMode::Viewer3D, window, cx);
            if was_mode != EditorMode::Viewer3D && was_mode != EditorMode::Pcb {
                self.enter(was_mode, cx);
            } else if self.mode() == EditorMode::Viewer3D {
                let target = if self.sheets.contains_key(&EditorMode::Pcb) {
                    EditorMode::Pcb
                } else {
                    EditorMode::Project
                };
                self.enter(target, cx);
            }
            cx.notify();
            return Some(Ok(vec![]));
        }
        let open = match mode {
            EditorMode::Pcb | EditorMode::Schematic => self.sheets.contains_key(&mode),
            EditorMode::Symbol | EditorMode::Footprint => self.libraries.contains_key(&mode),
            _ => false,
        };
        if !open {
            return None;
        }
        if self.at_work(mode) || self.has_transaction_for(mode, tx_targets, engine_docs) {
            return Some(Err((3, "KiCad did not close (a save failed or a frame is busy)".into())));
        }
        self.refresh_saved_state();
        let frame = self
            .frames(cx)
            .into_iter()
            .find(|f| u64::from(f.kind) == kind)
            .unwrap_or_else(|| blank(kind));
        let mut modified_frames = Vec::new();
        if frame.modified {
            modified_frames.push(frame.clone());
        }
        // Intersect engine-only modified schematics (excluding sheets open in ANY pane, which keep
        // GPUI's `unsaved_now()` SavePoint check so edit->undo stays clean) with the union of
        // hierarchies being closed on this pane (`../shared/Child` included, unrelated projects excluded).
        let closing_roots: Vec<PathBuf> = if mode == EditorMode::Schematic {
            self.live_schematic_roots_and_files().0.into_iter().collect()
        } else {
            Vec::new()
        };
        let engine_only_modified: Vec<(PathBuf, String)> = if mode == EditorMode::Schematic {
            let canon_of = |p: &Path| {
                crate::engine::agents::canonical_path(p).unwrap_or_else(|_| p.to_path_buf())
            };
            let live_root_set: std::collections::HashSet<PathBuf> =
                closing_roots.iter().cloned().collect();
            let mut hierarchy_keys: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            for tree in self.hierarchy.trees() {
                let root = canon_of(&tree.root_file);
                if live_root_set.contains(&root) {
                    insert_tree_engine_keys(tree, &mut hierarchy_keys);
                }
            }
            let fallback_prefix = hierarchy_keys.is_empty().then(|| {
                self.schematic_root_path().and_then(|p| {
                    let parent = p.parent()?;
                    let key = crate::engine::agents::exact_doc_key(&canon_of(parent));
                    Some(format!("{}/", key.trim_end_matches('/')))
                })
            }).flatten();
            engine_docs
                .modified_docs()
                .iter()
                .filter(|d| {
                    if !d.modified || d.kind != "sch" {
                        return false;
                    }
                    let exact_key = crate::engine::agents::exact_doc_key(&d.path);
                    !all_open_paths.contains(&exact_key)
                        && (hierarchy_keys.contains(&exact_key)
                            || fallback_prefix
                                .as_ref()
                                .is_some_and(|dir| exact_key.starts_with(dir)))
                })
                .map(|d| (d.path.clone(), d.kind.clone()))
                .collect()
        } else {
            Vec::new()
        };
        if !engine_only_modified.is_empty() && modified_frames.is_empty() {
            let mut f = frame.clone();
            f.modified = true;
            modified_frames.push(f);
        }
        let matching_libs: Vec<Entity<LibraryEditor>> =
            if matches!(mode, EditorMode::Symbol | EditorMode::Footprint) {
                let want_symbols = mode == EditorMode::Symbol;
                let editor = if want_symbols { "Symbol Editor" } else { "Footprint Editor" };
                let mut libs = Vec::new();
                if let Some(active) = self.libraries.get(&mode) {
                    libs.push(active.clone());
                }
                for parked in &self.parked_libraries {
                    let l = parked.read(cx);
                    if l.doc.symbols == want_symbols {
                        if l.dirty() {
                            let doc = l.doc.path.display().to_string();
                            if !modified_frames.iter().any(|f| f.document == doc) {
                                let stem = l.doc.path.file_stem().unwrap_or_default().to_string_lossy();
                                modified_frames.push(Frame {
                                    kind: kind as u8,
                                    document: doc,
                                    title: format!("*{stem} — {editor}"),
                                    modified: true,
                                    shown: false,
                                    ..Default::default()
                                });
                            }
                        }
                        libs.push(parked.clone());
                    }
                }
                libs
            } else {
                Vec::new()
            };
        if matching_libs.iter().any(|l| l.read(cx).busy()) {
            return Some(Err((3, "KiCad did not close (a save failed or a frame is busy)".into())));
        }
        if !modified_frames.is_empty() {
            if mode_code == 0 {
                let list = modified_frames
                    .iter()
                    .map(|f| format!("'{}'", f.title))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Some(Err((3, format!("unsaved changes in {list}"))));
            }
            if mode_code == 1 {
                let saved = match mode {
                    EditorMode::Pcb => self
                        .sheets
                        .get_mut(&EditorMode::Pcb)
                        .map_or(Ok(()), |s| s.doc.save_changed()),
                    EditorMode::Schematic => self
                        .saves_only_these(&engine_only_modified)
                        .and_then(|()| self.make_sheets())
                        .and_then(|()| Document::save_each(self.open_schematics().map(|s| &mut s.doc)))
                        .and_then(|()| {
                            for (p, k) in &engine_only_modified {
                                crate::engine::agents::save_engine_document(p, k)?;
                            }
                            Ok(())
                        }),
                    EditorMode::Symbol | EditorMode::Footprint => {
                        let mut failed = Vec::new();
                        for l in &matching_libs {
                            if l.read(cx).dirty()
                                && let Err(e) = l.update(cx, |l, cx| l.save_unasked(cx))
                            {
                                failed.push(e);
                            }
                        }
                        if failed.is_empty() { Ok(()) } else { Err(failed.join("; ")) }
                    }
                    _ => Ok(()),
                };
                if let Err(why) = saved {
                    return Some(Err((
                        3,
                        format!("KiCad did not close (a save failed or a frame is busy): {why}"),
                    )));
                }
            }
        }
        // For `Close(2, CM_DISCARD)` with known lazy engine edits, discard non-retained roots'
        // matched lazy sheets BEFORE dropping tabs so a busy/unsupported engine leaves the frame open.
        // Skip any sheet referenced by a surviving pane's live hierarchy (even if that pane never
        // queried the sheet in the engine).
        if mode == EditorMode::Schematic && mode_code == 2 && !engine_only_modified.is_empty() {
            let my_id = self.events.pane_id();
            let canon_of = |p: &Path| {
                crate::engine::agents::canonical_path(p).unwrap_or_else(|_| p.to_path_buf())
            };
            for (sheet_path, _) in &engine_only_modified {
                let sheet_key = crate::engine::agents::exact_doc_key(sheet_path);
                let file_retained_elsewhere = all_pane_roots
                    .iter()
                    .any(|(pid, _, files)| *pid != my_id && files.contains(&sheet_key));
                if file_retained_elsewhere {
                    continue;
                }
                for root in &closing_roots {
                    let root_canon = canon_of(root);
                    let root_retained_elsewhere = all_pane_roots
                        .iter()
                        .any(|(pid, roots, _)| *pid != my_id && roots.contains(&root_canon));
                    if !root_retained_elsewhere {
                        if let Err(why) = crate::engine::agents::discard_lazy_sheet(root, sheet_path) {
                            return Some(Err((
                                3,
                                format!("KiCad did not close (a save failed or a frame is busy): {why}"),
                            )));
                        }
                    }
                }
            }
        }
        if mode_code == 2 && matches!(mode, EditorMode::Pcb | EditorMode::Schematic) {
            self.given_up(&modified_frames.iter().map(|f| PathBuf::from(&f.document)).collect::<Vec<_>>());
        }
        // Capture pre-close FrameInfo encodings (including fields 14–16) before dropping tabs.
        let modified_raw: Vec<Vec<u8>> = modified_frames
            .iter()
            .map(|f| self.events.encode_frame(f))
            .collect();
        if mode == EditorMode::Pcb {
            self.viewer = None;
            self.viewer_3d_opened = None;
            self.drop_tabs_of_mode(EditorMode::Viewer3D, window, cx);
        }
        self.drop_tabs_of_mode(mode, window, cx);
        if mode == EditorMode::Schematic {
            self.cancel_spice_simulation();
            self.spice_sim.is_open = false;
            self.spice_sim_hidden = None;
            for (_, mut s) in self.parked_schematics.drain() {
                s.doc.withdraw();
                cx.background_executor().spawn(async move { drop(s.doc) }).detach();
            }
        }
        if matches!(mode, EditorMode::Symbol | EditorMode::Footprint) {
            let want_symbols = mode == EditorMode::Symbol;
            self.parked_libraries.retain(|l| l.read(cx).doc.symbols != want_symbols);
        }
        if let Some(mut sheet) = self.sheets.remove(&mode) {
            sheet.doc.withdraw();
            cx.background_executor().spawn(async move { drop(sheet.doc) }).detach();
            if mode == EditorMode::Pcb {
                self.viewer = None;
                self.viewer_3d_opened = None;
            }
        }
        self.libraries.remove(&mode);
        if self.mode() == mode {
            self.enter(EditorMode::Project, cx);
        }
        cx.notify();
        Some(Ok(modified_raw))
    }

    fn collect_modified_frames(&mut self, cx: &App) -> Vec<(Frame, Vec<u8>)> {
        self.refresh_saved_state();
        let mut out: Vec<Frame> = self.frames(cx).into_iter().filter(|f| f.modified).collect();
        for lib in &self.parked_libraries {
            let l = lib.read(cx);
            if l.dirty() {
                let doc = l.doc.path.display().to_string();
                if !out.iter().any(|f| f.document == doc) {
                    let kind = if l.doc.symbols { 3 } else { 4 };
                    let editor = if l.doc.symbols { "Symbol Editor" } else { "Footprint Editor" };
                    let stem = l.doc.path.file_stem().unwrap_or_default().to_string_lossy();
                    out.push(Frame {
                        kind,
                        document: doc,
                        title: format!("*{stem} — {editor}"),
                        modified: true,
                        shown: false,
                        ..Default::default()
                    });
                }
            }
        }
        out.into_iter()
            .map(|f| {
                let raw = self.events.encode_frame(&f);
                (f, raw)
            })
            .collect()
    }

    pub(super) fn route_close(&mut self, request: IpcEnvelope, window: &mut Window, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let mode_code = params["mode"].as_u64().unwrap_or(0);
        let kind = params["kind"].as_u64().unwrap_or(0);
        let window_id = params["window"].as_u64().unwrap_or(0);
        if window_id != 0 {
            return refuse(request, (3, "no such frame".into()));
        }
        if kind == 0 {
            // Only the standalone app (or an embedder that explicitly opts in) can exit via Close(FK_UNKNOWN).
            // Refuse before saving, stopping EM sims, or mutating any state when embedded without an exit handler.
            let Some(exit) = self.on_exit.clone() else {
                return refuse(
                    request,
                    (5, "Close(FK_UNKNOWN) is not supported in an embedded pane".into()),
                );
            };
            // Hold the agents' turn from before preflight until the app exits so no direct NNG
            // edit can succeed between save and shutdown and then be lost.
            let turn = crate::engine::person_turn();
            let engine_docs = match crate::engine::agents::snapshot_engine_docs() {
                Ok(docs) => docs,
                Err(_) => {
                    return refuse(
                        request,
                        (7, "KiCad did not close (a save failed or a frame is busy)".into()),
                    );
                }
            };
            // Close everything and exit after replying.
            let mut modified = self.collect_modified_frames(cx);
            let mut busy = self.at_work(EditorMode::Pcb)
                || self.at_work(EditorMode::Schematic)
                || !self.transactions.is_empty()
                || engine_docs.has_any_open_commit()
                || self.open_libraries().any(|l| l.read(cx).busy());
            for peer in self.other_panes() {
                let (peer_mod, peer_busy) = peer.update(cx, |p, cx| {
                    (
                        p.collect_modified_frames(cx),
                        p.at_work(EditorMode::Pcb)
                            || p.at_work(EditorMode::Schematic)
                            || !p.transactions.is_empty()
                            || p.open_libraries().any(|l| l.read(cx).busy()),
                    )
                });
                modified.extend(peer_mod);
                busy |= peer_busy;
            }
            for guest in self.group.all_guests() {
                if guest.unsaved(cx) {
                    let path = guest.path(cx);
                    let doc = path.display().to_string();
                    let shown = self.group.shows(guest.id());
                    let is_em = guest.view().downcast::<crate::editors::pane::em_sim::EmSim>().is_ok();
                    let (gkind, title) = if is_em {
                        (9u8, "EM Simulator".to_owned())
                    } else {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| doc.clone());
                        (0u8, format!("*{name}"))
                    };
                    if !modified.iter().any(|(f, _)| f.kind == gkind && f.document == doc) {
                        let f = Frame {
                            kind: gkind,
                            document: doc,
                            title,
                            modified: true,
                            shown,
                            ..Default::default()
                        };
                        let raw = self.events.encode_frame(&f);
                        modified.push((f, raw));
                    }
                }
            }
            // Include any engine-only modified documents (excluding sheets open AND currently
            // `State::Attached` in any pane, matched by registered engine `doc_id` so a dirty lazy
            // symlink alias or unhanded-over `State::Waiting` copy is never masked).
            let mut open_keys: std::collections::HashSet<String> = self
                .sheets
                .values()
                .chain(self.parked_schematics.values())
                .filter_map(|s| crate::engine::agents::attached_only_doc_key(s.doc.handle()))
                .collect();
            for peer in self.other_panes() {
                peer.update(cx, |p, _| {
                    for s in p.sheets.values().chain(p.parked_schematics.values()) {
                        if let Some(k) = crate::engine::agents::attached_only_doc_key(s.doc.handle()) {
                            open_keys.insert(k);
                        }
                    }
                });
            }
            let mut engine_only_modified = Vec::new();
            for d in engine_docs.modified_docs() {
                if !d.modified {
                    continue;
                }
                let exact_key = crate::engine::agents::exact_doc_key(&d.path);
                if open_keys.contains(&exact_key) {
                    continue;
                }
                engine_only_modified.push((d.path.clone(), d.kind.clone()));
                let already = modified
                    .iter()
                    .any(|(f, _)| crate::engine::agents::exact_doc_key(Path::new(&f.document)) == exact_key);
                if !already {
                    let gkind = if d.kind == "pcb" { 1 } else if d.kind == "sch" { 2 } else { 0 };
                    let editor = if gkind == 1 { "PCB Editor" } else { "Schematic Editor" };
                    let stem = d.path.file_stem().unwrap_or_default().to_string_lossy();
                    let f = Frame {
                        kind: gkind,
                        document: d.path.display().to_string(),
                        title: format!("*{stem} — {editor}"),
                        modified: true,
                        shown: false,
                        ..Default::default()
                    };
                    let raw = self.events.encode_frame(&f);
                    modified.push((f, raw));
                }
            }
            let has_unsaved = !modified.is_empty() || !self.unsaved(cx).is_empty();
            if mode_code == 0 && has_unsaved {
                let list = modified
                    .iter()
                    .map(|(f, _)| format!("'{}'", f.title))
                    .collect::<Vec<_>>()
                    .join(", ");
                return refuse(request, (3, format!("unsaved changes in {list}")));
            }
            if busy {
                return refuse(
                    request,
                    (3, "KiCad did not close (a save failed or a frame is busy)".into()),
                );
            }
            if mode_code == 1 && has_unsaved {
                let apart: Vec<_> = engine_only_modified.iter().map(|(p, _)| p.clone()).collect();
                let chosen: Vec<_> = apart.iter().cloned().chain(self.unsaved(cx)).collect();
                if let Err(why) = crate::engine::saves_only(&apart, &chosen).and_then(|()| self.save_all(cx)) {
                    return refuse(
                        request,
                        (3, format!("KiCad did not close (a save failed or a frame is busy): {why}")),
                    );
                }
                for (p, k) in &engine_only_modified {
                    if let Err(why) = crate::engine::agents::save_engine_document(p, k) {
                        return refuse(
                            request,
                            (3, format!("KiCad did not close (a save failed or a frame is busy): {why}")),
                        );
                    }
                }
            }
            for (em, _) in self.group.em_sims() {
                em.read(cx).stop();
            }
            let modified_raw: Vec<Vec<u8>> = modified.into_iter().map(|(_, raw)| raw).collect();
            let standalone = self.standalone_exit;
            self.group.exiting.set(true);
            request.reply_ok(json!({"status": 0, "modified_raw": modified_raw, "exiting": true}));
            // Give the NNG worker thread a brief window to flush CloseResponse on the socket before quitting.
            // Hold `turn` across the flush; only in standalone mode (when `cx.quit()` actually runs) keep it
            // permanently so socket threads cannot confirm edits before process termination.
            cx.spawn_in(window, async move |this, cx| {
                let mut turn = Some(turn);
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let _ = this.update_in(cx, |_, window, cx| {
                    if standalone {
                        if let Some(t) = turn.take() {
                            std::mem::forget(t);
                        }
                    }
                    exit(window, cx);
                });
            })
            .detach();
            return;
        }
        if kind == 7 {
            let Some((view, shown)) = self.group.gerbview() else {
                return refuse(request, (3, "no such frame".into()));
            };
            let id = view.entity_id();
            self.group.unpark_gerbview(id);
            if shown {
                self.group.take(id, cx);
            }
            self.group.forget_guest_order(id);
            self.sync_all_frames(cx);
            return request.reply_ok(json!({"status": 0, "modified": [], "exiting": false}));
        }
        if kind == 9 {
            let Some((em, shown)) = self.group.em_sims().into_iter().next() else {
                return refuse(request, (3, "no such frame".into()));
            };
            let unsaved = em.read(cx).unsaved();
            let frame = Frame {
                kind: 9,
                document: em.read(cx).path().display().to_string(),
                title: "EM Simulator".into(),
                modified: unsaved,
                shown,
                ..Default::default()
            };
            if unsaved {
                if mode_code == 0 {
                    return refuse(request, (3, format!("unsaved changes in '{}'", frame.title)));
                }
                if mode_code == 1
                    && let Err(why) = em.update(cx, |v, _| v.save())
                {
                    return refuse(
                        request,
                        (3, format!("KiCad did not close (a save failed or a frame is busy): {why}")),
                    );
                }
            }
            em.read(cx).stop();
            let id = em.entity_id();
            self.group.unpark_em_sim(id);
            if shown {
                self.group.take(id, cx);
            }
            self.group.forget_guest_order(id);
            self.sync_all_frames(cx);
            let modified = if unsaved { vec![frame] } else { vec![] };
            return request.reply_ok(json!({"status": 0, "modified": modified, "exiting": false}));
        }
        if page(kind).is_none() {
            return refuse(request, (3, "no such frame".into()));
        }
        // Hold the agents' turn across single-frame preflight, save, and drop so no direct NNG
        // edit can land between the modified check/save and the document withdrawal.
        let turn = crate::engine::person_turn();
        let engine_docs = match crate::engine::agents::snapshot_engine_docs() {
            Ok(docs) => docs,
            Err(_) => {
                return refuse(
                    request,
                    (7, "KiCad did not close (a save failed or a frame is busy)".into()),
                );
            }
        };
        // Snapshot open transaction targets, open schematic paths, and per-pane roots across all
        // panes before entering any peer.update() to avoid reentrant GPUI leases.
        let tx_targets = self.transaction_targets(cx);
        let all_open_paths = self.all_open_schematic_paths(cx);
        let all_pane_roots = self.all_pane_roots(cx);
        // Close the first matching registration in `GetFrames` order.
        let mut outcome: Option<Result<Vec<Vec<u8>>, Refused>> = None;
        if let Some(first_pane) = self.events.first_pane_for(kind as u8) {
            if self.events.pane_id() == first_pane {
                outcome = self.close_local(kind, mode_code, &tx_targets, &all_open_paths, &all_pane_roots, &engine_docs, window, cx);
            } else if let Some(peer) = self
                .other_panes()
                .into_iter()
                .find(|p| p.read(cx).events.pane_id() == first_pane)
            {
                outcome = peer.update(cx, |p, cx| p.close_local(kind, mode_code, &tx_targets, &all_open_paths, &all_pane_roots, &engine_docs, window, cx));
            }
        }
        if outcome.is_none() {
            outcome = self.close_local(kind, mode_code, &tx_targets, &all_open_paths, &all_pane_roots, &engine_docs, window, cx);
        }
        if outcome.is_none() {
            for peer in self.other_panes() {
                if let Some(res) = peer.update(cx, |p, cx| p.close_local(kind, mode_code, &tx_targets, &all_open_paths, &all_pane_roots, &engine_docs, window, cx)) {
                    outcome = Some(res);
                    break;
                }
            }
        }
        match outcome {
            None => refuse(request, (3, "no such frame".into())),
            Some(Err(err)) => refuse(request, err),
            Some(Ok(modified_raw)) => {
                self.sync_all_frames(cx);
                App::defer(cx, move |_| drop(turn));
                request.reply_ok(json!({"status": 0, "modified_raw": modified_raw, "exiting": false}));
            }
        }
    }

    pub(super) fn route_show(&mut self, request: IpcEnvelope, window: &mut Window, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let words = |key: &str| params[key].as_str().unwrap_or_default().to_owned();
        let (kind, focus) = (params["kind"].as_u64().unwrap_or(0), params["focus"] == true);
        if params["prewarm"] == true {
            // An editor here takes no time to come up, so nothing is opened early. As in KiCad nothing else of
            // the request counts.
            let is = |f: &Frame| u64::from(f.kind) == kind;
            let mut open = self.frames(cx).into_iter().find(is);
            for pane in self.other_panes() {
                open = open.or_else(|| pane.update(cx, |p, cx| p.frames(cx).into_iter().find(is)));
            }
            return request.reply_ok(json!({"status": 0, "frame": open.unwrap_or_else(|| blank(kind))}));
        }
        let Some(mode) = page(kind) else {
            let Some((view, shown, mut frame)) = self.gerbers(cx) else {
                // As in KiCad it comes up empty.
                if self.modal() {
                    return refuse(request, (7, DIALOG.into()));
                }
                let (view, ..) = self.new_gerbers(&[], cx);
                self.bring_up(&view, focus, window, cx);
                let frame = gerber_frame(view.read(cx), view.entity_id(), true);
                cx.notify();
                return request.reply_ok(json!({"status": 0, "frame": frame}));
            };
            if !shown && self.modal() {
                return refuse(request, (7, DIALOG.into()));
            }
            let group = self.group.clone();
            let id = view.entity_id();
            if !shown {
                let at = group.active.get();
                let guest: Rc<dyn crate::editors::split::Guest> = Rc::new(view);
                window.defer(cx, move |window, cx| {
                    group.restore_guest(at, false, guest, cx);
                    if focus {
                        group.focus(id, window, cx);
                    }
                });
                frame.shown = true;
            } else if focus {
                window.defer(cx, move |window, cx| group.focus(id, window, cx));
            }
            return request.reply_ok(json!({"status": 0, "frame": frame}));
        };
        let asked = Asked { kind, mode, document: words("document"), item: words("item"), focus };
        match self.home_of(kind, mode, cx) {
            Some(peer) => self.group.in_window_of(peer.entity_id(), window, cx, move |window, cx| peer.update(cx, |p, cx| p.show_frame(request, asked, window, cx))),
            None => self.show_frame(request, asked, window, cx),
        }
    }

    fn show_frame(&mut self, request: IpcEnvelope, asked: Asked, window: &mut Window, cx: &mut Context<Self>) {
        let mode = asked.mode;
        let there = self.mode() == mode && self.spice_sim.is_open == (asked.kind == 8);
        // What a sheet or a part is looked for in moves away under a dialog, or a drawing in progress.
        let goes = !asked.item.is_empty() && !matches!(asked.kind, 5 | 8) || asked.kind == 2 && !asked.document.is_empty();
        if (!there || goes) && self.modal() {
            return refuse(request, (7, DIALOG.into()));
        }
        if goes && self.at_work(mode) {
            return refuse(request, (7, actions::OCCUPIED.into()));
        }
        if mode == EditorMode::Viewer3D && !self.sheets.contains_key(&EditorMode::Pcb) {
            return refuse(request, (9, LOST.into()));
        }
        let before = self.mode();
        // What an earlier request did not find.
        self.message = None;
        // Coming up takes the keyboard, which may be with the host.
        self.keep_focus = !asked.focus && !self.focus.contains_focused(window, cx);
        self.spice_sim.is_open &= asked.kind == 8;
        if asked.kind == 8 {
            self.spice_sim_hidden = None;
        }
        if self.group.main.entity_id() == self.id() && !self.group.shows(self.id()) {
            let (group, at) = (self.group.clone(), self.group.active.get());
            window.defer(cx, move |_, cx| group.put(at, false, Leaf::Main, cx));
        }
        if self.mode() != mode {
            self.enter(mode, cx);
        }
        if matches!(asked.kind, 3 | 4) && !asked.item.is_empty() {
            match self.library_part(&asked.item, asked.kind == 3, cx) {
                Some(file) if !self.libraries.get(&mode).is_some_and(|l| is_file(&l.read(cx).doc.path, &file)) => self.open(file, None, cx),
                Some(_) => {}
                None => self.message = Some(format!("Not in the libraries: {}", asked.item)),
            }
        }
        cx.notify();
        if self.loading.is_none() {
            return self.shown(request, asked, before, window, cx);
        }
        cx.spawn_in(window, async move |this, cx| {
            let since = Instant::now();
            while since.elapsed() < PATIENCE && this.update(cx, |p, _| p.loading.is_some()).unwrap_or(false) {
                cx.background_executor().timer(Duration::from_millis(30)).await;
            }
            let _ = this.update_in(cx, |p, window, cx| p.shown(request, asked, before, window, cx));
        })
        .detach();
    }

    /// Once its file is read.
    fn shown(&mut self, request: IpcEnvelope, asked: Asked, before: EditorMode, window: &mut Window, cx: &mut Context<Self>) {
        let mode = asked.mode;
        let has = if mode == EditorMode::Viewer3D { EditorMode::Pcb } else { mode };
        if self.loading.is_some() || matches!(has, EditorMode::Pcb | EditorMode::Schematic) && !self.sheets.contains_key(&has) {
            if self.mode() == mode && before != mode && self.loading.is_none() {
                self.enter(before, cx);
            }
            self.settle_focus(false, window, cx);
            return refuse(request, (9, LOST.into()));
        }
        let gone = match asked.kind {
            1 if !asked.item.is_empty() => self.go_to_footprint(&asked.item),
            2 => self.go_to_sheet_part(&asked.document, &asked.item),
            3 | 4 if !asked.item.is_empty() => {
                let name = asked.item.rsplit_once(':').map_or(asked.item.as_str(), |n| n.1).to_owned();
                if let Some(library) = self.libraries.get(&mode) {
                    library.update(cx, |l, cx| l.show_split_part(&name, Unit { number: 1, style: 1 }, cx));
                }
                Ok(())
            }
            8 => {
                self.open_simulator(cx);
                Ok(())
            }
            _ => Ok(()),
        };
        // As KiCad: the editor is shown also when the part is not in it.
        self.say(gone);
        if self.mode() != mode {
            self.enter(mode, cx);
        }
        self.sync();
        self.settle_focus(asked.focus, window, cx);
        self.tell_events(cx);
        let frame = self.frames(cx).into_iter().find(|f| u64::from(f.kind) == asked.kind).unwrap_or_else(|| blank(asked.kind));
        request.reply_ok(json!({"status": 0, "frame": frame}));
        cx.notify();
    }
    fn settle_focus(&mut self, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.keep_focus) {
            self.refocus = false;
        }
        if focus {
            let (group, id) = (self.group.clone(), self.id());
            window.defer(cx, move |window, cx| group.focus(id, window, cx));
        }
    }

    fn go_to_footprint(&mut self, reference: &str) -> Result<(), String> {
        let sheet = self.sheets.get_mut(&EditorMode::Pcb).ok_or(LOST)?;
        let id = sheet.footprint(reference).ok_or_else(|| format!("Not on the board: {reference}"))?;
        sheet.go_to(vec![Address::Id(id)])
    }
    /// The sheet that is the file `document`, then the part on whichever sheet it is.
    fn go_to_sheet_part(&mut self, document: &str, item: &str) -> Result<(), String> {
        if !document.is_empty() {
            let file = Path::new(document);
            let here = self.hierarchy.active_node().is_some_and(|n| is_file(&n.file, file));
            let tree = self.hierarchy.tree.as_ref().ok_or(LOST)?;
            let on = tree.find_by_file(file).first().map(|n| (n.file.clone(), n.instance_path.clone()));
            let (file, copy) = on.ok_or_else(|| format!("Not a sheet of this schematic: {document}"))?;
            if !here {
                self.activate_schematic_sync(&file, Some(&copy))?;
                self.show_active_copy()?;
            }
        }
        if item.is_empty() {
            return Ok(());
        }
        let named = Named { references: vec![item.to_owned()], ..Default::default() };
        let answer = self.select_on_sheets(&named, "", &Look { zoom: false, at: None, within: None }, false)?.ok_or(LOST)?;
        if !answer.lost.references.is_empty() {
            return Err(format!("Not in the schematic: {item}"));
        }
        let sheet = self.sheets.get_mut(&EditorMode::Schematic).ok_or(LOST)?;
        let chosen = sheet.tools.ordered().into_iter().map(Address::Id).collect();
        sheet.go_to(chosen)
    }
    /// The library file of `Lib:Name`, by the project's tables and KiCad's own.
    fn library_part(&self, id: &str, symbol: bool, cx: &App) -> Option<PathBuf> {
        let (library, name) = id.split_once(':')?;
        let project = self.project.read(cx).project().map(|p| p.directory().to_owned());
        let folder = project.or_else(|| self.sheets.values().next()?.doc.path().parent().map(Path::to_owned));
        if !symbol {
            let files = crate::engine::footprint_files(folder.as_deref().unwrap_or(Path::new(".")));
            return files.into_iter().find(|f| f.0 == id).map(|f| f.1);
        }
        let found = symbol_browser::discover_libraries(folder.as_deref()).into_iter().find(|l| l.nickname == library)?;
        let file = if found.path.is_dir() { found.path.join(format!("{name}.kicad_sym")) } else { found.path };
        file.is_file().then_some(file)
    }

    // SelectItems

    pub(super) fn route_select(&mut self, request: IpcEnvelope, window: &mut Window, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let kind = params["kind"].as_u64().unwrap_or(0);
        let mut panes = page(kind).map_or(vec![], |mode| self.panes_with(mode, cx));
        if panes.is_empty() {
            // KiCad's answer when no editor takes the request.
            return refuse(request, (5, "no such editor is open".into()));
        }
        // What was asked for before and still waits for its nets does not come after this, in no pane.
        if kind != 1 {
            self.group.asked.set(self.group.asked.get() + 1);
            // A pane that it has taken to another sheet goes back first.
            self.back_from_search(None, cx);
            for other in self.other_panes() {
                other.update(cx, |p, cx| p.back_from_search(None, cx));
            }
        }
        let first = panes.remove(0);
        // With no names nothing can be missing.
        let nameless = ["references", "nets", "pins", "ids"].iter().all(|key| params[*key].as_array().is_none_or(|n| n.is_empty()));
        if nameless {
            panes.clear();
        } else if !panes.is_empty() {
            panes.push(first.clone());
        }
        let seen = panes.iter().map(|p| (p.entity_id(), if p.entity_id() == self.id() { self.chosen_on_sheet() } else { p.read(cx).chosen_on_sheet() })).collect();
        let turn = Turn { number: self.group.asked.get(), after: panes, seen };
        if first.entity_id() == self.id() {
            return self.select_items(request, kind, turn, cx);
        }
        window.defer(cx, move |_, cx| first.update(cx, |p, cx| p.select_items(request, kind, turn, cx)));
    }
    /// The panes that have this editor in the order of `pane_with`: those that show it first, and among them the one
    /// the person is in.
    fn panes_with(&self, mode: EditorMode, cx: &mut Context<Self>) -> Vec<Entity<Self>> {
        let active = self.group.active.get();
        let rank = |pane: &Self, id| (pane.sheets.contains_key(&mode) || pane.libraries.contains_key(&mode)).then(|| (pane.mode() == mode, id == active));
        let own = rank(self, self.id()).map(|r| (r, cx.entity()));
        let mut all: Vec<_> = own.into_iter().chain(self.other_panes().into_iter().rev().filter_map(|p| Some((rank(p.read(cx), p.entity_id())?, p)))).collect();
        all.sort_by_key(|p| std::cmp::Reverse(p.0));
        all.into_iter().map(|p| p.1).collect()
    }
    /// The next pane that is still there takes the request.
    fn hand_on(&self, request: IpcEnvelope, kind: u64, mut turn: Turn, cx: &mut Context<Self>) {
        let open = self.group.editors();
        turn.after.retain(|p| open.contains(p));
        if turn.after.is_empty() {
            return refuse(request, (5, "the editor was closed".into()));
        }
        let next = turn.after.remove(0);
        cx.defer(move |cx| next.update(cx, |p, cx| p.select_items(request, kind, turn, cx)));
    }
    fn select_items(&mut self, request: IpcEnvelope, kind: u64, turn: Turn, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let mode = if kind == 1 { EditorMode::Pcb } else { EditorMode::Schematic };
        if self.modal() || self.at_work(mode) {
            return refuse(request, (7, actions::OCCUPIED.into()));
        }
        let list = |key: &str| params[key].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_owned)).collect();
        let named = Named { references: list("references"), nets: list("nets"), pins: list("pins"), ids: list("ids") };
        let look = Look {
            zoom: params["zoom"] == true,
            at: serde_json::from_value(params["at"].clone()).ok(),
            within: serde_json::from_value(params["within"].clone()).ok(),
        };
        let wanted = params["sheet"].as_str().unwrap_or_default().to_owned();
        if kind != 1 {
            let now = self.chosen_on_sheet();
            if self.group.asked.get() != turn.number || turn.seen.iter().any(|(pane, was)| *pane == self.id() && *was != now) {
                return refuse(request, (9, SUPERSEDED.into()));
            }
            if !named.nets.is_empty() {
                return self.select_later(request, kind, named, wanted, look, turn, cx);
            }
        }
        let only_if = !turn.after.is_empty();
        let done = if kind == 1 { self.select_on_board(&named, &look, only_if) } else { self.select_on_sheets(&named, &wanted, &look, only_if) };
        self.done(request, kind, done.map_err(|why| (9, why)), turn, cx);
    }
    /// Answers, or lets the next pane look when there was nothing here or it could not be looked up.
    fn done(&mut self, request: IpcEnvelope, kind: u64, done: Result<Option<Answer>, Refused>, turn: Turn, cx: &mut Context<Self>) {
        match done {
            Ok(Some(answer)) => self.selected(request, kind, Ok(answer), cx),
            Ok(None) => self.hand_on(request, kind, turn, cx),
            Err((9, why)) if !turn.after.is_empty() && why != SUPERSEDED => self.hand_on(request, kind, turn, cx),
            Err(why) => refuse(request, why),
        }
    }
    /// Back to the sheet that was on show before a host's search, unless something was chosen since or another request
    /// than this one went on.
    fn back_from_search(&mut self, number: Option<u64>, cx: &mut Context<Self>) {
        const MODE: EditorMode = EditorMode::Schematic;
        let Some((_, from, chosen)) = self.names.went.take_if(|w| number.is_none_or(|n| n == w.0)) else { return };
        if self.modal() || self.at_work(MODE) || self.chosen_on_sheet() != chosen {
            return;
        }
        let now = self.hierarchy.active_path.clone();
        let back = self.show_copy_at(&from, &now);
        self.say(back);
        self.told(MODE);
        if self.mode() == MODE {
            self.sync();
        }
        cx.notify();
    }
    /// What a host selected before goes, also from sheets that are not on show, unless it was changed there since.
    /// Whether that was so on the one on show.
    fn drop_hosted(&mut self, mode: EditorMode, shown: bool) -> bool {
        let hosted = &mut self.names.hosted;
        let mut drop = |sheet: &mut Sheet| {
            let Some((_, was)) = hosted.remove(sheet.doc.path()) else { return false };
            if sheet.standing_out() != was || sheet.point_out(vec![], &[]).is_err() {
                return false;
            }
            if mode == EditorMode::Pcb {
                sheet.highlight_mem.highlight_explicit_many(&[]);
            }
            true
        };
        if mode == EditorMode::Schematic {
            self.parked_schematics.values_mut().for_each(|s| _ = drop(s));
        }
        shown && self.sheets.get_mut(&mode).is_some_and(drop)
    }
    /// Before each drawing: what a host selected goes when another copy of its sheet is on show, before a person can
    /// choose something there, and when it could not go before for the tool in hand.
    pub(super) fn end_hosted(&mut self) {
        for mode in [EditorMode::Pcb, EditorMode::Schematic] {
            let over = self.names.over.contains(&mode);
            let Some(sheet) = self.sheets.get(&mode) else { continue };
            let moved = self.names.hosted.get(sheet.doc.path()).is_some_and(|h| h.0 != events::told_on(mode, sheet, &self.hierarchy));
            if !over && !moved || self.modal() || self.at_work(mode) {
                continue;
            }
            self.names.over.retain(|m| *m != mode);
            if self.drop_hosted(mode, true) {
                self.ui.layers.highlighted_net = None;
                if over {
                    self.told(mode);
                }
                if self.mode() == mode {
                    self.sync();
                }
            }
        }
    }
    /// The host's selection is in another pane now.
    fn give_up_hosted(&mut self, mode: EditorMode, cx: &mut Context<Self>) {
        let free = !self.modal() && !self.at_work(mode);
        if !free && !self.names.over.contains(&mode) {
            self.names.over.push(mode);
        }
        if !self.drop_hosted(mode, free) {
            return;
        }
        self.ui.layers.highlighted_net = None;
        self.told(mode);
        if self.mode() == mode {
            self.sync();
        }
        cx.notify();
    }
    fn selected(&mut self, request: IpcEnvelope, kind: u64, done: Result<Answer, Refused>, cx: &mut Context<Self>) {
        let mode = if kind == 1 { EditorMode::Pcb } else { EditorMode::Schematic };
        // The host is not told of what it selected itself.
        self.told(mode);
        if self.mode() == mode {
            self.sync();
        }
        match done {
            Ok(answer) => {
                self.names.over.retain(|m| *m != mode);
                // With only the plan shown a board keeps what the person has chosen on it, but not what the host had.
                let planning = mode == EditorMode::Pcb && self.ui.plan.is_open && self.ui.plan.alone;
                if self.drop_hosted(mode, planning) {
                    self.ui.layers.highlighted_net = None;
                    self.told(mode);
                    if self.mode() == mode {
                        self.sync();
                    }
                }
                if let Some(sheet) = self.sheets.get(&mode).filter(|_| !planning) {
                    let on = events::told_on(mode, sheet, &self.hierarchy);
                    self.names.hosted.insert(sheet.doc.path().to_path_buf(), (on, sheet.standing_out()));
                }
                for other in self.other_panes() {
                    cx.defer(move |cx| other.update(cx, |p, cx| p.give_up_hosted(mode, cx)));
                }
                request.reply_ok(answer.say(kind));
            }
            Err(why) => refuse(request, why),
        }
        cx.notify();
    }
    /// On which sheets nets are is read on another thread, and so are the names on the sheet that is shown for them.
    /// The host gets its answer after that, also when something else has been selected by then.
    fn select_later(&mut self, request: IpcEnvelope, kind: u64, named: Named, wanted: String, look: Look, turn: Turn, cx: &mut Context<Self>) {
        let (number, only_if) = (turn.number, !turn.after.is_empty());
        cx.spawn(async move |this, cx| {
            let done = Self::select_nets(&this, number, request.until(), &named, &wanted, &look, only_if, cx).await;
            let mut request = Some((request, turn));
            let _ = this.update(cx, |p, cx| {
                p.leave_net_list();
                if matches!(done, Ok(Some(_))) {
                    p.names.went.take_if(|w| w.0 == number);
                } else {
                    p.back_from_search(Some(number), cx);
                }
                let (request, turn) = request.take().unwrap();
                p.done(request, kind, done, turn, cx);
            });
            if let Some((request, _)) = request {
                refuse(request, (5, "the editor was closed".into()));
            }
        })
        .detach();
    }
    async fn select_nets(this: &WeakEntity<Self>, number: u64, until: Instant, named: &Named, wanted: &str, look: &Look, only_if: bool, cx: &mut gpui::AsyncApp) -> Result<Option<Answer>, Refused> {
        let failed = |why: String| (9, why);
        let gone = |_| (5, "the editor was closed".to_owned());
        let mut seen = this.update(cx, |p, _| p.show_active_copy().map(|()| p.chosen_on_sheet())).map_err(gone)?.map_err(failed)?;
        for search in 0..5 {
            let mut again = search == 0;
            while !this.update(cx, |p, cx| p.still(number, until, &seen).and_then(|()| p.net_list_read(again, cx).map_err(failed))).map_err(gone)?? {
                again = false;
                cx.background_executor().timer(Duration::from_millis(15)).await;
            }
            let (found, nets, tries, read) = this.update(cx, |p, _| p.sheets_for(named, wanted)).map_err(gone)?.map_err(failed)?;
            if only_if && found.answer.found.is_empty() {
                return Ok(None);
            }
            // The list has more than can stand out on a sheet: a pin that nothing is connected to.
            for (at, net) in tries {
                seen = this.update(cx, |p, _| {
                    p.still(number, until, &seen)?;
                    let now = p.hierarchy.active_path.clone();
                    let from = p.sheets.get(&EditorMode::Schematic).map(|s| (s.doc.path().to_path_buf(), now.clone()));
                    // What the host selected there before does not come back.
                    p.drop_hosted(EditorMode::Schematic, true);
                    p.show_copy_at(&found.places[at], &now).map_err(failed)?;
                    // The window can be drawn before the rest is done, and that would tell the host of this sheet.
                    p.told(EditorMode::Schematic);
                    let chosen = p.chosen_on_sheet();
                    let from = p.names.went.take().filter(|w| w.0 == number).map(|w| w.1).or(from);
                    p.names.went = from.map(|from| (number, from, chosen.clone()));
                    Ok(chosen)
                }).map_err(gone)??;
                let mut again = true;
                while !this.update(cx, |p, cx| p.still(number, until, &seen).and_then(|()| p.sheet_names_read(again, cx).map_err(failed))).map_err(gone)?? {
                    again = false;
                    cx.background_executor().timer(Duration::from_millis(15)).await;
                }
                let on = net.is_none_or(|net| this.update(cx, |p, _| {
                    p.sheets.get_mut(&EditorMode::Schematic).is_some_and(|s| nets[net].iter().any(|n| s.doc.net_items(n).is_ok_and(|i| !i.is_empty())))
                }).unwrap_or(false));
                if on {
                    break;
                }
            }
            // A sheet may have been changed since the list was read, also in another pane: then it is all looked up again.
            let mut found = Some((found, nets));
            loop {
                let done = this.update(cx, |p, cx| {
                    p.still(number, until, &seen)?;
                    let known = p.net_list_read(false, cx).map_err(failed)? && p.sheet_names_read(false, cx).map_err(failed)?;
                    if !known {
                        return Ok(None);
                    }
                    let same = p.net_list_marks() == read;
                    let (found, nets) = found.take().unwrap();
                    Ok(Some(if same { Some(p.stand_out(found, nets, look).map_err(failed)?) } else { None }))
                }).map_err(gone)??;
                match done {
                    None => cx.background_executor().timer(Duration::from_millis(15)).await,
                    Some(None) => break,
                    Some(Some(answer)) => return Ok(Some(answer)),
                }
            }
        }
        Err((9, "The schematic was changed again and again meanwhile".into()))
    }
    /// What is shown and chosen in the schematic.
    fn chosen_on_sheet(&self) -> Chosen {
        let (items, pins, lit) = self.sheets.get(&EditorMode::Schematic).map(|s| (s.tools.ordered(), s.pins_chosen(), s.lit_for.clone())).unwrap_or_default();
        (self.hierarchy.tree.as_ref().map(|t| t.root_file.clone()), self.hierarchy.active_path.clone(), items, pins, lit)
    }
    /// Whether what a host asked for as the `number`th can go on.
    fn still(&mut self, number: u64, until: Instant, seen: &Chosen) -> Result<(), Refused> {
        if self.modal() || self.at_work(EditorMode::Schematic) {
            return Err((7, actions::OCCUPIED.into()));
        }
        if self.group.asked.get() != number || self.chosen_on_sheet() != *seen {
            return Err((9, SUPERSEDED.into()));
        }
        // The host does not wait for ever, and nothing is selected for it after that.
        if Instant::now() > until {
            return Err((9, "The nets could not be looked up in time".into()));
        }
        Ok(())
    }
    /// `None` when nothing of it is there and it is only to be selected if something is.
    fn select_on_board(&mut self, named: &Named, look: &Look, only_if: bool) -> Result<Option<Answer>, String> {
        // The plan has the selection while only it is shown.
        let planning = self.ui.plan.is_open && self.ui.plan.alone;
        let sheet = self.sheets.get_mut(&EditorMode::Pcb).ok_or(LOST)?;
        let (mut answer, mut items) = (Answer::default(), vec![]);
        for name in &named.references {
            match sheet.footprint(name) {
                Some(id) => {
                    items.push(Address::Id(id));
                    answer.found.references.push(name.clone());
                }
                None => answer.lost.references.push(name.clone()),
            }
        }
        for name in &named.pins {
            let pads = name.rsplit_once('.').and_then(|(part, number)| {
                let part = sheet.footprint(part)?;
                sheet.doc.with_number(part, number).ok()
            });
            let pads = pads.unwrap_or_default();
            if pads.is_empty() { &mut answer.lost.pins } else { &mut answer.found.pins }.push(name.clone());
            items.extend(pads.into_iter().map(Address::Id));
        }
        for name in &named.nets {
            let on = !name.is_empty() && !sheet.doc.net_items(name)?.is_empty();
            if on { &mut answer.found.nets } else { &mut answer.lost.nets }.push(name.clone());
        }
        for id in &named.ids {
            // Only by its UUID: a reference is not an id.
            let item = sheet.doc.find(id).ok().filter(|&i| sheet.doc.uuid(i).is_ok_and(|u| u.eq_ignore_ascii_case(id)));
            let there = item.is_some() || !id.contains('.') && sheet.doc.child(id).is_ok();
            if there {
                items.push(item.map_or_else(|| Address::Name(id.clone()), Address::Id));
            }
            if there { &mut answer.found.ids } else { &mut answer.lost.ids }.push(id.clone());
        }
        if only_if && answer.found.is_empty() {
            return Ok(None);
        }
        let nets = &answer.found.nets;
        if planning {
            let order = sheet.tools.ordered();
            let was = (sheet.scene.selected.clone(), sheet.children.clone(), sheet.scene.highlighted.clone(), sheet.scene.lit_nets.clone(), sheet.lit_for.clone());
            let bounds = sheet.point_out(items, nets);
            (sheet.scene.selected, sheet.children, sheet.scene.highlighted, sheet.scene.lit_nets, sheet.lit_for) = was;
            // With its order: pack, align and swap go by what was selected first.
            sheet.tools.choose(&order);
            sheet.look_at(look, bounds?, 1.);
            return Ok(Some(answer));
        }
        let bounds = sheet.point_out(items, nets)?;
        sheet.highlight_mem.highlight_explicit_many(nets);
        sheet.look_at(look, bounds, 1.);
        self.ui.layers.highlighted_net = nets.first().cloned();
        Ok(Some(answer))
    }

    /// One sheet is shown: the one asked for, or else the one of the first item found. Only what is on it is selected.
    fn select_on_sheets(&mut self, named: &Named, wanted: &str, look: &Look, only_if: bool) -> Result<Option<Answer>, String> {
        let found = self.find_on_sheets(named, wanted)?;
        if only_if && found.answer.found.is_empty() {
            return Ok(None);
        }
        self.show_active_copy()?;
        if let Some(at) = found.asked.or(found.last) {
            let now = self.hierarchy.active_path.clone();
            self.show_copy_at(&found.places[at], &now)?;
        }
        self.stand_out(found, vec![], look).map(Some)
    }
    fn find_on_sheets(&mut self, named: &Named, wanted: &str) -> Result<Found, String> {
        // Nets are not looked for in the files.
        let files = !(named.references.is_empty() && named.pins.is_empty() && named.ids.is_empty());
        let sheets = if files { self.sheets_now()? } else { vec![] };
        let none = Sexpr::List(vec![]);
        let tree = self.hierarchy.tree.as_ref().ok_or(LOST)?;
        let sheet = |n: &SheetNode| if files { Some(&sheets.iter().find(|s| s.0 == n.file)?.1) } else { Some(&none) };
        let nodes: Vec<(&SheetNode, &Sexpr)> = tree.nodes.iter().filter_map(|n| Some((n, sheet(n)?))).collect();
        let copies: Vec<(String, &Sexpr)> = nodes.iter().map(|(n, sheet)| (tree.kicad_instance_path(n), *sheet)).collect();
        let places: Vec<(PathBuf, String)> = nodes.iter().map(|(n, _)| (n.file.clone(), n.instance_path.clone())).collect();
        let mut answer = Answer::default();
        let [hits, by_id] = look_up(&tree.project(), &copies, named, &mut answer);
        let asked = copy_named(&places, &copies, wanted).or(hits.first().map(|h| h.0));
        let last = by_id.first().map(|h| h.0).or_else(|| places.iter().position(|p| p.1 == self.hierarchy.active_path));
        Ok(Found { places, hits, by_id, answer, asked, last })
    }
    /// What each net asked for is called here, the sheets to try, each with the net that is to be on it, and what the
    /// list was read from.
    fn sheets_for(&mut self, named: &Named, wanted: &str) -> Result<(Found, Vec<Vec<String>>, Vec<(usize, Option<usize>)>, crate::engine::net_tree::SheetMarks), String> {
        let mut found = self.find_on_sheets(named, wanted)?;
        let list = &self.navigator.nets;
        let mut nets: Vec<Vec<String>> = vec![];
        for name in &named.nets {
            let on: Vec<String> = list.keys().filter(|n| !name.is_empty() && alike(n, name)).cloned().collect();
            if on.is_empty() { &mut found.answer.lost.nets } else { &mut found.answer.found.nets }.push(name.clone());
            nets.extend((!on.is_empty()).then_some(on));
        }
        // As in KiCad a net asked for earlier goes before a sheet that comes earlier.
        let with = |net: &[String]| -> Vec<usize> {
            let copies: HashSet<&str> = net.iter().filter_map(|n| list.get(n)).flatten().map(|s| s.copy.as_str()).collect();
            (0..found.places.len()).filter(|&at| copies.contains(found.places[at].1.as_str())).collect()
        };
        let tries = match found.asked {
            Some(at) => vec![(at, None)],
            None => nets.iter().enumerate().flat_map(|(i, net)| with(net).into_iter().map(move |at| (at, Some(i)))).chain(found.last.map(|at| (at, None))).collect(),
        };
        Ok((found, nets, tries, self.net_list_marks()))
    }
    /// Selects what is on the sheet that is shown now, and lights the nets there.
    fn stand_out(&mut self, found: Found, nets: Vec<Vec<String>>, look: &Look) -> Result<Answer, String> {
        let Found { places, hits, by_id, answer, .. } = found;
        let shown = places.iter().position(|p| p.1 == self.hierarchy.active_path);
        let project = self.hierarchy.tree.as_ref().map(|t| t.project()).unwrap_or_default();
        let sheet = self.sheets.get_mut(&EditorMode::Schematic).ok_or(LOST)?;
        let mut items: Vec<Address> = hits.into_iter().chain(by_id).filter(|h| Some(h.0) == shown).map(|h| Address::Name(h.1)).collect();
        let mut on: Vec<String> = vec![];
        let mut pins = None;
        for net in nets.into_iter().flatten() {
            let of = sheet.doc.net_items(&net)?;
            if of.is_empty() {
                continue;
            }
            on.push(net);
            // A part is on many nets, so of a part only the pins on this one are selected, as in KiCad.
            if pins.is_none() {
                let tree = crate::editors::sexpr::parse(&sheet.doc.text()?).map_err(|e| e.to_string())?;
                pins = Some((tree, sheet.doc.nets_of_pins()?));
            }
            let (tree, (copy, of_pins)) = pins.as_ref().expect("just read");
            let mut symbols = vec![];
            for &id in &of {
                if sheet.doc.kind(id).is_ok_and(|k| k.0 == "symbol") {
                    symbols.extend(sheet.doc.uuid(id));
                }
            }
            for name in pins_named(tree, &project, copy, &|symbol, part, number| of_pins.get(Some(copy), symbol, part, number) == on.last(), &symbols) {
                if !items.iter().any(|i| matches!(i, Address::Name(n) if *n == name)) {
                    items.push(Address::Name(name));
                }
            }
            items.extend(of.into_iter().filter(|&id| sheet.doc.kind(id).is_ok_and(|k| k.0 != "symbol" && k.0 != "sheet")).map(Address::Id));
        }
        // A pin is selected on its own, as by a click.
        items = items.into_iter().flat_map(|i| {
            let pins = match &i {
                Address::Name(name) => name.split_once('.').and_then(|(part, number)| {
                    let part = sheet.doc.find(part).ok()?;
                    sheet.doc.with_number(part, number).ok()
                }),
                Address::Id(_) => None,
            };
            match pins.filter(|p| !p.is_empty()) {
                Some(pins) => pins.into_iter().map(Address::Id).collect(),
                None => vec![i],
            }
        }).collect();
        // One that the engine does not know would leave all of them out.
        items.retain(|i| match i {
            Address::Name(name) => sheet.doc.find(name).is_ok() || sheet.doc.child(name).is_ok(),
            Address::Id(_) => true,
        });
        let bounds = sheet.point_out(items, &on)?;
        sheet.look_at(look, bounds, 2.54);
        self.ui.layers.highlighted_net = on.into_iter().next();
        Ok(answer)
    }
    fn show_copy_at(&mut self, (file, copy): &(PathBuf, String), now: &str) -> Result<(), String> {
        if copy == now {
            return Ok(());
        }
        self.activate_schematic_sync(file, Some(copy))?;
        self.show_active_copy()
    }
}

/// Of an editor that is not open, or has no file.
fn blank(kind: u64) -> Frame {
    Frame { kind: kind as u8, document: String::new(), title: String::new(), modified: false, shown: false, files: vec![], guest_id: 0 }
}
pub(super) fn gerber_frame(view: &GerbView, id: EntityId, shown: bool) -> Frame {
    let path = view.path();
    let document = if path.as_os_str().is_empty() { String::new() } else { path.display().to_string() };
    Frame {
        kind: 7,
        document,
        title: format!("{} — Gerber Viewer", view.title()),
        modified: false,
        shown,
        files: view.loaded_files(),
        guest_id: id.as_u64(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr;
    use core::prelude::v1::test;

    #[test]
    fn items_are_found_on_the_copy_that_has_them() {
        let part = |uuid: &str, first: &str, second: &str, unit: u8| format!(
            r#"(symbol (lib_id "L:Dual") (unit {unit}) (uuid "{uuid}") (property "Reference" "U9")
                (instances (project "p" (path "/r/a" (reference "{first}") (unit {unit})) (path "/r/b" (reference "{second}") (unit {unit})))))"#);
        let library = r#"(lib_symbols (symbol "L:Dual" (symbol "Dual_0_1" (pin power_in line (number "8")))
            (symbol "Dual_1_1" (pin input line (number "1"))) (symbol "Dual_2_1" (pin input line (number "5")))))"#;
        let sub = sexpr::parse(&format!("(kicad_sch {library} {} {} (wire (uuid \"w\")))", part("s1", "U1", "U2", 1), part("s2", "U3", "U1", 2))).unwrap();
        let copies = [("/r/a".to_owned(), &sub), ("/r/b".to_owned(), &sub)];
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let look = |references: &[&str], pins: &[&str], ids: &[&str]| {
            let mut answer = Answer::default();
            let hits = look_up("p", &copies, &Named { references: list(references), nets: vec![], pins: list(pins), ids: list(ids) }, &mut answer);
            (hits, answer)
        };
        let (hits, answer) = look(&["U1", "U9"], &[], &["W", "none"]);
        // U9 is only what the file says for no copy in particular.
        assert_eq!(hits, [vec![(0, "s1".into()), (1, "s2".into())], vec![(0, "W".into()), (1, "W".into())]]);
        assert_eq!((answer.found.references, answer.lost.references, answer.lost.ids), (list(&["U1"]), list(&["U9"]), list(&["none"])));
        // Pin 5 is on the second unit, and pin 8 on both.
        let (hits, answer) = look(&[], &["U1.5", "U1.8", "U1.77", "U1"], &[]);
        assert_eq!(hits[0], [(1, "s2.5".into()), (0, "s1.8".into()), (1, "s2.8".into())]);
        // The pins of a net are those of the part as it is called on that copy, and on the unit that has them.
        let pins = |_: &str, part: &str, number: &str| matches!((part, number), ("U1", "5" | "8") | ("U3", "1"));
        assert_eq!(pins_named(&sub, "p", "/r/a", &pins, &[]), ["s1.8"]);
        assert_eq!(pins_named(&sub, "p", "/r/b", &pins, &[]), ["s2.8", "s2.5"]);
        // On a copy that a part has no entry for it is called as on the nearest one, not as the file says.
        let named = Named { references: list(&["U1", "U3", "U9"]), ..Named::default() };
        let hits = look_up("p", &[("/r/c".to_owned(), &sub)], &named, &mut Answer::default());
        assert_eq!(hits[0], [(0, "s1".into()), (0, "s2".into())]);
        assert_eq!(pins_named(&sub, "p", "/r/c", &pins, &[]), ["s1.8"]);
        let power = sexpr::parse(r##"(kicad_sch (lib_symbols (symbol "power:GND" (symbol "GND_0_1" (pin power_in line (number "1")))))
            (symbol (lib_id "power:GND") (unit 1) (uuid "g1") (property "Reference" "#PWR01") (pin "1" (uuid "p1")))
            (symbol (lib_id "power:GND") (unit 1) (uuid "g2") (property "Reference" "#PWR02") (pin "1" (uuid "p2"))))"##).unwrap();
        assert_eq!(pins_named(&power, "p", "/", &pins, &["g2".into()]), ["g2.1"]);
        let places = [(PathBuf::new(), "/".to_owned()), (PathBuf::new(), "/b".into())];
        let at = |path: &str| copy_named(&places, &copies, path);
        assert_eq!([at("/"), at("/r/a"), at("/r/b/"), at(""), at("/b"), at("/x")], [Some(0), Some(0), Some(1), None, None, None]);
        assert_eq!((answer.found.pins, answer.lost.pins), (list(&["U1.5", "U1.8"]), list(&["U1.77", "U1"])));
    }

    #[test]
    fn a_net_is_named_as_people_write_it() {
        assert!(alike("GND", "GND") && alike("/GND", "GND") && alike("GND", "/GND"));
        assert!(!alike("/a/GND", "GND") && !alike("GND", "GNDA") && !alike("//GND", "GND"));
    }

    #[test]
    fn a_selection_put_back_keeps_its_order() {
        let mut tools = crate::editors::tools::Tools::default();
        tools.choose(&[2, 1]);
        let order = tools.ordered();
        tools.choose(&[1]);
        tools.choose(&order);
        assert_eq!(tools.ordered(), [2, 1]);
    }

    #[test]
    fn an_area_asked_for_fills_the_view() {
        assert_eq!(roomy([0., 0., 10., 5.], 1.), [-3., -3., 13., 8.]);
        let [x, y, r, b] = exactly([0., 0., 100., 50.]);
        assert!(((r - x) / 0.9 - 100.).abs() < 1e-9 && ((b - y) / 0.9 - 50.).abs() < 1e-9);
        assert_eq!(((x + r) / 2., (y + b) / 2.), (50., 25.));
    }

    #[cfg(unix)]
    #[test]
    fn tree_engine_keys_rebase_root_dir_symlink_while_preserving_child_symlink() {
        use crate::editors::schematic_hierarchy::HierarchyTree;
        use crate::engine::agents::exact_doc_key;
        use std::os::unix::fs::symlink;

        let base = std::env::temp_dir().join(format!(
            "kb-tree-keys-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let real_dir = base.join("real");
        let alias_dir = base.join("alias");
        std::fs::create_dir_all(&real_dir).unwrap();
        let real_root = real_dir.join("Root.kicad_sch");
        let real_child = real_dir.join("child.kicad_sch");
        let real_link = real_dir.join("link.kicad_sch");
        let root_src = r#"(kicad_sch (version 20250114) (generator "eeschema") (uuid "11111111-1111-4111-8111-111111111111")
  (sheet (at 10 10) (size 20 20) (uuid "22222222-2222-4222-8222-222222222222")
    (property "Sheetname" "Link" (at 10 9 0))
    (property "Sheetfile" "link.kicad_sch" (at 10 31 0))))"#;
        let child_src = r#"(kicad_sch (version 20250114) (generator "eeschema") (uuid "33333333-3333-4333-8333-333333333333"))"#;
        std::fs::write(&real_root, root_src).unwrap();
        std::fs::write(&real_child, child_src).unwrap();
        symlink(&real_child, &real_link).unwrap();
        symlink(&real_dir, &alias_dir).unwrap();

        let alias_root = alias_dir.join("Root.kicad_sch");
        let tree = HierarchyTree::from_root(&alias_root).unwrap();

        let mut keys = std::collections::HashSet::new();
        insert_tree_engine_keys(&tree, &mut keys);
        let canon_real_dir = real_dir.canonicalize().unwrap();
        assert!(keys.contains(&exact_doc_key(&canon_real_dir.join("Root.kicad_sch"))));
        assert!(keys.contains(&exact_doc_key(&canon_real_dir.join("link.kicad_sch"))));
        assert!(!keys.contains(&exact_doc_key(&canon_real_dir.join("child.kicad_sch"))));

        let _ = std::fs::remove_dir_all(&base);
    }
}
