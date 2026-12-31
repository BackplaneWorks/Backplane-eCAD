use super::*;
use crate::editors::sexpr::parse;
use serde_json::json;

const MM: LengthUnit = LengthUnit::Mm;
fn shown(rows: &Rows, tab: Tab) -> Vec<Vec<String>> {
    rows[&tab].iter().map(|r| r.cells.iter().map(|c| c.shown(MM)).collect()).collect()
}
fn board() -> Rows {
    let tree = parse(r#"(kicad_pcb (version 20261031) (generator "pcbnew") (title_block (title "Lamp") (rev "B"))
	(layers (0 "F.Cu" signal "Top") (4 "In1.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user "F.Silkscreen"))
	(footprint "Lib:R_0603" (layer "F.Cu") (uuid "f1") (at 10 20) (descr "Resistor SMD") (tags "chip")
		(property "Reference" "R10" (at 0 0) (layer "F.SilkS")) (property "Value" "4k7" (at 0 0) (layer "F.Fab"))
		(property "MPN" "ERJ-3" (at 0 0) (layer "F.Fab") (hide yes))
		(pad "1" thru_hole circle (at 0 0) (size 1.7 1.7) (drill 1) (layers "*.Cu" "*.Mask") (uuid "p1"))
		(pad "2" thru_hole oval (at 3 0) (size 2 3) (drill oval 1 2) (layers "*.Cu" "*.Mask") (uuid "p2"))
		(pad "" np_thru_hole circle (at 6 0) (size 1 1) (drill 1) (layers "*.Cu" "*.Mask") (uuid "p3")))
	(footprint "Lib:C_0402" (layer "B.Cu") (uuid "f2") (at 30 20)
		(property "Reference" "R9" (at 0 0) (layer "F.SilkS")) (property "Value" "100n" (at 0 0) (layer "F.Fab")))
	(via (at 1 1) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "GND") (uuid "v1"))
	(via (at 2 1) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "GND") (uuid "v2"))
	(via blind (at 3 1) (size 0.6) (drill 0.3) (layers "B.Cu" "In1.Cu") (net "GND") (uuid "v3"))
	(zone (net "GND") (layers "F.Cu" "B.Cu") (uuid "z1") (name "Fill") (priority 3) (polygon (pts (xy 1 2) (xy 11 2) (xy 11 12) (xy 1 12)))
		(filled_polygon (layer "F.Cu") (pts (xy 0 0) (xy 4 0) (xy 4 5) (xy 0 5))) (filled_polygon (layer "B.Cu") (pts (xy 0 0) (xy 1 0) (xy 1 5) (xy 0 5))))
	(gr_text "${TITLE} rev ${REVISION}" (at 5 6) (layer "F.SilkS") (uuid "t1"))
	(group "Input" (uuid "g1") (members "f1" "f2"))
)"#).unwrap();
    let net = |name: &str, open| NetRow { name: name.into(), class: "Default".into(), pads: 2, vias: 0, tracks: 0., down: 0., open };
    on_board(&tree, Path::new("/x/lamp.kicad_pcb"), &json!({}), "", vec![net("", 0), net("GND", 2), net("/A", 0)])
}

#[test]
fn a_board_is_listed_as_kicad_lists_it() {
    let rows = board();
    assert_eq!(shown(&rows, Footprints), [
        ["R10", "4k7", "Top", "10.000 mm", "20.000 mm", "Lib:R_0603", "Resistor SMD"],
        ["R9", "100n", "B.Cu", "30.000 mm", "20.000 mm", "Lib:C_0402", ""],
    ]);
    let zone = &shown(&rows, Zones)[0];
    assert_eq!(zone[..6], ["Fill", "GND", "Top,B.Cu", "3", "1.000 mm", "2.000 mm"]);
    assert_eq!(rows[&Zones][0].cells[6], Cell::Area(25.));
    assert_eq!(shown(&rows, Text), [["Text", "Lamp rev B", "F.Silkscreen", "5.000 mm", "6.000 mm"]]);
    assert_eq!(shown(&rows, Nets), [["GND", "Default"], ["/A", "Default"]]);
    assert_eq!(shown(&rows, Ratsnest), [["GND", "Default"]]);
    assert_eq!(shown(&rows, Drills), [
        ["1", "Round", "1.000 mm", "1.000 mm", "PTH", "Pad", "Top", "B.Cu"],
        ["1", "Slot", "1.000 mm", "2.000 mm", "PTH", "Pad", "Top", "B.Cu"],
        ["1", "Round", "1.000 mm", "1.000 mm", "NPTH", "Pad", "Top", "B.Cu"],
        ["2", "Round", "0.300 mm", "0.300 mm", "PTH", "Via", "Top", "B.Cu"],
        ["1", "Round", "0.300 mm", "0.300 mm", "PTH", "Via", "In1.Cu", "B.Cu"],
    ]);
    assert_eq!(rows[&Drills][3].place, Place::Items(None, vec!["v1".into(), "v2".into()]));
    for t in Tab::BOARD.into_iter().chain(Tab::SHEET) {
        assert!(rows.get(&t).into_iter().flatten().all(|r| r.cells.len() == t.columns().len()), "{t:?}");
    }
}

