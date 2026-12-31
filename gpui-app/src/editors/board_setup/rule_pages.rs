//! KiCad's pages of constraint rules: the rules of the `.kicad_dru` file that set one kind of limit, as a table.
//! An edit changes only its own words in the text, so comments and everything unknown here stay.
use std::ops::Range;

use crate::engine::{LengthUnit, length_in};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Clearance,
    Tracks,
    Holes,
    Silk,
    Mask,
    Speed,
    Footprints,
}
impl Family {
    pub const ALL: [Self; 7] = [Self::Clearance, Self::Tracks, Self::Holes, Self::Silk, Self::Mask, Self::Speed, Self::Footprints];
    pub fn label(self) -> &'static str {
        ["Clearance", "Tracks and Vias", "Holes", "Silkscreen", "Mask and Paste", "High Speed", "Footprints"][self as usize]
    }
}

/// What a value of a rule is measured in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measure {
    Length,
    /// A length or a time.
    Late,
    Count,
    Ratio,
}

/// What a column of a page shows and changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Name,
    /// `(constraint word (end value))`, or `(constraint word value)` when `end` is empty.
    Value { word: &'static str, end: &'static str, measure: Measure },
    /// `(within_diff_pairs)` behind a skew.
    Within,
    /// The side of the board, at the start of the condition: `L == 'F.Mask'`.
    Side(&'static str),
    /// `A.Via_Type == 'Through'` at the start of the condition.
    ViaType,
    /// A copper layer that footprints may be on.
    On(&'static str),
    /// An angle that footprints may have.
    Angle(&'static str),
    /// A kind of via that may not be there.
    Barred(&'static str),
    Condition,
    Layer,
    Severity,
}
#[derive(Debug, Clone, Copy)]
pub struct Head {
    pub label: &'static str,
    pub what: What,
}
const fn head(label: &'static str, what: What) -> Head {
    Head { label, what }
}
const fn value(label: &'static str, word: &'static str, end: &'static str) -> Head {
    head(label, What::Value { word, end, measure: Measure::Length })
}
const fn least(word: &'static str) -> Head {
    value("At least", word, "min")
}

pub struct Page {
    pub family: Family,
    pub title: &'static str,
    /// The limits of the board that hold where no rule fits: their keys, among the constraints or the mask's.
    pub limits: &'static [&'static str],
    /// The column of the net classes that these rules are read after.
    pub class: &'static str,
    pub heads: &'static [Head],
    /// What a new rule sets.
    pub new: &'static str,
    /// What a new rule asks for.
    pub when: &'static str,
}

const SIDES: [&str; 3] = ["both", "front", "back"];
pub const VIAS: [&str; 5] = ["any", "Through", "Micro", "Blind", "Buried"];
pub const LEVELS: [&str; 5] = ["as set", "error", "warning", "ignore", "exclusion"];
const VIAS_UNDER: [&str; 4] = ["through_via", "micro_via", "blind_via", "buried_via"];
const SMD: &str = "A.Pad_Type == 'SMD'";

const fn page(family: Family, title: &'static str, limits: &'static [&'static str], heads: &'static [Head], new: &'static str) -> Page {
    Page { family, title, limits, class: "", heads, new, when: "" }
}
const fn page_of_class(family: Family, title: &'static str, limits: &'static [&'static str], class: &'static str, heads: &'static [Head], new: &'static str) -> Page {
    Page { family, title, limits, class, heads, new, when: "" }
}

pub const PAGES: [Page; 30] = [
    page_of_class(Family::Clearance, "Minimum clearance", &["min_clearance"], "clearance", &[least("clearance")], "(constraint clearance (min 0.2mm))"),
    page(Family::Clearance, "Copper to hole clearance", &["min_hole_clearance"], &[least("hole_clearance")], "(constraint hole_clearance (min 0.25mm))"),
    page(Family::Clearance, "Copper to edge clearance", &["min_copper_edge_clearance"], &[least("edge_clearance")], "(constraint edge_clearance (min 0.5mm))"),
    page(Family::Clearance, "Physical clearance", &[], &[least("physical_clearance")], "(constraint physical_clearance (min 0.2mm))"),
    page(Family::Clearance, "Creepage distance", &[], &[least("creepage")], "(constraint creepage (min 1mm))"),
    page(Family::Clearance, "Minimum thermal relief spoke count", &["min_resolved_spokes"], &[head("Spokes", What::Value { word: "min_resolved_spokes", end: "", measure: Measure::Count })], "(constraint min_resolved_spokes 2)"),
    page_of_class(Family::Tracks, "Minimum track width", &["min_track_width"], "track_width", &[least("track_width"), value("Best", "track_width", "opt"), value("At most", "track_width", "max")], "(constraint track_width (min 0.2mm) (opt 0.2mm) (max 0.2mm))"),
    page(Family::Tracks, "Minimum connection width", &["min_connection"], &[least("connection_width")], "(constraint connection_width (min 0.2mm))"),
    page(Family::Tracks, "Minimum annular width", &["min_via_annular_width"], &[least("annular_width")], "(constraint annular_width (min 0.1mm))"),
    page_of_class(Family::Tracks, "Minimum via diameter", &["min_via_diameter", "min_microvia_diameter"], "via_diameter", &[least("via_diameter")], "(constraint via_diameter (min 0.5mm))"),
    page(
        Family::Tracks,
        "Via style",
        &[],
        &[
            value("Via min.", "via_diameter", "min"),
            value("Via best", "via_diameter", "opt"),
            value("Via max.", "via_diameter", "max"),
            value("Hole min.", "hole_size", "min"),
            value("Hole best", "hole_size", "opt"),
            value("Hole max.", "hole_size", "max"),
            head("Vias", What::ViaType),
        ],
        "(constraint via_diameter (min 0.5mm) (opt 0.6mm) (max 0.8mm))\n\t(constraint hole_size (min 0.3mm) (opt 0.3mm) (max 0.4mm))",
    ),
    page(Family::Tracks, "Maximum via count", &[], &[head("At most", What::Value { word: "via_count", end: "max", measure: Measure::Count })], "(constraint via_count (max 2))"),
    page_of_class(Family::Holes, "Minimum drill size", &["min_through_hole_diameter", "min_microvia_drill"], "via_drill", &[least("hole_size")], "(constraint hole_size (min 0.3mm))"),
    page(Family::Holes, "Hole size", &[], &[least("hole_size"), value("Best", "hole_size", "opt"), value("At most", "hole_size", "max")], "(constraint hole_size (min 0.3mm))"),
    page(Family::Holes, "Hole to hole clearance", &["min_hole_to_hole"], &[least("hole_to_hole")], "(constraint hole_to_hole (min 0.25mm))"),
    page(Family::Holes, "Microvia stack depth", &[], &[head("At most", What::Value { word: "microvia_stack_depth", end: "max", measure: Measure::Count })], "(constraint microvia_stack_depth (max 2))"),
    page(Family::Holes, "Hole aspect ratio", &[], &[head("At most", What::Value { word: "hole_aspect_ratio", end: "max", measure: Measure::Ratio })], "(constraint hole_aspect_ratio (max 10))"),
    Page {
        when: "L == 'F.SilkS' || L == 'B.SilkS'",
        ..page(Family::Silk, "Silk to silk clearance", &["min_silk_clearance"], &[least("silk_clearance"), head("Side", What::Side("SilkS"))], "(constraint silk_clearance (min 0.15mm))")
    },
    page(Family::Silk, "Minimum text height and thickness", &["min_text_height", "min_silk_line_width"], &[value("Height", "text_height", "min"), value("Line width", "line_width", "min")], "(constraint text_height (min 0.8mm))\n\t(constraint line_width (min 0.08mm))"),
    Page {
        when: "L == 'F.Mask' || L == 'B.Mask'",
        ..page(Family::Silk, "Silk to solder mask clearance", &[], &[least("silk_clearance"), head("Side", What::Side("Mask"))], "(constraint silk_clearance (min 0.15mm))")
    },
    page(Family::Mask, "Solder mask expansion", &["pad_to_mask_clearance"], &[least("solder_mask_expansion"), value("Best", "solder_mask_expansion", "opt"), value("At most", "solder_mask_expansion", "max")], "(constraint solder_mask_expansion (min 0.05mm))"),
    page(Family::Mask, "Minimum solder mask sliver", &["solder_mask_min_width"], &[least("solder_mask_sliver")], "(constraint solder_mask_sliver (min 0.1mm))"),
    page(Family::Mask, "Solder paste expansion", &["pad_to_paste_clearance"], &[least("solder_paste_abs_margin"), value("Best", "solder_paste_abs_margin", "opt"), value("At most", "solder_paste_abs_margin", "max")], "(constraint solder_paste_abs_margin (min -0.05mm))"),
    page(
        Family::Speed,
        "Matched length for differential pairs",
        &[],
        &[value("Length min.", "length", "min"), value("Length best", "length", "opt"), value("Length max.", "length", "max"), value("Skew max.", "skew", "max"), head("In a pair", What::Within)],
        "(constraint length (min 49mm) (opt 50mm) (max 51mm))\n\t(constraint skew (max 0.1mm) (within_diff_pairs))",
    ),
    page(
        Family::Speed,
        "Absolute length",
        &[],
        &[
            head("At least", What::Value { word: "length", end: "min", measure: Measure::Late }),
            head("Best", What::Value { word: "length", end: "opt", measure: Measure::Late }),
            head("At most", What::Value { word: "length", end: "max", measure: Measure::Late }),
        ],
        "(constraint length (min 49mm) (opt 50mm) (max 51mm))",
    ),
    page(
        Family::Speed,
        "Differential pair routing",
        &[],
        &[
            value("Width min.", "track_width", "min"),
            value("Width best", "track_width", "opt"),
            value("Width max.", "track_width", "max"),
            value("Gap min.", "diff_pair_gap", "min"),
            value("Gap best", "diff_pair_gap", "opt"),
            value("Gap max.", "diff_pair_gap", "max"),
            value("Uncoupled", "diff_pair_uncoupled", "max"),
        ],
        "(constraint track_width (min 0.2mm) (opt 0.2mm) (max 0.2mm))\n\t(constraint diff_pair_gap (min 0.2mm) (opt 0.2mm) (max 0.2mm))\n\t(constraint diff_pair_uncoupled (max 5mm))",
    ),
    page(Family::Footprints, "Permitted layers", &[], &[head("Front", What::On("F.Cu")), head("Back", What::On("B.Cu"))], "(constraint assertion \"A.Layer == 'F.Cu'\")"),
    page(
        Family::Footprints,
        "Allowed orientation",
        &[],
        &[head("0\u{b0}", What::Angle("0")), head("90\u{b0}", What::Angle("90")), head("180\u{b0}", What::Angle("180")), head("270\u{b0}", What::Angle("270"))],
        "(constraint assertion \"A.Orientation == 0 deg || A.Orientation == 180 deg\")",
    ),
    Page {
        when: SMD,
        ..page(
            Family::Footprints,
            "Vias under SMD pads",
            &[],
            &[head("No through", What::Barred("through_via")), head("No micro", What::Barred("micro_via")), head("No blind", What::Barred("blind_via")), head("No buried", What::Barred("buried_via"))],
            "(constraint disallow via)",
        )
    },
    page(Family::Footprints, "Courtyard clearance", &[], &[least("courtyard_clearance")], "(constraint courtyard_clearance (min 0.25mm))"),
];

/// The columns of a page: the rule's name, what it sets, and when.
pub fn heads(page: usize) -> Vec<Head> {
    let own = PAGES[page].heads;
    let side = own.iter().any(|h| matches!(h.what, What::Side(_)));
    std::iter::once(head("Rule", What::Name))
        .chain(own.iter().copied())
        .chain([head("Condition", What::Condition)])
        .chain((!side).then_some(head("Layer", What::Layer)))
        .chain([head("Severity", What::Severity)])
        .collect()
}
pub fn choices(what: What) -> Option<&'static [&'static str]> {
    match what {
        What::Severity => Some(&LEVELS),
        What::ViaType => Some(&VIAS),
        What::Side(_) => Some(&SIDES),
        What::Within | What::On(_) | What::Angle(_) | What::Barred(_) => Some(&["no", "yes"]),
        _ => None,
    }
}

/// A word or a list of the text, and where it stands.
#[derive(Debug, Clone)]
pub struct Node {
    pub at: Range<usize>,
    /// `None` for a list. Without its quotes.
    word: Option<String>,
    quoted: bool,
    items: Vec<Node>,
}
impl Node {
    fn text(&self) -> &str {
        self.word.as_deref().unwrap_or_default()
    }
    fn key(&self) -> &str {
        self.items.first().map_or("", Node::text)
    }
    fn arg(&self, n: usize) -> Option<&Node> {
        self.items.get(n + 1)
    }
    fn get(&self, key: &str) -> Option<&Node> {
        self.items.iter().find(|n| n.key() == key)
    }
}

fn read(text: &str) -> Option<Vec<Node>> {
    let bytes = text.as_bytes();
    let mut open: Vec<Node> = vec![Node { at: 0..text.len(), word: None, quoted: false, items: vec![] }];
    let mut at = 0;
    let mut fresh = true;
    while at < bytes.len() {
        match bytes[at] {
            b'\n' => (fresh, at) = (true, at + 1),
            b' ' | b'\t' | b'\r' => at += 1,
            // Only a line of its own is a comment.
            b'#' if fresh => at += text[at..].find('\n').unwrap_or(text.len() - at),
            b'(' => {
                open.push(Node { at: at..at, word: None, quoted: false, items: vec![] });
                (fresh, at) = (false, at + 1);
            }
            b')' => {
                let mut node = open.pop()?;
                at += 1;
                node.at.end = at;
                open.last_mut()?.items.push(node);
                fresh = false;
            }
            b'"' => {
                let from = at;
                let mut word = vec![];
                at += 1;
                loop {
                    match *bytes.get(at)? {
                        b'"' => break,
                        b'\\' => {
                            at += 1;
                            word.push(*bytes.get(at)?);
                        }
                        b => word.push(b),
                    }
                    at += 1;
                }
                at += 1;
                open.last_mut()?.items.push(Node { at: from..at, word: Some(String::from_utf8(word).ok()?), quoted: true, items: vec![] });
                fresh = false;
            }
            _ => {
                let from = at;
                while at < bytes.len() && !matches!(bytes[at], b' ' | b'\t' | b'\r' | b'\n' | b'(' | b')' | b'"') {
                    at += 1;
                }
                open.last_mut()?.items.push(Node { at: from..at, word: Some(text[from..at].to_owned()), quoted: false, items: vec![] });
                fresh = false;
            }
        }
    }
    let whole = open.pop()?;
    open.is_empty().then_some(whole.items)
}

/// A change of the text: what goes, and what comes instead.
pub type Splice = (Range<usize>, String);

/// The rules of a file, in its order.
#[derive(Debug, Default)]
pub struct Rules {
    text: String,
    rules: Vec<Node>,
    /// Text that cannot be read as rules is only changed by hand.
    pub readable: bool,
}

/// The word KiCad has now for one of older files.
fn now(word: &str) -> &str {
    match word {
        "mechanical_clearance" => "physical_clearance",
        "mechanical_hole_clearance" => "physical_hole_clearance",
        "hole" => "hole_size",
        "text_thickness" => "line_width",
        word => word,
    }
}
fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}
fn name_word(name: &str) -> String {
    let plain = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)) && name.parse::<f64>().is_err() && !name.starts_with(|c: char| c.is_ascii_digit() || c == '-');
    if plain { name.to_owned() } else { quote(name) }
}

