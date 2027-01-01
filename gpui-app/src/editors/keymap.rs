//! KiCad's default hotkeys. Which command a key means depends on the editor (`B` draws a bus in a
//! schematic and fills zones on a board).
//! Ctrl+Shift+Z is redo in both editors, so a board's zone tool is on Shift+Z.
//! Both editors also accept Backplane's comment shortcut when the host hasn't reserved it.
use crate::ui::EditorMode;
use gpui::{Keystroke, Modifiers};
use super::pane::finish_route::Taking;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Schematic,
    Pcb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Cancel,
    Finish,
    StepBack,
    /// The last number or letters of the selected labels or texts, or with `place` 1 those before them.
    Increment { by: i64, place: usize },
    Delete,
    Move,
    Drag,
    /// A corner of a track at any angle.
    DragFree,
    Duplicate,
    Cut,
    Copy,
    CopyText,
    Paste,
    PasteSpecial,
    NetNavigator,
    FindNet,
    /// The next item on the net that stands out, or the one before.
    NetItem(bool),
    Rotate,
    RotateBack,
    /// To any angle, with the pointer or typed.
    RotateFreely,
    Flip,
    FlipVertical,
    /// On the side they are on, which X and Y do on sheets.
    MirrorAcross,
    MirrorDown,
    /// About a line that two clicks draw.
    MirrorAbout,
    /// Tracks take the width of the one they start on, or do not.
    StartingWidth,
    /// The key of a tool starts at the cursor, or only takes the tool up.
    FirstKey,
    /// Tracks leave and enter pads straight along the pad's axes, or do not.
    SquarePads,
    /// Which via a change of layer makes while routing. None: the next of the three.
    ViaSpan(Option<super::tools::ViaSpans>),
    /// The selected tracks move aside from one that is clicked.
    SpreadTracks,
    /// How far apart they move: asked for, or a grid step more or less.
    SpreadDistance(Option<bool>),
    Properties,
    Place,
    Wire,
    Bus,
    Label,
    GlobalLabel,
    HierLabel,
    ClassFlag,
    Sheet,
    SheetPin,
    AllSheetPins,
    /// Pins of a sheet with no label inside go away.
    CleanSheetPins,
    /// Pins of all sheets beside the labels inside.
    SyncSheetPins,
    NetClass,
    NextUnit,
    /// The slanted end of a wire on a bus.
    BusEntry,
    /// A net out of the bus selected, with its label.
    Unfold,
    SwapPlaces,
    SwapPins,
    SwapPinLabels,
    /// On each of the pins chosen: a wire, a cross or a label.
    OnPins(super::tools::Helper),
    SwapUnitLabels,
    ChangeText(super::tools::Becomes),
    Junction,
    NoConnect,
    Text,
    TextBox,
    Table,
    Barcode,
    Point,
    DrillMap,
    DrillChart,
    StackupTable,
    Picture,
    Route,
    RoutePair,
    TuneLength,
    TunePair,
    TuneSkew,
    Via,
    Posture,
    /// At what angles lines run, or the next of these.
    LineMode(Option<super::line_modes::Lines>),
    /// What an arc keeps when one of its points is pulled, or the next of these.
    ArcMode(Option<super::arc_edit::ArcEdit>),
    /// Draw arcs this way, or the next one.
    DrawArcs(Option<super::arc_draw::ArcDraw>),
    /// The other one of the two arcs that the points of the one being drawn leave.
    TurnArc,
    /// The arrows of the dimension being drawn point the other way.
    SwitchArrows,
    Zone,
    FillZones,
    RuleArea,
    Line,
    Measure,
    Dimension,
    Highlight,
    ToggleNetHighlight,
    ToggleLastNetHighlight,
    ClearHighlight,
    Find,
    FindNext,
    FindPrevious,
    Replace,
    GroupItems,
    UngroupItems,
    AddToGroup,
    RemoveFromGroup,
    EnterGroup,
    LeaveGroup,
    EditReference,
    EditValue,
    EditFootprint,
    ShowDatasheet,
    EditInEditor,
    EditInLibrary,
    ClearLocalRatsnest,
    ChangeSymbol,
    UpdateSymbols,
    ChangeFootprint,
    UpdateFootprints,
    SelectAll,
    Undo,
    Redo,
    /// A file from the system's dialog, on every page.
    Open,
    Save,
    SaveAs,
    SaveCopy,
    Revert,
    UpgradeFormat,
    Fit,
    FitSelection,
    ZoomIn,
    ZoomOut,
    GridNext,
    GridPrevious,
    Units,
    ResetOrigin,
    PlanView,
    PlanCorridor,
    PlanPlane,
    FrontLayer,
    BackLayer,
    InnerLayer(u8),
    Page(EditorMode),
    UpdatePcb,
    UpdateSchematic,
    Palette,
    ListHotkeys,
    Print,
    Export,
    SelectGroup,
    SelectConnection,
    AddCorner,
    RemoveCorner,
    UnfillAll,
    MergeZones,
    CutZone,
    SimilarZone,
    CopyZone,
    SelectUnconnected,
    /// What was last drawn on a sheet, once more below it.
    RepeatLast,
    /// The fields of symbols where there is room for them.
    AutoplaceFields,
    GrabUnconnected,
    MoveEach,
    /// The selection by a point of it that is clicked first.
    MoveByPoint,
    CopyByPoint,
    /// A footprint by its reference.
    FindToMove,
    /// Fewer corners in the selected tracks.
    OptimizeTracks,
    MatchProperties,
    /// The selected footprints side by side.
    PackToMove,
    Skip,
    LayerToggle,
    /// The next preset of the two layers that `LayerToggle` goes between.
    NextLayerPair,
    /// Of the lines being drawn: thicker, or thinner.
    LineWidth { up: bool },
    /// Ask for the width of tracks and the size of vias.
    CustomSizes,
    /// How tracks bend: this way, or the next one there is.
    TrackCorners(Option<super::track_corners::Corners>),
    /// Of the meanders that make a track longer.
    BumpStep { spacing: bool, up: bool },
    /// Of the track being drawn: on to the nearest open end, or go on from there.
    AttemptFinish,
    RouteFromEnd,
    RouteSelected(super::pane::finish_route::Taking),
    /// Pick connections and draw the way they take, or just route what is selected.
    SketchRoute,
    SketchSelected,
    BlindVia,
    MicroVia,
    ViaTo(super::pane::ViaSort),
    /// Microvia stacks: at the end of a track, placed, and out of what is selected.
    StackHere,
    StackPlace,
    StackFrom,
    /// Via stitching areas, and all that is generated.
    StitchArea,
    StitchExclude,
    StitchClear,
    RebuildAll,
    RebuildTuning,
    /// Makes the selected pad the first end of its net chain, or the second.
    TerminalPad { second: bool },
    RebuildSelected,
    MoveExactly,
    PositionRelative,
    CreateArray,
    ImportGraphics,
    SelectNet,
    DeselectNet,
    Unroute,
    DeleteFull,
    ToggleLock,
    Lock,
    Unlock,
    WidthNext,
    WidthPrevious,
    ViaNext,
    ViaPrevious,
    LayerNext,
    /// The selected tracks go to the copper layer after or before the active one, which goes there too.
    TracksToNext,
    TracksToPrevious,
    /// The selected tracks and vias take the sizes that the next ones would have.
    TracksSized,
    LayerPrevious,
    HighContrastMode,
    HighContrastModeCycle,
    FlipBoard,
    ToggleCursor,
    CursorSmall,
    CursorFull,
    Cursor45,
    MagneticSnapActiveLayer,
    MagneticSnapAllLayers,
    MagneticSnapToggle,
    ToggleGridOverrides,
    /// Everything of a sort in a list below the drawing.
    Search,
    ToggleSmartGuides,
    GridFast1,
    GridFast2,
    GridFastCycle,
    ImperialUnits,
    TogglePolarCoords,
    ZoomCenter,
    ZoomTool,
    UndoZoom,
    RedoZoom,
    TrackDisplayMode,
    ViaDisplayMode,
    PadDisplayMode,
    GraphicOutlines,
    TextOutlines,
    LayerAlphaInc,
    LayerAlphaDec,
    RatsnestLineMode,
    /// Which nets have their missing connections shown.
    NetLines(super::pane::hidden_nets::Lines),
    RatsnestModeCycle,
    LocalRatsnestTool,
    NetColorModeCycle,
    ZoneDisplayFilled,
    ZoneDisplayOutlines,
    ZoneDisplayFractured,
    ZoneDisplayTriangulated,
    ZoneDisplayToggle,
    CursorStep { dx: i8, dy: i8, fast: bool },
    CursorClick,
    CursorDblClick,
    ToggleBoundingBoxes,
    ShowErcErrors,
    ShowErcWarnings,
    ShowErcExclusions,
    AnnotateAuto,
    /// The same document again in a new pane.
    SplitRight,
    SplitDown,
    /// The schematic, the board or the 3D view in a new pane.
    Beside(EditorMode),
    /// The same document again in another window of the system.
    NewWindow,
    /// The schematic, the board or the 3D view in another window.
    InWindow(EditorMode),
    ClosePane,
    NextPane,
    NextTab,
    PreviousTab,
    CloseTab,
    /// The host opens its comment window, see `pane::comment`.
    Comment,
}
impl Command {
    /// These work on every page.
    pub fn of_panes(self) -> bool {
        use Command::*;
        matches!(self, Open | ListHotkeys | SplitRight | SplitDown | Beside(_) | NewWindow | InWindow(_) | ClosePane | NextPane | NextTab | PreviousTab | CloseTab)
    }
}

