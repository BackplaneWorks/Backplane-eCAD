use super::*;
use crate::engine::Document;
use std::path::PathBuf;

const LAYERS: &str = r#"(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user))"#;
/// Its nets are numbered, and the open board has GND under no number at all.
const THEIRS: &str = r#"(kicad_pcb (version 20241229) (generator "t") (general (thickness 0.8)) (paper "A4")
  (layers (0 "F.Cu" signal) (4 "In1.Cu" power "Ground") (6 "In2.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user) (39 "User.1" user "Glue"))
  (setup (pad_to_mask_clearance 0.02)) (net 0 "") (net 1 "NEW") (net 2 "GND")
  (footprint "R:R" (layer "F.Cu") (uuid "00000000-0000-4000-8000-000000000001") (at 50 50) (property "Reference" "R1" (at 0 -2 0) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000002")) (path "/00000000-0000-4000-8000-000000000099")
    (pad "1" smd rect (at -1 0) (size 1 1) (layers "F.Cu") (net 1 "NEW") (uuid "00000000-0000-4000-8000-000000000003")) (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net 2 "GND") (uuid "00000000-0000-4000-8000-000000000004")))
  (gr_line (start 45 45) (end 65 45) (stroke (width 0.1) (type solid)) (layer "User.1") (uuid "00000000-0000-4000-8000-000000000005"))
  (gr_line (start 40 55) (end 65 55) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts") (uuid "00000000-0000-4000-8000-000000000006"))
  (segment (start 49 53) (end 59 53) (width 0.3) (layer "In2.Cu") (net 1) (uuid "00000000-0000-4000-8000-000000000007"))
  (group "Pair" (uuid "00000000-0000-4000-8000-000000000008") (members "00000000-0000-4000-8000-000000000001" "00000000-0000-4000-8000-000000000006"))
  CONSTRAINT)"#;
const CONSTRAINT: &str = r#"(constraint (type parallel) (uuid "00000000-0000-4000-8000-000000000009") (members (member "00000000-0000-4000-8000-000000000005" whole) (member "00000000-0000-4000-8000-000000000006" whole)))"#;

fn theirs(constraint: bool) -> String {
    THEIRS.replace("CONSTRAINT", if constraint { CONSTRAINT } else { "" })
}
fn carried(constraint: bool) -> Appended {
    appended(&theirs(constraint), "theirs", &sexpr::parse(LAYERS).unwrap()).unwrap()
}

#[test]
fn all_of_a_board_hangs_on_its_leftmost_item() {
    let got = carried(true);
    assert_eq!(got.copper, (2, 4));
    let clip = Clip::parse(&got.clip).unwrap();
    assert!(clip.appended && clip.board);
    assert_eq!(copper(clip.layers.as_ref().unwrap()), ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"]);
    // The line at 40 is in a group, so it is the one at 45 that is held.
    let line = clip.items.iter().find(|n| n.get("layer").is_some_and(|l| l.arg(0) == "User.1")).unwrap();
    assert_eq!((line.xy("start"), line.xy("end")), (Some([0., 0.]), Some([20., 0.])));
    let outer = clip.items.last().unwrap();
    assert_eq!((outer.key(), &*outer.arg(0)), ("group", "theirs"));
    let members = outer.get("members").unwrap();
    let members: Vec<String> = (0..members.items().len() - 1).map(|i| members.arg(i)[35..].to_owned()).collect();
    // A constraint is in no group, and what is in one already stays there.
    assert_eq!(members, ["5", "7", "8"]);
}
#[test]
fn a_constraint_names_the_new_items() {
    let mut items = Clip::parse(&theirs(true)).unwrap().items;
    renew(&mut items);
    let id = |i: usize| items[i].get("uuid").unwrap().arg(0);
    let members: Vec<String> = items.last().unwrap().get("members").unwrap().all("member").map(|m| format!("{} {}", m.arg(0), m.arg(1))).collect();
    assert_eq!(members, [format!("{} whole", id(1)), format!("{} whole", id(2))]);
}
#[test]
fn other_files_are_refused() {
    let layers = sexpr::parse(LAYERS).unwrap();
    for (text, said) in [
        ("(kicad_sch (version 20250114))", "not a KiCad board"),
        ("(kicad_pcb (version 20241229) (layers (0 \"F.Cu\" signal)))", "nothing on"),
        ("(kicad_pcb (version 20241229", "nothing on"),
        ("(kicad_pcb (version 20171130) (layers (0 F.Cu signal)) (segment (start 0 0) (end 1 0) (width 1) (layer F.Cu) (net 0) (tstamp 5ABCD123)))", "before KiCad 6"),
    ] {
        let e = appended(text, "it", &layers).unwrap_err();
        assert!(e.contains(said), "{e}");
    }
}
#[test]
fn identities_are_the_same_in_capitals() {
    let line = "0000000a-0000-4000-8000-0000000000bc";
    let text = theirs(true).replacen("(uuid \"00000000-0000-4000-8000-000000000006\")", &format!("(uuid \"{}\")", line.to_uppercase()), 1)
        .replace("00000000-0000-4000-8000-000000000006", line);
    let got = appended(&text, "theirs", &sexpr::parse(LAYERS).unwrap()).unwrap();
    let mut items = Clip::parse(&got.clip).unwrap().items;
    assert_eq!(items.last().unwrap().get("members").unwrap().items().len(), 4);
    renew(&mut items);
    let id = items[2].get("uuid").unwrap().arg(0);
    let pair = items.iter().find(|n| n.key() == "group" && n.arg(0) == "Pair").unwrap().get("members").unwrap();
    assert_eq!((pair.items().len(), pair.arg(1)), (3, id.clone()));
    let bound = items.iter().find(|n| n.key() == "constraint").unwrap().get("members").unwrap();
    assert_eq!(bound.items()[2].arg(0), id);
}
/// They are fitted anew here, so that one that came along would be there twice.
#[test]
fn teardrops_stay_behind() {
    for own in ["", r#"(uuid "00000000-0000-4000-8000-000000000010") (name "$teardrop_padvia$")"#] {
        let drop = format!(r#"(zone (net "GND") (layer "F.Cu") {own} (hatch none 0.1) (attr (teardrop (type padvia))) (polygon (pts (xy 51 50) (xy 53 50) (xy 53 51))))"#);
        let got = appended(&theirs(false).replacen("(group ", &format!("{drop} (group "), 1), "theirs", &sexpr::parse(LAYERS).unwrap()).unwrap();
        assert_eq!(Clip::parse(&got.clip).unwrap().items.len(), Clip::parse(&carried(false).clip).unwrap().items.len());
        assert!(!got.clip.contains("teardrop"));
    }
}
#[test]
fn a_link_is_the_same_in_every_spelling() {
    let link = |path: &str| link_of(&sexpr::parse(&format!("(footprint \"R:R\" (path \"{path}\"))")).unwrap());
    let one = link("/abcdef00-0000-4000-8000-000000000001/5abcd123");
    for other in ["/ABCDEF00-0000-4000-8000-000000000001/5ABCD123", "//abcdef00-0000-4000-8000-000000000001/5abcd123/", "abcdef00-0000-4000-8000-000000000001/00000000-0000-0000-0000-00005abcd123"] {
        assert_eq!(link(other), one);
    }
    assert_ne!(link("/abcdef00-0000-4000-8000-000000000001"), one);
    // One without a part is linked to nothing.
    assert_eq!([link(""), link("/")], [None, None]);
}
/// A footprint turned by 90 degrees at (10, 20) with a keepout whose first corner is 1 to the right of it and 1 below on the board.
fn keepout(newer: bool) -> Sexpr {
    let (place, corner) = if newer { ("(transform (translate 10 20) (rotate 90) (scale 1 1))", "-1 1") } else { ("(at 10 20 90)", "11 21") };
    sexpr::parse(&format!("(footprint \"R:K\" (layer \"F.Cu\") {place} (zone (net 0) (hatch edge 0.5) (polygon (pts (xy {corner})))))")).unwrap()
}
fn corner(n: &Sexpr) -> XY {
    let p = n.at(&["zone", "polygon", "pts"]).and_then(|p| p.xy("xy")).unwrap();
    p.map(|v| (v * 1e6).round() / 1e6 + 0.)
}
#[test]
fn a_footprints_keepout_goes_with_it_in_both_formats() {
    for (newer, moved, flipped) in [(false, [101., 201.], [-1., 21.]), (true, [-1., 1.], [-1., -1.])] {
        let mut n = keepout(newer);
        board_edits::shift(&mut n, [90., 180.]);
        assert_eq!(corner(&n), moved);
        let mut n = keepout(newer);
        board_edits::flip_footprint(&mut n, 5., 2).unwrap();
        assert_eq!(corner(&n), flipped);
        let mut n = keepout(newer);
        placed_as(&mut n, !newer).unwrap();
        assert_eq!(corner(&n), corner(&keepout(!newer)));
    }
}
/// The engine's own ways to move a footprint take its keepout along too, on KICAD_TEST_BOARD, which has one named R:K.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn a_keepout_goes_with_its_footprint_in_the_engine() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let look = |doc: &mut Document| {
        let mut n = sexpr::parse(&doc.text().unwrap()).unwrap().all("footprint").find(|f| f.arg(0) == "R:K").unwrap().clone();
        placed_as(&mut n, false).unwrap();
        let ([x, y], [cx, cy]) = (n.xy("at").unwrap(), corner(&n));
        ([x, y], [cx - x, cy - y].map(|v| (v * 1e6).round() / 1e6 + 0.), doc.find(&n.get("uuid").unwrap().arg(0)).unwrap())
    };
    let (at, off, id) = look(&mut doc);
    assert_eq!(off, [1., 1.]);
    doc.apply(&Edit::Move { ids: vec![id], delta: [7., 3.] }).unwrap();
    let (moved, off, _) = look(&mut doc);
    assert_eq!((moved, off), ([at[0] + 7., at[1] + 3.], [1., 1.]));
    doc.apply(&Edit::Rotate { ids: vec![id], center: moved, degrees: 90. }).unwrap();
    assert_eq!(look(&mut doc).1, [1., -1.]);
    doc.undo().unwrap();
    doc.apply(&Edit::Drag { ids: vec![id], delta: [1., 0.] }).unwrap();
    assert_eq!(look(&mut doc).1, [1., 1.]);
    doc.apply(&Edit::Flip { ids: vec![id], center: moved, mirror: crate::editors::tools::Mirror::Horizontal }).unwrap();
    assert_eq!(look(&mut doc).1, [-1., 1.]);
}
fn copper(layers: &Sexpr) -> Vec<String> {
    layers.items().iter().skip(1).map(|l| l.arg(0)).filter(|l| l.ends_with(".Cu")).collect()
}

/// KICAD_TEST_BOARD is a board with two copper layers and a net GND; twice the same is appended to it.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn the_same_board_is_appended_twice() {
    let mut doc = Document::open(&PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap())).unwrap();
    let before = doc.text().unwrap();
    let root = |doc: &mut Document| sexpr::parse(&doc.text().unwrap()).unwrap();
    let was = root(&mut doc);
    let mut texts = vec![before.clone()];
    for x in [200., 300.] {
        // The second one names the same part in another way.
        let text = if x > 200. { theirs(false).replace("/00000000-0000-4000-8000-000000000099", "//00000000-0000-4000-8000-000000000099/") } else { theirs(false) };
        let got = appended(&text, "theirs", &doc.section("layers").unwrap()).unwrap();
        doc.apply(&Edit::Paste { text: got.clip, from: [0.; 2], to: [x, 100.], numbers: None }).unwrap();
        texts.push(doc.text().unwrap());
    }
    let now = root(&mut doc);
    assert_eq!(copper(now.get("layers").unwrap()), ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"]);
    assert_eq!(doc.layers().unwrap().iter().filter(|l| l.copper).count(), 4);
    for own in ["paper", "title_block"] {
        assert_eq!(now.get(own), was.get(own));
    }
    assert_eq!(now.get("setup").unwrap().get("pad_to_mask_clearance"), was.get("setup").unwrap().get("pad_to_mask_clearance"));
    let new: Vec<&Sexpr> = now.all("footprint").filter(|f| f.arg(0) == "R:R" && f.get("pad").is_some_and(|p| p.get("net").is_some_and(|n| n.arg(0) == "NEW"))).collect();
    assert_eq!(new.len(), 2);
    assert!(new.iter().all(|f| arrange::reference(f).as_deref() == Some("R1")));
    // Only one of them can be the part of the schematic.
    assert_eq!(new.iter().filter(|f| f.get("path").is_some()).count(), 1);
    // Every name is there once, and each group has its own members.
    let ids: Vec<String> = now.items().iter().skip(1).filter_map(identity).map(|u| u.arg(0)).collect();
    assert_eq!(ids.len(), ids.iter().collect::<HashSet<_>>().len());
    let pads: Vec<String> = now.all("footprint").flat_map(|f| f.all("pad")).filter_map(identity).map(|u| u.arg(0)).collect();
    assert_eq!(pads.len(), pads.iter().collect::<HashSet<_>>().len());
    let mut inside = HashSet::new();
    for g in now.all("group") {
        let m = g.get("members").unwrap();
        for i in 0..m.items().len() - 1 {
            assert!(ids.contains(&m.arg(i)) && inside.insert(m.arg(i)));
        }
    }
    assert_eq!(now.all("group").filter(|g| g.arg(0) == "theirs").count(), 2);
    if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
        std::fs::write(out, &texts[2]).unwrap();
    }
    // One step each, there and back.
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == texts[1]);
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == before);
    assert_eq!(doc.layers().unwrap().iter().filter(|l| l.copper).count(), 2);
    doc.redo().unwrap();
    doc.redo().unwrap();
    assert!(doc.text().unwrap() == texts[2]);
}

