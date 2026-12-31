use super::{Bit, Drawing, Manner, Shape, dxf, far, svg, through};
use crate::editors::sexpr::Sexpr;

fn dxf_of(entities: &str) -> Drawing {
    let text = format!("0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n{}\n0\nENDSEC\n0\nEOF\n", entities.replace(' ', "\n"));
    dxf::read(text.as_bytes(), 1.).unwrap()
}
fn near(a: [f64; 2], b: [f64; 2]) {
    assert!(far(a, b) < 1e-6, "{a:?} is not {b:?}");
}
fn made(d: &Drawing, board: bool, gap: f64) -> super::Made {
    d.items(&Manner { board, scale: 1., origin: [0.; 2], width: 0.1, layer: &|_| Some("Edge.Cuts".into()), gap, group: None }).unwrap()
}
fn size(ring: &[[f64; 2]]) -> f64 {
    (0..ring.len()).map(|i| (ring[i], ring[(i + 1) % ring.len()])).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f64>() / 2.
}

#[test]
fn a_bulge_is_an_arc_on_the_right_of_the_way() {
    // A half circle from (0,0) to (2,0): with a bulge of 1 it goes round below.
    let d = dxf_of("0 LWPOLYLINE 8 cut 70 1 10 0 20 0 42 1 10 2 20 0 42 0");
    let [a, b] = &d.pieces[..] else { panic!("{:?}", d.pieces) };
    let Shape::Bit(Bit::Arc(p, m, q)) = a.shape else { panic!() };
    near(p, [0., 0.]);
    near(m, [1., 1.]);
    near(q, [2., 0.]);
    assert_eq!(b.shape, Shape::Bit(Bit::Line([2., 0.], [0., 0.])));
    assert_eq!(a.layer, "cut");
}
#[test]
fn an_arc_goes_against_the_clock() {
    let d = dxf_of("0 ARC 8 0 10 0 20 0 40 10 50 350 51 10");
    let Shape::Bit(Bit::Arc(_, m, _)) = d.pieces[0].shape else { panic!() };
    near(m, [10., 0.]);
    // Seen from below it is mirrored.
    let d = dxf_of("0 ARC 8 0 10 0 20 0 40 10 50 350 51 10 210 0 220 0 230 -1");
    let Shape::Bit(Bit::Arc(_, m, _)) = d.pieces[0].shape else { panic!() };
    near(m, [-10., 0.]);
}
#[test]
fn splines_keep_their_form() {
    // One piece of the third degree is its own control points.
    let d = dxf_of("0 SPLINE 8 0 71 3 40 0 40 0 40 0 40 0 40 1 40 1 40 1 40 1 10 0 20 0 10 1 20 2 10 3 20 2 10 4 20 0");
    assert_eq!(d.pieces[0].shape, Shape::Bit(Bit::Curve([[0., 0.], [1., -2.], [3., -2.], [4., 0.]])));
    // A quarter circle with weights.
    let d = dxf_of("0 SPLINE 8 0 71 2 40 0 40 0 40 0 40 1 40 1 40 1 41 1 41 0.70710678118654757 41 1 10 1 20 0 10 1 20 1 10 0 20 1");
    let mut points = vec![];
    for p in &d.pieces {
        let Shape::Bit(b) = &p.shape else { panic!() };
        b.flat(1e-4, &mut points);
    }
    assert!(points.iter().all(|p| (p[0].hypot(p[1]) - 1.).abs() < 2e-5), "{points:?}");
    near(points[points.len() - 1], [0., -1.]);
}
#[test]
fn blocks_are_put_in_place() {
    let text = "0 SECTION 2 BLOCKS 0 BLOCK 2 hole 10 1 20 0 0 CIRCLE 8 0 10 2 20 0 40 1 0 ENDBLK 0 ENDSEC \
        0 SECTION 2 ENTITIES 0 INSERT 2 hole 8 drills 10 10 20 0 41 2 42 2 50 90 70 2 44 5 0 INSERT 2 hole 8 drills 10 0 20 0 41 2 42 1 0 ENDSEC 0 EOF"
        .split_whitespace().collect::<Vec<_>>().join("\n");
    let d = dxf::read(text.as_bytes(), 25.4).unwrap();
    assert!(!d.sized);
    // One to the right of its base, turned up and twice as large; the second copy a step further up.
    let Shape::Circle(c, r) = d.pieces[0].shape else { panic!() };
    near(c, [254., -50.8]);
    assert!((r - 50.8).abs() < 1e-9);
    let Shape::Circle(c, _) = d.pieces[1].shape else { panic!() };
    near(c, [254., -177.8]);
    // Stretched, it is an ellipse.
    assert_eq!(d.pieces.len(), 3);
    let Shape::Ellipse(o) = d.pieces[2].shape else { panic!() };
    near(o.center, [50.8, 0.]);
    near([o.long, o.short], [50.8, 25.4]);
    assert!(d.pieces.iter().all(|p| p.layer == "drills"));
}
const QUARTER: &str = "0 ELLIPSE 10 10 20 5 11 4 21 0 40 0.5 41 0 42 1.5707963267948966";

