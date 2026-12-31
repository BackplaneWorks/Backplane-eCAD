//! How the EM Simulator looks: its tools, the setup at the side, the curves and the map, and the two forms.
use super::em_plot::{self, Chart, Map, S11, S12, S21, S22, Shown, copper_name};
use super::em_sim::{About, BACKENDS, Command, EmSim, Field, Form, Page, SCOPES, SIGNALS, SOLVER_FIELDS, Side, backend, device};
use super::tool_options;
use crate::engine::LengthUnit;
use crate::theme::Theme;
use crate::ui::icons::{Icon, icon, icon_button, tooltip};
use gpui::{prelude::*, *};

type Cx<'a> = Context<'a, EmSim>;

/// Something to press that runs `command`.
fn press(d: Stateful<Div>, command: Command, cx: &mut Cx) -> Stateful<Div> {
    d.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| this.command(command.clone(), window, cx)))
}
/// One of several choices beside each other.
fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool, dead: bool, command: Command, t: &Theme, cx: &mut Cx) -> Stateful<Div> {
    let d = div().id(id).flex_none().px_2().py(px(3.)).border_1().text_size(px(11.)).whitespace_nowrap()
        .border_color(if on { t.accent() } else { t.line() })
        .text_color(if dead { t.faint() } else if on { t.accent() } else { t.text() })
        .when(on, |d| d.bg(t.active()))
        .child(label.into());
    if dead { d } else { let hover = t.hover(); press(d.hover(move |s| s.bg(hover)), command, cx) }
}
fn tick(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool, color: Option<u32>, command: Command, t: &Theme, cx: &mut Cx) -> Stateful<Div> {
    let mark = div().flex().flex_none().items_center().justify_center().size(px(14.)).border_1()
        .border_color(if on { t.accent() } else { t.line() })
        .when(on, |d| d.child(icon(Icon::Check).size(px(11.)).text_color(t.accent())));
    let hover = t.hover();
    let d = div().id(id).flex().items_center().gap_2().px_1().py(px(2.)).text_size(px(11.)).text_color(t.text())
        .hover(move |s| s.bg(hover))
        .child(mark)
        .when_some(color, |d, c| d.child(div().flex_none().w(px(12.)).h(px(3.)).bg(rgb(c))))
        .child(label.into());
    press(d, command, cx)
}
fn head(text: &str, t: &Theme) -> Div {
    div().pt_2().pb_1().text_size(px(10.)).text_color(t.faint()).child(text.to_uppercase())
}
fn cell(text: impl Into<SharedString>, width: Option<f32>, right: bool) -> Div {
    div().px_1().overflow_hidden().whitespace_nowrap().text_ellipsis()
        .map(|d| match width { Some(w) => d.flex_none().w(px(w)), None => d.flex_1().min_w_0() })
        .when(right, |d| d.text_right())
        .child(text.into())
}
fn row(t: &Theme) -> Div {
    div().flex().items_center().py(px(2.)).text_size(px(11.)).text_color(t.text())
}
fn titles(all: &[(&'static str, Option<f32>, bool)], t: &Theme) -> Div {
    row(t).text_color(t.dim()).border_b_1().border_color(t.line()).children(all.iter().map(|(name, w, right)| cell(*name, *w, *right)))
}

impl EmSim {
    fn tools(&self, t: &Theme, cx: &mut Cx) -> impl IntoElement {
        let busy = self.is_running();
        let on = |id: &'static str, image, label: &'static str, key: &'static str, dead: bool, on: bool, command: Command, cx: &mut Cx| {
            let b = icon_button(id, image, label, key, on, t);
            if dead { b.opacity(0.35) } else { press(b, command, cx) }
        };
        let bar = || div().flex_none().w(px(1.)).h(px(18.)).mx_1().bg(t.line());
        let now = self.solver()["backend"].as_i64().unwrap_or(2);
        div().flex().flex_wrap().flex_none().items_center().gap(px(2.)).px_1().py(px(2.)).bg(t.panel()).border_b_1().border_color(t.line())
            .child(on("em-run", Icon::Play, "Run Simulation", "F5", busy, false, Command::Run, cx))
            .child(on("em-stop", Icon::Stop, "Stop Simulation", "Esc", !busy, false, Command::Stop, cx))
            .child(bar())
            .child(on("em-sync", Icon::Refresh, "Sync Board Selection", "", busy, false, Command::Sync, cx))
            .child(on("em-auto", Icon::Plug, "Auto Ports", "", busy, false, Command::AutoPorts, cx))
            .child(on("em-settings", Icon::Settings, "Solver & Mesh Settings", "", busy, false, Command::Settings, cx))
            .child(bar())
            .child(on("em-load", Icon::Open, "Open EM Setup", "Ctrl+O", busy, false, Command::Load, cx))
            .child(on("em-save", Icon::Save, "Save EM Setup", "Ctrl+S", false, false, Command::Save, cx))
            .child(on("em-xml", Icon::Export, "Export CSXCAD XML", "", false, false, Command::ExportXml, cx))
            .child(on("em-snp", Icon::Plot, "Export Touchstone (.sNp)", "", self.result.is_none(), false, Command::ExportTouchstone, cx))
            .child(bar())
            .child(on("em-side", Icon::PanelLeft, "Setup, Signals & Stackup", "", false, self.side_open, Command::SidePanel, cx))
            .child(on("em-console", Icon::PanelBottom, "Solver Console", "", false, self.console_open, Command::Console, cx))
            .child(bar())
            // The external program is only offered where the file has it already.
            .children(BACKENDS.iter().enumerate().filter(|(i, _)| *i < 3 || now == 3).map(|(i, name)| {
                chip(("em-backend", i), *name, now == i as i64, busy, Command::Backend(i as i64), t, cx).ml(px(2.))
            }).collect::<Vec<_>>())
    }
    fn badge(&self) -> (String, bool) {
        let s = self.solver();
        let Some(m) = &self.model else { return ("Compute: —".into(), false) };
        match s["backend"].as_i64() {
            Some(0) => ("Compute: CPU (Single-thread)".into(), false),
            Some(1) => {
                let n = s["cpu_threads"].as_u64().filter(|n| *n > 0).unwrap_or(crate::engine::ems::cores() as u64);
                (format!("Compute: CPU (Multi-thread, {n} threads)"), false)
            }
            Some(3) => ("Compute: External openEMS CLI — not run from here, the CPU takes its place".into(), true),
            _ => match m.cards.get((s["gpu_device_index"].as_u64().unwrap_or(0) as usize).min(m.cards.len().saturating_sub(1))) {
                Some(card) => (format!("Compute: GPU Accelerated — {}", card.label()), false),
                None => ("Compute: GPU (no device detected — CPU fallback)".into(), true),
            },
        }
    }

    fn side_panel(&self, t: &Theme, cx: &mut Cx) -> impl IntoElement {
        let tabs = [(Side::Setup, "Setup & Ports"), (Side::Signals, "Signals"), (Side::Stackup, "Stackup")].map(|(side, name)| {
            tab(name, name, self.side == side, Command::Side(side), t, cx)
        });
        let unit = self.unit(cx);
        let (at, body) = match self.side {
            Side::Setup => (0, self.setup_side(unit, t, cx).into_any_element()),
            Side::Signals => (1, self.signal_side(t, cx).into_any_element()),
            Side::Stackup => (2, self.stackup_side(unit, t).into_any_element()),
        };
        div().flex().flex_col().flex_none().w(px(348.)).h_full().bg(t.panel()).border_r_1().border_color(t.line())
            .child(div().flex().flex_none().border_b_1().border_color(t.line()).children(tabs))
            .child(div().id(("em-side-body", at)).flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scrolls[at]).px_2().pb_2().child(body))
    }
    fn setup_side(&self, unit: LengthUnit, t: &Theme, cx: &mut Cx) -> impl IntoElement {
        let (busy, scope) = (self.is_running(), self.scope());
        let about = match &self.model {
            Some(m) => {
                let zones = m.pours.len();
                let (x, y, z) = (m.xs.len(), m.ys.len(), m.layers_z);
                [format!("{} tracks, {} vias, {} pads, {zones} zones", m.tracks.len(), m.vias.len(), m.lands.len()), format!("Mesh: {x}x{y}x{z} ({} cells)", x * y * z)]
            }
            None => [if self.reading { "Reading the board..." } else { "No model" }.into(), String::new()],
        };
        let ports = self.ports();
        let small = |id: &'static str, label: &'static str, dead: bool, command: Command, cx: &mut Cx| chip(id, label, false, dead, command, t, cx);
        let pos_hdr = match unit {
            LengthUnit::Mm => "Pos (mm)",
            LengthUnit::Mil => "Pos (mil)",
            LengthUnit::In => "Pos (in)",
        };
        let fmt_pos = |v: f64| match unit {
            LengthUnit::Mm => format!("{v:.2}"),
            LengthUnit::Mil => format!("{:.1}", v / 0.0254),
            LengthUnit::In => format!("{:.3}", v / 25.4),
        };
        div().flex().flex_col()
            .child(head("Simulation scope", t))
            .child(div().flex().flex_wrap().gap_1().children(SCOPES.iter().enumerate().map(|(i, name)| {
                chip(("em-scope", i), *name, scope == i, busy, Command::Scope(i), t, cx)
            }).collect::<Vec<_>>()))
            .children(about.map(|line| div().pt_1().text_size(px(11.)).text_color(t.dim()).child(line)))
            .child(head("EM ports", t))
            .child(titles(&[("Port", None, false), ("Role", Some(38.), false), ("Layer", Some(48.), false), (pos_hdr, Some(126.), false), ("Z0", Some(34.), true)], t))
            .children(ports.iter().enumerate().map(|(i, p)| {
                let (on, hover) = (self.picked == Some(i), t.hover());
                row(t).id(("em-port", i)).cursor_pointer().border_l_2().border_color(if on { t.accent() } else { rgba(0) })
                    .when(on, |d| d.bg(t.active())).hover(move |s| s.bg(hover))
                    .child(cell(p.name.clone(), None, false))
                    .child(cell(if p.active { "TX" } else { "Load" }, Some(38.), false))
                    .child(cell(copper_name(p.signal), Some(48.), false))
                    .child(cell(format!("{}, {}", fmt_pos(p.x), fmt_pos(p.y)), Some(126.), false))
                    .child(cell(format!("{:.0}", p.ohm), Some(34.), true))
                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        this.command(if e.click_count() > 1 { Command::EditPort(i) } else { Command::Pick(i) }, window, cx);
                    }))
            }).collect::<Vec<_>>())
            .when(ports.is_empty(), |d| d.child(row(t).text_color(t.faint()).child("No ports. Choose tracks or pads on the board, then Sync.")))
            .child(div().flex().gap_1().pt_1()
                .child(small("em-port-add", "Add...", busy || self.model.is_none(), Command::AddPort, cx))
                .child(small("em-port-edit", "Edit...", busy || self.picked.is_none(), Command::EditPort(self.picked.unwrap_or(0)), cx))
                .child(small("em-port-remove", "Remove", busy || self.picked.is_none(), Command::RemovePort, cx))
                .child(small("em-port-auto", "Auto", busy, Command::AutoPorts, cx)))
            .child(head("Extracted PCB items", t))
            .child(titles(&[("Type", Some(42.), false), ("Item", None, false), ("Layer", Some(48.), false), ("Net", Some(76.), false)], t))
            .children(self.model.iter().flat_map(|m| &m.items).map(|i| {
                row(t).child(cell(i.kind.clone(), Some(42.), false)).child(cell(i.label.clone(), None, false))
                    .child(cell(i.layer.clone(), Some(48.), false)).child(cell(i.net.clone(), Some(76.), false).text_color(t.dim()))
            }))
    }
    fn signal_side(&self, t: &Theme, cx: &mut Cx) -> impl IntoElement {
        let colors = [Some(S11), Some(S21), Some(S12), Some(S22), Some(0x60c4ff), Some(0xff845c), Some(S21), None];
        let telemetry: Vec<String> = match &self.result {
            None => vec!["Run simulation to compute S-parameters, impedance, and GPU/CPU throughput.".into()],
            Some(r) => {
                let c = &self.curves;
                let mid = c.ghz.len() / 2;
                let at = |ys: Option<&Vec<f64>>| ys.and_then(|ys| ys.get(mid)).copied().unwrap_or(0.);
                let f = c.ghz[mid];
                let mut out = vec![
                    format!("Device: {}", device(r, self.model.as_deref())),
                    format!("Backend: {}{}", backend(r), if r.fallback { " (fallback)" } else { "" }),
                    format!("Mesh: {} x {} x {} ({} cells)", r.nx, r.ny, r.nz, r.cells()),
                    format!("Steps: {} ({:.1} ms, {:.1} MSamples/s)", r.steps, r.ms, r.speed()),
                    format!("S11 min: {:.2} dB | @ {f:.2} GHz: {:.2} dB", c.db[0].iter().copied().fold(f64::INFINITY, f64::min), at(c.db.first())),
                ];
                if r.ports > 1 {
                    out.push(format!("S21 @ {f:.2} GHz: {:.2} dB  |  S12: {:.2} dB", at(c.db.get(1)), at(c.db.get(2))));
                    out.push(format!("Reciprocity: max |S12-S21| = {:.4}", c.uneven));
                }
                out.push(format!("|Z11| @ {f:.2} GHz: {:.1} Ω", at(Some(&c.ohm[0]))));
                out
            }
        };
        div().flex().flex_col()
            .child(head("Visible signals", t))
            .children(SIGNALS.iter().enumerate().map(|(i, name)| tick(("em-signal", i), *name, self.signals[i], colors[i], Command::Signal(i), t, cx)).collect::<Vec<_>>())
            .child(head("Simulation telemetry", t))
            .children(telemetry.into_iter().map(|line| div().py(px(1.)).text_size(px(11.)).text_color(t.text()).child(line)))
    }
    fn stackup_side(&self, unit: LengthUnit, t: &Theme) -> impl IntoElement {
        let thick_hdr = match unit {
            LengthUnit::Mm => "Thick (mm)",
            LengthUnit::Mil => "Thick (mil)",
            LengthUnit::In => "Thick (in)",
        };
        div().flex().flex_col()
            .child(head("Stackup", t))
            .child(titles(&[("Layer", Some(56.), false), ("Material", None, false), (thick_hdr, Some(62.), true), ("εr", Some(38.), true), ("tanδ", Some(48.), true)], t))
            .children(self.model.iter().flat_map(|m| &m.sheets).map(|s| {
                let of = |text: String| if s.copper { "-".to_owned() } else { text };
                let thick = match unit {
                    LengthUnit::Mm => format!("{:.3}", s.thickness),
                    LengthUnit::Mil => format!("{:.2}", s.thickness / 0.0254),
                    LengthUnit::In => format!("{:.4}", s.thickness / 25.4),
                };
                row(t).child(cell(if s.copper { s.name.clone() } else { "Dielectric".into() }, Some(56.), false)).child(cell(s.material.clone(), None, false))
                    .child(cell(thick, Some(62.), true)).child(cell(of(format!("{:.2}", s.epsilon)), Some(38.), true)).child(cell(of(format!("{:.4}", s.loss)), Some(48.), true))
            }))
    }

    fn chart(&self, id: &'static str, chart: Chart, t: &Theme, cx: &mut Cx) -> impl IntoElement {
        let (curves, signals, theme) = (self.curves.clone(), self.signals, *t);
        let cursor = self.cursor.filter(|c| c.0 == chart).map(|c| c.1);
        let place = std::rc::Rc::new(std::cell::Cell::new(Bounds::default()));
        let seen = place.clone();
        div().id(id).flex_1().min_h_0().min_w_0().relative().cursor(CursorStyle::Crosshair)
            .child(canvas(move |b, _, _| place.set(b), move |b, _, window, cx| em_plot::draw_chart(chart, &curves, &signals, cursor, b, &theme, window, cx)).size_full())
            .when(self.result.is_none(), |d| {
                d.child(div().absolute().inset_0().flex().items_center().justify_center().text_size(px(12.)).text_color(t.faint()).child("Run the simulation (F5) to see the curves"))
            })
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                let inside = em_plot::inner(seen.get());
                let at = (e.position.x - inside.origin.x) / inside.size.width;
                let now = (this.result.is_some() && (0. ..=1.).contains(&at)).then_some((chart, at));
                if this.cursor != now && now.is_some() {
                    this.cursor = now;
                    cx.notify();
                }
            }))
    }
    /// What the curves are at the pointer, or in the middle before it was over them.
    fn reading(&self) -> String {
        let chart = match self.page { Page::Impedance => Chart::Impedance, Page::Time => Chart::Time, _ => Chart::S };
        let (chart, share) = self.cursor.unwrap_or((chart, 0.5));
        let xs = chart.xs(&self.curves);
        let (Some(a), Some(b)) = (xs.first(), xs.last()) else { return String::new() };
        // The middle point itself, as KiCad has it.
        let x = if self.cursor.is_none() { xs[xs.len() / 2] } else { a + f64::from(share) * (b - a) };
        chart.reading(&self.curves, x)
    }
    fn page(&self, t: &Theme, cx: &mut Cx) -> AnyElement {
        let whole = || div().flex().flex_col().size_full();
        match self.page {
            Page::S => whole().child(self.chart("em-chart-s", Chart::S, t, cx)).into_any_element(),
            Page::Impedance => whole().child(self.chart("em-chart-z", Chart::Impedance, t, cx)).child(self.chart("em-chart-phase", Chart::Phase, t, cx)).into_any_element(),
            Page::Time => whole().child(self.chart("em-chart-t", Chart::Time, t, cx)).into_any_element(),
            Page::Map => {
                let s = self.shown;
                let ticks: [(&'static str, bool, fn(&mut Shown) -> &mut bool); 5] = [
                    ("Graded Mesh", s.mesh, |s| &mut s.mesh), ("PCB Copper", s.copper, |s| &mut s.copper), ("|E(x,y)| Heatmap", s.field, |s| &mut s.field),
                    ("Ports", s.ports, |s| &mut s.ports), ("Log dB Scale", s.log, |s| &mut s.log),
                ];
                let (model, bands, theme, picked) = (self.model.clone(), self.bands.clone(), *t, self.picked);
                let fits = self.result.as_ref().zip(self.model.as_ref()).is_some_and(|(r, m)| (r.nx, r.ny) == (m.xs.len(), m.ys.len()));
                let scale = s.field && fits && !self.bands.is_empty();
                whole()
                    .child(div().flex().flex_wrap().flex_none().gap_2().px_1().py_1().children(ticks.map(|(name, on, which)| tick(name, name, on, None, Command::Show(which), t, cx))))
                    .child(div().flex_1().min_h_0().child(canvas(|_, _, _| {}, move |b, _, window, cx| {
                        let Some(model) = &model else { return };
                        let map = Map { model, field: (fits && !bands.is_empty()).then_some(&bands), shown: s, picked };
                        em_plot::draw_map(&map, b, &theme, window, cx);
                    }).size_full()))
                    .when(scale, |d| d.child(div().flex().flex_none().items_center().gap_2().px_2().py_1().text_size(px(10.)).text_color(t.dim())
                        .child(if s.log { "-40 dB" } else { "0" })
                        .child(div().flex().children((0..48).map(|i| div().w(px(4.)).h(px(8.)).bg(rgb(em_plot::heat(i as f32 / 47.))))))
                        .child(if s.log { "0 dB" } else { "peak" })
                        .child(format!(
                            "|E| at z = {}, port 1 driven",
                            tool_options::shown(self.result.as_ref().map_or(0., |r| r.field_z), self.unit(cx))
                        ))))
                    .into_any_element()
            }
            Page::Xml => {
                let text = self.model.as_ref().map_or(String::new(), |m| m.xml.clone());
                let lines: std::rc::Rc<Vec<SharedString>> = std::rc::Rc::new(text.lines().map(|l| l.to_owned().into()).collect());
                let color = t.text();
                whole()
                    .child(div().flex().flex_none().gap_1().px_1().py_1()
                        .child(chip("em-xml-copy", "Copy", false, lines.is_empty(), Command::CopyXml, t, cx))
                        .child(chip("em-xml-export", "Export...", false, lines.is_empty(), Command::ExportXml, t, cx)))
                    .child(uniform_list("em-xml-text", lines.len(), move |range, _, _| {
                        range.map(|i| div().px_2().h(px(15.)).text_size(px(11.)).text_color(color).whitespace_nowrap().child(lines[i].clone())).collect::<Vec<_>>()
                    }).flex_1())
                    .into_any_element()
            }
        }
    }

    fn form(&self, form: &Form, t: &Theme, cx: &mut Cx) -> impl IntoElement {
        let entry = |field: Field, cx: &mut Cx| {
            let on = form.active == Some(field);
            let (_, name, ..) = field.about();
            let unit = field.unit_label(form.unit);
            let (edit, drawn, theme, focus, view) = (form.edit.clone(), form.drawn.clone(), *t, self.focus.clone(), cx.entity());
            let place = form.drawn.clone();
            div().flex().items_center().justify_between().gap_2().py(px(2.))
                .child(div().text_size(px(11.)).text_color(t.dim()).child(name))
                .child(div().flex().flex_none().items_center().gap_1()
                    .child(div().id(("em-field", field as usize)).relative().w(px(130.)).px_2().py(px(3.)).bg(t.bg()).border_1().overflow_hidden().whitespace_nowrap().cursor_text()
                        .border_color(if on { t.accent() } else { t.line() }).text_size(px(11.)).text_color(t.text())
                        // While it is typed in, the text is drawn with its caret below. This keeps the height.
                        .child(if on || form.text(field).is_empty() { "\u{a0}".to_owned() } else { form.text(field).to_owned() })
                        .when(on, |d| d.child(canvas(|_, _, _| {}, move |b, _, window, cx| {
                            edit.draw_edit(b, &theme, &drawn, window, cx);
                            window.handle_input(&focus, ElementInputHandler::new(b, view), cx);
                        }).absolute().inset_0()))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            this.focus.focus(window);
                            let Some(form) = this.form.as_mut() else { return };
                            let under = place.borrow().as_ref().map(|(from, line)| line.closest_index_for_x(e.position.x - from.x));
                            match under.filter(|_| form.active == Some(field) && e.click_count == 1) {
                                Some(at) => { let at = at.min(form.edit.text.len()); form.edit.go(at, e.modifiers.shift) }
                                None => form.open(field),
                            }
                            cx.stop_propagation();
                            cx.notify();
                        })))
                    .child(div().w(px(28.)).text_size(px(10.)).text_color(t.faint()).child(unit)))
        };
        let choice = |key: &'static str, label: &'static str, now: i64, all: Vec<(i64, String)>, cx: &mut Cx| {
            div().flex().flex_col().gap_1().py(px(3.)).child(div().text_size(px(11.)).text_color(t.dim()).child(label))
                .child(div().flex().flex_wrap().gap_1().children(all.into_iter().map(|(n, name)| {
                    chip(SharedString::from(format!("em-{key}-{n}")), name, n == now, false, Command::Choose(key, n), t, cx)
                }).collect::<Vec<_>>()))
        };
        let (title, body) = match &form.about {
            About::Solver { solver, global } => {
                let n = |key: &str| solver[key].as_i64().unwrap_or(0);
                let names = |all: &[&str]| all.iter().zip(0..).map(|(name, i)| (i, name.to_string())).collect::<Vec<_>>();
                let mut backends = names(&BACKENDS);
                backends.retain(|b| b.0 < 3 || n("backend") == 3);
                let cards: Vec<_> = self.model.iter().flat_map(|m| &m.cards).zip(0..).map(|(c, i)| (i, c.label())).collect();
                let none = cards.is_empty();
                let card = n("gpu_device_index").clamp(0, (cards.len() as i64 - 1).max(0));
                let ticks = |all: &[(&'static str, &'static str)], cx: &mut Cx| all.iter().map(|(key, name)| tick(*key, *name, solver[*key] == true, None, Command::Tick(key), t, cx)).collect::<Vec<_>>();
                let mut fields: Vec<_> = SOLVER_FIELDS.iter().map(|f| Some(entry(*f, cx))).collect();
                let mut some = |range: std::ops::Range<usize>| fields[range].iter_mut().filter_map(Option::take).collect::<Vec<_>>();
                (super::em_sim::TITLE.to_owned() + " Settings", div().flex().flex_col()
                    .child(head("Compute acceleration (CPU / GPU)", t))
                    .child(choice("backend", "Compute backend", n("backend"), backends, cx))
                    .children(some(0..1))
                    .child(choice("gpu_device_index", "GPU compute device", card, cards, cx))
                    .when(none, |d| d.child(div().text_size(px(11.)).text_color(t.faint()).child("No OpenCL GPU detected")))
                    .children(ticks(&[("gpu_auto_fallback", "Fall back to CPU (Multi-thread) if the selected GPU is unavailable")], cx))
                    .child(head("FDTD solver", t))
                    .children(some(1..4))
                    .child(choice("excitation_type", "Excitation waveform", n("excitation_type"), names(&["Gaussian Pulse", "Sinusoidal CW", "Dirac Impulse"]), cx))
                    .child(choice("mesh_density", "Mesh density", n("mesh_density"), names(&["Coarse (λ/10)", "Medium (λ/20)", "Fine (λ/30)", "Custom cell size"]), cx))
                    .children(some(4..7))
                    .child(choice("boundary_type", "Boundary condition", n("boundary_type"), names(&["PML_8 (Absorbing)", "MUR (1st-order ABC)", "PEC (Electric Wall)", "PMC (Magnetic Wall)"]), cx))
                    .children(some(7..9))
                    .child(head("Simulation outputs", t))
                    .children(ticks(&[
                        ("output_sparameters", "Compute S-parameters & port impedance"), ("output_touchstone", "Enable Touchstone (.sNp) export"),
                        ("output_field_dump", "Record 2D E-field magnitude preview"), ("output_csxcad_xml", "Generate openEMS CSXCAD XML"),
                    ], cx))
                    .child(div().h(px(6.)))
                    .child(tick("em-global", "Also save as global KiCad Preferences (default: this board's .kicad_ems only)", *global, None, Command::Global, t, cx)))
            }
            About::Port { at, port } => {
                let layers = self.coppers();
                let layer = |signal: bool, label: &'static str, now: i64, cx: &mut Cx| {
                    div().flex().flex_col().gap_1().py(px(3.)).child(div().text_size(px(11.)).text_color(t.dim()).child(label))
                        .child(div().flex().flex_wrap().gap_1().children(layers.iter().map(|(n, name)| {
                            chip(SharedString::from(format!("em-layer-{signal}-{n}")), name.clone(), *n == now, false, Command::Layer(signal, *n), t, cx)
                        }).collect::<Vec<_>>()))
                };
                let kinds = div().flex().gap_1().py(px(3.))
                    .child(chip("em-lumped", "Lumped Port", !port.microstrip, false, Command::Kind(false), t, cx))
                    .child(chip("em-strip", "Microstrip Port", port.microstrip, false, Command::Kind(true), t, cx));
                (if at.is_some() { "Edit EM Port" } else { "Add EM Port" }.to_owned(), div().flex().flex_col()
                    .child(entry(Field::Name, cx))
                    .child(kinds)
                    .children([Field::X, Field::Y, Field::Width, Field::Length].map(|f| entry(f, cx)))
                    .child(layer(true, "Signal copper layer", port.signal, cx))
                    .child(layer(false, "Reference copper layer", port.reference, cx))
                    .child(entry(Field::Ohm, cx))
                    .child(tick("em-active", "Active excitation port (TX)", port.active, None, Command::Active, t, cx)))
            }
        };
        div().absolute().inset_0().occlude().flex().items_center().justify_center().bg(t.overlay_backdrop())
            .child(div().id("em-form").flex().flex_col().w(px(440.)).max_w_full().max_h_full().bg(t.raise()).border_1().border_color(t.line()).shadow_lg()
                .child(div().flex().flex_none().items_center().justify_between().px_3().py_2().border_b_1().border_color(t.line()).text_size(px(12.)).text_color(t.text())
                    .child(title)
                    .child(press(icon_button("em-form-close", Icon::Close, "Close", "Esc", false, t), Command::Cancel, cx)))
                .child(div().id("em-form-body").flex_1().min_h_0().overflow_y_scroll().px_3().py_2().child(body))
                .child(div().flex().flex_none().items_center().gap_2().px_3().py_2().border_t_1().border_color(t.line())
                    .child(div().flex_1().min_w_0().text_size(px(11.)).text_color(t.danger()).child(form.note.clone()))
                    .child(chip("em-form-cancel", "Cancel", false, false, Command::Cancel, t, cx))
                    .child(chip("em-form-ok", "OK", true, false, Command::Accept, t, cx))))
    }
}
fn tab(id: &'static str, label: &'static str, on: bool, command: Command, t: &Theme, cx: &mut Cx) -> Stateful<Div> {
    let hover = t.hover();
    press(div().id(id).px_2().py(px(5.)).text_size(px(11.)).whitespace_nowrap().border_b_2()
        .border_color(if on { t.accent() } else { rgba(0) }).text_color(if on { t.text() } else { t.dim() })
        .hover(move |s| s.bg(hover)).child(label), command, cx)
}

