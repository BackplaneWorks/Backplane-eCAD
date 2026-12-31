//! Track width, pair gap and delay for an impedance, as the tuning profiles of KiCad work them out
//! (`PANEL_SETUP_TUNING_PROFILE_INFO` and `common/transline_calculations`). Lengths are in metres here. What KiCad works out beside these three (losses, the even mode, a cover far away) is left out.
use std::f64::consts::{E, PI};

use super::{BoardSetup, Cell, Table, plain};
use crate::editors::sexpr::Sexpr;

const ZF0: f64 = 376.730313412;
const VACUUM: f64 = 8.854e-12;

/// What is between a track and its planes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Around {
    pub er: f64,
    /// Above a track inside the board, and the only one for a track outside.
    pub above: f64,
    pub below: f64,
    pub metal: f64,
    /// How thick the solder mask is, and its constant.
    pub mask: Option<[f64; 2]>,
    /// Inside the board.
    pub inside: bool,
    pub hertz: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Wanted {
    Width,
    Gap,
    Delay,
}
/// Impedance in ohms and delay in ps/cm.
type Found = [f64; 2];

fn delay(er: f64) -> f64 {
    er.sqrt() * (1.0e10 / 2.99e8)
}

// ---- outside: Hammerstad and Jensen, Kirschning and Jansen

