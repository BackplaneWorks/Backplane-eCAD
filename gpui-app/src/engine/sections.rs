//! The parts of a board file that are not items: `general`, `layers` and `setup`.
use super::*;
use crate::editors::sexpr::Sexpr;

/// The engine's fixed id of a section.
pub(super) fn section_id(name: &str) -> R<(u64, u64)> {
    let (mut hi, mut lo) = (0, 0);
    status("section", unsafe { api().kb_section_id(name.as_ptr(), name.len(), &mut hi, &mut lo) })?;
    Ok((hi, lo))
}

/// Laid out as KiCad has it inside a board, so that a comparison shows only what changed.
pub(super) fn as_filed(section: &Sexpr) -> String {
    let file = sexpr::list("kicad_pcb", [section.clone()]).to_file();
    file.trim_start_matches("(kicad_pcb\n\t").trim_end_matches("\n)\n").to_owned()
}

impl Doc {
    pub(super) fn section(&self, name: &str) -> R<Sexpr> {
        let (hi, lo) = section_id(name)?;
        let raw = read(4096, |p, n, r| unsafe { api().kb_item_sexpr(self.h, 0, hi, lo, p, n, r) })?;
        let node = sexpr::parse(&decode_snapshot(raw)?).map_err(|e| format!("The board's {name}: {e}"))?;
        if node.key() == name { Ok(node) } else { Err(format!("The board has no {name} section")) }
    }
    /// All of them in one undo step.
    pub(super) fn put_sections(&mut self, actor: &str, label: &str, sections: &[Sexpr]) -> R<()> {
        for files in sections.iter().filter(|s| s.key() == "embedded_files") {
            // KiCad 8 and older open no file with one. Those that are there can still be taken out one by one.
            let since = if self.kind == KB_DOC_BOARD { 20240706 } else { 20240620 };
            let now = self.section("embedded_files").map_or(0, |s| s.all("file").count());
            if files.all("file").count() > now && (1..since).contains(&self.file_version()?) {
                return Err("A file cannot be embedded in a document of an older format. Use Upgrade File Format first".into());
            }
        }
        let keys = sections.iter().map(|s| section_id(s.key())).collect::<R<_>>()?;
        self.commit_keyed(actor, label, Batch { put: sections.to_vec(), ..Default::default() }, keys, as_filed).map(|_| ())
    }

