//! Files in the format of KiCad 9 and older, in the words that those versions read. Items are made here in the words of
//! newer versions, and KiCad opens nothing of a file with a word that it does not know. So the file is put in its own words
//! when it is written, by the same code as over the API.
use super::*;
use serde_json::json;

/// The last formats with other words, both of KiCad 9.
const ON_BOARDS: i64 = 20241229;
const ON_SHEETS: i64 = 20250114;

/// The format of a board or a sheet when it is one with other words. A newer file is not read for it as a rule, as KiCad writes the version first.
fn older_format(text: &str) -> Option<i64> {
    let last = |board: bool| if board { ON_BOARDS } else { ON_SHEETS };
    for (start, board) in [("(kicad_pcb", true), ("(kicad_sch", false)] {
        if let Some(v) = text.strip_prefix(start).and_then(|t| t.trim_start().strip_prefix("(version ")) {
            let digits = &v[..v.find(|c: char| !c.is_ascii_digit()).unwrap_or(v.len())];
            if digits.parse().is_ok_and(|v: i64| v > last(board)) {
                return None;
            }
        }
    }
    let all = new_ids::lists(text)?;
    let board = match all[0].head {
        "kicad_pcb" => true,
        "kicad_sch" => false,
        _ => return None,
    };
    let v = all.iter().find(|l| l.deep == 1 && l.head == "version").and_then(|l| new_ids::value(text, l).parse().ok())?;
    (1..=last(board)).contains(&v).then_some(v)
}
/// The text in the words of its format and what that leaves out of it, or `None` when it is in them.
fn older(text: &str) -> R<Option<(String, Option<String>)>> {
    if older_format(text).is_none() {
        return Ok(None);
    }
    let reply = dispatch("board.older_words", &json!({ "board": text }))?;
    if let Some(why) = reply["error"].as_str().filter(|w| !w.is_empty()) {
        return Err(why.into());
    }
    let now = reply["board"].as_str().ok_or("Invalid Blood reply")?;
    let lost = reply["warning"].as_str().filter(|w| !w.is_empty()).map(str::to_owned);
    Ok((!now.is_empty()).then(|| (now.to_owned(), lost)))
}
/// The text of a board or a sheet as it is written to a file, byte for byte as the API server writes it, and what the
/// person has to know about it.
pub(crate) fn filed(text: String) -> R<(String, Option<String>)> {
    let text = table_ids::filed(text);
    Ok(older(&text)?.unwrap_or((text, None)))
}
/// A file whose words an earlier version mixed up, in its own ones, and what that leaves out.
pub(super) fn of_file(path: &Path) -> Option<(String, Option<String>)> {
    older(&fs::read_to_string(path).ok()?).ok().flatten()
}

/// Why saving does not help a file whose own KiCad cannot open it: an earlier version wrote an item into it that its format
/// does not have. Nothing for every file of a released KiCad.
pub(crate) fn beyond_saving(path: &Path) -> Option<String> {
    older(&table_ids::filed(fs::read_to_string(path).ok()?)).err()
}

impl Doc {
    /// What was read in other words than the file has is a step that has to be saved. Says which KiCad could not open it, and
    /// what the file said that its format cannot hold.
    pub(super) fn mend_words(&mut self, actor: &str) -> R<Option<(u32, Option<String>)>> {
        let Some(lost) = self.reworded.take() else { return Ok(None) };
        // What is here is right already, so one item with a space more will do.
        if let Some(t) = self.items.iter().copied().find(|t| t.parent == KB_NONE && t.uuid_hi | t.uuid_lo != 0) {
            let mut text = self.source(t)?;
            // The engine takes the same text for no change, and nothing would be saved.
            text.insert(text.len() - 1, ' ');
            self.put_as_is(actor, "Words of its format", &[((t.uuid_hi, t.uuid_lo), text)])?;
        }
        let kicad = match self.file_version()? {
            ..=20230121 => 7,
            ..=20240108 => 8,
            _ => 9,
        };
        Ok(Some((kicad, lost)))
    }
}

#[cfg(test)]
#[path = "older_words_tests.rs"]
mod tests;
