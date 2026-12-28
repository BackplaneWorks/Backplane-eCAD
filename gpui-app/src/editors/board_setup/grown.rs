//! A board that gets the layers of another one, as when that is appended to it.
use super::*;

/// The layers beside copper in KiCad's order, by their number from KiCad 9 on and before.
const OTHERS: [(&str, u32, u32); 18] = [
    ("F.Adhes", 9, 33), ("B.Adhes", 11, 32), ("F.Paste", 13, 35), ("B.Paste", 15, 34), ("F.SilkS", 5, 37), ("B.SilkS", 7, 36),
    ("F.Mask", 1, 39), ("B.Mask", 3, 38), ("Dwgs.User", 17, 40), ("Cmts.User", 19, 41), ("Eco1.User", 21, 42), ("Eco2.User", 23, 43),
    ("Edge.Cuts", 25, 44), ("Margin", 27, 45), ("F.CrtYd", 31, 47), ("B.CrtYd", 29, 46), ("F.Fab", 35, 49), ("B.Fab", 33, 48),
];

/// Where a layer stands in the list, and its number.
fn place(name: &str, old: bool) -> Option<(usize, u32)> {
    if let Some(i) = OTHERS.iter().position(|o| o.0 == name) {
        let (_, new, before) = OTHERS[i];
        return Some(if old { (before as usize, before) } else { (i, new) });
    }
    let n: u32 = name.strip_prefix("User.")?.parse().ok()?;
    match old {
        true => (1..=9).contains(&n).then_some((49 + n as usize, 49 + n)),
        false => (1..=45).contains(&n).then_some((OTHERS.len() + n as usize, 37 + 2 * n)),
    }
}
fn is_copper(n: &Sexpr) -> bool {
    n.arg(0).ends_with(".Cu")
}

/// `general`, `layers` and `setup` with every layer of `theirs` that was missing, under the name it has there.
/// The layers there are stay as they are. Nothing when none is missing.
pub(crate) fn grown(board: [Sexpr; 3], theirs: &Sexpr) -> Result<Option<[Sexpr; 3]>, String> {
    grown_with_names(board, theirs, false)
}

