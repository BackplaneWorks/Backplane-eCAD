use super::*;
use core::prelude::v1::test;
use gpui::{AppContext, Application, WindowOptions};
use std::cell::Cell;

fn wait_ready(p: &KicadBloodPane, mode: EditorMode) -> bool {
    p.sheets.contains_key(&mode) && p.loading.is_none()
}

/// The board of a small design in one window and its schematic in another: edits, history and the unsaved mark
/// are shared, the window closes on its own, and all go with the main one.
#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn a_design_in_two_windows_is_one_document() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample/carrier");
    for e in ["kicad_pcb", "kicad_pro", "kicad_sch"] {
        let f = from.join("carrier").with_extension(e);
        if f.is_file() {
            std::fs::copy(&f, dir.join("carrier").with_extension(e)).unwrap();
        }
    }
    let sheet = dir.join("carrier.kicad_sch");
    if !sheet.is_file() {
        std::fs::write(&sheet, r#"(kicad_sch (version 20250114) (generator "eeschema") (uuid "00000000-0000-0000-0000-000000000001") (paper "A4") (lib_symbols) (sheet_instances (path "/" (page "1"))))"#).unwrap();
    }
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let board = dir.join("carrier.kicad_pcb");
        let path = board.clone();
        let window = cx
            .open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(path), socket: None, timings: false }, window, cx))
            })
            .unwrap();
        cx.spawn(async move |cx| {
            let main = window.update(cx, |_, _, cx| cx.entity()).unwrap();
            let until = async |cx: &mut gpui::AsyncApp, what: &str, ready: &dyn Fn(&mut App) -> bool| {
                for _ in 0..100 {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    if cx.update(|cx| ready(cx)).unwrap() {
                        return;
                    }
                }
                panic!("not in time: {what}");
            };
            let m = main.clone();
            until(cx, "the board", &|cx| wait_ready(m.read(cx), EditorMode::Pcb)).await;

            // The same board again, in another window.
            window.update(cx, |p, _, cx| p.open_in_window(Beside::Same, cx)).unwrap().unwrap();
            let m = main.clone();
            until(cx, "a second window with the board", &|cx| cx.windows().len() == 2 && m.read(cx).other_panes().first().is_some_and(|p| wait_ready(p.read(cx), EditorMode::Pcb))).await;
            let other = cx.update(|cx| main.read(cx).other_panes().remove(0)).unwrap();
            let there = cx.update(|cx| main.read(cx).group.windows()[0].handle).unwrap();
            assert!(there != window.into());

            // An edit there is an edit here, with one history.
            let (id, was) = other.update(cx, |p, cx| {
                let sheet = p.sheet().unwrap();
                let id = sheet.footprint("R1").unwrap();
                let was = sheet.doc.properties(id).unwrap();
                p.apply(&[Edit::Move { ids: vec![id], delta: [1., 0.] }]).unwrap();
                p.sync();
                cx.notify();
                (id, was)
            }).unwrap();
            let (m, before) = (main.clone(), was.clone());
            until(cx, "the edit in the main window", &|cx| m.update(cx, |p, _| p.sheet().unwrap().doc.properties(id).unwrap() != before)).await;
            assert_eq!(main.update(cx, |p, cx| p.unsaved(cx)).unwrap(), [board.clone()]);
            window.update(cx, |p, window, cx| p.run(Command::Undo, window, cx)).unwrap();
            let (o, before) = (other.clone(), was.clone());
            until(cx, "undo in the other window", &|cx| o.update(cx, |p, _| p.sheet().unwrap().doc.properties(id).unwrap() == before)).await;

            // Two windows and a split in the second: the keyboard goes where it is sent.
            there.update(cx, |_, window, cx| other.update(cx, |p, cx| p.show_beside(Beside::Same, false, window, cx))).unwrap().unwrap();
            let m = main.clone();
            until(cx, "a split in the second window", &|cx| m.read(cx).group.windows()[0].leaves().len() == 2).await;
            assert!(!main.update(cx, |p, _| p.group.is_cut()).unwrap(), "the main window is not split");

            // Its schematic in a third.
            window.update(cx, |p, _, cx| p.open_in_window(Beside::Partner(EditorMode::Schematic), cx)).unwrap().unwrap();
            let m = main.clone();
            until(cx, "the schematic in a window", &|cx| cx.windows().len() == 3 && m.read(cx).other_panes().iter().any(|p| wait_ready(p.read(cx), EditorMode::Schematic))).await;

            // The board stays open in the main window, so nothing is asked, and both panes go.
            cx.update(|cx| {
                let group = main.read(cx).group.clone();
                group.close_window(&group.windows()[0].clone(), cx);
            }).unwrap();
            let m = main.clone();
            until(cx, "the second window closed", &|cx| cx.windows().len() == 2 && m.read(cx).group.windows().len() == 1 && m.read(cx).other_panes().len() == 1).await;
            assert!(main.update(cx, |p, _| p.group.shows(p.id())).unwrap());

            // The rest goes with the main window, also while something still holds its pane, as `m` does here.
            drop((main, other));
            // On Linux the app ends with its last window, so what comes after may not run.
            cx.update(|cx| {
                cx.on_window_closed(move |cx| {
                    if cx.windows().is_empty() {
                        ended.set(true);
                    }
                })
                .detach()
            })
            .unwrap();
            window.update(cx, |_, window, _| window.remove_window()).unwrap();
            until(cx, "all windows closed", &|cx| cx.windows().is_empty()).await;
            cx.update(|cx| cx.quit()).unwrap();
        })
        .detach();
    });
    assert!(done.get(), "the check did not finish");
}

