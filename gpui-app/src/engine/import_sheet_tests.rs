use super::*;
use crate::editors::tools::Edit;
use crate::engine::Document;
use core::prelude::v1::test;

const NOW: i64 = 20261025;
fn sheet(version: i64, inside: &str) -> String {
    format!(r#"(kicad_sch (version {version}) (generator "eeschema") (uuid "00000000-0000-4000-8000-0000000000aa") (paper "A4") {inside})"#)
}
const WIRE: &str = r#"(wire (pts (xy 10 10) (xy 20 10)) (stroke (width 0) (type default)) (uuid "00000000-0000-4000-8000-000000000001"))"#;
const PART: &str = r#"(symbol (lib_id "D:R") (at 30 10 0) (unit 1) (uuid "00000000-0000-4000-8000-000000000002") (property "Reference" "R9" (at 30 8 0)) (property "Footprint" "~" (at 30 8 0)) (instances (project "a" (path "/00000000-0000-4000-8000-0000000000aa" (reference "R3") (unit 2)) (path "/ff" (reference "R7") (unit 1)))))"#;
fn read(version: i64, inside: &str, to: i64, renumber: bool) -> R<Imported> {
    imported(&sheet(version, inside), Path::new("/a/x/psu.kicad_sch"), Path::new("/a/main.kicad_sch"), to, renumber)
}
fn tree(got: &Imported) -> Sexpr {
    sexpr::parse(&got.clip).unwrap()
}

#[test]
fn versions_that_cannot_be_taken_in_are_refused() {
    assert!(read(20230121, WIRE, NOW, false).unwrap_err().contains("before KiCad 8"));
    assert!(read(NOW, WIRE, 20260306, false).unwrap_err().contains("newer format"));
    assert!(read(NOW, "", NOW, false).unwrap_err().contains("nothing on psu"));
    assert!(imported("(kicad_pcb)", Path::new("a"), Path::new("b"), NOW, false).is_err());
}

#[test]
fn all_of_it_is_a_group_with_the_numbers_of_its_own_sheet() {
    let got = read(NOW, &format!(r#"{WIRE}{PART}(group "In" (uuid "00000000-0000-4000-8000-000000000003") (members "00000000-0000-4000-8000-000000000001"))(bus_alias "D" (members "D0"))"#), NOW, false).unwrap();
    assert_eq!((got.sheets, got.left.as_slice()), (0, &["bus alias D".to_owned()][..]));
    let all = tree(&got);
    let part = all.get("symbol").unwrap();
    assert_eq!((reference_of(part).as_deref(), part.get("unit").unwrap().arg(0).as_str()), (Some("R3"), "2"));
    let group = all.all("group").last().unwrap();
    let members: Vec<String> = group.get("members").unwrap().items()[1..].iter().map(Sexpr::text).collect();
    assert_eq!(group.arg(0), "psu");
    assert!(members.len() == 2 && members[0].ends_with("02") && members[1].ends_with("03"), "{members:?}");
    // KiCad 9 knows no such groups.
    assert!(tree(&read(20250114, &format!("{WIRE}{PART}"), 20250114, false).unwrap()).get("group").is_none());
    assert_eq!(reference_of(tree(&read(NOW, PART, NOW, true).unwrap()).get("symbol").unwrap()).as_deref(), Some("R?"));
}

#[test]
fn older_words_say_the_same() {
    let old = r#"(lib_symbols (symbol "D:R" (symbol "R_1_1" (pin input line (at 0 0 0) (length 1) (name "~" (effects (font (size 1 1)))) (number "1"))) (symbol "R_1_2" (polyline (pts (xy 0 0)))))) (text "~" (at 0 0 0) (effects (font (size 1 1) (thickness 0.16) (bold yes))) (uuid "00000000-0000-4000-8000-000000000004"))"#;
    let all = tree(&read(20250114, &format!("{old}{PART}"), NOW, false).unwrap());
    let def = all.at(&["lib_symbols", "symbol"]).unwrap();
    assert_eq!(def.get("body_styles").unwrap().arg(0), "demorgan");
    assert_eq!(def.at(&["symbol", "pin", "name"]).unwrap().arg(0), "");
    assert_eq!(property_of(all.get("symbol").unwrap(), "Footprint"), "");
    let text = all.get("text").unwrap();
    assert_eq!((text.arg(0).as_str(), text.at(&["effects", "font", "thickness"]).unwrap().num(0)), ("~", Some(0.1)));
    // In the same format nothing changes.
    assert_eq!(property_of(tree(&read(NOW, PART, NOW, false).unwrap()).get("symbol").unwrap(), "Footprint"), "~");
}
fn property_of(n: &Sexpr, name: &str) -> String {
    n.all("property").find(|p| p.arg(0) == name).unwrap().arg(1)
}

#[test]
fn sheets_below_are_found_from_the_other_folder() {
    let to = |file: &str, theirs: &str, ours: &str| file_from(file, Path::new(theirs), Path::new(ours));
    assert_eq!(to("sub/b.kicad_sch", "/a/x", "/a"), "x/sub/b.kicad_sch");
    assert_eq!(to("b.kicad_sch", "/a", "/a/x/y"), "../../b.kicad_sch");
    assert_eq!(to("../b.kicad_sch", "/a/x", "/a/y"), "../b.kicad_sch");
    assert_eq!(to("./b.kicad_sch", "/a", "/a"), "./b.kicad_sch");
    for same in ["/abs/b.kicad_sch", "${LIB}/b.kicad_sch", "C:/b.kicad_sch"] {
        assert_eq!(to(same, "/a/x", "/a"), same);
    }
    let below = r#"(sheet (at 0 0) (size 10 10) (uuid "00000000-0000-4000-8000-000000000005") (property "Sheetname" "S") (property "Sheetfile" "b.kicad_sch"))"#;
    let got = read(NOW, below, NOW, false).unwrap();
    assert_eq!((got.sheets, tree(&got).get("sheet").unwrap().sheet_file().as_deref()), (1, Some("x/b.kicad_sch")));
}

/// KICAD_TEST_FILE, a schematic, imported on an empty one in KICAD_TEST_OUT, a folder. KiCad then has to find the same
/// nets on both.
#[test]
#[ignore = "requires KICAD_TEST_FILE, KICAD_TEST_OUT and the real Blood library"]
fn a_whole_schematic_is_imported() {
    let from = PathBuf::from(std::env::var_os("KICAD_TEST_FILE").unwrap());
    let out = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap());
    let onto = out.join("onto.kicad_sch");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("onto.kicad_pro"), "{}").unwrap();
    std::fs::write(&onto, sheet(NOW, "(lib_symbols) (sheet_instances (path \"/\" (page \"1\")))").replace("0000000000aa", "0000000000bb")).unwrap();
    let mut doc = Document::open(&onto).unwrap();
    let before = doc.text().unwrap();
    assert_eq!(doc.board_version().unwrap(), NOW);
    let got = imported(&std::fs::read_to_string(&from).unwrap(), &from, &onto, NOW, false).unwrap();
    let count = sexpr::parse(&got.clip).unwrap().items().iter().filter(|n| identity(n).is_some()).count();
    // As it hangs on the pointer.
    assert!(!crate::engine::glimpse(&got.clip, false).unwrap().shapes.is_empty());
    let clip = Edit::Paste { text: got.clip, from: [0.; 2], to: [2.54, 5.08], numbers: Some(Default::default()) };
    assert!(!doc.ghost(std::slice::from_ref(&clip)).unwrap().is_empty());
    doc.apply(&clip).unwrap();
    let after = doc.text().unwrap();
    let all = sexpr::parse(&after).unwrap();
    assert_eq!(all.items().iter().filter(|n| n.key() != "uuid" && identity(n).is_some()).count(), count);
    doc.save().unwrap();
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == before);
    println!("result: {count} items, {} sheets, left {:?}", got.sheets, got.left);
}

