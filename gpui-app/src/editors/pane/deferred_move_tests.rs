//! What the person does while the engine makes it on another thread, on the real engine.
//!
//! Whoever holds the engine's turn keeps that thread from starting, so what is done meanwhile can be looked at. The window
//! does not wait for it here (`patience`), as if every edit took long.
use super::*;
use crate::engine::{Until, Work};
use core::prelude::v1::test;
#[cfg(target_os = "linux")]
use gpui::{AnyWindowHandle, AppContext, Application, AsyncApp, WindowOptions};
use std::fmt::Write;
#[cfg(target_os = "linux")]
use std::{cell::Cell, rc::Rc};

#[cfg(target_os = "linux")]
struct Shows(Entity<KicadBloodPane>);
#[cfg(target_os = "linux")]
impl Render for Shows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

const ALL: usize = 300;

/// `ALL` tracks in rows of 30, a millimetre apart from [20, 20] on, and `more`.
fn tracks(more: &str) -> String {
    let mut board = String::from(r#"(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup)"#);
    for i in 0..ALL {
        let (x, y) = (20 + i % 30, 20 + i / 30);
        write!(board, r#" (segment (start {x} {y}) (end {x}.5 {y}) (width 0.25) (layer "F.Cu") (uuid "11111111-0000-4000-8000-{i:012}"))"#).unwrap();
    }
    board + more + ")"
}

const PART: &str = "44444444-0000-4000-8000-000000000001";
/// A part with a pad, `R` and this number, at [x, 50].
fn part(i: usize, x: usize) -> String {
    format!(r#" (footprint "R" (layer "F.Cu") (uuid "44444444-0000-4000-8000-{i:012}") (at {x} 50) (property "Reference" "R{i}" (at 0 0) (layer "F.SilkS") (uuid "55555555-0000-4000-8000-{i:012}") (effects (font (size 1 1) (thickness 0.15)))) (property "Value" "4k7" (at 0 2) (layer "F.Fab") (uuid "66666666-0000-4000-8000-{i:012}") (effects (font (size 1 1) (thickness 0.15)))) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "77777777-0000-4000-8000-{i:012}")))"#)
}

/// Opens this board in a window that no one sees and lets `check` have it.
#[cfg(target_os = "linux")]
fn with_board<F: Future<Output = ()> + 'static>(board: String, check: impl FnOnce(Pane, AsyncApp) -> F + 'static) {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("many.kicad_pcb");
    std::fs::write(&file, board).unwrap();
    with_file(file, check)
}
#[cfg(target_os = "linux")]
fn with_file<F: Future<Output = ()> + 'static>(file: PathBuf, check: impl FnOnce(Pane, AsyncApp) -> F + 'static) {
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    gpui::enable_headless_windows();
    Application::headless().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let mut made = None;
        let window = cx
            .open_window(WindowOptions::default(), |window, cx| {
                let pane = cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(file), socket: None, timings: false }, window, cx));
                made = Some(pane.clone());
                cx.new(|_| Shows(pane))
            })
            .unwrap();
        let pane = Pane { of: made.unwrap(), window: window.into() };
        cx.spawn(async move |cx| {
            pane.until(cx, "the board opens", |p| p.sheets.contains_key(&p.mode()) && p.loading.is_none()).await;
            pane.on(cx, |p, _, _| {
                // What the person running the tests has set does not count.
                (p.auto_constraints, p.show_constraints, p.smart_guide_settings.enabled) = (false, false, false);
                p.ui.status_bar.grid_mm = 1.;
                p.patience = Duration::ZERO;
                p.sync();
            });
            check(pane, cx.clone()).await;
            ended.set(true);
            cx.update(|cx| cx.quit()).unwrap();
        })
        .detach();
    });
    assert!(done.get(), "the check did not finish");
}

#[derive(Clone)]
#[cfg(target_os = "linux")]
struct Pane {
    of: Entity<KicadBloodPane>,
    window: AnyWindowHandle,
}
#[cfg(target_os = "linux")]
impl Pane {
    fn on<T>(&self, cx: &mut AsyncApp, f: impl FnOnce(&mut KicadBloodPane, &mut Window, &mut Context<KicadBloodPane>) -> T) -> T {
        self.window.update(cx, |_, window, cx| self.of.update(cx, |p, cx| f(p, window, cx))).unwrap()
    }
    /// Draws the window, as a screen would.
    fn draw(&self, cx: &mut AsyncApp) {
        self.window.update(cx, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear();
        }).unwrap();
    }
    /// Only looks: what it waits for has to come by itself.
    async fn until(&self, cx: &mut AsyncApp, what: &str, ready: impl Fn(&KicadBloodPane) -> bool) {
        for _ in 0..6000 {
            if self.of.update(cx, |p, _| ready(p)).unwrap() {
                return;
            }
            cx.background_executor().timer(Duration::from_millis(10)).await;
        }
        panic!("{what}: {:?}", self.of.update(cx, |p, _| p.message.clone()));
    }
    /// Draws until all that was done is made, also what was held.
    async fn settled(&self, cx: &mut AsyncApp) {
        for _ in 0..3000 {
            self.draw(cx);
            if self.on(cx, |p, _, _| p.held.is_empty() && p.sent.is_empty() && !p.is_making()) {
                return self.landed(cx).await;
            }
            cx.background_executor().timer(Duration::from_millis(10)).await;
        }
        panic!("it is still not made");
    }
    async fn command(&self, cx: &mut AsyncApp, command: Command) {
        self.on(cx, |p, window, cx| p.run(command, window, cx));
        self.settled(cx).await;
    }
    async fn landed(&self, cx: &mut AsyncApp) {
        self.until(cx, "the moves are taken in", |p| {
            let sheet = &p.sheets[&p.mode()];
            !sheet.doc.has_pending_commit() && p.held.is_empty() && p.sent.is_empty() && sheet.scene.shift == [0.; 2] && sheet.scene.dropped.is_none() && sheet.shown == sheet.doc.revision()
        }).await;
    }
}

fn all(p: &mut KicadBloodPane) -> Vec<u64> {
    let ids: std::collections::BTreeSet<u64> = p.sheet().unwrap().scene.items().iter().map(|i| i.id).collect();
    ids.into_iter().collect()
}
fn choose(p: &mut KicadBloodPane, ids: &[u64]) {
    p.sheet().unwrap().tools.choose(ids);
    p.sync();
}
fn drop_by(p: &mut KicadBloodPane, ids: &[u64], delta: XY) {
    p.commit(vec![Edit::Move { ids: ids.to_vec(), delta }]);
}
fn bounds(p: &mut KicadBloodPane) -> Rect {
    p.sheet().unwrap().scene.content_bounds().unwrap()
}
fn by(r: Rect, d: XY) -> Rect {
    [r[0] + d[0], r[1] + d[1], r[2] + d[0], r[3] + d[1]]
}
#[track_caller]
fn same(a: Rect, b: Rect) {
    assert!((0..4).all(|i| (a[i] - b[i]).abs() < 1e-5), "{a:?} {b:?}");
}
fn text(p: &mut KicadBloodPane) -> String {
    p.sheet().unwrap().doc.text().unwrap()
}
fn steps(p: &mut KicadBloodPane) -> (bool, bool) {
    p.sheet().unwrap().doc.steps()
}
fn hit(p: &mut KicadBloodPane, at: XY) -> Option<u64> {
    let (sheet, filter) = p.picked().unwrap();
    sheet.picking(filter).1.hit(at)
}
/// The canvas has what the document has.
fn is_shown(p: &mut KicadBloodPane) {
    let sheet = p.sheet().unwrap();
    let now = sheet.doc.scene().unwrap();
    assert!(now.items() == sheet.scene.items(), "the canvas shows something else");
    assert_eq!(sheet.shown, sheet.doc.revision());
}

