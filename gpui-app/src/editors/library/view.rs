//! The symbol and footprint editors on screen: toolbar, canvas, fields, and the pin or pad table.
use super::*;
use crate::{
    canvas::{Marker, Scene, Viewport},
    editors::{corners::{Grip, nearest_grip}, footprint_editor::{self, FootprintKind}, pad_shapes, symbol_editor::{self, OWN_FIELDS, SymbolKind}},
    editors::tools::discs,
    theme::{Theme, layer_color},
    ui::icons::{icon, icon_button, tooltip},
};
use gpui::{
    AnyElement, App, ClipboardItem, Context, CursorStyle, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Point, Render, Rgba,
    ScrollWheelEvent, SharedString, Stateful, Window, anchored, deferred, div, prelude::*, px, uniform_list,
};
use std::rc::Rc;

#[path = "import.rs"]
mod import;
#[path = "grips.rs"]
mod grips;
#[path = "outset.rs"]
mod outset;
#[path = "cleanup.rs"]
mod cleanup;
#[path = "convert.rs"]
mod convert;
#[path = "table.rs"]
mod table;

const MIXED: &str = "(mixed)";
const BODY_GRIDS: &[f64] = &[1.27, 0.635, 0.254, 2.54];
const PAD_GRIDS: &[f64] = &[0.05, 0.1, 0.25, 0.5, 1.];

/// In the order of `dimensions::Kind::ALL`.
const KINDS: [&str; 5] = ["Between two points", "Across or up and down", "Radius", "Leader", "Centre mark"];

enum Drag {
    Pan(Point<Pixels>),
    Move { from: XY, to: XY },
    Marquee { from: XY, to: XY, add: bool },
    /// A point of the selected item, in canvas millimetres once it has moved.
    Grip { grip: Grip, to: Option<XY> },
}

impl Drag {
    /// Which change it makes. Where it has come to by now is still the same one, and what only looks or
    /// selects makes none.
    fn begun(&self) -> Option<(Option<XY>, Option<Grip>)> {
        match self {
            Drag::Move { from, .. } => Some((Some(*from), None)),
            Drag::Grip { grip, .. } => Some((None, Some(*grip))),
            Drag::Pan(_) | Drag::Marquee { .. } => None,
        }
    }
}

/// What a value being typed belongs to.
#[derive(Clone, PartialEq)]
enum Target {
    /// These items, or the whole symbol or footprint when empty.
    Items(BTreeSet<u64>),
    /// The pins of one row of the table, in the order of its numbers.
    Row(Vec<u64>),
    Array(usize),
    Import(usize),
    Outset(usize),
    Search,
}

#[derive(Clone)]
struct Editing {
    target: Target,
    field: Field,
    text: Vec<char>,
    caret: usize,
    /// All of it is selected, so typing replaces it.
    all: bool,
}

impl Editing {
    /// What is typed, and for which value of what: the same text elsewhere is something else.
    fn draft(&self) -> impl PartialEq + use<> {
        let of = &self.field;
        (self.target.clone(), (of.label.clone(), of.path.clone(), of.index), self.text.clone())
    }
    /// The value of an item that is not the one it has. Searches and forms change nothing yet.
    fn changes_part(&self) -> bool {
        let same = self.text.iter().copied().eq(self.field.value.chars());
        matches!(self.target, Target::Items(_) | Target::Row(_)) && !same && !(self.field.value == MIXED && self.text.is_empty())
    }
}

struct Menu {
    at: Point<Pixels>,
    options: Vec<(SharedString, Option<Rgba>)>,
    current: Option<usize>,
    pick: Rc<dyn Fn(&mut LibraryEditor, usize, &mut Context<LibraryEditor>)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Table,
    Checks,
}

pub enum LibraryEvent {
    /// The dirty flag, title or open file may have changed.
    Changed,
    /// A new footprint, to be opened beside this one.
    Created(std::path::PathBuf),
    /// The open symbol library or footprint was written to disk.
    Saved(std::path::PathBuf),
}

/// The symbol or footprint editor. Mount it as a view; it handles its own keys while focused.
pub struct LibraryEditor {
    pub doc: LibDoc,
    kind: Box<dyn Kind>,
    theme: Theme,
    chrome: crate::nng::chrome::Chrome,
    key_forwarder: Option<crate::nng::events::KeyForwarder>,
    focus: FocusHandle,
    view: Viewport,
    scene: Scene,
    pictures: crate::engine::LibraryPictures,
    current: usize,
    unit: Unit,
    selected: BTreeSet<u64>,
    tool: Tool,
    /// The pad whose shapes are being drawn.
    pad: Option<pad_shapes::Apart>,
    /// Where new footprint drawings go.
    layer: &'static str,
    /// What the numbering tool gives next.
    next: String,
    points: Vec<XY>,
    drag: Option<Drag>,
    editing: Option<Editing>,
    menu: Option<Menu>,
    array: Option<Vec<Field>>,
    /// The rows of Outset, or of what else `asked` says.
    outset: Option<Vec<Field>>,
    asked: outset::Asked,
    /// As each was last drawn.
    outset_kept: [Vec<Field>; 3],
    import: Option<import::Import>,
    panel: Option<Panel>,
    table: table::Table,
    search: String,
    message: Option<String>,
    /// What the file held when Save was refused because somebody else changed it; saving again overwrites that.
    conflict: Option<u64>,
    ime_marked_utf16: usize,
}

impl EventEmitter<LibraryEvent> for LibraryEditor {}

impl Focusable for LibraryEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn parent(cell: &mut Sexpr, outer: usize) -> &mut Sexpr {
    if outer == 0 { cell } else { &mut cell.items_mut()[outer] }
}

impl LibraryEditor {
    pub fn open(path: &Path, cx: &mut App) -> Result<Entity<Self>, String> {
        let doc = LibDoc::open(path)?;
        Ok(cx.new(|cx| Self::new(doc, cx)))
    }

