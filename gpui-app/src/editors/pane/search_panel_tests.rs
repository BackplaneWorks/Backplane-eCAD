use super::*;
use core::prelude::v1::test;
use gpui::{Application, WindowOptions};
use std::cell::Cell;

#[test]
fn a_range_and_single_rows_are_picked() {
    let mut p = Panel { shown: Rc::new(vec![4, 2, 0, 1, 3]), ..Default::default() };
    p.pick(1, false, false);
    p.pick(3, true, false);
    assert_eq!((*p.picked).clone(), BTreeSet::from([0, 1, 2]));
    p.pick(0, true, false);
    assert_eq!((*p.picked).clone(), BTreeSet::from([2, 4]));
    p.pick(4, false, true);
    p.pick(1, false, true);
    assert_eq!((*p.picked).clone(), BTreeSet::from([3, 4]));
    p.pick(9, false, false);
    assert_eq!(p.picked.len(), 2);
}

fn id(n: u32) -> String {
    format!("90000000-0000-4000-8000-{n:012}")
}
/// A board, and a sheet that is there twice, below its own root.
fn project(dir: &Path) {
    let part = |n: u32, r: &str, x: u32| format!(r#"(footprint "Lib:R" (layer "F.Cu") (uuid "{}") (at {x} 20) (property "Reference" "{r}" (at 0 -2) (layer "F.SilkS") (uuid "{}") (effects (font (size 1 1)))) (property "Value" "4k7" (at 0 2) (layer "F.Fab") (uuid "{}") (effects (font (size 1 1)))) (pad "1" smd rect (at -1 0) (size 1 1) (layers "F.Cu") (net "GND") (uuid "{}")) (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "{r}") (uuid "{}")))"#, id(n), id(n + 1), id(n + 2), id(n + 3), id(n + 4));
    std::fs::write(dir.join("two.kicad_pcb"), format!(r#"(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user) (5 "F.SilkS" user) (35 "F.Fab" user)) (setup) {} {} (group "Both" (uuid "{}") (members "{}" "{}")))"#, part(10, "R1", 10), part(20, "R2", 40), id(30), id(10), id(20))).unwrap();
    std::fs::write(dir.join("two.kicad_pro"), "{}").unwrap();
    let sheet = |n: u32, y: u32, page: u32| format!(r#"(sheet (at 50.8 {y}) (size 25.4 12.7) (stroke (width 0.1) (type solid)) (fill (color 0 0 0 0)) (uuid "{}") (property "Sheetname" "S{page}" (at 50.8 {y} 0) (effects (font (size 1.27 1.27)))) (property "Sheetfile" "part.kicad_sch" (at 50.8 {y} 0) (effects (font (size 1.27 1.27)))) (instances (project "two" (path "/{}" (page "{page}")))))"#, id(n), id(1));
    std::fs::write(dir.join("two.kicad_sch"), format!(r#"(kicad_sch (version 20250114) (generator "eeschema") (generator_version "10.99") (uuid "{}") (paper "A4") (lib_symbols) (label "TOP" (at 25.4 25.4 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "{}")) {} {} (sheet_instances (path "/" (page "1"))))"#, id(1), id(5), sheet(2, 50, 2), sheet(3, 80, 3))).unwrap();
    let copies: String = [(2, "R1"), (3, "R2")].map(|(n, r)| format!(r#"(path "/{}/{}" (reference "{r}") (unit 1))"#, id(1), id(n))).concat();
    std::fs::write(dir.join("part.kicad_sch"), format!(r#"(kicad_sch (version 20250114) (generator "eeschema") (generator_version "10.99") (uuid "{}") (paper "A4") (lib_symbols (symbol "Lib:R" (property "Reference" "R" (at 0 0 0) (effects (font (size 1.27 1.27)))) (property "Value" "R" (at 0 0 0) (effects (font (size 1.27 1.27)))) (symbol "R_1_1" (rectangle (start -1 -2) (end 1 2) (stroke (width 0.2) (type solid)) (fill (type none)))))) (symbol (lib_id "Lib:R") (at 76.2 76.2 0) (unit 1) (exclude_from_sim no) (in_bom no) (on_board yes) (dnp yes) (uuid "{}") (property "Reference" "R1" (at 78 76.2 0) (effects (font (size 1.27 1.27)))) (property "Value" "4k7" (at 78 78 0) (effects (font (size 1.27 1.27)))) (instances (project "two" {copies}))))"#, id(4), id(6))).unwrap();
}

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn what_is_picked_in_the_search_panel_is_selected() {
    crate::window_test::on_main(picking_selects_in_a_window)
}
fn picking_selects_in_a_window() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    project(&dir);
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let made = Rc::new(std::cell::RefCell::new(None));
        let (keep, path) = (made.clone(), dir.join("two.kicad_sch"));
        let window = cx.open_window(WindowOptions::default(), |window, cx| {
            let pane = cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(path), socket: None, timings: false }, window, cx));
            keep.replace(Some(pane.clone()));
            cx.new(|_| Shows(pane))
        }).unwrap();
        let pane = made.take().unwrap();
        cx.spawn(async move |cx| {
            let until = async |cx: &mut gpui::AsyncApp, what: &str, ready: &dyn Fn(&mut KicadBloodPane) -> bool| {
                for _ in 0..200 {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    if pane.update(cx, |p, _| ready(p)).unwrap() {
                        return;
                    }
                }
                let said = pane.update(cx, |p, _| (p.message.clone(), p.search.why.clone(), p.search.shown.len())).unwrap();
                panic!("not in time: {what}, it says {said:?}");
            };
            let table = |p: &KicadBloodPane, tab: Tab| -> Vec<Vec<String>> { p.search.shown.iter().map(|&i| p.search.row(tab, i).unwrap().cells.iter().map(|c| c.shown(crate::engine::LengthUnit::Mm)).collect()).collect() };
            let run = |cx: &mut gpui::AsyncApp, command: Command| window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.run(command, window, cx))).unwrap();
            let press = |cx: &mut gpui::AsyncApp, to: Press| window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.search_press(to, window, cx))).unwrap();
            let key = |cx: &mut gpui::AsyncApp, key: &str, cmd: bool, shift: bool| pane.update(cx, |p, cx| p.search_key(key, cmd, shift, Some(key).filter(|k| k.len() == 1 && !cmd), cx)).unwrap();
            until(cx, "the schematic", &|p| p.sheets.contains_key(&EditorMode::Schematic) && p.loading.is_none()).await;
            run(cx, Command::Search);
            until(cx, "the symbols", &|p| p.search.shown.len() == 2).await;
            pane.update(cx, |p, _| {
                let rows = table(p, Tab::Symbols);
                assert_eq!(rows[0][..6], ["R1", "4k7", "", "2", "76.200 mm", "76.200 mm"]);
                assert_eq!((rows[1][0].as_str(), rows[1][3].as_str()), ("R2", "3"));
                // Simulation, BOM, board, position files, not fitted.
                assert_eq!(rows[0][6..11], ["", "X", "", "", "X"]);
            }).unwrap();
            // Typed, and then with Enter's neighbour to the list: the second copy of the sheet is shown.
            for k in ["r", "2"] {
                assert!(key(cx, k, false, false));
            }
            until(cx, "R2 alone", &|p| p.search.shown.len() == 1).await;
            assert!(key(cx, "down", false, false));
            pane.update(cx, |p, _| {
                assert_eq!(p.message, None);
                let node = p.hierarchy.active_node().unwrap();
                assert!(node.file.ends_with("part.kicad_sch") && node.page == "3", "{node:?}");
                let sheet = p.sheet().unwrap();
                let symbol = sheet.doc.find(&id(6)).unwrap();
                assert!(sheet.tools.selection.contains(&symbol));
            }).unwrap();
            // On two pages at once nothing can be selected.
            key(cx, "f", true, false);
            key(cx, "escape", false, false);
            until(cx, "both again", &|p| p.search.shown.len() == 2).await;
            key(cx, "down", false, false);
            key(cx, "a", true, false);
            pane.update(cx, |p, _| assert!(p.search.picked.len() == 2 && p.sheet().unwrap().tools.selection.is_empty())).unwrap();
            // A change on the sheet is in the list.
            let label = crate::editors::sexpr::parse(&format!(r#"(label "NEW" (at 50.8 40.64 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "{}"))"#, id(7))).unwrap();
            pane.update(cx, |p, _| p.sheet().unwrap().doc.rewrite("Label", &[label]).unwrap()).unwrap();
            press(cx, Press::Tab(Tab::Labels));
            until(cx, "the new label on both pages", &|p| p.search.shown.len() == 3).await;
            pane.update(cx, |p, _| assert_eq!(table(p, Tab::Labels).iter().map(|r| format!("{} {} {}", r[0], r[1], r[2])).collect::<Vec<_>>(), ["Local TOP 1", "Local NEW 2", "Local NEW 3"])).unwrap();
            press(cx, Press::Sort(2));
            press(cx, Press::Sort(2));
            until(cx, "the pages backwards", &|p| table(p, Tab::Labels)[0][2] == "3").await;
            // The board of the project.
            window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.act(UiAction::SwitchMode(EditorMode::Pcb), window, cx))).unwrap();
            until(cx, "the board", &|p| p.mode() == EditorMode::Pcb && p.sheets.contains_key(&EditorMode::Pcb) && p.loading.is_none()).await;
            until(cx, "its footprints", &|p| p.search.shown.len() == 2 && p.search.tab(EditorMode::Pcb) == Some(Tab::Footprints)).await;
            press(cx, Press::Row { at: 1, range: false, turn: false, open: false });
            pane.update(cx, |p, _| {
                assert_eq!((p.message.clone(), table(p, Tab::Footprints)[1][0].as_str()), (None, "R2"));
                let sheet = p.sheet().unwrap();
                let part = sheet.doc.find(&id(20)).unwrap();
                assert_eq!(sheet.tools.selection.iter().copied().collect::<Vec<_>>(), [part]);
                let [l, t, r, b] = sheet.scene.bounds_of(&[part]).unwrap();
                let (at, _) = sheet.view.camera();
                assert!((at[0] - (l + r) / 2.).abs() < 0.01 && (at[1] - (t + b) / 2.).abs() < 0.01, "{at:?}");
            }).unwrap();
            key(cx, "up", false, true);
            pane.update(cx, |p, _| assert_eq!(p.sheet().unwrap().tools.selection.len(), 2)).unwrap();
            pane.update(cx, |p, _| assert_eq!(p.search.copied(Tab::Footprints, crate::engine::LengthUnit::Mm).lines().map(|l| l.split('\t').next().unwrap()).collect::<Vec<_>>(), ["R1", "R2"])).unwrap();
            press(cx, Press::Tab(Tab::Groups));
            until(cx, "the group", &|p| p.search.shown.len() == 1).await;
            pane.update(cx, |p, _| {
                let row = table(p, Tab::Groups).remove(0);
                assert_eq!(row[..2], ["Group", "Both"]);
                assert!(row[2].starts_with("25.") || row[2].starts_with("24."), "{row:?}");
            }).unwrap();
            press(cx, Press::Tab(Tab::Nets));
            until(cx, "the nets", &|p| p.search.shown.len() == 3).await;
            press(cx, Press::Row { at: 0, range: false, turn: false, open: false });
            pane.update(cx, |p, _| assert_eq!(p.ui.layers.highlighted_net.as_deref(), Some("GND"))).unwrap();
            press(cx, Press::Tab(Tab::Ratsnest));
            until(cx, "the net that is open", &|p| p.search.shown.len() == 1).await;
            press(cx, Press::Row { at: 0, range: false, turn: false, open: true });
            pane.update(cx, |p, _| assert!(p.board_setup.is_open && p.board_setup.tab == board_setup::Tab::Classes)).unwrap();
            pane.update(cx, |p, _| p.board_setup.is_open = false).unwrap();
            run(cx, Command::Search);
            pane.update(cx, |p, _| assert!(!p.search.open && !p.search.typing(EditorMode::Pcb))).unwrap();
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(done.get());
}
