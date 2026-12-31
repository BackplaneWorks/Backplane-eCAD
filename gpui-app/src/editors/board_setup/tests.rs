use super::*;

const BOARD: &str = r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user))
	(setup (pad_to_mask_clearance 0))
	(segment (start 0 0) (end 5 0) (width 0.2) (layer "F.Cu") (net "A") (uuid "11111111-1111-4111-8111-111111111111"))
)"#;

fn board(project: Value) -> (PathBuf, Document, BoardSetup) {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("blood-setup-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.kicad_pcb"), BOARD).unwrap();
    std::fs::write(dir.join("a.kicad_pro"), project_text(&project).unwrap()).unwrap();
    let doc = Document::open(&dir.join("a.kicad_pcb")).unwrap();
    let setup = BoardSetup::open(&doc, LengthUnit::Mm).unwrap();
    (dir, doc, setup)
}
fn project() -> Value {
    json!({ "net_settings": {
        "classes": [
            { "name": "Default", "priority": 2147483647, "clearance": 0.2, "track_width": 0.2, "via_diameter": 0.6, "via_drill": 0.3 },
            { "name": "Power", "priority": 0, "track_width": 0.5 },
            { "name": "Pulse", "priority": 1 },
        ],
        "netclass_assignments": { "/X": ["Power"], "/Y": ["Pulse", "Power"] },
        "netclass_patterns": [{ "netclass": "Power", "pattern": "V*" }],
    } })
}
fn put(s: &mut BoardSetup, doc: &mut Document, cell: Cell, text: &str) -> Option<String> {
    s.act(Action::Edit(cell), doc);
    s.paste(text);
    s.key("enter", false, false, None);
    let why = s.error.clone();
    if why.is_some() {
        s.key("escape", false, false, None);
    }
    why
}

