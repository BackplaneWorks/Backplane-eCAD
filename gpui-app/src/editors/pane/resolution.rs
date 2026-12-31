//! KiCad's Clearance Resolution and Constraints Resolution: what limits two items, or one, and why.
//! What is not selected yet is clicked. The engine answers beside the window.
use super::origins::Waits;
use super::*;
use crate::engine::resolution::{Kind, Page};
use ui::{Icon, icon, tooltip};

/// What the next click is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wanted {
    pair: bool,
    first: Option<u64>,
}
impl Wanted {
    fn says(self) -> &'static str {
        match (self.pair, self.first) {
            (false, _) => "Select item for constraints resolution...",
            (true, None) => "Select first item for clearance resolution...",
            (true, Some(_)) => "Select second item for clearance resolution...",
        }
    }
    fn takes(self, kind: &str) -> bool {
        matches!(kind, "pad" | "via" | "track" | "zone" | "graphic" | "footprint") || !self.pair && kind == "text"
    }
}
/// Which of these, the best first, is meant: a footprint only where it has no copper.
fn meant(found: &[(u64, String)], wanted: Wanted) -> Option<u64> {
    let copper = found.iter().any(|(_, k)| matches!(k.as_str(), "pad" | "via" | "track" | "zone"));
    found.iter().find(|(_, k)| wanted.takes(k) && !(copper && k == "footprint")).map(|f| f.0)
}

pub(super) struct Report {
    pair: bool,
    title_override: Option<&'static str>,
    /// None while the engine works on it.
    found: Option<Result<Vec<Page>, String>>,
    /// Which question is awaited. The answer to one before it comes too late.
    asked: u64,
    page: usize,
    part: usize,
    copied: bool,
    scroll: ScrollHandle,
}
impl Report {
    pub(super) fn static_report(title: &'static str, pages: Vec<Page>) -> Self {
        Self {
            pair: false,
            title_override: Some(title),
            found: Some(Ok(pages)),
            asked: 0,
            page: 0,
            part: 0,
            copied: false,
            scroll: ScrollHandle::new(),
        }
    }
    fn title(&self) -> &'static str {
        if let Some(t) = self.title_override {
            return t;
        }
        if self.pair { "Clearance Resolution" } else { "Constraints Resolution" }
    }
    fn pages(&self) -> &[Page] {
        match &self.found {
            Some(Ok(pages)) => pages,
            _ => &[],
        }
    }
    fn turn(&mut self, page: usize, part: usize) {
        (self.page, self.part, self.copied) = (page, part, false);
        self.scroll.set_offset(point(px(0.), px(0.)));
    }
    /// Every page's title and text.
    #[cfg(test)]
    pub(super) fn page_texts(&self) -> Vec<(String, String)> {
        self.pages().iter().map(|p| (p.title.clone(), p.parts.iter().flat_map(|p| &p.lines).map(|(_, line)| format!("{line}\n")).collect())).collect()
    }
    /// The page shown, as plain text.
    pub(super) fn text(&self) -> Option<String> {
        let part = self.pages().get(self.page)?.parts.get(self.part)?;
        let lines = part.lines.iter().map(|(kind, line)| match kind {
            Kind::Gap => String::new(),
            Kind::Item => format!("  - {line}"),
            _ => line.clone(),
        });
        Some(lines.collect::<Vec<_>>().join("\n"))
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Command {
    Page(usize),
    Part(usize),
    Copy,
    Close,
}

impl KicadBloodPane {
    pub(super) fn open_resolution(&mut self, pair: bool, cx: &mut Context<Self>) -> Result<(), String> {
        if self.board()?.0.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        let sheet = self.board()?.0;
        let ids = sheet.doc.counted(&sheet.tools.ordered(), sheet.entered_group)?;
        let wanted = match (pair, &ids[..]) {
            (true, &[a, b]) => return self.ask_resolution(a, Some(b), cx),
            (false, &[a]) => return self.ask_resolution(a, None, cx),
            (false, &[_, ..]) => return Err("Select a single item for a constraints resolution report.".into()),
            (_, &[a]) => Wanted { pair, first: Some(a) },
            _ => Wanted { pair, first: None },
        };
        sheet.tools.set_mode(Mode::Select);
        self.begin_wait(Waits::Item(wanted));
        self.message = Some(wanted.says().into());
        Ok(())
    }
    /// The pointer moved or clicked at `raw`.
    pub(super) fn aim_item(&mut self, wanted: Wanted, raw: XY, click: bool, cx: &mut Context<Self>) -> Result<(), String> {
        let (sheet, filter) = self.board()?;
        let mut pick = sheet.picking(filter).1;
        let found = pick.hits_allowed(raw);
        if let Some(e) = pick.error.take() {
            return Err(e);
        }
        let found = found.into_iter().map(|id| Ok((id, sheet.doc.kind(id)?.0))).collect::<Result<Vec<_>, String>>()?;
        let item = meant(&found, wanted);
        let mut bright = vec![];
        for id in wanted.first.into_iter().chain(item) {
            if sheet.doc.is_group(id)? { bright.extend(sheet.doc.group_leaves(&[id])?) } else { bright.push(id) }
        }
        sheet.bright = bright;
        if !click {
            return Ok(());
        }
        sheet.tools.selection.clear();
        let Some(item) = item else { return Ok(()) };
        let wanted = Wanted { first: wanted.first.or(Some(item)), ..wanted };
        if wanted.pair && self.placing != Some(Waits::Item(wanted)) {
            self.placing = Some(Waits::Item(wanted));
            self.message = Some(wanted.says().into());
            return Ok(());
        }
        self.drop_origin();
        match wanted.first.filter(|_| wanted.pair) {
            Some(first) if first == item => Err("Select two different items for clearance resolution.".into()),
            Some(first) => self.ask_resolution(first, Some(item), cx),
            None => self.ask_resolution(item, None, cx),
        }
    }
    fn ask_resolution(&mut self, item: u64, other: Option<u64>, cx: &mut Context<Self>) -> Result<(), String> {
        let units = match self.ui.status_bar.unit() {
            LengthUnit::Mm => "mm",
            LengthUnit::Mil => "mils",
            LengthUnit::In => "in",
        };
        let sheet = self.board()?.0;
        let layer = sheet.tools.layer.clone();
        let question = sheet.doc.question(item, other, &layer, units)?;
        self.questions += 1;
        let asked = self.questions;
        self.resolution = Some(Report { pair: other.is_some(), title_override: None, found: None, asked, page: 0, part: 0, copied: false, scroll: ScrollHandle::new() });
        let answer = cx.background_executor().spawn(async move { question.answer() });
        cx.spawn(async move |this, cx| {
            let found = answer.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(r) = this.resolution.as_mut().filter(|r| r.asked == asked) {
                    r.found = Some(found);
                    cx.notify();
                }
            });
        }).detach();
        Ok(())
    }
    pub(super) fn resolution_key(&mut self, key: &str, cmd: bool, cx: &mut Context<Self>) {
        let Some(r) = self.resolution.as_ref() else { return };
        let (page, last) = (r.page, r.pages().len().saturating_sub(1));
        match key {
            "escape" | "enter" => self.resolution_command(Command::Close, cx),
            "c" if cmd => self.resolution_command(Command::Copy, cx),
            "left" if page > 0 => self.resolution_command(Command::Page(page - 1), cx),
            "right" if page < last => self.resolution_command(Command::Page(page + 1), cx),
            _ => {}
        }
    }
    fn resolution_command(&mut self, command: Command, cx: &mut Context<Self>) {
        cx.notify();
        let Some(r) = self.resolution.as_mut() else { return };
        match command {
            Command::Page(page) => r.turn(page, 0),
            Command::Part(part) => r.turn(r.page, part),
            Command::Copy => {
                if let Some(text) = r.text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    r.copied = true;
                }
            }
            Command::Close => {
                self.resolution = None;
                self.refocus = true;
            }
        }
    }
}

