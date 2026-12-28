//! Replace text on every sheet of the schematic: labels, sheet pins, text and the fields of parts.
//! References are left to Annotate, power symbols and the names of sheets to their own dialogs.
use super::{find::{GAP, plain}, *};
use crate::editors::sexpr::{self, Sexpr};
use std::collections::BTreeSet;

/// One piece of text there is, or would be, something to replace in.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    pub text: String,
    /// What it is and where.
    pub rest: String,
    /// It names a net or a bus.
    pub net: bool,
    /// The nets in it, if it is a bus.
    members: Vec<String>,
    /// The item it is on, by file and UUID, which of its texts it is, and the UUID of a sheet pin.
    of: (PathBuf, String, usize, String),
    /// The buses with another name that it would leave.
    leaves: BTreeSet<String>,
}
impl Line {
    fn new(text: String, rest: String, net: bool, aliases: &HashMap<String, Vec<String>>) -> Self {
        let members = if net { crate::engine::members(&text, aliases) } else { Vec::new() };
        Self { text, rest, net, members, of: Default::default(), leaves: BTreeSet::new() }
    }
    fn row(&self) -> String {
        [plain(&self.text), self.rest.clone()].join(GAP)
    }
    pub fn changed(&self, old: &str, new: &str) -> String {
        let new = plain(&self.text.replace(old, new));
        [plain(&self.text), "→".into(), new, self.rest.clone()].join(GAP)
    }
}

/// Every text of `item` that Replace may change, whether it names a net, and the UUID of a sheet pin.
fn texts(item: &mut Sexpr, each: &mut dyn FnMut(&str, bool, &str, &mut Sexpr)) {
    let kind = match item.key() {
        "label" => ("label", true),
        "global_label" => ("global label", true),
        "hierarchical_label" => ("hierarchical label", true),
        "text" | "text_box" => ("text", false),
        "sheet" => {
            for pin in item.items_mut().iter_mut().filter(|n| n.key() == "pin") {
                let id = pin.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
                if let Some(name) = pin.items_mut().get_mut(1) {
                    each("sheet pin", true, &id, name);
                }
            }
            return;
        }
        "symbol" => {
            let fields = || item.all("property").map(|p| (p.arg(0), p.arg(1)));
            let reference = fields().find(|f| f.0 == "Reference").map(|f| f.1).unwrap_or_default();
            if reference.starts_with('#') {
                return;
            }
            for field in item.items_mut().iter_mut().filter(|n| n.key() == "property") {
                let key = field.arg(0);
                if key != "Reference" && !key.starts_with("ki_") && let Some(value) = field.items_mut().get_mut(2) {
                    each(&format!("{key} of {reference}"), false, "", value);
                }
            }
            return;
        }
        _ => return,
    };
    if let Some(text) = item.items_mut().get_mut(1) {
        each(kind.0, kind.1, "", text);
    }
}

/// The lines with `old`. A net leaves a bus that has it, but not `old` in its own name.
fn matching(mut lines: Vec<Line>, old: &str) -> Vec<Line> {
    let mut buses_of: HashMap<String, BTreeSet<String>> = HashMap::new();
    for bus in lines.iter().filter(|l| l.net && !l.text.contains(old)) {
        for net in bus.members.iter().filter(|n| n.contains(old)) {
            buses_of.entry(net.clone()).or_default().insert(bus.text.clone());
        }
    }
    lines.retain(|l| l.text.contains(old));
    for line in lines.iter_mut().filter(|l| l.net) {
        line.leaves = buses_of.get(&line.text).cloned().unwrap_or_default();
    }
    lines
}

fn bus_aliases(sheet: &Sexpr) -> HashMap<String, Vec<String>> {
    sheet.all("bus_alias").filter_map(|alias| {
        let members = alias.get("members")?.items().iter().skip(1)
            .map(|member| shown(&member.text(), true)).collect();
        Some((alias.arg(0).trim().to_owned(), members))
    }).collect()
}

/// The aliases that count on a sheet: the project's list, or else its own and then those of the other `sheets`.
fn aliases_on(own: &Sexpr, sheets: &[(PathBuf, Sexpr)], project: &Option<Vec<(String, Vec<String>)>>) -> HashMap<String, Vec<String>> {
    if let Some(all) = project {
        return all.iter().map(|(name, members)| (name.clone(), members.iter().map(|m| shown(m, true)).collect())).collect();
    }
    let mut out = bus_aliases(own);
    for (name, members) in sheets.iter().flat_map(|s| bus_aliases(&s.1)) {
        out.entry(name).or_insert(members);
    }
    out
}

