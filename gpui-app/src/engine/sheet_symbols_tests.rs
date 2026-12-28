use super::*;
use crate::editors::{corners::Oval, tools::LabelKind};

#[test]
fn a_polygon_is_closed_once_and_filled_in_its_own_color() {
    let corners = vec![[1., 2.], [5., 2.], [3., 4.]];
    let mut closed = corners.clone();
    closed.push(corners[0]);
    for (g, fill) in [
        (Graphic::Poly(corners.clone()), "none"),
        (Graphic::FilledPoly(corners), "outline"),
        (Graphic::FilledPoly(closed), "outline"),
    ] {
        let n = shape(&g, 0.15).unwrap();
        assert_eq!(n.key(), "polyline");
        assert_eq!(n.get("pts").unwrap().compact(), "(pts (xy 1 2) (xy 5 2) (xy 3 4) (xy 1 2))");
        assert_eq!(n.at(&["fill", "type"]).unwrap().arg(0), fill);
        assert_eq!(n.at(&["stroke", "width"]).unwrap().num(0), Some(0.15));
    }
}

#[test]
fn a_pin_goes_to_the_nearest_edge() {
    let (at, size) = ([10., 20.], [30., 10.]);
    assert_eq!(on_edge(at, size, [11., 25.]), ([10., 25.], 180.));
    assert_eq!(on_edge(at, size, [41., 25.]), ([40., 25.], 0.));
    assert_eq!(on_edge(at, size, [25., 19.]), ([25., 20.], 90.));
    assert_eq!(on_edge(at, size, [25., 29.]), ([25., 30.], 270.));
}

