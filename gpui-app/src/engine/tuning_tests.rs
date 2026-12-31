use super::*;
use core::prelude::v1::test;

/// Two tracks of 30 mm side by side, each in three parts, with a pattern of KiCad's over the middle ones.
const HEAD: &str = r#"(kicad_pcb (version 20261031) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))"#;
fn id(n: u32) -> String {
    format!("00000000-0000-4000-8000-0000000000{n:02}")
}
fn board(folder: &Path, mode: &str) -> Document {
    let mut text = HEAD.to_owned();
    for (row, net) in [(10., "A_P"), (10.4, "A_N"), (20., "B")] {
        for (i, (a, b)) in [(0., 2.), (2., 28.), (28., 30.)].into_iter().enumerate() {
            let n = i as u32 + if net == "A_P" { 1 } else if net == "A_N" { 11 } else { 21 };
            text += &format!(r#"(segment (start {a} {row}) (end {b} {row}) (width 0.2) (layer "F.Cu") (net "{net}") (uuid "{}"))"#, id(n));
        }
    }
    let pair = mode == "diff_pair";
    let mate = if pair { "(base_line_coupled (pts (xy 2 10.4) (xy 28 10.4)))" } else { "" };
    let own = if pair { format!("\"{}\" \"{}\"", id(2), id(12)) } else { format!("\"{}\"", id(2)) };
    text += &format!(
        r#"(generated (uuid "{}") (type tuning_pattern) (name "Tuning Pattern") (layer "F.Cu") (base_line (pts (xy 2 10) (xy 28 10))) {mate} (corner_radius_percent 80) (end (xy 28 10)) (initial_side "right") (is_time_domain no) (last_diff_pair_gap 0.2) (last_netname "A_P") (last_status "too_short") (last_track_width 0.2) (last_tuning_length 30) (max_amplitude 1) (min_amplitude 0.2) (min_spacing 0.6) (origin (xy 2 10)) (override_custom_rules yes) (rounded yes) (single_sided no) (target_delay 1000000) (target_delay_max 1000000) (target_delay_min 0) (target_length 45) (target_length_max 45.1) (target_length_min 44.9) (target_skew 0) (target_skew_max 0.1) (target_skew_min -0.1) (tuning_mode "{mode}") (members {own})))"#,
        id(50)
    );
    let file = folder.join("t.kicad_pcb");
    fs::write(&file, text).unwrap();
    Document::open(&file).unwrap()
}
fn file(doc: &mut Document) -> Sexpr {
    sexpr::parse(&doc.text().unwrap()).unwrap()
}
/// How many tracks a net has, and whether they are all on one line.
fn tracks(doc: &mut Document, net: &str) -> (usize, bool) {
    let all = file(doc);
    let of: Vec<&Sexpr> = all.all("segment").chain(all.all("arc")).filter(|s| s.get("net").is_some_and(|n| n.arg(0) == net)).collect();
    (of.len(), of.iter().all(|s| s.xy("start").unwrap()[1] == s.xy("end").unwrap()[1] && s.key() == "segment"))
}

#[test]
#[ignore = "requires the real Blood library"]
fn a_tuning_pattern_is_rebuilt_and_deleted_real_engine() {
    let folder = tempfile::tempdir().unwrap();
    for (mode, own) in [("single", vec![2]), ("diff_pair", vec![2, 12])] {
        let mut doc = board(folder.path(), mode);
        let before = doc.text().unwrap();
        let ids: Vec<u64> = own.iter().map(|n| doc.find(&id(*n)).unwrap()).collect();
        let made = doc.apply(&Edit::Rebuild { ids }).unwrap();
        assert!(doc.take_kept().is_empty() && made.len() > 20, "{mode} {}", made.len());
        let n = file(&mut doc).all("generated").next().unwrap().clone();
        assert_eq!((n.get("last_status").unwrap().arg(0), n.get("members").unwrap().items().len() - 1), ("tuned".into(), made.len()));
        assert!(!tracks(&mut doc, "A_P").1 && tracks(&mut doc, "A_N").1 == (mode == "single") && tracks(&mut doc, "B") == (3, true));
        // Once more changes nothing. One track of it stands for all of it.
        let then = doc.text().unwrap();
        doc.apply(&Edit::Rebuild { ids: made[..1].to_vec() }).unwrap();
        assert_eq!(doc.text().unwrap(), then);
        // The pattern goes, and the line is there again. Undo is one step.
        doc.apply(&Edit::Delete { ids: made.clone() }).unwrap();
        assert!(file(&mut doc).all("generated").next().is_none());
        assert!(tracks(&mut doc, "A_P").1 && tracks(&mut doc, "A_N").1);
        doc.undo().unwrap();
        assert_eq!(sorted(&doc.text().unwrap()), sorted(&then));
        // With something else its tracks go like that.
        let other = doc.find(&id(22)).unwrap();
        let made: Vec<u64> = doc.apply(&Edit::Rebuild { ids: vec![made[0]] }).unwrap();
        doc.apply(&Edit::Delete { ids: made.iter().copied().chain([other]).collect() }).unwrap();
        assert_eq!((tracks(&mut doc, "A_P"), tracks(&mut doc, "B")), ((2, true), (2, true)));
        while doc.undo().is_ok() {}
        assert_eq!(sorted(&doc.text().unwrap()), sorted(&before));
    }
}
fn sorted(text: &str) -> Vec<String> {
    let mut all: Vec<String> = sexpr::parse(text).unwrap().items().iter().map(Sexpr::compact).collect();
    all.sort();
    all
}

#[test]
#[ignore = "requires the real Blood library"]
fn a_tuning_pattern_that_cannot_be_rebuilt_says_why_real_engine() {
    let folder = tempfile::tempdir().unwrap();
    let mut doc = board(folder.path(), "single");
    // The line it was made from is gone on one side.
    let text = doc.text().unwrap().replace("(xy 2 10) (xy 28 10)", "(xy 2 15) (xy 28 15)");
    let path = folder.path().join("lost.kicad_pcb");
    fs::write(&path, &text).unwrap();
    let mut doc = Document::open(&path).unwrap();
    let before = doc.text().unwrap();
    let ids = vec![doc.find(&id(2)).unwrap()];
    let why = doc.apply(&Edit::Rebuild { ids }).unwrap_err();
    assert!(why.contains("no longer join"), "{why}");
    assert_eq!(doc.text().unwrap(), before);
}

#[test]
#[ignore = "requires the real Blood library"]
fn a_tuning_pattern_is_drawn_and_changed_real_engine() {
    use crate::editors::{corners::{Figure, Grip}, tune::{Kind, TuneSpec}};
    let folder = tempfile::tempdir().unwrap();
    let mut doc = board(folder.path(), "single");
    let before = doc.text().unwrap();
    // On the net without a pattern.
    let mut spec = TuneSpec { kind: Kind::Single, ..TuneSpec::default() };
    spec.now_mut().target = 40.;
    let start = doc.tune_start([5., 20.02], "F.Cu", 0.1, &spec).unwrap().unwrap();
    assert_eq!((start.net.as_str(), start.now, start.from), ("B", 30., [5., 20.]));
    assert!(doc.tune_start([5., 25.], "F.Cu", 0.1, &spec).unwrap().is_none());
    // The pointer is below the line, where the first meander goes.
    let lead = doc.tune_lead(&start, [25., 22.], &spec).unwrap();
    assert!(lead.why.is_none() && lead.reached() && lead.bends > 3 && (lead.then - 40.).abs() < 0.1 && lead.goal == Some(40.), "{lead:?}");
    assert!(lead.runs.iter().any(|r| r.from[1] > 20.5) && lead.runs.iter().any(|r| r.mid.is_some()));
    assert!(doc.text().unwrap() == before);
    let ids = doc.apply(&Edit::Tune { track: start.track, pattern: spec.pattern(DRAFT, start.from, [25., 22.]).compact() }).unwrap();
    let whole = file(&mut doc);
    let made = whole.all("generated").find(|n| n.get("last_netname").unwrap().arg(0) == "B").unwrap();
    assert_eq!(made.get("origin").unwrap().xy("xy"), Some([5., 20.]));
    assert_eq!(made.get("end").unwrap().xy("xy"), Some([25., 20.]));
    assert!(made.get("uuid").unwrap().arg(0) != DRAFT && made.get("members").unwrap().items().len() == ids.len() + 1);
    // No other starts on it, and one that finds nothing to do is not left behind.
    let on = doc.tune_start([10., 20.], "F.Cu", 1., &spec).unwrap().unwrap();
    assert!(on.why.unwrap().contains("already"));
    let short = TuneSpec::default();
    let mut much = short;
    much.now_mut().target = 10.;
    let start = doc.tune_start([27., 20.], "F.Cu", 0.1, &much).unwrap().unwrap();
    let why = doc.apply(&Edit::Tune { track: start.track, pattern: much.pattern(DRAFT, start.from, [29., 20.]).compact() }).unwrap_err();
    assert!(why.contains("No tuning pattern added") && why.contains("too long"), "{why}");

    // By its points and by its form.
    let mut b = doc.tuning_box(&ids).unwrap().unwrap();
    assert!(doc.tuning_box(&ids[1..]).unwrap().is_none());
    let Figure::Tuning(moved) = Figure::Tuning(Box::new(b.clone())).moved(Grip::Point(1), [18., 20.]) else { panic!() };
    b = *moved;
    let lead = doc.retune_lead(&ids, &b.pattern()).unwrap();
    assert!(lead.runs.iter().all(|r| r.from[1] == 20. && r.to[1] == 20. || r.from[0] < 18.1), "{lead:?}");
    let ids = doc.apply(&Edit::Retune { ids: ids.clone(), pattern: b.pattern() }).unwrap();
    let placed = doc.tuning_at(&ids).unwrap().unwrap();
    assert_eq!((placed.node.get("end").unwrap().xy("xy"), placed.meander.target, placed.rule.as_str()), (Some([18., 20.]), 40., ""));
    let new = crate::editors::tune::Meander { target: 34., one_side: true, ..placed.meander };
    let ids = doc.apply(&Edit::Retune { ids: ids.clone(), pattern: placed.with(&new).compact() }).unwrap();
    assert_eq!(doc.tuning_at(&ids).unwrap().unwrap().meander, new);
    assert!(file(&mut doc).all("segment").filter(|s| s.get("net").unwrap().arg(0) == "B").all(|s| s.xy("start").unwrap()[1] > 19.99));
    let now = doc.tune_start([1., 20.], "F.Cu", 0.1, &spec).unwrap().unwrap().now;
    assert!((now - 34.).abs() < 0.1, "{now}");
    for _ in 0..3 {
        doc.undo().unwrap();
    }
    assert!(doc.text().unwrap() == before);
}

#[test]
#[ignore = "requires the real Blood library"]
fn a_rule_sets_the_length_of_a_new_pattern_real_engine() {
    use crate::editors::tune::TuneSpec;
    let folder = tempfile::tempdir().unwrap();
    drop(board(folder.path(), "single"));
    fs::write(folder.path().join("t.kicad_pro"), "{}").unwrap();
    fs::write(folder.path().join("t.kicad_dru"), "(version 1)\n(rule \"Long B\" (condition \"A.NetName == 'B'\") (constraint length (min 35mm) (opt 36mm) (max 37mm)))\n").unwrap();
    let mut doc = Document::open(&folder.path().join("t.kicad_pcb")).unwrap();
    let mut spec = TuneSpec::default();
    spec.now_mut().target = 50.;
    let start = doc.tune_start([5., 20.], "F.Cu", 0.1, &spec).unwrap().unwrap();
    let lead = doc.tune_lead(&start, [25., 21.], &spec).unwrap();
    assert_eq!((lead.goal, lead.rule.as_str(), lead.reached()), (Some(36.), "Long B", true));
    spec.now_mut().over = true;
    let lead = doc.tune_lead(&start, [25., 21.], &spec).unwrap();
    assert_eq!((lead.goal, lead.rule.as_str()), (Some(50.), ""));
}
