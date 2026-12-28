//! Counting up and even gaps, on the real engine.
use super::*;
use core::prelude::v1::test;
use gpui::{Application, EmptyView, WindowOptions};

fn u(n: usize) -> String {
    format!("70000000-0000-4000-8000-{n:012}")
}
const FONT: &str = "(effects (font (size 1 1) (thickness 0.15)))";

/// Opens `file` in a window and lets `check` have the pane once it is there.
fn open(file: PathBuf, mode: EditorMode, check: impl FnOnce(&mut KicadBloodPane) + 'static) {
    let done = std::rc::Rc::new(std::cell::Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let mut pane = None;
        cx.open_window(WindowOptions::default(), |window, cx| {
            let options = Options { started: Instant::now(), path: Some(file), socket: None, timings: false };
            pane = Some(cx.new(|cx| KicadBloodPane::new(options, window, cx)));
            cx.new(|_| EmptyView)
        }).unwrap();
        let pane = pane.unwrap();
        cx.spawn(async move |cx| {
            for i in 0.. {
                assert!(i < 200, "it does not open");
                cx.background_executor().timer(Duration::from_millis(50)).await;
                if pane.update(cx, |p, _| p.sheets.contains_key(&mode)).unwrap() {
                    break;
                }
            }
            pane.update(cx, |p, _| check(p)).unwrap();
            ended.set(true);
            cx.update(|cx| cx.quit()).unwrap();
        }).detach();
    });
    assert!(done.get(), "the check did not finish");
}
fn board(dir: &std::path::Path, all: &str) -> PathBuf {
    let file = dir.canonicalize().unwrap().join("b.kicad_pcb");
    std::fs::write(&file, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (17 "Dwgs.User" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {all})"#)).unwrap();
    file
}
fn x(p: &mut KicadBloodPane, n: usize) -> f64 {
    let sheet = p.sheet().unwrap();
    let id = sheet.doc.find(&u(n)).unwrap();
    sheet.doc.filed(id).unwrap().at[0]
}
fn choose(p: &mut KicadBloodPane, of: &[usize]) -> Vec<u64> {
    let sheet = p.sheet().unwrap();
    let ids: Vec<u64> = of.iter().map(|n| sheet.doc.find(&u(*n)).unwrap()).collect();
    sheet.tools.selection = ids.iter().copied().collect();
    ids
}
fn texts(p: &mut KicadBloodPane, of: std::ops::Range<usize>) -> Vec<String> {
    let sheet = p.sheet().unwrap();
    of.map(|n| {
        let id = sheet.doc.find(&u(n)).unwrap();
        sheet.doc.properties(id).unwrap().into_iter().find(|f| f.0 == "Text").unwrap().1
    }).collect()
}

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn labels_of_one_kind_count_up_in_one_step() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().canonicalize().unwrap().join("top.kicad_sch");
    let item = |n: usize, key: &str, text: &str| {
        let shape = if key.contains('_') { "(shape input) " } else { "" };
        format!(r#"({key} "{text}" {shape}(at 50 {n}0 0) {FONT} (uuid "{}"))"#, u(n))
    };
    let all = [item(1, "label", "D7"), item(2, "label", "AD09"), item(3, "global_label", "G1"), item(4, "hierarchical_label", "H1"), item(5, "text", "µH-09界")].join(" ");
    std::fs::write(&file, format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) {all} (embedded_fonts no))"#, u(99))).unwrap();
    std::fs::write(file.with_extension("kicad_pro"), "{}").unwrap();
    open(file, EditorMode::Schematic, |p| {
        let was = ["D7", "AD09", "G1", "H1", "µH-09界"];
        assert_eq!(texts(p, 1..6), was);
        choose(p, &[1, 2]);
        p.increment(1, 0).unwrap();
        assert_eq!(texts(p, 1..3), ["D8", "AD10"]);
        p.increment(1, 1).unwrap();
        assert_eq!(texts(p, 1..3), ["E8", "AE10"]);
        p.history(false).unwrap();
        assert_eq!(texts(p, 1..3), ["D8", "AD10"], "both go back together");
        p.history(false).unwrap();
        // Of three kinds, two by two, nothing is counted.
        for pair in [[1, 3], [3, 4], [2, 5]] {
            choose(p, &pair);
            assert!(p.increment(1, 0).is_err(), "{pair:?}");
        }
        assert_eq!(texts(p, 1..6), was);
        choose(p, &[3]);
        p.increment(-1, 0).unwrap();
        assert!(p.increment(-1, 0).is_err(), "not below zero");
        choose(p, &[5]);
        p.increment(1, 1).unwrap();
        assert_eq!(texts(p, 3..6), ["G0", "H1", "µI-09界"]);
    });
}

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn gaps_go_by_the_parts_without_texts() {
    let dir = tempfile::tempdir().unwrap();
    let part = |n: usize, x: f64, more: String| format!(r#"(footprint "x:y" (layer "F.Cu") (uuid "{}") (at {x} 10) (attr smd) {more})"#, u(n));
    let pad = |n: usize, x: f64| format!(r#"(pad "1" smd rect (at {x} 0) (size 1 1) (layers "F.Cu") (uuid "{}"))"#, u(n));
    // The pad is 3 mm beside the anchor, and what is written and noted reaches far to the left.
    let middle = format!(r#"(fp_text user "P1" (at -6 0 0) (layer "F.SilkS") (uuid "{}") {FONT}) (fp_line (start -9 0) (end 9 0) (stroke (width 0.1) (type solid)) (layer "Dwgs.User") (uuid "{}")) {}"#, u(20), u(21), pad(22, 3.));
    let all = [
        part(1, 0., pad(11, 0.)), part(2, 10., middle), part(3, 30., pad(13, 0.)),
        part(4, 15., pad(14, 0.)).replace("(attr smd)", "(locked yes) (attr smd)"),
        format!(r#"(gr_text "IOH1" (at 60 20 0) (layer "F.SilkS") (uuid "{}") {FONT})"#, u(5)),
        format!(r#"(gr_text "H1" (at 60 30 0) (layer "F.SilkS") (uuid "{}") {FONT})"#, u(6)),
    ].join(" ");
    open(board(dir.path(), &all), EditorMode::Pcb, |p| {
        let ids = choose(p, &[1, 2, 3]);
        let sheet = p.sheet().unwrap();
        let edges: HashMap<u64, Rect> = sheet.edges(&ids, true).unwrap().into_iter().map(|e| (e.0[0], e.1)).collect();
        let across = [edges[&ids[1]][0], edges[&ids[1]][2]];
        assert!((across[0] - 9.75).abs() < 1e-6 && (across[1] - 13.5).abs() < 1e-6, "{across:?}");
        // Between 0.5 and 29.5 there are 25.25 mm free, 12.625 to each side of 3.75.
        p.align_selection(AlignOp::GapsHorizontally);
        assert!((x(p, 2) - 13.375).abs() < 1e-6, "{} {:?}", x(p, 2), p.message);
        assert_eq!((x(p, 1), x(p, 3)), (0., 30.));
        p.history(false).unwrap();
        assert_eq!(x(p, 2), 10.);
        // Nothing moves with something locked among them.
        choose(p, &[1, 2, 3, 4]);
        for op in [AlignOp::GapsHorizontally, AlignOp::DistributeHorizontally] {
            p.align_selection(op);
            assert!(p.message.as_ref().is_some_and(|m| m.contains("locked")), "{:?}", p.message);
            choose(p, &[1, 2, 3, 4]);
        }
        assert_eq!([1, 2, 3, 4].map(|n| x(p, n)), [0., 10., 30., 15.]);
        // A board leaves out the letters that are easily misread, unless one is there. A part's text counts too.
        choose(p, &[5, 6]);
        p.increment(1, 1).unwrap();
        assert_eq!(texts(p, 5..7), ["IOH1", "J1"], "IOH is a word");
        let sheet = p.sheet().unwrap();
        let own = sheet.scene.pieces.iter().map(|q| q.1).find(|id| !is_pad(*id) && sheet.doc.filed(*id).is_ok_and(|f| f.key == "gr_text")).expect("a text of a part");
        sheet.tools.selection = [own].into();
        p.increment(1, 0).unwrap();
        assert!(p.sheet().unwrap().doc.text().unwrap().contains(r#""P2""#));
    });
}

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn pads_and_groups_take_part_in_gaps() {
    let dir = tempfile::tempdir().unwrap();
    let pad = |n: usize, x: f64| format!(r#"(pad "{n}" smd rect (at {x} 0) (size 1 1) (layers "F.Cu") (uuid "{}"))"#, u(n));
    let part = |n: usize, x: f64, pads: String| format!(r#"(footprint "x:y" (layer "F.Cu") (uuid "{}") (at {x} 10) (attr smd) {pads})"#, u(n));
    let dot = |n: usize, x: f64| format!(r#"(gr_circle (center {x} 40) (end {} 40) (stroke (width 0) (type solid)) (fill yes) (layer "F.SilkS") (uuid "{}"))"#, x + 1., u(n));
    let all = [
        part(1, 0., pad(11, 0.) + &pad(12, 30.) + &pad(13, 20.)),
        format!(r#"(via (at 8 10) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (uuid "{}"))"#, u(2)),
        format!(r#"(via (at 0 60) (size 1) (drill 0.3) (layers "F.Cu" "B.Cu") (uuid "{}"))"#, u(40)),
        format!(r#"(via (at 30 60) (size 1) (drill 0.3) (layers "F.Cu" "B.Cu") (uuid "{}"))"#, u(41)),
        format!(r#"(footprint "x:r" (layer "F.Cu") (uuid "{}") (at 10 60 90) (attr smd) (pad "1" smd rect (at 0 -2) (size 1 1) (layers "F.Cu") (uuid "{}")))"#, u(42), u(43)),
        format!(r#"(footprint "x:back" (layer "B.Cu") (uuid "{}") (at 10 80 90) (attr smd) (pad "1" smd rect (at 0 -2) (size 1 1) (layers "B.Cu") (uuid "{}")))"#, u(50), u(51)),
        format!(r#"(via (at 0 80) (size 1) (drill 0.3) (layers "F.Cu" "B.Cu") (uuid "{}"))"#, u(52)),
        format!(r#"(via (at 30 80) (size 1) (drill 0.3) (layers "F.Cu" "B.Cu") (uuid "{}"))"#, u(53)),
        format!(r#"(footprint "x:lock" (locked yes) (layer "F.Cu") (uuid "{}") (at 10 100) (attr smd) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "{}")))"#, u(60), u(61)),
        format!(r#"(via (at 0 100) (size 1) (drill 0.3) (layers "F.Cu" "B.Cu") (uuid "{}"))"#, u(62)),
        format!(r#"(via (at 30 100) (size 1) (drill 0.3) (layers "F.Cu" "B.Cu") (uuid "{}"))"#, u(63)),
        dot(3, 0.), dot(4, 10.), dot(5, 14.), dot(6, 50.), dot(7, 4.),
        format!(r#"(group "G" (uuid "{}") (members "{}" "{}" "{}"))"#, u(8), u(4), u(5), u(7)),
        // One in another, and one with a single item.
        dot(21, 111.), dot(22, 113.), dot(23, 119.), dot(24, 100.), dot(25, 150.),
        format!(r#"(group "I" (uuid "{}") (members "{}" "{}"))"#, u(31), u(21), u(22)),
        format!(r#"(group "O" (uuid "{}") (members "{}" "{}"))"#, u(32), u(31), u(23)),
        dot(26, 210.), format!(r#"(group "S" (uuid "{}") (members "{}"))"#, u(33), u(26)),
    ].join(" ");
    open(board(dir.path(), &all), EditorMode::Pcb, |p| {
        let sheet = p.sheet().unwrap();
        let via = sheet.doc.find(&u(2)).unwrap();
        let fp1 = sheet.doc.find(&u(1)).unwrap();
        let mut pads: Vec<(u64, Rect)> = vec![];
        for (at, id) in sheet.scene.pieces.iter().copied().filter(|q| is_pad(q.1) && sheet.doc.owner(q.1).ok() == Some(fp1)) {
            if !pads.iter().any(|q| q.0 == id) {
                pads.push((id, sheet.scene.boxes()[at as usize]));
            }
        }
        pads.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
        let [left, inner, right] = [0, 1, 2].map(|i| pads[i].0);
        // Both ends are pads of one footprint, which stays.
        sheet.tools.selection = [left, right, via].into();
        p.align_selection(AlignOp::GapsHorizontally);
        assert_eq!((x(p, 2), x(p, 1)), (15., 0.), "{:?}", p.message);
        p.history(false).unwrap();
        assert_eq!(x(p, 2), 8.);
        // A pad between two others moves alone, leaving its footprint and outer pads in place, as in KiCad.
        p.sheet().unwrap().tools.selection = [left, inner, right].into();
        p.align_selection(AlignOp::GapsHorizontally);
        let pad_x = |p: &mut KicadBloodPane, pad_id: u64| {
            let s = p.sheet().unwrap();
            let at = s.scene.pieces.iter().find(|q| q.1 == pad_id).unwrap().0 as usize;
            let b = s.scene.boxes()[at];
            0.5 * (b[0] + b[2])
        };
        assert_eq!(x(p, 1), 0., "footprint stays put");
        assert!((pad_x(p, left) - 0.).abs() < 1e-6 && (pad_x(p, right) - 30.).abs() < 1e-6);
        assert!((pad_x(p, inner) - 15.).abs() < 1e-6, "inner pad moved alone to 15: {}", pad_x(p, inner));
        p.history(false).unwrap();
        assert!((pad_x(p, inner) - 20.).abs() < 1e-6, "undo restored inner pad to 20: {}", pad_x(p, inner));
        // A pad of a 90-degree rotated footprint between two vias moves alone, leaving its footprint at (10, 60).
        let (v_left, v_right) = (p.sheet().unwrap().doc.find(&u(40)).unwrap(), p.sheet().unwrap().doc.find(&u(41)).unwrap());
        let rot_pad = {
            let s = p.sheet().unwrap();
            let fp = s.doc.find(&u(42)).unwrap();
            s.scene.pieces.iter().find(|q| is_pad(q.1) && s.doc.owner(q.1).ok() == Some(fp)).unwrap().1
        };
        assert!((pad_x(p, rot_pad) - 8.).abs() < 1e-6, "rotated pad starts at 8: {}", pad_x(p, rot_pad));
        p.sheet().unwrap().tools.selection = [v_left, rot_pad, v_right].into();
        p.align_selection(AlignOp::GapsHorizontally);
        assert_eq!(x(p, 42), 10., "rotated footprint stays put");
        assert!((pad_x(p, rot_pad) - 15.).abs() < 1e-6, "rotated pad moved alone to 15: {}", pad_x(p, rot_pad));
        p.history(false).unwrap();
        assert!((pad_x(p, rot_pad) - 8.).abs() < 1e-6, "undo restored rotated pad to 8: {}", pad_x(p, rot_pad));
        // Same on the back (B.Cu), rotated 90 degrees: pad moves alone to 15, footprint stays at 10.
        let (vb_l, vb_r) = (p.sheet().unwrap().doc.find(&u(52)).unwrap(), p.sheet().unwrap().doc.find(&u(53)).unwrap());
        let back_pad = {
            let s = p.sheet().unwrap();
            let fp = s.doc.find(&u(50)).unwrap();
            s.scene.pieces.iter().find(|q| is_pad(q.1) && s.doc.owner(q.1).ok() == Some(fp)).unwrap().1
        };
        assert!((pad_x(p, back_pad) - 8.).abs() < 1e-6, "B.Cu rotated pad starts at 8: {}", pad_x(p, back_pad));
        p.sheet().unwrap().tools.selection = [vb_l, back_pad, vb_r].into();
        p.align_selection(AlignOp::GapsHorizontally);
        assert_eq!(x(p, 50), 10., "B.Cu rotated footprint stays put");
        assert!((pad_x(p, back_pad) - 15.).abs() < 1e-6, "B.Cu rotated pad moved alone to 15: {}", pad_x(p, back_pad));
        p.history(false).unwrap();
        assert!((pad_x(p, back_pad) - 8.).abs() < 1e-6, "undo restored B.Cu rotated pad to 8: {}", pad_x(p, back_pad));
        // A pad of a locked footprint counts as locked: nothing moves.
        let (vl_l, vl_r) = (p.sheet().unwrap().doc.find(&u(62)).unwrap(), p.sheet().unwrap().doc.find(&u(63)).unwrap());
        let lock_pad = {
            let s = p.sheet().unwrap();
            let fp = s.doc.find(&u(60)).unwrap();
            s.scene.pieces.iter().find(|q| is_pad(q.1) && s.doc.owner(q.1).ok() == Some(fp)).unwrap().1
        };
        p.sheet().unwrap().tools.selection = [vl_l, lock_pad, vl_r].into();
        p.align_selection(AlignOp::GapsHorizontally);
        assert!(p.message.as_ref().is_some_and(|m| m.contains("locked")), "{:?}", p.message);
        assert!((pad_x(p, lock_pad) - 10.).abs() < 1e-6 && x(p, 60) == 10., "locked footprint pad must not move");
        // Loose, a group of 3, 9 and 15 wide apart, loose: the group goes as one, from 2.75..15.25 to 18.75..31.25.
        let all = [3, 4, 5, 6, 7];
        for op in [AlignOp::GapsHorizontally, AlignOp::DistributeHorizontally] {
            choose(p, &all);
            p.align_selection(op);
            let now = all.map(|n| x(p, n));
            assert_eq!([now[0], now[3]], [0., 50.]);
            assert!([10., 14., 4.].iter().zip([now[1], now[2], now[4]]).all(|(was, is)| (is - was - 16.).abs() < 1e-6), "{op:?} {now:?}");
            p.history(false).unwrap();
        }
        // 110 to 120 reaches 0.5 further to the left, where a group is in the group, and 0.25 to the right.
        let ids = choose(p, &[21, 22, 23, 26]);
        let edges = p.sheet().unwrap().edges(&ids, true).unwrap();
        let of = |n: usize| edges.iter().find(|e| e.0.contains(&ids[n])).unwrap();
        assert_eq!((of(0).0.len(), of(0).1[0], of(0).1[2]), (3, 109.5, 120.25));
        assert_eq!((of(3).0.len(), of(3).1[0], of(3).1[2]), (1, 208.75, 211.25));
        choose(p, &[24, 21, 22, 23, 25]);
        p.align_selection(AlignOp::GapsHorizontally);
        // 101 to 149 with 10.75 in it: the group starts at 119.625.
        assert!((x(p, 21) - 121.125).abs() < 1e-6 && (x(p, 23) - 129.125).abs() < 1e-6, "{} {:?}", x(p, 21), p.message);
        p.history(false).unwrap();
        // In the entered group its members are by themselves.
        let sheet = p.sheet().unwrap();
        sheet.entered_group = Some(sheet.doc.find(&u(8)).unwrap());
        choose(p, &[4, 5, 7]);
        p.align_selection(AlignOp::GapsHorizontally);
        assert_eq!([4, 5, 7].map(|n| x(p, n)), [9., 14., 4.], "{:?}", p.message);
    });
}