#[cfg(target_os = "linux")]
#[test]
fn a_board_dropped_is_there_at_once_and_goes_on_moving() {
    with_board(tracks(""), async |pane, mut cx| {
        let cx = &mut cx;
        let (was, before) = pane.on(cx, |p, _, _| {
            let ids = all(p);
            choose(p, &ids);
            (bounds(p), text(p))
        });
        pane.draw(cx);
        pane.on(cx, |p, _, _| {
            let hold = agents::person();
            let ids = all(p);
            let revision = p.sheet().unwrap().doc.revision();
            drop_by(p, &ids, [7., 3.]);
            p.sync();
            let sheet = p.sheet().unwrap();
            assert!(sheet.doc.pending_whole() && sheet.doc.revision() == revision, "{:?}", p.message);
            assert_eq!(p.sheet().unwrap().scene.shift, [7., 3.]);
            same(bounds(p), by(was, [7., 3.]));
            // It is picked where it is seen, by a click and by a box.
            assert_eq!(hit(p, [27.25, 23.]), Some(ids[0]));
            assert_eq!(hit(p, [20.25, 20.]), None);
            let (sheet, filter) = p.picked().unwrap();
            let found = sheet.picking(filter).1.within([26.5, 22.5, 28.9, 24.5], false);
            assert_eq!(found.len(), 4, "{found:?}");
            assert_eq!(sheet.bounds_of(&ids[..1]).map(|b| b[0].round()), Some(27.));
            // And moved again, twice.
            drop_by(p, &ids, [-2., 1.]);
            drop_by(p, &ids, [0.5, 0.]);
            p.sync();
            same(bounds(p), by(was, [5.5, 4.]));
            assert!(p.ui.toolbar.can_undo && p.sheet().unwrap().doc.dirty());
            assert_eq!(p.sheet().unwrap().doc.waits(), 0, "something waited for the moves");
            drop(hold);
        });
        pane.draw(cx);
        // Nothing but the thread itself says that it is done.
        pane.landed(cx).await;
        pane.on(cx, |p, _, _| {
            assert_eq!(p.message, None);
            same(bounds(p), by(was, [5.5, 4.]));
            is_shown(p);
            assert!(p.stale_3d, "the 3D view has to follow");
            assert_eq!(p.sheet().unwrap().tools.selection.len(), ALL, "what was selected still is");
            let log = p.sheet().unwrap().shared.since(0);
            assert_eq!(log["events"].as_array().unwrap().iter().filter(|e| e["actor"] == HUMAN_ACTOR_ID).count(), 3, "{log}");
            // Each is a step of its own.
            for rest in [[5., 4.], [7., 3.], [0., 0.]] {
                p.history(false).unwrap();
                same(bounds(p), by(was, rest));
            }
            assert!(!steps(p).0);
            assert!(text(p) == before, "the board is not what it was");
            p.history(true).unwrap();
            same(bounds(p), by(was, [7., 3.]));
            is_shown(p);
        });
    });
}

#[cfg(target_os = "linux")]
#[test]
fn undo_comes_after_the_moves_before_it() {
    with_board(tracks(""), async |pane, mut cx| {
        let cx = &mut cx;
        let (was, before) = pane.on(cx, |p, window, cx| {
            let (ids, was, before) = (all(p), bounds(p), text(p));
            choose(p, &ids);
            let hold = agents::person();
            drop_by(p, &ids, [4., 0.]);
            drop_by(p, &ids, [0., 6.]);
            p.run(Command::Undo, window, cx);
            assert!(p.held.len() == 1 && p.sheet().unwrap().doc.waits() == 0);
            drop(hold);
            (was, before)
        });
        pane.settled(cx).await;
        pane.on(cx, |p, _, _| {
            assert_eq!(p.message, None);
            same(bounds(p), by(was, [4., 0.]));
            is_shown(p);
        });
        pane.command(cx, Command::Undo).await;
        pane.on(cx, |p, _, _| {
            same(bounds(p), was);
            assert!(text(p) == before, "the board is not what it was");
        });
        // The second is asked for before the first is there.
        pane.on(cx, |p, window, cx| {
            p.run(Command::Redo, window, cx);
            p.run(Command::Redo, window, cx);
        });
        pane.settled(cx).await;
        pane.on(cx, |p, _, _| {
            same(bounds(p), by(was, [4., 6.]));
            assert_eq!(steps(p), (true, false));
            is_shown(p);
            assert_eq!(p.sheet().unwrap().doc.waits(), 0);
        });
    });
}

#[cfg(target_os = "linux")]
#[test]
fn a_part_of_a_board_is_shown_where_it_was_dropped() {
    with_board(tracks(""), async |pane, mut cx| {
        let cx = &mut cx;
        let (ids, before) = pane.on(cx, |p, _, _| (all(p)[..200].to_vec(), text(p)));
        pane.on(cx, |p, _, _| {
            choose(p, &ids);
            let hold = agents::person();
            drop_by(p, &ids, [0., 30.]);
            p.sync();
            let sheet = p.sheet().unwrap();
            assert!(sheet.doc.has_pending_commit() && !sheet.doc.pending_whole());
            assert_eq!(sheet.scene.dropped.as_ref().map(|d| (d.by, d.ids.len())), Some(([0., 30.], 200)));
            assert_eq!((sheet.scene.shift, sheet.scene.carry, sheet.doc.waits()), ([0.; 2], None, 0));
            drop(hold);
        });
        pane.draw(cx);
        pane.landed(cx).await;
        pane.on(cx, |p, _, _| {
            is_shown(p);
            assert_eq!(hit(p, [20.25, 50.]), Some(ids[0]));
            assert_eq!(hit(p, [20.25, 20.]), None);
            // A second part right after the first: the first is made before it, and both are steps.
            drop_by(p, &ids, [1., 0.]);
            drop_by(p, &ids[..150], [1., 0.]);
            p.land_moves(true);
            for _ in 0..3 {
                p.history(false).unwrap();
            }
            assert!(text(p) == before && !steps(p).0);
        });
    });
}

