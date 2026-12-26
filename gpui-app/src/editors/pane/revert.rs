//! Revert: a board, or a schematic with all of its sheets, as it was last saved.

use super::*;
use crate::engine::{Mark, Stamp};

/// A file, its document in the engine (0 when no view has it open), how far that is, and what is on the disk.
type Seen = (PathBuf, u64, Mark, Option<Stamp>);
/// What reverting gives up: open in this pane, open only in others, and changed by agents alone.
#[derive(Default)]
struct Lost {
    here: Vec<Seen>,
    others: Vec<Seen>,
    apart: Vec<Seen>,
}
impl Lost {
    fn all(&self) -> impl Iterator<Item = &Seen> {
        self.here.iter().chain(&self.others).chain(&self.apart)
    }
    fn files(&self) -> Vec<PathBuf> {
        self.all().map(|s| s.0.clone()).collect()
    }
    /// Whether nothing of `now` is more or other than this.
    fn covers(&self, now: &Self) -> bool {
        now.all().all(|n| self.all().any(|s| s == n))
    }
}

impl KicadBloodPane {
    /// The files of what is on screen, and how it is called. A schematic also has the sheets that it has on the
    /// disk, for one may have been taken out of it since.
    fn reverted_files(&mut self) -> Result<(PathBuf, Vec<HierarchyTree>), String> {
        let shown = self.sheet()?.doc.path().to_owned();
        match self.mode() {
            EditorMode::Pcb => return Ok((shown, vec![])),
            EditorMode::Schematic => {}
            _ => return Err("Revert is for a board or a schematic".into()),
        }
        self.reread_tree()?;
        let Some(tree) = self.hierarchy.tree.clone() else { return Ok((shown, vec![])) };
        let root = tree.root_file.clone();
        let saved = HierarchyTree::from_root(&root)?;
        Ok((root, vec![tree, saved]))
    }
    /// What of these is not as it is on the disk.
    fn to_revert(&mut self, root: &Path, trees: &[HierarchyTree], cx: &mut Context<Self>) -> Result<Lost, String> {
        let changed = |p: &mut Self| -> Vec<Seen> {
            let sheets = p.sheets.values_mut().chain(p.parked_schematics.values_mut());
            sheets.filter(|s| is_file(s.doc.path(), root) || trees.iter().any(|t| tabs::in_tree(t, s.doc.path())))
                .filter_map(|s| {
                    // With what agents did in it until now.
                    let _ = s.catch_up();
                    (s.doc.unsaved_now() || s.doc.outside().is_some()).then(|| (s.doc.path().to_owned(), s.doc.handle(), s.doc.mark(), Stamp::of(s.doc.path())))
                }).collect()
        };
        let here = changed(self);
        let mut others: Vec<Seen> = vec![];
        for pane in self.other_panes() {
            others.extend(pane.update(cx, |p, _| changed(p)));
        }
        others.retain(|(f, ..)| !here.iter().any(|h| h.0 == *f));
        others.sort_by(|a, b| a.0.cmp(&b.0));
        others.dedup_by(|a, b| a.0 == b.0);
        let apart = if trees.is_empty() { vec![] } else { crate::engine::unsaved_apart_at()?.into_iter().filter(|(f, _)| trees.iter().any(|t| tabs::names(t, f))).map(|(f, seq)| { let disk = Stamp::of(&f); (f, 0, (seq, 0, None), disk) }).collect() };
        // Nothing is given up when one of them has nothing to go back to.
        for (file, ..) in here.iter().chain(&others) {
            if Stamp::of(file).is_none() {
                return Err(format!("Nothing was reverted: {} cannot be read", file.display()));
            }
        }
        Ok(Lost { here, others, apart })
    }
    /// Asks whether to lose what is unsaved, by name, and asks again when there is more of it by then.
    pub(super) fn ask_revert(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        self.settle_saves()?;
        let turn = crate::engine::person_turn();
        let (root, trees) = self.reverted_files()?;
        let lost = self.to_revert(&root, &trees, cx)?;
        drop(turn);
        let name = root.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let files = lost.files();
        if files.is_empty() {
            return Err(format!("{name} is as it was last saved"));
        }
        self.free_to_revert(&files, cx)?;
        let below = if trees.is_empty() { "" } else { " (and all sub-sheets)" };
        let what = format!("These changes are lost, agents’ too:\n{}", self.told_apart(&files).join("\n"));
        let answer = window.prompt(gpui::PromptLevel::Warning, &format!("Revert '{name}'{below} to last version saved?"), Some(&what), &["Revert", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.unwrap_or(1) != 0 {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                let result = match this.revert_agreed(&root, &lost, cx) {
                    Ok(true) => Ok(()),
                    Ok(false) => this.ask_revert(window, cx),
                    Err(e) => Err(e),
                };
                this.say(result);
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
    /// Reverts what the person was asked about. False when that is not all any more, and then nothing is lost.
    fn revert_agreed(&mut self, asked: &Path, lost: &Lost, cx: &mut Context<Self>) -> Result<bool, String> {
        self.settle_saves()?;
        let _turn = crate::engine::person_turn();
        // Read anew, for a sheet may have been added since.
        let (root, trees) = self.reverted_files()?;
        if root != asked {
            return Err(format!("{} is no longer shown, so nothing was reverted", asked.display()));
        }
        let now = self.to_revert(&root, &trees, cx)?;
        if !lost.covers(&now) {
            return Ok(false);
        }
        self.free_to_revert(&now.files(), cx)?;
        self.revert(now, &trees, cx)?;
        Ok(true)
    }
    fn free_to_revert(&mut self, files: &[PathBuf], cx: &App) -> Result<(), String> {
        let elsewhere = self.held_elsewhere(cx);
        let of = |p: &Self| p.sheets.values().chain(p.parked_schematics.values()).any(|s| files.iter().any(|f| f == s.doc.path()) && elsewhere.contains(&s.doc.handle()));
        let there = of(self) || self.other_panes().iter().any(|p| of(p.read(cx)));
        if self.held() || there { Err("Finish or close what is open over the drawing first, in every pane".into()) } else { Ok(()) }
    }
    fn revert(&mut self, lost: Lost, trees: &[HierarchyTree], cx: &mut Context<Self>) -> Result<(), String> {
        let names = |seen: Vec<Seen>| seen.into_iter().map(|s| s.0).collect::<Vec<_>>();
        let (mut others, apart) = (names(lost.others), names(lost.apart));
        if !apart.is_empty() {
            // First, for this can be refused. A sheet may be in one of the trees only.
            tabs::discard_apart(&crate::engine::unsaved_apart()?, &apart, trees.iter())
                .map_err(|left| format!("No open file was reverted: the engine keeps the changes in {left}. Another open schematic may have it too"))?;
        }
        for file in names(lost.here) {
            self.read_back(file, cx);
        }
        if others.is_empty() {
            return Ok(());
        }
        // Those panes look at this one too, which is in use until then. No agent comes between.
        let (panes, turn) = (self.other_panes(), crate::engine::person_turn());
        cx.defer(move |cx| {
            let _turn = turn;
            for pane in panes {
                pane.update(cx, |p, cx| {
                    for file in p.schematic_files() {
                        // One of them reads it for all that have it.
                        if let Some(i) = others.iter().position(|f| *f == file) {
                            p.read_back(others.swap_remove(i), cx);
                        }
                    }
                });
            }
        });
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::engine::agents::{self, field, part};
    use core::prelude::v1::test;
    use gpui::{Application, EmptyView, WindowOptions};

    fn u(n: u32) -> String {
        format!("60000000-0000-4000-8000-{n:012}")
    }
    fn label(id: u32) -> String {
        format!(r#"(label "L{id}" (at 50 {id} 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "{}"))"#, u(id))
    }
    fn ask(kind: &str, body: Vec<u8>) -> String {
        let any = [field(1, format!("type.googleapis.com/kiapi.common.commands.{kind}").as_bytes()), field(2, &body)].concat();
        let request = [field(1, &field(2, b"agent:test")), field(2, &any)].concat();
        let agents::Answer::Reply(r) = agents::answer(&request, Duration::from_secs(5)).unwrap() else { panic!("{kind} waits") };
        assert!(part(&r, 2).unwrap().starts_with(&[8, 1]), "{kind}: {}", String::from_utf8_lossy(&r));
        String::from_utf8_lossy(&r).into_owned()
    }

    /// `top` has `sub`, open too, and `far`, which only an agent works on, and `both`, which
    /// another schematic beside it, `else`, gets too.
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn a_schematic_goes_back_with_all_its_sheets() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let small = "(effects (font (size 1.27 1.27)))";
        let sheet = move |id: u32, file: &str| format!(r#"(sheet (at {id} 50) (size 1 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
            (property "Sheetname" "s{id}" (at 50 49 0) {small}) (property "Sheetfile" "{file}.kicad_sch" (at 50 71 0) {small}) (instances (project "top" (path "/{}" (page "{id}")))))"#, u(id), u(1));
        for (id, name, body) in [(1, "top", format!("{} {} {} {}", sheet(11, "sub"), sheet(12, "far"), sheet(13, "both"), label(20))), (2, "sub", format!("{} {}", label(30), label(31))), (3, "far", format!("{} {}", label(40), label(41))), (4, "else", label(50)), (5, "both", label(60))] {
            std::fs::write(dir.join(name).with_extension("kicad_sch"), format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) {body} (embedded_fonts no))"#, u(id))).unwrap();
        }
        for name in ["top", "else"] {
            std::fs::write(dir.join(name).with_extension("kicad_pro"), "{}").unwrap();
        }
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let at = move |f: &str| dir.join(f).with_extension("kicad_sch");
            let mut pane = None;
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                let options = Options { started: Instant::now(), path: Some(at("top")), socket: None, timings: false };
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
                until(cx, &|p| p.sheets.contains_key(&EditorMode::Schematic) && p.hierarchy.tree.is_some()).await;
                let files = ["top", "sub", "far", "else"].map(&at);
                let disk = || files.clone().map(|f| std::fs::read_to_string(f).unwrap());
                let was = disk();
                let document = |file: &str| {
                    let project = [field(1, b"top"), field(2, files[0].parent().unwrap().to_str().unwrap().as_bytes())].concat();
                    [vec![8, 1], if file == "top" { vec![] } else { field(3, &field(2, format!("{file}.kicad_sch").as_bytes())) }, field(5, &project)].concat()
                };
                let delete = |file: &str, id: u32| _ = ask("DeleteItems", [field(1, &field(1, &document(file))), field(2, &field(1, u(id).as_bytes()))].concat());
                let lost = |p: &mut KicadBloodPane, cx: &mut Context<KicadBloodPane>| p.reverted_files().and_then(|(r, t)| p.to_revert(&r, &t, cx)).unwrap();
                let text = |file: &str| ask("SaveDocumentToString", field(1, &document(file)));
                let add = |p: &mut KicadBloodPane, id: u32| p.sheet().unwrap().doc.rewrite("Label", &[crate::editors::sexpr::parse(&label(id)).unwrap()]).unwrap();
                pane.update(cx, |p, cx| {
                    assert!(p.reverted_files().and_then(|(r, t)| p.to_revert(&r, &t, cx)).unwrap().files().is_empty());
                    p.activate_schematic_sync(&at("else"), None).unwrap();
                    add(p, 70);
                    p.activate_schematic_sync(&at("sub"), None).unwrap();
                    add(p, 71);
                    // Of an agent: in an open sheet, in one that nobody has open, and out of the schematic itself.
                    delete("sub", 30);
                    delete("far", 40);
                    p.activate_schematic_sync(&at("top"), None).unwrap();
                    // More is done, in the same files, while the person is asked.
                    let agreed = lost(p, cx);
                    delete("far", 41);
                    assert!(!p.revert_agreed(&at("top"), &agreed, cx).unwrap(), "of an agent in a sheet that nobody has open");
                    let agreed = lost(p, cx);
                    delete("sub", 31);
                    assert!(!p.revert_agreed(&at("top"), &agreed, cx).unwrap(), "of an agent in an open sheet");
                    assert_eq!(lost(p, cx).files().len(), 2, "nothing is lost by then");
                    delete("top", 11);
                    // And the one that only the agent has open.
                    delete("top", 12);
                    let agreed = lost(p, cx);
                    let names = |s: &[Seen]| s.iter().map(|s| s.0.clone()).collect::<Vec<_>>();
                    let mut here = names(&agreed.here);
                    here.sort();
                    assert_eq!((here, names(&agreed.others), names(&agreed.apart)), (vec![at("sub"), at("top")], vec![], vec![at("far")]), "one taken out of the schematic counts, another schematic does not");
                    // Not over a sheet that only an agent has open, under its own name or another.
                    std::os::unix::fs::symlink(at("far"), at("link")).unwrap();
                    for to in ["far", "link"] {
                        assert!(p.save_copy(&at(to)).unwrap_err().contains("is open"));
                    }
                    assert_eq!(disk(), was);
                    let agreed = lost(p, cx);
                    assert!(p.revert_agreed(&at("top"), &agreed, cx).unwrap());
                }).unwrap();
                let changed = |p: &mut KicadBloodPane, f: &str| p.sheets.values_mut().chain(p.parked_schematics.values_mut()).find(|s| s.doc.path() == at(f)).unwrap().doc.unsaved_now();
                until(cx, &|p| !changed(p, "top") && !changed(p, "sub")).await;
                assert_eq!(crate::engine::unsaved_apart().unwrap(), [] as [PathBuf; 0], "that sheet too, though it was taken out");
                // Nor does anything of it come back with the next request of an agent.
                assert!(text("top").contains(&u(11)) && text("far").contains(&u(40)) && text("far").contains(&u(41)));
                let sub = text("sub");
                assert!(sub.contains(&u(30)) && sub.contains(&u(31)) && !sub.contains(&u(71)));
                // An agent that edits it while it goes back does so before, and it stays as it is, or after.
                let gone = [field(1, &field(1, &document("sub"))), field(2, &field(1, u(30).as_bytes()))].concat();
                let back = |p: &mut KicadBloodPane, cx: &mut Context<KicadBloodPane>| p.read_back(at("sub"), cx);
                let mut beside: Option<Entity<KicadBloodPane>> = None;
                let agree = |cx: &mut gpui::AsyncApp, beside: &Option<Entity<KicadBloodPane>>| {
                    let Some(beside) = beside else { return };
                    let shown = |p: &mut KicadBloodPane| {
                        assert!(p.outside.is_empty() && p.message.as_ref().is_none_or(|m| m.contains("changed meanwhile")), "{:?}", p.message);
                        let s = p.sheets.values_mut().chain(p.parked_schematics.values_mut()).find(|s| s.doc.path() == at("sub")).unwrap();
                        s.doc.unsaved_now();
                        (s.doc.handle(), s.doc.text().unwrap())
                    };
                    assert!(pane.update(cx, |p, _| shown(p)).unwrap() == beside.update(cx, |p, _| shown(p)).unwrap(), "the panes show the same document");
                };
                for i in 0..80 {
                    // The second half with another pane that shows the same sheet.
                    if i == 40 {
                        window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.show_beside(tabs::Beside::File(at("sub"), None), false, window, cx))).unwrap().unwrap();
                        beside = Some(pane.update(cx, |p, _| p.other_panes().remove(0)).unwrap());
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        agree(cx, &beside);
                    }
                    let gone = gone.clone();
                    pane.update(cx, back).unwrap();
                    let agent = std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_micros(i % 40 * 400));
                        ask("DeleteItems", gone);
                    });
                    until(cx, &|p| agent.is_finished() && !p.outside.contains_key(&at("sub"))).await;
                    agent.join().unwrap();
                    assert!(!text("sub").contains(&u(30)), "an edit is lost, {i}");
                    agree(cx, &beside);
                    pane.update(cx, |p, cx| {
                        // Seen first, as when the person is asked.
                        assert!(changed(p, "sub"));
                        back(p, cx);
                    }).unwrap();
                    until(cx, &|p| !p.outside.contains_key(&at("sub")) && !changed(p, "sub")).await;
                    pane.update(cx, |p, _| p.message = None).unwrap();
                }
                // A sheet that only the other pane has open goes back there.
                let beside = beside.unwrap();
                beside.update(cx, |p, _| {
                    p.activate_schematic_sync(&at("far"), None).unwrap();
                    add(p, 74);
                }).unwrap();
                pane.update(cx, |p, cx| {
                    let (root, trees) = p.reverted_files().unwrap();
                    let agreed = p.to_revert(&root, &trees, cx).unwrap();
                    // Not while a dialog is open over it there.
                    let form = |on: bool, cx: &mut Context<KicadBloodPane>| beside.update(cx, |p, _| p.board_setup.is_open = on);
                    form(true, cx);
                    assert!(p.revert_agreed(&root, &agreed, cx).unwrap_err().contains("in every pane"));
                    form(false, cx);
                    assert!(agreed.here.is_empty() && agreed.apart.is_empty() && agreed.others.len() == 1 && agreed.files() == [at("far")]);
                    assert!(p.revert_agreed(&root, &agreed, cx).unwrap());
                }).unwrap();
                for _ in 0..100 {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    if beside.update(cx, |p, _| p.outside.is_empty() && !changed(p, "far")).unwrap() { break; }
                }
                beside.update(cx, |p, _| {
                    let shown = p.sheet().unwrap().doc.text().unwrap();
                    assert!(p.sheet().unwrap().doc.path() == at("far") && !changed(p, "far") && !shown.contains(&u(74)) && shown.contains(&u(40)));
                }).unwrap();
                pane.update(cx, |p, cx| {
                    assert_eq!(p.unsaved(cx), [at("else")]);
                    assert!(tabs::on_screen(&p.hierarchy, &at("sub")) && p.message.is_none(), "{:?}", p.message);
                    assert_eq!(disk(), was, "nothing is written");
                    // What is changed once the person has agreed is not lost.
                    add(p, 72);
                    p.revert(Lost { here: vec![(at("top"), 0, (0, 0, None), None)], ..Default::default() }, &[], cx).unwrap();
                    add(p, 73);
                }).unwrap();
                until(cx, &|p| p.message.is_some()).await;
                pane.update(cx, |p, cx| {
                    let text = p.sheet().unwrap().doc.text().unwrap();
                    assert!(text.contains(&u(72)) && text.contains(&u(73)) && p.message.take().unwrap().contains("changed meanwhile"));

                    // A copy has what is unsaved, and what it is a copy of is as before.
                    let copy = at("top").with_file_name("copy.kicad_sch");
                    p.save_copy(&copy).unwrap();
                    assert_eq!(std::fs::read_to_string(&copy).unwrap(), text);
                    assert!(p.sheet().unwrap().doc.path() == at("top") && p.sheet().unwrap().doc.dirty() && disk() == was && !copy.with_extension("kicad_pro").exists());
                    assert!(p.save_copy_under("copy".into()).is_err() && p.save_copy(&at("sub")).unwrap_err().contains("is open") && p.save_copy(&copy.with_extension("kicad_pcb")).is_err());
                    assert_eq!(disk(), was);

                    // Nor when another open schematic keeps a sheet that an agent has changed.
                    p.activate_schematic_sync(&at("else"), None).unwrap();
                    p.sheet().unwrap().doc.rewrite("Sheet", &[crate::editors::sexpr::parse(&sheet(14, "both").replace("\"top\"", "\"else\"").replace(&u(1), &u(4))).unwrap()]).unwrap();
                    let project = [field(1, b"else"), field(2, files[0].parent().unwrap().to_str().unwrap().as_bytes())].concat();
                    ask("SaveDocumentToString", field(1, &[vec![8, 1], field(3, &field(2, b"both.kicad_sch")), field(5, &project)].concat()));
                    p.activate_schematic_sync(&at("top"), None).unwrap();
                    delete("both", 60);
                    let agreed = lost(p, cx);
                    let refused = p.revert_agreed(&at("top"), &agreed, cx).unwrap_err();
                    assert!(refused.contains("both.kicad_sch") && p.sheet().unwrap().doc.unsaved_now(), "{refused}");

                    // Nothing goes back when one of them has no file.
                    std::fs::remove_file(at("top")).unwrap();
                    let refused = p.to_revert(&at("top"), &[], cx).err().unwrap();
                    assert!(refused.starts_with("Nothing was reverted"), "{refused}");
                }).unwrap();
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }
}
