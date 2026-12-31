//! Routes drawn on real boards. Each test writes a board for KiCad's own rules check to judge.
use super::*;
use crate::editors::pair::{PairLeg, PairSizes};
use crate::editors::tools::Half;
use std::path::PathBuf;
use std::time::Instant;

fn routes(way: Way, name: &str) {
    let board = PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap());
    let mut doc = Document::open(&board).unwrap();
    let before = doc.text().unwrap();
    // Every pad on the front with a net, by net.
    let layers = doc.layers().unwrap();
    let front = layers.iter().find(|l| l.name == "F.Cu").unwrap().id;
    let mut pads: std::collections::BTreeMap<String, Vec<XY>> = Default::default();
    let places: std::collections::BTreeSet<[i64; 2]> = doc
        .scene()
        .unwrap()
        .items()
        .iter()
        .filter(|i| i.layer == front)
        .map(|i| i.bounds())
        .filter(|b| b[2] - b[0] < 4. && b[3] - b[1] < 4.)
        .map(|b| [((b[0] + b[2]) * 5e2) as i64, ((b[1] + b[3]) * 5e2) as i64])
        .collect();
    for [x, y] in places {
        if let Ok(s) = doc.route_start([x as f64 / 1e3, y as f64 / 1e3], "F.Cu", 0.01) {
            let known = pads.entry(s.net).or_default();
            if s.layer == "F.Cu" && !known.contains(&s.at) {
                known.push(s.at);
            }
        }
    }
    let (mut tried, mut clear, mut arrived, mut pushed, mut slow) = (0, 0, 0, 0, vec![]);
    'nets: for ends in pads.values().filter(|p| p.len() > 1) {
        for pair in ends.windows(2).take(3) {
            let (a, b) = (pair[0], pair[1]);
            let far = (a[0] - b[0]).hypot(a[1] - b[1]);
            if !(1.0..15.).contains(&far) {
                continue;
            }
            if tried >= 60 {
                break 'nets;
            }
            // An earlier route may have pushed the via there away.
            let Ok(s) = doc.route_start(a, "F.Cu", 0.01) else {
                assert!(way == Way::Shove && pushed > 0);
                continue;
            };
            tried += 1;
            let sizes = [s.width.unwrap_or(0.2), s.via_size.unwrap_or(0.6), s.via_drill.unwrap_or(0.3)];
            let began = Instant::now();
            let lead = doc.route_lead(&s.net, "F.Cu", sizes, s.at, b, b, true, way, 0.01).unwrap();
            slow.push(began.elapsed().as_secs_f64() * 1e3);
            // The next question about the same board, as when the mouse moves on.
            let began = Instant::now();
            doc.route_lead(&s.net, "F.Cu", sizes, s.at, b, b, true, way, 0.01).unwrap();
            slow.push(began.elapsed().as_secs_f64() * 1e3);
            if !lead.clear {
                continue;
            }
            // Where there is no way to the pad, a track ends short of it, as in KiCad.
            let there = lead.points.last().is_some_and(|p| away(*p, b) < 0.01);
            assert!(lead.joined == there, "{} from {a:?} to {b:?}: {:?}", s.net, lead.points);
            arrived += usize::from(there);
            clear += 1;
            pushed += usize::from(!lead.pushed.is_empty());
            let mut points = vec![s.at];
            points.extend(lead.points);
            let leg = Leg { layer: "F.Cu".into(), points, arcs: vec![], width: None };
            let edit = Edit::Route {
                legs: vec![leg],
                vias: vec![],
                spans: vec![],
                width: sizes[0],
                via_size: sizes[1],
                via_drill: sizes[2],
                keep_loops: false, shove: way == Way::Shove,
            };
            doc.apply(&edit).unwrap_or_else(|e| panic!("{} from {a:?} to {b:?}: {e}", s.net));
        }
    }
    let warm: Vec<f64> = slow.iter().skip(1).step_by(2).copied().collect();
    let cold: Vec<f64> = slow.iter().step_by(2).copied().collect();
    let mid = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        (v[v.len() / 2], v[v.len() - 1])
    };
    println!("fill: {name}: {clear} of {tried} clear, {arrived} arrived, {pushed} pushing; first ms {:.1?}, again ms {:.1?}", mid(cold), mid(warm));
    if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
        std::fs::write(PathBuf::from(out).join(format!("{name}.kicad_pcb")), doc.text().unwrap()).unwrap();
    }
    assert!(arrived * 10 >= clear * 9, "{arrived} of {clear} arrived");
    for _ in 0..clear {
        doc.undo().unwrap();
    }
    assert!(doc.text().unwrap() == before);
}

#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn routes_go_round() {
    routes(Way::Walk, "walk");
}
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn routes_push_aside() {
    routes(Way::Shove, "shove");
}

/// The name of an item's net, also on a board of an older version that numbers them.
fn net_of(board: &Sexpr, n: &Sexpr) -> String {
    let net = n.get("net").unwrap().arg(0);
    board.all("net").find(|t| t.arg(0) == net).map_or(net, |t| t.arg(1))
}

