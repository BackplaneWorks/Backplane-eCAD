//! KiCad's `RunAction` from the editor's socket: its action names, run as the commands here.
//!
//! Which editor a request means, what is refused and in which words is KiCad's (`api_server.cpp`,
//! `api_handler_board.cpp`, `api_handler_sch.cpp`). An action without a counterpart here is one
//! that this editor does not have.
use super::*;
use crate::editors::line_modes::Lines;
use crate::editors::tools::{self, Way};

/// `ApiStatusCode`
const BAD_REQUEST: u8 = 3;
const UNHANDLED: u8 = 5;
const BUSY: u8 = 7;
pub(super) const OCCUPIED: &str = "KiCad is busy and cannot respond to API requests right now";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Does {
    /// An id of the command palette.
    Id(&'static str),
    Run(Command),
    Unselect,
    /// No net stands out any more.
    Dim,
    Shape(GraphicKind),
    Measures(dimensions::Kind),
    /// What a track does about what is in its way, or the next of these.
    Way(Option<Way>),
    /// An inner copper layer, from 1.
    Inner(u8),
    /// Shows or hides these, by their name in the panel.
    Object(&'static str),
    /// Sets an object class visible (`true`) or hidden (`false`) in the panel.
    SetObject(&'static str, bool),
    Panel(ui::PanelId),
    /// Saves every open modified document in this pane.
    SaveAll,
    /// Unroutes the selected track segment.
    UnrouteSegment,
    Mils(bool),
    /// Closer or further about the middle of the window.
    Zoom(bool),
    /// Center on contents (`false`) or selection (`true`), preserving current zoom scale.
    Center(bool),
    /// Pan the camera by 10 grid steps in world coordinates (`dx`, `dy` in -1..=1).
    Pan(i8, i8),
    Redraw,
    /// It is for a drawing under way, and while there is one the answer is busy, as in KiCad.
    Nothing,
    /// To another sheet.
    Go(Where),
    /// The next finding of the last check, or the one before.
    Finding(bool),
    PlanNote,
    PlanSplit,
    PlanDecide(PlanStep),
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum PlanStep {
    Wider,
    Narrower,
    Earlier,
    Later,
    Delete,
    Lock,
    Merge,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Where {
    Into,
    Out,
    Back,
    Forward,
    Next,
    Previous,
}
#[derive(Debug, PartialEq)]
struct Refusal(u8, String);

/// The approval of a routing plan is the person's, whoever asks here.
const PERSONS: [&str; 4] = ["accept", "reject", "approveLayer", "rejectLayer"];

const COMMON: &[(&str, Does)] = {
    use Command::*;
    use Does::*;
    &[
        ("Control.open", Run(Open)),
        ("Control.save", Run(Save)),
        ("Control.saveAll", SaveAll),
        ("Control.saveAs", Run(SaveAs)),
        ("Control.revert", Run(Revert)),
        ("Control.print", Run(Print)),
        ("Control.plot", Run(Export)),
        ("Control.pageSettings", Id("file.page_settings")),
        ("Control.exportForOlderVersion", Id("file.export_older")),
        ("Control.zoomFitScreen", Run(Fit)),
        ("Control.zoomFitObjects", Run(Fit)),
        ("Control.zoomFitSelection", Run(FitSelection)),
        ("Control.zoomIn", Run(ZoomIn)),
        ("Control.zoomOut", Run(ZoomOut)),
        ("Control.gridNext", Run(GridNext)),
        ("Control.gridPrev", Run(GridPrevious)),
        ("Control.resetLocalCoords", Run(ResetOrigin)),
        ("Control.toggleUnits", Run(Units)),
        ("Control.show3DViewer", Run(Page(EditorMode::Viewer3D))),
        ("Control.showSymbolEditor", Run(Page(EditorMode::Symbol))),
        ("Control.showFootprintEditor", Run(Page(EditorMode::Footprint))),
        ("Control.showProjectManager", Run(Page(EditorMode::Project))),
        ("Control.showCalculatorTools", Id("tools.pcb_calculator")),
        ("Control.updatePcbFromSchematic", Run(UpdatePcb)),
        ("Control.updateSchematicFromPCB", Run(UpdateSchematic)),
        ("SuiteControl.commandPalette", Run(Palette)),
        ("Control.commentToBackplane", Run(Comment)),
        ("Interactive.undo", Run(Undo)),
        ("Interactive.redo", Run(Redo)),
        ("Interactive.cut", Run(Cut)),
        ("Interactive.copy", Run(Copy)),
        ("Interactive.copyAsText", Run(CopyText)),
        ("Interactive.paste", Run(Paste)),
        ("Interactive.pasteSpecial", Run(PasteSpecial)),
        ("Interactive.duplicate", Run(Duplicate)),
        ("Interactive.delete", Run(Delete)),
        ("Interactive.cancel", Run(Cancel)),
        ("Interactive.selectAll", Run(SelectAll)),
        ("Interactive.unselectAll", Unselect),
        ("Interactive.finish", Nothing),
        ("InteractiveDrawing.deleteLastPoint", Nothing),
        ("InteractiveSelection.clear", Unselect),
        ("Interactive.find", Run(Find)),
        ("Interactive.findNext", Run(FindNext)),
        ("Interactive.findPrevious", Run(FindPrevious)),
        ("Interactive.group", Run(GroupItems)),
        ("Interactive.ungroup", Run(UngroupItems)),
        ("Interactive.addToGroup", Run(AddToGroup)),
        ("Interactive.removeFromGroup", Run(RemoveFromGroup)),
        ("Interactive.groupEnter", Run(EnterGroup)),
        ("Interactive.groupLeave", Run(LeaveGroup)),
        ("Interactive.selectSetRect", Id("select.rect")),
        ("Interactive.selectSetLasso", Id("select.lasso")),
        ("Interactive.deleteTool", Id("tool.delete_tool")),
        ("Interactive.findAndReplace", Run(Replace)),
        ("Interactive.measureTool", Run(Measure)),
        ("InteractiveSelection.selectionTool", Run(Cancel)),
        ("Control.zoomInCenter", Zoom(true)),
        ("Control.zoomOutCenter", Zoom(false)),
        ("Control.zoomRedraw", Redraw),
        ("Control.toggleGrid", Object("Grid")),
        ("Control.toggleCursor", Run(ToggleCursor)),
        ("Control.cursorSmallCrosshairs", Run(CursorSmall)),
        ("Control.cursorFullCrosshairs", Run(CursorFull)),
        ("Control.cursor45Crosshairs", Run(Cursor45)),
        ("Control.showProperties", Panel(ui::PanelId::Properties)),
        ("Control.metricUnits", Mils(false)),
        ("Control.mils", Mils(true)),
        ("Control.imperialUnits", Run(ImperialUnits)),
        ("Control.togglePolarCoords", Run(TogglePolarCoords)),
        ("Control.zoomCenter", Run(ZoomCenter)),
        ("Control.zoomTool", Run(ZoomTool)),
        ("Control.gridFast1", Run(GridFast1)),
        ("Control.gridFast2", Run(GridFast2)),
        ("Control.gridFastCycle", Run(GridFastCycle)),
        ("Control.toggleGridOverrides", Run(ToggleGridOverrides)),
        ("Checker.nextMarker", Finding(true)),
        ("Checker.prevMarker", Finding(false)),
        ("Control.showFootprintBrowser", Run(Page(EditorMode::Footprint))),
        ("Control.showSymbolBrowser", Run(Page(EditorMode::Symbol))),
        ("Control.centerContents", Center(false)),
        ("Control.centerSelection", Center(true)),
        ("Control.panLeft", Pan(-1, 0)),
        ("Control.panRight", Pan(1, 0)),
        ("Control.panUp", Pan(0, -1)),
        ("Control.panDown", Pan(0, 1)),
        ("Interactive.findNextMarker", Finding(true)),
        ("SuiteControl.openPreferences", Id("file.editing_options")),
        ("Control.editGrids", Id("view.edit_grids")),
        ("Control.toggleBoundingBoxes", Run(ToggleBoundingBoxes)),
        ("Groups.groupProperties", Id("group.properties")),
        ("TableEditor.addRowAbove", Id("table.add_row_above")),
        ("TableEditor.addRowBelow", Id("table.add_row_below")),
        ("TableEditor.addColBefore", Id("table.add_col_before")),
        ("TableEditor.addColAfter", Id("table.add_col_after")),
        ("TableEditor.deleteRows", Id("table.delete_rows")),
        ("TableEditor.deleteColumns", Id("table.delete_columns")),
        ("TableEditor.unmergeCell", Id("table.unmerge_cell")),
        ("TableEditor.exportTableCSV", Id("table.export_csv")),
        ("Control.cursorUp", Run(CursorStep { dx: 0, dy: -1, fast: false })),
        ("Control.cursorDown", Run(CursorStep { dx: 0, dy: 1, fast: false })),
        ("Control.cursorLeft", Run(CursorStep { dx: -1, dy: 0, fast: false })),
        ("Control.cursorRight", Run(CursorStep { dx: 1, dy: 0, fast: false })),
        ("Control.cursorUpFast", Run(CursorStep { dx: 0, dy: -1, fast: true })),
        ("Control.cursorDownFast", Run(CursorStep { dx: 0, dy: 1, fast: true })),
        ("Control.cursorLeftFast", Run(CursorStep { dx: -1, dy: 0, fast: true })),
        ("Control.cursorRightFast", Run(CursorStep { dx: 1, dy: 0, fast: true })),
        ("Control.cursorClick", Run(CursorClick)),
        ("Control.cursorDblClick", Run(CursorDblClick)),
    ]
};

/// Common ones that only the board has here.
const BOARD_COMMON: &[(&str, Does)] = &[
    ("Control.highContrastMode", Does::Run(Command::HighContrastMode)),
    ("Control.highContrastModeCycle", Does::Run(Command::HighContrastModeCycle)),
    ("Control.magneticSnapActiveLayer", Does::Run(Command::MagneticSnapActiveLayer)),
    ("Control.magneticSnapAllLayers", Does::Run(Command::MagneticSnapAllLayers)),
    ("Control.magneticSnapToggle", Does::Run(Command::MagneticSnapToggle)),
    ("Control.saveCopy", Does::Run(Command::SaveCopy)),
    ("Control.gridSetOrigin", Does::Id("board.grid_origin")),
    ("Control.editGridOrigin", Does::Id("board.grid_origin")),
    ("Control.gridResetOrigin", Does::Id("board.grid_origin_reset")),
];

const SCHEMATIC: &[(&str, Does)] = {
    use Command::*;
    use Does::*;
    &[
        ("EditorControl.saveCurrSheetCopyAs", Run(SaveCopy)),
        ("InteractiveDrawingLineWireBus.switchPosture", Run(Posture)),
        ("EditorControl.lineModeFree", Run(LineMode(Some(Lines::Free)))),
        ("EditorControl.lineModeOrthonal", Run(LineMode(Some(Lines::Right)))),
        ("EditorControl.lineMode45", Run(LineMode(Some(Lines::Eighth)))),
        ("EditorControl.lineModeNext", Run(LineMode(None))),
        ("EditorControl.togglePinAltIcons", Object("Alternate pin icons")),
        ("EditorControl.showERCErrors", Run(ShowErcErrors)),
        ("EditorControl.showERCWarnings", Run(ShowErcWarnings)),
        ("EditorControl.showERCExclusions", Run(ShowErcExclusions)),
        ("EditorControl.showHiddenPins", Object("Hidden pins")),
        ("EditorControl.showNetNavigator", Run(NetNavigator)),
        ("InteractiveEdit.findNetInInspector", Run(FindNet)),
        ("EditorControl.nextNetItem", Run(NetItem(true))),
        ("EditorControl.previousNetItem", Run(NetItem(false))),
        ("EditorControl.showHiddenFields", Object("Hidden fields")),
        ("EditorControl.showDirectiveLabels", Object("Directive labels")),
        ("Align.alignLeft", Id("align.left")),
        ("Align.alignRight", Id("align.right")),
        ("Align.alignTop", Id("align.top")),
        ("Align.alignBottom", Id("align.bottom")),
        ("Align.alignCenterX", Id("align.center_h")),
        ("Align.alignCenterY", Id("align.center_v")),
        ("AlignToGrid", Id("align.grid")),
        ("EditorControl.annotate", Id("tools.annotate")),
        ("EditorControl.assignFootprints", Id("tools.assign_footprints")),
        ("EditorControl.editSymbolFields", Id("tools.bom")),
        ("EditorControl.generateBOM", Id("tools.bom")),
        ("EditorControl.editPageNumber", Id("edit.sheet_page")),
        ("EditorControl.exportNetlist", Run(Export)),
        ("EditorControl.importGraphics", Run(ImportGraphics)),
        ("EditorControl.nextUnit", Run(NextUnit)),
        ("EditorControl.highlightNet", Run(Highlight)),
        ("EditorControl.incrementAnnotations", Id("tools.increment_annotations")),
        ("EditorControl.addVariant", Id("sch.variant_add")),
        ("EditorControl.removeVariant", Id("sch.variant_remove")),
        ("EditorControl.editVariantDescription", Id("sch.variant_description")),
        ("EditorControl.renameVariant", Id("sch.variant_rename")),
        ("EditorControl.copyVariant", Id("sch.variant_copy")),
        ("EditorControl.clearHighlight", Dim),
        ("EditorControl.showPcbNew", Run(Page(EditorMode::Pcb))),
        ("EditorTool.showHierarchy", Id("sch.hierarchy")),
        ("InspectionTool.runERC", Id("inspect.erc")),
        ("InteractiveDrawing.drawSheet", Run(Sheet)),
        ("InteractiveDrawing.drawTable", Run(Table)),
        ("InteractiveDrawing.drawTextBox", Run(TextBox)),
        ("InteractiveDrawing.drawRuleArea", Run(RuleArea)),
        ("InteractiveDrawing.placeBusWireEntry", Run(BusEntry)),
        ("InteractiveDrawing.placeClassLabel", Run(ClassFlag)),
        ("InteractiveDrawing.placeGlobalLabel", Run(GlobalLabel)),
        ("InteractiveDrawing.placeHierarchicalLabel", Run(HierLabel)),
        ("InteractiveDrawing.placeLabel", Run(Label)),
        ("InteractiveDrawing.placeImage", Run(Picture)),
        ("InteractiveDrawing.placeJunction", Run(Junction)),
        ("InteractiveDrawing.placeNoConnect", Run(NoConnect)),
        ("InteractiveDrawing.placeNextSymbolUnit", Run(NextUnit)),
        ("InteractiveDrawing.placePowerSymbol", Id("sch.place_power")),
        ("InteractiveDrawing.placeSchematicText", Run(Text)),
        ("InteractiveDrawing.placeSheetPin", Run(SheetPin)),
        ("InteractiveDrawing.autoplaceAllSheetPins", Run(AllSheetPins)),
        ("InteractiveDrawing.placeSymbol", Run(Place)),
        ("InteractiveDrawing.syncSheetPins", Run(SyncSheetPins)),
        ("InteractiveDrawing.syncAllSheetsPins", Run(SyncSheetPins)),
        ("InteractiveDrawingLineWireBus.drawWires", Run(Wire)),
        ("InteractiveDrawingLineWireBus.drawBuses", Run(Bus)),
        ("InteractiveDrawingLineWireBus.drawLines", Run(Line)),
        ("InteractiveDrawingLineWireBus.unfoldBus", Run(Unfold)),
        ("InteractiveDrawingLineWireBus.undoLastSegment", Nothing),
        ("InteractiveDrawing.closeOutline", Nothing),
        ("InteractiveEdit.assignNetclass", Run(NetClass)),
        ("InteractiveEdit.autoplaceFields", Run(AutoplaceFields)),
        ("InteractiveEdit.breakWire", Id("route.break")),
        ("InteractiveEdit.slice", Id("wire.slice")),
        ("InteractiveEdit.changeSymbol", Run(ChangeSymbol)),
        ("InteractiveEdit.updateSymbols", Run(UpdateSymbols)),
        ("InteractiveEdit.cleanupSheetPins", Run(CleanSheetPins)),
        ("InteractiveEdit.createBusAlias", Id("edit.create_bus_alias")),
        ("InteractiveEdit.editTextAndGraphics", Id("edit.text_graphics")),
        ("InteractiveEdit.lock", Run(Lock)),
        ("InteractiveEdit.unlock", Run(Unlock)),
        ("InteractiveEdit.toggleLock", Run(ToggleLock)),
        ("InteractiveEdit.mirrorH", Run(Flip)),
        ("InteractiveEdit.mirrorV", Run(FlipVertical)),
        ("InteractiveEdit.rotateCCW", Run(Rotate)),
        ("InteractiveEdit.rotateCW", Run(RotateBack)),
        ("InteractiveEdit.properties", Run(Properties)),
        ("InteractiveEdit.repeatDrawItem", Run(RepeatLast)),
        ("InteractiveEdit.swap", Run(SwapPlaces)),
        ("InteractiveEdit.swapPins", Run(SwapPins)),
        ("InteractiveEdit.swapPinLabels", Run(SwapPinLabels)),
        ("InteractiveEdit.swapUnitLabels", Run(SwapUnitLabels)),
        ("InteractiveEdit.toLabel", Id("edit.to_label")),
        ("InteractiveEdit.toGLabel", Id("edit.to_global_label")),
        ("InteractiveEdit.toHLabel", Id("edit.to_hier_label")),
        ("InteractiveEdit.toCLabel", Id("edit.to_class_flag")),
        ("InteractiveEdit.toText", Id("edit.to_text")),
        ("InteractiveEdit.toTextBox", Id("edit.to_text_box")),
        ("InteractiveMove.move", Run(Move)),
        ("InteractiveMove.drag", Run(Drag)),
        ("InteractiveSelection.SelectConnection", Run(SelectConnection)),
        ("PointEditor.addCorner", Run(AddCorner)),
        ("PointEditor.removeCorner", Run(RemoveCorner)),
        ("EditorControl.showSimulator", Id("tools.spice")),
        ("EditorControl.setDNP", Id("edit.sch_toggle_dnp")),
        ("EditorControl.setExcludeFromBOM", Id("edit.sch_toggle_exclude_bom")),
        ("EditorControl.setExcludeFromBoard", Id("edit.sch_toggle_exclude_board")),
        ("EditorControl.setExcludeFromSimulation", Id("edit.sch_toggle_exclude_sim")),
        ("EditorControl.setExcludeFromPosFiles", Id("edit.sch_toggle_exclude_pos")),
        ("InteractiveDrawing.drawCircle", Shape(GraphicKind::Circle)),
        ("InteractiveDrawing.drawRectangle", Shape(GraphicKind::Rect)),
        ("InteractiveDrawing.drawArc", Shape(GraphicKind::Arc)),
        ("InteractiveDrawing.drawArcCenter", Shape(GraphicKind::Arc)),
        ("InteractiveDrawing.drawBezier", Shape(GraphicKind::Curve)),
        ("InteractiveDrawing.drawEllipse", Shape(GraphicKind::Ellipse)),
        ("InteractiveDrawing.drawEllipseArc", Shape(GraphicKind::EllipseArc)),
        ("InteractiveEdit.changeSymbols", Run(ChangeSymbol)),
        ("InteractiveEdit.updateSymbol", Run(UpdateSymbols)),
        ("InteractiveEdit.symbolProperties", Run(Properties)),
        ("InteractiveEdit.editReference", Run(EditReference)),
        ("InteractiveEdit.editValue", Run(EditValue)),
        ("InteractiveEdit.editFootprint", Run(EditFootprint)),
        ("InteractiveEdit.toggleDeMorgan", Id("edit.cycle_body_style")),
        ("NavigateTool.enterSheet", Go(Where::Into)),
        ("NavigateTool.leaveSheet", Go(Where::Out)),
        ("NavigateTool.up", Go(Where::Out)),
        ("NavigateTool.back", Go(Where::Back)),
        ("NavigateTool.forward", Go(Where::Forward)),
        ("NavigateTool.next", Go(Where::Next)),
        ("NavigateTool.previous", Go(Where::Previous)),
        ("InteractiveDrawing.drawPolygon", Shape(GraphicKind::Poly)),
        ("EditorControl.selectOnPCB", Id("view.cross_probe")),
        ("EditorControl.highlightNetTool", Run(Highlight)),
        ("EditorControl.generateBOMLegacy", Id("tools.bom")),
        ("EditorControl.importFPAssignments", Id("tools.assign_footprints")),
        ("EditorControl.ddImportGraphics", Run(ImportGraphics)),
        ("EditorControl.ddAddImage", Run(Picture)),
        ("EditorControl.importNonKicadSchematic", Id("file.import_foreign")),
        ("InteractiveSelection.SelectNode", Run(SelectConnection)),
        ("InteractiveSelection.SyncSelection", Id("view.cross_probe")),
    ]
};

const BOARD: &[(&str, Does)] = {
    use Command::*;
    use Does::*;
    &[
        ("EditorControl.lineModeFree", Run(LineMode(Some(Lines::Free)))),
        ("EditorControl.lineModeOrthonal", Run(LineMode(Some(Lines::Right)))),
        ("EditorControl.lineMode45", Run(LineMode(Some(Lines::Eighth)))),
        ("EditorControl.lineModeNext", Run(LineMode(None))),
        ("AlignAndDistribute.alignLeft", Id("align.left")),
        ("AlignAndDistribute.alignRight", Id("align.right")),
        ("AlignAndDistribute.alignTop", Id("align.top")),
        ("AlignAndDistribute.alignBottom", Id("align.bottom")),
        ("AlignAndDistribute.alignCenterX", Id("align.center_h")),
        ("AlignAndDistribute.alignCenterY", Id("align.center_v")),
        ("Array.createArray", Run(CreateArray)),
        ("Control.layerTop", Run(FrontLayer)),
        ("Control.layerBottom", Run(BackLayer)),
        ("Control.layerNext", Run(LayerNext)),
        ("Control.changeTrackLayerNext", Run(TracksToNext)),
        ("Control.changeTrackLayerPrev", Run(TracksToPrevious)),
        ("InteractiveEdit.changeTrackWidth", Run(TracksSized)),
        ("Control.layerPrev", Run(LayerPrevious)),
        ("Control.layerToggle", Run(LayerToggle)),
        ("Control.layerPairPresetCycle", Run(NextLayerPair)),
        ("InteractiveRouter.SelectLayerPair", Id("layer.pair")),
        ("InteractiveRouter.AttemptFinish", Run(AttemptFinish)),
        ("InteractiveRouter.ContinueFromEnd", Run(RouteFromEnd)),
        ("InteractiveRouter.RouteSelected", Id("route.selected")),
        ("InteractiveRouter.RouteSelectedFromEnd", Id("route.selected_from_end")),
        ("InteractiveRouter.Autoroute", Id("route.selected_alone")),
        ("Control.flipBoard", Run(FlipBoard)),
        ("Control.trackDisplayMode", Run(TrackDisplayMode)),
        ("Control.viaDisplayMode", Run(ViaDisplayMode)),
        ("Control.padDisplayMode", Run(PadDisplayMode)),
        ("Control.graphicOutlines", Run(GraphicOutlines)),
        ("Control.textOutlines", Run(TextOutlines)),
        ("Control.layerAlphaInc", Run(LayerAlphaInc)),
        ("Control.layerAlphaDec", Run(LayerAlphaDec)),
        ("Control.ratsnestLineMode", Run(RatsnestLineMode)),
        ("EditorControl.autoTrackWidth", Run(StartingWidth)),
        ("EditorControl.hideNet", Run(NetLines(super::hidden_nets::Lines::Hide))),
        ("EditorControl.showNet", Run(NetLines(super::hidden_nets::Lines::Show))),
        ("Control.ratsnestModeCycle", Run(RatsnestModeCycle)),
        ("Control.localRatsnestTool", Run(LocalRatsnestTool)),
        ("Control.showNetInspector", Id("view.nets")),
        ("Convert.convertToArc", Id("shape.to_arc")),
        ("Convert.convertToKeepout", Id("shape.to_rule_area")),
        ("Convert.convertToLines", Id("shape.to_lines")),
        ("Convert.convertToPoly", Id("shape.to_polygon")),
        ("Convert.convertToTracks", Id("shape.to_tracks")),
        ("Convert.convertToZone", Id("shape.to_zone")),
        ("Convert.outsetItems", Id("shape.outset")),
        ("DRCTool.runDRC", Id("inspect.drc")),
        ("EditorControl.assignNetclass", Run(NetClass)),
        ("EditorControl.boardSetup", Id("file.board_setup")),
        ("EditorControl.drillSetOrigin", Id("board.drill_origin")),
        ("EditorControl.drillResetOrigin", Id("board.drill_origin_reset")),
        ("EditorControl.exportGenCAD", Run(Export)),
        ("EditorControl.exportIDF", Run(Export)),
        ("EditorControl.exportSTEP", Run(Export)),
        ("EditorControl.exportVRML", Run(Export)),
        ("EditorControl.generateD356File", Run(Export)),
        ("EditorControl.generateDrillFiles", Run(Export)),
        ("EditorControl.generateGerbers", Run(Export)),
        ("EditorControl.generateIPC2581File", Run(Export)),
        ("EditorControl.generatePosFile", Run(Export)),
        ("EditorControl.highlightNet", Run(Highlight)),
        ("EditorControl.clearHighlight", Dim),
        ("EditorControl.lock", Run(Lock)),
        ("EditorControl.unlock", Run(Unlock)),
        ("EditorControl.toggleLock", Run(ToggleLock)),
        ("EditorControl.placeFootprint", Run(Place)),
        ("EditorControl.showEeschema", Run(Page(EditorMode::Schematic))),
        ("EditorControl.trackWidthInc", Run(WidthNext)),
        ("EditorControl.trackWidthDec", Run(WidthPrevious)),
        ("EditorControl.viaSizeInc", Run(ViaNext)),
        ("EditorControl.viaSizeDec", Run(ViaPrevious)),
        ("EditorControl.zoneDuplicate", Run(CopyZone)),
        ("EditorControl.zoneMerge", Run(MergeZones)),
        ("EditorControl.zonePriorityRaise", Id("zone.raise")),
        ("EditorControl.zonePriorityLower", Id("zone.lower")),
        ("EditorControl.zonePriorityMoveToTop", Id("zone.top")),
        ("EditorControl.zonePriorityMoveToBottom", Id("zone.bottom")),
        ("GlobalEdit.changeFootprint", Run(ChangeFootprint)),
        ("GlobalEdit.updateFootprints", Run(UpdateFootprints)),
        ("GlobalEdit.cleanupGraphics", Id("edit.cleanup_graphics")),
        ("GlobalEdit.cleanupTracksAndVias", Id("edit.cleanup_tracks")),
        ("GlobalEdit.editTeardrops", Id("edit.teardrops")),
        ("GlobalEdit.editTextAndGraphics", Id("edit.text_graphics")),
        ("GlobalEdit.editTracksAndVias", Id("edit.tracks_vias")),
        ("GlobalEdit.globalDeletions", Id("edit.global_delete")),
        ("GlobalEdit.removeUnusedPads", Id("edit.unused_pads")),
        ("GlobalEdit.swapLayers", Id("edit.swap_layers")),
        ("ReannotateTool.ShowReannotateDialog", Id("tools.reannotate")),
        ("InspectionTool.showEmSimulator", Id("tools.em_simulator")),
        ("InspectionTool.simulateSelectedInEmSim", Id("tools.em_simulate_selected")),
        ("InspectionTool.ShowBoardStatistics", Id("tools.board_statistics")),
        ("InteractiveDrawing.barcode", Run(Barcode)),
        ("InteractiveDrawing.closeOutline", Nothing),
        ("InteractiveRouter.UndoLastSegment", Nothing),
        // The keys of a track being drawn, which KiCad does not take from another program either.
        ("InteractiveRouter.PlaceVia", Nothing),
        ("InteractiveRouter.PlaceBlindVia", Nothing),
        ("InteractiveRouter.PlaceMicroVia", Nothing),
        ("InteractiveRouter.PlaceViaStack", Nothing),
        ("InteractiveRouter.SelLayerAndPlaceVia", Nothing),
        ("InteractiveRouter.SelLayerAndPlaceBlindVia", Nothing),
        ("InteractiveRouter.SelLayerAndPlaceMicroVia", Nothing),
        ("InteractiveRouter.SwitchPosture", Nothing),
        ("InteractiveRouter.CustomTrackViaSize", Nothing),
        ("InteractiveRouter.SwitchRoundingToNext", Nothing),
        ("InteractiveRouter.SwitchRounding45", Nothing),
        ("InteractiveRouter.SwitchRounding90", Nothing),
        ("InteractiveRouter.SwitchRoundingArc45", Nothing),
        ("InteractiveRouter.SwitchRoundingArc90", Nothing),
        ("InteractiveEdit.skip", Nothing),
        ("InteractiveDrawing.drawTable", Run(Table)),
        ("InteractiveDrawing.line", Run(Line)),
        ("InteractiveDrawing.placeDrillChart", Run(DrillChart)),
        ("InteractiveDrawing.placeDrillMap", Run(DrillMap)),
        ("InteractiveDrawing.placeImportedGraphics", Run(ImportGraphics)),
        ("InteractiveDrawing.placePoint", Run(Point)),
        ("InteractiveDrawing.placeReferenceImage", Run(Picture)),
        ("InteractiveDrawing.placeStackup", Run(StackupTable)),
        ("InteractiveDrawing.ruleArea", Run(RuleArea)),
        ("InteractiveDrawing.similarZone", Run(SimilarZone)),
        ("InteractiveDrawing.text", Run(Text)),
        ("InteractiveDrawing.textbox", Run(TextBox)),
        ("InteractiveDrawing.via", Run(Via)),
        ("InteractiveDrawing.viaStack", Run(StackPlace)),
        ("InteractiveDrawing.zone", Run(Zone)),
        ("InteractiveDrawing.zoneCutout", Run(CutZone)),
        ("InteractiveEdit.chamferLines", Id("shape.chamfer")),
        ("InteractiveEdit.dogboneCorners", Id("shape.dogbone")),
        ("InteractiveEdit.extendLines", Id("shape.extend")),
        ("InteractiveEdit.filletLines", Id("shape.fillet")),
        ("InteractiveEdit.healShapes", Id("shape.heal")),
        ("InteractiveEdit.simplifyPolygons", Id("shape.simplify")),
        ("InteractiveEdit.mergePolygons", Id("shape.merge")),
        ("InteractiveEdit.subtractPolygons", Id("shape.subtract")),
        ("InteractiveEdit.intersectPolygons", Id("shape.intersect")),
        ("InteractiveEdit.deleteFull", Run(DeleteFull)),
        ("InteractiveEdit.flip", Run(Flip)),
        ("InteractiveEdit.toggleExcludeFromBOM", Id("edit.toggle_exclude_bom")),
        ("InteractiveEdit.toggleExcludeFromPosFiles", Id("edit.toggle_exclude_pos")),
        ("InteractiveEdit.toggleExcludeFromSim", Id("edit.toggle_exclude_sim")),
        ("InteractiveEdit.swapPadNets", Id("edit.swap_pad_nets")),
        ("InteractiveEdit.swapGateNets", Id("edit.swap_gate_nets")),
        ("PadTool.CopyPadSettings", Id("edit.copy_pad_settings")),
        ("PadTool.ApplyPadSettings", Id("edit.apply_pad_settings")),
        ("PadTool.PushPadSettings", Id("edit.push_pad_settings")),
        ("InteractiveEdit.mirrorHoriontally", Run(MirrorAcross)),
        ("InteractiveEdit.mirrorVertically", Run(MirrorDown)),
        ("InteractiveEdit.mirrorInteractive", Run(MirrorAbout)),
        ("InteractiveEdit.moveExact", Run(MoveExactly)),
        ("InteractiveEdit.properties", Run(Properties)),
        ("InteractiveEdit.rotateCcw", Run(Rotate)),
        ("InteractiveEdit.rotateCw", Run(RotateBack)),
        ("InteractiveEdit.rotateInteractive", Run(RotateFreely)),
        ("InteractiveEdit.swap", Run(SwapPlaces)),
        ("InteractiveMove.move", Run(Move)),
        ("InteractiveMove.moveIndividually", Run(MoveEach)),
        ("InteractiveMove.moveWithReference", Run(MoveByPoint)),
        ("InteractiveMove.copyWithReference", Run(CopyByPoint)),
        ("InteractiveEdit.FindMove", Run(FindToMove)),
        ("InteractiveEdit.packAndMoveFootprints", Run(PackToMove)),
        ("InteractiveRouter.BreakTrack", Id("route.break")),
        ("InteractiveRouter.OptimizeSelected", Id("route.optimize")),
        ("InteractiveRouter.DiffPair", Run(RoutePair)),
        ("InteractiveRouter.Drag45Degree", Run(Drag)),
        ("InteractiveRouter.DragFreeAngle", Run(DragFree)),
        ("InteractiveRouter.SingleTrack", Run(Route)),
        // What the board was asked to clear its selection with before KiCad renamed it.
        ("InteractiveSelection.ClearSelection", Unselect),
        ("InteractiveSelection.DeselectNet", Run(DeselectNet)),
        ("InteractiveSelection.GrabUnconnected", Run(GrabUnconnected)),
        ("InteractiveSelection.SelectConnection", Run(SelectConnection)),
        ("InteractiveSelection.SelectNet", Run(SelectNet)),
        ("InteractiveSelection.SelectNetChain", Id("select.net_chain")),
        ("InteractiveSelection.SelectSameSheet", Id("select.same_sheet")),
        ("InteractiveSelection.SelectOnSheet", Id("select.on_sheet")),
        ("InteractiveSelection.FilterSelection", Id("select.filter")),
        ("InteractiveSelection.SelectUnconnected", Run(SelectUnconnected)),
        ("InteractiveSelection.unrouteSelected", Run(Unroute)),
        ("InteractiveDrawing.incWidth", Id("draw.thicker")),
        ("InteractiveDrawing.decWidth", Id("draw.thinner")),
        ("lengthTuner.SpacingIncrease", Id("tune.wider")),
        ("lengthTuner.SpacingDecrease", Id("tune.narrower")),
        ("lengthTuner.AmplIncrease", Id("tune.higher")),
        ("lengthTuner.AmplDecrease", Id("tune.lower")),
        ("LengthTuner.TuneSingleTrack", Run(TuneLength)),
        ("LengthTuner.TuneDiffPair", Run(TunePair)),
        ("LengthTuner.TuneDiffPairSkew", Run(TuneSkew)),
        ("Plan.drawCorridor", Run(PlanCorridor)),
        ("Plan.drawPlane", Run(PlanPlane)),
        ("Plan.togglePlanView", Run(PlanView)),
        ("PointEditor.addCorner", Run(AddCorner)),
        ("PointEditor.removeCorner", Run(RemoveCorner)),
        ("PointEditor.chamferCorner", Id("edit.chamfer_corner")),
        ("PositionRelative.positionRelative", Run(PositionRelative)),
        ("ZoneFiller.zoneFillAll", Run(FillZones)),
        ("ZoneFiller.zoneUnfill", Id("zone.unfill")),
        ("ZoneFiller.zoneUnfillAll", Run(UnfillAll)),
        ("AlignAndDistribute.distributeHorizontallyCenters", Id("distribute.h")),
        ("AlignAndDistribute.distributeVerticallyCenters", Id("distribute.v")),
        ("AlignAndDistribute.distributeHorizontallyGaps", Id("distribute.gaps_h")),
        ("AlignAndDistribute.distributeVerticallyGaps", Id("distribute.gaps_v")),
        ("Control.showLayersManager", Panel(ui::PanelId::Layers)),
        ("Control.showRatsnest", Object("Ratsnest")),
        ("EditorControl.drillOrigin", Id("board.drill_origin")),
        ("Generator.makeViaStack", Run(StackFrom)),
        ("GlobalEdit.changeFootprints", Run(ChangeFootprint)),
        ("GlobalEdit.updateFootprint", Run(UpdateFootprints)),
        ("InteractiveDrawing.circle", Shape(GraphicKind::Circle)),
        ("InteractiveDrawing.rectangle", Shape(GraphicKind::Rect)),
        ("InteractiveDrawing.arc", Shape(GraphicKind::Arc)),
        ("InteractiveDrawing.arcCenter", Shape(GraphicKind::Arc)),
        ("InteractiveDrawing.bezier", Shape(GraphicKind::Curve)),
        ("InteractiveDrawing.ellipse", Shape(GraphicKind::Ellipse)),
        ("InteractiveDrawing.ellipseArc", Shape(GraphicKind::EllipseArc)),
        ("InteractiveDrawing.graphicPolygon", Shape(GraphicKind::Poly)),
        ("InteractiveDrawing.alignedDimension", Measures(dimensions::Kind::Aligned)),
        ("InteractiveDrawing.orthogonalDimension", Measures(dimensions::Kind::Orthogonal)),
        ("InteractiveDrawing.radialDimension", Measures(dimensions::Kind::Radial)),
        ("InteractiveDrawing.leader", Measures(dimensions::Kind::Leader)),
        ("InteractiveDrawing.centerDimension", Measures(dimensions::Kind::Center)),
        ("InteractiveRouter.HighlightMode", Way(Some(tools::Way::Free))),
        ("InteractiveRouter.ShoveMode", Way(Some(tools::Way::Shove))),
        ("InteractiveRouter.WalkaroundMode", Way(Some(tools::Way::Walk))),
        ("InteractiveRouter.CycleRouterMode", Way(None)),
        ("Plan.addNote", PlanNote),
        ("Plan.splitGroup", PlanSplit),
        ("Plan.toggleShowPlan", Run(PlanView)),
        ("Plan.wider", PlanDecide(PlanStep::Wider)),
        ("Plan.narrower", PlanDecide(PlanStep::Narrower)),
        ("Plan.routeEarlier", PlanDecide(PlanStep::Earlier)),
        ("Plan.routeLater", PlanDecide(PlanStep::Later)),
        ("Plan.deleteItems", PlanDecide(PlanStep::Delete)),
        ("Plan.toggleLock", PlanDecide(PlanStep::Lock)),
        ("Plan.mergeGroups", PlanDecide(PlanStep::Merge)),
        ("InteractiveSelection.SelectOnSchematic", Id("view.cross_probe")),
        ("InteractiveSelection.SyncSelection", Id("view.cross_probe")),
        ("EditorControl.highlightNetSelection", Run(Highlight)),
        ("EditorControl.toggleNetHighlight", Run(ToggleNetHighlight)),
        ("EditorControl.toggleLastNetHighlight", Run(ToggleLastNetHighlight)),
        ("EditorControl.showConstraintsPanel", Id("file.board_setup")),
        ("DRETool.drcRuleEditor", Id("file.board_setup")),
        ("InteractiveDrawing.ddImportGraphics", Run(ImportGraphics)),
        ("InteractiveEdit.filletTracks", Id("shape.fillet")),
        ("EditorControl.openNonKicadBoard", Id("file.import_foreign")),
        ("Control.netColorMode", Run(NetColorModeCycle)),
        ("Control.zoneDisplayToggle", Run(ZoneDisplayToggle)),
        ("Control.zoneDisplayEnable", Run(ZoneDisplayFilled)),
        ("Control.zoneDisplayDisable", Run(ZoneDisplayOutlines)),
        ("Control.zoneDisplayOutlines", Run(ZoneDisplayFractured)),
        ("Control.zoneDisplayTesselation", Run(ZoneDisplayTriangulated)),
        ("GraphicEdit.extend", Id("shape.extend_to")),
        ("GraphicEdit.trim", Id("shape.trim")),
        ("InteractiveSelection.unrouteSegment", UnrouteSegment),
        ("Plan.edit", Run(PlanView)),
    ]
};

/// What `action` does in the editor of `mode`. KiCad's two editors share the common ones.
fn does(action: &str, mode: EditorMode) -> Option<Does> {
    let (family, name) = action.split_once('.')?;
    if let (Some(n), "pcbnew", EditorMode::Pcb) = (name.strip_prefix("Control.layerInner"), family, mode) {
        return n.parse().ok().filter(|i: &u8| (1..=30).contains(i) && i.to_string() == n).map(Does::Inner);
    }
    let list = match (family, mode) {
        ("common", EditorMode::Pcb) if BOARD_COMMON.iter().any(|(n, _)| *n == name) => BOARD_COMMON,
        ("common", _) => COMMON,
        ("eeschema", EditorMode::Schematic | EditorMode::Pcb) if COUNTS.iter().any(|(n, _)| *n == name) => COUNTS,
        ("eeschema", EditorMode::Schematic) => SCHEMATIC,
        ("pcbnew", EditorMode::Pcb) => BOARD,
        _ => return None,
    };
    list.iter().find(|(n, _)| *n == name).map(|(_, d)| *d)
}

/// KiCad's board editor takes these by the schematic's names too.
const COUNTS: &[(&str, Does)] = &[
    ("Interactive.increment", Does::Id("edit.increment")),
    ("Interactive.incrementPrimary", Does::Id("edit.increment")),
    ("Interactive.decrementPrimary", Does::Id("edit.decrement")),
    ("Interactive.incrementSecondary", Does::Id("edit.increment_secondary")),
    ("Interactive.decrementSecondary", Does::Id("edit.decrement_secondary")),
];

/// The editor for a request and what to do there. `frame` is KiCad's `FrameType`, 0 for none.
fn choose(action: &str, frame: u64, open: impl Fn(EditorMode) -> bool) -> Result<(EditorMode, Does), Refusal> {
    let bad = |why: String| Err(Refusal(BAD_REQUEST, why));
    let named = match frame {
        0 => None,
        2 => Some((EditorMode::Schematic, "FT_SCHEMATIC_EDITOR")),
        3 => Some((EditorMode::Pcb, "FT_PCB_EDITOR")),
        other => {
            let name = match other {
                1 => "FT_PROJECT_MANAGER".to_owned(),
                4 => "FT_SPICE_SIMULATOR".to_owned(),
                5 => "FT_SYMBOL_EDITOR".to_owned(),
                6 => "FT_FOOTPRINT_EDITOR".to_owned(),
                7 => "FT_DRAWING_SHEET_EDITOR".to_owned(),
                // An enum on the wire is 32 bits, with its sign.
                n => format!("frame {}", n as i32),
            };
            return bad(format!("RunAction: {name} does not accept actions (only FT_PCB_EDITOR and FT_SCHEMATIC_EDITOR do)"));
        }
    };
    let mode = match named {
        Some((mode, _)) => mode,
        None if action.starts_with("eeschema.") => EditorMode::Schematic,
        None if action.starts_with("pcbnew.") || open(EditorMode::Pcb) => EditorMode::Pcb,
        None => EditorMode::Schematic,
    };
    if !open(mode) {
        return match named {
            Some((_, name)) => bad(format!("RunAction: {name} is not open")),
            None => Err(Refusal(UNHANDLED, String::new())),
        };
    }
    if mode == EditorMode::Pcb && action.strip_prefix("pcbnew.Plan.").is_some_and(|a| PERSONS.contains(&a)) {
        return bad("approval is the person's: ask them to approve it in KiCad or in Backplane".into());
    }
    match (does(action, mode), named) {
        (Some(does), _) => Ok((mode, does)),
        (None, Some((_, name))) => bad(format!("RunAction: {name} has no action {action}")),
        (None, None) => Err(Refusal(UNHANDLED, String::new())),
    }
}

fn answer(request: IpcEnvelope, result: Result<(), Refusal>) {
    request.reply_ok(match result {
        Ok(()) => json!({"status": 0}),
        Err(Refusal(status, why)) => json!({"status": status, "error": why}),
    });
}

impl KicadBloodPane {
    /// The pane that has this editor, `Some(None)` for this one: one that shows it first, and
    /// among those the one the person is in.
    pub(super) fn pane_with(&self, mode: EditorMode, cx: &App) -> Option<Option<Entity<Self>>> {
        let active = self.group.active.get();
        let rank = |pane: &Self, id: EntityId| pane.sheets.contains_key(&mode).then(|| (pane.mode() == mode, id == active));
        let own = rank(self, self.id());
        let best = self.other_panes().into_iter().filter_map(|p| Some((rank(p.read(cx), p.entity_id())?, p))).max_by_key(|(r, _)| *r);
        match best {
            Some((theirs, peer)) if Some(theirs) > own => Some(Some(peer)),
            _ => own.map(|_| None),
        }
    }

    pub(super) fn route_action(&mut self, request: IpcEnvelope, window: &mut Window, cx: &mut Context<Self>) {
        let IpcCommand::Raw { params, .. } = &request.command else { unreachable!() };
        let (action, frame) = (params["action"].as_str().unwrap_or_default(), params["frame"].as_u64().unwrap_or(0));
        let open = |mode| self.pane_with(mode, cx).is_some();
        let (mode, does) = match choose(action, frame, open) {
            Ok(found) => found,
            Err(why) => return answer(request, Err(why)),
        };
        if let Some(Some(peer)) = self.pane_with(mode, cx) {
            return self.group.clone().in_its_window(peer, window, cx, move |p, window, cx| p.answer_action(request, mode, does, window, cx));
        }
        self.answer_action(request, mode, does, window, cx);
    }

    fn answer_action(&mut self, request: IpcEnvelope, mode: EditorMode, does: Does, window: &mut Window, cx: &mut Context<Self>) {
        // It waited for its turn: the document may be gone.
        let busy = self.overlaid() || self.plan_hand.is_some() || self.filling
            || self.sheets.get(&mode).is_none_or(|s| s.tools.busy() || s.tools.turning().is_some());
        if busy {
            return answer(request, Err(Refusal(BUSY, OCCUPIED.into())));
        }
        let pages = matches!(does, Does::Run(Command::Page(_)));
        if self.mode() != mode && !pages {
            self.enter(mode, cx);
        }
        match does {
            Does::Id(id) => self.act(UiAction::ExecuteCommand(id.into()), window, cx),
            Does::Run(Command::Page(to)) if to == self.mode() => {}
            Does::Run(command) => self.run(command, window, cx),
            Does::Inner(n) => {
                let name = format!("In{n}.Cu");
                if self.sheets.get(&mode).is_some_and(|s| s.layers.iter().any(|l| l.name == name)) {
                    self.act(UiAction::SetActiveLayer(name), window, cx);
                }
            }
            Does::Object(name) => self.act(UiAction::ToggleObjectVisibility(name.into()), window, cx),
            Does::SetObject(name, visible) => {
                if self.ui.layers.objects.iter().any(|o| o.name == name && o.visible != visible) {
                    self.act(UiAction::ToggleObjectVisibility(name.into()), window, cx);
                }
            }
            Does::Panel(panel) => self.act(UiAction::TogglePanel(panel), window, cx),
            Does::SaveAll => {
                let saved = self.save_all(cx);
                self.say(saved);
                self.sync();
                cx.notify();
            }
            Does::UnrouteSegment => {
                let done = self.unroute_segment().map(|_| ());
                self.say(done);
                self.sync();
                cx.notify();
            }
            Does::Mils(on) => {
                self.ui.status_bar.use_inches = false;
                if self.ui.status_bar.use_mils != on {
                    self.act(UiAction::ToggleUnits, window, cx);
                } else {
                    self.sync();
                    cx.notify();
                }
            }
            Does::PlanNote => self.act(UiAction::AddPlanNote, window, cx),
            Does::PlanSplit => self.act(UiAction::SplitPlanGroup, window, cx),
            Does::PlanDecide(step) => {
                if let Some(view) = self.ui.plan.view.clone().filter(|v| !v.selected.is_empty()) {
                    use crate::plan::{Change, Decision};
                    let ids = view.selected.clone();
                    let decision = match step {
                        PlanStep::Wider => Decision::Shape(Change::Widen { ids, by: 1.2 }),
                        PlanStep::Narrower => Decision::Shape(Change::Widen { ids, by: 1. / 1.2 }),
                        PlanStep::Earlier => Decision::Shape(Change::Order { ids, later: false }),
                        PlanStep::Later => Decision::Shape(Change::Order { ids, later: true }),
                        PlanStep::Delete => Decision::Shape(Change::Delete(ids)),
                        PlanStep::Lock => Decision::Lock(ids),
                        PlanStep::Merge => {
                            if ids.len() < 2 {
                                return;
                            }
                            Decision::Shape(Change::Merge(ids))
                        }
                    };
                    self.act(UiAction::DecidePlan(decision), window, cx);
                }
            }
            Does::Redraw => cx.notify(),
            Does::Nothing => {}
            Does::Center(selection_only) => {
                if let Ok(sheet) = self.sheet() {
                    let bounds = if selection_only {
                        sheet.scene.selection_bounds()
                    } else {
                        Some(sheet.scene.bounds())
                    };
                    if let Some([min_x, min_y, max_x, max_y]) = bounds.filter(|b| b[0] <= b[2] && b[1] <= b[3]) {
                        let (_, scale) = sheet.view.camera();
                        sheet.view.set_camera([(min_x + max_x) * 0.5, (min_y + max_y) * 0.5], scale);
                    }
                }
                cx.notify();
            }
            Does::Pan(dx, dy) => {
                if let Ok(sheet) = self.sheet() {
                    let step = sheet.view.grid_mm.max(0.001) * 10.;
                    let ([x, y], scale) = sheet.view.camera();
                    sheet.view.set_camera([x + f64::from(dx) * step, y + f64::from(dy) * step], scale);
                }
                cx.notify();
            }
            Does::Go(to) => self.go_to_sheet(to, window, cx),
            Does::Finding(next) => self.step_finding(mode, next, window, cx),
            Does::Shape(kind) => {
                // It takes the board's sizes for lines first.
                self.run(Command::Line, window, cx);
                self.hand(|t| t.set_mode(Mode::Graphic(kind)), cx);
            }
            Does::Measures(kind) => {
                self.run(Command::Dimension, window, cx);
                self.hand(|t| t.set_mode(Mode::Dimension(kind)), cx);
            }
            Does::Way(way) => self.hand(|t| t.way = way.unwrap_or(match t.way {
                Way::Free => Way::Shove,
                Way::Shove => Way::Walk,
                Way::Walk => Way::Free,
            }), cx),
            Does::Zoom(closer) => {
                if let Ok(sheet) = self.sheet() {
                    let (at, scale) = sheet.view.camera();
                    sheet.view.set_camera(at, if closer { scale * 1.3 } else { scale / 1.3 });
                }
                cx.notify();
            }
            Does::Unselect | Does::Dim => {
                let done = self.sheet().and_then(|sheet| {
                    if does == Does::Dim {
                        return sheet.clear_highlight();
                    }
                    sheet.tools.selection.clear();
                    Ok(())
                });
                if does == Does::Dim && done.is_ok() {
                    self.ui.layers.highlighted_net = None;
                }
                self.say(done);
                self.sync();
                cx.notify();
            }
        }
        answer(request, Ok(()));
    }
    /// Changes the tools of the editor that is shown.
    fn hand(&mut self, change: impl FnOnce(&mut Tools), cx: &mut Context<Self>) {
        if let Ok(sheet) = self.sheet() {
            change(&mut sheet.tools);
        }
        self.sync();
        cx.notify();
    }
    /// At the end of the way it stays where it is, as KiCad does.
    fn go_to_sheet(&mut self, to: Where, window: &mut Window, cx: &mut Context<Self>) {
        let action = match to {
            Where::Out => HierarchyAction::LeaveSheet,
            Where::Back => HierarchyAction::GoBack,
            Where::Forward => HierarchyAction::GoForward,
            Where::Into | Where::Next | Where::Previous => {
                let chosen = self.sheets.get_mut(&EditorMode::Schematic).and_then(|s| match s.tools.ordered()[..] {
                    [one] => s.doc.uuid(one).ok(),
                    _ => None,
                });
                let Some(node) = self.hierarchy.tree.as_ref().and_then(|t| beside(t, &self.hierarchy.active_path, to, chosen.as_deref())) else { return };
                HierarchyAction::NavigateTo { instance_path: node.instance_path.clone(), file: node.file.clone() }
            }
        };
        self.handle_hierarchy_action(action, window, cx);
    }
    fn step_finding(&mut self, mode: EditorMode, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kind) = check_kind(mode) else { return };
        self.ui.show_check(kind);
        let panel = &self.ui.erc_drc;
        let shown: Vec<_> = panel.violations.iter().filter(|v| panel.filter.matches(v.severity)).collect();
        let at = shown.iter().position(|v| Some(v.id) == panel.selected_id);
        let to = match at {
            Some(i) if next => i + 1,
            Some(i) => i.wrapping_sub(1),
            None if next => 0,
            None => shown.len().wrapping_sub(1),
        };
        if let Some(v) = shown.get(to) {
            let to = UiAction::FocusViolation { id: v.id, x_mm: v.x_mm, y_mm: v.y_mm };
            self.act(to, window, cx);
        }
    }
}

/// The sheet inside this one that is `chosen`, or the page after or before it.
fn beside<'a>(tree: &'a schematic_hierarchy::HierarchyTree, now: &str, to: Where, chosen: Option<&str>) -> Option<&'a schematic_hierarchy::SheetNode> {
    if to == Where::Into {
        return tree.children_of(now).into_iter().find(|n| !n.looped && Some(n.sheet_uuid.as_str()) == chosen);
    }
    let pages: Vec<_> = tree.in_page_order().into_iter().filter(|n| !n.looped).collect();
    let at = pages.iter().position(|n| n.instance_path == now)?;
    pages.get(if to == Where::Next { at + 1 } else { at.wrapping_sub(1) }).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    const BOTH: fn(EditorMode) -> bool = |_| true;
    fn refused(action: &str, frame: u64, open: fn(EditorMode) -> bool) -> (u8, String) {
        let Refusal(status, why) = choose(action, frame, open).unwrap_err();
        (status, why)
    }

    #[test]
    fn a_request_goes_to_the_editor_kicad_would_give_it_to() {
        let undo = "common.Interactive.undo";
        let to = |action, frame, open| choose(action, frame, open).unwrap().0;
        assert_eq!(to(undo, 0, BOTH), EditorMode::Pcb);
        assert_eq!(to(undo, 0, |m| m == EditorMode::Schematic), EditorMode::Schematic);
        assert_eq!(to(undo, 2, BOTH), EditorMode::Schematic);
        assert_eq!(to(undo, 3, BOTH), EditorMode::Pcb);
        assert_eq!(to("eeschema.InspectionTool.runERC", 0, BOTH), EditorMode::Schematic);
        assert_eq!(to("pcbnew.DRCTool.runDRC", 0, BOTH), EditorMode::Pcb);
    }

    #[test]
    fn refusals_are_kicads() {
        let (undo, none): (_, fn(EditorMode) -> bool) = ("common.Interactive.undo", |_| false);
        assert_eq!(refused(undo, 3, none), (3, "RunAction: FT_PCB_EDITOR is not open".into()));
        assert_eq!(refused(undo, 2, none), (3, "RunAction: FT_SCHEMATIC_EDITOR is not open".into()));
        let only = "does not accept actions (only FT_PCB_EDITOR and FT_SCHEMATIC_EDITOR do)";
        assert_eq!(refused(undo, 5, BOTH), (3, format!("RunAction: FT_SYMBOL_EDITOR {only}")));
        assert_eq!(refused(undo, 42, BOTH), (3, format!("RunAction: frame 42 {only}")));
        assert_eq!(refused(undo, u64::MAX, BOTH), (3, format!("RunAction: frame -1 {only}")));
        assert_eq!(refused("pcbnew.No.such", 3, BOTH), (3, "RunAction: FT_PCB_EDITOR has no action pcbnew.No.such".into()));
        // Interactive.deleteTool arms a click-to-delete picker in KiCad; it must not alias immediate Interactive.delete.
        assert_eq!(choose("common.Interactive.delete", 3, BOTH), Ok((EditorMode::Pcb, Does::Run(Command::Delete))));
        assert_eq!(choose("common.Interactive.deleteTool", 3, BOTH), Ok((EditorMode::Pcb, Does::Id("tool.delete_tool"))));
        assert_eq!(choose("common.Control.editGrids", 3, BOTH), Ok((EditorMode::Pcb, Does::Id("view.edit_grids"))));
        assert_eq!(refused("common.Control.undoZoom", 3, BOTH).0, 3);
        assert_eq!(refused("common.Control.undoZoom", 0, BOTH).0, 5);
        // A copy of the board and of a sheet go by names of their own.
        assert_eq!(choose("eeschema.EditorControl.saveCurrSheetCopyAs", 2, BOTH), Ok((EditorMode::Schematic, Does::Run(Command::SaveCopy))));
        assert_eq!(refused("common.Control.saveCopy", 2, BOTH).0, 3);
        assert_eq!(refused("pcbnew.InteractiveEdit.cycleArcEditMode", 3, BOTH).0, 3);
        let erc = "eeschema.InspectionTool.runERC";
        assert_eq!(refused(erc, 3, BOTH), (3, format!("RunAction: FT_PCB_EDITOR has no action {erc}")));
        for (action, open) in [(undo, none), ("pcbnew.No.such", BOTH), ("", BOTH), (erc, |m| m == EditorMode::Pcb)] {
            assert_eq!(refused(action, 0, open), (5, String::new()), "{action}");
        }
        for action in PERSONS {
            for frame in [0, 3] {
                let (status, why) = refused(&format!("pcbnew.Plan.{action}"), frame, BOTH);
                assert_eq!(status, 3);
                assert_eq!(why, "approval is the person's: ask them to approve it in KiCad or in Backplane");
            }
        }
    }

    #[test]
    fn every_action_leads_somewhere_once() {
        for list in [COMMON, BOARD_COMMON, SCHEMATIC, BOARD, COUNTS] {
            let mut seen = HashSet::new();
            for (name, does) in list {
                assert!(seen.insert(name), "{name} twice");
                if let Does::Id(id) = does {
                    assert!(palette(id).is_some() || matches!(*id, "sch.hierarchy" | "sch.place_power"), "{id}");
                }
                if let Does::Object(object) = does {
                    for board in [true, false].into_iter().filter(|b| list == COMMON || *b != (list == SCHEMATIC)) {
                        assert!(ui::layers_panel::objects(board, 0).iter().any(|o| o.name == *object), "{object}");
                    }
                }
            }
        }
        assert!(BOARD.iter().all(|(n, _)| !PERSONS.iter().any(|p| n.strip_prefix("Plan.") == Some(p))));
    }

    #[test]
    fn inner_layers_and_the_grid_origin_are_the_boards() {
        let find = |action: &str| choose(action, 0, BOTH).map(|f| f.1).map_err(|r| r.0);
        assert_eq!(find("pcbnew.Control.layerInner1"), Ok(Does::Inner(1)));
        assert_eq!(find("pcbnew.Control.layerInner30"), Ok(Does::Inner(30)));
        for none in ["0", "01", "31", "", "x", "+1"] {
            assert_eq!(find(&format!("pcbnew.Control.layerInner{none}")), Err(5), "{none}");
        }
        assert_eq!(find("common.Control.gridSetOrigin"), Ok(Does::Id("board.grid_origin")));
        assert_eq!(refused("common.Control.gridSetOrigin", 2, BOTH).0, 3);
        assert_eq!(find("eeschema.AlignToGrid"), Ok(Does::Id("align.grid")));
        let up = "eeschema.Interactive.incrementSecondary";
        assert_eq!(find(up), Ok(Does::Id("edit.increment_secondary")));
        assert_eq!(choose(up, 3, BOTH), Ok((EditorMode::Pcb, Does::Id("edit.increment_secondary"))));
        assert_eq!(choose(up, 2, BOTH), Ok((EditorMode::Schematic, Does::Id("edit.increment_secondary"))));
        // Not Backspace itself, which unroutes when nothing is being drawn.
        assert_eq!(find("pcbnew.InteractiveRouter.UndoLastSegment"), Ok(Does::Nothing));
        assert_eq!(find("pcbnew.AlignAndDistribute.distributeVerticallyGaps"), Ok(Does::Id("distribute.gaps_v")));
        assert_eq!(find("common.Control.saveAll"), Ok(Does::SaveAll));
        assert_eq!(find("common.Control.editGridOrigin"), Ok(Does::Id("board.grid_origin")));
        assert_eq!(find("common.Control.editGrids"), Ok(Does::Id("view.edit_grids")));
        assert_eq!(find("common.Control.toggleBoundingBoxes"), Ok(Does::Run(Command::ToggleBoundingBoxes)));
        assert_eq!(find("common.Control.cursorUp"), Ok(Does::Run(Command::CursorStep { dx: 0, dy: -1, fast: false })));
        assert_eq!(find("common.Control.cursorDownFast"), Ok(Does::Run(Command::CursorStep { dx: 0, dy: 1, fast: true })));
        assert_eq!(find("common.Control.cursorClick"), Ok(Does::Run(Command::CursorClick)));
        assert_eq!(find("common.Control.cursorDblClick"), Ok(Does::Run(Command::CursorDblClick)));
        assert_eq!(find("common.Control.cursorLeft"), Ok(Does::Run(Command::CursorStep { dx: -1, dy: 0, fast: false })));
        assert_eq!(find("common.Control.cursorRightFast"), Ok(Does::Run(Command::CursorStep { dx: 1, dy: 0, fast: true })));
        assert_eq!(find("common.Interactive.findPrevious"), Ok(Does::Run(Command::FindPrevious)));
        assert_eq!(find("common.Interactive.group"), Ok(Does::Run(Command::GroupItems)));
        assert_eq!(find("common.Interactive.ungroup"), Ok(Does::Run(Command::UngroupItems)));
        assert_eq!(find("common.Interactive.addToGroup"), Ok(Does::Run(Command::AddToGroup)));
        assert_eq!(find("common.Interactive.removeFromGroup"), Ok(Does::Run(Command::RemoveFromGroup)));
        assert_eq!(find("common.Interactive.groupEnter"), Ok(Does::Run(Command::EnterGroup)));
        assert_eq!(find("common.Interactive.groupLeave"), Ok(Does::Run(Command::LeaveGroup)));
        assert_eq!(find("common.Interactive.selectSetRect"), Ok(Does::Id("select.rect")));
        assert_eq!(find("common.Interactive.selectSetLasso"), Ok(Does::Id("select.lasso")));
        assert_eq!(find("common.Interactive.deleteTool"), Ok(Does::Id("tool.delete_tool")));
        assert_eq!(find("pcbnew.Control.netColorMode"), Ok(Does::Run(Command::NetColorModeCycle)));
        assert_eq!(find("pcbnew.Control.zoneDisplayToggle"), Ok(Does::Run(Command::ZoneDisplayToggle)));
        assert_eq!(find("pcbnew.Control.zoneDisplayEnable"), Ok(Does::Run(Command::ZoneDisplayFilled)));
        assert_eq!(find("pcbnew.Control.zoneDisplayDisable"), Ok(Does::Run(Command::ZoneDisplayOutlines)));
        assert_eq!(find("pcbnew.Control.zoneDisplayOutlines"), Ok(Does::Run(Command::ZoneDisplayFractured)));
        assert_eq!(find("pcbnew.Control.zoneDisplayTesselation"), Ok(Does::Run(Command::ZoneDisplayTriangulated)));
        assert_eq!(find("pcbnew.GraphicEdit.extend"), Ok(Does::Id("shape.extend_to")));
        assert_eq!(find("pcbnew.GraphicEdit.trim"), Ok(Does::Id("shape.trim")));
        assert_eq!(find("pcbnew.InteractiveSelection.unrouteSegment"), Ok(Does::UnrouteSegment));
        assert_eq!(find("pcbnew.Plan.edit"), Ok(Does::Run(Command::PlanView)));
        assert_eq!(find("common.Control.highContrastMode"), Ok(Does::Run(Command::HighContrastMode)));
        assert_eq!(find("common.Control.highContrastModeCycle"), Ok(Does::Run(Command::HighContrastModeCycle)));
        assert_eq!(find("pcbnew.Control.flipBoard"), Ok(Does::Run(Command::FlipBoard)));
        assert_eq!(find("common.Control.toggleCursor"), Ok(Does::Run(Command::ToggleCursor)));
        assert_eq!(find("common.Control.cursorSmallCrosshairs"), Ok(Does::Run(Command::CursorSmall)));
        assert_eq!(find("common.Control.cursorFullCrosshairs"), Ok(Does::Run(Command::CursorFull)));
        assert_eq!(find("common.Control.cursor45Crosshairs"), Ok(Does::Run(Command::Cursor45)));
        assert_eq!(find("pcbnew.InteractiveSelection.SelectSameSheet"), Ok(Does::Id("select.same_sheet")));
        assert_eq!(find("pcbnew.InteractiveSelection.SelectOnSheet"), Ok(Does::Id("select.on_sheet")));
        assert_eq!(find("pcbnew.InteractiveSelection.SelectNetChain"), Ok(Does::Id("select.net_chain")));
        assert_eq!(find("pcbnew.InteractiveSelection.FilterSelection"), Ok(Does::Id("select.filter")));
        assert_eq!(find("eeschema.InteractiveEdit.editReference"), Ok(Does::Run(Command::EditReference)));
        assert_eq!(find("eeschema.EditorControl.showERCErrors"), Ok(Does::Run(Command::ShowErcErrors)));
        assert_eq!(find("eeschema.EditorControl.showERCWarnings"), Ok(Does::Run(Command::ShowErcWarnings)));
        assert_eq!(find("eeschema.EditorControl.showERCExclusions"), Ok(Does::Run(Command::ShowErcExclusions)));
        assert_eq!(find("eeschema.InteractiveEdit.editValue"), Ok(Does::Run(Command::EditValue)));
        assert_eq!(find("eeschema.InteractiveEdit.editFootprint"), Ok(Does::Run(Command::EditFootprint)));
        assert_eq!(find("eeschema.InteractiveEdit.toggleDeMorgan"), Ok(Does::Id("edit.cycle_body_style")));
        assert_eq!(find("pcbnew.InteractiveEdit.toggleExcludeFromBOM"), Ok(Does::Id("edit.toggle_exclude_bom")));
        assert_eq!(find("pcbnew.InteractiveEdit.toggleExcludeFromPosFiles"), Ok(Does::Id("edit.toggle_exclude_pos")));
        assert_eq!(find("pcbnew.InteractiveEdit.toggleExcludeFromSim"), Ok(Does::Id("edit.toggle_exclude_sim")));
        assert_eq!(find("pcbnew.InteractiveEdit.swapPadNets"), Ok(Does::Id("edit.swap_pad_nets")));
        assert_eq!(find("pcbnew.InteractiveEdit.swapGateNets"), Ok(Does::Id("edit.swap_gate_nets")));
        assert_eq!(find("pcbnew.PointEditor.chamferCorner"), Ok(Does::Id("edit.chamfer_corner")));
        assert_eq!(find("eeschema.EditorControl.setDNP"), Ok(Does::Id("edit.sch_toggle_dnp")));
        assert_eq!(find("eeschema.EditorControl.setExcludeFromBOM"), Ok(Does::Id("edit.sch_toggle_exclude_bom")));
        assert_eq!(find("eeschema.EditorControl.setExcludeFromBoard"), Ok(Does::Id("edit.sch_toggle_exclude_board")));
        assert_eq!(find("eeschema.EditorControl.setExcludeFromSimulation"), Ok(Does::Id("edit.sch_toggle_exclude_sim")));
        assert_eq!(find("eeschema.EditorControl.setExcludeFromPosFiles"), Ok(Does::Id("edit.sch_toggle_exclude_pos")));
        assert_eq!(find("pcbnew.PadTool.CopyPadSettings"), Ok(Does::Id("edit.copy_pad_settings")));
        assert_eq!(find("pcbnew.PadTool.ApplyPadSettings"), Ok(Does::Id("edit.apply_pad_settings")));
        assert_eq!(find("pcbnew.PadTool.PushPadSettings"), Ok(Does::Id("edit.push_pad_settings")));
        assert_eq!(find("common.Control.imperialUnits"), Ok(Does::Run(Command::ImperialUnits)));
        assert_eq!(find("common.Control.gridFast1"), Ok(Does::Run(Command::GridFast1)));
        assert_eq!(find("common.Control.gridFast2"), Ok(Does::Run(Command::GridFast2)));
        assert_eq!(find("common.Control.gridFastCycle"), Ok(Does::Run(Command::GridFastCycle)));
        assert_eq!(find("common.Control.toggleGridOverrides"), Ok(Does::Run(Command::ToggleGridOverrides)));
        assert_eq!(find("common.Control.magneticSnapActiveLayer"), Ok(Does::Run(Command::MagneticSnapActiveLayer)));
        assert_eq!(find("common.Control.magneticSnapAllLayers"), Ok(Does::Run(Command::MagneticSnapAllLayers)));
        assert_eq!(find("common.Control.magneticSnapToggle"), Ok(Does::Run(Command::MagneticSnapToggle)));
        assert_eq!(find("common.Control.togglePolarCoords"), Ok(Does::Run(Command::TogglePolarCoords)));
        assert_eq!(find("common.Control.zoomCenter"), Ok(Does::Run(Command::ZoomCenter)));
        assert_eq!(find("common.Control.zoomTool"), Ok(Does::Run(Command::ZoomTool)));
        // undoZoom / redoZoom are Simulator-only in KiCad 17.4 (simulator_control.cpp:783-784).
        assert_eq!(find("common.Control.undoZoom"), Err(5));
        assert_eq!(find("common.Control.redoZoom"), Err(5));
        assert_eq!(find("pcbnew.Control.trackDisplayMode"), Ok(Does::Run(Command::TrackDisplayMode)));
        assert_eq!(find("pcbnew.Control.viaDisplayMode"), Ok(Does::Run(Command::ViaDisplayMode)));
        assert_eq!(find("pcbnew.Control.padDisplayMode"), Ok(Does::Run(Command::PadDisplayMode)));
        assert_eq!(find("pcbnew.Control.graphicOutlines"), Ok(Does::Run(Command::GraphicOutlines)));
        assert_eq!(find("pcbnew.Control.textOutlines"), Ok(Does::Run(Command::TextOutlines)));
        assert_eq!(find("pcbnew.Control.layerAlphaInc"), Ok(Does::Run(Command::LayerAlphaInc)));
        assert_eq!(find("pcbnew.Control.layerAlphaDec"), Ok(Does::Run(Command::LayerAlphaDec)));
        assert_eq!(find("pcbnew.Control.ratsnestLineMode"), Ok(Does::Run(Command::RatsnestLineMode)));
        assert_eq!(find("pcbnew.Control.ratsnestModeCycle"), Ok(Does::Run(Command::RatsnestModeCycle)));
        assert_eq!(find("pcbnew.Control.localRatsnestTool"), Ok(Does::Run(Command::LocalRatsnestTool)));
        assert_eq!(find("common.Groups.groupProperties"), Ok(Does::Id("group.properties")));
        assert_eq!(find("eeschema.InteractiveEdit.createBusAlias"), Ok(Does::Id("edit.create_bus_alias")));
        assert_eq!(find("eeschema.EditorControl.incrementAnnotations"), Ok(Does::Id("tools.increment_annotations")));
        assert_eq!(find("eeschema.EditorControl.addVariant"), Ok(Does::Id("sch.variant_add")));
        assert_eq!(find("eeschema.EditorControl.removeVariant"), Ok(Does::Id("sch.variant_remove")));
        assert_eq!(find("eeschema.EditorControl.editVariantDescription"), Ok(Does::Id("sch.variant_description")));
        assert_eq!(find("eeschema.EditorControl.renameVariant"), Ok(Does::Id("sch.variant_rename")));
        assert_eq!(find("eeschema.EditorControl.copyVariant"), Ok(Does::Id("sch.variant_copy")));
        assert_eq!(find("common.TableEditor.addRowAbove"), Ok(Does::Id("table.add_row_above")));
        assert_eq!(find("common.TableEditor.addRowBelow"), Ok(Does::Id("table.add_row_below")));
        assert_eq!(find("common.TableEditor.addColBefore"), Ok(Does::Id("table.add_col_before")));
        assert_eq!(find("common.TableEditor.addColAfter"), Ok(Does::Id("table.add_col_after")));
        assert_eq!(find("common.TableEditor.deleteRows"), Ok(Does::Id("table.delete_rows")));
        assert_eq!(find("common.TableEditor.deleteColumns"), Ok(Does::Id("table.delete_columns")));
        assert_eq!(find("common.TableEditor.unmergeCell"), Ok(Does::Id("table.unmerge_cell")));
        assert_eq!(find("common.TableEditor.exportTableCSV"), Ok(Does::Id("table.export_csv")));
        assert_eq!(find("pcbnew.EditorControl.toggleNetHighlight"), Ok(Does::Run(Command::ToggleNetHighlight)));
        assert_eq!(find("pcbnew.EditorControl.toggleLastNetHighlight"), Ok(Does::Run(Command::ToggleLastNetHighlight)));
    }

    #[test]
    fn sheets_follow_by_page_and_the_chosen_one_is_entered() {
        let dir = tempfile::tempdir().unwrap();
        let sheet = |id: &str, file: &str, page: &str| format!(r#"(sheet (at 0 0) (size 9 9) (uuid "{id}") (property "Sheetname" "{file}") (property "Sheetfile" "{file}.kicad_sch") (instances (project "a" (path "/r" (page "{page}")))))"#);
        std::fs::write(dir.path().join("a.kicad_sch"), format!(r#"(kicad_sch (version 20250114) (uuid "r") {} {} (sheet_instances (path "/" (page "1"))))"#, sheet("s1", "late", "3"), sheet("s2", "early", "2"))).unwrap();
        for file in ["late", "early"] {
            std::fs::write(dir.path().join(file).with_extension("kicad_sch"), format!(r#"(kicad_sch (version 20250114) (uuid "{file}"))"#)).unwrap();
        }
        let tree = schematic_hierarchy::HierarchyTree::from_root(&dir.path().join("a.kicad_sch")).unwrap();
        let go = |now: &str, to, chosen| beside(&tree, now, to, chosen).map(|n| n.instance_path.as_str());
        let (root, late) = ("/", go("/", Where::Into, Some("s1")).unwrap());
        let early = go(root, Where::Into, Some("s2")).unwrap();
        assert_eq!((go(root, Where::Into, None), go(root, Where::Into, Some("x"))), (None, None));
        assert_eq!([root, early, late].map(|now| go(now, Where::Next, None)), [Some(early), Some(late), None]);
        assert_eq!([root, early, late].map(|now| go(now, Where::Previous, None)), [None, Some(root), Some(early)]);
    }

    /// Against the names in KiCad's own sources: `KICAD_SOURCE=… cargo test -- --ignored`.
    #[test]
    #[ignore = "needs KiCad's sources"]
    fn every_action_is_one_of_kicads() {
        let root = PathBuf::from(std::env::var("KICAD_SOURCE").unwrap());
        let text: String = ["common/tool/actions.cpp", "pcbnew/tools/pcb_actions.cpp", "eeschema/tools/sch_actions.cpp"]
            .map(|f| std::fs::read_to_string(root.join(f)).unwrap()).concat();
        for (family, list) in [("common", COMMON), ("common", BOARD_COMMON), ("eeschema", SCHEMATIC), ("pcbnew", BOARD)] {
            for (name, _) in list.iter().filter(|(n, _)| *n != "InteractiveSelection.ClearSelection") {
                assert!(text.contains(&format!("\"{family}.{name}\"")), "{family}.{name}");
            }
        }
    }
}
