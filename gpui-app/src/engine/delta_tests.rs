use super::*;
use serde_json::json;
use std::collections::BTreeMap;

fn id(n: u64) -> Uuid {
    (0x2000_0000_0000_4000, 0x8000_0000_0000_0000 | n)
}
fn text(n: u64) -> String {
    super::super::uuid_text(id(n).0, id(n).1)
}
fn dice(seed: &mut u64, n: u64) -> u64 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (*seed >> 33) % n
}
/// What is different between two documents, by looking at all of both.
fn compared(a: &BTreeMap<u64, u64>, b: &BTreeMap<u64, u64>) -> [Vec<Uuid>; 2] {
    [
        b.keys().filter(|k| !a.contains_key(k)).map(|k| id(*k)).collect(),
        a.keys().filter(|k| !b.contains_key(k)).map(|k| id(*k)).collect(),
    ]
}

#[test]
fn steps_together_say_what_the_log_says_and_what_is_different() {
    for start in 1..60u64 {
        let mut seed = start;
        let mut docs = vec![(0..20).map(|n| (n, 0)).collect::<BTreeMap<u64, u64>>()];
        let (mut rows, mut kept) = (vec![], Deltas::default());
        kept.lose(0);
        for rev in 1..=30u64 {
            let mut doc = docs.last().unwrap().clone();
            let mut row = json!({ "revision": rev, "created": [], "modified": [], "deleted": [] });
            for n in (0..1 + dice(&mut seed, 5)).map(|_| dice(&mut seed, 30)).collect::<std::collections::BTreeSet<_>>() {
                let kind = match (doc.contains_key(&n), dice(&mut seed, 2)) {
                    (true, 0) => { doc.remove(&n); "deleted" }
                    (true, _) => { doc.insert(n, rev); "modified" }
                    (false, _) => { doc.insert(n, rev); "created" }
                };
                row[kind].as_array_mut().unwrap().push(text(n).into());
            }
            rows.push(row.clone());
            docs.push(doc);
            kept.push(Delta::read(&json!({ "lost": false, "revision": rev, "changes": [row] }), rev - 1).unwrap(), 10_000);
        }
        for from in 0..=30usize {
            let told = Delta::read(&json!({ "lost": false, "revision": 30, "changes": rows[from..] }), from as u64).unwrap();
            assert_eq!(*kept.since(from as u64).unwrap(), told, "seed {start} from {from}");
            let [added, removed] = compared(&docs[from], &docs[30]);
            assert_eq!((&told.added, &told.removed), (&added, &removed), "seed {start} from {from}");
            // All that differs is named. An item that was put back as it was may be named too.
            for (n, v) in &docs[from] {
                if docs[30].get(n).is_some_and(|now| now != v) {
                    assert!(told.changed.contains(&id(*n)), "seed {start} from {from}: {n}");
                }
            }
            assert!(told.touched().all(|i| told.touches(i)) && told.touched().count() == told.len());
        }
    }
}

#[test]
fn a_log_with_something_left_out_tells_nothing() {
    let row = |rev: u64| json!({ "revision": rev, "created": [], "modified": [text(1)], "deleted": [] });
    let log = |lost: bool, to: u64, rows: Vec<Value>| json!({ "lost": lost, "revision": to, "changes": rows });
    assert!(Delta::read(&log(false, 3, vec![row(2), row(3)]), 1).is_some());
    assert!(Delta::read(&log(true, 3, vec![row(2), row(3)]), 1).is_none(), "the engine forgot some");
    assert!(Delta::read(&log(false, 4, vec![row(2), row(3)]), 1).is_none(), "cut off at the end");
    assert!(Delta::read(&log(false, 3, vec![row(3)]), 1).is_none(), "a step is missing");
    assert!(Delta::read(&log(false, 0, vec![]), 1).is_none(), "from a later revision");
    assert_eq!(Delta::read(&log(false, 1, vec![]), 1).unwrap().len(), 0);
}