/// Tracks drawn again a little nearer to their neighbours, which then have to give way.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn neighbours_give_way() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let whole = crate::editors::sexpr::parse(&doc.text().unwrap()).unwrap();
    let place = |n: &Sexpr, k: &str| n.get(k).map(|p| [p.num(0).unwrap(), p.num(1).unwrap()]).unwrap();
    // Each on the board as it was, so that what is laid does not depend on the ones before.
    let alone = std::env::var_os("KICAD_TEST_ALONE").is_some();
    let (mut tried, mut done, mut slow) = (0, 0, vec![]);
    for n in whole.all("segment") {
        if tried == 60 {
            break;
        }
        let (a, b) = (place(n, "start"), place(n, "end"));
        let long = away(a, b);
        if long < 3. {
            continue;
        }
        // An earlier one may have pushed it.
        let Ok(id) = doc.find(&n.get("uuid").unwrap().arg(0)) else { continue };
        let net = net_of(&whole, n);
        let layer = n.get("layer").unwrap().arg(0);
        let width = n.get("width").unwrap().num(0).unwrap();
        let on = [(b[0] - a[0]) / long, (b[1] - a[1]) / long];
        let over = [0.1, 0.2, -0.1, -0.2][tried % 4];
        let spot = |along: f64| [a[0] + on[0] * along - on[1] * over, a[1] + on[1] * along + on[0] * over].map(|v| (v * 1e6).round() / 1e6);
        let (p, q) = (spot(0.6), spot(long - 0.6));
        let Ok(s) = doc.route_start(a, &layer, 0.01) else { continue };
        if s.net != net || s.layer != layer {
            continue;
        }
        doc.apply(&Edit::Delete { ids: vec![id] }).unwrap();
        let sizes = [width, s.via_size.unwrap_or(0.6), s.via_drill.unwrap_or(0.3)];
        let lead = doc.route_lead(&net, &layer, sizes, p, q, q, true, Way::Walk, 0.).unwrap();
        // Room enough already.
        if lead.clear && lead.points.len() == 1 {
            doc.undo().unwrap();
            continue;
        }
        tried += 1;
        let legs = vec![Leg { layer: layer.clone(), points: vec![a, p, q, b], arcs: vec![], width: None }];
        let began = Instant::now();
        let drawn = doc.apply(&Edit::Route { legs, vias: vec![], spans: vec![], width, via_size: sizes[1], via_drill: sizes[2], keep_loops: false, shove: true });
        slow.push(began.elapsed().as_secs_f64() * 1e3);
        match drawn {
            Ok(_) => {
                done += 1;
                if alone {
                    println!("laid: {net} {layer} {over} {a:?} {b:?}");
                    doc.undo().unwrap();
                    doc.undo().unwrap();
                }
            }
            Err(e) => {
                println!("note: {net} {layer} {over} {a:?} {b:?}: {e}");
                doc.undo().unwrap();
            }
        }
    }
    assert!(tried > 0, "no track here that has to push");
    slow.sort_by(f64::total_cmp);
    println!("fill: aside: {done} of {tried} drawn; ms {:.0} middle, {:.0} most", slow[slow.len() / 2], slow[slow.len() - 1]);
    if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
        std::fs::write(PathBuf::from(out).join("aside.kicad_pcb"), doc.text().unwrap()).unwrap();
    }
}

/// Tracks drawn again by hand in "Shove", to 0.1 or 0.2 mm beside where they ended: whatever is shown
/// as clear can be laid.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn what_shove_shows_can_be_laid() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let whole = sexpr::parse(&doc.text().unwrap()).unwrap();
    let (mut tried, mut pushing, mut around, mut none, mut slow) = (0, 0, 0, 0, vec![]);
    for n in whole.all("segment") {
        if tried == 60 {
            break;
        }
        let (a, b) = (n.xy("start").unwrap(), n.xy("end").unwrap());
        let long = away(a, b);
        if long < 3. {
            continue;
        }
        let Ok(id) = doc.find(&n.get("uuid").unwrap().arg(0)) else { continue };
        let (net, layer, width) = (net_of(&whole, n), n.get("layer").unwrap().arg(0), n.get("width").unwrap().num(0).unwrap());
        let over = [0.1, 0.2, -0.1, -0.2][tried % 4];
        let on = [(b[0] - a[0]) / long, (b[1] - a[1]) / long];
        let to = [a[0] + on[0] * (long - 0.6) - on[1] * over, a[1] + on[1] * (long - 0.6) + on[0] * over].map(|v| (v * 1e4).round() / 1e4);
        let Ok(s) = doc.route_start(a, &layer, 0.01) else { continue };
        if s.net != net || s.layer != layer {
            continue;
        }
        doc.apply(&Edit::Delete { ids: vec![id] }).unwrap();
        let sizes = [width, s.via_size.unwrap_or(0.6), s.via_drill.unwrap_or(0.3)];
        let free = doc.route_lead(&net, &layer, sizes, a, to, to, true, Way::Free, 0.).unwrap();
        if free.clear {
            doc.undo().unwrap();
            continue;
        }
        tried += 1;
        let began = Instant::now();
        // With the old track gone a click there takes what else is near, on a grid of 0.5 mm through the other end.
        let grid = [0, 1].map(|k| to[k] + ((a[k] - to[k]) / 0.5).round() * 0.5);
        let from = doc.route_start_on(a, Some(grid), &layer, 0.5).ok().filter(|s| s.net == net).map_or(a, |s| s.at);
        let lead = doc.route_lead(&net, &layer, sizes, from, to, to, true, Way::Shove, 0.).unwrap();
        slow.push(began.elapsed().as_secs_f64() * 1e3);
        let case = |doc: &mut Document, name: &str| {
            if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
                std::fs::write(PathBuf::from(out).join(format!("{tried}_{name}.kicad_pcb")), doc.text().unwrap()).unwrap();
            }
        };
        case(&mut doc, "before");
        println!("job: {}", serde_json::json!([net, layer, a, to, tried]));
        if !lead.clear {
            none += 1;
            println!("note: {net} {layer} {over} {a:?} {to:?}: no way");
            doc.undo().unwrap();
            continue;
        }
        if lead.pushed.is_empty() { around += 1 } else { pushing += 1 }
        let points = std::iter::once(from).chain(lead.points.iter().copied()).collect();
        let legs = vec![Leg { layer: layer.clone(), points, arcs: vec![], width: None }];
        doc.apply(&Edit::Route { legs, vias: vec![], spans: vec![], width, via_size: sizes[1], via_drill: sizes[2], keep_loops: true, shove: true }).unwrap();
        case(&mut doc, "after");
        // Each on the board as it was.
        doc.undo().unwrap();
        doc.undo().unwrap();
    }
    assert!(tried > 0, "no track here that has to push");
    slow.sort_by(f64::total_cmp);
    println!("fill: by hand: {pushing} pushed, {around} went around, {none} not drawn; ms {:.0} middle, {:.0} most", slow[slow.len() / 2], slow[slow.len() - 1]);
}