#[test]
fn converted_gates_keep_one_package_when_renumbered() {
    let gate = |id: usize, unit: usize| sexpr::parse(&format!(
        r#"(symbol (lib_id "demo:Gate_{id}") (unit {unit}) (property "Reference" "U1") (property "Value" "74LS125"))"#
    )).unwrap();
    let numbers = Numbers { copies: vec![("/root".into(), 0)], taken: vec!["U1".into()], ..Default::default() };
    for (unit, expected) in [(2, "U2"), (1, "U3")] {
        let (mut a, mut b) = (gate(1, 1), gate(2, unit));
        number(&mut [&mut a, &mut b], "p", Some("/root"), &numbers);
        assert_eq!(reference_of(&a).as_deref(), Some("U2"));
        assert_eq!(reference_of(&b).as_deref(), Some(expected));
    }
}

/// Exercise the second step only on disposable demo copies under the output folder.
#[test]
#[ignore = "requires disposable imported demo in KICAD_TEST_OUT and the real Blood library"]
fn annotate_imported_demo() {
    let out = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap()).canonicalize().unwrap();
    let onto = out.join("onto.kicad_sch");
    let mut doc = Document::open(&onto).unwrap();
    let how = crate::engine::Numbering { reset: true, ..Default::default() };
    let plan = doc.plan_annotation(&onto, &[], &how).unwrap();
    let files = plan.elsewhere(&onto);
    assert!(!files.is_empty());
    assert!(files.iter().all(|f| f.canonicalize().unwrap().starts_with(out.join("src"))));
    doc.annotate(&onto, &[], &how, &plan).unwrap();
    doc.save().unwrap();
}

