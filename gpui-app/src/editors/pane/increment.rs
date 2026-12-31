//! Increment and decrement: a number or letter in the selected labels or texts goes one up or down, as in KiCad's
//! `STRING_INCREMENTER`.
use super::*;

/// The column names of a BGA leave these out.
const UNCLEAR: &str = "IOSQXZ";
/// Letters beyond this are a word such as `TX`, not a count.
const WORD: i64 = 50;

/// `A`, `B` … `Z`, `AA`, `AB` … as a number from 0.
fn index(part: &str, letters: &[u8]) -> Option<i64> {
    part.bytes().enumerate().try_fold(0i64, |n, (i, c)| {
        let at = letters.iter().position(|l| *l == c)? as i64;
        n.checked_mul(letters.len() as i64)?.checked_add(at + i64::from(i + 1 < part.len()))
    })
}
fn letters_of(mut n: i64, letters: &[u8]) -> String {
    let mut out = vec![];
    loop {
        // All but the last count from one.
        out.push(letters[(n % letters.len() as i64) as usize]);
        n = n / letters.len() as i64 - 1;
        if n < 0 {
            out.reverse();
            return String::from_utf8(out).expect("letters");
        }
    }
}

/// `text` with its number or letters at `place`, counted from the right, moved on by `by`. `skip`: over the letters
/// that a BGA leaves out, unless one of them is there. `None` when there is nothing to count there.
fn moved_on(text: &str, by: i64, place: usize, skip: bool) -> Option<String> {
    let bytes = text.as_bytes();
    let (mut end, mut found) = (bytes.len(), 0);
    loop {
        let last = *bytes[..end].last()?;
        let kind: fn(&u8) -> bool = match last {
            b'0'..=b'9' => u8::is_ascii_digit,
            b'a'..=b'z' => u8::is_ascii_lowercase,
            b'A'..=b'Z' => u8::is_ascii_uppercase,
            _ => |c| !c.is_ascii_alphanumeric(),
        };
        let start = bytes[..end].iter().rposition(|c| !kind(c)).map_or(0, |i| i + 1);
        if last.is_ascii_alphanumeric() {
            if found == place {
                let part = &text[start..end];
                let new = if last.is_ascii_digit() { number(part, by)? } else { word(part, by, skip)? };
                return Some(format!("{}{new}{}", &text[..start], &text[end..]));
            }
            found += 1;
        }
        end = start;
    }
}
fn number(part: &str, by: i64) -> Option<String> {
    let n = part.parse::<i64>().ok()?.checked_add(by).filter(|n| *n >= 0)?;
    Some(if part.starts_with('0') { format!("{n:0width$}", width = part.len()) } else { n.to_string() })
}
fn word(part: &str, by: i64, skip: bool) -> Option<String> {
    let skip = skip && !part.contains(|c| UNCLEAR.contains(c));
    let letters: Vec<u8> = (b'A'..=b'Z').filter(|c| !skip || !UNCLEAR.as_bytes().contains(c)).collect();
    let n = index(&part.to_ascii_uppercase(), &letters).filter(|n| *n <= WORD)?.checked_add(by).filter(|n| *n >= 0)?;
    let new = letters_of(n, &letters);
    Some(if part.starts_with(|c: char| c.is_ascii_lowercase()) { new.to_ascii_lowercase() } else { new })
}

impl KicadBloodPane {
    /// The labels or texts selected, or what is under the cursor. `place`: 0 for the last number or letters, 1 for
    /// those before them.
    pub(super) fn increment(&mut self, by: i64, place: usize) -> Result<(), String> {
        let board = match self.mode() {
            EditorMode::Pcb => true,
            EditorMode::Schematic => false,
            _ => return Err("Labels and texts are counted up on a schematic or a board".into()),
        };
        if board {
            self.leave_locked()?;
        }
        let (sheet, filter) = self.picked()?;
        let (tools, mut pick) = sheet.picking(filter);
        tools.asked(&mut pick);
        let ids = tools.in_order();
        let mut texts = vec![];
        for id in ids {
            let kind = sheet.doc.filed(id)?.key;
            let counts: &[&str] = if board { &["gr_text"] } else { &["text", "label", "global_label", "hierarchical_label"] };
            if counts.contains(&kind.as_str()) {
                texts.push((id, kind));
            }
        }
        // On a sheet KiCad does nothing then either.
        if !board && texts.iter().any(|t| t.1 != texts[0].1) {
            return Err("Select only labels of one kind, or only texts".into());
        }
        if texts.is_empty() {
            return Err(if board { "Select a text, or point at one" } else { "Select a label or text, or point at one" }.into());
        }
        let mut changes = vec![];
        for (id, _) in &texts {
            let words = sheet.doc.properties_now(*id, false)?.into_iter().find(|p| p.0 == "Text").map(|p| p.1).unwrap_or_default();
            if let Some(new) = moved_on(&words, by, place, board) {
                changes.push((*id, "Text".to_owned(), new));
            }
        }
        if changes.is_empty() {
            return Err("There is no number or letter in it to count".into());
        }
        self.apply(&[Edit::SetProperties { changes }]).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::moved_on;
    use core::prelude::v1::test;

    #[test]
    fn counts_as_kicad_does() {
        for (text, by, place, skip, new) in [
            ("D7", 1, 0, false, Some("D8")),
            ("D9", 1, 0, false, Some("D10")),
            ("D7", 1, 1, false, Some("E7")),
            ("AD07", 1, 0, false, Some("AD08")),
            ("AD10", -1, 0, false, Some("AD9")),
            ("AD010", -1, 0, false, Some("AD009")),
            ("X099", 1, 0, false, Some("X100")),
            ("D0", -1, 0, false, None),
            ("A1", -1, 1, false, None),
            ("Z", 1, 0, false, Some("AA")),
            ("AA", -1, 0, false, Some("Z")),
            ("AZ", 1, 0, false, None),
            ("AX", 1, 0, false, Some("AY")),
            // Beyond 50 it is a word.
            ("TX", 1, 0, false, None),
            ("TX1", 1, 1, false, None),
            ("H", 1, 0, true, Some("J")),
            ("H", 1, 0, false, Some("I")),
            ("I", 1, 0, true, Some("J")),
            ("Y", 1, 0, true, Some("AA")),
            ("b2", 1, 1, false, Some("c2")),
            ("Data3", 1, 1, false, None),
            ("A-3 V", 1, 1, false, Some("A-4 V")),
            ("µH-09界", 1, 1, false, Some("µI-09界")),
            ("µH-09界", 1, 0, false, Some("µH-10界")),
            ("9223372036854775807", 1, 0, false, None),
            ("", 1, 0, false, None),
            ("--", 1, 0, false, None),
            ("7", 1, 1, false, None),
        ] {
            assert_eq!(moved_on(text, by, place, skip).as_deref(), new, "{text} {by} {place} {skip}");
        }
    }
}
