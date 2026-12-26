//! Native GPUI PCB Calculator (`pcb_calculator` parity).
//!
//! Pure-Rust engineering solvers matching KiCad 10.99's `pcb_calculator`:
//! - **Track Width:** IPC-2152 Brooks & Adam fit (`WidthFromCurrent` / `CurrentFromWidth`),
//!   DC resistance, voltage drop, and power loss.
//! - **Transmission Line:** Microstrip (Hammerstad-Jensen) & Stripline (IPC-2141A) $Z_0$,
//!   effective $\varepsilon_r$, propagation delay, and target-$Z_0$ width synthesis.
//! - **Via Size:** Cylindrical plating cross-section, DC & thermal resistance, IPC-2221 ampacity,
//!   parasitic capacitance, inductance, rise-time degradation, and reactance.
//! - **Electrical Spacing:** IPC-2221C (Dec 2023) Table 6-1 minimum clearances across all 8
//!   conductor categories (`B1`–`B5`, `A6`–`A8`) including the `> 500 V` linear slope.
//! - **Regulator / Attenuators:** E12/E24/E96 resistor divider pair finder and RF Pi / Tee /
//!   Bridged-Tee / Resistive Splitter attenuator calculators.

use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Render, ShapedLine, SharedString,
    UTF16Selection, Window, div, point, px, size,
};

use super::board_setup::{Clip, TextBox};
use crate::theme::Theme;
use crate::ui::icons::{Icon, icon};

const MIL_IN_MM: f64 = 0.0254;
const MM_IN_M: f64 = 1e-3;
const COPPER_RESISTIVITY: f64 = 1.72e-8; // Ohm * m
const COPPER_THERMAL_RESISTIVITY: f64 = 2.49e-3; // m * K / W
const SPEED_OF_LIGHT_MM_PER_PS: f64 = 0.299_792_458; // mm / ps

// ---- 1. Track Width (IPC-2152 Brooks & Adam)

#[derive(Clone, Copy, Debug)]
struct BaCoeffs {
    k: f64,
    a: f64,
    b: f64,
    c: f64,
}

const EXTERNAL_COEFFS: BaCoeffs = BaCoeffs { k: 215.3, a: 2.0, b: -1.15, c: -1.0 };
const INTERNAL_HALF_OZ_COEFFS: BaCoeffs = BaCoeffs { k: 120.0, a: 2.0, b: -1.10, c: -1.52 };
const INTERNAL_1OZ_COEFFS: BaCoeffs = BaCoeffs { k: 200.0, a: 1.9, b: -1.10, c: -1.52 };
const INTERNAL_2OZ_COEFFS: BaCoeffs = BaCoeffs { k: 300.0, a: 2.0, b: -1.15, c: -1.52 };
const INTERNAL_3OZ_COEFFS: BaCoeffs = BaCoeffs { k: 262.5, a: 1.9, b: -1.15, c: -1.52 };

const HALF_OZ_MILS: f64 = 0.689;
const ONE_OZ_MILS: f64 = 1.378;
const TWO_OZ_MILS: f64 = 2.756;
const THREE_OZ_MILS: f64 = 4.134;

fn ba_coeffs(internal: bool, thickness_mils: f64) -> BaCoeffs {
    if !internal {
        return EXTERNAL_COEFFS;
    }
    if thickness_mils < (HALF_OZ_MILS + ONE_OZ_MILS) * 0.5 {
        INTERNAL_HALF_OZ_COEFFS
    } else if thickness_mils < (ONE_OZ_MILS + TWO_OZ_MILS) * 0.5 {
        INTERNAL_1OZ_COEFFS
    } else if thickness_mils < (TWO_OZ_MILS + THREE_OZ_MILS) * 0.5 {
        INTERNAL_2OZ_COEFFS
    } else {
        INTERNAL_3OZ_COEFFS
    }
}

/// IPC-2152 Brooks & Adam track width (in mm) from current (A), copper thickness (mm), and ΔT (°C).
pub fn track_width_mm_from_current(
    current_a: f64,
    thickness_mm: f64,
    delta_t_c: f64,
    internal: bool,
) -> Option<f64> {
    if current_a <= 0.0 || thickness_mm <= 0.0 || delta_t_c <= 0.0 {
        return None;
    }
    let th_mils = thickness_mm / MIL_IN_MM;
    let k = ba_coeffs(internal, th_mils);
    let denom = k.k * current_a.powf(k.a) * th_mils.powf(k.c);
    let w_mils = (delta_t_c / denom).powf(1.0 / k.b);
    w_mils.is_finite().then_some(w_mils * MIL_IN_MM)
}

/// IPC-2152 Brooks & Adam ampacity (A) from track width (mm), copper thickness (mm), and ΔT (°C).
pub fn track_current_from_width_mm(
    width_mm: f64,
    thickness_mm: f64,
    delta_t_c: f64,
    internal: bool,
) -> Option<f64> {
    if width_mm <= 0.0 || thickness_mm <= 0.0 || delta_t_c <= 0.0 {
        return None;
    }
    let w_mils = width_mm / MIL_IN_MM;
    let th_mils = thickness_mm / MIL_IN_MM;
    let k = ba_coeffs(internal, th_mils);
    let denom = k.k * w_mils.powf(k.b) * th_mils.powf(k.c);
    let current = (delta_t_c / denom).powf(1.0 / k.a);
    current.is_finite().then_some(current)
}

#[derive(Clone, Copy, Debug)]
pub struct TrackWidthResult {
    pub ext_width_mm: f64,
    pub ext_area_mm2: f64,
    pub ext_resistance_ohm: f64,
    pub ext_vdrop_v: f64,
    pub ext_power_w: f64,
    pub int_width_mm: f64,
    pub int_area_mm2: f64,
    pub int_resistance_ohm: f64,
    pub int_vdrop_v: f64,
    pub int_power_w: f64,
}

pub fn solve_track_width(
    current_a: f64,
    delta_t_c: f64,
    length_mm: f64,
    ext_thickness_mm: f64,
    int_thickness_mm: f64,
) -> Option<TrackWidthResult> {
    if length_mm < 0.0 {
        return None;
    }
    let ext_w = track_width_mm_from_current(current_a, ext_thickness_mm, delta_t_c, false)?;
    let int_w = track_width_mm_from_current(current_a, int_thickness_mm, delta_t_c, true)?;
    let ext_area = ext_w * ext_thickness_mm;
    let int_area = int_w * int_thickness_mm;
    let len_m = length_mm * MM_IN_M;
    let ext_r = COPPER_RESISTIVITY * len_m / (ext_area * 1e-6);
    let int_r = COPPER_RESISTIVITY * len_m / (int_area * 1e-6);
    let ext_v = current_a * ext_r;
    let int_v = current_a * int_r;
    Some(TrackWidthResult {
        ext_width_mm: ext_w,
        ext_area_mm2: ext_area,
        ext_resistance_ohm: ext_r,
        ext_vdrop_v: ext_v,
        ext_power_w: current_a * ext_v,
        int_width_mm: int_w,
        int_area_mm2: int_area,
        int_resistance_ohm: int_r,
        int_vdrop_v: int_v,
        int_power_w: current_a * int_v,
    })
}

// ---- 2. Transmission Line (Microstrip, Stripline, CPW, CPWG, Coax & Twisted Pair)

const ZF0_OHM: f64 = 376.730_313_412; // free-space wave impedance mu_0 * c_0

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranslineKind {
    Microstrip,
    Stripline,
    CoupledMicrostrip,
    CoupledStripline,
    Cpw,
    Cpwg,
    Coax,
    TwistedPair,
    RectWaveguide,
}

