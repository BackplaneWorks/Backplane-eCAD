//! What the symbol and footprint editors share: the open file with its undo history, geometry on KiCad's
//! nodes, hit-testing, and the GPUI view. `symbol_editor` and `footprint_editor` say how each format draws,
//! which tools it has and which fields its items carry.
use super::{corners::{Figure, Oval}, tools::Mirror};
use super::sexpr::{self, Sexpr, atom, list, num, quote};
use crate::{
    canvas::{self, Item, Rect, Shape, XY},
    engine::{LengthUnit, Stamp, dimensions},
    ui::icons::Icon,
};
use std::{
    collections::BTreeSet,
    hash::{BuildHasher, Hash, Hasher},
    path::{Path, PathBuf},
};

mod fp_crud;
pub(crate) use view::flatten_symbol;
mod view;
pub use view::{LibraryEditor, LibraryEvent, place_pads};

/// Where a node sits inside its symbol or footprint: `outer` is 0 for a direct child, else the index of the
/// unit that holds it; `inner` is the index within that list. Neither inner index is ever 0 (the keyword).
pub fn id(outer: usize, inner: usize) -> u64 {
    (outer as u64) << 32 | inner as u64
}

pub fn node(cell: &Sexpr, id: u64) -> Option<&Sexpr> {
    let (outer, inner) = ((id >> 32) as usize, id as u32 as usize);
    let parent = if outer == 0 { cell } else { cell.items().get(outer)? };
    parent.items().get(inner).filter(|n| !n.items().is_empty())
}

pub fn node_mut(cell: &mut Sexpr, id: u64) -> Option<&mut Sexpr> {
    node(cell, id)?;
    let (outer, inner) = ((id >> 32) as usize, id as u32 as usize);
    let parent = if outer == 0 { cell } else { &mut cell.items_mut()[outer] };
    parent.items_mut().get_mut(inner)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    /// A pin in a symbol, a pad in a footprint.
    Pin,
    Line,
    Rect,
    Circle,
    Arc,
    Curve,
    Ellipse,
    EllipseArc,
    Polygon,
    Text,
    TextBox,
    /// In a footprint: from one point to another, and for some where the line goes.
    Dimension(dimensions::Kind),
    /// Click pins or pads in turn to number them.
    Number,
    /// Click the point that becomes the origin.
    Origin,
}

impl Tool {
    pub fn icon(self, symbols: bool) -> Icon {
        match self {
            Self::Select => Icon::Select,
            Self::Pin if symbols => Icon::Pin,
            Self::Pin => Icon::Pad,
            Self::Line => Icon::Line,
            Self::Rect => Icon::Rectangle,
            Self::Circle => Icon::Circle,
            Self::Arc => Icon::Arc,
            Self::Curve => Icon::Bezier,
            Self::Ellipse => Icon::Ellipse,
            Self::EllipseArc => Icon::EllipseArc,
            Self::Polygon => Icon::Polygon,
            Self::Text => Icon::Text,
            Self::TextBox => Icon::TextBox,
            Self::Dimension(_) => Icon::Dimension,
            Self::Number => Icon::Annotate,
            Self::Origin => Icon::Origin,
        }
    }

    /// How many points make one, where that is fixed.
    pub fn points(self) -> Option<usize> {
        match self {
            Self::Rect | Self::TextBox | Self::Circle | Self::Ellipse => Some(2),
            Self::Arc => Some(3),
            Self::Dimension(kind) => Some(if kind.barred() { 3 } else { 2 }),
            Self::Curve | Self::EllipseArc => Some(4),
            _ => None,
        }
    }

    /// What the next click does, given how many points are placed.
    pub fn hint(self, placed: usize) -> &'static str {
        match (self, placed) {
            (Self::Select, _) => "",
            (Self::Pin | Self::Text, _) => "Click to place",
            (Self::Line | Self::Polygon, 0) => "Click the first point",
            (Self::Line | Self::Polygon, _) => "Click the next point, double-click or Enter to finish",
            (Self::Rect | Self::TextBox, 0) => "Click a corner",
            (Self::Rect | Self::TextBox, _) => "Click the opposite corner",
            (Self::Circle, 0) => "Click the centre",
            (Self::Circle, _) => "Click the edge",
            // `Pen::hint` knows more.
            (Self::Arc, _) => "Click the points of the arc",
            (Self::Curve, 0) => "Click the start",
            (Self::Curve, 1) => "Click the way it sets off",
            (Self::Curve, 2) => "Click the end",
            (Self::Curve, _) => "Click the way it would go on",
            (Self::Ellipse | Self::EllipseArc, 0) => "Click a corner of the ellipse's box",
            (Self::Ellipse | Self::EllipseArc, 1) => "Click the opposite corner",
            (Self::EllipseArc, 2) => "Click towards the start",
            (Self::Ellipse | Self::EllipseArc, _) => "Click towards the end",
            (Self::Dimension(dimensions::Kind::Center | dimensions::Kind::Radial), 0) => "Click the centre",
            (Self::Dimension(dimensions::Kind::Center), _) => "Click how far its arms reach",
            (Self::Dimension(dimensions::Kind::Radial), _) => "Click a point on the circle",
            (Self::Dimension(dimensions::Kind::Leader), 0) => "Click what it points at",
            (Self::Dimension(dimensions::Kind::Leader), _) => "Click where the text begins",
            (Self::Dimension(_), 0) => "Click where it measures from",
            (Self::Dimension(_), 1) => "Click where it measures to",
            (Self::Dimension(_), _) => "Click where its line goes",
            (Self::Number, _) => "Click each one in order",
            (Self::Origin, _) => "Click the new origin",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    Text,
    Number,
    /// A length stored in mm in the file, shown and parsed in the editor's active `LengthUnit`.
    Length,
    Choice(&'static [&'static str]),
    /// `(key yes)`, a bare `key`, or absent.
    Flag,
    /// A number the file leaves out until it is set. Setting it to nothing takes it out again.
    Optional,
    /// An optional length stored in mm in the file, shown and parsed in the editor's active `LengthUnit`.
    OptionalLength,
    /// One word among the items of the list at `path`. Words of the same group replace each other.
    Word(&'static str, &'static [&'static str]),
    /// `(key token)` chosen by label. The empty token means the list is absent.
    Named(&'static [(&'static str, &'static str)]),
    /// `(color r g b a)`, typed as `#RRGGBB`.
    Color,
}

/// KiCad's line styles.
pub const LINES: FieldKind =
    FieldKind::Named(&[("default", "default"), ("solid", "solid"), ("dash", "dash"), ("dot", "dot"), ("dash_dot", "dash-dot"), ("dash_dot_dot", "dash-dot-dot")]);

/// One editable value: argument `index` of the list reached through `path`.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub label: String,
    pub path: Vec<&'static str>,
    pub index: usize,
    pub kind: FieldKind,
    pub value: String,
}

pub fn field(node: &Sexpr, label: &str, path: &[&'static str], index: usize, kind: FieldKind) -> Option<Field> {
    let yes = |on| if on { "yes".to_string() } else { "no".to_string() };
    let value = match kind {
        FieldKind::Flag => yes(node.at(&path[..path.len() - 1]).is_some_and(|h| h.flag(path[path.len() - 1]))),
        FieldKind::Word(word, _) => yes(node.at(path).is_some_and(|n| n.items()[1..].iter().any(|w| w.text() == word))),
        FieldKind::Optional | FieldKind::OptionalLength => node.at(path).map(|n| n.arg(index)).unwrap_or_default(),
        FieldKind::Named(options) => {
            let token = node.at(path).map(|n| n.arg(index));
            let found = options.iter().find(|o| token.as_deref().unwrap_or("") == o.0);
            // A bare `(key)` means the first real choice.
            let found = if token.as_deref() == Some("") { options.iter().find(|o| !o.0.is_empty()) } else { found };
            found.map_or_else(|| token.unwrap_or_default(), |o| o.1.into())
        }
        FieldKind::Number | FieldKind::Length => {
            let written = node.at(path)?.arg(index);
            if written.is_empty() { "0".into() } else { written }
        }
        FieldKind::Color => {
            node.at(&path[..path.len() - 1])?;
            crate::engine::color_name(node.at(path))
        }
        FieldKind::Text | FieldKind::Choice(_) => node.at(path)?.arg(index),
    };
    Some(Field { label: label.into(), path: path.to_vec(), index, kind, value })
}

/// The child list `key` of `node`, made if absent. It goes with the settings KiCad writes before the drawing.
fn ensure<'a>(node: &'a mut Sexpr, key: &str) -> &'a mut Sexpr {
    if node.get(key).is_none() {
        let content = |n: &Sexpr| matches!(n.key(), "property" | "pad" | "symbol" | "uuid" | "zone" | "model") || n.key().starts_with("fp_");
        let at = node.items().iter().position(content).unwrap_or(node.items().len());
        node.items_mut().insert(at, list(key, []));
    }
    node.get_mut(key).expect("it was just made")
}

/// Format a length in `unit`, matching `tool_options::shown`.
pub(crate) fn shown_length(mm: f64, unit: LengthUnit) -> String {
    super::pane::shown_length(mm, unit)
}

/// Format a field's raw stored value for display in `unit`.
pub fn format_field_value(f: &Field, unit: LengthUnit) -> String {
    if matches!(f.kind, FieldKind::Length | FieldKind::OptionalLength)
        && let Ok(mm) = f.value.trim().parse::<f64>()
        && mm.is_finite()
    {
        return shown_length(mm, unit);
    }
    f.value.clone()
}

pub fn set_field(node: &mut Sexpr, f: &Field, value: &str) -> Result<(), String> {
    set_field_in(node, f, value, LengthUnit::Mm)
}

pub fn set_field_in(node: &mut Sexpr, f: &Field, value: &str, unit: LengthUnit) -> Result<(), String> {
    let missing = || format!("{} is no longer there", f.label);
    if f.path == [dimensions::DIMENSION] {
        let mut d = dimensions::Dimension::read(node).ok_or_else(missing)?;
        let converted;
        let written = if f.kind == FieldKind::Length {
            let v = crate::engine::length_in(value.trim(), unit).map_err(|_| format!("{} must be a number", f.label))?;
            if !v.is_finite() || v.abs() > 10_000. {
                return Err(format!("{} is out of range", f.label));
            }
            converted = num(v).text();
            converted.as_str()
        } else {
            value
        };
        if !d.set(&f.label, written)? {
            return Err(missing());
        }
        d.write(node);
        return Ok(());
    }
    if let FieldKind::Word(word, group) = f.kind {
        let n = f.path.iter().fold(node, |n, k| ensure(n, k));
        let items = n.items_mut();
        // `layers` holds quoted names, `attr` bare words.
        let new = if word.contains('.') { quote(word) } else { atom(word) };
        let old = |i: &Sexpr| i.text() == word || (value == "yes" && group.contains(&i.text().as_str()));
        let keep = items.remove(0);
        items.retain(|i| !old(i));
        if value == "yes" {
            items.push(new);
        }
        items.insert(0, keep);
        return Ok(());
    }
    if matches!(f.kind, FieldKind::Optional | FieldKind::OptionalLength | FieldKind::Named(_)) {
        let (key, parents) = f.path.split_last().ok_or_else(missing)?;
        let token = match f.kind {
            FieldKind::Named(options) => {
                let o = options.iter().find(|o| o.1 == value).ok_or_else(|| format!("{value} is not a choice"))?;
                (!o.0.is_empty()).then(|| atom(o.0))
            }
            _ if value.trim().is_empty() => None,
            FieldKind::OptionalLength => {
                let v = crate::engine::length_in(value.trim(), unit).map_err(|_| format!("{} must be a number", f.label))?;
                if !v.is_finite() || v.abs() > 10_000. {
                    return Err(format!("{} is out of range", f.label));
                }
                Some(num(v))
            }
            _ => {
                let v: f64 = value.trim().parse().map_err(|_| format!("{} must be a number", f.label))?;
                if !v.is_finite() || v.abs() > 10_000. {
                    return Err(format!("{} is out of range", f.label));
                }
                Some(num(v))
            }
        };
        let n = parents.iter().fold(node, |n, k| ensure(n, k));
        match token {
            Some(t) => {
                let items = ensure(n, key).items_mut();
                items.truncate(1);
                items.push(t);
            }
            None => n.items_mut().retain(|c| c.key() != *key),
        }
        return Ok(());
    }
    if f.kind == FieldKind::Color {
        let new = crate::engine::read_color(value.trim())?;
        let (key, parents) = f.path.split_last().ok_or_else(missing)?;
        let n = parents.iter().fold(node, |n, k| ensure(n, k));
        n.items_mut().retain(|c| c.key() != *key);
        if parents == ["fill"] {
            // Only this kind of fill and the hatches have a colour.
            let old = n.get("type").map(|t| t.arg(0)).unwrap_or_default();
            if !old.ends_with("hatch") {
                n.set(list("type", [atom(if new.is_some() { "color" } else if old == "color" { "none" } else { &old })]));
            }
        }
        n.items_mut().extend(new);
        return Ok(());
    }
    if f.kind == FieldKind::Flag {
        let (key, parents) = f.path.split_last().ok_or_else(missing)?;
        let n = parents.iter().fold(node, |n, k| ensure(n, k));
        n.items_mut().retain(|c| !matches!(c, Sexpr::Atom(a) if a == key));
        if value == "yes" || n.get(key).is_some() {
            n.set(list(key, [atom(if value == "yes" { "yes" } else { "no" })]));
        }
        return Ok(());
    }
    let token = match &f.kind {
        FieldKind::Number | FieldKind::Length => {
            let v: f64 = if f.kind == FieldKind::Length {
                crate::engine::length_in(value.trim(), unit).map_err(|_| format!("{} must be a number", f.label))?
            } else {
                value.trim().parse().map_err(|_| format!("{} must be a number", f.label))?
            };
            if !v.is_finite() || v.abs() > 10_000. {
                return Err(format!("{} is out of range", f.label));
            }
            if v <= 0. && matches!(f.path.last(), Some(&("size" | "drill" | "major_radius" | "minor_radius"))) {
                return Err(format!("{} must be more than 0", f.label));
            }
            if v < 0. && matches!(f.path.last(), Some(&("length" | "radius" | "width"))) {
                return Err(format!("{} cannot be negative", f.label));
            }
            // A pin's texts have one size, which the file gives as height and width.
            if f.path.ends_with(&["font", "size"]) && node.key() == "pin" {
                let size = f.path.iter().try_fold(&mut *node, |n, k| n.get_mut(k)).ok_or_else(missing)?;
                *size = list("size", [num(v), num(v)]);
            }
            num(v)
        }
        FieldKind::Choice(options) if options.contains(&value) => atom(value),
        FieldKind::Choice(_) => return Err(format!("{value} is not a {}", f.label.to_lowercase())),
        _ => quote(value),
    };
    if f.path == ["fill", "type"] && let Some(fill) = node.get_mut("fill") {
        match value {
            "color" if fill.get("color").is_none() => fill.items_mut().push(list("color", [255., 255., 194., 1.].map(num))),
            "none" | "outline" | "background" => fill.items_mut().retain(|c| c.key() != "color"),
            _ => {}
        }
    }
    let mut n = node;
    for k in &f.path {
        n = n.get_mut(k).ok_or_else(missing)?;
    }
    let items = n.items_mut();
    while items.len() < f.index + 2 {
        items.push(num(0.));
    }
    items[f.index + 1] = token;
    Ok(())
}

/// What differs between the two formats.
pub trait Kind {
    fn tools(&self) -> &'static [(Tool, &'static str, &'static str)];
    /// Symbol files run Y up, footprints Y down like the canvas.
    fn y(&self) -> f64;
    fn grid(&self) -> f64;
    fn draw(&self, doc: &LibDoc, cell: &Sexpr, unit: Unit) -> Vec<Item>;
    /// A new node from the clicked points (file coordinates), and the id of the unit it belongs in.
    /// `layer` is where a footprint's drawing goes.
    fn create(&self, cell: &mut Sexpr, tool: Tool, points: &[XY], unit: Unit, layer: &str) -> Option<u64>;
    /// Where copies go: 0 for the cell itself, else the index of the unit's list, made if absent.
    fn holder(&self, cell: &mut Sexpr, unit: Unit) -> usize;
    /// The pins or pads, for the table: id and unit number (0 when shared by all units).
    fn rows(&self, cell: &Sexpr) -> Vec<(u64, u32)>;
    /// Labels of the fields the table shows, and their widths.
    fn columns(&self) -> &'static [(&'static str, f32)];
    fn check(&self, cell: &Sexpr) -> Vec<Problem>;
    /// The fields of an item, or of the whole symbol or footprint for `None`.
    fn fields(&self, cell: &Sexpr, id: Option<u64>) -> Vec<Field>;
    /// Called on every changed cell, to keep names that must agree in step.
    fn settle(&self, before: &Sexpr, after: &mut Sexpr);
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub error: bool,
    pub text: String,
    /// The item to select, if it is about one.
    pub id: Option<u64>,
}

