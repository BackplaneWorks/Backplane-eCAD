//! What KiCad calls the nets and buses of a project (`eeschema/connectivity`: `conn_claims.cpp`, `conn_bindings.cpp`,
//! `conn_publish.cpp`). First the buses are joined over all sheets and each member gets a place, then the nets with
//! those places. Of everything that names a net the strongest counts. Nets with a part are named by the netlist.
use super::sheet_nets::{self, Buses, is_bus_syntax};
use super::update_pcb::said;
use crate::editors::{schematic_hierarchy::HierarchyTree, schematic_review::{PIN_NET, SheetConnectivity}, sexpr::Sexpr};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

type Aliases = HashMap<String, Vec<String>>;

/// How strongly something names a net, the strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rank {
    Global,
    GlobalPower,
    BusMember,
    LocalPower,
    Local,
    Hierarchical,
    SheetPin,
}

/// A name as it is in those of nets, where a "/" only stands between sheets.
fn in_net(name: &str) -> String {
    name.replace('/', "{slash}").replace(['\n', '\r'], "")
}
/// The text of a label that says what is in a bus is read without such marks, and the names in it have them again.
fn in_label(name: &str) -> String {
    name.replace("{slash}", "/")
}
fn members(bus: &str, aliases: &Aliases) -> Vec<String> {
    sheet_nets::members(&in_label(bus), aliases).iter().map(|m| in_net(m)).collect()
}
/// What goes before the names in a group, and all that is between its braces.
fn bus_group(bus: &str) -> Option<(String, String)> {
    let label = in_label(bus);
    let (prefix, inside) = sheet_nets::bus_group(&label)?;
    Some((in_net(&prefix), in_net(inside)))
}
/// The place of each net of `label` among those of `first` that it is.
fn aligned(first: &str, label: &str, aliases: &Aliases) -> HashMap<String, usize> {
    let first = in_label(first);
    let places: Vec<_> = sheet_nets::members(&first, aliases).into_iter().enumerate().map(|(k, m)| (m, k.to_string())).collect();
    let same = sheet_nets::align_bus_members(&first, &in_label(label), &places, aliases);
    same.into_iter().filter_map(|(m, k)| Some((in_net(&m), k.parse().ok()?))).collect()
}
/// What the names of nets on a copy begin with.
pub(super) fn sheet_path(tree: &HierarchyTree, instance: &str) -> String {
    let single = !tree.nodes.iter().any(|n| n.depth == 0 && n.instance_path != "/");
    tree.breadcrumbs(instance).iter().skip(usize::from(single)).fold("/".to_owned(), |path, n| path + &in_net(&n.name) + "/")
}

/// A pin of a sheet, as it is on the sheet above.
struct Port {
    sheet: String,
    name: String,
    /// The pin and the wire at it.
    ends: Vec<String>,
    output: bool,
}

/// One copy of a sheet, with what names its nets.
pub(super) struct SheetCopy {
    pub(super) named: String,
    depth: usize,
    pub(super) tree: Arc<Sexpr>,
    pub(super) sheet: SheetConnectivity,
    pub(super) buses: Buses,
    labels: HashMap<String, (Rank, String)>,
    /// The power symbols that name their net, with whether they do in the whole project.
    powers: HashMap<String, (String, bool)>,
    /// What is on more than one net: the sheets on it, and symbols that name none.
    frames: HashSet<String>,
    ports: Vec<Port>,
}
/// The copies by their instance path.
pub(super) type SheetCopies = HashMap<String, SheetCopy>;

