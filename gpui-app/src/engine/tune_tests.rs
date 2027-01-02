//! Nets made longer on real boards. How long they become is measured again on the board itself.
use super::*;
use crate::editors::pair::Two;
use std::time::Instant;

#[test]
fn an_arc_is_measured_along_its_curve() {
    let r = 2f64.sqrt() / 2.;
    assert!((arc([1., 0.], [r, r], [0., 1.]) - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
    assert!((arc([1., 0.], [-r, r], [0., -1.]) - 1.5 * std::f64::consts::PI).abs() < 1e-9);
    assert_eq!(arc([0., 0.], [1., 0.], [3., 0.]), 3.);
}

/// How far a place is from a run.
fn away_from([a, b]: Two, p: XY) -> f64 {
    let Some(way) = toward(a, b) else { return span(&[a, p]) };
    let on = plus(a, way, dot([p[0] - a[0], p[1] - a[1]], way).clamp(0., span(&[a, b])));
    span(&[on, p])
}
type Runs = BTreeMap<String, (f64, Two, String)>;
/// The longest straight track of each net, or of each pair where its other half runs beside it.
fn runs(whole: &Sexpr, pairs: bool) -> Vec<(String, (f64, Two, String))> {
    // Before KiCad 10 tracks name their net by number.
    let names: BTreeMap<String, String> = whole.all("net").map(|n| (n.arg(0), n.arg(1))).filter(|n| !n.1.is_empty()).collect();
    let mut all: BTreeMap<String, Vec<(Two, String)>> = BTreeMap::new();
    for s in whole.all("segment") {
        let net = s.get("net").map(|n| n.arg(0)).unwrap_or_default();
        let net = names.get(&net).cloned().unwrap_or(net);
        all.entry(net).or_default().extend(ends(s).map(|e| (e, s.get("layer").unwrap().arg(0))));
    }
    let mut out = Runs::new();
    for (net, own) in all.iter().filter(|o| !o.0.is_empty()) {
        let other = partner(net).filter(|p| p.1).and_then(|p| all.get(&p.0));
        for (one, layer) in own {
            let long = span(one);
            let beside = |o: &(Two, String)| o.1 == *layer && one.iter().all(|p| away_from(o.0, *p) < 0.6);
            if long > 4. && (!pairs || other.is_some_and(|o| o.iter().any(beside))) && out.get(net).is_none_or(|r| r.0 < long) {
                out.insert(net.clone(), (long, *one, layer.clone()));
            }
        }
    }
    let mut out: Vec<_> = out.into_iter().collect();
    out.sort_by(|a, b| b.1.0.total_cmp(&a.1.0));
    out
}

/// All tracks of a net together.
fn copper(text: &str, net: &str) -> f64 {
    let whole = sexpr::parse(text).unwrap();
    let id = whole.all("net").find(|n| n.arg(1) == net).map(|n| n.arg(0));
    let own = |t: &&Sexpr| t.get("net").is_some_and(|n| n.arg(0) == net || id.as_ref().is_some_and(|i| *i == n.arg(0)));
    let of = |k: &str| whole.all(k).filter(own).map(|t| {
        let [a, b] = ends(t).unwrap();
        t.xy("mid").map_or(span(&[a, b]), |m| arc(a, m, b))
    }).sum::<f64>();
    of("segment") + of("arc")
}

#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn nets_and_pairs_are_made_longer() {
    let board = PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap());
    let mut doc = Document::open(&board).unwrap();
    let before = doc.text().unwrap();
    let whole = sexpr::parse(&before).unwrap();
    for kind in [Kind::Single, Kind::Pair, Kind::Skew] {
        let (mut tuned, mut part, mut none, mut slow, mut points, mut edits) = (0, 0, 0, vec![], vec![], 0);
        let all = runs(&whole, kind != Kind::Single);
        for (net, (_, [a, b], layer)) in all.iter().take(30) {
            let mut spec = TuneSpec { kind, ..TuneSpec::default() };
            let began = Instant::now();
            let start = doc.tune_start(*a, layer, 0.01, &spec).unwrap().unwrap();
            points.push(began.elapsed().as_secs_f64() * 1e3);
            assert!(start.net == *net && start.why.is_none(), "{net} {start:?}");
            spec.now_mut().target = ((start.now + 2.5) * 1e6).round() / 1e6;
            spec.now_mut().over = true;
            let began = Instant::now();
            let lead = doc.tune_lead(&start, *b, &spec).unwrap();
            slow.push(began.elapsed().as_secs_f64() * 1e3);
            assert!(doc.text().unwrap() == before || edits > 0);
            if lead.why.is_some() || lead.bends == 0 {
                none += 1;
                let edit = Edit::Tune { track: start.track, pattern: spec.pattern(tuning::DRAFT, start.from, *b).compact() };
                doc.apply(&edit).unwrap_err();
                continue;
            }
            if lead.reached() { tuned += 1 } else { part += 1 }
            assert!(!lead.runs.is_empty() && lead.goal.is_some_and(|g| (g - spec.now().target).abs() < 1e-6));
            let edit = Edit::Tune { track: start.track, pattern: spec.pattern(tuning::DRAFT, start.from, *b).compact() };
            let was = (edits < 8).then(|| copper(&doc.text().unwrap(), net));
            let ids = doc.apply(&edit).unwrap();
            edits += 1;
            // It is there, and as long as was said. What is inside a pad is measured straight, so meanders that start there count a little less.
            let placed = doc.tuning_at(&ids).unwrap().unwrap();
            assert_eq!((placed.kind, placed.meander.target), (kind, spec.now().target));
            let again = doc.tune_start(*a, layer, 0.01, &spec).unwrap().unwrap();
            let more = lead.then - lead.now;
            assert!(more > 0.05 && (lead.now - start.now).abs() < 1e-4 && (again.now - start.now - more).abs() < 0.3, "{net}: {} {} {lead:?}", start.now, again.now);
            // And by adding up the net's tracks, where that is no other net's.
            if let Some(was) = was.filter(|_| kind != Kind::Pair) {
                let text = doc.text().unwrap();
                if let Some(out) = std::env::var_os("KICAD_TEST_OUT").map(PathBuf::from).filter(|_| edits == 1) {
                    std::fs::write(out.join(format!("tune_one_{kind:?}.kicad_pcb")), &text).unwrap();
                }
                let now = copper(&text, net);
                assert!((now - was - more).abs() < 1e-3, "{net}: {was} {now} {lead:?}");
            }
            assert!(!lead.reached() || (lead.then - spec.now().target).abs() < 0.11, "{net}: {lead:?}");
        }
        slow.sort_by(f64::total_cmp);
        points.sort_by(f64::total_cmp);
        println!("pointing ms {:.0} middle, {:.0} most", points.get(points.len() / 2).unwrap_or(&0.), points.last().unwrap_or(&0.));
        println!("tuned {kind:?}: {tuned} whole, {part} in part, {none} not of {}; ms {:.0} middle, {:.0} most", all.len(), slow.get(slow.len() / 2).unwrap_or(&0.), slow.last().unwrap_or(&0.));
        assert!(tuned > 0 || all.is_empty());
        if let Some(out) = std::env::var_os("KICAD_TEST_OUT").map(PathBuf::from) {
            std::fs::write(out.join(format!("tune_{kind:?}.kicad_pcb")), doc.text().unwrap()).unwrap();
        }
        for _ in 0..edits {
            doc.undo().unwrap();
        }
        assert!(doc.text().unwrap() == before);
    }
}

