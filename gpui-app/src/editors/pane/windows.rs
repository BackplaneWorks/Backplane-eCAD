use super::tabs::Beside;
use super::*;
use crate::editors::split::{Apart, Group, Leaf, for_guest};

const NAME: &str = "Backplane-eCAD";

fn titled(name: &str, unsaved: bool) -> String {
    match (name.is_empty(), unsaved) {
        (true, _) => NAME.into(),
        (_, true) => format!("*{name} - {NAME}"),
        _ => format!("{name} - {NAME}"),
    }
}

/// All that one of the further windows shows: panes of the group, held by the group.
struct PaneWindow {
    group: Rc<Group>,
    apart: Rc<Apart>,
    title: String,
}
impl PaneWindow {
    fn new(group: Rc<Group>, apart: Rc<Apart>, cx: &mut Context<Self>) -> Self {
        if let Some(main) = group.main.upgrade() {
            cx.observe(&main, |_, _, cx| cx.notify()).detach();
        }
        Self { group, apart, title: String::new() }
    }
    /// Names the pane the person was in last here, or the first.
    fn name(&self, cx: &App) -> String {
        let leaves = self.apart.leaves();
        let id = |l: &Leaf| match l {
            Leaf::Main => None,
            Leaf::Editor(pane) => Some(pane.entity_id()),
            Leaf::Guest(guest) => Some(guest.id()),
        };
        let shown = leaves.iter().find(|l| id(l) == Some(self.group.active.get())).or(leaves.first());
        let (name, unsaved) = match shown {
            Some(Leaf::Editor(pane)) => {
                let bar = &pane.read(cx).ui.toolbar;
                (bar.project_title.clone(), bar.dirty)
            }
            Some(Leaf::Guest(guest)) => (guest.path(cx).file_name().unwrap_or_default().to_string_lossy().into_owned(), guest.unsaved(cx)),
            _ => Default::default(),
        };
        titled(&name, unsaved)
    }
}
impl Render for PaneWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.name(cx);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let Some(main) = self.group.main.upgrade() else { return gpui::Empty.into_any_element() };
        let (group, apart) = (self.group.clone(), self.apart.clone());
        main.update(cx, |pane, cx| {
            let theme = pane.theme;
            group.render_apart(&apart, &theme, cx).into_any_element()
        })
    }
}

/// On another screen than the main window where there is one.
fn options(group: &Group, cx: &mut App) -> gpui::WindowOptions {
    let here = group.home().and_then(|w| w.update(cx, |_, window, cx| window.display(cx).map(|d| d.id())).ok().flatten());
    let other = cx.displays().into_iter().map(|d| d.id()).find(|id| here.is_some() && Some(*id) != here);
    let bounds = Bounds::centered(other.or(here), size(px(1400.), px(900.)), cx);
    gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        display_id: other.or(here),
        titlebar: Some(gpui::TitlebarOptions { title: Some(NAME.into()), ..Default::default() }),
        ..Default::default()
    }
}
/// Opens a window of the group on the pane that `first` makes for it. Nothing in the group may be in use.
fn open(group: &Rc<Group>, first: impl FnOnce(&mut Window, &mut App) -> Leaf, cx: &mut App) -> Result<(), String> {
    let options = options(group, cx);
    let (mine, mut id) = (group.clone(), None);
    cx.open_window(options, |window, cx| {
        let leaf = first(window, cx);
        id = match &leaf {
            Leaf::Main => None,
            Leaf::Editor(pane) => Some(pane.entity_id()),
            Leaf::Guest(guest) => Some(guest.id()),
        };
        let apart = mine.add_window(window.window_handle(), leaf, cx);
        let (group, closing) = (Rc::downgrade(&mine), apart.clone());
        window.on_window_should_close(cx, move |_, cx| {
            if let Some(group) = group.upgrade().filter(|g| g.main.upgrade().is_some()) {
                group.close_window(&closing, cx);
                return false;
            }
            true
        });
        cx.new(|cx| PaneWindow::new(mine, apart, cx))
    })
    .map_err(|e| format!("Could not open a window: {e:#}"))?;
    if let Some(id) = id {
        group.raise(id, cx);
    }
    Ok(())
}

impl Group {
    /// The windows and what each shows, the main one first.
    fn windows_json(&self, cx: &App) -> Value {
        let pane = |leaf: &Leaf| {
            let editor = |pane: &KicadBloodPane| json!({"shows": match pane.mode() { EditorMode::Pcb => "board".into(), EditorMode::Schematic => "schematic".into(), EditorMode::Viewer3D => "3d".into(), other => format!("{other:?}").to_lowercase() }, "title": pane.ui.toolbar.project_title, "unsaved": pane.ui.toolbar.dirty});
            match leaf {
                Leaf::Main => self.main.upgrade().map_or(Value::Null, |p| editor(p.read(cx))),
                Leaf::Editor(p) => editor(p.read(cx)),
                Leaf::Guest(g) => json!({"shows": "file", "path": g.path(cx), "unsaved": g.unsaved(cx)}),
            }
        };
        let mut all = vec![json!({"main": true, "panes": self.leaves_at_home().iter().map(pane).collect::<Vec<_>>()})];
        all.extend(self.windows().iter().map(|w| json!({"main": false, "panes": w.leaves().iter().map(pane).collect::<Vec<_>>()})));
        all.extend(self.hosted().into_iter().map(|p| json!({"main": false, "host": true, "panes": [pane(&Leaf::Editor(p))]})));
        json!({"windows": all})
    }
}