    /// For a document read on a background thread.
    pub fn new(doc: LibDoc, cx: &mut Context<Self>) -> Self {
        let kind: Box<dyn Kind> = if doc.symbols { Box::new(SymbolKind) } else { Box::new(FootprintKind) };
        let current = doc.parts().first().map_or(0, |p| p.0);
        let mut view = Viewport::default();
        view.grid_mm = kind.grid();
        let mut this = Self {
            doc,
            kind,
            theme: Theme::default(),
            focus: cx.focus_handle(),
            view,
            scene: Scene::default(),
            pictures: Default::default(),
            current,
            unit: Unit { number: 1, style: 1 },
            selected: BTreeSet::new(),
            tool: Tool::Select,
            pad: None,
            layer: "F.SilkS",
            next: "1".into(),
            points: vec![],
            drag: None,
            editing: None,
            menu: None,
            array: None,
            outset: None,
            asked: outset::Asked::Outset,
            outset_kept: [outset::rows(), cleanup::rows(), convert::rows()],
            import: None,
            panel: None,
            table: Default::default(),
            search: String::new(),
            message: None,
            conflict: None,
            ime_marked_utf16: 0,
            chrome: crate::nng::chrome::Chrome::default(),
            key_forwarder: None,
        };
        this.show(current, cx);
        this
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn set_chrome(&mut self, chrome: crate::nng::chrome::Chrome, cx: &mut Context<Self>) {
        self.chrome = chrome;
        cx.notify();
    }

    pub fn set_key_forwarder(&mut self, forwarder: crate::nng::events::KeyForwarder) {
        self.key_forwarder = Some(forwarder);
    }

    /// With what is being typed, which saving enters.
    pub fn dirty(&self) -> bool {
        self.doc.dirty() || self.editing.as_ref().is_some_and(Editing::changes_part)
    }

    pub fn title(&self) -> String {
        let name = self.doc.path.file_name().unwrap_or_default().to_string_lossy();
        format!("{name}{}", if self.dirty() { " *" } else { "" })
    }

    fn cell(&self) -> Option<&Sexpr> {
        self.doc.cell(self.current)
    }

    /// A peer loads its own document, so identify the part by name across the read.
    pub(crate) fn split_part(&self) -> Option<(String, Unit)> {
        Some((self.cell()?.arg(0), self.unit))
    }

    pub(crate) fn show_split_part(&mut self, name: &str, unit: Unit, cx: &mut Context<Self>) {
        let Some((cell, _)) = self.doc.parts().into_iter().find(|(_, n)| n == name) else { return };
        self.show_part(cell, unit, cx);
    }

    /// Pending field text, an active drag, a drawing in progress or an open form holds on to what is in the file.
    pub(crate) fn busy(&self) -> bool {
        self.pad.is_some()
            || self.drag.is_some()
            || !self.points.is_empty()
            || self.editing.is_some()
            || self.array.is_some()
            || self.outset.is_some()
            || self.import.is_some()
    }

    /// What rereading the file would lose, to tell whether the person went on since.
    pub(crate) fn work(&self) -> impl PartialEq + use<> {
        let form = |f: &[Field]| f.iter().map(|f| f.value.clone()).collect::<Vec<_>>();
        let drag = self.drag.as_ref().and_then(Drag::begun).map(|d| (d, self.selected.clone()));
        // Looking at another part loses nothing by itself.
        let begun = self.editing.is_some() || !self.points.is_empty() || drag.is_some();
        (
            self.doc.mark(),
            (begun.then_some((self.current, self.unit)), self.editing.as_ref().map(Editing::draft)),
            (self.points.clone(), drag, self.pad.clone()),
            self.array.as_deref().map(form),
            self.outset.as_deref().map(|f| (self.asked, form(f))),
            self.import.as_ref().map(|i| form(i.fields())),
        )
    }

    /// Syncs this library view after another split pane saved the same file.
    /// Clean idle views reload from disk while preserving the active part, unit, and camera;
    /// others keep their state untouched, and `KicadBloodPane::watch_files` asks or waits.
    pub(crate) fn reload_from_peer_save(&mut self, cx: &mut Context<Self>) {
        if !self.doc.written_elsewhere() {
            return;
        }
        if self.dirty() || self.busy() {
            return;
        }
        match LibDoc::open(&self.doc.path) {
            Ok(fresh) => {
                self.take(fresh, cx);
                self.message = Some("Updated from another pane".into());
                cx.notify();
            }
            Err(e) => {
                self.message = Some(format!("Reload failed: {e}"));
                cx.notify();
            }
        }
    }

    /// Shows `fresh`, the same file read again, with the part, unit and camera of before. What was unsaved
    /// or in progress is lost.
    pub(crate) fn take(&mut self, fresh: LibDoc, cx: &mut Context<Self>) {
        let prev_part = self.split_part();
        // Child indices shift when drawings were added or deleted, so only UUIDs find an item again.
        let chosen = self.cell().map(|c| uuids(c, &self.selected)).unwrap_or_default();
        self.cancel();
        self.pad = None;
        self.doc = fresh;
        self.conflict = None;
        self.message = None;
        // LibDoc::open starts at state 0, so reset the pin/pad table cache and Shift-click
        // anchor unconditionally so stale row indices, counts, and duplicates are never reused.
        self.table = Default::default();
        let (cell, unit, kept) = resolve_reloaded_part(&self.doc, prev_part);
        self.current = cell;
        self.unit = unit;
        self.selected = self.cell().filter(|_| kept).map(|c| with_uuids(c, &chosen)).unwrap_or_default();
        self.refresh(cx);
        if !kept {
            self.view.fit(self.scene.bounds());
        }
    }

    /// Show one symbol of the library, by the index `LibDoc::parts` gives.
    pub fn show(&mut self, cell: usize, cx: &mut Context<Self>) {
        self.show_part(cell, Unit { number: 1, style: 1 }, cx);
    }

    fn show_part(&mut self, cell: usize, unit: Unit, cx: &mut Context<Self>) {
        self.current = cell;
        self.unit = unit;
        self.selected.clear();
        self.cancel();
        self.refresh(cx);
        self.view.fit(self.scene.bounds());
    }

    fn cancel(&mut self) {
        self.points.clear();
        self.drag = None;
        self.editing = None;
        self.menu = None;
        self.array = None;
        self.outset = None;
        self.import = None;
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let cell = self.doc.cell(self.current);
        let mut items = cell.map(|c| self.kind.draw(&self.doc, c, self.unit)).unwrap_or_default();
        // Hidden fields and 3D models are not drawn but can be selected in the side panel.
        self.selected.retain(|id| cell.is_some_and(|c| node(c, *id).is_some()));
        let pictures = self.pictures.read(cell, &mut items);
        self.scene = Scene::new(items);
        self.scene.pictures = pictures.into();
        self.sync(cx);
        cx.emit(LibraryEvent::Changed);
    }

    /// Selection and previews, without redrawing the part itself.
    fn sync(&mut self, cx: &mut Context<Self>) {
        self.scene.selected = self.selected.iter().copied().collect();
        self.scene.overlay = self.overlay();
        self.scene.markers.clear();
        if self.panel == Some(Panel::Checks) {
            for p in self.cell().map(|c| self.kind.check(c)).unwrap_or_default() {
                let at = p.id.and_then(|id| anchor(node(self.cell()?, id)?));
                if let Some([x, y]) = at {
                    let color = if p.error { self.theme.danger } else { self.theme.warn };
                    self.scene.markers.push(Marker { at: [x, y * self.kind.y()], color: color << 8 | 0xff });
                }
            }
        }
        cx.notify();
    }

    /// How far the pointer reaches, in millimetres.
    fn reach(&self) -> f64 {
        5. / self.view.px_per_mm()
    }

    /// The one selected item that is drawn, when its points can be pulled.
    fn held(&self) -> Option<(u64, &Sexpr)> {
        let id = *self.selected.first().filter(|_| self.selected.len() == 1 && self.tool == Tool::Select)?;
        self.scene.items().iter().any(|i| i.id == id).then_some(())?;
        Some((id, node(self.cell()?, id)?))
    }

    /// Where the pointer means: on the grid, but for a dimension also at a pad or a corner within reach.
    fn aim(&self, raw: XY) -> XY {
        let measures = match &self.drag {
            Some(Drag::Grip { .. }) => self.held().is_some_and(|(_, n)| n.key() == "dimension"),
            _ => matches!(self.tool, Tool::Dimension(_)),
        };
        let far = |p: &XY| (p[0] - raw[0]).hypot(p[1] - raw[1]);
        let mark = self.cell().filter(|_| measures).and_then(|c| grips::marks(c).into_iter().min_by(|a, b| far(a).total_cmp(&far(b))));
        mark.filter(|p| far(p) <= 1.6 * self.reach()).unwrap_or_else(|| self.view.snap(raw))
    }

    /// Its points on the canvas.
    fn grips(&self) -> Vec<(Grip, XY)> {
        let mut all = self.held().map_or(vec![], |(_, n)| grips::grips(n, self.reach()));
        all.iter_mut().for_each(|g| g.1[1] *= self.kind.y());
        all
    }

    /// The selected item with that point at `to` on the canvas.
    fn pulled(&self, grip: Grip, [x, y]: XY) -> Result<(u64, Sexpr), String> {
        let (id, n) = self.held().ok_or("The item is gone")?;
        Ok((id, grips::pulled(n, grip, [x, y * self.kind.y()])?))
    }

    fn overlay(&self) -> Vec<Item> {
        let ghost = self.theme.accent << 8 | 0xc0;
        let line = |shape| Item { id: 0, layer: 0, color: ghost, shape };
        let hair = 1.5 / self.view.px_per_mm();
        // The origin cross is in millimetres: the zoom is not known until the first layout. No width draws a hairline.
        let o = self.kind.grid();
        let mut out = vec![line(Shape::Line([-o, 0.], [o, 0.], 0.)), line(Shape::Line([0., -o], [0., o], 0.))];
        out.extend(self.import.iter().flat_map(|i| i.ghost.iter().cloned()));
        match &self.drag {
            Some(Drag::Move { from, to }) if from != to => {
                let d = [to[0] - from[0], to[1] - from[1]];
                let picked = self.scene.items().iter().filter(|i| self.selected.contains(&i.id));
                out.extend(picked.map(|i| Item { shape: crate::editors::tools::shifted(&i.shape, d), ..i.clone() }));
            }
            Some(Drag::Marquee { from: [x, y], to: [r, b], .. }) => {
                out.push(line(Shape::Polygon([[*x, *y], [*r, *y], [*r, *b], [*x, *b]].into(), hair)));
            }
            Some(Drag::Grip { grip, to: Some(to) }) => {
                if let (Ok((id, new)), Some(mut cell)) = (self.pulled(*grip, *to), self.cell().cloned()) {
                    let place = |p: XY| [p[0], p[1] * self.kind.y()];
                    let edge = grips::edge(&new);
                    let at = grips::grips(&new, 0.).into_iter().find(|g| g.0 == *grip).map_or(*to, |g| place(g.1));
                    if let Some(n) = node_mut(&mut cell, id) {
                        *n = new;
                    }
                    out.extend(self.kind.draw(&self.doc, &cell, self.unit).into_iter().filter(|i| i.id == id));
                    out.extend(edge.iter().flat_map(|v| v.windows(2)).map(|s| line(Shape::Line(place(s[0]), place(s[1]), hair))));
                    out.extend(discs(&[(*grip, at)], Some(*grip), self.reach()));
                }
            }
            None | Some(Drag::Pan(_) | Drag::Grip { .. }) => out.extend(discs(&self.grips(), None, self.reach())),
            _ => {}
        }
        if let (Some(&a), Some(c)) = (self.points.last(), self.view.cursor.map(|c| self.aim(c))) {
            match (self.tool, &self.points[..]) {
                (Tool::Line | Tool::Polygon, placed) => {
                    out.extend(placed.windows(2).map(|s| line(Shape::Line(s[0], s[1], hair))));
                    out.push(line(Shape::Line(a, c, hair)));
                    if self.tool == Tool::Polygon && placed.len() > 1 {
                        out.push(line(Shape::Line(c, placed[0], hair)));
                    }
                }
                (Tool::Rect, _) => out.push(line(Shape::Polygon([a, [c[0], a[1]], c, [a[0], c[1]]].into(), hair))),
                (Tool::Circle, _) => {
                    out.push(line(Shape::Circle(a, (c[0] - a[0]).hypot(c[1] - a[1]).max(hair), hair)))
                }
                (Tool::Arc, [start, end]) => out.push(line(arc_through(*start, c, *end, hair))),
                (Tool::Arc, _) => out.push(line(Shape::Line(a, c, hair))),
                (Tool::Dimension(kind), [start, rest @ ..]) => {
                    let new = dimensions::Style::default().start(kind, self.layer, *start);
                    let d = new.drawn(*rest.first().unwrap_or(&c), rest.first().map(|_| c));
                    if !d.flat() {
                        out.extend(d.shapes().into_iter().map(line));
                        let w = &d.words;
                        out.extend((kind != dimensions::Kind::Center).then(|| line(Shape::Text(w.at, w.text.clone(), w.size[1], w.angle))));
                    }
                }
                (Tool::Curve | Tool::Ellipse | Tool::EllipseArc, placed) => {
                    let mut run = |v: &[XY]| out.extend(v.windows(2).map(|s| line(Shape::Line(s[0], s[1], hair))));
                    let mut p = placed.to_vec();
                    p.push(c);
                    match (self.tool, &p[..]) {
                        (Tool::Curve, [a, b]) => run(&[*a, *b]),
                        // Until its end is clicked it runs straight into the cursor.
                        (Tool::Curve, [a, b, d]) => {
                            run(&Figure::Curve([*a, *b, *d, *d]).lines()[0]);
                            run(&[*a, *b]);
                        }
                        (Tool::EllipseArc, [a, b] | [a, b, _]) => {
                            let whole = Oval::between(*a, *b);
                            run(&whole.line());
                            if let [_, _, to] = p[..] {
                                run(&[whole.center, to]);
                            }
                        }
                        _ => {}
                    }
                    match super::drawn(self.tool, &p) {
                        Some(f @ Figure::Curve(_)) => {
                            run(&f.lines()[0]);
                            run(&p[2..]);
                        }
                        Some(Figure::Oval(o)) => run(&o.line()),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn attempt<T>(&mut self, cx: &mut Context<Self>, r: Result<T, String>) -> Option<T> {
        let ok = match r {
            Ok(v) => {
                self.message = None;
                Some(v)
            }
            Err(e) => {
                self.message = Some(e);
                None
            }
        };
        self.refresh(cx);
        ok
    }

    fn edit<T>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Sexpr) -> Result<T, String>) -> Option<T> {
        let r = self.doc.edit(&*self.kind, self.current, f);
        self.attempt(cx, r)
    }

    fn edit_selected(&mut self, cx: &mut Context<Self>, f: impl Fn(&mut Sexpr)) {
        let ids = self.selected.clone();
        self.edit(cx, |cell| {
            ids.iter().filter_map(|id| node_mut(cell, *id).map(&f)).for_each(drop);
            Ok(())
        });
    }

    /// `delta` in canvas millimetres.
    pub fn move_selected(&mut self, [dx, dy]: XY, cx: &mut Context<Self>) {
        let dy = dy * self.kind.y();
        self.edit_selected(cx, |n| transform(n, &|[x, y]| [x + dx, y + dy], 0.));
    }

    fn pivot(&self) -> Option<XY> {
        let cell = self.cell()?;
        if let (1, Some(id)) = (self.selected.len(), self.selected.first()) {
            return anchor(node(cell, *id)?);
        }
        let [x, y, r, b] = self.scene.selection_bounds()?;
        let part = if self.doc.symbols { 0.5 } else { 1. };
        let [cx, cy] = self.view.snap_to([(x + r) / 2., (y + b) / 2.], part);
        Some([cx, cy * self.kind.y()])
    }

    pub fn rotate_selected(&mut self, degrees: f64, cx: &mut Context<Self>) {
        let Some(c) = self.pivot() else { return };
        // `spin` works on a Y-down screen; a Y-up file turns the other way.
        let turn = degrees * self.kind.y();
        self.edit_selected(cx, |n| transform(n, &|p| spin(p, c, turn), degrees));
    }

    pub fn mirror_selected(&mut self, vertical: bool, cx: &mut Context<Self>) {
        let Some(c) = self.pivot() else { return };
        self.edit_selected(cx, |n| mirror(n, c, vertical));
    }

    pub fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            return;
        }
        let ids = self.selected.clone();
        let done = self.edit(cx, |cell| {
            let fixed = |n: &Sexpr| n.key() == "property" && OWN_FIELDS.contains(&n.arg(0).as_str());
            if let Some(n) = ids.iter().filter_map(|id| node(cell, *id)).find(|n| fixed(n)) {
                return Err(format!("{} cannot be deleted, hide it instead", n.arg(0)));
            }
            for id in ids.iter().rev() {
                parent(cell, (id >> 32) as usize).items_mut().remove(*id as u32 as usize);
            }
            Ok(())
        });
        if done.is_some() {
            self.selected.clear();
            self.sync(cx);
        }
    }

    /// The selected items without fields, which cannot be repeated.
    fn picked(&self) -> Vec<(usize, Sexpr)> {
        let Some(cell) = self.cell() else { return vec![] };
        let nodes = self.selected.iter().filter_map(|id| Some(((id >> 32) as usize, node(cell, *id)?.clone())));
        nodes.filter(|(_, n)| n.key() != "property").collect()
    }

    /// Add nodes to their parents and select them.
    fn add(&mut self, nodes: Vec<(usize, Sexpr)>, cx: &mut Context<Self>) {
        let made = self.edit(cx, |cell| {
            let mut made = BTreeSet::new();
            for (outer, mut n) in nodes {
                renew(&mut n);
                let p = parent(cell, outer);
                p.items_mut().push(n);
                made.insert(id(outer, p.items().len() - 1));
            }
            Ok(made)
        });
        if let Some(made) = made {
            self.selected = made;
            self.sync(cx);
        }
    }

    pub fn duplicate_selected(&mut self, cx: &mut Context<Self>) {
        let g = self.view.grid_mm;
        let mut nodes = self.picked();
        nodes.iter_mut().for_each(|(_, n)| transform(n, &|[x, y]| [x + g, y + g], 0.));
        self.add(nodes, cx);
    }

    fn clip_key(&self) -> &'static str {
        if self.doc.symbols { "kicad_blood_symbol_items" } else { "kicad_blood_footprint_items" }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let nodes = self.picked();
        if !nodes.is_empty() {
            let text = list(self.clip_key(), nodes.into_iter().map(|n| n.1)).compact();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// Paste copied items with the first one's anchor at the pointer.
    fn paste(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
        let Some(root) = sexpr::parse(&text).ok().filter(|r| r.key() == self.clip_key()) else {
            let what = if self.doc.symbols { "symbol" } else { "footprint" };
            self.message = Some(format!("There are no copied {what} items on the clipboard"));
            return cx.notify();
        };
        if self.cell().is_some_and(|c| c.get("extends").is_some()) {
            self.message = Some("A derived symbol has no drawing of its own".into());
            return cx.notify();
        }
        let mut nodes: Vec<Sexpr> = root.items()[1..].iter().filter(|n| !n.items().is_empty()).cloned().collect();
        let [x, y] = self.view.snap(self.view.cursor.unwrap_or_default());
        let y = y * self.kind.y();
        if let Some([ax, ay]) = nodes.first().and_then(anchor) {
            nodes.iter_mut().for_each(|n| transform(n, &|p| [p[0] + x - ax, p[1] + y - ay], 0.));
        }
        let kind = &*self.kind;
        let unit = self.unit;
        let r = self.doc.edit(kind, self.current, |cell| {
            let outer = kind.holder(cell, unit);
            let mut made = BTreeSet::new();
            for mut n in nodes {
                renew(&mut n);
                let p = parent(cell, outer);
                p.items_mut().push(n);
                made.insert(id(outer, p.items().len() - 1));
            }
            Ok(made)
        });
        if let Some(made) = self.attempt(cx, r) {
            self.selected = made;
            self.set_panel_unit();
            self.sync(cx);
        }
    }

    fn open_array(&mut self, cx: &mut Context<Self>) {
        if self.picked().is_empty() {
            self.message = Some("Select what to repeat first".into());
        } else {
            let pitch = if self.doc.symbols { "2.54" } else { "1" };
            let row = |label: &str, value: &str| Field {
                label: label.into(),
                path: vec![],
                index: 0,
                kind: FieldKind::Number,
                value: value.into(),
            };
            self.array = Some(vec![row("Columns", "2"), row("Rows", "1"), row("Column pitch", pitch), row("Row pitch", pitch)]);
        }
        cx.notify();
    }

    fn make_array(&mut self, cx: &mut Context<Self>) {
        self.commit_field(cx);
        let Some(rows) = &self.array else { return };
        let v: Vec<f64> = rows.iter().map(|f| f.value.parse().unwrap_or(0.)).collect();
        let (columns, lines) = (v[0].round(), v[1].round());
        let nodes = self.picked();
        if columns < 1. || lines < 1. || columns * lines < 2. || columns * lines * nodes.len() as f64 > 5000. {
            self.message = Some("An array needs 2 or more places, and at most 5000 items".into());
            return cx.notify();
        }
        let used = self.cell().map(|c| self.kind.rows(c).iter().filter_map(|(i, _)| number(node(c, *i)?)).collect::<Vec<_>>());
        let mut last = used.unwrap_or_default().into_iter().max_by_key(|n| natural(n)).unwrap_or_default();
        let mut out = Vec::new();
        for place in 1..(columns * lines) as usize {
            let (c, r) = ((place % columns as usize) as f64, (place / columns as usize) as f64);
            for (outer, n) in &nodes {
                let mut n = n.clone();
                transform(&mut n, &|[x, y]| [x + c * v[2], y + r * v[3] * self.kind.y()], 0.);
                if number(&n).is_some_and(|n| !n.is_empty()) {
                    last = following(&last);
                    set_number(&mut n, &last);
                }
                out.push((*outer, n));
            }
        }
        self.array = None;
        self.add(out, cx);
    }

    pub(crate) fn choose_footprint(dir: &Path, cx: &App) -> impl Future<Output = Result<Option<PathBuf>, String>> + use<> {
        let prompt = cx.prompt_for_new_path(dir, Some("Footprint.kicad_mod"));
        async move { prompt.await.map_err(|e| e.to_string())?.map_err(|e| e.to_string()) }
    }

    fn new_footprint(&mut self, cx: &mut Context<Self>) {
        let prompt = Self::choose_footprint(self.doc.path.parent().unwrap_or(Path::new(".")), cx);
        cx.spawn(async move |this, cx| {
            let choice = prompt.await;
            let _ = this.update(cx, |this, cx| {
                match choice.and_then(|path| path.map(LibDoc::create_footprint).transpose()) {
                    Ok(Some(doc)) => cx.emit(LibraryEvent::Created(doc.path)),
                    Ok(None) => return,
                    Err(e) => this.message = Some(e),
                }
                cx.notify();
            });
        }).detach();
    }

    /// Saves without anyone looking, as when all is saved or a tab is closed. A file that somebody else
    /// changed is left alone, however often this is asked.
    pub fn save_unasked(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let named = |e: String, path: &std::path::Path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if e.contains(&*name) { e } else { format!("{name} was not saved: {e}") }
        };
        self.enter_typed(cx).map_err(|e| named(e, &self.doc.path))?;
        if self.pad.is_some() {
            self.finish_pad(cx);
        }
        // The next Save asks again: nobody saw this refusal as an answer to theirs.
        self.conflict = None;
        let done = self.doc.save(&mut None).map_err(|e| named(e, &self.doc.path));
        self.attempt(cx, done.clone());
        if done.is_ok() {
            cx.emit(LibraryEvent::Saved(self.doc.path.clone()));
        }
        done
    }

    /// Enters what is being typed. A value that is refused stays as it was typed.
    fn enter_typed(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let typed = self.editing.clone().filter(Editing::changes_part);
        if typed.is_none() {
            self.commit_field(cx);
            return Ok(());
        }
        self.message = None;
        self.commit_field(cx);
        match self.message.clone() {
            Some(why) => {
                self.editing = typed;
                cx.notify();
                Err(why)
            }
            None => Ok(()),
        }
    }

    pub fn save(&mut self, cx: &mut Context<Self>) -> bool {
        if self.enter_typed(cx).is_err() {
            return false;
        }
        // As in KiCad, what is saved is the finished pad.
        if self.pad.is_some() {
            self.finish_pad(cx);
        }
        let r = self.doc.save(&mut self.conflict);
        let r = r.map_err(|e| if self.conflict.is_some() { format!("{e}. Save again to overwrite it.") } else { e });
        let ok = self.attempt(cx, r).is_some();
        if ok {
            self.message = Some(format!("Saved {}", self.doc.path.display()));
            cx.emit(LibraryEvent::Saved(self.doc.path.clone()));
        }
        ok
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        self.cancel();
        self.selected.clear();
        self.doc.undo();
        self.still_there(cx);
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        self.cancel();
        self.selected.clear();
        self.doc.redo();
        self.still_there(cx);
    }

    /// The selected pad comes apart into drawings, or the one that did takes them back.
    pub fn edit_pad(&mut self, cx: &mut Context<Self>) {
        if self.pad.is_some() {
            return self.finish_pad(cx);
        }
        let pad = self.selected.first().filter(|_| self.selected.len() == 1).copied();
        let made = self.edit(cx, |cell| pad_shapes::take_apart(cell, pad.ok_or("Select one pad first")? as usize));
        if let Some(apart) = made {
            self.selected.clear();
            self.set_tool(Tool::Select, cx);
            if let Some(pad) = self.pad_of(&apart.pad) {
                self.layer = pad_shapes::layer(pad);
            }
            self.pad = Some(apart);
            self.sync(cx);
        }
    }
    fn finish_pad(&mut self, cx: &mut Context<Self>) {
        let Some(apart) = self.pad.take() else { return };
        self.set_tool(Tool::Select, cx);
        let made = self.edit(cx, |cell| pad_shapes::put_together(cell, &apart));
        if let Some(count) = made {
            let at = self.cell().and_then(|c| c.items().iter().position(|n| n.key() == "pad" && pad_shapes::identity(n).as_ref() == Some(&apart.pad)));
            self.selected = at.map(|i| id(0, i)).into_iter().collect();
            self.message = Some(match count {
                0 => format!("Nothing on {} touches the pad, so it stays as it is", self.layer),
                1 => "The pad has taken in one drawing".into(),
                n => format!("The pad has taken in {n} drawings"),
            });
            self.sync(cx);
        }
    }
    fn pad_of(&self, name: &str) -> Option<&Sexpr> {
        self.cell()?.all("pad").find(|p| pad_shapes::identity(p).as_deref() == Some(name))
    }

    /// Undo can take away the symbol or the unit on screen.
    fn still_there(&mut self, cx: &mut Context<Self>) {
        // Or put the shapes back into the pad.
        if let Some(apart) = self.pad.take() {
            let still = |p: &&Sexpr| p.get("primitives").is_none_or(|p| p.items()[1..].iter().all(|g| matches!(g.key(), "gr_bbox" | "gr_vector")));
            self.pad = self.pad_of(&apart.pad).filter(still).is_some().then_some(apart);
        }
        let parts = self.doc.parts();
        if !parts.iter().any(|p| p.0 == self.current) {
            self.show(parts.last().map_or(0, |p| p.0), cx);
        } else {
            self.unit.number = self.unit.number.min(self.units());
            self.unit.style = self.unit.style.min(self.styles());
            self.refresh(cx);
        }
    }

    fn units(&self) -> u32 {
        self.cell().map_or(1, |c| symbol_editor::units(&self.doc, c))
    }

    fn show_unit(&mut self, unit: Unit, cx: &mut Context<Self>) {
        self.cancel();
        self.selected.clear();
        self.unit = unit;
        self.refresh(cx);
    }

    fn styles(&self) -> u32 {
        self.cell().filter(|_| self.doc.symbols).map_or(1, |c| {
            symbol_editor::style_count(self.doc.base(c).as_ref().unwrap_or(c))
        })
    }

    fn change_body(&mut self, cx: &mut Context<Self>) {
        let styles = self.styles();
        let style = if styles > 1 {
            self.unit.style % styles + 1
        } else {
            // KiCad 9 infers alternate bodies from the _2 children alone.
            let legacy = self.doc.cells.iter().find(|n| n.key() == "version")
                .and_then(|v| v.num(0)).is_some_and(|v| v < 20250827.);
            if self.edit(cx, |c| symbol_editor::add_alternate(c, legacy)).is_none() { return; }
            2
        };
        self.show_unit(Unit { number: self.unit.number, style }, cx);
    }

    fn add_unit(&mut self, cx: &mut Context<Self>) {
        let unit = Unit { number: self.units() + 1, style: 1 };
        let kind = &*self.kind;
        let r = self.doc.edit(kind, self.current, |cell| {
            if cell.get("extends").is_some() {
                return Err("A derived symbol has the units of the symbol it comes from".into());
            }
            kind.holder(cell, unit);
            Ok(())
        });
        if self.attempt(cx, r).is_some() {
            self.show_unit(unit, cx);
        }
    }

    fn remove_unit(&mut self, cx: &mut Context<Self>) {
        let last = self.units();
        let done = self.edit(cx, |cell| {
            if cell.get("extends").is_some() {
                return Err("A derived symbol has the units of the symbol it comes from".into());
            }
            cell.items_mut().retain(|c| c.key() != "symbol" || symbol_editor::unit_of(c).is_none_or(|u| u.number != last));
            Ok(())
        });
        if done.is_some() {
            self.show_unit(Unit { number: self.unit.number.min(self.units()), style: self.unit.style }, cx);
        }
    }

    fn add_field(&mut self, cx: &mut Context<Self>) {
        let symbols = self.doc.symbols;
        let made = self.edit(cx, |cell| {
            let taken: Vec<String> = cell.all("property").map(|p| p.arg(0)).collect();
            let name = (1..).map(|n| format!("Field{n}")).find(|n| !taken.contains(n)).expect("endless names");
            let mut p = list("property", [quote(&name), quote(""), list("at", [num(0.), num(0.), num(0.)])]);
            if !symbols {
                p.items_mut().push(list("layer", [quote("F.Fab")]));
            }
            p.items_mut().push(list("hide", [atom("yes")]));
            if !symbols {
                p.items_mut().push(list("uuid", [uuid()]));
            }
            p.items_mut().push(font(if symbols { 1.27 } else { 1. }));
            let at = cell.items().iter().rposition(|n| n.key() == "property").map_or(cell.items().len(), |i| i + 1);
            cell.items_mut().insert(at, p);
            Ok(id(0, at))
        });
        if let Some(id) = made {
            self.selected = [id].into();
            self.begin(Target::Items(self.selected.clone()), "Name");
            self.sync(cx);
        }
    }

    fn add_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Add 3D model".into()) };
        let answer = cx.prompt_for_paths(options);
        let current = self.current;
        cx.spawn_in(window, async move |this, cx| {
            let path = match answer.await {
                Ok(Ok(Some(paths))) => paths.first().map(|p| p.display().to_string()),
                Ok(Ok(None)) => return,
                // Without a file chooser the path is typed in.
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                if this.current != current {
                    return;
                }
                let xyz = |k: &str, v: f64| list(k, [list("xyz", [num(v), num(v), num(v)])]);
                let model = list("model", [quote(path.as_deref().unwrap_or("")), xyz("offset", 0.), xyz("scale", 1.), xyz("rotate", 0.)]);
                let made = this.edit(cx, |cell| {
                    cell.items_mut().push(model);
                    Ok(id(0, cell.items().len() - 1))
                });
                if let Some(id) = made {
                    this.selected = [id].into();
                    if path.is_none() {
                        this.begin(Target::Items(this.selected.clone()), "Path");
                    }
                    this.sync(cx);
                }
            });
        })
        .detach();
    }