const MAC: bool = cfg!(target_os = "macos");

/// Whether the modifier of commands is held: Command on a Mac, else Ctrl.
pub fn primary(m: Modifiers) -> bool {
    primary_on(m, MAC)
}
fn primary_on(m: Modifiers, mac: bool) -> bool {
    if mac { m.platform } else { m.control }
}
/// Whether a modifier is held that no command here has: Ctrl on a Mac, Super or the Windows key elsewhere.
/// Such a key is never the key without it, so Ctrl+Z on a Mac is not Z.
pub fn foreign(m: Modifiers) -> bool {
    foreign_on(m, MAC)
}
fn foreign_on(m: Modifiers, mac: bool) -> bool {
    if mac { m.control } else { m.platform }
}

/// What a key types into a field. On a Mac Option is how many keyboards type `{ } ~ | \ [ ] @`; elsewhere
/// Alt with a key is a command, and AltGr does not count as Alt.
pub fn typed(k: &Keystroke) -> Option<String> {
    typed_on(k, MAC)
}
fn typed_on(k: &Keystroke, mac: bool) -> Option<String> {
    let m = k.modifiers;
    if primary_on(m, mac) || foreign_on(m, mac) && mac || m.alt && !mac {
        return None;
    }
    k.key_char.clone().filter(|c| !c.is_empty() && !c.chars().any(char::is_control))
}

