//! A bulk drag in a window: what is drawn again and what need not be.
use super::*;
use core::prelude::v1::test;
use gpui::{AppContext, Application, WindowOptions};
use std::{cell::Cell, fmt::Write, rc::Rc};

#[test]
#[ignore = "needs a desktop and the native library"]
fn moves_that_come_to_the_same_place_draw_a_bulk_drag_once() {
    crate::window_test::on_main(carry_in_a_window)
}

fn carry_in_a_window() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("many.kicad_pcb");
    let mut board = String::from(r#"(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup)"#);
    for i in 0..600 {
        let (x, y) = (20 + i % 30, 20 + i / 30);
        write!(board, r#" (segment (start {x} {y}) (end {x}.5 {y}) (width 0.25) (layer "F.Cu") (uuid "11111111-0000-4000-8000-{i:012}"))"#).unwrap();
    }
    std::fs::write(&file, board + ")").unwrap();
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let made = Rc::new(std::cell::RefCell::new(None));
        let (keep, path) = (made.clone(), file.clone());
        let window = cx
            .open_window(WindowOptions::default(), |window, cx| {
                let pane = cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(path), socket: None, timings: false }, window, cx));
                keep.replace(Some(pane.clone()));
                cx.new(|_| Shows(pane))
            })
            .unwrap();
        let pane = made.take().unwrap();
        let drawn = Rc::new(Cell::new(0));
        let count = drawn.clone();
        cx.observe(&pane, move |_, _| count.set(count.get() + 1)).detach();
        cx.spawn(async move |cx| {
            let wait = async |cx: &mut gpui::AsyncApp, ms| cx.background_executor().timer(Duration::from_millis(ms)).await;
            for n in 0.. {
                wait(cx, 50).await;
                if pane.update(cx, |p, _| p.sheets.contains_key(&EditorMode::Pcb) && p.loading.is_none()).unwrap() {
                    break;
                }
                assert!(n < 200, "the board did not open in time");
            }
            wait(cx, 300).await;
            pane.update(cx, |p, cx| {
                p.ui.status_bar.grid_mm = 1.;
                p.smart_guide_settings.enabled = false;
                let sheet = p.sheet().unwrap();
                sheet.view.set_camera([35., 30.], 20.);
                let ids: Vec<u64> = sheet.scene.items().iter().map(|i| i.id).collect();
                sheet.tools.choose(&ids);
                p.sync();
                cx.notify();
            })
            .unwrap();
            wait(cx, 200).await;
            let screen = |p: &mut KicadBloodPane, [x, y]: XY| {
                let (view, at) = (&p.sheet().unwrap().view, |x, y| gpui::point(gpui::px(x), gpui::px(y)));
                let (o, e) = (view.world(at(0., 0.)), view.world(at(100., 100.)));
                at(((x - o[0]) * 100. / (e[0] - o[0])) as f32, ((y - o[1]) * 100. / (e[1] - o[1])) as f32)
            };
            let to = |cx: &mut gpui::AsyncApp, at: XY| {
                let before = drawn.get();
                window
                    .update(cx, |_, window, cx| {
                        pane.update(cx, |p, cx| {
                            let position = screen(p, at);
                            p.mouse_move(&MouseMoveEvent { position, pressed_button: Some(MouseButton::Left), modifiers: Default::default() }, window, cx)
                        })
                    })
                    .unwrap();
                let offset = pane.update(cx, |p, _| p.sheet().unwrap().scene.carry.map(|c| c.delta)).unwrap();
                (drawn.get() - before, offset)
            };
            window
                .update(cx, |_, window, cx| {
                    pane.update(cx, |p, cx| {
                        let position = screen(p, [30.25, 25.]);
                        p.mouse_down(&MouseDownEvent { button: MouseButton::Left, position, modifiers: Default::default(), click_count: 1, first_mouse: false }, window, cx)
                    })
                })
                .unwrap();
            to(cx, [32.1, 25.]);
            let (_, first) = to(cx, [34.1, 25.]);
            assert!(first.is_some_and(|o| o[0] > 1.), "not carried: {first:?}");
            // In the same square of the grid, as often as the mouse tells of it.
            let same: Vec<_> = (0..8).map(|i| to(cx, [34.1 + 0.02 * f64::from(i), 25.1])).collect();
            assert!(same.iter().all(|s| s.1 == first), "{same:?}");
            assert!(same.iter().map(|s| s.0).sum::<i32>() <= 1, "{same:?}");
            // The next one is.
            let (drawn_then, next) = to(cx, [35.1, 25.]);
            assert!(drawn_then == 1 && next != first, "{drawn_then} {next:?}");
            // What is new otherwise is seen though the pointer is where it was, and so is anything a moment later.
            pane.update(cx, |p, _| p.message = Some("Anything".into())).unwrap();
            assert_eq!(to(cx, [35.1, 25.]).0, 1);
            assert_eq!(to(cx, [35.1, 25.]).0, 0);
            pane.update(cx, |p, _| p.sheet().unwrap().view.set_camera([35., 30.], 21.)).unwrap();
            assert_eq!(to(cx, [35.1, 25.]).0, 1);
            wait(cx, 300).await;
            assert_eq!(to(cx, [35.1, 25.]).0, 1);
            // It lands where it was last shown.
            let before = pane.update(cx, |p, _| p.sheet().unwrap().scene.content_bounds().unwrap()).unwrap();
            let last = to(cx, [36.1, 27.]).1.unwrap();
            window
                .update(cx, |_, window, cx| {
                    pane.update(cx, |p, cx| {
                        let position = screen(p, [36.1, 27.]);
                        p.canvas_down = true;
                        p.mouse_up(&MouseUpEvent { button: MouseButton::Left, position, modifiers: Default::default(), click_count: 1 }, window, cx)
                    })
                })
                .unwrap();
            pane.update(cx, |p, _| {
                let sheet = p.sheet().unwrap();
                assert!(sheet.scene.carry.is_none(), "{:?}", p.message);
                let after = sheet.scene.content_bounds().unwrap();
                assert!((0..4).all(|i| (after[i] - before[i] - last[i % 2]).abs() < 1e-5), "{before:?} {after:?} {last:?}");
            })
            .unwrap();
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        })
        .detach();
    });
    assert!(done.get(), "the window closed early");
}
