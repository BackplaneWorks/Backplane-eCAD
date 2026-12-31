use super::*;
use core::prelude::v1::test;

const MM: i64 = 1_000_000;
fn part(id: u64, reference: &str, x: i64, y: i64) -> Numbered {
    let at = [x * MM, y * MM];
    Numbered { id, reference: reference.into(), at, text: at, front: true, ..Default::default() }
}
fn back(p: Numbered) -> Numbered {
    Numbered { front: false, ..p }
}
fn locked(p: Numbered) -> Numbered {
    Numbered { locked: true, ..p }
}
fn how() -> Renumber {
    Renumber { grid: MM, sides: [Side { start: Some(1), ..Default::default() }, Side::default()], ..Default::default() }
}
/// All references afterwards, by id.
fn after(how: &Renumber, parts: &[Numbered], selected: &[u64]) -> String {
    let found = how.plan(parts, &selected.iter().copied().collect()).unwrap();
    let name = |p: &Numbered| found.changes.iter().find(|c| c.0 == p.id).map_or(&p.reference, |c| &c.2).clone();
    parts.iter().map(name).collect::<Vec<_>>().join(" ")
}

#[test]
fn every_order_goes_as_it_says_on_both_sides() {
    // 1 2
    // 3 4
    let four = [part(1, "R9", 0, 0), part(2, "R8", 10, 0), part(3, "R7", 0, 10), part(4, "R6", 10, 10)];
    let front = ["R1 R2 R3 R4", "R2 R1 R4 R3", "R3 R4 R1 R2", "R4 R3 R2 R1", "R1 R3 R2 R4", "R2 R4 R1 R3", "R3 R1 R4 R2", "R4 R2 R3 R1"];
    for (order, wanted) in front.into_iter().enumerate() {
        assert_eq!(after(&Renumber { order, ..how() }, &four, &[]), wanted, "{}", ORDERS[order]);
    }
    // Seen from the back, 2 is left of 1.
    let four = four.map(back);
    let behind = ["R2 R1 R4 R3", "R1 R2 R3 R4", "R4 R3 R2 R1", "R3 R4 R1 R2", "R3 R1 R4 R2", "R4 R2 R3 R1", "R1 R3 R2 R4", "R2 R4 R1 R3"];
    for (order, wanted) in behind.into_iter().enumerate() {
        assert_eq!(after(&Renumber { order, ..how() }, &four, &[]), wanted, "{}", ORDERS[order]);
    }
}

#[test]
fn places_that_round_to_the_same_are_one_row() {
    let mut parts = [part(1, "C5", 0, 0), part(2, "C6", -5, 0), part(3, "C7", 5, 0)];
    parts[0].at[1] = -400_000;
    parts[2].at[1] = 400_000;
    assert_eq!(after(&how(), &parts, &[]), "C2 C1 C3");
    assert_eq!(after(&Renumber { grid: 100_000, ..how() }, &parts, &[]), "C1 C2 C3");
    parts[2].text = [-9 * MM, 0];
    assert_eq!(after(&Renumber { by_text: true, ..how() }, &parts, &[]), "C3 C2 C1");
    assert_eq!(
        [-1600, -1500, -900, -600, -500, 500, 501, 1600].map(|v| rounded(v, 1000)),
        [-2000, -1000, 1000, 1000, 0, 0, 1000, 2000]
    );
}

#[test]
fn negative_coordinates_match_kicad_round_to_grid() {
    // KiCad 17.4 `DIALOG_BOARD_REANNOTATE::RoundToGrid` checks `aCoord < 0` after subtracting
    // `aCoord % aGrid`, so `(-grid, -grid/2)` rounds to `+grid` rather than `-grid`.
    assert_eq!(rounded(-254_000, 254_000), -254_000);
    assert_eq!(rounded(-253_999, 254_000), 254_000);
    assert_eq!(rounded(-200_000, 254_000), 254_000);
    assert_eq!(rounded(-127_001, 254_000), 254_000);
    assert_eq!(rounded(-127_000, 254_000), 0);
    assert_eq!(rounded(-1_750_000, MM), -2 * MM);

    // Grid 1 mm: Y = -0.75 mm rounds to +1 mm, so ascending rows puts Y = 0 first.
    let mut at_neg = part(1, "R9", 0, 0);
    at_neg.at[1] = -750_000;
    let at_zero = part(2, "R8", 0, 0);
    assert_eq!(after(&how(), &[at_neg, at_zero], &[]), "R2 R1");

    // Grid 0.254 mm: Y = -0.2 mm rounds to +0.254 mm, so ascending rows puts Y = 0 first.
    let mut at_neg_mil = part(1, "R9", 0, 0);
    at_neg_mil.at[1] = -200_000;
    let at_zero_mil = part(2, "R8", 0, 0);
    assert_eq!(after(&Renumber { grid: 254_000, ..how() }, &[at_neg_mil, at_zero_mil], &[]), "R2 R1");
}

