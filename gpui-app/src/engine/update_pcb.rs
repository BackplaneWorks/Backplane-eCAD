//! Update PCB from Schematic: the board's parts are matched to the schematic's symbols and take over
//! what the schematic says of them. Worked out first, then written as one undoable step.
use super::board_edits::{flip_footprint, fresh};
use super::*;
use crate::editors::schematic_hierarchy::HierarchyTree;
use crate::editors::sexpr::{Sexpr, atom, list, num, quote};
use crate::canvas::Rect;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UpdateOptions {
    /// Match by reference where the link to the symbol is missing or another's, and mend the link.
    pub relink: bool,
    /// Remove parts the schematic does not have. Locked and board-only parts stay.
    pub delete_extra: bool,
    /// Exchange a part for the footprint the schematic names now.
    pub replace: bool,
    /// Transfer schematic/netlist symbol groups onto PCB groups ("Group footprints based on symbol group").
    pub transfer_groups: bool,
    /// After Update PCB commits, automatically apply saved design-block layouts to newly added
    /// linked groups ("Apply design block layouts to new groups", Update PCB only).
    pub apply_design_block_layouts: bool,
}

/// Default options for `pcbnew.EditorControl.importNetlist` (`dialog_import_netlist_base.cpp:61`):
/// keep `delete_extra` off for partial netlists and enable `transfer_groups` by default.
pub fn import_netlist_default_options() -> UpdateOptions {
    UpdateOptions {
        relink: false,
        delete_extra: false,
        replace: true,
        transfer_groups: true,
        apply_design_block_layouts: false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateKind {
    Add,
    Remove,
    Replace,
    Change,
    /// Copper that takes a net's new name.
    Net,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UpdateLine {
    pub kind: UpdateKind,
    pub reference: String,
    pub value: String,
    pub footprint: String,
    pub detail: String,
}

/// What the board would become.
#[derive(Default)]
pub struct BoardUpdate {
    pub lines: Vec<UpdateLine>,
    pub warnings: Vec<String>,
    pub(super) batch: Batch,
    pub(super) revision: u64,
    /// Tells the sheets it was made from: their nets may change without a line of the list doing so.
    pub sheets: u64,
    /// UUIDs of newly created board groups in creation order (for Step 5c Part B).
    pub added_groups: Vec<String>,
}

pub(super) const MATCHES: &str = "The board already matches the schematic";

/// A symbol as the netlist gives it.
pub(super) struct Part {
    pub(super) reference: String,
    pub(super) value: String,
    pub(super) footprint: String,
    /// The link a new part gets.
    pub(super) path: String,
    /// Every unit's link: a part on the board may have been given any of them.
    pub(super) units: Vec<String>,
    sheet: String,
    file: String,
    flags: Vec<(&'static str, bool)>,
    fields: Vec<(String, String)>,
}

pub(super) struct Node {
    pub(super) net: String,
    function: String,
    kind: String,
}

/// Properties the netlist adds for itself, or that are written elsewhere on a part.
fn is_field(name: &str) -> bool {
    !matches!(name, "Reference" | "Value" | "Footprint" | "Sheetname" | "Sheetfile" | "dnp" | "private")
        && !name.starts_with("ki_")
        && !name.starts_with("exclude_from_")
}

pub(super) fn word(n: &Sexpr, key: &str) -> String {
    n.get(key).map(|c| c.arg(0)).unwrap_or_default()
}

/// What the sheets say of a reference that the netlist leaves out.
#[derive(Default)]
pub struct Drawn {
    /// The link of every unit; the netlist gives one unit's.
    units: Vec<String>,
    /// Attributes of a footprint, and whether it has them.
    flags: Vec<(&'static str, bool)>,
}
#[derive(Default)]
pub struct Sheets {
    pub(super) drawn: BTreeMap<String, Drawn>,
    pub(super) groups: Vec<super::update_pcb_groups::NetlistGroup>,
}

impl Sheets {
    pub fn new() -> Self {
        Self::default()
    }
}

pub(super) fn read_sheets(read: &Schematic) -> Sheets {
    let tree = &read.tree;
    let sheets: BTreeMap<&Path, &Sexpr> = read.files.iter().map(|(path, sheet)| (path.as_path(), sheet)).collect();
    let mut drawn_map: BTreeMap<String, Drawn> = BTreeMap::new();
    for node in tree.nodes.iter().filter(|n| !n.missing && !n.looped) {
        let Some(sheet) = sheets.get(node.file.as_path()) else { continue };
        let here = node.board_path();
        let place = tree.kicad_instance_path(node);
        for symbol in sheet.all("symbol") {
            let path = symbol
                .get("instances")
                .into_iter()
                .flat_map(|i| i.all("project"))
                .flat_map(|p| p.all("path"))
                .find(|p| p.arg(0) == place);
            if let Some(path) = path {
                let drawn = drawn_map.entry(word(path, "reference")).or_default();
                drawn.units.push(format!("{here}/{}", word(symbol, "uuid")));
                for (key, flag) in [("in_bom", "exclude_from_bom"), ("in_pos_files", "exclude_from_pos_files")] {
                    let said = symbol.get(key).map(|v| v.arg(0));
                    if let Some(said) = said.filter(|_| drawn.flags.iter().all(|f| f.0 != flag)) {
                        drawn.flags.push((flag, said == "no"));
                    }
                }
            }
        }
    }
    Sheets { drawn: drawn_map, groups: super::update_pcb_groups::extract_schematic_groups(read) }
}

/// Normalize a KiCad KIID path (`common/kiid.cpp:129-150,385-392`):
/// - Splits on `'/'` skipping empty segments (`//4B3A1558///a/` -> two segments).
/// - Expands 1..=8 ASCII hex-digit legacy KiCad 5 timestamps to
///   `00000000-0000-0000-0000-0000{hex8}` (lowercase, zero-padded on the left).
/// - Lowercases full UUID segments.
pub(crate) fn normalize_kiid_path(raw: &str) -> String {
    let mut segs: Vec<String> = Vec::new();
    for seg in raw.trim().split('/').filter(|s| !s.is_empty()) {
        if (1..=8).contains(&seg.len()) && seg.bytes().all(|b| b.is_ascii_hexdigit()) {
            let lower = seg.to_ascii_lowercase();
            segs.push(format!("00000000-0000-0000-0000-0000{lower:0>8}"));
        } else {
            segs.push(seg.to_ascii_lowercase());
        }
    }
    if segs.is_empty() {
        String::new()
    } else {
        format!("/{}", segs.join("/"))
    }
}

/// Compute KiCad's effective net name (`kicad_netlist_reader.cpp:310-319`):
/// - If an explicit `(code ...)` parses as `<= 0`, the net is ignored (`None`).
/// - If `(name ...)` is non-empty, use it as-is.
/// - If `(name ...)` is empty and `(code ...)` parses as `c > 0`, synthesize `"N-00000" + raw_code`
///   (preserving leading zeros, e.g. code `12` -> `N-0000012`, `012` -> `N-00000012`).
/// - If both `(code ...)` and `(name ...)` are absent/empty, return `None`.
fn effective_net_name(net: &Sexpr) -> Option<String> {
    let raw_code = word(net, "code");
    let trimmed_code = raw_code.trim();
    let parsed_code: Option<i64> = if trimmed_code.is_empty() {
        None
    } else {
        trimmed_code.parse::<i64>().ok()
    };
    if let Some(c) = parsed_code
        && c <= 0
    {
        return None;
    }
    let name = word(net, "name");
    if !name.is_empty() {
        return Some(name);
    }
    parsed_code.filter(|&c| c > 0).map(|_| format!("N-00000{trimmed_code}"))
}

pub fn parse_kicad_netlist_text(text: &str) -> R<Sexpr> {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err("The netlist file is empty".into());
    }
    let root = sexpr::parse(trimmed).map_err(|e| format!("Invalid KiCad netlist: {e}"))?;
    if root.key() != "export" {
        return Err(format!(
            "Not a KiCad S-expression netlist (expected `(export ...)`, got `{}`)",
            root.key()
        ));
    }
    let comp_sections: Vec<&Sexpr> = root.all("components").collect();
    if comp_sections.len() != 1 {
        return Err(if comp_sections.is_empty() {
            "The netlist has no `(components ...)` section".into()
        } else {
            format!(
                "The netlist has {} `(components ...)` sections (expected exactly 1)",
                comp_sections.len()
            )
        });
    }
    let net_sections: Vec<&Sexpr> = root.all("nets").collect();
    if net_sections.len() != 1 {
        return Err(if net_sections.is_empty() {
            "The netlist has no `(nets ...)` section".into()
        } else {
            format!(
                "The netlist has {} `(nets ...)` sections (expected exactly 1)",
                net_sections.len()
            )
        });
    }
    let mut seen_refs_upper: BTreeSet<String> = BTreeSet::new();
    let mut active_refs: BTreeSet<String> = BTreeSet::new();
    for comp in comp_sections[0].all("comp") {
        let refs: Vec<&Sexpr> = comp.all("ref").collect();
        if refs.len() != 1 {
            return Err(format!(
                "A netlist component has {} `(ref ...)` entries (expected exactly 1)",
                refs.len()
            ));
        }
        let r = refs[0].arg(0);
        if r.trim().is_empty() {
            return Err("A netlist component has an empty `(ref ...)`".into());
        }
        if !seen_refs_upper.insert(r.to_ascii_uppercase()) {
            return Err(format!("The netlist lists component `{r}` more than once (case-insensitive)"));
        }
        let excluded = comp
            .all("property")
            .any(|p| word(p, "name") == "exclude_from_board");
        if !excluded {
            active_refs.insert(r);
        }
    }
    if active_refs.is_empty() {
        return Err("The netlist lists no board components".into());
    }
    let mut pin_nets: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut usable_active_nodes = 0usize;
    for net in net_sections[0].all("net") {
        let Some(net_name) = effective_net_name(net) else {
            continue;
        };
        for node in net.all("node") {
            let r = word(node, "ref");
            let pin = word(node, "pin");
            if r.trim().is_empty() || pin.trim().is_empty() {
                return Err(format!(
                    "A netlist node in net `{net_name}` is missing `(ref ...)` or `(pin ...)`"
                ));
            }
            if let Some(prev) = pin_nets.insert((r.clone(), pin.clone()), net_name.clone())
                && prev != net_name
            {
                return Err(format!(
                    "Pin `{r}.{pin}` is assigned to conflicting nets (`{prev}` and `{net_name}`)"
                ));
            }
            if active_refs.contains(&r) {
                usable_active_nodes += 1;
            }
        }
    }
    if usable_active_nodes == 0 {
        return Err("The netlist has no named pin connections for any board component in `(nets ...)`".into());
    }
    Ok(root)
}

pub(super) fn read_netlist(n: &Sexpr, folder: &Path) -> R<(Vec<Part>, BTreeMap<(String, String), Node>)> {
    let folder = folder.to_string_lossy();
    let mut parts = vec![];
    for c in n.get("components").ok_or("The netlist lists no parts")?.all("comp") {
        let own: Vec<(String, String)> = c.all("property").map(|p| (word(p, "name"), word(p, "value"))).collect();
        // Match KiCad `board_netlist_updater.cpp:2349`: components marked `exclude_from_board`
        // are skipped (and any existing footprint on the board is treated as extra).
        if own.iter().any(|p| p.0 == "exclude_from_board") {
            continue;
        }
        // KiCad lists the person's own fields in both places.
        let listed = c.get("fields").into_iter().flat_map(|f| f.all("field")).map(|f| (word(f, "name"), f.arg(1)));
        let said = |key: &str| own.iter().find(|p| p.0 == key).map(|p| p.1.clone()).unwrap_or_default();
        let mut fields: Vec<(String, String)> = vec![];
        for (name, value) in listed.chain(own.iter().cloned()) {
            if is_field(&name) && fields.iter().all(|f| f.0 != name) {
                fields.push((name, value));
            }
        }
        for (key, name) in [("datasheet", "Datasheet"), ("description", "Description")] {
            if let Some(v) = c.get(key) {
                fields.push((name.into(), v.arg(0)));
            }
        }
        let file = said("Sheetfile");
        // One id for each unit of the symbol, after the path of its sheet. Older engines wrote both as one.
        let sheet = c.at(&["sheetpath", "tstamps"]).map(|s| s.arg(0)).unwrap_or_default();
        let ids: Vec<String> = c
            .get("tstamps")
            .or_else(|| c.get("tstamp"))
            .map(|t| (0..t.items().len().saturating_sub(1)).map(|i| t.arg(i)).collect())
            .unwrap_or_default();
        let links: Vec<String> = ids
            .into_iter()
            .filter(|id| !id.trim().is_empty())
            .map(|id| {
                let raw = if id.starts_with('/') {
                    id
                } else {
                    format!("{}/{id}", sheet.trim_end_matches('/'))
                };
                normalize_kiid_path(&raw)
            })
            .filter(|p| !p.is_empty())
            .collect();
        parts.push(Part {
            reference: word(c, "ref"),
            value: word(c, "value"),
            footprint: word(c, "footprint"),
            path: links.first().cloned().unwrap_or_default(),
            units: links,
            sheet: c.at(&["sheetpath", "names"]).map(|s| s.arg(0)).unwrap_or_default(),
            file: file.strip_prefix(&*folder).map(|f| f.trim_start_matches('/').to_owned()).unwrap_or(file),
            // Match KiCad `board_netlist_updater.cpp:795,831,868,904` & `kicad_netlist_reader.cpp:455`:
            // base component properties are presence-based even when `(value "0")` is written.
            flags: vec![
                ("dnp", own.iter().any(|p| p.0 == "dnp")),
                ("exclude_from_bom", own.iter().any(|p| p.0 == "exclude_from_bom")),
                ("exclude_from_sim", own.iter().any(|p| p.0 == "exclude_from_sim")),
                ("exclude_from_pos_files", own.iter().any(|p| p.0 == "exclude_from_pos_files")),
            ],
            fields,
        });
    }
    let mut nodes = BTreeMap::new();
    for net in n.get("nets").ok_or("The netlist lists no nets")?.all("net") {
        let Some(name) = effective_net_name(net) else {
            continue;
        };
        for p in net.all("node") {
            let mut kind = word(p, "pintype");
            if name.starts_with("unconnected-(") && !kind.contains("no_connect") {
                kind += "+no_connect";
            }
            let node = Node { net: name.clone(), function: word(p, "pinfunction"), kind };
            nodes.insert((word(p, "ref"), word(p, "pin")), node);
        }
    }
    // A pad's function is the pin's name, an underscore and its number. Engines that leave the
    // number out do so on every pin, and a pin may itself be called Pin_1, so look at all of them.
    let numbered = |pin: &str, n: &Node| n.function.is_empty() || n.function.ends_with(&format!("_{pin}"));
    if !nodes.iter().all(|((_, pin), n)| numbered(pin, n)) {
        for ((_, pin), n) in nodes.iter_mut().filter(|(_, n)| !n.function.is_empty()) {
            n.function = format!("{}_{pin}", n.function);
        }
    }
    Ok((parts, nodes))
}

pub(super) fn property<'a>(fp: &'a Sexpr, name: &str) -> Option<&'a Sexpr> {
    fp.all("property").find(|p| p.arg(0) == name)
}
pub(super) fn said(fp: &Sexpr, name: &str) -> String {
    property(fp, name).map(|p| p.arg(1)).unwrap_or_default()
}
pub(super) fn has(fp: &Sexpr, attribute: &str) -> bool {
    fp.get("attr").is_some_and(|a| a.items().iter().any(|w| w.text() == attribute))
}
pub(super) fn on_back(fp: &Sexpr) -> bool {
    word(fp, "layer") == "B.Cu"
}

/// Set a text property, adding a hidden one when the part has none. False when it said so already.
fn say(fp: &mut Sexpr, name: &str, value: &str) -> bool {
    if let Some(p) = fp.items_mut().iter_mut().find(|p| p.key() == "property" && p.arg(0) == name) {
        if p.arg(1) == value {
            return false;
        }
        p.items_mut()[2] = quote(value);
        // The outlines drawn for the old words.
        p.items_mut().retain(|c| c.key() != "render_cache");
        return true;
    }
    let back = on_back(fp);
    let mut effects = vec![list(
        "font",
        [list("size", [num(1.), num(1.)]), list("thickness", [num(0.15)])],
    )];
    if back {
        effects.push(list("justify", [atom("mirror")]));
    }
    let angle = fp.at(&["transform", "rotate"]).and_then(|r| r.num(0)).or_else(|| fp.get("at")?.num(2)).unwrap_or(0.);
    let node = list(
        "property",
        [
            quote(name),
            quote(value),
            list("at", [num(0.), num(0.), num(angle)]),
            list("unlocked", [atom("yes")]),
            list("layer", [quote(if back { "B.Fab" } else { "F.Fab" })]),
            list("hide", [atom("yes")]),
            fresh(),
            list("effects", effects),
        ],
    );
    let after = fp.items().iter().rposition(|p| p.key() == "property").map_or(fp.items().len(), |i| i + 1);
    fp.items_mut().insert(after, node);
    true
}

/// Set a one-word child such as `(path "…")`. False when it said so already.
pub(super) fn name(fp: &mut Sexpr, key: &str, value: &str) -> bool {
    if word(fp, key) == value {
        return false;
    }
    if fp.get(key).is_some() {
        fp.set(list(key, [quote(value)]));
        return true;
    }
    let after = fp
        .items()
        .iter()
        .rposition(|p| matches!(p.key(), "property" | "path" | "sheetname"))
        .map_or(fp.items().len(), |i| i + 1);
    fp.items_mut().insert(after, list(key, [quote(value)]));
    true
}

pub(super) fn set_flag(fp: &mut Sexpr, flag: &str, on: bool) -> bool {
    if has(fp, flag) == on {
        return false;
    }
    match fp.get_mut("attr") {
        Some(a) if on => a.items_mut().push(atom(flag)),
        Some(a) => a.items_mut().retain(|w| w.text() != flag),
        None => fp.set(list("attr", [atom(flag)])),
    }
    // An empty list does not read back.
    fp.items_mut().retain(|c| c.key() != "attr" || c.items().len() > 1);
    true
}

/// How a part reads now against the schematic. Pads that change net are told to `moved`.
fn bring_up(
    fp: &mut Sexpr, part: &Part, nodes: &BTreeMap<(String, String), Node>, moved: &mut dyn FnMut(&str, &str),
) -> Vec<String> {
    let mut told = vec![];
    let old = said(fp, "Reference");
    if say(fp, "Reference", &part.reference) {
        told.push(format!("was {old}"));
    }
    let old = said(fp, "Value");
    if say(fp, "Value", &part.value) {
        told.push(format!("value {old} → {}", part.value));
    }
    for (field, value) in &part.fields {
        if say(fp, field, value) {
            told.push(format!("{field} {value}"));
        }
    }
    // A link to another unit of the same symbol is as good; preserve an existing board path when a
    // linkless netlist matched by reference.
    let existing_path = word(fp, "path");
    let existing_norm = normalize_kiid_path(&existing_path);
    let path = if !existing_norm.is_empty() && part.units.contains(&existing_norm) {
        existing_norm
    } else if !part.path.is_empty() {
        part.path.clone()
    } else {
        existing_path
    };
    // Every part has these two, if only empty.
    for field in ["Datasheet", "Description"] {
        if property(fp, field).is_none() {
            say(fp, field, "");
        }
    }
    // Preserve existing `sheetname`/`sheetfile` when a linkless netlist omits them.
    let sheetname = if !part.sheet.is_empty() {
        part.sheet.clone()
    } else if part.units.is_empty() {
        word(fp, "sheetname")
    } else {
        String::new()
    };
    let sheetfile = if !part.file.is_empty() {
        part.file.clone()
    } else if part.units.is_empty() {
        word(fp, "sheetfile")
    } else {
        String::new()
    };
    let links = [("path", &path), ("sheetname", &sheetname), ("sheetfile", &sheetfile)];
    if links.map(|(key, v)| name(fp, key, v)).contains(&true) {
        told.push("link to its symbol".into());
    }
    for &(flag, on) in &part.flags {
        if set_flag(fp, flag, on) {
            told.push(format!("{} {}", flag.replace('_', " "), if on { "on" } else { "off" }));
        }
    }
    let mut nets = vec![];
    for pad in fp.items_mut().iter_mut().filter(|p| p.key() == "pad") {
        let number = pad.arg(0);
        if number.is_empty() {
            continue;
        }
        let before = net_of(pad);
        let node = nodes.get(&(part.reference.clone(), number.clone()));
        let after = node.map(|n| n.net.as_str()).unwrap_or_default();
        moved(&before, after);
        if before != after {
            let line = format!("pad {number} {} → {}", or_none(&before), or_none(after));
            if !nets.contains(&line) {
                nets.push(line);
            }
        }
        let says = node.map_or(["", "", ""], |n| [n.net.as_str(), &n.function, &n.kind]);
        for (key, v) in ["net", "pinfunction", "pintype"].into_iter().zip(says) {
            if v.is_empty() {
                pad.items_mut().retain(|c| c.key() != key);
            } else if (if key == "net" { net_of(pad) } else { word(pad, key) }) != v {
                if key != "net" && !told.iter().any(|t| t == "pin names") {
                    told.push("pin names".into());
                }
                pad.set(list(key, [quote(v)]));
            }
        }
    }
    told.extend(nets);
    told
}
/// Its net by name. A board of KiCad 9 or older has the number before it.
fn net_of(pad: &Sexpr) -> String {
    pad.get("net").and_then(|n| n.items().get(1..)?.last().map(Sexpr::text)).unwrap_or_default()
}
fn or_none(net: &str) -> &str {
    if net.is_empty() { "no net" } else { net }
}

/// A part's own extent around its origin, from its pads and drawing.
fn extent(fp: &Sexpr) -> Rect {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut take = |[x, y]: XY, r: f64| {
        b = [b[0].min(x - r), b[1].min(y - r), b[2].max(x + r), b[3].max(y + r)];
    };
    for c in fp.items() {
        if c.key() == "pad" {
            let size = c.xy("size").unwrap_or([0.; 2]);
            c.xy("at").into_iter().for_each(|p| take(p, size[0].max(size[1]) / 2.));
        } else if c.key().starts_with("fp_") && !c.key().starts_with("fp_text") {
            let r = match (c.xy("center"), c.xy("end")) {
                (Some(a), Some(e)) => (a[0] - e[0]).hypot(a[1] - e[1]),
                _ => 0.,
            };
            ["start", "mid", "end", "center"].iter().filter_map(|k| c.xy(k)).for_each(|p| take(p, r));
            c.get("pts").into_iter().flat_map(|p| p.all("xy")).for_each(|p| {
                take([p.num(0).unwrap_or(0.), p.num(1).unwrap_or(0.)], 0.);
            });
        }
    }
    if b[0] > b[2] { [-1., -1., 1., 1.] } else { b }
}

impl Doc {
    /// The part's new footprint where the old one is, on its side, under its uuid.
    pub(super) fn exchanged(&self, old: &Sexpr, id: &str) -> R<Sexpr> {
        let at = old.at(&["transform", "translate"]).or_else(|| old.get("at")).ok_or("The part has no place")?;
        let at = [at.num(0).unwrap_or(0.), at.num(1).unwrap_or(0.)];
        let angle = old.at(&["transform", "rotate"]).and_then(|r| r.num(0)).or_else(|| old.get("at")?.num(2)).unwrap_or(0.);
        let back = on_back(old);
        let mut new = self.footprint(id, at, if back { 180. - angle } else { angle })?;
        if back {
            board_edits::flip_footprint_with(&mut new, at[0], self.copper(), self.file_version().ok())?;
        }
        if let Some(u) = board_edits::identity(old) {
            new.set(list("uuid", [quote(&u.arg(0))]));
        }
        if old.flag("locked") {
            new.items_mut().insert(2, list("locked", [atom("yes")]));
        }
        // What the part says stays, also in fields the library knows nothing of.
        for p in old.all("property") {
            if property(&new, &p.arg(0)).is_some() {
                say(&mut new, &p.arg(0), &p.arg(1));
            } else {
                let after = new.items().iter().rposition(|c| c.key() == "property").map_or(new.items().len(), |i| i + 1);
                new.items_mut().insert(after, p.clone());
            }
        }
        Ok(new)
    }

    pub(super) fn plan_board_update(
        &mut self, netlist: &Sexpr, mut sheets: Sheets, options: UpdateOptions,
    ) -> R<BoardUpdate> {
        if self.kind != KB_DOC_BOARD {
            return Err("Only a board can be updated from a schematic".into());
        }
        // `exclude_from_sim` in footprint `(attr ...)` was introduced in board format `20260828`
        // (`pcb_io_kicad_sexpr.h:220`, `footprint_format.rs:245`). Never write or clear it on
        // pre-20260828 boards (such as KiCad 10 `20260206`) so KiCad 10 can still load them.
        let supports_exclude_from_sim = self.file_version()? >= 20260828;
        let (mut parts, nodes) = read_netlist(netlist, &self.folder)?;
        for p in &mut parts {
            let drawn = sheets.drawn.remove(&p.reference).unwrap_or_default();
            if !drawn.units.is_empty() {
                p.units = drawn.units.into_iter().map(|u| normalize_kiid_path(&u)).filter(|u| !u.is_empty()).collect();
            }
            for (flag, on) in drawn.flags {
                if let Some(slot) = p.flags.iter_mut().find(|(k, _)| *k == flag) {
                    slot.1 = on;
                } else {
                    p.flags.push((flag, on));
                }
            }
            if !supports_exclude_from_sim {
                p.flags.retain(|(k, _)| *k != "exclude_from_sim");
            }
            if !p.path.is_empty() && !p.units.contains(&p.path) {
                p.units.push(p.path.clone());
            }
        }
        let mut out = BoardUpdate { revision: self.rev, ..Default::default() };
        let mut there: Vec<(Raw, Sexpr)> = vec![];
        for t in self.items.iter().filter(|t| t.kind == KB_ITEM_FOOTPRINT) {
            there.push((*t, self.expression(*t)?));
        }
        let mut by_path: BTreeMap<String, usize> = BTreeMap::new();
        let mut by_name: BTreeMap<String, usize> = BTreeMap::new();
        for (i, (_, fp)) in there.iter().enumerate() {
            let path = normalize_kiid_path(&word(fp, "path"));
            if !path.is_empty() {
                by_path.entry(path).or_insert(i);
            }
            by_name.entry(said(fp, "Reference").to_ascii_uppercase()).or_insert(i);
        }

        // What each net's pads are on afterwards.
        let mut became: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut used = BTreeSet::new();
        let mut added: Vec<(usize, &Part, Sexpr)> = vec![];
        let mut part_fps: Vec<(usize, String)> = vec![];
        for (part_idx, part) in parts.iter().enumerate() {
            let line = |kind, detail| UpdateLine {
                kind,
                reference: part.reference.clone(),
                value: part.value.clone(),
                footprint: part.footprint.clone(),
                detail,
            };
            let ref_upper = part.reference.to_ascii_uppercase();
            let found = if options.relink {
                by_name.get(&ref_upper)
            } else if part.units.is_empty() {
                // Never silently remove and re-add an existing footprint when the netlist omits
                // timestamps: fall back to reference matching with a warning.
                let hit = by_name.get(&ref_upper);
                if hit.is_some() {
                    out.warnings.push(format!(
                        "{} has no timestamp link in the netlist; matched by reference",
                        part.reference
                    ));
                }
                hit
            } else {
                part.units.iter().find_map(|u| by_path.get(u))
            };
            let Some(&i) = found.filter(|i| !used.contains(*i)) else {
                if part.footprint.is_empty() {
                    out.warnings.push(format!("{} has no footprint", part.reference));
                    continue;
                }
                match self.footprint(&part.footprint, [0.; 2], 0.) {
                    Ok(mut fp) => {
                        bring_up(&mut fp, part, &nodes, &mut |_, _| {});
                        let fp_uuid = word(&fp, "uuid").to_ascii_lowercase();
                        if !fp_uuid.is_empty() {
                            part_fps.push((part_idx, fp_uuid));
                        }
                        added.push((part_idx, part, fp));
                        out.lines.push(line(UpdateKind::Add, "new part".into()));
                    }
                    Err(e) => out.warnings.push(format!("{}: {} cannot be read: {e}", part.reference, part.footprint)),
                }
                continue;
            };
            used.insert(i);
            let old = &there[i].1;
            let fp_uuid = word(old, "uuid").to_ascii_lowercase();
            if !fp_uuid.is_empty() {
                part_fps.push((part_idx, fp_uuid));
            }
            let mut fp = old.clone();
            let mut kind = UpdateKind::Change;
            let mut told = vec![];
            if !part.footprint.is_empty() && fp.arg(0) != part.footprint {
                if !options.replace {
                    out.warnings.push(format!("{} keeps {}; the schematic names {}", part.reference, fp.arg(0), part.footprint));
                } else {
                    let mut named = old.clone();
                    board_edits::by_uuid(&mut named);
                    let old = &named;
                    match self.exchanged(old, &part.footprint) {
                        Ok(new) => {
                            told.push(format!("{} → {}", fp.arg(0), part.footprint));
                            fp = new;
                            kind = UpdateKind::Replace;
                        }
                        Err(e) => out.warnings.push(format!("{}: {} cannot be read: {e}", part.reference, part.footprint)),
                    }
                }
            }
            if kind == UpdateKind::Replace {
                // The new pads have no net yet; the old ones tell where the copper was.
                bring_up(&mut old.clone(), part, &nodes, &mut |a, b| {
                    became.entry(a.into()).or_default().insert(b.into());
                });
                bring_up(&mut fp, part, &nodes, &mut |_, _| {});
            } else {
                told.extend(bring_up(&mut fp, part, &nodes, &mut |a, b| {
                    became.entry(a.into()).or_default().insert(b.into());
                }));
            }
            if fp != *old {
                out.lines.push(line(kind, told.join(", ")));
                out.batch.put.push(fp);
            }
        }

        let mut extra = 0;
        let mut deleted_fp_uuids = BTreeSet::new();
        for (i, (raw, fp)) in there.iter().enumerate() {
            if used.contains(&i) || has(fp, "board_only") {
                continue;
            }
            if !options.delete_extra {
                extra += 1;
                continue;
            }
            let reference = said(fp, "Reference");
            if fp.flag("locked") {
                out.warnings.push(format!("{reference} is not in the schematic, but it is locked and stays"));
                continue;
            }
            out.lines.push(UpdateLine {
                kind: UpdateKind::Remove,
                reference,
                value: said(fp, "Value"),
                footprint: fp.arg(0),
                detail: "not in the schematic".into(),
            });
            let fp_uuid = word(fp, "uuid").to_ascii_lowercase();
            if !fp_uuid.is_empty() {
                deleted_fp_uuids.insert(fp_uuid);
            }
            out.batch.gone.push(*raw);
        }
        if extra > 0 {
            out.warnings.push(if extra == 1 {
                "1 part is not in the schematic and stays".into()
            } else {
                format!("{extra} parts are not in the schematic and stay")
            });
        }

        self.rename_copper(&became, &nodes, &mut out)?;
        let added_for_layout: Vec<(&Part, Sexpr)> = added.into_iter().map(|(_, p, fp)| (p, fp)).collect();
        self.lay_out(added_for_layout, &mut out);
        if options.transfer_groups {
            let groups = if !sheets.groups.is_empty() {
                sheets.groups
            } else {
                super::update_pcb_groups::read_netlist_groups(netlist)
            };
            out.added_groups = super::update_pcb_groups::plan_group_transfers(
                self,
                &groups,
                &parts,
                &part_fps,
                &deleted_fp_uuids,
                &mut out,
            )?;
        }
        Ok(out)
    }

    /// Tracks, vias and zones follow a net whose pads all went to one other.
    fn rename_copper(
        &self, became: &BTreeMap<String, BTreeSet<String>>, nodes: &BTreeMap<(String, String), Node>, out: &mut BoardUpdate,
    ) -> R<()> {
        let nets: BTreeSet<&str> = nodes.values().map(|n| n.net.as_str()).collect();
        let mut counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        let mut left: BTreeMap<&str, usize> = BTreeMap::new();
        for t in &self.items {
            if t.parent != KB_NONE || t.net_len == 0 || !matches!(t.kind, KB_ITEM_TRACK | KB_ITEM_VIA | KB_ITEM_ZONE) {
                continue;
            }
            let net = self.text_at(t.net_off, t.net_len)?;
            let to = became.get_key_value(net).filter(|b| b.1.len() == 1).and_then(|b| b.1.first());
            match to {
                Some(to) if to == net => {}
                Some(to) if !to.is_empty() => {
                    let mut n = self.expression(*t)?;
                    n.set(list("net", [quote(to)]));
                    out.batch.put.push(n);
                    *counts.entry((net, to)).or_default() += 1;
                }
                _ if nets.contains(net) => {
                    if became.get(net).is_some_and(|b| b.len() > 1) {
                        *left.entry(net).or_default() += 1;
                    }
                }
                _ => *left.entry(net).or_default() += 1,
            }
        }
        for ((from, to), n) in counts {
            out.lines.push(UpdateLine {
                kind: UpdateKind::Net,
                reference: to.into(),
                value: String::new(),
                footprint: String::new(),
                detail: format!("{n} tracks, vias and zones of {from}"),
            });
        }
        for (net, n) in left {
            out.warnings.push(format!("{n} tracks, vias and zones stay on {net}, whose pads went elsewhere. Run DRC"));
        }
        Ok(())
    }

    /// New parts stand in rows to the right of the board, sheet by sheet.
    fn lay_out(&self, mut added: Vec<(&Part, Sexpr)>, out: &mut BoardUpdate) {
        const GAP: f64 = 1.;
        let mm = |v: i64| v as f64 / 1e6;
        let mut board = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for t in self.items.iter().filter(|t| t.x0 <= t.x1 && t.prim_count > 0) {
            board = [board[0].min(mm(t.x0)), board[1].min(mm(t.y0)), board[2].max(mm(t.x1)), board[3].max(mm(t.y1))];
        }
        if board[0] > board[2] {
            board = [0., 0., 100., 100.];
        }
        added.sort_by(|a, b| {
            let key = |p: &Part| (p.sheet.clone(), crate::editors::library::natural(&p.reference));
            key(a.0).cmp(&key(b.0))
        });
        let grid = |v: f64| (v / 0.5).ceil() * 0.5;
        let left = grid(board[2] + 5.);
        let area: f64 = added.iter().map(|(_, f)| extent(f)).map(|b| (b[2] - b[0] + GAP) * (b[3] - b[1] + GAP)).sum();
        let width = (area * 1.5).sqrt().max(40.);
        let (mut x, mut y, mut tall, mut sheet) = (left, grid(board[1]), 0f64, None);
        for (part, mut fp) in added {
            let b = extent(&fp);
            let size = [b[2] - b[0], b[3] - b[1]];
            let next = sheet.is_some_and(|s| s != &part.sheet);
            if x > left && (next || x + size[0] > left + width) {
                (x, y, tall) = (left, grid(y + tall + if next { 4. * GAP } else { GAP }), 0.);
            }
            sheet = Some(&part.sheet);
            let at = [grid(x - b[0]), grid(y - b[1])];
            // It was made at the origin. Its dimensions, pictures and barcodes are in board coordinates.
            board_edits::shift(&mut fp, at);
            x = at[0] + b[2] + GAP;
            tall = tall.max(at[1] + b[3] - y);
            out.batch.made.push(out.batch.put.len());
            out.batch.put.push(fp);
        }
    }
}

/// A schematic as an update reads it: as it stands, with what is unsaved in any pane. What an agent changed in a
/// sheet nobody has open is only in the engine, so that is refused until it is saved or the sheet is open.
pub(super) struct Schematic {
    pub(super) tree: HierarchyTree,
    pub(super) files: Vec<(PathBuf, Sexpr)>,
    pub(super) netlist: Sexpr,
    /// Tells its contents from others.
    pub(super) mark: u64,
}

/// Refuses, by name, when an agent has changed one of these sheets while nobody has it open.
fn none_apart(files: &[PathBuf]) -> R<()> {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
    let apart = unsaved_apart().map_err(|e| format!("Cannot tell whether an agent has changed a sheet: {e}. Try again"))?;
    let apart: Vec<_> = apart.iter().map(|f| real(f)).collect();
    let mut missed: Vec<_> = files.iter().filter(|f| apart.contains(&real(f))).map(|f| f.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
    missed.sort();
    missed.dedup();
    if missed.is_empty() { Ok(()) } else { Err(format!("Save the schematic first. An agent changed {}", missed.join(", "))) }
}
/// The same for all sheets of the schematic beside this board.
pub(crate) fn sheets_ready(board: &Path) -> R<()> {
    let _turn = agents::person();
    let root = board.with_extension("kicad_sch");
    // One that cannot be read is for the check itself to tell.
    let tree = HierarchyTree::read(&root, &mut |file| sexpr::parse(&text_of(file)?).map_err(|e| e.to_string()));
    none_apart(&tree.map_or(vec![root], |t| t.unique_files()))
}

pub(super) fn schematic(root: &Path) -> R<Schematic> {
    use std::hash::{Hash, Hasher};
    // No agent changes a sheet between the tree, the sheets and the netlist.
    let _turn = agents::person();
    let mut mark = std::hash::DefaultHasher::new();
    let mut read: BTreeMap<PathBuf, Sexpr> = BTreeMap::new();
    let tree = HierarchyTree::read(root, &mut |file| {
        if let Some(known) = read.get(file) {
            return Ok(known.clone());
        }
        let text = text_of(file)?;
        (file, &text).hash(&mut mark);
        let sheet = sexpr::parse(&text).map_err(|e| format!("{}: {e}", file.display()))?;
        read.insert(file.to_owned(), sheet.clone());
        Ok(sheet)
    })?;
    // Of the sheets as they are now: an open one can have another that its file does not have yet.
    none_apart(&tree.unique_files())?;
    fs::read(root.with_extension("kicad_pro")).ok().hash(&mut mark);
    let mark = mark.finish();
    let files: Vec<_> = tree.unique_files().into_iter().filter_map(|f| read.remove_entry(&f)).collect();
    let paths: Vec<_> = files.iter().map(|f| f.0.clone()).collect();
    for node in &tree.nodes {
        if node.looped || !paths.contains(&node.file) {
            return Err(format!("Cannot update. Sheet '{}' is unavailable ({}).", node.name, node.variable_file));
        }
    }
    let live = ask_open(&paths, "SchExportNetlist", serde_json::json!({ "root": root, "mark": mark.to_string() })).transpose();
    let reply = live
        .unwrap_or_else(|| dispatch("sch.export_netlist", &serde_json::json!({ "schematic": root })))
        .map_err(|e| format!("Cannot read the schematic: {e}"))?;
    if let Some(e) = reply["error"].as_str() {
        return Err(format!("Cannot read the schematic: {e}"));
    }
    let text = reply["netlist"].as_str().ok_or("The engine gave no netlist")?;
    let netlist = checked_netlist(&tree, text)?;
    Ok(Schematic { tree, files, netlist, mark })
}

/// Both update directions must see the same sheet instances, including
/// repeated sheets. The netlist omits the top UUID from each timestamp path.
fn checked_netlist(tree: &HierarchyTree, text: &str) -> R<Sexpr> {
    let netlist = sexpr::parse(text).map_err(|e| e.to_string())?;
    let mut seen = BTreeMap::new();
    if let Some(design) = netlist.get("design") {
        for sheet in design.all("sheet") {
            let path = word(sheet, "tstamps");
            if !path.starts_with('/') {
                return Err("Cannot update. A netlist sheet has no instance path.".into());
            }
            *seen.entry(path.to_ascii_lowercase()).or_insert(0usize) += 1;
        }
    }
    for node in &tree.nodes {
        if let Some(count) = seen.get_mut(&node.netlist_path.to_ascii_lowercase())
            && *count > 0
        {
            *count -= 1;
            continue;
        }
        return Err(format!("Cannot update. Sheet '{}' ({}) is missing from the schematic or netlist.", node.name, node.file.display()));
    }
    if let Some((path, _)) = seen.iter().find(|(_, count)| **count > 0) {
        return Err(format!("Cannot update. The netlist has an extra sheet at {path}."));
    }
    Ok(netlist)
}

impl Document {
    /// What updating this board from its schematic, as that stands, would change.
    pub fn plan_update(&mut self, root: &Path, options: UpdateOptions) -> R<BoardUpdate> {
        let read = schematic(root)?;
        let _turn = self.turn()?;
        let plan = self.engine.plan_update(&read.netlist, read_sheets(&read), options)?;
        Ok(BoardUpdate { sheets: read.mark, ..plan })
    }

    /// What importing a standalone KiCad `.net` S-expression netlist file into this board
    /// (`pcbnew.EditorControl.importNetlist`) would change.
    pub fn plan_netlist_import(&mut self, netlist_path: &Path, options: UpdateOptions) -> R<BoardUpdate> {
        use std::hash::{Hash, Hasher};
        let text = std::fs::read_to_string(netlist_path)
            .map_err(|e| format!("Cannot read netlist {}: {e}", netlist_path.display()))?;
        let netlist = parse_kicad_netlist_text(&text)?;
        let mut mark = std::hash::DefaultHasher::new();
        (netlist_path, &text).hash(&mut mark);
        let _turn = self.turn()?;
        let plan = self.engine.plan_update(&netlist, Sheets::default(), options)?;
        Ok(BoardUpdate { sheets: mark.finish(), ..plan })
    }

    /// Carry out a plan as one step. Gives the ids of the new parts.
    pub fn update_board(&mut self, update: BoardUpdate) -> R<Vec<u64>> {
        if update.lines.is_empty() {
            return Err(MATCHES.into());
        }
        let adds = !update.batch.made.is_empty();
        let ids = self.mutate(Actor::Person, Step::Edit, |engine, id| {
            // A plan is carried out once.
            engine.commit_update(id, update.again())
        })?;
        Ok(if adds { ids } else { vec![] })
    }
}

impl BoardUpdate {
    /// True if this plan adds at least one new board group carrying a non-empty design-block `lib_id`.
    pub fn has_new_linked_groups(&self) -> bool {
        !self.added_groups.is_empty()
            && self.batch.put.iter().any(|n| {
                n.key() == "group"
                    && n.get("uuid").is_some_and(|u| {
                        self.added_groups
                            .iter()
                            .any(|a| a.eq_ignore_ascii_case(&u.arg(0)))
                    })
                    && n.get("lib_id")
                        .is_some_and(|l| !l.arg(0).trim().is_empty())
            })
    }

    fn again(&self) -> Self {
        Self {
            batch: Batch { put: self.batch.put.clone(), gone: self.batch.gone.clone(), made: self.batch.made.clone(), ..Batch::default() },
            revision: self.revision,
            ..Default::default()
        }
    }
}

#[cfg(test)]
#[path = "update_pcb_tests.rs"]
mod tests;

#[test]
#[ignore = "KICAD_TEST_FILE pointing to KiCad issue23403.kicad_sch"]
fn separate_project_roots_use_board_links_without_the_top_uuid() {
    let file = std::env::var_os("KICAD_TEST_FILE").unwrap();
    let sheets = read_sheets(&schematic(Path::new(&file)).unwrap());
    assert_eq!(sheets.drawn["C1"].units, ["/721e2e69-2870-4f3f-9d5a-3b28fa2c5f6b/6dcb05a7-9e4a-4970-ba31-6b35737319d7"]);
}

#[test]
fn parse_kicad_netlist_text_validates_and_preserves_multi_unit_and_flags() {
    // Structural refusals.
    assert!(parse_kicad_netlist_text("").is_err());
    assert!(parse_kicad_netlist_text("(kicad_pcb (version 20260206))").is_err());
    assert!(parse_kicad_netlist_text("(export (version \"E\") (components))").is_err());
    assert!(parse_kicad_netlist_text("(export (version \"E\") (nets))").is_err());
    assert!(parse_kicad_netlist_text("(export (version \"E\") (components) (nets))").is_err());
    // Duplicate `(components ...)` or `(nets ...)` sections refused.
    assert!(
        parse_kicad_netlist_text(
            "(export (components (comp (ref R1) (tstamp a))) (components (comp (ref R2) (tstamp b))) (nets (net (name A) (node (ref R1) (pin 1)))))"
        )
        .is_err()
    );
    assert!(
        parse_kicad_netlist_text(
            "(export (components (comp (ref R1) (tstamp a))) (nets) (nets (net (name A) (node (ref R1) (pin 1)))))"
        )
        .is_err()
    );
    // Multiple `(ref ...)` on one comp, duplicate component refs, missing pin, conflicting pin nets, zero nodes.
    assert!(
        parse_kicad_netlist_text(
            "(export (components (comp (ref R1) (ref R2))) (nets (net (name A) (node (ref R1) (pin 1)))))"
        )
        .is_err()
    );
    assert!(
        parse_kicad_netlist_text(
            "(export (components (comp (ref R1)) (comp (ref R1))) (nets (net (name A) (node (ref R1) (pin 1)))))"
        )
        .is_err()
    );
    assert!(
        parse_kicad_netlist_text(
            "(export (components (comp (ref R1))) (nets (net (name A) (node (ref R1)))))"
        )
        .is_err()
    );
    assert!(
        parse_kicad_netlist_text(
            "(export (components (comp (ref R1))) (nets (net (name A) (node (ref R1) (pin 1))) (net (name B) (node (ref R1) (pin 1)))))"
        )
        .is_err()
    );
    assert!(
        parse_kicad_netlist_text(
            "(export (components (comp (ref R1))) (nets (net (name A))))"
        )
        .is_err()
    );

    // Orphan-only, excluded-only, unnamed/no-code, code-0, unnamed code 1/2 conflict, and `R1`/`r1` collision refused.
    assert!(
        parse_kicad_netlist_text(
            "(export (components (comp (ref R1))) (nets (net (code 1) (name A) (node (ref X1) (pin 1)))))"
        )
        .is_err()
    );
    assert!(
        parse_kicad_netlist_text(
            "(export (components (comp (ref R1)) (comp (ref X1) (property (name exclude_from_board)))) (nets (net (code 1) (name A) (node (ref X1) (pin 1)))))"
        )
        .is_err()
    );
    assert!(
        parse_kicad_netlist_text(
            "(export (components (comp (ref R1))) (nets (net (node (ref R1) (pin 1)))))"
        )
        .is_err()
    );
    assert!(
        parse_kicad_netlist_text(
            "(export (components (comp (ref R1))) (nets (net (code 0) (name A) (node (ref R1) (pin 1)))))"
        )
        .is_err()
    );
    assert!(
        parse_kicad_netlist_text(
            "(export (components (comp (ref R1))) (nets (net (code 1) (name \"\") (node (ref R1) (pin 1))) (net (code 2) (name \"\") (node (ref R1) (pin 1)))))"
        )
        .is_err()
    );
    assert!(
        parse_kicad_netlist_text(
            "(export (components (comp (ref R1)) (comp (ref r1))) (nets (net (code 1) (name A) (node (ref R1) (pin 1)))))"
        )
        .is_err()
    );

    // KIID path normalization (`common/kiid.cpp:129-150,385-392`).
    assert_eq!(
        normalize_kiid_path("//4B3A1558///a/"),
        "/00000000-0000-0000-0000-00004b3a1558/00000000-0000-0000-0000-00000000000a"
    );
    assert_eq!(
        normalize_kiid_path("/AABBCCDD-1111-2222-3333-444455556666"),
        "/aabbccdd-1111-2222-3333-444455556666"
    );

    // Valid mixed netlist: `exclude_from_board` skipped, presence-based flags (even `(value "0")`),
    // multi-unit + KiCad 5 short `tstamp`, and orphan node for excluded component tolerated.
    let net_src = "\u{feff}(export (version \"E\")
        (components
            (comp (ref \"U1\")
                (value \"LM358\")
                (footprint \"Package_SO:SOIC-8\")
                (property (name \"dnp\") (value \"0\"))
                (property (name \"exclude_from_bom\"))
                (property (name \"exclude_from_sim\"))
                (sheetpath (names \"/Power/\") (tstamps \"/4B3A1558/\"))
                (tstamps \"AABBCCDD-1111-2222-3333-444455556666\" \"unit-b\"))
            (comp (ref \"X1\")
                (value \"TP\")
                (footprint \"TestPoint:TP\")
                (property (name \"exclude_from_board\"))
                (sheetpath (names \"/\") (tstamps \"/\"))
                (tstamps \"a\" \"b\"))
            (comp (ref \"R1\")
                (value \"10k\")
                (footprint \"Resistor_SMD:R_0603\")
                (property (name \"exclude_from_pos_files\"))
                (sheetpath (names \"/\") (tstamps \"/\"))
                (tstamp \"5A0B1C2D\")))
        (nets
            (net (code \"0\") (name \"IGNORED\")
                (node (ref \"R1\") (pin \"2\") (pintype \"passive\")))
            (net (code \"1\") (name \"\")
                (node (ref \"U1\") (pin \"8\") (pinfunction \"V+\") (pintype \"power_in\"))
                (node (ref \"X1\") (pin \"1\") (pintype \"passive\"))
                (node (ref \"R1\") (pin \"1\") (pintype \"passive\")))))";
    let parsed = parse_kicad_netlist_text(net_src).unwrap();
    let (parts, nodes) = read_netlist(&parsed, Path::new("/project")).unwrap();
    assert_eq!(parts.len(), 2, "exclude_from_board X1 must be skipped");
    assert_eq!(parts[0].reference, "U1");
    assert_eq!(
        parts[0].units,
        vec![
            "/00000000-0000-0000-0000-00004b3a1558/aabbccdd-1111-2222-3333-444455556666",
            "/00000000-0000-0000-0000-00004b3a1558/unit-b"
        ]
    );
    assert_eq!(
        parts[0].flags,
        vec![
            ("dnp", true),
            ("exclude_from_bom", true),
            ("exclude_from_sim", true),
            ("exclude_from_pos_files", false),
        ]
    );
    assert_eq!(parts[1].reference, "R1");
    assert_eq!(parts[1].units, vec!["/00000000-0000-0000-0000-00005a0b1c2d"]);
    assert_eq!(
        parts[1].flags,
        vec![
            ("dnp", false),
            ("exclude_from_bom", false),
            ("exclude_from_sim", false),
            ("exclude_from_pos_files", true),
        ]
    );
    assert_eq!(nodes[&("U1".into(), "8".into())].net, "N-000001");
    assert_eq!(nodes[&("R1".into(), "1".into())].net, "N-000001");
    assert!(!nodes.contains_key(&("R1".into(), "2".into())), "code 0 net must be skipped");

    // Multi-digit & leading-zero unnamed net codes (`kicad_netlist_reader.cpp:314`):
    // `"N-00000" + raw_code`, never colliding with explicit `N-000012`.
    let code_src = "(export
        (components (comp (ref R1)))
        (nets
            (net (code 12) (node (ref R1) (pin 1)))
            (net (code 012) (node (ref R1) (pin 2)))
            (net (code 13) (name \"N-000012\") (node (ref R1) (pin 3)))))";
    let code_parsed = parse_kicad_netlist_text(code_src).unwrap();
    let (_, code_nodes) = read_netlist(&code_parsed, Path::new("/project")).unwrap();
    assert_eq!(code_nodes[&("R1".into(), "1".into())].net, "N-0000012");
    assert_eq!(code_nodes[&("R1".into(), "2".into())].net, "N-00000012");
    assert_eq!(code_nodes[&("R1".into(), "3".into())].net, "N-000012");
    // Conflicting code 12 (`N-0000012`) vs explicit `N-000012` on the same pin must be refused.
    assert!(
        parse_kicad_netlist_text(
            "(export (components (comp (ref R1))) (nets (net (code 12) (node (ref R1) (pin 1))) (net (code 13) (name \"N-000012\") (node (ref R1) (pin 1)))))"
        )
        .is_err()
    );
}
