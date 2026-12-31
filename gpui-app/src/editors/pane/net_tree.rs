//! KiCad's Net Navigator: every net of the schematic, the sheets it is on and what is on it there. A click goes there.
use super::*;
use crate::engine::{net_shown, net_tree::{NetThing, NetTree, OnNet}, SchHighlightTarget};
use crate::ui::{Icon, icon, tooltip};
use gpui::{ClickEvent, ScrollStrategy, SharedString, UniformListScrollHandle, uniform_list};
use std::rc::Rc;

/// The net, the copy of a sheet, and the thing on it, each down to where it is one.
pub(super) type At = (String, Option<String>, Option<usize>);

#[derive(Clone, Debug, PartialEq)]
struct Row {
    at: At,
    text: SharedString,
    /// Whether it is unfolded, if there is something to unfold.
    open: Option<bool>,
}
/// What the rows were made for: the net that stands out, and the unit of length.
type For = (Option<String>, crate::engine::LengthUnit);

#[derive(Default)]
pub(super) struct Navigator {
    pub(super) open: bool,
    pub(super) typing: bool,
    filter: String,
    /// The filter is a regular expression, and not a part of the name or one with `*` and `?`.
    regex: bool,
    pub(super) nets: NetTree,
    /// The sheets as they were when the nets were read, and the first of them.
    read: crate::engine::net_tree::SheetMarks,
    root: PathBuf,
    /// The sheets and the project as they were when it was last looked whether they have changed.
    seen: Vec<(PathBuf, u64, bool)>,
    /// They are to be read, and are being read on another thread, and how often that failed in a row.
    pub(super) ask: bool,
    pub(super) reading: bool,
    /// Something waits for them, also while the navigator is closed.
    pub(super) wanted: bool,
    failed: u32,
    /// Why, the last time.
    why: String,
    /// The row that is gone to once the list is up to date.
    going: Option<At>,
    /// The revisions of the sheets open here that the other panes were last told of.
    told: Vec<u64>,
    /// The nets that are folded, and the sheets that are not.
    folded: HashSet<String>,
    unfolded: HashSet<(String, String)>,
    pub(super) chosen: Option<At>,
    made: Option<For>,
    rows: Rc<Vec<Row>>,
    scroll: UniformListScrollHandle,
}

/// Whether a net's name is one of those the filter is for. As in KiCad a wrong expression leaves out none.
fn wanted(filter: &str, regex: bool) -> Box<dyn Fn(&str) -> bool> {
    if filter.is_empty() {
        return Box::new(|_| true);
    }
    let pattern = if regex {
        filter.to_owned()
    } else {
        let part = regex::escape(filter).replace(r"\*", ".*").replace(r"\?", ".");
        if filter.contains(['*', '?']) { format!("^(?s:{part})$") } else { part }
    };
    match regex::RegexBuilder::new(&pattern).case_insensitive(true).build() {
        Ok(found) => Box::new(move |name| found.is_match(name)),
        Err(_) => Box::new(|_| true),
    }
}

