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
pub(super) fn any_named(n: &Sexpr) -> bool {
    has_nets(n) && n.items().iter().any(|c| named(c).is_some() || any_named(c))
}

/// Whether the file has a net by name only anywhere, however it is spaced.
fn says_names(text: &[u8]) -> bool {
    text.windows(4).enumerate().filter(|(_, w)| w == b"(net").any(|(i, _)| {
        let rest = &text[i + 4..];
        let gap = rest.iter().take_while(|c| c.is_ascii_whitespace()).count();
        rest.get(gap) == Some(&b'"')
    })
}

struct Codes {
    of: HashMap<String, u32>,
    used: HashSet<u32>,
    next: u32,
    added: Vec<(u32, String)>,
}
fn one_name(names: &mut HashMap<u32, String>, code: u32, name: &str) -> R<()> {
    let first = names.entry(code).or_insert_with(|| name.to_owned());
    if first == name {
        return Ok(());
    }
    Err(format!("net number {code} stands for both \"{first}\" and \"{name}\" in this board"))
}
impl Codes {
    /// The list of the board, and what its items say that the list leaves out. Such a number is taken, and a name
    /// that a pad or zone gives it joins the list. One number for two names is refused: either would join the other.
    fn of_board(board: &Sexpr) -> R<Codes> {
        let mut codes = Codes { of: HashMap::new(), used: HashSet::from([0]), next: 1, added: vec![] };
        let mut names = HashMap::from([(0, String::new())]);
        for net in board.all("net") {
            if let Ok(code) = net.arg(0).parse() {
                one_name(&mut names, code, &net.arg(1))?;
                codes.used.insert(code);
                codes.of.entry(net.arg(1)).or_insert(code);
            }
        }
        let listed = codes.used.clone();
        codes.see(board, &listed, &mut names)?;
        Ok(codes)
    }
    fn see(&mut self, n: &Sexpr, listed: &HashSet<u32>, names: &mut HashMap<u32, String>) -> R<()> {
        for c in n.items().iter().filter(|c| has_nets(c)) {
            if let Some(net) = c.get("net").filter(|net| named(net).is_none()) {
                if let Ok(code) = net.arg(0).parse::<u32>() {
                    let name = if net.items().len() > 2 { net.arg(1) } else { c.get("net_name").map(|n| n.arg(0)).unwrap_or_default() };
                    if !listed.contains(&code) && !name.is_empty() {
                        let new = !names.contains_key(&code);
                        one_name(names, code, &name)?;
                        // A second number of a net joins the list, too: a track may have only that.
                        if new {
                            self.of.entry(name.clone()).or_insert(code);
                            self.added.push((code, name));
                        }
                    }
                    self.used.insert(code);
                }
            }
            self.see(c, listed, names)?;
        }
        Ok(())
    }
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
        let mut codes = Codes::of_board(&board)?;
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

    /// Until bp.18.8 drawn tracks and others got their net by name on such a board too, and the `KiCad` it is for does
    /// not open it any more. They get their numbers, in one step that can be undone and has to be saved.
    pub(super) fn mend_nets(&mut self, actor: &str, path: &Path) -> R<bool> {
        if self.kind != KB_DOC_BOARD || !(1..super::fill::NAMED_NETS_SINCE).contains(&self.file_version()?) {
            return Ok(false);
        }
        if !std::fs::read(path).is_ok_and(|text| says_names(&text)) {
            return Ok(false);
        }
        let mut batch = Batch { still: true, ..Default::default() };
        for t in self.items.clone().into_iter().filter(|t| t.parent == KB_NONE && t.uuid_hi | t.uuid_lo != 0) {
            let n = self.expression(*t)?;
            if any_named(&n) {
                batch.put.push(n);
            }
        }
        if batch.put.is_empty() {
            return Ok(false);
        }
        self.commit_batch(actor, "Nets in this board's format", batch).map(|_| true)
    }
}

#[cfg(test)]
#[path = "net_numbers_tests.rs"]
mod tests;
