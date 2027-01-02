//! Via stitching areas on a board: what an edit of one, or of its vias, comes to. The vias are worked
//! out by Blood as KiCad does (`stitch.update`); here they are kept in step with what is moved, turned,
//! copied, deleted and poured. The area itself is in `editors/stitching.rs`.
use super::board_edits::{self, Batch, identity};
use super::*;
use crate::editors::library::uuid;
use crate::editors::sexpr::{Sexpr, list, num, quote};
use crate::editors::stitching::{self, Area};
use crate::editors::tools::Mirror;
use serde_json::{Value, json};
use std::collections::HashSet;

type Key = (u64, u64);

/// What a via has too, and an area says for all of them.
const OF_THE_AREA: [&str; 5] = ["Kind", "X", "Y", "Net", "Locked"];

/// An area to be worked out once more.
#[derive(Clone, Debug)]
pub struct Again {
    /// How it is to be, when it is not as the board has it. Then it is one of these.
    node: Option<Sexpr>,
    uuid: String,
    /// Vias whose places are left free.
    exclude: Vec<String>,
    clear: bool,
    /// Only what the area says changes.
    alone: bool,
    /// The person ends up holding it.
    held: bool,
}
impl Again {
    fn of(uuid: &str) -> Self {
        Self { node: None, uuid: uuid.to_owned(), exclude: vec![], clear: false, alone: false, held: false }
    }
    fn with(uuid: &str, node: Sexpr) -> Self {
        Self { node: Some(node), held: true, ..Self::of(uuid) }
    }
}
/// An edit that areas have a part in.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub before: Vec<Again>,
    /// What is left of it for everything else, and whether what it makes is to be held.
    pub rest: Option<Edit>,
    pub after: Vec<Again>,
    /// Tuning patterns that are worked out again, after everything else.
    pub tunings: Vec<tuning::Retune>,
    /// What it pastes may have areas in it, which are not known yet.
    pub pasted: bool,
}
/// An area of the board, for its form.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub id: u64,
    pub uuid: String,
    pub area: Area,
    pub locked: bool,
    /// Whether it leaves some places out.
    pub left_out: bool,
}

/// The heading of tuning patterns.
pub const TUNING: &str = "Tuning patterns";

/// Anything on the board that is made from what it says, for the list of them.
#[derive(Clone, Debug, PartialEq)]
pub struct Generator {
    pub id: u64,
    /// The things to choose for it: itself, or what it consists of where it is no item of its own.
    pub ids: Vec<u64>,
    /// "Via stitching", as a heading.
    pub sort: &'static str,
    pub said: String,
}

struct Found {
    id: u64,
    uuid: String,
    node: Sexpr,
    vias: HashSet<Key>,
}

/// How large the inside of a ring is.
pub(super) fn extent(v: &[XY]) -> f64 {
    (0..v.len()).map(|i| { let (a, b) = (v[i], v[(i + 1) % v.len()]); a[0] * b[1] - b[0] * a[1] }).sum::<f64>().abs() / 2.
}