#[test]
fn numbers_of_what_stays_are_not_given_again() {
    let parts = [part(1, "R9", 0, 0), locked(part(2, "R1", 1, 0)), part(3, "R3", 2, 0), part(4, "TP2", 3, 0), back(part(5, "R4", 4, 0)), part(6, "U1", 5, 0)];
    let keep = |keep: &[&str]| Renumber { keep: keep.iter().map(|k| k.to_string()).collect(), keep_locked: true, ..how() };
    assert_eq!(after(&keep(&["TP"]), &parts, &[]), "R2 R1 R3 TP2 R4 U1");
    // A pattern is about the whole reference, and one word with a number is that part.
    assert_eq!(after(&keep(&["*3*", "TP2"]), &parts, &[]), "R2 R1 R3 TP2 R4 U1");
    assert_eq!(after(&keep(&["T*"]), &parts, &[]), "R2 R1 R3 TP2 R4 U1");
    assert_eq!(after(&keep(&["T"]), &parts, &[]), "R2 R1 R3 TP1 R4 U1");
    let scope = |scope| Renumber { scope, ..how() };
    assert_eq!(after(&scope(Scope::Front), &parts, &[]), "R1 R2 R3 TP1 R4 U1");
    assert_eq!(after(&scope(Scope::Back), &parts, &[]), "R9 R1 R3 TP2 R2 U1");
    assert_eq!(after(&scope(Scope::Selected), &parts, &[1]), "R2 R1 R3 TP2 R4 U1");
}

#[test]
fn each_side_has_its_start_and_its_prefix() {
    let parts = [part(1, "R9", 0, 0), part(2, "C3", 1, 0), back(part(3, "R5", 2, 0)), back(part(4, "L5", 3, 0))];
    let with = |front: (u64, &str, bool), back: (Option<u64>, &str, bool)| {
        let side = |start, prefix: &str, remove| Side { start, prefix: prefix.into(), remove };
        Renumber { sides: [side(Some(front.0), front.1, front.2), side(back.0, back.1, back.2)], ..how() }
    };
    assert_eq!(after(&with((10, "", false), (None, "", false)), &parts, &[]), "R10 C10 R11 L1");
    assert_eq!(after(&with((1, "", false), (Some(100), "B_", false)), &parts, &[]), "R1 C1 B_R100 B_L100");
    // Only once, and away again.
    let again = [part(1, "F_R2", 0, 0), part(2, "R1", 1, 0)];
    assert_eq!(after(&with((1, "F_", false), (None, "", false)), &again, &[]), "F_R1 F_R2");
    assert_eq!(after(&with((1, "F_", true), (None, "", false)), &again, &[]), "R1 R2");
    assert!(with((1, "R", true), (None, "", false)).plan(&parts, &Default::default()).unwrap_err().contains("only a number"));
}

#[test]
fn what_cannot_be_numbered_stays_and_two_of_one_name_are_refused() {
    let parts = [part(1, "REF**", 0, 0), part(2, "", 1, 0), part(3, "R1A", 2, 0), part(4, "R7", 3, 0), Numbered { below: true, ..part(5, "R8", 4, 0) }];
    let found = how().plan(&parts, &Default::default()).unwrap();
    assert_eq!((found.bare, found.tailed, found.suffixed), (vec!["REF**".into(), String::new()], vec!["R1A".into()], 0));
    // R1A holds the 1.
    assert_eq!(after(&how(), &parts, &[]), "REF**  R1A R2 R3");
    // On a sub-sheet R8 may be R plus the suffix 8.
    let suffixes = Renumber { suffixes: true, ..how() };
    assert_eq!(after(&suffixes, &parts, &[]), "REF**  R1A R2 R8");
    assert_eq!(suffixes.plan(&parts, &Default::default()).unwrap().suffixed, 1);
    let twice = [locked(part(1, "J1", 0, 0)), locked(part(2, "J1", 1, 0)), part(3, "R2", 2, 0)];
    assert_eq!(Renumber { keep_locked: true, ..how() }.plan(&twice, &Default::default()).unwrap_err(), "More than one part would be J1");
    assert_eq!(after(&how(), &twice, &[]), "J1 J2 R1");
}