#[test]
fn labels_inside_get_their_pins() {
    let mut s = sexpr::parse(r#"(sheet (at 10 20) (size 30 5) (property "Sheetname" "N" (at 0 0 0)) (pin "A" input (at 10 22.86 180)) (instances))"#).unwrap();
    let labels = [("OUT", "output"), ("B", "input"), ("A", "input"), ("AA", "bidirectional")].map(|(a, b)| (a.to_string(), b.to_string()));
    line_up(&mut s, &labels, 1.27, &autoplace::labels::Ratios::of(&Value::Null)).unwrap();
    let pins: Vec<_> = s.all("pin").map(|p| (p.arg(0), p.arg(1), p.get("at").unwrap().compact())).collect();
    let pins: Vec<_> = pins.iter().map(|p| (p.0.as_str(), p.1.as_str(), p.2.as_str())).collect();
    assert_eq!(pins, [("A", "input", "(at 10 22.86 180)"), ("AA", "bidirectional", "(at 10 25.4 180)"), ("B", "input", "(at 10 27.94 180)"), ("OUT", "output", "(at 40 22.86 0)")]);
    assert_eq!(s.get("size").unwrap().compact(), "(size 30 10.48)");
    assert_eq!(s.items().last().unwrap().key(), "instances");
}

/// Everything drawn on a new sheet, written for KiCad to read, then undone.
#[test]
#[ignore = "requires the real Blood library and KICAD_TEST_OUT"]
fn a_sheet_with_everything_drawn() {
    let out = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap());
    let root = out.join("drawn.kicad_sch");
    let blank = |uuid: &str, more: &str| format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{uuid}") (paper "A4") (lib_symbols) {more} (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#);
    fs::write(&root, blank("11111111-1111-4111-8111-111111111111", "")).unwrap();
    let label = |name: &str, shape: &str, y: f64| format!(r#"(hierarchical_label "{name}" (shape {shape}) (at 50.8 {y} 180) (effects (font (size 1.27 1.27)) (justify right)) (uuid "22222222-2222-4222-8222-2222222222{:02}"))"#, y as u32);
    fs::write(out.join("power.kicad_sch"), blank("33333333-3333-4333-8333-333333333333", &(label("VIN", "input", 50.8) + &label("VOUT", "output", 60.96)))).unwrap();
    let mut doc = Document::open(&root).unwrap();
    let was = doc.text().unwrap();
    let sheet = |name: &str, file: &str, y| Edit::Sheet { at: [50.8, y], size: [38.1, 5.08], name: name.into(), file: file.into(), pages: vec!["1".into(), "3".into()] };
    let id = doc.apply(&sheet("Power", "power.kicad_sch", 50.8)).unwrap()[0];
    doc.apply(&sheet("Power", "power.kicad_sch", 88.9)).unwrap();
    assert!(doc.apply(&sheet("Loop", "drawn.kicad_sch", 120.)).is_err());
    let text = doc.text().unwrap();
    for said in [r#""Sheetname" "Power""#, r#""Sheetname" "Power_1""#, r#"(page "2")"#, r#"(page "4")"#] {
        assert!(text.contains(said), "{said}");
    }
    doc.apply(&Edit::SheetPins { id, labels: vec![("VIN".into(), "input".into()), ("VOUT".into(), "output".into())] }).unwrap();
    assert!(doc.apply(&Edit::SheetPin { at: [51., 53.34], name: "VIN".into(), shape: "input".into() }).is_err());
    assert!(doc.apply(&Edit::SheetPin { at: [150., 53.34], name: "X".into(), shape: "input".into() }).is_err());
    doc.apply(&Edit::SheetPin { at: [50.8, 91.44], name: "VIN".into(), shape: "input".into() }).unwrap();
    doc.apply(&Edit::SheetPin { at: [88.9, 91.44], name: "VOUT".into(), shape: "output".into() }).unwrap();
    doc.apply(&Edit::Wire { points: vec![[88.9, 53.34], [101.6, 53.34], [101.6, 91.44], [88.9, 91.44]], bus: false }).unwrap();
    doc.apply(&Edit::Wire { points: vec![[50.8, 53.34], [38.1, 53.34], [38.1, 91.44], [50.8, 91.44]], bus: false }).unwrap();
    doc.apply(&Edit::Label { at: [38.1, 60.96], text: "IN".into(), kind: LabelKind::Local, turn: 0., shape: String::new() }).unwrap();
    doc.apply(&Edit::Label { at: [101.6, 60.96], text: "HV".into(), kind: LabelKind::Flag, turn: 0., shape: String::new() }).unwrap();
    for (i, g) in [
        Graphic::Line([120., 50.], [150., 60.]),
        Graphic::Rect([120., 70.], [150., 80.]),
        Graphic::Circle([135., 95.], 6.),
        Graphic::Arc([120., 110.], [135., 104.], [150., 110.]),
        Graphic::Ellipse(Oval { center: [135., 160.], long: 15., short: 5., turn: 30., part: None }),
        Graphic::Ellipse(Oval { center: [135., 175.], long: 15., short: 5., turn: 0., part: Some([10., 200.]) }),
        Graphic::Curve([[120., 140.], [130., 130.], [140., 150.], [150., 140.]]),
        Graphic::Poly(vec![[120., 120.], [150., 120.], [135., 130.]]),
    ].into_iter().enumerate() {
        assert_eq!(doc.apply(&Edit::Graphic { layer: String::new(), width: 0., shape: g }).unwrap().len(), 1, "{i}");
    }
    doc.check().unwrap();
    doc.save().unwrap();
    while doc.history().last().is_some() {
        doc.undo().unwrap();
    }
    assert!(doc.text().unwrap() == was);
}

#[test]
#[ignore = "requires the real Blood library"]
fn sheet_from_design_block_commits_hidden_fields_pins_and_group_in_one_undo_step() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root.kicad_sch");
    let blank = |uuid: &str, more: &str| {
        format!(
            r#"(kicad_sch (version 20261130) (generator "eeschema") (generator_version "10.0") (uuid "{uuid}") (paper "A4") (lib_symbols) {more} (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#
        )
    };
    fs::write(&root, blank("11111111-1111-4111-8111-111111111111", "")).unwrap();
    let child = tmp.path().join("Reg.kicad_sch");
    let labels = r#"(hierarchical_label "VIN" (shape input) (at 50.8 50.8 180) (effects (font (size 1.27 1.27))) (uuid "22222222-2222-4222-8222-222222222201"))
        (hierarchical_label "VOUT" (shape output) (at 80.0 50.8 0) (effects (font (size 1.27 1.27))) (uuid "22222222-2222-4222-8222-222222222202"))"#;
    fs::write(&child, blank("33333333-3333-4333-8333-333333333333", labels)).unwrap();

    let mut doc = Document::open(&root).unwrap();
    let before = doc.text().unwrap();

    let made = doc
        .apply(&Edit::SheetFromDesignBlock {
            at: [50.8, 50.8],
            size: [30.48, 12.7],
            name: "Reg".into(),
            file: "Reg.kicad_sch".into(),
            pages: vec!["1".into()],
            fields: vec![("Author".into(), "Alex".into()), ("Rev".into(), "2".into())],
            pins: vec![("VIN".into(), "input".into()), ("VOUT".into(), "output".into())],
            group: Some(("Reg".into(), "DemoLib:Reg".into())),
        })
        .unwrap();
    assert!(!made.is_empty(), "expected placed sheet id");

    let text = doc.text().unwrap();
    let tree = sexpr::parse(&text).unwrap();
    let sheets: Vec<_> = tree.all("sheet").collect();
    assert_eq!(sheets.len(), 1);
    let sh = sheets[0];
    let sh_uuid = sh.get("uuid").unwrap().arg(0);
    assert_eq!(sh.sheet_name().as_deref(), Some("Reg"));
    assert_eq!(sh.sheet_file().as_deref(), Some("Reg.kicad_sch"));
    // Hidden user fields from JSON
    let author = sh.all("property").find(|p| p.arg(0) == "Author").expect("Author field");
    assert_eq!(author.arg(1), "Alex");
    assert!(author.at(&["effects", "hide"]).is_some(), "user field must be hidden");
    let rev = sh.all("property").find(|p| p.arg(0) == "Rev").expect("Rev field");
    assert_eq!(rev.arg(1), "2");
    assert!(rev.at(&["effects", "hide"]).is_some());
    // Auto-placed sheet pins
    let pin_names: Vec<_> = sh.all("pin").map(|p| (p.arg(0), p.arg(1))).collect();
    assert_eq!(
        pin_names,
        vec![("VIN".into(), "input".into()), ("VOUT".into(), "output".into())]
    );
    // Wrapping group with lib_id referencing the sheet UUID
    let groups: Vec<_> = tree.all("group").collect();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].arg(0), "Reg");
    assert_eq!(groups[0].get("lib_id").unwrap().arg(0), "DemoLib:Reg");
    assert_eq!(groups[0].get("members").unwrap().arg(0), sh_uuid);

    // Single Undo removes BOTH sheet and group, and leaves Reg.kicad_sch on disk!
    doc.undo().unwrap();
    assert_eq!(doc.text().unwrap(), before);
    assert!(child.is_file(), "undo must leave child schematic on disk");

    // Redo restores both sheet and group
    doc.redo().unwrap();
    let restored = sexpr::parse(&doc.text().unwrap()).unwrap();
    assert_eq!(restored.all("sheet").count(), 1);
    assert_eq!(restored.all("group").count(), 1);
}

