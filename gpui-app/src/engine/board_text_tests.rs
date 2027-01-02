use super::*;

/// How long all the text of a real board takes, and that every visible one has its letters.
#[test]
#[ignore = "requires KICAD_TEST_BOARD and the real Blood library"]
fn a_board_has_its_letters() {
    let board = PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap());
    let began = std::time::Instant::now();
    let mut doc = Document::open(&board).unwrap();
    println!("note: opened in {:?}", began.elapsed());
    let scene = doc.scene().unwrap();
    let texts: Vec<_> = scene.items().iter().filter_map(|i| if let Shape::Strokes(l, w, ..) = &i.shape { Some((l, *w)) } else { None }).collect();
    let points: usize = texts.iter().flat_map(|t| t.0.iter()).map(Vec::len).sum();
    println!("note: {} texts, {points} points, {} empty", texts.len(), texts.iter().filter(|t| t.0.is_empty()).count());
    assert!(texts.iter().all(|t| t.1 > 0.));
}

/// A text in a font of the computer: KiCad saved what it looks like, for exactly these words.
#[test]
fn saved_letters_are_used_for_their_own_words() {
    let node = sexpr::parse(r#"(gr_text "Hi" (at 1 1) (render_cache "Hi" 0 (polygon (pts (xy 1 2) (xy 3 4) (xy 5 2)))))"#).unwrap();
    assert_eq!(Doc::outlines(&node, "Hi").unwrap(), [vec![[1., 2.], [3., 4.], [5., 2.]]]);
    assert!(Doc::outlines(&node, "Ho").is_none());
    assert!(Doc::outlines(&sexpr::parse(r#"(gr_text "Hi" (at 1 1))"#).unwrap(), "Hi").is_none());
}

#[test]
fn text_of_a_part_stands_upright() {
    let part = Raw { parent: 0, ..Default::default() };
    let free = Raw { parent: KB_NONE, ..Default::default() };
    for (angle, shown) in [(0., 0.), (90., 90.), (91., -89.), (180., 0.), (270., 90.), (-90., 90.), (315., 315.)] {
        assert_eq!(Doc::upright(part, None, angle), shown, "{angle}");
        assert_eq!(Doc::upright(free, None, angle), angle);
    }
    let own = sexpr::parse("(fp_text user \"A\" (unlocked yes))").unwrap();
    assert_eq!(Doc::upright(part, Some(&own), 180.), 180.);
}

#[test]
fn zero_size_text_skips_stroke_ffi_without_error() {
    let doc = Doc::default();
    let zero = kicad_scene_Prim { x1: 0, y1: 0, ..Default::default() };
    assert!(doc.strokes(&zero, "PIN1", 0.).unwrap().is_empty());
    let zero_w = kicad_scene_Prim { x1: 0, y1: 1_270_000, ..Default::default() };
    assert!(doc.strokes(&zero_w, "PIN1", 0.).unwrap().is_empty());
    std::mem::forget(doc);
}

/// The letters of a sheet or board in fonts of the computer, for comparing them with what KiCad plots.
#[test]
#[ignore = "requires KICAD_TEST_FILE, DejaVu Sans and the real Blood library"]
fn letters_in_fonts_of_the_computer() {
    let file = PathBuf::from(std::env::var_os("KICAD_TEST_FILE").unwrap());
    let began = std::time::Instant::now();
    let mut doc = Document::open(&file).unwrap();
    let scene = doc.scene().unwrap();
    println!("note: opened in {:?}", began.elapsed());
    let mut n = 0;
    for i in scene.items() {
        if let Shape::Polygon(v, w) = &i.shape && *w == 0. && v.len() > 4 {
            let b = i.bounds();
            println!("ring {:.4} {:.4} {:.4} {:.4} {:08x}", b[0], b[1], b[2], b[3], i.color);
            n += 1;
        }
        if let Shape::Strokes(lines, _, _, words) = &i.shape {
            let all = || lines.iter().flatten();
            let side = |k: usize, f: fn(f64, f64) -> f64, from| all().map(|p| p[k]).fold(from, f);
            println!("words {:.4} {:.4} {:.4} {:.4} {words:?}", side(0, f64::min, f64::MAX), side(1, f64::min, f64::MAX), side(0, f64::max, f64::MIN), side(1, f64::max, f64::MIN));
        }
    }
    assert!(n > 0 || std::env::var_os("KICAD_TEST_PLAIN").is_some());
}

/// More texts in one drawing than are kept: all of them stay until the next one, and what that does not use goes.
#[test]
fn letters_of_one_drawing_are_kept_together() {
    let key = |n: i64| Asked { text: n.to_string(), face: "Lato".into(), width: 1, height: 1, angle: 0, spacing: 0, flags: 0, brought: 0 };
    let mut fonts = Fonts::default();
    let put = |fonts: &mut Fonts, all: &[i64]| all.iter().for_each(|n| {
        let now = fonts.drawing;
        fonts.drawn.get_mut().entry(key(*n)).or_default().1 = now;
    });
    put(&mut fonts, &[1, 2, 3]);
    fonts.tidy(2);
    assert_eq!(fonts.drawn.get_mut().len(), 3);
    put(&mut fonts, &[3, 4]);
    fonts.tidy(2);
    let mut left: Vec<_> = fonts.drawn.get_mut().keys().map(|k| k.text.clone()).collect();
    left.sort();
    assert_eq!(left, ["3", "4"]);
}

/// A free text on a sheet is level or runs upwards in KiCad, whatever its file says.
#[test]
fn free_texts_on_a_sheet_are_never_on_their_head() {
    for (filed, drawn) in [(0., 0.), (180., 0.), (90., 90.), (270., 90.), (-90., 90.), (45., 0.), (46., 90.), (316., 0.)] {
        assert_eq!(sheet_angle(filed), drawn, "{filed}");
    }
}

/// A font that the board brings along is there for the first text that is given it, too.
#[test]
fn fonts_of_a_board_are_known_before_a_text_uses_them() {
    let file = std::env::temp_dir().join(format!("kb-fonts-{}.kicad_pcb", std::process::id()));
    let own = "(embedded_files (file (name \"a.ttf\") (type font) (data |AAAA|)))";
    for (body, held) in [(own.to_owned(), true), (format!("(footprint \"x\" {own})"), false), (String::new(), false)] {
        std::fs::write(&file, format!("(kicad_pcb (version 20241229) {body})")).unwrap();
        let fonts = Fonts::of_board(&file);
        assert!(fonts.none);
        assert_eq!(fonts.brought.1.contains("a.ttf"), held, "{body}");
    }
    std::fs::remove_file(&file).unwrap();
}

/// Each cell of a table is in its own font and as the file has it, also one after cells without words.
#[test]
#[ignore = "requires DejaVu Sans and the real Blood library"]
fn a_cell_of_a_table_is_in_its_own_font() {
    let cell = |n: u32, words: &str, [x, y]: [i32; 2], span: &str, face: &str| {
        format!(r#"(table_cell "{words}" (start {x} {y}) (end {} {}) (margins 1 1 1 1) (span {span}) (layer "F.SilkS") (uuid "11111111-0000-4000-8000-{n:012}") (effects (font {face} (size 1 1) (thickness 0.15))))"#, x + 10, y + 5)
    };
    let table = |n: u32, [x, y]: [i32; 2], blank: &str| {
        let own = r#"(face "DejaVu Sans")"#;
        let cells = [
            cell(n + 1, "AB", [x, y], "1 1", ""),
            cell(n + 2, blank, [x + 10, y], "1 1", ""),
            cell(n + 3, "AB", [x, y + 5], "1 1", own),
            cell(n + 4, "hid", [x + 10, y + 5], "0 0", own),
            cell(n + 5, "AB", [x, y + 10], "1 1", ""),
            cell(n + 6, "AB", [x + 10, y + 10], "1 1", own),
        ]
        .join(" ");
        format!(r#"(table (column_count 2) (uuid "22222222-0000-4000-8000-{n:012}") (layer "F.SilkS") (border (external no) (header no)) (separators (rows no) (cols no)) (column_widths 10 10) (row_heights 5 5 5) (cells {cells}))"#)
    };
    let text = format!(
        r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user) (35 "F.Fab" user)) (setup (pad_to_mask_clearance 0))
	{}
	(footprint "L:A" (layer "F.Cu") (uuid "33333333-0000-4000-8000-000000000001") (at 50 50)
		(property "MPN" "" (at 0 0 0) (layer "F.Fab") (hide yes) (uuid "33333333-0000-4000-8000-000000000002") (effects (font (size 1 1) (thickness 0.15))))
		{}))
"#,
        table(100, [10, 10], ""),
        table(200, [0, 0], "${MPN}")
    );
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.kicad_pcb");
    fs::write(&file, text).unwrap();
    let scene = Document::open(&file).unwrap().scene().unwrap();
    for [x, y] in [[10., 10.], [50., 50.]] {
        let drawn = |dx: f64, dy: f64| {
            let mut kinds: Vec<_> = scene.items().iter().filter(|i| {
                let b = i.bounds();
                b[0] >= x + dx && b[2] <= x + dx + 10. && b[1] >= y + dy && b[3] <= y + dy + 5.
            }).filter_map(|i| match &i.shape { Shape::Strokes(..) => Some("strokes"), Shape::Polygon(..) => Some("font"), _ => None }).collect();
            kinds.dedup();
            kinds
        };
        let all: Vec<_> = [[0., 0.], [0., 5.], [0., 10.], [10., 10.]].iter().map(|[a, b]| drawn(*a, *b)).collect();
        assert_eq!(all, [["strokes"], ["font"], ["strokes"], ["font"]], "the table at {x}, {y}");
    }
}

/// The same on a sheet, and with words that start on the edge between two cells.
#[test]
#[ignore = "requires DejaVu Sans and the real Blood library"]
fn a_cell_of_a_table_on_a_sheet_is_in_its_own_font() {
    let cell = |n: u32, [x, y]: [f64; 2], angle: u32, margin: u32, face: &str| {
        format!(r#"(table_cell "AB" (exclude_from_sim no) (at {x} {y} {angle}) (size 12.7 7.62) (margins {margin} {margin} {margin} {margin}) (span 1 1) (fill (type none)) (effects (font {face} (size 1.27 1.27)) (justify left top)) (uuid "11111111-0000-4000-8000-{n:012}"))"#)
    };
    let own = r#"(face "DejaVu Sans")"#;
    for (angle, margin) in [(0, 1), (0, 0), (90, 1), (90, 0)] {
        let cells = [cell(1, [25.4, 25.4], angle, margin, ""), cell(2, [38.1, 25.4], angle, margin, own), cell(3, [25.4, 33.02], angle, margin, own), cell(4, [38.1, 33.02], angle, margin, "")].join(" ");
        let text = format!(
            r#"(kicad_sch (version 20260206) (generator "eeschema") (generator_version "10.0") (uuid "11111111-0000-4000-8000-0000000000ff") (paper "A4") (lib_symbols)
	(table (column_count 2) (border (external no) (header no)) (separators (rows no) (cols no)) (column_widths 12.7 12.7) (row_heights 7.62 7.62) (uuid "22222222-0000-4000-8000-000000000001") (cells {cells}))
	(sheet_instances (path "/" (page "1"))))
"#
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.kicad_sch");
        fs::write(&file, text).unwrap();
        let scene = Document::open(&file).unwrap().scene().unwrap();
        let drawn = |x: f64, y: f64| {
            let inside = |i: &&Item| {
                let b = i.bounds();
                let middle = [(b[0] + b[2]) / 2., (b[1] + b[3]) / 2.];
                middle[0] > x && middle[0] < x + 12.7 && middle[1] > y && middle[1] < y + 7.62
            };
            let mut kinds: Vec<_> = scene.items().iter().filter(inside).filter_map(|i| match &i.shape { Shape::Strokes(..) => Some("strokes"), Shape::Polygon(..) => Some("font"), _ => None }).collect();
            kinds.dedup();
            kinds
        };
        let all = [drawn(25.4, 25.4), drawn(38.1, 25.4), drawn(25.4, 33.02), drawn(38.1, 33.02)];
        assert_eq!(all, [["strokes"], ["font"], ["font"], ["strokes"]], "turned by {angle}, margin {margin}");
    }
}