#[test]
fn dxf_ellipses_keep_world_axes_and_project_the_minor_axis() {
    let d = dxf_of("0 ELLIPSE 10 2 20 1 11 3 21 4 40 0.4 0 ELLIPSE 11 5 40 0.5 220 0.6 230 0.8");
    for board in [true, false] {
        let out = made(&d, board, 0.);
        assert_eq!(out.items.len(), 2);
        assert_eq!(out.items[0].key(), if board { "gr_ellipse" } else { "ellipse" });
        let o = crate::engine::ellipses::read(&out.items[0]).unwrap();
        near(o.center, [2., -1.]);
        near([o.long, o.short], [5., 2.]);
        near(o.at(180.), [5., -5.]);
        let tilted = crate::engine::ellipses::read(&out.items[1]).unwrap();
        near([tilted.long, tilted.short], [5., 2.]);
        assert_eq!(out.loose, 0);
    }
}

#[test]
fn dxf_arc_bounds_and_gap_closure_follow_the_reflected_sweep() {
    let d = dxf_of(QUARTER);
    let [x, y, right, bottom] = d.area(|_| true).unwrap();
    near([x, y], [10., -7.]);
    near([right, bottom], [14., -5.]);
    for board in [true, false] {
        let out = made(&d, board, 0.);
        assert_eq!(out.loose, 2);
        assert_eq!(out.items[0].key(), if board { "gr_ellipse_arc" } else { "ellipse_arc" });
        let o = crate::engine::ellipses::read(&out.items[0]).unwrap();
        let [start, end] = o.ends().unwrap();
        near(start, [10., -7.]);
        near(end, [14., -5.]);
        near(o.part.unwrap(), [270., 0.]);
    }
    let other = dxf_of(&format!("{QUARTER} 230 -1 0 LINE 10 14.01 20 5 11 10 21 3"));
    let out = made(&other, true, 0.02);
    assert_eq!((out.closed, out.loose), (1, 0));
    near(out.items[1].xy("start").unwrap(), [14., -5.]);
    let o = crate::engine::ellipses::read(&out.items[0]).unwrap();
    near(o.part.unwrap(), [0., 90.]);
}

#[test]
fn stretched_block_arc_preserves_midpoint_and_interior_extrema() {
    let text = "0 SECTION 2 BLOCKS 0 BLOCK 2 half 0 ELLIPSE 11 3 21 4 40 0.5 41 0 42 3.141592653589793 0 ENDBLK 0 ENDSEC \
        0 SECTION 2 ENTITIES 0 INSERT 2 half 41 2 42 1 0 ENDSEC 0 EOF"
        .split_whitespace().collect::<Vec<_>>().join("\n");
    let d = dxf::read(text.as_bytes(), 1.).unwrap();
    let Shape::Ellipse(o) = d.pieces[0].shape else { panic!() };
    let [start, end] = o.ends().unwrap();
    near(start, [-6., 4.]);
    near(end, [6., -4.]);
    near(o.at(o.part.unwrap()[0] + 90.), [-4., -1.5]);
    let [x, y, right, bottom] = d.area(|_| true).unwrap();
    near([x, y], [-52_f64.sqrt(), -18.25_f64.sqrt()]);
    near([right, bottom], [6., 4.]);
}