pub(super) fn render(r: &Report, t: &Theme, cx: &mut Context<KicadBloodPane>) -> impl IntoElement + use<> {
    let t = *t;
    let click = |command| cx.listener(move |this, _: &MouseDownEvent, _, cx| this.resolution_command(command, cx));
    let tab = |id: (&'static str, usize), label: &str, on: bool, command| {
        div().id(id).px_2().py_1().flex_shrink_0().whitespace_nowrap().cursor_pointer()
            .when(on, |d| d.bg(t.accent()).text_color(t.on_accent()))
            .when(!on, |d| d.text_color(t.text()).hover(move |h| h.bg(t.hover())))
            .on_mouse_down(MouseButton::Left, click(command))
            .child(SharedString::from(label.to_owned()))
    };
    let body = div().id("resolution-body").flex_1().min_h_0().overflow_y_scroll().track_scroll(&r.scroll).px_4().py_3();
    let body = match &r.found {
        None => body.child(div().text_color(t.dim()).child("Working it out…")),
        Some(Err(e)) => body.child(div().text_color(t.warn()).child(SharedString::from(e.clone()))),
        Some(Ok(pages)) => match pages.get(r.page).and_then(|p| p.parts.get(r.part)) {
            None => body.child(div().text_color(t.dim()).child("Nothing limits this item")),
            Some(part) => body.children(part.lines.iter().map(|(kind, line)| {
                let text = SharedString::from(line.clone());
                match kind {
                    Kind::Gap => div().h(px(9.)),
                    Kind::Head => div().pb_1().text_size(px(12.)).text_color(t.accent()).child(text),
                    Kind::Item => div().flex().gap_2().py(px(1.)).text_color(t.text())
                        .child(div().w(px(4.)).h(px(4.)).mt(px(6.)).ml_1().flex_shrink_0().bg(t.dim()))
                        .child(div().flex_1().min_w_0().child(text)),
                    Kind::Text => div().py(px(1.)).text_color(t.dim()).child(text),
                    Kind::Result => div().my_1().px_2().py_1().bg(t.raise()).border_l_2().border_color(t.accent()).text_color(t.text()).child(text),
                }
            })),
        },
    };
    let pages = r.pages();
    let parts = pages.get(r.page).map_or(&[][..], |p| &p.parts);
    let able = !pages.is_empty();
    let fg = if able { t.text() } else { t.faint() };
    let bar = |top: bool| div().flex().flex_shrink_0().items_center().gap_2().px_3().py_1p5().bg(t.raise()).border_color(t.line()).when(top, |d| d.border_b_1()).when(!top, |d| d.border_t_1());
    div().absolute().inset_0().p(px(28.)).flex().justify_center().items_center().occlude().bg(t.overlay_backdrop()).child(
        div().w(px(640.)).max_w_full().h(px(560.)).max_h_full().flex().flex_col().overflow_hidden().bg(t.panel()).border_1().border_color(t.rule()).text_size(px(11.))
            .child(bar(true)
                .child(icon(Icon::Rules).size(px(15.)).text_color(t.accent()))
                .child(div().flex_1().text_size(px(12.)).text_color(t.text()).child(r.title()))
                .child(div().id("resolution-close").p(px(3.)).cursor_pointer().hover(move |s| s.bg(t.hover())).tooltip(tooltip("Close", Some("Esc"), t))
                    .on_mouse_down(MouseButton::Left, click(Command::Close)).child(icon(Icon::Close).size(px(13.)).text_color(t.dim()))))
            .when(able, |d| d.child(div().flex().flex_wrap().flex_shrink_0().px_2().py_1().border_b_1().border_color(t.line())
                .children(pages.iter().enumerate().map(|(i, p)| tab(("resolution-page", i), &p.title, i == r.page, Command::Page(i))))))
            .when(parts.len() > 1, |d| d.child(div().flex().flex_wrap().flex_shrink_0().items_center().px_4().py_1().border_b_1().border_color(t.line())
                .child(div().pr_2().text_color(t.dim()).child("Layer"))
                .children(parts.iter().enumerate().map(|(i, p)| tab(("resolution-part", i), &p.name, i == r.part, Command::Part(i))))))
            .child(body)
            .child(bar(false)
                .child(div().flex_1().text_color(t.dim()).child(if r.copied { "Page copied" } else { "" }))
                .child(div().id("resolution-copy").h(px(24.)).px_2().gap_1().flex().items_center().text_color(fg)
                    .when(able, |d| d.cursor_pointer().hover(move |s| s.bg(t.hover())).on_mouse_down(MouseButton::Left, click(Command::Copy)))
                    .tooltip(tooltip("Copy this page", Some("Ctrl+C"), t))
                    .child(icon(Icon::Copy).size(px(13.)).text_color(fg)).child("Copy page"))),
    )
}

