use super::*;
use crate::editors::sexpr::parse;
use crate::engine::{Document, Edit, blood::board_edits::NEW_NET};
use std::{collections::BTreeSet, fs};

#[test]
fn names_become_the_numbers_of_the_board() {
    let mut codes = Codes { of: HashMap::from([(String::new(), 0), ("A".into(), 1), ("3".into(), 3)]), used: HashSet::from([0, 1, 3]), next: 1, added: vec![] };
    for (from, to) in [
        (r#"(segment (net "A"))"#, "(segment (net 1))"),
        (r#"(segment (net "B"))"#, "(segment (net 2))"),
        // A name made of digits is a name, a number is left alone.
        (r#"(via (net "3"))"#, "(via (net 3))"),
        ("(via (net 7))", "(via (net 7))"),
        (r#"(gr_line (net "C"))"#, "(gr_line (net 4))"),
        (r#"(zone (net "B") (layer "F.Cu"))"#, r#"(zone (net 2) (net_name "B") (layer "F.Cu"))"#),
        (r#"(zone (net "") (layer "F.Cu"))"#, r#"(zone (net 0) (net_name "") (layer "F.Cu"))"#),
        (
            r#"(footprint "L:P" (pad "1" (net "B")) (pad "2" (net "")) (pad "3" (net 1 "A")) (fp_line (net "A")) (zone (net "A")))"#,
            r#"(footprint "L:P" (pad "1" (net 2 "B")) (pad "2") (pad "3" (net 1 "A")) (fp_line (net 1)) (zone (net 1) (net_name "A")))"#,
        ),
        (r#"(variants (net "X"))"#, r#"(variants (net "X"))"#),
    ] {
        let mut n = parse(from).unwrap();
        codes.number(&mut n);
        assert_eq!(n.compact(), parse(to).unwrap().compact());
    }
    assert_eq!(codes.added, [(2, "B".to_string()), (4, "C".to_string())]);
}

/// Every kind of copper gets new nets on a board that lists its nets, only the empty one, or none.
/// With `KICAD_TEST_NETS` the boards are left in that folder for KiCad 8 and 9 to open.
#[test]
#[ignore = "requires the real Blood library"]
fn a_board_with_numbered_nets_gets_new_ones() {
    let keep = std::env::var_os("KICAD_TEST_NETS").map(std::path::PathBuf::from);
    let folder = keep.clone().unwrap_or_else(|| std::env::temp_dir().join(format!("kb-netnum-{}", std::process::id())));
    fs::create_dir_all(&folder).unwrap();
    let id = |n: u8| format!(r#"(uuid "11111111-0000-4000-8000-00000000000{n}")"#);
    for version in [20240108u32, 20241229] {
        for (form, table, net, name) in [("none", "", 0, ""), ("empty", r#"(net 0 "")"#, 0, ""), ("one", r#"(net 0 "") (net 1 "A")"#, 1, "A")] {
            let pad = if net == 0 { String::new() } else { format!(r#"(net {net} "{name}")"#) };
            let text = format!(
                r#"(kicad_pcb (version {version}) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {table}
                (footprint "a:b" (layer "F.Cu") {} (at 40 50) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") {pad} {}))
                (segment (start 10 10) (end 20 10) (width 0.2) (layer "F.Cu") (net {net}) {}) (via (at 30 10) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net {net}) {})
                (zone (net {net}) (net_name "{name}") (layer "F.Cu") {} (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.25) (fill (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts (xy 50 10) (xy 60 10) (xy 60 20)))))"#,
                id(1), id(2), id(3), id(4), id(5)
            );
            let file = folder.join(format!("{version}-{form}.kicad_pcb"));
            fs::write(&file, text).unwrap();
            let mut doc = Document::open(&file).unwrap();
            let before = doc.text().unwrap();
            let all: BTreeSet<u64> = {
                let scene = doc.scene().unwrap();
                scene.items().iter().map(|i| i.id).chain(scene.pieces.iter().map(|p| p.1)).collect()
            };
            let ids: Vec<u64> = (2..=5u8).filter_map(|n| all.iter().copied().find(|i| doc.uuid(*i).is_ok_and(|u| u.ends_with(&format!("00000000000{n}"))))).collect();
            assert_eq!(ids.len(), 4);
            // Each its own net, then the first again with one that is there by now.
            for (i, id) in ids.iter().enumerate() {
                doc.apply(&Edit::SetProperty { id: *id, key: NEW_NET.into(), value: format!("N{i}") }).unwrap();
            }
            doc.apply(&Edit::SetProperty { id: ids[0], key: "Net".into(), value: "N1".into() }).unwrap();
            let after = doc.text().unwrap();
            let of = |doc: &mut Document, id: u64| doc.properties(id).unwrap().into_iter().find(|p| p.0 == "Net").unwrap().1;
            assert_eq!(ids.iter().map(|id| of(&mut doc, *id)).collect::<Vec<_>>(), ["N1", "N1", "N2", "N3"]);
            let board = parse(&after).unwrap();
            let listed: Vec<String> = board.all("net").map(|n| n.compact()).collect();
            for i in 0..4 {
                assert!(listed.contains(&format!(r#"(net {} "N{i}")"#, net + 1 + i)), "{form}: {listed:?}");
            }
            assert!(!after.contains(r#"(net ""#), "{after}");
            for _ in 0..5 {
                doc.undo().unwrap();
            }
            assert!(doc.text().unwrap() == before);
            for _ in 0..5 {
                doc.redo().unwrap();
            }
            assert!(doc.text().unwrap() == after);
            doc.save().unwrap();
            assert!(Document::open(&file).unwrap().text().unwrap() == after);
        }
    }
    if keep.is_none() {
        fs::remove_dir_all(&folder).unwrap();
    }
}

/// A track and a via that are drawn take the number of their net.
#[test]
#[ignore = "requires the real Blood library"]
fn what_is_drawn_has_the_number_of_its_net() {
    use crate::editors::tools::Leg;
    let keep = std::env::var_os("KICAD_TEST_NETS").map(std::path::PathBuf::from);
    let folder = keep.clone().unwrap_or_else(|| std::env::temp_dir().join(format!("kb-netdraw-{}", std::process::id())));
    fs::create_dir_all(&folder).unwrap();
    // Not for KiCad 8, whose copper layers have other numbers, which the router refuses.
    let version = 20241229;
    let pad = |n: u8, x: f64| format!(
        r#"(footprint "a:b" (layer "F.Cu") (uuid "11111111-0000-4000-8000-00000000001{n}") (at {x} 50) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 7 "GND") (uuid "11111111-0000-4000-8000-00000000002{n}")))"#
    );
    let file = folder.join(format!("{version}-drawn.kicad_pcb"));
    fs::write(&file, format!(
        r#"(kicad_pcb (version {version}) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (net 0 "") (net 7 "GND") {} {})"#,
        pad(1, 40.), pad(2, 50.)
    )).unwrap();
    let mut doc = Document::open(&file).unwrap();
    let leg = |layer: &str, points: Vec<[f64; 2]>| Leg { layer: layer.into(), points, arcs: vec![], width: None };
    let legs = vec![leg("F.Cu", vec![[40., 50.], [45., 50.]]), leg("B.Cu", vec![[45., 50.], [45., 55.]])];
    doc.apply(&Edit::Route { legs, vias: vec![[45., 50.]], spans: vec![], width: 0.2, via_size: 0.6, via_drill: 0.3, keep_loops: false, shove: false }).unwrap();
    doc.save().unwrap();
    let text = doc.text().unwrap();
    let board = parse(&text).unwrap();
    assert!(board.all("segment").chain(board.all("via")).count() >= 3, "{text}");
    assert!(board.all("segment").chain(board.all("via")).all(|n| n.get("net").unwrap().compact() == "(net 7)"), "{text}");
    assert_eq!(board.all("net").count(), 2);
    if keep.is_none() {
        fs::remove_dir_all(&folder).unwrap();
    }
}

/// Both ways to make a microvia stack are refused where the format has none, and the board stays as it is.
#[test]
#[ignore = "requires the real Blood library"]
fn an_older_board_gets_no_microvia_stack() {
    use crate::editors::via_stacks::Stack;
    let folder = std::env::temp_dir().join(format!("kb-oldstack-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("s.kicad_pcb");
    for (version, net, can) in [(20241229u32, "1", false), (20260206, r#""A""#, false), (20260829, r#""A""#, false), (20260830, r#""A""#, true)] {
        let table = if can || net != "1" { "" } else { r#"(net 0 "") (net 1 "A")"# };
        let via = |n: u8, a: &str, b: &str| format!(r#"(via micro (at 30 10) (size 0.3) (drill 0.1) (layers "{a}" "{b}") (net {net}) (uuid "11111111-0000-4000-8000-00000000000{n}"))"#);
        fs::write(&file, format!(
            r#"(kicad_pcb (version {version}) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal)) (setup (pad_to_mask_clearance 0)) {table} {} {})"#,
            via(1, "F.Cu", "In1.Cu"), via(2, "In1.Cu", "In2.Cu")
        )).unwrap();
        let mut doc = Document::open(&file).unwrap();
        let before = doc.text().unwrap();
        let ids: Vec<u64> = doc.scene().unwrap().items().iter().map(|i| i.id).collect::<BTreeSet<_>>().into_iter().filter(|&i| doc.uuid(i).is_ok()).collect();
        assert_eq!(ids.len(), 2);
        let stack = Stack { ends: ["F.Cu".into(), "In2.Cu".into()], size: 0.3, drill: 0.1, hops: vec![[10., 10.]], ..Stack::default() };
        for edit in [Edit::StackFrom { ids }, Edit::Stack { stack, net: "A".into(), was: None, ids: vec![] }] {
            match doc.apply(&edit) {
                Ok(_) => assert!(can),
                Err(e) => assert!(!can && e.contains("older format"), "{version}: {e}"),
            }
        }
        assert_eq!(doc.text().unwrap() == before, !can);
    }
    fs::remove_dir_all(&folder).unwrap();
}

/// A board that an earlier version wrote names into has numbers again once it is saved, with and without its list.
#[test]
#[ignore = "requires the real Blood library"]
fn a_board_with_names_among_its_numbers_is_mended_by_saving() {
    let keep = std::env::var_os("KICAD_TEST_NETS").map(std::path::PathBuf::from);
    let folder = keep.clone().unwrap_or_else(|| std::env::temp_dir().join(format!("kb-netmend-{}", std::process::id())));
    fs::create_dir_all(&folder).unwrap();
    for (form, table, gnd) in [("one", r#"(net 0 "") (net 7 "GND")"#, 7), ("none", "", 1)] {
        let file = folder.join(format!("20241229-mended-{form}.kicad_pcb"));
        fs::write(&file, format!(
            r#"(kicad_pcb (version 20241229) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {table}
            (footprint "a:b" (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000001") (at 40 50) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "GND") (uuid "11111111-0000-4000-8000-000000000002")))
            (segment (start 40 50) (end 45 50) (width 0.2) (layer "F.Cu") (net "GND") (uuid "11111111-0000-4000-8000-000000000003"))
            (via (at 45 50) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "GND") (uuid "11111111-0000-4000-8000-000000000004"))
            (gr_text "(net \"GND\")" (at 10 10) (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000005") (effects (font (size 1 1) (thickness 0.15)))))"#
        )).unwrap();
        let mut doc = Document::open(&file).unwrap();
        let before = doc.text().unwrap();
        doc.save().unwrap();
        let text = fs::read_to_string(&file).unwrap();
        let board = parse(&text).unwrap();
        for n in board.all("segment").chain(board.all("via")) {
            assert_eq!(n.get("net").unwrap().compact(), format!("(net {gnd})"));
        }
        assert_eq!(board.at(&["footprint", "pad", "net"]).unwrap().compact(), format!(r#"(net {gnd} "GND")"#));
        assert_eq!(board.all("net").filter(|n| n.arg(1) == "GND").count(), 1, "{text}");
        assert!(board.get("gr_text").unwrap().arg(0).contains("GND"));
        // Saving once more changes nothing, and it is one step.
        doc.save().unwrap();
        assert!(fs::read_to_string(&file).unwrap() == text);
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == before);
    }
    if keep.is_none() {
        fs::remove_dir_all(&folder).unwrap();
    }
}
