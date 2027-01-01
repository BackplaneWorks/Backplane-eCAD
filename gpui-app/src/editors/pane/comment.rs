//! KiCad's "Comment to Backplane" key, the capability `comment-key-63`.
//!
//! An embedded KiCad posts key message 63 to its host's window. This pane is a view in the host's
//! own window, so the host hears an event instead, with what is selected and a picture of it:
//! `cx.subscribe(&pane, |host, pane, key: &CommentKey, cx| …)` on the pane it made, also when the
//! person is in another pane beside it. Without a subscriber the key does nothing. A text field
//! or a dialog keeps `;` for itself, so the host should not reserve it.
//!
//! The right-click menu on both canvases runs the same command as the key.
//! The standalone app is its own host (`ask_for_notes`). As in a standalone KiCad the key asks for
//! a note there, which goes to whoever polls the events socket.
use super::*;
use crate::nng::events::Frame;
use serde::Serialize;

/// KiCad's `COMMENT_KEY_INDEX`, which is never one of the host's reserved chords.
pub const COMMENT_KEY_INDEX: u32 = 63;
/// KiCad's `EMBED_COMMENT::MAX_ITEMS`.
const MOST: usize = 500;
/// Pixels on the long side of a picture, and how many pictures are kept.
const SIDE: f64 = 800.;
const KEPT: usize = 32;

/// What a comment is about, as in KiCad's `CommentSelection`, which `nng::comment`
/// answers with this and a picture.
/// Lengths are millimetres in the document, y down.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CommentKey {
    pub index: u32,
    pub document: PathBuf,
    /// The names of the sheets down to the one on screen, "main/Power/"; empty on a board.
    pub sheet_path: String,
    pub references: Vec<String>,
    /// "U3.4"
    pub pins: Vec<String>,
    pub nets: Vec<String>,
    /// In the order they were chosen, at most 500.
    pub items: Vec<CommentItem>,
    pub truncated: bool,
    /// Left, top, right, bottom of what is chosen; of the view when nothing is.
    pub bounds: Option<Rect>,
    pub empty_selection: bool,
    /// Only on the event: over the socket it is a file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<CommentPicture>,
}

/// What is chosen and a little around it, or the view, at most 800 pixels on a side.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CommentPicture {
    #[serde(skip)]
    pub png: Arc<[u8]>,
    /// What it shows in the document: left, top, right, bottom.
    pub area: Rect,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CommentItem {
    /// KiCad's class name: "FOOTPRINT", "PCB_TRACK", "SCH_LINE", …
    pub kind: String,
    pub id: String,
    /// Of the part, also for its pads, pins and fields.
    pub reference: String,
    pub pin: String,
    pub net: String,
    /// The first copper layer of a pad, via or zone, by the board's own name for it. Empty on a sheet.
    pub layer: String,
    pub value: String,
    /// The origin of a part, the start of a track, the centre of an arc.
    pub at: XY,
    pub bounds: Option<Rect>,
}

impl EventEmitter<CommentKey> for KicadBloodPane {}

/// A comment that waits for its note: what was chosen when the key was pressed.
#[derive(Clone, Debug)]
pub(super) struct Draft {
    key: CommentKey,
    scene: canvas::Scene,
    frame: Frame,
    socket: PathBuf,
}
impl PartialEq for Draft {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}
impl Draft {
    /// KiCad's `BackplaneCommentSummary`: up to four names, and how many items.
    pub(super) fn about(&self) -> String {
        let key = &self.key;
        if key.empty_selection {
            return "Nothing is selected: the comment is about the area in view".into();
        }
        let names: Vec<&str> = key.references.iter().chain(&key.pins).chain(&key.nets).map(String::as_str).collect();
        let items = match key.items.len() { 1 => "1 item".to_owned(), n => format!("{n} items") };
        if names.is_empty() {
            return format!("{items} selected");
        }
        let more = if names.len() > 4 { format!(" and {} more", names.len() - 4) } else { String::new() };
        format!("{}{more} ({items})", names[..names.len().min(4)].join(", "))
    }
}

fn once(list: &mut Vec<String>, name: &str) {
    if !name.is_empty() && !list.iter().any(|n| n == name) {
        list.push(name.to_owned());
    }
}

fn first_layer(all: &[String]) -> String {
    let first = all.iter().find(|l| l.ends_with(".Cu")).or(all.first()).map(String::as_str).unwrap_or_default();
    if matches!(first, "*.Cu" | "F&B.Cu") { "F.Cu".into() } else { first.to_owned() }
}

