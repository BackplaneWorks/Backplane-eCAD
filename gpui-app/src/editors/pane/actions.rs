//! KiCad's `RunAction` from the editor's socket: its action names, run as the commands here.
//!
//! Which editor a request means, what is refused and in which words is KiCad's (`api_server.cpp`,
//! `api_handler_board.cpp`, `api_handler_sch.cpp`). An action without a counterpart here is one
//! that this editor does not have.
use super::*;
use crate::editors::{arc_draw::ArcDraw, arc_edit::ArcEdit, line_modes::Lines};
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
    PlanReplan,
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
        ("Control.checkInTeamLibrary", Does::Id("team.checkin")),
        ("Control.updateTeamLibrary", Does::Id("team.update")),
        ("Control.teamPartCheckIn", Does::Id("team.partcheckin")),
        ("Control.teamPartRevise", Does::Id("team.revise")),
        ("Control.teamPartCancelRevision", Does::Id("team.cancel")),
        ("Control.teamPartReleaseClaim", Does::Id("team.unlock")),
        ("Control.teamPartRelease", Does::Id("team.release")),
        ("Control.teamPartTransition", Does::Id("team.transition")),
        ("Control.teamPartHistory", Does::Id("team.history")),
        ("API.pluginsReload", Does::Id("api.reload")),
        ("API.pluginsShowFolder", Does::Id("api.folder")),
        ("Embed.embededFile", Id("file.embed_add")),
        ("Embed.extractFile", Id("file.embed_extract")),
        ("Embed.removeFile", Id("file.embed_remove")),
        ("InteractiveSelection.SelectColumns", Id("table.select_columns")),
        ("InteractiveSelection.Rows", Id("table.select_rows")),
        ("InteractiveSelection.SelectTable", Id("table.select_table")),
        ("Control.selectColumns", Id("table.choose_columns")),
        ("Control.expandAll", Id("tree.expand_all")),
        ("Control.collapseAll", Id("tree.collapse_all")),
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
        ("Interactive.cycleArcEditMode", Run(ArcMode(None))),
        ("InteractiveDrawing.cycleArcDrawMode", Run(DrawArcs(None))),
        ("InteractiveDrawing.arcPosture", Run(TurnArc)),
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
        ("Interactive.search", Run(Search)),
        ("Checker.nextMarker", Finding(true)),
        ("Checker.prevMarker", Finding(false)),
        ("Checker.excludeMarker", Id("inspect.exclude_marker")),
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
        ("SuiteControl.showSymbolLibTable", Id("tools.manage_symbol_libraries")),
        ("SuiteControl.showFootprintLibTable", Id("tools.manage_footprint_libraries")),
        ("SuiteControl.showDesignBLockLibTable", Id("tools.manage_design_block_libraries")),
        ("SuiteControl.configurePaths", Id("tools.configure_paths")),
        ("SuiteControl.listHotKeys", Id("help.list_hotkeys")),
        ("SuiteControl.about", Id("help.about")),
        ("SuiteControl.gettingStarted", Id("help.getting_started")),
        ("SuiteControl.help", Id("help.manual")),
        ("SuiteControl.getInvolved", Id("help.get_involved")),
        ("Control.showGitCommitPane", Id("view.version_control")),
        ("SuiteControl.donate", Id("help.donate")),
        ("SuiteControl.reportBug", Id("help.report_bug")),
        ("Control.editGrids", Id("view.edit_grids")),
        ("Control.toggleBoundingBoxes", Run(ToggleBoundingBoxes)),
        ("Groups.groupProperties", Id("group.properties")),
        ("Groups.selectNewGroupMember", Id("group.pick_member")),
        ("TableEditor.addRowAbove", Id("table.add_row_above")),
        ("TableEditor.addRowBelow", Id("table.add_row_below")),
        ("TableEditor.addColBefore", Id("table.add_col_before")),
        ("TableEditor.addColAfter", Id("table.add_col_after")),
        ("TableEditor.deleteRows", Id("table.delete_rows")),
        ("TableEditor.deleteColumns", Id("table.delete_columns")),
        ("TableEditor.mergeCells", Id("table.merge_cells")),
        ("TableEditor.unmergeCell", Id("table.unmerge_cell")),
        ("TableEditor.exportTableCSV", Id("table.export_csv")),
        ("Control.leftJustify", Id("edit.justify_left")),
        ("Control.centerJustify", Id("edit.justify_center")),
        ("Control.rightJustify", Id("edit.justify_right")),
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
        ("Control.new", Run(Page(EditorMode::Project))),
        ("Control.quit", Id("view.close_tab")),
        ("Control.updateFind", Redraw),
        ("Control.updatePreferences", Redraw),
        ("Control.updateUnits", Redraw),
        ("Control.refreshPreview", Redraw),
        ("Interactive.updateMenu", Redraw),
        ("Interactive.replaceAll", Id("edit.replace")),
        ("Interactive.replaceAndFindNext", Id("edit.replace")),
        ("Control.activatePointEditor", Nothing),
        ("Control.showContextMenu", Nothing),
        ("Control.gridPreset", Nothing),
        ("Control.zoomPreset", Nothing),
        ("InteractivePicker.pickerTool", Nothing),
        ("InteractivePicker.pickerSubTool", Nothing),
        ("InteractiveSelection", Nothing),
        ("InteractiveSelection.cursor", Nothing),
        ("InteractiveSelection.reselectItem", Nothing),
        ("InteractiveSelection.selectItem", Nothing),
        ("InteractiveSelection.selectItems", Nothing),
        ("InteractiveSelection.unselectItem", Nothing),
        ("InteractiveSelection.unselectItems", Nothing),
        ("InteractiveSelection.selectionMenu", Nothing),
    ]
};

/// Common ones that only the board has here.
const BOARD_COMMON: &[(&str, Does)] = &[
    ("Control.highContrastMode", Does::Run(Command::HighContrastMode)),
    ("Control.highContrastModeCycle", Does::Run(Command::HighContrastModeCycle)),
    ("Control.magneticSnapActiveLayer", Does::Run(Command::MagneticSnapActiveLayer)),
    ("Control.magneticSnapAllLayers", Does::Run(Command::MagneticSnapAllLayers)),
    ("Control.magneticSnapToggle", Does::Run(Command::MagneticSnapToggle)),
    ("Control.smartGuidesToggle", Does::Run(Command::ToggleSmartGuides)),
    ("Control.saveCopy", Does::Run(Command::SaveCopy)),
    ("Control.gridSetOrigin", Does::Id("board.grid_origin")),
    ("Control.editGridOrigin", Does::Id("board.grid_origin")),
    ("Control.gridResetOrigin", Does::Id("board.grid_origin_reset")),
];

/// Common ones that only the schematic has here.
const SCHEMATIC_COMMON: &[(&str, Does)] = &[
    ("Control.showDatasheet", Does::Run(Command::ShowDatasheet)),
    ("Control.zoomInHorizontally", Does::Id("sim.zoom_in_x")),
    ("Control.zoomOutHorizontally", Does::Id("sim.zoom_out_x")),
    ("Control.zoomInVertically", Does::Id("sim.zoom_in_y")),
    ("Control.zoomOutVertically", Does::Id("sim.zoom_out_y")),
    ("Control.undoZoom", Does::Id("sim.undo_zoom")),
    ("Control.redoZoom", Does::Id("sim.redo_zoom")),
];

