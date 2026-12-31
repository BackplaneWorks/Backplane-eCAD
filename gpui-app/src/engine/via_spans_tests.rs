use super::*;
use crate::editors::tools::{Edit, Leg, Way};
use crate::engine::Document;
use std::path::PathBuf;

/// On KICAD_TEST_BOARD, with inner layers: from vias and plated pads a short track, then each sort of
/// via, wherever they fit. Undone, the board is what it was. KICAD_TEST_OUT gets the board.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn vias_of_every_sort_on_a_real_board() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let before = doc.text().unwrap();
    let mut copper: Vec<_> = doc.layers().unwrap().into_iter().filter(|l| l.copper).collect();
    copper.sort_by_key(|l| (l.name == "B.Cu", l.name != "F.Cu", l.id));
    let copper: Vec<String> = copper.into_iter().map(|l| l.name).collect();
    let n = copper.len();
    assert!(n > 3, "inner layers");
    let span = |a: usize, b: usize, micro| Span { ends: [copper[a].clone(), copper[b].clone()], micro, size: if micro { 0.3 } else { 0.6 }, drill: if micro { 0.12 } else { 0.3 }, stack: None };
    let sorts = [span(0, 1, true), span(1, 0, false), span(1, 2, false), span(n - 1, n - 2, true), span(n - 1, 1, false)];
    let whole_time = std::time::Instant::now();
    let whole = crate::editors::sexpr::parse(&before).unwrap();
    let mut from = vec![];
    for f in whole.all("footprint") {
        let at = f.get("at").unwrap();
        let (x, y, turn) = (at.num(0).unwrap(), at.num(1).unwrap(), at.num(2).unwrap_or(0.).to_radians());
        for p in f.all("pad").filter(|p| p.arg(1) == "thru_hole" && p.get("net").is_some()) {
            let q = p.get("at").unwrap();
            let (px, py) = (q.num(0).unwrap(), q.num(1).unwrap());
            from.push([x + px * turn.cos() + py * turn.sin(), y - px * turn.sin() + py * turn.cos()]);
        }
    }
    from.extend(whole.all("via").filter(|v| v.items().len() > 6).map(|v| [0, 1].map(|i| v.get("at").unwrap().num(i).unwrap())));
    // A hole that no board takes: a reason, not a riddle.
    let first = doc.route_start(from[0], "F.Cu", 0.01).unwrap();
    doc.route_lead(&first.net, "F.Cu", [0.15, 0.6, 0.3], first.at, [first.at[0], first.at[1] + 1.5], first.at, true, Way::Walk, 0.01).unwrap();
    let thin = Span { size: 0.06, drill: 0.05, ..span(0, 1, false) };
    if let Err(e) = doc.via_fits(&first.net, first.at, [0.15, 0.6, 0.3], Some(&thin)) {
        assert!(e.contains("rules do not allow"), "{e}");
    }
    let class = first.micro;
    let (mut made, mut tried, mut refused, mut slow) = (vec![0; sorts.len()], 0, 0, [vec![], vec![]]);
    for (i, a) in from.into_iter().take(120).enumerate() {
        let k = i % sorts.len();
        let span = &sorts[k];
        let Ok(start) = doc.route_start(a, &span.ends[0], 0.01) else { continue };
        if start.layer != span.ends[0] {
            continue;
        }
        if whole_time.elapsed().as_secs() > 40 {
            break;
        }
        tried += 1;
        for turn in 0..8 {
            let b = [start.at[0] + 1.5 * f64::from(turn).mul_add(0.785398, 0.).cos(), start.at[1] + 1.5 * f64::from(turn).mul_add(0.785398, 0.).sin()];
            let b = b.map(|v| (v * 1e3).round() / 1e3);
            let lead = doc.route_lead(&start.net, &start.layer, [0.15, 0.6, 0.3], start.at, b, b, true, Way::Walk, 0.01).unwrap();
            let began = std::time::Instant::now();
            let fits = lead.clear && !lead.joined && doc.via_fits(&start.net, b, [0.15, 0.6, 0.3], Some(span)).unwrap_or_else(|e| {
                assert!(e.contains("rules do not allow"), "{e}");
                refused += 1;
                false
            });
            if lead.clear && !lead.joined {
                slow[usize::from(span.micro)].push(began.elapsed().as_secs_f64() * 1e3);
            }
            if !fits {
                continue;
            }
            let mut points = vec![start.at];
            points.extend(lead.points);
            let legs = vec![Leg { layer: start.layer.clone(), points, arcs: vec![], width: None }];
            let edit = Edit::Route { legs, vias: vec![b], spans: vec![Some(span.clone())], width: 0.15, via_size: 0.6, via_drill: 0.3, keep_loops: false, shove: i % 2 == 0 };
            doc.apply(&edit).unwrap_or_else(|e| panic!("{} at {b:?}: {e}", start.net));
            made[k] += 1;
            break;
        }
    }
    println!("result: micro size of the class {class:?}; {made:?} of {tried} tried, {refused} places refused by a rule, ms for others and micro {:.1?}", slow.map(|mut v| { v.sort_by(f64::total_cmp); (v.get(v.len() / 2).copied(), v.last().copied()) }));
    if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
        std::fs::write(out, doc.text().unwrap()).unwrap();
    }
    for _ in 0..made.iter().sum() {
        doc.undo().unwrap();
    }
    assert!(doc.text().unwrap() == before);
}

