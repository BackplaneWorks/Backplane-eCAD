//! How Board Setup looks.
use std::cell::Cell as Shared;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, Font, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, ScrollStrategy, ShapedLine, SharedString,
    Stateful, TextRun, ScrollHandle, UniformListScrollHandle, Window, anchored, canvas, deferred, div, point, font, prelude::*, px, relative, uniform_list,
};

use super::line_calc::Wanted;
use super::rule_pages::{Family, PAGES, What, heads};
use super::{Action, BoardSetup, Cell, Choice, Kind, LIMIT, Tab, Table, TextBox, color_of, defaults, kind_of};
use crate::engine::LengthUnit;
use crate::theme::Theme;
use crate::ui::{Icon, icon, tooltip};

#[path = "sheets_view.rs"]
pub(super) mod sheets_view;

pub type SetupCallback = Rc<dyn Fn(Action, &mut Window, &mut App)>;

const LINE: f32 = 18.;
const LETTER: f32 = 12.;

/// Where the rules are scrolled to, and where they were last drawn.
#[derive(Default)]
pub struct Sight {
    list: UniformListScrollHandle,
    /// The list of pages, and the page last scrolled to.
    side: ScrollHandle,
    side_at: Shared<Option<Tab>>,
    /// The caret moved, so the text has to move under it.
    moved: Rc<Shared<bool>>,
    /// The left edge and the width of the text, in the window.
    frame: Rc<Shared<(f32, f32)>>,
    sideways: Rc<Shared<f32>>,
}
impl Sight {
    pub fn follow(&self, rules: &TextBox) {
        self.list.scroll_to_item(rules.line_of(rules.caret).0, ScrollStrategy::Center);
        self.moved.set(true);
    }
}

fn code_font() -> Font {
    font(if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(target_os = "windows") {
        "Consolas"
    } else {
        "DejaVu Sans Mono"
    })
}
/// Tabs are drawn as four spaces.
fn seen(line: &str) -> String {
    line.replace('\t', "    ")
}
/// Byte `at` of the line, in what is drawn.
fn to_seen(line: &str, at: usize) -> usize {
    at + 3 * line[..at].matches('\t').count()
}
fn from_seen(line: &str, at: usize) -> usize {
    line.char_indices().map(|c| c.0).chain([line.len()]).min_by_key(|i| to_seen(line, *i).abs_diff(at)).unwrap_or(0)
}
fn shape(line: &str, theme: &Theme, letter: f32, window: &Window) -> ShapedLine {
    let text = seen(line);
    let color = if line.trim_start().starts_with('#') { theme.dim() } else { theme.text() };
    let run = TextRun { len: text.len(), font: code_font(), color: color.into(), background_color: None, underline: None, strikethrough: None };
    window.text_system().shape_line(text.into(), px(letter), &[run], None)
}

/// Pages of KiCad's Board Setup that are commands of this editor.
pub(super) const ELSEWHERE: [(&str, &str); 5] = [
    ("tools.text_variables", "Text variables"),
    ("file.embed_add", "Embed a file"),
    ("file.embed_extract", "Extract an embedded file"),
    ("tool.drill_chart", "Drill chart"),
    ("board_structure.drawFlexRegion", "Flex regions"),
];