/// The command of a key as it was pressed. `busy`: a tool other than selecting is in hand, or has begun something,
/// so that on a Mac its Delete key, which is `backspace`, takes back the last step and deletes nothing.
pub fn pressed(kind: Kind, k: &Keystroke, busy: bool) -> Option<Command> {
    pressed_on(kind, k, busy, MAC)
}
fn pressed_on(kind: Kind, k: &Keystroke, busy: bool, mac: bool) -> Option<Command> {
    let m = k.modifiers;
    if foreign_on(m, mac) {
        // The system keeps Command+Tab for itself, and everything else there turns tabs with Ctrl.
        return match (mac && !m.platform && !m.alt && k.key == "tab", m.shift) {
            (true, false) => Some(Command::NextTab),
            (true, true) => Some(Command::PreviousTab),
            _ => None,
        };
    }
    let cmd = primary_on(m, mac);
    if mac && !busy && !cmd && !m.alt && k.key == "backspace" {
        // As in KiCad, for keyboards whose only Delete key this is.
        return match (m.shift, kind) {
            (false, _) => Some(Command::Delete),
            (true, Kind::Pcb) => Some(Command::DeleteFull),
            (true, Kind::Schematic) => None,
        };
    }
    command_on(kind, &k.key, cmd, m.shift, m.alt, mac).or_else(|| {
        // A sign that this keyboard has behind Option.
        let sign = k.key_char.as_deref().filter(|c| mac && m.alt && !cmd && c.len() == 1 && c.as_bytes()[0].is_ascii_punctuation())?;
        command_on(kind, sign, false, m.shift, false, mac)
    })
}