fn homogeneous(u: f64) -> f64 {
    let f = 6. + (2. * PI - 6.) * (-(30.666 / u).powf(0.7528)).exp();
    (ZF0 / (2. * PI)) * (f / u + (1. + 4. / (u * u)).sqrt()).ln()
}
fn wider(u: f64, t: f64, er: f64) -> f64 {
    if t <= 0. {
        return 0.;
    }
    let by = (t / PI) * (1. + (4. * E) * (6.517 * u).sqrt().tanh().powi(2) / t).ln();
    0.5 * by * (1. + 1. / (er - 1.).sqrt().cosh())
}
fn thickness_share(u: f64, t: f64) -> f64 {
    (2. * 2f64.ln() / PI) * (t / u.sqrt())
}
/// The impedance of one track and its constant, both without regard to the frequency.
fn still(u: f64, t: f64, er: f64) -> Found {
    let plain = homogeneous(u + wider(u, t, 1.));
    let u = u + wider(u, t, er);
    let own = homogeneous(u);
    let (u2, u3, u4) = (u * u, u * u * u, u * u * u * u);
    let a = 1. + ((u4 + u2 / 2704.) / (u4 + 0.432)).ln() / 49. + (1. + u3 / 5929.741).ln() / 18.7;
    let b = 0.564 * ((er - 0.9) / (er + 3.)).powf(0.053);
    let q = (1. + 10. / u).powf(-a * b) - thickness_share(u, t);
    let e = 0.5 * (er + 1.) + 0.5 * q * (er - 1.);
    [own / e.sqrt(), e * (plain / own).powi(2)]
}
/// The share of the field in a mask (Wan and Hoorfar 2000).
fn mask_share(u: f64, top: f64) -> f64 {
    let w = u + (2. / PI) * (17.08 * (0.5 * u + 0.92)).ln();
    let denom = w * PI - 4.;
    if denom <= 0. || !denom.is_finite() {
        return 0.;
    }
    let v = (2. / PI) * ((2. * PI / denom) * (top - 1.)).atan();
    let half = 0.5 * PI * v;
    if u >= 1. {
        let q1 = 1. - (w * PI - 1.).ln() / (2. * w);
        let inner = 2. * w * half.cos() / (2. * top - 1. + v) + half.sin();
        if inner <= 0. || !inner.is_finite() {
            return 0.;
        }
        return (1. - q1 - (1. - v) / (2. * w) * inner.ln()).max(0.);
    }
    let strip = (8. / u).ln();
    if !strip.is_finite() || strip <= 0. {
        return 0.;
    }
    let q1 = 0.5 + 0.9 / (PI * strip);
    let b = (top + 1.) / (top + 0.25 * u - 1.);
    if b <= 0. || !b.is_finite() {
        return 0.;
    }
    let cos = b.sqrt() * (top - 1. + 0.125 * u) / top;
    if !cos.is_finite() {
        return 0.;
    }
    (1. - q1 - (b.ln() * cos.clamp(-1., 1.).acos()) / (4. * strip)).max(0.)
}
/// What a mask makes of an impedance and its constant.
fn masked([z, e]: Found, u: f64, about: &Around) -> Found {
    let Some([thick, er]) = about.mask.filter(|[c, er]| *c > 0. && c.is_finite() && *er > 1. && er.is_finite()) else { return [z, e] };
    if about.er <= 1. || u <= 0. {
        return [z, e];
    }
    let share = (mask_share(u, 1. + thick / about.above) - mask_share(u, 1.)).max(0.);
    if share <= 0. {
        return [z, e];
    }
    let new = e + share * (er - 1.);
    [z * (e / new).sqrt(), new]
}
/// The first factors of how much the constant grows with the frequency.
fn growth(u: f64, er: f64, f: f64) -> [f64; 2] {
    let p1 = 0.27488 + u * (0.6315 + 0.525 / (1. + 0.0157 * f).powf(20.)) - 0.065683 * (-8.7513 * u).exp();
    let p2 = 0.33622 * (1. - (-0.03442 * er).exp());
    let p3 = 0.0363 * (-4.6 * u).exp() * (1. - (-(f / 38.7).powf(4.97)).exp());
    let p4 = 1. + 2.751 * (1. - (-(er / 15.916).powf(8.)).exp());
    [p1 * p2, p3 * p4 + 0.1844]
}
/// The same at a frequency times height `f`, in GHz mm.
fn moving([z, e0]: Found, u: f64, er: f64, f: f64) -> Found {
    let [p, q] = growth(u, er, f);
    let e = er - (er - e0) / (1. + p * (q * f).powf(1.5763));
    let r1 = 0.03891 * er.powf(1.4);
    let r2 = 0.267 * u.powf(7.);
    let r3 = 4.766 * (-3.228 * u.powf(0.641)).exp();
    let r4 = 0.016 + (0.0514 * er).powf(4.524);
    let r5 = (f / 28.843).powf(12.);
    let r6 = 22.2 * u.powf(1.92);
    let r7 = 1.206 - 0.3144 * (-r1).exp() * (1. - (-r2).exp());
    let r8 = 1. + 1.275 * (1. - (-0.004625 * r3 * er.powf(1.674) * (f / 18.365).powf(2.745)).exp());
    let s = (er - 1.).powf(6.);
    let r9 = 5.086 * r4 * (r5 / (0.3838 + 0.386 * r4)) * ((-r6).exp() / (1. + 1.2992 * r5)) * (s / (1. + 10. * s));
    let r10 = 0.00044 * er.powf(2.136) + 0.0184;
    let s = (f / 19.47).powf(6.);
    let r11 = s / (1. + 0.0962 * s);
    let r12 = 1. / (1. + 0.00245 * u * u);
    let r13 = 0.9408 * e.powf(r8) - 0.9603;
    let r14 = (0.9408 - r9) * e0.powf(r8) - 0.9603;
    let r15 = 0.707 * r10 * (f / 12.3).powf(1.097);
    let r16 = 1. + 0.0503 * er * er * r11 * (1. - (-(u / 15.).powf(6.)).exp());
    let r17 = r7 * (1. - 1.1241 * (r12 / r16) * (-0.026 * f.powf(1.15656) - r15).exp());
    [z * (r13 / r14).powf(r17), e]
}
fn outside(w: f64, about: &Around) -> Found {
    let (h, er) = (about.above, about.er);
    let u = w / h;
    let [z, e] = moving(masked(still(u, about.metal / h, er), u, about), u, er, about.hertz * h / 1e6);
    [z, delay(e)]
}
/// One track of a pair, driven against the other.
fn pair_outside(w: f64, s: f64, about: &Around) -> Found {
    let (h, er) = (about.above, about.er);
    let (u, g, t, f) = (w / h, s / h, about.metal / h, about.hertz * h / 1e6);
    let (mut even, mut odd) = (0., 0.);
    if t > 0. {
        let by = (1.25 * t / PI) * (1. + ((2. + (4. * PI * u - 2.) / (1. + (-100. * (u - 1. / (2. * PI))).exp())) / t).ln());
        let gap = t / (g * er);
        even = by * (1. - 0.5 * (-0.69 * by / gap).exp());
        odd = even + gap;
    }
    let (even, odd) = (u + even, u + odd);
    let [single, e] = still(u, 0., er);
    let [single_f, _] = moving([single, e], u, er, f);

    let b = 0.747 * er / (0.15 + er);
    let c = b - (b - 0.207) * (-0.414 * odd).exp();
    let q = (-c * g.powf(0.593 + 0.694 * (-0.562 * odd).exp())).exp() - thickness_share(odd, t);
    let a = 0.7287 * (e - 0.5 * (er + 1.)) * (1. - (-0.179 * odd).exp());
    let e0 = (0.5 * (er + 1.) + a - e) * q + e;

    let q1 = 0.8695 * even.powf(0.194);
    let q2 = 1. + 0.7519 * g + 0.189 * g.powf(2.31);
    let q3 = 0.1975 + (16.6 + (8.4 / g).powf(6.)).powf(-0.387) + (g.powf(10.) / (1. + (g / 3.4).powf(10.))).ln() / 241.;
    let q4 = 2. * q1 / (q2 * ((-g).exp() * even.powf(q3) + (2. - (-g).exp()) * even.powf(-q3)));
    let q5 = 1.794 + 1.14 * (1. + 0.638 / (g + 0.517 * g.powf(2.43))).ln();
    let q6 = 0.2305 + (g.powf(10.) / (1. + (g / 5.8).powf(10.))).ln() / 281.3 + (1. + 0.598 * g.powf(1.154)).ln() / 5.1;
    let q7 = (10. + 190. * g * g) / (1. + 82.3 * g * g * g);
    let q8 = (-6.5 - 0.95 * g.ln() - (g / 0.15).powf(5.)).exp();
    let q9 = q7.ln() * (q8 + 1. / 16.5);
    let q10 = (q2 * q4 - q5 * (odd.ln() * q6 * odd.powf(-q9)).exp()) / q2;
    let z = single * (e / e0).sqrt() / (1. - e.sqrt() * q10 * single / ZF0);
    let [z, e0] = masked([z, e0], u, about);

    let [p, q] = growth(u, er, f);
    let p8 = 0.7168 * (1. + 1.076 / (1. + 0.0576 * (er - 1.)));
    let p9 = p8 - 0.7913 * (1. - (-(f / 20.).powf(1.424)).exp()) * (2.481 * (er / 8.).powf(0.946)).atan();
    let p10 = 0.242 * (er - 1.).powf(0.55);
    let p11 = 0.6366 * ((-0.3401 * f).exp() - 1.) * (1.263 * (u / 3.).powf(1.629)).atan();
    let p12 = p9 + (1. - p9) / (1. + 1.183 * u.powf(1.376));
    let p13 = 1.695 * p10 / (0.414 + 1.605 * p10);
    let p14 = 0.8928 + 0.1072 * (1. - (-0.42 * (f / 20.).powf(3.215)).exp());
    let p15 = (1. - 0.8928 * (1. + p11) * p12 * (-p13 * g.powf(1.092)).exp() / p14).abs();
    let e_f = er - (er - e0) / (1. + p * (q * f * p15).powf(1.5763));

    let q29 = 15.16 / (1. + 0.196 * (er - 1.).powi(2));
    let s = (er - 1.).powi(3);
    let q28 = 0.149 * s / (94.5 + 0.038 * s);
    let s = (er - 1.).powf(1.5);
    let q27 = 0.4 * g.powf(0.84) * (1. + 2.5 * s / (5. + s));
    let s = ((er - 1.) / 13.).powf(12.);
    let q26 = 30. - 22.2 * (s / (1. + 3. * s)) - q29;
    let s = (er - 1.) * (er - 1.);
    let q25 = (0.3 * f * f / (10. + f * f)) * (1. + 2.333 * s / (5. + s));
    let q24 = 2.506 * q28 * u.powf(0.894) * ((1. + 1.3 * u) * f / 99.25).powf(4.29) / (3.575 + u.powf(0.894));
    let q23 = 1. + 0.005 * f * q27 / ((1. + 0.812 * (f / 15.).powf(1.9)) * (1. + 0.025 * u * u));
    let q22 = 0.925 * (f / q26).powf(1.536) / (1. + 0.3 * (f / 30.).powf(1.536));
    let z = single_f + (z * (e_f / e0).powf(q22) - single_f * q23) / (1. + q24 + (0.46 * g).powf(2.2) * q25);
    [z, delay(e_f)]
}

