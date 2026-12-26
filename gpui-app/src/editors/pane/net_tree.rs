//! KiCad's Net Navigator: every net of the schematic, the sheets it is on and what is on it there. A click goes there.
use super::*;
use crate::engine::{net_shown, net_tree::NetTree};
use crate::ui::{Icon, icon, tooltip};
use gpui::{ClickEvent, ScrollStrategy, SharedString, UniformListScrollHandle, uniform_list};
use std::rc::Rc;

/// The net, the copy of a sheet, and the thing on it, each down to where it is one.
type At = (String, Option<String>, Option<usize>);

#[derive(Clone, Debug, PartialEq)]
struct Row {
    at: At,
    text: SharedString,
    /// Whether it is unfolded, if there is something to unfold.
    open: Option<bool>,
}
/// What the rows were made for: the net that stands out, and the unit of length.
type For = (Option<String>, bool);

#[derive(Default)]
pub(super) struct Navigator {
    pub(super) open: bool,
    typing: bool,
    filter: String,
    /// The filter is a regular expression, and not a part of the name or one with `*` and `?`.
    regex: bool,
    nets: NetTree,
    /// The sheets as they were when the nets were read, and how long that took.
    read: (Vec<(PathBuf, u64)>, std::time::Duration),
    /// The open sheets as they were when it was last looked whether they have changed.
    seen: Vec<(PathBuf, u64, bool)>,
    /// The sheets have changed since, and reading them takes too long to do it unasked.
    old: bool,
    /// The nets that are folded, and the sheets that are not.
    folded: HashSet<String>,
    unfolded: HashSet<(String, String)>,
    chosen: Option<At>,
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
    pub(super) fn typing(&self) -> bool {
        self.open && self.typing
    }
    /// What `made` says is out of date.
    fn changed(&mut self) {
        self.made = None;
    }
    fn arrange(&mut self, lit: Option<&str>, mils: bool) {
        let now = (lit.map(str::to_owned), mils);
        if self.made.as_ref() == Some(&now) {
            return;
        }
        let fits = wanted(&self.filter, self.regex);
        let mut rows = vec![];
        for (net, on) in &self.nets {
            // While a net stands out it is the only one here, whatever the filter says.
            if lit.map_or(!fits(&net_shown(net)), |l| l != net) {
                continue;
            }
            let open = !self.folded.contains(net);
            rows.push(Row { at: (net.clone(), None, None), text: net_shown(net).into(), open: Some(open) });
            for sheet in on.iter().filter(|_| open) {
                let mut things: Vec<(String, usize)> = sheet.things.iter().enumerate().map(|(i, t)| (t.row(|v| length(v, mils)), i)).collect();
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
    fn beside(&self, at: &At, forward: bool, mils: bool) -> Option<At> {
        let on = self.nets.get(&at.0)?;
        let mut all: Vec<At> = vec![];
        for sheet in on {
            let mut things: Vec<(String, usize)> = sheet.things.iter().enumerate().map(|(i, t)| (t.row(|v| length(v, mils)), i)).collect();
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
    fn show(&mut self, at: At, lit: Option<&str>, mils: bool) {
        if let (net, Some(copy), Some(_)) = &at {
            self.folded.remove(net);
            self.unfolded.insert((net.clone(), copy.clone()));
            self.changed();
        }
        self.arrange(lit, mils);
        if let Some(i) = self.rows.iter().position(|r| r.at == at) {
            self.scroll.scroll_to_item(i, ScrollStrategy::Center);
        }
        self.chosen = Some(at);
    }
}
/// As KiCad writes one in a message.
fn length(mm: f64, mils: bool) -> String {
    let trim = |s: String| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s };
    if mils { format!("{} mils", trim(format!("{:.2}", mm / 0.0254))) } else { format!("{} mm", trim(format!("{mm:.4}"))) }
}

impl KicadBloodPane {
    /// The sheets of the project, each with a number that is another one once it has changed.
    fn sheet_marks(&mut self) -> Result<Vec<(PathBuf, u64)>, String> {
        use std::hash::{Hash, Hasher};
        let files = self.hierarchy.tree.as_ref().ok_or("Open a schematic first")?.unique_files();
        let mut out = vec![];
        for file in files {
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            // One that was only opened, or is as saved again, is no other sheet than before.
            let edited = self.open_schematics().find(|s| is_file(&file, s.doc.path())).map(|s| s.doc.dirty().then(|| s.doc.revision()));
            match edited {
                Some(Some(revision)) => (1, revision).hash(&mut hash),
                Some(None) => (0, std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?).hash(&mut hash),
                None => (0, crate::engine::text_of(&file)?).hash(&mut hash),
            }
            out.push((file, hash.finish()));
        }
        Ok(out)
    }
    /// Read the nets again if the sheets have changed, while the navigator is open. On a big project that takes a
    /// while, and is left for when the person asks.
    pub(super) fn list_net_tree(&mut self, asked: bool) {
        if !self.navigator.open || self.mode() != EditorMode::Schematic {
            return;
        }
        let result = (|| {
            let marks = self.sheet_marks()?;
            if marks == self.navigator.read.0 {
                self.navigator.old = false;
                return Ok(());
            }
            let same_files = marks.iter().map(|m| &m.0).eq(self.navigator.read.0.iter().map(|m| &m.0));
            if !asked && same_files && self.navigator.read.1.as_millis() > 150 {
                self.navigator.old = true;
                return Ok(());
            }
            let start = std::time::Instant::now();
            let sheets = self.sheets_now()?;
            let tree = self.hierarchy.tree.clone().ok_or("Open a schematic first")?;
            let nets = self.sheet()?.doc.net_tree(&tree, sheets)?;
            let n = &mut self.navigator;
            // Another project's rows stay neither open nor chosen.
            if !same_files {
                (n.folded, n.unfolded, n.chosen) = Default::default();
            }
            (n.nets, n.read, n.old) = (nets, (marks, start.elapsed()), false);
            // The number of a thing on a sheet can be another thing's now.
            n.chosen = n.chosen.take().filter(|c| c.2.is_none());
            n.changed();
            Ok(())
        })();
        self.say(result);
    }
    pub(super) fn toggle_net_tree(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("The Net Navigator is for schematics".into());
        }
        self.navigator.open = !self.navigator.open;
        self.navigator.typing = false;
        self.list_net_tree(true);
        Ok(())
    }
    /// KiCad's Find in Net Navigator: the net of the first selected item that is on one, or else the one that stands out.
    pub(super) fn find_net(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("The Net Navigator is for schematics".into());
        }
        let lit = self.ui.layers.highlighted_net.clone();
        let copy = self.hierarchy.active_node().map(|n| n.instance_path.clone());
        let sheet = self.sheet()?;
        let mut found = None;
        for id in sheet.tools.selection.clone() {
            let net = sheet.doc.properties(id)?.into_iter().find(|p| p.0 == "Net").map(|p| p.1).filter(|n| !n.is_empty());
            if net.is_some() {
                found = net.zip(Some(sheet.doc.uuid(id)?));
                break;
            }
        }
        if found.is_none() && lit.is_none() {
            return Err("No connected net selected.".into());
        }
        if !self.navigator.open {
            self.toggle_net_tree()?;
        }
        self.list_net_tree(true);
        // A bus is named after its nets alone. The list has it in full.
        let listed = found.as_ref().zip(copy.as_ref()).and_then(|((_, uuid), copy)| {
            let on = |s: &crate::engine::net_tree::NetSheet| s.copy == *copy && s.things.iter().any(|t| t.uuid == *uuid);
            self.navigator.nets.iter().filter(|(_, sheets)| sheets.iter().any(on)).map(|n| n.0.clone()).find(|n| n.ends_with([']', '}']))
        });
        let net = listed.or(found.map(|f| f.0)).or(lit).unwrap_or_default();
        self.ui.layers.highlighted_net = None;
        self.sheet()?.highlight(None)?;
        let n = &mut self.navigator;
        (n.filter, n.regex, n.typing) = (net_shown(&net), false, false);
        n.folded.remove(&net);
        n.changed();
        let mils = self.ui.status_bar.use_mils;
        self.navigator.show((net, None, None), None, mils);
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
        if !self.navigator.open {
            self.toggle_net_tree()?;
        }
        let mils = self.ui.status_bar.use_mils;
        let n = &self.navigator;
        // Two pins of a part have the part's UUID: the row chosen last tells them apart.
        let is_it = |at: &At| at.1.as_ref() == Some(&copy) && at.2.and_then(|i| n.nets.get(&at.0)?.iter().find(|s| s.copy == copy)?.things.get(i)).is_some_and(|t| t.uuid == uuid);
        let at = n.chosen.clone().filter(|c| c.0 == net && is_it(c)).or_else(|| n.row_of(&net, &copy, &uuid));
        let Some(next) = at.and_then(|at| n.beside(&at, forward, mils)) else { return Ok(()) };
        self.go_to_row(&next, cx)?;
        self.navigator.show(next, Some(&net), mils);
        Ok(())
    }

    pub(super) fn net_tree_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (t, mils) = (self.theme, self.ui.status_bar.use_mils);
        // Whoever changed them, and also when they were undone.
        let now: Vec<_> = self.open_schematics().map(|s| (s.doc.path().to_owned(), s.doc.revision(), s.doc.dirty())).collect();
        if now != self.navigator.seen {
            self.navigator.seen = now;
            self.list_net_tree(false);
        }
        let lit = self.ui.layers.highlighted_net.clone();
        self.navigator.arrange(lit.as_deref(), mils);
        let n = &self.navigator;
        let shown = n.rows.iter().filter(|r| r.at.1.is_none()).count();
        let count = if shown == n.nets.len() { format!("{shown} nets") } else { format!("{shown} of {} nets", n.nets.len()) };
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
                let (go, turn) = ((this.clone(), r.at.clone()), (this.clone(), r.at.clone()));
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
                            }
                            let result = this.go_to_row(&go.1, cx);
                            this.say(result);
                            this.navigator.chosen = Some(go.1.clone());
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
            .when(n.old, |d| {
                d.child(
                    div()
                        .id("net-tree-again")
                        .px_1()
                        .cursor_pointer()
                        .border_1()
                        .border_color(t.line())
                        .whitespace_nowrap()
                        .text_size(px(11.))
                        .text_color(t.warn())
                        .hover(move |s| s.bg(t.hover()))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.list_net_tree(true);
                            cx.notify();
                        }))
                        .child("The sheets have changed. Read them again"),
                )
            })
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
                let text = if n.nets.is_empty() { "This schematic has no nets" } else { "No net has this in its name" };
                d.child(div().px_2().py_2().text_size(px(11.)).text_color(t.dim()).child(text))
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
        let mut n = navigator();
        n.arrange(None, true);
        assert_eq!(texts(&n), ["/A/EN", "top/A", "GND", "top/A", "top/B"]);
        // Wires alone: nothing to unfold.
        assert_eq!(n.rows.iter().map(|r| r.open).collect::<Vec<_>>(), [Some(true), None, Some(true), Some(false), Some(false)]);
        let gnd_a = n.rows[3].at.clone();
        n.fold(&gnd_a);
        n.arrange(None, true);
        assert_eq!(texts(&n)[3..], ["top/A", "Symbol 'R1' pin '1'", "Symbol 'R12' pin '1'", "top/B"]);
        n.fold_all(true);
        n.arrange(None, true);
        assert_eq!(texts(&n), ["/A/EN", "GND"]);
        // Then the net that stands out is alone, whatever is looked for.
        n.filter = "EN".into();
        n.fold_all(false);
        n.arrange(Some("GND"), true);
        assert_eq!(texts(&n).len(), 6);
    }
    #[test]
    fn the_next_item_can_be_on_another_copy_of_the_sheet() {
        let n = navigator();
        let at = n.row_of("GND", "/a", "y").unwrap();
        let next = n.beside(&at, true, true).unwrap();
        assert_eq!((next.1.as_deref(), next.2), (Some("/b"), Some(0)));
        assert_eq!(n.row_of("GND", "/b", "x"), Some(next.clone()));
        // R1 is first, though it is second in the file.
        assert_eq!(n.beside(&next, true, true).unwrap(), n.row_of("GND", "/a", "x").unwrap());
        assert_eq!(n.beside(&next, false, true).unwrap(), at);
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
        assert_eq!([length(54.61, true), length(54.61, false), length(0., true)], ["2150 mils", "54.61 mm", "0 mils"]);
    }
}
