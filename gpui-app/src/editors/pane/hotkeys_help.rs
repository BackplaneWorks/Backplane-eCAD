//! KiCad's List Hotkeys (`common.SuiteControl.listHotKeys`, `Ctrl+F1`,
//! `common/tool/actions.cpp:1502-1509`, `common_control.cpp:375-379`) and About
//! (`common.SuiteControl.about`, `common_control.cpp:500`).
//!
//! Schematic and PCB hotkey pages are derived directly from `keymap::command` with an exhaustive
//! `Command` match so every real binding stays in sync with the keymap and platform (`Ctrl` vs
//! `Cmd`). Symbol Editor and Footprint Editor pages are derived from `Kind::tools()` plus their
//! library view bindings.
use super::*;
use crate::editors::keymap::{self, Command, Kind as KeyKind};
use crate::editors::library::Kind as _;
use super::finish_route::Taking;
use crate::engine::resolution::{Kind as LineKind, Page, Part};
use std::collections::BTreeMap;

/// Candidate GPUI key names scanned against `keymap::command`.
const SCAN_KEYS: &[&str] = &[
    "escape", "enter", "end", "backspace", "tab", "delete", "space", "home", "insert", "pageup",
    "pagedown", "up", "down", "left", "right", "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8",
    "f9", "f10", "f11", "f12", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "a", "b", "c",
    "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v",
    "w", "x", "y", "z", "+", "-", "=", "[", "]", "{", "}", "`", "~", ";", ",", "<", ".", ">", "/",
    "\\", "|", "'",
];

fn cmd_mod() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    }
}

fn alt_mod() -> &'static str {
    if cfg!(target_os = "macos") {
        "Opt"
    } else {
        "Alt"
    }
}

fn display_key(key: &str) -> String {
    match key {
        "escape" => "Esc".into(),
        "enter" => "Enter".into(),
        "end" => "End".into(),
        "backspace" => "Backspace".into(),
        "tab" => "Tab".into(),
        "delete" => "Delete".into(),
        "space" => "Space".into(),
        "home" => "Home".into(),
        "insert" => "Insert".into(),
        "pageup" => "PageUp".into(),
        "pagedown" => "PageDown".into(),
        "up" => "Up".into(),
        "down" => "Down".into(),
        "left" => "Left".into(),
        "right" => "Right".into(),
        k if k.starts_with('f') && k.len() <= 3 && k[1..].chars().all(|c| c.is_ascii_digit()) => {
            k.to_ascii_uppercase()
        }
        k if k.len() == 1 => k.to_ascii_uppercase(),
        k => k.to_owned(),
    }
}

fn format_chord(cmd: bool, shift: bool, alt: bool, key: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    if cmd {
        parts.push(cmd_mod().into());
    }
    if alt {
        parts.push(alt_mod().into());
    }
    if shift {
        parts.push("Shift".into());
    }
    parts.push(display_key(key));
    parts.join("+")
}

