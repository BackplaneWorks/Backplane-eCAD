//! What the person does to a board or a sheet. The engine makes it on another thread (`engine::deferred`), and until it is there the
//! canvas shows what the tool showed last, or what is moved where it goes.
//!
//! The window draws, pans and zooms all the while. What needs the document as it will be then waits in `Held`, and is done
//! in its order once the edit is there: a click on what an edit is about to change is a click on what it has become.
use super::*;
use crate::engine::{Act, Done, First, Landed, Until, Work};

/// As long as this an edit is waited for, so that one which is made by then is in the next picture, and nothing has to
/// be shown in its place. It is what is left of a frame at 120 Hz when the window has been drawn. In the tests, which are
/// about what comes out, it is as good as for ever.
pub(super) const PATIENCE: Duration = if cfg!(test) { Duration::from_secs(600) } else { Duration::from_millis(5) };

/// Goes on once it is made, or is not.
type Then = Box<dyn FnOnce(&mut KicadBloodPane, Result<Vec<u64>, String>)>;
/// What is being made, and what it is to be followed by.
pub(super) struct Sent {
    doc: u64,
    mode: EditorMode,
    /// The revision that it was done on.
    from: u64,
    /// What each edit touches, and where.
    reach: Vec<(Vec<u64>, Option<Rect>)>,
    then: Then,
}

/// What the person did while the document was not there for it.
pub(super) enum Input {
    Press(MouseDownEvent, (XY, f64)),
    Point(MouseMoveEvent, (XY, f64)),
    Release(MouseUpEvent, (XY, f64)),
    Run(Command),
    Act(UiAction),
}
impl Input {
    fn is_mouse(&self) -> bool {
        !matches!(self, Self::Run(_) | Self::Act(_))
    }
}

/// Which place among the shapes is shown here, for what is where its shapes are and for what was dropped elsewhere, and
/// which items those are.
pub(super) fn under(scene: &Scene, at: XY) -> impl Iterator<Item = (XY, impl Fn(u64) -> bool)> {
    let (at, went) = (scene.under(at), scene.dropped.as_ref());
    let stays = (at, None);
    let gone = went.map(|d| ([at[0] - d.by[0], at[1] - d.by[1]], Some(d)));
    [stays].into_iter().chain(gone).map(move |(at, of)| {
        (at, move |id| match of {
            Some(d) => d.ids.contains(&id),
            None => went.is_none_or(|d| !d.ids.contains(&id)),
        })
    })
}

