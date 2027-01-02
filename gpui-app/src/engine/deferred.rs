//! What the person does, made by the engine on another thread. That takes it from a few milliseconds to more than a
//! second, in which the person goes on.
//!
//! The document stays as it was read until then, like a view that has not caught up with an agent's edit. A twin of it
//! does one thing after the other, reads the document anew and has its scene ready. What comes back is installed as any
//! other reading is. Whatever needs the document as it is now waits for that first (`settle`), so nothing can come
//! before something that was done before it.
use super::*;
use crate::canvas::Ready;
use crate::id_hash::IdSet;
use crate::tracked::Tracked;
use std::collections::VecDeque;
use std::sync::mpsc;

/// One thing that the person does.
#[derive(Clone, Debug)]
pub(crate) enum Act {
    /// Edits in their order. With `whole` all of them are made or none: the first puts something down, and the others turn
    /// it there, which is known only then when it is `new`.
    /// `first` is done to them there, when what they are to say takes long to find out.
    Edits { edits: Vec<Edit>, whole: bool, new: bool, first: Option<First> },
    /// The last step is undone, or the one undone last is done again.
    Back { redo: bool },
}
/// Completes edits before they are made.
#[derive(Clone)]
pub(crate) struct First(pub Arc<dyn Fn(&mut [Edit]) -> Result<(), String> + Send + Sync>);
impl std::fmt::Debug for First {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("First")
    }
}
/// It, and the step of the history that it is or goes on with. Without one every edit is a step of its own.
#[derive(Clone, Debug)]
pub(crate) struct Work {
    pub act: Act,
    pub step: Option<Option<steps::Joinable>>,
}
impl Work {
    pub(crate) fn one(edit: Edit) -> Self {
        Self { act: Act::Edits { edits: vec![edit], whole: false, new: false, first: None }, step: None }
    }
    /// The one move that this is, if it is no more than that.
    fn moves(&self) -> Option<(&[u64], XY)> {
        let Act::Edits { edits, .. } = &self.act else { return None };
        let [Edit::Move { ids, delta }] = &edits[..] else { return None };
        Some((ids, *delta))
    }
}
/// How what is being made is shown until it is there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Until {
    /// All of the board further on.
    AllMoved,
    /// What is moved where it goes.
    Moved,
    /// As the tool showed it last.
    Held,
}

/// An edit and the items it made or changed, or why not. An undo is one without an edit.
pub type Done = (Option<Edit>, Result<Vec<u64>, String>);
/// What became of it since the last time this was asked for.
pub struct Landed {
    /// For each thing that was begun, in their order. After an edit that was refused the others were not tried.
    pub done: Vec<Vec<Done>>,
    /// The scene made ready for the one that is shown. `None` when it has to be asked for.
    pub(crate) ready: Option<Ready>,
    pub unrouted: Option<Vec<Unrouted>>,
}

#[derive(Default)]
struct Queue {
    work: VecDeque<Work>,
    /// Nothing more is taken: what was done is on its way.
    closed: bool,
}
struct Outcome {
    done: Vec<Vec<Done>>,
    /// `None` when nothing was made: the document is as it was.
    read: Option<Result<Reader, String>>,
    displaced: Vec<String>,
    kept: Vec<String>,
    ready: Option<Ready>,
    unrouted: Option<Vec<Unrouted>>,
}
pub(super) struct Pending {
    queue: Arc<Mutex<Queue>>,
    outcome: mpsc::Receiver<Outcome>,
    thread: std::thread::JoinHandle<()>,
    until: Until,
    /// What is moved, when that is not all there is on the board.
    part: Option<Tracked<IdSet>>,
}
impl Pending {
    fn wait(self) -> Option<Outcome> {
        // Whoever waits with a turn of its own would wait for ever.
        let outcome = agents::lend(self.thread.thread().id(), || self.outcome.recv().ok());
        _ = self.thread.join();
        outcome
    }
}

/// Told when it is made, on the thread that made it.
type Wake = Box<dyn Fn() + Send>;