/// A drawing helper that knows the theme and whom to tell.
#[derive(Clone)]
struct Pen {
    t: Theme,
    on: SetupCallback,
}
impl Pen {
    fn press(&self, action: Action) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        let on = self.on.clone();
        move |_, window, cx| on(action.clone(), window, cx)
    }
    fn button(&self, id: &'static str, label: &'static str, image: Option<Icon>, action: Action) -> Stateful<Div> {
        let t = self.t;
        div()
            .id(id)
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py(px(3.))
            .flex_shrink_0()
            .whitespace_nowrap()
            .border_1()
            .cursor_pointer()
            .map(|d| match action {
                Action::Save => d.bg(t.accent()).border_color(t.accent()).text_color(t.on_accent()),
                _ => d.bg(t.raise()).border_color(t.line()).hover(move |s| s.bg(t.hover())),
            })
            .on_mouse_down(MouseButton::Left, self.press(action))
            .when_some(image, |d, i| d.child(icon(i).size(px(12.)).text_color(t.dim())))
            .child(label)
    }
    fn small(&self, id: impl Into<gpui::ElementId>, image: Icon, says: &'static str, action: Action) -> Stateful<Div> {
        let t = self.t;
        div()
            .id(id)
            .p(px(3.))
            .cursor_pointer()
            .hover(move |s| s.bg(t.hover()))
            .tooltip(tooltip(says, None, t))
            .on_mouse_down(MouseButton::Left, self.press(action))
            .child(icon(image).size(px(12.)).text_color(t.dim()))
    }
    fn heading(&self, text: impl Into<SharedString>) -> Div {
        div().pt_2().pb_1().text_color(self.t.dim()).child(text.into())
    }
    fn hint(&self, text: impl Into<SharedString>) -> Div {
        div().py_1().text_size(px(11.)).text_color(self.t.dim()).child(text.into())
    }

    /// What is being typed, with its selection and its caret.
    fn typing(&self, field: &TextBox) -> Div {
        let (t, range) = (self.t, field.selected());
        let piece = |r: std::ops::Range<usize>| SharedString::from(field.text[r].to_owned());
        let caret = || div().w(px(1.)).h(px(13.)).flex_shrink_0().relative().bg(t.accent()).child(crate::ui::caret::mark());
        div()
            .flex()
            .items_center()
            .child(piece(0..range.start))
            .when(field.caret <= field.anchor, |d| d.child(caret()))
            .child(div().bg(t.accent()).text_color(t.on_accent()).child(piece(range.clone())))
            .when(field.caret > field.anchor, |d| d.child(caret()))
            .child(piece(range.end..field.text.len()))
    }

    fn cell(&self, s: &BoardSetup, at: Cell, width: Option<f32>) -> AnyElement {
        let t = self.t;
        let typing = s.field.as_ref().filter(|f| f.0 == at).map(|f| &f.1);
        let open = s.open_to(at);
        let kind = kind_of(at);
        let base = div()
            .id(SharedString::from(format!("cell-{:?}-{}-{}", at.0, at.1, at.2)))
            .h(px(22.))
            .px(px(6.))
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .map(|d| match width {
                Some(w) => d.w(px(w)).flex_shrink_0(),
                None => d.flex_1().min_w_0(),
            })
            .when(!matches!(kind, Kind::Text | Choice(_)), |d| d.justify_end());
        if let Some(field) = typing {
            return base.bg(t.bg()).border_1().border_color(t.accent()).cursor_text().child(self.typing(field)).into_any_element();
        }
        let text = s.text(at);
        let base = if open {
            let shown = if matches!(kind, Choice(_)) { t.panel() } else { t.bg() };
            base.bg(shown)
                .border_1()
                .border_color(t.line())
                .cursor_pointer()
                .hover(move |d| d.border_color(t.dim()))
                .on_mouse_down(MouseButton::Left, self.press(Action::Edit(at)))
        } else {
            base.text_color(t.dim())
        };
        match (text.is_empty(), kind) {
            // What applies here comes from the default class.
            (true, _) => base.text_color(t.faint()).child(SharedString::from(s.inherited(at).unwrap_or_default())),
            (_, Choice(_)) if matches!(at.0, Table::Drc | Table::Erc | Table::PinMap) => {
                let (image, color) = match text.as_str() {
                    "error" => (Icon::Error, t.danger()),
                    "warning" => (Icon::Warning, t.warn()),
                    "ok" => (Icon::Check, t.faint()),
                    _ => (Icon::EyeOff, t.faint()),
                };
                base.gap_1().child(icon(image).size(px(12.)).text_color(color)).child(SharedString::from(text))
            }
            (_, Choice(_)) if open => base.justify_between().child(SharedString::from(text)).child(icon(Icon::ChevronDown).size(px(10.)).text_color(t.dim())),
            _ if matches!((at.0, at.2), (Table::Class, 10) | (Table::Wire, 3) | (Table::Chain, 4)) => {
                let [red, green, blue, alpha] = color_of(&text).unwrap_or_default();
                let hex = [red, green, blue].map(|c| format!("{:02X}", (c * 255.).round() as u8)).concat();
                let swatch = div().size(px(10.)).flex_shrink_0().border_1().border_color(t.line()).bg(gpui::Rgba { r: red, g: green, b: blue, a: alpha });
                base.gap_1().child(swatch).child(SharedString::from(format!("#{hex}")))
            }
            _ => base.child(SharedString::from(text)),
        }
        .into_any_element()
    }

    /// Column heads over rows, with `tail` behind each row.
    fn grid(&self, s: &BoardSetup, table: Table, rows: &[usize], widths: &[Option<f32>], tail: impl Fn(usize) -> Vec<Stateful<Div>>) -> Div {
        let unit = s.unit_name();
        let line = || div().flex().items_center().gap_1();
        let room = match table {
            Table::Class | Table::Wire | Table::FieldName => 66.,
            Table::Chain => 44.,
            Table::Rule(_) => 88.,
            Table::Lane(_) => 214.,
            _ => 22.,
        };
        let ends = |d: Div, tail: Vec<Stateful<Div>>| d.child(div().w(px(room)).flex_shrink_0().flex().justify_end().children(tail));
        let head = table.columns().iter().zip(widths).map(|(c, w)| {
            let label = if matches!(c.kind, Kind::Size | Kind::Length | Kind::Shift) { format!("{} {unit}", c.label) } else { c.label.to_owned() };
            div()
                .px(px(6.))
                .whitespace_nowrap()
                .overflow_hidden()
                .map(|d| match w {
                    Some(w) => d.w(px(*w)).flex_shrink_0(),
                    None => d.flex_1().min_w_0(),
                })
                .when(!matches!(c.kind, Kind::Text | Choice(_)), |d| d.flex().justify_end())
                .child(SharedString::from(label))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(ends(line().text_size(px(11.)).text_color(self.t.dim()).children(head), vec![]))
            .children(rows.iter().map(|&r| ends(line().children(widths.iter().enumerate().map(|(c, w)| self.cell(s, Cell(table, r, c), *w))), tail(r))))
    }
    fn gone(&self, table: Table, row: usize) -> Stateful<Div> {
        self.small(SharedString::from(format!("remove-{table:?}-{row}")), Icon::Delete, "Remove", Action::Remove(table, row))
    }
    /// Label and value, one below the other.
    fn list(&self, s: &BoardSetup, table: Table, wide: f32) -> Div {
        self.lines(s, table, 0..s.rows(table), wide)
    }
    fn lines(&self, s: &BoardSetup, table: Table, rows: impl IntoIterator<Item = usize>, wide: f32) -> Div {
        let unit = s.unit_name();
        div().flex().flex_col().gap(px(2.)).children(rows.into_iter().map(|r| {
            let c = &table.columns()[r];
            let unit = if matches!(c.kind, Kind::Size | Kind::Length | Kind::Shift) { unit } else { "" };
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(wide)).flex_shrink_0().child(c.label))
                .child(self.cell(s, Cell(table, r, 0), match table {
                    Table::Dimension => Some(252.),
                    Table::Annotation => Some(190.),
                    _ => Some(130.),
                }))
                .child(div().text_color(self.t.dim()).child(unit))
        }))
    }
    /// A table with a button below it for a new row.
    fn rows(&self, s: &BoardSetup, table: Table, widths: &[Option<f32>], id: &'static str, add: &'static str) -> Div {
        let grid = self.grid(s, table, &s.row_ids(table), widths, |r| vec![self.gone(table, r)]);
        div().child(grid).child(div().pt_1().flex().child(self.button(id, add, Some(Icon::Plus), Action::Add(table))))
    }
    /// The same, where a row has more to it that is shown below.
    fn chosen_rows(&self, s: &BoardSetup, table: Table, now: usize, widths: &[Option<f32>], id: &'static str, add: &'static str) -> Div {
        let t = self.t;
        let mark = |r: usize| {
            let on = r == now;
            div()
                .id(("choose", r))
                .w(px(20.))
                .h(px(22.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .tooltip(tooltip("Show what belongs to it", None, t))
                .on_mouse_down(MouseButton::Left, self.press(Action::Choose(table, r)))
                .child(icon(Icon::ChevronRight).size(px(12.)).text_color(if on { t.accent() } else { t.faint() }))
        };
        let marks = div().flex().flex_col().gap(px(2.)).child(div().h(px(18.))).children((0..s.rows(table)).map(mark));
        let grid = self.grid(s, table, &s.row_ids(table), widths, |r| vec![self.gone(table, r)]);
        div()
            .child(div().flex().child(marks).child(grid.flex_1().min_w_0()))
            .child(div().pt_1().flex().child(self.button(id, add, Some(Icon::Plus), Action::Add(table))))
    }

    /// One of KiCad's pages of constraint rules.
    fn constraint(&self, s: &BoardSetup, page: usize) -> Div {
        let (p, table) = (&PAGES[page], Table::Rule(page));
        let limits = p.limits.iter().filter_map(|key| {
            let of = |t: Table| t.columns().iter().position(|c| c.key == *key).map(|r| (t, r));
            of(Table::Limit).or_else(|| of(Table::Mask))
        });
        let limits = div().flex().flex_col().gap(px(2.)).children(limits.map(|(t, r)| self.lines(s, t, [r], 260.)));
        let classes = (!p.class.is_empty()).then(|| {
            let column = Table::Class.columns().iter().position(|c| c.key == p.class).unwrap_or(1);
            let all = s.class_rows().into_iter().filter_map(|r| {
                let value = s.text(Cell(Table::Class, r, column));
                (!value.is_empty()).then(|| format!("{} {value}", s.text(Cell(Table::Class, r, 0))))
            });
            let all = all.collect::<Vec<_>>().join(", ");
            div().flex().items_center().gap_2().child(self.hint(format!("Net classes, read before any rule ({}): {all}", s.unit_name()))).child(self.button("to-classes", "Edit", None, Action::Show(Tab::Classes)))
        });
        let body = div()
            .when(!p.limits.is_empty(), |d| d.child(self.hint("For the whole board, where no rule below fits:")).child(limits))
            .children(classes)
            .child(self.heading("Rules"));
        if !s.rule_list().readable && !s.rules.text.trim().is_empty() {
            return body
                .child(self.hint("The custom rules have a fault, so they cannot be shown as a table. Nothing of them is lost."))
                .child(div().flex().child(self.button("to-rules", "Correct it under Custom Rules", None, Action::Show(Tab::Rules))));
        }
        let widths: Vec<Option<f32>> = heads(page)
            .iter()
            .map(|h| match h.what {
                What::Name | What::Condition => None,
                What::Value { .. } => Some(if p.heads.len() > 5 { 66. } else { 84. }),
                What::Severity => Some(84.),
                What::Layer => Some(60.),
                What::ViaType | What::Side(_) => Some(72.),
                _ => Some(74.),
            })
            .collect();
        let rows = s.row_ids(table);
        let grid = self.grid(s, table, &rows, &widths, |r| {
            vec![
                self.small(("rule-up", r), Icon::ChevronUp, "Read before the one above", Action::Shift { page, rule: r, up: true }),
                self.small(("rule-down", r), Icon::ChevronDown, "Read after the one below", Action::Shift { page, rule: r, up: false }),
                self.small(("rule-copy", r), Icon::Copy, "Duplicate", Action::Copy(r)),
                self.small(("rule-matches", r), Icon::ZoomSelection, "Show Matches", Action::Matches(Some(r))),
                self.gone(table, r),
            ]
        });
        body.child(self.hint(if rows.is_empty() { "No rule sets this yet." } else { "Read from top to bottom: the last one that fits wins. Comments and everything not shown here stay as they are." }))
            .when(!rows.is_empty(), |d| d.child(grid))
            .child(div().pt_1().flex().gap_2().child(self.button("add-rule", "Add a rule", Some(Icon::Plus), Action::Add(table))).when(!rows.is_empty(), |d| d.child(self.button("rule-text", "Show the text", None, Action::Show(Tab::Rules)))))
    }
    fn profiles(&self, s: &BoardSetup) -> Div {
        let now = s.chosen[0];
        let widths = [None, Some(104.), Some(96.), Some(70.), Some(90.), Some(72.), Some(90.), Some(104.)];
        let top = div()
            .child(self.hint("How fast signals are on each layer, and the sizes that give an impedance. A net class takes one by its name."))
            .child(self.chosen_rows(s, Table::Profile, now, &widths, "add-profile", "Add a profile"));
        if now >= s.rows(Table::Profile) {
            return top;
        }
        let name = s.text(Cell(Table::Profile, now, 0));
        let mut lane = self.grid(s, Table::Lane(now), &s.row_ids(Table::Lane(now)), &[Some(120.), Some(130.), Some(130.), None, None, None], |r| {
            let pair = s.text(Cell(Table::Profile, now, 1)) == "differential";
            let sizes = [(Wanted::Width, "Width", "Work out the width for the impedance, and the delay"), (Wanted::Gap, "Gap", "Work out the gap for the impedance, and the delay"), (Wanted::Delay, "Delay", "Work out the delay from the sizes")];
            let work = sizes.into_iter().filter(|w| pair || w.0 != Wanted::Gap).map(|(wanted, label, says)| {
                let t = self.t;
                div()
                    .id(SharedString::from(format!("work-{label}-{r}")))
                    .px(px(6.))
                    .py(px(2.))
                    .mr(px(4.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(t.line())
                    .text_size(px(11.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.hover()))
                    .tooltip(tooltip(says, None, t))
                    .on_mouse_down(MouseButton::Left, self.press(Action::WorkOut { profile: now, row: r, wanted }))
                    .child(label)
            });
            work.chain([self.gone(Table::Lane(now), r)]).collect()
        });
        lane = lane.child(
            div()
                .pt_1()
                .flex()
                .gap_2()
                .child(self.button("add-lane", "Add a layer", Some(Icon::Plus), Action::Add(Table::Lane(now)))),
        );
        top.child(self.heading(format!("{name}: tracks")))
            .child(self.hint("Width, Gap and Delay work these out from the impedance, the frequency and the stackup, as KiCad does. A track inside the board needs a reference on both sides."))
            .child(lane)
            .child(self.heading(format!("{name}: single vias")))
            .child(self.hint("Between these layers the delay here counts instead of the one for all vias."))
            .child(self.rows(s, Table::Hop(now), &[None, None, None, None, Some(110.)], "add-hop", "Add a via"))
    }
    fn components(&self, s: &BoardSetup) -> Div {
        let now = s.chosen[1];
        let top = div()
            .child(self.hint("Footprints in a component class can be named in rules: A.hasComponentClass('name')."))
            .child(self.list(s, Table::SheetClass, 300.))
            .child(self.heading("Classes by what a footprint is"))
            .child(self.chosen_rows(s, Table::Assign, now, &[None, Some(180.)], "add-assign", "Add a class"));
        if now >= s.rows(Table::Assign) {
            return top;
        }
        let name = s.text(Cell(Table::Assign, now, 0));
        top.child(self.heading(format!("{}: conditions", if name.is_empty() { "New class" } else { &name })))
            .child(self.hint("References are parted by commas and may have * in them. Without a condition every footprint is in the class."))
            .child(self.rows(s, Table::When(now), &[Some(140.), None, Some(240.)], "add-when", "Add a condition"))
    }
    fn import(&self, s: &BoardSetup) -> Div {
        let t = self.t;
        let from = s.import_from.as_ref().map_or(if s.is_schematic() { "No project chosen" } else { "No board chosen" }.to_owned(), |p| p.display().to_string());
        let tick = |n: usize| {
            div()
                .id(("tick", n))
                .py(px(2.))
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, self.press(Action::Tick(n)))
                .child(div().size(px(13.)).flex_shrink_0().flex().items_center().justify_center().border_1().border_color(t.line()).bg(t.bg()).when(s.ticks[n], |d| d.child(icon(Icon::Check).size(px(10.)).text_color(t.accent()))))
                .child(s.import_parts()[n])
        };
        div()
            .child(self.hint(if s.is_schematic() { "Takes over settings from another project. They replace the ones here, and nothing is written before you save." } else { "Takes over settings from another board. They replace the ones here, and nothing is written before you save." }))
            .child(div().py_1().flex().items_center().gap_2().child(self.button("import-pick", if s.is_schematic() { "Choose a project\u{2026}" } else { "Choose a board\u{2026}" }, Some(Icon::Folder), Action::PickBoard)).child(div().min_w_0().overflow_hidden().text_color(t.dim()).child(SharedString::from(from))))
            .child(div().py_1().children((0..s.import_parts().len()).map(tick)))
            .child(
                div()
                    .pt_1()
                    .flex()
                    .gap_2()
                    .child(self.button("import-all", if s.ticks.contains(&true) { "Deselect all" } else { "Select all" }, None, Action::TickAll))
                    .child(self.button("import-go", "Import", None, Action::Import)),
            )
    }

    fn stackup(&self, s: &BoardSetup) -> Div {
        let copper = s.copper().len();
        let bar = div()
            .flex()
            .items_center()
            .gap_2()
            .child(SharedString::from(format!("{copper} copper layers")))
            .child(self.button("copper-more", "Add 2", Some(Icon::Plus), Action::Copper(true)))
            .when(copper > 2, |d| d.child(self.button("copper-less", "Remove 2", Some(Icon::Minus), Action::Copper(false))));
        if !s.has_stackup() {
            return div()
                .child(bar)
                .child(self.hint("This board has no stackup of its own yet, so KiCad assumes an even one."))
                .child(div().flex().child(self.button("make-stackup", "Set up the stackup", None, Action::MakeStackup)));
        }
        let rows: Vec<usize> = (0..s.rows(Table::Layer)).collect();
        let total = s.thickness();
        let total = match s.unit {
            LengthUnit::Mm => format!("{total:.4} mm"),
            LengthUnit::Mil => format!("{:.2} mil", total / 0.0254),
            LengthUnit::In => format!("{:.5} in", total / 25.4),
        };
        let widths = [Some(120.), Some(150.), None, Some(110.), Some(90.), Some(80.), Some(80.)];
        div()
            .child(bar.child(div().flex_1()).child(SharedString::from(format!("Board thickness {total}"))))
            .child(div().pt_2().child(self.grid(s, Table::Layer, &rows, &widths, |_| vec![])))
            .child(self.heading("Board finish"))
            .child(self.list(s, Table::Board, 260.))
    }
    fn classes(&self, s: &BoardSetup) -> Div {
        let rows = s.class_rows();
        let widths = [None, Some(80.), Some(64.), Some(74.), Some(74.), Some(80.), Some(80.), Some(84.), Some(74.), Some(84.), Some(78.)];
        let patterns: Vec<usize> = (0..s.rows(Table::Pattern)).collect();
        div()
            .child(self.hint("The first class wins where a net is in several. Grey figures come from the default class."))
            .child(self.grid(s, Table::Class, &rows, &widths, |r| {
                if s.is_default(r) {
                    return vec![];
                }
                vec![
                    self.small(("class-up", r), Icon::ChevronUp, "Goes before the one above", Action::Raise(r)),
                    self.small(("class-down", r), Icon::ChevronDown, "Goes after the one below", Action::Lower(r)),
                    self.gone(Table::Class, r),
                ]
            }))
            .child(div().pt_1().flex().child(self.button("add-class", "Add a class", Some(Icon::Plus), Action::Add(Table::Class))))
            .child(self.heading("Nets by name"))
            .child(self.hint("* stands for any letters, ? for one."))
            .child(self.grid(s, Table::Pattern, &patterns, &[None, Some(260.)], |r| vec![self.gone(Table::Pattern, r)]))
            .child(div().pt_1().flex().child(self.button("add-pattern", "Add a name", Some(Icon::Plus), Action::Add(Table::Pattern))))
    }
    fn sizes(&self, s: &BoardSetup) -> Div {
        let part = |table: Table, title: &'static str, id: &'static str, widths: &[Option<f32>]| {
            let rows: Vec<usize> = (0..s.rows(table)).collect();
            div()
                .flex_1()
                .min_w_0()
                .child(self.heading(title))
                .child(self.grid(s, table, &rows, widths, |r| vec![self.gone(table, r)]))
                .child(div().pt_1().flex().child(self.button(id, "Add", Some(Icon::Plus), Action::Add(table))))
        };
        div().child(self.hint("Sizes to choose from while routing, besides those of the net class.")).child(
            div()
                .flex()
                .gap_4()
                .child(part(Table::Track, "Tracks", "add-track", &[None]))
                .child(part(Table::Via, "Vias", "add-via", &[None, None]))
                .child(part(Table::Pair, "Differential pairs", "add-pair", &[None, None, None])),
        )
    }
    fn severity(&self, s: &BoardSetup) -> Div {
        let part = |table: Table, title: &'static str| {
            div().flex_1().min_w_0().child(self.heading(title)).children((0..s.rows(table)).map(|r| {
                let (heading, name) = s.check_title(table, r);
                let row = div()
                    .pb(px(2.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(SharedString::from(name)))
                    .child(self.cell(s, Cell(table, r, 0), Some(90.)));
                div().children(heading.map(|h| div().pt_2().pb(px(2.)).text_size(px(11.)).text_color(self.t.dim()).child(h))).child(row)
            }))
        };
        div()
            .child(div().flex().gap_4().when(!s.is_schematic(), |d| d.child(part(Table::Drc, "Board (DRC)"))).child(part(Table::Erc, "Schematic (ERC)")))
    }

    fn rules(&self, s: &BoardSetup, window: &mut Window) -> Div {
        let (t, sight, b) = (self.t, &s.sight, &s.rules);
        let letter = LETTER + s.larger;
        let high = LINE + (s.larger * 1.5).round();
        let text: Rc<str> = b.text.as_str().into();
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|m| m.0 + 1));
        let count = starts.len();
        let starts = Rc::new(starts);
        let line = {
            let (text, starts) = (text.clone(), starts.clone());
            move |n: usize| {
                let end = starts.get(n + 1).map_or(text.len(), |e| e - 1);
                (starts[n], text[starts[n]..end].to_owned())
            }
        };
        let (at, from, _) = b.line_of(b.caret);
        let caret_x = {
            let line = line(at).1;
            f32::from(shape(&line, &t, letter, window).x_for_index(to_seen(&line, b.caret - from)))
        };
        let gutter = 16. + 7.5 * letter / LETTER * count.to_string().len() as f32;
        if sight.moved.take() {
            let room = (sight.frame.get().1 - gutter - 24.).max(80.);
            let least = (caret_x - room).max(0.);
            let now = sight.sideways.get();
            sight.sideways.set(if caret_x < now { (caret_x - 40.).max(0.) } else { now.max(least) });
        }
        let shift = sight.sideways.get();
        let (selected, caret) = (b.selected(), s.field.is_none().then_some((at, caret_x)));
        let spot = {
            let (line, frame) = (line.clone(), sight.frame.clone());
            move |n: usize, x: Pixels, window: &Window| {
                let (start, line) = line(n);
                let x = x - px(frame.get().0 + gutter - shift);
                start + from_seen(&line, shape(&line, &t, letter, window).closest_index_for_x(x.max(px(0.))))
            }
        };
        let on = self.on.clone();
        let list = uniform_list("rules", count, move |range, window, _| {
            range
                .map(|n| {
                    let (start, own) = line(n);
                    let shaped = shape(&own, &t, letter, window);
                    let x = |at: usize| f32::from(shaped.x_for_index(to_seen(&own, at)));
                    let end = start + own.len();
                    let marked = (selected.start <= end && selected.end > start && !selected.is_empty()).then(|| {
                        let from = x(selected.start.max(start) - start);
                        // A line break inside the selection shows as half a letter.
                        let to = if selected.end > end { f32::from(shaped.width) + 4. } else { x(selected.end - start) };
                        (from, to - from)
                    });
                    let (down, drag) = (spot.clone(), spot.clone());
                    let (on_down, on_drag) = (on.clone(), on.clone());
                    let color = if own.trim_start().starts_with('#') { t.dim() } else { t.text() };
                    div()
                        .id(n)
                        .w_full()
                        .h(px(high))
                        .relative()
                        .overflow_hidden()
                        .cursor_text()
                        .on_mouse_down(MouseButton::Left, move |e, window, cx| {
                            let at = down(n, e.position.x, window);
                            on_down(Action::Caret { at, keep: e.modifiers.shift, word: e.click_count == 2 }, window, cx)
                        })
                        .on_mouse_move(move |e: &MouseMoveEvent, window, cx| {
                            if e.pressed_button == Some(MouseButton::Left) {
                                on_drag(Action::Caret { at: drag(n, e.position.x, window), keep: true, word: false }, window, cx)
                            }
                        })
                        .when_some(marked, |d, (from, wide)| {
                            d.child(div().absolute().top_0().h_full().left(px(gutter + from - shift)).w(px(wide)).bg(t.active()))
                        })
                        .child(div().absolute().top_0().left(px(gutter - shift)).whitespace_nowrap().text_color(color).child(SharedString::from(seen(&own))))
                        .when_some(caret.filter(|c| c.0 == n), |d, (_, x)| {
                            d.child(div().absolute().top(px(2.)).h(px(high - 4.)).left(px(gutter + x - shift)).w(px(1.5)).bg(t.accent()).child(crate::ui::caret::mark()))
                        })
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .h_full()
                                .w(px(gutter - 6.))
                                .pr_1()
                                .flex()
                                .justify_end()
                                .bg(t.panel())
                                .text_color(t.faint())
                                .child(SharedString::from((n + 1).to_string())),
                        )
                })
                .collect()
        })
        .track_scroll(sight.list.clone())
        .size_full();
        let frame = sight.frame.clone();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.hint("Checked by DRC on top of the constraints and net classes. The last rule that fits wins."))
            .child(
                div()
                    .pb_1()
                    .flex()
                    .gap_2()
                    .child(self.button("rule-check", "Check rule syntax", Some(Icon::Check), Action::CheckRules))
                    .child(self.button("rule-matches", "Show Matching Items", Some(Icon::ZoomSelection), Action::Matches(None))),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .bg(t.bg())
                    .border_1()
                    .border_color(t.line())
                    .font(code_font())
                    .text_size(px(letter))
                    .line_height(px(high))
                    .on_mouse_down(MouseButton::Right, {
                        let on = self.on.clone();
                        move |e, window, cx| on(Action::Menu(Some([e.position.x.into(), e.position.y.into()])), window, cx)
                    })
                    .child(canvas(move |b, _, _| frame.set((b.origin.x.into(), b.size.width.into())), |_, _, _, _| {}).absolute().size_full())
                    .child(list),
            )
    }
}

