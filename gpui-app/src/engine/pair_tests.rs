//! Pairs drawn on real boards. Each test writes a board for KiCad's own rules check to judge.
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use crate::editors::tools::Leg;
use std::collections::BTreeMap;
use std::time::Instant;

fn sizes(s: &PairStart) -> PairSizes {
    PairSizes { width: s.width.unwrap_or(0.2), gap: s.gap.unwrap_or(0.25), via: s.via_size.unwrap_or(0.6), drill: s.via_drill.unwrap_or(0.3) }
}
fn spot(n: &Sexpr, key: &str) -> XY {
    n.get(key).map(|p| [p.num(0).unwrap(), p.num(1).unwrap()]).unwrap()
}

/// The unbranched runs of a net's tracks on each layer.
fn runs(board: &Sexpr, net: &str) -> Vec<(String, Vec<XY>)> {
    let bit = |p: XY| [(p[0] * 1e4).round() as i64, (p[1] * 1e4).round() as i64];
    let mut left: Vec<(String, XY, XY)> = ["segment", "arc"]
        .iter()
        .flat_map(|k| board.all(k))
        .filter(|s| s.get("net").is_some_and(|n| n.arg(0) == net))
        .map(|s| (s.get("layer").unwrap().arg(0), spot(s, "start"), spot(s, "end")))
        .collect();
    let mut ends: BTreeMap<(String, [i64; 2]), usize> = BTreeMap::new();
    for (l, a, b) in &left {
        for p in [a, b] {
            *ends.entry((l.clone(), bit(*p))).or_default() += 1;
        }
    }
    for v in board.all("via").filter(|v| v.get("net").is_some_and(|n| n.arg(0) == net)) {
        for (k, n) in ends.iter_mut() {
            if k.1 == bit(spot(v, "at")) {
                *n = 9;
            }
        }
    }
    let mut out = vec![];
    while let Some(i) = left.iter().position(|(l, a, b)| [a, b].iter().any(|p| ends[&(l.clone(), bit(**p))] != 2)) {
        let (layer, a, b) = left.remove(i);
        let mut run = if ends[&(layer.clone(), bit(a))] != 2 { vec![a, b] } else { vec![b, a] };
        while ends[&(layer.clone(), bit(run[run.len() - 1]))] == 2 {
            let at = bit(run[run.len() - 1]);
            let Some(j) = left.iter().position(|(l, a, b)| *l == layer && (bit(*a) == at || bit(*b) == at)) else { break };
            let (_, a, b) = left.remove(j);
            run.push(if bit(a) == at { b } else { a });
        }
        out.push((layer, crate::editors::tools::simplify(&run)));
    }
    out
}