/// The number of a pin or pad.
pub fn number(n: &Sexpr) -> Option<String> {
    match n.key() {
        "pad" => Some(n.arg(0)),
        "pin" => Some(n.get("number")?.arg(0)),
        _ => None,
    }
}

pub fn set_number(n: &mut Sexpr, value: &str) {
    let holder = if n.key() == "pin" { n.get_mut("number") } else { Some(n) };
    if let Some(slot) = holder.and_then(|h| h.items_mut().get_mut(1)) {
        *slot = quote(value);
    }
}

/// Copies of an item get identities of their own.
pub fn renew(n: &mut Sexpr) {
    for key in ["uuid", "tstamp"] {
        if let Some(u) = n.get_mut(key) {
            u.items_mut()[1] = uuid();
        }
    }
}

/// The number after this one: `7` to `8`, `A9` to `A10`. Without digits it gains a 1.
pub fn following(number: &str) -> String {
    let head = number.trim_end_matches(|c: char| c.is_ascii_digit());
    let next = number[head.len()..].parse::<u64>().map_or(1, |n| n.saturating_add(1));
    format!("{head}{next}")
}

/// Sorts `A2` before `A10`.
pub fn natural(s: &str) -> (String, u64) {
    let head = s.trim_end_matches(|c: char| c.is_ascii_digit());
    (head.into(), s[head.len()..].parse().unwrap_or(0))
}

/// The part of a multi-unit symbol on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unit {
    pub number: u32,
    pub style: u32,
}

enum Change {
    Swap(Vec<(usize, Sexpr)>),
    Insert(usize, Sexpr),
    Remove(usize),
    InsertMany(usize, Vec<Sexpr>),
    RemoveMany(usize, usize),
    RenameFootprint { idx: usize, cell: Sexpr, path: PathBuf },
}

/// A symbol library (one cell per top-level node of the file) or a footprint (one cell: the file).
pub struct LibDoc {
    pub path: PathBuf,
    /// The actual file path on disk that `on_disk` and `stamp` belong to; differs from `path`
    /// only while a loaded footprint has a deferred rename (`pcbnew.ModuleEditor.renameFootprint`).
    origin_path: PathBuf,
    /// Remembered Unix permission mode of `origin_path` when opened, so recreating or duplicating
    /// after `origin_path` disappears preserves permissions instead of falling back to `0600`.
    origin_mode: Option<u32>,
    cells: Vec<Sexpr>,
    pub symbols: bool,
    /// The file is a list of cells, as symbol libraries are and as the KiCad fork saves footprints.
    wrapped: bool,
    undo: Vec<(Change, u64)>,
    redo: Vec<(Change, u64)>,
    state: u64,
    saved: u64,
    next: u64,
    on_disk: u64,
    /// The file when it held that. `None` when it has not been looked at.
    stamp: Option<Stamp>,
    /// Which reading of a file this is, as each begins at `state` 0.
    reading: u64,
}