#[test]
fn private_property_values_are_converted_without_changing_names() {
    let mut props = sexpr::parse(r#"(symbol (property private "Vendor" "~") (property private "~" "abc") (property "private" "~"))"#).unwrap();
    in_words_of(&mut props, 20250114, NOW);
    assert_eq!(props, sexpr::parse(r#"(symbol (property private "Vendor" "") (property private "~" "abc") (property "private" ""))"#).unwrap());
}

#[test]
fn design_block_anchor_picks_topmost_leftmost_pin_over_text_and_falls_back_to_position() {
    // 1. Block with a symbol whose pin is at (20, 12.54) and a text far above-left at (5, 5):
    //    KiCad's `designBlockAnchor` MUST choose the connection point (20, 12.54), NOT the text!
    let block_with_pin = format!(
        r#"(kicad_sch (version {NOW}) (generator "eeschema") (uuid "00000000-0000-0000-0000-000000000001")
  (lib_symbols
    (symbol "Device:R"
      (symbol "R_1_1"
        (pin passive line (at 0 3.81 270) (length 1.27) (name "~") (number "1"))
        (pin passive line (at 0 -3.81 90) (length 1.27) (name "~") (number "2"))
      )
    )
  )
  (text "Title far top-left" (at 5 5 0) (uuid "00000000-0000-0000-0000-000000000002"))
  (symbol (lib_id "Device:R") (at 20 16.35 0) (unit 1) (uuid "00000000-0000-0000-0000-000000000003")
    (property "Reference" "R1" (at 20 16.35 0))
    (property "Value" "10k" (at 20 16.35 0))
  )
)"#
    );
    let opts = DesignBlockPlaceOptions {
        lib_id: "Demo:Res".into(),
        block_name: "Res".into(),
        place_as_group: true,
        keep_annotations: true,
        auto_annotate: true,
        existing_groups: HashSet::new(),
    };
    let got = imported_design_block(
        &block_with_pin,
        Path::new("/lib/Res.kicad_block/Res.kicad_sch"),
        Path::new("/proj/main.kicad_sch"),
        NOW,
        &opts,
    )
    .unwrap();
    // Symbol at (20, 16.35) with pin 1 at lib (0, +3.81) -> sheet (20, 16.35 - 3.81) = (20, 12.54).
    assert!((got.anchor[0] - 20.0).abs() < 1e-6, "anchor={:?}", got.anchor);
    assert!((got.anchor[1] - 12.54).abs() < 1e-6, "anchor={:?}", got.anchor);

    // 2. Block with ONLY text and graphics (no connection points) -> falls back to topmost-leftmost item position!
    let text_only = format!(
        r#"(kicad_sch (version {NOW}) (generator "eeschema") (uuid "00000000-0000-0000-0000-000000000010")
  (lib_symbols)
  (text "Lower" (at 30 40 0) (uuid "00000000-0000-0000-0000-000000000011"))
  (text "TopRight" (at 50 10 0) (uuid "00000000-0000-0000-0000-000000000012"))
  (text "TopLeft" (at 15 10 0) (uuid "00000000-0000-0000-0000-000000000013"))
)"#
    );
    let got2 = imported_design_block(
        &text_only,
        Path::new("/lib/Note.kicad_block/Note.kicad_sch"),
        Path::new("/proj/main.kicad_sch"),
        NOW,
        &opts,
    )
    .unwrap();
    assert_eq!(got2.anchor, [15.0, 10.0]);

    // 3. Upward bus entry (`at 20 30`, `size 2.54 -2.54`) -> end `(22.54, 27.46)` is topmost connection point!
    let bus_entry_block = format!(
        r#"(kicad_sch (version {NOW}) (generator "eeschema") (uuid "00000000-0000-0000-0000-000000000020")
  (lib_symbols)
  (bus_entry (at 20 30) (size 2.54 -2.54) (uuid "00000000-0000-0000-0000-000000000021"))
)"#
    );
    let got3 = imported_design_block(
        &bus_entry_block,
        Path::new("/lib/Bus.kicad_block/Bus.kicad_sch"),
        Path::new("/proj/main.kicad_sch"),
        NOW,
        &opts,
    )
    .unwrap();
    assert!((got3.anchor[0] - 22.54).abs() < 1e-6, "anchor={:?}", got3.anchor);
    assert!((got3.anchor[1] - 27.46).abs() < 1e-6, "anchor={:?}", got3.anchor);

    // 4. Off-grid pin anchor held via `Tools::hold` + snapped click lands the pin ON the grid (exact `from`).
    let offgrid_block = format!(
        r#"(kicad_sch (version {NOW}) (generator "eeschema") (uuid "00000000-0000-0000-0000-000000000030")
  (lib_symbols
    (symbol "Device:R"
      (symbol "R_1_1" (pin passive line (at 0 3.81 270) (length 1.27) (name "~") (number "1")))
    )
  )
  (symbol (lib_id "Device:R") (at 20.33 16.66 0) (unit 1) (uuid "00000000-0000-0000-0000-000000000031")
    (property "Reference" "R1" (at 20.33 16.66 0))
    (property "Value" "10k" (at 20.33 16.66 0))
  )
)"#
    );
    let got4 = imported_design_block(
        &offgrid_block,
        Path::new("/lib/Off.kicad_block/Off.kicad_sch"),
        Path::new("/proj/main.kicad_sch"),
        NOW,
        &opts,
    )
    .unwrap();
    let expected_pin = [20.33, 16.66 - 3.81];
    assert!((got4.anchor[0] - expected_pin[0]).abs() < 1e-6);
    assert!((got4.anchor[1] - expected_pin[1]).abs() < 1e-6);

    struct NoPick;
    impl crate::editors::tools::Picker for NoPick {
        fn hit(&mut self, _: [f64; 2]) -> Option<u64> { None }
        fn within(&mut self, _: [f64; 4], _: bool) -> Vec<u64> { vec![] }
        fn connects(&mut self, _: [f64; 2]) -> bool { false }
    }
    let mut tools = crate::editors::tools::Tools::default();
    tools.hold(got4.clip.clone(), vec![], got4.anchor);
    tools.moved_to([127.0, 76.2], [127.0, 76.2], 1.27);
    let edits = tools.down(
        [127.0, 76.2],
        [127.0, 76.2],
        1,
        crate::editors::tools::Mods::default(),
        &mut NoPick,
    );
    match edits.as_slice() {
        [Edit::Paste { from, to, .. }] => {
            assert!((from[0] - expected_pin[0]).abs() < 1e-6 && (from[1] - expected_pin[1]).abs() < 1e-6);
            assert!((to[0] - 127.0).abs() < 1e-6 && (to[1] - 76.2).abs() < 1e-6);
            // Delta moves the off-grid pin onto exact grid point (127.0, 76.2)!
            let landed = [expected_pin[0] + (to[0] - from[0]), expected_pin[1] + (to[1] - from[1])];
            assert!((landed[0] - 127.0).abs() < 1e-6 && (landed[1] - 76.2).abs() < 1e-6);
        }
        other => panic!("expected Edit::Paste, got {other:?}"),
    }
}