#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn route_loop_switch_preserves_the_original_track_when_off() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let before = doc.text().unwrap();
    let whole = crate::editors::sexpr::parse(&before).unwrap();
    let point = |n: &Sexpr, k: &str| n.get(k).map(|p| [p.num(0).unwrap(), p.num(1).unwrap()]).unwrap();
    for n in whole.all("segment").take(100) {
        let id = n.get("uuid").unwrap().arg(0);
        let (a, b) = (point(n, "start"), point(n, "end"));
        let layer = n.get("layer").unwrap().arg(0);
        let Ok(start) = doc.route_start(a, &layer, 0.01) else { continue };
        if start.layer != layer || start.net != net_of(&whole, n) {
            continue;
        }
        let edit = |keep_loops| Edit::Route {
            legs: vec![Leg { layer: layer.clone(), points: vec![a, b], arcs: vec![], width: None }],
            vias: vec![],
            spans: vec![],
            width: n.get("width").unwrap().num(0).unwrap(),
            via_size: start.via_size.unwrap_or(0.6),
            via_drill: start.via_drill.unwrap_or(0.3),
            shove: false,
            keep_loops,
        };
        if doc.apply(&edit(false)).is_err() {
            continue;
        }
        let removed = doc.find(&id).is_err();
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == before);
        if !removed {
            continue;
        }
        doc.apply(&edit(true)).unwrap();
        assert!(doc.find(&id).is_ok());
        assert!(doc.text().unwrap() != before);
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == before);
        return;
    }
    panic!("no replaceable track found");
}

#[test]
fn tracks_are_joined_where_the_grid_crosses_them() {
    // Along the grid, at 45 degrees, and at an angle of its own.
    assert_eq!(super::crossing([24., 14.], [20., 14.], [28., 14.]), Some([24., 14.]));
    assert_eq!(super::crossing([24., 14.], [20., 14.02], [28., 14.02]), Some([24., 14.02]));
    let p = super::crossing([24., 14.], [20., 10.1], [28., 18.1]).unwrap();
    assert!(super::away(p, [23.95, 14.05]) < 1e-9, "{p:?}");
    let p = super::crossing([24., 14.], [20., 13.], [28., 15.1]).unwrap();
    assert!((p[1] - (13. + (p[0] - 20.) * 2.1 / 8.)).abs() < 1e-9 && super::away(p, [24., 14.]) < 0.06, "{p:?}");
    // Beyond its ends there is nothing.
    assert_eq!(super::crossing([40., 14.], [20., 14.], [28., 14.]), None);
}

/// The mouse a little off the grid, on the middle of a track: the route runs straight there and ends on the grid.
#[test]
#[ignore = "requires the real Blood library"]
fn a_route_joins_a_track_on_the_grid() {
    let path = std::env::temp_dir().join(format!("grid-{}.kicad_pcb", std::process::id()));
    std::fs::write(&path, r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (segment (start 20 14) (end 28 14) (width 0.2) (layer "F.Cu") (net "A") (uuid "22222222-2222-4222-8222-222222222201")) (segment (start 24 10) (end 22 8) (width 0.2) (layer "F.Cu") (net "A") (uuid "22222222-2222-4222-8222-222222222202")))"#).unwrap();
    let mut doc = Document::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let lead = doc.route_lead("A", "F.Cu", [0.2, 0.6, 0.3], [24., 10.], [24., 14.], [24.0024, 14.03], true, Way::Walk, 0.2).unwrap();
    assert_eq!((lead.points, lead.joined), (vec![[24., 14.]], true));
    assert_eq!(doc.route_start_on([24.0024, 13.98], Some([24., 14.]), "F.Cu", 0.2).unwrap().at, [24., 14.]);
    // An end of a track goes before the grid.
    assert_eq!(doc.route_start_on([27.95, 14.], Some([27.5, 14.]), "F.Cu", 0.2).unwrap().at, [28., 14.]);
}

