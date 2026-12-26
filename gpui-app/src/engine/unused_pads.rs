//! KiCad's Remove Unused Pads: vias and pads with a hole go without copper on the layers where
//! nothing joins them, or have it everywhere again.
use super::pads::{ORDER, put};
use super::padstack::VIA;
use super::*;
use crate::editors::sexpr::{Sexpr, atom, list};
use std::collections::HashMap;

/// The change of this name, for a via, a footprint with all its pads, or one pad, has one of `WORDS`.
/// No field of a footprint is called this.
pub const KEY: &str = "kicad-blood:unused-copper";
const WORDS: [&str; 3] = ["keep all", "keep outer", "remove all"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Keep {
    /// Copper on every layer.
    All,
    /// On the first and last layer, and where something joins it.
    Outer,
    Joined,
}
impl Keep {
    pub fn word(self) -> &'static str {
        WORDS[self as usize]
    }
    fn of(word: &str) -> R<Self> {
        [Self::All, Self::Outer, Self::Joined].into_iter().find(|k| k.word() == word).ok_or_else(|| format!("Unknown copper: {word}"))
    }
}

/// A via, or a pad with a hole.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ring {
    /// The via or the footprint.
    pub item: u64,
    /// The pad by itself, 0 for a via.
    pub pad: u64,
    /// `None` for a via with copper on its first and last layer only, whatever joins it between, and
    /// for a file that does not say it in full.
    pub keep: Option<Keep>,
}

/// Whether a via has a layer between its ends, or a pad has a hole with copper. `copper` is from the
/// front, as the numbers of layers are not in the order of the board.
fn may_change(n: &Sexpr, copper: &[String]) -> bool {
    if n.key() == "pad" {
        return n.arg(1) == "thru_hole";
    }
    let through = !["blind", "buried", "micro"].iter().any(|t| n.items().iter().any(|c| matches!(c, Sexpr::Atom(a) if a == t)));
    let at = |i: usize| n.get("layers").and_then(|l| copper.iter().position(|c| *c == l.arg(i)));
    match (at(0), at(1)) {
        (Some(a), Some(b)) if !through => a.abs_diff(b) > 1,
        _ => copper.len() > 2,
    }
}
fn now(n: &Sexpr) -> Option<Keep> {
    match (n.flag("start_end_only"), n.flag("remove_unused_layers") || n.flag("remove_unused_layer"), n.flag("keep_end_layers")) {
        (true, ..) => None,
        // KiCad takes the second word alone for both. It never writes that, and plots here do not follow it.
        (_, false, _) if n.get("keep_end_layers").is_some() => None,
        (_, false, _) => Some(Keep::All),
        (_, _, true) => Some(Keep::Outer),
        _ => Some(Keep::Joined),
    }
}
fn change(n: &mut Sexpr, to: Keep) {
    let pad = n.key() == "pad";
    let order: &[&str] = if pad { &ORDER } else { &VIA };
    let yes = |key: &str, on: bool| list(key, [atom(if on { "yes" } else { "no" })]);
    let less = to != Keep::All;
    // Where a zone joins it, which only a fill knows.
    let joined = n.get("zone_layer_connections").cloned().unwrap_or_else(|| list("zone_layer_connections", []));
    n.items_mut().retain(|c| !matches!(c.key(), "remove_unused_layer" | "start_end_only"));
    put(n, order, "remove_unused_layers", (pad || less).then(|| yes("remove_unused_layers", less)));
    put(n, order, "keep_end_layers", less.then(|| yes("keep_end_layers", to == Keep::Outer)));
    put(n, order, "zone_layer_connections", less.then_some(joined));
}
/// For a via, or a footprint with all its pads or with the one in this place.
pub(super) fn set(n: &mut Sexpr, only: Option<usize>, word: &str, copper: &[String]) -> R<()> {
    let to = Keep::of(word)?;
    let mut one = |n: &mut Sexpr| {
        if may_change(n, copper) && now(n) != Some(to) {
            change(n, to);
        }
    };
    match n.key() {
        "via" => one(n),
        "footprint" | "module" => n.items_mut().iter_mut().filter(|c| c.key() == "pad").enumerate().filter(|(i, _)| only.is_none_or(|o| o == *i)).for_each(|(_, p)| one(p)),
        _ => return Err("Only vias and pads have copper on layers where nothing joins them".into()),
    }
    Ok(())
}

impl Doc {
    /// Those of a board that this can change.
    pub(super) fn rings(&mut self) -> R<Vec<Ring>> {
        if self.kind != KB_DOC_BOARD {
            return Err("This works on a board".into());
        }
        let copper = self.copper_names();
        let mut pads: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, t) in self.items.iter().enumerate().filter(|(_, t)| t.kind == KB_ITEM_PAD && t.parent != KB_NONE) {
            pads.entry(t.parent).or_default().push(i);
        }
        let mut out = vec![];
        for (i, t) in self.items.iter().enumerate().filter(|(_, t)| t.parent == KB_NONE) {
            if t.kind == KB_ITEM_VIA {
                let n = self.expression(*t)?;
                if may_change(&n, &copper) {
                    out.push(Ring { item: self.ids[i], pad: 0, keep: now(&n) });
                }
            }
            let (KB_ITEM_FOOTPRINT, Some(own)) = (t.kind, pads.get(&(i as u32))) else { continue };
            // By its name when it has one. Otherwise the engine lists them as the file does.
            let named: HashMap<(u64, u64), u64> = own.iter().map(|&p| ((self.items[p].uuid_hi, self.items[p].uuid_lo), self.pieces.of[p])).filter(|n| n.0 != (0, 0)).collect();
            for (at, n) in self.expression(*t)?.all("pad").enumerate().filter(|(_, n)| may_change(n, &copper)) {
                let by_name = n.get("uuid").and_then(|u| named.get(&uuid_words(&u.arg(0))?).copied());
                let pad = by_name.or_else(|| own.get(at).map(|&p| self.pieces.of[p])).unwrap_or(0);
                out.push(Ring { item: self.ids[i], pad, keep: now(n) });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
#[path = "unused_pads_tests.rs"]
mod tests;