    fn set_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.cancel();
        self.tool = tool;
        if tool == Tool::Number {
            // Carry on from the selected pin or pad.
            let from = self.selected.first().and_then(|id| number(node(self.cell()?, *id)?));
            self.next = from.map_or("1".into(), |n| following(&n));
        }
        if tool != Tool::Select {
            self.selected.clear();
        }
        self.sync(cx);
    }

    /// Finish the shape under way with the points placed so far.
    fn finish(&mut self, cx: &mut Context<Self>) {
        let y = self.kind.y();
        let points: Vec<XY> = self.points.drain(..).map(|p| [p[0], p[1] * y]).collect();
        let (tool, unit, layer) = (self.tool, self.unit, self.layer);
        let kind = &*self.kind;
        let r = self.doc.edit(kind, self.current, |cell| {
            if cell.get("extends").is_some() {
                return Err("A derived symbol has no drawing of its own. Edit the one it comes from.".into());
            }
            Ok(kind.create(cell, tool, &points, unit, layer))
        });
        if let Some(Some(id)) = self.attempt(cx, r) {
            self.selected = [id].into();
            self.sync(cx);
        }
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        if self.enter_typed(cx).is_err() && e.button == MouseButton::Left {
            return;
        }
        let raw = self.view.pointer(e.position);
        let at = self.aim(raw);
        if e.button != MouseButton::Left {
            self.drag = Some(Drag::Pan(e.position));
            return;
        }
        let under = hit(self.scene.items(), raw, 5. / self.view.px_per_mm());
        match self.tool {
            Tool::Select => {
                let add = e.modifiers.shift || e.modifiers.control;
                let grip = nearest_grip(&self.grips(), raw, self.reach()).filter(|_| !e.modifiers.modified());
                match under {
                    _ if grip.is_some() => self.drag = grip.map(|grip| Drag::Grip { grip, to: None }),
                    Some(id) => {
                        if add {
                            if !self.selected.remove(&id) {
                                self.selected.insert(id);
                            }
                        } else if !self.selected.contains(&id) {
                            self.selected = [id].into();
                        }
                        self.drag = Some(Drag::Move { from: at, to: at });
                    }
                    None => {
                        if !add {
                            self.selected.clear();
                        }
                        self.drag = Some(Drag::Marquee { from: raw, to: raw, add });
                    }
                }
            }
            Tool::Pin | Tool::Text => {
                self.points = vec![at];
                self.finish(cx);
            }
            Tool::Number => {
                let numbered = |id: &u64| self.cell().and_then(|c| number(node(c, *id)?)).is_some();
                if let Some(id) = under.filter(numbered) {
                    let next = self.next.clone();
                    let done = self.edit(cx, |cell| {
                        set_number(node_mut(cell, id).ok_or("The item is gone")?, &next);
                        Ok(())
                    });
                    if done.is_some() {
                        self.next = following(&next);
                        self.selected = [id].into();
                    }
                }
            }
            Tool::Origin => {
                let [x, y] = [at[0], at[1] * self.kind.y()];
                let done = self.edit(cx, |cell| {
                    let move_all = |n: &mut Sexpr| {
                        for c in n.items_mut().iter_mut().filter(|c| !c.items().is_empty() && !matches!(c.key(), "symbol" | "model")) {
                            transform(c, &|p| [p[0] - x, p[1] - y], 0.);
                        }
                    };
                    move_all(cell);
                    cell.items_mut().iter_mut().filter(|c| c.key() == "symbol").for_each(move_all);
                    // 3D models stay on their pads. Their Y runs up.
                    for m in cell.items_mut().iter_mut().filter(|c| c.key() == "model") {
                        if let Some(o) = m.get_mut("offset").and_then(|o| o.get_mut("xyz")).filter(|o| o.items().len() > 2) {
                            let (ox, oy) = (o.num(0).unwrap_or(0.), o.num(1).unwrap_or(0.));
                            o.items_mut().splice(1..3, [num(ox - x), num(oy + y)]);
                        }
                    }
                    Ok(())
                });
                if done.is_some() {
                    self.set_tool(Tool::Select, cx);
                }
            }
            Tool::Rect | Tool::Circle | Tool::Arc | Tool::Curve | Tool::Ellipse | Tool::EllipseArc | Tool::Dimension(_) => {
                let flat = matches!(self.tool, Tool::Ellipse | Tool::EllipseArc)
                    && matches!(self.points[..], [a] if (0..2).any(|i| (a[i] - at[i]).abs() < 1e-6));
                if self.points.last() != Some(&at) && !flat {
                    self.points.push(at);
                }
                if Some(self.points.len()) == self.tool.points() {
                    self.finish(cx);
                }
            }
            Tool::Line | Tool::Polygon => {
                let enough = if self.tool == Tool::Line { 2 } else { 3 };
                if e.click_count > 1 && self.points.len() >= enough {
                    self.finish(cx);
                } else if self.points.last() != Some(&at) {
                    self.points.push(at);
                }
            }
        }
        self.sync(cx);
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let raw = self.view.pointer(e.position);
        let at = self.aim(raw);
        match &mut self.drag {
            Some(Drag::Pan(last)) => {
                let d = e.position - *last;
                *last = e.position;
                self.view.pan([f32::from(d.x) as f64, f32::from(d.y) as f64]);
            }
            Some(Drag::Move { to, .. }) => *to = at,
            Some(Drag::Marquee { to, .. }) => *to = raw,
            Some(Drag::Grip { to, .. }) => *to = Some(at),
            None => {}
        }
        self.scene.overlay = self.overlay();
        cx.notify();
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Grip { grip, to: Some(to) }) => {
                let new = self.pulled(grip, to);
                self.edit(cx, |cell| {
                    let (id, new) = new?;
                    *node_mut(cell, id).ok_or("The item is gone")? = new;
                    Ok(())
                });
            }
            Some(Drag::Move { from, to }) if from != to => self.move_selected([to[0] - from[0], to[1] - from[1]], cx),
            Some(Drag::Marquee { from: [x, y], to: [r, b], add }) => {
                // As in KiCad: left to right takes what is inside, right to left what it touches.
                let found = within(self.scene.items(), [x.min(r), y.min(b), x.max(r), y.max(b)], r < x);
                if !add {
                    self.selected.clear();
                }
                self.selected.extend(found);
            }
            _ => {}
        }
        self.sync(cx);
    }

    fn scroll(&mut self, e: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = e.delta.pixel_delta(px(40.));
        self.view.zoom(e.position, (f32::from(d.y) as f64 * 0.005).exp());
        self.sync(cx);
    }

    /// Pointer position in the file's own axes, so it agrees with the X and Y fields.
    fn status(&self) -> String {
        let [x, y] = self.view.snap(self.view.cursor.unwrap_or_default());
        // Adding zero turns -0 into 0.
        let at = format!("X {:.3}   Y {:.3}   Grid {} mm (N)", x + 0., y * self.kind.y() + 0., self.view.grid_mm);
        let hint = self.tool.hint(self.points.len());
        let next = if self.tool == Tool::Number { format!(". Next: {}", self.next) } else { String::new() };
        if let Some(pad) = self.pad.as_ref().filter(|_| self.tool == Tool::Select) {
            let pad = &pad.pad;
            let number = self.pad_of(pad).map(|p| p.arg(0)).unwrap_or_default();
            return format!("{at}   Drawing pad {number}: shapes on {} that touch it become part of it. Ctrl+E when done", pad_shapes::layer(self.pad_of(pad).unwrap_or(&Sexpr::List(vec![]))));
        }
        if hint.is_empty() { at } else { format!("{at}   {hint}{next}") }
    }

    /// The fields of these items. For several, only what they all have.
    fn fields_of(&self, ids: &BTreeSet<u64>) -> Vec<Field> {
        let Some(cell) = self.cell() else { return vec![] };
        let mut each = ids.iter().map(|id| self.kind.fields(cell, Some(*id)));
        let Some(mut out) = each.next() else { return self.kind.fields(cell, None) };
        for other in each {
            out.retain_mut(|f| {
                let same = |o: &&Field| o.label == f.label && o.path == f.path && o.index == f.index && o.kind == f.kind;
                let Some(o) = other.iter().find(same) else { return false };
                if o.value != f.value {
                    f.value = MIXED.into();
                }
                // Giving many pins one number is never meant.
                f.label != "Number"
            });
        }
        out
    }

    fn set(&mut self, ids: &BTreeSet<u64>, f: &Field, value: &str, cx: &mut Context<Self>) {
        self.edit(cx, |cell| {
            for id in ids {
                set_field(node_mut(cell, *id).ok_or("The item is gone")?, f, value)?;
            }
            if !ids.is_empty() {
                return Ok(());
            }
            // `property:` picks the symbol's or footprint's own field by name.
            if f.path == ["property:"] {
                let named = |n: &&mut Sexpr| n.key() == "property" && n.arg(0) == f.label;
                let n = cell.items_mut().iter_mut().find(named).ok_or("The field is gone")?;
                n.items_mut()[2] = quote(value);
                return Ok(());
            }
            set_field(cell, f, value)
        });
    }

    fn fields_at(&self, target: &Target) -> Vec<Field> {
        match target {
            Target::Items(ids) => self.fields_of(ids),
            Target::Row(pins) => self.row_fields(pins),
            Target::Array(_) => self.array.clone().unwrap_or_default(),
            Target::Outset(_) => self.outset.clone().unwrap_or_default(),
            Target::Import(_) => self.import.as_ref().map(|i| i.rows().to_vec()).unwrap_or_default(),
            Target::Search => vec![Field { label: "Search".into(), path: vec![], index: 0, kind: FieldKind::Text, value: self.search.clone() }],
        }
    }

    fn begin(&mut self, target: Target, label: &str) {
        if let Some(field) = self.fields_at(&target).into_iter().find(|f| f.label == label) {
            let text: Vec<char> = if field.value == MIXED { vec![] } else { field.value.chars().collect() };
            self.editing = Some(Editing { target, field, caret: text.len(), all: !text.is_empty(), text });
        }
    }

    fn commit_field(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editing.take() else { return };
        let value: String = e.text.iter().collect();
        if e.field.value == value || (e.field.value == MIXED && value.is_empty()) {
            return;
        }
        match e.target {
            Target::Items(ids) => self.set(&ids, &e.field, &value, cx),
            Target::Row(pins) => self.set_row(pins, &e.field, &value, cx),
            Target::Array(i) => match (value.trim().parse::<f64>(), &mut self.array) {
                (Ok(v), Some(rows)) if v.is_finite() && v.abs() <= 1000. => rows[i].value = value.trim().into(),
                _ => self.message = Some(format!("{} must be a number up to 1000", e.field.label)),
            },
            Target::Outset(i) => self.set_outset(i, &value),
            Target::Import(i) => {
                if let Some(import) = &mut self.import {
                    import.set(i, &value);
                    self.scene.overlay = self.overlay();
                }
            }
            Target::Search => self.search = value,
        }
    }

    /// Clicking a value: flags change at once, choices open a menu, the rest is typed.
    fn activate(&mut self, target: Target, f: &Field, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        self.commit_field(cx);
        if let (Target::Import(row), FieldKind::Choice(options)) = (&target, &f.kind) {
            let (row, options) = (*row, *options);
            self.menu = Some(Menu {
                at,
                current: options.iter().position(|o| *o == f.value),
                options: options.iter().map(|o| ((*o).into(), None)).collect(),
                pick: Rc::new(move |this, i, cx| {
                    if let Some(import) = &mut this.import {
                        import.set(row, options[i]);
                        this.sync(cx);
                    }
                }),
            });
            return cx.notify();
        }
        if let Target::Outset(row) = target
            && self.pick_outset(row, f, at)
        {
            return cx.notify();
        }
        let ids = match &target {
            Target::Items(ids) => ids.clone(),
            Target::Row(pins) => pins.iter().copied().collect(),
            _ => {
                self.begin(target, &f.label);
                return cx.notify();
            }
        };
        let options: Vec<&'static str> = match &f.kind {
            FieldKind::Flag | FieldKind::Word(..) => {
                return self.set(&ids, f, if f.value == "yes" { "no" } else { "yes" }, cx);
            }
            FieldKind::Choice(o) => o.to_vec(),
            FieldKind::Named(o) => o.iter().map(|o| o.1).collect(),
            _ => {
                self.begin(target, &f.label);
                return cx.notify();
            }
        };
        let layers = f.path == ["layer"];
        let field = f.clone();
        self.menu = Some(Menu {
            at,
            current: options.iter().position(|o| *o == f.value),
            options: options.iter().map(|o| ((*o).into(), layers.then(|| layer_color(o)))).collect(),
            pick: Rc::new(move |this, i, cx| this.set(&ids, &field, options[i], cx)),
        });
        cx.notify();
    }

    fn typed(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let ctrl = k.modifiers.secondary();
        let Some(ed) = &mut self.editing else { return };
        let insert = |ed: &mut Editing, s: &str| {
            if ed.all {
                ed.text.clear();
                ed.caret = 0;
            }
            for c in s.chars().filter(|c| !c.is_control()) {
                ed.text.insert(ed.caret, c);
                ed.caret += 1;
            }
            ed.all = false;
        };
        match k.key.as_str() {
            "enter" | "tab" => {
                // Tab goes on to the next value that is typed.
                let (target, label) = (ed.target.clone(), ed.field.label.clone());
                let form = matches!(target, Target::Import(_));
                if k.key == "enter" && form {
                    return self.make_import(cx);
                }
                if form {
                    // The rows can be others once the file is read.
                    self.commit_field(cx);
                }
                let next = (k.key == "tab").then(|| {
                    let fields = self.fields_at(&target);
                    let from = fields.iter().position(|f| f.label == label).map_or(0, |i| i + 1);
                    let typed = |f: &&Field| matches!(f.kind, FieldKind::Text | FieldKind::Number | FieldKind::Optional | FieldKind::Color);
                    let i = from + fields[from.min(fields.len())..].iter().position(|f| typed(&f))?;
                    let target = match target {
                        Target::Array(_) => Target::Array(i),
                        Target::Import(_) => Target::Import(i),
                        Target::Outset(_) => Target::Outset(i),
                        _ => target.clone(),
                    };
                    Some((target, fields[i].label.clone()))
                });
                if k.key == "enter" && matches!(target, Target::Array(_)) {
                    return self.make_array(cx);
                }
                if k.key == "enter" && matches!(target, Target::Outset(_)) {
                    return self.make_outset(cx);
                }
                self.commit_field(cx);
                if let Some(Some((target, label))) = next {
                    self.begin(target, &label);
                }
            }
            "escape" => self.editing = None,
            "left" => {
                ed.caret = if ed.all { 0 } else { ed.caret.saturating_sub(1) };
                ed.all = false;
            }
            "right" => {
                ed.caret = if ed.all { ed.text.len() } else { (ed.caret + 1).min(ed.text.len()) };
                ed.all = false;
            }
            "home" => (ed.caret, ed.all) = (0, false),
            "end" => (ed.caret, ed.all) = (ed.text.len(), false),
            "backspace" | "delete" if ed.all => insert(ed, ""),
            "backspace" if ed.caret > 0 => {
                ed.caret -= 1;
                ed.text.remove(ed.caret);
            }
            "delete" if ed.caret < ed.text.len() => drop(ed.text.remove(ed.caret)),
            "a" if ctrl => ed.all = true,
            "v" if ctrl => {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    insert(ed, t.trim_end_matches('\n'));
                }
            }
            "c" if ctrl => cx.write_to_clipboard(ClipboardItem::new_string(ed.text.iter().collect())),
            _ if !ctrl => {
                if let Some(s) = k.key_char.as_deref() {
                    insert(ed, s);
                }
            }
            _ => {}
        }
        // The list narrows as you type.
        if let Some(Editing { target: Target::Search, text, .. }) = &self.editing {
            self.search = text.iter().collect();
        }
        cx.notify();
    }

    fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return false;
        }
        let Some(ed) = self.editing.as_mut() else {
            return false;
        };
        if ed.all {
            ed.text.clear();
            ed.caret = 0;
            ed.all = false;
        }
        let added: Vec<char> = clean.chars().collect();
        let n = added.len();
        ed.text.splice(ed.caret..ed.caret, added);
        ed.caret += n;
        if let Some(Editing { target: Target::Search, text, .. }) = &self.editing {
            self.search = text.iter().collect();
        }
        cx.notify();
        true
    }

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            // Tabs and panes change also while something is typed. It is still there afterwards.
            if e.keystroke.modifiers.secondary() && matches!(e.keystroke.key.as_str(), "w" | "tab") {
                return;
            }
            self.typed(e, cx);
            return cx.stop_propagation();
        }
        let k = &e.keystroke;
        let (ctrl, shift) = (k.modifiers.secondary(), k.modifiers.shift);
        if self.menu.is_none() && self.array.is_none() && self.outset.is_none() && self.import.is_none()
            && let Some(forwarder) = &self.key_forwarder
        {
            let stem = self.doc.path.file_stem().unwrap_or_default().to_string_lossy();
            let editor = if self.doc.symbols { "Symbol Editor" } else { "Footprint Editor" };
            let modified = self.dirty();
            let frame = crate::nng::events::Frame {
                kind: if self.doc.symbols { 3 } else { 4 },
                document: self.doc.path.display().to_string(),
                title: format!("{}{stem} — {editor}", if modified { "*" } else { "" }),
                modified,
                shown: true,
                ..Default::default()
            };
            if forwarder.forward(
                Some(&frame),
                &k.key,
                k.modifiers.control,
                k.modifiers.alt,
                k.modifiers.shift,
                k.modifiers.platform,
            ) {
                cx.stop_propagation();
                return;
            }
        }
        if k.modifiers.alt {
            return;
        }
        let g = self.view.grid_mm;
        match (ctrl, k.key.as_str()) {
            (true, "b") if shift && self.doc.symbols => self.change_body(cx),
            (true, "n") if !self.doc.symbols => self.new_footprint(cx),
            (true, "z") if shift => self.redo(cx),
            (true, "z") => self.undo(cx),
            (true, "y") => self.redo(cx),
            (true, "s") if !shift => {
                self.save(cx);
            }
            (true, "d") => self.duplicate_selected(cx),
            (true, "c") => self.copy(cx),
            (true, "x") => {
                self.copy(cx);
                self.delete_selected(cx);
            }
            (true, "v") => self.paste(cx),
            (true, "t") => self.open_array(cx),
            (true, "e") if !self.doc.symbols => self.edit_pad(cx),
            (true, "o") if shift && !self.doc.symbols => self.open_outset(cx),
            (true, "p") if shift && !self.doc.symbols => self.open_convert(cx),
            (true, "g") if shift && !self.doc.symbols => self.open_cleanup(cx),
            (true, "f") if shift => self.open_import(cx),
            (true, "a") => {
                self.selected = self.scene.items().iter().map(|i| i.id).filter(|i| *i != 0).collect();
                self.sync(cx);
            }
            (false, "escape") if self.menu.is_some() || self.array.is_some() || self.outset.is_some() || self.import.is_some() || !self.points.is_empty() || self.drag.is_some() => {
                self.cancel();
                self.sync(cx);
            }
            (false, "escape") => self.set_tool(Tool::Select, cx),
            (false, "enter" | "end") if self.array.is_some() => self.make_array(cx),
            (false, "enter") if self.outset.is_some() => self.make_outset(cx),
            (false, "enter") if self.import.is_some() => self.make_import(cx),
            (false, "enter" | "end") if self.tool.points().is_none() && self.points.len() >= if self.tool == Tool::Polygon { 3 } else { 2 } => self.finish(cx),
            (false, "backspace") if !self.points.is_empty() => {
                self.points.pop();
                self.sync(cx);
            }
            (false, "delete" | "backspace") => self.delete_selected(cx),
            (false, "r") => self.rotate_selected(if shift { -90. } else { 90. }, cx),
            (false, "x") => self.mirror_selected(false, cx),
            (false, "y") => self.mirror_selected(true, cx),
            (false, "home" | "f") => self.fit(cx),
            (false, "n") => {
                let steps = self.grids();
                let i = steps.iter().position(|s| *s == g).map_or(0, |i| (i + 1) % steps.len());
                self.view.grid_mm = steps[i];
                cx.notify();
            }
            (false, "left") => self.move_selected([-g, 0.], cx),
            (false, "right") => self.move_selected([g, 0.], cx),
            (false, "up") => self.move_selected([0., -g], cx),
            (false, "down") => self.move_selected([0., g], cx),
            (false, key) => match self.kind.tools().iter().find(|t| t.2.eq_ignore_ascii_case(key)) {
                Some(t) => self.set_tool(t.0, cx),
                None => return,
            },
            _ => return,
        }
        cx.stop_propagation();
    }

    fn fit(&mut self, cx: &mut Context<Self>) {
        self.view.fit(self.scene.bounds());
        self.sync(cx);
    }

    fn grids(&self) -> &'static [f64] {
        if self.doc.symbols { BODY_GRIDS } else { PAD_GRIDS }
    }

    /// Show the unit the selected pin is in.
    fn set_panel_unit(&mut self) {
        let Some(cell) = self.doc.cell(self.current) else { return };
        let outer = self.selected.first().map_or(0, |id| (id >> 32) as usize);
        if let Some(u) = cell.items().get(outer).filter(|_| outer > 0).and_then(symbol_editor::unit_of) {
            let pick = |new: u32, old: u32| if new == 0 { old } else { new };
            self.unit = Unit { number: pick(u.number, self.unit.number), style: pick(u.style, self.unit.style) };
        }
    }

    /// Select an item named in a list and bring it into view.
    fn go_to(&mut self, id: u64, cx: &mut Context<Self>) {
        self.selected = [id].into();
        self.set_panel_unit();
        self.refresh(cx);
        if let Some([x, y]) = self.cell().and_then(|c| anchor(node(c, id)?)) {
            let scale = self.view.camera().1;
            self.view.set_camera([x, y * self.kind.y()], scale);
        }
    }

    fn render_field(&self, row: usize, target: Target, f: Field, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let on = matches!(f.kind, FieldKind::Flag | FieldKind::Word(..)).then(|| f.value == "yes");
        let menu = matches!(f.kind, FieldKind::Choice(_) | FieldKind::Named(_));
        let own = f.path == ["property:"];
        let label = f.label.clone();
        div()
            .id(("field", row))
            .min_h(px(24.))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .hover(|s| s.bg(t.hover()))
            .child(div().w(px(126.)).flex_none().text_color(t.dim()).child(f.label.clone()))
            .child(match on {
                Some(_) if f.value == MIXED => icon(Icon::Minus).text_color(t.dim()).into_any_element(),
                Some(on) => div()
                    .size(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(if on { t.accent() } else { t.rule() })
                    .when(on, |d| d.bg(t.accent()).child(icon(Icon::Check).size(px(10.)).text_color(t.on_accent())))
                    .into_any_element(),
                None => self.render_value(&target, &f),
            })
            .when(menu, |d| d.child(icon(Icon::ChevronDown).size(px(12.)).text_color(t.faint())))
            .when(own, |d| {
                // A field's own position and visibility.
                d.child(
                    div()
                        .id(("own", row))
                        .p(px(3.))
                        .hover(|s| s.bg(t.active()))
                        .tooltip(tooltip("Position and visibility", "", t))
                        .child(icon(Icon::Properties).size(px(12.)).text_color(t.dim()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let place = |c: &Sexpr| c.items().iter().position(|n| n.key() == "property" && n.arg(0) == label);
                            if let Some(i) = this.cell().and_then(place) {
                                this.commit_field(cx);
                                this.selected = [id(0, i)].into();
                                this.sync(cx);
                            }
                            cx.stop_propagation();
                        })),
                )
            })
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                this.activate(target.clone(), &f, e.position(), window, cx);
            }))
            .into_any_element()
    }

    /// A value, or the box it is being typed in.
    fn render_value(&self, target: &Target, f: &Field) -> AnyElement {
        let t = &self.theme;
        let cell = div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap();
        match self.editing.as_ref().filter(|e| e.target == *target && e.field.label == f.label) {
            Some(e) => {
                let text = |c: &[char]| SharedString::from(c.iter().collect::<String>());
                let caret = || div().w(px(1.)).h(px(14.)).flex_none().relative().bg(t.accent()).child(crate::ui::caret::mark());
                cell.flex()
                    .items_center()
                    .px_1()
                    .bg(t.bg())
                    .border_1()
                    .border_color(t.accent())
                    .when(e.all, |d| d.child(div().bg(t.active()).child(text(&e.text))).child(caret()))
                    .when(!e.all, |d| d.child(text(&e.text[..e.caret])).child(caret()).child(text(&e.text[e.caret..])))
            }
            None if f.value.is_empty() => cell.text_color(t.faint()).child("-"),
            None if f.value == MIXED => cell.text_color(t.faint()).child(MIXED),
            None => cell.text_ellipsis().child(SharedString::from(f.value.clone())),
        }
        .into_any_element()
    }

    fn text_button(&self, id: &'static str, image: Icon, label: &'static str) -> Stateful<gpui::Div> {
        let t = &self.theme;
        div()
            .id(id)
            .h(px(26.))
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .hover(|s| s.bg(t.hover()))
            .child(icon(image).size(px(14.)).text_color(t.accent()))
            .child(label)
    }

    fn render_parts(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let all = self.doc.parts();
        let count = all.len();
        let wanted = self.search.to_lowercase();
        let parts: Vec<_> = all.into_iter().filter(|p| p.1.to_lowercase().contains(&wanted)).collect();
        let search = self.fields_at(&Target::Search).remove(0);
        let button = |id: &'static str, image, label| icon_button(id, image, label, "", false, t);
        let made = |this: &mut Self, r: Result<usize, String>, cx: &mut Context<Self>| {
            if let Some(i) = this.attempt(cx, r) {
                this.search.clear();
                this.show(i, cx);
            }
        };
        div()
            .w(px(210.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(t.panel())
            .border_r_1()
            .border_color(t.line())
            .child(
                div()
                    .id("search")
                    .h(px(30.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_text()
                    .border_b_1()
                    .border_color(t.line())
                    .child(icon(Icon::Search).size(px(14.)).text_color(t.dim()))
                    .child(if self.search.is_empty() && self.editing.as_ref().is_none_or(|e| e.target != Target::Search) {
                        div().text_color(t.faint()).child(if count == 1 { "Search 1 symbol".to_string() } else { format!("Search {count} symbols") }).into_any_element()
                    } else {
                        self.render_value(&Target::Search, &search)
                    })
                    .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                        this.activate(Target::Search, &search, e.position(), window, cx);
                    })),
            )
            .child(
                uniform_list(
                    "parts",
                    parts.len(),
                    cx.processor(move |this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                        let t = &this.theme;
                        range
                            .map(|i| {
                                let (cell, name) = parts[i].clone();
                                let on = cell == this.current;
                                let derived = this.doc.cell(cell).is_some_and(|c| c.get("extends").is_some());
                                div()
                                    .id(i)
                                    .h(px(24.))
                                    .w_full()
                                    .px_2()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .cursor_pointer()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .when(on, |d| d.bg(t.active()))
                                    .hover(|s| s.bg(t.hover()))
                                    .child(
                                        icon(if derived { Icon::Link } else { Icon::SymbolEditor })
                                            .size(px(14.))
                                            .text_color(if on { t.accent() } else { t.faint() }),
                                    )
                                    .child(name)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.commit_field(cx);
                                        this.show(cell, cx);
                                    }))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1(),
            )
            .child(
                div()
                    .flex()
                    .border_t_1()
                    .border_color(t.line())
                    .child(button("new", Icon::New, "New symbol").on_click(cx.listener(move |this, _, _, cx| {
                        let r = this.doc.add_symbol();
                        made(this, r, cx);
                    })))
                    .child(button("copy-symbol", Icon::Duplicate, "Duplicate symbol").on_click(cx.listener(move |this, _, _, cx| {
                        let r = this.doc.copy_symbol(this.current, false);
                        made(this, r, cx);
                    })))
                    .child(button("derive", Icon::Link, "New symbol derived from this one").on_click(cx.listener(
                        move |this, _, _, cx| {
                            let r = this.doc.copy_symbol(this.current, true);
                            made(this, r, cx);
                        },
                    )))
                    .child(div().flex_1())
                    .child(button("remove", Icon::Delete, "Delete symbol").on_click(cx.listener(|this, _, _, cx| {
                        let r = this.doc.remove_symbol(this.current);
                        if this.attempt(cx, r).is_some() {
                            this.still_there(cx);
                        }
                    }))),
            )
    }

    fn render_fields(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let title = match self.selected.len() {
            0 => self.cell().map(|c| c.arg(0)).unwrap_or_default(),
            1 => {
                let n = self.cell().and_then(|c| node(c, *self.selected.first()?));
                match n.map(Sexpr::key).unwrap_or("").trim_start_matches("fp_") {
                    "property" => format!("Field {}", n.map(|n| n.arg(0)).unwrap_or_default()),
                    "model" => "3D model".into(),
                    "poly" | "polyline" => "Polygon".into(),
                    "rect" => "Rectangle".into(),
                    kind => kind[..1.min(kind.len())].to_uppercase() + kind.get(1..).unwrap_or(""),
                }
            }
            n => format!("{n} items selected"),
        };
        let target = Target::Items(self.selected.clone());
        let fields = self.fields_of(&self.selected);
        let rows: Vec<_> = fields.into_iter().enumerate().map(|(i, f)| self.render_field(i, target.clone(), f, cx)).collect();
        let whole = self.selected.is_empty() && self.cell().is_some();
        let models: Vec<(u64, String)> = match self.cell() {
            Some(c) if whole && !self.doc.symbols => {
                let it = c.items().iter().enumerate().filter(|(_, n)| n.key() == "model");
                it.map(|(i, n)| (id(0, i), n.arg(0))).collect()
            }
            _ => vec![],
        };
        div()
            .id("fields")
            .w(px(280.))
            .h_full()
            .flex_none()
            .overflow_y_scroll()
            .bg(t.panel())
            .border_l_1()
            .border_color(t.line())
            .child(
                div()
                    .h(px(30.))
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .bg(t.raise())
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(title))
                    .when(!whole, |d| {
                        d.child(icon_button("deselect", Icon::Close, "Clear selection", "Esc", false, t).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.commit_field(cx);
                                this.selected.clear();
                                this.sync(cx);
                            },
                        )))
                    }),
            )
            .children(rows)
            .when(whole, |d| {
                d.child(
                    self.text_button("add-field", Icon::Plus, "Add field")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.focus.focus(window);
                            this.add_field(cx)
                        })),
                )
            })
            .when(whole && !self.doc.symbols, |d| {
                d.child(div().mt_1().px_2().py_1().border_t_1().border_color(t.line()).text_color(t.dim()).child("3D models"))
                    .children(models.into_iter().map(|(id, path)| {
                        let name = path.rsplit(['/', '\\']).next().unwrap_or("").to_string();
                        div()
                            .id(("model", id as usize))
                            .h(px(24.))
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .hover(|s| s.bg(t.hover()))
                            .tooltip(tooltip(path, "", t))
                            .child(icon(Icon::Model3d).size(px(14.)).text_color(t.accent()))
                            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.commit_field(cx);
                                this.selected = [id].into();
                                this.sync(cx);
                            }))
                    }))
                    .child(
                        self.text_button("add-model", Icon::Plus, "Add 3D model")
                            .on_click(cx.listener(|this, _, window, cx| this.add_model(window, cx))),
                    )
            })
    }

    fn render_checks(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let found = self.cell().map(|c| self.kind.check(c)).unwrap_or_default();
        let row = || div().min_h(px(24.)).px_2().flex().items_center().gap_2();
        let list = div().id("checks").size_full().overflow_y_scroll();
        if found.is_empty() {
            return list
                .child(row().child(icon(Icon::Success).text_color(t.ok())).child("No problems found"))
                .into_any_element();
        }
        list.children(found.into_iter().enumerate().map(|(i, p)| {
            let (image, color) = if p.error { (Icon::Error, t.danger()) } else { (Icon::Warning, t.warn()) };
            let row = row().id(("problem", i)).child(icon(image).text_color(color)).child(p.text);
            match p.id {
                Some(id) => row
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover()))
                    .on_click(cx.listener(move |this, _, _, cx| this.go_to(id, cx))),
                None => row,
            }
        }))
        .into_any_element()
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let gap = || div().w(px(1.)).h(px(18.)).mx_1().flex_none().bg(t.line());
        let some = !self.selected.is_empty();
        type Act = fn(&mut LibraryEditor, &mut Window, &mut Context<LibraryEditor>);
        let button = |id: &'static str, image, label: &'static str, key: &'static str, on: bool, act: Act| {
            icon_button(id, image, label, key, false, t).when(!on, |b| b.opacity(0.35)).when(on, |b| {
                b.on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window);
                    this.commit_field(cx);
                    act(this, window, cx);
                }))
            })
        };
        let toggle = |id: &'static str, panel: Panel, image, label| {
            icon_button(id, image, label, "", self.panel == Some(panel), t).on_click(cx.listener(move |this, _, _, cx| {
                this.panel = (this.panel != Some(panel)).then_some(panel);
                this.sync(cx);
            }))
        };
        let labelled = |id: &'static str, text: String, tip: &'static str, key: &'static str| {
            div()
                .id(id)
                .h(px(28.))
                .px_2()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .hover(|s| s.bg(t.hover()))
                .tooltip(tooltip(tip, key, t))
                .child(text)
                .child(icon(Icon::ChevronDown).size(px(12.)).text_color(t.dim()))
        };
        let (units, unit, symbols) = (self.units(), self.unit, self.doc.symbols);
        let styles = self.styles();
        let body_hint = match styles {
            1 => "Create alternate body",
            2 if unit.style == 1 => "Show alternate body",
            2 => "Show standard body",
            _ => "Next body style",
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .px_1()
            .py(px(2.))
            .bg(t.panel())
            .border_b_1()
            .border_color(t.line())
            .when(!symbols, |d| d.child(button("new-footprint", Icon::New, "New footprint", "Ctrl+N", true, |e, _, cx| e.new_footprint(cx))))
            .child(button("save", Icon::Save, "Save", "Ctrl+S", self.dirty(), |e, _, cx| { e.save(cx); }))
            .child(button("undo", Icon::Undo, "Undo", "Ctrl+Z", !self.doc.undo.is_empty(), |e, _, cx| e.undo(cx)))
            .child(button("redo", Icon::Redo, "Redo", "Ctrl+Y", !self.doc.redo.is_empty(), |e, _, cx| e.redo(cx)))
            .child(gap())
            .child(button("ccw", Icon::RotateCcw, "Rotate left", "R", some, |e, _, cx| e.rotate_selected(90., cx)))
            .child(button("cw", Icon::RotateCw, "Rotate right", "Shift+R", some, |e, _, cx| e.rotate_selected(-90., cx)))
            .child(button("mirror", Icon::Flip, "Mirror left to right", "X", some, |e, _, cx| e.mirror_selected(false, cx)))
            .child(button("mirror-v", Icon::MirrorVertical, "Mirror top to bottom", "Y", some, |e, _, cx| e.mirror_selected(true, cx)))
            .child(button("duplicate", Icon::Duplicate, "Duplicate", "Ctrl+D", some, |e, _, cx| e.duplicate_selected(cx)))
            .child(button("array", Icon::Array, "Repeat in a grid", "Ctrl+T", some, |e, _, cx| e.open_array(cx)))
            .child(button("delete", Icon::Delete, "Delete", "Del", some, |e, _, cx| e.delete_selected(cx)))
            .child(button("import", Icon::Import, "Import graphics (DXF or SVG)", "Ctrl+Shift+F", true, |e, _, cx| e.open_import(cx)))
            .when(!symbols, |d| d.child(button("outset", Icon::Courtyard, "Outset: draw around the selection", "Ctrl+Shift+O", some, |e, _, cx| e.open_outset(cx))))
            .when(!symbols, |d| d.child(button("create", Icon::Zone, "Create polygons, rule areas or lines from the selection", "Ctrl+Shift+P", some, |e, _, cx| e.open_convert(cx))))
            .when(!symbols, |d| d.child(button("cleanup", Icon::Merge, "Clean up the drawings", "Ctrl+Shift+G", true, |e, _, cx| e.open_cleanup(cx))))
            .when(!symbols, |d| {
                let one = self.selected.len() == 1 && self.selected.first().and_then(|i| node(self.cell()?, *i)).is_some_and(|n| n.key() == "pad");
                let on = self.pad.is_some();
                let tip = if on { "Finish the pad: take in what touches it" } else { "Draw the pad's own shape" };
                d.child(icon_button("pad-shape", Icon::Polygon, tip, "Ctrl+E", on, t).when(!on && !one, |b| b.opacity(0.35)).when(on || one, |b| {
                    b.on_click(cx.listener(|this, _, window, cx| {
                        this.focus.focus(window);
                        this.commit_field(cx);
                        this.edit_pad(cx);
                    }))
                }))
            })
            .child(gap())
            .child(button("fit", Icon::ZoomFit, "Zoom to fit", "Home", true, |e, _, cx| e.fit(cx)))
            .child(
                labelled("grid", format!("{} mm", self.view.grid_mm), "Grid", "N").on_click(cx.listener(
                    |this, e: &gpui::ClickEvent, _, cx| {
                        let steps = this.grids();
                        this.menu = Some(Menu {
                            at: e.position(),
                            options: steps.iter().map(|s| (format!("{s} mm").into(), None)).collect(),
                            current: steps.iter().position(|s| *s == this.view.grid_mm),
                            pick: Rc::new(|this, i, _| this.view.grid_mm = this.grids()[i]),
                        });
                        cx.notify();
                    },
                )),
            )
            .when(!symbols, |d| {
                d.child(
                    labelled("layer", self.layer.into(), "Layer for new drawings", "")
                        .child(div().size(px(10.)).bg(layer_color(self.layer)))
                        .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                            let layers = footprint_editor::LAYERS;
                            this.menu = Some(Menu {
                                at: e.position(),
                                options: layers.iter().map(|l| ((*l).into(), Some(layer_color(l)))).collect(),
                                current: layers.iter().position(|l| *l == this.layer),
                                pick: Rc::new(|this, i, _| this.layer = footprint_editor::LAYERS[i]),
                            });
                            cx.notify();
                        })),
                )
            })
            .when_some(if let Tool::Dimension(kind) = self.tool { Some(kind) } else { None }, |d, kind| {
                let at = dimensions::Kind::ALL.iter().position(|k| *k == kind);
                d.child(labelled("dimension", KINDS[at.unwrap_or(0)].into(), "What the dimension measures", "").on_click(cx.listener(
                    move |this, e: &gpui::ClickEvent, _, cx| {
                        this.menu = Some(Menu {
                            at: e.position(),
                            options: KINDS.iter().map(|k| ((*k).into(), None)).collect(),
                            current: at,
                            pick: Rc::new(|this, i, cx| this.set_tool(Tool::Dimension(dimensions::Kind::ALL[i]), cx)),
                        });
                        cx.notify();
                    },
                )))
            })
            .when(symbols, |d| {
                d.child(gap())
                    .child(labelled("unit", format!("Unit {} of {units}", unit.number), "Unit shown", "").on_click(cx.listener(
                        move |this, e: &gpui::ClickEvent, _, cx| {
                            this.menu = Some(Menu {
                                at: e.position(),
                                options: (1..=units).map(|u| (format!("Unit {u}").into(), None)).collect(),
                                current: Some(unit.number as usize - 1),
                                pick: Rc::new(|this, i, cx| {
                                    this.show_unit(Unit { number: i as u32 + 1, style: this.unit.style }, cx)
                                }),
                            });
                            cx.notify();
                        },
                    )))
                    .child(button("add-unit", Icon::Plus, "Add a unit", "", true, |e, _, cx| e.add_unit(cx)))
                    .child(button("remove-unit", Icon::Minus, "Remove the last unit", "", units > 1, |e, _, cx| e.remove_unit(cx)))
                    .when(self.cell().is_some_and(|c| c.key() == "symbol"), |d| {
                        d.child(icon_button("style", Icon::Contrast, body_hint, "Ctrl+Shift+B", unit.style > 1, t)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.focus.focus(window);
                                this.commit_field(cx);
                                this.change_body(cx);
                            })))
                            .when(styles > 1, |d| d.child(div().px_1().text_color(t.dim())
                                .child(format!("Body {} of {styles}", unit.style))))
                    })
            })
            .child(gap())
            .child(toggle("table", Panel::Table, Icon::Table, if symbols { "Pin table" } else { "Pad table" }))
            .child(toggle("check", Panel::Checks, Icon::Success, if symbols { "Check symbol" } else { "Check footprint" }))
            .child(div().flex_1())
            .child(div().px_2().text_color(t.dim()).child(self.title()))
    }

    fn render_menu(&self, m: &Menu, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let rows = m.options.iter().enumerate().map(|(i, (label, swatch))| {
            let pick = m.pick.clone();
            div()
                .id(("option", i))
                .h(px(24.))
                .px_2()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .hover(|s| s.bg(t.hover()))
                .child(div().w(px(12.)).when(m.current == Some(i), |d| d.child(icon(Icon::Check).size(px(12.)).text_color(t.accent()))))
                .when_some(*swatch, |d, c| d.child(div().size(px(10.)).bg(c)))
                .child(label.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    pick(this, i, cx);
                    cx.notify();
                }))
        });
        let list = div()
            .id("menu")
            .occlude()
            .min_w(px(140.))
            .max_h(px(360.))
            .overflow_y_scroll()
            .py_1()
            .bg(t.raise())
            .border_1()
            .border_color(t.rule())
            .text_color(t.text())
            .text_size(px(12.))
            .children(rows)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }));
        deferred(anchored().position(m.at + gpui::point(px(0.), px(14.))).snap_to_window().child(list)).with_priority(1)
    }

    /// A few rows over the canvas, with what draws them.
    fn render_ask(&self, title: &'static str, verb: &'static str, fields: Vec<AnyElement>, make: fn(&mut Self, &mut Context<Self>), cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        div()
            .absolute()
            .top_2()
            .left_2()
            .w(px(260.))
            .occlude()
            .bg(t.raise())
            .border_1()
            .border_color(t.rule())
            .child(div().px_2().py_1().text_color(t.dim()).child(title))
            .children(fields)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .p_1()
                    .child(self.text_button("ask-cancel", Icon::Close, "Cancel").on_click(cx.listener(|this, _, _, cx| {
                        this.cancel();
                        cx.notify();
                    })))
                    .child(self.text_button("ask-make", Icon::Check, verb).on_click(cx.listener(move |this, _, _, cx| make(this, cx)))),
            )
    }
    fn render_array(&self, rows: &[Field], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let fields = rows.iter().enumerate().map(|(i, f)| self.render_field(1000 + i, Target::Array(i), f.clone(), cx)).collect();
        self.render_ask("Repeat in a grid", "Create", fields, Self::make_array, cx)
    }
}

