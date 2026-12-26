//! What a sheet has but does not show, for View > Show Hidden Pins and Show Hidden Fields, and what goes
//! away with its directive labels.
use super::*;
use crate::canvas::class;
use crate::editors::sexpr::{Sexpr, atom, list, quote};

/// KiCad's colour for hidden things.
pub(crate) const HIDDEN: u32 = 0x737378ff;

fn is_hide(n: &Sexpr) -> bool {
    n.key() == "hide" || matches!(n, Sexpr::Atom(a) if a == "hide")
}
fn hidden(p: &Sexpr) -> bool {
    p.flag("hide") || p.get("effects").is_some_and(|e| e.flag("hide"))
}
fn private(p: &Sexpr) -> bool {
    matches!(p.items().get(1), Some(Sexpr::Atom(a)) if a == "private")
}
fn is_field(n: &Sexpr) -> bool {
    n.key() == "property"
}
fn unhide(n: &mut Sexpr) {
    let mut at = 0;
    n.items_mut().retain(|c| {
        at += 1;
        // The name and the text of a field come first and can say anything.
        at <= 3 && c.key() != "hide" || !is_hide(c)
    });
    if let Some(e) = n.get_mut("effects") {
        e.items_mut().retain(|c| !is_hide(c));
    }
}
/// Hidden fields are seen, those that are seen are hidden.
fn turn_over(field: &mut Sexpr, wanted: bool) {
    let show = wanted && hidden(field) && !private(field);
    unhide(field);
    if !show {
        field.items_mut().push(list("hide", [atom("yes")]));
    }
}
/// Of a definition only its hidden pins, to be seen.
fn only_hidden_pins(def: &mut Sexpr, wanted: bool) {
    let Sexpr::List(children) = def else { return };
    children.retain_mut(|n| match n.key() {
        "symbol" => {
            only_hidden_pins(n, wanted);
            true
        }
        "pin" => {
            let keep = wanted && n.flag("hide");
            n.items_mut().retain(|c| !is_hide(c));
            keep
        }
        "arc" | "bezier" | "circle" | "polyline" | "rectangle" | "text" | "text_box" => false,
        _ => true,
    });
}
/// The field of a label or a sheet as a text of the sheet: where it stands does not depend on its owner.
fn as_text(field: &Sexpr) -> Option<Sexpr> {
    let said = field.arg(1);
    // The pages a global label is on are not known here.
    if !hidden(field) || private(field) || said.is_empty() || said.contains("${INTERSHEET_REFS}") {
        return None;
    }
    let said = if field.flag("show_name") { format!("{}: {said}", field.arg(0)) } else { said };
    let mut effects = field.get("effects")?.clone();
    effects.items_mut().retain(|c| !is_hide(c));
    Some(list("text", [quote(&said), field.get("at")?.clone(), effects, board_edits::fresh()]))
}
/// The sheet with nothing on it but what is hidden.
fn left(whole: &Sexpr, pins: bool, fields: bool) -> Sexpr {
    let mut out = vec![];
    for n in whole.items().iter().skip(1) {
        match n.key() {
            "version" | "generator" | "generator_version" | "uuid" | "paper" | "title_block" => out.push(n.clone()),
            "lib_symbols" => {
                let mut n = n.clone();
                n.items_mut().iter_mut().filter(|d| d.key() == "symbol").for_each(|d| only_hidden_pins(d, pins));
                out.push(n);
            }
            "symbol" => {
                let mut n = n.clone();
                n.items_mut().iter_mut().filter(|c| is_field(c)).for_each(|f| turn_over(f, fields));
                out.push(n);
            }
            "sheet" | "label" | "global_label" | "hierarchical_label" | "netclass_flag" | "directive_label" if fields => out.extend(n.all("property").filter_map(as_text)),
            _ => {}
        }
    }
    list(whole.key(), out)
}

impl Doc {
    /// The shapes of the hidden pins, with the icons of those that have alternates, and of the hidden fields of this sheet.
    pub(super) fn unseen(&mut self, pins: bool, icons: bool, fields: bool) -> R<Vec<Item>> {
        if self.kind != KB_DOC_SCHEMATIC || !(pins || fields) {
            return Ok(vec![]);
        }
        let whole = sexpr::parse(&decode_snapshot(self.render()?)?).map_err(|e| e.to_string())?;
        let mut doc = Doc { folder: self.folder.clone(), here: self.here.clone(), project: self.project.clone(), place: self.place.clone(), ..Doc::default() };
        let text = left(&whole, pins, fields).to_file();
        status("read the hidden items", unsafe { api().kb_doc_open_bytes(text.as_ptr(), text.len(), &mut doc.h) })?;
        doc.refresh()?;
        let scene = doc.scene.take().ok_or("The hidden items cannot be drawn")?;
        let icons = if pins && icons { doc.pin_icons()? } else { vec![] };
        Ok(scene.items().iter().cloned().chain(icons).map(|i| Item { id: 0, color: HIDDEN, ..i }).collect())
    }

    /// What `canvas::class` calls each item of a sheet: only what goes away with its directive labels.
    pub(super) fn sheet_classes(&self) -> Vec<u16> {
        let node = |t: &Raw| (t.parent == KB_NONE).then(|| self.expression(*t).ok()).flatten();
        let flags: Vec<Option<XY>> = self.items.iter().map(|t| {
            let n = (t.kind == KB_ITEM_LABEL).then(|| node(t)).flatten()?;
            matches!(n.key(), "netclass_flag" | "directive_label").then(|| n.xy("at")).flatten()
        }).collect();
        let at: Vec<XY> = flags.iter().flatten().copied().collect();
        if at.is_empty() {
            return vec![];
        }
        let mut out: Vec<u16> = Vec::with_capacity(self.items.len());
        for (t, flag) in self.items.iter().zip(&flags) {
            let goes = flag.is_some()
                || out.get(t.parent as usize).is_some_and(|c| *c != 0)
                || t.kind == KB_ITEM_GRAPHIC && node(t).is_some_and(|n| only_carries(&n, &at));
            out.push(if goes { class::DIRECTIVES } else { 0 });
        }
        out
    }
}
/// Whether this is a rule area that is there for the directive labels on its edge alone.
fn only_carries(n: &Sexpr, flags: &[XY]) -> bool {
    let is = |word: &str| n.get(word).is_some_and(|v| v.arg(0) == "yes");
    let not = |word: &str| n.get(word).is_some_and(|v| v.arg(0) == "no");
    if n.key() != "rule_area" || is("exclude_from_sim") || is("dnp") || not("in_bom") || not("on_board") {
        return false;
    }
    let Some(pts) = n.at(&["polyline", "pts"]) else { return false };
    let pts: Vec<XY> = pts.all("xy").filter_map(|p| Some([p.num(0)?, p.num(1)?])).collect();
    // KiCad allows five of its units of 100 nm.
    let near = |p: XY, a: XY, b: XY| {
        let (u, v) = (b[0] - a[0], b[1] - a[1]);
        let k = (((p[0] - a[0]) * u + (p[1] - a[1]) * v) / (u * u + v * v).max(1e-12)).clamp(0., 1.);
        (p[0] - a[0] - k * u).hypot(p[1] - a[1] - k * v) <= 0.0005 + 1e-9
    };
    let edges = pts.iter().zip(pts.iter().cycle().skip(1));
    flags.iter().any(|&p| edges.clone().any(|(&a, &b)| near(p, a, b)))
}

#[cfg(test)]
#[path = "unseen_tests.rs"]
mod tests;