#[test]
fn rows_are_found_and_sorted() {
    let rows = board();
    let find = |tab: Tab, query: &str, also: [bool; 2]| arranged(&rows[&tab], tab, query, also, (0, false), MM);
    // As people count: R9 before R10. Backwards the other way.
    assert_eq!(find(Footprints, "", [true, false]), [1, 0]);
    assert_eq!(arranged(&rows[&Footprints], Footprints, "", [true, false], (0, true), MM), [0, 1]);
    assert_eq!(arranged(&rows[&Footprints], Footprints, "", [true, false], (3, false), MM), [0, 1]);
    for (query, also, found) in [
        ("r1", [true, false], &[0][..]),
        ("erj", [true, false], &[0]),
        ("erj", [false, false], &[]),
        ("0603", [true, false], &[]),
        ("0603", [true, true], &[0]),
        ("chip", [true, true], &[0]),
        ("R?", [true, false], &[1, 0]),
        ("^r9$", [true, false], &[1]),
        ("/r(9|7)/", [true, false], &[1]),
        ("(", [true, false], &[]),
    ] {
        assert_eq!(find(Footprints, query, also), found, "{query}");
    }
    assert_eq!(find(Text, "${TITLE}", [true, false]), [0]);
    assert_eq!(find(Text, "lamp", [true, false]), [0]);
    assert_eq!(find(Drills, "npth", [true, false]), [2]);
}

#[test]
fn figures_are_compared() {
    for (query, text, is) in [
        ("ihold>4", "ihold=5 vce=30", true),
        ("ihold>4", "ihold=3", false),
        ("r<=10k", "R:4.7k", true),
        ("r<=1k", "R:4.7k", false),
        ("vce=", "vce=30", true),
        ("vce>=30", "Vce:30", true),
        ("c<1u", "c=100n", true),
    ] {
        assert_eq!(Wanted::new(query).is(text), is, "{query} in {text}");
    }
}

/// KICAD_TEST_SHEET: a project of several sheets.
#[test]
#[ignore = "KICAD_TEST_SHEET"]
fn every_copy_of_a_sheet_is_listed() {
    let root = PathBuf::from(std::env::var_os("KICAD_TEST_SHEET").unwrap());
    let tree = HierarchyTree::from_root(&root).unwrap();
    let sheets: Vec<_> = tree.unique_files().into_iter().map(|f| (f.clone(), parse(&std::fs::read_to_string(&f).unwrap()).unwrap())).collect();
    let project = serde_json::from_slice(&std::fs::read(root.with_extension("kicad_pro")).unwrap()).unwrap();
    let rows = on_sheets(&sheets, &tree, &project, "");
    let count = |keys: &[&str]| sheets.iter().map(|(f, s)| tree.find_by_file(f).len() * s.items().iter().filter(|n| keys.contains(&n.key())).count()).sum::<usize>();
    assert_eq!(rows[&Symbols].len() + rows[&Power].len(), count(&["symbol"]));
    assert_eq!(rows[&Labels].len(), count(&["label", "global_label", "hierarchical_label", "directive_label", "netclass_flag"]));
    assert!(rows[&Symbols].len() > 50 && rows[&Power].len() > 10);
    let refs = shown(&rows, Symbols);
    assert!(refs.iter().all(|r| !r[0].is_empty() && !r[0].contains('?') && !r[3].is_empty()), "{:?}", refs.iter().find(|r| r[0].contains('?')));
    let units = refs.iter().filter(|r| r[0].ends_with(|c: char| c.is_ascii_uppercase())).count();
    println!("{} symbols, {units} units, {} power, {} labels, {} texts", refs.len(), rows[&Power].len(), rows[&Labels].len(), rows[&SheetText].len());
}
