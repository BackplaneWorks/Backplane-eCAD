//! Via stitching areas as KiCad has them: an outline that is filled with vias of one net, or that
//! has them along another net's tracks. What an area asks for and how it stands in a board
//! (`pcb_via_stitch.cpp`). Which vias it has is worked out by the engine.
use serde::{Deserialize, Serialize};

use super::sexpr::{Sexpr, atom, list, num, parse, quote};
use crate::canvas::XY;

/// What the generated item is called in a board.
pub const TYPE: &str = "via_stitch";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pattern {
    #[default]
    Grid,
    /// Every other row half a pitch on.
    Staggered,
    Poisson,
}
impl Pattern {
    pub const ALL: [Self; 3] = [Self::Grid, Self::Staggered, Self::Poisson];
    /// KiCad's own names for them.
    pub fn name(self) -> &'static str {
        ["Plain grid", "Staggered grid", "Poisson disk"][self as usize]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Area {
    /// The net of the vias.
    pub net: String,
    /// Along the tracks of `guarded` instead of all over the area.
    #[serde(default)]
    pub guard: bool,
    #[serde(default)]
    pub guarded: String,
    #[serde(default)]
    pub pattern: Pattern,
    pub pitch: f64,
    #[serde(default = "seed")]
    pub seed: u32,
    /// Where the grid starts, within one pitch.
    #[serde(default)]
    pub offset: XY,
    /// The via that is copied, as a board has it.
    pub via: String,
    pub outline: Vec<XY>,
}
fn seed() -> u32 {
    1234
}
fn nm(p: XY) -> XY {
    p.map(|v| (v * 1e6).round() / 1e6)
}
fn points(n: Option<&Sexpr>) -> Vec<XY> {
    n.and_then(|o| o.get("pts")).into_iter().flat_map(|p| p.all("xy")).filter_map(|p| Some([p.num(0)?, p.num(1)?])).collect()
}

impl Area {
    /// A through via of this size, as KiCad writes one that nothing else was said of.
    pub fn via_of(size: f64, drill: f64) -> String {
        let no = |k: &str| list(k, [atom("no")]);
        let sides = |k: &str| list(k, [no("front"), no("back")]);
        list("via", [
            list("at", [num(0.), num(0.)]), list("size", [num(size)]), list("drill", [num(drill)]), list("layers", [quote("F.Cu"), quote("B.Cu")]),
            list("free", [atom("yes")]), no("capping"), sides("covering"), sides("plugging"), no("filling"), list("net", [quote("")]),
            list("uuid", [quote(&super::library::uuid().text())]),
        ]).compact()
    }
    pub fn via(&self) -> Option<Sexpr> {
        parse(&self.via).ok().filter(|v| v.key() == "via")
    }
    /// The size and the hole of its vias.
    pub fn sizes(&self) -> [f64; 2] {
        let via = self.via();
        ["size", "drill"].map(|k| via.as_ref().and_then(|v| v.get(k)).and_then(|v| v.num(0)).unwrap_or(0.))
    }
    pub fn grid(&self) -> bool {
        !self.guard && self.pattern != Pattern::Poisson
    }
    /// What is wrong with it, before a board is asked.
    pub fn check(&self) -> Result<(), String> {
        let [size, drill] = self.sizes();
        if !(drill > 0. && drill < size) {
            return Err("The hole of a via is smaller than the via".into());
        }
        if !(self.pitch > 0. && self.pitch < 1000.) {
            return Err("The distance between stitching vias is above 0".into());
        }
        if self.outline.len() < 3 || !self.outline.iter().flatten().all(|v| v.is_finite()) {
            return Err("An area for stitching vias has three corners or more".into());
        }
        Ok(())
    }
    /// From a `generated` item. Nothing for one of another sort.
    pub fn read(n: &Sexpr) -> Option<Self> {
        if !is(n) {
            return None;
        }
        let word = |k: &str| n.get(k).map(|v| v.arg(0)).unwrap_or_default();
        let size = |k: &str| n.get(k).and_then(|v| v.num(0)).unwrap_or(0.);
        let via = n.get("templates")?.all("template").find(|t| t.get("name").is_some_and(|n| n.arg(0) == "via"))?.get("via")?;
        Some(Self {
            net: word("net_name"),
            guard: size("mode") == 1.,
            guarded: word("guarded_net_name"),
            pattern: *Pattern::ALL.get(size("layout") as usize)?,
            pitch: size("pitch"),
            // KiCad writes it as a signed number.
            seed: size("seed") as i64 as u32,
            offset: [size("origin_offset_x"), size("origin_offset_y")],
            via: via.compact(),
            outline: points(n.get("outline")),
        })
    }
    /// The `generated` item, as KiCad writes it. `was`: the item so far, of which this keeps what an area does not say.
    pub fn node(&self, uuid: &str, was: Option<&Sexpr>) -> Sexpr {
        let mut n = vec![list("uuid", [quote(uuid)]), list("type", [atom(TYPE)]), list("name", [quote("Via Stitching")])];
        let keep = |k: &str| was.and_then(|w| w.get(k)).cloned();
        n.push(keep("layer").unwrap_or_else(|| list("layer", [quote("F.Cu")])));
        n.extend(keep("locked"));
        n.extend(["excluded_grid_cells", "excluded_positions"].into_iter().filter_map(keep));
        if !self.guarded.is_empty() {
            n.push(list("guarded_net_name", [quote(&self.guarded)]));
        }
        let whole = |k: &str, v: f64| list(k, [num(v)]);
        n.extend([whole("layout", self.pattern as usize as f64), whole("mode", f64::from(u8::from(self.guard)))]);
        if !self.net.is_empty() {
            n.push(list("net_name", [quote(&self.net)]));
        }
        n.extend([
            keep("origin").unwrap_or_else(|| list("origin", [list("xy", [num(0.), num(0.)])])),
            whole("origin_offset_x", self.offset[0]),
            whole("origin_offset_y", self.offset[1]),
            list("outline", [list("pts", self.outline.iter().map(|p| list("xy", nm(*p).map(num))))]),
            whole("pitch", self.pitch),
            whole("seed", f64::from(self.seed as i32)),
            list("templates", [list("template", [list("name", [quote("via")])].into_iter().chain(self.via()))]),
            keep("members").unwrap_or_else(|| list("members", [])),
        ]);
        list("generated", n)
    }
}

pub fn is(n: &Sexpr) -> bool {
    n.key() == "generated" && n.get("type").is_some_and(|t| t.arg(0) == TYPE)
}
pub fn left_out(n: &Sexpr) -> bool {
    ["excluded_grid_cells", "excluded_positions"].iter().any(|k| n.get(k).is_some())
}
/// The area with its outline somewhere else. What is left out and the grid stay, as in KiCad.
pub fn moved(n: &mut Sexpr, to: &dyn Fn(XY) -> XY) {
    let outline = points(n.get("outline")).into_iter().map(|p| list("xy", nm(to(p)).map(num)));
    n.set(list("outline", [list("pts", outline)]));
    if let Some(at) = n.at(&["origin", "xy"]).and_then(|p| Some([p.num(0)?, p.num(1)?])) {
        n.set(list("origin", [list("xy", nm(to(at)).map(num))]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn area() -> Area {
        Area {
            net: "GND".into(), guard: false, guarded: String::new(), pattern: Pattern::Staggered, pitch: 2.5, seed: 4_000_000_000, offset: [0.4, 0.2],
            via: Area::via_of(0.6, 0.3), outline: vec![[1., 1.], [20., 1.], [20., 9.5]],
        }
    }
    #[test]
    fn an_area_reads_as_it_was_written() {
        let mut a = area();
        let n = parse(&a.node("u", None).to_file()).unwrap();
        assert_eq!(Area::read(&n).as_ref(), Some(&a));
        assert_eq!((a.sizes(), a.check(), a.grid()), ([0.6, 0.3], Ok(()), true));
        // KiCad's order, and its signed seed.
        let order: Vec<&str> = n.items()[1..].iter().map(Sexpr::key).collect();
        assert_eq!(order, ["uuid", "type", "name", "layer", "layout", "mode", "net_name", "origin", "origin_offset_x", "origin_offset_y", "outline", "pitch", "seed", "templates", "members"]);
        assert_eq!(n.get("seed").unwrap().arg(0), "-294967296");
        a.guard = true;
        a.guarded = "CLK".into();
        let mut held = n.clone();
        held.set(list("members", [quote("m")]));
        held.items_mut().insert(5, list("locked", [atom("yes")]));
        held.items_mut().insert(6, parse("(excluded_positions (pts (xy 3 4)))").unwrap());
        let next = a.node("u", Some(&held));
        assert_eq!(Area::read(&next).as_ref(), Some(&a));
        assert!(left_out(&next) && !left_out(&n) && next.get("locked").is_some());
        assert_eq!(next.get("members").unwrap().arg(0), "m");
        assert!(Area::read(&parse("(generated (type via_stack))").unwrap()).is_none());
    }
    #[test]
    fn only_the_outline_moves() {
        let mut n = area().node("u", None);
        n.items_mut().insert(5, parse("(excluded_positions (pts (xy 3 4)))").unwrap());
        moved(&mut n, &|p| [p[0] + 1., p[1]]);
        assert_eq!(Area::read(&n).unwrap().outline[0], [2., 1.]);
        assert_eq!(n.at(&["excluded_positions", "pts", "xy"]).unwrap().compact(), "(xy 3 4)");
        assert_eq!(n.at(&["origin", "xy"]).unwrap().compact(), "(xy 1 0)");
        assert_eq!(Area::read(&n).unwrap().offset, [0.4, 0.2]);
    }
    #[test]
    fn an_area_that_cannot_be_is_refused() {
        for bad in [Area { pitch: 0., ..area() }, Area { via: Area::via_of(0.3, 0.3), ..area() }, Area { via: "?".into(), ..area() }, Area { outline: vec![[0., 0.], [1., 1.]], ..area() }] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
    }
}