pub fn render(s: &BoardSetup, theme: &Theme, on: &SetupCallback, window: &mut Window) -> impl IntoElement + use<> {
    let t = *theme;
    let pen = Pen { t, on: on.clone() };
    let entry = |tab: Tab, inset: f32| {
        let shown = s.tab == tab;
        div()
            .id(SharedString::from(format!("tab-{}", tab.label())))
            .pl(px(inset))
            .pr_2()
            .py(px(3.))
            .cursor_pointer()
            .border_l_2()
            .border_color(if shown { t.accent() } else { t.raise() })
            .text_color(if shown { t.text() } else { t.dim() })
            .when(shown, |d| d.bg(t.active()))
            .hover(move |d| d.text_color(t.text()))
            .on_mouse_down(MouseButton::Left, pen.press(Action::Show(tab)))
            .child(tab.label())
    };
    let group = |label: &'static str| div().px_2().pt_2().pb(px(2.)).text_size(px(11.)).text_color(t.text()).font_weight(gpui::FontWeight::SEMIBOLD).child(label);
    // Each with the page it opens, so that the one shown can be scrolled to.
    let mut names: Vec<(Option<Tab>, gpui::AnyElement)> = Vec::new();
    let page_name = |tab: Tab, inset: f32| (Some(tab), entry(tab, inset).into_any_element());
    let sheets = s.is_schematic();
    for (label, tabs) in sheets_view::GROUPS.into_iter().filter(|_| sheets) {
        names.push((None, group(label).into_any_element()));
        names.extend(tabs.iter().map(|tab| page_name(*tab, 14.)));
    }
    for (label, tabs) in [
        ("Board Stackup", &[Tab::Stackup, Tab::Layers][..]),
        ("Text & Graphics", &[Tab::Text, Tab::Dimensions, Tab::Format]),
        ("Design Rules", &[Tab::Limits]),
    ].into_iter().filter(|_| !sheets) {
        names.push((None, group(label).into_any_element()));
        names.extend(tabs.iter().map(|tab| page_name(*tab, 14.)));
    }
    for family in Family::ALL.into_iter().filter(|_| !sheets) {
        names.push((None, div().pl(px(16.)).pt_1().text_size(px(11.)).text_color(t.faint()).child(family.label()).into_any_element()));
        names.extend((family == Family::Mask).then(|| page_name(Tab::Mask, 24.)));
        names.extend(PAGES.iter().enumerate().filter(|(_, p)| p.family == family).map(|(n, _)| page_name(Tab::Rule(n), 24.)));
    }
    if !sheets {
        names.push((None, div().h(px(6.)).into_any_element()));
        names.extend([Tab::Sizes, Tab::Stacks, Tab::Zones, Tab::Teardrops, Tab::Meanders, Tab::Profiles, Tab::Classes, Tab::Components, Tab::Rules, Tab::Severity].map(|tab| page_name(tab, 14.)));
        names.push((None, group("Another Board").into_any_element()));
        names.push(page_name(Tab::Import, 14.));
    }
    if s.sight.side_at.replace(Some(s.tab)) != Some(s.tab)
        && let Some(at) = names.iter().position(|(tab, _)| *tab == Some(s.tab))
    {
        s.sight.side.scroll_to_item(at);
    }
    let side = div().id("setup-tabs").w(px(236.)).flex_shrink_0().h_full().overflow_y_scroll().track_scroll(&s.sight.side).pb_2().bg(t.raise()).border_r_1().border_color(t.line()).text_size(px(12.)).children(names.into_iter().map(|(_, e)| e));
    let outside = if sheets { &sheets_view::ELSEWHERE[..] } else { &ELSEWHERE[..] };
    let outside = outside.iter().map(|&(id, label)| {
        div()
            .id(id)
            .pl(px(14.))
            .py(px(2.))
            .cursor_pointer()
            .border_l_2()
            .border_color(t.raise())
            .text_color(t.dim())
            .hover(move |d| d.text_color(t.text()))
            .on_mouse_down(MouseButton::Left, pen.press(Action::Elsewhere(id)))
            .child(format!("{label}\u{2026}"))
    });
    let side = side.child(group("Outside This Dialog")).children(outside);
    let page = match s.tab {
        Tab::Rules => pen.rules(s, window),
        tab => {
            let inside = pen.sheet_page(s).unwrap_or_else(|| match tab {
                Tab::Stackup => pen.stackup(s),
                Tab::Layers => {
                    let rows: Vec<usize> = (0..s.rows(Table::Name)).collect();
                    div()
                        .child(pen.hint("The type tells an autorouter how a copper layer is used. A name of your own is shown in KiCad instead of the usual one."))
                        .child(pen.grid(s, Table::Name, &rows, &[Some(160.), Some(160.), Some(300.)], |_| vec![]))
                }
                Tab::Limits => div().child(pen.hint("The least this board allows, whatever the net classes say.")).child(pen.list(s, Table::Limit, 300.)),
                Tab::Classes => pen.classes(s),
                Tab::Sizes => pen.sizes(s),
                Tab::Stacks => {
                    let rows: Vec<usize> = (0..s.rows(Table::Stack)).collect();
                    let widths = [None, Some(86.), Some(86.), Some(82.), Some(84.), Some(86.), Some(80.), Some(80.), Some(64.), Some(68.)];
                    div()
                        .child(pen.hint("Place Microvia Stack and Ctrl+Shift+V while routing take one of these: a micro via for each step from layer to layer. Staggered, each lies its distance beside the last."))
                        .child(pen.grid(s, Table::Stack, &rows, &widths, |r| vec![pen.gone(Table::Stack, r)]))
                        .child(div().pt_1().flex().child(pen.button("add-stack", "Add a stack", Some(Icon::Plus), Action::Add(Table::Stack))))
                        .child(pen.hint("A size of 0 is that of the next via. The vias of a stack that is not staggered are always filled."))
                }
                Tab::Dimensions => div()
                    .child(pen.hint("Defaults for new dimensions. Use Edit Text & Graphics Properties to update existing dimensions."))
                    .child(pen.list(s, Table::Dimension, 210.))
                    .child(pen.hint("Existing dimensions keep their arrow lengths and extension offsets.")),
                Tab::Teardrops => {
                    let rows: Vec<usize> = (0..s.rows(Table::Drop)).collect();
                    let widths = [Some(150.), Some(92.), Some(92.), Some(92.), Some(92.), Some(92.), Some(84.), Some(90.), Some(70.)];
                    div()
                        .child(pen.hint("What new teardrops of pads and vias start with, in % of the pad's smaller side or the via. Edit Teardrops adds them, and existing ones keep what they have."))
                        .child(pen.grid(s, Table::Drop, &rows, &widths, |_| vec![]))
                        .child(pen.hint("Those of tracks always follow this page, in % of the wider track: they change with the next zone fill. Edit Teardrops switches them on."))
                }
                Tab::Text => div()
                    .child(pen.hint("What new text and lines start with on each kind of layer. Edit Text & Graphics Properties gives existing ones the same."))
                    .child(pen.grid(s, Table::TextDefault, &s.row_ids(Table::TextDefault), &[Some(140.), None, None, None, None, Some(80.), Some(110.)], |_| vec![])),
                Tab::Format => div().child(pen.hint("Dashed lines on the screen, in plots and in prints.")).child(pen.lines(s, Table::Format, 0..2, 300.)).child(pen.heading("Footprints added to the board")).child(pen.hint("Yes gives them the text and line defaults of this board instead of those of the library.")).child(pen.lines(s, Table::Format, 2..defaults::FORMAT.len(), 300.)),
                Tab::Mask => div()
                    .child(pen.hint("Use the fab's numbers here. Pads and footprints with values of their own, and the rules of this group, go before these."))
                    .child(pen.list(s, Table::Mask, 400.))
                    .child(pen.hint("A paste clearance below zero makes the opening smaller than the pad. The relative one adds to it, in % of the pad.")),
                Tab::Meanders => div().child(pen.hint("What tuning patterns start with. The tune tools remember their last settings here too.")).child(pen.grid(s, Table::Meander, &s.row_ids(Table::Meander), &[Some(150.), None, None, None, Some(100.), None, Some(100.)], |_| vec![])),
                Tab::Profiles => pen.profiles(s),
                Tab::Components => pen.components(s),
                Tab::Rule(page) => pen.constraint(s, page),
                Tab::Import => pen.import(s),
                Tab::Zones => {
                    let rows: Vec<usize> = (0..s.rows(Table::Offset)).collect();
                    div()
                        .child(pen.hint("What new zones start with."))
                        .child(pen.list(s, Table::Zone, 260.))
                        .child(pen.heading("Hatch offsets"))
                        .child(pen.hint("How far the pattern of hatched and thieving zones is moved on each layer, so that the holes of one layer need not lie over those of the next."))
                        .child(pen.grid(s, Table::Offset, &rows, &[Some(160.), Some(110.), Some(110.)], |_| vec![]))
                        .child(pen.hint("A zone with an offset of its own keeps that. Fill the zones again to see a change."))
                }
                _ => pen.severity(s),
            });
            div().flex_1().min_h_0().flex().flex_col().child(div().id(SharedString::from(format!("setup-page-{}", tab.label()))).flex_1().min_h_0().overflow_y_scroll().child(inside.pb_2()))
        }
    };
    let (says, color) = match (&s.error, s.leaving, s.changed()) {
        (Some(why), ..) => (why.as_str(), t.danger()),
        (_, false, _) if s.said.is_some() => (s.said.as_deref().unwrap_or_default(), t.text()),
        (_, true, _) => ("Nothing is saved yet. Press Esc or Cancel again to drop the changes.", t.warn()),
        (_, _, true) => ("Not saved yet", t.dim()),
        _ => ("", t.dim()),
    };
    if s.aside {
        // Only the board moves under it: a click there would change what the dialog is about.
        return div().absolute().inset_0().flex().items_end().justify_center().block_mouse_except_scroll().child(
            div()
                // Above the status line, which has the coordinates.
                .mb(px(38.))
                .px_3()
                .py_2()
                .max_w(relative(0.96))
                .flex()
                .items_center()
                .gap_3()
                .bg(t.panel())
                .border_1()
                .border_color(t.rule())
                .child(div().min_w_0().child(SharedString::from(says.to_owned())))
                .child(pen.button("setup-return", if s.is_schematic() { "Back to Schematic Setup" } else { "Back to Board Setup" }, None, Action::Return)),
        );
    }
    let menu = s.menu.map(|at| {
        let row = |label: &'static str, action: Action| {
            div()
                .id(label)
                .h(px(24.))
                .px_3()
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(move |d| d.bg(t.hover()))
                .on_mouse_down(MouseButton::Left, pen.press(action))
                .child(label)
                .into_any_element()
        };
        let line = || div().my_1().h(px(1.)).bg(t.line()).into_any_element();
        let away = pen.on.clone();
        let list = div()
            .occlude()
            .min_w(px(170.))
            .py_1()
            .bg(t.raise())
            .border_1()
            .border_color(t.rule())
            .children([
                row("Undo", Action::Press("z")),
                row("Redo", Action::Press("y")),
                line(),
                row("Cut", Action::Press("x")),
                row("Copy", Action::Press("c")),
                row("Paste", Action::Press("v")),
                row("Delete", Action::Press("delete")),
                line(),
                row("Select All", Action::Press("a")),
                line(),
                row("Zoom In", Action::Letters(true)),
                row("Zoom Out", Action::Letters(false)),
                line(),
                row("Show Matching Items", Action::Matches(None)),
            ])
            .on_mouse_down_out(move |_, window, cx| away(Action::Menu(None), window, cx));
        deferred(anchored().position(point(px(at[0]), px(at[1]))).snap_to_window().child(list)).with_priority(1)
    });
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .bg(t.overlay_backdrop())
        .children(menu)
        .child(
            div()
                .w(px(1240.))
                .max_w(relative(0.96))
                .h(px(720.))
                .max_h(relative(0.94))
                .flex()
                .flex_col()
                .bg(t.panel())
                .border_1()
                .border_color(t.rule())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .bg(t.raise())
                        .border_b_1()
                        .border_color(t.line())
                        .child(icon(Icon::Settings).size(px(15.)).text_color(t.accent()))
                        .child(s.title()),
                )
                .child(div().flex_1().min_h_0().flex().child(side).child(div().flex_1().min_w_0().h_full().flex().flex_col().child(page.px_3().pt_2())))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .bg(t.raise())
                        .border_t_1()
                        .border_color(t.line())
                        .child(div().flex_1().min_w_0().text_size(px(11.)).text_color(color).child(SharedString::from(says.to_owned())))
                        .child(pen.button("setup-cancel", "Cancel", None, Action::Close))
                        .child(pen.button("setup-save", "Save", None, Action::Save)),
                ),
        )
}