fn next_reading() -> u64 {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Never a `state`: what is here was never saved.
const NEVER: u64 = u64::MAX;

fn digest(bytes: &[u8]) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

impl LibDoc {
    /// Create a library footprint without replacing an existing file, even if a
    /// different editor has saved to the chosen path since the picker closed.
    pub fn create_footprint(mut path: PathBuf) -> Result<Self, String> {
        use std::io::Write;
        if !path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("kicad_mod"))
        {
            path.as_mut_os_string().push(".kicad_mod");
        }
        let name = path.file_stem().and_then(|s| s.to_str()).ok_or("Invalid footprint name")?;
        if name.trim().is_empty() || name.starts_with('.') || name.contains([':', '/', '\\', '"', '<', '>', '|', '?', '*'])
            || name.chars().any(char::is_control)
        {
            return Err("Choose a valid footprint name".into());
        }
        let property = |key: &str, value: &str, y: f64, layer: &str| list("property", [
            quote(key), quote(value), list("at", [num(0.), num(y), num(0.)]),
            list("layer", [quote(layer)]), list("uuid", [uuid()]), font(1.),
        ]);
        let text = list("footprint", [
            quote(name), list("version", [atom("20241229")]), list("generator", [quote("kicad-blood")]),
            list("layer", [quote("F.Cu")]),
            property("Reference", "REF**", -2., "F.SilkS"),
            property("Value", name, 2., "F.Fab"),
        ]).to_file();
        let doc = Self::from_text(&path, &text)?;
        let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        file.persist_noclobber(&path).map_err(|e| format!("Cannot create {}: {}", path.display(), e.error))?;
        let stamp = Stamp::of(&path);
        Ok(Self { stamp, ..doc })
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        // From before it was read, so that a change meanwhile is noticed.
        let stamp = Stamp::of(path);
        #[cfg(unix)]
        let origin_mode = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(path).ok().map(|m| m.permissions().mode() & 0o777)
        };
        #[cfg(not(unix))]
        let origin_mode = None;
        let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        Ok(Self { stamp, origin_mode, ..Self::from_text(path, &text)? })
    }

    pub fn from_text(path: &Path, text: &str) -> Result<Self, String> {
        let root = sexpr::parse(text).map_err(|e| format!("{}: {e}", path.display()))?;
        let symbols = match root.key() {
            "kicad_symbol_lib" => true,
            "footprint" | "module" => false,
            "kicad_footprint_lib" if root.all("footprint").next().is_some() => false,
            other => return Err(format!("{} is not a symbol library or footprint ({other:?})", path.display())),
        };
        let wrapped = matches!(root.key(), "kicad_symbol_lib" | "kicad_footprint_lib");
        let cells = match root {
            Sexpr::List(items) if wrapped => items,
            root => vec![root],
        };
        Ok(Self {
            path: path.into(),
            origin_path: path.into(),
            origin_mode: None,
            cells,
            symbols,
            wrapped,
            undo: vec![],
            redo: vec![],
            state: 0,
            saved: 0,
            next: 0,
            on_disk: digest(text.as_bytes()),
            stamp: None,
            reading: next_reading(),
        })
    }

    /// The symbols or the footprint in the file: cell index and name.
    pub fn parts(&self) -> Vec<(usize, String)> {
        let it = self.cells.iter().enumerate();
        let part = |c: &Sexpr| if self.symbols { c.key() == "symbol" } else { matches!(c.key(), "footprint" | "module") };
        it.filter(|(_, c)| part(c)).map(|(i, c)| (i, c.arg(0))).collect()
    }

    pub fn cell(&self, i: usize) -> Option<&Sexpr> {
        self.cells.get(i)
    }

    pub(crate) fn cells(&self) -> &[Sexpr] {
        &self.cells
    }

    pub(crate) fn file_version(&self) -> Option<u32> {
        let v = if self.wrapped {
            self.cells.iter().find(|c| c.key() == "version")
        } else {
            self.cells.first().and_then(|c| c.get("version"))
        };
        v.and_then(|n| n.arg(0).parse::<u32>().ok())
    }

    pub(crate) fn wrapper_version(&self) -> Option<u32> {
        (self.wrapped && !self.symbols).then(|| self.file_version()).flatten()
    }

    /// How much wider than written a bold text's lines are: files from 20260826 on have the width of plain ones.
    pub fn heavy(&self) -> f64 {
        let version = if self.wrapped { self.cells.iter().find(|c| c.key() == "version") } else { self.cells[0].get("version") };
        if version.and_then(|v| v.num(0)).is_some_and(|v| v >= 20260826.) { 1.6 } else { 1. }
    }

    /// Differs after every change, and is as before once that is undone.
    pub(crate) fn state(&self) -> u64 {
        self.state
    }

    /// `state`, and never that of the same file read at another time.
    pub(crate) fn mark(&self) -> (u64, u64) {
        (self.reading, self.state)
    }

    pub fn dirty(&self) -> bool {
        self.state != self.saved
    }

    fn apply(&mut self, change: Change) -> Change {
        match change {
            Change::Swap(cells) => Change::Swap(
                cells.into_iter().map(|(i, new)| (i, std::mem::replace(&mut self.cells[i], new))).collect(),
            ),
            Change::Insert(i, c) => {
                self.cells.insert(i, c);
                Change::Remove(i)
            }
            Change::Remove(i) => Change::Insert(i, self.cells.remove(i)),
            Change::InsertMany(i, items) => {
                let count = items.len();
                self.cells.splice(i..i, items);
                Change::RemoveMany(i, count)
            }
            Change::RemoveMany(i, count) => {
                let removed: Vec<Sexpr> = self.cells.drain(i..i + count).collect();
                Change::InsertMany(i, removed)
            }
            Change::RenameFootprint { idx, cell, path } => {
                let old_cell = std::mem::replace(&mut self.cells[idx], cell);
                let old_path = std::mem::replace(&mut self.path, path);
                Change::RenameFootprint { idx, cell: old_cell, path: old_path }
            }
        }
    }

    fn commit(&mut self, change: Change) {
        let back = self.apply(change);
        self.undo.push((back, self.state));
        self.redo.clear();
        self.next += 1;
        self.state = self.next;
    }

    pub fn undo(&mut self) -> bool {
        let Some((change, state)) = self.undo.pop() else { return false };
        let forward = self.apply(change);
        self.redo.push((forward, std::mem::replace(&mut self.state, state)));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some((change, state)) = self.redo.pop() else { return false };
        let back = self.apply(change);
        self.undo.push((back, std::mem::replace(&mut self.state, state)));
        true
    }

    /// Replace multiple cells in one atomic undo step. Returns the number of cells changed.
    pub(crate) fn swap_cells(&mut self, swaps: Vec<(usize, Sexpr)>) -> usize {
        let changed: Vec<(usize, Sexpr)> = swaps
            .into_iter()
            .filter(|(i, new)| self.cells.get(*i).is_some_and(|old| old != new))
            .collect();
        let count = changed.len();
        if count > 0 {
            self.commit(Change::Swap(changed));
        }
        count
    }

    /// One undo step. Nothing is recorded when `edit` fails or changes nothing.
    pub fn edit<T>(
        &mut self,
        kind: &dyn Kind,
        i: usize,
        edit: impl FnOnce(&mut Sexpr) -> Result<T, String>,
    ) -> Result<T, String> {
        let before = self.cells.get(i).ok_or("Nothing is open")?;
        let mut after = before.clone();
        let out = edit(&mut after)?;
        if after == *before {
            return Ok(out);
        }
        kind.settle(before, &mut after);
        let (old, new) = (before.arg(0), after.arg(0));
        let mut swap = Vec::new();
        if self.symbols && old != new {
            if new.is_empty() || new.contains(['/', ':']) {
                return Err("A symbol's name cannot be empty or contain / or :".into());
            }
            let new_lower = new.to_lowercase();
            if self
                .parts()
                .iter()
                .any(|(k, n)| *k != i && n.to_lowercase() == new_lower)
            {
                return Err(format!("This library already has a {new}"));
            }
            // In an unpacked `.kicad_symdir`, sibling files share one library namespace:
            // - refuse renaming to a name already used (case-insensitively) by a sibling symbol
            //   (`symbol_library_manager.cpp:720-733` `SymbolNameInUse`), and
            // - refuse renaming a base symbol if any sibling `.kicad_sym` extends it.
            if let Some(dir) = self.origin_path.parent()
                && dir
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("kicad_symdir"))
                && let Ok(entries) = std::fs::read_dir(dir)
            {
                let cur_canon = std::fs::canonicalize(&self.origin_path).ok();
                for entry in entries.flatten() {
                    let p = entry.path();
                    if !p
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("kicad_sym"))
                    {
                        continue;
                    }
                    if p == self.origin_path
                        || (cur_canon.is_some() && std::fs::canonicalize(&p).ok() == cur_canon)
                    {
                        continue;
                    }
                    if let Ok(text) = std::fs::read_to_string(&p)
                        && let Ok(tree) = sexpr::parse(&text)
                    {
                        for sym in tree.all("symbol") {
                            let sib_name = sym.arg(0);
                            if sib_name.to_lowercase() == new_lower {
                                return Err(format!(
                                    "This .kicad_symdir library already has a {sib_name}"
                                ));
                            }
                            if sym.get("extends").is_some_and(|e| e.arg(0) == old) {
                                return Err(format!(
                                    "Cannot rename '{old}' while sibling symbol '{sib_name}' in this .kicad_symdir extends it."
                                ));
                            }
                        }
                    }
                }
            }
            // Symbols derived from this one name it.
            for (k, c) in self.cells.iter().enumerate() {
                if k != i && c.get("extends").is_some_and(|e| e.arg(0) == old) {
                    let mut c = c.clone();
                    c.set(list("extends", [quote(&new)]));
                    swap.push((k, c));
                }
            }
        }
        swap.push((i, after));
        self.commit(Change::Swap(swap));
        Ok(out)
    }

    pub(crate) fn insert_symbols(&mut self, syms: Vec<Sexpr>) -> Result<usize, String> {
        if !self.symbols {
            return Err("A .kicad_mod file holds one footprint".into());
        }
        if syms.is_empty() {
            return Err("No symbols to insert".into());
        }
        let start = self.cells.len();
        self.commit(Change::InsertMany(start, syms));
        Ok(start)
    }

    pub fn add_symbol(&mut self) -> Result<usize, String> {
        if !self.symbols {
            return Err("A .kicad_mod file holds one footprint".into());
        }
        let name = self.free_name("NewSymbol");
        self.commit(Change::Insert(self.cells.len(), super::symbol_editor::blank(&name)));
        Ok(self.cells.len() - 1)
    }

    pub fn remove_symbol(&mut self, i: usize) -> Result<(), String> {
        let name = match self.cells.get(i) {
            Some(c) if self.symbols && c.key() == "symbol" => c.arg(0),
            _ => return Err("Only a symbol in a library can be deleted".into()),
        };
        if let Some(d) = self.cells.iter().find(|c| c.get("extends").is_some_and(|e| e.arg(0) == name)) {
            return Err(format!("{} is derived from {name}, delete it first", d.arg(0)));
        }
        self.commit(Change::Remove(i));
        Ok(())
    }

    fn free_name(&self, stem: &str) -> String {
        let names: BTreeSet<String> = self.parts().into_iter().map(|(_, n)| n).collect();
        std::iter::once(stem.to_string())
            .chain((2..).map(|n| format!("{stem}{n}")))
            .find(|n| !names.contains(n))
            .expect("an endless supply of names")
    }

    fn free_numbered_name(&self, stem: &str) -> String {
        let names: BTreeSet<String> = self.parts().into_iter().map(|(_, n)| n).collect();
        (1u32..)
            .map(|n| format!("{stem}_{n}"))
            .find(|n| !names.contains(n))
            .expect("an endless supply of names")
    }

    /// A copy of a symbol, or one derived from it: sharing its drawing, with fields of its own.
    pub fn copy_symbol(&mut self, i: usize, derived: bool) -> Result<usize, String> {
        let Some(old) = self.cells.get(i).filter(|c| self.symbols && c.key() == "symbol") else {
            return Err("There is no symbol to copy".into());
        };
        let mut new = old.clone();
        let name = if derived {
            self.free_name(&format!("{}_derived", old.arg(0)))
        } else {
            self.free_numbered_name(&old.arg(0))
        };
        new.items_mut()[1] = quote(&name);
        super::symbol_editor::SymbolKind.settle(old, &mut new);
        if derived && old.get("extends").is_none() {
            let fields = new.all("property").cloned();
            new = list("symbol", [quote(&name), list("extends", [quote(&old.arg(0))])].into_iter().chain(fields));
        }
        self.commit(Change::Insert(self.cells.len(), new));
        Ok(self.cells.len() - 1)
    }

    /// Insert a symbol or replace an existing one with the same name (case-insensitive),
    /// updating any local `(extends ...)` references if an existing symbol's casing changed.
    pub fn upsert_symbol(&mut self, cell: Sexpr) -> Result<usize, String> {
        if !self.symbols || cell.key() != "symbol" {
            return Err("Only symbols can be saved into a symbol library.".into());
        }
        let new_name = cell.arg(0);
        let new_lower = new_name.to_lowercase();
        if let Some((idx, old_name)) = self
            .parts()
            .into_iter()
            .find(|(_, n)| n.to_lowercase() == new_lower)
        {
            let mut swap = vec![(idx, cell)];
            if old_name != new_name {
                for (k, c) in self.cells.iter().enumerate() {
                    if k != idx && c.get("extends").is_some_and(|e| e.arg(0) == old_name) {
                        let mut updated = c.clone();
                        updated.set(list("extends", [quote(&new_name)]));
                        swap.push((k, updated));
                    }
                }
            }
            self.commit(Change::Swap(swap));
            Ok(idx)
        } else {
            let idx = self.cells.len();
            self.commit(Change::Insert(idx, cell));
            Ok(idx)
        }
    }

    /// The symbol this one is derived from: in this file, or beside it in an unpacked `.kicad_symdir` library.
    pub fn base(&self, cell: &Sexpr) -> Option<Sexpr> {
        let mut name = cell.get("extends")?.arg(0);
        // KiCad allows one level today; the bound keeps a circular file from hanging the editor.
        for _ in 0..8 {
            let near = self.cells.iter().find(|c| c.key() == "symbol" && c.arg(0) == name).cloned();
            let found = near.or_else(|| {
                if name.contains(['/', '\\']) {
                    return None;
                }
                let file = self.path.parent()?.join(format!("{name}.kicad_sym"));
                let root = sexpr::parse(&std::fs::read_to_string(file).ok()?).ok()?;
                root.all("symbol").find(|s| s.arg(0) == name).cloned()
            })?;
            match found.get("extends") {
                Some(e) => name = e.arg(0),
                None => return Some(found),
            }
        }
        None
    }

    pub fn text(&self) -> String {
        if self.wrapped { Sexpr::List(self.cells.clone()).to_file() } else { self.cells[0].to_file() }
    }

    pub(crate) fn root_sexpr(&self) -> Sexpr {
        if self.wrapped { Sexpr::List(self.cells.clone()) } else { self.cells[0].clone() }
    }

    pub(crate) fn origin_path(&self) -> &Path {
        &self.origin_path
    }

    pub(crate) fn origin_mode(&self) -> Option<u32> {
        self.origin_mode
    }

    /// Stage a deferred rename on the loaded footprint (`pcbnew.ModuleEditor.renameFootprint`,
    /// `footprint_editor_control.cpp:540-553`). Updates the live footprint ID, matching `Value`,
    /// and `self.path` as an undoable edit without touching disk until `save()`.
    pub fn rename_footprint(
        &mut self,
        chosen_dest: PathBuf,
        reserved_stems_lower: &BTreeSet<String>,
    ) -> Result<(String, bool), String> {
        if self.symbols {
            return Err("Rename Footprint is only available in the Footprint Editor.".into());
        }
        let (final_dest, new_name, changed) = fp_crud::validate_rename_target(
            &self.origin_path,
            &self.path,
            chosen_dest,
            reserved_stems_lower,
        )?;
        if !changed {
            return Ok((new_name, false));
        }
        let idx = self
            .parts()
            .first()
            .map(|(i, _)| *i)
            .ok_or_else(|| "No footprint loaded.".to_owned())?;
        let old_item = {
            let item = fp_crud::footprint_item_name(&self.cells[idx]);
            if item.is_empty() {
                self.path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_owned()
            } else {
                item
            }
        };
        let new_cell = fp_crud::rewrite_single_footprint(&self.cells[idx], &old_item, &new_name)?;
        self.commit(Change::RenameFootprint { idx, cell: new_cell, path: final_dest });
        Ok((new_name, true))
    }

    /// Whether the file no longer holds what was read or saved here.
    pub fn written_elsewhere(&self) -> bool {
        std::fs::read(&self.origin_path).is_ok_and(|now| digest(&now) != self.on_disk)
    }

    /// The file as someone else left it since it was read or written here, by its size and time.
    pub(crate) fn outside(&self) -> Option<Stamp> {
        Stamp::of(&self.origin_path).filter(|&now| Some(now) != self.stamp)
    }
    /// What the file held when it was read or written here, to compare on another thread.
    pub(crate) fn held(&self) -> u64 {
        self.on_disk
    }
    /// The file read again, or `None` when it still holds `held`.
    pub(crate) fn reread(path: &Path, held: Option<u64>) -> Result<Option<Self>, String> {
        let doc = Self::open(path)?;
        Ok((Some(doc.on_disk) != held).then_some(doc))
    }
    /// `seen` was written by someone else, but holds the same as before.
    pub(crate) fn know(&mut self, seen: Stamp) {
        self.stamp = Some(seen);
    }
    /// The next save may replace `seen`, which someone else wrote, and until then this is unsaved, also
    /// when every change here is undone. False when the file has been changed again.
    pub(crate) fn keep_over(&mut self, seen: Stamp) -> bool {
        if self.outside() != Some(seen) {
            return false;
        }
        let Ok(now) = std::fs::read(&self.origin_path) else { return false };
        if self.outside() != Some(seen) {
            return false;
        }
        (self.on_disk, self.stamp, self.saved) = (digest(&now), Some(seen), NEVER);
        true
    }

    /// Refuses when someone else changed the file since it was opened, and leaves in `seen` what the file
    /// then held. Given that again it overwrites the file, but only while it still holds the same.
    /// With nothing changed the file is left as it is, so its layout is not rewritten for no reason.
    pub fn save(&mut self, seen: &mut Option<u64>) -> Result<(), String> {
        let warned = seen.take();
        if !self.dirty() && self.path == self.origin_path && self.path.exists() {
            return Ok(());
        }
        let now = match std::fs::read(&self.origin_path) {
            Ok(bytes) => digest(&bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Bind recreation confirmation to the exact destination path so undoing or
                // re-staging a different destination between Saves asks again.
                let token = {
                    let mut h = std::hash::DefaultHasher::new();
                    "missing-origin".hash(&mut h);
                    self.path.hash(&mut h);
                    h.finish()
                };
                if warned == Some(token) {
                    let text = self.text();
                    if self.symbols {
                        let dest = self.path.clone();
                        let dir = dest
                            .parent()
                            .filter(|p| !p.as_os_str().is_empty())
                            .unwrap_or(Path::new("."));
                        let mut tmp = tempfile::NamedTempFile::new_in(dir)
                            .map_err(|e| format!("Cannot save {}: {e}", dest.display()))?;
                        std::io::Write::write_all(&mut tmp, text.as_bytes())
                            .map_err(|e| format!("Cannot save {}: {e}", dest.display()))?;
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            let mode = self.origin_mode.unwrap_or(0o644) | 0o200;
                            let _ = tmp
                                .as_file()
                                .set_permissions(std::fs::Permissions::from_mode(mode));
                        }
                        tmp.as_file()
                            .sync_all()
                            .map_err(|e| format!("Cannot save {}: {e}", dest.display()))?;
                        tmp.persist_noclobber(&dest)
                            .map_err(|e| format!("Cannot save {}: {}", dest.display(), e.error))?;
                    } else {
                        fp_crud::write_new_footprint_noclobber(&self.path, &text, self.origin_mode)?;
                    }
                    self.origin_path = self.path.clone();
                    self.stamp = Stamp::of(&self.path);
                    self.on_disk = digest(text.as_bytes());
                    self.saved = self.state;
                    return Ok(());
                }
                *seen = Some(token);
                return Err(format!(
                    "{} no longer exists on disk. Save again to write {} anew.",
                    self.origin_path.display(),
                    self.path.display()
                ));
            }
            Err(e) => return Err(format!("Cannot read {}: {e}", self.origin_path.display())),
        };
        if now != self.on_disk && warned != Some(now) {
            *seen = Some(now);
            return Err(format!("{} changed on disk since it was opened", self.origin_path.display()));
        }
        if self.path != self.origin_path {
            let text = self.text();
            let warning = fp_crud::persist_renamed_footprint(
                &self.origin_path,
                &self.path,
                &text,
                self.origin_mode,
            )?;
            self.origin_path = self.path.clone();
            self.stamp = Stamp::of(&self.path);
            self.on_disk = digest(text.as_bytes());
            self.saved = self.state;
            if let Some(w) = warning {
                return Err(w);
            }
            return Ok(());
        }
        self.save_as(&self.path.clone())
    }

    /// True when any symbol in this library has `(extends "<parent>")` whose `<parent>` is not
    /// present in this file (e.g. a single-symbol file inside a `.kicad_symdir` unpacked library).
    pub fn has_external_extends(&self) -> bool {
        if !self.symbols {
            return false;
        }
        let local: BTreeSet<String> = self
            .cells
            .iter()
            .filter(|c| c.key() == "symbol")
            .map(|c| c.arg(0))
            .collect();
        self.cells
            .iter()
            .filter(|c| c.key() == "symbol")
            .filter_map(|c| c.get("extends").map(|e| e.arg(0)))
            .any(|parent| !parent.is_empty() && !local.contains(&parent))
    }

    pub fn save_as(&mut self, path: &Path) -> Result<(), String> {
        let text = self.text();
        crate::engine::persist(path, text.as_bytes()).map_err(|e| format!("Cannot save {}: {e}", path.display()))?;
        self.path = path.into();
        self.origin_path = path.into();
        self.stamp = Stamp::of(path);
        self.on_disk = digest(text.as_bytes());
        self.saved = self.state;
        Ok(())
    }

    /// Atomic no-clobber Save As (used when `.kicad_sym` was auto-appended so an existing file
    /// cannot be silently replaced even under a concurrent race). Updates `LibDoc` state only on
    /// success and preserves permissions instead of `NamedTempFile`'s `0600`.
    pub fn save_as_noclobber(&mut self, path: &Path) -> Result<(), String> {
        let text = self.text();
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut tmp = tempfile::NamedTempFile::new_in(dir)
            .map_err(|e| format!("Cannot save {}: {e}", path.display()))?;
        std::io::Write::write_all(&mut tmp, text.as_bytes())
            .map_err(|e| format!("Cannot save {}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = self.origin_mode.unwrap_or(0o644) | 0o200;
            let _ = tmp
                .as_file()
                .set_permissions(std::fs::Permissions::from_mode(mode));
        }
        tmp.as_file()
            .sync_all()
            .map_err(|e| format!("Cannot save {}: {e}", path.display()))?;
        tmp.persist_noclobber(path)
            .map_err(|e| format!("Cannot save {}: {}", path.display(), e.error))?;
        self.path = path.into();
        self.origin_path = path.into();
        self.stamp = Stamp::of(path);
        self.on_disk = digest(text.as_bytes());
        self.saved = self.state;
        Ok(())
    }
}

