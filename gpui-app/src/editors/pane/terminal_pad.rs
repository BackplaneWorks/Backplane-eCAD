//! The two pads that a net chain runs between: a selected pad is made one of them. KiCad has this in the menu of a pad
//! (`REPLACE_TERMINAL_PAD_MENU`), where it works on the chain that is highlighted, only in place of a pad that is there
//! already, and cannot be undone. Here none of that is so.
use super::*;
use crate::editors::sexpr::{list, quote, Sexpr};

/// The nets of a chain.
fn members(chain: &Sexpr) -> Vec<String> {
    let of = |n: &Sexpr| match n.key() {
        "net" => Some(n.arg(0)),
        "member" => n.get("net").map(|n| n.arg(0)),
        _ => None,
    };
    chain.get("members").map(|m| m.items().iter().filter_map(of).collect()).unwrap_or_default()
}

/// Makes `pad` on `net` an end of its chain, and gives the chain's name and which end it became. The pad that was
/// the other end takes the place of the one that goes.
fn put(chains: &mut Sexpr, net: &str, pad: &str, second: bool) -> Result<(String, bool), String> {
    let Sexpr::List(all) = chains else { return Err("This board has no net chains".into()) };
    let chain = all.iter_mut().find(|c| c.key() == "net_chain" && members(c).iter().any(|n| n == net));
    let chain = chain.ok_or_else(|| format!("{} is in no net chain", crate::engine::net_shown(net)))?;
    let name = chain.get("name").map(|n| n.arg(0)).unwrap_or_default();
    let mut ends: Vec<String> = chain.all("terminal_pad").map(|p| p.arg(0)).take(2).collect();
    let at = usize::from(second).min(ends.len());
    if ends.get(at).is_some_and(|p| p.eq_ignore_ascii_case(pad)) {
        return Err(format!("This pad is terminal {} of {name} already", if second { "B" } else { "A" }));
    }
    match ends.iter().position(|p| p.eq_ignore_ascii_case(pad)) {
        Some(other) if at < ends.len() => ends.swap(at, other),
        Some(_) => return Err(format!("This pad is terminal A of {name}, which has no other. Set another pad as A first")),
        None if at < ends.len() => ends[at] = pad.to_owned(),
        None => ends.push(pad.to_owned()),
    }
    if let Sexpr::List(parts) = chain {
        parts.retain(|p| p.key() != "terminal_pad");
        parts.extend(ends.iter().map(|p| list("terminal_pad", [quote(p)])));
    }
    Ok((name, at == 1))
}

impl KicadBloodPane {
    pub(super) fn set_terminal_pad(&mut self, second: bool) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("This works on a board".into());
        }
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        let picked = &sheet.tools.selection;
        let id = match picked.iter().next() {
            Some(&id) if picked.len() == 1 && sheet.doc.kind(id)?.0 == "pad" => id,
            _ => return Err("Select one pad of a net chain first".into()),
        };
        let net = sheet.doc.properties(id)?.into_iter().find(|p| p.0 == "Net").map(|p| p.1).filter(|n| !n.is_empty());
        let net = net.ok_or("This pad has no net")?;
        let mut chains = sheet.doc.section("net_chains").map_err(|_| "This board has no net chains")?;
        let (name, second) = put(&mut chains, &net, &sheet.doc.uuid(id)?, second)?;
        sheet.doc.put_sections("Set terminal pad", &[chains])?;
        self.message = Some(format!("Terminal {} of {name} set", if second { "B" } else { "A" }));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;
    use core::prelude::v1::test;

    #[test]
    fn a_pad_takes_the_place_of_an_end_of_its_chain() {
        let mut s = parse(r#"(net_chains (net_chain (name "C") (members (net "A") (net "B")) (color 1 2 3)) (net_chain (name "D") (members (member (net "X"))) (terminal_pad "p1") (terminal_pad "p2")))"#).unwrap();
        let ends = |s: &Sexpr, k: usize| -> Vec<String> { s.all("net_chain").nth(k).unwrap().all("terminal_pad").map(|p| p.arg(0)).collect() };
        // The first one is A, whatever was asked for: a file can hold no B alone.
        assert_eq!(put(&mut s, "B", "q1", true), Ok(("C".into(), false)));
        assert!(put(&mut s, "A", "q1", true).unwrap_err().contains("no other"));
        assert_eq!(put(&mut s, "A", "q2", true), Ok(("C".into(), true)));
        assert_eq!(ends(&s, 0), ["q1", "q2"]);
        assert_eq!(put(&mut s, "A", "q3", false), Ok(("C".into(), false)));
        assert_eq!(ends(&s, 0), ["q3", "q2"]);
        assert!(s.all("net_chain").next().unwrap().get("color").is_some());
        // They change places rather than both being the same pad.
        assert_eq!(put(&mut s, "X", "P2", false), Ok(("D".into(), false)));
        assert_eq!(ends(&s, 1), ["p2", "p1"]);
        assert!(put(&mut s, "X", "p2", false).unwrap_err().contains("already"));
        assert!(put(&mut s, "Z", "p2", false).unwrap_err().contains("no net chain"));
    }

    #[test]
    #[ignore = "requires the real Blood library"]
    fn a_terminal_pad_is_set_saved_and_undone_real_engine() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.kicad_pcb");
        let pad = |k: u32, n: &str| format!(r#"(footprint "R" (layer "F.Cu") (uuid "00000000-0000-4000-8000-00000000000{k}") (at {k}0 10) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "{n}") (uuid "00000000-0000-4000-8000-0000000000a{k}")))"#);
        let text = format!(r#"(kicad_pcb (version 20260603) (generator "t") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal)) (net "A") (net "B") {}{}{}(net_chains (net_chain (name "C") (members (net "A") (net "B")))))"#, pad(1, "A"), pad(2, "B"), pad(3, "B"));
        std::fs::write(&path, text).unwrap();
        let mut doc = Document::open(&path).unwrap();
        let before = doc.text().unwrap();
        let mut set = |doc: &mut Document, k: u32, second| {
            let mut chains = doc.section("net_chains").unwrap();
            let pad = format!("00000000-0000-4000-8000-0000000000a{k}");
            put(&mut chains, if k == 1 { "A" } else { "B" }, &pad, second).unwrap();
            doc.put_sections("Set terminal pad", &[chains]).unwrap();
        };
        set(&mut doc, 1, false);
        set(&mut doc, 2, true);
        set(&mut doc, 3, true);
        doc.save().unwrap();
        let saved = parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let ends: Vec<String> = saved.get("net_chains").unwrap().get("net_chain").unwrap().all("terminal_pad").map(|p| p.arg(0)).collect();
        assert!(ends.len() == 2 && ends[0].ends_with("a1") && ends[1].ends_with("a3"), "{ends:?}");
        for _ in 0..3 {
            doc.undo().unwrap();
        }
        assert_eq!(doc.text().unwrap(), before);
    }
}
