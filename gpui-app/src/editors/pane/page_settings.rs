//! Page settings for the current board or schematic file.
use super::*;
use crate::editors::sexpr::{Sexpr, atom, list, num, quote};
use board_setup::{Clip, TextBox};
use ui::{Icon, icon};

use crate::editors::page_settings::{PAPER_SIZES as FORMATS, page_sections};
const LABELS: [&str; 17] = [
    "Paper",
    "Orientation",
    "Width (mm)",
    "Height (mm)",
    "Title",
    "Date",
    "Revision",
    "Company",
    "Comment 1",
    "Comment 2",
    "Comment 3",
    "Comment 4",
    "Comment 5",
    "Comment 6",
    "Comment 7",
    "Comment 8",
    "Comment 9",
];
const KEYS: [&str; 4] = ["title", "date", "rev", "company"];
const MIN_PAGE_MM: f64 = 25.4;
const MAX_PCB_PAGE_MM: f64 = 1219.2;
const MAX_SCH_PAGE_MM: f64 = 3048.0;
const MIN_PAGE_NM: i64 = 25_400_000;
const MAX_PCB_PAGE_NM: i64 = 1_219_200_000;
const MAX_SCH_PAGE_NM: i64 = 3_048_000_000;

fn max_page_bounds(mode: EditorMode) -> (f64, i64) {
    match mode {
        EditorMode::Pcb => (MAX_PCB_PAGE_MM, MAX_PCB_PAGE_NM),
        _ => (MAX_SCH_PAGE_MM, MAX_SCH_PAGE_NM),
    }
}

fn label_of(i: usize, unit: LengthUnit) -> &'static str {
    match (i, unit) {
        (2, LengthUnit::Mm) => "Width (mm)",
        (2, LengthUnit::Mil) => "Width (mil)",
        (2, LengthUnit::In) => "Width (in)",
        (3, LengthUnit::Mm) => "Height (mm)",
        (3, LengthUnit::Mil) => "Height (mil)",
        (3, LengthUnit::In) => "Height (in)",
        _ => LABELS[i],
    }
}

fn check_page_mm_bounds(
    mm: f64,
    label: &str,
    unit: LengthUnit,
    mode: EditorMode,
) -> Result<i64, String> {
    let (max_mm, max_nm) = max_page_bounds(mode);
    let range_err = || {
        format!(
            "{label} must be between {} and {}",
            tool_options::shown(MIN_PAGE_MM, unit),
            tool_options::shown(max_mm, unit)
        )
    };
    if !mm.is_finite() || !(0.0..=max_mm + 1.0).contains(&mm) {
        return Err(range_err());
    }
    let nm = (mm * 1_000_000.0).round() as i64;
    if !(MIN_PAGE_NM..=max_nm).contains(&nm) {
        return Err(range_err());
    }
    Ok(nm)
}

fn parse_page_size(
    raw: &str,
    label: &str,
    unit: LengthUnit,
    mode: EditorMode,
) -> Result<f64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} cannot be empty"));
    }
    let (max_mm, _) = max_page_bounds(mode);
    let mm = crate::engine::length_in(trimmed, unit).map_err(|_| {
        format!(
            "{label} must be between {} and {}",
            tool_options::shown(MIN_PAGE_MM, unit),
            tool_options::shown(max_mm, unit)
        )
    })?;
    let nm = check_page_mm_bounds(mm, label, unit, mode)?;
    Ok(nm as f64 / 1_000_000.0)
}

#[derive(PartialEq, Debug)]
struct Header {
    paper: Option<Sexpr>,
    block: Option<Sexpr>,
}

