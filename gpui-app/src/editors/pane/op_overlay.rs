//! Operating Point Voltage & Current canvas overlay (`eeschema.EditorControl.showOperatingPointVoltages`,
//! `eeschema.EditorControl.showOperatingPointCurrents`, `sch_actions.cpp:1564-1576`,
//! `sch_editor_control.cpp:3877`, `eeschema_settings.cpp:225-228`).
//!
//! Pure formatting, SPICE `op_values` classification, and schematic label/symbol placement
//! matching for rendering DC operating-point readouts on the active schematic sheet.

use super::{EditorMode, KicadBloodPane};
use crate::editors::sexpr::{self, Sexpr};
use gpui::{IntoElement, ParentElement, Styled, div, px};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OpKind {
    Voltage,
    Current,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct OpBadge {
    pub kind: OpKind,
    /// Schematic world coordinates in mm.
    pub pos: [f64; 2],
    /// Formatted SI readout (e.g. `"3.30 V"`, `"-5.00 mA"`).
    pub label: String,
}

/// Format an engineering value with an SI prefix and unit (`"V"` or `"A"`), matching KiCad's
/// compact operating-point display (`0 V`, `3.30 V`, `12.5 mA`, `-100 µV`).
pub(super) fn format_si(value: f64, unit: &str) -> String {
    if !value.is_finite() {
        return String::new();
    }
    if value == 0.0 || value.abs() < 1e-18 {
        return format!("0 {unit}");
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let abs = value.abs();
    const PREFIXES: &[(f64, &str)] = &[
        (1e9, "G"),
        (1e6, "M"),
        (1e3, "k"),
        (1.0, ""),
        (1e-3, "m"),
        (1e-6, "µ"),
        (1e-9, "n"),
        (1e-12, "p"),
        (1e-15, "f"),
    ];
    let (scale, prefix) = PREFIXES
        .iter()
        .copied()
        .find(|&(s, _)| abs >= s * 0.999_999)
        .unwrap_or((1e-15, "f"));
    let scaled = abs / scale;
    let num = if scaled >= 100.0 {
        format!("{scaled:.1}")
    } else if scaled >= 10.0 {
        format!("{scaled:.2}")
    } else {
        format!("{scaled:.3}")
    };
    let trimmed = trim_trailing_zeros(&num);
    format!("{sign}{trimmed} {prefix}{unit}")
}

fn trim_trailing_zeros(s: &str) -> &str {
    if !s.contains('.') {
        return s;
    }
    let s = s.trim_end_matches('0');
    s.strip_suffix('.').unwrap_or(s)
}

fn normalize_net_key(raw: &str) -> String {
    let s = raw.trim().trim_matches('"').trim();
    s.trim_start_matches('/').to_ascii_lowercase()
}

/// Classify raw ngspice operating-point `(name, value)` pairs into:
/// - `voltages`: normalized lowercase net name -> volts
/// - `currents`: normalized lowercase component reference -> amps
pub(super) fn classify_op_entries(
    op_values: &[(String, f64)],
) -> (HashMap<String, f64>, HashMap<String, f64>) {
    let mut voltages = HashMap::new();
    let mut currents = HashMap::new();
    for (raw_name, val) in op_values {
        if !val.is_finite() {
            continue;
        }
        let s = raw_name.trim();
        if s.is_empty() {
            continue;
        }
        let lower = s.to_ascii_lowercase();
        // Current forms: `i(v1)`, `v1#branch`, `@r1[i]` / `@d1[id]` / `@q1[ic]`.
        if let Some(inner) = lower.strip_prefix("i(").and_then(|r| r.strip_suffix(')')) {
            let key = inner.trim().trim_matches('"').to_owned();
            if !key.is_empty() {
                currents.entry(key).or_insert(*val);
            }
            continue;
        }
        if let Some(ref_part) = lower.strip_suffix("#branch") {
            let key = ref_part.trim().to_owned();
            if !key.is_empty() {
                currents.entry(key).or_insert(*val);
            }
            continue;
        }
        if let Some(rest) = lower.strip_prefix('@')
            && let Some((dev, param)) = rest.split_once('[')
            && let Some(param) = param.strip_suffix(']')
        {
            if matches!(param, "i" | "id" | "ic" | "ib" | "ie") {
                let key = dev.trim().to_owned();
                if !key.is_empty() {
                    currents.entry(key).or_insert(*val);
                }
            }
            continue;
        }
        // Voltage forms: explicit `v(out)` / `v(/out)` only (rejecting unprefixed simulator
        // metadata like `temp = 27` or `tnom = 27` that `schematic_dialogs.rs` also pushes into
        // `op_values`), skipping ground (`0` / `gnd`, `schematic.cpp:2375-2380`) and differential
        // probes (`v(a,b)`).
        if let Some(inner) = lower.strip_prefix("v(").and_then(|r| r.strip_suffix(')'))
            && !inner.contains(',')
        {
            let key = normalize_net_key(inner);
            if !key.is_empty() && !matches!(key.as_str(), "0" | "gnd") {
                voltages.entry(key).or_insert(*val);
            }
        }
    }
    (voltages, currents)
}

fn symbol_reference(sym: &Sexpr) -> Option<String> {
    for prop in sym.all("property") {
        let (name_idx, val_idx) = if matches!(prop.items().get(1), Some(Sexpr::Atom(a)) if a == "private") {
            (2, 3)
        } else {
            (1, 2)
        };
        let key = prop.items().get(name_idx).map(|n| n.text()).unwrap_or_default();
        if key.eq_ignore_ascii_case("Reference") {
            let val = prop.items().get(val_idx).map(|n| n.text()).unwrap_or_default();
            if !val.is_empty() && !val.starts_with('#') {
                return Some(val);
            }
        }
    }
    None
}

/// Collect operating-point voltage and current badges anchored to labels and symbols in
/// `sheet_text`. Returns empty when both flags are off or `op_values` is empty.
pub(super) fn collect_op_badges(
    sheet_text: &str,
    op_values: &[(String, f64)],
    show_voltages: bool,
    show_currents: bool,
) -> Vec<OpBadge> {
    if (!show_voltages && !show_currents) || op_values.is_empty() {
        return Vec::new();
    }
    let (voltages, currents) = classify_op_entries(op_values);
    if (!show_voltages || voltages.is_empty()) && (!show_currents || currents.is_empty()) {
        return Vec::new();
    }
    let Ok(tree) = sexpr::parse(sheet_text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen_volt_spots: HashSet<(String, i64, i64)> = HashSet::new();
    let mut seen_curr_refs: HashSet<String> = HashSet::new();

    for node in tree.items().iter().skip(1) {
        match node.key() {
            "label" | "global_label" | "hierarchical_label" if show_voltages => {
                let raw = node.arg(0);
                let key = normalize_net_key(&raw);
                if let Some(&v) = voltages.get(&key)
                    && let Some(pos) = node.xy("at")
                {
                    let spot = (key, (pos[0] * 100.0).round() as i64, (pos[1] * 100.0).round() as i64);
                    if seen_volt_spots.insert(spot) {
                        out.push(OpBadge {
                            kind: OpKind::Voltage,
                            pos,
                            label: format_si(v, "V"),
                        });
                    }
                }
            }
            "symbol" if show_currents => {
                if node.get("exclude_from_sim").is_some_and(|e| e.arg(0) == "yes") {
                    continue;
                }
                if let Some(ref_des) = symbol_reference(node) {
                    let key = ref_des.to_ascii_lowercase();
                    if let Some(&amps) = currents.get(&key)
                        && let Some(pos) = node.xy("at")
                        && seen_curr_refs.insert(key)
                    {
                        out.push(OpBadge {
                            kind: OpKind::Current,
                            pos,
                            label: format_si(amps, "A"),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    out
}

impl KicadBloodPane {
    /// Non-interactive DC operating-point voltage/current badges anchored on the active schematic.
    /// Suppressed while a simulation is running, when the active sheet does not match the
    /// completed Operating Point run's root or revision, or when both toggles are off.
    pub(super) fn op_overlay_badges(&mut self) -> Vec<gpui::AnyElement> {
        if self.mode() != EditorMode::Schematic
            || (!self.show_op_voltages && !self.show_op_currents)
            || self.spice_sim.running
        {
            return Vec::new();
        }
        let op_values = match self.spice_sim.result.as_ref() {
            Some(res) if !res.op_values.is_empty() => res.op_values.clone(),
            _ => return Vec::new(),
        };
        let Some((ref op_root, op_rev)) = self.op_result_meta else {
            return Vec::new();
        };
        if self.schematic_root_path().as_ref() != Some(op_root) {
            return Vec::new();
        }
        let show_v = self.show_op_voltages;
        let show_c = self.show_op_currents;
        let t = self.theme;
        let Some(sheet) = self.sheets.get_mut(&EditorMode::Schematic) else {
            return Vec::new();
        };
        if op_rev != Some(sheet.doc.revision()) {
            return Vec::new();
        }
        let Some([w, h]) = sheet.view.size_px() else {
            return Vec::new();
        };
        let Ok(sheet_text) = sheet.doc.text() else {
            return Vec::new();
        };
        let badges = collect_op_badges(&sheet_text, &op_values, show_v, show_c);
        badges
            .into_iter()
            .filter_map(|b| {
                let [sx, sy] = sheet.view.seen_at(b.pos);
                if sx < -40.0 || sy < -20.0 || sx > w + 40.0 || sy > h + 20.0 {
                    return None;
                }
                let border = match b.kind {
                    OpKind::Voltage => t.info(),
                    OpKind::Current => t.warn(),
                };
                Some(
                    div()
                        .absolute()
                        .left(px((sx + 4.0) as f32))
                        .top(px((sy - 14.0) as f32))
                        .px_1()
                        .bg(t.raise())
                        .border_1()
                        .border_color(border)
                        .text_size(px(10.0))
                        .text_color(t.text())
                        .child(b.label)
                        .into_any_element(),
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_si_covers_zero_negative_and_prefixes() {
        assert_eq!(format_si(0.0, "V"), "0 V");
        assert_eq!(format_si(3.3, "V"), "3.3 V");
        assert_eq!(format_si(-0.005, "A"), "-5 mA");
        assert_eq!(format_si(12.5e-6, "A"), "12.5 µA");
        assert_eq!(format_si(1200.0, "V"), "1.2 kV");
        assert_eq!(format_si(f64::NAN, "V"), "");
    }

    #[test]
    fn classify_and_collect_op_badges_respect_toggles() {
        let sheet = r#"(kicad_sch (version 20250114)
            (label "OUT" (at 100 50 0))
            (global_label "/VCC" (at 80 20 0))
            (symbol (lib_id "Device:R") (at 90 40 0)
                (property "Reference" "R1" (at 90 40 0))
                (property "Value" "1k" (at 90 42 0))
            )
            (symbol (lib_id "Simulation_SPICE:VDC") (at 60 40 0)
                (property "Reference" "V1" (at 60 40 0))
            )
        )"#;
        let ops = vec![
            ("v(out)".to_owned(), 2.5),
            ("v(/vcc)".to_owned(), 5.0),
            ("v(0)".to_owned(), 0.0),
            ("v(gnd)".to_owned(), 0.0),
            ("temp".to_owned(), 27.0),
            ("v(a,b)".to_owned(), 1.0),
            ("v1#branch".to_owned(), -0.0025),
            ("@r1[i]".to_owned(), 0.0025),
        ];

        let both = collect_op_badges(sheet, &ops, true, true);
        assert_eq!(both.len(), 4);
        assert!(both.iter().any(|b| b.kind == OpKind::Voltage && b.pos == [100.0, 50.0] && b.label == "2.5 V"));
        assert!(both.iter().any(|b| b.kind == OpKind::Voltage && b.pos == [80.0, 20.0] && b.label == "5 V"));
        assert!(both.iter().any(|b| b.kind == OpKind::Current && b.pos == [90.0, 40.0] && b.label == "2.5 mA"));
        assert!(both.iter().any(|b| b.kind == OpKind::Current && b.pos == [60.0, 40.0] && b.label == "-2.5 mA"));

        let v_only = collect_op_badges(sheet, &ops, true, false);
        assert_eq!(v_only.len(), 2);
        assert!(v_only.iter().all(|b| b.kind == OpKind::Voltage));

        let c_only = collect_op_badges(sheet, &ops, false, true);
        assert_eq!(c_only.len(), 2);
        assert!(c_only.iter().all(|b| b.kind == OpKind::Current));

        assert!(collect_op_badges(sheet, &ops, false, false).is_empty());
    }
}
