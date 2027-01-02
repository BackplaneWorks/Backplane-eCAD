//! Runs of tracks on small nets, then drags on a real board, for KiCad's rules check to judge.
use super::*;

fn piece(id: u64, a: XY, b: XY) -> Piece {
    Piece { id, ends: [a, b], width: 0.2 }
}

#[test]
fn a_run_goes_from_joint_to_joint() {
    // Four tracks in a row; a branch at the last joint but one, a pad at the start.
    let all = [piece(1, [0., 0.], [1., 0.]), piece(2, [2., 1.], [1., 0.]), piece(3, [2., 1.], [4., 1.]), piece(4, [4., 1.], [5., 0.]), piece(5, [4., 1.], [4., 3.])];
    let (points, ids, at) = run(&all, &HashSet::from([key([0., 0.])]), 2);
    assert_eq!((points, ids, at), (vec![[0., 0.], [1., 0.], [2., 1.], [4., 1.]], vec![0, 1, 2], 2));
    let (points, ids, at) = run(&all, &HashSet::from([key([1., 0.])]), 1);
    assert_eq!((points, ids, at), (vec![[4., 1.], [2., 1.], [1., 0.]], vec![2, 1], 1));
    // Another width is another run.
    let mut two = all[..2].to_vec();
    two[1].width = 0.3;
    assert_eq!(run(&two, &HashSet::new(), 0).0.len(), 2);
    assert!(inside([1., 1.], [0., 0.], [2., 2.]) && !inside([0., 0.], [0., 0.], [2., 2.]) && !inside([1., 1.1], [0., 0.], [2., 2.]));
}

#[test]
fn ends_beside_the_middle_hold_on_too() {
    // One ends on the copper of the other, 0.05 mm beside its middle line; one is only near.
    let tracks = vec![piece(1, [0., 0.], [4., 0.]), piece(2, [2., 0.05], [2., 3.]), piece(3, [3., 0.2], [3., 3.])];
    let ends = tracks.iter().flat_map(|t| t.ends).collect();
    let mut stops = HashSet::new();
    let out = split(tracks, ends, &mut stops);
    let ids: Vec<(u64, [XY; 2])> = out.iter().map(|p| (p.id, p.ends)).collect();
    assert_eq!(ids, [(1, [[0., 0.], [2., 0.]]), (1, [[2., 0.], [4., 0.]]), (2, [[2., 0.05], [2., 3.]]), (3, [[3., 0.2], [3., 3.]])]);
    assert_eq!(stops, HashSet::from([key([2., 0.]), key([2., 0.05])]));
    // A short track in a corner is joined at its end, and holds nothing else.
    let tracks = vec![piece(1, [0., 0.], [4., 0.]), piece(2, [4., 0.], [4.05, 0.05]), piece(3, [4.05, 0.05], [4.05, 3.])];
    let ends = tracks.iter().flat_map(|t| t.ends).collect();
    let mut stops = HashSet::new();
    assert_eq!(split(tracks, ends, &mut stops).len(), 3);
    assert!(stops.is_empty(), "{stops:?}");
}

fn lane(net: &str, points: &[XY], from: &[u64]) -> Run {
    Run { net: net.into(), layer: "F.Cu".into(), width: 0.2, points: points.to_vec(), from: from.to_vec(), rest: vec![], curve: None, holds: false }
}

#[test]
fn several_tracks_keep_their_distance() {
    // The third one was drawn the other way round.
    let runs = vec![lane("A", &[[0., 0.], [10., 0.]], &[1]), lane("B", &[[0., 1.], [10., 1.]], &[2]), lane("C", &[[10., -2.], [0., -2.]], &[3])];
    let gaps = ["A", "B", "C"].map(|n| (n.to_owned(), 0.2)).into();
    let held = Held { net: "A".into(), runs, grip: Grip::Many(vec![0, 0, 0]), own: vec![], gaps, free: false, stack: false, trail: vec![], pair: Pair::AsPicked };
    let lines = held.laid([5., 2.]);
    assert_eq!(lines[0], [[0., 0.], [2., 2.], [8., 2.], [10., 0.]]);
    assert_eq!(lines[1], [[0., 1.], [2., 3.], [8., 3.], [10., 1.]]);
    assert_eq!(lines[2], [[10., -2.], [8., 0.], [2., 0.], [0., -2.]]);
    assert!(held.apart(&lines));
    // Nearer than the classes ask for, but no nearer than before.
    let mut tight = held.clone();
    tight.gaps.insert("B".into(), 0.9);
    assert!(!tight.apart(&lines) && tight.apart(&held.runs.iter().map(|r| r.points.clone()).collect::<Vec<_>>()));
    assert!(!held.apart(&[lines[0].clone(), vec![[0., 1.], [10., 0.5]], lines[2].clone()]), "they cross");
}

#[test]
fn loose_ends_go_side_by_side() {
    // Three open ends, not in line with each other. The first one follows the cursor.
    let runs = vec![lane("A", &[[0., 0.], [10., 0.]], &[1]), lane("B", &[[0., 1.], [9., 1.]], &[2]), lane("C", &[[0., -1.], [8., -1.]], &[3])];
    let gaps = ["A", "B", "C"].map(|n| (n.to_owned(), 0.2)).into();
    let held = Held { net: "A".into(), runs, grip: Grip::Ends, own: vec![], gaps, free: false, stack: false, trail: vec![], pair: Pair::AsPicked };
    let last = |l: &Vec<XY>| l[l.len() - 1];
    // Straight on: all of them up to a line across the cursor.
    let lines = held.laid([12., 0.]);
    assert_eq!(lines, [vec![[0., 0.], [12., 0.]], vec![[0., 1.], [12., 1.]], vec![[0., -1.], [12., -1.]]]);
    for to in [[14., 3.], [14., -3.], [12., 1.], [13., 8.], [13., -8.]] {
        let lines = held.laid(to);
        assert_eq!(last(&lines[0]), to, "{lines:?}");
        assert!(held.apart(&lines), "{to:?} {lines:?}");
        let tail = |l: &Vec<XY>| [l[l.len() - 2], l[l.len() - 1]];
        for (line, far) in lines.iter().zip([0., 1., 1.]) {
            assert_eq!(line[0][0], 0., "the other end stays");
            assert!((away(last(line), to) - far).abs() < 1e-5, "{to:?} {lines:?}");
            assert!(line.windows(2).all(|w| { let d = [(w[1][0] - w[0][0]).abs(), (w[1][1] - w[0][1]).abs()]; d[0] < 1e-5 || d[1] < 1e-5 || (d[0] - d[1]).abs() < 1e-5 }), "{to:?} {line:?}");
            let ([a, b], [c, d]) = (tail(&lines[0]), tail(line));
            assert!(((b[0] - a[0]) * (d[1] - c[1]) - (b[1] - a[1]) * (d[0] - c[0])).abs() < 1e-4, "{to:?} they come in alike: {lines:?}");
        }
    }
    // A step shorter than the track is wide, away from a close neighbour.
    let runs = vec![lane("A", &[[0., 0.], [10., 0.]], &[1]), lane("B", &[[0., -0.4], [9.9, -0.4]], &[2])];
    let gaps = ["A", "B"].map(|n| (n.to_owned(), 0.2)).into();
    let held = Held { net: "A".into(), runs, grip: Grip::Ends, own: vec![], gaps, free: false, stack: false, trail: vec![], pair: Pair::AsPicked };
    for d in [[0.1, 0.1], [-0.1, 0.1], [0.1, -0.1], [-0.1, -0.1], [0.05, 0.1]] {
        let lines = held.laid([10. + d[0], d[1]]);
        assert!(held.apart(&lines), "{d:?} {lines:?}");
    }
    assert!(drag_shapes::end_alike([[0., 0.], [1., 0.]], [[0., 0.], [1., 1.]]) && !drag_shapes::end_alike([[0., 0.], [1., 0.]], [[1., 0.], [0., 0.]]));
}

