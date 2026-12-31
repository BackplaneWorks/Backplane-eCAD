//! Spread Tracks: the tracks that were selected move aside from one that is pointed at and from each other. Blood's
//! router works it out as KiCad's `TRACKS_SPREADER` does, and writes it.
use super::*;

impl Held {
    /// How far apart the tracks are spread, in nm, when this is not a drag.
    pub(in super::super) fn spread(&self) -> Option<i64> {
        if let Grip::Spread(far) = self.grip { Some(far) } else { None }
    }
}
impl Doc {
    /// `tracks` with the track `root` between them, taken hold of at `from`.
    fn hold_spread(&mut self, root: u64, tracks: &[u64], from: XY, distance: f64) -> R<Held> {
        let mut own = vec![];
        for &id in tracks.iter().filter(|id| **id != root).chain([&root]) {
            if pieces::is_piece(id) || self.get(id)?.kind != KB_ITEM_TRACK {
                return Err("Only tracks are spread".into());
            }
            own.push(self.uuid(id)?);
        }
        if own.len() < 2 {
            return Err("Pick another track than the one to spread".into());
        }
        Ok(Held {
            net: String::new(), runs: vec![], grip: Grip::Spread(units(distance.max(0.))?), own, gaps: HashMap::new(), free: false, stack: false,
            trail: vec![nm(from)], pair: Pair::AsPicked,
        })
    }
    /// How they lie with the cursor at `to`. Not clear where one of them finds no way.
    pub(in super::super) fn spread_lead(&mut self, root: u64, tracks: &[u64], from: XY, to: XY, distance: f64) -> R<Dragged> {
        let held = self.hold_spread(root, tracks, from, distance)?;
        self.router_lead(&held, nm(to), false)
    }
    pub(in super::super) fn spread_tracks(&mut self, actor: &str, root: u64, tracks: &[u64], from: XY, to: XY, distance: f64) -> R<Vec<u64>> {
        let held = self.hold_spread(root, tracks, from, distance)?;
        if !self.router_lead(&held, nm(to), false)?.clear {
            return Err("There is no room to spread the tracks there".into());
        }
        self.router_drag(actor, &held, nm(to), false)?;
        Ok(tracks.iter().copied().filter(|id| self.get(*id).is_ok()).collect())
    }
}

#[cfg(test)]
#[path = "spread_tracks_tests.rs"]
mod tests;