/// Whether there is something to replace in it. A lone `~` stands for an empty field.
fn has_text(text: &str) -> bool {
    !text.trim().is_empty() && text != "~"
}
/// A net's name as it is read. In the file a slash in it is `{slash}`.
fn shown(raw: &str, net: bool) -> String {
    if net { raw.replace("{slash}", "/") } else { raw.to_owned() }
}
fn filed(text: &str, net: bool) -> String {
    if net { text.replace('/', "{slash}") } else { text.to_owned() }
}

/// The items of a sheet with `new` for `old`, each once, and how many texts that changes.
fn replaced(sheet: &Sexpr, old: &str, new: &str) -> Result<(Vec<Sexpr>, usize), String> {
    let (mut out, mut count, mut blank) = (vec![], 0, None);
    for item in sheet.items() {
        let mut now = item.clone();
        let before = count;
        texts(&mut now, &mut |what, net, _, atom| {
            let text = shown(&atom.text(), net);
            if has_text(&text) && text.contains(old) {
                let to = text.replace(old, new);
                if net && to.trim().is_empty() {
                    blank = Some(format!("The {what} {text} would have no name left"));
                }
                *atom = sexpr::quote(&filed(&to, net));
                count += 1;
            }
        });
        if count > before {
            out.push(now);
        }
    }
    blank.map_or(Ok((out, count)), Err)
}