/// The board's own pairs, taken off and drawn again with a click at every corner they had.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn pairs_are_drawn_again() {
    draw("pair", 0., false, Way::Walk);
}
/// The same without the corners near the pads, so that the ways off and onto them are not given.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn pairs_find_their_pads() {
    draw("free", 4., false, Way::Walk);
}
/// And from the other end.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn pairs_find_their_pads_backwards() {
    draw("back", 4., true, Way::Walk);
}
/// With only the ends given, pushing what is between them.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn pairs_push_aside() {
    draw("push", 4., false, Way::Shove);
}
fn draw(name: &str, hidden: f64, backwards: bool, way_on: Way) {
    let board = PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap());
    let mut doc = Document::open(&board).unwrap();
    let whole = sexpr::parse(&doc.text().unwrap()).unwrap();
    let names: std::collections::BTreeSet<String> = doc.nets().unwrap().into_iter().map(|n| n.0).collect();
    let pairs: Vec<Two<String>> = names
        .iter()
        .filter_map(|n| partner(n).filter(|p| p.1 && names.contains(&p.0)).map(|p| [n.clone(), p.0]))
        .collect();
    // Boards from before KiCad 10 list their nets, and the tracks have the number.
    let codes: BTreeMap<String, String> = whole.all("net").map(|n| (n.arg(1), n.arg(0))).collect();
    let filed = |net: &str| codes.get(net).cloned().unwrap_or_else(|| net.to_owned());
    let taken: Vec<String> = pairs.iter().flatten().map(|n| filed(n)).collect();
    let mut gone = vec![];
    for n in ["segment", "arc", "via"].iter().flat_map(|k| whole.all(k)) {
        if n.get("net").is_some_and(|w| taken.contains(&w.arg(0))) {
            gone.push(doc.find(&n.get("uuid").unwrap().arg(0)).unwrap());
        }
    }
    println!("note: {} pairs, {} tracks and vias taken away", pairs.len(), gone.len());
    doc.apply(&Edit::Delete { ids: gone }).unwrap();
    let before = doc.text().unwrap();
    let (mut tried, mut done, mut clicks, mut refused, mut slow) = (0, 0, 0, 0, vec![]);
    let mut pushing = 0;
    for [p, n] in &pairs {
        let (theirs, others) = (runs(&whole, &filed(p)), runs(&whole, &filed(n)));
        for (layer, run) in &theirs {
            // The other half's run between the same two places.
            let close = |q: &[XY], a: XY, b: XY| far(q[0], a) < 2.5 && far(q[q.len() - 1], b) < 2.5;
            let (a, b) = (run[0], run[run.len() - 1]);
            let mate = others.iter().filter(|o| o.0 == *layer).find_map(|o| {
                let back: Vec<XY> = o.1.iter().rev().copied().collect();
                if close(&o.1, a, b) { Some(o.1.clone()) } else { close(&back, a, b).then_some(back) }
            });
            let Some(mate) = mate.filter(|_| span(run) > 1.5) else { continue };
            // From the end that has pads.
            let mut way = None;
            for turned in [backwards, !backwards] {
                let (mut r, mut m) = (run.clone(), mate.clone());
                if turned {
                    r.reverse();
                    m.reverse();
                }
                if let Ok(s) = doc.pair_start(r[0], layer, 0.02) {
                    if s.layer == *layer && s.nets[0] == *p {
                        way = Some((s, r, m));
                        break;
                    }
                }
            }
            let Some((s, run, mate)) = way else { continue };
            tried += 1;
            let z = sizes(&s);
            let mut corners: Vec<XY> = vec![];
            for q in &run[1..run.len() - 1] {
                let other = mate.iter().min_by(|a, b| far(**a, *q).total_cmp(&far(**b, *q))).unwrap();
                let near = |p: XY| [run[0], run[run.len() - 1]].iter().any(|e| far(*e, p) < hidden);
                if far(*other, *q) < 2.5 * z.pitch() && !near(*q) {
                    corners.push(snapped(middle([*q, *other])));
                }
            }
            let ends = [run[run.len() - 1], mate[mate.len() - 1]];
            let mut leg = PairLeg::new(layer.clone(), s.at);
            for c in corners {
                let began = Instant::now();
                let lead = doc.pair_lead(&s.nets, &leg, z, c, c, true, way_on, 0.01, None).unwrap();
                slow.push(began.elapsed().as_secs_f64() * 1e3);
                clicks += 1;
                if let Some(at) = lead.gathered {
                    (leg.from, leg.alone) = (at, Some(lead.traces));
                } else if lead.clear && lead.end.is_none() {
                    leg.corners = lead.corners;
                } else {
                    refused += 1;
                }
            }
            // Onto the pads, or onto new vias where the old ones were.
            let through = Span { ends: ["F.Cu", "B.Cu"].map(String::from), micro: false, size: z.via, drill: z.drill, stack: None };
            let mut lead;
            let mut vias = false;
            loop {
                let to = if vias { middle(ends) } else { ends[0] };
                let began = Instant::now();
                lead = doc.pair_lead(&s.nets, &leg, z, to, to, true, way_on, 0.02, vias.then_some(&through)).unwrap();
                slow.push(began.elapsed().as_secs_f64() * 1e3);
                if vias || lead.clear && lead.end.is_some() {
                    break;
                }
                vias = true;
            }
            let good = lead.clear && lead.end.is_some();
            println!(
                "note: {p} {layer} {:.1} mm, {} corners, {:.2?} to {:.2?}: {} skew {:.3}, {} pushed", span(&run), run.len() - 2, s.at, ends,
                if !good { "stuck" } else if vias { "drawn, onto new vias" } else { "drawn, onto the pads or vias" }, span(&lead.traces[0]) - span(&lead.traces[1]), lead.pushed.len()
            );
            if !good {
                continue;
            }
            // Those that the lead was asked for: a pad's middle may be off the end of the old track.
            let vias = [0, 1].map(|i| if vias { vec![lead.end.unwrap()[i]] } else { vec![] });
            let halves = [0, 1].map(|i| Half { legs: vec![Leg { layer: layer.clone(), points: lead.traces[i].clone(), arcs: vec![], width: None }], vias: vias[i].clone(), spans: vec![] });
            doc.apply(&Edit::RoutePair { halves, width: z.width, via_size: z.via, via_drill: z.drill, keep_loops: false, shove: way_on == Way::Shove }).unwrap_or_else(|e| panic!("{p}: {e}"));
            done += 1;
            pushing += usize::from(!lead.pushed.is_empty());
        }
    }
    slow.sort_by(f64::total_cmp);
    let at = |k: f64| slow.get(((slow.len() as f64 * k) as usize).min(slow.len().saturating_sub(1))).copied().unwrap_or(0.);
    println!("fill: {name}: {done} of {tried} drawn, {pushing} pushing, {refused} of {clicks} corners refused; ms {:.0} middle, {:.0} at 90%, {:.0} most", at(0.5), at(0.9), at(1.));
    if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
        for (name, text) in [(name, doc.text().unwrap()), ("stripped", before.clone())] {
            std::fs::write(PathBuf::from(&out).join(format!("{name}.kicad_pcb")), text).unwrap();
        }
    }
    assert!(tried > 0, "no pair of this board was tried");
    for _ in 0..done {
        doc.undo().unwrap();
    }
    assert!(doc.text().unwrap() == before);
}

