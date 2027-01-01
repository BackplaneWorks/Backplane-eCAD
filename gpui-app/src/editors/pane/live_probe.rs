//! Probe the other views without selecting, switching sheets or touching undo.
use super::*;

/// IDs are local to the sending view. Only logical addresses cross documents.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProbeEvent {
    pub document: PathBuf,
    /// Project path used for matching, possibly nominal for standalone designs.
    pub project: Option<PathBuf>,
    /// The full KiCad instance path, including the root UUID.
    pub sheet_path: Option<String>,
    pub selection: Vec<u64>,
    pub hover: Option<u64>,
    pub references: Vec<String>,
    /// Reference and pin number, including repeated pads of the same number.
    pub pins: Vec<(String, String)>,
    pub nets: Vec<String>,
}

impl EventEmitter<ProbeEvent> for KicadBloodPane {}

/// The net names of a large project take a second to look up after an edit. That is done on another thread,
/// and this is what waits for it.
#[derive(Default)]
pub(super) struct Names {
    reading: bool,
    /// Another view is about to need them, and this one had not caught up with an edit yet.
    again: bool,
    /// What they were looked up for last, so that a sheet whose nets cannot be read is not tried over and over.
    tried: Option<crate::engine::NetsKey>,
    /// How often that failed in a row, and what for. Edits of other sheets do not count.
    failed: (u32, Option<crate::engine::NetsKey>),
    /// Why, the last time.
    why: String,
    /// What this view points at, sent without its nets: the number it was sent under, the item under the
    /// pointer, and whether the other views go there.
    to_send: Option<(u64, Option<u64>, bool)>,
    /// The Properties show an item without its net.
    pub(super) in_panel: bool,
    /// What another view points at, shown without its nets, and whether this one goes there.
    to_show: Option<bool>,
    /// The number of the newest that came from another view, and of the newest that was sent.
    received: u64,
    sent: u64,
    /// Where this view was when it was to go somewhere it did not know yet, and the number that came under.
    camera: Option<(u64, (PathBuf, XY, f64))>,
    /// What was asked for and goes on once they are known.
    later: Vec<Waiting>,
    /// What a host selected here last, on which copy and as it stood out then, by the file it is in.
    pub(super) hosted: std::collections::HashMap<PathBuf, (String, super::show_frame::Hosted)>,
    /// The editors where that is to go as soon as the tool in hand is done.
    pub(super) over: Vec<EditorMode>,
    /// Where a host's search has taken the pane so far.
    pub(super) went: Option<super::show_frame::Went>,
    /// The hosts are told what is chosen once they are known.
    pub(super) untold: bool,
    /// While a net of the board waits for its sheet: whether that is open already, and what was before.
    pub(super) probed_from: Option<(bool, cross_probe::Before)>,
}

/// What a person asks for that needs the names of nets, with where the pointer was.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Later {
    Highlight(Option<XY>),
    UpdateHighlight,
    Chain(XY),
    FindNet,
    /// The next, or the one before.
    NetItem(bool),
    /// The row of the Net Navigator that was clicked.
    Row,
    NetClass,
    BusAlias,
    CrossProbe,
    Comment,
    /// And whether it was clicked.
    SimProbe(XY, bool),
}

struct Waiting {
    what: Later,
    on: Seen,
    /// What was under the pointer.
    under: Vec<u64>,
    /// How near counted as under it, in mm: the person may zoom meanwhile.
    near: f64,
    /// It needs the Net Navigator's list, and not just the names on this sheet.
    tree: bool,
}

/// The sheet, its copy and the root it is shown for, what is chosen on it, and whether something is being drawn.
type Seen = Option<(EditorMode, PathBuf, String, Option<PathBuf>, Vec<u64>, bool)>;

const LOOKING_UP: &str = "Looking up the names of the nets…";

/// Counts what is sent, so that names found late do not replace what came after.
static SENT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn next_number() -> u64 {
    SENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

fn usable(reference: &str) -> bool {
    !reference.is_empty() && !reference.starts_with('#') && !reference.ends_with('?')
}

impl ProbeEvent {
    fn is_empty(&self) -> bool {
        self.references.is_empty() && self.pins.is_empty() && self.nets.is_empty()
    }

    /// True if nets are left out because their names are not `known`.
    fn collect(&mut self, doc: &mut Document, known: bool) -> bool {
        let mut left_out = false;
        self.references.clear();
        self.pins.clear();
        self.nets.clear();
        let mut seen = HashSet::new();
        let ids = if self.hover.is_some() { self.hover.as_slice() } else { &self.selection };
        // Cross-probing tens of thousands of marquee-selected items into another view is meaningless
        // and would run thousands of per-item S-expr property lookups on the UI thread.
        if self.hover.is_none() && ids.len() > 256 {
            return false;
        }
        for &id in ids {
            let Ok(owner) = doc.owner(id) else { continue };
            if is_pad(id) || (owner != id && doc.kind(id).is_ok_and(|k| k.0 == "pin")) {
                let Ok(number) = doc.pin_name(id) else { continue };
                if !number.is_empty() && let Some(reference) = reference(doc, owner) {
                    self.pins.push((reference, number));
                }
                continue;
            }
            if !seen.insert(owner) { continue }
            if known && let Ok(Some(net)) = doc.class_net(owner) && !net.is_empty() {
                self.nets.push(net);
            } else if let Some(name) = reference(doc, owner) {
                self.references.push(name);
            } else {
                left_out |= !known;
            }
        }
        self.references.sort_unstable();
        self.references.dedup();
        self.pins.sort_unstable();
        self.pins.dedup();
        self.nets.sort_unstable();
        self.nets.dedup();
        left_out
    }

    fn board(&self, sheet: &mut Sheet) -> Vec<u64> {
        let mut ids = Vec::new();
        for name in &self.references {
            if let Ok(id) = sheet.doc.find(name) { ids.push(id); }
        }
        if self.pins.is_empty() { return ids }
        let mut wanted = HashMap::<u64, HashSet<&str>>::new();
        for (name, number) in &self.pins {
            if let Ok(owner) = sheet.doc.find(name) {
                wanted.entry(owner).or_default().insert(number);
            }
        }
        let mut seen = HashSet::new();
        for &(_, id) in sheet.scene.pieces.iter() {
            if is_pad(id)
                && let Ok(owner) = sheet.doc.owner(id)
                && let Some(numbers) = wanted.get(&owner)
                && seen.insert(id)
                && let Ok(n) = sheet.doc.pin_name(id)
                && numbers.contains(n.as_str())
            {
                ids.push(id);
            }
        }
        ids
    }

    fn schematic(&self, doc: &mut Document, known: bool) -> Vec<u64> {
        let mut ids = HashSet::new();
        for name in self.nets.iter().filter(|_| known) {
            if !name.is_empty() && let Ok(items) = doc.net_items(name) { ids.extend(items); }
        }
        // One reference can have several units in this instance. find() alone
        // rejects those as ambiguous. swappable() is cached per revision and copy.
        let mut units = HashSet::new();
        for name in &self.references {
            if let Ok(id) = doc.find(name) { ids.insert(id); }
            else { units.insert(name.to_ascii_uppercase()); }
        }
        if (!units.is_empty() || !self.pins.is_empty()) && let Ok(pins) = doc.swappable() {
            let wanted: HashSet<_> = self.pins.iter().map(|(r, n)| (r.to_ascii_uppercase(), n.as_str())).collect();
            for pin in pins.iter() {
                let name = pin.reference.to_ascii_uppercase();
                if units.contains(&name) { ids.insert(pin.symbol); }
                if wanted.contains(&(name, pin.number.as_str())) && let Some(id) = pin.id { ids.insert(id); }
            }
        }
        ids.into_iter().collect()
    }
}

fn reference(doc: &mut Document, owner: u64) -> Option<String> {
    if !matches!(doc.kind(owner).ok()?.0.as_str(), "symbol" | "footprint") { return None }
    doc.properties_now(owner, false).ok()?.into_iter().find(|p| p.0 == "Reference" && usable(&p.1)).map(|p| p.1)
}

/// The project browser may still hold the parent assembly or a previous project.
/// For a standalone child, pair its root schematic and board by stem.
fn scope(root: &Path, browser: Option<&project::Project>) -> PathBuf {
    let twin = root.with_extension("kicad_pro");
    if let Some(p) = browser
        && p.file.extension().is_some_and(|e| e == "kicad_pro")
        && p.file.parent() == root.parent()
        && !p.entries.iter().any(|e| e.depth == 2 && e.path == root)
        && (p.file == twin || !twin.is_file())
    {
        return p.file.clone();
    }
    twin
}

/// A late clear from one split must not erase another split's newer probe.
fn clear_from<'a>(owner: &mut Option<(Option<EntityId>, ProbeEvent)>, source: Option<EntityId>, scenes: impl Iterator<Item = &'a mut Scene>) -> bool {
    if owner.as_ref().map(|(id, _)| *id) != Some(source) { return false }
    *owner = None;
    let mut changed = false;
    for scene in scenes {
        changed |= scene.set_probe(&[], &[]);
    }
    changed
}

impl KicadBloodPane {
    fn probe_scope(&self, cx: &App) -> Option<PathBuf> {
        let mode = self.mode();
        let doc = self.sheets.get(&mode)?.doc.path();
        let root = self.hierarchy.tree.as_ref().filter(|tree| {
            mode == EditorMode::Schematic && tree.nodes.iter().any(|n| n.file == doc)
        }).map_or(doc, |tree| tree.root_file.as_path());
        Some(scope(root, self.project.read(cx).project()))
    }

    /// Apply an event from another view of this project. Receiving never emits.
    pub fn receive_probe(&mut self, event: &ProbeEvent, center: bool, cx: &mut Context<Self>) {
        self.heed(None, next_number(), event, cx);
        self.probe_from_view(None, event, center, cx);
    }

    /// Names found later for something sent before `number` are not shown here any more. A view that points at
    /// nothing only takes back what it showed itself.
    /// Something in another design is nothing here.
    fn heed(&mut self, source: Option<EntityId>, number: u64, event: &ProbeEvent, cx: &App) {
        let here = !event.is_empty() && !self.outside(event, cx);
        if here || self.probe_from.as_ref().is_some_and(|(from, _)| *from == source) {
            self.names.received = number;
        }
    }

    /// What a view of a whole system points at, on each of its boards: the event for the design shown here counts.
    fn of_system(&self, events: &[ProbeEvent], cx: &App) -> ProbeEvent {
        let scope = self.probe_scope(cx);
        let mine = scope.as_ref().and_then(|s| events.iter().find(|e| e.project.as_ref().is_some_and(|p| super::super::multiboard_view::same_place(p, s))));
        ProbeEvent { project: scope.clone(), ..mine.cloned().unwrap_or_default() }
    }

    /// A guest points at something in the designs beside it, or at nothing any more.
    pub(crate) fn guest_probe(&mut self, source: EntityId, events: Vec<ProbeEvent>, cx: &mut Context<Self>) {
        let (group, number) = (self.group.clone(), next_number());
        cx.defer(move |cx| {
            for pane in group.editors() {
                pane.update(cx, |p, cx| {
                    let event = p.of_system(&events, cx);
                    p.heed(Some(source), number, &event, cx);
                    p.probe_from_view(Some(source), &event, true, cx);
                });
            }
            for guest in group.guests().iter().filter(|g| g.id() != source) {
                guest.probe(source, &events, cx);
            }
        });
    }

    /// The design that has just come up here can be another board of what a guest points at. What an editor
    /// beside it points at here comes first.
    pub(super) fn ask_guests(&mut self, cx: &mut Context<Self>) {
        for guest in self.group.guests() {
            let events = guest.pointed_at(cx);
            if self.probe_from.is_none() && !events.is_empty() {
                let event = self.of_system(&events, cx);
                self.probe_from_view(Some(guest.id()), &event, false, cx);
            }
        }
    }

    fn remove_probe(&mut self, source: Option<EntityId>, cx: &mut Context<Self>) {
        let scenes = self.sheets.values_mut().chain(self.parked_schematics.values_mut()).map(|s| &mut s.scene);
        if clear_from(&mut self.probe_from, source, scenes) { cx.notify(); }
        if self.probe_from.is_none() { self.names.to_show = None; }
    }

    fn probe_from_view(&mut self, source: Option<EntityId>, event: &ProbeEvent, center: bool, cx: &mut Context<Self>) {
        if event.is_empty() {
            return self.remove_probe(source, cx);
        }
        let mode = self.mode();
        if self.outside(event, cx) || !matches!(mode, EditorMode::Pcb | EditorMode::Schematic) {
            return self.remove_probe(source, cx);
        }
        // Only the visible document owns the overlay. Parked scenes may return later.
        for (_, sheet) in self.sheets.iter_mut().filter(|(m, _)| **m != mode) {
            sheet.scene.set_probe(&[], &[]);
        }
        for sheet in self.parked_schematics.values_mut() { sheet.scene.set_probe(&[], &[]); }
        let known = event.nets.is_empty() || self.names_known(cx);
        self.names.to_show = (!known && self.names.reading).then_some(center);
        if !known && center { self.keep_camera(self.names.received); }
        let Some(sheet) = self.sheets.get_mut(&mode) else { return };
        self.probe_from = Some((source, event.clone()));
        let ids = match mode {
            EditorMode::Schematic => event.schematic(&mut sheet.doc, known),
            EditorMode::Pcb => event.board(sheet),
            _ => return,
        };
        let nets = if mode == EditorMode::Pcb { event.nets.as_slice() } else { &[] };
        let mut changed = sheet.scene.set_probe(&ids, nets);
        if center && event.hover.is_none() && let Some([x, y, r, b]) = sheet.scene.probe_bounds() {
            let scale = sheet.view.camera().1;
            changed |= sheet.view.set_camera([(x + r) / 2., (y + b) / 2.], scale);
        }
        if changed { cx.notify(); }
    }

    fn outside(&self, event: &ProbeEvent, cx: &App) -> bool {
        event.project.as_ref().zip(self.probe_scope(cx)).is_some_and(|(source, here)| !is_file(source, &here))
    }

    /// What another pane points at: it `waits` for names, or comes `late` with them.
    fn hear_probe(&mut self, source: EntityId, event: &ProbeEvent, center: bool, number: u64, (waits, late): (bool, bool), cx: &mut Context<Self>) {
        if late && self.names.received > number { return }
        self.heed(Some(source), number, event, cx);
        // Meanwhile it looks up its own.
        if waits && !self.outside(event, cx) {
            self.names_known(cx);
            if center { self.keep_camera(number); }
        }
        // It stays where it is once it was moved, or something else was chosen in it.
        let center = center && (!late || self.names.sent < number && self.unmoved(number));
        self.probe_from_view(Some(source), event, center, cx);
    }

    fn camera_now(&self) -> Option<(PathBuf, XY, f64)> {
        let sheet = self.sheets.get(&self.mode())?;
        let (at, scale) = sheet.view.camera();
        Some((sheet.doc.path().to_owned(), at, scale))
    }

    fn keep_camera(&mut self, number: u64) {
        self.names.camera = self.camera_now().map(|at| (number, at));
    }

    /// Whether this view is where it was when `number` came.
    fn unmoved(&self, number: u64) -> bool {
        self.camera_now().is_some_and(|at| self.names.camera == Some((number, at)))
    }

    /// Whether the names of the nets on the sheet shown here are known. If not, they are looked up on another
    /// thread, and `send_waiting_probes` goes on from there.
    fn names_known(&mut self, cx: &mut Context<Self>) -> bool {
        self.mode() != EditorMode::Schematic || self.sheet_names_known(cx)
    }