#[test]
fn a_pair_turns_one_after_the_other() {
    // Side by side both slopes would come too near; the second runs the other way, and starts beside it.
    for (flip, up) in [(false, 1.), (false, -1.), (true, 1.), (true, -1.)] {
        let mut b = [[0., 0.4], [10., 0.4]];
        if flip { b.reverse() }
        let runs = vec![lane("A", &[[0., 0.], [10., 0.]], &[1]), lane("B", &b, &[2])];
        let gaps = ["A", "B"].map(|n| (n.to_owned(), 0.2)).into();
        let held = Held { net: "A".into(), runs, grip: Grip::Many(vec![0, 0]), own: vec![], gaps, free: false, stack: false, trail: vec![], pair: Pair::AsPicked };
        let lines = held.laid([5., 2. * up]);
        assert!(held.apart(&lines) && lines.iter().map(Vec::len).max() == Some(6), "{lines:?}");
        // The one ahead turns at once.
        assert_eq!(lines[if up > 0. { 1 } else { 0 }].len(), 4, "{lines:?}");
    }
    // At a chip each half first comes in by a short slope; those lean away from each other.
    let runs = vec![
        lane("A", &[[-0.05, 9.], [-0.05, 8.05], [0., 8.], [0., 0.], [6., -6.]], &[1]),
        lane("B", &[[0.45, 9.], [0.45, 8.05], [0.4, 8.], [0.4, 0.1657], [6.4, -5.8343]], &[2]),
    ];
    let gaps = ["A", "B"].map(|n| (n.to_owned(), 0.2)).into();
    let held = Held { net: "A".into(), runs, grip: Grip::Many(vec![2, 2]), own: vec![], gaps, free: false, stack: false, trail: vec![], pair: Pair::AsPicked };
    for x in [-0.6, -0.3, 0.3, 0.6] {
        let lines = held.laid([x, 4.]);
        assert!(held.apart(&lines), "{x} {lines:?}");
        assert!(lines[0].windows(2).any(|w| w[0][0] == x && w[1][0] == x), "{x} {lines:?}");
    }
}

#[test]
fn a_way_round_does_not_lead_away_from_the_cursor() {
    let old = [[0., 0.], [10., 0.]];
    let to = [5., 0.5];
    assert!(nearer(&old, &[[0., 0.], [0.4, 0.4], [9.6, 0.4], [10., 0.]], to));
    assert!(!nearer(&old, &[[0., 0.], [1., -1.], [9., -1.], [10., 0.]], to));
}

#[test]
fn a_curve_at_a_via_stays_and_a_straight_track_leads_on() {
    // A quarter circle that comes from the left and ends upwards.
    let h = std::f64::consts::FRAC_1_SQRT_2;
    let up = onward([[0., 0.], [h, 1. - h], [1., 1.]]);
    assert!(up[0].abs() < 1e-9 && (up[1] - 1.).abs() < 1e-9, "{up:?}");
    let left = onward([[1., 1.], [h, 1. - h], [0., 0.]]);
    assert!((left[0] + 1.).abs() < 1e-9 && left[1].abs() < 1e-9, "{left:?}");
    let mut stub = lane("A", &[[1., 1.], [1., 1.]], &[]);
    stub.curve = Some((7, up));
    let span = Span { ends: ["F.Cu".into(), "B.Cu".into()], size: 0.6, drill: 0.3, micro: false, stack: None };
    let grip = Grip::Via { id: 9, at: [1., 1.], span, through: true };
    let held = Held { net: "A".into(), runs: vec![stub], grip, own: vec![], gaps: HashMap::new(), free: false, stack: false, trail: vec![], pair: Pair::AsPicked };
    assert_eq!(held.laid([1.5, 3.]), [[[1., 1.], [1., 2.5], [1.5, 3.]]]);
    assert_eq!(held.laid([3., 1.5]), [[[1., 1.], [1.5, 1.5], [3., 1.5]]]);
    // One that lies on the via as a whole goes along.
    let mut tiny = held.clone();
    (tiny.runs[0].points, tiny.runs[0].from) = (vec![[1., 1.], [1.1, 1.1]], vec![7]);
    assert_eq!(tiny.laid([2., 3.]), [[[2., 3.], [2.1, 3.1]]]);
    // But not where another track that stays hangs on it.
    let mut hangs = held.clone();
    hangs.runs = vec![lane("A", &[[1.2, 1.], [1., 1.]], &[7])];
    assert_eq!(hangs.laid([1., 3.]), [[[1.2, 3.], [1., 3.]]]);
    hangs.runs[0].holds = true;
    assert_eq!(hangs.laid([1., 3.])[0][0], [1.2, 1.]);
}

#[test]
fn a_pad_holds_a_track_that_only_passes_over_its_edge() {
    let strip = |id, a, b| Strip { id, layer: "F.Cu".into(), ends: [a, b], mid: None, width: 0.3 };
    let pad = |layer: &str| Land { at: [0.8, 1.], area: [50_000, 900_000, 1_550_000, 1_100_000], layers: vec![layer.into()] };
    let mut net = NetCopper { name: "A".into(), tracks: vec![strip(1, [0., 0.], [0., 3.])], lands: vec![pad("F.Cu")], cuts: Cuts::default() };
    let (pieces, stops) = net.pieces("F.Cu");
    assert_eq!(pieces.iter().map(|p| p.ends).collect::<Vec<_>>(), [[[0., 0.], [0., 1.]], [[0., 1.], [0., 3.]]]);
    assert!(stops.contains(&key([0., 1.])));
    // Not one on the other side of the board, nor one that another track ends on.
    net.lands = vec![pad("B.Cu")];
    assert_eq!(net.pieces("F.Cu").0.len(), 1);
    net.lands = vec![pad("F.Cu")];
    net.tracks.push(strip(2, [0.8, 1.], [3., 1.]));
    assert_eq!(net.pieces("F.Cu").0.len(), 2);
}

#[test]
fn all_tracks_that_meet_move_together() {
    // Three that meet, one of them a little beside the others.
    let runs = vec![lane("A", &[[0., 0.], [5., 0.]], &[1]), lane("A", &[[10., 0.], [5., 0.]], &[2]), lane("A", &[[5., 5.], [5., 0.05]], &[3])];
    let held = Held { net: "A".into(), runs, grip: Grip::Joint { at: [5., 0.], size: 0.2 }, own: vec![], gaps: HashMap::new(), free: false, stack: false, trail: vec![], pair: Pair::AsPicked };
    let lines = held.laid([5., 1.]);
    assert_eq!(lines.iter().map(|l| l[l.len() - 1]).collect::<Vec<_>>(), [[5., 1.], [5., 1.], [5., 1.05]]);
    assert_eq!(lines.iter().map(|l| l[0]).collect::<Vec<_>>(), [[0., 0.], [10., 0.], [5., 5.]]);
    let mut free = held.clone();
    free.free = true;
    assert_eq!(free.laid([5., 1.])[0], [[0., 0.], [5., 1.]]);
}

#[test]
fn runs_with_a_track_in_common_are_written_together() {
    let p = [[0., 0.], [1., 0.]];
    assert_eq!(shared(&[lane("A", &p, &[1, 2]), lane("A", &p, &[3]), lane("A", &p, &[4, 2]), lane("A", &p, &[5, 3])]), [vec![0, 2], vec![1, 3]]);
}

/// A curve in short tracks is one line, though each lies within the width of the next ones. A track
/// that ends there, and is not of the line, still counts.
#[test]
fn a_chopped_curve_has_no_branches() {
    let at = |k: usize| { let t = k as f64 * std::f64::consts::FRAC_PI_2 / 8.; nm([10. + 0.1 * t.cos(), 10. + 0.1 * t.sin()]) };
    let line: Vec<XY> = [[10.1, 8.]].into_iter().chain((0..=8).map(at)).chain([[8., 10.1]]).collect();
    let mut tracks: Vec<Piece> = line.windows(2).enumerate().map(|(k, w)| Piece { id: k as u64, ends: [w[0], w[1]], width: 0.15 }).collect();
    let ends = |t: &[Piece]| t.iter().flat_map(|t| t.ends).collect::<Vec<_>>();
    let mut stops = HashSet::new();
    assert_eq!(split(tracks.clone(), ends(&tracks), &mut stops).len(), 10);
    assert!(stops.is_empty(), "{stops:?}");
    tracks.push(Piece { id: 20, ends: [[12., 9.], [10.15, 9.]], width: 0.15 });
    assert_eq!(split(tracks.clone(), ends(&tracks), &mut stops).len(), 12);
    assert!(stops.contains(&key([10.15, 9.])));
}

/// Worked out from KiCad's `snapToItem` and `AlignToSegment`.
#[test]
fn a_track_is_taken_where_the_grid_crosses_it() {
    let grab = |at: XY, line| grip_point(at, at.map(|v| (v * 2.).round() / 2.), line, 0.25);
    let long = [[0., 0.], [10., 0.]];
    assert_eq!(grab([4.1, 0.05], long), [4., 0.]);
    // Within half the width of an end, or where the grid is at the corner anyway.
    assert_eq!((grab([0.1, 0.], long), grab([9.8, 0.05], long)), ([0., 0.], [10., 0.]));
    // Off the grid: the nearest line of the grid that crosses it.
    let off = grab([4.1, 0.2], [[0., 0.2], [10., 0.2]]);
    assert!(away(off, [4., 0.2]) < 1e-9, "{off:?}");
    // The end is nearer to the mouse than the crossing is to the grid.
    assert_eq!(grab([4.2, 0.24], [[4.05, 0.24], [4.45, 0.24]]), [4.05, 0.24]);
    // In the middle of a short one: its end, or its start where that is half the width away or more.
    let (short, wide) = ([[4.125, 0.], [4.375, 0.]], [[4.0625, 0.], [4.4375, 0.]]);
    assert_eq!((grab([4.25, 0.], [[4.1875, 0.], [4.3125, 0.]]), grab([4.25, 0.], [[4.3125, 0.], [4.1875, 0.]])), ([4.3125, 0.], [4.1875, 0.]));
    assert_eq!((grab([4.25, 0.], short), grab([4.25, 0.], [short[1], short[0]])), (short[0], short[1]));
    assert_eq!((grab([4.25, 0.], wide), grab([4.25, 0.], [wide[1], wide[0]])), (wide[0], wide[1]));
}