#[test]
fn omitted_sections_and_layer_changes_are_reported_before_commit() {
    let own = sexpr::parse(r#"(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user "Mine") (25 "Edge.Cuts" user))"#).unwrap();
    // Uses KiCad 17.4's actual `(variants (variant ...))` and `(embedded_fonts yes)` forms,
    // plus legacy `(net_class ...)` and an unknown root entry.
    let rich = r#"(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.99")
      (general (thickness 1.6) (legacy_teardrops no)) (paper "A4")
      (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user "Theirs") (25 "Edge.Cuts" user) (39 "User.1" user "Mine") (41 "User.2" user "Notes"))
      (setup (pad_to_mask_clearance 0)) (net 0 "")
      (property "SUB" "PSU")
      (embedded_files (file (name "note.txt") (type other) (data "abc")))
      (embedded_fonts yes)
      (variants (variant (name "ALT") (description "Alternate build")))
      (net_chains (net_chain (name "CHAIN1")))
      (net_class "Default" "legacy")
      (custom_future_section 1)
      (gr_line (start 0 0) (end 10 0) (stroke (width 0.1) (type solid)) (layer "User.1") (uuid "00000000-0000-4000-8000-000000000005")))"#;
    let got = appended(rich, "rich", &own).unwrap();
    assert_eq!(got.layers_added, ["User.1", "User.2"]);
    // F.SilkS had a different alias than open board; User.1's alias "Mine" collided with F.SilkS's alias and was dropped.
    assert_eq!(got.layers_renamed, [("F.SilkS".to_owned(), "Theirs".to_owned()), ("User.1".to_owned(), "Mine".to_owned())]);
    assert!(!got.has_project);
    assert_eq!(got.missing_text_vars, ["SUB"]);
    assert!(got.text_vars_kept.is_empty());
    assert!(got.files_kept.is_empty());
    assert_eq!(
        got.omitted,
        ["legacy net classes", "custom_future_section"]
    );
    let parsed = Clip::parse(&got.clip).unwrap();
    assert!(parsed.embedded_fonts);
    assert_eq!(parsed.embedded_files.len(), 1);
    assert_eq!(parsed.embedded_files[0].get("name").unwrap().arg(0), "note.txt");
    assert_eq!(parsed.net_chains.len(), 1);
    assert_eq!(parsed.variants.len(), 1);

    // With a project and existing embedded files: missing vars, colliding vars (different value),
    // and colliding embedded files (different content) are all reported before commit.
    let proj_vars: HashMap<String, String> = [("REV".into(), "A".into())].into();
    let own_files = sexpr::parse(r#"(embedded_files (file (name "note.txt") (type other) (data |OLD|) (checksum "000")))"#).unwrap();
    let rich_with_rev = rich.replace(r#"(property "SUB" "PSU")"#, r#"(property "REV" "B") (property "SUB" "PSU")"#);
    let got_with_proj = appended_for(&rich_with_rev, "rich", &own, Some(&proj_vars), Some(&own_files), None, None).unwrap();
    assert!(got_with_proj.has_project);
    assert_eq!(got_with_proj.missing_text_vars, ["SUB"]);
    assert_eq!(got_with_proj.text_vars_kept, [("REV".into(), "A".into(), "B".into())]);
    assert_eq!(got_with_proj.files_kept, ["note.txt"]);

    // Standard KiCad 17.4 layer display names (e.g. F.SilkS -> "F.Silkscreen") and no alias are equal:
    // no false rename alarm, and `(embedded_fonts no)` is not flagged.
    let own_bare = sexpr::parse(r#"(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user) (31 "F.CrtYd" user) (29 "B.CrtYd" user))"#).unwrap();
    let kicad_174_plain = r#"(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.99")
      (general (thickness 1.6) (legacy_teardrops no)) (paper "A4")
      (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user "F.Silkscreen") (25 "Edge.Cuts" user) (31 "F.CrtYd" user "F.Courtyard") (29 "B.CrtYd" user "B.Courtyard"))
      (setup (pad_to_mask_clearance 0)) (net 0 "")
      (gr_line (start 0 0) (end 10 0) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts") (uuid "00000000-0000-4000-8000-000000000005"))
      (embedded_fonts no))"#;
    let clean = appended(kicad_174_plain, "plain", &own_bare).unwrap();
    assert!(clean.layers_added.is_empty() && clean.layers_renamed.is_empty() && clean.omitted.is_empty(), "{clean:?}");
}

#[test]
#[ignore = "requires the real Blood library"]
fn text_variables_stay_project_only_with_and_without_project() {
    let open_txt = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(2 "B.Cu" signal)
		(5 "F.SilkS" user "F.Silkscreen")
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(property "REV" "A")
	(net 0 "")
	(gr_text "${SUB}" (at 10 10 0) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000001")
		(effects (font (size 1 1) (thickness 0.15)))
	)
	(embedded_fonts no)
)"#;
    let inc_txt = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(2 "B.Cu" signal)
		(5 "F.SilkS" user "F.Silkscreen")
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(property "ESC" "say \"hi\" \\ line2\nnext")
	(property "REV" "B")
	(property "SUB" "PSU")
	(net 0 "")
	(gr_line (start 10 10) (end 20 10) (stroke (width 0.15) (type solid)) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000002"))
	(embedded_fonts no)
)"#;
    let rendered_words = |scene: &crate::canvas::Scene, id: u64| -> String {
        scene.items().iter().find(|it| it.id == id).map(|it| match &it.shape {
            crate::canvas::Shape::Strokes(_, _, _, words) | crate::canvas::Shape::Text(_, words, _, _) => words.clone(),
            other => panic!("expected text shape, got {other:?}"),
        }).expect("text item missing from scene")
    };

    // Case 1: Board WITH `.kicad_pro` (REV=A): incoming SUB/ESC are reported as missing, REV collision is reported,
    // nothing is written into board properties, and ${SUB} stays literal "${SUB}".
    let proj_dir = tempfile::tempdir().unwrap();
    let proj_pcb = proj_dir.path().join("with_pro.kicad_pcb");
    let proj_pro = proj_dir.path().join("with_pro.kicad_pro");
    std::fs::write(&proj_pcb, open_txt).unwrap();
    std::fs::write(&proj_pro, r#"{"meta":{"filename":"with_pro.kicad_pro","version":4},"text_variables":{"REV":"A"}}"#).unwrap();
    let mut pdoc = Document::open(&proj_pcb).unwrap();
    let pvars: HashMap<String, String> = [("REV".into(), "A".into())].into();
    let pgot = appended_for(inc_txt, "inc", &pdoc.section("layers").unwrap(), Some(&pvars), None, None, None).unwrap();
    assert!(pgot.has_project);
    assert_eq!(pgot.missing_text_vars, ["ESC", "SUB"]);
    assert_eq!(pgot.text_vars_kept, [("REV".into(), "A".into(), "B".into())]);
    pdoc.apply(&Edit::Paste { text: pgot.clip, from: [0., 0.], to: [5., 5.], numbers: None }).unwrap();
    let ptext = pdoc.text().unwrap();
    assert!(!ptext.contains(r#"(property "SUB""#));
    assert!(!ptext.contains(r#"(property "ESC""#));
    let pid = pdoc.find("00000000-0000-4000-8000-000000000001").unwrap();
    assert_eq!(rendered_words(&pdoc.scene().unwrap(), pid), "${SUB}");

    // Case 2: Board WITHOUT `.kicad_pro`: same rule as KiCad 17.4 — board properties are neither merged nor used as fallback.
    let solo_dir = tempfile::tempdir().unwrap();
    let solo_pcb = solo_dir.path().join("solo.kicad_pcb");
    std::fs::write(&solo_pcb, open_txt).unwrap();
    let mut sdoc = Document::open(&solo_pcb).unwrap();
    let sgot = appended_for(inc_txt, "inc", &sdoc.section("layers").unwrap(), None, None, None, None).unwrap();
    assert!(!sgot.has_project);
    assert_eq!(sgot.missing_text_vars, ["ESC", "REV", "SUB"]);
    sdoc.apply(&Edit::Paste { text: sgot.clip, from: [0., 0.], to: [5., 5.], numbers: None }).unwrap();
    let stext = sdoc.text().unwrap();
    assert!(!stext.contains(r#"(property "SUB""#));
    let sid = sdoc.find("00000000-0000-4000-8000-000000000001").unwrap();
    assert_eq!(rendered_words(&sdoc.scene().unwrap(), sid), "${SUB}");
}

#[test]
#[ignore = "requires the real Blood library built with embedded_files/embedded_fonts sections"]
fn embedded_files_merge_with_open_board_precedence_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let open_path = dir.path().join("open.kicad_pcb");
    let open_txt = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(2 "B.Cu" signal)
		(5 "F.SilkS" user "F.Silkscreen")
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(net 0 "")
	(gr_line (start 0 0) (end 10 0) (stroke (width 0.15) (type solid)) (layer "F.SilkS") (uuid "11111111-1111-4111-8111-111111111111"))
	(embedded_fonts no)
	(embedded_files
		(file
			(name "shared.dat")
			(type worksheet)
			(data |KLUv/SAFKQAAaGVsbG8=|)
			(checksum "B443EC325AC41F5D1FA8E96D51EE88DD")
		)
	)
)"#;
    let inc_txt = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(2 "B.Cu" signal)
		(5 "F.SilkS" user "F.Silkscreen")
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(net 0 "")
	(gr_line (start 20 20) (end 30 20) (stroke (width 0.15) (type solid)) (layer "F.SilkS") (uuid "22222222-2222-4222-8222-222222222222"))
	(embedded_fonts yes)
	(embedded_files
		(file
			(name "shared.dat")
			(type other)
			(data |KLUv/QBYMQAAd29ybGQ=|)
			(checksum "3BD716F21242DA650CEA9D846C9AE7F1")
		)
		(file
			(name "extra.dat")
			(type other)
			(data |KLUv/QBYMQAAd29ybGQ=|)
			(checksum "3BD716F21242DA650CEA9D846C9AE7F1")
		)
	)
)"#;
    std::fs::write(&open_path, open_txt).unwrap();
    let mut doc = Document::open(&open_path).unwrap();
    let before = doc.text().unwrap();

    let got = appended(inc_txt, "inc", &doc.section("layers").unwrap()).unwrap();
    assert!(got.omitted.is_empty(), "embedded files and fonts must no longer be omitted: {:?}", got.omitted);
    doc.apply(&Edit::Paste { text: got.clip, from: [0., 0.], to: [5., 5.], numbers: None }).unwrap();
    let after = doc.text().unwrap();
    let parsed = sexpr::parse(&after).unwrap();
    assert_eq!(parsed.get("embedded_fonts").unwrap().arg(0), "yes", "embedded_fonts must OR to yes");
    let ef = parsed.get("embedded_files").unwrap();
    let files: HashMap<String, (String, String)> = ef
        .all("file")
        .map(|f| (f.get("name").unwrap().arg(0), (f.get("type").unwrap().arg(0), f.get("checksum").unwrap().arg(0))))
        .collect();
    assert_eq!(files.len(), 2);
    assert_eq!(files.get("shared.dat").unwrap(), &("worksheet".into(), "B443EC325AC41F5D1FA8E96D51EE88DD".into()), "open board file must win on collision");
    assert_eq!(files.get("extra.dat").unwrap(), &("other".into(), "3BD716F21242DA650CEA9D846C9AE7F1".into()), "incoming file must be added");

    // Save and reopen preserves merged embedded_files and embedded_fonts.
    doc.save().unwrap();
    let mut reopened = Document::open(&open_path).unwrap();
    let rparsed = sexpr::parse(&reopened.text().unwrap()).unwrap();
    assert_eq!(rparsed.get("embedded_fonts").unwrap().arg(0), "yes");
    assert_eq!(rparsed.get("embedded_files").unwrap().all("file").count(), 2);

    // One undo restores exact original bytes (including embedded_fonts no and only shared.dat); redo restores both.
    doc.undo().unwrap();
    assert_eq!(doc.text().unwrap(), before);
    doc.redo().unwrap();
    assert_eq!(doc.text().unwrap(), after);

    // Case 2: Open board that has NO `(embedded_files ...)` section yet: append creates it, save+reopen keeps it,
    // and one undo removes it restoring exact original bytes.
    let empty_path = dir.path().join("no_embed.kicad_pcb");
    let empty_txt = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(2 "B.Cu" signal)
		(5 "F.SilkS" user "F.Silkscreen")
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(net 0 "")
	(gr_line (start 0 0) (end 10 0) (stroke (width 0.15) (type solid)) (layer "F.SilkS") (uuid "11111111-1111-4111-8111-111111111111"))
	(embedded_fonts no)
)"#;
    std::fs::write(&empty_path, empty_txt).unwrap();
    let mut edoc = Document::open(&empty_path).unwrap();
    let ebefore = edoc.text().unwrap();
    let egot = appended_for(inc_txt, "inc", &edoc.section("layers").unwrap(), None, edoc.section("embedded_files").ok().as_ref(), None, None).unwrap();
    assert!(egot.files_kept.is_empty());
    edoc.apply(&Edit::Paste { text: egot.clip, from: [0., 0.], to: [5., 5.], numbers: None }).unwrap();
    let eafter = edoc.text().unwrap();
    let eparsed = sexpr::parse(&eafter).unwrap();
    assert_eq!(eparsed.get("embedded_fonts").unwrap().arg(0), "yes");
    assert_eq!(eparsed.get("embedded_files").unwrap().all("file").count(), 2);
    edoc.save().unwrap();
    let mut ereopened = Document::open(&empty_path).unwrap();
    assert_eq!(sexpr::parse(&ereopened.text().unwrap()).unwrap().get("embedded_files").unwrap().all("file").count(), 2);
    edoc.undo().unwrap();
    assert_eq!(edoc.text().unwrap(), ebefore);
    edoc.redo().unwrap();
    assert_eq!(edoc.text().unwrap(), eafter);

    // Optional external fixture round-trip (used for live KiCad 17.4 read-back & byte-for-byte extraction).
    if let (Ok(base_in), Ok(inc_in), Ok(out_file)) = (
        std::env::var("KICAD_TEST_EMBED_BASE"),
        std::env::var("KICAD_TEST_EMBED_INC"),
        std::env::var("KICAD_TEST_EMBED_OUT"),
    ) {
        let work_pcb = dir.path().join("ext_roundtrip.kicad_pcb");
        std::fs::copy(&base_in, &work_pcb).unwrap();
        let inc_src = std::fs::read_to_string(&inc_in).unwrap();
        let mut xdoc = Document::open(&work_pcb).unwrap();
        let xgot = appended_for(&inc_src, "inc", &xdoc.section("layers").unwrap(), None, xdoc.section("embedded_files").ok().as_ref(), None, None).unwrap();
        assert_eq!(xgot.files_kept, ["shared.dat"]);
        xdoc.apply(&Edit::Paste { text: xgot.clip, from: [0., 0.], to: [5., 5.], numbers: None }).unwrap();
        xdoc.save().unwrap();
        std::fs::copy(&work_pcb, &out_file).unwrap();
    }
}

#[test]
#[ignore = "requires the real Blood library built with net_chains section"]
fn net_chains_merge_with_terminal_pad_remap_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let open_path = dir.path().join("open.kicad_pcb");
    let open_txt = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(2 "B.Cu" signal)
		(5 "F.SilkS" user "F.Silkscreen")
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(footprint "R:R1" (layer "F.Cu") (uuid "10000000-0000-4000-8000-000000000001")
		(transform (translate 20 20) (rotate 0) (scale 1 1))
		(property "Reference" "R1" (at 0 -2 0) (layer "F.SilkS") (uuid "10000000-0000-4000-8000-000000000002") (effects (font (size 1 1) (thickness 0.15))))
		(pad "1" smd rect (at -1 0) (size 1 1) (layers "F.Cu") (net "NET_A") (uuid "11111111-1111-4111-8111-111111111111"))
		(pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "NET_B") (uuid "22222222-2222-4222-8222-222222222222"))
	)
	(net_chains
		(net_chain (name "CH_SHARED") (members (net "NET_A")) (terminal_pad "11111111-1111-4111-8111-111111111111"))
		(net_chain (name "CH_BASE") (members (net "NET_B")) (terminal_pad "22222222-2222-4222-8222-222222222222"))
	)
	(embedded_fonts no)
)"#;
    let inc_txt = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(2 "B.Cu" signal)
		(5 "F.SilkS" user "F.Silkscreen")
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(footprint "R:R2" (layer "F.Cu") (uuid "20000000-0000-4000-8000-000000000001")
		(transform (translate 40 40) (rotate 0) (scale 1 1))
		(property "Reference" "R2" (at 0 -2 0) (layer "F.SilkS") (uuid "20000000-0000-4000-8000-000000000002") (effects (font (size 1 1) (thickness 0.15))))
		(pad "1" smd rect (at -1 0) (size 1 1) (layers "F.Cu") (net "NET_C") (uuid "33333333-3333-4333-8333-333333333333"))
		(pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "NET_D") (uuid "44444444-4444-4444-8444-444444444444"))
		(pad "3" smd rect (at 3 0) (size 1 1) (layers "F.Cu") (net "NET_B") (uuid "55555555-5555-4555-8555-555555555555"))
	)
	(net_chains
		(net_chain (name "CH_SHARED") (members (net "NET_C")) (terminal_pad "33333333-3333-4333-8333-333333333333"))
		(net_chain (name "CH_INC") (members (net "NET_D") (net "NET_B")) (terminal_pad "44444444-4444-4444-8444-444444444444") (terminal_pad "55555555-5555-4555-8555-555555555555"))
	)
	(embedded_fonts no)
)"#;
    std::fs::write(&open_path, open_txt).unwrap();
    let mut doc = Document::open(&open_path).unwrap();
    let before = doc.text().unwrap();

    let got = appended_for(inc_txt, "inc", &doc.section("layers").unwrap(), None, None, doc.section("net_chains").ok().as_ref(), None).unwrap();
    assert!(got.omitted.is_empty(), "{:?}", got.omitted);
    // NET_B is already in CH_BASE on the open board, so incoming CH_INC claiming NET_B is reported and open board wins.
    assert_eq!(got.chains_kept, [("NET_B".into(), "CH_BASE".into(), "CH_INC".into())]);
    // CH_SHARED existed on both boards and gained NET_C, so the notice warns that it was joined by name.
    assert_eq!(got.chains_joined, ["CH_SHARED"]);
    doc.apply(&Edit::Paste { text: got.clip, from: [0., 0.], to: [10., 10.], numbers: None }).unwrap();
    let after = doc.text().unwrap();
    let parsed = sexpr::parse(&after).unwrap();
    let nc = parsed.get("net_chains").unwrap();
    let by_name: HashMap<String, (Vec<String>, Vec<String>)> = nc
        .all("net_chain")
        .filter_map(parse_chain)
        .map(|(n, nets, pads)| (n, (nets, pads)))
        .collect();
    assert_eq!(by_name.len(), 3);
    // Same chain name CH_SHARED merges members (matching live KiCad 17.4).
    assert_eq!(by_name["CH_SHARED"].0, ["NET_A", "NET_C"]);
    // Open board's CH_BASE keeps NET_B; CH_INC gets NET_D (not NET_B).
    assert_eq!(by_name["CH_BASE"].0, ["NET_B"]);
    assert_eq!(by_name["CH_INC"].0, ["NET_D"]);
    // CH_INC's terminal_pad UUID must be remapped to the newly renewed pad UUID of R2's pad 2.
    let r2_pad2_uuid = parsed
        .all("footprint")
        .find(|f| f.arg(0) == "R:R2")
        .unwrap()
        .all("pad")
        .find(|p| p.arg(0) == "2")
        .unwrap()
        .get("uuid")
        .unwrap()
        .arg(0);
    assert_ne!(r2_pad2_uuid, "44444444-4444-4444-8444-444444444444");
    assert_eq!(by_name["CH_INC"].1, [r2_pad2_uuid]);

    // Save + reopen preserves all three chains, and single undo restores exact original bytes.
    doc.save().unwrap();
    if let Ok(out_file) = std::env::var("KICAD_TEST_CHAIN_OUT") {
        std::fs::copy(&open_path, &out_file).unwrap();
    }
    let mut reopened = Document::open(&open_path).unwrap();
    assert_eq!(sexpr::parse(&reopened.text().unwrap()).unwrap().get("net_chains").unwrap().all("net_chain").count(), 3);
    doc.undo().unwrap();
    assert_eq!(doc.text().unwrap(), before);
    doc.redo().unwrap();
    assert_eq!(doc.text().unwrap(), after);

    // Case 2: Open board without `net_chains` yet creates it on append and removes it on single undo.
    let empty_path = dir.path().join("no_chains.kicad_pcb");
    let empty_txt = open_txt.replace(
        "\t(net_chains\n\t\t(net_chain (name \"CH_SHARED\") (members (net \"NET_A\")) (terminal_pad \"11111111-1111-4111-8111-111111111111\"))\n\t\t(net_chain (name \"CH_BASE\") (members (net \"NET_B\")) (terminal_pad \"22222222-2222-4222-8222-222222222222\"))\n\t)\n",
        "",
    );
    std::fs::write(&empty_path, &empty_txt).unwrap();
    let mut edoc = Document::open(&empty_path).unwrap();
    let ebefore = edoc.text().unwrap();
    let egot = appended_for(inc_txt, "inc", &edoc.section("layers").unwrap(), None, None, edoc.section("net_chains").ok().as_ref(), None).unwrap();
    assert!(egot.chains_kept.is_empty());
    edoc.apply(&Edit::Paste { text: egot.clip, from: [0., 0.], to: [10., 10.], numbers: None }).unwrap();
    assert_eq!(sexpr::parse(&edoc.text().unwrap()).unwrap().get("net_chains").unwrap().all("net_chain").count(), 2);
    edoc.undo().unwrap();
    assert_eq!(edoc.text().unwrap(), ebefore);
}

