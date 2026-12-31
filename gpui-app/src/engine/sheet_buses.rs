//! Which nets the buses, bus entries and net class labels of a schematic stand for. A net's own
//! wires are in `sheet_nets`; these only lead to them.
use super::*;

/// A place in whole nanometres, so that ends which meet are equal.
type At = (i64, i64);

#[derive(Default)]
pub(in super::super) struct Buses {
    /// Each bus with the names on it: its labels and sheet pins. It can be drawn in more than one
    /// place, as KiCad joins buses by the text of their labels.
    pub(in super::super) named: Vec<(Vec<String>, String)>,
    /// Each piece of those as it is drawn, by the name that it has of its own.
    pub(in super::super) pieces: Vec<(Vec<String>, String)>,
    /// Each bus entry with the wire or label at one of its ends, by UUID.
    pub(in super::super) entries: Vec<(String, String)>,
    /// Each sheet pin with the wire or label at it. Those on a bus are in `named`.
    pub(in super::super) pins: Vec<(String, String)>,
    /// Each net class label with the wire or bus that it stands on, and its classes.
    pub(in super::super) flags: Vec<(String, String)>,
}

fn at(n: &Sexpr) -> Option<At> {
    let nm = |v: f64| (v * 1e6).round() as i64;
    Some((nm(n.num(0)?), nm(n.num(1)?)))
}

pub(in super::super) fn on(p: At, [a, b]: [At; 2]) -> bool {
    let [d, e] = [(b.0 - a.0, b.1 - a.1), (p.0 - a.0, p.1 - a.1)].map(|v| (v.0 as i128, v.1 as i128));
    d.0 * e.1 == d.1 * e.0 && (0..=d.0 * d.0 + d.1 * d.1).contains(&(d.0 * e.0 + d.1 * e.1))
}

/// Whether a line, or a point as a line without length, is in a closed area or on its edge.
fn touches(area: &[At], line: [At; 2]) -> bool {
    let side = |a: At, b: At, p: At| {
        ((b.0 - a.0) as i128 * (p.1 - a.1) as i128 - (b.1 - a.1) as i128 * (p.0 - a.0) as i128).signum()
    };
    let [p, q] = line;
    let mut inside = false;
    for e in area.windows(2) {
        let [a, b] = [e[0], e[1]];
        let crosses = side(a, b, p) * side(a, b, q) < 0 && side(p, q, a) * side(p, q, b) < 0;
        if crosses || on(p, [a, b]) || on(q, [a, b]) || (p != q && (on(a, line) || on(b, line))) {
            return true;
        }
        // Each edge above the point turns it from outside to inside and back.
        if (a.1 > p.1) != (b.1 > p.1) && (side(a, b, p) > 0) == (b.1 > a.1) {
            inside = !inside;
        }
    }
    inside
}