/// Has each edit made, undone and done again. Nobody waits for it, and it comes out the same each time.
#[cfg(target_os = "linux")]
async fn nobody_waits(pane: &Pane, cx: &mut AsyncApp, edits: Vec<Edit>) {
    let waits = |cx: &mut AsyncApp| pane.on(cx, |p, _, _| p.sheet().unwrap().doc.waits());
    let begin = |cx: &mut AsyncApp, what: &str, go: &dyn Fn(&mut KicadBloodPane, &mut Window, &mut Context<KicadBloodPane>)| {
        let (none, hold) = (waits(cx), agents::person());
        pane.on(cx, |p, window, cx| {
            go(p, window, cx);
            p.sync();
            assert!(p.is_making(), "{what}: {:?}", p.message);
        });
        // Nor is the engine asked for anything, which has its hands full then.
        let asked = crate::engine::asked();
        pane.draw(cx);
        pane.draw(cx);
        assert_eq!(crate::engine::asked(), asked, "{what}: a frame asked the engine");
        assert_eq!(waits(cx), none, "{what} was waited for");
        drop(hold);
    };
    for edit in edits {
        let what = format!("{edit:?}").chars().take(60).collect::<String>();
        let before = pane.on(cx, |p, _, _| text(p));
        begin(cx, &what, &|p, _, _| p.commit(vec![edit.clone()]));
        pane.settled(cx).await;
        let after = pane.on(cx, |p, _, _| {
            assert_eq!(p.message, None, "{what}");
            is_shown(p);
            text(p)
        });
        assert!(after != before, "{what} did nothing");
        for (command, want) in [(Command::Undo, &before), (Command::Redo, &after)] {
            let what = format!("{command:?} of {what}");
            begin(cx, &what, &|p, window, cx| p.run(command, window, cx));
            pane.settled(cx).await;
            pane.on(cx, |p, _, _| {
                assert!(text(p) == *want, "{what}: {:?}", p.message);
                is_shown(p);
            });
        }
    }
}

/// Whatever it is and however few items it is about.
#[cfg(target_os = "linux")]
#[test]
fn no_edit_of_a_board_is_waited_for() {
    with_board(tracks(&(part(1, 20) + &part(2, 30))), async |pane, mut cx| {
        let cx = &mut cx;
        pane.draw(cx);
        let (ids, part) = pane.on(cx, |p, _, _| (all(p), p.sheet().unwrap().doc.find(PART).unwrap()));
        let free: Vec<u64> = ids.iter().copied().filter(|i| *i != part).collect();
        nobody_waits(&pane, cx, vec![
            Edit::Move { ids: vec![free[0]], delta: [0., 15.] },
            Edit::Rotate { ids: vec![part], center: [20., 50.], degrees: 90. },
            Edit::Rotate { ids: ids.clone(), center: [35., 25.], degrees: 90. },
            Edit::Flip { ids: vec![part], center: [20., 50.], mirror: Default::default() },
            Edit::SetProperty { id: part, key: "Reference".into(), value: "R9".into() },
            Edit::Duplicate { ids: free[..3].to_vec(), delta: [0., 40.], numbers: Default::default() },
            Edit::Delete { ids: free[5..8].to_vec() },
        ]).await;
    });
}

