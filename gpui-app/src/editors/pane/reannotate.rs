//! Geographical Reannotate: the form for `engine/reannotate.rs`.
use super::*;
use crate::engine::reannotate::{Numbered, ORDERS, Renumber, Renumbered, Scope, Side, adds_suffixes, project_settings};

const ORDER: &str = "Go over the board in";
const BY: &str = "By the place of";
const GRID: &str = "Round places to";
const PARTS: &str = "Parts";
const LOCKED: &str = "Leave locked parts as they are";
const KEEP: &str = "Leave these";
const SIDES: [(&str, [&str; 3]); 2] = [
    ("Front", ["Front starts at", "Front prefix", "Take the front prefix away instead"]),
    ("Back", ["Back starts at", "Back prefix", "Take the back prefix away instead"]),
];
/// Rows of the preview that are drawn.
const SHOWN: usize = 300;

#[derive(Default)]
pub(super) struct Numbers {
    parts: Vec<Numbered>,
    suffixes: bool,
    /// There is a schematic that should follow.
    schematic: bool,
    found: Renumbered,
}
fn suffixes(board: &Path) -> Result<bool, String> {
    project_settings(board).map(|s| adds_suffixes(&s))
}
impl Numbers {
    /// The project may have been written since the form was opened.
    pub(super) fn still(&self, board: &Path) -> Result<(), String> {
        if suffixes(board)? == self.suffixes { Ok(()) } else { Err("The project's setting for suffixes on reused sheets changed meanwhile. Close this and open it again".into()) }
    }
    pub(super) fn read(doc: &mut crate::engine::Document) -> Result<Self, String> {
        Ok(Self {
            parts: doc.numbered()?,
            suffixes: suffixes(doc.path())?,
            schematic: doc.path().with_extension("kicad_sch").is_file(),
            found: Default::default(),
        })
    }
}

