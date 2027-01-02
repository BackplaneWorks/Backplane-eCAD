use super::*;
use crate::engine::Document;

#[test]
fn a_late_place_is_found() {
    assert_eq!(heads(r#"(footprint "a (b)" (layer "F.Cu") (property "x\")" "(pad" (at 1 2)) (pad "1" (at 0 0)) ( at 5 6))"#), ["layer", "property", "pad", "at"]);
    for (part, late) in [
        (r#"(footprint "L" (at 1 2) (pad "1" (at 0 0)))"#, false),
        (r#"(footprint "L" (property "R" "1" (at 0 0)) (fp_line (start 0 0)) (at 1 2) (pad "1" (at 0 0)))"#, false),
        (r#"(footprint "L" (pad "1" (at 0 0)) (at 1 2))"#, true),
        (r#"(footprint "L" (barcode (at 0 0)) (transform (translate 1 2)))"#, true),
        (r#"(footprint "L" (pad "1" (at 0 0)))"#, false),
    ] {
        assert_eq!(placed_late(&heads(part)), late, "{part}");
    }
}

/// A board as an earlier version left it: the place last, a list of units, and a net by name on a board with numbers.
fn board(version: i64, late: bool, units: bool, net: &str) -> String {
    let place = "\n\t\t(at 50 60 90)";
    let units = if units { r#"(units (unit (name "A") (pins "1" "2")))"# } else { "" };
    let size = if late { "(at -1 0.5 120)" } else { "(at -1 0.5 90)" };
    format!(
        r#"(kicad_pcb (version {version}) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (net 0 "") (net 1 "GND")
	(footprint "L:A" (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000001"){}
		(property "Reference" "R1" (at 0 5 90) (layer "F.SilkS") (uuid "11111111-0000-4000-8000-000000000002") (effects (font (size 1 1) (thickness 0.15))))
		{units}(attr smd)
		(dimension (type aligned) (layer "F.SilkS") (uuid "11111111-0000-4000-8000-000000000004") (pts (xy 1 1) (xy 4 1)) (height 1.5) (format (prefix "") (suffix "") (units 3) (units_format 1) (precision 4)) (style (thickness 0.1) (arrow_length 1.27) (text_position_mode 0) (extension_height 0.58642) (extension_offset 0.5)) (gr_text "3" (at 2 -1.7 0) (layer "F.SilkS") (uuid "11111111-0000-4000-8000-000000000005") (effects (font (size 1 1) (thickness 0.15)))))
		(pad "1" smd rect {size} (size 3 1) (layers "F.Cu") {net} (uuid "11111111-0000-4000-8000-000000000003")){}
	)
)
"#,
        if late { "" } else { place },
        if late { place } else { "" },
    )
}

/// Saved as the person saves it, and open again.
fn saved(doc: &mut Document, file: &Path) -> String {
    let mut saving = doc.begin_save().unwrap().unwrap();
    saving.write().unwrap();
    doc.finish_save(saving).unwrap();
    let mut again = Document::open(file).unwrap();
    assert!(!again.dirty() && again.take_notice().is_none());
    fs::read_to_string(file).unwrap()
}

#[test]
#[ignore = "requires the real Blood library"]
fn footprints_of_an_earlier_version_are_put_right_when_opened() {
    let file = std::env::temp_dir().join(format!("late-places-{}.kicad_pcb", std::process::id()));
    for (version, late, units, net, told) in [
        (20260206, true, false, r#"(net "GND")"#, &["turns or moves"][..]),
        (20241229, true, false, r#"(net 1 "GND")"#, &["turns or moves"]),
        (20241229, false, true, r#"(net 1 "GND")"#, &["lists of units"]),
        (20241229, true, true, r#"(net "GND")"#, &["turns or moves", "lists of units", "They have one now"]),
        (20241229, false, true, r#"(net "NEW")"#, &["lists of units", "They have one now"]),
    ] {
        let text = board(version, late, units, net);
        fs::write(&file, &text).unwrap();
        let mut doc = Document::open(&file).unwrap();
        assert!(doc.dirty());
        let notice = doc.take_notice().unwrap();
        for all in ["turns or moves", "lists of units", "They have one now"] {
            assert_eq!(notice.contains(all), told.contains(&all), "{notice}");
        }
        let now = doc.text().unwrap();
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == text);
        doc.redo().unwrap();
        assert!(doc.text().unwrap() == now);
        let kept = saved(&mut doc, &file);
        assert!(kept == now);
        let part = sexpr::parse(&kept).unwrap().get("footprint").unwrap().clone();
        let names = heads(&kept[kept.find("(footprint").unwrap()..]).into_iter().take_while(|h| *h != "pad").map(String::from).collect::<Vec<_>>();
        assert!(names.contains(&"at".into()) && !names.contains(&"units".into()), "{names:?}");
        // The units of the dimension stay, and it comes along only when it was left behind.
        let dimension = part.get("dimension").unwrap();
        assert_eq!(dimension.get("format").unwrap().get("units").unwrap().arg(0), "3");
        assert_eq!(dimension.get("pts").unwrap().items()[1].arg(0) != "1", late, "{kept}");
        // The angle of a pad is that on the board.
        assert_eq!(part.get("pad").unwrap().get("at").unwrap().arg(2), if late { "120" } else { "90" });
        assert_eq!(kept.contains("(net \""), version > 20250000, "{kept}");
    }
    // Nothing is touched when nothing is wrong.
    for (version, units, net) in [(20260206, true, r#"(net "GND")"#), (20241229, false, r#"(net 1 "GND")"#), (20240108, false, r#"(net 1 "GND")"#)] {
        let text = board(version, false, units, net);
        fs::write(&file, &text).unwrap();
        let mut doc = Document::open(&file).unwrap();
        assert!(!doc.dirty() && doc.take_notice().is_none() && doc.text().unwrap() == text);
    }
    fs::remove_file(&file).unwrap();
}
