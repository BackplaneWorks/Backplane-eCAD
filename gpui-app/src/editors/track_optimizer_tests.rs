//! Small tracks, by hand after `pns_optimizer.cpp`.
use super::*;
use core::prelude::v1::test;

const MM: i64 = 1_000_000;
fn mm(line: &[[f64; 2]]) -> Vec<P> {
    line.iter().map(|p| p.map(|v| (v * 1e6).round() as i64)).collect()
}
fn free(line: &[[f64; 2]], corners: Corners, holds: [Option<Hold>; 2]) -> Option<Vec<P>> {
    optimized(&mm(line), MM / 5, corners, holds, &mut |_| Ok(true)).unwrap()
}

#[test]
fn directions_and_what_corners_cost() {
    let o = [0, 0];
    let all = [[0, -5], [5, -5], [5, 0], [5, 5], [0, 5], [-5, 5], [-5, 0], [-5, -5]];
    assert_eq!(all.map(|p| way(o, p)), [0, 1, 2, 3, 4, 5, 6, 7].map(Some));
    assert_eq!((way(o, o), way(o, [100, 30]), way(o, [100, 50])), (None, Some(2), Some(3)));
    assert_eq!(cost(&[o, [5, 0], [10, 0]]), 5);
    assert_eq!(cost(&[o, [5, 0], [5, 5]]), 30);
    assert_eq!(cost(&[o, [5, 0], [10, 5], [5, 5]]), 10 + 50);
    assert_eq!(cost(&[o, [5, 0], [0, 0]]), 60);
}

#[test]
fn straight_places_go() {
    assert_eq!(simplified(&[[0, 0], [5, 0], [5, 0], [9, 0], [9, 9]]), [[0, 0], [9, 0], [9, 9]]);
    assert_eq!(simplified(&[[0, 0], [5, 0], [9, 0], [12, 0]]), [[0, 0], [12, 0]]);
    // As in KiCad three places are left as they are.
    assert_eq!(simplified(&[[0, 0], [5, 0], [9, 0]]), [[0, 0], [5, 0], [9, 0]]);
    assert_eq!(simplified(&[[0, 0], [100, 0], [100, 100], [200, 100]]).len(), 4);
}

#[test]
fn detours_go_and_ends_stay() {
    let detour = [[0., 0.], [2., 0.], [2., 3.], [6., 3.], [6., 0.], [10., 0.]];
    assert_eq!(free(&detour, Corners::Sharp45, [None, None]).unwrap(), mm(&[[0., 0.], [10., 0.]]));
    // Right angles become a slope, or stay when tracks are drawn so.
    let square = [[0., 0.], [10., 0.], [10., 4.], [14., 4.]];
    assert_eq!(free(&square, Corners::Sharp45, [None, None]).unwrap(), mm(&[[0., 0.], [4., 4.], [14., 4.]]));
    assert_eq!(free(&square, Corners::Sharp90, [None, None]).unwrap(), mm(&[[0., 0.], [0., 4.], [14., 4.]]));
    assert_eq!(free(&[[0., 0.], [3., 0.], [10., 0.]], Corners::Sharp45, [None, None]), None);
    // One corner alone is never cut, whatever its angle.
    assert_eq!(free(&square[..3], Corners::Sharp45, [None, None]), None);
    assert_eq!(free(&[[0., 0.], [6., 0.], [10., 4.]], Corners::Sharp45, [None, None]), None);
}

#[test]
fn what_is_in_the_way_is_kept_clear_of() {
    // Nothing may cross x = 5 above y = 2.
    let blocked = |line: &[P]| Ok(!line.windows(2).any(|w| {
        let [a, b] = [w[0], w[1]].map(|p| [p[0] as f64 / 1e6, p[1] as f64 / 1e6]);
        let t = (5. - a[0]) / (b[0] - a[0]);
        (0. ..=1.).contains(&t) && a[1] + (b[1] - a[1]) * t < 2.
    }));
    let detour = mm(&[[0., 0.], [2., 0.], [2., 3.], [8., 3.], [8., 0.], [10., 0.]]);
    let new = optimized(&detour, MM / 5, Corners::Sharp45, [None, None], &mut |l| blocked(l)).unwrap().unwrap();
    assert!(blocked(&new).unwrap() && cost(&new) < cost(&detour) && turns(&new).all(|t| t == Turn::Obtuse), "{new:?}");
    // One that is not clear as a whole is left alone.
    assert_eq!(optimized(&detour, MM / 5, Corners::Sharp45, [None, None], &mut |l| Ok(l.len() < 4 && l[0][0] != 0)).unwrap(), None);
}

#[test]
fn ways_out_of_pads() {
    assert!(ways_out(&Hold::Fixed, [0, 0], 10).is_empty());
    assert_eq!(ways_out(&Hold::Round(100), [0, 0], 10)[..2], [vec![[0, 0], [141, 0]], vec![[0, 0], [100, 100]]]);
    // A square has only the four straight ones.
    assert_eq!(ways_out(&Hold::Rect([100, 100]), [0, 0], 10).len(), 4);
    let long = ways_out(&Hold::Rect([300, 100]), [0, 0], 10);
    assert_eq!((long.len(), &long[4][..]), (8, &[[0, 0], [100, 0], [160, 60]][..]));
    let tall = ways_out(&Hold::Rect([100, 300]), [0, 0], 10);
    assert_eq!(tall[5], [[0, 0], [0, -100], [60, -160]]);
    let ring = Hold::Outline(vec![[-100, -50], [100, -50], [100, 50], [-100, 50]]);
    let out = ways_out(&ring, [0, 0], 10);
    assert_eq!((&out[0][1], &out[1][1], &out[2][1]), (&[100, 0], &[50, 50], &[0, 50]));
}

#[test]
fn a_long_pad_is_left_along_it() {
    // From the middle of an upright pad the track runs off sideways and then down.
    let line = [[0., 0.], [1., 1.], [1., 8.]];
    let pad = || Some(Hold::Rect([MM / 2, 2 * MM]));
    let new = free(&line, Corners::Sharp45, [pad(), None]).unwrap();
    assert!(new[1][0] == 0 && new[1][1] > MM, "it leaves by the short side: {new:?}");
    assert_eq!(new.len(), 3);
    // A via keeps its way out.
    assert_eq!(free(&line, Corners::Sharp45, [Some(Hold::Fixed), None]), None);
}
