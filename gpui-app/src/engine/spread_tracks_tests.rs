//! On the real engine: a root and three tracks beside it, spread, undone, and refused where there is no room.
use super::*;
use crate::engine::Document;

fn id(n: usize) -> String {
    format!("30000000-0000-4000-8000-{n:012}")
}
fn board(name: &str, more: &str) -> Document {
    let tracks: String = [(10., "R"), (9.6, "A"), (9.2, "B"), (8.8, "C")]
        .iter()
        .enumerate()
        .map(|(n, (y, net))| format!(r#"(segment (start 2 {y}) (end 18 {y}) (width 0.2) (layer "F.Cu") (net "{net}") (uuid "{}"))"#, id(n + 1)))
        .collect();
    let path = std::env::temp_dir().join(format!("spread-{name}-{}.kicad_pcb", std::process::id()));
    std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {tracks}{more})"#)).unwrap();
    let doc = Document::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    doc
}

#[test]
#[ignore = "requires the real Blood library"]
fn tracks_spread_in_one_step() {
    let mut doc = board("plain", "");
    let ids: Vec<u64> = (1..=4).map(|n| doc.find(&id(n)).unwrap()).collect();
    let was = doc.text().unwrap();
    let (from, to) = ([6., 10.], [14., 10.]);
    let lead = doc.spread_lead(ids[0], &ids[1..], from, to, 0.3).unwrap();
    assert!(lead.clear && lead.aim == to && !lead.runs.is_empty());
    // Each has 0.2 mm of copper and 0.3 mm of room.
    for y in [9.5, 9., 8.5] {
        assert!(lead.runs.iter().any(|(layer, width, p)| layer == "F.Cu" && *width == 0.2 && p[0][0].min(p[1][0]) < 10. && p[0][0].max(p[1][0]) > 10. && p.iter().all(|q| (q[1] - y).abs() < 1e-5)), "{y}: {:?}", lead.runs);
    }
    assert!(doc.text().unwrap() == was);
    // Where the cursor has not left the start, and where all are far enough apart, nothing moves.
    for (to, far) in [(from, 0.3), (to, 0.05)] {
        let lead = doc.spread_lead(ids[0], &ids[1..], from, to, far).unwrap();
        assert!(lead.clear && lead.runs.is_empty());
    }
    doc.apply(&Edit::SpreadTracks { ids: ids[1..].to_vec(), around: ids[0], from, to, distance: 0.3 }).unwrap();
    let now = doc.text().unwrap();
    assert!(now != was);
    let whole = crate::editors::sexpr::parse(&now).unwrap();
    let ends = |net: &str| -> Vec<XY> { whole.all("segment").filter(|n| n.get("net").unwrap().arg(0) == net).flat_map(|n| [n.xy("start").unwrap(), n.xy("end").unwrap()]).collect() };
    for (net, y) in [("R", 10.), ("A", 9.6), ("B", 9.2), ("C", 8.8)] {
        let ends = ends(net);
        assert!([[2., y], [18., y]].iter().all(|p| ends.iter().filter(|q| away(*p, **q) < 1e-6).count() == 1), "{net}: {ends:?}");
        assert_eq!(net == "R", ends.len() == 2);
    }
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == was);
}

#[test]
#[ignore = "requires the real Blood library"]
fn what_cannot_spread_stays() {
    // A wall right beside the last one, all along.
    let mut doc = board("walled", &format!(r#"(gr_line (start 0 8.4) (end 20 8.4) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts") (uuid "{}"))(gr_line (start 0 11) (end 20 11) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts") (uuid "{}"))(gr_line (start 0 8.4) (end 0 11) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts") (uuid "{}"))(gr_line (start 20 8.4) (end 20 11) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts") (uuid "{}"))"#, id(11), id(12), id(13), id(14)));
    let ids: Vec<u64> = (1..=4).map(|n| doc.find(&id(n)).unwrap()).collect();
    let was = doc.text().unwrap();
    let (from, to) = ([6., 10.], [14., 10.]);
    assert!(!doc.spread_lead(ids[0], &ids[1..], from, to, 0.5).unwrap().clear);
    let why = doc.apply(&Edit::SpreadTracks { ids: ids[1..].to_vec(), around: ids[0], from, to, distance: 0.5 }).unwrap_err();
    assert!(why.contains("no room"), "{why}");
    assert!(doc.spread_lead(ids[0], &ids[..1], from, to, 0.5).is_err());
    assert!(doc.text().unwrap() == was);
}
