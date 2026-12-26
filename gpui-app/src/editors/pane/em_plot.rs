//! Curves of a simulation as KiCad's EM Simulator derives and draws them, and its map of the board.
use crate::engine::ems::{Model, Run};
use crate::theme::Theme;
use gpui::{App, Bounds, ContentMask, Hsla, PathBuilder, Pixels, Point, SharedString, TextRun, Window, fill, point, px, rgb, size};

pub(super) const S11: u32 = 0xff6b6b;
pub(super) const S21: u32 = 0x40e09b;
pub(super) const S12: u32 = 0xffc44d;
pub(super) const S22: u32 = 0x8ab4ff;
const Z: [u32; 4] = [0x60c4ff, 0x68e4a0, 0xffc05c, 0xb4b4c3];
const V1: u32 = 0xff845c;

/// What is drawn from a run, by frequency and by step.
#[derive(Clone, Debug, Default)]
pub(super) struct Curves {
    pub ghz: Vec<f64>,
    /// S11, S21, S12 and S22 in dB. Of one port only the first.
    pub db: Vec<Vec<f64>>,
    /// The angles of S11 and S21 in degrees.
    pub phase: Vec<Vec<f64>>,
    /// Size, real and imaginary part of what is seen at the first port.
    pub ohm: [Vec<f64>; 3],
    pub ns: Vec<f64>,
    pub volts: Vec<Vec<f64>>,
    pub z0: f64,
    /// The largest |S12 - S21|.
    pub uneven: f64,
}
impl Curves {
    pub fn of(run: &Run) -> Self {
        let n = run.ghz.len();
        let two = run.ports > 1;
        let pairs: &[(usize, usize)] = if two { &[(0, 0), (1, 0), (0, 1), (1, 1)] } else { &[(0, 0)] };
        let list = |of: &dyn Fn(usize) -> f64| (0..n).map(of).collect::<Vec<_>>();
        let db = pairs.iter().map(|&(to, from)| list(&|f| { let [a, b] = run.s(f, to, from); 20. * a.hypot(b).max(1e-6).log10() })).collect();
        let phase = (0..if two { 2 } else { 1 }).map(|to| list(&|f| { let [a, b] = run.s(f, to, 0); b.atan2(a).to_degrees() })).collect();
        let seen: Vec<[f64; 2]> = (0..n).map(|f| {
            // Z0 (1 + S11) / (1 - S11)
            let [a, b] = run.s(f, 0, 0);
            let (over, c) = ((1. - a).powi(2) + b * b, 1. - a * a - b * b);
            if over < 1e-24 { [1000., 0.] } else { [run.ohm * c / over, run.ohm * 2. * b / over] }
        }).collect();
        let ohm = [
            seen.iter().map(|z| z[0].hypot(z[1]).min(1000.)).collect(),
            seen.iter().map(|z| z[0].clamp(-1000., 1000.)).collect(),
            seen.iter().map(|z| z[1].clamp(-1000., 1000.)).collect(),
        ];
        let uneven = if two { (0..n).map(|f| { let (a, b) = (run.s(f, 0, 1), run.s(f, 1, 0)); (a[0] - b[0]).hypot(a[1] - b[1]) }).fold(0., f64::max) } else { 0. };
        Self {
            ghz: run.ghz.clone(), db, phase, ohm, z0: run.ohm, uneven,
            ns: (0..run.v1.len()).map(|i| i as f64 * run.dt * 1e9).collect(),
            volts: if two { vec![run.v1.clone(), run.v2.clone()] } else { vec![run.v1.clone()] },
        }
    }
}

