//! Outset Items in the footprint editor, mostly for a courtyard around drawings and pads.
use super::*;
use crate::engine::{outset::{How, Source, outset}, pads::copper_in_library};

const ORIGINAL: &str = "as the original";
const LAYERS: [&str; 1 + footprint_editor::LAYERS.len()] = {
    let mut all = [ORIGINAL; 1 + footprint_editor::LAYERS.len()];
    let mut i = 0;
    while i < footprint_editor::LAYERS.len() {
        all[i + 1] = footprint_editor::LAYERS[i];
        i += 1;
    }
    all
};
const BY: usize = 0;
const ROUND: usize = 1;
const LAYER: usize = 2;
const OWN: usize = 3;
const WIDTH: usize = 4;
const GRID: usize = 5;
const DELETE: usize = 6;

/// As `KiCad`'s footprint editor has it at first.
pub(super) fn rows() -> Vec<Field> {
    let row = |label: &str, kind, value: &str| Field { label: label.into(), path: vec![], index: 0, kind, value: value.into() };
    vec![
        row("Distance", FieldKind::Length, "0.25"),
        row("Round corners", FieldKind::Flag, "no"),
        row("Layer", FieldKind::Choice(&LAYERS), "F.CrtYd"),
        row("Keep line widths", FieldKind::Flag, "yes"),
        row("Else line width", FieldKind::Length, "0.05"),
        row("Out to a grid of", FieldKind::OptionalLength, "0.01"),
        row("Delete drawings", FieldKind::Flag, "no"),
    ]
}

/// What these rows draw around `nodes`, and which of them are done.
#[cfg(test)]
fn drawn(rows: &[Field], nodes: &[&Sexpr]) -> Result<(Vec<Sexpr>, Vec<bool>), String> {
    drawn_in(rows, nodes, LengthUnit::Mm)
}

fn drawn_in(rows: &[Field], nodes: &[&Sexpr], unit: LengthUnit) -> Result<(Vec<Sexpr>, Vec<bool>), String> {
    let yes = |i: usize| rows[i].value == "yes";
    let size = |i: usize| crate::engine::length_in(rows[i].value.trim(), unit).map_err(|_| format!("{} must be a number", rows[i].label));
    let wide = size(WIDTH)?;
    let how = How {
        by: size(BY)?,
        round: yes(ROUND),
        layer: Some(&*rows[LAYER].value).filter(|l| *l != ORIGINAL),
        width: (!yes(OWN)).then_some(wide),
        grid: if rows[GRID].value.trim().is_empty() { None } else { Some(size(GRID)?).filter(|g| *g != 0.) },
        usual: &|_| wide,
    };
    how.check()?;
    if wide <= 0. {
        return Err("Type a line width above zero".into());
    }
    let mut made = vec![];
    let done = nodes.iter().map(|n| {
        let source = if n.key() == "pad" { Source::Pad(copper_in_library(n)) } else { Source::Drawing((*n).clone()) };
        let new = outset(&source, &how, "fp_");
        let some = !new.is_empty();
        made.extend(new);
        some
    }).collect();
    if made.is_empty() {
        return Err(if how.by <= 0. { "Nothing would be left inside" } else { "Select lines, arcs, rectangles, circles or pads first" }.into());
    }
    Ok((made, done))
}

/// What the rows on screen are for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Asked {
    Outset,
    Cleanup,
    Create,
    Renumber,
    Point { cell: usize, id: u64, grip: Grip, mark: (u64, u64) },
}

impl Asked {
    fn preset(self) -> Option<usize> {
        Some(match self {
            Self::Outset => 0,
            Self::Cleanup => 1,
            Self::Create => 2,
            Self::Renumber => 3,
            Self::Point { .. } => return None,
        })
    }
}

fn point_rows(at: XY, unit: LengthUnit) -> Vec<Field> {
    ["X", "Y"].into_iter().zip(at).map(|(label, v)| Field {
        label: label.into(), path: vec![], index: 0, kind: FieldKind::Length,
        value: shown_length(v, unit),
    }).collect()
}

