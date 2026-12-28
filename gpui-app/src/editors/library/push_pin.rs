//! KiCad's Symbol Editor Push Pin Properties actions (`symbol_editor_pin_tool.cpp:107-109,410-445`,
//! `sch_pin.cpp:1838-1863`):
//! - `eeschema.PinEditing.pushPinLength`
//! - `eeschema.PinEditing.pushPinNameSize`
//! - `eeschema.PinEditing.pushPinNumSize`
use crate::editors::sexpr::{Sexpr, list, num};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushPinProp {
    Length,
    NameSize,
    NumSize,
}

impl PushPinProp {
    pub fn undo_label(self) -> &'static str {
        match self {
            Self::Length => "Push Pin Length",
            Self::NameSize => "Push Pin Name Size",
            Self::NumSize => "Push Pin Number Size",
        }
    }
}

fn sub_unit_style(sub_name: &str) -> Option<(i32, i32)> {
    let mut parts = sub_name.rsplitn(3, '_');
    let style: i32 = parts.next()?.parse().ok()?;
    let unit: i32 = parts.next()?.parse().ok()?;
    Some((unit, style))
}

fn norm_deg_90(deg: f64) -> i32 {
    let mut d = deg.round() as i32 % 360;
    if d < 0 {
        d += 360;
    }
    d
}

fn to_iu(mm: f64) -> i64 {
    (mm * 10_000.0).round() as i64
}

fn from_iu(iu: i64) -> f64 {
    iu as f64 / 10_000.0
}

fn pin_length_iu(pin: &Sexpr) -> i64 {
    to_iu(pin.get("length").and_then(|l| l.num(0)).unwrap_or(2.54))
}

/// KiCad parses `(size H W)` with height first and uses square `GetTextHeight()` for pin
/// name and number sizes (`sch_io_kicad_sexpr_parser.cpp:925-930`, `sch_io_kicad_sexpr_lib_cache.cpp:831-840`).
fn pin_text_size_iu(pin: &Sexpr, field: &str) -> (i64, i64) {
    let default = 12_700i64; // 1.27 mm
    let Some(size) = pin
        .get(field)
        .and_then(|n| n.get("effects"))
        .and_then(|e| e.get("font"))
        .and_then(|f| f.get("size"))
    else {
        return (default, default);
    };
    let h = size.num(0).map(to_iu).unwrap_or(default);
    let w = size.num(1).map(to_iu).unwrap_or(h);
    (h, w)
}

/// Apply `SCH_PIN::ChangeLength` (`sch_pin.cpp:1838-1863`) in `.kicad_sym` (+Y up) coordinates:
/// rounds each coordinate and length to 10,000 IU/mm before subtracting, keeping the body-attached
/// end fixed while updating `(length ...)`.
fn apply_pin_length(pin: &mut Sexpr, new_len_iu: i64) {
    let old_len_iu = pin_length_iu(pin);
    let delta_iu = old_len_iu - new_len_iu;
    if delta_iu == 0 {
        return;
    }
    if let Some(at) = pin.items_mut().iter_mut().find(|n| n.key() == "at") {
        let x_iu = to_iu(at.num(0).unwrap_or(0.0));
        let y_iu = to_iu(at.num(1).unwrap_or(0.0));
        let ang = at.num(2).unwrap_or(0.0);
        let (nx, ny) = match norm_deg_90(ang) {
            180 => (from_iu(x_iu - delta_iu), from_iu(y_iu)),
            90 => (from_iu(x_iu), from_iu(y_iu + delta_iu)),
            270 => (from_iu(x_iu), from_iu(y_iu - delta_iu)),
            _ => (from_iu(x_iu + delta_iu), from_iu(y_iu)),
        };
        if at.items().len() >= 3 {
            at.items_mut()[1] = num(nx);
            at.items_mut()[2] = num(ny);
        }
    }
    if let Some(len_node) = pin.items_mut().iter_mut().find(|n| n.key() == "length") {
        if len_node.items().len() >= 2 {
            len_node.items_mut()[1] = num(from_iu(new_len_iu));
        }
    } else {
        pin.items_mut().push(list("length", [num(from_iu(new_len_iu))]));
    }
}

