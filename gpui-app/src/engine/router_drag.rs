//! Dragging a via that has to push its neighbours, or a stack of vias as one. Blood's router works
//! out what moves where, and writes it itself, from the same question.
use super::drag_shapes::nm;
use super::track_drag::{Dragged, Held, Pair};
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use crate::editors::track_corners::chords;
use serde_json::json;
use std::collections::HashSet;

fn stack_members(board: &str) -> HashSet<(u64, u64)> {
    if board.contains("via_stack") { made_members(board, |kind| kind == "via_stack") } else { HashSet::new() }
}
/// The members of what is generated of the kinds that `wanted` picks.
fn made_members(board: &str, wanted: fn(&str) -> bool) -> HashSet<(u64, u64)> {
    let all = made_items(board).into_iter().filter(|n| n.get("type").is_some_and(|t| wanted(&t.arg(0))));
    all.flat_map(|n| n.get("members").into_iter().flat_map(|m| (1..m.items().len()).map(|i| m.arg(i - 1))).filter_map(|u| uuid_words(&u)).collect::<Vec<_>>()).collect()
}
/// What is generated on a board, from its text.
pub(super) fn made_items(board: &str) -> Vec<Sexpr> {
    let mut out = vec![];
    for (from, _) in board.match_indices("(generated") {
        let (mut depth, mut quoted, mut escaped) = (0, false, false);
        let end = board[from..].bytes().position(|c| {
            match c {
                _ if escaped => { escaped = false; return false }
                b'\\' if quoted => escaped = true,
                b'"' => quoted = !quoted,
                b'(' if !quoted => depth += 1,
                b')' if !quoted => depth -= 1,
                _ => {}
            }
            depth == 0
        });
        // Words in a text on the board may look like one.
        out.extend(end.and_then(|end| sexpr::parse(&board[from..=from + end]).ok()).filter(|n| n.key() == "generated"));
    }
    out
}

