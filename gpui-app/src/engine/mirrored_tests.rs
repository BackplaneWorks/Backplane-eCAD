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
        let (ids, left) = doc.mirrorable(&ids).unwrap();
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