/// The value at `x` between the two nearest points.
pub(super) fn sample(xs: &[f64], ys: &[f64], x: f64) -> Option<f64> {
    if xs.is_empty() || xs.len() != ys.len() || !x.is_finite() { return None }
    let at = xs.partition_point(|v| *v < x);
    if at == 0 { return Some(ys[0]) }
    if at == xs.len() { return ys.last().copied() }
    let (a, b) = (xs[at - 1], xs[at]);
    let t = if b > a { (x - a) / (b - a) } else { 1. };
    Some(ys[at - 1] + t * (ys[at] - ys[at - 1]))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Chart {
    S,
    Impedance,
    Phase,
    Time,
}
impl Chart {
    fn units(self) -> (&'static str, &'static str) {
        match self {
            Self::S => ("Frequency (GHz)", "Magnitude (dB)"),
            Self::Impedance => ("Frequency (GHz)", "Input Impedance (Ω)"),
            Self::Phase => ("Frequency (GHz)", "Phase (deg)"),
            Self::Time => ("Time (ns)", "Port Voltage (V)"),
        }
    }
    pub fn xs(self, c: &Curves) -> &[f64] {
        if self == Self::Time { &c.ns } else { &c.ghz }
    }
    /// Those that are ticked in the list of signals: name, colour, values.
    pub fn curves<'a>(self, c: &'a Curves, on: &[bool; 8]) -> Vec<(&'static str, u32, &'a [f64])> {
        let mut out: Vec<(&'static str, u32, &'a [f64])> = vec![];
        match self {
            Self::S => for (i, (name, color)) in [("S11", S11), ("S21", S21), ("S12", S12), ("S22", S22)].into_iter().enumerate() {
                if on[i] && let Some(ys) = c.db.get(i) { out.push((name, color, ys)) }
            },
            Self::Impedance if on[4] => for (i, name) in ["|Z11|", "Re Z11", "Im Z11"].into_iter().enumerate() {
                out.push((name, Z[i], &c.ohm[i]));
            },
            Self::Phase if on[7] => for (i, (name, color)) in [("∠S11", S11), ("∠S21", S21)].into_iter().enumerate() {
                if let Some(ys) = c.phase.get(i) { out.push((name, color, ys)) }
            },
            Self::Time => for (i, (name, color)) in [("V1(t)", V1), ("V2(t)", S21)].into_iter().enumerate() {
                if on[5 + i] && let Some(ys) = c.volts.get(i) { out.push((name, color, ys)) }
            },
            _ => {}
        }
        out
    }
    /// What the line under the pointer says at `x`.
    pub fn reading(self, c: &Curves, x: f64) -> String {
        let xs = self.xs(c);
        let Some((first, last)) = xs.first().zip(xs.last()) else { return String::new() };
        let x = x.clamp(*first, *last);
        let at = |ys: Option<&Vec<f64>>| ys.and_then(|ys| sample(xs, ys, x)).unwrap_or(0.);
        if self == Self::Time {
            let mut text = format!("Cursor @ t = {x:.3} ns:  V1(t) = {:.4} V", at(c.volts.first()));
            if c.volts.len() > 1 { text += &format!("  |  V2(t) = {:.4} V", at(c.volts.get(1))) }
            return text;
        }
        let two = c.db.len() > 1;
        let [z, re, im] = [0, 1, 2].map(|i| at(Some(&c.ohm[i])));
        let mut text = format!("Cursor @ {x:.2} GHz:");
        if two && self == Self::S {
            for (i, name) in ["S11", "S21", "S12", "S22"].into_iter().enumerate() {
                text += &format!("  {}{name} = {:.2} dB", if i > 0 { "|  " } else { "" }, at(c.db.get(i)));
            }
            return text + &format!("  |  |Z11| = {z:.1} Ω  |  ∠S21 = {:.1}°", at(c.phase.get(1)));
        }
        if !two { text += &format!("  S11 = {:.2} dB  |", at(c.db.first())) }
        text += &format!("  |Z11| = {z:.1} Ω (Re {re:.1}, Im {im:+.1} Ω)  |  ∠S11 = {:.1}°", at(c.phase.first()));
        if two { text += &format!("  |  ∠S21 = {:.1}°", at(c.phase.get(1))) }
        text
    }
}