impl Rules {
    pub fn read(text: &str) -> Self {
        let all = read(text).filter(|_| super::check_rules(text).is_ok());
        Self { text: text.to_owned(), readable: all.is_some(), rules: all.unwrap_or_default().into_iter().filter(|n| n.key() == "rule").collect() }
    }
    pub fn is_of(&self, text: &str) -> bool {
        self.text == text
    }
    fn name(&self, rule: usize) -> &str {
        self.rules[rule].arg(0).map_or("", Node::text)
    }
    /// The name of the rule that the text has at `at`.
    pub fn name_at(&self, at: usize) -> Option<&str> {
        self.rules.iter().position(|n| n.at.start <= at && at <= n.at.end).map(|r| self.name(r))
    }
    /// One rule on its own as a whole file, and its name.
    pub fn alone(&self, rule: usize) -> Option<(String, String)> {
        let node = self.rules.get(rule)?;
        Some((format!("(version 1)\n{}\n", &self.text[node.at.clone()]), self.name(rule).to_owned()))
    }
    fn sets(&self, rule: usize) -> Vec<&str> {
        self.rules[rule].items.iter().filter(|n| n.key() == "constraint").filter_map(|n| n.arg(0)).map(|n| now(n.text())).collect()
    }
    fn constraint(&self, rule: usize, word: &str) -> Option<&Node> {
        self.rules[rule].items.iter().find(|n| n.key() == "constraint" && n.arg(0).is_some_and(|w| now(w.text()) == word))
    }
    fn condition(&self, rule: usize) -> &str {
        self.rules[rule].get("condition").and_then(|c| c.arg(0)).map_or("", Node::text)
    }
    fn asserts(&self, rule: usize) -> &str {
        self.constraint(rule, "assertion").and_then(|c| c.arg(1)).map_or("", Node::text)
    }

