//! How a schematic draws its items: the colour, width and line style of an item itself, and else
//! those of its net's classes. Dashed lines of a board are here too.
use super::*;
#[path = "symbol_hatch.rs"]
mod hatch;
use sexpr::Sexpr;
use std::collections::HashSet;

/// Behind everything on the canvas.
const PAPER: u32 = 0x0b0f14;
/// The line of a class or item that names none.
pub(super) const LINE: f64 = 0.1524;
/// The bus width of a class that names none (12 mil).
const BUS: f64 = 0.3048;
/// How far KiCad draws free text of a schematic above its place, whatever its size.
const RAISED: f64 = 0.25;
/// The cross over a part or sheet that is not to be fitted, as KiCad has it.
const CROSS: u32 = 0xdc090d;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Look {
    /// As the canvas has them, with their opacity.
    color: Option<u32>,
    fill: Option<u32>,
    hatch: Option<hatch::Pattern>,
    words: Option<u32>,
    width: Option<f64>,
    /// `solid`, `dash`, `dot`, `dash_dot` or `dash_dot_dot`, by number as in a project.
    style: Option<u8>,
    /// Free text, which KiCad draws a little above its place.
    raised: bool,
    /// An area in a colour of its own, which lies under the lines of its symbol.
    pub(super) under: bool,
}

/// How the shapes and the texts in the body of a symbol look, each in the order of the library.
type Body = std::sync::Arc<[Vec<Look>; 2]>;
/// The optional outline font faces of texts in the body of a symbol, in library order.
type BodyFaces = std::sync::Arc<Vec<Option<String>>>;

/// The settings of a net class that say how its wires look.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Class {
    color: Option<u32>,
    style: Option<u8>,
    wire: Option<f64>,
    bus: Option<f64>,
}

#[derive(Clone, Default)]
pub(super) struct Looks {
    pub(super) areas: HashSet<(u64, u64)>,
    own: HashMap<(u64, u64), Look>,
    tables: HashMap<(u64, u64), TableStyle>,
    /// In the order that counts: the first that says something is followed. `Default` is last.
    classes: Vec<(String, Class)>,
    /// Which class nets of such a name are in, and which net by itself.
    patterns: Vec<(String, regex::Regex)>,
    assigned: HashMap<String, Vec<String>>,
    /// The classes that labels on the sheet give.
    flags: Vec<(String, String)>,
    /// Every wire, junction and label on a net, with what its classes make of it.
    nets: HashMap<u64, Class>,
    /// Bus entries that lead to a wire, whose colour they have then.
    entries: HashSet<u64>,
    /// The symbols whose bodies have colours or line styles of their own.
    bodies: HashMap<(u64, u64), Body>,
    /// The symbols whose body texts name an outline font face, in library text order.
    body_faces: HashMap<(u64, u64), BodyFaces>,
    /// The fonts of the computer that texts name, by the item, and for a field with its name.
    faces: HashMap<(u64, u64), Vec<(String, String)>>,
    /// The fonts that the sheet brings along.
    pub(super) files: (u64, std::sync::Arc<str>),
    /// The colours of fields, by what they are on and their name.
    fields: HashMap<(u64, u64), Vec<(String, u32)>>,
    /// The parts that are not to be fitted, which are drawn in grey.
    unfitted: HashSet<(u64, u64)>,
    /// Changes when a sheet symbol or a page does.
    pub(super) sheets: u64,
    /// The function chosen for a pin that has several, by the pin.
    alternates: HashMap<(u64, u64), String>,
    /// The pins that have several, see `pin_icons`.
    pub(super) several: HashMap<(u64, u64), bool>,
    /// The words of sheet pins, and of labels on a bus, that have a colour of their own.
    words: HashMap<(u64, u64), Option<u32>>,
    /// The revision and the copy of the sheet that `nets` was read for.
    pub(super) read: Option<(u64, Option<(String, String)>)>,
    /// The drawing changed though the sheet did not.
    pub(super) redrawn: bool,
    dash: f64,
    gap: f64,
    /// How wide a dot is that has no size of its own. `None` if such dots are not drawn.
    dot: Option<f64>,
}

/// A net class pattern as KiCad reads it: `*` and `?` for the whole name, or else an expression.
pub(crate) fn pattern(text: &str) -> Option<regex::Regex> {
    let plain = regex::escape(text).replace(r"\*", ".*").replace(r"\?", ".");
    let whole = |p: &str| regex::Regex::new(&format!("^(?s:{p})$")).ok();
    // An expression that is wrong counts for nothing beside the plain reading.
    match regex::Regex::new(text) {
        Ok(_) => whole(&format!("{plain}|{text}")),
        Err(_) => whole(&plain),
    }
}

fn light(c: u32) -> f64 {
    let part = |shift: u32| {
        let v = f64::from(c >> shift & 0xff) / 255.;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0) + 0.05
}

/// The scene shares an item ID between the table's outer lines, header
/// and separators. The header uses the border stroke even on interior lines.
#[derive(Clone)]
struct TableStyle {
    cells: Vec<CellStyle>,
    border: Look,
    inner: Look,
    border_lines: HashSet<[[i64; 2]; 2]>,
}

impl TableStyle {
    fn segment(a: XY, b: XY) -> [[i64; 2]; 2] {
        let mut ends = [a, b].map(|p| p.map(|v| (v * 1e6).round() as i64));
        ends.sort_unstable();
        ends
    }

    fn read(table: &Sexpr) -> Option<Self> {
        let cells = table.get("cells")?;
        let columns = table.get("column_count")?.arg(0).parse::<usize>().ok()?;
        let border = table.get("border");
        let mut border_lines = HashSet::new();
        let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        let mut styles = Vec::new();
        for (index, cell) in cells.all("table_cell").enumerate() {
            let Some(style) = CellStyle::read(cell) else { continue };
            let [l, t] = style.min;
            let [r, b] = style.max;
            bounds = [bounds[0].min(l), bounds[1].min(t), bounds[2].max(r), bounds[3].max(b)];
            if index < columns && border.is_some_and(|n| n.flag("header")) {
                border_lines.insert(Self::segment([r, t], [r, b]));
                border_lines.insert(Self::segment([l, b], [r, b]));
            }
            if style.look != Look::default() || style.face.is_some() {
                styles.push(style);
            }
        }
        let [l, t, r, b] = bounds;
        if l >= r || t >= b { return None; }
        if border.is_some_and(|n| n.flag("external")) {
            for side in [[l, t], [r, t], [r, b], [l, b], [l, t]].windows(2) {
                border_lines.insert(Self::segment(side[0], side[1]));
            }
        }
        Some(Self {
            cells: styles,
            border: border.map(Look::read).unwrap_or_default(),
            inner: table.get("separators").map(Look::read).unwrap_or_default(),
            border_lines,
        })
    }

    /// The cell with the text `p`, if it has looks of its own. Without a margin its words start on the edge of two cells.
    fn cell_of(&self, p: &kicad_scene_Prim) -> Option<&CellStyle> {
        let to = |low: u32, high: u32| (f64::from(p.flags & low != 0) - f64::from(p.flags & high != 0)) * 1e-4;
        let [along, down] = [to(KB_FLAG_LEFT, KB_FLAG_RIGHT), to(KB_FLAG_TOP, KB_FLAG_BOTTOM)];
        let [x, y] = xy(p.x0, p.y0);
        let at = if (mm(p.x2) / 90.).round() as i64 % 2 != 0 { [x + down, y - along] } else { [x + along, y + down] };
        self.cells.iter().find(|c| c.contains(at))
    }

