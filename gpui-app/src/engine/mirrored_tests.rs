//! The mirror against boards that KiCad 17.4 mirrored itself.
use super::super::board_edits::identity;
use super::super::*;
use crate::editors::sexpr::Sexpr;
use crate::editors::tools::{Edit, Mirror};
use crate::engine::Document;

/// `KICAD_TEST_MIRROR` is a folder with `n.kicad_pcb`, a board as KiCad saved it, and `h` and `v`, the same after
/// Select All and Mirror Horizontally or Vertically. `KICAD_TEST_MIRROR_ONLY` is `x,y,id,id...` when only those items
/// were selected, texts of a footprint say, and KiCad mirrored them about x and y.
#[test]
#[ignore = "requires the real Blood library and boards from KiCad"]
fn a_mirror_is_kicads() {
    let folder = PathBuf::from(std::env::var_os("KICAD_TEST_MIRROR").unwrap());
    let only = std::env::var("KICAD_TEST_MIRROR_ONLY").ok();
    let only: Option<Vec<&str>> = only.as_deref().map(|o| o.split(',').collect());
    let mut wrong = 0;
    for (file, mirror) in [("h.kicad_pcb", Mirror::Horizontal), ("v.kicad_pcb", Mirror::Vertical)] {
        let is = sexpr::parse(&std::fs::read_to_string(folder.join(file)).unwrap()).unwrap();
        let named = |all: &Sexpr| -> std::collections::BTreeMap<String, Sexpr> {
            all.items().iter().filter_map(|n| Some((identity(n)?.arg(0), n.clone()))).collect()
        };
        let mut doc = Document::open(&folder.join("n.kicad_pcb")).unwrap();
        let start = doc.text().unwrap();
        let old = sexpr::parse(&start).unwrap();
        // KiCad chose the axis: it is halfway between where the first track was and is.
        let at = |n: &Sexpr| n.all("segment").next().unwrap().xy("start").unwrap();
        let center = [0, 1].map(|k| match &only {
            Some(only) => only[k].parse().unwrap(),
            None => (at(&old)[k] + at(&is)[k]) / 2.,
        });
        // Select All leaves what is locked.
        let free = named(&old).into_iter().filter(|n| !n.1.get("locked").is_some_and(|l| l.arg(0) == "yes"));
        let ids: Vec<u64> = match &only {
            Some(only) => only[2..].iter().map(|id| doc.find(id).unwrap()).collect(),
            None => free.filter_map(|n| doc.find(&n.0).ok()).collect(),
        };
        let (ids, left) = doc.mirrorable(&ids, false).unwrap();
        println!("{file}: about {center:?}, {} mirrored, {left:?}", ids.len());
        doc.apply(&Edit::Mirrored { ids, center, mirror }).unwrap();
        let ours = named(&sexpr::parse(&doc.text().unwrap()).unwrap());
        for (id, theirs) in named(&is) {
            let Some(ours) = ours.get(&id) else { panic!("{id} is gone") };
            // KiCad gives new ids to what has none at every start, and packs pictures its own way.
            let n_is_part = theirs.key() == "footprint";
            let plain = |n: &Sexpr| -> String {
                let mut n = n.clone();
                let new = |c: &Sexpr| n_is_part && c.key() == "property" && (only.is_none() || c.arg(0) != "Reference");
                n.items_mut().retain(|c| c.key() != "data" && !new(c));
                n.compact()
            };
            let (a, b) = (plain(ours), plain(&theirs));
            let pixels = |n: &Sexpr| super::super::pictures::file(n).map(|f| image::load_from_memory(&f).unwrap().to_rgba8());
            if a != b || theirs.key() == "image" && pixels(ours) != pixels(&theirs) {
                wrong += 1;
                println!("{file} {}\n  ours   {a}\n  KiCad  {b}", theirs.key());
            }
        }
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == start);
    }
    assert_eq!(wrong, 0);
}

