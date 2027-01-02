//! Footprints as versions 18.3 to 18.7 wrote them from a library or a netlist, put right when a board is opened.
use super::board_edits::Batch;
use super::*;
use serde_json::json;

/// Since this version of the format a footprint says its units.
const UNITS_SINCE: i64 = 20250909;

/// The names of the lists in a footprint, in their order.
fn heads(part: &str) -> Vec<&str> {
    let text = part.as_bytes();
    let (mut all, mut open, mut i) = (vec![], vec![], 0);
    while i < text.len() {
        match text[i] {
            b'"' => {
                i += 1;
                while i < text.len() && text[i] != b'"' {
                    i += 1 + usize::from(text[i] == b'\\');
                }
            }
            b'(' => {
                let rest = part[i + 1..].trim_start();
                let head = &rest[..rest.find(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '"')).unwrap_or(rest.len())];
                if open.len() == 1 {
                    all.push(head);
                }
                open.push(head);
            }
            b'f' if open.last().is_some_and(|list| sexpr::bare_ratio(text, i, list)) => open.push("filter_ratio"),
            b')' => {
                open.pop();
            }
            _ => {}
        }
        i += 1;
    }
    all
}
/// Whether its place stands behind something that KiCad moves and turns along with it then.
fn placed_late(heads: &[&str]) -> bool {
    let place = heads.iter().position(|h| matches!(*h, "at" | "transform"));
    place.is_some_and(|k| heads[..k].iter().any(|h| matches!(*h, "pad" | "dimension" | "barcode" | "image" | "table" | "fp_text_box" | "point")))
}

impl Doc {
    /// KiCad turns the pads of a footprint along with it when its place comes after them, and our versions 18.3 to 18.7 wrote
    /// it there. On boards of KiCad 9 and older they also wrote lists of units, and those open no such board. Both are put
    /// right as on opening over the API, in one step that can be undone and has to be saved. Says what was wrong, and
    /// whether nets of these footprints got their numbers, too.
    pub(super) fn mend_parts(&mut self, actor: &str) -> R<Option<(String, bool)>> {
        if self.kind != KB_DOC_BOARD {
            return Ok(None);
        }
        let version = self.file_version()?;
        let (mut asked, mut board) = (vec![], format!("(kicad_pcb (version {version})"));
        for t in self.items.iter().filter(|t| t.kind == KB_ITEM_FOOTPRINT) {
            let part = self.source(*t)?;
            let heads = heads(&part);
            let (turned, listed) = (placed_late(&heads), (1..UNITS_SINCE).contains(&version) && heads.contains(&"units"));
            if turned || listed {
                board.push('\n');
                board.push_str(&part);
                asked.push((part, turned, listed));
            }
        }
        if asked.is_empty() {
            return Ok(None);
        }
        board.push_str("\n)");
        let reply = dispatch("board.put_right", &json!({ "board": board }))?;
        if let Some(why) = reply["error"].as_str() {
            return Err(why.into());
        }
        let right = reply["board"].as_str().ok_or("Invalid Blood reply")?;
        let right = sexpr::parse(if right.is_empty() { &board } else { right }).map_err(|e| e.to_string())?;
        if right.all("footprint").count() != asked.len() {
            return Err("Invalid Blood reply".into());
        }
        // One that is left as it is, as it is scaled and has drawings, is not written.
        let (mut late, mut units, mut put, mut left) = (false, false, vec![], vec![]);
        for (now, (part, turned, listed)) in right.all("footprint").zip(asked) {
            let text = now.compact();
            let stays = turned && placed_late(&heads(&text));
            if stays {
                left.push(update_pcb::property(now, "Reference").map(|f| f.arg(1)).filter(|n| !n.is_empty()).unwrap_or_else(|| now.arg(0)));
            }
            if text != sexpr::parse(&part).map_err(|e| e.to_string())?.compact() {
                (late, units) = (late | (turned && !stays), units | listed);
                put.push(now.clone());
            }
        }
        // What is written gets the numbers of its nets along with it.
        let nets = (1..super::fill::NAMED_NETS_SINCE).contains(&version) && put.iter().any(net_numbers::any_named);
        let mut told = vec![];
        if late {
            told.push("An earlier version wrote footprints of this board so that KiCad turns or moves parts of them wrongly. They are put right".to_owned());
        }
        if units {
            told.push("KiCad 9 and older could not open this board, as its footprints had lists of units. They are taken out".into());
        }
        if !put.is_empty() {
            self.commit_batch(actor, "Footprints put right", Batch { put, still: true, ..Default::default() })?;
            told.push("Save the board to keep that".into());
        }
        if !left.is_empty() {
            told.push(format!("KiCad can turn or move parts of {} wrongly. These footprints are scaled and were not put right. Place them anew", footprint_format::named(left)));
        }
        Ok((!told.is_empty()).then(|| (told.join(". "), nets)))
    }
}

#[cfg(test)]
#[path = "late_places_tests.rs"]
mod tests;
