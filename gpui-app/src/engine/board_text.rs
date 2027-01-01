//! Text in KiCad's own letters: their width, pen, mirroring and cut-out plates, and
//! upright on a part however it is turned.
use super::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

const MAX_STROKE_CACHE: usize = 32_768;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct StrokeKey {
    text: String,
    width: i64,
    height: i64,
    thick: i64,
    angle: i64,
    spacing: i64,
    flags: u32,
}

/// A text in a font of the computer, about its own anchor.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Asked {
    text: String,
    face: String,
    width: i64,
    height: i64,
    angle: i64,
    spacing: i64,
    flags: u32,
    /// Of the fonts that the file brings along: other ones may give the same name other letters.
    brought: u64,
}
/// What the engine makes of one, in nanometres.
#[derive(Clone, Default, serde::Deserialize)]
struct Drawn {
    ok: bool,
    rings: Vec<Vec<i64>>,
    /// Bars over letters, drawn with the pen of the text.
    bars: Vec<Vec<i64>>,
    /// How high its first line is.
    line: i64,
}
/// So many are kept; more only if one drawing needs them all.
const MAX_DRAWN: usize = 4096;

/// The texts of one item as its file has them, by their ids.
type Texts = HashMap<(u64, u64), std::sync::Arc<sexpr::Sexpr>>;

/// The texts known to be in KiCad's own font, plus a pure origin-relative stroke cache
/// and reusable scratch buffers so repeated labels and post-edit refreshes avoid FFI churn.
#[derive(Clone, Default)]
pub(super) struct Fonts {
    /// Of this revision: what is undone may bring other letters back.
    plain: RefCell<(u64, HashSet<u64>)>,
    strokes: RefCell<HashMap<StrokeKey, Vec<Vec<[i64; 2]>>>>,
    scratch: RefCell<(Vec<kicad_scene_StrokeRun>, Vec<kicad_scene_Pt>)>,
    /// Texts in fonts of the computer that KiCad saved no letters for, and those met that are not among them.
    /// Each with the drawing it was last used in.
    drawn: RefCell<HashMap<Asked, (std::sync::Arc<Drawn>, u64)>>,
    drawing: u64,
    wanted: RefCell<HashSet<Asked>>,
    /// What a board brings along.
    brought: (u64, std::sync::Arc<str>),
    /// What the texts of one item say beside what a scene has, as their file does: of the last item asked
    /// for, since its texts follow each other.
    parts: RefCell<Option<((u64, u64, u64), Texts)>>,
    /// The same of many items at this revision, read at once for one drawing.
    read: RefCell<(u64, HashMap<(u64, u64), Texts>)>,
    /// The file just opened has no text in another font.
    pub(super) none: bool,
}

impl Fonts {
    /// Of a board that is being opened: whether any text is in a font of the computer (if it cannot be told,
    /// one may be), and the fonts the board brings along, which the engine has no section for.
    pub(super) fn of_board(path: &Path) -> Self {
        let Ok(file) = fs::read(path) else { return Self::default() };
        let none = !contains_bytes(&file, b"(face ");
        // Also if no text has one yet: the next that is changed may.
        let held = contains_bytes(&file, b"(type font)");
        let tree = held.then(|| sexpr::parse(&String::from_utf8_lossy(&file)).ok()).flatten();
        Self { none, brought: marked(tree.as_ref().and_then(brought).unwrap_or_default()), ..Default::default() }
    }
    /// What was read for a drawing that is done.
    pub(super) fn forget_read(&self) {
        let read = self.read.take().1;
        if !read.is_empty() {
            // Taking down so many small pieces holds nobody up there.
            std::thread::spawn(move || drop(read));
        }
    }
    /// A drawing is done: if too much is kept, all goes that it did not use.
    fn tidy(&mut self, most: usize) {
        let now = self.drawing;
        let drawn = self.drawn.get_mut();
        if drawn.len() > most {
            drawn.retain(|_, d| d.1 == now);
        }
        self.drawing += 1;
    }
}

fn contains_bytes(mut haystack: &[u8], needle: &[u8]) -> bool {
    let Some(&first) = needle.first() else {
        return true;
    };
    while let Some(pos) = haystack.iter().position(|&b| b == first) {
        haystack = &haystack[pos..];
        if haystack.starts_with(needle) {
            return true;
        }
        haystack = &haystack[1..];
    }
    false
}


/// The files that a document or part carries, if fonts are among them.
pub(super) fn brought(n: &sexpr::Sexpr) -> Option<String> {
    let files = n.get("embedded_files")?;
    files.all("file").any(|f| f.get("type").is_some_and(|t| t.arg(0) == "font")).then(|| files.compact())
}
pub(super) fn marked(files: String) -> (u64, std::sync::Arc<str>) {
    let mut mark = DefaultHasher::new();
    files.hash(&mut mark);
    (mark.finish(), files.into())
}

/// KiCad's two directions for a free text on a sheet.
fn sheet_angle(angle: f64) -> f64 {
    let a = angle.rem_euclid(360.);
    if a <= 45. || a >= 315. || (a > 135. && a <= 225.) { 0. } else { 90. }
}

