//! Symbol library format (`.kicad_sym`): drawing, tools and fields for `library::LibraryEditor`.
use super::{
    library::{Field, FieldKind, Kind, LibDoc, Pen, Problem, Tool, Unit, effects, field, font, id, number, shape_nodes, stroke_width},
    sexpr::{Sexpr, atom, list, num, quote},
};
use crate::canvas::{Item, Shape, XY};

const BODY: u32 = 0xe05252ff;
const FILL: u32 = 0x3a3520ff;
const PIN: u32 = 0xe05252ff;
const NAME: u32 = 0x4ec9b0ff;
const NUMBER: u32 = 0xd99a9aff;
const FIELD: u32 = 0x7fb2e5ff;
const HIDDEN: u32 = 0x64748bff;
const DEFAULT_STROKE: f64 = 0.1524;

pub const PIN_TYPES: &[&str] = &[
    "input", "output", "bidirectional", "tri_state", "passive", "free", "unspecified", "power_in", "power_out",
    "open_collector", "open_emitter", "no_connect",
];
pub const PIN_SHAPES: &[&str] = &[
    "line", "inverted", "clock", "inverted_clock", "input_low", "clock_low", "output_low", "edge_clock_high",
    "non_logic",
];

/// Fields every symbol and footprint has.
pub const OWN_FIELDS: &[&str] = &["Reference", "Value", "Footprint", "Datasheet", "Description"];

fn property_name_and_value(p: &Sexpr) -> (String, String) {
    // KiCad private properties emit a bare `private` keyword before the name
    // (`sch_io_kicad_sexpr_lib_cache.cpp:793-796`); a quoted `"private"` is a public field name.
    if matches!(p.items().get(1), Some(Sexpr::Atom(raw)) if raw == "private") {
        (p.arg(1), p.arg(2))
    } else {
        (p.arg(0), p.arg(1))
    }
}

