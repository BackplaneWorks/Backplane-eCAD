//! What the nets of a project's sheets are called, by the files on the disk.
use super::*;
use crate::editors::{schematic_review::PinNets, sexpr::parse};

struct Files(tempfile::TempDir);
/// The names on one copy: its own, those of nets by what they are called there, and those of items by UUID.
struct Copy {
    path: String,
    nets: HashMap<String, String>,
    items: HashMap<String, String>,
    /// The nets of each bus.
    buses: Vec<Vec<String>>,
}
impl Copy {
    fn net(&self, name: &str) -> &str {
        self.nets.get(name).map_or("-", String::as_str)
    }
    fn item(&self, uuid: &str) -> &str {
        self.items.get(uuid).map_or("-", String::as_str)
    }
}
fn project(files: &[(&str, &str)]) -> Files {
    let folder = tempfile::tempdir().unwrap();
    for (name, text) in files {
        let at = folder.path().join(name);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, text).unwrap();
    }
    Files(folder)
}
impl Files {
    fn copy_with(&self, here: Option<&str>, netlist: Option<&Sexpr>, aliases: &[(&str, &[&str])]) -> Copy {
        let root = self.0.path().join("top.kicad_sch");
        let aliases = aliases.iter().map(|a| (a.0.to_owned(), a.1.iter().map(|m| m.to_string()).collect())).collect();
        let listed: Vec<String> = netlist.into_iter().flat_map(|n| n.get("nets").unwrap().all("net")).map(|n| n.get("name").unwrap().arg(0)).collect();
        let listed = listed.iter().map(String::as_str).collect();
        let by_pin = netlist.map(PinNets::of);
        let mut read = HashMap::new();
        let own = here.is_none().then(|| parse(&fs::read_to_string(&root).unwrap()).unwrap());
        let current = own.as_ref().map(|t| (&*root, t));
        let (path, _, names) = names_in_project(&root, current, "top", here, &listed, by_pin.as_ref(), &[], &aliases, &mut vec![], &mut read).unwrap();
        // The items are found as in the lookup of an open sheet, by its own text.
        let mut items = HashMap::new();
        for sheet in read.values().map(|r| r.tree.clone()).chain(own.map(std::sync::Arc::new)) {
            let mut tree = (*sheet).clone();
            only_this_copy(&mut tree, "top", here);
            let wired = SheetConnectivity::with_pin_nets(PathBuf::new(), "top".into(), &tree, here, by_pin.as_ref()).unwrap();
            if wired.net_uuids.keys().all(|n| names.nets.contains_key(n)) {
                items.extend(names.of_items(&wired).into_iter().map(|(u, n)| (u.to_owned(), n)));
            }
        }
        let mut buses: Vec<_> = names.buses.into_iter().collect();
        buses.sort_by_key(|b| b.0);
        Copy { path, nets: names.nets, items, buses: buses.into_iter().map(|b| b.1.nets).collect() }
    }
    fn copy(&self, here: &str) -> Copy {
        self.copy_with(Some(here), None, &[])
    }
}
/// A sheet that is alone, as `/M/`.
fn alone(text: &str) -> Copy {
    let tree = parse(text).unwrap();
    let wired = SheetConnectivity::with_netlist(PathBuf::new(), String::new(), &tree, None).unwrap();
    let copy = SheetCopy::new("/M/".into(), 1, std::sync::Arc::new(tree), wired.clone());
    let names = net_names::names(&HashMap::from([("/m".to_owned(), copy)]), &HashMap::new(), &HashSet::new()).remove("/m").unwrap();
    let items = names.of_items(&wired).into_iter().map(|(u, n)| (u.to_owned(), n)).collect();
    let mut buses: Vec<_> = names.buses.into_iter().collect();
    buses.sort_by_key(|b| b.0);
    Copy { path: "/M/".into(), nets: names.nets, items, buses: buses.into_iter().map(|b| b.1.nets).collect() }
}

