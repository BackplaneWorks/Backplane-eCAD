//! The arrows that KiCad draws beside the name of a pin that has alternate functions.
use super::*;
use crate::editors::sexpr::Sexpr;
use std::f64::consts::FRAC_PI_2;

/// The placed pins with alternates, by UUID, and whether their name is inside the body.
pub(super) fn read(tree: &Sexpr) -> HashMap<(u64, u64), bool> {
    // Each number with the unit and the body style it is in, where 0 is all of them.
    type Pins = Vec<(String, [u32; 2])>;
    let library: HashMap<String, (bool, Pins)> = tree.get("lib_symbols").into_iter().flat_map(|l| l.all("symbol")).filter_map(|n| {
        let numbers: Pins = n.all("symbol").flat_map(|part| {
            let name = part.arg(0);
            let mut ends = name.rsplit('_').map(|w| w.parse().unwrap_or(0));
            let (style, unit) = (ends.next().unwrap_or(0), ends.next().unwrap_or(0));
            let pins = part.all("pin").filter(|p| p.get("alternate").is_some());
            pins.filter_map(|p| Some((p.get("number")?.arg(0), [unit, style]))).collect::<Vec<_>>()
        }).collect();
        // A definition that names no distance has the usual one.
        let inside = n.at(&["pin_names", "offset"]).and_then(|o| o.num(0)).is_none_or(|o| o > 0.);
        (!numbers.is_empty()).then(|| (n.arg(0), (inside, numbers)))
    }).collect();
    let mut out = HashMap::new();
    for n in tree.all("symbol").filter(|_| !library.is_empty()) {
        let Some((inside, numbers)) = n.get("lib_name").or_else(|| n.get("lib_id")).and_then(|l| library.get(&l.arg(0))) else { continue };
        let one = |k: &str| n.get(k).and_then(|v| v.arg(0).parse().ok()).filter(|v| *v > 0);
        let own = [one("unit").unwrap_or(1), one("body_style").or_else(|| one("convert")).unwrap_or(1)];
        let drawn = |at: &[u32; 2]| at.iter().zip(own).all(|(a, b)| *a == 0 || *a == b);
        let pins = n.all("pin").filter(|p| numbers.iter().any(|(number, at)| *number == p.arg(0) && drawn(at)));
        out.extend(pins.filter_map(|p| Some((uuid_words(&p.get("uuid")?.arg(0))?, *inside))));
    }
    out
}

/// The lines of an icon of this size about `at`, along a name that reads to the right or upwards.
fn arrows(at: XY, size: f64, upright: bool) -> Vec<Shape> {
    let (end, off, head) = (size / 2., size / 4., size / 8.);
    let mut lines = vec![];
    for y in [-off, off] {
        lines.push([[end, y], [if y < 0. { -end } else { 0. }, y]]);
        lines.extend([head, -head].map(|h| [[end, y], [end - head * 1.2, y + h]]));
    }
    let bend = |i: usize| (1. + i as f64 / 6.) * FRAC_PI_2;
    let arc = |i: usize| [off * bend(i).cos(), off * bend(i).sin()];
    lines.extend((0..6).map(|i| [arc(i), arc(i + 1)]));
    let place = |[x, y]: XY| if upright { [at[0] + y, at[1] - x] } else { [at[0] + x, at[1] + y] };
    lines.into_iter().map(|[a, b]| Shape::Line(place(a), place(b), size / 10.)).collect()
}

