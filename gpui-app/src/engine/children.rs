//! Pads and pins: parts of a footprint or symbol that can be pointed at but not edited alone.
use super::*;

/// One pad or pin of a placed part.
#[derive(Clone, Debug, PartialEq)]
pub struct Child {
    /// What it was asked for by, which finds it again after an edit.
    pub address: String,
    pub uuid: Option<String>,
    /// The footprint or symbol it belongs to.
    pub parent: u64,
    /// Its pad or pin number.
    pub number: String,
    pub bounds: crate::canvas::Rect,
}

impl Doc {
    /// Which of these UUIDs are items (or selectable pieces, including table cells), and which are pads or pins of one.
    /// Any table cell without its own piece ID (e.g. inside a footprint) falls back to its owner. The rest is shown nowhere.
    pub(super) fn placed(&self, ids: &[String]) -> (Vec<u64>, Vec<Child>) {
        let (mut whole, mut parts) = (vec![], vec![]);
        let mut rest = std::collections::HashSet::new();
        for pair in ids.iter().filter_map(|id| uuid_words(id)) {
            match self.stable.get(&pair).copied().filter(|id| self.index.contains_key(id)).or_else(|| self.piece_named(pair)) {
                Some(id) => whole.push(id),
                None => drop(rest.insert(pair)),
            }
        }
        let mm = |v: i64| v as f64 / 1e6;
        for t in self.items.iter().filter(|t| matches!(t.kind, KB_ITEM_PAD | KB_ITEM_PIN) && rest.contains(&(t.uuid_hi, t.uuid_lo))) {
            let Some(&parent) = self.ids.get(t.parent as usize) else { continue };
            let uuid = uuid_text(t.uuid_hi, t.uuid_lo);
            let number = self.text_at(t.name_off, t.name_len).unwrap_or_default().into();
            parts.push(Child { address: uuid.clone(), uuid: Some(uuid), parent, number, bounds: [mm(t.x0), mm(t.y0), mm(t.x1), mm(t.y1)] });
        }
        if parts.len() < rest.len() {
            for (id, i) in self.index.iter() {
                let item = self.items[i];
                if matches!(item.kind, KB_ITEM_TRACK | KB_ITEM_VIA | KB_ITEM_ZONE | KB_ITEM_GRAPHIC | KB_ITEM_DIMENSION | KB_ITEM_GROUP | KB_ITEM_STITCHING | KB_ITEM_IMAGE) {
                    continue;
                }
                let Ok(source) = self.source(item) else { continue };
                let holds = source.contains("(table_cell") && source.match_indices("(uuid").any(|(at, _)| {
                    let id = source[at + 5..].split(')').next().unwrap_or_default();
                    uuid_words(id.trim().trim_matches('"')).is_some_and(|id| rest.contains(&id))
                });
                if holds && !whole.contains(&id) {
                    whole.push(id);
                }
            }
        }
        (whole, parts)
    }
    /// By its own UUID, or as `U3.5`: the part's reference or UUID, a dot and the number.
    pub(super) fn find_child(&mut self, address: &str) -> R<Child> {
        let address = address.trim();
        let missing = || format!("Unknown pad or pin {address}");
        let words = uuid_words(address);
        let part = match words {
            Some(_) => None,
            None => {
                let (part, number) = address.split_once('.').ok_or_else(missing)?;
                let id = Session::find(self, part)?;
                Some((*self.index.get(&id).ok_or_else(missing)? as u32, number))
            }
        };
        for t in self.items.iter().filter(|t| matches!(t.kind, KB_ITEM_PAD | KB_ITEM_PIN)) {
            let number = self.text_at(t.name_off, t.name_len)?;
            let found = match part {
                Some((parent, wanted)) => t.parent == parent && number == wanted,
                None => Some((t.uuid_hi, t.uuid_lo)) == words,
            };
            if !found {
                continue;
            }
            let mm = |v: i64| v as f64 / 1e6;
            return Ok(Child {
                address: address.into(),
                uuid: (t.uuid_hi | t.uuid_lo != 0).then(|| uuid_text(t.uuid_hi, t.uuid_lo)),
                parent: *self.ids.get(t.parent as usize).ok_or_else(missing)?,
                number: number.into(),
                bounds: [mm(t.x0), mm(t.y0), mm(t.x1), mm(t.y1)],
            });
        }
        Err(missing())
    }
    /// Every pad of a footprint, or pin of a symbol as it is drawn, with this number, each to be chosen on its own.
    pub(super) fn with_number(&self, part: u64, number: &str) -> R<Vec<u64>> {
        let Some(&at) = self.index.get(&part) else { return Ok(vec![]) };
        let mut out = vec![];
        for (i, t) in self.items.iter().enumerate().filter(|(_, t)| matches!(t.kind, KB_ITEM_PAD | KB_ITEM_PIN) && t.parent as usize == at as usize) {
            if self.text_at(t.name_off, t.name_len)? == number {
                out.extend(self.pieces.of.get(i).filter(|id| **id != 0));
            }
        }
        Ok(out)
    }
}