/// `KICAD_TEST_MIRROR_AXIS`: folders with `n.kicad_pcb` as KiCad saved it, `s.kicad_pcb` after Select All and Mirror
/// Interactive, and `axis`, two points of the line that was drawn.
#[test]
#[ignore = "requires KICAD_TEST_MIRROR_AXIS, the real Blood library and boards from KiCad"]
fn a_mirror_about_a_slanted_line_is_kicads() {
    let mut wrong = 0;
    for folder in std::fs::read_dir(std::env::var_os("KICAD_TEST_MIRROR_AXIS").unwrap()).unwrap().map(|f| f.unwrap().path()) {
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
        let axis: Vec<f64> = read("axis").split_whitespace().map(|v| v.parse().unwrap()).collect();
        let named = |text: &str| -> std::collections::BTreeMap<String, Sexpr> {
            sexpr::parse(text).unwrap().items().iter().filter_map(|n| Some((identity(n)?.arg(0), n.clone()))).collect()
        };
        let mut doc = Document::open(&folder.join("n.kicad_pcb")).unwrap();
        let start = doc.text().unwrap();
        let free = named(&start).into_iter().filter(|n| !n.1.get("locked").is_some_and(|l| l.arg(0) == "yes"));
        let ids: Vec<u64> = free.filter_map(|n| doc.find(&n.0).ok()).collect();
        let (ids, left) = doc.mirrorable(&ids, true).unwrap();
        println!("{}: {} mirrored, {left:?}", folder.display(), ids.len());
        doc.apply(&Edit::MirroredAbout { ids, from: [axis[0], axis[1]], to: [axis[2], axis[3]] }).unwrap();
        let ours = named(&doc.text().unwrap());
        for (id, theirs) in named(&read("s.kicad_pcb")) {
            let Some(ours) = ours.get(&id) else { panic!("{id} is gone") };
            let arc = theirs.at(&["pts", "arc"]).filter(|_| theirs.key() == "gr_poly");
            // Nobody can choose a grid here, and a circle is two arcs, not KiCad's one without a length.
            if theirs.key() == "grid_item" || arc.is_some_and(|a| a.xy("start") == a.xy("end")) {
                println!("not compared: {}", theirs.compact());
                continue;
            }
            // KiCad gives new ids at every start to what has none, packs pictures its own way, and has more digits for angles.
            let plain = |n: &Sexpr| -> String {
                let mut n = n.clone();
                let part = n.key() == "footprint";
                n.items_mut().retain(|c| c.key() != "data" && !(part && c.key() == "property"));
                let word = |w: &str| {
                    let end = w.find(')').unwrap_or(w.len());
                    match w[..end].parse::<f64>() {
                        Ok(v) if w[..end].contains('.') => format!("{}{}", (v * 1e6).round() / 1e6, &w[end..]),
                        _ => w.to_owned(),
                    }
                };
                n.compact().split(' ').map(word).collect::<Vec<_>>().join(" ")
            };
            let (a, b) = (plain(ours), plain(&theirs));
            let pixels = |n: &Sexpr| super::super::pictures::file(n).map(|f| image::load_from_memory(&f).unwrap().to_rgba8());
            if a != b || theirs.key() == "image" && pixels(ours) != pixels(&theirs) {
                wrong += 1;
                println!("{}\n  ours   {a}\n  KiCad  {b}", theirs.key());
            }
        }
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == start);
    }
    assert_eq!(wrong, 0);
}
#[test]
fn a_slanted_mirror_makes_a_polygon_of_a_rectangle_and_leaves_tables() {
    use super::{Axis, item};
    let axis = Axis::between([0., 0.], [10., 10.]).unwrap();
    let put = |text: &str| {
        let mut n = sexpr::parse(text).unwrap();
        item(&mut n, axis).unwrap().then(|| n.compact())
    };
    assert_eq!(put(r#"(gr_rect (start 1 2) (end 4 3) (layer "F.Cu"))"#).unwrap(), r#"(gr_poly (pts (xy 2 1) (xy 2 4) (xy 3 4) (xy 3 1)) (layer "F.Cu"))"#);
    let round = put("(gr_rect (start 0 0) (end 4 4) (radius 2))").unwrap();
    assert_eq!(round, "(gr_poly (pts (arc (start 4 2) (mid 2 0) (end 0 2)) (arc (start 0 2) (mid 2 4) (end 4 2))))");
    assert_eq!(put("(grid_item xy (at 3 1) (extent 5 5) (spacing 1 1) (angle 20) (priority 0))").unwrap(), "(grid_item xy (at 1 3) (extent 5 5) (spacing 1 1) (angle 250) (priority 0))");
    assert_eq!(put("(table (cells))"), None);
    assert!(Axis::between([1., 1.], [1., 1.0000001]).is_err());
}
