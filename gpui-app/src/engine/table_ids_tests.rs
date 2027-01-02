use super::*;
use crate::engine::{Document, Edit};
use std::fs;

const TABLE: &str = "(table\n\t\t(column_count 1)\n\t\t(uuid \"t\")\n\t\t(cells (table_cell \"(table (uuid x))\" (uuid \"c\")))\n\t)";

/// As "a table has no id of its own in a file of KiCad 9" in Blood.
#[test]
fn a_table_has_no_id_in_a_file_of_kicad_9() {
    let clean = TABLE.replace("\n\t\t(uuid \"t\")", "");
    for (root, old, new) in [("kicad_pcb", 20241229, 20250907), ("kicad_sch", 20250114, 20250425)] {
        assert_eq!(filed(format!("({root} (version {old}) (uuid \"b\")\n\t{TABLE}\n\t{TABLE}\n)")), format!("({root} (version {old}) (uuid \"b\")\n\t{clean}\n\t{clean}\n)"));
        for same in [format!("({root} (version {old}) (uuid \"b\") {clean})"), format!("({root} (version {new}) {TABLE})"), format!("({root} (version {old}) (group \"g\" (uuid \"t\")))")] {
            assert_eq!(filed(same.clone()), same);
        }
    }
    let part = |table: &str| format!("(kicad_pcb (version 20241229) (footprint \"L:A\" (uuid \"f\") {table}))");
    assert_eq!(filed(part(TABLE)), part(&clean));
}

fn cells(ids: &str) -> String {
    format!(
        r#"(table (column_count 1) {ids}(border (external yes) (header yes) (stroke (width 0.1) (type solid))) (separators (rows yes) (cols yes) (stroke (width 0.1) (type solid))) (column_widths 10) (row_heights 5)
		(cells (table_cell "A" (start 10 10) (end 20 15) (margins 1 1 1 1) (span 1 1) (layer "F.SilkS") (uuid "11111111-0000-4000-8000-000000000012") (effects (font (size 1 1) (thickness 0.15))))))"#
    )
}
fn file_with(sheet: bool, ids: &str) -> String {
    if sheet {
        let table = cells(ids).replace("(layer \"F.SilkS\")", "(fill (type none))").replace("(start 10 10) (end 20 15)", "(exclude_from_sim no) (at 10 10 0) (size 10 5)");
        format!(
            r#"(kicad_sch (version 20250114) (generator "eeschema") (generator_version "9.0") (uuid "11111111-0000-4000-8000-0000000000ff") (paper "A4") (lib_symbols)
	{table}
	(wire (pts (xy 50.8 50.8) (xy 63.5 50.8)) (stroke (width 0) (type default)) (uuid "11111111-0000-4000-8000-000000000001"))
	(sheet_instances (path "/" (page "1")))
)
"#
        )
    } else {
        format!(
            r#"(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (net 0 "")
	{}
	(gr_line (start 50 50) (end 60 50) (stroke (width 0.1) (type solid)) (layer "F.SilkS") (uuid "11111111-0000-4000-8000-000000000001"))
)
"#,
            cells(ids)
        )
    }
}
/// The ids of tables in a file.
fn ids_of_tables(text: &str) -> usize {
    let tree = sexpr::parse(text).unwrap();
    tree.all("table").filter(|t| t.get("uuid").is_some()).count()
}
fn saved(doc: &mut Document, file: &Path) -> String {
    let mut saving = doc.begin_save().unwrap().unwrap();
    saving.write().unwrap();
    doc.finish_save(saving).unwrap();
    assert!(!doc.dirty() && !doc.written_elsewhere());
    let mut again = Document::open(file).unwrap();
    assert!(!again.dirty() && again.take_notice().is_none());
    fs::read_to_string(file).unwrap()
}

