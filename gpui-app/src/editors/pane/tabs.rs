//! What is open in a pane, one tab for each file and each place a sheet is used in, and the panes beside it.
use super::*;
use crate::editors::split::{Group, Leaf, Own, TABS};
use crate::ui::icons::{Icon, icon, icon_button};

#[derive(Clone, Debug)]
pub(super) struct Tab {
    pub mode: EditorMode,
    pub path: PathBuf,
    /// Which use of the sheet it is, as the tree has it.
    pub instance: Option<String>,
    /// Where it was left when the pane went to another use of the same sheet.
    left: Option<Left>,
}
#[derive(Clone, Debug)]
struct Left {
    camera: (XY, f64),
    chosen: crate::tracked::Tracked<std::collections::BTreeSet<u64>>,
}
impl Tab {
    fn is(&self, mode: EditorMode, path: &Path, instance: Option<&str>) -> bool {
        self.mode == mode && self.path == path && self.instance.as_deref() == instance
    }
    fn icon(&self) -> Icon {
        match self.mode {
            EditorMode::Schematic => Icon::Schematic,
            EditorMode::Pcb => Icon::Pcb,
            EditorMode::Viewer3D => Icon::View3d,
            EditorMode::Symbol => Icon::SymbolEditor,
            _ => Icon::FootprintEditor,
        }
    }
}
#[derive(Default)]
pub(super) struct Tabs {
    all: Vec<Tab>,
    at: usize,
    /// The use of each sheet that its view position belongs to.
    shown: HashMap<PathBuf, Option<String>>,
    /// Most-recently-used tab order (most recent first) for Ctrl+Tab / NextTab / PrevTab
    /// (`common/widgets/editor_tabs_panel.cpp:521-553,599`).
    mru: Vec<(EditorMode, PathBuf)>,
}
impl Tabs {
    pub(super) fn touch_mru(&mut self, mode: EditorMode, path: &Path) {
        self.mru.retain(|(m, p)| !(*m == mode && is_file(p, path)));
        self.mru.insert(0, (mode, path.to_owned()));
    }
    pub(super) fn rename_mru(&mut self, mode: EditorMode, from: &Path, to: &Path) {
        let mut seen_to = false;
        self.mru.retain_mut(|(m, p)| {
            if *m != mode {
                return true;
            }
            if is_file(p, from) {
                if seen_to {
                    return false;
                }
                *p = to.to_owned();
                seen_to = true;
                true
            } else if is_file(p, to) {
                if seen_to {
                    false
                } else {
                    seen_to = true;
                    true
                }
            } else {
                true
            }
        });
    }
    pub(super) fn forget_mru(&mut self, mode: EditorMode, path: &Path) {
        self.mru.retain(|(m, p)| !(*m == mode && is_file(p, path)));
    }
    /// Open schematic tabs as `(file, instance_path)` for instance-aware hierarchy ownership checks.
    pub(super) fn schematic_tabs(&self) -> Vec<(&Path, Option<&str>)> {
        self.all
            .iter()
            .filter(|t| t.mode == EditorMode::Schematic)
            .map(|t| (t.path.as_path(), t.instance.as_deref()))
            .collect()
    }
    /// `open` are all libraries that are open.
    fn show_library(&mut self, mode: EditorMode, path: &Path, open: &[PathBuf]) {
        if self.all.get(self.at).is_some_and(|t| t.is(mode, path, None)) {
            self.touch_mru(mode, path);
            return;
        }
        if let Some(at) = self.all.iter().position(|t| t.is(mode, path, None)) {
            self.at = at;
        } else if let Some(t) = self.all.get_mut(self.at).filter(|t| t.mode == mode && !open.contains(&t.path)) {
            // Saved under another name.
            let old = std::mem::replace(&mut t.path, path.to_owned());
            self.rename_mru(mode, &old, path);
        } else {
            self.at = if self.all.is_empty() { 0 } else { self.at.saturating_add(1).min(self.all.len()) };
            self.all.insert(self.at, Tab { mode, path: path.to_owned(), instance: None, left: None });
        }
        self.touch_mru(mode, path);
    }
    /// Next or previous tab matching `mode` in most-recently-used order, wrapping around
    /// (`common/widgets/editor_tabs_panel.cpp:521-553`).
    /// Returns `None` when no other tab of `mode` is available.
    pub(super) fn step_mode_tab(&self, mode: EditorMode, back: bool) -> Option<usize> {
        let mut ordered = Vec::new();
        for (m, p) in &self.mru {
            if *m != mode {
                continue;
            }
            if let Some(i) = self
                .all
                .iter()
                .position(|t| t.mode == mode && is_file(&t.path, p))
                && !ordered.contains(&i)
            {
                ordered.push(i);
            }
        }
        for (i, t) in self.all.iter().enumerate() {
            if t.mode == mode && !ordered.contains(&i) {
                ordered.push(i);
            }
        }
        if ordered.is_empty() {
            return None;
        }
        if let Some(pos) = ordered.iter().position(|&i| i == self.at) {
            if ordered.len() <= 1 {
                return None;
            }
            let next_pos = (pos + if back { ordered.len() - 1 } else { 1 }) % ordered.len();
            Some(ordered[next_pos])
        } else {
            Some(if back { *ordered.last().unwrap() } else { ordered[0] })
        }
    }
}
/// How a pane is to show what it was made for, once that is open.
#[derive(Clone)]
pub(super) struct Wanted {
    part: Option<(String, crate::editors::library::Unit)>,
    path: PathBuf,
    mode: EditorMode,
    instance: Option<String>,
    left: Option<Left>,
    /// Originating project association (`Some(None)` = standalone) carried across `Beside::Same`
    /// on a library editor so Pin Library targets the same project in the new pane.
    library_project: Option<Option<PathBuf>>,
}
/// An editor, its file and which use of the sheet it is.
type Place = (EditorMode, PathBuf, Option<String>);
/// What the other panes were last told is chosen here.
#[derive(Default, PartialEq)]
pub(super) struct Shown {
    file: PathBuf,
    copy: String,
    revision: u64,
    chosen: std::sync::Arc<Vec<u64>>,
    to: usize,
}
/// What to show beside.
pub enum Beside {
    /// The same again.
    Same,
    /// The schematic, the board or the 3D view of the design.
    Partner(EditorMode),
    File(PathBuf, Option<String>),
}

/// Stands in a list of unsaved files for those the engine could not name.
const CANNOT_SAY: &str = "other sheets (the engine is busy and cannot say)";
pub(super) fn in_tree(tree: &HierarchyTree, file: &Path) -> bool {
    is_file(&tree.root_file, file) || tree.nodes.iter().any(|n| is_file(&n.file, file))
}
/// Discards those of `apart`, the sheets that only agents have changed, that were given up and are in one of
/// these trees. Else the sheets that keep their changes, and why.
pub(super) fn discard_apart<'a>(apart: &[PathBuf], given_up: &[PathBuf], trees: impl Iterator<Item = &'a HierarchyTree>) -> Result<(), String> {
    let mut refused = None;
    for tree in trees {
        for sheet in apart.iter().filter(|f| given_up.contains(f) && names(tree, f)) {
            refused = refused.or(crate::engine::agents::discard_lazy_sheet(&tree.root_file, sheet).err());
        }
    }
    // The engine also says yes to a sheet it did not find.
    let left: Vec<_> = crate::engine::unsaved_apart().unwrap_or_else(|_| apart.to_vec()).iter().filter(|f| given_up.contains(f)).map(|f| file_name(f)).collect();
    if left.is_empty() { Ok(()) } else { Err(format!("{}{}", left.join(", "), refused.map(|why| format!(": {why}")).unwrap_or_default())) }
}
/// Whether the hierarchy names this sheet as the engine does: from the root's real folder, with links below it
/// left as they are. A sheet reached through a link is another document there than the file it leads to, and
/// may be another project's.
pub(super) fn names(tree: &HierarchyTree, sheet: &Path) -> bool {
    use crate::engine::agents::{canonical_path, exact_doc_key};
    let root = canonical_path(&tree.root_file).unwrap_or_else(|_| tree.root_file.clone());
    let (Some(shown), Some(real)) = (tree.root_file.parent(), root.parent()) else { return false };
    let sheet = exact_doc_key(sheet);
    exact_doc_key(&root) == sheet || tree.nodes.iter().any(|n| exact_doc_key(&n.file.strip_prefix(shown).map_or_else(|_| n.file.clone(), |f| real.join(f))) == sheet)
}
/// Whether an open sheet is of the schematic on screen.
pub(super) fn on_screen(shown: &HierarchyNavState, sheet: &Path) -> bool {
    shown.tree.as_ref().is_some_and(|t| in_tree(t, sheet))
}
/// Whether the schematic on screen has one of these sheets, which nobody has open.
pub(super) fn has_apart(shown: &HierarchyNavState, apart: &[PathBuf]) -> bool {
    shown.tree.as_ref().is_some_and(|t| apart.iter().any(|f| names(t, f)))
}
fn all_saved(left: &[PathBuf]) -> Result<(), String> {
    if left.is_empty() { Ok(()) } else { Err(format!("Not closed, there are still unsaved changes: {}", left.iter().map(|p| file_name(p)).collect::<Vec<_>>().join(", "))) }
}

/// Schematics whose sheets that nobody has open are saved: the open files of them, and their hierarchies.
pub(super) struct Apart {
    open: Vec<PathBuf>,
    trees: Vec<HierarchyTree>,
}

/// A pane in a window of its own asks the host to put it back: its last tab closed, or the person closed the pane.
#[derive(Clone, Debug)]
pub struct Leaves;
impl EventEmitter<Leaves> for KicadBloodPane {}
/// `dock` is done.
#[derive(Clone, Debug)]
pub struct Docked;
impl EventEmitter<Docked> for KicadBloodPane {}
/// How long a pane waits for its files to open in the pane that takes it back.
const DOCKING: Duration = Duration::from_secs(20);

impl KicadBloodPane {
    /// For the embedder after the last container has left. On true, remove
    /// the cached editor in the same GPUI update. On false retain it for
    /// reopening or a later idle check. Never use this to decide what to save.
    pub fn prepare_idle_release(&mut self, cx: &mut Context<Self>) -> bool {
        if self.group.main.entity_id() != self.id() {
            return false;
        }
        let Some(turn) = crate::engine::try_idle_turn() else { return false };
        if !self.idle_here(cx)
            || self.other_panes().iter().any(|p| !p.update(cx, |p, cx| p.idle_here(cx)))
            || self.group.all_guests().iter().any(|g| g.unsaved(cx))
            || !self.unsaved_apart().is_empty()
            || self.other_panes().iter().any(|p| !p.read(cx).unsaved_apart().is_empty())
        {
            return false;
        }
        // GPUI releases dropped entities before running deferred effects.
        // Keep agent writes out until the last handles have been withdrawn.
        App::defer(cx, move |_| drop(turn));
        true
    }

    fn idle_here(&mut self, cx: &App) -> bool {
        if self.ipc.has_clients() || !self.transactions.is_empty() || self.loading.is_some() || self.reading || self.is_saving()
            || self.filling || self.ui.plan.run.is_some() || self.plan_hand.is_some()
            // These editors keep drafts outside the document until Enter or Apply.
            || self.prompt.as_ref().is_some_and(|p| p.typed || p.at.is_some())
            || self.fields.is_some() || self.assign.is_some() || self.variables.is_some()
            || self.page_settings.is_some() || self.bulk.is_some() || self.board_setup.is_open
            || self.sync_pins.is_some() || self.back_annotation.is_some()
            || self.update_pcb_dialog.is_open || self.annotate_dialog.is_open
            || self.open_libraries().any(|lib| lib.read(cx).dirty())
        {
            return false;
        }
        self.sheets.values_mut().chain(self.parked_schematics.values_mut()).all(|s| {
            s.shared.claims().next().is_none()
                && !s.doc.claims().iter().any(|c| !c.human)
                && s.doc.clean_for_release()
                && !s.sketching()
        })
    }

    pub(super) fn id(&self) -> EntityId {
        self.me.entity_id()
    }
    pub(crate) fn other_panes(&self) -> Vec<Entity<KicadBloodPane>> {
        self.group.editors().into_iter().filter(|p| p.entity_id() != self.id()).collect()
    }
    fn now(&self) -> Option<Place> {
        let mode = self.mode();
        match mode {
            EditorMode::Project => None,
            EditorMode::Symbol | EditorMode::Footprint => None,
            EditorMode::Viewer3D => Some((mode, self.sheets.get(&EditorMode::Pcb)?.doc.path().to_owned(), None)),
            EditorMode::Pcb => Some((mode, self.sheets.get(&mode)?.doc.path().to_owned(), None)),
            EditorMode::Schematic => {
                let path = self.sheets.get(&mode)?.doc.path().to_owned();
                // While the next file is on its way, the tree is ahead of the sheet.
                let instance = match self.hierarchy.active_node() {
                    Some(node) if is_file(&node.file, &path) => Some(node.instance_path.clone()),
                    Some(_) => return None,
                    None => None,
                };
                Some((mode, path, instance))
            }
        }
    }
    /// Every library and footprint that is open here, shown or not.
    pub(super) fn open_libraries(&self) -> impl Iterator<Item = &Entity<LibraryEditor>> {
        self.libraries.values().chain(&self.parked_libraries)
    }
    /// Shows a library that is open here. False when it is not, and when somebody else wrote its file and
    /// nothing is lost by reading it again.
    pub(super) fn show_library(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let Ok(mode @ (EditorMode::Symbol | EditorMode::Footprint)) = editor_for(path) else { return false };
        let Some(found) = self
            .open_libraries()
            .find(|l| {
                let doc = &l.read(cx).doc;
                is_file(&doc.path, path) || is_file(doc.origin_path(), path)
            })
            .cloned()
        else {
            return false;
        };
        let l = found.read(cx);
        if !l.dirty() && !l.busy() && l.doc.written_elsewhere() {
            return false;
        }
        let changed = self.libraries.get(&mode) != Some(&found);
        self.put_library(mode, found.clone());
        if mode == EditorMode::Footprint {
            let auto_zoom = self.fp_auto_zoom;
            found.update(cx, |ed, cx| {
                ed.set_fp_auto_zoom(auto_zoom);
                if changed {
                    ed.fit_if_auto_zoom(cx);
                }
            });
        }
        true
    }
    /// Whoever goes elsewhere while an open library is read again is not taken back to it. It is read when its
    /// tab is chosen the next time.
    pub(super) fn drop_reread(&mut self, cx: &App) {
        if self.loading.as_ref().is_some_and(|p| self.open_libraries().any(|l| is_file(&l.read(cx).doc.path, p))) {
            self.loading = None;
        }
    }
    /// The one that was shown stays open, with its changes and all that can be undone.
    pub(super) fn put_library(&mut self, mode: EditorMode, library: Entity<LibraryEditor>) {
        self.parked_libraries.retain(|l| *l != library);
        if let Some(old) = self.libraries.insert(mode, library.clone())
            && old != library
        {
            self.parked_libraries.push(old);
        }
    }
    /// A library that has just been read. It takes the place of an older reading of the same file.
    pub(super) fn add_library(&mut self, mode: EditorMode, library: Entity<LibraryEditor>, cx: &App) {
        let path = library.read(cx).doc.path.clone();
        self.forget_library(&path, cx);
        self.put_library(mode, library);
    }
    /// The page of its kind goes on with the one that was opened last of the others.
    fn forget_library(&mut self, path: &Path, cx: &App) {
        let is = |l: &Entity<LibraryEditor>| is_file(&l.read(cx).doc.path, path);
        self.parked_libraries.retain(|l| !is(l));
        for mode in [EditorMode::Symbol, EditorMode::Footprint] {
            if !self.libraries.get(&mode).is_some_and(is) {
                continue;
            }
            self.libraries.remove(&mode);
            if let Some(i) = self.parked_libraries.iter().rposition(|l| editor_for(&l.read(cx).doc.path) == Ok(mode)) {
                let next = self.parked_libraries.remove(i);
                self.libraries.insert(mode, next);
            }
        }
    }
    fn library_here(&self, cx: &App) -> Option<(EditorMode, PathBuf)> {
        let mode = self.mode();
        matches!(mode, EditorMode::Symbol | EditorMode::Footprint).then(|| Some((mode, self.libraries.get(&mode)?.read(cx).doc.path.clone())))?
    }
    /// The same as `follow_tab` for libraries and footprints.
    fn follow_library_tab(&mut self, cx: &App) {
        let Some((mode, path)) = self.library_here(cx) else { return };
        let open: Vec<PathBuf> = self.open_libraries().map(|l| l.read(cx).doc.path.clone()).collect();
        self.tabs.show_library(mode, &path, &open);
    }
    /// Keeps the tabs in step with what is shown, however it came to be shown.
    pub(super) fn follow_tab(&mut self) {
        let Some((mode, path, instance)) = self.now() else { return };
        let tabs = &mut self.tabs;
        if tabs.all.get(tabs.at).is_some_and(|t| t.is(mode, &path, instance.as_deref())) {
            return;
        }
        if mode != EditorMode::Schematic {
            // There is one board in a pane.
            tabs.all.retain(|t| !matches!(t.mode, EditorMode::Pcb | EditorMode::Viewer3D) || t.path == path);
        }
        tabs.at = match tabs.all.iter().position(|t| t.is(mode, &path, instance.as_deref())) {
            Some(at) => at,
            None => {
                let at = if tabs.all.is_empty() { 0 } else { (tabs.at + 1).min(tabs.all.len()) };
                tabs.all.insert(at, Tab { mode, path: path.clone(), instance: instance.clone(), left: None });
                at
            }
        };
        if mode != EditorMode::Schematic {
            return;
        }
        let was = tabs.shown.insert(path.clone(), instance.clone());
        let Some(was) = was.filter(|w| *w != instance) else { return };
        let Some(sheet) = self.sheets.get_mut(&mode) else { return };
        // Another use of the sheet that was shown: each has a view position and a selection of its own.
        let left = Left { camera: sheet.view.camera(), chosen: sheet.tools.selection.clone() };
        if let Some(t) = tabs.all.iter_mut().find(|t| t.is(mode, &path, was.as_deref())) {
            t.left = Some(left);
        }
        let back = tabs.all[tabs.at].left.take();
        sheet.come_back(back);
    }
    /// Its view position goes with it when a pane beside it shows the same.
    fn left_here(&mut self) -> Option<Left> {
        let sheet = self.sheet().ok()?;
        // Fitted to its pane, it is fitted to the next as well.
        (!sheet.view.is_fitted()).then(|| Left { camera: sheet.view.camera(), chosen: Default::default() })
    }

