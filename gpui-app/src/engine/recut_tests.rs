use crate::editors::recut::{No, Recut};
use crate::editors::tools::Edit;
use crate::engine::Document;
use core::prelude::v1::test;

const BOARD: &str = r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4")
(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user) (17 "Dwgs.User" user)) (setup (pad_to_mask_clearance 0))
(gr_line (start 10 10) (end 50 10) (stroke (width 0.2) (type dash)) (layer "Dwgs.User") (uuid "11111111-0000-4000-8000-000000000001"))
(gr_line (start 20 5) (end 20 15) (stroke (width 0.1) (type solid)) (layer "Dwgs.User") (uuid "11111111-0000-4000-8000-000000000002"))
(gr_line (start 30 5) (end 30 15) (stroke (width 0.1) (type solid)) (layer "F.SilkS") (uuid "11111111-0000-4000-8000-000000000003"))
(gr_circle (center 80 20) (end 90 20) (stroke (width 0.1) (type solid)) (fill yes) (layer "Dwgs.User") (uuid "11111111-0000-4000-8000-000000000004"))
(gr_line (start 80 5) (end 80 35) (stroke (width 0.1) (type solid)) (layer "Dwgs.User") (uuid "11111111-0000-4000-8000-000000000005"))
(gr_line (start 10 40) (end 50 40) (stroke (width 0.1) (type solid)) (locked yes) (layer "Dwgs.User") (uuid "11111111-0000-4000-8000-000000000006"))
(gr_rect (start 100 10) (end 120 20) (stroke (width 0.1) (type solid)) (fill no) (layer "Dwgs.User") (uuid "11111111-0000-4000-8000-000000000007"))
(gr_line (start 110 5) (end 110 15) (stroke (width 0.1) (type solid)) (layer "Dwgs.User") (uuid "11111111-0000-4000-8000-000000000008"))
(gr_arc (start 150 50) (mid 142.928932 67.071068) (end 125 75) (stroke (width 0.1) (type solid)) (layer "Dwgs.User") (uuid "11111111-0000-4000-8000-000000000009"))
(footprint "t:P" (layer "F.Cu") (uuid "22222222-0000-4000-8000-000000000001") (at 40 10 90)
(property "Reference" "U1" (at 0 -2 0) (layer "F.SilkS") (uuid "22222222-0000-4000-8000-000000000002"))
(fp_rect (start -1 -2) (end 1 2) (stroke (width 0.1) (type solid)) (fill no) (layer "Dwgs.User") (uuid "22222222-0000-4000-8000-000000000003"))
(pad "1" smd rect (at 0 0 90) (size 1 1) (layers "F.Cu") (uuid "22222222-0000-4000-8000-000000000004")))
(group "g" (uuid "33333333-0000-4000-8000-000000000001") (members "11111111-0000-4000-8000-000000000001"))
)
"#;

/// Lines, a circle and a rectangle are cut by what crosses them on their layer, footprints included, and one
/// that is cut in two leaves both in its group. One undo gives the same bytes again.
#[test]
#[ignore = "requires the real Blood library"]
fn drawings_are_cut_on_a_real_board() {
    let dir = std::env::temp_dir().join(format!("recut-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.kicad_pcb");
    std::fs::write(&file, BOARD).unwrap();
    let mut doc = Document::open(&file).unwrap();
    let before = doc.text().unwrap();
    let ids: Vec<(u64, String)> = {
        let mut ids: Vec<u64> = doc.scene().unwrap().items().iter().map(|i| i.id).collect();
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter().filter_map(|id| Some((id, doc.uuid(id).ok()?))).collect()
    };
    let id = |n: u32| ids.iter().find(|i| i.1 == format!("11111111-0000-4000-8000-{n:012}")).unwrap().0;
    let nums = |text: &str, key: &str| -> Vec<String> {
        let board = crate::editors::sexpr::parse(text).unwrap();
        board.items().iter().filter(|n| n.key() == key).map(|n| ["start", "mid", "center", "end"].iter().filter_map(|k| n.xy(k)).map(|p| format!("{:.3},{:.3}", p[0], p[1])).collect::<Vec<_>>().join(" ")).collect()
    };
    let mut cut_with = |unseen: u16, n: u32, at, how, key: &str| {
        doc.apply(&Edit::Recut { id: id(n), at, how, unseen }).unwrap();
        let text = doc.text().unwrap();
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == before);
        (nums(&text, key), text)
    };
    // A footprint on a side that is out of sight cuts nothing.
    let (lines, _) = cut_with(crate::canvas::class::FRONT, 1, [30., 10.], Recut::Trim, "gr_line");
    assert!(lines.contains(&"10.000,10.000 20.000,10.000".into()) && lines.len() == 6, "{lines:?}");
    let mut cut = |n, at, how, key: &str| cut_with(crate::canvas::class::BACK, n, at, how, key);
    // Between the line at 20 and the footprint's box, whose near side is at 38. The one on the silkscreen is not there.
    let (lines, text) = cut(1, [30., 10.], Recut::Trim, "gr_line");
    assert!(lines.contains(&"10.000,10.000 20.000,10.000".into()) && lines.contains(&"38.000,10.000 50.000,10.000".into()), "{lines:?}");
    assert_eq!(text.matches("(type dash)").count(), 2);
    let board = crate::editors::sexpr::parse(&text).unwrap();
    assert_eq!(board.get("group").unwrap().get("members").unwrap().items().len(), 3, "{text}");
    let (arcs, text) = cut(4, [90., 20.], Recut::Trim, "gr_arc");
    assert!(arcs.contains(&"80.000,30.000 70.000,20.000 80.000,10.000".into()), "{arcs:?}");
    assert!(!text.contains("(fill yes)"));
    let (lines, _) = cut(7, [118., 10.], Recut::Trim, "gr_line");
    assert!(lines.contains(&"100.000,10.000 110.000,10.000".into()) && lines.len() == 10, "{lines:?}");
    let (lines, _) = cut(8, [110., 14.], Recut::Extend, "gr_line");
    assert!(lines.contains(&"110.000,5.000 110.000,20.000".into()), "{lines:?}");
    let (circles, _) = cut(9, [125., 75.], Recut::Extend, "gr_circle");
    assert_eq!(circles.len(), 2);
    let all: Vec<u64> = ids.iter().map(|i| i.0).collect();
    assert_eq!(doc.recut_lead(&all, [25., 10.1], Recut::Trim, 0).unwrap().unwrap().id, id(1));
    assert_eq!(doc.recut_lead(&all, [30., 40.], Recut::Trim, 0).unwrap().unwrap().outcome, Err(No::Locked));
    assert!(doc.apply(&Edit::Recut { id: id(6), at: [30., 40.], how: Recut::Trim, unseen: 0 }).unwrap_err().contains("locked"));
    std::fs::remove_dir_all(dir).unwrap();
}
