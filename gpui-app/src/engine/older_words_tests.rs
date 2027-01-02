use super::*;
use crate::engine::{Document, Edit};

#[test]
fn only_files_of_older_formats_have_other_words() {
    for (text, format) in [
        ("(kicad_pcb (version 20221018) (generator pcbnew))", Some(20221018)),
        ("(kicad_pcb\n\t(version 20240108))", Some(20240108)),
        ("(kicad_pcb (version 20250228))", None),
        ("(kicad_sch (version 20250114))", Some(20250114)),
        ("(kicad_sch (version 20250610))", None),
        // By the version that the file has, wherever it stands and whatever a text says.
        ("(kicad_pcb (version  20241229) (gr_text \"(version 20221018)\" (at 0 0)))", Some(20241229)),
        ("(kicad_pcb (generator pcbnew)\n(version\t20221018))", Some(20221018)),
        ("(kicad_pcb (version  20221018))", Some(20221018)),
        ("(kicad_sch (version \n20230121))", Some(20230121)),
        ("(kicad_pcb (gr_text \"x\" (at 0 0)))", None),
        ("(footprint \"A\" (version 20221018))", None),
    ] {
        assert_eq!(older_format(text), format, "{text}");
    }
}

fn saved(doc: &mut Document, file: &Path) -> String {
    let mut saving = doc.begin_save().unwrap().unwrap();
    saving.write().unwrap();
    doc.finish_save(saving).unwrap();
    assert!(!doc.dirty() && !doc.written_elsewhere());
    fs::read_to_string(file).unwrap()
}

#[test]
#[ignore = "requires the real Blood library"]
fn files_of_kicad_7_are_written_in_their_own_words() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.kicad_pcb");
    let board = |attr: &str, line: &str| {
        format!(
            r#"(kicad_pcb (version 20221018) (generator pcbnew) (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (37 "F.SilkS" user) (44 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (net 0 "")
	(footprint "L:A" (layer "F.Cu") (tstamp "11111111-0000-4000-8000-000000000002") (at 30 30) (attr {attr}) (fp_text reference "R1" (at 0 -2) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15))) (tstamp "11111111-0000-4000-8000-000000000021")))
	(gr_line (start 20 20) (end 30 20) (stroke (width 0.1) (type solid)) (layer "F.SilkS") ({line} "11111111-0000-4000-8000-000000000001"))
)
"#
        )
    };
    let clean = board("smd", "tstamp");
    // A healthy file is taken as it is, and what is drawn in it gets its words.
    fs::write(&file, &clean).unwrap();
    let mut doc = Document::open(&file).unwrap();
    assert!(!doc.dirty() && doc.take_notice().is_none() && doc.text().unwrap() == clean);
    doc.apply(&Edit::Text { layer: "F.SilkS".into(), at: [50., 60.], text: "(uuid \"x\")".into(), height: 1., pen: None }).unwrap();
    let now = saved(&mut doc, &file);
    let tree = sexpr::parse(&now).unwrap();
    let text = tree.get("gr_text").unwrap();
    assert!(text.get("uuid").is_none() && text.get("tstamp").is_some() && text.arg(0) == "(uuid \"x\")", "{now}");
    let mut again = Document::open(&file).unwrap();
    assert!(!again.dirty() && again.take_notice().is_none());
    let copy = dir.path().join("b.kicad_pcb");
    doc.save_copy(&copy).unwrap();
    assert!(fs::read_to_string(&copy).unwrap() == now);
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == clean);
    drop((doc, again));
    // One that an earlier version wrote, with a mark that KiCad 7 does not have.
    fs::write(&file, board("smd dnp", "uuid")).unwrap();
    let mut doc = Document::open(&file).unwrap();
    let notice = doc.take_notice().unwrap();
    assert!(doc.dirty() && notice.contains("KiCad 7 could not open this file") && notice.contains("R1"), "{notice}");
    let now = saved(&mut doc, &file);
    assert_eq!(sexpr::parse(&now).unwrap().compact(), sexpr::parse(&clean).unwrap().compact());
    let mut again = Document::open(&file).unwrap();
    assert!(!again.dirty() && again.take_notice().is_none());
}