/// Draws one pair through clicks given as `x,y x,y ...` on the board without its pairs, saying at
/// each what the tool found.
#[test]
#[ignore = "requires KICAD_TEST_BOARD, KICAD_TEST_CLICKS and the real Blood library"]
fn one_pair_is_drawn_through_these_places() {
    let mut doc = Document::open(std::path::Path::new(&std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let clicks: Vec<XY> = std::env::var("KICAD_TEST_CLICKS").unwrap().split(' ').map(|p| {
        let (x, y) = p.split_once(',').unwrap();
        [x.parse().unwrap(), y.parse().unwrap()]
    }).collect();
    let way = if std::env::var_os("KICAD_TEST_SHOVE").is_some() { Way::Shove } else { Way::Walk };
    let s = doc.pair_start(clicks[0], "F.Cu", 0.3).unwrap();
    let z = sizes(&s);
    println!("note: {s:?}");
    let mut leg = PairLeg::new(s.layer.clone(), s.at);
    let mut k = 1;
    while k < clicks.len() {
        let c = clicks[k];
        let began = Instant::now();
        let lead = doc.pair_lead(&s.nets, &leg, z, c, c, true, way, 0.1, None).unwrap();
        println!(
            "fill: {c:?}: {}{}{} {:.0} ms, {:.2} and {:.2} mm", if lead.clear { "clear" } else { "BLOCKED" },
            if lead.gathered.is_some() { ", each alone so far" } else { "" }, if lead.end.is_some() { ", onto pads" } else { "" },
            began.elapsed().as_secs_f64() * 1e3, span(&lead.traces[0]), span(&lead.traces[1])
        );
        if !lead.clear {
            println!("note: {:.3?}", lead.traces);
            break;
        }
        if lead.end.is_some() {
            let halves = [0, 1].map(|i| Half { legs: vec![Leg { layer: s.layer.clone(), points: lead.traces[i].clone(), arcs: vec![], width: None }], vias: vec![], spans: vec![] });
            doc.apply(&Edit::RoutePair { halves, width: z.width, via_size: z.via, via_drill: z.drill, keep_loops: false, shove: way == Way::Shove }).unwrap();
            let out = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap());
            std::fs::write(out.join("one.kicad_pcb"), doc.text().unwrap()).unwrap();
            println!("note: {:.3?}", lead.traces);
            break;
        }
        match lead.gathered {
            Some(at) => (leg.from, leg.alone) = (at, Some(lead.traces)),
            None => leg.corners = lead.corners,
        }
        k += 1;
    }
}

/// A pair on four layers goes down one layer through micro vias, whatever is on the layers below.
#[test]
#[ignore = "requires the real Blood library; KICAD_TEST_OUT is a folder for the boards"]
fn a_pair_goes_through_micro_vias() {
    let folder = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap());
    let track = |net: &str, layer: &str, a: XY, b: XY, width: f64, n: u32| format!("(segment (start {} {}) (end {} {}) (width {width}) (layer \"{layer}\") (net \"{net}\") (uuid \"40000000-0000-4000-8000-{n:012}\"))\n", a[0], a[1], b[0], b[1]);
    let open = |name: &str, more: &str| {
        let path = folder.join(format!("{name}.kicad_pcb"));
        let own = track("D+", "F.Cu", [5., 10.], [8., 10.], 0.2, 1) + &track("D-", "F.Cu", [5., 10.45], [8., 10.45], 0.2, 2);
        std::fs::write(&path, format!("(kicad_pcb (version 20260206) (generator \"pcbnew\") (generator_version \"10.0\") (general (thickness 1.6)) (paper \"A4\") (layers (0 \"F.Cu\" signal) (4 \"In1.Cu\" signal) (6 \"In2.Cu\" signal) (2 \"B.Cu\" signal) (25 \"Edge.Cuts\" user)) (setup (pad_to_mask_clearance 0))\n(gr_rect (start 0 0) (end 40 30) (stroke (width 0.1) (type default)) (fill no) (layer \"Edge.Cuts\") (uuid \"40000000-0000-4000-8000-000000000099\"))\n{own}{more})")).unwrap();
        std::fs::write(path.with_extension("kicad_pro"), r#"{"board":{"design_settings":{"rules":{"min_hole_clearance":0.25,"min_hole_to_hole":0.25,"min_microvia_diameter":0.2,"min_microvia_drill":0.1}}},"net_settings":{"classes":[{"name":"Default","clearance":0.1,"track_width":0.2,"diff_pair_width":0.2,"diff_pair_gap":0.1,"via_diameter":0.6,"via_drill":0.3,"microvia_diameter":0.3,"microvia_drill":0.1}]},"meta":{"version":3}}"#).unwrap();
        Document::open(&path).unwrap()
    };
    let micro = Span { ends: ["F.Cu".into(), "In1.Cu".into()], micro: true, size: 0.3, drill: 0.1, stack: None };
    let blind = Span { ends: ["F.Cu".into(), "In2.Cu".into()], micro: false, size: 0.6, drill: 0.3, stack: None };
    let whole = Span { ends: ["F.Cu".into(), "B.Cu".into()], ..blind.clone() };
    let to = [16., 10.2];
    let ask = |doc: &mut Document, span: &Span, way: Way| {
        let s = doc.pair_start([8., 10.], "F.Cu", 0.05).unwrap();
        assert_eq!((s.nets.clone(), s.gap, s.micro), (["D+".to_owned(), "D-".to_owned()], Some(0.1), Some((0.3, 0.1))));
        doc.pair_lead(&s.nets, &PairLeg::new(s.layer.clone(), s.at), sizes(&s), to, to, true, way, 0.05, Some(span)).unwrap()
    };
    let apart = |lead: &PairLead| lead.end.map(|[a, b]| far(a, b)).unwrap();
    // With through vias, a parallel pair on the back supplies the centre, even off the grid.
    let back = track("D+", "B.Cu", [16., 10.2], [22., 10.2], 0.2, 3)
        + &track("D-", "B.Cu", [16., 10.900001], [22., 10.900001], 0.2, 4);
    let mut target = open("pair-target", &back);
    let landed = ask(&mut target, &whole, Way::Free).end.unwrap();
    assert!(far(middle(landed), [16., 10.550001]) < 1e-6, "{landed:?}");
    let mut doc = open("pair-plain", "");
    let lead = ask(&mut doc, &micro, Way::Walk);
    assert!(lead.clear);
    // The hole of one keeps 0.25 from the via and the trace of the other, which is more than the pair's gap.
    assert!((apart(&lead) - 0.4796).abs() < 1e-3, "{}", apart(&lead));
    let hole = |v: XY, run: &[XY]| run.windows(2).map(|w| {
        let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
        let k = (((v[0] - w[0][0]) * d[0] + (v[1] - w[0][1]) * d[1]) / (d[0] * d[0] + d[1] * d[1])).clamp(0., 1.);
        far(v, plus(w[0], d, k)) - 0.15
    }).fold(f64::MAX, f64::min);
    let ends = lead.end.unwrap();
    assert!(far(middle(ends), to) < 1e-6);
    assert!((0..2).all(|i| hole(ends[i], &lead.traces[1 - i]) >= 0.25), "{}", hole(ends[0], &lead.traces[1]));
    assert!((apart(&ask(&mut doc, &whole, Way::Walk)) - 0.7).abs() < 1e-5);
    let [p, n] = lead.end.unwrap();

    // On the back: its own net across one via and another net under the other.
    let below = track("D+", "B.Cu", [p[0] - 2., p[1]], [p[0] + 2., p[1]], 0.2, 3) + &track("X", "B.Cu", [n[0] - 2., n[1] + 0.05], [n[0] + 2., n[1] + 0.05], 0.2, 4);
    let mut doc = open("pair-micro", &below);
    let blank = doc.text().unwrap();
    let lead = ask(&mut doc, &micro, Way::Walk);
    assert!(lead.clear && lead.end == Some([p, n]) && lead.pushed.is_empty());
    let edit = |lead: &PairLead, span: Option<&Span>, shove| Edit::RoutePair {
        halves: [0, 1].map(|i| Half { legs: vec![Leg { layer: "F.Cu".into(), points: lead.traces[i].clone(), arcs: vec![], width: None }], vias: vec![lead.end.unwrap()[i]], spans: span.map(|s| Some(s.clone())).into_iter().collect() }),
        width: 0.2, via_size: 0.6, via_drill: 0.3, keep_loops: false, shove,
    };
    for shove in [false, true] {
        doc.apply(&edit(&lead, Some(&micro), shove)).unwrap();
        let after = sexpr::parse(&doc.text().unwrap()).unwrap();
        let vias: Vec<_> = after.all("via").collect();
        assert!(vias.len() == 2 && vias.iter().all(|v| v.flag("micro") && v.get("layers").unwrap().arg(1) == "In1.Cu" && v.get("size").unwrap().num(0) == Some(0.3)));
        assert_eq!(after.all("segment").filter(|s| s.get("layer").unwrap().arg(0) == "B.Cu").count(), 2, "nothing is split or moved on the back");
        if shove { break; }
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == blank);
    }
    doc.save().unwrap();
    // The same place through vias that reach the back is not free.
    let mut doc = open("pair-whole", &below);
    assert!(ask(&mut doc, &whole, Way::Walk).end != Some([p, n]));

    // On a layer that they reach, both refuse, or push it aside.
    let across = |layer: &str, width: f64| track("X", layer, [n[0] - 1., n[1] + 0.2], [n[0] + 1., n[1] + 0.2], width, 5);
    let mut doc = open("pair-refused", &across("In1.Cu", 3.));
    assert!(!ask(&mut doc, &micro, Way::Walk).clear);
    let mut doc = open("pair-pushed", &across("In2.Cu", 0.2));
    assert!(ask(&mut doc, &micro, Way::Shove).pushed.is_empty());
    let lead = ask(&mut doc, &blind, Way::Shove);
    assert!(lead.clear);
    doc.apply(&edit(&lead, Some(&blind), true)).unwrap();
    let after = sexpr::parse(&doc.text().unwrap()).unwrap();
    assert!(after.all("via").count() == 2 && after.all("via").all(|v| v.flag("blind") && v.get("layers").unwrap().arg(1) == "In2.Cu"));
    doc.save().unwrap();
}

