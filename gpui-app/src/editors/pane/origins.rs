//! The board's two origins: where drill and placement files count from, and where the grid starts.
use super::*;
use crate::editors::sexpr::{Sexpr, list, num};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Drill,
    Grid,
}
impl Origin {
    fn key(self) -> &'static str {
        match self {
            Self::Drill => "aux_axis_origin",
            Self::Grid => "grid_origin",
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Drill => "Drill origin",
            Self::Grid => "Grid origin",
        }
    }
}

/// Two-pick state for `pcbnew.AlignAndDistribute.centerBetween{XY,X,Y}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CenterPick {
    pub axis: align::CenterAxis,
    pub first: Option<u64>,
    pub revision: u64,
    pub selection_hash: u64,
}

/// One-pick state for `common.Groups.selectNewGroupMember` (`pcb_group_tool.cpp:68`, `sch_group_tool.cpp:76`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupMemberPick {
    pub mode: EditorMode,
    pub group_id: u64,
    pub revision: u64,
}

/// What the next click on the board says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Waits {
    Origin(Origin),
    /// By which point the selection is moved or copied.
    Reference(by_reference::Held),
    /// The points of a line to mirror the selection about.
    Axis(mirror_axis::Axis),
    /// Two points for `pcbnew.PositionRelative.interactiveOffsetTool`.
    InteractiveOffset(interactive_offset::InteractiveOffsetPick),
    /// The start and end points of a microwave meander inductor.
    Inductor(microwave::InductorPick),
    /// The item, or the second one, whose limits are told.
    Item(resolution::Wanted),
    /// Two reference items whose midpoint centers the current PCB selection.
    CenterBetween(CenterPick),
    /// Click a top-level board or schematic item to add it to a target group.
    GroupMember(GroupMemberPick),
    /// Click a schematic wire, label, junction, or pin to add a SPICE voltage/current probe.
    SimProbe,
    /// Click a schematic symbol to add a SPICE component tuner.
    SimTune,
}

/// `setup` with this origin where KiCad writes it. None when it is there already.
fn moved(setup: &Sexpr, origin: Origin, to: XY) -> Option<Sexpr> {
    let to = to.map(|v| (v * 1e6).round() / 1e6 + 0.);
    if setup.xy(origin.key()).unwrap_or_default() == to {
        return None;
    }
    let mut setup = setup.clone();
    let items = setup.items_mut();
    items.retain(|n| n.key() != origin.key());
    // KiCad leaves out one at the page's corner.
    if to != [0.; 2] {
        let after = |n: &Sexpr| {
            matches!(n.key(), "drill_symbol_profile" | "pcbplotparams") || origin == Origin::Drill && n.key() == Origin::Grid.key()
        };
        let at = items.iter().position(after).unwrap_or(items.len());
        items.insert(at, list(origin.key(), to.map(num)));
    }
    Some(setup)
}

impl Sheet {
    /// Read where the origins are now, for the grid and their marks.
    pub(super) fn show_origins(&mut self) {
        let setup = self.doc.section("setup").ok();
        let of = |o: Origin| setup.as_ref().and_then(|s| s.xy(o.key())).unwrap_or_default();
        (self.view.drill_at, self.view.grid_at) = (of(Origin::Drill), of(Origin::Grid));
    }
    /// Where a click goes: a point of an item close by, or else the grid. Shift leaves out the
    /// items and Ctrl the grid.
    pub(super) fn aimed(&self, raw: XY, mods: Mods) -> XY {
        let only_layer = if self.view.snap_all_layers { None } else { self.scene.active_layer };
        let near = if mods.shift { None } else { self.scene.anchor_on(raw, 10. / self.view.px_per_mm(), only_layer) };
        near.unwrap_or_else(|| if mods.ctrl { raw } else { self.view.snap(raw) })
    }
}

impl Sheet {
    /// The point that a click or the pointer means to the tool in hand.
    pub(super) fn meant(&mut self, raw: XY, mods: Mods) -> XY {
        if self.tools.takes_points() {
            let at = self.aimed(raw, mods);
            self.view.magnet = Some(at);
            return at;
        }
        self.view.magnet = None;
        self.view.snap(raw)
    }
}

/// Whether an active `Waits` interaction must be cancelled before handling a pointer event.
fn should_drop_wait(waits: Waits, editor_mode: EditorMode, mode: &Mode, busy: bool) -> bool {
    let right_editor = match waits {
        Waits::SimProbe | Waits::SimTune => editor_mode == EditorMode::Schematic,
        Waits::GroupMember(pick) => editor_mode == pick.mode,
        _ => editor_mode == EditorMode::Pcb,
    };
    !right_editor || *mode != Mode::Select || busy
}