/// What is shown of a pattern is worked out on what is around it, and is what the board itself gives, also after an edit.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn what_is_shown_is_what_the_board_gives() {
    let mut doc = open_doc(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let path = doc.file.clone();
    let whole = sexpr::parse(&decode_snapshot(doc.render().unwrap()).unwrap()).unwrap();
    for kind in [Kind::Single, Kind::Pair, Kind::Skew] {
        let all = runs(&whole, kind != Kind::Single);
        let (mut same, mut times) = (0, [vec![], vec![], vec![]]);
        // Some from all lengths.
        for (net, (_, [a, b], layer)) in all.iter().step_by((all.len() / 12).max(1)) {
            let mut spec = TuneSpec { kind, ..TuneSpec::default() };
            let began = Instant::now();
            let start = Doc::tune_start(&mut doc, &path, *a, layer, 0.01, &spec).unwrap().unwrap();
            times[0].push(began.elapsed().as_secs_f64() * 1e3);
            let on = doc.stable.iter().find(|s| *s.1 == start.track).map(|s| *s.0).unwrap();
            let at = xy(doc.get(start.track).unwrap().at_x, doc.get(start.track).unwrap().at_y);
            assert_eq!((start.now, start.why.clone()), doc.tune_now(start.track, at, &spec).unwrap(), "{net}");
            (spec.now_mut().target, spec.now_mut().over) = (start.now + 2.5, true);
            for part in [0.3, 0.7, 1.] {
                let to = [a[0] + (b[0] - a[0]) * part, a[1] + (b[1] - a[1]) * part];
                let pattern = spec.pattern(tuning::DRAFT, start.from, to);
                let began = Instant::now();
                let small = Beside::find(doc.h, doc.rev, net, layer, room(&spec)).expect("kept since the start").lead(&start, on, &pattern).unwrap();
                times[1].push(began.elapsed().as_secs_f64() * 1e3);
                let began = Instant::now();
                assert_eq!(small, doc.tune_lead(&start, &pattern).unwrap(), "{net}");
                times[2].push(began.elapsed().as_secs_f64() * 1e3);
                same += usize::from(small.bends > 0);
            }
        }
        for (what, t) in ["hover", "shown", "on the board"].iter().zip(&mut times) {
            t.sort_by(f64::total_cmp);
            println!("{kind:?} {what}: ms {:.1} middle, {:.1} most", t.get(t.len() / 2).unwrap_or(&0.), t.last().unwrap_or(&0.));
        }
        println!("{kind:?}: {same} with meanders of {}", times[1].len());
    }
    // Another revision has other surroundings.
    let id = doc.ids[doc.items.iter().position(|t| t.kind == KB_ITEM_VIA).unwrap()];
    let rev = doc.rev;
    Session::apply(&mut doc, "", &Edit::Move { ids: vec![id], delta: [1., 0.] }).unwrap();
    assert!(doc.rev > rev && BESIDE.lock().unwrap().iter().all(|b| b.rev <= rev));
}

#[test]
fn the_widest_clearance_is_of_classes_and_rules() {
    assert_eq!(widest("", ""), 0.2);
    let project = r#"{"net_settings":{"classes":[{"clearance":0.1},{"clearance":0.6,"track_width":3.0}]}}"#;
    assert_eq!(widest(project, ""), 0.6);
    assert_eq!(widest(project, "(rule hv (constraint clearance (min 1.5mm)))"), 1.5);
    assert!((widest(project, "(rule hv (constraint clearance (min 100mil)))") - 2.54).abs() < 1e-9);
    assert_eq!(widest("", "(min 80mm)"), WIDE);
}
