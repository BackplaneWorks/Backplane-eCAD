use super::{borrow_aliases, members, only_this_copy};
use crate::{editors::{schematic_hierarchy::HierarchyTree, sexpr::{Sexpr, parse}}, engine::{Document, OpenSheet, Origin, Session}};
use std::{collections::HashMap, fs, path::{Path, PathBuf}, sync::Arc};

#[test]
fn a_symbol_is_left_with_its_reference_in_one_copy() {
    let mut tree = parse(
        r#"(kicad_sch (symbol (unit 1) (property "Reference" "R1") (instances (project "p" (path "/r/a" (reference "R1") (unit 1)) (path "/r/b" (reference "R2") (unit 2))))))"#,
    )
    .unwrap();
    only_this_copy(&mut tree, "p", Some("/r/b"));
    assert_eq!(tree.compact(), r#"(kicad_sch (symbol (unit 2) (property "Reference" "R2")))"#);
}

/// Pin 1 of unit A is where pin 2 of unit B is.
#[test]
fn each_copy_of_a_sheet_connects_the_unit_that_it_shows() {
    let sheet = parse(
        r#"(kicad_sch (lib_symbols (symbol "T:U"
            (symbol "U_1_1" (pin passive line (at 0 0 0) (length 0) (name "") (number "1")))
            (symbol "U_2_1" (pin passive line (at 10 0 0) (length 0) (name "") (number "2")))))
          (label "A" (at 0 0 0) (uuid "a")) (label "B" (at 10 0 0) (uuid "b"))
          (symbol (lib_id "T:U") (at 0 0 0) (unit 1) (uuid "u") (property "Reference" "U1") (property "Value" "U")
            (instances (project "other" (path "/x" (reference "U?") (unit 1)))
              (project "p" (path "/r/a" (reference "U1") (unit 1)) (path "/r/b" (reference "U2") (unit 2))))))"#,
    )
    .unwrap();
    let list = parse(r#"(export (nets (net (name "/a/A") (node (ref "U1") (pin "1"))) (net (name "/b/B") (node (ref "U2") (pin "2")))))"#).unwrap();
    for (here, net, label) in [("/r/a", "/a/A", "a"), ("/r/b", "/b/B", "b")] {
        let mut tree = sheet.clone();
        only_this_copy(&mut tree, "p", Some(here));
        let found = crate::editors::schematic_review::SheetConnectivity::with_netlist(PathBuf::new(), String::new(), &tree, Some(&list)).unwrap();
        assert_eq!(found.net_uuids.get(net).map(Vec::as_slice), Some(&[label.to_owned()][..]), "{here}");
    }
}

/// An open sheet that has this text.
struct Text(String);
impl Origin for Text {
    fn view(self: Arc<Self>) -> Result<Box<dyn Session + Send>, String> { unreachable!() }
    fn text(&self) -> Result<Vec<u8>, String> { Ok(self.0.clone().into()) }
    fn unsaved(&self) -> Result<bool, String> { Ok(true) }
    fn handle(&self) -> u64 { 7 }
    fn revision(&self) -> Result<u64, String> { Ok(1) }
    fn ask(&self, _: &str, _: &serde_json::Value) -> Result<serde_json::Value, String> { unreachable!() }
}

