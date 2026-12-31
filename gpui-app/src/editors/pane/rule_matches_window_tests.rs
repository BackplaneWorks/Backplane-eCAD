//! Show Matching Items and its way back in a real window, against what KiCad says of the same board and rules.
use super::*;
use core::prelude::v1::test;
use crate::editors::board_setup::{Action, Tab};
use gpui::{AppContext, Application, WindowOptions};
use std::{cell::Cell, rc::Rc};

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("../../../tests/fixtures/real/rule_matches/", $name))
    };
}

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn rules_show_as_many_items_as_in_kicad_11() {
    crate::window_test::on_main(matches_in_a_window)
}

fn matches_in_a_window() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("items.kicad_pcb");
    std::fs::write(&file, fixture!("items.kicad_pcb")).unwrap();
    std::fs::write(file.with_extension("kicad_pro"), "{}").unwrap();
    std::fs::write(file.with_extension("kicad_dru"), fixture!("items.kicad_dru")).unwrap();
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
            // What the dialog says after an action, once the engine has answered.
            let said = async |cx: &mut gpui::AsyncApp, action: Action| {
                pane.update(cx, |p, cx| { p.handle_board_setup(action, cx); cx.notify(); }).unwrap();
                for _ in 0..600 {
                    let s = pane.update(cx, |p, _| p.board_setup.error.clone().map(Err).or(p.board_setup.said.clone().map(Ok))).unwrap();
                    match s {
                        Some(Ok(s)) if s == "Looking\u{2026}" => wait(cx, 10).await,
                        Some(s) => return s,
                        None => wait(cx, 10).await,
                    }
                }
                panic!("no answer in time")
            };
            let look = async |cx: &mut gpui::AsyncApp, what: &str| {
                if std::env::var_os("KB_TEST_LOOK").is_some() {
                    eprintln!("LOOK {what}");
                    wait(cx, 1300).await;
                }
            };
            pane.update(cx, |p, cx| { p.open_board_setup(); p.handle_board_setup(Action::Show(Tab::Rules), cx); cx.notify(); }).unwrap();
            assert_eq!(said(cx, Action::CheckRules).await, Ok("No errors found.".into()));
            let caret = |cx: &mut gpui::AsyncApp, at: usize| pane.update(cx, |p, cx| p.handle_board_setup(Action::Caret { at, keep: false, word: false }, cx)).unwrap();
            caret(cx, 3);
            assert_eq!(said(cx, Action::Matches(None)).await, Err("Place the cursor inside a (rule ...) block to show matching items.".into()));
            let mut looked = 0;
            for line in fixture!("counts.txt").lines().filter(|l| !l.starts_with('#')) {
                let mut words = line.split(' ');
                let (name, count) = (words.next().unwrap(), words.next().unwrap().parse::<usize>().unwrap());
                caret(cx, fixture!("items.kicad_dru").find(&format!("(rule {name}")).unwrap() + 2);
                assert_eq!(said(cx, Action::Matches(None)).await, Ok(format!("Rule '{name}': {count} matching item(s).")));
                let (aside, chosen) = pane.update(cx, |p, _| (p.board_setup.aside, p.sheets[&EditorMode::Pcb].tools.selection.len() + p.sheets[&EditorMode::Pcb].children.len())).unwrap();
                assert_eq!(aside, count > 0, "{name}");
                assert!(chosen <= count && (count == 0 || chosen > 0), "{name}: {chosen} of {count} chosen");
                if name == "r075" {
                    assert_eq!(chosen, 4, "four cells of one table");
                    pane.update(cx, |p, _| {
                        let sheet = &p.sheets[&EditorMode::Pcb];
                        assert_eq!(sheet.scene.selected.len(), 4, "four cells selected on canvas");
                        assert!(sheet.scene.selection_bounds().is_some(), "selected cells have canvas bounds for zoom");
                    }).unwrap();
                }
                if name == "r019" {
                    // Nine holes, all to be seen.
                    assert_eq!(chosen, 9);
                    // Vias light up, holes of pads are outlined.
                    pane.update(cx, |p, _| {
                        let sheet = &p.sheets[&EditorMode::Pcb];
                        let whole = sheet.scene.selected.len();
                        assert!(whole > 0 && whole < 9, "{whole} lit");
                        assert_eq!(sheet.scene.overlay.iter().filter(|i| i.color == CHILD).count(), 9 - whole);
                    }).unwrap();
                    look(cx, "matches").await;
                }
                // Escape comes back to the dialog and leaves it open.
                pane.update(cx, |p, cx| { if aside { p.setup_key("escape", false, false, None, cx); } assert!(p.board_setup.is_open && !p.board_setup.aside); }).unwrap();
                looked += 1;
            }
            assert_eq!(looked, 134);
            pane.update(cx, |p, cx| { p.handle_board_setup(Action::Menu(Some([500., 300.])), cx); cx.notify(); }).unwrap();
            wait(cx, 60).await;
            look(cx, "menu").await;
            // Cut and Paste of the menu put back what was there.
            pane.update(cx, |p, cx| {
                let was = p.board_setup.rules.text.clone();
                for key in ["a", "x"] { p.handle_board_setup(Action::Press(key), cx); }
                assert_eq!(p.board_setup.rules.text, "");
                p.handle_board_setup(Action::Press("v"), cx);
                assert_eq!(p.board_setup.rules.text, was);
                for more in [true, true, false] { p.handle_board_setup(Action::Letters(more), cx); }
                // A page of rules asks about one of its own, also when it is not saved.
                p.handle_board_setup(Action::Show(Tab::Rule(0)), cx);
            }).unwrap();
            wait(cx, 60).await;
            look(cx, "page").await;
            assert_eq!(said(cx, Action::Matches(Some(33))).await, Ok("Rule 'r033': 7 matching item(s).".into()));
            pane.update(cx, |p, cx| {
                p.handle_board_setup(Action::Return, cx);
                p.handle_board_setup(Action::Show(Tab::Rules), cx);
                p.handle_board_setup(Action::Press("a"), cx);
                p.board_setup.paste("(version 1)\n(rule a (condition \"A.Nope == 1\") (constraint clearance (min 1mm)))\n");
            }).unwrap();
            assert!(said(cx, Action::CheckRules).await.unwrap_err().starts_with("Line 2: "));
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(done.get(), "the window closed early");
}
