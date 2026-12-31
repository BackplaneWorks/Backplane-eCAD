use super::*;
use crate::editors::{sexpr::parse, tools::Edit};
use crate::engine::Document;
use core::prelude::v1::test;

fn copper(n: usize) -> Vec<String> {
    (0..n).map(|i| if i == 0 { "F.Cu".into() } else if i + 1 == n { "B.Cu".into() } else { format!("In{i}.Cu") }).collect()
}
fn after(text: &str, only: Option<usize>, to: Keep, layers: usize) -> String {
    let mut n = parse(text).unwrap();
    set(&mut n, only, to.word(), &copper(layers)).unwrap();
    n.compact()
}
fn via(kind: &str, from: &str, to: &str, own: &str) -> String {
    format!(r#"(via{kind} (at 1 2) (size 0.6) (drill 0.3) (layers "{from}" "{to}"){own} (net "A") (uuid "u"))"#)
}

#[test]
fn only_a_via_with_a_layer_between_its_ends_changes() {
    let less = |ends: &str| format!(" (remove_unused_layers yes) (keep_end_layers {ends}) (zone_layer_connections)");
    // Counted as they lie in the board: In2 and the back are next to each other on four layers.
    for (kind, from, to, layers, can) in [
        ("", "F.Cu", "B.Cu", 2, false),
        ("", "F.Cu", "B.Cu", 4, true),
        (" micro", "F.Cu", "In1.Cu", 4, false),
        (" blind", "In2.Cu", "B.Cu", 4, false),
        (" blind", "In1.Cu", "B.Cu", 4, true),
        (" buried", "In1.Cu", "In3.Cu", 6, true),
    ] {
        let was = via(kind, from, to, "");
        for (keep, own) in [(Keep::Outer, less("yes")), (Keep::Joined, less("no"))] {
            let new = after(&was, None, keep, layers);
            assert_eq!(new, if can { via(kind, from, to, &own) } else { was.clone() });
            assert_eq!(after(&new, None, Keep::All, layers), was);
            // The same rule holds for the way back.
            let held = via(kind, from, to, &own);
            assert_eq!(after(&held, None, Keep::All, layers) == was, can);
        }
    }
    let ends = via("", "F.Cu", "B.Cu", " (start_end_only yes) (zone_layer_connections)");
    assert_eq!(now(&parse(&ends).unwrap()), None);
    assert_eq!(after(&ends, None, Keep::Outer, 4), via("", "F.Cu", "B.Cu", &less("yes")));
    assert_eq!(after(&ends, None, Keep::All, 4), via("", "F.Cu", "B.Cu", ""));
    for alone in ["yes", "no"] {
        let half = via("", "F.Cu", "B.Cu", &format!(" (keep_end_layers {alone})"));
        assert_eq!(now(&parse(&half).unwrap()), None);
        assert_eq!(after(&half, None, Keep::Outer, 4), via("", "F.Cu", "B.Cu", &less("yes")));
        assert_eq!(after(&half, None, Keep::All, 4), via("", "F.Cu", "B.Cu", ""));
    }
    // Where a zone joins it is kept.
    let zone = via("", "F.Cu", "B.Cu", r#" (remove_unused_layers yes) (keep_end_layers yes) (zone_layer_connections "In1.Cu")"#);
    assert_eq!(after(&zone, None, Keep::Joined, 4), zone.replace("(keep_end_layers yes)", "(keep_end_layers no)"));
}

#[test]
fn a_part_means_its_pads_with_copper_in_the_hole() {
    let pad = |kind: &str, own: &str| format!(r#"(pad "1" {kind} circle (at 0 0) (size 2 2) (drill 1) (layers "*.Cu"){own} (net "A"))"#);
    let part = |own: [&str; 2]| format!(r#"(footprint "F" (layer "F.Cu") {} {} {} {})"#, pad("smd", ""), pad("thru_hole", own[0]), pad("np_thru_hole", ""), pad("thru_hole", own[1]));
    let (kept, less) = (" (remove_unused_layers no)", " (remove_unused_layers yes) (keep_end_layers yes) (zone_layer_connections)");
    // Also on two layers, unlike vias.
    assert_eq!(after(&part([kept, ""]), None, Keep::Outer, 2), part([less, less]));
    assert_eq!(after(&part([kept, kept]), Some(3), Keep::Outer, 4), part([kept, less]));
    assert_eq!(after(&part([kept, kept]), Some(0), Keep::Outer, 4), part([kept, kept]));
    assert_eq!(after(&part([less, less]), None, Keep::All, 4), part([kept, kept]));
    assert!(set(&mut parse("(segment)").unwrap(), None, "keep all", &copper(4)).is_err());
    assert!(set(&mut parse(&part(["", ""])).unwrap(), None, "x", &copper(4)).is_err());
}

/// On a real board: every ring there changes in one step, and undo gives the same bytes. With
/// KICAD_TEST_OUT the board is written once with the copper off and the zones filled.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn a_real_board_goes_without_and_back() {
    let mut doc = Document::open(std::path::Path::new(&std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let before = doc.text().unwrap();
    let start = std::time::Instant::now();
    let rings = doc.rings().unwrap();
    let read = start.elapsed();
    let all: BTreeSet<u64> = rings.iter().map(|r| r.item).collect();
    let change = |to: Keep| Edit::SetProperties { changes: all.iter().map(|id| (*id, KEY.to_owned(), to.word().to_owned())).collect() };
    let start = std::time::Instant::now();
    doc.apply(&change(Keep::Outer)).unwrap();
    println!("note: {} rings in {} items, read {read:?}, changed {:?}", rings.len(), all.len(), start.elapsed());
    let new = doc.rings().unwrap();
    assert!(new.len() == rings.len() && new.iter().all(|r| r.keep == Some(Keep::Outer)));
    assert!(new.iter().zip(&rings).all(|(a, b)| (a.item, a.pad) == (b.item, b.pad)));
    if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
        let fill = doc.start_fill().unwrap().run().unwrap();
        doc.finish_fill(None, fill).unwrap();
        std::fs::write(out, doc.text().unwrap()).unwrap();
        doc.undo().unwrap();
    }
    doc.undo().unwrap();
    assert!(before == doc.text().unwrap());
    // One pad by itself leaves the others of its part.
    if let Some(one) = rings.iter().find(|r| r.pad != 0 && r.keep != Some(Keep::Joined)) {
        doc.apply(&Edit::SetProperties { changes: vec![(one.pad, KEY.to_owned(), Keep::Joined.word().to_owned())] }).unwrap();
        let new = doc.rings().unwrap();
        let changed: Vec<u64> = new.iter().zip(&rings).filter(|(a, b)| a.keep != b.keep).map(|(a, _)| a.pad).collect();
        assert_eq!(changed, [one.pad]);
    }
}

/// Compare our Remove Unused Pads (Vias + Pads, Keep outside layers) against the file saved by
/// released KiCad 17.4's Unused Pads dialog on 4-layer `tinytapeout-demo.kicad_pcb`.
#[test]
#[ignore = "requires ROW68_KICAD174_DIR with unused_pads_tt.kicad_pcb and real Blood library"]
fn matches_released_kicad174_remove_unused_pads_on_tinytapeout() {
    let out_dir = PathBuf::from(std::env::var_os("ROW68_KICAD174_DIR").unwrap());
    let src_path = std::env::var_os("KICAD_REF").map_or("/usr/share/kicad".into(), PathBuf::from).join("demos/tiny_tapeout/tinytapeout-demo.kicad_pcb");
    let kicad_saved = out_dir.join("unused_pads_tt.kicad_pcb");

    let mut doc = Document::open(&src_path).unwrap();
    let rings = doc.rings().unwrap();
    let all: BTreeSet<u64> = rings.iter().map(|r| r.item).collect();
    let changes: Vec<(u64, String, String)> = all
        .iter()
        .map(|id| (*id, KEY.to_owned(), Keep::Outer.word().to_owned()))
        .collect();
    doc.apply(&Edit::SetProperties { changes }).unwrap();

    let ours_tree = parse(&doc.text().unwrap()).unwrap();
    let kicad_tree = parse(&std::fs::read_to_string(&kicad_saved).unwrap()).unwrap();

    let collect_vias = |tree: &Sexpr| -> BTreeMap<String, Option<Keep>> {
        tree.all("via")
            .filter_map(|v| {
                let u = v.get("uuid").or_else(|| v.get("tstamp"))?.arg(0);
                Some((u, now(v)))
            })
            .collect()
    };
    let collect_pads = |tree: &Sexpr| -> BTreeMap<(String, String), Option<Keep>> {
        let mut m = BTreeMap::new();
        for fp in tree.all("footprint") {
            let fpu = fp.get("uuid").or_else(|| fp.get("tstamp")).map(|u| u.arg(0)).unwrap_or_default();
            for (idx, p) in fp.all("pad").enumerate() {
                if p.arg(1) == "thru_hole" {
                    let key = p.get("uuid").map(|u| u.arg(0)).unwrap_or_else(|| format!("#{idx}"));
                    m.insert((fpu.clone(), key), now(p));
                }
            }
        }
        m
    };

    let ours_vias = collect_vias(&ours_tree);
    let kicad_vias = collect_vias(&kicad_tree);
    assert_eq!(ours_vias.len(), kicad_vias.len(), "via count mismatch");
    let via_diffs: Vec<_> = ours_vias
        .iter()
        .filter(|(u, k)| kicad_vias.get(*u) != Some(*k))
        .take(10)
        .map(|(u, k)| format!("via {u}: ours={k:?} kicad={:?}", kicad_vias.get(u)))
        .collect();
    assert!(via_diffs.is_empty(), "via unused-pad settings differ:\n{}", via_diffs.join("\n"));

    let ours_pads = collect_pads(&ours_tree);
    let kicad_pads = collect_pads(&kicad_tree);
    assert_eq!(ours_pads.len(), kicad_pads.len(), "thru_hole pad count mismatch");
    let pad_diffs: Vec<_> = ours_pads
        .iter()
        .filter(|(k, v)| kicad_pads.get(*k) != Some(*v))
        .take(10)
        .map(|(k, v)| format!("pad {k:?}: ours={v:?} kicad={:?}", kicad_pads.get(k)))
        .collect();
    assert!(pad_diffs.is_empty(), "pad unused-pad settings differ:\n{}", pad_diffs.join("\n"));

    eprintln!(
        "Row 68 Remove Unused Pads vs released KiCad 17.4 on tinytapeout-demo.kicad_pcb: {}/{} vias and {}/{} thru_hole pads matched",
        ours_vias.len(),
        ours_vias.len(),
        ours_pads.len(),
        ours_pads.len(),
    );
}