// ---- inside: Wheeler and Cohn

fn between(w: f64, high: f64, t: f64, er: f64) -> f64 {
    let free = high - t;
    if w / free >= 0.35 {
        let z = w + (2. * high * ((2. * high - t) / free).ln() - t * (high * high / free / free - 1.).ln()) / PI;
        return ZF0 * free / er.sqrt() / 4. / z;
    }
    let flat = if t / w > 1. { w / t } else { t / w };
    let round = 1. + flat / PI * (1. + (4. * PI / flat).ln()) + 0.236 * flat.powf(1.65);
    let round = round * if t / w > 1. { t / 2. } else { w / 2. };
    ZF0 / 2. / PI / er.sqrt() * (4. * high / PI / round).ln()
}
/// `at` is from one plane to the track, `high` from plane to plane.
fn strip(w: f64, at: f64, high: f64, t: f64, er: f64) -> f64 {
    2. / (1. / between(w, 2. * at + t, t, er) + 1. / between(w, 2. * (high - at) - t, t, er))
}
fn inside(w: f64, about: &Around) -> Found {
    [strip(w, about.above, about.above + about.metal + about.below, about.metal, about.er), delay(about.er)]
}
/// The complete elliptic integral of the first kind.
fn elliptic(m: f64) -> f64 {
    if m == 1. {
        return f64::INFINITY;
    }
    let (mut a, mut b) = (1., (1. - m).sqrt());
    for _ in 0..16 {
        let (mean, c) = ((a + b) / 2., (a - b) / 2.);
        b = (a * b).sqrt();
        a = mean;
        if c / a < 2.2204460492503131e-16 {
            return PI / 2. / a;
        }
    }
    0.
}
/// One track of a pair in the middle between two planes.
fn pair_centred(w: f64, s: f64, high: f64, t: f64, er: f64) -> f64 {
    let quarter = ZF0 / (4. * er.sqrt());
    let near = (PI * w / (2. * high)).tanh();
    let x = 2. * (PI * (w + s) / (2. * high));
    let odd = near * ((x.exp() + 1.) / (x.exp() - 1.));
    let thin = quarter * (elliptic((1. - odd.powi(2)).sqrt()) / elliptic(odd));
    if t == 0. {
        return thin;
    }
    let single = strip(w, high / 2., high, t, er);
    let x = PI * w / (2. * high);
    let single_thin = quarter * (elliptic(2. / (x.exp() + (-x).exp())) / elliptic(near));
    let k = 1. / (1. - t / high);
    let fringe = (VACUUM * er / PI) * (2. * k * (k + 1.).ln() - (k - 1.) * (1. / (1. - t / high).powi(2) - 1.).ln());
    let flat = (VACUUM * er / PI) * 2. * 2f64.ln();
    if s / t >= 5. {
        return 1. / (1. / single + (fringe / flat) * (1. / thin - 1. / single_thin));
    }
    let eta = ZF0 / er.sqrt();
    1. / (1. / thin + (1. / single - 1. / single_thin) - (2. / eta) * (fringe - flat) / (VACUUM * er) + (2. * t) / (eta * s))
}
fn pair_inside(w: f64, s: f64, about: &Around) -> Found {
    let (t, er) = (about.metal, about.er);
    let high = about.above + t + about.below;
    // From a plane to the middle of the metal.
    let at = about.above + 0.5 * t;
    let z = if (at - high / 2.).abs() <= high * 1e-9 {
        pair_centred(w, s, high, t, er)
    } else if !(at > 0.5 * t && at < high - 0.5 * t) {
        f64::NAN
    } else {
        let z = 2. / (1. / pair_centred(w, s, 2. * at, t, er) + 1. / pair_centred(w, s, 2. * (high - at), t, er));
        let off = (0.5 - at / high).abs().powf(2.2) * ((t + w) / high).powf(2.9);
        z * (1. - (0.26 * PI / 8.) * er.sqrt() * z * off)
    };
    [z, delay(er)]
}

