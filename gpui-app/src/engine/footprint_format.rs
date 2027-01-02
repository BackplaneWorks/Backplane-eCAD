//! A library's footprint in the format of the board it goes on. KiCad reads some words by the number at the head of
//! the file (`m_requiredVersion` in `pcb_io_kicad_sexpr_parser.cpp`), so taken over as they are they say something else.
use super::*;
use crate::editors::sexpr::{Sexpr, atom, list, num, quote};
use crate::editors::text_style::{BOLDER, PLAIN_PEN};

/// The last version where 0 stood for "as the board has it".
const NOUGHT_INHERITS: i64 = 20240201;
/// Footprints have a `transform` from here on, and before that a place `at` and their zones in board coordinates.
pub(super) const TRANSFORMED: i64 = 20260616;
/// Board/footprint PNG `pHYs` DPI precision cutoff.
pub(super) const PICTURE_DPI_SINCE: i64 = 20260623;
/// Files that do not say their version, as KiCad 5 wrote them.
const UNSAID: i64 = 0;

/// The version of a footprint's file, which may be a library list around it.
pub(super) fn version_of(file: &Sexpr) -> i64 {
    let said = |n: &Sexpr| n.get("version").and_then(|v| v.arg(0).parse::<i64>().ok());
    said(file).max(file.get("footprint").and_then(said)).unwrap_or(UNSAID)
}

/// Footprints have points from here on.
const POINTS: i64 = 20250901;
pub(crate) const NO_POINTS: &str = "Reference points were left out: this board has an older format, which has none. They only mark places on a drawing layer";

/// Takes the points out of a library's footprint for a board of version `to` that can have none, as KiCad does when it writes an
/// older format. Whether there were any.
pub(super) fn leave_points(footprint: &mut Sexpr, to: i64) -> bool {
    if to >= POINTS || footprint.get("point").is_none() {
        return false;
    }
    let gone: Vec<String> = footprint.all("point").filter_map(|p| p.get("uuid").map(|u| u.arg(0))).collect();
    footprint.items_mut().retain(|c| c.key() != "point");
    for group in footprint.items_mut().iter_mut().filter(|c| c.key() == "group") {
        if let Some(members) = group.get_mut("members") {
            members.items_mut().retain(|m| !gone.contains(&m.text()));
        }
    }
    true
}

/// `footprint` says on a board of version `to` what it said in a file of version `from`, or the reason why it cannot.
pub(super) fn fit(footprint: &mut Sexpr, from: i64, to: i64) -> R<()> {
    if from > to {
        holds(footprint, "", to)?;
        lighten(footprint, to);
    }
    let crossed = |since: i64| from < since && since <= to;
    if crossed(20200826) && footprint.get("attr").is_none_or(|a| a.items().len() < 2) {
        footprint.set(list("attr", [atom("through_hole")]));
    }
    if crossed(20210606) {
        texts(footprint, &mut |t| *t = new_bars(t));
    }
    if crossed(20210926) {
        old_arcs(footprint);
    }
    if crossed(20220427) {
        if let Some(p) = footprint.get_mut("private_layers") {
            p.items_mut().retain(|l| !matches!(l.text().as_str(), "Edge.Cuts" | "Margin"));
        }
    }
    if crossed(20220816) && footprint.get("net_tie_pad_groups").is_none() && footprint.get("tags").is_some_and(|t| t.arg(0).starts_with("net tie")) {
        let pads: Vec<String> = footprint.all("pad").map(|p| p.arg(0)).collect();
        if !pads.is_empty() {
            footprint.items_mut().push(list("net_tie_pad_groups", [quote(&pads.join(", "))]));
        }
    }
    if crossed(20230620) {
        old_fields(footprint);
    }
    for child in footprint.items_mut() {
        // The angle that round thermals have when nothing is said is another since KiCad 7.
        if crossed(20211015)
            && child.key() == "pad"
            && child.arg(2) == "custom"
            && child.get("thermal_bridge_angle").is_none()
            && child.at(&["options", "anchor"]).is_some_and(|a| a.arg(0) == "circle")
        {
            child.items_mut().push(list("thermal_bridge_angle", [num(90.)]));
        }
        if crossed(20230825) && child.key() == "fp_text_box" {
            let there = child.at(&["stroke", "width"]).and_then(|w| w.num(0)).unwrap_or(0.) >= 0.;
            child.set(list("border", [atom(if there { "yes" } else { "no" })]));
        }
    }
    noughts(footprint, from, to)?;
    for child in footprint.items_mut().iter_mut().filter(|c| c.key() == "pad") {
        noughts(child, from, to)?;
    }
    let (thin, picture) = (PLAIN_PEN as i64, PICTURE_DPI_SINCE);
    if (from < thin) != (to < thin) {
        pens(footprint, to < thin);
    }
    if (from < picture) != (to < picture) {
        pictures(footprint, to < picture);
    }
    Ok(())
}