impl Navigator {
    #[cfg(test)]
    pub(super) fn first_item(&self) -> At {
        self.nets.iter().find_map(|(net, on)| on.iter().find(|s| !s.things.is_empty()).map(|s| (net.clone(), Some(s.copy.clone()), Some(0)))).unwrap()
    }
    /// Whether the nets as they are now cannot be read. It is tried again when a sheet changes or the person asks.
    pub(super) fn gave_up(&self) -> bool {
        self.failed >= 3
    }
    fn no_list(&self) -> String {
        format!("The nets cannot be listed: {}", self.why)
    }
    /// What is there instead of rows.
    pub(super) fn empty(&self) -> String {
        match () {
            _ if !self.nets.is_empty() => "No net has this in its name".into(),
            _ if self.gave_up() => self.no_list(),
            _ if self.read.is_empty() => "Reading the nets…".into(),
            _ => "This schematic has no nets".into(),
        }
    }
    pub(super) fn typing(&self) -> bool {
        self.open && self.typing
    }
    /// What `made` says is out of date.
    fn changed(&mut self) {
        self.made = None;
    }
    fn arrange(&mut self, lit: Option<&str>, unit: crate::engine::LengthUnit) {
        let now = (lit.map(str::to_owned), unit);
        if self.made.as_ref() == Some(&now) {
            return;
        }
        let fits = wanted(&self.filter, self.regex);
        let mut rows = vec![];
        // While a net stands out it is the only one here, whatever the filter says.
        let mut nets: Vec<_> = self.nets.iter().map(|(net, on)| (net_shown(net).to_string(), net, on)).filter(|(shown, net, _)| lit.map_or_else(|| fits(shown), |l| l == *net)).collect();
        // By what is read here: a slash in a name is `{slash}` in the file.
        nets.sort_by(|a, b| a.0.cmp(&b.0));
        for (shown, net, on) in nets {
            let open = !self.folded.contains(net);
            rows.push(Row { at: (net.clone(), None, None), text: shown.into(), open: Some(open) });
            for sheet in on.iter().filter(|_| open) {
                let mut things: Vec<(String, usize)> = sheet.things.iter().enumerate().map(|(i, t)| (t.row(|v| length(v, unit)), i)).collect();
                things.sort();
                let copy = Some(sheet.copy.clone());
                let open = self.unfolded.contains(&(net.clone(), sheet.copy.clone()));
                rows.push(Row { at: (net.clone(), copy.clone(), None), text: sheet.name.clone().into(), open: (!things.is_empty()).then_some(open) });
                if open {
                    rows.extend(things.into_iter().map(|(text, i)| Row { at: (net.clone(), copy.clone(), Some(i)), text: text.into(), open: None }));
                }
            }
        }
        self.rows = Rc::new(rows);
        self.made = Some(now);
    }
    fn fold(&mut self, at: &At) {
        let (net, copy, _) = at;
        match copy {
            None if !self.folded.remove(net) => drop(self.folded.insert(net.clone())),
            None => {}
            Some(copy) => {
                let sheet = (net.clone(), copy.clone());
                if !self.unfolded.remove(&sheet) {
                    self.unfolded.insert(sheet);
                }
            }
        }
        self.changed();
    }
    fn fold_all(&mut self, fold: bool) {
        self.folded = if fold { self.nets.keys().cloned().collect() } else { Default::default() };
        let sheets = self.nets.iter().flat_map(|(net, on)| on.iter().map(move |s| (net.clone(), s.copy.clone())));
        self.unfolded = if fold { Default::default() } else { sheets.collect() };
        self.changed();
    }
    /// Other nets of the same project. What is chosen stays so, if it is still there, and what is gone to.
    fn renew(&mut self, nets: NetTree) {
        let of = |nets: &NetTree, at: &At| {
            let sheet = nets.get(&at.0)?.iter().find(|s| Some(&s.copy) == at.1.as_ref())?;
            sheet.things.get(at.2?).cloned()
        };
        let now = |at: At| {
            if at.2.is_none() {
                return Some(at);
            }
            // The number of a thing on a sheet can be another thing's now. A part has many pins, a label can be moved.
            let was = of(&self.nets, &at)?;
            let things = &nets.get(&at.0)?.iter().find(|s| Some(&s.copy) == at.1.as_ref())?.things;
            let pin = |t: &NetThing| matches!(t.what, OnNet::Pin { .. } | OnNet::SheetPin { .. });
            let now = things.iter().position(|t| *t == was).or_else(|| things.iter().position(|t| t.uuid == was.uuid && t.what.same_place(&was.what)));
            let now = now.or_else(|| if pin(&was) { None } else { things.iter().position(|t| t.uuid == was.uuid) })?;
            Some((at.0, at.1, Some(now)))
        };
        let (chosen, going) = (self.chosen.take().and_then(now), self.going.take().and_then(now));
        (self.chosen, self.going) = (chosen, going);
        self.nets = nets;
        self.changed();
    }
    /// A key while the filter is typed. `false` for one it has no use for.
    pub(super) fn key(&mut self, key: &str, typed: Option<&str>) -> bool {
        match (key, typed) {
            ("escape", _) if self.filter.is_empty() => self.typing = false,
            ("escape", _) => self.filter.clear(),
            ("enter" | "tab", _) => self.typing = false,
            ("backspace", _) => drop(self.filter.pop()),
            (_, Some(text)) => self.filter.push_str(text),
            _ => return false,
        }
        self.changed();
        true
    }
    /// The item after `at` on its net, or before it, and round again.
    pub(super) fn beside(&self, at: &At, forward: bool, unit: crate::engine::LengthUnit) -> Option<At> {
        let on = self.nets.get(&at.0)?;
        let mut all: Vec<At> = vec![];
        for sheet in on {
            let mut things: Vec<(String, usize)> = sheet.things.iter().enumerate().map(|(i, t)| (t.row(|v| length(v, unit)), i)).collect();
            things.sort();
            all.extend(things.into_iter().map(|t| (at.0.clone(), Some(sheet.copy.clone()), Some(t.1))));
        }
        let i = all.iter().position(|a| a == at)?;
        let next = if forward { i + 1 } else { i + all.len() - 1 } % all.len();
        Some(all.swap_remove(next))
    }
    /// The row of the item with this UUID on this copy of a sheet.
    fn row_of(&self, net: &str, copy: &str, uuid: &str) -> Option<At> {
        let sheet = self.nets.get(net)?.iter().find(|s| s.copy == copy)?;
        let i = sheet.things.iter().position(|t| t.uuid == uuid)?;
        Some((net.to_owned(), Some(copy.to_owned()), Some(i)))
    }
    /// Have this row on show and marked.
    fn show(&mut self, at: At, lit: Option<&str>, unit: crate::engine::LengthUnit) {
        if let (net, Some(copy), Some(_)) = &at {
            self.folded.remove(net);
            self.unfolded.insert((net.clone(), copy.clone()));
            self.changed();
        }
        self.arrange(lit, unit);
        if let Some(i) = self.rows.iter().position(|r| r.at == at) {
            self.scroll.scroll_to_item(i, ScrollStrategy::Center);
        }
        self.chosen = Some(at);
    }
}
/// As KiCad writes one in a message.
fn length(mm: f64, unit: crate::engine::LengthUnit) -> String {
    let trim = |s: String| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s };
    match unit {
        crate::engine::LengthUnit::Mm => format!("{} mm", trim(format!("{mm:.4}"))),
        crate::engine::LengthUnit::Mil => format!("{} mils", trim(format!("{:.2}", mm / 0.0254))),
        crate::engine::LengthUnit::In => format!("{} in", trim(format!("{:.4}", mm / 25.4))),
    }
}

