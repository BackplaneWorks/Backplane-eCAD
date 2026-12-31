//! Live GPUI window test under Xvfb verifying placement, saving, and KiCad 17.4 `kicad-cli`
//! SVG plotting of elliptical arcs on both PCB (`gr_ellipse_arc`) and Schematic (`ellipse_arc`).
use core::prelude::v1::test;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn elliptical_arcs_live_placed_saved_and_plotted_in_window() {
    crate::window_test::on_main(run_elliptical_arcs_window_test);
}

fn run_elliptical_arcs_window_test() {
    use gpui::{
        div, AppContext, Application, Context, Entity, IntoElement, Modifiers, MouseButton,
        MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Render, Styled, Window,
        WindowOptions,
    };

    struct Shows(Entity<super::super::KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let pcb_path = dir.join("ellip_win.kicad_pcb");
    let sch_path = dir.join("ellip_win.kicad_sch");

    let pcb_src = r#"(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.99")
  (general (thickness 1.6))
  (paper "A4")
  (layers
    (0 "F.Cu" signal)
    (2 "B.Cu" signal)
    (5 "F.SilkS" user "F.Silkscreen")
    (25 "Edge.Cuts" user)
    (35 "F.Fab" user))
  (setup)
  (net 0 "")
  (gr_rect (start 0 0) (end 60 40) (stroke (width 0.15) (type solid)) (fill no) (layer "Edge.Cuts") (uuid "11111111-0000-4000-8000-000000000001"))
  (embedded_fonts no)
)
"#;
    let sch_src = r#"(kicad_sch (version 20261031) (generator "eeschema") (generator_version "10.99")
  (uuid "22222222-0000-4000-8000-000000000001")
  (paper "A4")
  (lib_symbols)
  (sheet_instances (path "/" (page "1")))
  (embedded_fonts no)
)
"#;
    std::fs::write(&pcb_path, pcb_src).unwrap();
    std::fs::write(&sch_path, sch_src).unwrap();
    std::fs::write(dir.join("ellip_win.kicad_pro"), "{}").unwrap();

    let pcb_out = pcb_path.clone();
    let sch_out = sch_path.clone();

    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let made = Rc::new(RefCell::new(None));
        let (keep, open_path) = (made.clone(), pcb_path.clone());
        let window = cx
            .open_window(WindowOptions::default(), |window, cx| {
                let pane = cx.new(|cx| {
                    super::super::KicadBloodPane::new(
                        super::super::Options {
                            started: Instant::now(),
                            path: Some(open_path),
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
        let sch_to_open = sch_path.clone();

        cx.spawn(async move |cx| {
            let to_screen = |p: &mut super::super::KicadBloodPane, w: [f64; 2]| {
                let v = &p.sheet().unwrap().view;
                let o = v.world(gpui::point(gpui::px(0.0), gpui::px(0.0)));
                let ux = v.world(gpui::point(gpui::px(100.0), gpui::px(0.0)));
                let uy = v.world(gpui::point(gpui::px(0.0), gpui::px(100.0)));
                let sx = (w[0] - o[0]) * 100.0 / (ux[0] - o[0]);
                let sy = (w[1] - o[1]) * 100.0 / (uy[1] - o[1]);
                gpui::point(gpui::px(sx as f32), gpui::px(sy as f32))
            };
            let click_world = |cx: &mut gpui::AsyncApp, w: [f64; 2]| {
                window
                    .update(cx, |_, window, cx| {
                        pane.update(cx, |p, cx| {
                            let pos = to_screen(p, w);
                            p.mouse_move(
                                &MouseMoveEvent {
                                    position: pos,
                                    pressed_button: None,
                                    modifiers: Modifiers::none(),
                                },
                                window,
                                cx,
                            );
                            p.mouse_down(
                                &MouseDownEvent {
                                    button: MouseButton::Left,
                                    position: pos,
                                    modifiers: Modifiers::none(),
                                    click_count: 1,
                                    first_mouse: false,
                                },
                                window,
                                cx,
                            );
                            p.mouse_up(
                                &MouseUpEvent {
                                    button: MouseButton::Left,
                                    position: pos,
                                    modifiers: Modifiers::none(),
                                    click_count: 1,
                                },
                                window,
                                cx,
                            );
                        });
                    })
                    .unwrap();
            };

            // 1. Wait for PCB to load
            for _ in 0..300 {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let ready = pane
                    .update(cx, |p, _| {
                        p.sheets.contains_key(&super::super::EditorMode::Pcb) && p.loading.is_none()
                    })
                    .unwrap();
                if ready {
                    break;
                }
            }

            pane.update(cx, |p, cx| {
                p.ui.status_bar.grid_mm = 1.0;
                let s = p.sheet().unwrap();
                s.view.grid_mm = 1.0;
                s.view.set_camera([30.0, 20.0], 10.0);
                s.tools.set_mode(crate::editors::tools::Mode::Graphic(
                    crate::editors::tools::GraphicKind::EllipseArc,
                ));
                s.tools.layer = "F.SilkS".into();
                cx.notify();
            })
            .unwrap();

            // Place PCB elliptical arc (4 clicks: bbox a, bbox b, start ray, end ray)
            for pt in [[15.0, 10.0], [45.0, 30.0], [45.0, 20.0], [30.0, 10.0]] {
                click_world(cx, pt);
            }
            pane.update(cx, |p, _| {
                p.sheet().unwrap().doc.save().expect("save PCB");
            })
            .unwrap();

            // 2. Open schematic in the same window
            pane.update(cx, |p, cx| {
                p.open(sch_to_open.clone(), None, cx);
            })
            .unwrap();
            for _ in 0..300 {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let ready = pane
                    .update(cx, |p, _| {
                        p.sheets.contains_key(&super::super::EditorMode::Schematic)
                            && p.loading.is_none()
                    })
                    .unwrap();
                if ready {
                    break;
                }
            }

            pane.update(cx, |p, cx| {
                p.ui.status_bar.grid_mm = 1.27;
                let s = p.sheet().unwrap();
                s.view.grid_mm = 1.27;
                s.view.set_camera([63.5, 58.42], 10.0);
                s.tools.set_mode(crate::editors::tools::Mode::Graphic(
                    crate::editors::tools::GraphicKind::EllipseArc,
                ));
                cx.notify();
            })
            .unwrap();

            // Place schematic elliptical arc (4 clicks)
            for pt in [[50.8, 50.8], [76.2, 66.04], [76.2, 58.42], [63.5, 50.8]] {
                click_world(cx, pt);
            }
            pane.update(cx, |p, _| {
                p.sheet().unwrap().doc.save().expect("save schematic");
            })
            .unwrap();

            cx.update(|cx| cx.quit()).unwrap();
        })
        .detach();
    });

    // Verify saved PCB contains a valid (gr_ellipse_arc ...)
    let saved_pcb = std::fs::read_to_string(&pcb_out).expect("read saved PCB");
    assert!(saved_pcb.contains("(gr_ellipse_arc"), "saved PCB missing gr_ellipse_arc:\n{saved_pcb}");
    let pcb_tree = crate::editors::sexpr::parse(&saved_pcb).expect("parse saved PCB");
    let pcb_arc = pcb_tree.get("gr_ellipse_arc").expect("gr_ellipse_arc node");
    for k in ["center", "major_radius", "minor_radius", "start_angle", "end_angle"] {
        assert!(pcb_arc.get(k).is_some(), "PCB gr_ellipse_arc missing {k}: {}", pcb_arc.compact());
    }

    // Verify saved schematic contains a valid (ellipse_arc ...)
    let saved_sch = std::fs::read_to_string(&sch_out).expect("read saved schematic");
    assert!(saved_sch.contains("(ellipse_arc"), "saved schematic missing ellipse_arc:\n{saved_sch}");
    let sch_tree = crate::editors::sexpr::parse(&saved_sch).expect("parse saved schematic");
    let sch_arc = sch_tree.get("ellipse_arc").expect("ellipse_arc node");
    for k in ["center", "major_radius", "minor_radius", "start_angle", "end_angle"] {
        assert!(sch_arc.get(k).is_some(), "schematic ellipse_arc missing {k}: {}", sch_arc.compact());
    }

    // If released KiCad 17.4 kicad-cli is provided (KICAD_CLI), verify both saved files plot cleanly (exit 0).
    if let Ok(cli) = std::env::var("KICAD_CLI") {
        let pcb_svg = dir.join("pcb_out.svg");
        let st_pcb = std::process::Command::new(&cli)
            .args(["pcb", "export", "svg", "--layers", "F.SilkS,Edge.Cuts", "-o"])
            .arg(&pcb_svg)
            .arg(&pcb_out)
            .status()
            .expect("run kicad-cli pcb export svg");
        assert!(st_pcb.success(), "kicad-cli pcb export svg failed on live-placed gr_ellipse_arc");
        assert!(std::fs::metadata(&pcb_svg).map(|m| m.len()).unwrap_or(0) > 100);

        let sch_svg_dir = dir.join("sch_svg");
        std::fs::create_dir_all(&sch_svg_dir).unwrap();
        let st_sch = std::process::Command::new(&cli)
            .args(["sch", "export", "svg", "-o"])
            .arg(&sch_svg_dir)
            .arg(&sch_out)
            .status()
            .expect("run kicad-cli sch export svg");
        assert!(st_sch.success(), "kicad-cli sch export svg failed on live-placed ellipse_arc");
    }
}