impl Header {
    fn read(doc: &mut Document) -> Result<Self, String> {
        if let (Ok(paper), Ok(block)) = (doc.section("paper"), doc.section("title_block")) {
            return Ok(Self {
                paper: Some(paper),
                block: Some(block),
            });
        }
        // Absent sections have no item to read. Check the actual in-memory snapshot
        // before treating either one as missing.
        let (paper, block) = page_sections(&doc.text()?)?;
        Ok(Self { paper, block })
    }
    fn value(&self, i: usize) -> String {
        match i {
            0 => self
                .paper
                .as_ref()
                .map(|p| p.arg(0))
                .unwrap_or_else(|| "A4".into()),
            1 => if self.paper.as_ref().is_some_and(|p| p.arg(1) == "portrait") {
                "Portrait"
            } else {
                "Landscape"
            }
            .into(),
            2 | 3 => self
                .paper
                .as_ref()
                .filter(|p| p.arg(0) == "User")
                .map(|p| p.arg(i - 1))
                .unwrap_or_else(|| if i == 2 { "297" } else { "210" }.into()),
            4..=7 => self
                .block
                .as_ref()
                .and_then(|b| b.get(KEYS[i - 4]))
                .map(|s| s.arg(0))
                .unwrap_or_default(),
            _ => self
                .block
                .as_ref()
                .and_then(|b| b.all("comment").find(|c| c.num(0) == Some((i - 7) as f64)))
                .map(|s| s.arg(1))
                .unwrap_or_default(),
        }
    }
}

pub(super) struct Page {
    path: PathBuf,
    original: Header,
    unit: LengthUnit,
    mode: EditorMode,
    original_mm: [Option<f64>; 2],
    initial_size: [String; 2],
    fields: [TextBox; 17],
    active: usize,
    error: String,
}
#[derive(Clone, Copy)]
pub(super) enum Action {
    Select(usize),
    Cycle(usize, bool),
    Apply,
    Cancel,
}
impl Page {
    fn new(path: PathBuf, original: Header, unit: LengthUnit, mode: EditorMode) -> Self {
        let original_mm = std::array::from_fn(|idx| {
            original
                .value(idx + 2)
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
        });
        let initial_size = std::array::from_fn(|idx| match original_mm[idx] {
            Some(mm) => tool_options::shown(mm, unit),
            None => original.value(idx + 2),
        });
        let fields = std::array::from_fn(|i| {
            let text = if i == 2 || i == 3 {
                initial_size[i - 2].clone()
            } else {
                original.value(i)
            };
            TextBox::line(text)
        });
        Self {
            path,
            original,
            unit,
            mode,
            original_mm,
            initial_size,
            fields,
            active: 4,
            error: String::new(),
        }
    }
    fn visible(&self, i: usize) -> bool {
        let custom = self.fields[0].text == "User";
        match i {
            1 => !custom,
            2 | 3 => custom,
            _ => true,
        }
    }
    fn select(&mut self, i: usize) {
        self.active = i;
        let field = &mut self.fields[i];
        field.anchor = 0;
        field.caret = field.text.len();
    }
    fn changes(&self) -> Result<Vec<Sexpr>, String> {
        let mut out = vec![];
        let get = |i: usize| self.fields[i].text.as_str();
        if get(0) == "User" {
            let paper_was_user = self.original.value(0) == "User";
            let untouched = [
                get(2).trim() == self.initial_size[0].trim(),
                get(3).trim() == self.initial_size[1].trim(),
            ];
            if !paper_was_user || !untouched[0] || !untouched[1] {
                let mut sizes = [0.0; 2];
                let mut atoms = Vec::with_capacity(2);
                for idx in 0..2 {
                    let i = idx + 2;
                    let label = label_of(i, self.unit);
                    if untouched[idx]
                        && let Some(orig) = self.original_mm[idx]
                    {
                        check_page_mm_bounds(orig, label, self.unit, self.mode)?;
                        sizes[idx] = orig;
                        atoms.push(atom(&self.original.value(i)));
                    } else {
                        let v = parse_page_size(get(i), label, self.unit, self.mode)?;
                        sizes[idx] = v;
                        atoms.push(num(v));
                    }
                }
                let size_changed = (0..2).any(|idx| {
                    self.original_mm[idx]
                        .is_none_or(|orig| (sizes[idx] - orig).abs() >= 0.5e-6)
                });
                if !paper_was_user || size_changed {
                    let mut p = list("paper", [quote(get(0))]);
                    p.items_mut().extend(atoms);
                    out.push(p);
                }
            }
        } else if get(0) != self.original.value(0) || get(1) != self.original.value(1) {
            let mut p = list("paper", [quote(get(0))]);
            if get(1) == "Portrait" {
                p.items_mut().push(atom("portrait"))
            }
            out.push(p);
        }
        let mut block = self
            .original
            .block
            .clone()
            .unwrap_or_else(|| list("title_block", []));
        let mut changed = false;
        for i in 4..17 {
            if get(i) == self.original.value(i) {
                continue;
            }
            changed = true;
            let key = if i < 8 { KEYS[i - 4] } else { "comment" };
            let index = if i < 8 { 1 } else { 2 };
            let fields = block.items_mut();
            let pos = fields
                .iter()
                .position(|s| s.key() == key && (i < 8 || s.num(0) == Some((i - 7) as f64)));
            if let Some(pos) = pos {
                if get(i).is_empty() {
                    fields.remove(pos);
                } else if let Some(value) = fields[pos].items_mut().get_mut(index) {
                    *value = quote(get(i))
                } else {
                    return Err(format!("Malformed {}", LABELS[i]));
                }
            } else if !get(i).is_empty() {
                let v = quote(get(i));
                fields.push(if i < 8 {
                    list(key, [v])
                } else {
                    list(key, [num((i - 7) as f64), v])
                });
            }
        }
        if changed {
            out.push(block)
        }
        Ok(out)
    }
    fn apply(&self, doc: &mut Document) -> Result<bool, String> {
        let changes = self.changes()?;
        if changes.is_empty() {
            return Ok(false);
        }
        let _turn = doc.turn()?;
        if self.path != doc.path() || Header::read(doc)? != self.original {
            return Err("The page changed. Reopen Page Settings before applying.".into());
        }
        match doc.put_sections("Page settings", &changes) {
            Err(e) if e == "Blood section: invalid operation" => {
                return Err("Update the Blood engine to enable page edits.".into());
            }
            other => other?,
        }
        Ok(true)
    }
}