/// Whichever way a pair leaves its new vias, each trace keeps off the via of the other, before they are on the board.
#[test]
#[ignore = "requires the real Blood library; KICAD_TEST_OUT is a folder for the board"]
fn a_pair_turns_away_from_its_vias() {
    let path = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap()).join("pair-turns.kicad_pcb");
    std::fs::write(&path, r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
(gr_rect (start 0 0) (end 60 60) (stroke (width 0.1) (type default)) (fill no) (layer "Edge.Cuts") (uuid "40000000-0000-4000-8000-000000000099"))
(segment (start 5 30) (end 8 30) (width 0.2) (layer "F.Cu") (net "D+") (uuid "40000000-0000-4000-8000-000000000001"))
(segment (start 5 30.45) (end 8 30.45) (width 0.2) (layer "F.Cu") (net "D-") (uuid "40000000-0000-4000-8000-000000000002")))"#).unwrap();
    let mut doc = Document::open(&path).unwrap();
    let z = PairSizes { width: 0.2, gap: 0.1, via: 0.6, drill: 0.3 };
    let whole = Span { ends: ["F.Cu".into(), "B.Cu".into()], micro: false, size: 0.6, drill: 0.3, stack: None };
    let s = doc.pair_start([8., 30.], "F.Cu", 0.05).unwrap();
    let mut seen = 0;
    // Onto the vias straight and askew, then on in sixteen directions.
    for to in [[25., 30.2], [25., 36.], [25., 24.]] {
        let first = doc.pair_lead(&s.nets, &PairLeg::new(s.layer.clone(), s.at), z, to, to, true, Way::Walk, 0.05, Some(&whole)).unwrap();
        assert!(first.clear, "{to:?}");
        let at = first.end.unwrap();
        for way in [Way::Walk, Way::Shove] {
            for i in 0..16 {
                let angle = f64::from(i) * std::f64::consts::PI / 8.;
                let on = [to[0] + 6. * angle.cos(), to[1] + 6. * angle.sin()];
                let leg = PairLeg { before: Before { traces: vec![], vias: vec![(at, whole.clone())] }, ..PairLeg::new("B.Cu".into(), at) };
                let lead = doc.pair_lead(&s.nets, &leg, z, on, on, true, way, 0.05, None).unwrap();
                if !lead.clear {
                    continue;
                }
                seen += 1;
                for k in 0..2 {
                    let off = apart(&[at[k], at[k]], &lead.traces[1 - k]);
                    assert!(off >= 0.5 - 1e-5, "{to:?} {angle}: {off} from the other via");
                }
            }
        }
    }
    println!("result: {seen} of 96 ways on");
    assert!(seen > 80, "{seen}");
}