    fn line(&self, a: XY, b: XY) -> Look {
        if self.border_lines.contains(&Self::segment(a, b)) { self.border } else { self.inner }
    }
}

/// A table has one scene item. Match its text anchors and filled rectangles to
/// cells spatially, since empty cells and covered spans may emit no primitives.
#[derive(Clone)]
struct CellStyle {
    min: XY,
    max: XY,
    look: Look,
    /// The font of the computer that its words are in.
    face: Option<String>,
}

impl CellStyle {
    fn read(cell: &Sexpr) -> Option<Self> {
        if cell.get("span").is_some_and(|s| s.num(0) == Some(0.) || s.num(1) == Some(0.)) {
            return None;
        }
        let at = cell.get("at")?;
        let size = cell.get("size")?;
        let axis = |i| -> Option<_> {
            let a = at.num(i)?;
            let b = a + size.num(i)?;
            Some((a.min(b), a.max(b)))
        };
        let ((x, r), (y, b)) = (axis(0)?, axis(1)?);
        let mut look = Look::read(cell);
        // An explicit fill replaces the canvas as the background. Keep the
        // saved colours whenever the text has enough contrast against it.
        if look.fill.is_some() {
            look.fill = cell.get("fill").and_then(raw_color);
            look.words = cell.at(&["effects", "font"]).and_then(raw_color);
        }
        (x < r && y < b).then_some(Self {
            min: [x, y], max: [r, b], look, face: Doc::face(cell),
        })
    }

    fn contains(&self, [x, y]: XY) -> bool {
        self.min[0] <= x && x <= self.max[0] && self.min[1] <= y && y <= self.max[1]
    }
}

fn raw_color(n: &Sexpr) -> Option<u32> {
    let c = n.get("color")?;
    let byte = |v: f64| v.round().clamp(0., 255.) as u32;
    let alpha = byte(c.num(3)? * 255.);
    (alpha != 0).then_some(byte(c.num(0)?) << 24 | byte(c.num(1)?) << 16 | byte(c.num(2)?) << 8 | alpha)
}

fn cell_ink(ink: u32, fill: u32) -> u32 {
    let alpha = f64::from(fill & 255) / 255.;
    let mix = |a: u32, b: u32, t: f64| [16, 8, 0].into_iter().fold(0, |rgb, shift| {
        let channel = |c: u32| f64::from(c >> shift & 255);
        rgb | ((channel(a) * (1. - t) + channel(b) * t).round() as u32) << shift
    });
    let bg = light(mix(PAPER, fill >> 8, alpha));
    let target = if bg > 0.225 { 0 } else { 0xffffff };
    for step in 0..=20 {
        let rgb = mix(ink >> 8, target, f64::from(step) / 20.);
        let fg = light(rgb);
        if fg.max(bg) >= 4.5 * fg.min(bg) {
            return rgb << 8 | (ink & 255);
        }
    }
    ink
}

/// A colour picked for white paper, lightened as far as it takes to be seen on the dark canvas.
fn legible(rgb: u32) -> u32 {
    let mix = |t: f64| [16, 8, 0].iter().fold(0, |all, &s| {
        let v = f64::from(rgb >> s & 0xff);
        all | ((v + (255. - v) * t).round() as u32) << s
    });
    (0..=20).map(|n| mix(f64::from(n) / 20.)).find(|&c| light(c) >= 6. * light(PAPER)).unwrap_or(0xffffff)
}

/// Grey halfway to the paper, as KiCad has what is not to be fitted.
fn faded(rgba: u32) -> u32 {
    let part = |c: u32, shift: u32| c >> shift & 0xff;
    let rgb = [24, 16, 8].map(|s| part(rgba, s));
    let light = (rgb.iter().max().unwrap_or(&0) + rgb.iter().min().unwrap_or(&0)) / 2;
    [16, 8, 0].iter().fold(0, |all, &s| all | ((light + part(PAPER, s)) / 2) << s) << 8 | rgba & 0xff
}

/// `(color r g b a)`; all zero means that none was picked.
pub(crate) fn picked(n: &Sexpr) -> Option<u32> {
    let c = n.get("color")?;
    let [r, g, b, a] = [0, 1, 2, 3].map(|i| c.num(i).unwrap_or(0.));
    shade([r, g, b], a)
}

fn shade(rgb: [f64; 3], a: f64) -> Option<u32> {
    let [r, g, b] = rgb.map(|v| v.round().clamp(0., 255.) as u32);
    (r | g | b != 0 || a > 0.).then(|| legible(r << 16 | g << 8 | b) << 8 | (a.clamp(0., 1.) * 255.).round() as u32)
}

/// `rgb(1, 2, 3)` or `rgba(1, 2, 3, 0.5)`, as a project has them.
fn css(text: &str) -> Option<u32> {
    let inside = text.split_once('(')?.1.split_once(')')?.0;
    let part: Vec<f64> = inside.split(',').map(|v| v.trim().parse()).collect::<Result<_, _>>().ok()?;
    shade([*part.first()?, *part.get(1)?, *part.get(2)?], part.get(3).copied().unwrap_or(1.)).filter(|c| c & 0xff != 0)
}

/// Symbol instance properties as `schematic.blood:449-456` populates `b.vars`.
fn symbol_vars(sym: &Sexpr) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    for p in sym.all("property") {
        if !matches!(p.items().get(1), Some(Sexpr::Atom(_))) || !matches!(p.items().get(2), Some(Sexpr::Atom(_))) {
            continue;
        }
        let name = p.arg(0);
        let val = p.arg(1);
        match name.as_str() {
            "Reference" => { vars.insert("REFERENCE".into(), val.clone()); }
            "Value" => { vars.insert("VALUE".into(), val.clone()); }
            "Footprint" => { vars.insert("FOOTPRINT".into(), val.clone()); }
            "Datasheet" => { vars.insert("DATASHEET".into(), val.clone()); }
            _ => {}
        }
        vars.insert(name, val);
    }
    vars
}

/// Exact mirror of `scene.blood:823-840`: single-pass `${NAME}` expansion; unknown names stay literal.
fn expand_body_text(s: &str, vars: &HashMap<String, String>) -> String {
    if !s.contains("${") {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let Some(rel) = s[i..].find("${") else {
            out.push_str(&s[i..]);
            break;
        };
        let at = i + rel;
        out.push_str(&s[i..at]);
        let Some(end_rel) = s[at..].find('}') else {
            out.push_str(&s[at..]);
            break;
        };
        let end = at + end_rel;
        let key = &s[at + 2..end];
        if let Some(v) = vars.get(key) {
            out.push_str(v);
        } else {
            out.push_str(&s[at..=end]);
        }
        i = end + 1;
    }
    out
}

fn plain_look(l: &Look) -> bool {
    *l == Look::default() || *l == Look { style: Some(0), ..Look::default() }
}

/// Cached library body template before per-instance `${...}` filtering.
struct BodyTemplate {
    shapes: Vec<Look>,
    texts: Vec<(String, Look, Option<String>)>,
    has_vars: bool,
    plain_body: Option<Body>,
    plain_faces: Option<BodyFaces>,
}