impl KicadBloodPane {
    pub(super) fn open_page(&mut self, cx: &mut Context<Self>) {
        let unit = self.ui.status_bar.unit();
        let mode = self.mode();
        let result = self.sheet().and_then(|sheet| {
            let doc = &mut sheet.doc;
            Ok(Page::new(doc.path().to_owned(), Header::read(doc)?, unit, mode))
        });
        match result {
            Ok(page) => self.page_settings = Some(page),
            Err(e) => self.message = Some(e),
        }
        cx.notify();
    }
    fn page_action(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(mut page) = self.page_settings.take() else {
            return;
        };
        page.error.clear();
        cx.notify();
        match action {
            Action::Cancel => {
                self.refocus = true;
                return;
            }
            Action::Apply => match self.sheet().and_then(|s| page.apply(&mut s.doc)) {
                Ok(changed) => {
                    self.refocus = true;
                    if changed {
                        let instance = (self.mode() == EditorMode::Schematic)
                            .then(|| self.hierarchy.active_path.clone());
                        if let Ok(s) = self.sheet() {
                            if let Some(path) = instance {
                                s.doc.mark_page_change(path);
                            }
                            s.shared.record(HUMAN_ACTOR_ID, "page settings", vec![]);
                        }
                        let result = self.refresh(self.mode());
                        self.say(result);
                        self.sync();
                    }
                    return;
                }
                Err(e) => page.error = e,
            },
            Action::Select(i) => page.select(i),
            Action::Cycle(i, back) => {
                let choices = if i == 0 {
                    FORMATS
                } else {
                    &["Landscape", "Portrait"]
                };
                let n = choices.len();
                let idx = choices
                    .iter()
                    .position(|v| *v == page.fields[i].text)
                    .unwrap_or(0);
                page.fields[i] =
                    TextBox::line(choices[(idx + if back { n - 1 } else { 1 }) % n].into());
                page.select(i);
            }
        }
        self.page_settings = Some(page);
    }
    pub(super) fn page_key(
        &mut self,
        key: &str,
        cmd: bool,
        shift: bool,
        typed: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self.page_settings.as_mut() else {
            return;
        };
        let i = page.active;
        let action = match key {
            "escape" => Action::Cancel,
            "enter" => Action::Apply,
            "tab" | "up" | "down" => {
                let mut j = i;
                loop {
                    j = (j + if key == "up" || (key == "tab" && shift) {
                        16
                    } else {
                        1
                    }) % 17;
                    if page.visible(j) {
                        break;
                    }
                }
                Action::Select(j)
            }
            "left" | "right" | "space" if i < 2 => Action::Cycle(i, key == "left"),
            _ => {
                if i >= 2 {
                    let field = &mut page.fields[i];
                    match field.key(key, cmd, shift, typed) {
                        Some(Clip::Copy(text)) => {
                            cx.write_to_clipboard(ClipboardItem::new_string(text))
                        }
                        Some(Clip::Paste) => {
                            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                                field.insert(&text)
                            }
                        }
                        None => {}
                    }
                    page.error.clear();
                }
                return;
            }
        };
        self.page_action(action, cx);
    }
}