#[test]
fn a_footprint_is_read_with_its_text_where_it_is() {
    let of = |more: &str| read(7, &crate::editors::sexpr::parse(&format!(r#"(footprint "L:F" {more} (property "Reference" "R3" (at 2 0 0)))"#)).unwrap());
    let p = of(r#"(locked yes) (layer "B.Cu") (at 10 20 90) (path "/a/b")"#);
    assert_eq!((p.at, p.text), ([10 * MM, 20 * MM], [10 * MM, 18 * MM]));
    assert_eq!((p.reference.as_str(), p.front, p.locked, p.below), ("R3", false, true, true));
    let p = of(r#"(layer "F.Cu") (at 1 1) (path "/a")"#);
    assert_eq!((p.text, p.front, p.locked, p.below), ([3 * MM, MM], true, false, false));
}

#[cfg(unix)]
#[test]
fn a_project_that_is_away_is_not_one_without_suffixes() {
    let folder = std::env::temp_dir().join(format!("kb-project-link-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let (board, target) = (folder.join("a.kicad_pcb"), folder.join("away.json"));
    assert!(project_settings(&board).unwrap().is_null());
    std::os::unix::fs::symlink(&target, board.with_extension("kicad_pro")).unwrap();
    assert!(project_settings(&board).unwrap_err().contains("cannot be read"));
    for (value, on) in [("true", true), ("false", false), ("\"true\"", false)] {
        std::fs::write(&target, format!(r#"{{"text_variables":{{"SITE":"https://a.b"}}, /* note */ "schematic":{{"annotation":{{"reused_sheet_suffixes":{value}}}}}}}"#)).unwrap();
        assert_eq!(adds_suffixes(&project_settings(&board).unwrap()), on);
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Compare our Geographical Reannotate plan against the file saved by released KiCad 17.4's
/// Reannotate dialog on `pic_programmer.kicad_pcb` with default settings (order 0, 0.5 mm grid,
/// Scope::All, front start 1).
#[test]
#[ignore = "requires ROW68_KICAD174_DIR with reannotate_pic.kicad_pcb and real Blood library"]
fn matches_released_kicad174_geographical_reannotate_on_pic_programmer() {
    let out_dir = PathBuf::from(std::env::var_os("ROW68_KICAD174_DIR").unwrap());
    let src_path = std::env::var_os("KICAD_REF").map_or("/usr/share/kicad".into(), PathBuf::from).join("demos/pic_programmer/pic_programmer.kicad_pcb");
    let kicad_saved = out_dir.join("reannotate_pic.kicad_pcb");

    let mut doc = Document::open(&src_path).unwrap();
    let parts = doc.numbered().unwrap();
    let how = Renumber {
        order: 0,
        by_text: false,
        grid: 500_000, // 0.5000 mm default in KiCad 17.4's dialog
        scope: Scope::All,
        keep_locked: false,
        keep: Vec::new(),
        sides: [
            Side { start: Some(1), prefix: String::new(), remove: false },
            Side { start: None, prefix: String::new(), remove: false },
        ],
        suffixes: false,
    };
    let plan = how.plan(&parts, &Default::default()).unwrap();
    let mut ours_by_id: HashMap<u64, String> = parts.iter().map(|p| (p.id, p.reference.clone())).collect();
    for (id, _, new_ref) in &plan.changes {
        ours_by_id.insert(*id, new_ref.clone());
    }
    let mut ours_by_uuid: BTreeMap<String, String> = BTreeMap::new();
    for p in &parts {
        let u = doc.uuid(p.id).unwrap();
        ours_by_uuid.insert(u, ours_by_id[&p.id].clone());
    }

    let kicad_tree = crate::editors::sexpr::parse(&std::fs::read_to_string(&kicad_saved).unwrap()).unwrap();
    let mut kicad_by_uuid: BTreeMap<String, String> = BTreeMap::new();
    for fp in kicad_tree.all("footprint") {
        let u = fp.get("uuid").or_else(|| fp.get("tstamp")).map(|n| n.arg(0)).unwrap_or_default();
        let r = fp
            .all("property")
            .find(|p| p.arg(0) == "Reference")
            .map(|p| p.arg(1))
            .unwrap_or_default();
        if !u.is_empty() {
            kicad_by_uuid.insert(u, r);
        }
    }

    assert_eq!(ours_by_uuid.len(), kicad_by_uuid.len(), "footprint count mismatch");
    let diffs: Vec<_> = ours_by_uuid
        .iter()
        .filter(|(u, r)| kicad_by_uuid.get(*u) != Some(*r))
        .map(|(u, r)| format!("{u}: ours={r} kicad={:?}", kicad_by_uuid.get(u)))
        .collect();
    assert!(
        diffs.is_empty(),
        "Geographical Reannotate differs from KiCad 17.4 on {} of {} footprints:\n{}",
        diffs.len(),
        ours_by_uuid.len(),
        diffs.join("\n")
    );
    eprintln!(
        "Row 68 Reannotate vs released KiCad 17.4: {}/{} footprints matched ({} changed)",
        ours_by_uuid.len(),
        ours_by_uuid.len(),
        plan.changes.len()
    );
}