#[cfg(target_os = "linux")]
#[test]
fn no_edit_of_a_sheet_is_waited_for() {
    let mut sheet = String::from(r#"(kicad_sch (version 20250114) (generator "eeschema") (generator_version "9.0") (uuid "88888888-0000-4000-8000-000000000000") (paper "A4") (lib_symbols (symbol "T:R" (pin_numbers (hide yes)) (property "Reference" "R" (at 0 0 0)) (property "Value" "R" (at 0 0 0)) (symbol "R_1_1" (rectangle (start -1 -2.5) (end 1 2.5) (stroke (width 0) (type default)) (fill (type none))) (pin passive line (at 0 3.81 270) (length 1.27) (name "~") (number "1")) (pin passive line (at 0 -3.81 90) (length 1.27) (name "~") (number "2")))))"#);
    sheet += r#" (symbol (lib_id "T:R") (at 101.6 50.8 0) (unit 1) (uuid "33333333-0000-4000-8000-000000000001") (property "Reference" "R1" (at 104 50 0)) (property "Value" "4k7" (at 104 52 0)) (pin "1" (uuid "33333333-0000-4000-8000-000000000002")) (pin "2" (uuid "33333333-0000-4000-8000-000000000003")) (instances (project "many" (path "/88888888-0000-4000-8000-000000000000" (reference "R1") (unit 1)))))"#;
    for i in 0..40 {
        let y = 20. + 2.54 * f64::from(i);
        write!(sheet, r#" (wire (pts (xy 25.4 {y}) (xy 50.8 {y})) (stroke (width 0) (type default)) (uuid "11111111-0000-4000-8000-{i:012}"))"#).unwrap();
        write!(sheet, r#" (label "N{i}" (at 25.4 {y} 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "22222222-0000-4000-8000-{i:012}"))"#).unwrap();
    }
    sheet += r#" (sheet_instances (path "/" (page "1"))))"#;
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("many.kicad_sch");
    std::fs::write(&file, sheet).unwrap();
    with_file(file, async |pane, mut cx| {
        let cx = &mut cx;
        pane.draw(cx);
        let (wires, label, part) = pane.on(cx, |p, _, _| {
            let doc = &mut p.sheet().unwrap().doc;
            let wires: Vec<u64> = (0..40).map(|i| doc.find(&format!("11111111-0000-4000-8000-{i:012}")).unwrap()).collect();
            (wires, doc.find("22222222-0000-4000-8000-000000000003").unwrap(), doc.find("33333333-0000-4000-8000-000000000001").unwrap())
        });
        nobody_waits(&pane, cx, vec![
            Edit::Move { ids: wires[..1].to_vec(), delta: [0., -5.08] },
            Edit::Drag { ids: wires[5..7].to_vec(), delta: [2.54, 0.] },
            Edit::Rotate { ids: vec![label], center: [25.4, 27.62], degrees: 90. },
            Edit::Delete { ids: wires[20..30].to_vec() },
            Edit::Duplicate { ids: vec![part], delta: [20.32, 0.], numbers: None },
        ]).await;
        pane.on(cx, |p, _, _| assert!(text(p).contains(r#""R2""#), "the copy has no number of its own"));
    });
}

/// A click and a key that are about what an edit changes come after it, wherever the board is on the screen by then.
#[cfg(target_os = "linux")]
#[test]
fn what_is_done_meanwhile_is_done_in_its_order() {
    with_board(tracks(&part(1, 20)), async |pane, mut cx| {
        let cx = &mut cx;
        pane.draw(cx);
        let (ids, part, before) = pane.on(cx, |p, _, _| {
            p.sheet().unwrap().view.set_camera([35., 35.], 15.);
            (all(p), p.sheet().unwrap().doc.find(PART).unwrap(), text(p))
        });
        pane.draw(cx);
        let hold = agents::person();
        pane.on(cx, |p, _, _| {
            p.commit(vec![Edit::Rotate { ids: ids[..1].to_vec(), center: [20., 20.], degrees: -90. }]);
            p.sync();
            assert!(p.sheet().unwrap().doc.has_pending_commit() && p.sheet().unwrap().holds_look());
        });
        // Where the track will be and where nothing is yet.
        let at = pane.on(cx, |_, _, _| [20., 20.4]);
        pane.press(cx, at);
        pane.release(cx, at);
        // The camera goes on at once, and the click was not about the place that is under it now.
        pane.on(cx, |p, window, cx| {
            p.sheet().unwrap().view.set_camera([45., 30.], 20.);
            p.run(Command::Delete, window, cx);
            assert!(p.held.len() >= 3 && p.sheet().unwrap().tools.selection.is_empty());
            assert_eq!(p.sheet().unwrap().doc.waits(), 0);
        });
        pane.draw(cx);
        assert!(pane.on(cx, |p, _, _| p.sheet().unwrap().doc.find("11111111-0000-4000-8000-000000000000").is_ok()));
        drop(hold);
        pane.settled(cx).await;
        pane.on(cx, |p, _, _| {
            assert_eq!(p.message, None);
            is_shown(p);
            let left = all(p);
            assert!(!left.contains(&ids[0]) && left.len() == ids.len() - 1, "{} of {}", left.len(), ids.len());
            p.history(false).unwrap();
            p.history(false).unwrap();
            assert!(text(p) == before && !steps(p).0, "each is a step of its own");
        });
        // One that is refused says so, and what came after it is done all the same.
        pane.on(cx, |p, window, cx| {
            choose(p, &ids[1..2]);
            let hold = agents::person();
            p.commit(vec![Edit::Move { ids: vec![part], delta: [1e11, 0.] }]);
            p.run(Command::Delete, window, cx);
            assert_eq!(p.held.len(), 1);
            drop(hold);
        });
        pane.settled(cx).await;
        pane.on(cx, |p, _, _| {
            is_shown(p);
            assert!(!all(p).contains(&ids[1]));
            p.history(false).unwrap();
            assert!(text(p) == before && !steps(p).0);
        });
    });
}

/// Whoever waits for a while has a turn of its own, which the thread needs.
#[cfg(target_os = "linux")]
#[test]
fn a_turn_is_given_away_while_an_edit_is_waited_for() {
    with_board(tracks(""), async |pane, mut cx| {
        let cx = &mut cx;
        pane.on(cx, |p, _, _| {
            let ids = all(p);
            p.patience = deferred::PATIENCE;
            let hold = agents::person();
            p.commit(vec![Edit::Delete { ids: ids[..1].to_vec() }]);
            assert!(!p.sheet().unwrap().doc.has_pending_commit() && p.sheet().unwrap().doc.waits() == 0);
            is_shown(p);
            // It is over before the edit is made: the turn is gone, and the edit comes later.
            p.patience = Duration::from_nanos(1);
            p.commit(vec![Edit::Delete { ids: ids[1..2].to_vec() }]);
            drop(hold);
        });
        pane.settled(cx).await;
        pane.on(cx, |p, _, _| {
            is_shown(p);
            assert_eq!(all(p).len(), ALL - 2);
            drop(agents::person());
        });
    });
}

#[cfg(target_os = "linux")]
#[test]
fn what_cannot_be_shown_where_it_goes_is_made_all_the_same() {
    let locked = r#" (segment (start 20 40) (end 25 40) (width 0.25) (locked yes) (layer "F.Cu") (uuid "22222222-0000-4000-8000-000000000001"))"#;
    with_board(tracks(locked), async |pane, mut cx| {
        pane.on(&mut cx, |p, _, _| {
            let everything = all(p);
            let held = p.sheet().unwrap().doc.find("22222222-0000-4000-8000-000000000001").unwrap();
            let ids: Vec<u64> = everything.iter().copied().filter(|i| *i != held).collect();
            let until = |p: &mut KicadBloodPane, ids: &[u64], delta: XY| {
                let hold = agents::person();
                drop_by(p, ids, delta);
                let until = p.sheet().unwrap().doc.pending_until();
                drop(hold);
                p.land_moves(true);
                is_shown(p);
                until
            };
            // One of them is locked.
            assert_eq!(until(p, &everything, [1., 0.]), Some(Until::Held));
            p.message = None;
            assert_eq!(until(p, &ids[..1], [0., 15.]), Some(Until::Moved));
            assert_eq!(until(p, &ids, [0.; 2]), Some(Until::Held));
            // There are constraints, or nobody has looked yet: they are solved with it, which is done here.
            let cache = std::mem::take(&mut p.constraint_cache);
            let was = p.sheet().unwrap().doc.revision();
            drop_by(p, &ids, [3., 0.]);
            p.land_moves(true);
            is_shown(p);
            assert!(p.sheet().unwrap().doc.revision() != was);
            p.constraint_cache = cache;
        });
    });
}

/// An agent gets at the board between the drop and the move.
#[cfg(target_os = "linux")]
#[test]
fn a_move_goes_by_what_an_agent_did_just_before_it() {
    with_board(tracks(""), async |pane, mut cx| {
        let cx = &mut cx;
        let agent = |p: &mut KicadBloodPane, edit: Edit| {
            let path = p.sheet().unwrap().doc.path().to_owned();
            Document::join(&path).unwrap().apply_actor("agent", &edit).unwrap();
        };
        // What it changed is moved with the rest.
        let was = pane.on(cx, |p, _, _| {
            let (ids, was) = (all(p), bounds(p));
            let hold = agents::person();
            drop_by(p, &ids, [2., 0.]);
            agent(p, Edit::Move { ids: ids[..1].to_vec(), delta: [-5., 0.] });
            p.sync();
            drop(hold);
            was
        });
        pane.draw(cx);
        pane.landed(cx).await;
        pane.on(cx, |p, _, _| {
            assert_eq!(p.message, None);
            is_shown(p);
            same(bounds(p), [was[0] - 3., was[1], was[2] + 2., was[3]]);
        });
        // What is gone cannot be: all stays where it was, and the person is told.
        let (was, before) = pane.on(cx, |p, _, _| {
            let ids = all(p);
            let hold = agents::person();
            drop_by(p, &ids, [2., 0.]);
            drop_by(p, &ids, [2., 0.]);
            assert!(p.sheet().unwrap().doc.pending_whole());
            agent(p, Edit::Delete { ids: ids[..1].to_vec() });
            drop(hold);
            (was, ids.len())
        });
        pane.draw(cx);
        pane.landed(cx).await;
        pane.on(cx, |p, _, _| {
            assert!(p.message.is_some(), "nobody was told");
            is_shown(p);
            assert_eq!(all(p).len(), before - 1);
            same(bounds(p), by(was, [2., 0.]));
        });
    });
}

/// Everything by hand: the window is drawn and the mouse used while the first drop is still being made.
#[cfg(target_os = "linux")]
#[test]
fn the_mouse_does_not_wait_for_a_drop() {
    with_board(tracks(""), async |pane, mut cx| {
        let cx = &mut cx;
        pane.draw(cx);
        let was = pane.on(cx, |p, _, _| {
            p.sheet().unwrap().view.set_camera([35., 27.], 15.);
            let ids = all(p);
            choose(p, &ids);
            bounds(p)
        });
        pane.draw(cx);
        let place = |p: &mut KicadBloodPane, [x, y]: XY| {
            let (view, at) = (&p.sheet().unwrap().view, |x, y| gpui::point(gpui::px(x), gpui::px(y)));
            let (o, e) = (view.world(at(0., 0.)), view.world(at(100., 100.)));
            at(((x - o[0]) * 100. / (e[0] - o[0])) as f32, ((y - o[1]) * 100. / (e[1] - o[1])) as f32)
        };
        let press = |cx: &mut AsyncApp, at: XY| pane.on(cx, |p, window, cx| {
            let position = place(p, at);
            p.mouse_down(&MouseDownEvent { button: MouseButton::Left, position, modifiers: Default::default(), click_count: 1, first_mouse: false }, window, cx)
        });
        let drag = |cx: &mut AsyncApp, at: XY| pane.on(cx, |p, window, cx| {
            let position = place(p, at);
            p.mouse_move(&MouseMoveEvent { position, pressed_button: Some(MouseButton::Left), modifiers: Default::default() }, window, cx)
        });
        let release = |cx: &mut AsyncApp, at: XY| pane.on(cx, |p, window, cx| {
            let position = place(p, at);
            p.mouse_up(&MouseUpEvent { button: MouseButton::Left, position, modifiers: Default::default(), click_count: 1 }, window, cx)
        });
        let hold = agents::person();
        for (from, to) in [([20.25, 20.], [24.25, 22.]), ([24.25, 22.], [23.25, 25.])] {
            press(cx, from);
            for i in 1..=4 {
                let part = |a: f64, b: f64| a + (b - a) * f64::from(i) / 4.;
                drag(cx, [part(from[0], to[0]), part(from[1], to[1])]);
                pane.draw(cx);
            }
            assert!(pane.on(cx, |p, _, _| p.sheet().unwrap().scene.carry.is_some()), "nothing is carried");
            release(cx, to);
            pane.draw(cx);
            pane.on(cx, |p, _, _| {
                assert!(p.sheet().unwrap().doc.pending_whole(), "{:?}", p.message);
                same(bounds(p), by(was, [to[0] - 20.25, to[1] - 20.]));
            });
        }
        // A click on one item leaves only that selected, one beside them none.
        for (at, left) in [([24.25, 25.], 1), ([18., 18.], 0)] {
            press(cx, at);
            release(cx, at);
            pane.draw(cx);
            assert_eq!(pane.on(cx, |p, _, _| p.sheet().unwrap().tools.selection.len()), left);
        }
        // A box over the first two columns.
        press(cx, [22.5, 24.5]);
        drag(cx, [24.9, 30.]);
        drag(cx, [24.9, 34.6]);
        release(cx, [24.9, 34.6]);
        pane.on(cx, |p, _, _| {
            assert_eq!(p.sheet().unwrap().tools.selection.len(), 20);
            assert_eq!(p.sheet().unwrap().doc.waits(), 0, "something waited for the moves");
            assert!(p.sheet().unwrap().doc.pending_whole());
        });
        drop(hold);
        pane.landed(cx).await;
        pane.on(cx, |p, _, _| {
            is_shown(p);
            same(bounds(p), by(was, [3., 5.]));
            assert_eq!(p.sheet().unwrap().tools.selection.len(), 20);
        });
    });
}

#[cfg(target_os = "linux")]
#[test]
fn claims_are_compared_only_with_those_there_are() {
    with_board(tracks(""), async |pane, mut cx| {
        pane.on(&mut cx, |p, _, _| {
            let (ids, area) = (all(p), bounds(p));
            let sheet = p.sheet().unwrap();
            let hold = |sheet: &mut Sheet| sheet.shared.person(Some((area, ids.clone())), true);
            // Without anybody else on the board nothing is claimed.
            let _beside = Document::join(sheet.doc.path()).unwrap();
            assert!(sheet.doc.served());
            // One that an agent has is taken over by the person, who is told.
            let claim = Claim { token: 99, actor: "agent".into(), human: false, uuids: vec![sheet.doc.uuid(ids[0]).unwrap()], areas: vec![], expires: Instant::now() + CLAIM };
            sheet.others = vec![(claim, None)];
            hold(sheet);
            assert_eq!(sheet.mirror(), (vec!["agent".to_owned()], Ok(())));
            assert!(sheet.others.is_empty());
            // With nobody there the claim is made all the same, and nobody lost one.
            sheet.shared.person(None, false);
            assert_eq!(sheet.mirror(), (vec![], Ok(())));
            assert!(sheet.mirrored.is_empty());
            hold(sheet);
            assert_eq!(sheet.mirror(), (vec![], Ok(())));
            assert_eq!(sheet.mirrored.len(), 1);
            // An agent cannot have one of the items by its name either, wherever it is.
            assert!(sheet.doc.claim(Some("agent"), &ids[..1], &[], 1000).is_err());
            assert!(sheet.doc.apply_actor("agent", &Edit::Delete { ids: ids[..1].to_vec() }).is_err());
        });
    });
}

/// The mouse as a person has it, in the millimetres of the board.
#[cfg(target_os = "linux")]
impl Pane {
    fn at(&self, cx: &mut AsyncApp, [x, y]: XY, f: impl FnOnce(&mut KicadBloodPane, gpui::Point<gpui::Pixels>, &mut Window, &mut Context<KicadBloodPane>)) {
        self.on(cx, |p, window, cx| {
            let (view, at) = (&p.sheet().unwrap().view, |x, y| gpui::point(gpui::px(x), gpui::px(y)));
            let (o, e) = (view.world(at(0., 0.)), view.world(at(100., 100.)));
            let position = at(((x - o[0]) * 100. / (e[0] - o[0])) as f32, ((y - o[1]) * 100. / (e[1] - o[1])) as f32);
            f(p, position, window, cx)
        })
    }
    fn press(&self, cx: &mut AsyncApp, at: XY) {
        self.at(cx, at, |p, position, window, cx| p.mouse_down(&MouseDownEvent { button: MouseButton::Left, position, modifiers: Default::default(), click_count: 1, first_mouse: false }, window, cx))
    }
    fn release(&self, cx: &mut AsyncApp, at: XY) {
        self.at(cx, at, |p, position, window, cx| p.mouse_up(&MouseUpEvent { button: MouseButton::Left, position, modifiers: Default::default(), click_count: 1 }, window, cx))
    }
    fn drag(&self, cx: &mut AsyncApp, from: XY, to: XY) {
        self.press(cx, from);
        for i in 1..=4 {
            let part = |a: f64, b: f64| a + (b - a) * f64::from(i) / 4.;
            self.at(cx, [part(from[0], to[0]), part(from[1], to[1])], |p, position, window, cx| p.mouse_move(&MouseMoveEvent { position, pressed_button: Some(MouseButton::Left), modifiers: Default::default() }, window, cx));
            self.draw(cx);
        }
        self.release(cx, to);
        self.draw(cx);
    }
}

/// Most of a board is dropped twice and let go by hand, all before the first is made.
#[cfg(target_os = "linux")]
#[test]
fn the_mouse_does_not_wait_for_a_part_of_a_board_either() {
    with_board(tracks(""), async |pane, mut cx| {
        let cx = &mut cx;
        pane.draw(cx);
        let (ids, stays, before) = pane.on(cx, |p, _, _| {
            p.sheet().unwrap().view.set_camera([35., 30.], 15.);
            let (ids, before) = (all(p), text(p));
            choose(p, &ids[..270]);
            (ids[..270].to_vec(), ids[270], before)
        });
        pane.draw(cx);
        let hold = agents::person();
        pane.drag(cx, [20.25, 20.], [20.25, 32.]);
        pane.on(cx, |p, _, _| {
            let sheet = p.sheet().unwrap();
            assert!(sheet.doc.has_pending_commit() && !sheet.doc.pending_whole(), "{:?}", p.message);
            // What was moved is where it is seen, and what was not where it was.
            assert_eq!((hit(p, [20.25, 32.]), hit(p, [20.25, 20.]), hit(p, [20.25, 29.])), (Some(ids[0]), None, Some(stays)));
            let (sheet, filter) = p.picked().unwrap();
            assert_eq!(sheet.picking(filter).1.within([19.5, 28.5, 20.9, 33.5], false).len(), 3);
            let d = sheet.bounds_of(&ids[..1]).unwrap();
            assert!((d[1] - 31.875).abs() < 1e-5, "{d:?}");
        });
        // Taken up again where it is now, and put down with what was made of it.
        pane.drag(cx, [20.25, 32.], [22.25, 31.]);
        pane.on(cx, |p, _, _| {
            let sheet = p.sheet().unwrap();
            assert_eq!(sheet.scene.dropped.as_ref().map(|d| d.by), Some([2., 11.]));
            assert_eq!((sheet.doc.waits(), sheet.tools.selection.len()), (0, 270));
        });
        // A click beside it lets go of it. It stays where it is.
        pane.press(cx, [18., 18.]);
        pane.release(cx, [18., 18.]);
        pane.draw(cx);
        pane.on(cx, |p, _, _| {
            let sheet = p.sheet().unwrap();
            assert!(sheet.tools.selection.is_empty() && sheet.scene.selected.is_empty());
            assert!(sheet.doc.has_pending_commit() && sheet.scene.dropped.as_ref().is_some_and(|d| d.ids.len() == 270));
            assert_eq!(sheet.doc.waits(), 0, "something waited for the moves");
            assert_eq!(hit(p, [22.25, 31.]), Some(ids[0]));
        });
        drop(hold);
        pane.landed(cx).await;
        pane.on(cx, |p, _, _| {
            assert_eq!(p.message, None);
            is_shown(p);
            assert_eq!((hit(p, [22.25, 31.]), hit(p, [20.25, 29.])), (Some(ids[0]), Some(stays)));
            p.history(false).unwrap();
            p.history(false).unwrap();
            assert!(text(p) == before && !steps(p).0, "each is a step of its own");
        });
        // Something else is chosen meanwhile.
        pane.on(cx, |p, _, _| {
            choose(p, &ids);
            let hold = agents::person();
            drop_by(p, &ids, [0., 12.]);
            p.sync();
            assert!(p.sheet().unwrap().doc.has_pending_commit());
            choose(p, &[stays]);
            let sheet = p.sheet().unwrap();
            assert!(sheet.doc.has_pending_commit() && sheet.scene.dropped.is_some());
            assert_eq!(sheet.doc.waits(), 0, "something waited for the moves");
            drop(hold);
        });
        pane.settled(cx).await;
        pane.on(cx, |p, _, _| {
            is_shown(p);
            assert_eq!(p.sheet().unwrap().scene.selected.iter().copied().collect::<Vec<_>>(), [stays]);
        });
    });
}

#[cfg(target_os = "linux")]
#[test]
fn what_is_out_of_sight_does_not_make_a_board_a_part() {
    let edge = r#" (gr_line (start 15 15) (end 55 15) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts") (uuid "33333333-0000-4000-8000-000000000001"))"#;
    with_board(tracks(edge), async |pane, mut cx| {
        let cx = &mut cx;
        let (ids, layer) = pane.on(cx, |p, _, _| {
            let sheet = p.sheet().unwrap();
            let edge = sheet.doc.find("33333333-0000-4000-8000-000000000001").unwrap();
            let layer = sheet.scene.items().iter().find(|i| i.id == edge).unwrap().layer;
            let ids: Vec<u64> = all(p).into_iter().filter(|i| *i != edge).collect();
            let sheet = p.sheet().unwrap();
            let set: IdSet = ids.iter().copied().collect();
            assert_eq!(sheet.is_all(&set), None, "the edge is seen and stays");
            sheet.scene.hidden.insert(layer);
            assert_eq!(sheet.is_all(&set), Some(true));
            assert_eq!(sheet.is_all(&ids[1..].iter().copied().collect()), None);
            sheet.scene.hidden.clear();
            assert_eq!(sheet.is_all(&set.iter().copied().chain([edge]).collect()), Some(false));
            sheet.scene.hidden.insert(layer);
            choose(p, &ids);
            (ids, layer)
        });
        pane.draw(cx);
        pane.on(cx, |p, _, _| {
            let hold = agents::person();
            drop_by(p, &ids, [7., 3.]);
            p.sync();
            let sheet = p.sheet().unwrap();
            assert!(sheet.doc.pending_whole() && sheet.scene.dropped.is_none());
            assert_eq!((sheet.scene.shift, sheet.doc.waits()), ([7., 3.], 0));
            drop(hold);
        });
        pane.draw(cx);
        pane.landed(cx).await;
        pane.on(cx, |p, _, _| is_shown(p));
        // It is looked at meanwhile.
        pane.on(cx, |p, _, _| {
            let hold = agents::person();
            drop_by(p, &ids, [1., 0.]);
            p.sync();
            p.sheet().unwrap().scene.hidden.remove(&layer);
            p.sync();
            assert_eq!(p.sheet().unwrap().doc.waits(), 0);
            drop(hold);
        });
        pane.settled(cx).await;
        pane.on(cx, |p, _, _| is_shown(p));
    });
}

/// None of it can be made: the document has to be what it was, with all that is known of it.
#[cfg(target_os = "linux")]
#[test]
fn a_move_that_is_refused_leaves_the_board_as_it_was() {
    with_board(tracks(&part(1, 20)), async |pane, mut cx| {
        let cx = &mut cx;
        for rest in [0, 100] {
            let (ids, was, before) = pane.on(cx, |p, _, _| {
                let part = p.sheet().unwrap().doc.find(PART).unwrap();
                let ids: Vec<u64> = all(p).into_iter().filter(|i| *i != part).skip(rest).chain([part]).collect();
                choose(p, &ids);
                (ids, bounds(p), text(p))
            });
            pane.on(cx, |p, _, _| {
                // So far that the part cannot be there, which is known when some of it is done.
                drop_by(p, &ids, [1e11, 0.]);
                assert!(p.sheet().unwrap().doc.has_pending_commit(), "{:?}", p.message);
            });
            pane.draw(cx);
            pane.landed(cx).await;
            pane.on(cx, |p, _, _| {
                let said = p.message.take().expect("nobody was told");
                assert!(!said.contains("scene"), "{said}");
                is_shown(p);
                same(bounds(p), was);
                assert!(text(p) == before && !p.sheet().unwrap().doc.dirty());
                // And it goes on from there.
                assert_eq!(hit(p, [29.25, 29.]), Some(ids[279 - rest]));
                drop_by(p, &ids, [0., 30.]);
                p.land_moves(true);
                assert_eq!(p.message, None);
                is_shown(p);
                assert_eq!(hit(p, [29.25, 59.]), Some(ids[279 - rest]));
                p.history(false).unwrap();
                assert!(text(p) == before);
            });
        }
    });
}

/// Another thread may ask the engine something without a turn, which then refuses whatever else comes at that moment.
#[test]
fn a_move_goes_through_while_others_ask_the_engine() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("many.kicad_pcb");
    std::fs::write(&file, tracks("")).unwrap();
    let mut doc = Document::join(&file).unwrap();
    let scene = doc.scene().unwrap();
    let ids: Vec<u64> = scene.items().iter().map(|i| i.id).collect();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                let other = Document::join(&file).unwrap();
                while !done.load(Ordering::Relaxed) {
                    _ = other.filed(ids[0]);
                }
            });
        }
        let made: Vec<_> = (0..10).map(|_| {
            doc.begin(Work::one(Edit::Move { ids: ids.clone(), delta: [1., 0.] }), Until::AllMoved, &scene, || ()).unwrap();
            doc.flush_pending().unwrap().done.remove(0).remove(0).1
        }).collect();
        done.store(true, Ordering::Relaxed);
        assert!(made.iter().all(Result::is_ok), "{:?}", made.iter().filter_map(|m| m.as_ref().err()).collect::<Vec<_>>());
    });
}