impl BodyTemplate {
    fn of(lib: &Sexpr, unit: u32, style: u32) -> Self {
        let mut shapes = vec![];
        let mut texts = vec![];
        let mut has_vars = false;
        for part in lib.all("symbol") {
            let name = part.arg(0);
            let mut ends = name.rsplitn(3, '_').map(|n| n.parse().unwrap_or(0));
            let (s, u) = (ends.next().unwrap_or(0), ends.next().unwrap_or(0));
            if (u != 0 && u != unit) || (s != 0 && s != style) {
                continue;
            }
            for n in part.items() {
                match n.key() {
                    "arc" | "bezier" | "circle" | "curve" | "line" | "polyline" | "rectangle" => {
                        shapes.push(Look { width: None, raised: false, ..Look::read(n) });
                    }
                    "text" => {
                        let raw = n.arg(0);
                        if !raw.is_empty() {
                            if raw.contains("${") {
                                has_vars = true;
                            }
                            texts.push((raw, Look { width: None, raised: false, ..Look::read(n) }, Doc::face(n)));
                        }
                    }
                    _ => {}
                }
            }
        }
        let plain_body = if !has_vars {
            let t_looks: Vec<Look> = texts.iter().map(|(_, l, _)| *l).collect();
            (!shapes.iter().all(plain_look) || !t_looks.iter().all(plain_look))
                .then(|| [shapes.clone(), t_looks].into())
        } else {
            None
        };
        let plain_faces = if !has_vars {
            let f: Vec<Option<String>> = texts.iter().map(|(_, _, f)| f.clone()).collect();
            f.iter().any(Option::is_some).then(|| f.into())
        } else {
            None
        };
        Self { shapes, texts, has_vars, plain_body, plain_faces }
    }

    fn resolve(&self, sym: &Sexpr) -> (Option<Body>, Option<BodyFaces>) {
        if !self.has_vars {
            return (self.plain_body.clone(), self.plain_faces.clone());
        }
        let vars = symbol_vars(sym);
        let mut t_looks = vec![];
        let mut faces = vec![];
        for (raw, look, face) in &self.texts {
            if !expand_body_text(raw, &vars).is_empty() {
                t_looks.push(*look);
                faces.push(face.clone());
            }
        }
        let body = (!self.shapes.iter().all(plain_look) || !t_looks.iter().all(plain_look))
            .then(|| [self.shapes.clone(), t_looks].into());
        let faces = faces.iter().any(Option::is_some).then(|| faces.into());
        (body, faces)
    }
}

/// The body of a library symbol as this unit and style of it show it, if anything in it has a look of its own.
#[cfg(test)]
fn body(lib: &Sexpr, unit: u32, style: u32) -> Option<Body> {
    let mut all = [vec![], vec![]];
    for part in lib.all("symbol") {
        let name = part.arg(0);
        let mut ends = name.rsplitn(3, '_').map(|n| n.parse().unwrap_or(0));
        let (s, u) = (ends.next().unwrap_or(0), ends.next().unwrap_or(0));
        if (u != 0 && u != unit) || (s != 0 && s != style) {
            continue;
        }
        for n in part.items() {
            let which = match n.key() {
                "arc" | "bezier" | "circle" | "curve" | "line" | "polyline" | "rectangle" => 0,
                "text" if !n.arg(0).is_empty() => 1,
                _ => continue,
            };
            all[which].push(Look { width: None, raised: false, ..Look::read(n) });
        }
    }
    (!all.iter().flatten().all(plain_look)).then(|| all.into())
}

impl Looks {
    /// The look and optional outline font face of the next shape or text drawn of a symbol's body. `drawn` counts them.
    pub(super) fn of_body(&self, symbol: Raw, text: bool, drawn: &mut HashMap<(u64, u64), [usize; 2]>) -> (Option<Look>, Option<&str>) {
        let id = (symbol.uuid_hi, symbol.uuid_lo);
        let body = self.bodies.get(&id);
        let faces = if text { self.body_faces.get(&id) } else { None };
        if body.is_none() && faces.is_none() {
            return (None, None);
        }
        let n = &mut drawn.entry(id).or_default()[usize::from(text)];
        *n += 1;
        let idx = *n - 1;
        let look = body.and_then(|b| b[usize::from(text)].get(idx).copied());
        let face = faces.and_then(|f| f.get(idx)).and_then(|f| f.as_deref());
        (look, face)
    }
    fn has_body_faces(&self) -> bool {
        !self.body_faces.is_empty()
    }
    fn read_faces(&mut self, tree: &Sexpr) {
        self.faces.clear();
        for n in tree.items().iter().filter(|n| n.key() != "lib_symbols") {
            let inside = n.items().iter().filter(|c| matches!(c.key(), "property" | "pin")).chain(n.get("cells").into_iter().flat_map(|c| c.all("table_cell")));
            for (c, own) in inside.map(|c| (c, false)).chain([(n, true)]) {
                let Some(face) = Doc::face(c) else { continue };
                let field = !own && c.key() == "property";
                let id = if field { n } else { c }.get("uuid").and_then(|u| uuid_words(&u.arg(0)));
                if let Some(id) = id {
                    self.faces.entry(id).or_default().push((if field { c.arg(0) } else { String::new() }, face));
                }
            }
        }
        // Include document-embedded fonts whenever sheet items or symbol body texts reference a face.
        let files = if self.faces.is_empty() && !self.has_body_faces() { None } else { super::board_text::brought(tree) };
        self.files = super::board_text::marked(files.unwrap_or_default());
    }
    fn read_bodies(&mut self, tree: &Sexpr) {
        let libs: HashMap<String, &Sexpr> = tree.get("lib_symbols").into_iter().flat_map(|l| l.all("symbol")).map(|n| (n.arg(0), n)).collect();
        let mut templates: HashMap<(String, u32, u32), BodyTemplate> = HashMap::new();
        self.bodies.clear();
        self.body_faces.clear();
        for n in tree.all("symbol") {
            let Some(name) = n.get("lib_name").or_else(|| n.get("lib_id")).map(|v| v.arg(0)) else { continue };
            let one = |k: &str| n.get(k).and_then(|v| v.arg(0).parse().ok()).filter(|v| *v > 0);
            let (unit, style) = (one("unit").unwrap_or(1), one("body_style").or_else(|| one("convert")).unwrap_or(1));
            let Some(id) = n.get("uuid").and_then(|u| uuid_words(&u.arg(0))) else { continue };
            let Some(lib) = libs.get(&name) else { continue };
            let tmpl = templates.entry((name, unit, style)).or_insert_with(|| BodyTemplate::of(lib, unit, style));
            let (b, f) = tmpl.resolve(n);
            if let Some(b) = b {
                self.bodies.insert(id, b);
            }
            if let Some(f) = f {
                self.body_faces.insert(id, f);
            }
        }
        self.fields = tree.items().iter().filter_map(|n| {
            let colors: Vec<_> = n.all("property").filter_map(|p| Some((p.arg(0), Look::read(p).words?))).collect();
            (!colors.is_empty()).then_some((uuid_words(&n.get("uuid")?.arg(0))?, colors))
        }).collect();
    }
    /// The name a pin goes by instead of its own.
    pub(super) fn alternate(&self, pin: Raw) -> Option<&str> {
        self.alternates.get(&(pin.uuid_hi, pin.uuid_lo)).map(String::as_str)
    }
    fn read_project(&mut self, root: &Value) {
        let line = |key: &str, usual| root["schematic"]["drawing"][key].as_f64().unwrap_or(usual);
        self.dash = line("dashed_lines_dash_length_ratio", 12.);
        self.gap = line("dashed_lines_gap_length_ratio", 3.);
        let mils = |c: &Value, key: &str| c[key].as_f64().filter(|&w| w > 0.).map(|w| w * 0.0254);
        let net = &root["net_settings"];
        let word = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let mut classes = vec![];
        for c in net["classes"].as_array().into_iter().flatten() {
            let name = word(&c["name"]);
            let class = Class {
                // KiCad keeps a colour that `Default` has from an old version, but does not use it.
                color: c["schematic_color"].as_str().and_then(css).filter(|_| name != "Default"),
                style: c["line_style"].as_u64().map(|s| s as u8),
                wire: mils(c, "wire_width"),
                bus: mils(c, "bus_width"),
            };
            classes.push(((name == "Default", c["priority"].as_i64().unwrap_or(i64::MAX), name), class));
        }
        classes.sort_by(|a, b| a.0.cmp(&b.0));
        self.classes = classes.into_iter().map(|((_, _, name), class)| (name, class)).collect();
        // The choices in Schematic Setup. This goes by `Default`, whatever class the wires are in.
        let choice = root["schematic"]["drawing"]["junction_size_choice"].as_u64().unwrap_or(3);
        let times = [0., 1.7, 4., 6., 9., 12.][choice.min(5) as usize];
        self.dot = (times > 0.).then(|| self.default_class().wire.unwrap_or(LINE) * times);
        let patterns = net["netclass_patterns"].as_array().into_iter().flatten();
        self.patterns = patterns.filter_map(|p| Some((word(&p["netclass"]), pattern(p["pattern"].as_str()?)?))).collect();
        let assigned = net["netclass_assignments"].as_object().into_iter().flatten();
        // One name in older files, a list in newer ones.
        self.assigned = assigned.map(|(net, to)| {
            (net.clone(), to.as_array().map_or_else(|| vec![word(to)], |all| all.iter().map(word).collect()))
        }).collect();
    }
    fn classes_of(&self, net: &str) -> impl Iterator<Item = &(String, Class)> {
        let by_name = self.patterns.iter().filter(|(_, p)| p.is_match(net)).map(|(class, _)| class);
        let by_label = self.flags.iter().filter(|(n, _)| n == net).map(|(_, class)| class);
        let of: Vec<&String> = self.assigned.get(net).into_iter().flatten().chain(by_name).chain(by_label).collect();
        self.classes.iter().filter(move |(name, _)| name == "Default" || of.contains(&name))
    }
    /// What there is to say of a wire without a net of its own.
    fn default_class(&self) -> Class {
        self.classes.iter().find(|c| c.0 == "Default").map(|c| c.1).unwrap_or_default()
    }
    /// How wide a dot is on the wire or junction `id`, which may have a size of its own.
    pub(super) fn dot(&self, id: u64, own: Option<f64>) -> f64 {
        // A dot of one unit is one that is not to be drawn, also where the file says so.
        let Some(size) = own.filter(|size| *size >= 0.5e-4).or(self.dot).filter(|size| *size >= 1.5e-4) else { return 1e-4 };
        let class = self.nets.get(&id).copied().unwrap_or_else(|| self.default_class());
        size.max(class.wire.unwrap_or(LINE) * 1.7)
    }
    /// What all the classes of a net together say.
    fn class_of(&self, net: &str) -> Class {
        self.classes_of(net).fold(Class::default(), |all, (_, c)| Class {
            color: all.color.or(c.color),
            style: all.style.or(c.style),
            wire: all.wire.or(c.wire),
            bus: all.bus.or(c.bus),
        })
    }
}