/// Round steps that cut `from..to` into about `parts`.
fn ticks(from: f64, to: f64, parts: f64) -> (Vec<f64>, usize) {
    let raw = (to - from) / parts.max(1.);
    if !(raw > 0. && raw.is_finite()) { return (vec![from], 2) }
    let ten = 10f64.powf(raw.log10().floor());
    let step = ten * [1., 2., 5., 10.].into_iter().find(|n| n * ten >= raw * 0.999).unwrap_or(10.);
    let first = (from / step - 1e-9).ceil() as i64;
    let last = (to / step + 1e-9).floor() as i64;
    ((first..=last).map(|i| i as f64 * step).collect(), (-step.log10().floor()).max(0.) as usize)
}
/// The least and most of all curves, with some room.
fn span(all: &[(&'static str, u32, &[f64])], also: Option<f64>) -> [f64; 2] {
    let values = all.iter().flat_map(|c| c.2.iter().copied()).chain(also).filter(|v| v.is_finite());
    let [lo, hi] = values.fold([f64::INFINITY, f64::NEG_INFINITY], |[a, b], v| [a.min(v), b.max(v)]);
    if lo > hi { return [0., 1.] }
    let room = if hi - lo < 1e-9 { hi.abs().max(1.) * 0.1 } else { (hi - lo) * 0.06 };
    [lo - room, hi + room]
}

fn write(text: impl Into<SharedString>, at: Point<Pixels>, right: bool, color: Hsla, window: &mut Window, cx: &mut App) {
    let text = text.into();
    let run = TextRun { len: text.len(), font: window.text_style().font(), color, background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(text, px(10.), &[run], None);
    let x = if right { at.x - line.width } else { at.x };
    let _ = line.paint(point(x, at.y), px(13.), window, cx);
}
fn stroke(points: impl IntoIterator<Item = Point<Pixels>>, width: f32, color: impl Into<Hsla>, window: &mut Window) {
    let mut path = PathBuilder::stroke(px(width));
    let mut any = false;
    for p in points {
        if any { path.line_to(p) } else { path.move_to(p) }
        any = true;
    }
    if let Ok(path) = path.build() { window.paint_path(path, color.into()) }
}

/// Where the curves lie inside `b`.
pub(super) fn inner(b: Bounds<Pixels>) -> Bounds<Pixels> {
    let (l, t, r, d) = (px(56.), px(22.), px(16.), px(34.));
    Bounds::new(point(b.origin.x + l, b.origin.y + t), size((b.size.width - l - r).max(px(1.)), (b.size.height - t - d).max(px(1.))))
}

/// `cursor` is where the pointer is, from 0 to 1 across the curves.
pub(super) fn draw_chart(chart: Chart, c: &Curves, on: &[bool; 8], cursor: Option<f32>, b: Bounds<Pixels>, t: &Theme, window: &mut Window, cx: &mut App) {
    let p = inner(b);
    let (x_name, y_name) = chart.units();
    let (w, h) = (f64::from(f32::from(p.size.width)), f64::from(f32::from(p.size.height)));
    let all = chart.curves(c, on);
    let xs = chart.xs(c);
    let (x0, x1) = (xs.first().copied().unwrap_or(0.), xs.last().copied().unwrap_or(1.));
    let x1 = if x1 > x0 { x1 } else { x0 + 1. };
    let [y0, y1] = span(&all, (chart == Chart::Impedance && !all.is_empty()).then_some(c.z0));
    let at = |x: f64, y: f64| point(p.origin.x + px(((x - x0) / (x1 - x0) * w) as f32), p.origin.y + px(((y1 - y) / (y1 - y0) * h) as f32));
    let dim: Hsla = t.dim().into();
    window.paint_quad(fill(p, t.canvas_bg()));
    let (rows, digits) = ticks(y0, y1, h / 44.);
    for y in rows {
        let left = at(x0, y);
        stroke([left, at(x1, y)], 1., t.rule(), window);
        write(format!("{y:.digits$}"), point(left.x - px(6.), left.y - px(6.)), true, dim, window, cx);
    }
    let (columns, digits) = ticks(x0, x1, w / 48.);
    for x in columns {
        let foot = at(x, y0);
        stroke([foot, at(x, y1)], 1., t.rule(), window);
        write(format!("{x:.digits$}"), point(foot.x - px(8.), foot.y + px(4.)), false, dim, window, cx);
    }
    write(y_name, point(b.origin.x + px(6.), b.origin.y + px(4.)), false, dim, window, cx);
    write(x_name, point(p.origin.x + p.size.width, p.origin.y + p.size.height + px(18.)), true, dim, window, cx);
    window.with_content_mask(Some(ContentMask { bounds: p }), |window| {
        if chart == Chart::Impedance && !all.is_empty() {
            stroke([at(x0, c.z0), at(x1, c.z0)], 1., rgb(Z[3]), window);
        }
        for (_, color, ys) in &all {
            // Many steps fall on one column of pixels; the least and most of each are all that shows.
            let per = (xs.len() as f64 / (w * 2.).max(1.)).ceil().max(1.) as usize;
            let mut line = vec![];
            for i in (0..xs.len().min(ys.len())).step_by(per) {
                let part = i..(i + per).min(ys.len()).min(xs.len());
                let by = |a: &usize, b: &usize| ys[*a].total_cmp(&ys[*b]);
                let (Some(a), Some(b)) = (part.clone().min_by(by), part.max_by(by)) else { continue };
                line.push(at(xs[a.min(b)], ys[a.min(b)]));
                if a != b { line.push(at(xs[a.max(b)], ys[a.max(b)])) }
            }
            stroke(line, 1.8, rgb(*color), window);
        }
        if let Some(f) = cursor.filter(|_| !all.is_empty()) {
            let x = x0 + f64::from(f) * (x1 - x0);
            stroke([at(x, y0), at(x, y1)], 1., t.accent(), window);
            for (_, color, ys) in &all {
                let Some(y) = sample(xs, ys, x) else { continue };
                let spot = at(x, y);
                window.paint_quad(fill(Bounds::new(point(spot.x - px(3.), spot.y - px(3.)), size(px(6.), px(6.))), rgb(*color)).corner_radii(px(3.)));
            }
        }
    });
    // The names are in the strip above the curves.
    let names: Vec<(&str, u32)> = all.iter().map(|c| (c.0, c.1)).chain((chart == Chart::Impedance && !all.is_empty()).then_some(("Z0", Z[3]))).collect();
    let mut x = p.origin.x + px(4.);
    for (name, color) in names {
        let y = b.origin.y + px(4.);
        let x_name = x + px(110.);
        window.paint_quad(fill(Bounds::new(point(x_name, y + px(5.)), size(px(12.), px(3.))), rgb(color)));
        write(name.to_owned(), point(x_name + px(16.), y), false, t.text().into(), window, cx);
        x += px(64.);
    }
}

/// What the map shows: the mesh, copper, the field, ports, and the field in dB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shown {
    pub mesh: bool,
    pub copper: bool,
    pub field: bool,
    pub ports: bool,
    pub log: bool,
}
impl Default for Shown {
    fn default() -> Self {
        Self { mesh: true, copper: true, field: true, ports: true, log: true }
    }
}
const HEAT: [[f32; 3]; 5] = [[16., 18., 42.], [72., 24., 118.], [168., 42., 100.], [238., 118., 34.], [252., 244., 152.]];
/// `share` from 0 to 1.
pub(super) fn heat(share: f32) -> u32 {
    let at = share.clamp(0., 1.) * 4.;
    let i = (at as usize).min(3);
    let mix = |k: usize| (HEAT[i][k] + (HEAT[i + 1][k] - HEAT[i][k]) * (at - i as f32)).round() as u32;
    mix(0) << 16 | mix(1) << 8 | mix(2)
}
/// How strong a field is on the scale from 0 to 1: -40 to 0 dB, or in proportion.
pub(super) fn strength(value: f64, most: f64, log: bool) -> f32 {
    if most <= 0. || !value.is_finite() { return 0. }
    let share = value.abs() / most;
    (if log { (20. * share.max(1e-9).log10() + 40.) / 40. } else { share }).clamp(0., 1.) as f32
}

/// Cells of one colour side by side in a row are one rectangle: x from, x to, y, colour.
pub(super) fn bands(field: &[f64], nx: usize, ny: usize, log: bool) -> Vec<(usize, usize, usize, u32)> {
    let most = field.iter().copied().filter(|v| v.is_finite()).fold(0., |a: f64, v| a.max(v.abs()));
    let mut out: Vec<(usize, usize, usize, u32)> = vec![];
    if nx == 0 || field.len() != nx * ny { return out }
    for y in 0..ny {
        for x in 0..nx {
            // 64 colours are more than the eye tells apart here, and make far fewer rectangles.
            let color = heat((strength(field[y * nx + x], most, log) * 63.).round() / 63.);
            match out.last_mut() {
                Some(last) if last.2 == y && last.1 == x && last.3 == color => last.1 = x + 1,
                _ => out.push((x, x + 1, y, color)),
            }
        }
    }
    out
}

pub(super) struct Map<'a> {
    pub model: &'a Model,
    /// The bands of the field and the grid they were made on.
    pub field: Option<&'a [(usize, usize, usize, u32)]>,
    pub shown: Shown,
    pub picked: Option<usize>,
}
/// Where the edges of the cells about `at` lie: halfway to the next line.
fn edges(at: &[f64]) -> Vec<f64> {
    if at.is_empty() { return vec![] }
    let mut out = vec![at[0]];
    out.extend(at.windows(2).map(|w| (w[0] + w[1]) / 2.));
    out.push(at[at.len() - 1]);
    out
}

pub(super) fn draw_map(map: &Map, b: Bounds<Pixels>, t: &Theme, window: &mut Window, cx: &mut App) {
    let m = map.model;
    let (Some(&x0), Some(&x1), Some(&y0), Some(&y1)) = (m.xs.first(), m.xs.last(), m.ys.first(), m.ys.last()) else { return };
    let (w, h) = (f64::from(f32::from(b.size.width)), f64::from(f32::from(b.size.height)));
    let scale = ((w - 24.) / (x1 - x0).max(1e-6)).min((h - 24.) / (y1 - y0).max(1e-6)).max(0.);
    let mid = [(x0 + x1) / 2., (y0 + y1) / 2.];
    let at = |x: f64, y: f64| point(b.origin.x + px((w / 2. + (x - mid[0]) * scale) as f32), b.origin.y + px((h / 2. - (y - mid[1]) * scale) as f32));
    let span = |v: f64| px((v * scale) as f32);
    let quad = |x: f64, y: f64, w: f64, h: f64| Bounds::new(at(x - w / 2., y + h / 2.), size(span(w), span(h)));
    window.with_content_mask(Some(ContentMask { bounds: b }), |window| {
        window.paint_quad(fill(b, t.canvas_bg()));
        if map.shown.field && let Some(bands) = map.field {
            let (ex, ey) = (edges(&m.xs), edges(&m.ys));
            for &(a, z, y, color) in bands {
                if z < ex.len() && y + 1 < ey.len() {
                    window.paint_quad(fill(Bounds::from_corners(at(ex[a], ey[y + 1]), at(ex[z], ey[y])), rgb(color)));
                }
            }
        }
        if let [ax, ay, bx, by] = m.area[..] {
            stroke([at(ax, ay), at(bx, ay), at(bx, by), at(ax, by), at(ax, ay)], 1., t.dim(), window);
        }
        // Lines nearer than two pixels would be one grey plane.
        if map.shown.mesh {
            let color = gpui::Rgba { a: 0.35, ..t.dim() };
            for (list, across) in [(&m.xs, true), (&m.ys, false)] {
                let mut last = f64::NEG_INFINITY;
                for &v in list {
                    if (v - last) * scale < 2. { continue }
                    last = v;
                    stroke(if across { [at(v, y0), at(v, y1)] } else { [at(x0, v), at(x1, v)] }, 0.6, color, window);
                }
            }
        }
        if map.shown.copper {
            // Over a field only a shade of the copper, so that the colours are seen through it.
            let share = if map.shown.field && map.field.is_some() { 0.35 } else { 0.85 };
            let color = |layer: i64| gpui::Rgba { a: share, ..crate::theme::layer_color(&copper_name(layer)) };
            for back in [true, false] {
                let here = |layer: i64| (layer == 2) == back;
                for p in m.pours.iter().filter(|p| here(p.layer) && p.ring.len() > 5) {
                    let mut path = PathBuilder::fill();
                    for (i, c) in p.ring.chunks_exact(2).enumerate() {
                        if i == 0 { path.move_to(at(c[0], c[1])) } else { path.line_to(at(c[0], c[1])) }
                    }
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, Hsla::from(gpui::Rgba { a: share * 0.5, ..color(p.layer) }));
                    }
                }
                for s in m.tracks.iter().filter(|s| here(s.layer)) {
                    let [ax, ay, bx, by, wide] = s.at;
                    stroke([at(ax, ay), at(bx, by)], ((wide * scale) as f32).max(1.), color(s.layer), window);
                    for (x, y) in [(ax, ay), (bx, by)] {
                        window.paint_quad(fill(quad(x, y, wide, wide), color(s.layer)).corner_radii(span(wide / 2.)));
                    }
                }
                for l in m.lands.iter().filter(|l| here(l.layer)) {
                    let [x, y, w, h] = l.at;
                    window.paint_quad(fill(quad(x, y, w, h), color(l.layer)).corner_radii(if l.round { span(w.min(h) / 2.) } else { px(0.) }));
                }
            }
            for &[x, y, d] in &m.vias {
                window.paint_quad(fill(quad(x, y, d, d), gpui::Rgba { a: share, ..t.warn() }).corner_radii(span(d / 2.)));
            }
        }
        if map.shown.ports {
            for (i, p) in m.ports.iter().enumerate() {
                let color = if p.active { rgb(S11) } else { rgb(S21) };
                let c = at(p.x, p.y);
                let ring = Bounds::new(point(c.x - px(6.), c.y - px(6.)), size(px(12.), px(12.)));
                window.paint_quad(fill(ring, t.canvas_bg()).corner_radii(px(6.)).border_widths(px(if map.picked == Some(i) { 3. } else { 2. })).border_color(color));
                write(format!("{} ({})", p.name, if p.active { "TX" } else { "Load" }), point(c.x + px(10.), c.y - px(7.)), false, t.text().into(), window, cx);
            }
        }
    });
}
/// A layer's name by KiCad's number.
pub(super) fn copper_name(layer: i64) -> String {
    match layer { 0 => "F.Cu".into(), 2 => "B.Cu".into(), n => format!("In{}.Cu", n / 2 - 1) }
}
pub(super) fn copper_number(name: &str) -> Option<i64> {
    match name {
        "F.Cu" => Some(0),
        "B.Cu" => Some(2),
        _ => name.strip_prefix("In")?.strip_suffix(".Cu")?.parse::<i64>().ok().filter(|n| *n > 0).map(|n| 2 * n + 2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn run() -> Run {
        // S11 = 0.5, S12 = 0.25, S21 = j, S22 = 0 and then a short at the first port.
        let s = vec![0.5, 0., 0.25, 0., 0., 1., 0., 0., -1., 0., 0., 0., 0., 0., 0., 0.];
        Run { ports: 2, ohm: 50., dt: 1e-12, ghz: vec![1., 3.], s, v1: vec![0., 1., 0.], v2: vec![0.; 3], ..Default::default() }
    }

    #[test]
    fn curves_are_kicads() {
        let c = Curves::of(&run());
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-3, "{a} is not {b}");
        near(c.db[0][0], -6.0206);
        near(c.db[1][0], 0.);
        near(c.db[2][0], -12.0412);
        near(c.db[3][0], -120.);
        near(c.phase[1][0], 90.);
        // 50 x 1.5 / 0.5, and nothing at a short.
        near(c.ohm[0][0], 150.);
        near(c.ohm[0][1], 0.);
        near(c.uneven, 1.0625f64.sqrt());
        near(c.ns[2], 0.002);
        // An open end has no size: it is drawn at the top.
        let open = Curves::of(&Run { ports: 1, ohm: 50., ghz: vec![1.], s: vec![1., 0.], ..Default::default() });
        assert_eq!((open.ohm[0][0], open.db.len(), open.volts.len()), (1000., 1, 1));
    }

    #[test]
    fn the_reading_lies_between_two_points() {
        let c = Curves::of(&run());
        assert!(Chart::Impedance.reading(&c, 2.).starts_with("Cursor @ 2.00 GHz:  |Z11| = 75.0 Ω (Re 75.0, Im +0.0 Ω)  |  ∠S11 = 90.0°"), "{}", Chart::Impedance.reading(&c, 2.));
        assert!(Chart::S.reading(&c, 0.).starts_with("Cursor @ 1.00 GHz:  S11 = -6.02 dB  |  S21 = 0.00 dB  |  S12 = -12.04 dB"));
        assert_eq!(Chart::Time.reading(&c, 0.0005), "Cursor @ t = 0.001 ns:  V1(t) = 0.5000 V  |  V2(t) = 0.0000 V");
        assert_eq!(Chart::S.reading(&Curves::default(), 1.), "");
        let on = [true, false, true, false, false, true, true, true];
        assert_eq!(Chart::S.curves(&c, &on).iter().map(|c| c.0).collect::<Vec<_>>(), ["S11", "S12"]);
        assert!(Chart::Impedance.curves(&c, &on).is_empty() && Chart::Phase.curves(&c, &on).len() == 2);
    }

    #[test]
    fn axes_have_round_steps() {
        assert_eq!(ticks(0.1, 10., 5.), (vec![2., 4., 6., 8., 10.], 0));
        assert_eq!(ticks(-0.31, 0.12, 4.).0.len(), 2);
        assert_eq!(ticks(1., 1., 4.).0, [1.]);
    }

    #[test]
    fn a_field_is_drawn_in_bands() {
        assert_eq!((heat(0.), heat(1.), heat(0.5)), (0x10122a, 0xfcf498, 0xa82a64));
        assert_eq!((strength(0.1, 1., true), strength(0.1, 1., false), strength(1., 0., true)), (0.5, 0.1, 0.));
        let b = bands(&[1., 1., 0., 0., 0., 0.], 3, 2, true);
        assert_eq!(b.iter().map(|b| (b.0, b.1, b.2)).collect::<Vec<_>>(), [(0, 2, 0), (2, 3, 0), (0, 3, 1)]);
        assert!(bands(&[1.], 3, 2, true).is_empty());
        assert_eq!(edges(&[0., 1., 3.]), [0., 0.5, 2., 3.]);
        for (n, name) in [(0, "F.Cu"), (2, "B.Cu"), (4, "In1.Cu"), (62, "In30.Cu")] {
            assert_eq!((copper_name(n).as_str(), copper_number(name)), (name, Some(n)));
        }
        assert_eq!(copper_number("F.SilkS"), None);
    }
}