/// `MinimiseZ0Error1D`: Newton's method from `at` on.
fn reach(target: f64, mut at: f64, of: impl Fn(f64) -> f64) -> Option<f64> {
    if at == 0. || !at.is_finite() {
        at = 0.001;
    }
    let mut now = of(at);
    for _ in 0..=250 {
        if (target - now).abs() <= 1e-6 {
            return Some(at);
        }
        let step = at / 100.;
        at += step;
        let slope = (of(at) - now) / step;
        at += (target - now) / slope - step;
        if at <= 0. {
            at = step;
        }
        now = of(at);
    }
    // KiCad takes wherever this ended. Far from the target that is no answer.
    ((target - now).abs() <= target * 1e-3).then_some(at)
}
fn first_width(target: f64, about: &Around) -> f64 {
    let er = about.er;
    let a = (target / ZF0 / 2. / PI) * ((er + 1.) / 2.).sqrt() + (er - 1.) / (er + 1.) * (0.23 + 0.11 / er);
    let b = ZF0 / 2. * PI / (target * er.sqrt());
    let u = if a > 1.52 {
        8. * a.exp() / ((2. * a).exp() - 2.)
    } else {
        (2. / PI) * (b - 1. - (2. * b - 1.).ln() + ((er - 1.) / (2. * er)) * ((b - 1.).ln() + 0.39 - 0.61 / er))
    };
    u * about.above
}