/// Exhaustive human label and section for every `keymap::Command`.
/// Adding a new `Command` variant requires naming it here so the hotkey reference never drifts.
fn describe_command(command: Command, kind: KeyKind) -> (&'static str, &'static str) {
    use Command::*;
    match command {
        Cancel => ("General", "Cancel / Select Tool"),
        Finish => ("General", "Finish Current Action"),
        StepBack => ("General", "Step Back / Undo Last Point"),
        Increment { by, place } => (
            "Editing",
            match (by >= 0, place) {
                (true, 0) => "Increment Selected Value",
                (false, 0) => "Decrement Selected Value",
                (true, _) => "Increment Secondary Value",
                (false, _) => "Decrement Secondary Value",
            },
        ),
        Delete => ("Editing", "Delete"),
        DeleteFull => ("Editing", "Delete Full Track / Selection"),
        Move => ("Editing", "Move"),
        Drag => ("Editing", "Drag"),
        DragFree => ("Editing", "Drag Free Angle"),
        Duplicate => ("Editing", "Duplicate"),
        Cut => ("Editing", "Cut"),
        Copy => ("Editing", "Copy"),
        CopyText => ("Editing", "Copy Text"),
        Paste => ("Editing", "Paste"),
        PasteSpecial => ("Editing", "Paste Special"),
        Rotate => ("Editing", "Rotate Counterclockwise"),
        RotateBack => ("Editing", "Rotate Clockwise"),
        RotateFreely => ("Editing", "Rotate Freely"),
        Flip => (
            "Editing",
            if kind == KeyKind::Schematic {
                "Mirror Horizontally"
            } else {
                "Flip to Other Side"
            },
        ),
        FlipVertical => ("Editing", "Mirror Vertically"),
        MirrorAcross => ("Editing", "Mirror Horizontally"),
        MirrorDown => ("Editing", "Mirror Vertically"),
        MirrorAbout => ("Editing", "Mirror About Line"),
        Properties => ("Editing", "Properties"),
        EditReference => ("Editing", "Edit Reference"),
        EditValue => ("Editing", "Edit Value"),
        EditFootprint => ("Editing", "Edit Footprint Field"),
        EditInEditor => (
            "Editing",
            if kind == KeyKind::Schematic {
                "Edit Symbol in Symbol Editor"
            } else {
                "Edit Footprint in Footprint Editor"
            },
        ),
        EditInLibrary => (
            "Editing",
            if kind == KeyKind::Schematic {
                "Edit Library Symbol"
            } else {
                "Edit Library Footprint"
            },
        ),
        ShowDatasheet => ("Navigation", "Open Datasheet"),
        SelectAll => ("Selection", "Select All"),
        SelectGroup => ("Selection", "Select Group"),
        SelectConnection => ("Selection", "Select Connected Tracks"),
        SelectUnconnected => ("Selection", "Select Unconnected"),
        SelectNet => ("Selection", "Select Net"),
        DeselectNet => ("Selection", "Deselect Net"),
        Undo => ("Editing", "Undo"),
        Redo => ("Editing", "Redo"),
        Open => ("File", "Open Project, Schematic, Board or Library"),
        Save => ("File", "Save"),
        SaveAs => ("File", "Save As"),
        SaveCopy => ("File", "Save Copy As"),
        Revert => ("File", "Revert to Saved"),
        UpgradeFormat => ("File", "Upgrade File Format"),
        Print => ("File", "Print"),
        Export => ("File", "Export"),
        ImportGraphics => ("File", "Import Graphics"),
        Palette => ("General", "Command Palette"),
        ListHotkeys => ("General", "List Hotkeys"),
        Comment => ("General", "Add Comment"),
        Place => (
            "Drawing & Placement",
            if kind == KeyKind::Schematic {
                "Add Symbol"
            } else {
                "Add Footprint"
            },
        ),
        Wire => ("Drawing & Placement", "Draw Wire"),
        Bus => ("Drawing & Placement", "Draw Bus"),
        BusEntry => ("Drawing & Placement", "Place Bus Entry"),
        Unfold => ("Drawing & Placement", "Unfold from Bus"),
        Label => ("Drawing & Placement", "Place Net Label"),
        GlobalLabel => ("Drawing & Placement", "Place Global Label"),
        HierLabel => ("Drawing & Placement", "Place Hierarchical Label"),
        ClassFlag => ("Drawing & Placement", "Place Net Class Directive"),
        Sheet => ("Drawing & Placement", "Draw Hierarchical Sheet"),
        SheetPin => ("Drawing & Placement", "Place Hierarchical Sheet Pin"),
        AllSheetPins => ("Drawing & Placement", "Autoplace All Sheet Pins"),
        CleanSheetPins => ("Drawing & Placement", "Clean Up Sheet Pins"),
        SyncSheetPins => ("Drawing & Placement", "Synchronize Sheet Pins"),
        NetClass => ("Drawing & Placement", "Assign Netclass"),
        NextUnit => ("Editing", "Next Symbol Unit"),
        SwapPlaces => ("Editing", "Swap Positions"),
        SwapPins => ("Editing", "Swap Pins"),
        SwapPinLabels => ("Editing", "Swap Pin Labels"),
        OnPins(_) => ("Editing", "Add Wire/No-Connect/Label on Pins"),
        SwapUnitLabels => ("Editing", "Swap Unit Labels"),
        ChangeText(_) => ("Editing", "Change Text / Label Type"),
        Junction => ("Drawing & Placement", "Add Junction"),
        NoConnect => ("Drawing & Placement", "Add No-Connect Flag"),
        Text => ("Drawing & Placement", "Add Text"),
        TextBox => ("Drawing & Placement", "Add Text Box"),
        Table => ("Drawing & Placement", "Add Table"),
        Barcode => ("Drawing & Placement", "Add Barcode"),
        Point => ("Drawing & Placement", "Add Reference Point"),
        DrillMap => ("Drawing & Placement", "Add Drill Map"),
        DrillChart => ("Drawing & Placement", "Add Drill Chart"),
        StackupTable => ("Drawing & Placement", "Add Stackup Table"),
        Picture => ("Drawing & Placement", "Add Image"),
        Line => ("Drawing & Placement", "Draw Graphic Line"),
        Measure => ("Navigation", "Measure Distance"),
        Dimension => ("Drawing & Placement", "Add Aligned Dimension"),
        Zone => ("Zones", "Add Filled Zone"),
        FillZones => ("Zones", "Fill All Zones"),
        UnfillAll => ("Zones", "Unfill All Zones"),
        RuleArea => ("Zones", "Add Rule Area / Keepout"),
        MergeZones => ("Zones", "Merge Zones"),
        CutZone => ("Zones", "Add Zone Cutout"),
        SimilarZone => ("Zones", "Add Similar Zone"),
        CopyZone => ("Zones", "Duplicate Zone onto Layer"),
        ZoneDisplayFilled => ("View", "Show Filled Areas of Zones"),
        ZoneDisplayOutlines => ("View", "Show Zone Outlines Only"),
        ZoneDisplayFractured => ("View", "Show Zone Triangulation / Fractures"),
        ZoneDisplayTriangulated => ("View", "Show Zone Triangulated"),
        ZoneDisplayToggle => ("View", "Toggle Zone Fill Display"),
        Route => ("Routing", "Route Single Track"),
        RoutePair => ("Routing", "Route Differential Pair"),
        TuneLength => ("Routing", "Tune Track Length"),
        TunePair => ("Routing", "Tune Differential Pair Length"),
        TuneSkew => ("Routing", "Tune Differential Pair Skew"),
        Via => ("Routing", "Add Free Via"),
        BlindVia => ("Routing", "Place Blind/Buried Via"),
        MicroVia => ("Routing", "Place Microvia"),
        ViaTo(super::ViaSort::Through) => ("Routing", "Place Through Via to Layer"),
        ViaTo(super::ViaSort::Blind) => ("Routing", "Place Blind/Buried Via to Layer"),
        ViaTo(super::ViaSort::Micro) => ("Routing", "Place Microvia to Layer"),
        StackHere => ("Routing", "Place Microvia Stack Here"),
        StackPlace => ("Routing", "Place Microvia Stack"),
        StackFrom => ("Routing", "Microvia Stack from Selection"),
        StitchArea => ("Routing", "Draw Via Stitching Area"),
        StitchExclude => ("Routing", "Exclude Via from Stitching"),
        StitchClear => ("Routing", "Clear Via Stitching Exclusions"),
        RebuildAll => ("Routing", "Rebuild All Generators"),
        RebuildTuning => ("Routing", "Update All Tuning Patterns"),
        TerminalPad { second: false } => ("Routing", "Set as Terminal Pad A of Net Chain"),
        TerminalPad { second: true } => ("Routing", "Set as Terminal Pad B of Net Chain"),
        RebuildSelected => ("Routing", "Rebuild Selected Generators"),
        Posture => ("Routing", "Switch Track Posture"),
        StartingWidth => ("Routing", "Toggle Track Width from Start"),
        FirstKey => ("Editing", "First Hotkey Selects Tool"),
        SquarePads => ("Routing", "Orthogonal Pad Entry/Exit"),
        ViaSpan(_) => ("Routing", "Via Span on Layer Change: Next Mode"),
        SpreadTracks => ("Routing", "Spread Tracks"),
        SpreadDistance(None) => ("Routing", "Set Spreading Distance"),
        SpreadDistance(Some(true)) => ("Routing", "Increase Spreading Distance"),
        SpreadDistance(Some(false)) => ("Routing", "Decrease Spreading Distance"),
        LineMode(_) => ("Drawing & Placement", "Cycle Line Angle Mode"),
        ArcMode(_) => ("Drawing & Placement", "Cycle Arc Edit Mode"),
        DrawArcs(_) => ("Drawing & Placement", "Cycle Arc Drawing Mode"),
        TurnArc => ("Drawing & Placement", "Reverse Arc Direction"),
        SwitchArrows => ("Drawing & Placement", "Flip Dimension Arrows"),
        LineWidth { up: true } => ("Drawing & Placement", "Increase Line Width"),
        LineWidth { up: false } => ("Drawing & Placement", "Decrease Line Width"),
        CustomSizes => ("Routing", "Custom Track/Via Sizes"),
        TrackCorners(_) => ("Routing", "Cycle Track Corner Mode"),
        BumpStep { spacing: true, up: true } => ("Routing", "Increase Meander Spacing"),
        BumpStep { spacing: true, up: false } => ("Routing", "Decrease Meander Spacing"),
        BumpStep { spacing: false, up: true } => ("Routing", "Increase Meander Amplitude"),
        BumpStep { spacing: false, up: false } => ("Routing", "Decrease Meander Amplitude"),
        AttemptFinish => ("Routing", "Attempt to Finish Track"),
        RouteFromEnd => ("Routing", "Route from End"),
        RouteSelected(Taking::Near) => ("Routing", "Route Selected (Nearest)"),
        RouteSelected(Taking::Far) => ("Routing", "Route Selected (Farthest)"),
        RouteSelected(Taking::Alone) => ("Routing", "Route Selected (Single)"),
        SketchRoute => ("Routing", "Sketch Route"),
        SketchSelected => ("Routing", "Autoroute Selected"),
        OptimizeTracks => ("Routing", "Optimize Selected Tracks"),
        Unroute => ("Routing", "Unroute Selection"),
        WidthNext => ("Routing", "Next Track Width"),
        WidthPrevious => ("Routing", "Previous Track Width"),
        ViaNext => ("Routing", "Next Via Size"),
        ViaPrevious => ("Routing", "Previous Via Size"),
        FrontLayer => ("Layers", "Switch to Front Copper (F.Cu)"),
        BackLayer => ("Layers", "Switch to Back Copper (B.Cu)"),
        InnerLayer(_) => ("Layers", "Switch to Inner Copper Layer"),
        LayerNext => ("Layers", "Next Copper Layer"),
        LayerPrevious => ("Layers", "Previous Copper Layer"),
        LayerToggle => ("Layers", "Flip Active Layer Pair"),
        NextLayerPair => ("Layers", "Next Layer Pair Preset"),
        TracksToNext => ("Layers", "Move Selected Tracks to Next Layer"),
        TracksToPrevious => ("Layers", "Move Selected Tracks to Previous Layer"),
        TracksSized => ("Routing", "Set Selected Tracks/Vias to Active Sizes"),
        LayerAlphaInc => ("View", "Increase Active Layer Opacity"),
        LayerAlphaDec => ("View", "Decrease Active Layer Opacity"),
        HighContrastMode => ("View", "Toggle High Contrast Mode"),
        HighContrastModeCycle => ("View", "Cycle High Contrast Mode"),
        FlipBoard => ("View", "Flip Board View"),
        TrackDisplayMode => ("View", "Toggle Track Outline Display"),
        ViaDisplayMode => ("View", "Toggle Via Outline Display"),
        PadDisplayMode => ("View", "Toggle Pad Outline Display"),
        GraphicOutlines => ("View", "Toggle Graphic Outline Display"),
        TextOutlines => ("View", "Toggle Text Outline Display"),
        RatsnestLineMode => ("View", "Toggle Curved Ratsnest Lines"),
        RatsnestModeCycle => ("View", "Cycle Ratsnest Display"),
        LocalRatsnestTool => ("View", "Local Ratsnest Tool"),
        ClearLocalRatsnest => ("View", "Clear Local Ratsnest"),
        NetLines(_) => ("View", "Show/Hide Net Ratsnest Lines"),
        NetColorModeCycle => ("View", "Cycle Net Color Mode"),
        Highlight => ("Navigation", "Highlight Net"),
        ToggleNetHighlight => ("Navigation", "Toggle Net Highlight"),
        ToggleLastNetHighlight => ("Navigation", "Toggle Last Highlighted Net"),
        ClearHighlight => ("Navigation", "Clear Net Highlight"),
        NetNavigator => ("Navigation", "Net Navigator"),
        FindNet => ("Navigation", "Find Net"),
        NetItem(true) => ("Navigation", "Next Item on Highlighted Net"),
        NetItem(false) => ("Navigation", "Previous Item on Highlighted Net"),
        Find => ("Navigation", "Find"),
        FindNext => ("Navigation", "Find Next"),
        FindPrevious => ("Navigation", "Find Previous"),
        Replace => ("Navigation", "Find and Replace"),
        GroupItems => ("Editing", "Group Items"),
        UngroupItems => ("Editing", "Ungroup Items"),
        AddToGroup => ("Editing", "Add to Group"),
        RemoveFromGroup => ("Editing", "Remove from Group"),
        EnterGroup => ("Editing", "Enter Group"),
        LeaveGroup => ("Editing", "Leave Group"),
        ChangeSymbol => ("Tools", "Change Symbol"),
        UpdateSymbols => ("Tools", "Update Symbols from Library"),
        ChangeFootprint => ("Tools", "Change Footprint"),
        UpdateFootprints => ("Tools", "Update Footprints from Library"),
        UpdatePcb => ("Tools", "Update PCB from Schematic"),
        UpdateSchematic => ("Tools", "Update Schematic from PCB"),
        RepeatLast => ("Editing", "Repeat Last Item"),
        AutoplaceFields => ("Editing", "Autoplace Symbol Fields"),
        GrabUnconnected => ("Editing", "Grab Unconnected Footprints"),
        MoveEach => ("Editing", "Move Selected Individually"),
        MoveByPoint => ("Editing", "Move with Reference Point"),
        CopyByPoint => ("Editing", "Copy with Reference Point"),
        FindToMove => ("Editing", "Find and Move Footprint"),
        MatchProperties => ("Editing", "Match Properties"),
        PackToMove => ("Editing", "Pack and Move Footprints"),
        Skip => ("Editing", "Skip / Disambiguate"),
        AddCorner => ("Editing", "Add Corner"),
        RemoveCorner => ("Editing", "Remove Corner"),
        MoveExactly => ("Editing", "Move Exactly"),
        PositionRelative => ("Editing", "Position Relative To"),
        CreateArray => ("Editing", "Create Array"),
        ToggleLock => ("Editing", "Toggle Lock"),
        Lock => ("Editing", "Lock"),
        Unlock => ("Editing", "Unlock"),
        Fit => ("View", "Zoom to Fit"),
        FitSelection => ("View", "Zoom to Selection"),
        ZoomIn => ("View", "Zoom In"),
        ZoomOut => ("View", "Zoom Out"),
        ZoomCenter => ("View", "Center View at Cursor"),
        ZoomTool => ("View", "Zoom to Area"),
        UndoZoom => ("View", "Undo Last Zoom"),
        RedoZoom => ("View", "Redo Last Zoom"),
        GridNext => ("View", "Next Grid"),
        GridPrevious => ("View", "Previous Grid"),
        ToggleGridOverrides => ("View", "Toggle Grid Overrides"),
        Search => ("View", "Search Panel"),
        ToggleSmartGuides => ("View", "Toggle Smart Guides"),
        GridFast1 => ("View", "Grid Fast Switching 1"),
        GridFast2 => ("View", "Grid Fast Switching 2"),
        GridFastCycle => ("View", "Cycle Fast Grid"),
        Units => ("View", "Switch Units (mm / in)"),
        ImperialUnits => ("View", "Toggle Imperial Units"),
        ResetOrigin => ("View", "Reset Relative Origin"),
        TogglePolarCoords => ("View", "Toggle Polar Coordinates"),
        ToggleCursor => ("View", "Toggle Full-Window Crosshair"),
        CursorSmall => ("View", "Small Crosshairs"),
        CursorFull => ("View", "Full-Window Crosshairs"),
        Cursor45 => ("View", "45-Degree Crosshairs"),
        MagneticSnapActiveLayer => ("View", "Magnetic Snap: Active Layer"),
        MagneticSnapAllLayers => ("View", "Magnetic Snap: All Layers"),
        MagneticSnapToggle => ("View", "Toggle Magnetic Snap Layers"),
        ToggleBoundingBoxes => ("View", "Toggle Bounding Boxes"),
        ShowErcErrors => ("View", "Toggle ERC Errors"),
        ShowErcWarnings => ("View", "Toggle ERC Warnings"),
        ShowErcExclusions => ("View", "Toggle ERC Exclusions"),
        AnnotateAuto => ("Tools", "Toggle Automatic Annotation"),
        PlanView => ("Tools", "Toggle Plan View"),
        PlanCorridor => ("Tools", "Draw Plan Corridor"),
        PlanPlane => ("Tools", "Draw Plan Plane"),
        CursorStep { fast: false, .. } => ("Navigation", "Move Cursor by Grid Step"),
        CursorStep { fast: true, .. } => ("Navigation", "Move Cursor by 10x Grid Step"),
        CursorClick => ("Navigation", "Cursor Left Click"),
        CursorDblClick => ("Navigation", "Cursor Double Click / Finish"),
        Page(EditorMode::Project) => ("Window & Panes", "Switch to Project"),
        Page(EditorMode::Schematic) => ("Window & Panes", "Switch to Schematic Editor"),
        Page(EditorMode::Pcb) => ("Window & Panes", "Switch to PCB Editor"),
        Page(EditorMode::Viewer3D) => ("Window & Panes", "Switch to 3D Viewer"),
        Page(EditorMode::Symbol) => ("Window & Panes", "Switch to Symbol Editor"),
        Page(EditorMode::Footprint) => ("Window & Panes", "Switch to Footprint Editor"),
        SplitRight => ("Window & Panes", "Split Pane Right"),
        SplitDown => ("Window & Panes", "Split Pane Down"),
        Beside(_) => ("Window & Panes", "Open Partner Editor Beside"),
        NewWindow => ("Window & Panes", "Open in New Window"),
        InWindow(_) => ("Window & Panes", "Open Partner Editor in New Window"),
        ClosePane => ("Window & Panes", "Close Split Pane"),
        NextPane => ("Window & Panes", "Focus Next Pane"),
        NextTab => ("Window & Panes", "Next Tab"),
        PreviousTab => ("Window & Panes", "Previous Tab"),
        CloseTab => ("Window & Panes", "Close Tab"),
    }
}

