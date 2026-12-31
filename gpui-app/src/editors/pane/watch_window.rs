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
