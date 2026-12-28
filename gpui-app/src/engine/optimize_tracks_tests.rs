use super::*;
use crate::editors::sexpr;
use crate::editors::tools::Edit;
use crate::engine::Document;
use core::prelude::v1::test;

#[test]
fn halves_of_pairs_are_named_as_in_kicad() {
    let of = |n: &str| mate(n);
    assert_eq!(of("USB_P").as_deref(), Some("USB_N"));
    assert_eq!(of("LANE_N_1").as_deref(), Some("LANE_P_1"));
    assert_eq!(of("D+").as_deref(), Some("D-"));
    assert_eq!((of("GND"), of("12")), (None, None));
}

fn bare(id: u64, ends: [XY; 2]) -> Piece {
    Piece { id, ends, width: 0.2 }
}
#[test]
fn a_corner_on_a_pad_is_passed_on_the_way_to_its_middle() {
    let land = |at: XY| Land { at, area: [at[0] - 0.5, at[1] - 0.5, at[0] + 0.5, at[1] + 0.5].map(|v| (v * 1e6) as i64), layers: vec![] };
    // One pad where the track ends, one that it only passes over with a corner.
    let (first, second) = (land([0., 0.]), land([5.2, 0.2]));
    let pieces = [bare(1, [[0.3, 0.], [0., 0.]]), bare(2, [[0.3, 0.], [5., 0.]]), bare(3, [[5., 0.], [9., 4.]])];
    let mut on: HashMap<At, Vec<usize>> = HashMap::new();
    for (i, p) in pieces.iter().enumerate() {
        p.ends.iter().for_each(|e| on.entry(key(*e)).or_default().push(i));
    }
    let stops = HashSet::from([[0., 0.], [0.3, 0.], [5., 0.]].map(key));
    let none = HashSet::new();
    let way = Way { pieces: &pieces, on: on.clone(), stops: &stops, firm: &none, lands: vec![&first, &second] };
    for from in [0, 1] {
        let (mut line, _) = way.track(from, &mut |_| Ok(false)).unwrap();
        if line[0] != [0., 0.] {
            line.reverse();
        }
        assert_eq!(line, [[0., 0.], [0.3, 0.], [5., 0.]], "from {from}");
    }
    // One that comes back over the pad it ends on goes on there too.
    let wide = land([5., 0.]);
    let wide = Land { at: [9., 4.], area: [4_000_000, -1_000_000, 10_000_000, 5_000_000], ..wide };
    let back = Way { pieces: &pieces, on: on.clone(), stops: &stops, firm: &none, lands: vec![&first, &wide] };
    assert_eq!(back.track(2, &mut |_| Ok(false)).unwrap().1.len(), 3);
    // Where another track is joined it ends, and at one that is locked.
    let firm = HashSet::from([key([0.3, 0.])]);
    let way = Way { pieces: &pieces, on, stops: &stops, firm: &firm, lands: vec![&first] };
    assert_eq!(way.track(0, &mut |_| Ok(false)).unwrap().1, [0]);
    let way = Way { firm: &none, stops: &none, ..way };
    assert_eq!(way.track(1, &mut |id| Ok(id == 3)).unwrap().1.len(), 2);
}

#[test]
fn pads_as_the_router_has_them() {
    let face = |shape, size: XY| pads::Face { shape, size, offset: [0.; 2], delta: [0.; 2], radius: 0.25, chamfer: 0., corners: [false; 4], drawn: false };
    let of = |f: pads::Face, angle: f64| shape_of(&pads::Copper { at: [10., 10.], angle, faces: vec![] }, &f, || Ok(vec![])).unwrap();
    assert_eq!(of(face(pads::CIRCLE, [1., 1.]), 0.), Hold::Round(500_000));
    assert_eq!(of(face(pads::RECT, [1., 2.]), 90.), Hold::Rect([2_000_000, 1_000_000]));
    assert_eq!(of(face(pads::OVAL, [1., 2.]), 0.), Hold::Rect([1_000_000, 2_000_000]));
    assert_eq!(of(face(pads::OVAL, [1., 1.]), 0.), Hold::Round(500_000));
    assert_eq!(of(pads::Face { offset: [0.1, 0.], ..face(pads::RECT, [1., 2.]) }, 0.), Hold::Fixed);
    let Hold::Outline(p) = of(face(pads::RECT, [2., 2.]), 45.) else { panic!() };
    assert!(p.len() == 4 && p.iter().any(|p| (p[0] - 10_000_000).abs() < 2 && (p[1] - 11_414_214).abs() < 2), "{p:?}");
    let Hold::Outline(p) = of(face(pads::ROUNDED, [2., 1.]), 0.) else { panic!() };
    let far = |k: usize| p.iter().map(|q| (q[k] - 10_000_000).abs()).max().unwrap();
    assert_eq!([far(0), far(1)], [1_000_000, 500_000]);
}

