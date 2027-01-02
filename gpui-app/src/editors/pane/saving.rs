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
    /// Then the sheets that nobody has open.
    apart: Vec<tabs::Apart>,
    /// Asked for meanwhile, to be saved next.
    next: Option<Chosen>,
}

/// What was on screen when a save was asked for, also when something else is by the time it is written.
#[derive(Default)]
struct Chosen {
    files: Vec<PathBuf>,
    apart: Vec<tabs::Apart>,
    failed: Vec<String>,
}

impl KicadBloodPane {
    pub(super) fn is_saving(&self) -> bool {
        self.saving.is_some()
    }
    /// Saves what is on screen, and is back before it is on disk. What is edited meanwhile stays unsaved.
    pub(super) fn save_behind(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        // No agent changes any of it from its being chosen to its text being taken.
        let _turn = crate::engine::person_turn();
        let chosen = self.choose()?;
        if let Some(run) = &mut self.saving {
            // Changed or not, for it may be taken back before the first is written.
            let next = run.next.get_or_insert_default();
            next.files.extend(chosen.files);
            next.apart.extend(chosen.apart);
            next.failed.extend(chosen.failed);
            return Ok(());
        }
        if !self.write(chosen) {
            // Only the engine has something to save, or it is an older one, where the open sheets are written by now.
            // That one saves the sheets below another along, and no agent may change one of those before it has.
            return self.settle_saves();
        }
        self.follow_save(cx);
        Ok(())
    }
    /// Saves one open file, whatever else is on screen and unsaved.
    pub(super) fn save_file_behind(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        let chosen = Chosen { files: vec![file], ..Default::default() };
        if let Some(run) = &mut self.saving {
            run.next.get_or_insert_default().files.extend(chosen.files);
            return;
        }
        if self.write(chosen) {
            self.follow_save(cx);
        } else {
            let saved = self.settle_saves();
            self.say(saved);
        }
    }
    /// Ends the save under way once it is written.
    fn follow_save(&mut self, cx: &mut Context<Self>) {
        let Some((id, over)) = self.saving.as_ref().map(|r| (r.id, r.over.clone())) else { return };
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
    }
    /// Whether that save has ended now, or had before.
    fn saved_behind(&mut self, id: u64, cx: &mut Context<Self>) -> bool {
        if self.saving.as_ref().is_none_or(|r| r.id != id) {
            return true;
        }
        let Some(_turn) = crate::engine::try_idle_turn() else { return false };
        let (saved, next) = self.end_save();
        self.say(saved);
        if let Some(next) = next {
            self.write(next);
            self.follow_save(cx);
        }
        self.sync();
        cx.notify();
        true
    }
    /// The same, and waits for the disk.
    #[cfg(test)]
    pub(super) fn save(&mut self) -> Result<(), String> {
        self.settle_saves()?;
        let chosen = self.choose()?;
        self.write(chosen);
        self.settle_saves()
    }
    /// What is on screen now. A schematic is all of its sheets, as in KiCad; another one in a tab here is left
    /// as it is.
    fn choose(&mut self) -> Result<Chosen, String> {
        let shown = self.sheet()?.doc.path().to_owned();
        if self.mode() != EditorMode::Schematic {
            return Ok(Chosen { files: vec![shown], ..Default::default() });
        }
        // With what agents have just changed, which can be the sheets it has. When they cannot be told or one
        // cannot be read, what is open is written all the same.
        let told = self.see_apart();
        let _ = self.reread_tree();
        let on_screen = self.apart_on_screen();
        if told.is_ok() {
            // Before anything is written.
            self.saves_only_named(&on_screen).map_err(|why| why.replace("Save the whole schematic instead", "Open those sheets and save them, or undo their changes"))?;
        }
        let sheets: Vec<PathBuf> = self.hierarchy.tree.iter().flat_map(|t| t.nodes.iter().map(|n| n.file.clone()).chain([t.root_file.clone()])).collect();
        self.make_sheets_on(Some(&sheets))?;
        let files = self.shown_files();
        Ok(match told {
            Ok(()) => Chosen { files, apart: vec![on_screen], failed: vec![] },
            Err(why) => Chosen { files, apart: vec![], failed: vec![format!("Sheets changed only by agents were not saved: {why}")] },
        })
    }
    /// Takes the text of those with changes, and starts to write it. Whether there is any to wait for.
    fn write(&mut self, Chosen { files, apart, mut failed }: Chosen) -> bool {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let _turn = crate::engine::person_turn();
        let mut saves = vec![];
        for doc in self.sheets.values_mut().chain(self.parked_schematics.values_mut()).map(|s| &mut s.doc).filter(|d| files.iter().any(|f| f == d.path())) {
            // A sheet that only its file has changed is no reason to refuse the others.
            if doc.path().extension().is_some_and(|e| e == "kicad_sch") && !doc.unsaved_now() {
                failed.extend(doc.nothing_to_save().err());
                continue;
            }
            match doc.begin_save() {
                Ok(save) => saves.extend(save),
                Err(why) => failed.push(why),
            }
        }
        let any = !saves.is_empty();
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
        self.saving = Some(Run { id: NEXT.fetch_add(1, Ordering::Relaxed), written, over, failed, apart, next: None });
        any
    }
    /// Ends the saves under way and asked for, and waits for the disk if it must. Before anything that asks what is
    /// unsaved in order to close it, or that saves in another way.
    pub(super) fn settle_saves(&mut self) -> Result<(), String> {
        let mut failed = vec![];
        while self.saving.is_some() {
            let (saved, next) = self.end_save();
            failed.extend(saved.err());
            if let Some(next) = next {
                self.write(next);
            }
        }
        if failed.is_empty() { Ok(()) } else { Err(failed.join("; ")) }
    }
    /// Puts in place what was written, and gives what is to be saved after it.
    fn end_save(&mut self) -> (Result<(), String>, Option<Chosen>) {
        let Some(run) = self.saving.take() else { return (Ok(()), None) };
        if self.message.as_deref() == Some(SAVING) {
            self.message = None;
        }
        let mut failed = run.failed;
        let mut saved = vec![];
        while let Ok(result) = run.written.recv_blocking() {
            let ended = result.and_then(|save| {
                let file = save.path().to_owned();
                let doc = self.sheets.values_mut().chain(self.parked_schematics.values_mut()).map(|s| &mut s.doc).find(|d| save.is_of(d));
                doc.ok_or_else(|| format!("{} was not saved: it is not open any more", save.path().display()))?.finish_save(save)?;
                saved.push(file);
                Ok(())
            });
            failed.extend(ended.err());
        }
        self.keep_saves(saved, false);
        // As the engine has them now: unlike in an open sheet, what an agent changed in one of these during the write
        // is saved too.
        failed.extend(run.apart.iter().filter_map(|apart| self.save_apart(apart).err()));
        (if failed.is_empty() { Ok(()) } else { Err(failed.join("; ")) }, run.next)
    }

