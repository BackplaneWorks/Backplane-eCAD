//! Cells of a large picture, so that what is far from the part in sight need not be drawn.
use super::{Rect, Scene, XY, view::Transform};

/// Cells along the longer side.
const SIDE: usize = 16;
/// The cell of what reaches over more than two of them, such as a long track.
pub(super) const WIDE: u16 = (SIDE * SIDE) as u16;
/// From this much work on a picture has cells: what 4000 tracks are.
const LARGE: usize = 4000;
/// How much of it there is in a shape.
pub(super) fn work(shape: &super::Shape) -> usize {
    match shape {
        super::Shape::Polygon(v, _) => v.len(),
        // Every line of a letter has round ends.
        super::Shape::Strokes(lines, ..) => lines.iter().map(|l| l.len() * 6).sum(),
        super::Shape::Text(_, words, ..) => words.len() * 8 * 6,
        _ => 4,
    }
}
/// Whether all of these together are worth cells. It looks at no more of them than it takes to tell.
pub(super) fn is_large<'a>(shapes: impl IntoIterator<Item = &'a super::Shape>) -> bool {
    let mut left = LARGE * 4;
    shapes.into_iter().any(|shape| {
        left = left.saturating_sub(work(shape));
        left == 0
    })
}

/// Where the cells are in a mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Tiles {
    at: XY,
    /// The side of each, which is square.
    step: f64,
    /// What the mesh is clipped to, and a little more.
    clip: Rect,
}

impl Tiles {
    /// For shapes of `scene` drawn with `t`, of which `clip` is kept. None when they are not `large`.
    pub fn over(scene: &Scene, t: Transform, clip: Rect, large: bool) -> Option<Self> {
        let [l, u, r, d] = scene.bounds.filter(|_| large)?;
        let (a, b) = (t.project([l, u]), t.project([r, d]));
        let low: XY = std::array::from_fn(|i| a[i].min(b[i]).max(clip[i]));
        let high: XY = std::array::from_fn(|i| a[i].max(b[i]).min(clip[i + 2]));
        let step = (high[0] - low[0]).max(high[1] - low[1]) / SIDE as f64;
        (low.iter().all(|v| v.is_finite()) && step.is_finite() && step > 0.)
            .then(|| Self { at: low, step, clip: [clip[0] - 2., clip[1] - 2., clip[2] + 2., clip[3] + 2.] })
    }
    /// Vertices that are worth a path of their own. Cells with fewer share one with their neighbours. Of a picture of the
    /// whole board most is in sight, so there fewer paths are better.
    pub fn enough(&self) -> usize {
        if self.clip[0].is_finite() { 1 << 11 } else { 1 << 13 }
    }
    /// Whether any of this box may ever be in sight.
    pub fn keeps(&self, [l, u, r, d]: Rect) -> bool {
        l <= self.clip[2] && r >= self.clip[0] && u <= self.clip[3] && d >= self.clip[1]
    }
    /// The cell of what has this box. Cells whose numbers follow each other are side by side (a Hilbert curve), so a path of
    /// a few of them is never long.
    pub fn cell(&self, [l, u, r, d]: Rect) -> u16 {
        if (r - l).max(d - u) > 2. * self.step {
            return WIDE;
        }
        let at = [(l + r) * 0.5, (u + d) * 0.5];
        let [x, y] = std::array::from_fn(|i| ((at[i] - self.at[i]) / self.step).clamp(0., (SIDE - 1) as f64) as u16);
        let (mut x, mut y, mut cell, mut half) = (x, y, 0, SIDE as u16 / 2);
        while half > 0 {
            let (right, down) = (x & half > 0, y & half > 0);
            cell += half * half * (3 * u16::from(right) ^ u16::from(down));
            if !down {
                if right {
                    (x, y) = (!x, !y);
                }
                (x, y) = (y, x);
            }
            half /= 2;
        }
        cell
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_place_has_a_cell_and_neighbours_follow_each_other() {
        let tiles = Tiles { at: [0., 0.], step: 10., clip: [0., 0., 160., 160.] };
        let at = |x: f64, y: f64| tiles.cell([x - 1., y - 1., x + 1., y + 1.]);
        let mut all: Vec<u16> = (0..256).map(|i| at(f64::from(i % 16) * 10. + 5., f64::from(i / 16) * 10. + 5.)).collect();
        // From each number to the next is one step.
        let place = |cell: u16| all.iter().position(|c| *c == cell).map(|i| (i as i32 % 16, i as i32 / 16)).unwrap();
        assert!((1..256).all(|c| (place(c).0 - place(c - 1).0).abs() + (place(c).1 - place(c - 1).1).abs() == 1));
        all.sort_unstable();
        assert!(all.into_iter().eq(0..256));
        // What is past the edge is in the cells along it.
        assert_eq!((at(-500., -500.), at(1e9, 1e9)), (at(5., 5.), at(155., 155.)));
        assert_eq!((tiles.cell([0., 0., 21., 1.]), tiles.cell([0., 0., 1., 21.])), (WIDE, WIDE));
    }
}
