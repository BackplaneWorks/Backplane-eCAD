//! What can be picked by itself though it belongs to something else: the texts and pads of a footprint on a board, and the
//! pins and the fields of what is on a schematic. Pins of symbols, and pads, are only chosen, for what is done on them.
//! A piece has a number of its own beside that of its owner. What a scene draws keeps the owner's, so that a
//! whole part is still one item. `Doc::get` knows no pieces, so an edit that was not made for them refuses them.
use super::board_edits::{self, identity};
use super::pads::Place;
use super::*;
use crate::editors::sexpr::{Sexpr, atom, num};
use std::collections::HashSet;
use crate::editors::{pad_shapes, tools::Edit};

/// High enough for no item to have it, low enough for a number in JSON.
const FIRST: u64 = 1 << 51;
pub fn is_piece(id: u64) -> bool {
    id >> 51 == 1
}

/// In the number of a field on a schematic beside `FIRST`.
const FIELD: u64 = 1 << 50;
pub fn is_sheet_field(id: u64) -> bool {
    is_piece(id) && id & FIELD != 0
}

/// In the number of a pad on a board beside `FIRST`.
const PAD: u64 = 1 << 49;
pub fn is_pad(id: u64) -> bool {
    is_piece(id) && id & (FIELD | PAD) == PAD
}

/// In the number of a table cell beside `FIRST`.
const CELL: u64 = 1 << 48;
/// The part of a piece's number that counts them.
const COUNT: u64 = CELL - 1;
pub fn is_table_cell(id: u64) -> bool {
    is_piece(id) && id & (FIELD | PAD | CELL) == CELL
}

/// Metadata for an individually selectable `(table_cell ...)` belonging to a board or schematic `(table ...)`.
#[derive(Clone, Debug)]
pub(super) struct CellInfo {
    pub owner: u64,
    pub owner_idx: usize,
    pub cell_idx: usize,
    pub row: usize,
    pub col: usize,
    pub uuid: (u64, u64),
    pub uuid_str: String,
    pub text: String,
    pub center: XY,
    pub half_size: XY,
    pub corners: [XY; 4],
    pub angle_deg: f64,
    pub visible: bool,
    /// True for generated tables (`drill_chart`, `stackup_table`) whose cell text is locked (formatting remains editable).
    pub generated: bool,
    pub board: bool,
    pub font: String,
    pub text_width: f64,
    pub text_height: f64,
    pub text_thickness: f64,
    pub bold: bool,
    pub italic: bool,
    pub knockout: bool,
    pub h_align: String,
    pub v_align: String,
    pub text_color: String,
    pub fill_color: String,
    pub margins: [f64; 4], // left, top, right, bottom
}

fn is_piece_ref(id: &u64) -> bool {
    is_piece(*id)
}

/// Whose it is, its kind, its UUID, and which of those that share all this: pins may share theirs.
type Name = (u64, u32, (u64, u64), u32);
#[derive(Default, Clone)]
pub(super) struct Pieces {
    /// Those handed out so far, 0 for what only looks like a text. One that is gone comes back with its
    /// number when that is undone.
    numbers: HashMap<Name, u64>,
    places: by_id::ById,
    /// The number of each item, 0 for what is none.
    pub of: Vec<u64>,
    /// Table cell pieces indexed by piece ID.
    pub cells: HashMap<u64, CellInfo>,
    /// Visible cell piece IDs for each parent table item ID, in grid order.
    pub table_cells: HashMap<u64, Vec<u64>>,
    /// Top-level empty-name text item IDs already confirmed not to be tables, so `read_pieces`
    /// never calls `self.source()` for plain texts on subsequent edits.
    non_tables: HashSet<u64>,
}

impl Pieces {
    /// The item that is this piece.
    fn place(&self, id: u64) -> Option<usize> {
        self.places.get(&(id & COUNT)).copied().filter(|&i| self.of[i] == id)
    }
}

enum Texts {
    All,
    These(HashSet<(u64, u64)>),
}
fn is_text(n: &Sexpr) -> bool {
    matches!(n.key(), "fp_text" | "property")
}

const REFUSED: &str = "This works on a whole footprint, not on one of its texts";
pub(super) const PIN: &str = "This works on a whole symbol or sheet, not on one of its pins";

