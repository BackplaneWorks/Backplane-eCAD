//! A via at the end of a track goes beside what is in its way, as KiCad's `VIA::PushoutForce` has it: away from the first thing
//! that it touches by a quarter of its size at most, and again from there. How far it has to go for the last bit is asked of
//! the engine, which knows the rules between the two.
use super::routing::Sizes;
use super::*;
use crate::editors::tools::Span;

/// `ViaForcePropIterationLimit`
const STEPS: usize = 40;

fn unit(v: XY) -> Option<XY> {
    let l = v[0].hypot(v[1]);
    (l > 1e-6).then(|| [v[0] / l, v[1] / l])
}
fn along(p: XY, d: XY, k: f64) -> XY {
    [p[0] + d[0] * k, p[1] + d[1] * k].map(|v| (v * 1e6).round() / 1e6)
}
/// Away from the straight track `a` to `b`. From right on it, to the side where `from` is.
fn off_track(at: XY, a: XY, b: XY, from: XY) -> Option<XY> {
    let d = [b[0] - a[0], b[1] - a[1]];
    let whole = d[0] * d[0] + d[1] * d[1];
    let k = if whole > 0. { (((at[0] - a[0]) * d[0] + (at[1] - a[1]) * d[1]) / whole).clamp(0., 1.) } else { 0. };
    let near = [a[0] + d[0] * k, a[1] + d[1] * k];
    unit([at[0] - near[0], at[1] - near[1]]).or_else(|| {
        let side = unit([-d[1], d[0]])?;
        let there = side[0] * (from[0] - at[0]) + side[1] * (from[1] - at[1]);
        Some(side.map(|v| if there < 0. { -v } else { v }))
    })
}