/// KiCad's `GetClass()` for what a file calls `key`.
fn class(key: &str, sort: &str, board: bool) -> &'static str {
    if board {
        match key {
            "footprint" => "FOOTPRINT",
            "pad" => "PAD",
            "segment" => "PCB_TRACK",
            "arc" => "PCB_ARC",
            "via" => "PCB_VIA",
            "zone" => "ZONE",
            "group" => "PCB_GROUP",
            "property" => "PCB_FIELD",
            "gr_text" | "fp_text" => "PCB_TEXT",
            "gr_text_box" | "fp_text_box" => "PCB_TEXTBOX",
            "table" => "PCB_TABLE",
            "image" => "PCB_REFERENCE_IMAGE",
            "barcode" => "BARCODE",
            "point" => "PCB_POINT",
            "target" => "PCB_TARGET",
            "dimension" => match sort {
                "orthogonal" => "PCB_DIM_ORTHOGONAL",
                "leader" => "PCB_DIM_LEADER",
                "center" => "PCB_DIM_CENTER",
                "radial" => "PCB_DIM_RADIAL",
                _ => "PCB_DIM_ALIGNED",
            },
            _ => "PCB_SHAPE",
        }
    } else {
        match key {
            "symbol" => "SCH_SYMBOL",
            "pin" => "SCH_PIN",
            "wire" | "bus" | "line" => "SCH_LINE",
            "junction" => "SCH_JUNCTION",
            "no_connect" => "SCH_NO_CONNECT",
            "bus_entry" => "SCH_BUS_WIRE_ENTRY",
            "label" => "SCH_LABEL",
            "global_label" => "SCH_GLOBALLABEL",
            "hierarchical_label" => "SCH_HIERLABEL",
            "netclass_flag" | "directive_label" => "SCH_DIRECTIVE_LABEL",
            "sheet" => "SCH_SHEET",
            "property" => "SCH_FIELD",
            "text" => "SCH_TEXT",
            "text_box" => "SCH_TEXTBOX",
            "table" => "SCH_TABLE",
            "image" => "SCH_BITMAP",
            "group" => "SCH_GROUP",
            _ => "SCH_SHAPE",
        }
    }
}

/// Precompute per-id bounds in one single O(scene_items) pass for `target_ids`, returning
/// `(full_bounds, non_text_bounds)` maps so callers never call `scene.bounds_of(&[id])` in a loop.
fn batch_item_bounds(
    scene: &canvas::Scene,
    target_ids: &HashSet<u64>,
) -> (HashMap<u64, Rect>, HashMap<u64, Rect>) {
    let mut full: HashMap<u64, Rect> = HashMap::with_capacity(target_ids.len());
    let mut non_text: HashMap<u64, Rect> = HashMap::new();
    if target_ids.is_empty() {
        return (full, non_text);
    }
    let grow = |map: &mut HashMap<u64, Rect>, id: u64, b: Rect| {
        map.entry(id)
            .and_modify(|a| {
                a[0] = a[0].min(b[0]);
                a[1] = a[1].min(b[1]);
                a[2] = a[2].max(b[2]);
                a[3] = a[3].max(b[3]);
            })
            .or_insert(b);
    };
    let boxes = scene.boxes();
    let has_piece = target_ids.iter().any(|id| crate::engine::is_piece(*id));
    let mut piece_by_idx: HashMap<usize, u64> = HashMap::new();
    if has_piece {
        for &(idx, pid) in scene.pieces.iter() {
            if target_ids.contains(&pid) {
                piece_by_idx.insert(idx as usize, pid);
            }
        }
    }
    for (i, it) in scene.items().iter().enumerate() {
        let b = boxes[i];
        if target_ids.contains(&it.id) {
            grow(&mut full, it.id, b);
            if !it.shape.is_text() {
                grow(&mut non_text, it.id, b);
            }
        }
        if has_piece && let Some(&pid) = piece_by_idx.get(&i) {
            grow(&mut full, pid, b);
            if !it.shape.is_text() {
                grow(&mut non_text, pid, b);
            }
        }
    }
    for &(cid, corners) in scene.cell_boxes.iter() {
        if target_ids.contains(&cid) {
            let mut r = [corners[0][0], corners[0][1], corners[0][0], corners[0][1]];
            for p in &corners[1..] {
                r[0] = r[0].min(p[0]);
                r[1] = r[1].min(p[1]);
                r[2] = r[2].max(p[0]);
                r[3] = r[3].max(p[1]);
            }
            grow(&mut full, cid, r);
        }
    }
    (full, non_text)
}

/// Without the net of what is on a sheet unless the names are `known`.
fn item(
    sheet: &mut Sheet,
    id: u64,
    board: bool,
    known: bool,
    full_bounds: &HashMap<u64, Rect>,
    non_text_bounds: &HashMap<u64, Rect>,
) -> Result<CommentItem, String> {
    let doc = &mut sheet.doc;
    let (kind, owner) = (doc.kind(id)?.0, doc.owner(id)?);
    let filed = doc.filed(id).unwrap_or_default();
    let of = |list: &[(String, String, bool)], name: &str| {
        list.iter().find(|p| p.0 == name).map(|p| p.1.clone()).unwrap_or_default()
    };
    let part = matches!(kind.as_str(), "footprint" | "symbol");
    let names = if part || owner != id { doc.properties_now(owner, false)? } else { vec![] };
    let reference = of(&names, "Reference");
    let is_pin = is_pad(id) || owner != id && kind == "pin";
    let class = match kind.as_str() {
        "pad" => "PAD",
        "pin" => "SCH_PIN",
        "sheet_pin" => "SCH_SHEET_PIN",
        _ => class(&filed.key, &filed.sort, board),
    };
    // KiCad leaves a footprint's texts out here.
    let bounds = if kind == "footprint" {
        non_text_bounds.get(&id).copied()
    } else {
        None
    };
    Ok(CommentItem {
        kind: class.into(),
        id: doc.uuid(id).unwrap_or_default(),
        pin: if is_pin { format!("{reference}.{}", doc.pin_name(id)?) } else { String::new() },
        net: if part || !known { String::new() } else { doc.class_net(id).ok().flatten().unwrap_or_default() },
        layer: if board { first_layer(&filed.layers) } else { String::new() },
        value: if part { of(&names, "Value") } else { String::new() },
        at: filed.at,
        bounds: bounds.or_else(|| full_bounds.get(&id).copied()),
        reference,
    })
}

