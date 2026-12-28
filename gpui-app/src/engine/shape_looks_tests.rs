use super::*;
use crate::editors::sexpr::parse;
use core::prelude::v1::test;

const NEW: i64 = 20260206;
fn after(text: &str, changes: &[(&str, &str)]) -> R<String> {
    let mut n = parse(text).unwrap();
    for (k, v) in changes {
        assert!(set(&mut n, k, v, NEW)?, "{k} is one of these");
    }
    Ok(n.compact())
}
fn say(text: &str) -> String {
    properties(&parse(text).unwrap()).into_iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
}

#[test]
fn a_shape_says_how_it_looks() {
    let rect = |more: &str, layer: &str| format!(r#"(gr_rect (start 0 0) (end 5 5) (stroke (width 0.1) (type dash_dot)) {more}{layer})"#);
    assert_eq!(say(&rect("(fill reverse_hatch) ", r#"(layer "F.SilkS")"#)), "Line style=dash-dot; Fill=reverse hatch");
    assert_eq!(say(&rect("(fill no) ", r#"(layers "F.Cu" "F.Mask") (solder_mask_margin 0.1)"#)), "Line style=dash-dot; Fill=none; Soldermask opening=yes; Soldermask margin=0.1");
    assert_eq!(say(&rect("", r#"(layer "B.Cu")"#)), "Line style=dash-dot; Fill=none; Soldermask opening=no");
    assert_eq!(say(&rect("", r#"(layer "In1.Cu")"#)), "Line style=dash-dot; Fill=none");
    // Not filled whatever the file says, and what older files mean without saying it.
    assert_eq!(say(r#"(gr_line (start 0 0) (end 5 5) (stroke (width 0.1) (type default)) (layer "F.SilkS"))"#), "Line style=solid");
    let poly = |layer: &str| format!(r#"(gr_poly (pts (xy 0 0) (xy 1 0) (xy 1 1)) (stroke (width 0.1) (type solid)) (layer "{layer}"))"#);
    assert!(say(&poly("F.SilkS")).ends_with("Fill=solid") && say(&poly("Edge.Cuts")).ends_with("Fill=none"));
    assert!(say(r#"(gr_circle (center 0 0) (end 5 5) (stroke (width 0) (type solid)) (layer "F.Fab"))"#).ends_with("Fill=solid"));
    assert_eq!(say(r#"(table (column_count 1) (border (external yes) (stroke (width 0.1) (type dot))) (separators (rows yes) (stroke (width 0.1) (type solid))))"#), "Border style=dotted; Separator style=solid");
    assert_eq!(say(r#"(segment (start 0 0) (end 5 5) (width 0.2) (layer "F.Cu"))"#), "");
}
#[test]
fn a_shape_gets_what_kicad_writes() {
    let was = r#"(gr_rect (start 0 0) (end 5 5) (stroke (width 0.1) (type default)) (layer "F.Cu") (uuid "a"))"#;
    assert_eq!(after(was, &[("Fill", "Cross-hatch"), ("Line style", "dashed")]).unwrap(), was.replace("default)) ", "dash)) (fill cross_hatch) "));
    assert_eq!(after(was, &[("Soldermask margin", "0.05")]).unwrap(), was.replace(r#"(layer "F.Cu")"#, r#"(layers "F.Cu" "F.Mask") (solder_mask_margin 0.05)"#));
    assert_eq!(after(was, &[("Soldermask margin", "0.05"), ("Soldermask opening", "no")]).unwrap(), was);
    assert_eq!(after(&was.replace("(layer", "(fill solid) (layer"), &[("Fill", "none")]).unwrap(), was.replace("(layer", "(fill none) (layer"));
    for (text, key, value) in [
        (was.replace("0.1", "0"), "Fill", "none"),
        (was.replace("gr_rect", "gr_line"), "Fill", "solid"),
        (was.replace("F.Cu", "In1.Cu"), "Soldermask opening", "yes"),
        (was.to_owned(), "Fill", "wavy"),
        (was.to_owned(), "Line style", "0.2"),
    ] {
        assert!(after(&text, &[(key, value)]).is_err(), "{text} {key} {value}");
    }
    let mut old = parse(was).unwrap();
    assert!(set(&mut old, "Fill", "hatch", 20241229).is_err() && set(&mut old, "Fill", "solid", 20241229).unwrap());
    assert!(!set(&mut old, "Width", "1", NEW).unwrap());
}

/// Set on the real engine, each is there when the item is asked again, and one undo gives the same bytes.
#[test]
#[ignore = "requires the real Blood library"]
fn shapes_change_their_looks_on_a_board() {
    use crate::editors::tools::Edit;
    let id = |n: u32| format!("22222222-2222-4222-8222-2222222222{n:02}");
    let shape = |n: u32, head: &str, end: &str| format!(r#"({head} (stroke (width 0.1) (type default)) {end} (layer "F.Cu") (uuid "{}"))"#, id(n));
    let items = [
        shape(1, "gr_rect (start 10 10) (end 20 20)", "(fill no)"),
        shape(2, "gr_circle (center 30 15) (end 33 15)", "(fill no)"),
        shape(3, "gr_poly (pts (xy 40 10) (xy 50 10) (xy 50 20))", "(fill yes)"),
        shape(4, "gr_line (start 10 30) (end 20 30)", ""),
        shape(5, "gr_arc (start 30 30) (mid 32 32) (end 34 30)", ""),
    ].concat();
    let path = std::env::temp_dir().join(format!("looks-{}.kicad_pcb", std::process::id()));
    std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {items})"#)).unwrap();
    let mut doc = Document::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let was = doc.text().unwrap();
    for n in 1..=5 {
        let item = doc.find(&id(n)).unwrap();
        for (key, value) in [("Fill", "hatch"), ("Fill", "none"), ("Line style", "dash-dot-dot"), ("Soldermask opening", "yes"), ("Soldermask margin", "-0.05")] {
            let has = |doc: &mut Document| doc.properties(item).unwrap().into_iter().find(|p| p.0 == key).map(|p| p.1);
            let Some(old) = has(&mut doc) else {
                assert!(key == "Fill" && n > 3 || key == "Soldermask margin", "{n} has {key}");
                continue;
            };
            if old == value { continue }
            doc.apply(&Edit::SetProperty { id: item, key: key.into(), value: value.into() }).unwrap();
            assert_eq!(has(&mut doc).as_deref(), Some(value), "{n} {key}");
            doc.undo().unwrap();
            assert!(doc.text().unwrap() == was, "{n} {key}");
        }
    }
}
