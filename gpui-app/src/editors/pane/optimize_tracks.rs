//! KiCad's Optimize Selected Track(s).
use super::*;
use crate::engine::OptimizedTracks;

/// What the person reads after it.
fn said(t: OptimizedTracks) -> Result<String, String> {
    let kept = |n: usize, one: &str, more: &str| (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { more }));
    let left: Vec<String> = [
        kept(t.paired, "is half of a differential pair", "are halves of differential pairs"),
        kept(t.curved, "has an arc in it", "have an arc in them"),
        kept(t.locked, "is locked or part of a pattern", "are locked or part of a pattern"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let left = if left.is_empty() { String::new() } else { format!(". Left alone: {}", left.join(", ")) };
    match (t.done, t.same) {
        (0, 0) if left.is_empty() => Err("Select one or more tracks first".into()),
        (0, 0) => Err(format!("No track was optimized{left}")),
        (0, _) => Err(format!("Nothing to make simpler here{left}")),
        (1, _) => Ok(format!("1 track optimized{left}")),
        (n, _) => Ok(format!("{n} tracks optimized{left}")),
    }
}

impl KicadBloodPane {
    pub(super) fn optimize_tracks(&mut self) -> Result<(), String> {
        let tools = &mut self.board()?.0.tools;
        if tools.busy() {
            return Err("Finish what you are drawing first".into());
        }
        // The first one selected has the first choice where two want the same room.
        let (corners, ids): (_, Vec<u64>) = (tools.corners, tools.ordered());
        if ids.is_empty() {
            return said(OptimizedTracks::default()).map(|_| ());
        }
        self.apply(&[Edit::OptimizeTracks { ids, corners }])?;
        // As KiCad does, whatever came of it.
        let sheet = self.sheet()?;
        sheet.tools.selection.clear();
        self.message = Some(said(sheet.doc.optimized())?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{OptimizedTracks, said};
    use core::prelude::v1::test;

    #[test]
    fn it_tells_what_was_left() {
        let t = OptimizedTracks { done: 2, paired: 1, ..Default::default() };
        assert_eq!(said(t).unwrap(), "2 tracks optimized. Left alone: 1 is half of a differential pair");
        assert_eq!(said(OptimizedTracks { same: 1, ..Default::default() }).unwrap_err(), "Nothing to make simpler here");
        assert_eq!(said(OptimizedTracks { locked: 2, ..Default::default() }).unwrap_err(), "No track was optimized. Left alone: 2 are locked or part of a pattern");
        assert!(said(OptimizedTracks::default()).unwrap_err().starts_with("Select"));
    }
}
