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
    let name = symbol.get("lib_name").or(symbol.get("lib_id")).map(|n| n.arg(0)).unwrap_or_default();
    let drawn = sheet.get("lib_symbols").and_then(|l| l.all("symbol").find(|s| s.arg(0) == name));
    let Some(drawn) = drawn else {
        return symbol.all("pin").any(|p| p.arg(0) == number);
    };
    drawn.all("symbol").any(|part| {
        let name = part.arg(0);
        let of = name.rsplitn(3, '_').nth(1).unwrap_or_default();
        (of == "0" || of == unit) && part.all("pin").any(|p| p.get("number").is_some_and(|n| n.arg(0) == number))
    })
}

/// A net as people write it: "GND" is also the local "/GND", and the other way round.
fn alike(net: &str, name: &str) -> bool {
    net == name || net.strip_prefix('/') == Some(name) || name.strip_prefix('/') == Some(net)
}

/// What gives a net its name can be on this sheet: a label, a power symbol or the part it is called after.
fn may_name(sheet: &Sexpr, copy: &str, net: &str) -> bool {
    let plain = find::plain(net);
    let last = plain.rsplit('/').next().unwrap_or_default();
    let says = |text: String| {
        let text = find::plain(&text);
        !text.is_empty() && (text == last || alike(&plain, &text) || plain.ends_with(&format!("/{text}")))
    };
    let after = plain.split_once("-(").map(|(_, part)| part);
    sheet.items().iter().any(|item| match item.key() {
        "label" | "global_label" | "hierarchical_label" => says(item.arg(0)),
        "symbol" => {
            let (reference, _) = placed(item, copy);
            if reference.starts_with('#') {
                item.all("property").any(|p| p.arg(0) == "Value" && says(p.arg(1)))
            } else {
                after.is_some_and(|a| a.strip_prefix(reference.as_str()).is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_digit())))
            }
        }
        _ => false,
    })
}

/// The net can be on this sheet: by its name, by a pin on it, or by way of the sheets below, whose pins can have
/// any other name than the net.
fn may_have(sheet: &Sexpr, copy: &str, net: &str, pins: &[(String, String)]) -> bool {
    may_name(sheet, copy, net)
        || sheet.all("sheet").any(|below| below.get("pin").is_some())
        || sheet.all("symbol").any(|symbol| {
            let (reference, unit) = placed(symbol, copy);
            pins.iter().any(|(part, number)| *part == reference && has_pin(sheet, symbol, &unit, number))
        })
}

