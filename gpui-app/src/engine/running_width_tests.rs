use super::{Piece, from_middle};
use crate::engine::Document;

fn line(a: [f64; 2], b: [f64; 2], width: f64, layer: i32) -> Piece {
    Piece { ends: [a, b], mid: None, width, layer }
}

#[test]
fn a_pad_gives_the_width_of_the_track_that_is_pointed_at() {
    let tracks = [line([0., 0.], [10., 0.], 0.5, 0), line([0., 10.], [0., 0.], 0.3, 0), line([0., 0.], [-10., 0.], 0.1, 2)];
    let at = |layer, raw| from_middle(&tracks, [0., 0.], layer, raw);
    assert_eq!((at(0, [0.4, 0.1]), at(0, [0.1, 0.4]), at(2, [0.4, 0.])), (Some(0.5), Some(0.3), Some(0.1)));
    // None on that layer: the least of all. One that only passes does not count.
    assert_eq!(at(31, [0.4, 0.]), Some(0.1));
    assert_eq!(from_middle(&[line([-5., 0.], [5., 0.], 0.5, 0)], [0., 0.], 0, [0.4, 0.]), None);
}
#[test]
fn halves_of_a_pair_run_side_by_side() {
    let track = line([0., 0.], [10., 0.], 0.2, 0);
    let mate = |a, b| line(a, b, 0.2, 0);
    assert!(track.beside(&mate([9., 0.35], [-3., 0.35])) && track.beside(&mate([12., 5.], [2., 5.])));
    // Another width or layer, askew, or only further along.
    let none = [line([0., 0.35], [10., 0.35], 0.3, 0), line([0., 0.35], [10., 0.35], 0.2, 2), mate([0., 0.35], [10., 0.4]), mate([11., 0.35], [20., 0.35])];
    assert!(!none.iter().any(|m| track.beside(m)));
    let bow = |r: f64| Piece { ends: [[r, 0.], [-r, 0.]], mid: Some([0., r]), width: 0.2, layer: 0 };
    assert!(bow(5.).beside(&bow(5.5)) && !bow(5.).beside(&track));
}

#[test]
#[ignore = "requires the real Blood library"]
fn a_start_knows_the_width_it_goes_on_with() {
    let path = std::env::temp_dir().join(format!("running-{}.kicad_pcb", std::process::id()));
    let seg = |n: u32, a: &str, b: &str, w: &str, l: &str, net: &str| format!(r#"(segment (start {a}) (end {b}) (width {w}) (layer "{l}") (net "{net}") (uuid "22222222-2222-4222-8222-2222222222{n:02}"))"#);
    let tracks = [
        seg(1, "20 20", "30 20", "0.5", "F.Cu", "A"), seg(2, "20 20", "20 30", "0.3", "F.Cu", "A"), seg(3, "20 20", "10 20", "0.7", "B.Cu", "A"),
        seg(4, "40 40", "60 40", "0.2", "F.Cu", "D+"), seg(5, "40 40.35", "60 40.35", "0.2", "F.Cu", "D-"),
    ];
    let via = r#"(via (at 20 20) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net "A") (uuid "22222222-2222-4222-8222-222222222210"))"#;
    std::fs::write(&path, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) {}{via})"#, tracks.concat())).unwrap();
    let mut doc = Document::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let mut at = |x, y, layer: &str| doc.route_start([x, y], layer, 0.1).unwrap().running;
    assert_eq!([at(20.2, 20.05, "F.Cu"), at(20.05, 20.2, "F.Cu"), at(20.2, 20., "B.Cu")], [Some(0.5), Some(0.3), Some(0.7)]);
    assert_eq!([at(30., 20.1, "F.Cu"), at(20., 28., "F.Cu")], [Some(0.5), Some(0.3)]);
    let pair = doc.pair_start([59.9, 40.], "F.Cu", 0.1).unwrap().running;
    assert_eq!(pair, Some(0.2));
}