#[test]
fn what_is_kept_follows_from_any_revision_that_was_read() {
    let step = |from: u64, to: u64, added: &[u64], removed: &[u64]| Delta {
        from, to, added: added.iter().map(|n| id(*n)).collect(), removed: removed.iter().map(|n| id(*n)).collect(),
        undrawn: added.iter().map(|n| (id(*n), format!("head{n}"))).collect(), ..Delta::default()
    };
    let mut kept = Deltas::default();
    assert!(kept.since(0).is_none(), "nothing was read yet");
    kept.lose(4);
    kept.push(step(4, 6, &[1, 2], &[]), 100);
    kept.push(step(6, 7, &[], &[1]), 100);
    let all = kept.since(4).unwrap();
    assert_eq!((&all.added, &all.removed), (&vec![id(2)], &vec![]));
    assert!(all.made("head2") && !all.made("head1"), "the first is gone again");
    assert!(kept.since(5).is_none() && kept.since(3).is_none() && kept.since(8).is_none());
    assert_eq!(kept.since(7).unwrap().len(), 0);
    // One that does not go on from the last starts anew.
    kept.push(step(9, 10, &[3], &[]), 100);
    assert!(kept.since(6).is_none() && kept.since(9).is_some());
    // More than the document has is not worth keeping, but for the last step.
    kept.push(step(10, 11, &[4, 5, 6], &[]), 3);
    assert!(kept.since(9).is_none() && kept.since(10).is_some());
}

/// The text of every item that is there, by its id.
fn texts(doc: &super::super::Doc, ids: &std::collections::BTreeSet<Uuid>) -> BTreeMap<Uuid, Vec<u8>> {
    ids.iter().filter_map(|&(hi, lo)| {
        Some(((hi, lo), super::super::read(4096, |p, n, r| unsafe { super::super::api().kb_item_sexpr(doc.h, 0, hi, lo, p, n, r) }).ok()?))
    }).collect()
}

