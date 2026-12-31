use super::gesture::{Ratline, band, ribbon_half_width, simplify, sweep};
use super::{Asked, Link, Offer, Sketch, Told, chosen};
use crate::canvas::XY;
use core::prelude::v1::test;
use serde_json::json;
use std::time::{Duration, Instant};

const PX: f64 = 0.1;

/// Four connections from pads at x 0 to pads at x 20, one below the other.
fn four() -> Sketch {
    let mut s = Sketch::new(vec![], false);
    s.lines = (0..4).map(|i| {
        let y = f64::from(i) * 2.;
        let at = [[0., y], [20., y]];
        (Link { net: format!("N{i}"), ids: [10 + i as u64, 20 + i as u64], at }, Ratline { at, reach: [0.5; 2], size: [2., 1.] })
    }).collect();
    s
}
fn drag(s: &mut Sketch, path: &[XY], shift: bool) -> Told {
    let now = Instant::now();
    assert!(!s.down(path[0], shift, 1, now));
    path[1..].iter().for_each(|p| s.moved(*p, PX, true));
    s.up(path[path.len() - 1], PX, now)
}
fn nets(s: &Sketch) -> Vec<&str> {
    s.links.iter().map(|l| l.net.as_str()).collect()
}
fn offer(s: &Sketch, guide: Vec<XY>, failed: Vec<usize>) -> Offer {
    Offer { guide, routed: s.links.len() - failed.len(), of: s.links.len(), failed, ..Offer::default() }
}