/// A pair that comes back past its own earlier vias and traces, none of which is on the board yet.
#[test]
#[ignore = "requires the real Blood library; KICAD_TEST_OUT is a folder for the board"]
fn a_pair_keeps_off_what_it_drew_before() {
    let path = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap()).join("pair-loop.kicad_pcb");
    std::fs::write(&path, r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
(gr_rect (start 0 0) (end 60 60) (stroke (width 0.1) (type default)) (fill no) (layer "Edge.Cuts") (uuid "40000000-0000-4000-8000-000000000099"))
(segment (start 5 30) (end 8 30) (width 0.2) (layer "F.Cu") (net "D+") (uuid "40000000-0000-4000-8000-000000000001"))
(segment (start 5 30.45) (end 8 30.45) (width 0.2) (layer "F.Cu") (net "D-") (uuid "40000000-0000-4000-8000-000000000002")))"#).unwrap();
    let rules = |holes: f64| std::fs::write(path.with_extension("kicad_pro"), format!(r#"{{"board":{{"design_settings":{{"rules":{{"min_hole_clearance":0.25,"min_hole_to_hole":{holes}}}}}}},"meta":{{"version":3}}}}"#)).unwrap();
    rules(0.25);
    let mut doc = Document::open(&path).unwrap();
    let z = PairSizes { width: 0.2, gap: 0.1, via: 0.6, drill: 0.3 };
    let kind = |a: &str, b: &str, micro| Span { ends: [a.into(), b.into()], micro, size: if micro { 0.3 } else { 0.6 }, drill: if micro { 0.1 } else { 0.3 }, stack: None };
    let (whole, micro, buried) = (kind("F.Cu", "B.Cu", false), kind("F.Cu", "In1.Cu", true), kind("In1.Cu", "In2.Cu", false));
    let s = doc.pair_start([8., 30.], "F.Cu", 0.05).unwrap();
    // The last leg goes right to left on `layer`, straight at the first via, whose place is `a`.
    let a: Two = [[20., 30.], [20., 30.7]];
    let b: Two = [[30., 30.], [30., 30.7]];
    let mut ask = |vias: Vec<(Two, Span)>, traces: Vec<(String, Two<Vec<XY>>, PairSizes)>, layer: &str, to: XY, onto: Option<&Span>| {
        let leg = PairLeg { before: Before { traces, vias }, ..PairLeg::new(layer.into(), b) };
        doc.pair_lead(&s.nets, &leg, z, to, to, true, Way::Walk, 0.05, onto).unwrap()
    };
    // Only what the leg would run into: straight on past it at the height of the middle of the pair.
    let past = [12., 30.35];
    let plain = ask(vec![(b, buried.clone())], vec![], "In2.Cu", past, None);
    assert!(plain.clear);
    let hits = |lead: &PairLead| (0..2).map(|i| apart(&[a[i], a[i]], &lead.traces[1 - i])).fold(f64::MAX, f64::min);
    // Askew, so that the trace of one goes over the via of the other.
    let over: Two = [a[1], a[0]];
    let crossed = |lead: &PairLead| (0..2).map(|i| apart(&[over[i], over[i]], &lead.traces[1 - i])).fold(f64::MAX, f64::min);
    assert!(crossed(&plain) < 0.5 && hits(&plain) >= 0.);
    let lead = ask(vec![(over, whole.clone()), (b, buried.clone())], vec![], "In2.Cu", past, None);
    assert!(!lead.clear || crossed(&lead) >= 0.5 - 1e-5, "through a via that is there: {}", crossed(&lead));
    // Micro vias that end on the layer above are not in its way.
    let lead = ask(vec![(over, micro.clone()), (b, buried.clone())], vec![], "In2.Cu", past, None);
    assert!(lead.clear && lead.traces == plain.traces);
    // Its own earlier traces, on this layer and on another.
    let across: Two<Vec<XY>> = [vec![[20., 25.], [20., 36.]], vec![[20.3, 25.], [20.3, 36.]]];
    assert!(!ask(vec![(b, buried.clone())], vec![("In2.Cu".into(), across.clone(), z)], "In2.Cu", past, None).clear);
    assert!(ask(vec![(b, buried.clone())], vec![("F.Cu".into(), across.clone(), z)], "In2.Cu", past, None).clear);
    // New vias come down on those of another layer only where they reach it.
    let onto = [20.1, 30.35];
    let reach = |ask: &mut dyn FnMut(Vec<(Two, Span)>, Vec<(String, Two<Vec<XY>>, PairSizes)>, &str, XY, Option<&Span>) -> PairLead, span: &Span| {
        let lead = ask(vec![(b, buried.clone())], vec![("F.Cu".into(), across.clone(), z)], "In2.Cu", onto, Some(span));
        let ends = lead.end.unwrap();
        (lead.clear, (0..2).map(|i| apart(&[ends[i], ends[i]], &across[1 - i])).fold(f64::MAX, f64::min))
    };
    let (clear, off) = reach(&mut ask, &whole);
    assert!(!clear || off >= 0.5 - 1e-5, "{off}");
    let (clear, _) = reach(&mut ask, &buried);
    assert!(clear);
}

/// Two vias of one net after another: their copper may touch, their holes keep the board's distance.
#[test]
#[ignore = "requires the real Blood library; KICAD_TEST_OUT is a folder for the board"]
fn holes_of_a_pair_keep_apart_on_one_net() {
    let folder = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap());
    for (holes, close, enough) in [(0.25, 0.5, 0.55), (0.4, 0.699_999, 0.7)] {
        let path = folder.join(format!("pair-holes-{holes}.kicad_pcb"));
        std::fs::write(&path, r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal)) (setup (pad_to_mask_clearance 0))
(segment (start 5 30) (end 8 30) (width 0.2) (layer "F.Cu") (net "D+") (uuid "40000000-0000-4000-8000-000000000001"))
(segment (start 5 31) (end 8 31) (width 0.2) (layer "F.Cu") (net "D-") (uuid "40000000-0000-4000-8000-000000000002")))"#).unwrap();
        std::fs::write(path.with_extension("kicad_pro"), format!(r#"{{"board":{{"design_settings":{{"rules":{{"min_hole_to_hole":{holes}}}}}}},"meta":{{"version":3}}}}"#)).unwrap();
        let mut doc = Doc::drawn_from(&std::fs::read(&path).unwrap()).unwrap();
        doc.load_rules(&path, "D+").unwrap();
        let whole = Span { ends: ["F.Cu".into(), "B.Cu".into()], micro: false, size: 0.6, drill: 0.3, stack: None };
        let nets = ["D+".to_owned(), "D-".to_owned()];
        let was: Two = [[20., 30.], [20., 31.5]];
        let before = Before { traces: vec![], vias: vec![(was, whole.clone())] };
        let ask = Ask { nets: &nets, layer: "B.Cu", sizes: PairSizes { width: 0.2, gap: 0.1, via: 0.6, drill: 0.3 }, span: Some(&whole), before: &before, holes: doc.hole_rules() };
        for (d, good) in [(close, false), (enough, true)] {
            let to = was.map(|p| [p[0] + d, p[1]]);
            let traces = [0, 1].map(|i| vec![was[i], to[i]]);
            assert_eq!(doc.keeps_off(&ask, Some(to), &traces).unwrap(), good, "{holes} {d}");
        }
        // Each trace alone to where the pair begins: another path before it is another question.
        let free = Before::default();
        let from: Two = [[20., 30.], [20., 33.]];
        let start = |doc: &mut Doc, before: &Before| {
            let ask = Ask { nets: &nets, layer: "B.Cu", sizes: PairSizes { width: 0.2, gap: 0.1, via: 0.6, drill: 0.3 }, span: None, before, holes: doc.hole_rules() };
            doc.start_alone(&ask, from, [26., 31.5]).unwrap()
        };
        let first = start(&mut doc, &free).unwrap();
        let wall = [vec![[23., 20.], [23., 45.]], vec![[23.3, 20.], [23.3, 45.]]];
        let blocked = Before { traces: vec![("B.Cu".into(), wall, PairSizes { width: 0.2, gap: 0.1, via: 0.6, drill: 0.3 })], vias: vec![] };
        assert!(start(&mut doc, &blocked).is_none());
        assert_eq!(start(&mut doc, &free).unwrap().traces, first.traces);
    }
}

