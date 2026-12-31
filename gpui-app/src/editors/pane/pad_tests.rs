use super::super::tests::{blank, set};
use super::{CUT, DRILLED, END, END_ANGLE, END_SIZE, LAYER, STACK, WIDE, HULL, SPOKES, ACROSS, ANGLE, BORE, BORED, COPPER, CORNERS, DROPS, Edit, FIGURES, Form, HOLE, Kind, LIKE, LOCAL, Look, NET, NUMBER, PAD, Pads, Push, RADIUS, SHAPE, SIZE, TYPE, WHO, WHOM};
use crate::engine::pads;

fn look(number: &str, net: &str) -> Look {
    Look {
        number: number.into(), net: net.into(), kind: pads::SMD, shape: pads::ROUNDED, at: [1., 2.], angle: 0., size: [1., 2.], offset: [0.; 2],
        delta: [0.; 2], radius: 0.25, chamfer: 0.2, corners: [false; 4], drawn: false, slot: false, hole: [0.; 2], die: 0., delay: 0., property: 0, simulated: 0,
        copper: "F.Cu".into(), others: pads::OTHERS.map(|l| l == "F.Mask" || l == "F.Paste"), clearance: None, mask: None, paste: None,
        paste_share: None, join: None, gap: None, spoke: None, spoke_angle: 90., hull: false, drops: Default::default(),
        stack: 0, layers: vec![], machining: Default::default(),
    }
}
fn form() -> Form {
    let mut f = blank(Kind::Pad);
    f.pads = Pads {
        id: 5, part: "U1".into(), back: false, looks: vec![look("1", "A"), look("2", "B")], nets: vec!["A".into(), "B".into()],
        copper: vec!["F.Cu".into(), "B.Cu".into()], now: None, shown: [1, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    };
    f.lay_out(&[]);
    f.settle();
    f
}
fn turn(f: &mut Form, name: &str, to: &str) {
    set(f, name, to);
    f.settle();
}
fn made(f: &Form) -> (usize, Look, Option<Push>) {
    match f.edit().unwrap().0 {
        Edit::Pad { id: 5, pad, to, push } => (pad, *to, push),
        _ => panic!(),
    }
}

#[test]
fn a_pad_is_changed_only_when_something_is() {
    let mut f = form();
    assert_eq!(f.edit().unwrap_err(), "Nothing is changed yet");
    assert_eq!(f.typed(NUMBER).unwrap(), "2");
    set(&mut f, SIZE[0], "40 mil");
    set(&mut f, LOCAL[3], "-10 %");
    set(&mut f, NET, "no net");
    set(&mut f, DROPS, "yes");
    let (pad, to, push) = made(&f);
    let mut want = Look { size: [1.016, 2.], paste_share: Some(-0.1), net: String::new(), ..look("2", "") };
    want.drops.on = true;
    assert_eq!((pad, to, push), (1, want, None));
    assert_eq!(f.edit().unwrap().1, "Changes pad 2 of U1");
    set(&mut f, FIGURES[0], "140");
    assert!(f.edit().is_err());
}

#[test]
fn a_pad_can_go_on_a_net_that_is_not_there_yet() {
    let mut f = form();
    let i = f.fields.iter().position(|x| x.name == NET).unwrap();
    let mut typed = |f: &mut Form, text: &str| {
        (f.active, f.open) = (i, None);
        f.key(text, false, Some(text));
        f.found().len()
    };
    // One that is there is not made again. Part of its name finds it first.
    assert_eq!(typed(&mut f, "A"), 1);
    f.pads.nets.push("AB{slash}C".into());
    f.lay_out(&[]);
    assert_eq!(typed(&mut f, "AB/C"), 1);
    assert_eq!(typed(&mut f, "AB"), 2);
    f.key("enter", false, None);
    assert_eq!(f.chosen(NET), Some("AB{slash}C"));
    assert_eq!(typed(&mut f, " /RF/IN "), 1);
    f.key("enter", false, None);
    f.settle();
    assert_eq!(made(&f).1.net, "/RF/IN");
    // It stays when the rows are made again.
    turn(&mut f, SHAPE, "circle");
    assert_eq!(made(&f).1.net, "/RF/IN");
    // Other lists offer nothing new.
    f.active = f.fields.iter().position(|x| x.name == TYPE).unwrap();
    f.open = None;
    f.key("zz", false, Some("zz"));
    assert!(f.found().is_empty());
}

#[test]
fn the_rows_follow_the_type_and_shape() {
    let mut f = form();
    set(&mut f, LOCAL[0], "0.3");
    turn(&mut f, SHAPE, "circle");
    assert!(f.typed(ACROSS).is_ok() && f.typed(SIZE[0]).is_err() && f.typed(RADIUS).is_err());
    set(&mut f, ACROSS, "1.5");
    turn(&mut f, TYPE, pads::KINDS[pads::THROUGH].1);
    // What was typed before is still there.
    assert_eq!((f.typed(ACROSS).unwrap(), f.typed(LOCAL[0]).unwrap(), f.typed(BORED).unwrap()), ("1.5 mm", "0.3 mm", "0.8 mm"));
    turn(&mut f, BORE, "slot");
    set(&mut f, HOLE[1], "1.2");
    set(&mut f, COPPER, pads::USED);
    let (_, to, _) = made(&f);
    assert_eq!((to.size[0], to.hole, to.slot, to.copper.as_str(), to.clearance, to.spoke_angle), (1.5, [0.8, 1.2], true, pads::USED, Some(0.3), 45.));
    turn(&mut f, SHAPE, "chamfered rectangle");
    assert!(CORNERS.iter().all(|c| f.is(c)));
    turn(&mut f, TYPE, pads::KINDS[pads::HOLE].1);
    assert!(f.typed(NUMBER).is_err() && f.index_of(NET).is_none());
    let (_, to, _) = made(&f);
    assert_eq!((to.number.as_str(), to.net.as_str(), to.size[0]), ("", "", 1.5));
}

#[test]
fn a_pad_can_get_a_custom_shape() {
    let mut f = form();
    assert!(!f.fields.iter().any(|x| x.name == HULL));
    turn(&mut f, SHAPE, pads::SHAPES[pads::CUSTOM]);
    // A round base has a diameter and its own spokes.
    assert!(f.typed(ACROSS).is_ok() && f.typed(SIZE[1]).is_err() && f.typed(SPOKES).unwrap() == "45");
    set(&mut f, ACROSS, "1.5");
    set(&mut f, HULL, "yes");
    turn(&mut f, SHAPE, pads::SHAPES[pads::CUSTOM_RECT]);
    assert_eq!((f.typed(SIZE[0]).unwrap(), f.typed(SIZE[1]).unwrap(), f.typed(SPOKES).unwrap(), f.is(HULL)), ("1.5 mm", "1.5 mm", "90", true));
    let (_, to, _) = made(&f);
    assert_eq!((to.shape, to.size, to.hull), (pads::CUSTOM_RECT, [1.5; 2], true));
    turn(&mut f, SHAPE, "oval");
    assert!(!f.fields.iter().any(|x| x.name == HULL));
}

#[test]
fn a_row_that_cannot_be_read_keeps_the_rows() {
    let mut f = form();
    set(&mut f, SIZE[0], "wide");
    turn(&mut f, SHAPE, "circle");
    assert!(!f.error.is_empty() && f.typed(SIZE[0]).unwrap() == "wide" && f.index_of(SHAPE) == Some(pads::ROUNDED));
}

#[test]
fn another_pad_shows_its_own_and_others_can_follow() {
    let mut f = form();
    set(&mut f, ANGLE, "45");
    set(&mut f, WHO, WHOM[2]);
    set(&mut f, LIKE[1], "no");
    turn(&mut f, PAD, "1 · A");
    // The angle was for the other one; whom it is for stays.
    assert_eq!((f.typed(NUMBER).unwrap(), f.typed(ANGLE).unwrap()), ("1", "0"));
    let (pad, _, push) = made(&f);
    assert_eq!((pad, push), (0, Some(Push { everywhere: true, shape: true, size: false, angle: true, layers: true, kind: true })));
}

#[test]
fn each_layer_of_a_stack_has_its_own_copper() {
    let mut f = form();
    turn(&mut f, TYPE, pads::KINDS[pads::THROUGH].1);
    set(&mut f, SIZE[0], "2");
    turn(&mut f, STACK, pads::MODES[1]);
    turn(&mut f, LAYER, "all inner layers");
    assert_eq!(f.typed(SIZE[0]).unwrap(), "2 mm");
    turn(&mut f, SHAPE, "circle");
    set(&mut f, ACROSS, "1.2");
    turn(&mut f, LAYER, "F.Cu");
    assert_eq!((f.index_of(SHAPE), f.typed(SIZE[0]).unwrap()), (Some(pads::ROUNDED), "2 mm"));
    set(&mut f, SIZE[0], "3");
    turn(&mut f, LAYER, "all inner layers");
    let (_, to, _) = made(&f);
    assert_eq!((to.size, to.shape, to.stack), ([3., 2.], pads::ROUNDED, 1));
    let of = |i: usize| (to.layers[i].0.as_str(), to.layers[i].1.shape, to.layers[i].1.size);
    assert_eq!([of(0), of(1)], [("Inner", pads::CIRCLE, [1.2, 2.]), ("B.Cu", pads::ROUNDED, [2., 2.])]);
    // A pad without a hole has no stack.
    turn(&mut f, TYPE, pads::KINDS[pads::EDGE].1);
    assert!(f.index_of(STACK).is_none() && f.index_of(LAYER).is_none());
    assert_eq!(made(&f).1.stack, 0);
}

#[test]
fn a_hole_is_drilled_back_and_widened() {
    let mut f = form();
    turn(&mut f, TYPE, pads::KINDS[pads::THROUGH].1);
    turn(&mut f, DRILLED[1], "yes");
    turn(&mut f, END[0], "countersink");
    assert_eq!((f.typed(WIDE[1]).unwrap(), f.typed(END_ANGLE[0]).unwrap(), f.typed(END_SIZE[0]).unwrap()), ("0.88 mm", "82", "1.6 mm"));
    set(&mut f, CUT[1], "F.Cu");
    let (_, to, _) = made(&f);
    assert_eq!(to.machining.drills, [None, Some((0.88, "F.Cu".into()))]);
    set(&mut f, WIDE[1], "0.5");
    assert!(f.edit().is_err());
    turn(&mut f, DRILLED[1], "no");
    turn(&mut f, END[0], "as drilled");
    assert_eq!(made(&f).1.machining, Default::default());
}

#[test]
fn pad_properties_follow_mm_mil_and_in() {
    use crate::engine::LengthUnit;
    for unit in [LengthUnit::Mm, LengthUnit::Mil, LengthUnit::In] {
        let mut f = form();
        f.unit = unit;
        f.lay_out(&[]);
        // Untouched form reports no change even for non-round mm values in mil/in.
        assert_eq!(f.edit().unwrap_err(), "Nothing is changed yet", "unit={unit:?}");
    }
    // Mil mode: display shows mils, bare numbers parse as mils, %/angle/ps stay unitless.
    let mut f = form();
    f.unit = LengthUnit::Mil;
    f.pads.looks[1].size = [0.254, 2.54];
    f.lay_out(&[]);
    assert_eq!(f.typed(SIZE[0]).unwrap(), "10 mil");
    assert_eq!(f.typed(SIZE[1]).unwrap(), "100 mil");
    assert_eq!(f.typed(ANGLE).unwrap(), "0");
    assert_eq!(f.typed(RADIUS).unwrap(), "25");
    set(&mut f, SIZE[0], "20");
    set(&mut f, LOCAL[0], "10 + 1mm");
    set(&mut f, LOCAL[3], "-5");
    let (_, to, _) = made(&f);
    assert_eq!(to.size[0], 0.508);
    assert_eq!(to.clearance, Some(1.254));
    assert_eq!(to.paste_share, Some(-0.05));

    // Inch mode: display shows inches, bare numbers parse as inches.
    let mut f = form();
    f.unit = LengthUnit::In;
    f.pads.looks[1].size = [0.254, 2.54];
    f.lay_out(&[]);
    assert_eq!(f.typed(SIZE[0]).unwrap(), "0.01 in");
    assert_eq!(f.typed(SIZE[1]).unwrap(), "0.1 in");
    set(&mut f, SIZE[0], ".05");
    set(&mut f, LOCAL[0], "   ");
    let (_, to, _) = made(&f);
    assert_eq!(to.size[0], 1.27);
    assert_eq!(to.clearance, None);

    // Key-by-key typing with settle() after each key does not reset the box mid-edit.
    let type_keys = |unit: LengthUnit, start_mm: f64, keys: &str| -> (String, f64) {
        let mut f = form();
        f.unit = unit;
        f.pads.looks[1].size = [start_mm, 2.54];
        f.lay_out(&[]);
        let idx = f.fields.iter().position(|x| x.name == SIZE[0]).unwrap();
        f.active = idx;
        if let super::Value::Text(text) = &mut f.fields[idx].value {
            text.key("a", true, false, None);
        }
        for (i, ch) in keys.char_indices() {
            let s = ch.to_string();
            if let super::Value::Text(text) = &mut f.fields[idx].value {
                text.key(&s, false, false, Some(&s));
            }
            f.settle();
            assert_eq!(f.typed(SIZE[0]).unwrap(), &keys[..=i], "unit={unit:?} keys={keys}");
        }
        let shown = f.typed(SIZE[0]).unwrap().to_owned();
        let (_, to, _) = made(&f);
        (shown, to.size[0])
    };
    assert_eq!(type_keys(LengthUnit::Mm, 0.2, "0.254"), ("0.254".into(), 0.254));
    assert_eq!(type_keys(LengthUnit::Mil, 0.254, "100"), ("100".into(), 2.54));
}

#[test]
fn round_hole_syncs_second_axis_on_shrink_and_slot_transition() {
    use crate::engine::LengthUnit;
    // Shrinking a 40 mil (1.016 mm) round hole to 20 mil (0.508 mm) in mm/mil/in syncs hole[1],
    // seeds counterbore diameter to 2 * 20 mil = 40 mil, and accepts a 30 mil (0.762 mm) counterbore.
    for (unit, shrink, want_seed, cb_size) in [
        (LengthUnit::Mm, "0.508", "1.016 mm", "0.762"),
        (LengthUnit::Mil, "20", "40 mil", "30"),
        (LengthUnit::In, ".020", "0.04 in", ".030"),
    ] {
        let mut f = form();
        f.unit = unit;
        f.pads.looks[1].kind = pads::THROUGH;
        f.pads.looks[1].hole = [1.016, 1.016];
        f.lay_out(&[]);
        set(&mut f, BORED, shrink);
        turn(&mut f, END[0], pads::FINISHES[2]); // counterbore
        assert_eq!(f.typed(END_SIZE[0]).unwrap(), want_seed, "unit={unit:?}");
        set(&mut f, END_SIZE[0], cb_size);
        let (_, to, _) = made(&f);
        assert_eq!(to.hole, [0.508, 0.508], "unit={unit:?}");
        assert_eq!(to.machining.ends[0].as_ref().unwrap().size, 0.762, "unit={unit:?}");
    }

    // Switching a 20 x 40 mil slot to round clears stale hole[1] immediately and preserves
    // independent slot dimensions when staying a slot.
    let mut f = form();
    f.unit = LengthUnit::Mil;
    f.pads.looks[1].kind = pads::THROUGH;
    f.pads.looks[1].slot = true;
    f.pads.looks[1].hole = [0.508, 1.016];
    f.lay_out(&[]);
    assert_eq!(f.typed(HOLE[0]).unwrap(), "20 mil");
    assert_eq!(f.typed(HOLE[1]).unwrap(), "40 mil");
    turn(&mut f, BORE, "round");
    assert_eq!(f.pads.now.as_ref().unwrap().hole, [0.508, 0.508]);
    turn(&mut f, END[0], pads::FINISHES[2]);
    assert_eq!(f.typed(END_SIZE[0]).unwrap(), "40 mil");
    set(&mut f, END_SIZE[0], "30");
    let (_, to, _) = made(&f);
    assert_eq!(to.hole, [0.508, 0.508]);
    assert_eq!(to.machining.ends[0].as_ref().unwrap().size, 0.762);
}