/// 0.2 mm beside a corner, on a grid of 0.5 mm: KiCad drags the corner, and by the mouse alone it would be the whole track.
#[test]
#[ignore = "requires the real Blood library; KICAD_TEST_OUT is a folder for the board"]
fn beside_a_corner_the_grid_takes_the_corner() {
    let path = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap()).join("grab.kicad_pcb");
    std::fs::write(&path, r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
(gr_rect (start 0 0) (end 30 30) (stroke (width 0.1) (type default)) (fill no) (layer "Edge.Cuts") (uuid "50000000-0000-4000-8000-000000000099"))
(segment (start 5 10) (end 10 10) (width 0.2) (layer "F.Cu") (net "A") (uuid "50000000-0000-4000-8000-000000000001"))
(segment (start 10 10) (end 14 14) (width 0.2) (layer "F.Cu") (net "A") (uuid "50000000-0000-4000-8000-000000000002"))
(via (at 5 10) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "A") (uuid "50000000-0000-4000-8000-000000000003")))"#).unwrap();
    let mut doc = Document::open(&path).unwrap();
    let find = |doc: &mut Document, last: u64| doc.find(&format!("50000000-0000-4000-8000-{last:012}")).unwrap();
    let (id, via) = (find(&mut doc, 1), find(&mut doc, 3));
    let (mouse, grid) = ([9.8, 10.02], [10., 10.]);
    let at = doc.grab_point(&[id], mouse, grid).unwrap();
    assert_eq!(at, [10., 10.]);
    let grip = |doc: &mut Document, at| doc.hold_track(&[id], at, false, false).unwrap().unwrap().grip;
    assert!(matches!(grip(&mut doc, at), Grip::Corner(_)) && matches!(grip(&mut doc, mouse), Grip::Segment(_)));
    // Further off it is the track, on its middle line.
    let at = doc.grab_point(&[id], [7.6, 10.05], [7.5, 10.]).unwrap();
    assert!(at == [7.5, 10.] && matches!(grip(&mut doc, at), Grip::Segment(_)));
    // Of several the nearest one, and a via where the mouse is.
    let other = find(&mut doc, 2);
    assert_eq!(doc.grab_point(&[id, other], [12.1, 12.05], [12., 12.]).unwrap(), [12., 12.]);
    assert_eq!(doc.grab_point(&[via], [5.1, 10.1], [5., 10.]).unwrap(), [5.1, 10.1]);
}

/// Where the via with this UUID is.
fn place(board: &str, uuid: &str) -> XY {
    sexpr::parse(board).unwrap().all("via").find(|v| v.get("uuid").is_some_and(|u| u.arg(0) == uuid)).unwrap().xy("at").unwrap()
}

#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library; KICAD_TEST_OUT gets the board after"]
fn drags_on_a_real_board() {
    let board = PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap());
    let alone = std::env::var_os("KICAD_TEST_ALONE").is_some();
    let way = if std::env::var_os("KICAD_TEST_SHOVE").is_some() { Way::Shove } else { Way::Walk };
    let free = std::env::var_os("KICAD_TEST_FREE").is_some();
    let most: usize = std::env::var("KICAD_TEST_DRAGS").ok().and_then(|n| n.parse().ok()).unwrap_or(30);
    let mut doc = Document::open(&board).unwrap();
    let tree = sexpr::parse(&doc.text().unwrap()).unwrap();
    // Older boards have numbers on their tracks, and a list of the names.
    let named: HashMap<String, String> = tree.all("net").map(|n| (n.arg(0), n.arg(1))).collect();
    let name = |net: String| named.get(&net).cloned().unwrap_or(net);
    let names: HashSet<String> = tree.all("segment").filter_map(|n| Some(name(n.get("net")?.arg(0)))).collect();
    let pick = |kind: &str| {
        // "joint" is a track taken by its start, "pair" one of a differential pair.
        let start = kind == "joint";
        let some = |net: String| !net.is_empty() && (kind != "pair" || crate::editors::pair::partner(&net).is_some_and(|p| names.contains(&p.0)));
        let all: Vec<_> = tree.all(if start || kind == "pair" { "segment" } else { kind }).filter(|n| n.get("net").is_some_and(|n| some(name(n.arg(0))))).collect();
        assert!(kind != "pair" || !all.is_empty(), "no pair on this board");
        let step = all.len() / most + 1;
        let first: usize = std::env::var("KICAD_TEST_FIRST").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
        all.into_iter().skip(first).step_by(step).filter_map(|n| {
            let at = n.xy("start").filter(|_| start).or_else(|| n.xy("at")).or_else(|| n.xy("mid")).or_else(|| n.xy("start").zip(n.xy("end")).map(|(a, b)| [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.]))?;
            Some((kind.to_owned(), n.get("uuid")?.arg(0), at))
        }).collect::<Vec<_>>()
    };
    let all: Vec<_> = std::env::var("KICAD_TEST_KINDS").unwrap_or("segment via arc".into()).split(' ').flat_map(pick).collect();
    let (mut count, mut slow, mut first, mut holds) = (BTreeMap::<String, usize>::new(), vec![], vec![], vec![]);
    let only = std::env::var("KICAD_TEST_ONLY").ok();
    // Every so many are undone too. That compares the whole text, slow on a large board.
    let steps: usize = std::env::var("KICAD_TEST_STEPS").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
    let mut moves = vec![];
    let undone: usize = std::env::var("KICAD_TEST_UNDO").ok().and_then(|n| n.parse().ok()).unwrap_or(5);
    for (i, (kind, uuid, at)) in all.iter().enumerate().filter(|(_, t)| only.as_ref().is_none_or(|o| o.split(',').any(|o| t.1.starts_with(o)))) {
        let mut say = |what: &str| *count.entry(format!("{kind} {what}")).or_default() += 1;
        // One that an earlier drag wrote anew.
        let Ok(id) = doc.find(uuid) else { say("gone"); continue };
        let d = [[0.3, 0.2], [-0.2, 0.3], [0.1, -0.4], [-0.5, -0.1]][i % 4];
        let began = std::time::Instant::now();
        let mut held = match doc.hold_track(&[id], *at, free, alone) {
            Ok(Some(held)) => held,
            Ok(None) => { say("not dragged"); continue }
            Err(why) => { println!("refused: {uuid} {at:?} {why}"); say("refused"); continue }
        };
        let taken = began.elapsed();
        holds.push(taken.as_secs_f64() * 1e3);
        let d = if kind == "arc" { d.map(|v| v * 0.3) } else { d };
        let to = [at[0] + d[0], at[1] + d[1]];
        // The cursor goes there in this many steps, not straight.
        let mut was: Option<bool> = None;
        for k in 1..=steps {
            let t = k as f64 / steps as f64;
            let aside = 0.6 * (t * std::f64::consts::TAU).sin();
            let clock = std::time::Instant::now();
            let lead = doc.drag_lead(&held, [at[0] + t * d[0] - aside * d[1], at[1] + t * d[1] + aside * d[0]], way).unwrap();
            let took = clock.elapsed().as_secs_f64() * 1e3;
            if k > 1 { moves.push(took); }
            if took > 500. { println!("slow step: {uuid} {k} {:?} {took:.0} ms, by the router {}", lead.aim, lead.routed); }
            held.went(lead.aim);
            if lead.clear && was.replace(lead.routed).is_some_and(|w| w != lead.routed) {
                println!("changes: {uuid} {k} {:?} to the router {}, held by {:?} of {}", lead.aim, lead.routed, held.grip, held.runs.len());
                say("changes its method on the way");
            }
        }
        let lead = doc.drag_lead(&held, to, way).unwrap();
        first.push(began.elapsed().as_secs_f64() * 1e3);
        if first[first.len() - 1] > 1500. {
            println!("slow: {uuid} {} ms, of these {} to take hold", began.elapsed().as_millis(), taken.as_millis());
        }
        // The mouse moves on: the board is read already.
        let clock = std::time::Instant::now();
        doc.drag_lead(&held, [to[0] + 0.01, to[1]], way).unwrap();
        slow.push(clock.elapsed().as_secs_f64() * 1e3);
        if slow[slow.len() - 1] > 500. { println!("slow after: {uuid} {:.0} ms", slow[slow.len() - 1]); }
        let edit = Edit::DragTrack { ids: vec![id], from: *at, to, way, free, alone, trail: lead.trail.clone() };
        if !lead.clear {
            say("without room");
            assert!(doc.apply(&edit).is_err());
            continue;
        }
        say(if lead.round { "round" } else if lead.routed { "by the router" } else if lead.pushed.is_empty() { "free" } else { "pushing" });
        if kind == "via" && away(lead.to, nm(to)) > 1e-5 {
            say("beside the cursor");
            println!("beside: {uuid} {at:?} {to:?} {:?}", lead.to);
        }
        if held.runs.len() > 1 && matches!(held.grip, Grip::Many(_)) {
            say("with its other half");
            println!("pair: {uuid} {at:?} {to:?} pushed {}", lead.pushed.len());
        }
        if let Grip::Joint { .. } = held.grip {
            say("with all that meet there");
            println!("joint: {uuid} {at:?} {to:?} {} runs", held.runs.len());
        }
        if held.runs.iter().any(|r| r.curve.is_some()) {
            say("with a curve on it");
            println!("curve: {uuid} {at:?} {to:?} {:?}", lead.to);
        }
        if lead.routed && lead.vias.len() > 1 {
            say("with other vias");
        }
        if lead.round || kind == "arc" {
            println!("{}: {uuid} {at:?} {to:?} {:?}", if lead.round { "round" } else { "arc" }, held.runs.first().map(|r| &r.layer));
        }
        if lead.routed {
            println!("routed: {uuid} {at:?} {to:?} {} vias", lead.vias.len());
        }
        // An arc whose sides do not let it grow stays as it is, and there is no step to undo.
        let still = kind == "arc" && plain(lead.runs[0].2.iter().copied()) == plain(held.runs[0].points.iter().copied());
        if still {
            say("held by its sides");
        }
        if i % undone == 0 && !still {
            let was = doc.text().unwrap();
            doc.apply(&edit).unwrap();
            if kind == "via" {
                let now = place(&doc.text().unwrap(), uuid);
                assert!(away(now, lead.to) < 1e-5, "{uuid} is at {now:?}, shown {:?}", lead.to);
            }
            // One that its neighbours hold is no step, and the undo would take the drag before it.
            if doc.text().unwrap() != was {
                doc.undo().unwrap();
            }
            let now = doc.text().unwrap();
            // Tracks made earlier in this session may come back in another order.
            let sorted = |t: &str| { let mut l: Vec<String> = t.lines().map(str::to_owned).collect(); l.sort(); l };
            let (now, was) = (sorted(&now), sorted(&was));
            let only = |a: &[String], b: &[String]| a.iter().filter(|l| b.binary_search(l).is_err()).take(6).cloned().collect::<Vec<_>>();
            assert!(now == was, "{kind} {i} {uuid}: undo gives the same board; before {:#?} after {:#?}", only(&was, &now), only(&now, &was));
        }
        let made = doc.apply(&edit).unwrap_or_else(|e| panic!("{kind} {uuid} {to:?}: {e}"));
        // The undo may have put tracks in another order, and the router then pushes in another order too.
        if kind == "via" && i % undone == 0 && away(place(&doc.text().unwrap(), uuid), lead.to) > 1e-5 {
            say("elsewhere after an undo");
        }
        if kind == "arc" && doc.uuid(id).is_err() {
            say("dragged into its corner");
            continue;
        }
        if lead.routed && kind != "via" {
            // The router lays it anew: what is held after is the piece at the cursor.
            // Both halves, where a pair was taken.
            let both = held.runs.len() == 2 && matches!(held.grip, Grip::Many(_));
            assert!(made.len() == 1 || made.len() == 2 && both, "{kind} {uuid}: {made:?} is held after");
            assert!(made.iter().all(|id| doc.kind(*id).unwrap().0 == "track"));
            if i % undone == 0 {
                let tree = sexpr::parse(&doc.text().unwrap()).unwrap();
                let there: HashSet<[At; 2]> = tree.all("segment").map(|s| [s.xy("start").unwrap(), s.xy("end").unwrap()].map(key)).flat_map(|[a, b]| [[a, b], [b, a]]).collect();
                let lost = lead.runs.iter().filter(|r| r.2.len() == 2 && !there.contains(&[key(r.2[0]), key(r.2[1])])).count();
                assert_eq!(lost, 0, "{kind} {uuid}: tracks shown and not written");
            }
            continue;
        }
        assert!(made == [id] || lead.runs.iter().all(|r| r.2 == held.runs[0].points), "{kind} {uuid}: {made:?} is held after, not {id}");
    }
    slow.sort_by(f64::total_cmp);
    first.sort_by(f64::total_cmp);
    holds.sort_by(f64::total_cmp);
    moves.sort_by(f64::total_cmp);
    if let Some(most) = moves.last() { println!("steps: {} of them, {:.0} ms middle, {:.0} at 99%, {most:.0} most", moves.len(), moves[moves.len() / 2], moves[moves.len() * 99 / 100]); }
    if first.is_empty() { println!("note: nothing dragged, {count:?}"); return; }
    println!("note: {count:?}; taking hold {:.1} ms middle, with the first move {:.0}, {:.0} at most, then per move {:.0} middle, {:.0} most", holds[holds.len() / 2], first[first.len() / 2], first[first.len() - 1], slow[slow.len() / 2], slow[slow.len() - 1]);
    if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
        std::fs::write(out, doc.text().unwrap()).unwrap();
    }
}