impl KicadBloodPane {
    /// Whether the list is of the sheets as they are now.
    fn net_tree_current(&mut self) -> bool {
        let now = self.sheets_seen();
        let n = &self.navigator;
        !n.ask && !n.reading && !n.gave_up() && n.seen == now
    }
    #[cfg(test)]
    pub(super) fn navigator_waits(&self) -> bool {
        self.navigator.wanted
    }
    #[cfg(test)]
    pub(super) fn net_tree_ready(&self) -> bool {
        let n = &self.navigator;
        !n.ask && !n.reading && !n.gave_up()
    }
    /// The open sheets, and the project's files as they are on disk or in another pane. The project says how units
    /// are named.
    fn sheets_seen(&mut self) -> Vec<(PathBuf, u64, bool)> {
        use std::hash::{Hash, Hasher};
        let mut out: Vec<_> = self.open_schematics().map(|s| (s.doc.path().to_owned(), s.doc.revision(), s.doc.dirty())).collect();
        let files = self.hierarchy.tree.iter().flat_map(|t| t.unique_files().into_iter().chain([t.root_file.with_extension("kicad_pro")]));
        let own: HashSet<PathBuf> = out.iter().map(|s| s.0.clone()).collect();
        out.extend(files.map(|file| {
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            match (!own.contains(&file)).then(|| crate::engine::text_mark(&file)).flatten() {
                Some(crate::engine::TextMark::Open(doc, revision)) => (doc, revision).hash(&mut hash),
                _ => std::fs::metadata(&file).ok().map(|m| (m.len(), m.modified().ok())).hash(&mut hash),
            }
            (file, hash.finish(), false)
        }));
        out
    }
    /// The other panes look again whether their lists are up to date when a sheet that is open here was changed.
    pub(super) fn tell_navigators(&mut self, cx: &mut Context<Self>) {
        let now: Vec<u64> = self.open_schematics().map(|s| s.doc.revision()).collect();
        if self.navigator.told == now {
            return;
        }
        self.navigator.told = now;
        let peers = self.other_panes();
        cx.defer(move |cx| {
            for peer in peers {
                peer.update(cx, |p, cx| if p.navigator.open { cx.notify() });
            }
        });
    }
    /// True when `what` has to wait for the list, which is opened. It is done as soon as that has been read.
    fn after_net_tree(&mut self, what: live_probe::Later) -> bool {
        let n = &mut self.navigator;
        if !n.open {
            (n.open, n.typing) = (true, false);
        }
        self.after_net_list(what)
    }
    /// The same without opening it.
    pub(super) fn after_net_list(&mut self, what: live_probe::Later) -> bool {
        let n = &mut self.navigator;
        if n.gave_up() && !n.reading {
            (n.failed, n.ask) = (0, true);
        }
        let waits = !self.net_tree_current();
        if waits {
            self.wait_for(what, true);
            self.navigator.wanted = true;
        }
        waits
    }
    /// Whether the list has been read, for who asks until it has. `again` tries what failed before once more.
    pub(super) fn net_list_read(&mut self, again: bool, cx: &mut Context<Self>) -> Result<bool, String> {
        let n = &mut self.navigator;
        n.wanted = true;
        if again && n.gave_up() && !n.reading {
            (n.failed, n.ask) = (0, true);
        }
        self.net_tree_done(cx).unwrap_or(Ok(false))
    }
    /// What the list was read from.
    pub(super) fn net_list_marks(&self) -> crate::engine::net_tree::SheetMarks {
        self.navigator.read.clone()
    }
    /// It is only kept up to date for who still waits for it.
    pub(super) fn leave_net_list(&mut self) {
        self.navigator.wanted = self.awaits_net_list();
    }
    /// What to go to on this copy of a sheet for a net without a wire there: where it is marked as not connected, or
    /// else its parts.
    pub(super) fn listed_on(&self, net: &str, copy: &str) -> Vec<String> {
        let things = || self.navigator.nets.get(net).into_iter().flatten().filter(|s| s.copy == copy).flat_map(|s| &s.things);
        let marks: Vec<String> = things().filter(|t| matches!(t.what, OnNet::NoConnect(_))).map(|t| t.uuid.clone()).collect();
        let mut on = if marks.is_empty() { things().map(|t| t.uuid.clone()).collect() } else { marks };
        on.sort();
        on.dedup();
        on
    }
    /// Where a net is: its file and the copy of the sheet, the one with the most pins on it.
    pub(super) fn sheet_with(&self, net: &str) -> Option<(PathBuf, String)> {
        let pins = |s: &crate::engine::net_tree::NetSheet| s.things.iter().filter(|t| matches!(t.what, OnNet::Pin { .. })).count();
        let on = self.navigator.nets.get(net)?;
        // Of several the first.
        let most = on.iter().rev().max_by_key(|s| (pins(s), s.things.len()))?;
        Some((most.file.clone(), most.copy.clone()))
    }
    /// Whether what waits for the list can go on, or why it never can. `None` when it was closed.
    pub(super) fn net_tree_done(&mut self, cx: &mut Context<Self>) -> Option<Result<bool, String>> {
        self.keep_net_tree(cx);
        let done = self.net_tree_current();
        let n = &self.navigator;
        (n.open || n.wanted).then(|| if n.gave_up() && !n.ask { Err(n.no_list()) } else { Ok(done) })
    }
    /// While the navigator is open or waited for its nets are read again on another thread whenever the sheets have changed,
    /// whoever changed them, and also when that was undone.
    fn keep_net_tree(&mut self, cx: &mut Context<Self>) {
        if !self.navigator.wanted && (!self.navigator.open || self.mode() != EditorMode::Schematic) {
            return;
        }
        let now = self.sheets_seen();
        if now != self.navigator.seen {
            (self.navigator.seen, self.navigator.ask, self.navigator.failed) = (now, true, 0);
        }
        if self.navigator.reading || !std::mem::take(&mut self.navigator.ask) {
            return;
        }
        let taken = self.take_in_sheets();
        let Some(tree) = self.hierarchy.tree.clone() else {
            (self.navigator.failed, self.navigator.why) = (3, "the sheets of this schematic are not known".into());
            return;
        };
        let n = &mut self.navigator;
        // Another project's rows stay neither open nor chosen.
        if n.root != tree.root_file {
            (n.nets, n.read, n.folded, n.unfolded, n.chosen, n.going) = Default::default();
            n.root = tree.root_file.clone();
            n.changed();
        }
        let (before, seen) = (n.read.clone(), n.seen.clone());
        // From a board there may be no sheet of its schematic open yet.
        let open = self.sheets.get(&EditorMode::Schematic).filter(|s| !tree.find_by_file(s.doc.path()).is_empty());
        let reader = open.map(|s| s.doc.nets_reader());
        self.navigator.reading = true;
        cx.spawn(async move |this, cx| {
            let root = tree.root_file.clone();
            let read = cx.background_executor().spawn(async move {
                taken?;
                let mut top = None;
                let reader = match reader {
                    Some(reader) => reader,
                    None => top.insert(crate::engine::Document::open(&tree.root_file)?).nets_reader(),
                };
                reader.read_tree(&tree, &before)
            }).await;
            if read.is_err() {
                // It may have been a file that was just being written.
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            }
            let _ = this.update(cx, |this, cx| {
                let n = &mut this.navigator;
                n.reading = false;
                match read {
                    // Neither what was read of the sheets as they were counts, nor that it failed.
                    _ if n.root != root || n.seen != seen => n.ask = true,
                    Ok(Some((marks, nets))) => {
                        (n.read, n.failed) = (marks, 0);
                        if let Some(nets) = nets {
                            n.renew(nets);
                        }
                    }
                    // A sheet changed meanwhile.
                    Ok(None) => n.ask = true,
                    Err(e) => {
                        n.failed += 1;
                        n.why = e;
                        n.ask = !n.gave_up();
                        if !n.ask {
                            this.message = Some(n.no_list());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn toggle_net_tree(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("The Net Navigator is for schematics".into());
        }
        self.navigator.open = !self.navigator.open;
        self.navigator.typing = false;
        // It is not kept up to date while it is closed.
        self.navigator.ask |= self.navigator.open;
        Ok(())
    }
    /// KiCad's Find in Net Navigator: the net of the first selected item that is on one, or else the one that stands out.
    pub(super) fn find_net(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("The Net Navigator is for schematics".into());
        }
        if !self.sheet()?.tools.selection.is_empty() && self.after_names(live_probe::Later::FindNet) {
            return Ok(());
        }
        let lit = self.ui.layers.highlighted_net.clone();
        let sheet = self.sheet()?;
        let mut found = None;
        for id in sheet.tools.selection.clone() {
            // The properties have a pattern for the nets of a bus.
            found = match sheet.doc.sch_highlight_target(id)? {
                Some(SchHighlightTarget::Bus { key, display, .. }) => key.ends_with(&display).then_some(display),
                _ => sheet.doc.properties(id)?.into_iter().find(|p| p.0 == "Net").map(|p| p.1).filter(|n| !n.is_empty()),
            };
            if found.is_some() {
                break;
            }
        }
        if found.is_none() && lit.is_none() {
            return Err("No connected net selected.".into());
        }
        if self.after_net_tree(live_probe::Later::FindNet) {
            return Ok(());
        }
        let net = found.or(lit).unwrap_or_default();
        self.ui.layers.highlighted_net = None;
        self.sheet()?.highlight(None)?;
        let n = &mut self.navigator;
        (n.filter, n.regex, n.typing) = (net_shown(&net), false, false);
        n.folded.remove(&net);
        n.changed();
        let unit = self.ui.status_bar.unit();
        self.navigator.show((net, None, None), None, unit);
        Ok(())
    }
    /// Show the sheet that a row is for, and on it the item.
    fn go_to_row(&mut self, at: &At, cx: &mut Context<Self>) -> Result<(), String> {
        let (net, Some(copy), thing) = at else { return Ok(()) };
        let on = self.navigator.nets.get(net).and_then(|on| on.iter().find(|s| s.copy == *copy)).ok_or("That sheet is not there any more")?;
        let uuids = thing.and_then(|i| on.things.get(i)).map(|t| vec![t.uuid.clone()]);
        let place = (on.file.clone(), copy.clone());
        match uuids {
            Some(uuids) => self.go_to_place(find::Place::Items(Some(place), uuids), cx)?,
            None => {
                self.activate_schematic_sync(&place.0, Some(&place.1))?;
                self.show_active_copy()?;
                self.enter(EditorMode::Schematic, cx);
            }
        }
        // What stands out does so on every sheet.
        if let Some(lit) = self.ui.layers.highlighted_net.clone() {
            self.sheet()?.highlight(Some(&lit))?;
        }
        Ok(())
    }
    /// A click on a row for a sheet or an item. One of an older list first waits for the new one.
    pub(super) fn click_row(&mut self, at: &At, same: bool, cx: &mut Context<Self>) -> Result<(), String> {
        if !same {
            return Err("The list has just changed. Click the row again".into());
        }
        self.navigator.going = Some(at.clone());
        if self.after_net_tree(live_probe::Later::Row) {
            return Ok(());
        }
        self.go_to_waiting_row(cx)
    }
    pub(super) fn go_to_waiting_row(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let at = self.navigator.going.take().ok_or("That is not there any more")?;
        self.go_to_row(&at, cx)?;
        self.navigator.chosen = Some(at);
        Ok(())
    }
    /// KiCad's Next and Previous Net Item: from an item on the net that stands out to the one after it.
    pub(super) fn net_item(&mut self, forward: bool, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Ok(());
        }
        let Some(net) = self.ui.layers.highlighted_net.clone() else { return Ok(()) };
        let Some(copy) = self.hierarchy.active_node().map(|n| n.instance_path.clone()) else { return Ok(()) };
        let sheet = self.sheet()?;
        let Some(&id) = sheet.tools.selection.first() else { return Ok(()) };
        let owner = sheet.doc.owner(id)?;
        let uuid = sheet.doc.uuid(owner)?;
        if self.after_net_tree(live_probe::Later::NetItem(forward)) {
            return Ok(());
        }
        let unit = self.ui.status_bar.unit();
        let n = &self.navigator;
        // Two pins of a part have the part's UUID: the row chosen last tells them apart.
        let is_it = |at: &At| at.1.as_ref() == Some(&copy) && at.2.and_then(|i| n.nets.get(&at.0)?.iter().find(|s| s.copy == copy)?.things.get(i)).is_some_and(|t| t.uuid == uuid);
        let at = n.chosen.clone().filter(|c| c.0 == net && is_it(c)).or_else(|| n.row_of(&net, &copy, &uuid));
        let Some(next) = at.and_then(|at| n.beside(&at, forward, unit)) else { return Ok(()) };
        self.go_to_row(&next, cx)?;
        self.navigator.show(next, Some(&net), unit);
        Ok(())
    }

    pub(super) fn net_tree_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (t, unit) = (self.theme, self.ui.status_bar.unit());
        self.keep_net_tree(cx);
        let lit = self.ui.layers.highlighted_net.clone();
        self.navigator.arrange(lit.as_deref(), unit);
        let n = &self.navigator;
        let shown = n.rows.iter().filter(|r| r.at.1.is_none()).count();
        let count = if n.nets.is_empty() { String::new() } else if n.gave_up() { "Out of date: the nets cannot be read".into() } else if shown == n.nets.len() { format!("{shown} nets") } else { format!("{shown} of {} nets", n.nets.len()) };
        let button = |id: &'static str, sign: Icon, on: bool, tip: &'static str| {
            div()
                .id(id)
                .p(px(3.))
                .cursor_pointer()
                .bg(if on { t.active() } else { t.bg() })
                .border_1()
                .border_color(t.line())
                .hover(move |s| s.bg(t.hover()))
                .tooltip(tooltip(tip, None, t))
                .child(icon(sign).size(px(12.)).text_color(if on { t.accent() } else { t.dim() }))
        };
        let filter = div()
            .id("net-tree-filter")
            .w(px(220.))
            .h(px(22.))
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .overflow_hidden()
            .whitespace_nowrap()
            .bg(t.bg())
            .border_1()
            .border_color(if n.typing { t.accent() } else { t.line() })
            .text_size(px(11.))
            .when(lit.is_none(), |d| {
                d.cursor_text().on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.navigator.typing = true;
                    cx.notify();
                }))
            })
            .child(icon(Icon::Filter).size(px(12.)).text_color(t.dim()))
            .child(match (n.filter.as_str(), n.typing) {
                _ if lit.is_some() => div().text_color(t.faint()).child("Only the highlighted net"),
                ("", false) => div().text_color(t.faint()).child("Filter nets"),
                (text, false) => div().text_color(t.text()).child(SharedString::from(text.to_owned())),
                (text, true) => div().text_color(t.text()).child(crate::ui::caret::text(format!("{text}|"), text.len())),
            });
        let (rows, chosen, this) = (n.rows.clone(), n.chosen.clone(), cx.entity().downgrade());
        let list = uniform_list("net-tree-rows", rows.len(), move |range, _, _| {
            let row = |i: usize| {
                let r = &rows[i];
                let deep = usize::from(r.at.1.is_some()) + usize::from(r.at.2.is_some());
                let (go, turn) = ((this.clone(), r.at.clone(), rows.clone()), (this.clone(), r.at.clone()));
                div()
                    .id(i)
                    .w_full()
                    .h(px(20.))
                    .pl(px(8. + 14. * deep as f32))
                    .gap_1()
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .text_size(px(11.))
                    .cursor_pointer()
                    .text_color(if deep == 2 { t.dim() } else { t.text() })
                    .bg(if chosen.as_ref() == Some(&r.at) { t.active() } else { t.panel() })
                    .hover(move |s| s.bg(t.hover()))
                    .on_click(move |_: &ClickEvent, _, cx| {
                        let _ = go.0.update(cx, |this, cx| {
                            // A net is no place to go to.
                            if go.1.1.is_none() {
                                this.navigator.fold(&go.1);
                                this.navigator.chosen = Some(go.1.clone());
                            } else {
                                let same = this.navigator.made.is_some() && Rc::ptr_eq(&go.2, &this.navigator.rows);
                                let result = this.click_row(&go.1, same, cx);
                                this.say(result);
                            }
                            cx.notify();
                        });
                    })
                    .child(div().id("turn").w(px(12.)).flex_shrink_0().when_some(r.open, |d, open| {
                        let sign = if open { Icon::ChevronDown } else { Icon::ChevronRight };
                        d.child(icon(sign).size(px(10.)).text_color(t.dim())).on_click(move |_: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            let _ = turn.0.update(cx, |this, cx| {
                                this.navigator.fold(&turn.1);
                                cx.notify();
                            });
                        })
                    }))
                    .child(r.text.clone())
            };
            range.map(row).collect()
        });
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .bg(t.raise())
            .border_b_1()
            .border_color(t.line())
            .child(div().flex().items_center().gap_1().whitespace_nowrap().child(icon(Icon::Nets).size(px(13.)).text_color(t.accent())).child("Net Navigator"))
            .child(filter)
            .child(
                div()
                    .id("net-tree-regex")
                    .px_1()
                    .cursor_pointer()
                    .border_1()
                    .border_color(t.line())
                    .bg(if n.regex { t.active() } else { t.bg() })
                    .text_size(px(11.))
                    .text_color(if n.regex { t.accent() } else { t.dim() })
                    .tooltip(tooltip("The Filter Is a Regular Expression", None, t))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.navigator.regex ^= true;
                        this.navigator.changed();
                        cx.notify();
                    }))
                    .child(".*"),
            )
            .child(button("net-tree-unfold", Icon::ChevronDown, false, "Expand All").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.navigator.fold_all(false);
                cx.notify();
            })))
            .child(button("net-tree-fold", Icon::ChevronUp, false, "Collapse All").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.navigator.fold_all(true);
                cx.notify();
            })))
            .child(div().flex_1().whitespace_nowrap().text_size(px(11.)).text_color(t.dim()).child(SharedString::from(count)))
            .child(button("net-tree-close", Icon::Close, false, "Close Net Navigator").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.navigator.open = false;
                this.navigator.typing = false;
                cx.notify();
            })));
        div()
            .id("net-tree")
            .h(px(260.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(t.panel())
            .border_t_1()
            .border_color(t.line())
            .child(head)
            .when(n.rows.is_empty(), |d| {
                d.child(div().px_2().py_2().text_size(px(11.)).text_color(t.dim()).child(SharedString::from(n.empty())))
            })
            .child(list.track_scroll(n.scroll.clone()).flex_1().min_h_0())
    }
}

