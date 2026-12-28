use super::super::tests::{blank, set};
use super::*;
use core::prelude::v1::test;

#[test]
fn the_form_changes_only_what_it_shows() {
    let before: Keys = ["via/Hole", "common/Layer", "shape/Fill"].map(String::from).into();
    let mut f = blank(Kind::Matching);
    f.lay_out_matching("route", &before);
    f.settle();
    assert_eq!(f.matching(&before), before);
    set(&mut f, "Width", "yes");
    f.settle();
    let mut more = before.clone();
    more.insert("common/Line Width".into());
    assert_eq!(f.matching(&before), more);
    set(&mut f, ALL, "yes");
    f.settle();
    assert_eq!(matching::count("route", &f.matching(&before)), matching::offers("route").len());
    // One less, and the first tick goes by itself without taking the others along.
    set(&mut f, "Layer", "no");
    f.settle();
    assert!(!f.is(ALL) && f.is("Width"));
    set(&mut f, ALL, "yes");
    f.settle();
    set(&mut f, ALL, "no");
    f.settle();
    assert_eq!(f.matching(&before), before);
}

/// On the real engine: what each kind gives, one undo for all, and nothing at all when one refuses.
#[test]
#[ignore = "requires the real Blood library"]
fn properties_are_matched_on_a_board() {
    let id = |n: u32| format!("22222222-2222-4222-8222-2222222222{n:02}");
    let items = [
        format!(r#"(segment (start 0 0) (end 10 0) (width 0.4) (layer "F.Cu") (net "A") (uuid "{}"))"#, id(1)),
        format!(r#"(segment (start 0 5) (end 10 5) (width 0.2) (layer "B.Cu") (net "B") (uuid "{}"))"#, id(2)),
        format!(r#"(gr_line (start 0 8) (end 10 8) (stroke (width 0.1) (type dash)) (layer "B.Cu") (uuid "{}"))"#, id(3)),
        format!(r#"(via (at 20 0) (size 1.2) (drill 0.8) (layers "F.Cu" "B.Cu") (net "A") (uuid "{}"))"#, id(4)),
        format!(r#"(via (at 25 0) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "A") (uuid "{}"))"#, id(5)),
        format!(r#"(gr_text "one" (at 30 0) (layer "F.SilkS") (uuid "{}") (effects (font (size 2 2) (thickness 0.3) (bold yes)) (justify left)))"#, id(6)),
        format!(r#"(gr_text "two" (at 30 5) (layer "B.Cu") (uuid "{}") (effects (font (size 1 1) (thickness 0.15))))"#, id(7)),
        format!(r#"(gr_rect (start 40 0) (end 45 5) (stroke (width 0.3) (type dot)) (fill hatch) (layer "F.SilkS") (uuid "{}"))"#, id(8)),
        format!(r#"(gr_circle (center 50 5) (end 52 5) (stroke (width 0.1) (type solid)) (fill no) (layer "F.Fab") (uuid "{}"))"#, id(9)),
        format!(r#"(gr_text "wide" (at 30 20) (layer "F.SilkS") (uuid "{}") (effects (font (size 1 2) (thickness 0.2) (italic yes)) (justify right)))"#, id(10)),
        format!(r#"(dimension (type aligned) (layer "F.Fab") (uuid "{}") (pts (xy 10 40) (xy 30 40)) (height 4) (format (prefix "") (suffix "") (units 3) (units_format 0) (precision 4) (suppress_zeroes yes)) (style (thickness 0.1) (arrow_length 0.5) (text_position_mode 0) (arrow_direction outward) (extension_height 0.3) (extension_offset 0.2) (keep_text_aligned yes)) (gr_text "20" (at 20 40.55 0) (layer "F.Fab") (uuid "22222222-2222-4222-8222-222222222299") (effects (font (size 3 3) (thickness 0.45)))))"#, id(11)),
    ]
    .concat();
    let path = std::env::temp_dir().join(format!("match-{}.kicad_pcb", std::process::id()));
    std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (5 "F.SilkS" user) (35 "F.Fab" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {items})"#)).unwrap();
    let mut doc = Document::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let was = doc.text().unwrap();
    let ids: Vec<u64> = (1..=11).map(|n| doc.find(&id(n)).unwrap()).collect();
    let at = |n: usize| ids[n - 1];
    let is = |doc: &mut Document, n: usize, key: &str| doc.properties(at(n)).unwrap().into_iter().find(|p| p.0 == key).map(|p| p.1).unwrap_or_default();
    let mut on = matching::usual();
    on.insert("route/Layer".into());
    on.insert("common/Horizontal Justification".into());
    assert_eq!(edit(&mut doc, at(1), &[at(2)], &Keys::new()), Err(NONE.into()));
    for (from, to, same, kept) in [
        (1, vec![2, 3], vec!["Width"], vec![(3, "Layer", "B.Cu"), (3, "Line style", "dashed"), (2, "Layer", "F.Cu"), (2, "Net", "B")]),
        (4, vec![5], vec!["Size", "Drill"], vec![]),
        (5, vec![4], vec!["Size", "Drill"], vec![]),
        (6, vec![7], vec!["Layer", "Text width", "Text height", "Thickness", "Bold", "Aligned across"], vec![(7, "Text", "two")]),
        (8, vec![9], vec!["Layer", "Width", "Fill", "Line style"], vec![]),
        (3, vec![1], vec!["Width"], vec![(1, "Layer", "F.Cu")]),
        (10, vec![11], vec!["Layer", "Text width", "Text height", "Thickness", "Italic", "Aligned across"], vec![(11, "Line width", "0.1")]),
        (11, vec![10], vec!["Layer", "Text width", "Text height", "Thickness", "Italic", "Aligned across"], vec![(10, "Text", "wide")]),
    ] {
        let targets: Vec<u64> = to.iter().map(|&n| at(n)).collect();
        let edit = edit(&mut doc, at(from), &targets, &on).unwrap();
        assert!(doc.text().unwrap() == was, "asking changes nothing");
        doc.apply(&edit).unwrap();
        for n in to {
            for key in &same {
                assert_eq!(is(&mut doc, n, key), is(&mut doc, from, key), "{from} to {n}: {key}");
            }
        }
        for (n, key, value) in kept {
            assert_eq!(is(&mut doc, n, key), value, "{n} {key}");
        }
        assert!(super::edit(&mut doc, at(from), &targets, &on).is_err_and(|e| e.contains("already")));
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == was, "one step back from {from}");
        assert_eq!(doc.find(&id(from as u32)).unwrap(), at(from), "the source is still the same item");
    }    for key in ["common/Vertical Justification", "common/Knockout"] {
        for (from, to) in [(10, 11), (11, 10)] {
            assert!(edit(&mut doc, at(from), &[at(to)], &[key.to_string()].into()).is_err_and(|e| e == NONE || e.starts_with("Nothing to copy")), "{key} {from}");
        }
    }
    // Width and height go over one by one: the file has the height first.
    for (key, size) in [("common/Text Height", "(size 1 3)"), ("common/Text Width", "(size 3 2)")] {
        let edit = edit(&mut doc, at(10), &[at(11)], &[key.to_string()].into()).unwrap();
        doc.apply(&edit).unwrap();
        let text = doc.text().unwrap();
        let of = &text[text.find("(dimension").unwrap()..];
        assert!(of[of.find("(size").unwrap()..].starts_with(size), "{key}: {of}");
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == was);
    }
}

/// Bold makes the letters of a dimension wider, so they stand further off its bar. Only older files say how wide.
#[test]
#[ignore = "requires the real Blood library"]
fn bold_moves_the_text_of_a_dimension() {
    let id = |n: u32| format!("22222222-2222-4222-8222-2222222222{n:02}");
    for (version, pen) in [(20260206, "0.16"), (20260826, "0.1")] {
        let path = std::env::temp_dir().join(format!("match-bold-{version}-{}.kicad_pcb", std::process::id()));
        std::fs::write(&path, format!(r#"(kicad_pcb (version {version}) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
            (gr_text "bold" (at 30 20 0) (layer "F.SilkS") (uuid "{}") (effects (font (size 1 1) (thickness 0.2) (bold yes))))
            (dimension (type aligned) (layer "F.SilkS") (uuid "{}") (pts (xy 10 40) (xy 30 40)) (height 4) (format (prefix "") (suffix "") (units 3) (units_format 0) (precision 4) (suppress_zeroes yes)) (style (thickness 0.1) (arrow_length 0.5) (text_position_mode 0) (arrow_direction outward) (extension_height 0.3) (extension_offset 0.2) (keep_text_aligned yes)) (gr_text "20" (at 20 41.9 0) (layer "F.SilkS") (uuid "{}") (effects (font (size 2 2) (thickness 0.1))))))"#, id(1), id(2), id(3))).unwrap();
        let mut doc = Document::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let ids: Vec<u64> = (1..=2).map(|n| doc.find(&id(n)).unwrap()).collect();
        let edit = edit(&mut doc, ids[0], &[ids[1]], &["common/Bold".to_string()].into()).unwrap();
        doc.apply(&edit).unwrap();
        let text = doc.text().unwrap();
        let of = &text[text.find("(dimension").unwrap()..];
        assert!(of.contains("(at 20 41.84") && of.contains(&format!("(thickness {pen}) (bold yes)")), "{version}: {of}");
    }
}