impl Doc {
    /// The vias and tracks of generated via stacks, which are made and replaced together. The
    /// engine does not list what is generated, so this reads the board's text.
    pub(super) fn stacked(&self) -> R<HashSet<(u64, u64)>> {
        let text = self.written_out()?;
        Ok(stack_members(&String::from_utf8_lossy(&text)))
    }
    /// All that belongs to something generated, as a length-tuning pattern.
    pub(super) fn generated(&self) -> R<HashSet<(u64, u64)>> {
        let text = self.written_out()?;
        Ok(made_members(&String::from_utf8_lossy(&text), |_| true))
    }
    /// Whether this via only moves with others: one of a generated stack, or one right above another.
    /// KiCad generates stacks of micro vias only. The board's text is not read for any other.
    pub(super) fn in_stack(&self, via: Raw, micro: bool) -> R<bool> {
        let net = self.text_at(via.net_off, via.net_len)?;
        let on = self.via_layers(via)?;
        let board = self.looked_up()?;
        for t in board.of_net(net).iter().map(|i| &self.items[*i as usize]).filter(|t| t.kind == KB_ITEM_VIA && (t.at_x, t.at_y) == (via.at_x, via.at_y)) {
            if (t.uuid_hi, t.uuid_lo) != (via.uuid_hi, via.uuid_lo) {
                // One that shares no copper with it stays where it is.
                let its = self.via_layers(*t)?;
                if on.is_empty() || its.is_empty() || on.iter().any(|l| its.contains(l)) {
                    return Ok(true);
                }
            }
        }
        Ok(micro && self.in_made_stack(via)?)
    }
    fn drag_question(&self, held: &Held, to: XY, shove: bool) -> R<Value> {
        let (project, dru) = self.rules.texts();
        // The cursor again where it was last is no new place: the router would have to start over.
        let mut way = held.way();
        if held.spread().is_none() {
            way.pop_if(|p| nm(*p) == nm(to));
        }
        let way = way.into_iter().map(|p| Ok(json!({ "x": units(p[0])?, "y": units(p[1])? }))).collect::<R<Vec<_>>>()?;
        let mut question = json!({
            "base_seq": self.rev, "seed": held.seed(), "x": units(to[0])?, "y": units(to[1])?,
            "project": project, "dru": dru, "shove": shove, "stack": held.stack,
            // Rounded corners may be cut, as `router_lead` shows them. An older engine leaves them whole.
            "arcs": true, "way": way, "also": held.others(), "alone": held.pair == Pair::Alone,
        });
        if let Some(far) = held.spread() {
            question["spread"] = json!(far);
        }
        Ok(question)
    }
    /// How a via lies with the cursor at `to`, and what it pushes. Not clear where the router finds no way.
    pub(super) fn router_lead(&mut self, held: &Held, to: XY, shove: bool) -> R<Dragged> {
        let mut out = Dragged { aim: to, to, routed: true, trail: held.trail.clone(), ..Dragged::default() };
        let question = self.drag_question(held, to, shove)?;
        let reply = match self.zone_read("route.drag.preview", &question) {
            Ok(reply) => reply,
            // How the router says that there is no way.
            Err(e) if e.contains(NO_WAY) => return Ok(out),
            Err(e) => return Err(e),
        };
        let reply: Value = serde_json::from_str(&reply).map_err(|e| format!("Invalid Blood reply: {e}"))?;
        let list = |k: &str| reply[k].as_array().ok_or(format!("Invalid Blood reply: no {k}"));
        let arcs = reply["arcs"].as_array().map_or(&[][..], |a| a);
        // Nothing changes: the last place that worked is where it was.
        if arcs.is_empty() && list("removed")?.is_empty() && list("segments")?.is_empty() && list("vias")?.is_empty() {
            return Ok(held.as_it_was(out));
        }
        for (s, bent) in list("segments")?.iter().map(|s| (s, false)).chain(arcs.iter().map(|s| (s, true))) {
            let n = |k: &str| s[k].as_i64().ok_or("Invalid Blood reply: a track without a place");
            let layer = self.layers.iter().find(|l| l.copper && Some(l.id as i64) == s["layer"].as_i64()).ok_or("Unknown copper layer")?;
            let (a, b) = (xy(n("x1")?, n("y1")?), xy(n("x2")?, n("y2")?));
            let line = if bent { chords([a, xy(n("mx")?, n("my")?), b]).0 } else { vec![a, b] };
            out.runs.push((layer.name.clone(), mm(n("width")?), line));
        }
        for v in list("vias")? {
            let at = v["x"].as_i64().zip(v["y"].as_i64()).ok_or("Invalid Blood reply: a via without a place")?;
            let id = v["uuid"].as_str().and_then(uuid_words).and_then(|k| self.stable.get(&k)).ok_or("Something moved meanwhile")?;
            // It may stop beside the cursor.
            if v["uuid"].as_str() == Some(held.seed()) {
                out.to = xy(at.0, at.1);
            }
            let size = self.parsed_once(self.get(*id)?)?.get("size").and_then(|s| s.num(0)).unwrap_or(0.);
            out.vias.push((xy(at.0, at.1), size));
        }
        out.clear = true;
        Ok(out)
    }
    /// Write what `router_lead` showed, as one step.
    pub(super) fn router_drag(&mut self, actor: &str, held: &Held, to: XY, shove: bool) -> R<()> {
        let mut question = self.drag_question(held, to, shove)?;
        let (label, mut tx) = (if held.spread().is_some() { "Spread tracks" } else { "Drag" }, 0);
        status("begin", waited(|| unsafe { api().kb_tx_begin(self.h, actor.as_ptr(), actor.len(), label.as_ptr(), label.len(), &mut tx) }))?;
        question["tx"] = json!(tx);
        // This commits by itself, so it is asked to have the teardrops follow.
        question["teardrops"] = json!(true);
        if let Err(e) = self.zone_read("route.drag.commit", &question) {
            unsafe { api().kb_tx_rollback(self.h, tx) };
            return Err(e);
        }
        self.refresh()
    }
}

#[cfg(test)]
#[path = "router_drag_tests.rs"]
mod tests;
