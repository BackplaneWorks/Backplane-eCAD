//! KiCad's Change Track Width and Switch Track to Next or Previous Layer, for tracks that are there already.
use super::*;
use crate::editors::tools::Edit;

impl KicadBloodPane {
    /// Those at hand without the locked ones, and whether they were only under the cursor.
    fn tracks_at_hand(&mut self) -> Result<bool, String> {
        let pointed = self.sheet()?.tools.selection.is_empty();
        self.at_hand()?;
        self.leave_locked()?;
        Ok(pointed)
    }
    fn change_tracks(&mut self, changes: Vec<(u64, String, String)>, pointed: bool) -> Result<(), String> {
        self.apply(&[Edit::SetProperties { changes }])?;
        if pointed {
            self.sheet()?.tools.selection.clear();
        }
        Ok(())
    }

    /// The selected tracks and vias get the sizes that are set for the next ones.
    pub(super) fn size_tracks(&mut self) -> Result<(), String> {
        let pointed = self.tracks_at_hand()?;
        let sheet = self.sheet()?;
        let (rules, own, path) = (&sheet.tools.rules, sheet.tools.own_sizes, sheet.doc.path().to_owned());
        let (mut width, mut via) = (rules.width, (rules.via_size, rules.via_drill));
        if !own {
            // Without a choice of one's own it is the default net class, as in KiCad, whatever net they are on.
            if let Some(&[w]) = routing::sizes(&path, "Track width").0.as_deref() {
                width = w;
            }
            if let Some(&[size, drill]) = routing::sizes(&path, "Via size").0.as_deref() {
                via = (size, drill);
            }
        }
        // The form of Edit Tracks & Vias knows what the net classes and rules ask for.
        self.open_bulk(bulk::Kind::Tracks)?;
        let changes = self.bulk.take().map(|form| form.resized(width, via)).unwrap_or_default();
        let count = changes.iter().map(|c| c.0).collect::<std::collections::BTreeSet<_>>().len();
        if count == 0 {
            return Err("Select tracks or vias first".into());
        }
        self.change_tracks(changes, pointed)?;
        self.message = Some(format!("Sizes set for {}", if count == 1 { "1 track or via".into() } else { format!("{count} tracks and vias") }));
        Ok(())
    }

    /// The active layer goes one on, and the selected tracks to that layer. Vias stay as they are.
    pub(super) fn step_tracks(&mut self, forward: bool) -> Result<(), String> {
        if self.sheet()?.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        // With no track there KiCad still changes the active layer.
        let pointed = self.tracks_at_hand();
        let before = self.sheet()?.tools.layer.clone();
        self.step_layer(forward)?;
        let sheet = self.sheet()?;
        let layer = sheet.tools.layer.clone();
        let Ok(pointed) = pointed else { return Ok(()) };
        if layer == before {
            return Ok(());
        }
        let mut changes = vec![];
        for id in sheet.tools.selection.clone() {
            if sheet.doc.kind(id)?.0 == "track" {
                changes.push((id, "Layer".to_owned(), layer.clone()));
            }
        }
        if changes.is_empty() {
            if pointed {
                sheet.tools.selection.clear();
            }
            return Ok(());
        }
        let count = changes.len();
        self.change_tracks(changes, pointed)?;
        self.message = Some(format!("{} now on {layer}", routing::many(count, "track")));
        Ok(())
    }
}
