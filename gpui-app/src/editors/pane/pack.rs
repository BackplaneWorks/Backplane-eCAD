//! KiCad's Pack and Move Footprints: parts of one size stand in rows or columns, by reference, and these blocks fill
//! the smallest square that holds them. As `SpreadFootprints`, with the packer that it uses (rectpack2D).
use super::*;
use crate::canvas::Rect;
use std::collections::BTreeMap;

/// In nanometres, as KiCad counts.
type Size = [i64; 2];
/// The packer counts in hundredths of a millimetre.
const STEP: i64 = 10_000;
const GAP: i64 = 1_000_000;

/// One footprint, by the box around it without its texts.
pub(super) struct Part {
    pub id: u64,
    pub reference: String,
    pub area: Rect,
}

/// `C7` as `C` and 7, for the order within a block.
fn order(reference: &str) -> (&str, u64) {
    let prefix = reference.trim_end_matches(|c: char| c == '?' || c.is_ascii_digit());
    let digits = reference.len() - reference.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    (prefix, reference[reference.len() - digits..].parse().unwrap_or(0))
}

/// How many of `n` parts of this size stand in one line.
fn per_line(size: Size, n: usize) -> usize {
    let [w, h] = size;
    let (long, across) = if w >= h { (h, w) } else { (w, h) };
    let mut line = n;
    if long * n as i64 / across > 5 {
        line = (((w as f64) * (h as f64) * n as f64).sqrt() / long as f64) as usize;
    }
    let line = line.max(1);
    let (mut best, mut rest) = (line, n % line);
    if rest != 0 {
        for i in line.saturating_sub(2).max(2)..=(line + 2).min(n.saturating_sub(2)) {
            let r = n % i;
            if r == 0 || r >= rest {
                (best, rest) = (i, r);
            }
        }
    }
    best
}

/// Free places in a bin, the last one tried first.
struct Bin {
    free: Vec<[i64; 4]>,
}
impl Bin {
    fn new([w, h]: Size) -> Self {
        Self { free: vec![[0, 0, w, h]] }
    }
    fn insert(&mut self, [w, h]: Size) -> Option<Size> {
        let i = self.free.iter().rposition(|s| s[2] >= w && s[3] >= h)?;
        let [x, y, sw, sh] = self.free[i];
        // The packer closes the gap with the last one.
        self.free.swap_remove(i);
        let (fw, fh) = (sw - w, sh - h);
        match (fw > 0, fh > 0) {
            (false, false) => {}
            (true, false) => self.free.push([x + w, y, fw, sh]),
            (false, true) => self.free.push([x, y + h, sw, fh]),
            _ if fw > fh => self.free.extend([[x + w, y, fw, sh], [x, y + h, w, fh]]),
            _ => self.free.extend([[x, y + h, sw, fh], [x + w, y, fw, h]]),
        }
        Some([x, y])
    }
}
fn area(s: Size) -> i64 {
    s[0] * s[1]
}

/// The smallest bin that a search by halves finds for these in this order, up to `start`; or else how much went in.
fn smallest(sizes: &[Size], order: &[usize], start: Size, sides: [bool; 2]) -> Result<Size, i64> {
    let mut bin = [0, 1].map(|k| if sides[k] { start[k] / 2 } else { start[k] });
    let mut step = if sides[0] { bin[0] } else { bin[1] } / 2;
    loop {
        let (mut free, mut done) = (Bin::new(bin), 0);
        let all = order.iter().all(|&i| {
            let fits = free.insert(sizes[i]).is_some();
            done += if fits { area(sizes[i]) } else { 0 };
            fits
        });
        if all && step <= 1 {
            return Ok(bin);
        }
        for k in [0, 1] {
            if sides[k] {
                bin[k] += if all { -step } else { step };
            }
        }
        let over = match sides {
            [true, true] => area(bin) > area(start),
            [true, false] => bin[0] > start[0],
            _ => bin[1] > start[1],
        };
        if !all && over {
            return Err(done);
        }
        step = (step / 2).max(1);
    }
}