impl SheetCopy {
    pub(super) fn new(named: String, depth: usize, tree: Arc<Sexpr>, sheet: SheetConnectivity) -> Self {
        let id = |n: &Sexpr| n.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
        let buses = Buses::read(&tree);
        let kinds = [("global_label", Rank::Global), ("label", Rank::Local), ("hierarchical_label", Rank::Hierarchical)];
        let labels = kinds.into_iter().flat_map(|(key, rank)| tree.all(key).map(move |l| (id(l), (rank, in_net(&l.arg(0)))))).collect();
        let on_net = |name: &str, uuid: &String| sheet.net_uuids.get(name).is_some_and(|on| on.contains(uuid));
        let power = |s: &Sexpr| Some((id(s), (said(s, "Value"), !is_local_power(&tree, s)?)));
        let powers: HashMap<_, _> = tree.all("symbol").filter_map(power).filter(|(uuid, (name, _))| on_net(name, uuid)).map(|(uuid, (name, all))| (uuid, (in_net(&name), all))).collect();
        let frames = tree.all("sheet").chain(tree.all("symbol")).map(id).filter(|u| !powers.contains_key(u)).collect();
        let at: HashMap<&String, &String> = buses.pins.iter().map(|(pin, wire)| (pin, wire)).collect();
        let port = |s: &Sexpr, p: &Sexpr| {
            let pin = id(p);
            let ends = at.get(&pin).map(|w| w.to_string());
            Port { sheet: id(s), name: in_net(&p.arg(0)), output: p.arg(1) == "output", ends: std::iter::once(pin).chain(ends).collect() }
        };
        let ports = tree.all("sheet").flat_map(|s| s.all("pin").map(move |p| (s, p))).map(|(s, p)| port(s, p)).collect();
        Self { named, depth, labels, powers, frames, ports, buses, sheet, tree }
    }
}

/// Whether a power symbol only names nets of its own sheet. `None` for any other symbol.
fn is_local_power(tree: &Sexpr, symbol: &Sexpr) -> Option<bool> {
    let library = tree.get("lib_symbols")?;
    let word = |key: &str| symbol.get(key).map(|n| n.arg(0)).filter(|n| !n.is_empty());
    let find = |name: &str| library.all("symbol").find(|s| s.arg(0) == name);
    let id = word("lib_id").unwrap_or_default();
    let mut name = word("lib_name").unwrap_or_else(|| id.clone());
    for _ in 0..16 {
        let kind = find(&name)?;
        if let Some(power) = kind.get("power") {
            return Some(power.arg(0) == "local");
        }
        let base = kind.get("extends")?.arg(0);
        let of = name.split_once(':').or(id.split_once(':')).map(|(library, _)| format!("{library}:{base}"));
        name = of.filter(|n| !base.contains(':') && find(n).is_some()).unwrap_or(base);
    }
    None
}

/// What an item says for the name of the net or bus that it is on.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Claim {
    rank: Rank,
    depth: usize,
    /// Pins of sheets that are outputs go first.
    no_output: bool,
    /// With the path of its sheet.
    full: String,
    /// The item, its copy, and which member it is, so that one of equals is always the same.
    source: (String, usize, usize),
    path: String,
    name: String,
}

impl Claim {
    /// The whole name of a bus with a number, which a group with a name has after that.
    fn numbered(&self, number: u32) -> String {
        // Before the brace that all its members are in.
        let brace = |g: (String, String)| self.name.trim_end().len().checked_sub(g.1.len() + 2).filter(|&at| self.name.as_bytes()[at] == b'{');
        match bus_group(&self.name).filter(|g| !g.0.is_empty()).and_then(brace) {
            Some(at) if number > 0 => format!("{}{}{}{}", self.path, &self.name[..at], suffix(number), &self.name[at..]),
            _ => format!("{}{}", self.full, suffix(number)),
        }
    }
}

/// KiCad's `SelectDriver`: the strongest, but of buses that are as strong one that has more in it.
fn driver<'a>(claims: impl Iterator<Item = &'a Claim> + Clone, aliases: &Aliases) -> Option<&'a Claim> {
    let mut best = claims.clone().min()?;
    let of = |c: &Claim| members(&c.name, aliases).into_iter().collect::<HashSet<_>>();
    while is_bus_syntax(&best.name) {
        let own = of(best);
        let wider = |c: &&Claim| (c.rank, c.depth) == (best.rank, best.depth) && is_bus_syntax(&c.name) && of(c).len() > own.len() && of(c).is_superset(&own);
        let Some(next) = claims.clone().filter(wider).min() else { break };
        best = next;
    }
    Some(best)
}

#[derive(Default)]
struct Joined(Vec<usize>);
impl Joined {
    fn add(&mut self) -> usize {
        self.0.push(self.0.len());
        self.0.len() - 1
    }
    fn root(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }
    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        self.0[a.max(b)] = a.min(b);
    }
}