/// Three tracks dragged together, by their middles and by their open ends, push a fourth one aside.
#[test]
#[ignore = "requires the real Blood library"]
fn three_tracks_push_a_fourth() {
    let track = |i: usize, y: f64, from: f64, end: f64| format!(r#"(segment (start {from} {y}) (end {end} {y}) (width 0.2) (layer "F.Cu") (net "N{i}") (uuid "22222222-2222-4222-8222-22222222220{i}"))"#);
    let edge = r#"(gr_rect (start 0 0) (end 60 40) (stroke (width 0.05) (type default)) (fill no) (layer "Edge.Cuts") (uuid "33333333-3333-4333-8333-333333333333"))"#;
    let items = (0..4).map(|i| if i < 3 { track(i, 20. + 0.5 * i as f64, 10., 30.) } else { track(i, 21.5, 5., 40.) }).collect::<String>();
    let path = std::env::temp_dir().join(format!("three-{}.kicad_pcb", std::process::id()));
    std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {edge} {items})"#)).unwrap();
    let mut doc = Document::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let was = doc.text().unwrap();
    let ids: Vec<u64> = (0..3).map(|i| doc.find(&format!("22222222-2222-4222-8222-22222222220{i}")).unwrap()).collect();
    for (from, to, grip) in [([20., 21.], [20., 21.3], "middle"), ([30., 21.], [32., 21.3], "end")] {
        let held = doc.hold_track(&ids, from, false, false).unwrap().unwrap();
        assert_eq!((held.runs.len(), held.grip == Grip::Ends), (3, grip == "end"));
        let lead = doc.drag_lead(&held, to, Way::Shove).unwrap();
        assert!(lead.clear && !lead.round && lead.routed, "{grip}: {lead:?}");
        doc.apply(&Edit::DragTrack { ids: ids.clone(), from, to, way: Way::Shove, free: false, alone: false, trail: vec![] }).unwrap();
        let tree = sexpr::parse(&doc.text().unwrap()).unwrap();
        let tracks: Vec<_> = tree.all("segment").map(|n| (n.get("net").unwrap().arg(0), [n.xy("start").unwrap(), n.xy("end").unwrap()])).collect();
        for (i, a) in tracks.iter().enumerate() {
            for b in tracks[..i].iter().filter(|b| b.0 != a.0) {
                assert!(between(a.1, b.1) > 0.4 - 1e-3, "{grip}: {a:?} {b:?}");
            }
        }
        // The fourth one still ends where it did.
        for end in [[5., 21.5], [40., 21.5]] {
            assert!(tracks.iter().any(|t| t.0 == "N3" && t.1.iter().any(|p| away(*p, end) < 1e-6)), "{grip}: {tracks:?}");
        }
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == was, "{grip}: one step takes it back");
    }
}