/// A bus at `y` with these labels, by their kind and text.
fn bus(y: usize, labels: &[(&str, &str)]) -> String {
    let mut out = format!(r#"(bus (pts (xy 0 {y}) (xy 40 {y})) (uuid "b{y}"))"#);
    for (i, (kind, text)) in labels.iter().enumerate() {
        out += &format!(r#"({kind} "{text}" (at {} {y} 0) (uuid "b{y}l{i}"))"#, i * 10);
    }
    out
}
/// A wire `w{y}` with these labels.
fn wire(y: usize, labels: &[(&str, &str)]) -> String {
    let mut out = format!(r#"(wire (pts (xy 0 {y}) (xy 40 {y})) (uuid "w{y}"))"#);
    for (i, (kind, text)) in labels.iter().enumerate() {
        out += &format!(r#"({kind} "{text}" (at {} {y} 0) (uuid "w{y}l{i}"))"#, i * 10);
    }
    out
}
/// A sheet whose pins, by name and height, are where the lines above end.
fn inner(uuid: &str, name: &str, file: &str, pins: &[(&str, usize)]) -> String {
    let pins: String = pins.iter().map(|(pin, y)| format!(r#"(pin "{pin}" input (at 40 {y} 180) (uuid "{uuid}-{y}"))"#)).collect();
    format!(r#"(sheet (at 40 0) (size 10 200) (uuid "{uuid}") (property "Sheetname" "{name}") (property "Sheetfile" "{file}") {pins})"#)
}
fn sheet(uuid: &str, what: &[String]) -> String {
    format!(r#"(kicad_sch (uuid "{uuid}") {})"#, what.concat())
}
const G: &str = "global_label";
const L: &str = "label";
const H: &str = "hierarchical_label";

#[test]
fn a_net_without_a_part_goes_by_its_label_and_sheet() {
    let library = r#"(lib_symbols (symbol "Device:R" (property "Value" "R"))
        (symbol "power:GND" (power) (symbol "GND_0_1" (pin power_in line (at 0 0 0) (length 0) (name "") (number "1"))))
        (symbol "power:VL" (power local) (symbol "VL_0_1" (pin power_in line (at 0 0 0) (length 0) (name "") (number "1")))))"#;
    let part = |lib: &str, y: usize, reference: &str, value: &str| format!(r##"(symbol (lib_id "{lib}") (at 0 {y} 0) (uuid "s{y}") (property "Reference" "{reference}") (property "Value" "{value}"))"##);
    let child = sheet("c", &[library.into(), part("Device:R", 0, "R1", "D1"), part("power:GND", 20, "#PWR01", "GND"), part("power:VL", 40, "#PWR02", "VCC"),
        wire(0, &[(L, "D1")]), wire(20, &[(L, "X")]), wire(40, &[(L, "VCC")]), wire(60, &[(G, "G0")])]);
    let root = sheet("r", &[inner("s1", "S1", "c.kicad_sch", &[]), inner("s2", "S2", "c.kicad_sch", &[]), wire(0, &[(L, "D0")]), wire(20, &[(G, "G1")])]);
    let files = project(&[("top.kicad_sch", &root), ("c.kicad_sch", &child)]);
    let netlist = parse(r#"(export (nets (net (name "/UNRELATED") (node (ref "R99") (pin "1")))))"#).unwrap();
    for netlist in [None, Some(&netlist)] {
        for (here, path) in [("/r/s1", "/S1/"), ("/r/s2", "/S2/")] {
            let on = files.copy_with(Some(here), netlist, &[]);
            assert_eq!(on.path, path);
            // The value of a part names no net, a power symbol's does: a local one only on its sheet.
            assert_eq!(["w0", "w20", "w40", "w60"].map(|w| on.item(w).to_owned()), [format!("{path}D1"), "GND".into(), format!("{path}VCC"), "G0".into()]);
        }
        let top = files.copy_with(None, netlist, &[]);
        assert_eq!((top.path.as_str(), top.item("w0"), top.item("w20")), ("/", "/D0", "G1"));
    }
}

#[test]
fn a_name_from_above_only_reaches_a_sheet_that_is_wired() {
    let root = sheet("r", &[bus(0, &[(L, "D[0..1]")]), wire(10, &[(L, "CLK_PARENT")]), inner("s1", "S", "c.kicad_sch", &[("D[0..1]", 0), ("CLK_IN", 10)]), inner("s2", "S2", "c.kicad_sch", &[("CLK_IN", 190)])]);
    let child = sheet("c", &[bus(0, &[(H, "D[0..1]")]), wire(20, &[(L, "D0")]), wire(10, &[(H, "CLK_IN")])]);
    let files = project(&[("top.kicad_sch", &root), ("c.kicad_sch", &child)]);
    let on = files.copy("/r/s1");
    assert_eq!((on.item("w10"), on.item("w20")), ("/CLK_PARENT", "/D0"));
    let on = files.copy("/r/s2");
    assert_eq!((on.item("w10"), on.item("w20")), ("/S2/CLK_IN", "/S2/D0"));
}

/// Wires that lead to a part on another sheet only have the name that the netlist gives that part's net.
#[test]
fn a_net_with_a_part_on_another_sheet_has_the_netlists_name() {
    let library = r#"(lib_symbols (symbol "T:R" (symbol "R_1_1" (pin passive line (at 0 0 0) (length 0) (name "") (number "1")))))"#;
    let part = r#"(symbol (lib_id "T:R") (at 0 20 0) (unit 1) (uuid "u") (property "Reference" "R1") (property "Value" "R"))"#;
    let root = sheet("r", &[bus(0, &[]), wire(10, &[(L, "CK")]), wire(30, &[(L, "GND")]), inner("a", "ADC", "a.kicad_sch", &[("IN[1..2]", 0), ("CK", 10)]), inner("b", "B", "b.kicad_sch", &[("IN[1..2]", 0), ("CK", 10)])]);
    let adc = sheet("ac", &[library.into(), part.into(), bus(0, &[(H, "IN[1..2]")]), wire(20, &[(L, "IN1")]), wire(10, &[(H, "CK")])]);
    let other = sheet("bc", &[bus(0, &[(H, "IN[1..2]")]), wire(20, &[(L, "IN1")]), wire(30, &[(L, "IN2")]), wire(10, &[(H, "CK")]), wire(40, &[(L, "FREE")])]);
    let files = project(&[("top.kicad_sch", &root), ("a.kicad_sch", &adc), ("b.kicad_sch", &other)]);
    let netlist = parse(r#"(export (nets (net (name "/KEPT") (node (ref "R1") (pin "1"))) (net (name "/B/FREE"))))"#).unwrap();
    let on = files.copy_with(Some("/r/b"), Some(&netlist), &[]);
    assert_eq!(["w20", "w30", "w10", "w40"].map(|w| on.item(w)), ["/KEPT", "/ADC/IN2", "/CK", "/B/FREE"]);
    assert_eq!(on.buses, [["/KEPT", "/ADC/IN2"]]);
    let top = files.copy_with(None, Some(&netlist), &[]);
    assert_eq!(top.buses, [["/KEPT", "/ADC/IN2"]]);
}

#[test]
fn aliases_of_the_project_text_variables_and_more_top_sheets_count() {
    let settings = r#"{"meta": {"version": 4}, "text_variables": {"DIR": "sub"}, "schematic": {"top_level_sheets": [
        {"filename": "top.kicad_sch", "name": "Root"}, {"filename": "r2.kicad_sch", "name": "R2"}]}}"#;
    let old = r#"(bus_alias "DATA" (members "OLD[0..1]"))"#;
    let files = project(&[
        ("top.kicad_pro", settings),
        ("top.kicad_sch", &sheet("r", &[old.into(), bus(0, &[(L, "{DATA}")]), inner("m", "M", "${DIR}/mid.kicad_sch", &[("D[0..1]", 0)])])),
        ("sub/mid.kicad_sch", &sheet("mf", &[bus(0, &[(H, "D[0..1]")]), inner("l", "L", "leaf.kicad_sch", &[("Q[0..1]", 0)])])),
        ("sub/leaf.kicad_sch", &sheet("lf", &[r#"(hierarchical_label "Q[0..1]" (at 0 0 0) (uuid "q"))"#.into()])),
        ("r2.kicad_sch", &sheet("r2", &[wire(0, &[(L, "R2CLK")]), inner("c", "C", "r2c.kicad_sch", &[("CLK", 0)])])),
        ("r2c.kicad_sch", &sheet("cf", &[wire(0, &[(H, "CLK")])])),
    ]);
    let leaf = files.copy_with(Some("/r/m/l"), None, &[("DATA", &["A[0..1]"])]);
    assert_eq!((leaf.path.as_str(), leaf.net("Q0"), leaf.net("Q1")), ("/Root/M/L/", "/Root/A0", "/Root/A1"));
    let second = files.copy("/r2");
    assert_eq!((second.path.as_str(), second.item("w0")), ("/R2/", "/R2/R2CLK"));
    let below = files.copy("/r2/c");
    assert_eq!((below.path.as_str(), below.item("w0")), ("/R2/C/", "/R2/R2CLK"));
}

/// The root's bus into M, which has the bus `on_m` with a pin to C, and wires with the `taps`.
fn three(root: &[(&str, &str)], pin: &str, on_m: &[(&str, &str)], more: &str, taps: &[(&str, &str)]) -> Files {
    let taps: String = taps.iter().enumerate().map(|(i, t)| wire(100 + i * 10, &[*t])).collect();
    let pins: &[(&str, usize)] = if pin.is_empty() { &[] } else { &[(pin, 0)] };
    let top = sheet("r", &[if root.is_empty() { String::new() } else { bus(0, root) }, inner("m", "M", "mid.kicad_sch", pins)]);
    let mid = sheet("mf", &[bus(0, on_m), more.into(), taps, inner("c", "C", "child.kicad_sch", &[("D[0..2]", 0)])]);
    let child = sheet("cf", &[r#"(hierarchical_label "D[0..2]" (at 0 0 0) (uuid "d"))"#.into()]);
    project(&[("top.kicad_sch", &top), ("mid.kicad_sch", &mid), ("child.kicad_sch", &child)])
}

#[test]
fn a_bus_is_named_on_the_sheet_above_whatever_else_is_on_it() {
    for local in ["X[0..1]", "{OLD0 OLD1}", "{DATA}"] {
        let files = three(&[(L, "Q[4..5]")], "D[0..1]", &[(H, "D[0..1]"), (L, local)], "", &[]);
        let on = files.copy_with(Some("/r/m/c"), None, &[("DATA", &["OLD0", "OLD1"])]);
        assert_eq!([on.net("D0"), on.net("D1")], ["/Q4", "/Q5"], "{local}");
    }
    // Members are found by their place, or in two groups by their names. The rest keep those of their sheet.
    type Taps<'a> = &'a [(&'a str, &'a str)];
    let cases: &[(&str, &str, &str, Taps, [&str; 2])] = &[
        ("{D0 D1}", "{CLK D0}", "X[0..1]", &[("X0", "/D0"), ("X1", "/D1"), ("D0", "/D0"), ("CLK", "/M/CLK")], ["/D0", "/D1"]),
        ("{B C}", "{A B C}", "X[0..2]", &[("X0", "/B"), ("X1", "/C"), ("X2", "/M/X2"), ("B", "/B"), ("C", "/C"), ("A", "/M/A")], ["/B", "/C"]),
        ("{C B}", "{B C}", "X[0..1]", &[("X0", "/C"), ("X1", "/B"), ("B", "/B"), ("C", "/C")], ["/C", "/B"]),
    ];
    for (root, pin, local, taps, below) in cases {
        let labels: Vec<(&str, &str)> = taps.iter().map(|t| (L, t.0)).collect();
        let files = three(&[(L, root)], pin, &[(H, pin), (L, local)], "", &labels);
        let on = files.copy("/r/m");
        for (i, (tap, want)) in taps.iter().enumerate() {
            assert_eq!(on.item(&format!("w{}", 100 + i * 10)), *want, "{root} {tap}");
        }
        let on = files.copy("/r/m/c");
        assert_eq!([on.net("D0"), on.net("D1")], *below, "{root}");
    }
}

#[test]
fn global_names_go_first_on_every_sheet() {
    let two = |on: &Copy| [on.net("D0").to_owned(), on.net("D1").to_owned()];
    let files = three(&[(G, "G[0..1]")], "D[0..1]", &[(H, "D[0..1]")], "", &[]);
    assert_eq!(two(&files.copy("/r/m/c")), ["G0", "G1"]);
    let files = three(&[(L, "Q[4..5]")], "D[0..1]", &[(H, "D[0..1]"), (G, "G[0..1]")], "", &[]);
    assert_eq!(two(&files.copy("/r/m/c")), ["G0", "G1"]);
    assert_eq!(files.copy_with(None, None, &[]).buses, [["G0", "G1"]]);
    // A net's own global label goes before one of a bus, a local label does not.
    for (kind, want) in [(G, "D0"), (L, "G0")] {
        let files = three(&[(L, "Q[4..5]")], "D[0..1]", &[(H, "D[0..1]"), (G, "G[0..1]")], "", &[(L, "G0"), (kind, "D0")]);
        let on = files.copy("/r/m");
        assert_eq!([on.item("w100"), on.item("w110")], [want, want]);
        assert_eq!(two(&files.copy("/r/m/c")), [want, "G1"]);
    }
    // Another bus of the sheet has nothing to do with it.
    let files = three(&[(L, "Q[4..5]")], "D[0..1]", &[(H, "D[0..1]"), (L, "X[0..1]")], &bus(40, &[(L, "Z[0..1]")]), &[(L, "D0"), (L, "X0"), (L, "Z0")]);
    let on = files.copy("/r/m");
    assert_eq!(["w100", "w110", "w120"].map(|w| on.item(w)), ["/Q4", "/Q4", "/M/Z0"]);
    // Of two global buses the first in the alphabet, in whatever order they are drawn.
    for (name, want) in [("G", "G1"), ("Z", "X1")] {
        for swap in [false, true] {
            let other = format!("{name}[0..1]");
            let (one, two) = ([(G, other.as_str()), (L, "X[0..2]")], [(G, "X[0..1]")]);
            let mut buses = [bus(0, &one), bus(30, &two)];
            if swap { buses.reverse(); }
            let mid = sheet("mf", &[buses.concat(), wire(100, &[(G, "X0")]), wire(110, &[(L, "X1")]), inner("c", "C", "child.kicad_sch", &[("D[0..1]", 0)])]);
            let files = project(&[("top.kicad_sch", &sheet("r", &[inner("m", "M", "mid.kicad_sch", &[])])), ("mid.kicad_sch", &mid), ("child.kicad_sch", &sheet("cf", &[bus(0, &[(H, "D[0..1]")])]))]);
            let on = files.copy("/r/m");
            assert_eq!([on.item("w100"), on.item("w110")], ["X0", want], "{name} {swap}");
            assert_eq!(files.copy("/r/m/c").buses, [["X0", want]], "{name} {swap}");
        }
    }
    for labels in [[(G, "A[0..2]"), (G, "Z[0..1]"), (L, "X[0..2]")], [(G, "Z[0..1]"), (G, "A[0..2]"), (L, "X[0..2]")]] {
        let files = three(&[], "", &labels, "", &[(L, "X2")]);
        assert_eq!(files.copy("/r/m").item("w100"), "A2");
        let on = files.copy("/r/m/c");
        assert_eq!(["D0", "D1", "D2"].map(|d| on.net(d)), ["A0", "A1", "A2"]);
    }
    // Also a member of a global bus before one of a bus on the root.
    let files = project(&[("top.kicad_sch", &sheet("r", &[bus(0, &[(L, "Q[4..5]")]), bus(10, &[(G, "b[0..1]")]), wire(20, &[(L, "Q4"), (L, "b1")])]))]);
    let tree = parse(&fs::read_to_string(files.0.path().join("top.kicad_sch")).unwrap()).unwrap();
    let wired = SheetConnectivity::with_netlist(PathBuf::new(), String::new(), &tree, None).unwrap();
    let copy = SheetCopy::new("/".into(), 0, std::sync::Arc::new(tree), wired);
    assert_eq!(net_names::names(&HashMap::from([("/".to_owned(), copy)]), &HashMap::new(), &HashSet::new())["/"].nets["Q4"], "b1");
    // A net goes by the name that it gets on another sheet, also above and beside that one.
    let top = sheet("r", &[bus(0, &[(L, "Q[0..1]")]), inner("s", "Sib", "sib.kicad_sch", &[("F[0..1]", 0)]), inner("m", "Mid", "mid.kicad_sch", &[("D[0..1]", 0)])]);
    let files = project(&[("top.kicad_sch", &top), ("sib.kicad_sch", &sheet("sf", &[bus(0, &[(H, "F[0..1]")])])),
        ("mid.kicad_sch", &sheet("mf", &[bus(0, &[(H, "D[0..1]")]), wire(20, &[(L, "D0"), (G, "A")])]))]);
    assert_eq!(files.copy_with(None, None, &[]).buses, [["A", "/Q1"]]);
    assert_eq!(files.copy("/r/s").buses, [["A", "/Q1"]]);
}

#[test]
fn a_global_label_goes_before_a_power_symbol_and_that_before_a_bus() {
    for (global, want) in [("", "A0"), ("Z0", "Z0")] {
        let label = if global.is_empty() { String::new() } else { wire(130, &[(G, global)]) };
        let on = alone(&sheet("m", &[r##"(lib_symbols (symbol "power:A0" (power)))
            (symbol (lib_id "power:A0") (at 5 110 0) (uuid "p") (property "Reference" "#PWR01") (property "Value" "A0"))"##.into(),
            bus(0, &[(G, "G[0..1]"), (L, "A[0..1]"), (L, "Z[0..1]")]), wire(110, &[(L, "A0")]), wire(120, &[(L, "G0")]), label]));
        assert_eq!([on.item("w110"), on.item("w120"), on.net("G0"), on.net("A0"), on.net("Z0")], [want; 5]);
    }
    assert_eq!(alone(&sheet("m", &[wire(0, &[(H, "CLK_IN"), (G, "CLK_IN")])])).item("w0"), "CLK_IN");
    assert_eq!(alone(&sheet("m", &[bus(0, &[(G, "G[0..1]"), (L, "X[0..2]")])])).buses, [["G0", "G1", "/M/X2"]]);
    let on = alone(&sheet("m", &[bus(0, &[(G, "A[0..1]"), (G, "AA[0..1]")])]));
    assert_eq!(["AA0", "A0", "AA1", "A1"].map(|n| on.net(n)), ["AA0", "AA0", "AA1", "AA1"]);
}

/// As KiCad 17.4 has them in its netlist with a part on each wire.
#[test]
fn a_slash_in_a_name_is_none_between_sheets() {
    let root = sheet("r", &[r#"(bus_alias "AL/1" (members "S/A" "SB"))"#.into(), bus(0, &[(L, "A/B[0..1]")]), wire(10, &[(L, "/PC")]), wire(20, &[(L, "{slash}PC")]), wire(30, &[(G, "G/H")]), wire(50, &[]),
        bus(60, &[(L, "{AL/1}"), (L, "M[0..1]")]), wire(70, &[(L, "M0")]), wire(80, &[(L, "S/A")]), inner("c", "S/1", "c.kicad_sch", &[("I/O[0..1]", 0), ("C/K", 50)])]);
    let child = sheet("cf", &[bus(0, &[(H, "I/O[0..1]")]), wire(50, &[(H, "C/K")]), wire(60, &[(L, "I/O1")]), wire(70, &[(L, "N/M")])]);
    let files = project(&[("top.kicad_sch", &root), ("c.kicad_sch", &child)]);
    let aliases: &[(&str, &[&str])] = &[("AL/1", &["S/A", "SB"])];
    let on = files.copy_with(None, None, aliases);
    assert_eq!(["w10", "w20", "w30", "w50"].map(|w| on.item(w)), ["/{slash}PC", "/{slash}PC", "G{slash}H", "/S{slash}1/C{slash}K"]);
    assert_eq!([on.item("w70"), on.item("w80")], ["/M0"; 2]);
    let on = files.copy_with(Some("/r/c"), None, aliases);
    assert_eq!((on.path.as_str(), on.item("w50"), on.item("w60"), on.item("w70")), ("/S{slash}1/", "/S{slash}1/C{slash}K", "/A{slash}B1", "/S{slash}1/N{slash}M"));
}

/// Two nets that come to one name, as KiCad 17.4 has them in its netlist: the second one gets a number.
#[test]
fn nets_with_the_same_name_stay_apart() {
    let on = alone(&sheet("m", &[bus(0, &[(G, "B1[0..1]")]), bus(10, &[(L, "X[0..1]"), (G, "B[10..11]")]), wire(100, &[(L, "B10")]), wire(110, &[(L, "X0")])]));
    assert_eq!([on.item("w100"), on.item("w110")], ["B10"; 2]);
    let above = |a: &str| sheet("r", &[inner("a", "S", "c.kicad_sch", &[]), inner("b", a, "c.kicad_sch", &[])]);
    let files = project(&[("top.kicad_sch", &above("S")), ("c.kicad_sch", &sheet("cf", &[wire(0, &[(L, "N")]), wire(10, &[(L, "N_1")]), bus(20, &[(L, "P{A B}")]), wire(30, &[(L, "P.A")])]))]);
    let [first, second] = ["/r/a", "/r/b"].map(|h| files.copy(h));
    // Two sheets with one name. A number that is taken is passed over.
    let of = |on: &Copy| ["w0", "w10", "w30"].map(|w| on.item(w).to_owned());
    assert_eq!(of(&first), ["/S/N", "/S/N_1", "/S/P.A"]);
    assert_eq!(of(&second), ["/S/N_2", "/S/N_1_1", "/S/P_1.A"]);
}

/// The names are from netlists of KiCad 17.4 for these sheets with a part on each tap.
#[test]
fn bus_taps_have_the_names_that_kicad_gives_them() {
    type Labels<'a> = &'a [&'a [(&'a str, &'a str)]];
    let cases: &[(Labels, Labels, &[&str])] = &[
        // A tap with a global label of another name.
        (&[&[(G, "A[0..1]"), (L, "Z[0..1]")]], &[&[(L, "A0"), (G, "Q")], &[(L, "Z0")], &[(L, "Z1")]], &["Q", "Q", "A1"]),
        // Buses that have only local labels, by names that they share with others.
        (&[&[(G, "A[0..1]"), (L, "Z[0..1]")], &[(L, "Z[0..1]"), (L, "G[0..1]")]], &[&[(L, "G0")], &[(L, "G1")]], &["A0", "A1"]),
        (&[&[(L, "A[0..1]"), (L, "X[0..1]")]], &[&[(G, "X0")], &[(L, "A0")], &[(L, "X1")]], &["X0", "X0", "/M/A1"]),
        // Two buses with the same local label are one, which goes by the first global label.
        (&[&[(G, "B[0..1]"), (L, "X[0..1]")], &[(G, "B1[0..1]"), (L, "X[0..1]")]], &[&[(L, "X0")], &[(L, "B0")]], &["B10", "B10"]),
        // Others only share nets, which go by their own names.
        (&[&[(G, "B1[0..1]"), (L, "X[0..1]")], &[(G, "B[0..1]"), (L, "X[0..2]")]], &[&[(L, "X0")], &[(L, "B10")]], &["B0", "B0"]),
        (&[&[(G, "AA[0..1]"), (L, "X[0..1]")], &[(G, "A[0..1]"), (L, "{X0 X1}")]], &[&[(L, "X1")], &[(L, "AA1")]], &["A1", "A1"]),
    ];
    for (at, (buses, taps, want)) in cases.iter().enumerate() {
        let buses: String = buses.iter().enumerate().map(|(i, b)| bus(i * 10, b)).collect();
        let wires: String = taps.iter().enumerate().map(|(i, t)| wire(100 + i * 10, t)).collect();
        let on = alone(&sheet("m", &[buses, wires]));
        let got: Vec<&str> = (0..taps.len()).map(|i| on.item(&format!("w{}", 100 + i * 10))).collect();
        assert_eq!(got, *want, "case {at}");
    }
}

/// The name of a copy when the sheets cannot be read, as the netlist has it.
#[test]
fn the_netlist_names_a_copy() {
    let list = parse(r#"(export (design (sheet (name "/") (tstamps "/")) (sheet (name "/S1/") (tstamps "/s1/")))
        (components (comp (ref "R1") (sheetpath (names "/P/") (tstamps "/aa/")))))"#).unwrap();
    assert_eq!(["/root", "/root/s1", "/root/aa", "/root/no"].map(|h| name_of_copy(&list, h)), [Some("/"), Some("/S1/"), Some("/P/"), None].map(|n| n.map(str::to_owned)));
}