impl gpui::EntityInputHandler for LibraryEditor {
    fn text_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        _: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<gpui::UTF16Selection> {
        self.editing
            .as_ref()
            .map(|_| gpui::UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        (self.editing.is_some() && self.ime_marked_utf16 > 0).then_some(0..self.ime_marked_utf16)
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.ime_marked_utf16 > 0 {
            self.ime_marked_utf16 = 0;
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_marked_utf16 = 0;
        self.insert_text(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        new_text: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_marked_utf16 = if self.editing.is_some() {
            new_text.encode_utf16().count()
        } else {
            0
        };
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        element_bounds: gpui::Bounds<gpui::Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<gpui::Bounds<gpui::Pixels>> {
        Some(crate::ui::caret::within(window, element_bounds))
    }

    fn character_index_for_point(
        &mut self,
        _: gpui::Point<gpui::Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for LibraryEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let parts = self.doc.symbols.then(|| self.render_parts(cx).into_any_element());
        let fields = self.render_fields(cx).into_any_element();
        let bar = self.render_bar(cx).into_any_element();
        let panel = self.panel.map(|p| match p {
            Panel::Table => {
                self.lay_table();
                self.render_table(cx)
            }
            Panel::Checks => self.render_checks(cx),
        });
        let menu = self.menu.as_ref().map(|m| self.render_menu(m, cx).into_any_element());
        let array = self.array.as_ref().map(|a| self.render_array(a, cx).into_any_element());
        let outset = self.outset.as_ref().map(|a| self.render_outset(a, cx).into_any_element());
        let import = self.import.as_ref().map(|i| self.render_import(i, cx).into_any_element());
        let t = &self.theme;
        let mut rail = div()
            .id("tools")
            .w(px(36.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.))
            .py_1()
            .overflow_y_scroll()
            .bg(t.panel())
            .border_r_1()
            .border_color(t.line());
        for (i, (tool, label, key)) in self.kind.tools().iter().enumerate() {
            let on = *tool == self.tool || matches!((tool, self.tool), (Tool::Dimension(_), Tool::Dimension(_)));
            rail = rail.child(icon_button(("tool", i), tool.icon(self.doc.symbols), *label, *key, on, t).on_click(
                cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window);
                    this.commit_field(cx);
                    this.set_tool(*tool, cx);
                }),
            ));
        }
        let middle = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(t.canvas_bg())
            .cursor(if self.tool == Tool::Select { CursorStyle::Arrow } else { CursorStyle::Crosshair })
            .child(canvas::render_themed(&self.view, &self.scene, t))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll_wheel(cx.listener(Self::scroll))
            .children(array)
            .children(outset)
            .children(import)
            .when_some(self.message.clone(), |d, m| {
                d.child(
                    div()
                        .absolute()
                        .left_2()
                        .right_2()
                        .bottom_2()
                        .px_2()
                        .py_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .bg(t.raise())
                        .border_1()
                        .border_color(t.line())
                        .child(icon(Icon::Info).text_color(t.info()))
                        .child(m),
                )
            });
        let centre = div().flex_1().min_w_0().h_full().flex().flex_col().child(middle).when_some(panel, |d, p| {
            d.child(div().h(px(220.)).flex_none().overflow_hidden().bg(t.panel()).border_t_1().border_color(t.line()).child(p))
        });
        let ime_focus = self.focus.clone();
        let ime_entity = cx.entity();
        let ime_hook = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                crate::ui::caret::begin(window, bounds);
                window.handle_input(
                    &ime_focus,
                    gpui::ElementInputHandler::new(bounds, ime_entity.clone()),
                    cx,
                );
            },
        )
        .absolute()
        .size_full();
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(t.bg())
            .text_color(t.text())
            .text_size(px(12.))
            .track_focus(&self.focus)
            .child(ime_hook)
            .on_key_down(cx.listener(Self::key))
            .when(self.chrome.top_toolbar, |d| d.child(bar))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .children(parts)
                    .when(self.chrome.side_toolbars, |d| d.child(rail))
                    .child(centre)
                    .child(fields),
            )
            .when(self.chrome.status_bar, |d| {
                d.child(div().px_2().py_1().bg(t.panel()).border_t_1().border_color(t.line()).text_color(t.dim()).child(self.status()))
            })
            .children(menu)
    }
}