/// A multi-board system moves out of the main window and back with its unsaved changes, being one view.
#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn a_guest_moves_between_windows() {
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample");
        let system = std::fs::read_dir(&sample).unwrap().flatten().map(|f| f.path()).find(|p| p.extension().is_some_and(|e| e == "kicad_mbsch")).unwrap();
        let window = cx
            .open_window(WindowOptions::default(), |window, cx| cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: None, socket: None, timings: false }, window, cx)))
            .unwrap();
        cx.spawn(async move |cx| {
            let later = async |cx: &mut gpui::AsyncApp| cx.background_executor().timer(Duration::from_millis(300)).await;
            later(cx).await;
            window.update(cx, |p, window, cx| p.show_beside(Beside::File(system.clone(), None), false, window, cx)).unwrap().unwrap();
            later(cx).await;
            let (group, id) = window.update(cx, |p, _, _| (p.group.clone(), p.group.guests()[0].id())).unwrap();
            assert!(group.is_cut() && !group.is_apart(id));
            window.update(cx, |p, _, cx| p.move_guest(id, cx)).unwrap();
            later(cx).await;
            assert!(!group.is_cut() && group.is_apart(id) && cx.update(|cx| cx.windows().len()).unwrap() == 2);
            // Asked for again it comes to the front, and is not opened twice.
            window.update(cx, |p, _, cx| p.open_in_window(Beside::File(system.clone(), None), cx)).unwrap().unwrap();
            later(cx).await;
            assert_eq!((group.guests().len(), group.windows().len()), (1, 1));
            window.update(cx, |p, _, cx| p.move_guest(id, cx)).unwrap();
            later(cx).await;
            assert!(group.is_cut() && !group.is_apart(id) && group.guests()[0].id() == id && cx.update(|cx| cx.windows().len()).unwrap() == 1);
            ended.set(true);
            cx.update(|cx| cx.quit()).unwrap();
        })
        .detach();
    });
    assert!(done.get(), "the check did not finish");
}

