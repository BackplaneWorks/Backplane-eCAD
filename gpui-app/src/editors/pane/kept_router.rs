//! How the router is set, kept between sessions as KiCad keeps `tools.pns` in its settings, by the same names. Until
//! something is changed here, it is as the person has it in KiCad.
use super::*;
use crate::editors::tools::{Tools, ViaSpans, Way};
use crate::editors::track_corners::Corners;
use serde_json::{Value, json};

const WAYS: [Way; 3] = [Way::Free, Way::Shove, Way::Walk];
const CORNERS: [Corners; 4] = [Corners::Sharp45, Corners::Round45, Corners::Sharp90, Corners::Round90];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Kept {
    way: Way,
    corners: Corners,
    keep_loops: bool,
    square_pads: bool,
    alone: bool,
    via_spans: ViaSpans,
    /// In mm.
    spread: f64,
}
impl Kept {
    fn of(t: &Tools) -> Self {
        Self { way: t.way, corners: t.corners, keep_loops: t.keep_loops, square_pads: t.square_pads, alone: t.alone, via_spans: t.via_spans, spread: t.spreading.distance }
    }
    fn set(&self, t: &mut Tools) {
        (t.way, t.corners, t.keep_loops, t.square_pads, t.alone, t.via_spans) = (self.way, self.corners, self.keep_loops, self.square_pads, self.alone, self.via_spans);
        t.spreading.distance = self.spread;
    }
    /// What is missing or makes no sense stays as it is in `usual`.
    fn read(v: &Value, usual: Self) -> Self {
        fn one<T: Copy>(v: &Value, all: &[T], usual: T) -> T {
            v.as_u64().and_then(|i| all.get(i as usize)).copied().unwrap_or(usual)
        }
        let yes = |key: &str, usual| v[key].as_bool().unwrap_or(usual);
        Self {
            way: one(&v["mode"], &WAYS, usual.way),
            corners: one(&v["corner_mode"], &CORNERS, usual.corners),
            keep_loops: !yes("remove_loops", !usual.keep_loops),
            square_pads: yes("orthogonal_pad_entry", usual.square_pads),
            alone: !yes("keep_diff_pair_coupling_when_dragging", !usual.alone),
            via_spans: one(&v["via_span_mode"], &ViaSpans::ALL, usual.via_spans),
            spread: v["spread_tracks_distance"].as_i64().filter(|d| (0..=100_000_000).contains(d)).map_or(usual.spread, |d| d as f64 / 1e6),
        }
    }
    fn write(&self) -> Value {
        let place = |found: Option<usize>| found.unwrap_or(0);
        json!({
            "mode": place(WAYS.iter().position(|w| *w == self.way)),
            "corner_mode": place(CORNERS.iter().position(|c| *c == self.corners)),
            "remove_loops": !self.keep_loops,
            "orthogonal_pad_entry": self.square_pads,
            "keep_diff_pair_coupling_when_dragging": !self.alone,
            "via_span_mode": place(ViaSpans::ALL.iter().position(|s| *s == self.via_spans)),
            "spread_tracks_distance": (self.spread * 1e6).round() as i64,
        })
    }
}
/// What KiCad itself has: `tools.pns` of `pcbnew.json`.
fn of_kicad() -> Value {
    if cfg!(test) {
        return Value::Null;
    }
    let file = crate::editors::lib_tables::settings_folder().ok().map(|d| d.join("10.99").join("pcbnew.json"));
    let all: Value = file.and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    all["tools"]["pns"].clone()
}
impl KicadBloodPane {
    /// A board that has just been opened gets what is kept, and what is changed on it is kept.
    pub(super) fn keep_router(&mut self) {
        let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) else { return };
        let (board, now) = (sheet.doc.handle(), Kept::of(&sheet.tools));
        match &self.kept_router {
            Some((of, kept)) if *of == board => {
                if *kept == now {
                    return;
                }
                super::choices::save("router", &now.write());
                self.kept_router = Some((board, now));
            }
            before => {
                let kept = match before {
                    Some((_, kept)) => kept.clone(),
                    None => Kept::read(&super::choices::load("router"), Kept::read(&of_kicad(), now)),
                };
                kept.set(&mut sheet.tools);
                self.kept_router = Some((board, kept));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn the_router_is_kept_by_kicads_names() {
        let usual = Kept::of(&Tools::default());
        assert_eq!(Kept::read(&Value::Null, usual.clone()), usual);
        // As KiCad 17.4 writes it.
        let theirs = json!({"mode": 1, "corner_mode": 3, "remove_loops": false, "orthogonal_pad_entry": true, "keep_diff_pair_coupling_when_dragging": false, "via_span_mode": 2, "spread_tracks_distance": 250000});
        let own = Kept::read(&theirs, usual.clone());
        assert_eq!(own, Kept { way: Way::Shove, corners: Corners::Round90, keep_loops: true, square_pads: true, alone: true, via_spans: ViaSpans::Smallest, spread: 0.25 });
        assert_eq!(own.write(), theirs);
        let mut tools = Tools::default();
        own.set(&mut tools);
        assert_eq!(Kept::of(&tools), own);
        assert_eq!(Kept::read(&json!({"mode": 9, "corner_mode": "x", "spread_tracks_distance": -5}), usual.clone()), usual);
        // KiCad starts out as this does.
        assert_eq!(usual.write(), json!({"mode": 2, "corner_mode": 0, "remove_loops": true, "orthogonal_pad_entry": false, "keep_diff_pair_coupling_when_dragging": true, "via_span_mode": 0, "spread_tracks_distance": 0}));
    }
}
