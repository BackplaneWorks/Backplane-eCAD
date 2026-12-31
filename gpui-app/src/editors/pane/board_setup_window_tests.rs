//! Board Setup and Schematic Setup in a real window: every page is drawn, and its ways out work.
use super::*;
use core::prelude::v1::test;
use crate::editors::{board_setup::{Action, Tab, Table}, sexpr};
use gpui::{AppContext, Application, WindowOptions};
use std::{cell::Cell, rc::Rc};

const BOARD: &str = r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4")
    (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user))
    (setup (pad_to_mask_clearance 0))
    (gr_line (start 90 90) (end 120 90) (stroke (width 0.2) (type dash)) (layer "F.SilkS") (uuid "c0000000-0000-4000-8000-000000000001")))"#;

const PROJECT: &str = r#"{ "net_settings": { "classes": [
    { "name": "Default", "priority": 2147483647, "clearance": 0.2, "track_width": 0.2, "via_diameter": 0.6, "via_drill": 0.3 },
    { "name": "Power", "priority": 0, "track_width": 0.5, "pcb_color": "rgb(200, 60, 60)" } ] } }"#;
/// How many pages of constraint rules there are.
const RULE_PAGES: usize = 30;

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn board_setup_draws_every_page() {
    crate::window_test::on_main(every_page_in_a_window)
}

fn every_page_in_a_window() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("setup.kicad_pcb");
    std::fs::write(&file, BOARD).unwrap();
    std::fs::write(file.with_extension("kicad_pro"), PROJECT).unwrap();
    std::fs::write(file.with_extension("kicad_dru"), "(version 2)\n(rule \"HV\" (condition \"A.NetClass == 'Power'\") (constraint clearance (min 1mm)))\n(rule \"holes\" (constraint hole_size (min 0.3mm)))\n").unwrap();
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let made = Rc::new(std::cell::RefCell::new(None));
        let (keep, path) = (made.clone(), file.clone());
        cx.open_window(WindowOptions::default(), |window, cx| {
            let pane = cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(path), socket: None, timings: false }, window, cx));
            keep.replace(Some(pane.clone()));
            cx.new(|_| Shows(pane))
        }).unwrap();
        let pane = made.take().unwrap();
        cx.spawn(async move |cx| {
            let wait = async |cx: &mut gpui::AsyncApp, ms| cx.background_executor().timer(Duration::from_millis(ms)).await;
            for n in 0.. {
                wait(cx, 50).await;
                if pane.update(cx, |p, _| p.sheets.contains_key(&EditorMode::Pcb) && p.loading.is_none()).unwrap() {
                    break;
                }
                assert!(n < 200, "the board did not open in time");
            }
            pane.update(cx, |p, cx| { p.open_board_setup(); cx.notify(); }).unwrap();
            let looks = std::env::var_os("KB_TEST_LOOK").is_some();
            // Something on each page that starts empty.
            pane.update(cx, |p, cx| {
                for table in [Table::Profile, Table::Lane(0), Table::Hop(0), Table::SheetClass, Table::Assign, Table::When(0)] {
                    p.handle_board_setup(Action::Add(table), cx);
                    assert_eq!(p.board_setup.error, None, "{table:?}");
                }
            }).unwrap();
            let tabs = [Tab::Stackup, Tab::Layers, Tab::Limits, Tab::Classes, Tab::Sizes, Tab::Stacks, Tab::Dimensions, Tab::Teardrops, Tab::Zones, Tab::Severity, Tab::Rules, Tab::Text, Tab::Format, Tab::Mask, Tab::Meanders, Tab::Profiles, Tab::Components, Tab::Import];
            for tab in tabs.into_iter().chain((0..RULE_PAGES).map(Tab::Rule)) {
                pane.update(cx, |p, cx| p.handle_board_setup(Action::Show(tab), cx)).unwrap();
                wait(cx, 60).await;
                assert!(pane.update(cx, |p, _| p.board_setup.is_open && p.board_setup.tab == tab && p.board_setup.error.is_none()).unwrap(), "{tab:?}");
                if looks && !matches!(tab, Tab::Rule(n) if n > 0 && n != 12 && n != 29) {
                    eprintln!("LOOK {tab:?}");
                    wait(cx, 1300).await;
                }
            }
            // A way out: closed only when nothing would be lost.
            let leave = |cx: &mut gpui::AsyncApp| pane.update(cx, |p, cx| {
                p.handle_board_setup(Action::Elsewhere("tools.text_variables"), cx);
                (p.board_setup.is_open, p.board_setup.error.is_some())
            }).unwrap();
            assert_eq!(leave(cx), (true, true));
            pane.update(cx, |p, cx| { p.open_board_setup(); cx.notify(); }).unwrap();
            assert_eq!(leave(cx), (false, false));
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(done.get(), "the window closed early");
}

const SHEET: &str = r#"(kicad_sch (version 20260101) (generator "eeschema") (uuid "10000000-0000-4000-8000-000000000001") (paper "A4") (lib_symbols)
    (wire (pts (xy 50 50) (xy 70 50)) (stroke (width 0) (type default)) (uuid "10000000-0000-4000-8000-000000000002"))
    (sheet_instances (path "/" (page "1")))
    (net_chain "CLK" (from "U1" "1") (to "U2" "3") (net_class "Power") (color 200 60 60 1) (nets "/CLK_IN" "/CLK_OUT")) (net_chain "DATA" (from "U1" "2") (to "U2" "4") (nets "/D")))"#;
