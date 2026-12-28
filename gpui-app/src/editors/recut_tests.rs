//! The cases of KiCad's `test_graphic_trim.cpp` and `test_graphic_extend.cpp`.
use super::{No, Outcome, Piece, Recut, len, sub};
use crate::canvas::XY;
use core::prelude::v1::test;

fn line(a: XY, b: XY) -> Piece {
    Piece::Line([a, b])
}
fn turned(c: XY, a: XY, degrees: f64) -> XY {
    let ([x, y], (s, k)) = (sub(a, c), degrees.to_radians().sin_cos());
    [(c[0] + x * k - y * s).round(), (c[1] + x * s + y * k).round()]
}
fn arc(c: XY, a: XY, degrees: f64) -> Piece {
    Piece::Arc([a, turned(c, a, degrees / 2.), turned(c, a, degrees)])
}
fn trim(p: Piece, at: XY, by: &[Piece]) -> Result<Outcome, No> {
    p.recut(Recut::Trim, at, by)
}
fn extend(p: Piece, at: XY, by: &[Piece]) -> Result<Outcome, No> {
    p.recut(Recut::Extend, at, by)
}
fn near(a: XY, b: XY) -> bool {
    len(sub(a, b)) <= 2.
}
const L: Piece = Piece::Line([[0., 0.], [100., 0.]]);
fn at(x: f64) -> Piece {
    line([x, -10.], [x, 10.])
}