impl TranslineKind {
    const ALL: [Self; 9] = [
        Self::Microstrip,
        Self::Stripline,
        Self::CoupledMicrostrip,
        Self::CoupledStripline,
        Self::Cpw,
        Self::Cpwg,
        Self::Coax,
        Self::TwistedPair,
        Self::RectWaveguide,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Microstrip => "Microstrip",
            Self::Stripline => "Stripline",
            Self::CoupledMicrostrip => "Diff MS",
            Self::CoupledStripline => "Diff SL",
            Self::Cpw => "CPW",
            Self::Cpwg => "CPWG",
            Self::Coax => "Coax",
            Self::TwistedPair => "Twisted Pair",
            Self::RectWaveguide => "Rect WG",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CoupledLineResult {
    pub z_diff_ohm: f64,
    pub z_comm_ohm: f64,
    pub z0_even_ohm: f64,
    pub z0_odd_ohm: f64,
    pub coupling_k: f64,
    pub er_eff_even: f64,
    pub er_eff_odd: f64,
    pub delay_even_ps_per_mm: f64,
    pub delay_odd_ps_per_mm: f64,
    pub width_for_target_zdiff_mm: Option<f64>,
}

/// Coupled microstrip (differential pair) static even/odd impedance and effective permittivity,
/// matching KiCad's `common/transline_calculations/coupled_microstrip.cpp` (Kirschning & Jansen,
/// open cover).
pub fn coupled_microstrip_z0(
    width_mm: f64,
    gap_mm: f64,
    height_mm: f64,
    thickness_mm: f64,
    er: f64,
) -> Option<(f64, f64, f64, f64)> {
    if width_mm <= 0.0 || gap_mm <= 0.0 || height_mm <= 0.0 || thickness_mm < 0.0 || er < 1.0 {
        return None;
    }
    let u = width_mm / height_mm;
    let g = gap_mm / height_mm;
    let t_h = thickness_mm / height_mm;

    let (delta_u_e, delta_u_o) = if t_h > 0.0 {
        let denom_u = 1.0 + (-100.0 * (u - 1.0 / (2.0 * PI))).exp();
        let arg = (2.0 + (4.0 * PI * u - 2.0) / denom_u) / t_h;
        if arg <= 0.0 {
            return None;
        }
        let delta_u = (1.25 * t_h / PI) * (1.0 + arg.ln());
        let delta_t = t_h / (g * er);
        let du_e = delta_u * (1.0 - 0.5 * (-0.69 * delta_u / delta_t).exp());
        (du_e, du_e + delta_t)
    } else {
        (0.0, 0.0)
    };
    let u_t_e = u + delta_u_e;
    let u_t_o = u + delta_u_o;
    if u_t_e <= 0.0 || u_t_o <= 0.0 {
        return None;
    }

    let (z0_single, er_eff_single) = microstrip_z0(width_mm, height_mm, 0.0, er)?;

    let v = u_t_e * (20.0 + g * g) / (10.0 + g * g) + g * (-g).exp();
    let v3 = v * v * v;
    let v4 = v3 * v;
    let a_e = 1.0
        + ((v4 + v * v / 2704.0) / (v4 + 0.432)).ln() / 49.0
        + (1.0 + v3 / 5929.741).ln() / 18.7;
    let b_e = 0.564 * ((er - 0.9) / (er + 3.0)).powf(0.053);
    let q_inf_e = (1.0 + 10.0 / v).powf(-a_e * b_e);
    let q_t_e = (2.0 * std::f64::consts::LN_2 / PI) * (t_h / u_t_e.sqrt());
    let er_eff_e = 0.5 * (er + 1.0) + 0.5 * (er - 1.0) * (q_inf_e - q_t_e);

    let b_odd = 0.747 * er / (0.15 + er);
    let c_odd = b_odd - (b_odd - 0.207) * (-0.414 * u_t_o).exp();
    let d_odd = 0.593 + 0.694 * (-0.562 * u_t_o).exp();
    let q_inf_o = (-c_odd * g.powf(d_odd)).exp();
    let q_t_o = (2.0 * std::f64::consts::LN_2 / PI) * (t_h / u_t_o.sqrt());
    let q_o = q_inf_o - q_t_o;
    let a_o = 0.7287 * (er_eff_single - 0.5 * (er + 1.0)) * (1.0 - (-0.179 * u_t_o).exp());
    let er_eff_o = (0.5 * (er + 1.0) + a_o - er_eff_single) * q_o + er_eff_single;

    if er_eff_e <= 0.0 || er_eff_o <= 0.0 {
        return None;
    }

    let log_ratio_10 = |x: f64, scale: f64| -> f64 {
        let r = x / scale;
        if r > 1e6 {
            10.0 * scale.ln()
        } else {
            10.0 * x.ln() - (1.0 + r.powi(10)).ln()
        }
    };

    let q1 = 0.8695 * u_t_e.powf(0.194);
    let q2 = 1.0 + 0.7519 * g + 0.189 * g.powf(2.31);
    let q3 = 0.1975 + (16.6 + (8.4 / g).powi(6)).powf(-0.387) + log_ratio_10(g, 3.4) / 241.0;
    let q4 = 2.0 * q1 / (q2 * ((-g).exp() * u_t_e.powf(q3) + (2.0 - (-g).exp()) * u_t_e.powf(-q3)));
    let den_e = 1.0 - er_eff_single.sqrt() * q4 * z0_single / ZF0_OHM;
    if den_e <= 0.0 {
        return None;
    }
    let z0_e = z0_single * (er_eff_single / er_eff_e).sqrt() / den_e;

    let q5 = 1.794 + 1.14 * (1.0 + 0.638 / (g + 0.517 * g.powf(2.43))).ln();
    let q6 = 0.2305 + log_ratio_10(g, 5.8) / 281.3 + (1.0 + 0.598 * g.powf(1.154)).ln() / 5.1;
    let q7 = (10.0 + 190.0 * g * g) / (1.0 + 82.3 * g * g * g);
    let q8 = (-6.5 - 0.95 * g.ln() - (g / 0.15).powi(5)).exp();
    let q9 = q7.ln() * (q8 + 1.0 / 16.5);
    let q10 = (q2 * q4 - q5 * (u_t_o.ln() * q6 * u_t_o.powf(-q9)).exp()) / q2;
    let den_o = 1.0 - er_eff_single.sqrt() * q10 * z0_single / ZF0_OHM;
    if den_o <= 0.0 {
        return None;
    }
    let z0_o = z0_single * (er_eff_single / er_eff_o).sqrt() / den_o;

    (z0_e.is_finite() && z0_o.is_finite() && z0_e > 0.0 && z0_o > 0.0 && z0_e >= z0_o)
        .then_some((z0_e, z0_o, er_eff_e, er_eff_o))
}

/// Centered finite-thickness symmetric stripline impedance, matching KiCad's
/// `common/transline_calculations/stripline.cpp` (`STRIPLINE::lineImpedance`, Cohn 1954).
fn symmetric_stripline_z0(width_mm: f64, total_height_mm: f64, thickness_mm: f64, er: f64) -> Option<f64> {
    if width_mm <= 0.0 || total_height_mm <= thickness_mm || thickness_mm <= 0.0 || er < 1.0 {
        return None;
    }
    let hmt = total_height_mm - thickness_mm;
    let z0 = if width_mm / hmt >= 0.35 {
        let zl = width_mm
            + (2.0 * total_height_mm * ((2.0 * total_height_mm - thickness_mm) / hmt).ln()
                - thickness_mm * (total_height_mm * total_height_mm / (hmt * hmt) - 1.0).ln())
                / PI;
        ZF0_OHM * hmt / er.sqrt() / 4.0 / zl
    } else {
        let ratio = thickness_mm / width_mm;
        let tdw = if ratio > 1.0 { width_mm / thickness_mm } else { ratio };
        let mut de = 1.0 + (tdw / PI) * (1.0 + (4.0 * PI / tdw).ln()) + 0.236 * tdw.powf(1.65);
        de *= if ratio > 1.0 { 0.5 * thickness_mm } else { 0.5 * width_mm };
        (ZF0_OHM / (2.0 * PI * er.sqrt())) * (4.0 * total_height_mm / PI / de).ln()
    };
    (z0.is_finite() && z0 > 0.0).then_some(z0)
}

/// Centered coupled stripline (differential pair) even/odd impedance (Cohn 1954/1955 with
/// KiCad 17.4's dielectric `eta = ZF0 / sqrt(er)` scaling for `S/T < 5`).
///
/// Uses textbook elliptic-integral modulus `K(k)` (`b = sqrt(1 - k²)`) and centered
/// `symmetric_stripline_z0(H)`, rather than KiCad's Qucs-derived `b = sqrt(1 - arg)`
/// convention and `H ± T` harmonic mean.
pub fn coupled_stripline_z0(
    width_mm: f64,
    gap_mm: f64,
    total_height_mm: f64,
    thickness_mm: f64,
    er: f64,
) -> Option<(f64, f64, f64, f64)> {
    if width_mm <= 0.0 || gap_mm <= 0.0 || total_height_mm <= thickness_mm || thickness_mm < 0.0 || er < 1.0 {
        return None;
    }
    let th_w = (PI * width_mm / (2.0 * total_height_mm)).tanh();
    let th_ws = (PI * (width_mm + gap_mm) / (2.0 * total_height_mm)).tanh();
    let k_e = th_w * th_ws;
    let k_o = th_w / th_ws;
    if !(k_e > 0.0 && k_e < 1.0 && k_o > 0.0 && k_o < 1.0) {
        return None;
    }
    let scale = ZF0_OHM / (4.0 * er.sqrt());
    let z0_e_0 = scale * (elliptic_k((1.0 - k_e * k_e).sqrt()) / elliptic_k(k_e));
    let z0_o_0 = scale * (elliptic_k((1.0 - k_o * k_o).sqrt()) / elliptic_k(k_o));
    if !z0_e_0.is_finite() || !z0_o_0.is_finite() || z0_e_0 <= 0.0 || z0_o_0 <= 0.0 {
        return None;
    }

    let (z0_e, z0_o) = if thickness_mm == 0.0 {
        (z0_e_0, z0_o_0)
    } else {
        let z0_single_t = symmetric_stripline_z0(width_mm, total_height_mm, thickness_mm, er)?;
        let k_s = 1.0 / (PI * width_mm / (2.0 * total_height_mm)).cosh();
        let k_sp = th_w;
        if !(k_s > 0.0 && k_s < 1.0 && k_sp > 0.0 && k_sp < 1.0) {
            return None;
        }
        let z0_single_0 = scale * (elliptic_k(k_s) / elliptic_k(k_sp));
        let m = 1.0 / (1.0 - thickness_mm / total_height_mm);
        let cf_t_over_e0 = (er / PI) * (2.0 * m * (m + 1.0).ln() - (m - 1.0) * (m * m - 1.0).ln());
        let cf_0_over_e0 = (er / PI) * 2.0 * std::f64::consts::LN_2;
        let ratio = cf_t_over_e0 / cf_0_over_e0;
        let eta = ZF0_OHM / er.sqrt();
        let inv_ze = (1.0 / z0_single_t) - ratio * ((1.0 / z0_single_0) - (1.0 / z0_e_0));
        let inv_zo = if gap_mm / thickness_mm >= 5.0 {
            (1.0 / z0_single_t) + ratio * ((1.0 / z0_o_0) - (1.0 / z0_single_0))
        } else {
            (1.0 / z0_o_0)
                + ((1.0 / z0_single_t) - (1.0 / z0_single_0))
                + (2.0 / eta) * (thickness_mm / gap_mm - (cf_t_over_e0 - cf_0_over_e0) / er)
        };
        if inv_ze <= 0.0 || inv_zo <= 0.0 {
            return None;
        }
        (1.0 / inv_ze, 1.0 / inv_zo)
    };

    (z0_e.is_finite() && z0_o.is_finite() && z0_e > 0.0 && z0_o > 0.0 && z0_e >= z0_o)
        .then_some((z0_e, z0_o, er, er))
}

pub fn solve_coupled_width(
    stripline: bool,
    target_zdiff: f64,
    gap_mm: f64,
    height_mm: f64,
    thickness_mm: f64,
    er: f64,
) -> Option<f64> {
    if target_zdiff <= 2.0 || gap_mm <= 0.0 || height_mm <= 0.0 || er < 1.0 {
        return None;
    }
    let eval = |w: f64| {
        if stripline {
            coupled_stripline_z0(w, gap_mm, height_mm, thickness_mm, er).map(|(_, zo, _, _)| 2.0 * zo)
        } else {
            coupled_microstrip_z0(w, gap_mm, height_mm, thickness_mm, er).map(|(_, zo, _, _)| 2.0 * zo)
        }
    };
    let mut lo = 0.005;
    let mut hi = (height_mm + gap_mm) * 50.0;
    let z_lo = eval(lo)?;
    let z_hi = eval(hi).unwrap_or(0.0);
    if target_zdiff > z_lo || target_zdiff < z_hi {
        return None;
    }
    for _ in 0..64 {
        let mid = 0.5 * (lo + hi);
        match eval(mid) {
            Some(z) if z > target_zdiff => lo = mid,
            _ => hi = mid,
        }
    }
    let w = 0.5 * (lo + hi);
    let z = eval(w)?;
    ((z - target_zdiff).abs() / target_zdiff <= 1e-3).then_some(w)
}

pub fn solve_coupled_line(
    stripline: bool,
    width_mm: f64,
    gap_mm: f64,
    height_mm: f64,
    thickness_mm: f64,
    er: f64,
    target_zdiff: f64,
) -> Option<CoupledLineResult> {
    let (z0_e, z0_o, er_e, er_o) = if stripline {
        coupled_stripline_z0(width_mm, gap_mm, height_mm, thickness_mm, er)?
    } else {
        coupled_microstrip_z0(width_mm, gap_mm, height_mm, thickness_mm, er)?
    };
    let width_for_target_zdiff_mm =
        solve_coupled_width(stripline, target_zdiff, gap_mm, height_mm, thickness_mm, er);
    Some(CoupledLineResult {
        z_diff_ohm: 2.0 * z0_o,
        z_comm_ohm: 0.5 * z0_e,
        z0_even_ohm: z0_e,
        z0_odd_ohm: z0_o,
        coupling_k: (z0_e - z0_o) / (z0_e + z0_o),
        er_eff_even: er_e,
        er_eff_odd: er_o,
        delay_even_ps_per_mm: er_e.sqrt() / SPEED_OF_LIGHT_MM_PER_PS,
        delay_odd_ps_per_mm: er_o.sqrt() / SPEED_OF_LIGHT_MM_PER_PS,
        width_for_target_zdiff_mm,
    })
}

/// Complete elliptic integral of the first kind K(k) via arithmetic-geometric mean.
fn elliptic_k(k: f64) -> f64 {
    let mut a = 1.0_f64;
    let mut b = (1.0 - k * k).max(0.0).sqrt();
    if b == 0.0 {
        return f64::INFINITY;
    }
    for _ in 0..32 {
        let next_a = 0.5 * (a + b);
        let next_b = (a * b).sqrt();
        if (next_a - next_b).abs() <= 1e-15 * next_a {
            a = next_a;
            break;
        }
        a = next_a;
        b = next_b;
    }
    PI / (2.0 * a)
}

/// Coplanar waveguide (air-backed `CPW` or ground-backed `CPWG`) characteristic impedance and
/// effective permittivity (Ghione & Naldi 1983/1984 conformal mapping + Gupta finite-thickness
/// correction, using textbook elliptic-integral modulus `K(k)` with `b = sqrt(1 - k²)` rather
/// than KiCad's Qucs-derived `b = sqrt(1 - arg)`).
pub fn coplanar_z0(
    width_mm: f64,
    gap_mm: f64,
    height_mm: f64,
    thickness_mm: f64,
    er: f64,
    back_metal: bool,
) -> Option<(f64, f64)> {
    if width_mm <= 0.0 || gap_mm <= 0.0 || height_mm <= 0.0 || thickness_mm < 0.0 || er < 1.0 {
        return None;
    }
    let k1 = width_mm / (width_mm + 2.0 * gap_mm);
    let q1 = elliptic_k(k1) / elliptic_k((1.0 - k1 * k1).sqrt());

    let mut q3 = 0.0;
    let mut er0;
    let mut zl_factor;
    if back_metal {
        let k3 = (0.25 * PI * width_mm / height_mm).tanh()
            / (0.25 * PI * (width_mm + 2.0 * gap_mm) / height_mm).tanh();
        q3 = elliptic_k(k3) / elliptic_k((1.0 - k3 * k3).sqrt());
        let qz = 1.0 / (q1 + q3);
        er0 = 1.0 + q3 * qz * (er - 1.0);
        zl_factor = (ZF0_OHM / 2.0) * qz;
    } else {
        let arg_den = 0.25 * PI * (width_mm + 2.0 * gap_mm) / height_mm;
        let k2 = if arg_den > 300.0 {
            (-0.5 * PI * gap_mm / height_mm).exp()
        } else {
            (0.25 * PI * width_mm / height_mm).sinh() / arg_den.sinh()
        };
        let q2 = elliptic_k(k2) / elliptic_k((1.0 - k2 * k2).sqrt());
        er0 = 1.0 + 0.5 * (er - 1.0) * q2 / q1;
        zl_factor = ZF0_OHM / 4.0 / q1;
    }

    if thickness_mm > 0.0 {
        let d = (thickness_mm * 1.25 / PI) * (1.0 + (4.0 * PI * width_mm / thickness_mm).ln());
        let se = gap_mm - d;
        let we = width_mm + d;
        if se <= 0.0 || we <= 0.0 {
            return None;
        }
        let ke = we / (we + 2.0 * se);
        let qe = elliptic_k(ke) / elliptic_k((1.0 - ke * ke).sqrt());
        if back_metal {
            let qz = 1.0 / (qe + q3);
            er0 = 1.0 + q3 * qz * (er - 1.0);
            zl_factor = (ZF0_OHM / 2.0) * qz;
        } else {
            zl_factor = ZF0_OHM / 4.0 / qe;
        }
        er0 -= (0.7 * (er0 - 1.0) * thickness_mm / gap_mm) / (q1 + 0.7 * thickness_mm / gap_mm);
    }

    if er0 <= 0.0 {
        return None;
    }
    let z0 = zl_factor / er0.sqrt();
    (z0.is_finite() && er0.is_finite()).then_some((z0, er0))
}

pub fn solve_coplanar_width(
    target_z0: f64,
    gap_mm: f64,
    height_mm: f64,
    thickness_mm: f64,
    er: f64,
    back_metal: bool,
) -> Option<f64> {
    if target_z0 <= 1.0 || gap_mm <= 0.0 || height_mm <= 0.0 || er < 1.0 {
        return None;
    }
    let eval = |w: f64| coplanar_z0(w, gap_mm, height_mm, thickness_mm, er, back_metal).map(|(z, _)| z);
    let mut lo = 0.005;
    let mut hi = (height_mm + gap_mm) * 50.0;
    let z_lo = eval(lo)?;
    let z_hi = eval(hi).unwrap_or(0.0);
    if target_z0 > z_lo || target_z0 < z_hi {
        return None;
    }
    for _ in 0..64 {
        let mid = 0.5 * (lo + hi);
        match eval(mid) {
            Some(z) if z > target_z0 => lo = mid,
            _ => hi = mid,
        }
    }
    let w = 0.5 * (lo + hi);
    let z = eval(w)?;
    ((z - target_z0).abs() / target_z0 <= 1e-3).then_some(w)
}

#[derive(Clone, Copy, Debug)]
pub struct CoaxResult {
    pub z0_ohm: f64,
    pub er_eff: f64,
    pub delay_ps_per_mm: f64,
    pub te11_cutoff_ghz: f64,
    pub dout_for_target_z0_mm: Option<f64>,
}

/// Coaxial cable transmission line solver, matching KiCad's `common/transline_calculations/coax.cpp`
/// (Pozar eq. 2.32 TEM Z0 and TE11 dominant higher-order mode cutoff).
pub fn solve_coax(din_mm: f64, dout_mm: f64, er: f64, target_z0: f64) -> Option<CoaxResult> {
    if din_mm <= 0.0 || dout_mm <= din_mm || er < 1.0 {
        return None;
    }
    let sqrt_er = er.sqrt();
    let z0_ohm = (ZF0_OHM / (2.0 * PI * sqrt_er)) * (dout_mm / din_mm).ln();
    let delay_ps_per_mm = sqrt_er / SPEED_OF_LIGHT_MM_PER_PS;
    let te11_cutoff_ghz = (2.0 * SPEED_OF_LIGHT_MM_PER_PS * 1e3) / (PI * sqrt_er * (din_mm + dout_mm));
    let dout_for_target_z0_mm = (target_z0 > 0.0)
        .then(|| din_mm * (2.0 * PI * target_z0 * sqrt_er / ZF0_OHM).exp())
        .filter(|v| v.is_finite() && *v > din_mm);
    (z0_ohm.is_finite() && te11_cutoff_ghz.is_finite()).then_some(CoaxResult {
        z0_ohm,
        er_eff: er,
        delay_ps_per_mm,
        te11_cutoff_ghz,
        dout_for_target_z0_mm,
    })
}

#[derive(Clone, Copy, Debug)]
pub struct TwistedPairResult {
    pub z0_ohm: f64,
    pub er_eff: f64,
    pub delay_ps_per_mm: f64,
    pub din_for_target_z0_mm: Option<f64>,
}

/// Twisted pair transmission line solver, matching KiCad's `common/transline_calculations/twistedpair.cpp`
/// (P. Lefferson, IEEE PHP-7(4), Dec. 1971).
pub fn solve_twisted_pair(
    din_mm: f64,
    dout_mm: f64,
    twists_per_mm: f64,
    er_insul: f64,
    er_env: f64,
    target_z0: f64,
) -> Option<TwistedPairResult> {
    if din_mm <= 0.0 || dout_mm <= din_mm || twists_per_mm < 0.0 || er_insul < 1.0 || er_env < 1.0 {
        return None;
    }
    let theta_deg = (twists_per_mm * PI * dout_mm).atan().to_degrees();
    let beta = 0.25 + 0.0007 * theta_deg * theta_deg;
    let er_eff = er_env + beta * (er_insul - er_env);
    if er_eff <= 0.0 {
        return None;
    }
    let sqrt_eff = er_eff.sqrt();
    let z0_ohm = (ZF0_OHM / (PI * sqrt_eff)) * (dout_mm / din_mm).acosh();
    let delay_ps_per_mm = sqrt_eff / SPEED_OF_LIGHT_MM_PER_PS;
    let din_for_target_z0_mm = (target_z0 > 0.0)
        .then(|| dout_mm / (PI * target_z0 * sqrt_eff / ZF0_OHM).cosh())
        .filter(|&v| v.is_finite() && v > 0.0 && v < dout_mm);
    (z0_ohm.is_finite() && er_eff.is_finite()).then_some(TwistedPairResult {
        z0_ohm,
        er_eff,
        delay_ps_per_mm,
        din_for_target_z0_mm,
    })
}

#[derive(Clone, Copy, Debug)]
pub struct TranslineResult {
    pub z0_ohm: f64,
    pub er_eff: f64,
    pub delay_ps_per_mm: f64,
    pub width_for_target_z0_mm: Option<f64>,
}

fn delta_u_thickness(u: f64, t_h: f64, er: f64) -> f64 {
    if t_h <= 0.0 {
        return 0.0;
    }
    let th = (6.517 * u).sqrt().tanh();
    let du1 = (t_h / PI) * (1.0 + (4.0 * std::f64::consts::E) * th * th / t_h).ln();
    0.5 * du1 * (1.0 + 1.0 / (er - 1.0).max(0.0).sqrt().cosh())
}

fn z0_homogeneous(u: f64) -> f64 {
    const ZF0: f64 = 376.730_313_412;
    let fu = 6.0 + (2.0 * PI - 6.0) * (-(30.666 / u).powf(0.7528)).exp();
    (ZF0 / (2.0 * PI)) * (fu / u + (1.0 + (2.0 / u).powi(2)).sqrt()).ln()
}

/// Hammerstad-Jensen quasistatic microstrip characteristic impedance and effective permittivity,
/// matching KiCad's `common/transline_calculations/microstrip.cpp` (open cover).
pub fn microstrip_z0(width_mm: f64, height_mm: f64, thickness_mm: f64, er: f64) -> Option<(f64, f64)> {
    if width_mm <= 0.0 || height_mm <= 0.0 || thickness_mm < 0.0 || er < 1.0 {
        return None;
    }
    let u0 = width_mm / height_mm;
    let t_h = thickness_mm / height_mm;

    let du1 = delta_u_thickness(u0, t_h, 1.0);
    let z0_h_1 = z0_homogeneous(u0 + du1);

    let dur = delta_u_thickness(u0, t_h, er);
    let u = u0 + dur;
    let z0_h_r = z0_homogeneous(u);

    let u4 = u.powi(4);
    let a = 1.0
        + (1.0 / 49.0) * ((u4 + (u / 52.0).powi(2)) / (u4 + 0.432)).ln()
        + (1.0 / 18.7) * (1.0 + (u / 18.1).powi(3)).ln();
    let b = 0.564 * ((er - 0.9) / (er + 3.0)).powf(0.053);
    let q_inf = (1.0 + 10.0 / u).powf(-a * b);
    let q_t = (2.0 * std::f64::consts::LN_2 / PI) * (t_h / u.sqrt());
    let q = q_inf - q_t;

    let er_eff_t = 0.5 * (er + 1.0) + 0.5 * q * (er - 1.0);
    if er_eff_t <= 0.0 {
        return None;
    }
    let er_eff = er_eff_t * (z0_h_1 / z0_h_r).powi(2);
    let z0 = z0_h_r / er_eff_t.sqrt();
    (z0.is_finite() && er_eff.is_finite()).then_some((z0, er_eff))
}

/// Centered stripline characteristic impedance (IPC-2141A / Cohn approximation).
pub fn stripline_z0(width_mm: f64, total_height_mm: f64, thickness_mm: f64, er: f64) -> Option<(f64, f64)> {
    if width_mm <= 0.0 || total_height_mm <= thickness_mm || thickness_mm < 0.0 || er < 1.0 {
        return None;
    }
    let we = width_mm;
    let arg = (4.0 * total_height_mm) / (PI * (0.67 * we + 0.8 * thickness_mm));
    if arg <= 1.0 {
        return None;
    }
    let z0 = (60.0 / er.sqrt()) * arg.ln();
    z0.is_finite().then_some((z0, er))
}

/// Solves for trace width (mm) that achieves `target_z0` via monotonic bisection.
pub fn solve_transline_width(
    kind: TranslineKind,
    target_z0: f64,
    height_mm: f64,
    thickness_mm: f64,
    er: f64,
) -> Option<f64> {
    if target_z0 <= 1.0 || height_mm <= 0.0 || er < 1.0 {
        return None;
    }
    let eval = |w: f64| match kind {
        TranslineKind::Microstrip => microstrip_z0(w, height_mm, thickness_mm, er).map(|(z, _)| z),
        TranslineKind::Stripline => stripline_z0(w, height_mm, thickness_mm, er).map(|(z, _)| z),
        _ => None,
    };
    let mut lo = 0.005;
    let mut hi = height_mm * 50.0;
    let z_lo = eval(lo)?;
    let z_hi = eval(hi).unwrap_or(0.0);
    if target_z0 > z_lo || target_z0 < z_hi {
        return None;
    }
    for _ in 0..64 {
        let mid = 0.5 * (lo + hi);
        match eval(mid) {
            Some(z) if z > target_z0 => lo = mid,
            Some(_) => hi = mid,
            None => hi = mid,
        }
    }
    let w = 0.5 * (lo + hi);
    let z = eval(w)?;
    ((z - target_z0).abs() / target_z0 <= 1e-3).then_some(w)
}

pub fn solve_transline(
    kind: TranslineKind,
    width_mm: f64,
    height_mm: f64,
    thickness_mm: f64,
    er: f64,
    target_z0: f64,
) -> Option<TranslineResult> {
    let (z0, er_eff) = match kind {
        TranslineKind::Microstrip => microstrip_z0(width_mm, height_mm, thickness_mm, er)?,
        TranslineKind::Stripline => stripline_z0(width_mm, height_mm, thickness_mm, er)?,
        _ => return None,
    };
    let delay_ps_per_mm = er_eff.sqrt() / SPEED_OF_LIGHT_MM_PER_PS;
    let width_for_target_z0_mm = solve_transline_width(kind, target_z0, height_mm, thickness_mm, er);
    Some(TranslineResult {
        z0_ohm: z0,
        er_eff,
        delay_ps_per_mm,
        width_for_target_z0_mm,
    })
}

#[derive(Clone, Debug)]
pub struct RectWaveguideResult {
    pub fc10_ghz: f64,
    pub propagating: bool,
    pub at_cutoff: bool,
    pub z0_ohm: Option<f64>,
    pub lambda_g_mm: Option<f64>,
    pub er_eff: f64,
    pub alpha_cutoff_db_per_mm: Option<f64>,
    pub te_modes: String,
    pub tm_modes: String,
    pub width_a_for_target_z0_mm: Option<f64>,
}

/// Rectangular waveguide solver, matching KiCad's `common/transline_calculations/rectwaveguide.cpp`
/// (Pozar §3.3, eq. 3.84). `a_mm` is the broad wall, `b_mm` the narrow wall, `freq_ghz` the
/// operating frequency in GHz, and `er` the filling dielectric permittivity.
pub fn solve_rect_waveguide(
    a_mm: f64,
    b_mm: f64,
    freq_ghz: f64,
    er: f64,
    target_z0: f64,
) -> Option<RectWaveguideResult> {
    if a_mm <= 0.0 || b_mm <= 0.0 || freq_ghz <= 0.0 || er < 1.0 {
        return None;
    }
    const C_MM_GHZ: f64 = SPEED_OF_LIGHT_MM_PER_PS * 1e3; // 299.792458 mm * GHz
    const LOG2DB: f64 = 8.685_889_638_065_035; // 20 / ln(10)
    let sqrt_er = er.sqrt();
    let fc = |m: i32, n: i32| -> f64 {
        let kc_over_pi = ((m as f64 / a_mm).powi(2) + (n as f64 / b_mm).powi(2)).sqrt();
        0.5 * C_MM_GHZ * kc_over_pi / sqrt_er
    };
    let fc10_ghz = fc(1, 0);
    let is_at_cutoff = |f_c: f64| (freq_ghz - f_c).abs() <= 1e-9 * f_c;

    let mut te = Vec::new();
    let mut tm = Vec::new();
    for m in 0..=6 {
        for n in 0..=6 {
            if m == 0 && n == 0 {
                continue;
            }
            let f_c = fc(m, n);
            if freq_ghz > f_c || is_at_cutoff(f_c) {
                te.push(format!("H({m},{n})"));
                if m >= 1 && n >= 1 {
                    tm.push(format!("E({m},{n})"));
                }
            }
        }
    }
    let te_modes = if te.is_empty() { "none".into() } else { te.join(" ") };
    let tm_modes = if tm.is_empty() { "none".into() } else { tm.join(" ") };

    let (propagating, at_cutoff, z0_ohm, lambda_g_mm, er_eff, alpha_cutoff_db_per_mm) =
        if is_at_cutoff(fc10_ghz) {
            (false, true, None, None, 0.0, None)
        } else if freq_ghz > fc10_ghz {
            let ratio_sq = (fc10_ghz / freq_ghz).powi(2);
            let root = (1.0 - ratio_sq).sqrt();
            let z0 = ZF0_OHM / sqrt_er / root;
            let lambda_g = (C_MM_GHZ / (freq_ghz * sqrt_er)) / root;
            (true, false, Some(z0), Some(lambda_g), 1.0 - ratio_sq, None)
        } else {
            let k_sq = (2.0 * PI * freq_ghz * sqrt_er / C_MM_GHZ).powi(2);
            let kc_sq = (PI / a_mm).powi(2);
            let alpha = LOG2DB * (kc_sq - k_sq).max(0.0).sqrt();
            (false, false, None, None, 0.0, Some(alpha))
        };

    // Closed-form broad wall `a` synthesis for TE10 target Z0 (requires target_z0 > ZF0 / sqrt(er)).
    let eta = ZF0_OHM / sqrt_er;
    let width_a_for_target_z0_mm = (target_z0 > eta)
        .then(|| {
            let fc_req = freq_ghz * (1.0 - (eta / target_z0).powi(2)).sqrt();
            C_MM_GHZ / (2.0 * fc_req * sqrt_er)
        })
        .filter(|v| v.is_finite() && *v > 0.0);

    Some(RectWaveguideResult {
        fc10_ghz,
        propagating,
        at_cutoff,
        z0_ohm,
        lambda_g_mm,
        er_eff,
        alpha_cutoff_db_per_mm,
        te_modes,
        tm_modes,
        width_a_for_target_z0_mm,
    })
}

// ---- 3. Via Size (matching KiCad `panel_via_size.cpp`)

#[derive(Clone, Copy, Debug)]
pub struct ViaSizeResult {
    pub resistance_ohm: f64,
    pub voltage_drop_v: f64,
    pub power_loss_w: f64,
    pub ampacity_a: f64,
    pub thermal_resistance_c_per_w: f64,
    pub capacitance_pf: Option<f64>,
    pub rise_time_deg_ps: Option<f64>,
    pub inductance_nh: f64,
    pub reactance_ohm: f64,
}

#[allow(clippy::too_many_arguments)]
pub fn solve_via_size(
    hole_dia_mm: f64,
    plating_mm: f64,
    length_mm: f64,
    pad_dia_mm: f64,
    clearance_dia_mm: f64,
    z0_ohm: f64,
    current_a: f64,
    er: f64,
    delta_t_c: f64,
    rise_time_ns: f64,
) -> Option<ViaSizeResult> {
    if hole_dia_mm <= 0.0
        || plating_mm <= 0.0
        || length_mm <= 0.0
        || pad_dia_mm <= 0.0
        || er < 1.0
        || delta_t_c <= 0.0
        || rise_time_ns <= 0.0
    {
        return None;
    }
    let hole_m = hole_dia_mm * MM_IN_M;
    let plate_m = plating_mm * MM_IN_M;
    let len_m = length_mm * MM_IN_M;
    let pad_m = pad_dia_mm * MM_IN_M;
    let clear_m = clearance_dia_mm * MM_IN_M;

    let area_m2 = PI * (hole_m + plate_m) * plate_m;
    let resistance_ohm = COPPER_RESISTIVITY * len_m / area_m2;
    let thermal_resistance_c_per_w = COPPER_THERMAL_RESISTIVITY * len_m / area_m2;
    let voltage_drop_v = current_a * resistance_ohm;
    let power_loss_w = current_a * voltage_drop_v;

    let mil_m = MIL_IN_MM * MM_IN_M;
    let area_mil2 = area_m2 / (mil_m * mil_m);
    let ampacity_a = 0.048 * delta_t_c.powf(0.44) * area_mil2.powf(0.725);

    let (capacitance_pf, rise_time_deg_ps) = if clear_m > pad_m {
        // Equation 7.6 in [7]: 55.51 pF/m * er * len_m * pad_m / (clear_m - pad_m) -> pF.
        let c_pf = 55.51 * er * len_m * pad_m / (clear_m - pad_m);
        // Equation 7.8 in [7]: 2.2 * C(pF) * Z0(Ohm) / 2 -> ps.
        let deg_ps = 2.2 * c_pf * z0_ohm * 0.5;
        (Some(c_pf), Some(deg_ps))
    } else {
        (None, None)
    };

    // Equation 7.9: 200 * len_m * (ln(4 * len_m / hole_m) + 1) in nH (200 nH/m * m = nH).
    let inductance_nh = 200.0 * len_m * ((4.0 * len_m / hole_m).ln() + 1.0);
    // Equation 7.11: PI * L / Tr (nH / ns = Ohm).
    let reactance_ohm = PI * inductance_nh / rise_time_ns;

    Some(ViaSizeResult {
        resistance_ohm,
        voltage_drop_v,
        power_loss_w,
        ampacity_a,
        thermal_resistance_c_per_w,
        capacitance_pf,
        rise_time_deg_ps,
        inductance_nh,
        reactance_ohm,
    })
}

// ---- 4. Electrical Spacing (IPC-2221C Dec 2023, exact KiCad table)

pub const IPC2221_LABELS: [&str; 8] = [
    "B1 — Internal conductors",
    "B2 — External uncoated (<= 3050 m)",
    "B3 — External uncoated (> 3050 m / vacuum)",
    "B4 — External permanent polymer coating",
    "B5 — External conformal coating",
    "A6 — Component leads, conformal coated",
    "A7 — Component leads, uncoated (<= 3050 m)",
    "A8 — Component leads, uncoated (> 3050 m)",
];

const IPC2221_TABLE_MM: [[f64; 8]; 10] = [
    [0.05, 0.1, 0.1, 0.075, 0.075, 0.13, 0.13, 0.13],     // 0..=15 V
    [0.05, 0.1, 0.1, 0.075, 0.075, 0.13, 0.25, 0.25],     // 16..=30 V
    [0.1, 0.64, 0.64, 0.3, 0.13, 0.13, 0.4, 0.8],         // 31..=50 V
    [0.1, 0.64, 1.5, 0.3, 0.13, 0.13, 0.5, 1.0],          // 51..=100 V
    [0.2, 0.64, 3.2, 0.8, 0.4, 0.4, 0.8, 1.6],            // 101..=150 V
    [0.2, 1.25, 3.2, 0.8, 0.4, 0.4, 0.8, 1.6],            // 151..=170 V
    [0.2, 1.25, 6.4, 0.8, 0.4, 0.4, 0.8, 1.6],            // 171..=250 V
    [0.2, 1.25, 12.5, 0.8, 0.4, 0.4, 0.8, 1.6],           // 251..=300 V
    [0.25, 2.5, 12.5, 1.6, 0.8, 0.8, 1.5, 3.0],           // 301..=500 V
    [0.0025, 0.005, 0.025, 0.00305, 0.00305, 0.00305, 0.00305, 0.0061], // > 500 V slope (mm/V)
];

/// Returns IPC-2221C minimum clearance (mm) across `[B1, B2, B3, B4, B5, A6, A7, A8]`.
pub fn ipc2221_spacing_mm(voltage_v: f64) -> [f64; 8] {
    let v = voltage_v.abs();
    if v <= 15.0 {
        IPC2221_TABLE_MM[0]
    } else if v <= 30.0 {
        IPC2221_TABLE_MM[1]
    } else if v <= 50.0 {
        IPC2221_TABLE_MM[2]
    } else if v <= 100.0 {
        IPC2221_TABLE_MM[3]
    } else if v <= 150.0 {
        IPC2221_TABLE_MM[4]
    } else if v <= 170.0 {
        IPC2221_TABLE_MM[5]
    } else if v <= 250.0 {
        IPC2221_TABLE_MM[6]
    } else if v <= 300.0 {
        IPC2221_TABLE_MM[7]
    } else if v <= 500.0 {
        IPC2221_TABLE_MM[8]
    } else {
        let extra = v - 500.0;
        let mut out = IPC2221_TABLE_MM[8];
        for i in 0..8 {
            out[i] += extra * IPC2221_TABLE_MM[9][i];
        }
        out
    }
}

// ---- 5. E-Series Regulator Divider & RF Attenuators

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ESeries {
    E12,
    E24,
    E96,
}

const E12_BASE: &[f64] = &[1.0, 1.2, 1.5, 1.8, 2.2, 2.7, 3.3, 3.9, 4.7, 5.6, 6.8, 8.2];
const E24_BASE: &[f64] = &[
    1.0, 1.1, 1.2, 1.3, 1.5, 1.6, 1.8, 2.0, 2.2, 2.4, 2.7, 3.0,
    3.3, 3.6, 3.9, 4.3, 4.7, 5.1, 5.6, 6.2, 6.8, 7.5, 8.2, 9.1,
];

fn eseries_decades(series: ESeries) -> Vec<f64> {
    let base: Vec<f64> = match series {
        ESeries::E12 => E12_BASE.to_vec(),
        ESeries::E24 => E24_BASE.to_vec(),
        ESeries::E96 => (0..96)
            .map(|i| (10.0f64.powf(i as f64 / 96.0) * 100.0).round() / 100.0)
            .collect(),
    };
    let mut vals = Vec::with_capacity(base.len() * 4);
    for exp in [1_000.0, 10_000.0, 100_000.0] {
        for &b in &base {
            vals.push(b * exp);
        }
    }
    vals
}

#[derive(Clone, Copy, Debug)]
pub struct RegulatorResult {
    pub r1_ohm: f64,
    pub r2_ohm: f64,
    pub vout_actual_v: f64,
    pub error_pct: f64,
}

/// Finds the closest standard E-series `(R1, R2)` pair for $V_{\text{out}} = V_{\text{ref}} (1 + R_1 / R_2)$.
pub fn solve_regulator_divider(
    vref_v: f64,
    vout_target_v: f64,
    series: ESeries,
) -> Option<RegulatorResult> {
    if vref_v <= 0.0 || vout_target_v <= vref_v {
        return None;
    }
    let vals = eseries_decades(series);
    let mut best: Option<RegulatorResult> = None;
    for &r2 in &vals {
        let r1_ideal = r2 * (vout_target_v / vref_v - 1.0);
        // Binary search closest R1 in sorted `vals`.
        let idx = vals.partition_point(|&v| v < r1_ideal);
        for cand_idx in [idx.saturating_sub(1), idx.min(vals.len() - 1)] {
            let r1 = vals[cand_idx];
            let vout = vref_v * (1.0 + r1 / r2);
            let err = ((vout - vout_target_v) / vout_target_v) * 100.0;
            if best.is_none_or(|b| err.abs() < b.error_pct.abs()) {
                best = Some(RegulatorResult {
                    r1_ohm: r1,
                    r2_ohm: r2,
                    vout_actual_v: vout,
                    error_pct: err,
                });
            }
        }
    }
    best
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttenuatorKind {
    Pi,
    Tee,
    BridgedTee,
    Splitter,
}

#[derive(Clone, Copy, Debug)]
pub struct AttenuatorResult {
    pub r1_ohm: f64,
    pub r2_ohm: f64,
    pub r3_ohm: Option<f64>,
}

/// Solves RF attenuator resistor values matching KiCad's `attenuator_classes.cpp`.
pub fn solve_attenuator(
    kind: AttenuatorKind,
    att_db: f64,
    zin_ohm: f64,
    zout_ohm: f64,
) -> Option<AttenuatorResult> {
    if zin_ohm <= 0.0 || zout_ohm <= 0.0 {
        return None;
    }
    match kind {
        AttenuatorKind::Splitter => Some(AttenuatorResult {
            r1_ohm: zout_ohm / 3.0,
            r2_ohm: zout_ohm / 3.0,
            r3_ohm: Some(zout_ohm / 3.0),
        }),
        AttenuatorKind::BridgedTee => {
            if att_db <= 0.0 {
                return None;
            }
            let l = 10.0f64.powf(att_db / 20.0);
            if l <= 1.0 {
                return None;
            }
            Some(AttenuatorResult {
                r1_ohm: zout_ohm * (l - 1.0),
                r2_ohm: zout_ohm / (l - 1.0),
                r3_ohm: None,
            })
        }
        AttenuatorKind::Pi => {
            if att_db <= 0.0 {
                return None;
            }
            let l = 10.0f64.powf(att_db / 10.0);
            let a = (l + 1.0) / (l - 1.0);
            let r2 = ((l - 1.0) * 0.5) * (zin_ohm * zout_ohm / l).sqrt();
            let r1_inv = (a / zin_ohm) - (1.0 / r2);
            let r3_inv = (a / zout_ohm) - (1.0 / r2);
            if r1_inv <= 0.0 || r3_inv <= 0.0 {
                return None;
            }
            Some(AttenuatorResult {
                r1_ohm: 1.0 / r1_inv,
                r2_ohm: r2,
                r3_ohm: Some(1.0 / r3_inv),
            })
        }
        AttenuatorKind::Tee => {
            if att_db <= 0.0 {
                return None;
            }
            let l = 10.0f64.powf(att_db / 10.0);
            let a = (l + 1.0) / (l - 1.0);
            let r2 = (2.0 * (l * zin_ohm * zout_ohm).sqrt()) / (l - 1.0);
            let r1 = zin_ohm * a - r2;
            let r3 = zout_ohm * a - r2;
            if r1 <= 0.0 || r3 <= 0.0 {
                return None;
            }
            Some(AttenuatorResult {
                r1_ohm: r1,
                r2_ohm: r2,
                r3_ohm: Some(r3),
            })
        }
    }
}

// ---- Color Code (IEC 60062 4/5/6-band + SMD 3/4-digit & EIA-96)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BandCount {
    Four,
    Five,
    Six,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorBand {
    Black,
    Brown,
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Violet,
    Grey,
    White,
    Gold,
    Silver,
    None,
}

impl ColorBand {
    const DIGITS: [Self; 10] = [
        Self::Black, Self::Brown, Self::Red, Self::Orange, Self::Yellow,
        Self::Green, Self::Blue, Self::Violet, Self::Grey, Self::White,
    ];
    const MULTIPLIERS: [Self; 12] = [
        Self::Black, Self::Brown, Self::Red, Self::Orange, Self::Yellow,
        Self::Green, Self::Blue, Self::Violet, Self::Grey, Self::White,
        Self::Gold, Self::Silver,
    ];
    const TOLERANCES: [Self; 9] = [
        Self::Brown, Self::Red, Self::Green, Self::Blue, Self::Violet,
        Self::Grey, Self::Gold, Self::Silver, Self::None,
    ];
    const TCRS: [Self; 7] = [
        Self::Brown, Self::Red, Self::Orange, Self::Yellow,
        Self::Blue, Self::Violet, Self::White,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Black => "Black",
            Self::Brown => "Brown",
            Self::Red => "Red",
            Self::Orange => "Orange",
            Self::Yellow => "Yellow",
            Self::Green => "Green",
            Self::Blue => "Blue",
            Self::Violet => "Violet",
            Self::Grey => "Grey",
            Self::White => "White",
            Self::Gold => "Gold",
            Self::Silver => "Silver",
            Self::None => "None",
        }
    }

    fn rgb_hex(self) -> u32 {
        match self {
            Self::Black => 0x1e1e1e,
            Self::Brown => 0x7a421d,
            Self::Red => 0xcc2b2b,
            Self::Orange => 0xe67e22,
            Self::Yellow => 0xe5c100,
            Self::Green => 0x2e8b57,
            Self::Blue => 0x2563eb,
            Self::Violet => 0x7c3aed,
            Self::Grey => 0x7b8494,
            Self::White => 0xf2f4f8,
            Self::Gold => 0xc9a227,
            Self::Silver => 0xb4bcc8,
            Self::None => 0x4b5563,
        }
    }

    fn digit(self) -> Option<u32> {
        match self {
            Self::Black => Some(0),
            Self::Brown => Some(1),
            Self::Red => Some(2),
            Self::Orange => Some(3),
            Self::Yellow => Some(4),
            Self::Green => Some(5),
            Self::Blue => Some(6),
            Self::Violet => Some(7),
            Self::Grey => Some(8),
            Self::White => Some(9),
            _ => None,
        }
    }

    fn multiplier(self) -> Option<f64> {
        match self {
            Self::Black => Some(1.0),
            Self::Brown => Some(10.0),
            Self::Red => Some(100.0),
            Self::Orange => Some(1_000.0),
            Self::Yellow => Some(10_000.0),
            Self::Green => Some(100_000.0),
            Self::Blue => Some(1_000_000.0),
            Self::Violet => Some(10_000_000.0),
            Self::Grey => Some(100_000_000.0),
            Self::White => Some(1_000_000_000.0),
            Self::Gold => Some(0.1),
            Self::Silver => Some(0.01),
            Self::None => None,
        }
    }

    fn tolerance_pct(self) -> Option<f64> {
        match self {
            Self::Brown => Some(1.0),
            Self::Red => Some(2.0),
            Self::Green => Some(0.5),
            Self::Blue => Some(0.25),
            Self::Violet => Some(0.1),
            Self::Grey => Some(0.05),
            Self::Gold => Some(5.0),
            Self::Silver => Some(10.0),
            Self::None => Some(20.0),
            _ => None,
        }
    }

    fn tcr_ppm_k(self) -> Option<u32> {
        match self {
            Self::Brown => Some(100),
            Self::Red => Some(50),
            Self::Orange => Some(15),
            Self::Yellow => Some(25),
            Self::Blue => Some(10),
            Self::Violet => Some(5),
            Self::White => Some(1),
            _ => None,
        }
    }

    fn next_in(self, list: &[Self]) -> Self {
        let idx = list.iter().position(|&c| c == self).unwrap_or(0);
        list[(idx + 1) % list.len()]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColorCodeResult {
    pub ohms: f64,
    pub tolerance_pct: f64,
    pub tcr_ppm_k: Option<u32>,
}

pub fn decode_color_code(
    bands: BandCount,
    b1: ColorBand,
    b2: ColorBand,
    b3: ColorBand,
    mult: ColorBand,
    tol: ColorBand,
    tcr: ColorBand,
) -> Option<ColorCodeResult> {
    let d1 = b1.digit()?;
    let d2 = b2.digit()?;
    let sig = match bands {
        BandCount::Four => (d1 * 10 + d2) as f64,
        BandCount::Five | BandCount::Six => (d1 * 100 + d2 * 10 + b3.digit()?) as f64,
    };
    let m = mult.multiplier()?;
    let tolerance_pct = tol.tolerance_pct()?;
    let tcr_ppm_k = if bands == BandCount::Six {
        Some(tcr.tcr_ppm_k()?)
    } else {
        None
    };
    Some(ColorCodeResult { ohms: sig * m, tolerance_pct, tcr_ppm_k })
}

const EIA96_VALUES: [f64; 96] = [
    100., 102., 105., 107., 110., 113., 115., 118., 121., 124., 127., 130.,
    133., 137., 140., 143., 147., 150., 154., 158., 162., 165., 169., 174.,
    178., 182., 187., 191., 196., 200., 205., 210., 215., 221., 226., 232.,
    237., 243., 249., 255., 261., 267., 274., 280., 287., 294., 301., 309.,
    316., 324., 332., 340., 348., 357., 365., 374., 383., 392., 402., 412.,
    422., 432., 442., 453., 464., 475., 487., 499., 511., 523., 536., 549.,
    562., 576., 590., 604., 619., 634., 649., 665., 681., 698., 715., 732.,
    750., 768., 787., 806., 825., 845., 866., 887., 909., 931., 953., 976.,
];

#[derive(Clone, Debug, PartialEq)]
pub struct SmdResistorResult {
    pub ohms: f64,
    pub format: &'static str,
}

/// Decodes all valid interpretations of an SMD resistor marking (3-digit, 4-digit, `R`/`K`/`M` decimal,
/// `0 Ω` jumper, and EIA-96). Markings like `47R` or `68R` match both EIA-96 (`× 0.01`) and R-decimal
/// and return both labeled readings.
pub fn decode_smd_resistor_all(raw: &str) -> Vec<SmdResistorResult> {
    let s = raw.trim().to_ascii_uppercase();
    if s.is_empty() {
        return Vec::new();
    }
    if s.chars().all(|c| c == '0') && s.len() <= 4 {
        return vec![SmdResistorResult { ohms: 0.0, format: "0 Ω jumper" }];
    }
    let mut out = Vec::new();
    // Check EIA-96: 2 digits (01..=96) + multiplier letter (Z, Y, R, X, S, A, B, H, C, D, E, F)
    let bytes = s.as_bytes();
    if bytes.len() == 3 && bytes[0].is_ascii_digit() && bytes[1].is_ascii_digit() && bytes[2].is_ascii_alphabetic() {
        if let Ok(code) = s[0..2].parse::<usize>() {
            if (1..=96).contains(&code) {
                let mult = match bytes[2] as char {
                    'Z' => Some(0.001),
                    'Y' | 'R' => Some(0.01),
                    'X' | 'S' => Some(0.1),
                    'A' => Some(1.0),
                    'B' | 'H' => Some(10.0),
                    'C' => Some(100.0),
                    'D' => Some(1_000.0),
                    'E' => Some(10_000.0),
                    'F' => Some(100_000.0),
                    _ => None,
                };
                if let Some(m) = mult {
                    out.push(SmdResistorResult {
                        ohms: EIA96_VALUES[code - 1] * m,
                        format: "EIA-96 (1%)",
                    });
                }
            }
        }
    }
    // Decimal letter notation: R (ohms), K (kΩ), M (MΩ)
    for (letter, scale, fmt) in [('R', 1.0, "R-decimal"), ('K', 1_000.0, "K-decimal"), ('M', 1_000_000.0, "M-decimal")] {
        if let Some(pos) = s.find(letter) {
            if !s[pos + 1..].contains(letter) {
                let left = &s[..pos];
                let right = &s[pos + 1..];
                if !(left.is_empty() && right.is_empty())
                    && left.chars().all(|c| c.is_ascii_digit())
                    && right.chars().all(|c| c.is_ascii_digit())
                {
                    let num_str = if left.is_empty() {
                        format!("0.{right}")
                    } else if right.is_empty() {
                        left.to_owned()
                    } else {
                        format!("{left}.{right}")
                    };
                    if let Ok(v) = num_str.parse::<f64>() {
                        out.push(SmdResistorResult { ohms: v * scale, format: fmt });
                    }
                }
            }
            break;
        }
    }
    // 3-digit or 4-digit standard SMD
    if out.is_empty() && s.chars().all(|c| c.is_ascii_digit()) && (s.len() == 3 || s.len() == 4) {
        if let (Ok(sig), Ok(exp)) = (s[..s.len() - 1].parse::<f64>(), s[s.len() - 1..].parse::<i32>()) {
            let format = if s.len() == 3 { "3-digit (5%)" } else { "4-digit (1%)" };
            out.push(SmdResistorResult { ohms: sig * 10.0_f64.powi(exp), format });
        }
    }
    out
}

/// Decodes the primary interpretation of an SMD resistor code.
pub fn decode_smd_resistor(raw: &str) -> Option<SmdResistorResult> {
    decode_smd_resistor_all(raw).into_iter().next()
}

// ---- Board Classes & Copper Fusing Current (KiCad panel_board_class.cpp & panel_fusing_current.cpp)

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoardClassSpec {
    pub class: u8,
    pub min_track_mm: f64,
    pub min_clearance_mm: f64,
    pub via_diam_diff_mm: Option<f64>,
    pub pad_diam_diff_plated_mm: f64,
    pub pad_diam_diff_unplated_mm: Option<f64>,
}

/// Exact KiCad `panel_board_class.cpp` Classes 1–6 manufacturing minimums.
pub const BOARD_CLASSES: [BoardClassSpec; 6] = [
    BoardClassSpec { class: 1, min_track_mm: 0.80, min_clearance_mm: 0.68, via_diam_diff_mm: None, pad_diam_diff_plated_mm: 1.19, pad_diam_diff_unplated_mm: Some(1.57) },
    BoardClassSpec { class: 2, min_track_mm: 0.50, min_clearance_mm: 0.50, via_diam_diff_mm: None, pad_diam_diff_plated_mm: 0.78, pad_diam_diff_unplated_mm: Some(1.13) },
    BoardClassSpec { class: 3, min_track_mm: 0.31, min_clearance_mm: 0.31, via_diam_diff_mm: Some(0.45), pad_diam_diff_plated_mm: 0.60, pad_diam_diff_unplated_mm: Some(0.90) },
    BoardClassSpec { class: 4, min_track_mm: 0.21, min_clearance_mm: 0.21, via_diam_diff_mm: Some(0.34), pad_diam_diff_plated_mm: 0.49, pad_diam_diff_unplated_mm: None },
    BoardClassSpec { class: 5, min_track_mm: 0.15, min_clearance_mm: 0.15, via_diam_diff_mm: Some(0.24), pad_diam_diff_plated_mm: 0.39, pad_diam_diff_unplated_mm: None },
    BoardClassSpec { class: 6, min_track_mm: 0.12, min_clearance_mm: 0.12, via_diam_diff_mm: Some(0.20), pad_diam_diff_plated_mm: 0.35, pad_diam_diff_unplated_mm: None },
];

#[derive(Clone, Debug, PartialEq)]
pub struct FusingCurrentResult {
    pub fusing_current_a: f64,
    pub area_mm2: f64,
    pub long_time_warning: bool,
}

/// KiCad `panel_fusing_current.cpp` adiabatic copper trace fusing current (Tm = 1084 °C).
pub fn solve_fusing_current(
    width_mm: f64,
    thickness_mm: f64,
    ambient_c: f64,
    time_s: f64,
) -> Option<FusingCurrentResult> {
    const ABS_ZERO: f64 = -273.15;
    const TM_C: f64 = 1084.0;
    if !(width_mm > 0.0 && thickness_mm > 0.0 && time_s > 0.0 && ambient_c > ABS_ZERO && ambient_c < TM_C) {
        return None;
    }
    let area_m2 = (width_mm * 1e-3) * (thickness_mm * 1e-3);
    let latent_heat = 205_350.0;
    let cp = 385.0;
    let density = 8_940.0;
    let volumic_energy = density * ((TM_C - ambient_c) * cp + latent_heat);
    let ra = ((ambient_c - ABS_ZERO - 293.0) * 0.00393 + 1.0) * 1.72e-8;
    let rm = ((TM_C - ABS_ZERO - 293.0) * 0.00393 + 1.0) * 1.72e-8;
    let r_avg = 0.5 * (rm + ra);
    let coeff = volumic_energy / r_avg;
    let fusing_current_a = area_m2 * (coeff / time_s).sqrt();

    let radius_m = (area_m2 / std::f64::consts::PI).sqrt();
    let epsilon = 5.67e-8;
    let sigma = 0.5;
    let tm_kelvin = TM_C - ABS_ZERO;
    let frad = 0.5 * (tm_kelvin + 293.0).powi(3);
    let tau = cp * density * radius_m / (epsilon * sigma * frad * 2.0);
    Some(FusingCurrentResult {
        fusing_current_a,
        area_mm2: width_mm * thickness_mm,
        long_time_warning: 2.0 * time_s >= tau,
    })
}

// ---- IPC-2222B Plated Through-Hole (PTH) Size & Wavelength / Dielectric (KiCad pth_hole_size.cpp & panel_wavelength.cpp)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PthLeadShape {
    Round,
    Square,
    Rectangular,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PthDensityLevel {
    /// Level A (General): min +0.25 mm, max +0.70 mm
    A,
    /// Level B (Moderate): min +0.20 mm, max +0.70 mm
    B,
    /// Level C (High density): min +0.15 mm, max +0.60 mm
    C,
}

impl PthDensityLevel {
    fn min_hole_add_mm(self) -> f64 {
        match self {
            Self::A => 0.25,
            Self::B => 0.20,
            Self::C => 0.15,
        }
    }

    fn max_hole_add_mm(self) -> f64 {
        match self {
            Self::A => 0.70,
            Self::B => 0.70,
            Self::C => 0.60,
        }
    }

    fn min_pad_add_mm(self) -> f64 {
        // IPC-2222 minimum land-to-hole allowance (2 × annular ring + fab allowance)
        match self {
            Self::A => 0.70,
            Self::B => 0.60,
            Self::C => 0.50,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PthRounding {
    Up,
    Nearest,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PthHoleResult {
    pub lead_min_mm: f64,
    pub lead_max_mm: f64,
    pub hole_min_mm: f64,
    pub hole_max_mm: f64,
    pub recommended_hole_mm: f64,
    pub recommended_pad_mm: f64,
}

/// KiCad `common/pth_hole_size.cpp` IPC-2222B PTH hole size calculator (exact integer-nm rounding).
pub fn solve_pth_hole_size(
    shape: PthLeadShape,
    level: PthDensityLevel,
    min_x_mm: f64,
    max_x_mm: f64,
    min_y_mm: f64,
    max_y_mm: f64,
    rounding_step_mm: f64,
    rounding: PthRounding,
) -> Option<PthHoleResult> {
    if !(min_x_mm > 0.0 && max_x_mm >= min_x_mm && rounding_step_mm >= 0.0) {
        return None;
    }
    if shape == PthLeadShape::Rectangular && !(min_y_mm > 0.0 && max_y_mm >= min_y_mm) {
        return None;
    }
    const NM_PER_MM: f64 = 1_000_000.0;
    let to_iu = |mm: f64| -> i64 { (mm * NM_PER_MM).round() as i64 };
    let (lead_min_iu, lead_max_iu) = match shape {
        PthLeadShape::Round => (to_iu(min_x_mm), to_iu(max_x_mm)),
        PthLeadShape::Square => (
            to_iu(min_x_mm.hypot(min_x_mm)),
            to_iu(max_x_mm.hypot(max_x_mm)),
        ),
        PthLeadShape::Rectangular => (
            to_iu(min_x_mm.hypot(min_y_mm)),
            to_iu(max_x_mm.hypot(max_y_mm)),
        ),
    };
    let hole_min_iu = lead_min_iu.max(0) * 0 + lead_max_iu + to_iu(level.min_hole_add_mm());
    let hole_max_iu = lead_min_iu + to_iu(level.max_hole_add_mm());
    let mid = (hole_min_iu + hole_max_iu) / 2;
    let step_iu = to_iu(rounding_step_mm);
    let rec_iu = if step_iu <= 0 {
        mid
    } else {
        let mut hole = match rounding {
            PthRounding::Up => (mid + step_iu - 1) / step_iu * step_iu,
            PthRounding::Nearest => (mid + step_iu / 2) / step_iu * step_iu,
        };
        if hole < hole_min_iu {
            hole = (hole_min_iu + step_iu - 1) / step_iu * step_iu;
        }
        hole
    };
    let recommended_hole_mm = rec_iu as f64 / NM_PER_MM;
    let recommended_pad_mm = recommended_hole_mm + level.min_pad_add_mm();
    Some(PthHoleResult {
        lead_min_mm: lead_min_iu as f64 / NM_PER_MM,
        lead_max_mm: lead_max_iu as f64 / NM_PER_MM,
        hole_min_mm: hole_min_iu as f64 / NM_PER_MM,
        hole_max_mm: hole_max_iu as f64 / NM_PER_MM,
        recommended_hole_mm,
        recommended_pad_mm,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct WavelengthResult {
    pub period_ns: f64,
    pub lambda_vac_mm: f64,
    pub lambda_med_mm: f64,
    pub quarter_wave_mm: f64,
    pub velocity_m_s: f64,
    pub velocity_factor: f64,
}

/// KiCad `panel_wavelength.cpp` wavelength / dielectric velocity calculator (`c = 299,792,458 m/s`).
pub fn solve_wavelength(freq_mhz: f64, er: f64, ur: f64) -> Option<WavelengthResult> {
    const SPEED_LIGHT: f64 = 299_792_458.0;
    if !(freq_mhz > 0.0 && er > 0.0 && ur > 0.0) {
        return None;
    }
    let freq_hz = freq_mhz * 1e6;
    let vf = 1.0 / (er * ur).sqrt();
    let velocity_m_s = SPEED_LIGHT * vf;
    let lambda_vac_mm = (SPEED_LIGHT / freq_hz) * 1e3;
    let lambda_med_mm = lambda_vac_mm * vf;
    Some(WavelengthResult {
        period_ns: 1e3 / freq_mhz,
        lambda_vac_mm,
        lambda_med_mm,
        quarter_wave_mm: lambda_med_mm * 0.25,
        velocity_m_s,
        velocity_factor: vf,
    })
}

// ---- 9. Cable Size (KiCad panel_cable_size.cpp) & Galvanic Corrosion (panel_galvanic_corrosion.cpp)

pub const VACUUM_PERMEABILITY: f64 = 1.256_637e-6;

/// Exact KiCad `panel_cable_size.cpp` AWG0000..AWG30 wire table `(name, radius_m)`.
pub const AWG_TABLE: &[(&str, f64)] = &[
    ("AWG0000", 0.005842),
    ("AWG000", 0.00520192),
    ("AWG00", 0.00463296),
    ("AWG0", 0.00412623),
    ("AWG1", 0.00367411),
    ("AWG2", 0.00327152),
    ("AWG3", 0.00291338),
    ("AWG4", 0.00259461),
    ("AWG5", 0.00231013),
    ("AWG6", 0.00205740),
    ("AWG7", 0.00183261),
    ("AWG8", 0.00163195),
    ("AWG9", 0.00145288),
    ("AWG10", 0.00129413),
    ("AWG11", 0.00115189),
    ("AWG12", 0.00102616),
    ("AWG13", 0.0009144),
    ("AWG14", 0.00081407),
    ("AWG15", 0.00072517),
    ("AWG16", 0.00064516),
    ("AWG17", 0.00057531),
    ("AWG18", 0.00051181),
    ("AWG19", 0.00045593),
    ("AWG20", 0.0004046),
    ("AWG21", 0.00036195),
    ("AWG22", 0.00032258),
    ("AWG23", 0.00028702),
    ("AWG24", 0.00025527),
    ("AWG25", 0.00022773),
    ("AWG26", 0.00020193),
    ("AWG27", 0.00018034),
    ("AWG28", 0.00016002),
    ("AWG29", 0.00014351),
    ("AWG30", 0.000127),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CableMaterial {
    Copper,
    Aluminum,
    Silver,
    Gold,
}

impl CableMaterial {
    pub fn label(self) -> &'static str {
        match self {
            Self::Copper => "Copper",
            Self::Aluminum => "Aluminum",
            Self::Silver => "Silver",
            Self::Gold => "Gold",
        }
    }
    /// Reference resistivity at 20 °C (Ω·m) and thermal coefficient (/°C), matching KiCad.
    pub fn props(self) -> (f64, f64) {
        match self {
            Self::Copper => (1.72e-8, 3.93e-3),
            Self::Aluminum => (2.65e-8, 4.29e-3),
            Self::Silver => (1.59e-8, 3.80e-3),
            Self::Gold => (2.44e-8, 3.40e-3),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CableSizeResult {
    pub area_mm2: f64,
    pub resistivity_ohm_m: f64,
    pub linear_resistance_ohm_per_m: f64,
    pub max_freq_hz: f64,
    pub ampacity_a: f64,
    pub dc_resistance_ohm: f64,
    pub voltage_drop_v: f64,
    pub power_loss_w: f64,
}

/// Exact KiCad `PANEL_CABLE_SIZE::updateAll` formulas (`panel_cable_size.cpp:544-570`).
pub fn solve_cable_size(
    diameter_mm: f64,
    temp_c: f64,
    current_a: f64,
    length_m: f64,
    amp_density_a_per_mm2: f64,
    material: CableMaterial,
) -> Option<CableSizeResult> {
    if !diameter_mm.is_finite()
        || !temp_c.is_finite()
        || !current_a.is_finite()
        || !length_m.is_finite()
        || !amp_density_a_per_mm2.is_finite()
        || diameter_mm <= 0.0
        || current_a < 0.0
        || length_m < 0.0
        || amp_density_a_per_mm2 <= 0.0
    {
        return None;
    }
    let (rho_ref, alpha) = material.props();
    let rho = rho_ref * (1.0 + alpha * (temp_c - 20.0));
    if !rho.is_finite() || rho <= 0.0 {
        return None;
    }
    let r_m = (diameter_mm * 1e-3) * 0.5;
    let area_m2 = std::f64::consts::PI * r_m * r_m;
    let area_mm2 = area_m2 * 1e6;
    let linear_resistance_ohm_per_m = rho / area_m2;
    let max_freq_hz = rho / (area_m2 * VACUUM_PERMEABILITY);
    let ampacity_a = area_mm2 * amp_density_a_per_mm2;
    let dc_resistance_ohm = linear_resistance_ohm_per_m * length_m;
    let voltage_drop_v = dc_resistance_ohm * current_a;
    let power_loss_w = voltage_drop_v * current_a;
    Some(CableSizeResult {
        area_mm2,
        resistivity_ohm_m: rho,
        linear_resistance_ohm_per_m,
        max_freq_hz,
        ampacity_a,
        dc_resistance_ohm,
        voltage_drop_v,
        power_loss_w,
    })
}

/// Exact KiCad `panel_galvanic_corrosion.cpp` 36-entry MIL-STD-889D / NASA-STD-6012 galvanic series
/// `(name, symbol, potential_v_vs_cu)`.
pub const GALVANIC_METALS: &[(&str, &str, f64)] = &[
    ("Rhodium", "Rh", -0.60),
    ("Platinum", "Pt", -0.57),
    ("Palladium", "Pd", -0.50),
    ("Gold", "Au", -0.44),
    ("Stainless steel 316L", "316L", -0.35),
    ("Inconel", "Inconel", -0.35),
    ("Indium", "In", -0.34),
    ("Titanium, passive", "Ti", -0.32),
    ("Stainless steel 18-9", "18-9 SS", -0.32),
    ("Silver", "Ag", -0.22),
    ("Mercury", "Hg", -0.22),
    ("ENEPIG (Ni/Pd/Au)", "ENEPIG", -0.18),
    ("ENIG (Ni/Au)", "ENIG", -0.15),
    ("Nickel", "Ni", -0.14),
    ("Carbon (Graphitic)", "C", -0.10),
    ("Copper", "Cu", 0.00),
    ("Copper-Aluminium", "CuAl10", 0.03),
    ("Brass", "CuZn39Pb", 0.08),
    ("Beryllium copper", "CuBe2", 0.15),
    ("Lead-free Solder", "SAC305", 0.15),
    ("Phosphor bronze", "CuSnP", 0.15),
    ("Bronze", "CuSn12", 0.20),
    ("Tin-Nickel (Sn/Ni)", "SnNi", 0.21),
    ("Solder 63/37 (Eutectic)", "Sn63Pb37", 0.21),
    ("Solder 60/40 (Leaded)", "Sn60Pb40", 0.22),
    ("Tin", "Sn", 0.23),
    ("Lead", "Pb", 0.27),
    ("2xxx series Al alloy", "AlCu4Mg", 0.37),
    ("Cast iron", "Fe-C-Si", 0.38),
    ("Carbon steel", "Fe-C", 0.43),
    ("Aluminium, chromated", "Al-Chromate", 0.50),
    ("Aluminium, pure, passive", "Al", 0.52),
    ("Cadmium", "Cd", 0.53),
    ("Iron", "Fe", 0.535),
    ("Chrome, passive", "Cr", 0.63),
    ("Zinc", "Zn", 0.83),
    ("Steel, zinc-plated", "Fe-Zn", 0.83),
    ("Manganese", "Mn", 0.90),
    ("Magnesium", "Mg", 1.38),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalvanicRating {
    HarshSafe,
    NormalSafe,
    ControlledOnly,
    HighRisk,
}

impl GalvanicRating {
    pub fn label(self) -> &'static str {
        match self {
            Self::HarshSafe => "Safe for harsh / marine environments (<= 0.15 V)",
            Self::NormalSafe => "Safe for normal outdoor / humid environments (<= 0.25 V)",
            Self::ControlledOnly => "Controlled indoor environments only (<= 0.50 V)",
            Self::HighRisk => "High galvanic corrosion risk (> 0.50 V)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GalvanicResult {
    pub delta_v: f64,
    pub rating: GalvanicRating,
    /// Index of the more anodic (corroding) metal, or `None` when potentials are equal.
    pub anode_idx: Option<usize>,
}

pub fn solve_galvanic_corrosion(idx_a: usize, idx_b: usize) -> Option<GalvanicResult> {
    let (_, _, pa) = *GALVANIC_METALS.get(idx_a)?;
    let (_, _, pb) = *GALVANIC_METALS.get(idx_b)?;
    let delta_v = (pa - pb).abs();
    let rating = if delta_v <= 0.15 + 1e-9 {
        GalvanicRating::HarshSafe
    } else if delta_v <= 0.25 + 1e-9 {
        GalvanicRating::NormalSafe
    } else if delta_v <= 0.50 + 1e-9 {
        GalvanicRating::ControlledOnly
    } else {
        GalvanicRating::HighRisk
    };
    // In KiCad's table, more positive values are more anodic (less noble, corrode first).
    let anode_idx = if (pa - pb).abs() < 1e-9 {
        None
    } else if pa > pb {
        Some(idx_a)
    } else {
        Some(idx_b)
    };
    Some(GalvanicResult { delta_v, rating, anode_idx })
}

// ---- 10. E-Series Standard Values & Parallel/Series Resistor Substitution (KiCad `eseries.cpp` & `resistor_substitution_utils.cpp`)

const ESERIES_E24_TABLE: [u16; 24] = [
    100, 110, 120, 130, 150, 160, 180, 200, 220, 240, 270, 300,
    330, 360, 390, 430, 470, 510, 560, 620, 680, 750, 820, 910,
];

const ESERIES_E192_TABLE: [u16; 192] = [
    100, 101, 102, 104, 105, 106, 107, 109, 110, 111, 113, 114, 115, 117, 118, 120, 121, 123,
    124, 126, 127, 129, 130, 132, 133, 135, 137, 138, 140, 142, 143, 145, 147, 149, 150, 152,
    154, 156, 158, 160, 162, 164, 165, 167, 169, 172, 174, 176, 178, 180, 182, 184, 187, 189,
    191, 193, 196, 198, 200, 203, 205, 208, 210, 213, 215, 218, 221, 223, 226, 229, 232, 234,
    237, 240, 243, 246, 249, 252, 255, 258, 261, 264, 267, 271, 274, 277, 280, 284, 287, 291,
    294, 298, 301, 305, 309, 312, 316, 320, 324, 328, 332, 336, 340, 344, 348, 352, 357, 361,
    365, 370, 374, 379, 383, 388, 392, 397, 402, 407, 412, 417, 422, 427, 432, 437, 442, 448,
    453, 459, 464, 470, 475, 481, 487, 493, 499, 505, 511, 517, 523, 530, 536, 542, 549, 556,
    562, 569, 576, 583, 590, 597, 604, 612, 619, 626, 634, 642, 649, 657, 665, 673, 681, 690,
    698, 706, 715, 723, 732, 741, 750, 759, 768, 777, 787, 796, 806, 816, 825, 835, 845, 856,
    866, 876, 887, 898, 909, 920, 931, 942, 953, 965, 976, 988,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EseriesDisplayKind {
    E1,
    E3,
    E6,
    E12,
    E24,
    E48,
    E96,
    E192,
}

impl EseriesDisplayKind {
    const ALL: [Self; 8] = [
        Self::E1,
        Self::E3,
        Self::E6,
        Self::E12,
        Self::E24,
        Self::E48,
        Self::E96,
        Self::E192,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::E1 => "E1",
            Self::E3 => "E3",
            Self::E6 => "E6",
            Self::E12 => "E12",
            Self::E24 => "E24",
            Self::E48 => "E48",
            Self::E96 => "E96",
            Self::E192 => "E192",
        }
    }

    pub fn tolerance_label(self) -> &'static str {
        match self {
            Self::E1 => "decade only",
            Self::E3 => "±40%",
            Self::E6 => "±20%",
            Self::E12 => "±10%",
            Self::E24 => "±5%",
            Self::E48 => "±2%",
            Self::E96 => "±1%",
            Self::E192 => "±0.5% / ±0.25% / ±0.1%",
        }
    }
}

/// Standard 3-digit decade mantissas for IEC 60063 E-series (matching KiCad `ESERIES::ESERIES_VALUES`).
pub fn eseries_values(series: EseriesDisplayKind) -> Vec<u16> {
    let (table, step): (&[u16], usize) = match series {
        EseriesDisplayKind::E1 => (&ESERIES_E24_TABLE, 24),
        EseriesDisplayKind::E3 => (&ESERIES_E24_TABLE, 8),
        EseriesDisplayKind::E6 => (&ESERIES_E24_TABLE, 4),
        EseriesDisplayKind::E12 => (&ESERIES_E24_TABLE, 2),
        EseriesDisplayKind::E24 => (&ESERIES_E24_TABLE, 1),
        EseriesDisplayKind::E48 => (&ESERIES_E192_TABLE, 4),
        EseriesDisplayKind::E96 => (&ESERIES_E192_TABLE, 2),
        EseriesDisplayKind::E192 => (&ESERIES_E192_TABLE, 1),
    };
    table.iter().step_by(step).copied().collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RCalcSeries {
    E1,
    E3,
    E6,
    E12,
    E24,
}

impl RCalcSeries {
    const ALL: [Self; 5] = [Self::E1, Self::E3, Self::E6, Self::E12, Self::E24];

    pub fn label(self) -> &'static str {
        match self {
            Self::E1 => "E1",
            Self::E3 => "E3",
            Self::E6 => "E6",
            Self::E12 => "E12",
            Self::E24 => "E24",
        }
    }

    fn as_display(self) -> EseriesDisplayKind {
        match self {
            Self::E1 => EseriesDisplayKind::E1,
            Self::E3 => EseriesDisplayKind::E3,
            Self::E6 => EseriesDisplayKind::E6,
            Self::E12 => EseriesDisplayKind::E12,
            Self::E24 => EseriesDisplayKind::E24,
        }
    }
}

const RES_CALC_EPSILON: f64 = 1e-12;
const RES_CALC_FIRST_OHM: f64 = 10.0;
const RES_CALC_LAST_OHM: f64 = 1e6;
const RES_CALC_MIN_TARGET_OHM: f64 = RES_CALC_FIRST_OHM / 4.0;
const RES_CALC_MAX_TARGET_OHM: f64 = RES_CALC_LAST_OHM * 4.0;

#[derive(Clone, Debug, PartialEq)]
pub struct ResSolution {
    pub value_ohm: f64,
    pub formula: String,
    pub parts: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResSubResult {
    pub target_ohm: f64,
    pub sol_2r: ResSolution,
    /// `None` means an exact value was already achieved with 2 resistors ("Not worth using").
    pub sol_3r: Option<ResSolution>,
    /// `None` means an exact value was already achieved with 2 or 3 resistors ("Not worth using").
    pub sol_4r: Option<ResSolution>,
}

pub fn format_res_sub_error(value_ohm: f64, target_ohm: f64) -> String {
    let error = (value_ohm / target_ohm - 1.0) * 100.0;
    if error.abs() < RES_CALC_EPSILON {
        "Exact".into()
    } else if error.abs() < 0.01 {
        "<0.01%".into()
    } else {
        format!("{error:+.2}%")
    }
}

fn str_res_value(value_ohm: f64) -> String {
    if value_ohm < 1000.0 {
        format!("{}R", value_ohm.round() as i64)
    } else {
        let (div, unit) = if value_ohm >= 1e6 { (1e6, 'M') } else { (1e3, 'K') };
        let scaled = value_ohm / div;
        let int_part = scaled.floor() as i64;
        let mantissa = ((scaled - int_part as f64) * 10.0).round() as i64;
        if mantissa >= 10 {
            format!("{}{}", int_part + 1, unit)
        } else if mantissa > 0 {
            format!("{int_part}{unit}{mantissa}")
        } else {
            format!("{int_part}{unit}")
        }
    }
}

fn maybe_embrace(text: &str, required: char) -> String {
    let mut paren = 0i32;
    for ch in text.chars() {
        match ch {
            '(' => paren += 1,
            ')' => paren -= 1,
            c if c == required && paren == 0 => return format!("({text})"),
            _ => {}
        }
    }
    text.to_owned()
}

fn combine_serial(a: &ResSolution, b: &ResSolution) -> ResSolution {
    let mut parts = Vec::with_capacity(a.parts.len() + b.parts.len());
    parts.extend_from_slice(&a.parts);
    parts.extend_from_slice(&b.parts);
    ResSolution {
        value_ohm: a.value_ohm + b.value_ohm,
        formula: format!("{} + {}", maybe_embrace(&a.formula, '|'), maybe_embrace(&b.formula, '|')),
        parts,
    }
}

fn combine_parallel(a: &ResSolution, b: &ResSolution) -> ResSolution {
    let mut parts = Vec::with_capacity(a.parts.len() + b.parts.len());
    parts.extend_from_slice(&a.parts);
    parts.extend_from_slice(&b.parts);
    ResSolution {
        value_ohm: a.value_ohm * b.value_ohm / (a.value_ohm + b.value_ohm),
        formula: format!("{} | {}", maybe_embrace(&a.formula, '+'), maybe_embrace(&b.formula, '+')),
        parts,
    }
}

#[derive(Clone, Copy)]
struct Pair2R {
    value: f64,
    i1: u16,
    i2: u16,
    parallel: bool,
}

impl Pair2R {
    fn materialize(self, buf_1r: &[ResSolution]) -> ResSolution {
        let a = &buf_1r[self.i1 as usize];
        let b = &buf_1r[self.i2 as usize];
        let formula = if self.parallel {
            format!("{} | {}", a.formula, b.formula)
        } else {
            format!("{} + {}", a.formula, b.formula)
        };
        ResSolution {
            value_ohm: self.value,
            formula,
            parts: vec![a.value_ohm, b.value_ohm],
        }
    }
}

struct ResCollector {
    target: f64,
    best_dev: f64,
    best: Option<ResSolution>,
}

impl ResCollector {
    fn new(target: f64) -> Self {
        Self { target, best_dev: f64::INFINITY, best: None }
    }

    fn unique_count(parts: &[f64]) -> usize {
        let mut sorted = parts.to_vec();
        sorted.sort_by(f64::total_cmp);
        let mut count = 0usize;
        let mut last = 0.0;
        for (idx, v) in sorted.into_iter().enumerate() {
            if idx == 0 || (v - last).abs() > RES_CALC_EPSILON {
                count += 1;
                last = v;
            }
        }
        count
    }

    fn better_candidate(cand: &ResSolution, best: &ResSolution) -> bool {
        let cu = Self::unique_count(&cand.parts);
        let bu = Self::unique_count(&best.parts);
        if cu != bu {
            return cu < bu;
        }
        if cand.parts.len() != best.parts.len() {
            return cand.parts.len() < best.parts.len();
        }
        cand.formula < best.formula
    }

    #[inline]
    fn consider(&mut self, value: f64, build: impl FnOnce() -> ResSolution) {
        if !value.is_finite() {
            return;
        }
        let dev = (value - self.target).abs();
        if dev + RES_CALC_EPSILON < self.best_dev {
            self.best_dev = dev;
            self.best = Some(build());
        } else if (dev - self.best_dev).abs() < RES_CALC_EPSILON {
            let cand = build();
            let take = self.best.as_ref().is_none_or(|b| Self::better_candidate(&cand, b));
            if take {
                self.best = Some(cand);
            }
        }
    }
}

#[inline]
fn find_in_2r(buf_2r: &[Pair2R], target: f64) -> (Pair2R, Pair2R) {
    let last = buf_2r.len() - 1;
    if target.is_nan() {
        return (buf_2r[0], buf_2r[0]);
    }
    if target <= buf_2r[0].value || target >= buf_2r[last].value {
        return (buf_2r[0], buf_2r[last]);
    }
    let idx = buf_2r.partition_point(|p| p.value < target);
    if idx == 0 {
        (buf_2r[0], buf_2r[0])
    } else if idx >= buf_2r.len() {
        (buf_2r[last], buf_2r[last])
    } else {
        (buf_2r[idx - 1], buf_2r[idx])
    }
}

/// KiCad `RES_EQUIV_CALC` port (`resistor_substitution_utils.cpp`): finds optimal 2R, 3R, and 4R
/// series/parallel combinations from `series` (10 Ω .. 1 MΩ) matching `target_kohm`, excluding
/// `target_kohm` itself (if present in the series) plus up to two optional excluded values.
pub fn solve_resistor_substitution(
    target_kohm: f64,
    exclude1_kohm: Option<f64>,
    exclude2_kohm: Option<f64>,
    series: RCalcSeries,
) -> Option<ResSubResult> {
    let target_ohm = target_kohm * 1000.0;
    if !target_ohm.is_finite()
        || target_ohm < RES_CALC_MIN_TARGET_OHM
        || target_ohm > RES_CALC_MAX_TARGET_OHM
    {
        return None;
    }

    let list = eseries_values(series.as_display());
    let base0 = list[0] as f64;
    let mut excluded = vec![target_ohm];
    if let Some(e) = exclude1_kohm.filter(|v| v.is_finite()) {
        excluded.push(e * 1000.0);
    }
    if let Some(e) = exclude2_kohm.filter(|v| v.is_finite()) {
        excluded.push(e * 1000.0);
    }

    let mut buf_1r = Vec::new();
    let mut curr_decade = RES_CALC_FIRST_OHM;
    'decades: loop {
        let mult = curr_decade / base0;
        for &entry in &list {
            let value = mult * entry as f64;
            if !excluded.iter().any(|&ex| (value - ex).abs() < RES_CALC_EPSILON) {
                buf_1r.push(ResSolution {
                    value_ohm: value,
                    formula: str_res_value(value),
                    parts: vec![value],
                });
            }
            if value >= RES_CALC_LAST_OHM {
                break 'decades;
            }
        }
        curr_decade *= 10.0;
    }
    if buf_1r.is_empty() {
        return None;
    }

    let n1 = buf_1r.len();
    let mut buf_2r = Vec::with_capacity(n1 * (n1 + 1));
    for i1 in 0..n1 {
        let r1 = buf_1r[i1].value_ohm;
        for i2 in i1..n1 {
            let r2 = buf_1r[i2].value_ohm;
            buf_2r.push(Pair2R { value: r1 + r2, i1: i1 as u16, i2: i2 as u16, parallel: false });
            buf_2r.push(Pair2R {
                value: r1 * r2 / (r1 + r2),
                i1: i1 as u16,
                i2: i2 as u16,
                parallel: true,
            });
        }
    }
    buf_2r.sort_by(|a, b| a.value.total_cmp(&b.value));

    // 2R solution
    let sol_2r = {
        let mut col = ResCollector::new(target_ohm);
        let (p0, p1) = find_in_2r(&buf_2r, target_ohm);
        col.consider(p0.value, || p0.materialize(&buf_1r));
        col.consider(p1.value, || p1.materialize(&buf_1r));
        col.best?
    };

    // 3R solution (only if 2R is not exact)
    let sol_3r = if (sol_2r.value_ohm - target_ohm).abs() > RES_CALC_EPSILON {
        let mut col = ResCollector::new(target_ohm);
        for r in &buf_1r {
            let (p0, p1) = find_in_2r(&buf_2r, target_ohm - r.value_ohm);
            col.consider(p0.value + r.value_ohm, || combine_serial(&p0.materialize(&buf_1r), r));
            col.consider(p1.value + r.value_ohm, || combine_serial(&p1.materialize(&buf_1r), r));

            let (q0, q1) = find_in_2r(&buf_2r, target_ohm * r.value_ohm / (r.value_ohm - target_ohm));
            col.consider(q0.value * r.value_ohm / (q0.value + r.value_ohm), || {
                combine_parallel(&q0.materialize(&buf_1r), r)
            });
            col.consider(q1.value * r.value_ohm / (q1.value + r.value_ohm), || {
                combine_parallel(&q1.materialize(&buf_1r), r)
            });
        }
        col.best
    } else {
        None
    };

    // 4R solution (only if 3R exists and is not exact)
    let sol_4r = if let Some(ref s3) = sol_3r {
        if (s3.value_ohm - target_ohm).abs() > RES_CALC_EPSILON {
            let mut col = ResCollector::new(target_ohm);
            for &rr in &buf_2r {
                let (p0, p1) = find_in_2r(&buf_2r, target_ohm - rr.value);
                col.consider(p0.value + rr.value, || {
                    combine_serial(&p0.materialize(&buf_1r), &rr.materialize(&buf_1r))
                });
                col.consider(p1.value + rr.value, || {
                    combine_serial(&p1.materialize(&buf_1r), &rr.materialize(&buf_1r))
                });

                let (q0, q1) = find_in_2r(&buf_2r, target_ohm * rr.value / (rr.value - target_ohm));
                col.consider(q0.value * rr.value / (q0.value + rr.value), || {
                    combine_parallel(&q0.materialize(&buf_1r), &rr.materialize(&buf_1r))
                });
                col.consider(q1.value * rr.value / (q1.value + rr.value), || {
                    combine_parallel(&q1.materialize(&buf_1r), &rr.materialize(&buf_1r))
                });
            }
            for r1 in &buf_1r {
                for r2 in &buf_1r {
                    let t_sp = (target_ohm - r1.value_ohm) * r2.value_ohm
                        / (r1.value_ohm + r2.value_ohm - target_ohm);
                    let (p0, p1) = find_in_2r(&buf_2r, t_sp);
                    let v0 = r1.value_ohm + (r2.value_ohm * p0.value / (r2.value_ohm + p0.value));
                    col.consider(v0, || {
                        combine_serial(r1, &combine_parallel(r2, &p0.materialize(&buf_1r)))
                    });
                    let v1 = r1.value_ohm + (r2.value_ohm * p1.value / (r2.value_ohm + p1.value));
                    col.consider(v1, || {
                        combine_serial(r1, &combine_parallel(r2, &p1.materialize(&buf_1r)))
                    });

                    let t_ps = target_ohm * r1.value_ohm / (r1.value_ohm - target_ohm) - r2.value_ohm;
                    let (q0, q1) = find_in_2r(&buf_2r, t_ps);
                    let s0 = r2.value_ohm + q0.value;
                    col.consider(r1.value_ohm * s0 / (r1.value_ohm + s0), || {
                        combine_parallel(r1, &combine_serial(r2, &q0.materialize(&buf_1r)))
                    });
                    let s1 = r2.value_ohm + q1.value;
                    col.consider(r1.value_ohm * s1 / (r1.value_ohm + s1), || {
                        combine_parallel(r1, &combine_serial(r2, &q1.materialize(&buf_1r)))
                    });
                }
            }
            col.best
        } else {
            None
        }
    } else {
        None
    };

    Some(ResSubResult { target_ohm, sol_2r, sol_3r, sol_4r })
}

// ---- GPUI Interactive PCB Calculator View

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcTab {
    TrackWidth,
    Transline,
    ViaSize,
    Spacing,
    RegulatorAtten,
    ColorCode,
    BoardClass,
    PthWavelength,
    CableGalvanic,
    EseriesRCalc,
}

impl CalcTab {
    const ALL: [Self; 10] = [
        Self::TrackWidth,
        Self::Transline,
        Self::ViaSize,
        Self::Spacing,
        Self::RegulatorAtten,
        Self::ColorCode,
        Self::BoardClass,
        Self::PthWavelength,
        Self::CableGalvanic,
        Self::EseriesRCalc,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::TrackWidth => "Track Width",
            Self::Transline => "TransLine",
            Self::ViaSize => "Via Size",
            Self::Spacing => "Spacing",
            Self::RegulatorAtten => "Reg / RF",
            Self::ColorCode => "Color Code",
            Self::BoardClass => "Board Class",
            Self::PthWavelength => "PTH / λ",
            Self::CableGalvanic => "Cable / Galvanic",
            Self::EseriesRCalc => "E-Series",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldId {
    // Track width
    TwCurrent,
    TwDeltaT,
    TwLength,
    TwExtTh,
    TwIntTh,
    // Transline
    TlWidth,
    TlGap,
    TlHeight,
    TlThickness,
    TlEr,
    TlErEnv,
    TlDin,
    TlDout,
    TlTwists,
    TlWgA,
    TlWgB,
    TlWgFreqGhz,
    TlTargetZ0,
    // Via size
    ViaHole,
    ViaPlate,
    ViaLen,
    ViaPad,
    ViaClear,
    ViaZ0,
    ViaCurrent,
    ViaEr,
    ViaDeltaT,
    ViaRiseNs,
    // Spacing
    SpVoltage,
    // Regulator & Attenuator
    RegVref,
    RegVout,
    AttDb,
    AttZin,
    AttZout,
    // Color Code (SMD)
    SmdCode,
    // Fusing current
    FuseWidth,
    FuseThick,
    FuseAmbient,
    FuseTime,
    // PTH Size & Wavelength
    PthMinX,
    PthMaxX,
    PthMinY,
    PthMaxY,
    PthStep,
    WlFreqMhz,
    WlEr,
    WlUr,
    // Cable Size
    CableDiam,
    CableTemp,
    CableCurrent,
    CableLength,
    CableDensity,
    // E-Series Resistor Substitution
    RCalcTarget,
    RCalcExcl1,
    RCalcExcl2,
}

pub struct PcbCalculatorView {
    tab: CalcTab,
    theme: Theme,
    focus: FocusHandle,
    active_field: Option<FieldId>,
    /// What is typed in the active field. The field itself always has the same text.
    edit: TextBox,
    /// Where that text was drawn last, for the pointer and an input method.
    drawn: Rc<RefCell<Option<(Point<Pixels>, ShapedLine)>>>,
    /// The fields on the open tab with their units, in the order `Tab` goes through them.
    order: Vec<(FieldId, &'static str)>,
    ime_marked_utf16: usize,

    // Track width inputs
    tw_current: String,
    tw_delta_t: String,
    tw_length: String,
    tw_ext_th: String,
    tw_int_th: String,

    // Transline inputs
    tl_kind: TranslineKind,
    tl_width: String,
    tl_gap: String,
    tl_height: String,
    tl_thickness: String,
    tl_er: String,
    tl_er_env: String,
    tl_din: String,
    tl_dout: String,
    tl_twists: String,
    tl_wg_a: String,
    tl_wg_b: String,
    tl_wg_freq_ghz: String,
    tl_target_z0: String,

    // Via size inputs
    via_hole: String,
    via_plate: String,
    via_len: String,
    via_pad: String,
    via_clear: String,
    via_z0: String,
    via_current: String,
    via_er: String,
    via_delta_t: String,
    via_rise_ns: String,

    // Spacing inputs
    sp_voltage: String,

    // Regulator & Attenuator inputs
    reg_vref: String,
    reg_vout: String,
    reg_series: ESeries,
    att_kind: AttenuatorKind,
    att_db: String,
    att_zin: String,
    att_zout: String,

    // Color Code & SMD inputs
    cc_bands: BandCount,
    cc_b1: ColorBand,
    cc_b2: ColorBand,
    cc_b3: ColorBand,
    cc_mult: ColorBand,
    cc_tol: ColorBand,
    cc_tcr: ColorBand,
    smd_code: String,

    // Board Classes & Fusing Current inputs
    bc_mil: bool,
    fuse_width: String,
    fuse_thick: String,
    fuse_ambient: String,
    fuse_time: String,

    // PTH Size & Wavelength inputs
    pth_shape: PthLeadShape,
    pth_level: PthDensityLevel,
    pth_rounding: PthRounding,
    pth_min_x: String,
    pth_max_x: String,
    pth_min_y: String,
    pth_max_y: String,
    pth_step: String,
    wl_freq_mhz: String,
    wl_er: String,
    wl_ur: String,

    // Cable Size & Galvanic Corrosion inputs
    cable_awg: Option<usize>,
    cable_mat: CableMaterial,
    cable_diam_mm: String,
    cable_temp_c: String,
    cable_current_a: String,
    cable_length_m: String,
    cable_density: String,
    galv_a: usize,
    galv_b: usize,

    // E-Series & Resistor Substitution inputs
    rcalc_series: RCalcSeries,
    rcalc_target: String,
    rcalc_excl1: String,
    rcalc_excl2: String,
    rcalc_cache: Option<((RCalcSeries, String, String, String), Option<ResSubResult>)>,
    eseries_disp: EseriesDisplayKind,
}

impl Focusable for PcbCalculatorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PcbCalculatorView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            tab: CalcTab::TrackWidth,
            theme: Theme::default(),
            focus: cx.focus_handle(),
            active_field: None,
            edit: TextBox::default(),
            drawn: Rc::default(),
            order: vec![],
            ime_marked_utf16: 0,

            tw_current: "1.0".into(),
            tw_delta_t: "10.0".into(),
            tw_length: "25.4".into(),
            tw_ext_th: "0.035".into(),
            tw_int_th: "0.035".into(),

            tl_kind: TranslineKind::Microstrip,
            tl_width: "0.35".into(),
            tl_gap: "0.20".into(),
            tl_height: "0.20".into(),
            tl_thickness: "0.035".into(),
            tl_er: "4.5".into(),
            tl_er_env: "1.0".into(),
            tl_din: "0.90".into(),
            tl_dout: "2.95".into(),
            tl_twists: "0.05".into(),
            tl_wg_a: "22.86".into(),
            tl_wg_b: "10.16".into(),
            tl_wg_freq_ghz: "10.0".into(),
            tl_target_z0: "50.0".into(),

            via_hole: "0.4".into(),
            via_plate: "0.035".into(),
            via_len: "1.6".into(),
            via_pad: "0.6".into(),
            via_clear: "1.0".into(),
            via_z0: "50.0".into(),
            via_current: "1.0".into(),
            via_er: "4.5".into(),
            via_delta_t: "10.0".into(),
            via_rise_ns: "1.0".into(),

            sp_voltage: "48.0".into(),

            reg_vref: "1.25".into(),
            reg_vout: "3.3".into(),
            reg_series: ESeries::E24,
            att_kind: AttenuatorKind::Pi,
            att_db: "6.0".into(),
            att_zin: "50.0".into(),
            att_zout: "50.0".into(),

            cc_bands: BandCount::Four,
            cc_b1: ColorBand::Yellow,
            cc_b2: ColorBand::Violet,
            cc_b3: ColorBand::Black,
            cc_mult: ColorBand::Red,
            cc_tol: ColorBand::Gold,
            cc_tcr: ColorBand::Brown,
            smd_code: "01C".into(),

            bc_mil: false,
            fuse_width: "0.1".into(),
            fuse_thick: "0.035".into(),
            fuse_ambient: "25".into(),
            fuse_time: "0.01".into(),

            pth_shape: PthLeadShape::Round,
            pth_level: PthDensityLevel::B,
            pth_rounding: PthRounding::Nearest,
            pth_min_x: "0.55".into(),
            pth_max_x: "0.65".into(),
            pth_min_y: "0.55".into(),
            pth_max_y: "0.65".into(),
            pth_step: "0.05".into(),
            wl_freq_mhz: "1000.0".into(),
            wl_er: "4.5".into(),
            wl_ur: "1.0".into(),

            cable_awg: Some(21), // AWG18 (1.02362 mm)
            cable_mat: CableMaterial::Copper,
            cable_diam_mm: format!("{:.5}", AWG_TABLE[21].1 * 2000.0),
            cable_temp_c: "20.0".into(),
            cable_current_a: "1.0".into(),
            cable_length_m: "1.0".into(),
            cable_density: "3.0".into(),
            galv_a: 15, // Copper (0.00 V)
            galv_b: 12, // ENIG (-0.15 V)

            rcalc_series: RCalcSeries::E6,
            rcalc_target: "3.5".into(),
            rcalc_excl1: String::new(),
            rcalc_excl2: String::new(),
            rcalc_cache: None,
            eseries_disp: EseriesDisplayKind::E24,
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    fn field_mut(&mut self, id: FieldId) -> &mut String {
        match id {
            FieldId::TwCurrent => &mut self.tw_current,
            FieldId::TwDeltaT => &mut self.tw_delta_t,
            FieldId::TwLength => &mut self.tw_length,
            FieldId::TwExtTh => &mut self.tw_ext_th,
            FieldId::TwIntTh => &mut self.tw_int_th,
            FieldId::TlWidth => &mut self.tl_width,
            FieldId::TlGap => &mut self.tl_gap,
            FieldId::TlHeight => &mut self.tl_height,
            FieldId::TlThickness => &mut self.tl_thickness,
            FieldId::TlEr => &mut self.tl_er,
            FieldId::TlErEnv => &mut self.tl_er_env,
            FieldId::TlDin => &mut self.tl_din,
            FieldId::TlDout => &mut self.tl_dout,
            FieldId::TlTwists => &mut self.tl_twists,
            FieldId::TlWgA => &mut self.tl_wg_a,
            FieldId::TlWgB => &mut self.tl_wg_b,
            FieldId::TlWgFreqGhz => &mut self.tl_wg_freq_ghz,
            FieldId::TlTargetZ0 => &mut self.tl_target_z0,
            FieldId::ViaHole => &mut self.via_hole,
            FieldId::ViaPlate => &mut self.via_plate,
            FieldId::ViaLen => &mut self.via_len,
            FieldId::ViaPad => &mut self.via_pad,
            FieldId::ViaClear => &mut self.via_clear,
            FieldId::ViaZ0 => &mut self.via_z0,
            FieldId::ViaCurrent => &mut self.via_current,
            FieldId::ViaEr => &mut self.via_er,
            FieldId::ViaDeltaT => &mut self.via_delta_t,
            FieldId::ViaRiseNs => &mut self.via_rise_ns,
            FieldId::SpVoltage => &mut self.sp_voltage,
            FieldId::RegVref => &mut self.reg_vref,
            FieldId::RegVout => &mut self.reg_vout,
            FieldId::AttDb => &mut self.att_db,
            FieldId::AttZin => &mut self.att_zin,
            FieldId::AttZout => &mut self.att_zout,
            FieldId::SmdCode => &mut self.smd_code,
            FieldId::FuseWidth => &mut self.fuse_width,
            FieldId::FuseThick => &mut self.fuse_thick,
            FieldId::FuseAmbient => &mut self.fuse_ambient,
            FieldId::FuseTime => &mut self.fuse_time,
            FieldId::PthMinX => &mut self.pth_min_x,
            FieldId::PthMaxX => &mut self.pth_max_x,
            FieldId::PthMinY => &mut self.pth_min_y,
            FieldId::PthMaxY => &mut self.pth_max_y,
            FieldId::PthStep => &mut self.pth_step,
            FieldId::WlFreqMhz => &mut self.wl_freq_mhz,
            FieldId::WlEr => &mut self.wl_er,
            FieldId::WlUr => &mut self.wl_ur,
            FieldId::CableDiam => &mut self.cable_diam_mm,
            FieldId::CableTemp => &mut self.cable_temp_c,
            FieldId::CableCurrent => &mut self.cable_current_a,
            FieldId::CableLength => &mut self.cable_length_m,
            FieldId::CableDensity => &mut self.cable_density,
            FieldId::RCalcTarget => &mut self.rcalc_target,
            FieldId::RCalcExcl1 => &mut self.rcalc_excl1,
            FieldId::RCalcExcl2 => &mut self.rcalc_excl2,
        }
    }

    /// Goes to a field with all of it selected, so that the first key replaces it.
    fn open(&mut self, field: FieldId) {
        self.edit = TextBox::line(self.field_mut(field).clone());
        self.active_field = Some(field);
        self.ime_marked_utf16 = 0;
        *self.drawn.borrow_mut() = None;
    }
    fn close(&mut self) {
        self.active_field = None;
        self.ime_marked_utf16 = 0;
    }
    fn store(&mut self) {
        if let Some(field) = self.active_field {
            if field == FieldId::CableDiam {
                self.cable_awg = None;
            }
            *self.field_mut(field) = self.edit.text.clone();
        }
    }
    fn insert_text(&mut self, range: Option<std::ops::Range<usize>>, text: &str) -> bool {
        let done = self.active_field.is_some_and(|field| put(&mut self.edit, field, range, text));
        if done {
            self.store();
        }
        done
    }

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.active_field else {
            return;
        };
        let m = &e.keystroke.modifiers;
        let ctrl = m.secondary();
        let plain = !m.control && !m.alt && !m.platform && !m.function;
        match e.keystroke.key.as_str() {
            "escape" | "enter" => self.close(),
            "tab" if plain => {
                if let Some(next) = beside(&self.order, field, m.shift) {
                    self.open(next);
                }
            }
            key if plain || ctrl && is_editing_key(key) => {
                let unit = self.order.iter().find(|f| f.0 == field).map_or("", |f| f.1);
                let typed = e.keystroke.key_char.as_deref().filter(|_| plain).map(|c| filter_calc_input(field, c)).filter(|c| !c.is_empty());
                match self.edit.key(key, ctrl, m.shift, typed.as_deref()) {
                    Some(Clip::Copy(text)) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                    Some(Clip::Paste) => {
                        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()).and_then(|t| pasted(field, unit, &t)) {
                            self.edit.insert(&text);
                        }
                    }
                    None => {}
                }
                self.store();
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The place in the active field's text that is under the pointer.
    fn under(&self, at: Point<Pixels>) -> Option<usize> {
        self.drawn.borrow().as_ref().map(|(from, line)| line.closest_index_for_x(at.x - from.x).min(self.edit.text.len()))
    }
    fn press(&mut self, field: FieldId, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        match self.under(e.position).filter(|_| self.active_field == Some(field) && e.click_count == 1) {
            Some(at) => self.edit.go(at, e.modifiers.shift),
            None => self.open(field),
        }
        cx.notify();
    }
    fn pull(&mut self, field: FieldId, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        // The press that opened the field selected all of it, and a shaky hand is to leave that alone.
        if e.pressed_button != Some(MouseButton::Left) || self.active_field != Some(field) || self.edit.selected() == (0..self.edit.text.len()) {
            return;
        }
        if let Some(at) = self.under(e.position).filter(|at| *at != self.edit.caret) {
            self.edit.go(at, true);
            cx.notify();
        }
    }
}

/// The next field, or the one before, around the ends.
fn beside(order: &[(FieldId, &str)], field: FieldId, back: bool) -> Option<FieldId> {
    let at = order.iter().position(|f| f.0 == field)?;
    let n = order.len();
    Some(order[(at + if back { n - 1 } else { 1 }) % n].0)
}
/// Those that a field takes with Ctrl or Command; all others are for the window.
fn is_editing_key(key: &str) -> bool {
    matches!(key, "a" | "c" | "x" | "v" | "z" | "y" | "left" | "right" | "home" | "end" | "backspace" | "delete")
}
/// What a field takes of the clipboard: a value alone, or with the unit of the field behind it. Any other
/// text is refused, as "500 mA" is not 500 A.
fn pasted(field: FieldId, unit: &str, text: &str) -> Option<String> {
    // The ohm sign and the Greek letter look the same.
    let text = text.trim().replace('\u{2126}', "Ω");
    let value = text.strip_suffix(unit).unwrap_or(&text).trim_end();
    Some(filter_calc_input(field, value)).filter(|v| !v.is_empty() && v == value)
}
/// What is typed or composed, without control characters. Nothing if any of it does not belong in the
/// field, as "0,5" without its comma would be another number.
fn filter_calc_input(field: FieldId, text: &str) -> String {
    let fits = |c: char| match field {
        FieldId::SmdCode => c.is_ascii_alphanumeric(),
        _ => c.is_ascii_digit() || matches!(c, '.' | '-' | 'e' | 'E' | '+'),
    };
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    if text.chars().all(fits) { text } else { String::new() }
}
/// Input for the text `edit`, in place of `range` if there is one. It is left as it is, with its selection,
/// if the input does not fit. Empty input clears the range.
fn put(edit: &mut TextBox, field: FieldId, range: Option<std::ops::Range<usize>>, text: &str) -> bool {
    let typed = filter_calc_input(field, text);
    if typed.is_empty() && !(text.is_empty() && range.is_some()) {
        return false;
    }
    if let Some(r) = range {
        edit.go(r.start, false);
        edit.go(r.end, true);
    }
    if typed.is_empty() {
        edit.insert("");
    } else {
        edit.key("", false, false, Some(&typed));
    }
    true
}

impl EntityInputHandler for PcbCalculatorView {
    // All that a field takes is ASCII, so its bytes and UTF-16 units are the same.
    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        adjusted: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        self.active_field?;
        let end = range.end.min(self.edit.text.len());
        let range = range.start.min(end)..end;
        *adjusted = Some(range.clone());
        self.edit.text.get(range).map(str::to_owned)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        self.active_field
            .map(|_| UTF16Selection { range: self.edit.selected(), reversed: self.edit.caret < self.edit.anchor })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        (self.active_field.is_some() && self.ime_marked_utf16 > 0).then(|| 0..self.ime_marked_utf16)
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.ime_marked_utf16 != 0 {
            self.ime_marked_utf16 = 0;
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_mark = self.ime_marked_utf16 != 0;
        self.ime_marked_utf16 = 0;
        // What is being composed is not in the text, so a range is only one of the text without it.
        let range = range.filter(|r| !had_mark && r.start <= r.end && r.end <= self.edit.text.len());
        if self.insert_text(range, text) || had_mark {
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_field.is_some() {
            self.ime_marked_utf16 = text.encode_utf16().count();
            cx.notify();
        } else if self.ime_marked_utf16 != 0 {
            self.ime_marked_utf16 = 0;
            cx.notify();
        }
    }

    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if let Some((from, line)) = self.drawn.borrow().as_ref() {
            return Some(Bounds::new(
                point(from.x + line.x_for_index(self.edit.caret), from.y),
                size(px(1.), px(14.)),
            ));
        }
        Some(Bounds::new(element_bounds.origin, size(px(1.), px(18.))))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

fn parse_f64_opt(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn fmt_ohm(v: f64) -> String {
    if v >= 1_000_000.0 {
        format!("{:.3} MΩ", v / 1_000_000.0)
    } else if v >= 1_000.0 {
        format!("{:.3} kΩ", v / 1_000.0)
    } else if v < 0.01 {
        format!("{:.3} mΩ", v * 1_000.0)
    } else {
        format!("{:.3} Ω", v)
    }
}

impl Render for PcbCalculatorView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        // A button may have set the field that is being typed in.
        if let Some(field) = self.active_field {
            let now = self.field_mut(field).clone();
            if now != self.edit.text {
                self.open(field);
            }
        }
        let active_field = self.active_field;
        let (edit, drawn) = (self.edit.clone(), self.drawn.clone());
        let order = RefCell::new(vec![]);
        let ime_focus_base = self.focus.clone();
        let ime_entity_base = cx.entity();

        let input_row = |id_tag: &'static str,
                         field: FieldId,
                         label: &'static str,
                         val: &str,
                         unit: &'static str,
                         cx: &mut Context<Self>| {
            order.borrow_mut().push((field, unit));
            let editing = active_field == Some(field);
            // While it is typed in, the text is drawn with its caret and selection below. This keeps its height.
            let shown = if editing { "\u{a0}".to_owned() } else { val.to_owned() };
            let (edit, drawn) = (edit.clone(), drawn.clone());
            let ime_focus = ime_focus_base.clone();
            let ime_entity = ime_entity_base.clone();
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().text_size(px(11.)).text_color(t.dim()).child(label))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .id(id_tag)
                                .relative()
                                .w(px(110.))
                                .px_2()
                                .py(px(3.))
                                .cursor_text()
                                .bg(t.bg())
                                .border_1()
                                .border_color(if editing { t.accent() } else { t.line() })
                                .text_size(px(11.))
                                .text_color(t.text())
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(SharedString::from(shown))
                                .when(editing, |d| {
                                    d.child(
                                        gpui::canvas(
                                            |_, _, _| {},
                                            move |bounds, _, window, cx| {
                                                edit.draw_edit(bounds, &t, &drawn, window, cx);
                                                window.handle_input(
                                                    &ime_focus,
                                                    ElementInputHandler::new(bounds, ime_entity.clone()),
                                                    cx,
                                                );
                                            },
                                        )
                                        .absolute()
                                        .inset_0(),
                                    )
                                })
                                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.press(field, e, window, cx)))
                                .on_mouse_move(cx.listener(move |this, e, window, cx| this.pull(field, e, window, cx))),
                        )
                        .child(
                            div()
                                .w(px(36.))
                                .text_size(px(10.))
                                .text_color(t.faint())
                                .child(unit),
                        ),
                )
        };

        let result_row = |label: &'static str, val: String| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .py(px(2.))
                .border_b_1()
                .border_color(t.line())
                .child(div().text_size(px(11.)).text_color(t.dim()).child(label))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(t.accent())
                        .child(SharedString::from(val)),
                )
        };

        let body = match self.tab {
            CalcTab::TrackWidth => {
                let res = (|| {
                    solve_track_width(
                        parse_f64_opt(&self.tw_current)?,
                        parse_f64_opt(&self.tw_delta_t)?,
                        parse_f64_opt(&self.tw_length)?,
                        parse_f64_opt(&self.tw_ext_th)?,
                        parse_f64_opt(&self.tw_int_th)?,
                    )
                })();
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(input_row("tw-i", FieldId::TwCurrent, "Current", &self.tw_current, "A", cx))
                    .child(input_row("tw-dt", FieldId::TwDeltaT, "Temp rise (ΔT)", &self.tw_delta_t, "°C", cx))
                    .child(input_row("tw-len", FieldId::TwLength, "Track length", &self.tw_length, "mm", cx))
                    .child(input_row("tw-eth", FieldId::TwExtTh, "External copper", &self.tw_ext_th, "mm", cx))
                    .child(input_row("tw-ith", FieldId::TwIntTh, "Internal copper", &self.tw_int_th, "mm", cx))
                    .child(div().h(px(6.)))
                    .when_some(res, |d, r| {
                        d.child(result_row("External width", format!("{:.3} mm ({:.1} mil)", r.ext_width_mm, r.ext_width_mm / MIL_IN_MM)))
                            .child(result_row("External resistance", fmt_ohm(r.ext_resistance_ohm)))
                            .child(result_row("External drop / power", format!("{:.3} V · {:.3} W", r.ext_vdrop_v, r.ext_power_w)))
                            .child(result_row("Internal width", format!("{:.3} mm ({:.1} mil)", r.int_width_mm, r.int_width_mm / MIL_IN_MM)))
                            .child(result_row("Internal resistance", fmt_ohm(r.int_resistance_ohm)))
                            .child(result_row("Internal drop / power", format!("{:.3} V · {:.3} W", r.int_vdrop_v, r.int_power_w)))
                    })
                    .when(res.is_none(), |d| {
                        d.child(div().text_size(px(11.)).text_color(t.warn()).child("Enter positive current, copper thickness, and ΔT"))
                    })
            }
            CalcTab::Transline => {
                let kind = self.tl_kind;
                let selector = div().flex().flex_wrap().gap_1().children(TranslineKind::ALL.iter().copied().map(|k| {
                    let sel = kind == k;
                    div()
                        .id(("tl-kind", k as usize))
                        .px_2()
                        .py(px(3.))
                        .cursor_pointer()
                        .bg(if sel { t.active() } else { t.raise() })
                        .border_1()
                        .border_color(if sel { t.accent() } else { t.line() })
                        .text_size(px(10.))
                        .child(k.label())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tl_kind = k;
                            cx.notify();
                        }))
                }));
                match kind {
                    TranslineKind::Microstrip | TranslineKind::Stripline => {
                        let is_ms = kind == TranslineKind::Microstrip;
                        let res = (|| {
                            solve_transline(
                                kind,
                                parse_f64_opt(&self.tl_width)?,
                                parse_f64_opt(&self.tl_height)?,
                                parse_f64_opt(&self.tl_thickness)?,
                                parse_f64_opt(&self.tl_er)?,
                                parse_f64_opt(&self.tl_target_z0)?,
                            )
                        })();
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(selector)
                            .child(input_row("tl-w", FieldId::TlWidth, "Trace width (W)", &self.tl_width, "mm", cx))
                            .child(input_row("tl-h", FieldId::TlHeight, if is_ms { "Dielectric height (H)" } else { "Plane spacing (B)" }, &self.tl_height, "mm", cx))
                            .child(input_row("tl-t", FieldId::TlThickness, "Copper thickness (T)", &self.tl_thickness, "mm", cx))
                            .child(input_row("tl-er", FieldId::TlEr, "Dielectric εr", &self.tl_er, "", cx))
                            .child(input_row("tl-z0", FieldId::TlTargetZ0, "Target Z0", &self.tl_target_z0, "Ω", cx))
                            .child(div().h(px(6.)))
                            .when_some(res, |d, r| {
                                d.child(result_row("Characteristic Z0", format!("{:.2} Ω", r.z0_ohm)))
                                    .child(result_row("Effective εr", format!("{:.3}", r.er_eff)))
                                    .child(result_row("Propagation delay", format!("{:.2} ps/mm", r.delay_ps_per_mm)))
                                    .child(result_row(
                                        "Width for target Z0",
                                        r.width_for_target_z0_mm
                                            .map(|w| format!("{w:.4} mm ({:.2} mil)", w / MIL_IN_MM))
                                            .unwrap_or_else(|| "Out of range".into()),
                                    ))
                            })
                            .when(res.is_none(), |d| {
                                d.child(div().text_size(px(11.)).text_color(t.warn()).child("Invalid transmission line geometry or εr < 1"))
                            })
                    }
                    TranslineKind::CoupledMicrostrip | TranslineKind::CoupledStripline => {
                        let is_sl = kind == TranslineKind::CoupledStripline;
                        let res = (|| {
                            solve_coupled_line(
                                is_sl,
                                parse_f64_opt(&self.tl_width)?,
                                parse_f64_opt(&self.tl_gap)?,
                                parse_f64_opt(&self.tl_height)?,
                                parse_f64_opt(&self.tl_thickness)?,
                                parse_f64_opt(&self.tl_er)?,
                                parse_f64_opt(&self.tl_target_z0)?,
                            )
                        })();
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(selector)
                            .child(input_row("tl-w", FieldId::TlWidth, "Trace width (W)", &self.tl_width, "mm", cx))
                            .child(input_row("tl-gap", FieldId::TlGap, "Pair spacing (S)", &self.tl_gap, "mm", cx))
                            .child(input_row(
                                "tl-h",
                                FieldId::TlHeight,
                                if is_sl { "Plane spacing (B)" } else { "Dielectric height (H)" },
                                &self.tl_height,
                                "mm",
                                cx,
                            ))
                            .child(input_row("tl-t", FieldId::TlThickness, "Copper thickness (T)", &self.tl_thickness, "mm", cx))
                            .child(input_row("tl-er", FieldId::TlEr, "Dielectric εr", &self.tl_er, "", cx))
                            .child(input_row("tl-z0", FieldId::TlTargetZ0, "Target Zdiff", &self.tl_target_z0, "Ω", cx))
                            .child(div().h(px(6.)))
                            .when_some(res, |d, r| {
                                d.child(result_row("Differential Zdiff", format!("{:.2} Ω", r.z_diff_ohm)))
                                    .child(result_row("Common-mode Zcomm", format!("{:.2} Ω", r.z_comm_ohm)))
                                    .child(result_row("Even / Odd Z0", format!("{:.2} Ω / {:.2} Ω", r.z0_even_ohm, r.z0_odd_ohm)))
                                    .child(result_row("Coupling factor k", format!("{:.4}", r.coupling_k)))
                                    .child(result_row("Eff. εr (even / odd)", format!("{:.3} / {:.3}", r.er_eff_even, r.er_eff_odd)))
                                    .child(result_row(
                                        "Delay (even / odd)",
                                        format!("{:.2} / {:.2} ps/mm", r.delay_even_ps_per_mm, r.delay_odd_ps_per_mm),
                                    ))
                                    .child(result_row(
                                        "Width for target Zdiff",
                                        r.width_for_target_zdiff_mm
                                            .map(|w| format!("{w:.4} mm ({:.2} mil)", w / MIL_IN_MM))
                                            .unwrap_or_else(|| "Out of range".into()),
                                    ))
                            })
                            .when(res.is_none(), |d| {
                                d.child(div().text_size(px(11.)).text_color(t.warn()).child("Invalid coupled-line geometry or εr < 1"))
                            })
                    }
                    TranslineKind::Cpw | TranslineKind::Cpwg => {
                        let back_metal = kind == TranslineKind::Cpwg;
                        let res = (|| {
                            let w = parse_f64_opt(&self.tl_width)?;
                            let gap = parse_f64_opt(&self.tl_gap)?;
                            let h = parse_f64_opt(&self.tl_height)?;
                            let th = parse_f64_opt(&self.tl_thickness)?;
                            let er = parse_f64_opt(&self.tl_er)?;
                            let tz = parse_f64_opt(&self.tl_target_z0)?;
                            let (z0, er_eff) = coplanar_z0(w, gap, h, th, er, back_metal)?;
                            Some(TranslineResult {
                                z0_ohm: z0,
                                er_eff,
                                delay_ps_per_mm: er_eff.sqrt() / SPEED_OF_LIGHT_MM_PER_PS,
                                width_for_target_z0_mm: solve_coplanar_width(tz, gap, h, th, er, back_metal),
                            })
                        })();
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(selector)
                            .child(input_row("tl-w", FieldId::TlWidth, "Center strip width (W)", &self.tl_width, "mm", cx))
                            .child(input_row("tl-gap", FieldId::TlGap, "Ground gap (S)", &self.tl_gap, "mm", cx))
                            .child(input_row("tl-h", FieldId::TlHeight, "Substrate height (H)", &self.tl_height, "mm", cx))
                            .child(input_row("tl-t", FieldId::TlThickness, "Copper thickness (T)", &self.tl_thickness, "mm", cx))
                            .child(input_row("tl-er", FieldId::TlEr, "Dielectric εr", &self.tl_er, "", cx))
                            .child(input_row("tl-z0", FieldId::TlTargetZ0, "Target Z0", &self.tl_target_z0, "Ω", cx))
                            .child(div().h(px(6.)))
                            .when_some(res, |d, r| {
                                d.child(result_row("Characteristic Z0", format!("{:.2} Ω", r.z0_ohm)))
                                    .child(result_row("Effective εr", format!("{:.3}", r.er_eff)))
                                    .child(result_row("Propagation delay", format!("{:.2} ps/mm", r.delay_ps_per_mm)))
                                    .child(result_row(
                                        "Width for target Z0",
                                        r.width_for_target_z0_mm
                                            .map(|w| format!("{w:.4} mm ({:.2} mil)", w / MIL_IN_MM))
                                            .unwrap_or_else(|| "Out of range".into()),
                                    ))
                            })
                            .when(res.is_none(), |d| {
                                d.child(div().text_size(px(11.)).text_color(t.warn()).child("Invalid CPW geometry (check gap vs thickness and εr >= 1)"))
                            })
                    }
                    TranslineKind::Coax => {
                        let res = (|| {
                            solve_coax(
                                parse_f64_opt(&self.tl_din)?,
                                parse_f64_opt(&self.tl_dout)?,
                                parse_f64_opt(&self.tl_er)?,
                                parse_f64_opt(&self.tl_target_z0)?,
                            )
                        })();
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(selector)
                            .child(input_row("tl-din", FieldId::TlDin, "Inner diameter (Din)", &self.tl_din, "mm", cx))
                            .child(input_row("tl-dout", FieldId::TlDout, "Outer shield ID (Dout)", &self.tl_dout, "mm", cx))
                            .child(input_row("tl-er", FieldId::TlEr, "Dielectric εr", &self.tl_er, "", cx))
                            .child(input_row("tl-z0", FieldId::TlTargetZ0, "Target Z0", &self.tl_target_z0, "Ω", cx))
                            .child(div().h(px(6.)))
                            .when_some(res, |d, r| {
                                d.child(result_row("Characteristic Z0", format!("{:.2} Ω", r.z0_ohm)))
                                    .child(result_row("Effective εr", format!("{:.3}", r.er_eff)))
                                    .child(result_row("Propagation delay", format!("{:.2} ps/mm", r.delay_ps_per_mm)))
                                    .child(result_row("TE11 cutoff freq", format!("{:.2} GHz", r.te11_cutoff_ghz)))
                                    .child(result_row(
                                        "Dout for target Z0",
                                        r.dout_for_target_z0_mm
                                            .map(|v| format!("{v:.4} mm"))
                                            .unwrap_or_else(|| "Out of range".into()),
                                    ))
                            })
                            .when(res.is_none(), |d| {
                                d.child(div().text_size(px(11.)).text_color(t.warn()).child("Require Dout > Din > 0 and εr >= 1"))
                            })
                    }
                    TranslineKind::TwistedPair => {
                        let res = (|| {
                            solve_twisted_pair(
                                parse_f64_opt(&self.tl_din)?,
                                parse_f64_opt(&self.tl_dout)?,
                                parse_f64_opt(&self.tl_twists)?,
                                parse_f64_opt(&self.tl_er)?,
                                parse_f64_opt(&self.tl_er_env)?,
                                parse_f64_opt(&self.tl_target_z0)?,
                            )
                        })();
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(selector)
                            .child(input_row("tl-din", FieldId::TlDin, "Wire diameter (Din)", &self.tl_din, "mm", cx))
                            .child(input_row("tl-dout", FieldId::TlDout, "Insulated OD (Dout)", &self.tl_dout, "mm", cx))
                            .child(input_row("tl-tw", FieldId::TlTwists, "Twist density (T)", &self.tl_twists, "/mm", cx))
                            .child(input_row("tl-er", FieldId::TlEr, "Insulation εr", &self.tl_er, "", cx))
                            .child(input_row("tl-er-env", FieldId::TlErEnv, "Environment εr", &self.tl_er_env, "", cx))
                            .child(input_row("tl-z0", FieldId::TlTargetZ0, "Target Z0", &self.tl_target_z0, "Ω", cx))
                            .child(div().h(px(6.)))
                            .when_some(res, |d, r| {
                                d.child(result_row("Differential Z0", format!("{:.2} Ω", r.z0_ohm)))
                                    .child(result_row("Effective εr", format!("{:.3}", r.er_eff)))
                                    .child(result_row("Propagation delay", format!("{:.2} ps/mm", r.delay_ps_per_mm)))
                                    .child(result_row(
                                        "Din for target Z0",
                                        r.din_for_target_z0_mm
                                            .map(|v| format!("{v:.4} mm"))
                                            .unwrap_or_else(|| "Out of range".into()),
                                    ))
                            })
                            .when(res.is_none(), |d| {
                                d.child(div().text_size(px(11.)).text_color(t.warn()).child("Require Dout > Din > 0, T >= 0, and εr >= 1"))
                            })
                    }
                    TranslineKind::RectWaveguide => {
                        let res = (|| {
                            solve_rect_waveguide(
                                parse_f64_opt(&self.tl_wg_a)?,
                                parse_f64_opt(&self.tl_wg_b)?,
                                parse_f64_opt(&self.tl_wg_freq_ghz)?,
                                parse_f64_opt(&self.tl_er)?,
                                parse_f64_opt(&self.tl_target_z0)?,
                            )
                        })();
                        let res_none = res.is_none();
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(selector)
                            .child(input_row("tl-wga", FieldId::TlWgA, "Broad wall (a)", &self.tl_wg_a, "mm", cx))
                            .child(input_row("tl-wgb", FieldId::TlWgB, "Narrow wall (b)", &self.tl_wg_b, "mm", cx))
                            .child(input_row("tl-wgf", FieldId::TlWgFreqGhz, "Frequency (f)", &self.tl_wg_freq_ghz, "GHz", cx))
                            .child(input_row("tl-er", FieldId::TlEr, "Filling εr", &self.tl_er, "", cx))
                            .child(input_row("tl-z0", FieldId::TlTargetZ0, "Target Z0 (TE10)", &self.tl_target_z0, "Ω", cx))
                            .child(div().h(px(6.)))
                            .when_some(res, |d, r| {
                                d.child(result_row("TE10 cutoff (fc10)", format!("{:.3} GHz", r.fc10_ghz)))
                                    .child(result_row(
                                        "TE10 impedance Z0",
                                        if r.at_cutoff {
                                            "At cutoff (∞ Ω)".into()
                                        } else {
                                            r.z0_ohm
                                                .map(|z| format!("{z:.2} Ω"))
                                                .unwrap_or_else(|| "Below cutoff (evanescent)".into())
                                        },
                                    ))
                                    .child(result_row(
                                        "Guided wavelength λg",
                                        if r.at_cutoff {
                                            "∞".into()
                                        } else {
                                            r.lambda_g_mm
                                                .map(|l| format!("{l:.3} mm"))
                                                .unwrap_or_else(|| "—".into())
                                        },
                                    ))
                                    .when_some(r.alpha_cutoff_db_per_mm, |d, a| {
                                        d.child(result_row("Cutoff attenuation", format!("{a:.3} dB/mm")))
                                    })
                                    .child(result_row("TE modes", r.te_modes))
                                    .child(result_row("TM modes", r.tm_modes))
                                    .child(result_row(
                                        "Broad wall a for target Z0",
                                        r.width_a_for_target_z0_mm
                                            .map(|v| format!("{v:.4} mm"))
                                            .unwrap_or_else(|| "Need Z0 > η/√εr".into()),
                                    ))
                            })
                            .when(res_none, |d| {
                                d.child(div().text_size(px(11.)).text_color(t.warn()).child("Require a > 0, b > 0, f > 0, and εr >= 1"))
                            })
                    }
                }
            }
            CalcTab::ViaSize => {
                let res = (|| {
                    solve_via_size(
                        parse_f64_opt(&self.via_hole)?,
                        parse_f64_opt(&self.via_plate)?,
                        parse_f64_opt(&self.via_len)?,
                        parse_f64_opt(&self.via_pad)?,
                        parse_f64_opt(&self.via_clear)?,
                        parse_f64_opt(&self.via_z0)?,
                        parse_f64_opt(&self.via_current)?,
                        parse_f64_opt(&self.via_er)?,
                        parse_f64_opt(&self.via_delta_t)?,
                        parse_f64_opt(&self.via_rise_ns)?,
                    )
                })();
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(input_row("v-hole", FieldId::ViaHole, "Finished hole", &self.via_hole, "mm", cx))
                    .child(input_row("v-plate", FieldId::ViaPlate, "Plating thickness", &self.via_plate, "mm", cx))
                    .child(input_row("v-len", FieldId::ViaLen, "Via length", &self.via_len, "mm", cx))
                    .child(input_row("v-pad", FieldId::ViaPad, "Pad diameter", &self.via_pad, "mm", cx))
                    .child(input_row("v-clr", FieldId::ViaClear, "Antipad / clearance", &self.via_clear, "mm", cx))
                    .child(input_row("v-z0", FieldId::ViaZ0, "Line Z0", &self.via_z0, "Ω", cx))
                    .child(input_row("v-i", FieldId::ViaCurrent, "Current", &self.via_current, "A", cx))
                    .child(input_row("v-er", FieldId::ViaEr, "Dielectric εr", &self.via_er, "", cx))
                    .child(input_row("v-dt", FieldId::ViaDeltaT, "Temp rise (ΔT)", &self.via_delta_t, "°C", cx))
                    .child(input_row("v-tr", FieldId::ViaRiseNs, "Pulse rise time", &self.via_rise_ns, "ns", cx))
                    .child(div().h(px(4.)))
                    .when_some(res, |d, r| {
                        d.child(result_row("Via DC resistance", fmt_ohm(r.resistance_ohm)))
                            .child(result_row("Estimated ampacity", format!("{:.2} A", r.ampacity_a)))
                            .child(result_row("Thermal resistance", format!("{:.1} °C/W", r.thermal_resistance_c_per_w)))
                            .child(result_row("Inductance / reactance", format!("{:.3} nH · {:.3} Ω", r.inductance_nh, r.reactance_ohm)))
                            .child(result_row(
                                "Capacitance / rise deg.",
                                match (r.capacitance_pf, r.rise_time_deg_ps) {
                                    (Some(c), Some(deg)) => format!("{c:.3} pF · {deg:.2} ps"),
                                    _ => "Clearance <= Pad".into(),
                                },
                            ))
                    })
            }
            CalcTab::Spacing => {
                let parsed = parse_f64_opt(&self.sp_voltage).filter(|&v| v >= 0.0);
                let mut col = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(input_row("sp-v", FieldId::SpVoltage, "Peak working voltage", &self.sp_voltage, "V", cx))
                    .child(div().h(px(4.)));
                if let Some(v) = parsed {
                    let vals = ipc2221_spacing_mm(v);
                    for (label, mm) in IPC2221_LABELS.iter().zip(vals) {
                        col = col.child(result_row(label, format!("{mm:.3} mm ({:.1} mil)", mm / MIL_IN_MM)));
                    }
                } else {
                    col = col.child(
                        div()
                            .text_size(px(11.))
                            .text_color(t.warn())
                            .child("Enter a valid non-negative working voltage (V)"),
                    );
                }
                col
            }
            CalcTab::RegulatorAtten => {
                let reg = (|| {
                    solve_regulator_divider(
                        parse_f64_opt(&self.reg_vref)?,
                        parse_f64_opt(&self.reg_vout)?,
                        self.reg_series,
                    )
                })();
                let att_db_enabled = self.att_kind != AttenuatorKind::Splitter;
                let att_zin_enabled = matches!(self.att_kind, AttenuatorKind::Pi | AttenuatorKind::Tee);
                let att = (|| {
                    let zout = parse_f64_opt(&self.att_zout)?;
                    let zin = if att_zin_enabled { parse_f64_opt(&self.att_zin)? } else { zout };
                    let db = if att_db_enabled { parse_f64_opt(&self.att_db)? } else { 6.0 };
                    solve_attenuator(self.att_kind, db, zin, zout)
                })();
                let locked_row = |label: &'static str, val: String, unit: &'static str| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_size(px(11.)).text_color(t.faint()).child(label))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .w(px(110.))
                                        .px_2()
                                        .py(px(3.))
                                        .bg(t.panel())
                                        .border_1()
                                        .border_color(t.line())
                                        .text_size(px(11.))
                                        .text_color(t.faint())
                                        .child(SharedString::from(val)),
                                )
                                .child(
                                    div()
                                        .w(px(36.))
                                        .text_size(px(10.))
                                        .text_color(t.faint())
                                        .child(unit),
                                ),
                        )
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_size(px(10.)).text_color(t.faint()).child("REGULATOR FEEDBACK DIVIDER (E-SERIES)"))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .children([
                                ("E12", ESeries::E12),
                                ("E24", ESeries::E24),
                                ("E96", ESeries::E96),
                            ].into_iter().map(|(lbl, ser)| {
                                let sel = self.reg_series == ser;
                                div()
                                    .id(lbl)
                                    .px_2()
                                    .py(px(2.))
                                    .cursor_pointer()
                                    .bg(if sel { t.active() } else { t.raise() })
                                    .border_1()
                                    .border_color(if sel { t.accent() } else { t.line() })
                                    .text_size(px(10.))
                                    .child(lbl)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.reg_series = ser;
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(input_row("r-vref", FieldId::RegVref, "Vref", &self.reg_vref, "V", cx))
                    .child(input_row("r-vout", FieldId::RegVout, "Target Vout", &self.reg_vout, "V", cx))
                    .when_some(reg, |d, r| {
                        d.child(result_row("R1 / R2", format!("{} / {}", fmt_ohm(r.r1_ohm), fmt_ohm(r.r2_ohm))))
                            .child(result_row("Actual Vout (error)", format!("{:.4} V ({:+.2}%)", r.vout_actual_v, r.error_pct)))
                    })
                    .child(div().h(px(6.)))
                    .child(div().text_size(px(10.)).text_color(t.faint()).child("RF ATTENUATOR"))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .children([
                                ("Pi", AttenuatorKind::Pi),
                                ("Tee", AttenuatorKind::Tee),
                                ("Bridged-Tee", AttenuatorKind::BridgedTee),
                                ("Splitter", AttenuatorKind::Splitter),
                            ].into_iter().map(|(lbl, kind)| {
                                let sel = self.att_kind == kind;
                                div()
                                    .id(lbl)
                                    .px_2()
                                    .py(px(2.))
                                    .cursor_pointer()
                                    .bg(if sel { t.active() } else { t.raise() })
                                    .border_1()
                                    .border_color(if sel { t.accent() } else { t.line() })
                                    .text_size(px(10.))
                                    .child(lbl)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.att_kind = kind;
                                        if kind == AttenuatorKind::Splitter {
                                            if matches!(this.active_field, Some(FieldId::AttDb | FieldId::AttZin)) {
                                                this.active_field = None;
                                                this.ime_marked_utf16 = 0;
                                            }
                                        } else if kind == AttenuatorKind::BridgedTee {
                                            if this.active_field == Some(FieldId::AttZin) {
                                                this.active_field = None;
                                                this.ime_marked_utf16 = 0;
                                            }
                                        }
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(if att_db_enabled {
                        input_row("a-db", FieldId::AttDb, "Attenuation", &self.att_db, "dB", cx)
                    } else {
                        locked_row("Attenuation (fixed)", "6.0".into(), "dB")
                    })
                    .child(if att_zin_enabled {
                        input_row("a-zin", FieldId::AttZin, "Zin", &self.att_zin, "Ω", cx)
                    } else {
                        locked_row("Zin (= Zout)", self.att_zout.clone(), "Ω")
                    })
                    .child(input_row("a-zout", FieldId::AttZout, "Zout", &self.att_zout, "Ω", cx))
                    .when_some(att, |d, a| {
                        d.child(result_row("R1 / R2", format!("{} / {}", fmt_ohm(a.r1_ohm), fmt_ohm(a.r2_ohm))))
                            .when_some(a.r3_ohm, |d, r3| d.child(result_row("R3", fmt_ohm(r3))))
                    })
            }
            CalcTab::ColorCode => {
                let cc = decode_color_code(
                    self.cc_bands,
                    self.cc_b1,
                    self.cc_b2,
                    self.cc_b3,
                    self.cc_mult,
                    self.cc_tol,
                    self.cc_tcr,
                );
                let smd = decode_smd_resistor_all(&self.smd_code);
                let band_row = |id: &'static str, label: &'static str, band: ColorBand, on_click: Box<dyn Fn(&mut Self, &mut Context<Self>)>| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_size(px(11.)).text_color(t.dim()).child(label))
                        .child(
                            div()
                                .id(id)
                                .w(px(150.))
                                .px_2()
                                .py(px(3.))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap_2()
                                .bg(t.bg())
                                .border_1()
                                .border_color(t.line())
                                .text_size(px(11.))
                                .child(
                                    div()
                                        .w(px(12.))
                                        .h(px(12.))
                                        .bg(gpui::rgb(band.rgb_hex()))
                                        .border_1()
                                        .border_color(t.line()),
                                )
                                .child(band.name())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    on_click(this, cx);
                                    cx.notify();
                                })),
                        )
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_size(px(10.)).text_color(t.faint()).child("AXIAL RESISTOR COLOR CODE (IEC 60062)"))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .children([
                                ("4-Band", BandCount::Four),
                                ("5-Band", BandCount::Five),
                                ("6-Band", BandCount::Six),
                            ].into_iter().map(|(lbl, cnt)| {
                                let sel = self.cc_bands == cnt;
                                div()
                                    .id(lbl)
                                    .px_2()
                                    .py(px(2.))
                                    .cursor_pointer()
                                    .bg(if sel { t.active() } else { t.raise() })
                                    .border_1()
                                    .border_color(if sel { t.accent() } else { t.line() })
                                    .text_size(px(10.))
                                    .child(lbl)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.cc_bands = cnt;
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(band_row("cc-b1", "Band 1 (click to cycle)", self.cc_b1, Box::new(|this, _| {
                        this.cc_b1 = this.cc_b1.next_in(&ColorBand::DIGITS);
                    })))
                    .child(band_row("cc-b2", "Band 2", self.cc_b2, Box::new(|this, _| {
                        this.cc_b2 = this.cc_b2.next_in(&ColorBand::DIGITS);
                    })))
                    .when(self.cc_bands != BandCount::Four, |d| {
                        d.child(band_row("cc-b3", "Band 3", self.cc_b3, Box::new(|this, _| {
                            this.cc_b3 = this.cc_b3.next_in(&ColorBand::DIGITS);
                        })))
                    })
                    .child(band_row("cc-mult", "Multiplier", self.cc_mult, Box::new(|this, _| {
                        this.cc_mult = this.cc_mult.next_in(&ColorBand::MULTIPLIERS);
                    })))
                    .child(band_row("cc-tol", "Tolerance", self.cc_tol, Box::new(|this, _| {
                        this.cc_tol = this.cc_tol.next_in(&ColorBand::TOLERANCES);
                    })))
                    .when(self.cc_bands == BandCount::Six, |d| {
                        d.child(band_row("cc-tcr", "Temp. coeff. (TCR)", self.cc_tcr, Box::new(|this, _| {
                            this.cc_tcr = this.cc_tcr.next_in(&ColorBand::TCRS);
                        })))
                    })
                    .when_some(cc, |d, r| {
                        let summary = match r.tcr_ppm_k {
                            Some(ppm) => format!("{} ±{}% · {} ppm/K", fmt_ohm(r.ohms), r.tolerance_pct, ppm),
                            None => format!("{} ±{}%", fmt_ohm(r.ohms), r.tolerance_pct),
                        };
                        d.child(result_row("Resistance", summary))
                    })
                    .child(div().h(px(6.)))
                    .child(div().text_size(px(10.)).text_color(t.faint()).child("SMD RESISTOR CODE (3/4-DIGIT, R/K/M, EIA-96)"))
                    .child(input_row("smd-code", FieldId::SmdCode, "Marking", &self.smd_code, "", cx))
                    .child(if smd.is_empty() {
                        div()
                            .text_size(px(11.))
                            .text_color(t.warn())
                            .child("Enter 3/4-digit (472, 1001), R/K/M (4R7), or EIA-96 (01C) code")
                    } else {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(smd.into_iter().map(|r| result_row(r.format, fmt_ohm(r.ohms))))
                    })
            }
            CalcTab::BoardClass => {
                let unit_label = if self.bc_mil { "mil" } else { "mm" };
                let fmt_dim = |mm: Option<f64>| match mm {
                    Some(v) if self.bc_mil => format!("{:.1}", v / MIL_IN_MM),
                    Some(v) => format!("{v:.2}"),
                    None => "--".into(),
                };
                let fuse = (|| {
                    solve_fusing_current(
                        parse_f64_opt(&self.fuse_width)?,
                        parse_f64_opt(&self.fuse_thick)?,
                        parse_f64_opt(&self.fuse_ambient)?,
                        parse_f64_opt(&self.fuse_time)?,
                    )
                })();
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_size(px(10.)).text_color(t.faint()).child(format!("PCB BOARD CLASSES ({unit_label})")))
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .children([("mm", false), ("mil", true)].into_iter().map(|(lbl, is_mil)| {
                                        let sel = self.bc_mil == is_mil;
                                        div()
                                            .id(lbl)
                                            .px_2()
                                            .py(px(1.))
                                            .cursor_pointer()
                                            .bg(if sel { t.active() } else { t.raise() })
                                            .border_1()
                                            .border_color(if sel { t.accent() } else { t.line() })
                                            .text_size(px(10.))
                                            .child(lbl)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.bc_mil = is_mil;
                                                cx.notify();
                                            }))
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .text_size(px(10.))
                            .text_color(t.faint())
                            .border_b_1()
                            .border_color(t.line())
                            .pb(px(3.))
                            .child(div().w(px(52.)).child("Class"))
                            .child(div().flex_1().child("Track"))
                            .child(div().flex_1().child("Clear"))
                            .child(div().flex_1().child("Via Δ∅"))
                            .child(div().flex_1().child("Pad(P)"))
                            .child(div().flex_1().child("Pad(NP)")),
                    )
                    .children(BOARD_CLASSES.into_iter().map(|c| {
                        div()
                            .flex()
                            .text_size(px(11.))
                            .py(px(2.))
                            .border_b_1()
                            .border_color(t.line())
                            .child(div().w(px(52.)).text_color(t.dim()).child(format!("Class {}", c.class)))
                            .child(div().flex_1().text_color(t.accent()).child(fmt_dim(Some(c.min_track_mm))))
                            .child(div().flex_1().text_color(t.accent()).child(fmt_dim(Some(c.min_clearance_mm))))
                            .child(div().flex_1().text_color(t.text()).child(fmt_dim(c.via_diam_diff_mm)))
                            .child(div().flex_1().text_color(t.text()).child(fmt_dim(Some(c.pad_diam_diff_plated_mm))))
                            .child(div().flex_1().text_color(t.text()).child(fmt_dim(c.pad_diam_diff_unplated_mm)))
                    }))
                    .child(div().h(px(6.)))
                    .child(div().text_size(px(10.)).text_color(t.faint()).child("COPPER TRACE FUSING CURRENT (ADIABATIC, Tm = 1084 °C)"))
                    .child(input_row("f-w", FieldId::FuseWidth, "Track width", &self.fuse_width, "mm", cx))
                    .child(input_row("f-t", FieldId::FuseThick, "Copper thickness", &self.fuse_thick, "mm", cx))
                    .child(input_row("f-ta", FieldId::FuseAmbient, "Ambient temp.", &self.fuse_ambient, "°C", cx))
                    .child(input_row("f-time", FieldId::FuseTime, "Fusing time", &self.fuse_time, "s", cx))
                    .child(match fuse {
                        Some(r) => div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(result_row("Fusing current", format!("{:.2} A", r.fusing_current_a)))
                            .child(result_row("Cross-section", format!("{:.4} mm²", r.area_mm2)))
                            .when(r.long_time_warning, |d| {
                                d.child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(t.warn())
                                        .child("Current calculation is underestimated due to long fusing time."),
                                )
                            }),
                        None => div()
                            .text_size(px(11.))
                            .text_color(t.warn())
                            .child("Enter positive width, thickness, fusing time, and ambient < 1084 °C"),
                    })
            }
            CalcTab::PthWavelength => {
                let pth = (|| {
                    solve_pth_hole_size(
                        self.pth_shape,
                        self.pth_level,
                        parse_f64_opt(&self.pth_min_x)?,
                        parse_f64_opt(&self.pth_max_x)?,
                        parse_f64_opt(&self.pth_min_y).unwrap_or(0.0),
                        parse_f64_opt(&self.pth_max_y).unwrap_or(0.0),
                        parse_f64_opt(&self.pth_step)?,
                        self.pth_rounding,
                    )
                })();
                let wl = (|| {
                    solve_wavelength(
                        parse_f64_opt(&self.wl_freq_mhz)?,
                        parse_f64_opt(&self.wl_er)?,
                        parse_f64_opt(&self.wl_ur)?,
                    )
                })();
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_size(px(10.)).text_color(t.faint()).child("IPC-2222B PLATED THROUGH-HOLE (PTH) SIZE"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .children([
                                ("Round", PthLeadShape::Round),
                                ("Square", PthLeadShape::Square),
                                ("Rect", PthLeadShape::Rectangular),
                            ].into_iter().map(|(lbl, sh)| {
                                let sel = self.pth_shape == sh;
                                div()
                                    .id(lbl)
                                    .px_2()
                                    .py(px(2.))
                                    .cursor_pointer()
                                    .bg(if sel { t.active() } else { t.raise() })
                                    .border_1()
                                    .border_color(if sel { t.accent() } else { t.line() })
                                    .text_size(px(10.))
                                    .child(lbl)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pth_shape = sh;
                                        cx.notify();
                                    }))
                            }))
                            .children([
                                ("Level A", PthDensityLevel::A),
                                ("Level B", PthDensityLevel::B),
                                ("Level C", PthDensityLevel::C),
                            ].into_iter().map(|(lbl, lvl)| {
                                let sel = self.pth_level == lvl;
                                div()
                                    .id(lbl)
                                    .px_2()
                                    .py(px(2.))
                                    .cursor_pointer()
                                    .bg(if sel { t.active() } else { t.raise() })
                                    .border_1()
                                    .border_color(if sel { t.accent() } else { t.line() })
                                    .text_size(px(10.))
                                    .child(lbl)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pth_level = lvl;
                                        cx.notify();
                                    }))
                            }))
                            .children([
                                ("Nearest", PthRounding::Nearest),
                                ("Round Up", PthRounding::Up),
                            ].into_iter().map(|(lbl, rnd)| {
                                let sel = self.pth_rounding == rnd;
                                div()
                                    .id(lbl)
                                    .px_2()
                                    .py(px(2.))
                                    .cursor_pointer()
                                    .bg(if sel { t.active() } else { t.raise() })
                                    .border_1()
                                    .border_color(if sel { t.accent() } else { t.line() })
                                    .text_size(px(10.))
                                    .child(lbl)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pth_rounding = rnd;
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(input_row("pth-minx", FieldId::PthMinX, "Lead min X / dia", &self.pth_min_x, "mm", cx))
                    .child(input_row("pth-maxx", FieldId::PthMaxX, "Lead max X / dia", &self.pth_max_x, "mm", cx))
                    .when(self.pth_shape == PthLeadShape::Rectangular, |d| {
                        d.child(input_row("pth-miny", FieldId::PthMinY, "Lead min Y", &self.pth_min_y, "mm", cx))
                            .child(input_row("pth-maxy", FieldId::PthMaxY, "Lead max Y", &self.pth_max_y, "mm", cx))
                    })
                    .child(input_row("pth-step", FieldId::PthStep, "Drill rounding step", &self.pth_step, "mm", cx))
                    .child(match pth {
                        Some(r) => div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(result_row("Effective lead Ø", format!("{:.3} .. {:.3} mm", r.lead_min_mm, r.lead_max_mm)))
                            .child(result_row("Allowable hole", format!("{:.3} .. {:.3} mm", r.hole_min_mm, r.hole_max_mm)))
                            .child(result_row("Recommended hole", format!("{:.3} mm ({:.1} mil)", r.recommended_hole_mm, r.recommended_hole_mm / MIL_IN_MM)))
                            .child(result_row("Min pad diameter", format!("{:.3} mm ({:.1} mil)", r.recommended_pad_mm, r.recommended_pad_mm / MIL_IN_MM))),
                        None => div()
                            .text_size(px(11.))
                            .text_color(t.warn())
                            .child("Enter positive lead dimensions (max >= min) and non-negative step"),
                    })
                    .child(div().h(px(6.)))
                    .child(div().text_size(px(10.)).text_color(t.faint()).child("WAVELENGTH & DIELECTRIC VELOCITY"))
                    .child(input_row("wl-f", FieldId::WlFreqMhz, "Frequency", &self.wl_freq_mhz, "MHz", cx))
                    .child(input_row("wl-er", FieldId::WlEr, "Permittivity (εr)", &self.wl_er, "", cx))
                    .child(input_row("wl-ur", FieldId::WlUr, "Permeability (μr)", &self.wl_ur, "", cx))
                    .child(match wl {
                        Some(r) => div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(result_row("Period (T)", format!("{:.4} ns", r.period_ns)))
                            .child(result_row("Vacuum λ0", format!("{:.3} mm", r.lambda_vac_mm)))
                            .child(result_row("Medium λg", format!("{:.3} mm", r.lambda_med_mm)))
                            .child(result_row("Quarter-wave λg/4", format!("{:.3} mm", r.quarter_wave_mm)))
                            .child(result_row("Velocity (vp / c)", format!("{:.3e} m/s ({:.3}c)", r.velocity_m_s, r.velocity_factor))),
                        None => div()
                            .text_size(px(11.))
                            .text_color(t.warn())
                            .child("Enter positive frequency, εr, and μr"),
                    })
            }
            CalcTab::CableGalvanic => {
                let cable = parse_f64_opt(&self.cable_diam_mm)
                    .zip(parse_f64_opt(&self.cable_temp_c))
                    .zip(parse_f64_opt(&self.cable_current_a))
                    .zip(parse_f64_opt(&self.cable_length_m))
                    .zip(parse_f64_opt(&self.cable_density))
                    .and_then(|((((d, tc), i), l), den)| {
                        solve_cable_size(d, tc, i, l, den, self.cable_mat)
                    });
                let galv = solve_galvanic_corrosion(self.galv_a, self.galv_b);
                let awg_idx = self.cable_awg;
                let awg_label = awg_idx.map_or("Custom", |idx| AWG_TABLE[idx].0);
                let (ma_name, ma_sym, ma_v) = GALVANIC_METALS[self.galv_a];
                let (mb_name, mb_sym, mb_v) = GALVANIC_METALS[self.galv_b];
                let n_galv = GALVANIC_METALS.len();
                let n_awg = AWG_TABLE.len();
                let quick_metals: &[usize] = &[3, 12, 15, 19, 23, 25, 13, 31, 4, 35];

                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_size(px(10.)).text_color(t.faint()).child("CABLE SIZE (AWG / SKIN DEPTH / VOLTAGE DROP)"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .children([
                                CableMaterial::Copper,
                                CableMaterial::Aluminum,
                                CableMaterial::Silver,
                                CableMaterial::Gold,
                            ].into_iter().map(|mat| {
                                let sel = self.cable_mat == mat;
                                div()
                                    .id(mat.label())
                                    .px_2()
                                    .py(px(2.))
                                    .cursor_pointer()
                                    .bg(if sel { t.active() } else { t.raise() })
                                    .border_1()
                                    .border_color(if sel { t.accent() } else { t.line() })
                                    .text_size(px(10.))
                                    .child(mat.label())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.cable_mat = mat;
                                        cx.notify();
                                    }))
                            }))
                            .child(
                                div()
                                    .id("cable-awg-prev")
                                    .px_2()
                                    .py(px(2.))
                                    .cursor_pointer()
                                    .bg(t.raise())
                                    .border_1()
                                    .border_color(t.line())
                                    .text_size(px(10.))
                                    .child("<")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = this.cable_awg.map_or(21, |i| i.saturating_sub(1));
                                        this.cable_awg = Some(next);
                                        this.cable_diam_mm = format!("{:.5}", AWG_TABLE[next].1 * 2000.0);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.))
                                    .bg(t.bg())
                                    .border_1()
                                    .border_color(t.line())
                                    .text_size(px(10.))
                                    .text_color(t.text())
                                    .child(awg_label),
                            )
                            .child(
                                div()
                                    .id("cable-awg-next")
                                    .px_2()
                                    .py(px(2.))
                                    .cursor_pointer()
                                    .bg(t.raise())
                                    .border_1()
                                    .border_color(t.line())
                                    .text_size(px(10.))
                                    .child(">")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = this.cable_awg.map_or(21, |i| (i + 1).min(n_awg - 1));
                                        this.cable_awg = Some(next);
                                        this.cable_diam_mm = format!("{:.5}", AWG_TABLE[next].1 * 2000.0);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(input_row("cable-diam", FieldId::CableDiam, "Conductor diameter", &self.cable_diam_mm, "mm", cx))
                    .child(input_row("cable-temp", FieldId::CableTemp, "Conductor temp", &self.cable_temp_c, "°C", cx))
                    .child(input_row("cable-curr", FieldId::CableCurrent, "Current", &self.cable_current_a, "A", cx))
                    .child(input_row("cable-len", FieldId::CableLength, "Length", &self.cable_length_m, "m", cx))
                    .child(input_row("cable-dens", FieldId::CableDensity, "Current density", &self.cable_density, "A/mm²", cx))
                    .child(match cable {
                        Some(r) => {
                            let fmax = if r.max_freq_hz >= 1e6 {
                                format!("{:.3} MHz", r.max_freq_hz / 1e6)
                            } else if r.max_freq_hz >= 1e3 {
                                format!("{:.3} kHz", r.max_freq_hz / 1e3)
                            } else {
                                format!("{:.2} Hz", r.max_freq_hz)
                            };
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(result_row("Cross-section", format!("{:.4} mm²", r.area_mm2)))
                                .child(result_row("Linear resistance", format!("{}/m", fmt_ohm(r.linear_resistance_ohm_per_m))))
                                .child(result_row("Max freq (skin=r)", fmax))
                                .child(result_row("Ampacity", format!("{:.2} A", r.ampacity_a)))
                                .child(result_row("DC resistance", fmt_ohm(r.dc_resistance_ohm)))
                                .child(result_row("Voltage drop", format!("{:.4} V ({:.2} mV)", r.voltage_drop_v, r.voltage_drop_v * 1e3)))
                                .child(result_row("Power loss", format!("{:.4} W ({:.2} mW)", r.power_loss_w, r.power_loss_w * 1e3)))
                        }
                        None => div()
                            .text_size(px(11.))
                            .text_color(t.warn())
                            .child("Enter positive diameter/density, non-negative current/length, and valid temperature"),
                    })
                    .child(div().h(px(6.)))
                    .child(div().text_size(px(10.)).text_color(t.faint()).child("GALVANIC CORROSION (MIL-STD-889D / NASA-STD-6012)"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(div().text_size(px(11.)).text_color(t.dim()).child("Metal A"))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .id("galv-a-prev")
                                            .px_2()
                                            .py(px(2.))
                                            .cursor_pointer()
                                            .bg(t.raise())
                                            .border_1()
                                            .border_color(t.line())
                                            .text_size(px(10.))
                                            .child("<")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.galv_a = (this.galv_a + n_galv - 1) % n_galv;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .px_2()
                                            .py(px(2.))
                                            .bg(t.bg())
                                            .border_1()
                                            .border_color(t.line())
                                            .text_size(px(10.))
                                            .child(format!("{ma_name} ({ma_sym}, {ma_v:+.2} V)")),
                                    )
                                    .child(
                                        div()
                                            .id("galv-a-next")
                                            .px_2()
                                            .py(px(2.))
                                            .cursor_pointer()
                                            .bg(t.raise())
                                            .border_1()
                                            .border_color(t.line())
                                            .text_size(px(10.))
                                            .child(">")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.galv_a = (this.galv_a + 1) % n_galv;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(div().text_size(px(11.)).text_color(t.dim()).child("Metal B"))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .id("galv-b-prev")
                                            .px_2()
                                            .py(px(2.))
                                            .cursor_pointer()
                                            .bg(t.raise())
                                            .border_1()
                                            .border_color(t.line())
                                            .text_size(px(10.))
                                            .child("<")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.galv_b = (this.galv_b + n_galv - 1) % n_galv;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .px_2()
                                            .py(px(2.))
                                            .bg(t.bg())
                                            .border_1()
                                            .border_color(t.line())
                                            .text_size(px(10.))
                                            .child(format!("{mb_name} ({mb_sym}, {mb_v:+.2} V)")),
                                    )
                                    .child(
                                        div()
                                            .id("galv-b-next")
                                            .px_2()
                                            .py(px(2.))
                                            .cursor_pointer()
                                            .bg(t.raise())
                                            .border_1()
                                            .border_color(t.line())
                                            .text_size(px(10.))
                                            .child(">")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.galv_b = (this.galv_b + 1) % n_galv;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .children(quick_metals.iter().copied().map(|idx| {
                                let (_, sym, _) = GALVANIC_METALS[idx];
                                let sel = self.galv_b == idx;
                                div()
                                    .id(("galv-q", idx))
                                    .px(px(5.))
                                    .py(px(2.))
                                    .cursor_pointer()
                                    .bg(if sel { t.active() } else { t.raise() })
                                    .border_1()
                                    .border_color(if sel { t.accent() } else { t.line() })
                                    .text_size(px(9.))
                                    .child(sym)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.galv_b = idx;
                                        cx.notify();
                                    }))
                            })),
                    )
                    .when_some(galv, |d, r| {
                        let col = match r.rating {
                            GalvanicRating::HarshSafe => t.ok(),
                            GalvanicRating::NormalSafe => t.accent(),
                            GalvanicRating::ControlledOnly => t.warn(),
                            GalvanicRating::HighRisk => t.danger(),
                        };
                        let anode_text = match r.anode_idx {
                            Some(i) => format!("{} ({})", GALVANIC_METALS[i].0, GALVANIC_METALS[i].1),
                            None => "None (equal potential)".into(),
                        };
                        d.child(result_row("Potential ΔV", format!("{:.3} V", r.delta_v)))
                            .child(result_row("Anode (corrodes)", anode_text))
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .bg(t.bg())
                                    .border_1()
                                    .border_color(col)
                                    .text_size(px(10.))
                                    .text_color(col)
                                    .child(r.rating.label()),
                            )
                    })
            }
            CalcTab::EseriesRCalc => {
                let cache_key = (
                    self.rcalc_series,
                    self.rcalc_target.clone(),
                    self.rcalc_excl1.clone(),
                    self.rcalc_excl2.clone(),
                );
                let res = if let Some((ref k, ref cached)) = self.rcalc_cache {
                    if *k == cache_key {
                        cached.clone()
                    } else {
                        let computed = self.rcalc_target.trim().parse::<f64>().ok().and_then(|tgt| {
                            let e1 = self.rcalc_excl1.trim().parse::<f64>().ok();
                            let e2 = self.rcalc_excl2.trim().parse::<f64>().ok();
                            solve_resistor_substitution(tgt, e1, e2, self.rcalc_series)
                        });
                        self.rcalc_cache = Some((cache_key, computed.clone()));
                        computed
                    }
                } else {
                    let computed = self.rcalc_target.trim().parse::<f64>().ok().and_then(|tgt| {
                        let e1 = self.rcalc_excl1.trim().parse::<f64>().ok();
                        let e2 = self.rcalc_excl2.trim().parse::<f64>().ok();
                        solve_resistor_substitution(tgt, e1, e2, self.rcalc_series)
                    });
                    self.rcalc_cache = Some((cache_key, computed.clone()));
                    computed
                };
                let disp_values = eseries_values(self.eseries_disp);
                let r_series = self.rcalc_series;
                let e_disp = self.eseries_disp;

                let fmt_sol = |sol: Option<&ResSolution>, target: f64| -> String {
                    match sol {
                        Some(s) => format!(
                            "{}  ({} · {})",
                            s.formula,
                            fmt_ohm(s.value_ohm),
                            format_res_sub_error(s.value_ohm, target)
                        ),
                        None => "Not worth using".into(),
                    }
                };
                let sec_hdr = |label: &'static str| {
                    div().pt_1().text_size(px(10.)).text_color(t.faint()).child(label)
                };

                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(sec_hdr("PARALLEL / SERIES RESISTOR SUBSTITUTION"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .children(RCalcSeries::ALL.iter().copied().map(|s| {
                                let sel = r_series == s;
                                div()
                                    .id(("rcalc-ser", s as usize))
                                    .px_2()
                                    .py(px(3.))
                                    .cursor_pointer()
                                    .bg(if sel { t.active() } else { t.raise() })
                                    .border_1()
                                    .border_color(if sel { t.accent() } else { t.line() })
                                    .text_size(px(10.))
                                    .child(s.label())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.rcalc_series = s;
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(input_row("rcalc-target", FieldId::RCalcTarget, "Required R", &self.rcalc_target, "kΩ", cx))
                    .child(input_row("rcalc-excl1", FieldId::RCalcExcl1, "Exclude 1 (opt)", &self.rcalc_excl1, "kΩ", cx))
                    .child(input_row("rcalc-excl2", FieldId::RCalcExcl2, "Exclude 2 (opt)", &self.rcalc_excl2, "kΩ", cx))
                    .when_some(res.as_ref(), |d, r| {
                        d.child(sec_hdr("COMBINATIONS (10 Ω – 1 MΩ)"))
                            .child(result_row("2 Resistors", fmt_sol(Some(&r.sol_2r), r.target_ohm)))
                            .child(result_row("3 Resistors", fmt_sol(r.sol_3r.as_ref(), r.target_ohm)))
                            .child(result_row("4 Resistors", fmt_sol(r.sol_4r.as_ref(), r.target_ohm)))
                    })
                    .when(res.is_none(), |d| {
                        d.child(
                            div()
                                .text_size(px(11.))
                                .text_color(t.warn())
                                .child("Enter a target resistance between 0.0025 kΩ (2.5 Ω) and 4000 kΩ (4 MΩ)."),
                        )
                    })
                    .child(sec_hdr("E-SERIES STANDARD VALUES (IEC 60063)"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .children(EseriesDisplayKind::ALL.iter().copied().map(|s| {
                                let sel = e_disp == s;
                                div()
                                    .id(("eseries-disp", s as usize))
                                    .px_2()
                                    .py(px(3.))
                                    .cursor_pointer()
                                    .bg(if sel { t.active() } else { t.raise() })
                                    .border_1()
                                    .border_color(if sel { t.accent() } else { t.line() })
                                    .text_size(px(10.))
                                    .child(s.label())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.eseries_disp = s;
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(t.dim())
                            .child(format!(
                                "{} — {} values/decade ({})",
                                e_disp.label(),
                                disp_values.len(),
                                e_disp.tolerance_label()
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .p_2()
                            .bg(t.bg())
                            .border_1()
                            .border_color(t.line())
                            .children(disp_values.into_iter().map(|v| {
                                div()
                                    .w(px(34.))
                                    .py(px(1.))
                                    .text_size(px(10.))
                                    .text_color(t.text())
                                    .child(format!("{v}"))
                            })),
                    )
            }
        };
        self.order = order.into_inner();

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.panel())
            .text_color(t.text())
            .text_size(px(12.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(
                div()
                    .px_3()
                    .py(px(6.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .bg(t.bg())
                    .border_b_1()
                    .border_color(t.line())
                    .child(icon(Icon::Rules).size(px(14.)).text_color(t.accent()))
                    .child("PCB Calculator"),
            )
            .child(
                div()
                    .px_2()
                    .py_1()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .border_b_1()
                    .border_color(t.line())
                    .children(CalcTab::ALL.into_iter().map(|tab| {
                        let selected = self.tab == tab;
                        div()
                            .id(tab.label())
                            .px_2()
                            .py(px(3.))
                            .cursor_pointer()
                            .bg(if selected { t.active() } else { t.raise() })
                            .border_1()
                            .border_color(if selected { t.accent() } else { t.line() })
                            .text_size(px(11.))
                            .text_color(if selected { t.accent() } else { t.dim() })
                            .child(tab.label())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tab = tab;
                                this.active_field = None;
                                this.ime_marked_utf16 = 0;
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div()
                    .id("pcb-calc-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_3()
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_that_does_not_fit_is_refused_whole() {
        assert_eq!(filter_calc_input(FieldId::TwCurrent, "3.5\r\n"), "3.5");
        assert_eq!(filter_calc_input(FieldId::TwCurrent, "-1.2e+3"), "-1.2e+3");
        assert_eq!(filter_calc_input(FieldId::SmdCode, "01C\r\n"), "01C");
        assert_eq!([filter_calc_input(FieldId::TwCurrent, "0,5"), filter_calc_input(FieldId::SmdCode, "01C!")], ["", ""]);
        // The old value stays, and stays selected.
        let mut edit = TextBox::line("1.0".into());
        for text in ["0,5", "500 mA", "\r", "５"] {
            assert!(!put(&mut edit, FieldId::TwCurrent, None, text) && !put(&mut edit, FieldId::TwCurrent, Some(1..2), text));
            assert_eq!((edit.text.as_str(), edit.selected()), ("1.0", 0..3), "{text:?}");
        }
        assert!(!put(&mut edit, FieldId::TwCurrent, None, ""));
        assert!(put(&mut edit, FieldId::TwCurrent, Some(1..3), "") && edit.text == "1");
        assert!(put(&mut edit, FieldId::TwCurrent, Some(0..1), "0.5") && edit.text == "0.5");
    }
    #[test]
    fn a_paste_is_a_value_in_the_unit_of_the_field_or_nothing() {
        let paste = |unit, t| pasted(FieldId::TwCurrent, unit, t);
        assert_eq!(paste("mm", " 10.5 mm\n").as_deref(), Some("10.5"));
        assert_eq!(paste("mm", "10.5mm").as_deref(), Some("10.5"));
        assert_eq!(paste("A", "1e-3").as_deref(), Some("1e-3"));
        assert_eq!(paste("Ω", "50 \u{2126}").as_deref(), Some("50"));
        assert_eq!([paste("A", "500 mA"), paste("A", "10.5 mm"), paste("Ω", "5 kΩ"), paste("V", "5 mV"), paste("s", "5 ms")], [const { None }; 5]);
        assert_eq!([paste("A", "0,5"), paste("A", "1 000"), paste("A", "abc"), paste("A", "A"), paste("A", "")], [const { None }; 5]);
        // 2000 mHz is 2 Hz.
        assert_eq!([pasted(FieldId::WlFreqMhz, "MHz", "2000 MHz").as_deref(), pasted(FieldId::WlFreqMhz, "MHz", "2000 mHz").as_deref()], [Some("2000"), None]);
        assert_eq!(pasted(FieldId::SmdCode, "", "4R7").as_deref(), Some("4R7"));
    }
    #[test]
    fn tab_goes_around_the_fields_of_a_tab() {
        let order = [(FieldId::RegVref, "V"), (FieldId::RegVout, "V"), (FieldId::AttZout, "Ω")];
        assert_eq!(beside(&order, FieldId::RegVref, false), Some(FieldId::RegVout));
        assert_eq!(beside(&order, FieldId::AttZout, false), Some(FieldId::RegVref));
        assert_eq!(beside(&order, FieldId::RegVref, true), Some(FieldId::AttZout));
        assert_eq!(beside(&order, FieldId::WlEr, false), None);
    }
    #[test]
    fn keys_for_the_window_are_left_to_it() {
        assert!(["a", "c", "x", "v", "z", "y"].iter().all(|k| is_editing_key(k)));
        assert!(["s", "w", "tab", "p", "1"].iter().all(|k| !is_editing_key(k)));
    }

    #[test]
    fn ipc2152_track_width_and_current_round_trip_matches_kicad() {
        // 1 A, 1 oz (0.035 mm), dT = 10 C: IPC-2152 Brooks & Adam exact values (~0.277 mm ext, ~0.248 mm int)
        // and both round-trip back to 1.0 A.
        let ext_w = track_width_mm_from_current(1.0, 0.035, 10.0, false).unwrap();
        let int_w = track_width_mm_from_current(1.0, 0.035, 10.0, true).unwrap();
        assert!((ext_w - 0.2774).abs() < 0.002, "unexpected ext width {ext_w}");
        assert!((int_w - 0.2484).abs() < 0.002, "unexpected int width {int_w}");
        let ext_i = track_current_from_width_mm(ext_w, 0.035, 10.0, false).unwrap();
        let int_i = track_current_from_width_mm(int_w, 0.035, 10.0, true).unwrap();
        assert!((ext_i - 1.0).abs() < 1e-9);
        assert!((int_i - 1.0).abs() < 1e-9);

        let r = solve_track_width(1.0, 10.0, 25.4, 0.035, 0.035).unwrap();
        assert!(r.ext_resistance_ohm > 0.0);
        assert!((r.ext_vdrop_v - r.ext_resistance_ohm).abs() < 1e-12);
    }

    #[test]
    fn microstrip_and_stripline_z0_and_width_synthesis_converge() {
        // Forward reference values from compiled KiCad microstrip.cpp (quasistatic, open cover,
        // H=0.2 mm, T=0.035 mm, er=4.5).
        for (w, want_z0, want_er_eff) in [
            (0.020, 130.048_087_676_103, 2.357_234_057_167),
            (0.300, 54.870_275_232_919, 3.089_569_713_464),
            (0.400, 46.725_845_535_188, 3.201_889_181_878),
        ] {
            let (z0, er_eff) = microstrip_z0(w, 0.20, 0.035, 4.5).unwrap();
            assert!((z0 - want_z0).abs() < 1e-6, "w={w}: got z0={z0}, want {want_z0}");
            assert!((er_eff - want_er_eff).abs() < 1e-6, "w={w}: got er_eff={er_eff}, want {want_er_eff}");
        }

        let ms = solve_transline(TranslineKind::Microstrip, 0.35, 0.20, 0.035, 4.5, 50.0).unwrap();
        let w50 = ms.width_for_target_z0_mm.unwrap();
        let (check_z0, _) = microstrip_z0(w50, 0.20, 0.035, 4.5).unwrap();
        assert!((check_z0 - 50.0).abs() < 1e-4, "synthesized microstrip Z0 = {check_z0}");

        let sl = solve_transline(TranslineKind::Stripline, 0.20, 0.60, 0.035, 4.5, 50.0).unwrap();
        let sw50 = sl.width_for_target_z0_mm.unwrap();
        let (scheck_z0, _) = stripline_z0(sw50, 0.60, 0.035, 4.5).unwrap();
        assert!((scheck_z0 - 50.0).abs() < 1e-4, "synthesized stripline Z0 = {scheck_z0}");

        // Invalid / partial numeric strings must return None rather than silently 0.0.
        assert!(parse_f64_opt("600 V").is_none());
        assert!(parse_f64_opt("6e").is_none());
        assert!(parse_f64_opt("").is_none());
        assert_eq!(parse_f64_opt(" 48.0 "), Some(48.0));
    }

    #[test]
    fn via_size_matches_kicad_defaults_and_guards_antipad_under_pad() {
        let v = solve_via_size(0.4, 0.035, 1.6, 0.6, 1.0, 50.0, 1.0, 4.5, 10.0, 1.0).unwrap();
        assert!(v.resistance_ohm > 0.0005 && v.resistance_ohm < 0.002);
        assert!(v.ampacity_a > 1.0 && v.ampacity_a < 5.0);
        assert!(v.inductance_nh > 0.5 && v.inductance_nh < 2.0);
        assert!(v.capacitance_pf.is_some());

        let no_cap = solve_via_size(0.4, 0.035, 1.6, 1.0, 0.8, 50.0, 1.0, 4.5, 10.0, 1.0).unwrap();
        assert!(no_cap.capacitance_pf.is_none());
    }

    #[test]
    fn ipc2221c_spacing_matches_table_and_above_500v_slope() {
        assert_eq!(ipc2221_spacing_mm(12.0)[0], 0.05);
        assert_eq!(ipc2221_spacing_mm(48.0)[1], 0.64);
        // Example from KiCad's panel_electrical_spacing_ipc2221.cpp comment: 600V B1 = 0.25 + 100 * 0.0025 = 0.50 mm.
        let s600 = ipc2221_spacing_mm(600.0);
        assert!((s600[0] - 0.50).abs() < 1e-9);
        assert!((s600[1] - 3.00).abs() < 1e-9);
    }

    #[test]
    fn regulator_divider_and_rf_attenuators_match_kicad_formulas() {
        let reg = solve_regulator_divider(1.25, 3.3, ESeries::E24).unwrap();
        assert!(reg.error_pct.abs() < 0.5, "vout={} err={}%", reg.vout_actual_v, reg.error_pct);

        // 6 dB 50 Ohm Pi attenuator: R1 = R3 ≈ 150.48 Ohm, R2 ≈ 37.35 Ohm.
        let pi = solve_attenuator(AttenuatorKind::Pi, 6.0, 50.0, 50.0).unwrap();
        assert!((pi.r1_ohm - 150.476).abs() < 0.05, "pi R1 = {}", pi.r1_ohm);
        assert!((pi.r2_ohm - 37.352).abs() < 0.05, "pi R2 = {}", pi.r2_ohm);
        assert!((pi.r3_ohm.unwrap() - pi.r1_ohm).abs() < 1e-9);

        // 6 dB 50 Ohm Tee attenuator: R1 = R3 ≈ 16.61 Ohm, R2 ≈ 66.93 Ohm.
        let tee = solve_attenuator(AttenuatorKind::Tee, 6.0, 50.0, 50.0).unwrap();
        assert!((tee.r1_ohm - 16.614).abs() < 0.05, "tee R1 = {}", tee.r1_ohm);
        assert!((tee.r2_ohm - 66.932).abs() < 0.05, "tee R2 = {}", tee.r2_ohm);

        // Resistive splitter: 50 / 3 = 16.667 Ohm.
        let sp = solve_attenuator(AttenuatorKind::Splitter, 6.0, 50.0, 50.0).unwrap();
        assert!((sp.r1_ohm - 50.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn color_code_and_smd_resistor_decoders_match_iec60062() {
        // 4-band Yellow-Violet-Red-Gold = 4.7 kOhm ±5%
        let r4 = decode_color_code(
            BandCount::Four,
            ColorBand::Yellow,
            ColorBand::Violet,
            ColorBand::Black,
            ColorBand::Red,
            ColorBand::Gold,
            ColorBand::Brown,
        )
        .unwrap();
        assert!((r4.ohms - 4_700.0).abs() < 1e-9);
        assert_eq!(r4.tolerance_pct, 5.0);
        assert_eq!(r4.tcr_ppm_k, None);

        // 5-band Brown-Black-Black-Red-Brown = 10.0 kOhm ±1%
        let r5 = decode_color_code(
            BandCount::Five,
            ColorBand::Brown,
            ColorBand::Black,
            ColorBand::Black,
            ColorBand::Red,
            ColorBand::Brown,
            ColorBand::Brown,
        )
        .unwrap();
        assert!((r5.ohms - 10_000.0).abs() < 1e-9);
        assert_eq!(r5.tolerance_pct, 1.0);

        // 6-band Brown-Green-Black-Gold-Blue-Orange = 15.0 Ohm ±0.25% 15 ppm/K
        let r6 = decode_color_code(
            BandCount::Six,
            ColorBand::Brown,
            ColorBand::Green,
            ColorBand::Black,
            ColorBand::Gold,
            ColorBand::Blue,
            ColorBand::Orange,
        )
        .unwrap();
        assert!((r6.ohms - 15.0).abs() < 1e-9);
        assert_eq!(r6.tolerance_pct, 0.25);
        assert_eq!(r6.tcr_ppm_k, Some(15));

        // SMD 3-digit, 4-digit, R/K/M, jumper, and EIA-96
        assert!((decode_smd_resistor("472").unwrap().ohms - 4_700.0).abs() < 1e-9);
        assert!((decode_smd_resistor("1001").unwrap().ohms - 1_000.0).abs() < 1e-9);
        assert!((decode_smd_resistor("4R7").unwrap().ohms - 4.7).abs() < 1e-9);
        assert!((decode_smd_resistor("R010").unwrap().ohms - 0.01).abs() < 1e-9);
        assert!((decode_smd_resistor("4K7").unwrap().ohms - 4_700.0).abs() < 1e-9);
        assert!((decode_smd_resistor("000").unwrap().ohms - 0.0).abs() < 1e-9);
        assert!((decode_smd_resistor("01C").unwrap().ohms - 10_000.0).abs() < 1e-9);
        assert!((decode_smd_resistor("68X").unwrap().ohms - 49.9).abs() < 1e-9);
        assert!((decode_smd_resistor("01Y").unwrap().ohms - 1.0).abs() < 1e-9);
        assert!(decode_smd_resistor("99C").is_none());
        assert!(decode_smd_resistor("4R7R").is_none());

        // Ambiguous 01R..96R markings return both EIA-96 (×0.01) and R-decimal readings.
        let r47 = decode_smd_resistor_all("47R");
        assert_eq!(r47.len(), 2);
        assert_eq!(r47[0].format, "EIA-96 (1%)");
        assert!((r47[0].ohms - 3.01).abs() < 1e-9);
        assert_eq!(r47[1].format, "R-decimal");
        assert!((r47[1].ohms - 47.0).abs() < 1e-9);

        let r68 = decode_smd_resistor_all("68R");
        assert_eq!(r68.len(), 2);
        assert!((r68[0].ohms - 4.99).abs() < 1e-9);
        assert!((r68[1].ohms - 68.0).abs() < 1e-9);

        // Single-reading controls
        assert_eq!(decode_smd_resistor_all("4R7").len(), 1);
        assert_eq!(decode_smd_resistor_all("47Y").len(), 1);
        assert_eq!(decode_smd_resistor_all("68Y").len(), 1);
        assert_eq!(decode_smd_resistor_all("68R0").len(), 1);
        assert_eq!(decode_smd_resistor_all("97R").len(), 1);
        assert!((decode_smd_resistor_all("97R")[0].ohms - 97.0).abs() < 1e-9);
    }

    #[test]
    fn board_classes_and_fusing_current_match_kicad() {
        assert_eq!(BOARD_CLASSES.len(), 6);
        assert_eq!(BOARD_CLASSES[0].min_track_mm, 0.80);
        assert_eq!(BOARD_CLASSES[0].via_diam_diff_mm, None);
        assert_eq!(BOARD_CLASSES[5].min_track_mm, 0.12);
        assert_eq!(BOARD_CLASSES[5].via_diam_diff_mm, Some(0.20));

        // KiCad panel_fusing_current.cpp defaults: W=0.1 mm, T=0.035 mm, Ta=25 C, t=0.01 s -> 11.21922 A
        let f = solve_fusing_current(0.1, 0.035, 25.0, 0.01).unwrap();
        assert!((f.fusing_current_a - 11.219_221_9).abs() < 1e-4, "got {}", f.fusing_current_a);
        assert!(!f.long_time_warning);

        // Long fusing time (10 s) triggers KiCad's radiative underestimation warning.
        let slow = solve_fusing_current(0.1, 0.035, 25.0, 10.0).unwrap();
        assert!(slow.long_time_warning);
        assert!(solve_fusing_current(0.1, 0.035, 1100.0, 0.01).is_none());
    }

    #[test]
    fn ipc2222b_pth_size_and_wavelength_match_kicad() {
        // Round lead 0.55..0.65 mm, Level B (+0.20 / +0.70): hole_min=0.85, hole_max=1.25, mid=1.05
        let b = solve_pth_hole_size(
            PthLeadShape::Round,
            PthDensityLevel::B,
            0.55,
            0.65,
            0.0,
            0.0,
            0.05,
            PthRounding::Nearest,
        )
        .unwrap();
        assert!((b.hole_min_mm - 0.85).abs() < 1e-6);
        assert!((b.hole_max_mm - 1.25).abs() < 1e-6);
        assert!((b.recommended_hole_mm - 1.05).abs() < 1e-6);

        // Square 0.64 mm pin (0.025" header): effective diagonal = 0.64 * sqrt(2) = 0.905097 mm
        // Level A (+0.25): hole_min = 1.155097 mm; Level C (+0.15): hole_min = 1.055097 mm
        let sq_a = solve_pth_hole_size(
            PthLeadShape::Square,
            PthDensityLevel::A,
            0.64,
            0.64,
            0.0,
            0.0,
            0.05,
            PthRounding::Up,
        )
        .unwrap();
        assert!((sq_a.lead_max_mm - 0.64_f64.hypot(0.64)).abs() < 1e-5);
        assert!(sq_a.recommended_hole_mm >= sq_a.hole_min_mm);

        // Rectangular 0.4 x 0.8 mm lead: diagonal = hypot(0.4, 0.8) = 0.894427 mm
        let rect_c = solve_pth_hole_size(
            PthLeadShape::Rectangular,
            PthDensityLevel::C,
            0.4,
            0.4,
            0.8,
            0.8,
            0.05,
            PthRounding::Nearest,
        )
        .unwrap();
        assert!((rect_c.lead_max_mm - 0.4_f64.hypot(0.8)).abs() < 1e-5);
        assert!((rect_c.hole_min_mm - (rect_c.lead_max_mm + 0.15)).abs() < 1e-5);
        assert!(solve_pth_hole_size(PthLeadShape::Round, PthDensityLevel::B, 0.7, 0.5, 0.0, 0.0, 0.05, PthRounding::Nearest).is_none());

        // Wavelength at 1000 MHz, er = 4.0, ur = 1.0 -> vf = 0.5, lambda_vac = 299.792458 mm, lambda_med = 149.896229 mm
        let wl = solve_wavelength(1000.0, 4.0, 1.0).unwrap();
        assert!((wl.period_ns - 1.0).abs() < 1e-9);
        assert!((wl.velocity_factor - 0.5).abs() < 1e-9);
        assert!((wl.lambda_vac_mm - 299.792_458).abs() < 1e-6);
        assert!((wl.lambda_med_mm - 149.896_229).abs() < 1e-6);
        assert!((wl.quarter_wave_mm - 37.474_057).abs() < 1e-5);
        assert!(solve_wavelength(0.0, 4.0, 1.0).is_none());
    }

    #[test]
    fn cable_size_and_galvanic_corrosion_match_kicad_formulas() {
        // AWG18 Copper (r = 0.51181 mm, d = 1.02362 mm), 20 °C, 1 A, 1 m, 3 A/mm²
        assert_eq!(AWG_TABLE.len(), 34);
        assert_eq!(AWG_TABLE[21].0, "AWG18");
        let d_mm = AWG_TABLE[21].1 * 2000.0;
        let cu = solve_cable_size(d_mm, 20.0, 1.0, 1.0, 3.0, CableMaterial::Copper).unwrap();
        let expected_area = std::f64::consts::PI * 0.51181_f64.powi(2);
        assert!((cu.area_mm2 - expected_area).abs() < 1e-6);
        assert!((cu.linear_resistance_ohm_per_m - 1.72e-8 / (expected_area * 1e-6)).abs() < 1e-6);
        assert!((cu.ampacity_a - expected_area * 3.0).abs() < 1e-6);
        assert!((cu.voltage_drop_v - cu.dc_resistance_ohm).abs() < 1e-9);
        assert!((cu.power_loss_w - cu.dc_resistance_ohm).abs() < 1e-9);
        // At 70 °C (+50 °C), resistivity increases by 1 + 3.93e-3 * 50 = 1.1965x
        let hot = solve_cable_size(d_mm, 70.0, 2.0, 2.0, 3.0, CableMaterial::Copper).unwrap();
        assert!((hot.resistivity_ohm_m / cu.resistivity_ohm_m - 1.1965).abs() < 1e-6);
        assert!((hot.power_loss_w - hot.dc_resistance_ohm * 4.0).abs() < 1e-9);
        // Reject invalid inputs (zero diameter or physically invalid sub-zero resistivity)
        assert!(solve_cable_size(0.0, 20.0, 1.0, 1.0, 3.0, CableMaterial::Copper).is_none());
        assert!(solve_cable_size(1.0, -300.0, 1.0, 1.0, 3.0, CableMaterial::Copper).is_none());

        // Galvanic corrosion table (KiCad MIL-STD-889D / NASA-STD-6012)
        assert_eq!(GALVANIC_METALS[15].0, "Copper");
        assert_eq!(GALVANIC_METALS[12].1, "ENIG");
        let cu_enig = solve_galvanic_corrosion(15, 12).unwrap();
        assert!((cu_enig.delta_v - 0.15).abs() < 1e-9);
        assert_eq!(cu_enig.rating, GalvanicRating::HarshSafe);
        assert_eq!(cu_enig.anode_idx, Some(15)); // Copper (0.00) is anodic to ENIG (-0.15)

        // Gold (-0.44 V) vs Tin (+0.23 V) -> ΔV = 0.67 V, HighRisk, Tin corrodes
        let au_sn = solve_galvanic_corrosion(3, 25).unwrap();
        assert!((au_sn.delta_v - 0.67).abs() < 1e-9);
        assert_eq!(au_sn.rating, GalvanicRating::HighRisk);
        assert_eq!(au_sn.anode_idx, Some(25));

        // Identical metals -> ΔV = 0, no anode
        let same = solve_galvanic_corrosion(15, 15).unwrap();
        assert_eq!(same.delta_v, 0.0);
        assert_eq!(same.anode_idx, None);
    }

    #[test]
    fn eseries_tables_and_resistor_substitution_match_kicad() {
        // IEC 60063 E-series value counts and endpoints
        assert_eq!(eseries_values(EseriesDisplayKind::E1), vec![100]);
        assert_eq!(eseries_values(EseriesDisplayKind::E3), vec![100, 220, 470]);
        assert_eq!(eseries_values(EseriesDisplayKind::E6), vec![100, 150, 220, 330, 470, 680]);
        assert_eq!(eseries_values(EseriesDisplayKind::E12).len(), 12);
        assert_eq!(eseries_values(EseriesDisplayKind::E24).len(), 24);
        assert_eq!(eseries_values(EseriesDisplayKind::E48).len(), 48);
        assert_eq!(eseries_values(EseriesDisplayKind::E96).len(), 96);
        assert_eq!(eseries_values(EseriesDisplayKind::E192).len(), 192);
        assert_eq!(*eseries_values(EseriesDisplayKind::E192).last().unwrap(), 988);

        // Exact 2R match: 5 kΩ in E6 -> 10K | 10K, so 3R and 4R are None ("Not worth using")
        let exact_5k = solve_resistor_substitution(5.0, None, None, RCalcSeries::E6).unwrap();
        assert!((exact_5k.sol_2r.value_ohm - 5000.0).abs() < 1e-9);
        assert_eq!(exact_5k.sol_2r.formula, "10K | 10K");
        assert_eq!(format_res_sub_error(exact_5k.sol_2r.value_ohm, exact_5k.target_ohm), "Exact");
        assert!(exact_5k.sol_3r.is_none());
        assert!(exact_5k.sol_4r.is_none());

        // Excluding 10 kΩ forces an alternative combination (10K must not appear in parts)
        let excl_5k = solve_resistor_substitution(5.0, Some(10.0), None, RCalcSeries::E6).unwrap();
        assert!(!excl_5k.sol_2r.parts.iter().any(|&p| (p - 10_000.0).abs() < 1e-6));

        // Self-exclusion: 10 kΩ is in E6, so KiCad excludes 10K itself when finding replacements
        let self_10k = solve_resistor_substitution(10.0, None, None, RCalcSeries::E6).unwrap();
        assert!(!self_10k.sol_2r.parts.iter().any(|&p| (p - 10_000.0).abs() < 1e-6));

        // Non-exact 3.5 kΩ in E12 & E24: each additional resistor keeps or improves error
        for series in [RCalcSeries::E6, RCalcSeries::E12, RCalcSeries::E24] {
            let r = solve_resistor_substitution(3.5, None, None, series).unwrap();
            let err2 = (r.sol_2r.value_ohm - 3500.0).abs();
            if let Some(ref s3) = r.sol_3r {
                let err3 = (s3.value_ohm - 3500.0).abs();
                assert!(err3 <= err2 + 1e-9);
                if let Some(ref s4) = r.sol_4r {
                    let err4 = (s4.value_ohm - 3500.0).abs();
                    assert!(err4 <= err3 + 1e-9);
                }
            }
        }

        // Range guards: < 2.5 Ω or > 4 MΩ or NaN refused
        assert!(solve_resistor_substitution(0.002, None, None, RCalcSeries::E6).is_none());
        assert!(solve_resistor_substitution(4001.0, None, None, RCalcSeries::E6).is_none());
        assert!(solve_resistor_substitution(f64::NAN, None, None, RCalcSeries::E6).is_none());
    }

    #[test]
    fn cpw_coax_and_twisted_pair_match_kicad_formulas() {
        // Coax RG-58-like PTFE (Din = 0.90 mm, Dout = 2.95 mm, er = 2.1): Z0 ≈ 49.11 Ω
        let coax = solve_coax(0.90, 2.95, 2.1, 50.0).unwrap();
        let expected_z0 = (ZF0_OHM / (2.0 * PI * 2.1_f64.sqrt())) * (2.95_f64 / 0.90).ln();
        assert!((coax.z0_ohm - expected_z0).abs() < 1e-9);
        assert!((coax.z0_ohm - 49.11).abs() < 0.05);
        // Round-trip synthesis of Dout for 50 Ω
        let dout50 = coax.dout_for_target_z0_mm.unwrap();
        let coax50 = solve_coax(0.90, dout50, 2.1, 50.0).unwrap();
        assert!((coax50.z0_ohm - 50.0).abs() < 1e-6);
        // Invalid coax geometry (Dout <= Din)
        assert!(solve_coax(2.0, 2.0, 2.1, 50.0).is_none());

        // Twisted pair (Lefferson 1971): Din = 0.5 mm, Dout = 1.0 mm, T = 0.05/mm, er = 3.0, env = 1.0
        let tp = solve_twisted_pair(0.5, 1.0, 0.05, 3.0, 1.0, 100.0).unwrap();
        assert!(tp.er_eff > 1.5 && tp.er_eff < 3.0);
        assert!(tp.z0_ohm > 100.0 && tp.z0_ohm < 150.0);
        let din100 = tp.din_for_target_z0_mm.unwrap();
        let tp100 = solve_twisted_pair(din100, 1.0, 0.05, 3.0, 1.0, 100.0).unwrap();
        assert!((tp100.z0_ohm - 100.0).abs() < 1e-6);
        assert!(solve_twisted_pair(1.0, 0.9, 0.05, 3.0, 1.0, 100.0).is_none());

        // CPW and CPWG (Ghione & Naldi): grounded CPW has lower Z0 and higher er_eff than air-backed CPW
        let (z_cpw, er_cpw) = coplanar_z0(0.35, 0.20, 0.20, 0.035, 4.5, false).unwrap();
        let (z_cpwg, er_cpwg) = coplanar_z0(0.35, 0.20, 0.20, 0.035, 4.5, true).unwrap();
        assert!(z_cpwg < z_cpw);
        assert!(er_cpwg > er_cpw);
        assert!(z_cpwg > 30.0 && z_cpwg < 65.0);
        // Width synthesis round-trip for 50 Ω CPWG
        let w50 = solve_coplanar_width(50.0, 0.20, 0.20, 0.035, 4.5, true).unwrap();
        let (z_check, _) = coplanar_z0(w50, 0.20, 0.20, 0.035, 4.5, true).unwrap();
        assert!((z_check - 50.0).abs() < 1e-3);
        // Very thin substrate / large ratio does not NaN in CPW sinh branch
        let (z_wide, er_wide) = coplanar_z0(10.0, 2.0, 0.01, 0.0, 4.5, false).unwrap();
        assert!(z_wide.is_finite() && er_wide.is_finite());
        // CPWG cutoff guard: unreachable low target Z0 (5 Ω, 2 Ω) must return None rather than tanh cutoff
        let w50_t0 = solve_coplanar_width(50.0, 0.20, 0.20, 0.0, 4.5, true).unwrap();
        assert!((w50_t0 - 0.353597).abs() < 1e-4);
        assert!(solve_coplanar_width(5.0, 0.20, 0.20, 0.0, 4.5, true).is_none());
        assert!(solve_coplanar_width(2.0, 0.20, 0.20, 0.0, 4.5, true).is_none());
    }

    #[test]
    fn coupled_microstrip_and_stripline_match_textbook_formulas() {
        // Coupled microstrip (FR4 4.5, H = 0.20 mm, T = 0.035 mm, W = 0.25 mm, S = 0.20 mm):
        // Z0e > Z0o, Zdiff = 2*Z0o, Zcomm = Z0e/2, 0 < k < 1, er_eff_even > er_eff_odd
        let cms = solve_coupled_line(false, 0.25, 0.20, 0.20, 0.035, 4.5, 90.0).unwrap();
        assert!(cms.z0_even_ohm > cms.z0_odd_ohm);
        assert!((cms.z_diff_ohm - 2.0 * cms.z0_odd_ohm).abs() < 1e-9);
        assert!((cms.z_comm_ohm - 0.5 * cms.z0_even_ohm).abs() < 1e-9);
        assert!(cms.coupling_k > 0.0 && cms.coupling_k < 1.0);
        assert!(cms.er_eff_even > cms.er_eff_odd);
        // Round-trip width synthesis for 90 Ω USB differential pair
        let w90 = cms.width_for_target_zdiff_mm.unwrap();
        let cms90 = solve_coupled_line(false, w90, 0.20, 0.20, 0.035, 4.5, 90.0).unwrap();
        assert!((cms90.z_diff_ohm - 90.0).abs() < 0.1);

        // Coupled stripline (FR4 4.5, B = 0.50 mm, T = 0.035 mm, W = 0.15 mm):
        // Cohn 1954/1955 with textbook modulus K(k) and centered lineImpedance(H)
        // at S = 0.15 mm (S/T < 5) and S = 0.20 mm (S/T >= 5)
        let csl = solve_coupled_line(true, 0.15, 0.15, 0.50, 0.035, 4.5, 100.0).unwrap();
        assert!((csl.z0_even_ohm - 59.265_639_716).abs() < 1e-6);
        assert!((csl.z0_odd_ohm - 41.134_429_306).abs() < 1e-6);
        assert!((csl.z_diff_ohm - 2.0 * csl.z0_odd_ohm).abs() < 1e-9);
        assert!((csl.er_eff_even - 4.5).abs() < 1e-9);
        let csl_wide = solve_coupled_line(true, 0.15, 0.20, 0.50, 0.035, 4.5, 100.0).unwrap();
        assert!((csl_wide.z0_even_ohm - 57.075_832_026).abs() < 1e-6);
        assert!((csl_wide.z0_odd_ohm - 44.839_081_267).abs() < 1e-6);
        let w100 = csl.width_for_target_zdiff_mm.unwrap();
        let csl100 = solve_coupled_line(true, w100, 0.15, 0.50, 0.035, 4.5, 100.0).unwrap();
        assert!((csl100.z_diff_ohm - 100.0).abs() < 0.1);

        // Zero-thickness coupled stripline branch + unreachable low Zdiff guard
        let csl0 = solve_coupled_line(true, 0.15, 0.15, 0.50, 0.0, 4.5, 5.0).unwrap();
        assert!(csl0.z0_even_ohm > csl0.z0_odd_ohm);
        assert!(csl0.width_for_target_zdiff_mm.is_none());

        // Rectangular waveguide WR-90 (a = 22.86 mm, b = 10.16 mm, er = 1.0):
        // fc10 = c / (2 * 22.86 mm) = 6.557140 GHz; at 10 GHz single-mode H(1,0) propagates
        let wg = solve_rect_waveguide(22.86, 10.16, 10.0, 1.0, 500.0).unwrap();
        assert!(wg.propagating);
        assert!((wg.fc10_ghz - 6.557_140).abs() < 1e-4);
        assert_eq!(wg.te_modes, "H(1,0)");
        assert_eq!(wg.tm_modes, "none");
        let z0 = wg.z0_ohm.unwrap();
        assert!((z0 - 498.97).abs() < 0.1);
        // Round-trip synthesis of broad wall a for 500 Ω
        let a500 = wg.width_a_for_target_z0_mm.unwrap();
        let wg500 = solve_rect_waveguide(a500, 10.16, 10.0, 1.0, 500.0).unwrap();
        assert!((wg500.z0_ohm.unwrap() - 500.0).abs() < 1e-6);
        // Below cutoff (5 GHz < 6.557 GHz) -> evanescent with positive cutoff attenuation
        let ev = solve_rect_waveguide(22.86, 10.16, 5.0, 1.0, 50.0).unwrap();
        assert!(!ev.propagating && !ev.at_cutoff);
        assert!(ev.z0_ohm.is_none());
        assert!(ev.alpha_cutoff_db_per_mm.unwrap() > 0.5);
        assert!(ev.width_a_for_target_z0_mm.is_none()); // 50 Ω < 376.73 Ω

        // Exact cutoff control (a = 1 mm, b = 0.5 mm, er = 1, fc10 = 149.896229 GHz)
        let cut = solve_rect_waveguide(1.0, 0.5, 149.896_229, 1.0, 500.0).unwrap();
        assert!(cut.at_cutoff && !cut.propagating && cut.te_modes == "H(1,0)");
        assert!(cut.z0_ohm.is_none() && cut.lambda_g_mm.is_none() && cut.alpha_cutoff_db_per_mm.is_none());
        let cut_lo = solve_rect_waveguide(1.0, 0.5, 149.896_228_95, 1.0, 500.0).unwrap();
        assert!(cut_lo.at_cutoff && !cut_lo.propagating && cut_lo.te_modes == "H(1,0)");
        let below = solve_rect_waveguide(1.0, 0.5, 149.89, 1.0, 500.0).unwrap();
        assert!(!below.at_cutoff && !below.propagating && below.alpha_cutoff_db_per_mm.unwrap() > 0.0);
        let above = solve_rect_waveguide(1.0, 0.5, 149.90, 1.0, 500.0).unwrap();
        assert!(!above.at_cutoff && above.propagating && above.z0_ohm.unwrap().is_finite());
    }
}
