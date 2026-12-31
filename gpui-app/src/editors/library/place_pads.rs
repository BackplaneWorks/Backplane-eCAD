//! Placing pads in the footprint editor (`PAD_TOOL::PlacePad`): the pad hangs on the pointer, each click puts
//! it down as one change, and the next one follows with the next number.
use super::*;
use crate::editors::tools::Mirror;
use std::{cell::RefCell, cmp::Ordering, collections::HashMap};

/// What pads are told apart by when one is copied (`PAD_MASTER_PROVIDER::TYPE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PadType {
    Through,
    Surface,
    Unplated,
    Paste,
    Mask,
    Connector,
    NoPart,
}

/// What the tool can be asked for. `None` takes the selected pad, or the type placed last.
pub const ASKED: [(Option<PadType>, &str); 5] = [
    (None, "Like the last pad"),
    (Some(PadType::Through), "Through-hole"),
    (Some(PadType::Surface), "Surface mount"),
    (Some(PadType::Unplated), "Unplated hole"),
    (Some(PadType::Paste), "Paste opening"),
];

/// The type placed last, and the last pad of each type by its UUID.
type Latest = (Option<PadType>, HashMap<PadType, String>);
thread_local! {
    /// Outlives the footprint, as in KiCad: the first pad of the next one is of the same type.
    static LATEST: RefCell<Latest> = RefCell::default();
}

fn type_of(pad: &Sexpr) -> Option<PadType> {
    let layers: Vec<String> = pad.get("layers").map(|l| l.items()[1..].iter().map(Sexpr::text).collect()).unwrap_or_default();
    let on = |end: &str| layers.iter().any(|l| l.ends_with(end));
    Some(match pad.arg(1).as_str() {
        "thru_hole" => PadType::Through,
        "np_thru_hole" => PadType::Unplated,
        "connect" => PadType::Connector,
        "non_component" => PadType::NoPart,
        "smd" if on(".Cu") => PadType::Surface,
        "smd" if on(".Paste") => PadType::Paste,
        "smd" if on(".Mask") => PadType::Mask,
        _ => return None,
    })
}

/// Remembers a new pad as the one that the next of its type is like.
pub(super) fn remember(pad: &Sexpr) {
    if let Some(kind) = type_of(pad).filter(|_| pad.key() == "pad") {
        LATEST.with_borrow_mut(|(last, pads)| {
            *last = Some(kind);
            pads.insert(kind, pad.get("uuid").map(|u| u.arg(0)).unwrap_or_default());
        });
    }
}

