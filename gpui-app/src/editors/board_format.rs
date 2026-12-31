//! What is taken from one board to another, in the format of the board it goes on. KiCad reads some things by the
//! number at the head of the file, such as how thick bold letters are, so the text alone does not say what they are.
//! `blood-kicad-cli` changes the format, as KiCad does when it saves a board.
use super::multiboard::require_blood_cli;
use super::sexpr::{self, Sexpr, atom, list, quote};
use std::{path::Path, process::Command};

/// The versions from which KiCad reads something else in the same words (`m_requiredVersion` in its reader).
const TURNS: [i64; 16] = [
    20200826, 20210606, 20211015, 20220427, 20230517, 20230620, 20230825, 20240202, 20240706, 20250210, 20250228, 20250927,
    20260513, 20260616, 20260623, 20260826,
];
pub const NOW: i64 = 20261031;
/// The same for schematics.
pub const SHEET_NOW: i64 = 20261130;
/// What the releases write into schematics, from the newest.
const SHEETS: [(&str, i64); 2] = [("10.0", 20260306), ("9.0", 20250114)];
/// A sheet of an older one is changed before it goes on another.
const SHEET_READ: i64 = 20231120;
#[cfg(test)]
const NINE_SHEET: i64 = SHEETS[1].1;
const TEN: i64 = 20260206;
const NINE: i64 = 20241229;
/// Geometric constraints are written from here on.
const CONSTRAINED: i64 = 20260624;

fn era(version: i64) -> usize {
    TURNS.iter().filter(|t| **t <= version).count()
}
/// The version of a board, of a schematic, or of a footprint that KiCad copied alone. It is near the start, so that not all is read.
pub fn version_of(text: &str) -> Option<i64> {
    let b = text.trim_start().as_bytes();
    /// The word that a list starts with, and where it ends.
    fn word(b: &[u8], from: usize) -> (&[u8], usize) {
        let start = from + b[from..].iter().take_while(|c| c.is_ascii_whitespace()).count();
        let end = start + b[start..].iter().take_while(|c| !c.is_ascii_whitespace() && !matches!(c, b'(' | b')' | b'"')).count();
        (&b[start..end], end)
    }
    let (mut i, mut depth) = (0, 0);
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'(' => {
                depth += 1;
                let (key, end) = word(b, i + 1);
                if depth == 1 && !matches!(key, b"kicad_pcb" | b"footprint" | b"kicad_sch") {
                    return None;
                }
                if depth == 2 && key == b"version" {
                    let rest = std::str::from_utf8(b.get(end..)?.split(|c| *c == b')').next()?).ok()?;
                    return rest.trim().parse().ok();
                }
            }
            b')' if depth <= 1 => return None,
            b')' => depth -= 1,
            _ if depth == 0 => return None,
            _ => {}
        }
        i += 1;
    }
    None
}
/// Footprints have their own.
fn constrained(tree: &Sexpr) -> bool {
    tree.get("constraint").is_some() || tree.all("footprint").any(constrained)
}
/// A footprint that was copied alone, on a board of its version. That is what the program changes.
fn on_a_board(mut footprint: Sexpr) -> Sexpr {
    const HEAD: [&str; 3] = ["version", "generator", "generator_version"];
    let mut all: Vec<Sexpr> = HEAD.iter().filter_map(|k| footprint.get(k).cloned()).collect();
    footprint.items_mut().retain(|c| !HEAD.contains(&c.key()));
    let layer = |n: &str, name: &str, kind: &str| list(n, [quote(name), atom(kind)]);
    all.push(list("layers", [layer("0", "F.Cu", "signal"), layer("2", "B.Cu", "signal")]));
    // Older pads have the number and the name of their net, and the board has to list it.
    let mut nets: Vec<Sexpr> = footprint.all("pad").filter_map(|p| p.get("net")).filter(|n| n.items().len() == 3).cloned().collect();
    nets.sort_by_key(|n| n.arg(0));
    nets.dedup_by_key(|n| n.arg(0));
    all.extend(nets);
    all.push(footprint);
    list("kicad_pcb", all)
}

/// How a board of one version becomes one that means the same in another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    AsItIs,
    Up,
    Down(&'static str),
    None,
}
fn way(from: i64, to: i64) -> Way {
    match era(to) {
        e if e == era(from) => Way::AsItIs,
        e if e == era(NOW) => Way::Up,
        e if e == era(TEN) => Way::Down("10.0"),
        e if e == era(NINE) => Way::Down("9.0"),
        _ => Way::None,
    }
}

