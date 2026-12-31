//! Cleanup Graphics in the footprint editor: that of a board, and drawings taken into the pads they lie on.
use super::*;
use super::outset::Asked;
use crate::engine::tidy_drawings::{Drawings, Tidying};

const REDUNDANT: usize = 0;
const RECTANGLES: usize = 1;
const PADS: usize = 2;

pub(super) fn rows() -> Vec<Field> {
    let row = |label: &str, value: &str| Field { label: label.into(), path: vec![], index: 0, kind: FieldKind::Flag, value: value.into() };
    vec![row("Empty and double ones", "yes"), row("Four lines to a rectangle", "yes"), row("Merge into pads", "no")]
}

/// A drawing of a footprint as one of a board, or the other way round.
pub(super) fn renamed(n: &Sexpr, from: &str, to: &str) -> Sexpr {
    let mut n = n.clone();
    if let Some(rest) = n.key().strip_prefix(from) {
        let key = format!("{to}{rest}");
        n.items_mut()[0] = crate::editors::sexpr::atom(&key);
    }
    n
}
/// Does what is ticked, and says what it did.
fn clean(cell: &mut Sexpr, how: Tidying, pads: bool) -> Result<String, String> {
    let mut said = vec![];
    let many = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    if how != Tidying::default() {
        let all = cell.items().iter().enumerate().filter(|(_, n)| {
            matches!(n.key(), "fp_line" | "fp_rect" | "fp_circle" | "fp_arc" | "fp_curve") && !n.flag("locked")
        }).map(|(i, n)| (i as u64, renamed(n, "fp_", "gr_"))).collect();
        let found = Drawings::of(all).clean(how);
        let gone: Vec<usize> = found.gone().map(|i| i as usize).collect();
        for (n, what) in [(found.nothing.len(), "empty drawing"), (found.twice.len(), "double drawing")] {
            said.extend((n > 0).then(|| format!("{} deleted", many(n, what))));
        }
        let made: Vec<Sexpr> = found.rectangles.iter().map(|r| renamed(&r.1, "gr_", "fp_")).collect();
        said.extend((!made.is_empty()).then(|| format!("{} turned into {}", many(4 * made.len(), "line"), many(made.len(), "rectangle"))));
        pad_shapes::take_out(cell, &gone);
        footprint_editor::insert(cell, made);
    }
    if pads {
        let [drawings, into] = pad_shapes::merge_all(cell)?;
        said.extend((drawings > 0).then(|| format!("{} merged into {}", many(drawings, "drawing"), many(into, "pad"))));
    }
    if said.is_empty() { Err("Nothing to clean up".into()) } else { Ok(said.join(", ")) }
}

