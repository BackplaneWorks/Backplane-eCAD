//! Paste Special: the form for `engine/paste_special.rs`.
use super::*;
use crate::engine::References;

const NAMES: &str = "Reference designators";
const UNIQUE: &str = "give unique ones to what is pasted";
const KEEP: &str = "keep them, even if they are duplicated";
const CLEAR: &str = "clear them";
const NETS: &str = "Clear net assignments";

impl Form {
    pub(super) fn lay_out_special(&mut self, board: bool, nets: bool) {
        self.one(NAMES, UNIQUE, [KEEP.to_owned(), CLEAR.to_owned()]);
        // As a plain Paste has it: a schematic numbers anew, a board does not.
        if let (true, Some(Field { value: Value::One(_, at), .. })) = (board, self.fields.last_mut()) {
            *at = 1;
        }
        if nets {
            self.tick(NETS, false);
        }
    }
    fn special(&self) -> (References, bool) {
        let how = match self.chosen(NAMES) {
            None => References::Unique,
            Some(KEEP) => References::Keep,
            Some(_) => References::Clear,
        };
        (how, self.is(NETS))
    }
    pub(super) fn special_said(&self) -> String {
        let (how, no_nets) = self.special();
        let names = match how {
            References::Unique => "Reference designators that are taken count on to the next free one",
            References::Keep => "Reference designators stay as they are",
            References::Clear => "Pasted parts have no number",
        };
        format!("{names}{}", if no_nets { ". Nothing pasted has a net" } else { "" })
    }
}
impl KicadBloodPane {
    pub(in crate::editors::pane) fn open_special(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let board = match self.mode() {
            EditorMode::Pcb => true,
            EditorMode::Schematic => false,
            _ => return Err("Paste Special is for schematics and boards".into()),
        };
        let text = cx.read_from_clipboard().and_then(|c| c.text()).ok_or("The clipboard is empty")?;
        crate::engine::glimpse(&text, board)?;
        // KiCad does not ask about the nets of a footprint that was copied by itself.
        let nets = board && text.trim_start().starts_with("(kicad_pcb");
        let sheet = self.sheet()?;
        let mut form = Form::new(Kind::Special, sheet.doc.path().to_owned(), sheet.doc.revision());
        form.clip = text;
        form.lay_out_special(board, nets);
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }
    /// It hangs on the pointer until a click, as after Paste.
    pub(super) fn paste_special(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let ((how, no_nets), clip, path) = (form.special(), form.clip.clone(), form.path.clone());
        let sheet = self.sheet()?;
        if sheet.doc.path() != path {
            return Err("Another document is open now. Close this and open it again".into());
        }
        let text = sheet.doc.special_clip(&clip, how, no_nets)?;
        self.hold_clip(text)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{blank, set};
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn it_starts_with_what_a_plain_paste_does() {
        let of = |board, nets| {
            let mut f = blank(Kind::Special);
            f.lay_out_special(board, nets);
            f
        };
        assert_eq!(of(false, false).special(), (References::Unique, false));
        let mut f = of(true, true);
        assert_eq!(f.special(), (References::Keep, false));
        set(&mut f, NAMES, CLEAR);
        set(&mut f, NETS, "yes");
        assert_eq!(f.special(), (References::Clear, true));
        f.settle();
        assert_eq!(f.outcome().unwrap(), "Pasted parts have no number. Nothing pasted has a net");
        assert!(!of(true, false).fields.iter().any(|f| f.name == NETS));
    }
}
