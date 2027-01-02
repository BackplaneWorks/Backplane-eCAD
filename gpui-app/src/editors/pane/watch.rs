//! Files that someone else changes while they are open here, handled as an embedded KiCad does: a
//! document without unsaved changes is read again in place, and otherwise the person is asked.
use super::*;
use crate::engine::Stamp;

/// How often the files are looked at. KiCad does it four times as often, and an idle window wakes for it.
const EVERY: Duration = Duration::from_secs(1);
/// A file that is still being written is left alone until it has been quiet for this long.
const QUIET: Duration = Duration::from_millis(300);
const NO_FRAME: &str = "no frame has that document";

/// KiCad's `ReloadResult`.
const RELOADED: u8 = 1;
const UNCHANGED: u8 = 2;
const CONFLICT: u8 = 3;

/// The window area and the camera of a view, and the layers and classes that are off in it.
type Looks = ((Rect, Option<(XY, f64)>), std::collections::HashSet<i32>, u16);
/// A file read again: for the pane that asked, and for each other one that shows it.
type Again = (Read, Vec<Option<Read>>);

/// With the picture, so that a click never meets what is no longer shown.
fn read_for(doc: Document, looks: Option<Looks>) -> Result<Read, String> {
    let mut read = Sheet::read(doc, None)?;
    if let Some(((frame, camera), hidden, veiled)) = looks {
        (read.1.hidden, read.1.veiled) = (hidden, veiled);
        read.4 = Some(crate::canvas::Prepared::at(&read.1, frame, camera));
    }
    Ok(read)
}
/// Fitted to the whole document, which can be larger when it is read again.
fn shows_all(sheet: &Sheet) -> bool {
    sheet.view.fitted().is_some_and(|area| area == sheet.scene.bounds())
}
fn give_up((read, others): Again) {
    others.into_iter().flatten().chain([read]).for_each(|mut r| r.0.withdraw());
}

/// What to do with a file that was read off the UI thread.
#[derive(Debug, PartialEq)]
enum Arrived {
    /// It is still as it was read.
    Take,
    /// Written again meanwhile, here or elsewhere: what was read is older than that.
    Again,
    /// The same, and there are changes that nobody agreed to lose.
    Conflict,
}
/// `lose`: the person or the host agreed to lose what is unsaved by now.
fn arrived(path: &Path, stamp: Stamp, lose: bool, dirty: impl FnOnce() -> bool) -> Arrived {
    if Stamp::of(path) == Some(stamp) {
        Arrived::Take
    } else if !lose && dirty() {
        Arrived::Conflict
    } else {
        Arrived::Again
    }
}

/// A file as someone else left it.
pub(super) struct Outside {
    stamp: Stamp,
    since: Instant,
    state: State,
}
#[derive(PartialEq)]
enum State {
    /// Still to be dealt with.
    New,
    Reading,
    /// It cannot be read as it is now.
    Broken,
    /// The person is asked.
    Conflict,
}

/// What to do about a file now.
#[derive(Debug, PartialEq)]
enum Next {
    Nothing,
    /// Look again soon.
    Wait,
    Read,
    Ask,
}

impl Outside {
    fn new(stamp: Stamp) -> Self {
        Self { stamp, since: Instant::now(), state: State::New }
    }
    /// `busy`: a tool or a dialog holds on to what is in the document.
    fn next(&mut self, stamp: Stamp, now: Instant, dirty: impl FnOnce() -> bool, busy: impl FnOnce() -> bool) -> Next {
        if self.stamp != stamp {
            *self = Self { stamp, since: now, state: State::New };
        }
        if self.state != State::New {
            return Next::Nothing;
        }
        if now.saturating_duration_since(self.since) < QUIET {
            return Next::Wait;
        }
        if dirty() {
            self.state = State::Conflict;
            return Next::Ask;
        }
        if busy() {
            return Next::Wait;
        }
        self.state = State::Reading;
        Next::Read
    }
}

impl Sheet {
    /// Shows `read`, the same file read again, where this was. Gives what was here before.
    pub(super) fn take_over(&mut self, read: Read) -> Sheet {
        let (camera, fitted, whole) = (self.view.camera(), self.view.fitted(), shows_all(self));
        let chosen: Vec<_> = self.uuids(&self.tools.ordered()).into_iter().flatten().collect();
        let mut old = std::mem::replace(self, Sheet::new(read));
        // With the layer, the grid and the sizes that the person has set.
        if old.tools.busy() {
            old.tools.cancel();
        }
        std::mem::swap(&mut self.tools, &mut old.tools);
        std::mem::swap(&mut self.scene.hidden, &mut old.scene.hidden);
        self.scene.veiled = old.scene.veiled;
        self.grid_overrides = old.grid_overrides;
        (self.view.grid_overrides, self.view.grid_override_mm) = (old.view.grid_overrides, old.view.grid_override_mm);
        (self.view.fast_grid_1, self.view.fast_grid_2) = (old.view.fast_grid_1, old.view.fast_grid_2);
        self.show_unseen();
        (self.tools.start, self.tools.laid, self.tools.figure) = (None, None, None);
        self.tools.selection = chosen.iter().filter_map(|u| self.doc.find(u).ok()).collect();
        // As it is by now, not as it was when the reading began.
        match fitted {
            _ if whole => self.view.fit(self.scene.bounds()),
            Some(area) => self.view.fit(area),
            None => _ = self.view.set_camera(camera.0, camera.1),
        }
        self.stale = true;
        old
    }
}