    /// The pages that show a rule, by KiCad's order of precedence (`DRC_PANEL_MATCHER`).
    pub fn pages(&self, rule: usize) -> Vec<usize> {
        let mut left = self.sets(rule);
        let mut out = vec![];
        let mut claim = |left: &mut Vec<&str>, all: &[&str], also: &[&str], titles: &[&str]| {
            if all.iter().all(|w| left.contains(w)) {
                left.retain(|w| !all.contains(w) && !also.contains(w));
                out.extend(titles.iter().filter_map(|t| PAGES.iter().position(|p| p.title == *t)));
            }
        };
        let (asserts, condition) = (self.asserts(rule), self.condition(rule));
        let assertion = if asserts.contains("Orientation") && !asserts.contains("Layer") { "Allowed orientation" } else { "Permitted layers" };
        let silk = if ["L == 'F.Mask'", "L == 'B.Mask'"].iter().any(|s| condition.contains(s)) { "Silk to solder mask clearance" } else { "Silk to silk clearance" };
        const PAIR: &str = "Differential pair routing";
        const MATCHED: &str = "Matched length for differential pairs";
        claim(&mut left, &["track_width", "diff_pair_gap"], &["diff_pair_uncoupled", "skew"], &[PAIR]);
        claim(&mut left, &["via_diameter", "hole_size"], &[], &["Via style"]);
        claim(&mut left, &["length", "skew"], &[], &[MATCHED]);
        for (word, titles) in [
            ("track_width", &["Minimum track width"][..]),
            ("length", &["Absolute length"]),
            ("skew", &[MATCHED]),
            ("assertion", &[assertion]),
            ("clearance", &["Minimum clearance"]),
            ("edge_clearance", &["Copper to edge clearance"]),
            ("hole_clearance", &["Copper to hole clearance"]),
            ("hole_to_hole", &["Hole to hole clearance"]),
            ("courtyard_clearance", &["Courtyard clearance"]),
            ("solder_mask_sliver", &["Minimum solder mask sliver"]),
            ("physical_clearance", &["Physical clearance"]),
            ("silk_clearance", &[silk]),
            ("creepage", &["Creepage distance"]),
            // KiCad's drill page makes such a rule too, and lists it under the hole sizes afterwards.
            ("hole_size", &["Minimum drill size", "Hole size"]),
            ("via_diameter", &["Minimum via diameter"]),
            ("annular_width", &["Minimum annular width"]),
            ("connection_width", &["Minimum connection width"]),
            ("via_count", &["Maximum via count"]),
            ("solder_mask_expansion", &["Solder mask expansion"]),
            ("solder_paste_abs_margin", &["Solder paste expansion"]),
            ("min_resolved_spokes", &["Minimum thermal relief spoke count"]),
            ("microvia_stack_depth", &["Microvia stack depth"]),
            ("hole_aspect_ratio", &["Hole aspect ratio"]),
            ("diff_pair_gap", &[PAIR]),
            ("diff_pair_uncoupled", &[PAIR]),
            ("text_height", &["Minimum text height and thickness"]),
            ("line_width", &["Minimum text height and thickness"]),
            ("disallow", &["Vias under SMD pads"]),
        ] {
            claim(&mut left, &[word], &[], titles);
        }
        out.sort_unstable();
        out.dedup();
        out
    }
    /// The rules of a page, in the order they are read.
    pub fn on(&self, page: usize) -> Vec<usize> {
        (0..self.rules.len()).filter(|r| self.pages(*r).contains(&page)).collect()
    }