#[cfg(test)]
mod tests {
    use super::{Navigator, length, wanted};
    use crate::engine::net_tree::{NetSheet, NetThing, OnNet};

    /// Two copies of one sheet: the same UUID and another reference in each.
    fn navigator() -> Navigator {
        let pin = |part: &str, uuid: &str| NetThing { what: OnNet::Pin { part: part.into(), number: "1".into(), name: String::new() }, uuid: uuid.into() };
        let sheet = |name: &str, copy: &str, things| NetSheet { name: name.into(), file: "child.kicad_sch".into(), copy: copy.into(), things };
        let mut n = Navigator::default();
        n.nets.insert("GND".into(), vec![sheet("top/A", "/a", vec![pin("R12", "y"), pin("R1", "x")]), sheet("top/B", "/b", vec![pin("R2", "x")])]);
        n.nets.insert("/A/EN".into(), vec![sheet("top/A", "/a", vec![])]);
        n
    }
    fn texts(n: &Navigator) -> Vec<&str> {
        n.rows.iter().map(|r| r.text.as_ref()).collect()
    }
    #[test]
    fn nets_start_open_and_sheets_folded() {
        use crate::engine::LengthUnit;
        let mut n = navigator();
        n.arrange(None, LengthUnit::Mil);
        assert_eq!(texts(&n), ["/A/EN", "top/A", "GND", "top/A", "top/B"]);
        // Wires alone: nothing to unfold.
        assert_eq!(n.rows.iter().map(|r| r.open).collect::<Vec<_>>(), [Some(true), None, Some(true), Some(false), Some(false)]);
        let gnd_a = n.rows[3].at.clone();
        n.fold(&gnd_a);
        n.arrange(None, LengthUnit::Mil);
        assert_eq!(texts(&n)[3..], ["top/A", "Symbol 'R1' pin '1'", "Symbol 'R12' pin '1'", "top/B"]);
        n.fold_all(true);
        n.arrange(None, LengthUnit::Mil);
        assert_eq!(texts(&n), ["/A/EN", "GND"]);
        // Then the net that stands out is alone, whatever is looked for.
        n.filter = "EN".into();
        n.fold_all(false);
        n.arrange(Some("GND"), LengthUnit::Mil);
        assert_eq!(texts(&n).len(), 6);
    }
    #[test]
    fn nets_come_in_the_order_of_what_is_shown() {
        let mut n = Navigator::default();
        for net in ["/A0", "/A{slash}B", "/A{slash}B0", "GND"] {
            n.nets.insert(net.into(), vec![]);
        }
        n.arrange(None, crate::engine::LengthUnit::Mil);
        assert_eq!(texts(&n), ["/A/B", "/A/B0", "/A0", "GND"]);
    }
    #[test]
    fn pins_are_listed_by_the_number_that_is_shown() {
        let pin = |number: &str| NetThing { what: OnNet::Pin { part: "U1".into(), number: number.into(), name: String::new() }, uuid: number.into() };
        let mut n = Navigator::default();
        n.nets.insert("GND".into(), vec![NetSheet { name: "top".into(), file: "top.kicad_sch".into(), copy: "/".into(), things: vec![pin("A0"), pin("A{slash}B")] }]);
        n.fold_all(false);
        n.arrange(None, crate::engine::LengthUnit::Mil);
        assert_eq!(texts(&n), ["GND", "top", "Symbol 'U1' pin 'A/B'", "Symbol 'U1' pin 'A0'"]);
        assert_eq!(n.beside(&n.rows[2].at, true, crate::engine::LengthUnit::Mil).as_ref(), Some(&n.rows[3].at));
    }
    #[test]
    fn what_is_chosen_stays_so_when_the_nets_are_read_again() {
        use crate::engine::LengthUnit;
        let pin = |number: &str| NetThing { what: OnNet::Pin { part: "U1".into(), number: number.into(), name: String::new() }, uuid: "u1".into() };
        let label = |at: f64| NetThing { what: OnNet::Label("Label", "GND".into(), [at, 0.]), uuid: "l".into() };
        let nets = |things: Vec<NetThing>| crate::engine::net_tree::NetTree::from([("GND".to_owned(), vec![NetSheet { name: "top".into(), file: "top.kicad_sch".into(), copy: "/".into(), things }])]);
        let at = |i: usize| ("GND".to_owned(), Some("/".to_owned()), Some(i));
        let mut n = Navigator::default();
        n.renew(nets(vec![pin("1"), pin("2"), pin("3"), label(1.)]));
        n.chosen = Some(at(1));
        // One before it is gone, and the part has got another reference.
        let mut now = nets(vec![label(1.), pin("2"), pin("3"), pin("1")]);
        now.get_mut("GND").unwrap()[0].things.swap(0, 2);
        n.renew(now);
        assert_eq!(n.chosen, Some(at(1)));
        n.renew(nets(vec![pin("3"), label(2.), pin("1"), pin("2")]));
        assert_eq!(n.chosen, Some(at(3)));
        assert_eq!(n.beside(&at(3), true, LengthUnit::Mm), Some(at(0)));
        assert_eq!(n.beside(&at(3), false, LengthUnit::Mm), Some(at(2)));
        let mut other = nets(vec![pin("2")]);
        if let OnNet::Pin { part, .. } = &mut other.get_mut("GND").unwrap()[0].things[0].what { *part = "U7".into(); }
        n.renew(other);
        assert_eq!(n.chosen, Some(at(0)));
        // A label that was moved is still the same. A pin that is gone is not another one of its part.
        n.renew(nets(vec![pin("1"), label(1.)]));
        assert_eq!(n.chosen, None);
        n.chosen = Some(at(1));
        n.renew(nets(vec![label(5.), pin("1")]));
        assert_eq!(n.chosen, Some(at(0)));
    }
    #[test]
    fn the_next_item_can_be_on_another_copy_of_the_sheet() {
        use crate::engine::LengthUnit;
        let n = navigator();
        let at = n.row_of("GND", "/a", "y").unwrap();
        let next = n.beside(&at, true, LengthUnit::Mil).unwrap();
        assert_eq!((next.1.as_deref(), next.2), (Some("/b"), Some(0)));
        assert_eq!(n.row_of("GND", "/b", "x"), Some(next.clone()));
        // R1 is first, though it is second in the file.
        assert_eq!(n.beside(&next, true, LengthUnit::Mil).unwrap(), n.row_of("GND", "/a", "x").unwrap());
        assert_eq!(n.beside(&next, false, LengthUnit::Mil).unwrap(), at);
    }
    #[test]
    fn a_filter_is_a_part_of_the_name_a_pattern_or_an_expression() {
        let fits = |filter: &str, regex, name: &str| wanted(filter, regex)(name);
        assert!(fits("ram[", false, "/TVRAM[0..31]") && !fits("ram[", false, "/TVRAM1"));
        assert!(fits("/tv*1", false, "/TVRAM1") && !fits("tv*1", false, "/TVRAM1") && fits("GN?", false, "GND"));
        assert!(fits("ram[12]$", true, "/TVRAM1") && !fits("ram[12]$", true, "/TVRAM13"));
        assert!(fits("ram[", true, "GND"));
    }
    #[test]
    fn lengths_are_as_in_kicad() {
        use crate::engine::LengthUnit;
        assert_eq!(
            [
                length(54.61, LengthUnit::Mil),
                length(54.61, LengthUnit::Mm),
                length(54.61, LengthUnit::In),
                length(0., LengthUnit::Mil),
                length(0., LengthUnit::In),
            ],
            ["2150 mils", "54.61 mm", "2.15 in", "0 mils", "0 in"]
        );
    }
}