impl KicadBloodPane {
    pub(super) fn watch_files(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut wait = EVERY;
            loop {
                cx.background_executor().timer(wait).await;
                let Ok(soon) = this.update(cx, |this, cx| {
                    this.tell_of_agents();
                    this.look_at_files(cx)
                }) else { return };
                wait = if soon { QUIET } else { EVERY };
            }
        })
        .detach();
    }

    fn watched(&mut self) -> impl Iterator<Item = (EditorMode, &mut Sheet)> {
        self.sheets.iter_mut().map(|(m, s)| (*m, s)).chain(self.parked_schematics.values_mut().map(|s| (EditorMode::Schematic, s)))
    }

    /// A dialog, a transaction or a job holds on to what is open. Not the catching up with agents' edits
    /// (`reading`): that is for one document, and dropped when another one has taken its place.
    pub(super) fn held(&self) -> bool {
        self.overlaid() || !self.transactions.is_empty() || self.loading.is_some() || self.filling || self.checking
    }
    /// The documents, by the engine's number, that other panes hold on to, there also with a tool.
    pub(super) fn held_elsewhere(&self, cx: &App) -> Vec<u64> {
        let of = |pane: &Self| {
            let held = pane.held();
            let sheets = pane.sheets.values().chain(pane.parked_schematics.values());
            sheets.filter(|s| held || s.tools.busy()).map(|s| s.doc.handle()).collect::<Vec<_>>()
        };
        self.other_panes().iter().flat_map(|p| of(p.read(cx))).collect()
    }

    /// True when there is something to come back to soon.
    fn look_at_files(&mut self, cx: &mut Context<Self>) -> bool {
        let (held, elsewhere) = (self.held(), self.held_elsewhere(cx));
        let (mut had, mut kept) = (std::mem::take(&mut self.outside), HashMap::new());
        let asked = had.values().filter(|o| o.state == State::Conflict).count();
        let (mut soon, mut read, mut ask) = (false, vec![], vec![]);
        let now = Instant::now();
        for (_, sheet) in self.watched() {
            if !sheet.doc.know_touched_soon() {
                soon = true;
                // Not as if it had been dealt with.
                if let Some(file) = had.remove(sheet.doc.path()) { kept.insert(sheet.doc.path().to_owned(), file); }
                continue;
            }
            let Some(stamp) = sheet.doc.outside() else { continue };
            let path = sheet.doc.path().to_owned();
            let mut file = had.remove(&path).unwrap_or_else(|| Outside::new(stamp));
            let there = elsewhere.contains(&sheet.doc.handle());
            let busy = || held || there || sheet.tools.busy();
            match file.next(stamp, now, || sheet.doc.unsaved_now(), busy) {
                Next::Nothing => {}
                Next::Wait => soon = true,
                Next::Read => read.push((path.clone(), stamp)),
                Next::Ask => ask.push(path.clone()),
            }
            kept.insert(path, file);
        }
        let mut libraries = vec![];
        for library in self.open_libraries() {
            let editor = library.read(cx);
            let Some(stamp) = editor.doc.outside() else { continue };
            let path = editor.doc.origin_path().to_path_buf();
            let mut file = had.remove(&path).unwrap_or_else(|| Outside::new(stamp));
            match file.next(stamp, now, || editor.dirty(), || held || editor.busy()) {
                Next::Nothing => {}
                Next::Wait => soon = true,
                Next::Read => libraries.push((library.clone(), stamp)),
                Next::Ask => ask.push(path.clone()),
            }
            kept.insert(path, file);
        }
        self.outside = kept;
        for path in &ask {
            if let Some(frame) = self.frame_at(path, cx) {
                self.events.file(&frame, true, &path.display().to_string());
            }
        }
        for (path, stamp) in read {
            self.read_again(path, stamp, false, None, cx);
        }
        for (library, stamp) in libraries {
            self.read_library(library, stamp, false, None, cx);
        }
        // Saving, or another pane, may have settled one.
        if !ask.is_empty() || asked != self.outside.values().filter(|o| o.state == State::Conflict).count() {
            cx.notify();
        }
        soon
    }

    /// Shows an open file as it is on the disk. The person agreed to lose what is unsaved in it.
    pub(super) fn read_back(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(stamp) = Stamp::of(&path) else { return self.message = Some(format!("{} cannot be read", path.display())) };
        self.outside.insert(path.clone(), Outside { stamp, since: Instant::now(), state: State::Reading });
        self.read_again(path, stamp, true, None, cx);
    }
    /// Reads the file off the UI thread and shows it in place of what is open. `lose`: also when that has
    /// unsaved changes, and in every pane, but not what was done since this was asked for. `asked` is the
    /// host that wants it, whatever tool is in use by then.
    fn read_again(&mut self, path: PathBuf, stamp: Stamp, lose: bool, asked: Option<IpcEnvelope>, cx: &mut Context<Self>) {
        // What the person agreed to lose.
        let mut newer = false;
        let work = self.watched().find(|(_, s)| s.doc.path() == path).map(|(_, s)| {
            let _ = s.catch_up();
            newer = s.doc.superseded();
            (s.doc.handle(), s.doc.mark(), s.tools.doing())
        });
        let of = |s: &Sheet| Some(((s.view.frame()?, (!shows_all(s)).then(|| s.view.camera())), s.scene.hidden.clone(), s.scene.veiled));
        let looks = self.watched().find(|(_, s)| s.doc.path() == path).and_then(|(_, s)| of(s));
        let (peers, theirs): (Vec<_>, Vec<_>) = self.other_panes().into_iter().filter_map(|p| {
            let pane = p.read(cx);
            let mut sheets = pane.sheets.values().chain(pane.parked_schematics.values());
            let looks = of(sheets.find(|s| s.doc.path() == path && work.as_ref().is_some_and(|w| w.0 == s.doc.handle()))?);
            Some((p, looks))
        }).unzip();
        let file = path.clone();
        let task = cx.background_executor().spawn(async move {
            // Touched, or written again as it was.
            if !lose && std::fs::read_to_string(&file).is_ok_and(|disk| crate::engine::text_of(&file).is_ok_and(|here| here == disk)) {
                return Ok(None);
            }
            // Nobody else finds it before it is taken, as this can still be refused.
            let doc = if newer && !lose { Document::join(&file) } else { Document::open(&file) }?;
            #[cfg(test)]
            watch_window::after_open(&file);
            let read = read_for(doc, looks)?;
            // One that fails here is tried again by its pane, which then tells why.
            let others = theirs.into_iter().map(|looks| read_for(read.0.beside().ok()?, looks).ok()).collect();
            Ok(Some((read, others)))
        });
        cx.spawn(async move |this, cx| {
            let read = task.await;
            let _ = this.update(cx, |this, cx| {
                // What an agent does from here on is done in the new document, not lost with this one.
                let _turn = crate::engine::person_turn();
                // Not one that was opened since, nor what another pane has read meanwhile.
                let Some((_, sheet)) = this.watched().find(|(_, s)| s.doc.path() == path && work.as_ref().is_some_and(|w| w.0 == s.doc.handle())) else {
                    if let Ok(Some(read)) = read { give_up(read) }
                    this.settle(&path, stamp);
                    // The watcher was faster, as when a host writes the file and asks at once.
                    let dirty = this.watched().find(|(_, s)| s.doc.path() == path).map(|(_, s)| s.doc.unsaved_now());
                    return this.reload_anew(asked, path, dirty, cx);
                };
                let agreed = lose;
                let lose = lose && !sheet.doc.behind().unwrap_or(true) && work == Some((sheet.doc.handle(), sheet.doc.mark(), sheet.tools.doing()));
                let now = arrived(&path, stamp, lose, || sheet.doc.unsaved_now());
                let kept = format!("{} was changed meanwhile, so it is not read from the disk. Do it once more to lose that too", path.display());
                if now != Arrived::Take {
                    if let Ok(Some(read)) = read { give_up(read) }
                    this.settle(&path, stamp);
                    if agreed && asked.is_none() {
                        this.message = Some(kept);
                        cx.notify();
                    }
                    return this.reload_anew(asked, path, Some(now == Arrived::Conflict), cx);
                }
                // A host may end what was being done when it asked, not what was done since.
                let over = asked.is_some() && work.is_some_and(|w| w.2 == sheet.tools.doing());
                let result = this.came_back(path.clone(), stamp, lose, over, read, peers, cx);
                if agreed && asked.is_none() && result == Ok(CONFLICT) {
                    this.message = Some(kept);
                    cx.notify();
                }
                if let Some(asked) = asked { this.answer_reload(asked, &path, result, cx) }
            });
        })
        .detach();
    }

    /// What was read is not taken. `asked` is answered by how the file and the document are now; without
    /// it the next look at the files does. `conflict`: changed since it was asked for, so nobody agreed to
    /// lose that. `None` when it is closed.
    fn reload_anew(&mut self, asked: Option<IpcEnvelope>, path: PathBuf, conflict: Option<bool>, cx: &mut Context<Self>) {
        let Some(asked) = asked else { return };
        match conflict {
            Some(true) => self.answer_reload(asked, &path, Ok(CONFLICT), cx),
            Some(false) => self.reload_for(asked, Some(path), None, cx),
            None => self.answer_reload(asked, &path, Err((3, NO_FRAME.into())), cx),
        }
    }

    /// Done with the file as it was at `stamp`; a later version is still to be dealt with.
    fn settle(&mut self, path: &Path, stamp: Stamp) {
        if self.outside.get(path).is_some_and(|o| o.stamp == stamp) { self.outside.remove(path); }
    }

    fn unreadable(&mut self, path: &Path, why: String, cx: &mut Context<Self>) -> (u8, String) {
        if let Some(file) = self.outside.get_mut(path) { file.state = State::Broken }
        self.message = Some(format!("{} was changed by another program and cannot be read: {why}", path.display()));
        cx.notify();
        (9, why)
    }

    /// The same for a symbol library or a footprint, of which every pane has its own copy.
    fn read_library(&mut self, library: Entity<LibraryEditor>, stamp: Stamp, lose: bool, asked: Option<IpcEnvelope>, cx: &mut Context<Self>) {
        let work = library.read(cx).work();
        let doc = &library.read(cx).doc;
        // With changes here the file is wanted also when it is as it was.
        let (path, displayed, held) = (
            doc.origin_path().to_path_buf(),
            doc.path.clone(),
            (!lose).then(|| doc.held()),
        );
        let file = path.clone();
        let task = cx.background_executor().spawn(async move { LibDoc::reread(&file, held) });
        cx.spawn(async move |this, cx| {
            let read = task.await;
            let _ = this.update(cx, |this, cx| {
                // Closed, or saved/renamed to another path meanwhile.
                if !this.open_libraries().any(|l| {
                    *l == library
                        && l.read(cx).doc.origin_path() == path
                        && l.read(cx).doc.path == displayed
                }) {
                    this.settle(&path, stamp);
                    asked.into_iter().for_each(|a| a.reply_ok(json!({"status": 3, "error": NO_FRAME})));
                    return;
                }
                let lose = lose && work == library.read(cx).work();
                let now = arrived(&path, stamp, lose, || library.read(cx).dirty());
                if now != Arrived::Take {
                    this.settle(&path, stamp);
                    return this.reload_anew(asked, path, Some(now == Arrived::Conflict), cx);
                }
                let result = this.library_back(&library, &path, stamp, lose, read, cx);
                if let Some(asked) = asked { this.answer_reload(asked, &path, result, cx) }
            });
        })
        .detach();
    }

    fn library_back(&mut self, library: &Entity<LibraryEditor>, path: &Path, stamp: Stamp, lose: bool, read: Result<Option<LibDoc>, String>, cx: &mut Context<Self>) -> Result<u8, (u8, String)> {
        let editor = library.read(cx);
        let dirty = !lose && editor.dirty();
        let busy = self.held() || !lose && editor.busy();
        let fresh = match read {
            Ok(Some(fresh)) => fresh,
            Ok(None) => {
                library.update(cx, |l, _| if l.doc.outside() == Some(stamp) { l.doc.know(stamp) });
                self.settle(path, stamp);
                return Ok(if dirty { CONFLICT } else { UNCHANGED });
            }
            Err(e) => return Err(self.unreadable(path, e, cx)),
        };
        // The person went on meanwhile. The next look decides anew.
        self.settle(path, stamp);
        // A later read has been faster.
        if !lose && !dirty && library.read(cx).doc.outside().is_none() {
            return Ok(UNCHANGED);
        }
        if dirty || busy {
            return if dirty { Ok(CONFLICT) } else { Err((7, actions::OCCUPIED.into())) };
        }
        library.update(cx, |l, cx| l.take(fresh, cx));
        self.message = None;
        self.title(cx);
        cx.notify();
        if let Some(frame) = self.frame_at(path, cx) {
            self.events.file(&frame, false, &path.display().to_string());
        }
        Ok(RELOADED)
    }

    /// What came of it, as KiCad's `ReloadResult`, or the status and why not. `over`: whatever tool is in use.
    fn came_back(&mut self, path: PathBuf, stamp: Stamp, lose: bool, over: bool, read: Result<Option<Again>, String>, peers: Vec<Entity<Self>>, cx: &mut Context<Self>) -> Result<u8, (u8, String)> {
        let (held, elsewhere) = (self.held(), self.held_elsewhere(cx));
        let Some((mode, sheet)) = self.watched().find(|(_, s)| s.doc.path() == path) else { return Err((3, NO_FRAME.into())) };
        let read = match read {
            Ok(Some(read)) => read,
            Ok(None) => {
                // Changed here since it was compared.
                let dirty = sheet.doc.unsaved_now();
                if sheet.doc.outside() == Some(stamp) && !dirty { sheet.doc.know(stamp) }
                self.settle(&path, stamp);
                return Ok(if dirty { CONFLICT } else { UNCHANGED });
            }
            Err(e) => return Err(self.unreadable(&path, e, cx)),
        };
        // The person or an agent went on meanwhile. The next look decides anew.
        let dirty = !lose && sheet.doc.unsaved_now();
        let busy = held || elsewhere.contains(&sheet.doc.handle()) || sheet.tools.busy() && !lose && !over;
        if dirty || busy {
            give_up(read);
            self.settle(&path, stamp);
            return if dirty { Ok(CONFLICT) } else { Err((7, actions::OCCUPIED.into())) };
        }
        let was = sheet.doc.handle();
        // Something else here has opened the file as it is now, which it then shares with the panes.
        let (read, others) = if sheet.doc.superseded() && read.0.0.superseded() {
            give_up(read);
            match Document::join(&path).and_then(|doc| Sheet::read(doc, None)) {
                Ok(read) => (read, vec![]),
                Err(e) => return Err(self.unreadable(&path, e, cx)),
            }
        } else {
            read
        };
        read.0.publish();
        let old_handle = sheet.doc.handle();
        let mut old = sheet.take_over(read);
        let told = sheet.doc.take_notice();
        old.doc.withdraw();
        // Freeing a large document is slow enough to miss a frame.
        cx.background_executor().spawn(async move { drop(old.doc) }).detach();
        self.settle(&path, stamp);
        // What was repaired in the newer file and has to be looked at.
        let done = self.reworked.take_if(|r| r.0 == path).map(|r| r.1);
        self.message = match (told, done) {
            (Some(told), Some(done)) => Some(format!("{done}. {told}")),
            (told, done) => told.or(done),
        };
        self.reread(mode, &path, old_handle, cx);
        if let Some(frame) = self.frame_at(&path, cx) {
            self.events.file(&frame, false, &path.display().to_string());
        }
        let mut ready: Vec<_> = peers.into_iter().zip(others).collect();
        let peers = self.other_panes();
        // Not before the other panes have it too.
        let turn = crate::engine::person_turn();
        cx.defer(move |cx| {
            let _turn = turn;
            for peer in peers {
                let read = ready.iter().position(|(p, _)| *p == peer).and_then(|i| ready.swap_remove(i).1);
                peer.update(cx, |p, cx| p.follow_reread(&path, was, read, cx));
            }
            // For panes that were closed meanwhile.
            ready.into_iter().filter_map(|(_, read)| read).for_each(|mut r| r.0.withdraw());
        });
        Ok(RELOADED)
    }

    /// `ReloadDocument` and `ResolveConflict`, for the pane that has the file or an editor of the kind.
    /// `Ok({"status": …})` is a refusal by KiCad's `ApiStatusCode`.
    pub(super) fn route_reload(&mut self, request: IpcEnvelope, window: &mut Window, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let refuse = |status: u8, why: &str| json!({"status": status, "error": why});
        let path = params["path"].as_str().filter(|p| !p.is_empty()).map(PathBuf::from);
        let mode = match params["kind"].as_u64() {
            Some(1) => Some(EditorMode::Pcb),
            Some(2) => Some(EditorMode::Schematic),
            Some(3) => Some(EditorMode::Symbol),
            Some(4) => Some(EditorMode::Footprint),
            _ => None,
        };
        let shows = |pane: &Self| match (&path, mode) {
            (Some(path), _) => {
                pane.sheets.values().chain(pane.parked_schematics.values()).any(|s| is_file(s.doc.path(), path))
                    || pane.open_libraries().any(|l| {
                        let doc = &l.read(cx).doc;
                        is_file(doc.origin_path(), path) || is_file(&doc.path, path)
                    })
            }
            (None, Some(mode)) => pane.libraries.contains_key(&mode),
            _ => false,
        };
        let found = match mode {
            Some(mode @ (EditorMode::Pcb | EditorMode::Schematic)) if path.is_none() => self.pane_with(mode, cx),
            _ if shows(self) => Some(None),
            _ => self.other_panes().into_iter().find(|p| shows(p.read(cx))).map(Some),
        };
        match found {
            Some(None) => self.reload_for(request, path, mode, cx),
            Some(Some(peer)) => window.defer(cx, move |_, cx| peer.update(cx, |p, cx| p.reload_for(request, path, mode, cx))),
            None => {
                // The 3D view is there, but cannot do it.
                let other = |pane: &mut Self, cx: &App| pane.frames(cx).iter().any(|f| match &path {
                    Some(path) => is_file(Path::new(&f.document), path),
                    None => Some(u64::from(f.kind)) == params["kind"].as_u64(),
                });
                let there = other(self, cx) || self.other_panes().into_iter().any(|p| p.update(cx, |p, cx| other(p, cx)));
                let answer = if there { refuse(8, "this frame has no document to reload") } else { refuse(3, NO_FRAME) };
                request.reply_ok(answer);
            }
        }
    }

    fn answer_reload(&mut self, request: IpcEnvelope, path: &Path, result: Result<u8, (u8, String)>, cx: &App) {
        request.reply_ok(match result {
            Ok(result) => json!({"status": 0, "result": result, "frame": self.frame_at(path, cx)}),
            Err((status, why)) => json!({"status": status, "error": why}),
        });
    }

    fn reload_for(&mut self, request: IpcEnvelope, path: Option<PathBuf>, mode: Option<EditorMode>, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let how = params["how"].as_str().unwrap_or_default().to_owned();
        let (held, elsewhere) = (self.held(), self.held_elsewhere(cx));
        let shown = path.is_none().then(|| mode.and_then(|m| self.sheets.get(&m)).map(|s| s.doc.path().to_owned())).flatten();
        let found = self.watched().find(|(_, s)| match (&path, &shown) {
            (Some(path), _) => is_file(s.doc.path(), path),
            (None, shown) => shown.as_deref() == Some(s.doc.path()),
        });
        let mut there = false;
        let (path, dirty, outside, library) = if let Some((_, sheet)) = found {
            there = elsewhere.contains(&sheet.doc.handle());
            (sheet.doc.path().to_owned(), sheet.doc.unsaved_now(), sheet.doc.outside(), None)
        } else {
            let library = match &path {
                Some(path) => self.open_libraries().find(|l| {
                    let doc = &l.read(cx).doc;
                    is_file(doc.origin_path(), path) || is_file(&doc.path, path)
                }),
                None => mode.and_then(|m| self.libraries.get(&m)),
            };
            let Some(library) = library.cloned() else {
                return request.reply_ok(json!({"status": 3, "error": NO_FRAME}));
            };
            let editor = library.read(cx);
            (editor.doc.origin_path().to_path_buf(), editor.dirty(), editor.doc.outside(), Some(library))
        };
        if held || there {
            return request.reply_ok(json!({"status": 7, "error": actions::OCCUPIED}));
        }
        let result = if how == "keep" {
            // Changed again since it was asked about: that is still to be answered.
            Ok(if self.keep_yours(&path, cx) { UNCHANGED } else { CONFLICT })
        } else if dirty && how == "clean" {
            Ok(CONFLICT)
        } else if let Some(stamp) = Stamp::of(&path) {
            if !dirty && outside.is_none() {
                return self.answer_reload(request, &path, Ok(UNCHANGED), cx);
            }
            self.outside.insert(path.clone(), Outside { stamp, since: Instant::now(), state: State::Reading });
            return match library {
                Some(library) => self.read_library(library, stamp, dirty, Some(request), cx),
                None => self.read_again(path, stamp, dirty, Some(request), cx),
            };
        } else {
            // Gone, which `outside` does not tell.
            Err((9, format!("{} cannot be read", path.display())))
        };
        self.answer_reload(request, &path, result, cx);
    }

    fn library_at(&self, path: &Path, cx: &App) -> Option<Entity<LibraryEditor>> {
        self.open_libraries()
            .find(|l| {
                let doc = &l.read(cx).doc;
                doc.origin_path() == path || doc.path == path
            })
            .cloned()
    }

    /// Lets the next save replace the file that the person or the host was asked about. False when
    /// that has been changed again meanwhile, which is asked about next.
    fn keep_yours(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let Some(stamp) = self.outside.get(path).filter(|o| o.state == State::Conflict).map(|o| o.stamp) else { return true };
        let kept = match self.library_at(path, cx) {
            Some(library) => library.update(cx, |l, _| l.doc.keep_over(stamp)),
            None => self.watched().find(|(_, s)| s.doc.path() == path).is_some_and(|(_, s)| s.doc.keep_over(stamp)),
        };
        self.outside.remove(path);
        self.title(cx);
        cx.notify();
        kept
    }

    /// Writes the document over the file that the person was asked about, or asks again when that was changed since.
    fn overwrite(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.keep_yours(path, cx) {
            self.save_file_behind(path.to_owned(), cx);
        }
    }

    /// Another pane has read the file again, and for this one, too, if it was here then: this one shows
    /// that, and gives up `was`.
    fn follow_reread(&mut self, path: &Path, was: u64, read: Option<Read>, cx: &mut Context<Self>) {
        let Some((mode, sheet)) = self.watched().find(|(_, s)| s.doc.path() == path && s.doc.handle() == was) else {
            return read.into_iter().for_each(|mut r| r.0.withdraw());
        };
        match read.map_or_else(|| Document::join(path).and_then(|doc| Sheet::read(doc, None)), Ok) {
            Ok(read) => {
                let mut old = sheet.take_over(read);
                old.doc.withdraw();
                cx.background_executor().spawn(async move { drop(old.doc) }).detach();
                self.outside.remove(path);
                self.reread(mode, path, was, cx);
                if let Some(frame) = self.frame_at(path, cx) {
                    self.events.file(&frame, false, &path.display().to_string());
                }
            }
            Err(e) => {
                self.message = Some(e);
                cx.notify();
            }
        }
    }

    /// What was made from the document before it was read again.
    fn reread(&mut self, mode: EditorMode, path: &Path, old_handle: u64, cx: &mut Context<Self>) {
        if let Some(kind) = check_kind(mode) {
            self.ui.forget_check(kind);
        }
        self.forget_markers_for(mode, path, Some(old_handle), cx);
        self.stale_3d |= mode == EditorMode::Pcb;
        if mode == EditorMode::Schematic {
            let read = self.reread_tree();
            self.say(read);
        }
        // The same is chosen as before, as far as it is still there, which is no news for a host.
        if mode != EditorMode::Schematic || !self.names.untold {
            self.told(mode);
        }
        self.title(cx);
        self.sync();
        self.update_3d(cx);
        cx.notify();
    }

    /// The question about the file on screen, if there is one.
    pub(super) fn conflict_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = self.theme;
        let path = match self.sheets.get(&self.mode()) {
            Some(sheet) => sheet.doc.path().to_owned(),
            None => self.libraries.get(&self.mode())?.read(cx).doc.origin_path().to_path_buf(),
        };
        let stamp = self.outside.get(&path).filter(|o| o.state == State::Conflict)?.stamp;
        let button = |id: &'static str, label: &'static str, color| {
            div().id(id).flex_none().px_2().py(px(2.)).border_1().border_color(theme.line()).text_color(color).cursor_pointer().hover(move |d| d.bg(theme.hover())).child(label)
        };
        let (reload, keep) = (path.clone(), path);
        let drawing = self.sheets.contains_key(&self.mode());
        Some(
            div().id("file-changed").occlude().w_full().flex().flex_wrap().items_center().gap_2().px_2().py_1()
                .bg(theme.raise()).border_1().border_color(theme.warn()).text_color(theme.text())
                .child(div().flex_1().min_w(px(180.)).child(if drawing { "This file changed on disk, and you have unsaved edits." } else { "This file changed on disk." }))
                .when(drawing, |d| d.child(button("file-copy", "Save a copy…", theme.text()).on_click(cx.listener(|this, _, _, cx| {
                    let asked = this.ask_save_copy(cx);
                    this.say(asked);
                    cx.notify();
                }))))
                .child(button("file-reload", "Reload (lose your edits)", theme.danger()).on_click(cx.listener(move |this, _, _, cx| {
                    let here = this.watched().find(|(_, s)| s.doc.path() == reload).map(|(_, s)| s.doc.handle());
                    if this.held() || here.is_some_and(|d| this.held_elsewhere(cx).contains(&d)) {
                        this.message = Some("Finish or close what is open over the drawing first, in every pane".into());
                        return cx.notify();
                    }
                    if let Some(file) = this.outside.get_mut(&reload) { file.state = State::Reading }
                    match this.library_at(&reload, cx) {
                        Some(library) => this.read_library(library, stamp, true, None, cx),
                        None => this.read_again(reload.clone(), stamp, true, None, cx),
                    }
                    cx.notify();
                })))
                .child(button("file-keep", if drawing { "Keep yours (overwrite the file)" } else { "Keep yours" }, if drawing { theme.danger() } else { theme.text() }).on_click(cx.listener(move |this, _, _, cx| {
                    if drawing { this.overwrite(&keep, cx) } else { this.keep_yours(&keep, cx); }
                })))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    const BOARD: &str = "(kicad_pcb (version 20241229) (generator \"pcbnew\") (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal))\n\t(gr_text \"A\" (at 10 10) (layer \"F.Cu\") (uuid \"11111111-1111-4111-8111-111111111111\") (effects (font (size 1 1) (thickness 0.1)))))\n";

    #[test]
    fn a_file_is_dealt_with_once_it_is_quiet() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        let stamp = |text: &str| { std::fs::write(&path, text).unwrap(); Stamp::of(&path).unwrap() };
        let (a, start) = (stamp("a"), Instant::now());
        let at = |ms| start + Duration::from_millis(ms);
        let mut file = Outside { stamp: a, since: start, state: State::New };
        assert_eq!(file.next(a, at(100), || false, || false), Next::Wait);
        let b = stamp("more");
        assert_eq!(file.next(b, at(350), || false, || false), Next::Wait);
        assert_eq!(file.next(b, at(600), || false, || false), Next::Wait);
        // Not while a tool or a dialog is at it.
        assert_eq!(file.next(b, at(700), || false, || true), Next::Wait);
        assert_eq!(file.next(b, at(900), || false, || false), Next::Read);
        assert_eq!(file.next(b, at(1200), || false, || false), Next::Nothing);
        // Asked once for each change, also during a tool.
        let c = stamp("something else");
        assert_eq!(file.next(c, at(1300), || true, || true), Next::Wait);
        assert_eq!(file.next(c, at(1700), || true, || true), Next::Ask);
        assert_eq!(file.next(c, at(2000), || true, || false), Next::Nothing);
    }

    #[test]
    #[ignore = "needs the Blood library"]
    fn a_view_keeps_what_it_shows_over_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.kicad_pcb");
        std::fs::write(&path, BOARD).unwrap();
        let frame = [0., 0., 800., 600.];
        let read = |camera| read_for(Document::open(&path).unwrap(), Some(((frame, camera), Default::default(), 0))).unwrap();
        let mut sheet = Sheet::new(read(None));
        assert!(shows_all(&sheet));
        // Fitted while the picture was drawn for another camera, and the other way round.
        sheet.take_over(read(Some(([1., 2.], 3.))));
        assert!(shows_all(&sheet) && sheet.view.frame() == Some(frame));
        sheet.view.set_camera([5., 6.], 7.);
        sheet.take_over(read(None));
        assert_eq!((sheet.view.camera(), sheet.view.fitted()), (([5., 6.], 7.), None));
        // Something chosen, that the view was fitted to.
        sheet.view.fit([1., 1., 2., 2.]);
        sheet.take_over(read(None));
        assert_eq!(sheet.view.fitted(), Some([1., 1., 2., 2.]));
    }

    #[test]
    #[ignore = "needs the Blood library"]
    fn what_an_agent_saved_is_no_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.kicad_pcb");
        std::fs::write(&path, BOARD).unwrap();
        let mut agent = Document::open_shared(&path).unwrap();
        let mut shown = Document::open_shared(&path).unwrap();
        let id = agent.find("11111111-1111-4111-8111-111111111111").unwrap();
        let edit = Edit::Move { ids: vec![id], delta: [1., 0.] };
        let next = |doc: &mut Document| {
            let stamp = doc.outside().unwrap();
            let start = Instant::now();
            Outside { stamp, since: start, state: State::New }.next(stamp, start + 2 * QUIET, || doc.unsaved_now(), || false)
        };
        // Saved by an agent, and not shown here yet: as the file is.
        agent.apply(&edit).unwrap();
        agent.save().unwrap();
        assert!(shown.behind().unwrap() && !shown.unsaved_now() && shown.outside().is_none());
        // Then another program writes the file: read again without a question.
        agent.apply(&edit).unwrap();
        agent.save().unwrap();
        std::fs::write(&path, format!("{BOARD}\n")).unwrap();
        assert!(shown.behind().unwrap());
        assert_eq!(next(&mut shown), Next::Read);
        // An edit that is in no file is asked about.
        agent.apply(&edit).unwrap();
        assert!(shown.behind().unwrap());
        assert_eq!(next(&mut shown), Next::Ask);
    }

    /// As a branch switched back and forth leaves it: another file with the same bytes.
    fn replace(path: &Path, text: &str) {
        let new = path.with_extension("new");
        std::fs::write(&new, text).unwrap();
        std::fs::rename(&new, path).unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(60);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(later).unwrap();
    }

    #[test]
    #[ignore = "needs the Blood library"]
    fn the_same_bytes_again_are_no_conflict_for_unsaved_edits() {
        for (name, text, id) in [
            ("b.kicad_pcb", BOARD, "11111111-1111-4111-8111-111111111111"),
            ("s.kicad_sch", "(kicad_sch (version 20250114) (generator \"eeschema\") (uuid \"22222222-2222-4222-8222-222222222222\") (paper \"A4\") (lib_symbols)\n\t(text \"A\" (exclude_from_sim no) (at 50.8 50.8 0) (effects (font (size 1.27 1.27))) (uuid \"11111111-1111-4111-8111-111111111111\"))\n\t(sheet_instances (path \"/\" (page \"1\")))\n)\n", "11111111-1111-4111-8111-111111111111"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            let mut doc = Document::open_shared(&path).unwrap();
            let id = doc.find(id).unwrap();
            let edit = Edit::Move { ids: vec![id], delta: [1.27, 0.] };
            doc.apply(&edit).unwrap();
            replace(&path, text);
            assert!(doc.outside().is_some() && doc.unsaved_now());
            // What the watcher does, which does not wait for the disk.
            while !doc.know_touched_soon() { std::thread::sleep(Duration::from_millis(5)) }
            assert!(doc.outside().is_none() && doc.unsaved_now(), "{name}: still unsaved, and nothing to ask");
            // Saved before the watcher has looked.
            replace(&path, text);
            doc.save_changed().unwrap();
            let saved = std::fs::read_to_string(&path).unwrap();
            assert!(saved != text && !doc.unsaved_now());
            // The same for what was written here.
            doc.apply(&edit).unwrap();
            replace(&path, &saved);
            let mut behind = doc.begin_save().unwrap().expect("something to write");
            behind.write().unwrap();
            doc.finish_save(behind).unwrap();
            assert!(!doc.unsaved_now() && std::fs::read_to_string(&path).unwrap() != saved);
            // Other bytes are a conflict, also of the same size.
            doc.apply(&edit).unwrap();
            let theirs = std::fs::read_to_string(&path).unwrap().replace("\"A\"", "\"B\"");
            replace(&path, &theirs);
            assert!(doc.know_touched_soon() || { std::thread::sleep(Duration::from_millis(300)); doc.know_touched_soon() });
            assert!(doc.outside().is_some() && doc.save().unwrap_err().contains("changed on disk"));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), theirs);
            // A copy keeps what is here. Then the file is overwritten, but only as it was seen, touched or not.
            let copy = path.with_file_name(format!("copy-{name}"));
            doc.save_copy(&copy).unwrap();
            assert!(std::fs::read_to_string(&copy).unwrap() == doc.text().unwrap() && doc.unsaved_now());
            let seen = doc.outside().unwrap();
            assert!(doc.keep_over(seen));
            replace(&path, &theirs);
            doc.undo().unwrap();
            doc.know_touched_soon();
            doc.save().unwrap();
            assert!(!doc.unsaved_now() && std::fs::read_to_string(&path).unwrap().contains("\"A\""));
        }
    }

    #[test]
    #[ignore = "needs the Blood library"]
    fn a_file_that_is_gone_is_written_anew_when_asked_twice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.kicad_pcb");
        std::fs::write(&path, BOARD).unwrap();
        let mut doc = Document::open_shared(&path).unwrap();
        let id = doc.find("11111111-1111-4111-8111-111111111111").unwrap();
        doc.apply(&Edit::Move { ids: vec![id], delta: [1., 0.] }).unwrap();
        std::fs::remove_file(&path).unwrap();
        let refused = doc.begin_save().err().unwrap();
        assert!(refused.contains("Save again") && !path.exists() && doc.unsaved_now(), "{refused}");
        assert!(doc.begin_save().unwrap().is_none());
        assert!(path.is_file() && !doc.unsaved_now() && doc.outside().is_none());
    }

    #[test]
    #[ignore = "needs the Blood library"]
    fn what_was_read_does_not_take_the_place_of_what_was_saved_since() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.kicad_pcb");
        std::fs::write(&path, BOARD).unwrap();
        let mut one = Document::open_shared(&path).unwrap();
        let mut two = Document::open_shared(&path).unwrap();
        let id = one.find("11111111-1111-4111-8111-111111111111").unwrap();
        let edit = Edit::Move { ids: vec![id], delta: [1., 0.] };
        one.apply(&edit).unwrap();
        // Read to replace the unsaved changes, as was agreed to.
        let stamp = Stamp::of(&path).unwrap();
        assert_eq!(arrived(&path, stamp, true, || one.unsaved_now()), Arrived::Take);
        // Another view saves them first: what was read is older.
        two.save().unwrap();
        assert_eq!(arrived(&path, stamp, false, || one.unsaved_now()), Arrived::Again);
        assert!(one.outside().is_none() && !one.unsaved_now());
        // Changed after that.
        two.apply(&edit).unwrap();
        assert_eq!(arrived(&path, stamp, false, || one.unsaved_now()), Arrived::Conflict);
        // Another program wrote it once more: what was agreed to goes for the new file.
        std::fs::write(&path, format!("{BOARD}\n\n")).unwrap();
        assert_eq!(arrived(&path, stamp, true, || one.unsaved_now()), Arrived::Again);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(arrived(&path, stamp, true, || one.unsaved_now()), Arrived::Again);
    }

    #[test]
    #[ignore = "needs the Blood library"]
    fn keeping_yours_is_for_what_was_seen_and_leaves_it_unsaved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.kicad_pcb");
        std::fs::write(&path, BOARD).unwrap();
        let mut one = Document::open_shared(&path).unwrap();
        let mut two = Document::open_shared(&path).unwrap();
        assert!(one.same_as(&two) && one.outside().is_none());
        // Saved once, so that the views go by the stamp they have in common.
        one.save().unwrap();
        let id = one.find("11111111-1111-4111-8111-111111111111").unwrap();
        one.apply(&Edit::Move { ids: vec![id], delta: [1., 0.] }).unwrap();
        std::fs::write(&path, format!("{BOARD}\n")).unwrap();
        let seen = one.outside().unwrap();
        std::fs::write(&path, format!("{BOARD}\n\n")).unwrap();
        assert!(!one.keep_over(seen));
        assert!(one.save().is_err(), "the last change was never seen");
        let seen = one.outside().unwrap();
        assert!(one.keep_over(seen));
        assert!(one.outside().is_none() && two.outside().is_none());
        // Back to what it was when opened: the disk has something else.
        one.undo().unwrap();
        assert!(one.dirty() && two.dirty());
        assert!(crate::engine::unsaved_files().contains(&path));
        // Changed once more: that needs its own answer.
        std::fs::write(&path, "(kicad_pcb)").unwrap();
        assert!(one.save().is_err());
        let seen = one.outside().unwrap();
        assert!(one.keep_over(seen));
        one.save().unwrap();
        drop(two.turn().unwrap());
        assert!(!one.dirty() && !two.dirty() && one.outside().is_none());
        assert!(!crate::engine::unsaved_files().contains(&path));
        // The file instead, though there are changes here.
        one.apply(&Edit::Move { ids: vec![id], delta: [1., 0.] }).unwrap();
        std::fs::write(&path, BOARD).unwrap();
        let mut file = Document::open(&path).unwrap();
        let beside = file.beside().unwrap();
        // Known to nobody until it is taken.
        assert!(beside.same_as(&file) && !one.superseded());
        assert!(Document::join(&path).unwrap().same_as(&one));
        file.publish();
        beside.publish();
        assert!(one.superseded() && !file.superseded() && !beside.superseded());
        assert!(!file.same_as(&one) && !file.dirty());
        assert!(Document::open_shared(&path).unwrap().same_as(&file));
    }
}

#[cfg(test)]
#[path = "watch_window.rs"]
mod watch_window;