impl KicadBloodPane {
    /// What the app names a window after this pane.
    pub fn window_title(&self) -> String {
        titled(&self.ui.toolbar.project_title, self.ui.toolbar.dirty)
    }
    /// Shows something in a window of its own. It shares its documents, their history and what is chosen with
    /// the other panes, as one beside them does.
    pub fn open_in_window(&mut self, what: Beside, cx: &mut Context<Self>) -> Result<(), String> {
        let (group, me) = (self.group.clone(), self.me.clone());
        let failed = move |result: Result<(), String>, cx: &mut App| {
            if result.is_err() {
                let _ = me.update(cx, |p, cx| {
                    p.say(result);
                    cx.notify();
                });
            }
        };
        let wanted = match what {
            Beside::File(path, _) if for_guest(&path) => {
                // Two views of one file would not see each other's changes.
                if let Some(open) = group.guests().iter().find(|g| crate::editors::multiboard_view::same_place(&g.path(cx), &path)) {
                    group.raise(open.id(), cx);
                    return Ok(());
                }
                let made = crate::editors::split::guest(&path, self.theme, self.ui.status_bar.unit(), cx);
                let guest = made.ok_or("This file has no view of its own")??;
                cx.defer(move |cx| {
                    let opened = open(&group, |_, _| Leaf::Guest(guest), cx);
                    failed(opened, cx);
                });
                return Ok(());
            }
            what => self.wanted_of(what, cx)?,
        };
        let new = self.new_pane(wanted, cx);
        cx.defer(move |cx| {
            let opened = open(&group, |window, cx| Leaf::Editor(new(window, cx, &|_, _, _| {})), cx);
            failed(opened, cx);
        });
        Ok(())
    }
    /// `window.list`, `window.open` (`path`, or `show`: "schematic", "board" or "3d", or neither for this document
    /// again) and `window.close` (`window`: its place in the list), for hosts and scripts. Each answers with the windows
    /// as they then are. A window with unsaved changes asks the person first and is still there in the answer.
    pub(super) fn route_window(&mut self, request: IpcEnvelope, cx: &mut Context<Self>) {
        let IpcCommand::Raw { cmd, params } = &request.command else { unreachable!() };
        let done = match cmd.as_str() {
            "window.list" => Ok(()),
            "window.open" => match (params["path"].as_str(), params["show"].as_str()) {
                (Some(path), _) => self.open_in_window(Beside::File(path.into(), None), cx),
                (None, Some("schematic")) => self.open_in_window(Beside::Partner(EditorMode::Schematic), cx),
                (None, Some("board")) => self.open_in_window(Beside::Partner(EditorMode::Pcb), cx),
                (None, Some("3d")) => self.open_in_window(Beside::Partner(EditorMode::Viewer3D), cx),
                (None, Some(other)) => Err(format!("window.open cannot show '{other}': schematic, board or 3d")),
                (None, None) => self.open_in_window(Beside::Same, cx),
            },
            "window.close" => {
                let at = params["window"].as_u64().unwrap_or(0) as usize;
                match at.checked_sub(1).and_then(|i| self.group.windows().get(i).cloned()) {
                    Some(apart) => {
                        self.group.close_window(&apart, cx);
                        Ok(())
                    }
                    None if at == 0 => Err("window.close needs 'window', and the main window (0) is not closed this way".into()),
                    None => match self.group.hosted().get(at - 1 - self.group.windows().len()) {
                        // Its host puts it back.
                        Some(hosted) => {
                            hosted.update(cx, |_, cx| cx.emit(super::tabs::Leaves));
                            Ok(())
                        }
                        None => Err(format!("There is no window {at}")),
                    },
                }
            }
            other => Err(format!("Unknown command '{other}'")),
        };
        if let Err(why) = done {
            return request.reply_err(why);
        }
        // Windows open and close once this pane is free: twice, as a closing one asks its panes in turn.
        let group = self.group.clone();
        cx.defer(move |cx| cx.defer(move |cx| cx.defer(move |cx| request.reply_ok(group.windows_json(cx)))));
    }
    /// Moves a view of another kind of file into a window of its own, or from there beside the main pane.
    pub(crate) fn move_guest(&mut self, id: EntityId, cx: &mut Context<Self>) {
        let group = self.group.clone();
        let Some(guest) = group.guests().into_iter().find(|g| g.id() == id) else { return };
        let me = self.me.clone();
        cx.defer(move |cx| {
            // A native 3D picture belongs to the window it is in.
            guest.hide(cx);
            if group.is_apart(id) {
                group.take(id, cx);
                group.restore_guest(group.main.entity_id(), false, guest, cx);
                return group.raise(id, cx);
            }
            let from = group.clone();
            let moved = open(
                &group,
                |_, cx| {
                    from.take(id, cx);
                    Leaf::Guest(guest)
                },
                cx,
            );
            if moved.is_err() {
                let _ = me.update(cx, |p, cx| {
                    p.say(moved);
                    cx.notify();
                });
            }
        });
    }
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
