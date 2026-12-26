//! Ctrl+S with sheets that only agents changed, on an engine whose save of one sheet takes those below along.
use super::{Application, Duration, EditorMode, Instant, KicadBloodPane, Options, PathBuf, WindowOptions};
use gpui::AppContext as _;
use crate::engine::agents::{self, field};

/// Root is open and changed. Agents changed Mid, and Leaf, which Mid names only in a second file name: the first is
/// the one shown here, the last the one that older engines follow.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn ctrl_s_writes_no_sheet_it_did_not_choose() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let at = |name: &str| dir.join(name).with_extension("kicad_sch");
    let u = |n: u32| format!("50000000-0000-4000-8000-{n:012}");
    let small = "(effects (font (size 1.27 1.27)))";
    let label = move |id: u32| format!(r#"(label "L{id}" (at 50 {id} 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "{}"))"#, u(id));
    let sheet = |id: u32, names: &str, path: String| format!(r#"(sheet (at {id} 50) (size 1 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
        (property "Sheetname" "s{id}" (at 50 49 0) {small}) {names} (instances (project "root" (path "{path}" (page "{id}")))))"#, u(id));
    let file = |key: &str, name: &str| format!(r#"(property "{key}" "{name}.kicad_sch" (at 50 71 0) {small})"#);
    for (id, name, body) in [
        (1, "root", sheet(11, &file("Sheetfile", "mid"), format!("/{}", u(1)))),
        (2, "mid", format!("{} {} {}", label(20), label(21), sheet(12, &format!("{} {}", file("Sheetfile", "other"), file("Sheet file", "leaf")), format!("/{}/{}", u(1), u(11))))),
        (3, "other", String::new()),
        (4, "leaf", label(22)),
    ] {
        std::fs::write(at(name), format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) {body} (embedded_fonts no))"#, u(id))).unwrap();
    }
    std::fs::write(dir.join("root.kicad_pro"), "{}").unwrap();
    let done = std::rc::Rc::new(std::cell::Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        cx.open_window(WindowOptions::default(), |window, cx| {
            let options = Options { started: Instant::now(), path: Some(dir.join("root.kicad_sch")), socket: None, timings: false };
            let host = cx.new(|cx| KicadBloodPane::new(options, window, cx));
            let pane = host.clone();
            cx.spawn(async move |cx| {
                for _ in 0..200 {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    if pane.update(cx, |p, _| p.sheets.contains_key(&EditorMode::Schematic) && p.hierarchy.tree.is_some()).unwrap() {
                        break;
                    }
                }
                pane.update(cx, |p, cx| {
                    let at = |name: &str| dir.join(name).with_extension("kicad_sch");
                    let delete = |file: &str, id: u32| {
                        let document = [vec![8, 1], field(3, &field(2, file.as_bytes()))].concat();
                        let body = [field(1, &field(1, &document)), field(2, &field(1, u(id).as_bytes()))].concat();
                        let command = [field(1, b"type.googleapis.com/kiapi.common.commands.DeleteItems"), field(2, &body)].concat();
                        let request = [field(1, &field(2, b"agent:test")), field(2, &command)].concat();
                        agents::answer(&request, Duration::from_secs(5)).unwrap_or_else(|why| panic!("{file} {id}: {why}"));
                    };
                    let apart = || {
                        let mut apart = crate::engine::unsaved_apart().unwrap();
                        apart.sort();
                        apart
                    };
                    let disk = || ["root", "mid", "other", "leaf"].map(|f| std::fs::read(at(f)).unwrap());
                    let same = |was: &[Vec<u8>; 4]| { let now = disk(); std::array::from_fn::<_, 4, _>(|i| now[i] == was[i]) };
                    p.sheet().unwrap().doc.rewrite("Label", &[crate::editors::sexpr::parse(&label(30)).unwrap()]).unwrap();
                    delete("mid.kicad_sch", 20);
                    delete("leaf.kicad_sch", 22);
                    assert_eq!(apart(), [at("leaf"), at("mid")]);
                    // The first request has started the engine's side.
                    let alone = agents::saves_one_sheet().unwrap();
                    let was = disk();
                    let saved = p.save_behind(cx).and_then(|()| p.settle_saves());
                    if alone {
                        saved.unwrap();
                        assert_eq!(same(&was), [false, false, true, true]);
                        assert_eq!(apart(), [at("leaf")]);
                    } else {
                        let why = saved.expect_err("Leaf would be saved unasked");
                        assert!(why.contains("leaf.kicad_sch") && !why.contains("mid.kicad_sch"), "{why}");
                        assert_eq!(same(&was), [true; 4], "nothing was written");
                        assert!(p.sheet().unwrap().doc.unsaved_now());
                        assert_eq!(apart(), [at("leaf"), at("mid")]);
                    }

                    // With Leaf saved nothing stands in the way.
                    crate::engine::save_apart(&[at("leaf")]).unwrap();
                    delete("mid.kicad_sch", 21);
                    let was = disk();
                    p.save_behind(cx).unwrap();
                    if !alone {
                        // Before an agent can change anything again.
                        assert!(!same(&was)[1], "Mid was left for later");
                    }
                    p.settle_saves().unwrap();
                    assert_eq!(same(&was), [alone, false, true, true]);
                    assert_eq!(apart(), Vec::<PathBuf>::new());
                    assert!(!p.sheet().unwrap().doc.unsaved_now());
                }).unwrap();
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
            host
        }).unwrap();
    });
    assert!(done.get(), "the check did not finish");
}
