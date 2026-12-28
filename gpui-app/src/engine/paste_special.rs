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
/// Power symbols and the like are numbered whatever becomes of the others (`sch_reference_list.cpp:1246`):
/// either the reference starts with `#`, or the library definition (following `(extends ...)` chains) has `(power)`.
pub(super) fn always(n: &Sexpr, definitions: &[Sexpr]) -> bool {
    if reference(n).starts_with('#') {
        return true;
    }
    let Some(lib_name) = clipboard::name_of(n) else {
        return false;
    };
    // When `fit_definition` emits an unqualified alias (e.g. `MY_1`), fall back to `lib_id`'s namespace
    // for resolving relative `(extends "GND")` (`p1798321245`, `p1798321721`), trying `prefix:base` first
    // so an unrelated bare `GND` without `(power)` never shadows `power:GND`.
    let mut lib_prefix: Option<String> = lib_name
        .split_once(':')
        .map(|(l, _)| l.to_owned())
        .or_else(|| {
            n.get("lib_id")
                .map(|l| l.arg(0))
                .and_then(|s| s.split_once(':').map(|(l, _)| l.to_owned()))
        });
    let mut visited = HashSet::new();
    let mut current = lib_name;
    for _ in 0..16 {
        if !visited.insert(current.clone()) {
            break;
        }
        let Some(def) = definitions.iter().find(|d| d.arg(0) == current) else {
            break;
        };
        if def.get("power").is_some() {
            return true;
        }
        let Some(base) = def.get("extends").map(|e| e.arg(0)).filter(|s| !s.is_empty()) else {
            break;
        };
        current = if let Some((prefix, _)) = base.split_once(':') {
            lib_prefix = Some(prefix.to_owned());
            base
        } else if let Some(prefix) = lib_prefix.as_deref() {
            let qualified = format!("{prefix}:{base}");
            if definitions.iter().any(|d| d.arg(0) == qualified) {
                qualified
            } else {
                base
            }
        } else {
            base
        };
    }
    false
}