/// Where a net or bus comes among others: by its first item on a sheet, or else by a name, or a place in a bus.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Place<'a> {
    Item(usize, &'a str),
    Name(u8, usize, &'a str),
    Slot(usize),
}

fn suffix(number: u32) -> String {
    if number == 0 { String::new() } else { format!("_{number}") }
}

/// KiCad's `AssignNames`. Different nets can come to the same name. The one with the strongest label keeps it, and the
/// others get the first number that is free. Those in `known` have theirs already. `write` makes a name with a number.
fn numbered<'a, T: Copy + Eq + std::hash::Hash>(
    of: Vec<(T, String)>,
    what: impl Fn(&T) -> (&'a Claim, Place<'a>),
    known: &HashMap<T, String>,
    occupied: &mut HashSet<String>,
    write: impl Fn(&T, &str, u32) -> String,
) -> HashMap<T, (u32, String)> {
    let mut alike: BTreeMap<String, Vec<T>> = BTreeMap::new();
    for (one, name) in of {
        alike.entry(name).or_default().push(one);
    }
    let taken: HashSet<&String> = known.values().collect();
    occupied.extend(known.values().cloned());
    let mut out = HashMap::new();
    let mut rest = vec![];
    for (name, all) in &alike {
        let mut free: Vec<T> = all.iter().filter(|one| !known.contains_key(one)).copied().collect();
        if !taken.contains(name) {
            // Pins of sheets are no labels: of those the first goes first.
            let order = |one: &T| {
                let (claim, place) = what(one);
                let label = (claim.rank != Rank::SheetPin).then_some(claim);
                (label.is_none(), label, place)
            };
            let Some(first) = (0..free.len()).min_by_key(|&i| order(&free[i])) else { continue };
            let first = free.remove(first);
            let name = write(&first, name, 0);
            occupied.insert(name.clone());
            out.insert(first, (0, name));
        }
        rest.extend(free.into_iter().map(|one| (one, name)));
    }
    rest.sort_by_key(|r| what(&r.0).1);
    for (one, name) in rest {
        let (number, name) = (1..).map(|n| (n, write(&one, name, n))).find(|n| !occupied.contains(&n.1)).unwrap();
        occupied.insert(name.clone());
        out.insert(one, (number, name));
    }
    out
}

/// Where a name joins what has it.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Scope {
    Project,
    Sheet(usize),
    /// Into a copy of a sheet, by a pin and a hierarchical label.
    Port(usize),
}

/// A bus as it is drawn on one copy of a sheet.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct BusNames {
    /// The label that says what is in it, of the whole project, and that with its path.
    pub(super) schema: String,
    pub(super) called: String,
    /// The nets of the whole bus in their order, and after them those that only a label on this sheet has.
    pub(super) nets: Vec<String>,
}

/// The names on one copy of a sheet.
#[derive(Clone, Debug, Default)]
pub(super) struct SheetNames {
    /// By what a net is called on the sheet, also of members of a bus that have no wire.
    pub(super) nets: HashMap<String, String>,
    /// By their place in `Buses::named`.
    pub(super) buses: HashMap<usize, BusNames>,
}

impl SheetNames {
    /// The one net of each item by UUID. A sheet has any of those that its pins are on.
    pub(super) fn of_items<'a>(&self, sheet: &'a SheetConnectivity) -> HashMap<&'a str, String> {
        let nets = sheet.net_uuids.iter().filter_map(|(net, on)| Some((self.nets.get(net)?, on)));
        nets.flat_map(|(name, on)| on.iter().map(move |uuid| (uuid.as_str(), name.clone()))).collect()
    }
}

/// A member of a bus.
struct Slot {
    node: usize,
    claim: Claim,
    /// Its name without the bus's, and the bus.
    local: String,
    bus: usize,
}

/// A bus on one sheet: the copy, its place in `Buses::named` unless it is a label or pin alone, its node, and what
/// names it.
struct Drawn {
    copy: usize,
    at: Option<usize>,
    node: usize,
    /// With the copy that a pin leads to or a hierarchical label is in.
    claims: Vec<(Claim, Option<usize>)>,
}

