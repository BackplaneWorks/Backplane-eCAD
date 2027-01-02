//! A few items of a board as a small board of their own, for questions to Blood that only depend on what is near:
//! it goes through a whole board for each, which on a large one takes far longer than the answer.
use super::*;
use crate::editors::sexpr::quote;
use std::collections::BTreeMap;
use std::sync::Arc;

/// What is asked about stands in here as on the board: with its rules, layers and nets, and its UUIDs.
pub(in crate::engine::blood) struct Excerpt {
    pub(in crate::engine::blood) doc: Doc,
}
impl Drop for Excerpt {
    fn drop(&mut self) {
        unsafe {
            api().kb_doc_close(self.doc.h);
        }
    }
}

/// A place in nanometres.
pub(in crate::engine::blood) type Area = [i64; 4];
pub(in crate::engine::blood) fn area_of(t: &Raw, more: i64) -> Area {
    [t.x0.min(t.x1) - more, t.y0.min(t.y1) - more, t.x0.max(t.x1) + more, t.y0.max(t.y1) + more]
}
pub(in crate::engine::blood) fn meet(a: &Area, b: &Area) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// The nets that an item of an older board names by number, as it is written: `(net 5)` or `(net 5 "GND")`.
pub(in crate::engine::blood) fn net_codes(source: &str) -> Vec<(u32, Option<String>)> {
    source.match_indices("(net ").filter_map(|(i, key)| {
        let rest = &source[i + key.len()..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let code = rest[..digits].parse().ok()?;
        let rest = rest[digits..].trim_start();
        if rest.starts_with(')') {
            return Some((code, None));
        }
        let (mut escaped, mut end) = (false, None);
        for (k, c) in rest.bytes().enumerate().skip(1) {
            match c {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => { end = Some(k); break }
                _ => {}
            }
        }
        let name = rest.starts_with('"').then_some(()).and(end).map(|end| sexpr::Sexpr::Atom(rest[..=end].into()).text())?;
        Some((code, Some(name)))
    }).collect()
}

/// A footprint without its drawings and texts on layers that have no copper and no edge, and without its 3D models.
/// Unless there are rules, which may ask for them, its `fields` are left out too.
fn bare_part(source: &str, fields: bool) -> String {
    let drawn = |part: &str| {
        let key = part[1..].split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next().unwrap_or_default();
        let spare = matches!(key, "fp_line" | "fp_arc" | "fp_circle" | "fp_rect" | "fp_poly" | "fp_curve" | "fp_text" | "fp_text_box");
        key == "model" || !fields && matches!(key, "property" | "descr" | "tags" | "path" | "sheetname" | "sheetfile") || spare && !["Cu", "Edge.Cuts", "Margin"].iter().any(|l| part.contains(l))
    };
    let (mut out, mut kept) = (String::with_capacity(source.len()), 0);
    let (mut depth, mut quoted, mut escaped, mut from) = (0usize, false, false, 0);
    for (i, c) in source.bytes().enumerate() {
        match c {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            _ if quoted => {}
            b'(' => {
                depth += 1;
                if depth == 2 { from = i }
            }
            b')' => {
                if depth == 2 && drawn(&source[from..=i]) {
                    out.push_str(&source[kept..from]);
                    kept = i + 1;
                }
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    out.push_str(&source[kept..]);
    out
}

impl Doc {
    /// Which of the items may matter to new copper in these places: what has copper or a hole there, and the board's edge.
    /// `layer` leaves out the tracks on all others.
    pub(in crate::engine::blood) fn near(&self, places: &[Area], layer: Option<i32>) -> Vec<bool> {
        let whole = places.iter().copied().reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
        let Some(whole) = whole else { return vec![false; self.items.len()] };
        // Whether an item on this layer could be in the way.
        let plain: Vec<i32> = self.layers.iter().filter(|l| !l.copper && !matches!(l.name.as_str(), "Edge.Cuts" | "Margin")).map(|l| l.id).collect();
        self.items.iter().map(|t| {
            let fits = match t.kind {
                KB_ITEM_FOOTPRINT | KB_ITEM_PAD | KB_ITEM_VIA | KB_ITEM_ZONE => true,
                KB_ITEM_TRACK => layer.is_none_or(|l| l == t.layer),
                KB_ITEM_GRAPHIC | KB_ITEM_TEXT | KB_ITEM_DIMENSION => !plain.contains(&t.layer),
                _ => false,
            };
            let at = area_of(t, 0);
            fits && meet(&at, &whole) && places.iter().any(|p| meet(&at, p))
        }).collect()
    }

    /// The items at these places of the list with the sections of the board that rules are read from. Zones that are
    /// poured come only when `pours`, and without their copper. `more` are items that the list does not have.
    pub(in crate::engine::blood) fn excerpt(&self, keep: &[bool], pours: bool, more: &[String]) -> R<Excerpt> {
        let mut whole = vec![false; self.items.len()];
        for (i, _) in keep.iter().enumerate().filter(|k| *k.1) {
            let mut i = i;
            while self.items[i].parent != KB_NONE {
                i = self.items.get(self.items[i].parent as usize).map(|_| self.items[i].parent as usize).ok_or("Invalid parent")?;
            }
            whole[i] = true;
        }
        let version = self.file_version()?;
        let dru = self.rules.texts().1;
        let mut nets: BTreeMap<u32, String> = BTreeMap::new();
        let mut body = String::new();
        let mut seen = std::collections::HashSet::new();
        for (t, _) in self.items.iter().zip(&whole).filter(|(_, keep)| **keep) {
            if t.kind == KB_ITEM_ZONE && t.net_len > 0 && !pours {
                continue;
            }
            let first = seen.insert((t.uuid_hi, t.uuid_lo));
            if (t.uuid_hi | t.uuid_lo) == 0 || !first {
                // A zone stands in the list for each of its layers.
                if t.kind == KB_ITEM_ZONE && !first && (t.uuid_hi | t.uuid_lo) != 0 { continue }
                // Blood gives an item by its UUID.
                return Err("An item without a UUID of its own".into());
            }
            let mut text = self.source(*t)?;
            if t.kind == KB_ITEM_ZONE {
                if !pours && !text.contains("(keepout") {
                    continue;
                }
                text = figures::without_fills(&text);
            }
            // The rules may ask for its courtyard.
            if t.kind == KB_ITEM_FOOTPRINT && !dru.contains("ourtyard") {
                text = bare_part(&text, !dru.trim().is_empty());
            }
            let own = self.text_at(t.net_off, t.net_len)?;
            for (code, name) in net_codes(&text) {
                nets.entry(code).or_insert_with(|| name.unwrap_or_else(|| own.to_owned()));
            }
            body.push_str(&text);
            body.push('\n');
        }
        for text in more {
            body.push_str(text);
            body.push('\n');
        }
        let mut out = format!("(kicad_pcb (version {version}) (generator \"pcbnew\")\n");
        for name in ["general", "layers", "setup"] {
            out.push_str(&self.section(name)?.compact());
            out.push('\n');
        }
        if !nets.is_empty() {
            nets.insert(0, String::new());
        }
        for (code, name) in &nets {
            out.push_str(&format!("(net {code} {})\n", quote(name).compact()));
        }
        out.push_str(&body);
        out.push(')');
        let mut h = 0;
        status("read an excerpt", unsafe { api().kb_doc_open_bytes(out.as_ptr(), out.len(), &mut h) })?;
        let mut small = Excerpt { doc: Doc { h, kind: self.kind, project: self.project.clone(), folder: self.folder.clone(), ..Doc::default() } };
        small.doc.rev = small.doc.changes(0, 1)?["revision"].as_u64().ok_or("Missing revision")?;
        small.doc.layers = self.layers.clone();
        Ok(small)
    }

    /// What tells this board from any other, for as long as it is open.
    pub(in crate::engine::blood) fn whose(&self) -> Option<std::sync::Weak<Open>> {
        self.open.as_ref().map(|o| Arc::downgrade(&o.open))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nets_are_read_with_their_numbers() {
        assert_eq!(net_codes("(segment (width 0.2) (net 5) (uuid \"a\"))"), [(5, None)]);
        assert_eq!(net_codes(r#"(footprint (pad "1" (net 5 "A)\"(")) (pad "2" (net 12 "")) (pad "3"))"#), [(5, Some("A)\"(".into())), (12, Some(String::new()))]);
        assert!(net_codes(r#"(via (net "GND") (net_name "x") (net_tie 4))"#).is_empty());
    }

    #[test]
    fn a_part_keeps_what_is_in_the_way_of_copper() {
        let part = r#"(footprint "a" (layer "F.Cu") (property "Reference" "(fp_line") (fp_line (start 0 0) (layer "F.SilkS")) (fp_line (start 1 1) (layer "F.Cu"))
            (fp_rect (layers "*.Cu" "F.Mask")) (fp_text user "\")" (layer "F.Fab")) (fp_arc (layer "Edge.Cuts")) (pad "1" smd (layers "F.Cu") (net 1 "A")) (model "x.step" (at (xyz 0 0 0))) (zone (keepout)))"#;
        let got = sexpr::parse(&bare_part(part, true)).unwrap();
        let keys: Vec<_> = got.items().iter().skip(2).map(|n| n.key().to_owned()).collect();
        assert_eq!(keys, ["layer", "property", "fp_line", "fp_rect", "fp_arc", "pad", "zone"]);
        assert!(sexpr::parse(&bare_part(part, false)).unwrap().get("property").is_none());
        assert_eq!(got.get("fp_line").unwrap().get("layer").unwrap().arg(0), "F.Cu");
    }

    #[test]
    fn places_meet_when_they_touch() {
        let t = Raw { x0: 10, y0: 10, x1: 20, y1: 20, ..Raw::default() };
        assert_eq!(area_of(&t, 2), [8, 8, 22, 22]);
        assert!(meet(&area_of(&t, 0), &[20, 20, 30, 30]) && !meet(&area_of(&t, 0), &[21, 10, 30, 20]));
    }
}