/// Own clearances and margins of nothing.
fn noughts(n: &mut Sexpr, from: i64, to: i64) -> R<()> {
    let nought = |c: &Sexpr| {
        matches!(c.key(), "clearance" | "solder_mask_margin" | "solder_paste_margin" | "solder_paste_margin_ratio" | "solder_paste_ratio") && c.num(0) == Some(0.)
    };
    if from <= NOUGHT_INHERITS && to > NOUGHT_INHERITS {
        n.items_mut().retain(|c| !nought(c));
    } else if from > NOUGHT_INHERITS && to <= NOUGHT_INHERITS && n.items().iter().any(nought) {
        return Err(newer("A clearance or margin of 0", false));
    }
    Ok(())
}

/// Bold letters are drawn 1.6 times as wide as written from `PLAIN_PEN` on, and as written before.
pub(super) fn pens(n: &mut Sexpr, wide: bool) {
    if n.key() == "font" {
        // Outline fonts have no pen.
        if n.flag("bold") && n.get("face").is_none() {
            // In whole nanometres, as KiCad has them.
            if let Some(w) = n.get("thickness").and_then(|t| t.num(0)).map(|w| (w * 1e6).round()).filter(|w| *w > 1.) {
                let w = if wide { w * BOLDER } else { w / BOLDER };
                n.set(list("thickness", [num(w.round().max(2.) / 1e6)]));
            }
        }
        return;
    }
    n.items_mut().iter_mut().filter(|c| matches!(c, Sexpr::List(_))).for_each(|c| pens(c, wide));
}

/// PNGs say their dots per metre, of which KiCad once lost the part below a hundred.
pub(super) fn pictures(n: &mut Sexpr, back: bool) {
    if n.key() == "image" {
        let data: String = n.get("data").into_iter().flat_map(|d| d.items().iter().skip(1)).map(Sexpr::text).collect();
        if let Some((was, is)) = densities(&data) {
            let scale = n.get("scale").and_then(|s| s.num(0)).filter(|s| *s != 0.).unwrap_or(1.);
            n.set(list("scale", [num(if back { scale * was / is } else { scale * is / was })]));
        }
        return;
    }
    for image in n.items_mut().iter_mut().filter(|c| c.key() == "image") {
        pictures(image, back);
    }
}
/// Dots per inch as KiCad read them and as it does, where they differ.
fn densities(base64: &str) -> Option<(f64, f64)> {
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD.decode(base64).ok()?;
    let mut at = png.starts_with(b"\x89PNG\r\n\x1a\n").then_some(8)?;
    loop {
        let size = u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?) as usize;
        match png.get(at + 4..at + 8)? {
            b"pHYs" => {
                let body = png.get(at + 8..at + 17)?;
                let metre = u32::from_be_bytes(body[..4].try_into().ok()?);
                if body[8] != 1 || metre < 200 {
                    return None;
                }
                let (was, is) = ((f64::from(metre / 100) * 2.54).round(), (f64::from(metre) / 100. * 2.54).round());
                return (was != is).then_some((was, is));
            }
            b"IDAT" => return None,
            _ => at = at.checked_add(size)?.checked_add(12)?,
        }
    }
}

