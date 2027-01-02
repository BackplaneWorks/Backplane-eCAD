//! What an edit costs as the document grows and the edit does not. The boards are made here, each of another sort, so that
//! nothing is tuned to one that somebody has.
use super::*;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

fn uuid(n: usize) -> String {
    format!("{:08x}-0000-4000-8000-000000000000", n + 1)
}
/// About `count` items with their parts.
fn board(sort: &str, count: usize) -> String {
    let mut s = String::from("(kicad_pcb (version 20260206) (generator \"pcbnew\") (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal) (5 \"F.SilkS\" user) (7 \"B.SilkS\" user) (25 \"Edge.Cuts\" user))\n");
    let roots = match sort { "parts" => count / 10, "pours" => count / 50, _ => count };
    let wide = (roots as f64).sqrt().ceil() as usize;
    for n in 0..roots {
        let (x, y, id) = (n % wide * 6, n / wide * 6, uuid(n * 16));
        let net = format!("N{}", n % (roots / 8 + 1));
        match sort {
            "parts" => {
                write!(s, "(footprint \"R\" (layer \"F.Cu\") (uuid \"{id}\") (at {x} {y}) (property \"Reference\" \"R{n}\" (at 0 -2) (layer \"F.SilkS\") (uuid \"{}\") (effects (font (size 1 1) (thickness 0.15))))", uuid(n * 16 + 1)).unwrap();
                for p in 0..8 {
                    write!(s, "(pad \"{p}\" smd rect (at {} {}) (size 0.4 0.8) (layers \"F.Cu\") (net \"{net}\") (uuid \"{}\"))", p % 4, p / 4 * 2, uuid(n * 16 + 2 + p)).unwrap();
                }
                s.push_str(")\n");
            }
            "pours" => {
                write!(s, "(zone (net \"{net}\") (layer \"B.Cu\") (uuid \"{id}\") (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2) (fill yes (thermal_gap 0.2) (thermal_bridge_width 0.3)) (polygon (pts (xy {x} {y}) (xy {} {y}) (xy {} {}) (xy {x} {})))(filled_polygon (layer \"B.Cu\") (pts", x + 5, x + 5, y + 5, y + 5).unwrap();
                for k in 0..400 {
                    let (sin, cos) = (f64::from(k) * std::f64::consts::TAU / 400.).sin_cos();
                    write!(s, "(xy {:.4} {:.4})", x as f64 + 2.5 + 2. * cos, y as f64 + 2.5 + 2. * sin).unwrap();
                }
                s.push_str(")))\n");
            }
            "texts" => writeln!(s, "(gr_text \"Label {n}\" (at {x} {y}) (layer \"F.SilkS\") (uuid \"{id}\") (effects (font (size 1 1) (thickness 0.15))))").unwrap(),
            _ => writeln!(s, "(segment (start {x} {y}) (end {} {y}) (width 0.2) (layer \"{}\") (net \"{net}\") (uuid \"{id}\"))", x + 5, ["F.Cu", "B.Cu"][n % 2]).unwrap(),
        }
    }
    s.push_str(")\n");
    s
}

/// The middle of some tries.
fn middle(mut all: Vec<Duration>) -> f64 {
    all.sort();
    all[all.len() / 2].as_secs_f64() * 1000.
}

/// Prints what one item costs: the edit with the scene after it, taking that scene over in the view, and the connections
/// that are left. KB_SCALE names the sizes.
#[test]
#[ignore = "measures with the real Blood library"]
fn one_item_costs_the_same_on_any_board() {
    let sizes: Vec<usize> = std::env::var("KB_SCALE").map_or(vec![1000, 10_000, 100_000], |v| v.split(',').map(|n| n.parse().unwrap()).collect());
    let dir = tempfile::tempdir().unwrap();
    for sort in ["tracks", "parts", "texts", "pours"] {
        for &size in &sizes {
            let path = dir.path().join(format!("{sort}{size}.kicad_pcb"));
            fs::write(&path, board(sort, size)).unwrap();
            let mut doc = Document::open(&path).unwrap();
            let mut shown = doc.scene().unwrap();
            let mut ids: Vec<u64> = shown.items().iter().map(|i| i.id).collect();
            ids.dedup();
            let mut lines = vec![];
            let kinds: [(&str, Box<dyn Fn(u64) -> Option<Edit>>); 5] = [
                ("move", Box::new(|id| Some(Edit::Move { ids: vec![id], delta: [0.5, 0.] }))),
                ("rotate", Box::new(|id| Some(Edit::Rotate { ids: vec![id], center: [1., 1.], degrees: 90. }))),
                ("copy", Box::new(|id| Some(Edit::Duplicate { ids: vec![id], delta: [0.5, 0.5], numbers: None }))),
                ("delete", Box::new(|id| Some(Edit::Delete { ids: vec![id] }))),
                ("undo", Box::new(|_| None)),
            ];
            for (name, edit) in kinds {
                let (mut edits, mut takes, mut nets) = (vec![], vec![], vec![]);
                for k in 0..7 {
                    let id = ids[(k * 2 + 1) * ids.len() / 15];
                    let start = Instant::now();
                    match edit(id) {
                        Some(e) => _ = doc.apply(&e).unwrap(),
                        None => assert!(doc.undo().is_ok()),
                    }
                    let next = doc.scene().unwrap();
                    edits.push(start.elapsed());
                    let start = Instant::now();
                    shown.refresh_from(next);
                    takes.push(start.elapsed());
                    let start = Instant::now();
                    _ = doc.unrouted().unwrap();
                    nets.push(start.elapsed());
                }
                lines.push(format!("{name} {:.2}+{:.2}+{:.2}", middle(edits), middle(takes), middle(nets)));
            }
            eprintln!("SCALE {sort:7} {size:7} ms (edit+view+unrouted): {}", lines.join("  "));
        }
    }
}