#[test]
fn letters_lose_their_codes() {
    let read = |t: &str, s| dxf::letters(t, s);
    assert_eq!(read(r"%%c5 %%p0.1 \U+00b5m", false), "⌀5 ±0.1 µm");
    assert_eq!(read(r"{\fArial|b1;Top}\Player \OCS\o \S1#2;", true), "Top\nlayer ~{CS} ^{1}/_{2}");
}
#[test]
fn gaps_close_and_loose_ends_are_counted() {
    let d = dxf_of("0 LINE 8 0 10 0 20 0 11 10 21 0 0 LINE 8 0 10 10.01 20 0 11 10 21 5");
    assert_eq!((made(&d, true, 0.).closed, made(&d, true, 0.).loose), (0, 4));
    let m = made(&d, true, 0.05);
    assert_eq!((m.closed, m.loose), (1, 2));
    assert_eq!(m.items[0].xy("end"), m.items[1].xy("start"));
}
#[test]
fn holes_are_cut_out_of_areas() {
    let text = r##"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="10mm" viewBox="0 0 20 10">
        <path fill="#1f6feb" fill-rule="evenodd" d="M0 0H10V10H0Z M2 2H4V4H2Z M6 6H8V8H6Z"/>
        <circle cx="15" cy="5" r="2" fill="none" stroke="black" stroke-width="0.5"/><text opacity="0" x="1" y="1">hidden search text</text></svg>"##;
    let d = svg::read(text.as_bytes()).unwrap();
    assert!(d.left_out.is_empty());
    let m = made(&d, true, 0.);
    assert_eq!(m.items.iter().map(Sexpr::key).collect::<Vec<_>>(), ["gr_poly", "gr_circle"]);
    let ring: Vec<[f64; 2]> = m.items[0].get("pts").unwrap().all("xy").map(|p| [p.num(0).unwrap(), p.num(1).unwrap()]).collect();
    assert!((size(&ring).abs() - 92.).abs() < 1e-3, "{ring:?}");
    let circle = &m.items[1];
    let (c, e) = (circle.xy("center").unwrap(), circle.xy("end").unwrap());
    assert!(far(c, [15., 5.]) < 1e-4 && (far(c, e) - 2.).abs() < 2e-3, "{c:?} {e:?}");
    let sheet = made(&d, false, 0.);
    assert_eq!(sheet.items[0].at(&["fill", "color"]).unwrap().num(2), Some(235.));
}
#[test]
fn flat_arcs_become_curves_that_follow_them() {
    let (a, m, b) = ([0., 0.], [500., 10.], [1000., 0.]);
    let (c, r) = through(a, m, b).unwrap();
    let mut points = vec![];
    super::curves(a, m, b).iter().for_each(|x| x.flat(0.001, &mut points));
    assert!(points.iter().all(|p| (far(*p, c) - r).abs() < 0.005));
}

/// Reads KB_DRAWING and says what is in it.
#[test]
#[ignore = "KB_DRAWING with a DXF or SVG file"]
fn a_real_drawing_opens() {
    for path in crate::test_files::listed("KB_DRAWING").iter().map(String::as_str) {
        let from = std::time::Instant::now();
        match Drawing::open(path.as_ref(), 1.) {
            Ok(d) => {
                let read = from.elapsed();
                let [x, y, ..] = d.area(|_| true).unwrap();
                let m = d.items(&Manner { board: true, scale: 1., origin: [x, y], width: 0.1, layer: &|_| Some("Edge.Cuts".into()), gap: 0., group: None }).unwrap();
                println!("{path}: {} pieces {read:?}, {} items {:?}, {} loose, area {:?}, left out {:?}, layers {:?}", d.pieces.len(), m.items.len(), from.elapsed(), m.loose, d.area(|_| true), d.left_out, d.layers());
            }
            Err(e) => println!("{path}: {e}"),
        }
    }
}

