//! Move Corner To and Move Midpoint To (`PCB_POINT_EDITOR::movePoint`): the point of a drawing or a zone that is under
//! the pointer, or was last taken hold of, goes to an exact place.
use super::*;
use crate::editors::{arc_edit::ArcEdit, corners::{Figure, Grip}};

const X: &str = "X";
const Y: &str = "Y";

/// The item with the point, as it was when the form was opened.
#[derive(Default)]
pub(super) struct Held {
    of: Option<(u64, Figure, Grip, XY)>,
    arcs: ArcEdit,
    /// Of the document then: another board in its place may have something else under the same number.
    mark: Option<crate::engine::Mark>,
}

impl Form {
    fn lay_out_point(&mut self) {
        let Some((_, _, grip, at)) = &self.point.of else { return };
        let (title, at) = (if matches!(grip, Grip::Side(..)) { "Midpoint" } else { "Corner" }, *at);
        self.head(&format!("{title} goes to"));
        self.text(X, self.fmt_len(at[0]));
        self.text(Y, self.fmt_len(at[1]));
        self.active = 1;
    }
    /// The change, and what it does in words.
    pub(super) fn point_edit(&self) -> Result<(Edit, String), String> {
        let (id, was, grip, at) = self.point.of.as_ref().ok_or("The point is gone")?;
        let nm = |p: XY| p.map(|v| (v * 1e6).round() / 1e6);
        let to = nm([self.long(X)?, self.long(Y)?]);
        // KiCad's coordinates go no farther.
        if to.iter().any(|v| v.abs() > 2147.) {
            return Err("That is outside of what a board can hold".into());
        }
        // Asked first: even the place it has would shape an arc anew whose middle is not halfway.
        const STAYS: &str = "It is there already, or cannot go there";
        if to == nm(*at) {
            return Err(STAYS.into());
        }
        let figure = was.moved_as(*grip, to, self.point.arcs);
        // An arc's point may only go along a line or round a circle.
        let Some((_, now)) = figure.grips().into_iter().find(|g| g.0 == *grip).filter(|g| g.1 != *at) else {
            return Err(STAYS.into());
        };
        if figure.crosses() || figure.flat() {
            return Err("Its outline would cross itself or have no area".into());
        }
        Ok((Edit::Redraw { id: *id, figure, also: None }, format!("Moves the point to {}, {}{}", self.fmt_len(now[0]), self.fmt_len(now[1]), if now == to { "" } else { ", the nearest it can go" })))
    }
}

impl KicadBloodPane {
    pub(super) fn open_move_point(&mut self) -> Result<(), String> {
        const NONE: &str = "Select a drawing or a zone and point at one of its points first";
        if self.mode() != EditorMode::Pcb {
            return Err("This works on a board".into());
        }
        let unit = self.ui.status_bar.unit();
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        let (id, grip, at) = sheet.tools.held_point(5. / sheet.view.px_per_mm()).ok_or(NONE)?;
        let figure = sheet.doc.figure(id)?.ok_or(NONE)?.figure;
        let held = Held { of: Some((id, figure, grip, at)), arcs: sheet.tools.arcs, mark: Some(sheet.doc.mark()) };
        let mut form = Form { unit, point: held, ..Form::new(Kind::Point, sheet.doc.path().to_owned(), sheet.doc.revision()) };
        form.lay_out_point();
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }
    pub(super) fn apply_move_point(&mut self) -> Result<(), String> {
        let form = self.bulk.as_ref().ok_or("The form is closed")?;
        let ((edit, said), path, mark) = (form.point_edit()?, form.path.clone(), form.point.mark);
        let sheet = self.sheet()?;
        if sheet.doc.path() != path || sheet.doc.behind()? || mark != Some(sheet.doc.mark()) {
            return Err("The document changed meanwhile. Close this and open it again".into());
        }
        self.apply(&[edit])?;
        self.message = Some(said.replacen("Moves", "Moved", 1));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{blank, set};
    use super::*;
    use core::prelude::v1::test;

    fn form(figure: Figure, grip: Grip) -> Form {
        let at = figure.grips().into_iter().find(|g| g.0 == grip).unwrap().1;
        let mut f = Form { point: Held { of: Some((7, figure, grip, at)), arcs: ArcEdit::Ends, mark: None }, ..blank(Kind::Point) };
        f.lay_out_point();
        f
    }
    fn made(f: &Form) -> Figure {
        let Ok((Edit::Redraw { id: 7, figure, also: None }, _)) = f.point_edit() else { panic!("{:?}", f.point_edit().map(|e| e.1)) };
        figure
    }
    #[test]
    fn a_corner_goes_to_an_exact_place() {
        let square = || Figure::Poly(vec![vec![[0., 0.], [10., 0.], [10., 10.], [0., 10.]]]);
        let mut f = form(square(), Grip::Corner(0, 1));
        assert_eq!(f.fields[0].name, "Corner goes to");
        assert!(f.point_edit().is_err(), "it is there");
        set(&mut f, X, "12.345678");
        set(&mut f, Y, "-100 mil");
        assert_eq!(f.point_edit().unwrap().1, "Moves the point to 12.345678 mm, -2.54 mm");
        assert_eq!(made(&f), Figure::Poly(vec![vec![[0., 0.], [12.345678, -2.54], [10., 10.], [0., 10.]]]));
        // Across the side opposite.
        set(&mut f, X, "-5");
        set(&mut f, Y, "5");
        assert!(f.point_edit().unwrap_err().contains("cross"));
        set(&mut f, X, "3000");
        assert!(f.point_edit().unwrap_err().contains("outside"));
        let mut f = form(square(), Grip::Side(0, 1));
        assert_eq!(f.fields[0].name, "Midpoint goes to");
        set(&mut f, X, "14");
        assert_eq!(made(&f), Figure::Poly(vec![vec![[0., 0.], [14., 0.], [14., 10.], [0., 10.]]]));
    }
    #[test]
    fn an_arc_keeps_what_it_keeps_when_pulled() {
        let arc = Figure::Arc([100., 100.], [105., 95.], [110., 100.]);
        let mut f = form(arc.clone(), Grip::Point(3));
        // The centre stays between the ends.
        set(&mut f, X, "108");
        assert!(f.point_edit().is_err());
        set(&mut f, Y, "97");
        assert_eq!(f.point_edit().unwrap().1, "Moves the point to 105 mm, 97 mm, the nearest it can go");
        assert_eq!(made(&f), arc.moved_as(Grip::Point(3), [105., 97.], ArcEdit::Ends));
    }
    #[test]
    fn an_arc_stays_when_its_point_does() {
        // Its middle point is not halfway.
        let arc = Figure::Arc([0., 0.], [0.1, 0.1], [10., 0.]);
        for (grip, _) in arc.grips() {
            for arcs in [ArcEdit::Center, ArcEdit::Radius, ArcEdit::Ends] {
                let mut f = form(arc.clone(), grip);
                f.point.arcs = arcs;
                assert!(f.point_edit().unwrap_err().contains("already"), "{grip:?} {arcs:?}");
            }
        }
    }
}
