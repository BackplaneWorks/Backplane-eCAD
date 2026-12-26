//! Routes drawn on real boards. Each test writes a board for KiCad's own rules check to judge.
use super::*;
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
    let (mut tried, mut clear, mut pushed, mut slow) = (0, 0, 0, vec![]);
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
            assert!(lead.joined);
            clear += 1;
            pushed += usize::from(!lead.pushed.is_empty());
            let mut points = vec![s.at];
            points.extend(lead.points);
            let leg = Leg { layer: "F.Cu".into(), points, arcs: vec![] };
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
    println!("fill: {name}: {clear} of {tried} clear, {pushed} pushing; first ms {:.1?}, again ms {:.1?}", mid(cold), mid(warm));
    if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
        std::fs::write(PathBuf::from(out).join(format!("{name}.kicad_pcb")), doc.text().unwrap()).unwrap();
    }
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

/// Tracks drawn again a little nearer to their neighbours, which then have to give way.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn neighbours_give_way() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let whole = crate::editors::sexpr::parse(&doc.text().unwrap()).unwrap();
    let place = |n: &Sexpr, k: &str| n.get(k).map(|p| [p.num(0).unwrap(), p.num(1).unwrap()]).unwrap();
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
        let net = n.get("net").unwrap().arg(0);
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
        let legs = vec![Leg { layer: layer.clone(), points: vec![a, p, q, b], arcs: vec![] }];
        let began = Instant::now();
        let drawn = doc.apply(&Edit::Route { legs, vias: vec![], spans: vec![], width, via_size: sizes[1], via_drill: sizes[2], keep_loops: false, shove: true });
        slow.push(began.elapsed().as_secs_f64() * 1e3);
        match drawn {
            Ok(_) => done += 1,
            Err(e) => {
                println!("note: {net} {layer} {over} {a:?} {b:?}: {e}");
                doc.undo().unwrap();
            }
        }
    }
    slow.sort_by(f64::total_cmp);
    println!("fill: aside: {done} of {tried} drawn; ms {:.0} middle, {:.0} most", slow[slow.len() / 2], slow[slow.len() - 1]);
    if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
        std::fs::write(PathBuf::from(out).join("aside.kicad_pcb"), doc.text().unwrap()).unwrap();
    }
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
        if start.layer != layer || start.net != n.get("net").unwrap().arg(0) {
            continue;
        }
        let edit = |keep_loops| Edit::Route {
            legs: vec![Leg { layer: layer.clone(), points: vec![a, b], arcs: vec![] }],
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
                let first = lead.arc.is_some_and(|a| (a[1][1] - 20.).abs() < 1.);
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