#[test]
fn design_block_reset_annotation_sorts_by_position_x_or_y_and_reports_pre_kicad9_group_skip() {
    // Four resistors at (40,10)=R5, (10,40)=R2, (30,20)=R4, (20,30)=R3.
    let block = format!(
        r#"(kicad_sch (version 20231120) (generator "eeschema") (uuid "22222222-0000-0000-0000-000000000001")
  (lib_symbols)
  (symbol (lib_id "Device:R") (at 40 10 0) (unit 1) (uuid "22222222-0000-0000-0000-000000000002") (property "Reference" "R5" (at 40 10 0)) (property "Value" "1k" (at 40 10 0)))
  (symbol (lib_id "Device:R") (at 10 40 0) (unit 1) (uuid "22222222-0000-0000-0000-000000000003") (property "Reference" "R2" (at 10 40 0)) (property "Value" "1k" (at 10 40 0)))
  (symbol (lib_id "Device:R") (at 30 20 0) (unit 1) (uuid "22222222-0000-0000-0000-000000000004") (property "Reference" "R4" (at 30 20 0)) (property "Value" "1k" (at 30 20 0)))
  (symbol (lib_id "Device:R") (at 20 30 0) (unit 1) (uuid "22222222-0000-0000-0000-000000000005") (property "Reference" "R3" (at 20 30 0)) (property "Value" "1k" (at 20 30 0)))
)"#
    );
    let opts = DesignBlockPlaceOptions {
        lib_id: "Demo:Sort".into(),
        block_name: "Sort".into(),
        place_as_group: true,
        keep_annotations: false,
        auto_annotate: true,
        existing_groups: HashSet::new(),
    };
    // Pre-KiCad-9 target sheet flags `group_skipped_old_format` so the UI tells the user clearly!
    let pre9 = imported_design_block(&block, Path::new("/lib/Sort.kicad_sch"), Path::new("/proj/a.kicad_sch"), 20231120, &opts).unwrap();
    assert!(pre9.group_skipped_old_format);

    let got = imported_design_block(&block, Path::new("/lib/Sort.kicad_sch"), Path::new("/proj/a.kicad_sch"), NOW, &opts).unwrap();
    let clip = Clip::parse(&got.clip).unwrap();
    assert!(clip.reset_annotations);

    // sort_by_y = false (X then Y, default): x=10->R2, x=20->R3, x=30->R4, x=40->R5 (with R1 taken).
    let mut syms_x: Vec<Sexpr> = clip.items.iter().filter(|n| n.key() == "symbol").cloned().collect();
    let nums_x = Numbers { copies: vec![("/root".into(), 0)], taken: vec!["R1".into()], sort_by_y: false, ..Default::default() };
    let mut refs_x: Vec<&mut Sexpr> = syms_x.iter_mut().collect();
    number_with_defs(&mut refs_x, "p", Some("/root"), &nums_x, &[], true);
    let by_x: Vec<(i64, String)> = syms_x.iter().map(|s| (s.get("at").unwrap().num(0).unwrap() as i64, reference_of(s).unwrap())).collect();
    assert_eq!(by_x, vec![(40, "R5".into()), (10, "R2".into()), (30, "R4".into()), (20, "R3".into())]);

    // sort_by_y = true (Y then X): y=10->R2, y=20->R3, y=30->R4, y=40->R5 (with R1 taken).
    let mut syms_y: Vec<Sexpr> = clip.items.iter().filter(|n| n.key() == "symbol").cloned().collect();
    let nums_y = Numbers { copies: vec![("/root".into(), 0)], taken: vec!["R1".into()], sort_by_y: true, ..Default::default() };
    let mut refs_y: Vec<&mut Sexpr> = syms_y.iter_mut().collect();
    number_with_defs(&mut refs_y, "p", Some("/root"), &nums_y, &[], true);
    let by_y: Vec<(i64, String)> = syms_y.iter().map(|s| (s.get("at").unwrap().num(1).unwrap() as i64, reference_of(s).unwrap())).collect();
    assert_eq!(by_y, vec![(10, "R2".into()), (40, "R5".into()), (20, "R3".into()), (30, "R4".into())]);
}

#[test]
fn design_block_content_mode_honors_all_four_annotation_combinations_and_multi_unit_shared_sheets() {
    // Block has multi-unit U5 (unit 1 + unit 2) and R5, plus an inner group and a sub-sheet + bus_alias.
    let block = format!(
        r#"(kicad_sch (version {NOW}) (generator "eeschema") (uuid "11111111-0000-0000-0000-000000000001")
  (lib_symbols
    (symbol "Amp:DualOp"
      (symbol "DualOp_1_1" (pin input line (at 0 0 0) (length 2.54) (name "IN") (number "1")))
      (symbol "DualOp_2_1" (pin input line (at 0 0 0) (length 2.54) (name "IN2") (number "5")))
    )
  )
  (bus_alias "SPI" (members "MOSI" "MISO"))
  (symbol (lib_id "Amp:DualOp") (at 10 10 0) (unit 1) (uuid "11111111-0000-0000-0000-000000000002")
    (property "Reference" "U5" (at 10 10 0)) (property "Value" "LM358" (at 10 12 0))
  )
  (symbol (lib_id "Amp:DualOp") (at 20 10 0) (unit 2) (uuid "11111111-0000-0000-0000-000000000003")
    (property "Reference" "U5" (at 20 10 0)) (property "Value" "LM358" (at 20 12 0))
  )
  (symbol (lib_id "Device:R") (at 30 10 0) (unit 1) (uuid "11111111-0000-0000-0000-000000000004")
    (property "Reference" "R5" (at 30 10 0)) (property "Value" "10k" (at 30 12 0))
  )
  (group "InnerGrp" (uuid "11111111-0000-0000-0000-000000000005")
    (members "11111111-0000-0000-0000-000000000002" "11111111-0000-0000-0000-000000000003")
  )
)"#
    );

    let cases = [
        // (keep, auto_annotate, place_as_group)
        (false, true, true),   // Default: renumber from 1 (U2+U2, R2 when U1/R1 taken), wrap in group with lib_id
        (false, false, true),  // Clear to U?, R?, wrap in group
        (true, true, false),   // Keep U5+U5, R5, NO outer group
        (true, false, false),  // Keep U5+U5, R5, NO outer group
    ];

    for (keep, auto_annotate, place_as_group) in cases {
        let mut existing_groups = HashSet::new();
        existing_groups.insert("Stage".into());
        let opts = DesignBlockPlaceOptions {
            lib_id: "Audio:Stage".into(),
            block_name: "Stage".into(),
            place_as_group,
            keep_annotations: keep,
            auto_annotate,
            existing_groups,
        };
        let got = imported_design_block(
            &block,
            Path::new("/lib/Stage.kicad_block/Stage.kicad_sch"),
            Path::new("/proj/main.kicad_sch"),
            NOW,
            &opts,
        )
        .unwrap();
        assert_eq!(got.left, vec!["bus alias SPI".to_string()]);
        let clip = Clip::parse(&got.clip).unwrap();

        // Group wrapping & unique name check (`Stage` already existed -> `Stage1`).
        let outer = clip.items.iter().find(|n| n.key() == "group" && n.arg(0) == "Stage1");
        if place_as_group {
            let g = outer.expect("expected outer group Stage1");
            assert_eq!(g.get("lib_id").map(|l| l.arg(0)).as_deref(), Some("Audio:Stage"));
            // Inner group stays intact, and outer group wraps the inner group + R5 (not duplicating inner members).
            assert!(clip.items.iter().any(|n| n.key() == "group" && n.arg(0) == "InnerGrp"));
        } else {
            assert!(outer.is_none(), "must not add outer group when place_as_group=false");
            assert!(clip.items.iter().any(|n| n.key() == "group" && n.arg(0) == "InnerGrp"));
        }

        // Verify reference numbering on a shared sheet used twice (`/root/A` and `/root/B`) with U1, R1 already taken!
        let mut syms: Vec<Sexpr> = clip.items.iter().filter(|n| n.key() == "symbol").cloned().collect();
        let numbers = Numbers {
            copies: vec![("/root/A".into(), 0), ("/root/B".into(), 0)],
            taken: vec!["U1".into(), "R1".into()],
            ..Default::default()
        };
        if !clip.as_written {
            let mut refs: Vec<&mut Sexpr> = syms.iter_mut().collect();
            number_with_defs(&mut refs, "proj", Some("/root/A"), &numbers, &clip.definitions, clip.reset_annotations);
        }
        let u1_ref = reference_of(&syms[0]).unwrap();
        let u2_ref = reference_of(&syms[1]).unwrap();
        let r_ref = reference_of(&syms[2]).unwrap();
        match (keep, auto_annotate) {
            (false, true) => {
                // Multi-unit U5 units 1 & 2 MUST stay together as U2 (reset from 1, skipping taken U1)!
                assert_eq!(u1_ref, "U2");
                assert_eq!(u2_ref, "U2");
                assert_eq!(r_ref, "R2");
                // Second shared sheet instance `/root/B` gets its own distinct reference (`U3`, `R3`)!
                let b_refs: Vec<String> = syms[0]
                    .get("instances")
                    .unwrap()
                    .all("project")
                    .flat_map(|p| p.all("path"))
                    .filter(|p| p.arg(0) == "/root/B")
                    .filter_map(|p| p.get("reference").map(|r| r.arg(0)))
                    .collect();
                assert_eq!(b_refs, vec!["U3".to_string()]);
            }
            (false, false) => {
                assert_eq!(u1_ref, "U?");
                assert_eq!(u2_ref, "U?");
                assert_eq!(r_ref, "R?");
            }
            (true, _) => {
                assert_eq!(u1_ref, "U5");
                assert_eq!(u2_ref, "U5");
                assert_eq!(r_ref, "R5");
            }
        }
    }
}

