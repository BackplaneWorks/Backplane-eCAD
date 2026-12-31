//! Length tuning patterns on a board: worked out again by Blood as KiCad does (`tuning.update`), and the
//! line that one was made from, back in its place.
use super::board_edits::Batch;
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use crate::editors::tools::Pushed;
use crate::editors::tune::{Placed, Tuned, TuningBox};
use serde_json::{Value, json};
use std::collections::HashSet;

/// A pattern to be worked out once more.
#[derive(Clone, Debug, PartialEq)]
pub struct Retune {
    pub uuid: String,
    /// How it is to be, where it is not as the board has it, or not there yet.
    pub node: Option<Sexpr>,
    /// It goes, and leaves its line.
    pub away: bool,
    /// The track that a new one starts on.
    pub on: Option<u64>,
}
/// The name of one that is only shown.
pub const DRAFT: &str = "00000000-0000-4000-8000-000000000000";
/// What came of one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Retuned {
    /// Its tracks now.
    pub ids: Vec<u64>,
    /// Why it stays as it was.
    pub why: Option<String>,
}

/// Blood's word for no length at all.
const ANY_LENGTH: i64 = 1_000_000_000_000;
const NONE_ADDED: &str = "No tuning pattern added: no meanders were needed or would fit";

impl Doc {
    /// The patterns that an edit is for, and what is left of it for everything else. Deleting nothing but whole
    /// patterns gives their lines back, as in KiCad. With other things their tracks are deleted like those.
    pub(super) fn tune_plan(&self, edit: &Edit) -> R<Option<(Vec<Retune>, Option<Edit>)>> {
        let parsed = |pattern: &str| sexpr::parse(pattern).ok().filter(|n| n.key() == "generated").ok_or("Unreadable tuning pattern");
        match edit {
            Edit::Tune { track, pattern } => {
                let mut node = parsed(pattern)?;
                let uuid = crate::editors::library::uuid();
                node.set(sexpr::list("uuid", [sexpr::quote(&uuid.text())]));
                return Ok(Some((vec![Retune { uuid: uuid.text(), node: Some(node), away: false, on: Some(*track) }], None)));
            }
            Edit::Retune { pattern, .. } => {
                let node = parsed(pattern)?;
                let uuid = board_edits::identity(&node).ok_or("The tuning pattern has no UUID")?.arg(0);
                uuid_words(&uuid).and_then(|k| self.made_node(k)).ok_or("The tuning pattern is gone")?;
                return Ok(Some((vec![Retune { uuid, node: Some(node), away: false, on: None }], None)));
            }
            _ => {}
        }
        let (ids, away) = match edit {
            Edit::Rebuild { ids } => (ids, false),
            Edit::Delete { ids } => (ids, true),
            _ => return Ok(None),
        };
        let all = self.tunings_of(ids, !away)?;
        if all.is_empty() {
            return Ok(None);
        }
        let own: HashSet<u64> = all.iter().flat_map(|(_, n)| via_stacks::members(n)).filter_map(|k| self.stable.get(&k).copied()).collect();
        let rest: Vec<u64> = ids.iter().copied().filter(|id| !own.contains(id)).collect();
        if away && !rest.is_empty() {
            return Ok(None);
        }
        let each = all.iter().map(|(_, n)| {
            let uuid = board_edits::identity(n).ok_or("The tuning pattern has no UUID")?.arg(0);
            Ok(Retune { uuid, node: None, away, on: None })
        }).collect::<R<Vec<_>>>()?;
        Ok(Some((each, (!rest.is_empty()).then_some(Edit::Rebuild { ids: rest }))))
    }

