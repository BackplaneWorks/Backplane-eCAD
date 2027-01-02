//! A table has an id of its own only in files of KiCad 10 and newer, and KiCad 9 opens no file where one has. Here
//! every table goes by one, so it is left out of what is written for KiCad 9.
use super::*;
use std::ops::Range;

/// The first formats whose tables have ids.
const ON_BOARDS: i64 = 20250907;
const ON_SHEETS: i64 = 20250425;
/// In front of an item, to look at it alone.
const HEAD: &str = "(kicad_pcb (version 1) ";

/// Where the ids of tables are in a board or a sheet whose format has none.
fn needless(text: &str) -> Vec<Range<usize>> {
    if !text.contains("(table") {
        return vec![];
    }
    let Some(all) = new_ids::lists(text) else { return vec![] };
    let since = match all[0].head {
        "kicad_pcb" => ON_BOARDS,
        "kicad_sch" => ON_SHEETS,
        _ => return vec![],
    };
    let version = all.iter().find(|l| l.deep == 1 && l.head == "version").and_then(|l| new_ids::value(text, l).parse().ok()).unwrap_or(0);
    if !(1..since).contains(&version) {
        return vec![];
    }
    let of_table = |l: &&new_ids::List| {
        let owner = &all[l.of];
        let listed = l.deep == 2 || l.deep == 3 && matches!(all[owner.of].head, "footprint" | "module");
        matches!(l.head, "uuid" | "tstamp") && owner.head == "table" && listed
    };
    all.iter().filter(of_table).map(|l| l.at.clone()).collect()
}

/// The text of a board or a sheet as it is written to a file: without the ids of tables where its format has none.
/// The API server leaves out the same, byte for byte.
pub(crate) fn filed(text: String) -> String {
    let (mut out, mut done) = (String::new(), 0);
    for at in needless(&text) {
        out.push_str(text[done..at.start].trim_end_matches([' ', '\t', '\r', '\n']));
        done = at.end;
    }
    if done == 0 {
        return text;
    }
    out.push_str(&text[done..]);
    out
}

impl Doc {
    /// Versions up to 18.7 wrote the ids. The tables are written anew in one step, which has to be saved. Whether there were any.
    pub(super) fn mend_tables(&mut self, actor: &str, path: &Path) -> R<bool> {
        if !matches!(self.kind, KB_DOC_BOARD | KB_DOC_SCHEMATIC) {
            return Ok(false);
        }
        let Ok(text) = std::fs::read_to_string(path) else { return Ok(false) };
        if needless(&text).is_empty() {
            return Ok(false);
        }
        let mut put = vec![];
        for t in self.items.clone().into_iter().filter(|t| t.parent == KB_NONE && t.uuid_hi | t.uuid_lo != 0) {
            // The same item again would be no change. So a space is put before the id, and both are left out of the file.
            let mut text = format!("{HEAD}{})", self.source(*t)?);
            let ids = needless(&text);
            for at in ids.iter().rev() {
                text.insert(at.start, ' ');
            }
            if !ids.is_empty() {
                put.push(((t.uuid_hi, t.uuid_lo), text[HEAD.len()..text.len() - 1].to_owned()));
            }
        }
        self.put_as_is(actor, "Ids of tables", &put)?;
        Ok(true)
    }
    /// Writes items as they are, in one step.
    pub(super) fn put_as_is(&mut self, actor: &str, label: &str, put: &[((u64, u64), String)]) -> R<()> {
        // Nothing moves, so the teardrops stay as they are.
        let a = api();
        let mut tx = 0;
        status("begin", waited(|| unsafe { a.kb_tx_begin(self.h, actor.as_ptr(), actor.len(), label.as_ptr(), label.len(), &mut tx) }))?;
        let staged = (|| {
            for ((hi, lo), text) in put {
                status("write", waited(|| unsafe { a.kb_tx_put(self.h, tx, *hi, *lo, text.as_ptr(), text.len()) }))?;
            }
            status("commit", waited(|| unsafe { a.kb_tx_commit(self.h, tx, &mut self.rev) }))
        })();
        if staged.is_err() {
            unsafe { a.kb_tx_rollback(self.h, tx) };
        }
        staged?;
        self.refresh()
    }
}

#[cfg(test)]
#[path = "table_ids_tests.rs"]
mod tests;
