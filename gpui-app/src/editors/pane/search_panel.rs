//! KiCad's Search panel (`common.Interactive.search`): everything of a sort in a list below the drawing, narrowed by what
//! is typed. A row that is picked is selected in the drawing. The rows are read beside the window.
use super::find::Place;
use super::search_rows::{Row, Rows, Side, Tab, arranged, on_board, on_sheets};
use super::*;
use crate::editors::sexpr;
use std::collections::BTreeSet;
use gpui::{ScrollStrategy, SharedString, UniformListScrollHandle, relative, uniform_list};
use ui::{Icon, icon, tooltip};

const HEIGHT: f32 = 236.;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Focus {
    #[default]
    No,
    Query,
    List,
}
/// What picking a row does to the view.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Follow {
    No,
    #[default]
    Pan,
    Zoom,
}
#[derive(Clone, Debug, PartialEq)]
struct Choices {
    follow: Follow,
    hidden: bool,
    library: bool,
}
impl Default for Choices {
    /// As KiCad has them at first.
    fn default() -> Self {
        Self { follow: Follow::Pan, hidden: true, library: false }
    }
}
impl Choices {
    fn load() -> Self {
        let v = super::choices::load("search");
        let usual = Self::default();
        let yes = |key: &str, other| v[key].as_bool().unwrap_or(other);
        let follow = match v["selection_zoom"].as_str() {
            Some("none") => Follow::No,
            Some("zoom") => Follow::Zoom,
            _ => usual.follow,
        };
        Self { follow, hidden: yes("search_hidden_fields", usual.hidden), library: yes("search_metadata", usual.library) }
    }
    fn save(&self) {
        let follow = match self.follow {
            Follow::No => "none",
            Follow::Pan => "pan",
            Follow::Zoom => "zoom",
        };
        super::choices::save("search", &serde_json::json!({ "selection_zoom": follow, "search_hidden_fields": self.hidden, "search_metadata": self.library }));
    }
}
/// What the rows were read from.
type Stamp = (Vec<(PathBuf, u64)>, String, usize);