const SECTION_ORDER: &[&str] = &[
    "General",
    "File",
    "Editing",
    "Drawing & Placement",
    "Routing",
    "Zones",
    "Layers",
    "Selection",
    "Navigation",
    "View",
    "Tools",
    "Window & Panes",
];

/// Enumerate every key chord recognized by `keymap::command` for `kind` and group by section.
fn build_keymap_page(title: &str, kind: KeyKind, extra_sections: Vec<(&str, Vec<String>)>) -> Page {
    // Map (section, label) -> ordered unique chords so aliases (e.g. Ctrl+Y / Ctrl+Shift+Z)
    // collapse onto one clean row.
    let mut by_action: BTreeMap<(&'static str, &'static str), Vec<String>> = BTreeMap::new();
    let mods = [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, true, false),
        (false, false, true),
        (false, true, true),
        (true, false, true),
        (true, true, true),
    ];
    for &(cmd, shift, alt) in &mods {
        for &key in SCAN_KEYS {
            // Skip redundant Shift on shifted punctuation where the unshifted entry already covers it.
            if shift && matches!(key, "{" | "}" | "~" | "<" | ">" | "|" | "+" | ";") {
                continue;
            }
            let Some(command) = keymap::command(kind, key, cmd, shift, alt) else {
                continue;
            };
            let entry = by_action.entry(describe_command(command, kind)).or_default();
            let chord = format_chord(cmd, shift, alt, key);
            if !entry.contains(&chord) {
                entry.push(chord);
            }
        }
    }

    let mut lines: Vec<(LineKind, String)> = Vec::new();
    for &section in SECTION_ORDER {
        let rows: Vec<String> = by_action
            .iter()
            .filter(|((sec, _), _)| *sec == section)
            .map(|((_, label), chords)| format!("{} — {label}", chords.join(" / ")))
            .collect();
        if rows.is_empty() {
            continue;
        }
        if !lines.is_empty() {
            lines.push((LineKind::Gap, String::new()));
        }
        lines.push((LineKind::Head, section.into()));
        for r in rows {
            lines.push((LineKind::Item, r));
        }
    }
    for (head, items) in extra_sections {
        if items.is_empty() {
            continue;
        }
        if !lines.is_empty() {
            lines.push((LineKind::Gap, String::new()));
        }
        lines.push((LineKind::Head, head.into()));
        for r in items {
            lines.push((LineKind::Item, r));
        }
    }

    Page {
        title: title.into(),
        parts: vec![Part {
            name: String::new(),
            lines,
        }],
    }
}