/// A random version 4 UUID, as KiCad gives new footprint items.
pub fn uuid() -> Sexpr {
    let r = || std::hash::RandomState::new().hash_one(std::time::Instant::now());
    let v = (r() as u128) << 64 | r() as u128;
    let v = v & !(0xf << 76) & !(0x3 << 62) | 4 << 76 | 2 << 62;
    let h = format!("{v:032x}");
    quote(&format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]))
}

/// Apply `f` to every coordinate the item places in its parent, and turn it by `degrees` (visual, CCW).
pub fn transform(n: &mut Sexpr, f: &dyn Fn(XY) -> XY, degrees: f64) {
    let kind = n.key().to_string();
    if kind == "dimension" {
        return dimensions::carry(n, f, degrees);
    }
    if kind == "text_box" {
        let corners = if let (Some(at), Some(sz)) = (n.xy("at"), n.xy("size")) {
            Some((at, [at[0] + sz[0], at[1] + sz[1]]))
        } else if let (Some(s), Some(e)) = (n.xy("start"), n.xy("end")) {
            Some((s, e))
        } else {
            None
        };
        if let Some((c0, c1)) = corners {
            let p0 = f(c0);
            let p1 = f(c1);
            let x0 = p0[0].min(p1[0]);
            let y_top = p0[1].max(p1[1]);
            let w = (p1[0] - p0[0]).abs();
            let h = -(p1[1] - p0[1]).abs();
            let old_angle = n.get("at").and_then(|a| a.num(2)).unwrap_or(0.);
            let toggle = degrees != 0. && ((degrees / 90.).round() as i32).abs() % 2 == 1;
            let new_angle = if toggle {
                if (old_angle.rem_euclid(180.) - 90.).abs() < 1. { 0. } else { 90. }
            } else {
                old_angle
            };
            // Remove legacy `(start ...)` / `(end ...)` because KiCad's parser prioritizes
            // `end` over `size` (`sch_io_kicad_sexpr_parser.cpp:2601`).
            n.items_mut().retain(|c| !matches!(c.key(), "start" | "end"));
            let at_node = list("at", [num(x0), num(y_top), num(new_angle)]);
            let size_node = list("size", [num(w), num(h)]);
            let insert_at = if matches!(n.items().get(1), Some(Sexpr::Atom(tok)) if tok == "private")
            {
                3
            } else {
                2
            }
            .min(n.items().len());
            if let Some(a) = n.get_mut("at") {
                *a = at_node;
            } else {
                n.items_mut().insert(insert_at, at_node);
            }
            if let Some(s) = n.get_mut("size") {
                *s = size_node;
            } else {
                let pos = n
                    .items()
                    .iter()
                    .position(|c| c.key() == "at")
                    .map_or(insert_at, |i| i + 1)
                    .min(n.items().len());
                n.items_mut().insert(pos, size_node);
            }
            return;
        }
    }
    // Free text in a symbol stores tenths of a degree.
    let unit = if kind == "text" { 10. } else { 1. };
    let turns = matches!(kind.as_str(), "pin" | "pad" | "text" | "fp_text" | "property");
    for c in n.items_mut().iter_mut().filter(|c| !c.items().is_empty()) {
        match c.key() {
            "at" | "start" | "mid" | "end" | "center" | "xy" => {
                let (Some(x), Some(y)) = (c.num(0), c.num(1)) else { continue };
                let [x, y] = f([x, y]);
                let angle = (c.key() == "at" && turns && degrees != 0.)
                    .then(|| num((c.num(2).unwrap_or(0.) + degrees * unit).rem_euclid(360. * unit)));
                let items = c.items_mut();
                items[1] = num(x);
                items[2] = num(y);
                match (angle, items.len()) {
                    (Some(a), 4..) => items[3] = a,
                    (Some(a), _) => items.push(a),
                    _ => {}
                }
            }
            "pts" | "arc" | "polygon" => transform(c, f, 0.),
            _ => {}
        }
    }
    if degrees != 0. {
        crate::engine::ellipses::turn(n, degrees);
    }
}

