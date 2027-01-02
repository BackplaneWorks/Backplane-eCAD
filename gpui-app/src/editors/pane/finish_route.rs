//! KiCad's Attempt Finish and Route From Other End for the track being drawn, and its Route Selected, which
//! takes the open ends of the chosen items one after another.
use super::*;
use crate::engine::{RouteTarget, steps::Joinable};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taking {
    /// From the chosen item.
    Near,
    /// From what it is to be joined to.
    Far,
    /// From the chosen item, and finished by itself where there is a way.
    Alone,
}
/// An end of a missing connection.
#[derive(Clone, Debug, PartialEq)]
struct End {
    net: String,
    at: XY,
    layers: u64,
}
/// What Route Selected still has to do.
pub(super) struct Queue {
    how: Taking,
    items: VecDeque<u64>,
    ends: VecDeque<End>,
    /// The layer the person was on, which each track prefers.
    layer: String,
    made: usize,
    /// The one before was finished alone, so that the next one is undone with it.
    follows: bool,
    why: Option<String>,
}

fn same(a: XY, b: XY) -> bool {
    (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
}
/// The missing connections that end at this pad or track.
fn ends_of(unrouted: &[Unrouted], id: u64) -> VecDeque<End> {
    let mut out = VecDeque::new();
    for u in unrouted {
        for (line, meta) in u.lines.iter().zip(u.meta.iter()) {
            // As in KiCad one that goes from the item to itself counts once.
            if let Some(i) = (0..2).find(|&i| meta.pads[i] == id || meta.pads[i] == 0 && meta.owners[i] == id) {
                out.push_back(End { net: u.net.clone(), at: line[i], layers: meta.layers[i] });
            }
        }
    }
    out
}
/// The first of `copper` that is in `on`, or `now` when that is among them.
fn layer_among(on: u64, now: &str, copper: &[(String, u64)]) -> Option<String> {
    let has = |l: &&(String, u64)| l.1 & on != 0;
    copper.iter().filter(has).find(|l| l.0 == now).or_else(|| copper.iter().find(has)).map(|l| l.0.clone())
}

impl Sheet {
    /// The copper layers from the top, with their bits in a mask.
    fn copper_bits(&self) -> Vec<(String, u64)> {
        let bit = |name: &String| self.layers.iter().find(|l| l.name == *name && (0..64).contains(&l.id)).map_or(0, |l| 1 << l.id);
        self.copper().into_iter().map(|l| { let b = bit(&l); (l, b) }).collect()
    }
    /// Of the track in hand: its net, where it ends now, and the nearest end that is still open, with the layers there.
    fn open_end(&mut self) -> Result<(String, XY, RouteTarget), String> {
        let Some((net, from, head)) = self.tools.heading().map(|(n, a, b)| (n.to_owned(), a, b)) else {
            return Err(if self.tools.routing() { "This works on a single track, not on a pair" } else { "Draw a track first" }.into());
        };
        let targets = self.doc.route_targets(&net, from, self.tools.began_on())?;
        let aim = (0, net, from, targets);
        let Some(mut nearest) = nearest_target(&aim, head) else { return Err(format!("Nothing else of {} is open", aim.1)) };
        // Ends one above the other are not joined yet, and either will do.
        nearest.layers = aim.3.iter().filter(|t| same(t.at, nearest.at)).fold(0, |all, t| all | t.layers);
        Ok((aim.1, head, nearest))
    }
    /// Takes up a track of `net` right there.
    fn start_route(&mut self, filter: &ui::SelectionFilterState, net: &str, at: XY, layer: String) -> Result<(), String> {
        let (tools, mut pick) = self.picking(filter);
        tools.set_mode(Mode::Route);
        tools.layer = layer;
        tools.down(at, at, 1, Mods::default(), &mut pick);
        let why = pick.error.take();
        // It may start at the same place as the one before, on another layer.
        self.aim = None;
        let tools = &mut self.tools;
        if tools.heading().is_some_and(|h| h.0 == net) {
            return Ok(());
        }
        tools.set_mode(Mode::Route);
        Err(why.unwrap_or_else(|| format!("No track of {net} can start here")))
    }
}

impl KicadBloodPane {
    /// A step that the next track belongs to, as long as nothing was done since.
    pub(super) fn joins(&mut self) -> Option<Joinable> {
        let sheet = self.sheet().ok()?;
        sheet.joins.take().filter(|j| sheet.doc.history().last_group().as_ref() == Some(j))
    }
    /// `F` while a track is drawn: on to the nearest open end. False when it does not get there, or not on a layer
    /// that is there; it is left where it got to then.
    pub(super) fn attempt_finish(&mut self) -> Result<bool, String> {
        let (sheet, filter) = self.board()?;
        let (_, _, RouteTarget { at, layers, .. }) = sheet.open_end()?;
        let copper = sheet.copper_bits();
        let on = copper.iter().filter(|l| l.1 & layers != 0).map(|l| l.0.as_str()).collect::<Vec<_>>().join(", ");
        let (tools, mut pick) = sheet.picking(filter);
        let fits = copper.iter().any(|l| l.0 == tools.leg_layer() && l.1 & layers != 0);
        let there = |t: &Tools| t.onward().is_some_and(|l| l.clear && l.joined && l.points.last().is_some_and(|p| same(*p, at)));
        tools.point(at);
        tools.guide(at, &mut pick);
        if fits && !there(tools) {
            // The other way round the bend.
            tools.swap_posture();
            tools.guide(at, &mut pick);
            if !there(tools) {
                tools.swap_posture();
                tools.guide(at, &mut pick);
            }
        }
        if let Some(e) = pick.error.take() {
            return Err(e);
        }
        if !fits || !there(tools) {
            self.message = Some(if fits { "No way to the nearest open end from here".into() } else { format!("The nearest open end is on {on}. Change the layer first") });
            return Ok(false);
        }
        let edits = tools.down(at, at, 1, Mods::default(), &mut pick);
        self.apply(&edits)?;
        Ok(true)
    }
    /// `Ctrl+E` while a track is drawn: what is fixed stays, and it goes on from the nearest open end towards where
    /// it was. Both are one step to undo.
    pub(super) fn route_from_end(&mut self) -> Result<(), String> {
        let (sheet, filter) = self.board()?;
        let filter = filter.clone();
        let (net, head, end) = sheet.open_end()?;
        let copper = sheet.copper_bits();
        let layer = layer_among(end.layers, sheet.tools.leg_layer(), &copper).ok_or("The other end is on no copper layer")?;
        let mut joins = sheet.joins.clone();
        let edits = sheet.tools.finish();
        if !edits.is_empty() {
            self.apply(&edits)?;
            joins = self.sheet()?.doc.history().last_group();
        }
        let sheet = self.sheet()?;
        sheet.start_route(&filter, &net, end.at, layer)?;
        let (tools, mut pick) = sheet.picking(&filter);
        tools.point(head);
        tools.guide(head, &mut pick);
        sheet.joins = joins;
        Ok(())
    }
    pub(super) fn route_selected(&mut self, how: Taking) -> Result<(), String> {
        let sheet = self.board()?.0;
        if sheet.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        let items: VecDeque<u64> = sheet.tools.ordered().into();
        if items.is_empty() {
            return Err("Select the pads, footprints or tracks to route first".into());
        }
        sheet.tools.selection.clear();
        sheet.queue = Some(Queue { how, items, ends: VecDeque::new(), layer: sheet.tools.layer.clone(), made: 0, follows: false, why: None });
        self.go_on_routing()
    }
    /// The next track of Route Selected, once the one before is done.
    pub(super) fn go_on_routing(&mut self) -> Result<(), String> {
        while let Ok((sheet, filter)) = self.board() {
            if sheet.tools.routing() {
                break;
            }
            let Some(queue) = &mut sheet.queue else { break };
            let Some(end) = queue.ends.pop_front() else {
                if let Some(id) = queue.items.pop_front() {
                    // Pad by pad, as each track can change what is left for the next.
                    let pads = sheet.doc.own_pads(id);
                    if pads.is_empty() {
                        queue.ends = ends_of(&sheet.doc.unrouted()?, id);
                    }
                    pads.into_iter().rev().for_each(|p| queue.items.push_front(p));
                    continue;
                }
                let done = sheet.queue.take();
                sheet.tools.set_mode(Mode::Select);
                let Some(Queue { made, why, .. }) = done else { break };
                let said = if made == 0 { "Nothing left to route here".into() } else { format!("Route Selected is through, with {}", routing::many(made, "track")) };
                self.message.get_or_insert(why.map_or(said.clone(), |w| format!("{said}. Left out: {w}")));
                break;
            };
            let (how, layer) = (queue.how, queue.layer.clone());
            let Some(layer) = layer_among(end.layers, &layer, &sheet.copper_bits()) else { continue };
            // Joined by one of those before.
            if sheet.doc.route_targets(&end.net, end.at, Some(&layer))?.is_empty() {
                continue;
            }
            let filter = filter.clone();
            if let Err(why) = sheet.start_route(&filter, &end.net, end.at, layer) {
                if let Some(q) = &mut sheet.queue {
                    q.why = Some(why);
                }
                continue;
            }
            let follows = sheet.queue.as_mut().is_some_and(|q| std::mem::take(&mut q.follows));
            sheet.joins = if follows { sheet.doc.history().last_group() } else { None };
            let result = match how {
                Taking::Near => {
                    if let Some(raw) = sheet.view.cursor {
                        let at = sheet.meant(raw, Mods::default());
                        let (tools, mut pick) = sheet.picking(&filter);
                        tools.point(at);
                        tools.guide(raw, &mut pick);
                    }
                    Ok(false)
                }
                Taking::Far => self.route_from_end().map(|()| false),
                Taking::Alone => self.attempt_finish(),
            };
            let sheet = self.sheet()?;
            let Some(queue) = &mut sheet.queue else { break };
            // Every one ends in a track, or in Esc, which ends all of this.
            queue.made += 1;
            match result {
                Ok(true) => queue.follows = true,
                // By hand it is a step of its own.
                Ok(false) if how == Taking::Alone => sheet.joins = None,
                Ok(false) => {}
                Err(why) => {
                    queue.why = Some(why);
                    queue.made -= 1;
                    sheet.tools.set_mode(Mode::Route);
                }
            }
        }
        Ok(())
    }
    /// After a command: the next track when it ended this one, and no more of them when it gave it up.
    pub(super) fn keep_routing(&mut self, command: Command, drawn: bool) -> Result<(), String> {
        let Ok(sheet) = self.sheet() else { return Ok(()) };
        if !drawn || sheet.queue.is_none() || sheet.tools.routing() {
            return Ok(());
        }
        if matches!(command, Command::Finish | Command::AttemptFinish | Command::RouteFromEnd) {
            return self.go_on_routing();
        }
        sheet.queue = None;
        if *sheet.tools.mode() == Mode::Route {
            sheet.tools.set_mode(Mode::Select);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{End, ends_of, layer_among};
    use crate::canvas::AirwireMeta;
    use crate::engine::Unrouted;
    use core::prelude::v1::test;

    #[test]
    fn ends_are_those_of_the_item() {
        let line = |a: f64, b: f64, owners, pads| ([[a, 0.], [b, 0.]], AirwireMeta { layers: [1, 4], owners, pads, net: 0 });
        let net = |name: &str, all: Vec<([[f64; 2]; 2], AirwireMeta)>| Unrouted { net: name.into(), lines: all.iter().map(|l| l.0).collect(), meta: all.iter().map(|l| l.1).collect() };
        let all = [net("A", vec![line(1., 2., [7, 8], [72, 81])]), net("B", vec![line(3., 4., [7, 7], [72, 71]), line(5., 6., [9, 9], [0, 0])])];
        let end = |net: &str, x: f64, layers| End { net: net.into(), at: [x, 0.], layers };
        // A pad with two, the other end of one inside the same footprint, and a track with one to itself.
        assert_eq!(ends_of(&all, 72), [end("A", 1., 1), end("B", 3., 1)]);
        assert_eq!(ends_of(&all, 71), [end("B", 4., 4)]);
        assert_eq!(ends_of(&all, 9), [end("B", 5., 1)]);
        assert!(ends_of(&all, 7).is_empty() && ends_of(&all, 3).is_empty());
    }
    #[test]
    fn the_layer_in_hand_goes_before_the_topmost() {
        let copper = [("F.Cu".to_owned(), 1), ("In1.Cu".to_owned(), 16), ("B.Cu".to_owned(), 4)];
        let of = |on, now| layer_among(on, now, &copper);
        assert_eq!(of(21, "B.Cu").as_deref(), Some("B.Cu"));
        assert_eq!(of(20, "F.Cu").as_deref(), Some("In1.Cu"));
        assert_eq!(of(4, "F.Cu").as_deref(), Some("B.Cu"));
        assert_eq!(of(0, "F.Cu"), None);
    }
}