    /// The words a rule keeps vias from, when it keeps nothing else out.
    fn barred(&self, rule: usize) -> Option<Vec<&'static str>> {
        let words: Vec<&str> = self.constraint(rule, "disallow")?.items[2..].iter().map(Node::text).collect();
        if words.contains(&"via") && words.len() == 1 {
            return Some(VIAS_UNDER.to_vec());
        }
        words.iter().map(|w| VIAS_UNDER.iter().find(|v| *v == w).copied()).collect()
    }
    /// The parts of an assertion that is nothing but `A.Layer == 'F.Cu' || …`, or the same with angles.
    fn allowed(&self, rule: usize, what: What) -> Option<Vec<String>> {
        let (before, after, known): (_, _, &[&str]) = match what {
            What::On(_) => ("A.Layer == '", "'", &["F.Cu", "B.Cu"]),
            _ => ("A.Orientation == ", " deg", &["0", "90", "180", "270"]),
        };
        let part = |p: &str| p.trim().strip_prefix(before)?.strip_suffix(after).filter(|p| known.contains(p)).map(str::to_owned);
        self.asserts(rule).split("||").map(part).collect()
    }
    /// What a rule has there. `None` when it says nothing, or something that does not fit in.
    pub fn get(&self, rule: usize, what: What) -> Option<String> {
        let yes = |on: bool| if on { "yes" } else { "no" }.to_owned();
        let node = &self.rules[rule];
        match what {
            What::Name => Some(self.name(rule).to_owned()),
            What::Value { word, end: "", .. } => self.constraint(rule, word)?.arg(1).map(|v| v.text().to_owned()),
            What::Value { word, end, .. } => {
                let end = self.constraint(rule, word)?.get(end)?;
                let words = &end.items[1..];
                (!words.is_empty() && words.iter().all(|w| w.word.is_some())).then(|| words.iter().map(Node::text).collect::<Vec<_>>().join(" "))
            }
            What::Within => self.constraint(rule, "skew").map(|c| yes(c.get("within_diff_pairs").is_some())),
            What::Side(layer) => lead(self.condition(rule), &sides(layer)).map(|(n, _)| SIDES[n].to_owned()),
            What::ViaType => Some(VIAS[lead(self.condition(rule), &via_types()).map_or(0, |(n, _)| n + 1)].to_owned()),
            What::On(k) | What::Angle(k) => self.allowed(rule, what).map(|all| yes(all.iter().any(|a| a == k))),
            What::Barred(k) => self.barred(rule).map(|all| yes(all.contains(&k))),
            What::Condition => Some(self.condition(rule).to_owned()),
            What::Layer => node.get("layer").and_then(|l| l.arg(0)).map(|l| l.text().trim_matches('\'').to_owned()),
            What::Severity => Some(node.get("severity").and_then(|l| l.arg(0)).map_or(LEVELS[0], Node::text).to_owned()),
        }
    }
    /// Whether the table can change it.
    pub fn open(&self, rule: usize, what: What) -> bool {
        match what {
            What::Within => self.constraint(rule, "skew").is_some(),
            What::On(_) | What::Angle(_) => self.allowed(rule, what).is_some(),
            What::Barred(_) => self.barred(rule).is_some(),
            _ => true,
        }
    }

    /// Puts a line of its own at the end of a rule.
    fn append(&self, rule: usize, line: &str) -> Splice {
        let close = self.rules[rule].at.end - 1;
        let start = self.text[..close].rfind('\n').map_or(0, |i| i + 1);
        if start > self.rules[rule].at.start && self.text[start..close].trim().is_empty() {
            (start..start, format!("\t{line}\n"))
        } else {
            (close..close, format!("\n\t{line}\n"))
        }
    }
    /// Takes a part away, with its line when nothing else is on it.
    fn without(&self, node: &Node) -> Splice {
        let line = self.text[..node.at.start].rfind('\n').map_or(0, |i| i + 1);
        let end = self.text[node.at.end..].find('\n').map_or(self.text.len(), |i| node.at.end + i + 1);
        if self.text[line..node.at.start].trim().is_empty() && self.text[node.at.end..end].trim().is_empty() {
            return (line..end, String::new());
        }
        let gap = self.text[..node.at.start].len() - self.text[..node.at.start].trim_end_matches([' ', '\t']).len();
        (node.at.start - gap..node.at.end, String::new())
    }
    fn part(&self, rule: usize, key: &str, new: Option<String>) -> Option<Splice> {
        Some(match (self.rules[rule].get(key), new) {
            (Some(was), Some(new)) => (was.arg(0)?.at.start..was.items.last()?.at.end, new),
            (Some(was), None) => self.without(was),
            (None, Some(new)) => self.append(rule, &format!("({key} {new})")),
            (None, None) => return None,
        })
    }
    fn set_condition(&self, rule: usize, new: &str) -> Option<Splice> {
        self.part(rule, "condition", (!new.is_empty()).then(|| quote(new)))
    }
    /// The one change of the text that makes a rule say this, or nothing to change.
    pub fn set(&self, rule: usize, what: What, new: &str, unit: LengthUnit) -> Result<Option<Splice>, String> {
        let new = new.trim();
        if self.get(rule, what).as_deref() == Some(new) {
            return Ok(None);
        }
        let toggled = |all: Vec<String>, one: &str| -> Vec<String> {
            let mut all: Vec<String> = all.into_iter().filter(|a| a != one).collect();
            if new == "yes" {
                all.push(one.to_owned());
            }
            all
        };
        Ok(match what {
            What::Name => {
                if new.is_empty() {
                    return Err("A rule needs a name".into());
                }
                if (0..self.rules.len()).any(|r| r != rule && self.name(r) == new) {
                    return Err(format!("There already is a rule \"{new}\""));
                }
                Some((self.rules[rule].arg(0).ok_or("This rule has no name")?.at.clone(), name_word(new)))
            }
            What::Value { word, end, measure } => return self.set_value(rule, word, end, measure, new, unit).map(Some),
            What::Within => {
                let skew = self.constraint(rule, "skew").ok_or("This rule sets no skew")?;
                Some(match skew.get("within_diff_pairs") {
                    Some(was) => self.without(was),
                    None => (skew.at.end - 1..skew.at.end - 1, " (within_diff_pairs)".into()),
                })
            }
            What::Side(layer) => {
                let (all, was) = (sides(layer), self.condition(rule));
                let rest = lead(was, &all).map_or(was, |(_, rest)| rest);
                let side = all[SIDES.iter().position(|s| *s == new).ok_or("Unknown side")?].as_str();
                let side = if rest.is_empty() { side.to_owned() } else { format!("({side})") };
                self.set_condition(rule, &joined(&side, rest))
            }
            What::ViaType => {
                let (all, was) = (via_types(), self.condition(rule));
                let rest = lead(was, &all).map_or(was, |(_, rest)| rest);
                let kind = VIAS.iter().position(|s| *s == new).ok_or("Unknown kind of via")?;
                self.set_condition(rule, &if kind == 0 { rest.to_owned() } else { joined(&all[kind - 1], rest) })
            }
            What::On(one) | What::Angle(one) => {
                let mut all = toggled(self.allowed(rule, what).ok_or("Change this rule under Custom Rules")?, one);
                if all.is_empty() {
                    return Err("At least one has to be allowed. A rule that allows none cannot be met".into());
                }
                let order = |a: &String| if a == "F.Cu" { 0 } else { a.parse::<u32>().unwrap_or(1) };
                all.sort_by_key(order);
                let of = |a: String| if matches!(what, What::On(_)) { format!("A.Layer == '{a}'") } else { format!("A.Orientation == {a} deg") };
                let test = self.constraint(rule, "assertion").and_then(|c| c.arg(1)).ok_or("This rule asserts nothing")?;
                Some((test.at.clone(), quote(&all.into_iter().map(of).collect::<Vec<_>>().join(" || "))))
            }
            What::Barred(one) => {
                let was = self.barred(rule).ok_or("Change this rule under Custom Rules")?.into_iter().map(str::to_owned).collect();
                let all = toggled(was, one);
                if all.is_empty() {
                    return Err("At least one kind of via has to be kept out. Remove the rule instead".into());
                }
                let words = if all.len() == 4 { "via".into() } else { VIAS_UNDER.into_iter().filter(|v| all.iter().any(|a| a == v)).collect::<Vec<_>>().join(" ") };
                let c = self.constraint(rule, "disallow").ok_or("This rule keeps nothing out")?;
                Some((c.items[2].at.start..c.items[c.items.len() - 1].at.end, words))
            }
            What::Condition => {
                check_condition(new)?;
                self.set_condition(rule, new)
            }
            What::Layer => self.part(rule, "layer", (!new.is_empty()).then(|| if matches!(new, "outer" | "inner") { new.to_owned() } else { quote(new) })),
            What::Severity => self.part(rule, "severity", (new != LEVELS[0]).then(|| new.to_owned())),
        })
    }
    fn set_value(&self, rule: usize, word: &'static str, end: &'static str, measure: Measure, new: &str, unit: LengthUnit) -> Result<Splice, String> {
        let had = self.constraint(rule, word);
        if new.is_empty() {
            let Some(c) = had else { return Err("There is nothing to take away".into()) };
            let ends = |n: &&Node| matches!(n.key(), "min" | "opt" | "max");
            return match c.get(end) {
                Some(one) if c.items.iter().filter(ends).count() > 1 => Ok(self.without(one)),
                _ if self.sets(rule).len() > 1 => Ok(self.without(c)),
                _ => Err("A rule has to set something. Remove the rule instead".into()),
            };
        }
        let written = figure(new, measure, unit)?;
        if measure != Measure::Ratio && measure != Measure::Count && !end.is_empty() {
            let of = |e: &'static str| if e == end { Some(written.clone()) } else { self.get(rule, What::Value { word, end: e, measure }) };
            let known = |e: &'static str| of(e).and_then(|v| amount(&v));
            for (low, high) in [("min", "opt"), ("opt", "max"), ("min", "max")] {
                if let (Some(a), Some(b)) = (known(low), known(high)) {
                    if a.1 != b.1 {
                        return Err("Lengths and times cannot be mixed in one rule. Remove the other values first".into());
                    }
                    if a.0 > b.0 + 1e-9 {
                        return Err(format!("The {} is above the {}", shown(low), shown(high)));
                    }
                }
            }
        }
        Ok(match had {
            None => self.append(rule, &if end.is_empty() { format!("(constraint {word} {written})") } else { format!("(constraint {word} ({end} {written}))") }),
            Some(c) if end.is_empty() => match c.arg(1) {
                Some(v) => (v.at.start..c.items[c.items.len() - 1].at.end, written),
                None => (c.at.end - 1..c.at.end - 1, format!(" {written}")),
            },
            Some(c) => match c.get(end) {
                Some(e) => {
                    let from = e.arg(0).map_or(e.at.end - 1, |a| a.at.start);
                    (from..e.at.end - 1, if e.arg(0).is_none() { format!(" {written}") } else { written })
                }
                None => {
                    // In the order minimum, best, maximum.
                    let rank = |k: &str| ["min", "opt", "max"].iter().position(|e| *e == k);
                    let next = c.items.iter().find(|n| rank(n.key()) > rank(end) || n.word.is_none() && rank(n.key()).is_none());
                    match next {
                        Some(n) => (n.at.start..n.at.start, format!("({end} {written}) ")),
                        None => (c.at.end - 1..c.at.end - 1, format!(" ({end} {written})")),
                    }
                }
            },
        })
    }

    /// A name that no rule has.
    fn free_name(&self, base: &str) -> String {
        let free = |n: &String| (0..self.rules.len()).all(|r| self.name(r) != n);
        (1..).map(|n| format!("{base} {n}")).find(free).expect("endless")
    }
    /// A new rule at the end of the text.
    pub fn add(&self, page: usize) -> Splice {
        let page = &PAGES[page];
        let when = if page.when.is_empty() { String::new() } else { format!("\t(condition {})\n", quote(page.when)) };
        let rule = format!("(rule {}\n\t{}\n{when})\n", name_word(&self.free_name(page.title)), page.new);
        let end = self.text.len();
        let before = match self.text.trim().is_empty() {
            true => return (0..end, format!("(version 2)\n\n{rule}")),
            // A file of nothing but comments needs its version as well.
            false if read(&self.text).is_some_and(|all| all.is_empty()) => "\n(version 2)\n\n",
            false if self.text.ends_with("\n\n") => "",
            false if self.text.ends_with('\n') => "\n",
            false => "\n\n",
        };
        (end..end, format!("{before}{rule}"))
    }
    /// The same rule once more, below it, with a name of its own.
    pub fn copy(&self, rule: usize) -> Option<Splice> {
        let node = &self.rules[rule];
        let was = self.name(rule);
        // A copy of a copy counts on.
        let base = was.rsplit_once(' ').filter(|(_, n)| n.parse::<u32>().is_ok()).map_or(was, |(b, _)| b);
        let name = node.arg(0)?.at.clone();
        let text = format!("\n\n{}{}{}", &self.text[node.at.start..name.start], name_word(&self.free_name(base)), &self.text[name.end..node.at.end]);
        Some((node.at.end..node.at.end, text))
    }
    /// A rule goes. The comments above it stay, as in KiCad.
    pub fn remove(&self, rule: usize) -> Splice {
        let node = &self.rules[rule];
        let (mut range, _) = self.without(node);
        // One of the blank lines around it goes too.
        let blank_before = self.text[..range.start].ends_with("\n\n") || range.start == 0;
        if blank_before && self.text[range.end..].starts_with('\n') {
            range.end += 1;
        } else if self.text[..range.start].ends_with("\n\n") && self.text[range.end..].is_empty() {
            range.start -= 1;
        }
        (range, String::new())
    }
    /// A rule with the comments that stand right above it.
    fn block(&self, rule: usize) -> Range<usize> {
        let at = &self.rules[rule].at;
        let line = |end: usize| self.text[..end].rfind('\n').map_or(0, |i| i + 1);
        let mut from = line(at.start);
        if !self.text[from..at.start].trim().is_empty() {
            return at.clone();
        }
        while from > 0 {
            let above = line(from - 1);
            if !self.text[above..from].trim_start().starts_with('#') {
                break;
            }
            from = above;
        }
        from..at.end
    }
    /// Changes places with the rule above or below on the page. The last one that fits wins.
    pub fn shift(&self, page: usize, rule: usize, up: bool) -> Option<Splice> {
        let all = self.on(page);
        let at = all.iter().position(|r| *r == rule)?;
        let other = *all.get(if up { at.checked_sub(1)? } else { at + 1 })?;
        let (a, b) = (self.block(rule.min(other)), self.block(rule.max(other)));
        let t = &self.text;
        Some((a.start..b.end, format!("{}{}{}", &t[b.clone()], &t[a.end..b.start], &t[a])))
    }
}