#[cfg(test)]
mod tests {
    use super::{Wanted, meant};
    use core::prelude::v1::test;

    #[test]
    fn a_click_takes_copper_before_the_footprint_and_texts_only_for_constraints() {
        let found = |kinds: &[&str]| kinds.iter().enumerate().map(|(i, k)| (i as u64, k.to_string())).collect::<Vec<_>>();
        let [one, two] = [false, true].map(|pair| Wanted { pair, first: None });
        assert_eq!(meant(&found(&["footprint", "pad"]), two), Some(1));
        assert_eq!(meant(&found(&["footprint", "graphic"]), two), Some(0));
        assert_eq!(meant(&found(&["text", "footprint"]), two), Some(1));
        assert_eq!(meant(&found(&["text", "footprint"]), one), Some(0));
        assert_eq!(meant(&found(&["dimension", "picture"]), one), None);
        // A footprint over copper that is not asked for is not meant either.
        assert_eq!(meant(&found(&["footprint", "zone"]), one), Some(1));
    }
    #[test]
    fn the_prompts_are_kicads() {
        let says = |pair, first| Wanted { pair, first }.says();
        assert!(says(true, None).starts_with("Select first item for clearance"));
        assert!(says(true, Some(1)).starts_with("Select second item for clearance"));
        assert!(says(false, None).starts_with("Select item for constraints"));
    }
}