/// Update `(size h h)` inside `(name ... (effects (font ...)))` or `(number ... (effects (font ...)))`,
/// preserving all other font and effects children (`bold`, `italic`, `thickness`, `justify`, `hide`).
fn apply_pin_text_size(pin: &mut Sexpr, field: &str, target_h_iu: i64) {
    let (cur_h_iu, cur_w_iu) = pin_text_size_iu(pin, field);
    if cur_h_iu == target_h_iu && cur_w_iu == target_h_iu {
        return;
    }
    let sz = from_iu(target_h_iu);
    let size_node = list("size", [num(sz), num(sz)]);
    let Some(target) = pin.items_mut().iter_mut().find(|n| n.key() == field) else {
        return;
    };
    if let Some(effects) = target.items_mut().iter_mut().find(|n| n.key() == "effects") {
        if let Some(font) = effects.items_mut().iter_mut().find(|n| n.key() == "font") {
            if let Some(size) = font.items_mut().iter_mut().find(|n| n.key() == "size") {
                *size = size_node;
            } else {
                font.items_mut().insert(1, size_node);
            }
        } else {
            effects.items_mut().insert(1, list("font", [size_node]));
        }
    } else {
        target
            .items_mut()
            .push(list("effects", [list("font", [size_node])]));
    }
}