/// A corner of a quarter circle, dragged to a smaller radius over the track inside of it.
#[test]
#[ignore = "requires the real Blood library"]
fn a_curve_pushes_a_track() {
    let edge = r#"(gr_rect (start 0 0) (end 60 40) (stroke (width 0.05) (type default)) (fill no) (layer "Edge.Cuts") (uuid "33333333-3333-4333-8333-333333333333"))"#;
    let m = 20. + 5. * std::f64::consts::FRAC_1_SQRT_2;
    let own = format!(r#"(segment (start 10 15) (end 20 15) (width 0.2) (layer "F.Cu") (net "A") (uuid "22222222-2222-4222-8222-222222222201"))
        (arc (start 20 15) (mid {m:.6} {:.6}) (end 25 20) (width 0.2) (layer "F.Cu") (net "A") (uuid "22222222-2222-4222-8222-222222222202"))
        (segment (start 25 20) (end 25 35) (width 0.2) (layer "F.Cu") (net "A") (uuid "22222222-2222-4222-8222-222222222203"))"#, 40. - m);
    // Outside of the corner, where a smaller radius brings the curve.
    let beside = r#"(segment (start 18 10) (end 30 22) (width 0.2) (layer "F.Cu") (net "B") (uuid "22222222-2222-4222-8222-222222222204"))"#;
    let path = std::env::temp_dir().join(format!("curve-{}.kicad_pcb", std::process::id()));
    std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {edge} {own} {beside})"#)).unwrap();
    let mut doc = Document::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let was = doc.text().unwrap();
    let ids = vec![doc.find("22222222-2222-4222-8222-222222222202").unwrap()];
    let (from, to) = ([m, 40. - m], [23.95, 16.05]);
    let held = doc.hold_track(&ids, from, false, false).unwrap().unwrap();
    // Without pushing it goes round, and pushes nothing.
    let lead = doc.drag_lead(&held, to, Way::Walk).unwrap();
    assert!(lead.pushed.is_empty() && lead.round == lead.clear, "{lead:?}");
    let lead = doc.drag_lead(&held, to, Way::Shove).unwrap();
    assert!(lead.clear && !lead.pushed.is_empty() && !lead.round, "{lead:?}");
    doc.apply(&Edit::DragTrack { ids, from, to, way: Way::Shove, free: false, alone: false, trail: vec![] }).unwrap();
    let tree = sexpr::parse(&doc.text().unwrap()).unwrap();
    assert_eq!(tree.all("arc").count(), 1, "it stays a curve");
    let line: Vec<XY> = lead.runs[0].2.clone();
    for n in tree.all("segment").filter(|n| n.get("net").unwrap().arg(0) == "B") {
        let b = [n.xy("start").unwrap(), n.xy("end").unwrap()];
        assert!(line.windows(2).all(|w| between([w[0], w[1]], b) > 0.4 - 1e-3), "{b:?}");
    }
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == was, "one step takes it back");
}

/// One end on a pad, which stays there. A pad on the other side of the board holds nothing.
#[test]
#[ignore = "requires the real Blood library"]
fn a_curve_on_a_pad_is_dragged() {
    let m = 20. + 5. * std::f64::consts::FRAC_1_SQRT_2;
    let curve = format!(r#"(segment (start 10 15) (end 20 15) (width 0.2) (layer "F.Cu") (net "A") (uuid "22222222-2222-4222-8222-222222222201"))
        (arc (start 20 15) (mid {m:.6} {:.6}) (end 25 20) (width 0.2) (layer "F.Cu") (net "A") (uuid "22222222-2222-4222-8222-222222222202"))
        (segment (start 25 20) (end 25 35) (width 0.2) (layer "F.Cu") (net "A") (uuid "22222222-2222-4222-8222-222222222203"))"#, 40. - m);
    let through = r#"thru_hole circle (at 0 0) (size 0.6 0.6) (drill 0.3) (layers "*.Cu" "*.Mask")"#.to_owned();
    let flat = |side: &str| format!(r#"smd rect (at 0 0) (size 0.6 0.6) (layers "{side}.Cu" "{side}.Mask")"#);
    for (side, pad, joined) in [("F", flat("F"), true), ("B", flat("B"), false), ("B", through, true)] {
        let pad = format!(r#"(footprint "L:P" (layer "{side}.Cu") (uuid "44444444-4444-4444-8444-444444444401") (at 25 20)
            (pad "1" {pad} (net "A") (uuid "44444444-4444-4444-8444-444444444402")))"#);
        let path = std::env::temp_dir().join(format!("curve-pad-{side}-{}.kicad_pcb", std::process::id()));
        std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {pad} {curve})"#)).unwrap();
        let mut doc = Document::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let was = doc.text().unwrap();
        let ids = vec![doc.find("22222222-2222-4222-8222-222222222202").unwrap()];
        let from = [m, 40. - m];
        let held = doc.hold_track(&ids, from, false, false).unwrap().unwrap();
        let Grip::Arc { on, .. } = &held.grip else { panic!("{:?}", held.grip) };
        assert_eq!([on[0].is_some(), on[1].is_some()], [true, !joined], "{side}");
        // Away from the corner it has to grow, and cannot where the pad holds its end. Towards the corner it can.
        for (by, still) in [(-0.3, joined), (0.3, false)] {
            let to = [from[0] + by, from[1] - by];
            doc.apply(&Edit::DragTrack { ids: ids.clone(), from, to, way: Way::Shove, free: false, alone: false, trail: vec![] }).unwrap();
            let now = doc.text().unwrap();
            assert_eq!(now == was, still, "{side} {by}");
            let tree = sexpr::parse(&now).unwrap();
            assert_eq!(tree.get("arc").unwrap().xy("end").unwrap() == [25., 20.], still, "{side} {by}");
            // What is on the pad stays connected to it.
            let ends = tree.all("segment").chain(tree.all("arc")).filter(|n| [n.xy("start"), n.xy("end")].contains(&Some([25., 20.]))).count();
            assert!(!joined || ends == 2, "{side} {by}: {ends}");
            if !still {
                doc.undo().unwrap();
                assert!(doc.text().unwrap() == was, "one step takes it back");
            }
        }
    }
}

/// Rounded corners inside one another: the inner one with a smaller radius pushes the outer two.
#[test]
#[ignore = "requires the real Blood library"]
fn a_curve_pushes_curves() {
    let edge = r#"(gr_rect (start 0 0) (end 60 40) (stroke (width 0.05) (type default)) (fill no) (layer "Edge.Cuts") (uuid "33333333-3333-4333-8333-333333333333"))"#;
    let line = |net: &str, k: usize, out: f64| {
        let (y, x, m) = (15. - out, 25. + out, (5. + out) * std::f64::consts::FRAC_1_SQRT_2);
        format!(r#"(segment (start 10 {y}) (end 20 {y}) (width 0.2) (layer "F.Cu") (net "{net}") (uuid "22222222-2222-4222-8222-2222222222{k}1"))
        (arc (start 20 {y}) (mid {:.6} {:.6}) (end {x} 20) (width 0.2) (layer "F.Cu") (net "{net}") (uuid "22222222-2222-4222-8222-2222222222{k}2"))
        (segment (start {x} 35) (end {x} 20) (width 0.2) (layer "F.Cu") (net "{net}") (uuid "22222222-2222-4222-8222-2222222222{k}3"))"#, 20. + m, 20. - m)
    };
    let path = std::env::temp_dir().join(format!("curves-{}.kicad_pcb", std::process::id()));
    std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {edge} {} {} {})"#, line("A", 0, 0.), line("B", 1, 0.4), line("C", 2, 0.8))).unwrap();
    let mut doc = Document::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let was = doc.text().unwrap();
    let ids = vec![doc.find("22222222-2222-4222-8222-222222222202").unwrap()];
    let m = 5. * std::f64::consts::FRAC_1_SQRT_2;
    let (from, to) = ([20. + m, 20. - m], [23.95, 16.05]);
    let held = doc.hold_track(&ids, from, false, false).unwrap().unwrap();
    assert!(!doc.drag_lead(&held, to, Way::Walk).unwrap().clear);
    let lead = doc.drag_lead(&held, to, Way::Shove).unwrap();
    assert!(lead.clear && lead.pushed.iter().filter(|p| p.mid.is_some()).count() == 2, "{lead:?}");
    doc.apply(&Edit::DragTrack { ids, from, to, way: Way::Shove, free: false, alone: false, trail: vec![] }).unwrap();
    let tree = sexpr::parse(&doc.text().unwrap()).unwrap();
    assert_eq!((tree.all("arc").count(), tree.all("segment").count()), (3, 6), "nothing is cut up");
    let mut lines = vec![];
    for k in 0..3 {
        let [a, arc, b] = [1, 2, 3].map(|n| {
            let id = format!("22222222-2222-4222-8222-2222222222{k}{n}");
            tree.all(if n == 2 { "arc" } else { "segment" }).find(|s| s.get("uuid").unwrap().arg(0) == id).expect("each keeps its UUID")
        });
        let [s, m, e] = ["start", "mid", "end"].map(|p| arc.xy(p).unwrap());
        assert!(a.xy("end") == Some(s) && b.xy("end") == Some(e), "the ends still meet");
        assert!(s[0] > 20.5, "it has a smaller radius: {s:?}");
        lines.push(super::super::arc_drag::curve([s, m, e]));
    }
    for w in lines.windows(2) {
        let gap = w[0].windows(2).flat_map(|a| w[1].windows(2).map(move |b| between([a[0], a[1]], [b[0], b[1]]))).fold(f64::MAX, f64::min);
        assert!((0.4 - 1e-3..0.42).contains(&gap), "{gap}");
    }
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == was, "one step takes it back");
}