/// Nothing that only moves parts has their names read again.
#[cfg(target_os = "linux")]
#[test]
fn the_outline_stands_while_parts_only_move() {
    with_board(tracks(&(part(1, 20) + &part(2, 30))), async |pane, mut cx| {
        pane.on(&mut cx, |p, window, cx| {
            // The outline does not wait for other tests that have the turn.
            let _turn = agents::person();
            p.patience = deferred::PATIENCE;
            let part = p.sheet().unwrap().doc.find(PART).unwrap();
            let everything: Vec<u64> = all(p);
            let first = p.studio_outline();
            assert_eq!(first.parts.iter().map(|p| (&*p.reference, p.layer.as_deref())).collect::<Vec<_>>(), [("R1", Some("F.Cu")), ("R2", Some("F.Cu"))]);
            let same = |p: &mut KicadBloodPane, what: &str| {
                let now = p.studio_outline();
                assert!(!now.behind && Rc::ptr_eq(&first.parts, &now.parts) && Rc::ptr_eq(&first.nets, &now.nets), "read again after {what}");
                // And rightly so.
                assert_eq!(p.sheet().unwrap().outline_parts(true), *now.parts);
            };
            drop_by(p, &[part], [1., 0.]);
            same(p, "a move");
            drop_by(p, &everything, [0., 2.]);
            same(p, "a move of all");
            p.commit(vec![Edit::Rotate { ids: vec![part], center: [20., 50.], degrees: 90. }]);
            assert_eq!(p.message, None);
            same(p, "a turn");
            // On the other side its layer is another, and no name is.
            p.commit(vec![Edit::Flip { ids: vec![part], center: [20., 50.], mirror: Default::default() }]);
            let read = p.outlined.as_ref().map(|k| k.0.2);
            assert_eq!(read, Some(p.sheet().unwrap().doc.revision()), "{:?}", p.message);
            let now = p.studio_outline();
            assert!(Rc::ptr_eq(&first.nets, &now.nets));
            assert_eq!(now.parts.iter().map(|p| p.layer.as_deref()).collect::<Vec<_>>(), [Some("B.Cu"), Some("F.Cu")]);
            assert_eq!(p.sheet().unwrap().outline_parts(true), *now.parts);
            // Whatever can change more than that has it read.
            let stale = |p: &mut KicadBloodPane, what: &str| {
                let of = p.outlined.as_ref().map(|k| k.0.2);
                assert_ne!(of, Some(p.sheet().unwrap().doc.revision()), "kept after {what}: {:?}", p.message);
                let now = p.studio_outline();
                assert_eq!(p.sheet().unwrap().outline_parts(true), *now.parts);
                now.parts.iter().map(|p| p.reference.clone()).collect::<Vec<_>>()
            };
            p.run(Command::Undo, window, cx);
            stale(p, "undo");
            p.run(Command::Redo, window, cx);
            stale(p, "redo");
            p.commit(vec![Edit::SetProperty { id: part, key: "Reference".into(), value: "R9".into() }]);
            assert_eq!(stale(p, "another name"), ["R2", "R9"]);
            p.commit(vec![Edit::Delete { ids: vec![part] }]);
            assert_eq!(stale(p, "a deletion"), ["R2"]);
            // An agent's edit beside the person's move.
            let path = p.sheet().unwrap().doc.path().to_owned();
            let hold = agents::person();
            p.patience = Duration::ZERO;
            let tracks = &all(p)[..200].to_vec();
            drop_by(p, tracks, [0., 1.]);
            let mut agent = Document::join(&path).unwrap();
            let other = agent.find("44444444-0000-4000-8000-000000000002").unwrap();
            agent.apply_actor("agent", &Edit::SetProperty { id: other, key: "Reference".into(), value: "R7".into() }).unwrap();
            p.land_moves(true);
            assert_eq!(stale(p, "an agent's edit"), ["R7"]);
            drop(hold);
        });
    });
}

