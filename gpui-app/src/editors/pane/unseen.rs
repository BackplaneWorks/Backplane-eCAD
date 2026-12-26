//! Hidden pins, hidden fields, directive labels and the marks of pins with alternates on sheets: KiCad has one switch of each for all sheets.
use super::*;
use crate::canvas::class::{DIRECTIVES, HIDDEN_FIELDS, HIDDEN_PINS, PIN_ICONS};
use std::sync::atomic::{AtomicU16, Ordering::Relaxed};

const ALL: u16 = DIRECTIVES | HIDDEN_PINS | HIDDEN_FIELDS | PIN_ICONS;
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
        let (pins, fields, icons) = (shown(HIDDEN_PINS), shown(HIDDEN_FIELDS), shown(PIN_ICONS));
        if self.doc.path().extension().is_none_or(|e| e != "kicad_sch") || !(pins || fields || icons) {
            if !self.scene.unseen.is_empty() {
                self.scene.unseen = Default::default();
            }
            return;
        }
        let read = |what: Result<Vec<_>, String>| what.unwrap_or_else(|e| {
            eprintln!("What a sheet does not show by itself is not shown: {e}");
            vec![]
        });
        let mut all = if icons { read(self.doc.pin_icons()) } else { vec![] };
        all.extend(read(self.doc.unseen(pins, icons, fields)));
        // Most sheets have none of these.
        if !all.is_empty() || !self.scene.unseen.is_empty() {
            self.scene.unseen = all.into();
        }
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