/// What the footprint shows.
fn texts(footprint: &mut Sexpr, to: &mut dyn FnMut(&mut String)) {
    for t in footprint.items_mut().iter_mut().filter(|t| matches!(t.key(), "fp_text" | "property") && t.items().len() > 2) {
        let at = if matches!(&t.items()[2], Sexpr::Atom(a) if a == "locked") && t.items().len() > 3 { 3 } else { 2 };
        let mut words = t.items()[at].text();
        to(&mut words);
        t.items_mut()[at] = quote(&words);
    }
}
/// `~RST~` was what `~{RST}` is now. As `ConvertToNewOverbarNotation`.
fn new_bars(old: &str) -> String {
    let (mut out, mut open) = (String::new(), false);
    if old == "~" {
        return old.into();
    }
    let mut rest = old.chars().peekable();
    while let Some(c) = rest.next() {
        match (c, rest.peek()) {
            ('~', Some('~')) => {
                rest.next();
                // Written in the new way by then.
                if rest.peek() == Some(&'{') {
                    return old.into();
                }
                out.push('~');
            }
            ('~', Some('{')) => return old.into(),
            ('~', _) => {
                out.push_str(if open { "}" } else { "~{" });
                open = !open;
            }
            (' ' | '}' | ')', _) if open => {
                out.push('}');
                out.push(c);
                open = false;
            }
            _ => out.push(c),
        }
    }
    if open {
        out.push('}');
    }
    out
}

/// Arcs once had their centre, first end and angle, also those that pads are drawn with.
fn old_arcs(n: &mut Sexpr) {
    if matches!(n.key(), "fp_arc" | "gr_arc") {
        return old_footprint::arc(n);
    }
    n.items_mut().iter_mut().filter(|c| matches!(c.key(), "fp_arc" | "pad" | "primitives" | "gr_arc")).for_each(old_arcs);
}

/// Before parts had fields, what symbols said was kept unseen, and some of it was not for the board.
fn old_fields(footprint: &mut Sexpr) {
    footprint.items_mut().retain(|p| {
        p.key() != "property" || !matches!(p.arg(0).as_str(), "ki_keywords" | "ki_locked" | "ki_description" | "Sheetfile" | "Sheet file" | "Sheetname" | "Sheet name")
    });
    for p in footprint.items_mut().iter_mut().filter(|p| p.key() == "property" && p.get("effects").is_none() && !p.arg(0).starts_with("ki_")) {
        if p.get("at").is_none() {
            p.items_mut().extend([list("at", [num(0.), num(0.), num(0.)]), list("layer", [quote("F.Fab")])]);
        }
        p.set(list("hide", [atom("yes")]));
        p.items_mut().push(list("effects", [list("font", [list("size", [num(1.27), num(1.27)])])]));
    }
}

