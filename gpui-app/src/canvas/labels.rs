//! The names of nets on pads, tracks and vias. They are made from the shapes that are in sight when they are drawn, so
//! that an edit has nothing to bring up to date.
use super::*;

/// Kind of copper item carrying a zoom-adaptive KiCad net name overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetLabelKind {
    Pad,
    Track,
    Via,
}

/// A net as its labels spell it.
#[derive(Clone, Debug, PartialEq)]
pub struct NetName {
    pub text: Arc<str>,
    /// Newstroke width, so that painting never looks at the letters for it.
    pub width: f64,
}
impl NetName {
    pub fn new(name: &str) -> Self {
        Self { text: name.into(), width: text_width(name).max(0.75) }
    }
}

/// Net name label drawn dynamically on pads, tracks, and vias when zoomed in enough to read.
#[derive(Clone, Debug, PartialEq)]
pub struct NetLabel<'a> {
    pub kind: NetLabelKind,
    /// Board layer id for single-layer items, or `-1` for multi-layer through-hole pads/vias.
    pub layer: i32,
    /// Owner item id (footprint/track/via) for selection/highlight contrast.
    pub item_id: u64,
    /// World center in mm.
    pub pos: XY,
    /// Pad: `[width, height]` mm; Track: `[length, width]` mm; Via: outer diameter twice.
    pub size: XY,
    /// Rotation angle in degrees (counter-clockwise, KiCad convention).
    pub angle: f64,
    pub name: &'a NetName,
}

/// What shows at all, in mm.
const SEEN: f64 = 1e-4;

/// Where a name goes on a line, its length and width, and how it is turned.
fn along(a: XY, b: XY, more: f64, w: f64) -> Option<(XY, XY, f64)> {
    let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
    let long = dx.hypot(dy) + more;
    (long > SEEN && w > SEEN).then(|| ([(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5], [long, w], (-dy).atan2(dx).to_degrees()))
}
/// The box around an outline that is turned as its longest edge, by no more than an eighth of a turn.
fn turned_box(points: &[XY]) -> Option<(XY, XY, f64)> {
    let edges = points.iter().zip(points.iter().cycle().skip(1)).map(|(a, b)| [b[0] - a[0], b[1] - a[1]]);
    let [dx, dy] = edges.max_by(|a, b| a[0].hypot(a[1]).total_cmp(&b[0].hypot(b[1])))?;
    let angle = (-dy).atan2(dx).to_degrees();
    let angle = angle - (angle / 90.).round() * 90.;
    let (s, c) = angle.to_radians().sin_cos();
    let [x, y, r, b] = points.iter().map(|[x, y]| [x * c - y * s, x * s + y * c]).map(|[u, v]| [u, v, u, v]).reduce(union)?;
    let (u, v) = ((x + r) * 0.5, (y + b) * 0.5);
    (r - x > SEEN && b - y > SEEN).then_some(([u * c + v * s, v * c - u * s], [r - x, b - y], angle))
}

impl Scene {
    /// The labels of the shapes that reach into this part of a board: one for each track, pad and via that has a net.
    pub(super) fn labels_in(&self, area: Rect) -> Vec<NetLabel<'_>> {
        let mut labels = vec![];
        if self.net_names.is_empty() {
            return labels;
        }
        let inside = |[x, y, r, b]: Rect| x <= area[2] && r >= area[0] && y <= area[3] && b >= area[1];
        for (id, places) in self.places().over(area) {
            // Of the copper of a pad or via on several layers only the first has a label.
            let (mut via, mut pads) = (false, vec![]);
            for i in places {
                let (item, class) = (&self.items[i], self.classes.get(i).copied().unwrap_or(0));
                let kind = match class & (class::PADS | class::TRACKS | class::VIAS) {
                    class::PADS => NetLabelKind::Pad,
                    class::TRACKS => NetLabelKind::Track,
                    class::VIAS => NetLabelKind::Via,
                    _ => continue,
                };
                if !self.copper_layers.contains(&item.layer) {
                    continue;
                }
                let Some(name) = self.nets.get(i).filter(|n| **n != 0).and_then(|n| self.net_names.get(n)) else { continue };
                let (layer, place) = match (kind, &item.shape) {
                    (NetLabelKind::Track, Shape::Line(a, b, w)) => (item.layer, along(*a, *b, 0., *w)),
                    (NetLabelKind::Via, shape) => {
                        if std::mem::replace(&mut via, true) {
                            continue;
                        }
                        (-1, if let Shape::Circle(p, r, _) = shape { (*r > SEEN).then_some((*p, [r * 2.; 2], 0.)) } else { None })
                    }
                    (NetLabelKind::Pad, shape) => {
                        let pad = self.piece_at(i);
                        if pads.contains(&pad) {
                            continue;
                        }
                        pads.push(pad);
                        (if item.color == TH_PAD_COLOR { -1 } else { item.layer }, match shape {
                            Shape::Circle(p, r, _) => (*r > SEEN).then_some((*p, [r * 2.; 2], 0.)),
                            Shape::Rect(p, size, angle, _) => (size[0] > SEEN && size[1] > SEEN).then_some((*p, *size, *angle)),
                            Shape::Line(a, b, w) => along(*a, *b, *w, *w),
                            Shape::Polygon(points, _) if points.len() >= 3 => turned_box(points),
                            _ => None,
                        })
                    }
                    _ => continue,
                };
                if let Some((pos, size, angle)) = place.filter(|_| inside(self.boxes[i])) {
                    labels.push(NetLabel { kind, layer, item_id: id, pos, size, angle, name });
                }
            }
        }
        labels
    }
    /// Whether the net label is out of sight, whatever is selected.
    pub(super) fn hides_label(&self, label: &NetLabel) -> bool {
        let class = match label.kind {
            NetLabelKind::Pad => class::PADS,
            NetLabelKind::Track => class::TRACKS,
            NetLabelKind::Via => class::VIAS,
        };
        self.veiled & class != 0 || label.layer >= 0 && self.hidden.contains(&label.layer)
    }
}