/// Push `prop` from the pin at `(src_outer, src_inner)` to all eligible other pins in `cell`
/// (`symbol_editor_pin_tool.cpp:410-445`). `active_body_style` is 1-based (1 = Normal, 2 = De Morgan).
/// Returns `Ok(Some((updated_cell, changed_count)))`, `Ok(None)` if nothing changed, or `Err` on
/// invalid selection / derived symbol.
pub fn plan_push_pin_property(
    cell: &Sexpr,
    src_outer: usize,
    src_inner: usize,
    active_body_style: i32,
    prop: PushPinProp,
) -> Result<Option<(Sexpr, usize)>, String> {
    if cell.get("extends").is_some() {
        return Err("Derived symbols inherit their pins; flatten the symbol first.".into());
    }
    let src_pin = cell
        .items()
        .get(src_outer)
        .and_then(|sub| sub.items().get(src_inner))
        .filter(|n| n.key() == "pin")
        .ok_or("Select a single pin first.")?;

    let target_len_iu = pin_length_iu(src_pin);
    let target_name_h_iu = pin_text_size_iu(src_pin, "name").0;
    let target_num_h_iu = pin_text_size_iu(src_pin, "number").0;

    let mut out = cell.clone();
    let mut changed = 0usize;

    for (outer_idx, sub) in out.items_mut().iter_mut().enumerate() {
        if sub.key() != "symbol" {
            continue;
        }
        let Some((_, style)) = sub_unit_style(&sub.arg(0)) else {
            continue;
        };
        for (inner_idx, item) in sub.items_mut().iter_mut().enumerate() {
            if item.key() != "pin" || (outer_idx == src_outer && inner_idx == src_inner) {
                continue;
            }
            let before = item.compact();
            match prop {
                PushPinProp::Length => {
                    if style == 0 || style == active_body_style {
                        apply_pin_length(item, target_len_iu);
                    }
                }
                PushPinProp::NameSize => apply_pin_text_size(item, "name", target_name_h_iu),
                PushPinProp::NumSize => apply_pin_text_size(item, "number", target_num_h_iu),
            }
            if item.compact() != before {
                changed += 1;
            }
        }
    }

    if changed == 0 {
        Ok(None)
    } else {
        Ok(Some((out, changed)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr;

    #[test]
    fn push_pin_length_keeps_body_end_fixed_in_all_four_orientations_and_filters_body_style() {
        let sym = sexpr::parse(
            r#"(symbol "U"
                (body_styles demorgan)
                (symbol "U_1_1"
                    (pin input line (at -5.08 0 0) (length 5.08) (name "SRC") (number "1"))
                    (pin output line (at 5.08 0 180) (length 2.54) (name "R") (number "2"))
                    (pin passive line (at 0 -5.08 90) (length 2.54) (name "B") (number "3"))
                    (pin passive line (at 0 5.08 270) (length 2.54) (name "T") (number "4"))
                )
                (symbol "U_1_2"
                    (pin input line (at -5.08 0 0) (length 2.54) (name "ALT") (number "1"))
                )
                (symbol "U_0_0"
                    (pin power_in line (at -5.08 2.54 0) (length 2.54) (name "VCC") (number "5"))
                )
            )"#,
        )
        .unwrap();
        // Source is pin 1 in U_1_1 (outer=3, inner=2), active body style = 1.
        let (updated, changed) =
            plan_push_pin_property(&sym, 3, 2, 1, PushPinProp::Length)
                .unwrap()
                .unwrap();
        // 3 pins in U_1_1 + 1 pin in U_0_0 = 4 changed; U_1_2 (style 2) untouched!
        assert_eq!(changed, 4);
        let u11 = &updated.items()[3];
        // Pin 2 (180 deg): old (5.08, 0), body at 2.54 -> new (7.62, 0), len 5.08.
        let p2 = &u11.items()[3];
        assert_eq!(p2.get("at").unwrap().num(0), Some(7.62));
        assert_eq!(p2.get("length").unwrap().num(0), Some(5.08));
        // Pin 3 (90 deg): old (0, -5.08), body at -2.54 -> new (0, -7.62), len 5.08.
        let p3 = &u11.items()[4];
        assert_eq!(p3.get("at").unwrap().num(1), Some(-7.62));
        // Pin 4 (270 deg): old (0, 5.08), body at 2.54 -> new (0, 7.62), len 5.08.
        let p4 = &u11.items()[5];
        assert_eq!(p4.get("at").unwrap().num(1), Some(7.62));
        // U_1_2 pin untouched (still 2.54).
        let u12 = &updated.items()[4];
        assert_eq!(u12.items()[2].get("length").unwrap().num(0), Some(2.54));
        // U_0_0 pin (0 deg): old (-5.08, 2.54), body at -2.54 -> new (-7.62, 2.54), len 5.08.
        let u00 = &updated.items()[5];
        assert_eq!(u00.items()[2].get("at").unwrap().num(0), Some(-7.62));
    }

    #[test]
    fn push_name_and_num_size_apply_across_all_styles_and_preserve_font_attrs() {
        let sym = sexpr::parse(
            r#"(symbol "U"
                (symbol "U_1_1"
                    (pin input line (at 0 0 0) (length 2.54)
                        (name "A" (effects (font (size 2 2))))
                        (number "1" (effects (font (size 1.5 1.5)))))
                    (pin output line (at 5.08 0 180) (length 2.54)
                        (name "B" (effects (font (size 1.27 1.27) bold)))
                        (number "2" (effects (font (size 1.27 1.27) italic))))
                )
                (symbol "U_1_2"
                    (pin output line (at 5.08 0 180) (length 2.54)
                        (name "B" (effects (font (size 1.27 1.27))))
                        (number "2" (effects (font (size 1.27 1.27)))))
                )
            )"#,
        )
        .unwrap();
        let (u1, c1) = plan_push_pin_property(&sym, 2, 2, 1, PushPinProp::NameSize)
            .unwrap()
            .unwrap();
        assert_eq!(c1, 2);
        // `bold` preserved on U_1_1 pin 2 name.
        assert!(u1.items()[2].items()[3].compact().contains("bold"));
        assert!(u1.items()[2].items()[3].compact().contains("(size 2 2)"));
        // U_1_2 also updated.
        assert!(u1.items()[3].items()[2].compact().contains("(size 2 2)"));

        let (u2, c2) = plan_push_pin_property(&u1, 2, 2, 1, PushPinProp::NumSize)
            .unwrap()
            .unwrap();
        assert_eq!(c2, 2);
        assert!(u2.items()[2].items()[3].compact().contains("italic"));
        assert!(u2.items()[2].items()[3].compact().contains("(size 1.5 1.5)"));
        // Re-running is a no-op.
        assert!(plan_push_pin_property(&u2, 2, 2, 1, PushPinProp::NumSize).unwrap().is_none());

        // Independent IU rounding (1.000051 -> 10001 IU vs 1.000049 -> 10000 IU) and
        // height-first square text size `(size 2 1)` -> `(size 2 2)`.
        let sym_edge = sexpr::parse(
            r#"(symbol "E"
                (symbol "E_1_1"
                    (pin input line (at 0 0 0) (length 1.000051)
                        (name "A" (effects (font (size 2 1))))
                        (number "1" (effects (font (size 2 1)))))
                    (pin input line (at 0 0 0) (length 1.000049)
                        (name "B" (effects (font (size 1 1))))
                        (number "2" (effects (font (size 1 1)))))
                )
            )"#,
        )
        .unwrap();
        let (ue_len, cl) = plan_push_pin_property(&sym_edge, 2, 2, 1, PushPinProp::Length)
            .unwrap()
            .unwrap();
        assert_eq!(cl, 1);
        let p2 = &ue_len.items()[2].items()[3];
        assert_eq!(p2.get("at").unwrap().num(0), Some(-0.0001));
        assert_eq!(p2.get("length").unwrap().num(0), Some(1.0001));

        let (ue_sz, cs) = plan_push_pin_property(&sym_edge, 2, 2, 1, PushPinProp::NameSize)
            .unwrap()
            .unwrap();
        assert_eq!(cs, 1);
        assert!(ue_sz.items()[2].items()[3].compact().contains("(size 2 2)"));
    }
}