#[test]
#[ignore = "requires the real Blood library built with variants section"]
fn variants_merge_case_insensitively_with_footprint_overrides_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let open_path = dir.path().join("open.kicad_pcb");
    let open_txt = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(2 "B.Cu" signal)
		(5 "F.SilkS" user "F.Silkscreen")
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(variants
		(variant (name "ALT") (description "Open desc"))
		(variant (name "SAME") (description "Shared desc"))
		(variant (name "Proto") (description "Open proto"))
		(variant (name "Été") (description "Summer"))
	)
	(footprint "R:R1" (layer "F.Cu") (uuid "10000000-0000-4000-8000-000000000001")
		(transform (translate 20 20) (rotate 0) (scale 1 1))
		(property "Reference" "R1" (at 0 -2 0) (layer "F.SilkS") (uuid "10000000-0000-4000-8000-000000000002") (effects (font (size 1 1) (thickness 0.15))))
	)
	(embedded_fonts no)
)"#;
    let inc_txt = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(2 "B.Cu" signal)
		(5 "F.SilkS" user "F.Silkscreen")
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(variants
		(variant (name "ALT") (description "Incoming desc"))
		(variant (name "SAME") (description "Shared desc"))
		(variant (name "proto") (description "Lowercase proto"))
		(variant (name "été") (description "Summer"))
		(variant (name "PROD") (description "Production"))
	)
	(footprint "R:R2" (layer "F.Cu") (uuid "20000000-0000-4000-8000-000000000001")
		(transform (translate 40 40) (rotate 0) (scale 1 1))
		(property "Reference" "R2" (at 0 -2 0) (layer "F.SilkS") (uuid "20000000-0000-4000-8000-000000000002") (effects (font (size 1 1) (thickness 0.15))))
		(variant (name "PROD") (dnp yes))
		(variant (name "proto") (dnp yes) (exclude_from_bom yes))
		(variant (name "été") (dnp yes) (exclude_from_bom yes))
		(variant (name "ORPHAN") (dnp yes))
		(variant (name "< Default >") (dnp yes))
	)
	(embedded_fonts no)
)"#;
    std::fs::write(&open_path, open_txt).unwrap();
    let mut doc = Document::open(&open_path).unwrap();
    let before = doc.text().unwrap();

    let got = appended_for(inc_txt, "inc", &doc.section("layers").unwrap(), None, None, None, doc.section("variants").ok().as_ref()).unwrap();
    assert!(got.omitted.is_empty(), "{:?}", got.omitted);
    assert_eq!(
        got.variants_kept,
        [
            ("ALT".into(), "Incoming desc".into()),
            ("Proto".into(), "proto / Lowercase proto".into()),
            ("Été".into(), "été".into()),
        ]
    );
    assert_eq!(got.variants_joined, ["SAME"]);
    doc.apply(&Edit::Paste { text: got.clip, from: [0., 0.], to: [10., 10.], numbers: None }).unwrap();
    let after = doc.text().unwrap();
    let parsed = sexpr::parse(&after).unwrap();
    let vars: Vec<(String, String)> = parsed.get("variants").unwrap().all("variant").filter_map(parse_variant).collect();
    assert_eq!(
        vars,
        [
            ("ALT".into(), "Open desc".into()),
            ("SAME".into(), "Shared desc".into()),
            ("Proto".into(), "Open proto".into()),
            ("Été".into(), "Summer".into()),
            ("PROD".into(), "Production".into()),
            ("ORPHAN".into(), "".into()),
        ]
    );
    // Footprint R2's variant overrides came along intact, and the editor resolves DNP case-insensitively
    // for both ASCII ("Proto" vs "proto") and Unicode ("Été" vs "été").
    let r2 = parsed.all("footprint").find(|f| f.arg(0) == "R:R2").unwrap();
    let fp_vars: Vec<String> = r2.all("variant").filter_map(|v| v.get("name").map(|n| n.arg(0))).collect();
    assert_eq!(fp_vars, ["PROD", "proto", "été", "ORPHAN", "< Default >"]);
    assert!(!quick_edits::effective_fp_attr(r2, FootprintAttr::ExcludeFromBom, None));
    assert!(quick_edits::effective_fp_attr(r2, FootprintAttr::ExcludeFromBom, Some("Proto")));
    assert!(quick_edits::effective_fp_attr(r2, FootprintAttr::ExcludeFromBom, Some("Été")));

    // Save + reopen preserves all 6 variants, and single undo restores exact original bytes.
    doc.save().unwrap();
    if let Ok(out_file) = std::env::var("KICAD_TEST_VARIANTS_OUT") {
        std::fs::copy(&open_path, &out_file).unwrap();
    }
    let mut reopened = Document::open(&open_path).unwrap();
    assert_eq!(sexpr::parse(&reopened.text().unwrap()).unwrap().get("variants").unwrap().all("variant").count(), 6);
    doc.undo().unwrap();
    assert_eq!(doc.text().unwrap(), before);
    doc.redo().unwrap();
    assert_eq!(doc.text().unwrap(), after);

    // Case 2: Open board with NO `(variants ...)` section yet creates it on append and removes it on single undo.
    let empty_path = dir.path().join("no_variants.kicad_pcb");
    let empty_txt = open_txt.replace(
        "\t(variants\n\t\t(variant (name \"ALT\") (description \"Open desc\"))\n\t\t(variant (name \"SAME\") (description \"Shared desc\"))\n\t\t(variant (name \"Proto\") (description \"Open proto\"))\n\t\t(variant (name \"Été\") (description \"Summer\"))\n\t)\n",
        "",
    );
    std::fs::write(&empty_path, &empty_txt).unwrap();
    let mut edoc = Document::open(&empty_path).unwrap();
    let ebefore = edoc.text().unwrap();
    let egot = appended_for(inc_txt, "inc", &edoc.section("layers").unwrap(), None, None, None, edoc.section("variants").ok().as_ref()).unwrap();
    assert!(egot.variants_kept.is_empty());
    assert!(egot.variants_joined.is_empty());
    edoc.apply(&Edit::Paste { text: egot.clip, from: [0., 0.], to: [10., 10.], numbers: None }).unwrap();
    assert_eq!(sexpr::parse(&edoc.text().unwrap()).unwrap().get("variants").unwrap().all("variant").count(), 6);
    edoc.undo().unwrap();
    assert_eq!(edoc.text().unwrap(), ebefore);
}