impl KicadBloodPane {
    /// Install a new `Waits` tool, always clearing any prior transient axis/inductor/highlight
    /// overlay on the active sheet without disturbing the current selection.
    pub(super) fn begin_wait(&mut self, next: Waits) {
        if let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) {
            (sheet.view.magnet, sheet.axis, sheet.inductor_preview) = (None, None, false);
            sheet.bright.clear();
        }
        if let Some(sheet) = self.sheets.get_mut(&EditorMode::Schematic) {
            sheet.bright.clear();
        }
        self.placing = Some(next);
    }

    /// The next click says where the origin goes.
    pub(super) fn take_origin(&mut self, origin: Origin) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("This works on a board".into());
        }
        let sheet = self.sheet()?;
        sheet.tools.cancel();
        sheet.tools.set_mode(Mode::Select);
        self.begin_wait(Waits::Origin(origin));
        self.message = Some(format!("{}: click its new place. Shift leaves out items, Ctrl the grid, Esc cancels", origin.name()));
        Ok(())
    }
    pub(super) fn put_origin(&mut self, origin: Origin, to: XY) -> Result<(), String> {
        self.placing = None;
        if self.mode() != EditorMode::Pcb {
            return Err("This works on a board".into());
        }
        let unit = self.ui.status_bar.unit();
        let sheet = self.sheet()?;
        sheet.view.magnet = None;
        let name = origin.name();
        let Some(setup) = moved(&sheet.doc.section("setup")?, origin, to) else {
            self.message = Some(format!("{name} is there already"));
            return Ok(());
        };
        sheet.doc.put_sections(name, &[setup])?;
        self.refresh(EditorMode::Pcb)?;
        self.message = Some(match to {
            [0., 0.] => format!("{name} is at the page's corner again"),
            [x, y] => format!("{name} at {}, {}", ui::format_coord(x, unit), ui::format_coord(y, unit)),
        });
        Ok(())
    }
    /// The pointer moved or clicked while an origin or a reference point waits for its place. True when that was all.
    pub(super) fn aim_origin(&mut self, raw: XY, mods: Mods, click: bool, cx: &mut Context<Self>) -> bool {
        let Some(waits) = self.placing else { return false };
        let editor_mode = self.mode();
        let Ok(sheet) = self.sheet() else { return false };
        // Another page, tool, or active paste/drag phase ends it.
        if should_drop_wait(waits, editor_mode, sheet.tools.mode(), sheet.tools.busy()) {
            self.drop_origin();
            return false;
        }
        if matches!(waits, Waits::SimProbe | Waits::SimTune) {
            if waits == Waits::SimProbe && self.after_names(live_probe::Later::SimProbe(raw, click)) {
                cx.notify();
                return true;
            }
            let done = match waits {
                Waits::SimProbe => self.aim_sim_probe(raw, click),
                Waits::SimTune => self.aim_sim_tune(raw, click),
                _ => Ok(()),
            };
            self.say(done);
            return true;
        }
        if let Waits::Item(wanted) = waits {
            let done = self.aim_item(wanted, raw, click, cx);
            self.say(done);
            return true;
        }
        if let Waits::CenterBetween(pick) = waits {
            let done = self.aim_center_between(pick, raw, click);
            self.say(done);
            return true;
        }
        if let Waits::GroupMember(pick) = waits {
            let done = self.aim_pick_group_member(pick, raw, click);
            self.say(done);
            return true;
        }
        let at = sheet.aimed(raw, mods);
        sheet.view.magnet = Some(at);
        if let Waits::Axis(axis) = waits {
            let done = self.aim_axis(axis, raw, at, mods, click);
            self.say(done);
        } else if let Waits::InteractiveOffset(pick) = waits {
            let done = self.aim_interactive_offset(pick, raw, at, click);
            self.say(done);
        } else if let Waits::Inductor(pick) = waits {
            let done = self.aim_inductor(pick, raw, at, mods, click);
            self.say(done);
        } else if click {
            let done = match waits {
                Waits::Origin(origin) => self.put_origin(origin, at),
                Waits::Reference(held) => self.hold_by(held, at, cx),
                Waits::Axis(_)
                | Waits::InteractiveOffset(_)
                | Waits::Inductor(_)
                | Waits::Item(_)
                | Waits::CenterBetween(_)
                | Waits::GroupMember(_)
                | Waits::SimProbe
                | Waits::SimTune => Ok(()),
            };
            self.say(done);
        }
        true
    }
    /// Stop waiting for a click. True when something waited.
    pub(super) fn drop_origin(&mut self) -> bool {
        self.drop_origin_with_reopen(false)
    }
    /// Stop waiting for a click due to an explicit `Esc`, reopening the simulator panel when
    /// returning from `SimProbe` or `SimTune`.
    pub(super) fn drop_origin_on_escape(&mut self) -> bool {
        self.drop_origin_with_reopen(true)
    }
    fn drop_origin_with_reopen(&mut self, reopen_sim: bool) -> bool {
        let Some(waited) = self.placing.take() else { return false };
        if let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) {
            (sheet.view.magnet, sheet.axis, sheet.inductor_preview) = (None, None, false);
            sheet.bright.clear();
            if matches!(waited, Waits::Reference(by_reference::Held { pointed: true, .. }))
                || matches!(waited, Waits::Axis(axis) if axis.pointed())
                || matches!(waited, Waits::InteractiveOffset(pick) if pick.pointed)
            {
                sheet.tools.selection.clear();
            }
        }
        if let Some(sheet) = self.sheets.get_mut(&EditorMode::Schematic) {
            sheet.bright.clear();
        }
        if reopen_sim
            && matches!(waited, Waits::SimProbe | Waits::SimTune)
            && self.mode() == EditorMode::Schematic
        {
            self.spice_sim.is_open = true;
        }
        self.message = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Origin, moved};
    use crate::{editors::sexpr::parse, engine::Document};

    #[test]
    fn an_origin_goes_where_kicad_writes_it() {
        let setup = parse("(setup (filling no) (grid_origin 5 6) (pcbplotparams (mode 1)))").unwrap();
        let one = moved(&setup, Origin::Drill, [10.0000004, -2.5]).unwrap();
        assert_eq!(one.compact(), "(setup (filling no) (aux_axis_origin 10 -2.5) (grid_origin 5 6) (pcbplotparams (mode 1)))");
        assert_eq!(moved(&one, Origin::Drill, [10., -2.5]), None);
        let none = moved(&one, Origin::Grid, [0., 0.]).unwrap();
        assert_eq!(none.compact(), "(setup (filling no) (aux_axis_origin 10 -2.5) (pcbplotparams (mode 1)))");
        assert_eq!(moved(&none, Origin::Grid, [0., 0.]), None);
        let last = moved(&parse("(setup)").unwrap(), Origin::Grid, [1., 2.]).unwrap();
        assert_eq!(last.compact(), "(setup (grid_origin 1 2))");
    }

    #[test]
    fn waits_drop_when_paste_or_busy_phase_is_active() {
        let mut tools = super::Tools::default();
        let origin = super::Waits::Origin(Origin::Drill);
        assert!(!super::should_drop_wait(origin, super::EditorMode::Pcb, tools.mode(), tools.busy()));
        assert!(!super::should_drop_wait(super::Waits::SimProbe, super::EditorMode::Schematic, tools.mode(), tools.busy()));
        assert!(super::should_drop_wait(super::Waits::SimProbe, super::EditorMode::Pcb, tools.mode(), tools.busy()));
        assert!(!super::should_drop_wait(super::Waits::SimTune, super::EditorMode::Schematic, tools.mode(), tools.busy()));
        let pcb_gm = super::Waits::GroupMember(super::GroupMemberPick {
            mode: super::EditorMode::Pcb,
            group_id: 1,
            revision: 0,
        });
        let sch_gm = super::Waits::GroupMember(super::GroupMemberPick {
            mode: super::EditorMode::Schematic,
            group_id: 2,
            revision: 0,
        });
        assert!(!super::should_drop_wait(pcb_gm, super::EditorMode::Pcb, tools.mode(), tools.busy()));
        assert!(super::should_drop_wait(pcb_gm, super::EditorMode::Schematic, tools.mode(), tools.busy()));
        assert!(!super::should_drop_wait(sch_gm, super::EditorMode::Schematic, tools.mode(), tools.busy()));
        assert!(super::should_drop_wait(sch_gm, super::EditorMode::Pcb, tools.mode(), tools.busy()));
        // Holding a clip (Gap/Stub/Polygon/Ctrl+V) keeps Mode::Select but enters Phase::Paste.
        tools.hold("(kicad_pcb)".into(), vec![], [0.0, 0.0]);
        assert_eq!(*tools.mode(), super::Mode::Select);
        assert!(tools.busy());
        assert!(super::should_drop_wait(origin, super::EditorMode::Pcb, tools.mode(), tools.busy()));
        assert!(super::should_drop_wait(origin, super::EditorMode::Schematic, tools.mode(), false));
        assert!(super::should_drop_wait(super::Waits::SimProbe, super::EditorMode::Schematic, tools.mode(), tools.busy()));
    }

    /// Both origins move on a real board and an undo gives back the same bytes.
    #[test]
    #[ignore = "requires KICAD_TEST_BOARD, KICAD_TEST_OUT and the real Blood library"]
    fn origins_on_a_real_board() {
        let env = |k: &str| std::path::PathBuf::from(std::env::var_os(k).unwrap());
        let mut doc = Document::open(&env("KICAD_TEST_BOARD")).unwrap();
        let before = doc.text().unwrap();
        for (origin, to) in [(Origin::Drill, [12.345678, -3.5]), (Origin::Grid, [100.1, 50.2])] {
            let setup = moved(&doc.section("setup").unwrap(), origin, to).unwrap();
            doc.put_sections(origin.name(), &[setup]).unwrap();
            assert_eq!(doc.section("setup").unwrap().xy(origin.key()), Some(to));
        }
        let after = doc.text().unwrap();
        println!("result: {} lines become {}", before.lines().count(), after.lines().count());
        std::fs::write(env("KICAD_TEST_OUT").join("origins.kicad_pcb"), &after).unwrap();
        doc.undo().unwrap();
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == before);
    }
}
