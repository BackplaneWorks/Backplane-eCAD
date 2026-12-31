use super::*;
use crate::editors::stitching::Pattern;
use crate::editors::corners::Figure;
use crate::editors::tools::Place;
use core::prelude::v1::test;

/// Two pours of GND over one another, a track of SIG between the vias to be, and a pour of SIG on an inner layer.
fn board(folder: &Path) -> Document {
    let zone = |i: u32, net: &str, layer: &str, x: f64, w: f64| format!(
        r#"(zone (net "{net}") (layer "{layer}") (uuid "00000000-0000-4000-8000-00000000000{i}") (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2) (fill yes (thermal_gap 0.3) (thermal_bridge_width 0.3)) (polygon (pts (xy {x} 1) (xy {} 1) (xy {} 29) (xy {x} 29))))"#,
        x + w, x + w
    );
    let text = format!(
        r#"(kicad_pcb (version 20261031) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
        (segment (start 4 10) (end 16 10) (width 0.25) (layer "F.Cu") (net "SIG") (uuid "00000000-0000-4000-8000-00000000000a"))
        {} {} {})"#,
        zone(1, "GND", "F.Cu", 1., 48.), zone(2, "GND", "B.Cu", 1., 48.), zone(3, "SIG", "In1.Cu", 1., 48.)
    );
    let file = folder.join("s.kicad_pcb");
    fs::write(&file, text).unwrap();
    let mut doc = Document::open(&file).unwrap();
    doc.apply(&Edit::FillZones).unwrap();
    doc
}
fn area(pattern: Pattern) -> Area {
    Area {
        net: "GND".into(), guard: false, guarded: String::new(), pattern, pitch: 3., seed: 1234, offset: [0.; 2],
        via: Area::via_of(0.6, 0.3), outline: vec![[2., 2.], [18., 2.], [18., 8.], [2., 8.]],
    }
}
fn made(doc: &mut Document, area: Area) -> u64 {
    doc.apply(&Edit::Stitching { area, was: None, ids: vec![] }).unwrap()[0]
}
fn file(doc: &mut Document) -> Sexpr {
    crate::editors::sexpr::parse(&doc.text().unwrap()).unwrap()
}
/// Where the vias are, in order.
fn vias(doc: &mut Document) -> Vec<XY> {
    let mut all: Vec<XY> = file(doc).all("via").map(|v| v.xy("at").unwrap()).collect();
    all.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    all
}
fn names(doc: &mut Document) -> Vec<String> {
    let mut all: Vec<String> = file(doc).all("via").map(|v| v.get("uuid").unwrap().arg(0)).collect();
    all.sort();
    all
}
fn via_at(doc: &mut Document, at: XY) -> u64 {
    let name = file(doc).all("via").find(|v| v.xy("at") == Some(at)).unwrap_or_else(|| panic!("no via at {at:?}")).get("uuid").unwrap().arg(0);
    doc.find(&name).unwrap()
}
/// Every via of the board is one of an area's, and no area has one that is not there.
fn in_step(doc: &mut Document) {
    let there = names(doc);
    let mut said: Vec<String> = file(doc).all("generated").flat_map(|g| {
        let m = g.get("members").unwrap().clone();
        (1..m.items().len()).map(move |i| m.arg(i - 1)).collect::<Vec<_>>()
    }).collect();
    said.sort();
    assert_eq!(said, there);
}
const GRID: [XY; 10] = [[3., 3.], [3., 6.], [6., 3.], [6., 6.], [9., 3.], [9., 6.], [12., 3.], [12., 6.], [15., 3.], [15., 6.]];

#[test]
#[ignore = "requires the real Blood library"]
fn an_area_and_its_vias_are_one_step_and_one_thing() {
    let folder = tempfile::tempdir().unwrap();
    let mut doc = board(folder.path());
    let bare = doc.text().unwrap();
    let id = made(&mut doc, area(Pattern::Grid));
    assert_eq!(doc.kind(id).unwrap().0, "via_stitching");
    assert_eq!(vias(&mut doc), GRID);
    in_step(&mut doc);
    let full = doc.text().unwrap();
    let step = doc.history().last();
    while doc.history().last() == step { doc.undo().unwrap(); }
    assert_eq!(doc.text().unwrap(), bare);
    while doc.history().at(true) == step { doc.redo().unwrap(); }
    assert_eq!(doc.text().unwrap(), full);
    // The place for the net's own copper only, and nothing for a net that is not there.
    assert!(doc.apply(&Edit::Stitching { area: Area { net: "NONE".into(), ..area(Pattern::Grid) }, was: None, ids: vec![] }).is_err());
    assert!(doc.apply(&Edit::Stitching { area: Area { guard: true, guarded: "GND".into(), ..area(Pattern::Grid) }, was: None, ids: vec![] }).is_err());
    // All of it goes at once.
    doc.apply(&Edit::Delete { ids: vec![id] }).unwrap();
    assert!(vias(&mut doc).is_empty() && file(&mut doc).get("generated").is_none());
}