#[test]
#[ignore = "requires the real Blood library"]
fn what_an_older_board_has_no_word_for_is_not_drawn() {
    use crate::editors::tools::Plate;
    let dir = tempfile::tempdir().unwrap();
    for (version, table) in [(20240108, false), (20241229, true), (20260206, true)] {
        let file = dir.path().join(format!("{version}.kicad_pcb"));
        fs::write(&file, format!(r#"(kicad_pcb (version {version}) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (net 0 ""))"#)).unwrap();
        let mut doc = Document::open(&file).unwrap();
        let mut draw = |what| doc.apply(&Edit::Plate { layer: "F.SilkS".into(), what, ends: [[50., 50.], [70., 60.]], text: "a".into(), height: 1., pen: 0.15, width: 0.1, cells: [2, 2] });
        assert_eq!((draw(Plate::Table).is_ok(), draw(Plate::Barcode).is_ok(), draw(Plate::TextBox).is_ok()), (table, version >= 20260206, true), "{version}");
        if version < 20260206 {
            assert!(draw(Plate::Barcode).unwrap_err().starts_with("A barcode cannot be on a board of an older format"));
        }
        let embedded = doc.put_sections("Embed files", &[sexpr::parse(r#"(embedded_files (file (name "a.txt") (type other) (data |a|) (checksum "0")))"#).unwrap()]);
        assert_eq!(embedded.is_ok(), version >= 20241229, "{embedded:?}");
        let text = doc.text().unwrap();
        let board = sexpr::parse(&text).unwrap();
        assert_eq!(board.get("gr_text_box").unwrap().get("knockout").is_some(), version >= 20260206);
    }
}

#[test]
#[ignore = "requires the real Blood library"]
fn a_save_that_puts_nothing_right_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let barcode = r#"(barcode (at 50 50 0) (layer "F.SilkS") (size 10 10) (text "a") (text_height 1) (type qr) (ecc_level L) (uuid "11111111-0000-4000-8000-000000000001"))"#;
    let files = r#"(embedded_files (file (name "a.txt") (type other) (data |a|) (checksum "0")))"#;
    for (version, item, told) in [(20221018, barcode, true), (20240108, barcode, true), (20241229, barcode, true), (20240108, files, true), (20240108, "", false), (20241229, files, false), (20260206, barcode, false)] {
        let file = dir.path().join(format!("{version}-{told}-{}.kicad_pcb", item.len()));
        let text = format!(r#"(kicad_pcb (version {version}) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (37 "F.SilkS" user) (44 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (net 0 "") {item})"#);
        fs::write(&file, &text).unwrap();
        let mut doc = Document::open(&file).unwrap();
        assert!(!doc.dirty(), "{version}");
        let notice = doc.take_notice();
        let (save, other) = (doc.begin_save().err(), doc.save_changed().err());
        for what in [&notice, &save, &other] {
            assert_eq!(what.is_some(), told, "{version} {item}: {what:?}");
            assert!(what.iter().all(|w| w.contains(if item == barcode { "barcodes" } else { "embedded files" })), "{what:?}");
        }
        assert!(fs::read_to_string(&file).unwrap() == text);
    }
    let sheet = dir.path().join("a.kicad_sch");
    for (version, told) in [(20231120, true), (20250114, false)] {
        fs::write(&sheet, format!(r#"(kicad_sch (version {version}) (generator "eeschema") (uuid "11111111-0000-4000-8000-000000000009") (paper "A4") (lib_symbols) {files})"#)).unwrap();
        let mut doc = Document::open(&sheet).unwrap();
        assert_eq!((doc.take_notice().is_some(), doc.begin_save().is_err(), doc.nothing_to_save().is_err()), (told, told, told), "{version}");
    }
}