    /// What Blood makes of a pattern: `on` is the track that a new one starts on.
    fn ask_tuning(&mut self, node: &Sexpr, away: bool, on: Option<&str>) -> R<Value> {
        let path = self.folder.join(format!("{}.kicad_pcb", self.project));
        self.load_rules(&path, &node.get("last_netname").map(|n| n.arg(0)).unwrap_or_default())?;
        let (project, dru) = self.rules.texts();
        let question = json!({ "project": project, "dru": dru, "base_seq": self.rev, "pattern": node.compact(), "away": away, "track": on.unwrap_or_default() });
        let reply = self.zone_read("tuning.update", &question).map_err(|e| format!("The tuning pattern cannot be worked out: {e}"))?;
        let mut reply: Value = serde_json::from_str(&reply).map_err(|e| format!("Invalid Blood reply: {e}"))?;
        Ok(reply["change"].take())
    }
    /// How long the way over a track is, as it is tuned, or how much longer than that of its other half.
    pub(super) fn tune_now(&mut self, track: u64, at: XY, spec: &TuneSpec) -> R<(f64, Option<String>)> {
        let uuid = self.uuid(track)?;
        let change = self.ask_tuning(&spec.pattern(DRAFT, at, at), false, Some(&uuid))?;
        let why = change["why"].as_str().filter(|w| !w.is_empty()).map(str::to_owned);
        Ok((mm(change["was"].as_i64().unwrap_or(0)), why))
    }
    /// What a pattern comes to, to be shown. `start` has the track for one that is not on the board yet.
    pub(super) fn tune_lead(&mut self, start: &Tuned, node: &Sexpr) -> R<Tuned> {
        let track = (start.track != 0).then(|| self.uuid(start.track)).transpose()?;
        let change = self.ask_tuning(node, false, track.as_deref())?;
        let word = |k: &str| change[k].as_str().unwrap_or_default().to_owned();
        let long = |k: &str| change[k].as_i64().unwrap_or(0);
        let mut out = Tuned { runs: vec![], why: Some(word("why")).filter(|w| !w.is_empty()), status: word("status"), bends: long("bends") as usize, rule: word("rule"), ..start.clone() };
        if out.status.is_empty() {
            return Ok(out);
        }
        // Measured the same way as what it becomes, without what branches off.
        out.now = mm(long("was"));
        out.then = mm(long("reached"));
        out.goal = Some(long("goal")).filter(|g| *g < ANY_LENGTH).map(mm);
        // KiCad's picoseconds have six digits behind the point too.
        out.late = Some(long("late")).filter(|l| *l != 0 && *l < ANY_LENGTH).map(mm);
        for text in change["put"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let n = sexpr::parse(text).map_err(|e| format!("Invalid Blood reply: {e:?}"))?;
            let (Some(from), Some(to)) = (n.xy("start"), n.xy("end")) else { continue };
            out.runs.push(Pushed { layer: n.get("layer").map(|l| l.arg(0)).unwrap_or_default(), from, mid: n.xy("mid"), to, width: n.get("width").and_then(|w| w.num(0)).unwrap_or(0.) });
        }
        Ok(out)
    }
    /// The one pattern that these are all of.
    pub(super) fn tuning_at(&mut self, ids: &[u64]) -> R<Option<Placed>> {
        if self.kind != KB_DOC_BOARD || ids.is_empty() {
            return Ok(None);
        }
        let mut all = self.tunings_of(ids, false)?;
        let Some((_, node)) = all.pop().filter(|_| all.is_empty()) else { return Ok(None) };
        let own: HashSet<u64> = via_stacks::members(&node).iter().filter_map(|k| self.stable.get(k).copied()).collect();
        if !ids.iter().all(|id| own.contains(id)) {
            return Ok(None);
        }
        let Some(mut placed) = Placed::read(&node, ids.to_vec()) else { return Ok(None) };
        placed.rule = self.ask_tuning(&node, false, None)?["rule"].as_str().unwrap_or_default().to_owned();
        Ok(Some(placed))
    }
    /// The points it is taken hold of by, unless something of it is locked.
    pub(super) fn tuning_box(&self, ids: &[u64]) -> R<Option<TuningBox>> {
        if self.kind != KB_DOC_BOARD || ids.is_empty() {
            return Ok(None);
        }
        let mut all = self.tunings_of(ids, false)?;
        let Some((_, node)) = all.pop().filter(|(_, n)| all.is_empty() && n.get("locked").is_none_or(|l| l.arg(0) == "no")) else { return Ok(None) };
        let own = via_stacks::members(&node);
        for id in ids {
            let t = self.get(*id)?;
            if !own.contains(&(t.uuid_hi, t.uuid_lo)) || self.expression(t)?.get("locked").is_some_and(|l| l.arg(0) != "no") {
                return Ok(None);
            }
        }
        Ok(TuningBox::read(&node, ids.to_vec()))
    }

    /// Writes a pattern and its tracks anew.
    pub(super) fn retune(&mut self, actor: &str, label: &str, again: &Retune) -> R<Retuned> {
        let key = uuid_words(&again.uuid).ok_or("The tuning pattern has no UUID")?;
        let node = match &again.node {
            Some(n) => n.clone(),
            None => self.made_node(key).ok_or("The tuning pattern is gone")?,
        };
        let track = again.on.map(|id| self.uuid(id)).transpose()?;
        let change = self.ask_tuning(&node, again.away, track.as_deref())?;
        if let Some(why) = change["why"].as_str().filter(|w| !w.is_empty()) {
            return Ok(Retuned { why: Some(why.to_owned()), ..Retuned::default() });
        }
        if again.on.is_some() && change["bends"].as_u64().unwrap_or(0) == 0 {
            // It would be a group around a plain track that nobody sees.
            let status = change["status"].as_str().unwrap_or("").replace('_', " ");
            return Err(if status.is_empty() { NONE_ADDED.into() } else { format!("{NONE_ADDED} (the net is {status})") });
        }
        let texts = |k: &str| change[k].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>();
        let mut batch = Batch::default();
        for text in texts("put").into_iter().chain(change["pattern"].as_str().filter(|p| !p.is_empty())) {
            batch.put.push(sexpr::parse(text).map_err(|e| format!("Invalid Blood reply: {e:?}"))?);
        }
        for gone in texts("gone") {
            let id = uuid_words(gone).and_then(|k| self.stable.get(&k)).copied().ok_or("A track of the tuning pattern is gone")?;
            batch.gone.push(self.get(id)?);
        }
        let made: Vec<(u64, u64)> = batch.put.iter().filter(|n| n.key() != "generated").filter_map(board_edits::identity).filter_map(|u| uuid_words(&u.arg(0))).collect();
        if again.away {
            let id = self.known(key);
            batch.gone.push(self.get(id)?);
        }
        if !batch.put.is_empty() || !batch.gone.is_empty() {
            self.commit_batch(actor, label, batch)?;
        }
        let of = if again.away { made } else { self.made_node(key).map(|n| via_stacks::members(&n)).unwrap_or_default() };
        Ok(Retuned { ids: of.iter().filter_map(|k| self.stable.get(k).copied()).filter(|id| self.index.contains_key(id)).collect(), why: None })
    }
}

#[cfg(test)]
#[path = "tuning_tests.rs"]
mod tests;