/// The reference and the unit of a symbol on one copy of its sheet.
fn placed(symbol: &Sexpr, copy: &str) -> (String, String) {
    let mut paths = symbol.get("instances").into_iter().flat_map(|i| i.all("project")).flat_map(|p| p.all("path"));
    let own = paths.find(|p| p.arg(0) == copy);
    let of = |key: &str| own.and_then(|p| p.get(key)).or(symbol.get(key)).map(|v| v.arg(0));
    let reference = own.and_then(|p| p.get("reference")).map(|r| r.arg(0));
    let reference = reference.or_else(|| symbol.all("property").find(|p| p.arg(0) == "Reference").map(|p| p.arg(1)));
    (reference.unwrap_or_default(), of("unit").unwrap_or_else(|| "1".into()))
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

/// The copy that a host calls `path`: KiCad's path of it, or `/` for the first sheet.
fn copy_named(places: &[(PathBuf, String)], copies: &[(String, &Sexpr)], path: &str) -> Option<usize> {
    let path = if path.len() > 1 { path.trim_end_matches('/') } else { path };
    copies.iter().position(|c| c.0 == path).or_else(|| places.iter().position(|p| path == "/" && p.1 == "/"))
}

/// The parts and pins named on each copy of the sheets, by the place of the copy in `copies`, and the items named
/// by their ids. KiCad has the nets between them.
fn look_up(copies: &[(String, &Sexpr)], named: &Named, answer: &mut Answer) -> [Vec<(usize, String)>; 2] {
    let (mut hits, mut by_id) = (vec![], vec![]);
    let parts = |reference: &str| -> Vec<(usize, &Sexpr, String, String)> {
        let mut out = vec![];
        for (at, (copy, sheet)) in copies.iter().enumerate() {
            for symbol in sheet.all("symbol") {
                let (own, unit) = placed(symbol, copy);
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
    fn footprint(&mut self, reference: &str) -> Option<u64> {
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
    /// Selects these and has the nets stand out, both instead of what was, and returns where they are.
    fn point_out(&mut self, items: Vec<Address>, nets: &[String]) -> Result<Option<Rect>, String> {
        self.select(items)?;
        self.scene.selected = self.tools.selection.iter().copied().collect();
        let lit = self.lit_by(nets)?;
        self.light(lit);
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
    fn at_work(&self, mode: EditorMode) -> bool {
        self.plan_hand.is_some() && mode == EditorMode::Pcb || self.sheets.get(&mode).is_some_and(|s| s.tools.busy() || s.tools.turning().is_some())
    }
    /// The one Gerber view to be shown: the first there is (shown or parked).
    fn gerbers(&self, cx: &App) -> Option<(Entity<GerbView>, bool, Frame)> {
        self.group.gerbview().map(|(view, shown)| {
            let frame = gerber_frame(view.read(cx), view.entity_id(), shown);
            (view, shown, frame)
        })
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
                let (view, loaded, errors) = GerbView::open_files_entity(&files, cx);
                let theme = self.theme;
                view.update(cx, |v, cx| v.set_theme(theme, cx));
                let id = view.entity_id();
                cx.subscribe(&view, move |this, _, GerbViewEvent::Open { path, beside }: &GerbViewEvent, cx| {
                    this.open_from(id, path.clone(), *beside, cx);
                })
                .detach();
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                if show {
                    let group = self.group.clone();
                    let at = group.active.get();
                    let leaf = Leaf::Guest(Rc::new(view.clone()));
                    window.defer(cx, move |window, cx| {
                        group.put(at, false, leaf, cx);
                        group.focus(id, window, cx);
                    });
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
                return refuse(request, (9, "KiCad did not open the frame: open a Gerber file first".into()));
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
            Some(peer) => window.defer(cx, move |window, cx| peer.update(cx, |p, cx| p.show_frame(request, asked, window, cx))),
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
        let answer = self.select_on_sheets(&named, "", &Look { zoom: false, at: None, within: None })?;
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
        let place = page(kind).and_then(|mode| self.pane_with(mode, cx));
        match place {
            Some(Some(peer)) => window.defer(cx, move |_, cx| peer.update(cx, |p, cx| p.select_items(request, kind, cx))),
            Some(None) => self.select_items(request, kind, cx),
            // KiCad's answer when no editor takes the request.
            None => refuse(request, (5, "no such editor is open".into())),
        }
    }
    fn select_items(&mut self, request: IpcEnvelope, kind: u64, cx: &mut Context<Self>) {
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
        let done = if kind == 1 { self.select_on_board(&named, &look) } else { self.select_on_sheets(&named, params["sheet"].as_str().unwrap_or_default(), &look) };
        // The host is not told of what it selected itself.
        if let Some(sheet) = self.sheets.get(&mode) {
            self.chosen.insert(mode, sheet.tools.ordered());
        }
        if self.mode() == mode {
            self.sync();
        }
        match done {
            Ok(answer) => request.reply_ok(answer.say(kind)),
            Err(why) => refuse(request, (9, why)),
        }
        cx.notify();
    }
    fn select_on_board(&mut self, named: &Named, look: &Look) -> Result<Answer, String> {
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
            let pad = name.rsplit_once('.').and_then(|(part, number)| {
                let part = sheet.footprint(part)?;
                let address = format!("{}.{number}", sheet.doc.uuid(part).ok()?);
                sheet.doc.child(&address).is_ok().then_some(address)
            });
            match pad {
                Some(pad) => {
                    items.push(Address::Name(pad));
                    answer.found.pins.push(name.clone());
                }
                None => answer.lost.pins.push(name.clone()),
            }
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
        let nets = &answer.found.nets;
        if planning {
            let order = sheet.tools.ordered();
            let was = (sheet.scene.selected.clone(), sheet.children.clone(), sheet.scene.highlighted.clone(), sheet.scene.lit_nets.clone());
            let bounds = sheet.point_out(items, nets);
            (sheet.scene.selected, sheet.children, sheet.scene.highlighted, sheet.scene.lit_nets) = was;
            // With its order: pack, align and swap go by what was selected first.
            sheet.tools.choose(&order);
            sheet.look_at(look, bounds?, 1.);
            return Ok(answer);
        }
        let bounds = sheet.point_out(items, nets)?;
        sheet.highlight_mem.highlight_explicit_many(nets);
        sheet.look_at(look, bounds, 1.);
        self.ui.layers.highlighted_net = nets.first().cloned();
        Ok(answer)
    }

    /// One sheet is shown: the one asked for, or else the one of the first item found. Only what is on it is selected.
    fn select_on_sheets(&mut self, named: &Named, wanted: &str, look: &Look) -> Result<Answer, String> {
        let sheets = self.sheets_now()?;
        let tree = self.hierarchy.tree.as_ref().ok_or(LOST)?;
        let nodes: Vec<(&SheetNode, &Sexpr)> = tree.nodes.iter().filter_map(|n| Some((n, &sheets.iter().find(|s| s.0 == n.file)?.1))).collect();
        let copies: Vec<(String, &Sexpr)> = nodes.iter().map(|(n, sheet)| (tree.kicad_instance_path(n), *sheet)).collect();
        let places: Vec<(PathBuf, String)> = nodes.iter().map(|(n, _)| (n.file.clone(), n.instance_path.clone())).collect();
        let mut answer = Answer::default();
        let [hits, by_id] = look_up(&copies, named, &mut answer);

        self.show_active_copy()?;
        let all = if named.nets.is_empty() { vec![] } else { self.sheets.get_mut(&EditorMode::Schematic).ok_or(LOST)?.doc.all_nets()? };
        // What each name asked for means here, in the order asked.
        let mut nets: Vec<Vec<String>> = vec![];
        for name in &named.nets {
            let on: Vec<&String> = all.iter().filter(|n| !name.is_empty() && alike(n, name)).collect();
            if on.is_empty() { &mut answer.lost.nets } else { &mut answer.found.nets }.push(name.clone());
            nets.extend((!on.is_empty()).then(|| on.into_iter().cloned().collect()));
        }

        let asked = copy_named(&places, &copies, wanted).or(hits.first().map(|h| h.0));
        let before = self.hierarchy.active_path.clone();
        let here = places.iter().position(|p| p.1 == before);
        let last = by_id.first().map(|h| h.0).or(here);
        if let Some(at) = asked {
            self.show_copy_at(&places[at], &before)?;
        } else if nets.is_empty() {
            if let Some(at) = last {
                self.show_copy_at(&places[at], &before)?;
            }
        } else {
            // Which sheets have a net is only known of the one shown, so those that can have it are looked at in
            // their order. As in KiCad a net asked for earlier goes before a sheet that comes earlier.
            let mut done = false;
            'nets: for net in &nets {
                let doc = &mut self.sheets.get_mut(&EditorMode::Schematic).ok_or(LOST)?.doc;
                let pins = net.iter().map(|n| Ok((n, doc.pins_on(n)?))).collect::<Result<Vec<_>, String>>()?;
                let mut may: Vec<usize> = (0..copies.len()).filter(|&at| pins.iter().any(|(n, on)| may_have(copies[at].1, &copies[at].0, n, on))).collect();
                may.extend(here.filter(|h| !may.contains(h)));
                for at in may {
                    let now = self.hierarchy.active_path.clone();
                    self.show_copy_at(&places[at], &now)?;
                    let sheet = self.sheets.get_mut(&EditorMode::Schematic).ok_or(LOST)?;
                    if net.iter().any(|n| sheet.doc.net_items(n).is_ok_and(|i| !i.is_empty())) {
                        done = true;
                        break 'nets;
                    }
                }
            }
            if !done && let Some(at) = last {
                let now = self.hierarchy.active_path.clone();
                self.show_copy_at(&places[at], &now)?;
            }
        }
        let shown = places.iter().position(|p| p.1 == self.hierarchy.active_path);
        let sheet = self.sheets.get_mut(&EditorMode::Schematic).ok_or(LOST)?;
        let mut items: Vec<Address> = hits.into_iter().chain(by_id).filter(|h| Some(h.0) == shown).map(|h| Address::Name(h.1)).collect();
        // One that the engine does not know would leave all of them out.
        items.retain(|i| matches!(i, Address::Name(name) if sheet.doc.find(name).is_ok() || sheet.doc.child(name).is_ok()));
        let mut on = vec![];
        for net in nets.into_iter().flatten() {
            let of = sheet.doc.net_items(&net)?;
            if !of.is_empty() {
                on.push(net);
            }
            // A part is on many nets. Its pin stands out, and the part is not selected for it.
            items.extend(of.into_iter().filter(|&id| sheet.doc.kind(id).is_ok_and(|k| k.0 != "symbol" && k.0 != "sheet")).map(Address::Id));
        }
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
            let hits = look_up(&copies, &Named { references: list(references), nets: vec![], pins: list(pins), ids: list(ids) }, &mut answer);
            (hits, answer)
        };
        let (hits, answer) = look(&["U1", "U9"], &[], &["W", "none"]);
        // U9 is only what the file says for no copy in particular.
        assert_eq!(hits, [vec![(0, "s1".into()), (1, "s2".into())], vec![(0, "W".into()), (1, "W".into())]]);
        assert_eq!((answer.found.references, answer.lost.references, answer.lost.ids), (list(&["U1"]), list(&["U9"]), list(&["none"])));
        // Pin 5 is on the second unit, and pin 8 on both.
        let (hits, answer) = look(&[], &["U1.5", "U1.8", "U1.77", "U1"], &[]);
        assert_eq!(hits[0], [(1, "s2.5".into()), (0, "s1.8".into()), (1, "s2.8".into())]);
        let places = [(PathBuf::new(), "/".to_owned()), (PathBuf::new(), "/b".into())];
        let at = |path: &str| copy_named(&places, &copies, path);
        assert_eq!([at("/"), at("/r/a"), at("/r/b/"), at(""), at("/b"), at("/x")], [Some(0), Some(0), Some(1), None, None, None]);
        assert_eq!((answer.found.pins, answer.lost.pins), (list(&["U1.5", "U1.8"]), list(&["U1.77", "U1"])));
    }

    #[test]
    fn a_net_is_named_as_people_write_it() {
        assert!(alike("GND", "GND") && alike("/GND", "GND") && alike("GND", "/GND"));
        assert!(!alike("/a/GND", "GND") && !alike("GND", "GNDA") && !alike("//GND", "GND"));
        let sheet = sexpr::parse(r##"(kicad_sch (label "SDA") (global_label "A{slash}B")
            (symbol (property "Reference" "#PWR01") (property "Value" "+5V")) (symbol (property "Reference" "R1") (property "Value" "10k")))"##).unwrap();
        for net in ["/x/SDA", "SDA", "/SDA", "A{slash}B", "+5V", "Net-(R1-Pad1)", "unconnected-(R1-Pad2)"] {
            assert!(may_name(&sheet, "/r", net), "{net}");
        }
        for net in ["10k", "/SCL", "Net-(R12-Pad1)", "Net-(U1-Pad1)", ""] {
            assert!(!may_name(&sheet, "/r", net), "{net}");
        }
    }

    #[test]
    fn a_sheet_can_have_a_net_that_it_does_not_name() {
        let r1 = r#"(lib_symbols (symbol "D:R" (symbol "R_1_1" (pin passive line (number "1")) (pin passive line (number "2")))))
            (symbol (lib_id "D:R") (unit 1) (property "Reference" "R1"))"#;
        let on = [("R1".to_owned(), "1".to_owned())];
        let may = |body: &str, net: &str| may_have(&sexpr::parse(&format!("(kicad_sch {body} (wire (uuid \"w\")))")).unwrap(), "/r", net, &on);
        // The only label is on the child: the parent has the part, or just a wire between two of its sheets' pins.
        assert!(may(r1, "/child/OUT"));
        assert!(may(r#"(sheet (pin "IN" input)) (sheet (pin "Q" output))"#, "/child/OUT"));
        assert!(!may(r#"(sheet (property "Sheetname" "child"))"#, "/child/OUT"));
        assert!(!may(&r1.replace("R1", "R2"), "/child/OUT"));
        assert!(!may(&r1.replace(r#"(number "1")"#, r#"(number "3")"#), "/child/OUT"));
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