#[test]
fn layer_mapping_plan_losses_duplicates_and_multilayer_items() {
    let own_4 = sexpr::parse(r#"(layers
        (0 "F.Cu" signal)
        (4 "In1.Cu" power "GND")
        (6 "In2.Cu" power "PWR")
        (2 "B.Cu" signal)
        (5 "F.SilkS" user "F.Silkscreen")
        (25 "Edge.Cuts" user)
    )"#).unwrap();

    // 1. Exact 1:1 match -> needs_prompt == false.
    let same_2_onto_4 = r#"(kicad_pcb (version 20261031)
        (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user "F.Silkscreen") (25 "Edge.Cuts" user))
        (segment (start 0 0) (end 5 0) (width 0.25) (layer "F.Cu") (net "NET_A") (uuid "10000000-0000-4000-8000-000000000001"))
    )"#;
    let plan_2_4 = plan_append_layers(same_2_onto_4, "two", &own_4).unwrap();
    assert!(!plan_2_4.needs_prompt);

    // 2. Swapped display names (In1.Cu="PWR", In2.Cu="GND") -> auto-match swaps by name & needs_prompt == true.
    let rich_4 = r#"(kicad_pcb (version 20261031)
        (layers
            (0 "F.Cu" signal)
            (4 "In1.Cu" power "PWR")
            (6 "In2.Cu" power "GND")
            (2 "B.Cu" signal)
            (5 "F.SilkS" user "F.Silkscreen")
            (25 "Edge.Cuts" user)
        )
        (segment (start 0 0) (end 10 0) (width 0.25) (layer "In1.Cu") (net "PWR_NET") (uuid "10000000-0000-4000-8000-000000000011"))
        (segment (start 0 2) (end 10 2) (width 0.25) (layer "In2.Cu") (net "GND_NET") (uuid "10000000-0000-4000-8000-000000000012"))
        (via (at 5 0) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net "GND_NET") (uuid "10000000-0000-4000-8000-000000000013"))
        (via blind (at 6 0) (size 0.6) (drill 0.3) (layers "F.Cu" "In2.Cu") (net "GND_NET") (uuid "10000000-0000-4000-8000-000000000014"))
        (via blind (at 7 0) (size 0.6) (drill 0.3) (layers "In1.Cu" "In2.Cu") (net "PWR_NET") (uuid "10000000-0000-4000-8000-000000000015"))
        (zone (net "GND_NET") (layer "In2.Cu") (uuid "10000000-0000-4000-8000-000000000016")
            (polygon (pts (xy 0 0) (xy 5 0) (xy 5 5) (xy 0 5)))
            (filled_polygon (layer "In2.Cu") (pts (xy 0 0) (xy 5 0) (xy 5 5) (xy 0 5)))
        )
        (zone (net "") (layers "In1.Cu" "In2.Cu") (uuid "10000000-0000-4000-8000-000000000017")
            (keepout (tracks not_allowed) (vias allowed) (pads allowed) (copperpour allowed) (footprints allowed))
            (polygon (pts (xy 10 0) (xy 15 0) (xy 15 5) (xy 10 5)))
        )
        (gr_text "IN2_LABEL" (at 2 4 0) (layer "In2.Cu") (uuid "10000000-0000-4000-8000-000000000018"))
        (footprint "R:R_BACK" (layer "B.Cu") (uuid "10000000-0000-4000-8000-000000000019")
            (transform (translate 20 20) (rotate 0) (scale 1 1))
            (property "Reference" "R9" (at 0 -2 0) (layer "B.SilkS") (uuid "10000000-0000-4000-8000-000000000020"))
            (fp_text user "FP_IN2" (at 0 2 0) (layer "In2.Cu") (uuid "10000000-0000-4000-8000-000000000021"))
            (pad "1" thru_hole circle (at -1 0) (size 1.5 1.5) (drill 0.8) (layers "*.Cu" "*.Mask") (net "GND_NET") (uuid "10000000-0000-4000-8000-000000000022"))
            (pad "2" smd rect (at 1 0) (size 1 1) (layers "B.Cu" "B.Mask" "B.Paste") (net "PWR_NET") (uuid "10000000-0000-4000-8000-000000000023"))
        )
    )"#;

    let plan_swap = plan_append_layers(rich_4, "rich4", &own_4).unwrap();
    assert!(plan_swap.needs_prompt);
    let target_of = |rows: &[LayerMapRow], src: &str| rows.iter().find(|r| r.source == src).unwrap().target.clone();
    assert_eq!(target_of(&plan_swap.rows, "In1.Cu").as_deref(), Some("In2.Cu"));
    assert_eq!(target_of(&plan_swap.rows, "In2.Cu").as_deref(), Some("In1.Cu"));

    // Auto-match swap remaps tracks, zones, gr_text, and copper fp_text; preserves *.Cu and B.Cu footprint.
    let swapped = appended_for(rich_4, "rich4", &own_4, None, None, None, None).unwrap();
    let sw_root = sexpr::parse(&swapped.clip).unwrap();
    let pwr_seg = sw_root.all("segment").find(|s| s.get("net").unwrap().arg(0) == "PWR_NET").unwrap();
    let gnd_seg = sw_root.all("segment").find(|s| s.get("net").unwrap().arg(0) == "GND_NET").unwrap();
    assert_eq!(pwr_seg.get("layer").unwrap().arg(0), "In2.Cu");
    assert_eq!(gnd_seg.get("layer").unwrap().arg(0), "In1.Cu");
    let fp = sw_root.all("footprint").next().unwrap();
    assert_eq!(fp.get("layer").unwrap().arg(0), "B.Cu");
    assert_eq!(fp.all("fp_text").next().unwrap().get("layer").unwrap().arg(0), "In1.Cu");
    let th_pad = fp.all("pad").find(|p| p.arg(0) == "1").unwrap();
    assert_eq!(th_pad.get("layers").unwrap().arg(0), "*.Cu");

    // 3. Leaving In2.Cu out: exact loss counts, drops In2.Cu items, keeps multi-layer keepout on In1.Cu,
    // widens blind F.Cu..In2.Cu -> through F.Cu..B.Cu and buried In1.Cu..In2.Cu -> blind In1.Cu..B.Cu.
    let mut omit_rows = plan_swap.rows.clone();
    for r in &mut omit_rows {
        r.target = if r.source == "In2.Cu" { None } else { Some(r.source.clone()) };
    }
    let omitted = appended_with_layers(rich_4, "rich4", &own_4, None, None, None, None, Some((&omit_rows, true))).unwrap();
    assert_eq!(omitted.layers_omitted.len(), 1);
    let loss = &omitted.layers_omitted[0];
    assert_eq!(loss.source, "In2.Cu");
    assert_eq!(
        (loss.tracks, loss.zones, loss.zones_trimmed, loss.texts, loss.vias_through, loss.vias_to_bcu),
        (1, 1, 1, 2, 1, 1)
    );
    assert_eq!(
        loss.summary(),
        "In2.Cu: 1 track, 1 zone, 2 texts left out, 1 zone loses this layer, 1 via now goes through to B.Cu, 1 via now reaches B.Cu"
    );

    let om_root = sexpr::parse(&omitted.clip).unwrap();
    assert!(leftover_mapped_layers(&om_root, &omit_rows).is_empty());
    // Only PWR_NET segment on In1.Cu remains.
    assert_eq!(om_root.all("segment").count(), 1);
    assert_eq!(om_root.all("segment").next().unwrap().get("layer").unwrap().arg(0), "In1.Cu");
    // Single-layer In2.Cu zone dropped; multi-layer keepout stays on In1.Cu only.
    assert_eq!(om_root.all("zone").count(), 1);
    let keepout = om_root.all("zone").next().unwrap();
    assert_eq!(keepout.get("layers").unwrap().items().len(), 2);
    assert_eq!(keepout.get("layers").unwrap().arg(0), "In1.Cu");
    // gr_text and copper fp_text on In2.Cu dropped; B.Cu footprint and its pads stay.
    assert_eq!(om_root.all("gr_text").count(), 0);
    let om_fp = om_root.all("footprint").next().unwrap();
    assert_eq!(om_fp.all("fp_text").count(), 0);
    assert_eq!(om_fp.all("pad").count(), 2);
    // Vias: through stays F.Cu..B.Cu; blind F.Cu..In2.Cu widened to through F.Cu..B.Cu (no `blind`);
    // buried In1.Cu..In2.Cu widened to blind In1.Cu..B.Cu.
    let vias: Vec<(bool, String, String)> = om_root.all("via").map(|v| {
        let blind = v.items().iter().skip(1).any(|c| c.text() == "blind");
        let ls = v.get("layers").unwrap();
        (blind, ls.arg(0), ls.arg(1))
    }).collect();
    assert_eq!(
        vias,
        [
            (false, "F.Cu".into(), "B.Cu".into()),
            (false, "F.Cu".into(), "B.Cu".into()),
            (true, "In1.Cu".into(), "B.Cu".into()),
        ]
    );

    // 4. Duplicate target warning when both In1.Cu and In2.Cu map to In1.Cu.
    let mut dup_rows = plan_swap.rows.clone();
    for r in &mut dup_rows {
        if r.source == "In2.Cu" || r.source == "In1.Cu" {
            r.target = Some("In1.Cu".into());
        }
    }
    let dup = appended_with_layers(rich_4, "rich4", &own_4, None, None, None, None, Some((&dup_rows, true))).unwrap();
    assert_eq!(dup.duplicate_targets, [("In1.Cu".into(), vec!["In1.Cu".into(), "In2.Cu".into()])]);
}