fn line(w: f64, gap: Option<f64>, about: &Around) -> Found {
    match (gap, about.inside) {
        (None, false) => outside(w, about),
        (None, true) => inside(w, about),
        (Some(s), false) => pair_outside(w, s, about),
        (Some(s), true) => pair_inside(w, s, about),
    }
}
/// Width, gap and delay in metres and ps/cm. A single track has no gap.
pub(super) fn solve(wanted: Wanted, target: f64, width: f64, gap: Option<f64>, about: &Around) -> Result<[f64; 3], String> {
    let at = |w, s| line(w, s, about);
    // A pair has twice the impedance of one of its tracks.
    let each = if gap.is_some() { target / 2. } else { target };
    let (mut w, mut s) = (width, gap);
    match wanted {
        Wanted::Width => {
            let from = if gap.is_none() && !about.inside { first_width(target, about) } else { 0.001 };
            w = reach(each, from, |w| at(w, s)[0]).ok_or(if gap.is_some() { "No width gives this impedance with this gap" } else { "No width gives this impedance on this layer" })?;
        }
        Wanted::Gap => s = Some(reach(each, 0.001, |s| at(w, Some(s))[0]).ok_or("No gap gives this impedance with this width")?),
        Wanted::Delay => {}
    }
    let [_, delay] = at(w, s);
    if !(w.is_finite() && w > 0. && s.is_none_or(|s| s.is_finite() && s > 0.)) {
        return Err("No width or gap gives this impedance".into());
    }
    if !(delay.is_finite() && delay > 0.) {
        return Err("The delay cannot be worked out for these sizes".into());
    }
    Ok([w, s.unwrap_or(0.), delay])
}

// ---- the board

/// `DIELECTRIC_DJORDJEVIC_SARKAR`: the constant that a material measured at `at` has at `hertz`.
fn at_frequency(er: f64, loss: f64, at: f64, hertz: f64) -> f64 {
    const ENDS: [f64; 2] = [1e3, 1e12];
    if loss == 0. || !(ENDS[0]..=ENDS[1]).contains(&at) {
        return er;
    }
    // ln((f2 + jf) / (f1 + jf))
    let ln = |f: f64| [0.5 * ((ENDS[1] * ENDS[1] + f * f) / (ENDS[0] * ENDS[0] + f * f)).ln(), (f / ENDS[1]).atan() - (f / ENDS[0]).atan()];
    let [re, im] = ln(at);
    er * (1. + loss * re / im) - loss * er / im * ln(hertz)[0]
}
/// The sheets of a layer in the stackup: how thick in mm, and their constant.
fn sheets(layer: &Sexpr, hertz: f64) -> Vec<[f64; 2]> {
    let insulation = !layer.arg(0).ends_with(".Mask");
    layer.items()[2..].split(|n| matches!(n, Sexpr::Atom(a) if a == "addsublayer")).map(|own| {
        let of = |key: &str| own.iter().find(|n| n.key() == key);
        let number = |key: &str, none: f64| of(key).and_then(|n| n.num(0)).unwrap_or(none);
        let er = number("epsilon_r", if insulation { 4.5 } else { 3.3 });
        let bends = insulation && of("dielectric_model").is_some_and(|m| m.arg(0) == "djordjevic_sarkar");
        let er = if bends { at_frequency(er, number("loss_tangent", 0.02), number("spec_frequency", 1e9), hertz) } else { er };
        [number("thickness", if insulation { 0. } else { 0.01 }), er]
    }).collect()
}
/// `calculateAverageDielectricConstants`: thickness in metres and the constant.
fn average(sheets: &[[f64; 2]]) -> [f64; 2] {
    let high: f64 = sheets.iter().map(|s| s[0]).sum();
    if high <= 0. { [0.; 2] } else { [high / 1000., sheets.iter().map(|s| s[0] * s[1]).sum::<f64>() / high] }
}

