//! Force an external replacement between opening the document and preparing its scene.
use super::*;
use core::prelude::v1::test;
use gpui::{AppContext, Application, WindowOptions};
use std::{cell::Cell, rc::Rc, sync::Mutex};

static REPLACE: Mutex<Option<PathBuf>> = Mutex::new(None);

// Unlike the multi-board samples this file already has all of its UUIDs,
// so the loaded document can be compared with the entire file byte for byte.
fn last_version() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ems_line.kicad_pcb")
}

fn sample(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample")
        .join(name).join(format!("{name}.kicad_pcb"))
}

pub(super) fn after_open(file: &Path) {
    let mut job = REPLACE.lock().unwrap();
    if job.as_deref() == Some(file) {
        assert_eq!(std::fs::read(file).unwrap(), std::fs::read(sample("carrier")).unwrap());
        std::fs::copy(last_version(), file).unwrap();
        *job = None;
    }
}

#[test]
#[ignore = "requires a window and the native engine"]
fn third_version_during_host_reload() {
    crate::window_test::on_main(run)
}

/// The whole way of a person whose board somebody else writes: nothing asked for the same bytes, and the bar's three answers.
#[test]
#[ignore = "requires a window and the native engine"]
fn a_conflict_has_ways_out_that_lose_nothing_unasked() {
    crate::window_test::on_main(ways_out)
}

fn ways_out() {
    let tmp = tempfile::tempdir().unwrap();
    let board = tmp.path().canonicalize().unwrap().join("conflict.kicad_pcb");
    std::fs::copy(last_version(), &board).unwrap();
    let first = std::fs::read_to_string(&board).unwrap();
    let theirs = first.replace("(end 14 10) (width 1)", "(end 14 10) (width 2)");
    assert_ne!(theirs, first);
    let file = board.clone();
    with_pane(&file, async move |pane, cx| {
        let replace = |text: &str| {
            let new = board.with_extension("new");
            std::fs::write(&new, text).unwrap();
            std::fs::rename(&new, &board).unwrap();
        };
        let wait = async |ms| cx.background_executor().timer(Duration::from_millis(ms)).await;
        let asked = || pane.update(&mut cx.clone(), |p, cx| p.conflict_bar(cx).is_some()).unwrap();
        let until = async |want: bool| {
            for _ in 0..100 {
                if asked() == want { return }
                wait(50).await;
            }
            panic!("asked: {}", !want);
        };
        // Moves something, and says what the board is then.
        let edit = || pane.update(&mut cx.clone(), |p, _| {
            let doc = &mut p.sheets.get_mut(&EditorMode::Pcb).unwrap().doc;
            let text = doc.text().unwrap();
            let at = text.find("(segment").or_else(|| text.find("(gr_")).unwrap();
            let uuid = text[at..].split("(uuid \"").nth(1).unwrap().split('"').next().unwrap().to_owned();
            let id = doc.find(&uuid).unwrap();
            doc.apply(&Edit::Move { ids: vec![id], delta: [1., 0.] }).unwrap();
            doc.text().unwrap()
        }).unwrap();
        let disk = || std::fs::read_to_string(&board).unwrap();
        let unsaved = || pane.update(&mut cx.clone(), |p, _| p.sheets.get_mut(&EditorMode::Pcb).unwrap().doc.unsaved_now()).unwrap();

        let mine = edit();
        replace(&first);
        wait(2500).await;
        assert!(!asked() && unsaved(), "the same bytes are no conflict");
        pane.update(&mut cx.clone(), |p, cx| p.save_behind(cx)).unwrap().unwrap();
        for _ in 0..100 { if !unsaved() { break } wait(50).await; }
        assert_eq!(disk(), mine);

        // A copy, and then theirs.
        let mine = edit();
        replace(&theirs);
        until(true).await;
        assert!(unsaved() && disk() == theirs);
        pane.update(&mut cx.clone(), |p, _| p.save_copy_under("mine".into())).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(board.with_file_name("mine.kicad_pcb")).unwrap(), mine);
        assert!(asked() && disk() == theirs, "the copy answers nothing");
        pane.update(&mut cx.clone(), |p, cx| p.read_back(board.clone(), cx)).unwrap();
        until(false).await;
        for _ in 0..100 { if !unsaved() { break } wait(50).await; }
        assert_eq!(pane.update(&mut cx.clone(), |p, _| p.sheets.get_mut(&EditorMode::Pcb).unwrap().doc.text().unwrap()).unwrap(), theirs);

        // Mine over theirs, written at once.
        let mine = edit();
        replace(&first);
        until(true).await;
        pane.update(&mut cx.clone(), |p, cx| p.overwrite(&board, cx)).unwrap();
        for _ in 0..100 { if disk() == mine { break } wait(50).await; }
        assert!(disk() == mine && !asked());
        for _ in 0..100 { if !unsaved() { break } wait(50).await; }
        assert!(!unsaved());

        // Written again after the question: that is asked about, not overwritten.
        edit();
        replace(&first);
        until(true).await;
        replace(&theirs);
        pane.update(&mut cx.clone(), |p, cx| p.overwrite(&board, cx)).unwrap();
        wait(300).await;
        assert_eq!(disk(), theirs);
        until(true).await;
    });
}