    /// The same for the sheet that is open, also while the board is shown.
    pub(super) fn sheet_names_known(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(sheet) = self.sheets.get(&EditorMode::Schematic) else { return true };
        let Some(wanted) = sheet.doc.nets_wanted() else { return true };
        if self.names.reading || self.names.tried.as_ref() == Some(&wanted) { return false }
        let reader = sheet.doc.nets_reader();
        self.names.reading = true;
        self.names.tried = Some(wanted.clone());
        cx.spawn(async move |this, cx| {
            let read = cx.background_executor().spawn(async move { reader.read() }).await;
            let _ = this.update(cx, |this, cx| {
                this.names.reading = false;
                if read.is_ok() || !this.names.failed.1.as_ref().is_some_and(|was| was.same_sheet(&wanted)) {
                    this.names.failed = (0, Some(wanted));
                }
                match read {
                    Ok(Some(mut names)) => {
                        let _ = this.sheets.values_mut().chain(this.parked_schematics.values_mut()).any(|s| s.doc.install_nets(&mut names));
                        // A sheet in another folder may change without what they are looked up for.
                        this.names.tried = None;
                    }
                    // A sheet changed meanwhile.
                    Ok(None) => (this.names.tried, this.names.again) = (None, true),
                    Err(e) => {
                        log::warn!("Net names: {e}");
                        this.names.failed.0 += 1;
                        this.names.why = e;
                        // It may have been a file that was just being written. After three times it is left
                        // until something changes.
                        if this.names.failed.0 < 3 {
                            this.names.reading = true;
                            this.look_up_later(cx);
                        } else {
                            this.names.failed.0 = 0;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        false
    }

    /// The same for who can wait: an error when they cannot be had. `again` tries what failed before once more.
    pub(super) fn sheet_names_read(&mut self, again: bool, cx: &mut Context<Self>) -> Result<bool, String> {
        if again && !self.names.reading { self.names.tried = None; }
        let known = self.sheet_names_known(cx);
        if known || self.names.reading { Ok(known) } else { Err(self.no_names()) }
    }

    pub(super) fn looking_up(&self) -> bool {
        self.names.reading
    }

    fn seen(&self) -> Seen {
        let mode = self.mode();
        let sheet = self.sheets.get(&mode)?;
        let (copy, root) = if mode == EditorMode::Schematic {
            (self.hierarchy.active_path.clone(), self.hierarchy.tree.as_ref().map(|t| t.root_file.clone()))
        } else { Default::default() };
        Some((mode, sheet.doc.path().to_owned(), copy, root, sheet.tools.ordered(), sheet.tools.busy()))
    }

    /// What lies where `what` points at.
    fn under(&mut self, what: Later, near: f64) -> Vec<u64> {
        let (Later::Highlight(Some(at)) | Later::Chain(at) | Later::SimProbe(at, true)) = what else { return vec![] };
        let Some(sheet) = self.sheets.get_mut(&EditorMode::Schematic) else { return vec![] };
        sheet.doc.hits_seen(at, near, &sheet.scene).unwrap_or_default()
    }

    /// True when `what` has to wait for the names of the nets on the open sheet. It is done as soon as they are
    /// known, if the same is still shown and chosen then. When they cannot be had the person is told.
    pub(super) fn after_names(&mut self, what: Later) -> bool {
        let Some(wanted) = self.sheets.get(&EditorMode::Schematic).and_then(|s| s.doc.nets_wanted()) else { return false };
        let moved = matches!(what, Later::SimProbe(_, false));
        if !self.names.reading {
            // It could not be done before. A click tries again, and moving the pointer does not.
            if self.names.tried.as_ref() == Some(&wanted) {
                if moved { return true }
                self.names.tried = None;
            }
            self.names.again = true;
        }
        self.wait_for(what, false);
        true
    }

    /// Keeps `what` for later, for what is shown now.
    pub(super) fn wait_for(&mut self, what: Later, tree: bool) {
        let moved = matches!(what, Later::SimProbe(_, false));
        if !moved { self.message = Some(LOOKING_UP.into()); }
        // Every click of the simulator's probe counts, and where its pointer is now. Of all else, the last.
        let probe = matches!(what, Later::SimProbe(..));
        self.names.later.retain(|w| probe && matches!(w.what, Later::SimProbe(_, true)));
        let near = self.sheets.get(&EditorMode::Schematic).map_or(0., |s| if probe { s.probe_reach() } else { 5. / s.view.px_per_mm() });
        let (on, under) = (self.seen(), self.under(what, near));
        self.names.later.push(Waiting { what, on, under, near, tree });
    }

    /// Whether something asked for has not been done yet.
    pub(super) fn awaits_names(&self) -> bool {
        !self.names.later.is_empty()
    }

    pub(super) fn awaits_net_list(&self) -> bool {
        self.names.later.iter().any(|w| w.tree)
    }

    /// The person went on to something else.
    pub(super) fn forget_waiting(&mut self) {
        self.names.later.clear();
        self.navigator.wanted = false;
        self.end_probe();
        self.message.take_if(|m| m == LOOKING_UP);
    }

    /// Lets nets stand out on the sheet that were asked for before it was known what is on them.
    fn light_waiting(&mut self, cx: &mut Context<Self>) {
        let waits = |p: &Self| p.sheets.get(&EditorMode::Schematic).is_some_and(|s| s.lit_later.is_some());
        if !waits(self) { return }
        let known = self.sheet_names_known(cx);
        if !known && self.names.reading { return }
        let Some(sheet) = self.sheets.get_mut(&EditorMode::Schematic) else { return };
        let nets = sheet.lit_later.take().unwrap_or_default();
        if !known {
            self.message = Some(self.no_names());
            return cx.notify();
        }
        let lit = sheet.lit_by(&nets).map(|lit| sheet.light(lit));
        self.say(lit);
        cx.notify();
    }

    fn no_names(&self) -> String {
        format!("The names of the nets cannot be looked up: {}", self.names.why)
    }

    fn do_waiting(&mut self, cx: &mut Context<Self>) {
        if self.names.later.is_empty() { return }
        let now = self.seen();
        if self.names.later.iter().all(|w| w.on != now) {
            self.forget_waiting();
            return cx.notify();
        }
        let known = if self.names.later.iter().any(|w| w.tree) {
            match self.net_tree_done(cx) {
                Some(Ok(true)) => true,
                Some(Ok(false)) => return,
                Some(Err(why)) => {
                    self.forget_waiting();
                    self.message = Some(why);
                    return cx.notify();
                }
                None => return self.forget_waiting(),
            }
        } else {
            self.sheet_names_known(cx)
        };
        if !known && self.names.reading { return }
        let (waiting, from) = (std::mem::take(&mut self.names.later), self.names.probed_from.take());
        self.forget_waiting();
        self.names.probed_from = from;
        for Waiting { what, on, under, near, .. } in waiting {
            if on != self.seen() { continue }
            // A comment does without them.
            if !known && what != Later::Comment {
                self.message = Some(self.no_names());
                continue;
            }
            // An agent may have put something else there.
            if under != self.under(what, near) {
                self.message = Some("The sheet has changed there. Point at it again".into());
                continue;
            }
            let done = match what {
                Later::Highlight(at) => self.highlight_near(at, near),
                Later::UpdateHighlight => self.update_net_highlighting(),
                Later::Chain(at) => self.highlight_chain_at(at, near),
                Later::FindNet => self.find_net(),
                Later::NetItem(forward) => self.net_item(forward, cx),
                Later::Row => self.go_to_waiting_row(cx),
                Later::NetClass => self.ask_class(),
                Later::BusAlias => self.open_bus_alias(),
                Later::Comment => self.comment_key(cx),
                Later::CrossProbe => {
                    self.cross_probe_on(cx);
                    Ok(())
                }
                Later::SimProbe(at, click) if matches!(self.placing, Some(origins::Waits::SimProbe)) => self.aim_sim_probe_near(at, near, click),
                Later::SimProbe(..) => Ok(()),
            };
            self.say(done);
        }
        // This is while the window is drawn, so what waits again starts here and not with the next picture.
        match self.names.later.first().map(|w| w.tree) {
            Some(true) => _ = self.net_tree_done(cx),
            Some(false) => {
                self.names.again = false;
                self.sheet_names_known(cx);
            }
            None => self.end_probe(),
        }
        self.sync();
        cx.notify();
    }

    fn look_up_later(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            let _ = this.update(cx, |this, cx| {
                (this.names.reading, this.names.tried, this.names.again) = (false, None, true);
                cx.notify();
            });
        })
        .detach();
    }

    /// Puts the net in the Properties that were shown without it.
    pub(super) fn fill_net_row(&mut self, cx: &mut Context<Self>) {
        if !self.names.in_panel { return }
        if self.names_known(cx) {
            let mode = self.mode();
            if let Some(sheet) = self.sheets.get_mut(&mode) { sheet.stale = true; }
            self.sync();
        } else if !self.names.reading {
            self.names.in_panel = false;
            for field in self.ui.properties.fields.iter_mut().filter(|f| f.key == "Net" && f.read_only) {
                field.value = several::held("Net", "Unknown".into(), false);
            }
        }
    }

    /// Once the names of nets are known, sends and shows what had to do without them, unless the pointer, the
    /// selection or the sheet is another by now. Called when none of them changed since the last picture.
    pub(super) fn send_waiting_probes(&mut self, cx: &mut Context<Self>) {
        self.tell_navigators(cx);
        if self.names.reading { return }
        if std::mem::take(&mut self.names.again) { self.names_known(cx); }
        self.light_waiting(cx);
        self.do_waiting(cx);
        if let Some((number, hover, center)) = self.names.to_send.take() && hover == self.hover {
            self.send_live_probe(hover, center, number, true, cx);
        }
        if let Some(center) = self.names.to_show.take() && let Some((source, event)) = self.probe_from.clone() {
            let center = center && self.names.sent < self.names.received && self.unmoved(self.names.received);
            self.probe_from_view(source, &event, center, cx);
        }
    }

    pub(crate) fn live_probe(&mut self, hover: Option<u64>, center: bool, cx: &mut Context<Self>) {
        let number = next_number();
        self.send_live_probe(hover, center, number, false, cx);
    }

    /// `late` when it was sent before, without its nets.
    fn send_live_probe(&mut self, hover: Option<u64>, center: bool, number: u64, late: bool, cx: &mut Context<Self>) {
        let _span = crate::profiler::scope("edit", "send_live_probe");
        self.names.to_send = None;
        let mode = self.mode();
        if !matches!(mode, EditorMode::Schematic | EditorMode::Pcb) { return }
        let project = self.probe_scope(cx);
        let Some(sheet) = self.sheets.get_mut(&mode) else { return };
        let mut event = ProbeEvent {
            document: sheet.doc.path().to_owned(),
            project,
            sheet_path: if mode == EditorMode::Schematic { sheet.doc.shown_copy().or_else(|| self.hierarchy.active_instance()).map(|(_, path)| path) } else { None },
            selection: sheet.tools.ordered(),
            hover,
            ..Default::default()
        };
        let known = sheet.doc.nets_wanted().is_none();
        let left_out = event.collect(&mut sheet.doc, known);
        if left_out && !self.names_known(cx) && self.names.reading {
            self.names.to_send = Some((number, hover, center));
        }
        // It was sent like this already.
        if left_out && late { return }
        self.probe_clear = Some(ProbeEvent {
            document: event.document.clone(),
            project: event.project.clone(),
            sheet_path: event.sheet_path.clone(),
            ..Default::default()
        });
        if !event.is_empty() || left_out { self.names.sent = number; }
        self.send_probe(event, center, number, late, cx);
    }

    /// The tab may already have lost its document. Keep its last address for the embedder.
    pub(super) fn clear_live_probe(&mut self, cx: &mut Context<Self>) {
        // The peer's selection can outlive this tab. Clear its local IDs immediately.
        (self.names.to_send, self.names.to_show) = (None, None);
        let incoming = self.probe_from.take();
        for sheet in self.sheets.values_mut().chain(self.parked_schematics.values_mut()) {
            sheet.scene.set_probe(&[], &[]);
        }
        self.probe_from = incoming.filter(|(source, event)| source.is_some() && event.hover.is_none());
        if let Some(clear) = self.probe_clear.take() {
            let number = next_number();
            self.send_probe(clear, false, number, false, cx);
        }
    }

    /// Resolve the same logical selection against the newly displayed copy or edit.
    /// A replay must never move the viewport or send a selection back.
    pub(super) fn refresh_received_probe(&mut self, cx: &mut Context<Self>) {
        if let Some((source, event)) = self.probe_from.clone() {
            self.probe_from_view(source, &event, false, cx);
        }
    }

    fn send_probe(&self, event: ProbeEvent, center: bool, number: u64, late: bool, cx: &mut Context<Self>) {
        cx.emit(event.clone());
        let source = self.id();
        let (peers, guests) = (self.other_panes(), self.group.guests());
        if peers.is_empty() && guests.is_empty() { return }
        let waits = self.names.to_send.is_some();
        // Something newer was pointed at in another view.
        let passed = late && self.names.received > number;
        // A parent can still be rendering its child. Update after that borrow ends.
        cx.defer(move |cx| {
            for peer in peers {
                peer.update(cx, |pane, cx| pane.hear_probe(source, &event, center, number, (waits, late), cx));
            }
            for guest in guests.into_iter().filter(|_| !passed) {
                guest.probe(source, std::slice::from_ref(&event), cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn child_designs_do_not_share_the_outer_browser_scope() {
        let mut browser = project::Project { file: "system.kicad_mbsch".into(), ..Default::default() };
        let a = Path::new("a/main.kicad_pcb");
        let b = Path::new("b/main.kicad_sch");
        for outer in ["system.kicad_mbsch", "system.kicad_pro", "a/main.kicad_pro"] {
            browser.file = outer.into();
            assert_ne!(scope(a, Some(&browser)), scope(b, Some(&browser)));
            assert_eq!(scope(a, Some(&browser)), scope(Path::new("a/main.kicad_sch"), None));
        }
    }

    #[test]
    fn only_the_sending_view_clears_visible_and_parked_probes() {
        let mut scenes = [Scene::new(vec![]), Scene::new(vec![])];
        for scene in &mut scenes {
            scene.selected.insert(4);
            scene.highlighted.insert(5);
            scene.lit_nets.insert(6);
            scene.set_probe(&[7], &[]);
        }
        let event = ProbeEvent { references: vec!["R1".into()], ..Default::default() };
        let mut owner = Some((Some(EntityId::from(2u64)), event.clone()));
        assert!(!clear_from(&mut owner, Some(EntityId::from(1u64)), scenes.iter_mut()));
        assert!(!clear_from(&mut owner, None, scenes.iter_mut()));
        assert_eq!(owner.as_ref().unwrap().1, event);
        assert!(scenes.iter_mut().all(|s| !s.set_probe(&[7], &[])));
        assert!(clear_from(&mut owner, Some(EntityId::from(2u64)), scenes.iter_mut()));
        assert_eq!(owner, None);
        for scene in &mut scenes {
            assert!(!scene.set_probe(&[], &[]));
            assert!(scene.selected.contains(&4) && scene.highlighted.contains(&5) && scene.lit_nets.contains(&6));
        }
    }

    #[test]
    fn annotations_only() {
        for item in ["", "#PWR02", "R?"] { assert!(!usable(item)); }
        assert!(usable("U12"));
    }

    /// What a hover, the Properties and their edits ask of a sheet does not look up its nets meanwhile.
    #[test]
    fn a_choice_does_not_look_up_nets() {
        if !crate::engine::test_by_itself() { return }
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().canonicalize().unwrap().join("top.kicad_sch");
        let u = |n: u32| format!("73000000-0000-4000-8000-{n:012}");
        let small = "(effects (font (size 1.27 1.27)))";
        let line = |n: u32, y: &str, name: &str| format!(
            r#"(wire (pts (xy 25.4 {y}) (xy 50.8 {y})) (stroke (width 0) (type default)) (uuid "{}")) (label "{name}" (at 30.48 {y} 0) {small} (uuid "{}"))"#, u(n), u(n + 1));
        std::fs::write(&path, format!(r##"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4")
            (lib_symbols (symbol "power:GND" (power) (property "Reference" "#PWR" (at 0 0 0) {small}) (property "Value" "GND" (at 0 0 0) {small})
              (symbol "GND_1_1" (pin power_in line (at 0 0 270) (length 0) (name "GND" {small}) (number "1" {small})))))
            {} {} (symbol (lib_id "power:GND") (at 101.6 50.8 0) (unit 1) (uuid "{}") (property "Reference" "#PWR01" (at 101.6 55 0) {small})
              (property "Value" "GND" (at 101.6 57 0) {small}) (pin "1" (uuid "{}")) (instances (project "top" (path "/{}" (reference "#PWR01") (unit 1)))))
            (text "NOTE" (at 100 100 0) {small} (uuid "{}"))
            (symbol (lib_id "power:GND") (at 127 50.8 0) (unit 1) (uuid "{}") (property "Reference" "#PWR02" (at 127 55 0) {small})
              (property "Value" "GND" (at 127 57 0) {small}) (property "Net" "{later}" (at 127 59 0) {small}) (pin "1" (uuid "{}")) (instances (project "top" (path "/{}" (reference "#PWR02") (unit 1)))))
            (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"##, u(1), line(2, "50.8", "ONE"), line(4, "76.2", "TWO"), u(6), u(7), u(1), u(8), u(9), u(10), u(1), later = crate::engine::NET_LATER)).unwrap();
        let mut sheet = Sheet::new(Sheet::load(&path, None).unwrap());
        let [one, label, two, power, text, part] = [2, 3, 4, 6, 8, 9].map(|n| sheet.doc.find(&u(n)).unwrap());
        let net = |sheet: &mut Sheet| {
            let (fields, later) = several::fields_typed(sheet).unwrap();
            (fields.into_iter().find(|f| f.0 == "Net").map(|f| f.1).unwrap_or_default(), later)
        };
        let pin = sheet.doc.swappable().unwrap().iter().find_map(|p| p.id);
        for id in [power, one, label].into_iter().chain(pin) {
            let mut event = ProbeEvent { hover: Some(id), ..Default::default() };
            event.collect(&mut sheet.doc, false);
            assert!(event.nets.is_empty() && sheet.doc.nets_wanted().is_some(), "hover {id}");
        }
        for ids in [vec![one], vec![power], vec![one, two], vec![one, text]] {
            sheet.tools.selection.clear();
            sheet.tools.selection.extend(ids.iter().copied());
            assert_eq!(net(&mut sheet), (crate::engine::NET_LATER.to_owned(), true));
            assert!(sheet.doc.nets_wanted().is_some(), "chosen {ids:?}");
        }
        // Someone's own field is not a net, whatever it says.
        sheet.tools.selection = [part].into();
        assert_eq!(net(&mut sheet), (crate::engine::NET_LATER.to_owned(), false));
        assert!(several::is_length_for_target(&mut sheet, label, "X"));
        assert!(sheet.doc.nets_wanted().is_some(), "an edit of X");
        // Known now: two nets are no one name.
        assert_eq!(sheet.doc.class_net(one).unwrap().as_deref(), Some("/ONE"));
        let mut choose = |ids: &[u64]| {
            sheet.tools.selection.clear();
            sheet.tools.selection.extend(ids.iter().copied());
            net(&mut sheet)
        };
        for others in [two, text] {
            let both = choose(&[one, others]);
            assert!(!both.1 && ![crate::engine::NET_LATER, "/ONE", "/TWO"].contains(&both.0.as_str()), "{both:?}");
        }
        assert_eq!(choose(&[one]), ("/ONE".to_owned(), false));
    }

    #[test]
    #[ignore = "KICAD_PROBE_BOARD and KICAD_PROBE_SHEET with a common part and connected net"]
    fn pin_pad_and_net_both_ways() {
        let load = |key| Sheet::new(Sheet::load(Path::new(&std::env::var(key).unwrap()), None).unwrap());
        let mut pcb = load("KICAD_PROBE_BOARD");
        let mut sch = load("KICAD_PROBE_SHEET");
        let pins = sch.doc.swappable().unwrap();
        let mut checked = 0;
        for pin in pins.iter().filter(|p| p.id.is_some() && usable(&p.reference)) {
            let id = pin.id.unwrap();
            let mut from_sheet = ProbeEvent { selection: vec![pin.symbol], hover: Some(id), ..Default::default() };
            from_sheet.collect(&mut sch.doc, true);
            assert_eq!(from_sheet.pins, [(pin.reference.clone(), pin.number.clone())]);
            assert!(from_sheet.references.is_empty());
            let pads = from_sheet.board(&mut pcb);
            let Some(&pad) = pads.first() else { continue };
            let mut back = ProbeEvent { selection: vec![pad], ..Default::default() };
            back.collect(&mut pcb.doc, true);
            assert!(back.schematic(&mut sch.doc, true).contains(&id));
            from_sheet.hover = None;

            from_sheet.collect(&mut sch.doc, true);
            assert_eq!(from_sheet.board(&mut pcb), [pcb.doc.owner(pad).unwrap()]);
            let Some(net) = pcb.doc.class_net(pad).unwrap() else { continue };
            let mut trace = ProbeEvent { nets: vec![net.clone()], ..Default::default() };
            let ids = trace.schematic(&mut sch.doc, true);
            let Some(&wire) = ids.iter().find(|id| sch.doc.kind(**id).unwrap().0 == "wire") else { continue };

            trace.selection.push(wire);
            trace.collect(&mut sch.doc, true);
            assert_eq!(trace.nets, [net]);
            pcb.scene.set_probe(&[], &trace.nets);
            assert!(pcb.scene.probe_bounds().is_some());
            assert!(pcb.scene.set_probe(&[], &[]));
            assert!(pcb.scene.probe_bounds().is_none());
            assert!(pcb.tools.selection.is_empty() && sch.tools.selection.is_empty());
            checked += 1;
            if checked == 5 { break }
        }
        assert!(checked > 0);
    }

    #[test]
    #[ignore = "KICAD_PROBE_ROOT with a repeated sheet using distinct references"]
    fn reused_file_follows_instance() {
        let root = PathBuf::from(std::env::var_os("KICAD_PROBE_ROOT").unwrap());
        let project = root.file_stem().unwrap().to_str().unwrap();
        let mut nav = HierarchyNavState::default();
        nav.load_root(&root).unwrap();
        let tree = nav.tree.unwrap();
        let copies = tree.nodes.iter().map(|n| tree.find_by_file(&n.file)).find(|v| v.len() > 1).unwrap();
        let mut doc = Document::open(&copies[0].file).unwrap();
        let refs = tree.refs_for_instance(&copies[0].instance_path);
        let others = tree.refs_for_instance(&copies[1].instance_path);
        let (uuid, name) = refs.iter().find(|(id, r)| usable(r) && others.get(*id).is_some_and(|b| usable(b) && b != *r)).unwrap();
        let mut event = ProbeEvent::default();
        for i in [0, 1, 0] {
            doc.show_copy(project, &tree.kicad_instance_path(copies[i])).unwrap();
            let id = doc.find(uuid).unwrap();
            if i == 1 { assert!(!event.schematic(&mut doc, true).contains(&id)); }
            event.selection = vec![id];
            event.collect(&mut doc, true);
            assert_eq!(event.references, [if i == 0 { name.clone() } else { others[uuid].clone() }]);
            assert!(event.schematic(&mut doc, true).contains(&id));
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod window_tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui::{Application, WindowOptions};

    /// KICAD_PROBE_ROOT twice side by side, a large project: an edit and then the pointer on a wire.
    #[test]
    #[ignore = "requires isolated X display, Blood runtime and KICAD_PROBE_ROOT"]
    fn the_window_goes_on_while_names_are_looked_up() {
        let root = PathBuf::from(std::env::var_os("KICAD_PROBE_ROOT").unwrap()).canonicalize().unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let top = root.clone();
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(top), socket: None, timings: false }, window, cx))
            }).unwrap();
            // The longest that the window could not do anything.
            let stall = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
            let seen = stall.clone();
            cx.spawn(async move |cx| loop {
                let began = Instant::now();
                cx.background_executor().timer(Duration::from_millis(2)).await;
                seen.set(seen.get().max(began.elapsed()));
            }).detach();
            cx.spawn(async move |cx| {
                const S: EditorMode = EditorMode::Schematic;
                let left = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                let until = async |pane: &Entity<KicadBloodPane>, cx: &mut gpui::AsyncApp, what: &str, ready: &dyn Fn(&KicadBloodPane) -> bool| {
                    let began = Instant::now();
                    while began.elapsed() < Duration::from_secs(12) {
                        cx.background_executor().timer(Duration::from_millis(5)).await;
                        if pane.update(cx, |p, _| ready(p)).unwrap() { return began.elapsed() }
                    }
                    panic!("{what}");
                };
                let settled = |p: &KicadBloodPane| !p.names.reading && !p.reading && !p.behind;
                let lit = |p: &KicadBloodPane| p.sheets[&S].scene.probe_bounds().is_some();
                until(&left, cx, "opened", &|p| p.sheets.contains_key(&S) && p.hierarchy.tree.is_some()).await;
                window.update(cx, |p, window, cx| p.show_beside(tabs::Beside::File(root.clone(), None), false, window, cx)).unwrap().unwrap();
                let right = left.update(cx, |p, _| p.other_panes().remove(0)).unwrap();
                until(&right, cx, "beside", &|p| p.sheets.contains_key(&S)).await;
                cx.background_executor().timer(Duration::from_secs(2)).await;
                // The middle of a wire that nothing else lies on, a part away from it, and a pin.
                let (wire, part) = left.update(cx, |p, _| {
                    let sheet = p.sheets.get_mut(&S).unwrap();
                    let items: Vec<_> = sheet.scene.items().iter().map(|i| (i.id, i.shape.clone())).collect();
                    let wires: Vec<(u64, XY)> = items.iter().filter_map(|(id, s)| match s {
                        crate::canvas::Shape::Line(a, b, _) if sheet.doc.kind(*id).is_ok_and(|k| k.0 == "wire") => Some((*id, [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.])),
                        _ => None,
                    }).collect();
                    let wire = wires.into_iter().find(|(id, _)| sheet.doc.class_net(*id).is_ok_and(|n| n.is_some())).unwrap();
                    let part = items.iter().map(|i| i.0).find(|id| sheet.doc.kind(*id).is_ok_and(|k| k.0 == "text")).unwrap();
                    (wire, part)
                }).unwrap();
                let edit = |cx: &mut gpui::AsyncApp| left.update(cx, |p, cx| {
                    p.apply(&[Edit::Move { ids: vec![part], delta: [1.27, 0.] }]).unwrap();
                    p.sync();
                    cx.notify();
                }).unwrap();
                let point = |pane: &Entity<KicadBloodPane>, at: Option<XY>, cx: &mut gpui::AsyncApp| pane.update(cx, |p, cx| {
                    p.see_hover(at.unwrap_or_default(), at.is_some());
                    cx.notify();
                }).unwrap();
                until(&left, cx, "names", &settled).await;

                edit(cx);
                stall.set(Duration::ZERO);
                point(&left, Some(wire.1), cx);
                let took = until(&right, cx, "R shows what L points at", &lit).await;
                println!("STALL {:?}, shown after {took:?}", stall.get());
                assert!(stall.get() < Duration::from_millis(800), "{:?}", stall.get());
                point(&left, None, cx);
                until(&right, cx, "R shows nothing", &|p| !lit(p)).await;

                // The pointer has left the wire before its net was known, for nothing or for the other pane.
                for other in [false, true] {
                    until(&left, cx, "names", &settled).await;
                    until(&right, cx, "names", &settled).await;
                    edit(cx);
                    point(&left, Some(wire.1), cx);
                    until(&left, cx, "looks them up", &|p| p.names.reading && p.names.to_send.is_some()).await;
                    if other {
                        right.update(cx, |p, cx| { p.hover_at = None; p.hover = Some(part); cx.notify(); }).unwrap();
                    } else {
                        point(&left, None, cx);
                    }
                    let camera = right.update(cx, |p, _| p.camera_now()).unwrap();
                    until(&left, cx, "names", &settled).await;
                    until(&right, cx, "names", &settled).await;
                    cx.background_executor().timer(Duration::from_millis(300)).await;
                    right.update(cx, |p, _| {
                        assert!(!lit(p), "a wire that nothing points at, {other}");
                        assert!(p.camera_now() == camera);
                    }).unwrap();
                    point(&right, None, cx);
                }

                // A chosen wire is found in the other pane, which goes there unless it was moved meanwhile.
                for moved in [false, true] {
                    left.update(cx, |p, cx| { p.sheets.get_mut(&S).unwrap().tools.selection.clear(); cx.notify(); }).unwrap();
                    until(&right, cx, "R shows nothing", &|p| !lit(p)).await;
                    until(&left, cx, "names", &settled).await;
                    until(&right, cx, "names", &settled).await;
                    edit(cx);
                    let away = right.update(cx, |p, _| {
                        let view = &mut p.sheets.get_mut(&S).unwrap().view;
                        view.set_camera([10., 10.], 9.);
                        p.camera_now()
                    }).unwrap();
                    left.update(cx, |p, cx| { p.sheets.get_mut(&S).unwrap().tools.selection.insert(wire.0); cx.notify(); }).unwrap();
                    until(&left, cx, "looks them up", &|p| p.names.reading && p.names.to_send.is_some()).await;
                    let there = if moved {
                        right.update(cx, |p, _| { p.sheets.get_mut(&S).unwrap().view.set_camera([20., 10.], 9.); p.camera_now() }).unwrap()
                    } else { away };
                    until(&right, cx, "R shows what is chosen in L", &lit).await;
                    until(&right, cx, "names", &settled).await;
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    let now = right.update(cx, |p, _| p.camera_now()).unwrap();
                    assert_eq!(now == there, moved, "{now:?}");
                }
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// What needs the names of nets right after an edit goes on once they are known, for what was under the pointer
    /// and chosen when it was asked for, and is dropped when something else is chosen meanwhile.
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn what_is_asked_right_after_an_edit_waits_for_names() {
        let root = PathBuf::from(std::env::var_os("KICAD_PROBE_ROOT").unwrap()).canonicalize().unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let top = root.clone();
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(top), socket: None, timings: false }, window, cx))
            }).unwrap();
            // The longest that the window could not do anything.
            let stall = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
            let seen = stall.clone();
            cx.spawn(async move |cx| loop {
                let began = Instant::now();
                cx.background_executor().timer(Duration::from_millis(2)).await;
                seen.set(seen.get().max(began.elapsed()));
            }).detach();
            cx.spawn(async move |cx| {
                const S: EditorMode = EditorMode::Schematic;
                let pane = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                let until = async |cx: &mut gpui::AsyncApp, what: &str, ready: &dyn Fn(&KicadBloodPane) -> bool| {
                    let began = Instant::now();
                    while began.elapsed() < Duration::from_secs(12) {
                        cx.background_executor().timer(Duration::from_millis(5)).await;
                        if pane.update(cx, |p, _| ready(p)).unwrap() { return began.elapsed() }
                    }
                    panic!("{what}");
                };
                let settled = |p: &KicadBloodPane| !p.names.reading && !p.names.again && p.names.later.is_empty() && !p.reading && !p.behind && p.sheets[&S].doc.nets_wanted().is_none();
                until(cx, "opened", &|p| p.sheets.contains_key(&S) && p.hierarchy.tree.is_some()).await;
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let (wire, net, text) = pane.update(cx, |p, _| {
                    let sheet = p.sheets.get_mut(&S).unwrap();
                    let items: Vec<_> = sheet.scene.items().iter().map(|i| (i.id, i.shape.clone())).collect();
                    let wires: Vec<(u64, XY)> = items.iter().filter_map(|(id, s)| match s {
                        crate::canvas::Shape::Line(a, b, _) if sheet.doc.kind(*id).is_ok_and(|k| k.0 == "wire") => Some((*id, [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.])),
                        _ => None,
                    }).collect();
                    // One with a name of its own that nothing else lies on.
                    let (wire, net) = wires.into_iter().find_map(|w| {
                        let net = sheet.doc.class_net(w.0).ok()??;
                        let alone = sheet.doc.hits_seen(w.1, 0.5, &sheet.scene).is_ok_and(|h| h == [w.0]);
                        (alone && net.starts_with('/') && !net.contains(['{', '['])).then_some((w, net))
                    }).unwrap();
                    (wire, net, items.iter().map(|i| i.0).find(|id| sheet.doc.kind(*id).is_ok_and(|k| k.0 == "text")).unwrap())
                }).unwrap();
                println!("{net}");
                // The first edit reads more than those after it.
                let edit = |cx: &mut gpui::AsyncApp| pane.update(cx, |p, cx| {
                    p.apply(&[Edit::Move { ids: vec![text], delta: [1.27, 0.] }]).unwrap();
                    p.sync();
                    cx.notify();
                    assert!(p.sheets[&S].doc.nets_wanted().is_some());
                }).unwrap();
                let choose = |id: Option<u64>, cx: &mut gpui::AsyncApp| pane.update(cx, |p, cx| {
                    let chosen = &mut p.sheets.get_mut(&S).unwrap().tools.selection;
                    chosen.clear();
                    chosen.extend(id);
                    cx.notify();
                }).unwrap();
                let run = |command: Command, cx: &mut gpui::AsyncApp| {
                    stall.set(Duration::ZERO);
                    window.update(cx, |p, window, cx| {
                        p.sheets.get_mut(&S).unwrap().view.cursor = Some(wire.1);
                        p.run(command, window, cx);
                        assert!(p.awaits_names() && p.message.as_deref() == Some(LOOKING_UP), "{command:?} {:?}", p.message);
                        // The pointer goes on.
                        p.sheets.get_mut(&S).unwrap().view.cursor = Some([-500., -500.]);
                    }).unwrap();
                };
                let quick = |what: &str, took: Duration| {
                    println!("{what}: done after {took:?}, longest stall {:?}", stall.get());
                    assert!(stall.get() < Duration::from_millis(300), "{what} {:?}", stall.get());
                };
                until(cx, "names", &settled).await;
                edit(cx);
                pane.update(cx, |p, cx| p.sheet_names_known(cx)).unwrap();
                until(cx, "names", &settled).await;

                edit(cx);
                run(Command::Highlight, cx);
                let took = until(cx, "stands out", &|p| p.ui.layers.highlighted_net.as_deref() == Some(&net) && p.sheets[&S].scene.highlighted.contains(&wire.0)).await;
                quick("Highlight", took);
                pane.update(cx, |p, _| assert_eq!(p.message, None)).unwrap();
                // The same off and on again, by the last highlight.
                until(cx, "names", &settled).await;
                window.update(cx, |p, window, cx| p.run(Command::ClearHighlight, window, cx)).unwrap();
                pane.update(cx, |p, _| assert!(p.sheets[&S].scene.highlighted.is_empty())).unwrap();
                edit(cx);
                stall.set(Duration::ZERO);
                window.update(cx, |p, window, cx| p.act(UiAction::HighlightNet(Some(net.clone())), window, cx)).unwrap();
                let took = until(cx, "stands out", &|p| p.sheets[&S].scene.highlighted.contains(&wire.0)).await;
                quick("Highlight by name", took);
                window.update(cx, |p, window, cx| p.run(Command::ClearHighlight, window, cx)).unwrap();

                // Dropped for another choice and for another command.
                for other in [false, true] {
                    until(cx, "names", &settled).await;
                    edit(cx);
                    run(Command::Highlight, cx);
                    if other {
                        window.update(cx, |p, window, cx| p.run(Command::Cancel, window, cx)).unwrap();
                        pane.update(cx, |p, _| assert!(!p.awaits_names())).unwrap();
                        pane.update(cx, |p, cx| p.sheet_names_known(cx)).unwrap();
                    } else {
                        choose(Some(text), cx);
                    }
                    until(cx, "names", &settled).await;
                    cx.background_executor().timer(Duration::from_millis(200)).await;
                    pane.update(cx, |p, _| assert!(p.sheets[&S].scene.highlighted.is_empty() && p.message.as_deref() != Some(LOOKING_UP), "{other} {:?}", p.message)).unwrap();
                }

                choose(Some(wire.0), cx);
                until(cx, "names", &settled).await;
                edit(cx);
                run(Command::NetClass, cx);
                let took = until(cx, "asks for the class", &|p| matches!(p.prompt.as_ref().map(|q| &q.ask), Some(Ask::ClassNets { .. }))).await;
                quick("Net class", took);
                pane.update(cx, |p, _| { assert!(p.prompt.take().unwrap().value.contains(net.trim_start_matches('/'))); }).unwrap();

                // The Net Navigator reads the whole project.
                let listed = |p: &KicadBloodPane| p.names.later.is_empty() && p.navigator.nets.len() > 1 && !p.navigator.reading && !p.navigator.ask;
                until(cx, "names", &settled).await;
                for (what, command) in [("Net Navigator", Command::NetNavigator), ("Find in it", Command::FindNet), ("Next item", Command::NetItem(true)), ("Item before", Command::NetItem(false))] {
                    if what != "Net Navigator" { edit(cx); }
                    if let Command::NetItem(_) = command { pane.update(cx, |p, _| p.ui.layers.highlighted_net = Some(net.clone())).unwrap(); }
                    stall.set(Duration::ZERO);
                    window.update(cx, |p, window, cx| p.run(command, window, cx)).unwrap();
                    let took = until(cx, what, &listed).await;
                    quick(what, took);
                    pane.update(cx, |p, _| {
                        println!("{what}: {} nets, {:?}, {:?}", p.navigator.nets.len(), p.navigator.chosen, p.message);
                        assert!(p.message.is_none());
                        assert_eq!(p.navigator.chosen.as_ref().map(|c| c.0.as_str()), (what != "Net Navigator").then_some(net.as_str()));
                        p.navigator.typing = false;
                    }).unwrap();
                    choose(Some(wire.0), cx);
                }
                // A label, and then what is next to it on its net, right after an edit.
                let (label, lit, at, next) = pane.update(cx, |p, _| {
                    let copy = p.hierarchy.active_node().unwrap().instance_path.clone();
                    let unit = p.ui.status_bar.unit();
                    let n = &p.navigator;
                    n.nets.iter().find_map(|(net, on)| {
                        let sheet = on.iter().find(|s| s.copy == copy && s.things.len() > 2)?;
                        let i = sheet.things.iter().position(|t| matches!(t.what, crate::engine::net_tree::OnNet::Label(..)))?;
                        let at = (net.clone(), Some(copy.clone()), Some(i));
                        Some((sheet.things[i].uuid.clone(), net.clone(), at.clone(), n.beside(&at, true, unit)?))
                    }).unwrap()
                }).unwrap();
                pane.update(cx, |p, cx| {
                    p.ui.layers.highlighted_net = Some(lit);
                    p.navigator.chosen = Some(at.clone());
                    let sheet = p.sheets.get_mut(&S).unwrap();
                    let id = sheet.doc.find(&label).unwrap();
                    sheet.tools.selection = [id].into();
                    cx.notify();
                }).unwrap();
                until(cx, "names", &settled).await;
                edit(cx);
                window.update(cx, |p, window, cx| p.run(Command::NetItem(true), window, cx)).unwrap();
                pane.update(cx, |p, _| assert!(p.awaits_names())).unwrap();
                until(cx, "next", &listed).await;
                pane.update(cx, |p, _| {
                    println!("from {at:?} to {:?}, {next:?}, {:?}", p.navigator.chosen, p.message);
                    assert_eq!(p.navigator.chosen, Some(next));
                }).unwrap();
                window.update(cx, |p, window, cx| { p.run(Command::NetNavigator, window, cx); p.run(Command::ClearHighlight, window, cx); }).unwrap();

                // Two clicks and then the pointer elsewhere: the net once, and nothing for where it was moved to.
                choose(None, cx);
                until(cx, "names", &settled).await;
                edit(cx);
                stall.set(Duration::ZERO);
                pane.update(cx, |p, cx| {
                    p.begin_wait(origins::Waits::SimProbe);
                    for (at, click) in [([-500., -500.], false), (wire.1, true), ([-500., -500.], false), ([-400., -500.], false)] {
                        assert!(p.aim_origin(at, Mods::default(), click, cx));
                    }
                    assert_eq!(p.names.later.len(), 2);
                }).unwrap();
                let took = until(cx, "probed", &|p| p.names.later.is_empty()).await;
                quick("Simulator's probe", took);
                pane.update(cx, |p, _| {
                    println!("{:?}", p.message);
                    assert!(p.message.as_ref().unwrap().starts_with("Added probe"));
                    assert!(p.sheets[&S].bright.is_empty());
                    p.placing = None;
                }).unwrap();
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// Three panes on one sheet, `L`, `R` and `C`, and which of them are heard while names are looked up.
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn late_names_do_not_replace_what_came_after() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let u = |n: u32| format!("72000000-0000-4000-8000-{n:012}");
        let small = "(effects (font (size 1.27 1.27)))";
        let line = |n: u32, y: &str, name: &str| format!(
            r#"(wire (pts (xy 25.4 {y}) (xy 50.8 {y})) (stroke (width 0) (type default)) (uuid "{}")) (label "{name}" (at 30.48 {y} 0) {small} (uuid "{}"))"#, u(n), u(n + 1));
        let sheet = |n: u32, rest: &str| format!(
            r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) {rest} (embedded_fonts no))"#, u(n));
        let below = format!(r#"(sheet (at 50.8 45.72) (size 20.32 10.16) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
            (property "Sheetname" "C" (at 50.8 45 0) {small}) (property "Sheetfile" "sub/c.kicad_sch" (at 50.8 57 0) {small})
            (pin "IN" input (at 50.8 50.8 180) (uuid "{}") {small}) (instances (project "top" (path "/{}" (page "2")))))
            (text "NOTE" (at 100 100 0) {small} (uuid "{}")) (sheet_instances (path "/" (page "1")))"#, u(2), u(3), u(1), u(9));
        let (top, child) = (dir.join("top.kicad_sch"), dir.join("sub/c.kicad_sch"));
        std::fs::create_dir(dir.join("sub")).unwrap();
        std::fs::write(&top, sheet(1, &format!("{} {} {below}", line(4, "50.8", "ONE"), line(6, "76.2", "TWO")))).unwrap();
        std::fs::write(&child, sheet(10, &format!(r#"(hierarchical_label "IN" (shape input) (at 25.4 50.8 180) {small} (uuid "{}"))"#, u(11)))).unwrap();
        std::fs::write(dir.join("top.kicad_pro"), "{}").unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let first = top.clone();
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(first), socket: None, timings: false }, window, cx))
            }).unwrap();
            cx.spawn(async move |cx| {
                const S: EditorMode = EditorMode::Schematic;
                let left = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                let until = async |pane: &Entity<KicadBloodPane>, cx: &mut gpui::AsyncApp, what: &str, ready: &dyn Fn(&KicadBloodPane) -> bool| {
                    for _ in 0..200 {
                        cx.background_executor().timer(Duration::from_millis(10)).await;
                        if pane.update(cx, |p, _| ready(p)).unwrap() { return true }
                    }
                    eprintln!("NOT: {what}");
                    false
                };
                let settle = async |cx: &mut gpui::AsyncApp| cx.background_executor().timer(Duration::from_millis(400)).await;
                assert!(until(&left, cx, "opened", &|p| p.sheets.contains_key(&S) && p.hierarchy.tree.is_some()).await);
                for n in 1..3 {
                    window.update(cx, |p, window, cx| p.show_beside(tabs::Beside::File(top.clone(), None), false, window, cx)).unwrap().unwrap();
                    assert!(until(&left, cx, "beside", &|p| p.other_panes().len() == n).await);
                }
                let mut others = left.update(cx, |p, _| p.other_panes()).unwrap();
                let (other, right) = (others.remove(1), others.remove(0));
                for p in [&right, &other] { assert!(until(p, cx, "beside", &|p| p.sheets.contains_key(&S)).await); }
                settle(cx).await;
                let ids: Vec<Vec<u64>> = [&left, &right, &other].into_iter().map(|p| p.update(cx, |p, _| {
                    let doc = &mut p.sheets.get_mut(&S).unwrap().doc;
                    [4, 6, 9].map(|n| doc.find(&u(n)).unwrap()).to_vec()
                }).unwrap()).collect();
                // Which of the two wires is lit in a pane, by where it is.
                let lit = |p: &KicadBloodPane| p.sheets[&S].scene.probe_bounds().map(|b| if b[3] < 60. { 1 } else { 2 });
                // Changes a sheet that is not open, so that the names have to be looked up again.
                let stale = || {
                    let text = std::fs::read_to_string(&child).unwrap();
                    std::fs::write(&child, text + "\n").unwrap();
                };
                // What a pane points at, chosen or not, as if by hand.
                let choose = |pane: &Entity<KicadBloodPane>, id: Option<u64>, cx: &mut gpui::AsyncApp| pane.update(cx, |p, cx| {
                    let tools = &mut p.sheets.get_mut(&S).unwrap().tools;
                    tools.selection.clear();
                    tools.selection.extend(id);
                    cx.notify();
                }).unwrap();
                let mut wrong = vec![];

                choose(&left, Some(ids[0][0]), cx);
                assert!(until(&right, cx, "R shows wire 1", &|p| lit(p) == Some(1)).await);
                settle(cx).await;
                stale();
                choose(&left, Some(ids[0][1]), cx);
                if !until(&right, cx, "R shows wire 2", &|p| lit(p) == Some(2)).await { wrong.push("retry after a sheet in another folder changed") }

                // Each is at its own place while L waits for the net of wire 1.
                let wait = async |cx: &mut gpui::AsyncApp| {
                    choose(&left, None, cx);
                    choose(&right, None, cx);
                    settle(cx).await;
                    left.update(cx, |p, cx| { p.names_known(cx); }).unwrap();
                    settle(cx).await;
                    for p in [&right, &other] {
                        p.update(cx, |p, _| { p.sheets.get_mut(&S).unwrap().view.set_camera([150., 150.], 9.); }).unwrap();
                    }
                    stale();
                    left.update(cx, |p, cx| {
                        p.sheets.get_mut(&S).unwrap().tools.selection.insert(ids[0][0]);
                        p.keep_up(cx);
                        assert!(p.names.to_send.is_some());
                    }).unwrap();
                };
                let at = |pane: &Entity<KicadBloodPane>, cx: &mut gpui::AsyncApp| pane.update(cx, |p, _| (lit(p), p.sheets[&S].view.camera().0 == [150., 150.])).unwrap();

                wait(cx).await;
                settle(cx).await;
                if [at(&right, cx), at(&other, cx)] != [(Some(1), false); 2] { wrong.push("nothing came after") }

                wait(cx).await;
                right.update(cx, |p, cx| p.live_probe(None, false, cx)).unwrap();
                settle(cx).await;
                if at(&other, cx) != (Some(1), false) { wrong.push("R points at nothing, which is no news to C") }

                wait(cx).await;
                right.update(cx, |p, cx| {
                    p.sheets.get_mut(&S).unwrap().tools.selection.insert(ids[1][1]);
                    p.keep_up(cx);
                }).unwrap();
                settle(cx).await;
                if at(&other, cx).0 != Some(2) { wrong.push("C goes on showing what was chosen in R") }
                if at(&right, cx) != (Some(1), true) { wrong.push("R stays where something was chosen in it") }

                wait(cx).await;
                let names = ProbeEvent { nets: vec!["/TWO".into()], ..Default::default() };
                right.update(cx, |p, cx| p.receive_probe(&names, false, cx)).unwrap();
                settle(cx).await;
                if at(&right, cx) != (Some(2), true) { wrong.push("R goes on showing what the embedder points at") }

                // An assembly points at something in another project, which is nothing here, or in this one.
                let assembly = EntityId::from(u64::MAX);
                for (project, shown) in [("other.kicad_pro", 1), ("top.kicad_pro", 2)] {
                    wait(cx).await;
                    let event = ProbeEvent { project: Some(top.with_file_name(project)), ..names.clone() };
                    right.update(cx, |p, cx| p.guest_probe(assembly, vec![event], cx)).unwrap();
                    settle(cx).await;
                    if [at(&right, cx).0, at(&other, cx).0] != [Some(shown); 2] { wrong.push(project) }
                }

                // R is moved, and then a pane with another project waits for its names too.
                left.update(cx, |p, cx| p.guest_probe(assembly, vec![], cx)).unwrap();
                wait(cx).await;
                right.update(cx, |p, cx| {
                    p.sheets.get_mut(&S).unwrap().view.set_camera([160., 150.], 9.);
                    let event = ProbeEvent { project: Some(top.with_file_name("other.kicad_pro")), ..Default::default() };
                    p.hear_probe(assembly, &event, true, next_number(), (true, false), cx);
                }).unwrap();
                settle(cx).await;
                let now = right.update(cx, |p, _| (lit(p), p.sheets[&S].view.camera().0)).unwrap();
                if now != (Some(1), [160., 150.]) { wrong.push("R stays where it was moved to") }
                if at(&other, cx) != (Some(1), false) { wrong.push("C goes to wire 1") }

                assert!(wrong.is_empty(), "{wrong:#?}");
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// The Properties of a chosen wire of KICAD_PROBE_ROOT, a large project, after an edit in the only pane.
    #[test]
    #[ignore = "requires isolated X display, Blood runtime and KICAD_PROBE_ROOT"]
    fn properties_do_not_wait_for_the_net() {
        let root = PathBuf::from(std::env::var_os("KICAD_PROBE_ROOT").unwrap()).canonicalize().unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(root), socket: None, timings: false }, window, cx))
            }).unwrap();
            let stall = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
            let seen = stall.clone();
            cx.spawn(async move |cx| loop {
                let began = Instant::now();
                cx.background_executor().timer(Duration::from_millis(2)).await;
                seen.set(seen.get().max(began.elapsed()));
            }).detach();
            cx.spawn(async move |cx| {
                const S: EditorMode = EditorMode::Schematic;
                let pane = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                let net = |p: &KicadBloodPane| p.ui.properties.fields.iter().find(|f| f.key == "Net").map(|f| f.value.display(crate::engine::LengthUnit::Mm));
                let until = async |cx: &mut gpui::AsyncApp, what: &str, ready: &dyn Fn(&KicadBloodPane) -> bool| {
                    let began = Instant::now();
                    while began.elapsed() < Duration::from_secs(12) {
                        cx.background_executor().timer(Duration::from_millis(5)).await;
                        if pane.update(cx, |p, _| ready(p)).unwrap() { return }
                    }
                    panic!("{what}");
                };
                until(cx, "opened", &|p| p.sheets.contains_key(&S) && p.hierarchy.tree.is_some()).await;
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let (wires, part) = pane.update(cx, |p, _| {
                    let doc = &mut p.sheets.get_mut(&S).unwrap().doc;
                    let ids: Vec<u64> = doc.scene().unwrap().items().iter().map(|i| i.id).collect();
                    let mut wires: Vec<(u64, String)> = vec![];
                    for &id in &ids {
                        if wires.len() < 2 && doc.kind(id).is_ok_and(|k| k.0 == "wire")
                            && let Ok(Some(net)) = doc.class_net(id) && wires.iter().all(|w| w.1 != net) { wires.push((id, net)); }
                    }
                    (wires, ids.into_iter().find(|id| doc.kind(*id).is_ok_and(|k| k.0 == "text")).unwrap())
                }).unwrap();
                let shown: Vec<String> = wires.iter().map(|w| crate::engine::net_shown(&w.1)).collect();
                let choose = |id: u64, cx: &mut gpui::AsyncApp| pane.update(cx, |p, cx| {
                    let tools = &mut p.sheets.get_mut(&S).unwrap().tools;
                    tools.selection.clear();
                    tools.selection.insert(id);
                    p.sync();
                    cx.notify();
                }).unwrap();
                let edit = |cx: &mut gpui::AsyncApp| pane.update(cx, |p, cx| {
                    p.apply(&[Edit::Move { ids: vec![part], delta: [1.27, 0.] }]).unwrap();
                    p.sync();
                    cx.notify();
                }).unwrap();
                let is = |net: &Option<String>, want: &str| net.as_ref().is_some_and(|n| crate::engine::net_shown(n) == want);
                choose(wires[0].0, cx);
                until(cx, "the net", &|p| is(&net(p), &shown[0])).await;
                for (what, at) in [("edited with a wire chosen", 0), ("another chosen after an edit", 1)] {
                    stall.set(Duration::ZERO);
                    edit(cx);
                    if at == 1 { choose(wires[1].0, cx); }
                    let first = pane.update(cx, |p, _| net(p)).unwrap();
                    until(cx, "the net", &|p| is(&net(p), &shown[at])).await;
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    println!("PANEL {what}: at first {first:?}, stall {:?}", stall.get());
                    assert!(stall.get() < Duration::from_millis(500), "{what}: {:?}", stall.get());
                    assert!(first.is_some_and(|n| n == crate::engine::NET_LATER));
                }
                // All wires at once, with their names known and not known.
                for cold in [false, true] {
                    if cold { edit(cx); }
                    let (count, took) = pane.update(cx, |p, _| {
                        let sheet = p.sheets.get_mut(&S).unwrap();
                        let ids: Vec<u64> = sheet.doc.scene().unwrap().items().iter().map(|i| i.id).collect();
                        let wires: Vec<u64> = ids.into_iter().filter(|id| sheet.doc.kind(*id).is_ok_and(|k| k.0 == "wire")).collect();
                        sheet.tools.selection.clear();
                        sheet.tools.selection.extend(wires);
                        let began = Instant::now();
                        several::fields_typed(sheet).unwrap();
                        (sheet.tools.selection.len(), began.elapsed())
                    }).unwrap();
                    println!("PANEL {count} wires, cold {cold}: {took:?}");
                }
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// Nets of the board KICAD_PROBE_BOARD, that has a schematic with a sheet used twice, from the board alone and then
    /// from any sheet. One that the schematic does not have leaves on screen what was there.
    #[test]
    #[ignore = "requires isolated X display, Blood runtime and KICAD_PROBE_BOARD"]
    fn a_net_of_the_board_opens_a_sheet_that_has_it() {
        let board = PathBuf::from(std::env::var_os("KICAD_PROBE_BOARD").unwrap()).canonicalize().unwrap();
        let asked = std::env::var("KICAD_PROBE_NET").ok();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let top = board.clone();
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(top), socket: None, timings: false }, window, cx))
            }).unwrap();
            cx.spawn(async move |cx| {
                const S: EditorMode = EditorMode::Schematic;
                const P: EditorMode = EditorMode::Pcb;
                let pane = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                let until = async |cx: &mut gpui::AsyncApp, what: &str, ready: &dyn Fn(&KicadBloodPane) -> bool| {
                    let began = Instant::now();
                    while !pane.update(cx, |p, _| ready(p)).unwrap() {
                        assert!(began.elapsed() < Duration::from_secs(20), "{what}: {:?}", pane.update(cx, |p, _| p.message.clone()).unwrap());
                        cx.background_executor().timer(Duration::from_millis(10)).await;
                    }
                    began.elapsed()
                };
                let probe = |net: &str, cx: &mut gpui::AsyncApp| window.update(cx, |p, window, cx| {
                    p.enter(P, cx);
                    p.sheets.get_mut(&P).unwrap().tools.selection = Default::default();
                    p.ui.layers.highlighted_net = Some(net.to_owned());
                    p.act(UiAction::CrossProbe, window, cx);
                }).unwrap();
                let shown = |p: &KicadBloodPane| (p.sheets.get(&S).map(|s| s.doc.path().to_owned()), p.hierarchy.active_path.clone(), p.hierarchy.tree.as_ref().map(|t| t.root_file.clone()));
                until(cx, "opened", &|p| p.sheets.contains_key(&P)).await;
                let nets: Vec<String> = pane.update(cx, |p, _| p.sheets.get_mut(&P).unwrap().doc.nets().unwrap().into_iter().map(|n| n.0).filter(|n| !n.is_empty()).collect()).unwrap();
                pane.update(cx, |p, _| println!("PROBE {} nets, schematic open: {}", nets.len(), p.sheets.contains_key(&S))).unwrap();

                // One that is nowhere, with nothing of the schematic open or whatever the project opened.
                let before = pane.update(cx, |p, _| shown(p)).unwrap();
                probe("/no such net", cx);
                let took = until(cx, "nowhere", &|p| !p.awaits_names()).await;
                pane.update(cx, |p, _| {
                    println!("PROBE nowhere after {took:?}: {:?}", p.message);
                    assert!(p.message.as_ref().unwrap().contains("has no net /no such net") && p.mode() == P);
                    assert_eq!(shown(p).0, before.0);
                }).unwrap();

                let step = (nets.len() / 6).max(1);
                for net in asked.iter().chain(nets.iter().step_by(step)) {
                    probe(net, cx);
                    let took = until(cx, net, &|p| !p.awaits_names()).await;
                    pane.update(cx, |p, _| {
                        println!("PROBE {net} after {took:?}: {:?} {} {:?}", p.sheets.get(&S).and_then(|s| s.doc.path().file_name()), p.hierarchy.active_path, p.message);
                        assert!(p.mode() == S && p.message.is_none(), "{net}: {:?}", p.message);
                        let sheet = p.sheets.get_mut(&S).unwrap();
                        let lit = !sheet.doc.net_items(net).unwrap().is_empty() && !sheet.scene.highlighted.is_empty();
                        // A pin without a wire is chosen with its mark or part.
                        assert!(lit || net.starts_with("unconnected-") && !sheet.scene.selected.is_empty(), "{net}");
                    }).unwrap();
                }
                // From the second copy of a sheet: with its names known, right after an edit, and given up on the way.
                let (file, copy) = pane.update(cx, |p, _| {
                    let tree = p.hierarchy.tree.as_ref().unwrap();
                    let twice = tree.nodes.iter().map(|n| tree.find_by_file(&n.file)).find(|all| all.len() > 1).unwrap();
                    (twice[1].file.clone(), twice[1].instance_path.clone())
                }).unwrap();
                for how in ["known", "edited", "dropped"] {
                    pane.update(cx, |p, cx| {
                        p.activate_schematic_sync(&file, Some(&copy)).unwrap();
                        p.show_active_copy().unwrap();
                        p.enter(S, cx);
                    }).unwrap();
                    if how == "known" {
                        pane.update(cx, |p, cx| p.sheet_names_known(cx)).unwrap();
                        until(cx, "names", &|p| p.sheets[&S].doc.nets_wanted().is_none()).await;
                    } else {
                        pane.update(cx, |p, _| {
                            let doc = &mut p.sheets.get_mut(&S).unwrap().doc;
                            let id = doc.scene().unwrap().items().iter().map(|i| i.id).find(|&i| doc.kind(i).is_ok_and(|k| k.0 == "text" || k.0 == "symbol")).unwrap();
                            p.apply(&[Edit::Move { ids: vec![id], delta: [1.27, 0.] }]).unwrap();
                        }).unwrap();
                    }
                    let before = pane.update(cx, |p, _| shown(p)).unwrap();
                    assert_eq!((before.0.as_ref(), &before.1), (Some(&file), &copy));
                    probe("/no such net", cx);
                    if how == "dropped" {
                        pane.update(cx, |p, cx| { assert!(p.awaits_names()); p.forget_waiting(); cx.notify(); }).unwrap();
                    }
                    let took = until(cx, how, &|p| !p.awaits_names()).await;
                    pane.update(cx, |p, _| {
                        println!("PROBE nowhere, {how}, after {took:?}: {:?}", p.message);
                        assert!(p.message.as_ref().is_some_and(|m| m.contains("has no net")) || how == "dropped");
                        assert_eq!(shown(p), before, "{how}");
                        assert_eq!(p.sheets[&S].doc.shown_copy(), p.hierarchy.active_instance(), "{how}");
                    }).unwrap();
                }
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// Two versions of a project with the same names and ids, and one sheet that both have. A net of the second one's
    /// board is looked for in the second one while that sheet is on screen as the first one's.
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn a_shared_sheet_is_read_as_that_of_the_board() {
        let tmp = tempfile::tempdir().unwrap();
        let at = |name: &str| tmp.path().canonicalize().unwrap().join(name);
        let u = |n: u32| format!("7c000000-0000-4000-8000-{n:012}");
        let head = |n: u32| format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols)"#, u(n));
        let wire = |n: u32, kind: &str| format!(r#"(wire (pts (xy 25.4 50.8) (xy 50.8 50.8)) (stroke (width 0) (type default)) (uuid "{}")) ({kind} (at 30.48 50.8 0) (effects (font (size 1.27 1.27))) (uuid "{}"))"#, u(n), u(n + 1));
        for folder in ["old", "new", "shared"] {
            std::fs::create_dir(at(folder)).unwrap();
        }
        for (folder, net) in [("old", "GA"), ("new", "GB")] {
            let sheet = format!(r#"(sheet (at 50.8 45.72) (size 20.32 10.16) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
                (property "Sheetname" "C" (at 50.8 45 0) (effects (font (size 1.27 1.27)))) (property "Sheetfile" "../shared/c.kicad_sch" (at 50.8 57 0) (effects (font (size 1.27 1.27))))
                (pin "P" input (at 50.8 50.8 180) (effects (font (size 1.27 1.27))) (uuid "{}")) (instances (project "top" (path "/{}" (page "2")))))"#, u(9), u(10), u(1));
            std::fs::write(at(&format!("{folder}/top.kicad_sch")), format!(r#"{} {} {sheet} (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#, head(1), wire(2, &format!("label \"{net}\"")))).unwrap();
            std::fs::write(at(&format!("{folder}/top.kicad_pro")), "{}").unwrap();
        }
        std::fs::write(at("shared/c.kicad_sch"), format!("{} {} (embedded_fonts no))", head(20), wire(21, r#"hierarchical_label "P" (shape input)"#))).unwrap();
        std::fs::write(at("new/top.kicad_pcb"), r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4")
            (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup) (net 0 "") (net 1 "/GB")
            (segment (start 10 10) (end 20 10) (width 0.2) (layer "F.Cu") (net 1) (uuid "7c000000-0000-4000-8000-000000000099")))"#).unwrap();
        let (old, board, child, new) = (at("old/top.kicad_sch"), at("new/top.kicad_pcb"), at("shared/c.kicad_sch"), at("new/top.kicad_sch"));
        let copy = format!("/{}/{}", u(1), u(9));
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let first = old.clone();
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(first), socket: None, timings: false }, window, cx))
            }).unwrap();
            cx.spawn(async move |cx| {
                const S: EditorMode = EditorMode::Schematic;
                const P: EditorMode = EditorMode::Pcb;
                let pane = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                let until = async |cx: &mut gpui::AsyncApp, what: &str, ready: &dyn Fn(&KicadBloodPane) -> bool| {
                    let began = Instant::now();
                    while !pane.update(cx, |p, _| ready(p)).unwrap() {
                        assert!(began.elapsed() < Duration::from_secs(10), "{what}: {:?}", pane.update(cx, |p, _| p.message.clone()).unwrap());
                        cx.background_executor().timer(Duration::from_millis(10)).await;
                    }
                };
                let root_is = |p: &KicadBloodPane, root: &std::path::Path| p.hierarchy.tree.as_ref().is_some_and(|t| t.root_file == root);
                until(cx, "opened", &|p| p.sheets.contains_key(&S) && p.hierarchy.tree.is_some()).await;
                for (net, found) in [("/GB", true), ("/NOT_THERE", false)] {
                    // The sheet as the old project's, with its names known.
                    pane.update(cx, |p, cx| p.open(old.clone(), None, cx)).unwrap();
                    until(cx, "old", &|p| root_is(p, &old) && p.sheets[&S].doc.path() == old).await;
                    pane.update(cx, |p, cx| { p.activate_schematic_sync(&child, Some(&copy)).unwrap(); p.show_active_copy().unwrap(); p.enter(S, cx); p.sheet_names_known(cx) }).unwrap();
                    until(cx, "old names", &|p| p.sheets[&S].doc.nets_wanted().is_none()).await;
                    let ours = |p: &mut KicadBloodPane, net: &str| !p.sheets.get_mut(&S).unwrap().doc.net_items(net).unwrap().is_empty();
                    assert!(pane.update(cx, |p, _| ours(p, "/GA")).unwrap());
                    pane.update(cx, |p, cx| p.open(board.clone(), None, cx)).unwrap();
                    until(cx, "board", &|p| p.mode() == P && p.sheets.contains_key(&P)).await;
                    let before = pane.update(cx, |p, _| p.hierarchy.tree.as_ref().map(|t| t.root_file.clone())).unwrap();
                    window.update(cx, |p, window, cx| {
                        p.sheets.get_mut(&P).unwrap().tools.selection = Default::default();
                        p.ui.layers.highlighted_net = Some(net.to_owned());
                        p.act(UiAction::CrossProbe, window, cx);
                    }).unwrap();
                    until(cx, net, &|p| !p.awaits_names()).await;
                    pane.update(cx, |p, _| {
                        println!("PROBE {net}: {:?} in {:?}, before {before:?}, {:?}", p.sheets[&S].doc.path(), p.hierarchy.tree.as_ref().map(|t| &t.root_file), p.message);
                        if found {
                            assert!(p.mode() == S && p.message.is_none() && root_is(p, &new));
                            // It is on the sheet that was open, which is that of the new one, too.
                            assert_eq!(p.sheets[&S].doc.path(), child);
                            assert!(ours(p, "/GB") && !p.sheets[&S].scene.highlighted.is_empty());
                        } else {
                            assert!(p.mode() == P && p.message.as_ref().unwrap().contains("has no net"));
                            assert_eq!(p.hierarchy.tree.as_ref().map(|t| t.root_file.clone()), before);
                            // Its names are again those of the project that it is shown in.
                            assert!(ours(p, if before.as_ref() == Some(&old) { "/GA" } else { "/GB" }));
                        }
                    }).unwrap();
                }
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// A host selects by net right after an edit: the nets are looked up beside the window, and what was asked for or
    /// selected later is not undone by an answer that comes late.
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn a_host_selects_nets_once_they_are_known() {
        use std::sync::atomic::Ordering::SeqCst;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("top.kicad_sch");
        let u = |n: u32| format!("7f000000-0000-4000-8000-{n:012}");
        let head = |n: u32| format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols)"#, u(n));
        let wire = |y: f64, kind: &str, name: &str, id: u32| format!(
            r#"(wire (pts (xy 25.4 {y}) (xy 50.8 {y})) (stroke (width 0) (type default)) (uuid "{}")) ({kind} "{name}" (at 30.48 {y} 0) (effects (font (size 1.27 1.27))) (uuid "{}"))"#, u(id), u(id + 1));
        // On the pages L comes first, and in a list by name last.
        let inner = |name: &str, x: f64, id: u32| format!(
            r#"(sheet (at {x} 101.6) (size 25.4 20.32) (stroke (width 0) (type default)) (fill (color 0 0 0 0)) (uuid "{}") (property "Sheetname" "{name}" (at {x} 101 0) (effects (font (size 1.27 1.27))))
            (property "Sheetfile" "c.kicad_sch" (at {x} 123 0) (effects (font (size 1.27 1.27)))) (instances (project "top" (path "/{}" (page "{id}")))))"#, u(id), u(1));
        std::fs::write(&root, [head(1), wire(25.4, "label", "SIG", 2), wire(38.1, "global_label", "GND", 4), inner("ZL", 25.4, 10), inner("R", 76.2, 11),
            format!(r#"(text "NOTE" (at 101.6 50.8 0) (effects (font (size 1.27 1.27))) (uuid "{}")) (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#, u(6))].concat()).unwrap();
        std::fs::write(root.with_file_name("c.kicad_sch"), [head(20), wire(25.4, "label", "N", 21), "(embedded_fonts no))".into()].concat()).unwrap();
        std::fs::write(root.with_extension("kicad_pro"), "{}").unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(root), socket: None, timings: false }, window, cx))
            }).unwrap();
            cx.spawn(async move |cx| {
                const S: EditorMode = EditorMode::Schematic;
                let pane = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                let began = Instant::now();
                while !pane.update(cx, |p, _| p.sheets.contains_key(&S) && p.hierarchy.tree.is_some()).unwrap() {
                    assert!(began.elapsed() < Duration::from_secs(8), "not opened");
                    cx.background_executor().timer(Duration::from_millis(10)).await;
                }
                let patience = std::cell::Cell::new(Duration::from_secs(20));
                let ask = |cx: &mut gpui::AsyncApp, nets: &[&str], sheet: &str| {
                    let patience = patience.get();
                    let client = pane.update(cx, |p, _| p.ipc.in_process_client()).unwrap();
                    let params = serde_json::json!({"kind": 2, "nets": nets, "sheet": sheet});
                    cx.background_executor().spawn(async move {
                        client.call_with(crate::ipc::IpcCommand::Raw { cmd: "items.select".into(), params }, Default::default(), patience).unwrap()
                    })
                };
                // The sheet on show, the wires and labels that stand out there, and whether the host has heard of it.
                let now = |cx: &mut gpui::AsyncApp| pane.update(cx, |p, _| {
                    let told = !p.names.untold && p.chosen.get(&S).is_some_and(|c| c.1 == p.sheets[&S].tools.ordered());
                    let sheet = p.sheets.get_mut(&S).unwrap();
                    let mut lit: Vec<String> = sheet.scene.highlighted.clone().into_iter().map(|id| sheet.doc.uuid(id).unwrap()).collect();
                    lit.sort();
                    (p.hierarchy.active_path.clone(), lit, told)
                }).unwrap();
                let edit = |cx: &mut gpui::AsyncApp| pane.update(cx, |p, cx| {
                    p.activate_schematic_sync(&p.hierarchy.tree.as_ref().unwrap().root_file.clone(), Some("/")).unwrap();
                    p.show_active_copy().unwrap();
                    let text = p.sheets.get_mut(&S).unwrap().doc.find(&u(6)).unwrap();
                    p.apply(&[Edit::Move { ids: vec![text], delta: [1.27, 0.] }]).unwrap();
                    p.sync();
                    cx.notify();
                    assert!(p.sheets[&S].doc.nets_wanted().is_some());
                }).unwrap();
                let names = |answer: &serde_json::Value, key: &str| answer[key]["nets"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_owned()).collect::<Vec<_>>();
                let copies = [10, 11].map(|n| format!("/{}/{}", u(1), u(n)));
                let on = |ids: &[u32]| ids.iter().map(|n| u(*n)).collect::<Vec<_>>();

                // The net asked for first goes before the page that comes first. A sheet asked for goes before both.
                for (sheet, copy) in [("", &copies[1]), (copies[0].as_str(), &copies[0])] {
                    edit(cx);
                    let answer = ask(cx, &["/R/N", "/ZL/N"], sheet).await;
                    assert_eq!((answer["status"].as_u64(), names(&answer, "found")), (Some(0), vec!["/R/N".to_owned(), "/ZL/N".into()]));
                    let (path, lit, told) = now(cx);
                    assert!(path.ends_with(copy.rsplit('/').next().unwrap()), "{path} for {sheet:?}");
                    assert_eq!((lit, told), (on(&[21, 22]), true));
                    cx.background_executor().timer(Duration::from_millis(200)).await;
                    assert!(now(cx).2);
                }
                // With and without a slash, and the answer has them as they were asked for.
                edit(cx);
                let answer = ask(cx, &["SIG", "/GND", "NOPE"], "").await;
                assert_eq!((names(&answer, "found"), names(&answer, "not_found")), (vec!["SIG".to_owned(), "/GND".into()], vec!["NOPE".to_owned()]));
                assert_eq!(now(cx), ("/".to_owned(), on(&[2, 3, 4, 5]), true));

                // Nothing is asked for while the first still waits: both are answered, and nothing stands out.
                edit(cx);
                let first = ask(cx, &["/R/N"], "");
                while pane.update(cx, |p, _| !p.navigator_waits()).unwrap() {
                    cx.background_executor().timer(Duration::from_millis(1)).await;
                }
                let second = ask(cx, &[], "").await;
                let first = first.await;
                assert_eq!((first["status"].as_u64(), second["status"].as_u64()), (Some(9), Some(0)), "{first} {second}");
                cx.background_executor().timer(Duration::from_millis(300)).await;
                assert_eq!(now(cx), ("/".to_owned(), vec![], true));
                // Also when the first has gone to its sheet by then: the pane is back where it was.
                edit(cx);
                let first = ask(cx, &["/R/N"], "");
                while pane.update(cx, |p, _| p.hierarchy.active_path == "/").unwrap() {
                    cx.background_executor().timer(Duration::from_millis(1)).await;
                }
                let second = ask(cx, &[], "").await;
                let first = first.await;
                assert_eq!((first["status"].as_u64(), second["status"].as_u64()), (Some(9), Some(0)), "{first} {second}");
                cx.background_executor().timer(Duration::from_millis(300)).await;
                assert_eq!(now(cx), ("/".to_owned(), vec![], true));

                // So it is with what a person selects.
                edit(cx);
                let first = ask(cx, &["/R/N"], "");
                while pane.update(cx, |p, _| !p.navigator_waits()).unwrap() {
                    cx.background_executor().timer(Duration::from_millis(1)).await;
                }
                pane.update(cx, |p, cx| {
                    let sheet = p.sheets.get_mut(&S).unwrap();
                    sheet.tools.selection = [sheet.doc.find(&u(2)).unwrap()].into();
                    p.sync();
                    cx.notify();
                }).unwrap();
                assert_eq!(first.await["status"], 9);
                pane.update(cx, |p, _| {
                    let sheet = p.sheets.get_mut(&S).unwrap();
                    assert_eq!((p.hierarchy.active_path.as_str(), sheet.tools.ordered()), ("/", vec![sheet.doc.find(&u(2)).unwrap()]));
                }).unwrap();

                // A net that has another name by the time its sheet is on show is not said to be found.
                edit(cx);
                let answer = ask(cx, &["/R/N", "/R/M"], "");
                while pane.update(cx, |p, _| p.hierarchy.active_path == "/").unwrap() {
                    cx.background_executor().timer(Duration::from_millis(1)).await;
                }
                pane.update(cx, |p, cx| {
                    assert!(p.sheets[&S].doc.nets_wanted().is_some() && p.navigator_waits(), "too late to tell");
                    let label = p.sheets.get_mut(&S).unwrap().doc.find(&u(22)).unwrap();
                    p.apply(&[Edit::SetProperty { id: label, key: "Text".into(), value: "M".into() }]).unwrap();
                    p.sync();
                    cx.notify();
                }).unwrap();
                let answer = answer.await;
                assert_eq!((names(&answer, "found"), names(&answer, "not_found")), (vec!["/R/M".to_owned()], vec!["/R/N".to_owned()]), "{answer}");
                assert_eq!((now(cx).1, now(cx).2), (on(&[21, 22]), true));
                pane.update(cx, |p, _| {
                    let label = p.sheets.get_mut(&S).unwrap().doc.find(&u(22)).unwrap();
                    p.apply(&[Edit::SetProperty { id: label, key: "Text".into(), value: "N".into() }]).unwrap();
                }).unwrap();

                // While the sheets are changed all the time the host is not kept waiting, and nothing is selected later.
                edit(cx);
                let began = Instant::now();
                patience.set(Duration::from_secs(3));
                let answer = ask(cx, &["/R/N"], "");
                patience.set(Duration::from_secs(20));
                while began.elapsed() < Duration::from_millis(2800) {
                    edit(cx);
                    cx.background_executor().timer(Duration::from_millis(1)).await;
                }
                assert_eq!(answer.await["error"], "The nets could not be looked up in time");
                cx.background_executor().timer(Duration::from_millis(500)).await;
                assert_eq!(now(cx).0, "/");

                // The host is told why when they cannot be listed, and asking again tries again.
                let broken = crate::engine::NetsReader::fail_tree();
                broken.store(1000, SeqCst);
                edit(cx);
                let answer = ask(cx, &["/R/N"], "").await;
                assert_eq!((answer["status"].as_u64(), answer["error"].as_str()), (Some(9), Some("The nets cannot be listed: made to fail")));
                broken.store(0, SeqCst);
                assert_eq!(ask(cx, &["/R/N"], "").await["status"], 0);
                assert_eq!(now(cx).1, on(&[21, 22]));
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// With a schematic in each of two panes a host's selection goes to the one that has it, and only that one changes.
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn a_host_selection_goes_to_the_pane_that_has_it() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let u = |n: u32| format!("7e000000-0000-4000-8000-{n:012}");
        let small = "(effects (font (size 1.27 1.27)))";
        let line = "(stroke (width 0) (type default))";
        let head = |n: u32| format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols)"#, u(n));
        let wire = |y: f64, kind: &str, name: &str, id: u32| format!(r#"(wire (pts (xy 25.4 {y}) (xy 50.8 {y})) {line} (uuid "{}")) ({kind} "{name}" (at 30.48 {y} 0) {small} (uuid "{}"))"#, u(id), u(id + 1));
        let copy = |name: &str, x: f64, id: u32| format!(r#"(sheet (at {x} 101.6) (size 25.4 20.32) {line} (fill (color 0 0 0 0)) (uuid "{}") (property "Sheetname" "{name}" (at {x} 101 0) {small}) (property "Sheetfile" "c.kicad_sch" (at {x} 123 0) {small}) (instances (project "left" (path "/{}" (page "{id}")))))"#, u(id), u(1));
        let inner = [copy("S", 25.4, 10), copy("T", 76.2, 11)].concat();
        let end = r#"(sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#.to_owned();
        std::fs::write(dir.join("left.kicad_sch"), [head(1), wire(25.4, "label", "SIG", 2), wire(38.1, "global_label", "GND", 4), inner, end.clone()].concat()).unwrap();
        std::fs::write(dir.join("c.kicad_sch"), [head(20), wire(25.4, "label", "N", 21), "(embedded_fonts no))".into()].concat()).unwrap();
        std::fs::write(dir.join("right.kicad_sch"), [head(100), wire(25.4, "label", "ONLY", 102), wire(38.1, "global_label", "GND", 104), end].concat()).unwrap();
        let third = [head(200), wire(25.4, "label", "LAST", 202), wire(38.1, "global_label", "GND", 204), r#"(sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#.into()].concat();
        std::fs::write(dir.join("third.kicad_sch"), third).unwrap();
        for name in ["left", "right", "third"] {
            std::fs::write(dir.join(name).with_extension("kicad_pro"), "{}").unwrap();
        }
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let file = move |name: &str| dir.join(name).with_extension("kicad_sch");
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(file("left")), socket: None, timings: false }, window, cx))
            }).unwrap();
            cx.spawn(async move |cx| {
                const S: EditorMode = EditorMode::Schematic;
                let left = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                let opened = async |cx: &mut gpui::AsyncApp, pane: &Entity<KicadBloodPane>| {
                    let began = Instant::now();
                    while !pane.update(cx, |p, _| p.sheets.contains_key(&S) && p.hierarchy.tree.is_some()).unwrap() {
                        assert!(began.elapsed() < Duration::from_secs(8), "not opened");
                        cx.background_executor().timer(Duration::from_millis(10)).await;
                    }
                };
                opened(cx, &left).await;
                window.update(cx, |p, window, cx| p.show_beside(tabs::Beside::File(file("right"), None), false, window, cx)).unwrap().unwrap();
                let right = left.update(cx, |p, _| p.other_panes().remove(0)).unwrap();
                opened(cx, &right).await;
                let ask = |cx: &mut gpui::AsyncApp, nets: &[&str], sheet: &str, within: serde_json::Value| {
                    let client = left.update(cx, |p, _| p.ipc.in_process_client()).unwrap();
                    let params = serde_json::json!({"kind": 2, "nets": nets, "sheet": sheet, "within": within});
                    cx.background_executor().spawn(async move {
                        client.call_with(crate::ipc::IpcCommand::Raw { cmd: "items.select".into(), params }, Default::default(), Duration::from_secs(20)).unwrap()
                    })
                };
                let no = serde_json::Value::Null;
                let enter = |cx: &mut gpui::AsyncApp, pane: &Entity<KicadBloodPane>| left.update(cx, |p, _| p.group.active.set(pane.entity_id())).unwrap();
                // The copy on show, what is chosen, what is lit, and where one looks.
                let now = |cx: &mut gpui::AsyncApp, pane: &Entity<KicadBloodPane>| pane.update(cx, |p, _| {
                    let sheet = p.sheets.get_mut(&S).unwrap();
                    let names = |doc: &crate::engine::Document, ids: Vec<u64>| { let mut all: Vec<String> = ids.into_iter().map(|id| doc.uuid(id).unwrap()).collect(); all.sort(); all };
                    (p.hierarchy.active_path.clone(), names(&sheet.doc, sheet.tools.ordered()), names(&sheet.doc, sheet.scene.highlighted.iter().copied().collect()), sheet.view.camera())
                }).unwrap();
                let choose = |cx: &mut gpui::AsyncApp, pane: &Entity<KicadBloodPane>, id: u32| pane.update(cx, |p, cx| {
                    let sheet = p.sheets.get_mut(&S).unwrap();
                    let item = sheet.doc.find(&u(id)).unwrap();
                    sheet.point_out(vec![Address::Id(item)], &[]).unwrap();
                    p.sync();
                    cx.notify();
                }).unwrap();
                let on = |ids: &[u32]| ids.iter().map(|n| u(*n)).collect::<Vec<_>>();
                let settle = async |cx: &mut gpui::AsyncApp| cx.background_executor().timer(Duration::from_millis(100)).await;

                // The window takes a while to be drawn: until then the views are fitted to it, and the new pane takes the
                // focus only with that.
                let (began, mut still, mut last) = (Instant::now(), Instant::now(), None);
                while still.elapsed() < Duration::from_millis(500) {
                    assert!(began.elapsed() < Duration::from_secs(15), "the window did not settle");
                    cx.background_executor().timer(Duration::from_millis(10)).await;
                    let focused = window.update(cx, |p, window, cx| right.read(cx).focus.contains_focused(window, cx) && p.group.active.get() == right.entity_id()).unwrap();
                    let views = Some((now(cx, &left).3, now(cx, &right).3));
                    if !focused || views != last {
                        (still, last) = (Instant::now(), views);
                    }
                }
                // The person has chosen something on a sheet in the left pane. The net is in the right one, and so the
                // left one stays, also when the sheet asked for is in both.
                left.update(cx, |p, _| {
                    let child = p.hierarchy.tree.as_ref().unwrap().nodes.iter().find(|n| n.depth > 0).map(|n| (n.file.clone(), n.instance_path.clone())).unwrap();
                    p.activate_schematic_sync(&child.0, Some(&child.1)).unwrap();
                    p.show_active_copy().unwrap();
                }).unwrap();
                enter(cx, &left);
                choose(cx, &left, 21);
                settle(cx).await;
                let was = now(cx, &left);
                assert!(was.0 != "/" && was.1 == on(&[21]), "{was:?}");
                for sheet in ["", "/"] {
                    let before = now(cx, &right).3;
                    let answer = ask(cx, &["/ONLY"], sheet, if sheet == "/" { serde_json::json!([20., 20., 30., 30.]) } else { no.clone() }).await;
                    settle(cx).await;
                    assert_eq!((answer["status"].as_u64(), answer["found"]["nets"][0].as_str()), (Some(0), Some("/ONLY")), "{answer}");
                    assert_eq!(now(cx, &right).2, on(&[102, 103]));
                    assert_eq!(now(cx, &right).3 != before, sheet == "/");
                    assert_eq!(now(cx, &left), was);
                }
                // Both have this one: the pane one is in takes it, and what the host had selected in the other goes.
                assert_eq!(ask(cx, &["GND"], "", no.clone()).await["status"], 0);
                settle(cx).await;
                assert_eq!((now(cx, &left).2, now(cx, &right).2), (on(&[4, 5]), vec![]));
                // A clear in the other pane takes the host's selection away, but not a person's.
                enter(cx, &right);
                assert_eq!(ask(cx, &[], "", no.clone()).await["status"], 0);
                settle(cx).await;
                assert_eq!((now(cx, &left).1, now(cx, &left).2), (vec![], vec![]));
                enter(cx, &left);
                assert_eq!(ask(cx, &["GND"], "", no.clone()).await["status"], 0);
                choose(cx, &left, 2);
                enter(cx, &right);
                assert_eq!(ask(cx, &[], "", no.clone()).await["status"], 0);
                settle(cx).await;
                assert_eq!(now(cx, &left).1, on(&[2]));
                // Nobody has it: the first pane says so.
                enter(cx, &left);
                let answer = ask(cx, &["NOPE"], "", no.clone()).await;
                assert_eq!((answer["status"].as_u64(), answer["not_found"]["nets"][0].as_str()), (Some(0), Some("NOPE")), "{answer}");
                // So the names of its nets have to be looked up again.
                let edit = |cx: &mut gpui::AsyncApp| left.update(cx, |p, cx| {
                    let label = p.sheets.get_mut(&S).unwrap().doc.find(&u(3)).unwrap();
                    p.apply(&[Edit::Move { ids: vec![label], delta: [1.27, 0.] }]).unwrap();
                    p.sync();
                    cx.notify();
                }).unwrap();
                // What a person chooses while the first pane is searched stays, in the pane that has the net and, when
                // none has it, in the first one.
                for (net, pane, id) in [("/ONLY", &right, 104), ("NOPE", &left, 2)] {
                    choose(cx, &left, 4);
                    choose(cx, &right, 102);
                    settle(cx).await;
                    edit(cx);
                    let answer = ask(cx, &[net], "", no.clone());
                    while left.update(cx, |p, _| !p.navigator_waits()).unwrap() {
                        cx.background_executor().timer(Duration::from_millis(1)).await;
                    }
                    choose(cx, pane, id);
                    let answer = answer.await;
                    settle(cx).await;
                    assert_eq!((answer["status"].as_u64(), answer["error"].as_str()), (Some(9), Some("Something else was selected meanwhile")), "{net}");
                    assert_eq!((now(cx, pane).1, now(cx, pane).2), (on(&[id]), vec![]), "{net}");
                }
                // The same for a net that a person has stand out, with nothing chosen.
                let light = |cx: &mut gpui::AsyncApp, pane: &Entity<KicadBloodPane>, net: &str| pane.update(cx, |p, cx| {
                    p.sheets.get_mut(&S).unwrap().highlight(Some(net)).unwrap();
                    p.sync();
                    cx.notify();
                }).unwrap();
                // Until the names are known that it waits for.
                let named = async |cx: &mut gpui::AsyncApp, pane: &Entity<KicadBloodPane>| {
                    let began = Instant::now();
                    while pane.update(cx, |p, _| p.sheets[&S].lit_later.is_some()).unwrap() {
                        assert!(began.elapsed() < Duration::from_secs(10), "the names are not known");
                        cx.background_executor().timer(Duration::from_millis(10)).await;
                    }
                };
                for (net, pane, lit, ids) in [("/ONLY", &right, "GND", [104, 105]), ("NOPE", &left, "/SIG", [2, 3])] {
                    choose(cx, &left, 4);
                    choose(cx, &right, 102);
                    settle(cx).await;
                    edit(cx);
                    let answer = ask(cx, &[net], "", no.clone());
                    while left.update(cx, |p, _| !p.navigator_waits()).unwrap() {
                        cx.background_executor().timer(Duration::from_millis(1)).await;
                    }
                    light(cx, pane, lit);
                    let answer = answer.await;
                    settle(cx).await;
                    assert_eq!((answer["status"].as_u64(), answer["error"].as_str()), (Some(9), Some("Something else was selected meanwhile")), "{net}");
                    named(cx, pane).await;
                    assert_eq!(now(cx, pane).2, on(&ids), "{net}");
                }
                // It stays after a clear in the other pane too, and without it what the host selected goes.
                for lit in [true, false] {
                    enter(cx, &left);
                    assert_eq!(ask(cx, &["GND"], "", no.clone()).await["status"], 0);
                    settle(cx).await;
                    assert_eq!(now(cx, &left).2, on(&[4, 5]));
                    if lit {
                        light(cx, &left, "/SIG");
                    }
                    enter(cx, &right);
                    assert_eq!(ask(cx, &[], "", no.clone()).await["status"], 0);
                    settle(cx).await;
                    named(cx, &left).await;
                    assert_eq!(now(cx, &left).2, if lit { on(&[2, 3]) } else { vec![] });
                }
                // One that still waits for the names does not come after what a host selects later.
                enter(cx, &left);
                edit(cx);
                light(cx, &left, "/SIG");
                assert!(left.update(cx, |p, _| p.sheets[&S].lit_later.is_some()).unwrap());
                assert_eq!(ask(cx, &["GND"], "", no.clone()).await["status"], 0);
                settle(cx).await;
                assert_eq!(now(cx, &left).2, on(&[4, 5]));
                // What the host selected goes from a sheet that is not on show too, with a clear in the other pane and with
                // something else selected in this one. What a person chose there stays.
                let show = |cx: &mut gpui::AsyncApp, inner: bool| left.update(cx, |p, cx| {
                    let to = p.hierarchy.tree.as_ref().unwrap().nodes.iter().find(|n| (n.depth > 0) == inner).map(|n| (n.file.clone(), n.instance_path.clone())).unwrap();
                    p.activate_schematic_sync(&to.0, Some(&to.1)).unwrap();
                    p.show_active_copy().unwrap();
                    p.sync();
                    cx.notify();
                }).unwrap();
                for (clear, own) in [(true, false), (false, false), (true, true)] {
                    enter(cx, &left);
                    show(cx, false);
                    assert_eq!(ask(cx, &["/S/N"], "", no.clone()).await["status"], 0);
                    settle(cx).await;
                    assert_eq!((now(cx, &left).0 != "/", now(cx, &left).2), (true, on(&[21, 22])));
                    if own {
                        choose(cx, &left, 21);
                    }
                    show(cx, false);
                    if clear {
                        enter(cx, &right);
                    }
                    assert_eq!(ask(cx, if clear { &[] } else { &["GND"] }, "", no.clone()).await["status"], 0);
                    settle(cx).await;
                    show(cx, true);
                    assert_eq!((now(cx, &left).1, now(cx, &left).2), (if own { on(&[21]) } else { vec![] }, vec![]), "{clear} {own}");
                }
                // On another copy of the same sheet it is the host's no more, and what a person chooses there is theirs,
                // also when it is the same item.
                for own in [false, true] {
                    enter(cx, &left);
                    show(cx, false);
                    let copies = left.update(cx, |p, _| p.hierarchy.tree.as_ref().unwrap().nodes.iter().filter(|n| n.depth > 0).map(|n| (n.file.clone(), n.instance_path.clone())).collect::<Vec<_>>()).unwrap();
                    let client = left.update(cx, |p, _| p.ipc.in_process_client()).unwrap();
                    let params = serde_json::json!({"kind": 2, "ids": [u(21)], "sheet": copies[0].1});
                    let answer = cx.background_executor().spawn(async move {
                        client.call_with(crate::ipc::IpcCommand::Raw { cmd: "items.select".into(), params }, Default::default(), Duration::from_secs(20)).unwrap()
                    }).await;
                    settle(cx).await;
                    assert_eq!((answer["status"].as_u64(), now(cx, &left).0, now(cx, &left).1), (Some(0), copies[0].1.clone(), on(&[21])), "{answer}");
                    left.update(cx, |p, cx| {
                        p.activate_schematic_sync(&copies[1].0, Some(&copies[1].1)).unwrap();
                        p.show_active_copy().unwrap();
                        p.sync();
                        cx.notify();
                    }).unwrap();
                    settle(cx).await;
                    assert_eq!((now(cx, &left).0, now(cx, &left).1), (copies[1].1.clone(), vec![]));
                    if own {
                        choose(cx, &left, 21);
                    }
                    enter(cx, &right);
                    assert_eq!(ask(cx, &[], "", no.clone()).await["status"], 0);
                    settle(cx).await;
                    assert_eq!(now(cx, &left).1, if own { on(&[21]) } else { vec![] });
                }
                show(cx, false);
                // With a tool in hand it goes when that is done, unless something else was chosen by then.
                let tool = |cx: &mut gpui::AsyncApp, hold: bool| left.update(cx, |p, cx| {
                    let tools = &mut p.sheets.get_mut(&S).unwrap().tools;
                    if hold {
                        tools.set_mode(crate::editors::tools::Mode::ZoomArea);
                        assert!(tools.start_zoom_out([20., 20.]));
                    } else {
                        tools.cancel();
                        tools.set_mode(crate::editors::tools::Mode::Select);
                    }
                    cx.notify();
                }).unwrap();
                for own in [false, true] {
                    enter(cx, &left);
                    assert_eq!(ask(cx, &["GND"], "", no.clone()).await["status"], 0);
                    settle(cx).await;
                    tool(cx, true);
                    assert!(left.update(cx, |p, _| p.at_work(S)).unwrap());
                    enter(cx, &right);
                    assert_eq!(ask(cx, &[], "", no.clone()).await["status"], 0);
                    settle(cx).await;
                    assert_eq!(now(cx, &left).2, on(&[4, 5]));
                    if own {
                        light(cx, &left, "/SIG");
                    }
                    tool(cx, false);
                    settle(cx).await;
                    named(cx, &left).await;
                    assert_eq!(now(cx, &left).2, if own { on(&[2, 3]) } else { vec![] });
                }
                left.update(cx, |p, _| p.sheets.get_mut(&S).unwrap().highlight(None)).unwrap().unwrap();
                // What still waits in one pane ends with a clear in the other.
                edit(cx);
                let first = ask(cx, &["/S/N"], "", no.clone());
                while left.update(cx, |p, _| !p.navigator_waits()).unwrap() {
                    cx.background_executor().timer(Duration::from_millis(1)).await;
                }
                enter(cx, &right);
                let second = ask(cx, &[], "", no.clone()).await;
                let first = first.await;
                assert_eq!((first["status"].as_u64(), second["status"].as_u64()), (Some(9), Some(0)), "{first} {second}");
                cx.background_executor().timer(Duration::from_millis(400)).await;
                assert_eq!(now(cx, &left).2, Vec::<String>::new());
                // With a third pane: the net goes to that one, what the host had selected goes, and a person's choice stays.
                window.update(cx, |p, window, cx| p.show_beside(tabs::Beside::File(file("third"), None), false, window, cx)).unwrap().unwrap();
                let third = left.update(cx, |p, _| p.other_panes().into_iter().find(|o| o.entity_id() != right.entity_id()).unwrap()).unwrap();
                opened(cx, &third).await;
                let began = Instant::now();
                while !window.update(cx, |p, window, cx| third.read(cx).focus.contains_focused(window, cx) && p.group.active.get() == third.entity_id()).unwrap() {
                    assert!(began.elapsed() < Duration::from_secs(15), "the third pane has no focus");
                    cx.background_executor().timer(Duration::from_millis(10)).await;
                }
                choose(cx, &right, 102);
                enter(cx, &left);
                for (net, lit) in [("GND", [on(&[4, 5]), vec![]]), ("/LAST", [vec![], on(&[202, 203])]), ("NOPE", [vec![], vec![]])] {
                    let answer = ask(cx, &[net], "", no.clone()).await;
                    settle(cx).await;
                    assert_eq!((answer["status"].as_u64(), answer["found"]["nets"][0].is_string()), (Some(0), net != "NOPE"), "{answer}");
                    assert_eq!([now(cx, &left).2, now(cx, &third).2], lit, "{net}");
                    assert_eq!((now(cx, &right).1, now(cx, &right).2), (on(&[102]), vec![]), "{net}");
                }
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// With only the plan of a board shown a host changes nothing a person has selected on it, and what it selected
    /// itself before goes.
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn a_host_leaves_the_board_under_a_plan() {
        let tmp = tempfile::tempdir().unwrap();
        let board = tmp.path().canonicalize().unwrap().join("keep.kicad_pcb");
        let u = |n: u32| format!("7c000000-0000-4000-8000-{n:012}");
        let part = |n: u32, x: f64| format!(r#"(footprint "x:R" (layer "F.Cu") (uuid "{}") (at {x} 20) (property "Reference" "R{n}" (at 0 -2 0) (layer "F.SilkS") (uuid "{}") (effects (font (size 1 1) (thickness 0.15)))) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "SIG") (uuid "{}")))"#, u(n), u(n + 10), u(n + 20));
        std::fs::write(&board, [r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4")
            (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup) (net 0 "") (net 1 "SIG")"#.to_owned(), part(1, 10.), part(2, 20.), ")".into()].concat()).unwrap();
        std::fs::write(board.with_extension("kicad_plan"), crate::plan::tests::SAMPLE).unwrap();
        std::fs::write(board.with_extension("kicad_pro"), "{}").unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(board), socket: None, timings: false }, window, cx))
            }).unwrap();
            cx.spawn(async move |cx| {
                const P: EditorMode = EditorMode::Pcb;
                let pane = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                let began = Instant::now();
                while !pane.update(cx, |p, _| p.sheets.contains_key(&P)).unwrap() {
                    assert!(began.elapsed() < Duration::from_secs(8), "not opened");
                    cx.background_executor().timer(Duration::from_millis(10)).await;
                }
                let ask = async |cx: &mut gpui::AsyncApp, names: &[&str]| {
                    let client = pane.update(cx, |p, _| p.ipc.in_process_client()).unwrap();
                    let params = serde_json::json!({"kind": 1, "references": names});
                    let answer = cx.background_executor().spawn(async move {
                        client.call_with(crate::ipc::IpcCommand::Raw { cmd: "items.select".into(), params }, Default::default(), Duration::from_secs(20)).unwrap()
                    }).await;
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    assert_eq!((answer["status"].as_u64(), answer["found"]["references"].as_array().map_or(0, |f| f.len())), (Some(0), names.len()), "{answer}");
                };
                let chosen = |cx: &mut gpui::AsyncApp| pane.update(cx, |p, _| {
                    let sheet = p.sheets.get_mut(&P).unwrap();
                    sheet.tools.ordered().into_iter().map(|id| sheet.doc.uuid(id).unwrap()).collect::<Vec<_>>()
                }).unwrap();
                let plan = |cx: &mut gpui::AsyncApp, alone: bool| pane.update(cx, |p, cx| {
                    p.plan_action(UiAction::TogglePlanView, cx);
                    p.sync();
                    cx.notify();
                    assert_eq!((p.ui.plan.is_open && p.ui.plan.alone, p.ui.plan.view.is_some()), (alone, true), "{:?} {:?}", p.ui.plan.error, p.message);
                }).unwrap();
                for own in [false, true] {
                    for next in [&[][..], &["R2"][..]] {
                        ask(cx, &["R1"]).await;
                        assert_eq!(chosen(cx), [u(1)]);
                        if own {
                            pane.update(cx, |p, cx| {
                                let sheet = p.sheets.get_mut(&P).unwrap();
                                let item = sheet.doc.find(&u(2)).unwrap();
                                sheet.point_out(vec![Address::Id(item)], &[]).unwrap();
                                p.sync();
                                cx.notify();
                            }).unwrap();
                        }
                        plan(cx, true);
                        ask(cx, next).await;
                        assert_eq!(chosen(cx), if own { vec![u(2)] } else { vec![] }, "{next:?}");
                        // Nor does another request take a person's selection for its own.
                        ask(cx, &[]).await;
                        assert_eq!(chosen(cx), if own { vec![u(2)] } else { vec![] }, "{next:?}");
                        plan(cx, false);
                        assert_eq!(chosen(cx), if own { vec![u(2)] } else { vec![] }, "{next:?}");
                    }
                }
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// The parts on a sheet that has no entries for the project yet keep their references when its file is used again.
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn a_second_copy_of_a_sheet_leaves_the_first_as_it_is() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("top.kicad_sch");
        let u = |n: u32| format!("7d000000-0000-4000-8000-{n:012}");
        let small = "(effects (font (size 1.27 1.27)))";
        let head = |n: u32| format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols)"#, u(n));
        let part = |id: u32, y: f64, own: &str, more: &str| format!(r#"(symbol (lib_id "x:Part") (at 50.8 {y} 0) (unit 1) (uuid "{}") (property "Reference" "{own}" (at 50.8 {y} 0) {small}) (property "Value" "V" (at 50.8 {y} 0) {small}) {more})"#, u(id));
        let inner = format!(r#"(sheet (at 25.4 101.6) (size 25.4 20.32) (stroke (width 0) (type default)) (fill (color 0 0 0 0)) (uuid "{}") (property "Sheetname" "L" (at 25.4 101 0) {small}) (property "Sheetfile" "c.kicad_sch" (at 25.4 123 0) {small}) (instances (project "top" (path "/{}" (page "2")))))"#, u(10), u(1));
        std::fs::write(&root, [head(1), inner, r#"(sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#.into()].concat()).unwrap();
        let old = r#"(instances (project "old" (path "/11111111-0000-4000-8000-000000000001/22222222-0000-4000-8000-000000000002" (reference "U1") (unit 1))))"#;
        std::fs::write(root.with_file_name("c.kicad_sch"), [head(20), part(21, 25.4, "U9", old), part(22, 50.8, "U2", ""), "(embedded_fonts no))".into()].concat()).unwrap();
        std::fs::write(root.with_extension("kicad_pro"), "{}").unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(root), socket: None, timings: false }, window, cx))
            }).unwrap();
            cx.spawn(async move |cx| {
                const S: EditorMode = EditorMode::Schematic;
                let pane = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                let began = Instant::now();
                while !pane.update(cx, |p, _| p.sheets.contains_key(&S) && p.hierarchy.tree.is_some()).unwrap() {
                    assert!(began.elapsed() < Duration::from_secs(8), "not opened");
                    cx.background_executor().timer(Duration::from_millis(10)).await;
                }
                pane.update(cx, |p, cx| {
                    let show = |p: &mut KicadBloodPane, name: &str| {
                        let to = p.hierarchy.tree.as_ref().unwrap().nodes.iter().find(|n| n.name == name || name.is_empty() && n.depth == 0).map(|n| (n.file.clone(), n.instance_path.clone())).unwrap();
                        p.activate_schematic_sync(&to.0, Some(&to.1)).unwrap();
                        p.show_active_copy().unwrap();
                        p.sync();
                    };
                    let names = |p: &mut KicadBloodPane, copy: &str| {
                        show(p, copy);
                        let doc = &mut p.sheets.get_mut(&S).unwrap().doc;
                        [21, 22].map(|n| { let id = doc.find(&u(n)).unwrap(); doc.properties(id).unwrap().into_iter().find(|f| f.0 == "Reference").unwrap().1 })
                    };
                    assert_eq!(names(p, "L"), ["U1", "U2"]);
                    show(p, "");
                    p.apply(&[Edit::Sheet { at: [101.6, 101.6], size: [25.4, 20.32], name: "R".into(), file: "c.kicad_sch".into(), pages: vec!["1".into(), "2".into()] }]).unwrap();
                    assert_eq!(names(p, "L"), ["U1", "U2"], "{:?}", p.message);
                    let right = names(p, "R");
                    assert!(right[0] != right[1] && right.iter().all(|r| r != "U1" && r != "U2"), "{right:?}");
                    cx.notify();
                }).unwrap();
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// The same in KICAD_PROBE_ROOT, a large project: how long the window stands still, for KICAD_PROBE_NET.
    #[test]
    #[ignore = "requires isolated X display, Blood runtime, KICAD_PROBE_ROOT and KICAD_PROBE_NET"]
    fn the_window_goes_on_while_a_host_selects_a_net() {
        let root = PathBuf::from(std::env::var_os("KICAD_PROBE_ROOT").unwrap()).canonicalize().unwrap();
        let net = std::env::var("KICAD_PROBE_NET").unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(root), socket: None, timings: false }, window, cx))
            }).unwrap();
            let stall = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
            let seen = stall.clone();
            cx.spawn(async move |cx| loop {
                let began = Instant::now();
                cx.background_executor().timer(Duration::from_millis(2)).await;
                seen.set(seen.get().max(began.elapsed()));
            }).detach();
            cx.spawn(async move |cx| {
                const S: EditorMode = EditorMode::Schematic;
                let pane = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                while !pane.update(cx, |p, _| p.sheets.contains_key(&S) && p.hierarchy.tree.is_some()).unwrap() {
                    cx.background_executor().timer(Duration::from_millis(10)).await;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
                for round in ["first", "again"] {
                    let client = pane.update(cx, |p, _| p.ipc.in_process_client()).unwrap();
                    let params = serde_json::json!({"kind": 2, "nets": [net], "sheet": "", "zoom": true});
                    stall.set(Duration::ZERO);
                    let began = Instant::now();
                    let answer = cx.background_executor().spawn(async move {
                        client.call_with(crate::ipc::IpcCommand::Raw { cmd: "items.select".into(), params }, Default::default(), Duration::from_secs(40)).unwrap()
                    }).await;
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    let (path, lit) = pane.update(cx, |p, _| (p.hierarchy.active_path.clone(), p.sheets[&S].scene.highlighted.len())).unwrap();
                    println!("HOST {round}: {:?}, longest stall {:?}, {lit} lit on {path}", began.elapsed(), stall.get());
                    assert_eq!(answer["found"]["nets"][0], net.as_str(), "{answer}");
                    assert!(stall.get() < Duration::from_millis(500), "{:?}", stall.get());
                    assert!(lit > 0);
                }
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// The Net row after a lookup that failed: once, and as often as it is tried.
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn a_failed_lookup_is_tried_again() {
        use std::sync::atomic::Ordering::SeqCst;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("top.kicad_sch");
        let u = |n: u32| format!("7b000000-0000-4000-8000-{n:012}");
        std::fs::write(&root, format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols)
            (wire (pts (xy 25.4 50.8) (xy 50.8 50.8)) (stroke (width 0) (type default)) (uuid "{}")) (label "ONE" (at 30.48 50.8 0) (effects (font (size 1.27 1.27))) (uuid "{}"))
            (text "NOTE" (at 101.6 101.6 0) (effects (font (size 1.27 1.27))) (uuid "{}")) (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#, u(1), u(2), u(3), u(4))).unwrap();
        std::fs::write(root.with_extension("kicad_pro"), "{}").unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(root), socket: None, timings: false }, window, cx))
            }).unwrap();
            cx.spawn(async move |cx| {
                const S: EditorMode = EditorMode::Schematic;
                let pane = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                let net = |p: &KicadBloodPane| p.ui.properties.fields.iter().find(|f| f.key == "Net").map(|f| f.value.display(crate::engine::LengthUnit::Mm)).unwrap_or_default();
                let until = async |cx: &mut gpui::AsyncApp, what: &str, ready: &dyn Fn(&KicadBloodPane) -> bool| {
                    let began = Instant::now();
                    while !pane.update(cx, |p, _| ready(p)).unwrap() {
                        assert!(began.elapsed() < Duration::from_secs(8), "{what}: {}", pane.update(cx, |p, _| net(p)).unwrap());
                        cx.background_executor().timer(Duration::from_millis(10)).await;
                    }
                    println!("LOOKUP {what}: {} after {:?}", pane.update(cx, |p, _| net(p)).unwrap(), began.elapsed());
                };
                until(cx, "opened", &|p| p.sheets.contains_key(&S) && p.hierarchy.tree.is_some()).await;
                let edit = |cx: &mut gpui::AsyncApp| pane.update(cx, |p, cx| {
                    let doc = &mut p.sheets.get_mut(&S).unwrap().doc;
                    let text = doc.find(&u(4)).unwrap();
                    p.apply(&[Edit::Move { ids: vec![text], delta: [1.27, 0.] }]).unwrap();
                    p.sync();
                    cx.notify();
                }).unwrap();
                pane.update(cx, |p, cx| {
                    let sheet = p.sheets.get_mut(&S).unwrap();
                    let wire = sheet.doc.find(&u(2)).unwrap();
                    sheet.tools.selection = [wire].into();
                    p.sync();
                    cx.notify();
                }).unwrap();
                until(cx, "chosen", &|p| net(p) == "/ONE").await;
                let fail = crate::engine::NetsReader::fail();
                fail.store(1, SeqCst);
                edit(cx);
                until(cx, "failed once", &|p| net(p) == "/ONE" && fail.load(SeqCst) == 0).await;
                // Edited after it failed twice: that counts anew.
                fail.store(3, SeqCst);
                edit(cx);
                until(cx, "failed twice", &|_| fail.load(SeqCst) == 1).await;
                cx.background_executor().timer(Duration::from_millis(200)).await;
                edit(cx);
                until(cx, "edited between", &|p| net(p) == "/ONE" && fail.load(SeqCst) == 0).await;
                fail.store(1000, SeqCst);
                edit(cx);
                until(cx, "fails always", &|p| net(p).contains("Unknown")).await;
                // It is not tried over and over.
                let left = fail.load(SeqCst);
                cx.background_executor().timer(Duration::from_secs(3)).await;
                assert_eq!((left, fail.load(SeqCst)), (997, 997));
                // Asked for by hand it is, and then given up with the reason. Nothing is left waiting.
                window.update(cx, |p, window, cx| {
                    p.sheets.get_mut(&S).unwrap().view.cursor = Some([38.1, 50.8]);
                    p.run(Command::Highlight, window, cx);
                    assert!(p.awaits_names());
                }).unwrap();
                until(cx, "given up", &|p| !p.awaits_names()).await;
                pane.update(cx, |p, _| {
                    assert_eq!(p.message.as_deref(), Some("The names of the nets cannot be looked up: made to fail"));
                    assert!(p.sheets[&S].scene.highlighted.is_empty());
                }).unwrap();
                assert_eq!(fail.load(SeqCst), 994);
                window.update(cx, |p, window, cx| p.act(UiAction::HighlightNet(Some("/ONE".into())), window, cx)).unwrap();
                until(cx, "not lit", &|p| p.sheets[&S].lit_later.is_none()).await;
                pane.update(cx, |p, _| assert!(p.sheets[&S].scene.highlighted.is_empty() && p.message.as_ref().is_some_and(|m| m.contains("made to fail")))).unwrap();
                fail.store(0, SeqCst);
                edit(cx);
                until(cx, "after the next edit", &|p| net(p) == "/ONE").await;

                // The Net Navigator's list the same: an old one is not gone by.
                let broken = crate::engine::NetsReader::fail_tree();
                let fails = |n: u32| broken.store(n, SeqCst);
                let run = |command: Command, cx: &mut gpui::AsyncApp| window.update(cx, |p, window, cx| p.run(command, window, cx)).unwrap();
                let told = |p: &KicadBloodPane| !p.awaits_names() && p.message.as_deref() == Some("The nets cannot be listed: made to fail");
                fails(1000);
                run(Command::NetNavigator, cx);
                until(cx, "no list", &|p| p.navigator.gave_up()).await;
                pane.update(cx, |p, _| assert_eq!(p.navigator.empty(), "The nets cannot be listed: made to fail")).unwrap();
                fails(0);
                run(Command::FindNet, cx);
                until(cx, "asked again", &|p| !p.awaits_names() && p.navigator.chosen.is_some()).await;
                pane.update(cx, |p, _| p.navigator.typing = false).unwrap();
                fails(2);
                edit(cx);
                until(cx, "failed twice", &|p| broken.load(SeqCst) == 0 && p.net_tree_ready()).await;
                let row = pane.update(cx, |p, _| p.navigator.first_item()).unwrap();
                let click = |same: bool, cx: &mut gpui::AsyncApp| pane.update(cx, |p, cx| {
                    p.message = None;
                    (p.navigator.chosen, p.sheets.get_mut(&S).unwrap().tools.selection) = (None, Default::default());
                    let done = p.click_row(&row, same, cx);
                    cx.notify();
                    done
                }).unwrap();
                // A failure from before an edit does not count for what came after it.
                fails(3);
                edit(cx);
                until(cx, "fails", &|_| broken.load(SeqCst) == 2).await;
                edit(cx);
                until(cx, "edited meanwhile", &|p| broken.load(SeqCst) == 0 && p.net_tree_ready()).await;
                fails(1000);
                edit(cx);
                until(cx, "out of date", &|p| p.navigator.gave_up()).await;
                assert_eq!(broken.load(SeqCst), 997);
                for what in ["click", "find"] {
                    if what == "click" { click(true, cx).unwrap() } else { run(Command::FindNet, cx) }
                    pane.update(cx, |p, _| assert!(what == "find" || p.awaits_names())).unwrap();
                    until(cx, what, &told).await;
                    pane.update(cx, |p, _| assert_eq!(p.navigator.chosen, None, "{what}")).unwrap();
                    let wire = pane.update(cx, |p, _| p.sheets.get_mut(&S).unwrap().doc.find(&u(2)).unwrap()).unwrap();
                    pane.update(cx, |p, cx| { (p.message, p.sheets.get_mut(&S).unwrap().tools.selection) = (None, [wire].into()); cx.notify() }).unwrap();
                }
                assert!(click(false, cx).unwrap_err().contains("Click the row again"));
                fails(0);
                click(true, cx).unwrap();
                until(cx, "the row", &|p| !p.awaits_names() && p.navigator.chosen.as_ref() == Some(&row)).await;
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// KICAD_PROBE_ROOT, a large project, with a colour for its net class: clicks while the wires get their
    /// colours after an edit.
    #[test]
    #[ignore = "requires isolated X display, Blood runtime and KICAD_PROBE_ROOT"]
    fn a_click_does_not_wait_for_the_class_colours() {
        let from = PathBuf::from(std::env::var_os("KICAD_PROBE_ROOT").unwrap()).canonicalize().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        for file in from.parent().unwrap().read_dir().unwrap().flatten().map(|f| f.path()) {
            if file.extension().is_some_and(|e| e == "kicad_sch" || e == "kicad_pro") {
                std::fs::copy(&file, dir.join(file.file_name().unwrap())).unwrap();
            }
        }
        let root = dir.join(from.file_name().unwrap());
        let project = root.with_extension("kicad_pro");
        let mut settings: serde_json::Value = serde_json::from_slice(&std::fs::read(&project).unwrap()).unwrap();
        let classes = settings["net_settings"]["classes"].as_array_mut().unwrap();
        // That of `Default` is not used.
        classes.push(serde_json::json!({ "name": "Pink", "schematic_color": "rgb(255, 0, 255)", "priority": 0 }));
        settings["net_settings"]["netclass_patterns"] = serde_json::json!([{ "netclass": "Pink", "pattern": "*" }]);
        std::fs::remove_file(&project).unwrap();
        std::fs::write(&project, settings.to_string()).unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(root), socket: None, timings: false }, window, cx))
            }).unwrap();
            cx.spawn(async move |cx| {
                const S: EditorMode = EditorMode::Schematic;
                let pane = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                let coloured = |p: &KicadBloodPane| p.sheets.get(&S).is_some_and(|s| !s.doc.classes_stale()) && !p.reading && !p.behind;
                let began = Instant::now();
                while !pane.update(cx, |p, _| p.hierarchy.tree.is_some() && coloured(p)).unwrap() {
                    assert!(began.elapsed() < Duration::from_secs(15), "opened");
                    cx.background_executor().timer(Duration::from_millis(20)).await;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let mut agent = crate::engine::Document::open_shared(&pane.update(cx, |p, _| p.sheets[&S].doc.path().to_owned()).unwrap()).unwrap();
                for round in 0..4 {
                    let at = pane.update(cx, |p, cx| {
                        let sheet = p.sheets.get_mut(&S).unwrap();
                        let ids: Vec<u64> = sheet.doc.scene().unwrap().items().iter().map(|i| i.id).collect();
                        let part = ids.into_iter().find(|id| sheet.doc.kind(*id).is_ok_and(|k| k.0 == "text")).unwrap();
                        p.apply(&[Edit::Move { ids: vec![part], delta: [1.27, 0.] }]).unwrap();
                        p.sync();
                        cx.notify();
                        assert!(p.sheets[&S].doc.classes_stale(), "no class shows");
                        [100., 100.]
                    }).unwrap();
                    // The last time an agent makes an edit too, while the colours are worked out.
                    let by_agent = (round == 3).then(|| {
                        let text = agent.scene().unwrap().items().iter().map(|i| i.id).find(|id| agent.kind(*id).is_ok_and(|k| k.0 == "text")).unwrap();
                        let uuid = agent.uuid(text).unwrap();
                        agent.apply(&Edit::Move { ids: vec![text], delta: [0., 2.54] }).unwrap();
                        let y = agent.properties(text).unwrap().into_iter().find(|f| f.0 == "Y").unwrap().1;
                        (uuid, y)
                    });
                    if by_agent.is_some() { pane.update(cx, |_, cx| cx.notify()).unwrap(); }
                    let (began, mut longest) = (Instant::now(), Duration::ZERO);
                    loop {
                        cx.background_executor().timer(Duration::from_millis(5)).await;
                        let (took, ready) = pane.update(cx, |p, _| {
                            let click = Instant::now();
                            p.sheets.get_mut(&S).unwrap().doc.hit(at, 0.5).unwrap();
                            (click.elapsed(), coloured(p))
                        }).unwrap();
                        longest = longest.max(took);
                        if ready { break }
                        assert!(began.elapsed() < Duration::from_secs(15), "the colours never came");
                    }
                    println!("CLICK {round}: at most {longest:?}, coloured after {:?}", began.elapsed());
                    let pink = pane.update(cx, |p, _| p.sheets[&S].scene.items().iter().filter(|i| i.color >> 8 == 0xff00ff).count()).unwrap();
                    println!("CLICK {round}: {pink} in the colour of the class");
                    assert!(pink > 0);
                    assert!(longest < Duration::from_millis(400), "{longest:?}");
                    if let Some((uuid, y)) = by_agent {
                        pane.update(cx, |p, _| {
                            let sheet = p.sheets.get_mut(&S).unwrap();
                            let id = sheet.doc.find(&uuid).unwrap();
                            assert_eq!(sheet.doc.properties(id).unwrap().into_iter().find(|f| f.0 == "Y").unwrap().1, y);
                            // It is on screen.
                            assert_eq!(sheet.doc.revision(), sheet.shown);
                        }).unwrap();
                    }
                }
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }
}
