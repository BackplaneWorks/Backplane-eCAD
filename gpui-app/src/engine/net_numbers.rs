//! Nets by number, as boards from before `KiCad` 10 have them: a list of `(net 3 "GND")` at the
//! top, `(net 3 "GND")` on pads, `(net 3)` on tracks, vias and drawn copper, and `(net 3)` with a
//! `net_name` on zones. The editor says every net by name. What it writes to such a board gets
//! the numbers here, in the one place all edits go through, and a net the board does not have yet
//! joins the list in the same undo step.
use super::board_edits::Batch;
use super::sections::section_id;
use super::*;
use crate::editors::sexpr::{self, Sexpr, atom, list, quote};
use std::collections::{HashMap, HashSet};

/// The engine's name for the nets added to the list since the file was read.
const ADDED: &str = "eco_nets";

/// The net that is said by name only. A number stands without quotes.
fn named(net: &Sexpr) -> Option<String> {
    match net.items() {
        [_, Sexpr::Atom(a)] if net.key() == "net" && a.starts_with('"') => Some(net.arg(0)),
        _ => None,
    }
}
/// Only these have nets. Parts of the file such as its variants are left alone.
fn has_nets(n: &Sexpr) -> bool {
    matches!(n.key(), "footprint" | "module" | "segment" | "arc" | "via" | "zone" | "pad") || n.key().starts_with("gr_") || n.key().starts_with("fp_")
}
fn any_named(n: &Sexpr) -> bool {
    has_nets(n) && n.items().iter().any(|c| named(c).is_some() || any_named(c))
}

struct Codes {
    of: HashMap<String, u32>,
    used: HashSet<u32>,
    next: u32,
    added: Vec<(u32, String)>,
}
impl Codes {
    fn code(&mut self, name: &str) -> u32 {
        if name.is_empty() {
            return 0;
        }
        if let Some(known) = self.of.get(name) {
            return *known;
        }
        while !self.used.insert(self.next) {
            self.next += 1;
        }
        self.of.insert(name.into(), self.next);
        self.added.push((self.next, name.into()));
        self.next
    }
    fn number(&mut self, n: &mut Sexpr) {
        if !has_nets(n) {
            return;
        }
        let (pad, zone) = (n.key() == "pad", n.key() == "zone");
        let Sexpr::List(children) = n else { return };
        if zone && !children.iter().any(|c| c.key() == "net") {
            // Those without one say so, as KiCad has it there.
            children.insert(1, list("net", [quote("")]));
        }
        let mut i = 0;
        while i < children.len() {
            let Some(name) = named(&children[i]) else {
                self.number(&mut children[i]);
                i += 1;
                continue;
            };
            let code = atom(&self.code(&name).to_string());
            if pad && name.is_empty() {
                children.remove(i);
                continue;
            }
            children[i] = if pad { list("net", [code, quote(&name)]) } else { list("net", [code]) };
            if zone {
                children.retain(|c| c.key() != "net_name");
                let at = children.iter().position(|c| c.key() == "net").map_or(children.len(), |i| i + 1);
                children.insert(at, list("net_name", [quote(&name)]));
            }
            i += 1;
        }
    }
}

impl Doc {
    /// Gives `items` the net numbers of this board, if it has nets by number. Returns what the
    /// same commit has to store under which id when that takes new numbers.
    pub(super) fn number_nets(&mut self, items: &mut [Sexpr]) -> R<Option<((u64, u64), String)>> {
        // A piece of a board without a version is read as the newest.
        if self.kind != KB_DOC_BOARD || !items.iter().any(any_named) || !(1..super::fill::NAMED_NETS_SINCE).contains(&self.file_version()?) {
            return Ok(None);
        }
        let board = sexpr::parse(&decode_snapshot(self.render()?)?).map_err(|e| e.to_string())?;
        let mut codes = Codes { of: HashMap::new(), used: HashSet::from([0]), next: 1, added: vec![] };
        for net in board.all("net") {
            if let Ok(code) = net.arg(0).parse() {
                codes.used.insert(code);
                codes.of.entry(net.arg(1)).or_insert(code);
            }
        }
        for n in items {
            codes.number(n);
        }
        if codes.added.is_empty() {
            return Ok(None);
        }
        let mut lines: Vec<String> = match self.section(ADDED) {
            Ok(had) => had.all("net").map(Sexpr::compact).collect(),
            Err(_) => vec![],
        };
        lines.extend(codes.added.iter().map(|(code, name)| list("net", [atom(&code.to_string()), quote(name)]).compact()));
        Ok(Some((section_id(ADDED)?, format!("({ADDED} {})", lines.join("\n\t")))))
    }

    /// Earlier versions wrote nets by name into such a board, and the `KiCad` it is for does not open it any more.
    /// Gives them their numbers, as one step of its own.
    pub(super) fn mend_nets(&mut self, actor: &str) -> R<()> {
        if self.kind != KB_DOC_BOARD || !(1..super::fill::NAMED_NETS_SINCE).contains(&self.file_version()?) {
            return Ok(());
        }
        if !self.render()?.windows(6).any(|w| w == b"(net \"") {
            return Ok(());
        }
        let mut batch = Batch::default();
        for t in self.items.clone().into_iter().filter(|t| t.parent == KB_NONE && t.uuid_hi | t.uuid_lo != 0) {
            let n = self.expression(t)?;
            if any_named(&n) {
                batch.put.push(n);
            }
        }
        if batch.put.is_empty() {
            return Ok(());
        }
        self.commit_batch(actor, "Number nets", batch).map(|_| ())
    }
}

#[cfg(test)]
#[path = "net_numbers_tests.rs"]
mod tests;