#[test]
#[ignore = "requires an installed system font with Latin and Greek glyphs"]
fn svg_text_follows_viewbox_and_nested_transforms() {
    let read = |transform: &str| {
        let text = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="80mm" height="40mm" viewBox="0 0 40 20">
            <g transform="{transform}"><text x="1" y="7" fill="#0088aa" font-size="4" font-family="MissingTestFont, sans-serif">B<tspan>Ω±</tspan></text></g></svg>"##);
        svg::read(text.as_bytes()).unwrap()
    };
    let a = read("translate(0 0)");
    let b = read("translate(12 2) scale(1.5)");
    assert!(b.left_out.is_empty() && !b.pieces.is_empty());
    let bounds = a.area(|_| true).unwrap();
    let moved = b.area(|_| true).unwrap();
    for i in 0..4 {
        let expected = bounds[i] * 1.5 + [24., 4.][i % 2];
        assert!((moved[i] - expected).abs() < 0.001, "{bounds:?} -> {moved:?}");
    }
    assert_eq!(b.pieces[0].fill_colour, Some([0, 136, 170]));
    for board in [true, false] {
        assert!(made(&b, board, 0.).items.len() >= 3);
    }
}

#[test]
fn dimensions_use_the_saved_picture_not_the_definition_point() {
    let text = "0 SECTION 2 BLOCKS 0 BLOCK 2 arrow 0 SOLID 10 0 20 0 11 1 21 1 12 1 22 -1 13 1 23 -1 0 ENDBLK \
        0 BLOCK 2 *D1 0 POINT 8 Defpoints 10 99 20 99 0 LINE 10 2 20 4 11 14 21 4 \
        0 INSERT 2 arrow 10 2 20 4 0 MTEXT 1 12mm 10 8 20 5 40 1 0 ENDBLK 0 ENDSEC \
        0 SECTION 2 ENTITIES 0 DIMENSION 8 dims 2 *D1 70 33 13 2 23 0 14 14 24 0 10 12 20 7 12 1 22 2 50 90 0 ENDSEC 0 EOF"
        .split_whitespace().collect::<Vec<_>>().join("\n");
    let d = dxf::read(text.as_bytes(), 1.).unwrap();
    assert!(d.left_out.is_empty());
    assert_eq!(d.pieces.len(), 3);
    assert!(d.pieces.iter().all(|p| p.layer == "dims"));
    assert_eq!(d.pieces[0].shape, Shape::Bit(Bit::Line([3., -6.], [15., -6.])));
    let Shape::Area(rings, _) = &d.pieces[1].shape else { panic!() };
    assert_eq!(rings[0].len(), 3);
    assert_eq!(rings[0][0], Bit::Line([3., -6.], [4., -7.]));
    let Shape::Text(t) = &d.pieces[2].shape else { panic!() };
    assert_eq!(t.text, "12mm");
    near(t.at, [9., -7.]);
    for board in [true, false] {
        assert_eq!(made(&d, board, 0.).items.len(), 3);
    }
}

const ALIGNED: &str = "0 DIMENSION 70 33 13 1 23 2 14 4 24 6 10 0 20 9 1 L=<>";

#[test]
fn unpictured_aligned_dimension_measures_again_after_scaling_and_moving() {
    let d = dxf_of(ALIGNED);
    assert!(d.left_out.is_empty());
    let out = d.items(&Manner { board: true, scale: 2., origin: [1., -2.], width: 0.2, layer: &|_| Some("F.Fab".into()), gap: 0., group: None }).unwrap();
    assert_eq!(out.items.len(), 1);
    let mut dim = crate::engine::Dimension::read(&out.items[0]).unwrap();
    near(dim.start, [0., 0.]);
    near(dim.end, [6., -8.]);
    near(dim.bar().1, [-2., -14.]);
    assert_eq!(dim.words.text, "L=10");
    dim.end = [0., -8.];
    dim.settle();
    assert_eq!(dim.words.text, "L=8");
    let sheet = made(&d, false, 0.);
    assert!(sheet.items.iter().any(|n| n.key() == "polyline"));
    assert!(sheet.items.iter().any(|n| n.key() == "text" && n.arg(0) == "L=5"));
}