const SHEET_PROJECT: &str = r##"{ "net_settings": { "classes": [
    { "name": "Default", "priority": 2147483647, "wire_width": 6, "bus_width": 12 },
    { "name": "Power", "priority": 0, "wire_width": 12, "schematic_color": "rgb(200, 60, 60)", "line_style": 1 } ],
    "netclass_patterns": [{ "netclass": "Power", "pattern": "V*" }], "net_chain_classes": { "CLK": "Fast" } },
    "schematic": { "drawing": { "field_names": [{ "name": "MPN", "visible": false, "url": false }, { "name": "Supplier link", "visible": false, "url": true }] },
    "bus_aliases": { "SPI": ["SCK", "MOSI", "MISO"], "MEM": ["A[0..15]", "D[0..7]"] }, "bom_presets": [{ "name": "By value" }], "bom_fmt_presets": [{ "name": "Semicolons" }] } }"##;

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn schematic_setup_draws_every_page() {
    crate::window_test::on_main(sheet_pages_in_a_window)
}

fn sheet_pages_in_a_window() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("setup.kicad_sch");
    std::fs::write(&file, SHEET).unwrap();
    std::fs::write(file.with_extension("kicad_pro"), SHEET_PROJECT).unwrap();
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let made = Rc::new(std::cell::RefCell::new(None));
        let (keep, path) = (made.clone(), file.clone());
        cx.open_window(WindowOptions::default(), |window, cx| {
            let pane = cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(path), socket: None, timings: false }, window, cx));
            keep.replace(Some(pane.clone()));
            cx.new(|_| Shows(pane))
        }).unwrap();
        let pane = made.take().unwrap();
        cx.spawn(async move |cx| {
            let wait = async |cx: &mut gpui::AsyncApp, ms| cx.background_executor().timer(Duration::from_millis(ms)).await;
            for n in 0.. {
                wait(cx, 50).await;
                if pane.update(cx, |p, _| p.sheets.contains_key(&EditorMode::Schematic) && p.loading.is_none()).unwrap() {
                    break;
                }
                assert!(n < 200, "the schematic did not open in time");
            }
            pane.update(cx, |p, cx| { p.open_schematic_setup().unwrap(); cx.notify(); }).unwrap();
            let looks = std::env::var_os("KB_TEST_LOOK").is_some();
            for tab in [Tab::SheetFormat, Tab::Annotation, Tab::FieldNames, Tab::BomPresets, Tab::Severity, Tab::Compare, Tab::PinMap, Tab::Classes, Tab::Aliases, Tab::Chains, Tab::Import] {
                pane.update(cx, |p, cx| p.handle_board_setup(Action::Show(tab), cx)).unwrap();
                wait(cx, 60).await;
                assert!(pane.update(cx, |p, _| p.board_setup.is_open && p.board_setup.tab == tab && p.board_setup.error.is_none()).unwrap(), "{tab:?}");
                if looks {
                    eprintln!("LOOK {tab:?}");
                    wait(cx, 1300).await;
                }
            }
            // A chain goes from the root sheet, its class from the project, and Undo brings the chain back.
            let chains = |p: &mut KicadBloodPane| p.schematic_root_net_chains_text().unwrap().matches("(net_chain ").count();
            pane.update(cx, |p, cx| {
                p.handle_board_setup(Action::Remove(Table::Chain, 0), cx);
                p.handle_board_setup(Action::Save, cx);
                assert_eq!((p.board_setup.error.clone(), p.board_setup.is_open), (None, false));
                assert_eq!(chains(p), 1);
                p.sheet().unwrap().doc.undo().unwrap();
                assert_eq!(chains(p), 2);
                // Also when none is left.
                p.open_schematic_setup().unwrap();
                p.handle_board_setup(Action::Remove(Table::Chain, 0), cx);
                p.handle_board_setup(Action::Remove(Table::Chain, 0), cx);
                p.handle_board_setup(Action::Save, cx);
                assert_eq!((p.board_setup.error.clone(), p.board_setup.is_open, chains(p)), (None, false, 0));
                p.sheet().unwrap().doc.undo().unwrap();
                assert_eq!(chains(p), 2);
            }).unwrap();
            let project: serde_json::Value = serde_json::from_slice(&std::fs::read(file.with_extension("kicad_pro")).unwrap()).unwrap();
            assert_eq!(project["net_settings"]["net_chain_classes"], serde_json::json!({}));
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(done.get(), "the window closed early");
}

const PLACED: &str = r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "20000000-0000-4000-8000-000000000001") (paper "A4")
    (lib_symbols (symbol "Device:R" (property "Reference" "R" (at 0 0 0)) (property "Value" "R" (at 0 0 0)) (symbol "R_1_1" (rectangle (start -1 -2) (end 1 2) (stroke (width 0) (type default)) (fill (type none))) (pin passive line (at 0 5 270) (length 3) (name "~" (effects (font (size 1 1)))) (number "1" (effects (font (size 1 1))))))))
    (symbol (lib_id "Device:R") (at 50 50 0) (unit 1) (uuid "20000000-0000-4000-8000-000000000002")
        (property "Reference" "R1" (at 52 49 0) (effects (font (size 1.27 1.27)))) (property "Value" "10k" (at 52 51 0) (effects (font (size 1.27 1.27))))
        (property "Order" "buy ${MPN}${NOPE}" (at 52 53 0) (effects (font (size 1.27 1.27))))
        (instances (project "placed" (path "/20000000-0000-4000-8000-000000000001" (reference "R1") (unit 1)))))
    (sheet (at 80 80) (size 20 10) (stroke (width 0.1) (type solid)) (fill (color 0 0 0 0)) (uuid "20000000-0000-4000-8000-000000000003")
        (property "Sheetname" "Channel 1" (at 80 79 0) (effects (font (size 1.27 1.27)))) (property "Sheetfile" "channel.kicad_sch" (at 80 91 0) (effects (font (size 1.27 1.27))))
        (property "Reference Suffix" "_A" (at 80 93 0) (effects (font (size 1.27 1.27))))
        (instances (project "placed" (path "/20000000-0000-4000-8000-000000000001" (page "2")))))
    (sheet_instances (path "/" (page "1"))))"#;

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn symbols_and_sheets_follow_schematic_setup() {
    crate::window_test::on_main(symbols_and_sheets_in_a_window)
}

