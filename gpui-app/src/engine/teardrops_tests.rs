use super::*;
use crate::engine::Class;

fn node(text: &str) -> Sexpr {
    sexpr::parse(text).unwrap()
}

#[test]
fn a_missing_bracket_ends_no_list_early() {
    let of = |text: &'static str| children(text.as_bytes()).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>();
    let via = "(via (teardrops (curved_edges no)filter_ratio 0.9) (enabled yes)) (net 1))";
    assert_eq!(of("(kicad_pcb (via (teardrops (curved_edges no)filter_ratio 0.9) (enabled yes)) (net 1)) (zone \"(\"))"), [via, "(zone \"(\")"]);
    // Anywhere else it is a word.
    assert_eq!(of("(kicad_pcb (custom (x)filter_ratio 1) (zone))"), ["(custom (x)filter_ratio 1)", "(zone)"]);
}

#[test]
fn settings_are_written_as_kicad_does() {
    let mut via = node(r#"(via (at 1 1) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "A") (uuid "a"))"#);
    assert_eq!(properties(&via), [("Teardrops".into(), "no".into())]);
    assert!(set(&mut via, "Teardrops", "yes").unwrap());
    assert!(set(&mut via, "Teardrop best length", "40 %").unwrap());
    assert!(set(&mut via, "Teardrop maximum length", "0.7").unwrap());
    assert!(set(&mut via, "Teardrop best width", "120").is_err() && !set(&mut via, "Width", "1").unwrap());
    assert_eq!(
        via.compact(),
        r#"(via (at 1 1) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (teardrops (best_length_ratio 0.4) (max_length 0.7) (best_width_ratio 1) (max_width 2) (curved_edges no) (filter_ratio 0.9) (enabled yes) (allow_two_segments yes) (prefer_zone_connections yes)) (net "A") (uuid "a"))"#
    );
    assert_eq!(properties(&via).len(), 8);
    let read = Style::read(&via);
    assert_eq!(read, Style { on: true, length: 0.4, longest: 0.7, ..Style::default() });
    Style::default().write(&mut via);
    assert!(via.get("teardrops").is_none());
}

#[test]
fn a_file_is_read_list_by_list() {
    let text = br#"(kicad_pcb (version 1) (zone (net "a)\"(") (x)) word (zone))"#;
    let all: Vec<_> = children(text).map(|c| std::str::from_utf8(c).unwrap()).collect();
    assert_eq!(all, ["(version 1)", r#"(zone (net "a)\"(") (x))"#, "(zone)"]);
}

#[test]
fn a_pad_is_round_when_every_layer_is() {
    let pad = |rest: &str| node(&format!(r#"(pad "1" thru_hole {rest})"#));
    assert!(round(&pad("circle (size 1 1)")) && round(&pad("oval (size 1 1)")));
    assert!(!round(&pad("oval (size 1 2)")) && !round(&pad("roundrect (size 1 1)")));
    assert!(!round(&pad(r#"circle (size 1 1) (padstack (mode custom) (layer "B.Cu" (shape rect) (size 1 1)))"#)));
    assert_eq!(first_copper(&pad(r#"circle (layers "In2.Cu" "B.Cu" "In1.Cu" "*.Mask")"#)), "In1.Cu");
}

#[test]
fn the_project_keeps_the_boards_own() {
    let mut p = serde_json::json!({ "board": { "design_settings": { "rules": 1 } } });
    assert_eq!(Style::of_project(&p, 0), Style::default());
    assert_eq!(ticks(&p), [true, true, true, false, false]);
    let new = Style { on: true, limit: 0.5, prefer_zone: false, ..Style::of_project(&p, JUNCTION) };
    new.put_in_project(&mut p, JUNCTION);
    assert_eq!((Style::of_project(&p, JUNCTION), new.width), (new, 3.));
    assert_eq!(Style::of_project(&p, TRACK), Style::default());
    put_ticks(&mut p, [false, true, true, true, false], true);
    assert_eq!(ticks(&p), [false, true, true, true, false]);
    assert_eq!(p["board"]["design_settings"]["rules"], 1);
}

/// What a click in the middle of each takes: its kind and name.
fn picks(doc: &mut Document, vias: &[u64]) -> Vec<(String, String)> {
    let mut out = vec![];
    for &id in vias {
        let own = doc.properties(id).unwrap();
        let of = |p: &str| own.iter().find(|f| f.0 == p).unwrap().1.parse::<f64>().unwrap();
        let hit = doc.hit([of("X"), of("Y")], 0.01).unwrap().unwrap();
        out.push((doc.kind(hit).unwrap().0, doc.uuid(hit).unwrap()));
    }
    out
}

/// `KICAD_TEST_BOARDS`, `:` between them, copies that may be written: teardrops for every pad and via
/// and all kinds of tracks, then a refill, saved into `KICAD_TEST_OUT`.
#[test]
#[ignore = "the Blood engine with teardrops, KICAD_TEST_BOARDS and KICAD_TEST_OUT"]
fn teardrops_of_boards() {
    let out = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap());
    for path in crate::test_files::listed("KICAD_TEST_BOARDS").into_iter().map(PathBuf::from) {
        let mut doc = Document::open(&path).unwrap();
        let before = doc.text().unwrap();
        let all: Vec<_> = doc.drop_sites().unwrap().into_iter().map(|s| (s.id, s.pad)).collect();
        let vias: Vec<_> = all.iter().filter(|s| s.1.is_none()).map(|s| s.0).collect();
        // Without any teardrop, those of the file included.
        doc.apply(&Edit::Teardrops { sites: all.clone(), change: Change::Off }).ok();
        let bare = picks(&mut doc, &vias);
        let project = fs::read(path.with_extension("kicad_pro")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        let usual = Box::new([Style::of_project(&project, 0), Style::of_project(&project, 1)]);
        match doc.apply(&Edit::Teardrops { sites: all.clone(), change: Change::Usual(usual) }) {
            Ok(_) => {}
            Err(e) => {
                eprintln!("{}: {e}", path.display());
                continue;
            }
        }
        let fill = doc.start_fill().unwrap().run().unwrap();
        let count = fill.drops.as_ref().map(Vec::len);
        doc.finish_fill(None, fill).unwrap();
        let after = doc.text().unwrap();
        // Teardrops lie over vias and take no click from them. Those an older KiCad named still do.
        let new = picks(&mut doc, &vias);
        let other: Vec<_> = bare.iter().zip(&new).filter(|(a, b)| a != b && a.0 != "zone").collect();
        assert!(other.is_empty(), "{}: teardrops change what a click takes: {other:?}", path.display());
        fs::write(out.join(path.file_name().unwrap()), &after).unwrap();
        // Some of them go with other items, and all by themselves, each in one step.
        let of = |doc: &mut Document, c: Class| doc.lines().unwrap().into_iter().filter(|l| l.class == c).map(|l| l.id).collect::<Vec<_>>();
        let (drops, tracks) = (of(&mut doc, Class::Teardrop), of(&mut doc, Class::Track));
        if !drops.is_empty() {
            let half: Vec<u64> = drops.iter().step_by(2).chain(tracks.first()).copied().collect();
            doc.apply(&Edit::Delete { ids: half.clone() }).unwrap();
            assert_eq!(of(&mut doc, Class::Teardrop).len(), drops.len() / 2);
            assert_eq!(of(&mut doc, Class::Track).len(), tracks.len().saturating_sub(1));
            doc.undo().unwrap();
            assert!(doc.text().unwrap() == after);
            doc.apply(&Edit::Delete { ids: drops.clone() }).unwrap();
            assert!(of(&mut doc, Class::Teardrop).is_empty());
            doc.undo().unwrap();
            let on = |doc: &mut Document, l: &str| doc.lines().unwrap().iter().filter(|d| d.class == Class::Teardrop && d.layers == [l]).count();
            let was = (on(&mut doc, "F.Cu"), on(&mut doc, "B.Cu"));
            doc.apply(&Edit::SwapLayers { to: [("F.Cu", "B.Cu"), ("B.Cu", "F.Cu")].map(|(a, b)| (a.into(), b.into())).into() }).unwrap();
            assert_eq!((on(&mut doc, "B.Cu"), on(&mut doc, "F.Cu")), was);
            doc.undo().unwrap();
            assert!(doc.text().unwrap() == after);
        }
        // The same again changes nothing, and undoing brings the file back.
        let again = doc.start_fill().unwrap().run().unwrap();
        let revision = doc.revision();
        doc.finish_fill(None, again).unwrap();
        assert_eq!(doc.revision(), revision, "{}: another fill changed it", path.display());
        while doc.text().unwrap() != before {
            doc.undo().unwrap();
        }
        eprintln!("{}: {} places, {count:?} teardrops", path.file_name().unwrap().to_string_lossy(), all.len());
    }
}

/// Boards with teardrops, `:` between them in `KICAD_TEST_BOARDS`: tracks, vias and parts moved and deleted one at a
/// time, each saved into `KICAD_TEST_OUT` with a list of what was done, for `dropedits.py` to have KiCad do the same.
#[test]
#[ignore = "the Blood engine with StageTeardrops, KICAD_TEST_BOARDS and KICAD_TEST_OUT"]
fn teardrops_follow_edits() {
    let out = PathBuf::from(std::env::var_os("KICAD_TEST_OUT").unwrap());
    for path in crate::test_files::listed("KICAD_TEST_BOARDS").into_iter().map(PathBuf::from) {
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        let mut doc = Document::open(&path).unwrap();
        let before = doc.text().unwrap();
        let ids: std::collections::BTreeSet<u64> = doc.scene().unwrap().items().iter().map(|i| i.id).collect();
        let (mut list, mut slowest) = (vec![], std::time::Duration::ZERO);
        for (name, class) in [("track", "track"), ("via", "via"), ("part", "footprint")] {
            let all: Vec<u64> = ids.iter().copied().filter(|&id| doc.kind(id).unwrap().0 == class).collect();
            for &id in all.iter().step_by(all.len() / 4 + 1) {
                let uuid = doc.uuid(id).unwrap();
                for (verb, edit) in [("move", Edit::Move { ids: vec![id], delta: [0.3, 0.2] }), ("delete", Edit::Delete { ids: vec![id] })] {
                    let steps = doc.revision();
                    let start = std::time::Instant::now();
                    doc.apply(&edit).unwrap();
                    slowest = slowest.max(start.elapsed());
                    assert_eq!(doc.revision(), steps + 1, "{stem}: {verb} {name} {uuid} took more than one step");
                    let file = format!("{stem}-{}.kicad_pcb", list.len());
                    let after = doc.text().unwrap();
                    fs::write(out.join(&file), &after).unwrap();
                    list.push(serde_json::json!({ "file": file, "verb": verb, "kind": name, "uuid": uuid }));
                    doc.undo().unwrap();
                    assert!(doc.text().unwrap() == before, "{stem}: undoing {verb} {name} {uuid} left something");
                    doc.redo().unwrap();
                    assert!(doc.text().unwrap() == after, "{stem}: redoing {verb} {name} {uuid} differs");
                    doc.undo().unwrap();
                }
            }
        }
        fs::write(out.join(format!("{stem}.edits")), serde_json::to_vec(&list).unwrap()).unwrap();
        eprintln!("{stem}: {} edits, the slowest took {slowest:?}", list.len());
    }
}

/// The outlines of a board's teardrops by layer and net.
fn outlines(doc: &mut Document) -> Vec<String> {
    let board = sexpr::parse(&doc.text().unwrap()).unwrap();
    let of = |z: &Sexpr| ["layer", "net", "polygon"].map(|k| z.get(k).map(Sexpr::compact).unwrap_or_default()).join(" ");
    let mut all: Vec<String> = board.all("zone").filter(|z| is_drop(z)).map(of).collect();
    all.sort();
    all
}

/// Vias and tracks dragged on boards with teardrops, past others and pushing them: the teardrops afterwards are those
/// that a refill makes, save where KiCad waits for new pours too, and one undo takes both back. With `KICAD_TEST_OUT`
/// each board is saved for `dropdrags.py` to have KiCad change the same tracks.
#[test]
#[ignore = "the Blood engine with StageTeardrops, and KICAD_TEST_BOARDS"]
fn teardrops_follow_drags() {
    use crate::editors::tools::Way;
    for path in crate::test_files::listed("KICAD_TEST_BOARDS").into_iter().map(PathBuf::from) {
        let mut doc = Document::open(&path).unwrap();
        let out = std::env::var_os("KICAD_TEST_OUT").map(PathBuf::from);
        if out.is_none() {
            // KiCad's outlines start at another corner, so all are made here first.
            let fill = doc.start_fill().unwrap().run().unwrap();
            doc.finish_fill(None, fill).unwrap();
        }
        let (before, first) = (doc.text().unwrap(), outlines(&mut doc));
        assert!(!first.is_empty());
        let items: Vec<(u64, XY)> = doc.scene().unwrap().items().iter().map(|i| (i.id, [(i.bounds()[0] + i.bounds()[2]) / 2., (i.bounds()[1] + i.bounds()[3]) / 2.])).collect();
        let mut seen = HashSet::new();
        let (mut made, mut changed, mut odd) = ([0; 2], 0, vec![]);
        for kind in ["via", "track"] {
            let all: Vec<_> = items.iter().filter(|i| doc.kind(i.0).unwrap().0 == kind && seen.insert(i.0)).copied().collect();
            for (n, &(id, at)) in all.iter().step_by(all.len() / 6 + 1).enumerate() {
                let way = [Way::Walk, Way::Shove][n % 2];
                let edit = Edit::DragTrack { ids: vec![id], from: at, to: [at[0] + 0.4, at[1] + 0.3], way, free: false, alone: false, trail: vec![] };
                if doc.hold_track(&[id], at, false, false).is_ok_and(|h| h.is_some()) && doc.apply(&edit).is_ok() {
                    made[usize::from(kind == "track")] += 1;
                    let ours = outlines(&mut doc);
                    changed += usize::from(ours != first);
                    if let Some(out) = &out {
                        let name = path.file_stem().unwrap().to_string_lossy();
                        fs::write(out.join(format!("{name}.before.kicad_pcb")), &before).unwrap();
                        fs::write(out.join(format!("{name}.{kind}{n}.kicad_pcb")), doc.text().unwrap()).unwrap();
                        doc.undo().unwrap();
                        assert!(doc.text().unwrap() == before, "one undo leaves something");
                        continue;
                    }
                    let (fill, revision) = (doc.start_fill().unwrap().run().unwrap(), doc.revision());
                    doc.finish_fill(None, fill).unwrap();
                    // What it answers does not name the teardrops.
                    if doc.revision() != revision {
                        let whole = outlines(&mut doc);
                        let less = whole.iter().filter(|o| !ours.contains(o)).count();
                        let more = ours.iter().filter(|o| !whole.contains(o)).count();
                        if less + more > 0 {
                            odd.push(format!("{kind} {at:?} {way:?}: {more} too many, {less} missing"));
                        }
                        doc.undo().unwrap();
                    }
                    doc.undo().unwrap();
                    assert!(doc.text().unwrap() == before, "one undo leaves something");
                }
            }
        }
        eprintln!("{}: {made:?} vias and tracks dragged, {changed} change teardrops, {} differ from a refill {odd:#?}", path.file_stem().unwrap().to_string_lossy(), odd.len());
    }
}

/// A via with a track on GND beside a pour of another net and one of its own.
fn beside_a_pour(dir: &std::path::Path) -> Document {
    let path = dir.join("drops.kicad_pcb");
    let pour = |net: &str, x: f64, id: u32| format!(
        r#"(zone (net "{net}") (layer "F.Cu") (uuid "00000000-0000-4000-8000-00000000000{id}") (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2) (fill yes (thermal_gap 0.3) (thermal_bridge_width 0.3)) (polygon (pts (xy {x} 0) (xy {} 0) (xy {} 20) (xy {x} 20))))"#, x + 9., x + 9.);
    fs::write(&path, format!(
        r#"(kicad_pcb (version 20261031) (generator "pcbnew") (general (thickness 1.6)) (paper "A4")
        (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user))
        (gr_rect (start -1 -1) (end 21 21) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts") (uuid "00000000-0000-4000-8000-000000000001"))
        (via (at 5 10) (size 1.6) (drill 0.6) (layers "F.Cu" "B.Cu") (net "A") (uuid "00000000-0000-4000-8000-000000000002"))
        (segment (start 5 10) (end 5 16) (width 0.2) (layer "F.Cu") (net "A") (uuid "00000000-0000-4000-8000-000000000003"))
        {} {})"#, pour("GND", 0., 4), pour("A", 10., 5))).unwrap();
    Document::open(&path).unwrap()
}

#[test]
fn teardrops_and_the_refill_after_them_are_one_step() {
    use crate::{editors::pane::finish_fill_onto, engine::steps::together};
    let dir = tempfile::tempdir().unwrap();
    let mut doc = beside_a_pour(dir.path());
    let first = doc.start_fill().unwrap().run().unwrap();
    doc.finish_fill(None, first).unwrap();
    let start = doc.text().unwrap();
    let pours = |doc: &mut Document| -> Vec<String> {
        let b = node(&doc.text().unwrap());
        b.all("zone").filter(|z| !is_drop(z)).map(|z| z.compact()).collect()
    };
    let old = pours(&mut doc);
    let on = |doc: &mut Document| {
        let sites = doc.drop_sites().unwrap().into_iter().map(|s| (s.id, s.pad)).collect();
        let style = Style { on: true, length: 1., longest: 3., ..Style::default() };
        together(|| doc.apply(&Edit::Teardrops { sites, change: Change::Usual(Box::new([style; 2])) })).unwrap();
        doc.history().last_group()
    };
    let earlier = doc.history().last();
    let joins = on(&mut doc);
    assert!(joins.is_some() && pours(&mut doc) == old);
    let fill = doc.start_fill().unwrap().run().unwrap();
    finish_fill_onto(&mut doc, joins, None, fill).unwrap();
    // The pour of the other net gives way, which the edit by itself does not see to.
    assert!(pours(&mut doc) != old);
    let filled = doc.text().unwrap();
    let step = doc.history().last();
    let back = |doc: &mut Document, redo: bool, step: Option<u64>| {
        let mut n = 0;
        while doc.history().at(redo) == step {
            if redo { doc.redo().unwrap() } else { doc.undo().unwrap() }
            n += 1;
        }
        n
    };
    assert_eq!(back(&mut doc, false, step), 2);
    assert_eq!(doc.history().last(), earlier);
    assert!(doc.text().unwrap() == start);
    assert_eq!(back(&mut doc, true, step), 2);
    assert!(doc.text().unwrap() == filled);
    back(&mut doc, false, step);

    // Undone while the zones are being filled: that fill is refused, and the edit can still be redone.
    let joins = on(&mut doc).unwrap();
    let step = doc.history().last();
    let fill = doc.start_fill().unwrap().run().unwrap();
    assert!(doc.history().at(true).is_none());
    assert_eq!(back(&mut doc, false, step), 1);
    assert_eq!(finish_fill_onto(&mut doc, Some(joins.clone()), None, fill).err().as_deref(), Some(crate::engine::FILL_STALE));
    assert!(doc.history().at(true) == step);
    assert_eq!(back(&mut doc, true, step), 1);
    assert!(doc.history().at(true).is_none() && doc.history().last_group().as_ref() == Some(&joins));
    back(&mut doc, false, step);

    // With something else done meanwhile, the refill is a step of its own.
    let joins = on(&mut doc);
    let via = doc.find("00000000-0000-4000-8000-000000000003").unwrap();
    doc.apply(&Edit::Move { ids: vec![via], delta: [0.5, 0.] }).unwrap();
    let (moved, text) = (doc.history().last(), doc.text().unwrap());
    let fill = doc.start_fill().unwrap().run().unwrap();
    finish_fill_onto(&mut doc, joins.clone(), None, fill).unwrap();
    let own = doc.history().last();
    assert!(own != moved && doc.history().last_group() != joins);
    assert_eq!(back(&mut doc, false, own), 1);
    assert!(doc.history().last() == moved && doc.text().unwrap() == text);
}
