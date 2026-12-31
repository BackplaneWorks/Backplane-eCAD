//! What KiCad's Net Navigator lists: every net and bus of the project, the sheets it is on, and what is on it there.
use super::net_names::{self, SheetCopies, SheetCopy, SheetNames};
use super::sheet_nets::{on, only_this_copy, with_aliases};
use super::*;
use std::collections::HashSet;
use crate::editors::schematic_hierarchy::HierarchyTree;
use crate::editors::schematic_review::{PinNets, SheetConnectivity, transform_pin};
use crate::editors::sexpr::Sexpr;

type At = [f64; 2];

#[derive(Clone, Debug, PartialEq)]
pub enum OnNet {
    /// The part as this copy of the sheet has it, with its unit.
    Pin { part: String, number: String, name: String },
    SheetPin { sheet: String, name: String },
    /// Its kind, what it says and where.
    Label(&'static str, String, At),
    NoConnect(At),
}
impl OnNet {
    /// Whether both are the same pin of a part or a sheet, whatever that is called now.
    pub fn same_place(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Pin { number, .. }, Self::Pin { number: other, .. }) => number == other,
            (Self::SheetPin { name, .. }, Self::SheetPin { name: other, .. }) => name == other,
            _ => false,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct NetThing {
    pub what: OnNet,
    /// The item on the sheet that it is, or belongs to.
    pub uuid: String,
}
impl NetThing {
    /// As KiCad's list has it. `length` writes one in the unit on show.
    pub fn row(&self, length: impl Fn(f64) -> String) -> String {
        let place = |at: &At| format!("({}, {})", length(at[0]), length(at[1]));
        match &self.what {
            OnNet::Pin { part, number, name } if name.is_empty() => format!("Symbol '{part}' pin '{}'", net_shown(number)),
            OnNet::Pin { part, number, name } => format!("Symbol '{part}' pin '{}' ({})", net_shown(number), net_shown(name)),
            OnNet::SheetPin { sheet, name } => format!("Sheet '{sheet}' pin '{}'", net_shown(name)),
            OnNet::Label(kind, text, at) => format!("{kind} '{}' at {}", net_shown(text), place(at)),
            OnNet::NoConnect(at) => format!("No-Connect at {}", place(at)),
        }
    }
}
/// One copy of a sheet, with what is on a net there. It can be wires alone.
#[derive(Clone, Debug, PartialEq)]
pub struct NetSheet {
    /// The names of the sheets down to it.
    pub name: String,
    pub file: PathBuf,
    /// Its place in the hierarchy.
    pub copy: String,
    pub things: Vec<NetThing>,
}
pub type NetTree = BTreeMap<String, Vec<NetSheet>>;

/// A pin of a symbol in the library that a sheet carries.
struct Pin {
    unit: u32,
    style: u32,
    number: String,
    name: String,
    at: At,
}
#[derive(Default)]
struct Kind {
    pins: Vec<Pin>,
    units: u32,
    names: HashMap<u32, String>,
    alone: bool,
}
fn library(tree: &Sexpr) -> HashMap<String, Kind> {
    let said = |n: &Sexpr, key: &str| n.get(key).map(|n| n.arg(0)).unwrap_or_default();
    let read = |n: &Sexpr| {
        let mut kind = Kind::default();
        for part in n.all("symbol") {
            let name = part.arg(0);
            let mut ends = name.rsplit('_').map(|s| s.parse::<u32>().unwrap_or(0));
            let (style, unit) = (ends.next().unwrap_or(0), ends.next().unwrap_or(0));
            kind.units = kind.units.max(unit);
            if let Some(own) = part.get("unit_name").map(|n| n.arg(0)).filter(|n| !n.is_empty()) {
                kind.names.insert(unit, own);
            }
            kind.pins.extend(part.all("pin").filter_map(|p| Some(Pin { unit, style, number: said(p, "number"), name: said(p, "name"), at: p.xy("at")? })));
        }
        kind
    };
    let all = || tree.get("lib_symbols").into_iter().flat_map(|l| l.all("symbol"));
    all().map(|n| (n.arg(0), read(n))).collect()
}

/// How a project writes the units of a part: what goes before the letter, and the first one.
#[derive(Clone, Copy)]
struct Letters(Option<char>, char);
impl Letters {
    fn of(settings: &Value) -> Self {
        let code = |key: &str| settings["schematic"][key].as_u64().and_then(|n| u32::try_from(n).ok()).and_then(char::from_u32);
        Self(code("subpart_id_separator").filter(|c| *c != '\0'), code("subpart_first_id").unwrap_or('A'))
    }
    fn write(self, reference: String, unit: u32, kind: &Kind) -> String {
        if kind.units < 2 {
            return reference;
        }
        let letter = match kind.names.get(&unit) {
            Some(own) => own.clone(),
            None if self.1.is_ascii_digit() => unit.to_string(),
            None if self.1.is_ascii_lowercase() => unit_letter(unit).to_lowercase(),
            None => unit_letter(unit),
        };
        format!("{reference}{}{letter}", self.0.map(String::from).unwrap_or_default())
    }
}

/// To the nanometre, as ends that meet are equal.
fn spot(at: At) -> (i64, i64) {
    let nm = |v: f64| (v * 1e6).round() as i64;
    (nm(at[0]), nm(at[1]))
}
fn word(n: &Sexpr, key: &str) -> String {
    n.get(key).map(|n| n.arg(0)).unwrap_or_default()
}

/// What the whole project says of its parts.
struct Listed {
    of_pins: PinNets,
    letters: Letters,
}
/// What is on each net and bus of one copy, by what they are called in the project.
fn on_copy(all: &Listed, path: &str, copy: &SheetCopy, names: &SheetNames) -> BTreeMap<String, Vec<NetThing>> {
    let (tree, buses) = (&*copy.tree, &copy.buses);
    let mut out: BTreeMap<String, Vec<NetThing>> = BTreeMap::new();
    let ones = names.of_items(&copy.sheet);
    let net_of = |uuid: &str| ones.get(uuid).cloned();
    let mut wires: Vec<(String, [(i64, i64); 2])> = vec![];
    for n in tree.all("wire") {
        let points: Vec<_> = n.get("pts").into_iter().flat_map(|p| p.all("xy")).filter_map(|p| Some(spot([p.num(0)?, p.num(1)?]))).collect();
        wires.extend(points.windows(2).map(|w| (word(n, "uuid"), [w[0], w[1]])));
        // A sheet with nothing but a wire of the net is listed, too.
        if let Some(net) = net_of(&word(n, "uuid")) {
            out.entry(net).or_default();
        }
    }
    let library = library(tree);
    let mut at_pins: HashMap<(i64, i64), String> = HashMap::new();
    for n in tree.all("symbol") {
        let (uuid, reference) = (word(n, "uuid"), update_pcb::said(n, "Reference"));
        let Some((kind, at)) = library.get(&n.get("lib_name").or_else(|| n.get("lib_id")).map(|l| l.arg(0)).unwrap_or_default()).zip(n.xy("at")) else { continue };
        let number = |key: &str| n.get(key).and_then(|v| v.arg(0).parse::<u32>().ok());
        let (unit, style) = (number("unit").unwrap_or(1), number("body_style").or_else(|| number("convert")).unwrap_or(1));
        let angle = n.get("at").and_then(|a| a.num(2)).unwrap_or(0.);
        let mirror = word(n, "mirror");
        let part = all.letters.write(reference.clone(), unit, kind);
        for p in kind.pins.iter().filter(|p| [0, unit].contains(&p.unit) && [0, style].contains(&p.style)) {
            let spot = spot(transform_pin(at, angle, mirror == "x", mirror == "y", p.at));
            let listed = || all.of_pins.get(Some(path), &uuid, &reference, &p.number).cloned();
            // The netlist leaves out power symbols.
            let Some(net) = (if reference.starts_with('#') { net_of(&uuid) } else { listed() }) else { continue };
            at_pins.insert(spot, net.clone());
            let other = n.all("pin").find(|own| own.arg(0) == p.number).map(|own| word(own, "alternate")).filter(|a| !a.is_empty());
            let name = Some(other.unwrap_or_else(|| p.name.clone())).filter(|n| n != "~").unwrap_or_default();
            let what = OnNet::Pin { part: part.clone(), number: p.number.clone(), name };
            out.entry(net).or_default().push(NetThing { what, uuid: uuid.clone() });
        }
    }
    // A bus and every net in it by the UUIDs on it.
    let mut in_bus: HashMap<&str, Vec<String>> = HashMap::new();
    for (i, (uuids, _)) in buses.named.iter().enumerate() {
        let Some(bus) = names.buses.get(&i) else { continue };
        let mut nets = vec![bus.called.clone()];
        nets.extend(bus.nets.iter().filter(|n| **n != bus.called).cloned());
        in_bus.extend(uuids.iter().map(|u| (u.as_str(), nets.clone())));
    }
    let entries: HashMap<&str, &str> = buses.pins.iter().map(|(pin, wire)| (pin.as_str(), wire.as_str())).collect();
    let nets_of = |uuid: &str| -> Vec<String> {
        let through = || entries.get(uuid).and_then(|w| net_of(w));
        in_bus.get(uuid).cloned().unwrap_or_else(|| net_of(uuid).or_else(through).into_iter().collect())
    };
    let mut add = |nets: Vec<String>, what: OnNet, uuid: &str| {
        for net in nets {
            out.entry(net).or_default().push(NetThing { what: what.clone(), uuid: uuid.to_owned() });
        }
    };
    for (key, kind) in [("label", "Label"), ("global_label", "Global label"), ("hierarchical_label", "Hierarchical label")] {
        for n in tree.all(key) {
            let uuid = word(n, "uuid");
            add(nets_of(&uuid), OnNet::Label(kind, n.arg(0), n.xy("at").unwrap_or_default()), &uuid);
        }
    }
    for n in tree.all("sheet") {
        let (uuid, name) = (word(n, "uuid"), n.sheet_name().unwrap_or_default());
        for pin in n.all("pin") {
            let own = word(pin, "uuid");
            add(nets_of(&own), OnNet::SheetPin { sheet: name.clone(), name: pin.arg(0) }, &uuid);
        }
    }
    let through = |p: (i64, i64)| wires.iter().find(|w| on(p, w.1)).map(|w| w.0.as_str());
    for n in tree.all("no_connect") {
        let at = n.xy("at").unwrap_or_default();
        let net = at_pins.get(&spot(at)).cloned().or_else(|| net_of(through(spot(at))?));
        add(net.into_iter().collect(), OnNet::NoConnect(at), &word(n, "uuid"));
    }
    for key in ["netclass_flag", "directive_label"] {
        for n in tree.all(key) {
            let at = n.xy("at").unwrap_or_default();
            let bus = || tree.all("bus").find(|b| {
                let points: Vec<_> = b.get("pts").into_iter().flat_map(|p| p.all("xy")).filter_map(|p| Some(spot([p.num(0)?, p.num(1)?]))).collect();
                points.windows(2).any(|w| on(spot(at), [w[0], w[1]]))
            });
            let nets = match through(spot(at)) {
                Some(wire) => net_of(wire).into_iter().collect(),
                None => bus().map(|b| nets_of(&word(b, "uuid"))).unwrap_or_default(),
            };
            add(nets, OnNet::Label("Netclass label", n.arg(0), at), &word(n, "uuid"));
        }
    }
    out
}

fn aliases_of(sheet: &Sexpr) -> HashMap<String, Vec<String>> {
    let members = |a: &Sexpr| Some(a.get("members")?.items().iter().skip(1).map(Sexpr::text).collect());
    sheet.all("bus_alias").filter_map(|a| Some((a.arg(0), members(a)?))).collect()
}

/// The nets of `tree`, whose files read as in `sheets`, with what `netlist` calls them.
fn read(netlist: &Sexpr, tree: &HierarchyTree, sheets: &[(PathBuf, Sexpr)], project: &str, settings: &Value) -> R<NetTree> {
    let mut listed = HashSet::new();
    for net in netlist.get("nets").into_iter().flat_map(|n| n.all("net")) {
        listed.insert(word(net, "name"));
    }
    let listed = listed.iter().map(String::as_str).collect();
    let all = Listed { of_pins: PinNets::of(netlist), letters: Letters::of(settings) };
    // All of them first, as a name can come from any sheet.
    let mut copies = SheetCopies::new();
    for node in tree.nodes.iter().filter(|n| !n.looped) {
        let Some((_, sheet)) = sheets.iter().find(|s| s.0 == node.file) else { continue };
        let mut sheet = sheet.clone();
        only_this_copy(&mut sheet, project, Some(&tree.kicad_instance_path(node)));
        let wired = SheetConnectivity::with_pin_nets(PathBuf::new(), String::new(), &sheet, Some(&tree.kicad_instance_path(node)), Some(&all.of_pins))?;
        copies.insert(node.instance_path.clone(), SheetCopy::new(net_names::sheet_path(tree, &node.instance_path), node.depth, std::sync::Arc::new(sheet), wired));
    }
    let aliases = sheets.iter().flat_map(|s| aliases_of(&s.1)).collect();
    let names = net_names::names(&copies, &aliases, &listed);
    let mut out = NetTree::new();
    for node in tree.nodes.iter().filter(|n| !n.looped) {
        let Some((copy, names)) = copies.get(&node.instance_path).zip(names.get(&node.instance_path)) else { continue };
        let name = tree.breadcrumbs(&node.instance_path).iter().map(|n| n.name.as_str()).collect::<Vec<_>>().join("/");
        for (net, things) in on_copy(&all, &tree.kicad_instance_path(node), copy, names).into_iter().filter(|f| !f.0.is_empty()) {
            out.entry(net).or_default().push(NetSheet { name: name.clone(), file: node.file.clone(), copy: node.instance_path.clone(), things });
        }
    }
    for on in out.values_mut() {
        on.sort_by(|a, b| a.name.cmp(&b.name));
    }
    Ok(out)
}

/// The files that a list was made from, each with a number for what was in it.
pub type SheetMarks = Vec<(PathBuf, u64)>;

impl NetsReader {
    /// Every net of the project, whose sheets are those of `tree`, on another thread. The documents are only held
    /// for as long as it takes to write out their text. `None` for the nets when all is as it was `before`, and
    /// for all of it when a sheet changed meanwhile.
    pub fn read_tree(mut self, tree: &HierarchyTree, before: &SheetMarks) -> R<Option<(SheetMarks, Option<NetTree>)>> {
        use std::hash::{Hash, Hasher};
        #[cfg(test)]
        {
            use std::sync::atomic::Ordering::SeqCst;
            if sheet_nets::FAIL_TREE.fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok() {
                return Err("made to fail".into());
            }
        }
        super::library()?;
        let doc = &mut self.doc;
        let (key, file, beside, own) = {
            let _turn = agents::background();
            if doc.current()? != doc.rev {
                return Ok(None);
            }
            let (key, file, beside) = doc.nets_key();
            (key, file, beside, decode_snapshot(doc.written_out()?)?)
        };
        let real = |p: &Path| agents::canonical_path(p).unwrap_or_else(|_| p.to_owned());
        let here = real(&file);
        let (mut texts, mut open) = (vec![], vec![]);
        for path in tree.unique_files() {
            let at = real(&path);
            let text = if at == here {
                own.clone()
            } else if let Some(sheet) = beside.iter().find(|s| s.path == at) {
                let text = decode_snapshot(sheet.origin.text()?)?;
                open.push((sheet, text.clone()));
                text
            } else {
                fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?
            };
            texts.push((path, text));
        }
        let project = tree.root_file.with_extension("kicad_pro");
        let settings = fs::read(&project).ok();
        let mark = |of: &[u8]| {
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            of.hash(&mut hash);
            hash.finish()
        };
        let mut marks: SheetMarks = texts.iter().map(|(p, t)| (p.clone(), mark(t.as_bytes()))).collect();
        marks.push((project.clone(), mark(settings.as_deref().unwrap_or_default())));
        let nets = if marks == *before {
            None
        } else {
            let own = fill::Copy::open(own.as_bytes())?;
            let (mut read_as, mut copies) = (vec![], vec![]);
            for (sheet, text) in open {
                let copy = fill::Copy::open(text.as_bytes())?;
                read_as.push(OpenSheet { path: sheet.path.clone(), origin: sheet.origin.clone(), revision: sheet.revision, read_as: Some(copy.handle()) });
                copies.push(copy);
            }
            let live = std::mem::replace(&mut doc.h, own.handle());
            let netlist = review::sheet_now(doc, file).map(|(file, _, root)| (review::project_netlist(doc, &file, &root, &read_as), root));
            doc.h = live;
            let (netlist, root) = netlist?;
            let netlist = netlist.ok_or("KiCad cannot make this schematic's netlist now")?;
            let settings: Value = settings.as_ref().and_then(|s| jsonc::parse(s).ok()).unwrap_or_default();
            let sheets = texts.into_iter().map(|(p, t)| Ok((p.clone(), sexpr::parse(&t).map_err(|e| format!("{}: {e:?}", p.display()))?))).collect::<R<Vec<_>>>()?;
            let name = root.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let name = doc.shown_copy().map_or(name, |c| c.0);
            Some(read(&netlist, tree, &with_aliases(sheets, &settings), &name, &settings)?)
        };
        let _turn = agents::background();
        let same = doc.current()? == doc.rev && doc.nets_key().0 == key && fs::read(&project).ok() == settings;
        Ok(same.then_some((marks, nets)))
    }
}

#[cfg(test)]
#[path = "net_tree_tests.rs"]
mod tests;
