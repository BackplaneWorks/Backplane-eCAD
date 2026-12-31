//! Cleanup Graphics: the form for `engine/tidy_drawings.rs`.
use super::*;
use crate::engine::tidy_drawings::{Drawings, Tidied, Tidying};

const REDUNDANT: &str = "Drawings that are nothing, or there twice";
const RECTANGLES: &str = "Turn four lines into one rectangle";
const OUTLINE: &str = "Close gaps in the outline of the board";
const GAP: &str = "Gaps up to";

#[derive(Default)]
pub(super) struct Neat {
    drawings: Option<Drawings>,
    edit: Option<Edit>,
}
impl Neat {
    pub(super) fn read(doc: &mut crate::engine::Document) -> Result<Self, String> {
        Ok(Self { drawings: Some(doc.drawings()?), edit: None })
    }
}

impl Form {
    pub(super) fn lay_out_neat(&mut self) {
        self.head("What to clean up");
        self.tick(REDUNDANT, true);
        self.tick(RECTANGLES, true);
        self.tick(OUTLINE, false);
        // As KiCad has it at first.
        self.text(GAP, tool_options::shown(2., self.unit));
    }
    /// What becomes of the drawings, in words. Keeps the edit that does it.
    pub(super) fn neat_outcome(&mut self) -> Result<String, String> {
        self.neat.edit = None;
        let drawings = self.neat.drawings.as_ref().ok_or("The drawings are not read")?;
        let outline = if self.is(OUTLINE) {
            Some(self.long(GAP)?)
                .map(|g| {
                    if g > 0. && g < 1000. {
                        Ok(g)
                    } else {
                        Err(format!(
                            "{GAP}: type a length above 0 and below {}",
                            tool_options::shown(1000., self.unit),
                        ))
                    }
                })
                .transpose()?
        } else {
            None
        };
        let how = Tidying { redundant: self.is(REDUNDANT), rectangles: self.is(RECTANGLES), outline };
        if how == Tidying::default() {
            return Err("Tick what to clean up".into());
        }
        let found = drawings.clean(how);
        let ids = found.touched();
        if ids.is_empty() {
            return Err("Nothing to clean up".into());
        }
        self.neat.edit = Some(Edit::TidyDrawings { ids, how });
        Ok(said(&found))
    }
    pub(super) fn neat_edit(&self) -> Result<(Edit, String), String> {
        let said = self.outcome()?;
        Ok((self.neat.edit.clone().ok_or("Nothing to clean up")?, said))
    }
}
fn said(found: &Tidied) -> String {
    let gone = [(found.nothing.len(), "empty drawing"), (found.twice.len(), "double drawing")];
    let gone: Vec<String> = gone.into_iter().filter(|g| g.0 > 0).map(|(n, one)| counted(n, one)).collect();
    let mut all = vec![];
    if !gone.is_empty() {
        all.push(format!("Deletes {}", gone.join(", ")));
    }
    if !found.rectangles.is_empty() {
        all.push(format!("Turns {} into {}", counted(4 * found.rectangles.len(), "line"), counted(found.rectangles.len(), "rectangle")));
    }
    if !found.moved.is_empty() {
        all.push(format!("Moves the ends of {} of the outline", counted(found.moved.len(), "piece")));
    }
    all.join(". ")
}
/// How it reads once it is done.
pub(super) fn done(said: &str) -> String {
    said.replacen("Deletes", "Deleted", 1).replacen("Turns", "Turned", 1).replacen("Moves", "Moved", 1)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{blank, set};
    use super::*;
    use crate::editors::sexpr;
    use core::prelude::v1::test;

    #[test]
    fn cleanup_graphics_seeds_gap_in_active_unit() {
        for (unit, want) in [
            (LengthUnit::Mm, "2 mm"),
            (LengthUnit::Mil, "78.74016 mil"),
            (LengthUnit::In, "0.07874016 in"),
        ] {
            let mut f = blank(Kind::Neaten);
            f.unit = unit;
            f.lay_out_neat();
            assert_eq!(f.typed(GAP).unwrap(), want, "unit={unit:?}");
            assert!((f.long(GAP).unwrap() - 2.0).abs() < 1e-6, "unit={unit:?}");
        }
    }

    #[test]
    fn cleanup_graphics_rounds_gap_threshold_and_bounds_upper_limit() {
        let a = sexpr::parse(r#"(gr_line (start 0 10) (end 0 0) (layer "Edge.Cuts") (uuid "1"))"#).unwrap();
        let b = sexpr::parse(r#"(gr_line (start 0.254012 0) (end 10 0) (layer "Edge.Cuts") (uuid "2"))"#).unwrap();
        let drawings = Drawings(vec![(1, a), (2, b)]);

        // Exact 0.254012 mm gap stays open (0.254012 * 1e6 = 254012.00000000003 rounded to 254012 nm).
        let at_eq = drawings.clean(Tidying { redundant: false, rectangles: false, outline: Some(0.254012) });
        assert!(at_eq.moved.is_empty());
        // 1 nm above (0.254013 mm) closes it.
        let above = drawings.clean(Tidying { redundant: false, rectangles: false, outline: Some(0.254013) });
        assert!(!above.moved.is_empty());

        // Preview rejects >= 1000 mm and <= 0 with unit-aware message, matching Apply.
        for (unit, bad_hi, ok_hi) in [
            (LengthUnit::Mm, "1000", "999.999999"),
            (LengthUnit::Mil, "40000", "39370"),
            (LengthUnit::In, "40", "39.37"),
        ] {
            let mut f = blank(Kind::Neaten);
            f.unit = unit;
            f.neat.drawings = Some(drawings.clone());
            f.lay_out_neat();
            set(&mut f, REDUNDANT, "no");
            set(&mut f, RECTANGLES, "no");
            set(&mut f, OUTLINE, "yes");
            set(&mut f, GAP, bad_hi);
            let err = f.neat_outcome().unwrap_err();
            assert!(err.contains(&tool_options::shown(1000., unit)), "unit={unit:?}: {err}");
            set(&mut f, GAP, ok_hi);
            assert!(f.neat_outcome().is_ok(), "unit={unit:?}");
        }
    }
}