impl Buses {
    pub(in super::super) fn read(tree: &Sexpr) -> Self {
        let id = |n: &Sexpr| n.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
        let lines = |key: &'static str| tree.all(key).flat_map(move |n| {
            let points: Vec<At> = n.get("pts").into_iter().flat_map(|p| p.all("xy")).filter_map(at).collect();
            points.windows(2).map(|w| (id(n), [w[0], w[1]])).collect::<Vec<_>>()
        }).collect::<Vec<_>>();
        let (wires, buses) = (lines("wire"), lines("bus"));
        // Buses that touch are one: at their ends, or an end on another's middle.
        let mut group: Vec<usize> = (0..buses.len()).collect();
        for i in 0..buses.len() {
            for j in 0..i {
                let (a, b) = (buses[i].1, buses[j].1);
                if group[i] != group[j] && (a.iter().any(|&p| on(p, b)) || b.iter().any(|&p| on(p, a))) {
                    let (from, to) = (group[i], group[j]);
                    group.iter_mut().filter(|g| **g == from).for_each(|g| *g = to);
                }
            }
        }
        let labels = || ["label", "global_label", "hierarchical_label"].into_iter().flat_map(|k| tree.all(k));
        let drawn = group.clone();
        // So are those with a label of the same text, wherever they are on the sheet.
        let mut said: HashMap<String, usize> = HashMap::new();
        for label in labels() {
            let Some(i) = label.get("at").and_then(at).and_then(|p| buses.iter().position(|b| on(p, b.1))) else { continue };
            let from = group[i];
            let to = *said.entry(label.arg(0)).or_insert(from);
            for g in group.iter_mut().chain(said.values_mut()).filter(|g| **g == from) {
                *g = to;
            }
        }
        // The items and names of each bus, with its lines grouped one way or the other.
        let by = |group: &[usize]| -> Vec<(Vec<String>, String)> {
            let mut named: BTreeMap<usize, (Vec<String>, Vec<(usize, String)>)> = BTreeMap::new();
            for (i, (uuid, _)) in buses.iter().enumerate() {
                named.entry(group[i]).or_default().0.push(uuid.clone());
            }
            for junction in tree.all("junction") {
                let Some(p) = junction.get("at").and_then(at) else { continue };
                if let Some(i) = buses.iter().position(|b| on(p, b.1)) {
                    named.entry(group[i]).or_default().0.push(id(junction));
                }
            }
            for label in labels().chain(tree.all("sheet").flat_map(|s| s.all("pin"))) {
                let Some(p) = label.get("at").and_then(at) else { continue };
                if let Some(i) = buses.iter().position(|b| on(p, b.1)) {
                    let bus = named.entry(group[i]).or_default();
                    bus.0.push(id(label));
                    // KiCad takes a label's name before a pin's.
                    let rank = ["global_label", "label", "hierarchical_label"].iter().position(|k| *k == label.key()).unwrap_or(3);
                    bus.1.push((rank, label.arg(0)));
                }
            }
            // Of the names that come first the first in the alphabet, as KiCad has it.
            named.into_values().filter_map(|(ids, names)| Some((ids, names.into_iter().min()?.1))).collect()
        };
        let (named, pieces) = (by(&group), by(&drawn));
        // An entry leads to a wire or scalar label at its non-bus endpoint(s). Endpoints touching
        // a bus are bus-side only (never match crossing/terminating scalar wires or bus labels,
        // per KiCad `conn_islands.cpp:322-334`, `connection_graph.cpp:1698-1714`, `sch_bus_entry.cpp:621-628`).
        let labelled: Vec<(String, At, bool)> = ["label", "global_label", "hierarchical_label"]
            .into_iter()
            .flat_map(|k| tree.all(k))
            .filter_map(|l| Some((id(l), at(l.get("at")?)?, super::is_bus_syntax(&l.arg(0)))))
            .collect();
        let on_bus = |p: At| buses.iter().any(|b| on(p, b.1));
        let entries = tree.all("bus_entry").filter_map(|n| {
            let (a, size) = (at(n.get("at")?)?, at(n.get("size")?)?);
            let scalar_ends: Vec<At> = [a, (a.0 + size.0, a.1 + size.1)]
                .into_iter()
                .filter(|&p| !on_bus(p))
                .collect();
            let wire = wires
                .iter()
                .find(|w| scalar_ends.iter().any(|&p| on(p, w.1)))
                .map(|w| w.0.clone());
            let label = || {
                scalar_ends
                    .iter()
                    .find_map(|&p| labelled.iter().find(|l| !l.2 && l.1 == p).map(|l| l.0.clone()))
            };
            Some((id(n), wire.or_else(label)?))
        }).collect();
        let pins = tree.all("sheet").flat_map(|s| s.all("pin")).filter_map(|n| {
            let p = at(n.get("at")?)?;
            let wire = wires.iter().find(|w| on(p, w.1)).map(|w| &w.0);
            Some((id(n), wire.or_else(|| labelled.iter().find(|l| l.1 == p).map(|l| &l.0))?.clone()))
        }).collect();
        // Everything that touches a rule area is in the classes of the labels on its edge.
        let areas: Vec<Vec<At>> = tree.all("rule_area").filter_map(|n| {
            let mut edge: Vec<At> = n.at(&["polyline", "pts"])?.all("xy").filter_map(at).collect();
            edge.push(*edge.first()?);
            Some(edge)
        }).collect();
        let places = ["label", "global_label", "hierarchical_label"].into_iter().flat_map(|k| tree.all(k));
        let places: Vec<(String, At)> = places.filter_map(|l| Some((id(l), at(l.get("at")?)?))).collect();
        let flags = ["netclass_flag", "directive_label"].into_iter().flat_map(|k| tree.all(k)).flat_map(|n| {
            let Some(p) = n.get("at").and_then(at) else { return vec![] };
            let mut under: Vec<&String> = wires.iter().chain(&buses).filter(|w| on(p, w.1)).map(|w| &w.0).collect();
            for area in areas.iter().filter(|a| a.windows(2).any(|e| on(p, [e[0], e[1]]))) {
                under.extend(wires.iter().chain(&buses).filter(|w| touches(area, w.1)).map(|w| &w.0));
                under.extend(places.iter().filter(|l| touches(area, [l.1; 2])).map(|l| &l.0));
            }
            let classes: Vec<String> = n.all("property").filter(|p| p.arg(0) == "Netclass").map(|p| p.arg(1)).filter(|c| !c.is_empty()).collect();
            under.into_iter().flat_map(|l| classes.iter().map(|c| (l.clone(), c.clone()))).collect()
        }).collect();
        Self { named, pieces, entries, pins, flags }
    }
}