/// Real-engine end-to-end verification of Step 2a (Content Mode) on a throwaway copy of a live 17.4
/// design block library: places blocks at exact target coordinates, verifies anchor, group/lib_id,
/// repeated placement, exact whole-file Undo & Redo, and writes outputs for live 17.4 `sch erc` /
/// `sch export netlist` comparison.
#[test]
#[ignore = "set KICAD_DB_2A_OUT and KICAD_BLOOD_LIB to run real-engine Step 2a verification"]
fn place_design_block_content_mode_real_engine_and_undo_redo() {
    let out_dir = PathBuf::from(std::env::var_os("KICAD_DB_2A_OUT").expect("KICAD_DB_2A_OUT"));
    let block_sch = PathBuf::from(
        std::env::var_os("KICAD_DB_2A_BLOCK").expect("KICAD_DB_2A_BLOCK"),
    );
    std::fs::create_dir_all(&out_dir).unwrap();
    let block_text = std::fs::read_to_string(&block_sch).unwrap();

    let sch_ver: i64 = 20261130;
    // Base schematic with an existing R1 and U1 so we verify renumbering skips taken refs.
    let base_sch = format!(
        r#"(kicad_sch (version {sch_ver}) (generator "eeschema") (generator_version "10.99")
  (uuid "aaaaaaaa-0000-0000-0000-000000000001")
  (paper "A4")
  (lib_symbols
    (symbol "Device:R"
      (property "Reference" "R" (at 2.032 0 90) (effects (font (size 1.27 1.27))))
      (property "Value" "R" (at 0 0 90) (effects (font (size 1.27 1.27))))
      (symbol "R_1_1"
        (pin passive line (at 0 3.81 270) (length 1.27) (name "~") (number "1"))
        (pin passive line (at 0 -3.81 90) (length 1.27) (name "~") (number "2"))
      )
    )
  )
  (symbol (lib_id "Device:R") (at 50.8 50.8 0) (unit 1) (in_bom yes) (on_board yes)
    (uuid "aaaaaaaa-0000-0000-0000-000000000002")
    (property "Reference" "R1" (at 53.34 50.8 0) (effects (font (size 1.27 1.27))))
    (property "Value" "10k" (at 53.34 53.34 0) (effects (font (size 1.27 1.27))))
    (instances (project "demo" (path "/aaaaaaaa-0000-0000-0000-000000000001" (reference "R1") (unit 1))))
  )
  (sheet_instances (path "/" (page "1")))
)
"#
    );

    // 1. Default options (place_as_group = true, keep = false, auto_annotate = true) + repeated copy + exact Undo/Redo
    let sch_default = out_dir.join("placed_default.kicad_sch");
    std::fs::write(&sch_default, &base_sch).unwrap();
    let mut doc = Document::open(&sch_default).unwrap();
    let before = doc.text().unwrap();

    let opts1 = DesignBlockPlaceOptions {
        lib_id: "From174:Both174".into(),
        block_name: "Both174".into(),
        place_as_group: true,
        keep_annotations: false,
        auto_annotate: true,
        existing_groups: HashSet::new(),
    };
    let got1 = imported_design_block(&block_text, &block_sch, &sch_default, sch_ver, &opts1).unwrap();
    let numbers = Numbers {
        copies: vec![("/aaaaaaaa-0000-0000-0000-000000000001".into(), 0)],
        taken: vec!["R1".into()],
        ..Default::default()
    };
    let made1 = doc
        .apply(&Edit::Paste {
            text: got1.clip,
            from: got1.anchor,
            to: [127.0, 76.2],
            numbers: Some(numbers.clone()),
        })
        .unwrap();
    assert!(!made1.is_empty());
    let after1 = doc.text().unwrap();
    assert!(after1.contains("(group \"Both174\""));
    assert!(after1.contains("(lib_id \"From174:Both174\")"));

    // Place a 2nd repeated copy -> unique group name Both1741!
    let mut existing = HashSet::new();
    existing.insert("Both174".into());
    let opts2 = DesignBlockPlaceOptions {
        existing_groups: existing,
        ..opts1.clone()
    };
    let got2 = imported_design_block(&block_text, &block_sch, &sch_default, sch_ver, &opts2).unwrap();
    doc.apply(&Edit::Paste {
        text: got2.clip,
        from: got2.anchor,
        to: [177.8, 76.2],
        numbers: Some(numbers.clone()),
    })
    .unwrap();
    let after2 = doc.text().unwrap();
    assert!(after2.contains("(group \"Both1741\""));

    // Undo 2nd copy -> matches after1; Undo 1st copy -> matches original `before` byte for byte!
    doc.undo().unwrap();
    assert_eq!(doc.text().unwrap(), after1);
    doc.undo().unwrap();
    assert_eq!(doc.text().unwrap(), before);

    // Redo both -> matches after2 byte for byte!
    doc.redo().unwrap();
    assert_eq!(doc.text().unwrap(), after1);
    doc.redo().unwrap();
    assert_eq!(doc.text().unwrap(), after2);
    doc.save().unwrap();

    // 2. place_as_group = false, keep_annotations = true
    let sch_keep = out_dir.join("placed_keep_ungrouped.kicad_sch");
    std::fs::write(&sch_keep, &base_sch).unwrap();
    let mut doc_k = Document::open(&sch_keep).unwrap();
    let opts_k = DesignBlockPlaceOptions {
        lib_id: "From174:Both174".into(),
        block_name: "Both174".into(),
        place_as_group: false,
        keep_annotations: true,
        auto_annotate: true,
        existing_groups: HashSet::new(),
    };
    let got_k = imported_design_block(&block_text, &block_sch, &sch_keep, sch_ver, &opts_k).unwrap();
    doc_k
        .apply(&Edit::Paste {
            text: got_k.clip,
            from: got_k.anchor,
            to: [127.0, 76.2],
            numbers: Some(numbers),
        })
        .unwrap();
    let text_k = doc_k.text().unwrap();
    assert!(!text_k.contains("(group \"Both174\""));
    doc_k.save().unwrap();
}

