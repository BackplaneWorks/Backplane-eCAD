use super::*;
use crate::editors::schematic_hierarchy::HierarchyTree;
use crate::engine::{Document, Edit};
use std::path::PathBuf;

const BOARD: &str = r#"(kicad_pcb (version 20240108) (generator "pcbnew") (layers (0 "F.Cu" signal))
  (net 0 "") (net 3 "GND")
  (footprint "L:P" (version 1) (layer "F.Cu") (uuid "a") (pad "1" smd rect (at 0 0) (net 3 "GND") (uuid "b")) (pad "2" smd rect (at 1 0) (net 0 "") (uuid "c")))
  (segment (start 0 0) (end 1 0) (width 0.2) (layer "F.Cu") (net 3) (uuid "d"))
  (group "" (uuid "e") (members "a" "d" "gone")))"#;

#[test]
fn numbered_nets_become_names() {
    let clip = Clip::parse(BOARD).unwrap();
    assert!(clip.board && clip.items.len() == 3);
    let nets: Vec<_> = clip.items[0].all("pad").map(|p| p.get("net").map(|n| n.compact())).collect();
    assert_eq!(nets, [Some(r#"(net "GND")"#.into()), None]);
    assert_eq!(clip.items[1].get("net").unwrap().compact(), r#"(net "GND")"#);
}

#[test]
fn a_group_keeps_the_members_that_came_with_it() {
    let mut items = Clip::parse(BOARD).unwrap().items;
    renew(&mut items);
    let id = |i: usize| items[i].get("uuid").unwrap().arg(0);
    let members = items[2].get("members").unwrap();
    assert_eq!((members.items().len(), members.arg(0), members.arg(1)), (3, id(0), id(1)));
    assert!(id(0) != "a" && id(0).len() == 36);
}

#[test]
fn a_taken_number_gives_the_first_free_one() {
    let used = ["R1", "R2", "R4", "#PWR001"].map(String::from).into();
    let now = |name: &str| numbered(name, &used);
    assert_eq!([now("R1"), now("R9"), now("R?"), now("#PWR001"), now("TP")], ["R3", "R9", "R?", "#PWR002", "TP"]);
}

#[test]
fn a_footprint_goes_between_old_and_new_boards() {
    for (old, new) in [("(at 1.5 -2 90)", "(translate 1.5 -2) (rotate 90)"), ("(at 1 2)", "(translate 1 2) (rotate 0)")] {
        let [old, new] = [old.to_owned(), format!("(transform {new} (scale 1 1))")].map(|p| sexpr::parse(&format!("(footprint \"L:P\" {p} (attr smd))")).unwrap());
        for (from, to, newer) in [(&old, &new, true), (&new, &old, false), (&new, &new, true), (&old, &old, false)] {
            let mut n = from.clone();
            placed_as(&mut n, newer).unwrap();
            assert_eq!(n.compact(), to.compact());
        }
    }
    let mut scaled = sexpr::parse("(footprint \"L:P\" (transform (translate 1 2) (scale 2 1)))").unwrap();
    assert!(placed_as(&mut scaled, false).is_err());
}

#[test]
fn a_definition_takes_its_drawings_along_to_another_name() {
    let def = sexpr::parse(r#"(symbol "Device:C_Small" (symbol "C_Small_0_1") (symbol "C_Small_1_1"))"#).unwrap();
    assert_eq!(renamed(&def, "C_Small_1").compact(), r#"(symbol "C_Small_1" (symbol "C_Small_1_0_1") (symbol "C_Small_1_1_1"))"#);
}

#[test]
fn other_text_is_refused() {
    for text in ["", "hello", "(hello", "(a) (b)", "(kicad_pcb (version 1))"] {
        assert!(Clip::parse(text).unwrap_err().starts_with("There is nothing"), "{text}");
    }
}

#[test]
fn hierarchical_sheet_clipboard_renews_uuids_shifts_and_deduplicates() {
    let sh_uuid = "11111111-1111-4111-8111-111111111111";
    let text = format!(
        r#"(lib_symbols)
    (sheet (at 20 20) (size 30 20) (uuid "{sh_uuid}")
      (property "Sheetname" "Channel 1" (at 20 19 0))
      (property "Sheetfile" "channel.kicad_sch" (at 20 41 0))
      (pin "VIN" input (at 20 25 180) (uuid "22222222-2222-4222-8222-222222222222"))
      (instances (project "demo" (path "/root-1" (page "2")))))"#
    );
    let mut clip = Clip::parse(&text).unwrap();
    assert!(!clip.board && clip.items.len() == 1);
    let orig = HashMap::from([(0usize, clip.items[0].clone())]);

    // Copy+paste while original sheet is still present: UUID renews, Sheetname deduplicates.
    renew(&mut clip.items);
    board_edits::shift(&mut clip.items[0], [10.0, 5.0]);
    let target = sexpr::parse(&format!(
        r#"(kicad_sch (uuid "root-1")
      (sheet (at 20 20) (size 30 20) (uuid "{sh_uuid}")
        (property "Sheetname" "Channel 1" (at 20 19 0))
        (property "Sheetfile" "channel.kicad_sch" (at 20 41 0))
        (instances (project "demo" (path "/root-1" (page "2"))))))"#
    ))
    .unwrap();
    let paths = sexpr::parse(r#"(instances (project "demo" (path "/root-1")))"#).unwrap();
    fit_pasted_sheets(&mut clip.items, &target, &paths, std::path::Path::new(""), &orig).unwrap();

    let sh = &clip.items[0];
    assert_ne!(sh.get("uuid").unwrap().arg(0), sh_uuid);
    assert_ne!(sh.get("pin").unwrap().get("uuid").unwrap().arg(0), "22222222-2222-4222-8222-222222222222");
    assert_eq!(sh.get("at").unwrap().compact(), "(at 30 25)");
    assert_eq!(sh.get("size").unwrap().compact(), "(size 30 20)");
    assert_eq!(sh.get("pin").unwrap().get("at").unwrap().compact(), "(at 30 30 180)");
    let name = sh.all("property").find(|p| p.arg(0) == "Sheetname").unwrap().arg(1);
    let file = sh.all("property").find(|p| p.arg(0) == "Sheetfile").unwrap().arg(1);
    assert_eq!(name, "Channel 2");
    assert_eq!(file, "channel.kicad_sch");
    assert_eq!(sh.at(&["instances", "project", "path"]).unwrap().arg(0), "/root-1");
    assert_eq!(sh.at(&["instances", "project", "path", "page"]).unwrap().arg(0), "3");

    // Cut+paste back into the same parent (original sheet no longer in target): preserves sheet UUID + Sheetname + page.
    let mut cut_clip = Clip::parse(&text).unwrap();
    renew(&mut cut_clip.items);
    let empty_target = sexpr::parse(r#"(kicad_sch (uuid "root-1"))"#).unwrap();
    fit_pasted_sheets(&mut cut_clip.items, &empty_target, &paths, std::path::Path::new(""), &orig).unwrap();
    let cut_sh = &cut_clip.items[0];
    assert_eq!(cut_sh.get("uuid").unwrap().arg(0), sh_uuid);
    assert_eq!(cut_sh.all("property").find(|p| p.arg(0) == "Sheetname").unwrap().arg(1), "Channel 1");
    assert_eq!(cut_sh.at(&["instances", "project", "path", "page"]).unwrap().arg(0), "2");

    assert_eq!(cut_sh.at(&["pin", "uuid"]).unwrap().arg(0), "22222222-2222-4222-8222-222222222222");
    let mut other = Clip::parse(&text).unwrap();
    renew(&mut other.items);
    let dest = sexpr::parse(r#"(instances (project "demo" (path "/root-1/other")))"#).unwrap();
    fit_pasted_sheets(&mut other.items, &empty_target, &dest, std::path::Path::new(""), &orig).unwrap();
    assert_ne!(other.items[0].get("uuid").unwrap().arg(0), sh_uuid);

    // Direct and indirect recursive sheet paste are both refused.
    let dir = std::env::temp_dir().join(format!("kb-sheet-cycle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("channel.kicad_sch"),
        r#"(kicad_sch (uuid "ch-file-uuid") (sheet (uuid "sub") (property "Sheetfile" "root.kicad_sch")))"#,
    )
    .unwrap();
    std::fs::write(dir.join("root.kicad_sch"), r#"(kicad_sch (uuid "root-1"))"#).unwrap();
    let mut self_clip = Clip::parse(&text).unwrap();
    let ch_target = sexpr::parse(r#"(kicad_sch (uuid "ch-file-uuid"))"#).unwrap();
    let err_self = fit_pasted_sheets(&mut self_clip.items, &ch_target, &paths, &dir, &orig).unwrap_err();
    assert!(err_self.contains("recursive"), "unexpected error: {err_self}");
    let mut indirect_clip = Clip::parse(&text).unwrap();
    let err_indirect = fit_pasted_sheets(&mut indirect_clip.items, &empty_target, &paths, &dir, &orig).unwrap_err();
    assert!(err_indirect.contains("recursive"), "unexpected error: {err_indirect}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "requires KICAD_TEST_ROOT (with at least one hierarchical sheet) and the real Blood library"]
fn hierarchical_sheet_cut_copy_paste_and_undo() {
    let root = PathBuf::from(std::env::var_os("KICAD_TEST_ROOT").unwrap());
    let mut doc = Document::open(&root).unwrap();
    let before = doc.text().unwrap();
    let sheet_id = top(&mut doc)
        .into_iter()
        .find(|&id| doc.kind(id).is_ok_and(|k| k.0 == "sheet"))
        .expect("root schematic has at least one hierarchical sheet");
    let text = doc.copy_out(&[sheet_id], [0., 0.]).unwrap();
    let seen = glimpse(&text, false).unwrap();
    assert!(!seen.board && !seen.shapes.is_empty());

    // Paste a second copy beside the first: gets unique Sheetname and fresh UUIDs.
    let made = doc.apply(&Edit::Paste { text: text.clone(), from: [0., 0.], to: [40., 0.], numbers: None }).unwrap();
    assert_eq!(made.len(), 1);
    let after_dup = sexpr::parse(&doc.text().unwrap()).unwrap();
    let before_sheets = sexpr::parse(&before).unwrap().all("sheet").count();
    assert_eq!(after_dup.all("sheet").count(), before_sheets + 1);
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == before, "undo duplicate sheet restores exact bytes");

    // Cut and paste back in place: preserves Sheet UUID + Sheetname and restores count; undo restores exact bytes.
    let orig_uuid = doc.uuid(sheet_id).unwrap();
    doc.apply(&Edit::Delete { ids: vec![sheet_id] }).unwrap();
    let made_back = doc.apply(&Edit::Paste { text, from: [0., 0.], to: [0., 0.], numbers: None }).unwrap();
    assert_eq!(made_back.len(), 1);
    assert_eq!(doc.uuid(made_back[0]).unwrap(), orig_uuid, "cut+paste back preserves sheet UUID for child instance paths");
    doc.undo().unwrap();
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == before, "undo cut+paste sheet restores exact bytes");
}

fn top(doc: &mut Document) -> Vec<u64> {
    let mut ids: Vec<u64> = doc.scene().unwrap().items().iter().map(|i| i.id).collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}
/// A part of the board is cut and put back in its place, for a comparison with KiCad's own check
/// of the board as it was. Then it is pasted once more beside the board.
#[test]
#[ignore = "requires KICAD_TEST_BOARD, KICAD_TEST_OUT and the real Blood library"]
fn cut_and_pasted_copper_is_as_before() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let before = doc.text().unwrap();
    let mut ids = top(&mut doc);
    ids.retain(|&id| doc.kind(id).is_ok_and(|k| ["footprint", "track", "via", "text"].contains(&k.0.as_str())));
    let ids: Vec<u64> = ids.into_iter().step_by(3).collect();
    let text = doc.copy_out(&ids, [10., 20.]).unwrap();
    let now = std::time::Instant::now();
    let seen = glimpse(&text, true).unwrap();
    eprintln!("result: {} of {} bytes, {} shapes drawn in {:?}", ids.len(), text.len(), seen.shapes.len(), now.elapsed());
    doc.apply(&Edit::Delete { ids: ids.clone() }).unwrap();
    let put = |to| Edit::Paste { text: text.clone(), from: [0., 0.], to, numbers: None };
    let made = doc.apply(&put([10., 20.])).unwrap();
    assert_eq!(made.len(), ids.len());
    let out = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap());
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("pasted.kicad_pcb"), doc.text().unwrap()).unwrap();
    let linked = |doc: &mut Document| doc.text().unwrap().matches("(sheetfile ").count();
    let links = linked(&mut doc);
    assert_eq!(links, before.matches("(sheetfile ").count());
    assert_eq!(doc.apply(&put([510., 20.])).unwrap().len(), ids.len());
    assert_eq!(linked(&mut doc), links, "a second copy is no part of the schematic");
    (0..3).for_each(|_| doc.undo().unwrap());
    assert!(doc.text().unwrap() == before, "undo leaves the board as it was");
}

/// On every sheet of the schematic KICAD_TEST_ROOT, which is written: all is cut and put back, so
/// that KiCad's netlist stays, or with KICAD_TEST_TWICE pasted a second time beside it.
#[test]
#[ignore = "requires KICAD_TEST_ROOT and the real Blood library"]
fn cut_and_pasted_sheets_are_as_before() {
    let root = PathBuf::from(std::env::var_os("KICAD_TEST_ROOT").unwrap());
    let twice = std::env::var_os("KICAD_TEST_TWICE").is_some();
    let project = root.file_stem().unwrap().to_string_lossy().into_owned();
    let tree = HierarchyTree::from_root(&root).unwrap();
    for file in tree.unique_files() {
        let nodes = tree.find_by_file(&file);
        if nodes.len() > 1 && !twice {
            continue;
        }
        let copies = nodes.iter().map(|n| (tree.kicad_instance_path(n), 0)).collect();
        let read = |f: &PathBuf| sexpr::parse(&std::fs::read_to_string(f).unwrap()).unwrap();
        let mut taken: Vec<String> = tree.unique_files().iter().filter(|f| **f != file).flat_map(|f| references(&read(f))).collect();
        taken.sort();
        let mut doc = Document::open(&file).unwrap();
        doc.show_copy(&project, &tree.kicad_instance_path(nodes[0])).unwrap();
        let before = doc.text().unwrap();
        let mut ids = top(&mut doc);
        ids.retain(|&id| doc.uuid(id).is_ok() && doc.kind(id).is_ok_and(|k| k.0 != "sheet"));
        let text = doc.copy_out(&ids, [0.; 2]).unwrap();
        let seen = glimpse(&text, false).unwrap();
        if !twice {
            doc.apply(&Edit::Delete { ids: ids.clone() }).unwrap();
        }
        let to = if twice { [1270., 0.] } else { [0.; 2] };
        let made = doc.apply(&Edit::Paste { text, from: [0.; 2], to, numbers: Some(Numbers { taken, copies, ..Default::default() }) }).unwrap();
        eprintln!("result: {}: {} items, {} shapes, {} copies", file.display(), made.len(), seen.shapes.len(), nodes.len());
        assert_eq!(made.len(), ids.len());
        let after = doc.text().unwrap();
        (0..if twice { 1 } else { 2 }).for_each(|_| doc.undo().unwrap());
        assert!(doc.text().unwrap() == before, "undo leaves the sheet as it was");
        (0..if twice { 1 } else { 2 }).for_each(|_| doc.redo().unwrap());
        assert!(doc.text().unwrap() == after);
        doc.save().unwrap();
    }
}

#[test]
#[ignore = "KICAD_TEST_GROUP_BOARD with at least one PCB group and a real Blood library"]
fn whole_group_cut_paste_and_undo() {
    let path = PathBuf::from(std::env::var_os("KICAD_TEST_GROUP_BOARD").unwrap());
    let mut doc = Document::open(&path).unwrap();
    let before = doc.text().unwrap();
    let board = sexpr::parse(&before).unwrap();
    let group = board.all("group").next().unwrap();
    let uuid = identity(group).unwrap().arg(0);
    let m = group.get("members").unwrap();
    let leaves: Vec<_> = (1..m.items().len()).map(|i| doc.find(&m.arg(i-1)).unwrap()).collect();
    if leaves.len() > 1 {
        let part = doc.copy_out(&leaves[..1], [0., 0.]).unwrap();
        assert_eq!(doc.cut_ids(&part, &leaves[..1]).unwrap(), leaves[..1]);
    }
    let copied = doc.copy_out(&leaves, [0., 0.]).unwrap();
    let ids = doc.cut_ids(&copied, &leaves).unwrap();
    let id = doc.find(&uuid).unwrap();
    let text = doc.copy_out(&[id], [0., 0.]).unwrap();
    let clip = Clip::parse(&text).unwrap();
    assert_eq!(ids.len(), clip.items.len());
    assert_eq!(ids.len(), leaves.len() + 1);
    assert_eq!(Clip::parse(&copied).unwrap().items.len(), ids.len());
    doc.apply(&Edit::Delete { ids: ids.clone() }).unwrap();
    let made = doc.apply(&Edit::Paste { text, from: [0., 0.], to: [2., 3.], numbers: None }).unwrap();
    assert_eq!(made.len(), leaves.len(), "only visible members should be selected");
    let new: HashSet<_> = made.iter().map(|&i| doc.uuid(i).unwrap()).collect();
    let after = sexpr::parse(&doc.text().unwrap()).unwrap();
    let assignments = |root: &Sexpr, keys: &HashSet<String>| {
        let mut nets = Vec::new();
        for item in root.items().iter().filter(|n| n.get("uuid").is_some_and(|u| keys.contains(&u.arg(0)))) {
            for pin in item.all("pad").chain(std::iter::once(item)) {
                if let Some(net) = pin.get("net") {
                    nets.push((if pin.key() == "pad" { pin.arg(0) } else { pin.key().to_owned() }, net.compact()));
                }
            }
        }
        nets.sort();
        nets
    };
    let old = (1..m.items().len()).map(|i| m.arg(i-1)).collect();
    assert_eq!(assignments(&board, &old), assignments(&after, &new));
    let pasted = after.all("group").find(|g| new.contains(&g.get("members").unwrap().arg(0))).unwrap();
    let members = pasted.get("members").unwrap();
    assert_eq!(members.items().len(), group.get("members").unwrap().items().len());
    assert!((0..members.items().len()-1).all(|i| new.contains(&members.arg(i))));
    let named: Vec<_> = after.all("group").map(|g| identity(g).unwrap().arg(0)).collect();
    assert_eq!(named.len(), named.iter().collect::<HashSet<_>>().len(), "every group has an identity of its own");
    doc.undo().unwrap();
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == before);
}

#[test]
#[ignore = "requires the real Blood library; KICAD_TEST_OUT is a folder for the board"]
fn part_of_a_group_is_cut_and_the_rest_stays_one() {
    let path = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap()).join("cut.kicad_pcb");
    let name = |n: u32| format!("30000000-0000-4000-8000-{n:012}");
    let track = |n: u32| format!("(segment (start {n} 5) (end {n} 9) (width 0.2) (layer \"F.Cu\") (net \"\") (uuid \"{}\"))\n", name(n));
    let group = |n: u32, of: &[u32]| format!("(group \"\" (uuid \"{}\") (members {}))\n", name(n), of.iter().map(|m| format!("\"{}\"", name(*m))).collect::<Vec<_>>().join(" "));
    let body: String = (1..6).map(track).chain([group(10, &[3, 4, 11]), group(11, &[1, 2])]).collect();
    std::fs::write(&path, format!("(kicad_pcb (version 20260206) (generator \"pcbnew\") (generator_version \"10.0\") (general (thickness 1.6)) (paper \"A4\") (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal)) (setup (pad_to_mask_clearance 0))\n{body})")).unwrap();
    let mut doc = Document::open(&path).unwrap();
    let before = doc.text().unwrap();
    let groups = |doc: &mut Document| -> Vec<(String, Vec<String>)> {
        let all = sexpr::parse(&doc.text().unwrap()).unwrap();
        let mut all: Vec<_> = all.all("group").map(|g| {
            let m = g.get("members").unwrap();
            let mut names: Vec<_> = (1..m.items().len()).map(|i| m.arg(i - 1)).collect();
            names.sort();
            (identity(g).unwrap().arg(0), names)
        }).collect();
        all.sort();
        all
    };
    let names = |of: &[u32]| of.iter().map(|n| name(*n)).collect::<Vec<_>>();
    // One member; the group inside; one of its members; all that the outer one has.
    let cases: [(&[u32], usize, Vec<(u32, &[u32])>); 4] = [
        (&[3], 1, vec![(10, &[4, 11]), (11, &[1, 2])]),
        (&[1, 2], 3, vec![(10, &[3, 4])]),
        (&[2, 5], 2, vec![(10, &[3, 4, 11]), (11, &[1])]),
        (&[1, 2, 3, 4], 6, vec![]),
    ];
    for (cut, many, left) in cases {
        let ids: Vec<u64> = cut.iter().map(|n| doc.find(&name(*n)).unwrap()).collect();
        let text = doc.copy_out(&ids, [0.; 2]).unwrap();
        let gone = doc.cut_ids(&text, &ids).unwrap();
        assert_eq!(gone.len(), many, "{cut:?}");
        doc.apply(&Edit::Delete { ids: gone }).unwrap();
        let want: Vec<_> = left.iter().map(|(g, of)| (name(*g), names(of))).collect();
        assert_eq!(groups(&mut doc), want, "{cut:?}");
        // What is put back is not in the group that it came from, as in KiCad.
        assert_eq!(doc.apply(&Edit::Paste { text, from: [0.; 2], to: [0., 20.], numbers: None }).unwrap().len(), cut.len());
        assert_eq!(groups(&mut doc).len(), want.len() + many - cut.len(), "{cut:?}");
        doc.undo().unwrap();
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == before, "{cut:?}");
    }
}

/// As a copy takes groups along, with everything found in this text.
fn with_groups(board: &Sexpr, items: &mut Vec<Sexpr>) {
    let groups: Vec<_> = board.all("group").chain(board.all("generated")).cloned().collect();
    include_groups(&groups, items, |name| Ok(board.items().iter().find(|n| identity(n).is_some_and(|u| u.arg(0) == name)).cloned())).unwrap();
}

#[test]
fn nested_groups_follow_a_complete_selection_only() {
    let board = sexpr::parse(r#"(kicad_pcb
        (segment (uuid "a")) (via (uuid "b")) (via (uuid "c"))
        (group "parent" (uuid "p") (members "g" "c"))
        (group "child" (uuid "g") (members "a" "b")))"#).unwrap();
    let ids = |indexes: &[usize]| {
        let mut items: Vec<_> = indexes.iter().map(|&i| board.items()[i].clone()).collect();
        with_groups(&board, &mut items);
        let mut names: Vec<_> = items.iter().map(|i| i.get("uuid").unwrap().arg(0)).collect();
        names.sort();
        names.join("")
    };
    assert_eq!(ids(&[1, 3]), "ac");
    assert_eq!(ids(&[1, 2]), "abg");
    assert_eq!(ids(&[1, 2, 3]), "abcgp");
    assert_eq!(ids(&[4, 2]), "abcgp");
    // A tuning pattern belongs to a group, and its tracks to both.
    let board = sexpr::parse(r#"(kicad_pcb
        (segment (uuid "a")) (via (uuid "b"))
        (generated (uuid "t") (type tuning_pattern) (members "a"))
        (group "all" (uuid "g") (members "a" "b" "t")))"#).unwrap();
    let mut items: Vec<_> = [1, 2].map(|i| board.items()[i].clone()).to_vec();
    with_groups(&board, &mut items);
    assert_eq!(items.len(), 4);
}

#[test]
fn net_codes_belong_to_the_destination() {
    let mut items = Clip::parse(BOARD).unwrap().items;
    assert!(number_nets(&mut items[1], &HashMap::new()).is_err());
    let codes = HashMap::from([("GND".into(), 17)]);
    for item in &mut items { number_nets(item, &codes).unwrap(); }
    assert_eq!(items[0].at(&["pad","net"]).unwrap().compact(), r#"(net 17 "GND")"#);
    assert_eq!(items[1].get("net").unwrap().compact(), "(net 17)");
}

#[test]
fn footprint_internal_groups_reference_the_new_shapes() {
    let mut items = vec![sexpr::parse(r#"(footprint "F" (uuid "a")
        (fp_line (uuid "b")) (group "" (uuid "c") (members "b")))"#).unwrap()];
    renew(&mut items);
    let shape = items[0].at(&["fp_line", "uuid"]).unwrap().arg(0);
    assert_ne!(shape, "b");
    assert_eq!(items[0].at(&["group", "members"]).unwrap().arg(0), shape);
}

#[test]
#[ignore = "KICAD_TEST_ROOT pointing at the Quad Power Profiler schematic and a real Blood library"]
fn moved_repeated_sheet_keeps_child_references_and_board_links() {
    let root = PathBuf::from(std::env::var_os("KICAD_TEST_ROOT").unwrap());
    let mut doc = Document::open(&root).unwrap();
    let before = doc.text().unwrap();
    let parse_file = |path: PathBuf| sexpr::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    let child = parse_file(root.with_file_name("channel.kicad_sch"));
    let pcb = parse_file(root.with_extension("kicad_pcb"));
    let check = |source: &str| {
        let parent = sexpr::parse(source).unwrap();
        let sheet = parent.all("sheet").find(|s| s.all("property").any(|p|
            p.arg(0) == "Sheetname" && p.arg(1) == "Channel 4")).unwrap();
        let uuid = sheet.get("uuid").unwrap().arg(0);
        let path = format!("/{}/{}", parent.get("uuid").unwrap().arg(0), uuid);
        let mut symbols = HashMap::new();
        for sym in child.all("symbol") {
            if let Some(reference) = instances::reference(sym, "quad_power_profiler", Some(&path)) {
                symbols.insert(format!("/{uuid}/{}", sym.get("uuid").unwrap().arg(0)), reference);
            }
        }
        assert!(symbols.values().any(|r| r == "D514"));
        let mut linked = 0;
        for fp in pcb.all("footprint") {
            if let Some(key) = fp.get("path").map(|p| p.arg(0))
                && let Some(reference) = symbols.get(&key) {
                assert_eq!(fp.all("property").find(|p| p.arg(0) == "Reference").unwrap().arg(1), *reference);
                linked += 1;
            }
        }
        assert!(linked > 100);
        eprintln!("{} symbol paths, {linked} footprint links", symbols.len());
        (uuid, sheet.get("instances").unwrap().compact(), symbols,
            sheet.all("pin").map(|p| p.get("uuid").unwrap().arg(0)).collect::<Vec<_>>())
    };
    let expected = check(&before);
    let id = doc.find(&expected.0).unwrap();
    let text = doc.copy_out(&[id], [0.; 2]).unwrap();
    doc.apply(&Edit::Delete { ids: vec![id] }).unwrap();
    doc.apply(&Edit::Paste { text, from: [0.; 2], to: [5.08, 0.], numbers: None }).unwrap();
    assert!(check(&doc.text().unwrap()) == expected);
    doc.undo().unwrap();
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == before);
}

#[test]
fn legacy_group_id_is_renewed_on_paste() {
    let mut clip = Clip::parse(&BOARD.replace("(uuid \"e\")", "(id \"e\")")).unwrap();
    renew(&mut clip.items);
    let group = clip.items.iter().find(|n| n.key() == "group").unwrap();
    assert_eq!(group.get("uuid").unwrap().arg(0).len(), 36);
    assert_eq!(group.get("members").unwrap().arg(0), clip.items[0].get("uuid").unwrap().arg(0));
}

#[test]
fn copied_parts_count_on_from_their_own_number() {
    let part = |name: &str| sexpr::parse(&format!(r#"(symbol (unit 1) (property "Reference" "{name}"))"#)).unwrap();
    let run = |names: &[&str], numbers: Numbers| -> Vec<Vec<String>> {
        let mut all: Vec<Sexpr> = names.iter().map(|n| part(n)).collect();
        number(&mut all.iter_mut().collect::<Vec<_>>(), "p", Some("/a/c"), &numbers);
        all.iter().map(|s| {
            let paths = s.at(&["instances", "project"]).unwrap().all("path").map(|p| p.get("reference").unwrap().arg(0));
            std::iter::once(reference_of(s).unwrap()).chain(paths).collect()
        }).collect()
    };
    let taken = || ["R1", "R2", "R4", "U1", "#PWR01"].map(String::from).to_vec();
    let one = |after| vec![("/a/c".to_string(), after)];
    let first = |v: Vec<Vec<String>>| v.into_iter().map(|v| v[0].clone()).collect::<Vec<_>>();
    // R1 comes before R4 whatever their order, units stay together, and a free number stays.
    let names = ["R4", "R1", "U1", "U1", "#PWR01", "C9", "R?", "R?"];
    assert_eq!(first(run(&names, Numbers { taken: taken(), copies: one(0), ..Default::default() })), ["R5", "R3", "U2", "U2", "#PWR02", "C9", "R6", "R7"]);
    assert_eq!(first(run(&["R4", "C9"], Numbers { taken: taken(), copies: one(200), by_page: true, ..Default::default() })), ["R201", "C201"]);
    // Two copies of the sheet, the second one open.
    let two = || vec![("/a/b".to_string(), 0), ("/a/c".to_string(), 0)];
    assert_eq!(run(&["R1", "R2"], Numbers { taken: taken(), copies: two(), ..Default::default() }), [["R6", "R3", "R6"], ["R7", "R5", "R7"]]);
    assert_eq!(run(&["R1", "#PWR01"], Numbers { taken: taken(), copies: two(), shared: true, ..Default::default() }), [["R3", "R3", "R3"], ["#PWR03", "#PWR02", "#PWR03"]]);
}

#[test]
fn single_unit_paste_fills_incomplete_multi_unit_part() {
    let make = |r: &str, lib: &str, val: &str, unit: u32| {
        sexpr::parse(&format!(
            r#"(symbol (lib_id "{lib}") (unit {unit}) (property "Reference" "{r}") (property "Value" "{val}"))"#
        )).unwrap()
    };
    let one = || vec![("/a".to_string(), 0)];
    // U1 has LM358 unit 1 placed; pasting unit 2 fills U1 instead of allocating U2.
    let mut s = vec![make("U1", "Amp:LM358", "LM358", 2)];
    let nums = Numbers {
        taken: vec!["U1".into()],
        parts: vec![("U1".into(), "Amp:LM358".into(), "LM358".into(), 1)],
        copies: one(),
        ..Default::default()
    };
    number(&mut s.iter_mut().collect::<Vec<_>>(), "p", Some("/a"), &nums);
    assert_eq!(reference_of(&s[0]).as_deref(), Some("U1"));

    // U1 has LM358 unit 1 and U2 has LM358 unit 2; pasting unit 1 skips U1 and fills U2.
    let mut s = vec![make("U1", "Amp:LM358", "LM358", 1)];
    let nums = Numbers {
        taken: vec!["U1".into(), "U2".into()],
        parts: vec![
            ("U1".into(), "Amp:LM358".into(), "LM358".into(), 1),
            ("U2".into(), "Amp:LM358".into(), "LM358".into(), 2),
        ],
        copies: one(),
        ..Default::default()
    };
    number(&mut s.iter_mut().collect::<Vec<_>>(), "p", Some("/a"), &nums);
    assert_eq!(reference_of(&s[0]).as_deref(), Some("U2"));

    // Different lib_id or value does not share U1 -> allocates U2.
    let mut s = vec![make("U1", "Amp:LM358", "LM358", 2)];
    let nums = Numbers {
        taken: vec!["U1".into()],
        parts: vec![("U1".into(), "Amp:TL072".into(), "TL072".into(), 1)],
        copies: one(),
        ..Default::default()
    };
    number(&mut s.iter_mut().collect::<Vec<_>>(), "p", Some("/a"), &nums);
    assert_eq!(reference_of(&s[0]).as_deref(), Some("U2"));

    // Single-unit resistor R1 (unit 1) already exists -> pasting R1 (unit 1) allocates R2.
    let mut s = vec![make("R1", "Device:R", "10k", 1)];
    let nums = Numbers {
        taken: vec!["R1".into()],
        parts: vec![("R1".into(), "Device:R".into(), "10k".into(), 1)],
        copies: one(),
        ..Default::default()
    };
    number(&mut s.iter_mut().collect::<Vec<_>>(), "p", Some("/a"), &nums);
    assert_eq!(reference_of(&s[0]).as_deref(), Some("R2"));

    // Newly placed U? unit 1 fills an existing incomplete U1 that only has unit 2 placed.
    let mut s = vec![make("U?", "Amp:LM358", "LM358", 1)];
    let nums = Numbers {
        taken: vec!["U1".into()],
        parts: vec![("U1".into(), "Amp:LM358".into(), "LM358".into(), 2)],
        copies: one(),
        ..Default::default()
    };
    number(&mut s.iter_mut().collect::<Vec<_>>(), "p", Some("/a"), &nums);
    assert_eq!(reference_of(&s[0]).as_deref(), Some("U1"));
}

/// Boards of KiCad 7 and older name their items otherwise.
#[test]
fn items_of_older_boards_are_known_by_their_older_names() {
    let text = r#"(kicad_pcb (version 20221018)
        (segment (start 0 0) (end 1 0) (width 0.2) (layer "F.Cu") (tstamp 11111111-1111-4111-8111-111111111111))
        (group "g" (id 22222222-2222-4222-8222-222222222222) (members 11111111-1111-4111-8111-111111111111)))"#;
    let mut items = Clip::parse(text).unwrap().items;
    assert_eq!(items.len(), 2);
    let old: Vec<_> = items.iter().map(|n| n.get("uuid").unwrap().arg(0)).collect();
    assert!(old[0].starts_with("1111") && old[1].starts_with("2222"));
    renew(&mut items);
    let new: Vec<_> = items.iter().map(|n| n.get("uuid").unwrap().arg(0)).collect();
    assert!(new.iter().all(|u| !old.contains(u)));
    assert_eq!(items[1].get("members").unwrap().arg(0), new[0]);
}

/// Everything on KICAD_TEST_BOARD copied, pasted beside it, cut again and undone.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn a_whole_board_is_copied_and_cut() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let before = doc.text().unwrap();
    let board = sexpr::parse(&before).unwrap();
    let ids: Vec<u64> = board.items().iter().skip(1).filter(|n| !matches!(n.key(), "group" | "generated" | "constraint"))
        .filter_map(|n| {
            let id = doc.find(&identity(n)?.arg(0));
            if id.is_err() { println!("note: not known to the engine: {}", n.key()); }
            id.ok()
        }).collect();
    if ids.is_empty() {
        println!("result: nothing on it");
        return;
    }
    let text = doc.copy_out(&ids, [0., 0.]).unwrap();
    let copied = Clip::parse(&text).unwrap().items.len();
    assert!(copied >= ids.len());
    let made = doc.apply(&Edit::Paste { text: text.clone(), from: [0., 0.], to: [500., 0.], numbers: None }).unwrap();
    assert_eq!(made.len(), ids.len());
    let after = doc.text().unwrap();
    if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
        std::fs::write(out, &after).unwrap();
    }
    let after = sexpr::parse(&after).unwrap();
    let names: Vec<_> = after.items().iter().skip(1).filter_map(identity).map(|u| u.arg(0)).collect();
    assert_eq!(names.len(), names.iter().collect::<HashSet<_>>().len());
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == before);
    let cut = doc.cut_ids(&text, &ids).unwrap();
    doc.apply(&Edit::Delete { ids: cut }).unwrap();
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == before);
    println!("result: {copied} items");
}

/// On KICAD_TEST_BOARD: each table, barcode, target and text box moved, turned and put back.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn boxes_tables_and_barcodes_move_and_turn() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let before = doc.text().unwrap();
    let board = sexpr::parse(&before).unwrap();
    let mut seen = std::collections::BTreeMap::new();
    let mut steps = 0;
    for n in board.items().iter().filter(|n| matches!(n.key(), "table" | "barcode" | "target" | "gr_text_box")) {
        let id = doc.find(&identity(n).unwrap().arg(0)).unwrap();
        doc.apply(&Edit::Move { ids: vec![id], delta: [1.5, -2.25] }).unwrap();
        doc.apply(&Edit::Rotate { ids: vec![id], center: [100., 80.], degrees: 90. }).unwrap();
        steps += 2;
        doc.apply(&Edit::Flip { ids: vec![id], center: [100., 80.], mirror: Default::default() }).unwrap();
        steps += 1;
        if n.key() == "table" || n.key() == "gr_text_box" {
            doc.apply(&Edit::Rotate { ids: vec![id], center: [100., 80.], degrees: 30. }).unwrap();
            steps += 1;
        }
        *seen.entry(n.key().to_owned()).or_insert(0) += 1;
    }
    println!("result: {seen:?}");
    if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
        std::fs::write(out, doc.text().unwrap()).unwrap();
    }
    for _ in 0..steps { doc.undo().unwrap(); }
    assert!(doc.text().unwrap() == before);
}

/// Leaves only the text boxes, tables, barcodes and targets of KICAD_TEST_BOARD, and flips them:
/// KICAD_TEST_OUT-a.kicad_pcb and -b.kicad_pcb, to be compared with a flip in KiCad.
#[test]
#[ignore = "requires KICAD_TEST_BOARD, KICAD_TEST_OUT and the real Blood library"]
fn plates_flip_alone() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let out = std::env::var("KICAD_TEST_OUT").unwrap();
    let board = sexpr::parse(&doc.text().unwrap()).unwrap();
    let (mut keep, mut gone) = (vec![], vec![]);
    for n in board.items() {
        let Some(id) = identity(n).and_then(|i| doc.find(&i.arg(0)).ok()) else { continue };
        if matches!(n.key(), "table" | "barcode" | "target" | "gr_text_box") { keep.push(id) } else { gone.push(id) }
    }
    if !gone.is_empty() { doc.apply(&Edit::Delete { ids: gone }).unwrap(); }
    if let Ok(turn) = std::env::var("KICAD_TEST_TURN") {
        doc.apply(&Edit::Rotate { ids: keep.clone(), center: [100., 80.], degrees: turn.parse().unwrap() }).unwrap();
    }
    std::fs::write(format!("{out}-a.kicad_pcb"), doc.text().unwrap()).unwrap();
    doc.apply(&Edit::Flip { ids: keep.clone(), center: [100., 80.], mirror: Default::default() }).unwrap();
    std::fs::write(format!("{out}-b.kicad_pcb"), doc.text().unwrap()).unwrap();
    println!("result: {}", keep.len());
}