/// The names on every copy, by its instance path. `listed` are the nets of the netlist.
pub(super) fn names(copies: &SheetCopies, aliases: &Aliases, listed: &HashSet<&str>) -> HashMap<String, SheetNames> {
    let mut order: Vec<&String> = copies.keys().collect();
    order.sort();
    let at: HashMap<&str, usize> = order.iter().enumerate().map(|(i, p)| (p.as_str(), i)).collect();
    let mut joined = Joined::default();
    let mut scopes: HashMap<(Scope, String), usize> = HashMap::new();
    let mut nets: Vec<(usize, &str, usize)> = vec![];
    let mut known: Vec<(usize, &str)> = vec![];
    let mut items: Vec<(usize, Place)> = vec![];
    let mut own_names: Vec<(usize, &str, String)> = vec![];
    let mut claims: Vec<(usize, Claim)> = vec![];
    let mut buses: Vec<Drawn> = vec![];
    // The names that something on a net of the sheet has. A pin's bus only leads to those.
    let mut said: HashSet<(usize, String)> = HashSet::new();

    for (c, path) in order.iter().enumerate() {
        let copy = &copies[*path];
        let claim = |rank: Rank, name: &str, uuid: &str, output: bool| {
            let everywhere = matches!(rank, Rank::Global | Rank::GlobalPower);
            let path = if everywhere { "" } else { copy.named.as_str() };
            Claim {
                rank,
                // The root is one sheet deep, so that what counts everywhere goes before it.
                depth: if everywhere { 0 } else { copy.depth + 1 },
                no_output: !output,
                full: format!("{path}{name}"),
                source: (uuid.to_owned(), c, 0),
                path: path.to_owned(),
                name: name.to_owned(),
            }
        };
        // What names the net or bus with these items, and where each leads.
        let on = |uuids: &HashSet<&str>, bus: bool| {
            let mut out: Vec<(Claim, Option<usize>)> = vec![];
            for uuid in uuids {
                if let Some((rank, name)) = copy.labels.get(*uuid) {
                    out.push((claim(*rank, name, uuid, false), (*rank == Rank::Hierarchical).then_some(c)));
                }
                if let Some((name, global)) = copy.powers.get(*uuid) {
                    out.push((claim(if *global { Rank::GlobalPower } else { Rank::LocalPower }, name, uuid, false), None));
                }
            }
            for port in copy.ports.iter().filter(|p| p.ends.iter().any(|u| uuids.contains(u.as_str()))) {
                let into = at.get(format!("{}/{}", path.trim_end_matches('/'), port.sheet).as_str()).copied();
                out.push((claim(Rank::SheetPin, &port.name, &port.ends[0], port.output), into));
            }
            out.retain(|(c, _)| !c.name.is_empty() && is_bus_syntax(&c.name) == bus);
            out
        };
        let mut lead = |node: usize, found: &[(Claim, Option<usize>)], joined: &mut Joined| {
            for (claim, into) in found {
                let mut to = vec![];
                if claim.path.is_empty() {
                    to.push(Scope::Project);
                }
                if claim.rank != Rank::SheetPin {
                    to.push(Scope::Sheet(c));
                    said.insert((c, claim.name.clone()));
                }
                to.extend(into.map(Scope::Port));
                for scope in to {
                    let place = *scopes.entry((scope, claim.name.clone())).or_insert_with(|| joined.add());
                    joined.join(node, place);
                }
            }
        };
        let mut in_buses: HashSet<&str> = HashSet::new();
        for (i, (uuids, _)) in copy.buses.named.iter().enumerate() {
            let node = joined.add();
            let uuids: HashSet<&str> = uuids.iter().map(String::as_str).collect();
            let found = on(&uuids, true);
            items.extend(uuids.iter().min().map(|u| (node, Place::Item(c, u))));
            in_buses.extend(uuids);
            lead(node, &found, &mut joined);
            buses.push(Drawn { copy: c, at: Some(i), node, claims: found });
        }
        let mut of_item: HashMap<&str, usize> = HashMap::new();
        for (net, uuids) in copy.sheet.net_uuids.iter().filter(|n| !n.0.is_empty()) {
            // A sheet and a part are on as many nets as they have pins.
            let uuids: HashSet<&str> = uuids.iter().map(String::as_str).filter(|u| !copy.frames.contains(*u)).collect();
            let node = joined.add();
            let found = on(&uuids, false);
            let as_bus = if found.is_empty() { on(&uuids, true) } else { vec![] };
            if let Some(first) = as_bus.iter().map(|b| &b.0).min() {
                // The label of a bus, which is no net.
                own_names.push((c, net, first.full.clone()));
                if !uuids.iter().any(|u| in_buses.contains(u)) {
                    items.extend(uuids.iter().min().map(|u| (node, Place::Item(c, u))));
                    lead(node, &as_bus, &mut joined);
                    buses.push(Drawn { copy: c, at: None, node, claims: as_bus });
                }
                continue;
            }
            nets.push((c, net, node));
            items.extend(uuids.iter().min().map(|u| (node, Place::Item(c, u))));
            if let Some(net) = net.strip_prefix(PIN_NET).filter(|n| listed.contains(n)) {
                known.push((node, net));
            }
            for uuid in uuids {
                let other = *of_item.entry(uuid).or_insert(node);
                joined.join(node, other);
            }
            lead(node, &found, &mut joined);
            claims.extend(found.into_iter().map(|f| (node, f.0)));
        }
    }

    // The buses over all sheets, by the first node of each.
    let mut whole: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, bus) in buses.iter().enumerate().filter(|b| !b.1.claims.is_empty()) {
        whole.entry(joined.root(bus.node)).or_default().push(i);
    }
    let mut slots: Vec<Slot> = vec![];
    let mut leads: Vec<(usize, Claim)> = vec![];
    // The places of the members that each bus on a sheet has beside those of the whole.
    let mut own: HashMap<usize, Vec<(String, usize)>> = HashMap::new();
    let mut of_whole: Vec<std::ops::Range<usize>> = vec![];
    let mut which: HashMap<usize, usize> = HashMap::new();
    for (&root, on) in &whole {
        let all = || on.iter().flat_map(|&i| buses[i].claims.iter().map(move |c| (i, c)));
        let Some(first) = driver(all().map(|c| &c.1.0), aliases).cloned() else { continue };
        let bus = leads.len();
        let slot = |owner: &Claim, k: usize, name: &str, joined: &mut Joined| {
            let local = bus_group(&owner.name).filter(|g| !g.0.is_empty()).and_then(|g| Some(name.strip_prefix(&g.0)?.strip_prefix('.')?.to_owned()));
            Slot {
                node: joined.add(),
                claim: Claim {
                    rank: Rank::BusMember,
                    depth: owner.depth,
                    no_output: true,
                    full: format!("{}{name}", owner.path),
                    source: (owner.source.0.clone(), owner.source.1, k),
                    path: owner.path.clone(),
                    name: name.to_owned(),
                },
                local: local.unwrap_or_else(|| name.to_owned()),
                bus,
            }
        };
        let start = slots.len();
        for (k, name) in members(&first.name, aliases).iter().enumerate() {
            let new = slot(&first, k, name, &mut joined);
            slots.push(new);
        }
        of_whole.push(start..slots.len());
        // The label in the sheet that a pin leads to.
        let mut answers: HashMap<(usize, &str), &Claim> = HashMap::new();
        for (_, (c, _)) in all().filter(|c| c.1.0.rank == Rank::Hierarchical) {
            let best = answers.entry((c.source.1, &c.name)).or_insert(c);
            *best = c.min(*best);
        }
        for (i, (source, into)) in all() {
            let c = buses[i].copy;
            let pin = source.rank == Rank::SheetPin;
            let answer = into.filter(|_| pin).and_then(|to| answers.get(&(to, source.name.as_str())).copied());
            // A pin only names what is in its bus when nothing beside it does.
            let names = !pin || driver(buses[i].claims.iter().map(|c| &c.0), aliases) == Some(source);
            if !names && answer.is_none() {
                continue;
            }
            let same = aligned(&first.name, &source.name, aliases);
            let mut join = |copy: usize, name: &str, node: usize, only_said: bool, joined: &mut Joined| {
                if !only_said || said.contains(&(copy, name.to_owned())) {
                    let place = *scopes.entry((Scope::Sheet(copy), name.to_owned())).or_insert_with(|| joined.add());
                    joined.join(node, place);
                }
            };
            for (k, name) in members(&source.name, aliases).into_iter().enumerate() {
                let place = match same.get(&name) {
                    Some(k) => slots[start + k].node,
                    None => {
                        let new = slot(answer.unwrap_or(source), k, &name, &mut joined);
                        let node = new.node;
                        slots.push(new);
                        if let Some(answer) = answer {
                            join(answer.source.1, &name, node, false, &mut joined);
                        }
                        node
                    }
                };
                if names {
                    join(c, &name, place, pin, &mut joined);
                    own.entry(i).or_default().push((name, place));
                }
            }
        }
        which.extend(on.iter().map(|&i| (i, bus)));
        leads.push((root, first));
    }

    // Which comes first of nets or buses that are otherwise alike: by the first of their items, or else of their names.
    let mut first_of: HashMap<usize, Place> = HashMap::new();
    let scoped = scopes.iter().map(|((scope, name), node)| (*node, match scope {
        Scope::Sheet(c) => Place::Name(0, *c, name),
        Scope::Project => Place::Name(1, 0, name),
        Scope::Port(c) => Place::Name(2, *c, name),
    }));
    for (node, at) in items.into_iter().chain(scoped) {
        let first = first_of.entry(joined.root(node)).or_insert_with(|| at.clone());
        *first = at.min(first.clone());
    }
    let place = |root: &usize| first_of.get(root).cloned().unwrap_or(Place::Slot(*root));

    // Of buses alike one has the name, and the others are numbered: vectors by what is before their range.
    let mut occupied: HashSet<String> = HashSet::new();
    let alike = leads.iter().enumerate().map(|(i, (_, first))| match (bus_group(&first.name), first.name.rfind('[')) {
        (None, Some(range)) => (i, format!("{}{}[]", first.path, &first.name[..range])),
        _ => (i, first.full.clone()),
    });
    let numbers = numbered(alike.collect(), |i| (&leads[*i].1, place(&leads[*i].0)), &HashMap::new(), &mut occupied, |i, _, number| leads[*i].1.numbered(number));
    let numbers: Vec<u32> = (0..leads.len()).map(|i| numbers[&i].0).collect();

    let mut names_of: HashMap<usize, String> = HashMap::new();
    for (node, net) in known {
        let name = names_of.entry(joined.root(node)).or_insert_with(|| net.to_owned());
        if net < name.as_str() {
            *name = net.to_owned();
        }
    }
    let mut on_net: HashMap<usize, (Vec<Claim>, Vec<usize>)> = HashMap::new();
    for (node, claim) in claims {
        on_net.entry(joined.root(node)).or_default().0.push(claim);
    }
    for (i, slot) in slots.iter().enumerate() {
        on_net.entry(joined.root(slot.node)).or_default().1.push(i);
    }
    let mut best_of: HashMap<usize, Claim> = HashMap::new();
    let mut alike: Vec<(usize, String)> = vec![];
    for (root, (claims, places)) in on_net {
        let best = claims.iter().chain(places.iter().map(|&i| &slots[i].claim)).min().unwrap();
        let same = |s: &&Slot| s.claim.rank == best.rank && s.claim.depth == best.depth && s.claim.full == best.full;
        // A group with a name takes its number into those of its members.
        let group = |s: &Slot| bus_group(&leads[s.bus].1.name).map(|g| (if g.0.is_empty() { 0 } else { numbers[s.bus] }, g.0));
        let named = places.iter().map(|&i| &slots[i]).filter(same).min_by_key(|s| (group(s).map_or(0, |g| g.0), &s.claim.source));
        let name = match named.and_then(|s| Some((s, group(s)?))) {
            Some((slot, (_, prefix))) if prefix.is_empty() => format!("{}{}", slot.claim.path, slot.local),
            Some((slot, (number, prefix))) => format!("{}{prefix}{}.{}", slot.claim.path, suffix(number), slot.local),
            None => best.full.clone(),
        };
        alike.push((root, name));
        best_of.insert(root, best.clone());
    }
    let named = numbered(alike, |root| (&best_of[root], place(root)), &names_of, &mut occupied, |_, name, number| format!("{name}{}", suffix(number)));
    names_of.extend(named.into_iter().map(|(root, (_, name))| (root, name)));

    let mut out: HashMap<String, SheetNames> = order.iter().map(|p| (p.to_string(), SheetNames::default())).collect();
    let within = |c: usize, name: &str| format!("{}/{}", copies[order[c]].named.trim_end_matches('/'), name.trim_start_matches('/'));
    for (c, net, node) in nets {
        let name = names_of.get(&joined.root(node)).cloned().unwrap_or_else(|| within(c, net.trim_start_matches(PIN_NET)));
        out.get_mut(order[c]).unwrap().nets.insert(net.to_owned(), name);
    }
    for (c, net, name) in own_names {
        out.get_mut(order[c]).unwrap().nets.insert(net.to_owned(), name);
    }
    for (i, bus) in buses.iter().enumerate() {
        let sheet = out.get_mut(order[bus.copy]).unwrap();
        let Some(&whole) = which.get(&i) else {
            // Lines with the label of one net.
            if let Some((at, name)) = bus.at.map(|at| (at, &copies[order[bus.copy]].buses.named[at].1)) {
                let called = sheet.nets.get(name).cloned().unwrap_or_else(|| within(bus.copy, name));
                sheet.buses.insert(at, BusNames { schema: name.clone(), nets: vec![called.clone()], called });
            }
            continue;
        };
        let mut nets: Vec<String> = vec![];
        let of_bus = slots[of_whole[whole].clone()].iter().map(|s| s.node);
        for node in of_bus.chain(own.get(&i).into_iter().flatten().map(|o| o.1)) {
            let name = &names_of[&joined.root(node)];
            if !nets.contains(name) {
                nets.push(name.clone());
            }
        }
        for (name, node) in own.remove(&i).unwrap_or_default() {
            sheet.nets.entry(name).or_insert_with(|| names_of[&joined.root(node)].clone());
        }
        if let Some(at) = bus.at {
            let first = &leads[whole].1;
            sheet.buses.insert(at, BusNames { schema: first.name.clone(), called: first.numbered(numbers[whole]), nets });
        }
    }
    out
}

