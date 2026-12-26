//! KiCad's Paste Special: what becomes of the reference designators, and on a board of the nets, of what is pasted.
use super::*;
use crate::editors::sexpr::{Sexpr, atom, list, quote};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum References {
    /// Those that are taken count on to the next free one.
    #[default]
    Unique,
    /// As they are, also when others have them.
    Keep,
    Clear,
}

/// Goes before the clip of a sheet, for the paste that comes later: its symbols keep what is written there.
pub(super) const NOTE: &str = "references_as_written";

fn every(n: &mut Sexpr, change: &mut impl FnMut(&mut Sexpr)) {
    change(n);
    if let Sexpr::List(children) = n {
        children.iter_mut().for_each(|c| every(c, change));
    }
}
/// The parts of a clip, which is one file or several expressions in a row.
fn parts(whole: &mut Sexpr) -> impl Iterator<Item = &mut Sexpr> {
    whole.items_mut().iter_mut().skip(1).flat_map(|n| match n.key() {
        "kicad_pcb" | "kicad_sch" => n.items_mut().iter_mut().collect::<Vec<_>>(),
        _ => vec![n],
    })
}
fn text(whole: &Sexpr) -> String {
    whole.items().iter().skip(1).map(Sexpr::to_file).collect()
}
fn reference(n: &Sexpr) -> String {
    let field = n.all("property").find(|p| p.arg(0) == "Reference").or_else(|| n.all("fp_text").find(|t| t.arg(0) == "reference"));
    field.map(|p| p.arg(1)).unwrap_or_default()
}
fn call(n: &mut Sexpr, name: &str) {
    for p in n.items_mut().iter_mut().filter(|p| p.key() == "property" && p.arg(0) == "Reference" || p.key() == "fp_text" && p.arg(0) == "reference") {
        if let Some(said) = p.items_mut().get_mut(2) {
            *said = quote(name);
        }
        // The letters of the old one.
        p.items_mut().retain(|c| c.key() != "render_cache");
    }
}
/// As KiCad's `StrNumCmp` without regard to case: runs of digits by their number.
fn in_order(a: &str, b: &str) -> std::cmp::Ordering {
    let pieces = |s: &str| {
        let mut out: Vec<(u64, char)> = vec![];
        let mut digits = false;
        for c in s.chars() {
            match (c.to_digit(10), digits) {
                (Some(d), true) => {
                    let last = &mut out.last_mut().expect("a digit came before").0;
                    *last = last.saturating_mul(10).saturating_add(u64::from(d));
                }
                (Some(d), false) => out.push((u64::from(d), '0')),
                (None, _) => out.push((0, c.to_ascii_uppercase())),
            }
            digits = c.is_ascii_digit();
        }
        out
    };
    let (a, b) = (pieces(a), pieces(b));
    let differ = a.iter().zip(&b).find(|(x, y)| x != y);
    differ.map_or(a.len().cmp(&b.len()), |(x, y)| if x.1 == y.1 { x.0.cmp(&y.0) } else { x.1.cmp(&y.1) })
}
/// The footprints whose reference is on the board get the next free one, as `BOARD_REANNOTATE_TOOL` does it.
fn make_unique(footprints: &mut [&mut Sexpr], taken: impl IntoIterator<Item = String>) {
    let mut taken: HashSet<String> = taken.into_iter().collect();
    footprints.sort_by(|a, b| {
        let [p, q] = [&**a, &**b].map(|n| n.xy("at").unwrap_or_default());
        in_order(&reference(a), &reference(b)).then(q[1].total_cmp(&p[1])).then(p[0].total_cmp(&q[0]))
    });
    for n in footprints {
        let mut name = reference(n);
        if !taken.contains(&name) {
            continue;
        }
        let stem = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '?').to_owned();
        let digits = name.find(|c: char| c.is_ascii_digit()).map(|i| &name[i..]);
        let mut number: u32 = digits.and_then(|d| d.parse().ok()).unwrap_or(0);
        while taken.contains(&name) {
            number += 1;
            name = format!("{stem}{number}");
        }
        call(n, &name);
        taken.insert(name);
    }
}
/// `clip` for a board where `taken` are the references.
fn for_board(clip: &str, how: References, no_nets: bool, taken: Vec<String>) -> R<String> {
    let mut whole = sexpr::parse(&format!("(clip {clip}\n)")).map_err(|e| e.to_string())?;
    if no_nets {
        // Drawings on copper have nets too.
        let has_net = |n: &Sexpr| matches!(n.key(), "segment" | "arc" | "via" | "zone" | "footprint") || n.key().starts_with("gr_");
        for n in parts(&mut whole).filter(|n| has_net(n)) {
            every(n, &mut |n| {
                if let Sexpr::List(children) = n {
                    children.retain(|c| !matches!(c.key(), "net" | "net_name"));
                }
            });
        }
    }
    let mut footprints: Vec<&mut Sexpr> = parts(&mut whole).filter(|n| n.key() == "footprint").collect();
    match how {
        References::Keep => {}
        References::Clear => footprints.iter_mut().for_each(|n| call(n, "REF**")),
        References::Unique => make_unique(&mut footprints, taken),
    }
    Ok(text(&whole))
}
/// `clip` for a sheet. What is unique is known when it is put down.
fn for_sheet(clip: &str, how: References) -> R<String> {
    let mut whole = sexpr::parse(&format!("(clip {}\n)", without_note(clip))).map_err(|e| e.to_string())?;
    if how == References::Unique {
        return Ok(text(&whole));
    }
    if how == References::Clear {
        parts(&mut whole).filter(|n| n.key() == "symbol").for_each(placement::unnumber);
    }
    Ok(list(NOTE, [atom("yes")]).to_file() + &text(&whole))
}
/// Repeat Last Item numbers what it puts down, however the first one came.
pub(super) fn without_note(clip: &str) -> &str {
    let rest = clip.trim_start().strip_prefix('(').and_then(|c| c.strip_prefix(NOTE)).and_then(|c| c.split_once(')'));
    rest.map_or(clip, |r| r.1)
}
/// Power symbols and the like are numbered whatever becomes of the others.
pub(super) fn always(n: &Sexpr, definitions: &[Sexpr]) -> bool {
    let name = clipboard::name_of(n);
    reference(n).starts_with('#') || definitions.iter().any(|d| Some(d.arg(0)) == name && d.get("power").is_some())
}

impl Doc {
    /// What is on the clipboard as it is to be pasted here.
    pub(super) fn special_clip(&mut self, clip: &str, how: References, no_nets: bool) -> R<String> {
        if self.kind != KB_DOC_BOARD {
            return for_sheet(clip, how);
        }
        let taken = if how == References::Unique { self.numbered()?.into_iter().map(|n| n.reference).collect() } else { vec![] };
        for_board(clip, how, no_nets, taken)
    }
}

#[cfg(test)]
#[path = "paste_special_tests.rs"]
mod tests;
