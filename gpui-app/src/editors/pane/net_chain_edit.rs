//! Net chains live on the root schematic, with terminal references from the project netlist.
use super::*;
use crate::editors::{
    schematic_review::PinNets,
    sexpr::{self, Sexpr, atom, list, quote},
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Create,
    Between,
    Rename,
    Remove,
    Replace,
}

type Pin = (String, String);
type Nets = BTreeMap<Pin, String>;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Question {
    pub(super) title: String,
    pub(super) choices: Vec<String>,
    action: Action,
    root: PathBuf,
    answers: Vec<String>,
}

fn terminal(pin: &Pin) -> String {
    format!("{}:{}", pin.0, pin.1)
}
fn named(chain: &Sexpr, side: &str) -> Result<Pin, String> {
    let end = chain.get(side).ok_or("Missing terminal pin")?;
    Ok((end.arg(0), end.arg(1)))
}
fn members(chain: &Sexpr) -> Vec<String> {
    chain
        .get("nets")
        .map(|n| n.items().iter().skip(1).map(Sexpr::text).collect())
        .unwrap_or_default()
}
fn valid(name: &str, chains: &[Sexpr]) -> Result<(), String> {
    if let Some(fault) = crate::editors::board_setup::sheets::chain_name_fault(name) {
        return Err(fault.into());
    }
    if chains.iter().any(|c| c.arg(0) == name) {
        return Err(format!("Net chain {name} already exists"));
    }
    Ok(())
}

// A two-terminal part can bridge two nets. A blocked symbol must never join them.
fn bridges(nets: &Nets, blocked: &BTreeSet<String>) -> BTreeMap<String, [String; 2]> {
    let mut pins: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for ((r, _), net) in nets {
        if !blocked.contains(r) {
            pins.entry(r.clone()).or_default().push(net.clone());
        }
    }
    pins.into_iter()
        .filter_map(|(r, n)| match &n[..] {
            [a, b] if a != b => Some((r, [a.clone(), b.clone()])),
            _ => None,
        })
        .collect()
}

fn route(
    start: &Pin,
    end: &Pin,
    nets: &Nets,
    edges: &BTreeMap<String, [String; 2]>,
) -> Result<Vec<String>, String> {
    if start == end {
        return Err("Choose two different pins".into());
    }
    let first = nets.get(start).ok_or("Unknown start pin")?;
    let last = nets.get(end).ok_or("Unknown end pin")?;
    let mut prior = BTreeMap::from([(first, first)]);
    let mut queue = VecDeque::from([first]);
    while let Some(net) = queue.pop_front() {
        if net == last {
            let mut n = net;
            let mut path = vec![n.clone()];
            while n != first {
                n = prior[n];
                path.push(n.clone());
            }
            path.reverse();
            return Ok(path);
        }
        for (part, [a, b]) in edges {
            if part == &start.0 || part == &end.0 {
                continue;
            }
            let next = if a == net {
                b
            } else if b == net {
                a
            } else {
                continue;
            };
            if !prior.contains_key(next) {
                prior.insert(next, net);
                queue.push_back(next);
            }
        }
    }
    Err("No net chain connects these pins".into())
}

fn set_path(
    chain: &mut Sexpr,
    start: &Pin,
    end: &Pin,
    path: &[String],
    others: &[Sexpr],
) -> Result<(), String> {
    for c in others {
        if members(c).iter().any(|n| path.contains(n)) {
            return Err(format!("A net already belongs to {}", c.arg(0)));
        }
    }
    for (side, pin) in [("from", start), ("to", end)] {
        chain.set(list(side, [quote(&pin.0), quote(&pin.1)]));
    }
    chain.set(list(
        "nets",
        path.iter()
            .filter(|s| !s.is_empty() && !s.starts_with("__SG_"))
            .map(|s| quote(s)),
    ));
    Ok(())
}