/// What the scene shows at a place, the best first: the smallest item, and a pad before its footprint. `last`, which
/// pours are, comes after all else.
pub(super) fn shown_at(scene: &Scene, at: XY, reach: f64, last: &mut dyn FnMut(u64) -> bool) -> Vec<u64> {
    let size = |[x, y, r, b]: Rect| (r - x) * (b - y);
    let mut found: Vec<(bool, f64, u64, Option<u64>)> = vec![];
    for (at, among) in under(scene, at) {
        for (id, places) in scene.places().over([at[0] - reach, at[1] - reach, at[0] + reach, at[1] + reach]).filter(|o| among(o.0)) {
            let (mut hit, mut piece) = (false, None);
            for i in places.filter(|&i| scene.shows(i)) {
                let [x, y, r, b] = scene.boxes()[i];
                let near = x - reach <= at[0] && y - reach <= at[1] && r + reach >= at[0] && b + reach >= at[1];
                if near && super::super::library::distance(&scene.items()[i].shape, at) <= reach {
                    hit = true;
                    piece = piece.or(scene.piece_at(i));
                }
            }
            if hit && id != 0 {
                found.push((last(id), scene.places().around(id).map_or(f64::INFINITY, size), id, piece));
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    found.into_iter().flat_map(|(_, _, id, piece)| piece.into_iter().chain([id])).collect()
}

impl Sheet {
    /// Takes in moves that another thread made, with the scene it has ready.
    pub(super) fn land(&mut self, landed: Landed) -> Result<(), String> {
        let _span = crate::profiler::scope("edit", "land");
        let Landed { done, ready, unrouted } = landed;
        self.landed.extend(done);
        let (Some(ready), Some(unrouted)) = (ready, unrouted) else { return self.refresh() };
        self.scene.put_back();
        self.shown = self.doc.revision();
        // What takes long to give back is given back elsewhere.
        let large = self.scene.items().len() >= canvas::LARGE;
        let was = large.then(|| (self.scene.clone(), std::mem::take(&mut self.unrouted)));
        let moved = self.scene.land(ready);
        self.unrouted = unrouted;
        if let Some(was) = was {
            _ = std::thread::Builder::new().name("old scene".into()).spawn(move || drop(was));
        }
        self.follow_scene(moved)
    }
    /// Whether all that is seen of the board is among these, and if so whether something that is not seen is left.
    /// Teardrops, which are made with the pours, go with them.
    pub(super) fn is_all(&self, ids: &IdSet) -> Option<bool> {
        let places = self.scene.places();
        let mut left = false;
        for id in places.ids().filter(|id| !(*id == 0 || id >> 63 != 0 || ids.contains(id))) {
            if places.of(id).any(|i| self.scene.shows(i)) {
                return None;
            }
            left = true;
        }
        Some(left)
    }
    /// Whether the canvas keeps what was shown last, because an edit is being made that shows in no other way.
    pub(super) fn holds_look(&self) -> bool {
        self.doc.pending_until() == Some(Until::Held)
    }
}

impl KicadBloodPane {
    /// Has edits made, and goes on with what was made of them. `together`: they are one step.
    pub(super) fn make(&mut self, edits: Vec<Edit>, together: bool, then: impl FnOnce(&mut Self, Result<Vec<u64>, String>) + 'static) {
        if edits.is_empty() {
            return then(self, Ok(vec![]));
        }
        let then = match self.send(&edits, together, Box::new(then)) {
            Ok(()) => return,
            Err(then) => then,
        };
        self.land_moves(true);
        let run = |pane: &mut Self| {
            let from = pane.sheet().map(|s| s.doc.revision());
            let made = pane.apply(&edits);
            if let (Ok(_), Ok(from)) = (&made, from) && pane.mode() == EditorMode::Pcb {
                pane.outline_follows(from, &edits);
            }
            then(pane, made);
        };
        if together { crate::engine::steps::together(|| run(self)) } else { run(self) }
    }
    /// The same for the person's last step back, or again.
    pub(super) fn step_back(&mut self, redo: bool) -> Result<(), String> {
        let then = move |pane: &mut Self, done: Result<Vec<u64>, String>| {
            match done {
                Ok(_) => {
                    if let Ok(sheet) = pane.sheet() {
                        sheet.shared.record(HUMAN_ACTOR_ID, if redo { "redo" } else { "undo" }, vec![]);
                    }
                    pane.sync_interactive_offset_after_history();
                }
                Err(why) => pane.say(Err(why)),
            }
        };
        // While a track is drawn, undo takes back its last corner.
        if self.sheet().is_ok_and(|s| s.tools.routing() || s.tools.stepping().is_some()) {
            return self.history(redo);
        }
        // One that other sheets have a part in, or that shows another page, is taken back on all of them.
        if self.mode() == EditorMode::Schematic && !self.is_step_here(redo) {
            return self.history(redo);
        }
        match self.begin(Work { act: Act::Back { redo }, step: None }, Until::Held, vec![], Box::new(then)) {
            Ok(()) => Ok(()),
            Err(_) => self.history(redo),
        }
    }
    /// Gives `then` back when the edits have to be made here: for what they change besides the board, or for what is
    /// shown that they would have to change.
    fn send(&mut self, edits: &[Edit], together: bool, then: Then) -> Result<(), Then> {
        let mode = self.mode();
        if edits.is_empty() || !is_made_apart(mode) {
            return Err(then);
        }
        // New copies of sheets have their parts numbered on those sheets.
        if mode == EditorMode::Schematic && edits.iter().any(|e| self.adds_sheets(e)) {
            return Err(then);
        }
        let _span = crate::profiler::scope("edit", "send");
        self.land_moves(false);
        self.follow_board();
        // What goes wrong here is told where they are made.
        let Ok(numbering) = self.numbering(edits) else { return Err(then) };
        let first = numbering.map(|n| First(std::sync::Arc::new(move |edits| n.fill(edits))));
        let (constraints, grids) = (&self.constraint_cache, &self.sub_grid_cache);
        let Some(sheet) = self.sheets.get_mut(&mode) else { return Err(then) };
        let (path, revision) = (sheet.doc.path(), sheet.doc.revision());
        // Constraints are solved after an edit of what they hold.
        if mode == EditorMode::Pcb && edits.iter().any(solved_after) && !constraints.known_empty(path, revision) {
            return Err(then);
        }
        // What is moved can be shown there, unless grids of the board move with it.
        let until = match edits {
            [Edit::Move { ids, delta }] if *delta != [0.; 2] && delta.iter().all(|d| d.is_finite()) && grids.known_empty(path, revision) && sheet.doc.movable(ids) => {
                let _span = crate::profiler::scope("edit", "is_all");
                let ids: IdSet = ids.iter().copied().collect();
                let all = sheet.is_all(&ids);
                Some((ids, *delta, all))
            }
            _ => None,
        };
        let reach = edits.iter().map(|edit| sheet.reach(edit)).collect();
        let work = match edits {
            // Its other end may be there already.
            [Edit::Route { .. }] => Work { act: Act::Edits { edits: edits.to_vec(), whole: false, new: false, first }, step: Some(self.joins()) },
            // What was turned, flipped or swapped in the hand is put down so in one step.
            [put, then @ ..] if !then.is_empty() && then.iter().all(|e| matches!(e, Edit::Rotate { .. } | Edit::Flip { .. } | Edit::SwapPlaces { .. })) => {
                Work { act: Act::Edits { edits: edits.to_vec(), whole: true, new: new_copies::puts_down(put), first }, step: Some(None) }
            }
            _ => Work { act: Act::Edits { edits: edits.to_vec(), whole: false, new: false, first }, step: together.then_some(None) },
        };
        let shown = match &until {
            Some((_, _, Some(_))) => Until::AllMoved,
            Some(_) => Until::Moved,
            None => Until::Held,
        };
        let joins = match &work.step { Some(Some(j)) => Some(j.clone()), _ => None };
        self.begin(work, shown, reach, then).map_err(|then| {
            if let Some(sheet) = self.sheets.get_mut(&mode) && joins.is_some() {
                sheet.joins = joins;
            }
            then
        })?;
        if let Some((ids, delta, all)) = until
            && let Some(sheet) = self.sheets.get_mut(&mode).filter(|s| s.doc.has_pending_commit())
        {
            match all {
                Some(left) => {
                    sheet.scene.shift = [sheet.scene.shift[0] + delta[0], sheet.scene.shift[1] + delta[1]];
                    sheet.scene.left = left.then(|| sheet.scene.sight());
                }
                None => sheet.scene.drop_at(ids, delta),
            }
            sheet.scene.carry = None;
        }
        Ok(())
    }
    /// Whether an edit may put sheets into the schematic, or have one show another file.
    fn adds_sheets(&mut self, edit: &Edit) -> bool {
        match edit {
            Edit::Paste { text, .. } => text.contains("(sheet"),
            Edit::Duplicate { ids, .. } => self.sheet().is_ok_and(|s| ids.iter().any(|id| s.doc.kind(*id).is_ok_and(|k| matches!(k.0.as_str(), "sheet" | "group")))),
            _ => new_copies::may_add_copies(edit) || matches!(edit, Edit::SheetFromDesignBlock { .. }),
        }
    }
    fn begin(&mut self, work: Work, until: Until, reach: Vec<(Vec<u64>, Option<Rect>)>, then: Then) -> Result<(), Then> {
        let mode = self.mode();
        if !is_made_apart(mode) {
            return Err(then);
        }
        let ring = self.moves_made.0.clone();
        let Some(sheet) = self.sheets.get_mut(&mode) else { return Err(then) };
        // Those have places of their own on the board.
        let plain = sheet.scene.review.is_none() && sheet.scene.plan.is_none() && sheet.shown == sheet.doc.revision();
        if !plain || !sheet.doc.can_begin() || sheet.doc.begin(work, until, &sheet.scene, move || _ = ring.try_send(())).is_err() {
            return Err(then);
        }
        self.sent.push_back(Sent { doc: sheet.doc.handle(), mode, from: sheet.doc.revision(), reach, then });
        let landed = sheet.doc.poll_pending_for(self.patience);
        let taken = landed.map_or(Ok(()), |landed| sheet.land(landed));
        self.say_if_not(taken);
        self.heed_moves();
        Ok(())
    }
    fn say_if_not(&mut self, done: Result<(), String>) {
        if done.is_err() {
            self.say(done);
        }
    }
    fn open_sheets(&self) -> impl Iterator<Item = &Sheet> {
        self.sheets.values().chain(self.parked_schematics.values())
    }
    /// Whether anything is being made.
    pub(super) fn is_making(&self) -> bool {
        self.open_sheets().any(|s| s.doc.has_pending_commit())
    }
    /// Takes in what is made by now, or all of it when it is to `wait`.
    pub(super) fn land_moves(&mut self, wait: bool) {
        let mut taken = Ok(());
        for sheet in self.sheets.values_mut().chain(self.parked_schematics.values_mut()) {
            let landed = if wait { sheet.doc.flush_pending() } else { sheet.doc.try_poll_pending() };
            taken = taken.and(landed.map_or(Ok(()), |landed| sheet.land(landed)));
        }
        self.say_if_not(taken);
        self.heed_moves();
    }
    /// What the pane itself has to follow of what was taken in, and what was to come after it.
    pub(super) fn heed_moves(&mut self) {
        let mut all: Vec<(u64, Vec<Vec<Done>>)> = vec![];
        for sheet in self.sheets.values_mut().chain(self.parked_schematics.values_mut()).filter(|s| !s.landed.is_empty()) {
            all.push((sheet.doc.handle(), std::mem::take(&mut sheet.landed)));
        }
        if all.is_empty() {
            return;
        }
        // That of a document which was closed meanwhile is of no use any more.
        let open: Vec<u64> = self.open_sheets().map(|s| s.doc.handle()).collect();
        self.sent.retain(|s| open.contains(&s.doc));
        for (doc, done) in all {
            let (mut sent, mut rest) = (vec![], std::collections::VecDeque::new());
            for s in self.sent.drain(..) {
                if s.doc == doc && sent.len() < done.len() { sent.push(s) } else { rest.push_back(s) }
            }
            self.sent = rest;
            let Some((from, mode)) = sent.first().map(|s| (s.from, s.mode)) else { continue };
            if mode == EditorMode::Pcb {
                self.stale_3d = true;
                if !done.iter().flatten().any(|d| d.0.is_none()) {
                    let edits: Vec<Edit> = done.iter().flatten().filter(|d| d.1.is_ok()).filter_map(|d| d.0.clone()).collect();
                    self.outline_follows(from, &edits);
                }
            }
            self.follow_layers(mode);
            for (Sent { reach, then, .. }, done) in sent.into_iter().zip(done) {
                let made = self.note_done(mode, done, reach);
                then(self, made);
            }
        }
        if std::mem::take(&mut self.serve_later) {
            self.ipc.wake();
        }
    }
    /// What the log and the tools have to know of what was made. Gives all items that were, or why some were not.
    pub(super) fn note_done(&mut self, mode: EditorMode, done: Vec<Done>, reach: Vec<(Vec<u64>, Option<Rect>)>) -> Result<Vec<u64>, String> {
        let mut all = vec![];
        let mut reach = reach.into_iter();
        for (edit, made) in done {
            let (made, (ids, area)) = (made?, reach.next().unwrap_or_default());
            if let Some(edit) = edit {
                self.note_edit(mode, &edit, &made, &ids, area);
            }
            all.extend(made);
        }
        Ok(all)
    }
    /// The outline holds after edits that leave its parts what they are.
    fn outline_follows(&mut self, from: u64, edits: &[Edit]) {
        if edits.iter().all(keeps_outline) {
            let sides: Vec<u64> = edits.iter().filter(|e| !matches!(e, Edit::Move { .. })).flat_map(|e| shared::touches(e).0).collect();
            self.outline_stands(from, edits.len() as u64, &sides);
        }
    }

    // Input that comes meanwhile

    /// Whether the document is not there yet for what comes now. The mouse goes on with what is being moved, as that is
    /// shown where it will be. Commands are about the board itself.
    fn is_waited_for(&self, mouse: bool) -> bool {
        self.sheets.get(&self.mode()).is_some_and(|s| s.doc.has_pending_commit()) && !(mouse && self.goes_on_moving())
    }
    /// Keeps it until the document is there, if that or something before it has to wait. False when it can be done now.
    pub(super) fn holds(&mut self, input: impl FnOnce((XY, f64)) -> Input) -> bool {
        if self.replaying {
            return false;
        }
        self.land_moves(false);
        let camera = self.sheet().map_or(([0.; 2], 1.), |s| s.view.camera());
        let input = input(camera);
        if self.held.is_empty() && !self.is_waited_for(input.is_mouse()) {
            return false;
        }
        // Only where the pointer got to counts while nothing is pressed.
        if let (Input::Point(now, _), Some(Input::Point(last, _))) = (&input, self.held.back())
            && now.pressed_button == last.pressed_button && now.pressed_button.is_none()
        {
            self.held.pop_back();
        }
        self.held.push_back(input);
        true
    }
    /// Whether some of what was held can be done now.
    pub(super) fn is_releasing(&self) -> bool {
        self.held.front().is_some_and(|i| !self.is_waited_for(i.is_mouse()))
    }
    /// Does what was held, as long as nothing has to be waited for again.
    pub(super) fn release_held(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while self.is_releasing() {
            let Some(input) = self.held.pop_front() else { return };
            self.replaying = true;
            // It was meant for a place on the board, wherever that is on the screen now.
            let mut place = |camera, at: &mut gpui::Point<Pixels>| {
                if let Ok(sheet) = self.sheet() {
                    *at = sheet.view.as_seen_from(camera, *at);
                }
            };
            match input {
                Input::Press(mut e, camera) => {
                    place(camera, &mut e.position);
                    self.mouse_down(&e, window, cx);
                }
                Input::Point(mut e, camera) => {
                    place(camera, &mut e.position);
                    self.mouse_move(&e, window, cx);
                }
                Input::Release(mut e, camera) => {
                    place(camera, &mut e.position);
                    self.mouse_up(&e, window, cx);
                }
                Input::Run(command) => self.run(command, window, cx),
                Input::Act(action) => self.act(action, window, cx),
            }
            self.replaying = false;
        }
    }
    /// Whether all of the board or what is selected is being moved, and nothing is in hand that asks the engine for more
    /// than that.
    pub(super) fn goes_on_moving(&self) -> bool {
        let Some(sheet) = self.sheets.get(&EditorMode::Pcb).filter(|_| self.mode() == EditorMode::Pcb) else { return false };
        let tools = &sheet.tools;
        sheet.doc.has_pending_commit()
            && !sheet.holds_look()
            && (sheet.doc.pending_whole() || sheet.scene.dropped.as_ref().is_some_and(|d| tools.selection.is_empty() || sheet.scene.selected == d.chosen))
            && self.placing.is_none() && self.constraint_pick.is_none() && self.sub_grid_place.is_none()
            && sheet.sketch.is_none() && sheet.construction.is_none() && sheet.axis.is_none() && sheet.queue.is_none()
            && *tools.mode() == Mode::Select && tools.turning().is_none() && !tools.drags() && !tools.holding()
            // Few of them are shown with their connections.
            && (tools.carried().is_none() || tools.selection.len() > canvas::BULK)
    }
    /// Whether a command needs nothing of the document that what is still being made would change.
    pub(super) fn leaves_moves(&self, command: Command) -> bool {
        use Command::*;
        match command {
            ZoomIn | ZoomOut | Fit | FitSelection | ZoomCenter | UndoZoom | RedoZoom | GridNext | GridPrevious | Units | ResetOrigin | Palette => true,
            Cancel => self.goes_on_moving(),
            Move => self.goes_on_moving() && self.sheets.get(&EditorMode::Pcb).is_some_and(|s| s.tools.selection.len() > canvas::BULK),
            _ => false,
        }
    }
    /// Listens for the thread that makes edits, from the first of them on, so that the window need not be drawn to see
    /// that they are made.
    pub(super) fn await_moves(&mut self, cx: &mut Context<Self>) {
        if !self.is_making() {
            return;
        }
        let Some(rung) = self.moves_made.1.take() else { return };
        cx.spawn(async move |this, cx| {
            while rung.recv().await.is_ok() {
                let heard = this.update(cx, |this, cx| {
                    let landed = this.is_making();
                    this.sync();
                    if landed {
                        this.update_3d(cx);
                        this.expire_later(cx);
                        cx.notify();
                    }
                });
                if heard.is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}
/// Documents whose edits a twin of them can make.
fn is_made_apart(mode: EditorMode) -> bool {
    matches!(mode, EditorMode::Pcb | EditorMode::Schematic)
}
/// Whether constraints are solved after such an edit.
pub(super) fn solved_after(edit: &Edit) -> bool {
    use Edit::*;
    matches!(edit, Move { .. } | Drag { .. } | DragFree { .. } | Rotate { .. } | Flip { .. } | Mirrored { .. } | MirroredAbout { .. } | Redraw { .. } | SetProperty { .. })
}