/// Whatever is done, what a step says is what is different in the document, and the scene, the texts of tracks and the
/// groups that go by it are what they would be if they were made from nothing.
#[test]
#[ignore = "requires the real Blood library"]
fn a_delta_is_what_is_different_after_any_edits() {
    use super::super::*;
    use crate::engine::{Edit, Session};
    let item = |n: u64| uuid_text(id(n).0, id(n).1);
    let mut board = String::from("(kicad_pcb (version 20260206) (generator \"pcbnew\") (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal) (5 \"F.SilkS\" user) (25 \"Edge.Cuts\" user))\n");
    for n in 0..40u64 {
        let (x, y) = (n % 8 * 5, n / 8 * 5);
        board += &match n % 4 {
            0 => format!("(footprint \"R\" (layer \"F.Cu\") (uuid \"{}\") (at {x} {y}) (pad \"1\" smd rect (at 0 0) (size 1 1) (layers \"F.Cu\") (net \"A\")))\n", item(n)),
            1 => format!("(segment (start {x} {y}) (end {} {y}) (width 0.2) (layer \"B.Cu\") (net \"A\") (uuid \"{}\"))\n", x + 3, item(n)),
            2 => format!("(via (at {x} {y}) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (net \"B\") (uuid \"{}\"))\n", item(n)),
            _ => format!("(gr_line (start {x} {y}) (end {} {y}) (stroke (width 0.1) (type solid)) (layer \"F.SilkS\") (uuid \"{}\"))\n", x + 2, item(n)),
        };
    }
    board += &format!("(zone (net \"B\") (layer \"B.Cu\") (uuid \"{}\") (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2) (fill yes (thermal_gap 0.2) (thermal_bridge_width 0.3)) (polygon (pts (xy 0 0) (xy 40 0) (xy 40 30) (xy 0 30))) (filled_polygon (layer \"B.Cu\") (pts (xy 0 0) (xy 40 0) (xy 40 30) (xy 0 30)))))\n", item(50));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.kicad_pcb");
    std::fs::write(&path, board).unwrap();
    for start in 1..6u64 {
        let mut seed = start;
        let mut doc = open_doc(&path).unwrap();
        let mut known: std::collections::BTreeSet<Uuid> = doc.items.iter().filter(|t| t.parent == KB_NONE).map(|t| (t.uuid_hi, t.uuid_lo)).collect();
        let mut docs = vec![(doc.rev, texts(&doc, &known))];
        let mut made = 0;
        for step in 0..60 {
            let live: Vec<u64> = doc.items.iter().zip(&doc.ids).filter(|(t, _)| t.parent == KB_NONE).map(|(_, id)| *id).collect();
            let some = 1 + dice(&mut seed, 6) as usize;
            let ids: Vec<u64> = (0..some).map(|_| live[dice(&mut seed, live.len() as u64) as usize]).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
            let all = live.clone();
            let center = [10., 10.];
            let done = match dice(&mut seed, 11) {
                0 | 1 => doc.apply("", &Edit::Move { ids, delta: [1.5, 0.5] }).is_ok(),
                2 => doc.apply("", &Edit::Move { ids: all, delta: [0., 1.] }).is_ok(),
                3 => doc.apply("", &Edit::Rotate { ids, center, degrees: 90. }).is_ok(),
                4 => doc.apply("", &Edit::Flip { ids, center, mirror: Default::default() }).is_ok(),
                5 => doc.apply("", &Edit::Delete { ids }).is_ok(),
                6 => doc.apply("", &Edit::Duplicate { ids, delta: [2., 2.], numbers: None }).is_ok(),
                7 => {
                    // Nothing of this is drawn.
                    made += 1;
                    let grid = format!("(grid_item (uuid \"{}\") (at {made} 1) (size 1 1))", item(1000 + made));
                    doc.commit_batch("", "Grid", board_edits::Batch { put: vec![sexpr::parse(&grid).unwrap()], ..Default::default() }).is_ok()
                }
                8 => doc.redo("").is_ok(),
                _ => doc.undo("").is_ok(),
            };
            if !done || docs.last().unwrap().0 == doc.rev {
                continue;
            }
            known.extend(doc.items.iter().filter(|t| t.parent == KB_NONE).map(|t| (t.uuid_hi, t.uuid_lo)));
            known.extend((1..=made).map(|n| id(1000 + n)));
            docs.push((doc.rev, texts(&doc, &known)));
            let now = &docs.last().unwrap().1;
            for (from, then) in &docs {
                let what = format!("seed {start} step {step}: {from} to {}", doc.rev);
                let d = doc.delta_since(*from).unwrap_or_else(|| panic!("{what}"));
                assert_eq!(d.added, now.keys().filter(|k| !then.contains_key(k)).copied().collect::<Vec<_>>(), "{what}: added");
                assert_eq!(d.removed, then.keys().filter(|k| !now.contains_key(k)).copied().collect::<Vec<_>>(), "{what}: removed");
                for (k, text) in then.iter().filter(|(k, text)| now.get(k).is_some_and(|n| n != *text)) {
                    assert!(d.changed.contains(k), "{what}: {} is another", String::from_utf8_lossy(text));
                }
                let grids: Vec<Uuid> = d.there().filter(|id| now[id].starts_with(b"(grid_item")).collect();
                assert_eq!(d.undrawn.iter().filter(|u| u.1 == "grid_item").map(|u| u.0).collect::<Vec<_>>(), grids, "{what}: undrawn");
                assert_eq!(d.undrawn.len(), grids.len(), "{what}: all else is drawn");
            }
            for t in doc.items.clone().iter().filter(|t| t.kind == KB_ITEM_TRACK) {
                assert_eq!(*doc.parsed_once(*t).unwrap(), doc.expression(*t).unwrap(), "seed {start} step {step}: text");
            }
            let scene = doc.scene.clone().unwrap();
            doc.refresh().unwrap();
            let whole = doc.scene.as_ref().unwrap();
            assert!(scene.items() == whole.items() && scene.boxes() == whole.boxes() && scene.nets == whole.nets, "seed {start} step {step}: scene");
        }
        assert!(docs.len() > 20 && made > 0, "seed {start}: too little was done, {} and {made}", docs.len());
    }
}