/// KiCad's order of names with numbers in them (`StrNumCmp`): `A2` before `A10`.
fn by_number(a: &str, b: &str) -> Ordering {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (mut i, mut j) = (0, 0);
    let digits = |s: &[char]| s.iter().take_while(|c| c.is_ascii_digit()).count();
    while i < a.len() && j < b.len() {
        let (n, m) = (digits(&a[i..]), digits(&b[j..]));
        let order = if n > 0 && m > 0 {
            let value = |s: &[char]| s.iter().collect::<String>().trim_start_matches('0').to_string();
            let (x, y) = (value(&a[i..i + n]), value(&b[j..j + m]));
            (i, j) = (i + n, j + m);
            x.len().cmp(&y.len()).then(x.cmp(&y))
        } else {
            (i, j) = (i + 1, j + 1);
            a[i - 1].cmp(&b[j - 1])
        };
        if order.is_ne() {
            return order;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

/// KiCad's own pad of that type, for a footprint that has none.
fn plain(kind: PadType) -> Sexpr {
    let (word, shape, size, layers): (_, _, _, &[&str]) = match kind {
        PadType::Through => ("thru_hole", "oval", [2.54, 1.27], &["*.Cu", "*.Mask"]),
        PadType::Surface => ("smd", "roundrect", [2., 1.], &["F.Cu", "F.Mask", "F.Paste"]),
        PadType::Unplated => ("np_thru_hole", "circle", [1., 1.], &["*.Cu", "*.Mask"]),
        PadType::Paste => ("smd", "roundrect", [1., 1.], &["F.Paste"]),
        PadType::Mask => ("smd", "roundrect", [1., 1.], &["F.Mask"]),
        PadType::Connector => ("connect", "rect", [2.54, 1.27], &["F.Cu", "F.Mask"]),
        PadType::NoPart => ("non_component", "roundrect", [2., 1.], &["F.Cu"]),
    };
    let mut pad = vec![quote(""), atom(word), atom(shape), list("at", [num(0.), num(0.)]), list("size", size.map(num))];
    pad.extend(match kind {
        PadType::Through => Some(list("drill", [num(0.8)])),
        PadType::Unplated => Some(list("drill", [num(1.)])),
        _ => None,
    });
    pad.push(list("layers", layers.iter().map(|l| quote(l))));
    if shape == "roundrect" {
        // A quarter of the narrow side, at most 0.25 mm.
        pad.push(list("roundrect_rratio", [num(0.25_f64.min(size[1] * 0.25) / size[1])]));
    }
    if shape == "circle" {
        // Round pads have their spokes at 45° unless told otherwise.
        pad.push(list("thermal_bridge_angle", [num(90.)]));
    }
    list("pad", pad)
}

/// The pad that the new one is like (`PAD_MASTER_PROVIDER::GetMasterPad`).
fn model(cell: &Sexpr, asked: Option<PadType>, picked: Option<&Sexpr>, (last, latest): &Latest) -> Sexpr {
    let mut pads: Vec<&Sexpr> = cell.all("pad").collect();
    // From the highest number down, so that it is not pin 1.
    pads.sort_by(|a, b| by_number(&b.arg(0), &a.arg(0)));
    let kind = asked.unwrap_or_else(|| {
        picked.and_then(type_of).or(*last).or_else(|| pads.iter().find_map(|p| type_of(p))).unwrap_or(PadType::Through)
    });
    if let Some(p) = picked.filter(|p| asked.is_none() && type_of(p) == Some(kind)) {
        return p.clone();
    }
    let same = |p: &&&Sexpr| type_of(p) == Some(kind);
    let placed = latest.get(&kind).filter(|u| !u.is_empty());
    let placed = placed.and_then(|u| pads.iter().filter(same).find(|p| p.get("uuid").is_some_and(|n| n.arg(0) == *u)));
    placed.or_else(|| pads.iter().find(same)).map_or_else(|| plain(kind), |p| (*p).clone())
}

/// A pad at the origin with the settings of `like`, and no number yet (`PAD::ImportSettingsFrom`).
fn settings(like: &Sexpr) -> Sexpr {
    const OWN: [&str; 11] = ["uuid", "tstamp", "net", "pinfunction", "pintype", "die_length", "die_delay", "sim_electrical_type", "locked", "zone_layer_connections", "zone_layer_connection"];
    let mut pad = like.clone();
    let turn = pad.get("at").and_then(|a| a.num(2)).filter(|t| *t != 0.);
    pad.items_mut().retain(|n| !OWN.contains(&n.key()) && !matches!(n, Sexpr::Atom(a) if a == "locked"));
    pad.items_mut()[1] = quote("");
    pad.set(list("at", [0., 0.].into_iter().chain(turn).map(num)));
    if pad.arg(2) == "circle" && let Some(x) = pad.get("size").and_then(|s| s.num(0)) {
        pad.set(list("size", [num(x), num(x)]));
    }
    if matches!(pad.arg(1).as_str(), "smd" | "connect" | "non_component") {
        // These have no hole. The place of the shape is kept with it all the same.
        pad.items_mut().retain(|n| !matches!(n.key(), "backdrill" | "tertiary_drill" | "front_post_machining" | "back_post_machining"));
        if let Some(offset) = pad.get("drill").map(|d| d.get("offset").cloned()) {
            pad.items_mut().retain(|n| n.key() != "drill");
            if let Some(offset) = offset {
                pad.set(list("drill", [offset]));
            }
        }
    }
    pad
}

/// The next pad of `cell`, at the origin, and what its number is if it can have one.
fn next_pad(cell: &Sexpr, asked: Option<PadType>, picked: Option<&Sexpr>, last: &str) -> (Sexpr, Option<String>) {
    let mut pad = settings(&LATEST.with_borrow(|latest| model(cell, asked, picked, latest)));
    let number = renumber_pads::has_number(&pad).then(|| duplicate_pads::next_pad_number(cell, last));
    pad.items_mut()[1] = quote(number.as_deref().unwrap_or(""));
    (pad, number)
}

fn at(pad: &Sexpr, [x, y]: XY) -> Sexpr {
    let mut pad = pad.clone();
    transform(&mut pad, &|_| [x, y], 0.);
    pad
}

/// A new pad there, like the last one.
pub fn made(cell: &Sexpr, to: XY) -> Sexpr {
    let mut pad = at(&next_pad(cell, None, None, "1").0, to);
    pad.set(list("uuid", [uuid()]));
    pad
}

/// The pad on the other side of the board, turned over top to bottom (`PAD::Flip`).
fn flipped(pad: &Sexpr) -> Result<Sexpr, String> {
    let mut pad = pad.clone();
    mirror(&mut pad, [0.; 2], true);
    let swap = |name: &str, a: &str, b: &str| match (name.strip_prefix(a), name.strip_prefix(b)) {
        (Some(rest), _) => Some(format!("{b}{rest}")),
        (_, Some(rest)) => Some(format!("{a}{rest}")),
        _ => None,
    };
    let layers = |n: &mut Sexpr| {
        for l in n.items_mut().iter_mut().skip(1) {
            if let Some(new) = swap(&l.text(), "F.", "B.") {
                *l = quote(&new);
            }
        }
    };
    let mirror_stack_layer = |layer: &mut Sexpr| {
        if let Some(name) = layer.items().get(1).map(Sexpr::text)
            && let Some(new) = swap(&name, "F.", "B.")
        {
            layer.items_mut()[1] = quote(&new);
        }
        for child in layer.items_mut().iter_mut().skip(2) {
            match child.key() {
                "offset" | "rect_delta" => {
                    if let Some(v) = child.num(1).filter(|v| *v != 0.) {
                        child.items_mut()[2] = num(-v);
                    }
                }
                "chamfer" => {
                    for corner in child.items_mut().iter_mut().skip(1) {
                        if let Some(new) = swap(&corner.text(), "top_", "bottom_") {
                            *corner = atom(&new);
                        }
                    }
                }
                "primitives" => {
                    mirror(child, [0.; 2], true);
                    child
                        .items_mut()
                        .iter_mut()
                        .filter(|g| g.key() == "gr_ellipse" || g.key() == "gr_ellipse_arc")
                        .for_each(|g| crate::engine::ellipses::mirror(g, Mirror::Vertical));
                }
                _ => {}
            }
        }
    };
    for n in pad.items_mut().iter_mut().filter(|n| !n.items().is_empty()) {
        match n.key() {
            "layers" => layers(n),
            "backdrill" | "tertiary_drill" => n.get_mut("layers").into_iter().for_each(layers),
            "rect_delta" => {
                if let Some(v) = n.num(1).filter(|v| *v != 0.) {
                    n.items_mut()[2] = num(-v);
                }
            }
            "primitives" => n.items_mut().iter_mut().filter(|g| g.key() == "gr_ellipse" || g.key() == "gr_ellipse_arc").for_each(|g| crate::engine::ellipses::mirror(g, Mirror::Vertical)),
            "padstack" => {
                for l in n.items_mut().iter_mut().skip(1).filter(|c| c.key() == "layer") {
                    mirror_stack_layer(l);
                }
            }
            "front_post_machining" => n.items_mut()[0] = atom("back_post_machining"),
            "back_post_machining" => n.items_mut()[0] = atom("front_post_machining"),
            "tenting" | "covering" | "plugging" => {
                for side in n.items_mut().iter_mut().skip(1) {
                    let named = if side.items().is_empty() { side.text() } else { side.key().to_string() };
                    let Some(new) = swap(&named, "front", "back") else { continue };
                    if side.items().is_empty() {
                        *side = atom(&new);
                    } else {
                        side.items_mut()[0] = atom(&new);
                    }
                }
            }
            _ => {}
        }
    }
    if pad.get("padstack").is_some() {
        crate::engine::padstack::turn_over(&mut pad);
    }
    Ok(pad)
}

/// The pad on the pointer.
pub(super) struct Hand {
    asked: Option<PadType>,
    /// The pad that was selected, which all of these are like.
    picked: Option<Sexpr>,
    /// At the origin, without a UUID.
    pad: Sexpr,
    to: XY,
    /// Where the one before went, so that a double click does not put two there.
    put: Option<XY>,
}

impl Hand {
    /// After an undo the pad before may be gone, and this one can go where it was.
    pub(super) fn anywhere(self) -> Self {
        Self { put: None, ..self }
    }
    pub(super) fn called(&self) -> &'static str {
        ASKED.iter().find(|a| a.0 == self.asked).map_or("", |a| a.1)
    }
    pub(super) fn number(&self) -> String {
        self.pad.arg(0)
    }
    /// It as a footprint of its own, to be drawn.
    pub(super) fn shown(&self) -> Sexpr {
        list("footprint", [quote(""), at(&self.pad, self.to)])
    }
}

impl LibraryEditor {
    /// Takes a new pad in the hand.
    pub fn place_pads(&mut self, asked: Option<PadType>, cx: &mut Context<Self>) -> Result<(), String> {
        self.finish_numbers(cx);
        if self.doc.symbols {
            return Err("Open a footprint first".into());
        }
        let cell = self.cell().ok_or("No footprint is open")?;
        let picked = self.selected.iter().filter_map(|id| node(cell, *id)).find(|n| n.key() == "pad").cloned();
        self.cancel();
        self.selected.clear();
        self.message = None;
        self.tool = Tool::Pin;
        let to = self.view.snap(self.view.cursor.unwrap_or_default());
        self.next_in_hand(Hand { asked, picked, pad: Sexpr::List(vec![]), to, put: None });
        self.sync(cx);
        Ok(())
    }
    fn next_in_hand(&mut self, mut hand: Hand) {
        let Some((pad, number)) = self.cell().map(|c| next_pad(c, hand.asked, hand.picked.as_ref(), &self.last_pad)) else { return };
        if let Some(number) = number {
            self.last_pad = number;
        }
        hand.pad = pad;
        self.hand = Some(hand);
    }
    /// The pad follows the pointer: to the middle of a pad or a corner within reach, or else on the grid. As
    /// in KiCad, Shift leaves the items out of it and Ctrl the grid.
    pub(super) fn hand_move(&mut self, raw: XY, held: gpui::Modifiers) {
        if self.hand.is_none() {
            return;
        }
        let far = |p: &XY| (p[0] - raw[0]).hypot(p[1] - raw[1]);
        let near = self.cell().filter(|_| !held.shift).and_then(|c| grips::marks(c).into_iter().min_by(|a, b| far(a).total_cmp(&far(b))));
        let to = near.filter(|p| far(p) <= self.reach()).unwrap_or_else(|| if held.secondary() { raw } else { self.view.snap(raw) });
        if let Some(hand) = &mut self.hand {
            hand.to = to;
        }
    }
    /// Puts the pad down and takes the next one.
    pub(super) fn put_pad(&mut self, again: bool, cx: &mut Context<Self>) {
        let Some(mut hand) = self.hand.take() else { return };
        let same = |p: XY| (p[0] - hand.to[0]).hypot(p[1] - hand.to[1]) < 1e-4;
        if !(again && hand.put.is_some_and(same)) {
            let mut pad = at(&hand.pad, hand.to);
            pad.set(list("uuid", [uuid()]));
            let new = pad.clone();
            let kind = &*self.kind;
            let done = self.doc.edit(kind, self.current, |cell| {
                footprint_editor::insert(cell, vec![new]);
                Ok(())
            });
            if self.attempt(cx, done).is_some() {
                remember(&pad);
                hand.put = Some(hand.to);
                self.next_in_hand(hand);
                return self.sync(cx);
            }
        }
        self.hand = Some(hand);
        self.sync(cx);
    }
    pub(super) fn turn_hand(&mut self, degrees: f64, cx: &mut Context<Self>) {
        if let Some(hand) = &mut self.hand {
            transform(&mut hand.pad, &|p| p, degrees);
            self.sync(cx);
        }
    }
    pub(super) fn flip_hand(&mut self, cx: &mut Context<Self>) {
        if let Some(hand) = &mut self.hand {
            match flipped(&hand.pad) {
                Ok(pad) => (hand.pad, self.message) = (pad, None),
                Err(e) => self.message = Some(e),
            }
            self.sync(cx);
        }
    }
    /// Pads that were pasted or duplicated are the latest too.
    pub(super) fn remember_pads(&self) {
        let Some(cell) = self.cell() else { return };
        self.selected.iter().filter_map(|id| node(cell, *id)).for_each(remember);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    const FP: &str = r#"(footprint "T" (layer "F.Cu")
        (pad "1" thru_hole rect (at 0 0) (size 2 2) (drill 1) (layers "*.Cu" "*.Mask") (uuid "a"))
        (pad "10" thru_hole oval (at 3 0 90) (size 2 1) (drill 0.9) (layers "*.Cu" "*.Mask") (net 1 "X") (pintype "input") (uuid "b"))
        (pad "9" smd rect locked (at 5 0) (size 1 2) (layers "F.Cu" "F.Mask") (die_length 3) (uuid "c")))"#;

    fn cell() -> Sexpr {
        sexpr::parse(FP).unwrap()
    }
    fn next(c: &Sexpr, asked: Option<PadType>, picked: Option<&Sexpr>) -> String {
        next_pad(c, asked, picked, "1").0.compact()
    }

    #[test]
    fn the_new_pad_is_like_the_highest_of_its_type_until_one_was_placed() {
        let c = cell();
        assert_eq!(next(&c, None, None), r#"(pad "2" thru_hole oval (at 0 0 90) (size 2 1) (drill 0.9) (layers "*.Cu" "*.Mask"))"#);
        assert_eq!(next(&c, Some(PadType::Surface), None), r#"(pad "2" smd rect (at 0 0) (size 1 2) (layers "F.Cu" "F.Mask"))"#);
        remember(c.all("pad").next().unwrap());
        assert!(next(&c, None, None).starts_with(r#"(pad "2" thru_hole rect "#));
        // Asked for by type, what is selected does not count.
        let picked = c.all("pad").last();
        assert!(next(&c, None, picked).starts_with(r#"(pad "2" smd rect "#));
        assert!(next(&c, Some(PadType::Through), picked).starts_with(r#"(pad "2" thru_hole rect "#));
    }

    #[test]
    fn the_type_placed_last_carries_over_to_an_empty_footprint() {
        let empty = sexpr::parse(r#"(footprint "E" (layer "F.Cu"))"#).unwrap();
        assert_eq!(next(&empty, None, None), r#"(pad "1" thru_hole oval (at 0 0) (size 2.54 1.27) (drill 0.8) (layers "*.Cu" "*.Mask"))"#);
        remember(cell().all("pad").last().unwrap());
        assert_eq!(next(&empty, None, None), r#"(pad "1" smd roundrect (at 0 0) (size 2 1) (layers "F.Cu" "F.Mask" "F.Paste") (roundrect_rratio 0.25))"#);
    }

    #[test]
    fn holes_and_openings_have_no_number() {
        for kind in [PadType::Unplated, PadType::Paste] {
            let (pad, number) = next_pad(&cell(), Some(kind), None, "1");
            assert_eq!((pad.arg(0), number, type_of(&pad)), (String::new(), None, Some(kind)));
        }
    }

    #[test]
    fn what_a_pad_cannot_have_does_not_come_along() {
        let like = |t: &str| settings(&sexpr::parse(t).unwrap()).compact();
        assert_eq!(like(r#"(pad "1" thru_hole circle (at 1 2) (size 2 1) (drill 1) (layers "*.Cu"))"#), r#"(pad "" thru_hole circle (at 0 0) (size 2 2) (drill 1) (layers "*.Cu"))"#);
        let holes = |kind: &str| like(&format!(r#"(pad "1" {kind} rect (at 1 2) (size 2 1) (drill 1 (offset 0.5 0)) (backdrill (size 1)) (tertiary_drill (size 1)) (front_post_machining counterbore) (back_post_machining countersink) (layers "F.Cu"))"#));
        assert_eq!(holes("smd"), r#"(pad "" smd rect (at 0 0) (size 2 1) (layers "F.Cu") (drill (offset 0.5 0)))"#);
        assert!(holes("thru_hole").contains("counterbore"));
    }

    #[test]
    fn names_with_numbers_in_order() {
        let mut v = ["B1", "A10", "A2", "", "A02x", "10", "9"];
        v.sort_by(|a, b| by_number(a, b));
        assert_eq!(v, ["", "9", "10", "A2", "A02x", "A10", "B1"]);
    }

    #[test]
    fn a_flipped_pad_is_on_the_other_side_and_back_again() {
        let text = r#"(pad "1" smd roundrect (at 0 0 30) (size 2 1) (drill (offset 0.5 0.2)) (layers "F.Cu" "F.Mask" "F.Paste") (roundrect_rratio 0) (chamfer_ratio 0.2) (chamfer top_left) (tenting (front yes) (back no)))"#;
        let pad = sexpr::parse(text).unwrap();
        let over = flipped(&pad).unwrap();
        assert_eq!(over.compact(), r#"(pad "1" smd roundrect (at 0 0 330) (size 2 1) (drill (offset 0.5 -0.2)) (layers "B.Cu" "B.Mask" "B.Paste") (roundrect_rratio 0) (chamfer_ratio 0.2) (chamfer bottom_left) (tenting (back yes) (front no)))"#);
        assert_eq!(flipped(&over).unwrap().compact(), text);

        // Pad with per-layer padstack shapes (front_inner_back and custom) flips front <-> back
        // while mirroring per-layer offsets/chamfers and round-trips on a second flip.
        let stacked = sexpr::parse(
            r#"(pad "1" thru_hole rect (at 0 0 30) (size 2 1) (drill 0.8 (offset 0.5 0.2)) (layers "*.Cu" "*.Mask") (padstack (mode front_inner_back) (layer "Inner" (shape circle) (size 1.6 1.6)) (layer "B.Cu" (shape roundrect) (size 3 1.5) (offset 0.1 0.3) (roundrect_rratio 0.25) (chamfer_ratio 0.2) (chamfer top_left))))"#,
        )
        .unwrap();
        let stacked_over = flipped(&stacked).unwrap();
        assert_eq!(stacked_over.arg(2), "roundrect", "back layer shape must become front");
        assert_eq!(stacked_over.xy("size"), Some([3.0, 1.5]));
        assert_eq!(stacked_over.at(&["drill", "offset"]).and_then(|o| Some([o.num(0)?, o.num(1)?])), Some([0.1, -0.3]));
        assert_eq!(stacked_over.get("chamfer").map(|c| c.arg(0)).as_deref(), Some("bottom_left"));
        let back_layer = stacked_over
            .get("padstack")
            .unwrap()
            .all("layer")
            .find(|l| l.arg(0) == "B.Cu")
            .expect("old front must move to B.Cu");
        assert_eq!(back_layer.get("shape").map(|s| s.arg(0)).as_deref(), Some("rect"));
        assert_eq!(back_layer.xy("size"), Some([2.0, 1.0]));
        assert_eq!(back_layer.xy("offset"), Some([0.5, -0.2]));
        let back_again = flipped(&stacked_over).unwrap();
        assert_eq!(back_again.arg(2), "rect");
        assert_eq!(back_again.xy("size"), Some([2.0, 1.0]));
        assert_eq!(back_again.at(&["drill", "offset"]).and_then(|o| Some([o.num(0)?, o.num(1)?])), Some([0.5, 0.2]));
        let restored_back = back_again
            .get("padstack")
            .unwrap()
            .all("layer")
            .find(|l| l.arg(0) == "B.Cu")
            .unwrap();
        assert_eq!(restored_back.get("shape").map(|s| s.arg(0)).as_deref(), Some("roundrect"));
        assert_eq!(restored_back.xy("offset"), Some([0.1, 0.3]));
        assert_eq!(restored_back.get("chamfer").map(|c| c.arg(0)).as_deref(), Some("top_left"));
    }
}