/// What is claimed for the person is the same whichever way its items are asked for.
#[test]
fn what_has_a_uuid_is_known_without_writing_it() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("many.kicad_pcb");
    std::fs::write(&file, tracks(r#" (segment (start 20 40) (end 25 40) (width 0.25) (layer "F.Cu"))"#)).unwrap();
    let mut doc = Document::join(&file).unwrap();
    let ids: Vec<u64> = doc.scene().unwrap().items().iter().map(|i| i.id).chain([0, 1 << 40, 1 << 63 | 4, 1 << 51 | 7, u64::MAX]).collect();
    for id in ids {
        assert_eq!(doc.has_uuid(id), doc.uuid(id).is_ok(), "{id}");
    }
}

#[test]
fn a_document_that_is_closed_waits_for_its_moves() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("many.kicad_pcb");
    std::fs::write(&file, tracks("")).unwrap();
    let mut doc = Document::join(&file).unwrap();
    let other = Document::join(&file).unwrap();
    let scene = doc.scene().unwrap();
    let ids: Vec<u64> = scene.items().iter().map(|i| i.id).collect();
    let rung = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hold = agents::person();
    let bell = rung.clone();
    doc.begin(Work::one(Edit::Move { ids: ids.clone(), delta: [1., 0.] }), Until::AllMoved, &scene, move || _ = bell.fetch_add(1, std::sync::atomic::Ordering::SeqCst)).unwrap();
    // A part does not join moves of all, nor does anything but a move.
    assert!(doc.begin(Work::one(Edit::Move { ids: ids[..200].to_vec(), delta: [1., 0.] }), Until::Moved, &scene, || ()).is_err());
    assert!(doc.begin(Work::one(Edit::Delete { ids: ids.clone() }), Until::AllMoved, &scene, || ()).is_err());
    drop(doc);
    assert_eq!(rung.load(std::sync::atomic::Ordering::SeqCst), 1, "the thread is still there");
    drop(hold);
    let mut other = other;
    drop(other.turn().unwrap());
    assert!((other.scene().unwrap().content_bounds().unwrap()[0] - 20.875).abs() < 1e-5);
}

