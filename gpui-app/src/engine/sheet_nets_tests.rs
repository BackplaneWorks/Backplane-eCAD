use super::{Project, borrow_aliases, members, only_this_copy};
use crate::{editors::{schematic_hierarchy::HierarchyTree, sexpr::parse}, engine::{Document, OpenSheet, Origin, Session}};
use std::{collections::HashMap, path::PathBuf, sync::Arc};

#[test]
fn a_symbol_is_left_with_its_reference_in_one_copy() {
    let mut tree = parse(
        r#"(kicad_sch (symbol (property "Reference" "R1") (instances (project "p" (path "/r/a" (reference "R1") (unit 1)) (path "/r/b" (reference "R2") (unit 1))))))"#,
    )
    .unwrap();
    only_this_copy(&mut tree, "p", Some("/r/b"));
    assert_eq!(tree.compact(), r#"(kicad_sch (symbol (property "Reference" "R2")))"#);
}

#[test]
fn a_label_that_leads_to_no_part_has_the_projects_name() {
    let netlist = parse(
        r#"(export (components (comp (ref "R1") (sheetpath (names "/Power/") (tstamps "/aa/"))))
            (nets (net (code "1") (name "/CK")) (net (code "2") (name "/Power/CK")) (net (code "3") (name "GND"))))"#,
    )
    .unwrap();
    let meant = |here: &str, name: &str| Project::new(&netlist, &parse("(kicad_sch)").unwrap(), Some(here)).meant(name);
    assert_eq!(meant("/root", "CK").as_deref(), Some("/CK"));
    assert_eq!(meant("/root/aa", "CK").as_deref(), Some("/Power/CK"));
    assert_eq!(meant("/root/aa", "GND").as_deref(), Some("GND"));
    assert_eq!(meant("/root", "USB{D_P D_N}"), None);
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
        let sources = borrow_aliases(&mut tree, &at(file), &at("root.kicad_sch"), beside);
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
    let open = |text: String| [OpenSheet { path: at("sub/child.kicad_sch"), origin: Arc::new(Text(text)), revision: 1 }];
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

#[test]
fn a_net_in_a_bus_may_have_the_name_of_the_sheet_it_goes_into() {
    let netlist = parse(r#"(export (nets (net (name "/ADC/IN1")) (net (name "/A/X")) (net (name "/B/X"))))"#).unwrap();
    let tree = parse(
        r#"(kicad_sch (sheet (property "Sheetname" "ADC") (pin "IN[1..2]" input))
            (sheet (property "Sheetname" "A") (pin "{X}" input)) (sheet (property "Sheetname" "B") (pin "{X}" input)))"#,
    )
    .unwrap();
    let project = Project::new(&netlist, &tree, Some("/root"));
    assert_eq!(project.meant("IN1").as_deref(), Some("/ADC/IN1"));
    assert_eq!(project.meant("IN2"), None);
    assert_eq!(project.meant("X"), None);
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