const LABELS: &str = r#"(kicad_sch (version 20250114) (generator "eeschema") (generator_version "9.0") (uuid "90000000-0000-4000-8000-000000000001") (paper "A4") (lib_symbols)
  (label "D07" (at 50.8 50.8 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "90000000-0000-4000-8000-000000000002"))
  (text "note 5" (exclude_from_sim no) (at 76.2 50.8 0) (effects (font (size 1.27 1.27))) (uuid "90000000-0000-4000-8000-000000000003"))
  (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#;

#[test]
#[ignore = "requires the real Blood library"]
fn a_pasted_item_goes_down_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.kicad_sch");
    std::fs::write(&path, LABELS).unwrap();
    let mut doc = Document::open(&path).unwrap();
    for (key, uuid, names) in [("label", 2, ["D07", "D08", "D09"]), ("text", 3, ["note 5"; 3])] {
        let before = doc.text().unwrap();
        let id = doc.find(&format!("90000000-0000-4000-8000-{uuid:012}")).unwrap();
        let mut last = Edit::Paste { text: doc.copy_out(&[id], [0.; 2]).unwrap(), from: [0.; 2], to: [0.; 2], numbers: None };
        // As the pane does: what came out is what goes down next.
        for _ in 0..2 {
            let made = doc.apply(&crate::editors::tools::repeated(&last).unwrap()).unwrap();
            assert_eq!(made.len(), 1);
            last = Edit::Paste { text: doc.copy_out(&made, [0.; 2]).unwrap(), from: [0.; 2], to: [0.; 2], numbers: None };
        }
        let sheet = sexpr::parse(&doc.text().unwrap()).unwrap();
        let mut all: Vec<_> = sheet.all(key).map(|n| (n.xy("at").unwrap()[1], n.arg(0))).collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(all.iter().map(|a| (a.0 * 100.).round() as i64).collect::<Vec<_>>(), [5080, 5334, 5588]);
        assert_eq!(all.iter().map(|a| a.1.as_str()).collect::<Vec<_>>(), names);
        doc.undo().unwrap();
        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);
    }
    let label = doc.find("90000000-0000-4000-8000-000000000002").unwrap();
    assert!(!is_symbol_clip(&doc.copy_out(&[label], [0.; 2]).unwrap()));
}