/// Tracks side by side, two to four at a time, each of another net.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library; KICAD_TEST_OUT gets the board after"]
fn drags_several_on_a_real_board() {
    let board = PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap());
    let most: usize = std::env::var("KICAD_TEST_DRAGS").ok().and_then(|n| n.parse().ok()).unwrap_or(30);
    let push = if std::env::var_os("KICAD_TEST_SHOVE").is_some() { Way::Shove } else { Way::Walk };
    let mut doc = Document::open(&board).unwrap();
    let tree = sexpr::parse(&doc.text().unwrap()).unwrap();
    let all: Vec<(String, String, String, [XY; 2])> = tree.all("segment").filter_map(|n| Some((n.get("uuid")?.arg(0), n.get("net")?.arg(0), n.get("layer")?.arg(0), [n.xy("start")?, n.xy("end")?]))).filter(|t| away(t.3[0], t.3[1]) > 1.).collect();
    let way = |s: [XY; 2]| { let l = away(s[0], s[1]); [(s[1][0] - s[0][0]) / l, (s[1][1] - s[0][1]) / l] };
    // By their ends instead, on a board with tracks that stop short.
    let loose = std::env::var_os("KICAD_TEST_ENDS").is_some();
    let mid = |s: [XY; 2]| if loose { s[1] } else { [(s[0][0] + s[1][0]) / 2., (s[0][1] + s[1][1]) / 2.] };
    let mut sets = vec![];
    for (i, t) in all.iter().enumerate() {
        let u = way(t.3);
        let mut set = vec![t.0.clone()];
        let mut nets = vec![&t.1];
        for s in &all[i + 1..] {
            let v = way(s.3);
            if s.2 == t.2 && !nets.contains(&&s.1) && (u[0] * v[1] - u[1] * v[0]).abs() < 1e-4 && between(s.3, t.3) < 1. && set.len() < 4 {
                set.push(s.0.clone());
                nets.push(&s.1);
            }
        }
        if set.len() > 1 {
            sets.push((set, mid(t.3), if loose { [u[0] - u[1], u[1] + u[0]] } else { [-u[1], u[0]] }));
        }
    }
    let step = sets.len() / most + 1;
    let (mut count, mut slow) = (BTreeMap::<String, usize>::new(), vec![]);
    for (i, (set, at, across)) in sets.iter().step_by(step).enumerate() {
        let Ok(ids) = set.iter().map(|u| doc.find(u)).collect::<Result<Vec<u64>, _>>() else { *count.entry("gone".into()).or_default() += 1; continue };
        let far = [0.2, -0.3, 0.5, -0.1][i % 4];
        let to = [at[0] + far * across[0], at[1] + far * across[1]];
        let Some(held) = doc.hold_track(&ids, *at, false, false).unwrap() else { *count.entry("not dragged".into()).or_default() += 1; continue };
        // The first look reads the board again; the mouse then moves on.
        doc.drag_lead(&held, to, push).unwrap();
        let clock = std::time::Instant::now();
        let lead = doc.drag_lead(&held, to, push).unwrap();
        slow.push(clock.elapsed().as_secs_f64() * 1e3);
        let edit = Edit::DragTrack { ids: ids.clone(), from: *at, to, way: push, free: false, alone: false, trail: vec![] };
        *count.entry(format!("{}{} {}", held.runs.len(), if held.grip == Grip::Ends { " ends" } else { "" }, if lead.routed { "by the router" } else if lead.round { "round" } else if !lead.pushed.is_empty() { "pushing" } else if lead.clear { "free" } else { "without room" })).or_default() += 1;
        if !lead.clear {
            assert!(doc.apply(&edit).is_err());
            continue;
        }
        println!("several: {} {} {at:?} {to:?} {:?}", held.runs.len(), lead.routed, held.runs.iter().map(|r| &r.net).collect::<Vec<_>>());
        let sorted = |t: String| { let mut l: Vec<String> = t.lines().map(str::to_owned).collect(); l.sort(); l };
        let was = sorted(doc.text().unwrap());
        doc.apply(&edit).unwrap_or_else(|e| panic!("{set:?} {to:?}: {e}"));
        // Where an earlier drag brought them there already nothing is written, and there is no step to undo.
        if sorted(doc.text().unwrap()) == was {
            assert!(lead.routed || held.runs.iter().zip(&lead.runs).all(|(r, l)| plain(r.points.iter().copied()) == l.2), "{set:?}: something was to change");
            *count.entry("there already".into()).or_default() += 1;
        } else if i % 5 == 0 {
            doc.undo().unwrap();
            let now = sorted(doc.text().unwrap());
            let only = |a: &[String], b: &[String]| a.iter().filter(|l| b.binary_search(l).is_err()).take(8).cloned().collect::<Vec<_>>();
            assert!(now == was, "{set:?}: undo gives the same board; before {:#?} after {:#?}, {} and {} lines", only(&was, &now), only(&now, &was), was.len(), now.len());
            doc.apply(&edit).unwrap();
        }
    }
    slow.sort_by(f64::total_cmp);
    println!("note: {count:?}; per move {:.0} ms middle, {:.0} most", slow[slow.len() / 2], slow[slow.len() - 1]);
    if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
        std::fs::write(out, doc.text().unwrap()).unwrap();
    }
}

/// A route drawn over an older track of its net, and one that goes another way between the same ends.
#[test]
#[ignore = "requires the real Blood library"]
fn a_new_route_takes_the_older_one_away() {
    let id = |n: usize| format!("22222222-2222-4222-8222-2222222222{n:02}");
    let seg = |n: usize, a: XY, b: XY| format!(r#"(segment (start {} {}) (end {} {}) (width 0.2) (layer "F.Cu") (net "A") (uuid "{}"))"#, a[0], a[1], b[0], b[1], id(n));
    let old = [seg(1, [8., 8.], [10., 10.]), seg(2, [10., 10.], [20., 10.]), seg(3, [20., 10.], [22., 8.])].join("\n");
    for (points, gone, left) in [
        // The same again, which cuts nothing.
        (vec![[10., 10.], [20., 10.]], vec![2], 3),
        // The same again with a corner in it.
        (vec![[8., 8.], [10., 10.], [20., 10.]], vec![1, 2], 3),
        // Round below it.
        (vec![[10., 10.], [12., 12.], [18., 12.], [20., 10.]], vec![2], 5),
        // Only as far as its middle: the first half goes, which has the UUID, the other stays.
        (vec![[10., 10.], [12., 12.], [13., 12.], [15., 10.]], vec![2], 6),
        // One that ends elsewhere takes nothing.
        (vec![[10., 10.], [15., 15.]], vec![], 4),
    ] {
        let path = std::env::temp_dir().join(format!("loops-{}-{left}.kicad_pcb", std::process::id()));
        std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {old})"#)).unwrap();
        let mut doc = Document::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let was = doc.text().unwrap();
        let leg = crate::editors::tools::Leg::new("F.Cu", points.clone());
        doc.apply(&Edit::Route { legs: vec![leg], vias: vec![], spans: vec![], width: 0.2, via_size: 0.6, via_drill: 0.3, keep_loops: false, shove: true }).unwrap();
        let tree = sexpr::parse(&doc.text().unwrap()).unwrap();
        let all: Vec<_> = tree.all("segment").collect();
        assert_eq!(all.len(), left, "{points:?}");
        for n in 1..=3 {
            assert_eq!(all.iter().any(|s| s.get("uuid").unwrap().arg(0) == id(n)), !gone.contains(&n), "{points:?} track {n}");
        }
        if left == 6 {
            assert!(all.iter().any(|s| [s.xy("start"), s.xy("end")].contains(&Some([20., 10.])) && [s.xy("start"), s.xy("end")].contains(&Some([15., 10.]))));
        }
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == was, "one step takes it back: {points:?}");
    }
}