/// Of the items with one, as footprints have.
fn uuids(cell: &Sexpr, ids: &BTreeSet<u64>) -> Vec<String> {
    ids.iter().filter_map(|id| Some(node(cell, *id)?.get("uuid")?.arg(0))).collect()
}
fn with_uuids(cell: &Sexpr, uuids: &[String]) -> BTreeSet<u64> {
    let ids = 0..cell.items().len() as u64;
    ids.filter(|id| node(cell, *id).and_then(|n| n.get("uuid")).is_some_and(|u| uuids.contains(&u.arg(0)))).collect()
}

fn resolve_reloaded_part(doc: &LibDoc, prev: Option<(String, Unit)>) -> (usize, Unit, bool) {
    if let Some((name, mut unit)) = prev
        && let Some((cell, _)) = doc.parts().into_iter().find(|(_, n)| *n == name)
    {
        let max_units = doc.cell(cell).filter(|_| doc.symbols).map_or(1, |c| symbol_editor::units(doc, c));
        let max_styles = doc.cell(cell).filter(|_| doc.symbols).map_or(1, |c| {
            symbol_editor::style_count(doc.base(c).as_ref().unwrap_or(c))
        });
        unit.number = unit.number.clamp(1, max_units.max(1));
        unit.style = unit.style.clamp(1, max_styles.max(1));
        return (cell, unit, true);
    }
    let first = doc.parts().first().map_or(0, |p| p.0);
    (first, Unit { number: 1, style: 1 }, false)
}