    /// Until bp.18.8 a large zone, picture or attachment was written on one line, and KiCad opens no file with a line
    /// that is longer than it reads. Such items are laid out anew, in one step that can be undone and has to be saved.
    /// Nothing else changes, or there is an error and no step. Whether there were any.
    pub(super) fn mend_lines(&mut self, actor: &str, path: &Path) -> R<bool> {
        if !matches!(self.kind, KB_DOC_BOARD | KB_DOC_SCHEMATIC) {
            return Ok(false);
        }
        // KiCad 10 and newer read longer ones.
        let limit = if (1..super::fill::NAMED_NETS_SINCE).contains(&self.file_version()?) { 1_000_000 } else { 16_000_000 };
        let long = |text: &[u8], limit: usize| text.split_inclusive(|b| *b == b'\n').any(|l| l.len() > limit);
        if !std::fs::read(path).is_ok_and(|text| long(&text, limit)) {
            return Ok(false);
        }
        let text = self.render()?;
        if !long(&text, limit) {
            // The repair of the nets has laid them out already.
            return Ok(true);
        }
        let before = loose(&text);
        let mut put = vec![];
        for t in self.items.clone().into_iter().filter(|t| t.parent == KB_NONE && t.uuid_hi | t.uuid_lo != 0) {
            let text = self.source(*t)?;
            if long(text.as_bytes(), LONG) {
                put.push(((t.uuid_hi, t.uuid_lo), as_filed(&self.expression(*t)?)));
            }
        }
        if let Ok(files) = self.section("embedded_files") {
            put.push((section_id("embedded_files")?, as_filed(&files)));
        }
        // These have no ids, and would be made again next to a zone that is written.
        let drops: Vec<Sexpr> = self.made_drops()?.into_iter().map(|d| d.1).collect();
        if !drops.is_empty() {
            put.push((section_id("teardrops")?, as_filed(&sexpr::list("teardrops", drops))));
        }
        // First in a copy, as what is undone here could be done again by the person.
        let mut h = 0;
        status("copy", unsafe {
            if self.kind == KB_DOC_BOARD { api().kb_doc_open_bytes_routable(text.as_ptr(), text.len(), &mut h) } else { api().kb_doc_open_bytes(text.as_ptr(), text.len(), &mut h) }
        })?;
        let mut copy = Doc { h, kind: self.kind, folder: self.folder.clone(), project: self.project.clone(), ..Default::default() };
        let after = (|| {
            let mut info = kicad_ffi_Info::default();
            status("info", waited(|| unsafe { api().kb_doc_info(h, &mut info) }))?;
            copy.rev = info.revision;
            copy.lay_out_lines(actor, &put)?;
            copy.render()
        })();
        unsafe { api().kb_doc_close(h) };
        let after = after?;
        if long(&after, limit) {
            return Err("a line stays too long".into());
        }
        if loose(&after) != before {
            return Err("more than the lines would change".into());
        }
        self.lay_out_lines(actor, &put)?;
        self.refresh()?;
        Ok(true)
    }
    fn lay_out_lines(&mut self, actor: &str, put: &[((u64, u64), String)]) -> R<()> {
        let (a, label) = (api(), "Long lines");
        let mut tx = 0;
        status("begin", waited(|| unsafe { a.kb_tx_begin(self.h, actor.as_ptr(), actor.len(), label.as_ptr(), label.len(), &mut tx) }))?;
        let staged = (|| {
            for ((hi, lo), text) in put {
                status("write", waited(|| unsafe { a.kb_tx_put(self.h, tx, *hi, *lo, text.as_ptr(), text.len()) }))?;
            }
            self.stage_drops(tx)?;
            status("commit", waited(|| unsafe { a.kb_tx_commit(self.h, tx, &mut self.rev) }))
        })();
        if staged.is_err() {
            unsafe { a.kb_tx_rollback(self.h, tx) };
        }
        staged
    }
}

/// Keep a footprint's fields and geometry on separate lines when editing
/// just one of them. Leave the fast compact writer for tracks and pours.
pub(super) fn board_item(item: &Sexpr) -> String {
    match item.key() {
        "footprint" | "module" => as_filed(item),
        _ => {
            let text = item.compact();
            // KiCad 9 opens no file with a line of a million characters, which a plane or a picture can have.
            if text.len() > LONG { as_filed(item) } else { text }
        }
    }
}
/// What may stand on one line of a board.
const LONG: usize = 10_000;

/// The items of a file in no order, without the space between their words.
fn loose(text: &[u8]) -> Vec<Vec<u8>> {
    let mut items: Vec<Vec<u8>> = teardrops::children(text)
        .map(|part| {
            let (mut quoted, mut escaped) = (false, false);
            part.iter().copied().filter(|&c| {
                let space = !quoted && c.is_ascii_whitespace();
                if !escaped && c == b'"' {
                    quoted = !quoted;
                }
                escaped = quoted && !escaped && c == b'\\';
                !space
            }).collect()
        })
        .collect();
    items.sort();
    items
}

