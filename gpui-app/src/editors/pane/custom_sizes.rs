//! KiCad's Custom Track/Via Size: the first size of the tool in hand is asked for, and Tab goes on to the next.
use super::*;

/// The sizes of tracks and vias in hand, and whether the person chose them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sizes {
    mm: [f64; 5],
    own: bool,
    own_pair: bool,
    running: Option<f64>,
    lent_pair: Option<(f64, f64)>,
}
impl Sizes {
    fn of(tools: &Tools) -> Self {
        let r = &tools.rules;
        Self {
            mm: [r.width, r.via_size, r.via_drill, r.pair_width, r.pair_gap],
            own: tools.own_sizes,
            own_pair: tools.own_pair_sizes,
            running: tools.running,
            lent_pair: tools.lent_pair,
        }
    }
    fn put_back(self, tools: &mut Tools) {
        let r = &mut tools.rules;
        [r.width, r.via_size, r.via_drill, r.pair_width, r.pair_gap] = self.mm;
        (tools.own_sizes, tools.own_pair_sizes, tools.running, tools.lent_pair) =
            (self.own, self.own_pair, self.running, self.lent_pair);
    }
}

impl KicadBloodPane {
    pub(super) fn ask_sizes(&mut self) -> Result<(), String> {
        let unit = self.ui.status_bar.unit();
        let tools = &mut self.board()?.0.tools;
        if !matches!(tools.mode(), Mode::Route | Mode::Pair | Mode::Via) {
            return Err("Take the tool for tracks or vias first".into());
        }
        let Some(first) = tool_options::typed(tools, true).into_iter().next() else { return Ok(()) };
        let (value, before) = (first.value(tools, unit), Sizes::of(tools));
        self.ask(Ask::Option(first), value);
        self.sizes_before = Some(before);
        Ok(())
    }
    /// A size that makes no sense stays there to be put right, or taken back with Esc.
    pub(super) fn ask_again(&mut self, option: Opt, value: String, before: Option<Sizes>) {
        self.ask(Ask::Option(option), value);
        self.sizes_before = before;
    }
    /// Esc: nothing of what was typed since `Q` holds, as after Cancel in KiCad's dialog.
    pub(super) fn put_sizes_back(&mut self) -> Result<(), String> {
        let Some(before) = self.sizes_before.take() else { return Ok(()) };
        before.put_back(&mut self.sheet()?.tools);
        self.sized_anew()
    }
    /// A track or pair being drawn finds its way again with the sizes there are now.
    pub(super) fn sized_anew(&mut self) -> Result<(), String> {
        if self.mode() == EditorMode::Pcb && self.sheet()?.tools.routing() { self.guide_on() } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::{Opt, Sizes, Tools};
    use core::prelude::v1::test;

    /// Control case: on a track of 0.6 mm, Tab over the width, typed or not, and then Esc.
    #[test]
    fn sizes_taken_back_are_as_if_never_asked() {
        for typed in ["0.6", "0.413"] {
            let mut t = Tools::default();
            t.running = Some(0.6);
            let before = Sizes::of(&t);
            Opt::TrackWidth.set(&mut t, typed, crate::engine::LengthUnit::Mm).unwrap();
            Opt::ViaSize.set(&mut t, "0.9", crate::engine::LengthUnit::Mm).unwrap();
            assert!(t.own_sizes && t.running.is_none() && t.rules.via_size == 0.9);
            before.put_back(&mut t);
            assert_eq!(Sizes::of(&t), before);
            assert_eq!((t.track_width(), t.own_sizes), (0.6, false));
        }
    }

    #[test]
    fn sizes_taken_back_restores_own_and_own_pair_independently() {
        for (init_own, init_pair) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut t = Tools::default();
            t.own_sizes = init_own;
            t.own_pair_sizes = init_pair;
            t.rules.pair_width = 0.15;
            t.rules.pair_gap = 0.18;
            let before = Sizes::of(&t);
            Opt::PairWidth.set(&mut t, "0.22/0.25", crate::engine::LengthUnit::Mm).unwrap();
            assert!(t.own_pair_sizes);
            assert_eq!(t.own_sizes, init_own);
            before.put_back(&mut t);
            assert_eq!(Sizes::of(&t), before);
            assert_eq!((t.own_sizes, t.own_pair_sizes), (init_own, init_pair));
        }
    }
}