/// The shape of a curve or an ellipse through the clicked points, in canvas coordinates.
pub fn drawn(tool: Tool, p: &[XY]) -> Option<Figure> {
    use crate::editors::tools::{across, part};
    Some(match (tool, p) {
        (Tool::Curve, [a, b, d, c]) => Figure::Curve([*a, *b, across(*d, *c), *d]),
        (Tool::Ellipse, [a, b]) => Figure::Oval(Oval::between(*a, *b)),
        (Tool::EllipseArc, [a, b, s, e]) => Figure::Oval(part(Oval::between(*a, *b), *s, *e)),
        _ => return None,
    })
}
/// The nodes of that shape in a file whose y goes `y`.
pub fn shape_nodes(tool: Tool, p: &[XY], y: f64) -> Option<Vec<Sexpr>> {
    let flip = |[a, b]: XY| [a, b * y];
    let p: Vec<XY> = p.iter().map(|p| flip(*p)).collect();
    Some(match drawn(tool, &p)? {
        Figure::Curve(v) => vec![list("pts", v.map(|p| list("xy", flip(p).map(num))))],
        Figure::Oval(o) => crate::engine::ellipses::nodes(&Oval { center: flip(o.center), ..o }),
        _ => return None,
    })
}

/// Mirror the item in the line through `c`: left to right, or top to bottom when `vertical`.
pub fn mirror(n: &mut Sexpr, c: XY, vertical: bool) {
    if n.key() == "dimension" {
        return dimensions::mirror(n, c, vertical);
    }
    let axis = usize::from(vertical);
    let flip = |mut p: XY, about: XY| {
        p[axis] = 2. * about[axis] - p[axis];
        p
    };
    transform(n, &|p| flip(p, c), 0.);
    if n.key() == "text_box" {
        let angle = n.get("at").and_then(|a| a.num(2)).unwrap_or(0.);
        let is_vertical = (angle.rem_euclid(180.) - 90.).abs() < 1.;
        // KiCad sch_textbox.cpp:279-369: horizontal mirror swaps left/right only for
        // horizontal text; vertical mirror swaps left/right only for vertical text.
        if vertical == is_vertical {
            if let Some(j) = n.get_mut("effects").and_then(|e| e.get_mut("justify")) {
                for tok in j.items_mut().iter_mut().skip(1) {
                    match tok.text().as_str() {
                        "left" => *tok = atom("right"),
                        "right" => *tok = atom("left"),
                        _ => {}
                    }
                }
            }
        }
        return;
    }
    crate::engine::ellipses::mirror(n, if vertical { Mirror::Vertical } else { Mirror::Horizontal });
    let (pad, pin) = (n.key() == "pad", n.key() == "pin");
    if let Some(at) = n.get_mut("at").filter(|_| pad || pin) {
        let a = at.num(2).unwrap_or(0.);
        let turned = num(if vertical || pad { -a } else { 180. - a }.rem_euclid(360.));
        at.items_mut().truncate(3);
        if turned.text() != "0" || !pad {
            at.items_mut().push(turned);
        }
    }
    if !pad {
        return;
    }
    if let Some(o) = n.get_mut("drill").and_then(|d| d.get_mut("offset")) {
        if let (Some(x), Some(y)) = (o.num(0), o.num(1)) {
            o.items_mut().splice(1..3, flip([x, y], [0.; 2]).map(num));
        }
    }
    let (from, to) = if vertical { ("top", "bottom") } else { ("left", "right") };
    for corner in n.get_mut("chamfer").map(|c| c.items_mut().iter_mut().skip(1)).into_iter().flatten() {
        let name = corner.text();
        *corner = atom(&if name.contains(from) { name.replace(from, to) } else { name.replace(to, from) });
    }
    for g in n.get_mut("primitives").map(|p| p.items_mut().iter_mut().skip(1)).into_iter().flatten() {
        if !g.items().is_empty() {
            transform(g, &|p| flip(p, [0.; 2]), 0.);
        }
    }
}

/// The item's anchor: the point rotation and placement refer to.
pub fn anchor(n: &Sexpr) -> Option<XY> {
    if let (Some(a), Some(m), Some(b)) = (n.xy("start"), n.xy("mid"), n.xy("end")) {
        return crate::engine::arc_center([a, m, b]).or(Some(a));
    }
    ["at", "center", "start"].iter().find_map(|k| n.xy(k)).or_else(|| n.get("pts")?.xy("xy"))
}

/// Drawing helpers in canvas coordinates; `y` is the file's vertical sign.
pub struct Pen {
    pub items: Vec<Item>,
    pub y: f64,
}

impl Pen {
    pub fn push(&mut self, id: u64, color: u32, shape: Shape) {
        self.items.push(Item { id, layer: 0, color, shape });
    }

    pub fn flip(&self, [x, y]: XY) -> XY {
        [x, y * self.y]
    }

    /// Text at a canvas point. `justify` holds KiCad's words; `~{X}` gets its overbar.
    pub fn text(&mut self, id: u64, color: u32, at: XY, text: &str, h: f64, angle: f64, justify: &[&str]) {
        let (s, c) = angle.to_radians().sin_cos();
        let place = |dx: f64, dy: f64| [at[0] + dx * c + dy * s, at[1] - dx * s + dy * c];
        let lines: Vec<&str> = text.split('\n').collect();
        let step = h * 1.62;
        for (i, line) in lines.iter().enumerate() {
            let (plain, bars) = overbars(line);
            if plain.is_empty() {
                continue;
            }
            let w = canvas::text_width(&plain) * h;
            let has = |k| justify.contains(&k);
            let dx = if has("left") { w / 2. } else if has("right") { -w / 2. } else { 0. };
            let block = step * (lines.len() - 1) as f64;
            let top = if has("top") { h / 2. } else if has("bottom") { -h / 2. - block } else { -block / 2. };
            let dy = top + i as f64 * step;
            for (a, b) in bars {
                let x = |n: usize| {
                    let head: String = plain.chars().take(n).collect();
                    dx - w / 2. + canvas::text_width(&head) * h
                };
                let bar = Shape::Line(place(x(a), dy - h * 0.73), place(x(b), dy - h * 0.73), h / 8.);
                self.push(id, color, bar);
            }
            self.push(id, color, Shape::Text(place(dx, dy), plain, h, angle));
        }
    }

    /// Text as the font of its item `n` has it: bold, italic, lines of another width, wide or narrow, mirrored.
    /// `heavy` is the file's `LibDoc::heavy`.
    pub fn words(&mut self, (id, color): (u64, u32), at: XY, n: &Sexpr, text: &str, angle: f64, heavy: f64) {
        self.words_with_fonts((id, color), at, n, text, angle, heavy, "");
    }

    /// Like `words`, also supplying any `(embedded_files ...)` containing embedded fonts from the library or part.
    pub fn words_with_fonts(&mut self, (id, color): (u64, u32), at: XY, n: &Sexpr, text: &str, angle: f64, heavy: f64, fonts: &str) {
        let (h, just, _) = effects(n);
        let just: Vec<_> = just.iter().map(String::as_str).collect();
        let font = n.at(&["effects", "font"]);
        let on = |k: &str| font.is_some_and(|f| f.flag(k));
        let wide = font.and_then(|f| f.get("size")).and_then(|s| s.num(1)).unwrap_or(h);
        let thick = font.and_then(|f| f.get("thickness")).and_then(|t| t.num(0)).filter(|t| *t > 0.);
        let mirror = just.contains(&"mirror");
        // As KiCad: a fifth of a letter's width when bold, else an eighth, and never more than a quarter.
        let times = if on("bold") && font.is_none_or(|f| f.get("face").is_none()) { heavy } else { 1. };
        let thick = thick.map_or(wide / if on("bold") { 5. } else { 8. }, |t| t * times).min(wide.min(h) / 4.);
        if let Some(face) = font.and_then(|f| f.get("face")).map(|f| f.arg(0)).filter(|f| !f.is_empty() && f != "KiCad Font") {
            let hjust = if just.contains(&"left") { -1 } else if just.contains(&"right") { 1 } else { 0 };
            let vjust = if just.contains(&"top") { -1 } else if just.contains(&"bottom") { 1 } else { 0 };
            let spacing = font.and_then(|f| f.get("line_spacing")).and_then(|s| s.num(0)).filter(|&v| v > 0.).unwrap_or(1.);
            if let Some((rings, bars)) = crate::engine::Reader::outline_text(
                at, text, &face, wide, h, angle, hjust, vjust, on("bold"), on("italic"), mirror, spacing, fonts,
            ) {
                for ring in rings {
                    self.push(id, color, Shape::Polygon(ring.into(), canvas::INK_FILL));
                }
                if !bars.is_empty() {
                    self.push(id, color, Shape::Strokes(bars.into(), thick, h, String::new()));
                }
                return;
            }
        }
        // Letters lean by their height, however wide they are.
        let tilt = if on("italic") { h / wide / 8. } else { 0. };
        let (s, c) = angle.to_radians().sin_cos();
        let rows: Vec<&str> = text.split('\n').collect();
        // The numbers are those of KiCad's `FONT::getLinePositions`.
        let step = h * 1.68 * 0.9583;
        let block = h * 1.17 + step * (rows.len() - 1) as f64;
        let foot = h - thick * 0.052 - if just.contains(&"top") { 0. } else if just.contains(&"bottom") { block } else { block / 2. };
        let aside = thick / 1.52;
        for (i, row) in rows.iter().enumerate() {
            let w = canvas::text_width(row) * wide;
            let left = if just.contains(&"left") { aside } else if just.contains(&"right") { -w - aside } else { -w / 2. };
            let place = |[x, y]: XY| {
                let (x, y) = (left + x * wide, foot + i as f64 * step + (y - 0.5) * h);
                let x = if mirror { -x } else { x };
                [at[0] + x * c + y * s, at[1] - x * s + y * c]
            };
            let lines: Vec<Vec<XY>> = canvas::letter_lines(row, tilt).into_iter().map(|l| l.into_iter().map(place).collect()).collect();
            if !lines.is_empty() {
                self.push(id, color, Shape::Strokes(lines.into(), thick, h, row.to_string()));
            }
        }
    }

