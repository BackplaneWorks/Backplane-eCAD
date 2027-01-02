use super::*;
use crate::editors::sexpr::parse;
use crate::engine::{Document, Edit};
use core::prelude::v1::test;

const V10: i64 = 20260206;
const NOW: i64 = 20261031;

fn made(inside: &str, from: i64, to: i64) -> R<Sexpr> {
    let mut f = parse(&format!(r#"(footprint "X" (layer "F.Cu") (attr smd) {inside})"#)).unwrap();
    fit(&mut f, from, to).map(|()| f)
}
fn same(inside: &str, from: i64, to: i64) {
    assert_eq!(made(inside, from, to).unwrap().compact(), made(inside, to, to).unwrap().compact(), "{from} {to}");
}
fn bold(pen: &str) -> String {
    format!(r#"(fp_text user "A" (at 0 0) (layer "F.SilkS") (effects (font (size 1 1) (thickness {pen}) (bold yes))))"#)
}

#[test]
fn versions_are_found_in_either_wrapping() {
    let v = |t: &str| version_of(&parse(t).unwrap());
    assert_eq!(v(r#"(footprint "X" (version 20260206) (layer "F.Cu"))"#), V10);
    assert_eq!(v(r#"(kicad_footprint_lib (version 20261031) (generator "x") (footprint "X" (layer "F.Cu")))"#), NOW);
    assert_eq!(v(r#"(module "X" (layer F.Cu))"#), 0);
}

#[test]
fn bold_letters_stay_as_wide() {
    let pen = |t: Sexpr| t.at(&["fp_text", "effects", "font", "thickness"]).unwrap().num(0).unwrap();
    assert_eq!(pen(made(&bold("0.16"), V10, NOW).unwrap()), 0.1);
    assert_eq!(pen(made(&bold("0.1"), NOW, V10).unwrap()), 0.16);
    assert_eq!(pen(made(&bold("0.100036"), V10, NOW).unwrap()), 0.062523);
    assert_eq!(pen(made(&bold("0.3"), V10, NOW).unwrap()), 0.1875);
    // Not those that are not bold, have an outline font or no width of their own.
    for t in [bold("0.16").replace("(bold yes)", "(bold no)"), bold("0.16").replace("(size", r#"(face "Arial") (size"#), bold("0"), bold("0.16").replace("(thickness 0.16)", "")] {
        same(&t, V10, NOW);
        same(&t, NOW, V10);
    }
    same(&bold("0.16"), 20250228, V10);
    // Also in dimensions and boxes.
    let d = made(&format!("(dimension (type aligned) {})", bold("0.16").replace("fp_text user", "gr_text")), V10, NOW).unwrap();
    assert!(d.compact().contains("(thickness 0.1)"));
}

#[test]
fn a_nought_once_meant_as_the_board_has_it() {
    let t = r#"(clearance 0) (solder_mask_margin 0.1) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (solder_paste_margin 0) (solder_paste_margin_ratio -0.2))"#;
    let now = made(t, 20240108, NOW).unwrap();
    assert!(now.get("clearance").is_none() && now.get("solder_mask_margin").is_some());
    let pad = now.get("pad").unwrap();
    assert!(pad.get("solder_paste_margin").is_none() && pad.get("solder_paste_margin_ratio").is_some());
    same(t, 20240202, NOW);
    assert!(made(t, V10, 20240108).unwrap_err().contains("clearance or margin of 0"));
}

#[test]
fn what_older_boards_do_not_know() {
    for (t, to) in [
        (r#"(constraint (type fixed))"#, V10),
        (r#"(fp_ellipse (center 0 0) (layer "F.Cu"))"#, V10),
        (r#"(zone (layers "F.Cu") (fill yes (mode thieving)))"#, V10),
        (r#"(pad "1" non_component rect (at 0 0) (size 1 1) (layers "F.Cu"))"#, V10),
        (r#"(model (type extruded) (height 2))"#, V10),
        (r#"(fp_rect (start 0 0) (end 1 1) (radius 0.2) (layer "F.Cu"))"#, 20241229),
    ] {
        assert!(made(t, NOW, to).is_err_and(|e| e.contains("Upgrade File Format")), "{t}");
        same(t, NOW, NOW);
    }
    let t = r#"(height 3) (duplicate_pad_numbers_are_jumpers no) (custom_property "a" "b") (fp_rect (start 0 0) (end 1 1) (radius 0) (layer "F.Cu"))"#;
    let mut f = made(t, NOW, V10).unwrap();
    assert_eq!(["height", "custom_property", "duplicate_pad_numbers_are_jumpers"].map(|k| f.get(k).is_some()), [false, false, true]);
    f = made(t, NOW, 20241229).unwrap();
    assert!(f.get("duplicate_pad_numbers_are_jumpers").is_none() && f.at(&["fp_rect", "radius"]).is_none());
    let mut f = parse(r#"(footprint "X" (attr smd exclude_from_sim))"#).unwrap();
    fit(&mut f, NOW, V10).unwrap();
    assert_eq!(f.compact(), r#"(footprint "X" (attr smd))"#);
}

#[test]
fn words_of_old_files() {
    assert_eq!(new_bars("~RST~/A ~B C~~D"), "~{RST}/A ~{B} C~D");
    assert_eq!([new_bars("~"), new_bars("~{A}"), new_bars("~~{A}"), new_bars("(~A)")], ["~", "~{A}", "~~{A}", "(~{A})"]);
    let f = made(r#"(tags "net tie x") (property "ki_keywords" "a") (property "MPN" "b") (pad "1" smd rect) (pad "2" smd rect)"#, 20211014, NOW).unwrap();
    assert_eq!(f.get("net_tie_pad_groups").unwrap().arg(0), "1, 2");
    let own: Vec<&Sexpr> = f.all("property").collect();
    assert!(own.len() == 1 && own[0].arg(0) == "MPN" && own[0].flag("hide") && own[0].get("at").is_some());
    let f = made(r#"(fp_arc (start 0 0) (end 1 0) (angle 90) (layer "F.SilkS"))"#, 20210606, NOW).unwrap();
    assert_eq!(f.get("fp_arc").unwrap().xy("end"), Some([0., 1.]));
}

#[test]
fn pictures_stay_as_large() {
    use base64::Engine as _;
    let png = |metre: u32| {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x09pHYs".to_vec();
        [metre, metre].iter().for_each(|m| b.extend(m.to_be_bytes()));
        b.extend([1, 0, 0, 0, 0]);
        base64::engine::general_purpose::STANDARD.encode(b)
    };
    let scale = |metre, from, to| made(&format!(r#"(image (at 0 0) (scale 2) (data "{}"))"#, png(metre)), from, to).unwrap().at(&["image", "scale"]).unwrap().num(0).unwrap();
    assert!((scale(3780, V10, NOW) - 2. * 96. / 94.).abs() < 1e-6);
    assert!((scale(3780, NOW, V10) - 2. * 94. / 96.).abs() < 1e-6);
    assert_eq!(scale(11811, V10, NOW), 2.);
}

/// Placed on boards of both formats. `KICAD_TEST_OUT` gets the boards, to see what KiCad reads.
#[test]
#[ignore = "requires the real Blood library"]
fn footprints_of_other_formats_on_a_board() {
    let folder = std::env::var_os("KICAD_TEST_OUT").map_or_else(std::env::temp_dir, PathBuf::from).join("formats");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(folder.join("T.pretty")).unwrap();
    std::fs::write(folder.join("fp-lib-table"), r#"(fp_lib_table (version 7) (lib (name "T")(type "KiCad")(uri "${KIPRJMOD}/T.pretty")(options "")(descr "")))"#).unwrap();
    let inside = |pen: &str| format!(r#"(footprint "P" @ (layer "F.Cu") (attr smd) (fp_text user "Ab" (at 1 2) (layer "F.SilkS") (effects (font (size 1 1) (thickness {pen}) (bold yes)))) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu")) (zone (net "") (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000009") (hatch edge 0.5) (connect_pads (clearance 0)) (min_thickness 0.25) (keepout (tracks allowed) (vias allowed) (pads allowed) (copperpour not_allowed) (footprints allowed)) (polygon (pts (xy 2 2) (xy 4 2) (xy 4 3)))))"#);
    std::fs::write(folder.join("T.pretty/Old.kicad_mod"), inside("0.16").replace('@', "(version 20260206) (generator \"pcbnew\")")).unwrap();
    std::fs::write(folder.join("T.pretty/New.kicad_mod"), format!("(kicad_footprint_lib (version 20261031) (generator \"pcbnew\") (generator_version \"10.99\") {})", inside("0.1").replace('@', "(height 2)"))).unwrap();
    for (version, pen) in [(V10, 0.16), (NOW, 0.1)] {
        let file = folder.join(format!("on-{version}.kicad_pcb"));
        std::fs::write(&file, format!(r#"(kicad_pcb (version {version}) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user) (35 "F.Fab" user)) (setup (pad_to_mask_clearance 0)))"#)).unwrap();
        let mut doc = Document::open(&file).unwrap();
        for (i, name) in ["Old", "New"].into_iter().enumerate() {
            let id = doc.apply(&Edit::PlaceFootprint { lib_id: format!("T:{name}"), at: [10. + 20. * i as f64, 10.], angle: 30. }).unwrap();
            let id = doc.apply(&Edit::PlaceFootprint { lib_id: format!("T:{name}"), at: [10. + 20. * i as f64, 30.], angle: 30. }).map(|b| (id, b)).unwrap().1;
            doc.apply(&Edit::Flip { ids: id, center: [10. + 20. * i as f64, 30.], mirror: crate::editors::tools::Mirror::Horizontal }).unwrap();
        }
        let board = parse(&doc.text().unwrap()).unwrap();
        let pens: Vec<f64> = board.all("footprint").map(|f| f.at(&["fp_text", "effects", "font", "thickness"]).unwrap().num(0).unwrap()).collect();
        assert_eq!(pens, [pen; 4], "{version}");
        assert!(board.all("footprint").all(|f| f.get("height").is_some() == (version == NOW && f.arg(0) == "T:New")));
        // KiCad 10 knows no `transform`, and has the zones of footprints in board coordinates.
        assert!(board.all("footprint").all(|f| f.get("transform").is_some() == (version == NOW) && f.get("at").is_none() == (version == NOW)));
        let corner = board.get("footprint").unwrap().at(&["zone", "polygon", "pts", "xy"]).map(|p| [p.num(0).unwrap(), p.num(1).unwrap()]).unwrap();
        let (s, c) = 30f64.to_radians().sin_cos();
        let there = if version == NOW { [2., 2.] } else { [10. + 2. * c + 2. * s, 10. - 2. * s + 2. * c] };
        assert!((corner[0] - there[0]).hypot(corner[1] - there[1]) < 2e-6, "{corner:?}");
        // They are as in the library, until that changes.
        let ids: Vec<u64> = doc.footprint_shelf(&[], None).unwrap().parts.iter().map(|p| p.id).collect();
        let plan = |doc: &mut Document| doc.footprint_shelf(&ids, None).unwrap().plan(&|_| true, &Taking::usual(false));
        let (same, next) = (plan(&mut doc), folder.join("T.pretty/Old.kicad_mod"));
        assert!(ids.len() == 4 && same.lines.is_empty() && same.skipped.is_empty(), "{version} {:?} {:?}", same.lines, same.skipped);
        let words = std::fs::read_to_string(&next).unwrap();
        std::fs::write(&next, words.replace("(xy 4 3)", "(xy 4 3.5)")).unwrap();
        assert_eq!(plan(&mut doc).lines.len(), 2, "{version}");
        doc.apply(&Edit::RenewFootprints { ids: ids.clone(), to: None, how: Taking::usual(false) }).unwrap();
        assert!(plan(&mut doc).lines.is_empty());
        std::fs::write(&next, words).unwrap();
        doc.save().unwrap();
    }
}

#[test]
fn points_are_on_the_board_before_transforms() {
    let mut f = parse(r#"(footprint "X" (transform (translate 10 20) (rotate 90) (scale 1 1)) (point (at 2 3) (size 1) (layer "F.Cu")))"#).unwrap();
    let new = f.compact();
    clipboard::placed_as(&mut f, false).unwrap();
    assert_eq!((f.xy("at"), f.get("point").unwrap().xy("at")), (Some([10., 20.]), Some([13., 18.])));
    board_edits::shift(&mut f, [1., 1.]);
    assert_eq!(f.get("point").unwrap().xy("at"), Some([14., 19.]));
    board_edits::shift(&mut f, [-1., -1.]);
    // Turned about the footprint's place, and back.
    board_edits::set_footprint_angle(&mut f, 0.).unwrap();
    assert_eq!(f.get("point").unwrap().xy("at"), Some([12., 23.]));
    board_edits::set_footprint_angle(&mut f, 90.).unwrap();
    clipboard::placed_as(&mut f, true).unwrap();
    assert_eq!(f.compact(), new);
}

/// Boards as bp.18.0 left them. `KICAD_TEST_OUT` gets one, to see that KiCad 10 opens it.
#[test]
#[ignore = "requires the real Blood library"]
fn boards_with_places_of_a_newer_format_are_mended() {
    let folder = std::env::var_os("KICAD_TEST_OUT").map_or_else(std::env::temp_dir, PathBuf::from).join("mended");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("x.kicad_pcb");
    let board = |version: i64| format!(r#"(kicad_pcb (version {version}) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
        (footprint "A:B" (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000001") (transform (translate 10 20) (rotate 90) (scale 1 1)) (attr smd) (pad "1" smd rect (at 1 0 90) (size 1 2) (layers "F.Cu") (uuid "11111111-0000-4000-8000-000000000002"))))"#);
    std::fs::write(&file, board(NOW)).unwrap();
    assert!(!Document::open(&file).unwrap().dirty());
    // One with two places is left alone, in either order.
    let place = "(transform (translate 10 20) (rotate 90) (scale 1 1))";
    for two in [format!("(at 1 2) {place}"), format!("{place} (at 1 2)")] {
        std::fs::write(&file, board(V10).replace(place, &two)).unwrap();
        assert!(!Document::open(&file).is_ok_and(|mut d| d.dirty()), "{two}");
    }
    // One of an old library has its reference in a text.
    for (words, name) in [(r#""J7""#, "J7"), (r#"locked "J8""#, "J8"), (r#""locked""#, "locked")] {
        let old = format!(r#"(attr smd) (fp_text reference {words} (at 0 0) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15))))"#);
        std::fs::write(&file, board(V10).replace("(scale 1 1)", "(scale 2 2)").replace("(attr smd)", &old)).unwrap();
        let told = Document::open(&file).unwrap().take_notice().unwrap();
        assert!(told.contains(&format!("because of {name}:")), "{told}");
    }
    std::fs::write(&file, board(V10)).unwrap();
    let mut doc = Document::open(&file).unwrap();
    assert!(doc.dirty() && doc.take_notice().is_none());
    doc.undo().unwrap();
    assert!(!doc.dirty());
    doc.redo().unwrap();
    doc.save_changed().unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("transform") && text.contains("(at 10 20 90)"), "{text}");
    drop(doc);
    assert!(!Document::open(&file).unwrap().dirty());
}

#[test]
fn parts_to_look_at_are_named() {
    let names = |n: usize| (1..=n).rev().map(|i| format!("U{i}")).collect::<Vec<_>>();
    assert_eq!(to_look_at(vec![], vec![]), None);
    let told = to_look_at(names(10), vec![]).unwrap();
    assert!(told.contains("of U1, U2, U3, U4, U5, U6, U7, U8 and 2 more:") && !told.contains("KiCad 10"), "{told}");
    let told = to_look_at(vec![], names(2)).unwrap();
    assert!(told.contains("because of U1, U2:") && !told.contains("Check"), "{told}");
}

/// Boards as bp.18.0 left them, with parts moved after they were placed: their keepouts are somewhere, until they are
/// updated from the library. A scaled part is told about each time.
#[test]
#[ignore = "requires the real Blood library"]
fn keepouts_of_mended_parts_are_told_about_and_updated() {
    let folder = std::env::var_os("KICAD_TEST_OUT").map_or_else(std::env::temp_dir, PathBuf::from).join("keepouts");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(folder.join("T.pretty")).unwrap();
    std::fs::write(folder.join("fp-lib-table"), r#"(fp_lib_table (version 7) (lib (name "T")(type "KiCad")(uri "${KIPRJMOD}/T.pretty")(options "")(descr "")))"#).unwrap();
    std::fs::write(folder.join("T.pretty/K.kicad_mod"), r#"(footprint "K" (version 20260206) (generator "pcbnew") (layer "F.Cu") (attr smd) (property "Reference" "REF**" (at 0 -2 0) (layer "F.SilkS") (uuid "11111111-0000-4000-8000-000000000008") (effects (font (size 1 1) (thickness 0.15)))) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu")) (pad "2" smd rect (at 3 1) (size 1 1) (layers "F.Cu")) (zone (net "") (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000009") (hatch edge 0.5) (connect_pads (clearance 0)) (min_thickness 0.25) (keepout (tracks not_allowed) (vias not_allowed) (pads allowed) (copperpour not_allowed) (footprints allowed)) (polygon (pts (xy 2 2) (xy 4 2) (xy 4 3)))))"#).unwrap();
    let file = folder.join("x.kicad_pcb");
    std::fs::write(&file, format!(r#"(kicad_pcb (version {V10}) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user) (35 "F.Fab" user)) (setup (pad_to_mask_clearance 0)))"#)).unwrap();
    let mut doc = Document::open(&file).unwrap();
    assert_eq!(doc.take_notice(), None);
    for (at, angle, flip) in [([20., 20.], 180., false), ([40., 20.], 30., true), ([60., 20.], 0., false)] {
        let ids = doc.apply(&Edit::PlaceFootprint { lib_id: "T:K".into(), at, angle }).unwrap();
        if flip {
            doc.apply(&Edit::Flip { ids, center: at, mirror: crate::editors::tools::Mirror::Horizontal }).unwrap();
        }
    }
    let mut board = parse(&doc.text().unwrap()).unwrap();
    drop(doc);
    let areas = |board: &Sexpr| -> Vec<(String, Vec<f64>)> {
        let mut all: Vec<_> = board.all("footprint").map(|f| {
            let corners = f.at(&["zone", "polygon", "pts"]).unwrap().all("xy").flat_map(|p| [p.num(0).unwrap(), p.num(1).unwrap()]).collect();
            (f.get("uuid").unwrap().arg(0), corners)
        }).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    };
    let right = areas(&board);
    for (i, f) in board.items_mut().iter_mut().filter(|c| c.key() == "footprint").enumerate() {
        clipboard::placed_as(f, true).unwrap();
        board_edits::map_zones(f, &|[x, y]| [100. - x, 50. - y]);
        let name = f.items_mut().iter_mut().find(|p| p.key() == "property" && p.arg(0) == "Reference").unwrap();
        name.items_mut()[2] = crate::editors::sexpr::quote(&format!("U{}", i + 1));
        if i == 2 {
            f.get_mut("transform").unwrap().set(parse("(scale 2 2)").unwrap());
        }
    }
    std::fs::write(&file, board.to_file()).unwrap();
    let mut doc = Document::open(&file).unwrap();
    let told = doc.take_notice().unwrap();
    assert!(told.contains("points of U1, U2:") && told.contains("because of U3:"), "{told}");
    assert_eq!(doc.take_notice(), None);
    let off = |now: &[(String, Vec<f64>)]| -> Vec<bool> {
        now.iter().zip(&right).map(|(a, b)| a.0 != b.0 || a.1.iter().zip(&b.1).any(|(a, b)| (a - b).abs() > 2e-6)).collect()
    };
    assert_eq!(off(&areas(&parse(&doc.text().unwrap()).unwrap())), [true; 3]);
    let shelf = doc.footprint_shelf(&[], None).unwrap();
    let ids: Vec<u64> = shelf.parts.iter().filter(|p| p.reference() != "U3").map(|p| p.id).collect();
    assert_eq!(ids.len(), 2);
    doc.apply(&Edit::RenewFootprints { ids, to: None, how: Taking::usual(false) }).unwrap();
    let now = areas(&parse(&doc.text().unwrap()).unwrap());
    assert_eq!(off(&now).into_iter().filter(|off| *off).count(), 1, "{now:?} {right:?}");
    doc.save_changed().unwrap();
    drop(doc);
    let told = Document::open(&file).unwrap().take_notice().unwrap();
    assert!(told.contains("U3") && !told.contains("U1"), "{told}");
}

#[test]
fn points_stay_off_boards_that_cannot_have_them_and_that_is_told() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("T.pretty")).unwrap();
    let lib = dir.path().join("T.pretty/P.kicad_mod");
    let part = r#"(footprint "P" (version 20260206) (generator "pcbnew") (generator_version "10.0") (layer "F.Cu")
        (property "Reference" "REF**" (at 0 0 0) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000001") (effects (font (size 1 1) (thickness 0.15))))
        (fp_line (start 0 0) (end 1 0) (stroke (width 0.1) (type solid)) (layer "F.Fab") (uuid "00000000-0000-4000-8000-000000000002"))
        (point (at 1 1) (size 1.27) (layer "F.Fab") (uuid "00000000-0000-4000-8000-000000000003"))
        (group "g" (uuid "00000000-0000-4000-8000-000000000004") (members "00000000-0000-4000-8000-000000000002" "00000000-0000-4000-8000-000000000003"))
        (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "00000000-0000-4000-8000-000000000005")))"#;
    std::fs::write(dir.path().join("fp-lib-table"), r#"(fp_lib_table (version 7) (lib (name "T") (type "KiCad") (uri "${KIPRJMOD}/T.pretty") (options "") (descr "")))"#).unwrap();
    for (version, points) in [(20241229, 0), (20260206, 1)] {
        std::fs::write(&lib, part).unwrap();
        let file = dir.path().join(format!("{version}.kicad_pcb"));
        std::fs::write(&file, format!(r#"(kicad_pcb (version {version}) (generator "pcbnew") (generator_version "9.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (35 "F.Fab" user)) (setup (pad_to_mask_clearance 0)) (net 0 ""))"#)).unwrap();
        let mut doc = Document::open(&file).unwrap();
        doc.take_notice();
        doc.apply(&Edit::PlaceFootprint { lib_id: lib.to_str().unwrap().into(), at: [30., 30.], angle: 0. }).unwrap();
        assert_eq!(doc.take_notice().as_deref(), (points == 0).then_some(NO_POINTS));
        doc.save().unwrap();
        let board = parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let fp = board.get("footprint").unwrap();
        assert_eq!(fp.all("point").count(), points);
        assert_eq!(fp.get("group").unwrap().get("members").unwrap().items().len(), 2 + points);
        assert_eq!(board.get("version").unwrap().arg(0), version.to_string());
        let ids: Vec<u64> = doc.footprint_shelf(&[], None).unwrap().parts.iter().map(|p| p.id).collect();
        let renew = Edit::RenewFootprints { ids, to: None, how: Taking::usual(false) };
        // Without its points the part still is the library's.
        assert_eq!(doc.apply(&renew).unwrap_err(), "Up to date with the libraries");
        assert_eq!(doc.take_notice(), None);
        std::fs::write(&lib, part.replace("(end 1 0)", "(end 2 0)")).unwrap();
        doc.apply(&renew).unwrap();
        assert_eq!(doc.take_notice().as_deref(), (points == 0).then_some(NO_POINTS));
        doc.save_changed().unwrap();
        let board = parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(board.get("footprint").unwrap().all("point").count(), points);
    }
}