    pub(super) fn go_to_tab(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.all.get(at).cloned() else { return };
        self.land_moves(true);
        if tab.mode == EditorMode::Schematic {
            let gone = self.activate_schematic_sync(&tab.path, tab.instance.as_deref());
            if gone.is_err() {
                self.tabs.all.remove(at);
                self.tabs.at = 0;
            }
            self.say(gone);
        }
        if matches!(tab.mode, EditorMode::Symbol | EditorMode::Footprint) && !self.show_library(&tab.path, cx) {
            // Written by someone else: it is read again. Its earlier reading is shown until then, so that keys
            // go to the tab that was chosen.
            self.tabs.at = at;
            let earlier = self.open_libraries().find(|l| is_file(&l.read(cx).doc.path, &tab.path)).cloned();
            if let Some(earlier) = earlier {
                self.put_library(tab.mode, earlier);
                self.enter(tab.mode, cx);
                self.follow_library_tab(cx);
            }
            return self.reload_library_tab(tab.path, cx);
        }
        self.enter(tab.mode, cx);
        self.follow_library_tab(cx);
        cx.notify();
    }
    pub(super) fn tab_at(&self) -> usize {
        self.tabs.at
    }
    pub(super) fn tab_count(&self) -> usize {
        self.tabs.all.len()
    }
    pub(super) fn step_tab(&mut self, back: bool, cx: &mut Context<Self>) {
        let n = self.tabs.all.len();
        if n > 0 {
            self.go_to_tab((self.tabs.at + if back { n - 1 } else { 1 }) % n, cx);
        }
    }
    pub(super) fn step_mode_tab(&mut self, mode: EditorMode, back: bool, cx: &mut Context<Self>) {
        if let Some(next) = self.tabs.step_mode_tab(mode, back) {
            self.go_to_tab(next, cx);
        }
    }
    pub(super) fn close_mode_tab(&mut self, mode: EditorMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.all.get(self.tabs.at).is_some_and(|t| t.mode == mode) {
            self.close_tab(self.tabs.at, window, cx);
        }
    }
    /// The files that go when this tab does: those that no other tab of the pane shows.
    fn goes_with(&self, at: usize) -> Option<&PathBuf> {
        let tab = self.tabs.all.get(at)?;
        let kept = self.tabs.all.iter().enumerate().any(|(i, t)| i != at && t.path == tab.path);
        (!kept).then_some(&tab.path)
    }
    pub(super) fn close_tab(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.tabs.all.get(at).cloned() else { return };
        self.land_moves(true);
        let of = id.clone();
        let at_now = |this: &Self, id: &Tab| this.tabs.all.iter().position(|t| t.is(id.mode, &id.path, id.instance.as_deref()));
        self.before_closing(move |this, cx| {
            let Some(path) = at_now(this, &of).and_then(|at| this.goes_with(at)).cloned() else { return vec![] };
            let lost = this.sheets.values_mut().chain(this.parked_schematics.values_mut())
                .any(|s| s.doc.path() == path && s.doc.alone() && s.doc.unsaved_now())
                || this.open_libraries().map(|l| l.read(cx)).any(|l| l.doc.path == path && l.dirty());
            let mut unsaved = this.apart_with(std::slice::from_ref(&path), cx);
            if lost {
                unsaved.insert(0, path);
            }
            unsaved
        }, window, cx, move |this, window, cx| {
            if let Some(at) = at_now(this, &id) {
                this.drop_tab(at, window, cx);
            }
        });
    }
    pub(super) fn drop_tabs_of_mode(&mut self, mode: EditorMode, window: &mut Window, cx: &mut Context<Self>) {
        let indices: Vec<usize> = self
            .tabs
            .all
            .iter()
            .enumerate()
            .filter_map(|(i, t)| (t.mode == mode).then_some(i))
            .collect();
        for at in indices.into_iter().rev() {
            self.drop_tab(at, window, cx);
        }
    }
    fn drop_tab(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if at == self.tabs.at {
            self.clear_live_probe(cx);
        }
        let gone = self.goes_with(at).cloned();
        let removed = self.tabs.all.remove(at);
        if removed.mode == EditorMode::Viewer3D {
            self.viewer = None;
            self.viewer_3d_opened = None;
        }
        if let Some(path) = gone {
            self.tabs.forget_mru(removed.mode, &path);
            self.tabs.shown.remove(&path);
            // What is being read again for this tab does not bring it back.
            if self.loading.as_ref().is_some_and(|p| is_file(p, &path)) {
                self.loading = None;
            }
            self.forget_library(&path, cx);
            self.parked_schematics.retain(|p, s| {
                let stays = *p != path;
                if !stays {
                    s.doc.withdraw();
                }
                stays
            });
            let here: Vec<EditorMode> = self.sheets.iter().filter(|(_, s)| s.doc.path() == path).map(|(m, _)| *m).collect();
            for mode in here {
                if let Some(mut sheet) = self.sheets.remove(&mode) {
                    sheet.doc.withdraw();
                    cx.background_executor().spawn(async move { drop(sheet.doc) }).detach();
                }
                if mode == EditorMode::Pcb {
                    self.viewer = None;
                    self.viewer_3d_opened = None;
                }
            }
        }
        if removed.mode == EditorMode::Schematic
            && let Some(hidden_root) = self.spice_sim_hidden.clone()
        {
            let still_open = self.tabs.all.iter().any(|t| {
                t.mode == EditorMode::Schematic
                    && ((is_file(&t.path, &hidden_root)
                        && matches!(t.instance.as_deref(), None | Some("/")))
                        || self.hierarchy.trees().any(|tree| {
                            is_file(&tree.root_file, &hidden_root)
                                && tree.nodes.iter().any(|n| {
                                    is_file(&n.file, &t.path)
                                        && t.instance
                                            .as_deref()
                                            .is_none_or(|inst| inst == n.instance_path)
                                })
                        }))
            });
            if !still_open {
                self.cancel_spice_simulation();
                self.spice_sim_hidden = None;
            }
        }
        let was = self.tabs.at;
        if self.tabs.all.is_empty() {
            self.tabs.at = 0;
            if self.group.may_go(self.id()) || self.group.is_hosted(self.id()) {
                let id = self.id();
                return self.close_leaf(id, window, cx);
            }
            self.enter(EditorMode::Project, cx);
        } else if at <= was {
            // What was shown is gone, or has moved up by one.
            let next = if at < was { was - 1 } else { was.min(self.tabs.all.len() - 1) };
            self.tabs.at = usize::MAX;
            self.go_to_tab(next, cx);
        }
        cx.notify();
    }
    /// Asks about the files `look` finds unsaved, and goes on unless the person stays. `look` is asked again once
    /// they have answered: agents work on meanwhile, and the engine may have been too busy to say the first time.
    fn before_closing(&mut self, look: impl Fn(&mut Self, &App) -> Vec<PathBuf> + 'static, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        let saved = self.settle_saves();
        self.say(saved);
        // Agents are kept out from this look until it is closed. The prompt does not hold them up.
        let turn = crate::engine::person_turn();
        let unsaved = look(self, cx);
        if unsaved.is_empty() {
            return then(self, window, cx);
        }
        drop(turn);
        let names = self.told_apart(&unsaved);
        let answer = window.prompt(gpui::PromptLevel::Warning, "Save changes before closing?", Some(&names.join("\n")), &["Save", "Discard", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            let choice = answer.await.unwrap_or(2);
            let _ = this.update_in(cx, |this, window, cx| {
                let saved = this.settle_saves();
                this.say(saved);
                // Nothing may come in between the last look and the closing.
                let _turn = crate::engine::person_turn();
                let now = look(this, cx);
                match choice {
                    0 => {
                        // Not another project's sheet that has changed only since: they are asked about that one.
                        let (ours, others): (Vec<_>, Vec<_>) = now.into_iter().partition(|f| unsaved.contains(f) || !this.foreign(f));
                        let saved = this.save_these(&ours, cx).and_then(|()| if others.is_empty() { all_saved(&look(this, cx)) } else { Ok(()) });
                        if saved.is_err() {
                            this.say(saved);
                            this.group.stay();
                            return cx.notify();
                        }
                        if !others.is_empty() {
                            return this.before_closing(look, window, cx, then);
                        }
                    }
                    1 if now.iter().any(|f| !unsaved.contains(f)) => return this.before_closing(look, window, cx, then),
                    1 => this.drop_apart(&now),
                    _ => return this.group.stay(),
                }
                then(this, window, cx);
            });
        })
        .detach();
    }
    /// The person's answer when the whole window closes and they were asked about these files. Whether it may
    /// close now: not when something could not be saved, nor when Discard would lose what they were not told of.
    pub fn may_close(&mut self, asked: &[PathBuf], save: bool, cx: &mut Context<Self>) -> bool {
        let turn = crate::engine::person_turn();
        if save {
            // Also a sheet that no hierarchy here names: the person was asked about it and said Save.
            let chosen: Vec<_> = asked.iter().cloned().chain(self.unsaved(cx)).collect();
            let saved = crate::engine::saves_only(&chosen, &chosen).and_then(|()| self.save_all(cx)).and_then(|()| crate::engine::save_apart(asked)).and_then(|()| all_saved(&self.unsaved(cx)));
            if saved.is_err() {
                self.say(saved);
                cx.notify();
                return false;
            }
        } else if self.unsaved(cx).iter().any(|f| !asked.contains(f)) {
            return false;
        }
        self.leaves(turn);
        true
    }
    /// What the person has to be asked about before the whole window closes. With nothing it is closing now.
    pub fn unsaved_at_close(&mut self, cx: &mut Context<Self>) -> Vec<PathBuf> {
        let turn = crate::engine::person_turn();
        let unsaved = self.unsaved(cx);
        if unsaved.is_empty() {
            self.leaves(turn);
        }
        unsaved
    }
    fn leaves(&self, turn: crate::engine::agents::Turn) {
        if self.standalone_exit {
            // The process ends now. An agent's edit would still be answered OK, and be lost.
            std::mem::forget(turn);
        }
    }
    /// The person gave up these files' changes. The engine would otherwise keep those of sheets that nobody has
    /// open, and bring them back with the next one who opens or saves them.
    pub(super) fn drop_apart(&mut self, given_up: &[PathBuf]) {
        let Ok(apart) = crate::engine::unsaved_apart() else {
            if !self.schematic_files().is_empty() {
                self.message = Some("The discarded changes may come back: the engine is busy".into());
            }
            return;
        };
        // Only sheets that the hierarchy of an open tab names. One that is merely in the folder, or in a tree
        // that was closed here before, may be another project's.
        if let Err(left) = discard_apart(&apart, given_up, self.open_trees()) {
            self.message = Some(format!("The discarded changes may come back in {left}"));
        }
    }
    fn save_these(&mut self, files: &[PathBuf], cx: &mut Context<Self>) -> Result<(), String> {
        self.settle_saves()?;
        crate::engine::saves_only(files, files)?;
        self.make_sheets_on(Some(files))?;
        for sheet in self.sheets.values_mut().chain(self.parked_schematics.values_mut()).filter(|s| files.iter().any(|f| f == s.doc.path())) {
            if sheet.doc.unsaved_now() {
                sheet.doc.save()?;
            }
        }
        let sheets: Vec<_> = files.iter().filter(|f| f.extension().is_some_and(|e| e == "kicad_sch")).cloned().collect();
        crate::engine::save_apart(&sheets)?;
        self.save_libraries(Some(files), cx)
    }
    /// Before the schematic is saved with these sheets that only the engine has.
    pub(super) fn saves_only_these(&self, apart: &[(PathBuf, String)]) -> Result<(), String> {
        let apart: Vec<_> = apart.iter().map(|(p, _)| p.clone()).collect();
        let chosen: Vec<_> = apart.iter().cloned().chain(self.schematic_files()).collect();
        crate::engine::saves_only(&apart, &chosen)
    }
    /// The same for the sheets of these hierarchies that agents changed, by the last `see_apart`.
    pub(super) fn saves_only_named(&self, Apart { open, trees }: &Apart) -> Result<(), String> {
        let apart: Vec<_> = self.apart.1.iter().filter(|f| trees.iter().any(|t| names(t, f))).cloned().collect();
        let chosen: Vec<_> = apart.iter().chain(open).cloned().collect();
        crate::engine::saves_only(&apart, &chosen)
    }
    /// The open sheets of the schematic on screen. The one shown counts even when no hierarchy names it any more.
    pub(super) fn shown_files(&self) -> Vec<PathBuf> {
        let shown = self.sheets.get(&EditorMode::Schematic).map(|s| s.doc.path());
        self.schematic_files().into_iter().filter(|f| shown == Some(f.as_path()) || on_screen(&self.hierarchy, f)).collect()
    }
    /// Asks which sheets agents changed that nobody has open, when something has changed since the last time.
    /// An error when they may be others now.
    pub(super) fn see_apart(&mut self) -> Result<(), String> {
        let bell = crate::engine::agents::bell();
        if self.apart.0 != Some(bell) {
            let _turn = crate::engine::try_idle_turn().ok_or("engine is busy")?;
            self.apart = (Some(bell), crate::engine::unsaved_apart()?);
        }
        Ok(())
    }
    pub(super) fn schematic_files(&self) -> Vec<PathBuf> {
        self.sheets.get(&EditorMode::Schematic).into_iter().chain(self.parked_schematics.values()).map(|s| s.doc.path().to_owned()).collect()
    }
    /// Whether a sheet that is not open belongs to this open one: by the hierarchy as it was read, or else by
    /// its folder. In doubt it does, for the person is asked then and nothing is lost unseen.
    fn belongs(&self, sheet: &Path, to: &Path) -> bool {
        self.hierarchy.trees().any(|t| in_tree(t, to) && in_tree(t, sheet)) || {
            let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
            real(to).parent().is_some_and(|dir| real(sheet).starts_with(dir))
        }
    }
    /// A sheet that is not open here, and that no hierarchy open here names.
    fn foreign(&self, file: &Path) -> bool {
        file.extension().is_some_and(|e| e == "kicad_sch") && !self.schematic_files().iter().any(|f| f == file) && !self.open_trees().any(|t| names(t, file))
    }
    /// Whether the root of a hierarchy that has this sheet stays open here. Being in the same folder is no
    /// proof of that.
    fn keeps(&self, sheet: &Path, closing: &[PathBuf]) -> bool {
        self.hierarchy.trees().any(|t| names(t, sheet) && self.schematic_files().iter().any(|f| !closing.contains(f) && is_file(f, &t.root_file)))
    }
    /// Sheets that agents changed and nobody has open, of the schematics open here. When the engine cannot say
    /// now, an entry of its own says so: nothing that asks this takes it for saved, and a Discard is only
    /// taken from someone who has read it.
    pub(super) fn unsaved_apart(&self) -> Vec<PathBuf> {
        self.apart_of(&self.schematic_files())
    }
    fn apart_of(&self, open: &[PathBuf]) -> Vec<PathBuf> {
        if open.is_empty() {
            return vec![];
        }
        match crate::engine::unsaved_apart() {
            Ok(all) => all.into_iter().filter(|f| open.iter().any(|to| self.belongs(f, to))).collect(),
            Err(_) => vec![open[0].with_file_name(CANNOT_SAY)],
        }
    }
    /// Those that no other open schematic of the group still answers for once these files are closed here.
    fn apart_with(&self, closing: &[PathBuf], cx: &App) -> Vec<PathBuf> {
        let mine: Vec<_> = self.schematic_files().into_iter().filter(|f| closing.contains(f)).collect();
        let mut apart = self.apart_of(&mine);
        apart.retain(|f| !self.keeps(f, closing) && !self.other_panes().iter().any(|p| p.read(cx).keeps(f, &[])));
        apart
    }
    /// The hierarchies that a tab shows a sheet of. Others were closed here before.
    pub(super) fn open_trees(&self) -> impl Iterator<Item = &HierarchyTree> {
        let tabs = self.tabs.schematic_tabs();
        self.hierarchy.trees().filter(move |t| tabs.iter().any(|(file, instance)| schematic_tab_in_tree(t, file, *instance)))
    }
    pub(super) fn apart_everywhere(&self) -> Apart {
        Apart { open: self.schematic_files(), trees: self.open_trees().cloned().collect() }
    }
    pub(super) fn apart_on_screen(&self) -> Apart {
        let shown = self.hierarchy.tree.as_ref().map(|t| t.root_file.as_path());
        Apart { open: self.shown_files(), trees: self.open_trees().filter(|t| shown == Some(t.root_file.as_path())).cloned().collect() }
    }
    /// Saves what agents changed on sheets of these hierarchies. Another project's in a folder below is left
    /// alone: nobody asked for that one, and closing still tells of it.
    pub(super) fn save_apart(&self, Apart { open, trees: saved }: &Apart) -> Result<(), String> {
        if open.is_empty() {
            return Ok(());
        }
        let _turn = crate::engine::person_turn();
        let apart = crate::engine::unsaved_apart()?;
        crate::engine::save_apart(&apart.iter().filter(|f| saved.iter().any(|t| names(t, f))).cloned().collect::<Vec<_>>())?;
        // An agent may have put a new sheet below one that nobody has open. The files tell of it only now.
        let mut roots: Vec<_> = saved.iter().map(|t| t.root_file.clone()).collect();
        roots.extend(open.iter().filter(|f| !self.open_trees().any(|t| in_tree(t, f))).cloned());
        // Each round reaches one level deeper at least.
        for _ in 0..32 {
            let left: Vec<_> = crate::engine::unsaved_apart()?.into_iter().filter(|f| open.iter().any(|to| self.belongs(f, to))).collect();
            if left.is_empty() {
                return Ok(());
            }
            let trees: Vec<_> = roots.iter().filter_map(|r| HierarchyTree::from_root(r).ok()).collect();
            let files: Vec<_> = left.into_iter().filter(|f| trees.iter().any(|t| names(t, f))).collect();
            if files.is_empty() {
                return Ok(());
            }
            crate::engine::save_apart(&files)?;
        }
        Ok(())
    }
    /// Those among these files, or all. A file that somebody else changed is never written over: only its own
    /// Save asks for that.
    pub(super) fn save_libraries(&mut self, files: Option<&[PathBuf]>, cx: &mut Context<Self>) -> Result<(), String> {
        let asked: Vec<_> = self.open_libraries().filter(|l| {
            let l = l.read(cx);
            l.dirty() && files.is_none_or(|f| f.contains(&l.doc.path))
        }).cloned().collect();
        // One that cannot be written does not keep the others from it.
        let failed: Vec<String> = asked.iter().filter_map(|l| l.update(cx, |l, cx| l.save_unasked(cx)).err()).collect();
        if failed.is_empty() { Ok(()) } else { Err(failed.join("; ")) }
    }
    /// Names for the closing question. A sheet that no schematic open here has, and one of several of the same
    /// name, is shown with its folder.
    pub(super) fn told_apart(&self, files: &[PathBuf]) -> Vec<String> {
        let folders: Vec<&Path> = self.open_trees().filter_map(|t| t.root_file.parent()).collect();
        files.iter().map(|f| {
            let name = file_name(f);
            if name == CANNOT_SAY || !self.foreign(f) && files.iter().filter(|o| file_name(o) == name).count() < 2 {
                return name;
            }
            // From the outermost schematic's folder that has it.
            let short = folders.iter().filter_map(|dir| f.strip_prefix(dir).ok()).max_by_key(|p| p.components().count());
            short.unwrap_or(f).display().to_string()
        }).collect()
    }
    /// What only this pane has open, with changes.
    fn only_here(&mut self, cx: &App) -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = self.sheets.values_mut().chain(self.parked_schematics.values_mut())
            .filter_map(|s| (s.doc.alone() && s.doc.unsaved_now()).then(|| s.doc.path().to_owned())).collect();
        all.extend(self.apart_with(&self.schematic_files(), cx));
        all.extend(self.open_libraries().map(|l| l.read(cx)).filter(|l| l.dirty()).map(|l| l.doc.path.clone()));
        all
    }

    // Panes

    /// Closes a pane of this group, whichever it is.
    pub(crate) fn close_leaf(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        if id == self.id() && self.group.is_hosted(id) {
            // The window is the host's: it puts the pane back.
            return cx.emit(Leaves);
        }
        if !self.group.may_go(id) {
            return;
        }
        let group = self.group.clone();
        if id == self.id() {
            // The main pane only leaves the screen: it holds the others, and answers for the host.
            let main = self.group.main.entity_id() == id;
            return self.before_closing(move |this, cx| if main { vec![] } else { this.only_here(cx) }, window, cx, move |this, window, cx| {
                if let Some(viewer) = &this.viewer {
                    viewer.update(cx, |v, _| v.hide());
                }
                this.clear_live_probe(cx);
                if !main {
                    this.leave_transactions(cx);
                }
                group.take(id, cx);
                let next = group.active.get();
                window.defer(cx, move |window, cx| group.focus(next, window, cx));
            });
        }
        if let Some(guest) = group.guests().into_iter().find(|g| g.id() == id) {
            let path = guest.path(cx);
            if !guest.unsaved(cx) {
                guest.hide(cx);
                self.guest_probe(id, vec![], cx);
                return group.take(id, cx);
            }
            let answer = window.prompt(gpui::PromptLevel::Warning, "Save changes before closing?", Some(&file_name(&path)), &["Save", "Discard", "Cancel"], cx);
            cx.spawn(async move |this, cx| {
                let choice = answer.await.unwrap_or(2);
                let _ = this.update(cx, |this, cx| {
                    let saved = if choice == 0 { guest.save(cx) } else { Ok(()) };
                    if saved.is_ok() && choice < 2 {
                        guest.hide(cx);
                        this.guest_probe(id, vec![], cx);
                        group.take(id, cx);
                    } else {
                        group.stay();
                    }
                    this.say(saved);
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        if let Some(pane) = group.editors().into_iter().find(|p| p.entity_id() == id) {
            group.in_window_of(id, window, cx, move |window, cx| pane.update(cx, |p, cx| p.close_leaf(id, window, cx)));
        }
    }
    pub(crate) fn take_focus(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.refocus = true;
        cx.notify();
    }
    pub(super) fn next_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (group, next) = (self.group.clone(), self.group.next(false));
        window.defer(cx, move |window, cx| group.focus(next, window, cx));
    }
    /// The file of the schematic or the board that goes with what is open here.
    fn partner(&self, mode: EditorMode) -> Result<PathBuf, String> {
        let wanted = if mode == EditorMode::Schematic { EditorMode::Schematic } else { EditorMode::Pcb };
        if let Some(open) = self.sheets.get(&wanted) {
            return Ok(open.doc.path().to_owned());
        }
        let extension = if wanted == EditorMode::Schematic { "kicad_sch" } else { "kicad_pcb" };
        let open = self.sheets.values().next().ok_or("Open a schematic or a board first")?.doc.path();
        [self.schematic_root_path(), Some(open.to_owned()), only_project(open)].into_iter().flatten()
            .map(|p| p.with_extension(extension)).find(|p| p.is_file())
            .ok_or_else(|| format!("There is no {} beside {}", wanted.label(), open.display()))
    }
    /// Shows something in a new pane to the right of this one, or below it.
    pub fn show_beside(&mut self, what: Beside, down: bool, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        if self.group.is_hosted(self.id()) && !matches!(what, Beside::File(..)) {
            return Err("Split the editor in the main window".into());
        }
        let wanted = match what {
            Beside::File(path, instance) => {
                if let Some(guest) =
                    crate::editors::split::guest(&path, self.theme, self.ui.status_bar.unit(), cx)
                {
                    self.group.put(self.id(), down, Leaf::Guest(guest?), cx);
                    // Its keys work at once, also when it was open already.
                    let (group, shown) = (self.group.clone(), self.group.active.get());
                    window.defer(cx, move |window, cx| group.focus(shown, window, cx));
                    return Ok(());
                }
                self.wanted_file(path, instance)?
            }
            what => self.wanted_of(what, cx)?,
        };
        let new = self.new_pane(wanted, cx);
        let (group, at) = (self.group.clone(), self.id());
        new(window, cx, &|pane, _, cx| group.put(at, down, Leaf::Editor(pane), cx));
        cx.notify();
        Ok(())
    }
    pub(super) fn wanted_file(&self, path: PathBuf, instance: Option<String>) -> Result<Wanted, String> {
        let mode = editor_for(&path)?;
        Ok(Wanted { path, mode, instance, left: None, part: None, library_project: None })
    }
    pub(super) fn wanted_of(&mut self, what: Beside, cx: &mut Context<Self>) -> Result<Wanted, String> {
        Ok(match what {
            Beside::File(path, instance) => self.wanted_file(path, instance)?,
            Beside::Same => {
                if let Some((mode, path)) = self.library_here(cx) {
                    let editor = self.libraries[&mode].read(cx);
                    if editor.dirty() || !path.is_file() {
                        return Err("Save the library or footprint before splitting it".into());
                    }
                    if editor.doc.written_elsewhere() {
                        return Err("The file changed on disk. Reopen it before splitting".into());
                    }
                    let lib_id = self.libraries[&mode].entity_id();
                    let library_project = self.library_project.get(&lib_id).cloned();
                    Wanted { path, mode, part: editor.split_part(), instance: None, left: None, library_project }
                } else {
                    let (mode, path, instance) = self.now().ok_or("Open a schematic, board, library or footprint first")?;
                    Wanted { path, mode, instance, left: self.left_here(), part: None, library_project: None }
                }
            }
            Beside::Partner(mode) => {
                let path = self.partner(mode)?;
                let instance = (mode == EditorMode::Schematic).then(|| self.hierarchy.active_node()).flatten()
                    .filter(|n| is_file(&n.file, &path)).map(|n| n.instance_path.clone());
                Wanted { path, mode, instance, left: None, part: None, library_project: None }
            }
        })
    }
    /// Makes an editor of this group for what is wanted, set up as this one is. `place` puts it into a window
    /// before its file is read.
    pub(super) fn new_pane(&self, wanted: Wanted, cx: &App) -> impl FnOnce(&mut Window, &mut App, &dyn Fn(Entity<Self>, &mut Window, &mut App)) -> Entity<Self> + 'static {
        let options = Options { started: Instant::now(), path: None, socket: None, timings: false };
        let (group, events) = (self.group.clone(), self.events.beside());
        let (theme, chrome, chrome_mode, project) = (self.theme, self.chrome, self.chrome_mode, self.project.read(cx).project().map(|p| p.file.clone()));
        let (status, kept_grids) = (self.ui.status_bar.clone(), self.kept_grids);
        let tree = wanted.instance.as_ref().and_then(|at| {
            self.hierarchy.trees().find(|t| t.find_by_file(&wanted.path).iter().any(|n| n.instance_path == *at)).cloned()
        });
        move |window, cx, place| {
        let pane = cx.new(|cx| {
            let mut pane = Self::preloaded(options, None, window, cx);
            pane.group = group;
            pane.events = events;
            pane
        });
        place(pane.clone(), window, cx);
        pane.update(cx, |pane, cx| {
            pane.set_theme(theme, cx);
            pane.set_chrome(chrome, cx);
            pane.chrome_mode = chrome_mode;
            pane.ui.status_bar.units_as(&status);
            pane.ui.status_bar.grid_style = status.grid_style;
            pane.ui.status_bar.grids_as(&status);
            pane.kept_grids = kept_grids;
            if let Some(file) = project {
                pane.project.update(cx, |p, cx| p.load(file, cx));
            }
            // A sheet does not always say whose it is, or it names several schematics.
            if let Some(tree) = tree {
                pane.hierarchy.show_tree(tree);
            }
            let path = wanted.path.clone();
            pane.wanted = Some(wanted);
            pane.open(path, None, cx);
        });
        pane
        }
    }
    /// Whether another pane is beside this one in its window.
    pub(super) fn in_split(&self) -> bool {
        self.group.has_beside(self.id())
    }

    // Drawn by the host

    /// The schematic or the board in a pane that the host draws in `window`: one of its own, or another place of the
    /// window that this pane is in. It shares its documents, with undo and what is not saved, with this pane, and each
    /// shows what the other points at. The host asks this of the pane it made, and gives the new one to `dock` when
    /// its window or tab closes or the pane emits `Leaves`. Bars and panels are as in this pane (`ChromeMode`). The
    /// host keeps this pane also while only the other is on screen: it answers for both, as on the socket.
    pub fn open_apart(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Result<Entity<Self>, String> {
        let mode = editor_for(&path)?;
        if !matches!(mode, EditorMode::Schematic | EditorMode::Pcb) {
            return Err(format!("{} is no schematic or board", path.display()));
        }
        let wanted = match self.now() {
            // As it is shown here.
            Some((now, path, instance)) if now == mode => Wanted { path, mode, instance, left: self.left_here(), part: None, library_project: None },
            _ => {
                let node = self.hierarchy.active_node().filter(|_| mode == EditorMode::Schematic && self.sheets.contains_key(&mode));
                let (path, instance) = node.map_or((path, None), |n| (n.file.clone(), Some(n.instance_path.clone())));
                Wanted { path, mode, instance, left: None, part: None, library_project: None }
            }
        };
        let (group, new) = (self.group.clone(), self.new_pane(wanted, cx));
        let pane = new(window, cx, &|pane, window, cx| group.put_hosted(pane, window.window_handle(), cx));
        cx.notify();
        Ok(pane)
    }
    /// Takes back a pane of `open_apart`, before its window goes or after. What it shows is shown in `main`. When it
    /// has changes that would be lost with it, it stays, beside `main`. `window` is that of `main`.
    pub fn dock(main: &Entity<Self>, pane: &Entity<Self>, window: &mut Window, cx: &mut App) {
        let group = main.read(cx).group.clone();
        if !group.is_hosted(pane.entity_id()) || !group.docking.borrow_mut().insert(pane.entity_id()) {
            return;
        }
        let shown = pane.update(cx, |p, _| Some((p.now()?, p.left_here())));
        main.update(cx, |main, cx| {
            if let Some(((mode, path, instance), left)) = shown.clone() {
                let opened = main.show_docked(mode, &path, instance.as_deref(), left, cx);
                main.say(opened);
            }
        });
        // Until its file is open in `main` too, that pane is all that holds the changes.
        let (main, pane) = (main.downgrade(), pane.clone());
        window
            .spawn(cx, async move |cx| {
                let since = Instant::now();
                while since.elapsed() < DOCKING && main.update(cx, |p, _| p.loading.is_some()).unwrap_or(false) {
                    cx.background_executor().timer(Duration::from_millis(15)).await;
                }
                let _ = cx.update(|window, cx| Self::docked(&group, main, pane, shown, window, cx));
            })
            .detach();
    }
    /// Its file is open in the main pane, or could not be opened there.
    fn docked(group: &Rc<Group>, main: WeakEntity<Self>, pane: Entity<Self>, shown: Option<(Place, Option<Left>)>, window: &mut Window, cx: &mut App) {
        let id = pane.entity_id();
        group.docking.borrow_mut().remove(&id);
        let Some(main) = main.upgrade() else { return };
        let turn = crate::engine::person_turn();
        let lost = pane.update(cx, |p, cx| {
            p.clear_live_probe(cx);
            if let Some(viewer) = &p.viewer {
                viewer.update(cx, |v, _| v.hide());
            }
            let lost = !p.only_here(cx).is_empty();
            if !lost {
                p.leave_transactions(cx);
            }
            lost
        });
        if group.take_hosted(id, cx).is_none() {
            return;
        }
        if lost {
            group.put(main.entity_id(), false, Leaf::Editor(pane.clone()), cx);
            pane.update(cx, |p, cx| {
                let focus = p.focus.clone();
                Self::watch_focus(&focus, window, cx);
                cx.notify();
            });
        } else if let Some(((EditorMode::Pcb, path, _), left)) = shown {
            main.update(cx, |main, _| {
                if let Some(board) = main.sheets.get_mut(&EditorMode::Pcb).filter(|s| is_file(s.doc.path(), &path)) {
                    board.come_back(left);
                }
            });
        }
        drop(turn);
        main.update(cx, |_, cx| {
            cx.emit(Docked);
            cx.notify();
        });
    }
    /// Goes to where a pane that comes back was.
    fn show_docked(&mut self, mode: EditorMode, path: &Path, instance: Option<&str>, left: Option<Left>, cx: &mut Context<Self>) -> Result<(), String> {
        if mode != EditorMode::Schematic {
            self.open(path.to_owned(), None, cx);
            return Ok(());
        }
        self.activate_schematic_sync(path, instance)?;
        self.enter(mode, cx);
        // Not `sheet()`: a pane that is kept on its board only has it open.
        self.sheets.get_mut(&mode).ok_or("No schematic is open")?.come_back(left);
        cx.notify();
        Ok(())
    }
    /// What was wanted of the file that has just been opened.
    pub(super) fn as_wanted(&mut self, cx: &mut Context<Self>) {
        if let Some((mode, path)) = self.library_here(cx) {
            if self.wanted.as_ref().is_some_and(|w| w.mode == mode && is_file(&w.path, &path)) {
                if let Some(wanted) = self.wanted.take() {
                    if let Some(proj) = wanted.library_project {
                        let lib_id = self.libraries[&mode].entity_id();
                        self.library_project.insert(lib_id, proj);
                    }
                    if let Some((name, unit)) = wanted.part {
                        self.libraries[&mode].update(cx, |editor, cx| editor.show_split_part(&name, unit, cx));
                    }
                }
            }
            return;
        }
        let Some(open) = self.sheet().ok().map(|s| s.doc.path().to_owned()) else { return };
        if !self.wanted.as_ref().is_some_and(|w| is_file(&w.path, &open)) {
            return;
        }
        let Some(wanted) = self.wanted.take() else { return };
        // Opening made a tab for the first use of the sheet, or for the board under its 3D view.
        self.tabs = Tabs::default();
        if self.mode() == EditorMode::Schematic {
            // The tree with what is unsaved in other panes.
            let read = self.reread_tree();
            self.say(read);
            if let Some(instance) = &wanted.instance {
                let _ = self.hierarchy.enter_sheet(instance);
                self.hierarchy.back_stack.clear();
            }
        }
        if let Ok(sheet) = self.sheet() {
            sheet.come_back(wanted.left);
        }
        if wanted.mode != self.mode() {
            self.enter(wanted.mode, cx);
        }
        self.follow_tab();
        // The file was opened with whichever copy of the sheet came first.
        self.sync();
    }
    /// A view of another kind wants a file opened: in a pane beside it, or where it is open already.
    pub(crate) fn open_from(&mut self, from: EntityId, path: PathBuf, beside: bool, cx: &mut Context<Self>) {
        let here = self.sheets.values().any(|s| is_file(s.doc.path(), &path));
        let there = self.other_panes().into_iter().find(|p| p.read(cx).sheets.values().any(|s| is_file(s.doc.path(), &path)));
        self.asked = Some((from, path, beside, if here { Some(self.id()) } else { there.map(|p| p.entity_id()) }));
        cx.notify();
    }
    /// Done when drawing, which has the window that a new pane needs.
    fn answer_guest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((from, path, beside, open)) = self.asked.take() else { return };
        let me = self.me.clone();
        window.defer(cx, move |window, cx| {
            let Some(main) = me.upgrade() else { return };
            let group = main.read(cx).group.clone();
            if let Some(pane) = open.and_then(|id| group.editors().into_iter().find(|p| p.entity_id() == id)) {
                pane.update(cx, |p, cx| p.open(path, None, cx));
                if !group.shows(pane.entity_id()) {
                    group.put(from, false, Leaf::Main, cx);
                }
                return group.focus(pane.entity_id(), window, cx);
            }
            main.update(cx, |main, cx| {
                if beside || !group.shows(main.id()) {
                    let result = main.show_beside(Beside::File(path, None), false, window, cx);
                    main.say(result);
                } else {
                    main.open(path, None, cx);
                }
                cx.notify();
            });
        });
    }

    // What the panes tell each other

    /// After a change here the others catch up, whichever way it was made.
    fn tell_others(&mut self, cx: &mut Context<Self>) {
        let _span = crate::profiler::scope("edit", "tell_others");
        // They are told once it is made. Until then the engine has no time to say where it is.
        if self.is_making() {
            return;
        }
        let peers = self.other_panes();
        if peers.is_empty() {
            // Those who come later look for themselves. To say where it is the engine may have to be waited for.
            return self.told.clear();
        }
        let mut marks: Vec<_> = self.sheets.values().chain(self.parked_schematics.values()).map(|s| (s.doc.path().to_owned(), s.doc.mark())).collect();
        marks.sort_unstable();
        if marks == self.told {
            return;
        }
        self.told = marks;
        // This one is being drawn, and one of the others may be holding it.
        cx.defer(move |cx| {
            for peer in peers {
                peer.update(cx, |pane, cx| pane.look_again(cx));
            }
        });
    }
    /// A view of another kind may have written files that panes show.
    pub(crate) fn files_written(&mut self, cx: &mut Context<Self>) {
        self.look_again(cx);
        let peers = self.other_panes();
        cx.defer(move |cx| peers.iter().for_each(|p| p.update(cx, |p, cx| p.look_again(cx))));
        cx.notify();
    }
    /// The project file or its drawing sheet (`.kicad_wks`) was written: every open and parked
    /// sheet in this pane and its peers draws again with it, and unsaved edits stay.
    pub(crate) fn project_written(&mut self, cx: &mut Context<Self>) {
        let done = self.reread_project();
        self.say(done);
        let peers = self.other_panes();
        cx.defer(move |cx| {
            for peer in peers {
                peer.update(cx, |p, cx| {
                    let done = p.reread_project();
                    p.say(done);
                    cx.notify();
                });
            }
        });
        cx.notify();
    }
    /// A symbol library or footprint was saved in this pane: sync any peer panes holding the same
    /// file (currently shown or parked). Clean idle peers reload in place; dirty peers keep their
    /// edits and show a non-destructive notice.
    pub(super) fn library_saved(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let res = self.sync_saved_board_footprint(&path, cx);
        self.say(res);
        let res = self.sync_saved_sheet_symbol(&path, cx);
        self.say(res);
        let peers = self.other_panes();
        cx.defer(move |cx| {
            for peer in peers {
                let path = path.clone();
                peer.update(cx, |p, cx| {
                    let matching: Vec<Entity<LibraryEditor>> = p
                        .open_libraries()
                        .filter(|l| is_file(&l.read(cx).doc.path, &path))
                        .cloned()
                        .collect();
                    for lib in matching {
                        lib.update(cx, |l, cx| l.reload_from_peer_save(cx));
                    }
                    p.title(cx);
                    cx.notify();
                });
            }
        });
    }
    /// Remove a specific library entity and its displayed/origin tab(s) (when no other open
    /// library in this pane uses them).
    fn close_library_entity(
        &mut self,
        target: &Entity<LibraryEditor>,
        origin_path: &Path,
        cx: &App,
    ) {
        let displayed = target.read(cx).doc.path.clone();
        self.parked_libraries.retain(|l| l != target);
        for mode in [EditorMode::Symbol, EditorMode::Footprint] {
            if self.libraries.get(&mode) != Some(target) {
                continue;
            }
            self.libraries.remove(&mode);
            if let Some(i) = self
                .parked_libraries
                .iter()
                .rposition(|l| editor_for(&l.read(cx).doc.path) == Ok(mode))
            {
                let next = self.parked_libraries.remove(i);
                self.libraries.insert(mode, next);
            }
        }
        let drop_displayed = !self.open_libraries().any(|l| {
            let doc = &l.read(cx).doc;
            is_file(&doc.path, &displayed) || is_file(doc.origin_path(), &displayed)
        });
        let drop_origin = !self.open_libraries().any(|l| {
            let doc = &l.read(cx).doc;
            is_file(&doc.path, origin_path) || is_file(doc.origin_path(), origin_path)
        });
        self.tabs.all.retain(|t| {
            if !matches!(t.mode, EditorMode::Symbol | EditorMode::Footprint) {
                return true;
            }
            if drop_displayed && is_file(&t.path, &displayed) {
                return false;
            }
            if drop_origin && is_file(&t.path, origin_path) {
                return false;
            }
            true
        });
        for mode in [EditorMode::Symbol, EditorMode::Footprint] {
            if drop_displayed {
                self.tabs.forget_mru(mode, &displayed);
            }
            if drop_origin {
                self.tabs.forget_mru(mode, origin_path);
            }
        }
        if self.tabs.all.is_empty() {
            self.tabs.at = 0;
        } else {
            self.tabs.at = self.tabs.at.min(self.tabs.all.len() - 1);
        }
        self.follow_tab();
    }

    /// A deferred footprint rename was committed on disk (`from` -> `to`): update local tab paths
    /// and notify peer panes (reloading clean peers to `to`, keeping dirty peers with a notice).
    pub(super) fn library_renamed(
        &mut self,
        from: PathBuf,
        to: PathBuf,
        cx: &mut Context<Self>,
    ) {
        for t in &mut self.tabs.all {
            if matches!(t.mode, EditorMode::Symbol | EditorMode::Footprint)
                && is_file(&t.path, &from)
            {
                t.path = to.clone();
            }
        }
        self.tabs.rename_mru(EditorMode::Symbol, &from, &to);
        self.tabs.rename_mru(EditorMode::Footprint, &from, &to);
        let peers = self.other_panes();
        cx.defer(move |cx| {
            for peer in peers {
                let (from, to) = (from.clone(), to.clone());
                peer.update(cx, |p, cx| {
                    let matching: Vec<Entity<LibraryEditor>> = p
                        .open_libraries()
                        .filter(|l| {
                            let doc = &l.read(cx).doc;
                            is_file(&doc.path, &from)
                                || is_file(doc.origin_path(), &from)
                                || is_file(&doc.path, &to)
                        })
                        .cloned()
                        .collect();
                    for lib in matching {
                        let was_clean = !lib.read(cx).dirty() && !lib.read(cx).busy();
                        lib.update(cx, |l, cx| l.reload_from_peer_rename(&to, cx));
                        if was_clean {
                            for t in &mut p.tabs.all {
                                if matches!(t.mode, EditorMode::Symbol | EditorMode::Footprint)
                                    && is_file(&t.path, &from)
                                {
                                    t.path = to.clone();
                                }
                            }
                            p.tabs.rename_mru(EditorMode::Symbol, &from, &to);
                            p.tabs.rename_mru(EditorMode::Footprint, &from, &to);
                        }
                    }
                    p.title(cx);
                    cx.notify();
                });
            }
        });
    }

    /// A footprint file was deleted from disk (`pcbnew.ModuleEditor.deleteFootprint`): close ONLY
    /// the emitting library editor and its tab in this pane, and sync peer panes (closing clean
    /// peers, keeping dirty/busy peers open with a non-destructive notice).
    pub(super) fn library_deleted(
        &mut self,
        emitter: Entity<LibraryEditor>,
        origin_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.close_library_entity(&emitter, &origin_path, cx);
        let peers = self.other_panes();
        cx.defer(move |cx| {
            for peer in peers {
                let origin_path = origin_path.clone();
                peer.update(cx, |p, cx| {
                    let matching: Vec<Entity<LibraryEditor>> = p
                        .open_libraries()
                        .filter(|l| {
                            let doc = &l.read(cx).doc;
                            is_file(&doc.path, &origin_path)
                                || is_file(doc.origin_path(), &origin_path)
                        })
                        .cloned()
                        .collect();
                    for lib in matching {
                        if !lib.read(cx).dirty() && !lib.read(cx).busy() {
                            p.close_library_entity(&lib, &origin_path, cx);
                        } else {
                            lib.update(cx, |l, cx| l.note_deleted_in_peer(cx));
                        }
                    }
                    p.title(cx);
                    cx.notify();
                });
            }
        });
    }
    /// Something was changed or saved in another pane, or by an agent.
    pub(super) fn look_again(&mut self, cx: &mut Context<Self>) {
        // `watch_files` reads a file that someone else wrote, once no tool holds on to it.
        self.sheets.values_mut().chain(self.parked_schematics.values_mut()).for_each(|s| s.look = true);
        // Saved under another name in another pane.
        let parked = std::mem::take(&mut self.parked_schematics);
        self.parked_schematics = parked.into_values().map(|s| (s.doc.path().to_owned(), s)).collect();
        if self.seen_tree != self.group.sheets.get() {
            self.seen_tree = self.group.sheets.get();
            let read = self.reread_tree();
            self.say(read);
        }
        self.stale_3d |= self.mode() == EditorMode::Viewer3D && self.sheets.get_mut(&EditorMode::Pcb).is_some_and(|s| s.doc.behind().unwrap_or(false));
        self.title(cx);
        self.sync();
        self.update_3d(cx);
        cx.notify();
    }
    /// What is under the pointer or chosen here lights up in the others.
    fn show_probe(&mut self, cx: &mut Context<Self>) {
        let _span = crate::profiler::scope("edit", "show_probe");
        // A mouse tells of more places than there are pictures.
        let pointed = self.hover_at.take();
        if let Some(raw) = pointed {
            self.hover = self.under_pointer(raw);
        }
        let copy = self.hierarchy.active_path.clone();
        let others = self.other_panes();
        let now = match self.sheet() {
            Ok(sheet) => Shown { file: sheet.doc.path().to_owned(), copy, revision: sheet.doc.revision(), chosen: sheet.tools.ordered_shared(), to: others.len() },
            Err(_) => Shown::default(),
        };
        // Moving over a sheet shows what is there until something is chosen, by hand, key or agent.
        if self.probed.0.chosen != now.chosen || self.probed.0.copy != now.copy || self.probed.0.file != now.file {
            self.hover = None;
        }
        // An edit may have taken the item from under a pointer that stands still.
        if pointed.is_none() && self.probed.0.revision != now.revision {
            self.hover = None;
        }
        // What the others are told of it is asked of the document, which they are better told of once it is done.
        if self.sheet().is_ok_and(|s| s.doc.has_pending_commit()) {
            return;
        }
        let chosen = self.probed.0 != now;
        if !chosen && self.probed.1 == self.hover {
            return self.send_waiting_probes(cx);
        }
        let moved = self.probed.0.chosen != now.chosen;
        let switched = self.probed.0.file != now.file || self.probed.0.copy != now.copy;
        if switched {
            self.clear_live_probe(cx);
        }
        if switched || self.probed.0.revision != now.revision {
            self.refresh_received_probe(cx);
        }
        if switched {
            // What a system's view points at may be on the board that is shown now.
            self.ask_guests(cx);
        }
        self.probed = (now, self.hover);
        if self.hover.is_some() {
            // The pointer is here, so it is no longer over any of them.
            cx.defer(move |cx| others.iter().for_each(|p| p.update(cx, |p, _| (p.hover, p.hover_at, p.probed.1) = (None, None, None))));
        }
        self.live_probe(self.hover, moved, cx);
        self.send_waiting_probes(cx);
    }
    /// The item under the pointer, while nothing is being done and another pane could show it.
    pub(super) fn see_hover(&mut self, raw: XY, idle: bool) {
        let seen = self.group.is_split() || !self.group.hosted().is_empty();
        self.hover_at = (idle && seen).then_some(raw);
        if self.hover_at.is_none() {
            self.hover = None;
        }
    }
    fn under_pointer(&mut self, raw: XY) -> Option<u64> {
        let (sheet, filter) = self.picked().ok()?;
        if sheet.tools.mode() != &Mode::Select || sheet.tools.busy() {
            return None;
        }
        sheet.picking(filter).1.hit(raw)
    }

    pub(super) fn draw_group(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.answer_guest(window, cx);
        if self.group.main.entity_id() == self.id() {
            self.group.drawn_in(window);
        }
        if self.group.main.entity_id() != self.id() || !self.group.is_cut() {
            return self.alone(window, cx).into_any_element();
        }
        let own = self.own.get_or_insert_with(|| {
            let (me, main) = (self.me.clone(), cx.entity());
            cx.new(|cx| {
                cx.observe(&main, |_, _, cx: &mut Context<Own>| cx.notify()).detach();
                Own(me)
            })
        }).clone();
        let (group, theme) = (self.group.clone(), self.theme);
        group.render(own.into(), &theme, cx).into_any_element()
    }
    /// What is shown changed since the last picture, or was left for the others to know.
    pub(super) fn keep_up(&mut self, cx: &mut Context<Self>) {
        let _span = crate::profiler::scope("edit", "keep_up");
        self.await_moves(cx);
        self.follow_tab();
        self.follow_library_tab(cx);
        self.tell_others(cx);
        self.show_probe(cx);
        self.tell_events(cx);
    }

    pub(super) fn tab_row(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = self.theme;
        let width = self.pane_width.get();
        let hosted = self.group.is_hosted(self.id());
        // The host has its own way to put a pane back.
        let split = self.group.may_go(self.id()) && !hosted;
        // The host draws one pane in its window.
        let splits = !hosted;
        let ready = self.now().is_some();
        let shown = ready || self.library_here(cx).is_some();
        let tabs: Vec<_> = self.tabs.all.iter().enumerate().map(|(i, tab)| {
            // Tabs can be of several schematics.
            let place = tab.instance.as_ref().and_then(|p| self.hierarchy.trees().find_map(|t| Some((t, t.find_by_path(p).filter(|n| n.file == tab.path)?))));
            let (tree, node) = place.unzip();
            let file = tab.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            // A sheet goes by its name, and one that is used in several places also by the sheet above.
            let name = match (node, tree) {
                (Some(n), Some(tree)) if n.depth > 0 => {
                    let several = self.tabs.all.iter().filter(|t| t.path == tab.path && t.mode == tab.mode).count() > 1;
                    if several { tree.name_path(&n.instance_path).trim_matches('/').to_owned() } else { n.name.clone() }
                }
                _ if tab.mode == EditorMode::Viewer3D => format!("{file} 3D"),
                _ => file,
            };
            (i, name, tab.icon(), tab.path.clone(), i == self.tabs.at && shown)
        }).collect();
        let unsaved: Vec<bool> = tabs.iter().map(|t| {
            self.sheets.values_mut().chain(self.parked_schematics.values_mut()).find(|s| s.doc.path() == t.3).is_some_and(|s| s.doc.dirty())
                || self.libraries.values().chain(&self.parked_libraries).map(|l| l.read(cx)).any(|l| l.doc.path == t.3 && l.dirty())
        }).collect();
        let id = self.id();
        let button = |name: &'static str, image, label: &'static str, key: &'static str| {
            icon_button((name, id), image, label, key, false, &theme).size(px(TABS - 4.))
        };
        div()
            .flex()
            .flex_none()
            .w_full()
            .h(px(TABS))
            .items_center()
            .bg(theme.panel())
            .border_b_1()
            .border_color(theme.line())
            .text_size(px(11.))
            .child(
                div().id(("tabs", id)).flex().flex_1().h_full().min_w_0().overflow_x_scroll().children(tabs.into_iter().zip(unsaved).map(|((i, name, image, path, on), unsaved)| {
                    let tint = if on { theme.text() } else { theme.dim() };
                    div()
                        .id(("tab", i))
                        .group("tab")
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .h_full()
                        .px_2()
                        .cursor_pointer()
                        .border_r_1()
                        .border_color(theme.line())
                        .text_color(tint)
                        .when(on, |d| d.bg(theme.bg()))
                        .hover(|d| d.bg(theme.hover()))
                        .tooltip(ui::icons::tooltip(path.display().to_string(), "", &theme))
                        .child(icon(image).size(px(13.)).text_color(tint))
                        .child(div().max_w(px(180.)).truncate().child(name))
                        .when(unsaved, |d| d.child(div().text_color(theme.warn()).child("●")))
                        .child(
                            div().id(("close-tab", i)).size(px(14.)).flex().items_center().justify_center().invisible().group_hover("tab", |d| d.visible())
                                .hover(|d| d.bg(theme.active()))
                                .child(icon(Icon::Close).size(px(10.)).text_color(tint))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_tab(i, window, cx);
                                })),
                        )
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| this.go_to_tab(i, cx)))
                        .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, window, cx| this.close_tab(i, window, cx)))
                })),
            )
            .when(shown && splits, |d| {
                let beside = |mode| cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
                    this.run(Command::Beside(mode), window, cx);
                });
                let other = if self.mode() == EditorMode::Schematic { EditorMode::Pcb } else { EditorMode::Schematic };
                let (image, label) = if other == EditorMode::Pcb { (Icon::Pcb, "Board Beside") } else { (Icon::Schematic, "Schematic Beside") };
                let room = ready && (width == 0. || width > 420.);
                d.when(room, |d| {
                    d.child(button("beside", image, label, "").on_click(beside(other)))
                        .when(self.mode() != EditorMode::Viewer3D, |d| d.child(button("3d-beside", Icon::View3d, "3D View Beside", "").on_click(beside(EditorMode::Viewer3D))))
                })
                .child(button("split-right", Icon::SplitRight, "Split Right", "Ctrl+\\").on_click(cx.listener(|this, _, window, cx| this.run(Command::SplitRight, window, cx))))
                .child(button("split-down", Icon::SplitDown, "Split Down", "Ctrl+Shift+\\").on_click(cx.listener(|this, _, window, cx| this.run(Command::SplitDown, window, cx))))
                .child(button("new-window", Icon::WindowNew, "Open in New Window", "Ctrl+Alt+N").on_click(cx.listener(|this, _, window, cx| this.run(Command::NewWindow, window, cx))))
            })
            .when(split, |d| {
                d.child(button("close-pane", Icon::Close, "Close Pane", "Ctrl+Shift+W").on_click(cx.listener(move |this, _, window, cx| this.close_leaf(id, window, cx))))
            })
    }
}
fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}
impl Sheet {
    fn come_back(&mut self, left: Option<Left>) {
        let Some(Left { camera: (center, scale), chosen }) = left else { return };
        self.view.set_camera(center, scale);
        self.tools.selection = chosen;
        self.stale = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    /// A schematic with R1 and a sheet below it, and the board with R1's footprint.
    #[cfg(target_os = "linux")]
    fn two_window_project(dir: &Path) {
        let id = |n: u32| format!("70000000-0000-4000-8000-{n:012}");
        let small = "(effects (font (size 1.27 1.27)))";
        let symbol = format!(r#"(symbol "T:R" (in_bom yes) (on_board yes) (property "Reference" "R" (at 0 0 0) {small}) (property "Value" "R" (at 0 0 0) {small})
            (symbol "R_1_1" (rectangle (start -1 -2) (end 1 2) (stroke (width 0.2) (type default)) (fill (type none)))
                (pin passive line (at 0 3.81 270) (length 1.27) (name "~" {small}) (number "1" {small})) (pin passive line (at 0 -3.81 90) (length 1.27) (name "~" {small}) (number "2" {small}))))"#);
        let part = format!(r#"(symbol (lib_id "T:R") (at 100 100 0) (unit 1) (in_bom yes) (on_board yes) (dnp no) (uuid "{}") (property "Reference" "R1" (at 103 99 0) {small}) (property "Value" "10k" (at 103 101 0) {small})
            (pin "1" (uuid "{}")) (pin "2" (uuid "{}")) (instances (project "top" (path "/{}" (reference "R1") (unit 1)))))"#, id(10), id(11), id(12), id(1));
        let below = format!(r#"(sheet (at 50 50) (size 10 10) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
            (property "Sheetname" "sub" (at 50 49 0) {small}) (property "Sheetfile" "sub.kicad_sch" (at 50 71 0) {small}) (instances (project "top" (path "/{}" (page "2")))))"#, id(20), id(1));
        for (n, name, symbols, body) in [(1, "top", symbol, format!("{part} {below}")), (2, "sub", String::new(), String::new())] {
            std::fs::write(dir.join(name).with_extension("kicad_sch"), format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols {symbols}) {body} (embedded_fonts no))"#, id(n))).unwrap();
        }
        std::fs::write(dir.join("top.kicad_pro"), "{}").unwrap();
        let board = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample/carrier/carrier.kicad_pcb");
        std::fs::copy(board, dir.join("top.kicad_pcb")).unwrap();
    }