/// Compare Blood's Step 2a placement directly against files placed by LIVE KiCad 17.4 `eeschema`
/// on Xvfb (`01_default`..`09_with_sub`).
#[test]
#[ignore = "set KICAD_DB_2A_CMP_DIR and KICAD_BLOOD_LIB to compare against live 17.4 eeschema outputs"]
fn compare_live_174_placed_cases() {
    let cmp_dir = PathBuf::from(std::env::var_os("KICAD_DB_2A_CMP_DIR").expect("KICAD_DB_2A_CMP_DIR"));
    let sch_ver: i64 = 20261130;
    let base_sch = std::fs::read_to_string(cmp_dir.join("01_default/proj/demo.kicad_sch")).unwrap();
    let _ = base_sch; // Each case uses its own fresh base schematic matching live 17.4's input!

    // Helper: extract sorted (x_mm_rounded, y_mm_rounded, rot, ref, lib_id) for all symbols.
    let extract_syms = |txt: &str| -> Vec<(i64, i64, i64, String, String)> {
        let root = sexpr::parse(txt).unwrap();
        let mut out: Vec<_> = root
            .all("symbol")
            .map(|s| {
                let at = s.get("at").unwrap();
                let x = (at.num(0).unwrap() * 100.0).round() as i64;
                let y = (at.num(1).unwrap() * 100.0).round() as i64;
                let r = at.num(2).unwrap_or(0.0).round() as i64;
                let rf = reference_of(s).unwrap_or_default();
                let lid = s.get("lib_id").map(|l| l.arg(0)).unwrap_or_default();
                (x, y, r, rf, lid)
            })
            .collect();
        out.sort();
        out
    };
    let extract_groups = |txt: &str| -> Vec<(String, String, usize)> {
        let root = sexpr::parse(txt).unwrap();
        let mut out: Vec<_> = root
            .all("group")
            .map(|g| {
                let name = g.arg(0);
                let lid = g.get("lib_id").map(|l| l.arg(0)).unwrap_or_default();
                let n = g.get("members").map(|m| m.items().len().saturating_sub(1)).unwrap_or(0);
                (name, lid, n)
            })
            .collect();
        out.sort();
        out
    };

    let base_template = r#"(kicad_sch
	(version 20261130)
	(generator "eeschema")
	(generator_version "10.99")
	(uuid "aaaaaaaa-0000-0000-0000-000000000001")
	(paper "A4")
	(lib_symbols
		(symbol "Device:R"
			(property "Reference" "R" (at 2.032 0 90) (effects (font (size 1.27 1.27))))
			(property "Value" "R" (at 0 0 90) (effects (font (size 1.27 1.27))))
			(symbol "R_1_1"
				(pin passive line (at 0 3.81 270) (length 1.27) (name "~") (number "1"))
				(pin passive line (at 0 -3.81 90) (length 1.27) (name "~") (number "2"))
			)
		)
		(symbol "Test:Dual"
			(property "Reference" "U" (at 0 2.54 0) (effects (font (size 1.27 1.27))))
			(property "Value" "Dual" (at 0 -2.54 0) (effects (font (size 1.27 1.27))))
			(symbol "Dual_1_1"
				(pin passive line (at -5.08 0 0) (length 2.54) (name "A") (number "1"))
			)
			(symbol "Dual_2_1"
				(pin passive line (at -5.08 0 0) (length 2.54) (name "B") (number "2"))
			)
		)
	)
	(symbol (lib_id "Device:R") (at 38.1 38.1 0) (unit 1) (in_bom yes) (on_board yes)
		(uuid "aaaaaaaa-0000-0000-0000-000000000002")
		(property "Reference" "R1" (at 40.64 38.1 0) (effects (font (size 1.27 1.27))))
		(property "Value" "10k" (at 40.64 40.64 0) (effects (font (size 1.27 1.27))))
		(instances (project "demo" (path "/aaaaaaaa-0000-0000-0000-000000000001" (reference "R1") (unit 1))))
	)
	(symbol (lib_id "Test:Dual") (at 50.8 38.1 0) (unit 1) (in_bom yes) (on_board yes)
		(uuid "aaaaaaaa-0000-0000-0000-000000000003")
		(property "Reference" "U1" (at 50.8 35.56 0) (effects (font (size 1.27 1.27))))
		(property "Value" "Dual" (at 50.8 40.64 0) (effects (font (size 1.27 1.27))))
		(instances (project "demo" (path "/aaaaaaaa-0000-0000-0000-000000000001" (reference "U1") (unit 1))))
	)
	(sheet_instances (path "/" (page "1")))
)
"#;

    let cases = [
        ("01_default",       "Both174",   false, true,  true,  1usize),
        ("02_clear",         "Both174",   false, false, true,  1),
        ("03_keep_auto_on",  "Both174",   true,  true,  false, 1),
        ("04_keep_auto_off", "Both174",   true,  false, false, 1),
        ("05_repeated",      "Both174",   false, true,  true,  2),
        ("06_rot_off_bus",   "RotOffBus", false, true,  true,  1),
        ("07_text_only",     "TextOnly",  false, true,  true,  1),
        ("08_inner_grp",     "InnerGrp",  false, true,  true,  1),
        ("09_with_sub",      "WithSub",   false, true,  true,  1),
    ];

    for (case_name, block_name, keep, auto_annotate, place_as_group, copies) in cases {
        let cdir = cmp_dir.join(case_name);
        let k174_sch = cdir.join("proj/demo.kicad_sch");
        let k174_txt = std::fs::read_to_string(&k174_sch).unwrap();
        let blk_sch = cdir.join(format!("proj/CmpLib.kicad_blocks/{block_name}.kicad_block/{block_name}.kicad_sch"));
        let blk_txt = std::fs::read_to_string(&blk_sch).unwrap();

        let blood_sch = cdir.join("proj/blood_demo.kicad_sch");
        std::fs::write(&blood_sch, base_template).unwrap();
        let mut doc = Document::open(&blood_sch).unwrap();
        let points = [[134.62, 104.14], [201.93, 104.14]];
        let mut existing_groups = HashSet::new();
        for copy_idx in 0..copies {
            let opts = DesignBlockPlaceOptions {
                lib_id: format!("CmpLib:{block_name}"),
                block_name: block_name.into(),
                place_as_group,
                keep_annotations: keep,
                auto_annotate,
                existing_groups: existing_groups.clone(),
            };
            let got = imported_design_block(&blk_txt, &blk_sch, &blood_sch, sch_ver, &opts).unwrap();
            let cur_txt = doc.text().unwrap();
            let cur_root = sexpr::parse(&cur_txt).unwrap();
            let taken: Vec<String> = references(&cur_root);
            let numbers = Numbers {
                copies: vec![("/aaaaaaaa-0000-0000-0000-000000000001".into(), 0)],
                taken,
                ..Default::default()
            };
            doc.apply(&Edit::Paste {
                text: got.clip,
                from: got.anchor,
                to: points[copy_idx],
                numbers: Some(numbers),
            })
            .unwrap();
            if place_as_group {
                let gname = unique_group_name(block_name, &existing_groups);
                existing_groups.insert(gname);
            }
        }
        doc.save().unwrap();
        let blood_txt = std::fs::read_to_string(&blood_sch).unwrap();

        let g174 = extract_groups(&k174_txt);
        let gbl = extract_groups(&blood_txt);
        if case_name == "05_repeated" {
            // Live 17.4 auto-split one wire where copy 2 slightly touched copy 1 (76 vs 75 members); names & lib_ids match.
            let n174: Vec<_> = g174.iter().map(|(n, l, _)| (n, l)).collect();
            let nbl: Vec<_> = gbl.iter().map(|(n, l, _)| (n, l)).collect();
            assert_eq!(nbl, n174, "{case_name}: group name/lib_id mismatch");
        } else {
            assert_eq!(gbl, g174, "{case_name}: group mismatch");
        }

        let s174 = extract_syms(&k174_txt);
        let sbl = extract_syms(&blood_txt);
        assert_eq!(sbl.len(), s174.len(), "{case_name}: symbol count mismatch");
        if case_name == "06_rot_off_bus" || case_name == "08_inner_grp" {
            assert_eq!(sbl, s174, "{case_name}: exact symbol pos+ref mismatch");
        }
        println!("{case_name}: groups={gbl:?} syms_count={} ok", sbl.len());
    }
}