#[test]
fn unpictured_linear_dimensions_use_the_explicit_axis_even_inside_the_rectangle() {
    for (angle, length, bar) in [(0, 3., [1., -3.]), (90, 4., [2., -2.])] {
        let d = dxf_of(&format!("0 DIMENSION 70 32 13 1 23 2 14 4 24 6 10 2 20 3 50 {angle}"));
        let out = made(&d, true, 0.);
        let dim = crate::engine::Dimension::read(&out.items[0]).unwrap();
        assert_eq!(dim.measure(), length);
        near(dim.bar().0, bar);
    }
    for extra in ["50 45", "52 30", "210 1", "50 0 220 1"] {
        let d = dxf_of(&format!("0 DIMENSION 70 32 13 1 23 2 14 4 24 6 10 2 20 3 {extra}"));
        assert_eq!(d.left_out["dimensions without graphics"], 1);
    }
}

#[test]
fn unpictured_dimension_honors_override_and_checks_bar_position() {
    let d = dxf_of(&ALIGNED.replace("L=<>", "REF"));
    let out = made(&d, true, 0.);
    let dim = crate::engine::Dimension::read(&out.items[0]).unwrap();
    assert_eq!(dim.instead.as_deref(), Some("REF"));
    let far = dxf_of("0 DIMENSION 70 32 13 0 23 0 14 5 24 0 10 5 20 2000");
    let result = far.items(&Manner { board: true, scale: 1., origin: [0.; 2], width: 0.1, layer: &|_| Some("F.Fab".into()), gap: 0., group: None });
    assert!(result.unwrap_err().contains("1 m"));
}

const RADIUS: &str = "0 DIMENSION 70 164 10 1 20 2 15 4 25 6 11 10 21 10 40 5";
const DIAMETER: &str = "0 DIMENSION 70 35 10 -3 20 -4 15 3 25 4";

#[test]
fn radial_measurement_scales_leader_label_and_radius() {
    let d = dxf_of(RADIUS);
    let out = d.items(&Manner { board: true, scale: 2., origin: [1., -2.], width: 0.2, layer: &|_| Some("F.Fab".into()), gap: 0., group: None }).unwrap();
    let mut dim = crate::engine::Dimension::read(&out.items[0]).unwrap();
    assert_eq!(dim.kind, super::dimensions::Kind::Radial);
    near(dim.start, [0., 0.]);
    near(dim.end, [6., -8.]);
    near(dim.knee(), [12., -16.]);
    near(dim.words.at, [18., -16.]);
    assert_eq!(dim.words.text, "R 10");
    dim.end = [0., -8.];
    dim.settle();
    assert_eq!(dim.words.text, "R 8");
    let flipped = dxf_of(&format!("{RADIUS} 230 -1 1 REF"));
    let dim = crate::engine::Dimension::read(&made(&flipped, true, 0.).items[0]).unwrap();
    near(dim.words.at, [-10., -10.]);
    near(dim.end, [4., -6.]);
    assert_eq!(dim.words.text, "REF");
}

#[test]
fn diametric_measurement_uses_both_rims_and_keeps_custom_prefix() {
    let d = dxf_of(DIAMETER);
    let mut dim = crate::engine::Dimension::read(&made(&d, true, 0.).items[0]).unwrap();
    assert_eq!(dim.kind, super::dimensions::Kind::Aligned);
    assert_eq!(dim.bar(), (dim.start, dim.end));
    assert_eq!(dim.words.text, "⌀10");
    dim.end = [0., 0.];
    dim.settle();
    assert_eq!(dim.words.text, "⌀5");
    let custom = dxf_of(&format!("{DIAMETER} 1 %%c<>mm"));
    let sheet = made(&custom, false, 0.);
    assert!(sheet.items.iter().any(|n| n.key() == "text" && n.arg(0) == "⌀10mm"));
    for code in [35, 36, 37] {
        let missing = dxf_of(&format!("0 DIMENSION 70 {code} 10 1 20 2"));
        assert_eq!(missing.left_out["dimensions without graphics"], 1);
    }
}

#[test]
fn missing_dimension_picture_is_reported() {
    let d = dxf_of("0 DIMENSION 2 *D2 10 12 20 7");
    assert_eq!(d.left_out["dimensions without graphics"], 1);
    assert!(d.pieces.is_empty());
}

