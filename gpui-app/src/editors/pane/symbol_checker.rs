//! KiCad's Symbol Checker (`eeschema.InspectionTool.checkSymbol`,
//! `eeschema/tools/sch_inspection_tool.cpp:282-309`,
//! `eeschema/symbol_checker.cpp:37-516`).
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use crate::engine::resolution::{Kind as LineKind, Page, Part};

fn sch_iu(mm: f64) -> i64 {
    (mm * 10_000.0).round() as i64
}

fn fmt_mm(iu: i64) -> String {
    let mm = iu as f64 / 10_000.0;
    format!("{mm:.4} mm")
}

fn sub_unit_style(sub_name: &str) -> Option<(i32, i32)> {
    let mut parts = sub_name.rsplitn(3, '_');
    let style: i32 = parts.next()?.parse().ok()?;
    let unit: i32 = parts.next()?.parse().ok()?;
    Some((unit, style))
}

fn unit_letter(unit: i32) -> String {
    if unit <= 0 {
        return "all".into();
    }
    let idx = (unit - 1) as u32;
    if idx < 26 {
        char::from_u32('A' as u32 + idx)
            .map(|c| c.to_string())
            .unwrap_or_else(|| unit.to_string())
    } else {
        unit.to_string()
    }
}

fn style_desc(style: i32) -> &'static str {
    match style {
        1 => "normal",
        2 => "De Morgan",
        _ => "alternate",
    }
}

fn split_unescaped_commas(inner: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            cur.push('\\');
            if let Some(next) = chars.next() {
                cur.push(next);
            }
        } else if c == ',' {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    parts.push(cur);
    parts
}

fn find_unescaped_dash(part: &str) -> Option<usize> {
    let mut escaped = false;
    for (idx, c) in part.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if c == '-' {
            return Some(idx);
        }
    }
    None
}

fn unescape_stacked_item(part: &str) -> String {
    let mut out = String::with_capacity(part.len());
    let mut chars = part.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            } else {
                out.push('\\');
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_alphanum_pin(s: &str) -> Option<(&str, u32)> {
    let prefix = s.trim_end_matches(|c: char| c.is_ascii_digit());
    let (prefix, digits) = s.split_at(prefix.len());
    if digits.is_empty() {
        return None;
    }
    Some((prefix, digits.parse::<u32>().ok()?))
}

/// Expand KiCad bracketed stacked pin notation (`[1,2]`, `[A1-A3]`, `[A\-B,3]`) per
/// `common/string_utils.cpp:1950-2040,2135`. Empty comma-separated parts (`[1,,3]`) are skipped;
/// any malformed range (`[A1-3]`, `[1,4-2]`) or all-empty list invalidates the entire stack and
/// falls back to `[raw]`.
pub(super) fn expand_stacked_pin_numbers(raw: &str) -> Vec<String> {
    let Some(inner) = raw.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return vec![raw.to_owned()];
    };
    if inner.trim().is_empty() {
        return vec![raw.to_owned()];
    }
    let mut out = Vec::new();
    for part in split_unescaped_commas(inner) {
        if part.trim().is_empty() {
            continue;
        }
        if let Some(dash) = find_unescaped_dash(&part) {
            let start_txt = unescape_stacked_item(&part[..dash]);
            let end_txt = unescape_stacked_item(&part[dash + 1..]);
            let (a, b) = (start_txt.trim(), end_txt.trim());
            let Some((pa, na)) = parse_alphanum_pin(a) else {
                return vec![raw.to_owned()];
            };
            let Some((pb, nb)) = parse_alphanum_pin(b) else {
                return vec![raw.to_owned()];
            };
            if pa != pb || na > nb || nb - na > 1024 {
                return vec![raw.to_owned()];
            }
            for n in na..=nb {
                out.push(format!("{pa}{n}"));
            }
        } else {
            let lit = unescape_stacked_item(&part);
            let lit = lit.trim();
            if lit.is_empty() {
                continue;
            }
            out.push(lit.to_owned());
        }
    }
    if out.is_empty() {
        vec![raw.to_owned()]
    } else {
        out
    }
}

