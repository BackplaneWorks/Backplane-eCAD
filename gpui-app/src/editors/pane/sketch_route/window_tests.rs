//! Sketch Route in a real window: by RunAction, with the mouse and the keys, on a board on disk.
use super::super::*;
use core::prelude::v1::test;
use gpui::{AppContext, Application, Modifiers, WindowOptions};
use std::{cell::Cell, rc::Rc};

/// Two headers of four pads side by side, and one pad on its own net walled in, so that it has no way out.
fn board() -> String {
    let pad = |n: usize, y: f64, side: char| format!(r#"(pad "{n}" smd rect (at 0 {y}) (size 1.5 0.6) (layers "F.Cu" "F.Mask") (net "N{n}") (uuid "{side}0000000-0000-4000-8000-{n:012}"))"#);
    let header = |name: &str, x: f64, side: char| {
        let pads: String = (1..=4).map(|n| pad(n, n as f64 * 1.5, side)).collect();
        format!(r#"(footprint "T:H" (layer "F.Cu") (uuid "{side}0000000-0000-4000-8000-000000000100") (at {x} 100) (property "Reference" "{name}" (at 0 0) (layer "F.SilkS") (uuid "{side}0000000-0000-4000-8000-000000000101") (effects (font (size 1 1)))) {pads})"#)
    };
    format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {} {} (gr_rect (start 90 90) (end 140 125) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts") (uuid "c0000000-0000-4000-8000-000000000001")))"#, header("J1", 100., 'a'), header("J2", 130., 'b'))
}

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn sketch_route_picks_guides_reviews_and_keeps() {
    crate::window_test::on_main(sketch_route_picks_guides_reviews_and_keeps_in_a_window)
}

fn sketch_route_picks_guides_reviews_and_keeps_in_a_window() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("sketch.kicad_pcb");
    std::fs::write(&file, board()).unwrap();
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let made = Rc::new(std::cell::RefCell::new(None));
        let (keep, path) = (made.clone(), file.clone());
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
                let said = pane.update(cx, |p, _| (p.message.clone(), p.sheet().ok().and_then(|s| s.sketch.as_ref().map(|k| k.steps(LengthUnit::Mm))))).unwrap();
                panic!("not in time: {what}, it says {said:?}");
            };
            // For looking at while it stands still.
            let look = async |cx: &mut gpui::AsyncApp, name: &str| {
                if std::env::var_os("KB_TEST_LOOK").is_some() {
                    eprintln!("LOOK {name}");
                    cx.background_executor().timer(Duration::from_millis(1500)).await;
                }
            };
            let client = pane.update(cx, |p, _| p.client()).unwrap();
            let action = async |cx: &mut gpui::AsyncApp, action: &str| {
                let (client, action) = (client.clone(), action.to_owned());
                let asked = cx.background_executor().spawn(async move {
                    client.call(IpcCommand::Raw { cmd: "action.run".into(), params: json!({ "action": action, "frame": 3 }) }, Duration::from_secs(9))
                });
                asked.await.unwrap()["status"].as_u64().unwrap()
            };
            let run = |cx: &mut gpui::AsyncApp, command: Command| window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.run(command, window, cx))).unwrap();
            // The left button along these places of the board, as the window hands it on.
            let stroke = |cx: &mut gpui::AsyncApp, path: &[[f64; 2]], shift: bool, count: usize| window.update(cx, |_, window, cx| {
                let modifiers = Modifiers { shift, ..Modifiers::default() };
                pane.update(cx, |p, cx| {
                    let place = |p: &mut KicadBloodPane, at: [f64; 2]| {
                        // The view gives where it is from its own corner.
                        let view = &p.sheet().unwrap().view;
                        let zero = view.world(gpui::point(px(0.), px(0.)));
                        let k = view.px_per_mm();
                        gpui::point(px(((at[0] - zero[0]) * k) as f32), px(((at[1] - zero[1]) * k) as f32))
                    };
                    let position = place(p, path[0]);
                    p.mouse_down(&MouseDownEvent { button: MouseButton::Left, position, modifiers, click_count: count, first_mouse: false }, window, cx);
                    for at in &path[1..] {
                        let position = place(p, *at);
                        p.mouse_move(&MouseMoveEvent { position, pressed_button: Some(MouseButton::Left), modifiers }, window, cx);
                    }
                    let position = place(p, path[path.len() - 1]);
                    p.mouse_up(&MouseUpEvent { button: MouseButton::Left, position, modifiers, click_count: count }, window, cx);
                });
            }).unwrap();
            let links = |cx: &mut gpui::AsyncApp| pane.update(cx, |p, _| p.sheet().unwrap().sketch.as_ref().map(|s| s.links.len())).unwrap();
            let open = |cx: &mut gpui::AsyncApp| pane.update(cx, |p, _| p.sheet().unwrap().doc.unrouted().unwrap().iter().map(|u| u.lines.len()).sum::<usize>()).unwrap();
            let tracks = |p: &mut KicadBloodPane| p.sheet().unwrap().doc.text().unwrap().matches("(segment").count();
            let offered = |p: &mut KicadBloodPane| p.sheet().unwrap().sketch.as_ref().is_some_and(|s| s.offer.is_some());
            until(cx, "the board", &|p| p.sheets.contains_key(&EditorMode::Pcb) && p.loading.is_none()).await;
            cx.background_executor().timer(Duration::from_millis(400)).await;
            assert_eq!(open(cx), 4);

            // Nothing selected: Autoroute Selected says so and does nothing.
            action(cx, "pcbnew.InteractiveRouter.SketchAutoroute").await;
            until(cx, "what to select", &|p| p.message.as_deref() == Some("Select the pads, footprints or tracks to route first.")).await;

            assert_eq!(action(cx, "pcbnew.InteractiveRouter.SketchRoute").await, 0);
            assert_eq!(links(cx), Some(0));
            look(cx, "pick").await;
            // Three of the four, and then the last with Shift.
            stroke(cx, &[[115., 100.6], [115., 102.], [115., 105.2]], false, 1);
            assert_eq!(links(cx), Some(3));
            stroke(cx, &[[115., 105.6], [115., 107.]], true, 1);
            assert_eq!(links(cx), Some(4));
            // Another program finds it busy, and the board as it was.
            assert_eq!(action(cx, "pcbnew.ZoneFiller.zoneFillAll").await, 7);

            // A guide well above the pads.
            let guide = [[102., 103.], [104., 97.], [106., 95.], [115., 95.], [124., 95.], [126., 97.], [128., 103.]];
            stroke(cx, &guide, false, 1);
            until(cx, "the routes", &offered).await;
            look(cx, "review").await;
            pane.update(cx, |p, _| {
                let offer = p.sheet().unwrap().sketch.as_ref().unwrap().offer.clone().unwrap();
                assert_eq!((offer.routed, offer.of, offer.failed.len()), (4, 4, 0));
                // They go by the guide, and nothing is on the board yet.
                assert!(offer.tracks.iter().any(|t| t.0[1] < 97. && t.1[1] < 97.), "not by the guide: {:?}", offer.tracks);
            }).unwrap();
            assert_eq!(pane.update(cx, |p, _| tracks(p)).unwrap(), 0);
            // Another layer: they are found again there.
            run(cx, Command::BackLayer);
            until(cx, "the routes on the back", &|p| p.sheet().unwrap().sketch.as_ref().and_then(|s| s.offer.clone()).is_some_and(|o| o.layer == "B.Cu" && !o.vias.is_empty())).await;
            run(cx, Command::FrontLayer);
            until(cx, "the routes on the front", &|p| p.sheet().unwrap().sketch.as_ref().and_then(|s| s.offer.clone()).is_some_and(|o| o.layer == "F.Cu")).await;
            // Redo is not for now, and Backspace gives the guide back.
            run(cx, Command::Redo);
            assert!(pane.update(cx, |p, _| offered(p) && p.message.is_some()).unwrap());
            run(cx, Command::StepBack);
            assert!(pane.update(cx, |p, _| p.sheet().unwrap().sketch.as_ref().unwrap().points.len()).unwrap() > 2);
            look(cx, "guide").await;
            run(cx, Command::CursorClick);
            until(cx, "the routes again", &offered).await;
            run(cx, Command::CursorClick);
            assert_eq!(open(cx), 0);
            assert!(pane.update(cx, |p, _| tracks(p)).unwrap() > 4);
            look(cx, "kept").await;
            // One step to undo, while the tool stays in hand.
            assert_eq!(links(cx), Some(0));
            run(cx, Command::Undo);
            assert_eq!((open(cx), pane.update(cx, |p, _| tracks(p)).unwrap()), (4, 0));
            cx.background_executor().timer(Duration::from_millis(200)).await;
            // The first two again, by a click on a pad each, and a double click without a guide.
            stroke(cx, &[[100., 101.5]], false, 1);
            assert_eq!(links(cx), Some(1));
            stroke(cx, &[[100., 103.]], true, 1);
            assert_eq!(links(cx), Some(2));
            run(cx, Command::CursorDblClick);
            until(cx, "two routes", &offered).await;
            // The board changes meanwhile: they are looked for again before they are kept.
            let track = crate::editors::sexpr::parse(r#"(segment (start 110 95) (end 110 110) (width 0.3) (layer "F.Cu") (net "N4") (uuid "d0000000-0000-4000-8000-000000000001"))"#).unwrap();
            pane.update(cx, |p, _| p.sheet().unwrap().doc.rewrite("Track", &[track]).unwrap()).unwrap();
            run(cx, Command::CursorClick);
            assert_eq!(pane.update(cx, |p, _| tracks(p)).unwrap(), 1);
            until(cx, "routes round the new track", &|p| {
                let now = p.sheet().unwrap().doc.revision();
                p.sheet().unwrap().sketch.as_ref().and_then(|s| s.offer.as_ref()).is_some_and(|o| o.revision == now)
            }).await;
            // Esc: the routes, then the tool.
            run(cx, Command::Cancel);
            assert!(!pane.update(cx, |p, _| offered(p)).unwrap() && links(cx) == Some(2));
            run(cx, Command::Cancel);
            assert_eq!(links(cx), None);
            run(cx, Command::Undo);

            // Autoroute Selected takes both headers onto the board in one step.
            run(cx, Command::SelectAll);
            assert_eq!(action(cx, "pcbnew.InteractiveRouter.SketchAutoroute").await, 0);
            until(cx, "the summary", &|p| p.message.as_deref().is_some_and(|m| m.starts_with("Routed 4 of 4 connections with "))).await;
            assert_eq!((open(cx), links(cx)), (0, None));
            run(cx, Command::Undo);
            assert_eq!(open(cx), 4);
            // Another tool ends it.
            run(cx, Command::SketchRoute);
            assert_eq!(links(cx), Some(4));
            run(cx, Command::Route);
            cx.background_executor().timer(Duration::from_millis(200)).await;
            assert_eq!(links(cx), None);
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(done.get());
}
