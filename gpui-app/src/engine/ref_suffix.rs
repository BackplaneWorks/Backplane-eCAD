//! The reference suffixes of reused sheets: a pasted or duplicated sheet takes the next one that is free, as
//! KiCad's `SCH_SHEET::NextRefSuffix` has it. Suffixes add up from the top sheet down, and can name fields of
//! their sheet and of those above it.
use super::*;
use crate::editors::schematic_hierarchy::{HierarchyTree, SheetPaths};
use crate::editors::sexpr::{self, Sexpr, quote};
use std::collections::BTreeSet;

const FIELD: &str = "Reference Suffix";
/// The fields of a sheet symbol, by name.
type Fields = Vec<(String, String)>;

/// What the schematic has now, for the sheets that come to one of its files.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Suffixes {
    /// As they are written and as they read.
    used: BTreeSet<String>,
    /// Those of whole places, where the project tells reused sheets apart by them.
    composed: BTreeSet<String>,
    /// For each place of the file, the sheets above what is on it, the top one first.
    above: Vec<Vec<Fields>>,
    /// The sheets on each file of the project, as open windows have them.
    files: Vec<(PathBuf, Vec<Fields>)>,
}

fn fields(sheet: &Sexpr) -> Fields {
    sheet.all("property").map(|p| (p.arg(0), p.arg(1))).collect()
}
fn field<'a>(fields: &'a Fields, name: &str) -> Option<&'a str> {
    fields.iter().find(|f| f.0 == name).map(|f| f.1.as_str())
}
/// The suffix of the last of these sheets, which stand one on the other.
fn own(chain: &[&Fields]) -> String {
    let Some(text) = chain.last().and_then(|f| field(f, FIELD)).filter(|t| !t.is_empty()) else { return String::new() };
    let find = |name: &str| {
        let (level, value) = chain.iter().enumerate().rev().find_map(|(i, f)| Some((i, field(f, name)?)))?;
        let fixed = sexpr::is_sheet_name(name) || sexpr::is_sheet_file(name) || name == FIELD && level + 1 == chain.len();
        (!fixed).then(|| text_vars::plain(value))
    };
    text_vars::evaluate(text_vars::expand(&text_vars::plain(text), &find), Path::new(""))
}
/// The suffix of a place: those of all its sheets.
fn whole(chain: &[&Fields]) -> String {
    (1..=chain.len()).map(|n| own(&chain[..n])).collect()
}

/// A, B … Z, AA, AB … ZZ, AAA.
fn letters(mut n: usize) -> String {
    let mut out = vec![];
    loop {
        out.insert(0, (b'A' + (n % 26) as u8) as char);
        if n < 26 { break }
        n = n / 26 - 1;
    }
    out.into_iter().collect()
}
/// Where such letters stand in that row.
fn place(letters: &str) -> usize {
    letters.bytes().fold(0, |n, c| n * 26 + usize::from(c.to_ascii_uppercase() - b'A') + 1) - 1
}
/// `suffix` when it is free, else the next one of its row: `_1`, `_2` or `_A`, `_B`. Words such as `_LEFT` are no
/// row and stay, and the check of the schematic then tells that two sheets have the same.
fn next(suffix: &str, used: &BTreeSet<String>, clashes: &dyn Fn(&str) -> bool) -> String {
    let taken = |s: &str| used.contains(s) || clashes(s);
    if suffix.is_empty() || !taken(suffix) {
        return suffix.to_owned();
    }
    fn stem(text: &str, tail: fn(&u8) -> bool) -> usize {
        text.len() - text.bytes().rev().take_while(tail).count()
    }
    let at = stem(suffix, u8::is_ascii_digit);
    if at < suffix.len() {
        let (front, width) = (&suffix[..at], suffix.len() - at);
        let same = used.iter().filter(|u| u.starts_with(front) && u.len() > at && stem(u, u8::is_ascii_digit) == at);
        let most = same.filter_map(|u| u[at..].parse::<u64>().ok()).max().unwrap_or(0);
        return (0..).map(|n| format!("{front}{:0width$}", most.wrapping_add(1).wrapping_add(n))).find(|s| !taken(s)).unwrap_or_default();
    }
    for (kind, small) in [(u8::is_ascii_uppercase as fn(&u8) -> bool, false), (u8::is_ascii_lowercase, true)] {
        let at = stem(suffix, kind);
        if !(1..=2).contains(&(suffix.len() - at)) {
            continue;
        }
        let front = &suffix[..at];
        let same = used.iter().filter(|u| u.starts_with(front) && stem(u, kind) == at && (1..=2).contains(&(u.len() - at)));
        let first = same.map(|u| place(&u[at..]) + 1).max().unwrap_or(0);
        let made = |n| {
            let tail = letters(n);
            format!("{front}{}", if small { tail.to_lowercase() } else { tail })
        };
        return (first..).map(made).find(|s| !taken(s)).unwrap_or_default();
    }
    suffix.to_owned()
}

