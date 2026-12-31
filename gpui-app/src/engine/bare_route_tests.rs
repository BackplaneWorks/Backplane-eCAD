use super::*;
use crate::editors::sexpr;
use crate::editors::tools::{Edit, Leg, Way};
use crate::engine::Document;

/// Six layers: a pad of net A, one of net B, one without a net, and a track of A on In4.Cu.
pub(crate) fn six_layers(folder: &std::path::Path) -> Document {
    let pad = |name: &str, x: f64, net: &str, id: u32| {
        format!(r#"(footprint "T:{name}" (layer "F.Cu") (uuid "00000000-0000-4000-8000-0000000000{id}0") (at {x} 30) (property "Reference" "{name}" (at 0 -2 0) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-0000000000{id}1") (effects (font (size 1 1) (thickness 0.15)))) (attr smd) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") {net} (uuid "00000000-0000-4000-8000-0000000000{id}2")))"#)
    };
    let text = format!(
        r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (8 "In3.Cu" signal) (10 "In4.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {} {} {} (segment (start 30 30) (end 30 34) (width 0.15) (layer "In4.Cu") (net "A") (uuid "00000000-0000-4000-8000-000000000990")))"#,
        pad("J1", 20., r#"(net "A")"#, 11),
        pad("J2", 32.54, r#"(net "B")"#, 12),
        pad("J3", 40., "", 13),
    );
    let path = folder.join("six.kicad_pcb");
    std::fs::write(&path, text).unwrap();
    Document::open(&path).unwrap()
}

fn lay(doc: &mut Document, points: &[XY]) -> Result<(), String> {
    let legs = vec![Leg { layer: "F.Cu".into(), points: points.to_vec(), arcs: vec![], width: None }];
    doc.apply(&Edit::Route { legs, vias: vec![], spans: vec![], width: 0.2, via_size: 0.6, via_drill: 0.3, keep_loops: false, shove: false }).map(|_| ())
}

/// The net of each track on F.Cu, none for one without.
fn nets(doc: &mut Document) -> Vec<Option<String>> {
    let text = doc.text().unwrap();
    assert!(!text.contains(r#"(net "")"#));
    let board = sexpr::parse(&text).unwrap();
    board.all("segment").filter(|s| s.get("layer").unwrap().arg(0) == "F.Cu").map(|s| s.get("net").map(|n| n.arg(0))).collect()
}

#[test]
#[ignore = "requires the real Blood library"]
fn a_track_starts_in_empty_space() {
    let folder = tempfile::tempdir().unwrap();
    let mut doc = six_layers(folder.path());
    let before = doc.text().unwrap();
    let start = doc.route_start([24., 40.], "F.Cu", 0.01).unwrap();
    assert_eq!((start.net.as_str(), start.at, start.layer.as_str()), ("", [24., 40.], "F.Cu"));
    let to = [28., 40.];
    let lead = doc.route_lead("", "F.Cu", [0.2, 0.6, 0.3], start.at, to, to, true, Way::Walk, 0.01).unwrap();
    assert!(lead.clear && !lead.joined, "{lead:?}");
    lay(&mut doc, &[start.at, to]).unwrap();
    assert_eq!(nets(&mut doc), [None]);
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == before);
    assert!(doc.route_start([24., 40.], "F.SilkS", 0.01).is_err());
}

#[test]
#[ignore = "requires the real Blood library"]
fn a_track_starts_on_copper_without_a_net() {
    let folder = tempfile::tempdir().unwrap();
    let mut doc = six_layers(folder.path());
    let start = doc.route_start([40.1, 30.], "F.Cu", 0.2).unwrap();
    assert_eq!((start.net.as_str(), start.at), ("", [40., 30.]));
    lay(&mut doc, &[start.at, [40., 35.]]).unwrap();
    assert_eq!(nets(&mut doc), [None]);
    // And goes on from its own end.
    let again = doc.route_start([40., 35.], "F.Cu", 0.01).unwrap();
    assert_eq!((again.net.as_str(), again.at), ("", [40., 35.]));
}

/// As in KiCad, too near to other copper is no start, unless tracks may go anywhere.
#[test]
#[ignore = "requires the real Blood library"]
fn a_track_does_not_start_against_other_copper() {
    let folder = tempfile::tempdir().unwrap();
    let mut doc = six_layers(folder.path());
    let near = [20.58, 30.];
    let error = doc.route_start(near, "F.Cu", 0.01).map(|s| s.net).unwrap_err();
    assert!(error.contains("too near to other copper"), "{error}");
    // Another layer has room there.
    assert_eq!(doc.route_start(near, "B.Cu", 0.01).unwrap().net, "");
    let free = Joining { step: 0.01, free: true, ..Joining::default() };
    assert_eq!(doc.route_start(near, "F.Cu", free).unwrap().net, "");
}

/// One that ends on copper with a net becomes part of it, and two nets are not joined.
#[test]
#[ignore = "requires the real Blood library"]
fn a_track_without_a_net_takes_the_one_it_reaches() {
    let folder = tempfile::tempdir().unwrap();
    let mut doc = six_layers(folder.path());
    lay(&mut doc, &[[24., 30.], [20., 30.]]).unwrap();
    assert_eq!(nets(&mut doc), [Some("A".to_owned())]);
    let error = lay(&mut doc, &[[26., 36.], [20., 30.], [20., 40.], [32.54, 40.], [32.54, 30.]]).unwrap_err();
    assert!(error.contains("two nets"), "{error}");
    assert_eq!(nets(&mut doc).len(), 1);
}

fn net_of(doc: &mut Document, id: u64) -> String {
    let id = doc.uuid(id).unwrap();
    let board = sexpr::parse(&doc.text().unwrap()).unwrap();
    let track = board.all("segment").find(|s| s.get("uuid").unwrap().arg(0) == id).unwrap();
    track.get("net").map(|n| n.arg(0)).unwrap_or_default()
}

/// Tracks drawn in KiCad 17.4 by `pkg/router_probe/live_clicks.py`: where each starts and ends for these places of the mouse,
/// and the net that it has when the board is saved.
#[test]
#[ignore = "KICAD_TEST_TRACKS=folder with what live_clicks.py recorded, and the real Blood library"]
fn tracks_start_and_end_as_in_kicad() {
    let folder = std::path::PathBuf::from(std::env::var_os("KICAD_TEST_TRACKS").unwrap());
    let mut files: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    files.sort();
    assert!(!files.is_empty());
    let (mut all, mut wrong, mut pads, mut joined) = (0, 0, 0, 0);
    for file in files {
        let mut doc = Document::open(&file.with_extension("kicad_pcb")).unwrap();
        let rows: Vec<Vec<serde_json::Value>> = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let spot = |v: &serde_json::Value| v.as_array().map(|v| [v[0].as_f64().unwrap(), v[1].as_f64().unwrap()]);
        let near = |a: Option<XY>, b: Option<XY>| match (a, b) {
            (Some(a), Some(b)) => (a[0] - b[0]).hypot(a[1] - b[1]) < 1.5e-6,
            (a, b) => a == b,
        };
        for (i, row) in rows.iter().enumerate() {
            all += 1;
            let layer = row[0].as_str().unwrap();
            let [from, grid, start, to, to_grid, end] = [1, 2, 3, 4, 5, 6].map(|k| spot(&row[k]));
            // What the recording was made with is in the name of its file.
            let [via, hide, dim] = ["via", "hide", "dim"].map(|k| file.file_stem().unwrap().to_string_lossy().starts_with(k));
            let reach = Joining { step: 0.5, to_via: via, aside: via, at_start: true, hidden: if hide { vec![2] } else { vec![] }, dimmed: dim, ..Joining::default() };
            // The key X starts it from the cursor, which is on the grid, and not from the mouse.
            let ours = doc.route_start_on(grid.unwrap(), grid, layer, Joining { to_via: false, ..reach.clone() });
            let mut said = String::new();
            if !near(ours.as_ref().ok().map(|s| s.at), start) {
                said = format!("starts at {ours:?}, in KiCad at {start:?}");
            } else if let Ok(s) = ours {
                let width = s.running.or(s.width).unwrap_or(0.2);
                let lead = doc.route_lead(&s.net, &s.layer, [width, 0.6, 0.3], s.at, to_grid.unwrap(), to.unwrap(), true, Way::Walk, reach).unwrap();
                let mut points = vec![s.at];
                points.extend(lead.points);
                let last = points.last().copied();
                let legs = vec![Leg { layer: s.layer, points, arcs: vec![], width: None }];
                let edit = Edit::Route { legs, vias: last.filter(|_| via).into_iter().collect(), spans: vec![], width, via_size: 0.6, via_drill: 0.3, keep_loops: false, shove: false };
                match doc.apply(&edit) {
                    Err(e) => said = format!("is not laid: {e}"),
                    Ok(ids) => {
                        let net = net_of(&mut doc, ids[0]);
                        // Onto a track on the back KiCad puts a via without a net, which has the one of that track once the
                        // board is read again. Here it has it at once. From copper that has no net, ours stays beside it.
                        let on_the_back = via && row[7] == "" && end == to_grid && if row[8] == 9 { net.is_empty() } else { near(last, end) && net == format!("n{i}") };
                        // With a via KiCad's own rounding is a few nanometres off.
                        let there = near(last, end) || via && last.zip(end).is_some_and(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1]) < 6e-6);
                        if on_the_back {
                            joined += 1;
                        } else if !there || Some(net.as_str()) != row[7].as_str() {
                            said = format!("ends at {last:?} on {net:?}, in KiCad at {end:?} on {}", row[7]);
                        }
                        doc.undo().unwrap();
                    }
                }
            }
            // KiCad has two sorts of "no net", one for tracks and vias and one for pads, and keeps
            // the one off the other.
            // Here all that is without a net may be joined.
            if !said.is_empty() && row[7] == "" && matches!(row[8].as_i64(), Some(4 | 5 | 10)) && [start.unwrap(), to_grid.unwrap()].into_iter().any(|at| doc.engine.pad_at(at, 0.01, "F.Cu").unwrap().is_some()) {
                pads += 1;
                continue;
            }
            if !said.is_empty() {
                wrong += 1;
                println!("note: {} {i} (sort {}), {from:?} to {to:?}: {said}", file.display(), row[8]);
            }
        }
    }
    println!("result: {} of {all} as in KiCad, {pads} between a pad and other copper without a net, {joined} with a via on a track on the back", all - wrong - pads - joined);
    assert_eq!(wrong, 0);
}