/// The layers a board has names of its own for.
fn titles(sheet: &Sheet) -> HashMap<String, String> {
    let layers = sheet.doc.section("layers");
    layers.iter().flat_map(|l| l.items().iter().skip(1)).filter(|l| l.items().len() > 3).map(|l| (l.arg(0), l.arg(2))).collect()
}

fn push_unique(list: &mut Vec<String>, seen: &mut HashSet<String>, name: &str) {
    if !name.is_empty() && seen.insert(name.to_owned()) {
        list.push(name.to_owned());
    }
}

/// Fast name-only summary for the host events socket (`events::names`): never parses `doc.filed()`
/// or computes per-item `scene.bounds_of()`. Caps huge bulk selections so marquee-selecting an
/// entire HDI board completes in < 2 ms instead of blocking the UI thread.
pub(super) fn collect_names(sheet: &mut Sheet, known: bool) -> (crate::nng::events::Names, bool) {
    let _span = crate::profiler::scope("edit", "collect_names");
    let chosen = sheet.tools.ordered();
    let mut out = crate::nng::events::Names::default();
    if chosen.is_empty() {
        return (out, false);
    }
    let board = sheet.doc.path().extension().is_some_and(|e| e == "kicad_pcb");
    let mut seen_refs = HashSet::new();
    let mut seen_pins = HashSet::new();
    let mut seen_nets = HashSet::new();
    let mut left_out = false;
    let limit = if board { MOST } else { chosen.len() };
    for &id in chosen.iter().take(limit) {
        let Ok((kind, _)) = sheet.doc.kind(id) else { continue };
        let Ok(owner) = sheet.doc.owner(id) else { continue };
        let part = matches!(kind.as_str(), "footprint" | "symbol");
        let is_pin = is_pad(id) || owner != id && kind == "pin";
        if part || is_pin {
            if let Ok(props) = sheet.doc.properties_now(owner, false) {
                let reference = props.iter().find(|p| p.0 == "Reference").map(|p| p.1.as_str()).unwrap_or("");
                if part {
                    push_unique(&mut out.references, &mut seen_refs, reference);
                }
                if is_pin && let Ok(pin) = sheet.doc.pin_name(id) {
                    push_unique(&mut out.pins, &mut seen_pins, &format!("{reference}.{pin}"));
                }
            }
        }
        if !part {
            if known {
                if let Ok(Some(net)) = sheet.doc.class_net(id) {
                    push_unique(&mut out.nets, &mut seen_nets, &net);
                } else if !board && kind == "no_connect" && let Ok(filed) = sheet.doc.filed(id) {
                    let pin = sheet.doc.swappable().ok().and_then(|pins| {
                        pins.iter().find(|p| (p.at[0] - filed.at[0]).hypot(p.at[1] - filed.at[1]) < 1e-4)?.id
                    });
                    if let Some(net) = pin.and_then(|pin| sheet.doc.class_net(pin).ok().flatten()) {
                        push_unique(&mut out.nets, &mut seen_nets, &net);
                    }
                }
            } else if !board {
                left_out |= matches!(
                    kind.as_str(),
                    "wire" | "bus" | "junction" | "no_connect" | "bus_entry" | "label" | "global_label" | "hierarchical_label" | "netclass_flag" | "directive_label" | "pin" | "sheet_pin"
                );
            }
        }
    }
    (out, left_out)
}

