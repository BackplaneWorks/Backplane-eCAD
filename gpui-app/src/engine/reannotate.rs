//! KiCad's Geographical Reannotate: new references for the parts of a board by where they are.
use super::*;
use crate::editors::{library::natural, sexpr::Sexpr};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

type At = [i64; 2];

/// A footprint, with its places in nm.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Numbered {
    pub id: u64,
    pub reference: String,
    pub at: At,
    /// Where the text of its reference is.
    pub text: At,
    pub front: bool,
    pub locked: bool,
    /// Its symbol is on a sheet inside another.
    pub below: bool,
}

/// The settings of the project of a board or schematic, `Null` without one. A project that is there
/// but cannot be read is an error, as its settings say what may be changed.
pub fn project_settings(design: &Path) -> Result<serde_json::Value, String> {
    let file = design.with_extension("kicad_pro");
    let bad = |e: &dyn std::fmt::Display| format!("The project's settings cannot be read, so nothing was changed. {}: {e}", file.display());
    let bytes = match std::fs::read(&file) {
        // A link to a file that is away is a project that cannot be read.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !file.is_symlink() => return Ok(serde_json::Value::Null),
        read => read.map_err(|e| bad(&e))?,
    };
    jsonc::parse(&bytes).map_err(|e| bad(&e))
}
/// Whether that project adds suffixes to the references on reused sheets.
/// Anything but true or false counts as no, as in KiCad.
pub fn adds_suffixes(settings: &serde_json::Value) -> bool {
    settings["schematic"]["annotation"]["reused_sheet_suffixes"].as_bool() == Some(true)
}