impl Document {
    /// Whether something is still being made. What is asked of the document then, and is another for it, waits for that.
    pub fn has_pending_commit(&self) -> bool {
        self.pending.is_some()
    }
    /// How what is being made is shown meanwhile.
    pub(crate) fn pending_until(&self) -> Option<Until> {
        self.pending.as_ref().map(|p| p.until)
    }
    /// Whether all of the board is being moved, which looks the same wherever it is.
    pub fn pending_whole(&self) -> bool {
        self.pending_until() == Some(Until::AllMoved)
    }
    /// Whether `begin` can be asked now: what is done on this thread is not a part of something larger.
    pub(crate) fn can_begin(&self) -> bool {
        !steps::joining()
    }
    /// Whether all of these are there and none is locked, so that a move of them can be shown before it is made.
    pub fn movable(&self, ids: &[u64]) -> bool {
        self.engine.movable(ids)
    }
    /// Has something made on another thread. `shown` is the scene that the result is made ready for. Moves of the same
    /// items can follow each other before the first is made. Gives it back when what is done is to be taken in first.
    pub(crate) fn begin(&mut self, work: Work, until: Until, shown: &Scene, wake: impl Fn() + Send + 'static) -> Result<(), Work> {
        if self.landed.is_some() {
            return Err(work);
        }
        if let Some(pending) = &self.pending {
            let mut queue = pending.queue.lock().unwrap_or_else(|e| e.into_inner());
            let same = pending.until == until && match (&pending.part, work.moves()) {
                (_, None) => false,
                (None, _) => until == Until::AllMoved,
                (Some(part), Some((ids, _))) => part.len() == ids.len() && ids.iter().all(|id| part.contains(id)),
            };
            if queue.closed || !same {
                return Err(work);
            }
            queue.work.push_back(work);
            return Ok(());
        }
        let _span = crate::profiler::scope("engine", "twin");
        let part: Option<Tracked<IdSet>> = work.moves().filter(|_| until == Until::Moved).map(|(ids, _)| ids.iter().copied().collect());
        let queue = Arc::new(Mutex::new(Queue { work: [work.clone()].into(), closed: false }));
        let (send, outcome) = mpsc::channel();
        let twin = Document {
            path: self.path.clone(),
            place: self.place.clone(),
            engine: self.engine.twin(),
            saved: self.saved.clone(),
            based: self.based,
            stamp: self.stamp,
            news: vec![],
            displaced: vec![],
            notice: None,
            steps: self.steps.clone(),
            kept: vec![],
            pending: None,
            landed: None,
            #[cfg(test)]
            waits: 0,
        };
        let (todo, shown, moved, wake) = (queue.clone(), shown.clone(), part.clone(), Box::new(wake) as Wake);
        let make = move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| twin.make(&todo, &shown, until, moved)));
            todo.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
            // Without one the document is read anew.
            if let Ok(outcome) = outcome {
                _ = send.send(outcome);
            }
            drop(send);
            wake();
        };
        match std::thread::Builder::new().name("edits".into()).spawn(make) {
            Ok(thread) => {
                self.pending = Some(Pending { queue, outcome, thread, until, part });
                Ok(())
            }
            Err(_) => Err(work),
        }
    }
    /// Does it here and now. What was made of each edit goes to `done`, and it says whether all went well.
    fn carry_out(&mut self, work: Work, done: &mut Vec<Done>) -> bool {
        let Work { mut act, step } = work;
        if let Act::Edits { edits, first: Some(first), .. } = &mut act
            && let Err(why) = first.0(edits)
        {
            done.push((None, Err(why)));
            return false;
        }
        let go = || match act {
            Act::Back { redo } => {
                let back = self.back(redo);
                let fine = back.is_ok();
                done.push((None, back.map(|()| vec![])));
                fine
            }
            Act::Edits { edits, whole: true, new, .. } => self.all_or_none(edits, new, done),
            Act::Edits { edits, .. } => edits.into_iter().all(|edit| {
                let made = self.apply(&edit);
                let fine = made.is_ok();
                done.push((Some(edit), made));
                fine
            }),
        };
        match step {
            Some(joins) => steps::onto(joins, go),
            None => go(),
        }
    }
    fn all_or_none(&mut self, edits: Vec<Edit>, new: bool, done: &mut Vec<Done>) -> bool {
        let (earlier, before) = (self.steps.last(), done.len());
        for mut edit in edits {
            let first = done.get(before).and_then(|d| d.1.as_ref().ok());
            if let (true, Some(made), Edit::Rotate { ids, .. } | Edit::Flip { ids, .. } | Edit::SwapPlaces { ids }) = (new, first, &mut edit) {
                ids.clone_from(made);
            }
            match self.apply(&edit) {
                Ok(made) => done.push((Some(edit), Ok(made))),
                Err(mut why) => {
                    done.truncate(before);
                    let step = self.steps.last().filter(|s| Some(*s) != earlier);
                    while step.is_some() && self.steps.last() == step {
                        if let Err(e) = self.take_back() {
                            why = format!("{why}. It could not be put back: {e}");
                            break;
                        }
                    }
                    done.push((Some(edit), Err(why)));
                    return false;
                }
            }
        }
        true
    }
    /// The person's last step back, or the one undone last again. One step can be several edits: all of it or nothing.
    pub(crate) fn back(&mut self, redo: bool) -> Result<(), String> {
        let _turn = self.turn()?;
        let turn = |doc: &mut Self, redo| if redo { doc.redo() } else { doc.undo() };
        let nothing = || format!("Nothing to {}", if redo { "redo" } else { "undo" });
        let step = self.user_step(redo);
        // `take_back` forgets an abandoned batch from `Steps`, even though the engine still keeps it on its own redo
        // stack; never replay a step our history no longer tracks.
        if redo && step.is_none() {
            return Err(nothing());
        }
        turn(self, redo).map_err(|e| if e.ends_with("history entry not found") { nothing() } else { e })?;
        let mut done = 1;
        while step.is_some() && self.user_step(redo) == step {
            if let Err(e) = turn(self, redo) {
                (0..done).try_for_each(|_| turn(self, !redo))?;
                return Err(e);
            }
            done += 1;
        }
        Ok(())
    }
    fn make(mut self, queue: &Mutex<Queue>, shown: &Scene, until: Until, part: Option<Tracked<IdSet>>) -> Outcome {
        let before = self.engine.revision();
        let (mut done, mut gone) = (vec![], [0.; 2]);
        let mut failed = false;
        loop {
            while let Some(work) = { let next = queue.lock().unwrap_or_else(|e| e.into_inner()).work.pop_front(); next } {
                let moved = work.moves().map(|m| m.1);
                if failed {
                    done.push(vec![(None, Err("An earlier edit was refused".into()))]);
                    continue;
                }
                // Agents and the person's other documents get their turn between two.
                let _turn = agents::background();
                // One may just have had it, and the engine refuses an edit of what it is no more.
                let mut these = vec![];
                let made = match self.turn() {
                    Ok(_turn) => self.carry_out(work, &mut these),
                    Err(why) => {
                        these.push((None, Err(why)));
                        false
                    }
                };
                match moved {
                    Some(by) if made => gone = [gone[0] + by[0], gone[1] + by[1]],
                    _ if made => {}
                    _ => {
                        failed = true;
                        log::warn!("An edit was refused: {}", these.last().and_then(|d| d.1.as_ref().err()).map_or("", String::as_str));
                    }
                }
                done.push(these);
            }
            let changed = self.engine.revision() != before;
            let (next, unrouted) = {
                let _turn = agents::background();
                (self.engine.scene().ok().filter(|_| changed), changed.then(|| self.engine.unrouted().ok()).flatten())
            };
            let there = next.is_some();
            let ready = next.map(|next| match (&part, until) {
                (Some(part), _) => shown.ready_part(next, part.clone(), gone),
                (None, Until::AllMoved) => shown.ready(next, Some(gone)),
                (None, _) => shown.ready(next, None),
            });
            let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
            if !queue.work.is_empty() {
                // More was done meanwhile.
                continue;
            }
            queue.closed = true;
            drop(queue);
            let (displaced, kept) = (std::mem::take(&mut self.displaced), std::mem::take(&mut self.kept));
            // A twin that read nothing anew has no scene to give, and the document would be without one. Nor has one
            // whose reading failed.
            let read = changed.then(|| if there { self.engine.read_since(before) } else { Err("The document could not be read".into()) });
            return Outcome { done, read, displaced, kept, ready, unrouted };
        }
    }
    /// What was made, if it is done within this time. Who waits has no use for a turn meanwhile, and the thread may need
    /// it: if it is not done the turn is gone.
    pub(crate) fn poll_pending_for(&mut self, patience: std::time::Duration) -> Option<Landed> {
        if !patience.is_zero() && let Some(pending) = &self.pending {
            let _span = crate::profiler::scope("engine", "patience");
            let outcome = agents::aside(|| match pending.outcome.recv_timeout(patience) {
                Ok(outcome) => Some(Some(outcome)),
                Err(mpsc::RecvTimeoutError::Disconnected) => Some(None),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
            });
            if let Some(outcome) = outcome {
                self.pending = None;
                self.take_in(outcome);
            }
        }
        self.try_poll_pending()
    }
    /// What was made, if it is done. Never waits.
    pub fn try_poll_pending(&mut self) -> Option<Landed> {
        let outcome = match self.pending.as_ref().map(|p| p.outcome.try_recv()) {
            None | Some(Err(mpsc::TryRecvError::Empty)) => return self.landed.take(),
            Some(Ok(outcome)) => Some(outcome),
            Some(Err(mpsc::TryRecvError::Disconnected)) => None,
        };
        self.pending = None;
        self.take_in(outcome);
        self.landed.take()
    }
    /// The same once they are all made.
    pub fn flush_pending(&mut self) -> Option<Landed> {
        self.settle();
        self.landed.take()
    }
    /// Waits for what is being made before something that goes by the document as it is now.
    pub(super) fn settle(&mut self) {
        let Some(pending) = self.pending.take() else { return };
        let _span = crate::profiler::scope("engine", "settle");
        #[cfg(test)]
        {
            self.waits += 1;
            if std::env::var_os("KB_SHOW_WAITS").is_some() {
                eprintln!("WAIT\n{}", std::backtrace::Backtrace::force_capture());
            }
        }
        let outcome = pending.wait();
        self.take_in(outcome);
    }
    /// Whether it is made and waits to be taken in.
    #[cfg(test)]
    pub(crate) fn pending_done(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.thread.is_finished())
    }
    /// How often something had to wait for it.
    #[cfg(test)]
    pub(crate) fn waits(&self) -> usize {
        self.waits
    }
    fn take_in(&mut self, outcome: Option<Outcome>) {
        let mut landed = Landed { done: vec![], ready: None, unrouted: None };
        let was = self.engine.revision();
        let mut read = Some(Err("The edit was not finished".to_string()));
        if let Some(outcome) = outcome {
            self.displaced.extend(outcome.displaced);
            self.kept.extend(outcome.kept);
            (landed.done, landed.ready, landed.unrouted) = (outcome.done, outcome.ready, outcome.unrouted);
            read = outcome.read;
        } else {
            landed.done.push(vec![(None, Err("The edit was not finished".into()))]);
        }
        match read.map(|read| read.ok().and_then(|reader| self.engine.install(reader))) {
            // All were refused.
            None => {}
            Some(Some((changes, unsaved))) => self.took(changes, unsaved),
            Some(None) => {
                (landed.ready, landed.unrouted) = (None, None);
                if let Err(e) = self.read_anew(was) {
                    log::error!("After an edit: {e}");
                }
            }
        }
        // Nobody asked what became of earlier ones.
        if let Some(mut earlier) = self.landed.take() {
            earlier.done.append(&mut landed.done);
            landed.done = earlier.done;
        }
        self.landed = Some(landed);
    }
    fn read_anew(&mut self, from: u64) -> Result<(), String> {
        let _turn = agents::person();
        self.engine.refresh()?;
        let changes = self.engine.since(from)?;
        let unsaved = self.engine.unsaved_known()?;
        self.took(changes, unsaved);
        Ok(())
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        // What was done is on the screen, and the thread has the document that is closed here.
        if let Some(pending) = self.pending.take() {
            pending.wait();
        }
    }
}