/// What is chosen, and whether nets are left out because their names are not `known`.
pub(super) fn collect(sheet: &mut Sheet, known: bool) -> (CommentKey, bool) {
    let _span = crate::profiler::scope("edit", "comment_collect");
    let chosen = sheet.tools.ordered();
    let board = sheet.doc.path().extension().is_some_and(|e| e == "kicad_pcb");
    let titles = if board && !chosen.is_empty() { titles(sheet) } else { HashMap::new() };
    let mut key = CommentKey {
        index: COMMENT_KEY_INDEX,
        document: sheet.doc.path().to_owned(),
        bounds: sheet.scene.bounds_of(&chosen),
        empty_selection: chosen.is_empty(),
        ..Default::default()
    };
    let head_ids: HashSet<u64> = chosen.iter().take(MOST).copied().collect();
    let (full_bounds, non_text_bounds) = batch_item_bounds(&sheet.scene, &head_ids);
    let mut seen_refs = HashSet::new();
    let mut seen_pins = HashSet::new();
    let mut seen_nets = HashSet::new();
    let mut left_out = false;
    for id in chosen {
        if key.items.len() >= MOST {
            key.truncated = true;
            // Past MOST, skip expensive per-item `doc.filed()` + bounds; only collect summary names.
            let Ok((kind, _)) = sheet.doc.kind(id) else { continue };
            let Ok(owner) = sheet.doc.owner(id) else { continue };
            let part = matches!(kind.as_str(), "footprint" | "symbol");
            let is_pin = is_pad(id) || owner != id && kind == "pin";
            if (part || is_pin) && let Ok(props) = sheet.doc.properties_now(owner, false) {
                let reference = props.iter().find(|p| p.0 == "Reference").map(|p| p.1.as_str()).unwrap_or("");
                if part {
                    push_unique(&mut key.references, &mut seen_refs, reference);
                }
                if is_pin && let Ok(pin) = sheet.doc.pin_name(id) {
                    push_unique(&mut key.pins, &mut seen_pins, &format!("{reference}.{pin}"));
                }
            }
            if !part && known && let Ok(Some(net)) = sheet.doc.class_net(id) {
                push_unique(&mut key.nets, &mut seen_nets, &net);
            }
            continue;
        }
        // One that an agent just took away is nothing to comment on.
        let Ok(mut item) = item(sheet, id, board, known, &full_bounds, &non_text_bounds) else { continue };
        if let Some(title) = titles.get(&item.layer) { item.layer.clone_from(title) }
        left_out |= !known && matches!(item.kind.as_str(), "SCH_LINE" | "SCH_JUNCTION" | "SCH_NO_CONNECT" | "SCH_BUS_WIRE_ENTRY" | "SCH_LABEL" | "SCH_GLOBALLABEL" | "SCH_HIERLABEL" | "SCH_DIRECTIVE_LABEL" | "SCH_PIN" | "SCH_SHEET_PIN");
        if known && item.kind == "SCH_NO_CONNECT" && item.net.is_empty() {
            // Its net is that of the pin under it.
            let pin = sheet.doc.swappable().ok().and_then(|pins| pins.iter().find(|p| (p.at[0] - item.at[0]).hypot(p.at[1] - item.at[1]) < 1e-4)?.id);
            item.net = pin.and_then(|pin| sheet.doc.class_net(pin).ok().flatten()).unwrap_or_default();
        }
        if matches!(item.kind.as_str(), "FOOTPRINT" | "SCH_SYMBOL") {
            push_unique(&mut key.references, &mut seen_refs, &item.reference);
        }
        push_unique(&mut key.pins, &mut seen_pins, &item.pin);
        push_unique(&mut key.nets, &mut seen_nets, &item.net);
        key.items.push(item);
    }
    if key.empty_selection && let Some([w, h]) = sheet.view.size_px() {
        let ([x, y], scale) = sheet.view.camera();
        let (w, h) = (w / scale / 2., h / scale / 2.);
        key.bounds = Some([x - w, y - h, x + w, y + h]);
    }
    (key, left_out)
}

/// What a picture of `key` shows, and its size: a tenth more than what is chosen, at least 2 mm.
fn framed(key: &CommentKey) -> Option<(Rect, u32, u32)> {
    let [x, y, r, b] = key.bounds?;
    let more = if key.empty_selection { 0. } else { ((r - x).max(b - y) * 0.1).max(2.) };
    let [x, y, r, b] = [x - more, y - more, r + more, b + more];
    let scale = SIDE / (r - x).max(b - y);
    let side = |mm: f64| (mm * scale).round().clamp(1., SIDE) as u32;
    scale.is_finite().then(|| ([x, y, r, b], side(r - x), side(b - y)))
}

/// `drawn` in a file of its own, as the socket tells of it. As in KiCad a comment without one is still a comment.
fn kept(drawn: Option<CommentPicture>, socket: &Path) -> Option<Value> {
    let (drawn, path) = (drawn?, new_picture(socket).ok()?);
    std::fs::write(&path, &drawn.png).ok()?;
    Some(json!({"path": path, "area": drawn.area, "width": drawn.width, "height": drawn.height}))
}

fn draw(scene: &canvas::Scene, key: &CommentKey) -> Option<CommentPicture> {
    let (area, width, height) = framed(key)?;
    let camera = ([(area[0] + area[2]) / 2., (area[1] + area[3]) / 2.], f64::from(width.max(height)) / (area[2] - area[0]).max(area[3] - area[1]));
    let png = canvas::capture_png(scene, camera, width, height).ok()?.into();
    Some(CommentPicture { png, area, width, height })
}