fn board() -> String {
    let mut s = String::from(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4")
(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
(gr_rect (start 5 5) (end 95 95) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts") (uuid "77777777-0000-4000-8000-000000000001"))
"#);
    let mut n = 0;
    let mut track = |s: &mut String, net: &str, line: &[XY], more: &str| {
        for w in line.windows(2) {
            n += 1;
            *s += &format!("(segment (start {} {}) (end {} {}) (width 0.2) {more}(layer \"F.Cu\") (net \"{net}\") (uuid \"44444444-0000-4000-8000-{n:012}\"))\n", w[0][0], w[0][1], w[1][0], w[1][1]);
        }
    };
    // 1..5: a detour. 6..10: the same beside it, which gives way to it in turn.
    track(&mut s, "A", &[[10., 10.], [12., 10.], [12., 13.], [16., 13.], [16., 10.], [20., 10.]], "");
    track(&mut s, "B", &[[10., 10.5], [11., 10.5], [11., 14.], [17., 14.], [17., 10.5], [20., 10.5]], "");
    // 11..12: one half of a pair, 13: the other.
    track(&mut s, "D_P", &[[30., 10.], [40., 10.], [40., 14.]], "");
    track(&mut s, "D_N", &[[30., 9.], [41., 9.]], "");
    // 14..16: the middle one is locked.
    track(&mut s, "L", &[[30., 20.], [30., 24.], [36., 24.], [36., 20.]], "");
    s = s.replacen("(uuid \"44444444-0000-4000-8000-000000000015\")", "(locked yes) (uuid \"44444444-0000-4000-8000-000000000015\")", 1);
    // 17..18 with a branch 19 at the corner.
    track(&mut s, "T", &[[50., 20.], [54., 20.], [54., 24.]], "");
    track(&mut s, "T", &[[54., 20.], [58., 20.]], "");
    // 20..22 run around a pad of another net.
    track(&mut s, "W", &[[50., 40.], [60., 40.], [60., 50.], [64., 50.]], "");
    s += "(footprint \"t:P\" (layer \"F.Cu\") (uuid \"55555555-0000-4000-8000-000000000001\") (at 56 45) (property \"Reference\" \"U1\" (at 0 -2 0) (layer \"F.SilkS\") (uuid \"55555555-0000-4000-8000-000000000002\"))\n(pad \"1\" smd rect (at 0 0) (size 1.5 1.5) (layers \"F.Cu\") (net \"X\") (uuid \"55555555-0000-4000-8000-000000000003\")))\n";
    // 23..24 off a trapezoid.
    track(&mut s, "Z", &[[70., 20.], [71., 21.], [71., 28.]], "");
    s += "(footprint \"t:Z\" (layer \"F.Cu\") (uuid \"55555555-0000-4000-8000-000000000004\") (at 70 20) (property \"Reference\" \"U2\" (at 0 -2 0) (layer \"F.SilkS\") (uuid \"55555555-0000-4000-8000-000000000005\"))\n(pad \"1\" smd trapezoid (at 0 0) (size 0.6 2) (rect_delta 0 0.2) (layers \"F.Cu\") (net \"Z\") (uuid \"55555555-0000-4000-8000-000000000006\")))\n";
    // 25..28 with a pad under the corner that is on the other layer only, and 29..32 with one that holds it.
    for (net, y, side) in [("U", 40., "B"), ("V", 50., "F")] {
        track(&mut s, net, &[[70., y], [72., y], [72., y + 3.], [76., y + 3.], [78., y + 3.]], "");
        s += &format!("(footprint \"t:{net}\" (layer \"{side}.Cu\") (uuid \"66666666-0000-4000-8000-0000000000{y}\") (at 72 {}) (property \"Reference\" \"{net}1\" (at 0 -2 0) (layer \"{side}.SilkS\") (uuid \"66666666-0000-4000-8000-0000000001{y}\"))\n(pad \"1\" smd rect (at 0 0) (size 0.6 0.6) (layers \"{side}.Cu\") (net \"{net}\") (uuid \"66666666-0000-4000-8000-0000000002{y}\")))\n", y + 3.);
    }
    // 33..35 and 36..39: the best way of each crosses that of the other, so the one that is asked for first has its.
    track(&mut s, "Q", &[[70., 60.], [83., 60.], [83., 64.], [80., 64.]], "");
    track(&mut s, "R", &[[80., 64.6], [80., 68.], [70., 68.], [70., 61.5], [68., 61.5]], "");
    s + ")\n"
}

/// Detours go, neighbours are laid one after the other, and what KiCad leaves alone stays. One undo gives the
/// same bytes again.
#[test]
#[ignore = "requires the real Blood library"]
fn tracks_are_optimized_on_a_real_board() {
    let dir = std::env::temp_dir().join(format!("optimize-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.kicad_pcb");
    std::fs::write(&file, board()).unwrap();
    let mut doc = Document::open(&file).unwrap();
    let before = doc.text().unwrap();
    let mut run = |tracks: &[u32], corners| {
        let ids = tracks.iter().map(|n| doc.find(&format!("44444444-0000-4000-8000-{n:012}")).unwrap()).collect();
        doc.apply(&Edit::OptimizeTracks { ids, corners }).unwrap();
        let (text, tally) = (doc.text().unwrap(), doc.optimized());
        if tally.done > 0 {
            assert!(text != before);
            doc.undo().unwrap();
        }
        assert!(doc.text().unwrap() == before, "one step takes it back");
        let all = sexpr::parse(&text).unwrap();
        let of = |net: &str| -> Vec<[XY; 2]> {
            let mut out: Vec<[XY; 2]> = all.all("segment").filter(|n| n.get("net").unwrap().arg(0) == net).map(|n| [n.xy("start").unwrap(), n.xy("end").unwrap()]).collect();
            out.iter_mut().for_each(|e| e.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1]))));
            out.sort_by(|a, b| a[0][0].total_cmp(&b[0][0]).then(a[1][0].total_cmp(&b[1][0])));
            out
        };
        (tally, ["A", "B", "D_P", "L", "T", "W", "Z", "U", "V", "Q", "R"].map(of))
    };
    let sharp = Corners::Sharp45;
    let (t, now) = run(&[3], sharp);
    assert_eq!((t, &now[0][..]), (Tally { done: 1, ..Tally::default() }, &[[[10., 10.], [20., 10.]]][..]));
    // Two tracks of one line count once, and the second line has room where the first one has.
    let (t, now) = run(&[1, 5, 8], sharp);
    assert_eq!(t, Tally { done: 2, ..Tally::default() });
    assert_eq!((&now[0][..], &now[1][..]), (&[[[10., 10.], [20., 10.]]][..], &[[[10., 10.5], [20., 10.5]]][..]));
    assert_eq!(run(&[11, 13], sharp).0, Tally { paired: 2, ..Tally::default() });
    assert_eq!(run(&[15], sharp).0, Tally { locked: 1, ..Tally::default() });
    assert_eq!(run(&[14], sharp).0, Tally { same: 1, ..Tally::default() });
    assert_eq!(run(&[17, 18, 19], sharp).0, Tally { same: 3, ..Tally::default() });
    let (t, now) = run(&[20], sharp);
    assert_eq!(t.done, 1);
    assert!(now[5].iter().any(|[a, b]| a[0] != b[0] && a[1] != b[1]), "{:?}", now[5]);
    for w in &now[5] {
        assert!(between(*w, [[56., 45.], [56., 45.]]) > 0.75 + 0.1, "{w:?}");
    }
    let (t, now) = run(&[20], Corners::Sharp90);
    assert!(t.done == 1 && now[5].iter().all(|[a, b]| a[0] == b[0] || a[1] == b[1]), "{:?}", now[5]);
    // The pad has a drawn outline, which it leaves by its short side.
    let (t, now) = run(&[24], sharp);
    assert_eq!(t.done, 1);
    assert!(now[6].iter().any(|[a, b]| *a == [70., 20.] && b[0] == 70. && b[1] > 21.), "{:?}", now[6]);
    let holds = |lines: &[[XY; 2]]| lines.iter().flatten().any(|p| p[0] == 72. && p[1] % 10. == 3.);
    let (t, now) = run(&[25], sharp);
    assert!(t.done == 1 && now[7].contains(&[[70., 41.], [72., 43.]]), "{:?}", now[7]);
    let (t, now) = run(&[29], sharp);
    assert!(t.done == 1 && holds(&now[8]) && now[8].contains(&[[72., 53.], [76., 53.]]), "{t:?} {:?}", now[8]);
    let slopes = |now: &[Vec<[XY; 2]>]| [now[9].contains(&[[70., 60.], [74., 64.]]), now[10].contains(&[[76.9, 61.5], [80., 64.6]])];
    let (_, now) = run(&[34, 37], sharp);
    assert!(slopes(&now[..]) == [true, false], "{:?}", &now[9..]);
    let (_, now) = run(&[37, 34], sharp);
    assert!(slopes(&now[..]) == [false, true], "{:?}", &now[9..]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Of two pads at the same place the one on the track's layer shapes the way out, whichever comes first.
#[test]
#[ignore = "requires the real Blood library"]
fn the_pad_on_the_other_side_is_not_asked() {
    let pad = |n: u32, side: &str, shape: &str| format!("(footprint \"t:P\" (layer \"{side}.Cu\") (uuid \"55555555-0000-4000-8000-00000000000{n}\") (at 20 20) (property \"Reference\" \"U{n}\" (at 0 -2 0) (layer \"{side}.SilkS\") (uuid \"55555555-0000-4000-8000-00000000001{n}\"))\n(pad \"1\" smd {shape} (layers \"{side}.Cu\") (net \"A\") (uuid \"55555555-0000-4000-8000-00000000002{n}\")))\n");
    let (round, long) = ("circle (at 0 0) (size 1 1)", "rect (at 0 0) (size 4 1)");
    let of = |name: &str, pads: &[(&str, &str)]| {
        let mut s = String::from("(kicad_pcb (version 20260206) (generator \"pcbnew\") (generator_version \"10.99\") (general (thickness 1.6)) (paper \"A4\")\n(layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal) (5 \"F.SilkS\" user) (7 \"B.SilkS\" user) (25 \"Edge.Cuts\" user)) (setup (pad_to_mask_clearance 0))\n");
        s.extend(pads.iter().zip(1..).map(|((side, shape), n)| pad(n, side, shape)));
        for (n, [a, b]) in [[[20., 20.], [20.5, 20.]], [[20.5, 20.], [28., 27.5]]].iter().enumerate() {
            s += &format!("(segment (start {} {}) (end {} {}) (width 0.2) (layer \"F.Cu\") (net \"A\") (uuid \"44444444-0000-4000-8000-00000000000{n}\"))\n", a[0], a[1], b[0], b[1]);
        }
        let file = std::env::temp_dir().join(format!("optimize-{name}-{}.kicad_pcb", std::process::id()));
        std::fs::write(&file, s + ")\n").unwrap();
        let mut doc = Document::open(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let ids = vec![doc.find("44444444-0000-4000-8000-000000000001").unwrap()];
        doc.apply(&Edit::OptimizeTracks { ids, corners: Corners::Sharp45 }).unwrap();
        let all = sexpr::parse(&doc.text().unwrap()).unwrap();
        let mut out: Vec<String> = all.all("segment").map(|n| format!("{:?} {:?}", n.xy("start").unwrap(), n.xy("end").unwrap())).collect();
        out.sort();
        out
    };
    let alone = of("alone", &[("F", round)]);
    assert_ne!(alone, of("long", &[("F", long)]), "the shape matters here");
    assert_eq!(alone, of("under-first", &[("B", long), ("F", round)]));
    assert_eq!(alone, of("under-last", &[("F", round), ("B", long)]));
}

/// The tracks with these ids on this board, for comparing with what KiCad makes of them.
#[test]
#[ignore = "requires KICAD_TEST_BOARD, KICAD_TEST_IDS, KICAD_TEST_OUT and the real Blood library"]
fn a_board_is_optimized_to_compare() {
    let of = |k: &str| std::env::var(k).unwrap();
    let mut doc = Document::open(std::path::Path::new(&of("KICAD_TEST_BOARD"))).unwrap();
    let ids: Vec<u64> = of("KICAD_TEST_IDS").split(' ').map(|u| doc.find(u).unwrap()).collect();
    let from = std::time::Instant::now();
    doc.apply(&Edit::OptimizeTracks { ids, corners: Corners::Sharp45 }).unwrap();
    println!("{:?} in {:?}", doc.optimized(), from.elapsed());
    std::fs::write(of("KICAD_TEST_OUT"), doc.text().unwrap()).unwrap();
}