fn moved_point(n: &Sexpr, grip: Grip, rows: &[Field], unit: LengthUnit, arcs: ArcEdit) -> Result<Sexpr, String> {
    let coordinate = |f: &Field| crate::engine::length_in(f.value.trim(), unit)
        .ok().filter(|v| v.is_finite() && v.abs() <= 2147.)
        .map(|v| (v * 1e6).round() / 1e6)
        .ok_or_else(|| format!("{} is outside the drawing range", f.label));
    let [x, y] = rows else { return Err("Enter both coordinates".into()) };
    let to = [coordinate(x)?, coordinate(y)?];
    let old = crate::engine::figures::drawing(n).ok_or("Select a drawing or a zone")?;
    let here = old.grips().into_iter().find(|g| g.0 == grip).ok_or("The point is gone")?.1;
    if here == to { return Err("The point is already there".into()); }
    let new = old.moved_as(grip, to, arcs);
    if new.flat() || new.crosses() || new == old {
        return Err("The point cannot go there".into());
    }
    crate::engine::figures::drawing_with(n, &new)
}

impl LibraryEditor {
    pub(super) fn ask_rows(&mut self, what: Asked) {
        self.cancel();
        self.asked = what;
        let unit = self.length_unit;
        let mut rows = self.outset_kept[what.preset().expect("saved form")].clone();
        for f in &mut rows {
            f.value = format_field_value(f, unit);
        }
        self.outset = Some(rows);
    }
    /// Done with them: they come back the next time.
    pub(super) fn keep_rows(&mut self, mut rows: Vec<Field>) {
        let unit = self.length_unit;
        for f in &mut rows {
            if matches!(f.kind, FieldKind::Length | FieldKind::OptionalLength) {
                let text = f.value.trim();
                if text.is_empty() {
                    f.value.clear();
                } else if let Ok(mm) = crate::engine::length_in(text, unit)
                    && mm.is_finite()
                {
                    f.value = num(mm).text();
                }
            }
        }
        if let Some(index) = self.asked.preset() { self.outset_kept[index] = rows; }
        self.outset = None;
    }
    pub(crate) fn open_move_point(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.busy() { return Err("Finish the current edit first".into()); }
        let (id, n) = self.held().ok_or("Select a drawing or zone first")?;
        if self.doc.symbols || n.key() == "pad" { return Err("Select a footprint drawing or zone".into()); }
        let grips = self.grips();
        let grip = self.view.cursor.and_then(|p| nearest_grip(&grips, p, self.reach()))
            .or_else(|| self.last_grip.filter(|g| (g.0, g.1) == (self.current, id)).map(|g| g.2));
        let (grip, at) = grips.into_iter().find(|g| Some(g.0) == grip).ok_or("Point at a corner or midpoint first")?;
        self.asked = Asked::Point { cell: self.current, id, grip, mark: self.doc.mark() };
        self.outset = Some(point_rows(at, self.length_unit));
        self.begin(Target::Outset(0), "X");
        cx.notify();
        Ok(())
    }

