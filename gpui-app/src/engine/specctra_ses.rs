//! Specctra Session (`.ses`) importer matching KiCad 17.4
//! `pcbnew/specctra_import_export/specctra_import.cpp` (`pcbnew.EditorControl.importSpecctraSession`).
//!
//! Parses a Specctra `.ses` file (handling `#` line comments, custom `(parser (string_quote ...))`,
//! `resolution`, `placement`, `routes`, `library_out`, and `network_out`), computes exact integer
//! nanometre coordinates with Y-axis negation, removes unlocked tracks/vias while preserving locked
//! tracks/vias and zones, repositions/flips footprints from `placement`, and generates KiCad
//! `(segment ...)`, `(arc ...)`, and `(via ...)` S-expressions.

use crate::editors::library::uuid;
use crate::editors::sexpr::{Sexpr, atom, list, quote};
use std::collections::{HashMap, HashSet};

/// KiCad signed 32-bit nanometre limit (`±2.147 m`, symmetric so negation never overflows).
const MAX_KICAD_COORD_NM: i64 = i32::MAX as i64;

/// Specctra resolution unit (`specctra_import.cpp:95-107`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SesUnit {
    Inch,
    Mil,
    Cm,
    Mm,
    Um,
}

impl SesUnit {
    fn nm_per_unit(self) -> f64 {
        match self {
            Self::Inch => 25.4e6,
            Self::Mil => 25.4e3,
            Self::Cm => 1e7,
            Self::Mm => 1e6,
            Self::Um => 1e3,
        }
    }

    fn parse(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("inch") {
            Some(Self::Inch)
        } else if s.eq_ignore_ascii_case("mil") {
            Some(Self::Mil)
        } else if s.eq_ignore_ascii_case("cm") {
            Some(Self::Cm)
        } else if s.eq_ignore_ascii_case("mm") {
            Some(Self::Mm)
        } else if s.eq_ignore_ascii_case("um") {
            Some(Self::Um)
        } else {
            None
        }
    }
}

/// Specctra `(resolution <unit> <value>)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SesResolution {
    pub unit: SesUnit,
    pub value: f64,
}

impl Default for SesResolution {
    fn default() -> Self {
        Self {
            unit: SesUnit::Mil,
            value: 10.0,
        }
    }
}

impl SesResolution {
    /// Convert a Specctra distance to exact KiCad integer nanometres (`specctra_import.cpp:91-110`).
    pub fn scale_nm(self, distance: f64) -> Result<i64, String> {
        if !distance.is_finite() || !self.value.is_finite() || self.value <= 0.0 {
            return Err("Invalid Specctra coordinate or resolution.".into());
        }
        let nm = (self.unit.nm_per_unit() * distance / self.value).round();
        if !nm.is_finite()
            || nm < -(MAX_KICAD_COORD_NM as f64)
            || nm > (MAX_KICAD_COORD_NM as f64)
        {
            return Err("Specctra coordinate exceeds KiCad range.".into());
        }
        Ok(nm as i64)
    }

    /// Translate a Specctra `(x, y)` point to KiCad `(x_nm, -y_nm)` (`specctra_import.cpp:120-126`).
    pub fn map_pt_nm(self, x: f64, y: f64) -> Result<(i64, i64), String> {
        Ok((self.scale_nm(x)?, -self.scale_nm(y)?))
    }
}

/// A parsed Specctra S-expression node (preserving unquoted vs quoted atoms).
#[derive(Clone, Debug, PartialEq)]
enum SesNode {
    Atom(String),
    List(Vec<SesNode>),
}

impl SesNode {
    fn as_atom(&self) -> Option<&str> {
        match self {
            Self::Atom(s) => Some(s.as_str()),
            Self::List(_) => None,
        }
    }

    fn as_list(&self) -> Option<&[SesNode]> {
        match self {
            Self::List(items) => Some(items.as_slice()),
            Self::Atom(_) => None,
        }
    }

    fn tag(&self) -> Option<&str> {
        self.as_list()?.first()?.as_atom()
    }

    fn is_tag(&self, name: &str) -> bool {
        self.tag().is_some_and(|t| t.eq_ignore_ascii_case(name))
    }
}