fn build_library_page(title: &str, symbol: bool) -> Page {
    let tools = if symbol {
        crate::editors::symbol_editor::SymbolKind.tools()
    } else {
        crate::editors::footprint_editor::FootprintKind.tools()
    };
    let cm = cmd_mod();
    let mut lines: Vec<(LineKind, String)> = vec![(LineKind::Head, "Drawing Tools".into())];
    for &(_, label, key) in tools {
        if !key.is_empty() {
            lines.push((LineKind::Item, format!("{key} — {label}")));
        }
    }

    lines.push((LineKind::Gap, String::new()));
    lines.push((LineKind::Head, "Editing & Navigation".into()));
    let mut common_rows: Vec<String> = vec![
        "Esc — Cancel / Select Tool".into(),
        "R / Shift+R — Rotate Counterclockwise / Clockwise".into(),
        "X / Y — Mirror Horizontally / Vertically".into(),
        "Arrow Keys — Nudge Selection by Grid".into(),
        "Delete / Backspace — Delete Selection".into(),
        "N — Next Grid".into(),
        format!("{cm}+A — Select All"),
        format!("{cm}+T — Create Array"),
        format!("{cm}+Z — Undo"),
        format!("{cm}+Y / {cm}+Shift+Z — Redo"),
        format!("{cm}+C / {cm}+X / {cm}+V — Copy / Cut / Paste"),
        format!("{cm}+D — Duplicate"),
        format!("{cm}+S — Save Library"),
    ];
    if symbol {
        common_rows.push(format!("{cm}+L — Focus Library Tree Search"));
        common_rows.push(format!(
            "{cm}+Shift+B — Switch Alternate Body Style (De Morgan)"
        ));
        common_rows.push("Home — Zoom to Fit".into());
        common_rows.push(format!("{cm}+K / {cm}+Shift+P — Command Palette"));
    } else {
        common_rows.push("F — Zoom to Fit (or Flip Pad While Placing)".into());
        common_rows.push(format!("{cm}+E — Edit Pad Properties"));
        common_rows.push(format!("{cm}+N — New Footprint"));
        common_rows.push(format!("{cm}+Shift+P — Convert"));
        common_rows.push("Home — Zoom to Fit".into());
        common_rows.push(format!("{cm}+K — Command Palette"));
    }
    common_rows.push(format!("{cm}+F1 — List Hotkeys"));
    for r in common_rows {
        lines.push((LineKind::Item, r));
    }

    Page {
        title: title.into(),
        parts: vec![Part {
            name: String::new(),
            lines,
        }],
    }
}