    pub fn arc(&mut self, id: u64, color: u32, [a, m, b]: [XY; 3], w: f64) {
        self.push(id, color, arc_through(a, m, b, w));
    }

    /// A graphic item common to both formats. `fill` is the colour of its inside.
    /// What was drawn from `first` on gets the line style of `n`. Its whole outline stays to be clicked, unseen.
    pub fn dash(&mut self, first: usize, n: &Sexpr) {
        for i in first..self.items.len() {
            let Some(marks) = crate::engine::dashes(&self.items[i].shape, n) else { continue };
            let seen = self.items[i].clone();
            self.items[i].color &= !0xff;
            self.items.extend(marks.into_iter().map(|shape| Item { shape, ..seen.clone() }));
        }
    }

    pub fn graphic(&mut self, id: u64, n: &Sexpr, color: u32, fill: Option<u32>, w: f64) {
        let p = |k: &str| n.xy(k).map(|p| self.flip(p));
        let mut closed: Option<Vec<XY>> = None;
        match n.key().trim_start_matches("fp_").trim_start_matches("gr_") {
            "line" => {
                if let (Some(a), Some(b)) = (p("start"), p("end")) {
                    self.push(id, color, Shape::Line(a, b, w));
                }
            }
            "rect" | "rectangle" => {
                if let (Some([x, y]), Some([r, b])) = (p("start"), p("end")) {
                    closed = Some(vec![[x, y], [r, y], [r, b], [x, b]]);
                }
            }
            "circle" => {
                let radius = n.get("radius").and_then(|r| r.num(0));
                if let Some(c) = p("center") {
                    let r = radius.or_else(|| p("end").map(|e| (e[0] - c[0]).hypot(e[1] - c[1]))).unwrap_or(0.);
                    if let Some(f) = fill {
                        self.push(id, f, Shape::Circle(c, r, 0.));
                    }
                    // Without a line of its own it ends where its fill does.
                    if w > 0. || fill.is_none() {
                        self.push(id, color, Shape::Circle(c, r, w.max(0.01)));
                    }
                }
            }
            "arc" => match (p("start"), p("mid"), p("end")) {
                (Some(a), Some(m), Some(b)) => self.arc(id, color, [a, m, b], w),
                // Before KiCad 6 an arc was its centre, its first point and a clockwise angle.
                (Some(c), None, Some(a)) => {
                    let turn = n.get("angle").and_then(|a| a.num(0)).unwrap_or(0.);
                    let at = |t: f64| spin(a, c, -t);
                    self.arc(id, color, [a, at(turn / 2.), at(turn)], w);
                }
                _ => {}
            },
            "poly" | "polyline" => {
                let pts = self.points(n);
                let shut = pts.len() > 2 && (n.key() != "polyline" || pts.first() == pts.last());
                if shut {
                    closed = Some(pts);
                } else {
                    if let (Some(f), 3..) = (fill, pts.len()) {
                        self.push(id, f, Shape::Polygon(pts.as_slice().into(), 0.));
                    }
                    for s in pts.windows(2) {
                        self.push(id, color, Shape::Line(s[0], s[1], w));
                    }
                }
            }
            "ellipse" | "ellipse_arc" => {
                let Some(o) = crate::engine::ellipses::read(n) else { return };
                let line = Oval { center: self.flip(o.center), ..o }.line();
                if o.part.is_none() {
                    closed = Some(line[..line.len() - 1].to_vec());
                } else {
                    if let Some(f) = fill {
                        self.push(id, f, Shape::Polygon(line.as_slice().into(), 0.));
                    }
                    for s in line.windows(2) {
                        self.push(id, color, Shape::Line(s[0], s[1], w));
                    }
                }
            }
            "curve" | "bezier" => {
                let q = self.points(n);
                if let [a, b, c, d] = q[..] {
                    let at = |t: f64| {
                        let u = 1. - t;
                        std::array::from_fn(|i| {
                            u * u * u * a[i] + 3. * u * u * t * b[i] + 3. * u * t * t * c[i] + t * t * t * d[i]
                        })
                    };
                    for k in 0..24 {
                        let line = Shape::Line(at(k as f64 / 24.), at((k + 1) as f64 / 24.), w);
                        self.push(id, color, line);
                    }
                }
            }
            _ => {}
        }
        if let Some(pts) = closed {
            let pts: std::sync::Arc<[XY]> = pts.into();
            if let Some(f) = fill {
                self.push(id, f, Shape::Polygon(std::sync::Arc::clone(&pts), 0.));
            }
            // A zero stroke means "fill" to the canvas, and "as thin as you draw" to KiCad.
            if w > 0. || fill.is_none() {
                self.push(id, color, Shape::Polygon(pts, w.max(0.01)));
            }
        }
    }

    fn points(&self, n: &Sexpr) -> Vec<XY> {
        let mut out = Vec::new();
        for c in n.get("pts").map(Sexpr::items).unwrap_or(&[]) {
            if let (Some(x), Some(y)) = (c.num(0), c.num(1)) {
                out.push(self.flip([x, y]));
            } else if let (Some(a), Some(m), Some(b)) = (c.xy("start"), c.xy("mid"), c.xy("end")) {
                out.extend(flatten(&arc_through(self.flip(a), self.flip(m), self.flip(b), 0.)));
            }
        }
        out
    }
}

/// `p` turned about `c` by `degrees` counter-clockwise on screen (canvas coordinates, Y down).
pub fn spin(p: XY, c: XY, degrees: f64) -> XY {
    let (s, k) = degrees.to_radians().sin_cos();
    let (x, y) = (p[0] - c[0], p[1] - c[1]);
    [c[0] + x * k + y * s, c[1] - x * s + y * k]
}

pub fn arc_through(a: XY, m: XY, b: XY, w: f64) -> Shape {
    let (ax, ay, bx, by) = (m[0] - a[0], m[1] - a[1], b[0] - a[0], b[1] - a[1]);
    let d = 2. * (ax * by - ay * bx);
    if d.abs() < 1e-9 {
        return Shape::Line(a, b, w);
    }
    let (q, r) = (ax * ax + ay * ay, bx * bx + by * by);
    let c = [a[0] + (by * q - ay * r) / d, a[1] + (ax * r - bx * q) / d];
    let angle = |p: XY| (c[1] - p[1]).atan2(p[0] - c[0]).to_degrees();
    let (s, mid, end) = (angle(a), angle(m), angle(b));
    let (mid, end) = ((mid - s).rem_euclid(360.), (end - s).rem_euclid(360.));
    let sweep = if mid <= end { end } else { end - 360. };
    Shape::Arc(c, (a[0] - c[0]).hypot(a[1] - c[1]), s, sweep, w)
}

fn flatten(arc: &Shape) -> Vec<XY> {
    match *arc {
        Shape::Arc(c, r, start, sweep, _) => {
            let n = (sweep.abs() / 10.).ceil().max(1.) as usize;
            let at = |i| spin([c[0] + r, c[1]], c, start + sweep * i as f64 / n as f64);
            (0..=n).map(at).collect()
        }
        Shape::Line(a, b, _) => vec![a, b],
        _ => vec![],
    }
}

/// `~{RESET}/A` as `RESET/A` and the character ranges under a bar.
fn overbars(s: &str) -> (String, Vec<(usize, usize)>) {
    let (mut out, mut bars, mut open) = (String::new(), vec![], None);
    let mut rest = s;
    let mut n = 0;
    while let Some(c) = rest.chars().next() {
        if let (Some(r), None) = (rest.strip_prefix("~{"), open) {
            open = Some(n);
            rest = r;
            continue;
        }
        rest = &rest[c.len_utf8()..];
        if let ('}', Some(from)) = (c, open) {
            bars.push((from, n));
            open = None;
            continue;
        }
        out.push(c);
        n += 1;
    }
    (out, bars)
}

/// Height, justification words and visibility of an item that carries `(effects ...)`.
pub fn effects(n: &Sexpr) -> (f64, Vec<String>, bool) {
    let e = n.get("effects");
    let h = n.at(&["effects", "font", "size"]).and_then(|s| s.num(0)).unwrap_or(1.27);
    let words = e.and_then(|e| e.get("justify")).map(|j| j.items()[1..].iter().map(Sexpr::text).collect());
    (h, words.unwrap_or_default(), n.flag("hide") || e.is_some_and(|e| e.flag("hide")))
}

/// Collect `(embedded_files ...)` font entries from `cell`, its derived base (if any), and top-level library cells.
/// Returns an empty string when no `(type font)` entry is present.
pub fn embedded_fonts(doc: &LibDoc, cell: &Sexpr) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut files = vec![];
    let mut collect_ef = |ef: &Sexpr| {
        for f in ef.all("file") {
            let has_data = f.get("data").is_some_and(|d| d.items()[1..].iter().any(|p| !p.text().is_empty()));
            if has_data && f.get("type").is_some_and(|t| t.arg(0) == "font") {
                let name = f.get("name").map(|n| n.arg(0)).unwrap_or_default();
                if seen.insert(name) {
                    files.push(f.clone());
                }
            }
        }
    };
    if let Some(ef) = cell.get("embedded_files") {
        collect_ef(ef);
    }
    if cell.get("extends").is_some()
        && let Some(base) = doc.base(cell)
        && let Some(ef) = base.get("embedded_files")
    {
        collect_ef(ef);
    }
    for top in &doc.cells {
        if top.key() == "embedded_files" {
            collect_ef(top);
        }
    }
    if files.is_empty() {
        String::new()
    } else {
        list("embedded_files", files).compact()
    }
}

pub fn font(h: f64) -> Sexpr {
    list("effects", [list("font", [list("size", [num(h), num(h)])])])
}

pub fn stroke_width(n: &Sexpr) -> Option<f64> {
    n.at(&["stroke", "width"]).or_else(|| n.get("width")).and_then(|w| w.num(0))
}

fn to_segment(p: XY, a: XY, b: XY) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx * dx + dy * dy;
    let t = if len > 0. { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len).clamp(0., 1.) } else { 0. };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

pub(super) fn distance(shape: &Shape, p: XY) -> f64 {
    let outline = |v: &[XY]| {
        (0..v.len()).map(|i| to_segment(p, v[i], v[(i + 1) % v.len()])).fold(f64::INFINITY, f64::min)
    };
    let inside = |v: &[XY]| {
        let mut odd = false;
        for i in 0..v.len() {
            let ([x, y], [r, b]) = (v[i], v[(i + 1) % v.len()]);
            if (y > p[1]) != (b > p[1]) && p[0] < (r - x) * (p[1] - y) / (b - y) + x {
                odd = !odd;
            }
        }
        odd
    };
    let boxed = |c: XY, [w, h]: XY, angle: f64| {
        let q = spin(p, c, -angle);
        let (dx, dy) = ((q[0] - c[0]).abs() - w / 2., (q[1] - c[1]).abs() - h / 2.);
        dx.max(0.).hypot(dy.max(0.))
    };
    match shape {
        Shape::Line(a, b, w) => to_segment(p, *a, *b) - w / 2.,
        Shape::Circle(c, r, w) => {
            let d = (p[0] - c[0]).hypot(p[1] - c[1]) - r;
            if *w == 0. { d } else { d.abs() - w / 2. }
        }
        Shape::Polygon(v, w) if *w == 0. => if inside(v) { 0. } else { outline(v) },
        Shape::Polygon(v, w) => outline(v) - w / 2.,
        Shape::Rect(c, size, angle, _) => boxed(*c, *size, *angle),
        Shape::Text(c, s, h, angle) => boxed(*c, [canvas::text_width(s) * h, *h], *angle),
        // Anywhere on the words counts, between their letters too.
        Shape::Strokes(lines, w, ..) => {
            let all = || lines.iter().flatten();
            let side = |i: usize| all().fold((f64::INFINITY, f64::NEG_INFINITY), |m, p| (m.0.min(p[i]), m.1.max(p[i])));
            let ((l, r), (t, b)) = (side(0), side(1));
            boxed([(l + r) / 2., (t + b) / 2.], [r - l + w, b - t + w], 0.)
        }
        arc => flatten(arc).windows(2).map(|s| to_segment(p, s[0], s[1])).fold(f64::INFINITY, f64::min),
    }
}

