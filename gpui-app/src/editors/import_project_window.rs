//! Exercise both native pickers, a preview report, and the import it describes.
use super::*;
use core::prelude::v1::test;
use gpui::{Application, WindowOptions};
use std::{cell::Cell, time::Duration};

#[test]
#[ignore = "interactive desktop, native CLI and foreign project fixture (scripts/test-import-window.py)"]
fn import_project_window() {
    crate::window_test::on_main(run_window)
}

fn run_window() {
    let file = PathBuf::from(std::env::var_os("ECAD_IMPORT_FILE").unwrap());
    let folder = PathBuf::from(std::env::var_os("ECAD_IMPORT_FOLDER").unwrap());
    let report = folder.join("import-report.txt");
    let complete = Rc::new(Cell::new(false));
    let done = complete.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let events = crate::nng::events::Teller::new(Default::default());
        let window = cx.open_window(WindowOptions::default(), |_, cx| {
            cx.new(|cx| ImportProject::new(Theme::default(), Rc::new(move |title, _| {
                Some(events.job(None, title, true))
            }), cx))
        }).unwrap();
        cx.spawn(async move |cx| {
            let wait = async |cx: &mut gpui::AsyncApp, what: &str, ready: &dyn Fn(&ImportProject) -> bool| {
                for _ in 0..1200 {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    if window.update(cx, |view, _, _| {
                        if let Some((true, why)) = &view.message { panic!("{what} failed: {why}"); }
                        ready(view)
                    }).unwrap() { return; }
                }
                panic!("Timed out waiting for {what}");
            };
            cx.background_executor().timer(Duration::from_millis(300)).await;
            window.update(cx, |view, window, cx| view.browse(Field::File, window, cx)).unwrap();
            wait(cx, "input file", &|v| v.files.contains(&file)).await;
            window.update(cx, |view, window, cx| view.browse(Field::Folder, window, cx)).unwrap();
            wait(cx, "destination", &|v| v.picked.as_ref() == Some(&folder)).await;
            window.update(cx, |view, _, cx| view.go(cx)).unwrap();
            wait(cx, "preview", &|v| matches!(&v.step, Step::Look(l) if !l.found.is_empty())).await;
            let (description, to) = window.update(cx, |view, _, cx| {
                let Step::Look(look) = &view.step else { unreachable!() };
                let info = look.found[0].about.clone();
                view.save_report(cx);
                (info, view.place().unwrap())
            }).unwrap();
            wait(cx, "report", &|v| matches!(&v.message, Some((false, s)) if s.starts_with("Report saved"))).await;
            let saved = std::fs::read_to_string(report).unwrap();
            assert!(saved.contains(&description) && saved.contains(&*file.to_string_lossy()));
            window.update(cx, |view, _, cx| view.go(cx)).unwrap();
            wait(cx, "project", &|v| !v.busy()).await;
            let stem = to.join(to.file_name().unwrap());
            assert!(stem.with_extension("kicad_pro").is_file());
            assert!(stem.with_extension("kicad_pcb").is_file() || stem.with_extension("kicad_sch").is_file());
            println!("Imported {description}");
            done.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(complete.get());
}