/// Where each of these goes in a square of at most `side`, and whether all have a place.
fn pack(sizes: &[Size], side: i64) -> Option<Vec<Size>> {
    let there: Vec<usize> = (0..sizes.len()).filter(|&i| area(sizes[i]) > 0).collect();
    let slim = |s: Size| s[0].max(s[1]) as f32 / s[0].min(s[1]) as f32 * area(s) as f32;
    let by = |key: &dyn Fn(Size) -> f64| {
        let mut o = there.clone();
        o.sort_by(|a, b| key(sizes[*b]).total_cmp(&key(sizes[*a])));
        o
    };
    let orders = [
        by(&|s| area(s) as f64),
        by(&|s| (s[0] + s[1]) as f64),
        by(&|s| s[0].max(s[1]) as f64),
        by(&|s| s[0] as f64),
        by(&|s| s[1] as f64),
        by(&|s| slim(s) as f64),
    ];
    let (mut best, mut bin) = (None, [side, side]);
    for order in &orders {
        let Ok(mut found) = smallest(sizes, order, [side, side], [true, true]) else { continue };
        for sides in [[true, false], [false, true]] {
            found = smallest(sizes, order, found, sides).unwrap_or(found);
        }
        if area(found) <= area(bin) {
            (best, bin) = (Some(order), found);
        }
    }
    let (mut free, mut out) = (Bin::new(bin), vec![[0, 0]; sizes.len()]);
    for &i in best? {
        out[i] = free.insert(sizes[i])?;
    }
    Some(out)
}

