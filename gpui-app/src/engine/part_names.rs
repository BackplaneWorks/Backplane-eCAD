//! The reference and the value of footprints without reading all else that is in them. A board has thousands, each
//! with pads and lines enough to fill a file of its own.
use super::*;

/// A footprint for a list of them.
#[derive(Clone, Debug, PartialEq)]
pub struct PartLine {
    pub id: u64,
    pub reference: String,
    pub value: String,
    /// `None` for one that the file gives no number, which can be on either side.
    pub back: Option<bool>,
}
/// By footprint, its reference and its value.
#[derive(Default)]
pub(super) struct PartNames {
    of: u64,
    known: HashMap<u64, [Option<String>; 2]>,
}

/// The texts of the first properties with these names in an item written out as `source`. Only they are read.
fn texts<const N: usize>(source: &str, names: [&str; N]) -> [Option<String>; N] {
    let mut out = [const { None }; N];
    let b = source.as_bytes();
    let (mut i, mut depth, mut start) = (0, 0usize, None);
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'(' => {
                depth += 1;
                let own = || b[i + 1..].strip_prefix(b"property").is_some_and(|rest| rest.first().is_some_and(|c| c.is_ascii_whitespace() || *c == b'"'));
                if depth == 2 && own() {
                    start = Some(i);
                }
            }
            b')' => {
                if depth == 2 && let Some(from) = start.take() && let Ok(p) = sexpr::parse(&source[from..=i]) {
                    // One whose text is a list, or that has none, is no field.
                    let field = p.items().len() > 2 && p.items()[1].items().is_empty();
                    if let Some(k) = names.iter().position(|n| field && p.arg(0) == *n) {
                        out[k].get_or_insert_with(|| p.arg(1));
                        if out.iter().all(Option::is_some) {
                            return out;
                        }
                    }
                }
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        i += 1;
    }
    out
}

impl Doc {
    /// Of a footprint on a board, until the next change.
    fn part_names_of(&mut self, id: u64) -> R<&[Option<String>; 2]> {
        if self.part_names.of != self.rev {
            self.part_names = PartNames { of: self.rev, known: HashMap::new() };
        }
        if !self.part_names.known.contains_key(&id) {
            let t = self.get(id)?;
            let named = (t.uuid_hi, t.uuid_lo) != (0, 0);
            let read = if named { texts(&self.source(t)?, ["Reference", "Value"]) } else { [None, None] };
            self.part_names.known.insert(id, read);
        }
        Ok(&self.part_names.known[&id])
    }
    pub(super) fn reference_of(&mut self, id: u64) -> R<Option<String>> {
        if self.kind == KB_DOC_BOARD && !pieces::is_piece(id) && self.get(id)?.kind == KB_ITEM_FOOTPRINT {
            return Ok(self.part_names_of(id)?[0].clone());
        }
        Ok(Session::properties_with(self, id, Some(false))?.into_iter().find(|p| p.0 == "Reference").map(|p| p.1))
    }
    /// The footprints of a board that something is drawn of.
    pub(super) fn part_lines(&mut self, scene: &Scene) -> R<Vec<PartLine>> {
        let back = self.back();
        let mut sides: HashMap<u64, Option<bool>> = HashMap::new();
        for (t, &id) in self.items.iter().zip(&self.ids).filter(|(t, _)| t.kind == KB_ITEM_FOOTPRINT) {
            sides.insert(id, side(t, back));
        }
        let mut out = vec![];
        let mut last = None;
        for item in scene.items() {
            // The shapes of an item follow each other.
            if last.replace(item.id) == Some(item.id) {
                continue;
            }
            let Some(back) = sides.remove(&item.id) else { continue };
            let Ok([reference, value]) = self.part_names_of(item.id).cloned() else { continue };
            out.push(PartLine { id: item.id, reference: reference.unwrap_or_default(), value: value.unwrap_or_default(), back });
        }
        Ok(out)
    }
    fn back(&self) -> Option<i32> {
        self.layers.iter().find(|l| l.name == "B.Cu").map(|l| l.id)
    }
    /// The side of those among these that are parts, as `part_lines` has it.
    pub(super) fn part_sides(&self, ids: &[u64]) -> HashMap<u64, Option<bool>> {
        let back = self.back();
        ids.iter().filter_map(|&id| self.get(id).ok().filter(|t| t.kind == KB_ITEM_FOOTPRINT).map(|t| (id, side(&t, back)))).collect()
    }
    /// What `kind` calls an item, without looking up whether it is locked.
    pub(super) fn word_of(&self, id: u64) -> R<&'static str> {
        if pieces::is_table_cell(id) {
            return Ok("table_cell");
        }
        if !pieces::is_piece(id) && self.groups.sch_locked(id).is_some() {
            return Ok("group");
        }
        Ok(kind_name(self.raw(id)?))
    }
}

/// Whether a part is on the back, when it is one with a name of its own.
fn side(t: &Raw, back: Option<i32>) -> Option<bool> {
    ((t.uuid_hi, t.uuid_lo) != (0, 0)).then_some(Some(t.layer) == back)
}

#[cfg(test)]
mod tests {
    use super::texts;
    use core::prelude::v1::test;

    #[test]
    fn the_first_of_each_name_is_read_and_nothing_within_other_lists() {
        let source = r#"(footprint "a (property \"Reference\" \"no\")" (fp_text user "(property" (property "Value" "inner"))
            (property "Reference" "R\"1\"" (at 0 0)) (propertyish "Value" "no") (property private "x" "y") (property "Value")
            (property "Value" "4k7) (" (effects (font (size 1 1)))) (property "Value" "second"))"#;
        assert_eq!(texts(source, ["Reference", "Value"]), [Some("R\"1\"".into()), Some("4k7) (".into())]);
        assert_eq!(texts(source, ["Footprint"]), [None]);
        // As a whole reading has it.
        let whole = crate::editors::sexpr::parse(source).unwrap();
        let first = |name: &str| whole.all("property").find(|p| p.items().len() > 2 && p.arg(0) == name).map(|p| p.arg(1));
        assert_eq!(texts(source, ["Reference", "Value"]), [first("Reference"), first("Value")]);
    }
    #[test]
    fn what_is_cut_short_gives_what_there_is() {
        for source in ["", "(", "(footprint \"", "(footprint (property \"Reference\" \"R1", "\\", "(a \"\\"] {
            assert_eq!(texts(source, ["Reference"]), [None], "{source}");
        }
    }
}