/// A quarter turn of 2 mm with foreign round copper right outside or inside of it, 0.2 mm being asked for.
#[test]
#[ignore = "requires the real Blood library"]
fn a_round_corner_keeps_its_distance_and_is_written_as_an_arc() {
    use crate::editors::track_corners::{Bend, Corners};
    // With both sides as long as each other this goes across first.
    let bend = Bend { straight: false, corners: Corners::Round90 };
    let file = std::env::temp_dir().join(format!("round-{}.kicad_pcb", std::process::id()));
    // The other way round it goes down instead of up.
    for down in [1., -1.] {
        let open = |far: f64, deg: f64| {
            // The centre is at 20, 20 +- 2; the arc ends at 22.
            let (a, c) = (deg.to_radians(), [20., 20. + 2. * down]);
            let pad = [c[0] + far * a.cos(), c[1] - down * far * a.sin()];
            std::fs::write(&file, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (segment (start 15 20) (end 20 20) (width 0.2) (layer "F.Cu") (net "A") (uuid "22222222-2222-4222-8222-222222222201")) (via (at {} {}) (size 0.5) (drill 0.3) (layers "F.Cu" "B.Cu") (net "B") (uuid "22222222-2222-4222-8222-222222222202")))"#, pad[0], pad[1])).unwrap();
            Document::open(&file).unwrap()
        };
        let to = [22., 20. + 2. * down];
        for deg in [39.375, 45., 50.] {
            for (far, fits) in [(2.545, false), (2.553, true), (1.455, false), (1.447, true)] {
                let mut doc = open(far, deg);
                doc.route_start([20., 20.], "F.Cu", 0.01).unwrap();
                let lead = doc.route_lead("A", "F.Cu", [0.2, 0.6, 0.3], [20., 20.], to, to, bend, Way::Free, 0.01).unwrap();
                // It turns the other way when that is what fits.
                let first = lead.arcs.first().is_some_and(|a| (a[1][1] - 20.).abs() < 1.);
                assert_eq!(lead.clear && first, fits, "{far} {deg} {down} {lead:?}");
            }
        }
        let mut doc = open(3., 45.);
        doc.route_start([20., 20.], "F.Cu", 0.01).unwrap();
        let mut leg = Leg::new("F.Cu", vec![[20., 20.]]);
        leg.follow(doc.route_lead("A", "F.Cu", [0.2, 0.6, 0.3], [20., 20.], to, to, bend, Way::Shove, 0.01).unwrap());
        let made = doc.apply(&Edit::Route { legs: vec![leg], vias: vec![], spans: vec![], width: 0.2, via_size: 0.6, via_drill: 0.3, shove: true, keep_loops: false }).unwrap();
        assert_eq!(made.len(), 1);
        let arc = doc.filed(made[0]).unwrap();
        assert_eq!(arc.key, "arc");
        let text = doc.text().unwrap();
        assert!(text.contains("(arc") && !text.contains("(width 0.2006"), "{text}");
        doc.undo().unwrap();
        assert!(!doc.text().unwrap().contains("(arc"));
    }
    std::fs::remove_file(&file).unwrap();
}

/// Boards from before KiCad 10 number their nets, and the engine answers with names.
#[test]
#[ignore = "requires the real Blood library"]
fn a_track_pushes_a_via_where_nets_are_numbered() {
    let board = r#"(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0") (general (thickness 1.6)) (paper "A4")
        (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (net 0 "") (net 1 "SIG") (net 2 "GND")
        (gr_rect (start 0 0) (end 60 40) (stroke (width 0.05) (type default)) (fill no) (layer "Edge.Cuts") (uuid "33333333-3333-4333-8333-333333333333"))
        (segment (start 5 10) (end 55 10) (width 0.2) (layer "F.Cu") (net 1) (uuid "22222222-2222-4222-8222-222222222201"))
        (via (at 30 11) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 2) (uuid "22222222-2222-4222-8222-222222222202"))
        (segment (start 30 11) (end 30 30) (width 0.2) (layer "B.Cu") (net 2) (uuid "22222222-2222-4222-8222-222222222203")))"#;
    let path = std::env::temp_dir().join(format!("numbered-{}.kicad_pcb", std::process::id()));
    std::fs::write(&path, board).unwrap();
    let mut doc = Document::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let was = doc.text().unwrap();
    let ids = vec![doc.find("22222222-2222-4222-8222-222222222201").unwrap()];
    doc.apply(&Edit::DragTrack { ids, from: [30., 10.], to: [30., 10.6], way: Way::Shove, free: false, alone: false, trail: vec![] }).unwrap();
    let tree = sexpr::parse(&doc.text().unwrap()).unwrap();
    let via = tree.get("via").unwrap();
    let at = via.xy("at").unwrap();
    assert!(away(at, [30., 11.]) > 0.1, "{at:?}");
    assert_eq!((via.get("net").unwrap().arg(0), via.get("uuid").unwrap().arg(0)), ("2".into(), "22222222-2222-4222-8222-222222222202".into()));
    let ground: Vec<_> = tree.all("segment").filter(|n| n.get("net").unwrap().arg(0) == "2").collect();
    assert!(ground.iter().any(|n| [n.xy("start"), n.xy("end")].contains(&Some(at))), "its track comes along");
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == was, "one step takes it back");
}

/// KiCad 11 (0d3d45d68d5): what starts on a track has the solder mask open as that has, what starts on a pad or via not.
#[test]
#[ignore = "requires the real Blood library"]
fn a_route_takes_the_mask_of_the_track_it_starts_on() {
    let path = std::env::temp_dir().join(format!("mask-{}.kicad_pcb", std::process::id()));
    std::fs::write(&path, r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
        (segment (start 10 10) (end 20 10) (width 0.2) (layers "F.Cu" "F.Mask") (solder_mask_margin 0.07) (net "A") (uuid "22222222-2222-4222-8222-222222222201"))
        (segment (start 10 20) (end 20 20) (width 0.2) (layer "F.Cu") (net "B") (uuid "22222222-2222-4222-8222-222222222202"))
        (segment (start 10 30) (end 20 30) (width 0.2) (layers "F.Cu" "F.Mask") (net "C") (uuid "22222222-2222-4222-8222-222222222203"))
        (via (at 20 30) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "C") (uuid "22222222-2222-4222-8222-222222222204")))"#).unwrap();
    let mut doc = Document::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let leg = |layer: &str, points: Vec<XY>| Leg { layer: layer.into(), points, arcs: vec![], width: None };
    for (shove, y, bare) in [(false, 10., [Some(Some(0.07)), None, Some(Some(0.07))]), (true, 10., [Some(Some(0.07)), None, Some(Some(0.07))]), (false, 20., [None; 3]), (false, 30., [None; 3])] {
        let was = sexpr::parse(&doc.text().unwrap()).unwrap();
        let old: Vec<String> = was.all("segment").map(|n| n.get("uuid").unwrap().arg(0)).collect();
        let legs = vec![leg("F.Cu", vec![[20., y], [25., y]]), leg("In1.Cu", vec![[25., y], [30., y]]), leg("B.Cu", vec![[30., y], [35., y]])];
        doc.apply(&Edit::Route { legs, vias: vec![[25., y], [30., y]], spans: vec![], width: 0.2, via_size: 0.6, via_drill: 0.3, keep_loops: false, shove }).unwrap();
        let now = sexpr::parse(&doc.text().unwrap()).unwrap();
        for (layer, bare) in ["F.Cu", "In1.Cu", "B.Cu"].into_iter().zip(bare) {
            let made: Vec<_> = now.all("segment").filter(|n| !old.contains(&n.get("uuid").unwrap().arg(0)) && exposed::copper(n).as_deref() == Some(layer)).collect();
            assert!(!made.is_empty(), "{y} {layer}");
            for n in made {
                assert_eq!(exposed::is_open(n).then(|| exposed::margin(n)), bare, "{y} {layer} shove {shove}");
            }
        }
        doc.undo().unwrap();
    }
}