fn shown(end: &str) -> &'static str {
    match end {
        "min" => "least value",
        "opt" => "best value",
        _ => "greatest value",
    }
}
/// The conditions that stand for both sides, the front and the back.
fn sides(layer: &str) -> Vec<String> {
    vec![format!("L == 'F.{layer}' || L == 'B.{layer}'"), format!("L == 'F.{layer}'"), format!("L == 'B.{layer}'")]
}
fn via_types() -> Vec<String> {
    VIAS[1..].iter().map(|v| format!("A.Via_Type == '{v}'")).collect()
}
/// Which of these a condition starts with, joined by `&&` to the rest of it.
fn lead<'a>(condition: &'a str, all: &[String]) -> Option<(usize, &'a str)> {
    all.iter().enumerate().find_map(|(n, one)| {
        if condition.trim() == one || condition.trim() == format!("({one})") {
            return Some((n, ""));
        }
        let rest = condition.strip_prefix(&format!("({one})")).or_else(|| condition.strip_prefix(one.as_str()).filter(|_| !one.contains("||")))?;
        let rest = rest.trim_start().strip_prefix("&&")?.trim();
        // `a && b || c` is not a condition on b alone.
        (!tops(rest).contains("||")).then_some((n, rest))
    })
}
fn joined(first: &str, rest: &str) -> String {
    match rest {
        "" => first.to_owned(),
        rest if tops(rest).contains("||") => format!("{first} && ({rest})"),
        rest => format!("{first} && {rest}"),
    }
}
/// What stands outside brackets and quotes.
fn tops(s: &str) -> String {
    let (mut depth, mut quoted) = (0, false);
    s.chars()
        .filter(|c| {
            match c {
                '\'' => quoted = !quoted,
                '(' if !quoted => depth += 1,
                ')' if !quoted => depth -= 1,
                _ => return depth == 0 && !quoted,
            }
            false
        })
        .collect()
}
/// What would keep KiCad from reading a condition at all.
pub(super) fn check_condition(s: &str) -> Result<(), String> {
    let (mut depth, mut quoted) = (0i32, false);
    for c in s.chars() {
        match c {
            '\'' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return Err("A ) in the condition closes nothing".into());
        }
    }
    let bare = tops(s);
    if quoted {
        Err("A ' is missing in the condition".into())
    } else if depth > 0 {
        Err("A ( in the condition is never closed".into())
    } else if ["&&", "||", "==", "!=", "!", "<", ">"].iter().any(|e| bare.trim_end().ends_with(e)) || ["&&", "||", "==", "<", ">"].iter().any(|e| bare.trim_start().starts_with(e)) && !s.starts_with(['(', '\'']) {
        Err("The condition is not complete".into())
    } else {
        Ok(())
    }
}
/// A value as a figure in mm or ps, and whether it is a time.
fn amount(written: &str) -> Option<(f64, bool)> {
    for (unit, by, late) in [("mm", 1., false), ("mil", 0.0254, false), ("in", 25.4, false), ("ps", 1., true), ("fs", 0.001, true)] {
        if let Some(v) = written.strip_suffix(unit) {
            return v.trim().parse::<f64>().ok().map(|v| (v * by, late));
        }
    }
    None
}
/// A value as it goes into the file. A bare length gets the unit in use.
fn figure(typed: &str, measure: Measure, unit: LengthUnit) -> Result<String, String> {
    let lower = typed.to_lowercase().replace(' ', "");
    match measure {
        Measure::Count => match lower.parse::<u32>() {
            Ok(n) => Ok(n.to_string()),
            _ => Err(format!("\"{typed}\" is not a whole number")),
        },
        Measure::Ratio => match lower.replace(',', ".").parse::<f64>() {
            Ok(v) if v > 0. && v.is_finite() => Ok(super::plain(v)),
            _ => Err(format!("\"{typed}\" is not a number above zero")),
        },
        Measure::Late if lower.ends_with("ps") || lower.ends_with("fs") => match amount(&lower) {
            Some((v, _)) if v.is_finite() => Ok(lower),
            _ => Err(format!("\"{typed}\" is not a time")),
        },
        _ => {
            let mm = length_in(typed, unit)?;
            // What KiCad reads as it stands stays as it was typed.
            if amount(&lower).is_some_and(|a| !a.1 && a.0.is_finite()) {
                return Ok(lower);
            }
            Ok(match unit {
                LengthUnit::Mm => format!("{}mm", super::plain(mm)),
                LengthUnit::Mil => format!("{}mil", super::trim(format!("{:.5}", mm / 0.0254))),
                LengthUnit::In => format!("{}in", super::trim(format!("{:.8}", mm / 25.4))),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(title: &str) -> usize {
        PAGES.iter().position(|p| p.title == title).unwrap()
    }
    fn change(text: &mut String, of: impl FnOnce(&Rules) -> Option<Splice>) {
        let rules = Rules::read(text);
        assert!(rules.readable, "{text}");
        if let Some((range, new)) = of(&rules) {
            text.replace_range(range, &new);
        }
        assert!(Rules::read(text).readable, "{text}");
    }
    fn what(page: &str, label: &str) -> What {
        heads(at(page)).into_iter().find(|h| h.label == label).unwrap().what
    }

    #[test]
    fn a_new_rule_of_every_page_reads_back_on_that_page() {
        let mut text = String::new();
        for page in 0..PAGES.len() {
            change(&mut text, |r| Some(r.add(page)));
            let rules = Rules::read(&text);
            let new = rules.rules.len() - 1;
            assert!(rules.pages(new).contains(&page), "{} is on {:?}", PAGES[page].title, rules.pages(new));
            // Every value the page has a column for was read.
            for h in heads(page) {
                if !matches!(h.what, What::Layer) && !(matches!(h.what, What::Value { end, .. } if end != "min") && PAGES[page].heads.len() == 3) {
                    assert!(rules.get(new, h.what).is_some(), "{}: {}", PAGES[page].title, h.label);
                }
            }
        }
        assert!(text.starts_with("(version 2)\n\n(rule \"Minimum clearance 1\"\n\t(constraint clearance (min 0.2mm))\n)\n\n(rule "));
    }

    #[test]
    fn an_edit_leaves_comments_and_unknown_words() {
        let mut text = "# mine\n(version 1)\n# about HV\n(rule HV # not a comment\n\t# why\n\t(constraint clearance (min 1.5mm))\n\t(condition \"A.NetClass == 'HV'\"))\n(rule other (constraint zone_connection solid))\n".replace(" # not a comment", "");
        let (page, least) = ("Minimum clearance", what("Minimum clearance", "At least"));
        assert_eq!(Rules::read(&text).on(at(page)), [0]);
        change(&mut text, |r| r.set(0, least, "2", LengthUnit::Mm).unwrap());
        change(&mut text, |r| r.set(0, What::Severity, "warning", LengthUnit::Mm).unwrap());
        change(&mut text, |r| r.set(0, What::Layer, "outer", LengthUnit::Mm).unwrap());
        change(&mut text, |r| r.set(0, What::Name, "High voltage", LengthUnit::Mm).unwrap());
        assert_eq!(
            text,
            "# mine\n(version 1)\n# about HV\n(rule \"High voltage\"\n\t# why\n\t(constraint clearance (min 2mm))\n\t(condition \"A.NetClass == 'HV'\")\n\t(severity warning)\n\t(layer outer)\n)\n(rule other (constraint zone_connection solid))\n"
        );
        change(&mut text, |r| r.set(0, What::Severity, "as set", LengthUnit::Mm).unwrap());
        change(&mut text, |r| r.set(0, What::Condition, "", LengthUnit::Mm).unwrap());
        change(&mut text, |r| r.set(0, What::Layer, "", LengthUnit::Mm).unwrap());
        assert_eq!(text, "# mine\n(version 1)\n# about HV\n(rule \"High voltage\"\n\t# why\n\t(constraint clearance (min 2mm))\n)\n(rule other (constraint zone_connection solid))\n");
        change(&mut text, |r| Some(r.remove(0)));
        assert_eq!(text, "# mine\n(version 1)\n# about HV\n(rule other (constraint zone_connection solid))\n");
    }

    #[test]
    fn values_come_go_and_keep_their_order() {
        let mut text = "(version 2)\n(rule a (constraint track_width (opt 0.3mm)))\n".to_owned();
        let page = "Minimum track width";
        let (least, best, most) = (what(page, "At least"), what(page, "Best"), what(page, "At most"));
        change(&mut text, |r| r.set(0, most, "20 mil", LengthUnit::Mm).unwrap());
        change(&mut text, |r| r.set(0, least, "8", LengthUnit::Mil).unwrap());
        assert_eq!(text, "(version 2)\n(rule a (constraint track_width (min 8mil) (opt 0.3mm) (max 20mil)))\n");
        let rules = Rules::read(&text);
        assert!(rules.set(0, least, "1", LengthUnit::Mm).unwrap_err().contains("above"));
        assert!(rules.set(0, least, "wide", LengthUnit::Mm).is_err());
        assert!(rules.set(0, least, "5ps", LengthUnit::Mm).is_err());
        change(&mut text, |r| r.set(0, best, "", LengthUnit::Mm).unwrap());
        change(&mut text, |r| r.set(0, least, "", LengthUnit::Mm).unwrap());
        assert_eq!(text, "(version 2)\n(rule a (constraint track_width (max 20mil)))\n");
        assert!(Rules::read(&text).set(0, most, "", LengthUnit::Mm).is_err());
        // The first value of another kind makes it a rule of pairs.
        change(&mut text, |r| r.set(0, what("Differential pair routing", "Gap best"), "0.15", LengthUnit::Mm).unwrap());
        assert_eq!(Rules::read(&text).pages(0), [at("Differential pair routing")]);
    }

    #[test]
    fn a_length_may_be_a_time_but_not_both() {
        let mut text = "(version 2)\n(rule a\n\t(constraint length (max 200ps))\n)\n".to_owned();
        let (least, most) = (what("Absolute length", "At least"), what("Absolute length", "At most"));
        change(&mut text, |r| r.set(0, least, "150 ps", LengthUnit::Mm).unwrap());
        assert!(text.contains("(constraint length (min 150ps) (max 200ps))"));
        assert!(Rules::read(&text).set(0, most, "30", LengthUnit::Mm).unwrap_err().contains("mixed"));
    }

    #[test]
    fn the_side_and_the_kind_of_via_lead_the_condition() {
        let mut text = "(version 2)\n(rule a\n\t(constraint silk_clearance (min 0.2mm))\n\t(condition \"A.Type == 'Text' || B.Type == 'Text'\")\n)\n".to_owned();
        let side = what("Silk to solder mask clearance", "Side");
        assert_eq!(Rules::read(&text).pages(0), [at("Silk to silk clearance")]);
        assert_eq!(Rules::read(&text).get(0, side), None);
        change(&mut text, |r| r.set(0, side, "front", LengthUnit::Mm).unwrap());
        assert!(text.contains("\"(L == 'F.Mask') && (A.Type == 'Text' || B.Type == 'Text')\""), "{text}");
        assert_eq!(Rules::read(&text).pages(0), [at("Silk to solder mask clearance")]);
        change(&mut text, |r| r.set(0, side, "both", LengthUnit::Mm).unwrap());
        assert!(text.contains("\"(L == 'F.Mask' || L == 'B.Mask') && (A.Type"), "{text}");
        assert_eq!(Rules::read(&text).get(0, side).as_deref(), Some("both"));

        let mut text = "(version 2)\n(rule v\n\t(constraint via_diameter (min 0.4mm))\n\t(constraint hole_size (min 0.2mm))\n)\n".to_owned();
        change(&mut text, |r| r.set(0, What::ViaType, "Micro", LengthUnit::Mm).unwrap());
        change(&mut text, |r| r.set(0, What::ViaType, "Blind", LengthUnit::Mm).unwrap());
        assert!(text.contains("(condition \"A.Via_Type == 'Blind'\")"));
        change(&mut text, |r| r.set(0, What::ViaType, "any", LengthUnit::Mm).unwrap());
        assert!(!text.contains("condition"));
    }

    #[test]
    fn layers_angles_and_vias_are_ticked() {
        let mut text = "(version 2)\n(rule a\n\t(constraint assertion \"A.Layer == 'F.Cu'\")\n)\n(rule b (constraint assertion \"A.Orientation == 90 deg\"))\n(rule c (constraint disallow via) (condition \"A.Pad_Type == 'SMD'\"))\n(rule d (constraint disallow track))\n".to_owned();
        let rules = Rules::read(&text);
        assert_eq!([rules.pages(0), rules.pages(1), rules.pages(2)], [[at("Permitted layers")], [at("Allowed orientation")], [at("Vias under SMD pads")]]);
        assert!(!rules.open(3, What::Barred("micro_via")) && rules.get(3, What::Barred("micro_via")).is_none());
        assert!(rules.set(0, What::On("F.Cu"), "no", LengthUnit::Mm).is_err());
        change(&mut text, |r| r.set(0, What::On("B.Cu"), "yes", LengthUnit::Mm).unwrap());
        change(&mut text, |r| r.set(1, What::Angle("0"), "yes", LengthUnit::Mm).unwrap());
        change(&mut text, |r| r.set(2, What::Barred("micro_via"), "no", LengthUnit::Mm).unwrap());
        assert!(text.contains("\"A.Layer == 'F.Cu' || A.Layer == 'B.Cu'\"") && text.contains("\"A.Orientation == 0 deg || A.Orientation == 90 deg\""));
        assert!(text.contains("(constraint disallow through_via blind_via buried_via)"));
        change(&mut text, |r| r.set(2, What::Barred("micro_via"), "yes", LengthUnit::Mm).unwrap());
        assert!(text.contains("(constraint disallow via)"));
    }

    #[test]
    fn rules_change_places_with_their_comments_and_copies_count_on() {
        let mut text = "(version 2)\n\n# one\n(rule a 1)\n".replace("a 1", "\"a 1\" (constraint clearance (min 1mm))") + "\n(rule x (constraint creepage (min 1mm)))\n\n# two\n# more\n(rule b (constraint clearance (min 2mm)))\n";
        let page = at("Minimum clearance");
        change(&mut text, |r| r.shift(page, 0, false));
        assert_eq!(text, "(version 2)\n\n# two\n# more\n(rule b (constraint clearance (min 2mm)))\n\n(rule x (constraint creepage (min 1mm)))\n\n# one\n(rule \"a 1\" (constraint clearance (min 1mm)))\n");
        assert!(Rules::read(&text).shift(page, 0, true).is_none());
        change(&mut text, |r| r.copy(2));
        assert!(text.ends_with("(rule \"a 1\" (constraint clearance (min 1mm)))\n\n(rule \"a 2\" (constraint clearance (min 1mm)))\n"), "{text}");
    }

    #[test]
    fn text_with_a_fault_is_left_alone() {
        for bad in ["(version 2)\n(rule a (constraint clearance (min 1mm))\n", "(rule a (constraint clearance (min 1mm)))", "(version 2)\n(rule \"a (constraint x))"] {
            assert!(!Rules::read(bad).readable, "{bad}");
        }
        for bad in ["A.NetClass == 'x", "(A.x", "A.x)", "A.x ==", "&& A.x"] {
            assert!(check_condition(bad).is_err(), "{bad}");
        }
        for good in ["", "A.NetClass == 'x)' && !B.isPlated()", "!A.isPlated()", "(A.x == 1) || B.y"] {
            assert!(check_condition(good).is_ok(), "{good}");
        }
    }
}