#[test]
#[ignore = "requires KICAD_TEST_BOARD, its schematic and the real Blood library"]
fn pads_and_pins_are_found_by_uuid_and_number() {
    let board = std::path::PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap());
    let on_unit = |root: &sexpr::Sexpr, symbol: &sexpr::Sexpr, number: &str| {
        let name = symbol.get("lib_name").or(symbol.get("lib_id")).unwrap().arg(0);
        let unit = symbol.get("unit").map_or("1".into(), |u| u.arg(0));
        let drawn = root.get("lib_symbols").unwrap().all("symbol").find(|s| s.arg(0) == name).unwrap();
        drawn.all("symbol").any(|part| {
            let name = part.arg(0);
            let of = name.rsplitn(3, '_').nth(1).unwrap();
            (of == "0" || of == unit) && part.all("pin").any(|p| p.get("number").is_some_and(|n| n.arg(0) == number))
        })
    };
    for (ext, part, child) in [("kicad_pcb", "footprint", "pad"), ("kicad_sch", "symbol", "pin")] {
        let path = board.with_extension(ext);
        let root = sexpr::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        let mut doc = Document::open(&path).unwrap();
        let (mut seen, mut several) = (0, 0);
        for p in root.all(part) {
            let id = p.get("uuid").unwrap().arg(0);
            let parent = doc.find(&id).unwrap();
            for c in p.all(child).filter(|c| c.get("uuid").is_some()) {
                let (number, uuid) = (c.arg(0), c.get("uuid").unwrap().arg(0));
                if child == "pin" && !on_unit(&root, p, &number) {
                    // The file lists the pins of every unit. Those of another one are not on this symbol.
                    assert!(doc.child(&uuid).is_err());
                    continue;
                }
                let found = doc.child(&uuid).unwrap();
                assert_eq!((found.uuid, &found.number, found.parent), (Some(uuid.clone()), &number, parent));
                // A pin can be chosen on its own and goes by an id of its own. Neither stands for its part.
                match doc.find(&uuid) {
                    Ok(own) => assert!(child == "pin" && own != parent && doc.owner(own).unwrap() == parent),
                    Err(_) => assert_eq!(child, "pad"),
                }
                if child == "pin" {
                    let ids = doc.with_number(parent, &number).unwrap();
                    assert!(ids.iter().any(|&pin| doc.uuid(pin).unwrap() == uuid), "{number}");
                }
                if !number.is_empty() {
                    let again = doc.child(&format!("{id}.{number}")).unwrap();
                    assert_eq!((again.parent, &again.number), (parent, &number));
                }
                seen += 1;
            }
        }
        // All pads of one number, as KiCad selects them.
        for p in root.all(part).filter(|_| ext == "kicad_pcb") {
            let id = doc.find(&p.get("uuid").unwrap().arg(0)).unwrap();
            let numbers: std::collections::BTreeSet<String> = p.all(child).map(|c| c.arg(0)).collect();
            for number in numbers {
                let mut want: Vec<String> = p.all(child).filter(|c| c.arg(0) == number).filter_map(|c| Some(c.get("uuid")?.arg(0))).collect();
                let mut got: Vec<String> = doc.with_number(id, &number).unwrap().into_iter().map(|pad| {
                    assert_eq!(doc.owner(pad).unwrap(), id);
                    doc.uuid(pad).unwrap()
                }).collect();
                want.sort();
                got.sort();
                several += usize::from(want.len() > 1);
                assert_eq!(got, want);
            }
            assert!(doc.with_number(id, "no such").unwrap().is_empty());
        }
        assert!(seen > 0 && doc.child("NOPE1.1").is_err() && doc.child("NOPE1").is_err());
        eprintln!("{ext}: {seen} found, {several} numbers on several pads");
    }
}
