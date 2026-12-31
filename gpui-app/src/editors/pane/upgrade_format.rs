//! Upgrade File Format: the board or the sheet on screen as the newest KiCad saves it. KiCad does so with every save, the
//! editor keeps the format that a file has until it is asked. It is saved first, and shown again from the new file.
use super::*;
use crate::editors::board_format::{NOW, SHEET_NOW, upgraded};
use crate::engine::Stamp;

impl KicadBloodPane {
    /// Which file, unless there is nothing to do or something is in the way.
    fn to_upgrade(&mut self, cx: &App) -> Result<PathBuf, String> {
        let newest = match self.mode() {
            EditorMode::Pcb => NOW,
            EditorMode::Schematic => SHEET_NOW,
            _ => return Err("This works on a board or a schematic".into()),
        };
        self.settle_saves()?;
        let (held, elsewhere) = (self.held(), self.held_elsewhere(cx));
        let sheet = self.sheet()?;
        let version = sheet.doc.board_version()?;
        if version >= newest {
            return Err("This file has the newest format already".into());
        }
        if held || elsewhere.contains(&sheet.doc.handle()) || sheet.tools.busy() {
            return Err("Finish or close what is open over the drawing first".into());
        }
        Ok(sheet.doc.path().to_owned())
    }
    pub(super) fn ask_upgrade_format(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let path = self.to_upgrade(cx)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let what = "KiCad 10 and older cannot open it then. It is saved now, and earlier steps cannot be undone afterwards.";
        let answer = window.prompt(gpui::PromptLevel::Warning, &format!("Save '{name}' in the format of KiCad 11?"), Some(what), &["Upgrade", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.unwrap_or(1) != 0 {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let begun = this.upgrade_format(&path, cx);
                this.say(begun);
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
    fn upgrade_format(&mut self, asked: &Path, cx: &mut Context<Self>) -> Result<(), String> {
        let path = self.to_upgrade(cx)?;
        if path != asked {
            return Err(format!("{} is no longer shown, so nothing was changed", asked.display()));
        }
        self.message = Some("Upgrading the file…".into());
        self.rework_file(|text| Ok((upgraded(&text)?, "The file has the newest format now".into())), cx)
    }
    /// Saves what is on screen, puts what `work` makes of the file in its place, and shows that. `work` also says what was done.
    pub(super) fn rework_file(&mut self, work: impl FnOnce(String) -> Result<(String, String), String> + Send + 'static, cx: &mut Context<Self>) -> Result<(), String> {
        let doc = &mut self.sheet()?.doc;
        let path = doc.path().to_owned();
        if doc.unsaved_now() {
            doc.save()?;
            self.keep_saves(vec![path.clone()], true);
        }
        let stamp = Stamp::of(&path).ok_or_else(|| format!("{} cannot be read", path.display()))?;
        cx.spawn(async move |this, cx| {
            let file = path.clone();
            let made = cx.background_executor().spawn(async move { work(std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?) }).await;
            let _ = this.update(cx, |this, cx| {
                let done = made.and_then(|(text, said)| this.put_reworked(&path, stamp, &text, said, cx));
                this.say(done);
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
    fn put_reworked(&mut self, path: &Path, stamp: Stamp, text: &str, said: String, cx: &mut Context<Self>) -> Result<(), String> {
        let _turn = crate::engine::person_turn();
        let elsewhere = self.held_elsewhere(cx);
        let sheet = self.sheet().ok().filter(|s| s.doc.path() == path).ok_or("The file is no longer shown, so nothing was changed")?;
        if sheet.doc.unsaved_now() || sheet.tools.busy() || elsewhere.contains(&sheet.doc.handle()) || Stamp::of(path) != Some(stamp) {
            return Err("The file was changed meanwhile, so it stays as it is. Try again".into());
        }
        crate::engine::persist(path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
        self.keep_saves(vec![path.to_owned()], true);
        self.read_back(path.to_owned(), cx);
        self.reworked = Some((path.to_owned(), said));
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui::{Application, EmptyView, WindowOptions};

    #[test]
    #[ignore = "requires isolated X display, blood-kicad-cli and Blood runtime"]
    fn a_board_is_upgraded_and_shown_again() {
        let tmp = tempfile::tempdir().unwrap();
        let board = tmp.path().canonicalize().unwrap().join("old.kicad_pcb");
        let id = |n: u32| format!("70000000-0000-4000-8000-{n:012}");
        let track = move |n: u32| format!(r#"(segment (start 0 {n}) (end 9 {n}) (width 0.2) (layer "F.Cu") (net 1) (uuid "{}"))"#, id(n));
        std::fs::write(&board, format!(r#"(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0") (general (thickness 1.6) (legacy_teardrops no)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup) (net 0 "") (net 1 "GND") {} {})"#, track(1), track(2))).unwrap();
        std::fs::write(board.with_extension("kicad_pro"), "{}").unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let mut pane = None;
            cx.open_window(WindowOptions::default(), |window, cx| {
                let options = Options { started: Instant::now(), path: Some(board.clone()), socket: None, timings: false };
                pane = Some(cx.new(|cx| KicadBloodPane::new(options, window, cx)));
                cx.new(|_| EmptyView)
            }).unwrap();
            let pane = pane.unwrap();
            cx.spawn(async move |cx| {
                let until = async |cx: &mut gpui::AsyncApp, ready: &dyn Fn(&mut KicadBloodPane) -> bool| {
                    for _ in 0..200 {
                        cx.background_executor().timer(Duration::from_millis(50)).await;
                        if pane.update(cx, |p, _| ready(p)).unwrap() {
                            return;
                        }
                    }
                    panic!("it did not come to that: {:?}", pane.update(cx, |p, _| p.message.clone()));
                };
                until(cx, &|p| p.sheets.contains_key(&EditorMode::Pcb)).await;
                pane.update(cx, |p, cx| {
                    // What is not saved yet goes along.
                    let doc = &mut p.sheet().unwrap().doc;
                    let one = doc.find(&id(2)).unwrap();
                    doc.apply(&Edit::Delete { ids: vec![one] }).unwrap();
                    p.upgrade_format(&board, cx).unwrap();
                }).unwrap();
                until(cx, &|p| p.sheet().unwrap().doc.board_version().unwrap() == NOW).await;
                pane.update(cx, |p, cx| {
                    let text = std::fs::read_to_string(&board).unwrap();
                    assert!(text.contains(&format!("(version {NOW})")) && text.contains(&id(1)) && !text.contains(&id(2)) && text.contains(r#"(net "GND")"#), "{text}");
                    let doc = &mut p.sheet().unwrap().doc;
                    assert!(!doc.unsaved_now() && doc.steps() == (false, false) && doc.find(&id(1)).is_ok() && doc.find(&id(2)).is_err());
                    assert!(p.upgrade_format(&board, cx).unwrap_err().contains("already"));
                    // Two tracks with one ID, which the engine does not touch.
                    std::fs::write(&board, text.replacen("\t(segment", &format!("\t{}\n\t(segment", track(1).replace("(net 1)", "(net \"GND\")").replace("start 0 1", "start 0 3")), 1)).unwrap();
                    p.read_back(board.clone(), cx);
                }).unwrap();
                until(cx, &|p| p.sheet().unwrap().doc.text().unwrap().matches("(segment").count() == 2).await;
                pane.update(cx, |p, cx| p.repair_board(cx).unwrap()).unwrap();
                until(cx, &|p| p.message.as_ref().is_some_and(|m| m.contains("1 duplicate ID replaced"))).await;
                pane.update(cx, |p, _| {
                    let text = std::fs::read_to_string(&board).unwrap();
                    assert!(text.matches("(segment").count() == 2 && text.matches(&id(1)).count() == 1, "{text}");
                    let doc = &mut p.sheet().unwrap().doc;
                    assert!(doc.text().unwrap() == text && !doc.unsaved_now() && doc.find(&id(1)).is_ok());
                }).unwrap();
                done.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(ended.get());
    }
}
