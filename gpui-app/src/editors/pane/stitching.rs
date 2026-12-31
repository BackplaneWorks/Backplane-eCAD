//! Via stitching areas for the person: leaving vias out and giving them back, and the list of all that
//! is generated, which rebuilds it. The area's own form is that of its properties, in `item_form.rs`.
use super::*;
use crate::engine::stitching::TUNING;

/// What of all that is generated is made once more.
#[derive(Clone, Copy)]
pub(in super::super) enum Which {
    All,
    Tuning,
    Selected,
}

impl Form {
    /// Which of them are ticked.
    fn ticked(&self) -> Vec<&crate::engine::stitching::Generator> {
        let ticks = self.fields.iter().filter_map(|f| if let Value::Tick(on) = f.value { Some(on) } else { None });
        self.generators.iter().zip(ticks).filter(|(_, on)| *on).map(|(g, _)| g).collect()
    }
    fn lay_out_generators(&mut self) {
        let mut sort = "";
        for (i, g) in self.generators.clone().iter().enumerate() {
            if g.sort != sort {
                sort = g.sort;
                self.head(&format!("{sort} ({})", self.generators.iter().filter(|o| o.sort == sort).count()));
            }
            self.tick(format!("{}. {}", i + 1, g.said), false);
        }
        self.active = 1;
    }
    pub(super) fn generators_edit(&self) -> Result<(Edit, String), String> {
        let ticked = self.ticked();
        // With none ticked it is for all of them.
        let all: Vec<_> = if ticked.is_empty() { self.generators.iter().collect() } else { ticked };
        let ids = all.iter().flat_map(|g| g.ids.iter().copied()).collect();
        Ok((Edit::Rebuild { ids }, format!("Rebuilds {}", match all.len() {
            n if n == self.generators.len() && n > 1 => format!("all {n}"),
            1 => "1 of them".into(),
            n => format!("{n} of them"),
        })))
    }
}

impl KicadBloodPane {
    fn a_board(&mut self) -> Result<&mut Sheet, String> {
        if self.mode() != EditorMode::Pcb {
            return Err("This works on a board".into());
        }
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        Ok(sheet)
    }
    pub(super) fn open_generators(&mut self) -> Result<(), String> {
        let sheet = self.a_board()?;
        let generators = sheet.doc.generators()?;
        if generators.is_empty() {
            return Err("Nothing on this board is generated: no stitching areas, microvia stacks or tuning patterns".into());
        }
        let mut form = Form { generators, ..Form::new(Kind::Generators, sheet.doc.path().to_owned(), sheet.doc.revision()) };
        form.lay_out_generators();
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }
    /// Those that are ticked in the list are chosen on the board, and shown.
    pub(super) fn settle_generators(&mut self) {
        let Some(form) = self.bulk.as_ref().filter(|f| f.kind == Kind::Generators) else { return };
        let ids: BTreeSet<u64> = form.ticked().iter().flat_map(|g| g.ids.iter().copied()).collect();
        let Ok(sheet) = self.sheet() else { return };
        if ids.iter().eq(sheet.tools.selection.iter().collect::<BTreeSet<_>>()) {
            return;
        }
        sheet.tools.selection = ids.iter().copied().collect();
        let ids: Vec<u64> = ids.into_iter().collect();
        if let Some(area) = sheet.scene.bounds_of(&ids) {
            sheet.view.fit(area);
        }
    }
    pub(in super::super) fn stitch_exclude(&mut self) -> Result<(), String> {
        let sheet = self.a_board()?;
        let mut ids = vec![];
        for id in sheet.tools.selection.clone() {
            if sheet.doc.stitched_by(id)?.is_some() {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            return Err("Select vias of a stitching area first".into());
        }
        sheet.tools.selection.clear();
        let n = ids.len();
        self.apply(&[Edit::LeaveOut { ids }])?;
        self.message = Some(format!("{} left out of the stitching", counted(n, "via")));
        Ok(())
    }
    pub(in super::super) fn stitch_clear(&mut self) -> Result<(), String> {
        let sheet = self.a_board()?;
        let picked = sheet.tools.selection.clone();
        let areas: Vec<_> = sheet.doc.stitchings()?.into_iter().filter(|a| picked.contains(&a.id)).collect();
        if areas.is_empty() {
            return Err("Select a stitching area first".into());
        }
        let ids: Vec<u64> = areas.iter().filter(|a| a.left_out).map(|a| a.id).collect();
        if ids.is_empty() {
            return Err("No vias are left out of it".into());
        }
        self.apply(&[Edit::GiveBack { ids }])?;
        self.message = Some("The vias that were left out are back".into());
        Ok(())
    }
    /// What to say of so many that were to be rebuilt.
    pub(super) fn rebuilt(&mut self, all: usize) -> Result<String, String> {
        let kept = self.sheet()?.doc.take_kept();
        let done = format!("Rebuilt {}", counted(all - kept.len().min(all), "generator"));
        Ok(match kept.first() {
            Some(why) => format!("{done}. {} as it was: {why}", if kept.len() == 1 { "1 tuning pattern stays".to_owned() } else { format!("{} tuning patterns stay", kept.len()) }),
            None => done,
        })
    }
    /// Once more from what they say: all that is generated, or what is selected of it.
    pub(in super::super) fn rebuild(&mut self, which: Which) -> Result<(), String> {
        let sheet = self.a_board()?;
        let picked = sheet.tools.selection.clone();
        let all: Vec<_> = sheet.doc.generators()?.into_iter().filter(|g| match which {
            Which::All => true,
            Which::Tuning => g.sort == TUNING,
            Which::Selected => g.ids.iter().any(|id| picked.contains(id)),
        }).collect();
        if all.is_empty() {
            return Err(match which {
                Which::All => "Nothing on this board is generated",
                Which::Tuning => "This board has no tuning patterns",
                Which::Selected => "Select a stitching area, a microvia stack or a tuning pattern first",
            }.into());
        }
        let ids = all.iter().flat_map(|g| g.ids.iter().copied()).collect();
        self.apply(&[Edit::Rebuild { ids }])?;
        self.message = Some(self.rebuilt(all.len())?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{blank, set};
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn those_that_are_ticked_are_rebuilt() {
        let one = |id: u64, sort, said: &str| crate::engine::stitching::Generator { id, ids: vec![id, id + 1], sort, said: said.into() };
        let mut form = Form { generators: vec![one(1, "Microvia stacks", "A"), one(5, "Via stitching", "GND"), one(9, "Via stitching", "VCC")], ..blank(Kind::Generators) };
        form.lay_out_generators();
        let heads: Vec<&str> = form.fields.iter().filter(|f| matches!(f.value, Value::Head)).map(|f| f.name.as_str()).collect();
        assert_eq!(heads, ["Microvia stacks (1)", "Via stitching (2)"]);
        let asked = |form: &Form| {
            let (Edit::Rebuild { ids }, said) = form.generators_edit().unwrap() else { panic!() };
            (ids, said)
        };
        assert_eq!(asked(&form), (vec![1, 2, 5, 6, 9, 10], "Rebuilds all 3".into()));
        set(&mut form, "3. VCC", "yes");
        assert_eq!(asked(&form), (vec![9, 10], "Rebuilds 1 of them".into()));
    }
}