#[test]
#[ignore = "requires the real Blood library"]
fn layer_mapping_four_cases_round_trip_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let out_dir = std::env::var("KICAD_TEST_LAYERS_DIR").ok().map(std::path::PathBuf::from);
    if let Some(d) = &out_dir {
        let _ = std::fs::create_dir_all(d);
    }

    let board_2 = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(2 "B.Cu" signal)
		(5 "F.SilkS" user "F.Silkscreen")
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(segment (start 10 10) (end 20 10) (width 0.25) (layer "F.Cu") (net "BASE_A") (uuid "30000000-0000-4000-8000-000000000001"))
	(embedded_fonts no)
)"#;
    let board_4_open = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(4 "In1.Cu" power "GND")
		(6 "In2.Cu" power "PWR")
		(2 "B.Cu" signal)
		(5 "F.SilkS" user "F.Silkscreen")
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(segment (start 10 10) (end 20 10) (width 0.25) (layer "In1.Cu") (net "GND") (uuid "40000000-0000-4000-8000-000000000001"))
	(embedded_fonts no)
)"#;
    let board_4_swapped = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(4 "In1.Cu" power "PWR")
		(6 "In2.Cu" power "GND")
		(2 "B.Cu" signal)
		(5 "F.SilkS" user "F.Silkscreen")
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(segment (start 0 0) (end 10 0) (width 0.25) (layer "In1.Cu") (net "PWR") (uuid "50000000-0000-4000-8000-000000000001"))
	(segment (start 0 4) (end 10 4) (width 0.25) (layer "In2.Cu") (net "GND") (uuid "50000000-0000-4000-8000-000000000002"))
	(via (at 5 0) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net "PWR") (uuid "50000000-0000-4000-8000-000000000003"))
	(via blind (at 6 4) (size 0.6) (drill 0.3) (layers "F.Cu" "In2.Cu") (net "GND") (uuid "50000000-0000-4000-8000-000000000004"))
	(embedded_fonts no)
)"#;

    // Case A: 4 layers onto 2 -> grows to 4 copper layers; undo restores 2 layers.
    let p_a = dir.path().join("case_4_onto_2.kicad_pcb");
    std::fs::write(&p_a, board_2).unwrap();
    let mut doc_a = Document::open(&p_a).unwrap();
    let before_a = doc_a.text().unwrap();
    let got_a = appended_for(board_4_swapped, "inc4", &doc_a.section("layers").unwrap(), None, None, None, None).unwrap();
    assert_eq!(got_a.copper, (2, 4));
    doc_a.apply(&Edit::Paste { text: got_a.clip, from: [0., 0.], to: [30., 10.], numbers: None }).unwrap();
    doc_a.save().unwrap();
    assert_eq!(grown::copper_in(&doc_a.section("layers").unwrap()), 4);
    if let Some(d) = &out_dir {
        std::fs::copy(&p_a, d.join("blood_4_onto_2.kicad_pcb")).unwrap();
    }
    doc_a.undo().unwrap();
    assert_eq!(doc_a.text().unwrap(), before_a);

    // Case B: 2 layers onto 4 -> stays 4 copper layers, needs_prompt == false.
    let p_b = dir.path().join("case_2_onto_4.kicad_pcb");
    std::fs::write(&p_b, board_4_open).unwrap();
    let mut doc_b = Document::open(&p_b).unwrap();
    let before_b = doc_b.text().unwrap();
    let got_b = appended_for(board_2, "inc2", &doc_b.section("layers").unwrap(), None, None, None, None).unwrap();
    assert!(!got_b.layer_plan.needs_prompt);
    assert_eq!(got_b.copper, (4, 4));
    doc_b.apply(&Edit::Paste { text: got_b.clip, from: [0., 0.], to: [30., 10.], numbers: None }).unwrap();
    doc_b.save().unwrap();
    if let Some(d) = &out_dir {
        std::fs::copy(&p_b, d.join("blood_2_onto_4.kicad_pcb")).unwrap();
    }
    doc_b.undo().unwrap();
    assert_eq!(doc_b.text().unwrap(), before_b);

    // Case C: In1.Cu and In2.Cu swapped by display name (PWR/GND) -> auto-match swaps them.
    let p_c = dir.path().join("case_swapped.kicad_pcb");
    std::fs::write(&p_c, board_4_open).unwrap();
    let mut doc_c = Document::open(&p_c).unwrap();
    let before_c = doc_c.text().unwrap();
    let got_c = appended_for(board_4_swapped, "inc4", &doc_c.section("layers").unwrap(), None, None, None, None).unwrap();
    assert!(got_c.layer_plan.needs_prompt);
    doc_c.apply(&Edit::Paste { text: got_c.clip, from: [0., 0.], to: [30., 10.], numbers: None }).unwrap();
    doc_c.save().unwrap();
    let txt_c = doc_c.text().unwrap();
    let root_c = sexpr::parse(&txt_c).unwrap();
    // Incoming PWR track (originally In1.Cu) landed on In2.Cu; incoming GND track (originally In2.Cu) landed on In1.Cu.
    let pwr_layers: Vec<String> = root_c.all("segment").filter(|s| s.get("net").unwrap().arg(0) == "PWR").map(|s| s.get("layer").unwrap().arg(0)).collect();
    assert_eq!(pwr_layers, ["In2.Cu"]);
    if let Some(d) = &out_dir {
        std::fs::copy(&p_c, d.join("blood_swapped.kicad_pcb")).unwrap();
    }
    doc_c.undo().unwrap();
    assert_eq!(doc_c.text().unwrap(), before_c);

    // Case D: One layer (In2.Cu) left out -> In2.Cu track dropped, blind F.Cu..In2.Cu via widened to through F.Cu..B.Cu.
    let p_d = dir.path().join("case_omit_in2.kicad_pcb");
    std::fs::write(&p_d, board_4_open).unwrap();
    let mut doc_d = Document::open(&p_d).unwrap();
    let before_d = doc_d.text().unwrap();
    let plan_d = plan_append_layers(board_4_swapped, "inc4", &doc_d.section("layers").unwrap()).unwrap();
    let mut rows_d = plan_d.rows.clone();
    for r in &mut rows_d {
        r.target = if r.source == "In2.Cu" { None } else { Some(r.source.clone()) };
    }
    let got_d = appended_with_layers(board_4_swapped, "inc4", &doc_d.section("layers").unwrap(), None, None, None, None, Some((&rows_d, true))).unwrap();
    assert_eq!(
        got_d.layers_omitted[0].summary(),
        "In2.Cu: 1 track left out, 1 via now goes through to B.Cu"
    );
    doc_d.apply(&Edit::Paste { text: got_d.clip, from: [0., 0.], to: [30., 10.], numbers: None }).unwrap();
    doc_d.save().unwrap();
    let root_d = sexpr::parse(&doc_d.text().unwrap()).unwrap();
    // Base GND track on In1.Cu + incoming PWR track on In1.Cu = 2 segments; incoming In2.Cu GND track was left out.
    assert_eq!(root_d.all("segment").count(), 2);
    // Both vias are now through F.Cu..B.Cu.
    assert_eq!(root_d.all("via").count(), 2);
    for v in root_d.all("via") {
        assert!(!v.items().iter().skip(1).any(|c| c.text() == "blind"));
        assert_eq!(v.get("layers").unwrap().arg(0), "F.Cu");
        assert_eq!(v.get("layers").unwrap().arg(1), "B.Cu");
    }
    if let Some(d) = &out_dir {
        std::fs::copy(&p_d, d.join("blood_omit_in2.kicad_pcb")).unwrap();
    }
    doc_d.undo().unwrap();
    assert_eq!(doc_d.text().unwrap(), before_d);
}

#[test]
fn recursive_layer_remap_rewrites_padstacks_tables_dimensions_images_and_counts_partial_losses() {
    let own_4 = sexpr::parse(r#"(layers
        (0 "F.Cu" signal)
        (4 "In1.Cu" power "GND")
        (6 "In2.Cu" power "PWR")
        (2 "B.Cu" signal)
        (5 "F.SilkS" user "F.Silkscreen")
        (25 "Edge.Cuts" user)
    )"#).unwrap();

    let board = r#"(kicad_pcb (version 20261031)
        (layers
            (0 "F.Cu" signal)
            (4 "In1.Cu" power "PWR")
            (6 "In2.Cu" power "GND")
            (2 "B.Cu" signal)
            (5 "F.SilkS" user "F.Silkscreen")
            (25 "Edge.Cuts" user)
        )
        (via (at 5 5) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net "PWR") (uuid "60000000-0000-4000-8000-000000000001")
            (zone_layer_connections "In1.Cu")
            (padstack (mode custom)
                (layer "In1.Cu" (size 1.1))
                (layer "In2.Cu" (size 0.9))
                (layer "B.Cu" (size 0.8))
            )
        )
        (via (at 7 5) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net "GND") (uuid "60000000-0000-4000-8000-000000000002")
            (padstack (mode front_inner_back)
                (layer "Inner" (size 0.7))
                (layer "B.Cu" (size 0.8))
            )
        )
        (zone (net "GND") (layers "In1.Cu" "In2.Cu") (uuid "60000000-0000-4000-8000-000000000003")
            (polygon (pts (xy 0 0) (xy 5 0) (xy 5 5) (xy 0 5)))
            (filled_polygon (layer "In2.Cu") (pts (xy 0 0) (xy 5 0) (xy 5 5) (xy 0 5)))
            (property (layer "In2.Cu") (hatch_position (xy 1 1)))
        )
        (gr_text "KO" (at 1 1 0) (layer "In2.Cu" knockout) (uuid "60000000-0000-4000-8000-000000000004"))
        (image (at 2 2) (layer "In2.Cu") (uuid "60000000-0000-4000-8000-000000000005"))
        (barcode (at 3 3) (layer "In2.Cu") (uuid "60000000-0000-4000-8000-000000000006"))
        (gr_ellipse (center 4 4) (end 5 5) (layer "In2.Cu") (uuid "60000000-0000-4000-8000-000000000007"))
        (point (at 6 6) (layer "In2.Cu") (uuid "60000000-0000-4000-8000-000000000008"))
        (dimension (type aligned) (layer "In1.Cu") (uuid "60000000-0000-4000-8000-000000000009")
            (pts (xy 0 0) (xy 5 0))
            (gr_text "5mm" (at 2.5 1 0) (layer "In1.Cu"))
        )
        (table (column_count 1) (uuid "60000000-0000-4000-8000-000000000010")
            (cells (table_cell "C1" (layer "In2.Cu") (uuid "60000000-0000-4000-8000-000000000011")))
        )
        (footprint "R:R_PADSTACK" (layer "F.Cu") (uuid "60000000-0000-4000-8000-000000000012")
            (transform (translate 10 10) (rotate 0) (scale 1 1))
            (property "Reference" "U1" (at 0 -2 0) (layer "F.SilkS") (uuid "60000000-0000-4000-8000-000000000013"))
            (fp_text_box "TB" (layer "In2.Cu") (uuid "60000000-0000-4000-8000-000000000014"))
            (fp_ellipse (center 0 0) (end 1 1) (layer "In2.Cu") (uuid "60000000-0000-4000-8000-000000000015"))
            (body (layer pad_bbox))
            (pad "1" thru_hole circle (at 0 0) (size 1.5 1.5) (drill 0.8) (layers "F.Cu" "In2.Cu" "B.Cu") (net "GND") (uuid "60000000-0000-4000-8000-000000000016")
                (zone_layer_connections "In2.Cu")
                (padstack (mode custom)
                    (layer "In1.Cu" (shape circle) (size 1.2 1.2))
                    (layer "In2.Cu" (shape rect) (size 1.6 1.6))
                    (layer "B.Cu" (shape circle) (size 1.5 1.5))
                )
            )
        )
    )"#;

    // 1. Auto-match swaps In1.Cu ("PWR") <-> In2.Cu ("GND") everywhere, preserving "Inner", "pad_bbox", and "knockout".
    let swapped = appended_for(board, "rich", &own_4, None, None, None, None).unwrap();
    let sw = sexpr::parse(&swapped.clip).unwrap();
    let via1 = sw.all("via").next().unwrap();
    assert_eq!(via1.get("zone_layer_connections").unwrap().arg(0), "In2.Cu");
    let via1_ps: Vec<(String, String)> = via1.get("padstack").unwrap().all("layer").map(|l| (l.arg(0), l.get("size").unwrap().arg(0))).collect();
    assert_eq!(via1_ps, [("In2.Cu".into(), "1.1".into()), ("In1.Cu".into(), "0.9".into()), ("B.Cu".into(), "0.8".into())]);
    // front_inner_back "Inner" stays untouched.
    let via2 = sw.all("via").nth(1).unwrap();
    assert_eq!(via2.get("padstack").unwrap().all("layer").next().unwrap().arg(0), "Inner");
    // Zone filled_polygon and per-layer property both swapped from In2.Cu -> In1.Cu.
    let zone = sw.all("zone").next().unwrap();
    assert_eq!(zone.get("filled_polygon").unwrap().get("layer").unwrap().arg(0), "In1.Cu");
    assert_eq!(zone.get("property").unwrap().get("layer").unwrap().arg(0), "In1.Cu");
    // Knockout preserved on gr_text.
    let ko = sw.all("gr_text").next().unwrap();
    assert_eq!(ko.get("layer").unwrap().arg(0), "In1.Cu");
    assert_eq!(ko.get("layer").unwrap().arg(1), "knockout");
    // Image, barcode, ellipse, point, dimension + nested gr_text, table_cell all remapped.
    assert_eq!(sw.all("image").next().unwrap().get("layer").unwrap().arg(0), "In1.Cu");
    assert_eq!(sw.all("barcode").next().unwrap().get("layer").unwrap().arg(0), "In1.Cu");
    assert_eq!(sw.all("gr_ellipse").next().unwrap().get("layer").unwrap().arg(0), "In1.Cu");
    assert_eq!(sw.all("point").next().unwrap().get("layer").unwrap().arg(0), "In1.Cu");
    let dim = sw.all("dimension").next().unwrap();
    assert_eq!(dim.get("layer").unwrap().arg(0), "In2.Cu");
    assert_eq!(dim.get("gr_text").unwrap().get("layer").unwrap().arg(0), "In2.Cu");
    let cell = sw.all("table").next().unwrap().get("cells").unwrap().all("table_cell").next().unwrap();
    assert_eq!(cell.get("layer").unwrap().arg(0), "In1.Cu");
    // Footprint padstack, zone_layer_connections, fp_text_box, fp_ellipse remapped; pad_bbox untouched.
    let fp = sw.all("footprint").next().unwrap();
    assert_eq!(fp.get("fp_text_box").unwrap().get("layer").unwrap().arg(0), "In1.Cu");
    assert_eq!(fp.get("fp_ellipse").unwrap().get("layer").unwrap().arg(0), "In1.Cu");
    assert_eq!(fp.get("body").unwrap().get("layer").unwrap().arg(0), "pad_bbox");
    let pad = fp.all("pad").next().unwrap();
    assert_eq!(pad.get("zone_layer_connections").unwrap().arg(0), "In1.Cu");
    let pad_ps: Vec<(String, String)> = pad.get("padstack").unwrap().all("layer").map(|l| (l.arg(0), l.get("shape").unwrap().arg(0))).collect();
    assert_eq!(pad_ps, [("In2.Cu".into(), "circle".into()), ("In1.Cu".into(), "rect".into()), ("B.Cu".into(), "circle".into())]);

    // 2. Leaving In2.Cu out counts partial losses on the zone and pad, drops all In2.Cu items, and leaves 0 refs to In2.Cu.
    let mut omit_rows = swapped.layer_plan.rows.clone();
    for r in &mut omit_rows {
        r.target = if r.source == "In2.Cu" { None } else { Some(r.source.clone()) };
    }
    let omitted = appended_with_layers(board, "rich", &own_4, None, None, None, None, Some((&omit_rows, true))).unwrap();
    let loss = &omitted.layers_omitted[0];
    assert_eq!(loss.zones_trimmed, 1);
    assert_eq!(loss.pads_trimmed, 1);
    assert!(loss.summary().contains("1 zone loses this layer"), "{}", loss.summary());
    assert!(loss.summary().contains("1 pad loses this layer"), "{}", loss.summary());
    let om = sexpr::parse(&omitted.clip).unwrap();
    assert!(leftover_mapped_layers(&om, &omit_rows).is_empty(), "leftover: {:?}", leftover_mapped_layers(&om, &omit_rows));
}