#[test]
#[ignore = "requires the real Blood library"]
fn parent_used_twice_annotates_second_copy_instance_path() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root.kicad_sch");
    let sub = tmp.path().join("sub.kicad_sch");
    let leaf = tmp.path().join("leaf.kicad_sch");
    fs::write(
        tmp.path().join("root.kicad_pro"),
        r#"{"meta":{"filename":"root.kicad_pro","version":3}}"#,
    )
    .unwrap();

    let root_id = "11111111-1111-4111-8111-111111111111";
    let sub_a_id = "22222222-2222-4222-8222-222222222201";
    let sub_b_id = "22222222-2222-4222-8222-222222222202";
    let leaf_sh_id = "33333333-3333-4333-8333-333333333301";
    let sym_id = "44444444-4444-4444-8444-444444444401";

    let r_lib = r#"(symbol "Device:R" (property "Reference" "R" (at 0 0 0)) (property "Value" "R" (at 0 0 0)) (symbol "R_0_1") (symbol "R_1_1"))"#;
    let root_text = format!(
        r#"(kicad_sch (version 20261130) (generator "eeschema") (generator_version "10.0") (uuid "{root_id}") (paper "A4")
            (lib_symbols {r_lib})
            (symbol (lib_id "Device:R") (at 20 20 0) (unit 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (uuid "55555555-5555-4555-8555-555555555501")
                (property "Reference" "R1" (at 20 20 0))
                (property "Value" "1k" (at 20 22 0))
                (instances (project "root" (path "/{root_id}" (reference "R1") (unit 1))))
            )
            (sheet (at 50 50) (size 20 10) (uuid "{sub_a_id}")
                (property "Sheetname" "SubA" (at 50 49 0))
                (property "Sheetfile" "sub.kicad_sch" (at 50 61 0))
                (instances (project "root" (path "/{root_id}" (page "2"))))
            )
            (sheet (at 90 50) (size 20 10) (uuid "{sub_b_id}")
                (property "Sheetname" "SubB" (at 90 49 0))
                (property "Sheetfile" "sub.kicad_sch" (at 90 61 0))
                (instances (project "root" (path "/{root_id}" (page "3"))))
            )
            (sheet_instances (path "/" (page "1")))
            (embedded_fonts no)
        )"#
    );
    let sub_text = format!(
        r#"(kicad_sch (version 20261130) (generator "eeschema") (generator_version "10.0") (uuid "66666666-6666-4666-8666-666666666666") (paper "A4")
            (lib_symbols)
            (sheet (at 50 50) (size 20 10) (uuid "{leaf_sh_id}")
                (property "Sheetname" "Leaf" (at 50 49 0))
                (property "Sheetfile" "leaf.kicad_sch" (at 50 61 0))
                (instances (project "root"
                    (path "/{root_id}/{sub_a_id}" (page "4"))
                    (path "/{root_id}/{sub_b_id}" (page "5"))
                ))
            )
            (sheet_instances (path "/" (page "1")))
            (embedded_fonts no)
        )"#
    );
    let leaf_text = format!(
        r#"(kicad_sch (version 20261130) (generator "eeschema") (generator_version "10.0") (uuid "77777777-7777-4777-8777-777777777777") (paper "A4")
            (lib_symbols {r_lib})
            (symbol (lib_id "Device:R") (at 30 30 0) (unit 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (uuid "{sym_id}")
                (property "Reference" "R1" (at 30 30 0))
                (property "Value" "10k" (at 30 32 0))
                (instances (project "root" (path "/{root_id}/{sub_a_id}/{leaf_sh_id}" (reference "R9") (unit 1))))
            )
            (sheet_instances (path "/" (page "1")))
            (embedded_fonts no)
        )"#
    );
    fs::write(&root, &root_text).unwrap();
    fs::write(&sub, &sub_text).unwrap();
    fs::write(&leaf, &leaf_text).unwrap();

    // Annotate ONLY the second parent copy's newly placed child (`/{root_id}/{sub_b_id}/{leaf_sh_id}`).
    let how = crate::engine::Numbering {
        sheet: Some(format!("/{root_id}/{sub_b_id}/{leaf_sh_id}")),
        by_y: false,
        reset: true,
        by_page: false,
        algo: Some("incremental".into()),
        recursive: true,
        start: 1,
    };
    let files = crate::engine::annotate_sheet_files(&root, &[(sub.clone(), sub_text)], &how).unwrap();
    let (_, new_leaf) = files
        .iter()
        .find(|(p, _)| p.file_name() == leaf.file_name())
        .expect("leaf.kicad_sch must be annotated");
    assert!(
        new_leaf.contains(&format!(r#"(path "/{root_id}/{sub_b_id}/{leaf_sh_id}""#))
            && new_leaf.contains(r#"(reference "R2")"#),
        "second parent copy must be numbered R2: {new_leaf}"
    );
    assert!(
        new_leaf.contains(&format!(r#"(path "/{root_id}/{sub_a_id}/{leaf_sh_id}""#))
            && new_leaf.contains(r#"(reference "R9")"#),
        "first parent copy must keep R9 untouched: {new_leaf}"
    );
}