#[test]
fn closed_svg_strokes_are_independent_unfilled_polygons() {
    let text = r##"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="10mm" viewBox="0 0 20 10">
        <path fill="none" stroke="#123456" stroke-width="0.25" transform="translate(1 1)"
          d="M0 0H8V8H0Z M2 2H5V5H2V2 M10 0Q14 8 18 0Z M10 8H15"/>
    </svg>"##;
    let d = svg::read(text.as_bytes()).unwrap();
    for board in [true, false] {
        let m = made(&d, board, 0.);
        assert_eq!(m.items.len(), 4);
        for (i, node) in m.items[..3].iter().enumerate() {
            assert_eq!(node.key(), if board { "gr_poly" } else { "polyline" });
            let ring: Vec<_> = node.get("pts").unwrap().all("xy").map(|p| [p.num(0).unwrap(), p.num(1).unwrap()]).collect();
            assert_eq!(ring.first() == ring.last(), !board);
            if i < 2 {
                assert_eq!(ring.len(), if board { 4 } else { 5 });
                assert!((size(&ring).abs() - [64., 9.][i]).abs() < 1e-3);
            } else {
                assert!(ring.len() > 8);
            }
            assert!((node.at(&["stroke", "width"]).unwrap().num(0).unwrap() - 0.25).abs() < 1e-5);
            if board {
                assert_eq!(node.get("fill").unwrap().arg(0), "no");
            } else {
                assert_eq!(node.at(&["fill", "type"]).unwrap().arg(0), "none");
                assert_eq!(node.at(&["stroke", "color"]).unwrap().num(2), Some(86.));
            }
        }
        assert_eq!(m.items[3].key(), if board { "gr_line" } else { "polyline" });
    }
}