/// Parse a Specctra `.ses` file into a top-level `(session ...)` AST, handling `#` line comments
/// and optional `(parser (string_quote <ch>))`.
fn parse_ses_ast(text: &str) -> Result<SesNode, String> {
    let mut string_quote: char = '"';
    let mut stack: Vec<Vec<SesNode>> = Vec::new();
    let mut root: Option<SesNode> = None;

    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let n = chars.len();

    while i < n {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch == '#' {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '(' {
            if stack.len() >= 128 {
                return Err("Specctra session nesting exceeds depth limit.".into());
            }
            stack.push(Vec::new());
            i += 1;
            continue;
        }
        if ch == ')' {
            let Some(list_items) = stack.pop() else {
                return Err("Unexpected ')' in Specctra session file.".into());
            };
            let node = SesNode::List(list_items);
            if let Some(parent) = stack.last_mut() {
                parent.push(node);
            } else {
                if root.is_some() {
                    return Err("Unexpected trailing data after Specctra session.".into());
                }
                root = Some(node);
            }
            i += 1;
            continue;
        }
        if ch == string_quote {
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < n {
                let c = chars[i];
                if c == string_quote {
                    i += 1;
                    // Doubled quote inside string represents a literal quote.
                    if i < n && chars[i] == string_quote {
                        s.push(string_quote);
                        i += 1;
                        continue;
                    }
                    closed = true;
                    break;
                }
                if c == '\\' && i + 1 < n && (chars[i + 1] == string_quote || chars[i + 1] == '\\')
                {
                    s.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                s.push(c);
                i += 1;
            }
            if !closed {
                return Err("Unterminated quoted string in Specctra session file.".into());
            }
            let node = SesNode::Atom(s);
            if let Some(parent) = stack.last_mut() {
                parent.push(node);
            } else {
                return Err("Unexpected string outside Specctra session list.".into());
            }
            continue;
        }

        // Unquoted atom.
        let start = i;
        while i < n && !chars[i].is_whitespace() && chars[i] != '(' && chars[i] != ')' {
            i += 1;
        }
        let token: String = chars[start..i].iter().collect();
        let is_string_quote_kw = token.eq_ignore_ascii_case("string_quote");
        let node = SesNode::Atom(token);
        if let Some(parent) = stack.last_mut() {
            let is_first = parent.is_empty();
            parent.push(node);
            // `(string_quote ")` or `(string_quote ')`: read the next non-whitespace character
            // raw before the quoted-string branch can misinterpret a lone `"` as an open quote.
            if is_first && is_string_quote_kw {
                while i < n && chars[i].is_whitespace() {
                    i += 1;
                }
                if i < n && chars[i] != ')' && chars[i] != '(' {
                    let q = chars[i];
                    i += 1;
                    string_quote = q;
                    parent.push(SesNode::Atom(q.to_string()));
                }
            }
        } else {
            return Err("Unexpected token outside Specctra session list.".into());
        }
    }

    if !stack.is_empty() {
        return Err("Unclosed '(' in Specctra session file.".into());
    }
    root.ok_or_else(|| "Session file is missing the \"session\" section".into())
}

#[derive(Clone, Debug, PartialEq)]
pub struct SesPlace {
    pub reference: String,
    pub x: f64,
    pub y: f64,
    pub back: bool,
    pub rotation_deg: f64,
    pub resolution: SesResolution,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SesPadstackShape {
    Circle { layer_id: String, diameter: f64 },
    Unsupported(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SesPadstack {
    pub id: String,
    pub shapes: Vec<SesPadstackShape>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SesWireShape {
    Path {
        layer_id: String,
        width: f64,
        points: Vec<(f64, f64)>,
    },
    Qarc {
        layer_id: String,
        width: f64,
        start: (f64, f64),
        end: (f64, f64),
        center: (f64, f64),
    },
    Polygon,
    Unsupported(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SesWire {
    pub shape: SesWireShape,
    pub locked: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SesVia {
    pub padstack_id: String,
    pub points: Vec<(f64, f64)>,
    pub locked: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SesNetOut {
    pub net_id: String,
    pub wires: Vec<SesWire>,
    pub vias: Vec<SesVia>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SesSession {
    pub places: Vec<SesPlace>,
    pub route_resolution: SesResolution,
    pub padstacks: HashMap<String, SesPadstack>,
    pub net_outs: Vec<SesNetOut>,
}

fn parse_resolution(items: &[SesNode]) -> Result<SesResolution, String> {
    if items.len() < 3 {
        return Err("Invalid Specctra resolution entry.".into());
    }
    let unit_str = items[1]
        .as_atom()
        .ok_or("Missing Specctra resolution unit.")?;
    let unit = SesUnit::parse(unit_str)
        .ok_or_else(|| format!("Unknown Specctra resolution unit '{unit_str}'."))?;
    let val_str = items[2]
        .as_atom()
        .ok_or("Missing Specctra resolution divisor.")?;
    let value: f64 = val_str
        .parse()
        .map_err(|_| format!("Invalid Specctra resolution divisor '{val_str}'."))?;
    if !value.is_finite() || value <= 0.0 {
        return Err(format!("Specctra resolution divisor must be > 0, got '{val_str}'."));
    }
    Ok(SesResolution { unit, value })
}

fn parse_f64_atom(node: &SesNode, label: &str) -> Result<f64, String> {
    let s = node
        .as_atom()
        .ok_or_else(|| format!("Expected numeric {label} in Specctra session."))?;
    let v: f64 = s
        .parse()
        .map_err(|_| format!("Invalid {label} '{s}' in Specctra session."))?;
    if !v.is_finite() {
        return Err(format!("Non-finite {label} '{s}' in Specctra session."));
    }
    Ok(v)
}

fn parse_placement(items: &[SesNode], inherited_res: SesResolution) -> Result<Vec<SesPlace>, String> {
    let mut res = inherited_res;
    let mut places = Vec::new();
    for child in items.iter().skip(1) {
        let Some(sub) = child.as_list() else { continue };
        if child.is_tag("resolution") {
            res = parse_resolution(sub)?;
        } else if child.is_tag("component") {
            let mut comp_res = res;
            for c_child in sub.iter().skip(2) {
                let Some(c_sub) = c_child.as_list() else {
                    continue;
                };
                if c_child.is_tag("resolution") {
                    comp_res = parse_resolution(c_sub)?;
                } else if c_child.is_tag("place") && c_sub.len() >= 6 {
                    let Some(reference) = c_sub[1].as_atom() else {
                        continue;
                    };
                    let x = parse_f64_atom(&c_sub[2], "place X")?;
                    let y = parse_f64_atom(&c_sub[3], "place Y")?;
                    let side = c_sub[4].as_atom().unwrap_or("");
                    let back = if side.eq_ignore_ascii_case("front") {
                        false
                    } else if side.eq_ignore_ascii_case("back") {
                        true
                    } else {
                        return Err(format!("Illegal placement side '{side}' for '{reference}'."));
                    };
                    let rotation_deg = parse_f64_atom(&c_sub[5], "place rotation")?;
                    places.push(SesPlace {
                        reference: reference.to_owned(),
                        x,
                        y,
                        back,
                        rotation_deg,
                        resolution: comp_res,
                    });
                }
            }
        }
    }
    Ok(places)
}

fn parse_library_out(items: &[SesNode]) -> Result<HashMap<String, SesPadstack>, String> {
    let mut padstacks = HashMap::new();
    for child in items.iter().skip(1) {
        if !child.is_tag("padstack") {
            continue;
        }
        let Some(sub) = child.as_list() else { continue };
        if sub.len() < 2 {
            continue;
        }
        let Some(id) = sub[1].as_atom() else { continue };
        let mut shapes = Vec::new();
        for p_child in sub.iter().skip(2) {
            if !p_child.is_tag("shape") {
                continue;
            }
            let Some(s_sub) = p_child.as_list() else {
                continue;
            };
            let Some(geom) = s_sub.get(1) else { continue };
            let Some(g_sub) = geom.as_list() else { continue };
            let Some(g_tag) = geom.tag() else { continue };
            if g_tag.eq_ignore_ascii_case("circle") && g_sub.len() >= 3 {
                let Some(layer_id) = g_sub[1].as_atom() else {
                    continue;
                };
                let diameter = parse_f64_atom(&g_sub[2], "via diameter")?;
                shapes.push(SesPadstackShape::Circle {
                    layer_id: layer_id.to_owned(),
                    diameter,
                });
            } else {
                shapes.push(SesPadstackShape::Unsupported(g_tag.to_owned()));
            }
        }
        padstacks.insert(
            id.to_owned(),
            SesPadstack {
                id: id.to_owned(),
                shapes,
            },
        );
    }
    Ok(padstacks)
}

fn has_type_fix(items: &[SesNode]) -> bool {
    items.iter().any(|n| {
        n.is_tag("type")
            && n.as_list()
                .and_then(|l| l.get(1))
                .and_then(SesNode::as_atom)
                .is_some_and(|v| v.eq_ignore_ascii_case("fix"))
    })
}

fn parse_wire(items: &[SesNode]) -> Result<SesWire, String> {
    let locked = has_type_fix(items);
    for child in items.iter().skip(1) {
        let Some(sub) = child.as_list() else { continue };
        let Some(tag) = child.tag() else { continue };
        if tag.eq_ignore_ascii_case("type")
            || tag.eq_ignore_ascii_case("net")
            || tag.eq_ignore_ascii_case("clearance_class")
        {
            continue;
        }
        if tag.eq_ignore_ascii_case("path") {
            if sub.len() < 7 || (sub.len() - 3) % 2 != 0 {
                return Ok(SesWire {
                    shape: SesWireShape::Unsupported("malformed_path".into()),
                    locked,
                });
            }
            let Some(layer_id) = sub[1].as_atom() else {
                return Ok(SesWire {
                    shape: SesWireShape::Unsupported("malformed_path".into()),
                    locked,
                });
            };
            let width = parse_f64_atom(&sub[2], "path width")?;
            let mut points = Vec::with_capacity((sub.len() - 3) / 2);
            let mut idx = 3;
            while idx + 1 < sub.len() {
                let x = parse_f64_atom(&sub[idx], "path X")?;
                let y = parse_f64_atom(&sub[idx + 1], "path Y")?;
                points.push((x, y));
                idx += 2;
            }
            return Ok(SesWire {
                shape: SesWireShape::Path {
                    layer_id: layer_id.to_owned(),
                    width,
                    points,
                },
                locked,
            });
        }
        if tag.eq_ignore_ascii_case("qarc") {
            if sub.len() < 9 {
                return Ok(SesWire {
                    shape: SesWireShape::Unsupported("malformed_qarc".into()),
                    locked,
                });
            }
            let Some(layer_id) = sub[1].as_atom() else {
                return Ok(SesWire {
                    shape: SesWireShape::Unsupported("malformed_qarc".into()),
                    locked,
                });
            };
            let width = parse_f64_atom(&sub[2], "qarc width")?;
            let start = (
                parse_f64_atom(&sub[3], "qarc start X")?,
                parse_f64_atom(&sub[4], "qarc start Y")?,
            );
            let end = (
                parse_f64_atom(&sub[5], "qarc end X")?,
                parse_f64_atom(&sub[6], "qarc end Y")?,
            );
            let center = (
                parse_f64_atom(&sub[7], "qarc center X")?,
                parse_f64_atom(&sub[8], "qarc center Y")?,
            );
            return Ok(SesWire {
                shape: SesWireShape::Qarc {
                    layer_id: layer_id.to_owned(),
                    width,
                    start,
                    end,
                    center,
                },
                locked,
            });
        }
        if tag.eq_ignore_ascii_case("polygon") || tag.eq_ignore_ascii_case("poly") {
            return Ok(SesWire {
                shape: SesWireShape::Polygon,
                locked,
            });
        }
        return Ok(SesWire {
            shape: SesWireShape::Unsupported(tag.to_owned()),
            locked,
        });
    }
    Ok(SesWire {
        shape: SesWireShape::Unsupported("empty_wire".into()),
        locked,
    })
}

fn parse_via(items: &[SesNode]) -> Result<SesVia, String> {
    if items.len() < 4 {
        return Err("Malformed Specctra via entry.".into());
    }
    let padstack_id = items[1]
        .as_atom()
        .ok_or("Missing via padstack id.")?
        .to_owned();
    let locked = has_type_fix(items);
    let mut coords = Vec::new();
    for node in items.iter().skip(2) {
        if let Some(s) = node.as_atom() {
            if let Ok(v) = s.parse::<f64>() {
                if v.is_finite() {
                    coords.push(v);
                }
            }
        }
    }
    let mut points = Vec::with_capacity(coords.len() / 2);
    let mut idx = 0;
    while idx + 1 < coords.len() {
        points.push((coords[idx], coords[idx + 1]));
        idx += 2;
    }
    Ok(SesVia {
        padstack_id,
        points,
        locked,
    })
}

fn parse_network_out(items: &[SesNode]) -> Result<Vec<SesNetOut>, String> {
    let mut nets = Vec::new();
    for child in items.iter().skip(1) {
        if !child.is_tag("net") {
            continue;
        }
        let Some(sub) = child.as_list() else { continue };
        let net_id = sub
            .get(1)
            .and_then(SesNode::as_atom)
            .unwrap_or("")
            .to_owned();
        let mut wires = Vec::new();
        let mut vias = Vec::new();
        for n_child in sub.iter().skip(2) {
            let Some(n_sub) = n_child.as_list() else {
                continue;
            };
            if n_child.is_tag("wire") {
                wires.push(parse_wire(n_sub)?);
            } else if n_child.is_tag("via") {
                vias.push(parse_via(n_sub)?);
            }
        }
        nets.push(SesNetOut {
            net_id,
            wires,
            vias,
        });
    }
    Ok(nets)
}

/// Parse a complete Specctra `.ses` file matching `SPECCTRA_DB::LoadSESSION` + `FromSESSION` checks.
pub fn parse_session(text: &str) -> Result<SesSession, String> {
    let root = parse_ses_ast(text)?;
    if !root.is_tag("session") {
        return Err("Session file is missing the \"session\" section".into());
    }
    let items = root.as_list().unwrap();

    let mut session_res = SesResolution::default();
    let mut places = Vec::new();
    let mut routes_node: Option<&[SesNode]> = None;

    for child in items.iter().skip(1) {
        let Some(sub) = child.as_list() else { continue };
        if child.is_tag("resolution") {
            session_res = parse_resolution(sub)?;
        } else if child.is_tag("placement") {
            places = parse_placement(sub, session_res)?;
        } else if child.is_tag("routes") {
            routes_node = Some(sub);
        }
    }

    let Some(routes) = routes_node else {
        return Err("Session file is missing the \"routes\" section".into());
    };

    let mut route_resolution = session_res;
    let mut padstacks: Option<HashMap<String, SesPadstack>> = None;
    let mut net_outs = Vec::new();

    for child in routes.iter().skip(1) {
        let Some(sub) = child.as_list() else { continue };
        if child.is_tag("resolution") {
            route_resolution = parse_resolution(sub)?;
        } else if child.is_tag("library_out") {
            padstacks = Some(parse_library_out(sub)?);
        } else if child.is_tag("network_out") {
            net_outs.extend(parse_network_out(sub)?);
        }
    }

    let Some(padstacks) = padstacks else {
        return Err("Session file is missing the \"library_out\" section".into());
    };

    Ok(SesSession {
        places,
        route_resolution,
        padstacks,
        net_outs,
    })
}

/// Format an exact integer nanometre coordinate as a KiCad mm decimal string.
fn format_nm_as_mm(nm: i64) -> String {
    let neg = nm < 0;
    let abs = nm.unsigned_abs();
    let whole = abs / 1_000_000;
    let frac = abs % 1_000_000;
    let sign = if neg && abs > 0 { "-" } else { "" };
    if frac == 0 {
        format!("{sign}{whole}")
    } else {
        let frac_str = format!("{frac:06}");
        let trimmed = frac_str.trim_end_matches('0');
        format!("{sign}{whole}.{trimmed}")
    }
}

fn nm_atom(nm: i64) -> Sexpr {
    atom(&format_nm_as_mm(nm))
}

fn uuid_node() -> Sexpr {
    list("uuid", [uuid()])
}

/// Exact port of KiCad `CalcArcMid` (`libs/kimath/src/trigo.cpp:207-224`) for `qarc`.
fn calc_arc_mid_nm(start: (i64, i64), end: (i64, i64), center: (i64, i64)) -> (i64, i64) {
    let sv = (start.0 - center.0, start.1 - center.1);
    let ev = (end.0 - center.0, end.1 - center.1);
    let start_deg = (sv.1 as f64).atan2(sv.0 as f64).to_degrees();
    let end_deg = (ev.1 as f64).atan2(ev.0 as f64).to_degrees();
    let mut delta = (start_deg - end_deg) % 360.0;
    if delta > 180.0 {
        delta -= 360.0;
    } else if delta <= -180.0 {
        delta += 360.0;
    }
    let rot_rad = (delta / 2.0).to_radians();
    let (sinus, cosinus) = rot_rad.sin_cos();
    let ox = sv.0 as f64;
    let oy = sv.1 as f64;
    let rx = (oy * sinus + ox * cosinus).round() as i64;
    let ry = (oy * cosinus - ox * sinus).round() as i64;
    (rx + center.0, ry + center.1)
}

/// Parse the via drill diameter encoded in a KiCad Specctra padstack name
/// (`:<drill_um>_`, `specctra_import.cpp:193-214`).
fn parse_padstack_drill_nm(padstack_id: &str) -> Option<i64> {
    let colon = padstack_id.find(':')?;
    let rest = &padstack_id[colon + 1..];
    let under = rest.rfind('_')?;
    let diam_txt = rest[..under].trim();
    let drill_um: f64 = diam_txt.parse().ok()?;
    if !drill_um.is_finite() || drill_um <= 0.0 {
        return None;
    }
    let nm = (drill_um * 1000.0) as i64;
    (nm > 0 && nm <= MAX_KICAD_COORD_NM).then_some(nm)
}

/// Physical top-to-bottom copper layer map matching `SPECCTRA_DB::buildLayerMaps`.
#[derive(Clone, Debug)]
struct CopperLayerMap {
    /// `(canonical_name, display_name)` ordered `F.Cu`, `In1.Cu`..`InN.Cu`, `B.Cu`.
    layers: Vec<(String, String)>,
}

impl CopperLayerMap {
    fn from_board_sexpr(board: &Sexpr) -> Self {
        let mut entries: Vec<(u32, String, String)> = Vec::new();
        if let Some(layers_sec) = board.get("layers") {
            for entry in layers_sec.items().iter().skip(1) {
                let canon_raw = entry.arg(0);
                let canon = canon_raw.trim();
                if !canon.ends_with(".Cu") {
                    continue;
                }
                let sort_key = if canon == "F.Cu" {
                    0
                } else if canon == "B.Cu" {
                    u32::MAX
                } else if let Some(mid) = canon.strip_prefix("In").and_then(|s| s.strip_suffix(".Cu")) {
                    mid.parse::<u32>().unwrap_or(1000)
                } else {
                    1000
                };
                let alias_raw = entry.arg(2);
                let alias = alias_raw.trim();
                let display = if alias.is_empty() {
                    canon.to_owned()
                } else {
                    alias.to_owned()
                };
                entries.push((sort_key, canon.to_owned(), display));
            }
        }
        if entries.is_empty() {
            entries.push((0, "F.Cu".into(), "F.Cu".into()));
            entries.push((u32::MAX, "B.Cu".into(), "B.Cu".into()));
        } else {
            entries.sort_by_key(|(k, _, _)| *k);
        }
        Self {
            layers: entries.into_iter().map(|(_, c, d)| (c, d)).collect(),
        }
    }

    fn count(&self) -> usize {
        self.layers.len()
    }

    fn find(&self, name: &str) -> Option<usize> {
        // Match board display/alias name first (`GetLayerName`), then canonical name.
        if let Some(idx) = self.layers.iter().position(|(_, d)| d == name) {
            return Some(idx);
        }
        self.layers.iter().position(|(c, _)| c == name)
    }

    fn canonical(&self, idx: usize) -> &str {
        self.layers[idx].0.as_str()
    }
}

fn is_item_locked(node: &Sexpr) -> bool {
    if let Some(lock) = node.get("locked") {
        let v = lock.arg(0);
        return v.is_empty() || v == "yes" || v == "true";
    }
    node.items()
        .iter()
        .skip(1)
        .any(|c| matches!(c, Sexpr::Atom(a) if a == "locked"))
}

fn item_uuid(node: &Sexpr) -> Option<String> {
    let u = node
        .get("uuid")
        .or_else(|| node.get("tstamp"))
        .map(|n| n.arg(0))
        .unwrap_or_default();
    (!u.is_empty()).then_some(u)
}

fn footprint_reference(fp: &Sexpr) -> Option<String> {
    for prop in fp.all("property") {
        if prop.arg(0) == "Reference" {
            return Some(prop.arg(1));
        }
    }
    for txt in fp.all("fp_text") {
        if txt.arg(0) == "reference" {
            return Some(txt.arg(1));
        }
    }
    None
}

/// Planned footprint reposition/orientation/flip from a Specctra `(placement ...)` entry.
#[derive(Clone, Debug, PartialEq)]
pub struct FootprintPlacement {
    pub uuid: String,
    pub reference: String,
    pub current_pos_nm: (i64, i64),
    pub current_rot_deg: f64,
    pub pos_nm: (i64, i64),
    pub back: bool,
    pub rotation_deg: f64,
    pub flip_needed: bool,
}

/// Whether a board uses legacy numbered `(net <code> "<name>")` tables or KiCad 10 inline
/// named `(net "<name>")` entries.
#[derive(Clone, Debug)]
enum BoardNetMode {
    LegacyNumbered(HashMap<String, u32>),
    KiCad10Named(HashSet<String>),
}

impl BoardNetMode {
    fn from_board_sexpr(board: &Sexpr) -> Self {
        let mut numbered = HashMap::new();
        for net in board.all("net") {
            if net.items().len() >= 3 {
                if let Ok(code) = net.arg(0).parse::<u32>() {
                    numbered.insert(net.arg(1), code);
                }
            }
        }
        if !numbered.is_empty() {
            return Self::LegacyNumbered(numbered);
        }

        let mut named = HashSet::new();
        fn record_net_node(named: &mut HashSet<String>, n: &Sexpr) {
            let name = if n.items().len() >= 3 {
                n.arg(1)
            } else {
                n.arg(0)
            };
            if !name.is_empty() {
                named.insert(name);
            }
        }
        for item in board.items().iter().skip(1) {
            match item.key() {
                "segment" | "arc" | "via" => {
                    if let Some(n) = item.get("net") {
                        record_net_node(&mut named, n);
                    }
                }
                "zone" => {
                    if let Some(n) = item.get("net_name") {
                        let name = n.arg(0);
                        if !name.is_empty() {
                            named.insert(name);
                        }
                    } else if let Some(n) = item.get("net") {
                        record_net_node(&mut named, n);
                    }
                }
                "footprint" => {
                    for pad in item.all("pad") {
                        if let Some(n) = pad.get("net") {
                            record_net_node(&mut named, n);
                        }
                    }
                }
                _ => {}
            }
        }
        Self::KiCad10Named(named)
    }

    fn net_sexpr(&self, net_id: &str) -> Sexpr {
        match self {
            Self::LegacyNumbered(map) => {
                let code = if net_id.is_empty() {
                    0
                } else {
                    map.get(net_id).copied().unwrap_or(0)
                };
                list("net", [atom(&code.to_string())])
            }
            Self::KiCad10Named(known) => {
                if !net_id.is_empty() && known.contains(net_id) {
                    list("net", [quote(net_id)])
                } else {
                    list("net", [quote("")])
                }
            }
        }
    }
    fn is_known(&self, net_id: &str) -> bool {
        if net_id.is_empty() {
            return true;
        }
        match self {
            Self::LegacyNumbered(map) => map.contains_key(net_id),
            Self::KiCad10Named(known) => known.contains(net_id),
        }
    }

    fn legacy_table(&self) -> Vec<(u32, String)> {
        match self {
            Self::LegacyNumbered(map) => {
                let mut rows: Vec<(u32, String)> =
                    map.iter().map(|(name, &code)| (code, name.clone())).collect();
                rows.sort_by_key(|(code, _)| *code);
                rows
            }
            Self::KiCad10Named(_) => Vec::new(),
        }
    }
}

/// Complete merge plan produced from a board and a Specctra `.ses` file.
#[derive(Clone, Debug)]
pub struct SpecctraSessionPlan {
    pub removed_uuids: Vec<String>,
    pub removed_unlocked_count: usize,
    pub removed_without_uuid: usize,
    pub footprint_moves: Vec<FootprintPlacement>,
    pub added_segments: Vec<Sexpr>,
    pub added_arcs: Vec<Sexpr>,
    pub added_vias: Vec<Sexpr>,
    pub skipped_count: usize,
    pub unknown_net_count: usize,
    pub legacy_net_table: Vec<(u32, String)>,
}

impl SpecctraSessionPlan {
    pub fn total_added(&self) -> usize {
        self.added_segments.len() + self.added_arcs.len() + self.added_vias.len()
    }

    /// True when the session has skipped items, unknown nets, or would wipe existing unlocked
    /// routing while adding zero routes/vias (e.g. wrong-board `.ses` or placement-only on a
    /// routed board), so the UI should confirm with the user before mutating the board.
    pub fn needs_confirmation(&self) -> bool {
        self.skipped_count > 0
            || self.unknown_net_count > 0
            || (self.removed_unlocked_count > 0 && self.total_added() == 0)
    }

    pub fn confirmation_prompt(&self) -> String {
        format!(
            "Specctra mismatch: removes {}, adds {}, {} skipped, {} unknown net{} — Enter to import, Esc to cancel",
            self.removed_unlocked_count,
            self.total_added(),
            self.skipped_count,
            self.unknown_net_count,
            if self.unknown_net_count == 1 { "" } else { "s" },
        )
    }

    pub fn summary(&self) -> String {
        let mut s = format!(
            "Imported Specctra session: {} segment{}, {} arc{}, {} via{}, {} footprint{} moved, {} unlocked item{} replaced",
            self.added_segments.len(),
            if self.added_segments.len() == 1 { "" } else { "s" },
            self.added_arcs.len(),
            if self.added_arcs.len() == 1 { "" } else { "s" },
            self.added_vias.len(),
            if self.added_vias.len() == 1 { "" } else { "s" },
            self.footprint_moves.len(),
            if self.footprint_moves.len() == 1 { "" } else { "s" },
            self.removed_unlocked_count,
            if self.removed_unlocked_count == 1 { "" } else { "s" },
        );
        let mut notes = Vec::new();
        if self.skipped_count > 0 {
            notes.push(format!("{} skipped", self.skipped_count));
        }
        if self.unknown_net_count > 0 {
            notes.push(format!("{} unknown net{}", self.unknown_net_count, if self.unknown_net_count == 1 { "" } else { "s" }));
        }
        if !notes.is_empty() {
            s.push_str(&format!(" ({})", notes.join(", ")));
        }
        s
    }
}

/// Project netclass via-drill resolver matching KiCad `net_settings` (`engine/look.rs:505-525`):
/// supports string and array `netclass_assignments`, wildcard/regex `netclass_patterns`, and
/// class `priority` ordering (lowest priority number wins; `Default` is last).
#[derive(Clone, Debug, Default)]
pub struct ProjectViaDrills {
    /// `(class_name, via_drill_nm)` sorted by `(name == "Default", priority, name)`.
    classes: Vec<(String, Option<i64>)>,
    assigned: HashMap<String, Vec<String>>,
    patterns: Vec<(String, regex::Regex)>,
}

fn compile_netclass_pattern(text: &str) -> Option<regex::Regex> {
    let plain = regex::escape(text).replace(r"\*", ".*").replace(r"\?", ".");
    let whole = |p: &str| regex::Regex::new(&format!("^(?s:{p})$")).ok();
    match regex::Regex::new(text) {
        Ok(_) => whole(&format!("{plain}|{text}")),
        Err(_) => whole(&plain),
    }
}

impl ProjectViaDrills {
    /// Construct directly from an explicit `net -> via_drill_nm` map (useful in tests).
    #[cfg(test)]
    pub fn from_net_map(map: HashMap<String, i64>) -> Self {
        let mut classes = Vec::new();
        let mut assigned = HashMap::new();
        for (net, drill) in map {
            let cls = format!("__net_{net}");
            classes.push((cls.clone(), Some(drill)));
            assigned.insert(net, vec![cls]);
        }
        Self {
            classes,
            assigned,
            patterns: Vec::new(),
        }
    }

    /// Parse Default netclass via drill and full `ProjectViaDrills` from `.kicad_pro` JSON bytes.
    pub fn from_project_bytes(bytes: &[u8]) -> (i64, Self) {
        let mut default_drill_nm = 300_000_i64;
        let Ok(root) = crate::engine::jsonc::parse(bytes) else {
            return (default_drill_nm, Self::default());
        };
        let mut raw_classes: Vec<((bool, i64, String), Option<i64>)> = Vec::new();
        if let Some(classes) = root
            .pointer("/net_settings/classes")
            .and_then(serde_json::Value::as_array)
        {
            for cls in classes {
                let Some(name) = cls.get("name").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                let drill_nm = cls
                    .get("via_drill")
                    .and_then(serde_json::Value::as_f64)
                    .filter(|mm| mm.is_finite() && *mm > 0.0)
                    .map(|mm| (mm * 1e6).round() as i64)
                    .filter(|&nm| nm > 0 && nm <= MAX_KICAD_COORD_NM);
                if name == "Default" {
                    if let Some(nm) = drill_nm {
                        default_drill_nm = nm;
                    }
                }
                let prio = cls
                    .get("priority")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(i64::MAX);
                raw_classes.push(((name == "Default", prio, name.to_owned()), drill_nm));
            }
        }
        raw_classes.sort_by(|a, b| a.0.cmp(&b.0));
        let classes = raw_classes
            .into_iter()
            .map(|((_, _, name), drill)| (name, drill))
            .collect();

        let mut assigned: HashMap<String, Vec<String>> = HashMap::new();
        if let Some(assigns) = root
            .pointer("/net_settings/netclass_assignments")
            .and_then(serde_json::Value::as_object)
        {
            for (net, val) in assigns {
                let names: Vec<String> = if let Some(arr) = val.as_array() {
                    arr.iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect()
                } else if let Some(s) = val.as_str() {
                    vec![s.to_owned()]
                } else {
                    Vec::new()
                };
                if !names.is_empty() {
                    assigned.insert(net.clone(), names);
                }
            }
        }

        let mut patterns = Vec::new();
        if let Some(pats) = root
            .pointer("/net_settings/netclass_patterns")
            .and_then(serde_json::Value::as_array)
        {
            for p in pats {
                let Some(cls) = p.get("netclass").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                let Some(pat) = p.get("pattern").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                if let Some(re) = compile_netclass_pattern(pat) {
                    patterns.push((cls.to_owned(), re));
                }
            }
        }

        (
            default_drill_nm,
            Self {
                classes,
                assigned,
                patterns,
            },
        )
    }

    /// Resolve the effective netclass `via_drill` in nm for `net` (highest-priority matching class
    /// with a defined `via_drill`, falling back to `Default` if present).
    pub fn via_drill_for(&self, net: &str) -> Option<i64> {
        let mut matched: Vec<&str> = Vec::new();
        if let Some(list) = self.assigned.get(net) {
            matched.extend(list.iter().map(String::as_str));
        }
        for (cls, re) in &self.patterns {
            if re.is_match(net) {
                matched.push(cls.as_str());
            }
        }
        for (name, drill) in &self.classes {
            if name == "Default" || matched.iter().any(|&m| m == name.as_str()) {
                if let Some(nm) = *drill {
                    if nm > 0 {
                        return Some(nm);
                    }
                }
            }
        }
        None
    }
}

/// Read Default netclass via drill and full `ProjectViaDrills` from sibling `.kicad_pro`.
pub fn load_project_via_drills(board_path: &std::path::Path) -> (i64, ProjectViaDrills) {
    let pro = board_path.with_extension("kicad_pro");
    let Ok(bytes) = std::fs::read(&pro) else {
        return (300_000, ProjectViaDrills::default());
    };
    ProjectViaDrills::from_project_bytes(&bytes)
}

/// Read a footprint's current `(pos_nm, rot_deg)` from KiCad 10.99 `(transform ...)` or KiCad 10
/// `(at ...)`. Returns an error if neither is present (never silently defaults to `(0, 0)`).
fn footprint_pose(fp: &Sexpr, reference: &str) -> Result<((i64, i64), f64), String> {
    if let Some(tf) = fp.get("transform") {
        let tr = tf.get("translate").ok_or_else(|| {
            format!("Footprint '{reference}' has (transform ...) without (translate ...).")
        })?;
        let x: f64 = tr.arg(0).parse().map_err(|_| {
            format!("Footprint '{reference}' has invalid (transform (translate ...)) X.")
        })?;
        let y: f64 = tr.arg(1).parse().map_err(|_| {
            format!("Footprint '{reference}' has invalid (transform (translate ...)) Y.")
        })?;
        let r: f64 = tf
            .get("rotate")
            .and_then(|n| n.arg(0).parse::<f64>().ok())
            .unwrap_or(0.0);
        if !x.is_finite() || !y.is_finite() || !r.is_finite() {
            return Err(format!("Footprint '{reference}' has non-finite transform."));
        }
        return Ok((((x * 1e6).round() as i64, (y * 1e6).round() as i64), r));
    }
    if let Some(at) = fp.get("at") {
        let x: f64 = at
            .arg(0)
            .parse()
            .map_err(|_| format!("Footprint '{reference}' has invalid (at ...) X."))?;
        let y: f64 = at
            .arg(1)
            .parse()
            .map_err(|_| format!("Footprint '{reference}' has invalid (at ...) Y."))?;
        let r: f64 = at.arg(2).parse::<f64>().unwrap_or(0.0);
        if !x.is_finite() || !y.is_finite() || !r.is_finite() {
            return Err(format!("Footprint '{reference}' has non-finite (at ...)."));
        }
        return Ok((((x * 1e6).round() as i64, (y * 1e6).round() as i64), r));
    }
    Err(format!(
        "Footprint '{reference}' has neither (at ...) nor (transform ...)."
    ))
}

/// Plan a Specctra `.ses` session import against a parsed KiCad board `Sexpr`.
///
/// `default_via_drill_nm` is the project's Default netclass via drill (used to detect KiCad's
/// sentinel "equals Default -> undefined" rule from `specctra_import.cpp:211-212`).
/// `net_via_drills` resolves each net's effective netclass `via_drill` (direct string/array
/// assignments, `netclass_patterns`, and class priority) so undefined drills resolve accurately.
pub fn plan_specctra_session_import(
    board: &Sexpr,
    ses_text: &str,
    default_via_drill_nm: i64,
    net_via_drills: &ProjectViaDrills,
) -> Result<SpecctraSessionPlan, String> {
    let session = parse_session(ses_text)?;
    let copper = CopperLayerMap::from_board_sexpr(board);
    let fallback_drill_nm = if default_via_drill_nm > 0 {
        default_via_drill_nm
    } else {
        300_000 // 0.30 mm KiCad default via drill (`common/netclass.cpp:39`)
    };

    let net_mode = BoardNetMode::from_board_sexpr(board);

    // Collect unlocked tracks/vias to remove (locked ones and all zones stay untouched).
    let mut removed_uuids = Vec::new();
    let mut removed_unlocked_count = 0usize;
    let mut removed_without_uuid = 0usize;
    for item in board.items().iter().skip(1) {
        if matches!(item.key(), "segment" | "arc" | "via") && !is_item_locked(item) {
            removed_unlocked_count += 1;
            if let Some(u) = item_uuid(item) {
                removed_uuids.push(u);
            } else {
                removed_without_uuid += 1;
            }
        }
    }

    // Index board footprints by reference -> (uuid, is_back, pose_result).
    let mut fp_by_ref: HashMap<String, (String, bool, Result<((i64, i64), f64), String>)> =
        HashMap::new();
    for fp in board.all("footprint") {
        if let Some(reference) = footprint_reference(fp) {
            let is_back = fp.get("layer").map(|l| l.arg(0) == "B.Cu").unwrap_or(false);
            let u = item_uuid(fp).unwrap_or_default();
            let pose = footprint_pose(fp, &reference);
            fp_by_ref.entry(reference).or_insert((u, is_back, pose));
        }
    }

    let mut skipped_count = 0usize;
    let mut unknown_net_count = 0usize;
    let mut track_wire_count = 0usize;
    let mut footprint_moves = Vec::new();

    for place in &session.places {
        let Some((fp_uuid, cur_back, pose_res)) = fp_by_ref.get(&place.reference) else {
            skipped_count += 1;
            continue;
        };
        let (cur_pos_nm, cur_rot_deg) = pose_res.clone()?;
        let Ok(pos_nm) = place.resolution.map_pt_nm(place.x, place.y) else {
            skipped_count += 1;
            continue;
        };
        let rotation_deg = if place.back {
            place.rotation_deg + 180.0
        } else {
            place.rotation_deg
        };
        footprint_moves.push(FootprintPlacement {
            uuid: fp_uuid.clone(),
            reference: place.reference.clone(),
            current_pos_nm: cur_pos_nm,
            current_rot_deg: cur_rot_deg,
            pos_nm,
            back: place.back,
            rotation_deg,
            flip_needed: *cur_back != place.back,
        });
    }

    let mut added_segments = Vec::new();
    let mut added_arcs = Vec::new();
    let mut added_vias = Vec::new();
    let rres = session.route_resolution;

    for net_out in &session.net_outs {
        if !net_mode.is_known(&net_out.net_id) {
            unknown_net_count += 1;
        }
        let net_sexpr = net_mode.net_sexpr(&net_out.net_id);

        for wire in &net_out.wires {
            match &wire.shape {
                SesWireShape::Path {
                    layer_id,
                    width,
                    points,
                } => {
                    track_wire_count += 1;
                    let Some(layer_idx) = copper.find(layer_id) else {
                        skipped_count += 1;
                        continue;
                    };
                    let Ok(width_nm) = rres.scale_nm(*width) else {
                        skipped_count += 1;
                        continue;
                    };
                    if width_nm <= 0 || points.len() < 2 {
                        skipped_count += 1;
                        continue;
                    }
                    let mapped: Result<Vec<(i64, i64)>, _> = points
                        .iter()
                        .map(|&(x, y)| rres.map_pt_nm(x, y))
                        .collect();
                    let Ok(pts) = mapped else {
                        skipped_count += 1;
                        continue;
                    };
                    let layer_name = copper.canonical(layer_idx);
                    for pair in pts.windows(2) {
                        let mut seg = vec![
                            list("start", [nm_atom(pair[0].0), nm_atom(pair[0].1)]),
                            list("end", [nm_atom(pair[1].0), nm_atom(pair[1].1)]),
                            list("width", [nm_atom(width_nm)]),
                            list("layer", [quote(layer_name)]),
                            net_sexpr.clone(),
                        ];
                        if wire.locked {
                            seg.push(list("locked", [atom("yes")]));
                        }
                        seg.push(uuid_node());
                        added_segments.push(list("segment", seg));
                    }
                }
                SesWireShape::Qarc {
                    layer_id,
                    width,
                    start,
                    end,
                    center,
                } => {
                    track_wire_count += 1;
                    let Some(layer_idx) = copper.find(layer_id) else {
                        skipped_count += 1;
                        continue;
                    };
                    let (Ok(w_nm), Ok(s_nm), Ok(e_nm), Ok(c_nm)) = (
                        rres.scale_nm(*width),
                        rres.map_pt_nm(start.0, start.1),
                        rres.map_pt_nm(end.0, end.1),
                        rres.map_pt_nm(center.0, center.1),
                    ) else {
                        skipped_count += 1;
                        continue;
                    };
                    if w_nm <= 0 {
                        skipped_count += 1;
                        continue;
                    }
                    let mid_nm = calc_arc_mid_nm(s_nm, e_nm, c_nm);
                    let mut arc = vec![
                        list("start", [nm_atom(s_nm.0), nm_atom(s_nm.1)]),
                        list("mid", [nm_atom(mid_nm.0), nm_atom(mid_nm.1)]),
                        list("end", [nm_atom(e_nm.0), nm_atom(e_nm.1)]),
                        list("width", [nm_atom(w_nm)]),
                        list("layer", [quote(copper.canonical(layer_idx))]),
                        net_sexpr.clone(),
                    ];
                    if wire.locked {
                        arc.push(list("locked", [atom("yes")]));
                    }
                    arc.push(uuid_node());
                    added_arcs.push(list("arc", arc));
                }
                SesWireShape::Polygon => {
                    // Zone fills from FreeRouter/Specctra are intentionally ignored; board zones stay.
                }
                SesWireShape::Unsupported(_) => {
                    skipped_count += 1;
                }
            }
        }

        for via in &net_out.vias {
            let Some(padstack) = session.padstacks.get(&via.padstack_id) else {
                skipped_count += 1;
                continue;
            };
            let shape_count = padstack.shapes.len();
            if shape_count == 0 {
                skipped_count += 1;
                continue;
            }

            // `specctra_import.cpp:193-214`: drill encoded between first `:` and last `_` in µm.
            // If missing or equal to Default netclass via drill, treat as undefined and resolve
            // via the net's effective class `via_drill` (`pcb_track.cpp:1024-1035`).
            let net_class_drill_nm = net_via_drills
                .via_drill_for(&net_out.net_id)
                .unwrap_or(fallback_drill_nm);
            let drill_nm = match parse_padstack_drill_nm(&padstack.id) {
                Some(d) if d != default_via_drill_nm => d,
                _ => net_class_drill_nm,
            };
            let via_spec: Result<(Option<&'static str>, i64, &str, &str), ()> =
                if shape_count == 1 || shape_count == copper.count() {
                    match &padstack.shapes[0] {
                        SesPadstackShape::Circle { diameter, .. } => rres
                            .scale_nm(*diameter)
                            .ok()
                            .filter(|&d| d > 0)
                            .map(|d| (None, d, "F.Cu", "B.Cu"))
                            .ok_or(()),
                        SesPadstackShape::Unsupported(_) => Err(()),
                    }
                } else {
                    let mut min_idx = usize::MAX;
                    let mut max_idx = 0usize;
                    let mut diam_nm = None;
                    let mut ok = true;
                    for sh in &padstack.shapes {
                        match sh {
                            SesPadstackShape::Circle { layer_id, diameter } => {
                                let Some(idx) = copper.find(layer_id) else {
                                    ok = false;
                                    break;
                                };
                                min_idx = min_idx.min(idx);
                                max_idx = max_idx.max(idx);
                                if diam_nm.is_none() {
                                    diam_nm = rres.scale_nm(*diameter).ok().filter(|&d| d > 0);
                                }
                            }
                            SesPadstackShape::Unsupported(_) => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if !ok || min_idx == usize::MAX || diam_nm.is_none() {
                        Err(())
                    } else {
                        // Classify partial spans from the real [min_idx..=max_idx] span:
                        // touches an outer copper layer -> `blind` (not `micro`, since `.ses`
                        // carries no microvia flag and `micro` would silently shrink an undefined
                        // drill to `microvia_drill`); touches neither outer layer -> `buried`.
                        let kind = if min_idx == 0 || max_idx == copper.count().saturating_sub(1) {
                            Some("blind")
                        } else {
                            Some("buried")
                        };
                        Ok((
                            kind,
                            diam_nm.unwrap(),
                            copper.canonical(min_idx),
                            copper.canonical(max_idx),
                        ))
                    }
                };

            let Ok((via_kind, size_nm, top_layer, bot_layer)) = via_spec else {
                skipped_count += 1;
                continue;
            };

            for &(vx, vy) in &via.points {
                let Ok(pos_nm) = rres.map_pt_nm(vx, vy) else {
                    skipped_count += 1;
                    continue;
                };
                let mut v_items = Vec::new();
                if let Some(k) = via_kind {
                    v_items.push(atom(k));
                }
                v_items.push(list("at", [nm_atom(pos_nm.0), nm_atom(pos_nm.1)]));
                v_items.push(list("size", [nm_atom(size_nm)]));
                v_items.push(list("drill", [nm_atom(drill_nm)]));
                v_items.push(list("layers", [quote(top_layer), quote(bot_layer)]));
                v_items.push(net_sexpr.clone());
                if via.locked {
                    v_items.push(list("locked", [atom("yes")]));
                }
                v_items.push(uuid_node());
                added_vias.push(list("via", v_items));
            }
        }
    }

    // Refuse a session whose track wires completely failed to match this board's copper layers
    // (even if through vias still resolved) so an accidental wrong-board `.ses` never wipes routes.
    if track_wire_count > 0 && added_segments.is_empty() && added_arcs.is_empty() {
        return Err(
            "None of the session's tracks matched this board's copper layers; existing routing was not modified."
                .into(),
        );
    }

    Ok(SpecctraSessionPlan {
        removed_uuids,
        removed_unlocked_count,
        removed_without_uuid,
        footprint_moves,
        added_segments,
        added_arcs,
        added_vias,
        skipped_count,
        unknown_net_count,
        legacy_net_table: net_mode.legacy_table(),
    })
}

/// Build a `(kicad_pcb (version <ver>) ...)` clipboard snippet containing all added segments,
/// arcs, and vias from `plan` for `Edit::Paste`. For legacy numbered-net boards, includes the
/// top-level `(net <code> "<name>")` table so `clipboard::name_nets` -> `number_nets` preserves
/// every net across paste.
pub fn build_routes_clip(plan: &SpecctraSessionPlan, board_version: u32) -> String {
    let mut children = vec![list("version", [atom(&board_version.to_string())])];
    for (code, name) in &plan.legacy_net_table {
        children.push(list("net", [atom(&code.to_string()), quote(name)]));
    }
    children.extend(plan.added_segments.iter().cloned());
    children.extend(plan.added_arcs.iter().cloned());
    children.extend(plan.added_vias.iter().cloned());
    list("kicad_pcb", children).to_file()
}

/// Apply the track/via removals and additions from `plan` to a board `Sexpr` (removing all
/// unlocked tracks/vias even if they lack `uuid`/`tstamp`, while leaving locked items and zones
/// intact). Useful for standalone testing and offline verification.
pub fn apply_routes_to_board_sexpr(board: &Sexpr, plan: &SpecctraSessionPlan) -> Sexpr {
    let mut out = board.clone();
    out.items_mut().retain(|node| {
        !(matches!(node.key(), "segment" | "arc" | "via") && !is_item_locked(node))
    });
    for seg in &plan.added_segments {
        out.items_mut().push(seg.clone());
    }
    for arc in &plan.added_arcs {
        out.items_mut().push(arc.clone());
    }
    for via in &plan.added_vias {
        out.items_mut().push(via.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;

    #[test]
    fn parses_kicad_basic_test_ses_and_maps_coordinates_and_nets() {
        let board_src = r#"(kicad_pcb (version 20261031)
          (layers
            (0 "F.Cu" signal)
            (2 "B.Cu" signal)
          )
          (net 0 "")
          (net 1 "GND")
          (footprint "TestPoint:TestPoint_Pad_3.0x3.0mm"
            (layer "F.Cu")
            (uuid "fp-j1")
            (at 10 20)
            (property "Reference" "J1" (at 0 0))
          )
          (segment (start 1 1) (end 2 2) (width 0.2) (layer "F.Cu") (net 1) (uuid "old-unlocked"))
          (segment (start 3 3) (end 4 4) (width 0.2) (layer "F.Cu") (net 1) (locked yes) (uuid "old-locked"))
        )"#;
        let ses_src = r#"# Used against qa/data/pcbnew/cli/basic_test/basic_test.kicad_pcb
(session basic_test.ses
  (base_design basic_test.dsn)
  (placement
    (resolution um 10)
    (component TestPoint:TestPoint_Pad_3.0x3.0mm
      (place J1 0 0 front 0)
    )
  )
  (routes
    (resolution um 10)
    (library_out )
    (network_out
      (net "GND"
        (wire (path "F.Cu" 1600  500000 0  1500000 0))
      )
    )
  )
)"#;
        let board = parse(board_src).unwrap();
        let plan =
            plan_specctra_session_import(&board, ses_src, 400_000, &ProjectViaDrills::default())
                .unwrap();

        assert_eq!(plan.removed_uuids, vec!["old-unlocked"]);
        assert_eq!(plan.skipped_count, 0);
        assert_eq!(plan.footprint_moves.len(), 1);
        assert_eq!(plan.footprint_moves[0].reference, "J1");
        assert_eq!(plan.footprint_moves[0].pos_nm, (0, 0));
        assert!(!plan.footprint_moves[0].flip_needed);

        assert_eq!(plan.added_segments.len(), 1);
        let seg = &plan.added_segments[0];
        // um / 10: 500000 -> 50 mm, 1500000 -> 150 mm, width 1600 -> 0.16 mm
        assert_eq!(
            (seg.get("start").unwrap().arg(0).as_str(), seg.get("start").unwrap().arg(1).as_str()),
            ("50", "0")
        );
        assert_eq!(
            (seg.get("end").unwrap().arg(0).as_str(), seg.get("end").unwrap().arg(1).as_str()),
            ("150", "0")
        );
        assert_eq!(seg.get("width").unwrap().arg(0), "0.16");
        assert_eq!(seg.get("layer").unwrap().arg(0), "F.Cu");
        assert_eq!(seg.get("net").unwrap().arg(0), "1");

        let merged = apply_routes_to_board_sexpr(&board, &plan);
        let seg_uuids: Vec<String> = merged
            .all("segment")
            .filter_map(item_uuid)
            .collect();
        assert_eq!(seg_uuids.len(), 2);
        assert!(seg_uuids.iter().any(|u| u == "old-locked"));
        assert!(!seg_uuids.iter().any(|u| u == "old-unlocked"));
    }

    #[test]
    fn imports_vias_qarcs_locked_wires_back_flip_and_counts_skips() {
        let board_src = r#"(kicad_pcb (version 20261031)
          (layers
            (0 "F.Cu" signal "Top")
            (4 "In1.Cu" signal)
            (6 "In2.Cu" signal)
            (2 "B.Cu" signal "Bottom")
          )
          (net 0 "")
          (net 2 "SIG")
          (footprint "R_0603"
            (layer "F.Cu")
            (uuid "fp-r1")
            (at 0 0)
            (property "Reference" "R1" (at 0 0))
          )
        )"#;
        let ses_src = r#"(session demo.ses
          (placement
            (resolution mm 1)
            (component R_0603
              (place R1 10 -20 back 45)
              (place GHOST 5 5 front 0)
            )
          )
          (routes
            (resolution um 10)
            (library_out
              (padstack "Via[0-3]_800:300_um"
                (shape (circle "Top" 8000))
              )
              (padstack "Via[0-1]_600.000000_500.000000:250.000000_um"
                (shape (circle "Top" 6000))
                (shape (circle "In1.Cu" 5000))
              )
              (padstack "BlindNoDrill"
                (shape (circle "Top" 4000))
                (shape (circle "In1.Cu" 4000))
              )
              (padstack "Buried_600:250_um"
                (shape (circle "In1.Cu" 6000))
                (shape (circle "In2.Cu" 6000))
              )
            )
            (network_out
              (net "SIG"
                (wire (path "Top" 2500 0 0 100000 -50000) (type fix))
                (wire (qarc "Bottom" 2500 100000 0 0 100000 0 0))
                (wire (polygon "Top" 0 0 0 10 0 10 10))
                (wire (path "NoSuchLayer" 2500 0 0 10000 0))
                (via "Via[0-3]_800:300_um" 100000 -50000 (type fix))
                (via "Via[0-1]_600.000000_500.000000:250.000000_um" 150000 0)
                (via "BlindNoDrill" 200000 0)
                (via "Buried_600:250_um" 300000 0)
                (via "MissingPadstack" 400000 0)
              )
              (net "UnknownNet"
                (wire (path "Top" 2500 0 0 10000 0))
              )
            )
          )
        )"#;
        let board = parse(board_src).unwrap();
        // Default via drill = 0.30 mm, net "SIG" class via drill = 0.20 mm.
        let mut net_drills = HashMap::new();
        net_drills.insert("SIG".to_string(), 200_000);
        let plan = plan_specctra_session_import(
            &board,
            ses_src,
            300_000,
            &ProjectViaDrills::from_net_map(net_drills),
        )
        .unwrap();

        // GHOST ref + NoSuchLayer wire + MissingPadstack via = 3 skipped (polygon ignored; UnknownNet kept on net 0).
        assert_eq!(plan.skipped_count, 3);
        assert_eq!(plan.footprint_moves.len(), 1);
        assert_eq!(plan.footprint_moves[0].pos_nm, (10_000_000, 20_000_000)); // Y negated
        assert!(plan.footprint_moves[0].flip_needed);
        assert!((plan.footprint_moves[0].rotation_deg - 225.0).abs() < 1e-9);

        // Locked path segment on custom alias "Top" -> canonical "F.Cu", plus UnknownNet on net 0.
        assert_eq!(plan.added_segments.len(), 2);
        let seg = &plan.added_segments[0];
        assert_eq!(seg.get("layer").unwrap().arg(0), "F.Cu");
        assert_eq!(seg.get("end").unwrap().arg(1), "5"); // -(-50000 um/10) = +5 mm
        assert_eq!(seg.get("locked").unwrap().arg(0), "yes");
        assert_eq!(plan.added_segments[1].get("net").unwrap().arg(0), "0");

        // Qarc on "Bottom" -> canonical "B.Cu" with midpoint at 45° `(7.071068, -7.071068)`.
        assert_eq!(plan.added_arcs.len(), 1);
        let arc = &plan.added_arcs[0];
        assert_eq!(arc.get("layer").unwrap().arg(0), "B.Cu");
        let mx: f64 = arc.get("mid").unwrap().arg(0).parse().unwrap();
        let my: f64 = arc.get("mid").unwrap().arg(1).parse().unwrap();
        assert!((mx - 7.071068).abs() < 1e-4 && (my + 7.071068).abs() < 1e-4, "mid=({mx},{my})");

        // 4 vias:
        // 0) Through `:300_um` == Default 0.30 -> resolves to SIG class drill 0.20 (locked).
        // 1) Multi-diameter `Via[0-1]_600.000000_500.000000:250.000000_um` -> `blind` (F.Cu/In1.Cu), drill 0.25.
        // 2) `BlindNoDrill` (F.Cu/In1.Cu, no encoded drill) -> `blind` (NOT `micro`), drill 0.20 (SIG class drill).
        // 3) `Buried_600:250_um` (In1.Cu/In2.Cu) -> `buried`, drill 0.25.
        assert_eq!(plan.added_vias.len(), 4);
        assert_eq!(plan.added_vias[0].get("size").unwrap().arg(0), "0.8");
        assert_eq!(plan.added_vias[0].get("drill").unwrap().arg(0), "0.2");
        assert_eq!(plan.added_vias[0].get("locked").unwrap().arg(0), "yes");
        assert_eq!(plan.added_vias[1].arg(0), "blind");
        assert_eq!(plan.added_vias[1].get("size").unwrap().arg(0), "0.6");
        assert_eq!(plan.added_vias[1].get("drill").unwrap().arg(0), "0.25");
        assert_eq!(plan.added_vias[1].get("layers").unwrap().arg(0), "F.Cu");
        assert_eq!(plan.added_vias[1].get("layers").unwrap().arg(1), "In1.Cu");
        assert_eq!(plan.added_vias[2].arg(0), "blind");
        assert_eq!(plan.added_vias[2].get("drill").unwrap().arg(0), "0.2");
        assert_eq!(plan.added_vias[3].arg(0), "buried");
        assert_eq!(plan.added_vias[3].get("drill").unwrap().arg(0), "0.25");
        assert_eq!(plan.added_vias[3].get("layers").unwrap().arg(0), "In1.Cu");
        assert_eq!(plan.added_vias[3].get("layers").unwrap().arg(1), "In2.Cu");
    }

    #[test]
    fn refuses_missing_required_sections_and_bad_resolutions() {
        assert!(parse_session("(not_a_session)").is_err());
        assert!(parse_session("(session x (placement))").is_err());
        assert!(parse_session("(session x (routes (network_out)))").is_err());
        assert!(parse_session("(session x (routes (resolution um 0) (library_out)))").is_err());
    }

    #[test]
    fn kicad10_named_nets_pads_only_numeric_names_and_uuidless_unlocked_tracks() {
        // KiCad 10 board: no top-level `(net N "name")` table, only named pads + an unlocked
        // segment without a uuid/tstamp.
        let board_src = r#"(kicad_pcb (version 20260206)
          (layers
            (0 "F.Cu" signal)
            (2 "B.Cu" signal)
          )
          (footprint "R_0603"
            (layer "F.Cu")
            (uuid "fp-r1")
            (at 0 0)
            (property "Reference" "R1" (at 0 0))
            (pad "1" smd rect (at -1 0) (size 1 1) (layers "F.Cu") (net "A"))
            (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "123"))
          )
          (segment (start 0 0) (end 1 0) (width 0.2) (layer "F.Cu") (net "A"))
          (segment (start 0 2) (end 1 2) (width 0.2) (layer "F.Cu") (net "A") (locked yes))
        )"#;
        let ses_src = r#"(session k10.ses
          (routes
            (resolution mm 1)
            (library_out
              (padstack "ViaNoDrill" (shape (circle "F.Cu" 0.6)))
            )
            (network_out
              (net "A"
                (wire (path "F.Cu" 0.25 0 0 10 0))
                (via "ViaNoDrill" 5 0)
              )
              (net "123"
                (wire (path "F.Cu" 0.25 0 -1 10 -1))
              )
              (net "UnknownNet"
                (wire (path "F.Cu" 0.25 0 -2 10 -2))
              )
            )
          )
        )"#;
        let board = parse(board_src).unwrap();
        let plan =
            plan_specctra_session_import(&board, ses_src, 0, &ProjectViaDrills::default()).unwrap();

        assert_eq!(plan.removed_unlocked_count, 1);
        assert_eq!(plan.removed_without_uuid, 1);
        assert_eq!(plan.added_segments.len(), 3);
        // Emits quoted string names (not numeric codes), including numeric-looking `"123"`, and `""` for unknown.
        assert_eq!(plan.added_segments[0].get("net").unwrap().compact(), "(net \"A\")");
        assert_eq!(plan.added_segments[1].get("net").unwrap().compact(), "(net \"123\")");
        assert_eq!(plan.added_segments[2].get("net").unwrap().compact(), "(net \"\")");
        // Default via drill fallback is 0.30 mm (`common/netclass.cpp:39`).
        assert_eq!(plan.added_vias.len(), 1);
        assert_eq!(plan.added_vias[0].get("drill").unwrap().arg(0), "0.3");
        assert_eq!(plan.added_vias[0].get("net").unwrap().compact(), "(net \"A\")");

        // UUID-less unlocked segment is removed; UUID-less locked segment is preserved.
        let merged = apply_routes_to_board_sexpr(&board, &plan);
        assert_eq!(merged.all("segment").count(), 4); // 1 locked + 3 added
        let clip = build_routes_clip(&plan, 20260206);
        assert!(clip.contains("(net \"123\")"));
    }

    #[test]
    fn string_quote_double_and_single_preserve_nets_and_wrong_layers_refused() {
        let board_src = r#"(kicad_pcb (version 20260206)
          (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
          (footprint "R_0603" (layer "F.Cu") (uuid "fp-1") (at 0 0)
            (property "Reference" "R1" (at 0 0))
            (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "A"))
          )
          (segment (start 0 0) (end 1 0) (width 0.2) (layer "F.Cu") (net "A") (uuid "old-1"))
        )"#;
        let board = parse(board_src).unwrap();

        // `(string_quote ")` echoed from KiCad DSN parser block (`q-odd.ses` shape).
        let ses_double = r#"(session q-odd.ses
          (parser (string_quote ") (space_in_quoted_tokens on) (host_cad "KiCad's Pcbnew"))
          (routes
            (resolution mm 1)
            (library_out)
            (network_out (net "A" (wire (path "F.Cu" 0.25 0 0 10 0))))
          )
        )"#;
        let plan_d =
            plan_specctra_session_import(&board, ses_double, 300_000, &ProjectViaDrills::default())
                .unwrap();
        assert_eq!(plan_d.added_segments.len(), 1);
        assert_eq!(plan_d.added_segments[0].get("net").unwrap().compact(), "(net \"A\")");
        assert_eq!(plan_d.unknown_net_count, 0);

        // `(string_quote ')` custom single-quote parser block (`q-quote1.ses` shape).
        let ses_single = r#"(session q-quote1.ses
          (parser (string_quote ') (space_in_quoted_tokens on))
          (routes
            (resolution mm 1)
            (library_out)
            (network_out (net 'A' (wire (path 'F.Cu' 0.25 0 0 10 0))))
          )
        )"#;
        let plan_s =
            plan_specctra_session_import(&board, ses_single, 300_000, &ProjectViaDrills::default())
                .unwrap();
        assert_eq!(plan_s.added_segments.len(), 1);
        assert_eq!(plan_s.added_segments[0].get("net").unwrap().compact(), "(net \"A\")");

        // Wrong-layer session (even with a valid through via) must be refused instead of wiping routes.
        let ses_wrong_layers = r#"(session none.ses
          (routes
            (resolution mm 1)
            (library_out (padstack "Via1" (shape (circle "RenamedTop" 0.6))))
            (network_out
              (net "A"
                (wire (path "RenamedTop" 0.25 0 0 10 0))
                (via "Via1" 5 0)
              )
            )
          )
        )"#;
        assert!(plan_specctra_session_import(
            &board,
            ses_wrong_layers,
            300_000,
            &ProjectViaDrills::default()
        )
        .is_err());

        // Legacy numbered board clip includes `(net 1 "GND")` table so clipboard `name_nets` keeps net 1.
        let legacy_board = parse(r#"(kicad_pcb (version 20240108)
          (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
          (net 0 "")
          (net 1 "GND")
        )"#).unwrap();
        let legacy_ses = r#"(session leg.ses
          (routes
            (resolution mm 1)
            (library_out)
            (network_out (net "GND" (wire (path "F.Cu" 0.25 0 0 10 0))))
          )
        )"#;
        let leg_plan = plan_specctra_session_import(
            &legacy_board,
            legacy_ses,
            300_000,
            &ProjectViaDrills::default(),
        )
        .unwrap();
        let leg_clip = build_routes_clip(&leg_plan, 20240108);
        assert!(leg_clip.contains("(net 1 \"GND\")"));
        assert!(leg_clip.contains("(net 1)"));
        assert!(!leg_plan.needs_confirmation());

        // Placement-only session on a routed board must require confirmation (removes 1, adds 0).
        let ses_place_only = r#"(session place.ses
          (placement (resolution mm 1) (component R_0603 (place R1 5 5 front 0)))
          (routes (resolution mm 1) (library_out) (network_out))
        )"#;
        let place_plan = plan_specctra_session_import(
            &board,
            ses_place_only,
            300_000,
            &ProjectViaDrills::default(),
        )
        .unwrap();
        assert!(place_plan.needs_confirmation());
        assert_eq!((place_plan.removed_unlocked_count, place_plan.total_added()), (1, 0));
    }

    #[test]
    fn kicad1099_transform_pose_and_netclass_arrays_patterns_priority() {
        // KiCad 10.99 board with `(transform (translate 10 20) (rotate 30) (scale 1 1))`:
        // 1) Own session at (10, -20) front 30 -> zero delta move, zero rotation delta.
        // 2) Moved session at (15, -25) front 60 -> delta (5, 5), +30°.
        let board_src = r#"(kicad_pcb (version 20261031)
          (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
          (footprint "R_0603"
            (layer "F.Cu")
            (uuid "fp-r1")
            (transform (translate 10 20) (rotate 30) (scale 1 1))
            (property "Reference" "R1" (at 0 0))
            (pad "1" smd rect (at -1 0) (size 1 1) (layers "F.Cu") (net "A"))
            (pad "2" smd rect (at 1 0) (size 1 1) (layers "F.Cu") (net "B_CLK"))
          )
        )"#;
        let board = parse(board_src).unwrap();

        let pro_json = br#"{
          "net_settings": {
            "classes": [
              { "name": "Default", "via_drill": 0.30 },
              { "name": "Signal", "via_drill": 0.20, "priority": 1 },
              { "name": "LowPrio", "via_drill": 0.25, "priority": 5 }
            ],
            "netclass_assignments": {
              "A": ["LowPrio", "Signal"]
            },
            "netclass_patterns": [
              { "netclass": "Signal", "pattern": "B*" }
            ]
          }
        }"#;
        let (default_drill, drills) = ProjectViaDrills::from_project_bytes(pro_json);
        assert_eq!(default_drill, 300_000);
        assert_eq!(drills.via_drill_for("A"), Some(200_000));
        assert_eq!(drills.via_drill_for("B_CLK"), Some(200_000));
        assert_eq!(drills.via_drill_for("Other"), Some(300_000));

        // Own session (unchanged pose) + vias with no encoded drill on A and B_CLK.
        let own_ses = r#"(session own.ses
          (placement (resolution mm 1) (component R_0603 (place R1 10 -20 front 30)))
          (routes
            (resolution mm 1)
            (library_out (padstack "ViaNoDrill" (shape (circle "F.Cu" 0.6))))
            (network_out
              (net "A" (via "ViaNoDrill" 10 -20))
              (net "B_CLK" (via "ViaNoDrill" 12 -20))
            )
          )
        )"#;
        let own_plan = plan_specctra_session_import(&board, own_ses, default_drill, &drills).unwrap();
        assert_eq!(own_plan.footprint_moves.len(), 1);
        let mv = &own_plan.footprint_moves[0];
        assert_eq!(mv.current_pos_nm, (10_000_000, 20_000_000));
        assert_eq!(mv.pos_nm, (10_000_000, 20_000_000));
        assert!((mv.current_rot_deg - 30.0).abs() < 1e-9);
        assert!((mv.rotation_deg - 30.0).abs() < 1e-9);
        assert!(!mv.flip_needed);
        assert_eq!(own_plan.added_vias.len(), 2);
        assert_eq!(own_plan.added_vias[0].get("drill").unwrap().arg(0), "0.2");
        assert_eq!(own_plan.added_vias[1].get("drill").unwrap().arg(0), "0.2");

        // Moved session: target (15, 25) front 60 -> delta (5, 5), +30°.
        let moved_ses = r#"(session moved.ses
          (placement (resolution mm 1) (component R_0603 (place R1 15 -25 front 60)))
          (routes (resolution mm 1) (library_out) (network_out))
        )"#;
        let moved_plan = plan_specctra_session_import(&board, moved_ses, default_drill, &drills).unwrap();
        let m2 = &moved_plan.footprint_moves[0];
        assert_eq!(
            (m2.pos_nm.0 - m2.current_pos_nm.0, m2.pos_nm.1 - m2.current_pos_nm.1),
            (5_000_000, 5_000_000)
        );
        assert!(((m2.rotation_deg - m2.current_rot_deg) - 30.0).abs() < 1e-9);

        // Missing both (at ...) and (transform ...) must error, never default to (0, 0).
        let bad_board = parse(r#"(kicad_pcb (version 20261031)
          (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
          (footprint "R_0603" (layer "F.Cu") (uuid "fp-bad") (property "Reference" "R1" (at 0 0)))
        )"#).unwrap();
        assert!(plan_specctra_session_import(&bad_board, own_ses, default_drill, &drills).is_err());
    }
}
