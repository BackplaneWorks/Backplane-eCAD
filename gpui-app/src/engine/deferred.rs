//! Moves that the engine makes on another thread. A whole board takes it more than a second, in which the person goes on.
//!
//! The document stays as it was read until then, like a view that has not caught up with an agent's edit. A twin of it
//! makes the moves one after the other, each a step of its own, reads the board anew and has its scene ready. What
//! comes back is installed as any other reading is. Whatever needs the document as it is now waits for that first
//! (`settle`), so nothing can come before a move that was made before it.
use super::*;
use crate::canvas::Ready;
use crate::id_hash::IdSet;
use crate::tracked::Tracked;
use std::collections::VecDeque;
use std::sync::mpsc;

/// What became of the moves since the last time this was asked for.
pub struct Landed {
    /// Each with what was made of it, in their order. After one that was refused the others were not tried.
    pub done: Vec<(Edit, Result<Vec<u64>, String>)>,
    /// The scene made ready for the one that is shown. `None` when it has to be asked for.
    pub(crate) ready: Option<Ready>,
    pub unrouted: Option<Vec<Unrouted>>,
}

#[derive(Default)]
struct Queue {
    edits: VecDeque<Edit>,
    /// Nothing more is taken: what was done is on its way.
    closed: bool,
}
struct Outcome {
    done: Vec<(Edit, Result<Vec<u64>, String>)>,
    /// `None` when none of them was made: the document is as it was.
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
    /// What they move, when that is not all there is on the board.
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

/// Told when the moves are made, on the thread that made them.
type Wake = Box<dyn Fn() + Send>;

impl Document {
    /// Whether moves are still being made. What is asked of the document then, and is another for it, waits for them.
    pub fn has_pending_commit(&self) -> bool {
        self.pending.is_some()
    }
    /// Whether those are of the whole board, which looks the same wherever it is.
    pub fn pending_whole(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.part.is_none())
    }
    /// Whether `begin_deferred_move` can be asked to do this: nothing it is about is locked or gone.
    pub fn can_defer(&self, ids: &[u64]) -> bool {
        !steps::joining() && self.engine.movable(ids)
    }
    /// Has the person's move made on another thread. `shown` is the scene that the result is made ready for, `whole`
    /// that all of it moves. Moves of the same items can follow each other before the first is made. Gives the edit
    /// back when it has to be made otherwise, or when what is done is to be taken in first.
    pub(crate) fn begin_deferred_move(&mut self, edit: Edit, shown: &Scene, whole: bool, wake: impl Fn() + Send + 'static) -> Result<(), Edit> {
        let Edit::Move { ids, .. } = &edit else { return Err(edit) };
        if self.landed.is_some() {
            return Err(edit);
        }
        if let Some(pending) = &self.pending {
            let mut queue = pending.queue.lock().unwrap_or_else(|e| e.into_inner());
            let same = match &pending.part {
                None => whole,
                Some(part) => !whole && part.len() == ids.len() && ids.iter().all(|id| part.contains(id)),
            };
            if queue.closed || !same {
                return Err(edit);
            }
            queue.edits.push_back(edit);
            return Ok(());
        }
        let _span = crate::profiler::scope("engine", "twin");
        let part: Option<Tracked<IdSet>> = (!whole).then(|| ids.iter().copied().collect());
        let queue = Arc::new(Mutex::new(Queue { edits: [edit.clone()].into(), closed: false }));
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
            steps: self.steps.beside(),
            kept: vec![],
            pending: None,
            landed: None,
            #[cfg(test)]
            waits: 0,
        };
        let (todo, shown, moves, wake) = (queue.clone(), shown.clone(), part.clone(), Box::new(wake) as Wake);
        let work = move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| twin.make_moves(&todo, &shown, moves)));
            todo.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
            // Without one the document is read anew.
            if let Ok(outcome) = outcome {
                _ = send.send(outcome);
            }
            drop(send);
            wake();
        };
        match std::thread::Builder::new().name("moves".into()).spawn(work) {
            Ok(thread) => {
                self.pending = Some(Pending { queue, outcome, thread, part });
                Ok(())
            }
            Err(_) => Err(edit),
        }
    }
    fn make_moves(mut self, queue: &Mutex<Queue>, shown: &Scene, part: Option<Tracked<IdSet>>) -> Outcome {
        let before = self.engine.revision();
        let (mut done, mut gone) = (vec![], [0.; 2]);
        let mut failed = false;
        loop {
            while let Some(edit) = { let next = queue.lock().unwrap_or_else(|e| e.into_inner()).edits.pop_front(); next } {
                if failed {
                    done.push((edit, Err("An earlier move was refused".into())));
                    continue;
                }
                // Agents and the person's other documents get their turn between two.
                let _turn = agents::background();
                // One may just have had it, and the engine refuses an edit of what it is no more.
                let made = self.turn().and_then(|_turn| self.apply(&edit));
                if let Err(why) = &made {
                    failed = true;
                    log::warn!("A move was refused: {why}");
                }
                if let (Ok(_), Edit::Move { delta, .. }) = (&made, &edit) {
                    gone = [gone[0] + delta[0], gone[1] + delta[1]];
                }
                done.push((edit, made));
            }
            let changed = self.engine.revision() != before;
            let (next, unrouted) = {
                let _turn = agents::background();
                (self.engine.scene().ok().filter(|_| changed), changed.then(|| self.engine.unrouted().ok()).flatten())
            };
            let there = next.is_some();
            let ready = next.map(|next| match &part {
                None => shown.ready(next, Some(gone)),
                Some(part) => shown.ready_part(next, part.clone(), gone),
            });
            let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
            if !queue.edits.is_empty() {
                // Another was made meanwhile.
                continue;
            }
            queue.closed = true;
            drop(queue);
            let (displaced, kept) = (std::mem::take(&mut self.displaced), std::mem::take(&mut self.kept));
            // A twin that read nothing anew has no scene to give, and the document would be without one. Nor has one
            // whose reading failed.
            let read = changed.then(|| if there { self.engine.read_since(before) } else { Err("The board could not be read".into()) });
            return Outcome { done, read, displaced, kept, ready, unrouted };
        }
    }
    /// The moves that were made, if they are. Never waits.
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
    /// Waits for the moves before something that goes by the document as it is now.
    pub(super) fn settle(&mut self) {
        let Some(pending) = self.pending.take() else { return };
        let _span = crate::profiler::scope("engine", "settle");
        #[cfg(test)]
        {
            self.waits += 1;
        }
        let outcome = pending.wait();
        self.take_in(outcome);
    }
    /// Whether they are made and wait to be taken in.
    #[cfg(test)]
    pub(crate) fn pending_done(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.thread.is_finished())
    }
    /// How often something had to wait for moves.
    #[cfg(test)]
    pub(crate) fn waits(&self) -> usize {
        self.waits
    }
    fn take_in(&mut self, outcome: Option<Outcome>) {
        let mut landed = Landed { done: vec![], ready: None, unrouted: None };
        let was = self.engine.revision();
        let mut read = Some(Err("The move was not finished".to_string()));
        if let Some(outcome) = outcome {
            self.displaced.extend(outcome.displaced);
            self.kept.extend(outcome.kept);
            (landed.done, landed.ready, landed.unrouted) = (outcome.done, outcome.ready, outcome.unrouted);
            read = outcome.read;
        } else {
            landed.done.push((Edit::Move { ids: vec![], delta: [0.; 2] }, Err("The move was not finished".into())));
        }
        match read.map(|read| read.ok().and_then(|reader| self.engine.install(reader))) {
            // All were refused.
            None => {}
            Some(Some((changes, unsaved))) => self.took(changes, unsaved),
            Some(None) => {
                (landed.ready, landed.unrouted) = (None, None);
                if let Err(e) = self.read_anew(was) {
                    log::error!("After a move: {e}");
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
        // The moves were made on the screen, and the thread has the document that is closed here.
        if let Some(pending) = self.pending.take() {
            pending.wait();
        }
    }
}
