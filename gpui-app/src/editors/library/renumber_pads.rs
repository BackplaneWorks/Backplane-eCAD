//! Renumber Pads in the footprint editor: pads get their numbers in the order in which they are clicked or
//! dragged over (`PAD_TOOL::EnumeratePads`). All of it is one change, made at the end.
use super::*;
use std::collections::VecDeque;

const PREFIX: usize = 0;
const FIRST: usize = 1;
const STEP: usize = 2;
/// How far apart, in millimetres, a drag looks for pads.
const APART: f64 = 0.1;

pub(super) fn rows() -> Vec<Field> {
    let row = |label: &str, kind, value: &str| Field { label: label.into(), path: vec![], index: 0, kind, value: value.into() };
    vec![row("Prefix", FieldKind::Text, ""), row("First number", FieldKind::Number, "1"), row("Step", FieldKind::Number, "1")]
}

/// Pads without copper and holes without plating have no number.
pub(super) fn has_number(pad: &Sexpr) -> bool {
    let copper = |l: &str| l.ends_with(".Cu");
    pad.key() == "pad" && pad.arg(1) != "np_thru_hole" && pad.get("layers").is_some_and(|l| l.items()[1..].iter().any(|n| copper(&n.text())))
}

/// One pad that can be numbered: what it was called before, and where it is.
struct Place {
    id: u64,
    own: String,
    items: Vec<Item>,
}

/// The numbering under way.
pub(super) struct Round {
    prefix: String,
    next: u64,
    step: u64,
    /// Numbers taken back from pads. They go out again first, in that order.
    spare: VecDeque<u64>,
    /// The pads that have a new number by now, by their place in the footprint.
    given: Vec<(u64, u64)>,
    pads: Vec<Place>,
    /// Where the button went down or the drag has come to, and whether it is a drag.
    from: Option<XY>,
    dragged: bool,
}

impl Round {
    fn new(rows: &[Field], cell: &Sexpr) -> Result<Self, String> {
        let count = |i: usize| rows[i].value.trim().parse::<u64>().ok().filter(|n| *n <= 999).ok_or(format!("{} must be a whole number from 0 to 999", rows[i].label));
        let pads: Vec<Place> = cell.items().iter().enumerate().filter(|(_, n)| has_number(n)).map(|(i, n)| {
            let id = i as u64;
            Place { id, own: n.arg(0), items: footprint_editor::pad_copper(n).into_iter().map(|shape| Item { id, layer: 0, color: 0, shape }).collect() }
        }).collect();
        if pads.is_empty() {
            return Err("There are no pads here that can have a number".into());
        }
        Ok(Self { prefix: rows[PREFIX].value.clone(), next: count(FIRST)?, step: count(STEP)?, spare: VecDeque::new(), given: vec![], pads, from: None, dragged: false })
    }
    fn called(&self, value: u64) -> String {
        format!("{}{value}", self.prefix)
    }
    /// The number that the next pad gets.
    pub(super) fn coming(&self) -> String {
        self.called(*self.spare.front().unwrap_or(&self.next))
    }
    pub(super) fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.given.iter().map(|g| g.0)
    }
    /// What rereading the file would lose.
    pub(super) fn work(&self) -> (String, Vec<(u64, u64)>) {
        (self.coming(), self.given.clone())
    }
    /// Numbers a pad. One that has its new number gets the old one back, but only by a click.
    /// This is the last number that was given out then.
    fn touch(&mut self, pad: usize, click: bool) -> Option<String> {
        let id = self.pads[pad].id;
        if let Some(i) = self.given.iter().position(|g| g.0 == id) {
            if !click {
                return None;
            }
            self.spare.push_back(self.given.remove(i).1);
            return Some(self.pads[pad].own.clone());
        }
        let value = self.spare.pop_front().unwrap_or_else(|| {
            let value = self.next;
            self.next += self.step;
            value
        });
        self.given.push((id, value));
        Some(self.called(value))
    }
    fn at(&self, p: XY) -> Vec<usize> {
        self.pads.iter().enumerate().filter(|(_, pad)| hit(&pad.items, p, 0.).is_some()).map(|(i, _)| i).collect()
    }
    fn click(&mut self, p: XY) -> Option<String> {
        self.at(p).into_iter().filter_map(|pad| self.touch(pad, true)).last()
    }
    /// Pads on the way from `a` to `b`, in that order. `KiCad` takes those of one jump of the pointer from its end.
    fn sweep(&mut self, a: XY, b: XY) -> Option<String> {
        let steps = ((b[0] - a[0]).hypot(b[1] - a[1]) / APART).ceil().clamp(1., 100_000.);
        let mut last = None;
        for i in 0..=steps as u32 {
            let t = f64::from(i) / steps;
            for pad in self.at([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]) {
                last = self.touch(pad, false).or(last);
            }
        }
        last
    }
    /// The footprint with the numbers given so far.
    pub(super) fn put(&self, cell: &mut Sexpr) {
        for &(id, value) in &self.given {
            if let Some(n) = node_mut(cell, id) {
                set_number(n, &self.called(value));
            }
        }
    }
    fn changes(&self) -> usize {
        self.given.iter().filter(|(id, value)| self.pads.iter().any(|p| p.id == *id && p.own != self.called(*value))).count()
    }
}