/// A part joins moves of the same part, in whatever order it is named, and of no other.
#[test]
fn moves_of_the_same_items_follow_each_other() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("many.kicad_pcb");
    std::fs::write(&file, tracks("")).unwrap();
    let mut doc = Document::join(&file).unwrap();
    let scene = doc.scene().unwrap();
    let ids: Vec<u64> = scene.items().iter().map(|i| i.id).collect();
    let hold = agents::person();
    let mut go = |ids: Vec<u64>, whole| doc.begin(Work::one(Edit::Move { ids, delta: [0., 20.] }), if whole { Until::AllMoved } else { Until::Moved }, &scene, || ()).is_ok();
    assert!(go(ids[..200].to_vec(), false));
    assert!(!go(ids[..199].to_vec(), false) && !go(ids[1..201].to_vec(), false) && !go(ids.clone(), true));
    assert!(go(ids[..200].iter().rev().copied().collect(), false));
    drop(hold);
    let landed = doc.flush_pending().unwrap();
    assert!(landed.done.len() == 2 && landed.done.iter().flatten().all(|d| d.1.is_ok()));
    assert!((doc.scene().unwrap().content_bounds().unwrap()[3] - 66.125).abs() < 1e-5, "{:?}", doc.scene().unwrap().content_bounds());
}