const SCHEMATIC: &[(&str, Does)] = {
    use Command::*;
    use Does::*;
    &[
        ("EditorControl.saveCurrSheetCopyAs", Run(SaveCopy)),
        ("EditorControl.schematicSetup", Id("file.schematic_setup")),
        ("InteractiveDrawingLineWireBus.switchPosture", Run(Posture)),
        ("EditorControl.lineModeFree", Run(LineMode(Some(Lines::Free)))),
        ("EditorControl.lineModeOrthonal", Run(LineMode(Some(Lines::Right)))),
        ("EditorControl.lineMode45", Run(LineMode(Some(Lines::Eighth)))),
        ("EditorControl.lineModeNext", Run(LineMode(None))),
        ("EditorControl.togglePinAltIcons", Object("Alternate pin icons")),
        ("EditorControl.showERCErrors", Run(ShowErcErrors)),
        ("EditorControl.showERCWarnings", Run(ShowErcWarnings)),
        ("EditorControl.showERCExclusions", Run(ShowErcExclusions)),
        ("EditorControl.annotateAutomatically", Run(AnnotateAuto)),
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
        ("EditorControl.exportSymbolsToLibrary", Id("file.export_symbols")),
        ("EditorControl.drawSheetOnClipboard", Id("file.export_drawing_to_clipboard")),
        ("EditorControl.importGraphics", Run(ImportGraphics)),
        ("EditorControl.nextUnit", Run(NextUnit)),
        ("EditorControl.highlightNet", Run(Highlight)),
        ("EditorControl.rescueSymbols", Id("sch.rescue_symbols")),
        ("EditorControl.remapSymbols", Id("sch.remap_symbols")),
        ("NavigateTool.changeSheet", Id("sch.change_sheet")),
        ("RemoteSymbols.showPanel", Does::Id("sch.remote_symbols")),
        ("MdwPartTool.assignPart", Does::Id("team.assign")),
        ("EditorControl.createNetChain", Id("sch.net_chain_create")),
        ("EditorControl.createNetChainBetweenPins", Id("sch.net_chain_between")),
        ("EditorControl.nameNetChain", Id("sch.net_chain_rename")),
        ("EditorControl.removeFromNetChain", Id("sch.net_chain_remove")),
        ("EditorControl.replaceTerminalPin", Id("sch.net_chain_replace")),
        ("EditorControl.highlightNetChain", Id("view.highlight_net_chain")),
        ("EditorControl.updateNetHighlighting", Id("view.update_net_highlighting")),
        ("EditorControl.markSimExclusions", Id("view.mark_sim_exclusions")),
        ("EditorControl.showOperatingPointVoltages", Id("view.show_op_voltages")),
        ("EditorControl.showOperatingPointCurrents", Id("view.show_op_currents")),
        ("Simulator.toggleLegend", Id("sim.toggle_legend")),
        ("Simulator.toggleTrackCursor", Id("sim.toggle_track_cursor")),
        ("Simulator.toggleSmithChart", Id("sim.toggle_smith_chart")),
        ("Simulator.toggleDottedSecondary", Id("sim.toggle_dotted_secondary")),
        ("Simulator.toggleDarkModePlots", Id("sim.toggle_dark_mode_plots")),
        ("Simulator.exportCSV", Id("sim.export_csv")),
        ("Simulator.exportPNG", Id("sim.export_png")),
        ("Simulator.exportToClipboard", Id("sim.export_to_clipboard")),
        ("Simulator.exportPlotToSchematic", Id("sim.export_plot_to_schematic")),
        ("Simulator.toggleSimConsole", Id("sim.toggle_console")),
        ("Simulator.toggleSimSidePanel", Id("sim.toggle_side_panel")),
        ("Simulation.runSimulation", Id("sim.run")),
        ("Simulation.stopSimulation", Id("sim.stop")),
        ("Simulation.probe", Id("sim.probe")),
        ("Simulation.tune", Id("sim.tune")),
        ("Simulation.simAnalysisProperties", Id("sim.edit_analysis")),
        ("Simulation.editUserDefinedSignals", Id("sim.user_defined_signals")),
        ("Simulation.showNetlist", Id("sim.show_netlist")),
        ("Simulation.openWorkbook", Id("sim.open_workbook")),
        ("Simulation.saveWorkbook", Id("sim.save_workbook")),
        ("Simulation.saveWorkbookAs", Id("sim.save_workbook_as")),
        ("EditorControl.incrementAnnotations", Id("tools.increment_annotations")),
        ("EditorControl.editSymbolLibraryLinks", Id("tools.edit_symbol_library_links")),
        ("EditorControl.editWithSymbolEditor", Run(EditInEditor)),
        ("EditorControl.editLibSymbolWithSymbolEditor", Run(EditInLibrary)),
        ("EditorControl.addVariant", Id("sch.variant_add")),
        ("EditorControl.removeVariant", Id("sch.variant_remove")),
        ("EditorControl.editVariantDescription", Id("sch.variant_description")),
        ("EditorControl.renameVariant", Id("sch.variant_rename")),
        ("EditorControl.copyVariant", Id("sch.variant_copy")),
        ("EditorControl.clearHighlight", Id("view.clear_highlight")),
        ("EditorControl.showPcbNew", Run(Page(EditorMode::Pcb))),
        ("EditorTool.showHierarchy", Id("sch.hierarchy")),
        ("SchDesignBlockControl.showDesignBlockPanel", Id("view.design_blocks")),
        ("SchDesignBlockControl.editDesignBlockProperties", Id("design_blocks.properties")),
        ("SchDesignBlockControl.deleteDesignBlock", Id("design_blocks.delete")),
        ("SchDesignBlockControl.saveSheetAsDesignBlock", Id("design_blocks.save_sheet")),
        ("SchDesignBlockControl.updateDesignBlockFromSheet", Id("design_blocks.update_from_sheet")),
        ("SchDesignBlockControl.saveSelectionAsDesignBlock", Id("design_blocks.save_selection")),
        ("SchDesignBlockControl.updateDesignBlockFromSelection", Id("design_blocks.update_from_selection")),
        ("InspectionTool.runERC", Id("inspect.erc")),
        ("InteractiveDrawing.drawSheet", Run(Sheet)),
        ("InteractiveDrawing.drawSheetFromFile", Id("sheet.draw_from_file")),
        ("InteractiveDrawing.importSheet", Id("file.import_sheet")),
        ("InteractiveDrawing.placeDesignBlock", Id("design_blocks.place")),
        ("InteractiveDrawing.drawSheetFromDesignBlock", Id("design_blocks.place_as_sheet")),
        ("InteractiveDrawing.placeLinkedDesignBlock", Id("design_blocks.place_linked")),
        ("InteractiveDrawing.saveToLinkedDesignBlock", Id("design_blocks.save_to_linked")),
        ("InteractiveDrawing.drawTable", Run(Table)),
        ("InteractiveDrawing.drawTextBox", Run(TextBox)),
        ("InteractiveDrawing.drawRuleArea", Run(RuleArea)),
        ("InteractiveDrawing.placeBusWireEntry", Run(BusEntry)),
        ("InteractiveDrawing.placeClassLabel", Run(ClassFlag)),
        ("InteractiveDrawing.placeGlobalLabel", Run(GlobalLabel)),
        ("InteractiveDrawing.placeHierarchicalLabel", Run(HierLabel)),
        ("InteractiveDrawing.placeLabel", Run(Label)),
        ("InteractiveDrawing.placeImage", Run(Picture)),
        ("InteractiveDrawing.convertImageToOutlines", Id("edit.convert_image_to_outlines")),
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
        ("InteractiveEdit.clearVariantSymbol", Id("edit.clear_variant_symbol")),
        ("InteractiveEdit.setVariantSymbol", Id("edit.set_variant_symbol")),
        ("InspectionTool.showBusSyntaxHelp", Id("help.bus_syntax")),
        ("InspectionTool.diffSymbol", Id("inspect.diff_symbol")),
        ("InspectionTool.checkSymbol", Id("inspect.check_symbol")),
        ("InspectionTool.CompareSchematicWithHistory", Id("inspect.compare_with_history")),
        ("InspectionTool.CompareSchematicWithFile", Id("inspect.compare_schematic_with_file")),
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
        ("InteractiveDrawing.drawArcCenter", Run(DrawArcs(Some(ArcDraw::Center)))),
        ("InteractiveDrawing.drawArcStartEndMid", Run(DrawArcs(Some(ArcDraw::EndsMiddle)))),
        ("InteractiveDrawing.drawArcStartEndCenter", Run(DrawArcs(Some(ArcDraw::EndsCenter)))),
        ("InteractiveDrawing.drawArcTangent", Run(DrawArcs(Some(ArcDraw::Tangent)))),
        ("InteractiveDrawing.drawArcStartDirEnd", Run(DrawArcs(Some(ArcDraw::Direction)))),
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
        ("EditorControl.importFPAssignments", Id("file.import_fp_assignments")),
        ("EditorControl.ddImportGraphics", Run(ImportGraphics)),
        ("EditorControl.ddAddImage", Run(Picture)),
        ("EditorControl.importNonKicadSchematic", Id("file.import_foreign")),
        ("InteractiveSelection.SelectNode", Run(SelectConnection)),
        ("InteractiveSelection.SyncSelection", Id("view.cross_probe")),
        ("EditorControl.angleSnapModeChanged", Redraw),
        ("EditorControl.ddAppendFile", Id("file.import_sheet")),
        ("EditorControl.generateBOMExternal", Id("tools.bom")),
        ("EditorControl.restartMove", Nothing),
        ("Simulation.newAnalysisTab", Id("sim.edit_analysis")),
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
        ("TableEditor.editTable", Id("table.edit_table")),
        ("AlignAndDistribute.alignLeft", Id("align.left")),
        ("AlignAndDistribute.alignRight", Id("align.right")),
        ("AlignAndDistribute.alignTop", Id("align.top")),
        ("AlignAndDistribute.alignBottom", Id("align.bottom")),
        ("AlignAndDistribute.alignCenterX", Id("align.center_h")),
        ("AlignAndDistribute.alignCenterY", Id("align.center_v")),
        ("Array.createArray", Run(CreateArray)),
        ("Control.layerTop", Run(FrontLayer)),
        ("Control.layerBottom", Run(BackLayer)),
        ("Control.layerInner1", Run(InnerLayer(1))),
        ("Control.layerInner2", Run(InnerLayer(2))),
        ("Control.layerInner3", Run(InnerLayer(3))),
        ("Control.layerInner4", Run(InnerLayer(4))),
        ("Control.layerInner5", Run(InnerLayer(5))),
        ("Control.layerInner6", Run(InnerLayer(6))),
        ("Control.layerInner7", Run(InnerLayer(7))),
        ("Control.layerInner8", Run(InnerLayer(8))),
        ("Control.layerInner9", Run(InnerLayer(9))),
        ("Control.layerInner10", Run(InnerLayer(10))),
        ("Control.layerInner11", Run(InnerLayer(11))),
        ("Control.layerInner12", Run(InnerLayer(12))),
        ("Control.layerInner13", Run(InnerLayer(13))),
        ("Control.layerInner14", Run(InnerLayer(14))),
        ("Control.layerInner15", Run(InnerLayer(15))),
        ("Control.layerInner16", Run(InnerLayer(16))),
        ("Control.layerInner17", Run(InnerLayer(17))),
        ("Control.layerInner18", Run(InnerLayer(18))),
        ("Control.layerInner19", Run(InnerLayer(19))),
        ("Control.layerInner20", Run(InnerLayer(20))),
        ("Control.layerInner21", Run(InnerLayer(21))),
        ("Control.layerInner22", Run(InnerLayer(22))),
        ("Control.layerInner23", Run(InnerLayer(23))),
        ("Control.layerInner24", Run(InnerLayer(24))),
        ("Control.layerInner25", Run(InnerLayer(25))),
        ("Control.layerInner26", Run(InnerLayer(26))),
        ("Control.layerInner27", Run(InnerLayer(27))),
        ("Control.layerInner28", Run(InnerLayer(28))),
        ("Control.layerInner29", Run(InnerLayer(29))),
        ("Control.layerInner30", Run(InnerLayer(30))),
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
        ("InteractiveRouter.SketchRoute", Id("route.sketch")),
        ("InteractiveRouter.SketchAutoroute", Id("route.sketch_selected")),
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
        ("Control.hideDynamicRatsnest", Run(ClearLocalRatsnest)),
        ("EditorControl.EditFpInFpEditor", Run(EditInEditor)),
        ("EditorControl.EditLibFpInFpEditor", Run(EditInLibrary)),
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
        ("EditorControl.clearHighlight", Id("view.clear_highlight")),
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
        ("Autoplacer.autoplaceOffboard", Id("edit.autoplace_offboard")),
        ("Autoplacer.autoplaceSelected", Id("edit.autoplace_selected")),
        ("ReannotateTool.ShowReannotateDialog", Id("tools.reannotate")),
        ("InspectionTool.showEmSimulator", Id("tools.em_simulator")),
        ("InspectionTool.simulateSelectedInEmSim", Id("tools.em_simulate_selected")),
        ("InspectionTool.InspectClearance", Id("inspect.clearance")),
        ("InspectionTool.InspectConstraints", Id("inspect.constraints")),
        ("InspectionTool.ShowBoardStatistics", Id("tools.board_statistics")),
        ("InteractiveDrawing.barcode", Run(Barcode)),
        ("InteractiveDrawing.closeOutline", Nothing),
        ("InteractiveRouter.OrthogonalPadEntry", Run(SquarePads)),
        ("InteractiveRouter.ViaSpanModeNext", Run(ViaSpan(None))),
        ("InteractiveRouter.ViaSpanModeThrough", Run(ViaSpan(Some(tools::ViaSpans::Through)))),
        ("InteractiveRouter.ViaSpanModeBoard", Run(ViaSpan(Some(tools::ViaSpans::Board)))),
        ("InteractiveRouter.ViaSpanModeSmallest", Run(ViaSpan(Some(tools::ViaSpans::Smallest)))),
        ("InteractiveRouter.SpreadTracks", Run(SpreadTracks)),
        ("InteractiveRouter.SpreadTracksSetDistance", Run(SpreadDistance(None))),
        ("InteractiveRouter.IncreaseSpreadingDistance", Run(SpreadDistance(Some(true)))),
        ("InteractiveRouter.DecreaseSpreadingDistance", Run(SpreadDistance(Some(false)))),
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
        ("InteractiveDrawing.convertImageToOutlines", Id("edit.convert_image_to_outlines")),
        ("InteractiveDrawing.placeStackup", Run(StackupTable)),
        ("InteractiveDrawing.placeCharacteristics", Id("tool.characteristics_table")),
        ("BoardStructure.editFeature", Id("board_structure.editFeature")),
        ("BoardStructure.drawBoundary", Id("board_structure.drawBoundary")),
        ("BoardStructure.assignStack", Id("board_structure.assignStack")),
        ("BoardStructure.editBoundary", Id("board_structure.editBoundary")),
        ("BoardStructure.drawRegion", Id("board_structure.drawRegion")),
        ("BoardStructure.drawRigidRegion", Id("board_structure.drawRigidRegion")),
        ("BoardStructure.drawFlexRegion", Id("board_structure.drawFlexRegion")),
        ("BoardStructure.drawBend", Id("board_structure.drawBend")),
        ("BoardStructure.drawStiffener", Id("board_structure.drawStiffener")),
        ("MicrowaveTool.createGap", Id("tool.microwave_gap")),
        ("MicrowaveTool.createStub", Id("tool.microwave_stub")),
        ("MicrowaveTool.createStubArc", Id("tool.microwave_stub_arc")),
        ("MicrowaveTool.createLine", Id("tool.microwave_inductor")),
        ("MicrowaveTool.createFunctionShape", Id("tool.microwave_polygon")),
        ("InteractiveDrawing.showDrillGroups", Id("tool.drill_groups")),
        ("InteractiveDrawing.ruleArea", Run(RuleArea)),
        ("InteractiveDrawing.similarZone", Run(SimilarZone)),
        ("InteractiveDrawing.text", Run(Text)),
        ("InteractiveDrawing.textbox", Run(TextBox)),
        ("InteractiveDrawing.via", Run(Via)),
        ("InteractiveDrawing.viaStack", Run(StackPlace)),
        ("InteractiveDrawing.zone", Run(Zone)),
        ("InteractiveDrawing.copperThievingZone", Id("tool.copper_thieving_zone")),
        ("Multichannel.repeatLayout", Id("multichannel.repeat_layout")),
        ("Multichannel.updateLinkedLayouts", Id("multichannel.update_linked_layouts")),
        ("Multichannel.unlinkLayout", Id("multichannel.unlink_layout")),
        ("Multichannel.generatePlacementRuleAreas", Id("multichannel.generate_placement_rule_areas")),
        ("Multichannel.expandToMatchingTopology", Id("multichannel.expand_to_matching_topology")),
        ("Multichannel.expandToLargestTopology", Id("multichannel.expand_to_largest_topology")),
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
        ("InteractiveEdit.editVertices", Id("edit.vertices")),
        ("Control.zonesManager", Id("tools.zones_manager")),
        ("ConstraintEditor.removeConstraints", Id("edit.remove_constraints")),
        ("ConstraintEditor.manageConstraints", Id("tools.manage_constraints")),
        ("ConstraintEditor.addParallel", Id("edit.constraint_parallel")),
        ("ConstraintEditor.addPerpendicular", Id("edit.constraint_perpendicular")),
        ("ConstraintEditor.addEqualLength", Id("edit.constraint_equal_length")),
        ("ConstraintEditor.addCollinear", Id("edit.constraint_collinear")),
        ("ConstraintEditor.addAngular", Id("edit.constraint_angular")),
        ("ConstraintEditor.addTangent", Id("edit.constraint_tangent")),
        ("ConstraintEditor.addHorizontal", Id("edit.constraint_horizontal")),
        ("ConstraintEditor.addVertical", Id("edit.constraint_vertical")),
        ("ConstraintEditor.addFixedLength", Id("edit.constraint_fixed_length")),
        ("ConstraintEditor.addConcentric", Id("edit.constraint_concentric")),
        ("ConstraintEditor.addEqualRadius", Id("edit.constraint_equal_radius")),
        ("ConstraintEditor.addFixedRadius", Id("edit.constraint_fixed_radius")),
        ("ConstraintEditor.addArcAngle", Id("edit.constraint_arc_angle")),
        ("ConstraintEditor.addFixedPosition", Id("edit.constraint_fixed_position")),
        ("ConstraintEditor.addCoincident", Id("edit.constraint_coincident")),
        ("ConstraintEditor.addPointOnLine", Id("edit.constraint_point_on_line")),
        ("ConstraintEditor.addMidpoint", Id("edit.constraint_midpoint")),
        ("ConstraintEditor.addSymmetric", Id("edit.constraint_symmetric")),
        ("ConstraintEditor.showConstraints", Id("view.constraints_show")),
        ("ConstraintEditor.hideConstraints", Id("view.constraints_hide")),
        ("ConstraintEditor.toggleAutoConstraints", Id("edit.toggle_auto_constraints")),
        ("GridItem.place", Id("tool.place_sub_grid")),
        ("EditorControl.findByProperties", Id("edit.find_by_properties")),
        ("EditorControl.editFootprintFields", Id("tools.footprint_fields")),
        ("GlobalEdit.migrate3DModels", Id("tools.migrate_3d_models")),
        ("EditorControl.appendBoard", Id("file.append_board")),
        ("Control.DdAppendBoard", Id("file.append_board")),
        ("Control.layerChanged", Redraw),
        ("EditorControl.angleSnapModeChanged", Redraw),
        ("EditorControl.trackViaSizeChanged", Redraw),
        ("EditorControl.highlightItem", Id("view.toggle_net_highlight")),
        ("InteractiveDrawing.ddPlaceReferenceImage", Id("tool.picture")),
        ("InteractiveRouter.InlineDrag", Run(Drag)),
        ("InteractiveRouter.CancelCurrentItem", Nothing),
        ("InteractiveSelection.SyncSelectionWithNets", Id("view.cross_probe")),
        ("ZoneFiller.zoneFillDirty", Run(FillZones)),
        ("Picker.selectItemInteractively", Nothing),
        ("Picker.selectPointInteractively", Nothing),
        ("Generator.genStartEdit", Nothing),
        ("Generator.genUpdateEdit", Nothing),
        ("Generator.genFinishEdit", Nothing),
        ("Generator.genCacnelEdit", Nothing),
        ("InteractiveDiffPhaseSkew", Run(TuneSkew)),
        ("EditorControl.exportFootprintAssociations", Id("file.export_cmp")),
        ("EditorControl.generateReportFile", Id("file.export_rpt")),
        ("EditorControl.generateBOM", Id("tools.footprint_bom")),
        ("EditorControl.generateBOMLegacy", Id("file.export_bom_legacy")),
        ("PcbDesignBlockControl.showDesignBlockPanel", Id("view.design_blocks")),
        ("PcbDesignBlockControl.editDesignBlockProperties", Id("design_blocks.properties")),
        ("PcbDesignBlockControl.deleteDesignBlock", Id("design_blocks.delete")),
        ("PcbDesignBlockControl.saveBoardAsDesignBlock", Id("design_blocks.save_board")),
        ("PcbDesignBlockControl.updateDesignBlockFromBoard", Id("design_blocks.update_from_board")),
        ("PcbDesignBlockControl.saveSelectionAsDesignBlock", Id("design_blocks.save_selection")),
        ("PcbDesignBlockControl.updateDesignBlockFromSelection", Id("design_blocks.update_from_selection")),
        ("InteractiveDrawing.placeDesignBlock", Id("design_blocks.place")),
        ("InteractiveDrawing.placeLinkedDesignBlock", Id("design_blocks.place_linked")),
        ("InteractiveDrawing.saveToLinkedDesignBlock", Id("design_blocks.save_to_linked")),
        ("InteractiveDrawing.applyDesignBlockLayout", Id("design_blocks.apply_layout")),
        ("EditorControl.generateODBPPFile", Id("file.export_odb")),
        ("EditorControl.exportHyperlynx", Id("file.export_hyperlynx")),
        ("EditorControl.exportSpecctraDSN", Id("file.export_specctra_dsn")),
        ("EditorControl.importSpecctraSession", Id("file.import_specctra_ses")),
        ("EditorControl.importNetlist", Id("file.import_netlist")),
        ("InspectionTool.ShowFootprintAssociations", Id("inspect.footprint_associations")),
        ("InspectionTool.DiffFootprint", Id("inspect.diff_footprint")),
        ("InspectionTool.CompareBoardWithHistory", Id("inspect.compare_with_history")),
        ("EditorControl.rescueAutosave", Id("file.rescue_autosave")),
        ("InspectionTool.CompareBoardWithFile", Id("inspect.compare_board_with_file")),
        ("EditorControl.exportFootprints", Id("file.export_footprints")),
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
        ("MatchProperties.match", Id("edit.match_properties")),
        ("MatchProperties.settings", Id("edit.match_settings")),
        ("InteractiveRouter.OptimizeSelected", Id("route.optimize")),
        ("InteractiveRouter.DiffPair", Run(RoutePair)),
        ("InteractiveRouter.SettingsDialog", Id("route.settings")),
        ("InteractiveRouter.DiffPairDialog", Id("route.diff_pair_dimensions")),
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
        ("LengthTuner.Settings", Id("tune.settings")),
        ("Plan.drawCorridor", Run(PlanCorridor)),
        ("Plan.drawPlane", Run(PlanPlane)),
        ("Plan.moveToLayer", Id("plan.move_to_layer")),
        ("Plan.togglePlanView", Run(PlanView)),
        ("Plan.requestReplan", PlanReplan),
        ("PointEditor.addCorner", Run(AddCorner)),
        ("PointEditor.removeCorner", Run(RemoveCorner)),
        ("PointEditor.chamferCorner", Id("edit.chamfer_corner")),
        ("PointEditor.arcKeepCenter", Run(ArcMode(Some(ArcEdit::Center)))),
        ("PointEditor.arcKeepEndpoint", Run(ArcMode(Some(ArcEdit::Ends)))),
        ("PointEditor.arcKeepRadius", Run(ArcMode(Some(ArcEdit::Radius)))),
        ("InteractiveEdit.moveCorner", Id("edit.move_point")),
        ("InteractiveEdit.moveMidpoint", Id("edit.move_point")),
        ("InteractiveDrawing.changeDimensionArrows", Run(SwitchArrows)),
        ("PositionRelative.positionRelative", Run(PositionRelative)),
        ("PositionRelative.interactiveOffsetTool", Id("edit.interactive_offset")),
        ("ZoneFiller.zoneFill", Id("zone.fill")),
        ("ZoneFiller.zoneFillAll", Run(FillZones)),
        ("ZoneFiller.zoneUnfill", Id("zone.unfill")),
        ("ZoneFiller.zoneUnfillAll", Run(UnfillAll)),
        ("AlignAndDistribute.distributeHorizontallyCenters", Id("distribute.h")),
        ("AlignAndDistribute.distributeVerticallyCenters", Id("distribute.v")),
        ("AlignAndDistribute.distributeHorizontallyGaps", Id("distribute.gaps_h")),
        ("AlignAndDistribute.distributeVerticallyGaps", Id("distribute.gaps_v")),
        ("AlignAndDistribute.centerBetweenXY", Id("align.center_between_xy")),
        ("AlignAndDistribute.centerBetweenX", Id("align.center_between_x")),
        ("AlignAndDistribute.centerBetweenY", Id("align.center_between_y")),
        ("Control.showLayersManager", Panel(ui::PanelId::Layers)),
        ("Control.showRatsnest", Object("Ratsnest")),
        ("EditorControl.drillOrigin", Id("board.drill_origin")),
        ("Generator.makeViaStack", Run(StackFrom)),
        ("Generator.regenerateAll", Run(RebuildAll)),
        ("Generator.regenerateAllTuning", Run(RebuildTuning)),
        // KiCad's own dialogs send these with an item. Without one, as here, they do nothing in KiCad either. Delete removes
        // a pattern, and "Set as Terminal Pad A/B" sets a pad.
        ("Generator.genRemove", Nothing),
        ("EditorControl.setTerminalPad", Nothing),
        ("Generator.regenerateSelected", Run(RebuildSelected)),
        ("Generator.showManager", Id("generators.manager")),
        ("Generator.excludeStitchVia", Run(StitchExclude)),
        ("Generator.clearStitchViaExclusions", Run(StitchClear)),
        ("InteractiveDrawing.drawViaStitchArea", Run(StitchArea)),
        ("GlobalEdit.changeFootprints", Run(ChangeFootprint)),
        ("GlobalEdit.updateFootprint", Run(UpdateFootprints)),
        ("InteractiveDrawing.circle", Shape(GraphicKind::Circle)),
        ("InteractiveDrawing.rectangle", Shape(GraphicKind::Rect)),
        ("InteractiveDrawing.arc", Shape(GraphicKind::Arc)),
        ("InteractiveDrawing.arcCenter", Run(DrawArcs(Some(ArcDraw::Center)))),
        ("InteractiveDrawing.arcStartEndMid", Run(DrawArcs(Some(ArcDraw::EndsMiddle)))),
        ("InteractiveDrawing.arcStartEndCenter", Run(DrawArcs(Some(ArcDraw::EndsCenter)))),
        ("InteractiveDrawing.arcTangent", Run(DrawArcs(Some(ArcDraw::Tangent)))),
        ("InteractiveDrawing.arcStartDirEnd", Run(DrawArcs(Some(ArcDraw::Direction)))),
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
        ("EditorControl.highlightNetChain", Id("view.highlight_net_chain")),
        ("Control.repairBoard", Id("tools.repair_board")),
        ("Control.updateLocalRatsnest", Id("view.update_local_ratsnest")),
        ("Control.rehatchShapes", Id("view.rehatch_shapes")),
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
        ("FpWizard.showWizards", Does::Id("wizard.show")),
        ("FpWizard.resetWizardPrms", Does::Id("wizard.reset")),
        ("FpWizard.exportFpToEditor", Does::Id("wizard.export")),
        ("ModuleEditor.loadFootprintFromBoard", Id("footprint.load_from_board")),
        ("EditorControl.collect3DModels", Id("board.collect_3d_models")),
        ("EditorControl.extract3DModels", Id("board.extract_3d_models")),
        ("EditorControl.editAssembly", Id("board.edit_assembly")),
    ]
};