impl Doc {
    /// The board's own item that this is in.
    fn outermost(&self, mut t: Raw) -> Raw {
        while let Some(up) = self.items.get(t.parent as usize).filter(|_| t.parent != KB_NONE) {
            t = *up;
        }
        t
    }
    /// A text as the file has it, if there is more to it than usual. One of a footprint or a table is no
    /// item to the engine, so it comes out of the whole.
    fn as_filed(&self, t: Raw) -> Option<std::sync::Arc<sexpr::Sexpr>> {
        if t.parent == KB_NONE {
            return self.expression(t).ok().map(Into::into);
        }
        let top = self.outermost(t);
        let (own, id) = ((t.uuid_hi, t.uuid_lo), (top.uuid_hi, top.uuid_lo));
        {
            let read = self.fonts.read.borrow();
            if let Some(found) = read.1.get(&id).filter(|_| read.0 == self.rev) {
                return found.get(&own).cloned();
            }
        }
        let key = (self.rev, id.0, id.1);
        let mut last = self.fonts.parts.borrow_mut();
        if last.as_ref().is_none_or(|l| l.0 != key) {
            *last = Some((key, Self::special_texts(&self.source(top).ok()?)?));
        }
        last.as_ref()?.1.get(&own).cloned()
    }
    /// The texts in an item that say more than usual.
    fn special_texts(source: &str) -> Option<Texts> {
        const MORE: [&str; 5] = ["(render_cache", "(face ", "unlocked", "(fp_text_box", "(table"];
        let mut found = HashMap::new();
        if MORE.iter().any(|m| source.contains(m)) {
            Self::texts_in(&sexpr::parse(source).ok()?, &mut found);
        }
        Some(found)
    }
    /// Read what the file has of these texts, where there are many. Only the engine is asked one by one.
    pub(super) fn read_letterings<'a>(&self, prims: impl Iterator<Item = &'a kicad_scene_Prim>) {
        if self.kind != KB_DOC_BOARD || self.fonts.read.borrow().0 == self.rev && !self.fonts.read.borrow().1.is_empty() {
            return;
        }
        let (mut tops, mut seen) = (vec![], HashSet::new());
        for p in prims.filter(|p| p.kind == KB_PRIM_TEXT) {
            let Some(&t) = self.items.get(p.item as usize) else { continue };
            let angle = mm(p.x2);
            if t.kind == KB_ITEM_PAD || t.parent == KB_NONE || (t.uuid_hi, t.uuid_lo) == (0, 0) || self.fonts.none && Self::upright(t, None, angle) == angle {
                continue;
            }
            let top = self.outermost(t);
            if (top.uuid_hi, top.uuid_lo) != (0, 0) && seen.insert((top.uuid_hi, top.uuid_lo)) {
                tops.push(top);
            }
        }
        if tops.len() < 8 {
            return;
        }
        // They are taken apart on other threads while the next ones are read.
        let (send, sources) = std::sync::mpsc::channel::<((u64, u64), String)>();
        let sources = std::sync::Mutex::new(sources);
        let work = || {
            let mut out = vec![];
            loop {
                let Ok((id, source)) = sources.lock().unwrap_or_else(|e| e.into_inner()).recv() else { return out };
                out.extend(Self::special_texts(&source).map(|found| (id, found)));
            }
        };
        let workers = std::thread::available_parallelism().map_or(1, usize::from).clamp(2, 8) - 1;
        let found = std::thread::scope(|scope| {
            let started: Vec<_> = (0..workers).map(|_| scope.spawn(work)).collect();
            for top in tops {
                // One that cannot be read is asked for again with its text.
                if let Ok(source) = self.source(top) {
                    _ = send.send(((top.uuid_hi, top.uuid_lo), source));
                }
            }
            drop(send);
            started.into_iter().flat_map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
        });
        *self.fonts.read.borrow_mut() = (self.rev, found);
    }
    fn texts_in(n: &sexpr::Sexpr, found: &mut Texts) {
        for c in n.items() {
            match c.key() {
                "fp_text" | "property" | "fp_text_box" | "table_cell" => {
                    found.extend(board_edits::identity(c).and_then(|u| uuid_words(&u.arg(0))).map(|id| (id, c.clone().into())));
                }
                "table" | "cells" => Self::texts_in(c, found),
                _ => {}
            }
        }
    }

    /// A part's text is turned by half when it would stand on its head, unless it says `unlocked`. Boxes and
    /// tables turn as they are.
    fn upright(t: Raw, own: Option<&sexpr::Sexpr>, angle: f64) -> f64 {
        let mut turned = angle.rem_euclid(360.);
        if turned > 180. {
            turned -= 360.;
        }
        if t.parent == KB_NONE || (turned > -90. && turned <= 90.) || own.is_some_and(|n| matches!(n.key(), "fp_text_box" | "table_cell") || crate::editors::text_style::is_free(n)) {
            return angle;
        }
        if turned > 90. { turned - 180. } else { turned + 180. }
    }

    /// The outlines that KiCad saved for a text in a font of the computer, if they are of these words.
    fn outlines(own: &sexpr::Sexpr, text: &str) -> Option<Vec<Vec<XY>>> {
        let saved = own.get("render_cache")?;
        if saved.arg(0) != text {
            return None;
        }
        let ring = |p: &sexpr::Sexpr| -> Option<Vec<XY>> {
            p.get("pts")?.items()[1..].iter().map(|q| if q.key() == "xy" { Some([q.num(0)?, q.num(1)?]) } else { None }).collect()
        };
        saved.all("polygon").map(ring).collect::<Option<Vec<_>>>().filter(|r| !r.is_empty())
    }

    /// The font of the computer that an item or a field of a file names.
    pub(super) fn face(n: &sexpr::Sexpr) -> Option<String> {
        n.at(&["effects", "font", "face"]).map(|f| f.arg(0)).filter(|f| !f.is_empty() && f != "KiCad Font")
    }
    /// A text laid out in such a font, by the engine as KiCad does it. One that was not asked for yet is noted, to be
    /// asked for with the others: looking for fonts takes long, and once is enough for all.
    fn laid_out(&self, p: &kicad_scene_Prim, face: String, text: &str, angle: f64) -> R<Option<std::sync::Arc<Drawn>>> {
        let key = Asked { text: text.to_owned(), face, width: p.x1, height: p.y1, angle: units(angle)?, spacing: p.y2, flags: p.flags, brought: self.fonts_brought().0 };
        let found = self.fonts.drawn.borrow_mut().get_mut(&key).map(|d| {
            d.1 = self.fonts.drawing;
            d.0.clone()
        });
        if found.is_none() {
            self.fonts.wanted.borrow_mut().insert(key);
        }
        Ok(found.filter(|d| d.ok))
    }
    /// The fonts that the document itself brings along, with a mark that tells them from others. Not those of
    /// its footprints or library symbols: KiCad draws a text without them.
    fn fonts_brought(&self) -> (u64, std::sync::Arc<str>) {
        if self.kind == KB_DOC_SCHEMATIC {
            return self.looks.files.clone();
        }
        self.fonts.brought.clone()
    }
    /// Asks for all the texts that were noted. True if there were any. Nothing is dropped before a drawing
    /// has all it needs, or two that do not fit together would ask for each other's letters without end.
    pub(super) fn lay_out_wanted(&mut self) -> R<bool> {
        let wanted: Vec<Asked> = self.fonts.wanted.take().into_iter().collect();
        if wanted.is_empty() {
            self.fonts.tidy(MAX_DRAWN);
            return Ok(false);
        }
        let side = |a: &Asked, low, high| if a.flags & low != 0 { -1 } else { (a.flags & high != 0) as i64 };
        let texts: Vec<Value> = wanted.iter().map(|a| serde_json::json!({
            "text": a.text, "face": a.face, "w": a.width, "h": a.height, "angle": mm(a.angle),
            "hjust": side(a, KB_FLAG_LEFT, KB_FLAG_RIGHT), "vjust": side(a, KB_FLAG_TOP, KB_FLAG_BOTTOM),
            "bold": a.flags & KB_FLAG_BOLD != 0, "italic": a.flags & KB_FLAG_ITALIC != 0, "mirror": a.flags & KB_FLAG_MIRROR != 0,
            "spacing": if a.spacing > 0 { mm(a.spacing) } else { 1. },
        })).collect();
        let files = self.fonts_brought().1;
        #[derive(serde::Deserialize)]
        struct Reply { texts: Vec<Drawn> }
        // An engine that does not know them, or cannot: the letters stay those of KiCad's own font.
        let reply = dispatch("TextOutlines", &serde_json::json!({ "texts": texts, "files": &*files })).ok().and_then(|v| serde_json::from_value::<Reply>(v).ok());
        let mut found = reply.map(|r| r.texts).unwrap_or_default().into_iter();
        let mut drawn = self.fonts.drawn.borrow_mut();
        drawn.extend(wanted.into_iter().map(|a| (a, (std::sync::Arc::new(found.next().unwrap_or_default()), self.fonts.drawing))));
        Ok(true)
    }

    /// The pen for a text. The engine gives an eighth of the letters where a file names none, as on
    /// a board; a schematic then has the usual line.
    fn pen(&self, p: &kicad_scene_Prim) -> f64 {
        // As the engine rounds it, in the hundreds of nanometres that a sheet counts in.
        let count = |nm: i64| (nm as f64 / 100.).round();
        let auto = (count(p.x1) / 8.).round().min((count(p.x1.min(p.y1)) * 0.25).round()) as i64 * 100;
        let named = self.kind != KB_DOC_SCHEMATIC || p.width != auto;
        if named { mm(p.width).max(0.001) } else { 0.1524_f64.min(mm(p.x1.min(p.y1)) * 0.25) }
    }

    /// The lines that a round pen draws for a text in KiCad's own font.
    /// `kb_text_strokes` is purely translation-invariant in `(x0, y0)`, so origin-relative
    /// nanometre polylines are cached by `(text, style)` and translated with exact integer math.
    fn strokes(&self, p: &kicad_scene_Prim, text: &str, angle: f64) -> R<Vec<Vec<XY>>> {
        if p.x1 <= 0 || p.y1 <= 0 || text.is_empty() {
            return Ok(vec![]);
        }
        let thick = units(self.pen(p))?;
        let angle_u = units(angle)?;
        let key = StrokeKey {
            text: text.to_owned(),
            width: p.x1,
            height: p.y1,
            thick,
            angle: angle_u,
            spacing: p.y2,
            flags: p.flags,
        };
        if let Some(cached) = self.fonts.strokes.borrow().get(&key) {
            return Ok(cached
                .iter()
                .map(|run| run.iter().map(|&[x, y]| xy(x + p.x0, y + p.y0)).collect())
                .collect());
        }
        let style = kicad_ffi_TextStyle {
            width: p.x1,
            height: p.y1,
            thick,
            angle: angle_u,
            spacing: p.y2,
            flags: p.flags,
            reserved: 0,
        };
        let mut scratch = self.fonts.scratch.borrow_mut();
        let (runs, points) = &mut *scratch;
        // Few texts need more than one try.
        let (mut run_count, mut point_count) = (text.len() as u64 * 6 + 8, text.len() as u64 * 40 + 8);
        for _ in 0..2 {
            if runs.len() < run_count as usize {
                runs.resize(run_count as usize, kicad_scene_StrokeRun::default());
            }
            if points.len() < point_count as usize {
                points.resize(point_count as usize, kicad_scene_Pt::default());
            }
            let code = unsafe {
                api().kb_text_strokes(
                    text.as_ptr(),
                    text.len(),
                    0,
                    0,
                    &style,
                    runs.as_mut_ptr(),
                    runs.len(),
                    points.as_mut_ptr(),
                    points.len(),
                    &mut run_count,
                    &mut point_count,
                )
            };
            if code != KB_E_SMALL {
                status("text", code)?;
                break;
            }
        }
        let local = runs[..run_count as usize]
            .iter()
            .map(|r| {
                Ok(slice(&points[..point_count as usize], r.first, r.count)?
                    .iter()
                    .map(|q| [q.x, q.y])
                    .collect::<Vec<[i64; 2]>>())
            })
            .collect::<R<Vec<Vec<[i64; 2]>>>>()?;
        let out = local
            .iter()
            .map(|run| run.iter().map(|&[x, y]| xy(x + p.x0, y + p.y0)).collect())
            .collect();
        let mut cache = self.fonts.strokes.borrow_mut();
        if cache.len() >= MAX_STROKE_CACHE {
            cache.clear();
        }
        cache.insert(key, local);
        Ok(out)
    }

    /// The shapes of one text. The second of each says that it is cut out of the one before.
    pub(super) fn lettering(&self, p: &kicad_scene_Prim, text: &str, body_face: Option<&str>) -> R<Vec<(Shape, bool)>> {
        Ok(self.lettering_with_box(p, text, body_face)?.0)
    }

    /// Like `lettering`, also returning KiCad's laid-out rotated `level_box`
    /// `(origin, sin, cos, [x0, y0, x1, y1])` in local coordinates around `origin`
    /// (`pkg/pcbnew/src/board.blood:3998-4033`).
    #[allow(clippy::type_complexity)]
    pub(super) fn lettering_with_box(
        &self,
        p: &kicad_scene_Prim,
        text: &str,
        body_face: Option<&str>,
    ) -> R<(Vec<(Shape, bool)>, Option<(XY, f64, f64, [f64; 4])>)> {
        let t = self.items[p.item as usize];
        let mut key = DefaultHasher::new();
        (t.uuid_hi, t.uuid_lo, text, p.x1, p.y1, p.width, p.flags).hash(&mut key);
        let key = key.finish();
        let plain = self.fonts.none || {
            let known = self.fonts.plain.borrow();
            known.0 == self.rev && known.1.contains(&key)
        };
        // A board turns the text of its parts. On a sheet KiCad reads the angle of a free text as level or
        // as upwards, whatever the file has.
        let turn = |own| if self.kind == KB_DOC_BOARD {
            Self::upright(t, own, mm(p.x2))
        } else if self.kind == KB_DOC_SCHEMATIC && self.is_raised(t) {
            sheet_angle(mm(p.x2))
        } else {
            mm(p.x2)
        };
        let turned = turn(None) != mm(p.x2);
        let sheet = self.kind == KB_DOC_SCHEMATIC;
        let known = self.kind == KB_DOC_BOARD && (t.uuid_hi, t.uuid_lo) != (0, 0);
        let own = if known && (turned || !plain) { self.as_filed(t) } else { None };
        let angle = turn(own.as_deref());
        let mut font = own.as_deref().and_then(|n| Self::outlines(n, text));
        let mut bars = vec![];
        let face = if sheet { body_face.map(str::to_owned).or_else(|| self.sheet_face(t)) } else { own.as_deref().and_then(Self::face) };
        let named = face.is_some();
        let mut laid_line_nm: Option<i64> = None;
        if let Some(face) = face.filter(|_| {
            !text.is_empty()
                && p.x1 > 0
                && p.y1 > 0
                && (font.is_none() || self.kind == KB_DOC_BOARD)
        }) && let Some(laid) = self.laid_out(p, face, text, angle)?
        {
            if laid.line > 0 {
                laid_line_nm = Some(laid.line);
            }
            if font.is_none() {
                // KiCad sets a free text on a sheet to where a field would have it.
                let up = if sheet && self.is_raised(t) { ((laid.line - p.y1) as f64 * 0.4).round() } else { 0. };
                let (s, c) = angle.to_radians().sin_cos();
                let by = [p.x0 - (up * s).round() as i64, p.y0 - (up * c).round() as i64];
                let lines = |all: &[Vec<i64>]| all.iter().map(|l| l.chunks_exact(2).map(|q| xy(q[0] + by[0], q[1] + by[1])).collect()).collect::<Vec<Vec<XY>>>();
                (font, bars) = (Some(lines(&laid.rings)), lines(&laid.bars));
            }
        }
        if !named && font.is_none() && !sheet {
            let mut known = self.fonts.plain.borrow_mut();
            if known.0 != self.rev {
                *known = (self.rev, HashSet::new());
            }
            known.1.insert(key);
        }
        let outlined = font.is_some();
        let lines = font.map_or_else(|| self.strokes(p, text, angle), Ok)?;
        if lines.is_empty() && bars.is_empty() {
            return Ok((vec![], None));
        }
        let pen = self.pen(p);
        let level_box = (self.kind == KB_DOC_BOARD).then(|| {
            let origin = xy(p.x0, p.y0);
            let (s, c) = angle.to_radians().sin_cos();
            let mut u_min = f64::MAX;
            let mut u_max = f64::MIN;
            for &[x, y] in lines.iter().chain(&bars).flatten() {
                let dx = x - origin[0];
                let dy = y - origin[1];
                let u = dx * c - dy * s;
                u_min = u_min.min(u);
                u_max = u_max.max(u);
            }
            let gw = mm(p.x1).max(0.0);
            let gh = mm(p.y1).max(0.0);
            let spacing = if p.y2 > 0 { mm(p.y2) } else { 1.0 };
            let local = compute_level_box(
                text,
                gw,
                gh,
                pen,
                spacing,
                p.flags,
                u_min,
                u_max,
                laid_line_nm.map(mm),
            );
            (origin, s, c, local)
        });
        let letters = |lines: Vec<Vec<XY>>, cut| if outlined {
            let over = (!bars.is_empty()).then(|| (Shape::Strokes(bars.clone().into(), pen, mm(p.y1), String::new()), cut));
            lines.into_iter().map(|l| (Shape::Polygon(l.into(), crate::canvas::INK_FILL), cut)).chain(over).collect()
        } else {
            vec![(Shape::Strokes(lines.into(), pen, mm(p.y1), text.to_owned()), cut)]
        };
        if p.flags & KB_FLAG_KNOCKOUT == 0 || lines.is_empty() {
            return Ok((letters(lines, false), level_box));
        }
        // The plate runs along the text, with KiCad's margin around it.
        let margin = if outlined { 0. } else { pen * 0.5 } + (pen * 0.5).max(mm(p.y1) / 9.);
        let (s, c) = angle.to_radians().sin_cos();
        let mut area = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for &[x, y] in lines.iter().chain(&bars).flatten() {
            let [u, v] = [x * c - y * s, x * s + y * c];
            area = [area[0].min(u), area[1].min(v), area[2].max(u), area[3].max(v)];
        }
        let [l, t, r, b] = [area[0] - margin, area[1] - margin, area[2] + margin, area[3] + margin];
        let plate = [[l, t], [r, t], [r, b], [l, b]].map(|[u, v]| [u * c + v * s, v * c - u * s]);
        let mut shapes = vec![(Shape::Polygon(plate.into(), crate::canvas::INK_FILL), false)];
        shapes.extend(letters(lines, true));
        Ok((shapes, level_box))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct LibraryOutlineKey {
    text: String,
    face: String,
    width_nm: i64,
    height_nm: i64,
    angle_u: i64,
    spacing_u: i64,
    hjust: i8,
    vjust: i8,
    flags: u8,
    brought: u64,
}

/// Lay out a library editor text in an outline/TrueType font via Blood's `TextOutlines` helper,
/// cached by glyph parameters and embedded-font digest so pan/zoom frames stay O(1). Returns `None`
/// if Blood is unavailable or cannot resolve `face`, letting the caller fall back to Newstroke.
#[allow(clippy::too_many_arguments)]
pub(super) fn outline_text(
    at: XY,
    text: &str,
    face: &str,
    wide_mm: f64,
    high_mm: f64,
    angle_deg: f64,
    hjust: i64,
    vjust: i64,
    bold: bool,
    italic: bool,
    mirror: bool,
    spacing: f64,
    files: &str,
) -> Option<(Vec<Vec<XY>>, Vec<Vec<XY>>)> {
    if text.is_empty() || face.is_empty() || face == "KiCad Font" || wide_mm <= 0. || high_mm <= 0. {
        return None;
    }
    let width_nm = units(wide_mm).ok()?;
    let height_nm = units(high_mm).ok()?;
    let angle_u = units(angle_deg).ok()?;
    let spacing = if spacing > 0. { spacing } else { 1. };
    let spacing_u = units(spacing).ok()?;
    let mut mark = DefaultHasher::new();
    files.hash(&mut mark);
    let brought = mark.finish();
    let key = LibraryOutlineKey {
        text: text.to_owned(),
        face: face.to_owned(),
        width_nm,
        height_nm,
        angle_u,
        spacing_u,
        hjust: hjust.clamp(-1, 1) as i8,
        vjust: vjust.clamp(-1, 1) as i8,
        flags: (bold as u8) | ((italic as u8) << 1) | ((mirror as u8) << 2),
        brought,
    };
    static CACHE: std::sync::OnceLock<std::sync::Mutex<HashMap<LibraryOutlineKey, Option<std::sync::Arc<Drawn>>>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    let drawn = if let Some(hit) = cache.lock().unwrap().get(&key).cloned() {
        hit
    } else {
        #[derive(serde::Deserialize)]
        struct Reply {
            texts: Vec<Drawn>,
        }
        let req = serde_json::json!({
            "texts": [{
                "text": text,
                "face": face,
                "w": width_nm,
                "h": height_nm,
                "angle": angle_deg,
                "hjust": hjust.clamp(-1, 1),
                "vjust": vjust.clamp(-1, 1),
                "bold": bold,
                "italic": italic,
                "mirror": mirror,
                "spacing": spacing,
            }],
            "files": files,
        });
        let Ok(val) = dispatch("TextOutlines", &req) else {
            return None;
        };
        let found = serde_json::from_value::<Reply>(val)
            .ok()
            .and_then(|mut r| r.texts.pop())
            .filter(|d| d.ok && (!d.rings.is_empty() || !d.bars.is_empty()))
            .map(std::sync::Arc::new);
        let mut guard = cache.lock().unwrap();
        if guard.len() >= MAX_DRAWN {
            guard.clear();
        }
        guard.insert(key, found.clone());
        found
    }?;
    let to_world = |all: &[Vec<i64>]| -> Vec<Vec<XY>> {
        all.iter()
            .map(|l| l.chunks_exact(2).map(|q| [at[0] + mm(q[0]), at[1] + mm(q[1])]).collect())
            .collect()
    };
    Some((to_world(&drawn.rings), to_world(&drawn.bars)))
}

#[allow(clippy::too_many_arguments)]
fn compute_level_box(
    text: &str,
    gw: f64,
    gh: f64,
    pen: f64,
    spacing: f64,
    flags: u32,
    u_min: f64,
    u_max: f64,
    outline_line_mm: Option<f64>,
) -> [f64; 4] {
    let mut rows: Vec<&str> = text.split('\n').collect();
    if rows.len() > 1 && rows.last().is_some_and(|r| r.is_empty()) {
        rows.pop();
    }
    if let Some(first_h) = outline_line_mm.filter(|&h| h > 0.0) {
        // Named-face outline font (`common/font/font.cpp:455-468`, `common/eda_text.cpp:794-800`): `Drawn.line` already includes first-line overbar height
        // and excludes stroke-only `3*pen` / `1.17` inflation; multiline pitch omits `0.9583`.
        let step = gh * 1.68 * spacing;
        let h = first_h + step * (rows.len().saturating_sub(1) as f64);
        let y0 = if flags & KB_FLAG_TOP != 0 {
            0.0
        } else if flags & KB_FLAG_BOTTOM != 0 {
            -h
        } else {
            -h * 0.5
        };
        let x0 = if u_min <= u_max { u_min } else { 0.0 };
        let x1 = if u_min <= u_max { u_max } else { 0.0 };
        return [x0, y0, x1, y0 + h];
    }
    let half_edge = (pen * 1.5).max(0.0);
    let edge = half_edge * 2.0;
    let mut w = 0.0f64;
    let mut first_h_scale = 0.0f64;
    for (idx, r) in rows.iter().enumerate() {
        let (row_w, row_h_scale) = stroke_row_extents(r, gw);
        if idx == 0 {
            first_h_scale = row_h_scale;
        }
        w = w.max(row_w + edge);
    }
    let tall = gh * first_h_scale + edge;
    let fudge = tall * 0.17;
    let step = gh * 1.68 * 0.9583 * spacing;
    let mut h = tall + fudge + step * (rows.len().saturating_sub(1) as f64);
    if rows.first().is_some_and(|r| r.contains("~{")) {
        h += tall / 6.0;
    }
    let y0 = if flags & KB_FLAG_TOP != 0 {
        -fudge
    } else if flags & KB_FLAG_BOTTOM != 0 {
        fudge - h
    } else {
        -h * 0.5
    };
    let (x0, x1) = if w > 0.0 {
        let lean = if flags & KB_FLAG_ITALIC != 0 { gh * 0.125 } else { 0.0 };
        let mirrored = flags & KB_FLAG_MIRROR != 0;
        let x0 = if flags & KB_FLAG_LEFT != 0 {
            if mirrored { -(w - lean) } else { 0.0 }
        } else if flags & KB_FLAG_RIGHT != 0 {
            if !mirrored { -(w - lean) } else { 0.0 }
        } else {
            -(w - lean) * 0.5
        };
        (x0, x0 + w)
    } else if u_min <= u_max {
        (u_min - half_edge, u_max + half_edge)
    } else {
        (-half_edge, half_edge)
    };
    [x0, y0, x1, y0 + h]
}

/// KiCad 17.4 stroke-font single-row width (before `edge = 3*pen`) and first-line height scale
/// (`common/font/stroke_font.cpp:204-237`, `pkg/kicad_plot/src/text.blood:223-282`), supporting
/// non-compounding `0.8` sub/sup scaling (`sub` takes precedence over `sup`), per-run `0.2*scale`
/// trailing trim, and per-run 4-column tab stops.
fn stroke_row_extents(row: &str, gw: f64) -> (f64, f64) {
    if row.is_empty() {
        return (0.0, 0.0);
    }
    let space = crate::canvas::text_width(" ");
    let mut cx = 0.0f64;
    let mut max_w = 0.0f64;
    let mut max_h_scale = 0.0f64;
    let mut stack: Vec<(bool, bool)> = vec![(false, false)];
    let bytes = row.as_bytes();
    let mut i = 0usize;

    let flush_run = |run_text: &str,
                     sub: bool,
                     sup: bool,
                     cx: &mut f64,
                     max_w: &mut f64,
                     max_h_scale: &mut f64| {
        if run_text.is_empty() {
            return;
        }
        let scale = if sub || sup { 0.8 } else { 1.0 };
        let run_start = *cx;
        let mut count: i64 = 0;
        let mut char_buf = [0u8; 4];
        for c in run_text.chars() {
            if c == '\t' {
                count = (count / 4 + 1) * 4 - 1;
                let mut next = run_start + gw * (count as f64 + space);
                while gw > 0.0 && next <= *cx {
                    count += 4;
                    next += gw * 4.0;
                }
                *cx = next;
            } else {
                let s = c.encode_utf8(&mut char_buf);
                *cx += crate::canvas::text_width(s) * gw * scale;
            }
            count += 1;
        }
        *max_w = max_w.max((*cx - gw * scale * 0.2).max(0.0));
        let h_scale = if sub {
            0.68
        } else if sup {
            1.08
        } else {
            1.0
        };
        *max_h_scale = max_h_scale.max(h_scale);
    };

    let skip_literal_ident_brace = |j: usize| -> Option<usize> {
        if bytes.get(j) != Some(&b'{') {
            return None;
        }
        let first = *bytes.get(j + 1)?;
        if !(first.is_ascii_alphabetic() || first == b'_') {
            return None;
        }
        let mut k = j + 2;
        while k < bytes.len() && (bytes[k].is_ascii_alphanumeric() || bytes[k] == b'_') {
            k += 1;
        }
        (bytes.get(k) == Some(&b'}')).then_some(k + 1)
    };

    let has_matching_close = |start: usize| -> bool {
        let mut depth = 1usize;
        let mut j = start;
        while j < bytes.len() {
            if j + 1 < bytes.len() && bytes[j + 1] == b'{' && matches!(bytes[j], b'~' | b'_' | b'^') {
                depth += 1;
                j += 2;
            } else if let Some(after) = skip_literal_ident_brace(j) {
                j = after;
            } else if bytes[j] == b'}' {
                depth -= 1;
                if depth == 0 {
                    return true;
                }
                j += 1;
            } else {
                j += 1;
            }
        }
        false
    };

    let mut run_begin = 0usize;
    while i < bytes.len() {
        let (sub, sup) = *stack.last().unwrap_or(&(false, false));
        if i + 1 < bytes.len()
            && bytes[i + 1] == b'{'
            && matches!(bytes[i], b'~' | b'_' | b'^')
            && has_matching_close(i + 2)
        {
            flush_run(&row[run_begin..i], sub, sup, &mut cx, &mut max_w, &mut max_h_scale);
            let next_sub = sub || bytes[i] == b'_';
            let next_sup = sup || bytes[i] == b'^';
            stack.push((next_sub, next_sup));
            i += 2;
            run_begin = i;
        } else if let Some(after) = skip_literal_ident_brace(i) {
            i = after;
        } else if bytes[i] == b'}' && stack.len() > 1 {
            flush_run(&row[run_begin..i], sub, sup, &mut cx, &mut max_w, &mut max_h_scale);
            stack.pop();
            i += 1;
            run_begin = i;
        } else {
            let ch_len = row[i..].chars().next().map_or(1, char::len_utf8);
            i += ch_len;
        }
    }
    let (sub, sup) = *stack.last().unwrap_or(&(false, false));
    flush_run(&row[run_begin..], sub, sup, &mut cx, &mut max_w, &mut max_h_scale);
    (max_w, max_h_scale)
}

#[cfg(test)]
#[path = "board_text_tests.rs"]
mod tests;

#[cfg(test)]
mod level_box_tests {
    use super::*;

    #[test]
    fn outline_font_level_box_matches_tx_and_plus_boundaries() {
        // Paired Feather Ubuntu Sans bold controls:
        // 1. TX: gh=0.8, pen=0.16, Drawn.line=1.347437 mm centered at y=113.33 ->
        //    y_min = 112.656282; at y=112.07 gap=0.586282 mm -> 8 px/mm (0.625) hits, 9 px/mm (0.5556) misses.
        let tx = compute_level_box("TX", 0.7, 0.8, 0.16, 1.0, 0, -0.628, 0.628, Some(1.347437));
        let tx_gap = (113.33 + tx[1]) - 112.07;
        assert!((tx_gap - 0.5862815).abs() < 1e-5, "TX gap: {tx_gap}");
        assert!(tx_gap <= 5.0 / 8.0 && tx_gap > 5.0 / 9.0);
        // No 1.5*pen stroke padding on X for outline fonts.
        assert!((tx[0] - -0.628).abs() < 1e-9 && (tx[2] - 0.628).abs() < 1e-9);

        // 2. "+": gh=2.0, pen=0.16, Drawn.line=3.368596 mm centered at y=102.855 ->
        //    y_max = 104.539298; at y=105.085 gap=0.545702 mm -> 9 px/mm (0.5556) hits, 10 px/mm (0.500) misses.
        let plus = compute_level_box("+", 2.0, 2.0, 0.16, 1.0, 0, -0.5, 0.5, Some(3.368596));
        let plus_gap = 105.085 - (102.855 + plus[3]);
        assert!((plus_gap - 0.545702).abs() < 1e-5, "+ gap: {plus_gap}");
        assert!(plus_gap <= 5.0 / 9.0 && plus_gap > 5.0 / 10.0);

        // 3. Outline overbar does NOT double-add tall/6, and multiline uses 1.68 without 0.9583.
        let ov = compute_level_box("~{RST}\nL2", 1.0, 1.0, 0.15, 1.0, 0, -1.0, 1.0, Some(1.8));
        assert!(((ov[3] - ov[1]) - (1.8 + 1.68)).abs() < 1e-9, "outline multiline h: {}", ov[3] - ov[1]);

        // 4. Stroke font C5 exact KiCad 10.0.8 box: w=2.202381 mm, h=1.6965 mm.
        let c5 = compute_level_box("C5", 1.0, 1.0, 0.15, 1.0, 0, -0.875, 0.875, None);
        assert!(((c5[3] - c5[1]) - 1.6965).abs() < 1e-9, "stroke C5 h: {}", c5[3] - c5[1]);
        assert!(((c5[2] - c5[0]) - 2.202381).abs() < 1e-5, "stroke C5 w: {}", c5[2] - c5[0]);

        // 5. Stroke font mixer R6, StickHub USB3, video R12:
        //    R6 centred at (152.2, 103.0), click at (150.525, 102.8) -> horizontal gap 0.573810 mm <= 0.625 mm!
        let r6 = compute_level_box("R6", 1.0, 1.0, 0.15, 1.0, KB_FLAG_MIRROR, 0.0, 0.0, None);
        let r6_gap = (152.2 + r6[0]) - 150.525;
        assert!((r6_gap - 0.573810).abs() < 1e-5, "mixer R6 gap: {r6_gap}");
        assert!(r6_gap <= 5.0 / 8.5 && r6_gap > 5.0 / 9.0);
        let usb3 = compute_level_box("USB3", 1.0, 1.0, 0.15, 1.0, 0, 0.0, 0.0, None);
        assert!(((usb3[2] - usb3[0]) - 4.202381).abs() < 1e-5, "USB3 w: {}", usb3[2] - usb3[0]);
        let r12 = compute_level_box("R12", 1.0, 1.0, 0.15, 1.0, KB_FLAG_MIRROR, 0.0, 0.0, None);
        assert!(((r12[2] - r12[0]) - 3.154762).abs() < 1e-5, "R12 w: {}", r12[2] - r12[0]);

        // 6. Left / Right / mirror alignment (`board.blood:4020-4026`).
        let left = compute_level_box("C5", 1.0, 1.0, 0.15, 1.0, KB_FLAG_LEFT, 0.0, 0.0, None);
        assert!(left[0].abs() < 1e-9 && (left[2] - 2.202381).abs() < 1e-5);
        let left_mir = compute_level_box("C5", 1.0, 1.0, 0.15, 1.0, KB_FLAG_LEFT | KB_FLAG_MIRROR, 0.0, 0.0, None);
        assert!((left_mir[0] + 2.202381).abs() < 1e-5 && left_mir[2].abs() < 1e-9);

        // 7. Sub/superscript, nested script & overbar.
        let check_wh = |s: &str, ew: f64, eh: f64| {
            let b = compute_level_box(s, 1.0, 1.0, 0.15, 1.0, 0, 0.0, 0.0, None);
            let (w, h) = (b[2] - b[0], b[3] - b[1]);
            assert!((w - ew).abs() < 1e-5, "{s}: w={w} expected {ew}");
            assert!((h - eh).abs() < 1e-5, "{s}: h={h} expected {eh}");
        };
        check_wh("_{0}", 1.051905, 1.322100);
        check_wh("^{0}", 1.051905, 1.790100);
        check_wh("D_{0}", 2.051905, 1.696500);
        check_wh("D^{0}", 2.051905, 1.790100);
        check_wh("^{_{0}}", 1.051905, 1.322100);
        check_wh("_{^{0}}", 1.051905, 1.322100);
        check_wh("_{0_{0}}", 1.813810, 1.322100);
        check_wh("~{_{00}}", 1.813810, 1.510433);
        check_wh("_{~{00}}", 1.813810, 1.510433);

        // 8. Per-run 4-column tab stops (`stroke_font.cpp:204-237`).
        let check_w = |s: &str, ew: f64| {
            let b = compute_level_box(s, 1.0, 1.0, 0.15, 1.0, 0, 0.0, 0.0, None);
            let w = b[2] - b[0];
            assert!((w - ew).abs() < 1e-5, "{s:?}: w={w} expected {ew}");
        };
        check_w("a\tb", 4.916666);
        check_w("iii\tb", 4.916666);
        check_w("iiii\tb", 8.916666);
        check_w("a\t\tb", 8.916666);
        check_w("a~{b}\tb", 6.726190);
        check_w("a_{b}\tb", 6.545238);
        check_w("a_{b\tb}", 5.680476);
        check_w("a\tiiii\tb", 12.916666);
        check_w("a\t0000\tb", 12.916666);

        // Unclosed markup opener stays literal and `{identifier}` stays literal inside scripts
        //.
        let unclosed = compute_level_box("D_{0", 1.0, 1.0, 0.15, 1.0, 0, 0.0, 0.0, None);
        let closed = compute_level_box("D_{0}", 1.0, 1.0, 0.15, 1.0, 0, 0.0, 0.0, None);
        assert!(
            ((unclosed[2] - unclosed[0]) - (closed[2] - closed[0]) - 1.579048).abs() < 1e-4,
            "unclosed D_{{0 must be literal (+1.579048 mm wider than D_{{0}}): {} vs {}",
            unclosed[2] - unclosed[0],
            closed[2] - closed[0]
        );
        check_wh("_{a{foo}b}", 4.709049, 1.322100);
        check_wh("_{a{42}b}", 4.602382, 1.696500);
        check_wh("D_{A^{b}c", 5.116668, 1.790100);
        check_w("D_{A{b}c}", 4.451904);

        // 9. Multiline width across all rows, height/overbar from row 1 only.
        check_wh("A\n^{00}", 1.813810, 3.306444);
        check_wh("^{00}\nA", 1.813810, 3.400044);
        check_wh("_{0}\n^{00}", 1.813810, 2.932044);
        check_wh("A\n~{00}", 2.154762, 3.306444);
        check_wh("~{00}\nA", 2.154762, 3.548110);
    }
}