/// Build the 4-editor Hotkeys reference pages with the active editor's page first.
pub(super) fn build_hotkeys_pages(active: EditorMode) -> Vec<Page> {
    let cm = cmd_mod();
    let am = alt_mod();
    let pcb_overrides = vec![(
        "While Routing / Drawing",
        vec![
            "F — Attempt to Finish Track".into(),
            format!("{cm}+E — Route from End"),
            "/ — Switch Track Posture".into(),
            "V — Place Via & Switch Layer".into(),
            format!("{am}+Shift+V — Place Blind/Buried Via"),
            format!("{cm}+V — Place Microvia"),
            format!("{cm}+Shift+V — Place Microvia Stack at End"),
            format!("{cm}+W — Sharp 45° Track Corners"),
            format!("{cm}+Shift+W — Rounded 45° Track Corners"),
            format!("{cm}+{am}+W — Sharp 90° Track Corners"),
            format!("{am}+W — Rounded 90° Track Corners"),
            format!("{cm}+/ — Cycle Track Corner Mode"),
            "W / Shift+W — Next / Previous Track Width".into(),
            "' / \\ — Next / Previous Via Size".into(),
            "Backspace — Remove Last Track Segment".into(),
            "Enter / End — Finish Track".into(),
        ],
    )];

    let mut pages = vec![
        (
            EditorMode::Schematic,
            build_keymap_page("Schematic", KeyKind::Schematic, Vec::new()),
        ),
        (
            EditorMode::Pcb,
            build_keymap_page("PCB", KeyKind::Pcb, pcb_overrides),
        ),
        (EditorMode::Symbol, build_library_page("Symbol Editor", true)),
        (
            EditorMode::Footprint,
            build_library_page("Footprint Editor", false),
        ),
    ];

    if let Some(pos) = pages.iter().position(|(m, _)| *m == active) {
        let first = pages.remove(pos);
        pages.insert(0, first);
    }
    pages.into_iter().map(|(_, p)| p).collect()
}