/// A name that the netlist has given to a net of another name is not given to a second one.
#[cfg(test)]
#[test]
fn a_name_that_is_taken_gets_a_number() {
    let claim = Claim { rank: Rank::Local, depth: 1, no_output: true, full: String::new(), source: Default::default(), path: String::new(), name: String::new() };
    let of = |known: &[(usize, &str)]| {
        let nets = ["B10", "B10", "B10_1"].into_iter().enumerate().map(|(i, n)| (i, n.to_owned())).collect();
        let known = known.iter().map(|k| (k.0, k.1.to_owned())).collect();
        let out = numbered(nets, |i| (&claim, Place::Slot(*i)), &known, &mut HashSet::new(), |_, name, number| format!("{name}{}", suffix(number)));
        [0, 1, 2].map(|i| known.get(&i).or(out.get(&i).map(|n| &n.1)).unwrap().clone())
    };
    assert_eq!(of(&[]), ["B10", "B10_2", "B10_1"]);
    assert_eq!(of(&[(0, "B10")]), ["B10", "B10_2", "B10_1"]);
    assert_eq!(of(&[(0, "B10_1")]), ["B10_1", "B10", "B10_1_1"]);
}

/// A group has its number before the brace that its members are in, whatever is around that.
#[cfg(test)]
#[test]
fn a_group_is_numbered_before_its_brace() {
    let of = |name: &str| Claim { rank: Rank::Local, depth: 1, no_output: true, full: format!("/S/{name}"), source: Default::default(), path: "/S/".into(), name: name.into() }.numbered(2);
    for (name, want) in [
        ("USB{DP DM}", "USB_2{DP DM}"),
        ("USB{DP DM} ", "USB_2{DP DM} "),
        ("USB{\u{b5} DM}  ", "USB_2{\u{b5} DM}  "),
        ("A{slash}B{\u{b5} DM}  ", "A{slash}B_2{\u{b5} DM}  "),
        ("USB{ DP DM } ", "USB_2{ DP DM } "),
        ("USB{A{slash}B DM}", "USB_2{A{slash}B DM}"),
        ("{DP DM}", "{DP DM}_2"),
        ("D[0..1]", "D[0..1]_2"),
    ] {
        assert_eq!(of(name), format!("/S/{want}"));
    }
}