/// The ways to go over a board, as KiCad lists them and as one sees them from the side the parts are on.
pub const ORDERS: [&str; 8] = [
    "Rows from the top, left to right",
    "Rows from the top, right to left",
    "Rows from the bottom, left to right",
    "Rows from the bottom, right to left",
    "Columns from the left, top to bottom",
    "Columns from the left, bottom to top",
    "Columns from the right, top to bottom",
    "Columns from the right, bottom to top",
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Scope {
    #[default]
    All,
    Front,
    Back,
    Selected,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Side {
    /// Nothing at the back goes on after the front.
    pub start: Option<u64>,
    pub prefix: String,
    /// The prefix goes away instead of being put before.
    pub remove: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Renumber {
    /// Of `ORDERS`.
    pub order: usize,
    pub by_text: bool,
    /// In nm. Parts whose places round to the same are in one row or column.
    pub grid: i64,
    pub scope: Scope,
    pub keep_locked: bool,
    /// Prefixes, whole references, or patterns that end in `*`.
    /// A whole reference such as `R12` counts too. KiCad takes only prefixes and patterns, and
    /// says nothing when one is given.
    pub keep: Vec<String>,
    /// Front and back.
    pub sides: [Side; 2],
    /// The project tells the copies of a sheet apart by a suffix to their references.
    pub suffixes: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Renumbered {
    /// Part, its reference and the new one, in the order of the old ones.
    pub changes: Vec<(u64, String, String)>,
    /// Meant, and with the number that they had.
    pub same: usize,
    /// Without a number, so there is nothing to change.
    pub bare: Vec<String>,
    /// With more after the number, which would be lost.
    pub tailed: Vec<String>,
    /// On sub-sheets of a project with suffixes.
    pub suffixed: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Fate {
    New,
    Bare,
    /// Without a number and not meant either.
    Aside,
    Kept,
    Tailed,
    Suffixed,
}

/// Match KiCad 17.4 `DIALOG_BOARD_REANNOTATE::RoundToGrid` (`dialog_board_reannotate.cpp:249-261`):
/// KiCad subtracts the remainder first and then checks `aCoord < 0`, so values in
/// `(-grid, -grid / 2)` have `v == 0` and round to `+grid` rather than `-grid`.
/// Keep this exact rule so negative-coordinate reannotation assigns the same references as KiCad.
fn rounded(v: i64, grid: i64) -> i64 {
    let grid = if grid == 0 { 1000 } else { grid };
    let rest = v % grid;
    let v = v - rest;
    if rest.abs() <= grid / 2 {
        v
    } else if v < 0 {
        v - grid
    } else {
        v + grid
    }
}
/// `*` for anything and `?` for one character, as in KiCad's list.
fn fits(text: &[char], pattern: &[char]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some(('*', rest)) => (0..=text.len()).any(|i| fits(&text[i..], rest)),
        Some((c, rest)) => text.split_first().is_some_and(|(t, text)| (*c == '?' || c == t) && fits(text, rest)),
    }
}
/// The words before the number, the number, and what comes after it.
fn split(reference: &str) -> Option<(&str, u64, &str)> {
    let start = reference.find(|c: char| c.is_ascii_digit())?;
    let end = reference[start..].find(|c: char| !c.is_ascii_digit()).map_or(reference.len(), |i| start + i);
    Some((&reference[..start], reference[start..end].parse().unwrap_or(u64::MAX), &reference[end..]))
}

impl Renumber {
    fn fate(&self, p: &Numbered, selected: &BTreeSet<u64>) -> Fate {
        let number = split(&p.reference);
        let prefix = number.map_or(p.reference.as_str(), |n| n.0);
        let chars = |s: &str| s.chars().collect::<Vec<_>>();
        let named = self.keep.iter().any(|k| if k.ends_with('*') { fits(&chars(&p.reference), &chars(k)) } else { k == prefix || *k == p.reference });
        let outside = match self.scope {
            Scope::All => false,
            Scope::Front => !p.front,
            Scope::Back => p.front,
            Scope::Selected => !selected.contains(&p.id),
        };
        let kept = named || outside || self.keep_locked && p.locked;
        let Some((_, _, tail)) = number else { return if kept { Fate::Aside } else { Fate::Bare } };
        if kept {
            Fate::Kept
        } else if self.suffixes && p.below {
            Fate::Suffixed
        } else if !tail.is_empty() {
            Fate::Tailed
        } else {
            Fate::New
        }
    }
    /// Sorts by this. The left of the back is the right of the board's own coordinates.
    fn place(&self, p: &Numbered) -> At {
        let [x, y] = if self.by_text { p.text } else { p.at }.map(|v| rounded(v, self.grid));
        let (rows, first, second) = (self.order < 4, self.order & 2 != 0, self.order & 1 != 0);
        let (right, up) = if rows { (second, first) } else { (first, second) };
        let x = if right == p.front { -x } else { x };
        let y = if up { -y } else { y };
        if rows { [y, x] } else { [x, y] }
    }

    /// What every part would be called. Nothing at all when two would have one reference.
    pub fn plan(&self, parts: &[Numbered], selected: &BTreeSet<u64>) -> Result<Renumbered, String> {
        let mut out = Renumbered::default();
        let mut taken: HashMap<&str, HashSet<u64>> = HashMap::new();
        let mut names: BTreeMap<String, usize> = BTreeMap::new();
        let mut sides: [Vec<&Numbered>; 2] = Default::default();
        for p in parts {
            match self.fate(p, selected) {
                Fate::New => sides[usize::from(!p.front)].push(p),
                Fate::Aside => {}
                Fate::Bare => out.bare.push(p.reference.clone()),
                other => {
                    let (prefix, number, _) = split(&p.reference).unwrap_or_default();
                    taken.entry(prefix).or_default().insert(number);
                    *names.entry(p.reference.clone()).or_default() += 1;
                    match other {
                        Fate::Tailed => out.tailed.push(p.reference.clone()),
                        Fate::Suffixed => out.suffixed += 1,
                        _ => {}
                    }
                }
            }
        }
        let mut last: BTreeMap<String, u64> = BTreeMap::new();
        for (side, how) in sides.iter_mut().zip(&self.sides) {
            side.sort_by_cached_key(|p| (self.place(p), natural(&p.reference), p.id));
            let start = how.start.unwrap_or(0);
            if start > 0 {
                last.values_mut().for_each(|n| *n = start - 1);
            }
            for p in side.iter() {
                let old = split(&p.reference).unwrap_or_default().0;
                let prefix = match (how.prefix.as_str(), how.remove) {
                    ("", _) => old.to_owned(),
                    (own, true) => old.strip_prefix(own).unwrap_or(old).to_owned(),
                    (own, false) if old.starts_with(own) => old.to_owned(),
                    (own, false) => format!("{own}{old}"),
                };
                if prefix.is_empty() {
                    return Err(format!("Without its prefix, {} would be only a number", p.reference));
                }
                let there = taken.get(prefix.as_str());
                let n = last.entry(prefix.clone()).or_insert(start.saturating_sub(1));
                *n = n.saturating_add(1);
                while there.is_some_and(|t| t.contains(n)) {
                    *n += 1;
                }
                let new = format!("{prefix}{n}");
                *names.entry(new.clone()).or_default() += 1;
                if new == p.reference {
                    out.same += 1;
                } else {
                    out.changes.push((p.id, p.reference.clone(), new));
                }
            }
        }
        let twice: Vec<&str> = names.iter().filter(|n| *n.1 > 1).map(|n| n.0.as_str()).collect();
        if !twice.is_empty() {
            let more = if twice.len() > 5 { format!(" and {} more", twice.len() - 5) } else { String::new() };
            return Err(format!("More than one part would be {}{more}", twice[..twice.len().min(5)].join(", ")));
        }
        out.changes.sort_by_cached_key(|c| natural(&c.1));
        Ok(out)
    }
}

/// A footprint in the file. Its texts are placed from its own place and turn with it.
fn read(id: u64, n: &Sexpr) -> Numbered {
    let nm = |v: f64| (v * 1e6).round() as i64;
    let at = n.xy("at").unwrap_or_default();
    let turn = n.get("at").and_then(|a| a.num(2)).unwrap_or(0.).to_radians();
    let field = n.all("property").find(|p| p.arg(0) == "Reference");
    let [x, y] = field.and_then(|f| f.xy("at")).unwrap_or_default();
    let text = [at[0] + x * turn.cos() + y * turn.sin(), at[1] - x * turn.sin() + y * turn.cos()];
    Numbered {
        id,
        reference: field.map(|f| f.arg(1)).unwrap_or_default(),
        at: at.map(nm),
        text: text.map(nm),
        front: n.get("layer").is_none_or(|l| l.arg(0) != "B.Cu"),
        locked: n.flag("locked"),
        below: n.get("path").is_some_and(|p| p.arg(0).split('/').filter(|s| !s.is_empty()).count() > 1),
    }
}
impl Doc {
    /// The footprints of a board, to number them.
    pub(super) fn numbered(&mut self) -> R<Vec<Numbered>> {
        if self.kind != KB_DOC_BOARD {
            return Err("This works on a board".into());
        }
        let mut out = vec![];
        for i in 0..self.items.len() {
            let (t, id) = (self.items[i], self.ids[i]);
            if t.kind == KB_ITEM_FOOTPRINT && t.parent == KB_NONE {
                out.push(read(id, &self.expression(t)?));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
#[path = "reannotate_tests.rs"]
mod tests;
