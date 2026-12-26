//! Ctrl+S while the disk is slow: the files are written on another thread and the documents stay in use.

use super::*;
use crate::engine::Saving;
use std::sync::atomic::{AtomicU64, Ordering};

const SAVING: &str = "Saving…";

/// A save whose files are being written.
pub(super) struct Run {
    id: u64,
    /// Each file as soon as it is written. Closed after the last.
    written: async_channel::Receiver<Result<Saving, String>>,
    /// Closed after the last file, for who waits without taking them.
    over: async_channel::Receiver<()>,
    failed: Vec<String>,
    /// Then the sheets that nobody has open, of the schematic that was on screen.
    apart: Option<tabs::Apart>,
    /// Asked for once more meanwhile.
    again: bool,
}

impl KicadBloodPane {
    pub(super) fn is_saving(&self) -> bool {
        self.saving.is_some()
    }
    /// Saves what is on screen, and is back before it is on disk. What is edited meanwhile stays unsaved.
    pub(super) fn save_behind(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if let Some(run) = &mut self.saving {
            run.again = true;
            return Ok(());
        }
        self.start_saving()?;
        let Some((id, over)) = self.saving.as_ref().map(|r| (r.id, r.over.clone())) else { return Ok(()) };
        cx.spawn(async move |this, cx| {
            let _ = over.recv().await;
            // Not while the engine works for an agent: the window would wait for that.
            while matches!(this.update(cx, |this, cx| this.saved_behind(id, cx)), Ok(false)) {
                cx.background_executor().timer(Duration::from_millis(20)).await;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let _ = this.update(cx, |this, cx| {
                if this.message.is_none() && this.saving.as_ref().is_some_and(|r| r.id == id) {
                    this.message = Some(SAVING.into());
                    cx.notify();
                }
            });
        })
        .detach();
        Ok(())
    }
    /// Whether that save has ended now, or had before.
    fn saved_behind(&mut self, id: u64, cx: &mut Context<Self>) -> bool {
        let Some(again) = self.saving.as_ref().filter(|r| r.id == id).map(|r| r.again) else { return true };
        let Some(_turn) = crate::engine::try_idle_turn() else { return false };
        let mut saved = self.settle_saves();
        if again && saved.is_ok() {
            saved = self.save_behind(cx);
        }
        self.say(saved);
        self.sync();
        cx.notify();
        true
    }
    /// The same, and waits for the disk.
    #[cfg(test)]
    pub(super) fn save(&mut self) -> Result<(), String> {
        self.settle_saves()?;
        self.start_saving()?;
        self.settle_saves()
    }
    fn start_saving(&mut self) -> Result<(), String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        self.sheet()?;
        // From what is saved being chosen to its text being taken, no agent changes any of it.
        let _turn = crate::engine::person_turn();
        let (mut saves, mut failed) = (vec![], vec![]);
        let mut apart = None;
        if self.mode() == EditorMode::Schematic {
            // With what agents have just changed, which can be the sheets it has. When they cannot be told or one
            // cannot be read, what is open is written all the same.
            failed.extend(self.see_apart().err().map(|why| format!("Sheets changed only by agents were not saved: {why}")));
            let _ = self.reread_tree();
            // All sheets of the schematic on screen, as in KiCad. Another one in a tab here is left as it is.
            let shown: Vec<PathBuf> = self.hierarchy.tree.iter().flat_map(|t| t.nodes.iter().map(|n| n.file.clone()).chain([t.root_file.clone()])).collect();
            self.make_sheets_on(Some(&shown))?;
            let ours = self.shown_files();
            for doc in self.open_schematics().map(|s| &mut s.doc).filter(|d| ours.iter().any(|f| f == d.path())) {
                if !doc.unsaved_now() {
                    continue;
                }
                match doc.begin_save() {
                    Ok(save) => saves.extend(save),
                    Err(why) => failed.push(why),
                }
            }
            apart = Some(self.apart_on_screen());
        } else {
            saves.extend(self.sheet()?.doc.begin_save()?);
        }
        let (tell, written) = async_channel::unbounded();
        let (end, over) = async_channel::bounded::<()>(1);
        // A thread of its own: `settle_saves` may wait for it while all others wait for the person's turn.
        std::thread::spawn(move || {
            for mut save in saves {
                let result = save.write().map(|()| save);
                if tell.send_blocking(result).is_err() {
                    break;
                }
            }
            drop((tell, end));
        });
        self.saving = Some(Run { id: NEXT.fetch_add(1, Ordering::Relaxed), written, over, failed, apart, again: false });
        Ok(())
    }
    /// Ends the save under way, and waits for the disk if it must. Before anything that asks what is unsaved in
    /// order to close it, or that saves in another way.
    pub(super) fn settle_saves(&mut self) -> Result<(), String> {
        let Some(run) = self.saving.take() else { return Ok(()) };
        if self.message.as_deref() == Some(SAVING) {
            self.message = None;
        }
        let mut failed = run.failed;
        while let Ok(result) = run.written.recv_blocking() {
            let ended = result.and_then(|save| {
                let doc = self.sheets.values_mut().chain(self.parked_schematics.values_mut()).map(|s| &mut s.doc).find(|d| save.is_of(d));
                doc.ok_or_else(|| format!("{} was not saved: it is not open any more", save.path().display()))?.finish_save(save)
            });
            failed.extend(ended.err());
        }
        if failed.is_empty() {
            return run.apart.map_or(Ok(()), |apart| self.save_apart(&apart));
        }
        Err(failed.join("; "))
    }
}