impl BoardSetup {
    fn around(&self, profile: usize, row: usize) -> Result<Around, String> {
        let text = |column| self.default_raw(Cell(Table::Lane(profile), row, column)).unwrap_or_default();
        let of = |column| self.default_raw(Cell(Table::Profile, profile, column)).unwrap_or_default();
        let hertz = of(3).parse::<f64>().ok().filter(|f| *f > 0.).ok_or("Give the profile a frequency above 0 first")? * 1e9;
        let made;
        let stackup = match self.part("setup").get("stackup") {
            Some(own) => own,
            None => { made = self.usual_stackup(); &made }
        };
        let layers: Vec<&Sexpr> = stackup.all("layer").filter(|l| l.items().len() > 1).collect();
        let place = |name: &str| layers.iter().position(|l| l.arg(0) == name);
        let signal = text(0);
        let at = place(&signal).ok_or_else(|| format!("The stackup has no layer {signal}"))?;
        let metal = layers[at].get("thickness").and_then(|t| t.num(0)).unwrap_or(0.035) / 1000.;
        if metal <= 0. {
            return Err(format!("{signal} has no thickness in the stackup"));
        }
        let plane = |column: usize, side: &str| -> Result<usize, String> {
            let name = text(column);
            if name.is_empty() {
                return Err(format!("Choose the reference {side} {signal} first"));
            }
            place(&name).ok_or_else(|| format!("The stackup has no layer {name}"))
        };
        let gap = |a: usize, b: usize| -> Vec<[f64; 2]> { layers[a.min(b) + 1..a.max(b)].iter().filter(|l| l.arg(0).starts_with("dielectric")).flat_map(|l| sheets(l, hertz)).collect() };
        if signal == "F.Cu" || signal == "B.Cu" {
            let front = signal == "F.Cu";
            let to = if front { plane(2, "below")? } else { plane(1, "above")? };
            if to == at {
                return Err("The reference has to be another layer than the signal".into());
            }
            let [above, er] = average(&gap(at, to));
            if above <= 0. {
                return Err(format!("There is no insulation between {signal} and its reference"));
            }
            let mask = (of(4) == "yes").then(|| place(if front { "F.Mask" } else { "B.Mask" })).flatten();
            let mask = mask.map(|m| { let all = sheets(layers[m], hertz); [all[0][0] / 1000., all[0][1]] });
            return Ok(Around { er, above, metal, mask, hertz, ..Around::default() });
        }
        let (up, down) = (plane(1, "above")?, plane(2, "below")?);
        if up >= at || down <= at {
            return Err(format!("The references have to be above and below {signal}"));
        }
        let (above, below) = (gap(up, at), gap(at, down));
        let er = average(&[above.clone(), below.clone()].concat())[1];
        let (above, below) = (average(&above)[0], average(&below)[0]);
        if above <= 0. || below <= 0. {
            return Err(format!("There is no insulation between {signal} and its references"));
        }
        Ok(Around { er, above, below, metal, inside: true, hertz, mask: None })
    }
    /// Works out one size of a profile's layer from the others, and the delay.
    pub(super) fn work_out(&mut self, profile: usize, row: usize, wanted: Wanted) -> Result<(), String> {
        let number = |cell: Cell| self.default_raw(cell).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.);
        let target = number(Cell(Table::Profile, profile, 2));
        if target <= 0. {
            return Err("Give the profile an impedance above 0 first".into());
        }
        let pair = self.default_raw(Cell(Table::Profile, profile, 1)).as_deref() == Some("differential");
        let [width, gap] = [3, 4].map(|c| number(Cell(Table::Lane(profile), row, c)) / 1000.);
        if wanted != Wanted::Width && width <= 0. {
            return Err("Give the track a width first".into());
        }
        if pair && wanted != Wanted::Gap && gap <= 0. {
            return Err("Give the pair a gap first".into());
        }
        let about = self.around(profile, row)?;
        let [w, s, delay] = solve(wanted, target, width, pair.then_some(gap), &about)?;
        // Whole nanometres, and hundredths of a femtosecond in a millimetre.
        let nm = |m: f64| plain((m * 1e9).trunc() / 1e6);
        let size = match wanted {
            Wanted::Width => Some((3, nm(w))),
            Wanted::Gap => Some((4, nm(s))),
            Wanted::Delay => None,
        };
        for (column, value) in size.into_iter().chain([(5, plain((delay * 1e5).trunc() / 1e5))]) {
            self.set_default(Cell(Table::Lane(profile), row, column), &value)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "line_calc_tests.rs"]
mod tests;