impl Look {
    fn read(n: &Sexpr) -> Self {
        let stroke = n.get("stroke");
        let style = stroke.and_then(|s| s.get("type")).map(|t| t.arg(0));
        let kind = n.at(&["fill", "type"]).map(|t| t.arg(0)).unwrap_or_default();
        let fill = n.get("fill").filter(|_| !matches!(kind.as_str(), "none" | "outline" | "background"));
        // A junction has its colour outside.
        let color = stroke.and_then(picked).or_else(|| picked(n));
        Self {
            color,
            // An area that is filled like its outline has the colour of that.
            fill: match (n.key(), kind.as_str()) {
                ("sheet", _) => fill.and_then(raw_color),
                (_, "outline") => color,
                _ => fill.and_then(picked),
            },
            hatch: hatch::Pattern::read(&kind),
            under: kind == "color",
            words: n.at(&["effects", "font"]).and_then(picked),
            // That of a junction is its diameter.
            width: stroke.and_then(|s| s.get("width")).or_else(|| n.get("diameter").filter(|_| n.key() == "junction"))
                .and_then(|w| w.num(0)).filter(|&w| w > 0.),
            style: style.and_then(|s| ["solid", "dash", "dot", "dash_dot", "dash_dot_dot"].iter().position(|k| *k == s)).map(|k| k as u8),
            raised: n.key() == "text",
        }
    }
}

/// The lengths of KiCad's marks and gaps for a line style.
fn marks(style: u8, w: f64, dash: f64, gap: f64) -> Vec<f64> {
    let (dash, dot, gap) = ((dash - 1.).max(1.) * w, 0.2 * w, (gap + 1.).max(1.) * w);
    match style {
        1 => vec![dash, gap],
        2 => vec![dot, gap],
        3 => vec![dash, gap, dot, gap],
        4 => vec![dash, gap, dot, gap, dot, gap],
        _ => vec![],
    }
}

/// The parts of a line that such marks leave.
fn cut(line: &[XY], marks: &[f64]) -> Vec<[XY; 2]> {
    let (mut out, mut k, mut left) = (vec![], 0, marks.first().copied().unwrap_or(f64::INFINITY));
    for pair in line.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        let whole = (b[0] - a[0]).hypot(b[1] - a[1]);
        let at = |d: f64| [0, 1].map(|i| a[i] + (b[i] - a[i]) * d / whole);
        let mut done = 0.;
        while whole - done > 1e-9 {
            let step = left.min(whole - done);
            if k % 2 == 0 {
                out.push([at(done), at(done + step)]);
            }
            done += step;
            left -= step;
            if left <= 1e-9 {
                k = (k + 1) % marks.len();
                left = marks[k];
            }
        }
        // Even a wrong file must not fill the memory.
        if out.len() > 100_000 {
            break;
        }
    }
    out
}

/// The outline of a shape as one line, for cutting.
pub(super) fn outline(shape: &Shape) -> Option<(Vec<XY>, f64)> {
    let round = |c: &XY, r: f64, from: f64, sweep: f64| {
        let n = (sweep.abs() / 3.).ceil().max(8.) as usize;
        (0..=n).map(|i| {
            let (s, k) = (from + sweep * i as f64 / n as f64).to_radians().sin_cos();
            [c[0] + r * k, c[1] + r * s]
        }).collect()
    };
    Some(match shape {
        Shape::Line(a, b, w) => (vec![*a, *b], *w),
        Shape::Polygon(v, w) if *w > 0. && v.len() > 1 => (v.iter().chain(v.first()).copied().collect(), *w),
        Shape::Circle(c, r, w) if *w > 0. => (round(c, *r, 0., 360.), *w),
        Shape::Arc(c, r, from, sweep, w) => (round(c, *r, *from, *sweep), *w),
        _ => return None,
    })
}

/// The library editor uses the same outline clipping and line spacing as
/// placed symbols. A missing pattern means the normal fill path applies.
pub(crate) fn symbol_hatch(kind: &str, shape: &Shape, color: u32) -> Vec<(Shape, u32)> {
    hatch::Pattern::read(kind).map_or_else(Vec::new, |p| p.lines(shape, color))
}

/// The shape in the marks of the item's own line style, or nothing when its line is solid.
pub(crate) fn dashes(shape: &Shape, n: &Sexpr) -> Option<Vec<Shape>> {
    let style = Look::read(n).style.filter(|s| *s > 0)?;
    outline(shape)?;
    Some(dashed(shape.clone(), style, 12., 3.))
}

