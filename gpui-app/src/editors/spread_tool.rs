//! The mouse in Spread Tracks: the first click takes the track that the selected ones move aside from, and until the
//! second one they show how they would lie. Where one of them finds no way they stay as they last could.
use super::*;

/// KiCad takes 0 to 10 mm.
pub const FURTHEST: f64 = 10.;

#[derive(Default)]
pub struct Spreading {
    /// How far apart the tracks move, in mm. The clearance of the rules holds where that is more.
    pub distance: f64,
    /// The track that was clicked, and where.
    pub around: Option<(u64, XY)>,
    pub lead: Option<Dragged>,
    /// There is no way for one of them where the cursor is now.
    pub stuck: bool,
}
impl Spreading {
    pub(super) fn let_go(&mut self) {
        (self.around, self.lead, self.stuck) = (None, None, false);
    }
    /// A grid step more or less, as KiCad counts it: from a place between two steps up to the one after the next, or down
    /// to the one before the last.
    pub fn step(&mut self, up: bool, grid: f64) {
        let [far, grid] = [self.distance, grid].map(|v| (v * 1e6).round() as i64);
        if grid > 0 {
            let over = far % grid;
            let next = if up { far + 2 * grid - over } else { far - grid - over };
            self.distance = (next.max(0) as f64 / 1e6).min(FURTHEST);
        }
    }
}
impl Tools {
    pub(super) fn guide_spreading(&mut self, doc: &mut dyn Picker) {
        let (Mode::Spread(ids), Some((root, from))) = (&self.mode, self.spreading.around) else { return };
        let lead = doc.spread_lead(root, ids, from, self.cursor, self.spreading.distance);
        self.spreading.stuck = lead.as_ref().is_none_or(|l| !l.clear);
        if let Some(lead) = lead.filter(|l| l.clear) {
            self.spreading.lead = Some(lead);
        }
    }
    pub(super) fn spread_down(&mut self, ids: Vec<u64>, raw: XY, at: XY, doc: &mut dyn Picker) -> Vec<Edit> {
        self.cursor = at;
        let Some((around, from)) = self.spreading.around else {
            self.spreading.around = doc.spread_start(raw, at);
            self.guide_spreading(doc);
            return vec![];
        };
        self.guide_spreading(doc);
        let Some(lead) = self.spreading.lead.take() else {
            doc.refuse("There is no room to spread the tracks there. Try a smaller distance or another place");
            return vec![];
        };
        let distance = self.spreading.distance;
        self.set_mode(Mode::Select);
        if lead.runs.is_empty() {
            doc.refuse("The tracks are that far apart already");
            return vec![];
        }
        self.selection.clear();
        vec![Edit::SpreadTracks { ids, around, from, to: lead.aim, distance }]
    }
}

#[cfg(test)]
#[path = "spread_tool_tests.rs"]
mod tests;