#[test]
fn a_large_item_is_not_written_on_one_line() {
    let points: String = (0..200_000).map(|i| format!("(xy {i} 1.5)")).collect();
    let data: String = (0..20_000).map(|_| format!("\"{}\" ", "A".repeat(76))).collect();
    for item in [
        format!(r#"(zone (net "GND") (filled_polygon (layer "F.Cu") (pts {points})))"#),
        format!(r#"(image (at 1 1) (layer "F.SilkS") (data {data}))"#),
    ] {
        let item = sexpr::parse(&item).unwrap();
        let text = board_item(&item);
        assert!(text.len() > 1_000_000 && text.lines().all(|l| l.len() < 1000));
        assert_eq!(sexpr::parse(&text).unwrap(), item);
    }
    let small = r#"(zone (net "GND") (layer "F.Cu"))"#;
    assert_eq!(board_item(&sexpr::parse(small).unwrap()), small);
}

#[test]
fn footprint_layout_keeps_field_lines() {
    let item = sexpr::parse(r#"(footprint "A:B" (layer "F.Cu") (property "Reference" "R1" (at 2 1) (layer "F.SilkS")))"#).unwrap();
    let text = board_item(&item);
    assert!(text.contains("\n\t\t(property \"Reference\" \"R1\"\n\t\t\t(at 2 1)"));
    assert_eq!(sexpr::parse(&text).unwrap(), item);
}

#[test]
#[ignore = "KICAD_TEST_BOARD and the Blood engine, in memory only"]
fn footprint_layout_on_board() {
    let path = PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap());
    let mut doc = Document::open(&path).unwrap();
    let before = doc.text().unwrap();
    let tree = sexpr::parse(&before).unwrap();
    let mut parts = Vec::new();
    for mut part in tree.all("footprint").cloned() {
        let Some(at) = part.items_mut().iter_mut()
            .find(|n| n.key() == "property" && n.arg(0) == "Reference")
            .and_then(|n| n.get_mut("at")) else { continue };
        at.items_mut()[1] = sexpr::atom("23.456789");
        parts.push(part);
    }
    assert!(!parts.is_empty());
    doc.rewrite("Move reference fields", &parts).unwrap();
    let after = doc.text().unwrap();
    let mut edits = 0;
    for (old, new) in before.lines().zip(after.lines()) {
        if old == new { continue; }
        assert!(new.trim_start().starts_with("(at 23.456789 "), "unexpected change: {old:?} -> {new:?}");
        edits += 1;
    }
    assert_eq!(after.lines().count(), before.lines().count());
    assert_eq!(edits, parts.len());
    eprintln!("{edits} edited positions");
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == before);
}

/// As an earlier version saved it, with an unnamed teardrop beside. With `KICAD_TEST_NETS` it is left in that folder.
#[test]
#[ignore = "requires the real Blood library"]
fn a_board_with_a_line_too_long_is_mended_when_opened() {
    let keep = std::env::var_os("KICAD_TEST_NETS").map(std::path::PathBuf::from);
    let file = keep.clone().unwrap_or_else(std::env::temp_dir).join(format!("20241229-longline-{}.kicad_pcb", std::process::id()));
    let pours = pours();
    let text = format!(
        r#"(kicad_pcb (version 20241229) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (net 0 "") (net 1 "A  B")
	(segment (start 40 60) (end 45 60) (width 0.2) (layer "F.Cu") (net 1) (uuid "11111111-0000-4000-8000-000000000003"))
	(zone (net 1) (net_name "A  B") (layer "F.Cu") (attr (teardrop (type padvia))) (hatch edge 0.5) (priority 30000) (connect_pads yes (clearance 0)) (min_thickness 0.0254) (fill yes (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts (xy 40 60) (xy 41 60.3) (xy 41 59.7))) (filled_polygon (layer "F.Cu") (pts (xy 40 60) (xy 41 60.3) (xy 41 59.7))))
	(zone (net 1) (net_name "A  B") (layer "B.Cu") (uuid "11111111-0000-4000-8000-000000000004") (hatch edge 0.5) (connect_pads (clearance 0.5)) (min_thickness 0.25) (fill yes (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts (xy 0 50) (xy 90 50) (xy 90 90) (xy 0 90))) {pours}))
"#
    );
    assert!(text.lines().any(|l| l.len() > 1_000_000));
    std::fs::write(&file, &text).unwrap();
    let mut doc = Document::open(&file).unwrap();
    assert!(doc.dirty());
    let notice = doc.take_notice().unwrap();
    assert!(notice.contains("laid out anew"), "{notice}");
    let mut saving = doc.begin_save().unwrap().unwrap();
    saving.write().unwrap();
    doc.finish_save(saving).unwrap();
    let now = std::fs::read_to_string(&file).unwrap();
    assert!(now.lines().all(|l| l.len() < 2000));
    assert!(loose(now.as_bytes()) == loose(text.as_bytes()));
    let mut again = Document::open(&file).unwrap();
    assert!(!again.dirty() && again.take_notice().is_none());
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == text);
    if keep.is_none() {
        std::fs::remove_file(&file).unwrap();
    }
}