impl Doc {
    /// Hatch colours follow the fill, falling back to the outline.
    pub(super) fn hatching(&self, item: Raw, body: Option<Look>, layer: u32) -> Option<impl FnOnce(Shape) -> Vec<(Shape, u32)> + use<>> {
        let own = body.or_else(|| self.looks.own.get(&(item.uuid_hi, item.uuid_lo)).copied())?;
        let pattern = own.hatch?;
        let color = own.fill.or(own.color).unwrap_or(layer);
        let color = if self.is_unfitted(item) { faded(color) } else { color };
        Some(move |shape| pattern.lines(&shape, color))
    }

    /// Reads what the sheet gives its own items, and once what its project gives the classes.
    pub(super) fn read_looks(&mut self) -> R<()> {
        if self.kind == KB_DOC_BOARD {
            let setup = self.section("setup").ok();
            let ratio = |key: &str, usual| setup.as_ref().and_then(|s| s.at(&["pcbplotparams", key])?.num(0)).unwrap_or(usual);
            let now = (ratio("dashed_line_dash_ratio", 12.), ratio("dashed_line_gap_ratio", 3.));
            if now != (self.looks.dash, self.looks.gap) {
                (self.looks.dash, self.looks.gap) = now;
                self.looks.redrawn = true;
            }
            return Ok(());
        }
        if self.kind != KB_DOC_SCHEMATIC {
            return Ok(());
        }
        if self.looks.read.is_none() {
            self.looks.read_project(&self.root_project());
        }
        let mut tree = sexpr::parse(&String::from_utf8_lossy(&self.render()?)).map_err(|e| e.to_string())?;
        // Without a copy the units are drawn as the file has them.
        if self.here.is_some() {
            self.show_units(&mut tree);
        }
        let known = |n: &&Sexpr| !matches!(n.key(), "symbol" | "lib_symbols" | "sheet_instances");
        self.looks.areas = tree.all("rule_area").filter_map(|n| uuid_words(&n.at(&["polyline", "uuid"])?.arg(0))).collect();
        self.looks.own = tree.items().iter().filter(known).filter_map(|n| {
            // The outline of a rule area is a shape inside it.
            let n = if n.key() == "rule_area" { n.get("polyline")? } else { n };
            let look = Look::read(n);
            (look != Look::default()).then_some((uuid_words(&n.get("uuid")?.arg(0))?, look))
        }).collect();
        let unfitted = tree.items().iter().filter(|n| matches!(n.key(), "symbol" | "sheet") && n.get("dnp").is_some_and(|d| d.arg(0) == "yes"));
        let pins = tree.items().iter().filter(|n| n.key() == "symbol").flat_map(|n| n.all("pin"));
        self.looks.alternates = pins.filter_map(|n| Some((uuid_words(&n.get("uuid")?.arg(0))?, n.get("alternate")?.arg(0)))).collect();
        self.looks.several = pin_icons::read(&tree);
        self.looks.tables = tree.all("table").filter_map(|table| {
            Some((uuid_words(&table.get("uuid")?.arg(0))?, TableStyle::read(table)?))
        }).collect();
        self.looks.read_bodies(&tree);
        self.looks.read_faces(&tree);
        let mut mark = std::hash::DefaultHasher::new();
        for n in tree.items().iter().filter(|n| matches!(n.key(), "sheet" | "sheet_instances")) {
            std::hash::Hash::hash(&n.compact(), &mut mark);
        }
        self.looks.sheets = std::hash::Hasher::finish(&mark);
        self.looks.unfitted = unfitted.filter_map(|n| uuid_words(&n.get("uuid")?.arg(0))).collect();
        Ok(())
    }

    /// The font of the computer that a text of the sheet names.
    pub(super) fn sheet_face(&self, p: &kicad_scene_Prim) -> Option<String> {
        let t = self.items[p.item as usize];
        if t.kind == KB_ITEM_TEXT && let Some(table) = self.looks.tables.get(&(t.uuid_hi, t.uuid_lo)) {
            return table.cell_of(p)?.face.clone();
        }
        if self.looks.faces.is_empty() {
            return None;
        }
        let field = t.kind == KB_ITEM_FIELD;
        let on = if field { *self.items.get(t.parent as usize)? } else { t };
        let name = if field { self.text_at(t.name_off, t.name_len).ok()? } else { "" };
        self.looks.faces.get(&(on.uuid_hi, on.uuid_lo))?.iter().find(|f| f.0 == name).map(|f| f.1.clone())
    }
    /// Whether KiCad draws this a little above its place.
    pub(super) fn is_raised(&self, t: Raw) -> bool {
        self.looks.own.get(&(t.uuid_hi, t.uuid_lo)).is_some_and(|l| l.raised)
    }
    /// Letters that are drawn as areas have the colour of the text, which `styled` knows for strokes, and its place.
    pub(super) fn inked(&self, p: &kicad_scene_Prim, id: u64, layer: u32, shape: Shape, body: Option<Look>) -> Vec<(Shape, u32)> {
        let outlined = self.kind == KB_DOC_SCHEMATIC && matches!(shape, Shape::Polygon(..));
        if !outlined {
            return self.styled(p, id, layer, shape, body);
        }
        let up = if self.is_raised(self.items[p.item as usize]) { RAISED } else { 0. };
        let ink = self.styled(p, id, layer, Shape::Strokes(vec![].into(), 0., 0., String::new()), body).first().map_or(layer, |s| s.1);
        vec![(crate::editors::tools::shifted(&shape, [0., -up]), ink)]
    }

    /// Whether an item is, or belongs to, a part that is not to be fitted.
    fn is_unfitted(&self, mut t: kicad_scene_Item) -> bool {
        !self.looks.unfitted.is_empty() && loop {
            if self.looks.unfitted.contains(&(t.uuid_hi, t.uuid_lo)) {
                break true;
            }
            match self.items.get(t.parent as usize) {
                Some(&up) if t.parent != KB_NONE => t = up,
                _ => break false,
            }
        }
    }

    /// The project file of the schematic that this sheet belongs to.
    pub(super) fn root_project_file(&self) -> Option<PathBuf> {
        // Two projects may have the same sheet: the one that it is shown in counts. A schematic that has no
        // project goes by the usual settings, as in KiCad, not by those of a project beside it.
        if let Some(shown) = &self.place.project_file {
            return Some(shown.clone()).filter(|p| p.is_file());
        }
        let own = self.folder.join(format!("{}.kicad_pro", self.project));
        Some(own).filter(|p| p.is_file()).or_else(|| {
            // A sheet inside: the project beside it, or in the folder above.
            [Some(self.folder.as_path()), self.folder.parent()].into_iter().flatten().find_map(|dir| {
                let files = dir.read_dir().ok()?.flatten().map(|f| f.path());
                files.filter(|p| p.extension().is_some_and(|e| e == "kicad_pro")).min()
            })
        })
    }
    fn root_project(&self) -> Value {
        self.root_project_file().and_then(|p| serde_json::from_slice(&fs::read(p).ok()?).ok()).unwrap_or_default()
    }

    /// Whether any class of the project changes how a wire or bus looks.
    fn classes_show(&self) -> bool {
        let looks = &self.looks;
        looks.classes.iter().any(|(_, c)| {
            c.color.is_some()
                || c.style.is_some_and(|s| s > 0)
                || c.wire.is_some_and(|w| (w - LINE).abs() > 1e-6)
                || c.bus.is_some_and(|w| (w - BUS).abs() > 1e-6)
        })
    }

    /// Whether the wires may be on other nets, or the classes other ones, than they are drawn for.
    pub(super) fn classes_stale(&self) -> bool {
        self.kind == KB_DOC_SCHEMATIC && self.classes_show() && self.looks.read != Some((self.rev, self.here.clone()))
    }