fn newer(what: &str, own: bool) -> String {
    format!("{what}{} cannot be on a board of an older format. Use Upgrade File Format first", if own { "" } else { " in this footprint" })
}
/// An error if the item has something to see or to make that boards of version `to` do not know.
pub(super) fn holds(n: &Sexpr, parent: &str, to: i64) -> R<()> {
    let key = n.key();
    let value = |k: &str| n.get(k).map(|v| v.arg(0)).unwrap_or_default();
    let has = |k: &str| n.get(k).is_some();
    let shape = key.starts_with("fp_") || key.starts_with("gr_");
    let news = [
        (20240202, "A table", key == "table"),
        (20240609, "Tenting", key == "pad" && has("tenting")),
        (20240706, "A file", key == "embedded_files" && n.items().len() > 1),
        (20250210, "A knocked-out text box", matches!(key, "fp_text_box" | "gr_text_box") && value("knockout") == "yes"),
        (20250222, "A hatched shape", shape && value("fill").ends_with("hatch")),
        (20250818, "A layer stack", key == "stackup" && parent == "footprint"),
        (20250829, "A rounded rectangle", shape && key.ends_with("_rect") && n.get("radius").and_then(|r| r.num(0)).is_some_and(|r| r != 0.)),
        (20250901, "A point", key == "point" && parent == "footprint"),
        (20250914, "A barcode", key == "barcode"),
        (20251101, "A backdrill", key == "pad" && ["backdrill", "tertiary_drill", "front_post_machining", "back_post_machining"].into_iter().any(has)),
        (20260410, "An extruded 3D body", key == "model" && value("type") == "extruded"),
        (20260508, "An ellipse", key.ends_with("_ellipse") || key.ends_with("_ellipse_arc")),
        (20260513, "A thieving zone", key == "zone" && n.at(&["fill", "mode"]).is_some_and(|m| m.arg(0) == "thieving")),
        (20260603, "A knocked-out table cell", key == "table_cell" && value("knockout") == "yes"),
        (20260624, "A geometric constraint", key == "constraint"),
        (20260728, "A grid item", key == "grid_item"),
        (20260816, "A via stitch generator", key == "generated" && value("type") == "via_stitch"),
        (20260818, "A line ending", shape && (has("start_shape") || has("end_shape"))),
        (20260830, "A via stack generator", key == "generated" && value("type") == "via_stack"),
        (20260901, "A drill chart", key == "drill_chart"),
        (20260901, "A drill map", key == "drill_map"),
        (20261025, "A turned or see-through picture", key == "image" && (has("rotate") || has("opacity"))),
        (20261030, "A stackup table", key == "stackup_table"),
        (20261031, "A non-component pad", key == "pad" && n.arg(1) == "non_component"),
    ];
    if let Some(n) = news.iter().find(|n| to < n.0 && n.2) {
        return Err(newer(n.1, key == "generated" || parent == "kicad_pcb"));
    }
    n.items().iter().filter(|c| matches!(c, Sexpr::List(_))).try_for_each(|c| holds(c, key, to))
}
/// Without what older boards do not know and what is neither seen nor made. KiCad does not open files with such words.
pub(super) fn lighten(n: &mut Sexpr, to: i64) {
    let key = n.key().to_owned();
    n.items_mut().retain(|c| {
        let since = match (key.as_str(), c.key()) {
            ("attr", _) if c.text() == "exclude_from_sim" => 20260828,
            ("variant", "exclude_from_sim") => 20260828,
            (_, "custom_property") => 20260831,
            ("footprint", "height") => 20261017,
            ("footprint", "grid_item") => 20260728,
            ("footprint", "variant") => 20260101,
            ("footprint", "units") => 20250909,
            ("footprint", "jumper_pad_groups" | "duplicate_pad_numbers_are_jumpers") => 20250324,
            ("footprint", "embedded_fonts" | "embedded_files") => 20240706,
            ("pad", "sim_electrical_type") => 20260521,
            ("pad", "die_delay") => 20250401,
            ("pad", "property") if c.arg(0) == "pad_prop_pressfit" => 20250811,
            // Those that `holds` lets pass say what older files leave unsaid.
            ("fill", "thieving") => 20260513,
            ("table_cell", "knockout") => 20260603,
            ("fp_text_box" | "gr_text_box", "knockout") => 20250210,
            ("fp_rect" | "gr_rect", "radius") => 20250829,
            _ => 0,
        };
        to >= since
    });
    n.items_mut().iter_mut().filter(|c| matches!(c, Sexpr::List(_))).for_each(|c| lighten(c, to));
    // Drop an `(attr)` left empty after stripping unsupported flags.
    n.items_mut().retain(|c| c.key() != "attr" || c.items().len() > 1);
}

/// The first of these names, in order, and how many more there are.
pub(super) fn named(mut all: Vec<String>) -> String {
    all.sort_by_key(|n| crate::editors::library::natural(n));
    let more = all.len().saturating_sub(8);
    all.truncate(8);
    if more > 0 { format!("{} and {more} more", all.join(", ")) } else { all.join(", ") }
}

/// What to tell about a repaired board: parts whose zones and points may be elsewhere, and parts that stayed as they were.
pub(super) fn to_look_at(doubtful: Vec<String>, left: Vec<String>) -> Option<String> {
    let mut told = vec![];
    if !doubtful.is_empty() {
        told.push(format!("Check the keepout areas, zones and points of {}: they can be in the wrong place. Update these footprints from the library to put them right", named(doubtful)));
    }
    if !left.is_empty() {
        told.push(format!("KiCad 10 cannot open this board because of {}: scaled, or with two places. Replace these footprints", named(left)));
    }
    (!told.is_empty()).then(|| told.join(". "))
}