/// More than a million characters of filled copper on one line.
#[cfg(test)]
fn pours() -> String {
    (0..14_000)
        .map(|i| {
            let (x, y) = ((i % 140) as f64 * 0.625, 50.5 + (i / 140) as f64 * 0.375);
            format!(r#"(filled_polygon (layer "B.Cu") (pts (xy {x} {y}) (xy {} {y}) (xy {} {}) (xy {x} {})))"#, x + 0.25, x + 0.25, y + 0.25, y + 0.25)
        })
        .collect()
}

#[test]
#[ignore = "requires the native kernel library"]
fn a_line_that_cannot_be_mended_leaves_the_repair_of_the_nets() {
    let file = std::env::temp_dir().join(format!("20241229-stuck-line-{}.kicad_pcb", std::process::id()));
    let word = "W".repeat(1_000_001);
    let label = format!(r#"(gr_text "{word}" (at 50 50) (layer "F.SilkS") (uuid "11111111-0000-4000-8000-000000000005") (effects (font (size 1 1) (thickness 0.15))))"#);
    let pours = pours();
    let zone = format!(r#"(zone (net "GND") (layer "B.Cu") (uuid "11111111-0000-4000-8000-000000000004") (hatch edge 0.5) (connect_pads (clearance 0.5)) (min_thickness 0.25) (fill yes (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts (xy 0 50) (xy 90 50) (xy 90 90) (xy 0 90))) {pours})"#);
    // On one line, laid out already, and a long line that the repair of the nets lays out.
    for (item, mended) in [(label.clone(), false), (as_filed(&sexpr::parse(&label).unwrap()), false), (zone, true)] {
        let text = format!(
            r#"(kicad_pcb (version 20241229) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (net 0 "") (net 1 "GND")
	(segment (start 40 60) (end 45 60) (width 0.2) (layer "F.Cu") (net "GND") (uuid "11111111-0000-4000-8000-000000000003"))
	{item}
)
"#
        );
        std::fs::write(&file, &text).unwrap();
        let mut doc = Document::open(&file).unwrap();
        let notice = doc.take_notice().unwrap();
        assert!(notice.contains("They have one now"), "{notice}");
        assert_eq!(notice.contains("laid out anew"), mended, "{notice}");
        assert_eq!(notice.contains("a line stays too long"), !mended, "{notice}");
        let now = doc.text().unwrap();
        assert!(now.contains("(net 1)") && !now.contains(r#"(net "GND")"#));
        assert_eq!(now.lines().any(|l| l.len() > 1_000_000), !mended);
        assert!(doc.dirty());
        // What was given up cannot be done again.
        assert!(doc.redo().is_err() || doc.text().unwrap() == now);
        assert!(doc.text().unwrap() == now);
        // The repair of the nets is the only step.
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == text);
        assert!(doc.undo().is_err() || doc.text().unwrap() == text);
    }
    std::fs::remove_file(&file).unwrap();
}

#[test]
fn only_the_space_between_words_is_loose() {
    let of = |t: &str| loose(format!("(kicad_pcb {t})").as_bytes());
    assert_eq!(of("(a \"x y\" 1) (b)"), of("(b)\n\t(a\n\t\t\"x y\" 1)"));
    assert_ne!(of("(a \"x y\")"), of("(a \"xy\")"));
    assert_ne!(of(r#"(a "\" b")"#), of(r#"(a "\"b")"#));
    assert_ne!(of("(a 1)"), of("(a 2)"));
}