/// Actions handled by the Symbol Editor (`FT_SYMBOL_EDITOR`).
const SYMBOL_EDITOR: &[(&str, Does)] = &[
        ("SymbolLibraryControl.upgradeTeamLibraryFormat", Does::Id("team.upgrade")),
    ("EditorControl.nextUnit", Does::Id("library.next_unit")),
    ("EditorControl.previousUnit", Does::Id("library.prev_unit")),
    ("SymbolLibraryControl.nextSymbol", Does::Id("library.next_part")),
    ("SymbolLibraryControl.previousSymbol", Does::Id("library.prev_part")),
    ("SymbolLibraryControl.CompareLibraryWithFile", Does::Id("inspect.compare_library_with_file")),
    ("InspectionTool.checkSymbol", Does::Id("inspect.check_symbol")),
    ("InteractiveEdit.convertStackedPins", Does::Id("edit.convert_stacked_pins")),
    ("InteractiveEdit.explodeStackedPin", Does::Id("edit.explode_stacked_pin")),
    ("SymbolLibraryControl.flattenSymbol", Does::Id("library.flatten_symbol")),
    ("PinEditing.pushPinLength", Does::Id("library.push_pin_length")),
    ("PinEditing.pushPinNameSize", Does::Id("library.push_pin_name_size")),
    ("PinEditing.pushPinNumSize", Does::Id("library.push_pin_num_size")),
    ("SymbolLibraryControl.exportSymbolAsSVG", Does::Id("library.export_symbol_svg")),
    ("SymbolLibraryControl.exportSymbolView", Does::Id("library.export_symbol_view")),
    ("SymbolLibraryControl.addSymbolToSchematic", Does::Id("library.add_symbol_to_schematic")),
    ("SymbolLibraryControl.saveLibraryAs", Does::Id("library.save_library_as")),
    ("SymbolLibraryControl.saveLibraryAsPacked", Does::Id("library.save_library_as_packed")),
    ("SymbolLibraryControl.saveLibraryAsUnpacked", Does::Id("library.save_library_as_unpacked")),
    ("SymbolLibraryControl.saveSymbolAs", Does::Id("library.save_symbol_as")),
    ("SymbolLibraryControl.saveSymbolCopyAs", Does::Id("library.save_symbol_copy_as")),
    ("SymbolLibraryControl.updateSymbolFields", Does::Id("library.update_symbol_fields")),
    ("InteractiveEdit.editSymbolPinMaps", Does::Id("library.edit_symbol_pin_maps")),
    ("SymbolLibraryControl.nextSymbolTab", Does::Id("library.next_symbol_tab")),
    ("SymbolLibraryControl.prevSymbolTab", Does::Id("library.prev_symbol_tab")),
    ("SymbolLibraryControl.closeSymbolTab", Does::Id("library.close_symbol_tab")),
    ("SymbolLibraryControl.exportSymbol", Does::Id("library.export_symbol")),
    ("SymbolLibraryControl.importSymbol", Does::Id("library.import_symbol")),
    ("SymbolLibraryControl.showPinNumbers", Does::Id("library.toggle_pin_numbers")),
    ("SymbolLibraryControl.showHiddenPins", Does::Id("library.toggle_hidden_pins")),
    ("SymbolLibraryControl.showHiddenFields", Does::Id("library.toggle_hidden_fields")),
    ("SymbolLibraryControl.showElectricalTypes", Does::Id("library.toggle_electrical_types")),
    ("SymbolLibraryControl.toggleSyncedPinsMode", Does::Id("library.toggle_synced_pins_mode")),
    ("EditorControl.togglePinAltIcons", Does::Id("library.toggle_pin_alt_icons")),
    ("SymbolLibraryControl.newSymbol", Does::Id("library.new_symbol")),
    ("SymbolLibraryControl.duplicateSymbol", Does::Id("library.duplicate_symbol")),
    ("SymbolLibraryControl.deriveFromExistingSymbol", Does::Id("library.derive_symbol")),
    ("SymbolLibraryControl.renameFootprint", Does::Id("library.rename_symbol")),
    ("SymbolLibraryControl.editSymbol", Does::Id("library.edit_part")),
    ("SymbolLibraryControl.showLibraryFieldsTable", Does::Id("library.symbol_fields_table")),
    ("SymbolLibraryControl.showRelatedLibraryFieldsTable", Does::Id("library.related_symbol_fields_table")),
    ("SymbolLibraryControl.deleteSymbol", Does::Id("library.delete_symbol")),
    ("SymbolLibraryControl.copySymbol", Does::Id("library.copy_symbol")),
    ("SymbolLibraryControl.cutSymbol", Does::Id("library.cut_symbol")),
    ("SymbolLibraryControl.pasteSymbol", Does::Id("library.paste_symbol")),
    ("SymbolDrawing.drawSymbolLines", Does::Id("library.symbol_draw_lines")),
    ("SymbolDrawing.drawSymbolPolygon", Does::Id("library.symbol_draw_polygon")),
    ("SymbolDrawing.placeSymbolPin", Does::Id("library.symbol_place_pin")),
    ("SymbolDrawing.placeSymbolText", Does::Id("library.symbol_place_text")),
    ("SymbolDrawing.drawSymbolTextBox", Does::Id("library.symbol_draw_text_box")),
    ("SymbolDrawing.placeSymbolAnchor", Does::Id("library.symbol_place_anchor")),
    ("InteractiveEdit.pinTable", Does::Id("library.pin_table")),
];

/// Actions handled by the Footprint Editor (`FT_FOOTPRINT_EDITOR`).
const FOOTPRINT_EDITOR: &[(&str, Does)] = &[
    ("InteractiveEdit.moveCorner", Does::Id("edit.move_point")),
    ("InteractiveEdit.moveMidpoint", Does::Id("edit.move_point")),
    ("FpWizard.showWizards", Does::Id("wizard.show")),
    ("FpWizard.resetWizardPrms", Does::Id("wizard.reset")),
    ("FpWizard.exportFpToEditor", Does::Id("wizard.export")),
    ("Control.nextFootprint", Does::Id("library.next_part")),
    ("Control.previousFootprint", Does::Id("library.prev_part")),
    ("Control.showPadNumbers", Does::Id("library.toggle_pad_numbers")),
    ("Control.padDisplayMode", Does::Id("library.toggle_pad_display_mode")),
    ("Control.graphicsOutlines", Does::Id("library.toggle_graphic_outlines")),
    ("Control.textOutlines", Does::Id("library.toggle_text_outlines")),
    ("Control.fpAutoZoom", Does::Id("library.toggle_fp_auto_zoom")),
    ("InteractiveDrawing.setAnchor", Does::Id("library.footprint_place_anchor")),
    ("PadTool.explodePad", Does::Id("library.explode_pad")),
    ("PadTool.recombinePad", Does::Id("library.recombine_pad")),
    ("ModuleEditor.repairFootprint", Does::Id("library.repair_footprint")),
    ("ModuleEditor.checkFootprint", Does::Id("library.check_footprint")),
    ("ModuleEditor.showFootprintUsers", Does::Id("library.show_footprint_users")),
    ("ModuleEditor.showLibraryFootprintFieldsTable", Does::Id("library.footprint_fields_table")),
    ("ModuleEditor.exportFootprintAsSVG", Does::Id("library.export_footprint_svg")),
    ("ModuleEditor.saveFootprintToBoard", Does::Id("library.insert_footprint_to_board")),
    ("ModuleEditor.nextFootprintTab", Does::Id("library.next_footprint_tab")),
    ("ModuleEditor.prevFootprintTab", Does::Id("library.prev_footprint_tab")),
    ("ModuleEditor.closeFootprintTab", Does::Id("library.close_footprint_tab")),
    ("ModuleEditor.exportFootprint", Does::Id("library.export_footprint")),
    ("ModuleEditor.importFootprint", Does::Id("library.import_footprint")),
    ("ModuleEditor.newFootprint", Does::Id("library.new_footprint")),
    ("ModuleEditor.duplicateFootprint", Does::Id("library.duplicate_footprint")),
    ("ModuleEditor.renameFootprint", Does::Id("library.rename_footprint")),
    ("ModuleEditor.deleteFootprint", Does::Id("library.delete_footprint")),
    ("ModuleEditor.editFootprint", Does::Id("library.edit_part")),
    ("ModuleEditor.footprintProperties", Does::Id("library.footprint_properties")),
    ("ModuleEditor.copyFootprint", Does::Id("library.copy_footprint")),
    ("ModuleEditor.cutFootprint", Does::Id("library.cut_footprint")),
    ("ModuleEditor.pasteFootprint", Does::Id("library.paste_footprint")),
    ("ModuleEditor.padTable", Does::Id("library.pad_table")),
    ("ModuleEditor.CompareFpLibraryWithFile", Does::Id("inspect.compare_footprint_library_with_file")),
    (
        "InteractiveEdit.duplicateIncrementPads",
        Does::Id("library.duplicate_increment_pads"),
    ),
    ("PadTool.enumeratePads", Does::Id("library.renumber_pads")),
    ("PadTool.placePad", Does::Id("library.place_pad")),
    ("PadTool.placeThtPad", Does::Id("library.place_tht_pad")),
    ("PadTool.placeSmdPad", Does::Id("library.place_smd_pad")),
    ("PadTool.placeNpthPad", Does::Id("library.place_npth_pad")),
    ("PadTool.placePasteAperturePad", Does::Id("library.place_paste_pad")),
    ("Control.ddImportFootprint", Does::Id("library.import_footprint")),
    ("ModuleEditor.createFootprint", Does::Id("library.new_footprint")),
];