#[test]
fn a_closed_two_point_svg_stroke_stays_visible() {
    let d = svg::read(br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10">
        <path fill="none" stroke="black" d="M0 0H10Z"/>
    </svg>"#).unwrap();
    let m = made(&d, true, 0.);
    assert!(!m.items.is_empty() && m.items.iter().all(|n| n.key() == "gr_line"));
}

#[test]
fn single_anchor_loop_and_crossing_stroke_keep_their_contours() {
    let d = svg::read(br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <path fill="none" stroke="black" d="M50 80C80 20 20 20 50 80Z M0 0L8 8H0L8 0Z"/>
    </svg>"#).unwrap();
    let m = made(&d, true, 0.);
    assert_eq!(m.items.iter().map(Sexpr::key).collect::<Vec<_>>(), ["gr_poly", "gr_poly"]);
    assert!(m.items[0].get("pts").unwrap().all("xy").count() > 8);
    assert_eq!(m.items[1].get("pts").unwrap().all("xy").count(), 4);
}

#[test]
fn svg_ellipses_use_native_axes_after_transform_and_import_scale() {
    let d = svg::read(br##"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="30mm" viewBox="0 0 40 30">
        <ellipse cx="10" cy="12" rx="5" ry="2" transform="rotate(30 10 12)" fill="#112233" stroke="#334455" stroke-width="0.25"/>
        <ellipse cx="20" cy="10" rx="1" ry="4" fill="none" stroke="black"/>
    </svg>"##).unwrap();
    for board in [true, false] {
        let m = d.items(&Manner { board, scale: 2., origin: [1., 2.], width: 0.1, layer: &|_| Some("F.SilkS".into()), gap: 0., group: None }).unwrap();
        assert_eq!(m.items.len(), 2);
        for (i, node) in m.items.iter().enumerate() {
            assert_eq!(node.key(), if board { "gr_ellipse" } else { "ellipse" });
            let o = crate::engine::ellipses::read(node).unwrap();
            assert!(far(o.center, [[18., 20.], [38., 16.]][i]) < 1e-4);
            assert!(far([o.long, o.short], [[10., 4.], [8., 2.]][i]) < 1e-4);
            assert!((o.turn - [30., 90.][i]).abs() < 1e-4, "{o:?}");
            if board {
                assert_eq!(node.get("fill").unwrap().arg(0), ["yes", "no"][i]);
            } else {
                assert_eq!(node.at(&["fill", "type"]).unwrap().arg(0), ["color", "none"][i]);
            }
        }
        assert!((m.items[0].at(&["stroke", "width"]).unwrap().num(0).unwrap() - 0.5).abs() < 1e-5);
    }
}

#[test]
fn reflected_sheared_svg_ellipse_has_exact_extents_and_area() {
    let d = svg::read(br#"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 20 20">
        <ellipse rx="5" ry="2" transform="matrix(-1 0 1 1 10 10)" fill="none" stroke="black"/>
    </svg>"#).unwrap();
    let Shape::Ellipse(o) = d.pieces[0].shape else { panic!("expected ellipse") };
    assert!((o.long * o.short - 10.).abs() < 1e-4);
    let dx = 29_f64.sqrt();
    let bounds = d.area(|_| true).unwrap();
    for (actual, expected) in bounds.into_iter().zip([10. - dx, 8., 10. + dx, 12.]) {
        assert!((actual - expected).abs() < 1e-4, "{bounds:?}");
    }
}

#[test]
fn four_curves_with_ellipse_anchors_but_wrong_handles_stay_an_outline() {
    let d = svg::read(br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20">
        <path fill="none" stroke="black" d="M15 10C15 12 15 12 10 12C5 12 5 12 5 10C5 8 5 8 10 8C15 8 15 8 15 10Z"/>
    </svg>"#).unwrap();
    assert!(matches!(d.pieces[0].shape, Shape::Outline(_)));
}

#[test]
#[ignore = "requires the real Blood library"]
fn native_svg_and_dxf_ellipse_reaches_board_and_sheet_clipboard_preview() {
    use crate::editors::sexpr::{atom, list, quote};
    let d = svg::read(br#"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="40">
        <ellipse cx="30" cy="20" rx="20" ry="8" fill="none" stroke="black" transform="rotate(25 30 20)"/>
    </svg>"#).unwrap();
    for drawing in [d, dxf_of(QUARTER), dxf_of("0 ELLIPSE 11 4 40 0.5")] {
        check_preview(&drawing);
    }
    fn check_preview(d: &Drawing) {
        for board in [true, false] {
            let items = made(d, board, 0.).items;
            assert_eq!(items.len(), 1);
            assert!(crate::engine::ellipses::read(&items[0]).is_some());
            let text = if board {
                let layers = list("layers", [list("44", [quote("Edge.Cuts"), atom("user")])]);
                list("kicad_pcb", [layers].into_iter().chain(items)).to_file()
            } else {
                items[0].to_file()
            };
            let preview = crate::engine::glimpse(&text, board).unwrap();
            assert!(!preview.shapes.is_empty(), "board={board}");
        }
    }
}

#[test]
fn opposite_handle_offsets_do_not_turn_a_distorted_svg_loop_into_a_circle() {
    let d = svg::read(br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20">
        <path fill="none" stroke="black" d="M15 10 C15 16.76142 12.76142 11 10 15 C7.23858 15 5 12.76142 5 10 C5 7.23858 7.23858 5 10 5 C12.76142 5 15 7.23858 15 10 Z"/>
        <path fill="red" d="M15 10 C15 12.762 12.762 15 10 15 C7.238 15 5 12.762 5 10 C5 7.238 7.238 5 10 5 C12.762 5 15 7.238 15 10 Z"/>
    </svg>"#).unwrap();
    let m = made(&d, true, 0.);
    assert_eq!(m.items.iter().map(Sexpr::key).collect::<Vec<_>>(), ["gr_poly", "gr_circle"]);
}

#[test]
#[ignore = "requires the real Blood library"]
fn recovered_dxf_dimension_reaches_board_preview() {
    use crate::editors::sexpr::{atom, list, quote};
    for source in [ALIGNED, RADIUS, DIAMETER] {
        let items = made(&dxf_of(source), true, 0.).items;
        let layers = list("layers", [list("44", [quote("Edge.Cuts"), atom("user")])]);
        let text = list("kicad_pcb", [layers].into_iter().chain(items)).to_file();
        let preview = crate::engine::glimpse(&text, true).unwrap();
        assert!(!preview.shapes.is_empty());
    }
}