/// `key` is GPUI's lower-case key name; `cmd` is Ctrl, or Command on a Mac. For a key that was pressed see `pressed`,
/// which knows of the other modifiers too.
pub fn command(kind: Kind, key: &str, cmd: bool, shift: bool, alt: bool) -> Option<Command> {
    command_on(kind, key, cmd, shift, alt, MAC)
}
fn command_on(kind: Kind, key: &str, cmd: bool, shift: bool, alt: bool, mac: bool) -> Option<Command> {
    use Command::*;
    use Kind::*;
    // Those of the number pad go by names of their own on Linux.
    let key = match key {
        "add" => "+",
        "subtract" => "-",
        key => key,
    };
    Some(match (cmd, shift, alt, key) {
        (false, false, false, "escape") => Cancel,
        (false, false, false, "enter") => CursorClick,
        (false, false, false, "end") => CursorDblClick,
        (false, false, false, "backspace") => StepBack,
        (false, false, false, "tab") if kind == Pcb => Skip,
        (false, shift, false, "tab") if kind == Schematic => NetItem(!shift),
        (false, false, false, "delete") => Delete,
        (false, false, false, "m") => Move,
        (false, false, false, "g") if kind == Schematic => Drag,
        (false, false, false, "d") if kind == Schematic => ShowDatasheet,
        (false, false, false, "d") if kind == Pcb => Drag,
        (false, false, false, "g") if kind == Pcb => DragFree,
        (true, false, false, "d") => Duplicate,
        (true, false, false, "x") => Cut,
        (true, false, false, "c") => Copy,
        (true, true, false, "c") if matches!(kind, Schematic | Pcb) => CopyText,
        (true, false, false, "v") => Paste,
        // While a track is drawn it is a microvia stack.
        (true, true, false, "v") if matches!(kind, Schematic | Pcb) => PasteSpecial,
        (false, false, false, "r") => Rotate,
        (false, true, false, "r") => RotateBack,
        (true, false, false, "r") if kind == Pcb && !mac => RotateFreely,
        (false, false, true, "r") if kind == Pcb && mac => RotateFreely,
        (false, false, false, "x") if kind == Schematic => Flip,
        (false, false, false, "y") if kind == Schematic => FlipVertical,
        (false, false, false, "f") if kind == Pcb => Flip,
        (false, false, false, "f") if kind == Schematic => EditFootprint,
        (false, false, false, "e") => Properties,
        (true, false, false, "e") if matches!(kind, Schematic | Pcb) => EditInEditor,
        (true, true, false, "e") if matches!(kind, Schematic | Pcb) => EditInLibrary,
        (false, false, false, "a") => Place,
        (false, false, false, "w") if kind == Schematic => Wire,
        (false, false, false, "b") if kind == Schematic => Bus,
        (false, false, false, "l") if kind == Schematic => Label,
        (true, false, false, "l") if kind == Schematic => GlobalLabel,
        (false, false, false, "h") if kind == Schematic => HierLabel,
        (false, false, false, "h") if kind == Pcb => HighContrastModeCycle,
        (false, false, false, "k") if kind == Pcb => TrackDisplayMode,
        (false, _, false, "}") if kind == Pcb => LayerAlphaInc,
        (false, _, false, "{") if kind == Pcb => LayerAlphaDec,
        (false, false, false, "s") if kind == Schematic => Sheet,
        (false, false, false, "j") if kind == Schematic => Junction,
        (false, false, false, "q") if kind == Schematic => NoConnect,
        (false, false, false, "q") => CustomSizes,
        (false, false, false, "t") if kind == Schematic => Text,
        (true, true, false, "t") if kind == Pcb => Text,
        (false, false, false, "x") if kind == Pcb => Route,
        (false, false, false, "6") if kind == Pcb => RoutePair,
        (false, false, false, "7") if kind == Pcb => TuneLength,
        (false, false, false, "8") if kind == Pcb => TunePair,
        (false, false, false, "9") if kind == Pcb => TuneSkew,
        (false, false, false, "v") if kind == Pcb => LayerToggle,
        (false, true, false, "v") if kind == Pcb => NextLayerPair,
        (false, false, false, "1") if kind == Pcb => BumpStep { spacing: true, up: true },
        (false, false, false, "2") if kind == Pcb => BumpStep { spacing: true, up: false },
        (false, false, false, "3") if kind == Pcb => BumpStep { spacing: false, up: true },
        (false, false, false, "4") if kind == Pcb => BumpStep { spacing: false, up: false },
        (false, true, false, "x") if kind == Pcb => RouteSelected(Taking::Near),
        (false, true, false, "e") if kind == Pcb => RouteSelected(Taking::Far),
        (false, true, false, "f") if kind == Pcb => RouteSelected(Taking::Alone),
        (false, true, false, "k") if kind == Pcb => SketchRoute,
        (false, true, false, "j") if kind == Pcb => SketchSelected,
        (false, false, false, "v") if kind == Schematic => EditValue,
        (false, true, true, "v") if kind == Pcb => BlindVia,
        (true, false, true, "v") if kind == Pcb => ViaSpan(None),
        (false, true, false, ",") | (false, _, false, "<") if kind == Pcb => ViaTo(super::pane::ViaSort::Through),
        (false, true, true, ",") | (false, _, true, "<") if kind == Pcb => ViaTo(super::pane::ViaSort::Blind),
        (true, true, false, "x") if kind == Pcb => Via,
        (false, _, false, "/") => Posture,
        (false, false, true, "/") if matches!(kind, Schematic | Pcb) => DrawArcs(None),
        (false, true, false, "z") if kind == Pcb => Zone,
        (true, true, false, "k") if matches!(kind, Schematic | Pcb) => RuleArea,
        (false, false, false, "b") if kind == Pcb => FillZones,
        (true, true, false, "l") => Line,
        (true, true, false, "m") => Measure,
        (true, true, false, "h") if kind == Pcb => Dimension,
        (false, false, false, "`") => Highlight,
        (false, false, true, "`") if kind == Pcb => ToggleNetHighlight,
        (false, false, false, "~") | (false, true, false, "`") => ClearHighlight,
        // Shift is how some keyboards type it.
        (false, _, false, ";") | (true, false, false, ";") => Comment,
        (true, false, false, "f") => Find,
        (false, false, false, "f3") => FindNext,
        (false, false, true, "f3") => FindPrevious,
        (true, false, true, "f") if kind == Schematic => Replace,
        (false, false, false, "up") => CursorStep { dx: 0, dy: -1, fast: false },
        (false, false, false, "down") => CursorStep { dx: 0, dy: 1, fast: false },
        (false, false, false, "left") => CursorStep { dx: -1, dy: 0, fast: false },
        (false, false, false, "right") => CursorStep { dx: 1, dy: 0, fast: false },
        (true, false, false, "up") => CursorStep { dx: 0, dy: -1, fast: true },
        (true, false, false, "down") => CursorStep { dx: 0, dy: 1, fast: true },
        (true, false, false, "left") => CursorStep { dx: -1, dy: 0, fast: true },
        (true, false, false, "right") => CursorStep { dx: 1, dy: 0, fast: true },
        (true, false, false, "a") => SelectAll,
        (true, false, false, "z") => Undo,
        (true, false, false, "y") => Redo,
        (true, true, false, "z") => Redo,
        (true, false, false, "o") => Open,
        (true, false, false, "s") => Save,
        (true, true, false, "s") => SaveAs,
        (false, false, false, "home") | (true, false, false, "0") => Fit,
        (true, false, false, "home") => FitSelection,
        // As KiCad has it on Macs, which have no Insert key.
        (false, false, false, "f1") if kind == Schematic && mac => RepeatLast,
        // Except on a Mac KiCad has these for tracks, and zooms with F1 and F2.
        (true, _, false, "+") | (true, true, false, "=") if kind == Pcb && !mac => TracksToNext,
        (true, false, false, "-") if kind == Pcb && !mac => TracksToPrevious,
        (false, _, false, "f1") | (true, _, false, "=" | "+") => ZoomIn,
        (false, false, false, "f2") | (true, false, false, "-") => ZoomOut,
        (false, false, false, "f4") => ZoomCenter,
        (true, false, false, "f5") => ZoomTool,
        (false, false, false, "n") => GridNext,
        (false, true, false, "n") => GridPrevious,
        (true, true, false, "g") => ToggleGridOverrides,
        (true, false, false, "g") if matches!(kind, Schematic | Pcb) => Search,
        (false, true, false, "g") if kind == Pcb => ToggleSmartGuides,
        (false, true, false, "s") if kind == Pcb => MagneticSnapToggle,
        (true, false, false, "u") => Units,
        (false, false, false, "space") => ResetOrigin,
        (false, true, false, "space") if matches!(kind, Schematic | Pcb) => LineMode(None),
        (true, false, false, "space") if matches!(kind, Schematic | Pcb) => ArcMode(None),
        (true, true, false, "r") if kind == Pcb => PlanView,
        (true, true, false, "b") if kind == Pcb => PlanCorridor,
        (true, true, false, "n") if kind == Pcb => PlanPlane,
        (false, false, false, "u") if kind == Pcb => SelectConnection,
        (false, false, false, "u") if kind == Schematic => EditReference,
        (true, false, false, "b") if kind == Pcb => UnfillAll,
        (false, true, false, "c") if kind == Pcb => CutZone,
        (true, true, false, ".") | (true, _, false, ">") if kind == Pcb => SimilarZone,
        (false, false, false, "insert") if kind == Pcb => AddCorner,
        (false, false, false, "insert") if kind == Schematic => RepeatLast,
        (false, true, false, "insert") if kind == Pcb => RemoveCorner,
        (false, false, false, "o") if kind == Pcb => SelectUnconnected,
        (false, false, false, "o") if kind == Schematic => AutoplaceFields,
        (false, false, false, "z") if kind == Schematic => BusEntry,
        (false, false, false, "c") if kind == Schematic => Unfold,
        (false, false, true, "s") if kind == Schematic => SwapPlaces,
        (false, true, false, "o") if kind == Pcb => GrabUnconnected,
        (true, false, false, "m") if kind == Pcb => MoveEach,
        (false, false, false, "t") if kind == Pcb => FindToMove,
        (false, true, false, "t") if kind == Pcb => OptimizeTracks,
        (false, false, false, "p") if kind == Pcb => PackToMove,
        (false, true, false, "m") if kind == Pcb => MoveExactly,
        (false, true, false, "p") if kind == Pcb => PositionRelative,
        (true, false, false, "t") if kind == Pcb => CreateArray,
        (true, true, false, "f") if matches!(kind, Pcb | Schematic) => ImportGraphics,
        (false, true, false, "delete") if kind == Pcb => DeleteFull,
        (false, false, false, "l") if kind == Pcb => ToggleLock,
        (false, false, false, "w") if kind == Pcb => WidthNext,
        (false, true, false, "w") if kind == Pcb => WidthPrevious,
        (false, false, false, "'") if kind == Pcb => ViaNext,
        (false, false, false, "\\") if kind == Pcb => ViaPrevious,
        (false, _, false, "+") | (false, true, false, "=") if kind == Pcb => LayerNext,
        (false, false, false, "-") if kind == Pcb => LayerPrevious,
        (false, false, false, "pageup") if kind == Pcb => FrontLayer,
        (false, false, false, "pagedown") if kind == Pcb => BackLayer,
        (false, false, true, "0") => Page(EditorMode::Project),
        (false, false, true, "1") => Page(EditorMode::Schematic),
        (false, false, true, "2") => Page(EditorMode::Pcb),
        (false, false, true, "3") => Page(EditorMode::Viewer3D),
        (false, false, true, "4") => Page(EditorMode::Symbol),
        (false, false, true, "5") => Page(EditorMode::Footprint),
        (false, false, false, "f8") => UpdatePcb,
        (true, false, false, "f1") => ListHotkeys,
        (true, false, false, "k") | (true, true, false, "p") => Palette,
        (true, false, false, "p") if matches!(kind, Pcb | Schematic) => Print,
        (true, false, false, "e") => Export,
        (true, false, false, "\\") => SplitRight,
        (true, true, false, "\\" | "|") | (true, _, false, "|") => SplitDown,
        (true, false, true, "n") => NewWindow,
        (true, true, false, "w") => ClosePane,
        (true, false, false, "w") => CloseTab,
        (false, false, false, "f6") => NextPane,
        (true, false, false, "tab") => NextTab,
        (true, true, false, "tab") => PreviousTab,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys_follow_the_editor() {
        let at = |kind, key| command(kind, key, false, false, false);
        for kind in [Kind::Schematic, Kind::Pcb] {
            assert_eq!(at(kind, ";"), Some(Command::Comment));
            assert_eq!(command(kind, ";", true, false, false), Some(Command::Comment));
        }
        assert_eq!(at(Kind::Schematic, "b"), Some(Command::Bus));
        assert_eq!(at(Kind::Pcb, "b"), Some(Command::FillZones));
        assert_eq!(at(Kind::Schematic, "x"), Some(Command::Flip));
        assert_eq!(at(Kind::Pcb, "x"), Some(Command::Route));
        assert_eq!(at(Kind::Pcb, "6"), Some(Command::RoutePair));
        assert_eq!(at(Kind::Pcb, "w"), Some(Command::WidthNext));
        assert_eq!(at(Kind::Pcb, "l"), Some(Command::ToggleLock));
        assert_eq!(at(Kind::Schematic, "l"), Some(Command::Label));
        assert_eq!(at(Kind::Pcb, "h"), Some(Command::HighContrastModeCycle));
        assert_eq!(at(Kind::Schematic, "h"), Some(Command::HierLabel));
        assert_eq!(at(Kind::Pcb, "k"), Some(Command::TrackDisplayMode));
        assert_eq!(at(Kind::Schematic, "k"), None);
        assert_eq!(command(Kind::Pcb, "}", false, true, false), Some(Command::LayerAlphaInc));
        assert_eq!(command(Kind::Pcb, "{", false, true, false), Some(Command::LayerAlphaDec));
        assert_eq!(command(Kind::Pcb, "s", false, true, false), Some(Command::MagneticSnapToggle));
        assert_eq!(command(Kind::Schematic, "s", false, true, false), None);
        assert_eq!(command(Kind::Pcb, "g", true, true, false), Some(Command::ToggleGridOverrides));
        assert_eq!(command(Kind::Schematic, "g", true, true, false), Some(Command::ToggleGridOverrides));
        assert_eq!(command(Kind::Pcb, "g", false, true, false), Some(Command::ToggleSmartGuides));
        assert_eq!(command(Kind::Schematic, "g", false, true, false), None);
        assert_eq!(at(Kind::Pcb, "f4"), Some(Command::ZoomCenter));
        assert_eq!(at(Kind::Schematic, "f4"), Some(Command::ZoomCenter));
        assert_eq!(at(Kind::Pcb, "enter"), Some(Command::CursorClick));
        assert_eq!(at(Kind::Schematic, "enter"), Some(Command::CursorClick));
        assert_eq!(at(Kind::Pcb, "end"), Some(Command::CursorDblClick));
        assert_eq!(at(Kind::Schematic, "end"), Some(Command::CursorDblClick));
        assert_eq!(command(Kind::Pcb, "f5", true, false, false), Some(Command::ZoomTool));
        assert_eq!(command(Kind::Schematic, "f5", true, false, false), Some(Command::ZoomTool));
        assert_eq!(at(Kind::Schematic, "u"), Some(Command::EditReference));
        assert_eq!(at(Kind::Schematic, "v"), Some(Command::EditValue));
        assert_eq!(at(Kind::Schematic, "f"), Some(Command::EditFootprint));
        assert_eq!(at(Kind::Schematic, "d"), Some(Command::ShowDatasheet));
        assert_eq!(at(Kind::Pcb, "d"), Some(Command::Drag));
        assert_eq!(command(Kind::Schematic, "e", true, false, false), Some(Command::EditInEditor));
        assert_eq!(command(Kind::Pcb, "e", true, false, false), Some(Command::EditInEditor));
        assert_eq!(command(Kind::Schematic, "e", true, true, false), Some(Command::EditInLibrary));
        assert_eq!(command(Kind::Pcb, "e", true, true, false), Some(Command::EditInLibrary));
        // One zooms, the other changes the layer.
        assert_eq!(command(Kind::Schematic, "-", true, false, false), Some(Command::ZoomOut));
        let tracks = !cfg!(target_os = "macos");
        assert_eq!(command(Kind::Pcb, "-", true, false, false), Some(if tracks { Command::TracksToPrevious } else { Command::ZoomOut }));
        assert_eq!(command(Kind::Pcb, "=", true, true, false), Some(if tracks { Command::TracksToNext } else { Command::ZoomIn }));
        assert_eq!(command(Kind::Pcb, "=", true, false, false), Some(Command::ZoomIn));
        for (pad, main) in [("add", "+"), ("subtract", "-")] {
            for cmd in [true, false] {
                assert_eq!(command(Kind::Pcb, pad, cmd, false, false), command(Kind::Pcb, main, cmd, false, false));
            }
        }
        assert_eq!(at(Kind::Pcb, "-"), Some(Command::LayerPrevious));
        assert_eq!(command(Kind::Pcb, "z", false, true, false), Some(Command::Zone));
        assert_eq!(command(Kind::Pcb, "f1", true, false, false), Some(Command::ListHotkeys));
        assert_eq!(command(Kind::Schematic, "f1", true, false, false), Some(Command::ListHotkeys));
        assert_eq!(command(Kind::Pcb, "z", true, true, false), Some(Command::Redo));
        assert_eq!(command(Kind::Schematic, "z", true, true, false), Some(Command::Redo));
    }

    /// As GPUI gives it: "ctrl-z", "alt-8->{".
    fn keys(source: &str) -> Keystroke {
        Keystroke::parse(source).unwrap()
    }
    const BOTH: [Kind; 2] = [Kind::Schematic, Kind::Pcb];

    #[test]
    fn the_delete_key_of_a_mac_deletes_unless_a_tool_is_in_use() {
        for kind in BOTH {
            assert_eq!(pressed_on(kind, &keys("backspace"), false, true), Some(Command::Delete));
            assert_eq!(pressed_on(kind, &keys("backspace"), true, true), Some(Command::StepBack));
            // Fn with it, and the key of a full keyboard.
            assert_eq!(pressed_on(kind, &keys("delete"), false, true), Some(Command::Delete));
            // Elsewhere there is a key for each.
            for busy in [false, true] {
                assert_eq!(pressed_on(kind, &keys("backspace"), busy, false), Some(Command::StepBack));
                assert_eq!(pressed_on(kind, &keys("delete"), busy, false), Some(Command::Delete));
                for other in ["cmd-backspace", "alt-backspace", "ctrl-backspace"] {
                    assert_eq!(pressed_on(kind, &keys(other), busy, true), None, "{other}");
                }
            }
        }
        assert_eq!(pressed_on(Kind::Pcb, &keys("shift-backspace"), false, true), Some(Command::DeleteFull));
        assert_eq!(pressed_on(Kind::Pcb, &keys("shift-backspace"), true, true), None);
        assert_eq!(pressed_on(Kind::Schematic, &keys("shift-backspace"), false, true), None);
    }

    #[test]
    fn a_key_with_a_foreign_modifier_is_not_the_key_alone() {
        let letters = ('a'..='z').chain('0'..='9').map(|c| c.to_string());
        let named = ["backspace", "delete", "space", "enter", "escape", "insert", "home", ";", "/", "`", "left"].map(String::from);
        for key in letters.chain(named) {
            for more in ["", "shift-", "alt-"] {
                for kind in BOTH {
                    for busy in [false, true] {
                        let ctrl = pressed_on(kind, &keys(&format!("ctrl-{more}{key}")), busy, true);
                        assert_eq!(ctrl, None, "Ctrl+{more}{key} on a Mac");
                        let logo = pressed_on(kind, &keys(&format!("cmd-{more}{key}")), busy, false);
                        assert_eq!(logo, None, "Super+{more}{key}");
                    }
                }
            }
        }
        // It was a bus entry.
        assert_eq!(pressed_on(Kind::Schematic, &keys("z"), false, true), Some(Command::BusEntry));
        assert_eq!(pressed_on(Kind::Schematic, &keys("ctrl-z"), false, false), Some(Command::Undo));
        assert_eq!(pressed_on(Kind::Pcb, &keys("ctrl-tab"), false, true), Some(Command::NextTab));
        assert_eq!(pressed_on(Kind::Pcb, &keys("ctrl-shift-tab"), false, true), Some(Command::PreviousTab));
        assert_eq!(pressed_on(Kind::Pcb, &keys("ctrl-cmd-tab"), false, true), None);
        assert_eq!(pressed_on(Kind::Pcb, &keys("ctrl-cmd-f"), false, true), None);
    }

    #[test]
    fn option_types_signs_on_a_mac() {
        // ~{RESET} on a German keyboard.
        for (key, sign) in [("alt-n->~", "~"), ("alt-8->{", "{"), ("alt-9->}", "}"), ("alt-l->@", "@"), ("alt-s->ß", "ß")] {
            assert_eq!(typed_on(&keys(key), true).as_deref(), Some(sign));
            assert_eq!(typed_on(&keys(key), false), None);
        }
        assert_eq!(typed_on(&keys("shift-[->{"), true).as_deref(), Some("{"));
        for key in ["cmd-v->v", "ctrl-v->v", "cmd-alt-8->{", "ctrl-alt-8->{", "backspace", "enter->\n", "tab->\t"] {
            assert_eq!(typed_on(&keys(key), true), None, "{key}");
        }
        for mac in [true, false] {
            assert_eq!(typed_on(&keys("r->r"), mac).as_deref(), Some("r"));
        }
        assert_eq!(typed_on(&keys("ctrl-r->r"), false), None);
        // A dead key has typed nothing yet.
        let dead = Keystroke { key_char: Some(String::new()), ..keys("alt-n") };
        assert_eq!(typed_on(&dead, true), None);
    }

    #[test]
    fn option_reaches_signs_that_are_commands() {
        assert_eq!(pressed_on(Kind::Pcb, &keys("alt-9->}"), false, true), Some(Command::LayerAlphaInc));
        assert_eq!(pressed_on(Kind::Pcb, &keys("alt-8->{"), false, true), Some(Command::LayerAlphaDec));
        assert_eq!(pressed_on(Kind::Pcb, &keys("alt-n->~"), false, true), Some(Command::ClearHighlight));
        // What the key itself does with Option goes first, and letters and the signs of other scripts do nothing.
        assert_eq!(pressed_on(Kind::Pcb, &keys("alt-5->["), false, true), Some(Command::Page(EditorMode::Footprint)));
        assert_eq!(pressed_on(Kind::Pcb, &keys("alt-r->®"), false, true), Some(Command::RotateFreely));
        for none in ["alt-7->¶", "alt-b->∫", "alt-q->q"] {
            assert_eq!(pressed_on(Kind::Pcb, &keys(none), false, true), None, "{none}");
        }
        assert_eq!(pressed_on(Kind::Pcb, &keys("alt-9->}"), false, false), None);
    }

    #[test]
    fn command_is_the_modifier_of_a_mac() {
        use Command::*;
        for kind in BOTH {
            for (key, does) in [("z", Undo), ("shift-z", Redo), ("s", Save), ("shift-s", SaveAs), ("c", Copy), ("x", Cut), ("v", Paste), ("a", SelectAll), ("d", Duplicate), ("f", Find), ("w", CloseTab), ("k", Palette), ("0", Fit)] {
                assert_eq!(pressed_on(kind, &keys(&format!("cmd-{key}")), false, true), Some(does), "{key}");
                assert_eq!(pressed_on(kind, &keys(&format!("ctrl-{key}")), false, false), Some(does), "{key}");
            }
        }
        // Where a Mac differs.
        assert_eq!(pressed_on(Kind::Pcb, &keys("cmd-r"), false, true), None);
        assert_eq!(pressed_on(Kind::Pcb, &keys("ctrl-r"), false, false), Some(RotateFreely));
        assert_eq!(pressed_on(Kind::Pcb, &keys("cmd--"), false, true), Some(ZoomOut));
        assert_eq!(pressed_on(Kind::Pcb, &keys("ctrl--"), false, false), Some(TracksToPrevious));
        // Without modifiers every system and state has the same, but for that Delete key.
        for key in ["escape", "m", "r", "x", "f8", "shift-z", "alt-3", "insert", "home", "delete"] {
            for kind in BOTH {
                let (a, b) = (pressed_on(kind, &keys(key), false, true), pressed_on(kind, &keys(key), true, false));
                assert!(a == b && a == command(kind, &keys(key).key, false, key.starts_with("shift"), key.starts_with("alt")), "{key}");
            }
        }
    }
}