/// A track in the way on one layer only bothers the vias that reach it.
#[test]
#[ignore = "requires the real Blood library"]
fn only_the_layers_of_a_via_count() {
    let folder = tempfile::tempdir().unwrap();
    let mut doc = crate::engine::blood::routing::bare_route_tests::six_layers(folder.path());
    let sizes = [0.15, 0.6, 0.3];
    let b = [30., 34.];
    let start = doc.route_start([30., 30.], "In4.Cu", 0.01).unwrap();
    let other = doc.route_start([32.54, 30.], "F.Cu", 0.01).unwrap();
    assert_ne!(start.net, other.net);
    let mut fits = |from: &str, to: &str, micro| {
        let span = Span { ends: [from.into(), to.into()], micro, size: if micro { 0.28 } else { 0.6 }, drill: if micro { 0.12 } else { 0.3 }, stack: None };
        doc.via_fits(&other.net, b, sizes, Some(&span)).unwrap()
    };
    let got = [fits("F.Cu", "In1.Cu", true), fits("F.Cu", "In3.Cu", false), fits("B.Cu", "In4.Cu", true), fits("In3.Cu", "In4.Cu", false), fits("B.Cu", "In1.Cu", false)];
    assert_eq!(got, [true, true, false, false, false]);
    assert!(!doc.via_fits(&other.net, b, sizes, None).unwrap());
}

#[test]
#[ignore = "requires a four-or-more-layer KICAD_TEST_BOARD and the Blood router"]
fn routing_toggle_works_with_current_and_legacy_routers() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let before = doc.text().unwrap();
    let outer = ["F.Cu".into(), "B.Cu".into()];
    let at = [12.5, 5.];
    doc.check_layer_change("F.Cu", "B.Cu", Some(&outer), None, at, None).unwrap();
    doc.check_layer_change("B.Cu", "F.Cu", Some(&outer), None, at, None).unwrap();
    doc.check_layer_change("In1.Cu", "F.Cu", Some(&outer), None, at, None).unwrap();
    assert!(doc.check_layer_change("F.Cu", "missing", None, None, at, None).is_err());
    assert_eq!(doc.text().unwrap(), before);
}