impl Doc {
    fn has_areas(&self) -> bool {
        self.kind == KB_DOC_BOARD && self.items.iter().any(|t| t.kind == KB_ITEM_STITCHING)
    }
    fn areas(&self) -> R<Vec<Found>> {
        let all = self.items.iter().zip(&self.ids).filter(|(t, _)| t.kind == KB_ITEM_STITCHING && t.parent == KB_NONE);
        all.map(|(t, id)| {
            let node = self.expression(*t)?;
            Ok(Found { id: *id, uuid: identity(&node).ok_or("The area has no UUID")?.arg(0), vias: via_stacks::members(&node).into_iter().collect(), node })
        }).collect()
    }
    fn vias_of(&self, a: &Found) -> Vec<u64> {
        a.vias.iter().filter_map(|k| self.stable.get(k).copied()).filter(|id| self.index.contains_key(id)).collect()
    }
    /// All of the areas, for their list and their forms.
    pub(super) fn stitchings(&self) -> R<Vec<Placed>> {
        if !self.has_areas() {
            return Ok(vec![]);
        }
        let all = self.areas()?.into_iter().filter_map(|a| {
            Some(Placed { id: a.id, uuid: a.uuid, area: Area::read(&a.node)?, locked: a.node.get("locked").is_some_and(|l| l.arg(0) != "no"), left_out: stitching::left_out(&a.node) })
        });
        Ok(all.collect())
    }
    /// All that is generated: stitching areas, microvia stacks and tuning patterns.
    pub(super) fn generators(&mut self) -> R<Vec<Generator>> {
        if self.kind != KB_DOC_BOARD {
            return Ok(vec![]);
        }
        let whole = crate::editors::sexpr::parse(&decode_snapshot(self.render()?)?).map_err(|e| e.to_string())?;
        let mut out = vec![];
        for n in whole.all("generated") {
            let Some(key) = identity(n).and_then(|u| uuid_words(&u.arg(0))) else { continue };
            let word = |k: &str| n.get(k).map(|v| v.arg(0)).unwrap_or_default();
            let ids: Vec<u64> = via_stacks::members(n).iter().filter_map(|k| self.stable.get(k).copied()).filter(|id| self.index.contains_key(id)).collect();
            let net = |doc: &Self| ids.iter().find_map(|id| doc.get(*id).ok().and_then(|t| doc.text_at(t.net_off, t.net_len).ok()).filter(|n| !n.is_empty()).map(str::to_owned)).unwrap_or_default();
            let locked = if n.get("locked").is_some_and(|l| l.arg(0) != "no") { ", locked" } else { "" };
            let vias = |n: usize| if n == 1 { "1 via".to_owned() } else { format!("{n} vias") };
            let (sort, said) = match word("type").as_str() {
                stitching::TYPE => {
                    let Some(a) = Area::read(n) else { continue };
                    let how = if a.guard { format!("along {}", super::super::net_shown(&a.guarded)) } else { a.pattern.name().to_lowercase() };
                    ("Via stitching", format!("{}, {how}, {} mm apart, {}{locked}", super::super::net_shown(&a.net), num(a.pitch).text(), vias(ids.len())))
                }
                crate::editors::via_stacks::TYPE => {
                    let n = ids.iter().filter(|id| self.get(**id).is_ok_and(|t| t.kind == KB_ITEM_VIA)).count();
                    ("Microvia stacks", format!("{}, {}{locked}", super::super::net_shown(&net(self)), vias(n)))
                }
                "tuning_pattern" => (TUNING, format!("{}, {}{locked}", super::super::net_shown(&net(self)), word("tuning_mode").replace('_', " "))),
                _ => continue,
            };
            let id = self.stable.get(&key).copied().unwrap_or(0);
            let own = word("type") == stitching::TYPE;
            out.push(Generator { id, ids: if own { vec![id] } else { ids }, sort, said });
        }
        out.sort_by(|a, b| a.sort.cmp(b.sort).then_with(|| crate::editors::library::natural(&a.said).cmp(&crate::editors::library::natural(&b.said))));
        Ok(out)
    }
    /// The area that a via belongs to.
    pub(super) fn stitched_by(&self, id: u64) -> R<Option<u64>> {
        if !self.has_areas() {
            return Ok(None);
        }
        let t = self.get(id)?;
        Ok(self.areas()?.into_iter().find(|a| a.vias.contains(&(t.uuid_hi, t.uuid_lo))).map(|a| a.id))
    }
    /// The area around a point and how large it is, the smallest when there are several. Its outline alone is drawn.
    pub(super) fn area_at(&self, at: XY) -> R<Option<(u64, f64)>> {
        if !self.has_areas() {
            return Ok(None);
        }
        let inside = |v: &[XY]| (0..v.len()).filter(|&i| {
            let (a, b) = (v[i], v[(i + 1) % v.len()]);
            (a[1] > at[1]) != (b[1] > at[1]) && at[0] < (b[0] - a[0]) * (at[1] - a[1]) / (b[1] - a[1]) + a[0]
        }).count() % 2 == 1;
        let all = self.stitchings()?.into_iter().filter(|p| inside(&p.area.outline)).map(|p| (p.id, extent(&p.area.outline)));
        Ok(all.min_by(|a, b| a.1.total_cmp(&b.1)))
    }