impl Suffixes {
    /// For what is put on `file`. `compose` says whether the project tells reused sheets apart by their suffixes.
    pub(crate) fn read(sheets: &[(PathBuf, Sexpr)], tree: &HierarchyTree, file: &Path, compose: bool) -> Self {
        let of = |file: &Path| sheets.iter().find(|(f, _)| same_file(f, file)).map(|(_, s)| s);
        let chain = |path: &str| -> Vec<Fields> {
            tree.breadcrumbs(path).into_iter().filter(|n| n.depth > 0).map(|n| {
                let on = tree.parent_of(&n.instance_path).and_then(|p| of(&p.file));
                on.and_then(|s| s.all("sheet").find(|s| s.get("uuid").is_some_and(|u| u.arg(0) == n.sheet_uuid))).map(fields).unwrap_or_default()
            }).collect()
        };
        let mut out = Self { files: sheets.iter().map(|(f, s)| (f.clone(), s.all("sheet").map(fields).collect())).collect(), ..Self::default() };
        for n in tree.nodes.iter().filter(|n| !n.looped) {
            let all = chain(&n.instance_path);
            let all: Vec<&Fields> = all.iter().collect();
            if let Some(text) = all.last().and_then(|f| field(f, FIELD)) {
                out.used.insert(text.to_owned());
                out.used.insert(own(&all));
            }
            if compose {
                out.composed.insert(whole(&all));
            }
        }
        out.above = tree.find_by_file(file).into_iter().filter(|n| !n.looped).map(|n| chain(&n.instance_path)).collect();
        out
    }
    /// The sheets on a file, also on one that is new to the project.
    fn on(&self, file: &Path) -> Vec<Fields> {
        if let Some((_, all)) = self.files.iter().find(|(f, _)| same_file(f, file)) {
            return all.clone();
        }
        let read = fs::read_to_string(file).ok().and_then(|t| sexpr::parse(&t).ok());
        read.map(|s| s.all("sheet").map(fields).collect()).unwrap_or_default()
    }
    /// Every way down from a sheet, the one to itself first and without it.
    fn below(&self, sheet: &Fields, folder: &Path, lookup: &SheetPaths, trail: &mut Vec<PathBuf>) -> Vec<Vec<Fields>> {
        let mut out = vec![vec![]];
        let Some(name) = sheet.iter().find(|f| sexpr::is_sheet_file(&f.0)).map(|f| f.1.trim()).filter(|n| !n.is_empty()) else { return out };
        let file = folder.join(lookup.resolve(name));
        if trail.contains(&file) || trail.len() > 32 {
            return out;
        }
        let inside = file.parent().unwrap_or(Path::new("")).to_owned();
        trail.push(file);
        for child in self.on(trail.last().unwrap()) {
            for rest in self.below(&child, &inside, lookup, trail) {
                out.push(std::iter::once(child.clone()).chain(rest).collect());
            }
        }
        trail.pop();
        out
    }
    /// Give a new sheet the suffix it can have, and count it among those there are.
    pub(super) fn settle(&mut self, sheet: &mut Sexpr, folder: &Path, lookup: &SheetPaths) {
        let mut now = fields(sheet);
        let Some(at) = now.iter().position(|f| f.0 == FIELD) else { return };
        let below = self.below(&now, folder, lookup, &mut vec![]);
        // What the suffix `text` reads as in each place, and what the sheet and all below it come to.
        let said = |text: &str, whole_places: bool| -> Vec<String> {
            let mut new = now.clone();
            new[at].1 = text.to_owned();
            self.above.iter().flat_map(|above| {
                let to = || above.iter().chain([&new]);
                if whole_places { below.iter().map(|b| whole(&to().chain(b).collect::<Vec<_>>())).collect() } else { vec![own(&to().collect::<Vec<_>>())] }
            }).collect()
        };
        let clashes = |text: &str| said(text, false).iter().any(|s| self.used.contains(s)) || said(text, true).iter().any(|s| self.composed.contains(s));
        let new = next(&now[at].1, &self.used, &clashes);
        let (read, composed) = (said(&new, false), said(&new, true));
        self.used.extend(read);
        self.used.insert(new.clone());
        self.composed.extend(composed);
        now[at].1 = new.clone();
        if let Some(p) = sheet.items_mut().iter_mut().find(|p| p.key() == "property" && p.arg(0) == FIELD) {
            p.items_mut()[2] = quote(&new);
        }
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || fs::canonicalize(a).is_ok_and(|a| fs::canonicalize(b).is_ok_and(|b| a == b))
}

/// KiCad takes pasted sheets by their names, with the numbers in them as numbers.
pub(super) fn by_name(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |s: &str| {
        let mut out: Vec<(String, u64)> = vec![];
        for c in s.chars() {
            let digit = c.is_ascii_digit();
            match out.last_mut() {
                Some((text, _)) if text.ends_with(|l: char| l.is_ascii_digit()) == digit => text.push(c),
                _ => out.push((c.to_string(), 0)),
            }
        }
        for (text, n) in &mut out {
            if let Ok(v) = text.parse() { (*text, *n) = (String::new(), v) }
        }
        out
    };
    parts(a).cmp(&parts(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(all: &[&str]) -> BTreeSet<String> {
        all.iter().map(|s| s.to_string()).collect()
    }

    /// The cases of `SCH_SHEET::NextRefSuffix`.
    #[test]
    fn the_next_suffix_goes_on_with_its_row() {
        let free = |_: &str| false;
        for (now, used, then) in [
            ("_A", &["_B"][..], "_A"),
            ("", &[""], ""),
            ("_1", &["_1", "_7"], "_8"),
            ("_01", &["_01", "_X9"], "_02"),
            ("_099", &["_099"], "_100"),
            ("_A", &["_A", "_C"], "_D"),
            ("_Z", &["_Z"], "_AA"),
            ("_YZ", &["_YZ"], "_ZA"),
            ("_ZZ", &["_ZZ"], "_AAA"),
            ("_b", &["_b", "_B"], "_c"),
            ("_LEFT", &["_LEFT"], "_LEFT"),
            ("_${CH}", &["_${CH}"], "_${CH}"),
        ] {
            assert_eq!(next(now, &set(used), &free), then, "{now}");
        }
        // One that only reads or adds up like another is passed over.
        assert_eq!(next("_1", &set(&["_1"]), &|s| s == "_2"), "_3");
        assert_eq!((letters(675), letters(676), letters(701), letters(702)), ("YZ".into(), "ZA".into(), "ZZ".into(), "AAA".into()));
        assert!((0..800).all(|n| place(&letters(n)) == n));
    }

    #[test]
    fn suffixes_read_fields_of_their_sheet_and_of_those_above() {
        let f = |all: &[(&str, &str)]| -> Fields { all.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
        let top = f(&[("Sheetname", "Top"), ("CH", "3"), ("Reference Suffix", "_T")]);
        let low = f(&[("Sheetname", "Low"), ("Reference Suffix", "_${CH}${Sheetname}")]);
        assert_eq!(own(&[&top, &low]), "_3${Sheetname}");
        assert_eq!(whole(&[&top, &low]), "_T_3${Sheetname}");
        assert_eq!(whole(&[]), "");
    }

    /// Whole sheets on a disk: the copy, the sheet inside it and a second copy.
    #[test]
    fn a_pasted_sheet_takes_what_is_free_in_every_place() {
        let dir = tempfile::tempdir().unwrap();
        let sheet = |id: &str, name: &str, file: &str, suffix: &str| format!(r#"(sheet (at 10 10) (size 20 20) (uuid "{id}") (property "Sheetname" "{name}") (property "Sheetfile" "{file}") (property "Reference Suffix" "{suffix}"))"#);
        let files = [
            ("p.kicad_sch", format!(r#"(kicad_sch (uuid "top") {} {})"#, sheet("a", "A", "c.kicad_sch", "_A"), sheet("b", "B", "e.kicad_sch", "_B_LOW"))),
            ("c.kicad_sch", format!(r#"(kicad_sch (uuid "c") {})"#, sheet("i", "In", "e.kicad_sch", "_LOW"))),
            ("e.kicad_sch", r#"(kicad_sch (uuid "e"))"#.to_owned()),
        ];
        for (name, text) in &files {
            fs::write(dir.path().join(name), text).unwrap();
        }
        let root = dir.path().join("p.kicad_sch");
        let tree = HierarchyTree::from_root(&root).unwrap();
        let sheets: Vec<_> = files.iter().map(|(n, t)| (dir.path().join(n), sexpr::parse(t).unwrap())).collect();
        let lookup = SheetPaths::load(&root);
        let pasted = |compose: bool, times: usize| {
            let mut all = Suffixes::read(&sheets, &tree, &root, compose);
            (0..times).map(|_| {
                let mut n = sexpr::parse(&sheet("n", "New", "c.kicad_sch", "_A")).unwrap();
                all.settle(&mut n, dir.path(), &lookup);
                field(&fields(&n), FIELD).unwrap().to_owned()
            }).collect::<Vec<_>>()
        };
        assert_eq!(pasted(false, 2), ["_B", "_C"]);
        // _B with the _LOW inside would come to the _B_LOW that there is.
        assert_eq!(pasted(true, 2), ["_C", "_D"]);
    }

    #[test]
    fn sheets_go_by_the_numbers_in_their_names() {
        let mut all = ["Ch 10", "Ch 2", "ch 1", "Ch"];
        all.sort_by(|a, b| by_name(a, b));
        assert_eq!(all, ["Ch", "Ch 2", "Ch 10", "ch 1"]);
    }
}