/// A window with a board, for as long as `test` runs.
fn with_pane(board: &Path, test: impl AsyncFnOnce(Entity<KicadBloodPane>, gpui::AsyncApp) + 'static) {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let done = Rc::new(Cell::new(false));
    let (ended, path) = (done.clone(), board.to_owned());
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let made = Rc::new(std::cell::RefCell::new(None));
        let keep = made.clone();
        cx.open_window(WindowOptions::default(), |window, cx| {
            let pane = cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(path), socket: None, timings: false }, window, cx));
            keep.replace(Some(pane.clone()));
            cx.new(|_| Shows(pane))
        }).unwrap();
        let pane = made.take().unwrap();
        cx.spawn(async move |cx| {
            for _ in 0..200 {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                if pane.update(cx, |p, _| p.sheets.contains_key(&EditorMode::Pcb) && p.loading.is_none()).unwrap() { break }
            }
            test(pane, cx.clone()).await;
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(done.get());
}

fn run() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let board = tmp.path().canonicalize().unwrap().join("watched.kicad_pcb");
    std::fs::copy(sample("daughter"), &board).unwrap();
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let made = Rc::new(std::cell::RefCell::new(None));
        let (keep, path) = (made.clone(), board.clone());
        cx.open_window(WindowOptions::default(), |window, cx| {
            let pane = cx.new(|cx| KicadBloodPane::new(Options {
                started: Instant::now(), path: Some(path), socket: None, timings: false,
            }, window, cx));
            keep.replace(Some(pane.clone()));
            cx.new(|_| Shows(pane))
        }).unwrap();
        let pane = made.take().unwrap();
        cx.spawn(async move |cx| {
            for _ in 0..200 {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                if pane.update(cx, |p, _| p.sheets.contains_key(&EditorMode::Pcb) && p.loading.is_none()).unwrap() {
                    break;
                }
            }
            let (client, path) = pane.update(cx, |p, _| {
                let path = p.sheets[&EditorMode::Pcb].doc.path().to_owned();
                *REPLACE.lock().unwrap() = Some(path.clone());
                std::fs::copy(sample("carrier"), &path).unwrap();
                (p.client(), path)
            }).unwrap();
            let reply = cx.background_executor().spawn(async move {
                client.call(IpcCommand::Raw {
                    cmd: "document.reload".into(), params: json!({"kind":1,"path":path,"how":"clean"}),
                }, Duration::from_secs(10))
            }).await.unwrap();
            assert_eq!(reply["status"], 0, "{reply}");
            assert_eq!(reply["result"], RELOADED, "{reply}");
            assert!(REPLACE.lock().unwrap().is_none());
            pane.update(cx, |p, _| {
                let doc = &mut p.sheets.get_mut(&EditorMode::Pcb).unwrap().doc;
                assert_eq!(doc.text().unwrap(), std::fs::read_to_string(last_version()).unwrap());
                assert!(doc.outside().is_none() && !doc.unsaved_now());
            }).unwrap();
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(done.get());
}