/// Holes of a micro via and a drilled one on one net, in either order, and of two micro vias. KiCad 17.4 judges these the same.
#[test]
#[ignore = "requires the real Blood library"]
fn a_micro_via_keeps_off_a_drilled_hole() {
    let mut doc = Doc::drawn_from(br#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal)) (setup (pad_to_mask_clearance 0)))"#).unwrap();
    doc.refresh().unwrap();
    let micro = Span { ends: ["F.Cu".into(), "In1.Cu".into()], micro: true, size: 0.2, drill: 0.1, stack: None };
    let whole = Span { ends: ["F.Cu".into(), "B.Cu".into()], micro: false, size: 0.5, drill: 0.3, stack: None };
    let nets = ["D+".to_owned(), "D-".to_owned()];
    let was: Two = [[20., 30.], [20., 31.5]];
    for (first, then, d, good) in [(&micro, &whole, 0.45, false), (&micro, &whole, 0.5, true), (&whole, &micro, 0.45, false), (&whole, &micro, 0.5, true), (&micro, &micro, 0.35, true)] {
        let before = Before { traces: vec![], vias: vec![(was, first.clone())] };
        let ask = Ask { nets: &nets, layer: "F.Cu", sizes: PairSizes { width: 0.2, gap: 0.1, via: then.size, drill: then.drill }, span: Some(then), before: &before, holes: [0., 0.3] };
        let to = was.map(|p| [p[0] + d, p[1]]);
        let traces = [0, 1].map(|i| vec![was[i], to[i]]);
        assert_eq!(doc.keeps_off(&ask, Some(to), &traces).unwrap(), good, "{} then {} at {d}", first.drill, then.drill);
    }
    // A blind via that shares no layer with the micro via may be as near; one that ends on its layer may not.
    for (end, good) in [("In2.Cu", true), ("In1.Cu", false)] {
        let blind = Span { ends: [end.into(), "B.Cu".into()], micro: false, size: 0.5, drill: 0.3, stack: None };
        let before = Before { traces: vec![], vias: vec![(was, micro.clone())] };
        let ask = Ask { nets: &nets, layer: "B.Cu", sizes: PairSizes { width: 0.2, gap: 0.1, via: 0.5, drill: 0.3 }, span: Some(&blind), before: &before, holes: [0., 0.3] };
        let to = was.map(|p| [p[0] + 0.45, p[1]]);
        let traces = [0, 1].map(|i| vec![was[i], to[i]]);
        assert_eq!(doc.keeps_off(&ask, Some(to), &traces).unwrap(), good, "{end}");
    }
}

/// Which places a pair takes up and ends on, against recordings of KiCad: `[layer, pointer, grid, snapped, places or null,
/// end]`, the end being `[pointer, snapped, places or false]` or only the pointer where KiCad joined nothing.
#[test]
#[ignore = "takes a board and clicks recorded in KiCad"]
fn pairs_join_what_kicads_do() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let clicks = std::fs::read_to_string(std::env::var_os("KICAD_TEST_CLICKS").unwrap()).unwrap();
    let clicks: Vec<Vec<serde_json::Value>> = serde_json::from_str(&clicks).unwrap();
    let spot = |v: &serde_json::Value| -> XY { [v[0].as_f64().unwrap(), v[1].as_f64().unwrap()] };
    let two = |v: &serde_json::Value| v.as_array().map(|v| [spot(&v[0]), spot(&v[1])]);
    let same = |a: Option<Two>, b: Option<Two>| match (a, b) {
        (Some(a), Some(b)) => (0..2).all(|i| far(a[i], b[i]) < 1.5e-6),
        (a, b) => a.is_none() && b.is_none(),
    };
    let (mut starts, mut ends, mut tried) = (0, 0, 0);
    for (i, c) in clicks.iter().enumerate() {
        let ours = doc.pair_start_on(spot(&c[1]), Some(spot(&c[2])), c[0].as_str().unwrap(), 0.5);
        let kicad = two(&c[4]);
        let at = ours.as_ref().ok().map(|s| s.at);
        if same(at, kicad) { starts += 1 } else { println!("note: {i} start {:?} {:?}: KiCad {kicad:?}, ours {at:?} {:?}", c[1], c[3], ours.as_ref().err()) }
        let (Ok(s), Some(_), Some(end)) = (ours, kicad, c[5].as_array()) else { continue };
        tried += 1;
        let kicad = end.get(2).and_then(two);
        let to = spot(end.get(1).unwrap_or(&end[0]));
        let leg = PairLeg::new(s.layer.clone(), s.at);
        let at = doc.pair_lead(&s.nets, &leg, sizes(&s), to, spot(&end[0]), true, Way::Free, 0.5, None).unwrap().end;
        if same(at, kicad) { ends += 1 } else { println!("note: {i} end {} {end:?}: KiCad {kicad:?}, ours {at:?}", s.layer) }
    }
    println!("fill: pairs: {starts} of {} starts and {ends} of {tried} ends as in KiCad", clicks.len());
}

