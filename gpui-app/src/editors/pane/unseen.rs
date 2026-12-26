//! Hidden pins, hidden fields and directive labels on sheets: KiCad has one switch of each for all sheets.
use super::*;
use crate::canvas::class::{DIRECTIVES, HIDDEN_FIELDS, HIDDEN_PINS};
use std::sync::atomic::{AtomicU16, Ordering::Relaxed};

const ALL: u16 = DIRECTIVES | HIDDEN_PINS | HIDDEN_FIELDS;
static VEIL: AtomicU16 = AtomicU16::new(HIDDEN_PINS | HIDDEN_FIELDS);

/// What of these a sheet that is opened now does not show.
pub(super) fn veil() -> u16 {
    VEIL.load(Relaxed)
}
fn taken(veiled: u16, now: u16) -> u16 {
    veiled & !ALL | now & ALL
}

impl Sheet {
    /// Have the scene show the hidden pins and fields as they are now, if it is to.
    pub(super) fn show_unseen(&mut self) {
        let shown = |bit| self.scene.veiled & bit == 0;
        let (pins, fields) = (shown(HIDDEN_PINS), shown(HIDDEN_FIELDS));
        if self.doc.path().extension().is_none_or(|e| e != "kicad_sch") || !(pins || fields) {
            if !self.scene.unseen.is_empty() {
                self.scene.unseen = Default::default();
            }
            return;
        }
        self.scene.unseen = self.doc.unseen(pins, fields).unwrap_or_else(|e| {
            eprintln!("The hidden pins and fields are not shown: {e}");
            vec![]
        }).into();
    }
}
impl KicadBloodPane {
    /// The same on every open sheet, and on those opened later.
    pub(super) fn veil_sheets(&mut self, veiled: u16) {
        VEIL.store(veiled & ALL, Relaxed);
        let here = self.sheets.get_mut(&EditorMode::Schematic).into_iter();
        for sheet in here.chain(self.parked_schematics.values_mut()) {
            sheet.scene.veiled = taken(sheet.scene.veiled, veiled);
            sheet.show_unseen();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DIRECTIVES, HIDDEN_PINS, taken};
    use crate::canvas::class::GRID;

    #[test]
    fn the_other_switches_of_a_sheet_stay() {
        assert_eq!(taken(GRID | HIDDEN_PINS, DIRECTIVES), GRID | DIRECTIVES);
        assert_eq!(taken(DIRECTIVES, GRID), 0);
    }
}