fn area([x, y, r, b]: Rect) -> f64 {
    (r - x) * (b - y)
}

/// The item under the pointer; the smallest wins, so a pin inside a body can still be picked.
pub fn hit(items: &[Item], p: XY, slack: f64) -> Option<u64> {
    items
        .iter()
        .rev()
        .filter(|i| i.id != 0 && distance(&i.shape, p) <= slack)
        .min_by(|a, b| area(a.bounds()).total_cmp(&area(b.bounds())))
        .map(|i| i.id)
}

/// Items wholly inside `r`, or touching it when `crossing`.
pub fn within(items: &[Item], r: Rect, crossing: bool) -> BTreeSet<u64> {
    let (mut inside, mut out) = (BTreeSet::new(), BTreeSet::new());
    for i in items.iter().filter(|i| i.id != 0) {
        let b = i.bounds();
        if b[0] >= r[0] && b[1] >= r[1] && b[2] <= r[2] && b[3] <= r[3] {
            inside.insert(i.id);
        } else {
            let touches = b[0] <= r[2] && b[2] >= r[0] && b[1] <= r[3] && b[3] >= r[1];
            if touches && crossing {
                inside.insert(i.id);
            }
            out.insert(i.id);
        }
    }
    if crossing { inside } else { inside.difference(&out).copied().collect() }
}


#[cfg(test)]
#[test]
fn create_footprint_uses_filename_and_preserves_existing_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Header_2.54");
    let doc = LibDoc::create_footprint(path.clone()).unwrap();
    assert!(!doc.dirty());
    assert_eq!(doc.path, dir.path().join("Header_2.54.kicad_mod"));
    let reopened = LibDoc::open(&doc.path).unwrap();
    assert_eq!(reopened.parts(), [(0, "Header_2.54".into())]);
    let fields: Vec<_> = reopened.cell(0).unwrap().all("property").map(|p| p.arg(1)).collect();
    assert_eq!(fields, ["REF**", "Header_2.54"]);
    let existing = std::fs::read(&doc.path).unwrap();
    assert!(LibDoc::create_footprint(path).is_err());
    assert_eq!(existing, std::fs::read(doc.path).unwrap());
    assert!(LibDoc::create_footprint(dir.path().join("a:b")).is_err());
}
#[test]
fn ellipses_turn_and_mirror_with_their_drawing() {
    use crate::engine::ellipses::read;
    let p = [[0., 0.], [10., 4.], [10., 2.], [5., 0.]];
    let near = |a: XY, b: XY| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-5;
    for (key, y) in [("ellipse_arc", -1.), ("fp_ellipse_arc", 1.)] {
        // Points as the file has them; its y may go up.
        let filed = p.map(|p| [p[0], p[1] * y]);
        let mut n = list(key, shape_nodes(Tool::EllipseArc, &filed, y).unwrap());
        // The ends as seen on the canvas.
        let seen = |n: &Sexpr| {
            let o = read(n).unwrap();
            Oval { center: [o.center[0], o.center[1] * y], ..o }.ends().unwrap()
        };
        let was = seen(&n);
        assert!(near(was[0], [10., 2.]) && near(was[1], [5., 0.]), "{was:?}");
        transform(&mut n, &|q| spin(q, [0., 0.], 90. * y), 90.);
        let now = seen(&n);
        assert!((0..2).all(|i| near(now[i], spin(was[i], [0., 0.], 90.))), "{key} {now:?}");
        mirror(&mut n, [0., 0.], false);
        let m = seen(&n);
        assert!((0..2).all(|i| near(m[i], [-now[1 - i][0], now[1 - i][1]])), "{key} {m:?}");
    }
    let curve = shape_nodes(Tool::Curve, &[[0., 0.], [1., 1.], [4., 0.], [5., -1.]], 1.).unwrap();
    assert_eq!(curve[0].compact(), "(pts (xy 0 0) (xy 1 1) (xy 3 1) (xy 4 0))");
}

#[test]
fn letters_are_drawn_as_their_font_says() {
    let drawn = |font: &str, just: &str, heavy: f64| {
        let n = sexpr::parse(&format!("(text \"I\" (at 0 0 0) (effects (font {font}) {just}))")).unwrap();
        let mut pen = Pen { items: vec![], y: 1. };
        pen.words((1, 0), [0., 0.], &n, "I", 0., heavy);
        pen.items.remove(0).shape
    };
    let of = |s: Shape| if let Shape::Strokes(l, w, h, t) = s { (l.concat(), (w * 1e4).round() / 1e4, h, t) } else { panic!("{s:?}") };
    // Height comes first. The three widths are KiCad's: written in an older file, in a newer one, and of its own.
    for (font, heavy, width) in [("(size 2 1) (thickness 0.1) bold", 1., 0.1), ("(size 2 1) (thickness 0.1) (bold yes)", 1.6, 0.16), ("(size 2 1) (bold yes)", 1.6, 0.2), ("(size 1 2) (bold yes)", 1.6, 0.25), ("(size 2 1) (thickness 0.1)", 1.6, 0.1), ("(size 1 1)", 1.6, 0.125)] {
        let (_, w, h, words) = of(drawn(font, "", heavy));
        assert_eq!((w, h, words.as_str()), (width, if font.starts_with("(size 1") { 1. } else { 2. }, "I"), "{font}");
    }
    // An italic leans by an eighth of its height, whatever its width; mirrored, the other way.
    let lean = |font: &str, just: &str| {
        let points = of(drawn(font, just, 1.)).0;
        let end = |f: fn(f64, f64) -> bool| points.iter().copied().reduce(|a, b| if f(a[1], b[1]) { a } else { b }).unwrap();
        let (top, foot) = (end(|a, b| a < b), end(|a, b| a > b));
        ((top[0] - foot[0]) / (foot[1] - top[1]) * 1e3).round() / 1e3
    };
    assert_eq!([lean("(size 2 1) (italic yes)", ""), lean("(size 1 3) italic", ""), lean("(size 2 1) italic", "(justify mirror)")], [0.125, 0.125, -0.125]);
}

/// The letters of the footprint KICAD_TEST_FOOTPRINT, for comparing with KiCad's plot: `NAME.letters` has their
/// width and points, a line each.
#[test]
#[ignore = "requires KICAD_TEST_FOOTPRINT"]
fn letters_of_a_footprint() {
    let path = PathBuf::from(std::env::var("KICAD_TEST_FOOTPRINT").unwrap());
    let doc = LibDoc::open(&path).unwrap();
    let items = super::footprint_editor::FootprintKind.draw(&doc, doc.cell(doc.parts()[0].0).unwrap(), Unit { number: 1, style: 1 });
    let lines = items.iter().filter_map(|i| if let Shape::Strokes(l, w, ..) = &i.shape { Some((l, w)) } else { None });
    let text: Vec<String> = lines.flat_map(|(l, w)| l.iter().map(move |l| format!("{w} {}", l.iter().map(|p| format!("{} {}", p[0], p[1])).collect::<Vec<_>>().join(" ")))).collect();
    std::fs::write(path.with_extension("letters"), text.join("\n")).unwrap();
}