/// Where the two vias at the end of a pair go, against recordings of KiCad: `[number, layer, start, its grid, end, its grid or
/// snapped place, places found or null, middle of the vias, vias, optional saved-pair flag]`.
#[test]
#[ignore = "takes a board and clicks recorded in KiCad"]
fn vias_of_pairs_go_where_kicads_do() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let clicks = std::fs::read_to_string(std::env::var_os("KICAD_TEST_CLICKS").unwrap()).unwrap();
    let clicks: Vec<Vec<serde_json::Value>> = serde_json::from_str(&clicks).unwrap();
    let spot = |v: &serde_json::Value| -> XY { [v[0].as_f64().unwrap(), v[1].as_f64().unwrap()] };
    for (name, way) in [("free", Way::Free), ("shove", Way::Shove)] {
        let (mut same, mut tried, mut snapped, mut on) = (0, 0, 0, 0);
        let mut reference_fits = 0;
        let mut outcomes = 0;
        let (mut spacing, mut both, mut clear, mut clear_both) = (0, 0, 0, 0);
        for c in &clicks {
            let Some(vias) = c[8].as_array().map(|v| [spot(&v[0]), spot(&v[1])]) else { continue };
            let s = doc.pair_start_on(spot(&c[2]), Some(spot(&c[3])), c[1].as_str().unwrap(), 0.5)
                .unwrap_or_else(|e| panic!("recorded via pair {} failed to start: {e}", c[0]));
            let z = sizes(&s);
            let span = Span { ends: ["F.Cu", "B.Cu"].map(String::from), micro: false, size: z.via, drill: z.drill, stack: None };
            let leg = PairLeg::new(s.layer.clone(), s.at);
            // A recorded preview need not have been accepted. Check how many
            // reference pairs would fit on the unchanged board, before shoving.
            let fits = [0, 1].into_iter().any(|i| {
                s.nets.iter().enumerate().all(|(k, net)| doc.via_fits(net, vias[k ^ i], [z.width, z.via, z.drill], Some(&span)).unwrap())
            });
            reference_fits += usize::from(fits);
            let lead = doc.pair_lead(&s.nets, &leg, z, spot(&c[5]), spot(&c[4]), true, way, 0.5, Some(&span)).unwrap();
            if way == Way::Shove && c.len() > 9 {
                let saved = c[9].as_bool().expect("expected a saved-pair flag");
                assert_eq!(lead.clear && lead.end.is_some(), saved, "Shove placement at click {}", c[0]);
                outcomes += 1;
            }
            let ours = lead.end.map(middle);
            let theirs = middle(vias);
            let right = ours.is_some_and(|o| far(o, theirs) < 2.5e-6);
            // The recording has positions but no net labels. Compare both assignments.
            let matched = lead.end.is_some_and(|[a, b]| {
                spacing += usize::from((far(a, b) - far(vias[0], vias[1])).abs() < 2.5e-6);
                [0, 1].into_iter().any(|i| far(a, vias[i]) < 2.5e-6 && far(b, vias[1 - i]) < 2.5e-6)
            });
            both += usize::from(matched);
            clear += usize::from(lead.clear);
            clear_both += usize::from(lead.clear && matched);
            tried += 1;
            same += usize::from(right);
            if !c[6].is_null() {
                snapped += 1;
                on += usize::from(right);
            }
            if !matched {
                println!("note: {name} {}: KiCad {vias:?}, ours {:?}, clear {}", c[0], lead.end, lead.clear);
            }
        }
        assert!(tried > 0);
        if outcomes > 0 {
            assert_eq!(outcomes, tried, "partial saved-pair annotations");
            println!("fill: {outcomes} Shove decisions agree with the saved boards");
        }
        println!("fill: {name}: spacing {spacing}, both {both}, clear {clear}, clear and both {clear_both}, reference vias fit before shove {reference_fits}");
        println!("fill: vias: the middle of {same} of {tried} as in KiCad, {on} of {snapped} where it found a pair");
    }
}