/// A pushed via gets a short track from where it was, and the one that this goes on from stays.
#[test]
#[ignore = "requires the real Blood library"]
fn a_new_piece_takes_after_the_track_it_goes_on_from() {
    let id = |n: u32| format!("22222222-2222-4222-8222-2222222222{n:02}");
    let open = |layer: &str| format!(r#"(layers "{layer}.Cu" "{layer}.Mask") (solder_mask_margin -0.05)"#);
    let line = |n: u32, net: &str, a: XY, b: XY, on: &str| format!(r#"(segment (start {} {}) (end {} {}) (width 0.15) {on} (net "{net}") (uuid "{}"))"#, a[0], a[1], b[0], b[1], id(n));
    let shut = r#"(layer "F.Cu")"#;
    // Two vias of one net, tied together, and a slanted track on the back to one of them. A second
    // such track is nearer to where the via goes, but has nothing to do with it.
    let hole = |n: u32, x: f64, y: f64| format!(r#"(via (at {x} {y}) (size 0.5) (drill 0.3) (layers "F.Cu" "B.Cu") (net "B") (uuid "{}"))"#, id(n));
    let via = [hole(1, 13.7, 16.68), hole(2, 13.67, 15.5), line(3, "B", [13.7, 16.68], [13.7, 15.53], shut), line(4, "B", [13.7, 15.53], [13.67, 15.5], shut),
        line(5, "B", [15.51501, 18.49501], [13.7, 16.68], &open("B")), line(6, "B", [13.5, 16.6], [13.7, 16.6], r#"(layer "B.Cu")"#), line(7, "C", [14.24, 15.2], [14.24, 25.4], shut)].concat();
    let path = std::env::temp_dir().join(format!("after-{}.kicad_pcb", std::process::id()));
    std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
        (gr_rect (start 0 0) (end 60 40) (stroke (width 0.05) (type default)) (fill no) (layer "Edge.Cuts") (uuid "33333333-3333-4333-8333-333333333333"))
        (segment (start 14.59 15.1) (end 14.59 15.15) (width 0.15) (layer "F.Cu") (net "A") (uuid "{}")) {via})"#, id(9))).unwrap();
    let project = path.with_extension("kicad_pro");
    std::fs::write(&project, r#"{"board":{"design_settings":{"rules":{"min_clearance":0.1}}},"net_settings":{"classes":[{"name":"Default","clearance":0.15,"track_width":0.15,"via_diameter":0.5,"via_drill":0.3}]},"meta":{"version":3}}"#).unwrap();
    let mut doc = Document::open(&path).unwrap();
    let was = sexpr::parse(&doc.text().unwrap()).unwrap();
    let known: Vec<String> = was.items().iter().filter_map(|n| n.get("uuid")).map(|u| u.arg(0)).collect();
    assert_eq!(doc.route_start([14.59, 15.15], "F.Cu", 0.01).unwrap().net, "A");
    let legs = vec![Leg { layer: "F.Cu".into(), points: vec![[14.59, 15.15], [14.39, 15.75], [14.39, 24.]], arcs: vec![], width: None }];
    doc.apply(&Edit::Route { legs, vias: vec![], spans: vec![], width: 0.15, via_size: 0.6, via_drill: 0.3, keep_loops: false, shove: true }).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_file(&project).unwrap();
    let now = sexpr::parse(&doc.text().unwrap()).unwrap();
    let fresh: Vec<_> = now.all("segment").filter(|n| n.get("net").unwrap().arg(0) == "B" && exposed::copper(n).as_deref() == Some("B.Cu") && !known.contains(&n.get("uuid").unwrap().arg(0))).collect();
    assert_eq!(fresh.len(), 1);
    for n in fresh {
        assert!(exposed::is_open(n) && exposed::margin(n) == Some(-0.05), "{}", n.compact());
    }
}

/// Rules that want other sizes on each layer, as on NVIDIA's Jetson boards. Written for KiCad's own
/// rules check to judge.
#[test]
#[ignore = "requires the real Blood library; KICAD_TEST_OUT is a folder for the board"]
fn a_route_takes_the_sizes_of_each_layer() {
    let path = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap()).join("layer-sizes.kicad_pcb");
    std::fs::write(&path, r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
(gr_rect (start 0 0) (end 60 60) (stroke (width 0.1) (type default)) (fill no) (layer "Edge.Cuts") (uuid "40000000-0000-4000-8000-000000000099"))
(segment (start 5 30) (end 8 30) (width 0.17) (layer "F.Cu") (net "D+") (uuid "40000000-0000-4000-8000-000000000001"))
(segment (start 5 30.8) (end 8 30.8) (width 0.17) (layer "F.Cu") (net "D-") (uuid "40000000-0000-4000-8000-000000000002"))
(segment (start 5 10) (end 8 10) (width 0.3) (layer "F.Cu") (net "A") (uuid "40000000-0000-4000-8000-000000000003")))"#).unwrap();
    std::fs::write(path.with_extension("kicad_pro"), r#"{"board":{"design_settings":{"rules":{"min_track_width":0.1,"min_clearance":0.1}}},"net_settings":{"classes":[{"name":"Default","clearance":0.1,"track_width":0.3,"via_diameter":0.6,"via_drill":0.3,"diff_pair_width":5.0,"diff_pair_gap":5.0}]},"meta":{"version":3}}"#).unwrap();
    std::fs::write(path.with_extension("kicad_dru"), r#"(version 1)
(rule "inner" (layer inner) (condition "A.NetName == 'D*'") (constraint track_width (min 0.12mm) (opt 0.125mm) (max 0.13mm)) (constraint diff_pair_gap (opt 0.1mm)))
(rule "outer" (layer outer) (condition "A.NetName == 'D*'") (constraint track_width (min 0.16mm) (opt 0.17mm) (max 0.18mm)) (constraint diff_pair_gap (opt 0.18mm)))"#).unwrap();
    let mut doc = Document::open(&path).unwrap();
    let single = doc.route_start([8., 10.], "F.Cu", 0.05).unwrap();
    assert_eq!((single.width, single.via_size, single.via_drill), (Some(0.3), Some(0.6), Some(0.3)));
    let s = doc.pair_start([8., 30.], "F.Cu", 0.05).unwrap();
    assert_eq!((s.width, s.gap), (Some(0.17), Some(0.18)));
    let on = |doc: &mut Document, layer: &str| doc.sizes_on("D+", Some("D-"), layer, [20., 30.]).unwrap().map(|r| (r.pair_width, r.pair_gap));
    assert_eq!(on(&mut doc, "In1.Cu"), Some((Some(0.125), Some(0.1))));
    assert_eq!(on(&mut doc, "B.Cu"), Some((Some(0.17), Some(0.18))));
    // And the limits of the layer, for sizes that the person chose.
    let r = doc.sizes_on("D+", Some("D-"), "In1.Cu", [20., 30.]).unwrap().unwrap();
    assert_eq!((r.width_within, r.gap_within.map(|g| g[0])), (Some([0.12, 0.13]), Some(0.1)));
    let one = doc.sizes_on("A", None, "In1.Cu", [20., 10.]).unwrap().unwrap();
    assert!(one.width_within.is_some_and(|[least, most]| least == 0.1 && most > 1e9) && one.gap_within.is_none(), "{one:?}");
    // Each layer's run is written as wide as it was drawn.
    let before = doc.text().unwrap();
    let leg = |layer: &str, y: f64, a: f64, b: f64, width: Option<f64>| Leg { layer: layer.into(), points: vec![[a, y], [b, y]], arcs: vec![], width };
    let half = |y: f64| Half { legs: vec![leg("F.Cu", y, 8., 20., Some(0.17)), leg("In1.Cu", y, 20., 30., None)], vias: vec![[20., y]], spans: vec![] };
    doc.apply(&Edit::RoutePair { halves: [half(30.), half(30.8)], width: 0.125, via_size: 0.6, via_drill: 0.3, keep_loops: false, shove: false }).unwrap();
    let tree = sexpr::parse(&doc.text().unwrap()).unwrap();
    let mut widths: Vec<(String, i64)> = tree.all("segment").filter(|n| n.get("net").unwrap().arg(0).starts_with('D')).map(|n| (n.get("layer").unwrap().arg(0), (n.get("width").unwrap().num(0).unwrap() * 1e6).round() as i64)).collect();
    widths.sort();
    widths.dedup();
    assert_eq!(widths, [("F.Cu".to_owned(), 170_000), ("In1.Cu".to_owned(), 125_000)]);
    std::fs::write(path.with_file_name("layer-sizes-drawn.kicad_pcb"), doc.text().unwrap()).unwrap();
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == before);
}

/// KiCad 11 asks for the size of a via by its kind, and has a clearance rule hold between the two vias of a pair.
#[test]
#[ignore = "requires the real Blood library; KICAD_TEST_OUT is a folder for the board"]
fn new_vias_keep_to_the_rules_of_their_kind() {
    let path = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap()).join("via-kinds.kicad_pcb");
    std::fs::write(&path, r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
(gr_rect (start 0 0) (end 60 60) (stroke (width 0.1) (type default)) (fill no) (layer "Edge.Cuts") (uuid "40000000-0000-4000-8000-000000000099"))
(segment (start 5 30) (end 8 30) (width 0.2) (layer "F.Cu") (net "D+") (uuid "40000000-0000-4000-8000-000000000001"))
(segment (start 5 30.4) (end 8 30.4) (width 0.2) (layer "F.Cu") (net "D-") (uuid "40000000-0000-4000-8000-000000000002")))"#).unwrap();
    std::fs::write(path.with_extension("kicad_pro"), r#"{"board":{"design_settings":{"rules":{"min_track_width":0.1,"min_clearance":0.1}}},"net_settings":{"classes":[{"name":"Default","clearance":0.1,"track_width":0.2,"via_diameter":0.6,"via_drill":0.3,"microvia_diameter":0.3,"microvia_drill":0.1,"diff_pair_width":0.2,"diff_pair_gap":0.2}]},"meta":{"version":3}}"#).unwrap();
    let mut far_apart = vec![];
    for rule in ["", r#"(rule "vias" (condition "A.Type == 'Via' && B.Type == 'Via' && AB.isCoupledDiffPair()") (constraint clearance (min 0.7mm)))"#] {
        let micro = r#"(rule "micro" (condition "A.isMicroVia()") (constraint via_diameter (opt 0.35mm)) (constraint hole_size (opt 0.12mm)))"#;
        std::fs::write(path.with_extension("kicad_dru"), format!("(version 1)\n{micro}\n{rule}")).unwrap();
        let mut doc = Document::open(&path).unwrap();
        let s = doc.pair_start([8., 30.], "F.Cu", 0.05).unwrap();
        let span = |b: &str, micro, size, drill| Span { ends: ["F.Cu".into(), b.into()], micro, size, drill, stack: None };
        assert_eq!(doc.via_sizes("D+", "F.Cu", [20., 30.], &span("In1.Cu", true, 0.3, 0.1)).unwrap(), Some([0.35, 0.12]));
        assert_eq!(doc.via_sizes("D+", "F.Cu", [20., 30.], &span("In1.Cu", false, 0.6, 0.3)).unwrap(), Some([0.6, 0.3]));
        let sizes = PairSizes { width: 0.2, gap: 0.2, via: 0.6, drill: 0.3 };
        let lead = doc.pair_lead(&s.nets, &PairLeg::new(s.layer.clone(), s.at), sizes, [25., 30.2], [25., 30.2], true, Way::Walk, 0.05, Some(&span("B.Cu", false, 0.6, 0.3))).unwrap();
        assert!(lead.clear);
        let [a, b] = lead.end.unwrap();
        far_apart.push((a[0] - b[0]).hypot(a[1] - b[1]));
    }
    assert!((far_apart[0] - 0.8).abs() < 2e-6 && (far_apart[1] - 1.3).abs() < 2e-6, "{far_apart:?}");
}

#[test]
fn a_click_takes_what_kicads_takes() {
    let seg = |a: XY, b: XY, width: f64, layer: &str, net: &str, id: u32| {
        format!("(segment (start {} {}) (end {} {}) (width {width}) (layer \"{layer}\") (net \"{net}\") (uuid \"00000000-0000-0000-0000-{id:012}\"))", a[0], a[1], b[0], b[1])
    };
    let via = |x: f64, y: f64, net: &str, id: u32| format!("(via (at {x} {y}) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (net \"{net}\") (uuid \"00000000-0000-0000-0000-{id:012}\"))");
    let body = [
        seg([10., 10.], [20., 10.], 0.2, "F.Cu", "A", 1),
        via(14., 10.7, "B", 2),
        // Two widths meet, which is a via to the router.
        seg([10., 20.], [15., 20.], 0.2, "F.Cu", "A", 3),
        seg([15., 20.], [20., 20.], 0.4, "F.Cu", "A", 4),
        seg([10., 30.], [20., 30.], 0.2, "F.Cu", "A", 5),
        seg([10., 30.3], [20., 30.3], 0.2, "B.Cu", "B", 6),
        seg([10., 50.], [20., 50.], 0.2, "F.Cu", "D", 9),
        seg([10., 50.3], [20., 50.3], 0.2, "B.Cu", "D", 10),
        seg([10., 60.], [20., 60.], 0.2, "F.Cu", "D", 11),
        seg([10., 60.1], [20., 60.1], 0.2, "B.Cu", "D", 12),
        // From StickHub: KiCad starts on the via for a click on the end of the arc, 0.4 mm away.
        via(145.52, 98.24, "C", 7),
        "(arc (start 145.587863 98.172137) (mid 145.674572 98.042368) (end 145.705021 97.889294) (width 0.15) (layer \"F.Cu\") (net \"C\") (uuid \"00000000-0000-0000-0000-000000000008\"))".to_owned(),
    ]
    .join("\n");
    let dir = std::env::temp_dir().join(format!("kicad-blood-click-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("click.kicad_pcb");
    std::fs::write(&path, format!("(kicad_pcb (version 20260206) (generator \"t\") (general (thickness 1.6)) (paper \"A4\") (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal) (25 \"Edge.Cuts\" user)) (setup)\n{body}\n)")).unwrap();
    let mut doc = Document::open(&path).unwrap();
    let mut at = |raw: XY, grid: XY, layer: &str| doc.route_start_on(raw, Some(grid), layer, 0.5).ok().map(|s| (s.net, s.at));
    let took = |net: &str, p: XY| Some((net.to_owned(), p));
    // Right on the track, though the via is within the step; and near both, the via, though the track is nearer.
    assert_eq!(at([13.9, 10.05], [14., 10.], "F.Cu"), took("A", [14., 10.]));
    assert_eq!(at([13.9, 10.25], [14., 10.5], "F.Cu"), took("B", [14., 10.7]));
    // On the end of a track that, else the line of the grid.
    assert_eq!(at([10.05, 10.05], [10., 10.], "F.Cu"), took("A", [10., 10.]));
    assert_eq!(at([17.2, 10.], [17., 10.], "F.Cu"), took("A", [17., 10.]));
    // On the change of width; near it that is no via and the track is taken.
    assert_eq!(at([15.15, 20.1], [15., 20.], "F.Cu"), took("A", [15., 20.]));
    assert_eq!(at([15.6, 20.4], [15.5, 20.5], "F.Cu"), took("A", [15.5, 20.]));
    // Of two as near it is the one on the layer in hand.
    assert_eq!(at([13.9, 30.15], [14., 30.], "F.Cu").unwrap().0, "A");
    assert_eq!(at([13.9, 30.15], [14., 30.], "B.Cu").unwrap().0, "B");
    // Out of nowhere it has no net.
    assert_eq!(at([13.9, 12.], [14., 12.], "F.Cu"), took("", [14., 12.]));
    // The round cap at the end of an arc is not the arc to KiCad, but its body is.
    assert_eq!(at([145.705021, 97.889294], [145.505, 97.6603], "F.Cu"), took("C", [145.52, 98.24]));
    assert_eq!(at([145.7046, 97.9], [145.505, 97.6603], "F.Cu"), took("C", [145.705021, 97.889294]));
    // The end of a track keeps to its layer, and to the grid where only copper of another is right under the pointer,
    // though its own is near. A via there takes what is right under the pointer on any, and of two
    // that are, the one on the layer in hand.
    // Where the other layer is hidden, what is near on this one is taken. Where it is dimmed, neither is.
    let (other, own, grid) = ([15., 50.3], [15., 50.], [15., 50.5]);
    for (to_via, hidden, dimmed, to) in [
        (false, vec![], false, grid),
        (true, vec![], false, other),
        (false, vec![2], false, own),
        (true, vec![2], false, own),
        (false, vec![], true, grid),
        (true, vec![], true, grid),
    ] {
        let reach = Joining { step: 0.5, to_via, hidden, dimmed, ..Joining::default() };
        let mut end = |raw: XY, grid: XY| doc.route_lead("D", "F.Cu", [0.2, 0.6, 0.3], [5., 55.], grid, raw, true, Way::Free, reach.clone()).unwrap().points.last().copied();
        assert_eq!(end([15.1, 50.3], grid), Some(to), "via {to_via}, dimmed {dimmed}");
        assert_eq!(end([15.1, 60.05], [15., 60.]), Some([15., 60.]));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// KiCad's orthogonal pad entry, from one pad to another, in every router mode and with all four sorts of corners.
#[test]
#[ignore = "requires the real Blood library"]
fn tracks_leave_and_enter_pads_straight() {
    use crate::editors::track_corners::{Bend, Corners};
    let file = std::env::temp_dir().join(format!("square-pads-{}.kicad_pcb", std::process::id()));
    let pad = |n: u8, at: &str| format!(r#"(footprint "L:P" (layer "F.Cu") (uuid "33333333-3333-4333-8333-33333333330{n}") (at {at}) (pad "1" smd rect (at 0 0) (size 2 1) (layers "F.Cu") (net "A") (uuid "33333333-3333-4333-8333-33333333331{n}")))"#);
    let wall = r#"(segment (start 24 9) (end 24 12.5) (width 0.2) (layer "F.Cu") (net "B") (uuid "33333333-3333-4333-8333-333333333320"))"#;
    std::fs::write(&file, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {}{}{wall})"#, pad(1, "20 10"), pad(2, "30 16"))).unwrap();
    let (from, to) = ([20., 10.], [30., 16.]);
    let step = |line: &[XY]| [line[1][0] - line[0][0], line[1][1] - line[0][1]];
    // Along the pad for 1.2 mm at least, or across it for 0.7 mm.
    let straight = |d: [f64; 2]| (d[1].abs() < 1e-6 && d[0].abs() > 1.2 - 1e-5) || (d[0].abs() < 1e-6 && d[1].abs() > 0.7 - 1e-5);
    let (mut changed, mut straight_in) = (0, 0);
    for way in [Way::Free, Way::Walk, Way::Shove] {
        for corners in [Corners::Sharp45, Corners::Round45, Corners::Sharp90, Corners::Round90] {
            for ahead in [true, false] {
                let bend = Bend { straight: ahead, corners };
                let mut doc = Document::open(&file).unwrap();
                let reach = |square_pads, at_start| Joining { step: 0.2, square_pads, at_start, ..Joining::default() };
                let run = |lead: &Lead, from: XY| -> Vec<XY> { std::iter::once(from).chain(lead.points.iter().copied()).collect() };
                let said = format!("{way:?} {corners:?} {ahead}");
                let plain = doc.route_lead("A", "F.Cu", [0.2, 0.6, 0.3], from, to, to, bend, way, reach(false, true)).unwrap();
                let lead = doc.route_lead("A", "F.Cu", [0.2, 0.6, 0.3], from, to, to, bend, way, reach(true, true)).unwrap();
                let mut line = run(&lead, from);
                assert!(lead.joined && line.last() == Some(&to), "{said}: {line:?}");
                // As in KiCad a bend that begins or ends right in the pad stays: nothing is joined inside an arc.
                let bent_out = lead.arcs.iter().any(|arc| arc[0] == from);
                assert!(bent_out || straight(step(&line)), "{said}: leaves by {line:?}");
                assert!(way == Way::Free || lead.clear, "{said}");
                for arc in &lead.arcs {
                    assert!(line.windows(2).any(|w| w == [arc[0], arc[2]]), "{said}: {arc:?} is not in {line:?}");
                }
                line.reverse();
                let bent_in = lead.arcs.iter().any(|arc| arc[2] == to);
                assert!(!(bent_in || bent_out) || matches!(corners, Corners::Round45 | Corners::Round90), "{said}: {line:?}");
                assert!(bent_in || straight(step(&line)), "{said}: enters by {line:?}");
                straight_in += usize::from(!bent_in && !bent_out);
                changed += usize::from(lead.points != plain.points);
                // Going on from a corner there is nothing to leave, and a via at the end enters nothing.
                let on = doc.route_lead("A", "F.Cu", [0.2, 0.6, 0.3], from, to, to, bend, way, Joining { to_via: true, ..reach(true, false) }).unwrap();
                let was = doc.route_lead("A", "F.Cu", [0.2, 0.6, 0.3], from, to, to, bend, way, Joining { to_via: true, ..reach(false, false) }).unwrap();
                assert_eq!(on.points, was.points, "{said}");
                // What is shown can be laid.
                if way != Way::Free {
                    let mut leg = Leg::new("F.Cu", vec![from]);
                    leg.follow(lead);
                    doc.apply(&Edit::Route { legs: vec![leg], vias: vec![], spans: vec![], width: 0.2, via_size: 0.6, via_drill: 0.3, keep_loops: false, shove: way == Way::Shove }).unwrap_or_else(|e| panic!("{said}: {e}"));
                }
            }
        }
    }
    std::fs::remove_file(&file).unwrap();
    assert!(changed > 6, "{changed}");
    assert!(straight_in >= 12, "{straight_in}");
}