#[test]
#[ignore = "requires a four-or-more-layer KICAD_TEST_BOARD and the rigid-flex router"]
fn routing_toggle_respects_the_local_stack() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let before = doc.text().unwrap();
    let outer = ["F.Cu".into(), "B.Cu".into()];
    let inner = ["In1.Cu".into(), "In2.Cu".into()];
    let at = [12.5, 5.];
    // A resolved destination alone would also pass with an engine that ignores via_kind.
    let query = json!({
        "from": 0, "toggle": {"top": 0, "bottom": 2},
        "at": at_nm(at).unwrap(), "via_kind": "micro"
    });
    let reply = doc.engine.zone_read("route.layer_change", &query).unwrap();
    let result: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(result["ok"], true, "{reply}");
    assert_eq!(result["layer"], 4, "{reply}");
    assert_eq!(result["via_kind"], "micro", "{reply}");

    let back = RouteTarget { at: [16., 5.], layers: 1 << 2, hole_layers: 0 };
    assert_eq!(doc.check_layer_change("In1.Cu", "In2.Cu", Some(&inner), None, at, Some(back)).unwrap(), "B.Cu");
    let drilled = RouteTarget { hole_layers: u64::MAX, ..back };
    assert_eq!(doc.check_layer_change("In1.Cu", "In2.Cu", Some(&inner), None, at, Some(drilled)).unwrap(), "In2.Cu");
    let structure = json!({
        "schema_version":1,
        "stacks":[{"id":"f","name":"Flex","kind":"flex","copper_layers":[4,6],
                   "materials":[{"id":"m","thickness_nm":100000}]}],
        "regions":[{"id":"a","name":"Mid","stack_id":"f","shape":{"outline":[
            [10000000,0],[20000000,0],[20000000,10000000],[10000000,10000000]
        ]}}]
    });
    doc.engine.zone_read("route.set_structure", &structure).unwrap();
    doc.check_layer_change("In1.Cu", "In2.Cu", Some(&inner), None, at, None).unwrap();
    doc.check_layer_change("In2.Cu", "In1.Cu", Some(&inner), None, at, None).unwrap();
    let micro = Span { ends: inner.clone(), micro: true, size: 0.3, drill: 0.12, stack: None };
    doc.check_layer_change("In1.Cu", "In2.Cu", None, Some(&micro), at, None).unwrap();
    let blind = Span { ends: ["In1.Cu".into(), "F.Cu".into()], micro: false, size: 0.6, drill: 0.3, stack: None };
    assert!(doc.check_layer_change("In1.Cu", "F.Cu", None, Some(&blind), at, None).unwrap_err().contains("rigid-flex"));
    let reason = doc.check_layer_change("In1.Cu", "F.Cu", Some(&outer), None, at, None).unwrap_err();
    assert!(reason.contains("rigid-flex"), "{reason}");
    doc.check_layer_change("In1.Cu", "F.Cu", Some(&outer), None, [21., 5.], None).unwrap();
    assert_eq!(doc.text().unwrap(), before);
}