pub(super) fn render(
    page: &Page,
    t: &Theme,
    cx: &mut Context<KicadBloodPane>,
) -> impl IntoElement + use<> {
    let click =
        |action| cx.listener(move |this, _: &MouseDownEvent, _, cx| this.page_action(action, cx));
    let mut rows = div()
        .id("page-fields")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px_3()
        .py_1();
    for i in 0..LABELS.len() {
        if !page.visible(i) {
            continue;
        }
        let label = label_of(i, page.unit);
        let field = &page.fields[i];
        let active = page.active == i;
        let mut row = div().flex().items_center().gap_2().h(px(30.)).child(
            div()
                .w(px(90.))
                .flex_shrink_0()
                .text_color(t.dim())
                .child(label),
        );
        if i < 2 {
            let arrow = |back: bool| {
                div()
                    .id(("page-choice", i * 2 + back as usize))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(28.))
                    .h(px(23.))
                    .bg(t.raise())
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover()))
                    .on_mouse_down(MouseButton::Left, click(Action::Cycle(i, back)))
                    .child(
                        icon(if back {
                            Icon::ChevronLeft
                        } else {
                            Icon::ChevronRight
                        })
                        .size(px(14.))
                        .text_color(t.text()),
                    )
            };
            row = row
                .child(arrow(true))
                .child(
                    div()
                        .id(("page-value", i))
                        .flex_1()
                        .text_center()
                        .text_color(if active { t.accent() } else { t.text() })
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, click(Action::Cycle(i, false)))
                        .child(field.text.clone()),
                )
                .child(arrow(false));
        } else {
            let content = if active && field.selected().is_empty() {
                let (a, b) = field.text.split_at(field.caret);
                format!("{a}│{b}")
            } else {
                field.text.clone()
            };
            let mut text = div()
                .id(("page-text", i))
                .min_w_0()
                .flex_1()
                .h(px(24.))
                .px_2()
                .flex()
                .items_center()
                .cursor_text()
                .bg(if active && !field.selected().is_empty() {
                    t.active()
                } else {
                    t.bg()
                })
                .border_1()
                .border_color(if active { t.accent() } else { t.line() })
                .on_mouse_down(MouseButton::Left, click(Action::Select(i)));
            if !field.text.is_empty() {
                text = text.tooltip(ui::tooltip(field.text.clone(), None, *t));
            }
            row = row.child(text.child(div().truncate().map(|d| if active { d.child(crate::ui::caret::text(content, field.caret)) } else { d.child(content) })));
        }
        rows = rows.child(row);
    }
    let button = |name: &'static str, action, primary: bool| {
        let fg = if primary { t.on_accent() } else { t.text() };
        div()
            .id(name)
            .cursor_pointer()
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .py_1()
            .bg(if primary { t.accent() } else { t.raise() })
            .text_color(fg)
            .on_mouse_down(MouseButton::Left, click(action))
            .child(
                icon(if primary { Icon::Check } else { Icon::Close })
                    .size(px(13.))
                    .text_color(fg),
            )
            .child(name)
    };
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .bg(t.overlay_backdrop())
        .child(
            div()
                .w(px(530.))
                .max_w(relative(0.96))
                .max_h(relative(0.94))
                .h(px(592.))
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
                        .p_3()
                        .bg(t.raise())
                        .child(icon(Icon::Sheet).size(px(16.)).text_color(t.accent()))
                        .child("Page Settings")
                        .child(
                            div().min_w_0().truncate().text_color(t.dim()).child(
                                page.path
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .into_owned(),
                            ),
                        ),
                )
                .child(rows)
                .when(!page.error.is_empty(), |d| {
                    d.child(div().px_3().text_color(t.warn()).child(page.error.clone()))
                })
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .items_center()
                        .gap_2()
                        .p_2()
                        .border_t_1()
                        .border_color(t.line())
                        .child(button("Cancel", Action::Cancel, false))
                        .child(button("Apply", Action::Apply, true)),
                ),
        )
}

