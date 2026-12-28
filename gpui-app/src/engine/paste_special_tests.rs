use super::*;

fn footprint(name: &str, at: &str) -> String {
    format!(r#"(footprint "L:F" (at {at}) (property "Reference" "{name}" (at 0 0) (render_cache "x")) (pad "1" smd rect (at 0 0) (net 3 "GND")) (zone (net 3) (net_name "GND") (polygon)))"#)
}
fn names(clip: &str) -> Vec<String> {
    let mut whole = sexpr::parse(&format!("(clip {clip})")).unwrap();
    parts(&mut whole).filter(|n| matches!(n.key(), "footprint" | "symbol")).map(|n| reference(n)).collect()
}
#[test]
fn references_are_ordered_as_in_kicad() {
    use std::cmp::Ordering::*;
    for (a, b, o) in [("C2", "C10", Less), ("c2", "C2", Equal), ("R1", "C2", Greater), ("R1", "R1A", Less), ("R01", "R1", Equal), ("U1.2", "U1.10", Less)] {
        assert_eq!(in_order(a, b), o, "{a} {b}");
    }
}
#[test]
fn footprints_count_on_only_where_a_reference_is_taken() {
    let clip = format!("(kicad_pcb (version 20250610) {} {} {} {})", footprint("R10", "0 0"), footprint("R2", "1 1"), footprint("C7", "2 2"), footprint("REF**", "3 3"));
    let taken = || ["R2", "R3", "R10", "REF**"].map(String::from).to_vec();
    // R2 is first and takes R4. R10 has 11 free. C7 is free.
    assert_eq!(names(&for_board(&clip, References::Unique, false, taken()).unwrap()), ["R11", "R4", "C7", "REF**1"]);
    let kept = for_board(&clip, References::Keep, false, taken()).unwrap();
    assert_eq!(names(&kept), ["R10", "R2", "C7", "REF**"]);
    assert!(kept.contains("render_cache") && kept.contains("GND"));
    let clear = for_board(&clip, References::Clear, true, taken()).unwrap();
    assert_eq!(names(&clear), ["REF**"; 4]);
    assert!(!clear.contains("GND") && !clear.contains("(net") && !clear.contains("render_cache"));
}
#[test]
fn every_kind_of_item_loses_its_net_only_when_asked() {
    for kind in ["segment", "arc", "via", "zone", "gr_line", "gr_arc", "gr_circle", "gr_rect", "gr_poly", "gr_curve", "gr_text_box"] {
        let clip = format!(r#"(kicad_pcb ({kind} (start 0 0) (layer "F.Cu") (net "SIG")))"#);
        let read = |no_nets| for_board(&clip, References::Keep, no_nets, vec![]).unwrap();
        assert!(read(false).contains(r#"(net "SIG")"#), "{kind}");
        let clear = read(true);
        assert!(!clear.contains("SIG") && clear.contains(kind) && clear.contains("F.Cu"), "{kind}: {clear}");
    }
    // A drawing in a footprint.
    let clip = r#"(footprint "L:F" (fp_line (start 0 0) (layer "F.Cu") (net "SIG")))"#;
    assert!(!for_board(clip, References::Keep, true, vec![]).unwrap().contains("SIG"));
    assert!(for_board(clip, References::Keep, false, vec![]).unwrap().contains("SIG"));
}
#[test]
fn two_alike_go_from_the_bottom_up() {
    let clip = format!("(kicad_pcb {} {})", footprint("R1", "0 0"), footprint("R1", "0 5"));
    assert_eq!(names(&for_board(&clip, References::Unique, false, vec!["R1".into()]).unwrap()), ["R3", "R2"]);
    // Neither is on the board: both stay.
    assert_eq!(names(&for_board(&clip, References::Unique, false, vec![]).unwrap()), ["R1", "R1"]);
}
#[test]
fn symbols_carry_what_was_chosen_to_where_they_are_put_down() {
    let clip = r##"(lib_symbols (symbol "L:P" (power)))(symbol (lib_id "L:R") (uuid "00000000-0000-0000-0000-000000000001") (property "Reference" "R5" (at 0 0 0)) (instances (project "p" (path "/a" (reference "R5") (unit 1)))))(symbol (lib_id "L:P") (uuid "00000000-0000-0000-0000-000000000002") (property "Reference" "#PWR01" (at 0 0 0)))"##;
    let clear = for_sheet(clip, References::Clear).unwrap();
    assert_eq!(names(&clear), ["R?", "#PWR?"]);
    assert!(clear.contains(NOTE) && clear.contains(r#"(reference "R?")"#));
    let keep = for_sheet(clip, References::Keep).unwrap();
    assert_eq!(names(&keep), ["R5", "#PWR01"]);
    assert!(clipboard::Clip::parse(&keep).unwrap().as_written);
    let unique = for_sheet(&keep, References::Unique).unwrap();
    assert!(!clipboard::Clip::parse(&unique).unwrap().as_written);
    let (n, defs) = (sexpr::parse(r#"(symbol (lib_id "L:P") (property "Reference" "V1"))"#).unwrap(), [sexpr::parse(r#"(symbol "L:P" (power))"#).unwrap()]);
    assert!(always(&n, &defs) && !always(&n, &[]));
}
/// `KICAD_TEST_UNSEEN`: m2.kicad_sch has many parts and power symbols.
#[test]
#[ignore = "requires KICAD_TEST_UNSEEN and the real Blood library"]
fn a_sheet_gets_the_references_that_were_chosen() {
    let from = Path::new(&std::env::var("KICAD_TEST_UNSEEN").unwrap()).join("m2.kicad_sch");
    let dir = std::env::temp_dir().join(format!("special-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("m2.kicad_sch");
    fs::copy(from, &file).unwrap();
    let mut doc = Document::open(&file).unwrap();
    let read = |doc: &mut Document, ids: &[u64]| -> Vec<String> { names(&doc.copy_out(ids, [0.; 2]).unwrap()) };
    let all: Vec<u64> = {
        let scene = doc.scene().unwrap();
        let ids: BTreeSet<u64> = scene.items().iter().map(|i| i.id).collect();
        ids.into_iter().filter(|&id| doc.kind(id).is_ok_and(|k| k.0 == "symbol")).collect()
    };
    let was = read(&mut doc, &all);
    let whole = sexpr::parse(&fs::read_to_string(&file).unwrap()).unwrap();
    let copies = vec![(format!("/{}", whole.get("uuid").unwrap().arg(0)), 0)];
    let clip = doc.copy_out(&all, [0.; 2]).unwrap();
    for how in [References::Unique, References::Keep, References::Clear] {
        let text = doc.special_clip(&clip, how, false).unwrap();
        let numbers = Some(crate::editors::tools::Numbers { taken: was.clone(), copies: copies.clone(), ..Default::default() });
        let paste = Edit::Paste { text, from: [0.; 2], to: [500., 0.], numbers };
        // What hangs on the pointer says the same.
        let said: BTreeSet<String> = doc.ghost(std::slice::from_ref(&paste)).unwrap().iter().filter_map(|i| match &i.shape {
            Shape::Text(_, s, ..) | Shape::Strokes(_, _, _, s) => Some(s.clone()),
            _ => None,
        }).collect();
        let made = doc.apply(&paste).unwrap();
        let now = read(&mut doc, &made);
        assert_eq!(now.len(), was.len());
        for (a, b) in was.iter().zip(&now) {
            if a.starts_with('#') {
                assert!(!was.contains(b) && b.starts_with('#') && !b.ends_with('?'), "{how:?}: {a} {b}");
                continue;
            }
            match how {
                References::Unique => assert!(!was.contains(b) && !b.ends_with('?'), "{a} {b}"),
                References::Keep => assert_eq!(a, b),
                References::Clear => assert!(b.ends_with('?'), "{b}"),
            }
            assert!(said.contains(b) || how == References::Unique, "{how:?}: {b}");
        }
        doc.undo().unwrap();
    }
    fs::remove_dir_all(&dir).unwrap();
}
