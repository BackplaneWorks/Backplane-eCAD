use crate::{Bounds, ScaledPixels};
use std::marker::PhantomData;

/// Backplane (PATCH.md): gives each rectangle an order one above the highest of those before it that it touches.
///
/// Upstream's tree took the child whose perimeter would be the smallest and was never balanced. A line of glyphs or a
/// list of rows, each right of or below the last, then made one long branch, and every primitive walked all of it, with
/// comparisons of `T: PartialOrd` that a build for size does not inline. Here the edges are plain `f32`, the child is the
/// one that grows the least, and the branches are kept within one of each other. The orders are the same.
#[derive(Debug)]
pub(crate) struct BoundsTree<U> {
    nodes: Vec<Node>,
    root: u32,
    /// The first leaf with the highest order: what touches it needs no search.
    top: u32,
    stack: Vec<u32>,
    unit: PhantomData<U>,
}

/// A length that is an `f32`.
pub(crate) trait Length: Copy {
    fn length(self) -> f32;
}
impl Length for f32 {
    #[inline(always)]
    fn length(self) -> f32 {
        self
    }
}
impl Length for ScaledPixels {
    #[inline(always)]
    fn length(self) -> f32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug)]
struct Area {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Area {
    /// Edges that only meet do not count, as in `Bounds::intersects`.
    #[inline(always)]
    fn touches(&self, other: &Area) -> bool {
        (self.left < other.right)
            & (self.right > other.left)
            & (self.top < other.bottom)
            & (self.bottom > other.top)
    }
    #[inline(always)]
    fn union(&self, other: &Area) -> Area {
        Area {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
    #[inline(always)]
    fn half_perimeter(&self) -> f32 {
        (self.right - self.left) + (self.bottom - self.top)
    }
    /// How much longer it gets to hold `other` too.
    #[inline(always)]
    fn growth(&self, other: &Area) -> f32 {
        self.union(other).half_perimeter() - self.half_perimeter()
    }
}

/// `left` of a leaf.
const LEAF: u32 = u32::MAX;

#[derive(Clone, Copy, Debug)]
struct Node {
    area: Area,
    /// A leaf's order, or the highest one below.
    order: u32,
    left: u32,
    right: u32,
    /// 0 for a leaf.
    height: u32,
}

impl<U> BoundsTree<U> {
    pub fn clear(&mut self) {
        self.nodes.clear();
        self.stack.clear();
    }
}

impl<U> BoundsTree<U>
where
    U: Length + Clone + std::fmt::Debug + Default + PartialEq,
{
    pub fn insert(&mut self, bounds: Bounds<U>) -> u32 {
        self.insert_run(bounds, 1) + 1
    }

    /// Room for `orders` orders within `bounds`: those after the returned one, which is the highest it touches.
    pub fn insert_run(&mut self, bounds: Bounds<U>, orders: u32) -> u32 {
        let (left, top) = (bounds.origin.x.length(), bounds.origin.y.length());
        let area = Area {
            left,
            top,
            right: left + bounds.size.width.length(),
            bottom: top + bounds.size.height.length(),
        };
        let leaf = self.nodes.len() as u32;
        let below = match self.nodes.get(self.top as usize) {
            None => 0,
            Some(top) if top.area.touches(&area) => top.order,
            Some(_) => self.highest(self.root, &area, 0),
        };
        let order = below + orders;
        self.nodes.push(Node { area, order, left: LEAF, right: LEAF, height: 0 });
        if leaf == 0 {
            (self.root, self.top) = (0, 0);
            return below;
        }
        if order > self.nodes[self.top as usize].order {
            self.top = leaf;
        }

        let mut sibling = self.root;
        loop {
            let node = &self.nodes[sibling as usize];
            if node.left == LEAF {
                break;
            }
            self.stack.push(sibling);
            let (left, right) = (node.left, node.right);
            let growth = |child: u32| self.nodes[child as usize].area.growth(&area);
            sibling = if growth(left) < growth(right) { left } else { right };
        }

        let parent = self.nodes.len() as u32;
        self.nodes.push(Node { area, order, left: sibling, right: leaf, height: 1 });
        self.refit(parent);
        // Up again: each node takes the new child for the one it had, and what is above it may have one rotated into its place.
        let (mut was, mut now) = (sibling, parent);
        while let Some(index) = self.stack.pop() {
            let node = &mut self.nodes[index as usize];
            if node.left == was {
                node.left = now;
            } else {
                node.right = now;
            }
            was = index;
            now = self.balance(index);
        }
        self.root = now;
        below
    }

    /// The highest order of those under `index` that touch `area`, or `found` when none is higher.
    fn highest(&self, index: u32, area: &Area, found: u32) -> u32 {
        let node = &self.nodes[index as usize];
        if node.order <= found || !node.area.touches(area) {
            return found;
        }
        if node.left == LEAF {
            return node.order;
        }
        let (mut first, mut second) = (node.left, node.right);
        if self.nodes[first as usize].order < self.nodes[second as usize].order {
            std::mem::swap(&mut first, &mut second);
        }
        let found = self.highest(first, area, found);
        self.highest(second, area, found)
    }

    /// An inner node's own values, from its children's.
    #[inline(always)]
    fn refit(&mut self, index: u32) {
        let node = self.nodes[index as usize];
        let (left, right) = (self.nodes[node.left as usize], self.nodes[node.right as usize]);
        self.nodes[index as usize] = Node {
            area: left.area.union(&right.area),
            order: left.order.max(right.order),
            height: 1 + left.height.max(right.height),
            ..node
        };
    }

    /// Refits the node, and where one child is two higher than the other puts that child in its place. Returns the node that is there then.
    fn balance(&mut self, index: u32) -> u32 {
        let Node { left, right, .. } = self.nodes[index as usize];
        let height = |i: u32| self.nodes[i as usize].height;
        if height(left).abs_diff(height(right)) <= 1 {
            self.refit(index);
            return index;
        }
        let (low, high) = if height(left) < height(right) { (left, right) } else { (right, left) };
        // the lower of the high one's children comes down
        let Node { left: a, right: b, .. } = self.nodes[high as usize];
        let (down, up) = if height(a) > height(b) { (b, a) } else { (a, b) };
        let node = &mut self.nodes[index as usize];
        (node.left, node.right) = (low, down);
        self.refit(index);
        let node = &mut self.nodes[high as usize];
        (node.left, node.right) = (index, up);
        self.refit(high);
        high
    }
}

impl<U> Default for BoundsTree<U> {
    fn default() -> Self {
        BoundsTree {
            nodes: Vec::new(),
            root: 0,
            top: 0,
            stack: Vec::new(),
            unit: PhantomData,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Bounds, Point, Size};
    use rand::{Rng, SeedableRng};

    #[test]
    fn test_insert() {
        let mut tree = BoundsTree::<f32>::default();
        let bounds1 = Bounds {
            origin: Point { x: 0.0, y: 0.0 },
            size: Size {
                width: 10.0,
                height: 10.0,
            },
        };
        let bounds2 = Bounds {
            origin: Point { x: 5.0, y: 5.0 },
            size: Size {
                width: 10.0,
                height: 10.0,
            },
        };
        let bounds3 = Bounds {
            origin: Point { x: 10.0, y: 10.0 },
            size: Size {
                width: 10.0,
                height: 10.0,
            },
        };

        // Insert the bounds into the tree and verify the order is correct
        assert_eq!(tree.insert(bounds1), 1);
        assert_eq!(tree.insert(bounds2), 2);
        assert_eq!(tree.insert(bounds3), 3);

        // Insert non-overlapping bounds and verify they can reuse orders
        let bounds4 = Bounds {
            origin: Point { x: 20.0, y: 20.0 },
            size: Size {
                width: 10.0,
                height: 10.0,
            },
        };
        let bounds5 = Bounds {
            origin: Point { x: 40.0, y: 40.0 },
            size: Size {
                width: 10.0,
                height: 10.0,
            },
        };
        let bounds6 = Bounds {
            origin: Point { x: 25.0, y: 25.0 },
            size: Size {
                width: 10.0,
                height: 10.0,
            },
        };
        assert_eq!(tree.insert(bounds4), 1); // bounds4 does not overlap with bounds1, bounds2, or bounds3
        assert_eq!(tree.insert(bounds5), 1); // bounds5 does not overlap with any other bounds
        assert_eq!(tree.insert(bounds6), 2); // bounds6 overlaps with bounds4, so it should have a different order
    }

    #[test]
    fn test_random_iterations() {
        let max_bounds = 100;
        for seed in 1..=1000 {
            // let seed = 44;
            let mut tree = BoundsTree::default();
            let mut rng = rand::rngs::StdRng::seed_from_u64(seed as u64);
            let mut expected_quads: Vec<(Bounds<f32>, u32)> = Vec::new();

            // Insert a random number of random AABBs into the tree.
            let num_bounds = rng.random_range(1..=max_bounds);
            for _ in 0..num_bounds {
                let min_x: f32 = rng.random_range(-100.0..100.0);
                let min_y: f32 = rng.random_range(-100.0..100.0);
                let width: f32 = rng.random_range(0.0..50.0);
                let height: f32 = rng.random_range(0.0..50.0);
                let bounds = Bounds {
                    origin: Point { x: min_x, y: min_y },
                    size: Size { width, height },
                };

                let expected_ordering = expected_quads
                    .iter()
                    .filter_map(|quad| quad.0.intersects(&bounds).then_some(quad.1))
                    .max()
                    .unwrap_or(0)
                    + 1;
                expected_quads.push((bounds, expected_ordering));

                // Insert the AABB into the tree and collect intersections.
                let actual_ordering = tree.insert(bounds);
                assert_eq!(actual_ordering, expected_ordering);
            }
        }
    }

    #[test]
    fn a_line_of_rectangles_makes_no_long_branch() {
        let bounds = |x: f32| Bounds {
            origin: Point { x, y: 0.0 },
            size: Size { width: 10.0, height: 10.0 },
        };
        let mut tree = BoundsTree::default();
        for i in 0..4096 {
            assert_eq!(tree.insert(bounds(i as f32 * 10.0)), 1); // (they only meet)
        }
        let height = tree.nodes[tree.root as usize].height;
        assert!(height <= 18, "{height} high");
        // room for five orders, and what touches it is above them all
        assert_eq!(tree.insert_run(bounds(95.0), 5), 1);
        assert_eq!(tree.insert(bounds(100.0)), 7);
        assert_eq!(tree.insert(bounds(120.0)), 2);
        tree.clear();
        assert_eq!(tree.insert(bounds(95.0)), 1);
    }
}