#[test]
#[ignore = "requires KICAD_TEST_PADSTACK_BOARD and the real Blood library"]
fn padstacks_complex_swap_inner_layers_and_dump_for_174_comparison() {
    let inc_path = std::env::var("KICAD_TEST_PADSTACK_BOARD").expect("set KICAD_TEST_PADSTACK_BOARD");
    let inc_txt = std::fs::read_to_string(&inc_path).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let open_path = dir.path().join("open_padstacks.kicad_pcb");
    let open_txt = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal "Top Layer")
		(4 "In1.Cu" signal "Inner 2")
		(6 "In2.Cu" signal "Inner 1")
		(2 "B.Cu" signal "Bottom Layer")
		(13 "F.Paste" user "Top Paste")
		(15 "B.Paste" user "Bottom Paste")
		(5 "F.SilkS" user "Top Overlay")
		(7 "B.SilkS" user "Bottom Overlay")
		(1 "F.Mask" user "Top Solder")
		(3 "B.Mask" user "Bottom Solder")
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(embedded_fonts no)
)"#;
    std::fs::write(&open_path, open_txt).unwrap();
    let mut doc = Document::open(&open_path).unwrap();
    let got = appended_for(&inc_txt, "padstacks", &doc.section("layers").unwrap(), None, None, None, None).unwrap();
    assert!(got.layer_plan.needs_prompt);
    let target_of = |src: &str| got.layer_plan.rows.iter().find(|r| r.source == src).unwrap().target.as_deref();
    assert_eq!(target_of("In1.Cu"), Some("In2.Cu"));
    assert_eq!(target_of("In2.Cu"), Some("In1.Cu"));
    doc.apply(&Edit::Paste { text: got.clip, from: [0., 0.], to: [0., 0.], numbers: None }).unwrap();
    doc.save().unwrap();
    if let Ok(out_file) = std::env::var("KICAD_TEST_PADSTACK_OUT") {
        std::fs::copy(&open_path, &out_file).unwrap();
    }
}