/// Plain `Ctrl+V` on a schematic when `eeschema.EditorControl.annotateAutomatically` is off
/// (`sch_editor_control.cpp:2650,2813-2825`):
/// - If any instance reference of a pasted symbol is absent from `existing_refs` (e.g. a Cut `R17`
///   pasted back into the same sheet), keep its annotation as written.
/// - Otherwise (e.g. a Copied `R17` whose original remains in the schematic), clear its reference to `R?`.
/// - Prepends `(references_as_written yes)` so `renumber_clip` still numbers `always()` power symbols.
pub fn clear_taken_for_sheet(clip: &str, existing_refs: &HashSet<String>) -> R<String> {
    let mut whole = sexpr::parse(&format!("(clip {}\n)", without_note(clip))).map_err(|e| e.to_string())?;
    for sym in parts(&mut whole).filter(|n| n.key() == "symbol") {
        let mut inst_refs: Vec<String> = sym
            .get("instances")
            .into_iter()
            .flat_map(|i| i.all("project"))
            .flat_map(|p| p.all("path"))
            .filter_map(|path| path.get("reference").map(|r| r.arg(0)))
            .filter(|r| !r.is_empty())
            .collect();
        if inst_refs.is_empty() {
            let prop_ref = reference(sym);
            if !prop_ref.is_empty() {
                inst_refs.push(prop_ref);
            }
        }
        let keep = !inst_refs.is_empty() && inst_refs.iter().any(|r| !existing_refs.contains(r));
        if !keep {
            placement::unnumber(sym);
        }
    }
    Ok(list(NOTE, [atom("yes")]).to_file() + &text(&whole))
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

#[cfg(test)]
mod auto_annotate_tests {
    use super::*;

    #[test]
    fn always_follows_extends_for_custom_power_symbol() {
        let base_gnd = sexpr::parse(r#"(symbol "power:GND" (power))"#).unwrap();
        let derived_pwr = sexpr::parse(r#"(symbol "power:MY_GND" (extends "GND"))"#).unwrap();
        let ordinary = sexpr::parse(r#"(symbol "Device:R")"#).unwrap();
        let defs = [base_gnd, derived_pwr, ordinary];

        let sym_derived = sexpr::parse(r#"(symbol (lib_id "power:MY_GND") (property "Reference" "PWR1"))"#).unwrap();
        let sym_ordinary = sexpr::parse(r#"(symbol (lib_id "Device:R") (property "Reference" "R1"))"#).unwrap();
        let sym_hash = sexpr::parse(r##"(symbol (lib_id "Device:R") (property "Reference" "#G1"))"##).unwrap();
        assert!(always(&sym_derived, &defs), "derived custom power symbol PWR1 must always annotate");
        assert!(!always(&sym_ordinary, &defs));
        assert!(always(&sym_hash, &defs));

        // Bare alias `MY_1` extending relative `GND` with `lib_id "power:MY"`, alongside an unrelated
        // bare `GND` without `(power)` and a direct `(power)` bare alias `DIR_1` (`p1798321245`, `p1798321721`).
        let bare_unrelated = sexpr::parse(r#"(symbol "GND")"#).unwrap();
        let bare_alias_derived = sexpr::parse(r#"(symbol "MY_1" (extends "GND"))"#).unwrap();
        let bare_alias_direct = sexpr::parse(r#"(symbol "DIR_1" (power))"#).unwrap();
        let alias_defs = [
            bare_unrelated,
            bare_alias_derived,
            bare_alias_direct,
            sexpr::parse(r#"(symbol "power:GND" (power))"#).unwrap(),
        ];
        let sym_bare_derived = sexpr::parse(
            r#"(symbol (lib_name "MY_1") (lib_id "power:MY") (property "Reference" "PWR1"))"#,
        )
        .unwrap();
        let sym_bare_direct = sexpr::parse(
            r#"(symbol (lib_name "DIR_1") (lib_id "power:DIR") (property "Reference" "PWR2"))"#,
        )
        .unwrap();
        assert!(always(&sym_bare_derived, &alias_defs), "bare MY_1 extending relative GND must resolve power:GND over bare GND");
        assert!(always(&sym_bare_direct, &alias_defs), "bare DIR_1 with direct (power) must always annotate");
    }

    #[test]
    fn clear_taken_for_sheet_clears_copied_ref_but_keeps_cut_ref() {
        let clip = r#"(symbol (lib_id "Device:R") (at 10 10 0) (unit 1) (uuid "00000000-0000-0000-0000-000000000010")
  (property "Reference" "R17" (at 10 10 0))
  (instances (project "p" (path "/root" (reference "R17") (unit 1))))
)"#;
        // Copied R17 while original R17 remains in schematic -> cleared to R?.
        let existing_present: HashSet<String> = ["R17".to_owned()].into_iter().collect();
        let copied = clear_taken_for_sheet(clip, &existing_present).unwrap();
        assert!(copied.contains("(references_as_written yes)"));
        assert!(copied.contains(r#"(property "Reference" "R?""#), "copied R17 should clear to R?: {copied}");
        assert!(copied.contains(r#"(reference "R?")"#), "copied instance R17 should clear to R?: {copied}");

        // Cut R17 (absent from existing refs) pasted back into same sheet -> keeps R17!
        let existing_absent: HashSet<String> = ["R1".to_owned()].into_iter().collect();
        let cut = clear_taken_for_sheet(clip, &existing_absent).unwrap();
        assert!(cut.contains("(references_as_written yes)"));
        assert!(cut.contains(r#"(property "Reference" "R17""#), "cut R17 should stay R17: {cut}");
        assert!(cut.contains(r#"(reference "R17")"#), "cut instance R17 should stay R17: {cut}");
    }
}