    pub(super) fn open_outset(&mut self, cx: &mut Context<Self>) {
        if self.picked().is_empty() {
            self.message = Some("Select drawings or pads first".into());
        } else {
            self.ask_rows(Asked::Outset);
        }
        cx.notify();
    }
    pub(super) fn set_outset(&mut self, row: usize, value: &str, unit: LengthUnit) -> bool {
        let limit = if matches!(self.asked, Asked::Point { .. }) { 2147. } else { 1000. };
        let Some(f) = self.outset.as_mut().and_then(|r| r.get_mut(row)) else { return true };
        if f.kind == FieldKind::Text {
            f.value = value.trim().into();
            return true;
        }
        if matches!(f.kind, FieldKind::Length | FieldKind::OptionalLength) {
            let blank = f.kind == FieldKind::OptionalLength && value.trim().is_empty();
            if blank {
                f.value.clear();
                return true;
            }
            if let Ok(v) = crate::engine::length_in(value.trim(), unit)
                && v.is_finite()
                && v.abs() <= limit
            {
                f.value = if unit == self.length_unit {
                    value.trim().into()
                } else {
                    shown_length(v, self.length_unit)
                };
                return true;
            }
            self.message = Some(format!("{} must be at most {}", f.label, shown_length(limit, unit)));
            return false;
        }
        let blank = f.kind == FieldKind::Optional && value.trim().is_empty();
        if blank || value.trim().parse::<f64>().is_ok_and(|v| v.is_finite() && v.abs() <= 1000.) {
            f.value = value.trim().into();
            true
        } else {
            self.message = Some(format!("{} must be a number up to 1000", f.label));
            false
        }
    }
    /// Ticks change at once and choices open a menu. False for what is typed.
    pub(super) fn pick_outset(&mut self, row: usize, f: &Field, at: Point<Pixels>) -> bool {
        let put = move |this: &mut Self, value: &str| if let Some(f) = this.outset.as_mut().and_then(|r| r.get_mut(row)) { f.value = value.into() };
        match f.kind {
            FieldKind::Flag => put(self, if f.value == "yes" { "no" } else { "yes" }),
            FieldKind::Choice(options) => {
                self.menu = Some(Menu {
                    at,
                    current: options.iter().position(|o| *o == f.value),
                    options: options.iter().map(|o| ((*o).into(), footprint_editor::LAYERS.contains(o).then(|| layer_color(o)))).collect(),
                    pick: Rc::new(move |this, i, _| put(this, options[i])),
                });
            }
            _ => return false,
        }
        true
    }
    pub(super) fn make_outset(&mut self, cx: &mut Context<Self>) {
        if !self.commit_field(cx) {
            return cx.notify();
        }
        match self.asked {
            Asked::Point { cell, id, grip, mark } => {
                let Some((_, n)) = self.held().filter(|(i, _)| *i == id && self.current == cell && self.doc.mark() == mark) else {
                    self.message = Some("The selection changed. Choose the point again".into());
                    return cx.notify();
                };
                let changed = moved_point(n, grip, self.outset.as_deref().unwrap_or_default(), self.length_unit, self.arcs);
                if self.edit(cx, |part| {
                    *node_mut(part, id).ok_or("The drawing is gone")? = changed?;
                    Ok(())
                }).is_some() {
                    self.outset = None;
                    self.last_grip = Some((cell, id, grip));
                    self.sync(cx);
                }
                return cx.notify();
            }
            Asked::Outset => {}
            Asked::Cleanup => return self.make_cleanup(cx),
            Asked::Create => return self.make_convert(cx),
            Asked::Renumber => return self.begin_numbers(cx),
        }
        let (Some(rows), Some(cell)) = (&self.outset, self.cell()) else { return };
        let picked: Vec<(u64, &Sexpr)> = self.selected.iter().filter_map(|&i| Some((i, node(cell, i)?))).filter(|n| n.1.key() != "property").collect();
        let nodes: Vec<&Sexpr> = picked.iter().map(|p| p.1).collect();
        let (made, done) = match drawn_in(rows, &nodes, self.length_unit) {
            Ok(made) => made,
            Err(e) => {
                self.message = Some(e);
                return cx.notify();
            }
        };
        let left = done.iter().filter(|d| !**d).count();
        let gone: Vec<usize> = if rows[DELETE].value == "yes" {
            picked.iter().zip(&done).filter(|(p, done)| **done && p.1.key() != "pad").map(|(p, _)| p.0 as u32 as usize).collect()
        } else {
            vec![]
        };
        let count = made.len();
        let rows = rows.clone();
        let placed = self.edit(cx, |cell| {
            let mut at = 0;
            cell.items_mut().retain(|_| {
                at += 1;
                !gone.contains(&(at - 1))
            });
            Ok(footprint_editor::insert(cell, made))
        });
        if let Some(ids) = placed {
            self.keep_rows(rows);
            self.selected = ids.into_iter().collect();
            let left = if left > 0 { format!(". {left} cannot have one") } else { String::new() };
            self.message = Some(format!("{count} new drawing{} around the selection{left}", if count == 1 { "" } else { "s" }));
            self.sync(cx);
        }
    }
    pub(super) fn render_outset(&self, rows: &[Field], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let fields = rows.iter().enumerate().map(|(i, f)| self.render_field(1100 + i, Target::Outset(i), f.clone(), cx)).collect();
        let (title, verb) = match self.asked {
            Asked::Point { grip: Grip::Side(..), .. } => ("Move Midpoint To", "Move"),
            Asked::Point { .. } => ("Move Corner To", "Move"),
            Asked::Outset => ("Outset: draw around the selection", "Draw"),
            Asked::Cleanup => ("Clean up the drawings", "Clean Up"),
            Asked::Create => ("Create from the selection", "Create"),
            Asked::Renumber => ("Renumber pads", "Start"),
        };
        self.render_ask(title, verb, fields, Self::make_outset, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{ArcDraw, Asked, BY, DELETE, GRID, LAYER, LAYERS, LibDoc, LibraryEditor, ORIGINAL, OWN, WIDTH, drawn, drawn_in, rows};
    use crate::{editors::sexpr::parse, engine::LengthUnit};

    #[test]
    fn footprint_move_corner_and_midpoint_to() {
        use super::{ArcEdit, Grip, moved_point, point_rows};
        let n = parse("(fp_poly (pts (xy 0 0) (xy 10 0) (xy 10 10) (xy 0 10)) (layer F.Fab))").unwrap();
        let moved = |g, at| moved_point(&n, g, &point_rows(at, LengthUnit::Mm), LengthUnit::Mm, ArcEdit::Ends);
        for (grip, at) in [(Grip::Corner(0, 0), [-1., -2.]), (Grip::Side(0, 0), [5., -3.])] {
            let result = moved(grip, at).unwrap();
            assert_eq!(result.get("layer"), n.get("layer"));
            assert!(crate::engine::figures::drawing(&result).unwrap().grips().contains(&(grip, at)));
        }
        assert!(moved(Grip::Corner(0, 0), [20., 5.]).is_err());
        assert!(moved(Grip::Corner(0, 0), [0., 0.]).is_err());
    }

    #[test]
    fn a_courtyard_goes_around_pads_and_drawings() {
        let pad = parse("(pad \"1\" smd roundrect (at 1 0 90) (size 1 0.6) (layers \"F.Cu\") (roundrect_rratio 0.25))").unwrap();
        let body = parse("(fp_rect (start -1.603 -0.8) (end 1.603 0.8) (stroke (width 0.1) (type solid)) (fill no) (layer \"F.Fab\"))").unwrap();
        let text = parse("(fp_text user \"a\" (at 0 0) (layer \"F.Fab\"))").unwrap();
        let mut r = rows();
        let (made, done) = drawn(&r, &[&pad, &body, &text]).unwrap();
        assert_eq!(done, [true, true, false]);
        let said = |i: usize| (made[i].key().to_owned(), made[i].get("layer").unwrap().arg(0), made[i].at(&["stroke", "width"]).unwrap().num(0).unwrap());
        assert_eq!((said(0), said(1)), (("fp_poly".into(), "F.CrtYd".into(), 0.05), ("fp_rect".into(), "F.CrtYd".into(), 0.1)));
        assert_eq!(made[1].xy("start"), Some([-1.86, -1.05]));
        r[GRID].value.clear();
        r[LAYER].value = ORIGINAL.into();
        r[OWN].value = "no".into();
        let (made, _) = drawn(&r, &[&body]).unwrap();
        assert_eq!((made[0].xy("start"), made[0].get("layer").unwrap().arg(0), made[0].at(&["stroke", "width"]).unwrap().num(0)), (Some([-1.853, -1.05]), "F.Fab".into(), Some(0.05)));
        r[BY].value = "-1".into();
        assert!(drawn(&r, &[&body]).unwrap_err().contains("inside"));
        assert!(drawn(&rows(), &[&text]).is_err());
        assert_eq!((LAYERS[0], LAYERS[3], rows().len()), (ORIGINAL, "F.CrtYd", DELETE + 1));

        // Mil & inch inputs produce identical geometry to 0.254 mm outset, 0.0508 mm line width, no grid.
        let mut r_mil = rows();
        r_mil[BY].value = "10".into();
        r_mil[OWN].value = "no".into();
        r_mil[WIDTH].value = "2".into();
        r_mil[GRID].value.clear();
        let (made_mil, _) = drawn_in(&r_mil, &[&body], LengthUnit::Mil).unwrap();
        let mut r_in = rows();
        r_in[BY].value = "0.01".into();
        r_in[OWN].value = "no".into();
        r_in[WIDTH].value = "0.002".into();
        r_in[GRID].value.clear();
        let (made_in, _) = drawn_in(&r_in, &[&body], LengthUnit::In).unwrap();
        assert_eq!(made_mil[0].xy("start"), Some([-1.857, -1.054]));
        assert_eq!(made_in[0].xy("start"), made_mil[0].xy("start"));
        assert_eq!(made_mil[0].at(&["stroke", "width"]).unwrap().num(0), Some(0.0508));
        assert_eq!(made_in[0].at(&["stroke", "width"]).unwrap().num(0), Some(0.0508));
    }

    #[test]
    #[ignore = "requires isolated X display"]
    fn footprint_move_point_dialog_in_window() {
        crate::window_test::on_main(footprint_move_point_dialog)
    }

    fn footprint_move_point_dialog() {
        use gpui::{AppContext, Application, WindowOptions};
        use std::{cell::Cell, rc::Rc};

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().canonicalize().unwrap().join("rect.kicad_mod");
        std::fs::write(
            &path,
            "(footprint \"rect\" (version 20241229) (generator \"pcbnew\") (layer \"F.Cu\")\n\
             \t(fp_rect (start -1 -1) (end 1 1) (stroke (width 0.1) (type solid)) (fill no) (layer \"F.Fab\"))\n\
             )\n",
        )
        .unwrap();

        let done = Rc::new(Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let made = Rc::new(std::cell::RefCell::new(None));
            let (keep, fp_path) = (made.clone(), path.clone());
            cx.open_window(WindowOptions::default(), |_window, cx| {
                let doc = LibDoc::open(&fp_path).unwrap();
                let ed = cx.new(|cx| LibraryEditor::new(doc, cx));
                keep.replace(Some(ed.clone()));
                ed
            })
            .unwrap();
            let ed = made.take().unwrap();
            cx.spawn(async move |cx| {
                ed.update(cx, |e, cx| {
                    let cell = e.cell().unwrap();
                    let rect_id = cell.items().iter().position(|n| n.key() == "fp_rect").unwrap() as u64;
                    e.selected = [rect_id].into();
                    e.view.cursor = Some([-1.0, -1.0]);
                    e.open_move_point(cx).unwrap();
                    assert!(matches!(e.asked, Asked::Point { .. }));
                    assert!(e.set_outset(0, "-2.5", LengthUnit::Mm));
                    assert!(e.set_outset(1, "-1.5", LengthUnit::Mm));
                    e.editing = None;
                    e.make_outset(cx);
                    assert!(e.outset.is_none(), "dialog closed after submit: {:?}", e.message);
                    assert!(e.save(cx), "saved updated footprint");
                    let saved = std::fs::read_to_string(&path).unwrap();
                    assert!(saved.contains("(start -2.5 -1.5)"), "moved corner saved: {saved}");
                    assert!(e.doc.undo(), "undo restores original corner");
                    assert!(e.doc.text().contains("(start -1 -1)"));
                })
                .unwrap();
                ended.set(true);
                cx.update(crate::window_test::finish).unwrap();
            })
            .detach();
        });
        assert!(done.get());
    }

    #[test]
    #[ignore = "requires isolated X display"]
    fn symbol_editor_draws_arc_in_window() {
        crate::window_test::on_main(symbol_editor_draws_arc)
    }

    fn symbol_editor_draws_arc() {
        use gpui::{AppContext, Application, WindowOptions};
        use std::{cell::Cell, rc::Rc};

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().canonicalize().unwrap().join("arc.kicad_sym");
        std::fs::write(
            &path,
            "(kicad_symbol_lib (version 20241209) (generator \"kicad_symbol_editor\")\n\
             \t(symbol \"A1\" (in_bom yes) (on_board yes)\n\
             \t\t(property \"Reference\" \"U\" (at 0 0 0) (effects (font (size 1.27 1.27))))\n\
             \t\t(property \"Value\" \"A1\" (at 0 -2.54 0) (effects (font (size 1.27 1.27))))\n\
             \t\t(symbol \"A1_1_1\")\n\
             \t)\n)\n",
        )
        .unwrap();

        let done = Rc::new(Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let made = Rc::new(std::cell::RefCell::new(None));
            let (keep, sym_path) = (made.clone(), path.clone());
            cx.open_window(WindowOptions::default(), |_window, cx| {
                let doc = LibDoc::open(&sym_path).unwrap();
                let ed = cx.new(|cx| LibraryEditor::new(doc, cx));
                keep.replace(Some(ed.clone()));
                ed
            })
            .unwrap();
            let ed = made.take().unwrap();
            cx.spawn(async move |cx| {
                ed.update(cx, |e, cx| {
                    assert!(e.draw_arcs(Some(ArcDraw::Center), cx));
                    for at in [[0.0, 0.0], [2.54, 0.0], [0.0, 2.54]] {
                        let mut points = std::mem::take(&mut e.points);
                        let made = e.pen.click(&mut points, at, false, || None);
                        e.draw_arc(made, cx);
                        e.points = points;
                    }
                    assert!(e.save(cx), "saved symbol with arc");
                    let saved = std::fs::read_to_string(&path).unwrap();
                    assert!(saved.contains("(arc"), "symbol arc saved: {saved}");
                    assert!(e.doc.undo(), "undo removes drawn arc");
                    assert!(!e.doc.text().contains("(arc"));
                })
                .unwrap();
                ended.set(true);
                cx.update(crate::window_test::finish).unwrap();
            })
            .detach();
        });
        assert!(done.get());
    }