struct CheckPin {
    idx: usize,
    unit: i32,
    style: i32,
    number: String,
    name: String,
    elec_type: String,
    x_iu: i64,
    y_iu: i64,
    hidden: bool,
}

/// Run KiCad's `CheckLibSymbol` (`eeschema/symbol_checker.cpp:37-516`) on a flattened `(symbol ...)`
/// S-expr. `grid_mm` is the current editor grid in millimetres (clamped to >= 25 mils = 0.635 mm).
/// When `check_ref_prefix` is true (library symbol mode), checks that Reference is non-empty and
/// does not end in a digit or `'?'`.
pub(super) fn check_lib_symbol(
    sym: &Sexpr,
    grid_mm: f64,
    check_ref_prefix: bool,
) -> Vec<String> {
    let mut messages = Vec::new();

    // 1. Reference prefix validity (`symbol_checker.cpp:214-233`).
    if check_ref_prefix {
        let reference = sym
            .all("property")
            .find(|p| p.arg(0) == "Reference")
            .map(|p| p.arg(1))
            .unwrap_or_default();
        if reference.is_empty() {
            messages.push("Warning: reference is empty.".into());
        } else if let Some(last) = reference.chars().last()
            && (last.is_ascii_digit() || last == '?')
        {
            messages.push(format!(
                "Warning: reference prefix ending by '{last}' can create issues if saved in a symbol library."
            ));
        }
    }

    // Collect unit/style counts and graphical pins.
    let mut max_unit = 1i32;
    let mut max_style = 1i32;
    if let Some(styles) = sym.get("body_styles") {
        let is_demorgan = styles
            .items()
            .iter()
            .skip(1)
            .any(|it| it.text() == "demorgan");
        let count = if is_demorgan {
            2
        } else {
            styles.items().len().saturating_sub(1) as i32
        };
        if count > max_style {
            max_style = count;
        }
    }
    let mut pins = Vec::new();
    for sub in sym.all("symbol") {
        let Some((unit, style)) = sub_unit_style(&sub.arg(0)) else {
            continue;
        };
        if unit > max_unit {
            max_unit = unit;
        }
        if style > max_style {
            max_style = style;
        }
        for pin in sub.all("pin") {
            let at = pin.get("at");
            let x_iu = at.and_then(|a| a.num(0)).map(sch_iu).unwrap_or(0);
            let y_iu = at.and_then(|a| a.num(1)).map(sch_iu).unwrap_or(0);
            let hidden = pin.flag("hide")
                || pin
                    .get("hide")
                    .is_some_and(|h| matches!(h.arg(0).as_str(), "yes" | "true"));
            pins.push(CheckPin {
                idx: pins.len(),
                unit,
                style,
                number: pin.get("number").map(|n| n.arg(0)).unwrap_or_default(),
                name: pin.get("name").map(|n| n.arg(0)).unwrap_or_default(),
                elec_type: pin.arg(0),
                x_iu,
                y_iu,
                hidden,
            });
        }
    }
    let multi_style = max_style > 1;

    // 2. Duplicate logical pins (`CheckDuplicatePins`, `symbol_checker.cpp:37-186`).
    let mut logical: Vec<(String, &CheckPin)> = Vec::with_capacity(pins.len());
    for p in &pins {
        for num in expand_stacked_pin_numbers(&p.number) {
            logical.push((num, p));
        }
    }
    logical.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.style.cmp(&b.1.style))
            .then_with(|| a.1.unit.cmp(&b.1.unit))
            .then_with(|| a.1.idx.cmp(&b.1.idx))
    });
    for w in logical.windows(2) {
        let (prev_num, prev) = &w[0];
        let (next_num, next) = &w[1];
        if prev_num != next_num || prev.idx == next.idx {
            continue;
        }
        if prev.style != 0 && next.style != 0 && prev.style != next.style {
            continue;
        }
        let fmt_num = |p: &CheckPin, logical_n: &str| {
            if p.number == logical_n {
                logical_n.to_owned()
            } else {
                format!("{logical_n} ({})", p.number)
            }
        };
        let pn = fmt_num(prev, prev_num);
        let nn = fmt_num(next, next_num);
        let p_name = if prev.name.is_empty() {
            String::new()
        } else {
            format!(" '{}'", prev.name)
        };
        let n_name = if next.name.is_empty() {
            String::new()
        } else {
            format!(" '{}'", next.name)
        };
        let mut msg = format!(
            "Duplicate pin {nn}{n_name} at ({}, {}) conflicts with pin {pn}{p_name} at ({}, {})",
            fmt_mm(next.x_iu),
            fmt_mm(next.y_iu),
            fmt_mm(prev.x_iu),
            fmt_mm(prev.y_iu),
        );
        if prev.unit != 0 && next.unit != 0 && max_unit > 1 {
            msg.push_str(&format!(
                " in units {} and {}",
                unit_letter(next.unit),
                unit_letter(prev.unit)
            ));
        }
        if multi_style && next.style != 0 {
            msg.push_str(&format!(" of {} body style", style_desc(next.style)));
        }
        msg.push('.');
        messages.push(msg);
    }

    // 3. Power symbol checks (`symbol_checker.cpp:252-292`).
    let is_power = sym.get("power").is_some();
    let is_global_power = sym.get("power").is_some_and(|p| p.arg(0) != "local");
    if is_power {
        if max_unit != 1 {
            messages.push("A Power Symbol should have only one unit.".into());
        }
        if pins.is_empty() {
            messages.push("A Power Symbol should have exactly one pin.".into());
        } else {
            if pins.len() > 1 {
                messages.push("A Power Symbol should have only one pin.".into());
            }
            let p0 = &pins[0];
            if p0.elec_type != "power_in" && p0.elec_type != "power_out" {
                messages.push(
                    "Suspicious Power Symbol: Only an input or output power pin has meaning."
                        .into(),
                );
            }
            if p0.elec_type == "power_in" && p0.hidden {
                messages.push(
                    "Suspicious Power Symbol: Invisible input power pins are no longer required."
                        .into(),
                );
            }
        }
    }

    // 4. Hidden power pin info + 5. Off-grid pins (`symbol_checker.cpp:245-248, 296-403`).
    // 25 mils = 0.635 mm = 6350 IU (at 10,000 IU/mm).
    let min_grid_iu = 6350i64;
    let clamped_grid_iu = sch_iu(grid_mm).max(min_grid_iu);

    pins.sort_by(|a, b| {
        a.number
            .cmp(&b.number)
            .then_with(|| a.style.cmp(&b.style))
            .then_with(|| a.unit.cmp(&b.unit))
    });
    for p in &pins {
        let p_name = if p.name.is_empty() || p.name == "~" {
            String::new()
        } else {
            format!(" '{}'", p.name)
        };
        let loc = format!("({}, {})", fmt_mm(p.x_iu), fmt_mm(p.y_iu));
        let suffix = match (max_unit > 1 && p.unit > 0, multi_style && p.style > 0) {
            (true, true) => format!(
                " in unit {} of {} body style",
                unit_letter(p.unit),
                style_desc(p.style)
            ),
            (true, false) => format!(" in unit {}", unit_letter(p.unit)),
            (false, true) => format!(" of {} body style", style_desc(p.style)),
            (false, false) => String::new(),
        };

        if !is_global_power && p.elec_type == "power_in" && p.hidden {
            messages.push(format!(
                "Info: Hidden power pin {}{p_name} at {loc}{suffix}. (Hidden power pins will drive their pin names on to any connected nets.)",
                p.number
            ));
        }

        if (p.x_iu % clamped_grid_iu != 0) || (p.y_iu % clamped_grid_iu != 0) {
            messages.push(format!(
                "Off grid pin {}{p_name} at {loc}{suffix}.",
                p.number
            ));
        }
    }

    // 6. Degenerate graphics (`CheckLibSymbolGraphics`, `symbol_checker.cpp:410-496`).
    for sub in sym.all("symbol") {
        for item in sub.items().iter().skip(2) {
            match item.key() {
                "circle" => {
                    let r = item.get("radius").and_then(|n| n.num(0)).map(sch_iu).unwrap_or(0);
                    if r <= 0 {
                        let c = item.get("center");
                        let cx = c.and_then(|n| n.num(0)).map(sch_iu).unwrap_or(0);
                        let cy = c.and_then(|n| n.num(1)).map(sch_iu).unwrap_or(0);
                        messages.push(format!(
                            "Graphic circle has radius = 0 at ({}, {}).",
                            fmt_mm(cx),
                            fmt_mm(cy)
                        ));
                    }
                }
                "rectangle" => {
                    if let (Some(s), Some(e)) = (item.get("start"), item.get("end")) {
                        let sx = s.num(0).map(sch_iu).unwrap_or(0);
                        let sy = s.num(1).map(sch_iu).unwrap_or(0);
                        let ex = e.num(0).map(sch_iu).unwrap_or(0);
                        let ey = e.num(1).map(sch_iu).unwrap_or(0);
                        if sx == ex && sy == ey {
                            messages.push(format!(
                                "Graphic rectangle has size 0 at ({}, {}).",
                                fmt_mm(sx),
                                fmt_mm(sy)
                            ));
                        }
                    }
                }
                "ellipse" | "ellipse_arc" => {
                    let maj = item
                        .get("major_radius")
                        .and_then(|n| n.num(0))
                        .map(sch_iu)
                        .unwrap_or(0);
                    let min = item
                        .get("minor_radius")
                        .and_then(|n| n.num(0))
                        .map(sch_iu)
                        .unwrap_or(0);
                    let c = item.get("center");
                    let cx = c.and_then(|n| n.num(0)).map(sch_iu).unwrap_or(0);
                    let cy = c.and_then(|n| n.num(1)).map(sch_iu).unwrap_or(0);
                    if maj <= 0 || min <= 0 {
                        messages.push(format!(
                            "Graphic ellipse has null or negative radii at ({}, {}).",
                            fmt_mm(cx),
                            fmt_mm(cy)
                        ));
                    }
                    if item.key() == "ellipse_arc" {
                        let sa = item
                            .get("start_angle")
                            .and_then(|n| n.num(0))
                            .map(|v| (v * 1000.0).round() as i64)
                            .unwrap_or(0);
                        let ea = item
                            .get("end_angle")
                            .and_then(|n| n.num(0))
                            .map(|v| (v * 1000.0).round() as i64)
                            .unwrap_or(0);
                        if sa == ea {
                            messages.push(format!(
                                "Graphic elliptical arc has zero sweep at ({}, {}).",
                                fmt_mm(cx),
                                fmt_mm(cy)
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    messages
}

pub(super) fn build_symbol_checker_pages(symbol_name: &str, messages: &[String]) -> Vec<Page> {
    let mut lines: Vec<(LineKind, String)> = Vec::new();
    lines.push((LineKind::Head, format!("Symbol Checker — {symbol_name}")));
    lines.push((LineKind::Gap, String::new()));
    if messages.is_empty() {
        lines.push((LineKind::Text, "No symbol issues found.".into()));
    } else {
        lines.push((LineKind::Head, format!("Issues ({})", messages.len())));
        for m in messages {
            lines.push((LineKind::Item, m.clone()));
        }
    }
    vec![Page {
        title: "Symbol Warnings".into(),
        parts: vec![Part {
            name: String::new(),
            lines,
        }],
    }]
}

impl KicadBloodPane {
    pub(super) fn check_symbol(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        match self.mode() {
            EditorMode::Symbol => {
                let lib = self
                    .libraries
                    .get(&EditorMode::Symbol)
                    .ok_or("No symbol library is open.")?;
                let (sym, grid_mm) = lib
                    .read(cx)
                    .current_symbol_for_check()
                    .ok_or("No symbol is selected in the Symbol Editor.")?;
                let name = sym.arg(0);
                let msgs = check_lib_symbol(&sym, grid_mm, true);
                let pages = build_symbol_checker_pages(&name, &msgs);
                self.resolution = Some(resolution::Report::static_report(
                    "Symbol Checker",
                    pages,
                ));
                Ok(())
            }
            EditorMode::Schematic => {
                let sheet = self.sheet()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first.".into());
                }
                let grid_mm = sheet.view.grid_mm;
                let ordered = sheet.tools.ordered();
                if ordered.is_empty() {
                    return Err("Select a symbol to check.".into());
                }
                let (sym_uuid, sch_path, text) = {
                    let _turn = sheet.doc.turn()?;
                    let mut found = None;
                    for raw_id in ordered {
                        let id = if crate::engine::is_piece(raw_id) {
                            match sheet.doc.owner(raw_id) {
                                Ok(o) => o,
                                Err(_) => continue,
                            }
                        } else {
                            raw_id
                        };
                        if sheet.doc.kind(id).is_ok_and(|k| k.0 == "symbol") {
                            found = Some(sheet.doc.uuid(id)?);
                            break;
                        }
                    }
                    let Some(u) = found else {
                        return Err("Select a symbol to check.".into());
                    };
                    (u, sheet.doc.path().to_owned(), sheet.doc.text()?)
                };
                let tree =
                    sexpr::parse(&text).map_err(|e| format!("{}: {e:?}", sch_path.display()))?;
                let want_uuid = super::export_cmp::normalize_kiid(&sym_uuid);
                let sym = tree
                    .all("symbol")
                    .find(|n| {
                        n.get("uuid").is_some_and(|u| {
                            super::export_cmp::normalize_kiid(&u.arg(0)) == want_uuid
                        })
                    })
                    .ok_or("Select a symbol to check.")?;
                let lib_id = sym.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
                let lib_name_key = sym.get("lib_name").map(|n| n.arg(0)).unwrap_or_default();
                let cache_key = if lib_name_key.is_empty() {
                    lib_id.as_str()
                } else {
                    lib_name_key.as_str()
                };
                let ns = lib_id.split_once(':').map(|(n, _)| n);
                let flat = tree
                    .get("lib_symbols")
                    .and_then(|ls| super::library_diff::flatten_symbol_in_container(ls, cache_key, ns))
                    .ok_or("Embedded symbol definition is missing from the schematic.")?;
                let msgs = check_lib_symbol(&flat, grid_mm, false);
                let pages = build_symbol_checker_pages(&lib_id, &msgs);
                self.resolution = Some(resolution::Report::static_report(
                    "Symbol Checker",
                    pages,
                ));
                Ok(())
            }
            _ => Err("Symbol Checker is only available in the Symbol Editor or Schematic.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn clean_symbol_reports_no_issues() {
        let sym = sexpr::parse(
            r#"(symbol "R"
                (property "Reference" "R")
                (symbol "R_0_1"
                    (rectangle (start -1.016 2.54) (end 1.016 -2.54))
                )
                (symbol "R_1_1"
                    (pin passive line (at 0 3.81 270) (length 1.27) (name "~") (number "1"))
                    (pin passive line (at 0 -3.81 90) (length 1.27) (name "~") (number "2"))
                )
            )"#,
        )
        .unwrap();
        assert!(check_lib_symbol(&sym, 1.27, true).is_empty());
    }

    #[test]
    fn detects_bad_ref_duplicate_stacked_pins_off_grid_and_degenerate_shapes() {
        let sym = sexpr::parse(
            r#"(symbol "BadSym"
                (property "Reference" "U1")
                (symbol "BadSym_0_1"
                    (circle (center 0 0) (radius 0))
                    (rectangle (start 0 0) (end 0 2))
                    (rectangle (start 1 1) (end 1 1))
                )
                (symbol "BadSym_1_1"
                    (pin passive line (at 0.1 0 0) (length 2.54) (name "A") (number "[A1-A3]"))
                    (pin power_in line (at 0 2.54 270) (length 2.54) (hide yes) (name "VCC") (number "4"))
                )
                (symbol "BadSym_2_1"
                    (pin passive line (at 2.54 0 180) (length 2.54) (name "B") (number "A2"))
                )
            )"#,
        )
        .unwrap();
        let msgs = check_lib_symbol(&sym, 0.254, true);
        assert!(msgs.iter().any(|m| m.contains("reference prefix ending by '1'")));
        assert!(msgs.iter().any(|m| m.contains("Duplicate pin A2")));
        assert!(msgs.iter().any(|m| m.contains("Off grid pin [A1-A3]")));
        assert!(msgs.iter().any(|m| m.contains("Hidden power pin 4")));
        assert!(msgs.iter().any(|m| m.contains("Graphic circle has radius = 0")));
        assert_eq!(
            msgs.iter().filter(|m| m.contains("Graphic rectangle has size 0")).count(),
            1
        );
    }

    #[test]
    fn stacked_pin_validation_matches_kicad_rules() {
        // Mismatched prefix `[A1-3]` invalidates whole stack -> stays clean vs `A2`.
        let sym1 = sexpr::parse(
            r#"(symbol "S"
                (property "Reference" "U")
                (symbol "S_1_1"
                    (pin passive line (at 0 0 0) (length 2.54) (name "A") (number "[A1-3]"))
                    (pin passive line (at 2.54 0 180) (length 2.54) (name "B") (number "A2"))
                )
            )"#,
        )
        .unwrap();
        assert!(check_lib_symbol(&sym1, 1.27, true).is_empty());

        // Descending range `[1,4-2]` invalidates whole stack -> stays clean vs `1`.
        let sym2 = sexpr::parse(
            r#"(symbol "S"
                (property "Reference" "U")
                (symbol "S_1_1"
                    (pin passive line (at 0 0 0) (length 2.54) (name "A") (number "[1,4-2]"))
                    (pin passive line (at 2.54 0 180) (length 2.54) (name "B") (number "1"))
                )
            )"#,
        )
        .unwrap();
        assert!(check_lib_symbol(&sym2, 1.27, true).is_empty());

        // Escaped dash `[A\-B,3]` expands to `A-B` and `3` -> conflicts with literal `A-B`.
        let sym3 = sexpr::parse(
            r#"(symbol "S"
                (property "Reference" "U")
                (symbol "S_1_1"
                    (pin passive line (at 0 0 0) (length 2.54) (name "A") (number "[A\\-B,3]"))
                    (pin passive line (at 2.54 0 180) (length 2.54) (name "B") (number "A-B"))
                )
            )"#,
        )
        .unwrap();
        assert!(
            check_lib_symbol(&sym3, 1.27, true)
                .iter()
                .any(|m| m.contains("Duplicate pin A-B"))
        );

        // Multi-byte UTF-8 prefix (`[µ1-µ3]`) and empty comma parts (`[1,,3]`).
        assert_eq!(expand_stacked_pin_numbers("[µ1-µ3]"), vec!["µ1", "µ2", "µ3"]);
        assert_eq!(expand_stacked_pin_numbers("[1,,3]"), vec!["1", "3"]);
        assert_eq!(expand_stacked_pin_numbers("[,,]"), vec!["[,,]"]);

        // Degenerate ellipse and zero-sweep ellipse_arc, plus display Y-sign verification.
        let ell = sexpr::parse(
            r#"(symbol "E"
                (property "Reference" "U")
                (symbol "E_0_1"
                    (ellipse (center 0 -2) (major_radius 0) (minor_radius 2))
                    (ellipse_arc (center 1 2) (major_radius 3) (minor_radius 2) (start_angle 45) (end_angle 45))
                )
                (symbol "E_1_1"
                    (pin input line (at 0 1 0) (length 2.54) (name "A") (number "1"))
                )
            )"#,
        )
        .unwrap();
        let emsgs = check_lib_symbol(&ell, 0.635, true);
        assert!(emsgs.iter().any(|m| m.contains("null or negative radii") && m.contains("(0.0000 mm, -2.0000 mm)")));
        assert!(emsgs.iter().any(|m| m.contains("zero sweep")));
        assert!(emsgs.iter().any(|m| m.contains("Off grid pin 1") && m.contains("(0.0000 mm, 1.0000 mm)")));
    }

    #[test]
    fn power_local_vs_global_and_stacked_single_pin() {
        // `(power local)` with one hidden `power_in` gets BOTH power warning and non-global info.
        let local_pwr = sexpr::parse(
            r##"(symbol "LOCAL_PWR"
                (power local)
                (property "Reference" "#PWR")
                (symbol "LOCAL_PWR_1_1"
                    (pin power_in line (at 0 0 90) (length 0) (hide yes) (name "VCC") (number "[1,2]"))
                )
            )"##,
        )
        .unwrap();
        let lmsgs = check_lib_symbol(&local_pwr, 1.27, true);
        assert!(lmsgs.iter().any(|m| m.contains("Invisible input power pins")));
        assert!(lmsgs.iter().any(|m| m.contains("Info: Hidden power pin [1,2]")));
        assert!(!lmsgs.iter().any(|m| m.contains("should have only one pin")));

        // Global `(power)` gets ONLY the power warning, not the non-global info.
        let global_pwr = sexpr::parse(
            r##"(symbol "GLOBAL_PWR"
                (power)
                (property "Reference" "#PWR")
                (symbol "GLOBAL_PWR_1_1"
                    (pin power_in line (at 0 0 90) (length 0) (hide yes) (name "VCC") (number "1"))
                )
            )"##,
        )
        .unwrap();
        let gmsgs = check_lib_symbol(&global_pwr, 1.27, true);
        assert!(gmsgs.iter().any(|m| m.contains("Invisible input power pins")));
        assert!(!gmsgs.iter().any(|m| m.contains("Info: Hidden power pin")));
    }

    #[test]
    fn distinct_body_styles_do_not_conflict_as_duplicate_pins() {
        let sym = sexpr::parse(
            r#"(symbol "Gate"
                (property "Reference" "U")
                (body_styles demorgan)
                (symbol "Gate_1_1"
                    (pin input line (at -2.54 0 0) (length 2.54) (name "A") (number "1"))
                )
                (symbol "Gate_1_2"
                    (pin input line (at -2.54 0 0) (length 2.54) (name "A") (number "1"))
                )
            )"#,
        )
        .unwrap();
        assert!(check_lib_symbol(&sym, 1.27, true).is_empty());
    }

    #[test]
    fn power_symbol_checks_unit_pin_count_type_and_visibility() {
        let sym = sexpr::parse(
            r##"(symbol "BAD_PWR"
                (power)
                (property "Reference" "#PWR")
                (symbol "BAD_PWR_1_1"
                    (pin power_in line (at 0 0 90) (length 0) (hide yes) (name "VCC") (number "1"))
                    (pin passive line (at 0 2.54 270) (length 0) (name "X") (number "2"))
                )
            )"##,
        )
        .unwrap();
        let msgs = check_lib_symbol(&sym, 1.27, true);
        assert!(msgs.iter().any(|m| m.contains("should have only one pin")));
        assert!(msgs.iter().any(|m| m.contains("Invisible input power pins")));
    }
}