/// A new file beside the socket, as KiCad names them. The oldest go when there are more than `KEPT`.
fn new_picture(socket: &Path) -> std::io::Result<PathBuf> {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::path::absolute(socket)?.with_file_name("backplane-comments");
    let mut make = std::fs::DirBuilder::new();
    make.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
    make.create(&dir)?;
    let ours = |name: &str| name.starts_with("comment-") && name.ends_with(".png");
    let mut had: Vec<_> = std::fs::read_dir(&dir)?.flatten()
        .filter(|e| e.file_name().to_str().is_some_and(ours) && e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    had.sort_by(|a, b| b.cmp(a));
    for (_, old) in had.iter().skip(KEPT - 1) {
        let _ = std::fs::remove_file(old);
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    Ok(dir.join(format!("comment-{}-{now}-{n}.png", std::process::id())))
}

/// "main/Power/Buck/": the file of the root, and the names of the sheets below it.
fn sheet_path(nav: &HierarchyNavState) -> String {
    let (Some(tree), Some(node)) = (&nav.tree, nav.active_node()) else { return String::new() };
    let above = |n: &&crate::editors::schematic_hierarchy::SheetNode| node.instance_path.strip_prefix(&n.instance_path).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    let mut chain: Vec<_> = tree.nodes.iter().filter(|n| n.depth > 0 || n.instance_path != "/").filter(above).collect();
    chain.sort_by_key(|n| n.depth);
    let root = chain.first().filter(|n| n.depth == 0).map_or(&tree.root_file, |n| &n.file);
    let root = root.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    chain.iter().filter(|n| n.depth > 0).fold(root + "/", |path, n| path + &n.name + "/")
}

/// Leave a right drag to the pan tool, allowing a little movement on a click.
pub(super) fn is_click(start: Point<Pixels>, end: Point<Pixels>) -> bool {
    let delta = end - start;
    f32::from(delta.x).hypot(f32::from(delta.y)) < 4.
}

impl KicadBloodPane {
    pub(super) fn comments_available(&self, cx: &App) -> bool {
        !self.group.notes.get() || self.of_main(cx, |main| main.ipc.socket_path().is_some()) == Some(true)
    }

    /// Pick only after a right click is distinguished from a pan. A click on
    /// empty space or on a member of the selection keeps the whole selection.
    pub(super) fn select_for_comment(&mut self, at: Point<Pixels>) {
        let Ok((sheet, filter)) = self.picked() else { return };
        let raw = sheet.view.pointer(at);
        let (tools, mut pick) = sheet.picking(filter);
        let Some(hit) = pick.hit(raw) else { return };
        if tools.selection.contains(&hit)
            || pick.doc.owner(hit).is_ok_and(|id| tools.selection.contains(&id))
        {
            return;
        }
        let ids = pick.whole(vec![hit]);
        if pick.error.is_some() || ids.is_empty() || ids.iter().any(|id| tools.selection.contains(id)) {
            return;
        }
        tools.choose(&ids);
        sheet.children.clear();
        self.sync();
    }

    pub(super) fn comment_menu(&self, at: Point<Pixels>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = self.theme;
        let item = div().id("comment-selection").occlude().cursor_pointer()
            .bg(theme.raise()).border_1().border_color(theme.rule()).px_3().py_2()
            .text_color(theme.text()).hover(|s| s.bg(theme.hover()))
            .child("Comment to Backplane…")
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.comment_menu = None;
                cx.notify();
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                this.comment_menu = None;
                this.run(Command::Comment, window, cx);
            }));
        deferred(anchored().position(at).snap_to_window().child(item)).with_priority(1)
    }

    /// And whether it is without nets whose names are being looked up.
    fn comment(&mut self, mode: EditorMode, cx: &mut Context<Self>) -> Result<(CommentKey, bool), String> {
        let path = if mode == EditorMode::Schematic { sheet_path(&self.hierarchy) } else { String::new() };
        let sheet = self.sheets.get_mut(&mode).ok_or_else(|| format!("No {} is open", mode.label()))?;
        let known = sheet.doc.nets_wanted().is_none();
        let (key, left_out) = collect(sheet, known);
        let waits = left_out && !self.sheet_names_known(cx) && self.looking_up();
        Ok((CommentKey { sheet_path: path, ..key }, waits))
    }

    /// Something of the main pane, which has the socket.
    fn of_main<T>(&self, cx: &App, of: impl FnOnce(&Self) -> T) -> Option<T> {
        if self.group.main.entity_id() == self.id() { Some(of(self)) } else { self.group.main.upgrade().map(|p| of(p.read(cx))) }
    }
    fn comment_frame(&mut self, mode: EditorMode, cx: &App) -> Frame {
        let kind = if mode == EditorMode::Schematic { 2 } else { 1 };
        self.frames(cx).into_iter().find(|f| f.kind == kind).unwrap_or_default()
    }

    /// `CommentSelection`. `Ok({"status": …})` is a refusal by KiCad's `ApiStatusCode`.
    pub(super) fn route_comment(&mut self, request: IpcEnvelope, window: &mut Window, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let mode = if params["kind"] == 2 { EditorMode::Schematic } else { EditorMode::Pcb };
        let socket = self.of_main(cx, |main| main.ipc.socket_path().map(Path::to_owned)).flatten();
        match self.pane_with(mode, cx) {
            None => request.reply_ok(json!({"status": 5, "error": ""})),
            Some(None) => self.answer_comment(request, mode, socket, cx),
            Some(Some(peer)) => window.defer(cx, move |_, cx| peer.update(cx, |p, cx| p.answer_comment(request, mode, socket, cx))),
        }
    }

    fn answer_comment(&mut self, request: IpcEnvelope, mode: EditorMode, socket: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.overlaid() {
            return request.reply_ok(json!({"status": 7, "error": actions::OCCUPIED}));
        }
        let key = match self.comment(mode, cx) {
            Ok((_, true)) => {
                return cx.spawn(async move |this, cx| {
                    while this.update(cx, |p, _| p.looking_up()).unwrap_or(false) {
                        cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
                    }
                    let _ = this.update(cx, |p, cx| p.answer_comment(request, mode, socket, cx));
                }).detach();
            }
            Ok((key, _)) => key,
            Err(e) => return request.reply_err(e),
        };
        let frame = self.comment_frame(mode, cx);
        let (scene, pane) = (self.sheets[&mode].scene.clone(), self.events.pane());
        cx.background_executor().spawn(async move {
            let picture = socket.and_then(|socket| kept(draw(&scene, &key), &socket));
            request.reply_ok(json!({"status": 0, "comment": key, "picture": picture, "frame": frame, "pane": pane}));
        }).detach();
    }

    /// The key itself, on the board or a sheet.
    pub(super) fn comment_key(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let mode = self.mode();
        let (mut key, waits) = self.comment(mode, cx)?;
        if waits && self.after_names(live_probe::Later::Comment) {
            return Ok(());
        }
        let scene = self.sheets[&mode].scene.clone();
        if self.group.notes.get() {
            let Some(socket) = self.of_main(cx, |main| main.ipc.socket_path().map(Path::to_owned)).flatten() else {
                return Err("Comments go to Backplane, which is not connected".into());
            };
            let frame = self.comment_frame(mode, cx);
            self.ask(Ask::Comment(Box::new(Draft { key, scene, frame, socket })), "");
            return Ok(());
        }
        // The host knows only the pane it made.
        let main = self.group.main.clone();
        let drawn = cx.background_executor().spawn(async move {
            key.picture = draw(&scene, &key);
            key
        });
        cx.spawn(async move |_, cx| {
            let key = drawn.await;
            let _ = main.update(cx, |_, cx| cx.emit(key));
        }).detach();
        Ok(())
    }

    /// For the standalone app: no host opens a window of its own for the comment key.
    pub fn ask_for_notes(&self) {
        self.group.notes.set(true);
    }
    pub(super) fn send_comment(&mut self, draft: Draft, note: String, cx: &mut Context<Self>) -> Result<(), String> {
        let queue = self.of_main(cx, |main| main.ipc.events()).ok_or("The editor with the socket is closed")?;
        self.message = Some("Comment sent".into());
        // Drawing takes a while, and the person may go to another pane.
        let pane = self.events.pane();
        cx.background_executor().spawn(async move {
            let picture = kept(draw(&draft.scene, &draft.key), &draft.socket);
            crate::nng::comment::tell(&queue, pane, &draft.frame, &note, &json!(draft.key), &json!(picture));
        }).detach();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn a_right_click_allows_a_little_motion_before_panning() {
        let start = point(px(25.), px(30.));
        assert!(is_click(start, start));
        assert!(is_click(start, point(px(23.), px(31.))));
        assert!(!is_click(start, point(px(25.), px(34.))));
        assert!(!is_click(start, point(px(28.), px(27.))));
    }

    #[test]
    fn selected_geometry_survives_the_event_and_socket_png() {
        let tmp = tempfile::tempdir().unwrap();
        let key = CommentKey { bounds: Some([0., 0., 8., 4.]), ..Default::default() };
        for shape in [
            canvas::Shape::Rect([4., 2.], [4., 2.], 0., 0.),
            canvas::Shape::Line([0., 2.], [8., 2.], 0.25),
        ] {
            let mut scene = canvas::Scene::new(vec![canvas::Item { id: 42, layer: 0, color: 0xff0000ff, shape }]);
            scene.selected.insert(42);
            let picture = draw(&scene, &key).unwrap();
            let saved = kept(Some(picture.clone()), &tmp.path().join("api.sock")).unwrap();
            let bytes = std::fs::read(saved["path"].as_str().unwrap()).unwrap();
            assert_eq!(bytes.as_slice(), picture.png.as_ref());
            let png = image::load_from_memory(&bytes).unwrap().to_rgb8();
            assert_eq!(png.get_pixel(400, 266).0, [255, 226, 106]);
            assert_ne!(png.get_pixel(400, 30), png.get_pixel(400, 266));
        }
    }

    #[test]
    fn names_are_kept_once_and_in_order() {
        let mut list = vec![];
        for name in ["U3", "", "R1", "U3"] { once(&mut list, name); }
        assert_eq!(list, ["U3", "R1"]);
    }

    #[test]
    fn an_item_on_many_layers_goes_by_its_first_copper() {
        for (named, first) in [(&["F.Mask", "B.Cu"][..], "B.Cu"), (&["*.Cu", "*.Mask"], "F.Cu"), (&["Edge.Cuts"], "Edge.Cuts"), (&[], "")] {
            assert_eq!(first_layer(&named.iter().map(|l| l.to_string()).collect::<Vec<_>>()), first);
        }
    }

    #[test]
    fn a_picture_shows_a_little_more_than_what_is_chosen() {
        let key = |bounds, empty_selection| CommentKey { bounds: Some(bounds), empty_selection, ..Default::default() };
        assert_eq!(framed(&key([10., 10., 110., 60.], false)), Some(([0., 0., 120., 70.], 800, 467)));
        assert_eq!(framed(&key([5., 5., 5., 5.], false)), Some(([3., 3., 7., 7.], 800, 800)));
        assert_eq!(framed(&key([0., 0., 40., 80.], true)), Some(([0., 0., 40., 80.], 400, 800)));
        assert_eq!(framed(&key([0.; 4], true)), None);
        assert_eq!(framed(&CommentKey::default()), None);
    }

    #[test]
    fn a_note_is_asked_for_with_what_it_is_about() {
        let about = |references: &[&str], nets: &[&str], items: usize| {
            let [references, nets] = [references, nets].map(|all| all.iter().map(|n| n.to_string()).collect());
            let key = CommentKey { references, nets, items: vec![CommentItem::default(); items], empty_selection: items == 0, ..Default::default() };
            Draft { key, scene: canvas::Scene::new(vec![]), frame: Frame::default(), socket: PathBuf::new() }.about()
        };
        assert_eq!(about(&["R1"], &[], 1), "R1 (1 item)");
        assert_eq!(about(&["R1", "R2", "R3"], &["GND", "VCC", "A"], 9), "R1, R2, R3, GND and 2 more (9 items)");
        assert_eq!(about(&[], &[], 2), "2 items selected");
        assert_eq!(about(&[], &[], 0), "Nothing is selected: the comment is about the area in view");
    }

    #[test]
    fn the_picture_of_an_event_shows_its_area() {
        let item = canvas::Item { id: 1, layer: 0, color: 0xff00ffff, shape: canvas::Shape::Rect([20., 10.], [20., 10.], 0., 0.) };
        let scene = canvas::Scene::new(vec![item]);
        let mut key = CommentKey { bounds: Some([10., 5., 30., 15.]), ..Default::default() };
        key.picture = draw(&scene, &key);
        let shown = key.picture.as_ref().unwrap();
        assert_eq!((shown.area, shown.width, shown.height), ([8., 3., 32., 17.], 800, 467));
        let png = image::load_from_memory(&shown.png).unwrap().to_rgb8();
        assert_eq!(png.dimensions(), (800, 467));
        // 2 mm of the board lie around the item.
        assert_eq!([(60, 233), (72, 233), (400, 60), (400, 72)].map(|(x, y)| png.get_pixel(x, y).0 == [255, 0, 255]), [false, true, false, true]);
        assert_eq!(json!(key)["picture"], json!({"area": [8., 3., 32., 17.], "width": 800, "height": 467}));
        assert!(draw(&scene, &CommentKey::default()).is_none());
    }

    #[test]
    fn the_newest_pictures_are_kept_and_other_files_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("api.sock");
        let dir = tmp.path().join("backplane-comments");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("notes.png"), "").unwrap();
        let made: Vec<_> = (0..40).map(|i| {
            let path = new_picture(&socket).unwrap();
            let file = std::fs::File::create(&path).unwrap();
            file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(i)).unwrap();
            path
        }).collect();
        assert_eq!(made.iter().filter(|p| p.exists()).count(), KEPT);
        assert!(made[8..].iter().all(|p| p.exists()) && dir.join("notes.png").exists());
    }

    #[test]
    fn a_sheet_goes_by_the_names_above_it() {
        assert_eq!(sheet_path(&HierarchyNavState::default()), "");
        let tmp = tempfile::tempdir().unwrap();
        let sheet = |id: u32, name: &str, file: &str| format!(r#"(sheet (at 10 10) (size 10 10) (uuid "00000000-0000-0000-0000-00000000000{id}") (property "Sheetname" "{name}" (at 0 0 0)) (property "Sheetfile" "{file}" (at 0 0 0)))"#);
        let write = |name: &str, id: u32, inside: String| std::fs::write(tmp.path().join(name), format!(r#"(kicad_sch (version 20250114) (generator "eeschema") (uuid "00000000-0000-0000-0000-0000000000{id}") {inside})"#)).unwrap();
        write("main.kicad_sch", 10, sheet(1, "Power", "power.kicad_sch"));
        write("power.kicad_sch", 11, sheet(2, "Buck", "buck.kicad_sch"));
        write("buck.kicad_sch", 12, String::new());
        let mut nav = HierarchyNavState::default();
        nav.load_root(&tmp.path().join("main.kicad_sch")).unwrap();
        assert_eq!(sheet_path(&nav), "main/");
        nav.sync_open_file(&tmp.path().join("buck.kicad_sch"));
        assert_eq!(sheet_path(&nav), "main/Power/Buck/");
    }

    #[test]
    #[ignore = "KICAD_PROBE_BOARD with parts and connected pads, and KICAD_BLOOD_LIB"]
    fn a_comment_says_what_is_chosen() {
        let mut pcb = Sheet::new(Sheet::load(Path::new(&std::env::var("KICAD_PROBE_BOARD").unwrap()), None).unwrap());
        let none = collect(&mut pcb, true).0;
        assert!(none.empty_selection && none.items.is_empty() && none.references.is_empty());
        let pads: Vec<u64> = pcb.scene.pieces.iter().map(|p| p.1).filter(|id| is_pad(*id)).collect();
        let pad = pads.into_iter().find(|id| pcb.doc.class_net(*id).ok().flatten().is_some_and(|n| !n.is_empty())).unwrap();
        let part = pcb.doc.owner(pad).unwrap();
        pcb.tools.selection.extend([pad, part]);
        let key = collect(&mut pcb, true).0;
        assert_eq!((key.index, key.empty_selection, key.items.len()), (63, false, 2));
        assert_eq!(key.references.len(), 1);
        assert_eq!(key.pins, [format!("{}.{}", key.references[0], pcb.doc.pin_name(pad).unwrap())]);
        assert_eq!(key.nets, [pcb.doc.class_net(pad).unwrap().unwrap()]);
        assert!(key.bounds.is_some());
        let part = key.items.iter().find(|i| i.kind == "FOOTPRINT").unwrap();
        // The ecc83 demo uses custom copper names, which are also sent in the comment.
        let names = titles(&pcb);
        let named = |layer: &str, label: &str| names.get(layer).map_or(layer, String::as_str) == label;
        assert!(part.net.is_empty() && part.id.len() == 36 && (named("F.Cu", &part.layer) || named("B.Cu", &part.layer)), "{part:?}");
        let copper = |label: &str| label.ends_with(".Cu") || names.iter().any(|(k, v)| k.ends_with(".Cu") && v == label);
        assert!(key.items.iter().any(|i| i.kind == "PAD" && copper(&i.layer)), "{:?}", key.items);
        assert!(key.items.iter().all(|i| i.reference == key.references[0]));
    }

    /// Against KiCad 17.4's own answer for what was chosen there, as `MessageToDict` writes it.
    #[test]
    #[ignore = "KICAD_COMMENT=answer.json KICAD_COMMENT_FILE=the board or sheet, and KICAD_BLOOD_LIB"]
    fn what_is_chosen_is_told_as_kicad_tells_it() {
        let env = |name: &str| std::env::var(name).unwrap();
        let told: Value = serde_json::from_str(&std::fs::read_to_string(env("KICAD_COMMENT")).unwrap()).unwrap();
        let mut sheet = Sheet::new(Sheet::load(Path::new(&env("KICAD_COMMENT_FILE")), None).unwrap());
        if env("KICAD_COMMENT_FILE").ends_with("_sch") {
            let mut nav = HierarchyNavState::default();
            nav.load_root(Path::new(&env("KICAD_COMMENT_FILE"))).unwrap();
            let project = nav.tree.as_ref().unwrap().root_file.file_stem().unwrap().to_string_lossy().into_owned();
            sheet.doc.show_copy(&project, &nav.active_node().unwrap().instance_path.clone()).unwrap();
        }
        let items = told["comment"]["items"].as_array().unwrap();
        let asked: HashSet<&str> = items.iter().filter_map(|i| i["id"].as_str()).collect();
        let mut pick: HashSet<u64> = sheet.scene.items().iter().map(|i| i.id).chain(sheet.scene.pieces.iter().map(|p| p.1)).collect();
        pick.retain(|id| sheet.doc.uuid(*id).is_ok_and(|u| asked.contains(u.as_str())));
        sheet.tools.selection.extend(pick);
        let ours = collect(&mut sheet, true).0;
        let ours: HashMap<&str, &CommentItem> = ours.items.iter().map(|i| (i.id.as_str(), i)).collect();
        let (mut off, mut same, mut missing) = (HashMap::<String, Vec<String>>::new(), 0, vec![]);
        for item in items {
            let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
            let Some(own) = ours.get(text("id").as_str()) else { missing.push(format!("{} {} {}", text("kind"), text("pin"), text("id"))); continue };
            let mut fine = true;
            for (key, now) in [("kind", &own.kind), ("reference", &own.reference), ("pin", &own.pin), ("net", &own.net), ("layer", &own.layer), ("value", &own.value)] {
                if text(key) != *now {
                    fine = false;
                    off.entry(format!("{} {key}", text("kind"))).or_default().push(format!("{:?} for {:?}", now, text(key)));
                }
            }
            let at = ["x_mm", "y_mm"].map(|k| item[k].as_f64().unwrap_or(0.));
            if at.iter().zip(own.at).any(|(a, b)| (a - b).abs() > 1e-3) {
                fine = false;
                off.entry(format!("{} at", text("kind"))).or_default().push(format!("{:?} for {at:?}", own.at));
            }
            let area = ["x_min", "y_min", "x_max", "y_max"].map(|k| item["bbox"][k].as_f64().unwrap_or(0.));
            let far = own.bounds.map_or(f64::INFINITY, |b| b.iter().zip(area).map(|(a, b)| (a - b).abs()).fold(0., f64::max));
            if far > 0.3 {
                off.entry(format!("{} area", text("kind"))).or_default().push(format!("{far:.3} mm: {:?} for {area:?}", own.bounds));
            }
            same += usize::from(fine);
        }
        let mut off: Vec<_> = off.into_iter().collect();
        off.sort();
        for (what, all) in &off { println!("{what}: {} off, {}", all.len(), all[0]) }
        // KiCad's API also picks pins of units that are elsewhere and pins that are not drawn.
        println!("{same} the same, {} not picked here: {missing:?}", missing.len());
        assert!(missing.iter().all(|m| m.starts_with("SCH_PIN")) && off.iter().all(|(what, _)| what.ends_with(" area")));
    }
}
