//! What KiCad's Net Navigator lists: every net and bus of the project, the sheets it is on, and what is on it there.
use super::sheet_nets::{Buses, Project, members, on, one_each, only_this_copy, with_aliases};
use super::*;
use crate::editors::schematic_hierarchy::HierarchyTree;
use crate::editors::schematic_review::{SheetConnectivity, transform_pin};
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
            OnNet::Pin { part, number, name } if name.is_empty() => format!("Symbol '{part}' pin '{number}'"),
            OnNet::Pin { part, number, name } => format!("Symbol '{part}' pin '{number}' ({})", net_shown(name)),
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

/// What the whole project says of its nets.
struct Listed<'a> {
    netlist: &'a Sexpr,
    of_pins: HashMap<(String, String), String>,
    letters: Letters,
}
/// One copy of a sheet as it is drawn, with the references it has there.
struct Drawn<'a> {
    tree: &'a Sexpr,
    /// The path of the copy, as in KiCad's files, and the names on it: `/power/`.
    here: &'a str,
    named: &'a str,
}
/// What is on each net of one copy, and the buses by what they are called in the project.
/// `above` has those of the sheet that this one is in, by the names of its pins.
/// `below` gets the ones that go into sheets on this one, by the sheet's UUID and the pin's name.
fn on_copy(all: &Listed, d: &Drawn, above: &HashMap<String, String>, below: &mut HashMap<(String, String), String>) -> R<BTreeMap<String, Vec<NetThing>>> {
    let sheet = SheetConnectivity::with_netlist(PathBuf::new(), String::new(), d.tree, Some(all.netlist))?;
    let mut project = Project::new(all.netlist, d.tree, Some(d.here));
    project.sheet = Some(d.named.to_owned());
    let ones = one_each(&sheet, Some(&project));
    let within = |name: &str| format!("{}/{name}", d.named.trim_end_matches('/'));
    let mut out: BTreeMap<String, Vec<NetThing>> = BTreeMap::new();
    // A net without a part's pin is not in the netlist. It goes by its label here.
    let mut own: HashMap<&str, (u8, String)> = HashMap::new();
    for (net, uuids) in &sheet.net_uuids {
        for uuid in uuids.iter().filter(|u| !ones.contains_key(u.as_str())) {
            let global = d.tree.all("global_label").any(|l| l.arg(0) == *net) || d.tree.all("symbol").any(|s| update_pcb::said(s, "Value") == *net);
            let name = if global { (0, net.clone()) } else if net.starts_with('/') { (2, within(&net[1..])) } else { (1, within(net)) };
            let at = own.entry(uuid).or_insert_with(|| name.clone());
            if name < *at {
                *at = name;
            }
        }
    }
    let net_of = |uuid: &str| ones.get(uuid).cloned().or_else(|| own.get(uuid).map(|o| o.1.clone()));
    let mut wires: Vec<(String, [(i64, i64); 2])> = vec![];
    for n in d.tree.all("wire") {
        let points: Vec<_> = n.get("pts").into_iter().flat_map(|p| p.all("xy")).filter_map(|p| Some(spot([p.num(0)?, p.num(1)?]))).collect();
        wires.extend(points.windows(2).map(|w| (word(n, "uuid"), [w[0], w[1]])));
        // A sheet with nothing but a wire of the net is listed, too.
        if let Some(net) = net_of(&word(n, "uuid")) {
            out.entry(net).or_default();
        }
    }
    let library = library(d.tree);
    let mut at_pins: HashMap<(i64, i64), String> = HashMap::new();
    for n in d.tree.all("symbol") {
        let (uuid, reference) = (word(n, "uuid"), update_pcb::said(n, "Reference"));
        let Some((kind, at)) = library.get(&n.get("lib_name").or_else(|| n.get("lib_id")).map(|l| l.arg(0)).unwrap_or_default()).zip(n.xy("at")) else { continue };
        let number = |key: &str| n.get(key).and_then(|v| v.arg(0).parse::<u32>().ok());
        let (unit, style) = (number("unit").unwrap_or(1), number("body_style").or_else(|| number("convert")).unwrap_or(1));
        let angle = n.get("at").and_then(|a| a.num(2)).unwrap_or(0.);
        let mirror = word(n, "mirror");
        let part = all.letters.write(reference.clone(), unit, kind);
        for p in kind.pins.iter().filter(|p| [0, unit].contains(&p.unit) && [0, style].contains(&p.style)) {
            let spot = spot(transform_pin(at, angle, mirror == "x", mirror == "y", p.at));
            let listed = || all.of_pins.get(&(reference.clone(), p.number.clone())).cloned();
            // The netlist leaves out power symbols.
            let Some(net) = (if reference.starts_with('#') { net_of(&uuid) } else { listed() }) else { continue };
            at_pins.insert(spot, net.clone());
            let other = n.all("pin").find(|own| own.arg(0) == p.number).map(|own| word(own, "alternate")).filter(|a| !a.is_empty());
            let name = Some(other.unwrap_or_else(|| p.name.clone())).filter(|n| n != "~").unwrap_or_default();
            let what = OnNet::Pin { part: part.clone(), number: p.number.clone(), name };
            out.entry(net).or_default().push(NetThing { what, uuid: uuid.clone() });
        }
    }
    let buses = Buses::read(d.tree);
    let aliases = d.tree.all("bus_alias").filter_map(|a| Some((a.arg(0), a.get("members")?.items().iter().skip(1).map(Sexpr::text).collect()))).collect();
    // A bus and every net in it by the UUIDs on it.
    let mut in_bus: HashMap<&str, Vec<String>> = HashMap::new();
    let hier: Vec<(String, String)> = d.tree.all("hierarchical_label").map(|l| (word(l, "uuid"), l.arg(0))).collect();
    let global: Vec<String> = d.tree.all("global_label").map(|l| l.arg(0)).collect();
    for (uuids, name) in &buses.named {
        let from = uuids.iter().find_map(|u| above.get(&hier.iter().find(|h| h.0 == *u)?.1));
        let called = from.cloned().unwrap_or_else(|| if global.contains(name) { name.clone() } else { within(name) });
        let nets = members(name, &aliases).into_iter().map(|net| {
            let drawn = sheet.net_uuids.get(&net).into_iter().flatten().filter(|u| !d.tree.all("sheet").any(|s| word(s, "uuid") == **u)).find_map(|u| ones.get(u.as_str()).cloned());
            drawn.or_else(|| project.meant(&net)).unwrap_or_else(|| within(&net))
        });
        let nets: Vec<String> = std::iter::once(called).chain(nets).collect();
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
        for n in d.tree.all(key) {
            let uuid = word(n, "uuid");
            add(nets_of(&uuid), OnNet::Label(kind, n.arg(0), n.xy("at").unwrap_or_default()), &uuid);
        }
    }
    for n in d.tree.all("sheet") {
        let (uuid, name) = (word(n, "uuid"), n.sheet_name().unwrap_or_default());
        for pin in n.all("pin") {
            let own = word(pin, "uuid");
            if let Some(bus) = in_bus.get(own.as_str()).and_then(|b| b.first()) {
                below.insert((uuid.clone(), pin.arg(0)), bus.clone());
            }
            add(nets_of(&own), OnNet::SheetPin { sheet: name.clone(), name: pin.arg(0) }, &uuid);
        }
    }
    let through = |p: (i64, i64)| wires.iter().find(|w| on(p, w.1)).map(|w| w.0.as_str());
    for n in d.tree.all("no_connect") {
        let at = n.xy("at").unwrap_or_default();
        let net = at_pins.get(&spot(at)).cloned().or_else(|| net_of(through(spot(at))?));
        add(net.into_iter().collect(), OnNet::NoConnect(at), &word(n, "uuid"));
    }
    for key in ["netclass_flag", "directive_label"] {
        for n in d.tree.all(key) {
            let at = n.xy("at").unwrap_or_default();
            let bus = || d.tree.all("bus").find(|b| {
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
    Ok(out)
}

/// The nets of `tree`, whose files read as in `sheets`, with what `netlist` calls them.
fn read(netlist: &Sexpr, tree: &HierarchyTree, sheets: &[(PathBuf, Sexpr)], project: &str, settings: &Value) -> R<NetTree> {
    let mut of_pins = HashMap::new();
    for net in netlist.get("nets").into_iter().flat_map(|n| n.all("net")) {
        of_pins.extend(net.all("node").map(|n| ((word(n, "ref"), word(n, "pin")), word(net, "name"))));
    }
    let all = Listed { netlist, of_pins, letters: Letters::of(settings) };
    let mut out = NetTree::new();
    // The names that buses have from the sheet above, by the copy that they go into.
    let mut above: HashMap<String, HashMap<String, String>> = HashMap::new();
    for node in tree.nodes.iter().filter(|n| !n.looped) {
        let Some((_, sheet)) = sheets.iter().find(|s| s.0 == node.file) else { continue };
        let (here, named) = (tree.kicad_instance_path(node), tree.name_path(&node.instance_path));
        let mut sheet = sheet.clone();
        only_this_copy(&mut sheet, project, Some(&here));
        let mut below = HashMap::new();
        let from = above.remove(&node.instance_path).unwrap_or_default();
        let found = on_copy(&all, &Drawn { tree: &sheet, here: &here, named: &named }, &from, &mut below)?;
        for ((uuid, pin), bus) in below {
            above.entry(format!("{}/{uuid}", node.instance_path.trim_end_matches('/'))).or_default().insert(pin, bus);
        }
        let name = tree.breadcrumbs(&node.instance_path).iter().map(|n| n.name.as_str()).collect::<Vec<_>>().join("/");
        for (net, things) in found.into_iter().filter(|f| !f.0.is_empty()) {
            out.entry(net).or_default().push(NetSheet { name: name.clone(), file: node.file.clone(), copy: node.instance_path.clone(), things });
        }
    }
    for on in out.values_mut() {
        on.sort_by(|a, b| a.name.cmp(&b.name));
    }
    Ok(out)
}

impl Document {
    /// Every net of the schematic that this sheet belongs to. `sheets` has the files of `tree` as they stand.
    pub fn net_tree(&mut self, tree: &HierarchyTree, sheets: Vec<(PathBuf, Sexpr)>) -> R<NetTree> {
        let _turn = self.turn()?;
        let (file, _, root) = review::sheet_now(self.engine.as_mut(), self.path.clone())?;
        let beside = sheets_beside(&file);
        let netlist = review::project_netlist(self.engine.as_mut(), &file, &root, &beside).ok_or("KiCad cannot make this schematic's netlist now")?;
        let settings: Value = fs::read(root.with_extension("kicad_pro")).ok().and_then(|b| jsonc::parse(&b).ok()).unwrap_or_default();
        let own = root.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let project = self.engine.shown_copy().map_or(own, |c| c.0);
        read(&netlist, tree, &with_aliases(sheets, &settings), &project, &settings)
    }
}

#[cfg(test)]
#[path = "net_tree_tests.rs"]
mod tests;