    /// Asks for the name of a copy of the board or of the sheet on screen. That one stays open under its own.
    pub(super) fn ask_save_copy(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let mode = self.mode();
        let of = self.sheet()?.doc.path().to_owned();
        let name = format!("{}-copy.{}", of.file_stem().unwrap_or_default().to_string_lossy(), of.extension().unwrap_or_default().to_string_lossy());
        let answer = cx.prompt_for_new_path(of.parent().unwrap_or(Path::new(".")), Some(&name));
        cx.spawn(async move |this, cx| {
            let chosen = project::chosen(answer.await.map(|r| r.map(|p| p.map(|p| vec![p]))));
            let _ = this.update(cx, |this, cx| {
                match chosen {
                    Ok(None) => return,
                    _ if this.mode() != mode || this.sheet().is_ok_and(|s| s.doc.path() != of) => this.message = Some(format!("{} is no longer shown, so no copy was saved", of.display())),
                    Ok(Some(path)) => {
                        // The dialog has asked before it gives a file that is there, but not when it left out the ending.
                        let full = with_ending_of(path.clone(), &of);
                        let result = if full != path && full.exists() { Err(taken(&full)) } else { this.save_copy(&full) };
                        this.say(result);
                    }
                    Err(e) => {
                        this.ask(Ask::SaveCopy, of.with_file_name(&name).to_string_lossy());
                        this.message = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
    /// The same under a name that was typed in.
    pub(super) fn save_copy_under(&mut self, path: PathBuf) -> Result<(), String> {
        let of = self.sheet()?.doc.path().to_owned();
        let path = of.parent().unwrap_or(Path::new(".")).join(with_ending_of(path, &of));
        if path.exists() { Err(taken(&path)) } else { self.save_copy(&path) }
    }
    /// A board takes its project's settings and its rules along where there are none.
    pub(super) fn save_copy(&mut self, path: &Path) -> Result<(), String> {
        let of = self.sheet()?.doc.path().to_owned();
        self.sheet()?.doc.save_copy(path)?;
        if self.mode() != EditorMode::Pcb {
            return Ok(());
        }
        settings_along(&of, path)
    }
}

/// Takes a board's settings and rules along to a copy of it, each where there is none.
fn settings_along(of: &Path, path: &Path) -> Result<(), String> {
    let beside = |what: &str| Some((of.with_extension(what), path.with_extension(what))).filter(|(from, to)| from.is_file() && !to.exists());
    let failed = |to: &Path, e: String| format!("The copy was saved, but not {}: {e}", to.display());
    if let Some((from, to)) = beside("kicad_pro") {
        let text = std::fs::read(&from).map_err(|e| failed(&to, e.to_string()))?;
        let mut project = crate::engine::jsonc::parse(&text).map_err(|e| failed(&to, e.to_string()))?;
        // It says its own name.
        if project["meta"].is_object() {
            project["meta"]["filename"] = to.file_name().unwrap_or_default().to_string_lossy().into();
        }
        let text = serde_json::to_string_pretty(&project).map_err(|e| failed(&to, e.to_string()))?;
        std::fs::write(&to, text + "\n").map_err(|e| failed(&to, e.to_string()))?;
    }
    if let Some((from, to)) = beside("kicad_dru") {
        std::fs::copy(&from, &to).map_err(|e| failed(&to, e.to_string()))?;
    }
    Ok(())
}

fn taken(path: &Path) -> String {
    format!("{} exists. Choose another name for the copy", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn a_copy_of_a_board_has_its_settings() {
        let dir = tempfile::tempdir().unwrap();
        let at = |f: &str| dir.path().join(f);
        std::fs::write(at("a.kicad_pro"), "\u{feff}{ /* mine */ \"meta\": { \"filename\": \"a.kicad_pro\" }, // more\n \"board\": { \"x\": 1 } }").unwrap();
        std::fs::write(at("a.kicad_dru"), "(version 1)").unwrap();
        settings_along(&at("a.kicad_pcb"), &at("b.kicad_pcb")).unwrap();
        let read = |f: &str| std::fs::read_to_string(at(f)).unwrap();
        let project: serde_json::Value = serde_json::from_str(&read("b.kicad_pro")).unwrap();
        assert_eq!(project, serde_json::json!({ "meta": { "filename": "b.kicad_pro" }, "board": { "x": 1 } }));
        assert_eq!(read("b.kicad_dru"), "(version 1)");
        // What is there stays.
        std::fs::write(at("b.kicad_dru"), "other").unwrap();
        settings_along(&at("a.kicad_pcb"), &at("b.kicad_pcb")).unwrap();
        assert_eq!(read("b.kicad_dru"), "other");
    }
}