#[cfg(test)]
mod peer_sync_tests {
    use super::*;

    #[test]
    fn peer_reload_preserves_selected_part_and_detects_peer_save_conflict() {
        let tmp = tempfile::Builder::new().prefix("kb-lib-sync-").tempdir().unwrap();
        let sym_path = tmp.path().join("PeerSync.kicad_sym");
        let initial = r#"(kicad_symbol_lib (version 20241209) (generator "kicad_symbol_editor")
  (symbol "R" (in_bom yes) (on_board yes)
    (property "Reference" "R" (at 0 0 0) (effects (font (size 1.27 1.27))))
    (property "Value" "R" (at 0 -2 0) (effects (font (size 1.27 1.27))))
    (symbol "R_1_1" (rectangle (start -1 -2) (end 1 2) (stroke (width 0.254) (type default)) (fill (type none))))
  )
  (symbol "D" (in_bom yes) (on_board yes)
    (property "Reference" "D" (at 0 0 0) (effects (font (size 1.27 1.27))))
    (property "Value" "D" (at 0 -2 0) (effects (font (size 1.27 1.27))))
    (symbol "D_1_1" (rectangle (start -1 -1) (end 1 1) (stroke (width 0.254) (type default)) (fill (type none))))
  )
)
"#;
        std::fs::write(&sym_path, initial).unwrap();