/// Build the read-only About modal pages (`common.SuiteControl.about`).
pub(super) fn build_about_pages() -> Vec<Page> {
    let lines = vec![
        (LineKind::Head, "Backplane-eCAD".into()),
        (
            LineKind::Item,
            format!("Version: {}", env!("CARGO_PKG_VERSION")),
        ),
        (
            LineKind::Item,
            format!(
                "Platform: {} / {}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
        ),
        (LineKind::Gap, String::new()),
        (LineKind::Head, "Compatibility".into()),
        (
            LineKind::Text,
            "Native GPUI desktop editor for KiCad schematics (.kicad_sch), boards (.kicad_pcb), symbol libraries (.kicad_sym / .kicad_symdir), footprint libraries (.pretty / .kicad_mod), Gerbers, and 3D STEP/VRML models. Originated as a port of KiCad's board and schematic engine to Blood.".into(),
        ),
    ];
    vec![Page {
        title: "About".into(),
        parts: vec![Part {
            name: String::new(),
            lines,
        }],
    }]
}

impl KicadBloodPane {
    pub(super) fn show_hotkeys_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resolution = Some(resolution::Report::static_report(
            "Hotkeys",
            build_hotkeys_pages(self.mode()),
        ));
        self.focus.focus(window);
        cx.notify();
    }

    pub(super) fn show_about_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resolution = Some(resolution::Report::static_report(
            "About",
            build_about_pages(),
        ));
        self.focus.focus(window);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn hotkeys_pages_put_active_editor_first_and_reflect_real_keymap_bindings() {
        let pages = build_hotkeys_pages(EditorMode::Pcb);
        assert_eq!(pages.len(), 4);
        assert_eq!(pages[0].title, "PCB");
        assert_eq!(pages[1].title, "Schematic");
        assert_eq!(pages[2].title, "Symbol Editor");
        assert_eq!(pages[3].title, "Footprint Editor");

        let pcb_text: String = pages[0].parts[0]
            .lines
            .iter()
            .map(|(_, s)| s.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let sch_text: String = pages[1].parts[0]
            .lines
            .iter()
            .map(|(_, s)| s.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let sym_text: String = pages[2].parts[0]
            .lines
            .iter()
            .map(|(_, s)| s.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let fp_text: String = pages[3].parts[0]
            .lines
            .iter()
            .map(|(_, s)| s.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        // Real keymap bindings missing from hand-written palette text are present and scoped properly:
        assert!(sch_text.contains("J — Add Junction"));
        assert!(sch_text.contains("Q — Add No-Connect Flag"));
        assert!(sch_text.contains("X — Mirror Horizontally"));
        assert!(sch_text.contains("D — Open Datasheet"));
        assert!(sch_text.contains("F1 — List Hotkeys"));
        assert!(pcb_text.contains("X — Route Single Track"));
        assert!(pcb_text.contains("D — Drag"));
        assert!(pcb_text.contains("PageUp — Switch to Front Copper (F.Cu)"));
        assert!(pcb_text.contains("PageDown — Switch to Back Copper (B.Cu)"));
        assert!(pcb_text.contains("F — Attempt to Finish Track"));
        assert!(pcb_text.contains("F1 — List Hotkeys"));
        let through_row = pages[0].parts[0]
            .lines
            .iter()
            .find(|(_, s)| s.contains("Place Through Via to Layer"))
            .map(|(_, s)| s.as_str())
            .expect("through via row");
        let blind_row = pages[0].parts[0]
            .lines
            .iter()
            .find(|(_, s)| s.contains("Place Blind/Buried Via to Layer"))
            .map(|(_, s)| s.as_str())
            .expect("blind via row");
        assert!(through_row.contains("Shift+,") && !through_row.contains("Alt+"));
        assert!(blind_row.contains("Shift+,") && (blind_row.contains("Alt+") || blind_row.contains("Opt+")));
        assert!(pcb_text.contains("Sharp 45° Track Corners"));
        assert!(pcb_text.contains("Place Microvia Stack at End"));

        // Library editor pages skip empty keys (like Tool::TextBox) and include library-specific keys.
        assert!(!sym_text.contains("\n — "));
        assert!(sym_text.contains("L — Focus Library Tree Search"));
        assert!(sym_text.contains("Shift+B — Switch Alternate Body Style"));
        assert!(sym_text.contains("X / Y — Mirror Horizontally / Vertically"));
        assert!(fp_text.contains("X / Y — Mirror Horizontally / Vertically"));
        assert!(fp_text.contains("F — Zoom to Fit (or Flip Pad While Placing)"));
        assert!(fp_text.contains("E — Edit Pad Properties"));
        assert!(fp_text.contains("N — New Footprint"));
        assert!(fp_text.contains("Shift+P — Convert"));
        assert!(!fp_text.contains("Shift+P — Command Palette"));
    }

    #[test]
    fn about_pages_include_version_and_platform() {
        let pages = build_about_pages();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].title, "About");
        assert!(pages[0].parts[0]
            .lines
            .iter()
            .any(|(_, s)| s.contains(env!("CARGO_PKG_VERSION"))));
    }
}