#[test]
fn a_bus_alias_is_the_projects_wherever_it_is() {
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| crate::engine::agents::canonical_path(folder.path()).unwrap().join(name);
    std::fs::create_dir(at("sub")).unwrap();
    let alias = |name: &str, of: &str| format!(r#"(bus_alias "{name}" (members "{of}"))"#);
    let sheet = |files: &[&str], more: &str| format!("(kicad_sch {more} {})", files.iter().map(|f| format!(r#"(sheet (property "Sheetname" "S") (property "Sheetfile" "{f}" (at 0 0 0)))"#)).collect::<String>());
    let write = |name: &str, text: String| std::fs::write(at(name), text).unwrap();
    // The root names a sheet in another folder, and that one names the root again.
    write("root.kicad_sch", sheet(&["sub/child.kicad_sch"], &alias("DATA", "ROOT")));
    write("sub/child.kicad_sch", sheet(&["../sub/deep.kicad_sch", "../root.kicad_sch"], &alias("OLD", "X")));
    let part = r#"(symbol (lib_id "L:P") (property "Reference" "U1") (property "Sheetfile" "other.kicad_sch"))"#;
    write("sub/deep.kicad_sch", sheet(&[], &(alias("DATA", "DEEP") + part)));
    write("top.kicad_sch", sheet(&[], &alias("TOP", "X")));
    // Neither of these is of the project.
    write("other.kicad_sch", sheet(&[], &alias("DATA", "WRONG")));
    write("sub/other.kicad_sch", sheet(&[], &(alias("DATA", "WRONG") + &alias("NONE", "X"))));
    write("root.kicad_pro", r#"{"schematic": {"top_level_sheets": [{"filename": "root.kicad_sch"}, {"filename": "top.kicad_sch"}]}}"#.into());
    let known = |file: &str, own: String, beside: &[OpenSheet]| {
        let mut tree = parse(&own).unwrap();
        let sources = borrow_aliases(&mut tree, &at(file), &at("root.kicad_sch"), beside, &mut Default::default());
        let mut all = tree.all("bus_alias").map(|a| format!("{}={}", a.arg(0), a.get("members").unwrap().items()[1..].iter().map(|m| m.text()).collect::<Vec<_>>().join(","))).collect::<Vec<_>>();
        all.sort();
        (all.join(" "), sources.into_iter().map(|s| s.0).collect::<Vec<_>>())
    };
    let (deep, sources) = known("sub/deep.kicad_sch", "(kicad_sch)".into(), &[]);
    assert_eq!(deep, "DATA=ROOT OLD=X TOP=X");
    assert_eq!(sources, ["root.kicad_pro", "root.kicad_sch", "sub/child.kicad_sch", "top.kicad_sch"].map(at));
    // Its own come first, and from the root it is found though it is in another folder.
    assert!(known("sub/deep.kicad_sch", sheet(&[], &alias("DATA", "OWN")), &[]).0.starts_with("DATA=OWN "));
    assert!(known("root.kicad_sch", sheet(&["sub/child.kicad_sch"], ""), &[]).0.starts_with("DATA=DEEP "));
    // What another sheet has now counts, also when an alias was removed or it names other sheets.
    let open = |text: String| [OpenSheet { path: at("sub/child.kicad_sch"), origin: Arc::new(Text(text)), revision: 1, read_as: None }];
    let root = || sheet(&["sub/child.kicad_sch"], "");
    assert_eq!(known("root.kicad_sch", root(), &open(sheet(&["deep.kicad_sch"], &alias("NEW", "X")))).0, "DATA=DEEP NEW=X TOP=X");
    assert_eq!(known("root.kicad_sch", root(), &open("(kicad_sch)".into())).0, "TOP=X");
    // The space around a name is not part of it, and what follows the word may be on the next line.
    assert_eq!(known("root.kicad_sch", root(), &open("(kicad_sch ( bus_alias\n\" DATA \" (members \"D0\")))".into())).0, "DATA=D0 TOP=X");
    assert_eq!(known("root.kicad_sch", sheet(&["sub/child.kicad_sch"], &alias(" DATA ", "OWN")), &[]).0, "DATA=OWN OLD=X TOP=X");
    // One in a text, or in something else, is none.
    let note = r#"(kicad_sch (text "Ex. \" (bus_alias DATA (members D0)) (sheet (property Sheetfile deep.kicad_sch))") (group (bus_alias "DATA" (members "D0"))))"#;
    assert_eq!(known("root.kicad_sch", root(), &open(note.into())).0, "TOP=X");
    // A list in the project stands in for all of those, also for the sheet's own. An empty one did not in old projects.
    let with = |settings: &str| {
        write("root.kicad_pro", settings.into());
        let (all, sources) = known("root.kicad_sch", sheet(&["sub/child.kicad_sch"], &alias("OWN", "X")), &[]);
        // The nets come through every sheet, wherever the aliases are from.
        assert_eq!(sources, ["root.kicad_pro", "sub/child.kicad_sch", "sub/deep.kicad_sch"].map(at));
        all
    };
    assert_eq!(with(r#"{"meta": {"version": 1}, "schematic": {"bus_aliases": {"LISTED": ["A", "B\"C"]}}}"#), "LISTED=A,B\"C");
    let sheets = "DATA=DEEP OLD=X OWN=X";
    for (meta, all) in [(r#""meta": {"version": 3},"#, sheets), (r#""meta": {"version": 4},"#, ""), ("", "")] {
        assert_eq!(with(&format!(r#"{{{meta} "schematic": {{"bus_aliases": {{}}}}}}"#)), all, "{meta}");
        assert_eq!(with(&format!(r#"{{{meta} "schematic": {{"bus_aliases": null}}}}"#)), sheets, "{meta}");
    }
    // A comment changes nothing about it.
    assert_eq!(with(r#"{"meta": {"version": 4}, /* note */ "schematic": {"bus_aliases": {}}}"#), "");
    // A top sheet with the separators of Windows counts, with its aliases and as a file to watch.
    write("sub/top.kicad_sch", sheet(&[], &alias("DOWN", "X")));
    write("root.kicad_pro", r#"{"schematic": {"top_level_sheets": [{"filename": "root.kicad_sch"}, {"filename": "sub\\top.kicad_sch"}]}}"#.into());
    let (all, sources) = known("root.kicad_sch", sheet(&[], ""), &[]);
    assert_eq!((all.as_str(), sources), ("DOWN=X", ["root.kicad_pro", "sub/top.kicad_sch"].map(at).to_vec()));
}

#[test]
fn a_projects_aliases_are_read_as_kicad_reads_them() {
    let read = |rows: &str| super::project_aliases(&serde_json::from_str(&format!(r#"{{"schematic": {{"bus_aliases": {rows}}}}}"#)).unwrap());
    let one = |name: &str, of: &[&str]| (name.to_owned(), of.iter().map(|m| m.to_string()).collect::<Vec<_>>());
    assert_eq!(read(r#"{"B": [" x ", "", 5, "y"], "A ": ["late"], " A": ["first"], " ": ["z"], "C": "no list"}"#), Some(vec![one("A", &["first"]), one("B", &["x", "y"])]));
    assert_eq!(read("[]"), None);
}

#[test]
fn only_a_sheet_names_a_sheet() {
    let of = |text: &str| super::below(text).join(" ");
    assert_eq!(of("(kicad_sch (sheet\n\t(at 0 0)\n\t(property \"Sheetfile\" \"a.kicad_sch\"))(sheet (property \"Sheet file\" \"b\"))(sheet_instances (path \"/\")))"), "a.kicad_sch b");
    assert_eq!(of(r#"(kicad_sch (sheet (property "SheetFile" " sub\\c.kicad_sch ")))"#), "sub/c.kicad_sch");
    assert_eq!(of(r#"(kicad_sch (symbol (property "Sheetfile" "x.kicad_sch")) (sheet (property "Sheetfile" "")))"#), "");
}

#[test]
fn a_bus_has_its_nets() {
    let aliases = HashMap::from([
        ("I2C".to_owned(), vec!["SCL".to_owned(), "SDA".to_owned()]),
        ("PCIe".to_owned(), vec!["TX0+".to_owned(), "~{RST}".to_owned(), "~{CLKREQ}".to_owned()]),
    ]);
    let of = |bus: &str| members(bus, &aliases).join(" ");
    assert_eq!(of("D1_[0..2]"), "D1_0 D1_1 D1_2");
    assert_eq!(of("D[2..1]"), "D1 D2");
    assert_eq!(of("{CK D[0..1]}"), "CK D0 D1");
    assert_eq!(of("USB{DP DM}"), "USB.DP USB.DM");
    assert_eq!(of("{I2C INT}"), "SCL SDA INT");
    assert_eq!(of("PCIe_{C1x1}{PCIe}"), "PCIe_{C1x1}.TX0+ PCIe_{C1x1}.~{RST} PCIe_{C1x1}.~{CLKREQ}");
    assert_eq!(of("PCIe_{C1x1}{~{RST},~{CLKREQ}}"), "PCIe_{C1x1}.~{RST} PCIe_{C1x1}.~{CLKREQ}");
    assert_eq!(members(r#"{"CLK REQ" EN}"#, &aliases), ["CLK REQ", "EN"]);
    assert_eq!(members(r#"{A\ B,C}"#, &aliases), ["A B", "C"]);
    // Formatting wrapping only `[1..2]` decorates the range indices, not the expanded net names
    // (`common/project/net_settings.cpp:1600-1619`).
    assert_eq!(of("D_{[1..2]}"), "D1 D2");
    assert_eq!(of("{A {B C}}"), "");
    assert_eq!(of("I2C_{SYS}{I2C}"), "I2C_{SYS}.SCL I2C_{SYS}.SDA");
    assert_eq!(of("{SCL ~{RST}}"), "SCL ~{RST}");
    assert_eq!(of("PCIe_{C1x1}.~{CLKREQ}"), "");
    assert_eq!(of("~{RESET}"), "");
    assert_eq!(of("${NET}"), "");
    assert_eq!(of("D[0..4000000000]"), "");
}

/// The net of every item of every copy of every sheet of KICAD_TEST_ROOT, with where it is, for a
/// comparison with KiCad.
#[test]
#[ignore = "requires KICAD_TEST_ROOT and the real Blood library"]
fn nets_of_each_copy() {
    let root = PathBuf::from(std::env::var_os("KICAD_TEST_ROOT").unwrap());
    let project = root.file_stem().unwrap().to_string_lossy().into_owned();
    let tree = HierarchyTree::from_root(&root).unwrap();
    for node in &tree.nodes {
        let mut doc = Document::open(&node.file).unwrap();
        let here = tree.kicad_instance_path(node);
        doc.show_copy(&project, &here).unwrap();
        let mut ids: Vec<u64> = doc.scene().unwrap().items().iter().map(|i| i.id).collect();
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            let kind = doc.kind(id).unwrap().0;
            if !matches!(kind.as_str(), "wire" | "label") {
                continue;
            }
            let net = doc.properties(id).unwrap().into_iter().find(|p| p.0 == "Net").unwrap().1;
            if !net.is_empty() {
                assert!(doc.net_items(&net).unwrap().contains(&id));
            }
            println!("NET\t{here}\t{kind}\t{}\t{net}", doc.uuid(id).unwrap());
        }
    }
}

/// Names that are looked up on another thread are those that are looked up here, and they are only taken for
/// the state they were read in.
#[test]
fn names_are_looked_up_beside_the_document() {
    if !crate::engine::test_by_itself() { return }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let u = |n: u32| format!("71000000-0000-4000-8000-{n:012}");
    let small = "(effects (font (size 1.27 1.27)))";
    let wire = |n: u32, y: u32| format!(r#"(wire (pts (xy 25.4 {y}) (xy 50.8 {y})) (stroke (width 0) (type default)) (uuid "{}"))"#, u(n));
    let sheet = |n: u32, rest: String| {
        format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) {rest} (embedded_fonts no))"#, u(n))
    };
    let below = format!(
        r#"(sheet (at 50.8 45.72) (size 20.32 10.16) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
        (property "Sheetname" "C" (at 50.8 45 0) {small}) (property "Sheetfile" "c.kicad_sch" (at 50.8 57 0) {small})
        (pin "IN" input (at 50.8 50.8 180) (uuid "{}") {small}) (instances (project "top" (path "/{}" (page "2")))))
        {} (label "HERE" (at 30.48 50.8 0) {small} (uuid "{}")) (sheet_instances (path "/" (page "1")))"#,
        u(2), u(3), u(1), wire(4, 50) .replace(" 50)", " 50.8)"), u(5)
    );
    let (top, child) = (dir.join("top.kicad_sch"), dir.join("c.kicad_sch"));
    std::fs::write(&top, sheet(1, below)).unwrap();
    std::fs::write(&child, sheet(6, format!(r#"{} (hierarchical_label "IN" (shape input) (at 25.4 60 180) {small} (uuid "{}"))"#, wire(7, 60), u(8)))).unwrap();
    std::fs::write(dir.join("top.kicad_pro"), "{}").unwrap();

    let mut doc = Document::open(&child).unwrap();
    doc.show_copy("top", &format!("/{}/{}", u(1), u(2))).unwrap();
    let (line, label) = (doc.find(&u(7)).unwrap(), doc.find(&u(8)).unwrap());
    let read = |doc: &Document| {
        let reader = doc.nets_reader();
        std::thread::spawn(move || reader.read()).join().unwrap().unwrap()
    };
    assert!(doc.nets_wanted().is_some());
    let mut names = read(&doc).unwrap();
    assert!(doc.install_nets(&mut names));
    assert!(doc.nets_wanted().is_none());
    let found = (doc.class_net(line).unwrap(), doc.class_net(label).unwrap(), doc.nets().unwrap());
    assert_eq!(found.0.as_deref(), Some("/HERE"));
    let mut fresh = Document::open(&child).unwrap();
    fresh.show_copy("top", &format!("/{}/{}", u(1), u(2))).unwrap();
    let (a, b) = (fresh.find(&u(7)).unwrap(), fresh.find(&u(8)).unwrap());
    assert_eq!(found, (fresh.class_net(a).unwrap(), fresh.class_net(b).unwrap(), fresh.nets().unwrap()));
    // Another view numbers its items by itself.
    assert!(!fresh.install_nets(&mut read(&doc).unwrap()));

    // An edit in the parent, that is only in its editor: also when it comes after the names were read.
    let mut parent = Document::open_shared(&top).unwrap();
    let mut early = read(&doc).unwrap();
    let id = parent.find(&u(5)).unwrap();
    parent.apply(&crate::engine::Edit::SetProperty { id, key: "Text".into(), value: "NEW".into() }).unwrap();
    doc.install_nets(&mut early);
    assert!(doc.nets_wanted().is_some());
    let mut names = read(&doc).unwrap();
    assert!(doc.install_nets(&mut names) && doc.nets_wanted().is_none());
    assert_eq!(doc.class_net(line).unwrap().as_deref(), Some("/NEW"));

    // One in the sheet itself, before it is read or before it is taken over.
    let (late, mut early) = (doc.nets_reader(), read(&doc).unwrap());
    doc.apply(&crate::engine::Edit::Move { ids: vec![label], delta: [0., 5.08] }).unwrap();
    assert!(late.read().unwrap().is_none());
    assert!(!doc.install_nets(&mut early) && doc.nets_wanted().is_some());
}

/// Every net of every copy of every sheet of KICAD_TEST_ROOT, looked up in both ways.
#[test]
#[ignore = "requires KICAD_TEST_ROOT and the real Blood library"]
fn names_beside_the_document_are_the_same() {
    let root = PathBuf::from(std::env::var_os("KICAD_TEST_ROOT").unwrap());
    let project = root.file_stem().unwrap().to_string_lossy().into_owned();
    let tree = HierarchyTree::from_root(&root).unwrap();
    let (mut nets, mut held) = (0, std::time::Duration::ZERO);
    // A few copies of a sheet are enough.
    let mut copies = HashMap::new();
    let nodes: Vec<_> = tree.nodes.iter().filter(|n| { let c = copies.entry(&n.file).or_insert(0); *c += 1; *c <= 2 }).collect();
    // Part `i/n` of them, as the nets of a large project take long.
    let part = std::env::var("KICAD_TEST_PART").ok().and_then(|p| p.split_once('/').map(|(i, n)| (i.parse().unwrap(), n.parse().unwrap())));
    let (first, each): (usize, usize) = part.unwrap_or((0, 1));
    let nodes: Vec<_> = nodes.into_iter().skip(first).step_by(each).collect();
    for node in &nodes {
        let mut doc = Document::open(&node.file).unwrap();
        doc.show_copy(&project, &tree.kicad_instance_path(node)).unwrap();
        let mut ids: Vec<u64> = doc.scene().unwrap().items().iter().map(|i| i.id).collect();
        ids.sort_unstable();
        ids.dedup();
        let all = |doc: &mut Document| (ids.iter().map(|id| doc.class_net(*id).ok()).collect::<Vec<_>>(), doc.nets().unwrap());
        let began = std::time::Instant::now();
        assert!(doc.nets_wanted().is_some());
        let reader = doc.nets_reader();
        held = held.max(began.elapsed());
        let mut names = reader.read().unwrap().unwrap();
        // Before the names are put in, they are looked up here.
        let here = all(&mut doc);
        assert!(doc.install_nets(&mut names) && doc.nets_wanted().is_none());
        assert_eq!(all(&mut doc), here, "{}", node.instance_path);
        nets += here.0.iter().flatten().flatten().count();
    }
    println!("SAME\t{project}\t{} copies\t{nets} items with nets\tat most {held:?} here", nodes.len());
}

/// Of a real design: the short netlist that the names come from says of sheets, nets and pins what the whole one says.
#[test]
#[ignore = "takes a schematic, KICAD_TEST_ROOT"]
fn the_short_netlist_tells_the_same_nets() {
    let root = PathBuf::from(std::env::var_os("KICAD_TEST_ROOT").unwrap());
    let mut doc = Document::open(&root).unwrap();
    let mut ask = |short: bool| {
        let input = serde_json::json!({"path": root, "root": root, "docs": {root.to_string_lossy(): doc.handle().to_string()}, "nets_only": short});
        let began = std::time::Instant::now();
        let raw = doc.engine.zone_read("SchExportNetlist", &input).unwrap();
        let asked = began.elapsed();
        let list = parse(serde_json::from_str::<serde_json::Value>(&raw).unwrap()["netlist"].as_str().unwrap()).unwrap();
        let said = |n: &crate::editors::sexpr::Sexpr, key: &str| n.get(key).unwrap().arg(0);
        let sheets: Vec<_> = list.get("design").unwrap().all("sheet").map(|s| (said(s, "name"), said(s, "tstamps"))).collect();
        let nets: Vec<_> = list.get("nets").unwrap().all("net")
            .map(|n| (said(n, "name"), n.all("node").map(|p| (said(p, "ref"), said(p, "pin"))).collect::<Vec<_>>())).collect();
        (sheets, nets, list.get("components").is_some(), raw.len(), asked)
    };
    let (whole, short) = (ask(false), ask(true));
    assert!(whole.0 == short.0 && whole.1 == short.1);
    assert!(!short.1.is_empty() && whole.2 && !short.2, "the library knows no nets_only");
    println!("SHORT\t{}\t{} sheets\t{} nets\t{} to {} bytes\t{:?} to {:?}", root.display(), short.0.len(), short.1.len(), whole.3, short.3, whole.4, short.4);
}

/// `part` was in the schematic `a` first. In `b` it is new and not saved, and shown there it belongs to `b`.
#[test]
fn a_new_sheet_belongs_to_the_schematic_that_is_not_saved_yet() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let at = |name: &str| dir.join(name).with_extension("kicad_sch");
    let u = |n: u32| format!("75000000-0000-4000-8000-{n:012}");
    let small = "(effects (font (size 1.27 1.27)))";
    let sheet = |n: u32, lib: &str, rest: String| {
        format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols {lib}) {rest} (embedded_fonts no))"#, u(n))
    };
    let root = |name: &str, n: u32, with: bool| {
        let below = format!(
            r#"(sheet (at 50.8 45.72) (size 20.32 10.16) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
            (property "Sheetname" "IN_{name}" (at 50.8 45 0) {small}) (property "Sheetfile" "part.kicad_sch" (at 50.8 57 0) {small})
            (instances (project "{name}" (path "/{}" (page "2")))))"#, u(n + 1), u(n));
        std::fs::write(at(name), sheet(n, "", format!(r#"{} (sheet_instances (path "/" (page "1")))"#, if with { &below } else { "" }))).unwrap();
        std::fs::write(at(name).with_extension("kicad_pro"), "{}").unwrap();
    };
    root("a", 100, true);
    root("b", 200, true);
    let lib = format!(r#"(symbol "T:U" (property "Reference" "U" (at 0 0 0) {small}) (symbol "U_1_1" (pin passive line (at 0 0 0) (length 2.54) (name "1" {small}) (number "1" {small}))))"#);
    std::fs::write(at("part"), sheet(300, &lib, format!(
        r#"(wire (pts (xy 25.4 25.4) (xy 50.8 25.4)) (stroke (width 0) (type default)) (uuid "{}")) (label "SIG" (at 30.48 25.4 0) {small} (uuid "{}"))
        (symbol (lib_id "T:U") (at 25.4 25.4 0) (unit 1) (uuid "{}") (property "Reference" "U1" (at 101.6 40.64 0) {small})
          (instances (project "a" (path "/{}/{}" (reference "U1") (unit 1)))))"#, u(301), u(302), u(303), u(100), u(101)))).unwrap();
    // Its editor has the sheet, the file does not.
    let _b = Document::open_shared(&at("b")).unwrap();
    root("b", 200, false);
    let mut part = Document::open(&at("part")).unwrap();
    let wire = part.find(&u(301)).unwrap();
    for (project, n) in [("a", 100), ("b", 200)] {
        part.show_copy(project, &format!("/{}/{}", u(n), u(n + 1))).unwrap();
        assert_eq!(part.class_net(wire).unwrap(), Some(format!("/IN_{project}/SIG")));
    }
}

/// Only the sheets of the project count while its names are looked up, wherever they are.
#[test]
fn edits_in_another_project_are_no_news() {
    if !crate::engine::test_by_itself() { return }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let u = |n: u32| format!("76000000-0000-4000-8000-{n:012}");
    let small = "(effects (font (size 1.27 1.27)))";
    let write = |at: &str, n: u32, rest: &str| {
        let at = dir.join(at);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(&at, format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols)
            (wire (pts (xy 25.4 25.4) (xy 50.8 25.4)) (stroke (width 0) (type default)) (uuid "{}")) (label "SIG" (at 30.48 25.4 0) {small} (uuid "{}")) {rest} (embedded_fonts no))"#, u(n), u(n + 1), u(n + 2))).unwrap();
        at
    };
    let below = format!(r#"(sheet (at 50.8 45.72) (size 20.32 10.16) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
        (property "Sheetname" "C" (at 50.8 45 0) {small}) (property "Sheetfile" "../../shared/c.kicad_sch" (at 50.8 57 0) {small})
        (instances (project "a" (path "/{}" (page "2"))))) (sheet_instances (path "/" (page "1")))"#, u(110), u(100));
    let a = write("one/a/a.kicad_sch", 100, &below);
    let b = write("two/b/b.kicad_sch", 200, "");
    let c = write("shared/c.kicad_sch", 300, "");
    // Another version of the same project.
    let twin = write("old/a/a.kicad_sch", 400, "");
    for root in [&a, &b, &twin] { std::fs::write(root.with_extension("kicad_pro"), "{}").unwrap(); }
    let rename = |doc: &mut Document, n: u32, to: &str| {
        let id = doc.find(&u(n)).unwrap();
        doc.apply(&crate::engine::Edit::SetProperty { id, key: "Text".into(), value: to.into() }).unwrap();
    };
    let mut doc = Document::open_shared(&a).unwrap();
    doc.show_copy("a", &format!("/{}", u(100))).unwrap();
    let wire = doc.find(&u(101)).unwrap();
    let mut other = Document::open_shared(&b).unwrap();
    let mut twin = Document::open_shared(&twin).unwrap();

    // They are edited all the time.
    for round in 0..5 {
        let reader = doc.nets_reader();
        let read = std::thread::spawn(move || reader.read());
        let mut edits = 0;
        while edits < 2 || !read.is_finished() {
            rename(&mut other, 202, &format!("B{round}_{edits}"));
            rename(&mut twin, 402, &format!("T{round}_{edits}"));
            edits += 1;
        }
        let mut names = read.join().unwrap().unwrap().expect("given up for an edit in another project");
        assert!(doc.install_nets(&mut names));
        rename(&mut other, 202, "B");
        rename(&mut twin, 402, "T");
        assert!(doc.nets_wanted().is_none(), "looked up again for an edit in another project");
        rename(&mut doc, 102, &format!("A{round}"));
    }
    // Neither do files that are saved beside it, or in the folder above.
    doc.class_net(wire).unwrap();
    for other in ["one/a/lone.kicad_sch", "one/lone.kicad_sch"] {
        write(other, 500, "");
        assert!(doc.nets_wanted().is_none(), "looked up again for {other}");
    }
    // The open sheets of other projects are not copied for a lookup.
    rename(&mut doc, 102, "AGAIN");
    let before = super::COPIES.load(std::sync::atomic::Ordering::SeqCst);
    let mut names = doc.nets_reader().read().unwrap().unwrap();
    assert!(doc.install_nets(&mut names));
    assert_eq!(super::COPIES.load(std::sync::atomic::Ordering::SeqCst), before);
    // A sheet of its own from another folder: opened, changed and closed.
    let known = |doc: &mut Document| {
        assert!(doc.nets_wanted().is_some());
        doc.class_net(wire).unwrap();
        assert!(doc.nets_wanted().is_none());
    };
    rename(&mut doc, 102, "ONCE_MORE");
    known(&mut doc);
    let mut child = Document::open_shared(&c).unwrap();
    known(&mut doc);
    rename(&mut child, 302, "NEW");
    known(&mut doc);
    drop(child);
    known(&mut doc);
    // One that becomes a sheet of the project counts as it is there.
    rename(&mut other, 202, "UNSAVED");
    let id = doc.find(&u(110)).unwrap();
    doc.apply(&crate::engine::Edit::SetProperty { id, key: "Sheetfile".into(), value: "../../two/b/b.kicad_sch".into() }).unwrap();
    let mut names = doc.nets_reader().read().unwrap().unwrap();
    assert!(doc.install_nets(&mut names));
    rename(&mut other, 202, "LATER");
    assert!(doc.nets_wanted().is_some());
    drop((other, twin));
}

/// Two versions of a project have the same names and numbers. A sheet that both have goes by the one it is shown in.
#[test]
fn a_shared_sheet_has_the_nets_of_the_version_it_is_shown_in() {
    if !crate::engine::test_by_itself() { return }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let u = |n: u32| format!("7a000000-0000-4000-8000-{n:012}");
    let small = "(effects (font (size 1.27 1.27)))";
    let write = |at: &str, n: u32, rest: &str| {
        let at = dir.join(at);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(&at, format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) {rest} (embedded_fonts no))"#, u(n))).unwrap();
        at
    };
    let [old, new] = ["old", "new"].map(|version| {
        let root = write(&format!("{version}/top.kicad_sch"), 100, &format!(r#"(sheet (at 50.8 45.72) (size 20.32 10.16) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
            (property "Sheetname" "{version}" (at 50.8 45 0) {small}) (property "Sheetfile" "../shared/c.kicad_sch" (at 50.8 57 0) {small})
            (instances (project "top" (path "/{}" (page "2"))))) (sheet_instances (path "/" (page "1")))"#, u(110), u(100)));
        std::fs::write(root.with_extension("kicad_pro"), "{}").unwrap();
        root
    });
    let lib = format!(r#"(symbol "T:U" (property "Reference" "U" (at 0 0 0) {small}) (symbol "U_1_1" (pin passive line (at 0 0 0) (length 2.54) (name "1" {small}) (number "1" {small}))))"#);
    let child = write("shared/c.kicad_sch", 300, &format!(r#"(wire (pts (xy 25.4 25.4) (xy 50.8 25.4)) (stroke (width 0) (type default)) (uuid "{}")) (label "SIG" (at 30.48 25.4 0) {small} (uuid "{}"))
        (symbol (lib_id "T:U") (at 25.4 25.4 0) (unit 1) (uuid "{}") (property "Reference" "U1" (at 101.6 40.64 0) {small})
          (instances (project "top" (path "/{}/{}" (reference "U1") (unit 1)))))"#, u(301), u(302), u(303), u(100), u(110)));
    let text = std::fs::read_to_string(&child).unwrap().replace("(lib_symbols)", &format!("(lib_symbols {lib})"));
    std::fs::write(&child, text).unwrap();
    let _roots = [&old, &new].map(|root| Document::open_shared(root).unwrap());
    let mut doc = Document::open_shared(&child).unwrap();
    doc.show_copy("top", &format!("/{}/{}", u(100), u(110))).unwrap();
    let wire = doc.find(&u(301)).unwrap();
    let show = |doc: &mut Document, root: &std::path::Path| {
        doc.show_place(crate::engine::Place { project_file: Some(root.with_extension("kicad_pro")), ..Default::default() }).unwrap();
    };
    let mut keys = vec![];
    for (root, name) in [(&old, "/old/SIG"), (&new, "/new/SIG"), (&old, "/old/SIG")] {
        show(&mut doc, root);
        keys.push(doc.nets_wanted().unwrap());
        assert_eq!(doc.class_net(wire).unwrap().as_deref(), Some(name));
        assert!(doc.nets_wanted().is_none());
    }
    // What failed for the one does not count for the other.
    assert!(!keys[0].same_sheet(&keys[1]) && keys[0].same_sheet(&keys[2]));
    // Names that were looked up for the one are not taken for the other.
    let mut names = doc.nets_reader().read().unwrap().unwrap();
    show(&mut doc, &new);
    assert!(!doc.install_nets(&mut names));
    assert_eq!(doc.class_net(wire).unwrap().as_deref(), Some("/new/SIG"));
}

/// What is on disk still counts: a sheet of the project that is not open, and the parent of a sheet that was opened alone.
#[test]
fn sheets_on_disk_are_followed() {
    if !crate::engine::test_by_itself() { return }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let u = |n: u32| format!("7c000000-0000-4000-8000-{n:012}");
    let small = "(effects (font (size 1.27 1.27)))";
    std::fs::create_dir_all(dir.join("top/in")).unwrap();
    let (root, child) = (dir.join("top/top.kicad_sch"), dir.join("top/in/part.kicad_sch"));
    let lib = format!(r#"(symbol "T:U" (property "Reference" "U" (at 0 0 0) {small}) (symbol "U_1_1" (pin passive line (at 0 0 0) (length 2.54) (name "1" {small}) (number "1" {small}))))"#);
    let write_child = |label: &str| std::fs::write(&child, format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols {lib})
        (wire (pts (xy 25.4 25.4) (xy 50.8 25.4)) (stroke (width 0) (type default)) (uuid "{}")) (label "{label}" (at 30.48 25.4 0) {small} (uuid "{}"))
        (symbol (lib_id "T:U") (at 25.4 25.4 0) (unit 1) (uuid "{}") (property "Reference" "U1" (at 101.6 40.64 0) {small})
          (instances (project "top" (path "/{}/{}" (reference "U1") (unit 1))))) (embedded_fonts no))"#, u(301), u(302), u(303), u(304), u(100), u(110))).unwrap();
    write_child("SIG");
    let mut alone = Document::open_shared(&child).unwrap();
    let wire = alone.find(&u(302)).unwrap();
    assert_eq!(alone.class_net(wire).unwrap().as_deref(), Some("/SIG"));
    std::fs::write(&root, format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols)
        (sheet (at 50.8 45.72) (size 20.32 10.16) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
        (property "Sheetname" "IN" (at 50.8 45 0) {small}) (property "Sheetfile" "in/part.kicad_sch" (at 50.8 57 0) {small})
        (instances (project "top" (path "/{}" (page "2"))))) (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#, u(100), u(110), u(100))).unwrap();
    std::fs::write(root.with_extension("kicad_pro"), "{}").unwrap();
    assert!(alone.nets_wanted().is_some());
    assert_eq!(alone.class_net(wire).unwrap().as_deref(), Some("/IN/SIG"));
    drop(alone);

    let mut top = Document::open_shared(&root).unwrap();
    let nets = |top: &mut Document| top.all_nets().unwrap();
    assert!(nets(&mut top).contains(&"/IN/SIG".to_owned()));
    assert!(top.nets_wanted().is_none());
    write_child("OTHER_NAME");
    assert!(top.nets_wanted().is_some());
    assert!(nets(&mut top).contains(&"/IN/OTHER_NAME".to_owned()));
}

/// A turned part of two units and a second body, a power symbol that has its flags from another one, and a bus alias.
#[test]
fn a_sheet_trimmed_for_names_connects_the_same() {
    let look = "(effects (font (size 1.27 1.27))) (stroke (width 0))";
    let whole = parse(&format!(r##"(kicad_sch (uuid "s") (bus_alias "AL" (members "A" "B")) (text "note" (at 0 0 0) {look}) (image (at 1 1) (data "xx"))
        (lib_symbols
          (symbol "T:U" (property "Reference" "U" (at 0 0 0) {look}) (property "Footprint" "F" (at 0 0 0) {look})
            (symbol "U_2_1" (rectangle (start 0 0) (end 1 1) {look}) (pin passive line (at 7 0 0) (length 2) (name "x" {look}) (number "1" {look})))
            (symbol "U_2_2" (polyline (pts (xy 0 0) (xy 1 1)) {look}) (pin passive line (at 5.08 2.54 0) (length 2) (name "x" {look}) (number "3" {look}))))
          (symbol "BASE" (power local) (symbol "BASE_1_1" (pin power_in line (at 0 0 90) (length 0) (name "" {look}) (number "1" {look}))))
          (symbol "DER" (extends "BASE") (property "Value" "DER" (at 0 0 0) {look})))
        (wire (pts (xy 0 0) (xy 20 0)) {look} (uuid "w1")) (label "OUT" (at 20 0 0) {look} (uuid "l1"))
        (symbol (lib_name "DER") (lib_id "T:U") (at 0 0 0) (unit 1) (uuid "p1") (property "Reference" "#PWR1" (at 0 0 0) {look}) (property "Value" "VL" (at 0 0 0) {look}) (property "Note" "n" (at 0 0 0) {look}))
        (symbol (lib_id "T:U") (at 50 50 90) (mirror y) (unit 2) (convert 2) (uuid "u1") (property "Reference" "U1" (at 0 0 0) {look}) (property "Value" "U" (at 0 0 0) {look}))
        (sheet (at 80 0) (size 10 10) {look} (uuid "in") (property "Sheetname" "IN" (at 0 0 0) {look}) (property "Sheetfile" "c.kicad_sch" (at 0 0 0) {look}) (pin "OUT" input (at 80 5 180) {look} (uuid "sp"))))"##)).unwrap();
    let less = super::for_names(&whole);
    let nets = |tree| {
        let list = parse(r#"(export (nets (net (name "/N3") (node (ref "U1") (pin "3"))) (net (name "/N1") (node (ref "U1") (pin "1")))))"#).unwrap();
        let pins = crate::editors::schematic_review::PinNets::of(&list);
        let c = crate::editors::schematic_review::SheetConnectivity::with_pin_nets(PathBuf::new(), String::new(), tree, None, Some(&pins)).unwrap();
        (c.net_uuids, c.net_symbols, c.project_names)
    };
    let found = nets(&whole);
    assert!(found.0.contains_key("VL") && found.1.contains_key("\u{1}/N3") && !found.1.contains_key("\u{1}/N1"), "{found:?}");
    assert_eq!(nets(&less), found);
    let text = less.compact();
    for kept in ["(bus_alias \"AL\" (members \"A\" \"B\"))", "(power local)", "(extends \"BASE\")", "\"Sheetname\"", "\"Sheetfile\"", "\"OUT\" input"] {
        assert!(text.contains(kept), "{kept}");
    }
    for gone in ["effects", "stroke", "polyline", "rectangle", "image", "note", "Footprint", "Note"] {
        assert!(!text.contains(gone), "{gone}");
    }
}

/// The nets of the wires, labels and pins of a sheet by UUID, and of its buses.
fn all_nets_of(doc: &mut Document) -> std::collections::BTreeMap<String, String> {
    let mut ids: Vec<u64> = doc.scene().unwrap().items().iter().map(|i| i.id).collect();
    ids.sort_unstable();
    ids.dedup();
    let nets = ids.into_iter().filter_map(|id| Some((format!("{} {}", doc.uuid(id).ok()?, doc.pin_name(id).unwrap_or_default()), doc.class_net(id).ok()??)));
    nets.collect()
}
/// A sheet that no copy was chosen of goes by one of its copies, and by that in all of it.
fn goes_by_one_copy(root: &Path, file: &Path, tree: &HierarchyTree) -> (usize, usize) {
    let project = root.file_stem().unwrap().to_string_lossy().into_owned();
    let alone = all_nets_of(&mut Document::open(file).unwrap());
    let mut least = usize::MAX;
    for node in tree.nodes.iter().filter(|n| n.file == file) {
        let mut doc = Document::open(file).unwrap();
        doc.show_copy(&project, &tree.kicad_instance_path(node)).unwrap();
        let own = all_nets_of(&mut doc);
        least = least.min(own.iter().filter(|(k, v)| alone.get(*k) != Some(v)).count() + alone.keys().filter(|k| !own.contains_key(*k)).count());
        if least == 0 {
            break;
        }
    }
    (alone.len(), least)
}
#[test]
#[ignore = "requires KICAD_TEST_ROOT and the real Blood library"]
fn sheets_without_a_copy_go_by_one_of_theirs() {
    let root = PathBuf::from(std::env::var_os("KICAD_TEST_ROOT").unwrap());
    let tree = HierarchyTree::from_root(&root).unwrap();
    let mut wrong = 0;
    for file in tree.unique_files() {
        let (all, off) = goes_by_one_copy(&root, &file, &tree);
        println!("ALONE {off} of {all} differ in {}", file.file_name().unwrap().to_string_lossy());
        wrong += off;
    }
    assert_eq!(wrong, 0);
}
/// Two copies that show different units, whose pins are on different wires. The file has what the second one shows.
#[test]
fn a_sheet_opened_alone_is_the_copy_that_its_file_shows() {
    if !crate::engine::test_by_itself() { return }
    let u = |n: u32| format!("7c100000-0000-4000-8000-{n:012}");
    let small = "(effects (font (size 1.27 1.27)))";
    let line = "(stroke (width 0) (type default))";
    let head = |n: u32, library: &str| format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols {library})"#, u(n));
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path().canonicalize().unwrap();
    let field = |key: &str, value: &str| format!(r#"(property "{key}" "{value}" (at 50.8 40 0) {small})"#);
    let pin = |unit: u8, x: f64, angle: u16| format!(r#"(symbol "Dual_{unit}_1" (pin passive line (at {x} 0 {angle}) (length 2.54) (name "P{unit}" {small}) (number "{unit}" {small})))"#);
    let library = format!(r#"(symbol "L:Dual" {} {} {} {})"#, field("Reference", "U"), field("Value", "Dual"), pin(1, -5.08, 0), pin(2, 5.08, 180));
    let at = |sheet: u32| format!("/{}/{}", u(1), u(sheet));
    let part = |id: u32, y: f64, on: [(&str, u8); 2]| {
        let own = [10, 11].iter().zip(on).map(|(n, (name, unit))| format!(r#"(path "{}" (reference "{name}") (unit {unit}))"#, at(*n))).collect::<String>();
        format!(r#"(symbol (lib_id "L:Dual") (at 50.8 {y} 0) (unit {}) (uuid "{}") {} {} (instances (project "top" {own})))"#, on[1].1, u(id), field("Reference", on[1].0), field("Value", "Dual"))
    };
    let wire = |x: f64, y: f64, id: u32| format!(r#"(wire (pts (xy {x} {y}) (xy {} {y})) {line} (uuid "{}"))"#, x + 10.16, u(id));
    let gnd = format!(r#"(global_label "GND" (shape input) (at 35.56 25.4 180) {small} (uuid "{}"))"#, u(29));
    let child = [
        head(2, &library), part(20, 25.4, [("U1", 1), ("U3", 2)]), part(21, 50.8, [("U1", 2), ("U3", 1)]),
        wire(35.56, 25.4, 25), wire(55.88, 25.4, 26), wire(35.56, 50.8, 27), wire(55.88, 50.8, 28), gnd, "(embedded_fonts no))".into(),
    ].concat();
    fs::write(dir.join("c.kicad_sch"), child).unwrap();
    let sheet = |n: u32, name: &str, x: f64| format!(
        r#"(sheet (at {x} 40.64) (size 25.4 20.32) {line} (fill (color 0 0 0 0)) (uuid "{}") (property "Sheetname" "{name}" (at {x} 40 0) {small})
        (property "Sheetfile" "c.kicad_sch" (at {x} 62 0) {small}) (instances (project "top" (path "/{}" (page "{n}")))))"#, u(n), u(1));
    let root = dir.join("top.kicad_sch");
    fs::write(&root, [head(1, ""), sheet(10, "L", 25.4), sheet(11, "R", 76.2), r#"(sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#.into()].concat()).unwrap();
    fs::write(dir.join("top.kicad_pro"), "{}").unwrap();
    let file = dir.join("c.kicad_sch");
    let mut alone = Document::open(&file).unwrap();
    let mut right = Document::open(&file).unwrap();
    right.show_copy("top", &at(11)).unwrap();
    let (alone, right) = (all_nets_of(&mut alone), all_nets_of(&mut right));
    assert!(right.values().any(|n| n.contains("U3")), "{right:?}");
    assert_eq!(alone, right);
}

/// Power symbols of a sheet, and those that are not on the net of their value.
fn off_their_net(doc: &mut Document) -> (usize, Vec<String>) {
    let tree = parse(&doc.text().unwrap()).unwrap();
    let library = tree.get("lib_symbols");
    let is_power = |s: &Sexpr| {
        let name = s.get("lib_name").or(s.get("lib_id")).map(|n| n.arg(0)).unwrap_or_default();
        library.and_then(|l| l.all("symbol").find(|k| k.arg(0) == name)).is_some_and(|k| k.get("power").is_some())
    };
    let (mut all, mut off) = (0, vec![]);
    for symbol in tree.all("symbol").filter(|s| is_power(s)) {
        let value = symbol.all("property").find(|p| p.arg(0) == "Value").map(|p| p.arg(1)).unwrap_or_default();
        let id = doc.find(&symbol.get("uuid").unwrap().arg(0)).unwrap();
        let net = doc.class_net(id).unwrap().unwrap_or_default();
        all += 1;
        if net.rsplit('/').next() != Some(value.as_str()) {
            off.push(format!("{value} on {net:?}"));
        }
    }
    (all, off)
}
/// KICAD_TEST_SHEETS: a folder. Two that are on one wire have one net, and so not all are on their own.
#[test]
#[ignore = "requires KICAD_TEST_SHEETS and the real Blood library"]
fn power_symbols_are_on_their_nets() {
    let mut files: Vec<_> = fs::read_dir(std::env::var_os("KICAD_TEST_SHEETS").unwrap()).unwrap().map(|f| f.unwrap().path()).filter(|f| f.extension().is_some_and(|e| e == "kicad_sch")).collect();
    files.sort();
    for file in files {
        let (all, off) = off_their_net(&mut Document::open(&file).unwrap());
        println!("POWER {} of {all} in {}: {:?}", off.len(), file.file_name().unwrap().to_string_lossy(), &off[..off.len().min(3)]);
    }
}
/// Pieces of a sheet's text.
mod drawn {
    pub const SMALL: &str = "(effects (font (size 1.27 1.27)))";
    pub const LINE: &str = "(stroke (width 0) (type default))";
    pub const END: &str = r#"(sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#;
    pub fn u(n: u32) -> String {
        format!("7c200000-0000-4000-8000-{n:012}")
    }
    pub fn field(key: &str, value: &str) -> String {
        format!(r#"(property "{key}" "{value}" (at 50.8 40 0) {SMALL})"#)
    }
    pub fn head(n: u32) -> String {
        let library = format!(
            r##"(lib_symbols (symbol "L:R" {} {} (symbol "R_1_1" (pin passive line (at -5.08 0 0) (length 2.54) (name "A" {SMALL}) (number "1" {SMALL})) (pin passive line (at 5.08 0 180) (length 2.54) (name "B" {SMALL}) (number "2" {SMALL}))))
            (symbol "power:GND" (power) {} {} (symbol "GND_1_1" (pin power_in line (at 0 0 270) (length 0) (name "GND" {SMALL}) (number "1" {SMALL})))))"##,
            field("Reference", "R"), field("Value", "R"), field("Reference", "#PWR"), field("Value", "GND"));
        format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") {library}"#, u(n))
    }
    /// `names` are its paths with the reference on each.
    pub fn part(id: u32, lib: &str, x: f64, y: f64, names: &[(&str, &str)], value: &str) -> String {
        let own = names.iter().map(|(path, name)| format!(r#"(path "{path}" (reference "{name}") (unit 1))"#)).collect::<String>();
        format!(r#"(symbol (lib_id "{lib}") (at {x} {y} 0) (unit 1) (uuid "{}") {} {} (instances (project "top" {own})))"#, u(id), field("Reference", names[0].1), field("Value", value))
    }
    pub fn wire(x: f64, y: f64, id: u32) -> String {
        format!(r#"(wire (pts (xy {x} {y}) (xy {} {y})) {LINE} (uuid "{}"))"#, x + 10.16, u(id))
    }
    pub fn label(text: &str, x: f64, y: f64, id: u32) -> String {
        format!(r#"(label "{text}" (at {x} {y} 0) {SMALL} (uuid "{}"))"#, u(id))
    }
    /// A sheet at 76.2, 76.2 on the root `path`.
    pub fn sheet(id: u32, path: &str, name: &str, file: &str, pins: &str) -> String {
        format!(r#"(sheet (at 76.2 76.2) (size 25.4 20.32) {LINE} (fill (color 0 0 0 0)) (uuid "{}") {} {} {pins} (instances (project "top" (path "{path}" (page "2")))))"#, u(id), field("Sheetname", name), field("Sheetfile", file))
    }
}
/// A file that is left in the folder of a project, with parts whose references are other parts' there by now.
#[test]
fn a_sheet_that_no_project_has_is_named_by_itself() {
    if !crate::engine::test_by_itself() { return }
    use drawn::*;
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path().canonicalize().unwrap();
    // Here R1 is on V1 and R2 on a global OUT.
    let root = format!("/{}", u(1));
    let top = [head(1), part(20, "L:R", 50.8, 25.4, &[(&root, "R1")], "R"), part(21, "L:R", 50.8, 50.8, &[(&root, "R2")], "R"),
        wire(35.56, 25.4, 25), label("V1", 38.1, 25.4, 26), wire(35.56, 50.8, 27), label("OUT", 38.1, 50.8, 28).replace("(label", "(global_label"), END.into()].concat();
    fs::write(dir.join("top.kicad_sch"), top).unwrap();
    fs::write(dir.join("top.kicad_pro"), r#"{"schematic": {"bus_aliases": {"ALI": ["OTHER"]}}}"#).unwrap();
    // It was used three times once.
    let were = [90, 91, 92].map(|n| format!("/{}/{}", u(1), u(n)));
    let left = [head(2), part(30, "L:R", 50.8, 25.4, &[(&were[0], "R1"), (&were[1], "R2"), (&were[2], "R5")], "R"),
        part(31, "power:GND", 35.56, 25.4, &[(&were[0], "#PWR01"), (&were[1], "#PWR02"), (&were[2], "#PWR03")], "GND"),
        wire(35.56, 25.4, 35), wire(55.88, 25.4, 36), label("OUT", 58.42, 25.4, 37),
        format!(r#"(bus (pts (xy 35.56 76.2) (xy 55.88 76.2)) {LINE} (uuid "{}")) (bus_alias "ALI" (members "LOCAL"))"#, u(38)), label("{ALI}", 38.1, 76.2, 39), "(embedded_fonts no))".into()].concat();
    let file = dir.join("left.kicad_sch");
    fs::write(&file, left).unwrap();
    let mut doc = Document::open(&file).unwrap();
    let nets = [35, 36, 37].map(|n| { let id = doc.find(&u(n)).unwrap(); doc.class_net(id).unwrap().unwrap_or_default() });
    assert_eq!(nets, ["GND", "/OUT", "/OUT"]);
    assert_eq!(off_their_net(&mut doc), (1, vec![]));
    let all = doc.all_nets().unwrap();
    assert!(all.iter().all(|n| !n.contains("V1") && n != "OUT"), "{all:?}");
    let bus = doc.find(&u(38)).unwrap();
    let Some(crate::engine::SchHighlightTarget::Bus { members, .. }) = doc.sch_highlight_target(bus).unwrap() else { panic!("no bus") };
    assert_eq!(members, ["/LOCAL"]);
    // Once a sheet refers to it, it is one of the project's, also before that is saved.
    let sheet = sheet(92, &root, "S", "left.kicad_sch", "");
    let top = dir.join("top.kicad_sch");
    let without = fs::read_to_string(&top).unwrap();
    fs::write(&top, without.replace("(sheet_instances", &format!("{sheet} (sheet_instances"))).unwrap();
    let _open = Document::open_shared(&top).unwrap();
    fs::write(&top, without).unwrap();
    let id = doc.find(&u(37)).unwrap();
    assert_eq!(doc.class_net(id).unwrap().as_deref(), Some("/S/OUT"));
}

/// A label can say what another net of the project is called, on a sheet where that net is, too.
#[test]
fn a_label_does_not_join_the_net_that_a_pin_is_on() {
    if !crate::engine::test_by_itself() { return }
    use drawn::*;
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path().canonicalize().unwrap();
    let (root, child) = (format!("/{}", u(1)), format!("/{}/{}", u(1), u(90)));
    let pin = format!(r#"(pin "IN" input (at 76.2 81.28 180) {SMALL} (uuid "{}"))"#, u(91));
    let top = [head(1), part(20, "L:R", 50.8, 81.28, &[(&root, "R1")], "R"), wire(55.88, 81.28, 25), wire(66.04, 81.28, 26),
        label("L", 60.96, 81.28, 27).replace("(label", "(global_label"), sheet(90, &root, "Child", "child.kicad_sch", &pin), END.into()].concat();
    fs::write(dir.join("top.kicad_sch"), top).unwrap();
    fs::write(dir.join("top.kicad_pro"), "{}").unwrap();
    let below = [head(2), part(30, "L:R", 50.8, 25.4, &[(&child, "R2")], "R"), wire(35.56, 25.4, 35),
        label("IN", 35.56, 25.4, 36).replace("(label", "(hierarchical_label").replace("(at", "(shape input) (at"),
        wire(35.56, 50.8, 37), label("L", 38.1, 50.8, 38), "(embedded_fonts no))".into()].concat();
    let file = dir.join("child.kicad_sch");
    fs::write(&file, below).unwrap();
    let mut doc = Document::open(&file).unwrap();
    let nets = [35, 36, 37, 38].map(|n| { let id = doc.find(&u(n)).unwrap(); doc.class_net(id).unwrap().unwrap_or_default() });
    assert_eq!(nets, ["L", "L", "/Child/L", "/Child/L"]);
    // R2 is under IN and under the name of its pin's net.
    let mut pins = doc.nets().unwrap();
    pins.sort();
    assert_eq!(pins, [("/Child/L".to_owned(), 0), ("L".to_owned(), 1)]);
}

/// The nets of the pins with this number on a sheet, in the order of the symbols' UUIDs.
fn nets_of_pins(doc: &mut Document, number: &str) -> Vec<String> {
    let pins = doc.swappable().unwrap();
    let on = pins.iter().filter(|p| p.number == number).map(|p| (doc.uuid(p.symbol).unwrap(), doc.class_net(p.id.unwrap()).unwrap().unwrap_or_default()));
    on.collect::<std::collections::BTreeMap<_, _>>().into_values().collect()
}

/// Neither the reference nor the number of a pin says which net it is on when others have the same, or when a pin map
/// takes it to another pad.
#[test]
fn pins_are_told_apart_by_their_symbols() {
    if !crate::engine::test_by_itself() { return }
    use drawn::*;
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path().canonicalize().unwrap();
    let root = format!("/{}", u(1));
    let copies = [90, 95].map(|n| format!("{root}/{}", u(n)));
    let pin = |id: u32| format!(r#"(pin "IN" input (at 76.2 81.28 180) {SMALL} (uuid "{}"))"#, u(id));
    // Each copy of the child is on a net of the top's, all parts are R?, and R7 has its pins the other way round.
    let turned = part(22, "L:R", 50.8, 25.4, &[(&root, "R7")], "R").replace("(unit 1) (uuid", r#"(unit 1) (pin_map_override (mode named_map) (map "turned")) (uuid"#);
    let top = [head(1).replace(r#"(symbol "R_1_1""#, r#"(pin_maps (pin_map "turned" (entry "1" "2") (entry "2" "1"))) (symbol "R_1_1""#),
        turned, wire(35.56, 25.4, 23), label("ONE", 38.1, 25.4, 24), wire(55.88, 25.4, 25), label("TWO", 58.42, 25.4, 26),
        wire(66.04, 81.28, 27), label("FIRST", 68.58, 81.28, 28), sheet(90, &root, "A", "child.kicad_sch", &pin(91)),
        wire(66.04, 131.28, 29), label("SECOND", 68.58, 131.28, 30), sheet(95, &root, "B", "child.kicad_sch", &pin(96)).replace("76.2 81.28", "76.2 131.28").replace("(at 76.2 76.2)", "(at 76.2 126.2)"), END.into()].concat();
    fs::write(dir.join("top.kicad_sch"), top).unwrap();
    fs::write(dir.join("top.kicad_pro"), "{}").unwrap();
    let on = [(copies[0].as_str(), "R?"), (copies[1].as_str(), "R?")];
    let below = [head(2), part(40, "L:R", 50.8, 25.4, &on, "R"), wire(35.56, 25.4, 41),
        label("IN", 35.56, 25.4, 42).replace("(label", "(hierarchical_label").replace("(at", "(shape input) (at"), wire(55.88, 25.4, 43), label("X", 58.42, 25.4, 44),
        part(50, "L:R", 50.8, 50.8, &on, "R"), wire(35.56, 50.8, 51), label("Y", 38.1, 50.8, 52), wire(55.88, 50.8, 53), label("Z", 58.42, 50.8, 54), "(embedded_fonts no))".into()].concat();
    let child = dir.join("child.kicad_sch");
    fs::write(&child, below).unwrap();
    let mut doc = Document::open(&dir.join("top.kicad_sch")).unwrap();
    let net = |doc: &mut Document, n: u32| { let id = doc.find(&u(n)).unwrap(); doc.class_net(id).unwrap().unwrap_or_default() };
    assert_eq!([23, 25, 27, 29].map(|n| net(&mut doc, n)), ["/ONE", "/TWO", "/FIRST", "/SECOND"]);
    assert_eq!((nets_of_pins(&mut doc, "1"), nets_of_pins(&mut doc, "2")), (vec!["/ONE".to_owned()], vec!["/TWO".to_owned()]));
    for (copy, first, name) in [(&copies[0], "/FIRST", "A"), (&copies[1], "/SECOND", "B")] {
        let mut doc = Document::open(&child).unwrap();
        doc.show_copy("top", copy).unwrap();
        let own = |net: &str| format!("/{name}/{net}");
        assert_eq!([41, 43, 51, 53].map(|n| net(&mut doc, n)), [first.to_owned(), own("X"), own("Y"), own("Z")]);
        assert_eq!(nets_of_pins(&mut doc, "1"), [first.to_owned(), own("Y")]);
        assert_eq!(nets_of_pins(&mut doc, "2"), [own("X"), own("Z")]);
    }
    // The Net Navigator lists them so, too.
    let tree = HierarchyTree::from_root(&dir.join("top.kicad_sch")).unwrap();
    let nets = doc.nets_reader().read_tree(&tree, &vec![]).unwrap().unwrap().1.unwrap();
    let pins = |net: &str| -> Vec<(String, String)> {
        let things = nets[net].iter().flat_map(|s| s.things.iter().map(|t| (t.uuid.clone(), format!("{:?}", t.what))));
        things.filter(|t| t.1.starts_with("Pin")).map(|t| (t.0, if t.1.contains(r#"name: "A""#) { "A" } else { "B" }.to_owned())).collect()
    };
    for (net, id, name) in [("/ONE", 22, "A"), ("/TWO", 22, "B"), ("/FIRST", 40, "A"), ("/SECOND", 40, "A"), ("/A/X", 40, "B"), ("/B/Z", 50, "B")] {
        assert_eq!(pins(net), [(u(id), name.to_owned())], "{net}");
    }
}

/// KiCad takes the reference and the unit of a symbol that has no entry for its sheet from those that it has.
#[test]
fn a_left_over_symbol_has_the_unit_that_kicad_gives_it() {
    if !crate::engine::test_by_itself() { return }
    use drawn::*;
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().canonicalize().unwrap().join("left.kicad_sch");
    let (old, other) = (format!("/{}/{}", u(1), u(90)), format!("/{}/{}", u(1), u(91)));
    // Unit 1 has pin A on the left, unit 2 pin B on the right.
    let (first, second) = (" (pin passive line (at 5.08 0 180)", r#" (symbol "R_2_1" (pin passive line (at 5.08 0 180)"#);
    for on in [vec![(old.as_str(), "R1")], vec![(old.as_str(), "R1"), (other.as_str(), "R2")]] {
        let symbol = part(30, "L:R", 50.8, 25.4, &on, "R").replacen("(unit 1)", "(unit 2)", 1).replace(r#""Reference" "R1""#, r#""Reference" "R9""#);
        let text = [head(2).replacen(first, &format!("){second}"), 1), symbol,
            wire(35.56, 25.4, 35), label("LEFT", 38.1, 25.4, 36), wire(55.88, 25.4, 37), label("RIGHT", 58.42, 25.4, 38), "(embedded_fonts no))".into()].concat();
        fs::write(&file, text).unwrap();
        let mut doc = Document::open(&file).unwrap();
        let mut nets = doc.nets().unwrap();
        nets.sort();
        assert_eq!(nets, [("/LEFT".to_owned(), 1), ("/RIGHT".to_owned(), 0)]);
        assert_eq!(doc.nets_reader().read_tree(&HierarchyTree::from_root(&file).unwrap(), &vec![]).unwrap().unwrap().1.unwrap()["/LEFT"][0].things.len(), 2);
        // It is drawn so, too. Another unit is for this sheet, and the old entries stay.
        doc.show_copy("left", &format!("/{}", u(2))).unwrap();
        let drawn = |doc: &mut Document| doc.swappable().unwrap().iter().map(|p| (p.reference.clone(), p.number.clone())).collect::<Vec<_>>();
        assert_eq!(drawn(&mut doc), [("R1".to_owned(), "1".to_owned())]);
        let id = doc.find(&u(30)).unwrap();
        doc.apply(&crate::engine::Edit::SetProperty { id, key: "Unit".into(), value: "2".into() }).unwrap();
        assert_eq!(drawn(&mut doc), [("R1".to_owned(), "2".to_owned())]);
        let mut nets = doc.nets().unwrap();
        nets.sort();
        assert_eq!(nets, [("/LEFT".to_owned(), 0), ("/RIGHT".to_owned(), 1)]);
        let text = doc.text().unwrap();
        assert!(on.iter().all(|(path, name)| text.contains(path) && text.contains(&format!("\"{name}\""))) && text.contains(&format!("(path \"/{}\"", u(2))), "{text}");
    }
}

/// The first edit of a symbol that has no entry for its project is for one copy, also before the nets were looked up.
#[test]
fn a_new_reference_stays_on_its_copy() {
    if !crate::engine::test_by_itself() { return }
    use drawn::*;
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().canonicalize().unwrap().join("child.kicad_sch");
    let copies = [90, 95].map(|n| format!("/{}/{}", u(1), u(n)));
    let old = format!("/{}/{}", u(7), u(8));
    for entries in [vec![(old.as_str(), "R1")], vec![]] {
        let symbol = part(30, "L:R", 50.8, 25.4, &[(old.as_str(), "R1")], "R");
        let symbol = if entries.is_empty() { format!("{})", &symbol[..symbol.find("(instances").unwrap()]) } else { symbol.replace(r#"(project "top""#, r#"(project "other""#) };
        fs::write(&file, [head(2), symbol, "(embedded_fonts no))".into()].concat()).unwrap();
        let mut doc = Document::open(&file).unwrap();
        doc.show_copy("top", &copies[0]).unwrap();
        doc.show_place(crate::engine::blood::text_vars::Place { copies: copies.to_vec(), ..Default::default() }).unwrap();
        let id = doc.find(&u(30)).unwrap();
        doc.apply(&crate::engine::Edit::SetProperty { id, key: "Reference".into(), value: "R7".into() }).unwrap();
        let mut shown = copies.iter().map(|copy| {
            doc.show_copy("top", copy).unwrap();
            doc.swappable().unwrap()[0].reference.clone()
        });
        assert_eq!([shown.next().unwrap(), shown.next().unwrap()], ["R7", "R1"], "{entries:?}");
    }
}