impl Doc {
    /// Whether a via here joins a track that has none yet, from nowhere, with a track on another layer. It then has that one's net.
    pub(super) fn via_joins(&self, at: XY, from: XY, layer: &str) -> R<bool> {
        let copper: Vec<i32> = self.layers.iter().filter(|l| l.copper).map(|l| l.id).collect();
        let own = self.layers.iter().find(|l| l.name == layer).map(|l| l.id);
        let on = |p: XY| read(16, |q, n, want| unsafe { api().kb_hit_test(self.h, units(p[0]).unwrap_or(0), units(p[1]).unwrap_or(0), 0, copper.as_ptr(), copper.len(), q, n, want) });
        let is_copper = |i: &u32| matches!(self.items[*i as usize].kind, KB_ITEM_PAD | KB_ITEM_VIA | KB_ITEM_TRACK);
        let there: Vec<u32> = on(at)?.into_iter().filter(is_copper).collect();
        Ok(!there.is_empty()
            && there.iter().all(|i| { let t = self.items[*i as usize]; t.kind == KB_ITEM_TRACK && t.net_len > 0 && Some(t.layer) != own })
            && !on(from)?.iter().any(is_copper))
    }
    /// What a via of `net` touches at `at`, by its ID.
    fn via_touches(&mut self, net: &str, at: XY, sizes: Sizes, span: Option<&Span>) -> R<Vec<String>> {
        let (via, drill) = match span {
            Some(s) => (self.via_on(at, s)?, s.drill),
            None => (self.via(at, sizes.via)?, sizes.drill),
        };
        self.rules.via = span.map(|s| self.sort(s)).transpose()?.flatten();
        self.rules.exact = true;
        let found = self.ask_route("route.board_hits", net, &[via], drill);
        (self.rules.via, self.rules.exact) = (None, false);
        Ok(found?.as_array().ok_or("Invalid Blood reply")?.iter().map(|h| h["uuid"].as_str().unwrap_or_default().to_owned()).collect())
    }
    /// The place nearest to `at` where the via has room, for a track that comes from `from` and by `corner` just before.
    /// None where there is none. With `firm`, tracks and other vias are not in the way: they are pushed.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn via_aside(&mut self, net: &str, at: XY, from: XY, corner: XY, sizes: Sizes, span: Option<&Span>, firm: bool) -> R<Option<XY>> {
        let size = span.map_or(sizes.via, |s| s.size);
        let most = size / 4.;
        let layers: Vec<String> = match span {
            Some(s) => self.spanned(s)?.into_iter().map(|l| l.1.to_owned()).collect(),
            None => self.layers.iter().filter(|l| l.copper).map(|l| l.name.clone()).collect(),
        };
        let mut pos = at;
        for _ in 0..STEPS {
            let mut first = None;
            for id in self.via_touches(net, pos, sizes, span)? {
                let i = (!id.is_empty()).then(|| self.items.iter().position(|t| uuid_text(t.uuid_hi, t.uuid_lo) == id)).flatten();
                if firm && i.is_some_and(|i| matches!(self.items[i].kind, KB_ITEM_TRACK | KB_ITEM_VIA)) {
                    continue;
                }
                first = Some((id, i));
                break;
            }
            let Some((id, i)) = first else { return Ok(Some(pos)) };
            let way = match i.map(|i| (i, self.items[i])) {
                Some((_, t)) if t.kind == KB_ITEM_VIA => {
                    let c = xy(t.at_x, t.at_y);
                    unit([pos[0] - c[0], pos[1] - c[1]]).or_else(|| unit([corner[0] - pos[0], corner[1] - pos[1]]))
                }
                Some((_, t)) if t.kind == KB_ITEM_TRACK => match self.ends_of(t)? {
                    Some(r) if r.mid.is_none() => off_track(pos, r.a, r.b, from),
                    _ => None,
                },
                Some((i, t)) if t.kind == KB_ITEM_PAD => self.pad_way_off(i, pos, &layers)?,
                _ => None,
            };
            let mut touches = |doc: &mut Self, p: XY| -> R<bool> { Ok(doc.via_touches(net, p, sizes, span)?.contains(&id)) };
            let way = match way {
                Some(way) => way,
                // Something of another shape: the direction in which it is left soonest.
                None => {
                    let mut found = None;
                    'far: for ring in 1..=16 {
                        for k in 0..16 {
                            let (s, c) = (f64::from(k) * std::f64::consts::FRAC_PI_8).sin_cos();
                            if !touches(self, along(pos, [c, s], most / 2. * f64::from(ring)))? {
                                found = Some([c, s]);
                                break 'far;
                            }
                        }
                    }
                    let Some(found) = found else { return Ok(None) };
                    found
                }
            };
            if touches(self, along(pos, way, most))? {
                pos = along(pos, way, most);
                continue;
            }
            let (mut near, mut clear) = (0., most);
            while clear - near > 1e-6 {
                let half = (near + clear) / 2.;
                if touches(self, along(pos, way, half))? { near = half } else { clear = half }
            }
            pos = along(pos, way, clear);
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::super::routing::Joining;
    use super::*;
    use crate::editors::tools::{Leg, Way};