#[test]
fn figures_take_units_and_refuse_nonsense() {
    let (dir, mut doc, mut s) = board(project());
    let track = Cell(Table::Class, 0, 2);
    assert_eq!(put(&mut s, &mut doc, track, "10 mil"), None);
    assert_eq!(s.text(track), "0.254");
    assert_eq!(put(&mut s, &mut doc, track, "0,3"), None);
    assert_eq!(s.text(track), "0.3");
    for bad in ["", "0", "-1", "wide", "nan", "1e9"] {
        assert!(put(&mut s, &mut doc, track, bad).is_some(), "{bad}");
    }
    // Looking at a figure in mils does not change it.
    s.unit = LengthUnit::Mil;
    assert_eq!(s.text(track), "11.81102");
    s.begin(track);
    s.key("enter", false, false, None);
    assert_eq!(s.raw(track).unwrap(), "0.3");
    // Nor in inches, and a bare figure is in the unit shown.
    s.unit = LengthUnit::In;
    assert_eq!(s.text(track), "0.01181102");
    s.begin(track);
    s.key("enter", false, false, None);
    assert_eq!(s.raw(track).unwrap(), "0.3");
    for (unit, typed, mm) in [
        (LengthUnit::In, ".01", "0.254"),
        (LengthUnit::Mil, "8", "0.2032"),
        (LengthUnit::In, "0.2 mm", "0.2"),
        (LengthUnit::Mm, "0.3", "0.3"),
        (LengthUnit::Mil, "10mil + 1mm", "1.254"),
        (LengthUnit::In, "5\u{03bc}m", "0.005"),
        (LengthUnit::In, "5\u{00b5}M", "0.005"),
        (LengthUnit::Mil, "5\u{03bc}M", "0.005"),
    ] {
        s.unit = unit;
        assert_eq!(put(&mut s, &mut doc, track, typed), None);
        assert_eq!(s.raw(track).unwrap(), mm, "{typed}");
    }
    assert!(put(&mut s, &mut doc, track, "1/0").unwrap().contains("Division by zero"));
    // The ends of a limit's range can be typed as they are shown.
    let row = LIMIT.iter().position(|l| l.key == "max_error").unwrap();
    let limit = Cell(Table::Limit, row, 0);
    let [least, most] = range_of("max_error");
    for unit in [LengthUnit::Mm, LengthUnit::Mil, LengthUnit::In] {
        s.unit = unit;
        for end in [least, most] {
            let shown = s.figure_of(end);
            assert_eq!(put(&mut s, &mut doc, limit, "0.005 mm"), None);
            assert_eq!(put(&mut s, &mut doc, limit, &shown), None, "{shown}");
            assert_eq!(s.raw(limit).unwrap(), plain(end), "{shown}");
        }
    }
    // Every nanometre reads back in every unit.
    for unit in [LengthUnit::Mil, LengthUnit::In] {
        s.unit = unit;
        for nm in (1..5000).chain((5000..50_000_000).step_by(9973)) {
            let v = nm as f64 / 1e6;
            assert_eq!(s.number(&s.figure_of(v), Kind::Size), Ok(v), "{nm} nm");
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_class_keeps_its_nets_through_a_new_name_and_loses_them_with_itself() {
    let (dir, mut doc, mut s) = board(project());
    assert_eq!(s.inherited(Cell(Table::Class, 1, 1)).as_deref(), Some("0.2"));
    assert!(!s.open_to(Cell(Table::Class, 0, 0)));
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Class, 1, 0), "Supply"), None);
    assert!(put(&mut s, &mut doc, Cell(Table::Class, 2, 0), "Supply").is_some());
    assert_eq!(s.project.pointer("/net_settings/netclass_patterns/0/netclass").unwrap(), "Supply");
    assert_eq!(s.project.pointer("/net_settings/netclass_assignments/~1Y").unwrap(), &json!(["Pulse", "Supply"]));
    // Emptied, a figure comes from the default class again.
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Class, 1, 2), " "), None);
    assert!(s.project.pointer("/net_settings/classes/1/track_width").is_none());
    // A pattern finds its class by the beginning of the name.
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Pattern, 0, 1), "pu"), None);
    assert_eq!(s.text(Cell(Table::Pattern, 0, 1)), "Pulse");
    assert!(put(&mut s, &mut doc, Cell(Table::Pattern, 0, 1), "none").is_some());
    s.act(Action::Lower(1), &mut doc);
    assert_eq!(s.class_rows(), [2, 1, 0]);
    s.act(Action::Remove(Table::Class, 1), &mut doc);
    assert_eq!(s.project.pointer("/net_settings/netclass_assignments").unwrap(), &json!({ "/Y": ["Pulse"] }));
    s.act(Action::Remove(Table::Class, 0), &mut doc);
    assert_eq!(s.rows(Table::Class), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn saving_writes_only_what_changed_and_never_over_someone_else() {
    let (dir, mut doc, mut s) = board(project());
    let read = |f: &str| std::fs::read_to_string(dir.join(f));
    let was = read("a.kicad_pro").unwrap();
    s.act(Action::Save, &mut doc);
    assert!(!s.is_open && read("a.kicad_pro").unwrap() == was && read("a.kicad_dru").is_err());

    let mut s = BoardSetup::open(&doc, LengthUnit::Mm).unwrap();
    s.act(Action::Add(Table::Via), &mut doc);
    assert_eq!(s.entries(Table::Via).len(), 2, "KiCad's entry for the net class comes first");
    s.act(Action::Edit(Cell(Table::Via, 0, 1)), &mut doc);
    s.paste("0.7");
    s.act(Action::Save, &mut doc);
    assert!(s.is_open && s.error.as_deref().unwrap().contains("does not fit"), "{:?}", s.error);
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Via, 0, 1), "0.35"), None);
    // Closing asks once.
    s.act(Action::Close, &mut doc);
    assert!(s.is_open && s.leaving);
    std::fs::write(dir.join("a.kicad_pro"), "{}\n").unwrap();
    s.act(Action::Save, &mut doc);
    assert!(s.is_open && s.error.as_deref().unwrap().contains("another program"));
    assert_eq!(read("a.kicad_pro").unwrap(), "{}\n");
    std::fs::write(dir.join("a.kicad_pro"), &was).unwrap();
    s.act(Action::Save, &mut doc);
    assert!(!s.is_open && read("a.kicad_pro").unwrap().contains("\"drill\": 0.35"));
    // The routing tools offer it, without the entry that stands for the net class.
    assert_eq!(sizes(&dir.join("a.kicad_pcb"), "Via size"), [[0.6, 0.35]]);
    assert!(sizes(&dir.join("a.kicad_pcb"), "Track width").is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rules_are_looked_over_before_they_are_saved() {
    let ok = "(version 1)\n# a ( comment\n(rule \"a )\"\n\t(constraint clearance (min 0.2mm)))\n";
    assert_eq!(check_rules(ok), Ok(()));
    assert_eq!(check_rules(""), Ok(()));
    for (text, line) in [
        ("(version 1)\n(rule a\n (constraint clearance (min 1mm))\n", 2),
        ("(version 1)\n)\n", 2),
        ("(rule a (constraint disallow track))", 1),
        ("(version 1)\n\n(rule a)\n", 3),
        ("(version 1)\n(rule a (constraint disallow track))\n(rule a (constraint disallow via))", 3),
        ("(version 1)\n(rule \"a (constraint disallow track))", 2),
        ("(version 1)\n(ruel a)", 2),
        ("(version 1)\n(rule a (constraint disallow via))\n\nrule\n", 4),
    ] {
        assert_eq!(check_rules(text).unwrap_err().0, line, "{text}");
    }
}

#[test]
#[ignore = "requires the real Blood library"]
fn a_stackup_is_made_and_grows_in_one_undo_step() {
    let (dir, mut doc, mut s) = board(project());
    let was = doc.text().unwrap();
    s.act(Action::MakeStackup, &mut doc);
    assert_eq!(s.rows(Table::Layer), 9);
    assert!((s.thickness() - 1.6).abs() < 1e-9);
    s.act(Action::Copper(true), &mut doc);
    assert_eq!(s.copper(), ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"]);
    s.act(Action::Copper(true), &mut doc);
    s.act(Action::Copper(false), &mut doc);
    assert_eq!(s.copper().len(), 4);
    // A name and a type for a layer, and the name taken back.
    s.act(Action::Edit(Cell(Table::Name, 1, 1)), &mut doc);
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Name, 1, 2), "Ground"), None);
    assert!(put(&mut s, &mut doc, Cell(Table::Name, 2, 2), "ground").is_some() && put(&mut s, &mut doc, Cell(Table::Name, 2, 2), "a/b").is_some());
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Name, 0, 2), "Top"), None);
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Name, 0, 2), ""), None);
    assert!(s.act(Action::Save, &mut doc), "{:?}", s.error);
    assert_eq!(doc.layers().unwrap().iter().filter(|l| l.copper).count(), 4);
    let text = doc.text().unwrap();
    assert!(text.contains("(0 \"F.Cu\" signal)") && text.contains("(4 \"In1.Cu\" power \"Ground\")") && text.contains("dielectric 3"), "{text}");
    doc.undo().unwrap();
    assert_eq!(doc.text().unwrap(), was);
    assert_eq!(doc.layers().unwrap().iter().filter(|l| l.copper).count(), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Every kind of change on a finished board, saved where `KICAD_TEST_OUT` says, for KiCad to read.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn a_finished_board_takes_new_settings() {
    let from = PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap());
    let out = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap());
    let at = out.join(from.file_name().unwrap());
    for ext in ["kicad_pcb", "kicad_pro", "kicad_dru"] {
        if from.with_extension(ext).is_file() {
            std::fs::copy(from.with_extension(ext), at.with_extension(ext)).unwrap();
        }
    }
    let mut doc = Document::open(&at).unwrap();
    let (text, pro) = (doc.text().unwrap(), std::fs::read_to_string(at.with_extension("kicad_pro")).unwrap());
    let mut s = BoardSetup::open(&doc, LengthUnit::Mm).unwrap();
    assert_eq!(project_text(&s.project).unwrap(), pro, "an unchanged project is written as KiCad wrote it");
    let row = (0..s.rows(Table::Layer)).find(|r| s.open_to(Cell(Table::Layer, *r, 1))).unwrap();
    let was = s.thickness();
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Layer, row, 3), "0.3"), None);
    println!("{} rows of stackup, {was} mm, then {}", s.rows(Table::Layer), s.thickness());
    s.act(Action::Copper(false), &mut doc);
    println!("fewer layers: {:?}", s.error);
    let began = std::time::Instant::now();
    assert!(s.act(Action::Save, &mut doc), "{:?}", s.error);
    println!("board saved in {:?}", began.elapsed());
    assert_eq!(std::fs::read_to_string(at.with_extension("kicad_pro")).unwrap(), pro);
    let new = doc.text().unwrap();
    let (a, b): (Vec<_>, Vec<_>) = (text.lines().collect(), new.lines().collect());
    println!("lines that differ: {} of {}", a.iter().zip(&b).filter(|(a, b)| a != b).count() + a.len().abs_diff(b.len()), a.len());
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == text, "undo gives the same bytes");
    doc.redo().unwrap();
    let mut s = BoardSetup::open(&doc, LengthUnit::Mm).unwrap();
    s.act(Action::Copper(true), &mut doc);
    s.act(Action::Add(Table::Class), &mut doc);
    let class = s.rows(Table::Class) - 1;
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Class, class, 1), "0.6"), None);
    s.act(Action::Add(Table::Pattern), &mut doc);
    s.paste("GND");
    s.act(Action::Edit(Cell(Table::Pattern, s.rows(Table::Pattern) - 1, 1)), &mut doc);
    s.paste("New class");
    s.act(Action::Raise(class), &mut doc);
    s.act(Action::Add(Table::Track), &mut doc);
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Limit, 1, 0), "0.17"), None);
    s.act(Action::Show(Tab::Rules), &mut doc);
    if s.rules.text.is_empty() {
        s.paste("(version 1)\n");
    }
    s.key("end", true, false, None);
    s.paste("(rule \"wide vias\" (condition \"A.Type == 'Via'\") (constraint via_diameter (min 0.95mm)))");
    s.act(Action::Save, &mut doc);
    assert!(!s.is_open, "{:?}", s.error);
    doc.save().unwrap();
}