#[test]
#[ignore = "requires the real Blood library"]
fn an_area_takes_its_vias_wherever_it_goes() {
    let folder = tempfile::tempdir().unwrap();
    let mut doc = board(folder.path());
    let id = made(&mut doc, area(Pattern::Grid));
    let first = names(&mut doc);
    let uuid = doc.uuid(id).unwrap();
    // By a pitch: the vias that stay in it are the same ones. The grid is that of the board.
    doc.apply(&Edit::Move { ids: vec![id], delta: [3., 0.] }).unwrap();
    let at: Vec<XY> = GRID.iter().map(|p| [p[0] + 3., p[1]]).collect();
    assert_eq!(vias(&mut doc), at);
    in_step(&mut doc);
    assert!(names(&mut doc).iter().filter(|n| first.contains(n)).count() >= 8);
    doc.apply(&Edit::Move { ids: vec![id], delta: [0.2, 0.] }).unwrap();
    assert_eq!(vias(&mut doc), at, "less than a pitch");
    // With all of its vias in hand it is still moved once.
    let mut all = vec![id];
    for n in names(&mut doc) { all.push(doc.find(&n).unwrap()); }
    doc.apply(&Edit::Move { ids: all, delta: [-3.2, 0.] }).unwrap();
    assert_eq!(vias(&mut doc), GRID);
    // A via that is moved takes the grid along.
    let one = via_at(&mut doc, [6., 3.]);
    doc.apply(&Edit::Move { ids: vec![one], delta: [0.5, 0.5] }).unwrap();
    assert_eq!(vias(&mut doc)[0], [3.5, 3.5]);
    assert_eq!(doc.stitchings().unwrap()[0].area.offset, [0.5, 0.5]);
    in_step(&mut doc);
    // Turned about its middle and back, it has as many vias, and it is over the same place.
    let n = vias(&mut doc).len();
    for _ in 0..2 { doc.apply(&Edit::Rotate { ids: vec![id], center: [10., 5.], degrees: 180. }).unwrap(); in_step(&mut doc); }
    assert_eq!(vias(&mut doc).len(), n);
    doc.apply(&Edit::Flip { ids: vec![id], center: [10., 5.], mirror: Mirror::Horizontal }).unwrap();
    in_step(&mut doc);
    let g = file(&mut doc).get("generated").unwrap().clone();
    assert_eq!((g.get("layer").unwrap().arg(0), g.get("uuid").unwrap().arg(0)), ("B.Cu".into(), uuid));
    assert!(vias(&mut doc).len() >= n - 2);
}

#[test]
#[ignore = "requires the real Blood library"]
fn places_are_left_out_and_given_back() {
    let folder = tempfile::tempdir().unwrap();
    let mut doc = board(folder.path());
    let id = made(&mut doc, area(Pattern::Grid));
    let one = via_at(&mut doc, [6., 3.]);
    assert_eq!(doc.stitched_by(one).unwrap(), Some(id));
    doc.apply(&Edit::Delete { ids: vec![one] }).unwrap();
    assert_eq!(vias(&mut doc).len(), 9);
    in_step(&mut doc);
    let two = via_at(&mut doc, [9., 3.]);
    doc.apply(&Edit::LeaveOut { ids: vec![two] }).unwrap();
    assert_eq!(vias(&mut doc).len(), 8);
    // They stay out when it is worked out again and when the zones are poured.
    doc.apply(&Edit::Rebuild { ids: vec![id] }).unwrap();
    doc.apply(&Edit::FillZones).unwrap();
    assert_eq!(vias(&mut doc).len(), 8);
    assert!(doc.stitchings().unwrap()[0].left_out);
    doc.apply(&Edit::GiveBack { ids: vec![id] }).unwrap();
    assert_eq!(vias(&mut doc), GRID);
    in_step(&mut doc);
}