impl KicadBloodPane {
    pub(super) fn edit_chain(&mut self, action: Action) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Open a schematic first".into());
        }
        let root = self
            .hierarchy
            .tree
            .as_ref()
            .ok_or("Open a schematic first")?
            .root_file
            .clone();
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first".into());
        }
        let mut answers = Vec::new();
        let ids = sheet.tools.ordered();
        if action == Action::Between && ids.len() == 2 {
            let pins = sheet.doc.swappable()?;
            for id in ids {
                let pin = pins
                    .iter()
                    .find(|p| p.id == Some(id))
                    .ok_or("Select two symbol pins")?;
                answers.push(format!("{}:{}", pin.reference, pin.number));
            }
        } else if matches!(action, Action::Remove | Action::Rename) && ids.len() == 1 {
            let id = ids[0];
            let net = sheet
                .doc
                .properties(id)?
                .into_iter()
                .find(|p| p.0 == "Net")
                .map(|p| p.1)
                .or(sheet.doc.class_net(id)?);
            if let Some(net) = net {
                let text = self.schematic_root_net_chains_text()?;
                let doc = sexpr::parse(&text).map_err(|e| e.to_string())?;
                if let Some(chain) = doc.all("net_chain").find(|c| members(c).contains(&net)) {
                    answers.push(chain.arg(0));
                    if action == Action::Remove {
                        answers.push(net);
                    }
                }
            }
        }
        self.chain_step(Question {
            title: String::new(),
            choices: vec![],
            action,
            root,
            answers,
        })
    }
    pub(super) fn chain_answer(&mut self, mut q: Question, value: String) -> Result<(), String> {
        if !q.choices.is_empty() && !q.choices.contains(&value) {
            return Err("Choose an entry from the list".into());
        }
        q.answers.push(value);
        self.chain_step(q)
    }
    fn chain_step(&mut self, mut q: Question) -> Result<(), String> {
        use self::Action::*;
        let _turn = crate::engine::person_turn();
        if self.mode() != EditorMode::Schematic
            || self
                .hierarchy
                .tree
                .as_ref()
                .is_none_or(|t| t.root_file != q.root)
        {
            return Err("The schematic changed".into());
        }
        let root =
            sexpr::parse(&self.schematic_root_net_chains_text()?).map_err(|e| e.to_string())?;
        let mut chains: Vec<_> = root.all("net_chain").cloned().collect();
        let creating = matches!(q.action, Create | Between);
        let index = if creating {
            None
        } else if let Some(name) = q.answers.first() {
            Some(
                chains
                    .iter()
                    .position(|c| c.arg(0) == *name)
                    .ok_or("The chain changed")?,
            )
        } else {
            None
        };
        let netlist = self.sheet()?.doc.chain_netlist()?;
        let nets: Nets = PinNets::of(&netlist).by_part()
            .into_iter()
            .collect();
        let pins = || nets.keys().map(terminal).collect::<Vec<_>>();
        let pin = |name: &str| {
            nets.keys()
                .find(|p| terminal(p) == name)
                .cloned()
                .ok_or("The pin changed")
        };
        let next = match (q.action, q.answers.len()) {
            (Create | Between, 0) => Some(("First terminal pin", pins())),
            (Create | Between, 1) => Some((
                "Last terminal pin",
                pins().into_iter().filter(|p| p != &q.answers[0]).collect(),
            )),
            (_, 0) => Some(("Net chain", chains.iter().map(|c| c.arg(0)).collect())),
            (Create | Between, 2) | (Rename, 1) => Some(("Net chain name", vec![])),
            (Replace, 1) => Some(("Terminal to replace", vec!["from".into(), "to".into()])),
            (Replace, 2) => Some(("New terminal pin", pins())),
            (Remove, 1) => Some(("Net to remove", members(&chains[index.unwrap()]))),
            _ => None,
        };
        if let Some((title, choices)) = next {
            if choices.is_empty() && title != "Net chain name" {
                return Err(format!("No available choices for {title}"));
            }
            let default = if creating && q.answers.len() == 2 {
                format!("{}_{}", pin(&q.answers[0])?.0, pin(&q.answers[1])?.0)
            } else {
                String::new()
            };
            q.title = title.into();
            q.choices = choices;
            self.ask(Ask::Chain(q), default);
            return Ok(());
        }
        let sheets = self.sheets_now()?;
        let reference = |s: &Sexpr| {
            s.all("property")
                .find(|p| p.arg(0) == "Reference")
                .map(|p| p.arg(1))
                .unwrap_or_default()
        };
        let blocked = sheets
            .iter()
            .flat_map(|(_, s)| s.all("symbol"))
            .filter(|s| s.get("passthrough").is_some_and(|v| v.arg(0) == "block"))
            .map(reference)
            .collect();
        let edges = bridges(&nets, &blocked);
        let a = &q.answers;
        match q.action {
            Create | Between => {
                valid(&a[2], &chains)?;
                let (start, end) = (pin(&a[0])?, pin(&a[1])?);
                let path = route(&start, &end, &nets, &edges)?;
                let mut c = list("net_chain", [quote(&a[2])]);
                set_path(&mut c, &start, &end, &path, &chains)?;
                chains.push(c);
            }
            Rename => {
                let i = index.unwrap();
                if a[0] == a[1] {
                    return Ok(());
                }
                valid(&a[1], &chains)?;
                chains[i].items_mut()[1] = quote(&a[1]);
            }
            Replace => {
                let i = index.unwrap();
                let mut c = chains.remove(i);
                let mut start = named(&c, "from")?;
                let mut end = named(&c, "to")?;
                if a[1] == "from" {
                    start = pin(&a[2])?
                } else {
                    end = pin(&a[2])?
                }
                let path = route(&start, &end, &nets, &edges)?;
                set_path(&mut c, &start, &end, &path, &chains)?;
                chains.insert(i, c);
            }
            Remove => {
                let own = members(&chains[index.unwrap()]);
                if !own.contains(&a[1]) {
                    return Err("The chain changed".into());
                }
                let mut edits = BTreeMap::new();
                for (file, s) in sheets {
                    for symbol in s.all("symbol") {
                        if edges.get(&reference(symbol)).is_some_and(|pair| {
                            pair.contains(&a[1]) && pair.iter().all(|n| own.contains(n))
                        }) {
                            let mut edit = symbol.clone();
                            edit.set(list("passthrough", [atom("block")]));
                            edits
                                .entry(file.clone())
                                .or_insert_with(Vec::new)
                                .push(edit);
                        }
                    }
                }
                if edits.is_empty() {
                    return Err("No bridge symbol connects this net to the chain".into());
                }
                return self.on_sheets(&edits.keys().cloned().collect::<Vec<_>>(), |file, doc| {
                    doc.rewrite("Remove from net chain", &edits[file])
                });
            }
        }
        let section = list("net_chains", chains);
        let root = q.root.clone();
        self.on_sheets(&[q.root], |_, doc| {
            doc.put_sections("Edit net chains", std::slice::from_ref(&section))
        })?;
        // The class that the project has for the chain goes with its name.
        if q.action == Rename {
            crate::editors::board_setup::change_project(&root, |project| {
                crate::editors::board_setup::sheets::follow_chain(project, &a[0], Some(&a[1]));
                Ok(())
            })?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn net_chain_path_honors_blocked_bridges_and_cycles() {
        let p = |r: &str, n: &str| (r.to_owned(), n.to_owned());
        let (a, b) = (p("J1", "1"), p("J2", "1"));
        let nets = Nets::from([
            (a.clone(), "A".into()),
            (b.clone(), "B".into()),
            (p("R1", "1"), "A".into()),
            (p("R1", "2"), "B".into()),
        ]);
        assert_eq!(
            route(&a, &b, &nets, &bridges(&nets, &BTreeSet::new())).unwrap(),
            ["A", "B"]
        );
        assert!(
            route(
                &a,
                &b,
                &nets,
                &bridges(&nets, &BTreeSet::from(["R1".into()]))
            )
            .is_err()
        );
    }
    #[test]
    fn net_chain_edits_keep_class_and_color_and_reject_overlaps() {
        let mut c = sexpr::parse(r#"(net_chain "A" (net_class "Fast") (color 1 2 3 1))"#).unwrap();
        let pin = ("U1".into(), "1".into());
        let to = ("J2".into(), "2".into());
        let path = ["/data".into(), "__SG_3".into()];
        set_path(&mut c, &pin, &to, &path, &[]).unwrap();
        assert_eq!(members(&c), ["/data"]);
        assert!(c.get("color").is_some() && c.get("net_class").is_some());
        let other = c.clone();
        assert!(set_path(&mut c, &pin, &to, &path, &[other]).is_err());
        assert!(valid("bad name", &[]).is_err());
    }
}