#[test]
fn the_silkscreen_line_limit_has_the_name_that_its_file_goes_by() {
    let row = LIMIT.iter().position(|c| c.key == "min_silk_line_width").unwrap();
    let silk = Cell(Table::Limit, row, 0);
    // The version, what the file has, what counts, and what is in the file after a change.
    let (old, new) = (json!({ "min_text_thickness": 0.08 }), json!({ "min_silk_line_width": 0.1 }));
    let both = json!({ "min_text_thickness": 0.08, "min_silk_line_width": 0.1 });
    for (version, rules, shown, after) in [
        (json!(2), &old, "0.08", json!({ "min_text_thickness": 0.2 })),
        (json!(3), &both, "0.1", json!({ "min_text_thickness": 0.08, "min_silk_line_width": 0.2 })),
        (json!(4), &new, "0.1", json!({ "min_silk_line_width": 0.2 })),
        (json!(4), &old, "", json!({ "min_text_thickness": 0.08, "min_silk_line_width": 0.2 })),
        (Value::Null, &old, "", json!({ "min_text_thickness": 0.08, "min_silk_line_width": 0.2 })),
    ] {
        let severities: serde_json::Map<String, Value> =
            rules.as_object().unwrap().keys().map(|k| (if k == "min_text_thickness" { "text_thickness" } else { "line_width" }.to_owned(), json!("warning"))).collect();
        let settings = json!({ "meta": { "version": version }, "rules": rules, "rule_severities": severities });
        let (dir, _, mut s) = board(json!({ "board": { "design_settings": settings } }));
        assert_eq!(s.text(silk), shown, "{version} {rules}");
        s.set(silk, "0.2").unwrap();
        assert_eq!(s.project["board"]["design_settings"]["rules"], after, "{version} {rules}");
        // Its severity was renamed with it. One the program does not read counts for nothing.
        assert!(!s.checks[0].iter().any(|n| n == "text_thickness"));
        let check = Cell(Table::Drc, s.checks[0].iter().position(|n| n == "line_width").unwrap(), 0);
        assert_eq!(s.text(check), "warning");
        if !shown.is_empty() {
            s.set(check, "error").unwrap();
            let name = if after.get("min_silk_line_width").is_some() { "line_width" } else { "text_thickness" };
            assert_eq!(s.project["board"]["design_settings"]["rule_severities"][name], "error");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn a_limit_stays_within_what_kicad_takes() {
    let (dir, _, mut s) = board(project());
    let at = |key: &str| Cell(Table::Limit, LIMIT.iter().position(|c| c.key == key).unwrap(), 0);
    for (key, good, bad) in [
        ("min_silk_line_width", "0", "25.1"), ("min_silk_line_width", "25", "-0.1"), ("min_silk_clearance", "-10", "-10.1"),
        ("min_copper_edge_clearance", "-0.01", "-0.02"), ("max_error", "0.1", "0.0005"), ("min_hole_to_hole", "10", "10.5"),
    ] {
        s.set(at(key), good).unwrap();
        assert_eq!(s.text(at(key)), good, "{key}");
        assert!(s.set(at(key), bad).unwrap_err().starts_with("This is from "), "{key} {bad}");
        assert_eq!(s.text(at(key)), good, "{key}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dimension_defaults_round_trip_as_indices_flags_and_nanometres() {
    let (dir, mut doc, mut setup) = board(project());
    let cell = |row| Cell(Table::Dimension, row, 0);
    assert_eq!(setup.text(cell(0)), "automatic");
    assert_eq!(setup.text(cell(6)), "1.27");
    for row in 0..6 {
        setup.act(Action::Edit(cell(row)), &mut doc);
    }
    setup.set(cell(6), "60 mil").unwrap();
    setup.set(cell(7), "0.25 mm").unwrap();
    assert!(setup.set(cell(6), "-1").is_err());
    assert_eq!(setup.project.pointer("/board/design_settings/defaults/dimensions/arrow_length"), Some(&json!(1524000)));
    setup.act(Action::Save, &mut doc);
    assert!(!setup.is_open, "{:?}", setup.error);
    let d = dimensions::Style::of(doc.path());
    assert_eq!((d.units, d.unit_style, d.precision, d.place), (0, 1, 5, 1));
    assert!(!d.short && !d.turns);
    assert_eq!((d.arrow, d.gap), (1.524, 0.25));
    let reopened = BoardSetup::open(&doc, LengthUnit::Mil).unwrap();
    assert_eq!(reopened.text(cell(6)), "60");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn teardrops_have_kicads_limits_and_stay_shares_in_the_project() {
    let (dir, mut doc, mut s) = board(project());
    let cell = |row, key| Cell(Table::Drop, row, DROP.iter().position(|c| c.key == key).unwrap());
    assert_eq!((s.text(cell(0, "length")), s.text(cell(3, "width"))), ("50".into(), "300".into()));
    assert_eq!(put(&mut s, &mut doc, cell(0, "length"), "45 %"), None);
    assert_eq!(put(&mut s, &mut doc, cell(3, "width"), "250"), None);
    assert_eq!(put(&mut s, &mut doc, cell(1, "longest"), "20 mil"), None);
    for bad in ["19", "101", "-1", ""] {
        assert!(put(&mut s, &mut doc, cell(0, "length"), bad).is_some(), "{bad}");
    }
    s.act(Action::Edit(cell(2, "curved")), &mut doc);
    // A track has no zone to prefer.
    assert!(!s.open_to(cell(2, "prefer_zone")) && s.text(cell(2, "prefer_zone")).is_empty());
    s.act(Action::Save, &mut doc);
    assert_eq!(s.error, None);
    let saved = project_of(&dir.join("a.kicad_pcb")).unwrap();
    let of = |i| teardrops::Style::of_project(&saved, i);
    assert_eq!((of(0).length, of(3).width, of(1).longest, of(2).curved), (0.45, 2.5, 0.508, true));
    assert_eq!(saved["net_settings"], project()["net_settings"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires the real Blood library"]
fn a_stack_is_saved_only_when_its_hole_fits() {
    let (dir, mut doc, mut s) = board(project());
    let cell = |column| Cell(Table::Stack, 0, column);
    s.act(Action::Add(Table::Stack), &mut doc);
    s.entries_mut(Table::Stack)[0]["use_netclass"] = json!(false);
    assert_eq!(put(&mut s, &mut doc, cell(6), "0.3"), None);
    assert_eq!(put(&mut s, &mut doc, cell(7), "0.4"), None);
    s.act(Action::Save, &mut doc);
    assert!(s.is_open && s.tab == Tab::Stacks && s.error.as_deref().unwrap().contains("does not fit"), "{:?}", s.error);
    // Without a size of its own there is nothing to compare, nor with the sizes of the class.
    assert_eq!(put(&mut s, &mut doc, cell(6), "0"), None);
    assert!(s.wrong().is_none());
    assert_eq!(put(&mut s, &mut doc, cell(6), "0.3"), None);
    assert!(s.wrong().is_some());
    s.entries_mut(Table::Stack)[0]["use_netclass"] = json!(true);
    assert!(s.wrong().is_none());
    s.entries_mut(Table::Stack)[0]["use_netclass"] = json!(false);
    assert_eq!(put(&mut s, &mut doc, cell(7), "0.1"), None);
    s.act(Action::Save, &mut doc);
    assert!(!s.is_open, "{:?}", s.error);
    let saved = crate::editors::via_stacks::Stack::presets(&dir.join("a.kicad_pcb"));
    assert_eq!(saved.iter().map(|s| (s.size, s.drill, s.by_class)).collect::<Vec<_>>(), [(0.3, 0.1, false)]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn patterns_start_elsewhere_on_each_layer() {
    let (dir, mut doc, mut s) = board(project());
    let file = dir.join("a.kicad_pcb");
    let cell = |row, column| Cell(Table::Offset, row, column);
    assert_eq!((s.rows(Table::Offset), s.text(cell(1, 0)), s.text(cell(1, 2))), (2, "B.Cu".into(), "0".into()));
    assert!(!s.open_to(cell(0, 0)));
    assert_eq!(put(&mut s, &mut doc, cell(1, 1), "-10 mil"), None);
    assert_eq!(put(&mut s, &mut doc, cell(0, 2), "0.5"), None);
    assert!(put(&mut s, &mut doc, cell(0, 2), "far").is_some());
    let own = |s: &BoardSetup| s.part("setup").get("zone_defaults").map(Sexpr::compact);
    let both = r#"(zone_defaults (property (layer "F.Cu") (hatch_position (xy 0 0.5))) (property (layer "B.Cu") (hatch_position (xy -0.254 0))))"#;
    assert_eq!(own(&s).as_deref(), Some(both));
    // Inner layers that go take theirs along.
    s.act(Action::Copper(true), &mut doc);
    let inner = s.copper().iter().position(|l| l == "In2.Cu").unwrap();
    assert_eq!(put(&mut s, &mut doc, cell(inner, 1), "1"), None);
    s.act(Action::Copper(false), &mut doc);
    assert_eq!(own(&s).as_deref(), Some(both));
    s.act(Action::Save, &mut doc);
    assert_eq!(s.error, None);
    let mut s = BoardSetup::open(&doc, LengthUnit::Mm).unwrap();
    assert_eq!(s.text(cell(1, 1)), "-0.254");
    for at in [cell(1, 1), cell(0, 2)] {
        assert_eq!(put(&mut s, &mut doc, at, "0"), None);
    }
    assert_eq!(own(&s), None);
    std::fs::write(&file, BOARD.replace("20260206", "20241229")).unwrap();
    let mut old = Document::open(&file).unwrap();
    let mut s = BoardSetup::open(&old, LengthUnit::Mm).unwrap();
    assert!(put(&mut s, &mut old, cell(0, 1), "1").unwrap().contains("newer KiCad"));
    std::fs::remove_dir_all(dir).unwrap();
}

fn empty() -> Value {
    json!({ "board": { "design_settings": { "defaults": {}, "meta": { "version": 4 } } } })
}
fn all_pages() -> Vec<Table> {
    let mut all = vec![Table::TextDefault, Table::Format, Table::Mask, Table::Meander, Table::Zone, Table::Profile, Table::Lane(0), Table::Hop(0), Table::SheetClass, Table::Assign, Table::When(0)];
    all.extend((0..PAGES.len()).map(Table::Rule));
    all
}

#[test]
fn every_new_page_takes_every_value_and_reads_it_back() {
    let (dir, mut doc, mut s) = board(empty());
    for add in all_pages().into_iter().filter(|t| !t.is_list() && !matches!(t, Table::TextDefault | Table::Meander)) {
        s.act(Action::Add(add), &mut doc);
        assert_eq!(s.error, None, "{add:?}");
        s.key("escape", false, false, None);
    }
    for table in all_pages() {
        let rows = s.row_ids(table);
        assert!(!rows.is_empty(), "{table:?}");
        for row in rows {
            for column in 0..if table.is_list() { 1 } else { table.columns().len() } {
                let cell = Cell(table, row, column);
                if !s.open_to(cell) {
                    continue;
                }
                if let Choice(all) = kind_of(cell) {
                    // A click goes to the next one, or says why it does not.
                    let was = s.text(cell);
                    s.act(Action::Edit(cell), &mut doc);
                    let at = all.iter().position(|c| *c == was).unwrap_or_else(|| panic!("{cell:?} shows {was:?}"));
                    assert!(s.error.is_some() || s.text(cell) == all[(at + 1) % all.len()], "{cell:?}: {was} to {}", s.text(cell));
                    continue;
                }
                // What it shows can be typed.
                let shown = s.text(cell);
                if !shown.is_empty() {
                    s.begin(cell);
                    s.field.as_mut().unwrap().1.text += " ";
                    s.key("enter", false, false, None);
                    assert_eq!((s.error.clone(), s.text(cell)), (None, shown), "{cell:?}");
                }
            }
        }
    }
    // KiCad opens what is saved.
    s.act(Action::Import, &mut doc);
    assert!(s.error.is_some());
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Assign, 0, 0), "Amp"), None);
    s.act(Action::Save, &mut doc);
    assert_eq!(s.error, None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn defaults_have_kicads_values_and_limits() {
    let (dir, mut doc, mut s) = board(empty());
    let text = |r, c| Cell(Table::TextDefault, r, c);
    assert_eq!((0..7).map(|c| s.text(text(1, c))).collect::<Vec<_>>(), ["Copper Layers", "0.2", "1.5", "1.5", "0.3", "no", "no"]);
    assert!(!s.open_to(text(2, 2)) && s.open_to(text(2, 1)));
    assert!(put(&mut s, &mut doc, text(0, 1), "0.001").unwrap().contains("0.005"));
    // Smaller letters get thinner lines, as in KiCad.
    assert_eq!(put(&mut s, &mut doc, text(0, 3), "0.2"), None);
    assert_eq!(s.text(text(0, 4)), "0.05");
    assert!(put(&mut s, &mut doc, text(0, 4), "0.3").unwrap().contains("quarter"));
    assert_eq!(s.project.pointer("/board/design_settings/defaults/silk_text_size_v"), Some(&json!(0.2)));

    let zone = |key: &str| Cell(Table::Zone, defaults::ZONE.iter().position(|c| c.key == key).unwrap(), 0);
    assert_eq!([s.text(zone("min_clearance")), s.text(zone("pad_connection")), s.text(zone("border_display_style"))], ["0.5", "thermal reliefs", "hatched edge"]);
    s.act(Action::Edit(zone("pad_connection")), &mut doc);
    assert_eq!(s.project.pointer("/board/design_settings/defaults/zones/pad_connection"), Some(&json!(2)));
    assert!(put(&mut s, &mut doc, zone("hatch_smoothing_level"), "4").is_some());

    assert!(put(&mut s, &mut doc, Cell(Table::Meander, 1, 1), "3").unwrap().contains("least"));
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Meander, 1, 5), "50"), None);
    assert_eq!(s.project.pointer("/board/design_settings/tuning_pattern_settings/diff_pair_defaults"), Some(&json!({ "corner_radius_percentage": 50 })));

    // In the board: the mask, and dashes.
    let mask = |key: &str| Cell(Table::Mask, defaults::MASK.iter().position(|c| c.key == key).unwrap(), 0);
    assert_eq!(put(&mut s, &mut doc, mask("pad_to_paste_clearance_ratio"), "-5 %"), None);
    assert_eq!(put(&mut s, &mut doc, mask("solder_mask_min_width"), "0.1"), None);
    assert_eq!(put(&mut s, &mut doc, mask("pad_to_mask_clearance"), "-0.05"), None);
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Format, 0, 0), "8"), None);
    assert_eq!(s.part("setup").compact(), "(setup (pad_to_mask_clearance -0.05) (solder_mask_min_width 0.1) (pad_to_paste_clearance_ratio -0.05) (pcbplotparams (dashed_line_dash_ratio 8)))");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn profiles_and_component_classes_are_written_as_kicad_reads_them() {
    let (dir, mut doc, mut s) = board(project());
    for t in [Table::Profile, Table::Lane(0), Table::Lane(0), Table::Hop(0), Table::Assign, Table::When(0), Table::When(0)] {
        s.act(Action::Add(t), &mut doc);
        assert_eq!(s.error, None, "{t:?}");
        s.key("escape", false, false, None);
    }
    s.act(Action::Add(Table::Lane(0)), &mut doc);
    assert!(s.error.as_ref().unwrap().contains("Every copper layer"));
    for (cell, typed) in [
        (Cell(Table::Class, 1, 9), "prof"),
        (Cell(Table::Class, 1, 10), "#FF8000"),
        (Cell(Table::Profile, 0, 0), "USB"),
        (Cell(Table::Profile, 0, 3), "2.4"),
        (Cell(Table::Profile, 0, 6), "70"),
        (Cell(Table::Lane(0), 0, 3), "0.18"),
        (Cell(Table::Lane(0), 0, 5), "60.5"),
        (Cell(Table::Lane(0), 1, 1), ""),
        (Cell(Table::Hop(0), 0, 4), "12.5"),
        (Cell(Table::Assign, 0, 0), "Amp"),
        (Cell(Table::When(0), 0, 1), "U1, U2*"),
    ] {
        assert_eq!(put(&mut s, &mut doc, cell, typed), None, "{cell:?}");
    }
    let class = &s.project["net_settings"]["classes"][1];
    assert_eq!([&class["tuning_profile"], &class["pcb_color"]], ["USB", "rgb(255, 128, 0)"]);
    let p = &s.project["tuning_profiles"]["tuning_profiles_impedance_geometric"][0];
    assert_eq!([&p["frequency"], &p["via_prop_delay"]], [&json!(2.4e9), &json!(7_000_000)]);
    assert_eq!(p["layer_entries"][0], json!({ "bottom_reference_layer": "B.Cu", "delay": 6_050_000, "diff_pair_gap": 0, "signal_layer": "F.Cu", "top_reference_layer": "UNDEFINED", "width": 180_000 }));
    assert_eq!([&p["layer_entries"][1]["top_reference_layer"], &p["via_overrides"][0]["delay"]], [&json!("UNDEFINED"), &json!(12_500_000)]);
    assert!(put(&mut s, &mut doc, Cell(Table::Lane(0), 1, 0), "F.Cu").unwrap().contains("already"));
    assert!(put(&mut s, &mut doc, Cell(Table::Hop(0), 0, 0), "In7.Cu").is_some());

    // The second condition of a kind is numbered, and moves up when it is the only one.
    let when = |s: &BoardSetup| s.project["component_class_settings"]["assignments"][0]["conditions"].clone();
    assert_eq!(when(&s), json!({ "REFERENCE": { "primary": "U1, U2*" }, "REFERENCE-1": {} }));
    s.act(Action::Edit(Cell(Table::When(0), 0, 0)), &mut doc);
    assert_eq!(when(&s), json!({ "FOOTPRINT": {}, "REFERENCE": {} }));
    s.act(Action::Edit(Cell(Table::When(0), 0, 0)), &mut doc);
    assert_eq!(when(&s)["SIDE"], json!({ "primary": "Any" }));
    assert!(put(&mut s, &mut doc, Cell(Table::When(0), 0, 1), "left").is_some());
    s.act(Action::Remove(Table::When(0), 1), &mut doc);
    assert_eq!(s.rows(Table::When(0)), 1);
    // Without its profile a class has none.
    s.act(Action::Remove(Table::Profile, 0), &mut doc);
    assert_eq!(s.project["net_settings"]["classes"][1]["tuning_profile"], "");
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Class, 1, 10), ""), None);
    assert_eq!(s.text(Cell(Table::Class, 1, 10)), "");
    assert!(put(&mut s, &mut doc, Cell(Table::Class, 1, 10), "orange-ish").is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rules_are_edited_on_their_pages_and_undone() {
    let (dir, mut doc, mut s) = board(project());
    let table = Table::Rule(0);
    s.act(Action::Show(Tab::Rule(0)), &mut doc);
    s.act(Action::Add(table), &mut doc);
    s.act(Action::Copy(0), &mut doc);
    assert_eq!(s.row_ids(table), [0, 1]);
    s.unit = LengthUnit::Mil;
    assert_eq!(put(&mut s, &mut doc, Cell(table, 1, 1), "12"), None);
    assert_eq!(put(&mut s, &mut doc, Cell(table, 1, 3), "b.cu"), None);
    assert!(put(&mut s, &mut doc, Cell(table, 1, 3), "In9.Cu").unwrap().contains("not a layer"));
    assert!(s.rules.text.contains("(constraint clearance (min 12mil))") && s.rules.text.contains("(layer \"B.Cu\")"));
    let was = s.rules.text.clone();
    s.act(Action::Shift { page: 0, rule: 1, up: true }, &mut doc);
    assert_ne!(s.rules.text, was);
    s.key("z", true, false, None);
    assert_eq!(s.rules.text, was);
    s.act(Action::Save, &mut doc);
    assert_eq!(s.error, None);
    assert_eq!(std::fs::read_to_string(dir.join("a.kicad_dru")).unwrap(), was);
    // Broken text is not touched from a page.
    s.rules.text += "(rule";
    s.act(Action::Add(table), &mut doc);
    assert!(s.error.is_some() && s.rows(table) == 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn settings_come_from_another_board_whole_or_not_at_all() {
    let (other, _, _) = board(json!({
        "board": { "design_settings": { "defaults": { "silk_line_width": 0.3, "apply_defaults_to_fp_text": true, "zones": { "min_clearance": 0.9 } }, "rules": { "min_clearance": 0.11, "min_text_thickness": 0.07 }, "track_widths": [0.0, 0.7], "meta": { "version": 3 } } },
        "net_settings": { "classes": [{ "name": "Default" }, { "name": "RF" }], "netclass_patterns": [{ "netclass": "RF", "pattern": "RF*" }] },
    }));
    std::fs::write(other.join("a.kicad_dru"), "(version 1)\n(rule x (constraint clearance (min 1mm)))\n").unwrap();
    let text = std::fs::read_to_string(other.join("a.kicad_pcb")).unwrap();
    std::fs::write(other.join("a.kicad_pcb"), text.replace("(pad_to_mask_clearance 0)", "(pad_to_mask_clearance 0.07)").replace("(thickness 1.6)", "(thickness 0.8)")).unwrap();

    let (dir, mut doc, mut s) = board(project());
    let from = other.join("a.kicad_pcb");
    s.act(Action::Tick(5), &mut doc);
    s.act(Action::Import, &mut doc);
    assert!(s.error.is_some());
    s.pick(Some(from.with_extension("kicad_pro")));
    assert!(s.import_from.is_none() && s.error.take().is_some());
    s.pick(Some(from.clone()));
    s.act(Action::Import, &mut doc);
    assert_eq!(s.error, None);
    assert_eq!(s.project["board"]["design_settings"]["rules"], json!({ "min_clearance": 0.11, "min_silk_line_width": 0.07 }));
    assert_eq!((s.class_name(1), s.rules.text.is_empty()), ("Power".into(), true));
    s.ticks = [true; 15];
    s.act(Action::Import, &mut doc);
    assert_eq!(s.error, None);
    assert_eq!((s.class_name(1), s.rows(Table::Track)), ("RF".into(), 1));
    assert_eq!(s.project["net_settings"]["netclass_assignments"]["/X"], json!(["Power"]));
    assert!(s.rules.text.contains("(rule x") && s.part("general").compact().contains("0.8") && s.part("setup").compact().contains("0.07"));

    // A layer in use would be lost: nothing changes.
    std::fs::write(&from, text.replace("(0 \"F.Cu\" signal) ", "")).unwrap();
    let (dir2, mut doc2, mut s) = board(project());
    s.import_from = Some(from);
    s.ticks = [true; 15];
    s.act(Action::Import, &mut doc2);
    assert!(s.error.as_ref().unwrap().contains("F.Cu is in use"), "{:?}", s.error);
    assert!(!s.changed());
    s.import_from = Some(dir2.join("a.kicad_pcb"));
    s.act(Action::Import, &mut doc2);
    assert!(s.error.as_ref().unwrap().contains("that is open"));
    for d in [dir, dir2, other] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Writes a board with a rule of every page, a tuning profile and component classes, for KiCad to read.
#[test]
#[ignore = "requires BLOOD_SETUP_OUT, a folder to write to"]
fn a_project_with_every_page_for_kicad() {
    let out = PathBuf::from(std::env::var("BLOOD_SETUP_OUT").unwrap());
    let (dir, mut doc, mut s) = board(project());
    for t in all_pages().into_iter().filter(|t| !t.is_list() && !matches!(t, Table::TextDefault | Table::Meander)) {
        s.act(Action::Add(t), &mut doc);
        assert_eq!(s.error, None, "{t:?}");
        s.key("escape", false, false, None);
    }
    for t in [Table::TextDefault, Table::Meander, Table::Zone, Table::Format, Table::Mask] {
        for row in 0..s.rows(t) {
            for column in 0..if t.is_list() { 1 } else { t.columns().len() } {
                let cell = Cell(t, row, column);
                if s.open_to(cell) {
                    let new = match kind_of(cell) {
                        Choice(all) => all[(row + column) % all.len()].to_owned(),
                        Count => "2".into(),
                        Number => if t == Table::Zone { "0.7".into() } else { "4".into() },
                        Signed => "-7".into(),
                        // Lines thin enough for the letters, and the least height below the greatest.
                        _ => ["0.31", "0.12", "1.31", "1.47", "0.27"][column].into(),
                    };
                    s.set(cell, &new).unwrap_or_else(|e| panic!("{cell:?} {new}: {e}"));
                }
            }
        }
    }
    for (cell, typed) in [(Cell(Table::Class, 1, 9), "Profile 1"), (Cell(Table::Class, 1, 10), "#FF800080"), (Cell(Table::Assign, 0, 0), "Amp"), (Cell(Table::When(0), 0, 1), "U1,U2"), (Cell(Table::Lane(0), 0, 3), "0.18"), (Cell(Table::Lane(0), 0, 5), "60.5"), (Cell(Table::Hop(0), 0, 4), "12.5"), (Cell(Table::Profile, 0, 6), "70")] {
        s.set(cell, typed).unwrap();
    }
    assert!(s.wrong().is_none(), "{:?}", s.wrong());
    for (end, text) in [("kicad_pro", project_text(&s.project).unwrap()), ("kicad_dru", s.rules.text.clone())] {
        std::fs::write(out.join("a").with_extension(end), text).unwrap();
    }
    std::fs::write(out.join("a.kicad_pcb"), BOARD.replace("(setup (pad_to_mask_clearance 0))", &s.part("setup").compact())).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// `ZONE_CREATE_HELPER::createNewZone` and `FOOTPRINT::ApplyDefaultSettings`.
#[test]
fn new_things_on_a_board_start_with_its_defaults() {
    use crate::editors::tools::{Edit, Form, Keepout, Tools, ZoneSpec};
    use crate::engine::dimensions;
    let dir = std::env::temp_dir().join(format!("blood-setup-new-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let write = |zones: Value, more: &[(&str, Value)]| {
        let mut d = json!({ "zones": zones, "silk_text_size_h": 0.8, "silk_text_size_v": 1.0, "silk_text_thickness": 0.12, "silk_text_italic": true, "silk_line_width": 0.13, "fab_text_size_v": 0.7 });
        more.iter().for_each(|(k, v)| d[*k] = v.clone());
        std::fs::write(dir.join("a.kicad_pro"), project_text(&json!({ "board": { "design_settings": { "defaults": d } } })).unwrap()).unwrap();
    };
    write(json!({}), &[]);
    let at = dir.join("a.kicad_pcb");
    std::fs::write(&at, BOARD.replace(r#"(25 "Edge.Cuts" user)"#, r#"(5 "F.SilkS" user) (7 "B.SilkS" user) (25 "Edge.Cuts" user) (35 "F.Fab" user)"#)).unwrap();
    let mut doc = Document::open(&at).unwrap();
    let points = vec![[0., 0.], [9., 0.], [9., 9.]];
    let last = |doc: &mut Document, key: &str| sexpr::parse(&doc.text().unwrap()).unwrap().all(key).last().unwrap().clone();
    let said = |n: &sexpr::Sexpr, path: &[&str]| n.at(path).map(|v| v.compact()).unwrap_or_default();

    // As KiCad has it without any settings of the board.
    doc.apply(&Edit::Zone { layer: "F.Cu".into(), points: points.clone(), spec: ZoneSpec::default() }).unwrap();
    let plain = last(&mut doc, "zone");
    assert_eq!((said(&plain, &["hatch"]), said(&plain, &["connect_pads"])), ("(hatch edge 0.5)".into(), "(connect_pads (clearance 0.5))".into()));

    write(json!({ "border_display_style": 1, "border_hatch_pitch": 0.8, "corner_smoothing": 2, "corner_radius": 0.4, "remove_islands": 2, "min_island_area": 7.5, "pad_connection": 3,
        "fill_mode": 1, "hatch_thickness": 1.2, "hatch_gap": 1.7, "hatch_orientation": 45.0, "hatch_smoothing_level": 2, "hatch_smoothing_value": 0.3,
        "min_clearance": 0.3, "min_thickness": 0.2, "thermal_relief_gap": 0.4, "thermal_relief_spoke_width": 0.6 }), &[]);
    // The tool takes the figures up, but for the one that the person chose.
    let mut tools = Tools::default();
    tools.zone.thermal_gap = 0.45;
    tools.follow_board(dimensions::Style::of(doc.path()));
    let z = &tools.zone;
    assert_eq!((z.clearance, z.min_thickness, z.thermal_gap, z.thermal_bridge, z.solid), (0.3, 0.2, 0.45, 0.6, false));
    doc.apply(&Edit::Zone { layer: "F.Cu".into(), points: points.clone(), spec: tools.zone.clone() }).unwrap();
    let zone = last(&mut doc, "zone");
    let fill = "(fill (mode hatch) (thermal_gap 0.45) (thermal_bridge_width 0.6) (smoothing fillet) (radius 0.4) (island_removal_mode 2) (island_area_min 7.5) (hatch_thickness 1.2) (hatch_gap 1.7) (hatch_orientation 45) (hatch_smoothing_level 2) (hatch_smoothing_value 0.3) (hatch_border_algorithm hatch_thickness) (hatch_min_hole_area 0.15))";
    assert_eq!(said(&zone, &["fill"]), fill);
    assert_eq!((said(&zone, &["hatch"]), said(&zone, &["connect_pads"])), ("(hatch full 0.8)".into(), "(connect_pads thru_hole_only (clearance 0.3))".into()));
    // One made of a drawing is the same; pads that the person wants solid are; silkscreen has no islands.
    let ids = doc.apply(&Edit::Graphic { layer: "F.SilkS".into(), width: 0.1, shape: crate::editors::tools::Graphic::Circle([20., 20.], 3.) }).unwrap();
    doc.apply(&Edit::Convert { ids, to: Form::Zone { spec: ZoneSpec { solid: true, ..tools.zone.clone() } }, layer: "F.Cu".into(), keep: true, around: None }).unwrap();
    let made = last(&mut doc, "zone");
    assert_eq!((said(&made, &["fill"]), said(&made, &["connect_pads"])), (fill.into(), "(connect_pads yes (clearance 0.3))".into()));
    doc.apply(&Edit::Zone { layer: "F.SilkS".into(), points: points.clone(), spec: tools.zone.clone() }).unwrap();
    let silk = last(&mut doc, "zone");
    assert_eq!((said(&silk, &["fill", "smoothing"]), said(&silk, &["fill", "island_removal_mode"])), ("(smoothing fillet)".into(), "(island_removal_mode 0)".into()));
    // A rule area has the outline only.
    doc.apply(&Edit::Zone { layer: "F.Cu".into(), points, spec: ZoneSpec { keepout: Some(Keepout::default()), ..ZoneSpec::default() } }).unwrap();
    let area = last(&mut doc, "zone");
    assert_eq!((said(&area, &["hatch"]), said(&area, &["fill", "mode"])), ("(hatch full 0.8)".into(), String::new()));

    // Text is as wide for its height, and as slanted, as its layer's.
    doc.apply(&Edit::Text { layer: "F.SilkS".into(), at: [1., 1.], text: "x".into(), height: 2., pen: Some(0.24) }).unwrap();
    assert_eq!(said(&last(&mut doc, "gr_text"), &["effects", "font"]), "(font (size 2 1.6) (thickness 0.24) (italic yes))");

    let part = r#"(footprint "P" (version 20241229) (generator "pcbnew") (layer "F.Cu")
        (property "Reference" "REF**" (at 0 -2 0) (layer "F.SilkS") (effects (font (size 2 2) (thickness 0.3))))
        (property "Value" "P" (at 0 2 0) (layer "F.Fab") (effects (font (size 2 2) (thickness 0.3))))
        (fp_text user "t" (at 0 3 0) (unlocked yes) (layer "B.SilkS") (effects (font (size 2 2) (thickness 0.3))))
        (fp_line (start 0 0) (end 1 0) (stroke (width 0.5) (type solid)) (layer "F.SilkS"))
        (fp_line (start 0 0) (end 1 0) (stroke (width 0.5) (type solid)) (layer "F.Cu"))
        (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu")))"#;
    std::fs::create_dir_all(dir.join("T.pretty")).unwrap();
    std::fs::write(dir.join("T.pretty/P.kicad_mod"), part).unwrap();
    let lib_id = dir.join("T.pretty/P.kicad_mod").to_str().unwrap().to_owned();
    let mut place = |what: &[&str]| {
        write(json!({}), &what.iter().map(|w| (*w, json!(true))).collect::<Vec<_>>());
        doc.apply(&Edit::PlaceFootprint { lib_id: lib_id.clone(), at: [30., 30.], angle: 0. }).unwrap();
        let fp = last(&mut doc, "footprint");
        let font = |n: &sexpr::Sexpr| said(n, &["effects", "font"]);
        let fields: Vec<String> = fp.all("property").take(2).map(font).collect();
        let text = fp.get("fp_text").unwrap();
        (fields, (font(text), text.at(&["effects", "justify"]).is_some(), text.flag("unlocked")), fp.all("fp_line").map(|l| said(l, &["stroke", "width"])).collect::<Vec<_>>())
    };
    let own = "(font (size 2 2) (thickness 0.3))".to_owned();
    let silk = "(font (size 1 0.8) (thickness 0.12) (italic yes))".to_owned();
    assert_eq!(place(&[]), (vec![own.clone(); 2], (own.clone(), false, true), vec!["(width 0.5)".into(); 2]));
    assert_eq!(place(&["apply_defaults_to_fp_fields"]), (vec![silk.clone(), "(font (size 0.7 1) (thickness 0.15))".into()], (own.clone(), false, true), vec!["(width 0.5)".into(); 2]));
    assert_eq!(place(&["apply_defaults_to_fp_text", "apply_defaults_to_fp_shapes"]), (vec![own; 2], (silk, true, true), vec!["(width 0.13)".into(), "(width 0.5)".into()]));
    std::fs::remove_dir_all(dir).unwrap();
}

/// The three buttons beside a layer of a tuning profile. The figures are those of KiCad's calculators for the stackup it takes when the
/// board says none: 1.51 mm of FR4 at 4.5 between two layers.
#[test]
fn a_tuning_profile_works_out_its_sizes() {
    let (dir, mut doc, mut s) = board(project());
    let lane = |c| Cell(Table::Lane(0), 0, c);
    let work = |s: &mut BoardSetup, doc: &mut Document, wanted| {
        s.act(Action::WorkOut { profile: 0, row: 0, wanted }, doc);
        s.error.take()
    };
    s.act(Action::Add(Table::Profile), &mut doc);
    s.act(Action::Add(Table::Lane(0)), &mut doc);
    for c in [0, 2] {
        assert_eq!(put(&mut s, &mut doc, lane(c), ["F.Cu", "", "B.Cu"][c]), None);
    }
    s.set_default(Cell(Table::Profile, 0, 2), "0").unwrap();
    assert!(work(&mut s, &mut doc, Wanted::Width).unwrap().contains("impedance"));
    s.set_default(Cell(Table::Profile, 0, 2), "50").unwrap();
    assert_eq!(work(&mut s, &mut doc, Wanted::Width), None);
    let [w, d] = [3, 5].map(|c| s.default_raw(lane(c)).unwrap().parse::<f64>().unwrap());
    assert!((2.7..3.).contains(&w) && (60. ..63.).contains(&d), "{w} {d}");
    // The delay alone stays, and the width too.
    assert_eq!(work(&mut s, &mut doc, Wanted::Delay), None);
    assert!((s.default_raw(lane(5)).unwrap().parse::<f64>().unwrap() - d).abs() < 1e-3);
    assert_eq!(s.default_raw(lane(3)).unwrap(), plain(w));
    // A pair needs one of the two first.
    s.set_default(Cell(Table::Profile, 0, 1), "differential").unwrap();
    s.set_default(Cell(Table::Profile, 0, 2), "90").unwrap();
    assert!(work(&mut s, &mut doc, Wanted::Width).unwrap().contains("gap"));
    s.set_default(lane(3), "1").unwrap();
    assert_eq!(work(&mut s, &mut doc, Wanted::Gap), None);
    let gap = s.default_raw(lane(4)).unwrap();
    s.set_default(lane(3), "0.5").unwrap();
    assert_eq!(work(&mut s, &mut doc, Wanted::Width), None);
    let w: f64 = s.default_raw(lane(3)).unwrap().parse().unwrap();
    assert!((w - 1.).abs() < 2e-5, "{w} {gap}");
    s.set_default(lane(2), "").unwrap();
    assert!(work(&mut s, &mut doc, Wanted::Width).unwrap().contains("below"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dashes_on_a_board_are_as_long_as_it_says() {
    let (dir, mut doc, mut s) = board(project());
    let text = std::fs::read_to_string(dir.join("a.kicad_pcb")).unwrap();
    let line = r#"(gr_line (start 0 5) (end 10 5) (stroke (width 0.1) (type dash)) (layer "Edge.Cuts") (uuid "21111111-1111-4111-8111-111111111111"))"#;
    std::fs::write(dir.join("a.kicad_pcb"), text.replace("(segment", &format!("{line}\n(segment"))).unwrap();
    let mut doc2 = Document::open(&dir.join("a.kicad_pcb")).unwrap();
    std::mem::swap(&mut doc, &mut doc2);
    s.act(Action::Close, &mut doc);
    let pieces = |doc: &mut Document| doc.scene().unwrap().items().iter().filter(|i| matches!(i.shape, crate::canvas::Shape::Line([_, a], [_, b], _) if a == b && a.abs() == 5.)).count();
    // Marks of 11 and gaps of 4 widths, then of 3 and 2.
    assert_eq!(pieces(&mut doc), 7);
    let mut s = BoardSetup::open(&doc, LengthUnit::Mm).unwrap();
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Format, 0, 0), "4"), None);
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Format, 1, 0), "1"), None);
    s.act(Action::Save, &mut doc);
    assert!(!s.is_open, "{:?}", s.error);
    assert_eq!(pieces(&mut doc), 20);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn what_lives_elsewhere_opens_only_when_nothing_is_lost() {
    let (dir, mut doc, mut s) = board(project());
    for (id, _) in view::ELSEWHERE {
        assert!(crate::ui::command_palette::default_commands().iter().any(|c| c.id == id), "{id} is not a command");
        s.is_open = true;
        s.act(Action::Elsewhere(id), &mut doc);
        assert!(!s.is_open && s.error.is_none(), "{id}");
    }
    s.is_open = true;
    assert_eq!(put(&mut s, &mut doc, Cell(Table::Class, 1, 1), "0.33"), None);
    s.act(Action::Elsewhere("tools.text_variables"), &mut doc);
    assert!(s.is_open && s.error.is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn every_check_has_a_severity_and_kicads_when_the_project_has_none() {
    let (dir, _, mut s) = board(json!({}));
    let row = |s: &BoardSetup, t: Table, name: &str| Cell(t, (0..s.rows(t)).find(|r| s.check_name(t, *r) == name).unwrap(), 0);
    assert!(s.rows(Table::Drc) > 80 && s.rows(Table::Erc) > 55);
    for (table, name, usual) in [(Table::Drc, "clearance", "error"), (Table::Drc, "missing_courtyard", "ignore"), (Table::Drc, "hole_to_hole", "warning"), (Table::Erc, "similar_labels", "warning"), (Table::Erc, "pin_to_pin", "error"), (Table::Erc, "footprint_filter", "ignore")] {
        assert_eq!(s.text(row(&s, table, name)), usual, "{name}");
    }
    // Looking changes nothing. Setting one writes that one.
    assert!(!s.changed());
    let courtyard = row(&s, Table::Drc, "missing_courtyard");
    s.set(courtyard, "warning").unwrap();
    assert_eq!(s.project.pointer("/board/design_settings/rule_severities"), Some(&json!({ "missing_courtyard": "warning" })));
    assert!(matches!(kind_of(row(&s, Table::Erc, "pin_to_pin")), Choice(&["error", "ignore"])));
    assert_eq!(s.check_title(Table::Drc, 0), (Some("Electrical"), "Items shorting two nets".into()));
    std::fs::remove_dir_all(dir).unwrap();

    // The name that KiCad 8 used, a warning about pins, and a check that only the file knows.
    let (dir, _, mut s) = board(json!({ "board": { "design_settings": { "rule_severities": { "hole_near_hole": "ignore", "my_check": "error" } } }, "erc": { "rule_severities": { "pin_to_pin": "warning" } } }));
    let holes = row(&s, Table::Drc, "hole_to_hole");
    assert_eq!((s.text(holes), s.text(row(&s, Table::Erc, "pin_to_pin"))), ("ignore".into(), "error".into()));
    s.set(holes, "error").unwrap();
    assert_eq!(s.text(holes), "error");
    let last = s.rows(Table::Drc) - 1;
    assert_eq!(s.check_title(Table::Drc, last), (Some("Others in this Project"), "My check".into()));
    assert!(!s.checks[0].iter().any(|n| n == "hole_near_hole"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// The lists are KiCad's own: names, texts, order and usual severities.
#[test]
#[ignore = "requires KiCad's source in KICAD_SOURCE"]
fn the_checks_are_those_of_kicads_source() {
    let source = PathBuf::from(std::env::var("KICAD_SOURCE").unwrap());
    let read = |file: &str| std::fs::read_to_string(source.join(file)).unwrap();
    for (table, class, items, settings, map) in [
        (Table::Drc, "DRC_ITEM", "pcbnew/drc/drc_item.cpp", "pcbnew/board_design_settings.cpp", "m_DRCSeverities"),
        (Table::Erc, "ERC_ITEM", "eeschema/erc/erc_item.cpp", "eeschema/erc/erc_settings.cpp", "m_ERCSeverities"),
    ] {
        let (items, settings) = (read(items), read(settings).replace(' ', ""));
        let listed = items.split("::allItemTypes(").nth(1).unwrap().split(&format!("{class}::heading_internal")).next().unwrap();
        let mark = format!("{class}::");
        let names: Vec<&str> = listed.lines().filter(|l| !l.trim().starts_with("//")).flat_map(|l| l.split(mark.as_str()).skip(1)).map(|n| n.split([',', ' ']).next().unwrap()).collect();
        assert_eq!(names.len(), severities::all(table).len(), "{class}");
        for (name, (key, title, usual)) in names.iter().zip(severities::all(table)) {
            let made = items.split(&format!("{class} {class}::{name}(")).nth(1).unwrap().split(");").next().unwrap();
            let code = made.split(',').next().unwrap().trim();
            let quoted = title.replace('"', "\\\"");
            if *key == severities::PINS {
                assert!(quoted.starts_with("Conflict problem between pins"));
                continue;
            }
            // A long text is in several pieces.
            assert!(made.replace("\"\n", "\n").split('\n').map(|l| l.trim().trim_start_matches('"')).collect::<String>().contains(&quoted), "{made} {quoted}");
            if !key.is_empty() {
                assert!(made.contains(&format!("\"{key}\"")), "{made} {key}");
                let said = settings.split(&format!("{map}[{code}]=RPT_SEVERITY_")).nth(1).map_or("error".into(), |s| s.split(';').next().unwrap().to_lowercase());
                assert_eq!(said, *usual, "{key}");
            }
        }
    }
}