    /// Keeps the colours there are, so that a sheet whose nets cannot be read is not tried over and over.
    pub(super) fn give_up_classes(&mut self) {
        self.looks.read = Some((self.rev, self.here.clone()));
    }

    /// Works out again which class each wire has, and draws it so. It takes longer than an edit may,
    /// so it is asked for on its own. False if nothing changed.
    pub(super) fn show_classes(&mut self) -> R<bool> {
        let now = Some((self.rev, self.here.clone()));
        if self.kind != KB_DOC_SCHEMATIC || self.looks.read == now {
            return Ok(false);
        }
        // Set first, so that a sheet whose nets cannot be read is not tried over and over.
        self.looks.read = now;
        let (mut nets, mut entries, mut words) = (HashMap::new(), HashSet::new(), HashMap::new());
        if self.classes_show() {
            let mut looks = std::mem::take(&mut self.looks);
            let mut on_bus: Vec<u64> = vec![];
            let found = self.drawn_nets().map(|(of, sheet)| {
                looks.flags = sheet.flags.clone();
                let mut known: HashMap<&str, Class> = HashMap::new();
                for (id, net) in of.iter().chain(sheet.entries.iter().map(|(id, net)| (id, net))) {
                    nets.insert(*id, *known.entry(net).or_insert_with(|| looks.class_of(net)));
                }
                // A bus is drawn as its nets are if they are all in the same classes.
                let together = |inside: &[String]| {
                    let names = |net: &String| looks.classes_of(net).map(|c| &c.0).collect::<Vec<_>>();
                    let first = inside.first()?;
                    inside.iter().all(|n| names(n) == names(first)).then(|| looks.class_of(first))
                };
                for (ids, inside) in &sheet.buses {
                    nets.extend(together(inside).into_iter().flat_map(|class| ids.iter().map(move |&id| (id, class))));
                    on_bus.extend(ids);
                }
                // No colour here stands for that of a bus.
                words.extend(sheet.sheet_pins.iter().filter_map(|(&pin, (inside, bus))| {
                    let color = together(inside).and_then(|c| c.color);
                    (*bus || color.is_some()).then_some((pin, color))
                }));
                entries.extend(sheet.entries.iter().map(|e| e.0));
            });
            self.looks = looks;
            found?;
            for id in on_bus {
                let (Ok(t), color) = (self.get(id), nets.get(&id).and_then(|c: &Class| c.color)) else { continue };
                if t.kind == KB_ITEM_LABEL {
                    words.insert((t.uuid_hi, t.uuid_lo), color);
                }
            }
        }
        if (&self.looks.nets, &self.looks.entries, &self.looks.words) == (&nets, &entries, &words) {
            return Ok(false);
        }
        self.looks.nets = nets;
        self.looks.entries = entries;
        self.looks.words = words;
        self.looks.redrawn = true;
        self.refresh()?;
        Ok(true)
    }

    /// The colour of its own that a field has.
    fn field_color(&self, t: Raw) -> Option<u32> {
        if t.kind != KB_ITEM_FIELD || self.looks.fields.is_empty() {
            return None;
        }
        let on = self.items.get(t.parent as usize)?;
        let name = self.text_at(t.name_off, t.name_len).ok()?;
        self.looks.fields.get(&(on.uuid_hi, on.uuid_lo))?.iter().find(|(n, _)| n == name).map(|(_, c)| *c)
    }

    /// How the shapes of one record are drawn, in KiCad's order: its own look, its class, its layer.
    /// `body` is that of a shape in the body of a symbol.
    pub(super) fn styled(&self, p: &kicad_scene_Prim, id: u64, layer: u32, shape: Shape, body: Option<Look>) -> Vec<(Shape, u32)> {
        let t = self.items[p.item as usize];
        if self.kind == KB_DOC_BOARD {
            return if p.flags & KB_FLAG_DASHED == 0 { vec![(shape, layer)] } else {
                let own = self.expression(t).map(|n| Look::read(&n)).unwrap_or_default();
                dashed(shape, own.style.unwrap_or(1), self.looks.dash, self.looks.gap).into_iter().map(|s| (s, layer)).collect()
            };
        }
        if self.kind != KB_DOC_SCHEMATIC {
            return vec![(shape, layer)];
        }
        if self.is_unfitted(t) {
            // Its only lines on the layer for notes are those of the cross.
            let cross = matches!(t.kind, KB_ITEM_SYMBOL | KB_ITEM_SHEET) && p.layer as u32 == KB_LAYER_NOTES as u32;
            let own = body.unwrap_or_default();
            let own = if shape.is_text() { own.words.or_else(|| self.field_color(t)) } else if p.flags & KB_FLAG_FILLED != 0 { own.fill } else { own.color };
            let color = if cross { legible(CROSS) << 8 | 0xff } else { faded(own.unwrap_or(layer)) };
            let filled = shape.is_text() || p.flags & KB_FLAG_FILLED != 0;
            let style = body.and_then(|b| b.style).unwrap_or((p.flags & KB_FLAG_DASHED != 0) as u8);
            let style = if filled { 0 } else { style };
            return dashed(shape, style, self.looks.dash, self.looks.gap).into_iter().map(|s| (s, color)).collect();
        }
        if t.kind == KB_ITEM_SHEET_PIN
            && let Some(parent) = self.items.get(t.parent as usize)
            && let Some(fill) = self.looks.own.get(&(parent.uuid_hi, parent.uuid_lo)).and_then(|l| l.fill)
        {
            let mut ink = layer;
            if shape.is_text() && let Some(word) = self.looks.words.get(&(t.uuid_hi, t.uuid_lo)) {
                ink = word.unwrap_or_else(|| self.layers.iter().find(|l| l.id == KB_LAYER_BUS as i32).map_or(layer, |l| l.color));
            }
            return vec![(shape, cell_ink(ink, fill))];
        }
        if t.kind == KB_ITEM_TEXT && !self.looks.tables.is_empty() && let Some(table) = self.looks.tables.get(&(t.uuid_hi, t.uuid_lo)) {
            if let Shape::Line(a, b, _) = &shape {
                let line = table.line(*a, *b);
                let style = line.style.unwrap_or((p.flags & KB_FLAG_DASHED != 0) as u8);
                let color = line.color.unwrap_or(layer);
                return dashed(shape, style, self.looks.dash, self.looks.gap).into_iter().map(|s| (s, color)).collect();
            }
            let cell = match &shape {
                Shape::Polygon(v, _) if v.len() >= 4 && p.flags & KB_FLAG_FILLED != 0 => {
                    let middle = [(v[0][0] + v[2][0]) / 2., (v[0][1] + v[2][1]) / 2.];
                    table.cells.iter().find(|c| c.contains(middle))
                }
                _ if shape.is_text() => table.cell_of(p),
                _ => None,
            };
            if let Some(cell) = cell.filter(|c| c.look != Look::default()) {
                let ink = cell.look.words.unwrap_or(layer);
                let color = match (shape.is_text(), cell.look.fill) {
                    (true, Some(fill)) => cell_ink(ink, fill),
                    (true, None) => ink,
                    (false, fill) => fill.unwrap_or(layer),
                };
                return vec![(shape, color)];
            }
        }
        let own = body.or_else(|| self.looks.own.get(&(t.uuid_hi, t.uuid_lo)).copied()).unwrap_or_default();
        // The scene emits just the sheet outline. Its pins and fields are
        // separate items drawn afterwards, so paint the background first.
        if t.kind == KB_ITEM_SHEET && p.flags & KB_FLAG_FILLED == 0
            && let Some(fill) = own.fill
            && let Shape::Polygon(vertices, width) = &shape
            && *width > 0.
        {
            let mut items = vec![(Shape::Polygon(vertices.clone(), 0.), fill)];
            let style = own.style.unwrap_or((p.flags & KB_FLAG_DASHED != 0) as u8);
            let color = own.color.unwrap_or(layer);
            items.extend(dashed(shape, style, self.looks.dash, self.looks.gap).into_iter().map(|s| (s, color)));
            return items;
        }
        let wired = matches!(t.kind, KB_ITEM_WIRE | KB_ITEM_BUS | KB_ITEM_JUNCTION | KB_ITEM_LABEL);
        let class = if wired { self.looks.nets.get(&id).copied().unwrap_or_else(|| self.looks.default_class()) } else { Class::default() };
        if shape.is_text() {
            let shape = match shape {
                Shape::Strokes(mut lines, pen, height, words) if own.raised => {
                    std::sync::Arc::make_mut(&mut lines).iter_mut().flatten().for_each(|p| p[1] -= RAISED);
                    Shape::Strokes(lines, pen, height, words)
                }
                shape => shape,
            };
            let bus = || self.layers.iter().find(|l| l.id == KB_LAYER_BUS as i32).map_or(layer, |l| l.color);
            let words = self.looks.words.get(&(t.uuid_hi, t.uuid_lo)).map(|c| c.unwrap_or_else(bus));
            return vec![(shape, own.words.or_else(|| self.field_color(t)).or(class.color).or(words).unwrap_or(layer))];
        }
        match t.kind {
            // The box around a label keeps the colour of its kind.
            KB_ITEM_LABEL => return vec![(shape, own.words.unwrap_or(layer))],
            KB_ITEM_JUNCTION => {
                let shape = match shape {
                    Shape::Circle(at, _, pen) => Shape::Circle(at, self.looks.dot(id, own.width) / 2., pen),
                    shape => shape,
                };
                return vec![(shape, own.color.or(class.color).unwrap_or(layer))];
            }
            _ => {}
        }
        if p.flags & KB_FLAG_FILLED != 0 {
            return vec![(shape, own.fill.unwrap_or(layer))];
        }
        let color = own.color.or(class.color).unwrap_or(layer);
        let entry = self.looks.entries.contains(&id);
        let wire = || self.layers.iter().find(|l| l.id == KB_LAYER_WIRE as i32).map_or(layer, |l| l.color);
        let color = if entry && own.color.or(class.color).is_none() { wire() } else { color };
        let wide = if t.kind == KB_ITEM_BUS && !entry { class.bus } else { class.wire };
        let shape = match (shape, own.width.or(wide)) {
            (Shape::Line(a, b, _), Some(w)) if wired => Shape::Line(a, b, w),
            (shape, _) => shape,
        };
        let style = own.style.or(class.style).unwrap_or((p.flags & KB_FLAG_DASHED != 0) as u8);
        dashed(shape, style, self.looks.dash, self.looks.gap).into_iter().map(|s| (s, color)).collect()
    }
}