#[test]
#[ignore = "requires the real Blood library"]
fn an_area_is_changed_by_its_properties_and_its_corners() {
    let folder = tempfile::tempdir().unwrap();
    let mut doc = board(folder.path());
    let id = made(&mut doc, area(Pattern::Grid));
    let old = names(&mut doc);
    let set = |doc: &mut Document, key: &str, value: &str| doc.apply(&Edit::SetProperty { id, key: key.into(), value: value.into() });
    set(&mut doc, "Drill", "0.25").unwrap();
    assert_eq!(vias(&mut doc), GRID);
    assert!(names(&mut doc).iter().all(|n| !old.contains(n)), "vias of another make are other vias");
    set(&mut doc, "Pitch", "4").unwrap();
    // From 0 on, not from where the old vias were.
    assert_eq!(vias(&mut doc), [[4., 4.], [8., 4.], [12., 4.], [16., 4.]]);
    set(&mut doc, "Layout", "Staggered grid").unwrap();
    assert_eq!(vias(&mut doc)[0], [6., 4.]);
    assert!(set(&mut doc, "Drill", "0.9").is_err() && set(&mut doc, "Net", "NONE").is_err());
    let read = doc.properties(id).unwrap();
    let of = |k: &str| read.iter().find(|p| p.0 == k).map(|p| p.1.clone()).unwrap_or_default();
    assert_eq!([of("Kind"), of("Net"), of("Layout"), of("Pitch"), of("Drill")], ["via stitching", "GND", "Staggered grid", "4", "0.25"]);
    // Corners.
    let Some(Drawn { figure: Figure::Poly(mut rings), .. }) = doc.figure(id).unwrap() else { panic!() };
    rings[0][1][0] = 30.;
    rings[0][2][0] = 30.;
    set(&mut doc, "Layout", "Plain grid").unwrap();
    doc.apply(&Edit::Redraw { id, figure: Figure::Poly(rings), also: None }).unwrap();
    assert_eq!(vias(&mut doc), [[4., 4.], [8., 4.], [12., 4.], [16., 4.], [20., 4.], [24., 4.], [28., 4.]]);
    in_step(&mut doc);
    // Vias along the track of another net.
    let mut guard = doc.stitchings().unwrap()[0].clone();
    guard.area = Area { guard: true, guarded: "SIG".into(), outline: vec![[2., 6.], [18., 6.], [18., 14.], [2., 14.]], ..guard.area };
    doc.apply(&Edit::Stitching { area: guard.area, was: Some(guard.uuid), ids: vec![id] }).unwrap();
    let all = vias(&mut doc);
    assert!(!all.is_empty() && all.iter().all(|p| (p[1] - 10.).abs() < 1.5), "{all:?}");
    in_step(&mut doc);
}

#[test]
#[ignore = "requires the real Blood library"]
fn copies_of_an_area_have_vias_of_their_own() {
    let folder = tempfile::tempdir().unwrap();
    let mut doc = board(folder.path());
    let id = made(&mut doc, area(Pattern::Grid));
    let two = doc.apply(&Edit::Duplicate { ids: vec![id], delta: [21., 0.], numbers: None }).unwrap();
    assert_eq!((two.len(), vias(&mut doc).len(), doc.stitchings().unwrap().len()), (1, 20, 2));
    in_step(&mut doc);
    let clip = doc.copy_out(&[id], [0.; 2]).unwrap();
    let three = doc.apply(&Edit::Paste { text: clip, from: [0.; 2], to: [0., 12.], numbers: None }).unwrap();
    assert!(three.iter().any(|i| doc.kind(*i).unwrap().0 == "via_stitching"));
    assert_eq!((vias(&mut doc).len(), doc.stitchings().unwrap().len()), (30, 3));
    in_step(&mut doc);
    let at = |n: f64| Place { delta: [n, 0.], ..Place::default() };
    doc.apply(&Edit::Arrange { moves: vec![], copies: vec![(two[0], at(3.))], renumber: false }).unwrap();
    assert_eq!(doc.stitchings().unwrap().len(), 4);
    in_step(&mut doc);
}