#[derive(Default)]
pub(super) struct Panel {
    pub(super) open: bool,
    focus: Focus,
    query: String,
    /// On a board and on sheets.
    tabs: [Option<Tab>; 2],
    rows: Rc<Rows>,
    shown: Rc<Vec<usize>>,
    /// What `shown` is for.
    made: Option<(Tab, String, Choices, (usize, bool), crate::engine::LengthUnit, usize)>,
    /// How often the rows were read.
    reads: usize,
    sort: HashMap<Tab, (usize, bool)>,
    picked: Rc<BTreeSet<usize>>,
    /// Where the keys are in `shown`, and where a range begins.
    at: Option<usize>,
    from: usize,
    choices: Choices,
    stamps: [Option<Stamp>; 2],
    looking: bool,
    watched: bool,
    why: Option<String>,
    scroll: UniformListScrollHandle,
}
fn side(mode: EditorMode) -> Option<usize> {
    match mode {
        EditorMode::Pcb => Some(0),
        EditorMode::Schematic => Some(1),
        _ => None,
    }
}
impl Panel {
    fn tab(&self, mode: EditorMode) -> Option<Tab> {
        let i = side(mode)?;
        Some(self.tabs[i].unwrap_or([Tab::BOARD[0], Tab::SHEET[0]][i]))
    }
    /// It has the keys on this page.
    pub(super) fn typing(&self, mode: EditorMode) -> bool {
        self.open && self.focus == Focus::Query && side(mode).is_some()
    }
    fn row(&self, tab: Tab, i: usize) -> Option<&Row> {
        self.rows.get(&tab)?.get(i)
    }
    fn arrange(&mut self, mode: EditorMode, unit: crate::engine::LengthUnit) {
        let Some(tab) = self.tab(mode) else { return };
        let sort = self.sort.get(&tab).copied().unwrap_or((0, false));
        let now = (tab, self.query.clone(), self.choices.clone(), sort, unit, self.reads);
        if self.made.as_ref() == Some(&now) {
            return;
        }
        if self.made.as_ref().is_none_or(|m| m.0 != tab) {
            self.picked = Rc::default();
        }
        let rows = self.rows.get(&tab).map_or(&[][..], Vec::as_slice);
        self.shown = Rc::new(arranged(rows, tab, &self.query, [self.choices.hidden, self.choices.library], sort, unit));
        let shown = self.shown.clone();
        self.picked = Rc::new(self.picked.iter().copied().filter(|p| shown.contains(p)).collect());
        self.at = self.picked.first().and_then(|p| shown.iter().position(|s| s == p));
        self.from = self.at.unwrap_or(0);
        self.made = Some(now);
    }
    fn take(&mut self, new: Rows, i: usize) {
        // What was picked stays so, wherever it is in the new list.
        let tab = self.made.as_ref().map(|m| m.0);
        let was: Vec<Place> = tab.map_or(vec![], |t| self.picked.iter().filter_map(|&p| Some(self.row(t, p)?.place.clone())).collect());
        let mut all = (*self.rows).clone();
        all.retain(|t, _| !(if i == 0 { &Tab::BOARD[..] } else { &Tab::SHEET[..] }).contains(t));
        all.extend(new);
        self.rows = Rc::new(all);
        if let Some(rows) = tab.and_then(|t| self.rows.get(&t)) {
            self.picked = Rc::new(rows.iter().enumerate().filter(|(_, r)| was.contains(&r.place)).map(|(i, _)| i).collect());
        }
        self.reads += 1;
    }
    /// Pick what is at `at` of the list: alone, with all from where the range began, or in turn.
    fn pick(&mut self, at: usize, range: bool, turn: bool) {
        let Some(&row) = self.shown.get(at) else { return };
        let mut picked = if turn { (*self.picked).clone() } else { BTreeSet::new() };
        if range {
            picked.extend(&self.shown[self.from.min(at)..=self.from.max(at).min(self.shown.len() - 1)]);
        } else {
            if !(turn && picked.remove(&row)) {
                picked.insert(row);
            }
            self.from = at;
        }
        (self.picked, self.at) = (Rc::new(picked), Some(at));
        self.scroll.scroll_to_item(at, ScrollStrategy::Center);
    }
    /// The picked rows as a table, in the order of the list.
    fn copied(&self, tab: Tab, unit: crate::engine::LengthUnit) -> String {
        let line = |r: &Row| r.cells.iter().map(|c| c.shown(unit)).collect::<Vec<_>>().join("\t") + "\n";
        self.shown.iter().filter(|i| self.picked.contains(i)).filter_map(|&i| self.row(tab, i)).map(line).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Press {
    Close,
    Query,
    Tab(Tab),
    Sort(usize),
    Row { at: usize, range: bool, turn: bool, open: bool },
    Follow(Follow),
    Hidden,
    Library,
    Copy,
}

impl KicadBloodPane {
    pub(super) fn toggle_search(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let page = side(self.mode()).ok_or("The Search panel works on a board or a schematic")?;
        let p = &mut self.search;
        if p.open {
            (p.open, p.focus) = (false, Focus::No);
            return Ok(());
        }
        (p.open, p.focus, p.choices, p.stamps[page]) = (true, Focus::Query, Choices::load(), None);
        self.look_for_search(cx);
        if !std::mem::replace(&mut self.search.watched, true) {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(400)).await;
                    let on = this.update(cx, |this, cx| {
                        this.look_for_search(cx);
                        this.search.watched = this.search.open;
                        this.search.open
                    });
                    if !on.unwrap_or(false) {
                        return;
                    }
                }
            })
            .detach();
        }
        Ok(())
    }
    fn search_variant(&self, root: Option<&Path>) -> Option<String> {
        let found = match root {
            Some(root) => crate::engine::agents::current_variant_for_path(root, 1),
            None => crate::engine::agents::current_variant(self.sheets.get(&EditorMode::Pcb)?.doc.handle(), 3),
        };
        // While the engine is at something else the last answer stands.
        Some(found.ok()?.unwrap_or_default())
    }
    fn search_stamp(&mut self) -> Option<Stamp> {
        if self.mode() == EditorMode::Pcb {
            let variant = self.search_variant(None).or_else(|| Some(self.search.stamps[0].as_ref()?.1.clone())).unwrap_or_default();
            let sheet = self.sheets.get(&EditorMode::Pcb)?;
            let open = sheet.unrouted.iter().map(|u| u.lines.len()).sum();
            return Some((vec![(sheet.doc.path().to_owned(), sheet.doc.revision())], variant, open));
        }
        let tree = self.hierarchy.tree.as_ref()?;
        let (root, files, count) = (tree.root_file.clone(), tree.unique_files(), tree.nodes.len());
        let variant = self.search_variant(Some(&root)).or_else(|| Some(self.search.stamps[1].as_ref()?.1.clone())).unwrap_or_default();
        let files = files.into_iter().map(|f| {
            let open = self.open_schematics().find(|s| is_file(&f, s.doc.path())).map(|s| s.doc.revision());
            let saved = || std::fs::metadata(&f).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
            let mark = open.unwrap_or_else(saved);
            (f, mark)
        });
        Some((files.collect(), variant, count))
    }
    /// Reads the rows again when what they are from has changed.
    fn look_for_search(&mut self, cx: &mut Context<Self>) {
        let mode = self.mode();
        let Some(i) = side(mode).filter(|_| self.search.open && !self.search.looking) else { return };
        let Some(stamp) = self.search_stamp().filter(|s| self.search.stamps[i].as_ref() != Some(s)) else { return };
        self.search.stamps[i] = Some(stamp.clone());
        let work = match self.search_work(mode, stamp.1) {
            Ok(work) => work,
            Err(why) => {
                self.search.why = Some(why);
                return cx.notify();
            }
        };
        self.search.looking = true;
        let work = cx.background_executor().spawn(async move { work() });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                this.search.looking = false;
                match found {
                    Ok(rows) => {
                        let rows = this.search_groups(rows);
                        this.search.why = None;
                        this.search.take(rows, i);
                    }
                    Err(why) => this.search.why = Some(why),
                }
                cx.notify();
            });
        })
        .detach();
    }
    #[allow(clippy::type_complexity)]
    fn search_work(&mut self, mode: EditorMode, variant: String) -> Result<Box<dyn FnOnce() -> Result<Rows, String> + Send>, String> {
        let settings = |file: &Path| std::fs::read(file.with_extension("kicad_pro")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if mode == EditorMode::Pcb {
            let sheet = self.sheets.get_mut(&EditorMode::Pcb).ok_or("Open the board first")?;
            let (text, nets, path) = (sheet.doc.text()?, sheet.doc.net_rows()?, sheet.doc.path().to_owned());
            return Ok(Box::new(move || {
                let tree = sexpr::parse(&text).map_err(|e| format!("{}: {e:?}", path.display()))?;
                Ok(on_board(&tree, &path, &settings(&path), &variant, nets))
            }));
        }
        let sheets = self.sheets_now()?;
        let tree = self.hierarchy.tree.clone().ok_or("Open a schematic first")?;
        Ok(Box::new(move || Ok(on_sheets(&sheets, &tree, &settings(&tree.root_file), &variant))))
    }
    /// Where groups are: the middle of all that is in them, as in KiCad.
    fn search_groups(&mut self, mut rows: Rows) -> Rows {
        use super::search_rows::Cell;
        let middle = |doc: &mut Document, scene: &Scene, id: &str| -> Option<XY> {
            let group = doc.find(id).ok()?;
            let [l, t, r, b] = scene.bounds_of(&doc.group_leaves(&[group]).ok()?)?;
            Some([(l + r) / 2., (t + b) / 2.])
        };
        let mut read: HashMap<PathBuf, Option<(Document, Scene)>> = HashMap::new();
        for (tab, first) in [(Tab::Groups, 2), (Tab::SheetGroups, 2)] {
            for row in rows.get_mut(&tab).into_iter().flatten() {
                let Place::Items(on, ids) = &row.place else { continue };
                let Some(id) = ids.first() else { continue };
                let at = match on {
                    None => self.sheets.get_mut(&EditorMode::Pcb).and_then(|s| middle(&mut s.doc, &s.scene, id)),
                    Some((file, _)) => match self.open_schematics().find(|s| is_file(file, s.doc.path())) {
                        Some(s) => middle(&mut s.doc, &s.scene, id),
                        // One that is not open is read for this only.
                        None => read.entry(file.clone()).or_insert_with(|| {
                            let mut doc = Document::open(file).ok()?;
                            let scene = doc.scene().ok()?;
                            Some((doc, scene))
                        }).as_mut().and_then(|(doc, scene)| middle(doc, scene, id)),
                    },
                };
                if let Some([x, y]) = at {
                    (row.cells[first], row.cells[first + 1]) = (Cell::Long(x), Cell::Long(y));
                }
            }
        }
        rows
    }

    /// Selects what is picked, unless it is on more than one page.
    fn search_select(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let mode = self.mode();
        let Some(tab) = self.search.tab(mode) else { return Ok(()) };
        let places: Vec<Place> = self.search.picked.iter().filter_map(|&i| Some(self.search.row(tab, i)?.place.clone())).collect();
        let mut nets = vec![];
        let mut ids = vec![];
        let mut page = None;
        for place in places {
            match place {
                Place::Net(net) => nets.push(net),
                Place::Items(on, more) => {
                    if page.as_ref().is_some_and(|p| *p != on) {
                        self.sheet()?.select(vec![])?;
                        return Ok(());
                    }
                    page = Some(on);
                    ids.extend(more);
                }
            }
        }
        if matches!(tab, Tab::Nets | Tab::Ratsnest) {
            let sheet = self.sheet()?;
            let shown = sheet.highlight_mem.highlight_explicit_many(&nets).to_vec();
            sheet.highlight_many(&shown)?;
            self.ui.layers.highlighted_net = nets.into_iter().next();
            return Ok(());
        }
        if let Some(Some((file, copy))) = page {
            let here = self.hierarchy.active_node().is_some_and(|n| n.instance_path == copy && is_file(&n.file, &file));
            if !here {
                self.activate_schematic_sync(&file, Some(&copy))?;
                self.show_active_copy()?;
                self.enter(mode, cx);
            }
        }
        let follow = self.search.choices.follow;
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        sheet.select(ids.into_iter().map(Address::Name).collect())?;
        sheet.scene.selected = sheet.tools.selection.iter().copied().collect();
        let all: Vec<u64> = sheet.tools.selection.iter().copied().collect();
        let leaves = sheet.doc.group_leaves(&all).unwrap_or(all);
        if let Some(bounds) = sheet.scene.bounds_of(&leaves) {
            match follow {
                Follow::No => {}
                Follow::Zoom => sheet.view.fit(bounds),
                Follow::Pan => {
                    let [l, t, r, b] = bounds;
                    let scale = sheet.view.px_per_mm();
                    sheet.view.set_camera([(l + r) / 2., (t + b) / 2.], scale);
                }
            }
        }
        self.sync();
        Ok(())
    }
    /// A double click or Enter: its properties, or for a net the net classes.
    fn search_open(&mut self) -> Result<(), String> {
        if matches!(self.search.tab(self.mode()), Some(Tab::Nets | Tab::Ratsnest)) {
            self.open_board_setup();
            if self.board_setup.is_open {
                self.board_setup.tab = board_setup::Tab::Classes;
            }
            return Ok(());
        }
        self.search.focus = Focus::No;
        self.open_bulk(bulk::Kind::Own)
    }
    pub(super) fn search_press(&mut self, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        let mode = self.mode();
        let unit = self.ui.status_bar.unit();
        let p = &mut self.search;
        let Some(tab) = p.tab(mode) else { return };
        let mut done = Ok(());
        match press {
            Press::Close => (p.open, p.focus) = (false, Focus::No),
            Press::Query => p.focus = Focus::Query,
            Press::Tab(to) => {
                p.tabs[side(mode).unwrap_or(0)] = Some(to);
                p.scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
            Press::Sort(column) => {
                let was = p.sort.get(&tab).copied().unwrap_or((0, false));
                p.sort.insert(tab, (column, was.0 == column && !was.1));
            }
            Press::Row { at, range, turn, open } => {
                p.focus = Focus::List;
                p.pick(at, range, turn);
                done = self.search_select(cx);
                if open && done.is_ok() {
                    done = self.search_open();
                }
            }
            Press::Follow(to) => p.choices.follow = if p.choices.follow == to { Follow::No } else { to },
            Press::Hidden => p.choices.hidden = !p.choices.hidden,
            Press::Library => p.choices.library = !p.choices.library,
            Press::Copy => cx.write_to_clipboard(ClipboardItem::new_string(p.copied(tab, unit))),
        }
        if matches!(press, Press::Follow(_) | Press::Hidden | Press::Library) {
            self.search.choices.save();
        }
        self.say(done);
        cx.notify();
    }
    /// A key while the panel has them. `false` for one it has no use for.
    pub(super) fn search_key(&mut self, key: &str, cmd: bool, shift: bool, typed: Option<&str>, cx: &mut Context<Self>) -> bool {
        let mode = self.mode();
        let unit = self.ui.status_bar.unit();
        let Some(tab) = self.search.tab(mode).filter(|_| self.search.open && self.search.focus != Focus::No) else { return false };
        cx.notify();
        self.search.arrange(mode, unit);
        let p = &mut self.search;
        let typing = p.focus == Focus::Query;
        let count = p.shown.len();
        let mut done = Ok(());
        match (key, cmd) {
            ("f", true) => p.focus = Focus::Query,
            ("tab", true) => {
                let all: &[Tab] = if mode == EditorMode::Pcb { &Tab::BOARD } else { &Tab::SHEET };
                let now = all.iter().position(|t| *t == tab).unwrap_or(0);
                p.tabs[side(mode).unwrap_or(0)] = Some(all[(now + if shift { all.len() - 1 } else { 1 }) % all.len()]);
            }
            ("escape", _) if typing && !p.query.is_empty() => p.query.clear(),
            ("escape", _) => p.focus = Focus::No,
            ("down" | "enter", false) if typing => {
                if count > 0 {
                    p.focus = Focus::List;
                    p.pick(0, false, false);
                    done = self.search_select(cx);
                    if key == "enter" && done.is_ok() {
                        done = self.search_open();
                    }
                }
            }
            ("backspace", _) if typing => drop(p.query.pop()),
            ("v", true) if typing => p.query.extend(cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default().lines().next()),
            ("a", true) if !typing => {
                p.picked = Rc::new(p.shown.iter().copied().collect());
                done = self.search_select(cx);
            }
            ("c", true) if !typing => cx.write_to_clipboard(ClipboardItem::new_string(p.copied(tab, unit))),
            ("down" | "up", false) if count > 0 => {
                let at = p.at.map_or(0, |at| if key == "down" { (at + 1).min(count - 1) } else { at.saturating_sub(1) });
                p.pick(at, shift, false);
                done = self.search_select(cx);
            }
            ("enter", false) => done = self.search_open(),
            _ => match typed.filter(|_| typing) {
                Some(text) => p.query.push_str(text),
                None => return typing && !cmd,
            },
        }
        self.say(done);
        true
    }
    /// The drawing has the keys again.
    pub(super) fn leave_search(&mut self) {
        self.search.focus = Focus::No;
    }
    pub(super) fn draw_search(&mut self, t: &Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let mode = self.mode();
        let unit = self.ui.status_bar.unit();
        let tab = self.search.tab(mode).filter(|_| self.search.open)?;
        self.search.arrange(mode, unit);
        let (t, p) = (*t, &self.search);
        let press = |to: Press| cx.listener(move |this, _: &MouseDownEvent, window, cx| this.search_press(to.clone(), window, cx));
        let rule = || div().w(px(1.)).h(px(16.)).bg(t.line());
        let chip = |id: SharedString, label: String, hint: &'static str, on: bool, to: Press| {
            div().id(id).h(px(22.)).px_2().flex().items_center().flex_shrink_0().whitespace_nowrap().text_size(px(11.)).cursor_pointer()
                .border_1().border_color(if on { t.accent() } else { t.line() }).bg(if on { t.active() } else { t.bg() }).text_color(if on { t.text() } else { t.dim() })
                .hover(move |s| s.bg(t.hover())).tooltip(tooltip(hint, None, t)).on_mouse_down(MouseButton::Left, press(to)).child(SharedString::from(label))
        };
        let typing = p.focus == Focus::Query;
        let query = div().id("search-query").w(px(220.)).h(px(22.)).px_2().flex().items_center().gap_1().overflow_hidden().whitespace_nowrap().bg(t.bg()).border_1()
            .border_color(if typing { t.accent() } else { t.line() }).cursor_text().text_size(px(11.)).on_mouse_down(MouseButton::Left, press(Press::Query))
            .child(icon(Icon::Search).size(px(12.)).text_color(t.dim()))
            .child(match (p.query.as_str(), typing) {
                ("", false) => div().text_color(t.faint()).child("Search"),
                (text, false) => div().text_color(t.text()).child(SharedString::from(text.to_owned())),
                (text, true) => div().text_color(t.text()).child(crate::ui::caret::text(format!("{text}|"), text.len())),
            });
        let all: &[Tab] = if mode == EditorMode::Pcb { &Tab::BOARD } else { &Tab::SHEET };
        let tabs = all.iter().map(|&to| {
            let label = if to == tab && !p.query.is_empty() { format!("{} ({})", to.label(), p.shown.len()) } else { to.label().into() };
            chip(format!("search-tab-{to:?}").into(), label, "Ctrl+Tab goes to the next list", to == tab, Press::Tab(to))
        });
        let follow = p.choices.follow;
        let bar = div().flex().flex_wrap().items_center().gap_1().px_2().py_1().flex_shrink_0().border_b_1().border_color(t.line()).bg(t.raise())
            .child(query)
            .children(tabs)
            .child(rule())
            .child(chip("search-pan".into(), "Pan".into(), "Pan to what is picked", follow == Follow::Pan, Press::Follow(Follow::Pan)))
            .child(chip("search-zoom".into(), "Zoom".into(), "Zoom to what is picked", follow == Follow::Zoom, Press::Follow(Follow::Zoom)))
            .child(chip("search-hidden".into(), "Hidden fields".into(), "Look in fields that are hidden too", p.choices.hidden, Press::Hidden))
            .child(chip("search-library".into(), "Library data".into(), "Look in library links, descriptions and keywords too", p.choices.library, Press::Library))
            .child(chip("search-copy".into(), "Copy".into(), "Copy the picked rows as a table (Ctrl+C in the list)", false, Press::Copy))
            .child(div().flex_1())
            .child(div().id("search-close").p(px(3.)).cursor_pointer().hover(move |s| s.bg(t.hover())).tooltip(tooltip("Close Search", Some("Ctrl+G"), t))
                .on_mouse_down(MouseButton::Left, press(Press::Close)).child(icon(Icon::Close).size(px(12.)).text_color(t.dim())));
        let columns = tab.columns();
        let whole: f32 = columns.iter().map(|c| c.1).sum();
        let cell = move |c: usize| {
            let (_, share, side) = columns[c];
            div().w(relative(share / whole)).px_1().flex_shrink_0().flex().items_center().overflow_hidden().whitespace_nowrap().map(|d| match side {
                Side::Left => d,
                Side::Middle => d.justify_center(),
                Side::Right => d.justify_end(),
            })
        };
        let (by, down) = p.sort.get(&tab).copied().unwrap_or((0, false));
        let head = (0..columns.len()).map(|c| {
            cell(c).id(("search-head", c)).h_full().gap_1().cursor_pointer().text_color(if c == by { t.accent() } else { t.dim() }).hover(move |s| s.text_color(t.text()))
                .on_mouse_down(MouseButton::Left, press(Press::Sort(c))).child(columns[c].0)
                .when(c == by, |d| d.child(icon(if down { Icon::ChevronDown } else { Icon::ChevronUp }).size(px(10.)).text_color(t.accent())))
        });
        let (rows, shown, picked, this) = (p.rows.clone(), p.shown.clone(), p.picked.clone(), cx.entity());
        let list = uniform_list("search-rows", shown.len(), move |range, _, _| {
            range.filter_map(|at| {
                let i = shown[at];
                let row = rows.get(&tab)?.get(i)?;
                let (on, this) = (picked.contains(&i), this.clone());
                Some(div().id(at).w_full().h(px(22.)).px_2().flex().items_center().text_size(px(11.)).cursor_pointer().bg(if on { t.active() } else { t.panel() }).hover(move |s| s.bg(t.hover()))
                    .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, window, cx| {
                        let turn = if cfg!(target_os = "macos") { e.modifiers.platform } else { e.modifiers.control };
                        let to = Press::Row { at, range: e.modifiers.shift, turn, open: e.click_count > 1 };
                        this.update(cx, |pane, cx| pane.search_press(to, window, cx));
                    })
                    .children(row.cells.iter().enumerate().map(|(c, v)| cell(c).text_color(if c == 0 { t.text() } else { t.dim() }).child(div().truncate().child(SharedString::from(v.shown(unit)))))))
            })
            .collect()
        })
        .track_scroll(self.search.scroll.clone());
        let note = match &p.why {
            Some(why) => Some((why.clone(), t.warn())),
            None if p.looking && p.shown.is_empty() => Some(("Reading…".into(), t.dim())),
            None if p.shown.is_empty() => Some((if p.query.is_empty() { "There is nothing of this sort here" } else { "Nothing found" }.into(), t.dim())),
            None => None,
        };
        Some(div().id("search-panel").h(px(HEIGHT)).flex_shrink_0().flex().flex_col().overflow_hidden().bg(t.panel()).border_t_1().border_color(t.line())
            .child(bar)
            .child(div().h(px(24.)).flex_shrink_0().px_2().flex().items_center().text_size(px(11.)).border_b_1().border_color(t.line()).children(head))
            .children(note.map(|(text, color)| div().px_2().py_2().text_size(px(11.)).text_color(color).child(SharedString::from(text))))
            .child(list.flex_1().min_h_0())
            .into_any_element())
    }
}

#[cfg(test)]
#[path = "search_panel_tests.rs"]
mod tests;