#[test]
fn layer_remap_enforces_174_parser_invariants_and_counts_all_nine_cases() {
    let mk_rows = |pairs: &[(&str, Option<&str>)]| -> Vec<LayerMapRow> {
        pairs
            .iter()
            .map(|(s, t)| LayerMapRow {
                source: (*s).into(),
                source_alias: String::new(),
                copper: s.ends_with(".Cu"),
                auto_target: (*s).into(),
                target: t.map(str::to_owned),
                is_new: false,
                alias_differs: false,
            })
            .collect()
    };
    let run = |item: &str, pairs: &[(&str, Option<&str>)]| -> (Vec<String>, Vec<String>, String, Vec<String>) {
        let rows = mk_rows(pairs);
        let board = format!(
            r#"(kicad_pcb (version 20261031)
                (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (8 "In3.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (1 "F.Mask" user) (3 "B.Mask" user) (39 "User.1" user))
                {item}
            )"#
        );
        let items = parse_append_items(&board);
        let losses: Vec<String> = count_layer_losses(&items, &rows).into_iter().map(|l| l.summary()).collect();
        let notes = count_remap_effects(&items, &rows);
        let mut clip = Clip::parse(&board).unwrap();
        append_layers::apply_layer_map(&mut clip, &rows, true);
        let out = clip.items.iter().map(|i| i.compact()).collect::<Vec<_>>().join(" ");
        let root = list("kicad_pcb", clip.items);
        let leftover = leftover_mapped_layers(&root, &rows);
        (losses, notes, out, leftover)
    };

    // 1a. Backdrill / tertiary_drill with end layer left out -> dropped & counted.
    let (losses, _, out, leftover) = run(
        r#"(via (at 0 0) (layers "F.Cu" "B.Cu") (uuid "10000000-0000-4000-8000-000000000001") (backdrill (size 0.5) (layers "B.Cu" "In2.Cu")) (tertiary_drill (size 0.4) (layers "F.Cu" "In2.Cu")))"#,
        &[("In2.Cu", None)],
    );
    assert_eq!(losses, ["In2.Cu: 2 backdrills left out"]);
    assert!(!out.contains("backdrill") && !out.contains("tertiary_drill"), "{out}");
    assert!(leftover.is_empty(), "{leftover:?}");

    // 1b. Backdrill with inner layers swapped -> ordered pair preserved ("B.Cu" "In1.Cu").
    let (_, _, out, _) = run(
        r#"(via (at 0 0) (layers "F.Cu" "B.Cu") (uuid "10000000-0000-4000-8000-000000000002") (backdrill (size 0.5) (layers "B.Cu" "In2.Cu")))"#,
        &[("In1.Cu", Some("In2.Cu")), ("In2.Cu", Some("In1.Cu"))],
    );
    assert!(out.contains(r#"(backdrill (size 0.5) (layers "B.Cu" "In1.Cu"))"#), "{out}");

    // 1c. Backdrill with start & end mapped to same layer -> dropped & noted.
    let (_, notes, out, _) = run(
        r#"(via (at 0 0) (layers "F.Cu" "B.Cu") (uuid "10000000-0000-4000-8000-000000000003") (backdrill (size 0.5) (layers "B.Cu" "In2.Cu")))"#,
        &[("B.Cu", Some("B.Cu")), ("In2.Cu", Some("B.Cu"))],
    );
    assert_eq!(notes, ["1 backdrill left out (start and end mapped to same layer)"]);
    assert!(!out.contains("backdrill"), "{out}");

    // 2. Track & arc with mask opening when copper is left out -> dropped & counted.
    let (losses, _, out, leftover) = run(
        r#"(segment (start 0 0) (end 1 1) (layers "F.Cu" "F.Mask") (solder_mask_margin 0.1) (uuid "10000000-0000-4000-8000-000000000004"))"#,
        &[("F.Cu", None)],
    );
    assert_eq!(losses, ["F.Cu: 1 track left out"]);
    assert!(out.is_empty(), "{out}");
    assert!(leftover.is_empty());

    // 3. Track with mask opening when F.Cu mapped to In1.Cu or B.Cu -> drops F.Mask + solder_mask_margin & notes it.
    for dst in ["In1.Cu", "B.Cu"] {
        let (_, notes, out, _) = run(
            r#"(segment (start 0 0) (end 1 1) (layers "F.Cu" "F.Mask") (solder_mask_margin 0.1) (uuid "10000000-0000-4000-8000-000000000005"))"#,
            &[("F.Cu", Some(dst))],
        );
        assert_eq!(notes, ["1 track loses its mask opening"]);
        assert!(out.contains(&format!(r#"(layer "{dst}")"#)), "{out}");
        assert!(!out.contains("F.Mask") && !out.contains("solder_mask_margin"), "{out}");
    }

    // 4 & 5. Footprint stackup (all layers mapped; dropped if odd/non-contiguous) + private_layers.
    let (_, _, out, leftover) = run(
        r#"(footprint "X" (layer "F.Cu") (uuid "10000000-0000-4000-8000-000000000006") (stackup (layer "F.Cu") (layer "In1.Cu") (layer "In2.Cu") (layer "B.Cu")) (private_layers "In1.Cu"))"#,
        &[("In1.Cu", Some("In2.Cu")), ("In2.Cu", Some("In1.Cu")), ("F.Cu", Some("F.Cu")), ("B.Cu", Some("B.Cu"))],
    );
    assert!(out.contains(r#"(stackup (layer "F.Cu") (layer "In1.Cu") (layer "In2.Cu") (layer "B.Cu"))"#), "{out}");
    assert!(out.contains(r#"(private_layers "In2.Cu")"#), "{out}");
    assert!(leftover.is_empty(), "{leftover:?}");

    let (losses, _, out, leftover) = run(
        r#"(footprint "X" (layer "F.Cu") (uuid "10000000-0000-4000-8000-000000000007") (stackup (layer "F.Cu") (layer "In1.Cu") (layer "In2.Cu") (layer "B.Cu")) (private_layers "User.1"))"#,
        &[("In1.Cu", None), ("User.1", None)],
    );
    assert!(losses.iter().any(|s| s == "In1.Cu: 1 footprint stackup left out"), "{losses:?}");
    assert!(losses.iter().any(|s| s == "User.1: 1 private layer list loses this layer"), "{losses:?}");
    assert!(!out.contains("stackup") && !out.contains("private_layers"), "{out}");
    assert!(leftover.is_empty(), "{leftover:?}");

    // Footprint stackup shrinking from 4 -> 2 copper layers stays valid and reports loss on both omitted layers.
    let (losses, _, out, leftover) = run(
        r#"(footprint "X" (layer "F.Cu") (uuid "10000000-0000-4000-8000-000000000012") (stackup (layer "F.Cu") (layer "In1.Cu") (layer "In2.Cu") (layer "B.Cu")))"#,
        &[("In1.Cu", None), ("In2.Cu", None)],
    );
    assert_eq!(
        losses,
        [
            "In1.Cu: 1 footprint stackup loses this layer",
            "In2.Cu: 1 footprint stackup loses this layer",
        ]
    );
    assert!(out.contains(r#"(stackup (layer "F.Cu") (layer "B.Cu"))"#), "{out}");
    assert!(leftover.is_empty(), "{leftover:?}");

    // 6. Track on F.Cu + F.Mask with F.Mask left out -> stays on F.Cu, says "1 track loses its mask opening".
    let (losses, _, out, leftover) = run(
        r#"(segment (start 0 0) (end 1 1) (layers "F.Cu" "F.Mask") (solder_mask_margin 0.1) (uuid "10000000-0000-4000-8000-000000000008"))"#,
        &[("F.Mask", None)],
    );
    assert_eq!(losses, ["F.Mask: 1 track loses its mask opening"]);
    assert!(out.contains(r#"(layer "F.Cu")"#) && !out.contains("F.Mask") && !out.contains("solder_mask_margin"), "{out}");
    assert!(leftover.is_empty());

    // 7. gr_line on F.Cu + F.Mask with F.Cu left out -> dropped & counted as 1 graphic left out.
    let (losses, _, out, leftover) = run(
        r#"(gr_line (start 0 0) (end 1 1) (layers "F.Cu" "F.Mask") (uuid "10000000-0000-4000-8000-000000000009"))"#,
        &[("F.Cu", None)],
    );
    assert_eq!(losses, ["F.Cu: 1 graphic left out"]);
    assert!(out.is_empty(), "{out}");
    assert!(leftover.is_empty());

    // 8. Reference/Value on left-out F.SilkS -> kept & reported ("1 field stays on F.SilkS").
    let (losses, _, out, _) = run(
        r#"(footprint "X" (layer "F.Cu") (uuid "10000000-0000-4000-8000-000000000010") (property "Reference" "U1" (layer "F.SilkS")))"#,
        &[("F.SilkS", None)],
    );
    assert_eq!(losses, ["F.SilkS: 1 field stays on F.SilkS"]);
    assert!(out.contains(r#"(property "Reference" "U1" (layer "F.SilkS"))"#), "{out}");

    // 9. Pad whose only layer is left out -> dropped & counted ("1 pad left out").
    let (losses, _, out, leftover) = run(
        r#"(footprint "X" (layer "F.Cu") (uuid "10000000-0000-4000-8000-000000000011") (pad "1" smd rect (layers "In1.Cu")))"#,
        &[("In1.Cu", None)],
    );
    assert_eq!(losses, ["In1.Cu: 1 pad left out"]);
    assert!(!out.contains("(pad "), "{out}");
    assert!(leftover.is_empty());
}

#[test]
#[ignore = "requires KICAD_TEST_BACKDRILL_BOARD and the real Blood library"]
fn backdrill_swap_and_leave_out_boards_for_174_load_check() {
    let inc_path = std::env::var("KICAD_TEST_BACKDRILL_BOARD").expect("set KICAD_TEST_BACKDRILL_BOARD");
    let inc_txt = std::fs::read_to_string(&inc_path).unwrap();
    let out_dir = std::path::PathBuf::from(std::env::var("KICAD_TEST_BACKDRILL_OUT_DIR").expect("set KICAD_TEST_BACKDRILL_OUT_DIR"));
    std::fs::create_dir_all(&out_dir).unwrap();

    // Give the incoming 10-layer backdrill board custom aliases on In3.Cu/In6.Cu (which its backdrills
    // and tertiary_drills actually end on) so auto-match swaps them.
    let inc_aliased = inc_txt
        .replacen(r#"(8 "In3.Cu" signal)"#, r#"(8 "In3.Cu" signal "L3_BD")"#, 1)
        .replacen(r#"(14 "In6.Cu" signal)"#, r#"(14 "In6.Cu" signal "L6_BD")"#, 1);
    std::fs::write(out_dir.join("inc_backdrill_aliased.kicad_pcb"), &inc_aliased).unwrap();

    let open_10_swapped = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(4 "In1.Cu" signal)
		(6 "In2.Cu" signal)
		(8 "In3.Cu" signal "L6_BD")
		(10 "In4.Cu" signal)
		(12 "In5.Cu" signal)
		(14 "In6.Cu" signal "L3_BD")
		(16 "In7.Cu" signal)
		(18 "In8.Cu" signal)
		(2 "B.Cu" signal)
		(5 "F.SilkS" user "F.Silkscreen")
		(7 "B.SilkS" user "B.Silkscreen")
		(1 "F.Mask" user)
		(3 "B.Mask" user)
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(embedded_fonts no)
)"#;

    // 1. Swap In3.Cu <-> In6.Cu by name on backdrill.kicad_pcb.
    let p_swap = out_dir.join("blood_backdrill_swapped.kicad_pcb");
    std::fs::write(&p_swap, open_10_swapped).unwrap();
    let mut doc = Document::open(&p_swap).unwrap();
    let got = appended_for(&inc_aliased, "backdrill", &doc.section("layers").unwrap(), None, None, None, None).unwrap();
    assert_eq!(got.layer_plan.rows.iter().find(|r| r.source == "In3.Cu").unwrap().target.as_deref(), Some("In6.Cu"));
    assert_eq!(got.layer_plan.rows.iter().find(|r| r.source == "In6.Cu").unwrap().target.as_deref(), Some("In3.Cu"));
    doc.apply(&Edit::Paste { text: got.clip, from: [0., 0.], to: [0., 0.], numbers: None }).unwrap();
    doc.save().unwrap();

    // 2. Leave out In3.Cu on backdrill.kicad_pcb (drops the 3 backdrills/tertiary_drills ending on In3.Cu).
    let p_omit = out_dir.join("blood_backdrill_omit_in3.kicad_pcb");
    std::fs::write(&p_omit, open_10_swapped).unwrap();
    let mut doc2 = Document::open(&p_omit).unwrap();
    let plan2 = plan_append_layers(&inc_aliased, "backdrill", &doc2.section("layers").unwrap()).unwrap();
    let mut rows2 = plan2.rows.clone();
    for r in &mut rows2 {
        r.target = if r.source == "In3.Cu" { None } else { Some(r.source.clone()) };
    }
    let got2 = appended_with_layers(&inc_aliased, "backdrill", &doc2.section("layers").unwrap(), None, None, None, None, Some((&rows2, true))).unwrap();
    assert_eq!(got2.layers_omitted[0].backdrills, 3);
    doc2.apply(&Edit::Paste { text: got2.clip, from: [0., 0.], to: [0., 0.], numbers: None }).unwrap();
    doc2.save().unwrap();

    // 3. Leave out F.SilkS on an open board that does NOT even declare F.SilkS (checks Reference staying on F.SilkS loads in 17.4).
    let open_no_silk = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(4 "In1.Cu" signal)
		(6 "In2.Cu" signal)
		(2 "B.Cu" signal)
		(1 "F.Mask" user)
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(embedded_fonts no)
)"#;
    let inc_edge = r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6) (legacy_teardrops no))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(4 "In1.Cu" signal)
		(6 "In2.Cu" signal)
		(2 "B.Cu" signal)
		(5 "F.SilkS" user "F.Silkscreen")
		(1 "F.Mask" user)
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(segment (start 0 0) (end 5 0) (width 0.25) (layers "F.Cu" "F.Mask") (solder_mask_margin 0.1) (net "N1") (uuid "90000000-0000-4000-8000-000000000001"))
	(footprint "R:R1" (layer "F.Cu") (uuid "90000000-0000-4000-8000-000000000002")
		(transform (translate 10 10) (rotate 0) (scale 1 1))
		(property "Reference" "R1" (at 0 -2 0) (layer "F.SilkS") (uuid "90000000-0000-4000-8000-000000000003"))
		(pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu" "F.Mask") (net "N1") (uuid "90000000-0000-4000-8000-000000000004"))
		(pad "2" smd rect (at 2 0) (size 1 1) (layers "In2.Cu") (net "N1") (uuid "90000000-0000-4000-8000-000000000005"))
	)
	(embedded_fonts no)
)"#;
    let p_edge = out_dir.join("blood_leave_out_edge.kicad_pcb");
    std::fs::write(&p_edge, open_no_silk).unwrap();
    let mut doc3 = Document::open(&p_edge).unwrap();
    let plan3 = plan_append_layers(inc_edge, "edge", &doc3.section("layers").unwrap()).unwrap();
    let mut rows3 = plan3.rows.clone();
    for r in &mut rows3 {
        r.target = match r.source.as_str() {
            "F.SilkS" | "In2.Cu" => None,
            "F.Cu" => Some("In1.Cu".into()),
            other => Some(other.into()),
        };
    }
    let got3 = appended_with_layers(inc_edge, "edge", &doc3.section("layers").unwrap(), None, None, None, None, Some((&rows3, true))).unwrap();
    assert!(got3.remap_notes.contains(&"1 track loses its mask opening".into()), "{:?}", got3.remap_notes);
    doc3.apply(&Edit::Paste { text: got3.clip, from: [0., 0.], to: [0., 0.], numbers: None }).unwrap();
    doc3.save().unwrap();
}

#[test]
fn design_block_place_options_group_locked_single_and_inner_group() {
    let layers = sexpr::parse(
        r#"(layers
            (0 "F.Cu" signal)
            (31 "B.Cu" signal)
            (37 "F.SilkS" user)
            (44 "Edge.Cuts" user)
        )"#,
    )
    .unwrap();
    let u_fp1 = "a1000000-0000-4000-8000-000000000001";
    let u_t1 = "a1000000-0000-4000-8000-000000000002";
    let u_t2 = "a1000000-0000-4000-8000-000000000003";
    let u_ig = "a1000000-0000-4000-8000-000000000004";
    let block_pcb = format!(
        r#"(kicad_pcb
            (version 20260206)
            (generator "pcbnew")
            (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (37 "F.SilkS" user))
            (net 0 "")
            (net 1 "VIN")
            (footprint "R:R_0603" (layer "F.Cu") (at 10 10) (uuid "{u_fp1}")
                (property "Reference" "R1" (at 0 -1 0) (layer "F.SilkS") (uuid "a1000000-0000-4000-8000-000000000011"))
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "VIN") (uuid "a1000000-0000-4000-8000-000000000012"))
            )
            (segment (start 10 10) (end 15 10) (width 0.25) (layer "F.Cu") (net 1) (uuid "{u_t1}"))
            (segment (start 15 10) (end 20 10) (width 0.25) (layer "F.Cu") (net 1) (locked yes) (uuid "{u_t2}"))
            (group "InnerG" (uuid "{u_ig}") (members "{u_fp1}" "{u_t1}"))
        )"#
    );

    // 1. place_as_group = true: outer group wraps [InnerG, u_t2] (fp1 & t1 stay inside InnerG),
    //    inherits locked from u_t2, attaches (lib_id ...), and sets undo_label + select_group.
    let opts_grp = AppendBoardOptions::design_block("MyLib:RegBlock".into(), true);
    let got_grp = appended_with_options(
        &block_pcb,
        "RegBlock",
        &layers,
        None,
        None,
        None,
        None,
        None,
        &opts_grp,
    )
    .unwrap();
    let tree_grp = sexpr::parse(&got_grp.clip).unwrap();
    assert_eq!(tree_grp.get("appended_undo_label").map(|n| n.arg(0)).as_deref(), Some("Place Design Block"));
    let sel_u = tree_grp.get("appended_select_group").map(|n| n.arg(0)).expect("select_group note");
    let outer = tree_grp
        .all("group")
        .find(|g| g.arg(0) == "RegBlock")
        .expect("outer design block group");
    assert_eq!(outer.get("uuid").map(|u| u.arg(0)).as_deref(), Some(sel_u.as_str()));
    assert!(outer.flag("locked"), "outer group must inherit locked from locked top-level track");
    assert_eq!(
        outer.get("lib_id").map(|n| n.arg(0)).as_deref(),
        Some("MyLib:RegBlock")
    );
    let outer_members: Vec<String> = outer
        .get("members")
        .unwrap()
        .items()
        .iter()
        .skip(1)
        .map(|m| m.text().to_owned())
        .collect();
    assert_eq!(outer_members.len(), 2, "only InnerG and u_t2 are top-level");
    assert!(outer_members.contains(&u_ig.to_string()));
    assert!(outer_members.contains(&u_t2.to_string()));
    assert!(!outer_members.contains(&u_fp1.to_string()));

    // 2. place_as_group = false: no outer group, no select_group, InnerG kept.
    let opts_nogrp = AppendBoardOptions::design_block("MyLib:RegBlock".into(), false);
    let got_nogrp = appended_with_options(
        &block_pcb,
        "RegBlock",
        &layers,
        None,
        None,
        None,
        None,
        None,
        &opts_nogrp,
    )
    .unwrap();
    let tree_nogrp = sexpr::parse(&got_nogrp.clip).unwrap();
    assert_eq!(tree_nogrp.all("group").count(), 1, "only InnerG should exist");
    assert!(tree_nogrp.get("appended_select_group").is_none());
    assert_eq!(tree_nogrp.get("appended_undo_label").map(|n| n.arg(0)).as_deref(), Some("Place Design Block"));

    // 3. Single top-level item (1 inner group containing 2 items): < 2 top-level -> no outer group or link.
    let single_top_pcb = format!(
        r#"(kicad_pcb
            (version 20260206)
            (generator "pcbnew")
            (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (37 "F.SilkS" user))
            (net 0 "")
            (segment (start 10 10) (end 15 10) (width 0.25) (layer "F.Cu") (net 0) (uuid "{u_t1}"))
            (segment (start 15 10) (end 20 10) (width 0.25) (layer "F.Cu") (net 0) (uuid "{u_t2}"))
            (group "OnlyInner" (uuid "{u_ig}") (members "{u_t1}" "{u_t2}"))
        )"#
    );
    let got_single = appended_with_options(
        &single_top_pcb,
        "SingleBlock",
        &layers,
        None,
        None,
        None,
        None,
        None,
        &opts_grp,
    )
    .unwrap();
    let tree_single = sexpr::parse(&got_single.clip).unwrap();
    assert_eq!(tree_single.all("group").count(), 1, "< 2 top-level items must not wrap in an outer group");
    assert!(tree_single.all("group").next().unwrap().get("lib_id").is_none());
    assert!(tree_single.get("appended_select_group").is_none());
}

#[test]
#[ignore = "requires libkicad_blood.so"]
fn real_engine_place_board_design_block_group_repeat_uuids_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let open_pcb = r#"(kicad_pcb
  (version 20260206)
  (generator "pcbnew")
  (generator_version "10.99")
  (general (thickness 1.6) (legacy_teardrops no))
  (paper "A4")
  (layers
    (0 "F.Cu" signal)
    (31 "B.Cu" signal)
    (37 "F.SilkS" user)
    (44 "Edge.Cuts" user)
  )
  (setup (pad_to_mask_clearance 0))
)"#;
    let p_open = dir.path().join("target.kicad_pcb");
    std::fs::write(&p_open, open_pcb).unwrap();

    let u_fp1 = "b1000000-0000-4000-8000-000000000001";
    let u_t1 = "b1000000-0000-4000-8000-000000000002";
    let u_t2 = "b1000000-0000-4000-8000-000000000003";
    let u_ig = "b1000000-0000-4000-8000-000000000004";
    let block_pcb = format!(
        r#"(kicad_pcb
  (version 20260206)
  (generator "pcbnew")
  (generator_version "10.99")
  (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (net 1 "VIN")
  (footprint "R:R_0603" (layer "F.Cu") (at 10 10) (uuid "{u_fp1}")
    (property "Reference" "R1" (at 0 -1 0) (layer "F.SilkS") (uuid "b1000000-0000-4000-8000-000000000011"))
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "VIN") (uuid "b1000000-0000-4000-8000-000000000012"))
  )
  (segment (start 10 10) (end 15 10) (width 0.25) (layer "F.Cu") (net 1) (uuid "{u_t1}"))
  (segment (start 15 10) (end 20 10) (width 0.25) (layer "F.Cu") (net 1) (locked yes) (uuid "{u_t2}"))
  (group "InnerG" (uuid "{u_ig}") (members "{u_fp1}" "{u_t1}"))
)"#
    );

    let mut doc = Document::open_shared(&p_open).unwrap();
    let opts = AppendBoardOptions::design_block("MyLib:RegBlock".into(), true);

    // 1st placement
    let got1 = appended_with_options(&block_pcb, "RegBlock", &doc.section("layers").unwrap(), None, None, None, None, None, &opts).unwrap();
    let made1 = doc.apply(&Edit::Paste { text: got1.clip, from: [0., 0.], to: [10., 10.], numbers: None }).unwrap();
    assert_eq!(made1.len(), 1, "placement with place_as_group must select the newly created outer group");
    assert_eq!(doc.kind(made1[0]).unwrap().0, "group");

    // 2nd placement (repeat)
    let got2 = appended_with_options(&block_pcb, "RegBlock", &doc.section("layers").unwrap(), None, None, None, None, None, &opts).unwrap();
    let made2 = doc.apply(&Edit::Paste { text: got2.clip, from: [0., 0.], to: [40., 10.], numbers: None }).unwrap();
    assert_eq!(made2.len(), 1);
    assert_ne!(made1[0], made2[0]);

    // Check zero duplicate UUIDs across the entire board, and both outer groups carry (lib_id ...) + locked.
    let text2 = doc.text().unwrap();
    let tree2 = sexpr::parse(&text2).unwrap();
    let mut seen_uuids = std::collections::HashSet::new();
    fn collect_uuids(n: &sexpr::Sexpr, seen: &mut std::collections::HashSet<String>) {
        if n.key() == "uuid" {
            let u = n.arg(0).to_lowercase();
            assert!(seen.insert(u.clone()), "duplicate UUID found after repeated placement: {u}");
        } else if let sexpr::Sexpr::List(children) = n {
            for c in children {
                collect_uuids(c, seen);
            }
        }
    }
    collect_uuids(&tree2, &mut seen_uuids);
    let outer_groups: Vec<_> = tree2.all("group").filter(|g| g.arg(0) == "RegBlock").collect();
    assert_eq!(outer_groups.len(), 2);
    for g in &outer_groups {
        assert!(g.flag("locked"));
        assert_eq!(g.get("lib_id").map(|n| n.arg(0)).as_deref(), Some("MyLib:RegBlock"));
    }
    assert_eq!(tree2.all("group").filter(|g| g.arg(0) == "InnerG").count(), 2);
    assert_eq!(tree2.all("footprint").count(), 2);
    assert_eq!(tree2.all("segment").count(), 4);

    // 1st undo removes ONLY the 2nd placement
    doc.undo().unwrap();
    let tree_u1 = sexpr::parse(&doc.text().unwrap()).unwrap();
    assert_eq!(tree_u1.all("footprint").count(), 1);
    assert_eq!(tree_u1.all("segment").count(), 2);
    assert_eq!(tree_u1.all("group").count(), 2); // 1 outer + 1 inner

    // 2nd undo removes the 1st placement completely
    doc.undo().unwrap();
    let tree_u2 = sexpr::parse(&doc.text().unwrap()).unwrap();
    assert_eq!(tree_u2.all("footprint").count(), 0);
    assert_eq!(tree_u2.all("segment").count(), 0);
    assert_eq!(tree_u2.all("group").count(), 0);
}

#[test]
#[ignore = "requires libkicad_blood.so"]
fn real_engine_design_block_keeps_free_schematic_links_and_zone_names_and_restores_after_delete() {
    let dir = tempfile::tempdir().unwrap();
    let open_pcb = r#"(kicad_pcb
  (version 20260206)
  (generator "pcbnew")
  (generator_version "10.99")
  (general (thickness 1.6) (legacy_teardrops no))
  (paper "A4")
  (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (37 "F.SilkS" user) (44 "Edge.Cuts" user))
  (setup (pad_to_mask_clearance 0))
)"#;
    let p_open = dir.path().join("links_zones.kicad_pcb");
    std::fs::write(&p_open, open_pcb).unwrap();

    let orig_path = "/11111111-1111-4111-8111-111111111111/22222222-2222-4222-8222-222222222222";
    let block_pcb = format!(
        r#"(kicad_pcb
  (version 20260206)
  (generator "pcbnew")
  (generator_version "10.99")
  (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (37 "F.SilkS" user))
  (footprint "R:R_0603" (layer "F.Cu") (at 10 10) (uuid "f1000000-0000-4000-8000-000000000001")
    (property "Reference" "R1" (at 0 -1 0) (layer "F.SilkS") (uuid "f1000000-0000-4000-8000-000000000011"))
    (path "{orig_path}")
    (sheetname "Power")
    (sheetfile "power.kicad_sch")
    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "GND") (uuid "f1000000-0000-4000-8000-000000000012"))
  )
  (zone (net "GND") (layer "B.Cu") (name "GND_POUR") (uuid "f1000000-0000-4000-8000-000000000002")
    (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2)
    (fill (thermal_gap 0.2) (thermal_bridge_width 0.2))
    (polygon (pts (xy 8 8) (xy 14 8) (xy 14 14) (xy 8 14)))
  )
)"#
    );

    let mut doc = Document::open_shared(&p_open).unwrap();
    let opts = AppendBoardOptions::design_block("MyLib:ZoneBlk".into(), true);

    // 1. 1st placement: link is free on this board -> kept (matches live KiCad 17.4); zone name kept.
    let got1 = appended_with_options(&block_pcb, "ZoneBlk", &doc.section("layers").unwrap(), None, None, None, None, None, &opts).unwrap();
    doc.apply(&Edit::Paste { text: got1.clip, from: [0., 0.], to: [10., 10.], numbers: None }).unwrap();
    let t1 = sexpr::parse(&doc.text().unwrap()).unwrap();
    let fp1 = t1.all("footprint").next().unwrap();
    assert_eq!(fp1.get("path").map(|n| n.arg(0)).as_deref(), Some(orig_path));
    assert_eq!(fp1.get("sheetname").map(|n| n.arg(0)).as_deref(), Some("Power"));
    assert_eq!(fp1.get("sheetfile").map(|n| n.arg(0)).as_deref(), Some("power.kicad_sch"));
    let znames1: Vec<String> = t1.all("zone").filter_map(|z| z.get("name").map(|n| n.arg(0))).collect();
    assert_eq!(znames1, vec!["GND_POUR"]);

    // 2. 2nd placement: link already taken -> dropped on 2nd copy (deliberate difference from 17.4);
    //    zone name kept on both copies (matches 17.4 so zone-name rules still match).
    let got2 = appended_with_options(&block_pcb, "ZoneBlk", &doc.section("layers").unwrap(), None, None, None, None, None, &opts).unwrap();
    doc.apply(&Edit::Paste { text: got2.clip, from: [0., 0.], to: [30., 10.], numbers: None }).unwrap();
    let t2 = sexpr::parse(&doc.text().unwrap()).unwrap();
    let with_link = t2.all("footprint").filter(|f| f.get("path").is_some()).count();
    let without_link = t2.all("footprint").filter(|f| f.get("path").is_none()).count();
    assert_eq!((with_link, without_link), (1, 1), "1st copy keeps link, 2nd drops duplicate link");
    let znames2: Vec<String> = t2.all("zone").filter_map(|z| z.get("name").map(|n| n.arg(0))).collect();
    assert_eq!(znames2, vec!["GND_POUR", "GND_POUR"]);

    // 3. Delete all placed items (undo both) and place again: link is free again and comes back!
    doc.undo().unwrap();
    doc.undo().unwrap();
    assert_eq!(sexpr::parse(&doc.text().unwrap()).unwrap().all("footprint").count(), 0);
    let got3 = appended_with_options(&block_pcb, "ZoneBlk", &doc.section("layers").unwrap(), None, None, None, None, None, &opts).unwrap();
    doc.apply(&Edit::Paste { text: got3.clip, from: [0., 0.], to: [20., 10.], numbers: None }).unwrap();
    let t3 = sexpr::parse(&doc.text().unwrap()).unwrap();
    let fp3 = t3.all("footprint").next().unwrap();
    assert_eq!(fp3.get("path").map(|n| n.arg(0)).as_deref(), Some(orig_path), "placing after delete restores schematic link");
    assert_eq!(fp3.get("sheetname").map(|n| n.arg(0)).as_deref(), Some("Power"));
    assert_eq!(fp3.get("sheetfile").map(|n| n.arg(0)).as_deref(), Some("power.kicad_sch"));
}

#[test]
fn plain_append_board_honors_place_as_group_undo_label_and_selection() {
    let layers = sexpr::parse(
        r#"(layers
            (0 "F.Cu" signal)
            (31 "B.Cu" signal)
            (37 "F.SilkS" user)
            (44 "Edge.Cuts" user)
        )"#,
    )
    .unwrap();
    let two_items = r#"(kicad_pcb
        (version 20260206)
        (generator "pcbnew")
        (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (37 "F.SilkS" user))
        (segment (start 0 0) (end 5 0) (width 0.25) (layer "F.Cu") (net "N1") (uuid "e1000000-0000-4000-8000-000000000001"))
        (segment (start 5 0) (end 10 0) (width 0.25) (layer "F.Cu") (net "N1") (locked yes) (uuid "e1000000-0000-4000-8000-000000000002"))
    )"#;

    // 1. place_as_group = true: outer group named after file stem, NO lib_id, locked inherited,
    //    undo_label = "Append Board", select_group = outer group UUID.
    let got_on = appended_with_options(
        two_items,
        "subboard",
        &layers,
        None,
        None,
        None,
        None,
        None,
        &AppendBoardOptions::plain_with_group(true),
    )
    .unwrap();
    let tree_on = sexpr::parse(&got_on.clip).unwrap();
    assert_eq!(tree_on.get("appended_undo_label").map(|n| n.arg(0)).as_deref(), Some("Append Board"));
    let sel_u = tree_on.get("appended_select_group").map(|n| n.arg(0)).expect("select_group");
    let grp = tree_on.all("group").next().expect("outer group");
    assert_eq!(grp.arg(0), "subboard");
    assert_eq!(grp.get("uuid").map(|u| u.arg(0)).as_deref(), Some(sel_u.as_str()));
    assert!(grp.get("lib_id").is_none(), "plain Append Board must NOT attach lib_id");
    assert!(grp.flag("locked"), "outer group must inherit locked");

    // 2. place_as_group = false: NO outer group, NO select_group, undo_label still "Append Board".
    let got_off = appended_with_options(
        two_items,
        "subboard",
        &layers,
        None,
        None,
        None,
        None,
        None,
        &AppendBoardOptions::plain_with_group(false),
    )
    .unwrap();
    let tree_off = sexpr::parse(&got_off.clip).unwrap();
    assert_eq!(tree_off.get("appended_undo_label").map(|n| n.arg(0)).as_deref(), Some("Append Board"));
    assert!(tree_off.get("appended_select_group").is_none());
    assert_eq!(tree_off.all("group").count(), 0);

    // 3. Single item only (< 2 top-level) with place_as_group = true: NO group.
    let one_item = r#"(kicad_pcb
        (version 20260206)
        (generator "pcbnew")
        (layers (0 "F.Cu" signal) (31 "B.Cu" signal))
        (segment (start 0 0) (end 5 0) (width 0.25) (layer "F.Cu") (net "N1") (uuid "e1000000-0000-4000-8000-000000000003"))
    )"#;
    let got_one = appended_with_options(
        one_item,
        "one_seg",
        &layers,
        None,
        None,
        None,
        None,
        None,
        &AppendBoardOptions::plain_with_group(true),
    )
    .unwrap();
    let tree_one = sexpr::parse(&got_one.clip).unwrap();
    assert_eq!(tree_one.all("group").count(), 0);
    assert!(tree_one.get("appended_select_group").is_none());
}