#[test]
fn a_label_names_a_bus_before_a_pin() {
    let tree = sexpr::parse(
        r#"(kicad_sch (bus (pts (xy 0 0) (xy 20 0)) (uuid "b")) (label "m{A}" (at 0 0 0) (uuid "l"))
            (sheet (at 20 -5) (size 10 10) (uuid "s") (pin "W{A}" input (at 20 0 180) (uuid "p"))))"#,
    )
    .unwrap();
    assert_eq!(Buses::read(&tree).named[0].1, "m{A}");
}

/// KiCad has them as one, but unfolds each by the label that is on it (`conn_rows.cpp`, `busSource`).
#[test]
fn a_bus_in_two_places_is_one_with_a_name_for_each() {
    let tree = sexpr::parse(
        r#"(kicad_sch
            (bus (pts (xy 0 0) (xy 20 0)) (uuid "b1")) (global_label "AA[0..1]" (at 0 0 0) (uuid "g1")) (label "X[0..1]" (at 10 0 0) (uuid "x1"))
            (bus (pts (xy 0 30) (xy 20 30)) (uuid "b2")) (global_label "A[0..2]" (at 0 30 0) (uuid "g2")) (label "X[0..1]" (at 10 30 0) (uuid "x2")))"#,
    )
    .unwrap();
    let found = Buses::read(&tree);
    assert_eq!(found.named.len(), 1);
    assert_eq!((found.named[0].0.len(), found.named[0].1.as_str()), (6, "AA[0..1]"));
    let unfold = |i: usize| super::members(super::unfold_bus_syntax(&found.pieces[i].1, &found.named[0].1), &HashMap::new());
    assert!(found.pieces[0].0.contains(&"b1".to_owned()) && found.pieces[1].0.contains(&"b2".to_owned()));
    assert_eq!((unfold(0), unfold(1)), (vec!["AA0".to_owned(), "AA1".into()], vec!["A0".to_owned(), "A1".into(), "A2".into()]));
}