#[test]
#[ignore = "requires the real Blood library"]
fn files_of_kicad_9_with_a_table_are_saved_without_its_id() {
    let dir = tempfile::tempdir().unwrap();
    for sheet in [false, true] {
        let file = dir.path().join(if sheet { "a.kicad_sch" } else { "a.kicad_pcb" });
        for damaged in [false, true] {
            let id = if damaged { "(uuid \"11111111-0000-4000-8000-000000000011\") " } else { "" };
            fs::write(&file, file_with(sheet, id)).unwrap();
            let mut doc = Document::open(&file).unwrap();
            let opened = doc.text().unwrap();
            assert_eq!(ids_of_tables(&opened), 1, "it goes by one here");
            assert_eq!((doc.dirty(), doc.take_notice().is_some_and(|n| n.contains("tables had an id"))), (damaged, damaged));
            if damaged {
                assert_eq!(ids_of_tables(&saved(&mut doc, &file)), 0);
                // One step, which changes nothing that is drawn.
                doc.undo().unwrap();
                assert_eq!(doc.text().unwrap(), file_with(sheet, id));
                doc.redo().unwrap();
                assert_eq!(doc.text().unwrap(), opened);
            }
            let line = doc.find("11111111-0000-4000-8000-000000000001").unwrap();
            doc.apply(&Edit::Move { ids: vec![line], delta: [2.54, 0.] }).unwrap();
            let now = saved(&mut doc, &file);
            assert_eq!((ids_of_tables(&now), now.contains("11111111-0000-4000-8000-000000000012")), (0, true));
            doc.undo().unwrap();
            assert_eq!(doc.text().unwrap(), opened);
            // The table itself is edited by its id, and the other ways to save leave it out, too.
            let table = doc.find(&sexpr::parse(&opened).unwrap().get("table").unwrap().get("uuid").unwrap().arg(0)).unwrap();
            doc.apply(&Edit::Move { ids: vec![table], delta: [2.54, 0.] }).unwrap();
            let copy = dir.path().join(if sheet { "b.kicad_sch" } else { "b.kicad_pcb" });
            doc.save_copy(&copy).unwrap();
            assert_eq!(ids_of_tables(&fs::read_to_string(&copy).unwrap()), 0);
            doc.save().unwrap();
            assert_eq!(fs::read_to_string(&copy).unwrap(), fs::read_to_string(&file).unwrap());
            fs::remove_file(&copy).unwrap();
        }
    }
}

/// Scripts write such files, and KiCad gives the ids.
#[test]
#[ignore = "requires the real Blood library"]
fn a_board_with_a_text_or_a_table_without_an_id_opens() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.kicad_pcb");
    let text = "(gr_text \"T\" (at 30 30 0) (layer \"F.SilkS\") (effects (font (size 1 1) (thickness 0.15))))\n\t(gr_line (start 50 50)";
    for version in ["20241229", "20260206"] {
        fs::write(&file, file_with(false, "").replace("(gr_line (start 50 50)", text).replace("20241229", version)).unwrap();
        let mut doc = Document::open(&file).unwrap();
        assert!(!doc.dirty() && doc.take_notice().is_none());
        let line = doc.find("11111111-0000-4000-8000-000000000001").unwrap();
        doc.apply(&Edit::Move { ids: vec![line], delta: [1., 0.] }).unwrap();
        let now = sexpr::parse(&saved(&mut doc, &file)).unwrap();
        assert!(now.get("gr_text").unwrap().get("uuid").is_some());
        assert_eq!(now.get("table").unwrap().get("uuid").is_some(), version == "20260206");
    }
}

/// Moving, undoing and redoing a table takes a time that grows with its cells, not with their square.
#[test]
#[ignore = "requires the real Blood library"]
fn a_large_table_is_edited_in_a_time_that_fits_it() {
    let board = |count: usize| {
        let cell = |i: usize| {
            let (x, y) = (10 + i % 10 * 10, 10 + i / 10 * 5);
            format!(r#"(table_cell "c{i}" (start {x} {y}) (end {} {}) (margins 1 1 1 1) (span 1 1) (layer "F.SilkS") (uuid "11111111-0000-4000-8000-{i:012}") (effects (font (size 1 1) (thickness 0.15))))"#, x + 10, y + 5)
        };
        let all = (0..count).map(cell).collect::<Vec<_>>().join("\n");
        let heights = vec!["5"; count / 10].join(" ");
        format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
	(table (column_count 10) (uuid "22222222-0000-4000-8000-000000000001") (layer "F.SilkS") (border (external yes) (header yes) (stroke (width 0.1) (type solid))) (separators (rows yes) (cols yes) (stroke (width 0.1) (type solid))) (column_widths 10 10 10 10 10 10 10 10 10 10) (row_heights {heights}) (cells {all})))
"#)
    };
    let dir = tempfile::tempdir().unwrap();
    // The shortest of several times, which what else the computer does changes least.
    let time = |count: usize| {
        let file = dir.path().join(format!("{count}.kicad_pcb"));
        fs::write(&file, board(count)).unwrap();
        let mut doc = Document::open(&file).unwrap();
        let scene = doc.scene().unwrap();
        let cell = doc.hits_seen([15., 12.], 0.5, &scene).unwrap()[0];
        let table = doc.owner(cell).unwrap();
        doc.apply(&Edit::Move { ids: vec![table], delta: [1., 0.] }).unwrap();
        let mut least = f64::MAX;
        for _ in 0..4 {
            let began = std::time::Instant::now();
            doc.undo().unwrap();
            doc.redo().unwrap();
            least = least.min(began.elapsed().as_secs_f64());
        }
        least
    };
    let (small, large) = (time(300), time(2400));
    println!("note: {small:.4} s with 300 cells, {large:.4} s with 2,400");
    assert!(large < small * 24., "{small} s with 300 cells, {large} s with 2,400");
}