impl LibraryEditor {
    pub(super) fn open_cleanup(&mut self, cx: &mut Context<Self>) {
        if self.pad.is_some() {
            self.message = Some("Finish the pad first".into());
        } else {
            self.ask_rows(Asked::Cleanup);
        }
        cx.notify();
    }
    pub(super) fn make_cleanup(&mut self, cx: &mut Context<Self>) {
        let Some(rows) = self.outset.clone() else { return };
        let yes = |i: usize| rows[i].value == "yes";
        let how = Tidying { redundant: yes(REDUNDANT), rectangles: yes(RECTANGLES), outline: None };
        let pads = yes(PADS);
        if let Some(said) = self.edit(cx, |cell| clean(cell, how, pads)) {
            self.keep_rows(rows);
            self.selected.clear();
            self.message = Some(said);
            self.sync(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;
    use core::prelude::v1::test;

    #[test]
    fn drawings_are_cleaned_and_go_into_pads_but_not_into_net_ties() {
        let line = |a: &str, b: &str, id: &str, layer: &str| format!("(fp_line (start {a}) (end {b}) (stroke (width 0.2) (type solid)) (layer \"{layer}\") (uuid \"{id}\"))");
        let pad = |n: &str, x: f64| format!("(pad \"{n}\" smd rect (at {x} 0) (size 1 1) (layers \"F.Cu\") (uuid \"p{x}\"))");
        let parts = [
            line("0 5", "4 5", "a", "F.SilkS"), line("4 5", "4 8", "b", "F.SilkS"), line("0 8", "4 8", "c", "F.SilkS"), line("0 5", "0 8", "d", "F.SilkS"),
            line("0 5", "4 5", "e", "F.SilkS"), line("9 9", "9 9", "f", "F.SilkS"),
            // From pad 1 to pad 2, from a tied one to nowhere, and beside pad 1 without touching it.
            line("0 0", "3 0", "g", "F.Cu"), line("10 0", "12 0", "h", "F.Cu"), line("-2 1", "2 1", "i", "F.Cu"),
            pad("1", 0.), pad("2", 3.), pad("A,B", 10.), pad("A", 20.),
        ];
        let cell = parse(&format!("(footprint \"x\" (net_tie_pad_groups \"A\\\\,B, 9\") {} (group \"\" (uuid \"y\") (members \"a\" \"e\" \"g\")) (group \"\" (uuid \"z\") (members \"y\" \"i\")))", parts.join(" "))).unwrap();
        let all = Tidying { redundant: true, rectangles: true, outline: None };
        let mut c = cell.clone();
        assert_eq!(clean(&mut c, all, true).unwrap(), "1 empty drawing deleted, 1 double drawing deleted, 4 lines turned into 1 rectangle, 1 drawing merged into 1 pad");
        let keys = |k: &str| c.items().iter().filter(|n| n.key() == k).count();
        assert_eq!((keys("fp_rect"), keys("fp_line"), keys("pad")), (1, 2, 4));
        let shapes: Vec<bool> = c.all("pad").map(|p| p.get("primitives").is_some()).collect();
        assert_eq!(shapes, [true, false, false, false]);
        // The inner group has nothing left, the outer one keeps what it has besides.
        assert_eq!((keys("group"), c.at(&["group", "members"]).unwrap().compact()), (1, "(members \"i\")".into()));
        // Nothing more to do, and nothing asked for.
        assert!(clean(&mut c, all, true).is_err() && clean(&mut cell.clone(), Tidying::default(), false).is_err());
    }

    #[test]
    fn cleanup_graphics_in_footprint_editor_matches_kicad_174() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/real/dialogs");
        let in_tree = parse(&std::fs::read_to_string(dir.join("fp_cleanup_in.kicad_pcb")).unwrap()).unwrap();
        let want_tree = parse(&std::fs::read_to_string(dir.join("fp_cleanup_174.kicad_pcb")).unwrap()).unwrap();
        let mut got_fp = in_tree.get("footprint").expect("input footprint").clone();
        let want_fp = want_tree.get("footprint").expect("174 footprint");

        let all = Tidying { redundant: true, rectangles: true, outline: None };
        let summary = clean(&mut got_fp, all, true).expect("cleanup succeeded");
        assert!(summary.contains("1 empty drawing deleted"), "summary={summary}");
        assert!(summary.contains("1 double drawing deleted"), "summary={summary}");
        assert!(summary.contains("4 lines turned into 1 rectangle"), "summary={summary}");
        assert!(summary.contains("1 drawing merged into 1 pad"), "summary={summary}");

        let nm = |v: f64| (v * 1e6).round() as i64;
        let layer_of = |n: &Sexpr| n.get("layer").map(|l| l.arg(0)).unwrap_or_default();
        let rects = |fp: &Sexpr| -> Vec<(String, [i64; 4])> {
            let mut v: Vec<_> = fp.all("fp_rect").map(|r| {
                let a = r.xy("start").unwrap();
                let b = r.xy("end").unwrap();
                (layer_of(r), [nm(a[0].min(b[0])), nm(a[1].min(b[1])), nm(a[0].max(b[0])), nm(a[1].max(b[1]))])
            }).collect();
            v.sort();
            v
        };
        assert_eq!(rects(&got_fp), rects(want_fp));

        // Silkscreen lines: 0 remaining (4 merged into fp_rect, 1 duplicate and 1 zero-length deleted).
        let silk_lines = |fp: &Sexpr| fp.all("fp_line").filter(|l| layer_of(l) == "F.SilkS").count();
        assert_eq!(silk_lines(&got_fp), 0);
        assert_eq!(silk_lines(want_fp), 0);

        // Pad "1": converted to custom pad with identical options and merged gr_line primitive to 1 nm.
        let pad_summary = |fp: &Sexpr| {
            let p = fp.all("pad").find(|p| p.arg(0) == "1").expect("pad 1");
            let kind = (p.arg(1), p.arg(2));
            let at = p.xy("at").unwrap();
            let sz = p.xy("size").unwrap();
            let clr = p.at(&["options", "clearance"]).map(|n| n.arg(0)).unwrap_or_default();
            let anc = p.at(&["options", "anchor"]).map(|n| n.arg(0)).unwrap_or_default();
            let mut prims: Vec<_> = p.get("primitives").into_iter().flat_map(|pr| pr.all("gr_line")).map(|g| {
                let mut a = g.xy("start").unwrap();
                let mut b = g.xy("end").unwrap();
                if (b[0], b[1]) < (a[0], a[1]) { std::mem::swap(&mut a, &mut b); }
                let w = g.get("width").and_then(|c| c.num(0))
                    .or_else(|| g.at(&["stroke", "width"]).and_then(|c| c.num(0)))
                    .unwrap_or(0.0);
                ([nm(a[0]), nm(a[1]), nm(b[0]), nm(b[1])], nm(w))
            }).collect();
            prims.sort();
            (kind, [nm(at[0]), nm(at[1])], [nm(sz[0]), nm(sz[1])], clr, anc, prims)
        };
        assert_eq!(pad_summary(&got_fp), pad_summary(want_fp));

        // Documented departure: KiCad 17.4 leaves the merged F.Cu fp_line (0,0)-(1.5,0) behind in the
        // footprint, whereas ours removes it; the untouched F.Cu line (-2,2)-(2,2) matches to 1 nm.
        let cu_lines = |fp: &Sexpr| -> Vec<[i64; 4]> {
            let mut v: Vec<_> = fp.all("fp_line").filter(|l| layer_of(l) == "F.Cu").map(|l| {
                let mut a = l.xy("start").unwrap();
                let mut b = l.xy("end").unwrap();
                if (b[0], b[1]) < (a[0], a[1]) { std::mem::swap(&mut a, &mut b); }
                [nm(a[0]), nm(a[1]), nm(b[0]), nm(b[1])]
            }).collect();
            v.sort();
            v
        };
        let got_cu = cu_lines(&got_fp);
        let want_cu = cu_lines(want_fp);
        assert_eq!(got_cu, vec![[-2_000_000, 2_000_000, 2_000_000, 2_000_000]]);
        assert_eq!(want_cu, vec![[-2_000_000, 2_000_000, 2_000_000, 2_000_000], [0, 0, 1_500_000, 0]]);
    }
}