impl Doc {
    /// Which items can be picked beside what they belong to.
    fn may_stand_alone(&self, t: &Raw) -> bool {
        let Some(owner) = self.items.get(t.parent as usize).filter(|_| t.parent != KB_NONE) else { return false };
        if self.kind == KB_DOC_SCHEMATIC {
            let fields = matches!(owner.kind, KB_ITEM_SYMBOL | KB_ITEM_SHEET | KB_ITEM_LABEL) && (owner.uuid_hi, owner.uuid_lo) != (0, 0);
            return fields && t.kind == KB_ITEM_FIELD || matches!((owner.kind, t.kind), (KB_ITEM_SYMBOL, KB_ITEM_PIN) | (KB_ITEM_SHEET, KB_ITEM_SHEET_PIN));
        }
        let known = t.kind == KB_ITEM_PAD || matches!(t.kind, KB_ITEM_TEXT | KB_ITEM_FIELD) && (t.uuid_hi, t.uuid_lo) != (0, 0);
        self.kind == KB_DOC_BOARD && owner.kind == KB_ITEM_FOOTPRINT && known
    }
    /// Which children of a footprint are texts. Boxes and tables are drawn alike, but have no single place,
    /// and in KiCad they are not picked by themselves either.
    fn texts_of(&self, owner: Raw) -> Texts {
        let Ok(source) = self.source(owner) else { return Texts::These(HashSet::new()) };
        if !["(fp_text_box", "(table", "(drill_chart", "(stackup_table"].iter().any(|k| source.contains(k)) {
            return Texts::All;
        }
        let owner = crate::editors::sexpr::parse(&source).unwrap_or_else(|_| atom(""));
        Texts::These(owner.items().iter().filter(|n| is_text(n)).filter_map(|n| uuid_words(&identity(n)?.arg(0))).collect())
    }
    /// Find the pieces. Those of an item that is as it was are taken over.
    pub(super) fn read_pieces(&mut self, followed: Option<&recycle::Followed>) {
        let mut pieces = std::mem::take(&mut self.pieces);
        pieces.places.clear();
        let known = std::mem::take(&mut pieces.of);
        pieces.of.resize(self.items.len(), 0);
        let was = |i: usize| followed.and_then(|f| f.was(i));
        for (i, old) in (0..self.items.len()).filter_map(|i| Some((i, was(i)?))) {
            let id = known.get(old).copied().unwrap_or(0);
            pieces.of[i] = id;
            if id != 0 {
                pieces.places.insert(id & COUNT, i);
            }
        }
        // (the cells of a table say where it is)
        pieces.cells.clear();
        pieces.table_cells.clear();
        let mut seen: HashMap<Name, u32> = HashMap::new();
        let mut texts: HashMap<u32, Texts> = HashMap::new();
        for (i, t) in self.items.iter().enumerate().filter(|(i, t)| was(*i).is_none() && self.may_stand_alone(t)) {
            let field = self.kind == KB_DOC_SCHEMATIC && t.kind == KB_ITEM_FIELD;
            // One of a schematic has no UUID and goes by its name.
            let uuid = if field { sheet_fields::key_of(self.text_at(t.name_off, t.name_len).unwrap_or_default()) } else { (t.uuid_hi, t.uuid_lo) };
            let mut name = (self.ids[i], t.kind, uuid, 0);
            let nth = seen.entry(name).or_default();
            name.3 = *nth;
            *nth += 1;
            let next = FIRST + pieces.numbers.len() as u64 + if field { FIELD } else if t.kind == KB_ITEM_PAD { PAD } else { 0 };
            let id = *pieces.numbers.entry(name).or_insert_with(|| {
                let real = t.kind != KB_ITEM_TEXT || match texts.entry(t.parent).or_insert_with(|| self.texts_of(self.items[t.parent as usize])) {
                    Texts::All => true,
                    Texts::These(ids) => ids.contains(&(t.uuid_hi, t.uuid_lo)),
                };
                if real { next } else { 0 }
            });
            if id == 0 {
                continue;
            }
            pieces.places.insert(id & COUNT, i);
            pieces.of[i] = id;
        }
        // Synthesize selectable piece IDs for every `(table_cell ...)` of top-level tables
        // on both boards (`table`, `drill_chart`, `stackup_table`) and schematics (`table`).
        // Fast path: tables never set `name_len` (`boxes.blood` / `schematic.blood`), so plain texts
        // (`name_len > 0`) are skipped in O(1) with zero FFI calls; empty non-table texts are cached
        // in `pieces.non_tables`.
        for (i, t) in self.items.iter().enumerate() {
            if t.parent != KB_NONE || t.kind != KB_ITEM_TEXT || t.name_len != 0 {
                continue;
            }
            let owner_id = self.ids[i];
            if pieces.non_tables.contains(&owner_id) {
                continue;
            }
            let Ok(source) = self.source(*t) else { continue };
            let trimmed = source.trim_start();
            if !(trimmed.starts_with("(table")
                || trimmed.starts_with("(drill_chart")
                || trimmed.starts_with("(stackup_table"))
            {
                pieces.non_tables.insert(owner_id);
                continue;
            }
            let Ok(node) = crate::editors::sexpr::parse(trimmed) else { continue };
            if !matches!(node.key(), "table" | "drill_chart" | "stackup_table") {
                pieces.non_tables.insert(owner_id);
                continue;
            }
            let generated = matches!(node.key(), "drill_chart" | "stackup_table");
            let col_count = node
                .get("column_count")
                .and_then(|c| c.num(0))
                .map(|v| (v.round() as usize).max(1))
                .unwrap_or(1);
            let Some(cells_node) = node.get("cells") else { continue };
            let mut list = Vec::new();
            for (cell_idx, cell) in cells_node.all("table_cell").enumerate() {
                let (cspan, rspan) = cell
                    .get("span")
                    .map(|s| {
                        (
                            s.num(0).map(|v| v.round() as i64).unwrap_or(1),
                            s.num(1).map(|v| v.round() as i64).unwrap_or(1),
                        )
                    })
                    .unwrap_or((1, 1));
                let visible = cspan > 0 && rspan > 0;
                let uuid_str = cell
                    .get("uuid")
                    .or_else(|| cell.get("tstamp"))
                    .map(|u| u.arg(0))
                    .unwrap_or_default();
                let uuid = uuid_words(&uuid_str).unwrap_or((owner_id, cell_idx as u64 + 1));
                let is_board = self.kind == KB_DOC_BOARD;
                let (center, half_size, corners, angle_deg) = if !is_board {
                    // KiCad schematic tables rotate start/end directly (`SCH_TABLE::Rotate` + `Normalize`)
                    // and write signed `size = end - start`; `(at x y a)` angle is for the text only.
                    let at = cell.get("at");
                    let x = at.and_then(|a| a.num(0)).unwrap_or(0.0);
                    let y = at.and_then(|a| a.num(1)).unwrap_or(0.0);
                    let ang = at.and_then(|a| a.num(2)).unwrap_or(0.0);
                    let sz = cell.get("size");
                    let dx = sz.and_then(|s| s.num(0)).unwrap_or(0.0);
                    let dy = sz.and_then(|s| s.num(1)).unwrap_or(0.0);
                    let l = x.min(x + dx);
                    let r = x.max(x + dx);
                    let t = y.min(y + dy);
                    let b = y.max(y + dy);
                    (
                        [(l + r) / 2.0, (t + b) / 2.0],
                        [(r - l) / 2.0, (b - t) / 2.0],
                        [[l, t], [r, t], [r, b], [l, b]],
                        ang,
                    )
                } else {
                    let ang = cell.get("angle").and_then(|a| a.num(0)).unwrap_or(0.0);
                    if let Some(pts_node) = cell.get("pts") {
                        // Four points of a board cell at a non-90° angle (matches `boxes.blood:box_corners`).
                        let q: Vec<XY> = pts_node
                            .all("xy")
                            .filter_map(|p| Some([p.num(0)?, p.num(1)?]))
                            .collect();
                        if q.len() >= 4 {
                            let (mut l, mut r, mut t, mut u) = (q[0], q[0], q[0], q[0]);
                            for &p in &q {
                                if p[0] < l[0] { l = p; }
                                if p[0] > r[0] { r = p; }
                                if p[1] < t[1] { t = p; }
                                if p[1] > u[1] { u = p; }
                            }
                            let distinct = l != t && l != r && l != u && t != r && t != u && r != u;
                            let ordered = if distinct {
                                let whole = ((ang.rem_euclid(360.0) / 90.0).floor() as i32) & 3;
                                match whole {
                                    0 => [l, t, r, u],
                                    1 => [u, l, t, r],
                                    2 => [r, u, l, t],
                                    _ => [t, r, u, l],
                                }
                            } else {
                                [q[0], q[1], q[2], q[3]]
                            };
                            let cx = ordered.iter().map(|p| p[0]).sum::<f64>() / 4.0;
                            let cy = ordered.iter().map(|p| p[1]).sum::<f64>() / 4.0;
                            let w = ((ordered[1][0] - ordered[0][0]).hypot(ordered[1][1] - ordered[0][1])) / 2.0;
                            let h = ((ordered[2][0] - ordered[1][0]).hypot(ordered[2][1] - ordered[1][1])) / 2.0;
                            ([cx, cy], [w, h], ordered, ang)
                        } else {
                            ([0.0, 0.0], [0.0, 0.0], [[0.0, 0.0]; 4], ang)
                        }
                    } else {
                        let s = cell.xy("start").unwrap_or([0.0, 0.0]);
                        let e = cell.xy("end").unwrap_or([0.0, 0.0]);
                        let l = s[0].min(e[0]);
                        let r = s[0].max(e[0]);
                        let t = s[1].min(e[1]);
                        let b = s[1].max(e[1]);
                        let center = [(l + r) / 2.0, (t + b) / 2.0];
                        let half = [(r - l) / 2.0, (b - t) / 2.0];
                        let corners = crate::canvas::rotated_cell_corners(center, half, ang);
                        (center, half, corners, ang)
                    }
                };
                let font_node = cell.at(&["effects", "font"]);
                let font = font_node.and_then(|f| f.get("face")).map(|f| f.arg(0)).unwrap_or_default();
                let size_node = font_node.and_then(|f| f.get("size"));
                let text_height = size_node.and_then(|s| s.num(0)).unwrap_or(if is_board { 1.0 } else { 1.27 });
                let text_width = size_node.and_then(|s| s.num(1)).unwrap_or(text_height);
                let text_thickness = font_node.and_then(|f| f.get("thickness")).and_then(|t| t.num(0)).unwrap_or(0.0);
                let bold = font_node.is_some_and(|f| f.flag("bold"));
                let italic = font_node.is_some_and(|f| f.flag("italic"));
                let knockout = is_board && cell.flag("knockout");
                let mut h_align = "center".to_owned();
                let mut v_align = "center".to_owned();
                if let Some(j) = cell.at(&["effects", "justify"]) {
                    for tok in j.items().iter().skip(1) {
                        match tok.text().as_str() {
                            "left" => h_align = "left".into(),
                            "right" => h_align = "right".into(),
                            "top" => v_align = "top".into(),
                            "bottom" => v_align = "bottom".into(),
                            _ => {}
                        }
                    }
                }
                let fmt_rgba = |c: &Sexpr| -> Option<String> {
                    let r = c.num(0)?.round().clamp(0.0, 255.0) as u8;
                    let g = c.num(1)?.round().clamp(0.0, 255.0) as u8;
                    let b = c.num(2)?.round().clamp(0.0, 255.0) as u8;
                    let a = (c.num(3).unwrap_or(1.0).clamp(0.0, 1.0) * 255.0).round() as u8;
                    if a == 255 {
                        Some(format!("#{r:02x}{g:02x}{b:02x}"))
                    } else {
                        Some(format!("#{r:02x}{g:02x}{b:02x}{a:02x}"))
                    }
                };
                let text_color = font_node
                    .and_then(|f| f.get("color"))
                    .and_then(fmt_rgba)
                    .unwrap_or_else(|| "none".into());
                let fill_color = cell
                    .get("fill")
                    .filter(|f| f.get("type").is_some_and(|t| t.arg(0) == "color"))
                    .and_then(|f| f.get("color"))
                    .and_then(fmt_rgba)
                    .unwrap_or_else(|| "none".into());
                let margins = cell
                    .get("margins")
                    .map(|m| [
                        m.num(0).unwrap_or(0.0),
                        m.num(1).unwrap_or(0.0),
                        m.num(2).unwrap_or(0.0),
                        m.num(3).unwrap_or(0.0),
                    ])
                    .unwrap_or([0.0; 4]);
                let mut name = (owner_id, KB_ITEM_TEXT, uuid, cell_idx as u32);
                let nth = seen.entry(name).or_default();
                name.3 = *nth;
                *nth += 1;
                let next = FIRST | CELL | (pieces.numbers.len() as u64);
                let id = *pieces.numbers.entry(name).or_insert(next);
                pieces.cells.insert(
                    id,
                    CellInfo {
                        owner: owner_id,
                        owner_idx: i,
                        cell_idx,
                        row: cell_idx / col_count,
                        col: cell_idx % col_count,
                        uuid,
                        uuid_str,
                        text: cell.arg(0),
                        center,
                        half_size,
                        corners,
                        angle_deg,
                        visible,
                        generated,
                        board: is_board,
                        font,
                        text_width,
                        text_height,
                        text_thickness,
                        bold,
                        italic,
                        knockout,
                        h_align,
                        v_align,
                        text_color,
                        fill_color,
                        margins,
                    },
                );
                if visible {
                    list.push(id);
                }
            }
            if !list.is_empty() {
                pieces.table_cells.insert(owner_id, list);
            }
        }
        self.pieces = pieces;
    }
    /// The pieces among what a scene draws.
    pub(super) fn drawn_pieces(&self) -> std::sync::Arc<[(u32, u64)]> {
        let of = |(i, owner): (usize, &u32)| self.pieces.of.get(*owner as usize).filter(|p| **p != 0).map(|p| (i as u32, *p));
        self.owners.iter().enumerate().filter_map(of).collect()
    }
    /// All visible table cells' world-space quad corners for canvas selection highlighting and zooming.
    pub(super) fn drawn_cell_boxes(&self) -> std::sync::Arc<[(u64, [XY; 4])]> {
        let mut out = Vec::new();
        for ids in self.pieces.table_cells.values() {
            for &cid in ids {
                if let Some(c) = self.pieces.cells.get(&cid)
                    && c.visible
                    && (c.half_size[0] > 0.0 || c.half_size[1] > 0.0)
                {
                    out.push((cid, c.corners));
                }
            }
        }
        out.into()
    }
    /// The texts among what a scene draws that belong to a footprint.
    pub(super) fn drawn_tethers(&self) -> std::sync::Arc<[crate::canvas::Tether]> {
        let (mut out, mut last) = (vec![], KB_NONE);
        for (shape, &i) in self.owners.iter().enumerate() {
            if std::mem::replace(&mut last, i) == i || self.pieces.of.get(i as usize).is_none_or(|p| *p == 0 || is_pad(*p)) {
                continue;
            }
            let t = &self.items[i as usize];
            let Some(home) = self.items.get(t.parent as usize) else { continue };
            out.push(crate::canvas::Tether { shape: shape as u32, text: [mm(t.at_x), mm(t.at_y)], home: [mm(home.at_x), mm(home.at_y)] });
        }
        out.into()
    }
    pub(super) fn piece_at(&self, id: u64) -> R<usize> {
        self.pieces.place(id).ok_or_else(|| format!("Unknown item {id}"))
    }
    /// The piece with this UUID, if there is one and only one. Pads are pointed out by `find_child`.
    pub(super) fn piece_named(&self, uuid: (u64, u64)) -> Option<u64> {
        let mut all = self.pieces.of.iter().zip(&self.items).filter(|(id, t)| **id != 0 && !is_pad(**id) && (t.uuid_hi, t.uuid_lo) == uuid);
        if let Some((id, _)) = all.next().filter(|_| all.next().is_none()) {
            return Some(*id);
        }
        let mut cells = self.pieces.cells.iter().filter(|(_, c)| c.visible && c.uuid == uuid);
        cells.next().filter(|_| cells.next().is_none()).map(|(id, _)| *id)
    }
    pub(super) fn table_cell(&self, id: u64) -> Option<&CellInfo> {
        self.pieces.cells.get(&id)
    }
    /// Return the visible table cell piece ID containing `at` (within `tol` mm), if any.
    pub(super) fn table_cell_at(&self, owner_id: u64, at: XY, tol: f64) -> Option<u64> {
        let ids = self.pieces.table_cells.get(&owner_id)?;
        for &cid in ids {
            let Some(c) = self.pieces.cells.get(&cid) else { continue };
            if !c.visible || (c.half_size[0] <= 0.0 && c.half_size[1] <= 0.0) {
                continue;
            }
            if point_in_quad_or_near(at, &c.corners, tol) {
                return Some(cid);
            }
        }
        None
    }
    /// Resolve a set of cell UUID strings to their visible table cell piece IDs.
    pub(super) fn table_cells_for_uuids(&self, uuids: &HashSet<String>) -> Vec<u64> {
        let mut out = Vec::new();
        for ids in self.pieces.table_cells.values() {
            for &cid in ids {
                if let Some(c) = self.pieces.cells.get(&cid)
                    && !c.uuid_str.is_empty()
                    && uuids.contains(&c.uuid_str)
                {
                    out.push(cid);
                }
            }
        }
        out
    }
    /// Return `(owner_table_id, row, col)` for a table cell piece ID.
    pub(super) fn table_cell_grid_pos(&self, id: u64) -> Option<(u64, usize, usize)> {
        self.pieces.cells.get(&id).map(|c| (c.owner, c.row, c.col))
    }
    /// Replace any table cell piece IDs with their parent table IDs, deduplicating in order.
    pub(super) fn promote_table_cells(&self, ids: &[u64]) -> R<Vec<u64>> {
        let mut out = Vec::with_capacity(ids.len());
        for &id in ids {
            let id = if is_table_cell(id) { self.owner(id)? } else { id };
            if !out.contains(&id) {
                out.push(id);
            }
        }
        Ok(out)
    }
    /// Promote table cell piece IDs to their parent table IDs for whole-table edits
    /// (Move, Rotate, Drag, Flip, Mirror, AlignToGrid, Arrange, and Lock/Unlock).
    /// Returns `Ok(None)` when the edit does not need promotion.
    pub(super) fn promote_table_cells_in_edit(&self, edit: &Edit) -> R<Option<Edit>> {
        let has_cell = |ids: &[u64]| ids.iter().any(|id| is_table_cell(*id));
        match edit {
            Edit::Move { ids, delta } if has_cell(ids) => {
                Ok(Some(Edit::Move { ids: self.promote_table_cells(ids)?, delta: *delta }))
            }
            Edit::Rotate { ids, center, degrees } if has_cell(ids) => {
                Ok(Some(Edit::Rotate { ids: self.promote_table_cells(ids)?, center: *center, degrees: *degrees }))
            }
            Edit::Drag { ids, delta } if has_cell(ids) => {
                Ok(Some(Edit::Drag { ids: self.promote_table_cells(ids)?, delta: *delta }))
            }
            Edit::DragFree { ids, delta } if has_cell(ids) => {
                Ok(Some(Edit::DragFree { ids: self.promote_table_cells(ids)?, delta: *delta }))
            }
            Edit::DragTurned { ids, delta, about, over, turn } if has_cell(ids) => {
                Ok(Some(Edit::DragTurned {
                    ids: self.promote_table_cells(ids)?,
                    delta: *delta,
                    about: *about,
                    over: *over,
                    turn: *turn,
                }))
            }
            Edit::Flip { ids, center, mirror } if has_cell(ids) => {
                Ok(Some(Edit::Flip { ids: self.promote_table_cells(ids)?, center: *center, mirror: *mirror }))
            }
            Edit::Mirrored { ids, center, mirror } if has_cell(ids) => {
                Ok(Some(Edit::Mirrored { ids: self.promote_table_cells(ids)?, center: *center, mirror: *mirror }))
            }
            Edit::MirroredAbout { ids, from, to } if has_cell(ids) => {
                Ok(Some(Edit::MirroredAbout { ids: self.promote_table_cells(ids)?, from: *from, to: *to }))
            }
            Edit::AlignToGrid { ids, grid_mm, grid_origin } if has_cell(ids) => {
                Ok(Some(Edit::AlignToGrid {
                    ids: self.promote_table_cells(ids)?,
                    grid_mm: *grid_mm,
                    grid_origin: *grid_origin,
                }))
            }
            Edit::Arrange { moves, copies, renumber }
                if moves.iter().any(|(id, _)| is_table_cell(*id))
                    || copies.iter().any(|(id, _)| is_table_cell(*id)) =>
            {
                let mut seen_m = HashSet::new();
                let mut new_moves = Vec::with_capacity(moves.len());
                for (id, p) in moves {
                    let id = if is_table_cell(*id) { self.owner(*id)? } else { *id };
                    if seen_m.insert(id) {
                        new_moves.push((id, *p));
                    }
                }
                let mut seen_c = HashSet::new();
                let mut new_copies = Vec::with_capacity(copies.len());
                for (id, p) in copies {
                    let id = if is_table_cell(*id) { self.owner(*id)? } else { *id };
                    if seen_c.insert(id) {
                        new_copies.push((id, *p));
                    }
                }
                Ok(Some(Edit::Arrange { moves: new_moves, copies: new_copies, renumber: *renumber }))
            }
            Edit::SetProperty { id, key, value } if is_table_cell(*id) && key == "Locked" => {
                Ok(Some(Edit::SetProperty { id: self.owner(*id)?, key: key.clone(), value: value.clone() }))
            }
            Edit::SetProperties { changes }
                if changes.iter().any(|(id, key, _)| is_table_cell(*id) && key == "Locked") =>
            {
                let mut seen = HashSet::new();
                let mut out = Vec::with_capacity(changes.len());
                for (id, key, value) in changes {
                    if is_table_cell(*id) && key == "Locked" {
                        let owner = self.owner(*id)?;
                        if seen.insert((owner, key.clone())) {
                            out.push((owner, key.clone(), value.clone()));
                        }
                    } else {
                        out.push((*id, key.clone(), value.clone()));
                    }
                }
                Ok(Some(Edit::SetProperties { changes: out }))
            }
            _ => Ok(None),
        }
    }
    /// Return all visible cell piece IDs in the rectangular block from cell `a` to cell `b`
    /// when both belong to the same table (matching KiCad's `extendTableCellSelectionTo`).
    pub(super) fn table_cell_range(&self, a: u64, b: u64) -> Option<Vec<u64>> {
        let ca = self.pieces.cells.get(&a)?;
        let cb = self.pieces.cells.get(&b)?;
        if ca.owner != cb.owner {
            return None;
        }
        let r0 = ca.row.min(cb.row);
        let r1 = ca.row.max(cb.row);
        let c0 = ca.col.min(cb.col);
        let c1 = ca.col.max(cb.col);
        let ids = self.pieces.table_cells.get(&ca.owner)?;
        let out: Vec<u64> = ids
            .iter()
            .copied()
            .filter(|id| {
                self.pieces
                    .cells
                    .get(id)
                    .is_some_and(|c| c.visible && c.row >= r0 && c.row <= r1 && c.col >= c0 && c.col <= c1)
            })
            .collect();
        (!out.is_empty()).then_some(out)
    }
    /// Copy a table node trimmed to the bounding row/col rectangle of `cell_ids`
    /// (matching KiCad 17.4's `deleteUnselectedCells` / `saveTable`).
    /// Generated tables (`drill_chart`, `stackup_table`) are copied whole.
    pub(super) fn trim_table_for_cells(&self, owner_id: u64, cell_ids: &[u64]) -> R<Sexpr> {
        use crate::editors::sexpr::{list, quote};
        let mut n = self.expression(self.get(owner_id)?)?;
        if matches!(n.key(), "drill_chart" | "stackup_table") {
            return Ok(n);
        }
        let selected: HashSet<usize> = cell_ids
            .iter()
            .filter_map(|id| self.pieces.cells.get(id).filter(|c| c.owner == owner_id).map(|c| c.cell_idx))
            .collect();
        if selected.is_empty() {
            return Ok(n);
        }
        let cols = n
            .get("column_count")
            .and_then(|c| c.num(0))
            .map(|v| (v.round() as usize).max(1))
            .unwrap_or(1);
        let mut min_r = usize::MAX;
        let mut max_r = 0usize;
        let mut min_c = usize::MAX;
        let mut max_c = 0usize;
        for &idx in &selected {
            let (r, c) = (idx / cols, idx % cols);
            min_r = min_r.min(r);
            max_r = max_r.max(r);
            min_c = min_c.min(c);
            max_c = max_c.max(c);
        }
        let new_cols = max_c - min_c + 1;
        n.set(list("column_count", [num(new_cols as f64)]));
        if let Some(cw) = n.get("column_widths").cloned() {
            let kept: Vec<Sexpr> = cw.items().iter().skip(1).enumerate()
                .filter(|(c, _)| *c >= min_c && *c <= max_c)
                .map(|(_, v)| v.clone())
                .collect();
            if !kept.is_empty() {
                n.set(list("column_widths", kept));
            }
        }
        if let Some(rh) = n.get("row_heights").cloned() {
            let kept: Vec<Sexpr> = rh.items().iter().skip(1).enumerate()
                .filter(|(r, _)| *r >= min_r && *r <= max_r)
                .map(|(_, v)| v.clone())
                .collect();
            if !kept.is_empty() {
                n.set(list("row_heights", kept));
            }
        }
        if let Some(cells_node) = n.get("cells").cloned() {
            let mut kept = Vec::new();
            for (idx, cell) in cells_node.all("table_cell").enumerate() {
                let (r, c) = (idx / cols, idx % cols);
                if r >= min_r && r <= max_r && c >= min_c && c <= max_c {
                    let mut out = cell.clone();
                    if !selected.contains(&idx) && out.items().len() > 1 {
                        out.items_mut()[1] = quote("");
                    }
                    kept.push(out);
                }
            }
            n.set(list("cells", kept));
        }
        Ok(n)
    }
    /// Inspector properties for an individually selected table cell (`DIALOG_TABLECELL_PROPERTIES`).
    /// Matches KiCad 17.4's `pcbnew/dialogs/dialog_tablecell_properties.cpp` on boards and
    /// `eeschema/dialogs/dialog_tablecell_properties.cpp` on schematics.
    /// On generated tables (`drill_chart`, `stackup_table`), only `Text` is read-only; formatting stays editable.
    pub(super) fn table_cell_properties(&self, id: u64) -> R<Properties> {
        let c = self.pieces.cells.get(&id).ok_or_else(|| format!("Unknown table cell {id}"))?;
        let text_ed = !c.generated;
        let fmt = |v: f64| {
            let s = format!("{v:.4}");
            s.trim_end_matches('0').trim_end_matches('.').to_owned()
        };
        let yn = |b: bool| if b { "yes" } else { "no" }.to_owned();
        let mut out: Properties = vec![
            ("Kind".into(), "table cell".into(), false),
            ("Text".into(), c.text.clone(), text_ed),
            ("Font".into(), if c.font.is_empty() { "KiCad Font".into() } else { c.font.clone() }, true),
        ];
        if c.board {
            out.push(("Text width".into(), fmt(c.text_width), true));
            out.push(("Text height".into(), fmt(c.text_height), true));
            out.push((
                "Text thickness".into(),
                if c.text_thickness <= 0.0 { "auto".into() } else { fmt(c.text_thickness) },
                true,
            ));
        } else {
            out.push(("Text size".into(), fmt(c.text_height), true));
        }
        out.push(("Bold".into(), yn(c.bold), true));
        out.push(("Italic".into(), yn(c.italic), true));
        if c.board {
            out.push(("Knockout".into(), yn(c.knockout), true));
        }
        out.push(("Horizontal align".into(), c.h_align.clone(), true));
        out.push(("Vertical align".into(), c.v_align.clone(), true));
        if !c.board {
            out.push(("Text colour".into(), c.text_color.clone(), true));
            out.push(("Fill colour".into(), c.fill_color.clone(), true));
        }
        out.push(("Margin left".into(), fmt(c.margins[0]), true));
        out.push(("Margin top".into(), fmt(c.margins[1]), true));
        out.push(("Margin right".into(), fmt(c.margins[2]), true));
        out.push(("Margin bottom".into(), fmt(c.margins[3]), true));
        out.push(("Row".into(), (c.row + 1).to_string(), false));
        out.push(("Column".into(), (c.col + 1).to_string(), false));
        out.push(("X".into(), fmt(c.center[0]), false));
        out.push(("Y".into(), fmt(c.center[1]), false));
        out.push(("Width".into(), fmt(c.half_size[0] * 2.0), false));
        out.push(("Height".into(), fmt(c.half_size[1] * 2.0), false));
        if c.angle_deg.abs() > 1e-6 {
            out.push(("Angle".into(), c.angle_deg.to_string(), false));
        }
        Ok(out)
    }
    /// Apply a property edit directly to a `(table_cell ...)` inside its parent `(table ...)`.
    /// Works for single or multiple selected cells in one undo step; refuses generated tables.
    pub(super) fn set_table_cell_property(&self, owner: &mut Sexpr, id: u64, key: &str, value: &str) -> R<()> {
        use crate::editors::sexpr::{list, quote};
        use crate::editors::text_style::{IN_FONT, mark, put};
        let c = self.pieces.cells.get(&id).ok_or_else(|| format!("Unknown table cell {id}"))?;
        if c.generated && key == "Text" {
            return Err("Text of generated table cells cannot be edited".into());
        }
        let cells = owner.get_mut("cells").ok_or("Table has no cells")?;
        let mut idx = 0usize;
        let cell = cells
            .items_mut()
            .iter_mut()
            .find(|n| {
                if n.key() != "table_cell" {
                    return false;
                }
                let hit = idx == c.cell_idx;
                idx += 1;
                hit
            })
            .ok_or("Table cell no longer exists")?;
        let parse_bool = |v: &str| match v.trim().to_ascii_lowercase().as_str() {
            "yes" | "true" | "1" => Ok(true),
            "no" | "false" | "0" => Ok(false),
            _ => Err(format!("{key}: expected yes or no, got {v:?}")),
        };
        let parse_mm = |v: &str| {
            let s = v.trim().strip_suffix("mm").unwrap_or(v.trim()).trim();
            s.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0).ok_or_else(|| format!("{key}: invalid length {v:?}"))
        };
        let parse_rgba = |v: &str| -> R<Option<[f64; 4]>> {
            let s = v.trim();
            if s.is_empty() || s.eq_ignore_ascii_case("none") {
                return Ok(None);
            }
            let hex = s.strip_prefix('#').unwrap_or(s);
            if hex.len() != 6 && hex.len() != 8 {
                return Err(format!("{key}: expected #rrggbb, #rrggbbaa, or none, got {v:?}"));
            }
            let r = u8::from_str_radix(&hex[0..2], 16).map_err(|_| format!("{key}: invalid hex {v:?}"))?;
            let g = u8::from_str_radix(&hex[2..4], 16).map_err(|_| format!("{key}: invalid hex {v:?}"))?;
            let b = u8::from_str_radix(&hex[4..6], 16).map_err(|_| format!("{key}: invalid hex {v:?}"))?;
            let a = if hex.len() == 8 {
                let ab = u8::from_str_radix(&hex[6..8], 16).map_err(|_| format!("{key}: invalid hex {v:?}"))?;
                (f64::from(ab) / 255.0 * 10000.0).round() / 10000.0
            } else {
                1.0
            };
            Ok(Some([f64::from(r), f64::from(g), f64::from(b), a]))
        };
        fn ensure_font(cell: &mut Sexpr) -> &mut Sexpr {
            use crate::editors::sexpr::list;
            if cell.get("effects").is_none() {
                cell.items_mut().push(list("effects", [list("font", [list("size", [num(1.0), num(1.0)])])]));
            }
            let eff = cell.get_mut("effects").unwrap();
            if eff.get("font").is_none() {
                eff.items_mut().insert(1, list("font", [list("size", [num(1.0), num(1.0)])]));
            }
            eff.get_mut("font").unwrap()
        }
        match key {
            "Text" => {
                if cell.items().len() > 1 {
                    cell.items_mut()[1] = quote(value);
                } else {
                    cell.items_mut().push(quote(value));
                }
                Ok(())
            }
            "Font" => {
                let font = ensure_font(cell);
                let face = value.trim();
                if face.is_empty() || face.eq_ignore_ascii_case("KiCad Font") {
                    font.items_mut().retain(|n| n.key() != "face");
                } else {
                    put(font, list("face", [quote(face)]), &IN_FONT);
                }
                Ok(())
            }
            "Text size" => {
                if c.board {
                    return Err("Use Text width and Text height on board table cells".into());
                }
                let sz = parse_mm(value)?;
                if sz <= 0.0 { return Err("Text size must be positive".into()); }
                let font = ensure_font(cell);
                put(font, list("size", [num(sz), num(sz)]), &IN_FONT);
                Ok(())
            }
            "Text width" => {
                if !c.board {
                    return Err("Use Text size on schematic table cells".into());
                }
                let w = parse_mm(value)?;
                if w <= 0.0 { return Err("Text width must be positive".into()); }
                let font = ensure_font(cell);
                let h = font.get("size").and_then(|s| s.num(0)).unwrap_or(c.text_height);
                put(font, list("size", [num(h), num(w)]), &IN_FONT);
                Ok(())
            }
            "Text height" => {
                if !c.board {
                    return Err("Use Text size on schematic table cells".into());
                }
                let h = parse_mm(value)?;
                if h <= 0.0 { return Err("Text height must be positive".into()); }
                let font = ensure_font(cell);
                let w = font.get("size").and_then(|s| s.num(1)).unwrap_or(c.text_width);
                put(font, list("size", [num(h), num(w)]), &IN_FONT);
                Ok(())
            }
            "Text thickness" => {
                if !c.board {
                    return Err("Text thickness is supported on board table cells only".into());
                }
                let trimmed = value.trim();
                let th = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
                    0.0
                } else {
                    parse_mm(trimmed)?
                };
                let font = ensure_font(cell);
                if th == 0.0 {
                    font.items_mut().retain(|n| n.key() != "thickness");
                } else {
                    put(font, list("thickness", [num(th)]), &IN_FONT);
                }
                Ok(())
            }
            "Bold" => {
                let on = parse_bool(value)?;
                let font = ensure_font(cell);
                mark(font, "bold", on, &IN_FONT);
                Ok(())
            }
            "Italic" => {
                let on = parse_bool(value)?;
                let font = ensure_font(cell);
                mark(font, "italic", on, &IN_FONT);
                Ok(())
            }
            "Knockout" => {
                if !c.board {
                    return Err("Knockout is supported on board table cells only".into());
                }
                let on = parse_bool(value)?;
                cell.set(list("knockout", [atom(if on { "yes" } else { "no" })]));
                Ok(())
            }
            "Horizontal align" | "Vertical align" => {
                let v = value.trim().to_ascii_lowercase();
                if key == "Horizontal align" && !matches!(v.as_str(), "left" | "center" | "right") {
                    return Err(format!("Horizontal align must be left, center, or right, got {value:?}"));
                }
                if key == "Vertical align" && !matches!(v.as_str(), "top" | "center" | "bottom") {
                    return Err(format!("Vertical align must be top, center, or bottom, got {value:?}"));
                }
                if cell.get("effects").is_none() {
                    cell.items_mut().push(list("effects", [list("font", [list("size", [num(1.0), num(1.0)])])]));
                }
                let eff = cell.get_mut("effects").unwrap();
                let mut cur_h = "center".to_owned();
                let mut cur_v = "center".to_owned();
                let mut extra: Vec<Sexpr> = Vec::new();
                if let Some(j) = eff.get("justify") {
                    for tok in j.items().iter().skip(1) {
                        match tok.text().as_str() {
                            "left" | "right" => cur_h = tok.text(),
                            "top" | "bottom" => cur_v = tok.text(),
                            _ => extra.push(tok.clone()),
                        }
                    }
                }
                if key == "Horizontal align" { cur_h = v; } else { cur_v = v; }
                let mut toks = Vec::new();
                if cur_h != "center" { toks.push(atom(&cur_h)); }
                if cur_v != "center" { toks.push(atom(&cur_v)); }
                toks.extend(extra);
                if toks.is_empty() {
                    eff.items_mut().retain(|n| n.key() != "justify");
                } else {
                    put(eff, list("justify", toks), &["font", "justify"]);
                }
                Ok(())
            }
            "Text colour" => {
                if c.board {
                    return Err("Text colour is supported on schematic table cells only".into());
                }
                let font = ensure_font(cell);
                match parse_rgba(value)? {
                    None => {
                        font.items_mut().retain(|n| n.key() != "color");
                    }
                    Some(rgba) => {
                        put(font, list("color", rgba.map(num)), &IN_FONT);
                    }
                }
                Ok(())
            }
            "Fill colour" => {
                if c.board {
                    return Err("Fill colour is supported on schematic table cells only".into());
                }
                match parse_rgba(value)? {
                    None => {
                        cell.set(list("fill", [list("type", [atom("none")])]));
                    }
                    Some(rgba) => {
                        cell.set(list("fill", [list("type", [atom("color")]), list("color", rgba.map(num))]));
                    }
                }
                Ok(())
            }
            "Margin left" | "Margin top" | "Margin right" | "Margin bottom" => {
                let m = parse_mm(value)?;
                let slot = match key {
                    "Margin left" => 0,
                    "Margin top" => 1,
                    "Margin right" => 2,
                    _ => 3,
                };
                let mut cur = cell
                    .get("margins")
                    .map(|n| [
                        n.num(0).unwrap_or(c.margins[0]),
                        n.num(1).unwrap_or(c.margins[1]),
                        n.num(2).unwrap_or(c.margins[2]),
                        n.num(3).unwrap_or(c.margins[3]),
                    ])
                    .unwrap_or(c.margins);
                cur[slot] = m;
                let node = list("margins", cur.map(num));
                if cell.get("margins").is_some() {
                    cell.set(node);
                } else {
                    put(cell, node, &["start", "end", "at", "size", "margins"]);
                }
                Ok(())
            }
            _ => Err(format!("Cannot set {key} on a table cell")),
        }
    }
    /// An item, or a piece of one.
    pub(super) fn raw(&self, id: u64) -> R<Raw> {
        if let Some(c) = self.pieces.cells.get(&id) {
            return Ok(self.items[c.owner_idx]);
        }
        if is_piece(id) { Ok(self.items[self.piece_at(id)?]) } else { self.get(id) }
    }
    /// The item that a piece belongs to, or the item itself.
    pub(super) fn owner(&self, id: u64) -> R<u64> {
        if let Some(c) = self.pieces.cells.get(&id) {
            return Ok(c.owner);
        }
        if is_piece(id) { Ok(self.ids[self.piece_at(id)?]) } else { Ok(id) }
    }
    /// What was hit at `at`, as KiCad has it: pins right under it before all else, then fields. Other pins are only
    /// near and wait their turn before what they belong to. One that is not drawn is not there. Fields that are only
    /// near are taken out and given back, as they count when nothing else does.
    pub(super) fn pins_first(&self, at: XY, found: &mut Vec<u64>) -> R<Vec<u64>> {
        let pin = |id: &u64| self.pieces.place(*id);
        if !found.iter().any(is_piece_ref) {
            return Ok(vec![]);
        }
        let under = self.hits(at, 0.16)?;
        found.retain(|id| pin(id).is_none_or(|i| self.owners.contains(&(i as u32))));
        let exact = |id: &u64| pin(id).is_some_and(|i| under.contains(&(i as u32)));
        let near = found.extract_if(.., |id| is_sheet_field(*id) && !exact(id)).collect();
        found.sort_by_key(|id| if !exact(id) { 2 } else { is_sheet_field(*id) as u8 });
        Ok(near)
    }
    /// What an edit of whole items takes when these are chosen: one pin stands for its symbol, several for nothing.
    /// Fields stand for themselves, and so do texts on a board, where a pad stands for its footprint.
    pub(super) fn in_place_of_pins(&self, ids: &[u64]) -> R<Vec<u64>> {
        if self.kind != KB_DOC_SCHEMATIC {
            return self.in_place_of_pads(ids);
        }
        let (pins, whole): (Vec<u64>, Vec<u64>) = ids.iter().partition(|id| is_piece(**id) && !is_sheet_field(**id) && !is_table_cell(**id));
        match pins[..] {
            // Those of a sheet can go by themselves.
            _ if whole.is_empty() && self.are_sheet_pins(&pins) => Ok(pins),
            [one] if whole.is_empty() => Ok(vec![self.owner(one)?]),
            _ => Ok(whole),
        }
    }
    /// The number of a piece in the node of its owner.
    pub(super) fn place_in(&self, owner: &Sexpr, id: u64) -> R<usize> {
        let t = self.raw(id)?;
        if matches!(t.kind, KB_ITEM_PIN | KB_ITEM_SHEET_PIN) {
            return Err(PIN.into());
        }
        let same = |n: &Sexpr| identity(n).and_then(|u| uuid_words(&u.arg(0))) == Some((t.uuid_hi, t.uuid_lo));
        let mut all = owner.items().iter().enumerate().filter(|(_, n)| same(n)).map(|(i, _)| i);
        match (all.next(), all.next()) {
            (Some(i), None) if is_text(&owner.items()[i]) => Ok(i),
            (Some(_), None) => Err(REFUSED.into()),
            (None, _) => Err("This text has no id in the file".into()),
            _ => Err("Two texts of this footprint have the same id".into()),
        }
    }
    /// An item as its file has it. A text of a footprint is given as one that lies on the board.
    pub(super) fn node_of(&self, id: u64) -> R<Sexpr> {
        if !is_piece(id) {
            return self.expression(self.get(id)?);
        }
        if is_sheet_field(id) {
            return self.field_node(id);
        }
        let owner = self.expression(self.get(self.owner(id)?)?)?;
        let at = self.place_in(&owner, id)?;
        Ok(lifted(&owner.items()[at], &Place::of(&owner)?))
    }
    /// Change a text in the node of its footprint as if it lay on the board.
    pub(super) fn change_piece(&self, owner: &mut Sexpr, id: u64, f: &mut dyn FnMut(&mut Sexpr) -> R<()>) -> R<()> {
        let at = self.place_in(owner, id)?;
        let place = Place::of(owner)?;
        let was = &owner.items()[at];
        let mut n = lifted(was, &place);
        f(&mut n)?;
        let n = lowered(n, was, &place);
        owner.items_mut()[at] = n;
        Ok(())
    }
    /// The pieces among these whose owner is not there too, and the others.
    pub(super) fn split_pieces(&self, ids: &[u64]) -> R<(Vec<u64>, Vec<u64>)> {
        let (pieces, whole): (Vec<u64>, Vec<u64>) = ids.iter().partition(|id| is_piece(**id));
        let mut alone = vec![];
        for id in pieces {
            if !whole.contains(&self.owner(id)?) && !alone.contains(&id) {
                alone.push(id);
            }
        }
        Ok((alone, whole))
    }
    /// The footprints of these pieces, each once, with a change to every piece.
    pub(super) fn with_pieces(&self, pieces: &[u64], f: &mut dyn FnMut(&mut Sexpr) -> R<()>) -> R<Vec<Sexpr>> {
        self.each_owner(pieces, &mut |owner, ids| ids.iter().try_for_each(|id| self.change_piece(owner, *id, f)))
    }
    /// The footprints of these texts without them. What every footprint has is only hidden.
    pub(super) fn without_pieces(&self, pieces: &[u64]) -> R<Vec<Sexpr>> {
        self.each_owner(pieces, &mut |owner, ids| {
            let places = ids.iter().map(|id| self.place_in(owner, *id)).collect::<R<Vec<_>>>()?;
            pad_shapes::remove(owner, &places);
            Ok(())
        })
    }
    pub(super) fn each_owner(&self, pieces: &[u64], f: &mut dyn FnMut(&mut Sexpr, &[u64]) -> R<()>) -> R<Vec<Sexpr>> {
        let mut by: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
        for id in pieces {
            by.entry(self.owner(*id)?).or_default().push(*id);
        }
        by.into_iter().map(|(owner, ids)| {
            let mut n = self.expression(self.get(owner)?)?;
            f(&mut n, &ids)?;
            Ok(n)
        }).collect()
    }
    /// What moving, turning or deleting makes of these pieces.
    pub(super) fn staged_pieces(&self, pieces: &[u64], edit: &Edit) -> R<Vec<Sexpr>> {
        if matches!(edit, Edit::Delete { .. }) && pieces.iter().any(|id| is_table_cell(*id)) {
            let (cells, others): (Vec<u64>, Vec<u64>) = pieces.iter().copied().partition(|id| is_table_cell(*id));
            // KiCad Delete on table cells empties only the selected cells' text (edit_tool.cpp:3424,
            // sch_edit_tool.cpp:2510) and leaves cells of generated tables (drill_chart, stackup_table) alone.
            let editable_cells: Vec<u64> = cells
                .into_iter()
                .filter(|id| self.pieces.cells.get(id).is_some_and(|c| !c.generated))
                .collect();
            let mut out = if editable_cells.is_empty() {
                vec![]
            } else {
                self.each_owner(&editable_cells, &mut |owner, ids| {
                    ids.iter().try_for_each(|id| self.set_table_cell_property(owner, *id, "Text", ""))
                })?
            };
            if !others.is_empty() {
                out.extend(self.staged_pieces(&others, edit)?);
            }
            return Ok(out);
        }
        match edit {
            _ if pieces.is_empty() => Ok(vec![]),
            _ if pieces.iter().all(|id| is_sheet_field(*id)) => self.staged_fields(pieces, edit),
            _ if self.are_sheet_pins(pieces) => self.staged_pins(pieces, edit),
            Edit::MovePad { delta, .. } => self.each_owner(pieces, &mut |owner, ids| {
                ids.iter().try_for_each(|id| self.shift_pad(owner, *id, *delta))
            }),
            Edit::Move { delta, .. } | Edit::Drag { delta, .. } | Edit::DragFree { delta, .. } => self.with_pieces(pieces, &mut |n| {
                board_edits::shift(n, *delta);
                Ok(())
            }),
            Edit::Rotate { center, degrees, .. } => self.with_pieces(pieces, &mut |n| board_edits::turn_text(n, *center, *degrees)),
            Edit::Delete { .. } => self.without_pieces(pieces),
            _ => Err(REFUSED.into()),
        }
    }
    /// Whether this edit knows what to do with pieces.
    pub(super) fn takes_pieces(&self, edit: &Edit) -> R<()> {
        let fine = matches!(edit, Edit::Move { .. } | Edit::MovePad { .. } | Edit::Drag { .. } | Edit::DragFree { .. } | Edit::Rotate { .. } | Edit::Delete { .. } | Edit::Flip { .. } | Edit::Mirrored { .. } | Edit::MirroredAbout { .. } | Edit::SetProperty { .. } | Edit::SetProperties { .. } | Edit::Convert { .. } | Edit::Arrange { .. });
        let board = self.kind == KB_DOC_BOARD;
        // Duplicate leaves footprint texts out when there is something else, while pads and table cells stand for themselves/their owner.
        if board && matches!(edit, Edit::Duplicate { ids, .. } if ids.iter().any(|id| !is_piece(*id) || is_pad(*id) || is_table_cell(*id))) {
            return Ok(());
        }
        if !board {
            let ids: Vec<u64> = crate::editors::shared::touches(edit).0.into_iter().filter(|id| is_piece(*id)).collect();
            if !ids.is_empty() && ids.iter().all(|id| is_table_cell(*id)) {
                return if matches!(
                    edit,
                    Edit::SetProperty { .. }
                        | Edit::SetProperties { .. }
                        | Edit::Delete { .. }
                        | Edit::Move { .. }
                        | Edit::Rotate { .. }
                        | Edit::Drag { .. }
                        | Edit::DragFree { .. }
                        | Edit::DragTurned { .. }
                        | Edit::Flip { .. }
                        | Edit::Mirrored { .. }
                        | Edit::MirroredAbout { .. }
                        | Edit::Duplicate { .. }
                        | Edit::AlignToGrid { .. }
                        | Edit::Arrange { .. }
                ) {
                    Ok(())
                } else {
                    Err("This works on a whole table, not on one of its cells".into())
                };
            }
            if !ids.is_empty() && ids.iter().all(|id| is_sheet_field(*id)) {
                let turns = matches!(edit, Edit::Move { .. } | Edit::Drag { .. } | Edit::DragTurned { .. } | Edit::Rotate { .. } | Edit::Flip { .. } | Edit::Delete { .. });
                return if turns || matches!(edit, Edit::SetProperty { .. } | Edit::SetProperties { .. }) { Ok(()) } else { Err(Self::not_a_field().into()) };
            }
        }
        let along = matches!(edit, Edit::Move { .. } | Edit::Drag { .. } | Edit::DragFree { .. } | Edit::Rotate { .. } | Edit::Flip { .. });
        if along && self.are_sheet_pins(&crate::editors::shared::touches(edit).0) {
            return Ok(());
        }
        if fine && board || !crate::editors::shared::touches(edit).0.into_iter().any(is_piece) { Ok(()) } else { Err(if board { REFUSED } else { PIN }.into()) }
    }
}