fn unit_display_suffix(unit: u32) -> String {
    let mut n = unit.max(1);
    let mut chars = Vec::new();
    while n > 0 {
        n -= 1;
        chars.push((b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    chars.into_iter().rev().collect()
}

/// Mirror `LIB_SYMBOL::GetUnitDisplayName(unit, false)` (`lib_symbol.cpp:798-814`):
/// returns the unit's `(unit_name "...")` on the root/base symbol if present and non-empty,
/// otherwise falls back to letter suffixes (`A`, `B`, ..., `Z`, `AA`, ...).
fn unit_display_name(root: &Sexpr, unit: u32) -> String {
    if let Some(named) = root
        .all("symbol")
        .filter(|sub| unit_of(sub).is_some_and(|u| u.number == unit))
        .find_map(|sub| sub.get("unit_name").map(|n| n.arg(0)).filter(|s| !s.is_empty()))
    {
        return named;
    }
    unit_display_suffix(unit)
}

fn is_multi_unit_symbol(base: &Sexpr) -> bool {
    base.all("symbol")
        .filter_map(unit_of)
        .map(|u| u.number)
        .max()
        .unwrap_or(1)
        > 1
}

/// Draw a symbol for the Symbol Editor canvas with active visibility toggles.
pub(crate) fn draw_with_opts(doc: &LibDoc, cell: &Sexpr, unit: Unit, opts: ViewOpts) -> Vec<Item> {
    draw_symbol(doc, cell, unit, true, false, opts)
}

/// Draw a symbol for SVG export, omitting editor-only pin connection-point markers
/// (`sch_pin.cpp:1138-1179`) and hidden pins/fields (`eeschema_jobs_handler.cpp:292-293`),
/// and formatting the `Reference` field via `SCH_FIELD::GetFullText` (`sch_field.cpp:374-385`,
/// e.g. `U?` or `U?B`) for both direct and derived (`extends`) symbols.
pub(crate) fn draw_for_export(doc: &LibDoc, cell: &Sexpr, unit: Unit) -> Vec<Item> {
    draw_symbol(
        doc,
        cell,
        unit,
        false,
        true,
        ViewOpts {
            show_pin_numbers: false,
            show_hidden_pins: false,
            show_hidden_fields: false,
            show_electrical_types: false,
            show_pin_alt_icons: false,
        },
    )
}

fn draw_symbol(
    doc: &LibDoc,
    cell: &Sexpr,
    unit: Unit,
    pin_markers: bool,
    full_reference: bool,
    opts: ViewOpts,
) -> Vec<Item> {
    let mut pen = Pen { items: vec![], y: -1. };
    let fonts = super::library::embedded_fonts(doc, cell);
    let base_owned = cell.get("extends").and_then(|_| doc.base(cell));
    let root_sym = base_owned.as_ref().or_else(|| cell.get("extends").is_none().then_some(cell));
    let multi_unit = if let Some(base) = base_owned.as_ref() {
        draw_units(&mut pen, base, unit, false, doc.heavy(), &fonts, pin_markers, opts);
        is_multi_unit_symbol(base)
    } else if cell.get("extends").is_none() {
        draw_units(&mut pen, cell, unit, true, doc.heavy(), &fonts, pin_markers, opts);
        is_multi_unit_symbol(cell)
    } else {
        false
    };
    for (i, p) in cell.items().iter().enumerate().filter(|(_, n)| n.key() == "property") {
        let Some(at) = p.xy("at").map(|p| pen.flip(p)) else { continue };
        let hidden = effects(p).2;
        if !hidden || opts.show_hidden_fields {
            let (prop_name, mut text) = property_name_and_value(p);
            if full_reference && prop_name == "Reference" {
                text.push('?');
                if multi_unit {
                    let suffix = root_sym
                        .map(|r| unit_display_name(r, unit.number))
                        .unwrap_or_else(|| unit_display_suffix(unit.number));
                    text.push_str(&suffix);
                }
            }
            let angle = p.get("at").and_then(|a| a.num(2)).unwrap_or(0.);
            let own = p.at(&["effects", "font"]).and_then(crate::engine::picked);
            let color = if hidden { HIDDEN } else { own.unwrap_or(FIELD) };
            pen.words_with_fonts((id(0, i), color), at, p, &text, angle, doc.heavy(), &fonts);
        }
    }
    pen.items
}

pub struct SymbolKind;

/// The unit and body style in a child symbol's name, `LM358_2_1`.
pub fn unit_of(child: &Sexpr) -> Option<Unit> {
    let name = child.arg(0);
    let mut end = name.rsplitn(3, '_');
    let (style, number) = (end.next()?.parse().ok()?, end.next()?.parse().ok()?);
    end.next()?;
    Some(Unit { number, style })
}

/// Style zero is common to every body. Modern libraries also record names
/// for styles whose geometry is still empty.
pub fn style_count(cell: &Sexpr) -> u32 {
    let declared = cell.get("body_styles").map_or(1, |s| {
        if s.arg(0) == "demorgan" { 2 } else { s.items().len().saturating_sub(1) as u32 }
    });
    cell.all("symbol").filter_map(unit_of).map(|u| u.style).max().unwrap_or(1).max(declared).max(1)
}

/// Clone every standard unit, including unit zero (common to all units),
/// but keep style-zero items shared. This is one undoable symbol edit.
pub fn add_alternate(cell: &mut Sexpr, legacy: bool) -> Result<(), String> {
    if cell.key() != "symbol" || cell.items().len() < 2 {
        return Err("Select a symbol first".into());
    }
    if cell.get("extends").is_some() {
        return Err("Create the alternate body on the base symbol".into());
    }
    if style_count(cell) > 1 {
        return Err("This symbol already has an alternate body".into());
    }
    let name = cell.arg(0);
    let copies: Vec<_> = cell.all("symbol").filter_map(|child| {
        let u = unit_of(child).filter(|u| u.style == 1)?;
        let mut copy = child.clone();
        copy.items_mut()[1] = quote(&format!("{name}_{}_2", u.number));
        for item in copy.items_mut() {
            if let Some(id) = item.get_mut("uuid") {
                *id = list("uuid", [super::library::uuid()]);
            }
        }
        Some(copy)
    }).collect();
    // KiCad >= 20250827 prunes drawings outside the declared style count.
    let styles = list("body_styles", [atom("demorgan")]);
    if let Some(old) = cell.get_mut("body_styles") {
        *old = styles;
    } else if !legacy {
        let pos = if cell.get("power").is_some() { 3 } else { 2 };
        cell.items_mut().insert(pos, styles);
    }
    if copies.is_empty() {
        cell.items_mut().push(list("symbol", [quote(&format!("{name}_1_2"))]));
    }
    let at = cell.items().iter().rposition(|c| c.key() == "symbol").map(|i| i + 1);
    if let Some(at) = at {
        cell.items_mut().splice(at..at, copies);
    }
    Ok(())
}

pub fn unit_count(cell: &Sexpr) -> u32 {
    cell.all("symbol").filter_map(unit_of).map(|u| u.number).max().unwrap_or(1).max(1)
}

pub fn units(doc: &LibDoc, cell: &Sexpr) -> u32 {
    if cell.get("extends").is_some() { doc.base(cell).map_or(1, |b| unit_count(&b)) } else { unit_count(cell) }
}

fn property(name: &str, value: &str, at: XY, hide: bool) -> Sexpr {
    let mut p = list("property", [quote(name), quote(value), list("at", [num(at[0]), num(at[1]), num(0.)])]);
    if hide {
        p.set(list("hide", [atom("yes")]));
    }
    p.set(font(1.27));
    p
}

pub fn blank(name: &str) -> Sexpr {
    let yes = |k| list(k, [atom("yes")]);
    list(
        "symbol",
        [
            quote(name),
            list("exclude_from_sim", [atom("no")]),
            yes("in_bom"),
            yes("on_board"),
            property("Reference", "U", [0., 2.54], false),
            property("Value", name, [0., -2.54], false),
            property("Footprint", "", [0., 0.], true),
            property("Datasheet", "", [0., 0.], true),
            property("Description", "", [0., 0.], true),
        ],
    )
}

/// Symbol Editor canvas visibility toggles (`eeschema.SymbolLibraryControl.showPinNumbers`,
/// `showHiddenPins`, `showHiddenFields`, `showElectricalTypes`; `sch_render_settings.h:83-86`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ViewOpts {
    /// Force showing pin numbers even when `(pin_numbers (hide yes))` is set.
    pub show_pin_numbers: bool,
    /// Render hidden pins (`(pin ... (hide yes))`) in dimmed tint.
    pub show_hidden_pins: bool,
    /// Render hidden properties (`(property ... (effects ... (hide yes)))`) in dimmed tint.
    pub show_hidden_fields: bool,
    /// Annotate pins with their electrical type (`symbol_editor_settings.cpp:38` default `true`).
    pub show_electrical_types: bool,
    /// Show indicator icons beside pin names that have alternate modes (`sch_painter.cpp:1643-1649`).
    pub show_pin_alt_icons: bool,
}

impl Default for ViewOpts {
    fn default() -> Self {
        Self {
            show_pin_numbers: false,
            show_hidden_pins: true,
            show_hidden_fields: true,
            show_electrical_types: true,
            show_pin_alt_icons: true,
        }
    }
}

/// Draw KiCad's pin alternate modes indicator icon (`sch_painter.cpp:870-935`, `aBaseSelected = true`)
/// centered at `center` in canvas Y-down coordinates.
fn draw_pin_alt_icon(pen: &mut Pen, key: u64, color: u32, center: XY, size: f64, vertical: bool) {
    let w = size / 10.0;
    let y_off = size / 4.0;
    let ah = size / 8.0;
    let pt = |x: f64, y: f64| -> XY {
        if vertical {
            // Rotate 270 deg (90 deg CCW in Y-down) matching `ANGLE_270` in `drawAltPinModesIcon`.
            [center[0] + y, center[1] - x]
        } else {
            [center[0] + x, center[1] + y]
        }
    };
    let mut seg = |a: (f64, f64), b: (f64, f64)| {
        pen.push(key, color, Shape::Line(pt(a.0, a.1), pt(b.0, b.1), w));
    };
    let top_r = (size / 2.0, -y_off);
    let btm_r = (size / 2.0, y_off);
    // Top line + arrowhead
    seg(top_r, (-size / 2.0, -y_off));
    seg(top_r, (top_r.0 - ah * 1.2, top_r.1 - ah));
    seg(top_r, (top_r.0 - ah * 1.2, top_r.1 + ah));
    // Bottom line + arrowhead
    seg(btm_r, (0.0, y_off));
    seg(btm_r, (btm_r.0 - ah * 1.2, btm_r.1 - ah));
    seg(btm_r, (btm_r.0 - ah * 1.2, btm_r.1 + ah));
    // Lower branch quarter-arc connecting (-y_off, 0) to (0, +y_off)
    let start_deg = if vertical { 270.0 } else { 180.0 };
    pen.push(key, color, Shape::Arc(center, y_off, start_deg, 90.0, w));
}

/// Human-readable KiCad electrical pin type name (`pin_layout_cache.cpp:1039`).
fn pin_electrical_type_label(raw: &str) -> Option<&'static str> {
    match raw {
        "input" => Some("Input"),
        "output" => Some("Output"),
        "bidirectional" => Some("Bidirectional"),
        "tri_state" => Some("Tri-state"),
        "passive" => Some("Passive"),
        "free" => Some("Free"),
        "unspecified" => Some("Unspecified"),
        "power_in" => Some("Power input"),
        "power_out" => Some("Power output"),
        "open_collector" => Some("Open collector"),
        "open_emitter" => Some("Open emitter"),
        "no_connect" | "unconnected" => Some("Unconnected"),
        _ => None,
    }
}

/// Exact KiCad pin electrical type label, text height (mm), and outward anchor distance (mm)
/// (`pin_layout_cache.cpp:1035-1056`, `default_values.h:68`, `sch_pin.h:50`, `sch_pin.cpp:744-749`),
/// truncating in 100 nm `schIUScale` (10_000 IU/mm) units at each integer division.
fn pin_electrical_type_layout(n: &Sexpr) -> Option<(&'static str, f64, f64)> {
    let etype = pin_electrical_type_label(&n.arg(0))?;
    let name_h = n
        .get("name")
        .and_then(|l| l.at(&["effects", "font", "size"]))
        .and_then(|s| s.num(0))
        .unwrap_or(1.27);
    let name_iu = (name_h * 10_000.0).round() as i64;
    let etype_iu = ((name_iu * 3) / 4).max(7_000); // 0.7 mm floor
    let pen_iu = etype_iu / 8;
    let half_pen_iu = pen_iu / 2;
    const PIN_TEXT_MARGIN_IU: i64 = 1_016; // 4 mil = 0.1016 mm
    const TARGET_RADIUS_IU: i64 = 3_810; // 15 mil = 0.3810 mm
    let dangling = !matches!(n.arg(0).as_str(), "free" | "no_connect" | "unconnected");
    let dangling_iu = if dangling { TARGET_RADIUS_IU / 2 } else { 0 };
    let outward =
        (PIN_TEXT_MARGIN_IU + half_pen_iu + TARGET_RADIUS_IU + dangling_iu) as f64 / 10_000.0;
    let etype_h = etype_iu as f64 / 10_000.0;
    Some((etype, etype_h, outward))
}

/// Of several spaces that end a plain run (before `~{`, `_{`, `^{` or at the end of the line)
/// KiCad keeps the first only: its tokenizer stops when nothing but spaces is left of a run.
fn one_space_after_plain_run(para: &str) -> String {
    let chars: Vec<char> = para.chars().collect();
    let (mut out, mut i, mut depth) = (String::new(), 0, 0usize);
    while i < chars.len() {
        let c = chars[i];
        if c == '{' && (depth > 0 || i > 0 && "~_^".contains(chars[i - 1])) {
            depth += 1;
        } else if c == '}' && depth > 0 {
            depth -= 1;
        }
        out.push(c);
        i += 1;
        if c == ' ' && depth == 0 {
            let spaces = chars[i..].iter().take_while(|&&c| c == ' ').count();
            let rest = &chars[i + spaces..];
            let ends = rest.is_empty() || rest.len() > 1 && "~_^".contains(rest[0]) && rest[1] == '{';
            if !ends {
                out.extend(std::iter::repeat(' ').take(spaces));
            }
            i += spaces;
        }
    }
    out
}

/// Word-wrap text box content to `max_width` mm using KiCad `font.cpp` `LinebreakText` rules:
/// measures with font character width (`size[1]`), subtracts stroke pen thickness, preserves
/// leading/multiple spaces (dropping them only at a line break), and keeps `~{…}` / `_{…}` / `^{…}`
/// markup spans atomic. A word that ends in markup counts the space after it as part of its own
/// width, as KiCad joins that space to the markup before it.
fn wrap_text_box_lines(text: &str, max_width: f64, char_w: f64, pen: f64) -> String {
    if max_width <= 0. || char_w <= 0. {
        return text.to_string();
    }
    let tw = |s: &str| crate::canvas::text_width(s) * char_w;
    let space = tw(" ");
    text.split('\n')
        .map(|para| {
            let mut out = String::new();
            let (mut line, mut pend, mut bury) = (0., String::new(), false);
            // Each word with the space behind it, and whether markup closes right before that space.
            let mut words: Vec<(String, bool)> = Vec::new();
            let mut cur = String::new();
            let mut depth = 0usize;
            let (mut prev, mut closed) = (' ', false);
            for c in one_space_after_plain_run(para).chars() {
                cur.push(c);
                let was_closed = std::mem::take(&mut closed);
                if c == '{' && (depth > 0 || "~_^".contains(prev)) {
                    depth += 1;
                } else if c == '}' && depth > 0 {
                    depth -= 1;
                    closed = depth == 0;
                }
                if c == ' ' && depth == 0 {
                    words.push((std::mem::take(&mut cur), was_closed));
                }
                prev = c;
            }
            if !cur.is_empty() {
                words.push((cur, false));
            }
            for (word, after_markup) in words {
                let ww = if word == " " {
                    space
                } else {
                    tw(word.trim_end()) + if after_markup { space } else { 0. }
                };
                let mut ps = pend.len() as f64 * space;
                if line + ps + ww > max_width - pen && !pend.is_empty() {
                    out.push('\n');
                    line = 0.;
                    pend.clear();
                    ps = 0.;
                    bury = true;
                }
                if word == " " {
                    pend.push(' ');
                } else {
                    if bury {
                        bury = false;
                    } else {
                        out.push_str(&pend);
                        line += ps;
                    }
                    if let Some(x) = word.strip_suffix(' ') {
                        out.push_str(x);
                        pend = " ".into();
                    } else {
                        out.push_str(&word);
                        pend.clear();
                    }
                    line += ww;
                }
            }
            out
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Compute the text anchor inside a symbol `(text_box ...)` in screen `+Y` down coordinates
/// (`sch_textbox.cpp:250-256`, `sch_painter.cpp`).
fn text_box_anchor(
    box_rect: [f64; 4],
    margins: [f64; 4],
    angle_deg: f64,
    justify: &[String],
) -> XY {
    let [x0, y0, x1, y1] = box_rect;
    let [ml, mt, mr, mb] = margins;
    let ix0 = x0 + ml;
    let iy0 = y0 + mt;
    let ix1 = x1 - mr;
    let iy1 = y1 - mb;
    let cx = 0.5 * (x0 + x1);
    let cy = 0.5 * (y0 + y1);
    let has = |k: &str| justify.iter().any(|j| j == k);
    let is_vertical = (angle_deg.rem_euclid(180.) - 90.).abs() < 1.;
    if is_vertical {
        let ax = if has("top") {
            ix0
        } else if has("bottom") {
            ix1
        } else {
            cx
        };
        let ay = if has("left") {
            iy1
        } else if has("right") {
            iy0
        } else {
            cy
        };
        [ax, ay]
    } else {
        let ax = if has("left") {
            ix0
        } else if has("right") {
            ix1
        } else {
            cx
        };
        let ay = if has("top") {
            iy0
        } else if has("bottom") {
            iy1
        } else {
            cy
        };
        [ax, ay]
    }
}

fn draw_text_box(
    pen: &mut Pen,
    key: u64,
    n: &Sexpr,
    pass: usize,
    filled: bool,
    heavy: f64,
    fonts: &str,
) {
    let (p0, p1) = if let (Some(at), Some(sz)) = (n.xy("at"), n.xy("size")) {
        (pen.flip(at), pen.flip([at[0] + sz[0], at[1] + sz[1]]))
    } else if let (Some(s), Some(e)) = (n.xy("start"), n.xy("end")) {
        (pen.flip(s), pen.flip(e))
    } else {
        return;
    };
    let x0 = p0[0].min(p1[0]);
    let y0 = p0[1].min(p1[1]);
    let x1 = p0[0].max(p1[0]);
    let y1 = p0[1].max(p1[1]);
    if pass == usize::from(!filled) {
        let w = stroke_width(n).filter(|w| *w > 0.).unwrap_or(DEFAULT_STROKE);
        let own = |k| n.get(k).and_then(crate::engine::picked);
        let line = own("stroke").unwrap_or(BODY);
        let fill = n.at(&["fill", "type"]).and_then(|t| match t.arg(0).as_str() {
            "background" => Some(FILL),
            "outline" => Some(line),
            "color" => own("fill"),
            _ => None,
        });
        if let Some(fc) = fill {
            pen.push(
                key,
                fc,
                Shape::Rect([0.5 * (x0 + x1), 0.5 * (y0 + y1)], [x1 - x0, y1 - y0], 0., 0.),
            );
        }
        let no_stroke = n
            .at(&["stroke", "type"])
            .is_some_and(|t| t.arg(0) == "none");
        if !no_stroke {
            pen.push(
                key,
                line,
                Shape::Polygon([[x0, y0], [x1, y0], [x1, y1], [x0, y1]].into(), w),
            );
        }
        return;
    }
    if pass != 2 {
        return;
    }
    let (text_h, justify, hide) = effects(n);
    let is_private = matches!(n.items().get(1), Some(Sexpr::Atom(tok)) if tok == "private");
    let text = n
        .items()
        .get(if is_private { 2 } else { 1 })
        .map(Sexpr::text)
        .unwrap_or_default();
    if text.is_empty() {
        return;
    }
    // KiCad sch_textbox.cpp:250-256, parser:2608: absent margins default to 0.8 * text height.
    let def_m = 0.8 * text_h;
    let margins = n
        .get("margins")
        .map(|m| {
            [
                m.num(0).unwrap_or(def_m),
                m.num(1).unwrap_or(def_m),
                m.num(2).unwrap_or(def_m),
                m.num(3).unwrap_or(def_m),
            ]
        })
        .unwrap_or([def_m; 4]);
    let angle = n.get("at").and_then(|a| a.num(2)).unwrap_or(0.);
    let is_vertical = (angle.rem_euclid(180.) - 90.).abs() < 1.;
    let inner_span = if is_vertical {
        (y1 - y0) - (margins[1] + margins[3])
    } else {
        (x1 - x0) - (margins[0] + margins[2])
    };
    let font_node = n.at(&["effects", "font"]);
    let text_w = font_node
        .and_then(|f| f.get("size"))
        .and_then(|s| s.num(1))
        .filter(|&w| w > 0.)
        .unwrap_or(text_h);
    let is_bold = font_node.is_some_and(|f| {
        f.items().iter().skip(1).any(|c| match c {
            Sexpr::Atom(a) => a == "bold",
            Sexpr::List(_) => c.key() == "bold" && c.arg(0) != "no",
        })
    });
    let pen_w = font_node
        .and_then(|f| f.get("thickness"))
        .and_then(|t| t.num(0))
        .filter(|&t| t > 0.)
        .unwrap_or(if is_bold { text_w / 5. } else { text_w / 8. })
        // KiCad's `ClampTextPenSize`
        .min(0.25 * text_w.min(text_h));
    let wrapped = wrap_text_box_lines(&text, inner_span, text_w, pen_w);
    let anchor = text_box_anchor([x0, y0, x1, y1], margins, angle, &justify);
    let own = n.at(&["effects", "font"]).and_then(crate::engine::picked);
    pen.words_with_fonts(
        (key, if hide { HIDDEN } else { own.unwrap_or(BODY) }),
        anchor,
        n,
        &wrapped,
        angle,
        heavy,
        fonts,
    );
}

fn draw_pin(
    pen: &mut Pen,
    key: u64,
    n: &Sexpr,
    offset: f64,
    hide_names: bool,
    hide_numbers: bool,
    pin_markers: bool,
    opts: ViewOpts,
) {
    let Some(at) = n.xy("at").map(|p| pen.flip(p)) else { return };
    let hidden = n.flag("hide");
    if hidden && !opts.show_hidden_pins {
        return;
    }
    let angle = n.get("at").and_then(|a| a.num(2)).unwrap_or(0.);
    let len = n.get("length").and_then(|l| l.num(0)).unwrap_or(2.54);
    let (s, c) = angle.to_radians().sin_cos();
    // `along` runs from the wire end towards the body, `side` to its left on screen.
    let place = |along: f64, side: f64| [at[0] + along * c - side * s, at[1] - along * s - side * c];
    let tint = |on: u32| if hidden { HIDDEN } else { on };
    let line = |pen: &mut Pen, a: XY, b: XY| pen.push(key, tint(PIN), Shape::Line(a, b, DEFAULT_STROKE));
    let shape = n.arg(1);
    let bubble = matches!(shape.as_str(), "inverted" | "inverted_clock");
    let r = 0.635;
    line(pen, at, place(if bubble { len - 2. * r } else { len }, 0.));
    if pin_markers {
        pen.push(key, tint(PIN), Shape::Circle(at, 0.25, 0.05));
    }
    if bubble {
        pen.push(key, tint(PIN), Shape::Circle(place(len - r, 0.), r, DEFAULT_STROKE));
    }
    if matches!(shape.as_str(), "clock" | "inverted_clock" | "clock_low" | "edge_clock_high") {
        line(pen, place(len, r), place(len + 2. * r, 0.));
        line(pen, place(len + 2. * r, 0.), place(len, -r));
    }
    // Low markers lean on the upper side of the line whichever way the pin points.
    let up = if (90. ..270.).contains(&angle.rem_euclid(360.)) { -1. } else { 1. };
    match shape.as_str() {
        "input_low" | "clock_low" => {
            line(pen, place(len - 2. * r, 0.), place(len - 2. * r, 2. * r * up));
            line(pen, place(len - 2. * r, 2. * r * up), place(len, 0.));
        }
        "output_low" => line(pen, place(len, 2. * r * up), place(len - 2. * r, 0.)),
        "non_logic" => {
            line(pen, place(len - r, -r), place(len + r, r));
            line(pen, place(len - r, r), place(len + r, -r));
        }
        _ => {}
    }
    if n.arg(0) == "no_connect" {
        let k = 0.4;
        line(pen, [at[0] - k, at[1] - k], [at[0] + k, at[1] + k]);
        line(pen, [at[0] - k, at[1] + k], [at[0] + k, at[1] - k]);
    }
    // A hidden, zero-length power pin sits on the power glyph. Its labels
    // would obscure that drawing. Keep the selectable ring and the pin table.
    if hidden && len == 0. { return; }
    let upright = if (c.abs()) < 0.5 { 90. } else { 0. };
    let label = |k: &str| {
        let l = n.get(k)?;
        let h = l.at(&["effects", "font", "size"]).and_then(|s| s.num(0)).unwrap_or(1.27);
        Some((l.arg(0), h)).filter(|(t, h)| !t.is_empty() && t != "~" && *h > 0.)
    };
    let above = |h: f64| (h / 2. + 0.25) * up;
    if let (false, Some((text, h))) = (hide_names, label("name")) {
        let icon_center = if offset > 0. {
            // Text reads left to right (or bottom to top), so a pin pointing left or down ends at its body.
            let forward = matches!(angle.rem_euclid(360.) as i32, 0..90 | 90..180);
            let side = if forward { "left" } else { "right" };
            pen.text(key, tint(NAME), place(len + offset, 0.), &text, h, upright, &[side]);
            let name_w = crate::canvas::text_width(&text) * h;
            let icon_size = h.min(1.5);
            place(len + offset + name_w + icon_size * 0.75, 0.)
        } else {
            pen.text(key, tint(NAME), place(len / 2., above(h)), &text, h, upright, &[]);
            let name_w = crate::canvas::text_width(&text) * h;
            let icon_size = h.min(1.5);
            place(len / 2. - name_w * 0.5 - icon_size * 0.75, above(h))
        };
        if opts.show_pin_alt_icons && n.all("alternate").next().is_some() {
            let icon_size = h.min(1.5);
            draw_pin_alt_icon(pen, key, tint(NAME), icon_center, icon_size, upright != 0.);
        }
    }
    if let (false, Some((text, h))) = (hide_numbers && !opts.show_pin_numbers, label("number")) {
        let side = if offset > 0. || hide_names { above(h) } else { -above(h) };
        pen.text(key, tint(NUMBER), place(len / 2., side), &text, h, upright, &[]);
    }
    if opts.show_electrical_types
        && let Some((etype, etype_h, outward)) = pin_electrical_type_layout(n)
    {
        let forward = matches!(angle.rem_euclid(360.) as i32, 0..90 | 90..180);
        let side = if forward { "right" } else { "left" };
        pen.text(
            key,
            tint(PIN),
            place(-outward, 0.),
            etype,
            etype_h,
            upright,
            &[side],
        );
    }
}

fn draw_units(
    pen: &mut Pen,
    cell: &Sexpr,
    unit: Unit,
    own: bool,
    heavy: f64,
    fonts: &str,
    pin_markers: bool,
    opts: ViewOpts,
) {
    let names = cell.get("pin_names");
    let offset = names.and_then(|n| n.get("offset")).and_then(|o| o.num(0)).unwrap_or(0.508);
    let hide_names = names.is_some_and(|n| n.flag("hide"));
    let hide_numbers = cell.get("pin_numbers").is_some_and(|n| n.flag("hide"));
    let shown = |a: u32, b: u32| a == 0 || a == b;
    let parts: Vec<_> = cell
        .items()
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.key() == "symbol" && unit_of(c).is_some_and(|u| shown(u.number, unit.number) && shown(u.style, unit.style))
        })
        .collect();
    // Filled bodies go under everything, then graphics, then pins.
    for pass in 0..3 {
        for (outer, part) in &parts {
            for (inner, n) in part.items().iter().enumerate() {
                let key = if own { id(*outer, inner) } else { 0 };
                let filled = n.at(&["fill", "type"]).is_some_and(|t| matches!(t.arg(0).as_str(), "background" | "color"));
                match n.key() {
                    "" | "unit_name" => {}
                    "pin" if pass == 2 => {
                        draw_pin(pen, key, n, offset, hide_names, hide_numbers, pin_markers, opts)
                    }
                    "text" if pass == 2 => {
                        let hide = effects(n).2;
                        let Some(at) = n.xy("at").map(|p| pen.flip(p)) else { continue };
                        let angle = n.get("at").and_then(|a| a.num(2)).unwrap_or(0.) / 10.;
                        let own = n.at(&["effects", "font"]).and_then(crate::engine::picked);
                        pen.words_with_fonts((key, if hide { HIDDEN } else { own.unwrap_or(BODY) }), at, n, &n.arg(0), angle, heavy, fonts);
                    }
                    "text_box" => {
                        draw_text_box(pen, key, n, pass, filled, heavy, fonts);
                    }
                    "pin" | "text" => {}
                    _ if pass == usize::from(!filled) => {
                        let w = stroke_width(n).filter(|w| *w > 0.).unwrap_or(DEFAULT_STROKE);
                        let own = |k| n.get(k).and_then(crate::engine::picked);
                        let line = own("stroke").unwrap_or(BODY);
                        let fill = n.at(&["fill", "type"]).and_then(|t| match t.arg(0).as_str() {
                            "background" => Some(FILL),
                            "outline" => Some(line),
                            "color" => own("fill"),
                            _ => None,
                        });
                        let first = pen.items.len();
                        pen.graphic(key, n, line, fill, w);
                        if let Some(kind) = n.at(&["fill", "type"]).map(|t| t.arg(0))
                            && matches!(kind.as_str(), "hatch" | "reverse_hatch" | "cross_hatch")
                        {
                            // Open polylines are a series of line segments. Close
                            // only their fill, leaving the stroke as drawn.
                            let polygon;
                            let outline = match &pen.items[first..] {
                                [item] if matches!(item.shape, Shape::Polygon(..) | Shape::Circle(..)) => &item.shape,
                                lines if n.key() == "polyline" && lines.len() >= 2 => {
                                    let mut pts: Vec<_> = lines.iter().filter_map(|i| match i.shape {
                                        Shape::Line(a, ..) => Some(a),
                                        _ => None,
                                    }).collect();
                                    if let Shape::Line(_, b, _) = lines.last().unwrap().shape {
                                        pts.push(b);
                                    }
                                    polygon = Shape::Polygon(pts.into(), w);
                                    &polygon
                                }
                                _ => continue,
                            };
                            let lines = crate::engine::symbol_hatch(&kind, outline, own("fill").unwrap_or(line));
                            pen.dash(first, n);
                            for (shape, color) in lines {
                                pen.push(key, color, shape);
                            }
                        } else {
                            pen.dash(first, n);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// The child symbol new items of this unit go in, made if the symbol has none.
pub fn holder(cell: &mut Sexpr, unit: Unit) -> usize {
    let name = format!("{}_{}_{}", cell.arg(0), unit.number, unit.style);
    let found = cell.items().iter().position(|c| c.key() == "symbol" && unit_of(c) == Some(unit));
    found.unwrap_or_else(|| {
        // Units sit before `embedded_fonts`, which KiCad writes last.
        let at = cell.items().iter().position(|c| c.key() == "embedded_fonts").unwrap_or(cell.items().len());
        cell.items_mut().insert(at, list("symbol", [quote(&name)]));
        at
    })
}

fn style(width: f64, fill: &str) -> [Sexpr; 2] {
    [
        list("stroke", [list("width", [num(width)]), list("type", [atom("default")])]),
        list("fill", [list("type", [atom(fill)])]),
    ]
}

fn xy(key: &str, p: XY) -> Sexpr {
    list(key, p.map(num))
}

/// One past the highest whole pin or pad number in use.
pub fn next_number<'a>(used: impl Iterator<Item = &'a Sexpr>) -> String {
    let top = used.filter_map(|n| n.arg(0).parse::<u32>().ok()).max().unwrap_or(0);
    (top + 1).to_string()
}

/// A passive pin that points right, with the usual sizes.
pub fn new_pin(number: &str, at: XY) -> Sexpr {
    let label = |k: &str, t: &str| list(k, [quote(t), font(1.27)]);
    list("pin", [
        atom("passive"), atom("line"), list("at", [num(at[0]), num(at[1]), num(0.)]), list("length", [num(2.54)]),
        label("name", ""), label("number", number),
    ])
}

pub fn pin_fields(n: &Sexpr) -> Vec<Field> {
    use FieldKind::*;
    let f = |l: &str, p: &[&'static str], i, k| field(n, l, p, i, k);
    [
        f("Number", &["number"], 0, Text),
        f("Name", &["name"], 0, Text),
        f("Type", &[], 0, Choice(PIN_TYPES)),
        f("Shape", &[], 1, Choice(PIN_SHAPES)),
        f("X", &["at"], 0, Length),
        f("Y", &["at"], 1, Length),
        f("Angle", &["at"], 2, Choice(&["0", "90", "180", "270"])),
        f("Length", &["length"], 0, Length),
        f("Number size", &["number", "effects", "font", "size"], 0, Length),
        f("Name size", &["name", "effects", "font", "size"], 0, Length),
        f("Hidden", &["hide"], 0, Flag),
    ].into_iter().flatten().collect()
}

impl Kind for SymbolKind {
    fn tools(&self) -> &'static [(Tool, &'static str, &'static str)] {
        &[
            (Tool::Select, "Select", "Esc"),
            (Tool::Pin, "Pin", "P"),
            (Tool::Line, "Line", "L"),
            (Tool::Rect, "Rectangle", "B"),
            (Tool::Circle, "Circle", "C"),
            (Tool::Arc, "Arc", "A"),
            (Tool::Curve, "Curve", "J"),
            (Tool::Ellipse, "Ellipse", "E"),
            (Tool::EllipseArc, "Elliptical arc", "I"),
            (Tool::Polygon, "Polygon", "G"),
            (Tool::Text, "Text", "T"),
            (Tool::TextBox, "Text box", ""),
            (Tool::Number, "Number pins in order", "U"),
            (Tool::Origin, "Set origin", "O"),
        ]
    }

    fn y(&self) -> f64 {
        -1.
    }

    fn grid(&self) -> f64 {
        1.27
    }

    fn draw(&self, doc: &LibDoc, cell: &Sexpr, unit: Unit) -> Vec<Item> {
        draw_symbol(doc, cell, unit, true, false, ViewOpts::default())
    }

    fn create(&self, cell: &mut Sexpr, tool: Tool, p: &[XY], unit: Unit, _: &str) -> Option<u64> {
        if cell.get("extends").is_some() {
            return None;
        }
        let a = *p.first()?;
        let node = match tool {
            Tool::Pin => {
                let pins = || cell.all("symbol").flat_map(|s| s.all("pin"));
                let number = next_number(pins().filter_map(|p| p.get("number")));
                // Like KiCad, a new pin repeats the last one's type, length and direction.
                let last = pins().last();
                let copy = |k: &str, d: f64| last.and_then(|l| l.get(k)?.num(0)).unwrap_or(d);
                let angle = last.and_then(|l| l.get("at")?.num(2)).unwrap_or(0.);
                let etype = last.map_or("passive".into(), |l| l.arg(0));
                let label = |k: &str, t: &str| list(k, [quote(t), font(1.27)]);
                list(
                    "pin",
                    [
                        atom(&etype),
                        atom("line"),
                        list("at", [num(a[0]), num(a[1]), num(angle)]),
                        list("length", [num(copy("length", 2.54))]),
                        label("name", ""),
                        label("number", &number),
                    ],
                )
            }
            Tool::Line if p.len() > 1 => {
                let pts = list("pts", p.iter().map(|p| xy("xy", *p)));
                list("polyline", std::iter::once(pts).chain(style(0., "none")))
            }
            Tool::Rect if p.len() == 2 => {
                list("rectangle", [xy("start", a), xy("end", p[1])].into_iter().chain(style(0.254, "background")))
            }
            Tool::Circle if p.len() == 2 => {
                let r = (p[1][0] - a[0]).hypot(p[1][1] - a[1]);
                list("circle", [xy("center", a), list("radius", [num(r)])].into_iter().chain(style(0.254, "none")))
            }
            Tool::Arc if p.len() == 3 => {
                let points = [xy("start", a), xy("mid", p[2]), xy("end", p[1])];
                list("arc", points.into_iter().chain(style(0.254, "none")))
            }
            Tool::Curve | Tool::Ellipse | Tool::EllipseArc => {
                let key = match tool {
                    Tool::Curve => "bezier",
                    Tool::Ellipse => "ellipse",
                    _ => "ellipse_arc",
                };
                list(key, shape_nodes(tool, p, self.y())?.into_iter().chain(style(0.254, "none")))
            }
            Tool::Polygon if p.len() > 2 => {
                let pts = list("pts", p.iter().chain([&a]).map(|p| xy("xy", *p)));
                list("polyline", std::iter::once(pts).chain(style(0.254, "background")))
            }
            Tool::Text => list("text", [quote("Text"), list("at", [num(a[0]), num(a[1]), num(0.)]), font(1.27)]),
            Tool::TextBox if p.len() == 2 => {
                let x0 = a[0].min(p[1][0]);
                let y_top = a[1].max(p[1][1]);
                let w = (p[1][0] - a[0]).abs();
                let h = -(p[1][1] - a[1]).abs();
                let margin = 1.27 * 0.8;
                let fx = list(
                    "effects",
                    [
                        list("font", [list("size", [num(1.27), num(1.27)])]),
                        list("justify", [atom("left"), atom("top")]),
                    ],
                );
                list(
                    "text_box",
                    [
                        quote("Text"),
                        list("at", [num(x0), num(y_top), num(0.)]),
                        list("size", [num(w), num(h)]),
                        list("margins", [num(margin), num(margin), num(margin), num(margin)]),
                    ]
                    .into_iter()
                    .chain(style(0., "none"))
                    .chain([fx]),
                )
            }
            _ => return None,
        };
        let outer = holder(cell, unit);
        let parent = &mut cell.items_mut()[outer];
        // KiCad writes a unit's graphics before its pins.
        let at = match tool {
            Tool::Pin => parent.items().len(),
            _ => parent.items().iter().position(|n| n.key() == "pin").unwrap_or(parent.items().len()),
        };
        parent.items_mut().insert(at, node);
        Some(id(outer, at))
    }

    fn holder(&self, cell: &mut Sexpr, unit: Unit) -> usize {
        holder(cell, unit)
    }

    fn rows(&self, cell: &Sexpr) -> Vec<(u64, u32)> {
        let parts = cell.items().iter().enumerate().filter_map(|(o, c)| Some((o, c, unit_of(c).filter(|_| c.key() == "symbol")?)));
        parts
            .flat_map(|(o, c, u)| {
                let pins = c.items().iter().enumerate().filter(|(_, n)| n.key() == "pin");
                pins.map(move |(i, _)| (id(o, i), u.number))
            })
            .collect()
    }

    fn columns(&self) -> &'static [(&'static str, f32)] {
        &[("Number", 70.), ("Name", 150.), ("Type", 110.), ("Shape", 110.), ("X", 70.), ("Y", 70.), ("Angle", 60.), ("Length", 60.), ("Hidden", 60.), ("Number size", 80.), ("Name size", 70.)]
    }

    fn check(&self, cell: &Sexpr) -> Vec<Problem> {
        let mut out = Vec::new();
        let mut say = |error, text: String, id| out.push(Problem { error, text, id });
        let reference = cell.all("property").find(|p| p.arg(0) == "Reference").map(|p| p.arg(1)).unwrap_or_default();
        if reference.is_empty() {
            say(false, "The reference is empty".into(), None);
        } else if reference.ends_with(|c: char| c.is_ascii_digit() || c == '?') {
            say(false, format!("The reference prefix {reference} ends in a digit or ?"), None);
        }
        if cell.get("extends").is_some() {
            return out;
        }
        let pins: Vec<_> = self.rows(cell).into_iter().filter_map(|(id, unit)| {
            let style = unit_of(&cell.items()[(id >> 32) as usize])?.style;
            Some((id, unit, style, super::library::node(cell, id)?))
        }).collect();
        let jumpers = cell.flag("duplicate_pin_numbers_are_jumpers");
        let mut seen: std::collections::HashMap<String, (u32, u32)> = Default::default();
        for &(id, unit, style, pin) in &pins {
            let n = number(pin).unwrap_or_default();
            if let Some(&(u, s)) = seen.get(&n) {
                // The same pin drawn again in the other body style is not a duplicate.
                if !jumpers && !n.is_empty() && (s == style || s == 0 || style == 0) {
                    let place = if u == unit { String::new() } else { format!(" (units {u} and {unit})") };
                    say(true, format!("Pin number {n} is used more than once{place}"), Some(id));
                }
            } else {
                seen.insert(n.clone(), (unit, style));
            }
            let off = |v: f64| ((v / 1.27).round() * 1.27 - v).abs() > 1e-6;
            if pin.xy("at").is_some_and(|p| off(p[0]) || off(p[1])) {
                say(false, format!("Pin {n} is off the 1.27 mm grid, so wires will miss it"), Some(id));
            }
        }
        if cell.get("power").is_some() {
            match &pins[..] {
                [(id, _, _, pin)] => {
                    if !matches!(pin.arg(0).as_str(), "power_in" | "power_out") {
                        say(false, "A power symbol's pin should be a power input or output".into(), Some(*id));
                    }
                }
                pins => say(true, format!("A power symbol should have one pin, not {}", pins.len()), None),
            }
        }
        out
    }

    fn fields(&self, cell: &Sexpr, at: Option<u64>) -> Vec<Field> {
        use FieldKind::*;
        let Some(at) = at else {
            let name = field(cell, "Name", &[], 0, Text);
            let props = cell.all("property").map(|p| {
                let shifted = matches!(p.items().get(1), Some(Sexpr::Atom(a)) if a == "private");
                let (label, value) = property_name_and_value(p);
                Field {
                    label,
                    path: vec!["property:"],
                    index: if shifted { 2 } else { 1 },
                    kind: Text,
                    value,
                }
            });
            let mut settings = vec![
                field(cell, "In BOM", &["in_bom"], 0, Flag),
                field(cell, "On board", &["on_board"], 0, Flag),
                field(cell, "Not simulated", &["exclude_from_sim"], 0, Flag),
            ];
            if cell.get("extends").is_none() {
                settings.extend([
                    field(cell, "Power symbol", &["power"], 0, Named(&[("", "no"), ("global", "global"), ("local", "local")])),
                    field(cell, "Hide pin names", &["pin_names", "hide"], 0, Flag),
                    field(cell, "Hide numbers", &["pin_numbers", "hide"], 0, Flag),
                    field(cell, "Name offset", &["pin_names", "offset"], 0, OptionalLength),
                ]);
            }
            return name.into_iter().chain(props).chain(settings.into_iter().flatten()).collect();
        };
        let Some(n) = super::library::node(cell, at) else { return vec![] };
        let f = |l: &str, p: &[&'static str], i, k| field(n, l, p, i, k);
        let xy = [f("X", &["at"], 0, Length), f("Y", &["at"], 1, Length)];
        let mut out: Vec<Option<Field>> = Vec::new();
        match n.key() {
            "pin" => return pin_fields(n),
            "property" => {
                let shifted = matches!(n.items().get(1), Some(Sexpr::Atom(a)) if a == "private");
                let (name_idx, val_idx) = if shifted { (1, 2) } else { (0, 1) };
                if !OWN_FIELDS.iter().any(|k| k.eq_ignore_ascii_case(&n.arg(name_idx))) {
                    out.push(f("Name", &[], name_idx, Text));
                }
                out.push(f("Value", &[], val_idx, Text));
                out.extend(xy);
                out.extend([
                    f("Angle", &["at"], 2, Number),
                    f("Text height", &["effects", "font", "size"], 0, Length),
                    f("Text width", &["effects", "font", "size"], 1, Length),
                    f("Text color", &["effects", "font", "color"], 0, Color),
                    f("Bold", &["effects", "font", "bold"], 0, Flag),
                    f("Italic", &["effects", "font", "italic"], 0, Flag),
                    f("Hidden", &["hide"], 0, Flag),
                ]);
            }
            "text" => {
                out.push(f("Text", &[], 0, Text));
                out.extend(xy);
                out.push(f("Text height", &["effects", "font", "size"], 0, Length));
                out.push(f("Text width", &["effects", "font", "size"], 1, Length));
                out.push(f("Text color", &["effects", "font", "color"], 0, Color));
                out.push(f("Bold", &["effects", "font", "bold"], 0, Flag));
                out.push(f("Italic", &["effects", "font", "italic"], 0, Flag));
            }
            "text_box" => {
                let text_idx = usize::from(matches!(n.items().get(1), Some(Sexpr::Atom(a)) if a == "private"));
                out.push(f("Text", &[], text_idx, Text));
                out.extend(xy);
                out.push(f("Angle", &["at"], 2, Number));
                out.push(f("Width", &["size"], 0, Length));
                out.push(f("Height", &["size"], 1, Length));
                out.push(f("Line width", &["stroke", "width"], 0, Length));
                out.push(f("Text height", &["effects", "font", "size"], 0, Length));
                out.push(f("Text width", &["effects", "font", "size"], 1, Length));
                out.push(f("Text color", &["effects", "font", "color"], 0, Color));
                out.push(f("Bold", &["effects", "font", "bold"], 0, Flag));
                out.push(f("Italic", &["effects", "font", "italic"], 0, Flag));
            }
            _ => {
                for (l, k) in [("Start", "start"), ("Mid", "mid"), ("End", "end"), ("Centre", "center")] {
                    out.push(f(&format!("{l} X"), &[k], 0, Length));
                    out.push(f(&format!("{l} Y"), &[k], 1, Length));
                }
                out.push(f("Radius", &["radius"], 0, Length));
                for (l, k, kind) in [
                    ("Major radius", "major_radius", Length),
                    ("Minor radius", "minor_radius", Length),
                    ("Rotation", "rotation_angle", Number),
                    ("Start angle", "start_angle", Number),
                    ("End angle", "end_angle", Number),
                ] {
                    out.push(f(l, &[k], 0, kind));
                }
                out.push(f("Line width", &["stroke", "width"], 0, Length));
                if n.get("stroke").is_some() {
                    out.push(f("Line style", &["stroke", "type"], 0, super::library::LINES));
                    out.push(f("Line color", &["stroke", "color"], 0, Color));
                }
                let fills: &'static [&str] = match n.key() {
                    "rectangle" | "circle" | "polyline" => &[
                        "none", "outline", "background", "color", "hatch", "reverse_hatch", "cross_hatch",
                    ],
                    _ => &["none", "outline", "background", "color"],
                };
                out.push(f("Fill", &["fill", "type"], 0, Choice(fills)));
                out.push(f("Fill color", &["fill", "color"], 0, Color));
            }
        }
        out.into_iter().flatten().collect()
    }

    fn settle(&self, before: &Sexpr, after: &mut Sexpr) {
        let (old, new) = (before.arg(0), after.arg(0));
        if old == new || new.is_empty() {
            return;
        }
        for c in after.items_mut().iter_mut().filter(|c| c.key() == "symbol") {
            if let Some(u) = unit_of(c) {
                c.items_mut()[1] = quote(&format!("{new}_{}_{}", u.number, u.style));
            }
        }
        // The Value field follows the name until someone gives it a value of its own.
        // KiCad reads optional bare `private` before the key and matches mandatory field names
        // case-insensitively (`sch_io_kicad_sexpr_parser.cpp:1425-1450`).
        for p in after.items_mut().iter_mut().filter(|c| c.key() == "property") {
            let shifted = matches!(p.items().get(1), Some(Sexpr::Atom(a)) if a == "private");
            let (name_idx, val_idx) = if shifted { (1, 2) } else { (0, 1) };
            if p.arg(name_idx).eq_ignore_ascii_case("Value") && p.arg(val_idx) == old {
                if let Some(slot) = p.items_mut().get_mut(val_idx + 1) {
                    *slot = quote(&new);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::library::{hit, mirror, node, node_mut, set_field, spin, transform};
    use std::path::Path;

    const LIB: &str = r#"(kicad_symbol_lib (version 20251024) (generator "t") (symbol "A" (property "Reference" "U" (at 0 5.08 0) (effects (font (size 1.27 1.27)))) (property "Value" "A" (at 0 -5.08 0) (effects (font (size 1.27 1.27)))) (symbol "A_0_1" (rectangle (start -5.08 2.54) (end 5.08 -2.54) (stroke (width 0.254) (type default)) (fill (type background)))) (symbol "A_1_1" (pin input line (at -7.62 1.27 0) (length 2.54) (name "~{EN}" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27))))))) (symbol "B" (extends "A") (property "Value" "B" (at 0 0 0) (effects (font (size 1.27 1.27))))))"#;
    const UNIT: Unit = Unit { number: 1, style: 1 };

    fn doc() -> LibDoc {
        LibDoc::from_text(Path::new("t.kicad_sym"), LIB).unwrap()
    }

    #[test]
    fn settle_updates_private_and_mixed_case_value_and_fields_shift_private() {
        let raw = r#"(kicad_symbol_lib (version 20251024)
            (symbol "A"
                (property private "Value" "A" (at 0 0 0))
                (property "value" "A" (at 0 0 0))
                (property "VALUE" "A" (at 0 0 0))
                (property "private" "A" (at 0 0 0))
                (property private "Vendor" "Acme" (at 0 0 0))
                (symbol "A_1_1" (pin input line (at 0 0 0) (length 2.54) (name "P") (number "1")))
            )
        )"#;
        let mut d = LibDoc::from_text(Path::new("priv.kicad_sym"), raw).unwrap();
        let idx = d.parts()[0].0;
        // fields() exposes shifted label/value/index for private properties.
        let fields = SymbolKind.fields(d.cell(idx).unwrap(), None);
        let vendor = fields.iter().find(|f| f.label == "Vendor").unwrap();
        assert_eq!(vendor.value, "Acme");
        assert_eq!(vendor.index, 2);

        // Renaming A -> B updates private "Value", "value", "VALUE", and sub-symbol A_1_1,
        // while leaving public property named "private" untouched.
        d.edit(&SymbolKind, idx, |c| {
            c.items_mut()[1] = quote("B");
            Ok(())
        })
        .unwrap();
        let cell = d.cell(idx).unwrap();
        assert_eq!(cell.arg(0), "B");
        assert_eq!(cell.all("symbol").next().unwrap().arg(0), "B_1_1");
        let props: Vec<(String, String)> = cell.all("property").map(property_name_and_value).collect();
        assert_eq!(
            props,
            vec![
                ("Value".into(), "B".into()),
                ("value".into(), "B".into()),
                ("VALUE".into(), "B".into()),
                ("private".into(), "A".into()),
                ("Vendor".into(), "Acme".into()),
            ]
        );
    }

    #[test]
    fn hatched_body_is_still_one_graphic() {
        for (kind, count) in [("hatch", 3), ("reverse_hatch", 3), ("cross_hatch", 6)] {
            let raw = LIB.replace("type background", &format!("type {kind}"));
            let d = LibDoc::from_text(Path::new("t.kicad_sym"), &raw).unwrap();
            let cell = d.cell(d.parts()[0].0).unwrap();
            let items = SymbolKind.draw(&d, cell, UNIT);
            let body = items.iter().find(|i| matches!(i.shape, Shape::Polygon(..))).unwrap();
            assert_eq!(items.iter().filter(|i| i.id == body.id &&
                matches!(i.shape, Shape::Line(_, _, w) if (w-0.127).abs()<1e-8)).count(), count);
            assert_eq!(hit(&items, [0., 0.], 0.01), Some(body.id));
        }
    }

    #[test]
    fn shapes_have_colors_and_line_styles_of_their_own() {
        let mut d = doc();
        let a = d.parts()[0].0;
        let before = d.text();
        let body = SymbolKind.draw(&d, d.cell(a).unwrap(), UNIT).iter().find(|i| matches!(i.shape, Shape::Polygon(..))).unwrap().id;
        let get = |d: &LibDoc, label: &str| SymbolKind.fields(d.cell(a).unwrap(), Some(body)).into_iter().find(|f| f.label == label).unwrap();
        let set = |d: &mut LibDoc, label: &str, value: &str| {
            let f = get(d, label);
            d.edit(&SymbolKind, a, |c| set_field(node_mut(c, body).unwrap(), &f, value))
        };
        assert_eq!(["Line color", "Fill color", "Line style"].map(|l| get(&d, l).value), ["default"; 3]);
        assert!(set(&mut d, "Fill color", "red").unwrap_err().contains("#RRGGBB"));
        set(&mut d, "Fill color", "#C8E6C9").unwrap();
        set(&mut d, "Line color", "#1B5E2080").unwrap();
        set(&mut d, "Line style", "dash-dot").unwrap();
        let text = node(d.cell(a).unwrap(), body).unwrap().compact();
        assert!(text.contains("(stroke (width 0.254) (type dash_dot) (color 27 94 32 0.501961)) (fill (type color) (color 200 230 201 1))"), "{text}");
        let items = SymbolKind.draw(&d, d.cell(a).unwrap(), UNIT);
        assert!(items.iter().any(|i| i.id == body && i.color == 0xc8e6c9ff));
        assert!(items.iter().filter(|i| i.id == body && matches!(i.shape, Shape::Line(..))).count() > 4);
        // Between two marks it is still there to be clicked.
        for x in 0..40 {
            assert_eq!(hit(&items, [-5. + 0.05 * f64::from(x), 2.54], 0.01), Some(body));
        }
        if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
            std::fs::write(Path::new(&out).join("colors.kicad_sym"), d.text()).unwrap();
        }
        // Another kind of fill has no colour, but a hatch keeps it.
        set(&mut d, "Fill", "hatch").unwrap();
        assert_eq!(get(&d, "Fill color").value, "#C8E6C9");
        set(&mut d, "Fill color", "#010203").unwrap();
        assert_eq!(get(&d, "Fill").value, "hatch");
        set(&mut d, "Fill", "background").unwrap();
        assert_eq!(get(&d, "Fill color").value, "default");
        while d.undo() {}
        assert_eq!(d.text(), before);
    }

    #[test]
    fn legacy_alternate_needs_no_new_tokens() {
        let mut d = doc();
        let a = d.parts()[0].0;
        d.edit(&SymbolKind, a, |c| add_alternate(c, true)).unwrap();
        let c = d.cell(a).unwrap();
        assert_eq!(style_count(c), 2);
        assert!(c.get("body_styles").is_none());
        assert!(add_alternate(&mut atom("kicad_symbol_lib"), true).is_err());
    }

    #[test]
    fn alternate_copies_all_units_without_duplicating_shared_items() {
        let mut d = doc();
        let a = d.parts()[0].0;
        let b = d.parts()[1].0;
        d.edit(&SymbolKind, a, |c| {
            holder(c, Unit { number: 2, style: 1 });
            holder(c, Unit { number: 1, style: 0 });
            Ok(())
        }).unwrap();
        let before = d.text();
        assert!(d.edit(&SymbolKind, b, |c| add_alternate(c, false)).is_err());
        d.edit(&SymbolKind, a, |c| add_alternate(c, false)).unwrap();
        let c = d.cell(a).unwrap();
        assert_eq!(style_count(c), 2);
        assert_eq!(c.get("body_styles").unwrap().arg(0), "demorgan");
        assert_eq!(c.all("symbol").count(), 7);
        assert_eq!(c.all("symbol").filter(|n| n.arg(0) == "A_1_0").count(), 1);
        assert!(c.all("symbol").any(|n| n.arg(0) == "A_2_2"));
        assert_eq!(style_count(&d.base(d.cell(b).unwrap()).unwrap()), 2);
        let alt = SymbolKind.draw(&d, c, Unit { number: 1, style: 2 });
        let id = hit(&alt, [-6.5, -1.27], 0.1).unwrap();
        assert_eq!(c.items()[(id >> 32) as usize].arg(0), "A_1_2");
        assert!(d.edit(&SymbolKind, a, |c| add_alternate(c, false)).is_err());
        assert!(d.undo());
        assert_eq!(d.text(), before);
        assert!(d.redo());
        assert_eq!(style_count(d.cell(a).unwrap()), 2);
    }

    #[test]
    fn a_pin_is_drawn_above_the_origin_and_can_be_picked() {
        let d = doc();
        let a = d.parts()[0].0;
        let items = SymbolKind.draw(&d, d.cell(a).unwrap(), UNIT);
        // File Y runs up, the canvas's runs down.
        let pin = hit(&items, [-6.5, -1.27], 0.1).unwrap();
        assert_eq!(node(d.cell(a).unwrap(), pin).unwrap().key(), "pin");
        // A derived symbol shows its parent's body, but only its own fields are its to edit.
        let b = d.parts()[1].0;
        let items = SymbolKind.draw(&d, d.cell(b).unwrap(), UNIT);
        assert!(items.iter().any(|i| matches!(i.shape, Shape::Polygon(..))));
        assert_eq!(hit(&items, [-6.5, -1.27], 0.1), None);
    }

    #[test]
    fn renaming_carries_units_value_and_derived_symbols_and_undoes_whole() {
        let mut d = doc();
        let before = d.text();
        let a = d.parts()[0].0;
        let name = SymbolKind.fields(d.cell(a).unwrap(), None).remove(0);
        d.edit(&SymbolKind, a, |c| set_field(c, &name, "LM358")).unwrap();
        let s = d.text();
        for want in ["\"LM358_0_1\"", "\"LM358_1_1\"", "(extends \"LM358\")", "\"Value\" \"LM358\""] {
            assert!(s.contains(want), "{want}");
        }
        assert!(d.dirty() && d.undo());
        assert_eq!(d.text(), before);
        assert!(!d.dirty() && d.redo() && d.dirty());
        assert!(d.edit(&SymbolKind, a, |c| set_field(c, &name, "B")).unwrap_err().contains("already"));
    }

    #[test]
    fn new_pins_number_themselves_and_turn_with_the_file_axis() {
        let mut d = doc();
        let a = d.parts()[0].0;
        let pin = d.edit(&SymbolKind, a, |c| Ok(SymbolKind.create(c, Tool::Pin, &[[7.62, 0.]], UNIT, ""))).unwrap().unwrap();
        assert_eq!(node(d.cell(a).unwrap(), pin).unwrap().get("number").unwrap().arg(0), "2");
        d.edit(&SymbolKind, a, |c| {
            // 90 degrees counter-clockwise about the origin puts a point on the right at the top.
            transform(node_mut(c, pin).unwrap(), &|p| spin(p, [0., 0.], -90.), 90.);
            Ok(())
        })
        .unwrap();
        assert_eq!(node(d.cell(a).unwrap(), pin).unwrap().get("at").unwrap().compact(), "(at 0 7.62 90)");
    }

    #[test]
    fn settings_are_written_the_way_kicad_reads_them() {
        let mut d = doc();
        let a = d.parts()[0].0;
        let set = |d: &mut LibDoc, label: &str, value: &str| {
            let f = SymbolKind.fields(d.cell(a).unwrap(), None).into_iter().find(|f| f.label == label).unwrap();
            d.edit(&SymbolKind, a, |c| set_field(c, &f, value)).unwrap();
        };
        let before = d.text();
        set(&mut d, "Power symbol", "global");
        set(&mut d, "Hide pin names", "yes");
        set(&mut d, "Name offset", "1");
        let s = d.cell(a).unwrap().compact();
        assert!(s.starts_with(r#"(symbol "A" (power global) (pin_names (hide yes) (offset 1)) (property"#), "{s}");
        set(&mut d, "Power symbol", "no");
        assert!(d.cell(a).unwrap().get("power").is_none());
        while d.undo() {}
        assert_eq!(d.text(), before);
    }

    #[test]
    fn checks_find_duplicate_and_off_grid_pins() {
        let mut d = doc();
        let a = d.parts()[0].0;
        assert_eq!(SymbolKind.check(d.cell(a).unwrap()), []);
        let pin = d.edit(&SymbolKind, a, |c| {
            let pin = SymbolKind.create(c, Tool::Pin, &[[7., 0.]], UNIT, "").unwrap();
            crate::editors::library::set_number(node_mut(c, pin).unwrap(), "1");
            Ok(pin)
        }).unwrap();
        let found = SymbolKind.check(d.cell(a).unwrap());
        assert_eq!(found.iter().map(|p| (p.error, p.id)).collect::<Vec<_>>(), [(true, Some(pin)), (false, Some(pin))]);
    }

    #[test]
    fn mirroring_turns_only_the_pins_that_point_that_way() {
        let mut pin = crate::editors::sexpr::parse("(pin input line (at -5 2 0))").unwrap();
        mirror(&mut pin, [0., 0.], false);
        assert_eq!(pin.compact(), "(pin input line (at 5 2 180))");
        mirror(&mut pin, [0., 0.], true);
        assert_eq!(pin.compact(), "(pin input line (at 5 -2 180))");
    }

    #[test]
    fn a_symbol_with_children_cannot_be_deleted() {
        let mut d = doc();
        let (a, b) = (d.parts()[0].0, d.parts()[1].0);
        assert!(d.remove_symbol(a).is_err());
        d.remove_symbol(b).unwrap();
        d.remove_symbol(a).unwrap();
        assert!(d.parts().is_empty());
        d.undo();
        d.undo();
        assert_eq!(d.parts().len(), 2);
    }

    #[test]
    fn saving_without_a_change_leaves_the_file_alone_and_never_hides_someone_elses() {
        let path = std::env::temp_dir().join(format!("kb-save-{}.kicad_sym", std::process::id()));
        std::fs::write(&path, LIB).unwrap();
        let read = || std::fs::read_to_string(&path).unwrap();
        let mut d = LibDoc::open(&path).unwrap();
        d.add_symbol().unwrap();
        d.undo();
        let mut seen = None;
        d.save(&mut seen).unwrap();
        assert_eq!(read(), LIB);
        d.add_symbol().unwrap();
        std::fs::write(&path, "(kicad_symbol_lib)").unwrap();
        assert!(d.save(&mut seen).unwrap_err().contains("changed on disk"));
        assert_eq!(read(), "(kicad_symbol_lib)");
        // Changed once more before the second save: that was not seen yet, so it is refused too.
        std::fs::write(&path, "(kicad_symbol_lib (version 1))").unwrap();
        assert!(d.save(&mut seen).unwrap_err().contains("changed on disk"));
        assert_eq!(read(), "(kicad_symbol_lib (version 1))");
        d.save(&mut seen).unwrap();
        assert!(!d.dirty() && read().contains("NewSymbol"));
        // What was agreed to for one change does not hold for a later one.
        assert_eq!(seen, None);
        d.add_symbol().unwrap();
        std::fs::write(&path, "(kicad_symbol_lib)").unwrap();
        assert!(d.save(&mut seen).is_err());
        assert_eq!(read(), "(kicad_symbol_lib)");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn symbol_view_opts_toggle_pin_numbers_hidden_pins_and_hidden_fields() {
        let src = r#"(kicad_symbol_lib (version 20241209)
            (symbol "ToggleDemo"
                (pin_numbers (hide yes))
                (property "Reference" "U" (at 0 2 0) (effects (font (size 1.27 1.27))))
                (property "Secret" "HIDDEN_VAL" (at 0 -2 0) (effects (font (size 1.27 1.27)) (hide yes)))
                (property private "Vendor" "Acme" (at 0 -4 0) (effects (font (size 1.27 1.27)) (hide yes)))
                (property "private" "PublicVal" (at 0 -6 0) (effects (font (size 1.27 1.27))))
                (symbol "ToggleDemo_1_1"
                    (pin input line (at -5.08 0 0) (length 2.54)
                        (name "IN" (effects (font (size 1.27 1.27))))
                        (number "7" (effects (font (size 1.27 1.27)))))
                    (pin power_in line (at 0 -5.08 90) (length 2.54) (hide yes)
                        (name "GND" (effects (font (size 1.27 1.27))))
                        (number "8" (effects (font (size 1.27 1.27)))))
                )
            )
            (symbol "DualUnit"
                (property "Reference" "U" (at 0 2 0) (effects (font (size 1.27 1.27))))
                (symbol "DualUnit_1_1"
                    (pin input line (at -5.08 0 0) (length 2.54) (name "A") (number "1"))
                )
                (symbol "DualUnit_2_1"
                    (pin input line (at -5.08 0 0) (length 2.54) (name "B") (number "2"))
                )
            )
            (symbol "NamedUnit"
                (property "Reference" "U" (at 0 2 0) (effects (font (size 1.27 1.27))))
                (symbol "NamedUnit_1_1"
                    (pin input line (at -5.08 0 0) (length 2.54) (name "A") (number "1"))
                )
                (symbol "NamedUnit_2_1"
                    (unit_name "Power")
                    (pin power_in line (at -5.08 0 0) (length 2.54) (name "VCC") (number "2"))
                )
            )
            (symbol "NamedDerived" (extends "NamedUnit")
                (property "Reference" "U" (at 0 2 0) (effects (font (size 1.27 1.27))))
            )
        )"#;
        let doc = LibDoc::from_text(std::path::Path::new("toggle.kicad_sym"), src).unwrap();
        let sym = doc.cell(doc.parts()[0].0).unwrap();
        let dual = doc.cell(doc.parts()[1].0).unwrap();
        let named = doc.cell(doc.parts()[2].0).unwrap();
        let named_derived = doc.cell(doc.parts()[3].0).unwrap();
        let unit = Unit { number: 1, style: 1 };
        let has_text = |items: &[Item], needle: &str| {
            items.iter().any(|i| match &i.shape {
                Shape::Text(_, s, ..) | Shape::Strokes(_, _, _, s) => s == needle,
                _ => false,
            })
        };

        // Default: pin_numbers hidden by symbol, hidden pins/fields & electrical types shown;
        // bare `private` renders "Acme" (not "Vendor"), while quoted `"private"` renders "PublicVal".
        let def = draw_with_opts(&doc, sym, unit, ViewOpts::default());
        assert!(!has_text(&def, "7"));
        assert!(has_text(&def, "GND"));
        assert!(has_text(&def, "HIDDEN_VAL"));
        assert!(has_text(&def, "Acme"));
        assert!(!has_text(&def, "Vendor"));
        assert!(has_text(&def, "PublicVal"));
        assert!(has_text(&def, "Input") || has_text(&def, "Passive") || has_text(&def, "Power input"));

        // show_electrical_types = false hides electrical type annotations.
        let no_etype = draw_with_opts(
            &doc,
            sym,
            unit,
            ViewOpts {
                show_electrical_types: false,
                ..ViewOpts::default()
            },
        );
        assert!(!has_text(&no_etype, "Input"));
        assert!(!has_text(&no_etype, "Passive"));
        assert!(!has_text(&no_etype, "Power input"));

        // show_pin_numbers = true forces pin numbers visible even with (pin_numbers (hide yes)).
        let nums = draw_with_opts(
            &doc,
            sym,
            unit,
            ViewOpts {
                show_pin_numbers: true,
                ..ViewOpts::default()
            },
        );
        assert!(has_text(&nums, "7"));

        // show_hidden_pins = false omits hidden pin completely.
        let no_hid_pin = draw_with_opts(
            &doc,
            sym,
            unit,
            ViewOpts {
                show_hidden_pins: false,
                ..ViewOpts::default()
            },
        );
        assert!(!has_text(&no_hid_pin, "GND"));

        // show_hidden_fields = false hides hidden properties while keeping public fields.
        let no_hid_fld = draw_with_opts(
            &doc,
            sym,
            unit,
            ViewOpts {
                show_hidden_fields: false,
                ..ViewOpts::default()
            },
        );
        assert!(!has_text(&no_hid_fld, "HIDDEN_VAL"));
        assert!(!has_text(&no_hid_fld, "Acme"));
        assert!(has_text(&no_hid_fld, "PublicVal"));

        // draw_for_export omits hidden pins/fields/electrical types and formats Reference via GetFullText (`U?` / `U?B`).
        let exp1 = draw_for_export(&doc, sym, unit);
        assert!(!has_text(&exp1, "GND"));
        assert!(!has_text(&exp1, "HIDDEN_VAL"));
        assert!(!has_text(&exp1, "Input"));
        assert!(!has_text(&exp1, "Passive"));
        assert!(!has_text(&exp1, "Power input"));
        assert!(has_text(&exp1, "U?"));
        let exp2 = draw_for_export(&doc, dual, Unit { number: 2, style: 1 });
        assert!(has_text(&exp2, "U?B"));
        let exp_named = draw_for_export(&doc, named, Unit { number: 2, style: 1 });
        assert!(has_text(&exp_named, "U?Power"));
        let exp_named_derived = draw_for_export(&doc, named_derived, Unit { number: 2, style: 1 });
        assert!(has_text(&exp_named_derived, "U?Power"));
    }

    #[test]
    fn pin_electrical_type_dangling_and_iu_truncation_match_kicad() {
        let lib = r#"(kicad_symbol_lib (version 20241209)
            (symbol "EtypePinTest"
                (symbol "EtypePinTest_1_1"
                    (pin input non_logic (at 0 0 0) (length 2.54)
                        (name "IN" (effects (font (size 1.27 1.27))))
                        (number "1" (effects (font (size 1.27 1.27)))))
                    (pin free line (at 0 10 0) (length 2.54)
                        (name "FREE" (effects (font (size 1.27 1.27))))
                        (number "2" (effects (font (size 1.27 1.27)))))
                    (pin unconnected line (at 0 20 0) (length 2.54)
                        (name "NC" (effects (font (size 1.27 1.27))))
                        (number "3" (effects (font (size 1.27 1.27))))))))"#;
        let doc = LibDoc::from_text(std::path::Path::new("test.kicad_sym"), lib).unwrap();
        let sym = doc.cell(doc.parts()[0].0).unwrap();
        let items = draw_with_opts(&doc, sym, Unit { number: 1, style: 1 }, ViewOpts::default());
        let find_label = |label: &str| -> ([f64; 2], f64) {
            items
                .iter()
                .find_map(|i| match &i.shape {
                    Shape::Text(at, text, size, ..) if text == label => Some((*at, *size)),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing electrical type label {label:?}"))
        };

        // Verify exact KiCad outward anchor and height on each pin S-expr.
        let pins: Vec<&Sexpr> = sym.get("symbol").unwrap().all("pin").collect();
        let (lbl_in, h_in, out_in) = pin_electrical_type_layout(pins[0]).unwrap();
        assert_eq!(lbl_in, "Input");
        assert!((h_in - 0.9525).abs() < 1e-9);
        assert!((out_in - 0.7326).abs() < 1e-9);

        let (lbl_free, h_free, out_free) = pin_electrical_type_layout(pins[1]).unwrap();
        assert_eq!(lbl_free, "Free");
        assert!((h_free - 0.9525).abs() < 1e-9);
        assert!((out_free - 0.5421).abs() < 1e-9);

        let (lbl_nc, h_nc, out_nc) = pin_electrical_type_layout(pins[2]).unwrap();
        assert_eq!(lbl_nc, "Unconnected");
        assert!((h_nc - 0.9525).abs() < 1e-9);
        assert!((out_nc - 0.5421).abs() < 1e-9);

        // Verify all three labels are emitted by draw_with_opts with exact 0.9525 mm height.
        let (_, in_size) = find_label("Input");
        let (_, free_size) = find_label("Free");
        let (_, nc_size) = find_label("Unconnected");
        assert!((in_size - 0.9525).abs() < 1e-9);
        assert!((free_size - 0.9525).abs() < 1e-9);
        assert!((nc_size - 0.9525).abs() < 1e-9);
    }

    #[test]
    fn pin_alt_icon_renders_for_alternates_and_toggles_cleanly() {
        let src = r#"(kicad_symbol_lib (version 20241209)
            (symbol "AltDemo"
                (pin_names (offset 1.016))
                (property "Reference" "U" (at 0 2 0) (effects (font (size 1.27 1.27))))
                (symbol "AltDemo_1_1"
                    (pin bidirectional line (at -5.08 0 0) (length 2.54)
                        (name "PA0" (effects (font (size 3.0 3.0))))
                        (number "1" (effects (font (size 1.27 1.27))))
                        (alternate "USART_TX" output line)
                    )
                    (pin input line (at -5.08 -2.54 0) (length 2.54)
                        (name "PLAIN" (effects (font (size 1.27 1.27))))
                        (number "2" (effects (font (size 1.27 1.27))))
                    )
                    (pin passive line (at -5.08 -5.08 0) (length 2.54)
                        (name "~" (effects (font (size 1.27 1.27))))
                        (number "3" (effects (font (size 1.27 1.27))))
                        (alternate "ALT_TILDE" output line)
                    )
                    (pin input line (at -5.08 -7.62 0) (length 2.54)
                        (name "TINY" (effects (font (size 0.3 0.3))))
                        (number "4" (effects (font (size 1.27 1.27))))
                        (alternate "ALT_TINY" output line)
                    )
                )
            )
        )"#;
        let doc = LibDoc::from_text(Path::new("alt.kicad_sym"), src).unwrap();
        let sym = doc.cell(doc.parts()[0].0).unwrap();
        let unit = Unit { number: 1, style: 1 };
        let alt_arcs = |items: &[Item]| -> Vec<(f64, f64)> {
            items
                .iter()
                .filter_map(|i| match i.shape {
                    Shape::Arc(_, r, _, s, w) if (s - 90.0).abs() < 1e-6 => Some((r, w)),
                    _ => None,
                })
                .collect()
        };
        // Default: show_pin_alt_icons = true draws 2 alt icons:
        // - PA0 (3.0 mm name clamped to 1.5 mm -> r = 0.375 mm, stroke = 0.15 mm)
        // - TINY (0.3 mm name -> r = 0.075 mm, stroke = 0.03 mm, no 0.05 mm floor)
        // PLAIN has no alternates, and "~" has no visible pin name.
        let shown = draw_with_opts(&doc, sym, unit, ViewOpts::default());
        let arcs = alt_arcs(&shown);
        assert_eq!(arcs.len(), 2);
        assert!(arcs.iter().any(|&(r, w)| (r - 0.375).abs() < 1e-6 && (w - 0.15).abs() < 1e-6));
        assert!(arcs.iter().any(|&(r, w)| (r - 0.075).abs() < 1e-6 && (w - 0.03).abs() < 1e-6));

        // Toggled off: no alt icon drawn.
        let hidden = draw_with_opts(
            &doc,
            sym,
            unit,
            ViewOpts {
                show_pin_alt_icons: false,
                ..ViewOpts::default()
            },
        );
        assert!(alt_arcs(&hidden).is_empty());

        // SVG export always omits alt icons.
        let exported = draw_for_export(&doc, sym, unit);
        assert!(alt_arcs(&exported).is_empty());
    }

    #[test]
    fn symbol_text_box_create_anchor_rotate_and_mirror_match_kicad() {
        // 1. Anchor controls: (at 10 20 0)(size 12 -8)(margins 1 2 3 4)
        // Screen box is [10, -20, 22, -12].
        let rect = [10., -20., 22., -12.];
        let margins = [1., 2., 3., 4.];
        let lt = vec!["left".to_string(), "top".to_string()];
        let a0 = text_box_anchor(rect, margins, 0., &lt);
        assert!((a0[0] - 11.).abs() < 1e-9 && (a0[1] - (-18.)).abs() < 1e-9);
        let a90 = text_box_anchor(rect, margins, 90., &lt);
        assert!((a90[0] - 11.).abs() < 1e-9 && (a90[1] - (-16.)).abs() < 1e-9);
        let c0 = text_box_anchor(rect, margins, 0., &[]);
        let c90 = text_box_anchor(rect, margins, 90., &[]);
        assert!((c0[0] - 16.).abs() < 1e-9 && (c0[1] - (-16.)).abs() < 1e-9);
        assert!((c90[0] - 16.).abs() < 1e-9 && (c90[1] - (-16.)).abs() < 1e-9);

        // 2. Tool::TextBox creates (at x0 y_top 0)(size w -h)(margins 1.016 ...)(effects ... (justify left top)).
        let src = r#"(kicad_symbol_lib (version 20261130) (symbol "BoxTest" (symbol "BoxTest_1_1")))"#;
        let mut doc = LibDoc::from_text(Path::new("box.kicad_sym"), src).unwrap();
        let idx = doc.parts()[0].0;
        let unit = Unit { number: 1, style: 1 };
        let mut cell = doc.cell(idx).unwrap().clone();
        let ed = SymbolKind;
        let created = ed.create(&mut cell, Tool::TextBox, &[[10., 12.], [22., 20.]], unit, "");
        assert!(created.is_some());
        let tb = cell
            .all("symbol")
            .flat_map(|s| s.all("text_box"))
            .next()
            .expect("created text_box");
        assert_eq!(tb.arg(0), "Text");
        assert_eq!(tb.xy("at"), Some([10., 20.]));
        assert_eq!(tb.xy("size"), Some([12., -8.]));
        assert!((tb.get("margins").unwrap().num(0).unwrap() - 1.016).abs() < 1e-9);
        let just: Vec<String> = tb
            .at(&["effects", "justify"])
            .unwrap()
            .items()
            .iter()
            .skip(1)
            .map(Sexpr::text)
            .collect();
        assert_eq!(just, vec!["left", "top"]);

        // 3. Rotate toggles 0 <-> 90 in either direction.
        let mut rot_tb = tb.clone();
        crate::editors::library::transform(&mut rot_tb, &|p| p, 90.);
        assert_eq!(rot_tb.get("at").unwrap().num(2), Some(90.));
        crate::editors::library::transform(&mut rot_tb, &|p| p, -90.);
        assert_eq!(rot_tb.get("at").unwrap().num(2), Some(0.));

        // 4. Mirror: horizontal mirror swaps left<->right on 0° only; vertical mirror on 90° only.
        let mut h_mir = tb.clone();
        crate::editors::library::mirror(&mut h_mir, [16., 16.], false);
        assert!(h_mir.at(&["effects", "justify"]).unwrap().items().iter().any(|t| t.text() == "right"));

        let mut v_mir_horiz = tb.clone();
        crate::editors::library::mirror(&mut v_mir_horiz, [16., 16.], true);
        assert!(v_mir_horiz.at(&["effects", "justify"]).unwrap().items().iter().any(|t| t.text() == "left"));

        let mut v_mir_vert = tb.clone();
        crate::editors::library::transform(&mut v_mir_vert, &|p| p, 90.);
        crate::editors::library::mirror(&mut v_mir_vert, [16., 16.], true);
        assert!(v_mir_vert.at(&["effects", "justify"]).unwrap().items().iter().any(|t| t.text() == "right"));

        // 5. Rotating a legacy `(start 10 20)(end 22 12)` private text_box 90° CCW around (0,0)
        // upgrades it to `(at -20 22 90)(size 8 -12)` and removes `start`/`end`.
        let mut legacy = crate::editors::sexpr::parse(
            r#"(text_box private "X" (start 10 20) (end 22 12) (stroke (width 0) (type default)) (fill (type none)) (effects (font (size 1.27 1.27))))"#,
        )
        .unwrap();
        let rot90 = |[x, y]: XY| [-y, x];
        crate::editors::library::transform(&mut legacy, &rot90, 90.);
        assert!(legacy.get("start").is_none());
        assert!(legacy.get("end").is_none());
        assert_eq!(legacy.xy("at"), Some([-20., 22.]));
        assert_eq!(legacy.get("at").unwrap().num(2), Some(90.));
        assert_eq!(legacy.xy("size"), Some([8., -12.]));

        // 6. Word-wrapping uses font width (not height), subtracts pen width, preserves
        // leading spaces, and keeps `~{…}` / `_{…}` / `^{…}` atomic.
        let wide_split = wrap_text_box_lines("AB CD", 6.0, 2.0, 2.0 / 8.0);
        assert_eq!(wide_split, "AB\nCD");
        let indent = wrap_text_box_lines("  hi", 20.0, 1.27, 1.27 / 8.0);
        assert_eq!(indent, "  hi");
        let overbar = wrap_text_box_lines("pre ~{CHIP SELECT}", 10.0, 1.27, 1.27 / 8.0);
        assert_eq!(overbar, "pre\n~{CHIP SELECT}");
        // Two widths where KiCad 17.4 breaks one word earlier after an overbar.
        for (text, width, lines) in [
            (
                "per output enable antenna ~{CHIP SELECT} keepout per used area",
                30.15,
                "per output enable antenna\n~{CHIP SELECT} keepout per\nused area",
            ),
            (
                "must max antenna see ~{CHIP SELECT} input must boot note",
                29.49,
                "must max antenna see\n~{CHIP SELECT} input must\nboot note",
            ),
        ] {
            assert_eq!(wrap_text_box_lines(text, width, 1.27, 1.27 / 8.0), lines);
        }
        // Several spaces stay between words, one is left before markup and at the end.
        let spaces = wrap_text_box_lines("a  b  ~{C  D}  ~{E}  f  ", 100.0, 1.27, 1.27 / 8.0);
        assert_eq!(spaces.trim_end(), "a  b ~{C  D} ~{E}  f");
        let explicit = wrap_text_box_lines("a\nb", 100.0, 1.27, 1.27 / 8.0);
        assert_eq!(explicit, "a\nb");

        // 7. Drawing a private text_box and a legacy `(start)(end)` text_box emits borders + text.
        let priv_src = r#"(kicad_symbol_lib (version 20261130)
            (symbol "PrivLegacy"
                (symbol "PrivLegacy_1_1"
                    (text_box private "Private note" (at 0 10 0) (size 20 -8) (stroke (width 0.2) (type default)) (fill (type none)) (effects (font (size 1.27 1.27)) (justify left top)))
                    (text_box "Legacy box" (start 0 -2) (end 15 -10) (stroke (width 0.2) (type default)) (fill (type none)) (effects (font (size 1.27 1.27))))
                )
            )
        )"#;
        let priv_doc = LibDoc::from_text(Path::new("priv.kicad_sym"), priv_src).unwrap();
        let priv_cell = priv_doc.cell(priv_doc.parts()[0].0).unwrap();
        let drawn = draw_with_opts(&priv_doc, priv_cell, unit, ViewOpts::default());
        let polys = drawn
            .iter()
            .filter(|i| matches!(i.shape, Shape::Polygon(_, _)))
            .count();
        let texts = drawn
            .iter()
            .filter(|i| matches!(i.shape, Shape::Strokes(_, _, _, _)))
            .count();
        assert_eq!(polys, 2, "expected 2 text_box borders");
        assert!(texts >= 2, "expected text strokes for both private and legacy text boxes");
    }
}
