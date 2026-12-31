//! Verify page edits and a fabrication export in the embedded editor.
use super::*;
use core::prelude::v1::test;
use gpui::{AppContext, Application, WindowOptions};
use std::{cell::Cell, rc::Rc};

#[test]
#[ignore = "needs a desktop, KB_TEST_BOARD, the native library and CLI"]
fn project_page_and_odb_window() {
    crate::window_test::on_main(project_in_a_window)
}

fn project_in_a_window() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("setup.kicad_pcb");
    std::fs::copy(std::env::var_os("KB_TEST_BOARD").unwrap(), &file).unwrap();
    let before = std::fs::read(&file).unwrap();
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new()
        .with_assets(crate::ui::icons::Assets)
        .run(move |cx| {
            let made = Rc::new(std::cell::RefCell::new(None));
            let (keep, path) = (made.clone(), file.clone());
            cx.open_window(WindowOptions::default(), |window, cx| {
                let pane = cx.new(|cx| {
                    KicadBloodPane::new(
                        Options {
                            started: Instant::now(),
                            path: Some(path),
                            socket: None,
                            timings: false,
                        },
                        window,
                        cx,
                    )
                });
                keep.replace(Some(pane.clone()));
                cx.new(|_| Shows(pane))
            })
            .unwrap();
            let pane = made.take().unwrap();
            cx.spawn(async move |cx| {
                let wait = async |cx: &mut gpui::AsyncApp, ms| {
                    cx.background_executor()
                        .timer(Duration::from_millis(ms))
                        .await
                };
                for n in 0.. {
                    wait(cx, 50).await;
                    if pane
                        .update(cx, |p, _| {
                            p.sheets.contains_key(&EditorMode::Pcb) && p.loading.is_none()
                        })
                        .unwrap()
                    {
                        break;
                    }
                    assert!(n < 200, "the board did not open in time");
                }
                pane.update(cx, |p, cx| {
                    p.open_page(cx);
                    assert!(p.page_settings.is_some(), "{:?}", p.message);
                    cx.notify();
                })
                .unwrap();
                wait(cx, 180).await;
                pane.update(cx, |p, cx| {
                    let page = p.page_settings.as_mut().unwrap();
                    page.fields[4] = TextBox::line("Page export check".into());
                    p.page_action(Action::Apply, cx);
                    assert!(p.page_settings.is_none());
                    p.save().unwrap();
                })
                .unwrap();
                assert!(
                    std::fs::read_to_string(&file)
                        .unwrap()
                        .contains("Page export check")
                );
                pane.update(cx, |p, cx| {
                    p.sheet().unwrap().doc.undo().unwrap();
                    p.save().unwrap();
                    p.sync();
                    p.ui.export_dialog.is_open = true;
                    cx.notify();
                })
                .unwrap();
                assert!(std::fs::read(&file).unwrap() == before);
                wait(cx, 180).await;
                pane.update(cx, |p, cx| {
                    p.export(ui::ExportFormat::Odb, "out".into(), None, cx)
                })
                .unwrap();
                for n in 0.. {
                    wait(cx, 50).await;
                    if !pane.update(cx, |p, _| p.ui.export_dialog.busy).unwrap() {
                        break;
                    }
                    assert!(n < 900, "ODB++ export timed out");
                }
                let report = pane
                    .update(cx, |p, _| p.ui.export_dialog.last_status.clone())
                    .unwrap();
                let zip = std::fs::read(file.parent().unwrap().join("out/setup-odb.zip"))
                    .unwrap_or_else(|e| panic!("{e}: {report:?}"));
                assert!(zip.starts_with(b"PK\x03\x04"));
                for entry in ["matrix/matrix", "misc/info", "/profile"] {
                    assert!(
                        zip.windows(entry.len()).any(|w| w == entry.as_bytes()),
                        "missing {entry}"
                    );
                }
                assert!(std::fs::read(&file).unwrap() == before);
                ended.set(true);
                cx.update(crate::window_test::finish).unwrap();
            })
            .detach();
        });
    assert!(done.get(), "the window closed early");
}