        let mut pane_a = LibDoc::open(&sym_path).unwrap();
        let mut pane_b = LibDoc::open(&sym_path).unwrap();
        assert!(!pane_b.written_elsewhere());

        // Pane A edits R's Value and saves.
        let r_idx = pane_a.parts().into_iter().find(|(_, n)| n == "R").unwrap().0;
        pane_a.edit(&SymbolKind, r_idx, |cell| {
            if let Some(val) = cell.items_mut().iter_mut().find(|n| n.key() == "property" && n.arg(0) == "Value") {
                val.items_mut()[2] = quote("R_UPDATED");
            }
            Ok(())
        }).unwrap();
        let mut conflict_a = None;
        pane_a.save(&mut conflict_a).unwrap();

        // Pane B immediately sees the peer save on disk.
        assert!(pane_b.written_elsewhere());

        // Clean reload preserves Pane B's selected part ("D") and clamps unit/style to what exists
        // on disk (D has only unit 1, style 1, so unit 2 / style 2 clamps to 1 / 1).
        let fresh = LibDoc::open(&sym_path).unwrap();
        let (cell, unit, kept) = resolve_reloaded_part(&fresh, Some(("D".into(), Unit { number: 2, style: 2 })));
        assert!(kept);
        assert_eq!(fresh.cell(cell).unwrap().arg(0), "D");
        assert_eq!(unit, Unit { number: 1, style: 1 });
        let r_after = fresh.parts().into_iter().find(|(_, n)| n == "R").unwrap().0;
        let r_val = fresh.cell(r_after).unwrap().items().iter().find(|n| n.key() == "property" && n.arg(0) == "Value").unwrap().arg(1);
        assert_eq!(r_val, "R_UPDATED");