/// A host moves the main pane to another window of its own, closing the old one first. The split and the schematic
/// that the host has in a further window both stay, and the schematic's changes with them.
#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn a_host_moves_the_main_pane_and_keeps_the_others() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample/carrier");
    std::fs::copy(from.join("carrier.kicad_pcb"), dir.join("carrier.kicad_pcb")).unwrap();
    std::fs::write(dir.join("carrier.kicad_sch"), r#"(kicad_sch (version 20250114) (generator "eeschema") (uuid "00000000-0000-0000-0000-000000000001") (paper "A4") (lib_symbols) (sheet_instances (path "/" (page "1"))))"#).unwrap();
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let (board, sheet) = (dir.join("carrier.kicad_pcb"), dir.join("carrier.kicad_sch"));
        let made = Rc::new(std::cell::RefCell::new(None));
        let keep = made.clone();
        let first = cx
            .open_window(WindowOptions::default(), |window, cx| {
                let pane = cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(board), socket: None, timings: false }, window, cx));
                keep.replace(Some(pane.clone()));
                cx.new(|_| Shows(pane))
            })
            .unwrap();
        let main = made.take().unwrap();
        cx.spawn(async move |cx| {
            let until = async |cx: &mut gpui::AsyncApp, what: &str, ready: &dyn Fn(&mut App) -> bool| {
                for _ in 0..100 {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    if cx.update(|cx| ready(cx)).unwrap() {
                        return;
                    }
                }
                panic!("not in time: {what}");
            };
            let m = main.clone();
            until(cx, "the board", &|cx| wait_ready(m.read(cx), EditorMode::Pcb)).await;
            first.update(cx, |_, window, cx| m.update(cx, |p, cx| p.show_beside(Beside::Same, false, window, cx))).unwrap().unwrap();
            let own = cx
                .update(|cx| {
                    cx.open_window(WindowOptions::default(), |window, cx| {
                        let pane = main.update(cx, |p, cx| p.open_apart(sheet.clone(), window, cx)).unwrap();
                        cx.new(|_| Shows(pane))
                    })
                })
                .unwrap()
                .unwrap();
            let group = main.update(cx, |p, _| p.group.clone()).unwrap();
            let schematic = group.hosted()[0].clone();
            let s = schematic.clone();
            until(cx, "the schematic", &|cx| wait_ready(s.read(cx), EditorMode::Schematic)).await;
            let list = cx.update(|cx| group.windows_json(cx)).unwrap();
            assert_eq!((list["windows"].as_array().unwrap().len(), &list["windows"][1]["host"], &list["windows"][1]["panes"][0]["shows"]), (2, &json!(true), &json!("schematic")));

            // Asked from the main window, the keyboard goes to the pane in the other.
            first.update(cx, |_, window, cx| group.focus(schematic.entity_id(), window, cx)).unwrap();
            let (g, s) = (group.clone(), schematic.clone());
            until(cx, "the keyboard in the schematic", &|cx| {
                g.active.get() == s.entity_id() && own.update(cx, |_, window, cx| s.read(cx).focus.is_focused(window)).unwrap()
            }).await;
            schematic.update(cx, |p, cx| {
                let label = crate::editors::sexpr::parse(r#"(label "KEPT" (at 50 30 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "71000000-0000-4000-8000-000000000030"))"#).unwrap();
                p.sheet().unwrap().doc.rewrite("Label", &[label]).unwrap();
                cx.notify();
            }).unwrap();

            first.update(cx, |_, window, _| window.remove_window()).unwrap();
            cx.background_executor().timer(Duration::from_millis(50)).await;
            let pane = main.clone();
            let second = cx.update(|cx| cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Shows(pane)))).unwrap().unwrap();
            cx.background_executor().timer(Duration::from_millis(1200)).await;
            assert!(group.is_cut() && group.hosted().len() == 1, "the panes stay with the one that moved");
            assert!(group.home() == Some(second.into()));

            // `window.close` asks the host, which puts it back.
            let asked = Rc::new(Cell::new(false));
            let heard = asked.clone();
            cx.update(|cx| cx.subscribe(&schematic, move |_, _: &super::super::tabs::Leaves, _| heard.set(true)).detach()).unwrap();
            schematic.update(cx, |_, cx| cx.emit(super::super::tabs::Leaves)).unwrap();
            assert!(asked.get());
            second.update(cx, |_, window, cx| KicadBloodPane::dock(&main, &schematic, window, cx)).unwrap();
            own.update(cx, |_, window, _| window.remove_window()).unwrap();
            let (g, m) = (group.clone(), main.clone());
            until(cx, "the schematic is back", &|cx| g.hosted().is_empty() && m.read(cx).mode() == EditorMode::Schematic).await;
            assert!(main.update(cx, |p, _| p.sheet().unwrap().doc.text().unwrap().contains("KEPT")).unwrap());

            ended.set(true);
            cx.update(|cx| cx.quit()).unwrap();
        })
        .detach();
    });
    assert!(done.get(), "the check did not finish");
}
