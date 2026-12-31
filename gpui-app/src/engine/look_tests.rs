use super::{Class, Look, Looks, css, cut, legible, marks, pattern};
use crate::{editors::sexpr::parse, engine::Document};
use std::path::PathBuf;

#[test]
fn colours_are_read_and_none_is_none() {
    assert_eq!(css("rgb(255, 200, 0)"), Some(0xffc800ff));
    assert_eq!(css("rgba(0, 0, 0, 0.000)"), None);
    assert_eq!(css("red"), None);
    let look = |s: &str| Look::read(&parse(s).unwrap());
    let line = look(r#"(polyline (stroke (width 0.5) (type dash) (color 255 200 0 1)))"#);
    assert_eq!((line.color, line.width, line.style), (Some(0xffc800ff), Some(0.5), Some(1)));
    assert_eq!(look("(wire (stroke (width 0) (type default) (color 0 0 0 0)))"), Look::default());
    assert_eq!(look("(junction (diameter 0) (color 255 200 0 1))").color, Some(0xffc800ff));
}

#[test]
fn a_dark_colour_is_lightened_and_a_light_one_is_kept() {
    assert_eq!(legible(0xffc800), 0xffc800);
    let c = legible(0x333333);
    assert!(c > 0x333333 && c >> 16 == c & 0xff, "{c:06x}");
}

#[test]
fn a_dashed_line_keeps_its_marks_round_a_corner() {
    let m = marks(1, 1., 12., 3.);
    assert_eq!(m, [11., 4.]);
    let parts = cut(&[[0., 0.], [10., 0.], [10., 20.]], &m);
    assert_eq!(parts, [[[0., 0.], [10., 0.]], [[10., 0.], [10., 1.]], [[10., 5.], [10., 16.]]]);
    assert_eq!(cut(&[[0., 0.], [0., 0.]], &m), Vec::<[[f64; 2]; 2]>::new());
}

#[test]
fn a_net_has_what_the_first_of_its_classes_says() {
    let class = |color, wire| Class { color, wire, ..Class::default() };
    let looks = Looks {
        classes: vec![("A".into(), class(None, Some(0.5))), ("B".into(), class(Some(1), Some(1.))), ("Default".into(), class(Some(2), Some(0.1)))],
        patterns: vec![("B".into(), pattern("*/V?").unwrap()), ("B".into(), pattern("CK[0-9]+").unwrap())],
        assigned: [("/P/V1".to_owned(), vec!["A".to_owned()])].into(),
        ..Looks::default()
    };
    assert_eq!(looks.class_of("/P/V1"), class(Some(1), Some(0.5)));
    assert_eq!(looks.class_of("CK12"), class(Some(1), Some(1.)));
    assert_eq!(looks.class_of("CK"), class(Some(2), Some(0.1)));
    assert!(pattern("Net-(U1").unwrap().is_match("Net-(U1"));
}

/// Every net of a netlist by KiCad is in the classes that it says.
#[test]
#[ignore = "requires KICAD_TEST_NETLIST and KICAD_TEST_PROJECT"]
fn classes_are_kicads() {
    let read = |key: &str| std::fs::read(std::env::var_os(key).unwrap()).unwrap();
    let netlist = parse(&String::from_utf8(read("KICAD_TEST_NETLIST")).unwrap()).unwrap();
    let mut looks = Looks::default();
    looks.read_project(&serde_json::from_slice(&read("KICAD_TEST_PROJECT")).unwrap());
    let (mut same, mut others) = (0, vec![]);
    for net in netlist.get("nets").unwrap().all("net") {
        let [name, class] = ["name", "class"].map(|k| net.get(k).unwrap().arg(0));
        let ours = looks.classes_of(&name).map(|c| c.0.as_str()).collect::<Vec<_>>().join(",");
        // KiCad leaves `Default` out where it has nothing to add.
        if ours == class || ours == format!("{class},Default") { same += 1 } else { others.push(format!("{name}: {class} / {ours}")) }
    }
    println!("note: {same} nets as KiCad has them");
    assert!(others.is_empty(), "{others:#?}");
}

/// The class labels on all sheets of a project together put every net in the classes that KiCad's netlist has.
#[test]
#[ignore = "requires KICAD_TEST_NETLIST, KICAD_TEST_PROJECT and the real Blood library"]
fn class_labels_reach_kicads_nets() {
    use crate::engine::Session;
    use std::collections::{BTreeMap, BTreeSet};
    let path = |key: &str| PathBuf::from(std::env::var_os(key).unwrap());
    let project = path("KICAD_TEST_PROJECT");
    let netlist = parse(&std::fs::read_to_string(path("KICAD_TEST_NETLIST")).unwrap()).unwrap();
    let name = project.file_stem().unwrap().to_str().unwrap();
    let root = parse(&std::fs::read_to_string(project.with_extension("kicad_sch")).unwrap()).unwrap().get("uuid").unwrap().arg(0);
    let mut ours = BTreeMap::<String, BTreeSet<String>>::new();
    for sheet in netlist.get("design").unwrap().all("sheet") {
        let file = project.with_file_name(sheet.at(&["title_block", "source"]).unwrap().arg(0));
        let mut doc = super::super::open_doc(&file).unwrap();
        let here = format!("/{root}{}", sheet.get("tstamps").unwrap().arg(0));
        doc.show_copy(name, here.trim_end_matches('/')).unwrap();
        for (net, class) in doc.sheet_nets().unwrap().flags.clone() {
            ours.entry(net).or_default().insert(class);
        }
    }
    let mut theirs = BTreeMap::<String, BTreeSet<String>>::new();
    for net in netlist.get("nets").unwrap().all("net") {
        let [net, classes] = ["name", "class"].map(|k| net.get(k).unwrap().arg(0));
        let classes: BTreeSet<_> = classes.split(',').filter(|c| *c != "Default").map(str::to_owned).collect();
        theirs.insert(net, classes);
    }
    let classed = theirs.values().filter(|c| !c.is_empty()).count();
    let missed: Vec<_> = theirs.iter().filter(|(net, c)| !c.is_empty() && ours.get(*net) != Some(c)).map(|(n, c)| format!("{n}: {c:?}, ours {:?}", ours.get(n))).collect();
    // A bus may name nets that nothing is on, which KiCad does not list.
    let extra: Vec<_> = ours.iter().filter(|(net, _)| theirs.get(*net).is_some_and(|c| c.is_empty())).collect();
    println!("note: {} of {classed} nets", classed - missed.len());
    assert!(missed.is_empty() && extra.is_empty(), "missed {missed:#?}\nextra {extra:#?}");
}

/// What a real sheet looks like, and how long that takes.
#[test]
#[ignore = "requires KICAD_TEST_SHEET and the real Blood library"]
fn a_sheet_has_its_colours() {
    let sheet = PathBuf::from(std::env::var_os("KICAD_TEST_SHEET").unwrap());
    let now = std::time::Instant::now();
    let mut doc = Document::open(&sheet).unwrap();
    println!("note: opened in {:?}", now.elapsed());
    // One copy of a sheet that is used more than once: `project /root/sheet`.
    if let Some((project, path)) = std::env::var("KICAD_TEST_COPY").unwrap_or_default().split_once(' ') {
        doc.show_copy(project, path).unwrap();
    }
    let now = std::time::Instant::now();
    let changed = doc.show_classes().unwrap();
    println!("note: classes {changed} in {:?}", now.elapsed());
    assert!(!doc.show_classes().unwrap());
    // Every line with its colour, to be laid beside KiCad's plot.
    if std::env::var_os("KICAD_TEST_LINES").is_some() {
        for item in doc.scene().unwrap().items() {
            if let crate::canvas::Shape::Line([a, b], [c, d], w) = item.shape {
                println!("LINE {a:.4} {b:.4} {c:.4} {d:.4} {w:.4} {:06x} {}", item.color >> 8, doc.kind(item.id).unwrap().0);
            }
            if let crate::canvas::Shape::Strokes(.., words) = &item.shape {
                let b = item.bounds();
                println!("TEXT {:.3} {:.3} {:06x} {} {words:?}", (b[0] + b[2]) / 2., (b[1] + b[3]) / 2., item.color >> 8, doc.kind(item.id).unwrap().0);
            }
        }
    }
    let mut all = std::collections::BTreeMap::<u32, usize>::new();
    for item in doc.scene().unwrap().items() {
        *all.entry(item.color).or_default() += 1;
    }
    println!("note: {}", all.iter().map(|(c, n)| format!("{c:08x} {n}")).collect::<Vec<_>>().join(", "));
}

#[test]
fn a_body_has_the_looks_of_its_unit_in_order() {
    let lib = parse(r#"(symbol "L:A_1" (symbol "A_1_0_1" (polyline (stroke (width 0) (type dot))) (text "" (at 0 0 0)) (text "T" (at 0 0 0) (effects (font (color 255 200 0 1)))))
        (symbol "A_1_1_1" (pin input line) (circle (stroke (type default) (color 0 255 0 1)) (fill (type outline))) (rectangle (stroke (type default)) (fill (type color) (color 255 255 0 1))))
        (symbol "A_1_2_1" (arc (stroke (type default)) (fill (type none)))))"#).unwrap();
    let one = super::body(&lib, 1, 1).unwrap();
    let [shapes, texts] = &*one;
    assert_eq!(shapes.iter().map(|l| (l.color, l.fill, l.under)).collect::<Vec<_>>(), [
        (None, None, false), (Some(0x00ff00ff), Some(0x00ff00ff), false), (None, Some(0xffff00ff), true)]);
    assert_eq!(shapes[0].style, Some(2));
    assert_eq!(texts.iter().map(|l| l.words).collect::<Vec<_>>(), [Some(0xffc800ff)]);
    let plain = parse(r#"(symbol "B" (symbol "B_1_1" (arc (stroke (width 1) (type solid)) (fill (type background)))))"#).unwrap();
    assert!(super::body(&plain, 1, 1).is_none());
}

/// The colour of the class `Default` is not used, its width and line style are, also where there is no net:
/// as in plots of the same sheet by KiCad.
#[test]
fn the_default_class_has_no_colour() {
    if !crate::engine::test_by_itself() { return }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let u = |n: u32| format!("77000000-0000-4000-8000-{n:012}");
    let small = "(effects (font (size 1.27 1.27)))";
    let wire = |n: u32, y: u32| format!(r#"(wire (pts (xy 25.4 {y}) (xy 76.2 {y})) (stroke (width 0) (type default)) (uuid "{}"))"#, u(n));
    let sheet = dir.join("top.kicad_sch");
    std::fs::write(&sheet, format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) {} {} {}
        (global_label "GLOB" (shape input) (at 25.4 20 180) {small} (uuid "{}")) (label "LOC1" (at 30.48 40 0) {small} (uuid "{}"))
        (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#, u(1), wire(2, 20), wire(3, 40), wire(4, 60), u(5), u(6))).unwrap();
    const PINK: &str = "rgb(255, 0, 255)";
    // For each wire: whether it is pink, how wide it is, and whether it is in pieces.
    let drawn = |default: serde_json::Value, other: &str| {
        let mut class = serde_json::json!({ "name": "Default", "wire_width": 6, "bus_width": 12, "line_style": 0, "schematic_color": "rgba(0, 0, 0, 0.000)", "priority": 2147483647 });
        class.as_object_mut().unwrap().extend(default.as_object().unwrap().clone());
        let settings = serde_json::json!({ "net_settings": {
            "classes": [class, { "name": "Other", "schematic_color": other, "priority": 0 }],
            "netclass_patterns": [{ "netclass": "Other", "pattern": "/LOC1" }],
        } });
        std::fs::write(sheet.with_extension("kicad_pro"), settings.to_string()).unwrap();
        let mut doc = Document::open(&sheet).unwrap();
        doc.show_classes().unwrap();
        let ids = [2, 3, 4].map(|n| doc.find(&u(n)).unwrap());
        let scene = doc.scene().unwrap();
        ids.map(|id| {
            let lines: Vec<_> = scene.items().iter().filter(|i| i.id == id).filter_map(|i| match i.shape {
                crate::canvas::Shape::Line(_, _, w) => Some((i.color >> 8 == 0xff00ff, (w / 0.0254).round() as u32)),
                _ => None,
            }).collect();
            assert!(lines.iter().all(|l| *l == lines[0]));
            (lines[0].0, lines[0].1, lines.len() > 1)
        })
    };
    let (plain, pink) = ((false, 6, false), (true, 6, false));
    let none = "rgba(0, 0, 0, 0.000)";
    assert_eq!(drawn(serde_json::json!({}), none), [plain; 3]);
    assert_eq!(drawn(serde_json::json!({}), PINK), [plain, pink, plain]);
    assert_eq!(drawn(serde_json::json!({ "wire_width": 40, "line_style": 1 }), none), [(false, 40, true); 3]);
    assert_eq!(drawn(serde_json::json!({ "schematic_color": PINK }), none), [plain; 3]);
    assert_eq!(drawn(serde_json::json!({ "schematic_color": "rgb(0, 255, 255)" }), PINK), [plain, pink, plain]);
}

/// How wide the dots on wires are, as in plots of the same sheet by KiCad.
#[test]
fn dots_are_as_wide_as_kicads() {
    if !crate::engine::test_by_itself() { return }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let u = |n: u32| format!("78000000-0000-4000-8000-{n:012}");
    let wire = |n: u32, [a, b, c, d]: [u32; 4]| format!(r#"(wire (pts (xy {a} {b}) (xy {c} {d})) (stroke (width 0) (type default)) (uuid "{}"))"#, u(n));
    // The last branch has no dot in the file. One is drawn, since the file is of an older version.
    let branches: String = [40, 60, 80, 100].iter().zip(10..).map(|(&x, n)| wire(n, [x, 40, x, 60])).collect();
    let dots: String = [(40, "0"), (60, "0.5"), (80, "2.5")].iter().zip(20..)
        .map(|((x, d), n)| format!(r#"(junction (at {x} 40) (diameter {d}) (color 0 0 0 0) (uuid "{}"))"#, u(n))).collect();
    let sheet = dir.join("top.kicad_sch");
    std::fs::write(&sheet, format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) {} {branches} {dots}
        (label "LOC1" (at 30 40 0) (effects (font (size 1.27 1.27))) (uuid "{}")) (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#,
        u(1), wire(2, [20, 40, 120, 40]), u(3))).unwrap();
    // In thousandths of a millimetre, from the left.
    let drawn = |default: u32, named: u32, choice: Option<u32>| {
        let mut settings = serde_json::json!({ "net_settings": {
            "classes": [{ "name": "Default", "wire_width": default, "priority": 2147483647 }, { "name": "Other", "wire_width": named, "priority": 0 }],
            "netclass_patterns": [{ "netclass": "Other", "pattern": "/LOC1" }],
        } });
        if let Some(choice) = choice {
            settings["schematic"]["drawing"]["junction_size_choice"] = choice.into();
        }
        std::fs::write(sheet.with_extension("kicad_pro"), settings.to_string()).unwrap();
        let mut doc = Document::open(&sheet).unwrap();
        doc.show_classes().unwrap();
        let mut dots: Vec<_> = doc.scene().unwrap().items().iter().filter_map(|i| match i.shape {
            crate::canvas::Shape::Circle(at, r, _) => Some((at[0].round() as u32, (r * 2000.).round() as u32)),
            _ => None,
        }).collect();
        dots.sort();
        assert_eq!(dots.iter().map(|d| d.0).collect::<Vec<_>>(), [40, 60, 80, 100]);
        dots.into_iter().map(|d| d.1).collect::<Vec<_>>()
    };
    assert_eq!(drawn(6, 6, None), [914, 500, 2500, 914]);
    // The size of a dot without one goes by `Default`, the least size by the class of the net.
    assert_eq!(drawn(6, 40, None), [1727, 1727, 2500, 1727]);
    assert_eq!(drawn(40, 6, None), [6096, 500, 2500, 6096]);
    for (choice, wide) in [(0, 0), (1, 1727), (2, 4064), (3, 6096), (4, 9144), (5, 12192)] {
        assert_eq!(drawn(40, 40, Some(choice)), [wide, 1727, 2500, wide], "choice {choice}");
    }
}

/// A sheet that two projects have is drawn as the one says that it is shown in, wherever it lies.
#[test]
fn a_shared_sheet_goes_by_the_project_it_is_shown_in() {
    if !crate::engine::test_by_itself() { return }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let project = |name: &str, wide: u32, choice: u32, color: &str| {
        let file = dir.join(name).with_extension("kicad_pro");
        std::fs::write(&file, serde_json::json!({
            "schematic": { "drawing": { "junction_size_choice": choice } },
            "net_settings": {
                "classes": [{ "name": "Default", "wire_width": wide, "priority": 2147483647 }, { "name": "Other", "schematic_color": color, "priority": 0 }],
                "netclass_patterns": [{ "netclass": "Other", "pattern": "*LOC1" }],
            },
        }).to_string()).unwrap();
        file
    };
    let a = project("a", 6, 3, "rgb(255, 0, 255)");
    let b = project("b", 40, 2, "rgb(0, 255, 255)");
    let u = |n: u32| format!("79000000-0000-4000-8000-{n:012}");
    let (in_a, in_b) = ((152, 914, 0xff00ff), (1016, 4064, 0x00ffff));
    for part in ["part.kicad_sch", "in/part.kicad_sch", "in/deep/part.kicad_sch"] {
        let sheet = dir.join(part);
        std::fs::create_dir_all(sheet.parent().unwrap()).unwrap();
        std::fs::write(&sheet, format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols)
            (wire (pts (xy 20 40) (xy 120 40)) (stroke (width 0) (type default)) (uuid "{}")) (junction (at 40 40) (diameter 0) (color 0 0 0 0) (uuid "{}"))
            (label "LOC1" (at 30 40 0) (effects (font (size 1.27 1.27))) (uuid "{}")) (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#,
            u(1), u(2), u(3), u(4))).unwrap();
        let mut doc = Document::open(&sheet).unwrap();
        let mut shown = |project: &PathBuf| {
            doc.show_place(crate::engine::Place { project_file: Some(project.clone()), ..Default::default() }).unwrap();
            doc.show_classes().unwrap();
            let [wire, dot] = [2, 3].map(|n| doc.find(&u(n)).unwrap());
            let scene = doc.scene().unwrap();
            let of = |id| scene.items().iter().find(|i| i.id == id).unwrap();
            let crate::canvas::Shape::Line(_, _, w) = of(wire).shape else { panic!() };
            let crate::canvas::Shape::Circle(_, r, _) = of(dot).shape else { panic!() };
            ((w * 1000.).round() as u32, (r * 2000.).round() as u32, of(wire).color >> 8)
        };
        assert_eq!(shown(&b), in_b, "{part}");
        assert_eq!(shown(&a), in_a, "{part}");
        assert_eq!(shown(&b), in_b, "{part}");
        // A schematic without a project does not go by one that is near.
        let (wide, dot, color) = shown(&dir.join("none.kicad_pro"));
        assert_eq!((wide, dot), (152, 914), "{part}");
        assert!(![in_a.2, in_b.2].contains(&color), "{part}: {color:x}");
    }
}

#[test]
fn a_dot_of_one_unit_stays_hidden() {
    let looks = Looks { classes: vec![("Default".into(), Class { wire: Some(1.016), ..Default::default() })], dot: Some(6.096), ..Default::default() };
    let wide = |own| (looks.dot(1, Some(own)) * 1e4).round();
    assert_eq!([0.000001, 0.0001, 0.0002, 0.5].map(wide), [60960., 1., 17272., 17272.]);
}