/// `common.*` actions that apply in the Symbol and Footprint library editors
/// (`common_control.cpp:484-485`, `symbol_editor_control.cpp:1342-1343`,
/// `footprint_editor_control.cpp:1334-1335`).
const LIBRARY_COMMON: &[(&str, Does)] = &[
        ("Control.showDatasheet", Does::Run(Command::ShowDatasheet)),
        ("Control.checkInTeamLibrary", Does::Id("team.checkin")),
        ("Control.updateTeamLibrary", Does::Id("team.update")),
        ("Control.teamPartCheckIn", Does::Id("team.partcheckin")),
        ("Control.teamPartRevise", Does::Id("team.revise")),
        ("Control.teamPartCancelRevision", Does::Id("team.cancel")),
        ("Control.teamPartReleaseClaim", Does::Id("team.unlock")),
        ("Control.teamPartRelease", Does::Id("team.release")),
        ("Control.teamPartTransition", Does::Id("team.transition")),
        ("Control.teamPartHistory", Does::Id("team.history")),
        ("API.pluginsReload", Does::Id("api.reload")),
        ("API.pluginsShowFolder", Does::Id("api.folder")),
    ("SuiteControl.showSymbolLibTable", Does::Id("tools.manage_symbol_libraries")),
    ("SuiteControl.showFootprintLibTable", Does::Id("tools.manage_footprint_libraries")),
    ("SuiteControl.showDesignBLockLibTable", Does::Id("tools.manage_design_block_libraries")),
    ("SuiteControl.configurePaths", Does::Id("tools.configure_paths")),
    ("SuiteControl.listHotKeys", Does::Id("help.list_hotkeys")),
    ("SuiteControl.about", Does::Id("help.about")),
    ("SuiteControl.gettingStarted", Does::Id("help.getting_started")),
    ("SuiteControl.help", Does::Id("help.manual")),
    ("SuiteControl.getInvolved", Does::Id("help.get_involved")),
    ("SuiteControl.donate", Does::Id("help.donate")),
    ("SuiteControl.reportBug", Does::Id("help.report_bug")),
    ("Control.openDirectory", Does::Id("library.open_directory")),
    ("Control.openWithTextEditor", Does::Id("library.open_with_text_editor")),
    ("Control.newLibrary", Does::Id("library.new_library")),
    ("Control.addLibrary", Does::Id("library.add_library")),
    ("Control.ddaddLibrary", Does::Id("library.add_library")),
    ("Control.pinLibrary", Does::Id("library.pin_library")),
    ("Control.unpinLibrary", Does::Id("library.unpin_library")),
    ("Control.showLibraryTree", Does::Id("library.toggle_library_tree")),
    ("Control.hideLibraryTree", Does::Id("library.hide_library_tree")),
    ("Control.libraryTreeSearch", Does::Id("library.focus_tree_search")),
];

#[cfg(test)]
pub(super) fn structure_tool(action: &str) -> board_structure::Tool {
    let Some(Does::Id(id)) = does(action, EditorMode::Pcb) else { panic!("Unregistered board action {action}") };
    let Some(Entry::Structure(tool)) = palette(id) else { panic!("Missing palette entry {id}") };
    tool
}