    /// What an edit comes to where areas have a part in it. `None` where they have none.
    pub(super) fn stitch_plan(&self, edit: &Edit) -> R<Option<Plan>> {
        if self.kind != KB_DOC_BOARD {
            return Ok(None);
        }
        if let Edit::Stitching { area, was, .. } = edit {
            area.check()?;
            self.has_net(&area.net).then_some(()).ok_or_else(|| format!("The board has no net {}", area.net))?;
            if area.guard && (!self.has_net(&area.guarded) || area.guarded == area.net) {
                return Err("Choose another net of the board for the vias to go along".into());
            }
            let node = match was {
                Some(was) => {
                    let old = self.areas()?.into_iter().find(|a| a.uuid.eq_ignore_ascii_case(was)).ok_or("The stitching area is gone")?;
                    area.node(&old.uuid, Some(&old.node))
                }
                None => {
                    let new = area.node(&uuid().text(), None);
                    footprint_format::holds(&new, "kicad_pcb", self.file_version()?)?;
                    new
                }
            };
            return Ok(Some(Plan { after: vec![Again::with(&identity(&node).ok_or("The area has no UUID")?.arg(0), node)], ..Plan::default() }));
        }
        if let Some((tunings, rest)) = self.tune_plan(edit)? {
            let plan = match rest {
                Some(rest) => self.stitch_plan(&rest)?.unwrap_or_else(|| Plan { rest: Some(rest), ..Plan::default() }),
                None => Plan::default(),
            };
            return Ok(Some(Plan { tunings, ..plan }));
        }
        let paste = matches!(edit, Edit::Paste { text, .. } if text.contains(stitching::TYPE));
        if paste {
            return Ok(Some(Plan { rest: Some(edit.clone()), pasted: true, ..Plan::default() }));
        }
        if !self.has_areas() {
            return Ok(None);
        }
        let areas = self.areas()?;
        let ids: HashSet<u64> = self.groups.leaves(&crate::editors::shared::touches(edit).0).into_iter().chain(crate::editors::shared::touches(edit).0).collect();
        let key = |id: &u64| self.get(*id).ok().map(|t| (t.uuid_hi, t.uuid_lo));
        let keys: HashSet<Key> = ids.iter().filter_map(key).collect();
        let (whole, some): (Vec<&Found>, Vec<&Found>) = areas.iter().filter(|a| ids.contains(&a.id) || a.vias.iter().any(|v| keys.contains(v))).partition(|a| ids.contains(&a.id));
        if whole.is_empty() && some.is_empty() {
            return Ok(None);
        }
        let own: HashSet<u64> = whole.iter().map(|a| a.id).collect();
        let held: HashSet<u64> = whole.iter().flat_map(|a| self.vias_of(a)).collect();
        // The other items: without the areas, and with their vias or without them.
        let others = |all: &[u64], vias: bool| {
            let all = if own.is_empty() { all.to_vec() } else { self.groups.leaves(all) };
            let mut out: Vec<u64> = all.into_iter().filter(|id| !own.contains(id) && !held.contains(id)).collect();
            if vias {
                let mut more: Vec<u64> = held.iter().copied().collect();
                more.sort_unstable();
                out.extend(more);
            }
            out
        };
        let left = |ids: Vec<u64>, edit: &dyn Fn(Vec<u64>) -> Edit| (!ids.is_empty()).then(|| edit(ids));
        let gone = |to: &dyn Fn(XY) -> XY| whole.iter().map(|a| {
            let mut n = a.node.clone();
            stitching::moved(&mut n, to);
            Again::with(&a.uuid, n)
        }).collect::<Vec<_>>();
        let touched = || some.iter().map(|a| Again::of(&a.uuid));
        let copper = self.copper();
        let over = |mut all: Vec<Again>| {
            for n in all.iter_mut().filter_map(|a| a.node.as_mut()) {
                if let Some(l) = n.get_mut("layer") {
                    *l = list("layer", [quote(&board_edits::other_side(&l.arg(0), copper))]);
                }
            }
            all
        };
        let with = |after: Vec<Again>, rest: Option<Edit>| Plan { after: after.into_iter().chain(touched()).collect(), rest, ..Plan::default() };
        // An area that is moved keeps its vias where its grid has them. When it is turned they are turned with it, and
        // the grid follows the first of them.
        Ok(Some(match edit {
            Edit::Move { ids, delta } | Edit::Drag { ids, delta } | Edit::DragFree { ids, delta } => {
                let after = gone(&|p| [p[0] + delta[0], p[1] + delta[1]]);
                with(after, left(others(ids, false), &|ids| match edit {
                    Edit::Move { .. } => Edit::Move { ids, delta: *delta },
                    Edit::Drag { .. } => Edit::Drag { ids, delta: *delta },
                    _ => Edit::DragFree { ids, delta: *delta },
                }))
            }
            Edit::Rotate { ids, center, degrees } => with(gone(&board_edits::rotate_ccw(*center, *degrees)), left(others(ids, true), &|ids| Edit::Rotate { ids, center: *center, degrees: *degrees })),
            Edit::Flip { ids, center, mirror } => {
                let after = gone(&|p| if *mirror == Mirror::Vertical { [p[0], 2. * center[1] - p[1]] } else { [2. * center[0] - p[0], p[1]] });
                with(over(after), left(others(ids, true), &|ids| Edit::Flip { ids, center: *center, mirror: *mirror }))
            }
            Edit::Mirrored { ids, center, mirror } => {
                let axis = mirrored::Axis::through(*center, *mirror);
                with(gone(&|p| axis.point(p)), left(others(ids, true), &|ids| Edit::Mirrored { ids, center: *center, mirror: *mirror }))
            }
            Edit::MirroredAbout { ids, from, to } => {
                let axis = mirrored::Axis::between(*from, *to)?;
                with(gone(&|p| axis.point(p)), left(others(ids, true), &|ids| Edit::MirroredAbout { ids, from: *from, to: *to }))
            }
            // A copy of a stitching via is a via like any other.
            Edit::Duplicate { ids, delta, numbers } => {
                let after = gone(&|p| [p[0] + delta[0], p[1] + delta[1]]).into_iter().filter_map(copied).collect();
                Plan { after, rest: left(others(ids, false), &|ids| Edit::Duplicate { ids, delta: *delta, numbers: numbers.clone() }), ..Plan::default() }
            }
            Edit::Arrange { moves, copies, renumber } => {
                let mut after = vec![];
                for (all, copy) in [(moves, false), (copies, true)] {
                    for (id, place) in all {
                        let Some(a) = whole.iter().find(|a| a.id == *id) else { continue };
                        let mut n = a.node.clone();
                        stitching::moved(&mut n, &arrange::moved(place));
                        let again = Again::with(&a.uuid, n);
                        after.extend(if copy { copied(again) } else { Some(again) });
                    }
                }
                let rest = |all: &[(u64, crate::editors::tools::Place)]| all.iter().filter(|m| !own.contains(&m.0) && !held.contains(&m.0)).copied().collect::<Vec<_>>();
                let (moves, copies) = (rest(moves), rest(copies));
                let rest = (!moves.is_empty() || !copies.is_empty()).then(|| Edit::Arrange { moves, copies, renumber: *renumber });
                with(after, rest)
            }
            Edit::Delete { ids } => {
                // The areas go with their vias. Another area leaves the places of those that are deleted free.
                let before = some.iter().map(|a| Again { exclude: self.members_among(&a.node, &keys), alone: true, ..Again::of(&a.uuid) }).collect();
                let mut all = ids.clone();
                all.extend(held.iter().copied().filter(|id| !ids.contains(id)));
                Plan { before, rest: Some(Edit::Delete { ids: all }), ..Plan::default() }
            }
            Edit::LeaveOut { .. } => {
                let after = some.iter().map(|a| Again { exclude: self.members_among(&a.node, &keys), ..Again::of(&a.uuid) }).collect();
                Plan { after, ..Plan::default() }
            }
            Edit::GiveBack { .. } => {
                let after = whole.iter().filter(|a| stitching::left_out(&a.node)).map(|a| Again { clear: true, held: true, ..Again::of(&a.uuid) }).collect();
                Plan { after, ..Plan::default() }
            }
            Edit::Rebuild { ids } => {
                let after = whole.iter().map(|a| Again { held: true, ..Again::of(&a.uuid) }).collect();
                let ids: Vec<u64> = ids.iter().copied().filter(|id| !own.contains(id)).collect();
                Plan { after, rest: left(ids, &|ids| Edit::Rebuild { ids }), ..Plan::default() }
            }
            Edit::SetProperty { id, key, value } if own.contains(id) => {
                let a = whole.iter().find(|a| a.id == *id).ok_or("The stitching area is gone")?;
                Plan { after: self.area_with(a, [(key, value)].into_iter())?, ..Plan::default() }
            }
            Edit::SetProperties { changes } if !own.is_empty() => {
                let mut after = vec![];
                for a in &whole {
                    after.extend(self.area_with(a, changes.iter().filter(|c| c.0 == a.id).map(|c| (&c.1, &c.2)))?);
                }
                let changes: Vec<_> = changes.iter().filter(|c| !own.contains(&c.0)).cloned().collect();
                Plan { after, rest: (!changes.is_empty()).then_some(Edit::SetProperties { changes }), ..Plan::default() }
            }
            Edit::Redraw { id, figure, also: None } if own.contains(id) => {
                let a = whole.iter().find(|a| a.id == *id).ok_or("The stitching area is gone")?;
                let batch = self.redraw(a.id, figure, None)?;
                Plan { after: batch.put.into_iter().map(|n| Again::with(&a.uuid, n)).collect(), ..Plan::default() }
            }
            Edit::DragTrack { .. } => with(vec![], Some(edit.clone())),
            _ if whole.is_empty() => return Ok(None),
            _ => return Err("This cannot be done with a stitching area".into()),
        }))
    }
    /// Those members of an area that are among `keys`, by the names it has for them.
    fn members_among(&self, area: &Sexpr, keys: &HashSet<Key>) -> Vec<String> {
        let all = area.get("members").into_iter().flat_map(|m| (1..m.items().len()).map(|i| m.arg(i - 1)));
        all.filter(|u| uuid_words(u).is_some_and(|k| keys.contains(&k))).collect()
    }
    fn area_with<'a>(&self, a: &Found, changes: impl Iterator<Item = (&'a String, &'a String)>) -> R<Vec<Again>> {
        let mut n = a.node.clone();
        for (key, value) in changes {
            self.set_area(&mut n, key, value)?;
        }
        Ok(vec![Again::with(&a.uuid, n)])
    }
    /// Its properties, under KiCad's names, with those of its vias.
    pub(super) fn area_properties(&self, n: &Sexpr) -> Vec<(String, String, bool)> {
        let Some(a) = Area::read(n) else { return vec![] };
        let at = a.outline.first().copied().unwrap_or_default();
        let mut out = vec![
            ("Kind", "via stitching".to_owned(), false), ("X", num(at[0]).text(), true), ("Y", num(at[1]).text(), true),
            ("Net", a.net.clone(), true), ("Mode", if a.guard { "Guard" } else { "Stitch" }.into(), true),
        ];
        if a.guard {
            out.push(("Guarded Net", a.guarded.clone(), true));
        } else {
            out.push(("Layout", a.pattern.name().into(), true));
        }
        out.push(("Pitch", num(a.pitch).text(), true));
        if !a.guard && a.pattern == stitching::Pattern::Poisson {
            out.push(("Seed", a.seed.to_string(), true));
        }
        let mut out: Vec<_> = out.into_iter().map(|(k, v, e)| (k.to_owned(), v, e)).collect();
        if let Some(via) = a.via() {
            out.extend(self.board_properties(&via).into_iter().filter(|p| !OF_THE_AREA.contains(&p.0.as_str())));
        }
        out.push(("Vias".into(), via_stacks::members(n).len().to_string(), false));
        out.push(("Locked".into(), if n.get("locked").is_some_and(|l| l.arg(0) != "no") { "yes" } else { "no" }.into(), true));
        out
    }
    /// An area that is not on the board yet, with some of its properties set, and how it stands then.
    pub(super) fn drafted(&self, area: &Area, changes: &[(String, String)]) -> R<(Area, Properties)> {
        let mut n = area.node(&uuid().text(), None);
        for (key, value) in changes {
            self.set_area(&mut n, key, value)?;
        }
        let mut all = self.area_properties(&n);
        all.retain(|p| !matches!(p.0.as_str(), "Vias" | "Locked"));
        Ok((Area::read(&n).ok_or("Unreadable stitching area")?, all))
    }
    pub(super) fn set_area(&self, n: &mut Sexpr, key: &str, value: &str) -> R<()> {
        if key == "Locked" {
            n.items_mut().retain(|c| c.key() != "locked");
            if matches!(value.trim().to_ascii_lowercase().as_str(), "yes" | "true" | "1") {
                let at = n.items().iter().position(|c| c.key() == "layer").map_or(n.items().len(), |i| i + 1);
                n.items_mut().insert(at, list("locked", [crate::editors::sexpr::atom("yes")]));
            }
            return Ok(());
        }
        let mut a = Area::read(n).ok_or("Unreadable stitching area")?;
        let known = |net: &str| self.has_net(net).then(|| net.to_owned()).ok_or_else(|| format!("The board has no net {net}"));
        match key {
            "Net" => a.net = known(value)?,
            "Guarded Net" => a.guarded = known(value)?,
            "Mode" => a.guard = match value { "Guard" => true, "Stitch" => false, _ => return Err("The mode is Stitch or Guard".into()) },
            "Layout" => a.pattern = stitching::Pattern::ALL.into_iter().find(|p| p.name() == value).ok_or("The layout is Plain grid, Staggered grid or Poisson disk")?,
            "Pitch" => a.pitch = board_edits::length_in(value, LengthUnit::Mm)?,
            "Seed" => a.seed = value.trim().parse().map_err(|_| "The seed is a whole number")?,
            "X" | "Y" => {
                let (axis, v) = (usize::from(key == "Y"), board_edits::length_in(value, LengthUnit::Mm)?);
                let by = v - a.outline.first().ok_or("The area has no corners")?[axis];
                return Ok(stitching::moved(n, &|mut p| {
                    p[axis] += by;
                    p
                }));
            }
            board_edits::NEW_NET => return Err(format!("The board has no net {value}")),
            _ => {
                let mut via = a.via().ok_or("Unreadable stitching via")?;
                self.set_board_property(&mut via, key, value)?;
                a.via = via.compact();
            }
        }
        a.check()?;
        let uuid = identity(n).ok_or("The area has no UUID")?.arg(0);
        *n = a.node(&uuid, Some(n));
        Ok(())
    }

    /// Writes an area and its vias anew. Gives the area's id when it is to be held.
    pub(super) fn restitch(&mut self, actor: &str, label: &str, again: &Again) -> R<Option<u64>> {
        let node = match &again.node {
            Some(n) => n.clone(),
            None => {
                let id = uuid_words(&again.uuid).and_then(|k| self.stable.get(&k)).copied().ok_or("The stitching area is gone")?;
                self.expression(self.get(id)?)?
            }
        };
        let path = self.folder.join(format!("{}.kicad_pcb", self.project));
        self.load_rules(&path, &Area::read(&node).ok_or("Unreadable stitching area")?.net)?;
        let (project, dru) = self.rules.texts();
        let question = json!({
            "project": project, "dru": dru, "base_seq": self.rev, "area": node.compact(),
            "how": { "exclude": again.exclude, "clear": again.clear, "alone": again.alone },
        });
        let reply = self.zone_read("stitch.update", &question).map_err(|e| format!("The stitching vias cannot be worked out: {e}"))?;
        let reply: Value = serde_json::from_str(&reply).map_err(|e| format!("Invalid Blood reply: {e}"))?;
        let change = &reply["change"];
        let texts = |k: &str| change[k].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>();
        let mut batch = Batch::default();
        for text in texts("put").into_iter().chain(change["area"].as_str().filter(|a| !a.is_empty())) {
            batch.put.push(crate::editors::sexpr::parse(text).map_err(|e| format!("Invalid Blood reply: {e:?}"))?);
        }
        for gone in texts("gone") {
            let id = uuid_words(gone).and_then(|k| self.stable.get(&k)).copied().ok_or("A stitching via is gone")?;
            batch.gone.push(self.get(id)?);
        }
        let more: Vec<String> = texts("refill").into_iter().filter(|z| !self.repour.iter().any(|r| r == z)).map(str::to_owned).collect();
        if !batch.put.is_empty() || !batch.gone.is_empty() {
            self.commit_batch(actor, label, batch)?;
        }
        self.repour.extend(more);
        Ok(uuid_words(&again.uuid).and_then(|k| self.stable.get(&k)).copied().filter(|_| again.held))
    }
    /// The areas whose own copper was poured.
    pub(super) fn stitched_after(&self, zones: &[String]) -> R<Vec<Again>> {
        if !self.has_areas() {
            return Ok(vec![]);
        }
        let mut poured: Vec<(String, [i64; 4])> = vec![];
        for z in zones {
            let Some(t) = uuid_words(z).and_then(|k| self.stable.get(&k)).and_then(|id| self.index.get(id)).map(|i| self.items[*i]) else { continue };
            poured.push((self.text_at(t.net_off, t.net_len)?.to_owned(), [t.x0, t.y0, t.x1, t.y1]));
        }
        let mut out = vec![];
        for (t, id) in self.items.iter().zip(&self.ids).filter(|(t, _)| t.kind == KB_ITEM_STITCHING) {
            let net = self.text_at(t.net_off, t.net_len)?;
            if poured.iter().any(|(n, b)| n == net && !net.is_empty() && t.x0 <= b[2] && t.x1 >= b[0] && t.y0 <= b[3] && t.y1 >= b[1]) {
                out.push(Again::of(&self.uuid(*id)?));
            }
        }
        Ok(out)
    }
    /// The areas that came with what was pasted.
    pub(super) fn stitched_among(&self, ids: &[u64]) -> R<Vec<Again>> {
        let new: HashSet<u64> = ids.iter().copied().collect();
        Ok(self.areas()?.iter().filter(|a| new.contains(&a.id)).map(|a| Again::of(&a.uuid)).collect())
    }
}

