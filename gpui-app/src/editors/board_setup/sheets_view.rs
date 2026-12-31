//! How the pages of Schematic Setup look.
use super::*;
use crate::editors::board_setup::sheets;

/// Pages of KiCad's Schematic Setup that are commands of this editor.
pub(in crate::editors) const ELSEWHERE: [(&str, &str); 3] =
    [("tools.text_variables", "Text variables"), ("file.embed_add", "Embed a file"), ("file.embed_extract", "Extract an embedded file")];
pub(super) const GROUPS: [(&str, &[Tab]); 4] = [
    ("General", &[Tab::SheetFormat, Tab::Annotation, Tab::FieldNames, Tab::BomPresets]),
    ("Electrical Rules", &[Tab::Severity, Tab::Compare, Tab::PinMap]),
    ("Project", &[Tab::Classes, Tab::Aliases, Tab::Chains]),
    ("Another Project", &[Tab::Import]),
];

/// The rows of the formatting page under their headings.
const PARTS: [(&str, std::ops::Range<usize>); 5] =
    [("Text", 0..4), ("Symbols and wires", 4..10), ("Inter-sheet references", 10..15), ("Dashed lines", 15..17), ("Operating point on the sheet", 17..21)];

impl Pen {
    fn formatting(&self, s: &BoardSetup) -> Div {
        let part = |n: usize| div().child(self.heading(PARTS[n].0)).child(self.lines(s, Table::SheetFormat, PARTS[n].1.clone(), 270.));
        div()
            .child(self.hint("For every sheet of the project. What it does not set comes from your own preferences."))
            .child(div().flex().gap_4().child(div().flex_1().children([0, 1].map(part))).child(div().flex_1().children([2, 3, 4].map(part))))
    }
    fn field_names(&self, s: &BoardSetup) -> Div {
        let table = Table::FieldName;
        let grid = self.grid(s, table, &s.row_ids(table), &[None, Some(90.), Some(90.)], |r| {
            vec![
                self.small(("name-up", r), Icon::ChevronUp, "Before the one above", Action::Move(table, r, true)),
                self.small(("name-down", r), Icon::ChevronDown, "After the one below", Action::Move(table, r, false)),
                self.gone(table, r),
            ]
        });
        div()
            .child(self.hint("The properties of a symbol offer these fields besides its own, and ${NAME} of one that a symbol lacks is empty text."))
            .child(grid)
            .child(div().pt_1().flex().child(self.button("add-field-name", "Add a field name", Some(Icon::Plus), Action::Add(table))))
    }
    fn presets(&self, s: &BoardSetup) -> Div {
        let part = |table: Table, title: &'static str| {
            let rows = s.row_ids(table);
            div().flex_1().min_w_0().child(self.heading(title)).when(rows.is_empty(), |d| d.child(self.hint("None are saved yet."))).when(!rows.is_empty(), |d| d.child(self.grid(s, table, &rows, &[None], |r| vec![self.gone(table, r)])))
        };
        div()
            .child(self.hint("Saved in Symbol Fields. Here they can be removed."))
            .child(div().flex().gap_4().child(part(Table::BomPreset, "Columns and sorting")).child(part(Table::BomFormat, "Export formats")))
    }
    fn pin_map(&self, s: &BoardSetup) -> Div {
        let t = self.t;
        let head = |label: &'static str| div().w(px(75.)).flex_shrink_0().text_size(px(10.)).text_color(t.dim()).whitespace_nowrap().overflow_hidden().child(label);
        let row = |r: usize| {
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(div().w(px(100.)).flex_shrink_0().child(sheets::PINS[r].label))
                .children((0..=r).map(|c| self.cell(s, Cell(Table::PinMap, r, c), Some(75.))))
        };
        div()
            .child(self.hint("What ERC says when two pins of these kinds are on one net. A click takes the next."))
            .child(div().pt_1().flex().flex_col().gap(px(2.)).children((0..sheets::PINS.len()).map(row)).child(div().flex().gap(px(2.)).child(div().w(px(100.)).flex_shrink_0()).children(sheets::PINS.iter().map(|c| head(c.label)))))
    }
    fn wires(&self, s: &BoardSetup) -> Div {
        let table = Table::Wire;
        let grid = self.grid(s, table, &s.row_ids(table), &[None, Some(110.), Some(110.), Some(120.), Some(130.)], |r| {
            if s.is_default(r) {
                return vec![];
            }
            vec![
                self.small(("class-up", r), Icon::ChevronUp, "Goes before the one above", Action::Raise(r)),
                self.small(("class-down", r), Icon::ChevronDown, "Goes after the one below", Action::Lower(r)),
                self.gone(table, r),
            ]
        });
        div()
            .child(self.hint("How wires and buses of a class look. The first class wins where a net is in several. Grey figures come from the default class. The sizes for the board are in Board Setup."))
            .child(grid)
            .child(div().pt_1().flex().child(self.button("add-class", "Add a class", Some(Icon::Plus), Action::Add(table))))
            .child(self.heading("Nets by name"))
            .child(self.hint("* stands for any letters, ? for one."))
            .child(self.rows(s, Table::Pattern, &[None, Some(260.)], "add-pattern", "Add a name"))
    }
    fn aliases(&self, s: &BoardSetup) -> Div {
        let now = s.chosen[2];
        let left = div().w(px(360.)).flex_shrink_0().child(self.heading("Aliases")).child(self.chosen_rows(s, Table::Alias, now, &[None], "add-alias", "Add an alias"));
        let right = (now < s.rows(Table::Alias)).then(|| {
            div()
                .flex_1()
                .min_w_0()
                .child(self.heading(format!("Members of {}", s.text(Cell(Table::Alias, now, 0)))))
                .child(self.rows(s, Table::Member(now), &[None], "add-member", "Add a member"))
        });
        div()
            .child(self.hint("A bus label {NAME} stands for all members of the alias. A member may be a net, a bus such as D[0..7], or another alias."))
            .child(div().flex().gap_4().child(left).children(right))
    }
    fn chains(&self, s: &BoardSetup) -> Div {
        let (now, rows) = (s.chosen[3], s.rows(Table::Chain));
        let mark = |r: usize| self.small(("chain-nets", r), Icon::ChevronRight, "Show its nets", Action::Choose(Table::Chain, r));
        let chains = self.grid(s, Table::Chain, &s.row_ids(Table::Chain), &[None, Some(60.), Some(190.), Some(190.), Some(110.)], |r| vec![mark(r), self.gone(Table::Chain, r)]);
        let nets = (now < rows).then(|| self.hint(format!("Nets of {}: {}", s.text(Cell(Table::Chain, now, 0)), s.chain_nets(now).join(", "))));
        div()
            .child(self.hint("Nets that run on through a part, such as a series resistor, and are measured as one. Rules read them as A.NetChain and A.NetChainClass."))
            .when(rows == 0, |d| d.child(self.hint("There are none yet. Create Net Chain in the schematic makes one.")))
            .when(rows > 0, |d| d.child(chains))
            .children(nets)
            .child(self.heading("Chain classes"))
            .child(self.rows(s, Table::ChainClass, &[None, Some(90.)], "add-chain-class", "Add a class"))
            .child(self.hint("A class that no chain is in is not kept."))
    }
    pub(super) fn sheet_page(&self, s: &BoardSetup) -> Option<Div> {
        Some(match s.tab {
            Tab::SheetFormat => self.formatting(s),
            Tab::Annotation => div().child(self.hint("How references are given to new symbols, and by Annotate.")).child(self.lines(s, Table::Annotation, 0..sheets::ANNOTATION.len(), 430.)),
            Tab::FieldNames => self.field_names(s),
            Tab::BomPresets => self.presets(s),
            Tab::Compare => div().child(self.hint("What ERC compares when it looks whether a symbol is still that of its library.")).child(self.list(s, Table::Compare, 300.)),
            Tab::PinMap => self.pin_map(s),
            Tab::Classes if s.is_schematic() => self.wires(s),
            Tab::Aliases => self.aliases(s),
            Tab::Chains => self.chains(s),
            _ => return None,
        })
    }
}