impl Render for EmSim {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme.clone();
        let (share, status) = self.progress();
        let (badge, warn) = self.badge();
        let pages = [(Page::S, "S-Parameters (dB)"), (Page::Impedance, "Impedance & Phase"), (Page::Time, "Time Domain"), (Page::Map, "Mesh & E-Field Preview"), (Page::Xml, "CSXCAD XML")]
            .map(|(page, name)| tab(name, name, self.page == page, Command::Page(page), t, cx));
        let read = if self.result.is_some() && !matches!(self.page, Page::Map | Page::Xml) { self.reading() } else { String::new() };
        div().size_full().relative().flex().flex_col().bg(t.bg()).track_focus(&self.focus).key_context("EmSim")
            .on_key_down(cx.listener(|this, e, window, cx| this.key(e, window, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, _| this.focus.focus(window)))
            .child(self.tools(t, cx))
            .child(div().flex().flex_1().min_h_0()
                .when(self.side_open, |d| d.child(self.side_panel(t, cx)))
                .child(div().flex().flex_col().flex_1().min_w_0().h_full()
                    .child(div().flex().flex_wrap().flex_none().bg(t.panel()).border_b_1().border_color(t.line()).children(pages))
                    .child(div().flex_1().min_h_0().child(self.page(t, cx)))
                    .when(!read.is_empty(), |d| d.child(div().flex_none().px_2().py_1().border_t_1().border_color(t.line()).text_size(px(11.)).text_color(t.text()).child(read)))))
            .when(self.console_open, |d| {
                d.child(div().id("em-log").flex_none().h(px(92.)).overflow_y_scroll().track_scroll(&self.scrolls[3]).px_2().py_1().bg(t.panel()).border_t_1().border_color(t.line())
                    .children(self.log.iter().map(|line| {
                        let color = if line.starts_with("ERROR") { t.danger() } else if line.starts_with("WARNING") { t.warn() } else { t.dim() };
                        div().text_size(px(11.)).text_color(color).child(line.clone())
                    })))
            })
            .child(div().flex().flex_none().items_center().gap_2().px_2().h(px(24.)).bg(t.panel()).border_t_1().border_color(t.line()).text_size(px(11.))
                .child(div().flex_none().w(px(120.)).h(px(6.)).bg(t.line()).child(div().h_full().w(relative(share.clamp(0., 1.))).bg(t.accent())))
                .child(div().id("em-status").flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(if self.wrong { t.danger() } else { t.text() })
                    .tooltip(tooltip(status.clone(), "", t)).child(status))
                .child(div().flex_none().max_w(relative(0.5)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(if warn { t.warn() } else { t.dim() }).child(badge)))
            .when_some(self.form.as_ref(), |d, form| d.child(self.form(form, t, cx)))
    }
}

impl EntityInputHandler for EmSim {
    fn text_for_range(&mut self, range: std::ops::Range<usize>, adjusted: &mut Option<std::ops::Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let (text, real) = self.form.as_ref()?.edit.text_for_utf16_range(range);
        *adjusted = Some(real);
        Some(text)
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        self.form.as_ref().filter(|f| f.active.is_some()).map(|f| f.edit.utf16_selection())
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        None
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}
    fn replace_text_in_range(&mut self, range: Option<std::ops::Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.typed(range, text, cx);
    }
    /// What is being composed is not in the text until it is done.
    fn replace_and_mark_text_in_range(&mut self, _: Option<std::ops::Range<usize>>, _: &str, _: Option<std::ops::Range<usize>>, _: &mut Window, _: &mut Context<Self>) {}
    fn bounds_for_range(&mut self, _: std::ops::Range<usize>, b: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        if let Some(form) = self.form.as_ref()
            && let Some((from, line)) = form.drawn.borrow().as_ref()
        {
            return Some(Bounds::new(point(from.x + line.x_for_index(form.edit.caret), from.y), size(px(1.), px(14.))));
        }
        Some(Bounds::new(b.origin, size(px(1.), b.size.height)))
    }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}