/// The same area once more, without vias as yet.
fn copied(a: Again) -> Option<Again> {
    let mut n = a.node?;
    n.set(list("members", []));
    placement::renew(&mut n);
    Some(Again::with(&identity(&n)?.arg(0), n))
}

impl super::super::Document {
    /// Everything an edit comes to, as one step, where stitching areas have a part in it.
    pub(in super::super) fn apply_stitched(&mut self, actor: Actor<'_>, edit: &Edit, plan: Plan) -> Result<Vec<u64>, String> {
        let label = super::op_label(edit);
        let earlier = self.engine.revision();
        let made = steps::together(|| {
            let mut made = vec![];
            for a in &plan.before {
                self.mutate(actor, Step::Edit, |engine, id| engine.restitch(id, label, a))?;
            }
            if let Some(rest) = &plan.rest {
                made = self.mutate(actor, Step::Edit, |engine, id| engine.apply(id, rest))?;
            }
            let pasted = if plan.pasted { self.engine.stitched_among(&made)? } else { vec![] };
            for a in plan.after.iter().chain(&pasted) {
                made.extend(self.mutate(actor, Step::Edit, |engine, id| engine.restitch(id, label, a))?);
            }
            let mut kept = vec![];
            for t in &plan.tunings {
                let done = self.mutate(actor, Step::Edit, |engine, id| engine.retune(id, label, t))?;
                made.extend(done.ids);
                kept.extend(done.why);
            }
            if !kept.is_empty() && kept.len() == plan.tunings.len() && plan.rest.is_none() && plan.after.is_empty() {
                return Err(kept.swap_remove(0));
            }
            self.kept = kept;
            if matches!(plan.rest, Some(Edit::FillZones)) {
                self.pour_around(actor)?;
            }
            Ok(made)
        });
        if made.is_err() {
            self.undone_to(actor, earlier)?;
        }
        made
    }
    /// Takes back all that was done since, after a part of it was refused.
    fn undone_to(&mut self, actor: Actor<'_>, revision: u64) -> Result<(), String> {
        // Each part made one revision, and so does taking it back.
        for _ in revision..self.engine.revision() {
            self.mutate(actor, Step::Undo, |engine, id| engine.undo(id))?;
            if actor == Actor::Person {
                self.steps.forget();
            }
        }
        Ok(())
    }
    /// The areas after their own copper was poured. Zones of other nets that the vias cut into are left for `take_repour`.
    pub(in super::super) fn stitch_poured(&mut self, actor: Actor<'_>, zones: &[String]) -> Result<(), String> {
        for a in self.engine.stitched_after(zones)? {
            self.mutate(actor, Step::Edit, |engine, id| engine.restitch(id, "Fill zones", &a))?;
        }
        Ok(())
    }
    /// Why tuning patterns of the last rebuild stay as they were.
    pub fn take_kept(&mut self) -> Vec<String> {
        std::mem::take(&mut self.kept)
    }
    /// The zones that stitching vias were put into since they were poured.
    pub fn take_repour(&mut self) -> Vec<String> {
        self.engine.take_repour()
    }
    pub(in super::super) fn pour_around(&mut self, actor: Actor<'_>) -> Result<(), String> {
        let only = self.take_repour();
        if only.is_empty() {
            return Ok(());
        }
        let filled = self.start_fill()?.with_only_zones(only).run()?;
        self.mutate(actor, Step::Edit, |engine, id| engine.install_fill(id, &filled)).map(drop)
    }
    /// Pours all zones here and now, and what belongs to that.
    pub(in super::super) fn pour_all(&mut self, actor: Actor<'_>) -> Result<Vec<u64>, String> {
        let filled = self.start_fill()?.run()?;
        steps::together(|| {
            let made = self.mutate(actor, Step::Edit, |engine, id| engine.install_fill(id, &filled))?;
            self.stitch_poured(actor, &filled.poured())?;
            self.pour_around(actor)?;
            Ok(made)
        })
    }
    pub fn stitchings(&mut self) -> Result<Vec<Placed>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.stitchings()
    }
    /// How an area that is not on the board yet would be with these properties.
    pub fn drafted(&mut self, area: &Area, changes: &[(String, String)]) -> Result<(Area, Properties), String> {
        self.settle();
        let _turn = agents::person();
        self.engine.drafted(area, changes)
    }
    pub fn generators(&mut self) -> Result<Vec<Generator>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.generators()
    }
    pub fn stitched_by(&mut self, id: u64) -> Result<Option<u64>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.stitched_by(id)
    }
}

#[cfg(test)]
#[path = "stitching_tests.rs"]
mod tests;