        // When a multi-unit symbol still has unit 2 after reload, unit 2 is preserved.
        let multi_path = tmp.path().join("MultiUnit.kicad_sym");
        std::fs::write(
            &multi_path,
            r#"(kicad_symbol_lib (version 20241209) (generator "kicad_symbol_editor")
  (symbol "U" (in_bom yes) (on_board yes)
    (property "Reference" "U" (at 0 0 0) (effects (font (size 1.27 1.27))))
    (property "Value" "U" (at 0 -2 0) (effects (font (size 1.27 1.27))))
    (symbol "U_1_1" (rectangle (start -1 -1) (end 1 1) (stroke (width 0.254) (type default)) (fill (type none))))
    (symbol "U_2_1" (rectangle (start -1 -1) (end 1 1) (stroke (width 0.254) (type default)) (fill (type none))))
  )
)
"#,
        )
        .unwrap();
        let multi_doc = LibDoc::open(&multi_path).unwrap();
        let (_, u2, kept_u2) = resolve_reloaded_part(&multi_doc, Some(("U".into(), Unit { number: 2, style: 1 })));
        assert!(kept_u2);
        assert_eq!(u2, Unit { number: 2, style: 1 });

        // If the previously selected part was deleted in Pane A, reload falls back to first part + unit 1.
        let (fallback_cell, fallback_unit, kept_missing) = resolve_reloaded_part(&fresh, Some(("Deleted".into(), Unit { number: 3, style: 2 })));
        assert!(!kept_missing);
        assert_eq!(fresh.cell(fallback_cell).unwrap().arg(0), "R");
        assert_eq!(fallback_unit, Unit { number: 1, style: 1 });

        // If Pane B was dirty (not reloaded), saving Pane B refuses to silently clobber Pane A's save.
        let d_idx = pane_b.parts().into_iter().find(|(_, n)| n == "D").unwrap().0;
        pane_b.edit(&SymbolKind, d_idx, |cell| {
            if let Some(val) = cell.items_mut().iter_mut().find(|n| n.key() == "property" && n.arg(0) == "Value") {
                val.items_mut()[2] = quote("D_LOCAL");
            }
            Ok(())
        }).unwrap();
        let mut conflict_b = None;
        assert!(pane_b.save(&mut conflict_b).is_err());
        assert!(conflict_b.is_some());
    }

    #[test]
    fn the_same_text_for_another_value_is_another_draft() {
        let field = |label: &str, index| Field { label: label.into(), path: vec!["name"], index, kind: FieldKind::Text, value: "A".into() };
        let typed = |target: Target, field: Field, text: &str| {
            Editing { target, field, text: text.chars().collect(), caret: 0, all: false }
        };
        let one = typed(Target::Row(vec![1]), field("Name", 0), "NEW");
        let again = Editing { caret: 3, all: true, ..one.clone() };
        assert!(one.draft() == again.draft());
        for other in [
            typed(Target::Row(vec![2]), field("Name", 0), "NEW"),
            typed(Target::Items([1].into()), field("Name", 0), "NEW"),
            typed(Target::Row(vec![1]), field("Number", 0), "NEW"),
            typed(Target::Row(vec![1]), field("Name", 1), "NEW"),
            typed(Target::Row(vec![1]), field("Name", 0), "NEWER"),
        ] {
            assert!(one.draft() != other.draft());
        }
    }

    #[test]
    fn a_drag_is_the_same_until_another_begins() {
        let grip = |grip, to| Drag::Grip { grip, to }.begun();
        assert!(grip(Grip::Corner(0, 1), None) == grip(Grip::Corner(0, 1), Some([3., 4.])));
        assert!(grip(Grip::Corner(0, 1), None) != grip(Grip::Corner(0, 2), None));
        assert!(grip(Grip::Corner(0, 1), None) != grip(Grip::Side(0, 1), None));
        let shift = |from, to| Drag::Move { from, to }.begun();
        assert!(shift([1., 1.], [1., 1.]) == shift([1., 1.], [5., 1.]));
        assert!(shift([1., 1.], [5., 1.]) != shift([2., 1.], [5., 1.]));
        assert!(Drag::Marquee { from: [0., 0.], to: [1., 1.], add: false }.begun().is_none());
    }

    #[test]
    fn an_edit_after_a_reload_is_not_the_one_before() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.kicad_sym");
        std::fs::write(&path, r#"(kicad_symbol_lib (version 20250114) (symbol "D" (property "Value" "D")))"#).unwrap();
        let change = |doc: &mut LibDoc, to: &str| {
            let at = doc.parts()[0].0;
            doc.edit(&SymbolKind, at, |cell| {
                cell.items_mut().iter_mut().find(|n| n.key() == "property").unwrap().items_mut()[2] = quote(to);
                Ok(())
            }).unwrap();
        };
        let mut doc = LibDoc::open(&path).unwrap();
        change(&mut doc, "lost");
        let agreed = doc.mark();
        // Undone and done again is the same work.
        assert!(doc.undo() && doc.mark() != agreed && doc.redo());
        assert_eq!(doc.mark(), agreed);
        // Read again meanwhile, and changed as many times.
        let state = doc.state();
        doc = LibDoc::reread(&path, None).unwrap().unwrap();
        change(&mut doc, "kept");
        assert_eq!(doc.state(), state);
        assert_ne!(doc.mark(), agreed);
    }

    #[test]
    fn keeping_yours_leaves_a_library_unsaved_until_it_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.kicad_mod");
        let text = |pads: &str| format!("(footprint \"a\" (layer \"F.Cu\") {pads})");
        let write = |pads: &str| std::fs::write(&path, text(pads)).unwrap();
        write("");
        let mut doc = LibDoc::open(&path).unwrap();
        assert!(doc.outside().is_none());
        // Nothing changed here, only a draft perhaps, and somebody else writes the file.
        write("(descr \"b\")");
        let seen = doc.outside().unwrap();
        write("(descr \"longer\")");
        assert!(!doc.keep_over(seen) && !doc.dirty());
        let seen = doc.outside().unwrap();
        assert!(doc.keep_over(seen) && doc.outside().is_none() && doc.dirty());
        // The next change on disk needs its own answer.
        write("");
        let mut warned = None;
        assert!(doc.save(&mut warned).is_err() && warned.is_some());
        write("(descr \"third\")");
        assert!(doc.save(&mut warned).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text("(descr \"third\")"));
        let seen = doc.outside().unwrap();
        assert!(doc.keep_over(seen));
        doc.save(&mut None).unwrap();
        assert!(!doc.dirty() && doc.outside().is_none());
        assert!(!std::fs::read_to_string(&path).unwrap().contains("third"));
        // Written again as it was.
        let same = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, same).unwrap();
        assert!(LibDoc::reread(&path, Some(doc.held())).unwrap().is_none());
        assert!(LibDoc::reread(&path, None).unwrap().is_some());
    }

    #[test]
    fn a_pad_is_found_again_by_its_uuid() {
        let pad = |n: u8| format!("(pad \"{n}\" smd rect (at {n} 0) (size 1 1) (layers \"F.Cu\") (uuid \"u{n}\"))");
        let cell = |pads: &[u8]| sexpr::parse(&format!("(footprint \"a\" (layer \"F.Cu\") {})", pads.iter().map(|n| pad(*n)).collect::<String>())).unwrap();
        let (old, new) = (cell(&[1, 2, 3]), cell(&[4, 3, 1]));
        let id = |c: &Sexpr, n: &str| c.items().iter().position(|i| i.key() == "pad" && i.arg(0) == n).unwrap() as u64;
        let chosen = uuids(&old, &[id(&old, "2"), id(&old, "3")].into());
        assert_eq!(with_uuids(&new, &chosen), [id(&new, "3")].into());
    }
}
