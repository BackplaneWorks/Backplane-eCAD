//! How a drawn shape of a board looks: its fill, the style of its line, and whether the solder mask is open over
//! it. Text boxes and tables have line styles too.
use super::board_edits::{length, yes};
use super::exposed;
use super::*;
use crate::editors::sexpr::{Sexpr, atom, list};

/// The words of the file, then those shown.
const FILLS: [(&str, &str); 5] = [("no", "none"), ("yes", "solid"), ("hatch", "hatch"), ("reverse_hatch", "reverse hatch"), ("cross_hatch", "cross-hatch")];
const STYLES: [(&str, &str); 5] = [("solid", "solid"), ("dash", "dashed"), ("dot", "dotted"), ("dash_dot", "dash-dot"), ("dash_dot_dot", "dash-dot-dot")];
/// Before this a shape was filled or not.
const HATCHED_SINCE: i64 = 20250222;
pub(super) const FILL: &str = "Fill";
const LINE: &str = "Line style";
const OPEN: &str = "Soldermask opening";
const MARGIN: &str = "Soldermask margin";
/// The lines of a table that have a style, and those of a text box.
const FRAMES: [(&str, &str, &str); 3] = [("gr_text_box", "Border style", ""), ("table", "Border style", "border"), ("table", "Separator style", "separators")];

pub(super) fn choices(key: &str) -> Vec<String> {
    let of = |all: &[(&str, &str)]| all.iter().map(|c| c.1.to_owned()).collect();
    match key {
        FILL => of(&FILLS),
        LINE | "Border style" | "Separator style" => of(&STYLES),
        OPEN => vec!["yes".into(), "no".into()],
        _ => vec![],
    }
}
fn drawn(n: &Sexpr) -> bool {
    matches!(n.key(), "gr_line" | "gr_arc" | "gr_circle" | "gr_rect" | "gr_poly" | "gr_curve" | "gr_ellipse" | "gr_ellipse_arc")
}
fn fillable(n: &Sexpr) -> bool {
    matches!(n.key(), "gr_circle" | "gr_rect" | "gr_poly" | "gr_ellipse")
}
fn fill(n: &Sexpr) -> &'static str {
    let Some(f) = n.get("fill") else {
        // Files from before there was a word for it.
        let thin = n.at(&["stroke", "width"]).or(n.get("width")).and_then(|w| w.num(0)) == Some(0.);
        let on = match n.key() {
            "gr_poly" => n.get("layer").is_none_or(|l| l.arg(0) != "Edge.Cuts"),
            "gr_rect" | "gr_circle" => thin,
            _ => false,
        };
        return FILLS[usize::from(on)].1;
    };
    match &*f.arg(0) {
        "solid" => "solid",
        w => FILLS.iter().find(|c| c.0 == w).map_or("none", |c| c.1),
    }
}
fn style(n: Option<&Sexpr>) -> String {
    let word = n.and_then(|n| n.at(&["stroke", "type"])).map(|t| t.arg(0)).unwrap_or_default();
    STYLES.iter().find(|s| s.0 == word).unwrap_or(&STYLES[0]).1.into()
}
/// The outer copper layer that a shape is on.
fn outer(n: &Sexpr) -> Option<String> {
    exposed::copper(n).filter(|l| exposed::mask_over(l).is_some())
}

pub(super) fn properties(n: &Sexpr) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut add = |k: &str, v: String| out.push((k.to_owned(), v));
    for (_, key, part) in FRAMES.iter().filter(|f| f.0 == n.key()) {
        add(key, style(if part.is_empty() { Some(n) } else { n.get(part) }));
    }
    if !drawn(n) {
        return out;
    }
    add(LINE, style(Some(n)));
    if fillable(n) {
        add(FILL, fill(n).into());
    }
    if outer(n).is_some() {
        let open = exposed::is_open(n);
        add(OPEN, if open { "yes" } else { "no" }.into());
        if open {
            add(MARGIN, exposed::margin(n).map_or(String::new(), |m| m.to_string()));
        }
    }
    out
}
/// The word of the file for what a person chose.
fn word(all: &[(&'static str, &str)], value: &str) -> R<&'static str> {
    let plain = |s: &str| s.trim().to_lowercase().replace([' ', '_'], "-");
    all.iter().find(|c| plain(c.1) == plain(value) || plain(c.0) == plain(value)).map(|c| c.0).ok_or_else(|| {
        format!("Use {}", all.iter().map(|c| c.1).collect::<Vec<_>>().join(", "))
    })
}
fn put_style(n: &mut Sexpr, value: &str) -> R<()> {
    let word = word(&STYLES, value)?;
    n.get_mut("stroke").ok_or("This item has no line")?.set(list("type", [atom(word)]));
    Ok(())
}
/// Sets one of these. False when it is none of them.
pub(super) fn set(n: &mut Sexpr, key: &str, value: &str, version: i64) -> R<bool> {
    if let Some((_, _, part)) = FRAMES.iter().find(|f| f.0 == n.key() && f.1 == key) {
        let of = if part.is_empty() { n } else { n.get_mut(part).ok_or("This table has no such lines")? };
        return put_style(of, value).map(|_| true);
    }
    if !drawn(n) {
        return Ok(false);
    }
    match key {
        LINE => put_style(n, value)?,
        FILL if !fillable(n) => return Err("Only closed shapes can be filled".into()),
        FILL => {
            let word = word(&FILLS, value)?;
            if version < HATCHED_SINCE && !matches!(word, "yes" | "no") {
                return Err("This board's file is from before hatched shapes. Save it in the newest KiCad first".into());
            }
            // An older reader knows only its own words for these.
            let word = match (word, n.get("fill").map(|f| f.arg(0)).as_deref()) {
                ("yes", Some("solid" | "none")) => "solid",
                ("no", Some("solid" | "none")) => "none",
                _ => word,
            };
            // A line of no width means filled, so without a fill there has to be one.
            if matches!(word, "no" | "none") && n.at(&["stroke", "width"]).and_then(|w| w.num(0)) == Some(0.) {
                return Err("Give the shape a line width first: without one it would not be seen".into());
            }
            let fill = list("fill", [atom(word)]);
            match n.items().iter().position(|c| c.key() == "stroke") {
                Some(at) if n.get("fill").is_none() => n.items_mut().insert(at + 1, fill),
                _ => n.set(fill),
            }
        }
        OPEN | MARGIN => {
            let copper = outer(n).ok_or("Only a shape on F.Cu or B.Cu has solder mask over it")?;
            let (open, margin) = match key {
                OPEN => (yes(value)?, exposed::margin(n)),
                _ if value.trim().is_empty() => (exposed::is_open(n), None),
                _ => (true, Some(length(value)?)),
            };
            exposed::lay(n, &copper, open, margin);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

#[cfg(test)]
#[path = "shape_looks_tests.rs"]
mod tests;