/// An older track of which one piece belongs to a tuning pattern stays whole.
#[test]
#[ignore = "requires the real Blood library"]
fn a_new_route_leaves_a_tuning_pattern_alone() {
    let id = |n: usize| format!("22222222-2222-4222-8222-2222222222{n:02}");
    let seg = |n: usize, a: XY, b: XY| format!(r#"(segment (start {} {}) (end {} {}) (width 0.2) (layer "F.Cu") (net "A") (uuid "{}"))"#, a[0], a[1], b[0], b[1], id(n));
    let old = [seg(1, [8., 8.], [10., 10.]), seg(2, [10., 10.], [15., 9.]), seg(3, [15., 9.], [20., 10.]), seg(4, [20., 10.], [22., 8.])].join("\n");
    for (made, left) in [(String::new(), 5), (format!(r#"(generated (uuid "{}") (type tuning_pattern) (name "T") (layer "F.Cu") (members "{}"))"#, id(9), id(2)), 7)] {
        let path = std::env::temp_dir().join(format!("loops-made-{}-{left}.kicad_pcb", std::process::id()));
        std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {old} {made})"#)).unwrap();
        let mut doc = Document::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let leg = crate::editors::tools::Leg::new("F.Cu", vec![[10., 10.], [12., 12.], [18., 12.], [20., 10.]]);
        doc.apply(&Edit::Route { legs: vec![leg], vias: vec![], spans: vec![], width: 0.2, via_size: 0.6, via_drill: 0.3, keep_loops: false, shove: true }).unwrap();
        assert_eq!(sexpr::parse(&doc.text().unwrap()).unwrap().all("segment").count(), left, "{made}");
    }
}

/// Tracks of a real board drawn again, over themselves and round a corner beside them: whatever that takes away, no
/// net comes apart, and one step brings all of it back.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn redrawing_keeps_nets_whole() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let most: usize = std::env::var("KICAD_TEST_DRAGS").ok().and_then(|n| n.parse().ok()).unwrap_or(60);
    let was = doc.text().unwrap();
    let tree = sexpr::parse(&was).unwrap();
    let all: Vec<_> = tree.all("segment").filter(|n| n.get("net").is_some_and(|n| !n.arg(0).is_empty())).collect();
    let open = doc.unrouted().unwrap().len();
    let mut count = BTreeMap::<&str, usize>::new();
    for (i, n) in all.iter().step_by(all.len() / most + 1).enumerate() {
        let (a, b) = (n.xy("start").unwrap(), n.xy("end").unwrap());
        let (id, d) = (n.get("uuid").unwrap().arg(0), [b[0] - a[0], b[1] - a[1]]);
        // On to the far end of a track that goes on from here, every other time.
        let next = all.iter().filter(|o| i % 2 == 1 && o.get("net").unwrap().arg(0) == n.get("net").unwrap().arg(0) && o.get("layer").unwrap().arg(0) == n.get("layer").unwrap().arg(0) && o.get("uuid").unwrap().arg(0) != id);
        let far = next.filter_map(|o| { let (s, e) = (o.xy("start")?, o.xy("end")?); if s == b { Some(e) } else { (e == b).then_some(s) } }).next();
        let beside = [a[0] + d[0] / 2. - d[1] * 0.2, a[1] + d[1] / 2. + d[0] * 0.2];
        for (how, points) in [("over", [Some(a), Some(b), far]), ("beside", [Some(a), Some(beside), far.or(Some(b))])] {
            let leg = crate::editors::tools::Leg::new(n.get("layer").unwrap().arg(0), points.into_iter().flatten().collect());
            let width = n.get("width").unwrap().num(0).unwrap();
            if doc.apply(&Edit::Route { legs: vec![leg.clone()], vias: vec![], spans: vec![], width, via_size: 0.6, via_drill: 0.3, keep_loops: false, shove: true }).is_err() {
                *count.entry("refused").or_default() += 1;
                continue;
            }
            let after = doc.unrouted().unwrap().len();
            assert!(after <= open, "{how} {id} {leg:?}: {open} open before, {after} after");
            let gone = doc.find(&id).is_err();
            *count.entry(match (how, gone) { ("over", true) => "over, old gone", ("over", _) => "over, old kept", (_, true) => "beside, old gone", _ => "beside, old kept" }).or_default() += 1;
            doc.undo().unwrap();
        }
    }
    // That it would be seen: without some of these tracks a net is apart.
    let cut = all.iter().step_by(all.len() / 10 + 1).filter(|n| {
        let id = doc.find(&n.get("uuid").unwrap().arg(0)).unwrap();
        doc.apply(&Edit::Delete { ids: vec![id] }).unwrap();
        let more = doc.unrouted().unwrap().len() > open;
        doc.undo().unwrap();
        more
    });
    let cut = cut.count();
    println!("{open} open; {count:?}; {cut} of 10 seen when deleted");
    assert!(cut > 0);
    assert!(doc.text().unwrap() == was, "undone");
}

/// A route from one via onto the middle of a track that comes from another: what is left beyond goes.
#[test]
#[ignore = "requires the real Blood library"]
fn a_new_route_clears_the_dead_end_it_leaves() {
    let id = |n: usize| format!("22222222-2222-4222-8222-2222222222{n:02}");
    let via = |n: usize, at: XY| format!(r#"(via (at {} {}) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "A") (uuid "{}"))"#, at[0], at[1], id(n));
    let zone = r#"(zone (net "A") (layer "F.Cu") (uuid "22222222-2222-4222-8222-222222222277") (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2) (fill (thermal_gap 0.3) (thermal_bridge_width 0.3)) (polygon (pts (xy 18 8) (xy 24 8) (xy 24 12) (xy 18 12))))"#;
    let made = format!(r#"(generated (uuid "{}") (type tuning_pattern) (name "T") (layer "F.Cu") (members "{}"))"#, id(9), id(1));
    for (more, keep_loops, left) in [("", false, 2), ("", true, 3), (zone, false, 3), (&made, false, 3), (&via(4, [20., 10.]), false, 3)] {
        let path = std::env::temp_dir().join(format!("dead-{}-{left}.kicad_pcb", std::process::id()));
        std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (segment (start 10 10) (end 20 10) (width 0.2) (layer "F.Cu") (net "A") (uuid "{}")) {} {} {more})"#, id(1), via(2, [10., 10.]), via(3, [15., 5.]))).unwrap();
        let mut doc = Document::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let was = doc.text().unwrap();
        let leg = crate::editors::tools::Leg::new("F.Cu", vec![[15., 5.], [15., 10.]]);
        doc.apply(&Edit::Route { legs: vec![leg], vias: vec![], spans: vec![], width: 0.2, via_size: 0.6, via_drill: 0.3, keep_loops, shove: true }).unwrap();
        let tree = sexpr::parse(&doc.text().unwrap()).unwrap();
        assert_eq!(tree.all("segment").count(), left, "{more} {keep_loops}");
        assert!(tree.all("segment").any(|s| s.get("uuid").unwrap().arg(0) == id(1)), "the half to the via keeps the UUID");
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == was);
    }
}
/// The squares give all that a place or a track could touch.
#[test]
fn what_is_nearby_is_found() {
    let land = |[x, y, r, b]: [i64; 4]| Land { at: [0.; 2], area: [x, y, r, b], layers: vec![] };
    let mm = 1_000_000;
    // One over a corner of four squares, one below zero, a large one, and one far off.
    let lands = [land([mm - 5, mm - 5, mm + 5, mm + 5]), land([-300, -300, -100, -100]), land([0, 0, 20 * mm, 20 * mm]), land([50 * mm, 50 * mm, 51 * mm, 51 * mm])];
    let nearby = Nearby::new(&lands);
    assert_eq!(nearby.about([mm + 4, mm + 4, mm + 4, mm + 4]), [0, 2]);
    assert_eq!(nearby.about([-200, -200, -200, -200]), [1, 2]);
    assert!(nearby.about([49 * mm, 50 * mm, 50 * mm, 50 * mm]).contains(&3));
    // More squares than there are pads: all of them.
    assert_eq!(nearby.about([0, 0, 99 * mm, 99 * mm]), [0, 1, 2, 3]);
}

/// Tracks that the solder mask leaves open come along with a via, keep their opening and their margin,
/// and are not taken for the covered ones beside them.
#[test]
#[ignore = "requires the real Blood library"]
fn exposed_tracks_are_dragged_and_pushed_as_they_are() {
    let id = |n: u32| format!("22222222-2222-4222-8222-2222222222{n:02}");
    let track = |n: u32, net: &str, a: XY, b: XY, finish: &str| format!(r#"(segment (start {} {}) (end {} {}) (width 0.2) {finish} (net "{net}") (uuid "{}"))"#, a[0], a[1], b[0], b[1], id(n));
    let (covered, open, tight) = (r#"(layer "F.Cu")"#, r#"(layers "F.Cu" "F.Mask")"#, r#"(layers "F.Cu" "F.Mask") (solder_mask_margin -0.05)"#);
    let items = [
        format!(r#"(via (at 10 10) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "A") (uuid "{}"))"#, id(1)),
        // One line, open at first and covered after.
        track(2, "A", [10., 10.], [15., 10.], tight),
        track(3, "A", [15., 10.], [20., 15.], covered),
        // Two of one net: the covered one comes first in the file, the open one is pushed.
        track(4, "B", [30., 30.], [40., 30.], covered),
        track(5, "B", [30., 20.5], [40., 20.5], open),
        track(6, "C", [33., 20.], [37., 20.], covered),
    ].concat();
    let edge = r#"(gr_rect (start 0 0) (end 60 40) (stroke (width 0.05) (type default)) (fill no) (layer "Edge.Cuts") (uuid "33333333-3333-4333-8333-333333333333"))"#;
    let path = std::env::temp_dir().join(format!("open-{}.kicad_pcb", std::process::id()));
    std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {edge} {items})"#)).unwrap();
    let mut doc = Document::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let was = doc.text().unwrap();
    let of = |doc: &mut Document, net: &str| -> Vec<([XY; 2], bool, Option<f64>)> {
        let tree = sexpr::parse(&doc.text().unwrap()).unwrap();
        tree.all("segment").filter(|n| n.get("net").unwrap().arg(0) == net).map(|n| ([n.xy("start").unwrap(), n.xy("end").unwrap()], exposed::is_open(n), exposed::margin(n))).collect()
    };
    let at = |t: &[XY; 2], p: XY| t.iter().any(|q| away(*q, p) < 1e-6);
    // The via takes its open track along.
    let via = doc.find(&id(1)).unwrap();
    doc.apply(&Edit::DragTrack { ids: vec![via], from: [10., 10.], to: [10., 12.], way: Way::Walk, free: false, alone: false, trail: vec![] }).unwrap();
    let now = of(&mut doc, "A");
    assert!(now.iter().any(|t| at(&t.0, [10., 12.]) && t.1 && t.2 == Some(-0.05)), "{now:?}");
    assert!(now.iter().any(|t| at(&t.0, [20., 15.]) && !t.1 && t.2.is_none()), "{now:?}");
    doc.undo().unwrap();
    // Dragged itself.
    let own = doc.find(&id(2)).unwrap();
    doc.apply(&Edit::DragTrack { ids: vec![own], from: [12., 10.], to: [12., 11.], way: Way::Walk, free: false, alone: false, trail: vec![] }).unwrap();
    let now = of(&mut doc, "A");
    assert!(now.iter().any(|t| at(&t.0, [10., 10.]) && t.1) && now.iter().any(|t| !t.1), "{now:?}");
    doc.undo().unwrap();
    // Pushed by its neighbour.
    let pushes = doc.find(&id(6)).unwrap();
    doc.apply(&Edit::DragTrack { ids: vec![pushes], from: [35., 20.], to: [35., 20.3], way: Way::Shove, free: false, alone: false, trail: vec![] }).unwrap();
    let now = of(&mut doc, "B");
    assert!(now.len() > 2, "{now:?}");
    assert!(now.iter().all(|t| t.1 == (t.0[0][1] < 25.)), "{now:?}");
    doc.undo().unwrap();
    // As properties: covered, open, and on another layer.
    let mut set = |key: &str, value: &str| doc.apply(&Edit::SetProperties { changes: vec![(own, key.into(), value.into())] });
    set("Layer", "B.Cu").unwrap();
    set("Soldermask margin", "0.1").unwrap();
    set("Layer", "In1.Cu").unwrap();
    assert!(set("Soldermask opening", "yes").is_err());
    set("Layer", "F.Cu").unwrap();
    set("Soldermask opening", "yes").unwrap();
    assert_eq!(of(&mut doc, "A")[0].1, true);
    for _ in 0..5 {
        doc.undo().unwrap();
    }
    assert!(doc.text().unwrap() == was);
}

/// A via holds tracks on its own layers only. Every case is on In1.Cu, with each kind of via at the place.
#[test]
#[ignore = "requires the real Blood library"]
fn a_via_holds_only_on_its_layers() {
    let id = |n: u32| format!("22222222-2222-4222-8222-2222222222{n:02}");
    let mut wrong = vec![];
    for (kind, ends, holds) in [
        ("", "", false),
        ("", r#""F.Cu" "B.Cu""#, true),
        ("blind", r#""F.Cu" "In1.Cu""#, true),
        ("blind", r#""F.Cu" "In2.Cu""#, true),
        ("buried", r#""In2.Cu" "B.Cu""#, false),
        ("micro", r#""In2.Cu" "B.Cu""#, false),
    ] {
        let track = |n: u32, net: &str, a: XY, b: XY| format!(r#"(segment (start {} {}) (end {} {}) (width 0.2) (layer "In1.Cu") (net "{net}") (uuid "{}"))"#, a[0], a[1], b[0], b[1], id(n));
        let via = |n: u32, net: &str, p: XY| if ends.is_empty() { String::new() } else { format!(r#"(via {kind} (at {} {}) (size 0.6) (drill 0.3) (layers {ends}) (net "{net}") (uuid "{}"))"#, p[0], p[1], id(n)) };
        let items = [
            // Two that meet, and three.
            track(1, "A", [10., 10.], [20., 10.]), track(2, "A", [20., 10.], [25., 15.]), via(3, "A", [20., 10.]),
            track(4, "B", [40., 10.], [50., 10.]), track(5, "B", [50., 10.], [60., 10.]), track(6, "B", [50., 10.], [50., 20.]), via(7, "B", [50., 10.]),
            // A curve that runs on into a straight track.
            track(8, "C", [10., 40.], [20., 40.]), track(9, "C", [25., 45.], [25., 55.]), via(10, "C", [20., 40.]),
            format!(r#"(arc (start 20 40) (mid 23.535534 41.464466) (end 25 45) (width 0.2) (layer "In1.Cu") (net "C") (uuid "{}"))"#, id(11)),
            // A detour.
            track(12, "D", [40., 40.], [42., 40.]), track(13, "D", [42., 40.], [42., 45.]), track(14, "D", [42., 45.], [48., 45.]), track(15, "D", [48., 45.], [48., 40.]), track(16, "D", [48., 40.], [50., 40.]), via(17, "D", [42., 45.]),
        ].concat();
        let edge = r#"(gr_rect (start 0 0) (end 80 70) (stroke (width 0.05) (type default)) (fill no) (layer "Edge.Cuts") (uuid "33333333-3333-4333-8333-333333333333"))"#;
        let path = std::env::temp_dir().join(format!("spans-{}.kicad_pcb", std::process::id()));
        std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {edge} {items})"#)).unwrap();
        let mut doc = Document::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let was = doc.text().unwrap();
        // The ends of the straight tracks of a net after an edit, which is taken back.
        let mut after = |edit: &dyn Fn(u64) -> Edit, track: u32, net: &str| -> Vec<[XY; 2]> {
            let own = doc.find(&id(track)).unwrap();
            doc.apply(&edit(own)).unwrap();
            let tree = sexpr::parse(&doc.text().unwrap()).unwrap();
            if doc.text().unwrap() != was {
                doc.undo().unwrap();
            }
            assert!(doc.text().unwrap() == was);
            tree.all("segment").filter(|n| n.get("net").unwrap().arg(0) == net).map(|n| [n.xy("start").unwrap(), n.xy("end").unwrap()]).collect()
        };
        let drag = |from: XY, to: XY| move |id: u64| Edit::DragTrack { ids: vec![id], from, to, way: Way::Walk, free: false, alone: true, trail: vec![] };
        let ends_at = |all: &[[XY; 2]], p: XY| all.iter().flatten().filter(|q| away(**q, p) < 1e-6).count();
        let found = [
            ("corner", ends_at(&after(&drag([20., 10.], [20., 7.]), 1, "A"), [20., 7.]) == 0),
            ("joint", ends_at(&after(&drag([50., 10.], [51., 8.]), 5, "B"), [50., 10.]) == 3),
            ("curve", ends_at(&after(&drag([23.535534, 41.464466], [22.8, 42.2]), 11, "C"), [20., 40.]) > 0),
            ("detour", after(&|id| Edit::OptimizeTracks { ids: vec![id], corners: crate::editors::track_corners::Corners::Sharp45 }, 13, "D").len() > 1),
        ];
        wrong.extend(found.iter().filter(|f| f.1 != holds).map(|f| format!("{kind} {ends}: {}", f.0)));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn what_is_far_above_a_track_does_not_cut_it() {
    let strip = |id: u64, a: XY, b: XY| Strip { id, layer: "F.Cu".into(), ends: [a, b], mid: None, width: 0.2 };
    let few = vec![strip(1, [0., 0.], [10., 0.]), strip(2, [5., 0.05], [5., 3.])];
    let cut = |tracks: Vec<Strip>| {
        let net = NetCopper { name: "A".into(), tracks, lands: vec![], cuts: Cuts::default() };
        let all = net.cut("F.Cu");
        assert!(std::sync::Arc::ptr_eq(&all, &net.cut("F.Cu")));
        all.0.iter().filter(|p| p.id < 3).map(|p| (p.id, p.ends)).collect::<Vec<_>>()
    };
    let parts = [(1, [[0., 0.], [5., 0.]]), (1, [[5., 0.], [10., 0.]]), (2, [[5., 0.05], [5., 3.]])];
    assert_eq!(cut(few.clone()), parts);
    assert_eq!(cut(few.into_iter().chain((3..40).map(|i| strip(i, [0., i as f64 + 1.], [10., i as f64 + 1.]))).collect()), parts);
}