#[cfg(test)]
#[path = "footprint_format_tests.rs"]
mod tests;

#[test]
fn holds_and_lighten_enforce_kicad10_cutoffs() {
    // Variant `exclude_from_sim` (yes & no) stripped below 20260828 while keeping `dnp`,
    // and empty `(attr)` pruned cleanly.
    let fp_src = r#"(footprint "R:R_0603"
        (attr exclude_from_sim)
        (variant (name "A") (exclude_from_sim no) (dnp yes))
        (variant (name "B") (exclude_from_sim yes)))"#;
    let mut fp_old = sexpr::parse(fp_src).unwrap();
    lighten(&mut fp_old, 20260206);
    assert!(fp_old.get("attr").is_none(), "empty attr pruned");
    let vars: Vec<&Sexpr> = fp_old.all("variant").collect();
    assert_eq!(vars.len(), 2);
    assert!(vars[0].get("exclude_from_sim").is_none());
    assert_eq!(vars[0].get("dnp").unwrap().arg(0), "yes");
    assert!(vars[1].get("exclude_from_sim").is_none());

    let mut fp_new = sexpr::parse(fp_src).unwrap();
    lighten(&mut fp_new, 20260828);
    assert!(fp_new.get("attr").is_some());
    assert!(fp_new.all("variant").all(|v| v.get("exclude_from_sim").is_some()));

    // Board-level cutoffs: drill_chart/drill_map (20260901) vs stackup_table (20261030),
    // grid_item (20260728), via_stitch (20260816), via_stack (20260830) vs tuning_pattern.
    let drill_chart = sexpr::parse("(drill_chart (at 0 0))").unwrap();
    let drill_map = sexpr::parse("(drill_map (at 0 0))").unwrap();
    let stackup = sexpr::parse("(stackup_table (at 0 0))").unwrap();
    let grid = sexpr::parse("(grid_item (at 0 0))").unwrap();
    let stitch = sexpr::parse("(generated (type via_stitch))").unwrap();
    let vstack = sexpr::parse("(generated (type via_stack))").unwrap();
    let tuning = sexpr::parse("(generated (type tuning_pattern))").unwrap();

    assert!(holds(&drill_chart, "kicad_pcb", 20260206).is_err());
    assert!(holds(&drill_map, "kicad_pcb", 20260206).is_err());
    assert!(holds(&drill_chart, "kicad_pcb", 20260901).is_ok());
    assert!(holds(&drill_map, "kicad_pcb", 20260901).is_ok());
    assert!(holds(&stackup, "kicad_pcb", 20260901).is_err());
    assert!(holds(&stackup, "kicad_pcb", 20261030).is_ok());
    assert!(holds(&grid, "kicad_pcb", 20260206).is_err());
    assert!(holds(&grid, "kicad_pcb", 20260728).is_ok());
    assert!(holds(&stitch, "kicad_pcb", 20260815).is_err());
    assert!(holds(&stitch, "kicad_pcb", 20260816).is_ok());
    assert!(holds(&vstack, "kicad_pcb", 20260829).is_err());
    assert!(holds(&vstack, "kicad_pcb", 20260830).is_ok());
    assert!(holds(&tuning, "kicad_pcb", 20260206).is_ok());

    // Bold stroke-font pens scale 1.6x in both directions on top-level `gr_text`.
    let mut gr_text = sexpr::parse(
        r#"(gr_text "Hi" (at 0 0) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15) (bold yes))))"#,
    )
    .unwrap();
    pens(&mut gr_text, true);
    let wide = gr_text.at(&["effects", "font", "thickness"]).unwrap().num(0).unwrap();
    assert!((wide - 0.24).abs() < 1e-4, "expected 0.15 * 1.6 = 0.24, got {wide}");
    pens(&mut gr_text, false);
    let back = gr_text.at(&["effects", "font", "thickness"]).unwrap().num(0).unwrap();
    assert!((back - 0.15).abs() < 1e-4, "expected round-trip 0.15, got {back}");
}