/// The shape in pieces if its line is not to be solid.
fn dashed(shape: Shape, style: u8, dash: f64, gap: f64) -> Vec<Shape> {
    if style == 0 {
        return vec![shape];
    }
    let Some((line, w)) = outline(&shape) else { return vec![shape] };
    let marks = marks(style, w, dash, gap);
    if marks.is_empty() {
        return vec![shape];
    }
    cut(&line, &marks).into_iter().map(|[a, b]| Shape::Line(a, b, w)).collect()
}

#[cfg(test)]
#[path = "look_tests.rs"]
mod tests;

#[test]
fn table_cell_contrast_uses_its_own_background() {
    let cell = sexpr::parse(r#"(table_cell "BL" (at 167.64 80.01 0) (size 12.7 5.08)
        (fill (type color) (color 205 208 255 1))
        (effects (font (color 65 215 255 1))))"#).unwrap();
    let style = CellStyle::read(&cell).unwrap();
    assert!(style.contains([179.3875, 82.55]));
    assert!(!style.contains([181., 82.55]));
    let fill = style.look.fill.unwrap();
    let ink = style.look.words.unwrap();
    assert_eq!((fill, ink), (0xcdd0ffff, 0x41d7ffff));
    let adjusted = cell_ink(ink, fill);
    assert!(light(fill >> 8) >= 4.5 * light(adjusted >> 8));
    assert_eq!(cell_ink(ink, 0x10161eff), ink);
    assert_eq!(cell_ink(0x000000ff, fill), 0x000000ff);
    assert_eq!(cell_ink(ink, 0xffffff00), ink);
}

