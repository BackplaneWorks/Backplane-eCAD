//! Moves of very many items on a board. They are shown where they were dropped at once, and the engine makes them on
//! another thread (`engine::deferred`). What is done meanwhile goes by what is shown where that is enough, as when all
//! of the board is moved again; whatever else needs the document waits for it first.
use super::*;
use crate::engine::Landed;

/// Fewer than these are written in no time.
const MANY: usize = 128;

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
        self.note_moves(done);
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
    /// What the log and the person have to know of them.
    pub(super) fn note_moves(&mut self, done: Vec<(Edit, Result<Vec<u64>, String>)>) {
        let mut said = self.landed.take().unwrap_or(Ok(()));
        let steps = done.iter().filter(|d| d.1.is_ok()).count() as u64;
        self.moved_since.get_or_insert((self.shown, 0)).1 += steps;
        for (edit, made) in done {
            match made {
                Ok(ids) => self.shared.record(HUMAN_ACTOR_ID, op_name(&edit), ids),
                // The first says why, the others only that there was one before.
                Err(why) => said = said.and(Err(why)),
            }
        }
        self.landed = Some(said);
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
    /// Whether moves that are still being made are no longer shown as they will be: something else is selected than what
    /// was dropped, or what stayed out of sight is to be seen.
    pub(super) fn shows_moves_wrong(&self) -> bool {
        let other = |d: &canvas::Dropped| !self.scene.selected.is_empty() && self.scene.selected != d.chosen;
        self.doc.has_pending_commit() && (self.scene.sees_what_was_left() || self.scene.dropped.as_ref().is_some_and(other))
    }
}

impl KicadBloodPane {
    /// Has a move of many items made on another thread, and shows them where they go. False when it has to be made at
    /// once: for what else it changes, or for who else works here.
    pub(super) fn defer_move(&mut self, edits: &[Edit]) -> bool {
        let [edit @ Edit::Move { ids, delta }] = edits else { return false };
        if self.mode() != EditorMode::Pcb || ids.len() <= MANY || *delta == [0.; 2] || self.auto_constraints || !delta.iter().all(|d| d.is_finite()) {
            return false;
        }
        let _span = crate::profiler::scope("edit", "defer_move");
        self.land_moves(false);
        let ring = self.moves_made.0.clone();
        let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) else { return false };
        let (path, revision) = (sheet.doc.path(), sheet.doc.revision());
        // Constraints are solved after a move, and grids of the board move with it.
        if !self.constraint_cache.known_empty(path, revision) || !self.sub_grid_cache.known_empty(path, revision) {
            return false;
        }
        let alone = sheet.others.is_empty() && !sheet.shared.claims().any(|l| l.actor_id != HUMAN_ACTOR_ID);
        // Those have places of their own on the board.
        let plain = sheet.scene.review.is_none() && sheet.scene.plan.is_none() && sheet.shown == revision;
        if !alone || !plain || !sheet.doc.can_defer(ids) {
            return false;
        }
        let moved: IdSet = ids.iter().copied().collect();
        let all = {
            let _span = crate::profiler::scope("edit", "is_all");
            sheet.is_all(&moved)
        };
        if sheet.doc.begin_deferred_move(edit.clone(), &sheet.scene, all.is_some(), move || _ = ring.try_send(())).is_err() {
            return false;
        }
        match all {
            Some(left) => {
                sheet.scene.shift = [sheet.scene.shift[0] + delta[0], sheet.scene.shift[1] + delta[1]];
                sheet.scene.left = left.then(|| sheet.scene.sight());
            }
            None => sheet.scene.drop_at(moved, *delta),
        }
        sheet.scene.carry = None;
        true
    }
    /// Takes in the moves that are made by now, or all of them when it is to `wait`.
    pub(super) fn land_moves(&mut self, wait: bool) {
        let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) else { return };
        let landed = if wait { sheet.doc.flush_pending() } else { sheet.doc.try_poll_pending() };
        if let Some(landed) = landed {
            let taken = sheet.land(landed);
            self.say(taken);
        }
        self.heed_moves();
    }
    /// What the pane itself has to follow of moves that were taken in.
    pub(super) fn heed_moves(&mut self) {
        let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) else { return };
        let Some(said) = sheet.landed.take() else { return };
        if let Some((from, steps)) = sheet.moved_since.take() {
            self.outline_stands(from, steps, &[]);
        }
        let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) else { return };
        // None of them made a constraint or a grid.
        let (path, revision) = (sheet.doc.path(), sheet.doc.revision());
        self.constraint_cache.keep_empty(path, revision);
        self.sub_grid_cache.keep_empty(path, revision);
        self.stale_3d = true;
        self.say(said);
    }
    /// Whether all of the board or what is selected is being moved, and nothing is in hand that asks the engine for more
    /// than that.
    pub(super) fn goes_on_moving(&self) -> bool {
        let Some(sheet) = self.sheets.get(&EditorMode::Pcb).filter(|_| self.mode() == EditorMode::Pcb) else { return false };
        let tools = &sheet.tools;
        sheet.doc.has_pending_commit()
            && (sheet.doc.pending_whole() || sheet.scene.dropped.as_ref().is_some_and(|d| tools.selection.is_empty() || sheet.scene.selected == d.chosen))
            && self.placing.is_none() && self.constraint_pick.is_none() && self.sub_grid_place.is_none()
            && sheet.sketch.is_none() && sheet.construction.is_none() && sheet.axis.is_none() && sheet.queue.is_none()
            && *tools.mode() == Mode::Select && tools.turning().is_none() && !tools.drags() && !tools.holding()
            // Few of them are shown with their connections.
            && (tools.carried().is_none() || tools.selection.len() > canvas::BULK)
    }
    /// Whether a command needs nothing of the document that moves which are still being made would change.
    pub(super) fn leaves_moves(&self, command: Command) -> bool {
        use Command::*;
        match command {
            ZoomIn | ZoomOut | Fit | FitSelection | ZoomCenter | UndoZoom | RedoZoom | GridNext | GridPrevious | Units | ResetOrigin | Palette => true,
            Cancel => self.goes_on_moving(),
            Move => self.goes_on_moving() && self.sheets.get(&EditorMode::Pcb).is_some_and(|s| s.tools.selection.len() > canvas::BULK),
            _ => false,
        }
    }
    /// Listens for the thread that makes moves, from the first of them on, so that the window need not be drawn to see
    /// that they are made.
    pub(super) fn await_moves(&mut self, cx: &mut Context<Self>) {
        if !self.sheets.get(&EditorMode::Pcb).is_some_and(|s| s.doc.has_pending_commit()) {
            return;
        }
        let Some(rung) = self.moves_made.1.take() else { return };
        cx.spawn(async move |this, cx| {
            while rung.recv().await.is_ok() {
                let heard = this.update(cx, |this, cx| {
                    let landed = this.sheets.get(&EditorMode::Pcb).is_some_and(|s| s.doc.has_pending_commit());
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
