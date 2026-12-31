//! The routing panel stops after a step and resumes with the next approved corridor.
use super::*;
use core::prelude::v1::test;
use gpui::{AppContext, Application, WindowOptions};
use std::{cell::Cell, rc::Rc};

const PLAN: &str = r#"{"format":1,"board":"carrier.kicad_pcb","revision":1,
    "groups":[{"id":"power","name":"Power","nets":["+3V3"]},{"id":"data","name":"Data","nets":["I2C_SDA"]}],
    "corridors":[
        {"id":"first","group":"power","layer":"F.Cu","path":[[14.2,15],[30,20]],"width":1,"order":1,"status":"approved"},
        {"id":"second","group":"data","layer":"F.Cu","path":[[15.8,15],[30,25.08]],"width":1,"order":2,"status":"approved"}
    ]}"#;

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn stop_and_resume_plan_in_window() {
    crate::window_test::on_main(stop_and_resume)
}

fn stop_and_resume() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample/carrier");
    for f in ["carrier.kicad_pcb", "carrier.kicad_pro", "carrier.kicad_sch"] {
        std::fs::copy(from.join(f), dir.join(f)).unwrap();
    }
    std::fs::write(dir.join("carrier.kicad_plan"), PLAN).unwrap();
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let board = dir.join("carrier.kicad_pcb");
        let made = Rc::new(std::cell::RefCell::new(None));
        let (keep, path) = (made.clone(), board.clone());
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
                let said = pane.update(cx, |p, _| p.message.clone()).unwrap();
                panic!("not in time: {what}, it says {said:?}");
            };
            until(cx, "the board", &|p| p.sheets.contains_key(&EditorMode::Pcb) && p.loading.is_none()).await;
            let states = || {
                let raw = std::fs::read_to_string(dir.join("carrier.kicad_plan")).unwrap();
                crate::plan::Plan::parse(&raw).unwrap().corridors.into_iter().map(|c| c.status).collect::<Vec<_>>()
            };
            // Request Stop in the same event turn so even a very fast first step
            // cannot start the second before the panel has received the request.
            window.update(cx, |_, window, cx| pane.update(cx, |p, cx| {
                if !p.ui.plan.is_open {
                    p.act(UiAction::TogglePlanView, window, cx);
                }
                p.act(UiAction::RunPlan(Run::Route), window, cx);
                assert!(p.ui.plan.run.is_some(), "{:?}", p.message);
                p.act(UiAction::RunPlan(Run::Stop), window, cx);
                assert!(p.ui.plan.run.as_ref().unwrap().stop);
            })).unwrap();
            until(cx, "stop after one corridor", &|p| p.ui.plan.run.is_none()).await;
            let message = pane.update(cx, |p, _| p.message.clone()).unwrap();
            assert!(message.as_deref().is_some_and(|m| m.starts_with("Stopped")), "{message:?}");
            assert_eq!(states(), [Status::Routed, Status::Approved]);

            window.update(cx, |_, window, cx| pane.update(cx, |p, cx| {
                p.act(UiAction::RunPlan(Run::Route), window, cx);
                assert!(p.ui.plan.run.is_some(), "{:?}", p.message);
            })).unwrap();
            until(cx, "the second corridor", &|p| p.ui.plan.run.is_none()).await;
            assert_eq!(states(), [Status::Routed, Status::Routed]);
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(done.get());
}

const PLANE_BOARD: &str = r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4")
  (layers (0 "F.Cu" signal) (4 "In1.Cu" power) (6 "In2.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user))
  (setup (pad_to_mask_clearance 0))
  (net 0 "") (net 1 "+1V8")
  (gr_rect (start 0 0) (end 30 30) (stroke (width 0.1) (type default)) (fill no) (layer "Edge.Cuts") (uuid "00000000-0000-4000-8000-000000000001"))
)"#;

const PLANE_PLAN: &str = r#"{"format":1,"board":"plane.kicad_pcb","revision":1,
    "layers":[], "groups":[], "corridors":[], "splits":[], "notes":[], "constraints":[], "history":[],
    "planes":[{"id":"p-1","net":"+1V8","layer":"In1.Cu","color":"","outline":[[[2,2],[22,2],[22,22],[2,22]]],"priority":2,"reference":"","status":"approved","locked":false,"edited":false,"author":"person"}]}"#;

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn check_confirms_poured_plane_in_window() {
    crate::window_test::on_main(check_confirms_poured_plane)
}

fn check_confirms_poured_plane() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let board = dir.join("plane.kicad_pcb");
    std::fs::write(&board, PLANE_BOARD).unwrap();
    std::fs::write(dir.join("plane.kicad_pro"), "{}").unwrap();
    std::fs::write(dir.join("plane.kicad_plan"), PLANE_PLAN).unwrap();

    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let made = Rc::new(std::cell::RefCell::new(None));
        let (keep, path) = (made.clone(), board.clone());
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
                let said = pane.update(cx, |p, _| p.message.clone()).unwrap();
                panic!("not in time: {what}, it says {said:?}");
            };
            until(cx, "the board", &|p| p.sheets.contains_key(&EditorMode::Pcb) && p.loading.is_none()).await;
            let plane_status = || {
                let raw = std::fs::read_to_string(dir.join("plane.kicad_plan")).unwrap();
                crate::plan::Plan::parse(&raw).unwrap().planes[0].status
            };

            window.update(cx, |_, window, cx| pane.update(cx, |p, cx| {
                if !p.ui.plan.is_open {
                    p.act(UiAction::TogglePlanView, window, cx);
                }
                p.act(UiAction::RunPlan(Run::Route), window, cx);
                assert!(p.ui.plan.run.is_some(), "{:?}", p.message);
            })).unwrap();
            until(cx, "plane poured", &|p| p.ui.plan.run.is_none()).await;
            assert_eq!(plane_status(), Status::Routed);

            window.update(cx, |_, window, cx| pane.update(cx, |p, cx| {
                p.act(UiAction::RunPlan(Run::Check), window, cx);
                assert!(p.ui.plan.run.is_some(), "{:?}", p.message);
            })).unwrap();
            until(cx, "plan checked", &|p| p.ui.plan.run.is_none()).await;
            assert_eq!(plane_status(), Status::Verified);
            pane.update(cx, |p, _| {
                let checked = p.ui.plan.checked.as_ref().expect("checked report");
                assert!(checked.planes.is_empty(), "expected plane confirmed, unconfirmed={:?}", checked.planes);
                assert_eq!(p.message.as_deref(), Some("Checked 1 plane. The board is as planned"));
            }).unwrap();

            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(done.get());
}