/// Like [`grown`], and when `take_names` is true also applies non-empty custom aliases from `theirs`
/// onto existing destination layers (when the user explicitly chose incoming layer names in Map Layers).
pub(crate) fn grown_with_names(board: [Sexpr; 3], theirs: &Sexpr, take_names: bool) -> Result<Option<[Sexpr; 3]>, String> {
    let there = |all: &Sexpr| all.items().iter().skip(1).map(|n| n.arg(0)).collect::<Vec<_>>();
    let was = there(&board[1]);
    let new: Vec<&Sexpr> = theirs.items().iter().skip(1).filter(|n| !was.contains(&n.arg(0))).collect();
    let renames: Vec<(String, String)> = if take_names {
        theirs
            .items()
            .iter()
            .skip(1)
            .filter_map(|n| {
                let name = n.arg(0);
                let alias = n.arg(2);
                if was.contains(&name) && !alias.is_empty() && alias != "hide" {
                    let cur = board[1].items().iter().skip(1).find(|l| l.arg(0) == name).map(|l| l.arg(2)).unwrap_or_default();
                    if cur != alias {
                        return Some((name, alias));
                    }
                }
                None
            })
            .collect()
    } else {
        vec![]
    };
    if new.is_empty() && renames.is_empty() {
        return Ok(None);
    }
    let mut setup = BoardSetup { board: board.into(), ..BoardSetup::default() };
    let wanted = theirs.items().iter().skip(1).filter(|n| is_copper(n)).count();
    while setup.copper().len() < wanted {
        setup.add_copper()?;
    }
    let layers = setup.part_mut("layers").items_mut();
    let old = layers.iter().any(|n| n.key() == "31" && n.arg(0) == "B.Cu");
    let mut shown: Vec<String> = layers.iter().skip(1).flat_map(|n| [n.arg(0), n.arg(2)]).filter(|n| !n.is_empty()).map(|n| n.to_lowercase()).collect();
    for (name, alias) in renames {
        if let Some(l) = layers.iter_mut().skip(1).find(|l| l.arg(0) == name) {
            let mut items = l.items().to_vec();
            let hidden = items.get(3).is_some_and(|a| a.text() == "hide") || items.get(4).is_some_and(|a| a.text() == "hide");
            items.truncate(3);
            items.push(quote(&alias));
            if hidden {
                items.push(atom("hide"));
            }
            *l = Sexpr::List(items);
            shown.push(alias.to_lowercase());
        }
    }
    for n in new {
        let name = n.arg(0);
        // The number and the canonical name, then the kind and the name it goes by, unless that is taken.
        let mut own = vec![quote(&name), atom(&n.arg(1))];
        let called = n.arg(2);
        if !called.is_empty() && called != "hide" && !shown.contains(&called.to_lowercase()) {
            shown.push(called.to_lowercase());
            own.push(quote(&called));
        }
        if is_copper(n) {
            let at = layers.iter().position(|l| l.arg(0) == name).ok_or_else(|| format!("{name} is not a layer that KiCad has on such a board"))?;
            own.insert(0, layers[at].items()[0].clone());
            layers[at] = Sexpr::List(own);
        } else {
            let (rank, id) = place(&name, old).ok_or_else(|| format!("This board cannot have the layer {name}"))?;
            own.insert(0, atom(&id.to_string()));
            let after = |l: &Sexpr| !is_copper(l) && place(&l.arg(0), old).is_some_and(|p| p.0 > rank);
            let at = layers.iter().skip(1).position(after).map_or(layers.len(), |i| i + 1);
            layers.insert(at, Sexpr::List(own));
        }
    }
    Ok(setup.board.try_into().ok())
}
/// How many of these layers are copper.
pub(crate) fn copper_in(layers: &Sexpr) -> usize {
    layers.items().iter().skip(1).filter(|n| is_copper(n)).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn read(text: &str) -> Sexpr {
        sexpr::parse(text).unwrap()
    }
    fn board(layers: &str, setup: &str) -> [Sexpr; 3] {
        [read("(general (thickness 1.6))"), read(layers), read(setup)]
    }
    const FOUR: &str = r#"(layers (0 "F.Cu" signal) (4 "In1.Cu" power "Ground") (6 "In2.Cu" signal) (2 "B.Cu" signal) (13 "F.Paste" user) (5 "F.SilkS" user "Theirs") (39 "User.1" user "Glue"))"#;

    #[test]
    fn missing_layers_come_in_their_place_and_the_others_stay() {
        let own = board(r#"(layers (0 "F.Cu" mixed "Top") (2 "B.Cu" signal) (5 "F.SilkS" user "Mine") (25 "Edge.Cuts" user))"#, "(setup (pad_to_mask_clearance 0.07))");
        let [general, layers, setup] = grown(own.clone(), &read(FOUR)).unwrap().unwrap();
        assert_eq!(layers, read(r#"(layers (0 "F.Cu" mixed "Top") (4 "In1.Cu" power "Ground") (6 "In2.Cu" signal) (2 "B.Cu" signal) (13 "F.Paste" user)
            (5 "F.SilkS" user "Mine") (25 "Edge.Cuts" user) (39 "User.1" user "Glue"))"#));
        // Without a stackup nothing else is to be changed.
        assert_eq!([&general, &setup], [&own[0], &own[2]]);
        assert_eq!(copper_in(&layers), 4);
        // Again there is nothing left to do.
        assert!(grown([general, layers, setup], &read(FOUR)).unwrap().is_none());
    }
    #[test]
    fn older_boards_keep_their_numbers() {
        let own = board(r#"(layers (0 "F.Cu" signal) (31 "B.Cu" signal) (37 "F.SilkS" user "Glue") (44 "Edge.Cuts" user))"#, "(setup)");
        let [_, layers, _] = grown(own.clone(), &read(FOUR)).unwrap().unwrap();
        assert_eq!(layers, read(r#"(layers (0 "F.Cu" signal) (1 "In1.Cu" power "Ground") (2 "In2.Cu" signal) (31 "B.Cu" signal) (35 "F.Paste" user)
            (37 "F.SilkS" user "Glue") (44 "Edge.Cuts" user) (50 "User.1" user))"#));
        assert!(grown(own, &read(r#"(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (59 "User.11" user))"#)).is_err());
    }
    #[test]
    fn the_stackup_gets_the_new_copper() {
        let row = |name: &str, kind: &str, mm: f64| format!(r#"(layer "{name}" (type "{kind}") (thickness {mm}))"#);
        let stackup = format!("(setup (stackup {}{}{}))", row("F.Cu", "copper", 0.035), row("dielectric 1", "core", 1.53), row("B.Cu", "copper", 0.035));
        let [general, _, setup] = grown(board(r#"(layers (0 "F.Cu" signal) (2 "B.Cu" signal))"#, &stackup), &read(FOUR)).unwrap().unwrap();
        let rows: Vec<String> = setup.get("stackup").unwrap().all("layer").map(|l| l.arg(0)).collect();
        assert_eq!(rows, ["F.Cu", "dielectric 1", "In1.Cu", "dielectric 2", "In2.Cu", "dielectric 3", "B.Cu"]);
        let sum: f64 = setup.get("stackup").unwrap().all("layer").filter_map(|l| l.get("thickness")?.num(0)).sum();
        assert!((general.get("thickness").unwrap().num(0).unwrap() - sum).abs() < 1e-9);
    }
}