/// Texts of a footprint go onto the clipboard as texts of the board that look the same, as KiCad copies them.
#[test]
#[ignore = "requires the real Blood library"]
fn a_text_of_a_footprint_is_copied_by_itself() {
    let folder = std::env::temp_dir().join(format!("kb-copy-text-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("c.kicad_pcb");
    let text = |head: &str, n: usize, y: usize, angle: i32, more: &str| format!(
        r#"({head} (at 0 {y} {angle}) {more} (layer "F.SilkS") (uuid "11111111-0000-4000-8000-0000000000{n:02}") (effects (font (size 1 1) (thickness 0.15))))"#);
    let cell = |s: &str, x: usize, y: usize| format!(r#"(table_cell "{s}" (start {x} {y}) (end {} {}) (layer "F.SilkS") (uuid "11111111-0000-4000-8000-0000000001{x}{y}") (effects (font (size 1 1) (thickness 0.15))))"#, x + 4, y + 3);
    let board = format!(
        r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4")
        (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (7 "B.SilkS" user)) (setup (pad_to_mask_clearance 0))
        (footprint "a:b" (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000001") (at 40 50) {} {} {} {} {}
        (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "11111111-0000-4000-8000-000000000008")))
        (table (column_count 2) (uuid "11111111-0000-4000-8000-000000000009") (layer "F.SilkS") (border (external yes) (header no)) (separators (rows no) (cols no)) (column_widths 4 4) (row_heights 3 3) (cells {} {} {} {})))"#,
        text(r#"property "Reference" "R7""#, 2, 3, 120, ""), text(r#"property "Value" "10k""#, 3, 6, 270, ""),
        text(r#"fp_text user "${REFERENCE}""#, 4, 9, 120, "(unlocked yes)"), text(r#"fp_text user "Ref ${REFERENCE}""#, 5, 12, -45, ""),
        text(r#"fp_text user "locked""#, 6, 15, 180, r#"(render_cache "locked" 0 (polygon (pts (xy 38 64) (xy 41 64) (xy 41 66))))"#),
        cell(" A ", 1, 1), cell("", 5, 1), cell("", 1, 4), cell(" B ", 5, 4),
    );
    std::fs::write(&file, board).unwrap();
    let mut doc = crate::engine::Document::open(&file).unwrap();
    let before = doc.text().unwrap();
    let id = |doc: &mut crate::engine::Document, n: usize| doc.find(&format!("11111111-0000-4000-8000-0000000000{n:02}")).unwrap();
    let [part, name, value, free, longer, word, table] = [1, 2, 3, 4, 5, 6, 9].map(|n| id(&mut doc, n));
    let copied = |doc: &mut crate::engine::Document, ids: &[u64]| sexpr::parse(&doc.copy_out(ids, [40., 50.]).unwrap()).unwrap();
    let clip = copied(&mut doc, &[name, value, free, longer, word]);
    let texts: Vec<_> = clip.all("gr_text").map(|n| (n.arg(0), n.get("at").unwrap().compact())).collect();
    let want = [("R7", "(at 0 3 300)"), ("10k", "(at 0 6 90)"), ("R7", "(at 0 9 120)"), ("Ref ${REFERENCE}", "(at 0 12 -45)"), ("locked", "(at 0 15 0)")];
    assert_eq!(texts, want.map(|(a, b)| (a.to_owned(), b.to_owned())));
    assert!(clip.all("gr_text").all(|n| !n.flag("unlocked")), "{}", clip.compact());
    // Repeating them where they are is for other items only.
    let repeat = |ids: &[u64]| Edit::Duplicate { ids: ids.to_vec(), delta: [1., 1.], numbers: None };
    assert!(doc.apply(&repeat(&[name])).is_err());
    doc.apply(&repeat(&[name, table])).unwrap();
    let now = sexpr::parse(&doc.text().unwrap()).unwrap();
    assert_eq!((now.all("table").count(), now.all("footprint").count(), now.get("gr_text")), (2, 1, None));
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == before);
    // A pad stands for its footprint, once.
    let (pad, _) = doc.pad_at([40., 50.], 0.1, "F.Cu").unwrap().unwrap();
    doc.apply(&repeat(&[pad, name, part])).unwrap();
    let now = sexpr::parse(&doc.text().unwrap()).unwrap();
    assert_eq!((now.all("table").count(), now.all("footprint").count(), now.get("gr_text")), (1, 2, None));
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == before);
    // With its footprint it goes once.
    let clip = copied(&mut doc, &[name, part]);
    assert!(clip.get("gr_text").is_none() && clip.all("footprint").count() == 1);
    // Letters that the file has are drawn as they are there.
    assert_eq!(doc.scene().unwrap().bounds_of(&[word]).unwrap(), [38., 64., 41., 66.]);
    // Also when they are gone for a while.
    doc.apply(&Edit::SetProperty { id: word, key: "Bold".into(), value: "yes".into() }).unwrap();
    assert_ne!(doc.scene().unwrap().bounds_of(&[word]).unwrap(), [38., 64., 41., 66.]);
    doc.undo().unwrap();
    assert_eq!(doc.scene().unwrap().bounds_of(&[word]).unwrap(), [38., 64., 41., 66.]);
    // It looks alike where it is put down.
    let looks = |doc: &mut crate::engine::Document, id: u64| {
        let s = doc.scene().unwrap();
        s.bounds_of(&[id]).unwrap()
    };
    for one in [name, value, free, word] {
        let text = doc.copy_out(&[one], [0., 0.]).unwrap();
        let made = doc.apply(&Edit::Paste { text, from: [0.; 2], to: [0.; 2], numbers: None }).unwrap();
        let (a, b) = (looks(&mut doc, one), looks(&mut doc, made[0]));
        assert!((0..4).all(|i| (a[i] - b[i]).abs() < 1e-5), "{a:?} {b:?}");
        doc.undo().unwrap();
    }
    assert!(doc.text().unwrap() == before);
    // Cut, only the text goes.
    let text = doc.copy_out(&[free], [0., 0.]).unwrap();
    assert_eq!(doc.cut_ids(&text, &[free]).unwrap(), [free]);
    // In plain words.
    assert_eq!(doc.said(&[free, table, name, longer]).unwrap(), "R7\nA \t\n\t B\nR7\nRef R7");
    assert!(doc.said(&[part]).unwrap_err().contains("text to copy"));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Copy as Text on a sheet: names and words as they are read, not the parts and wires.
#[test]
#[ignore = "requires the real Blood library"]
fn a_sheet_is_copied_in_plain_words() {
    let file = std::env::temp_dir().join(format!("kb-said-{}.kicad_sch", std::process::id()));
    let u = |n: usize| format!(r#"(uuid "11111111-0000-4000-8000-0000000000{n:02}")"#);
    let font = "(effects (font (size 1.27 1.27)) (justify left bottom))";
    std::fs::write(&file, format!(
        r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "11111111-1111-4111-8111-111111111111") (paper "A4") (title_block (title "T1")) (lib_symbols)
        (label "A{{slash}}B" (at 20 20 0) {font} {}) (global_label "~{{RST}}" (shape input) (at 30 20 0) {font} {}) (hierarchical_label "IN" (shape input) (at 40 20 0) {font} {})
        (text "of ${{TITLE}}\ntwo" (at 50 30 0) {font} {}) (wire (pts (xy 60 60) (xy 70 60)) (stroke (width 0) (type default)) {})
        (sheet (at 100 50) (size 20 20) (stroke (width 0.1) (type solid)) (fill (color 0 0 0 0)) {} (property "Sheetname" "S" (at 100 49 0) {font}) (property "Sheetfile" "s.kicad_sch" (at 100 71 0) {font})
        (pin "D{{slash}}1" input (at 100 55 180) {} {font}))
        (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#,
        u(1), u(2), u(3), u(4), u(5), u(6), u(7))).unwrap();
    let mut doc = crate::engine::Document::open(&file).unwrap();
    let all = [1, 2, 3, 4, 5, 6, 7].map(|n| doc.find(&format!("11111111-0000-4000-8000-0000000000{n:02}")).unwrap());
    assert_eq!(doc.said(&all).unwrap(), "A/B\n~{RST}\nIN\nof T1\ntwo\nD/1");
    assert!(doc.said(&all[4..6]).is_err());
    std::fs::remove_file(&file).unwrap();
}

#[test]
fn make_unique_zone_name_matches_kicad_board_rules() {
    let mut used: HashSet<String> = HashSet::new();
    assert_eq!(make_unique_zone_name("", &mut used), "");
    assert!(used.is_empty());

    assert_eq!(make_unique_zone_name("GND_POUR", &mut used), "GND_POUR");
    assert_eq!(make_unique_zone_name("GND_POUR", &mut used), "GND_POUR_1");
    assert_eq!(make_unique_zone_name("GND_POUR", &mut used), "GND_POUR_2");
    // Trailing _<digits> strips suffix and increments root instead of stacking _1_1.
    assert_eq!(make_unique_zone_name("GND_POUR_1", &mut used), "GND_POUR_3");

    assert_eq!(make_unique_zone_name("PWR_1", &mut used), "PWR_1");
    assert_eq!(make_unique_zone_name("PWR_1", &mut used), "PWR_2");
    assert_eq!(make_unique_zone_name("PWR_1", &mut used), "PWR_3");

    // Non-numeric suffix after '_' is kept as part of the root.
    assert_eq!(make_unique_zone_name("PWR_A", &mut used), "PWR_A");
    assert_eq!(make_unique_zone_name("PWR_A", &mut used), "PWR_A_1");

    // Trailing underscore with empty suffix is kept as part of the root.
    assert_eq!(make_unique_zone_name("PWR_", &mut used), "PWR_");
    assert_eq!(make_unique_zone_name("PWR_", &mut used), "PWR__1");

    // Leading-zero numeric suffix still strips digits and starts at _1.
    assert_eq!(make_unique_zone_name("BUS_01", &mut used), "BUS_01");
    assert_eq!(make_unique_zone_name("BUS_01", &mut used), "BUS_1");

    // Gap at _1 is filled first when only _2 is taken.
    used.insert("GAP_2".to_owned());
    assert_eq!(make_unique_zone_name("GAP_2", &mut used), "GAP_1");
    assert_eq!(make_unique_zone_name("GAP_2", &mut used), "GAP_3");
}

/// Normal board paste deduplicates top-level named zones (matching KiCad's
/// `BOARD::MakeUniqueZoneName`), leaves unnamed zones and footprint zones alone,
/// and handles two zones with the same name in a single paste.
#[test]
#[ignore = "requires the real Blood library"]
fn normal_board_paste_deduplicates_top_level_zone_names_only() {
    let dir = std::env::temp_dir().join(format!("kb-zone-paste-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("zones.kicad_pcb");
    let zone = |uuid: &str, name: &str, x0: f64| {
        format!(
            r#"(zone (net 0) (net_name "") (layer "F.Cu") (uuid "{uuid}") (name "{name}")
              (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2)
              (fill (thermal_gap 0.5) (thermal_bridge_width 0.5))
              (polygon (pts (xy {x0} 10) (xy {x1} 10) (xy {x1} 15) (xy {x0} 15))))"#,
            x1 = x0 + 5.0
        )
    };
    let board = format!(
        r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0")
          (general (thickness 1.6)) (paper "A4")
          (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user))
          (setup (pad_to_mask_clearance 0))
          (footprint "L:FP" (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000001") (at 5 10)
            (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "11111111-0000-4000-8000-000000000002"))
            {fp_zone})
          {z_gnd}
          {z_pwr}
          {z_empty})"#,
        fp_zone = zone("11111111-0000-4000-8000-000000000003", "FP_ZONE", 0.0),
        z_gnd = zone("11111111-0000-4000-8000-000000000010", "GND_POUR", 20.0),
        z_pwr = zone("11111111-0000-4000-8000-000000000011", "PWR_1", 30.0),
        z_empty = zone("11111111-0000-4000-8000-000000000012", "", 40.0),
    );
    std::fs::write(&file, board).unwrap();
    let mut doc = Document::open(&file).unwrap();
    let before = doc.text().unwrap();

    let id = |d: &mut Document, n: usize| d.find(&format!("11111111-0000-4000-8000-0000000000{n:02}")).unwrap();
    let ids = [id(&mut doc, 1), id(&mut doc, 10), id(&mut doc, 11), id(&mut doc, 12)];
    let clip = doc.copy_out(&ids, [0., 0.]).unwrap();

    // Paste twice on the same board.
    doc.apply(&Edit::Paste { text: clip.clone(), from: [0., 0.], to: [0., 20.], numbers: None }).unwrap();
    doc.apply(&Edit::Paste { text: clip.clone(), from: [0., 0.], to: [0., 40.], numbers: None }).unwrap();

    let parsed = sexpr::parse(&doc.text().unwrap()).unwrap();
    let mut top_zones: Vec<String> = parsed.all("zone").map(|z| z.get("name").map(|n| n.arg(0)).unwrap_or_default()).collect();
    top_zones.sort();
    assert_eq!(
        top_zones,
        vec!["", "", "", "GND_POUR", "GND_POUR_1", "GND_POUR_2", "PWR_1", "PWR_2", "PWR_3"]
    );
    let fp_zones: Vec<String> = parsed
        .all("footprint")
        .flat_map(|f| f.all("zone"))
        .map(|z| z.get("name").map(|n| n.arg(0)).unwrap_or_default())
        .collect();
    assert_eq!(fp_zones, vec!["FP_ZONE", "FP_ZONE", "FP_ZONE"]);

    // Paste into a fresh empty board: first copy keeps original names, and two same-named
    // zones in ONE paste deduplicate against each other (DUP -> DUP, DUP_1).
    let empty_file = dir.join("empty.kicad_pcb");
    std::fs::write(
        &empty_file,
        r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0")
          (general (thickness 1.6)) (paper "A4")
          (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user))
          (setup (pad_to_mask_clearance 0)))"#,
    )
    .unwrap();
    let mut empty_doc = Document::open(&empty_file).unwrap();
    empty_doc.apply(&Edit::Paste { text: clip, from: [0., 0.], to: [0., 0.], numbers: None }).unwrap();
    let empty_parsed = sexpr::parse(&empty_doc.text().unwrap()).unwrap();
    let mut empty_top: Vec<String> = empty_parsed.all("zone").map(|z| z.get("name").map(|n| n.arg(0)).unwrap_or_default()).collect();
    empty_top.sort();
    assert_eq!(empty_top, vec!["", "GND_POUR", "PWR_1"]);

    let two_dups_clip = format!(
        r#"(kicad_pcb (version 20260206) (generator "kicad-blood") (layers (0 "F.Cu" signal))
          {z1}
          {z2})"#,
        z1 = zone("22222222-0000-4000-8000-000000000001", "DUP", 10.0),
        z2 = zone("22222222-0000-4000-8000-000000000002", "DUP", 20.0),
    );
    empty_doc.apply(&Edit::Paste { text: two_dups_clip.clone(), from: [0., 0.], to: [0., 20.], numbers: None }).unwrap();
    let after_dups = sexpr::parse(&empty_doc.text().unwrap()).unwrap();
    let mut dup_names: Vec<String> = after_dups
        .all("zone")
        .filter_map(|z| z.get("name").map(|n| n.arg(0)).filter(|s| s.starts_with("DUP")))
        .collect();
    dup_names.sort();
    assert_eq!(dup_names, vec!["DUP", "DUP_1"]);

    // Second paste of two DUP zones when DUP and DUP_1 already exist -> DUP_2, DUP_3.
    empty_doc.apply(&Edit::Paste { text: two_dups_clip, from: [0., 0.], to: [0., 40.], numbers: None }).unwrap();
    let after_dups2 = sexpr::parse(&empty_doc.text().unwrap()).unwrap();
    let mut dup_names2: Vec<String> = after_dups2
        .all("zone")
        .filter_map(|z| z.get("name").map(|n| n.arg(0)).filter(|s| s.starts_with("DUP")))
        .collect();
    dup_names2.sort();
    assert_eq!(dup_names2, vec!["DUP", "DUP_1", "DUP_2", "DUP_3"]);

    doc.undo().unwrap();
    doc.undo().unwrap();
    assert_eq!(doc.text().unwrap(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Duplicate, Arrange (array of 3 + second array + move-only), and CopyZone all use the
/// shared `make_unique_zone_name` helper, keep footprint zones and empty names untouched,
/// and undo in one step.
#[test]
#[ignore = "requires the real Blood library"]
fn duplicate_arrange_and_copy_zone_deduplicate_top_level_zone_names_in_one_undo_step() {
    use crate::editors::tools::Place;

    let dir = std::env::temp_dir().join(format!("kb-zone-d2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("zones_d2.kicad_pcb");
    let zone = |uuid: &str, name: &str, x0: f64| {
        format!(
            r#"(zone (net 0) (net_name "") (layer "F.Cu") (uuid "{uuid}") (name "{name}")
              (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2)
              (fill (thermal_gap 0.5) (thermal_bridge_width 0.5))
              (polygon (pts (xy {x0} 10) (xy {x1} 10) (xy {x1} 15) (xy {x0} 15))))"#,
            x1 = x0 + 5.0
        )
    };
    let board = format!(
        r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0")
          (general (thickness 1.6)) (paper "A4")
          (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user))
          (setup (pad_to_mask_clearance 0))
          (footprint "L:FP" (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000001") (at 5 10)
            (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "11111111-0000-4000-8000-000000000002"))
            {fp_zone})
          {z_gnd}
          {z_pwr}
          {z_empty})"#,
        fp_zone = zone("11111111-0000-4000-8000-000000000003", "FP_ZONE", 0.0),
        z_gnd = zone("11111111-0000-4000-8000-000000000010", "GND_POUR", 20.0),
        z_pwr = zone("11111111-0000-4000-8000-000000000011", "PWR_1", 30.0),
        z_empty = zone("11111111-0000-4000-8000-000000000012", "", 40.0),
    );
    std::fs::write(&file, board).unwrap();
    let mut doc = Document::open(&file).unwrap();
    let before = doc.text().unwrap();

    let top_zones = |d: &mut Document| -> Vec<String> {
        let p = sexpr::parse(&d.text().unwrap()).unwrap();
        let mut v: Vec<String> = p.all("zone").map(|z| z.get("name").map(|n| n.arg(0)).unwrap_or_default()).collect();
        v.sort();
        v
    };
    let fp_zones = |d: &mut Document| -> Vec<String> {
        let p = sexpr::parse(&d.text().unwrap()).unwrap();
        p.all("footprint")
            .flat_map(|f| f.all("zone"))
            .map(|z| z.get("name").map(|n| n.arg(0)).unwrap_or_default())
            .collect()
    };

    let fp = doc.find("11111111-0000-4000-8000-000000000001").unwrap();
    let z_gnd = doc.find("11111111-0000-4000-8000-000000000010").unwrap();
    let z_pwr = doc.find("11111111-0000-4000-8000-000000000011").unwrap();
    let z_empty = doc.find("11111111-0000-4000-8000-000000000012").unwrap();

    // 1. Edit::Duplicate: renames top-level named zones, leaves FP_ZONE and "" untouched, 1 undo step.
    doc.apply(&Edit::Duplicate { ids: vec![fp, z_gnd, z_pwr, z_empty], delta: [0., 15.], numbers: None }).unwrap();
    assert_eq!(top_zones(&mut doc), vec!["", "", "GND_POUR", "GND_POUR_1", "PWR_1", "PWR_2"]);
    assert_eq!(fp_zones(&mut doc), vec!["FP_ZONE", "FP_ZONE"]);
    doc.undo().unwrap();
    assert_eq!(doc.text().unwrap(), before);

    // 2. Edit::Arrange: array of 3 copies (unique within one array), then a second array of 3 (continues numbering).
    let at = |dx: f64, dy: f64| Place { delta: [dx, dy], degrees: 0., about: None };
    let copies1 = vec![
        (z_gnd, at(10., 0.)),
        (z_gnd, at(20., 0.)),
        (z_gnd, at(30., 0.)),
        (fp, at(10., 0.)),
        (z_empty, at(10., 0.)),
    ];
    doc.apply(&Edit::Arrange { moves: vec![], copies: copies1, renumber: false }).unwrap();
    assert_eq!(
        top_zones(&mut doc),
        vec!["", "", "GND_POUR", "GND_POUR_1", "GND_POUR_2", "GND_POUR_3", "PWR_1"]
    );
    assert_eq!(fp_zones(&mut doc), vec!["FP_ZONE", "FP_ZONE"]);
    let after_arr1 = doc.text().unwrap();

    let copies2 = vec![
        (z_gnd, at(10., 20.)),
        (z_gnd, at(20., 20.)),
        (z_gnd, at(30., 20.)),
    ];
    doc.apply(&Edit::Arrange { moves: vec![], copies: copies2, renumber: false }).unwrap();
    assert_eq!(
        top_zones(&mut doc),
        vec!["", "", "GND_POUR", "GND_POUR_1", "GND_POUR_2", "GND_POUR_3", "GND_POUR_4", "GND_POUR_5", "GND_POUR_6", "PWR_1"]
    );
    // 1 undo removes the second array cleanly; 2nd undo restores exact initial bytes.
    doc.undo().unwrap();
    assert_eq!(doc.text().unwrap(), after_arr1);
    doc.undo().unwrap();
    assert_eq!(doc.text().unwrap(), before);

    // 3. Edit::Arrange move-only keeps zone name unchanged.
    doc.apply(&Edit::Arrange { moves: vec![(z_gnd, at(5., 5.))], copies: vec![], renumber: false }).unwrap();
    assert_eq!(top_zones(&mut doc), vec!["", "GND_POUR", "PWR_1"]);
    doc.undo().unwrap();
    assert_eq!(doc.text().unwrap(), before);

    // 4. Edit::CopyZone onto B.Cu deduplicates via the same shared helper and undoes in 1 step.
    doc.apply(&Edit::CopyZone { id: z_gnd, delta: [0., 0.], points: None, layer: Some("B.Cu".into()) }).unwrap();
    assert_eq!(top_zones(&mut doc), vec!["", "GND_POUR", "GND_POUR_1", "PWR_1"]);
    doc.undo().unwrap();
    assert_eq!(doc.text().unwrap(), before);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn only_the_boards_own_groups_are_found_in_its_text() {
    let of = |step: &str, head: &str| format!("(kicad_pcb{head}{step}(layers\n{step}{step}(0 \"F.Cu\" signal)\n{step})\n\
        {step}(footprint \"a\"\n{step}{step}(group \"in a part\"\n{step}{step}{step}(members \"x\")\n{step}{step})\n{step})\n\
        {step}(generated\n{step}{step}(type tuning_pattern)\n{step}{step}(members \"b\")\n{step})\n\
        {step}(gr_text \"(group (x)\")\n{step}(group \"one) \\\"(\"\n{step}{step}(members \"a\" \"b\")\n{step})\n{step}(grouped 1)\n)");
    for text in [of("\t", "\n"), of("  ", "\n"), of(" ", "\n"), of("\t", " ").replace('\n', " ")] {
        let whole = sexpr::parse(&text).unwrap();
        let want: Vec<_> = whole.all("group").chain(whole.all("generated")).cloned().collect();
        assert_eq!(want.len(), 2);
        assert_eq!(groups_in(&text).unwrap(), want, "{text}");
    }
    assert!(groups_in("(kicad_pcb (version 1))").unwrap().is_empty());
}

/// What is read of a board piece by piece is what its text has as a whole, also after edits.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn a_copy_has_what_the_whole_board_says() {
    let mut doc = open_doc(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let mut made = vec![];
    for round in 0..4 {
        let began = std::time::Instant::now();
        let groups = doc.board_groups().unwrap();
        println!("round {round}: {} groups in {:?}", groups.len(), began.elapsed());
        let text = decode_snapshot(doc.render().unwrap()).unwrap();
        let whole = sexpr::parse(&text).unwrap();
        assert_eq!(*groups, whole.all("group").chain(whole.all("generated")).cloned().collect::<Vec<_>>());
        assert_eq!(doc.board_head().unwrap(), ["version", "layers"].map(|k| whole.get(k).cloned().unwrap()));
        let table: HashMap<String, String> = whole.all("net").map(|n| (n.arg(0), n.arg(1))).collect();
        let numbers: HashMap<String, u32> = table.iter().map(|(code, name)| (name.clone(), code.parse().unwrap())).collect();
        let ids: Vec<u64> = doc.items.iter().zip(&doc.ids).filter(|(t, _)| t.parent == KB_NONE && matches!(t.kind, KB_ITEM_FOOTPRINT | KB_ITEM_TRACK | KB_ITEM_VIA)).map(|(_, id)| *id).collect();
        for &id in ids.iter().step_by((ids.len() / 300).max(1)) {
            let mut n = doc.expression(doc.get(id).unwrap()).unwrap();
            let nets = doc.nets_of(std::slice::from_ref(&n)).unwrap();
            assert!(nets.iter().all(|(code, name)| table.get(code) == Some(name)), "{nets:?}");
            let mut slow = n.clone();
            name_nets(&mut n, &nets);
            name_nets(&mut slow, &table);
            assert_eq!(n, slow);
            if let Some(codes) = doc.codes_of(std::slice::from_ref(&n)).unwrap() {
                assert!(codes.iter().all(|(name, code)| numbers.get(name) == Some(code)), "{codes:?}");
            }
        }
        // Everything of a group, or of what is generated, takes that along.
        for g in groups.iter() {
            let m = g.get("members").unwrap();
            let Some(own) = (1..m.items().len()).map(|i| doc.stable.get(&uuid_words(&m.arg(i - 1))?).copied()).collect::<Option<Vec<u64>>>() else { continue };
            if own.iter().any(|id| doc.get(*id).is_err()) { continue }
            let out = sexpr::parse(&doc.copy_out(&own, [0.; 2]).unwrap()).unwrap();
            assert!(out.items().iter().any(|n| identity(n).map(|u| u.arg(0)) == identity(g).map(|u| u.arg(0))));
            doc.refresh().unwrap();
        }
        if round == 0 {
            // Pasted, and a part of a group is moved.
            let text = doc.copy_out(&ids[..1], [0.; 2]).unwrap();
            made = doc.paste("", &text, [500., 0.], None).unwrap();
        } else if round == 1 {
            Session::undo(&mut doc, "").unwrap();
            made.clear();
        } else if let Some(id) = groups.iter().find_map(|g| doc.stable.get(&uuid_words(&g.get("members")?.arg(0))?).copied()).filter(|_| round == 2) {
            Session::apply(&mut doc, "", &Edit::Move { ids: vec![id], delta: [0.5, 0.] }).unwrap();
        }
    }
    assert!(made.is_empty());
}