#[test]
#[ignore = "requires the real Blood library"]
fn pouring_the_zones_brings_the_vias_up_to_date() {
    let folder = tempfile::tempdir().unwrap();
    let mut doc = board(folder.path());
    let id = made(&mut doc, area(Pattern::Grid));
    // The pour of SIG gives way to the new vias, and comes back where they go, in the same step.
    let hole = |doc: &mut Document| file(doc).all("zone").find(|z| z.get("net").unwrap().arg(0) == "SIG").unwrap().all("filled_polygon").map(|p| p.get("pts").unwrap().items().len()).sum::<usize>();
    doc.apply(&Edit::FillZones).unwrap();
    let with = hole(&mut doc);
    let zone = doc.find("00000000-0000-4000-8000-000000000001").unwrap();
    let Some(Drawn { figure: Figure::Poly(rings), .. }) = doc.figure(zone).unwrap() else { panic!() };
    let mut short = rings.clone();
    short[0].iter_mut().filter(|p| p[0] > 40.).for_each(|p| p[0] = 10.);
    doc.apply(&Edit::Redraw { id: zone, figure: Figure::Poly(short), also: None }).unwrap();
    assert_eq!(vias(&mut doc), GRID, "a zone that is not poured yet moves nothing");
    // What is put back goes to the end of the file, and the order says nothing.
    let items = |doc: &mut Document| {
        let mut all: Vec<String> = file(doc).items().iter().map(Sexpr::compact).collect();
        all.sort();
        all
    };
    let before = items(&mut doc);
    doc.apply(&Edit::FillZones).unwrap();
    let after = items(&mut doc);
    assert_eq!(vias(&mut doc), GRID[..6]);
    let without = hole(&mut doc);
    assert!(without < with, "{without} {with}");
    in_step(&mut doc);
    let step = doc.history().last();
    while doc.history().last() == step { doc.undo().unwrap(); }
    assert_eq!(items(&mut doc), before);
    while doc.history().at(true) == step { doc.redo().unwrap(); }
    assert_eq!(items(&mut doc), after);
    // And back.
    doc.apply(&Edit::Redraw { id: zone, figure: Figure::Poly(rings), also: None }).unwrap();
    doc.apply(&Edit::FillZones).unwrap();
    assert_eq!((vias(&mut doc), hole(&mut doc)), (GRID.to_vec(), with));
    in_step(&mut doc);
    assert_eq!(doc.stitchings().unwrap()[0].id, id);
}

#[test]
#[ignore = "requires the real Blood library"]
fn vias_alone_are_copied_as_vias() {
    let folder = tempfile::tempdir().unwrap();
    let mut doc = board(folder.path());
    made(&mut doc, area(Pattern::Grid));
    let all: Vec<u64> = names(&mut doc).iter().map(|n| doc.find(n).unwrap()).collect();
    let clip = doc.copy_out(&all, [0.; 2]).unwrap();
    assert!(!clip.contains("via_stitch"));
    let new = doc.apply(&Edit::Paste { text: clip, from: [0.; 2], to: [20., 0.], numbers: None }).unwrap();
    assert_eq!((new.len(), vias(&mut doc).len(), doc.stitchings().unwrap().len()), (10, 20, 1));
    // A click within an area takes it when there is nothing else, and what is there otherwise.
    let scene = doc.scene().unwrap();
    let id = doc.stitchings().unwrap()[0].id;
    assert_eq!(doc.hit_seen([4.5, 4.5], 0.1, &scene).unwrap(), Some(id));
    assert_ne!(doc.hit_seen([3., 3.], 0.1, &scene).unwrap(), Some(id));
    assert_ne!(doc.hit_seen([30., 20.], 0.1, &scene).unwrap(), Some(id));
}

#[test]
#[ignore = "requires the real Blood library"]
fn a_draft_is_changed_before_it_is_on_the_board() {
    let folder = tempfile::tempdir().unwrap();
    let mut doc = board(folder.path());
    let was = doc.text().unwrap();
    let new = Area { net: String::new(), ..area(Pattern::Grid) };
    let set = |k: &str, v: &str| (k.to_owned(), v.to_owned());
    let (made, rows) = doc.drafted(&new, &[set("Net", "GND"), set("Layout", "Poisson disk"), set("Seed", "7"), set("Size", "0.8"), set("X", "3")]).unwrap();
    assert_eq!((made.net.as_str(), made.pattern, made.seed, made.sizes(), made.outline[1]), ("GND", Pattern::Poisson, 7, [0.8, 0.3], [19., 2.]));
    let keys: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(keys[..10], ["Kind", "X", "Y", "Net", "Mode", "Layout", "Pitch", "Seed", "Size", "Drill"]);
    // The rest that a via can have is there too.
    assert!(["Front tented", "Filled", "Teardrops"].iter().all(|k| keys.contains(k)), "{keys:?}");
    assert!(doc.drafted(&new, &[set("Net", "NONE")]).is_err());
    let (guard, rows) = doc.drafted(&new, &[set("Mode", "Guard"), set("Guarded Net", "SIG")]).unwrap();
    assert!(guard.guard && guard.guarded == "SIG" && !rows.iter().any(|r| r.0 == "Layout"));
    assert_eq!(doc.text().unwrap(), was);
    // Tented vias of an area are tented.
    let (made, _) = doc.drafted(&new, &[set("Net", "GND"), set("Front tented", "yes")]).unwrap();
    doc.apply(&Edit::Stitching { area: made, was: None, ids: vec![] }).unwrap();
    assert!(file(&mut doc).all("via").all(|v| v.at(&["tenting", "front"]).is_some_and(|t| t.arg(0) == "yes")));
    let all = doc.generators().unwrap();
    assert_eq!((all.len(), all[0].sort, all[0].said.as_str()), (1, "Via stitching", "GND, plain grid, 3 mm apart, 10 vias"));
}