    fn board(name: &str, items: &str) -> Document {
        let file = std::env::temp_dir().join(format!("{name}-{}.kicad_pcb", std::process::id()));
        std::fs::write(&file, format!(r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (gr_rect (start 0 0) (end 40 30) (stroke (width 0.1) (type default)) (fill no) (layer "Edge.Cuts") (uuid "50000000-0000-4000-8000-000000000001")) {items})"#)).unwrap();
        let mut doc = Document::open(&file).unwrap();
        std::fs::remove_file(file).unwrap();
        // This also reads the clearances, as when a track is begun.
        assert_eq!(doc.route_start([8., 10.], "F.Cu", 0.01).unwrap().net, "A");
        doc
    }
    const OWN: &str = r#"(segment (start 5 10) (end 8 10) (width 0.2) (layer "F.Cu") (net "A") (uuid "50000000-0000-4000-8000-000000000002"))"#;

    /// The track of net A goes on from (8, 10) to a via at `to`. Where that is put, what moves, and the board after.
    fn dropped(doc: &mut Document, to: XY, way: Way) -> (XY, bool, String) {
        let sizes = [0.2, 0.6, 0.3];
        let reach = Joining { to_via: true, aside: true, at_start: true, ..Joining::from(0.05) };
        let lead = doc.route_lead("A", "F.Cu", sizes, [8., 10.], to, to, true, way, reach).unwrap();
        assert!(lead.clear, "{way:?} {to:?}");
        let mut points = vec![[8., 10.]];
        points.extend(lead.points);
        let at = *points.last().unwrap();
        let fits = doc.via_fits("A", at, sizes, None).unwrap();
        assert!(fits || way == Way::Shove && doc.via_pushes("A", at, sizes, None).unwrap());
        let legs = vec![Leg { layer: "F.Cu".into(), points, arcs: vec![], width: None }];
        doc.apply(&Edit::Route { legs, vias: vec![at], spans: vec![], width: 0.2, via_size: 0.6, via_drill: 0.3, keep_loops: false, shove: way == Way::Shove }).unwrap();
        let text = doc.text().unwrap();
        doc.undo().unwrap();
        (at, fits, text)
    }

    #[test]
    #[ignore = "requires the real Blood library"]
    fn a_via_goes_beside_what_is_in_its_way() {
        // A track on the back, which the track itself would not touch.
        let back = r#"(segment (start 15 5) (end 15 15) (width 0.2) (layer "B.Cu") (net "B") (uuid "50000000-0000-4000-8000-000000000003"))"#;
        let mut doc = board("aside-track", &format!("{OWN}{back}"));
        let beside = 0.1 + 0.3 + 0.2;
        let near = |a: XY, b: XY| (a[0] - b[0]).hypot(a[1] - b[1]) < 5e-6;
        for (to, there) in [([14.8, 10.], [15. - beside, 10.]), ([15., 10.], [15. - beside, 10.]), ([15.2, 10.], [15. + beside, 10.]), ([12., 10.], [12., 10.])] {
            let (at, fits, _) = dropped(&mut doc, to, Way::Walk);
            assert!(near(at, there) && fits, "{to:?}: {at:?}");
        }
        // Pushing, the via stays and the track on the back goes.
        let (at, fits, text) = dropped(&mut doc, [14.8, 10.], Way::Shove);
        assert!(near(at, [14.8, 10.]) && !fits && !text.contains("(start 15 5)\n\t\t(end 15 15)"), "{at:?}");

        // A locked one and a pad do not give way.
        let held = back.replace("(layer", "(locked yes) (layer");
        let mut doc = board("aside-locked", &format!("{OWN}{held}"));
        assert!(near(dropped(&mut doc, [14.8, 10.], Way::Shove).0, [15. - beside, 10.]));
        let pad = r#"(footprint "L:P" (layer "B.Cu") (uuid "50000000-0000-4000-8000-000000000004") (at 15 10) (pad "1" smd rect (at 0 0) (size 1 2) (layers "B.Cu") (net "B") (uuid "50000000-0000-4000-8000-000000000005")))"#;
        let mut doc = board("aside-pad", &format!("{OWN}{pad}"));
        for way in [Way::Walk, Way::Shove] {
            assert!(near(dropped(&mut doc, [14.7, 10.2], way).0, [14.5 - 0.3 - 0.2, 10.2]), "{way:?}");
        }
        // The edge of the board has no shape that is known here. It is left by the shortest way that is found.
        let mut doc = board("aside-edge", OWN);
        let (at, fits, _) = dropped(&mut doc, [20., 0.2], Way::Walk);
        assert!(fits && near([at[0], 0.], [20., 0.]) && at[1] > 0.4 && at[1] < 1.2, "{at:?}");
        // Drawing freely nothing is moved.
        let mut doc = board("aside-free", &format!("{OWN}{back}"));
        let reach = Joining { to_via: true, aside: true, ..Joining::from(0.05) };
        let lead = doc.route_lead("A", "F.Cu", [0.2, 0.6, 0.3], [8., 10.], [15., 10.], [15., 10.], true, Way::Free, reach).unwrap();
        assert_eq!(lead.points.last(), Some(&[15., 10.]));
    }
}