fn joined(a: Option<[i64; 4]>, b: [i64; 4]) -> [i64; 4] {
    a.map_or(b, |a| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
}

/// How far each part goes. The upper left corner of all of them stays where it was.
pub(super) fn packed(parts: &[Part]) -> Vec<(u64, XY)> {
    let nm = |v: f64| (v * 1e6).round() as i64;
    let areas: Vec<[i64; 4]> = parts.iter().map(|p| p.area.map(nm)).collect();
    let Some(all) = areas.iter().copied().map(Some).reduce(|a, b| Some(joined(a, b?))).flatten() else { return vec![] };
    let mut blocks: BTreeMap<Size, Vec<usize>> = BTreeMap::new();
    for (i, a) in areas.iter().enumerate() {
        blocks.entry([a[2] - a[0] + GAP, a[3] - a[1] + GAP]).or_default().push(i);
    }
    // Each block by itself first, at the origin.
    let mut at = vec![[0_i64; 2]; parts.len()];
    let mut boxes = vec![];
    for (size, block) in &mut blocks {
        block.sort_by(|a, b| order(&parts[*a].reference).cmp(&order(&parts[*b].reference)));
        let (line, down) = (per_line(*size, block.len()), size[0] >= size[1]);
        let mut around = None;
        for (n, &i) in block.iter().enumerate() {
            let (along, across) = ((n % line) as i64, (n / line) as i64);
            let [col, row] = if down { [across, along] } else { [along, across] };
            at[i] = [size[0] / 2 + size[0] * col, size[1] / 2 + size[1] * row];
            let half = GAP / 2;
            let corner = at[i];
            around = Some(joined(around, [corner[0] - half, corner[1] - half, corner[0] + size[0] - GAP + half, corner[1] + size[1] - GAP + half]));
        }
        boxes.push(around.unwrap_or_default());
    }
    let sizes: Vec<Size> = boxes.iter().map(|b| [(b[2] - b[0]) / STEP, (b[3] - b[1]) / STEP]).collect();
    let sum: f64 = boxes.iter().map(|b| (b[2] - b[0]) as f64 * (b[3] - b[1]) as f64).sum();
    let mut side = sum.sqrt().round() as i64 / STEP;
    let mut places = None;
    for _ in 0..2000 {
        places = pack(&sizes, side);
        if places.is_some() {
            break;
        }
        side = (side as f64 * 1.2) as i64;
    }
    let places = places.unwrap_or_else(|| vec![[0, 0]; sizes.len()]);
    let mut around = None;
    for ((block, place), b) in blocks.values().zip(places).zip(&boxes) {
        for &i in block {
            at[i] = [0, 1].map(|k| at[i][k] + place[k] * STEP - b[k]);
            let a = areas[i];
            around = Some(joined(around, [at[i][0], at[i][1], at[i][0] + a[2] - a[0], at[i][1] + a[3] - a[1]]));
        }
    }
    let corner = around.unwrap_or_default();
    parts.iter().enumerate().map(|(i, p)| (p.id, [0, 1].map(|k| (at[i][k] - corner[k] + all[k] - areas[i][k]) as f64 / 1e6))).collect()
}

#[cfg(test)]
mod tests {
    use super::{Part, order, packed, per_line};
    use crate::engine::Document;

    #[test]
    fn parts_stand_in_blocks_by_size() {
        assert_eq!((order("C12"), order("TP?"), order("J")), (("C", 12), ("TP", 0), ("J", 0)));
        // Few in one line, many in several.
        assert_eq!((per_line([2, 1], 4), per_line([2, 1], 16), per_line([1, 2], 16)), (4, 6, 6));
        let part = |id, reference: &str, x: f64, w: f64| Part { id, reference: reference.into(), area: [x, 5., x + w, 6.] };
        let parts = [part(1, "R10", 30., 2.), part(2, "R9", 3., 2.), part(3, "U1", 60., 6.)];
        let goes = packed(&parts);
        let at = |i: usize| [parts[i].area[0] + goes[i].1[0], parts[i].area[1] + goes[i].1[1]];
        assert_eq!((goes[0].0, goes[1].0, goes[2].0), (1, 2, 3));
        // R9 before R10, one below the other, a millimetre apart. The corner of all stays.
        assert_eq!((at(0)[0], at(0)[1] - at(1)[1]), (at(1)[0], 2.));
        let low = |k: usize| (0..3).map(|i| at(i)[k]).fold(f64::MAX, f64::min);
        assert_eq!([low(0), low(1)], [3., 5.]);
        assert!(packed(&[]).is_empty());
    }

    /// `KICAD_TEST_PACK` is a folder with boards `p6`, `p25`, .. and in `pack` the same after the real KiCad packed
    /// them and they were put down somewhere.
    #[test]
    #[ignore = "requires the real Blood library and boards from KiCad"]
    fn they_lie_as_in_kicad() {
        let folder = std::path::PathBuf::from(std::env::var_os("KICAD_TEST_PACK").unwrap());
        let mut wrong = 0;
        for n in ["6", "25", "90"] {
            let mut sheet = super::Sheet::new(super::Sheet::load(&folder.join(format!("p{n}.kicad_pcb")), None).unwrap());
            let before = sheet.doc.spots(&[], true).unwrap();
            let ids: Vec<u64> = before.iter().map(|s| s.id).collect();
            let goes = packed(&sheet.bodies(&ids).unwrap());
            let theirs = Document::open(&folder.join(format!("pack/{n}.kicad_pcb"))).unwrap().spots(&[], true).unwrap();
            let mut off = None;
            for (spot, goes) in before.iter().zip(goes) {
                let is = theirs.iter().find(|t| t.reference == spot.reference).unwrap().at;
                let d = [0, 1].map(|k| is[k] - spot.at[k] - goes.1[k]);
                let first = *off.get_or_insert(d);
                if (d[0] - first[0]).abs() + (d[1] - first[1]).abs() > 1e-5 {
                    wrong += 1;
                    println!("{n}: {:?} is {:?} from where KiCad has it", spot.reference, [d[0] - first[0], d[1] - first[1]]);
                }
            }
            println!("{n}: {} parts", ids.len());
        }
        assert_eq!(wrong, 0);
    }
}