#[test]
#[ignore = "requires the real Blood library"]
fn outline_font_text_renders_glyph_polygons_in_library_editor() {
    let outline_node = sexpr::parse(r#"(text "A" (at 0 0 0) (effects (font (face "DejaVu Sans") (size 2 2))))"#).unwrap();
    let mut pen = Pen { items: vec![], y: -1. };
    pen.words((1, 0xffffffff), [10., 20.], &outline_node, "A", 0., 1.);
    assert!(
        pen.items.iter().any(|i| matches!(&i.shape, Shape::Polygon(pts, w) if canvas::is_ink_fill(*w) && pts.len() >= 3)),
        "expected outline glyph polygons, got {:?}",
        pen.items.iter().map(|i| &i.shape).collect::<Vec<_>>()
    );

    let stroke_node = sexpr::parse(r#"(text "A" (at 0 0 0) (effects (font (face "KiCad Font") (size 2 2))))"#).unwrap();
    let mut pen2 = Pen { items: vec![], y: -1. };
    pen2.words((2, 0xffffffff), [10., 20.], &stroke_node, "A", 0., 1.);
    assert!(pen2.items.iter().all(|i| matches!(&i.shape, Shape::Strokes(..))));
}

#[test]
fn embedded_fonts_collects_font_files_from_cell_base_and_library_root() {
    let text = r#"(kicad_symbol_lib (version 20241209)
        (symbol "Base"
            (embedded_files
                (file (name "shared.ttf") (type font) (data |BASE|))
                (file (name "base.ttf") (type font) (data |ONLYBASE|))
                (file (name "fallback.ttf") (type font) (data |BASEFALLBACK|))
                (file (name "pic.png") (type other) (data |PNG|))
            )
        )
        (symbol "Derived" (extends "Base")
            (embedded_files
                (file (name "shared.ttf") (type font) (data |CHILD|))
                (file (name "fallback.ttf") (type font))
                (file (name "nodata.ttf") (type font) (data))
            )
        )
        (embedded_files
            (file (name "root.ttf") (type font) (data |ROOT|))
        )
    )"#;
    let tree = sexpr::parse(text).unwrap();
    let doc = LibDoc {
        path: PathBuf::from("demo.kicad_sym"),
        origin_path: PathBuf::from("demo.kicad_sym"),
        origin_mode: None,
        cells: tree.items().to_vec(),
        symbols: true,
        wrapped: true,
        undo: vec![],
        redo: vec![],
        state: 0,
        saved: 0,
        next: 1,
        on_disk: 0,
        stamp: None,
        reading: next_reading(),
    };
    let derived = doc.cells.iter().find(|c| c.key() == "symbol" && c.arg(0) == "Derived").unwrap();
    let out = embedded_fonts(&doc, derived);
    assert!(out.contains("shared.ttf") && out.contains("|CHILD|") && !out.contains("|BASE|"));
    assert!(out.contains("base.ttf") && out.contains("root.ttf"));
    assert!(out.contains("fallback.ttf") && out.contains("|BASEFALLBACK|"));
    assert!(!out.contains("nodata.ttf"));
    assert!(!out.contains("pic.png"));
}

#[test]
fn copy_symbol_picks_next_numbered_suffix_and_preserves_extends_and_create_footprint_case() {
    let text = r#"(kicad_symbol_lib (version 20241209)
        (symbol "Base"
            (symbol "Base_1_1" (pin input line (at 0 0 0) (length 2.54) (name "A") (number "1")))
        )
        (symbol "X" (extends "Base"))
        (symbol "X_1" (extends "Base"))
    )"#;
    let mut doc = LibDoc::from_text(Path::new("dup.kicad_sym"), text).unwrap();
    let x_idx = doc.parts().into_iter().find(|(_, n)| n == "X").unwrap().0;
    let dup_idx = doc.copy_symbol(x_idx, false).unwrap();
    let dup = doc.cell(dup_idx).unwrap();
    assert_eq!(dup.arg(0), "X_2");
    assert_eq!(dup.get("extends").unwrap().arg(0), "Base");

    let dir = std::env::temp_dir().join(format!("kb_fp_case_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let upper = dir.join("Foo.KICAD_MOD");
    let _ = std::fs::remove_file(&upper);
    let fp_doc = LibDoc::create_footprint(upper.clone()).unwrap();
    assert_eq!(fp_doc.path, upper);
    assert!(upper.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_as_noclobber_and_external_extends_detection() {
    let ext_text = r#"(kicad_symbol_lib (version 20241209)
        (symbol "Leaf" (extends "MissingParent"))
    )"#;
    let ext_doc = LibDoc::from_text(Path::new("Lib.kicad_symdir/Leaf.kicad_sym"), ext_text).unwrap();
    assert!(ext_doc.has_external_extends());

    let self_contained = r#"(kicad_symbol_lib (version 20241209)
        (symbol "Base" (property "Reference" "U"))
        (symbol "Leaf" (extends "Base"))
    )"#;
    let dir = std::env::temp_dir().join(format!("kb_save_noclobber_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("Src.kicad_sym");
    let existing = dir.join("Existing.kicad_sym");
    let fresh = dir.join("Fresh.kicad_sym");
    std::fs::write(&src, self_contained).unwrap();
    std::fs::write(&existing, "external-bytes").unwrap();

    let mut doc = LibDoc::open(&src).unwrap();
    assert!(!doc.has_external_extends());
    // Refuses to clobber existing file and keeps doc state & existing bytes untouched.
    assert!(doc.save_as_noclobber(&existing).is_err());
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "external-bytes");
    assert_eq!(doc.path, src);
    // Succeeds on fresh path and updates doc path.
    doc.save_as_noclobber(&fresh).unwrap();
    assert_eq!(doc.path, fresh);
    assert!(fresh.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777;
        assert_ne!(mode, 0o600);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn refuses_renaming_symdir_base_extended_by_sibling_file() {
    let dir = std::env::temp_dir().join(format!("kb_symdir_rename_{}.kicad_symdir", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base_path = dir.join("Base.kicad_sym");
    let leaf_path = dir.join("Leaf.kicad_sym");
    std::fs::write(
        &base_path,
        r#"(kicad_symbol_lib (version 20241209) (symbol "Base" (property "Reference" "U")))"#,
    )
    .unwrap();
    std::fs::write(
        &leaf_path,
        r#"(kicad_symbol_lib (version 20241209) (symbol "Leaf" (extends "Base")))"#,
    )
    .unwrap();

    let mut base_doc = LibDoc::open(&base_path).unwrap();
    let idx = base_doc.parts()[0].0;
    let err = base_doc
        .edit(&crate::editors::symbol_editor::SymbolKind, idx, |c| {
            c.items_mut()[1] = quote("BaseRenamed");
            Ok(())
        })
        .unwrap_err();
    assert!(err.contains("Leaf") && err.contains(".kicad_symdir"), "unexpected error: {err}");

    // Sibling name collision (case-insensitive) in .kicad_symdir is refused even with no extends.
    let other_path = dir.join("Other.kicad_sym");
    std::fs::write(
        &other_path,
        r#"(kicad_symbol_lib (version 20241209) (symbol "Other" (property "Reference" "U")))"#,
    )
    .unwrap();
    let mut leaf_doc = LibDoc::open(&leaf_path).unwrap();
    let leaf_idx = leaf_doc.parts()[0].0;
    assert!(leaf_doc
        .edit(&crate::editors::symbol_editor::SymbolKind, leaf_idx, |c| {
            c.items_mut()[1] = quote("other");
            Ok(())
        })
        .is_err());

    // Packed library: A + B refuses A -> b, while allowing case-only self-rename A -> a.
    let mut packed = LibDoc::from_text(
        Path::new("packed.kicad_sym"),
        r#"(kicad_symbol_lib (version 20241209)
            (symbol "A" (property "Reference" "U"))
            (symbol "B" (property "Reference" "U"))
        )"#,
    )
    .unwrap();
    let a_idx = packed.parts()[0].0;
    assert!(packed
        .edit(&crate::editors::symbol_editor::SymbolKind, a_idx, |c| {
            c.items_mut()[1] = quote("b");
            Ok(())
        })
        .is_err());
    packed
        .edit(&crate::editors::symbol_editor::SymbolKind, a_idx, |c| {
            c.items_mut()[1] = quote("a");
            Ok(())
        })
        .unwrap();
    assert_eq!(packed.cell(a_idx).unwrap().arg(0), "a");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn library_length_fields_honor_mm_mil_in_and_keep_angles_ratios_dimensionless() {
    use crate::editors::{footprint_editor::FootprintKind, symbol_editor::SymbolKind};

    // 1. Symbol pin & symbol-level Name offset (OptionalLength)
    let mut sym = sexpr::parse(
        r#"(symbol "U" (pin_names (offset 1.016)) (symbol "U_1_1"
            (pin input line (at 2.54 -5.08 90) (length 2.54)
                (name "IN" (effects (font (size 1.27 1.27))))
                (number "1" (effects (font (size 1.27 1.27)))))))"#,
    )
    .unwrap();
    let sym_fields = SymbolKind.fields(&sym, None);
    let offset = sym_fields.iter().find(|f| f.label == "Name offset").unwrap();
    assert_eq!(offset.kind, FieldKind::OptionalLength);
    assert_eq!(format_field_value(offset, LengthUnit::Mil), "40 mil");
    assert_eq!(format_field_value(offset, LengthUnit::In), "0.04 in");
    set_field_in(&mut sym, offset, "50", LengthUnit::Mil).unwrap();
    assert_eq!(sym.at(&["pin_names", "offset"]).unwrap().num(0), Some(1.27));
    set_field_in(&mut sym, offset, "", LengthUnit::In).unwrap();
    assert!(sym.at(&["pin_names", "offset"]).is_none());

    let unit_idx = sym.items().iter().position(|n| n.key() == "symbol").unwrap();
    let pin_inner = sym.items()[unit_idx].items().iter().position(|n| n.key() == "pin").unwrap();
    let pin_id = id(unit_idx, pin_inner);
    let pin_fs = SymbolKind.fields(&sym, Some(pin_id));
    let pin_len = pin_fs.iter().find(|f| f.label == "Length").unwrap();
    let pin_x = pin_fs.iter().find(|f| f.label == "X").unwrap();
    let pin_num_sz = pin_fs.iter().find(|f| f.label == "Number size").unwrap();
    assert_eq!(format_field_value(pin_len, LengthUnit::Mil), "100 mil");
    assert_eq!(format_field_value(pin_x, LengthUnit::In), "0.1 in");
    set_field_in(node_mut(&mut sym, pin_id).unwrap(), pin_len, "0.15", LengthUnit::In).unwrap();
    assert_eq!(node(&sym, pin_id).unwrap().get("length").unwrap().num(0), Some(3.81));
    set_field_in(node_mut(&mut sym, pin_id).unwrap(), pin_num_sz, "50 + 0.254mm", LengthUnit::Mil).unwrap();
    let num_font = node(&sym, pin_id).unwrap().at(&["number", "effects", "font", "size"]).unwrap();
    assert_eq!((num_font.num(0), num_font.num(1)), (Some(1.524), Some(1.524)));
    assert_eq!(pin_fs.iter().find(|f| f.label == "Number").unwrap().kind, FieldKind::Text);
    assert!(set_field_in(node_mut(&mut sym, pin_id).unwrap(), pin_len, "-1", LengthUnit::Mil).is_err());

    // 2. Footprint pad, 3D model, and dimension fields
    let mut fp = sexpr::parse(
        r#"(footprint "R" (version 20260206) (layer "F.Cu")
            (pad "1" smd roundrect (at 0.508 0 45) (size 1.016 0.508) (layers "F.Cu") (roundrect_rratio 0.25) (clearance 0.254))
            (model "a.step" (offset (xyz 2.54 0 0)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 90)))
            (dimension (type aligned) (layer "F.Fab") (pts (xy 0 0) (xy 10 0)) (height 2)
                (gr_text "10" (at 5 2) (layer "F.Fab") (effects (font (size 1 1) (thickness 0.15))))
                (format (prefix "") (suffix "") (units 3) (units_format 1) (precision 4))
                (style (thickness 0.254) (arrow_length 1.27) (text_position_mode 0) (extension_height 0.508) (extension_offset 0.508))))"#,
    )
    .unwrap();
    let pad_id = id(0, fp.items().iter().position(|n| n.key() == "pad").unwrap());
    let pad_fs = FootprintKind.fields(&fp, Some(pad_id));
    let w = pad_fs.iter().find(|f| f.label == "Width").unwrap();
    let ratio = pad_fs.iter().find(|f| f.label == "Corner ratio").unwrap();
    let angle = pad_fs.iter().find(|f| f.label == "Angle").unwrap();
    let clr = pad_fs.iter().find(|f| f.label == "Clearance").unwrap();
    assert_eq!(w.kind, FieldKind::Length);
    assert_eq!(ratio.kind, FieldKind::Number);
    assert_eq!(angle.kind, FieldKind::Number);
    assert_eq!(clr.kind, FieldKind::OptionalLength);
    assert_eq!(format_field_value(w, LengthUnit::Mil), "40 mil");
    assert_eq!(format_field_value(ratio, LengthUnit::Mil), "0.25");
    assert_eq!(format_field_value(angle, LengthUnit::In), "45");
    assert_eq!(format_field_value(clr, LengthUnit::In), "0.01 in");
    set_field_in(node_mut(&mut fp, pad_id).unwrap(), w, "60", LengthUnit::Mil).unwrap();
    assert_eq!(node(&fp, pad_id).unwrap().get("size").unwrap().num(0), Some(1.524));
    assert!(set_field_in(node_mut(&mut fp, pad_id).unwrap(), w, "0", LengthUnit::In).is_err());

    let model_id = id(0, fp.items().iter().position(|n| n.key() == "model").unwrap());
    let model_fs = FootprintKind.fields(&fp, Some(model_id));
    let off_x = model_fs.iter().find(|f| f.label == "Offset X").unwrap();
    let scale_x = model_fs.iter().find(|f| f.label == "Scale X").unwrap();
    let rot_z = model_fs.iter().find(|f| f.label == "Rotation Z").unwrap();
    assert_eq!(off_x.kind, FieldKind::Length);
    assert_eq!(scale_x.kind, FieldKind::Number);
    assert_eq!(rot_z.kind, FieldKind::Number);
    assert_eq!(format_field_value(off_x, LengthUnit::Mil), "100 mil");
    assert_eq!(format_field_value(scale_x, LengthUnit::Mil), "1");
    assert_eq!(format_field_value(rot_z, LengthUnit::In), "90");
    set_field_in(node_mut(&mut fp, model_id).unwrap(), off_x, "0.2", LengthUnit::In).unwrap();
    assert_eq!(node(&fp, model_id).unwrap().at(&["offset", "xyz"]).unwrap().num(0), Some(5.08));

    let dim_id = id(0, fp.items().iter().position(|n| n.key() == "dimension").unwrap());
    let dim_fs = FootprintKind.fields(&fp, Some(dim_id));
    let dim_lw = dim_fs.iter().find(|f| f.label == "Line width").unwrap();
    assert_eq!(dim_lw.kind, FieldKind::Length);
    assert_eq!(format_field_value(dim_lw, LengthUnit::Mil), "10 mil");
    set_field_in(node_mut(&mut fp, dim_id).unwrap(), dim_lw, "20", LengthUnit::Mil).unwrap();
    assert_eq!(node(&fp, dim_id).unwrap().at(&["style", "thickness"]).unwrap().num(0), Some(0.508));
}