/// A board with these on one layer, each with its class and the name of its net.
#[cfg(test)]
pub(super) fn named(all: Vec<(Item, u16, &str)>) -> Scene {
    let names = all.iter().map(|(_, _, name)| (net_key(name), NetName::new(name))).collect();
    let (classes, nets) = (all.iter().map(|i| i.1).collect(), all.iter().map(|i| net_key(i.2)).collect());
    let layers = all.iter().map(|i| i.0.layer).collect();
    Scene { classes, nets, net_names: Arc::new(names), copper_layers: layers, ..Scene::new(all.into_iter().map(|i| i.0).collect()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_shape_in_sight_has_one_label_that_lies_as_it_does() {
        let item = |id, layer, shape| Item { id, layer, color: 0xff, shape };
        let bar = |angle: f64, at: XY| {
            let (s, c) = angle.to_radians().sin_cos();
            Shape::Polygon([[-2., -0.5], [2., -0.5], [2., 0.5], [-2., 0.5]].iter().map(|[x, y]| [at[0] + x * c + y * s, at[1] - x * s + y * c]).collect(), 0.)
        };
        let scene = named(vec![
            (item(1, 0, Shape::Line([0., 0.], [6., 0.], 0.5)), class::TRACKS, "A"),
            (item(2, 0, Shape::Circle([10., 0.], 0.4, 0.)), class::VIAS, "B"),
            (item(2, 2, Shape::Circle([10., 0.], 0.4, 0.)), class::VIAS, "B"),
            (item(3, 0, bar(30., [20., 0.])), class::PADS, "A"),
            (item(4, 0, bar(60., [20., 9.])), class::PADS, "A"),
            (item(5, 0, Shape::Line([0., 0.], [6., 0.], 0.5)), 0, "A"),
            (item(6, 0, Shape::Line([0., 500.], [6., 500.], 0.5)), class::TRACKS, "A"),
        ]);
        let seen = scene.labels_in([-5., -5., 30., 30.]);
        assert_eq!(seen.iter().map(|l| l.item_id).collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert_eq!(seen.iter().map(|l| &*l.name.text).collect::<Vec<_>>(), ["A", "B", "A", "A"]);
        assert_eq!((seen[0].pos, seen[0].size, seen[1].layer), ([3., 0.], [6., 0.5], -1));
        let lies = |l: &NetLabel, pos: XY, size: XY, angle: f64| near(l.pos, pos) && near(l.size, size) && (l.angle - angle).abs() < 1e-6;
        assert!(lies(&seen[2], [20., 0.], [4., 1.], 30.), "{:?}", seen[2]);
        // The same bar as one that stands and is turned back.
        assert!(lies(&seen[3], [20., 9.], [1., 4.], -30.), "{:?}", seen[3]);
        assert!(scene.labels_in([-5., 400., 30., 600.]).iter().map(|l| l.item_id).eq([6]));
    }
}