/// What `action` does in the editor of `mode`. KiCad's two editors share the common ones.
fn does(action: &str, mode: EditorMode) -> Option<Does> {
    let (family, name) = action.split_once('.')?;
    if let (Some(n), "pcbnew", EditorMode::Pcb) = (name.strip_prefix("Control.layerInner"), family, mode) {
        return n.parse().ok().filter(|i: &u8| (1..=30).contains(i) && i.to_string() == n).map(|i| Does::Run(Command::InnerLayer(i)));
    }
    let list = match (family, mode) {
        ("common", EditorMode::Pcb) if BOARD_COMMON.iter().any(|(n, _)| *n == name) => BOARD_COMMON,
        ("common", EditorMode::Schematic) if SCHEMATIC_COMMON.iter().any(|(n, _)| *n == name) => SCHEMATIC_COMMON,
        ("common", EditorMode::Symbol | EditorMode::Footprint) => LIBRARY_COMMON,
        ("common", _) => COMMON,
        ("eeschema", EditorMode::Schematic | EditorMode::Pcb) if COUNTS.iter().any(|(n, _)| *n == name) => COUNTS,
        ("eeschema", EditorMode::Schematic) => SCHEMATIC,
        ("eeschema", EditorMode::Symbol) => SYMBOL_EDITOR,
        ("pcbnew", EditorMode::Pcb) => BOARD,
        // KiCad names `ACTIONS::editTable` `"pcbnew.TableEditor.editTable"` (`common/tool/actions.cpp:623`)
        // even though both `PCB_EDIT_TABLE_TOOL` and `SCH_EDIT_TABLE_TOOL` handle it.
        ("pcbnew", EditorMode::Schematic) if name == "TableEditor.editTable" => {
            return Some(Does::Id("table.edit_table"));
        }
        ("pcbnew", EditorMode::Footprint) => FOOTPRINT_EDITOR,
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
        5 => Some((EditorMode::Symbol, "FT_SYMBOL_EDITOR")),
        6 => Some((EditorMode::Footprint, "FT_FOOTPRINT_EDITOR")),
        other => {
            let name = match other {
                1 => "FT_PROJECT_MANAGER".to_owned(),
                4 => "FT_SPICE_SIMULATOR".to_owned(),
                7 => "FT_DRAWING_SHEET_EDITOR".to_owned(),
                // An enum on the wire is 32 bits, with its sign.
                n => format!("frame {}", n as i32),
            };
            return bad(format!(
                "RunAction: {name} does not accept actions (only FT_PCB_EDITOR, FT_SCHEMATIC_EDITOR, FT_SYMBOL_EDITOR and FT_FOOTPRINT_EDITOR do)"
            ));
        }
    };
    let mode = match named {
        Some((mode, _)) => mode,
        None if action.starts_with("eeschema.") => {
            let sym_only = does(action, EditorMode::Symbol).is_some()
                && (does(action, EditorMode::Schematic).is_none()
                    || (open(EditorMode::Symbol) && !open(EditorMode::Schematic)));
            if sym_only {
                EditorMode::Symbol
            } else {
                EditorMode::Schematic
            }
        }
        None if action.starts_with("pcbnew.") => {
            let fp_only = does(action, EditorMode::Footprint).is_some()
                && (does(action, EditorMode::Pcb).is_none()
                    || (open(EditorMode::Footprint) && !open(EditorMode::Pcb)));
            if fp_only {
                EditorMode::Footprint
            } else if !open(EditorMode::Pcb)
                && open(EditorMode::Schematic)
                && does(action, EditorMode::Schematic).is_some()
            {
                EditorMode::Schematic
            } else {
                EditorMode::Pcb
            }
        }
        None if open(EditorMode::Pcb)
            && does(action, EditorMode::Pcb).is_none()
            && open(EditorMode::Schematic)
            && does(action, EditorMode::Schematic).is_some() =>
        {
            EditorMode::Schematic
        }
        None if open(EditorMode::Pcb) => EditorMode::Pcb,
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
        let rank = |pane: &Self, id: EntityId| {
            (pane.sheets.contains_key(&mode) || pane.libraries.contains_key(&mode))
                .then(|| (pane.mode() == mode, id == active))
        };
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
            return self.group.in_window_of(peer.entity_id(), window, cx, move |window, cx| peer.update(cx, |p, cx| p.answer_action(request, mode, does, window, cx)));
        }
        self.answer_action(request, mode, does, window, cx);
    }

    fn answer_action(&mut self, request: IpcEnvelope, mode: EditorMode, does: Does, window: &mut Window, cx: &mut Context<Self>) {
        // It waited for its turn: the document may be gone.
        let doc_blocked = if matches!(mode, EditorMode::Symbol | EditorMode::Footprint) {
            !self.libraries.contains_key(&mode)
        } else {
            self.sheets.get(&mode).is_none_or(|s| s.tools.busy() || s.tools.turning().is_some() || s.sketching())
        };
        let sim_action = matches!(does, Does::Id(id) if id.starts_with("sim."));
        let overlay_busy = if sim_action { self.overlaid_except_simulator() } else { self.overlaid() };
        let busy = overlay_busy || self.plan_hand.is_some() || self.filling || doc_blocked;
        if busy {
            return answer(request, Err(Refusal(BUSY, OCCUPIED.into())));
        }
        let pages = matches!(does, Does::Run(Command::Page(_)));
        if self.mode() != mode && !pages {
            self.enter(mode, cx);
        }
        self.do_action(mode, does, window, cx);
        answer(request, Ok(()));
    }
    /// Whether the editor of `mode` has the action that KiCad calls `action`, as `pcbnew.InteractiveRouter.SingleTrack`.
    pub fn has_action(action: &str, mode: EditorMode) -> bool {
        does(action, mode).is_some()
    }
    /// Runs one of KiCad's actions by its name on the page of this pane, for a press in a host's own bars. A tool in hand
    /// gives way to it, as it does to one from the editor's own bars; an open dialog does not.
    pub fn run_action(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let mode = self.mode();
        let does = does(action, mode).ok_or_else(|| format!("This editor has no action {action}"))?;
        if self.overlaid() && does != Does::Run(Command::Cancel) {
            return Err("Close the open dialog first".into());
        }
        self.do_action(mode, does, window, cx);
        Ok(())
    }
    /// On the page that is shown, which is that of `mode`.
    fn do_action(&mut self, mode: EditorMode, does: Does, window: &mut Window, cx: &mut Context<Self>) {
        match does {
            Does::Id(id) => self.act(UiAction::ExecuteCommand(id.into()), window, cx),
            Does::Run(Command::Page(to)) if to == self.mode() => {}
            Does::Run(command) => self.run(command, window, cx),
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
                self.ui.status_bar.set_unit(if on { LengthUnit::Mil } else { LengthUnit::Mm });
                self.sync_library_units(cx);
                self.sync();
                cx.notify();
            }
            Does::PlanNote => self.act(UiAction::AddPlanNote, window, cx),
            Does::PlanSplit => self.act(UiAction::SplitPlanGroup, window, cx),
            Does::PlanReplan => self.act(UiAction::DecidePlan(crate::plan::Decision::Replan), window, cx),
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
    #[test]
    fn schematic_library_actions_and_navigation() {
        for (action, id) in [
            ("EditorControl.rescueSymbols", "sch.rescue_symbols"),
            ("EditorControl.remapSymbols", "sch.remap_symbols"),
            ("NavigateTool.changeSheet", "sch.change_sheet"),
        ] {
            assert_eq!(choose(&format!("eeschema.{action}"), 2, |_| true), Ok((EditorMode::Schematic, Does::Id(id))));
        }
    }
    #[test]
    fn net_chain_actions_on_the_schematic() {
        for (action, id) in [
            ("createNetChain", "sch.net_chain_create"),
            ("createNetChainBetweenPins", "sch.net_chain_between"),
            ("nameNetChain", "sch.net_chain_rename"),
            ("removeFromNetChain", "sch.net_chain_remove"),
            ("replaceTerminalPin", "sch.net_chain_replace"),
        ] {
            assert_eq!(choose(&format!("eeschema.EditorControl.{action}"), 2, |_| true), Ok((EditorMode::Schematic, Does::Id(id))));
        }
    }
    #[test]
    fn team_library_actions_in_the_correct_frames() {
        for (name,id) in [
            ("common.Control.checkInTeamLibrary", "team.checkin"),
            ("common.Control.updateTeamLibrary", "team.update"),
            ("common.Control.teamPartCheckIn", "team.partcheckin"),
            ("common.Control.teamPartRevise", "team.revise"),
            ("common.Control.teamPartCancelRevision", "team.cancel"),
            ("common.Control.teamPartReleaseClaim", "team.unlock"),
            ("common.Control.teamPartRelease", "team.release"),
            ("common.Control.teamPartTransition", "team.transition"),
            ("common.Control.teamPartHistory", "team.history"),
        ] {
            for frame in [2,3,5,6] {
                assert_eq!(choose(name, frame, |_| true).unwrap().1, Does::Id(id));
            }
        }
        assert_eq!(choose("eeschema.RemoteSymbols.showPanel", 2, |_| true).unwrap().1, Does::Id("sch.remote_symbols"));
        assert_eq!(choose("eeschema.MdwPartTool.assignPart", 2, |_| true).unwrap().1, Does::Id("team.assign"));
        assert_eq!(choose("eeschema.SymbolLibraryControl.upgradeTeamLibraryFormat", 5, |_| true).unwrap().1, Does::Id("team.upgrade"));
    }
    #[test]
    fn api_plugins_have_commands_in_both_editors() {
        for frame in [2, 3, 5, 6] {
            assert_eq!(choose("common.API.pluginsReload", frame, |_| true).unwrap().1, Does::Id("api.reload"));
            assert_eq!(choose("common.API.pluginsShowFolder", frame, |_| true).unwrap().1, Does::Id("api.folder"));
        }
    }
    #[test]
    fn embedded_file_actions_use_the_same_commands_on_boards_and_schematics() {
        for (action, id) in [("embededFile", "file.embed_add"), ("extractFile", "file.embed_extract"), ("removeFile", "file.embed_remove")] {
            for (frame, mode) in [(2, EditorMode::Schematic), (3, EditorMode::Pcb)] {
                assert_eq!(choose(&format!("common.Embed.{action}"), frame, |_| true), Ok((mode, Does::Id(id))));
            }
        }
    }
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
    fn a_host_asks_by_the_names_that_kicad_has() {
        let has = KicadBloodPane::has_action;
        assert!(has("pcbnew.InteractiveRouter.SingleTrack", EditorMode::Pcb) && !has("pcbnew.InteractiveRouter.SingleTrack", EditorMode::Schematic));
        assert!(has("eeschema.InteractiveDrawingLineWireBus.drawWires", EditorMode::Schematic));
        for mode in [EditorMode::Pcb, EditorMode::Schematic] {
            for action in ["common.Control.save", "common.Interactive.undo", "common.Interactive.cancel"] {
                assert!(has(action, mode), "{action}");
            }
            assert!(!has("SingleTrack", mode) && !has("", mode));
        }
    }

    #[test]
    fn refusals_are_kicads() {
        let (undo, none): (_, fn(EditorMode) -> bool) = ("common.Interactive.undo", |_| false);
        assert_eq!(refused(undo, 3, none), (3, "RunAction: FT_PCB_EDITOR is not open".into()));
        assert_eq!(refused(undo, 2, none), (3, "RunAction: FT_SCHEMATIC_EDITOR is not open".into()));
        let only = "does not accept actions (only FT_PCB_EDITOR, FT_SCHEMATIC_EDITOR, FT_SYMBOL_EDITOR and FT_FOOTPRINT_EDITOR do)";
        assert_eq!(refused(undo, 1, BOTH), (3, format!("RunAction: FT_PROJECT_MANAGER {only}")));
        assert_eq!(refused(undo, 5, |_| true), (3, format!("RunAction: FT_SYMBOL_EDITOR has no action {undo}")));
        assert_eq!(refused(undo, 5, none), (3, "RunAction: FT_SYMBOL_EDITOR is not open".into()));
        assert_eq!(refused(undo, 6, |_| true), (3, format!("RunAction: FT_FOOTPRINT_EDITOR has no action {undo}")));
        assert_eq!(refused(undo, 42, BOTH), (3, format!("RunAction: frame 42 {only}")));
        assert_eq!(refused(undo, u64::MAX, BOTH), (3, format!("RunAction: frame -1 {only}")));
        // Library frames route library actions directly, and frame 0 selects Symbol/Footprint for library-only actions.
        assert_eq!(choose("eeschema.EditorControl.previousUnit", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.prev_unit"))));
        assert_eq!(choose("eeschema.EditorControl.nextUnit", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.next_unit"))));
        assert_eq!(choose("eeschema.EditorControl.nextUnit", 2, |_| true), Ok((EditorMode::Schematic, Does::Run(Command::NextUnit))));
        assert_eq!(choose("eeschema.EditorControl.previousUnit", 0, |_| true), Ok((EditorMode::Symbol, Does::Id("library.prev_unit"))));
        assert_eq!(choose("eeschema.InspectionTool.checkSymbol", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("inspect.check_symbol"))));
        assert_eq!(choose("eeschema.InspectionTool.checkSymbol", 0, |m| m == EditorMode::Symbol), Ok((EditorMode::Symbol, Does::Id("inspect.check_symbol"))));
        assert_eq!(choose("eeschema.InteractiveEdit.convertStackedPins", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("edit.convert_stacked_pins"))));
        assert_eq!(choose("eeschema.InteractiveEdit.explodeStackedPin", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("edit.explode_stacked_pin"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.flattenSymbol", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.flatten_symbol"))));
        assert_eq!(choose("eeschema.PinEditing.pushPinLength", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.push_pin_length"))));
        assert_eq!(choose("eeschema.PinEditing.pushPinNameSize", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.push_pin_name_size"))));
        assert_eq!(choose("eeschema.PinEditing.pushPinNumSize", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.push_pin_num_size"))));
        assert_eq!(choose("pcbnew.PadTool.enumeratePads", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.renumber_pads"))));
        assert_eq!(choose("pcbnew.PadTool.placePad", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.place_pad"))));
        assert_eq!(choose("pcbnew.PadTool.placeThtPad", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.place_tht_pad"))));
        assert_eq!(choose("pcbnew.PadTool.placeSmdPad", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.place_smd_pad"))));
        assert_eq!(choose("pcbnew.PadTool.placeNpthPad", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.place_npth_pad"))));
        assert_eq!(choose("pcbnew.PadTool.placePasteAperturePad", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.place_paste_pad"))));
        for name in ["pcbnew.InteractiveEdit.moveCorner", "pcbnew.InteractiveEdit.moveMidpoint"] {
            assert_eq!(choose(name, 6, |_| true), Ok((EditorMode::Footprint, Does::Id("edit.move_point"))));
        }
        assert_eq!(choose("pcbnew.Control.nextFootprint", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.next_part"))));
        assert_eq!(choose("pcbnew.Control.showPadNumbers", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.toggle_pad_numbers"))));
        assert_eq!(choose("pcbnew.Control.padDisplayMode", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.toggle_pad_display_mode"))));
        assert_eq!(choose("pcbnew.Control.graphicsOutlines", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.toggle_graphic_outlines"))));
        assert_eq!(choose("pcbnew.Control.textOutlines", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.toggle_text_outlines"))));
        assert_eq!(choose("pcbnew.ModuleEditor.repairFootprint", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.repair_footprint"))));
        assert_eq!(choose("pcbnew.ModuleEditor.checkFootprint", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.check_footprint"))));
        assert_eq!(choose("pcbnew.ModuleEditor.showFootprintUsers", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.show_footprint_users"))));
        assert_eq!(choose("pcbnew.ModuleEditor.showLibraryFootprintFieldsTable", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.footprint_fields_table"))));
        assert_eq!(choose("pcbnew.InteractiveEdit.duplicateIncrementPads", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.duplicate_increment_pads"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.exportSymbolAsSVG", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.export_symbol_svg"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.exportSymbolView", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.export_symbol_view"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.addSymbolToSchematic", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.add_symbol_to_schematic"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.saveLibraryAs", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.save_library_as"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.saveLibraryAsPacked", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.save_library_as_packed"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.saveLibraryAsUnpacked", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.save_library_as_unpacked"))));
        assert_eq!(choose("pcbnew.PadTool.explodePad", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.explode_pad"))));
        assert_eq!(choose("pcbnew.PadTool.recombinePad", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.recombine_pad"))));
        assert_eq!(choose("pcbnew.Control.fpAutoZoom", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.toggle_fp_auto_zoom"))));
        assert_eq!(choose("pcbnew.InteractiveDrawing.setAnchor", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.footprint_place_anchor"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.saveSymbolAs", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.save_symbol_as"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.updateSymbolFields", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.update_symbol_fields"))));
        assert_eq!(choose("eeschema.InteractiveEdit.editSymbolPinMaps", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.edit_symbol_pin_maps"))));
        for (frame, mode) in [(2, EditorMode::Schematic), (3, EditorMode::Pcb), (5, EditorMode::Symbol), (6, EditorMode::Footprint)] {
            assert_eq!(choose("common.SuiteControl.showSymbolLibTable", frame, |_| true), Ok((mode, Does::Id("tools.manage_symbol_libraries"))));
            assert_eq!(choose("common.SuiteControl.showFootprintLibTable", frame, |_| true), Ok((mode, Does::Id("tools.manage_footprint_libraries"))));
            assert_eq!(choose("common.SuiteControl.showDesignBLockLibTable", frame, |_| true), Ok((mode, Does::Id("tools.manage_design_block_libraries"))));
            assert_eq!(choose("common.SuiteControl.listHotKeys", frame, |_| true), Ok((mode, Does::Id("help.list_hotkeys"))));
            assert_eq!(choose("common.SuiteControl.about", frame, |_| true), Ok((mode, Does::Id("help.about"))));
            assert_eq!(choose("common.SuiteControl.configurePaths", frame, |_| true), Ok((mode, Does::Id("tools.configure_paths"))));
        }
        assert_eq!(choose("common.Control.openDirectory", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.open_directory"))));
        assert_eq!(choose("common.Control.openWithTextEditor", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.open_with_text_editor"))));
        assert_eq!(choose("common.Control.showLibraryTree", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.toggle_library_tree"))));
        assert_eq!(choose("common.Control.hideLibraryTree", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.hide_library_tree"))));
        assert_eq!(choose("common.Control.libraryTreeSearch", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.focus_tree_search"))));
        assert_eq!(refused("common.Control.openDirectory", 2, BOTH).0, 3);
        assert_eq!(refused("common.Control.openWithTextEditor", 3, BOTH).0, 3);
        assert_eq!(refused("common.Control.showLibraryTree", 2, BOTH).0, 3);
        assert_eq!(refused("common.Control.libraryTreeSearch", 3, BOTH).0, 3);
        assert_eq!(choose("eeschema.SymbolLibraryControl.saveSymbolCopyAs", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.save_symbol_copy_as"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.nextSymbolTab", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.next_symbol_tab"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.prevSymbolTab", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.prev_symbol_tab"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.closeSymbolTab", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.close_symbol_tab"))));
        assert_eq!(choose("pcbnew.ModuleEditor.exportFootprintAsSVG", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.export_footprint_svg"))));
        assert_eq!(choose("pcbnew.ModuleEditor.saveFootprintToBoard", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.insert_footprint_to_board"))));
        assert_eq!(choose("pcbnew.ModuleEditor.nextFootprintTab", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.next_footprint_tab"))));
        assert_eq!(choose("pcbnew.ModuleEditor.prevFootprintTab", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.prev_footprint_tab"))));
        assert_eq!(choose("pcbnew.ModuleEditor.closeFootprintTab", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.close_footprint_tab"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.exportSymbol", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.export_symbol"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.importSymbol", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.import_symbol"))));
        assert_eq!(choose("pcbnew.ModuleEditor.exportFootprint", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.export_footprint"))));
        assert_eq!(choose("pcbnew.ModuleEditor.importFootprint", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.import_footprint"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.showPinNumbers", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.toggle_pin_numbers"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.showHiddenPins", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.toggle_hidden_pins"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.showHiddenFields", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.toggle_hidden_fields"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.showElectricalTypes", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.toggle_electrical_types"))));
        assert_eq!(choose("eeschema.EditorControl.togglePinAltIcons", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.toggle_pin_alt_icons"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.newSymbol", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.new_symbol"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.duplicateSymbol", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.duplicate_symbol"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.deriveFromExistingSymbol", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.derive_symbol"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.renameFootprint", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.rename_symbol"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.editSymbol", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.edit_part"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.showLibraryFieldsTable", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.symbol_fields_table"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.showRelatedLibraryFieldsTable", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.related_symbol_fields_table"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.deleteSymbol", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.delete_symbol"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.copySymbol", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.copy_symbol"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.cutSymbol", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.cut_symbol"))));
        assert_eq!(choose("eeschema.SymbolLibraryControl.pasteSymbol", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.paste_symbol"))));
        assert_eq!(choose("eeschema.SymbolDrawing.drawSymbolLines", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.symbol_draw_lines"))));
        assert_eq!(choose("eeschema.SymbolDrawing.drawSymbolPolygon", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.symbol_draw_polygon"))));
        assert_eq!(choose("eeschema.SymbolDrawing.placeSymbolPin", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.symbol_place_pin"))));
        assert_eq!(choose("eeschema.SymbolDrawing.placeSymbolText", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.symbol_place_text"))));
        assert_eq!(choose("eeschema.SymbolDrawing.placeSymbolAnchor", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.symbol_place_anchor"))));
        assert_eq!(choose("eeschema.InteractiveEdit.pinTable", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.pin_table"))));
        assert_eq!(choose("pcbnew.ModuleEditor.newFootprint", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.new_footprint"))));
        assert_eq!(choose("pcbnew.ModuleEditor.duplicateFootprint", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.duplicate_footprint"))));
        assert_eq!(choose("pcbnew.ModuleEditor.renameFootprint", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.rename_footprint"))));
        assert_eq!(choose("pcbnew.ModuleEditor.deleteFootprint", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.delete_footprint"))));
        assert_eq!(choose("pcbnew.ModuleEditor.editFootprint", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.edit_part"))));
        assert_eq!(choose("pcbnew.ModuleEditor.footprintProperties", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.footprint_properties"))));
        assert_eq!(choose("pcbnew.ModuleEditor.copyFootprint", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.copy_footprint"))));
        assert_eq!(choose("pcbnew.ModuleEditor.cutFootprint", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.cut_footprint"))));
        assert_eq!(choose("pcbnew.ModuleEditor.pasteFootprint", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.paste_footprint"))));
        assert_eq!(choose("pcbnew.ModuleEditor.padTable", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("library.pad_table"))));
        assert_eq!(choose("pcbnew.ModuleEditor.CompareFpLibraryWithFile", 6, |_| true), Ok((EditorMode::Footprint, Does::Id("inspect.compare_footprint_library_with_file"))));
        assert_eq!(choose("pcbnew.Control.previousFootprint", 0, |_| true), Ok((EditorMode::Footprint, Does::Id("library.prev_part"))));
        assert_eq!(refused("pcbnew.No.such", 3, BOTH), (3, "RunAction: FT_PCB_EDITOR has no action pcbnew.No.such".into()));
        // Interactive.deleteTool arms a click-to-delete picker in KiCad; it must not alias immediate Interactive.delete.
        assert_eq!(choose("common.Interactive.delete", 3, BOTH), Ok((EditorMode::Pcb, Does::Run(Command::Delete))));
        assert_eq!(choose("common.Interactive.deleteTool", 3, BOTH), Ok((EditorMode::Pcb, Does::Id("tool.delete_tool"))));
        assert_eq!(choose("common.Control.editGrids", 3, BOTH), Ok((EditorMode::Pcb, Does::Id("view.edit_grids"))));
        assert_eq!(refused("common.Control.undoZoom", 3, BOTH).0, 3);
        assert_eq!(choose("common.Control.undoZoom", 0, BOTH), Ok((EditorMode::Schematic, Does::Id("sim.undo_zoom"))));
        assert_eq!(refused("common.Control.undoZoom", 0, |m| m == EditorMode::Pcb).0, 5);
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
        for list in [COMMON, BOARD_COMMON, SCHEMATIC, BOARD, COUNTS, SYMBOL_EDITOR, FOOTPRINT_EDITOR] {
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
        assert_eq!(find("pcbnew.Control.layerInner1"), Ok(Does::Run(Command::InnerLayer(1))));
        assert_eq!(find("pcbnew.Control.layerInner30"), Ok(Does::Run(Command::InnerLayer(30))));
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
        assert_eq!(find("pcbnew.AlignAndDistribute.centerBetweenXY"), Ok(Does::Id("align.center_between_xy")));
        assert_eq!(find("pcbnew.AlignAndDistribute.centerBetweenX"), Ok(Does::Id("align.center_between_x")));
        assert_eq!(find("pcbnew.AlignAndDistribute.centerBetweenY"), Ok(Does::Id("align.center_between_y")));
        assert_eq!(find("common.Control.saveAll"), Ok(Does::SaveAll));
        assert_eq!(find("common.Control.editGridOrigin"), Ok(Does::Id("board.grid_origin")));
        assert_eq!(find("common.Control.editGrids"), Ok(Does::Id("view.edit_grids")));
        assert_eq!(find("common.Control.toggleBoundingBoxes"), Ok(Does::Run(Command::ToggleBoundingBoxes)));
        assert_eq!(find("common.Control.cursorUp"), Ok(Does::Run(Command::CursorStep { dx: 0, dy: -1, fast: false })));
        assert_eq!(find("common.Control.cursorDownFast"), Ok(Does::Run(Command::CursorStep { dx: 0, dy: 1, fast: true })));
        assert_eq!(find("common.Control.cursorClick"), Ok(Does::Run(Command::CursorClick)));
        assert_eq!(find("common.Control.cursorDblClick"), Ok(Does::Run(Command::CursorDblClick)));
        assert_eq!(
            choose("common.Control.showDatasheet", 2, BOTH),
            Ok((EditorMode::Schematic, Does::Run(Command::ShowDatasheet)))
        );
        assert_eq!(refused("common.Control.showDatasheet", 3, BOTH).0, 3);
        for (frame, mode) in [(5, EditorMode::Symbol), (6, EditorMode::Footprint)] {
            assert_eq!(choose("common.Control.showDatasheet", frame, |_| true), Ok((mode, Does::Run(Command::ShowDatasheet))));
        }
        assert_eq!(
            find("eeschema.EditorControl.editLibSymbolWithSymbolEditor"),
            Ok(Does::Run(Command::EditInLibrary))
        );
        assert_eq!(
            find("pcbnew.EditorControl.EditFpInFpEditor"),
            Ok(Does::Run(Command::EditInEditor))
        );
        assert_eq!(
            find("pcbnew.EditorControl.EditLibFpInFpEditor"),
            Ok(Does::Run(Command::EditInLibrary))
        );
        assert_eq!(
            find("pcbnew.Control.hideDynamicRatsnest"),
            Ok(Does::Run(Command::ClearLocalRatsnest))
        );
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
        assert_eq!(find("eeschema.EditorControl.annotateAutomatically"), Ok(Does::Run(Command::AnnotateAuto)));
        assert_eq!(find("eeschema.InteractiveEdit.editValue"), Ok(Does::Run(Command::EditValue)));
        assert_eq!(find("eeschema.InteractiveEdit.editFootprint"), Ok(Does::Run(Command::EditFootprint)));
        assert_eq!(find("eeschema.InteractiveEdit.toggleDeMorgan"), Ok(Does::Id("edit.cycle_body_style")));
        assert_eq!(find("eeschema.InteractiveEdit.clearVariantSymbol"), Ok(Does::Id("edit.clear_variant_symbol")));
        assert_eq!(find("eeschema.InteractiveEdit.setVariantSymbol"), Ok(Does::Id("edit.set_variant_symbol")));
        assert_eq!(find("eeschema.InspectionTool.showBusSyntaxHelp"), Ok(Does::Id("help.bus_syntax")));
        assert_eq!(find("eeschema.EditorControl.editSymbolLibraryLinks"), Ok(Does::Id("tools.edit_symbol_library_links")));
        assert_eq!(find("eeschema.EditorControl.importFPAssignments"), Ok(Does::Id("file.import_fp_assignments")));
        assert_eq!(find("pcbnew.InteractiveEdit.toggleExcludeFromBOM"), Ok(Does::Id("edit.toggle_exclude_bom")));
        assert_eq!(find("pcbnew.InteractiveEdit.toggleExcludeFromPosFiles"), Ok(Does::Id("edit.toggle_exclude_pos")));
        assert_eq!(find("pcbnew.InteractiveEdit.toggleExcludeFromSim"), Ok(Does::Id("edit.toggle_exclude_sim")));
        assert_eq!(find("pcbnew.InteractiveEdit.swapPadNets"), Ok(Does::Id("edit.swap_pad_nets")));
        assert_eq!(find("pcbnew.InteractiveEdit.swapGateNets"), Ok(Does::Id("edit.swap_gate_nets")));
        assert_eq!(find("pcbnew.PointEditor.chamferCorner"), Ok(Does::Id("edit.chamfer_corner")));
        assert_eq!(find("pcbnew.InteractiveEdit.editVertices"), Ok(Does::Id("edit.vertices")));
        assert_eq!(find("pcbnew.Control.zonesManager"), Ok(Does::Id("tools.zones_manager")));
        assert_eq!(find("pcbnew.InteractiveDrawing.showDrillGroups"), Ok(Does::Id("tool.drill_groups")));
        assert_eq!(find("pcbnew.ConstraintEditor.removeConstraints"), Ok(Does::Id("edit.remove_constraints")));
        assert_eq!(find("pcbnew.ConstraintEditor.manageConstraints"), Ok(Does::Id("tools.manage_constraints")));
        assert_eq!(find("pcbnew.ConstraintEditor.addParallel"), Ok(Does::Id("edit.constraint_parallel")));
        assert_eq!(find("pcbnew.ConstraintEditor.addPerpendicular"), Ok(Does::Id("edit.constraint_perpendicular")));
        assert_eq!(find("pcbnew.ConstraintEditor.addEqualLength"), Ok(Does::Id("edit.constraint_equal_length")));
        assert_eq!(find("pcbnew.ConstraintEditor.addCollinear"), Ok(Does::Id("edit.constraint_collinear")));
        assert_eq!(find("pcbnew.ConstraintEditor.addAngular"), Ok(Does::Id("edit.constraint_angular")));
        assert_eq!(find("pcbnew.ConstraintEditor.addTangent"), Ok(Does::Id("edit.constraint_tangent")));
        assert_eq!(find("pcbnew.ConstraintEditor.addHorizontal"), Ok(Does::Id("edit.constraint_horizontal")));
        assert_eq!(find("pcbnew.ConstraintEditor.addVertical"), Ok(Does::Id("edit.constraint_vertical")));
        assert_eq!(find("pcbnew.ConstraintEditor.addFixedLength"), Ok(Does::Id("edit.constraint_fixed_length")));
        assert_eq!(find("pcbnew.ConstraintEditor.addConcentric"), Ok(Does::Id("edit.constraint_concentric")));
        assert_eq!(find("pcbnew.ConstraintEditor.addEqualRadius"), Ok(Does::Id("edit.constraint_equal_radius")));
        assert_eq!(find("pcbnew.ConstraintEditor.addFixedRadius"), Ok(Does::Id("edit.constraint_fixed_radius")));
        assert_eq!(find("pcbnew.ConstraintEditor.addArcAngle"), Ok(Does::Id("edit.constraint_arc_angle")));
        assert_eq!(find("pcbnew.ConstraintEditor.addFixedPosition"), Ok(Does::Id("edit.constraint_fixed_position")));
        assert_eq!(find("pcbnew.ConstraintEditor.addCoincident"), Ok(Does::Id("edit.constraint_coincident")));
        assert_eq!(find("pcbnew.ConstraintEditor.addPointOnLine"), Ok(Does::Id("edit.constraint_point_on_line")));
        assert_eq!(find("pcbnew.ConstraintEditor.addMidpoint"), Ok(Does::Id("edit.constraint_midpoint")));
        assert_eq!(find("pcbnew.ConstraintEditor.addSymmetric"), Ok(Does::Id("edit.constraint_symmetric")));
        assert_eq!(find("pcbnew.ConstraintEditor.showConstraints"), Ok(Does::Id("view.constraints_show")));
        assert_eq!(find("pcbnew.ConstraintEditor.hideConstraints"), Ok(Does::Id("view.constraints_hide")));
        assert_eq!(find("pcbnew.ConstraintEditor.toggleAutoConstraints"), Ok(Does::Id("edit.toggle_auto_constraints")));
        assert_eq!(find("pcbnew.EditorControl.findByProperties"), Ok(Does::Id("edit.find_by_properties")));
        assert_eq!(find("pcbnew.EditorControl.editFootprintFields"), Ok(Does::Id("tools.footprint_fields")));
        assert_eq!(find("pcbnew.GlobalEdit.migrate3DModels"), Ok(Does::Id("tools.migrate_3d_models")));
        assert_eq!(find("pcbnew.InteractiveRouter.SettingsDialog"), Ok(Does::Id("route.settings")));
        assert_eq!(find("pcbnew.InteractiveRouter.DiffPairDialog"), Ok(Does::Id("route.diff_pair_dimensions")));
        assert_eq!(find("pcbnew.LengthTuner.Settings"), Ok(Does::Id("tune.settings")));
        assert_eq!(find("pcbnew.EditorControl.appendBoard"), Ok(Does::Id("file.append_board")));
        assert_eq!(find("eeschema.InteractiveDrawing.importSheet"), Ok(Does::Id("file.import_sheet")));
        assert_eq!(find("pcbnew.EditorControl.exportFootprintAssociations"), Ok(Does::Id("file.export_cmp")));
        assert_eq!(find("pcbnew.EditorControl.generateReportFile"), Ok(Does::Id("file.export_rpt")));
        assert_eq!(find("pcbnew.EditorControl.generateODBPPFile"), Ok(Does::Id("file.export_odb")));
        assert_eq!(find("pcbnew.EditorControl.exportHyperlynx"), Ok(Does::Id("file.export_hyperlynx")));
        assert_eq!(find("pcbnew.EditorControl.exportSpecctraDSN"), Ok(Does::Id("file.export_specctra_dsn")));
        assert_eq!(find("pcbnew.EditorControl.importSpecctraSession"), Ok(Does::Id("file.import_specctra_ses")));
        assert_eq!(find("pcbnew.EditorControl.importNetlist"), Ok(Does::Id("file.import_netlist")));
        assert_eq!(
            find("pcbnew.InteractiveDrawing.convertImageToOutlines"),
            Ok(Does::Id("edit.convert_image_to_outlines"))
        );
        assert_eq!(
            find("eeschema.InteractiveDrawing.convertImageToOutlines"),
            Ok(Does::Id("edit.convert_image_to_outlines"))
        );
        assert_eq!(
            find("pcbnew.InteractiveDrawing.copperThievingZone"),
            Ok(Does::Id("tool.copper_thieving_zone"))
        );
        assert_eq!(
            find("pcbnew.Multichannel.repeatLayout"),
            Ok(Does::Id("multichannel.repeat_layout"))
        );
        assert_eq!(
            find("pcbnew.Multichannel.updateLinkedLayouts"),
            Ok(Does::Id("multichannel.update_linked_layouts"))
        );
        assert_eq!(
            find("pcbnew.Multichannel.unlinkLayout"),
            Ok(Does::Id("multichannel.unlink_layout"))
        );
        assert_eq!(
            find("pcbnew.Multichannel.generatePlacementRuleAreas"),
            Ok(Does::Id("multichannel.generate_placement_rule_areas"))
        );
        assert_eq!(
            find("pcbnew.Multichannel.expandToMatchingTopology"),
            Ok(Does::Id("multichannel.expand_to_matching_topology"))
        );
        assert_eq!(
            find("pcbnew.Multichannel.expandToLargestTopology"),
            Ok(Does::Id("multichannel.expand_to_largest_topology"))
        );
        assert_eq!(find("pcbnew.Control.layerInner1"), Ok(Does::Run(Command::InnerLayer(1))));
        assert_eq!(find("pcbnew.Control.layerInner30"), Ok(Does::Run(Command::InnerLayer(30))));
        assert_eq!(find("pcbnew.InspectionTool.ShowFootprintAssociations"), Ok(Does::Id("inspect.footprint_associations")));
        assert_eq!(find("pcbnew.InspectionTool.DiffFootprint"), Ok(Does::Id("inspect.diff_footprint")));
        assert_eq!(find("eeschema.InspectionTool.diffSymbol"), Ok(Does::Id("inspect.diff_symbol")));
        assert_eq!(find("eeschema.InspectionTool.checkSymbol"), Ok(Does::Id("inspect.check_symbol")));
        assert_eq!(find("eeschema.InspectionTool.CompareSchematicWithFile"), Ok(Does::Id("inspect.compare_schematic_with_file")));
        assert_eq!(find("pcbnew.InspectionTool.CompareBoardWithFile"), Ok(Does::Id("inspect.compare_board_with_file")));
        let find_all = |action: &str| choose(action, 0, |_| true).map(|f| f.1).map_err(|r| r.0);
        assert_eq!(find_all("eeschema.SymbolLibraryControl.CompareLibraryWithFile"), Ok(Does::Id("inspect.compare_library_with_file")));
        assert_eq!(find_all("eeschema.EditorControl.previousUnit"), Ok(Does::Id("library.prev_unit")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.nextSymbol"), Ok(Does::Id("library.next_part")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.previousSymbol"), Ok(Does::Id("library.prev_part")));
        assert_eq!(find_all("eeschema.InteractiveEdit.convertStackedPins"), Ok(Does::Id("edit.convert_stacked_pins")));
        assert_eq!(find_all("eeschema.InteractiveEdit.explodeStackedPin"), Ok(Does::Id("edit.explode_stacked_pin")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.flattenSymbol"), Ok(Does::Id("library.flatten_symbol")));
        assert_eq!(find_all("eeschema.PinEditing.pushPinLength"), Ok(Does::Id("library.push_pin_length")));
        assert_eq!(find_all("eeschema.PinEditing.pushPinNameSize"), Ok(Does::Id("library.push_pin_name_size")));
        assert_eq!(find_all("eeschema.PinEditing.pushPinNumSize"), Ok(Does::Id("library.push_pin_num_size")));
        assert_eq!(find_all("pcbnew.Control.nextFootprint"), Ok(Does::Id("library.next_part")));
        assert_eq!(find_all("pcbnew.Control.previousFootprint"), Ok(Does::Id("library.prev_part")));
        assert_eq!(find_all("pcbnew.Control.showPadNumbers"), Ok(Does::Id("library.toggle_pad_numbers")));
        assert_eq!(find_all("pcbnew.Control.graphicsOutlines"), Ok(Does::Id("library.toggle_graphic_outlines")));
        assert_eq!(find_all("pcbnew.ModuleEditor.repairFootprint"), Ok(Does::Id("library.repair_footprint")));
        assert_eq!(find_all("pcbnew.ModuleEditor.checkFootprint"), Ok(Does::Id("library.check_footprint")));
        assert_eq!(find_all("pcbnew.ModuleEditor.showFootprintUsers"), Ok(Does::Id("library.show_footprint_users")));
        assert_eq!(find_all("pcbnew.ModuleEditor.showLibraryFootprintFieldsTable"), Ok(Does::Id("library.footprint_fields_table")));
        assert_eq!(find_all("pcbnew.InteractiveEdit.duplicateIncrementPads"), Ok(Does::Id("library.duplicate_increment_pads")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.exportSymbolAsSVG"), Ok(Does::Id("library.export_symbol_svg")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.exportSymbolView"), Ok(Does::Id("library.export_symbol_view")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.addSymbolToSchematic"), Ok(Does::Id("library.add_symbol_to_schematic")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.saveLibraryAs"), Ok(Does::Id("library.save_library_as")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.saveLibraryAsPacked"), Ok(Does::Id("library.save_library_as_packed")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.saveLibraryAsUnpacked"), Ok(Does::Id("library.save_library_as_unpacked")));
        assert_eq!(find_all("pcbnew.PadTool.explodePad"), Ok(Does::Id("library.explode_pad")));
        assert_eq!(find_all("pcbnew.PadTool.recombinePad"), Ok(Does::Id("library.recombine_pad")));
        assert_eq!(find_all("pcbnew.Control.fpAutoZoom"), Ok(Does::Id("library.toggle_fp_auto_zoom")));
        assert_eq!(find_all("pcbnew.InteractiveDrawing.setAnchor"), Ok(Does::Id("library.footprint_place_anchor")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.saveSymbolAs"), Ok(Does::Id("library.save_symbol_as")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.updateSymbolFields"), Ok(Does::Id("library.update_symbol_fields")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.saveSymbolCopyAs"), Ok(Does::Id("library.save_symbol_copy_as")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.nextSymbolTab"), Ok(Does::Id("library.next_symbol_tab")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.prevSymbolTab"), Ok(Does::Id("library.prev_symbol_tab")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.closeSymbolTab"), Ok(Does::Id("library.close_symbol_tab")));
        assert_eq!(find_all("pcbnew.ModuleEditor.exportFootprintAsSVG"), Ok(Does::Id("library.export_footprint_svg")));
        assert_eq!(find_all("pcbnew.ModuleEditor.saveFootprintToBoard"), Ok(Does::Id("library.insert_footprint_to_board")));
        assert_eq!(find_all("pcbnew.ModuleEditor.nextFootprintTab"), Ok(Does::Id("library.next_footprint_tab")));
        assert_eq!(find_all("pcbnew.ModuleEditor.prevFootprintTab"), Ok(Does::Id("library.prev_footprint_tab")));
        assert_eq!(find_all("pcbnew.ModuleEditor.closeFootprintTab"), Ok(Does::Id("library.close_footprint_tab")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.exportSymbol"), Ok(Does::Id("library.export_symbol")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.importSymbol"), Ok(Does::Id("library.import_symbol")));
        assert_eq!(find_all("pcbnew.ModuleEditor.exportFootprint"), Ok(Does::Id("library.export_footprint")));
        assert_eq!(find_all("pcbnew.ModuleEditor.importFootprint"), Ok(Does::Id("library.import_footprint")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.showPinNumbers"), Ok(Does::Id("library.toggle_pin_numbers")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.showHiddenPins"), Ok(Does::Id("library.toggle_hidden_pins")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.showHiddenFields"), Ok(Does::Id("library.toggle_hidden_fields")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.showElectricalTypes"), Ok(Does::Id("library.toggle_electrical_types")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.toggleSyncedPinsMode"), Ok(Does::Id("library.toggle_synced_pins_mode")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.newSymbol"), Ok(Does::Id("library.new_symbol")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.duplicateSymbol"), Ok(Does::Id("library.duplicate_symbol")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.deriveFromExistingSymbol"), Ok(Does::Id("library.derive_symbol")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.renameFootprint"), Ok(Does::Id("library.rename_symbol")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.editSymbol"), Ok(Does::Id("library.edit_part")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.showLibraryFieldsTable"), Ok(Does::Id("library.symbol_fields_table")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.showRelatedLibraryFieldsTable"), Ok(Does::Id("library.related_symbol_fields_table")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.deleteSymbol"), Ok(Does::Id("library.delete_symbol")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.copySymbol"), Ok(Does::Id("library.copy_symbol")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.cutSymbol"), Ok(Does::Id("library.cut_symbol")));
        assert_eq!(find_all("eeschema.SymbolLibraryControl.pasteSymbol"), Ok(Does::Id("library.paste_symbol")));
        assert_eq!(find_all("eeschema.SymbolDrawing.drawSymbolLines"), Ok(Does::Id("library.symbol_draw_lines")));
        assert_eq!(find_all("eeschema.SymbolDrawing.drawSymbolPolygon"), Ok(Does::Id("library.symbol_draw_polygon")));
        assert_eq!(find_all("eeschema.SymbolDrawing.placeSymbolPin"), Ok(Does::Id("library.symbol_place_pin")));
        assert_eq!(find_all("eeschema.SymbolDrawing.placeSymbolText"), Ok(Does::Id("library.symbol_place_text")));
        assert_eq!(find_all("eeschema.SymbolDrawing.drawSymbolTextBox"), Ok(Does::Id("library.symbol_draw_text_box")));
        assert_eq!(find_all("eeschema.SymbolDrawing.placeSymbolAnchor"), Ok(Does::Id("library.symbol_place_anchor")));
        assert_eq!(find_all("eeschema.InteractiveEdit.pinTable"), Ok(Does::Id("library.pin_table")));
        assert_eq!(find_all("pcbnew.ModuleEditor.newFootprint"), Ok(Does::Id("library.new_footprint")));
        assert_eq!(find_all("pcbnew.ModuleEditor.duplicateFootprint"), Ok(Does::Id("library.duplicate_footprint")));
        assert_eq!(find_all("pcbnew.ModuleEditor.renameFootprint"), Ok(Does::Id("library.rename_footprint")));
        assert_eq!(find_all("pcbnew.ModuleEditor.deleteFootprint"), Ok(Does::Id("library.delete_footprint")));
        assert_eq!(find_all("pcbnew.ModuleEditor.editFootprint"), Ok(Does::Id("library.edit_part")));
        assert_eq!(find_all("pcbnew.ModuleEditor.footprintProperties"), Ok(Does::Id("library.footprint_properties")));
        assert_eq!(find_all("pcbnew.ModuleEditor.copyFootprint"), Ok(Does::Id("library.copy_footprint")));
        assert_eq!(find_all("pcbnew.ModuleEditor.cutFootprint"), Ok(Does::Id("library.cut_footprint")));
        assert_eq!(find_all("pcbnew.ModuleEditor.pasteFootprint"), Ok(Does::Id("library.paste_footprint")));
        assert_eq!(find_all("pcbnew.ModuleEditor.padTable"), Ok(Does::Id("library.pad_table")));
        assert_eq!(find_all("pcbnew.ModuleEditor.CompareFpLibraryWithFile"), Ok(Does::Id("inspect.compare_footprint_library_with_file")));
        assert_eq!(find("pcbnew.EditorControl.exportFootprints"), Ok(Does::Id("file.export_footprints")));
        assert_eq!(find("eeschema.EditorControl.exportSymbolsToLibrary"), Ok(Does::Id("file.export_symbols")));
        assert_eq!(find("eeschema.EditorControl.drawSheetOnClipboard"), Ok(Does::Id("file.export_drawing_to_clipboard")));
        assert_eq!(find("common.Checker.excludeMarker"), Ok(Does::Id("inspect.exclude_marker")));
        assert_eq!(find("pcbnew.InteractiveDrawing.placeCharacteristics"), Ok(Does::Id("tool.characteristics_table")));
        assert_eq!(find("pcbnew.MicrowaveTool.createGap"), Ok(Does::Id("tool.microwave_gap")));
        assert_eq!(find("pcbnew.MicrowaveTool.createStub"), Ok(Does::Id("tool.microwave_stub")));
        assert_eq!(find("pcbnew.MicrowaveTool.createStubArc"), Ok(Does::Id("tool.microwave_stub_arc")));
        assert_eq!(find("pcbnew.MicrowaveTool.createLine"), Ok(Does::Id("tool.microwave_inductor")));
        assert_eq!(find("pcbnew.MicrowaveTool.createFunctionShape"), Ok(Does::Id("tool.microwave_polygon")));
        assert_eq!(find("pcbnew.EditorControl.highlightNetChain"), Ok(Does::Id("view.highlight_net_chain")));
        assert_eq!(find("eeschema.EditorControl.highlightNetChain"), Ok(Does::Id("view.highlight_net_chain")));
        assert_eq!(find("eeschema.EditorControl.updateNetHighlighting"), Ok(Does::Id("view.update_net_highlighting")));
        assert_eq!(find("eeschema.EditorControl.markSimExclusions"), Ok(Does::Id("view.mark_sim_exclusions")));
        assert_eq!(find("eeschema.EditorControl.showOperatingPointVoltages"), Ok(Does::Id("view.show_op_voltages")));
        assert_eq!(find("eeschema.EditorControl.showOperatingPointCurrents"), Ok(Does::Id("view.show_op_currents")));
        assert_eq!(find("eeschema.Simulator.toggleLegend"), Ok(Does::Id("sim.toggle_legend")));
        assert_eq!(find("eeschema.Simulator.toggleTrackCursor"), Ok(Does::Id("sim.toggle_track_cursor")));
        assert_eq!(find("eeschema.Simulator.toggleSmithChart"), Ok(Does::Id("sim.toggle_smith_chart")));
        assert_eq!(find("eeschema.EditorControl.clearHighlight"), Ok(Does::Id("view.clear_highlight")));
        assert_eq!(find("pcbnew.EditorControl.clearHighlight"), Ok(Does::Id("view.clear_highlight")));
        assert_eq!(find("pcbnew.PositionRelative.interactiveOffsetTool"), Ok(Does::Id("edit.interactive_offset")));
        assert_eq!(find("eeschema.Simulator.toggleDottedSecondary"), Ok(Does::Id("sim.toggle_dotted_secondary")));
        assert_eq!(find("eeschema.Simulator.toggleDarkModePlots"), Ok(Does::Id("sim.toggle_dark_mode_plots")));
        assert_eq!(find("eeschema.Simulator.exportCSV"), Ok(Does::Id("sim.export_csv")));
        assert_eq!(find("eeschema.Simulator.exportPNG"), Ok(Does::Id("sim.export_png")));
        assert_eq!(find("eeschema.Simulator.exportToClipboard"), Ok(Does::Id("sim.export_to_clipboard")));
        assert_eq!(find("eeschema.Simulator.exportPlotToSchematic"), Ok(Does::Id("sim.export_plot_to_schematic")));
        assert_eq!(find("eeschema.Simulator.toggleSimConsole"), Ok(Does::Id("sim.toggle_console")));
        assert_eq!(find("eeschema.Simulator.toggleSimSidePanel"), Ok(Does::Id("sim.toggle_side_panel")));
        assert_eq!(choose("common.Control.zoomInHorizontally", 2, BOTH), Ok((EditorMode::Schematic, Does::Id("sim.zoom_in_x"))));
        assert_eq!(choose("common.Control.zoomOutHorizontally", 2, BOTH), Ok((EditorMode::Schematic, Does::Id("sim.zoom_out_x"))));
        assert_eq!(choose("common.Control.undoZoom", 2, BOTH), Ok((EditorMode::Schematic, Does::Id("sim.undo_zoom"))));
        assert_eq!(choose("common.Control.redoZoom", 2, BOTH), Ok((EditorMode::Schematic, Does::Id("sim.redo_zoom"))));
        assert!(choose("common.Control.undoZoom", 3, BOTH).is_err());
        assert!(choose("common.Control.redoZoom", 3, BOTH).is_err());
        assert_eq!(choose("common.Control.newLibrary", 5, |m| m == EditorMode::Symbol), Ok((EditorMode::Symbol, Does::Id("library.new_library"))));
        assert_eq!(choose("common.Control.addLibrary", 5, |m| m == EditorMode::Symbol), Ok((EditorMode::Symbol, Does::Id("library.add_library"))));
        assert_eq!(choose("common.Control.newLibrary", 6, |m| m == EditorMode::Footprint), Ok((EditorMode::Footprint, Does::Id("library.new_library"))));
        assert_eq!(choose("common.Control.addLibrary", 6, |m| m == EditorMode::Footprint), Ok((EditorMode::Footprint, Does::Id("library.add_library"))));
        assert_eq!(choose("common.Control.pinLibrary", 5, |m| m == EditorMode::Symbol), Ok((EditorMode::Symbol, Does::Id("library.pin_library"))));
        assert_eq!(choose("common.Control.unpinLibrary", 5, |m| m == EditorMode::Symbol), Ok((EditorMode::Symbol, Does::Id("library.unpin_library"))));
        assert_eq!(choose("common.Control.pinLibrary", 6, |m| m == EditorMode::Footprint), Ok((EditorMode::Footprint, Does::Id("library.pin_library"))));
        assert_eq!(choose("common.Control.unpinLibrary", 6, |m| m == EditorMode::Footprint), Ok((EditorMode::Footprint, Does::Id("library.unpin_library"))));
        assert_eq!(find("eeschema.Simulation.runSimulation"), Ok(Does::Id("sim.run")));
        assert_eq!(find("eeschema.Simulation.stopSimulation"), Ok(Does::Id("sim.stop")));
        assert_eq!(find("eeschema.Simulation.simAnalysisProperties"), Ok(Does::Id("sim.edit_analysis")));
        assert_eq!(find("eeschema.Simulation.editUserDefinedSignals"), Ok(Does::Id("sim.user_defined_signals")));
        assert_eq!(find("eeschema.Simulation.showNetlist"), Ok(Does::Id("sim.show_netlist")));
        assert_eq!(find("eeschema.Simulation.openWorkbook"), Ok(Does::Id("sim.open_workbook")));
        assert_eq!(find("eeschema.Simulation.saveWorkbook"), Ok(Does::Id("sim.save_workbook")));
        assert_eq!(find("eeschema.Simulation.saveWorkbookAs"), Ok(Does::Id("sim.save_workbook_as")));
        assert_eq!(find("eeschema.Simulation.probe"), Ok(Does::Id("sim.probe")));
        assert_eq!(find("eeschema.Simulation.tune"), Ok(Does::Id("sim.tune")));
        assert_eq!(
            find("eeschema.EditorControl.editWithSymbolEditor"),
            Ok(Does::Run(Command::EditInEditor))
        );
        assert_eq!(find("pcbnew.Control.updateLocalRatsnest"), Ok(Does::Id("view.update_local_ratsnest")));
        assert_eq!(find("pcbnew.Control.rehatchShapes"), Ok(Does::Id("view.rehatch_shapes")));
        assert_eq!(find("pcbnew.Autoplacer.autoplaceOffboard"), Ok(Does::Id("edit.autoplace_offboard")));
        assert_eq!(find("pcbnew.Autoplacer.autoplaceSelected"), Ok(Does::Id("edit.autoplace_selected")));
        assert_eq!(find("pcbnew.Control.repairBoard"), Ok(Does::Id("tools.repair_board")));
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
        assert_eq!(find("pcbnew.GridItem.place"), Ok(Does::Id("tool.place_sub_grid")));
        assert_eq!(find("common.Control.smartGuidesToggle"), Ok(Does::Run(Command::ToggleSmartGuides)));
        assert!(choose("common.Control.smartGuidesToggle", 2, |m| m == EditorMode::Schematic).is_err());
        assert_eq!(find("common.Control.magneticSnapActiveLayer"), Ok(Does::Run(Command::MagneticSnapActiveLayer)));
        assert_eq!(find("common.Control.magneticSnapAllLayers"), Ok(Does::Run(Command::MagneticSnapAllLayers)));
        assert_eq!(find("common.Control.magneticSnapToggle"), Ok(Does::Run(Command::MagneticSnapToggle)));
        assert_eq!(find("common.Control.togglePolarCoords"), Ok(Does::Run(Command::TogglePolarCoords)));
        assert_eq!(find("common.Control.zoomCenter"), Ok(Does::Run(Command::ZoomCenter)));
        assert_eq!(find("common.Control.zoomTool"), Ok(Does::Run(Command::ZoomTool)));
        // undoZoom / redoZoom are Simulator-only in KiCad 17.4 (simulator_control.cpp:783-784):
        // routed to Schematic when unframed (`frame = 0`), refused on PCB (`frame = 3`).
        assert_eq!(find("common.Control.undoZoom"), Ok(Does::Id("sim.undo_zoom")));
        assert_eq!(find("common.Control.redoZoom"), Ok(Does::Id("sim.redo_zoom")));
        assert_eq!(choose("common.Control.zoomInHorizontally", 0, BOTH), Ok((EditorMode::Schematic, Does::Id("sim.zoom_in_x"))));
        assert_eq!(choose("common.Control.zoomOutHorizontally", 0, BOTH), Ok((EditorMode::Schematic, Does::Id("sim.zoom_out_x"))));
        assert_eq!(choose("common.Control.zoomInVertically", 0, BOTH), Ok((EditorMode::Schematic, Does::Id("sim.zoom_in_y"))));
        assert_eq!(choose("common.Control.zoomOutVertically", 0, BOTH), Ok((EditorMode::Schematic, Does::Id("sim.zoom_out_y"))));
        assert!(choose("common.Control.zoomInVertically", 3, BOTH).is_err());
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
        assert_eq!(find("common.Groups.selectNewGroupMember"), Ok(Does::Id("group.pick_member")));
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
        assert_eq!(find("common.TableEditor.mergeCells"), Ok(Does::Id("table.merge_cells")));
        assert_eq!(find("common.TableEditor.unmergeCell"), Ok(Does::Id("table.unmerge_cell")));
        assert_eq!(choose("pcbnew.TableEditor.editTable", 3, |_| true), Ok((EditorMode::Pcb, Does::Id("table.edit_table"))));
        assert_eq!(choose("pcbnew.TableEditor.editTable", 2, |_| true), Ok((EditorMode::Schematic, Does::Id("table.edit_table"))));
        assert_eq!(
            choose("pcbnew.TableEditor.editTable", 0, |m| m == EditorMode::Schematic),
            Ok((EditorMode::Schematic, Does::Id("table.edit_table")))
        );
        assert_eq!(refused("pcbnew.TableEditor.editTable", 5, |_| true).0, 3);
        assert_eq!(refused("pcbnew.TableEditor.editTable", 6, |_| true).0, 3);
        assert_eq!(find("common.TableEditor.exportTableCSV"), Ok(Does::Id("table.export_csv")));
        assert_eq!(find("common.Control.leftJustify"), Ok(Does::Id("edit.justify_left")));
        assert_eq!(find("common.Control.centerJustify"), Ok(Does::Id("edit.justify_center")));
        assert_eq!(find("common.Control.rightJustify"), Ok(Does::Id("edit.justify_right")));
        assert_eq!(find("pcbnew.EditorControl.toggleNetHighlight"), Ok(Does::Run(Command::ToggleNetHighlight)));
        assert_eq!(find("pcbnew.EditorControl.toggleLastNetHighlight"), Ok(Does::Run(Command::ToggleLastNetHighlight)));
        assert_eq!(find("common.Interactive.search"), Ok(Does::Run(Command::Search)));
        assert_eq!(find("pcbnew.EditorControl.generateBOM"), Ok(Does::Id("tools.footprint_bom")));
        assert_eq!(find("pcbnew.EditorControl.generateBOMLegacy"), Ok(Does::Id("file.export_bom_legacy")));
        assert_eq!(find("eeschema.SchDesignBlockControl.showDesignBlockPanel"), Ok(Does::Id("view.design_blocks")));
        assert_eq!(find("eeschema.SchDesignBlockControl.editDesignBlockProperties"), Ok(Does::Id("design_blocks.properties")));
        assert_eq!(find("eeschema.SchDesignBlockControl.deleteDesignBlock"), Ok(Does::Id("design_blocks.delete")));
        assert_eq!(find("eeschema.SchDesignBlockControl.saveSheetAsDesignBlock"), Ok(Does::Id("design_blocks.save_sheet")));
        assert_eq!(find("eeschema.SchDesignBlockControl.updateDesignBlockFromSheet"), Ok(Does::Id("design_blocks.update_from_sheet")));
        assert_eq!(find("eeschema.SchDesignBlockControl.saveSelectionAsDesignBlock"), Ok(Does::Id("design_blocks.save_selection")));
        assert_eq!(find("eeschema.SchDesignBlockControl.updateDesignBlockFromSelection"), Ok(Does::Id("design_blocks.update_from_selection")));
        assert_eq!(find("eeschema.InteractiveDrawing.placeDesignBlock"), Ok(Does::Id("design_blocks.place")));
        assert_eq!(find("pcbnew.InteractiveDrawing.placeDesignBlock"), Ok(Does::Id("design_blocks.place")));
        assert_eq!(find("eeschema.InteractiveDrawing.drawSheetFromDesignBlock"), Ok(Does::Id("design_blocks.place_as_sheet")));
        assert_eq!(find("eeschema.InteractiveDrawing.drawSheetFromFile"), Ok(Does::Id("sheet.draw_from_file")));
        assert_eq!(find("eeschema.InteractiveDrawing.placeLinkedDesignBlock"), Ok(Does::Id("design_blocks.place_linked")));
        assert_eq!(find("eeschema.InteractiveDrawing.saveToLinkedDesignBlock"), Ok(Does::Id("design_blocks.save_to_linked")));
        assert_eq!(find("pcbnew.InteractiveDrawing.placeLinkedDesignBlock"), Ok(Does::Id("design_blocks.place_linked")));
        assert_eq!(find("pcbnew.InteractiveDrawing.saveToLinkedDesignBlock"), Ok(Does::Id("design_blocks.save_to_linked")));
        assert_eq!(find("pcbnew.InteractiveDrawing.applyDesignBlockLayout"), Ok(Does::Id("design_blocks.apply_layout")));
        assert_eq!(find("pcbnew.PcbDesignBlockControl.showDesignBlockPanel"), Ok(Does::Id("view.design_blocks")));
        assert_eq!(find("pcbnew.PcbDesignBlockControl.editDesignBlockProperties"), Ok(Does::Id("design_blocks.properties")));
        assert_eq!(find("pcbnew.PcbDesignBlockControl.deleteDesignBlock"), Ok(Does::Id("design_blocks.delete")));
        assert_eq!(find("pcbnew.PcbDesignBlockControl.saveBoardAsDesignBlock"), Ok(Does::Id("design_blocks.save_board")));
        assert_eq!(find("pcbnew.PcbDesignBlockControl.updateDesignBlockFromBoard"), Ok(Does::Id("design_blocks.update_from_board")));
        assert_eq!(find("pcbnew.PcbDesignBlockControl.saveSelectionAsDesignBlock"), Ok(Does::Id("design_blocks.save_selection")));
        assert_eq!(find("pcbnew.PcbDesignBlockControl.updateDesignBlockFromSelection"), Ok(Does::Id("design_blocks.update_from_selection")));
        assert_eq!(find("pcbnew.Control.DdAppendBoard"), Ok(Does::Id("file.append_board")));
        assert_eq!(find("eeschema.EditorControl.ddAppendFile"), Ok(Does::Id("file.import_sheet")));
        assert_eq!(find("eeschema.EditorControl.generateBOMExternal"), Ok(Does::Id("tools.bom")));
        assert_eq!(find("eeschema.Simulation.newAnalysisTab"), Ok(Does::Id("sim.edit_analysis")));
        assert_eq!(find("pcbnew.ZoneFiller.zoneFillDirty"), Ok(Does::Run(Command::FillZones)));
        assert_eq!(find("pcbnew.InteractiveRouter.InlineDrag"), Ok(Does::Run(Command::Drag)));
        assert_eq!(find("pcbnew.InteractiveDiffPhaseSkew"), Ok(Does::Run(Command::TuneSkew)));
        assert_eq!(find("pcbnew.InteractiveDrawing.ddPlaceReferenceImage"), Ok(Does::Id("tool.picture")));
        assert_eq!(find("pcbnew.EditorControl.highlightItem"), Ok(Does::Id("view.toggle_net_highlight")));
        assert_eq!(find("pcbnew.InteractiveSelection.SyncSelectionWithNets"), Ok(Does::Id("view.cross_probe")));
        assert_eq!(find("common.Control.quit"), Ok(Does::Id("view.close_tab")));
        assert_eq!(find("common.Interactive.replaceAll"), Ok(Does::Id("edit.replace")));
        assert_eq!(find_all("pcbnew.ModuleEditor.createFootprint"), Ok(Does::Id("library.new_footprint")));
        assert_eq!(find_all("pcbnew.Control.ddImportFootprint"), Ok(Does::Id("library.import_footprint")));
        assert_eq!(find("pcbnew.Plan.requestReplan"), Ok(Does::PlanReplan));
        assert_eq!(choose("common.Control.ddaddLibrary", 5, |_| true), Ok((EditorMode::Symbol, Does::Id("library.add_library"))));

        for (action, id) in [
            ("common.InteractiveSelection.SelectColumns", "table.select_columns"),
            ("common.InteractiveSelection.Rows", "table.select_rows"),
            ("common.InteractiveSelection.SelectTable", "table.select_table"),
            ("common.Control.selectColumns", "table.choose_columns"),
            ("common.Control.expandAll", "tree.expand_all"),
            ("common.Control.collapseAll", "tree.collapse_all"),
            ("pcbnew.FpWizard.showWizards", "wizard.show"),
            ("pcbnew.FpWizard.resetWizardPrms", "wizard.reset"),
            ("pcbnew.FpWizard.exportFpToEditor", "wizard.export"),
            ("pcbnew.ModuleEditor.loadFootprintFromBoard", "footprint.load_from_board"),
            ("pcbnew.EditorControl.collect3DModels", "board.collect_3d_models"),
            ("pcbnew.EditorControl.extract3DModels", "board.extract_3d_models"),
            ("pcbnew.EditorControl.editAssembly", "board.edit_assembly"),
        ] {
            assert_eq!(find_all(action), Ok(Does::Id(id)), "missing action {action}");
        }
        // Routing plan approval/rejection actions are person-only (refused for RunAction, code 3).
        for action in [
            "pcbnew.Plan.accept",
            "pcbnew.Plan.reject",
            "pcbnew.Plan.approveLayer",
            "pcbnew.Plan.rejectLayer",
        ] {
            assert_eq!(refused(action, 6, |_| true).0, 3, "expected refusal for {action}");
        }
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
        // Most are in the three lists of actions, some beside the tool that they are for.
        fn sources(dir: &Path, text: &mut String) {
            for path in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
                if path.is_dir() {
                    sources(&path, text);
                } else if path.extension().is_some_and(|e| e == "cpp") {
                    text.push_str(&String::from_utf8_lossy(&std::fs::read(&path).unwrap()));
                }
            }
        }
        let mut text = String::new();
        ["common", "pcbnew", "eeschema"].iter().for_each(|d| sources(&root.join(d), &mut text));
        for (family, list) in [("common", COMMON), ("common", BOARD_COMMON), ("eeschema", SCHEMATIC), ("pcbnew", BOARD)] {
            for (name, _) in list.iter().filter(|(n, _)| *n != "InteractiveSelection.ClearSelection") {
                assert!(text.contains(&format!("\"{family}.{name}\"")), "{family}.{name}");
            }
        }
        // And none of KiCad's is missing here, but those that only a person may do.
        let of_kicad = regex::Regex::new(r#"\.Name\(\s*"((?:common|pcbnew|eeschema)\.[^"]+)""#).unwrap();
        let known = |n: &str| [EditorMode::Pcb, EditorMode::Schematic, EditorMode::Symbol, EditorMode::Footprint].into_iter().any(|m| does(n, m).is_some())
            || n.strip_prefix("pcbnew.Plan.").is_some_and(|a| PERSONS.contains(&a));
        let names: std::collections::BTreeSet<&str> = of_kicad.captures_iter(&text)
            .map(|c| c.get(1).unwrap().as_str())
            // HOTKEY_STORE::CheckKeyConflicts constructs this temporary action
            // only to translate the Common section name (common/hotkey_store.cpp).
            .filter(|n| *n != "common.Control.Fake")
            .collect();
        let missing: Vec<_> = names.iter().filter(|n| !known(n)).collect();
        eprintln!("{} distinct KiCad actions, {} missing", names.len(), missing.len());
        assert!(names.len() > 900 && missing.is_empty(), "{missing:?}");
    }
}