#[test]
fn a_stroke_picks_what_it_touches_in_the_order_it_meets_it() {
    let s = four();
    let hit = |a, b| sweep([a, b], s.lines.iter().map(|l| &l.1), 0.6);
    assert_eq!(hit([10., 7.], [10., 1.]), [3, 2, 1]);
    // The brush and the pad's own size count at an end, but not beside the line.
    assert_eq!(hit([-1., 2.], [-1., 2.]), [1]);
    assert!(hit([-1.2, 2.], [-1.2, 2.]).is_empty() && hit([10., 1.], [10., 1.]).is_empty());
    // Along a line it is touched too.
    assert_eq!(hit([5., 4.], [8., 4.]), [2]);
}
#[test]
fn a_guide_keeps_only_the_points_that_matter() {
    let hand = [[0., 0.], [1., 0.05], [2., -0.05], [3., 0.], [3., 0.], [3.05, 2.], [3., 4.]];
    assert_eq!(simplify(&hand, 0.2), [[0., 0.], [3., 0.], [3., 4.]]);
    assert_eq!(simplify(&hand[..2], 0.2), hand[..2]);
    assert_eq!(simplify(&[[1., 1.], [1., 1.]], 0.2), [[1., 1.]]);
}
#[test]
fn the_ribbon_is_as_wide_as_the_bundle() {
    // 0.2 + 0.3 + 0.2, a gap of 0.2 and one of 0.25, and 0.25 beside it.
    assert!((ribbon_half_width(&[0.2, 0.3, 0.2], &[0.2, 0.2, 0.25]) - 0.7).abs() < 1e-9);
    assert_eq!(ribbon_half_width(&[], &[]), 0.);
}
#[test]
fn a_band_is_one_outline_round_the_whole_line() {
    let area = |all: &[Vec<XY>]| all.iter().map(|p| (0..p.len()).map(|i| { let (a, b) = (p[i], p[(i + 1) % p.len()]); a[0] * b[1] - b[0] * a[1] }).sum::<f64>() / 2.).sum::<f64>().abs();
    let straight = band(&[[0., 0.], [10., 0.], [10., 0.]], 1.);
    // 10 by 2 with half a circle at each end.
    assert!((area(&straight) - 20. - std::f64::consts::PI).abs() < 0.05, "{}", area(&straight));
    let b = straight[0].iter().fold([9., 9., -9., -9.], |b: [f64; 4], p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]);
    assert!(b[0] > -1.001 && b[0] < -0.95 && b[2] < 11.001 && b[2] > 10.95 && b[1] > -1.001 && b[3] < 1.001);
    // A corner counts once, and so does where it crosses itself; what a loop goes round stays open.
    let corner = band(&[[0., 0.], [10., 0.], [10., 10.]], 1.);
    assert!(corner.len() == 1 && (area(&corner) - 40. - std::f64::consts::PI - (std::f64::consts::PI / 4. - 1.)).abs() < 0.1, "{}", area(&corner));
    let ring = band(&[[0., 0.], [20., 0.], [20., 20.], [10., 20.], [10., -10.]], 1.);
    assert!(ring.len() == 1 && area(&ring) < 2. * 80. + 4. && area(&ring) > 140., "{}", area(&ring));
    assert!(band(&[[1., 1.]], 1.).is_empty());
}
#[test]
fn picked_ends_go_before_connections_that_only_touch_them() {
    let s = four();
    let of = |picks: Vec<Vec<u64>>| chosen(&s.lines, &picks).into_iter().map(|l| l.ids).collect::<Vec<_>>();
    // From the end that was picked, whichever it is.
    assert_eq!(of(vec![vec![10], vec![21]]), [[10, 20], [21, 11]]);
    // Between two of them the others are left out, and it starts at the smaller one.
    assert_eq!(of(vec![vec![10, 20, 11]]), [[20, 10]]);
    assert!(of(vec![vec![99]]).is_empty());
}
#[test]
fn it_picks_then_guides_then_routes_and_goes_back_the_same_way() {
    let mut s = four();
    assert_eq!(drag(&mut s, &[[10., -1.], [10., 1.], [10., 3.]], false), Told::Nothing);
    assert_eq!(nets(&s), ["N0", "N1"]);
    assert_eq!(drag(&mut s, &[[10., 5.], [10., 7.]], true), Told::Nothing);
    assert_eq!(nets(&s), ["N0", "N1", "N3"]);
    // By free hand it is done by letting go.
    let Told::Route(guide) = drag(&mut s, &[[0., 3.], [5., 3.], [10., 3.], [10., 9.]], false) else { panic!("no guide") };
    assert_eq!(guide, [[0., 3.], [10., 3.], [10., 9.]]);
    assert!(s.points.is_empty());

    s.offer = Some(offer(&s, guide.clone(), vec![2]));
    assert_eq!(s.words("F.Cu").as_deref(), Some("2 of 3 routed"));
    assert!(s.steps(Default::default()).0.starts_with("Step 3 of 3"));
    // Back to the guide's points, then one by one, then the picks.
    for left in (0..=3).rev() {
        assert!(s.step_back());
        assert_eq!(s.points, guide[..left]);
    }
    assert!(s.step_back());
    assert_eq!(nets(&s), ["N0", "N1"]);
    assert!(s.step_back() && s.links.is_empty() && !s.step_back() && !s.busy());
}
#[test]
fn clicks_draw_a_guide_and_a_double_click_routes_once() {
    let mut s = four();
    let start = Instant::now();
    let click = |s: &mut Sketch, at: XY, count: usize, after: u64| {
        let now = start + Duration::from_millis(after);
        if s.down(at, false, count, now) { s.answer() } else { s.up(at, PX, now) }
    };
    assert_eq!(click(&mut s, [0., 0.], 1, 0), Told::Nothing);
    assert_eq!(nets(&s), ["N0"]);
    assert_eq!(click(&mut s, [1., 5.], 1, 1000), Told::Nothing);
    assert_eq!(click(&mut s, [15., 5.], 1, 2000), Told::Nothing);
    assert_eq!(click(&mut s, [15., 5.], 2, 2100), Told::Route(vec![[1., 5.], [15., 5.]]));
    // The third click of a fast hand is not yet a yes to the routes.
    s.offer = Some(offer(&s, vec![], vec![]));
    assert_eq!(click(&mut s, [15., 5.], 3, 2200), Told::Nothing);
    assert_eq!(click(&mut s, [15., 5.], 1, 3000), Told::Keep);
    // Nor is the rest of the click that kept them another answer.
    assert_eq!(click(&mut s, [15., 5.], 2, 3100), Told::Nothing);
}
#[test]
fn esc_leaves_only_when_nothing_is_held() {
    let mut s = four();
    drag(&mut s, &[[10., -1.], [10., 1.]], false);
    s.points = vec![[0., 0.], [5., 5.]];
    s.offer = Some(offer(&s, vec![], vec![]));
    assert!(s.cancel() && s.offer.is_none() && s.points.len() == 2);
    assert!(s.cancel() && s.points.is_empty() && nets(&s) == ["N0"]);
    assert!(!s.cancel());
    // While it looks for ways, that is what is given up.
    s.asked = Some(Asked { guide: vec![], layer: "F.Cu".into(), revision: 1, answer: Default::default() });
    assert_eq!(s.answer(), Told::Nothing);
    assert!(s.cancel() && s.asked.is_none() && !s.links.is_empty());
}
#[test]
fn an_answer_is_read_with_its_tracks_and_vias() {
    let reply = json!({ "error": "", "routed": 1, "vias": 1, "length_nm": 5_000_000, "elapsed_ms": 1240, "timed_out": false, "failed": [1], "items": [
        "(segment (start 0 0) (end 3 4) (width 0.25) (layer \"F.Cu\") (net \"A\") (uuid \"70000000-0000-4000-8000-000000000001\"))",
        "(via (at 3 4) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (net \"A\") (uuid \"70000000-0000-4000-8000-000000000002\"))"] });
    let offer = Offer { of: 2, ..Offer::read(&reply).unwrap() };
    assert_eq!(offer.tracks, [([0., 0.], [3., 4.], 0.25)]);
    assert_eq!((offer.vias.clone(), offer.items.len(), offer.length), (vec![([3., 4.], 0.6)], 2, 5.));
    assert_eq!(offer.summary(), "Routed 1 of 2 connections with 1 vias in 1.2 s.");
    assert_eq!(Offer::read(&json!({ "error": "the board cannot be read" })).unwrap_err(), "the board cannot be read");
}