impl KicadBloodPane {
    /// Opens the sheets of the schematic that an agent has changed while nobody has them open: their changes are
    /// neither on disk nor in any pane, so what reads the sheets would miss them, and what writes them undo them.
    pub(super) fn take_in_sheets(&mut self) -> Result<(), String> {
        let _turn = crate::engine::person_turn();
        let mut taken: Vec<PathBuf> = vec![];
        // Such a sheet can name others that the tree does not have yet.
        loop {
            let Some(tree) = &self.hierarchy.tree else { return Ok(()) };
            let files = tree.unique_files();
            let apart = crate::engine::unsaved_apart().map_err(|e| format!("Cannot tell whether an agent has changed a sheet: {e}. Try again"))?;
            let changed: Vec<_> = files.into_iter().filter(|f| apart.iter().any(|a| is_file(f, a))).collect();
            if changed.is_empty() {
                return Ok(());
            }
            for file in changed {
                let why = |e: String| format!("Cannot read what an agent has changed in {}: {e}. Try again", file.display());
                if taken.contains(&file) {
                    return Err(why("the engine keeps it".into()));
                }
                // Opening alone gives what is on disk when the engine is busy. Reading the text takes its copy or says so.
                if !self.open_schematics().any(|s| is_file(&file, s.doc.path())) {
                    let sheet = Sheet::new(Sheet::load(&file, self.canvas_frame.get())?);
                    self.parked_schematics.insert(file.clone(), sheet);
                }
                let sheet = self.open_schematics().find(|s| is_file(&file, s.doc.path())).ok_or("A sheet was closed meanwhile")?;
                sheet.doc.text().map_err(why)?;
                sheet.refresh()?;
                taken.push(file);
            }
            self.reread_tree()?;
        }
    }
    /// The sheets of the schematic as they are now, with what is not saved yet, here, in another pane or by an agent.
    pub(super) fn sheets_now(&mut self) -> Result<Vec<(PathBuf, Sexpr)>, String> {
        self.take_in_sheets()?;
        let files = self.hierarchy.tree.as_ref().ok_or("Open a schematic first")?.unique_files();
        let mut out = vec![];
        for file in files {
            let text = match self.open_schematics().find(|s| is_file(&file, s.doc.path())) {
                Some(sheet) => sheet.doc.text()?,
                None => crate::engine::text_of(&file)?,
            };
            let sheet = sexpr::parse(&text).map_err(|e| format!("{}: {e:?}", file.display()))?;
            out.push((file, sheet));
        }
        Ok(out)
    }
    /// Change these sheets, open or not: all of them or none, in one undo step. Who works out the change from what
    /// the sheets are holds `person_turn` from that reading on, or an agent's change in between is undone.
    pub(super) fn on_sheets(&mut self, files: &[PathBuf], mut change: impl FnMut(&PathBuf, &mut Document) -> Result<(), String>) -> Result<(), String> {
        let _turn = crate::engine::person_turn();
        for file in files {
            if !self.open_schematics().any(|s| is_file(file, s.doc.path())) {
                let sheet = Sheet::new(Sheet::load(file, self.canvas_frame.get())?);
                self.parked_schematics.insert(file.clone(), sheet);
            }
        }
        crate::engine::steps::together(|| {
            let mut done: Vec<&PathBuf> = vec![];
            for file in files {
                let sheet = self.open_schematics().find(|s| is_file(file, s.doc.path())).ok_or("A sheet was closed meanwhile")?;
                let before = sheet.doc.history().last();
                let changed = change(file, &mut sheet.doc);
                // One that already is as asked has no step to take back.
                if sheet.doc.history().last() != before {
                    done.push(file);
                }
                if let Err(e) = changed {
                    let mut why = format!("{}: {e}. Nothing was changed", file.display());
                    for file in done {
                        let undone = self.open_schematics().find(|s| is_file(file, s.doc.path())).map(|s| s.doc.take_back().and_then(|_| s.refresh()));
                        if let Some(Err(e)) = undone {
                            why = format!("{why}, but {} could not be put back: {e}", file.display());
                        }
                    }
                    return Err(why);
                }
                sheet.refresh()?;
            }
            Ok(())
        })?;
        self.refresh(EditorMode::Schematic)
    }
    fn lines(&self, sheets: &[(PathBuf, Sexpr)]) -> Vec<Line> {
        let mut out = vec![];
        let settings = self.hierarchy.tree.as_ref().and_then(|t| std::fs::read(t.root_file.with_extension("kicad_pro")).ok());
        let project = settings.and_then(|b| crate::engine::project_aliases(&crate::engine::jsonc::parse(&b).ok()?));
        for (file, sheet) in sheets {
            let mut sheet = sheet.clone();
            let nodes = self.hierarchy.tree.as_ref().map(|t| t.find_by_file(file)).unwrap_or_default();
            let names: Vec<_> = nodes.iter().map(|n| n.name.as_str()).collect();
            let on = names.join(", ");
            let aliases = aliases_on(&sheet, sheets, &project);
            for item in sheet.items_mut() {
                let (id, mut nth) = (item.get("uuid").map(|u| u.arg(0)).unwrap_or_default(), 0);
                texts(item, &mut |what, net, pin, atom| {
                    let text = shown(&atom.text(), net);
                    nth += 1;
                    if has_text(&text) {
                        let line = Line::new(text, format!("{what}{GAP}{on}"), net, &aliases);
                        out.push(Line { of: (file.clone(), id.clone(), nth, pin.to_owned()), ..line });
                    }
                });
            }
        }
        out.sort_by_cached_key(|l| (crate::editors::library::natural(&l.text), l.rest.clone(), l.of.clone()));
        out
    }
    pub(super) fn open_replace(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Replace works on schematics. The board gets its names from there".into());
        }
        let sheets = self.sheets_now()?;
        let lines = self.lines(&sheets);
        let choices = lines.iter().map(Line::row).collect();
        self.prompt = Some(Prompt { ask: Ask::Replace(lines), value: String::new(), choices, typed: false, at: None });
        Ok(())
    }
    /// What to put for `old`, with every place it is in shown.
    pub(super) fn ask_with(&mut self, old: String, lines: Vec<Line>) -> Result<(), String> {
        let lines = matching(lines, &old);
        let warning = lines.iter().find(|l| !l.leaves.is_empty()).map(|l| {
            let (net, buses) = (&l.text, l.leaves.iter().map(String::as_str).collect::<Vec<_>>());
            match buses[..] {
                [bus] => format!("{net} is part of the bus {bus}, which keeps its name. Under another name {net} is no longer connected to it"),
                _ => format!("{net} is part of the buses {}, which keep their names. Under another name {net} is no longer connected to them", buses.join(", ")),
            }
        });
        if lines.is_empty() {
            return Err(format!("Not found: {old} (capitals count)"));
        }
        let choices = lines.iter().map(Line::row).collect();
        self.prompt = Some(Prompt { ask: Ask::With { old, lines }, value: String::new(), choices, typed: false, at: None });
        self.message = warning;
        Ok(())
    }
    /// On all sheets or none. One undo step, and Save writes them all. When it would no longer change what was
    /// `seen`, as sheets can be edited elsewhere meanwhile, it shows that and asks again.
    pub(super) fn replace(&mut self, old: &str, new: &str, seen: &[Line]) -> Result<(), String> {
        if new.is_empty() {
            return Err(format!("Nothing was replaced. Type what to put for {old}"));
        }
        // No agent changes a sheet between this reading and the writing below.
        let _turn = crate::engine::person_turn();
        let sheets = self.sheets_now()?;
        let now = self.lines(&sheets);
        if matching(now.clone(), old) != seen {
            self.ask_with(old.to_owned(), now)?;
            if let Some(prompt) = &mut self.prompt {
                (prompt.value, prompt.typed) = (new.to_owned(), true);
                prompt.preview();
            }
            let news = "The sheets were changed meanwhile. Nothing was replaced yet: this is what there is now";
            self.message = Some(self.message.take().map_or(news.to_owned(), |warning| format!("{news}. {warning}")));
            return Ok(());
        }
        let (mut plan, mut count) = (vec![], 0);
        for (file, sheet) in sheets {
            let (items, n) = replaced(&sheet, old, new)?;
            if n > 0 {
                plan.push((file, items));
                count += n;
            }
        }
        let edits: HashMap<PathBuf, Vec<Sexpr>> = plan.into_iter().collect();
        let files: Vec<PathBuf> = edits.keys().cloned().collect();
        self.on_sheets(&files, |file, doc| doc.rewrite("Replace text", &edits[file]))?;
        let s = |n: usize| if n == 1 { "" } else { "s" };
        self.message = Some(format!(
            "Replaced {old} with {new} in {count} place{} on {} sheet{}",
            s(count), files.len(), s(files.len()),
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{HashMap, Line, aliases_on, bus_aliases, matching, replaced, sexpr, texts};

    fn left_behind(lines: &[Line], old: &str) -> Option<(String, String)> {
        matching(lines.to_vec(), old).into_iter().find_map(|l| Some((l.text, l.leaves.into_iter().next()?)))
    }
    #[test]
    fn what_was_seen_is_told_from_what_is_there_now() {
        let line = |text: &str, id: &str, nth| Line { of: ("a".into(), id.into(), nth, String::new()), ..Line::new(text.into(), "label".into(), true, &HashMap::new()) };
        let seen = matching(vec![line("OLD", "x", 1), line("OTHER", "y", 1)], "OLD");
        let same = |now: Vec<Line>| matching(now, "OLD") == seen;
        assert!(same(vec![line("OLD", "x", 1), line("ELSE", "y", 1), line("NEW", "z", 1)]));
        // Another one, the same text on another item or in another place of it, and a bus that it would leave.
        assert!(!same(vec![line("OLD", "x", 1), line("OLD", "y", 1)]));
        assert!(!same(vec![line("KEEP", "x", 1), line("OLD", "y", 1)]));
        assert!(!same(vec![line("OLD", "x", 2)]));
        let bus = Line { members: vec!["OLD".into()], ..line("{DATA}", "z", 1) };
        assert!(!same(vec![line("OLD", "x", 1), bus.clone()]));
        // One more bus, and another pin in the same place on its sheet.
        let more = Line { text: "{MORE}".into(), ..bus.clone() };
        let with = |buses: &[&Line]| matching([line("OLD", "x", 1)].into_iter().chain(buses.iter().map(|b| (*b).clone())).collect(), "OLD");
        assert_ne!(with(&[&bus]), with(&[&bus, &more]));
        assert_eq!(with(&[&more, &bus]), with(&[&bus, &more]));
        let mut pins = vec![];
        for id in ["p", "q"] {
            texts(&mut sexpr::parse(&format!(r#"(sheet (uuid "s") (pin "OLD" input (uuid "{id}")))"#)).unwrap(), &mut |_, _, pin, _| pins.push(pin.to_owned()));
        }
        assert_eq!(pins, ["p", "q"]);
    }


    #[test]
    fn labels_pins_and_fields_change_and_references_do_not() {
        let sheet = sexpr::parse(
            r##"(kicad_sch (label "CK" (at 1 2 0)) (hierarchical_label "CK{slash}2") (label "ck")
                (sheet (property "Sheetname" "CK") (pin "CK{slash}2" input) (pin "D" input))
                (symbol (property "Reference" "CK1") (property "Value" "CK CK"))
                (symbol (property "Reference" "#PWR1") (property "Value" "CK")))"##,
        )
        .unwrap();
        let (items, n) = replaced(&sheet, "CK", "A/B").unwrap();
        let now: Vec<_> = items.iter().map(|i| i.compact()).collect();
        assert_eq!(n, 4);
        assert_eq!(now, [
            r#"(label "A{slash}B" (at 1 2 0))"#,
            r#"(hierarchical_label "A{slash}B{slash}2")"#,
            r#"(sheet (property "Sheetname" "CK") (pin "A{slash}B{slash}2" input) (pin "D" input))"#,
            r#"(symbol (property "Reference" "CK1") (property "Value" "A/B A/B"))"#,
        ]);
        assert_eq!(replaced(&sheet, "K/2", "Z").unwrap().1, 2);
        // An empty field is not in the list, so it stays as it is.
        let sheet_with_none = sexpr::parse(r#"(kicad_sch (text "A~B") (symbol (property "Reference" "R1") (property "Datasheet" "~") (property "Value" " ")))"#).unwrap();
        let (items, n) = replaced(&sheet_with_none, "~", "X").unwrap();
        assert_eq!((n, items.len(), items[0].compact().as_str()), (1, 1, r#"(text "AXB")"#));
        assert_eq!(replaced(&sheet_with_none, " ", "X").unwrap().1, 0);
        assert!(replaced(&sheet, "D", " ").unwrap_err().contains("no name left"));
    }
    #[test]
    fn a_net_that_would_leave_its_bus_is_told() {
        let lines = ["VTH2", "VTH[1..4]", "CK", "{CK D}"].map(|t| Line::new(t.into(), String::new(), true, &HashMap::new()));
        assert_eq!(left_behind(&lines, "VTH2"), Some(("VTH2".into(), "VTH[1..4]".into())));
        assert_eq!(left_behind(&lines, "VTH"), None);
        assert_eq!(left_behind(&lines, "CK"), None);
    }
    #[test]
    fn alias_warning_uses_the_definition_on_the_bus_sheet() {
        let sheet = sexpr::parse(r#"(kicad_sch
            (bus_alias "IO" (members "D[0..3]" "A{slash}B"))
            (bus_alias "PORT" (members "{IO}" "CK")))"#).unwrap();
        let aliases = bus_aliases(&sheet);
        let check = |map| {
            let lines = ["{PORT}", "D2", "A/B"].map(|name| Line::new(name.into(), String::new(), true, map));
            assert_eq!(left_behind(&lines, "D2").is_some(), !map.is_empty());
            assert_eq!(left_behind(&lines, "A/B").is_some(), !map.is_empty());
        };
        check(&aliases);
        check(&HashMap::new());
    }

    #[test]
    fn a_bus_has_the_aliases_of_the_project() {
        let sheet = |text: &str| sexpr::parse(&format!("(kicad_sch {text})")).unwrap();
        let sheets = [("a", ""), ("b", r#"(bus_alias "DATA" (members "D0" "A{slash}B"))"#)].map(|(f, t)| (f.into(), sheet(t)));
        let told = |project| {
            let aliases = aliases_on(&sheets[0].1, &sheets, &project);
            let lines = ["{DATA}", "D0", "A/B", "E0"].map(|name| Line::new(name.into(), String::new(), true, &aliases));
            ["D0", "A/B", "E0"].map(|n| left_behind(&lines, n).is_some())
        };
        assert_eq!(told(None), [true, true, false]);
        assert_eq!(told(Some(vec![])), [false; 3]);
        assert_eq!(told(Some(vec![("DATA".into(), vec!["E0".into()])])), [false, false, true]);
        let own = sheet(r#"(bus_alias "DATA" (members "OWN"))"#);
        assert_eq!(aliases_on(&own, &sheets, &None)["DATA"], ["OWN"]);
        assert_eq!(aliases_on(&sheet(r#"(bus_alias " DATA " (members "OWN"))"#), &sheets, &None)["DATA"], ["OWN"]);
    }

    #[test]
    fn the_change_is_shown_before_it_is_made() {
        let line = Line::new("VTH2".into(), "label   MCU".into(), true, &HashMap::new());
        assert_eq!(line.changed("VTH", "LVL"), "VTH2   →   LVL2   label   MCU");
    }
}