    /// The board in the main window and the schematic in one of its own: both show the same documents, each lights up
    /// what is chosen in the other, and nothing is lost when the second window closes.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn an_editor_in_a_window_of_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        two_window_project(&dir);
        let done = Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let at = move |f: &str| dir.join(f);
            let mut made = None;
            struct Shows(Entity<KicadBloodPane>);
            impl Render for Shows {
                fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div().size_full().child(self.0.clone()) }
            }
            let first = cx.open_window(WindowOptions::default(), |window, cx| {
                let options = Options { started: Instant::now(), path: Some(at("top.kicad_pcb")), socket: None, timings: false };
                let host = cx.new(|cx| KicadBloodPane::new(options, window, cx));
                made = Some(host.clone());
                cx.new(|_| Shows(host))
            }).unwrap();
            let host = made.unwrap();
            cx.spawn(async move |cx| {
                let until = async |cx: &mut gpui::AsyncApp, what: &str, of: &Entity<KicadBloodPane>, ready: &dyn Fn(&mut KicadBloodPane) -> bool| {
                    for _ in 0..200 {
                        cx.background_executor().timer(Duration::from_millis(25)).await;
                        if of.update(cx, |p, _| ready(p)).unwrap() { return }
                    }
                    panic!("{what}: {:?}", of.update(cx, |p, _| p.message.clone()));
                };
                let apart = async |cx: &mut gpui::AsyncApp| {
                    let mut made = None;
                    let window = cx.update(|cx| cx.open_window(WindowOptions::default(), |window, cx| {
                        let pane = host.update(cx, |p, cx| p.open_apart(at("top.kicad_sch"), window, cx)).unwrap();
                        made = Some(pane.clone());
                        cx.new(|_| Shows(pane))
                    })).unwrap().unwrap();
                    (window, made.unwrap())
                };
                until(cx, "the board opens", &host, &|p| p.sheets.contains_key(&EditorMode::Pcb)).await;
                let (window, second) = apart(cx).await;
                until(cx, "the schematic opens", &second, &|p| p.sheets.contains_key(&EditorMode::Schematic) && p.hierarchy.tree.is_some()).await;
                assert_eq!(host.update(cx, |p, _| (p.mode(), p.in_split(), p.group.is_split())).unwrap(), (EditorMode::Pcb, false, false), "the board stays where it is");

                // Each shows what is chosen in the other.
                let choose = |cx: &mut gpui::AsyncApp, of: &Entity<KicadBloodPane>, name: Option<&str>| of.update(cx, |p, cx| {
                    let s = p.sheet().unwrap();
                    let id = name.map(|n| s.doc.find(n).unwrap());
                    s.tools.selection = id.into_iter().collect();
                    cx.notify();
                }).unwrap();
                let lit = |p: &mut KicadBloodPane| p.probe_from.as_ref().is_some_and(|(_, e)| e.references == ["R1"]) && p.sheet().unwrap().scene.probe_bounds().is_some();
                choose(cx, &second, Some("R1"));
                until(cx, "the board shows the symbol's part", &host, &lit).await;
                choose(cx, &second, None);
                until(cx, "and no longer does", &host, &|p| p.probe_from.is_none()).await;
                choose(cx, &host, Some("R1"));
                until(cx, "the schematic shows the footprint's part", &second, &lit).await;
                choose(cx, &host, None);

                // What is changed in the second window is unsaved for both, and is not lost when it closes.
                let text = |n: u32| format!(r#"(label "N{n}" (at 50 {n} 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "71000000-0000-4000-8000-{n:012}"))"#);
                let add = |cx: &mut gpui::AsyncApp, of: &Entity<KicadBloodPane>, n: u32| of.update(cx, |p, cx| {
                    p.sheet().unwrap().doc.rewrite("Label", &[crate::editors::sexpr::parse(&text(n)).unwrap()]).unwrap();
                    cx.notify();
                }).unwrap();
                add(cx, &second, 30);
                until(cx, "the change is unsaved", &second, &|p| p.sheet().unwrap().doc.unsaved_now()).await;
                assert_eq!(host.update(cx, |p, cx| p.unsaved(cx)).unwrap(), [at("top.kicad_sch")]);
                let weak = second.downgrade();
                window.update(cx, |_, window, _| window.remove_window()).unwrap();
                first.update(cx, |_, window, cx| KicadBloodPane::dock(&host, &second, window, cx)).unwrap();
                drop(second);
                until(cx, "the schematic is here again", &host, &|p| p.group.hosted().is_empty() && p.mode() == EditorMode::Schematic).await;
                host.update(cx, |p, cx| {
                    assert!(p.sheet().unwrap().doc.text().unwrap().contains("N30") && p.unsaved(cx) == [at("top.kicad_sch")]);
                    assert!(p.sheets.contains_key(&EditorMode::Pcb) && !p.group.is_split() && p.other_panes().is_empty());
                    assert!(p.tabs.all.iter().any(|t| t.mode == EditorMode::Pcb), "the board keeps its tab");
                }).unwrap();
                cx.background_executor().timer(Duration::from_millis(100)).await;
                assert!(weak.upgrade().is_none(), "the second pane is held");

                // Changes to a sheet that only the second window has open come back beside the first.
                host.update(cx, |p, cx| p.enter(EditorMode::Pcb, cx)).unwrap();
                let (window, second) = apart(cx).await;
                until(cx, "the schematic opens again", &second, &|p| p.sheets.contains_key(&EditorMode::Schematic) && p.hierarchy.tree.is_some()).await;
                second.update(cx, |p, _| p.activate_schematic_sync(&at("sub.kicad_sch"), None).unwrap()).unwrap();
                add(cx, &second, 40);
                second.update(cx, |p, _| p.activate_schematic_sync(&at("top.kicad_sch"), None).unwrap()).unwrap();
                window.update(cx, |_, window, _| window.remove_window()).unwrap();
                first.update(cx, |_, window, cx| KicadBloodPane::dock(&host, &second, window, cx)).unwrap();
                until(cx, "it is beside the first", &host, &|p| p.group.hosted().is_empty() && p.group.is_split()).await;
                assert!(host.update(cx, |p, cx| p.unsaved(cx)).unwrap().contains(&at("sub.kicad_sch")));
                assert!(second.update(cx, |p, _| p.in_split()).unwrap());
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// A host with bars of its own draws the board and the schematic beside each other in one window: neither draws
    /// any, each stays on its page, and what the host shows and asks goes through the pane.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn a_host_draws_the_bars_around_two_editors_in_one_window() {
        use crate::ui::{ChromeMode, ToolKind, UiAction};
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        two_window_project(&dir);
        // With a zone that was never poured.
        let board = std::fs::read_to_string(dir.join("top.kicad_pcb")).unwrap();
        let zone = r#"(zone (net 2) (net_name "GND") (layer "F.Cu") (uuid "72000000-0000-4000-8000-000000000001") (hatch edge 0.5) (connect_pads (clearance 0.5)) (min_thickness 0.25) (fill yes (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts (xy 2 2) (xy 58 2) (xy 58 38) (xy 2 38)))) )"#;
        std::fs::write(dir.join("top.kicad_pcb"), format!("{} {zone}", board.trim_end().strip_suffix(')').unwrap())).unwrap();
        let done = Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let at = move |f: &str| dir.join(f);
            struct Beside(Vec<Entity<KicadBloodPane>>);
            impl Render for Beside {
                fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                    div().size_full().flex().children(self.0.iter().map(|p| div().w(gpui::relative(0.5)).h_full().child(p.clone())))
                }
            }
            let mut made = None;
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                let options = Options { started: Instant::now(), path: Some(at("top.kicad_pcb")), socket: None, timings: false };
                let host = cx.new(|cx| KicadBloodPane::with_chrome(options, ChromeMode::Host, window, cx));
                host.update(cx, |p, cx| p.lock_page(Some(EditorMode::Pcb), cx));
                let second = host.update(cx, |p, cx| p.open_apart(at("top.kicad_sch"), window, cx)).unwrap();
                second.update(cx, |p, cx| p.lock_page(Some(EditorMode::Schematic), cx));
                made = Some((host.clone(), second.clone()));
                cx.new(|_| Beside(vec![host, second]))
            }).unwrap();
            let (host, second) = made.unwrap();
            let wanted = Rc::new(std::cell::RefCell::new(vec![]));
            let heard = wanted.clone();
            cx.subscribe(&host, move |_, e: &crate::editors::pane::PageWanted, _| heard.borrow_mut().push(e.0)).detach();
            cx.spawn(async move |cx| {
                let until = async |cx: &mut gpui::AsyncApp, what: &str, of: &Entity<KicadBloodPane>, ready: &dyn Fn(&mut KicadBloodPane) -> bool| {
                    for _ in 0..200 {
                        cx.background_executor().timer(Duration::from_millis(25)).await;
                        if of.update(cx, |p, _| ready(p)).unwrap() { return }
                    }
                    panic!("{what}: {:?}", of.update(cx, |p, _| p.message.clone()));
                };
                until(cx, "the board opens", &host, &|p| p.sheets.contains_key(&EditorMode::Pcb)).await;
                until(cx, "the schematic opens", &second, &|p| p.sheets.contains_key(&EditorMode::Schematic) && p.hierarchy.tree.is_some()).await;
                let modes = |cx: &mut gpui::AsyncApp| [&host, &second].map(|p| p.update(cx, |p, _| (p.mode(), p.chrome_mode())).unwrap());
                assert_eq!(modes(cx), [(EditorMode::Pcb, ChromeMode::Host), (EditorMode::Schematic, ChromeMode::Host)]);
                assert!(!host.update(cx, |p, _| p.in_split() || p.group.is_apart(p.id())).unwrap());

                // The drawing has the whole of each half, to the top and the bottom of the window.
                cx.background_executor().timer(Duration::from_millis(200)).await;
                let size = window.update(cx, |_, window, _| window.viewport_size()).unwrap();
                for pane in [&host, &second] {
                    let [w, h] = pane.update(cx, |p, _| p.sheet().unwrap().view.size_px().unwrap()).unwrap();
                    let [width, height] = [f64::from(f32::from(size.width)) / 2., f64::from(f32::from(size.height))];
                    assert!((w - width).abs() < 2. && (h - height).abs() < 2., "{w} x {h} of {width} x {height}");
                }

                // What the host shows.
                let state = host.update(cx, |p, _| p.studio_state()).unwrap();
                assert!(!state.layers.is_empty() && !state.dirty && state.zone_stale && state.path == Some(at("top.kicad_pcb")), "{state:?}");
                let outline = second.update(cx, |p, _| p.studio_outline()).unwrap();
                assert_eq!(outline.sheets.iter().map(|s| (s.depth, s.active)).collect::<Vec<_>>(), [(0, true), (1, false)]);
                assert_eq!(outline.parts.iter().map(|p| (&*p.reference, &*p.value)).collect::<Vec<_>>(), [("R1", "10k")]);
                let again = second.update(cx, |p, _| p.studio_outline()).unwrap();
                assert!(Rc::ptr_eq(&outline.parts, &again.parts), "read again without a change");
                let parts = host.update(cx, |p, _| p.studio_outline()).unwrap();
                assert!(parts.sheets.is_empty() && parts.parts.iter().any(|p| p.reference == "R1" && p.layer.as_deref() == Some("F.Cu")), "{parts:?}");
                assert!(!parts.nets.is_empty() && parts.zones == 1, "{parts:?}");

                // What it asks: a part of the outline, a tool, and another page, which the pane leaves to it.
                second.update(cx, |p, cx| p.show_item(outline.parts[0].id, cx)).unwrap();
                until(cx, "the symbol is selected", &second, &|p| p.studio_state().selection.is_some()).await;
                until(cx, "the board shows its footprint", &host, &|p| p.probe_from.is_some()).await;
                window.update(cx, |_, window, cx| host.update(cx, |p, cx| {
                    p.dispatch(UiAction::SelectTool(ToolKind::Measure), window, cx);
                    p.dispatch(UiAction::SwitchMode(EditorMode::Schematic), window, cx);
                    p.run(crate::editors::keymap::Command::Page(EditorMode::Viewer3D), window, cx);
                })).unwrap();
                until(cx, "the tool is in hand", &host, &|p| p.studio_state().tool == ToolKind::Measure).await;
                assert_eq!(*wanted.borrow(), [EditorMode::Schematic, EditorMode::Viewer3D]);
                assert_eq!(modes(cx).map(|m| m.0), [EditorMode::Pcb, EditorMode::Schematic]);

                // The zone is out of date until it is poured, and again when that is undone.
                let tool = |cx: &mut gpui::AsyncApp, tool| window.update(cx, |_, window, cx| host.update(cx, |p, cx| p.dispatch(UiAction::SelectTool(tool), window, cx))).unwrap();
                tool(cx, ToolKind::Select);
                tool(cx, ToolKind::FillZones);
                until(cx, "the zone is poured", &host, &|p| { let s = p.studio_state(); !s.zones_filling && !s.zone_stale && s.dirty && s.can_undo }).await;
                window.update(cx, |_, window, cx| host.update(cx, |p, cx| p.dispatch(UiAction::Undo, window, cx))).unwrap();
                until(cx, "the zone is out of date", &host, &|p| p.studio_state().zone_stale).await;

                // Another program writes the schematic.
                let text = std::fs::read_to_string(at("top.kicad_sch")).unwrap();
                std::fs::write(at("top.kicad_sch"), text.replace("\"10k\"", "\"22k\"")).unwrap();
                host.update(cx, |p, cx| p.check_external_writes(cx)).unwrap();
                until(cx, "the new value", &second, &|p| p.studio_outline().parts.iter().any(|p| p.value == "22k")).await;

                // The bars come and go for both, and a schematic that is given back does not take the board's page.
                host.update(cx, |p, cx| p.set_chrome_mode(ChromeMode::Standalone, cx)).unwrap();
                until(cx, "both have bars", &second, &|p| p.chrome_mode() == ChromeMode::Standalone).await;
                host.update(cx, |p, cx| p.set_chrome_mode(ChromeMode::Host, cx)).unwrap();
                window.update(cx, |root, window, cx| {
                    root.0.pop();
                    KicadBloodPane::dock(&host, &second, window, cx);
                    cx.notify();
                }).unwrap();
                drop(second);
                until(cx, "the schematic is given back", &host, &|p| p.group.hosted().is_empty()).await;
                cx.background_executor().timer(Duration::from_millis(100)).await;
                assert_eq!(host.update(cx, |p, _| p.mode()).unwrap(), EditorMode::Pcb);
                assert_eq!(wanted.borrow().len(), 2);
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn idle_release_checks_every_pane_and_guest() {
        Application::new().with_assets(crate::ui::icons::Assets).run(|cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                let options = Options { started: Instant::now(), path: None, socket: None, timings: false };
                let host = cx.new(|cx| KicadBloodPane::new(options, window, cx));
                let board = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample/carrier/carrier.kicad_pcb");
                host.update(cx, |p, cx| p.show_beside(Beside::File(board, None), false, window, cx)).unwrap();
                let child = host.read(cx).other_panes().remove(0);
                cx.spawn(async move |cx| {
                    for _ in 0..100 {
                        cx.background_executor().timer(Duration::from_millis(50)).await;
                        if child.update(cx, |p, _| p.sheets.contains_key(&EditorMode::Pcb)).unwrap() {
                            break;
                        }
                    }
                    cx.update(|cx| {
                        let idle = |cx: &mut App| host.update(cx, |p, cx| p.prepare_idle_release(cx));
                        std::thread::scope(|threads| {
                            let (ready, wait) = std::sync::mpsc::channel();
                            let (done, hold) = std::sync::mpsc::channel();
                            threads.spawn(move || {
                                let _turn = crate::engine::try_idle_turn().unwrap();
                                ready.send(()).unwrap();
                                let _ = hold.recv_timeout(Duration::from_secs(2));
                            });
                            wait.recv().unwrap();
                            assert!(!idle(cx));
                            done.send(()).unwrap();
                        });
                        child.update(cx, |p, _| {
                            p.ask(Ask::Property { id: 1, fields: vec![("Value".into(), "old".into())], index: 0 }, "old");
                            let draft = p.prompt.as_mut().unwrap();
                            draft.value = "new".into();
                            draft.typed = true;
                        });
                        assert!(!idle(cx));
                        child.update(cx, |p, _| {
                            assert_eq!(p.prompt.take().unwrap().value, "new");
                            p.board_setup.is_open = true;
                        });
                        assert!(!idle(cx));
                        child.update(cx, |p, _| p.board_setup.is_open = false);
                        let client = child.read(cx).client();
                        assert!(!idle(cx));
                        drop(client);
                        child.update(cx, |p, _| {
                            let mode = EditorMode::Pcb;
                            let doc = &p.sheets[&mode].doc;
                            p.transactions.insert(1, Transaction {
                                actor: "agent".into(), mode, on: doc.handle(), path: doc.path().into(), edits: 0, pending: vec![],
                            });
                        });
                        assert!(!idle(cx));
                        child.update(cx, |p, _| {
                            p.transactions.clear();
                            let s = p.sheets.get_mut(&EditorMode::Pcb).unwrap();
                            s.shared.lease("agent", "Agent", [0., 0., 1., 1.], vec![], "route").unwrap();
                        });
                        assert!(!idle(cx));
                        child.update(cx, |p, _| p.sheets.get_mut(&EditorMode::Pcb).unwrap().shared.coedit.leases.clear());
                        assert!(idle(cx));
                        let dir = tempfile::tempdir().unwrap();
                        host.update(cx, |p, cx| {
                            let file = dir.path().join("unsaved.kicad_mbsch");
                            let guest = crate::editors::split::guest(
                                &file,
                                p.theme,
                                p.ui.status_bar.unit(),
                                cx,
                            )
                            .unwrap()
                            .unwrap();
                            p.group.put(p.id(), false, Leaf::Guest(guest), cx);
                        });
                        assert!(!idle(cx));
                        cx.quit();
                    }).unwrap();
                }).detach();
                cx.new(|_| EmptyView)
            }).unwrap();
        });
    }

    /// The last tab is closed, and the project's files are listed. Its schematic and its board still open from there.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn an_editor_opens_the_listed_project_when_every_tab_is_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let small = "(effects (font (size 1.27 1.27)))";
        let sheet = format!(r#"(sheet (at 50 50) (size 20 20) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "50000000-0000-4000-8000-000000000002")
            (property "Sheetname" "child" (at 50 49 0) {small}) (property "Sheetfile" "child.kicad_sch" (at 50 71 0) {small}) (instances (project "root" (path "/50000000-0000-4000-8000-000000000001" (page "2")))))"#);
        for (id, name, body) in [(1, "root", sheet.as_str()), (3, "child", "")] {
            let text = format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "50000000-0000-4000-8000-{id:012}") (paper "A4") (lib_symbols) {body} (embedded_fonts no))"#);
            std::fs::write(dir.join(name).with_extension("kicad_sch"), text).unwrap();
        }
        let board = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample/carrier/carrier.kicad_pcb");
        std::fs::copy(board, dir.join("root.kicad_pcb")).unwrap();
        std::fs::write(dir.join("root.kicad_pro"), "{}").unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let options = Options { started: Instant::now(), path: Some(dir.join("root.kicad_sch")), socket: None, timings: false };
            let window = cx.open_window(WindowOptions::default(), |window, cx| cx.new(|cx| KicadBloodPane::new(options, window, cx))).unwrap();
            cx.spawn(async move |cx| {
                macro_rules! until {
                    ($what:expr, $is:expr) => {{
                        let mut seen = false;
                        for _ in 0..200 {
                            cx.background_executor().timer(Duration::from_millis(50)).await;
                            seen = window.update(cx, |p, _, cx| { let is: fn(&KicadBloodPane, &App) -> bool = $is; is(p, cx) }).unwrap();
                            if seen {
                                break;
                            }
                        }
                        assert!(seen, "{}", $what);
                    }};
                }
                macro_rules! close_all {
                    () => {{
                        until!("the project is listed", |p, cx| p.loading.is_none() && !p.tabs.all.is_empty() && p.project.read(cx).project().is_some());
                        window.update(cx, |p, window, cx| {
                            while !p.tabs.all.is_empty() {
                                p.drop_tab(p.tabs.all.len() - 1, window, cx);
                            }
                            assert!(p.mode() == EditorMode::Project && p.sheets.is_empty());
                        }).unwrap();
                    }};
                }
                for (mode, name) in [(EditorMode::Schematic, "root.kicad_sch"), (EditorMode::Pcb, "root.kicad_pcb")] {
                    close_all!();
                    window.update(cx, |p, _, cx| p.enter(mode, cx)).unwrap();
                    until!("the page's own button opens it", |p, _| p.sheets.contains_key(&p.mode()));
                    window.update(cx, |p, _, _| assert_eq!(p.sheets[&mode].doc.path(), dir.join(name))).unwrap();
                }
                for (kind, name) in [(2, "root.kicad_sch"), (2, "child.kicad_sch"), (1, "root.kicad_pcb")] {
                    close_all!();
                    let client = window.update(cx, |p, _, _| p.client()).unwrap();
                    let params = json!({"kind": kind, "document": dir.join(name), "item": "", "focus": false});
                    let answer = cx.background_executor().spawn(async move {
                        client.call_with(IpcCommand::Raw { cmd: "frame.show".into(), params }, Default::default(), Duration::from_secs(20))
                    }).await.unwrap();
                    assert_eq!(answer["status"], 0, "{name}: {answer}");
                    window.update(cx, |p, _, _| {
                        let mode = if kind == 1 { EditorMode::Pcb } else { EditorMode::Schematic };
                        assert_eq!((p.mode(), p.sheets[&mode].doc.path()), (mode, dir.join(name).as_path()), "{answer}");
                    }).unwrap();
                }
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// Root and Mid are saved. Leaf, two sheets below Mid, is open elsewhere, A is parked here; all four are changed.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn a_save_writes_only_the_sheets_it_was_asked_for() {
        use crate::engine::agents::{self, field};
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let at = |name: &str| dir.join(name).with_extension("kicad_sch");
        let u = |n: u32| format!("50000000-0000-4000-8000-{n:012}");
        let small = "(effects (font (size 1.27 1.27)))";
        let label = move |id: u32, text: &str| format!(r#"(label "{text}" (at 50 50 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "{}"))"#, u(id));
        let sheet = move |id: u32, name: &str, path: &str| format!(r#"(sheet (at {id} 50) (size 1 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
            (property "Sheetname" "{name}" (at 50 49 0) {small}) (property "Sheetfile" "{name}.kicad_sch" (at 50 71 0) {small}) (instances (project "root" (path "{path}" (page "{id}")))))"#, u(id));
        let top = format!("/{}", u(1));
        for (id, name, body) in [
            (1, "root", format!("{} {}", sheet(2, "mid", &top), sheet(3, "a", &top))),
            (12, "mid", format!("{} {} {}", label(20, "GONE"), sheet(4, "gone/../via", &format!("{top}/{}", u(2))), format!("{} {}", sheet(5, "under_mid", &format!("{top}/{}", u(2))), sheet(7, "bridge", &format!("{top}/{}", u(2)))))),
            (13, "a", sheet(6, "under_a", &format!("{top}/{}", u(3)))),
            // Only on disk, and named through a folder that is not there.
            // The sheet on it has two file names, of which older engines take the last.
            (17, "via", sheet(9, "leaf", &format!("{top}/{}/{}", u(2), u(4))).replacen("(property \"Sheetfile\"", &format!(r#"(property "Sheetfile" "other.kicad_sch" (at 50 71 0) {small}) (property "Sheet file""#), 1)),
            (14, "leaf", String::new()),
        ] {
            std::fs::write(at(name), format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) {body} (embedded_fonts no))"#, u(id))).unwrap();
        }
        // Between Mid and a sheet that has no file yet.
        let bridge = |inside: &str| format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) {inside} (embedded_fonts no))"#, u(15));
        let below = format!("{top}/{}/{}", u(2), u(7));
        std::fs::write(at("bridge"), bridge(&format!("{} {}", label(21, "GONE"), sheet(8, "unborn", &below)))).unwrap();
        let emptied = bridge("");
        std::fs::write(dir.join("root.kicad_pro"), "{}").unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                let options = Options { started: Instant::now(), path: Some(dir.join("root.kicad_sch")), socket: None, timings: false };
                let host = cx.new(|cx| KicadBloodPane::new(options, window, cx));
                let pane = host.clone();
                cx.spawn(async move |cx| {
                    for _ in 0..200 {
                        cx.background_executor().timer(Duration::from_millis(50)).await;
                        if pane.update(cx, |p, _| p.sheets.contains_key(&EditorMode::Schematic) && p.hierarchy.tree.is_some()).unwrap() {
                            break;
                        }
                    }
                    pane.update(cx, |p, cx| {
                        let at = |name: &str| dir.join(name).with_extension("kicad_sch");
                        let add = |doc: &mut Document, id: u32| doc.rewrite("Label", &[crate::editors::sexpr::parse(&label(id, "NEW")).unwrap()]).unwrap();
                        add(&mut p.sheet().unwrap().doc, 30);
                        let mut a = Document::open_shared(&at("a")).unwrap();
                        add(&mut a, 31);
                        p.parked_schematics.insert(at("a"), Sheet::new(Sheet::read(a, None).unwrap()));
                        let mut leaf = Document::open_shared(&at("leaf")).unwrap();
                        add(&mut leaf, 32);
                        p.hierarchy.new_files = vec![at("under_mid"), at("under_a")];

                        let delete = |file: &str, id: u32| {
                            let document = [vec![8, 1], field(3, &field(2, file.as_bytes()))].concat();
                            let body = [field(1, &field(1, &document)), field(2, &field(1, u(id).as_bytes()))].concat();
                            let command = [field(1, b"type.googleapis.com/kiapi.common.commands.DeleteItems"), field(2, &body)].concat();
                            let request = [field(1, &field(2, b"agent:test")), field(2, &command)].concat();
                            agents::answer(&request, Duration::from_secs(5)).unwrap();
                        };
                        delete("mid.kicad_sch", 20);
                        assert_eq!(crate::engine::unsaved_apart().unwrap(), [at("mid")]);

                        let disk = || ["root", "mid", "a", "leaf", "under_mid", "under_a"].map(|f| std::fs::read(at(f)).ok());
                        let was = disk();
                        let same = |now: &[Option<Vec<u8>>; 6]| std::array::from_fn::<_, 6, _>(|i| now[i] == was[i]);
                        let asked = [at("root"), at("mid")];
                        if agents::saves_one_sheet().unwrap() {
                            p.save_these(&asked, cx).unwrap();
                            assert_eq!(same(&disk()), [false, false, true, true, false, true]);
                            assert!(leaf.unsaved_now());
                        } else {
                            let why = p.save_these(&asked, cx).unwrap_err();
                            assert!(why.contains("would also save leaf.kicad_sch.") && !why.contains("mid"), "{why}");
                            assert_eq!(same(&disk()), [true; 6], "nothing was written");
                            // Asked about that one too.
                            p.save_these(&[at("root"), at("mid"), at("leaf")], cx).unwrap();
                            assert_eq!(same(&disk()), [false, false, true, false, false, true]);
                        }
                        assert_eq!(p.unsaved_sheets(), [at("a")]);

                        // A sheet below Bridge that has no file, only the engine's changed copy. Bridge itself is saved.
                        delete("bridge.kicad_sch", 21);
                        crate::engine::save_apart(&[at("bridge")]).unwrap();
                        std::fs::write(at("unborn"), format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) {} (embedded_fonts no))"#, u(16), label(22, "GONE"))).unwrap();
                        delete("unborn.kicad_sch", 22);
                        std::fs::remove_file(at("unborn")).unwrap();
                        let mut save_mid = |p: &mut KicadBloodPane, part| {
                            delete("mid.kicad_sch", part);
                            let mut apart = crate::engine::unsaved_apart().unwrap();
                            apart.sort();
                            assert_eq!(apart, [at("mid"), at("unborn")]);
                            if part == 4 {
                                // Another program takes the sheet out of Bridge's file, not out of the open copy.
                                std::fs::write(at("bridge"), &emptied).unwrap();
                            }
                            let was = std::fs::read(at("mid")).unwrap();
                            let saved = p.save_these(&[at("mid")], cx);
                            if agents::saves_one_sheet().unwrap() {
                                saved.unwrap();
                                assert_ne!(std::fs::read(at("mid")).unwrap(), was);
                            } else {
                                let why = saved.unwrap_err();
                                assert!(why.contains("would also save unborn.kicad_sch."), "{why}");
                                assert_eq!(std::fs::read(at("mid")).unwrap(), was);
                            }
                            assert!(!at("unborn").exists());
                        };
                        save_mid(p, 5);
                        let _bridge = Document::open_shared(&at("bridge")).unwrap();
                        save_mid(p, 4);
                        assert_eq!(std::fs::read_to_string(at("bridge")).unwrap(), emptied);
                    }).unwrap();
                    ended.set(true);
                    cx.update(|cx| cx.quit()).unwrap();
                }).detach();
                host
            }).unwrap();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// Project Q in a folder of project P, each in a pane of its own, with a sheet of the same name in both and one
    /// that they share. Agents change sheets that nobody has open.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn two_projects_keep_to_their_own_sheets() {
        use crate::engine::agents::{self, field};
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let u = |n: u32| format!("50000000-0000-4000-8000-{n:012}");
        let small = "(effects (font (size 1.27 1.27)))";
        let sheet = |id: u32, file: &str, root: u32| format!(r#"(sheet (at {id} 50) (size 1 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
            (property "Sheetname" "s{id}" (at 50 49 0) {small}) (property "Sheetfile" "{file}" (at 50 71 0) {small}) (instances (project "x" (path "/{}" (page "{id}")))))"#, u(id), u(root));
        // Ten labels in each, for an agent to delete one at a time.
        let labels = |first: u32| (first..first + 10).map(|id| format!(r#"(label "L{id}" (at 50 {id} 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "{}"))"#, u(id))).collect::<Vec<_>>().join(" ");
        std::fs::create_dir(dir.join("sub")).unwrap();
        for (id, name, body) in [
            (1, "p.kicad_sch", format!("{} {}", sheet(11, "mid.kicad_sch", 1), sheet(12, "shared.kicad_sch", 1))),
            (2, "mid.kicad_sch", labels(20)),
            (3, "shared.kicad_sch", labels(40)),
            (4, "sub/q.kicad_sch", format!("{} {}", sheet(13, "mid.kicad_sch", 4), sheet(14, "../shared.kicad_sch", 4))),
            (5, "sub/mid.kicad_sch", labels(60)),
        ] {
            std::fs::write(dir.join(name), format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) {body} (embedded_fonts no))"#, u(id))).unwrap();
        }
        for name in ["p.kicad_pro", "sub/q.kicad_pro"] {
            std::fs::write(dir.join(name), "{}").unwrap();
        }
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let mut open = |name: &str| {
                let path = Some(dir.join(name));
                let mut pane = None;
                let window = cx.open_window(WindowOptions::default(), |window, cx| {
                    let options = Options { started: Instant::now(), path, socket: None, timings: false };
                    pane = Some(cx.new(|cx| KicadBloodPane::new(options, window, cx)));
                    cx.new(|_| EmptyView)
                }).unwrap();
                (window, pane.unwrap())
            };
            let ((_, p), (q_window, q)) = (open("p.kicad_sch"), open("sub/q.kicad_sch"));
            cx.spawn(async move |cx| {
                for pane in [&p, &q] {
                    for _ in 0..200 {
                        cx.background_executor().timer(Duration::from_millis(50)).await;
                        if pane.update(cx, |p, _| p.sheets.contains_key(&EditorMode::Schematic) && p.hierarchy.tree.is_some()).unwrap() {
                            break;
                        }
                    }
                }
                let files = ["mid.kicad_sch", "shared.kicad_sch", "sub/mid.kicad_sch"].map(|f| dir.join(f));
                let [p_mid, shared, q_mid] = files.clone();
                let disk = || files.clone().map(|f| std::fs::read_to_string(f).unwrap());
                let delete = |root: &str, file: &str, id: u32| {
                    let (folder, project) = root.rsplit_once('/').unwrap_or(("", root));
                    let project = [field(1, project.trim_end_matches(".kicad_sch").as_bytes()), field(2, dir.join(folder).to_str().unwrap().as_bytes())].concat();
                    let document = [vec![8, 1], field(3, &field(2, file.as_bytes())), field(5, &project)].concat();
                    let body = [field(1, &field(1, &document)), field(2, &field(1, u(id).as_bytes()))].concat();
                    let command = [field(1, b"type.googleapis.com/kiapi.common.commands.DeleteItems"), field(2, &body)].concat();
                    let request = [field(1, &field(2, b"agent:test")), field(2, &command)].concat();
                    let agents::Answer::Reply(r) = agents::answer(&request, Duration::from_secs(5)).unwrap() else { panic!("{file} waits") };
                    assert!(agents::part(&r, 2).unwrap().starts_with(&[8, 1]), "{file}: {}", String::from_utf8_lossy(&r));
                };
                let apart = || {
                    let mut all = crate::engine::unsaved_apart().unwrap();
                    all.sort();
                    all
                };
                let of = |pane: &Entity<KicadBloodPane>, cx: &mut gpui::AsyncApp| {
                    let mut all = pane.update(cx, |p, cx| p.unsaved(cx)).unwrap();
                    all.sort();
                    all
                };
                let idle = |pane: &Entity<KicadBloodPane>, cx: &mut gpui::AsyncApp| pane.update(cx, |p, cx| p.prepare_idle_release(cx)).unwrap();
                assert!(idle(&p, cx) && idle(&q, cx), "nothing is changed");

                delete("p.kicad_sch", "mid.kicad_sch", 20);
                delete("sub/q.kicad_sch", "mid.kicad_sch", 60);
                delete("sub/q.kicad_sch", "../shared.kicad_sch", 40);
                assert_eq!(apart(), files, "three sheets, each by its own path");
                // Q's sheets are in P's folder, so P tells of them too. It is not asked the other way round.
                assert_eq!((of(&p, cx), of(&q, cx)), (files.to_vec(), vec![shared.clone(), q_mid.clone()]));
                assert!(!idle(&p, cx) && !idle(&q, cx), "released with unsaved changes");
                // The question names them so that they can be told apart.
                let named = |pane: &Entity<KicadBloodPane>, cx: &mut gpui::AsyncApp| pane.update(cx, |p, _| p.told_apart(&files)).unwrap();
                assert_eq!(named(&p, cx), ["mid.kicad_sch", "shared.kicad_sch", "sub/mid.kicad_sch"]);
                assert_eq!(q.update(cx, |q, _| q.told_apart(&files[1..])).unwrap(), ["shared.kicad_sch", "mid.kicad_sch"]);
                assert_eq!(p.update(cx, |p, _| p.told_apart(&files[2..])).unwrap(), ["sub/mid.kicad_sch"], "not P's own");

                // Ctrl+S in P leaves Q's own sheet alone.
                let was = disk();
                p.update(cx, |p, _| p.save()).unwrap().unwrap();
                let now = disk();
                assert_eq!([0, 1, 2].map(|i| now[i] != was[i]), [true, true, false]);
                assert_eq!(apart(), [q_mid.clone()]);

                // Discard in Q takes back only what it was asked for.
                delete("p.kicad_sch", "mid.kicad_sch", 21);
                delete("p.kicad_sch", "shared.kicad_sch", 41);
                q.update(cx, |q, _| q.drop_apart(&[q_mid.clone(), p_mid.clone()])).unwrap();
                assert_eq!(apart(), [p_mid.clone(), shared.clone()]);
                assert_eq!(disk(), now, "nothing was written");

                // Ctrl+S in Q writes the shared sheet with the change made through P, not P's own.
                q.update(cx, |q, _| q.save()).unwrap().unwrap();
                let now = disk();
                assert!(!now[1].contains(&u(41)) && now[0].contains(&u(21)) && now[2].contains(&u(60)));
                assert_eq!(apart(), [p_mid.clone()]);

                // Q has nothing unsaved and goes. P's change stays, and so does what is changed in the shared sheet later.
                assert!(idle(&q, cx) && !idle(&p, cx));
                q_window.update(cx, |_, window, _| window.remove_window()).unwrap();
                let gone = q.downgrade();
                drop(q);
                cx.background_executor().timer(Duration::from_millis(500)).await;
                assert!(gone.upgrade().is_none(), "Q is still held");
                assert_eq!(apart(), [p_mid.clone()], "P's change went with Q");
                delete("p.kicad_sch", "shared.kicad_sch", 42);
                p.update(cx, |p, _| p.save()).unwrap().unwrap();
                let now = disk();
                assert!(!now[0].contains(&u(21)) && !now[1].contains(&u(42)) && now[2].contains(&u(60)));
                assert!(apart().is_empty() && idle(&p, cx));
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// Two unrelated schematics as tabs of one pane. Each has a change of the person, one of an agent in a sheet
    /// nobody has open, and a new sheet without a file.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn save_writes_the_schematic_on_screen() {
        use crate::engine::agents::{self, field};
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let u = |n: u32| format!("50000000-0000-4000-8000-{n:012}");
        let small = "(effects (font (size 1.27 1.27)))";
        let sheet = move |id: u32, file: &str, root: u32| format!(r#"(sheet (at {id} 50) (size 1 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
            (property "Sheetname" "s{id}" (at 50 49 0) {small}) (property "Sheetfile" "{file}" (at 50 71 0) {small}) (instances (project "x" (path "/{}" (page "{id}")))))"#, u(id), u(root));
        let label = move |id: u32| format!(r#"(label "L{id}" (at 50 {id} 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "{}"))"#, u(id));
        for (n, project) in [(1, "one"), (2, "two")] {
            std::fs::create_dir(dir.join(project)).unwrap();
            for (id, name, body) in [
                (n, "top.kicad_sch", format!("{} {}", sheet(10 + n, "sub.kicad_sch", n), sheet(20 + n, "new.kicad_sch", n))),
                (30 + n, "sub.kicad_sch", format!("{} {}", label(40 + n), label(50 + n))),
            ] {
                std::fs::write(dir.join(project).join(name), format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) {body} (embedded_fonts no))"#, u(id))).unwrap();
            }
            std::fs::write(dir.join(project).join("top.kicad_pro"), "{}").unwrap();
        }
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                let options = Options { started: Instant::now(), path: Some(dir.join("one/top.kicad_sch")), socket: None, timings: false };
                let host = cx.new(|cx| KicadBloodPane::new(options, window, cx));
                let pane = host.clone();
                cx.spawn(async move |cx| {
                    for _ in 0..200 {
                        cx.background_executor().timer(Duration::from_millis(50)).await;
                        if pane.update(cx, |p, _| p.sheets.contains_key(&EditorMode::Schematic) && p.hierarchy.tree.is_some()).unwrap() {
                            break;
                        }
                    }
                    pane.update(cx, |p, cx| {
                        let add = |p: &mut KicadBloodPane, id: u32| p.sheet().unwrap().doc.rewrite("Label", &[crate::editors::sexpr::parse(&label(id)).unwrap()]).unwrap();
                        let delete = |project: &str, id: u32| {
                            let document = [vec![8, 1], if id < 40 { vec![] } else { field(3, &field(2, b"sub.kicad_sch")) }, field(5, &[field(1, b"top"), field(2, dir.join(project).to_str().unwrap().as_bytes())].concat())].concat();
                            let body = [field(1, &field(1, &document)), field(2, &field(1, u(id).as_bytes()))].concat();
                            let command = [field(1, b"type.googleapis.com/kiapi.common.commands.DeleteItems"), field(2, &body)].concat();
                            let request = [field(1, &field(2, b"agent:test")), field(2, &command)].concat();
                            agents::answer(&request, Duration::from_secs(5)).unwrap();
                        };
                        let show = |p: &mut KicadBloodPane, cx: &App, file: &str| {
                            p.activate_schematic_sync(&dir.join(file).with_extension("kicad_sch"), None).unwrap();
                            p.sync();
                            let mark = p.ui.toolbar.dirty;
                            p.title(cx);
                            assert_eq!(p.ui.toolbar.dirty, mark);
                            mark
                        };
                        // Only an agent's change in a sheet nobody has open is marked, and only with its schematic.
                        assert!(!show(p, cx, "one/top"));
                        delete("one", 41);
                        assert_eq!([show(p, cx, "one/top"), show(p, cx, "two/top"), show(p, cx, "one/top")], [true, false, true]);
                        // Opened and given up, it is not marked any more.
                        assert_eq!([show(p, cx, "one/sub"), show(p, cx, "one/top")], [true; 2]);
                        drop(p.parked_schematics.remove(&dir.join("one/sub.kicad_sch")).unwrap());
                        assert!(!show(p, cx, "one/top"));
                        delete("one", 51);
                        assert!(show(p, cx, "one/top"));
                        add(p, 60);
                        assert!(!show(p, cx, "two/top"));
                        add(p, 61);
                        delete("two", 42);
                        p.hierarchy.new_files = vec![dir.join("one/new.kicad_sch"), dir.join("two/new.kicad_sch")];
                        assert_eq!((p.open_trees().count(), p.parked_schematics.len()), (2, 1));
                        p.title(cx);
                        assert!(p.ui.toolbar.dirty);

                        let disk = || ["one/top", "one/sub", "one/new", "two/top", "two/sub", "two/new"].map(|f| std::fs::read(dir.join(f).with_extension("kicad_sch")).ok());
                        let was = disk();
                        let written = |now: &[Option<Vec<u8>>; 6]| std::array::from_fn::<_, 6, _>(|i| now[i] != was[i]);
                        p.save().unwrap();
                        assert_eq!(written(&disk()), [false, false, false, true, true, true]);
                        assert_eq!(p.unsaved_sheets(), [dir.join("one/top.kicad_sch")]);
                        assert_eq!(crate::engine::unsaved_apart().unwrap(), [dir.join("one/sub.kicad_sch")]);
                        // The mark is about what Save writes; the frame, which can be closed, has all.
                        assert!(!show(p, cx, "two/top") && p.dirty(EditorMode::Schematic));
                        assert!(show(p, cx, "one/top"));
                        // Everything, as Save All and closing do.
                        p.activate_schematic_sync(&dir.join("two/top.kicad_sch"), None).unwrap();
                        p.save_here(cx).unwrap();
                        assert_eq!(written(&disk()), [true; 6]);
                        assert!(p.unsaved(cx).is_empty());
                        assert_eq!([show(p, cx, "one/top"), show(p, cx, "two/top")], [false; 2]);

                        // A sheet that its schematic does not name any more is saved only while it is shown.
                        show(p, cx, "one/sub");
                        add(p, 62);
                        show(p, cx, "one/top");
                        delete("one", 11);
                        p.save().unwrap();
                        assert!(!on_screen(&p.hierarchy, &dir.join("one/sub.kicad_sch")));
                        assert_eq!(p.unsaved_sheets(), [dir.join("one/sub.kicad_sch")]);
                        assert!(!show(p, cx, "two/top"));
                        p.save().unwrap();
                        assert_eq!(p.unsaved_sheets(), [dir.join("one/sub.kicad_sch")]);
                        assert!(show(p, cx, "one/sub"));
                        p.save().unwrap();
                        assert!(p.unsaved_sheets().is_empty());

                        // Nor when an agent takes it out of a schematic that is not the sheet shown.
                        let two = |file: &str| dir.join("two").join(file);
                        assert!(!show(p, cx, "two/sub"));
                        add(p, 63);
                        assert!(show(p, cx, "two/new"));
                        delete("two", 12);
                        p.save().unwrap();
                        assert_eq!(p.unsaved_sheets(), [two("sub.kicad_sch")]);
                        assert!(!std::fs::read_to_string(two("top.kicad_sch")).unwrap().contains(&u(12)));

                        // Ctrl+S is back before the disk is. What is done until then stays unsaved.
                        show(p, cx, "two/top");
                        add(p, 64);
                        p.save_behind(cx).unwrap();
                        add(p, 65);
                        assert!(p.is_saving() && p.sheet().unwrap().doc.dirty());
                    }).unwrap();
                    let ended_by_itself = async |cx: &mut gpui::AsyncApp| for _ in 0..200 {
                        cx.background_executor().timer(Duration::from_millis(20)).await;
                        if pane.update(cx, |p, _| !p.is_saving()).unwrap() {
                            return;
                        }
                    };
                    ended_by_itself(cx).await;
                    let top = || std::fs::read_to_string(dir.join("two/top.kicad_sch")).unwrap();
                    assert!(top().contains(&u(64)) && !top().contains(&u(65)));
                    pane.update(cx, |p, cx| {
                        assert!(!p.is_saving() && p.sheet().unwrap().doc.dirty());
                        // Pressed again meanwhile, that one follows.
                        p.save_behind(cx).unwrap();
                        p.sheet().unwrap().doc.rewrite("Label", &[crate::editors::sexpr::parse(&label(66)).unwrap()]).unwrap();
                        p.save_behind(cx).unwrap();
                    }).unwrap();
                    ended_by_itself(cx).await;
                    pane.update(cx, |p, cx| {
                        assert!(top().contains(&u(65)) && top().contains(&u(66)) && !p.sheet().unwrap().doc.dirty());
                        // Who asks what is unsaved, to close it, waits for it.
                        p.sheet().unwrap().doc.rewrite("Label", &[crate::editors::sexpr::parse(&label(67)).unwrap()]).unwrap();
                        p.save_behind(cx).unwrap();
                        assert_eq!(p.unsaved(cx), [dir.join("two/sub.kicad_sch")]);
                        assert!(top().contains(&u(67)) && p.message.is_none(), "{:?}", p.message);
                    }).unwrap();

                    // Asked for once more in one schematic, and gone to another with changes before the first is
                    // written: that one is not saved, also when what was asked for is to take a change back.
                    let one = || std::fs::read_to_string(dir.join("one/top.kicad_sch")).unwrap();
                    for (id, by_itself) in [(70, true), (72, false)] {
                        let add = |p: &mut KicadBloodPane, id: u32| p.sheet().unwrap().doc.rewrite("Label", &[crate::editors::sexpr::parse(&label(id)).unwrap()]).unwrap();
                        pane.update(cx, |p, cx| {
                            p.activate_schematic_sync(&dir.join("one/top.kicad_sch"), None).unwrap();
                            add(p, 80 + id);
                            p.activate_schematic_sync(&dir.join("two/top.kicad_sch"), None).unwrap();
                            add(p, id);
                            p.save_behind(cx).unwrap();
                            p.sheet().unwrap().doc.undo().unwrap();
                            add(p, id + 1);
                            p.sheet().unwrap().doc.undo().unwrap();
                            p.save_behind(cx).unwrap();
                            p.activate_schematic_sync(&dir.join("one/top.kicad_sch"), None).unwrap();
                            if !by_itself {
                                p.settle_saves().unwrap();
                            }
                        }).unwrap();
                        ended_by_itself(cx).await;
                        pane.update(cx, |p, cx| {
                            assert!(!top().contains(&u(id)) && !top().contains(&u(id + 1)), "the change taken back is still in the file");
                            assert!(!one().contains(&u(80 + id)), "saved unasked");
                            assert_eq!(p.unsaved(cx), [dir.join("one/top.kicad_sch"), dir.join("two/sub.kicad_sch")]);
                        }).unwrap();
                    }
                    ended.set(true);
                    cx.update(|cx| cx.quit()).unwrap();
                }).detach();
                host
            }).unwrap();
        });
        assert!(done.get(), "the check did not finish");
    }

    #[cfg(unix)]
    #[test]
    fn a_hierarchy_names_a_sheet_only_by_its_own_path() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let real = base.join("real");
        std::fs::create_dir_all(real.join("sub")).unwrap();
        let sheet = |file: &str| format!("(sheet (at 0 0) (size 10 10) (uuid \"{file}\") (property \"Sheetname\" \"S\") (property \"Sheetfile\" \"{file}\"))");
        let write = |name: &str, body: &str| std::fs::write(real.join(name), format!("(kicad_sch (version 20250114) (generator \"eeschema\") (uuid \"{name}\") (paper \"A4\") (lib_symbols) {body})")).unwrap();
        write("child.kicad_sch", "");
        write("sub/deep.kicad_sch", &sheet("../child.kicad_sch"));
        std::os::unix::fs::symlink("child.kicad_sch", real.join("alias.kicad_sch")).unwrap();
        write("a.kicad_sch", &sheet("alias.kicad_sch"));
        write("b.kicad_sch", &sheet("sub/deep.kicad_sch"));
        std::os::unix::fs::symlink(&real, base.join("link")).unwrap();
        let (child, alias) = (real.join("child.kicad_sch"), real.join("alias.kicad_sch"));
        // The folder of the root may itself be reached through a link: the engine has its real one.
        for folder in [&real, &base.join("link")] {
            let [a, b] = ["a.kicad_sch", "b.kicad_sch"].map(|f| HierarchyTree::from_root(&folder.join(f)).unwrap());
            assert!(in_tree(&b, &alias) && in_tree(&a, &child), "the same file on disk");
            assert!(names(&a, &alias) && !names(&a, &child));
            assert!(names(&b, &child) && !names(&b, &alias));
            assert!(names(&b, &real.join("sub/deep.kicad_sch")) && names(&b, &real.join("b.kicad_sch")));
        }
    }

    #[test]
    fn each_library_has_a_tab_of_its_own() {
        let [a, b, c, f] = ["a.kicad_sym", "b.kicad_sym", "c.kicad_sym", "f.kicad_mod"].map(PathBuf::from);
        let mut tabs = Tabs::default();
        let names = |t: &Tabs| (t.all.iter().map(|t| t.path.to_string_lossy()[..1].to_owned()).collect::<String>(), t.at);
        tabs.show_library(EditorMode::Symbol, &a, &[a.clone()]);
        tabs.show_library(EditorMode::Footprint, &f, &[a.clone(), f.clone()]);
        assert_eq!(names(&tabs), ("af".into(), 1));
        // Back to the first, and a new one goes beside it.
        let open = [a.clone(), b.clone(), f.clone()];
        tabs.show_library(EditorMode::Symbol, &a, &open);
        tabs.show_library(EditorMode::Symbol, &b, &open);
        assert_eq!(names(&tabs), ("abf".into(), 1));
        // Saved under another name it keeps its tab.
        tabs.show_library(EditorMode::Symbol, &c, &[a.clone(), c.clone(), f.clone()]);
        assert_eq!(names(&tabs), ("acf".into(), 1));
        tabs.show_library(EditorMode::Footprint, &f, &open);
        assert_eq!(names(&tabs), ("acf".into(), 2));
        // Nothing is chosen while a tab closes.
        tabs.at = usize::MAX;
        tabs.show_library(EditorMode::Symbol, &b, &open);
        assert_eq!(names(&tabs), ("acfb".into(), 3));
    }

    #[test]
    fn step_mode_tab_cycles_only_matching_mode_tabs() {
        let [a, b, c, c2, f1, f2] = [
            "a.kicad_sym",
            "b.kicad_sym",
            "c.kicad_sym",
            "c_renamed.kicad_sym",
            "f1.kicad_mod",
            "f2.kicad_mod",
        ]
        .map(PathBuf::from);
        let mut tabs = Tabs {
            all: vec![
                Tab { mode: EditorMode::Schematic, path: PathBuf::from("s.kicad_sch"), instance: None, left: None },
                Tab { mode: EditorMode::Symbol, path: a.clone(), instance: None, left: None },
                Tab { mode: EditorMode::Pcb, path: PathBuf::from("b.kicad_pcb"), instance: None, left: None },
                Tab { mode: EditorMode::Symbol, path: b.clone(), instance: None, left: None },
                Tab { mode: EditorMode::Footprint, path: f1.clone(), instance: None, left: None },
                Tab { mode: EditorMode::Symbol, path: c.clone(), instance: None, left: None },
            ],
            at: 1,
            shown: HashMap::new(),
            mru: Vec::new(),
        };
        // Visit B -> C -> A (strip order A, B, C; MRU order [A, C, B]).
        let open = [a.clone(), b.clone(), c.clone(), f1.clone()];
        tabs.show_library(EditorMode::Symbol, &b, &open);
        tabs.show_library(EditorMode::Symbol, &c, &open);
        tabs.show_library(EditorMode::Symbol, &a, &open);
        assert_eq!(tabs.at, 1);
        // From A: Next selects C (index 5), Prev selects B (index 3), matching KiCad MRU.
        assert_eq!(tabs.step_mode_tab(EditorMode::Symbol, false), Some(5));
        assert_eq!(tabs.step_mode_tab(EditorMode::Symbol, true), Some(3));

        // Rename C -> C2 preserves C's MRU position (still Next from A).
        tabs.all[5].path = c2.clone();
        tabs.rename_mru(EditorMode::Symbol, &c, &c2);
        assert_eq!(tabs.step_mode_tab(EditorMode::Symbol, false), Some(5));

        // Closing C2 removes it from MRU; from A, Next and Prev both wrap to B (index 3).
        tabs.all.remove(5);
        tabs.forget_mru(EditorMode::Symbol, &c2);
        assert_eq!(tabs.step_mode_tab(EditorMode::Symbol, false), Some(3));
        assert_eq!(tabs.step_mode_tab(EditorMode::Symbol, true), Some(3));

        // Footprint mode is independent of Symbol MRU.
        tabs.at = 4;
        assert_eq!(tabs.step_mode_tab(EditorMode::Footprint, false), None);
        tabs.show_library(EditorMode::Footprint, &f2, &[a, b, f1.clone(), f2.clone()]);
        assert_eq!(tabs.step_mode_tab(EditorMode::Footprint, false), Some(4));
        // Absent mode returns None.
        assert_eq!(tabs.step_mode_tab(EditorMode::Viewer3D, false), None);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod beside_tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui::{Application, WindowOptions};

    /// The copies `L` and `R` of one sheet side by side: `R` shows another unit of the part.
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn a_pane_beside_shows_its_copy_and_follows_edits() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let u = |n: u32| format!("70000000-0000-4000-8000-{n:012}");
        let small = "(effects (font (size 1.27 1.27)))";
        let head = |n: u32| format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4")"#, u(n));
        let sheet = |name: &str, n: u32| format!(r#"(sheet (at 50 {}) (size 20 10) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
            (property "Sheetname" "{name}" (at 50 49 0) {small}) (property "Sheetfile" "c.kicad_sch" (at 50 71 0) {small}) (instances (project "top" (path "/{}" (page "{n}")))))"#, n * 20, u(n), u(1));
        std::fs::write(dir.join("top.kicad_sch"), format!(r#"{} (lib_symbols) {} {} (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#, head(1), sheet("L", 2), sheet("R", 3))).unwrap();
        let pin = |n: u32| format!(r#"(pin passive line (at {} 0 0) (length 2.54) (name "{n}" {small}) (number "{n}" {small}))"#, n as f64 * 12.7);
        std::fs::write(dir.join("c.kicad_sch"), format!(r#"{} (lib_symbols (symbol "T:U" (property "Reference" "U" (at 0 0 0) {small}) (symbol "U_1_1" {}) (symbol "U_2_1" {})))
            (symbol (lib_id "T:U") (at 50.8 50.8 0) (unit 1) (uuid "{}") (property "Reference" "U1" (at 50.8 40.64 0) {small})
              (instances (project "top" (path "/{root}/{}" (reference "U1") (unit 1)) (path "/{root}/{}" (reference "U2") (unit 2))))) (embedded_fonts no))"#,
            head(4), pin(1), pin(2), u(5), u(2), u(3), root = u(1))).unwrap();
        std::fs::write(dir.join("top.kicad_pro"), "{}").unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let at = move |f: &str| dir.join(f).with_extension("kicad_sch");
            let top = at("top");
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(top), socket: None, timings: false }, window, cx))
            }).unwrap();
            cx.spawn(async move |cx| {
                let left = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                // The name and place of the part as each pane has it on its canvas.
                let part = |p: &KicadBloodPane| {
                    let items = p.sheets.get(&EditorMode::Schematic)?.scene.items();
                    items.iter().find_map(|i| match &i.shape {
                        crate::canvas::Shape::Strokes(lines, .., t) if t.starts_with('U') => Some((t.to_string(), lines.first()?.first()?[0].round())),
                        _ => None,
                    })
                };
                let until = async |pane: &Entity<KicadBloodPane>, cx: &mut gpui::AsyncApp, what: &str, ready: &dyn Fn(&KicadBloodPane) -> bool| {
                    for _ in 0..60 {
                        cx.background_executor().timer(Duration::from_millis(50)).await;
                        if pane.update(cx, |p, _| ready(p)).unwrap() {
                            return;
                        }
                    }
                    let now = pane.update(cx, |p, _| (part(p), p.behind, p.reading, p.message.clone())).unwrap();
                    panic!("{what}: {now:?}");
                };
                until(&left, cx, "opened", &|p| p.sheets.contains_key(&EditorMode::Schematic) && p.hierarchy.tree.is_some()).await;
                let copies = left.update(cx, |p, cx| {
                    let copies: Vec<String> = p.hierarchy.tree.as_ref().unwrap().nodes.iter().filter(|n| is_file(&n.file, &at("c"))).map(|n| n.instance_path.clone()).collect();
                    p.activate_schematic_sync(&at("c"), Some(&copies[0])).unwrap();
                    p.sync();
                    cx.notify();
                    copies
                }).unwrap();
                until(&left, cx, "L", &|p| part(p).is_some_and(|t| t.0 == "U1A")).await;
                window.update(cx, |p, window, cx| p.show_beside(Beside::File(at("c"), Some(copies[1].clone())), false, window, cx)).unwrap().unwrap();
                let right = left.update(cx, |p, _| p.other_panes().remove(0)).unwrap();
                until(&right, cx, "R shows its own copy without the mouse over it", &|p| part(p).is_some_and(|t| t.0 == "U2B")).await;
                let was = left.update(cx, |p, _| part(p).unwrap()).unwrap();
                right.update(cx, |p, cx| {
                    let doc = &mut p.sheet().unwrap().doc;
                    let id = doc.find(&u(5)).unwrap();
                    p.apply(&[Edit::Move { ids: vec![id], delta: [25.4, 0.] }]).unwrap();
                    p.sync();
                    cx.notify();
                }).unwrap();
                until(&left, cx, "L follows an edit in R", &|p| part(p).is_some_and(|t| t.0 == "U1A" && (t.1 - was.1 - 25.).abs() < 2.)).await;
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// The schematics `a` and `b` have the same two sheets: `leaf`, which has no parts and so does not say
    /// whose it is, and `part`, which says both. Beside `b` they belong to `b`.
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn a_sheet_beside_belongs_to_the_schematic_it_was_opened_from() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let u = |n: u32| format!("74000000-0000-4000-8000-{n:012}");
        let small = "(effects (font (size 1.27 1.27)))";
        let head = |n: u32| format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4")"#, u(n));
        let net = |n: u32| format!(r#"(wire (pts (xy 25.4 25.4) (xy 50.8 25.4)) (stroke (width 0) (type default)) (uuid "{}"))
            (global_label "SHARED" (shape input) (at 25.4 25.4 180) {small} (uuid "{}"))"#, u(n), u(n + 1));
        for (name, n) in [("a", 100), ("b", 200)] {
            let sheet = |file: &str, i: u32| format!(r#"(sheet (at 100 {}) (size 20 10) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
                (property "Sheetname" "{file}" (at 100 49 0) {small}) (property "Sheetfile" "{file}.kicad_sch" (at 100 71 0) {small}) (instances (project "{name}" (path "/{}" (page "{i}")))))"#, i * 30, u(n + i), u(n));
            std::fs::write(dir.join(name).with_extension("kicad_sch"), format!(r#"{} (lib_symbols) {} {} {} (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#,
                head(n), net(n + 10), sheet("leaf", 2), sheet("part", 3))).unwrap();
            std::fs::write(dir.join(name).with_extension("kicad_pro"), "{}").unwrap();
        }
        std::fs::write(dir.join("leaf.kicad_sch"), format!(r#"{} (lib_symbols) {} (wire (pts (xy 25.4 76.2) (xy 50.8 76.2)) (stroke (width 0) (type default)) (uuid "{}"))
            (label "SIG" (at 30.48 76.2 0) {small} (uuid "{}")) (embedded_fonts no))"#, head(300), net(301), u(310), u(311))).unwrap();
        std::fs::write(dir.join("part.kicad_sch"), format!(r#"{} (lib_symbols (symbol "T:U" (property "Reference" "U" (at 0 0 0) {small}) (symbol "U_1_1" (pin passive line (at 0 0 0) (length 2.54) (name "1" {small}) (number "1" {small})))))
            {} (symbol (lib_id "T:U") (at 101.6 50.8 0) (unit 1) (uuid "{}") (property "Reference" "U1" (at 101.6 40.64 0) {small})
              (instances (project "a" (path "/{}/{}" (reference "U1") (unit 1))) (project "b" (path "/{}/{}" (reference "U1") (unit 1))))) (embedded_fonts no))"#,
            head(400), net(401), u(410), u(100), u(103), u(200), u(203))).unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let at = move |f: &str| dir.join(f).with_extension("kicad_sch");
            let top = at("b");
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(top), socket: None, timings: false }, window, cx))
            }).unwrap();
            cx.spawn(async move |cx| {
                const S: EditorMode = EditorMode::Schematic;
                let left = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                let until = async |pane: &Entity<KicadBloodPane>, cx: &mut gpui::AsyncApp, ready: &dyn Fn(&KicadBloodPane) -> bool| {
                    for _ in 0..60 {
                        cx.background_executor().timer(Duration::from_millis(50)).await;
                        if pane.update(cx, |p, _| ready(p)).unwrap() { return true }
                    }
                    false
                };
                assert!(until(&left, cx, &|p| p.sheets.contains_key(&S) && p.hierarchy.tree.is_some()).await);
                let mut wrong = vec![];
                for (file, name) in [("leaf", "leaf"), ("part", "part"), ("leaf", "Renamed")] {
                    if name == "Renamed" {
                        // Only in the editor, not in the file.
                        left.update(cx, |p, cx| {
                            let id = p.sheets.get_mut(&S).unwrap().doc.find(&u(202)).unwrap();
                            p.apply(&[Edit::SetProperty { id, key: "Sheetname".into(), value: name.into() }]).unwrap();
                            p.sync();
                            cx.notify();
                        }).unwrap();
                        cx.background_executor().timer(Duration::from_millis(300)).await;
                    }
                    let instance = left.update(cx, |p, _| {
                        let tree = p.hierarchy.tree.as_ref().unwrap();
                        tree.nodes.iter().find(|n| is_file(&n.file, &at(file))).unwrap().instance_path.clone()
                    }).unwrap();
                    let known = left.update(cx, |p, _| p.other_panes()).unwrap();
                    let new = |cx: &mut gpui::AsyncApp| left.update(cx, |p, _| p.other_panes().into_iter().find(|p| !known.contains(p)).unwrap()).unwrap();
                    window.update(cx, |p, window, cx| p.show_beside(Beside::File(at(file), Some(instance.clone())), false, window, cx)).unwrap().unwrap();
                    let beside = new(cx);
                    assert!(until(&beside, cx, &|p| p.sheets.contains_key(&S) && p.wanted.is_none()).await, "{file} is open");
                    let known = left.update(cx, |p, _| p.other_panes()).unwrap();
                    window.update(cx, |_, window, cx| beside.update(cx, |p, cx| p.show_beside(Beside::Same, false, window, cx))).unwrap().unwrap();
                    let again = left.update(cx, |p, _| p.other_panes().into_iter().find(|p| !known.contains(p)).unwrap()).unwrap();
                    assert!(until(&again, cx, &|p| p.sheets.contains_key(&S) && p.wanted.is_none()).await, "{file} is open twice");
                    for (what, pane) in [("beside", &beside), ("split again", &again)] {
                        let (root, path) = pane.update(cx, |p, _| (p.hierarchy.tree.as_ref().map(|t| t.root_file.clone()), p.hierarchy.active_path.clone())).unwrap();
                        if !root.as_ref().is_some_and(|r| is_file(r, &at("b"))) || path != instance {
                            wrong.push(format!("{name} {what}: {:?} at {path}", root.and_then(|r| Some(r.file_name()?.to_owned()))));
                        }
                        if file == "leaf" {
                            let net = pane.update(cx, |p, _| {
                                let doc = &mut p.sheets.get_mut(&S).unwrap().doc;
                                let wire = doc.find(&u(310)).unwrap();
                                doc.class_net(wire).unwrap()
                            }).unwrap();
                            if net.as_deref() != Some(&format!("/{name}/SIG")) { wrong.push(format!("{name} {what}: its net is {net:?}")) }
                        }
                    }
                    left.update(cx, |p, cx| {
                        let sheet = p.sheets.get_mut(&S).unwrap();
                        let wire = sheet.doc.find(&u(210)).unwrap();
                        sheet.tools.selection = [wire].into();
                        cx.notify();
                    }).unwrap();
                    for (what, pane) in [("beside", &beside), ("split again", &again)] {
                        if !until(pane, cx, &|p| p.sheets[&S].scene.probe_bounds().is_some()).await { wrong.push(format!("{name} {what} stays dark")) }
                    }
                    left.update(cx, |p, cx| { p.sheets.get_mut(&S).unwrap().tools.selection.clear(); cx.notify(); }).unwrap();
                }
                assert!(wrong.is_empty(), "{wrong:#?}");
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    #[test]
    #[ignore = "requires isolated X display"]
    fn parked_library_tab_syncs_live_on_peer_save() {
        crate::window_test::on_main(parked_library_tab_syncs_live_on_peer_save_in_window)
    }

    fn parked_library_tab_syncs_live_on_peer_save_in_window() {
        use gpui::{AppContext, Application, WindowOptions};
        use std::{cell::Cell, rc::Rc};
        let tmp = tempfile::tempdir().unwrap();
        let lib_a = tmp.path().canonicalize().unwrap().join("lib_a.kicad_sym");
        let lib_b = tmp.path().canonicalize().unwrap().join("lib_b.kicad_sym");
        let make_sym = |name: &str, val: &str| {
            format!(
                "(kicad_symbol_lib (version 20241209) (generator \"kicad_symbol_editor\")\n\
                 \t(symbol \"{name}\" (in_bom yes) (on_board yes)\n\
                 \t\t(property \"Reference\" \"R\" (at 0 0 0) (effects (font (size 1.27 1.27))))\n\
                 \t\t(property \"Value\" \"{val}\" (at 0 -2.54 0) (effects (font (size 1.27 1.27))))\n\
                 \t)\n)\n"
            )
        };
        std::fs::write(&lib_a, make_sym("R1", "10k")).unwrap();
        std::fs::write(&lib_b, make_sym("C1", "100n")).unwrap();

        let done = Rc::new(Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let made = Rc::new(std::cell::RefCell::new(None));
            let (keep, path_a) = (made.clone(), lib_a.clone());
            let window = cx
                .open_window(WindowOptions::default(), |window, cx| {
                    let pane = cx.new(|cx| {
                        KicadBloodPane::new(
                            Options { started: Instant::now(), path: Some(path_a), socket: None, timings: false },
                            window,
                            cx,
                        )
                    });
                    keep.replace(Some(pane.clone()));
                    pane
                })
                .unwrap();
            let left = made.take().unwrap();
            cx.spawn(async move |cx| {
                let until = async |pane: &Entity<KicadBloodPane>, cx: &mut gpui::AsyncApp, ok: &dyn Fn(&mut KicadBloodPane, &mut Context<KicadBloodPane>) -> bool| {
                    for _ in 0..200 {
                        if pane.update(cx, |p, cx| ok(p, cx)).unwrap() {
                            return true;
                        }
                        cx.background_executor().timer(Duration::from_millis(25)).await;
                    }
                    false
                };
                assert!(
                    until(&left, cx, &|p, _| p.libraries.contains_key(&EditorMode::Symbol)).await,
                    "left pane opened lib_a"
                );
                // Open lib_a beside in a peer pane, then open lib_b in the peer so lib_a is parked there.
                window
                    .update(cx, |p, window, cx| p.show_beside(Beside::File(lib_a.clone(), None), false, window, cx))
                    .unwrap()
                    .unwrap();
                let right = left.update(cx, |p, _| p.other_panes().remove(0)).unwrap();
                assert!(
                    until(&right, cx, &|p, _| p.libraries.contains_key(&EditorMode::Symbol)).await,
                    "right pane opened lib_a"
                );
                right.update(cx, |p, cx| p.open(lib_b.clone(), None, cx)).unwrap();
                assert!(
                    until(&right, cx, &|p, cx| {
                        p.parked_libraries.iter().any(|l| is_file(&l.read(cx).doc.path, &lib_a))
                            && p.libraries
                                .get(&EditorMode::Symbol)
                                .is_some_and(|l| is_file(&l.read(cx).doc.path, &lib_b))
                    })
                    .await,
                    "right pane parked lib_a behind lib_b"
                );

                // 1. Clean parked peer reloads live when left pane edits and saves lib_a.
                let set_val = |lib: &mut LibraryEditor, new_val: &str| {
                    let at = lib.doc.parts()[0].0;
                    lib.doc
                        .edit(&crate::editors::symbol_editor::SymbolKind, at, |cell| {
                            for prop in cell.items_mut().iter_mut().filter(|n| n.key() == "property" && n.arg(0) == "Value") {
                                prop.items_mut()[2] = crate::editors::sexpr::quote(new_val);
                            }
                            Ok(())
                        })
                        .unwrap();
                };
                left.update(cx, |p, cx| {
                    let lib = p.libraries.get(&EditorMode::Symbol).unwrap().clone();
                    lib.update(cx, |l, cx| {
                        set_val(l, "47k");
                        assert!(l.save(cx), "left save lib_a");
                    });
                })
                .unwrap();
                assert!(
                    until(&right, cx, &|p, cx| {
                        let parked = p.parked_libraries.iter().find(|l| is_file(&l.read(cx).doc.path, &lib_a)).unwrap();
                        let l = parked.read(cx);
                        !l.dirty() && l.doc.text().contains("\"47k\"")
                    })
                    .await,
                    "clean parked library tab must reload live on peer save"
                );

                // 2. Dirty parked peer preserves its unsaved edit when left pane saves again.
                right
                    .update(cx, |p, cx| {
                        let parked = p.parked_libraries.iter().find(|l| is_file(&l.read(cx).doc.path, &lib_a)).unwrap().clone();
                        parked.update(cx, |l, _| set_val(l, "99k"));
                    })
                    .unwrap();
                left.update(cx, |p, cx| {
                    let lib = p.libraries.get(&EditorMode::Symbol).unwrap().clone();
                    lib.update(cx, |l, cx| {
                        set_val(l, "100k");
                        assert!(l.save(cx), "left second save lib_a");
                    });
                })
                .unwrap();
                cx.background_executor().timer(Duration::from_millis(200)).await;
                right
                    .update(cx, |p, cx| {
                        let parked = p.parked_libraries.iter().find(|l| is_file(&l.read(cx).doc.path, &lib_a)).unwrap();
                        let l = parked.read(cx);
                        assert!(l.dirty(), "dirty parked library tab must stay dirty");
                        assert!(l.doc.text().contains("\"99k\""), "dirty parked library tab must preserve unsaved edits");
                    })
                    .unwrap();

                ended.set(true);
                cx.update(crate::window_test::finish).unwrap();
            })
            .detach();
        });
        assert!(done.get(), "parked library tab sync check did not finish");
    }
}