impl Doc {
    /// The icons of the pins whose names are on this sheet.
    pub(super) fn pin_icons(&self) -> R<Vec<Item>> {
        let mut out = vec![];
        if self.kind != KB_DOC_SCHEMATIC || self.looks.several.is_empty() {
            return Ok(out);
        }
        let layer = KB_LAYER_PIN_NAME as i32;
        let color = self.layers.iter().find(|l| l.id == layer).map_or(0x9ca3afff, |l| l.color);
        for p in self.prims.iter().filter(|p| p.kind == KB_PRIM_TEXT && p.layer == layer) {
            let pin = self.items[p.item as usize];
            let Some(&inside) = self.looks.several.get(&(pin.uuid_hi, pin.uuid_lo)) else { continue };
            let own = self.text_at(p.first, p.count)?;
            let text = text_vars::plain(self.looks.alternate(pin).unwrap_or(own));
            let letters: Vec<_> = self.lettering(p, &text, None)?.into_iter().map(|(shape, _)| Item { id: 0, layer, color, shape }).collect();
            // KiCad takes the box of stroked letters to be one and a half pens wider on each side; a name inside the
            // body starts at the edge of that box, so that all of it is at the other end. Half a pen is in the bounds.
            let outlined = letters.iter().any(|i| matches!(i.shape, Shape::Polygon(..)));
            let room = if outlined { 0. } else { mm(p.y1) / 8. * if inside { 2.5 } else { 1. } };
            let letters = letters.iter().map(Item::bounds);
            let Some([l, t, r, b]) = letters.reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]) else { continue };
            let upright = (mm(p.x2) / 90.).round() as i64 % 2 != 0;
            let size = mm(p.y1).min(1.5);
            // Its height is that of the line of text, whatever letters are in it.
            let (middle, line) = ([(l + r) / 2., (t + b) / 2.], xy(p.x0, p.y0));
            let to_body = if upright { middle[1] - mm(pin.at_y) } else { middle[0] - mm(pin.at_x) }.signum();
            // Beyond the name, seen from the pin's end, or before a name that is over the pin.
            let away = to_body * if inside { 1. } else { -1. } * (size * 0.75 + room);
            let edge = |low: f64, high: f64| if away > 0. { high + away } else { low + away };
            let centred = p.flags & (KB_FLAG_TOP | KB_FLAG_BOTTOM) == 0;
            let at = if upright { [if centred { line[0] } else { middle[0] }, edge(t, b)] } else { [edge(l, r), if centred { line[1] } else { middle[1] }] };
            // The lines have the colour of the name, which is another on a part that is not to be fitted.
            let ink = self.inked(p, 0, color, Shape::Strokes(vec![].into(), 0., 0., String::new()), None).first().map_or(color, |s| s.1);
            out.extend(arrows(at, size, upright).into_iter().map(|shape| Item { id: 0, layer, color: ink, shape }));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_with_alternates_are_found_by_their_part_in_the_sheets_library() {
        let sheet = r#"(kicad_sch (lib_symbols
            (symbol "L:A" (pin_names (offset 0)) (symbol "A_1_1" (pin input line (name "X") (number "1") (alternate "Y" input line)) (pin input line (name "Z") (number "2"))))
            (symbol "A_1" (symbol "A_1_1" (pin input line (name "X") (number "2") (alternate "Y" input line)))))
            (symbol (lib_id "L:A") (pin "1" (uuid "00000000-0000-0000-0000-000000000001")) (pin "2" (uuid "00000000-0000-0000-0000-000000000002")))
            (symbol (lib_name "A_1") (lib_id "L:A") (pin "1" (uuid "00000000-0000-0000-0000-000000000003")) (pin "2" (uuid "00000000-0000-0000-0000-000000000004"))))"#;
        assert_eq!(read(&sexpr::parse(sheet).unwrap()), HashMap::from([((0, 1), false), ((0, 4), true)]));
    }
    #[test]
    fn only_the_unit_and_the_body_style_that_are_drawn_count() {
        let part = |own: &str, id: u32| format!(r#"(symbol (lib_id "L:A") {own} (pin "1" (uuid "00000000-0000-0000-0000-{id:012}")))"#);
        let placed: String = ["", "(body_style 2)", "(convert 2)", "(unit 2) (body_style 2)"].iter().zip(1..).map(|(own, id)| part(own, id)).collect();
        let found = |name: &str| {
            let sheet = format!(r#"(kicad_sch (lib_symbols (symbol "L:A" (symbol "{name}" (pin input line (name "X") (number "1") (alternate "Y" input line))))) {placed})"#);
            let mut ids: Vec<u64> = read(&sexpr::parse(&sheet).unwrap()).into_keys().map(|k| k.1).collect();
            ids.sort();
            ids
        };
        assert_eq!(found("A_1_2"), [2, 3]);
        assert_eq!(found("A_0_2"), [2, 3, 4]);
        assert_eq!(found("A_1_0"), [1, 2, 3]);
        assert_eq!(found("A_0_0"), [1, 2, 3, 4]);
    }
    #[test]
    fn the_arrows_point_the_way_the_name_reads() {
        let ends = |upright| match arrows([10., 20.], 1., upright)[0] {
            Shape::Line(a, b, w) => (a, b, w),
            _ => unreachable!(),
        };
        assert_eq!(ends(false), ([10.5, 19.75], [9.5, 19.75], 0.1));
        assert_eq!(ends(true), ([9.75, 19.5], [9.75, 20.5], 0.1));
        // The lower arrow bends off the upper one.
        let Shape::Line(_, end, _) = arrows([0.; 2], 1., false).pop().unwrap() else { unreachable!() };
        assert!((end[0] + 0.25).abs() < 1e-9 && end[1].abs() < 1e-9);
    }
    /// `KICAD_TEST_NETS`: a folder with KiCad's demo projects.
    #[test]
    #[ignore = "requires KICAD_TEST_NETS and the real Blood library"]
    fn a_real_part_has_its_icons_before_the_names() {
        let file = PathBuf::from(std::env::var("KICAD_TEST_NETS").unwrap()).join("jetson-agx-thor-baseboard/usb_debug_pd.kicad_sch");
        let mut doc = Document::open(&file).unwrap();
        let tree = sexpr::parse(&fs::read_to_string(&file).unwrap()).unwrap();
        eprintln!("{} pins have alternates", read(&tree).len());
        doc.scene().unwrap();
        let icons = doc.pin_icons().unwrap();
        eprintln!("{} lines", icons.len());
        assert!(!icons.is_empty() && icons.len() % 12 == 0);
    }
    /// The same sheet, with the pins that have alternates hidden.
    #[test]
    #[ignore = "requires KICAD_TEST_NETS and the real Blood library"]
    fn a_hidden_pin_has_its_icon_when_it_is_revealed() {
        let file = PathBuf::from(std::env::var("KICAD_TEST_NETS").unwrap()).join("jetson-agx-thor-baseboard/usb_debug_pd.kicad_sch");
        let mut whole = sexpr::parse(&fs::read_to_string(&file).unwrap()).unwrap();
        for part in whole.get_mut("lib_symbols").unwrap().items_mut().iter_mut().filter(|n| n.key() == "symbol").flat_map(|d| d.items_mut()).filter(|n| n.key() == "symbol") {
            for pin in part.items_mut().iter_mut().filter(|n| n.key() == "pin" && n.get("alternate").is_some()) {
                pin.set(sexpr::list("hide", [sexpr::atom("yes")]));
            }
        }
        let dir = std::env::temp_dir().join(format!("pin-icons-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let hidden = dir.join("hidden.kicad_sch");
        fs::write(&hidden, whole.to_file()).unwrap();
        // The file says unit 2 for one part. The sheet by itself, which is a project of its own, has unit 1 there.
        for (alone, icons) in [(false, 25), (true, 36)] {
            let mut before = Document::open(&file).unwrap();
            let mut doc = Document::open(&hidden).unwrap();
            for d in [&mut before, &mut doc] {
                if alone {
                    assert!(d.show_copy("usb_debug_pd", &format!("/{}", whole.get("uuid").unwrap().arg(0))).unwrap());
                }
                d.scene().unwrap();
            }
            assert_eq!(before.pin_icons().unwrap().len(), icons * 12);
            assert!(doc.pin_icons().unwrap().is_empty());
            let (plain, marked) = (doc.unseen(true, false, false).unwrap().len(), doc.unseen(true, true, false).unwrap().len());
            // Those that are shown at first, and those that this sheet hides already.
            let hid = before.unseen(true, true, false).unwrap().len() - before.unseen(true, false, false).unwrap().len();
            assert_eq!(marked - plain, before.pin_icons().unwrap().len() + hid);
            assert!(marked > plain && doc.unseen(false, true, false).unwrap().is_empty());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