#[test]
fn virtual_head_walks_by_the_strongest_force_but_returns_one_step() {
    let mut visits = vec![];
    let result = pushed_head([1., 2.], |p| {
        visits.push(p);
        match visits.len() {
            1 => Some((3, [0.1, 0.])),
            2 => Some((5, [0., 0.2])),
            3 => Some((7, [-0.2, 0.])),
            _ => Some((3, [0.5, 0.])),
        }
    });
    assert_eq!(visits.into_iter().map(snapped).collect::<Vec<_>>(), [[1., 2.], [1.1, 2.], [1.1, 2.2], [1.1, 2.4]]);
    assert_eq!(result, [1., 2.2]);
}

#[test]
fn virtual_head_uses_the_nearest_pad_edge_or_rounded_corner() {
    // A pair of 0.5 mm vias with 0.15 mm gap and 0.15 mm clearance.
    let reach = 0.575 + 0.15;
    let push = |at| pad_force(at, [1., 2.], 0.25, reach).map(snapped);
    assert_eq!(push([1.3, 0.]), None);
    assert_eq!(push([-1., 0.]), Some([-0.225, 0.]));
    assert_eq!(push([0., 0.7]), Some([0., 1.025]));
    assert_eq!(push([0.55, 1.15]), Some([0.285, 0.38]));
}

#[test]
#[ignore = "requires the real Blood library"]
fn shove_moves_both_vias_away_from_a_back_pad() {
    let mut doc = Doc::drawn_from(br#"(kicad_pcb (version 20260206) (generator "pcbnew")
        (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (2 "B.Cu" signal))
        (footprint "Test" (layer "B.Cu") (at 10 10) (uuid "40000000-0000-4000-8000-000000000001")
            (pad "1" smd roundrect (at 0 0 90) (size 1 0.5) (layers "B.Cu") (roundrect_rratio 0.2)
                (net "GND") (uuid "40000000-0000-4000-8000-000000000002"))))"#).unwrap();
    doc.refresh().unwrap();
    let nets = ["D+", "D-"].map(String::from);
    let sizes = PairSizes { width: 0.15, gap: 0.15, via: 0.5, drill: 0.3 };
    for (last, push) in [("B.Cu", true), ("In1.Cu", false)] {
        let span = Span { ends: ["F.Cu", last].map(String::from), micro: false, size: 0.5, drill: 0.3, stack: None };
        let ask = Ask { nets: &nets, layer: "F.Cu", sizes, span: Some(&span), before: &Before::default(), holes: [0.; 2] };
        let at = [9.5, 10.];
        let expected = if push { [10. - 0.25 - 0.575 - doc.rules.clearance(), 10.] } else { at };
        assert_eq!(doc.via_head(&ask, &span, at).unwrap(), snapped(expected));
        let same = ["GND", "D-"].map(String::from);
        let own = Ask { nets: &same, ..ask };
        assert_eq!(doc.via_head(&own, &span, at).unwrap(), at);
    }
}