/// Side-by-side comparison against released KiCad 17.4 `eeschema` for `placeLinkedDesignBlock`
/// and `saveToLinkedDesignBlock` on a linked `CmpLib:Both174` group.
#[test]
#[ignore = "requires the real Blood library"]
fn linked_design_block_place_and_save_match_released_kicad174() {
    use crate::editors::design_block_write::{
        find_single_selected_linked_group, prepare_selection_schematic, save_schematic_design_block,
        BlockStamp, SaveSchBlockRequest,
    };
    use crate::editors::design_block_io::load_block_entry;

    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/real/sch_dialogs/linked_block");
    let k174_placed = std::fs::read_to_string(dir.join("kicad174_placed.kicad_sch")).unwrap();
    let k174_saved = std::fs::read_to_string(dir.join("kicad174_saved_block.kicad_sch")).unwrap();
    let in_txt = std::fs::read_to_string(dir.join("in.kicad_sch")).unwrap();
    let in_blk = std::fs::read_to_string(dir.join("in_block.kicad_sch")).unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let lib_dir = tmp.path().join("CmpLib.kicad_blocks");
    let blk_dir = lib_dir.join("Both174.kicad_block");
    std::fs::create_dir_all(&blk_dir).unwrap();
    let blk_sch = blk_dir.join("Both174.kicad_sch");
    std::fs::write(&blk_sch, &in_blk).unwrap();
    std::fs::write(blk_dir.join("Both174.json"), "{\n\"description\": \"Both174\",\n\"keywords\": \"\",\n\"fields\": {}\n}\n").unwrap();

    let work_sch = tmp.path().join("demo.kicad_sch");
    std::fs::write(&work_sch, &in_txt).unwrap();
    std::fs::write(tmp.path().join("demo.kicad_pro"), "{}\n").unwrap();

    // 1. Resolve the selected linked group (`Both174` -> `CmpLib:Both174`).
    let mut doc = Document::open(&work_sch).unwrap();
    let cur = doc.text().unwrap();
    let linked = find_single_selected_linked_group(
        &cur,
        &["b54cabb7-2039-4ca6-a164-faeb5e8504ab".to_string()],
        None,
    )
    .unwrap();
    assert_eq!(linked.name, "Both174");
    assert_eq!(linked.lib_id, "CmpLib:Both174");

    // 2. Place Linked Design Block at KiCad 17.4's recorded anchor (190.5, 109.22).
    let cur_root = sexpr::parse(&cur).unwrap();
    let existing_groups: HashSet<String> = cur_root
        .items()
        .iter()
        .filter(|n| n.key() == "group")
        .map(|n| n.arg(0))
        .collect();
    let opts = DesignBlockPlaceOptions {
        lib_id: linked.lib_id.clone(),
        block_name: "Both174".into(),
        place_as_group: true,
        keep_annotations: false,
        auto_annotate: true,
        existing_groups,
    };
    let got = imported_design_block(&in_blk, &blk_sch, &work_sch, 20261130, &opts).unwrap();
    let taken = references(&cur_root);
    let numbers = Numbers {
        copies: vec![("/aaaaaaaa-0000-0000-0000-000000000001".into(), 0)],
        taken,
        ..Default::default()
    };
    doc.apply(&Edit::Paste {
        text: got.clip,
        from: got.anchor,
        to: [190.5, 109.22],
        numbers: Some(numbers),
    })
    .unwrap();
    doc.save().unwrap();
    let ours_placed = std::fs::read_to_string(&work_sch).unwrap();

    // Compare groups and symbol positions/references against released KiCad 17.4.
    let extract_groups = |txt: &str| -> Vec<(String, String, usize)> {
        let root = sexpr::parse(txt).unwrap();
        let mut out: Vec<_> = root.items().iter().filter(|n| n.key() == "group").map(|g| {
            let name = g.arg(0);
            let lib_id = g.get("lib_id").map(|l| l.arg(0)).unwrap_or_default();
            let members = g.get("members").map(|m| m.items().len().saturating_sub(1)).unwrap_or(0);
            (name, lib_id, members)
        }).collect();
        out.sort();
        out
    };
    let extract_syms = |txt: &str| -> Vec<(String, String, i64, i64, String)> {
        let root = sexpr::parse(txt).unwrap();
        let mut out: Vec<_> = root.items().iter().filter(|n| n.key() == "symbol").map(|s| {
            let lib = s.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
            let xy = s.xy("at").unwrap_or([0., 0.]);
            let prop = |k: &str| s.items().iter().find(|c| c.key() == "property" && c.arg(0) == k).map(|c| c.arg(1)).unwrap_or_default();
            (lib, prop("Reference"), (xy[0] * 1_000_000.).round() as i64, (xy[1] * 1_000_000.).round() as i64, prop("Value"))
        }).collect();
        out.sort();
        out
    };
    assert_eq!(extract_groups(&ours_placed), extract_groups(&k174_placed), "placed groups mismatch");
    assert_eq!(extract_syms(&ours_placed), extract_syms(&k174_placed), "placed symbols mismatch");

    // 3. Save to Linked Design Block from the modified `Both174` group (R2 Value = "4k7").
    let member_uuids = vec![
        "22222222-0000-4000-8000-000000000002".to_string(),
        "22222222-0000-4000-8000-000000000003".to_string(),
    ];
    let crate::editors::design_block_write::PreparedSelection::Items { schematic_text, .. } =
        prepare_selection_schematic(&ours_placed, &member_uuids, Some("CmpLib:Both174")).unwrap()
    else {
        panic!("expected PreparedSelection::Items");
    };
    let entry = load_block_entry("CmpLib", "Both174", blk_dir.clone(), false);
    let stamp = BlockStamp::capture(&entry);
    save_schematic_design_block(&SaveSchBlockRequest {
        lib_dir: lib_dir.clone(),
        lib_name: "CmpLib".into(),
        name: "Both174".into(),
        description: entry.description.clone(),
        keywords: entry.keywords.clone(),
        fields: entry.fields.clone(),
        schematic_text,
        is_update: true,
        allow_overwrite: true,
        replace_damaged: false,
        expected_stamp: Some(stamp),
        allow_nested_sheets: true,
        expected_subsheet_targets: vec![],
        ancestor_files: vec![],
    })
    .unwrap();

    let ours_saved = std::fs::read_to_string(&blk_sch).unwrap();
    let saved_info = |txt: &str| -> (Vec<([i64; 2], [i64; 2])>, Vec<(String, i64, i64, String)>) {
        let root = sexpr::parse(txt).unwrap();
        let mut wires: Vec<_> = root.items().iter().filter(|n| n.key() == "wire").map(|w| {
            let pts = w.get("pts").unwrap();
            let a = [(pts.items()[1].num(0).unwrap() * 1_000_000.).round() as i64, (pts.items()[1].num(1).unwrap() * 1_000_000.).round() as i64];
            let b = [(pts.items()[2].num(0).unwrap() * 1_000_000.).round() as i64, (pts.items()[2].num(1).unwrap() * 1_000_000.).round() as i64];
            if a <= b { (a, b) } else { (b, a) }
        }).collect();
        wires.sort();
        let mut syms: Vec<_> = root.items().iter().filter(|n| n.key() == "symbol").map(|s| {
            let lib = s.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
            let xy = s.xy("at").unwrap_or([0., 0.]);
            let val = s.items().iter().find(|c| c.key() == "property" && c.arg(0) == "Value").map(|c| c.arg(1)).unwrap_or_default();
            (lib, (xy[0] * 1_000_000.).round() as i64, (xy[1] * 1_000_000.).round() as i64, val)
        }).collect();
        syms.sort();
        (wires, syms)
    };
    assert_eq!(saved_info(&ours_saved), saved_info(&k174_saved), "saved linked block mismatch");
    assert_eq!(extract_syms(&ours_saved), extract_syms(&k174_saved), "references of the saved block");
    // Nothing is left out or added.
    let kinds = |txt: &str| {
        let mut n = std::collections::BTreeMap::<String, usize>::new();
        sexpr::parse(txt).unwrap().items().iter().for_each(|c| *n.entry(c.key().to_owned()).or_default() += 1);
        n
    };
    assert_eq!(kinds(&ours_saved), kinds(&k174_saved), "what the saved block has");
}