#[test]
fn table_cell_ignores_hidden_spans_and_unstyled_cells() {
    for fields in ["(span 0 0) (fill (type color) (color 10 20 30 1))", "(fill (type none))"] {
        let cell = sexpr::parse(&format!(r#"(table_cell "" (at 0 0) (size 10 10) {fields})"#)).unwrap();
        assert!(CellStyle::read(&cell).is_none_or(|c| c.look == Look::default()));
    }
}

#[test]
fn sheet_background_preserves_dark_and_transparent_colours() {
    let read = |rgba: &str| {
        let node = sexpr::parse(&format!("(sheet (fill (color {rgba})))")).unwrap();
        Look::read(&node).fill
    };
    assert_eq!(read("0 0 0 0.0000"), None);
    assert_eq!(read("0 0 0 1"), Some(0x000000ff));
    assert_eq!(read("21 31 41 0.5"), Some(0x151f2980));
    let white = read("255 255 255 1.0000").unwrap();
    let pin = cell_ink(0xaacfffff, white);
    assert!(light(white >> 8) >= 4.5 * light(pin >> 8));
}

#[test]
fn header_and_external_lines_share_the_border_stroke() {
    let table = sexpr::parse(r#"(table (column_count 2)
        (border (header yes) (external yes) (stroke (type solid) (color 120 26 24 1)))
        (separators (rows yes) (cols yes) (stroke (type dot)))
        (cells
            (table_cell "" (at 1 1) (size 5 2))
            (table_cell "" (at 6 1) (size 5 2))
            (table_cell "" (at 1 3) (size 5 2))
            (table_cell "" (at 6 3) (size 5 2))))"#).unwrap();
    let style = TableStyle::read(&table).unwrap();
    assert!(style.cells.is_empty());
    assert!(style.border.color.is_some());
    assert_eq!(style.line([1., 5.], [11., 5.]), style.border);
    assert_eq!(style.line([6., 3.], [6., 1.]), style.border);
    assert_eq!(style.line([11., 3.], [6., 3.]), style.border);
    assert_eq!(style.line([6., 3.], [6., 5.]).style, Some(2));
}

#[test]
fn symbol_body_text_preserves_outline_font_face_and_embedded_fonts() {
    let sch = sexpr::parse(r#"(kicad_sch
        (lib_symbols
            (symbol "Demo:U"
                (symbol "U_0_1"
                    (rectangle (start -5 5) (end 5 -5))
                    (text "PLAIN" (at 0 2 0) (effects (font (size 1.27 1.27))))
                    (text "CLK" (at 0 -2 0) (effects (font (face "DejaVu Sans") (size 1.27 1.27))))
                )
            )
        )
        (symbol (lib_id "Demo:U") (at 10 10 0) (unit 1) (uuid "00000000-0000-0000-0000-000000000001"))
        (embedded_files (file (name "demo.ttf") (type font) (data |AAAA|)))
    )"#).unwrap();
    let mut looks = Looks::default();
    looks.read_bodies(&sch);
    looks.read_faces(&sch);
    assert!(looks.has_body_faces());
    assert!(looks.files.1.contains("demo.ttf"));
    let sym = Raw { kind: KB_ITEM_SYMBOL, uuid_hi: 0, uuid_lo: 1, ..unsafe { std::mem::zeroed() } };
    let mut drawn = HashMap::new();
    let (_, f0) = looks.of_body(sym, false, &mut drawn);
    assert_eq!(f0, None);
    let (_, f1) = looks.of_body(sym, true, &mut drawn);
    assert_eq!(f1, None);
    let (_, f2) = looks.of_body(sym, true, &mut drawn);
    assert_eq!(f2, Some("DejaVu Sans"));
}

#[test]
fn symbol_body_text_ordinals_follow_per_instance_variable_expansion() {
    let sch = sexpr::parse(r#"(kicad_sch
        (lib_symbols
            (symbol "Demo:Dual"
                (symbol "Dual_0_1"
                    (text "${FOOTPRINT}" (at 0 4 0) (effects (font (face "DejaVu Sans") (size 1.27 1.27) (color 200 10 10 1))))
                    (text "${DATASHEET}" (at 0 2 0) (effects (font (face "DejaVu Serif") (size 1.27 1.27) (color 10 200 10 1))))
                    (text "${FOOTPRINT}${DATASHEET}" (at 0 0 0) (effects (font (size 1.27 1.27))))
                    (text "HIDDEN" (at 0 -2 0) (effects (font (face "DejaVu Sans Mono") (size 1.27 1.27)) (hide yes)))
                    (text "ABC" (at 0 -4 0) (effects (font (face "Liberation Sans") (size 1.27 1.27) (color 10 10 200 1))))
                )
            )
        )
        (symbol (lib_id "Demo:Dual") (at 10 10 0) (unit 1) (uuid "00000000-0000-0000-0000-000000000001")
            (property "Footprint" "ABC")
            (property "Datasheet" "")
        )
        (symbol (lib_id "Demo:Dual") (at 30 10 0) (unit 1) (uuid "00000000-0000-0000-0000-000000000002")
            (property "Footprint" "")
            (property "Datasheet" "ABC")
        )
        (symbol (lib_id "Demo:Dual") (at 50 10 0) (unit 1) (uuid "00000000-0000-0000-0000-000000000003")
            (property "Footprint" "")
            (property "Datasheet" "")
        )
        (symbol (lib_id "Demo:Dual") (at 70 10 0) (unit 1) (uuid "00000000-0000-0000-0000-000000000004")
            (property "Footprint" "")
        )
        (symbol (lib_id "Demo:Dual") (at 90 10 0) (unit 1) (uuid "00000000-0000-0000-0000-000000000005")
            (property "Footprint" " ")
            (property "Datasheet" "")
        )
    )"#).unwrap();
    let mut looks = Looks::default();
    looks.read_bodies(&sch);
    looks.read_faces(&sch);

    let slots = |lo: u64| -> Vec<(Option<u32>, Option<String>)> {
        let sym = Raw { kind: KB_ITEM_SYMBOL, uuid_hi: 0, uuid_lo: lo, ..unsafe { std::mem::zeroed() } };
        let mut drawn = HashMap::new();
        let mut out = vec![];
        for _ in 0..8 {
            let (l, f) = looks.of_body(sym, true, &mut drawn);
            if l.is_none() && f.is_none() {
                break;
            }
            out.push((l.and_then(|l| l.words), f.map(str::to_owned)));
        }
        out
    };

    // Instance 1: Footprint=ABC, Datasheet="" -> ${FOOTPRINT} (Sans), ${FOOTPRINT}${DATASHEET} (plain), HIDDEN (Mono), ABC (Liberation)
    let s1 = slots(1);
    assert_eq!(s1.iter().map(|(_, f)| f.as_deref()).collect::<Vec<_>>(), vec![
        Some("DejaVu Sans"), None, Some("DejaVu Sans Mono"), Some("Liberation Sans"),
    ]);
    assert!(s1[0].0.is_some() && s1[3].0.is_some() && s1[0].0 != s1[3].0);

    // Instance 2: Footprint="", Datasheet=ABC -> ${DATASHEET} (Serif), ${FOOTPRINT}${DATASHEET} (plain), HIDDEN (Mono), ABC (Liberation)
    let s2 = slots(2);
    assert_eq!(s2.iter().map(|(_, f)| f.as_deref()).collect::<Vec<_>>(), vec![
        Some("DejaVu Serif"), None, Some("DejaVu Sans Mono"), Some("Liberation Sans"),
    ]);
    assert!(s2[0].0.is_some() && s2[0].0 != s1[0].0);

    // Instance 3: both empty -> ${FOOTPRINT}, ${DATASHEET}, ${FOOTPRINT}${DATASHEET} all skipped; HIDDEN (Mono), ABC (Liberation) remain
    let s3 = slots(3);
    assert_eq!(s3.iter().map(|(_, f)| f.as_deref()).collect::<Vec<_>>(), vec![
        Some("DejaVu Sans Mono"), Some("Liberation Sans"),
    ]);

    // Instance 4: Footprint="", Datasheet property absent -> ${DATASHEET} stays literal, ${FOOTPRINT}${DATASHEET} stays literal
    let s4 = slots(4);
    assert_eq!(s4.iter().map(|(_, f)| f.as_deref()).collect::<Vec<_>>(), vec![
        Some("DejaVu Serif"), None, Some("DejaVu Sans Mono"), Some("Liberation Sans"),
    ]);

    // Instance 5: Footprint=" " (non-empty space) -> consumes slot 0 (Sans) and slot 2 (plain)
    let s5 = slots(5);
    assert_eq!(s5.iter().map(|(_, f)| f.as_deref()).collect::<Vec<_>>(), vec![
        Some("DejaVu Sans"), None, Some("DejaVu Sans Mono"), Some("Liberation Sans"),
    ]);
}

#[test]
fn classes_show_detects_bus_only_width_override_and_reset() {
    let mut doc = Doc::default();
    doc.kind = KB_DOC_SCHEMATIC;
    // Bus-only width override (24 mil = 0.6096 mm), default 6 mil wire, transparent color, solid style 0.
    doc.looks.read_project(&serde_json::json!({
        "net_settings": {
            "classes": [
                { "name": "Default", "wire_width": 6, "bus_width": 12, "schematic_color": "rgba(0, 0, 0, 0)", "line_style": 0 },
                { "name": "WideBus", "wire_width": 6, "bus_width": 24, "schematic_color": "rgba(0, 0, 0, 0)", "line_style": 0 }
            ],
            "netclass_patterns": [
                { "netclass": "WideBus", "pattern": "DATA*" }
            ]
        }
    }));
    assert!(doc.classes_show());
    assert!(doc.classes_stale());
    let cls = doc.looks.class_of("DATA0");
    assert!((cls.bus.unwrap() - 0.6096).abs() < 1e-6);

    // Reset back to default 12 mil bus width: no visual override remains.
    doc.looks.read_project(&serde_json::json!({
        "net_settings": {
            "classes": [
                { "name": "Default", "wire_width": 6, "bus_width": 12, "schematic_color": "rgba(0, 0, 0, 0)", "line_style": 0 },
                { "name": "WideBus", "wire_width": 6, "bus_width": 12, "schematic_color": "rgba(0, 0, 0, 0)", "line_style": 0 }
            ]
        }
    }));
    assert!(!doc.classes_show());
    assert!(!doc.classes_stale());
}