#[cfg(test)]
mod tests {
    use crate::editors::sexpr;
    #[test]
    #[ignore = "KB_TEST_BOARD path to a board or schematic and a page-aware Blood engine"]
    fn page_settings_real_document() {
        let source = PathBuf::from(std::env::var_os("KB_TEST_BOARD").unwrap());
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join(source.file_name().unwrap());
        Document::open(&source).unwrap().save_as(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(before == std::fs::read(&source).unwrap());
        let mut doc = Document::open(&path).unwrap();
        let mut page = Page::new(
            path.clone(),
            Header::read(&mut doc).unwrap(),
            LengthUnit::Mm,
            EditorMode::Pcb,
        );
        page.fields[4].text = "Page Ω".into();
        page.fields[16].text = "Revision check".into();
        page.fields[0].text = "A5".into();
        assert!(page.apply(&mut doc).unwrap());
        doc.save().unwrap();
        let header = Header::read(&mut Document::open(&path).unwrap()).unwrap();
        assert_eq!(header, Header::read(&mut doc).unwrap());
        for i in [0, 4, 16] {
            assert_eq!(header.value(i), page.fields[i].text);
        }
        assert!(page.apply(&mut doc).is_err());
        doc.undo().unwrap();
        doc.save().unwrap();
        assert!(std::fs::read(&path).unwrap() == before);
        assert!(std::fs::read(&source).unwrap() == before);
    }

    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn preserves_unknown_fields_and_comment_numbers() {
        let original = Header {
            paper: Some(sexpr::parse(r#"(paper "A3" portrait)"#).unwrap()),
            block: Some(
                sexpr::parse(r#"(title_block (title "old") (comment 9 "keep") (extra x))"#)
                    .unwrap(),
            ),
        };
        let mut page = Page::new("demo".into(), original, LengthUnit::Mm, EditorMode::Pcb);
        assert!(page.changes().unwrap().is_empty());
        page.fields[4].text = "Ω \"Rev A\"".into();
        page.fields[9].text = "review".into();
        let changes = page.changes().unwrap();
        assert_eq!(changes.len(), 1);
        let b = sexpr::parse(&changes[0].compact()).unwrap();
        assert_eq!(b.get("title").unwrap().arg(0), page.fields[4].text);
        assert_eq!(b.get("extra").unwrap().arg(0), "x");
        assert_eq!(
            b.all("comment").map(|c| c.arg(0)).collect::<Vec<_>>(),
            ["9", "2"]
        );
    }
    #[test]
    fn new_block_and_custom_paper() {
        let mut p = Page::new(
            "demo".into(),
            Header {
                paper: None,
                block: None,
            },
            LengthUnit::Mm,
            EditorMode::Pcb,
        );
        p.fields[0].text = "User".into();
        p.fields[2].text = "NaN".into();
        assert!(p.changes().is_err());
        p.fields[2].text = "320".into();
        p.fields[6].text = "B".into();
        let sections = p.changes().unwrap();
        assert_eq!(sections[0].compact(), r#"(paper "User" 320 210)"#);
        assert_eq!(sections[1].get("rev").unwrap().arg(0), "B");
    }

    #[test]
    fn custom_paper_honors_mm_mil_in_and_preserves_untouched_awkward_sizes() {
        // Exact bounds in all three units:
        // - PCB: 25.4..=1219.2 mm (1000..=48000 mil, 1..=48 in)
        // - Schematic: 25.4..=3048 mm (1000..=120000 mil, 1..=120 in)
        // Rejecting 1 nm outside each bound.
        for unit in [LengthUnit::Mm, LengthUnit::Mil, LengthUnit::In] {
            let min_s = tool_options::shown(MIN_PAGE_MM, unit);
            let max_pcb_s = tool_options::shown(MAX_PCB_PAGE_MM, unit);
            let max_sch_s = tool_options::shown(MAX_SCH_PAGE_MM, unit);

            for mode in [EditorMode::Pcb, EditorMode::Schematic] {
                assert_eq!(parse_page_size(&min_s, "Width", unit, mode).unwrap(), 25.4);
                assert!(parse_page_size("25.399999mm", "Width", unit, mode).is_err());
                assert!(parse_page_size("", "Width", unit, mode).is_err());
                assert!(parse_page_size("junk", "Width", unit, mode).is_err());
            }

            // 1219.2 mm accepted on both; 1219.200001 mm refused on PCB, accepted on Schematic.
            assert_eq!(
                parse_page_size(&max_pcb_s, "Width", unit, EditorMode::Pcb).unwrap(),
                1219.2
            );
            assert_eq!(
                parse_page_size(&max_pcb_s, "Height", unit, EditorMode::Schematic).unwrap(),
                1219.2
            );
            assert!(parse_page_size("1219.200001mm", "Width", unit, EditorMode::Pcb).is_err());
            assert!(parse_page_size("1219.200001mm", "Height", unit, EditorMode::Pcb).is_err());
            assert_eq!(
                parse_page_size("1219.200001mm", "Width", unit, EditorMode::Schematic).unwrap(),
                1219.200001
            );
            assert_eq!(
                parse_page_size(&max_sch_s, "Width", unit, EditorMode::Schematic).unwrap(),
                3048.0
            );
            assert!(
                parse_page_size("3048.000001mm", "Width", unit, EditorMode::Schematic).is_err()
            );
        }
        assert_eq!(
            parse_page_size("10in + 1000mil", "Width", LengthUnit::Mil, EditorMode::Pcb).unwrap(),
            279.4
        );

        // Awkward User page sizes (including >6 decimal digits) stay unchanged when untouched in
        // mm/mil/in, and editing only Width preserves the exact original Height atom while still
        // enforcing bounds on an out-of-range untouched Height.
        for unit in [LengthUnit::Mm, LengthUnit::Mil, LengthUnit::In] {
            let original = Header {
                paper: Some(sexpr::parse(r#"(paper "User" 297.123457 210.6543214)"#).unwrap()),
                block: None,
            };
            let mut p = Page::new("demo".into(), original, unit, EditorMode::Pcb);
            assert!(p.changes().unwrap().is_empty());

            p.fields[2].text = match unit {
                LengthUnit::Mm => "254".into(),
                LengthUnit::Mil => "10000".into(),
                LengthUnit::In => "10".into(),
            };
            let sections = p.changes().unwrap();
            assert_eq!(sections.len(), 1);
            assert_eq!(sections[0].compact(), r#"(paper "User" 254 210.6543214)"#);

            for bad_h in ["10", "3049"] {
                let bad_orig = Header {
                    paper: Some(
                        sexpr::parse(&format!(r#"(paper "User" 297 {bad_h})"#)).unwrap(),
                    ),
                    block: None,
                };
                let mut bp = Page::new("demo".into(), bad_orig, unit, EditorMode::Schematic);
                assert!(bp.changes().unwrap().is_empty());
                bp.fields[2].text = "300mm".into();
                assert!(bp.changes().is_err());
            }
        }
    }
}

#[cfg(test)]
#[path = "project_window_tests.rs"]
mod project_window_tests;