/// The board in `text`, for one of version `to`. The second is whether that is an older one, which may hold less.
pub fn fitted(text: String, to: i64) -> Result<(String, bool), String> {
    let Some(from) = version_of(&text) else { return Ok((text, false)) };
    let target = match way(from, to) {
        Way::AsItIs => return Ok((text, false)),
        Way::None => return Err("The two boards are in different formats. Save this one in KiCad first".into()),
        Way::Up => None,
        Way::Down(target) => Some(target),
    };
    let tree = sexpr::parse(&text).map_err(|e| e.to_string())?;
    if target.is_some() && to < CONSTRAINED && constrained(&tree) {
        return Err("There are geometric constraints in it, which this board's older format cannot hold. Use Upgrade File Format on this board first".into());
    }
    let text = if tree.key() == "footprint" { on_a_board(tree).to_file() } else { text };
    let text = changed(&text, target)?;
    match version_of(&text) {
        Some(got) if era(got) == era(to) => Ok((text, target.is_some_and(|_| from > to))),
        _ => Err("The board could not be changed to the format of this one".into()),
    }
}
/// The sheet in `text`, for a schematic of version `to`: one from before KiCad 8, or newer than `to`.
pub fn sheet_fitted(text: String, to: i64) -> Result<String, String> {
    let Some(from) = version_of(&text) else { return Ok(text) };
    if (SHEET_READ..=to).contains(&from) {
        return Ok(text);
    }
    if to >= SHEET_NOW {
        return if from < to { changed(&text, None) } else { Err("This sheet is from a KiCad newer than this program knows".into()) };
    }
    match SHEETS.iter().find(|s| s.1 <= to) {
        Some((release, _)) => changed(&text, Some(release)),
        None => Err("The sheets are in different formats. Use Upgrade File Format on this one first".into()),
    }
}
/// The newest format of what is in `text`.
fn newest(text: &str) -> i64 {
    if is_sheet(text) { SHEET_NOW } else { NOW }
}
fn is_sheet(text: &str) -> bool {
    text.trim_start().starts_with("(kicad_sch")
}
/// The board or the sheet as the newest KiCad saves it.
pub fn upgraded(text: &str) -> Result<String, String> {
    let made = changed(text, None)?;
    if version_of(&made) == Some(newest(text)) { Ok(made) } else { Err("The file could not be changed to the newest format".into()) }
}
/// The board or the sheet in the format of a release, or in the newest one.
fn changed(text: &str, target: Option<&str>) -> Result<String, String> {
    let (what, end) = if is_sheet(text) { ("sch", "kicad_sch") } else { ("pcb", "kicad_pcb") };
    let cli = require_blood_cli().map_err(|e| format!("The format of the file cannot be changed: {e}"))?;
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let (file, mut made) = (dir.path().join(format!("file.{end}")), dir.path().join(format!("made.{end}")));
    std::fs::write(&file, text).map_err(|e| e.to_string())?;
    let done = match target {
        None => run(&cli, &[what.as_ref(), "upgrade".as_ref(), "--force".as_ref(), file.as_os_str()]).map(|_| &file),
        Some(target) => {
            run(&cli, &[what.as_ref(), "downgrade".as_ref(), file.as_os_str(), "--target".as_ref(), target.as_ref(), "--force".as_ref(), "-o".as_ref(), made.as_os_str()])?;
            // A schematic comes with its sheets, in a folder.
            if made.is_dir() { made.push(format!("file.{end}")) }
            Ok(&made)
        }
    }?;
    std::fs::read_to_string(done).map_err(|e| format!("The changed file cannot be read: {e}"))
}
fn run(cli: &Path, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let mut run = Command::new(cli);
    run.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        run.creation_flags(0x0800_0000);
    }
    let out = run.output().map_err(|e| format!("Cannot run {}: {e}", cli.display()))?;
    if out.status.success() {
        return Ok(());
    }
    let said = [out.stderr, out.stdout].map(|b| String::from_utf8_lossy(&b).trim().to_owned());
    Err(format!("Its format could not be changed: {}", said.iter().flat_map(|s| s.lines()).find(|l| !l.trim().is_empty()).unwrap_or("no reason was given")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    const BOLD: &str = r#"(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user)) (gr_text "B" (at 5 6 0) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000700") (effects (font (size 1 1) (thickness PEN) (bold yes)))))"#;
    fn bold(version: i64, pen: &str) -> String {
        format!("(kicad_pcb (version {version}) (generator \"t\") {}", BOLD.replace("PEN", pen))
    }

    #[test]
    fn only_versions_that_read_differently_are_changed() {
        assert_eq!(way(TEN, TEN), Way::AsItIs);
        assert_eq!(way(20251028, TEN), Way::AsItIs);
        assert_eq!(way(20261017, NOW), Way::AsItIs);
        assert_eq!(way(NINE, NOW), Way::Up);
        assert_eq!(way(NINE, TEN), Way::Down("10.0"));
        assert_eq!(way(NOW, TEN), Way::Down("10.0"));
        assert_eq!(way(TEN, NINE), Way::Down("9.0"));
        // A version between two releases has no way to it.
        assert_eq!(way(TEN, 20260620), Way::None);
    }
    #[test]
    fn the_version_is_read_from_the_head() {
        assert_eq!(version_of(&bold(NINE, "0.3")), Some(NINE));
        assert_eq!(version_of("(kicad_pcb (version 5))"), Some(5));
        assert_eq!(version_of("(footprint \"A\" (version 20241229))"), Some(NINE));
        assert_eq!(version_of("(segment (start 0 0) (version 5))"), None);
        assert_eq!(version_of(&format!("(kicad_pcb (generator \"{}\") (version 5))", "ü".repeat(400))), Some(5));
        // Neither the length of a name nor what it says matters.
        assert_eq!(version_of(&format!("(footprint \"{}\" (version 7) (layer \"F.Cu\"))", "n".repeat(900))), Some(7));
        assert_eq!(version_of(r#"(footprint "X (version 20260206) \" (" (version 20261031))"#), Some(NOW));
        assert_eq!(version_of(r#"(kicad_pcb (title_block (version 3)) (version 8))"#), Some(8));
        assert_eq!(version_of("\n( kicad_pcb\t(\r\n version\n 20261031 ) )"), Some(NOW));
        for none in ["", "(kicad_pcb", "(kicad_pcb)", "(kicad_pcb (version x))", "(kicad_pcb (version", "(kicad_pcb \"a\\", "(kicad_sym (version 5))", "kicad_pcb (version 5)"] {
            assert_eq!(version_of(none), None, "{none}");
        }
    }
    #[test]
    fn what_is_the_same_needs_no_program() {
        assert_eq!(fitted(bold(TEN, "0.3"), TEN), Ok((bold(TEN, "0.3"), false)));
        let held = bold(NOW, "0.3").replace("(gr_text", "(constraint (type parallel)) (gr_text");
        assert!(fitted(held, TEN).unwrap_err().contains("geometric constraints"));
        // Those of a footprint are lost as well, copied alone or not.
        let one = format!("(footprint \"X\" (version {NOW}) (constraint (type parallel)))");
        let on = format!("(kicad_pcb (version {NOW}) (footprint \"X\" (constraint (type parallel))))");
        for text in [one, on] {
            assert!(fitted(text, TEN).unwrap_err().contains("geometric constraints"));
        }
        // Letters that say so are none.
        let said = bold(NOW, "0.3").replacen("\"B\"", "\"(constraint)\"", 1);
        assert!(!fitted(said, TEN).is_err_and(|e| e.contains("geometric constraints")));
    }
    /// The stroke of bold letters is 1.6 times the number from 20260826 on, and the number itself before.
    #[test]
    #[ignore = "requires KICAD_BLOOD_CLI"]
    fn sheets_are_changed_for_one_another() {
        let sheet = |version: i64| format!(r#"(kicad_sch (version {version}) (generator "eeschema") (uuid "00000000-0000-4000-8000-000000000001") (paper "A4") (lib_symbols) (label "NET" (at 50 50 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "00000000-0000-4000-8000-000000000002")) (sheet_instances (path "/" (page "1"))))"#);
        for (from, to, got) in [(20230121, NINE_SHEET, NINE_SHEET), (20211123, 20260306, 20260306), (20230121, SHEET_NOW, SHEET_NOW), (SHEET_NOW, 20260306, 20260306), (SHEET_NOW, NINE_SHEET, NINE_SHEET), (20260306, 20260306, 20260306), (NINE_SHEET, SHEET_NOW, NINE_SHEET)] {
            let text = sheet_fitted(sheet(from), to).unwrap_or_else(|e| panic!("{from} for {to}: {e}"));
            assert!(version_of(&text) == Some(got) && text.contains("\"NET\""), "{from} for {to}: {text}");
        }
        assert!(sheet_fitted(sheet(SHEET_NOW), 20231120).unwrap_err().contains("Upgrade File Format"));
        assert!(sheet_fitted(sheet(SHEET_NOW + 1), SHEET_NOW).is_err());
        assert_eq!(version_of(&upgraded(&sheet(20230121)).unwrap()), Some(SHEET_NOW));
        assert_eq!(version_of(&upgraded(&bold(NINE, "0.3")).unwrap()), Some(NOW));
    }
    /// From KiCad 5 on: what is appended to a board needs no visit to an old KiCad.
    #[test]
    #[ignore = "requires KICAD_BLOOD_CLI"]
    fn very_old_boards_are_changed_too() {
        let old = r#"(kicad_pcb (version 20171130) (host pcbnew "5.1") (general (thickness 1.6)) (page A4) (layers (0 F.Cu signal) (31 B.Cu signal) (44 Edge.Cuts user)) (net 0 "") (net 1 GND)
            (module R (layer F.Cu) (tedit 0) (tstamp 0) (at 5 5) (pad 1 smd rect (at 0 0) (size 1 1) (layers F.Cu) (net 1 GND))) (segment (start 0 0) (end 9 0) (width 0.2) (layer F.Cu) (net 1)))"#;
        for to in [NOW, TEN, NINE] {
            let (text, _) = fitted(old.into(), to).unwrap_or_else(|e| panic!("{to}: {e}"));
            let tree = sexpr::parse(&text).unwrap();
            assert!(era(version_of(&text).unwrap()) == era(to) && tree.all("footprint").count() == 1 && tree.all("segment").count() == 1, "{to}: {text}");
        }
    }
    #[test]
    #[ignore = "requires KICAD_BLOOD_CLI"]
    fn bold_letters_stay_as_thick() {
        let pen = |text: &str| {
            let t = text.split_once("gr_text").unwrap().1.split_once("(thickness").unwrap().1;
            t.split(')').next().unwrap().trim().parse::<f64>().unwrap()
        };
        for (from, to, own, there, less) in [(NINE, NOW, "0.3", 0.1875, false), (TEN, NOW, "0.16", 0.1, false), (NOW, TEN, "0.1", 0.16, true), (NINE, TEN, "0.3", 0.3, false)] {
            let (text, older) = fitted(bold(from, own), to).unwrap();
            assert_eq!((pen(&text), older), (there, less), "{from} to {to}");
        }
    }
    #[test]
    fn a_footprint_copied_alone_gets_a_board() {
        let one = r#"(footprint "R" (version 20241229) (generator "pcbnew") (layer "F.Cu") (pad "1" smd rect (net 2 "A")) (pad "2" smd rect (net 2 "A")) (pad "3" smd rect (net 1 "B")) (pad "4" smd rect))"#;
        let board = on_a_board(sexpr::parse(one).unwrap());
        assert_eq!(board.all("net").map(|n| n.arg(1)).collect::<Vec<_>>(), ["B", "A"]);
        assert_eq!(version_of(&board.to_file()), Some(NINE));
        let footprint = board.get("footprint").unwrap();
        assert!(footprint.get("version").is_none() && footprint.all("pad").count() == 4);
    }
    /// Pads of one net tie were told by a word in the tags once.
    #[test]
    #[ignore = "requires KICAD_BLOOD_CLI"]
    fn a_net_tie_stays_one() {
        let one = r#"(footprint "T" (version 20211014) (generator "pcbnew") (layer "F.Cu") (at 0 0) (tags "net tie") (attr smd) (fp_text reference "NT1" (at 0 0) (layer "F.SilkS") (tstamp 00000000-0000-4000-8000-000000000001) (effects (font (size 1 1) (thickness 0.15)))) (pad "1" smd rect (at -1 0) (size 1 1) (layers "F.Cu") (net 1 "A") (tstamp 00000000-0000-4000-8000-000000000002)) (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net 2 "B") (tstamp 00000000-0000-4000-8000-000000000003)))"#;
        for to in [NOW, TEN] {
            let (text, older) = fitted(one.into(), to).unwrap();
            assert!(text.contains("net_tie_pad_groups") && !older, "{text}");
        }
    }
}
