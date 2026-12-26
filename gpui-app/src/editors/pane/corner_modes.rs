//! KiCad's keys for the way tracks bend, while the tool that draws them is in hand.
use super::*;

/// `Ctrl+W` closes a tab and `Ctrl+Shift+W` a pane at any other time.
pub(super) fn while_routing(key: &str, cmd: bool, shift: bool, alt: bool) -> Option<Command> {
    Some(Command::TrackCorners(match (key, cmd, shift, alt) {
        ("/", true, _, false) => None,
        ("w", true, false, false) => Some(Corners::Sharp45),
        ("w", true, false, true) => Some(Corners::Sharp90),
        ("w", true, true, false) => Some(Corners::Round45),
        ("w", false, false, true) => Some(Corners::Round90),
        _ => return Option::None,
    }))
}

impl KicadBloodPane {
    pub(super) fn bend_tracks(&mut self, to: Option<Corners>) -> Result<(), String> {
        let tools = &mut self.board()?.0.tools;
        tools.corners = to.unwrap_or(tools.corners.next());
        self.message = Some(tools.corners.said().into());
        self.guide_on()
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Corners, while_routing};
    use core::prelude::v1::test;

    #[test]
    fn the_keys_are_kicads() {
        let of = |key, cmd, shift, alt| match while_routing(key, cmd, shift, alt) {
            Some(Command::TrackCorners(to)) => Some(to),
            _ => None,
        };
        assert_eq!(of("/", true, false, false), Some(None));
        assert_eq!(of("w", true, false, false), Some(Some(Corners::Sharp45)));
        assert_eq!(of("w", true, false, true), Some(Some(Corners::Sharp90)));
        assert_eq!(of("w", true, true, false), Some(Some(Corners::Round45)));
        assert_eq!(of("w", false, false, true), Some(Some(Corners::Round90)));
        // The width of tracks, and the way they bend first.
        assert_eq!([of("w", false, false, false), of("w", false, true, false), of("/", false, false, false)], [None; 3]);
    }
}