#[test]
fn a_line_loses_the_piece_between_the_nearest_crossings() {
    assert_eq!(trim(L, [90., 2.], &[at(70.)]).unwrap().left, [line([0., 0.], [70., 0.])]);
    assert_eq!(trim(L, [10., -2.], &[at(70.)]).unwrap().left, [line([70., 0.], [100., 0.])]);
    let done = trim(L, [50., 3.], &[at(90.), at(10.), at(70.), at(30.)]).unwrap();
    assert_eq!(done.left, [line([0., 0.], [30., 0.]), line([70., 0.], [100., 0.])]);
    assert_eq!((done.shown, done.by), (vec![line([30., 0.], [70., 0.])], vec![3, 2]));
    // Two that cross it in one place cut it once.
    let done = trim(L, [90., 0.], &[at(50.), line([40., -10.], [60., 10.])]).unwrap();
    assert_eq!((done.left, done.by), (vec![line([0., 0.], [50., 0.])], vec![0]));
    let done = trim(line([-1e9, -100.], [1e9, 100.]), [5e8, 50.], &[line([0., -1000.], [0., 1000.])]).unwrap();
    assert_eq!(done.left, [line([-1e9, -100.], [0., 0.])]);
}
#[test]
fn a_line_that_only_ends_at_another_goes_whole() {
    let (stem, bar) = (line([5e4, 0.], [5e4, 1e5]), line([0., 0.], [1e5, 0.]));
    let done = trim(stem, [5e4, 5e4], &[bar]).unwrap();
    assert!(done.left.is_empty() && done.shown == [stem]);
    assert_eq!(trim(bar, [1e4, 0.], &[stem]).unwrap().left, [line([5e4, 0.], [1e5, 0.])]);
}
#[test]
fn trimming_says_why_not() {
    let along = line([20., 0.], [80., 0.]);
    assert_eq!(trim(L, [50., 0.], &[along]), Err(No::Unclear));
    assert_eq!(trim(L, [50., 0.], &[at(50.)]), Err(No::Unclear));
    assert_eq!(trim(L, [50., 0.], &[line([200., 0.], [300., 0.])]), Err(No::Nothing));
    assert_eq!(trim(line([9., 9.], [9., 9.]), [9., 9.], &[at(9.)]), Err(No::TooSmall));
    // One that lies along it does not spoil the crossing of another.
    assert_eq!(trim(L, [90., 0.], &[along, at(70.)]).unwrap().left, [line([0., 0.], [70., 0.])]);
}
#[test]
fn arcs_and_circles_are_cut_and_cut() {
    assert_eq!(trim(L, [95., 0.], &[arc([70., 0.], [60., 0.], 180.)]).unwrap().left, [line([0., 0.], [80., 0.])]);
    // One that only touches is a crossing too.
    let Piece::Line([_, end]) = trim(line([0., 0.], [1e5, 0.]), [9e4, 0.], &[arc([5e4, 1e4], [5e4, 0.], 180.)]).unwrap().left[0] else { panic!() };
    assert!(near(end, [5e4, 0.]));
    for way in [180., -180.] {
        let half = arc([0., 0.], [1e5, 0.], way);
        let Piece::Arc([from, middle, to]) = half else { panic!() };
        let cuts = [0.75, 0.25].map(|k| turned([0., 0.], [1e5, 0.], way * k));
        let done = trim(half, middle, &cuts.map(|p| line([0., 0.], p.map(|v| 2. * v)))).unwrap();
        let [Piece::Arc(a), Piece::Arc(b)] = done.left[..] else { panic!() };
        assert!(a[0] == from && near(a[2], cuts[1]) && near(b[0], cuts[0]) && b[2] == to);
        assert!(near(a[1], turned([0., 0.], [1e5, 0.], way / 8.)), "{a:?}");
    }
    let circle = Piece::Circle([0., 0.], 1e5);
    let done = trim(circle, [1e5, 0.], &[line([0., -2e5], [0., 2e5])]).unwrap();
    let [Piece::Arc([_, middle, _])] = done.left[..] else { panic!() };
    assert!(near(middle, [-1e5, 0.]), "{done:?}");
    assert_eq!(trim(circle, [0., 1e5], &[line([1e5, 0.], [3e5, 0.])]), Err(No::Nothing));
    let across = line([-2e5, 0.], [2e5, 0.]);
    assert_eq!(trim(across, [1.5e5, 0.], &[circle]).unwrap().left, [line([-2e5, 0.], [1e5, 0.])]);
    // Two circles, each cut by the other.
    let done = trim(circle, [1e5, 0.], &[Piece::Circle([1e5, 0.], 1e5)]).unwrap();
    let [Piece::Arc([a, m, b])] = done.left[..] else { panic!() };
    assert!(near(m, [-1e5, 0.]) && near(a, [5e4, 86603.]) && near(b, [5e4, -86603.]), "{done:?}");
}
#[test]
fn a_rectangle_comes_apart_into_lines() {
    let (r, cut) = (Piece::Rect([[1e5, 1e5], [0., 0.]]), line([5e4, -1e4], [5e4, 1e4]));
    let done = trim(r, [9e4, 0.], &[cut]).unwrap();
    assert_eq!(done.left.len(), 4);
    assert_eq!((done.left[0], &done.shown[..]), (line([0., 0.], [5e4, 0.]), &[line([5e4, 0.], [1e5, 0.])][..]));
    assert_eq!(trim(r, [9e4, 1e5], &[cut]), Err(No::Nothing));
    assert_eq!(trim(Piece::Rect([[0., 0.], [0., 1e5]]), [0., 4e4], &[line([-1e4, 5e4], [1e4, 5e4])]), Err(No::TooSmall));
    assert_eq!(trim(line([-2e5, 0.], [2e5, 0.]), [1.5e5, 0.], &[Piece::Rect([[-5e4, -5e4], [5e4, 5e4]])]).unwrap().left, [line([-2e5, 0.], [5e4, 0.])]);
}
#[test]
fn a_line_goes_on_to_the_next_shape() {
    let short = line([0., 0.], [10., 0.]);
    let done = extend(short, [9., 0.], &[at(30.), at(20.), at(5.)]).unwrap();
    assert_eq!((done.left, done.by), (vec![line([0., 0.], [20., 0.])], vec![1]));
    assert_eq!(extend(short, [1., 0.], &[at(-20.), at(20.)]).unwrap().left, [line([-20., 0.], [10., 0.])]);
    assert_eq!(extend(short, [9., 0.], &[arc([20., 0.], [15., 0.], 180.)]).unwrap().left, [line([0., 0.], [15., 0.])]);
    for no in [vec![], vec![at(5.)], vec![line([20., 0.], [30., 0.])], vec![line([30., 0.], [20., 0.])]] {
        assert_eq!(extend(short, [9., 0.], &no), Err(No::Nothing));
    }
    let Piece::Line([_, end]) = extend(line([0., 1e7], [1e7, 1e7]), [9e6, 1e7], &[arc([2e7, 0.], [2e7, 1e7], 180.)]).unwrap().left[0] else { panic!() };
    assert!(near(end, [2e7, 1e7]));
}
#[test]
fn an_arc_goes_on_or_closes() {
    let quarter = arc([0., 0.], [1e7, 0.], 90.);
    let Piece::Arc([start, _, end]) = quarter else { panic!() };
    // At its end it turns on, at its start back.
    let low = line([-1.5e7, 5e6], [-1e6, 5e6]);
    let Piece::Arc(on) = extend(quarter, end, &[low]).unwrap().left[0] else { panic!() };
    assert!(on[0] == start && near(on[2], [-8660254., 5e6]), "{on:?}");
    let Piece::Arc(back) = extend(quarter, start, &[low]).unwrap().left[0] else { panic!() };
    assert!(back[2] == end && near(back[0], [-8660254., 5e6]) && back[1][1] < 0., "{back:?}");
    assert_eq!(extend(quarter, end, &[]).unwrap().left, [Piece::Circle([0., 0.], 1e7)]);
    // Once it has come to a line, it closes, however the place it ends at was rounded.
    let slant = line([52e6, 46e6], [64e6, 51.7e6]);
    let on = extend(arc([6e7, 5e7], [65e6, 5e7], -90.), [6e7, 45e6], &[slant]).unwrap().left[0];
    let Piece::Arc([_, _, end]) = on else { panic!() };
    assert!(near(end, [55564073., 47692935.]), "{on:?}");
    for at in [[65e6, 5e7], end] {
        assert_eq!(extend(on, at, &[slant]).unwrap().left, [Piece::Circle([6e7, 5e7], 5e6)]);
    }
    // What it would reach is past the place where it closes.
    let chord = line([2e7, 8e7], [5e7, 8e7]);
    let wide = Piece::Arc([[2.5e7, 8.7e7], [3.5e7, 7e7], [4.5e7, 8.7e7]]);
    let Piece::Circle(c, _) = extend(wide, [4.5e7, 8.7e7], &[chord]).unwrap().left[0] else { panic!() };
    assert!(near(c, [35000000., 81441176.]));
    let large = arc([0., 0.], [1e8, 0.], 10.);
    let Piece::Arc([_, _, end]) = large else { panic!() };
    let to = line([6e7, 6e7], [1.2e8, 1e7]);
    let Piece::Arc([_, _, reached]) = extend(large, end, &[to]).unwrap().left[0] else { panic!() };
    assert!(to.off(reached) <= 1.);
}