/// Six copper layers, a stacked and a staggered preset in the project, and a blind and a buried via on the board.
#[test]
#[ignore = "requires the real Blood library"]
fn a_layer_change_makes_the_via_of_the_mode() {
    let folder = std::env::temp_dir().join(format!("via-span-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("spans.kicad_pcb");
    std::fs::write(&path, r#"(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.0")
	(general (thickness 1.6)) (paper "A4")
	(layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (8 "In3.Cu" signal) (10 "In4.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user))
	(setup (pad_to_mask_clearance 0))
	(gr_rect (start 0 0) (end 60 40) (stroke (width 0.1) (type default)) (fill no) (layer "Edge.Cuts") (uuid "30000000-0000-4000-8000-000000000001"))
	(segment (start 5 10) (end 10 10) (width 0.2) (layer "F.Cu") (net "A") (uuid "30000000-0000-4000-8000-000000000002"))
	(via buried (at 50 10) (size 0.6) (drill 0.3) (layers "In2.Cu" "In4.Cu") (net "C") (uuid "30000000-0000-4000-8000-000000000004"))
	(via blind (at 50 20) (size 0.6) (drill 0.3) (layers "In3.Cu" "B.Cu") (net "C") (uuid "30000000-0000-4000-8000-000000000005"))
)"#).unwrap();
    std::fs::write(path.with_extension("kicad_pro"), json!({ "board": { "design_settings": { "via_stack_presets": [
        { "name": "Aside", "start_layer": "In1.Cu", "end_layer": "In3.Cu", "staggered": true, "via_size": 0.3, "via_drill": 0.1, "pitch": 0.5 },
        { "name": "Front", "start_layer": "F.Cu", "end_layer": "In2.Cu", "via_size": 0.32, "via_drill": 0.12, "filled": true },
    ] } } }).to_string()).unwrap();
    let mut doc = Document::open(&path).unwrap();
    let mut via = |mode, from: &str, to: &str| {
        let span = doc.layer_span(from, to, [14., 10.], mode, [(0.6, 0.3), (0.28, 0.11)]).unwrap();
        span.map(|s| {
            let sort = match (s.micro, s.stack.is_some()) { (true, true) => "stack", (true, false) => "micro", _ => "other" };
            assert_eq!((s.size, s.drill), if s.micro { (0.28, 0.11) } else { (0.6, 0.3) });
            format!("{sort} {} {}", s.ends[0], s.ends[1])
        }).unwrap_or("through".into())
    };
    for (from, to, smallest, board) in [
        ("F.Cu", "In1.Cu", "micro F.Cu In1.Cu", "micro F.Cu In1.Cu"),
        ("In1.Cu", "F.Cu", "micro F.Cu In1.Cu", "micro F.Cu In1.Cu"),
        // Several steps of a stack at once, but only of one whose vias are above one another.
        ("F.Cu", "In2.Cu", "other F.Cu In2.Cu", "stack F.Cu In2.Cu"),
        ("In1.Cu", "In3.Cu", "other In1.Cu In3.Cu", "through"),
        ("In2.Cu", "In3.Cu", "micro In2.Cu In3.Cu", "micro In2.Cu In3.Cu"),
        // From vias that are there. The via may reach further than the change.
        ("In3.Cu", "In4.Cu", "micro In3.Cu In4.Cu", "other In2.Cu In4.Cu"),
        ("B.Cu", "In4.Cu", "micro In4.Cu B.Cu", "other In3.Cu B.Cu"),
        ("F.Cu", "In3.Cu", "other F.Cu In3.Cu", "through"),
        ("F.Cu", "B.Cu", "through", "through"),
    ] {
        assert_eq!(via(ViaSpans::Smallest, from, to), smallest, "smallest {from} {to}");
        assert_eq!(via(ViaSpans::Board, from, to), board, "board {from} {to}");
        assert_eq!(via(ViaSpans::Through, from, to), "through");
    }
    // Drawn, the stack is there with the sizes of its preset.
    let span = doc.layer_span("F.Cu", "In2.Cu", [14., 10.], ViaSpans::Board, [(0.6, 0.3), (0.28, 0.11)]).unwrap().unwrap().stack.unwrap().span();
    doc.check_layer_change("F.Cu", "In2.Cu", None, Some(&span), [14., 10.], None).unwrap();
    let leg = |layer: &str, points: &[XY]| Leg { layer: layer.into(), points: points.to_vec(), arcs: vec![], width: None };
    let legs = vec![leg("F.Cu", &[[10., 10.], [14., 10.]]), leg("In2.Cu", &[[14., 10.], [18., 10.]])];
    doc.apply(&Edit::Route { legs, vias: vec![[14., 10.]], spans: vec![Some(span)], width: 0.2, via_size: 0.6, via_drill: 0.3, keep_loops: false, shove: false }).unwrap();
    let text = crate::editors::sexpr::parse(&doc.text().unwrap()).unwrap();
    let made: Vec<_> = text.all("generated").filter_map(Stack::read).collect();
    assert_eq!((made.len(), made[0].preset.as_str(), made[0].size, made[0].drill), (1, "Front", 0.32, 0.12));
    assert_eq!(text.all("via").filter(|v| v.arg(0) == "micro").count(), 2);
    std::fs::remove_dir_all(folder).unwrap();
}