    #[test]
    #[ignore = "requires isolated X display"]
    fn footprint_outset_other_layer_and_delete_originals_in_window() {
        crate::window_test::on_main(footprint_outset_other_layer_and_delete_originals)
    }

    fn footprint_outset_other_layer_and_delete_originals() {
        use gpui::{AppContext, Application, WindowOptions};
        use std::{cell::Cell, rc::Rc};

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().canonicalize().unwrap().join("outset.kicad_mod");
        std::fs::write(
            &path,
            "(footprint \"outset\" (version 20241229) (generator \"pcbnew\") (layer \"F.Cu\")\n\
             \t(fp_rect (start -1 -1) (end 1 1) (stroke (width 0.1) (type solid)) (fill no) (layer \"F.Fab\"))\n\
             )\n",
        )
        .unwrap();

        let done = Rc::new(Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let made = Rc::new(std::cell::RefCell::new(None));
            let (keep, fp_path) = (made.clone(), path.clone());
            cx.open_window(WindowOptions::default(), |_window, cx| {
                let doc = LibDoc::open(&fp_path).unwrap();
                let ed = cx.new(|cx| LibraryEditor::new(doc, cx));
                keep.replace(Some(ed.clone()));
                ed
            })
            .unwrap();
            let ed = made.take().unwrap();
            cx.spawn(async move |cx| {
                ed.update(cx, |e, cx| {
                    let cell = e.cell().unwrap();
                    let rect_id = cell.items().iter().position(|n| n.key() == "fp_rect").unwrap() as u64;
                    e.selected = [rect_id].into();
                    e.open_outset(cx);
                    assert!(matches!(e.asked, Asked::Outset));
                    let rows = e.outset.as_mut().expect("outset dialog open");
                    rows[BY].value = "0.25".into();
                    rows[LAYER].value = "F.SilkS".into();
                    rows[GRID].value.clear();
                    rows[DELETE].value = "yes".into();
                    e.editing = None;
                    e.make_outset(cx);
                    assert!(e.outset.is_none(), "outset dialog closed: {:?}", e.message);
                    assert!(e.save(cx), "saved outset footprint");
                    let saved = std::fs::read_to_string(&path).unwrap();
                    assert!(!saved.contains("F.Fab"), "original deleted: {saved}");
                    assert!(saved.contains("F.SilkS"), "outset written on target layer: {saved}");
                    assert!(saved.contains("(start -1.25 -1.25)") && saved.contains("(end 1.25 1.25)"), "outset bounds: {saved}");
                    assert!(e.doc.undo(), "undo restores original and removes outset");
                    let undone = e.doc.text();
                    assert!(undone.contains("F.Fab") && !undone.contains("F.SilkS"));
                })
                .unwrap();
                ended.set(true);
                cx.update(crate::window_test::finish).unwrap();
            })
            .detach();
        });
        assert!(done.get());
    }
}