fn point_in_quad_or_near(p: XY, q: &[XY; 4], tol: f64) -> bool {
    let mut pos = false;
    let mut neg = false;
    for k in 0..4 {
        let a = q[k];
        let b = q[(k + 1) % 4];
        let cross = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
        if cross > 1e-9 {
            pos = true;
        } else if cross < -1e-9 {
            neg = true;
        }
    }
    if !(pos && neg) {
        return true;
    }
    if tol <= 0.0 {
        return false;
    }
    let tol2 = tol * tol;
    for k in 0..4 {
        let a = q[k];
        let b = q[(k + 1) % 4];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let px = a[0] + t * dx - p[0];
        let py = a[1] + t * dy - p[1];
        if px * px + py * py <= tol2 {
            return true;
        }
    }
    false
}

/// How many items of a text come before its place: its kind, its name if it has one, and its words.
fn words(n: &Sexpr) -> usize {
    if n.key() == "gr_text" { 2 } else { 3 }
}
/// A text of a footprint as one on the board.
fn lifted(n: &Sexpr, place: &Place) -> Sexpr {
    let mut out = n.clone();
    let (skip, said) = (words(n), n.items().get(2).cloned());
    out.items_mut().splice(..skip.min(n.items().len()), std::iter::once(atom("gr_text")).chain(said));
    if let (Some(p), Some(at)) = (n.xy("at"), out.get_mut("at")) {
        let p = place.out(p);
        at.items_mut()[1..3].clone_from_slice(&p.map(num));
    }
    // Older files have the reference and the value as texts, but they are fields.
    let field = n.key() == "property" || matches!(n.arg(0).as_str(), "reference" | "value");
    plates::words::own(&mut out, if field { "property" } else { "fp_text" });
    out
}
/// And back, with the kind and the name that it had.
fn lowered(mut n: Sexpr, was: &Sexpr, place: &Place) -> Sexpr {
    plates::words::disown(&mut n);
    let said = n.items().get(1).cloned();
    let had = words(&n).min(n.items().len());
    n.items_mut().splice(..had, was.items()[..2].iter().cloned().chain(said));
    if let (Some(p), Some(old), Some(at)) = (n.xy("at"), was.get("at"), n.get_mut("at")) {
        // One that is where it was keeps its numbers, which a turned footprint would round.
        let stays = was.xy("at").is_some_and(|q| place.out(q) == p);
        let new = if stays { old.items()[1..3].to_vec() } else { Place::into(place, p).map(num).to_vec() };
        at.items_mut()[1..3].clone_from_slice(&new);
    }
    n
}

#[cfg(test)]
#[path = "pieces_tests.rs"]
mod tests;