/// What holds up the window, and when an edit is seen, on a board or sheet of the person's own: `KB_TEST_BOARD`, which
/// is copied.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "a measurement, on a large board"]
fn profile_what_the_window_waits_for() {
    let board = PathBuf::from(std::env::var_os("KB_TEST_BOARD").expect("KB_TEST_BOARD"));
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("large").with_extension(board.extension().unwrap());
    for end in ["kicad_pcb", "kicad_sch", "kicad_pro", "kicad_dru"] {
        _ = std::fs::copy(board.with_extension(end), file.with_extension(end));
    }
    with_file(file, async |pane, mut cx| {
        let cx = &mut cx;
        let calm = async |cx: &mut AsyncApp| {
            pane.settled(cx).await;
            for _ in 0..30 {
                pane.draw(cx);
                cx.background_executor().timer(Duration::from_millis(30)).await;
            }
        };
        calm(cx).await;
        // As the app has it, not as the tests do.
        pane.on(cx, |p, window, cx| {
            p.patience = Duration::from_millis(5);
            p.run(Command::SelectAll, window, cx);
        });
        let (ids, part, track) = pane.on(cx, |p, _, _| {
            let ids = p.sheet().unwrap().tools.ordered();
            let board = p.mode() == EditorMode::Pcb;
            let mut of = |kind: &str| ids.iter().copied().find(|id| p.sheet().unwrap().doc.kind(*id).is_ok_and(|k| k.0 == kind) && (!board || p.sheet().unwrap().doc.movable(&[*id])));
            (ids.clone(), of("footprint").or_else(|| of("symbol")), of("track").or_else(|| of("wire")))
        });
        eprintln!("{} items, {} shapes", ids.len(), pane.on(cx, |p, _, _| p.sheet().unwrap().scene.items().len()));
        let free: Vec<u64> = pane.on(cx, |p, _, _| ids.iter().copied().filter(|id| p.mode() != EditorMode::Pcb || p.sheet().unwrap().doc.movable(&[*id])).collect());
        let center = pane.on(cx, |p, _, _| { let [l, u, r, d] = bounds(p); [(l + r) / 2., (u + d) / 2.] });
        type Do = Box<dyn Fn(&mut KicadBloodPane, &mut Window, &mut Context<KicadBloodPane>)>;
        let edit = |e: Edit| -> Do { Box::new(move |p, _, _| p.commit(vec![e.clone()])) };
        let run = |c: Command| -> Do { Box::new(move |p, w, cx| p.run(c, w, cx)) };
        let pick = |ids: Vec<u64>| -> Do { Box::new(move |p, _, _| p.sheet().unwrap().tools.choose(&ids)) };
        let mut all: Vec<(&str, Do)> = vec![("select nothing", pick(vec![])), ("select all", pick(ids.clone())), ("select nothing", pick(vec![]))];
        for (name, ids) in [("a track", track.into_iter().collect::<Vec<_>>()), ("a part", part.into_iter().collect()), ("a third", free[..free.len() / 3].to_vec()), ("all", free.clone())] {
            if ids.is_empty() { continue }
            eprintln!("{name}: {} items", ids.len());
            all.extend([
                ("select", pick(ids.clone())),
                ("move", edit(Edit::Move { ids: ids.clone(), delta: [1., 2.] })),
                ("undo", run(Command::Undo)),
                ("rotate", edit(Edit::Rotate { ids: ids.clone(), center, degrees: 90. })),
                ("undo", run(Command::Undo)),
                ("delete", edit(Edit::Delete { ids })),
                ("undo", run(Command::Undo)),
            ]);
        }
        for (name, go) in all {
            calm(cx).await;
            crate::profiler::start();
            let (none, began) = (pane.on(cx, |p, _, _| p.sheet().unwrap().doc.waits()), Instant::now());
            let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
            pane.on(cx, |p, window, cx| {
                go(p, window, cx);
                p.sync();
            });
            let first = ms(began);
            let (mut longest, mut frames, mut seen) = (0f64, 0, None);
            while frames < 20 || seen.is_none() {
                let frame = Instant::now();
                pane.draw(cx);
                longest = longest.max(ms(frame));
                frames += 1;
                let there = pane.on(cx, |p, _, _| !p.sheet().unwrap().doc.has_pending_commit() && p.held.is_empty());
                if there && seen.is_none() {
                    seen = Some(ms(began));
                    frames = 0;
                }
                cx.background_executor().timer(Duration::from_millis(1)).await;
            }
            let (waits, said) = pane.on(cx, |p, _, _| (p.sheet().unwrap().doc.waits() - none, p.message.clone()));
            eprintln!("{name:<16} input {first:>7.1} ms, longest frame {longest:>7.1} ms, there after {:>7.0} ms, waited {waits} times {}", seen.unwrap(), said.unwrap_or_default());
            // What took the longest, on any thread.
            let spots = crate::profiler::stop().unwrap().hotspots();
            let long: Vec<String> = spots.iter().filter(|s| s.own > 2.).map(|s| format!("{} {:.0} (most {:.0})", s.name, s.own, s.each.max)).collect();
            eprintln!("    {}", long.join(", "));
        }
    });
}