impl LibraryEditor {
    /// Asks how to number.
    pub fn renumber_pads(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.finish_numbers(cx);
        if self.doc.symbols {
            return Err("Open a footprint first".into());
        }
        if self.pad.is_some() {
            return Err("Finish the pad first".into());
        }
        if !self.cell().is_some_and(|c| c.items().iter().any(has_number)) {
            return Err("There are no pads here that can have a number".into());
        }
        self.tool = Tool::Select;
        self.ask_rows(outset::Asked::Renumber);
        self.sync(cx);
        Ok(())
    }
    pub(super) fn begin_numbers(&mut self, cx: &mut Context<Self>) {
        let (Some(rows), Some(cell)) = (self.outset.clone(), self.cell()) else { return };
        match Round::new(&rows, cell) {
            Ok(round) => {
                self.keep_rows(rows);
                self.message = None;
                self.selected.clear();
                self.tool = Tool::Number;
                self.round = Some(round);
            }
            Err(e) => self.message = Some(e),
        }
        self.sync(cx);
    }
    pub(super) fn numbers_down(&mut self, raw: XY, clicks: usize, cx: &mut Context<Self>) {
        if clicks > 1 {
            return self.finish_numbers(cx);
        }
        if let Some(r) = &mut self.round {
            (r.from, r.dragged) = (Some(raw), false);
        }
    }
    pub(super) fn numbers_move(&mut self, raw: XY, held: bool, cx: &mut Context<Self>) {
        let slack = 3. / self.view.px_per_mm();
        let Some(r) = &mut self.round else { return };
        let Some(from) = r.from.filter(|_| held) else {
            r.from = None;
            return;
        };
        if !r.dragged && (raw[0] - from[0]).hypot(raw[1] - from[1]) < slack {
            return;
        }
        (r.from, r.dragged) = (Some(raw), true);
        let last = r.sweep(from, raw);
        self.numbered(last, cx);
    }
    /// The button may come up further on than the last that was heard of the pointer.
    pub(super) fn numbers_up(&mut self, raw: XY, cx: &mut Context<Self>) {
        self.numbers_move(raw, true, cx);
        let Some(r) = &mut self.round else { return };
        if let Some(at) = r.from.take().filter(|_| !r.dragged) {
            let last = r.click(at);
            self.numbered(last, cx);
        }
    }
    fn numbered(&mut self, last: Option<String>, cx: &mut Context<Self>) {
        if let Some(last) = last {
            self.last_pad = last;
            self.refresh(cx);
        }
    }
    /// Makes the change and lays the tool down.
    pub(super) fn finish_numbers(&mut self, cx: &mut Context<Self>) {
        let Some(round) = self.round.take() else { return };
        self.tool = Tool::Select;
        let count = round.changes();
        if count == 0 {
            return self.refresh(cx);
        }
        let done = self.edit(cx, |cell| {
            round.put(cell);
            Ok(())
        });
        if done.is_some() {
            self.message = Some(format!("{count} pad{} renumbered", if count == 1 { "" } else { "s" }));
        }
    }
    /// All pads are as they were.
    pub(super) fn drop_numbers(&mut self, cx: &mut Context<Self>) {
        self.round = None;
        self.tool = Tool::Select;
        self.refresh(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;
    use core::prelude::v1::test;

    /// Five pads of 1 mm, 2 mm apart, and three that have no number.
    fn five() -> Sexpr {
        let pad = |i: usize, name: &str| format!("(pad \"{name}\" smd rect (at {} 0) (size 1 1) (layers \"F.Cu\" \"F.Mask\"))", i * 2);
        let pads: String = ["A", "B", "C", "D", "E"].iter().enumerate().map(|(i, n)| pad(i, n)).collect();
        parse(&format!("(footprint \"x\" {pads} (pad \"\" np_thru_hole circle (at 10 0) (size 1 1) (drill 1) (layers \"*.Cu\" \"*.Mask\")) (pad \"\" smd rect (at 12 0) (size 1 1) (layers \"F.Paste\")) (fp_text user \"t\" (at 0 0) (layer \"F.SilkS\")))")).unwrap()
    }
    fn round(prefix: &str, first: &str, step: &str) -> Result<Round, String> {
        let mut r = rows();
        for (i, v) in [prefix, first, step].iter().enumerate() {
            r[i].value = (*v).into();
        }
        Round::new(&r, &five())
    }
    fn names(r: &Round) -> Vec<String> {
        let mut cell = five();
        r.put(&mut cell);
        cell.all("pad").map(|p| p.arg(0)).collect()
    }

    #[test]
    fn numbers_taken_back_go_out_first() {
        let mut r = round("P", "7", "2").unwrap();
        assert_eq!(r.click([0., 0.]).unwrap(), "P7");
        assert_eq!(r.click([2., 0.4]).unwrap(), "P9");
        assert_eq!(r.click([4., 0.]).unwrap(), "P11");
        assert_eq!((r.coming(), r.changes()), ("P13".into(), 3));
        // Clicked again they have their own names back.
        assert_eq!((r.click([2., 0.]).unwrap(), r.click([0., 0.]).unwrap()), ("B".into(), "A".into()));
        assert_eq!(r.coming(), "P9");
        // A drag over one that has its number changes nothing.
        assert_eq!(r.sweep([3.8, 0.], [4.2, 0.]), None);
        assert_eq!((r.click([6., 0.]).unwrap(), r.click([8., 0.]).unwrap()), ("P9".into(), "P7".into()));
        assert_eq!(names(&r), ["A", "B", "P11", "P9", "P7", "", ""]);
        assert_eq!(r.coming(), "P13");
    }
    #[test]
    fn a_drag_numbers_along_its_way() {
        let mut r = round("", "1", "1").unwrap();
        assert_eq!(r.sweep([14., 0.], [-1., 0.]).unwrap(), "5");
        assert_eq!(names(&r), ["5", "4", "3", "2", "1", "", ""]);
        // Beside the pads there is nothing.
        let mut r = round("", "1", "1").unwrap();
        assert_eq!((r.sweep([-1., 0.7], [9., 0.7]), r.click([1., 0.]), r.changes()), (None, None, 0));
    }
    #[test]
    fn the_same_names_are_no_change() {
        let mut r = Round::new(&rows(), &parse("(footprint \"x\" (pad \"1\" thru_hole circle (at 0 0) (size 1 1) (drill 0.5) (layers \"*.Cu\")))").unwrap()).unwrap();
        r.click([0., 0.]);
        assert_eq!((r.given.len(), r.changes()), (1, 0));
        assert!(Round::new(&rows(), &parse("(footprint \"x\" (pad \"\" smd rect (at 0 0) (size 1 1) (layers \"F.Paste\")))").unwrap()).is_err());
        for (first, step) in [("-1", "1"), ("1000", "1"), ("1.5", "1"), ("", "1"), ("1", "x")] {
            assert!(round("", first, step).is_err(), "{first} {step}");
        }
        // A step of none gives all of them the same number, as in KiCad.
        let mut r = round("G", "0", "0").unwrap();
        r.sweep([0., 0.], [2., 0.]);
        assert_eq!(names(&r)[..3], ["G0", "G0", "C"]);
    }
}