fn symbols_and_sheets_in_a_window() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("placed.kicad_sch");
    std::fs::write(&file, PLACED).unwrap();
    std::fs::write(file.with_file_name("channel.kicad_sch"), r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "20000000-0000-4000-8000-000000000004") (paper "A4") (lib_symbols))"#).unwrap();
    let project = |next: bool| serde_json::json!({ "meta": { "version": 3 }, "schematic": { "annotation": { "increment_pasted_suffix": next }, "drawing": { "default_text_size": 100.0,
        "field_names": [{ "name": "MPN", "visible": false, "url": false }, { "name": "Stock", "visible": true, "url": false }, { "name": "reference", "visible": true, "url": false }] } } }).to_string();
    std::fs::write(file.with_extension("kicad_pro"), project(true)).unwrap();
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let made = Rc::new(std::cell::RefCell::new(None));
        let (keep, path) = (made.clone(), file.clone());
        cx.open_window(WindowOptions::default(), |window, cx| {
            let pane = cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(path), socket: None, timings: false }, window, cx));
            keep.replace(Some(pane.clone()));
            cx.new(|_| Shows(pane))
        }).unwrap();
        let pane = made.take().unwrap();
        cx.spawn(async move |cx| {
            for n in 0.. {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                if pane.update(cx, |p, _| p.sheets.contains_key(&EditorMode::Schematic) && p.loading.is_none()).unwrap() {
                    break;
                }
                assert!(n < 200, "the schematic did not open in time");
            }
            pane.update(cx, |p, _| {
                let of = |p: &mut KicadBloodPane, kind: &str| {
                    let sheet = p.sheet().unwrap();
                    let scene = sheet.doc.scene().unwrap();
                    scene.items().iter().map(|i| i.id).find(|id| sheet.doc.kind(*id).is_ok_and(|k| k.0 == kind)).unwrap()
                };
                let words = |p: &mut KicadBloodPane| {
                    let sheet = p.sheet().unwrap();
                    let scene = sheet.doc.scene().unwrap();
                    let field = sheet.doc.hits_seen([52., 53.], 0.6, &scene).unwrap().into_iter().find(|id| sheet.doc.kind(*id).is_ok_and(|k| k.0 == "text")).unwrap();
                    sheet.doc.said(&[field]).unwrap()
                };
                let part = of(p, "symbol");
                // What the symbol could have but has not says nothing. Any other name stays to be seen.
                assert!(words(p).contains("buy ${NOPE}"), "{}", words(p));
                p.sheet().unwrap().tools.selection = [part].into();
                let rows = p.own_rows();
                let at = |name: &str| rows.iter().position(|r| r.0 == name).unwrap_or_else(|| panic!("{name} in {rows:?}"));
                assert_eq!((at("MPN"), at("Stock"), rows[at("MPN")].1.as_str()), (at("Order") + 1, at("Order") + 2, ""));
                assert!(!rows.iter().any(|r| r.0 == "reference"));
                let set = |key: &str, value: &str| (part, key.to_owned(), value.to_owned());
                p.apply(&[Edit::SetProperties { changes: vec![set("MPN", "RC-0603"), set("Stock", "12")] }]).unwrap();
                let text = p.sheet().unwrap().doc.text().unwrap();
                let field = |name: &str| sexpr::parse(&text).unwrap().all("symbol").next().unwrap().all("property").find(|f| f.arg(0) == name).unwrap().compact();
                assert_eq!(field("MPN"), r#"(property "MPN" "RC-0603" (at 50 50 0) (hide yes) (effects (font (size 2.54 2.54))))"#);
                assert_eq!(field("Stock"), r#"(property "Stock" "12" (at 50 50 0) (effects (font (size 2.54 2.54))))"#);
                let part = of(p, "symbol");
                assert!(words(p).contains("buy RC-0603${NOPE}"), "{}", words(p));
                assert!(p.sheet().unwrap().doc.apply(&Edit::SetProperty { id: part, key: "Typo".into(), value: "x".into() }).is_err());

                // A sheet that is duplicated or pasted takes the next suffix, name and page.
                let sheets = |p: &mut KicadBloodPane| {
                    let tree = sexpr::parse(&p.sheet().unwrap().doc.text().unwrap()).unwrap();
                    let mut all: Vec<[String; 3]> = tree.all("sheet").map(|s| {
                        let of = |name: &str| s.all("property").find(|f| f.arg(0) == name).unwrap().arg(1);
                        [of("Sheetname"), of("Reference Suffix"), s.at(&["instances", "project", "path", "page"]).unwrap().arg(0)]
                    }).collect();
                    all.sort();
                    all
                };
                let first = of(p, "sheet");
                p.apply(&[Edit::Duplicate { ids: vec![first], delta: [30., 0.], numbers: None }]).unwrap();
                let [one, two, three] = [["Channel 1", "_A", "2"], ["Channel 2", "_B", "3"], ["Channel 3", "_C", "4"]].map(|s| s.map(str::to_owned));
                assert_eq!(sheets(p), [one.clone(), two.clone()]);
                let first = of(p, "sheet");
                let clip = p.sheet().unwrap().doc.copy_out(&[first], [80., 80.]).unwrap();
                p.apply(&[Edit::Paste { text: clip.clone(), from: [80., 80.], to: [80., 120.], numbers: None }]).unwrap();
                assert_eq!(sheets(p), [one.clone(), two.clone(), three]);
                p.sheet().unwrap().doc.undo().unwrap();
                // Unless the project says that it keeps the one it had.
                std::fs::write(file.with_extension("kicad_pro"), project(false)).unwrap();
                p.apply(&[Edit::Paste { text: clip, from: [80., 80.], to: [80., 120.], numbers: None }]).unwrap();
                let pasted = sheets(p);
                assert_eq!(pasted.iter().filter(|s| s[1] == "_A" || s[1] == "_B").count(), 3, "{pasted:?}");
                assert!(!pasted.iter().any(|s| s[1] == "_C"));
            }).unwrap();
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(done.get(), "the window closed early");
}
