//! Footprints as versions 18.3 to 18.7 wrote them from a library or a netlist, put right when a board is opened.
use super::board_edits::Batch;
use super::*;
use serde_json::json;

/// Since this version of the format a footprint says its units.
const UNITS_SINCE: i64 = 20250909;

/// The names of the lists in a footprint, in their order.
fn heads(part: &str) -> Vec<&str> {
    let text = part.as_bytes();
    let (mut all, mut depth, mut i) = (vec![], 0, 0);
    while i < text.len() {
        match text[i] {
            b'"' => {
                i += 1;
                while i < text.len() && text[i] != b'"' {
                    i += 1 + usize::from(text[i] == b'\\');
                }
            }
            b'(' => {
                depth += 1;
                if depth == 2 {
                    let rest = part[i + 1..].trim_start();
                    all.push(&rest[..rest.find(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '"')).unwrap_or(rest.len())]);
                }
            }
            b')' => depth -= 1,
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
        let (mut late, mut units, mut board) = (false, false, format!("(kicad_pcb (version {version})"));
        for t in self.items.iter().filter(|t| t.kind == KB_ITEM_FOOTPRINT) {
            let part = self.source(*t)?;
            let heads = heads(&part);
            let (turned, listed) = (placed_late(&heads), (1..UNITS_SINCE).contains(&version) && heads.contains(&"units"));
            if turned || listed {
                (late, units) = (late | turned, units | listed);
                board.push('\n');
                board.push_str(&part);
            }
        }
        if !late && !units {
            return Ok(None);
        }
        let reply = dispatch("board.put_right", &json!({ "board": board + "\n)" }))?;
        if let Some(why) = reply["error"].as_str() {
            return Err(why.into());
        }
        let right = reply["board"].as_str().ok_or("Invalid Blood reply")?;
        if right.is_empty() {
            return Ok(None);
        }
        let put: Vec<_> = sexpr::parse(right).map_err(|e| e.to_string())?.all("footprint").cloned().collect();
        // What is written gets the numbers of its nets along with it.
        let nets = (1..super::fill::NAMED_NETS_SINCE).contains(&version) && put.iter().any(net_numbers::any_named);
        self.commit_batch(actor, "Footprints put right", Batch { put, ..Default::default() })?;
        let told = [
            late.then_some("An earlier version wrote footprints of this board so that KiCad turns or moves parts of them wrongly. They are put right"),
            units.then_some("KiCad 9 and older could not open this board, as its footprints had lists of units. They are taken out"),
        ];
        Ok(Some((told.into_iter().flatten().collect::<Vec<_>>().join(". ") + ". Save the board to keep that", nets)))
    }
}

#[cfg(test)]
#[path = "late_places_tests.rs"]
mod tests;