#[test]
fn buses_entries_and_class_labels_lead_to_their_nets() {
    let tree = sexpr::parse(
        r#"(kicad_sch
            (bus (pts (xy 0 0) (xy 10 0)) (uuid "b1")) (bus (pts (xy 5 0) (xy 5 10)) (uuid "b2")) (bus (pts (xy 50 0) (xy 60 0)) (uuid "b3"))
            (wire (pts (xy 7.54 2.54) (xy 20 2.54)) (uuid "w")) (label "D[0..1]" (at 10 0 0) (uuid "l"))
            (sheet (pin "A" input (at 20 2.54 0) (uuid "p")))
            (bus_entry (at 5 0) (size 2.54 2.54) (uuid "e")) (netclass_flag "" (at 15 2.54 0) (property "Netclass" "Fast") (uuid "f")))"#,
    )
    .unwrap();
    let area = [(0, 0), (10, 0), (10, 10), (0, 10), (0, 0)];
    assert!(touches(&area, [(5, 5); 2]) && touches(&area, [(-5, 5), (15, 5)]) && touches(&area, [(10, 5), (20, 5)]));
    assert!(!touches(&area, [(-5, 5); 2]) && !touches(&area, [(15, 5); 2]) && !touches(&area, [(-5, 12), (15, 12)]));
    let found = Buses::read(&tree);
    assert_eq!(found.named, [(vec!["b1".to_owned(), "b2".into(), "l".into()], "D[0..1]".to_owned())]);
    assert_eq!(found.entries, [("e".to_owned(), "w".to_owned())]);
    assert_eq!(found.pins, [("p".to_owned(), "w".to_owned())]);
    assert_eq!(found.flags, [("w".to_owned(), "Fast".to_owned())]);
}

#[test]
fn bus_junctions_join_their_bus_and_stubless_entries_skip_bus_labels_and_accept_global_labels() {
    let tree = sexpr::parse(
        r#"(kicad_sch
            (bus (pts (xy 0 0) (xy 20 0)) (uuid "b1"))
            (bus (pts (xy 10 0) (xy 10 10)) (uuid "b2"))
            (junction (at 10 0) (uuid "j_bus"))
            (junction (at 40 40) (uuid "j_wire"))
            (label "D[0..1]" (at 5 0 0) (uuid "l_bus"))
            (bus_entry (at 5 0) (size 2.54 2.54) (uuid "e_local"))
            (label "D0" (at 7.54 2.54 0) (uuid "l_d0"))
            (bus_entry (at 15 0) (size 2.54 2.54) (uuid "e_global"))
            (global_label "D1" (at 17.54 2.54 0) (uuid "l_d1")))"#,
    )
    .unwrap();
    let found = Buses::read(&tree);
    assert_eq!(found.named.len(), 1);
    assert_eq!(found.named[0].1, "D[0..1]");
    assert!(found.named[0].0.contains(&"j_bus".to_owned()));
    assert!(!found.named[0].0.contains(&"j_wire".to_owned()));
    assert_eq!(
        found.entries,
        [
            ("e_local".to_owned(), "l_d0".to_owned()),
            ("e_global".to_owned(), "l_d1".to_owned()),
        ]
    );
}

#[test]
fn bus_entry_ignores_scalar_wire_crossing_or_ending_at_its_bus_endpoint() {
    let tree = sexpr::parse(
        r#"(kicad_sch
            (bus (pts (xy 0 0) (xy 20 0)) (uuid "b1"))
            (label "D[0..1]" (at 5 0 0) (uuid "l_bus"))
            (wire (pts (xy 5 -4) (xy 5 4)) (uuid "w_cross"))
            (bus_entry (at 5 0) (size 2.54 2.54) (uuid "e_local"))
            (label "D0" (at 7.54 2.54 0) (uuid "l_d0"))
            (wire (pts (xy 15 -4) (xy 15 0)) (uuid "w_end"))
            (bus_entry (at 15 0) (size 2.54 2.54) (uuid "e_global"))
            (global_label "D1" (at 17.54 2.54 0) (uuid "l_d1")))"#,
    )
    .unwrap();
    let found = Buses::read(&tree);
    assert_eq!(
        found.entries,
        [
            ("e_local".to_owned(), "l_d0".to_owned()),
            ("e_global".to_owned(), "l_d1".to_owned()),
        ]
    );
}