impl Form {
    /// `grid` is the one of the editor, in mm.
    pub(super) fn lay_out_numbers(&mut self, grid: f64) {
        self.head("Order, as seen from the side the parts are on");
        self.one(ORDER, ORDERS[0], ORDERS[1..].iter().map(|o| o.to_string()));
        self.one(BY, "the part", ["its reference text".to_owned()]);
        self.text(GRID, tool_options::shown(grid, self.unit));
        self.head("Which parts");
        let chosen = self.numbers.parts.iter().any(|p| self.selected.contains(&p.id));
        let some = ["on the front", "on the back"].into_iter().chain(chosen.then_some("selected now"));
        self.one(PARTS, "all", some.map(String::from));
        if chosen {
            self.pick_last(3);
        }
        self.tick(LOCKED, false);
        self.text(KEEP, "");
        for (i, (side, [start, prefix, remove])) in SIDES.into_iter().enumerate() {
            self.head(side);
            self.text(start, if i == 0 { "1" } else { "" });
            self.text(prefix, "");
            self.tick(remove, false);
        }
    }
    /// The list that was just added is at this place.
    fn pick_last(&mut self, to: usize) {
        if let Some(Field { value: Value::One(_, at), .. }) = self.fields.last_mut() {
            *at = to;
        }
    }
    fn at(&self, name: &str) -> usize {
        self.fields.iter().find(|f| f.name == name).map_or(0, |f| if let Value::One(_, at) = f.value { at } else { 0 })
    }
    fn how(&self) -> Result<Renumber, String> {
        let grid = self.long(GRID)?;
        if !(0. ..=1000.).contains(&grid) {
            return Err(format!(
                "{GRID}: type a length from {} to {}",
                tool_options::shown(0., self.unit),
                tool_options::shown(1000., self.unit),
            ));
        }
        let side = |[start, prefix, remove]: [&str; 3]| -> Result<Side, String> {
            let from = self.typed(start)?;
            let from = if from.is_empty() { None } else { Some(from.parse::<u32>().map_err(|_| format!("{start}: {from} is not a whole number"))?.into()) };
            let own = self.typed(prefix)?;
            if let Some(c) = own.chars().find(|c| !c.is_alphanumeric() && !"_-+=/\\".contains(*c)) {
                return Err(format!("{prefix}: a reference cannot have {c:?} in it"));
            }
            Ok(Side { start: from, prefix: own.into(), remove: self.is(remove) })
        };
        Ok(Renumber {
            order: self.at(ORDER),
            by_text: self.at(BY) == 1,
            grid: (grid * 1e6).round() as i64,
            scope: [Scope::All, Scope::Front, Scope::Back, Scope::Selected][self.at(PARTS)],
            keep_locked: self.is(LOCKED),
            keep: self.typed(KEEP)?.split(|c: char| c == ',' || c.is_whitespace()).filter(|k| !k.is_empty()).map(String::from).collect(),
            sides: [side(SIDES[0].1)?, side(SIDES[1].1)?],
            suffixes: self.numbers.suffixes,
        })
    }
    /// What the parts would be called, in words. Keeps the list.
    pub(super) fn numbers_outcome(&mut self) -> Result<String, String> {
        self.numbers.found = Renumbered::default();
        let found = self.how()?.plan(&self.numbers.parts, &self.selected)?;
        let mut said = vec![];
        if found.same > 0 {
            said.push(format!("{} as before", counted(found.same, "number")));
        }
        for (names, why) in [(&found.bare, "without a number"), (&found.tailed, "with more after the number")] {
            if !names.is_empty() {
                let some: Vec<&str> = names.iter().map(|n| if n.is_empty() { "one without a reference" } else { n }).take(3).collect();
                let more = if names.len() > 3 { ", …" } else { "" };
                said.push(format!("{} {why} left: {}{more}", counted(names.len(), "part"), some.join(", ")));
            }
        }
        if found.suffixed > 0 {
            said.push(format!("{} on sub-sheets left, as this project adds suffixes to their references", counted(found.suffixed, "part")));
        }
        let said = said.join(". ");
        if found.changes.is_empty() {
            return Err(if said.is_empty() { "No part is meant".into() } else { format!("Nothing to change. {said}") });
        }
        self.numbers.found = found;
        let dot = if said.is_empty() { "" } else { ". " };
        Ok(format!("Renumbers {}{dot}{said}", counted(self.numbers.found.changes.len(), "part")))
    }
    pub(super) fn numbers_edit(&self) -> Result<(Edit, String), String> {
        let said = self.outcome()?;
        let changes = self.numbers.found.changes.iter().map(|(id, _, new)| (*id, "Reference".to_owned(), new.clone())).collect();
        Ok((Edit::SetProperties { changes }, said))
    }
    pub(super) fn numbers_done(&self) -> String {
        let n = counted(self.numbers.found.changes.len(), "part");
        let then = if self.numbers.schematic { ". Now run Update Schematic from PCB, then Update PCB from Schematic for the nets that are named after parts" } else { "" };
        format!("Renumbered {n}{then}")
    }
    /// The old references and the new ones, under the choices.
    pub(super) fn numbers_list(&self, t: &Theme) -> Option<impl IntoElement + use<>> {
        let changes = &self.numbers.found.changes;
        if self.kind != Kind::Numbers || changes.is_empty() {
            return None;
        }
        let row = |old: &str, new: &str| {
            let end = || div().w(px(62.)).truncate();
            div().flex().w(px(160.)).py(px(1.)).child(end().text_color(t.dim()).child(old.to_owned())).child(div().w(px(20.)).text_color(t.dim()).child("→")).child(end().child(new.to_owned()))
        };
        let more = changes.len().saturating_sub(SHOWN);
        Some(
            div()
                .id("numbers-list")
                .h(px(130.))
                .flex_shrink_0()
                .overflow_y_scroll()
                .px_3()
                .py_1()
                .bg(t.bg())
                .border_t_1()
                .border_color(t.line())
                .flex()
                .flex_wrap()
                .children(changes.iter().take(SHOWN).map(|(_, old, new)| row(old, new)))
                .when(more > 0, |d| d.child(div().text_color(t.dim()).child(format!("and {more} more")))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{blank, set};
    use super::{Edit, GRID, KEEP, Kind, Numbered, Numbers, PARTS};
    use core::prelude::v1::test;

    fn part(id: u64, reference: &str, x: i64, front: bool) -> Numbered {
        let at = [x * 1_000_000, 0];
        Numbered { id, reference: reference.into(), at, text: at, front, ..Default::default() }
    }

    #[test]
    fn the_project_is_asked_again_before_the_change() {
        let folder = std::env::temp_dir().join(format!("kb-numbers-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let board = folder.join("a.kicad_pcb");
        let says = |text: &str| std::fs::write(board.with_extension("kicad_pro"), text).unwrap();
        let on = r#"{"schematic":{"annotation":{"reused_sheet_suffixes":true}}}"#;
        let opened = |suffixes| Numbers { suffixes, ..Default::default() };
        // Without a project there are no suffixes.
        assert_eq!(opened(false).still(&board), Ok(()));
        says(on);
        assert!(opened(false).still(&board).unwrap_err().contains("changed meanwhile"));
        assert_eq!(opened(true).still(&board), Ok(()));
        says(&format!("\u{feff}{on}"));
        assert_eq!(opened(true).still(&board), Ok(()));
        for broken in ["", "{\"schematic\":"] {
            says(broken);
            assert!(opened(false).still(&board).unwrap_err().contains("cannot be read"));
        }
        std::fs::remove_file(board.with_extension("kicad_pro")).unwrap();
        std::fs::create_dir(board.with_extension("kicad_pro")).unwrap();
        assert!(opened(false).still(&board).unwrap_err().contains("cannot be read"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_form_says_what_it_does_and_does_that() {
        let mut f = blank(Kind::Numbers);
        f.numbers = Numbers { parts: vec![part(1, "R7", 0, true), part(2, "R1", 5, true), part(3, "R2", 9, false), part(4, "MH", 1, true)], schematic: true, ..Default::default() };
        f.selected = [2].into();
        f.lay_out_numbers(1.);
        f.settle();
        // What is selected is meant at first, and the number of another is not taken.
        assert_eq!(f.outcome().unwrap_err(), "Nothing to change. 1 number as before");
        set(&mut f, PARTS, "all");
        f.settle();
        let (edit, said) = f.edit().unwrap();
        assert_eq!(said, "Renumbers 3 parts. 1 part without a number left: MH");
        let Edit::SetProperties { changes } = edit else { panic!() };
        let changes: Vec<_> = changes.iter().map(|(id, key, new)| (*id, key.as_str(), new.as_str())).collect();
        assert_eq!(changes, [(2, "Reference", "R2"), (3, "Reference", "R3"), (1, "Reference", "R1")]);
        assert!(f.numbers_done().starts_with("Renumbered 3 parts. Now run Update Schematic"));
        for (name, value, why) in [(GRID, "x", GRID), ("Front starts at", "-1", "Front starts at"), ("Back prefix", "B R", "Back prefix")] {
            let was = f.typed(name).unwrap().to_owned();
            set(&mut f, name, value);
            f.settle();
            assert!(f.edit().unwrap_err().starts_with(why));
            assert!(f.numbers.found.changes.is_empty());
            set(&mut f, name, &was);
        }
        set(&mut f, KEEP, "MH\r\nR");
        f.settle();
        assert_eq!(f.edit().unwrap_err(), "No part is meant");
    }

    #[test]
    fn reannotate_grid_formats_and_validates_in_mm_mil_and_in() {
        use super::tool_options;
        use crate::engine::LengthUnit;
        for (unit, want_shown, too_big) in [
            (LengthUnit::Mm, "0.254 mm", "1001"),
            (LengthUnit::Mil, "10 mil", "40000"),
            (LengthUnit::In, "0.01 in", "40"),
        ] {
            let mut f = blank(Kind::Numbers);
            f.unit = unit;
            f.numbers = Numbers { parts: vec![part(1, "R2", 0, true), part(2, "R1", 5, true)], ..Default::default() };
            f.lay_out_numbers(0.254);
            assert_eq!(f.typed(GRID).unwrap(), want_shown, "unit={unit:?}");
            assert_eq!(f.how().unwrap().grid, 254_000, "unit={unit:?}");
            set(&mut f, GRID, &tool_options::shown(1000.0, unit));
            assert_eq!(f.how().unwrap().grid, 1_000_000_000, "unit={unit:?}");
            set(&mut f, GRID, too_big);
            let err = f.how().unwrap_err();
            assert!(err.contains(&tool_options::shown(1000.0, unit)), "unit={unit:?}: {err}");
        }
    }
}
