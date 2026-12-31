//! Command Palette overlay (`Ctrl+K` / `Ctrl+Shift+P`) with fuzzy subsequence matching
//! and KiCad-compatible hotkey hints.

use gpui::{MouseButton, SharedString, div, prelude::*, px};

use crate::theme::Theme;
use crate::ui::{Icon, UiAction, UiCallback, icon};

/// A single executable command in the Command Palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandEntry {
    pub id: String,
    pub label: String,
    pub category: String,
    pub shortcut: String,
}

impl CommandEntry {
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        category: impl Into<String>,
        shortcut: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            category: category.into(),
            shortcut: shortcut.into(),
        }
    }
}

/// Command Palette open/query/selection state.
#[derive(Debug, Clone)]
pub struct CommandPaletteState {
    pub is_open: bool,
    pub query: String,
    pub selected_index: usize,
    /// When set (e.g. `"sim."` while the SPICE Simulator modal is open), only commands whose
    /// ID starts with this prefix are listed so canvas-editing commands cannot fire behind a modal.
    pub scope_prefix: Option<&'static str>,
    pub commands: Vec<CommandEntry>,
}

impl Default for CommandPaletteState {
    fn default() -> Self {
        Self {
            is_open: false,
            query: String::new(),
            selected_index: 0,
            scope_prefix: None,
            commands: default_commands(),
        }
    }
}

impl CommandPaletteState {
    pub fn open(&mut self) {
        self.is_open = true;
        self.query.clear();
        self.selected_index = 0;
        self.scope_prefix = None;
    }

    pub fn open_scoped(&mut self, prefix: &'static str) {
        self.is_open = true;
        self.query.clear();
        self.selected_index = 0;
        self.scope_prefix = Some(prefix);
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.query.clear();
        self.selected_index = 0;
        self.scope_prefix = None;
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.selected_index = 0;
    }

    pub fn filtered(&self) -> Vec<&CommandEntry> {
        let mut results = filter_commands(&self.query, &self.commands);
        if let Some(prefix) = self.scope_prefix {
            results.retain(|c| c.id.starts_with(prefix));
        }
        results
    }
}

/// Default KiCad command catalog.
pub fn default_commands() -> Vec<CommandEntry> {
    let mut commands = vec![
        CommandEntry::new("file.open", "Open Project, Schematic, Board or Library...", "File", "Ctrl+O"),
        CommandEntry::new("file.save", "Save Document", "File", "Ctrl+S"),
        CommandEntry::new("file.save_as", "Save Document As...", "File", "Ctrl+Shift+S"),
        CommandEntry::new("file.save_copy", "Save a Copy of the Board or Current Sheet As...", "File", ""),
        CommandEntry::new("file.revert", "Revert to Last Version Saved", "File", ""),
        CommandEntry::new("file.upgrade_format", "Upgrade File Format…", "File", ""),
        CommandEntry::new(
            "file.export",
            "Export Gerbers / Drill / BOM / POS / IPC-2581 / DXF / STEP / VRML / GLB",
            "File",
            "",
        ),
        CommandEntry::new("file.print", "Print Board or Schematic", "File", "Ctrl+P"),
        CommandEntry::new("file.export_older", "Export for Older KiCad Version — 10.0 or 9.0", "File", ""),
        CommandEntry::new("file.append_board", "Append Board...", "File", ""),
        CommandEntry::new("file.import_sheet", "Import Sheet...", "File", ""),
        CommandEntry::new("sheet.draw_from_file", "Draw Sheet from File... — Copy Schematic File into Project as Hierarchical Sheet", "Place", ""),
        CommandEntry::new("file.export_cmp", "Export Footprint Association (.cmp) File...", "Export", ""),
        CommandEntry::new(
            "file.import_fp_assignments",
            "Import Footprint Assignments (.cmp)...",
            "File",
            "",
        ),
        CommandEntry::new("file.export_rpt", "Export Footprint Report (.rpt)...", "Export", ""),
        CommandEntry::new("inspect.footprint_associations", "Show Footprint Associations", "Inspect", ""),
        CommandEntry::new("inspect.diff_footprint", "Compare Footprint with Library", "Inspect", ""),
        CommandEntry::new("inspect.diff_symbol", "Compare Symbol with Library", "Inspect", ""),
        CommandEntry::new("inspect.check_symbol", "Symbol Checker", "Inspect", ""),
        CommandEntry::new("library.check_footprint", "Footprint Checker", "Inspect", ""),
        CommandEntry::new("library.show_footprint_users", "Show Footprint Users", "Inspect", ""),
        CommandEntry::new("library.symbol_fields_table", "Library Symbol Fields", "Library", ""),
        CommandEntry::new("library.related_symbol_fields_table", "Related Symbol Fields", "Library", ""),
        CommandEntry::new("library.footprint_fields_table", "Library Footprint Fields", "Library", ""),
        CommandEntry::new("inspect.compare_board_with_file", "Compare Board with File...", "Inspect", ""),
        CommandEntry::new("inspect.compare_schematic_with_file", "Compare Schematic with File...", "Inspect", ""),
        CommandEntry::new("inspect.compare_library_with_file", "Compare Symbol Library with File...", "Inspect", ""),
        CommandEntry::new("inspect.compare_footprint_library_with_file", "Compare Footprint Library with File...", "Inspect", ""),
        CommandEntry::new("inspect.compare_with_history", "Compare with History...", "Inspect", ""),
        CommandEntry::new("file.rescue_autosave", "Rescue Autosave...", "File", ""),
        CommandEntry::new("view.version_control", "Version Control", "View", ""),
        CommandEntry::new("view.search", "Search", "View", "Ctrl+G"),
        CommandEntry::new("help.bus_syntax", "Bus & Text Syntax Help", "Help", ""),
        CommandEntry::new("help.list_hotkeys", "List Hotkeys...", "Help", "Ctrl+F1"),
        CommandEntry::new("help.about", "About Backplane-eCAD", "Help", ""),
        CommandEntry::new("help.getting_started", "Getting Started with KiCad", "Help", ""),
        CommandEntry::new("help.manual", "Manual of This Editor", "Help", ""),
        CommandEntry::new("help.get_involved", "Get Involved with KiCad", "Help", ""),
        CommandEntry::new("help.donate", "Donate to KiCad", "Help", ""),
        CommandEntry::new("help.report_bug", "Report a Bug in Backplane-eCAD", "Help", ""),
        CommandEntry::new("file.export_footprints", "Export Footprints...", "Export", ""),
        CommandEntry::new("file.export_symbols", "Export Symbols to Library...", "Export", ""),
        CommandEntry::new("file.export_drawing_to_clipboard", "Export Drawing to Clipboard", "Export", ""),
        CommandEntry::new("file.import_foreign", "Import Non-KiCad Project, Board or Schematic", "File", ""),
        CommandEntry::new("file.import_graphics", "Import Graphics — DXF or SVG", "File", "Ctrl+Shift+F"),
        CommandEntry::new("file.export_gerbers", "Export Gerbers (RS-274X)", "Export", ""),
        CommandEntry::new("file.export_drill", "Export Excellon Drill", "Export", ""),
        CommandEntry::new("file.export_bom", "Export BOM (.csv)", "Export", ""),
        CommandEntry::new("file.export_bom_legacy", "Export BOM (Legacy Semicolon CSV)", "Export", ""),
        CommandEntry::new("file.export_pos", "Export Component Position (.pos)", "Export", ""),
        CommandEntry::new("file.export_ipc2581", "Export IPC-2581 (.xml)", "Export", ""),
        CommandEntry::new("file.export_ipcd356", "Export IPC-D-356 Netlist (.d356)", "Export", ""),
        CommandEntry::new("file.export_gencad", "Export GenCAD (.cad)", "Export", ""),
        CommandEntry::new("file.export_odb", "Export ODB++ (.zip)", "Export", ""),
        CommandEntry::new("file.export_hyperlynx", "Export HyperLynx (.hyp)", "Export", ""),
        CommandEntry::new("file.export_specctra_dsn", "Export Specctra DSN (.dsn)", "Export", ""),
        CommandEntry::new("file.import_specctra_ses", "Import Specctra Session (.ses)...", "File", ""),
        CommandEntry::new("file.import_netlist", "Import Netlist (.net)...", "File", ""),
        CommandEntry::new("file.export_dxf", "Export DXF Drawing (.dxf)", "Export", ""),
        CommandEntry::new("file.export_stats", "Export Board Statistics (.json)", "Export", ""),
        CommandEntry::new("file.export_stackup", "Export Layer Stackup (.csv)", "Export", ""),
        CommandEntry::new("file.export_netlist", "Export Schematic Netlist (.net)", "Export", ""),
        CommandEntry::new("file.export_step", "Export STEP 3D Model", "Export", ""),
        CommandEntry::new("file.export_vrml", "Export VRML 3D Model (.wrl)", "Export", ""),
        CommandEntry::new("file.export_glb", "Export glTF Binary 3D (.glb)", "Export", ""),
        CommandEntry::new("file.export_brep", "Export OpenCascade BREP (.brep)", "Export", ""),
        CommandEntry::new("file.export_stl", "Export STL 3D Mesh (.stl)", "Export", ""),
        CommandEntry::new("file.export_ply", "Export PLY 3D Mesh (.ply)", "Export", ""),
        CommandEntry::new("file.export_xao", "Export OpenCascade XAO (.xao)", "Export", ""),
        CommandEntry::new("file.export_idf", "Export IDFv3 Mechanical CAD (.emn)", "Export", ""),
        CommandEntry::new("edit.undo", "Undo", "Edit", "Ctrl+Z"),
        CommandEntry::new("edit.redo", "Redo", "Edit", "Ctrl+Shift+Z"),
        CommandEntry::new("view.fit", "Zoom to Fit Board / Sheet", "View", "Home"),
        CommandEntry::new("view.split_right", "Split Right", "View", "Ctrl+\\"),
        CommandEntry::new("view.split_down", "Split Down", "View", "Ctrl+Shift+\\"),
        CommandEntry::new("view.schematic_beside", "Show Schematic Beside", "View", ""),
        CommandEntry::new("view.board_beside", "Show Board Beside", "View", ""),
        CommandEntry::new("view.3d_beside", "Show 3D View Beside", "View", ""),
        CommandEntry::new("view.new_window", "Open in New Window", "View", "Ctrl+Alt+N"),
        CommandEntry::new("view.schematic_window", "Show Schematic in New Window", "View", ""),
        CommandEntry::new("view.board_window", "Show Board in New Window", "View", ""),
        CommandEntry::new("view.3d_window", "Show 3D View in New Window", "View", ""),
        CommandEntry::new("view.close_pane", "Close Pane", "View", "Ctrl+Shift+W"),
        CommandEntry::new("view.next_pane", "Next Pane", "View", "F6"),
        CommandEntry::new("view.next_tab", "Next Tab", "View", "Ctrl+Tab"),
        CommandEntry::new("view.previous_tab", "Previous Tab", "View", "Ctrl+Shift+Tab"),
        CommandEntry::new("view.close_tab", "Close Tab", "View", "Ctrl+W"),
        CommandEntry::new("view.3d", "Open 3D Viewer (SexyRendr)", "View", "Alt+3"),
        CommandEntry::new("view.nets", "Net Inspector", "View", ""),
        CommandEntry::new("view.net_navigator", "Net Navigator", "View", ""),
        CommandEntry::new("view.find_net", "Find in Net Navigator", "View", ""),
        CommandEntry::new("view.next_net_item", "Next Net Item", "View", "Tab"),
        CommandEntry::new("view.previous_net_item", "Previous Net Item", "View", "Shift+Tab"),
        CommandEntry::new("view.plan", "Routing Plan", "View", ""),
        CommandEntry::new("view.plan_view", "Routing Plan View", "View", "Ctrl+Shift+R"),
        CommandEntry::new("plan.corridor", "Draw Plan Corridor", "Route", "Ctrl+Shift+B"),
        CommandEntry::new("plan.plane", "Draw Plan Plane Region", "Route", "Ctrl+Shift+N"),
        CommandEntry::new("plan.accept", "Accept Picked Plan Items", "Route", ""),
        CommandEntry::new("plan.reject", "Reject Picked Plan Items", "Route", ""),
        CommandEntry::new("plan.move_to_layer", "Move Picked Plan Items to Layer...", "Route", ""),
        CommandEntry::new("plan.approve_layer", "Approve Plan on Active Layer", "Route", ""),
        CommandEntry::new("plan.reject_layer", "Reject Plan on Active Layer", "Route", ""),
        CommandEntry::new("view.units", "Toggle Units (mm / mil or in)", "View", "Ctrl+U"),
        CommandEntry::new("view.grid_style", "Toggle Grid Style (Dots / Lines)", "View", ""),
        CommandEntry::new("view.high_contrast", "Toggle High Contrast Mode", "View", ""),
        CommandEntry::new("view.high_contrast_cycle", "Cycle High Contrast Mode (Normal / Dimmed / Hidden)", "View", "H"),
        CommandEntry::new("view.flip_board", "Flip Board View", "View", ""),
        CommandEntry::new("view.toggle_cursor", "Always Show Crosshairs", "View", ""),
        CommandEntry::new("view.cursor_small", "Small Crosshairs", "View", ""),
        CommandEntry::new("view.cursor_full", "Full-Window Crosshairs", "View", ""),
        CommandEntry::new("view.cursor_45", "45 Degree Crosshairs", "View", ""),
        CommandEntry::new("view.imperial_units", "Switch Units to Inches", "View", ""),
        CommandEntry::new("view.grid_fast_1", "Switch to Fast Grid 1", "View", ""),
        CommandEntry::new("view.grid_fast_2", "Switch to Fast Grid 2", "View", ""),
        CommandEntry::new("view.grid_fast_cycle", "Cycle Fast Grid", "View", ""),
        CommandEntry::new("view.grid_overrides", "Toggle Grid Overrides", "View", "Ctrl+Shift+G"),
        CommandEntry::new("view.smart_guides", "Toggle Smart Guides", "View", "Shift+G"),
        CommandEntry::new("tool.place_sub_grid", "Place Local Sub-Grid", "Draw", ""),
        CommandEntry::new("view.snap_active_layer", "Snap to Objects on Active Layer Only", "View", ""),
        CommandEntry::new("view.snap_all_layers", "Snap to Objects on All Layers", "View", ""),
        CommandEntry::new("view.snap_toggle", "Toggle Magnetic Snap (Active / All Layers)", "View", "Shift+S"),
        CommandEntry::new("view.polar_coords", "Toggle Polar Coordinates", "View", ""),
        CommandEntry::new("view.zoom_center", "Center on Cursor", "View", "F4"),
        CommandEntry::new("view.zoom_area", "Zoom to Selection Area", "View", "Ctrl+F5"),
        CommandEntry::new("view.undo_zoom", "Undo Last Zoom", "View", ""),
        CommandEntry::new("view.redo_zoom", "Redo Last Zoom", "View", ""),
        CommandEntry::new("view.sketch_tracks", "Sketch Tracks (Outline Mode)", "View", "K"),
        CommandEntry::new("view.sketch_vias", "Sketch Vias (Outline Mode)", "View", ""),
        CommandEntry::new("view.sketch_pads", "Sketch Pads (Outline Mode)", "View", ""),
        CommandEntry::new("view.sketch_graphics", "Sketch Graphic Items (Outline Mode)", "View", ""),
        CommandEntry::new("view.sketch_text", "Sketch Text Items (Line Mode)", "View", ""),
        CommandEntry::new("view.layer_alpha_inc", "Increase Active Layer Opacity", "View", "}"),
        CommandEntry::new("view.layer_alpha_dec", "Decrease Active Layer Opacity", "View", "{"),
        CommandEntry::new("view.hidden_pins", "Show or Hide Hidden Pins", "View", ""),
        CommandEntry::new("edit.first_key", "First Hotkey Selects Tool — On or Off", "Edit", ""),
        CommandEntry::new("view.pin_icons", "Show or Hide Pin Alternate Icons", "View", ""),
        CommandEntry::new("view.hidden_fields", "Show or Hide Hidden Fields", "View", ""),
        CommandEntry::new("view.directive_labels", "Show or Hide Directive Labels", "View", ""),
        CommandEntry::new("view.ratsnest_curved", "Toggle Curved Ratsnest Lines", "View", ""),
        CommandEntry::new("view.ratsnest_mode_cycle", "Cycle Ratsnest Mode (All / Visible / Off)", "View", ""),
        CommandEntry::new("view.local_ratsnest", "Toggle Local Ratsnest (Selected Items)", "View", ""),
        CommandEntry::new("view.hide_net", "Hide Net in Ratsnest", "View", ""),
        CommandEntry::new("view.show_net", "Show Net in Ratsnest", "View", ""),
        CommandEntry::new("view.show_all_nets", "Show All Nets in Ratsnest", "View", ""),
        CommandEntry::new("view.hide_other_nets", "Hide All Other Nets in Ratsnest", "View", ""),
        CommandEntry::new("view.net_color_mode", "Cycle Net Color Mode (All / Ratsnest / Off)", "View", ""),
        CommandEntry::new("view.zone_filled", "Draw Zone Fills", "View", ""),
        CommandEntry::new("view.zone_outlines", "Draw Zone Outlines", "View", ""),
        CommandEntry::new("view.zone_fractured", "Draw Zone Fill Fracture Borders", "View", ""),
        CommandEntry::new("view.zone_triangulated", "Draw Zone Fill Triangulation", "View", ""),
        CommandEntry::new("view.zone_toggle", "Toggle Zone Display", "View", ""),
        CommandEntry::new("view.edit_grids", "Edit Grids...", "View", ""),
        CommandEntry::new("view.toggle_bounding_boxes", "Toggle Bounding Boxes", "View", ""),
        CommandEntry::new("view.show_erc_errors", "Toggle ERC Errors", "View", ""),
        CommandEntry::new("view.show_erc_warnings", "Toggle ERC Warnings", "View", ""),
        CommandEntry::new("view.show_erc_exclusions", "Toggle ERC Exclusions", "View", ""),
        CommandEntry::new("edit.annotate_automatically", "Annotate Automatically (Schematic)", "Edit", ""),
        CommandEntry::new("view.cursor_click", "Click at Cursor", "View", "Enter"),
        CommandEntry::new("view.cursor_dbl_click", "Double-Click at Cursor", "View", "End"),
        CommandEntry::new("view.show_datasheet", "Show Datasheet", "View", "D"),
        CommandEntry::new("view.clear_local_ratsnest", "Clear Local Ratsnest", "View", ""),
        CommandEntry::new("view.update_local_ratsnest", "Update Local Ratsnest", "View", ""),
        CommandEntry::new("team.checkin", "Check In Team Library…", "Tools", ""),
        CommandEntry::new("team.update", "Update Team Library…", "Tools", ""),
        CommandEntry::new("team.partcheckin", "Check In Team Part…", "Tools", ""),
        CommandEntry::new("team.revise", "Revise Team Part…", "Tools", ""),
        CommandEntry::new("team.cancel", "Cancel Team Part Revision…", "Tools", ""),
        CommandEntry::new("team.unlock", "Release Team Part Claim…", "Tools", ""),
        CommandEntry::new("team.release", "Release Team Part…", "Tools", ""),
        CommandEntry::new("team.transition", "Change Team Part Lifecycle State…", "Tools", ""),
        CommandEntry::new("team.history", "Team Part Revision History…", "Tools", ""),
        CommandEntry::new("sch.remote_symbols", "Remote Symbols…", "Tools", ""),
        CommandEntry::new("team.assign", "Assign Workspace Part…", "Tools", ""),
        CommandEntry::new("team.upgrade", "Upgrade Team Library Format…", "Tools", ""),
        CommandEntry::new("api.reload", "Refresh Plugins", "Tools", ""),
        CommandEntry::new("api.folder", "Show Plugin Folder", "Tools", ""),
        CommandEntry::new("file.embed_add", "Embed File…", "File", ""),
        CommandEntry::new("file.embed_extract", "Extract Embedded File…", "File", ""),
        CommandEntry::new("file.embed_remove", "Remove Embedded File…", "File", ""),
        CommandEntry::new("sch.rescue_symbols", "Rescue Symbols…", "Schematic", ""),
        CommandEntry::new("sch.remap_symbols", "Remap Symbols…", "Schematic", ""),
        CommandEntry::new("sch.change_sheet", "Change Sheet…", "Schematic", ""),
        CommandEntry::new("sch.net_chain_create", "Create Net Chain…", "Edit", ""),
        CommandEntry::new("sch.net_chain_between", "Create Net Chain Between Pins…", "Edit", ""),
        CommandEntry::new("sch.net_chain_rename", "Name Net Chain…", "Edit", ""),
        CommandEntry::new("sch.net_chain_remove", "Remove from Net Chain…", "Edit", ""),
        CommandEntry::new("sch.net_chain_replace", "Replace Terminal Pin…", "Edit", ""),
        CommandEntry::new("view.highlight_net_chain", "Highlight Net Chain", "View", ""),
        CommandEntry::new("view.clear_highlight", "Clear Net Highlight", "View", ""),
        CommandEntry::new("view.update_net_highlighting", "Update Net Highlighting", "View", ""),
        CommandEntry::new("view.mark_sim_exclusions", "Mark Items Excluded from Simulation", "View", ""),
        CommandEntry::new("view.show_op_voltages", "Show Operating Point Voltages", "View", ""),
        CommandEntry::new("view.show_op_currents", "Show Operating Point Currents", "View", ""),
        CommandEntry::new("view.rehatch_shapes", "Rehatch Shapes", "View", ""),
        CommandEntry::new("edit.symbol_in_editor", "Edit Symbol in Symbol Editor", "Edit", "Ctrl+E"),
        CommandEntry::new("edit.footprint_in_editor", "Edit Footprint in Footprint Editor", "Edit", "Ctrl+E"),
        CommandEntry::new("edit.lib_symbol", "Edit Library Symbol...", "Edit", "Ctrl+Shift+E"),
        CommandEntry::new("edit.lib_footprint", "Edit Library Footprint...", "Edit", "Ctrl+Shift+E"),
        CommandEntry::new("view.toggle_net_highlight", "Toggle Net Highlight", "View", "Alt+`"),
        CommandEntry::new("view.toggle_last_net_highlight", "Toggle Last Net Highlight", "View", ""),
        CommandEntry::new("mode.project", "Switch to Project Manager", "Mode", "Alt+0"),
        CommandEntry::new("mode.schematic", "Switch to Schematic Editor", "Mode", "Alt+1"),
        CommandEntry::new("mode.pcb", "Switch to PCB Editor", "Mode", "Alt+2"),
        CommandEntry::new("mode.symbol", "Switch to Symbol Editor", "Mode", "Alt+4"),
        CommandEntry::new("mode.footprint", "Switch to Footprint Editor", "Mode", "Alt+5"),
        CommandEntry::new("tool.select", "Select Tool", "Tool", "Esc"),
        CommandEntry::new("tool.move", "Move Selection", "Tool", "M"),
        CommandEntry::new("tool.drag", "Drag Selection", "Tool", "D"),
        CommandEntry::new("tool.drag_free", "Drag Free Angle", "Tool", "G"),
        CommandEntry::new("tool.rotate", "Rotate Selection", "Tool", "R"),
        CommandEntry::new("tool.rotate_freely", "Rotate Interactively (Board)", "Tool", if cfg!(target_os = "macos") { "Alt+R" } else { "Ctrl+R" }),
        CommandEntry::new("tool.flip", "Flip to Other Side", "Tool", "F"),
        CommandEntry::new("tool.delete", "Delete Selection", "Tool", "Del"),
        CommandEntry::new("tool.place", "Place Symbol / Footprint", "Tool", "A"),
        CommandEntry::new("tool.wire", "Draw Wire", "Tool", "W"),
        CommandEntry::new("tool.bus", "Draw Bus", "Tool", "B"),
        CommandEntry::new("tool.label", "Place Local Net Label", "Tool", "L"),
        CommandEntry::new("tool.global_label", "Place Global Label", "Tool", "Ctrl+L"),
        CommandEntry::new("tool.hier_label", "Place Hierarchical Label", "Tool", "H"),
        CommandEntry::new("tool.class_flag", "Place Net Class Flag", "Tool", ""),
        CommandEntry::new("tool.sheet", "Draw Hierarchical Sheet", "Tool", "S"),
        CommandEntry::new("tool.sheet_pin", "Place Sheet Pin", "Tool", ""),
        CommandEntry::new("tool.sheet_pins", "Place All Missing Sheet Pins", "Tool", ""),
        CommandEntry::new("edit.clean_sheet_pins", "Clean Up Sheet Pins", "Edit", ""),
        CommandEntry::new("edit.sync_sheet_pins", "Sync Sheet Pins", "Edit", ""),
        CommandEntry::new("edit.net_class", "Assign Net Class", "Edit", ""),
        CommandEntry::new("tool.next_unit", "Place Next Symbol Unit", "Tool", ""),
        CommandEntry::new("tool.bus_entry", "Place Wire to Bus Entry", "Tool", "Z"),
        CommandEntry::new("tool.unfold_bus", "Unfold Net from Bus", "Tool", "C"),
        CommandEntry::new("tool.route", "Route Track", "Tool", "X"),
        CommandEntry::new("tool.route_pair", "Route Differential Pair", "Tool", "6"),
        CommandEntry::new("tool.tune_length", "Tune Track Length", "Tool", "7"),
        CommandEntry::new("tool.tune_pair", "Tune Differential Pair Length", "Tool", "8"),
        CommandEntry::new("tool.tune_skew", "Tune Differential Pair Skew", "Tool", "9"),
        CommandEntry::new("tool.via", "Place Via", "Tool", "Ctrl+Shift+X"),
        CommandEntry::new("tool.zone", "Add Filled Zone", "Tool", "Shift+Z"),
        CommandEntry::new("tool.copper_thieving_zone", "Draw Copper Thieving Zone", "Tool", ""),
        CommandEntry::new("tool.rule_area", "Add Rule Area (Keepout)", "Tool", "Ctrl+Shift+K"),
        CommandEntry::new("tool.fill_zones", "Fill All Zones", "Tool", "B"),
        CommandEntry::new("tool.graphic", "Draw Line / Rectangle / Circle / Arc / Polygon", "Tool", "Ctrl+Shift+L"),
        CommandEntry::new("tool.text", "Place Text", "Tool", "Ctrl+Shift+T"),
        CommandEntry::new("tool.text_box", "Draw Text Box", "Tool", ""),
        CommandEntry::new("tool.table", "Draw Table", "Tool", ""),
        CommandEntry::new("tool.picture", "Place Picture (Reference Image) from a File", "Tool", ""),
        CommandEntry::new("edit.convert_image_to_outlines", "Convert Image to Outlines...", "Edit", ""),
        CommandEntry::new("tool.drill_chart", "Add Drill Chart (Table of Hole Sizes) to the Board", "Tool", ""),
        CommandEntry::new("tool.stackup_table", "Add Stackup Table (Layers and Materials) to the Board", "Tool", ""),
        CommandEntry::new("tool.characteristics_table", "Add Board Characteristics Table", "Tool", ""),
        CommandEntry::new("board_structure.editFeature", "Edit Board Structure Feature", "Board Structure", ""),
        CommandEntry::new("board_structure.drawBoundary", "Draw Structure Boundary", "Board Structure", ""),
        CommandEntry::new("board_structure.assignStack", "Assign Structure Stack", "Board Structure", ""),
        CommandEntry::new("board_structure.editBoundary", "Edit Structure Boundary", "Board Structure", ""),
        CommandEntry::new("board_structure.drawRegion", "Draw Stackup Region", "Board Structure", ""),
        CommandEntry::new("board_structure.drawRigidRegion", "Draw Rigid Region", "Board Structure", ""),
        CommandEntry::new("board_structure.drawFlexRegion", "Draw Flex Region", "Board Structure", ""),
        CommandEntry::new("board_structure.drawBend", "Draw Bend Axis", "Board Structure", ""),
        CommandEntry::new("board_structure.drawStiffener", "Draw Stiffener", "Board Structure", ""),
        CommandEntry::new("tool.microwave_gap", "Create Microwave Gap of Specified Length...", "Tool", ""),
        CommandEntry::new("tool.microwave_stub", "Create Microwave Stub of Specified Length...", "Tool", ""),
        CommandEntry::new("tool.microwave_stub_arc", "Create Microwave Arc Stub of Specified Length...", "Tool", ""),
        CommandEntry::new("tool.microwave_inductor", "Create Microwave Inductor (S-Shape)...", "Tool", ""),
        CommandEntry::new("tool.microwave_polygon", "Create Microwave Polynomial Shape...", "Tool", ""),
        CommandEntry::new("tool.drill_map", "Add Drill Map (Symbols at the Holes) to the Board", "Tool", ""),
        CommandEntry::new("tool.drill_groups", "Drill Groups...", "Tool", ""),
        CommandEntry::new("library.prev_unit", "Previous Symbol Unit", "Library", ""),
        CommandEntry::new("library.next_unit", "Next Symbol Unit", "Library", ""),
        CommandEntry::new("library.prev_part", "Previous Library Symbol / Footprint", "Library", ""),
        CommandEntry::new("library.next_part", "Next Library Symbol / Footprint", "Library", ""),
        CommandEntry::new("edit.convert_stacked_pins", "Convert Stacked Pins", "Library", ""),
        CommandEntry::new("edit.explode_stacked_pin", "Explode Stacked Pin", "Library", ""),
        CommandEntry::new("library.flatten_symbol", "Flatten Derived Symbol", "Library", ""),
        CommandEntry::new("library.push_pin_length", "Push Pin Length to All Pins", "Library", ""),
        CommandEntry::new("library.push_pin_name_size", "Push Pin Name Size to All Pins", "Library", ""),
        CommandEntry::new("library.push_pin_num_size", "Push Pin Number Size to All Pins", "Library", ""),
        CommandEntry::new("library.repair_footprint", "Repair Footprint", "Library", ""),
        CommandEntry::new(
            "library.duplicate_increment_pads",
            "Duplicate and Increment Pad Numbers",
            "Library",
            "",
        ),
        CommandEntry::new("library.export_symbol_svg", "Export Symbol as SVG...", "Library", ""),
        CommandEntry::new("library.export_symbol_view", "Export Symbol View as PNG...", "Library", ""),
        CommandEntry::new("library.add_symbol_to_schematic", "Add Symbol to Schematic", "Library", ""),
        CommandEntry::new("library.insert_footprint_to_board", "Insert Footprint into PCB", "Library", ""),
        CommandEntry::new("library.save_library_as", "Save Library As...", "Library", ""),
        CommandEntry::new("library.save_library_as_packed", "Save Library As Packed...", "Library", ""),
        CommandEntry::new("library.save_library_as_unpacked", "Save Library As Unpacked...", "Library", ""),
        CommandEntry::new("library.save_symbol_as", "Save Symbol As...", "Library", ""),
        CommandEntry::new("library.save_symbol_copy_as", "Save Symbol Copy As...", "Library", ""),
        CommandEntry::new("library.update_symbol_fields", "Update Symbol Fields...", "Library", ""),
        CommandEntry::new("library.edit_symbol_pin_maps", "Edit Symbol Pin Maps...", "Library", ""),
        CommandEntry::new("library.open_directory", "Open in File Explorer...", "Library", ""),
        CommandEntry::new("library.new_library", "New Library...", "Library", ""),
        CommandEntry::new("library.add_library", "Add Library...", "Library", ""),
        CommandEntry::new("library.pin_library", "Pin Library", "Library", ""),
        CommandEntry::new("library.unpin_library", "Unpin Library", "Library", ""),
        CommandEntry::new("library.open_with_text_editor", "Edit in a Text Editor...", "Library", ""),
        CommandEntry::new("tools.manage_symbol_libraries", "Manage Symbol Libraries...", "Tools", ""),
        CommandEntry::new("tools.manage_footprint_libraries", "Manage Footprint Libraries...", "Tools", ""),
        CommandEntry::new("tools.manage_design_block_libraries", "Manage Design Block Libraries...", "Tools", ""),
        CommandEntry::new("view.design_blocks", "Design Blocks", "View", ""),
        CommandEntry::new("design_blocks.properties", "Design Block Properties...", "Library", ""),
        CommandEntry::new("design_blocks.delete", "Delete Design Block...", "Library", ""),
        CommandEntry::new("design_blocks.place", "Place Design Block", "Place", ""),
        CommandEntry::new("design_blocks.place_as_sheet", "Place Design Block as Sheet", "Place", ""),
        CommandEntry::new("design_blocks.save_sheet", "Save Sheet as Design Block...", "Library", ""),
        CommandEntry::new("design_blocks.update_from_sheet", "Update Design Block from Sheet...", "Library", ""),
        CommandEntry::new("design_blocks.save_board", "Save Board as Design Block...", "Library", ""),
        CommandEntry::new("design_blocks.update_from_board", "Update Design Block from Board...", "Library", ""),
        CommandEntry::new("design_blocks.save_selection", "Save Selection as Design Block...", "Library", ""),
        CommandEntry::new("design_blocks.update_from_selection", "Update Design Block from Selection...", "Library", ""),
        CommandEntry::new("design_blocks.place_linked", "Place Linked Design Block", "Place", ""),
        CommandEntry::new("design_blocks.save_to_linked", "Save to Linked Design Block...", "Library", ""),
        CommandEntry::new("design_blocks.apply_layout", "Apply Design Block Layout", "Edit", ""),
        CommandEntry::new("tools.configure_paths", "Configure Paths...", "Tools", ""),
        CommandEntry::new("library.explode_pad", "Explode Pad into Graphic Shapes", "Library", ""),
        CommandEntry::new("library.recombine_pad", "Recombine Pad from Graphic Shapes", "Library", ""),
        CommandEntry::new(
            "library.export_footprint_svg",
            "Export Footprint as SVG...",
            "Library",
            "",
        ),
        CommandEntry::new("library.next_symbol_tab", "Next Symbol Tab", "Library", ""),
        CommandEntry::new("library.prev_symbol_tab", "Previous Symbol Tab", "Library", ""),
        CommandEntry::new("library.close_symbol_tab", "Close Symbol Tab", "Library", ""),
        CommandEntry::new("library.next_footprint_tab", "Next Footprint Tab", "Library", ""),
        CommandEntry::new("library.prev_footprint_tab", "Previous Footprint Tab", "Library", ""),
        CommandEntry::new("library.close_footprint_tab", "Close Footprint Tab", "Library", ""),
        CommandEntry::new("library.export_symbol", "Export Symbol...", "Library", ""),
        CommandEntry::new("library.import_symbol", "Import Symbol...", "Library", ""),
        CommandEntry::new("library.export_footprint", "Export Footprint...", "Library", ""),
        CommandEntry::new("library.import_footprint", "Import Footprint...", "Library", ""),
        CommandEntry::new("library.toggle_pin_numbers", "Show Pin Numbers", "Library", ""),
        CommandEntry::new("library.toggle_hidden_pins", "Show Hidden Pins", "Library", ""),
        CommandEntry::new("library.toggle_hidden_fields", "Show Hidden Fields", "Library", ""),
        CommandEntry::new("library.toggle_electrical_types", "Show Pin Electrical Types", "Library", ""),
        CommandEntry::new("library.toggle_pin_alt_icons", "Show Pin Alternate Icons (Symbol)", "Library", ""),
        CommandEntry::new("library.toggle_synced_pins_mode", "Synchronized Pins Mode (Symbol)", "Library", ""),
        CommandEntry::new("library.toggle_library_tree", "Toggle Library Tree (Symbol)", "Library", ""),
        CommandEntry::new("library.hide_library_tree", "Hide Library Tree (Symbol)", "Library", ""),
        CommandEntry::new("library.focus_tree_search", "Focus Library Tree Search Field (Symbol)", "Library", "Ctrl+L"),
        CommandEntry::new("library.toggle_pad_numbers", "Show Pad Numbers (Footprint)", "Library", ""),
        CommandEntry::new("library.toggle_pad_display_mode", "Toggle Pad Outline Mode (Footprint)", "Library", ""),
        CommandEntry::new("library.toggle_graphic_outlines", "Toggle Graphic Outlines (Footprint)", "Library", ""),
        CommandEntry::new("library.toggle_text_outlines", "Toggle Text Outlines (Footprint)", "Library", ""),
        CommandEntry::new("library.toggle_fp_auto_zoom", "Automatic Zoom on Footprint Change", "Library", ""),
        CommandEntry::new("library.footprint_place_anchor", "Place Footprint Anchor", "Library", ""),
        CommandEntry::new("library.new_symbol", "New Symbol", "Library", ""),
        CommandEntry::new("library.duplicate_symbol", "Duplicate Symbol", "Library", ""),
        CommandEntry::new("library.derive_symbol", "Derive from Existing Symbol", "Library", ""),
        CommandEntry::new("library.rename_symbol", "Rename Symbol", "Library", ""),
        CommandEntry::new("library.delete_symbol", "Delete Symbol", "Library", ""),
        CommandEntry::new("library.edit_part", "Edit Active Symbol / Footprint", "Library", ""),
        CommandEntry::new("library.footprint_properties", "Footprint Properties", "Library", ""),
        CommandEntry::new("library.copy_symbol", "Copy Symbol", "Library", ""),
        CommandEntry::new("library.cut_symbol", "Cut Symbol", "Library", ""),
        CommandEntry::new("library.paste_symbol", "Paste Symbol", "Library", ""),
        CommandEntry::new("library.symbol_draw_lines", "Draw Symbol Lines", "Library", ""),
        CommandEntry::new("library.symbol_draw_polygon", "Draw Symbol Polygon", "Library", ""),
        CommandEntry::new("library.symbol_place_pin", "Add Symbol Pin", "Library", ""),
        CommandEntry::new("library.symbol_place_text", "Add Symbol Text", "Library", ""),
        CommandEntry::new("library.symbol_draw_text_box", "Draw a Text Box", "Library", ""),
        CommandEntry::new("library.symbol_place_anchor", "Set Symbol Anchor", "Library", ""),
        CommandEntry::new("library.pin_table", "Pin Table", "Library", ""),
        CommandEntry::new("library.new_footprint", "New Footprint...", "Library", "Ctrl+N"),
        CommandEntry::new("library.duplicate_footprint", "Duplicate Footprint", "Library", ""),
        CommandEntry::new("library.rename_footprint", "Rename Footprint...", "Library", ""),
        CommandEntry::new("library.delete_footprint", "Delete Footprint...", "Library", ""),
        CommandEntry::new("library.copy_footprint", "Copy Footprint", "Library", ""),
        CommandEntry::new("library.cut_footprint", "Cut Footprint", "Library", ""),
        CommandEntry::new("library.paste_footprint", "Paste Footprint", "Library", ""),
        CommandEntry::new("library.pad_table", "Pad Table", "Library", ""),
        CommandEntry::new("library.renumber_pads", "Renumber Pads", "Library", ""),
        CommandEntry::new("library.place_pad", "Add Pad", "Library", ""),
        CommandEntry::new("library.place_tht_pad", "Add Through-Hole Pad", "Library", ""),
        CommandEntry::new("library.place_smd_pad", "Add Surface Mount Pad", "Library", ""),
        CommandEntry::new("library.place_npth_pad", "Add Unplated Hole (NPTH Pad)", "Library", ""),
        CommandEntry::new("library.place_paste_pad", "Add Paste Aperture Pad", "Library", ""),
        CommandEntry::new("tool.point", "Place Point (Snap Mark) on the Board", "Tool", ""),
        CommandEntry::new("tool.barcode", "Add Barcode or QR Code to the Board", "Tool", ""),
        CommandEntry::new("tool.duplicate", "Duplicate Selection", "Tool", "Ctrl+D"),
        CommandEntry::new("tool.dimension", "Add Dimension: Aligned / Orthogonal / Radial / Leader / Centre Mark", "Tool", "Ctrl+Shift+H"),
        CommandEntry::new("tool.measure", "Measure Distance", "Tool", "Ctrl+Shift+M"),
        CommandEntry::new("edit.mirror_across", "Mirror Horizontally — Same Side of the Board", "Edit", ""),
        CommandEntry::new("edit.autoplace_offboard", "Autoplace Offboard Footprints", "Edit", ""),
        CommandEntry::new("edit.autoplace_selected", "Autoplace Selected Footprints", "Edit", ""),
        CommandEntry::new("edit.mirror_about", "Mirror Interactive — About a Line You Draw", "Edit", ""),
        CommandEntry::new("edit.mirror_down", "Mirror Vertically — Same Side of the Board", "Edit", ""),
        CommandEntry::new("tool.mirror_vertical", "Mirror Top to Bottom (Schematic)", "Tool", "Y"),
        CommandEntry::new("tool.posture", "Switch Posture — Bend the Other Way While Drawing", "Tool", "/"),
        CommandEntry::new("tool.lines_next", "Next Line Mode", "Tool", "Shift+Space"),
        CommandEntry::new("tool.lines_free", "Line Mode: Any Angle", "Tool", ""),
        CommandEntry::new("tool.lines_right", "Line Mode: 90° — Across, Up and Down", "Tool", ""),
        CommandEntry::new("tool.lines_eighth", "Line Mode: 45° — With Diagonals", "Tool", ""),
        CommandEntry::new("tool.arc_center", "Draw Arc: Center, Start, End", "Tool", ""),
        CommandEntry::new("tool.arc_ends_middle", "Draw Arc: Start, End, Midpoint", "Tool", ""),
        CommandEntry::new("tool.arc_ends_center", "Draw Arc: Start, End, Center", "Tool", ""),
        CommandEntry::new("tool.arc_tangent", "Draw Arc: Tangent", "Tool", ""),
        CommandEntry::new("tool.arc_direction", "Draw Arc: Start, Direction, End", "Tool", ""),
        CommandEntry::new("tool.arc_next", "Cycle Arc Drawing Mode", "Tool", "Alt+/"),
        CommandEntry::new("tool.arc_turn", "Switch Arc Posture", "Tool", "/"),
        CommandEntry::new("tool.arcs_next", "Next Arc Editing Mode", "Tool", "Ctrl+Space"),
        CommandEntry::new("tool.arcs_center", "Arc Editing: Keep Center, Adjust Radius", "Tool", ""),
        CommandEntry::new("tool.arcs_radius", "Arc Editing: Keep Center and Radius, Adjust Angle", "Tool", ""),
        CommandEntry::new("tool.arcs_ends", "Arc Editing: Keep Endpoints or Direction of the Other End", "Tool", ""),
        CommandEntry::new("tool.dimension_arrows", "Switch Dimension Arrows", "Tool", ""),
        CommandEntry::new("tool.properties", "Edit Item Properties", "Tool", "E"),
        CommandEntry::new("tools.board_statistics", "Board Statistics — Size, Areas, Pads, Vias, Holes", "Tools", ""),
        CommandEntry::new("tools.repair_board", "Repair Board", "Tools", ""),
        CommandEntry::new("tools.em_simulator", "EM Simulator (openEMS) — S-Parameters, Impedance, E-Field", "Tools", ""),
        CommandEntry::new("tools.em_simulate_selected", "Simulate Selected in EM Simulator", "Tools", ""),
        CommandEntry::new("tools.annotate", "Annotate Schematic", "Tools", ""),
        CommandEntry::new("tools.reannotate", "Geographical Reannotate — Number the Board's Parts by Where They Are", "Tools", ""),
        CommandEntry::new("tools.assign_footprints", "Assign Footprints to Symbols", "Tools", ""),
        CommandEntry::new("tools.bom", "Symbol Fields Table — Edit Fields of Many Parts, Part List", "Tools", ""),
        CommandEntry::new(
            "tools.update_pcb",
            "Update PCB from Schematic",
            "Tools",
            "F8",
        ),
        CommandEntry::new("tools.update_schematic", "Update Schematic from PCB (Back-Annotate)", "Tools", ""),
        CommandEntry::new("tools.spice", "SPICE Simulator — Run ngspice Circuit Simulation", "Tools", ""),
        CommandEntry::new("sim.run", "Simulator: Run Simulation", "Tools", ""),
        CommandEntry::new("sim.stop", "Simulator: Stop Simulation", "Tools", ""),
        CommandEntry::new("sim.probe", "Simulator: Probe Schematic...", "Tools", "Shift+P"),
        CommandEntry::new("sim.tune", "Simulator: Add Tuned Value...", "Tools", "Shift+T"),
        CommandEntry::new("sim.edit_analysis", "Simulator: Edit Analysis Command...", "Tools", ""),
        CommandEntry::new("sim.user_defined_signals", "Simulator: Edit User-Defined Signals...", "Tools", ""),
        CommandEntry::new("sim.export_csv", "Simulator: Export CSV", "Tools", ""),
        CommandEntry::new("sim.export_png", "Simulator: Export Plot as PNG", "Tools", ""),
        CommandEntry::new("sim.export_to_clipboard", "Simulator: Copy Plot to Clipboard", "Tools", ""),
        CommandEntry::new("sim.export_plot_to_schematic", "Simulator: Export Plot to Schematic", "Tools", ""),
        CommandEntry::new("sim.toggle_legend", "Simulator: Show Legend", "Tools", ""),
        CommandEntry::new("sim.toggle_cursors", "Simulator: Toggle Measurement Cursors", "Tools", ""),
        CommandEntry::new("sim.toggle_track_cursor", "Simulator: Toggle Track Cursor", "Tools", ""),
        CommandEntry::new("sim.toggle_smith_chart", "Simulator: Toggle Smith Chart", "Tools", ""),
        CommandEntry::new("sim.toggle_dotted_secondary", "Simulator: Dotted Current/Phase Traces", "Tools", ""),
        CommandEntry::new("sim.toggle_dark_mode_plots", "Simulator: Dark Mode Plots", "Tools", ""),
        CommandEntry::new("sim.toggle_probes", "Simulator: Toggle Probes Panel", "Tools", ""),
        CommandEntry::new("sim.toggle_tuner", "Simulator: Toggle Component Tuner", "Tools", ""),
        CommandEntry::new("sim.show_netlist", "Simulator: Show SPICE Netlist", "Tools", ""),
        CommandEntry::new("sim.toggle_console", "Simulator: Show ngspice Console", "Tools", ""),
        CommandEntry::new("sim.toggle_side_panel", "Simulator: Show/Hide Side Panel", "Tools", ""),
        CommandEntry::new("sim.zoom_in_x", "Simulator: Zoom In Horizontally", "Tools", ""),
        CommandEntry::new("sim.zoom_out_x", "Simulator: Zoom Out Horizontally", "Tools", ""),
        CommandEntry::new("sim.zoom_in_y", "Simulator: Zoom In Vertically", "Tools", ""),
        CommandEntry::new("sim.zoom_out_y", "Simulator: Zoom Out Vertically", "Tools", ""),
        CommandEntry::new("sim.undo_zoom", "Simulator: Undo Zoom", "Tools", ""),
        CommandEntry::new("sim.redo_zoom", "Simulator: Redo Zoom", "Tools", ""),
        CommandEntry::new("sim.open_workbook", "Simulator: Open Workbook...", "Tools", ""),
        CommandEntry::new("sim.save_workbook", "Simulator: Save Workbook", "Tools", ""),
        CommandEntry::new("sim.save_workbook_as", "Simulator: Save Workbook As...", "Tools", ""),
        CommandEntry::new("tools.pcb_calculator", "PCB Calculator — Track Width, Impedance, Via, Spacing, RF", "Tools", ""),
        CommandEntry::new("file.page_settings", "Page Settings — Paper and Title Block", "File", ""),
        CommandEntry::new("file.editing_options", "Editing Options: Rotation Step, Flip Direction, Wire Starting", "File", ""),
        CommandEntry::new("file.board_setup", "Board Setup: Stackup, Net Classes, Constraints, Defaults, Tuning Profiles, Custom Rules", "File", ""),
        CommandEntry::new("file.schematic_setup", "Schematic Setup: Formatting, Grid, Inter-Sheet References", "File", ""),
        CommandEntry::new("edit.cut", "Cut", "Edit", "Ctrl+X"),
        CommandEntry::new("edit.copy", "Copy", "Edit", "Ctrl+C"),
        CommandEntry::new("edit.copy_text", "Copy as Text", "Edit", "Ctrl+Shift+C"),
        CommandEntry::new("edit.paste", "Paste", "Edit", "Ctrl+V"),
        CommandEntry::new("edit.paste_special", "Paste Special...", "Edit", "Ctrl+Shift+V"),
        CommandEntry::new("edit.repeat", "Repeat Last Item", "Edit", "Insert"),
        CommandEntry::new("edit.autoplace", "Autoplace Fields", "Edit", "O"),
        CommandEntry::new("edit.swap", "Swap Places", "Edit", "Alt+S"),
        CommandEntry::new("edit.swap_pins", "Swap Pins", "Edit", ""),
        CommandEntry::new("edit.swap_pin_labels", "Swap Pin Labels", "Edit", ""),
        CommandEntry::new("pins.wire", "Pin Helper: Wire Selected Pins", "Edit", ""),
        CommandEntry::new("pins.no_connect", "Pin Helper: No-Connect on Selected Pins", "Edit", ""),
        CommandEntry::new("pins.label", "Pin Helper: Net Label on Selected Pins", "Edit", ""),
        CommandEntry::new("pins.hier_label", "Pin Helper: Hierarchical Label on Selected Pins", "Edit", ""),
        CommandEntry::new("pins.global_label", "Pin Helper: Global Label on Selected Pins", "Edit", ""),
        CommandEntry::new("edit.swap_unit_labels", "Swap Unit Labels", "Edit", ""),
        CommandEntry::new("edit.to_label", "Change to Local Net Label", "Edit", ""),
        CommandEntry::new("edit.to_global_label", "Change to Global Label", "Edit", ""),
        CommandEntry::new("edit.to_hier_label", "Change to Hierarchical Label", "Edit", ""),
        CommandEntry::new("edit.to_class_flag", "Change to Net Class Flag", "Edit", ""),
        CommandEntry::new("edit.to_text", "Change to Text", "Edit", ""),
        CommandEntry::new("edit.to_text_box", "Change to Text Box", "Edit", ""),
        CommandEntry::new("edit.reference", "Edit Reference Designator...", "Edit", "U"),
        CommandEntry::new("edit.value", "Edit Value...", "Edit", "V"),
        CommandEntry::new("edit.footprint", "Edit Footprint...", "Edit", "F"),
        CommandEntry::new("edit.cycle_body_style", "Cycle Body Style (De Morgan)", "Edit", ""),
        CommandEntry::new("edit.toggle_exclude_bom", "Toggle Exclude from BOM", "Edit", ""),
        CommandEntry::new("edit.toggle_exclude_pos", "Toggle Exclude from Position Files", "Edit", ""),
        CommandEntry::new("edit.toggle_exclude_sim", "Toggle Exclude from Simulation", "Edit", ""),
        CommandEntry::new("edit.copy_pad_settings", "Copy Pad Settings", "Edit", ""),
        CommandEntry::new("edit.apply_pad_settings", "Apply Pad Settings", "Edit", ""),
        CommandEntry::new("edit.push_pad_settings", "Push Pad Settings to Footprint Pads", "Edit", ""),
        CommandEntry::new("edit.swap_pad_nets", "Swap Pad Nets", "Edit", ""),
        CommandEntry::new("edit.swap_gate_nets", "Swap Gate Nets", "Edit", ""),
        CommandEntry::new("edit.chamfer_corner", "Chamfer Corner", "Edit", ""),
        CommandEntry::new("edit.sch_toggle_dnp", "Do Not Populate (Schematic)", "Edit", ""),
        CommandEntry::new("edit.sch_toggle_exclude_bom", "Exclude from BOM (Schematic)", "Edit", ""),
        CommandEntry::new("edit.sch_toggle_exclude_board", "Exclude from Board (Schematic)", "Edit", ""),
        CommandEntry::new("edit.sch_toggle_exclude_sim", "Exclude from Simulation (Schematic)", "Edit", ""),
        CommandEntry::new("edit.sch_toggle_exclude_pos", "Exclude from Position Files (Schematic)", "Edit", ""),
        CommandEntry::new("select.group", "Select Parent Group", "Select", ""),
        CommandEntry::new("group.create", "Group Items", "Edit", ""),
        CommandEntry::new("group.ungroup", "Ungroup Items", "Edit", ""),
        CommandEntry::new("group.add", "Add Items to Group", "Edit", ""),
        CommandEntry::new("group.remove", "Remove Items from Group", "Edit", ""),
        CommandEntry::new("group.enter", "Enter Group", "Edit", ""),
        CommandEntry::new("group.leave", "Leave Group", "Edit", ""),
        CommandEntry::new("group.properties", "Group Properties", "Edit", ""),
        CommandEntry::new("group.pick_member", "Pick New Group Member — Click an Item to Add to Selected Group", "Edit", ""),
        CommandEntry::new("table.add_row_above", "Table: Add Row Above", "Edit", ""),
        CommandEntry::new("table.add_row_below", "Table: Add Row Below", "Edit", ""),
        CommandEntry::new("table.add_col_before", "Table: Add Column Before", "Edit", ""),
        CommandEntry::new("table.add_col_after", "Table: Add Column After", "Edit", ""),
        CommandEntry::new("table.delete_rows", "Table: Delete Row", "Edit", ""),
        CommandEntry::new("table.delete_columns", "Table: Delete Column", "Edit", ""),
        CommandEntry::new("table.merge_cells", "Table: Merge Cells...", "Edit", ""),
        CommandEntry::new("table.unmerge_cell", "Table: Unmerge Cell", "Edit", ""),
        CommandEntry::new("table.edit_table", "Table: Edit Table...", "Edit", ""),
        CommandEntry::new("table.export_csv", "Table: Export to CSV", "Edit", ""),
        CommandEntry::new("select.connection", "Select / Expand Connection", "Select", "U"),
        CommandEntry::new("select.net", "Select All Tracks in Net", "Select", ""),
        CommandEntry::new("select.not_net", "Deselect All Tracks in Net", "Select", ""),
        CommandEntry::new("net_chain.terminal_a", "Set as Terminal Pad A of Net Chain", "Route", ""),
        CommandEntry::new("net_chain.terminal_b", "Set as Terminal Pad B of Net Chain", "Route", ""),
        CommandEntry::new("select.net_chain", "Select All Tracks in Net Chain", "Select", ""),
        CommandEntry::new("select.same_sheet", "Select Items in Same Sheet", "Select", ""),
        CommandEntry::new("select.on_sheet", "Select Items on Sheet...", "Select", ""),
        CommandEntry::new("select.filter", "Filter Selected Items...", "Select", ""),
        CommandEntry::new("select.rect", "Select by Rectangle", "Select", ""),
        CommandEntry::new("select.lasso", "Select by Lasso", "Select", ""),
        CommandEntry::new("tool.delete_tool", "Delete Tool", "Edit", ""),
        CommandEntry::new("edit.match_properties", "Match Properties", "Edit", ""),
        CommandEntry::new("edit.match_settings", "Match Properties Settings...", "Edit", ""),
        CommandEntry::new("route.unroute", "Unroute Selected", "Route", ""),
        CommandEntry::new("route.optimize", "Optimize Selected Track(s)", "Route", "Shift+T"),
        CommandEntry::new("route.delete_full", "Delete Full Track", "Route", "Shift+Del"),
        CommandEntry::new("route.width_next", "Next Track Width", "Route", "W"),
        CommandEntry::new("route.width_previous", "Previous Track Width", "Route", "Shift+W"),
        CommandEntry::new("route.starting_width", "Use Starting Track Width — On or Off", "Route", ""),
        CommandEntry::new("route.spread", "Spread Tracks", "Route", ""),
        CommandEntry::new("route.spread_distance", "Set Spreading Distance...", "Route", ""),
        CommandEntry::new("route.spread_further", "Increase Spreading Distance", "Route", ""),
        CommandEntry::new("route.spread_closer", "Decrease Spreading Distance", "Route", ""),
        CommandEntry::new("route.square_pads", "Orthogonal Pad Entry/Exit — On or Off", "Route", ""),
        CommandEntry::new("route.via_span_next", "Via Span on Layer Change: Next Mode", "Route", "Ctrl+Alt+V"),
        CommandEntry::new("route.via_span_through", "Via Span on Layer Change: Through Via", "Route", ""),
        CommandEntry::new("route.via_span_board", "Via Span on Layer Change: Board Via Spans", "Route", ""),
        CommandEntry::new("route.via_span_smallest", "Via Span on Layer Change: Smallest Span", "Route", ""),
        CommandEntry::new("route.custom_sizes", "Custom Track/Via Size...", "Route", "Q"),
        CommandEntry::new("route.settings", "Interactive Router Settings...", "Route", ""),
        CommandEntry::new("route.diff_pair_dimensions", "Differential Pair Dimensions...", "Route", ""),
        CommandEntry::new("tune.settings", "Length Tuning Settings...", "Route", ""),
        CommandEntry::new("route.corners_next", "Track Corner Mode Switch", "Route", "Ctrl+/"),
        CommandEntry::new("route.corners_45", "Track Corner Mode 45°", "Route", "Ctrl+W"),
        CommandEntry::new("route.corners_round_45", "Track Corner Mode Arc 45°", "Route", "Ctrl+Shift+W"),
        CommandEntry::new("route.corners_90", "Track Corner Mode 90°", "Route", "Ctrl+Alt+W"),
        CommandEntry::new("route.corners_round_90", "Track Corner Mode Arc 90°", "Route", "Alt+W"),
        CommandEntry::new("draw.thicker", "Increase Line Width — the Shape Being Drawn", "Draw", "Ctrl++"),
        CommandEntry::new("draw.thinner", "Decrease Line Width — the Shape Being Drawn", "Draw", "Ctrl+-"),
        CommandEntry::new("tune.wider", "Increase Spacing of Tuning Meanders", "Route", "1"),
        CommandEntry::new("tune.narrower", "Decrease Spacing of Tuning Meanders", "Route", "2"),
        CommandEntry::new("tune.higher", "Increase Amplitude of Tuning Meanders", "Route", "3"),
        CommandEntry::new("tune.lower", "Decrease Amplitude of Tuning Meanders", "Route", "4"),
        CommandEntry::new("route.attempt_finish", "Attempt Finish — the Track Being Drawn", "Route", "F"),
        CommandEntry::new("route.from_end", "Route From Other End — the Track Being Drawn", "Route", "Ctrl+E"),
        CommandEntry::new("route.selected", "Route Selected", "Route", "Shift+X"),
        CommandEntry::new("route.selected_from_end", "Route Selected From Other End", "Route", "Shift+E"),
        CommandEntry::new("route.selected_alone", "Attempt Finish Selected (Autoroute)", "Route", "Shift+F"),
        CommandEntry::new("route.sketch", "Sketch Route", "Route", "Shift+K"),
        CommandEntry::new("route.sketch_selected", "Autoroute Selected", "Route", "Shift+J"),
        CommandEntry::new("route.via_next", "Next Via Size", "Route", "'"),
        CommandEntry::new("route.via_previous", "Previous Via Size", "Route", "\\"),
        CommandEntry::new("edit.toggle_lock", "Lock or Unlock", "Edit", "L"),
        CommandEntry::new("edit.lock", "Lock", "Edit", ""),
        CommandEntry::new("edit.unlock", "Unlock", "Edit", ""),
        CommandEntry::new("route.apply_size", "Change Track Width — Selected Tracks and Vias to the Current Sizes", "Route", ""),
        CommandEntry::new("route.to_next_layer", "Switch Track to Next Layer", "Route", "Ctrl++"),
        CommandEntry::new("route.to_previous_layer", "Switch Track to Previous Layer", "Route", "Ctrl+-"),
        CommandEntry::new("view.layer_next", "Next Copper Layer", "View", "+"),
        CommandEntry::new("view.layer_previous", "Previous Copper Layer", "View", "-"),
        CommandEntry::new("view.layer_top", "Switch to Front Copper (F.Cu)", "Layer", "PageUp"),
        CommandEntry::new("view.layer_bottom", "Switch to Back Copper (B.Cu)", "Layer", "PageDown"),
        CommandEntry::new("select.grab", "Grab the Nearest Unconnected Parts", "Select", "Shift+O"),
        CommandEntry::new("tool.move_each", "Move One after Another", "Tool", "Ctrl+M"),
        CommandEntry::new("tool.move_by_point", "Move with Reference… — Click the Point to Move It by", "Tool", ""),
        CommandEntry::new("edit.copy_by_point", "Copy with Reference… — Click the Point to Hold It by", "Edit", ""),
        CommandEntry::new("tool.find_to_move", "Get and Move Footprint…", "Tool", "T"),
        CommandEntry::new("tool.pack_to_move", "Pack and Move Footprints", "Tool", "P"),
        CommandEntry::new("via.blind", "Blind or Buried Via While Routing", "Tool", "Alt+Shift+V"),
        CommandEntry::new("via.micro", "Micro Via While Routing", "Tool", "Ctrl+V"),
        CommandEntry::new("via.stack", "Place Microvia Stack", "Tool", ""),
        CommandEntry::new("via.stack_here", "Microvia Stack at the End of the Track", "Tool", "Ctrl+Shift+V"),
        CommandEntry::new("via.stack_from", "Create Microvia Stack from Selection", "Edit", ""),
        CommandEntry::new("stitch.area", "Draw Via Stitching Area", "Tool", ""),
        CommandEntry::new("stitch.exclude", "Exclude Via from Stitching", "Edit", ""),
        CommandEntry::new("stitch.clear", "Clear Via Stitching Exclusions", "Edit", ""),
        CommandEntry::new("generators.manager", "Generators Manager...", "Tool", ""),
        CommandEntry::new("generators.rebuild_all", "Rebuild All Generators", "Tool", ""),
        CommandEntry::new("generators.rebuild_tuning", "Update All Tuning Patterns", "Tool", ""),
        CommandEntry::new("generators.rebuild_selected", "Rebuild Selected Generators", "Tool", ""),
        CommandEntry::new("via.to", "Via to Another Layer...", "Tool", "<"),
        CommandEntry::new("via.blind_to", "Blind or Buried Via to Another Layer...", "Tool", "Alt+<"),
        CommandEntry::new("via.micro_to", "Micro Via to Another Layer...", "Tool", ""),
        CommandEntry::new("layer.toggle", "Other Layer of the Pair — Front or Back Copper at First", "Layer", "V"),
        CommandEntry::new("layer.pair", "Set Layer Pair...", "Layer", ""),
        CommandEntry::new("layer.next_pair", "Next Layer Pair Preset", "Layer", "Shift+V"),
        CommandEntry::new("select.unconnected", "Select Parts Still to Be Connected", "Select", "O"),
        CommandEntry::new("board.drill_origin", "Set Drill and Placement File Origin", "Board", ""),
        CommandEntry::new("board.drill_origin_reset", "Reset Drill and Placement File Origin", "Board", ""),
        CommandEntry::new("board.grid_origin", "Set Grid Origin", "Board", ""),
        CommandEntry::new("board.grid_origin_reset", "Reset Grid Origin", "Board", ""),
        CommandEntry::new("zone.raise", "Raise Zone Priority", "Zone", ""),
        CommandEntry::new("zone.lower", "Lower Zone Priority", "Zone", ""),
        CommandEntry::new("zone.top", "Move Zone to Top Priority", "Zone", ""),
        CommandEntry::new("zone.bottom", "Move Zone to Bottom Priority", "Zone", ""),
        CommandEntry::new("route.break", "Break Track or Wire at the Cursor", "Route", ""),
        CommandEntry::new("wire.slice", "Slice Wire", "Route", ""),
        CommandEntry::new("shape.create", "Create from Selection: Polygon, Zone or Bounding Hull", "Shape", ""),
        CommandEntry::new("shape.to_polygon", "Convert to Polygon", "Shape", ""),
        CommandEntry::new("shape.to_outline", "Convert to Polygon, Keep Line Width", "Shape", ""),
        CommandEntry::new("shape.to_zone", "Convert to Zone", "Shape", ""),
        CommandEntry::new("shape.to_rule_area", "Convert to Rule Area", "Shape", ""),
        CommandEntry::new("shape.to_lines", "Convert to Lines", "Shape", ""),
        CommandEntry::new("shape.to_tracks", "Convert to Tracks", "Shape", ""),
        CommandEntry::new("shape.to_arc", "Create Arc from Line, Track or Arc", "Shape", ""),
        CommandEntry::new("shape.keep", "Converting Keeps the Originals: On or Off", "Shape", ""),
        CommandEntry::new("shape.simplify", "Simplify Polygons or Zones", "Shape", ""),
        CommandEntry::new("shape.heal", "Heal Shapes: Join Ends that Nearly Meet", "Shape", ""),
        CommandEntry::new("shape.outset", "Outset Items: Draw around Drawings and Pads", "Shape", ""),
        CommandEntry::new("shape.fillet", "Fillet Tracks or Lines", "Shape", ""),
        CommandEntry::new("shape.chamfer", "Chamfer Lines", "Shape", ""),
        CommandEntry::new("shape.dogbone", "Dogbone Corners", "Shape", ""),
        CommandEntry::new("shape.trim", "Trim Shape", "Shape", ""),
        CommandEntry::new("shape.extend_to", "Extend Line or Arc", "Shape", ""),
        CommandEntry::new("shape.extend", "Extend Lines to Meet", "Shape", ""),
        CommandEntry::new("shape.merge", "Merge Polygons", "Shape", ""),
        CommandEntry::new("shape.subtract", "Subtract Polygons from the Largest", "Shape", ""),
        CommandEntry::new("shape.intersect", "Intersect Polygons", "Shape", ""),
        CommandEntry::new("zone.merge", "Merge Zones", "Zone", ""),
        CommandEntry::new("zone.cutout", "Add a Zone Cutout", "Zone", "Shift+C"),
        CommandEntry::new("zone.similar", "Add a Similar Zone", "Zone", "Ctrl+Shift+."),
        CommandEntry::new("zone.duplicate", "Duplicate Zone, onto the Active Layer", "Zone", ""),
        CommandEntry::new("zone.fill", "Fill Selected Zones", "Zone", ""),
        CommandEntry::new("zone.unfill", "Unfill Selected Zones", "Zone", ""),
        CommandEntry::new("zone.unfill_all", "Unfill All Zones", "Zone", "Ctrl+B"),
        CommandEntry::new("tools.zones_manager", "Zones Manager", "Zone", ""),
        CommandEntry::new("tools.footprint_fields", "Edit Footprint Fields...", "Tools", ""),
        CommandEntry::new("tools.footprint_bom", "Generate BOM (Footprint Fields Table)...", "Tools", ""),
        CommandEntry::new("edit.add_corner", "Add Corner, or Split a Line or Arc", "Edit", "Ins"),
        CommandEntry::new("edit.remove_corner", "Remove Corner", "Edit", "Shift+Ins"),
        CommandEntry::new("edit.vertices", "Edit Vertices of Polygon or Zone", "Edit", ""),
        CommandEntry::new("edit.move_point", "Move Corner or Midpoint To", "Edit", ""),
        CommandEntry::new("edit.move_exactly", "Move Exactly", "Edit", "Shift+M"),
        CommandEntry::new("edit.position_relative", "Position Relative To a Part or Origin", "Edit", "Shift+P"),
        CommandEntry::new("edit.interactive_offset", "Interactive Offset Tool", "Edit", ""),
        CommandEntry::new("edit.array", "Create Array", "Edit", "Ctrl+T"),
        CommandEntry::new("edit.array_circle", "Create Array in a Circle", "Edit", ""),
        CommandEntry::new("edit.sheet_page", "Edit Sheet Page Number", "Edit", ""),
        CommandEntry::new("edit.add_top_sheet", "Add Top-Level Sheet", "Edit", ""),
        CommandEntry::new("edit.create_bus_alias", "Create Bus Alias from Selection", "Edit", ""),
        CommandEntry::new("tools.increment_annotations", "Increment Annotations From", "Tools", ""),
        CommandEntry::new("tools.edit_symbol_library_links", "Edit Symbol Library Links", "Tools", ""),
        CommandEntry::new("sch.variant_add", "Add Design Variant", "Tools", ""),
        CommandEntry::new("sch.variant_remove", "Remove Design Variant", "Tools", ""),
        CommandEntry::new("sch.variant_description", "Edit Design Variant Description", "Tools", ""),
        CommandEntry::new("sch.variant_rename", "Rename Design Variant", "Tools", ""),
        CommandEntry::new("sch.variant_copy", "Copy Design Variant", "Tools", ""),
        CommandEntry::new("edit.clear_variant_symbol", "Clear Variant Symbol Override", "Edit", ""),
        CommandEntry::new("edit.set_variant_symbol", "Set Variant Symbol Override...", "Edit", ""),
        CommandEntry::new("edit.remove_constraints", "Remove Geometric Constraints", "Edit", ""),
        CommandEntry::new("tools.manage_constraints", "Manage Geometric Constraints", "Tools", ""),
        CommandEntry::new("edit.constraint_parallel", "Constraint: Parallel", "Edit", ""),
        CommandEntry::new("edit.constraint_perpendicular", "Constraint: Perpendicular", "Edit", ""),
        CommandEntry::new("edit.constraint_equal_length", "Constraint: Equal Length", "Edit", ""),
        CommandEntry::new("edit.constraint_collinear", "Constraint: Collinear", "Edit", ""),
        CommandEntry::new("edit.constraint_angular", "Constraint: Angular Dimension", "Edit", ""),
        CommandEntry::new("edit.constraint_tangent", "Constraint: Tangent", "Edit", ""),
        CommandEntry::new("edit.constraint_horizontal", "Constraint: Horizontal", "Edit", ""),
        CommandEntry::new("edit.constraint_vertical", "Constraint: Vertical", "Edit", ""),
        CommandEntry::new("edit.constraint_fixed_length", "Constraint: Fixed Length", "Edit", ""),
        CommandEntry::new("edit.constraint_concentric", "Constraint: Concentric", "Edit", ""),
        CommandEntry::new("edit.constraint_equal_radius", "Constraint: Equal Radius", "Edit", ""),
        CommandEntry::new("edit.constraint_fixed_radius", "Constraint: Fixed Radius", "Edit", ""),
        CommandEntry::new("edit.constraint_arc_angle", "Constraint: Arc Angle", "Edit", ""),
        CommandEntry::new("edit.constraint_fixed_position", "Constraint: Fixed Position", "Edit", ""),
        CommandEntry::new("edit.constraint_coincident", "Constraint: Coincident", "Edit", ""),
        CommandEntry::new("edit.constraint_point_on_line", "Constraint: Point on Line", "Edit", ""),
        CommandEntry::new("edit.constraint_midpoint", "Constraint: Midpoint", "Edit", ""),
        CommandEntry::new("edit.constraint_symmetric", "Constraint: Symmetric", "Edit", ""),
        CommandEntry::new("view.constraints_show", "Always Show Geometric Constraints", "View", ""),
        CommandEntry::new("view.constraints_hide", "Show Geometric Constraints on Hover Only", "View", ""),
        CommandEntry::new("edit.toggle_auto_constraints", "Toggle Automatic Geometric Constraints", "Edit", ""),
        CommandEntry::new("tools.text_variables", "Text Variables of the Project", "Tools", ""),
        CommandEntry::new("edit.text_graphics", "Edit Text & Graphics — Size, Font, Colour and Lines of Many", "Edit", ""),
        CommandEntry::new("edit.justify_left", "Left Justify Text", "Edit", ""),
        CommandEntry::new("edit.justify_center", "Center Justify Text", "Edit", ""),
        CommandEntry::new("edit.justify_right", "Right Justify Text", "Edit", ""),
        CommandEntry::new("edit.pad", "Pad Properties — of the Pad Under the Pointer or the Selected Footprint", "Edit", ""),
        CommandEntry::new("edit.teardrops", "Edit Teardrops — Add, Change or Remove for Pads, Vias and Tracks", "Edit", ""),
        CommandEntry::new("edit.unused_pads", "Remove Unused Pads — Take Copper off Layers Where Nothing Joins a Via or Pad", "Edit", ""),
        CommandEntry::new("edit.tracks_vias", "Edit Tracks & Vias — Width, Size and Layer of Many", "Edit", ""),
        CommandEntry::new("edit.global_delete", "Global Deletions", "Edit", ""),
        CommandEntry::new("edit.cleanup_tracks", "Cleanup Tracks & Vias — Doubles, Loose Ends, Tracks in Line", "Edit", ""),
        CommandEntry::new("edit.cleanup_graphics", "Cleanup Graphics — Doubles, Rectangles, Board Outline", "Edit", ""),
        CommandEntry::new("edit.swap_layers", "Swap Layers", "Edit", ""),
        CommandEntry::new("edit.find", "Find Parts, Labels, Nets and Text", "Edit", "Ctrl+F"),
        CommandEntry::new("edit.find_by_properties", "Find by Properties (Board)", "Edit", ""),
        CommandEntry::new("edit.find_next", "Find Next", "Edit", "F3"),
        CommandEntry::new("edit.find_prev", "Find Previous", "Edit", "Shift+F3"),
        CommandEntry::new("edit.replace", "Replace Text on All Sheets", "Edit", "Ctrl+Alt+F"),
        CommandEntry::new("edit.change_symbol", "Change Symbol of the Selected Parts", "Edit", ""),
        CommandEntry::new("tools.update_symbols", "Update Symbols from Library", "Tools", ""),
        CommandEntry::new("edit.change_footprint", "Change Footprint of the Selected Parts", "Edit", ""),
        CommandEntry::new("tools.update_footprints", "Update Footprints from Library", "Tools", ""),
        CommandEntry::new("tools.migrate_3d_models", "Migrate 3D Models...", "Tools", ""),
        CommandEntry::new("multichannel.repeat_layout", "Repeat Layout... — Clone Placement and Routing Across Channels", "Tools", ""),
        CommandEntry::new("multichannel.update_linked_layouts", "Update Linked Layouts — Copy Selected Rule Area onto Linked Areas", "Tools", ""),
        CommandEntry::new("multichannel.unlink_layout", "Unlink Layout — Detach Selected Placement Rule Area from Linked Set", "Tools", ""),
        CommandEntry::new("multichannel.generate_placement_rule_areas", "Generate Placement Rule Areas... — Create Rule Areas Around Channels", "Tools", ""),
        CommandEntry::new("multichannel.expand_to_matching_topology", "Expand Selection to Matching Topology — Grow Selection One Hop to Repeating Parts", "Tools", ""),
        CommandEntry::new("multichannel.expand_to_largest_topology", "Expand Selection to Largest Topology — Grow Selection to Largest Repeating Channel", "Tools", ""),
        CommandEntry::new("align.left", "Align Left", "Align", ""),
        CommandEntry::new("align.right", "Align Right", "Align", ""),
        CommandEntry::new("align.top", "Align Top", "Align", ""),
        CommandEntry::new("align.bottom", "Align Bottom", "Align", ""),
        CommandEntry::new("align.center_h", "Align to Horizontal Center", "Align", ""),
        CommandEntry::new("align.center_v", "Align to Vertical Center", "Align", ""),
        CommandEntry::new("distribute.h", "Distribute Horizontally", "Align", ""),
        CommandEntry::new("distribute.v", "Distribute Vertically", "Align", ""),
        CommandEntry::new("distribute.gaps_h", "Distribute Horizontally with Even Gaps", "Align", ""),
        CommandEntry::new("distribute.gaps_v", "Distribute Vertically with Even Gaps", "Align", ""),
        CommandEntry::new("align.center_between_xy", "Center Between Two Items (XY)", "Align", ""),
        CommandEntry::new("align.center_between_x", "Center Between Two Items (X)", "Align", ""),
        CommandEntry::new("align.center_between_y", "Center Between Two Items (Y)", "Align", ""),
        CommandEntry::new("edit.increment", "Increment", "Edit", ""),
        CommandEntry::new("edit.decrement", "Decrement", "Edit", ""),
        CommandEntry::new("edit.increment_secondary", "Increment Secondary", "Edit", ""),
        CommandEntry::new("edit.decrement_secondary", "Decrement Secondary", "Edit", ""),
        CommandEntry::new("align.grid", "Align Items to Grid", "Align", ""),
        CommandEntry::new("view.cross_probe", "Go to the Selected Part on the Board or in the Schematic", "View", ""),
        CommandEntry::new("view.theme", "Next Theme: Dark, Light, KiCad Dark", "View", ""),
        CommandEntry::new("inspect.erc", "Run Electrical Rules Check (ERC)", "Inspect", ""),
        CommandEntry::new("inspect.clearance", "Clearance Resolution — Between Two Items", "Inspect", ""),
        CommandEntry::new("inspect.constraints", "Constraints Resolution — Of One Item", "Inspect", ""),
        CommandEntry::new("inspect.drc", "Run Design Rules Check (DRC)", "Inspect", ""),
        CommandEntry::new("inspect.exclude_marker", "Exclude Selected Violation", "Inspect", ""),
        CommandEntry::new("review.clear_focus", "Clear Review Focus", "Review", ""),
        CommandEntry::new("review.zoom_focus", "Zoom to Review Focus", "Review", ""),
        CommandEntry::new("review.cycle_dim", "Change Review Dimming", "Review", ""),
        CommandEntry::new("review.toggle_callouts", "Show or Hide Review Notes", "Review", ""),
        CommandEntry::new("table.select_columns", "Select Table Columns", "Edit", ""),
        CommandEntry::new("table.select_rows", "Select Table Rows", "Edit", ""),
        CommandEntry::new("table.select_table", "Select Whole Table", "Edit", ""),
        CommandEntry::new("table.choose_columns", "Select Columns...", "View", ""),
        CommandEntry::new("tree.expand_all", "Expand All Tree Nodes", "View", ""),
        CommandEntry::new("tree.collapse_all", "Collapse All Tree Nodes", "View", ""),
        CommandEntry::new("wizard.show", "Footprint Wizard…", "Tools", ""),
        CommandEntry::new("wizard.reset", "Reset Footprint Wizard Parameters", "Tools", ""),
        CommandEntry::new("wizard.export", "Export Wizard Footprint to Editor…", "Tools", ""),
        CommandEntry::new("footprint.load_from_board", "Load Footprint from Board", "Tools", ""),
        CommandEntry::new("board.collect_3d_models", "Collect and Embed 3D Models into Board", "Board", ""),
        CommandEntry::new("board.extract_3d_models", "Extract Embedded 3D Models from Board", "Board", ""),
        CommandEntry::new("board.edit_assembly", "Edit 3D Multi-Board Assembly", "Board", ""),
    ];
    for n in 1..=30u8 {
        commands.push(CommandEntry::new(
            format!("view.layer_inner_{n}"),
            format!("Switch to Inner Layer {n} (In{n}.Cu)"),
            "Layer",
            "",
        ));
    }
    commands
}

/// Fuzzy subsequence score (higher is better; `None` if query is not a subsequence).
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let c = candidate.to_lowercase();
    let mut c_chars = c.char_indices().peekable();
    let mut score: i32 = 0;
    let mut prev_match: Option<usize> = None;

    for qc in q.chars() {
        let mut found = None;
        for (idx, cc) in c_chars.by_ref() {
            if cc == qc {
                found = Some(idx);
                break;
            }
        }
        let idx = found?;
        score += 10;
        if idx == 0 {
            score += 15;
        }
        if let Some(prev) = prev_match {
            if idx == prev + 1 {
                score += 12;
            }
        }
        prev_match = Some(idx);
    }
    if c.contains(&q) {
        score += 40;
    }
    Some(score - (c.len() as i32 / 8))
}

/// Filter and rank commands by fuzzy match against label, category, and shortcut.
pub fn filter_commands<'a>(query: &str, commands: &'a [CommandEntry]) -> Vec<&'a CommandEntry> {
    if query.trim().is_empty() {
        return commands.iter().collect();
    }
    let mut scored: Vec<(i32, usize, &CommandEntry)> = commands
        .iter()
        .enumerate()
        .filter_map(|(idx, cmd)| {
            let haystack = format!("{} {} {}", cmd.category, cmd.label, cmd.shortcut);
            let score = fuzzy_score(query, &cmd.label)
                .map(|s| s + 20)
                .or_else(|| fuzzy_score(query, &haystack))?;
            Some((score, idx, cmd))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, cmd)| cmd).collect()
}

fn command_icon(id: &str) -> Icon {
    match id {
        "file.open" => Icon::Open,
        "file.save" => Icon::Save,
        "file.save_as" | "file.save_copy" => Icon::SaveAs,
        "file.revert" => Icon::Undo,
        "file.upgrade_format" => Icon::Refresh,
        "file.print" => Icon::Print,
        "file.export" | "file.export_older" | "file.export_ipc2581" | "file.export_ipcd356" | "file.export_gencad" | "file.export_odb" | "file.export_drawing_to_clipboard" => Icon::Export,
        "file.import_graphics" | "file.import_foreign" | "file.import_specctra_ses" | "file.import_netlist" => Icon::Import,
        "file.export_gerbers" => Icon::Plot,
        "file.export_drill" => Icon::Via,
        "file.export_bom" | "file.export_bom_legacy" | "tools.footprint_bom" | "file.export_stats" => Icon::Bom,
        "file.export_pos" => Icon::PlaceFootprint,
        "file.export_dxf" => Icon::Image,
        "file.export_stackup" => Icon::Layers,
        "file.export_netlist" => Icon::Nets,
        "file.export_step"
        | "file.export_vrml"
        | "file.export_glb"
        | "file.export_brep"
        | "file.export_stl"
        | "file.export_ply"
        | "file.export_xao"
        | "file.export_idf" => Icon::Model3d,
        "edit.undo" => Icon::Undo,
        "edit.redo" => Icon::Redo,
        "view.fit" | "view.zoom_center" | "view.zoom_area" => Icon::ZoomFit,
        "view.undo_zoom" => Icon::Undo,
        "view.redo_zoom" => Icon::Redo,
        "view.polar_coords" => Icon::CursorLive,
        "view.3d" => Icon::View3d,
        "view.nets" | "view.net_navigator" | "view.find_net" | "view.next_net_item" | "view.previous_net_item" => Icon::Nets,
        "view.plan" | "view.plan_view" | "plan.corridor" | "plan.plane" | "plan.accept" | "plan.reject" | "plan.move_to_layer" | "plan.approve_layer" | "plan.reject_layer" => Icon::Floorplan,
        "view.units" | "view.imperial_units" => Icon::UnitsMm,
        "view.grid_style"
        | "view.grid_fast_1"
        | "view.grid_fast_2"
        | "view.grid_fast_cycle"
        | "view.grid_overrides"
        | "view.smart_guides"
        | "tool.place_sub_grid"
        | "view.snap_active_layer"
        | "view.snap_all_layers"
        | "view.snap_toggle" => Icon::Grid,
        "view.high_contrast"
        | "view.high_contrast_cycle"
        | "view.layer_alpha_inc"
        | "view.layer_alpha_dec" => Icon::Contrast,
        "view.sketch_tracks"
        | "view.sketch_vias"
        | "view.sketch_pads"
        | "view.sketch_graphics"
        | "view.sketch_text"
        | "view.hidden_pins"
        | "view.pin_icons"
        | "view.hidden_fields"
        | "view.directive_labels"
        | "view.ratsnest_curved"
        | "view.ratsnest_mode_cycle"
        | "view.local_ratsnest"
        | "view.net_color_mode"
        | "view.hide_net"
        | "view.show_net"
        | "view.show_all_nets"
        | "view.hide_other_nets"
        | "view.zone_filled"
        | "view.zone_outlines"
        | "view.zone_fractured"
        | "view.zone_triangulated"
        | "view.zone_toggle" => Icon::Layers,
        "view.edit_grids" => Icon::Grid,
        "view.toggle_bounding_boxes" => Icon::Select,
        "view.show_erc_errors" | "view.show_erc_warnings" | "view.show_erc_exclusions" | "view.mark_sim_exclusions" | "view.show_op_voltages" | "view.show_op_currents" => Icon::Erc,
        "view.show_datasheet" => Icon::Open,
        "view.clear_local_ratsnest" | "view.update_local_ratsnest" | "view.highlight_net_chain" | "net_chain.terminal_a" | "net_chain.terminal_b" | "view.clear_highlight" | "view.update_net_highlighting" => Icon::Ratsnest,
        "view.rehatch_shapes" => Icon::Zone,
        "edit.symbol_in_editor" | "edit.lib_symbol" => Icon::SymbolEditor,
        "edit.footprint_in_editor" | "edit.lib_footprint" => Icon::FootprintEditor,
        "view.toggle_net_highlight" | "view.toggle_last_net_highlight" => Icon::HighlightNet,
        "view.flip_board" => Icon::FlipBoard,
        "view.toggle_cursor"
        | "view.cursor_small"
        | "view.cursor_full"
        | "view.cursor_45"
        | "view.cursor_click"
        | "view.cursor_dbl_click" => Icon::CursorLive,
        "mode.project" => Icon::Project,
        "mode.schematic" => Icon::Schematic,
        "mode.pcb" => Icon::Pcb,
        "mode.symbol" => Icon::SymbolEditor,
        "mode.footprint" => Icon::FootprintEditor,
        "tool.select" => Icon::Select,
        "tool.move" => Icon::Move,
        "tool.drag" | "tool.drag_free" => Icon::Drag,
        "tool.rotate" | "tool.rotate_freely" => Icon::RotateCcw,
        "tool.flip" => Icon::Flip,
        "tool.delete" => Icon::Delete,
        "tool.place" => Icon::PlaceSymbol,
        "tool.wire" => Icon::Wire,
        "tool.label" | "edit.to_label" => Icon::Label,
        "tool.global_label" | "edit.to_global_label" => Icon::GlobalLabel,
        "tool.hier_label" | "edit.to_hier_label" | "pins.hier_label" => Icon::HierLabel,
        "tool.class_flag" | "edit.to_class_flag" => Icon::NetClass,
        "tool.sheet" => Icon::Sheet,
        "tool.sheet_pin" | "tool.sheet_pins" => Icon::SheetPin,
        "tool.next_unit" => Icon::PlaceSymbol,
        "edit.clean_sheet_pins" | "edit.sync_sheet_pins" => Icon::SheetPin,
        "edit.net_class" => Icon::NetClass,
        "tool.bus_entry" | "tool.unfold_bus" => Icon::BusEntry,
        "edit.to_text" => Icon::Text,
        "edit.to_text_box" => Icon::TextBox,
        "edit.swap" | "edit.swap_pins" | "edit.swap_pin_labels" | "edit.swap_unit_labels" => Icon::Replace,
        "tool.bus" => Icon::Bus,
        "tool.route" => Icon::RouteTrack,
        "tool.route_pair" => Icon::RouteDiffPair,
        "tool.tune_length" | "tool.tune_pair" | "tool.tune_skew" => Icon::TuneLength,
        "via.stack" | "via.stack_here" | "via.stack_from" => Icon::ViaStack,
        "stitch.area" | "stitch.exclude" | "stitch.clear" => Icon::Via,
        "generators.manager" | "generators.rebuild_all" | "generators.rebuild_tuning" | "generators.rebuild_selected" => Icon::Refresh,
        "tool.via" | "via.blind" | "via.micro" | "via.to" | "via.blind_to" | "via.micro_to" => Icon::Via,
        "tool.zone" | "tool.copper_thieving_zone" => Icon::Zone,
        "tool.rule_area" => Icon::Keepout,
        "tool.fill_zones" | "zone.fill" => Icon::ZoneFill,
        "tool.graphic" => Icon::Polygon,
        "tool.text" => Icon::Text,
        "tool.text_box" | "library.symbol_draw_text_box" => Icon::TextBox,
        "tool.table" => Icon::Table,
        "tool.barcode" => Icon::Barcode,
        "tool.point" => Icon::Point,
        "tool.drill_map" | "tool.drill_chart" | "tool.drill_groups" => Icon::Via,
        "library.edit_symbol_pin_maps" => Icon::Pin,
        "library.prev_unit" | "library.next_unit" | "library.prev_part" | "library.next_part" | "edit.convert_stacked_pins" | "edit.explode_stacked_pin" | "library.flatten_symbol" | "library.push_pin_length" | "library.push_pin_name_size" | "library.push_pin_num_size" | "library.repair_footprint" | "library.check_footprint" | "library.show_footprint_users" | "library.symbol_fields_table" | "library.related_symbol_fields_table" | "library.footprint_fields_table" | "library.duplicate_increment_pads" | "library.export_symbol_svg" | "library.export_symbol_view" | "library.add_symbol_to_schematic" | "library.insert_footprint_to_board" | "library.save_library_as" | "library.save_library_as_packed" | "library.save_library_as_unpacked" | "library.save_symbol_as" | "library.save_symbol_copy_as" | "library.update_symbol_fields" | "library.open_directory" | "library.open_with_text_editor" | "library.new_library" | "library.add_library" | "library.pin_library" | "library.unpin_library" | "tools.manage_symbol_libraries" | "tools.manage_footprint_libraries" | "tools.manage_design_block_libraries" | "view.design_blocks" | "design_blocks.properties" | "design_blocks.delete" | "design_blocks.place" | "design_blocks.place_as_sheet" | "design_blocks.save_sheet" | "design_blocks.update_from_sheet" | "design_blocks.save_board" | "design_blocks.update_from_board" | "design_blocks.save_selection" | "design_blocks.update_from_selection" | "design_blocks.place_linked" | "design_blocks.save_to_linked" | "design_blocks.apply_layout" | "tools.configure_paths" | "library.explode_pad" | "library.recombine_pad" | "library.export_footprint_svg" | "library.next_symbol_tab" | "library.prev_symbol_tab" | "library.close_symbol_tab" | "library.next_footprint_tab" | "library.prev_footprint_tab" | "library.close_footprint_tab" | "library.export_symbol" | "library.import_symbol" | "library.export_footprint" | "library.import_footprint" | "library.toggle_pin_numbers" | "library.toggle_hidden_pins" | "library.toggle_hidden_fields" | "library.toggle_electrical_types" | "library.toggle_pin_alt_icons" | "library.toggle_synced_pins_mode" | "library.toggle_library_tree" | "library.hide_library_tree" | "library.focus_tree_search" | "library.toggle_pad_numbers" | "library.toggle_pad_display_mode" | "library.toggle_graphic_outlines" | "library.toggle_text_outlines" | "library.toggle_fp_auto_zoom" | "library.footprint_place_anchor" | "library.new_symbol" | "library.duplicate_symbol" | "library.derive_symbol" | "library.rename_symbol" | "library.delete_symbol" | "library.edit_part" | "library.footprint_properties" | "library.copy_symbol" | "library.cut_symbol" | "library.paste_symbol" | "library.symbol_draw_lines" | "library.symbol_draw_polygon" | "library.symbol_place_pin" | "library.symbol_place_text" | "library.symbol_place_anchor" | "library.new_footprint" | "library.duplicate_footprint" | "library.rename_footprint" | "library.delete_footprint" | "library.copy_footprint" | "library.cut_footprint" | "library.paste_footprint" => Icon::SymbolEditor,
        "library.pin_table" | "library.pad_table" => Icon::Table,
        "library.renumber_pads" => Icon::Annotate,
        "library.place_pad" | "library.place_tht_pad" | "library.place_smd_pad" | "library.place_npth_pad" | "library.place_paste_pad" | "tool.microwave_gap" | "tool.microwave_stub" | "tool.microwave_stub_arc" | "tool.microwave_inductor" | "tool.microwave_polygon" => Icon::Pad,
        "tool.stackup_table" | "tool.characteristics_table" => Icon::Table,
        "tool.picture" | "edit.convert_image_to_outlines" => Icon::Image,
        "tool.duplicate" => Icon::Duplicate,
        "edit.cut" => Icon::Cut,
        "edit.copy" | "edit.copy_text" | "edit.copy_by_point" => Icon::Copy,
        "edit.paste" | "edit.paste_special" => Icon::Paste,
        "select.group" => Icon::Group,
        "select.connection" | "select.net" | "select.not_net" => Icon::Select,
        "route.unroute" | "route.delete_full" => Icon::Delete,
        "route.width_next" | "route.width_previous" | "route.starting_width" | "route.square_pads" | "route.spread" | "route.spread_distance" | "route.spread_further" | "route.spread_closer" | "route.custom_sizes" | "route.corners_next" | "route.corners_45" | "route.corners_round_45" | "route.corners_90" | "route.corners_round_90" | "draw.thicker" | "draw.thinner" | "tune.wider" | "tune.narrower" | "tune.higher" | "tune.lower" | "route.attempt_finish" | "route.from_end" | "route.selected" | "route.selected_from_end" | "route.selected_alone" | "route.sketch" | "route.sketch_selected" => Icon::RouteTrack,
        "route.via_next" | "route.via_previous" => Icon::Via,
        "select.unconnected" | "select.grab" => Icon::Ratsnest,
        "tool.move_each" | "tool.move_by_point" | "tool.find_to_move" | "tool.pack_to_move" => Icon::Move,
        "layer.toggle" => Icon::Layers,
        "route.via_span_next" | "route.via_span_through" | "route.via_span_board" | "route.via_span_smallest" => Icon::ViaStack,
        "layer.pair" | "layer.next_pair" => Icon::LayerPair,
        "edit.move_point" | "edit.move_exactly" | "edit.position_relative" | "edit.interactive_offset" => Icon::Move,
        "edit.array" | "edit.array_circle" => Icon::Array,
        "edit.add_corner" | "edit.remove_corner" => Icon::BoardOutline,
        "board.drill_origin" | "board.drill_origin_reset" => Icon::Origin,
        "board.grid_origin" | "board.grid_origin_reset" => Icon::GridOrigin,
        "route.break" | "route.optimize" => Icon::RouteTrack,
        "wire.slice" => Icon::Cut,
        "edit.repeat" => Icon::Duplicate,
        "edit.autoplace" | "edit.autoplace_offboard" | "edit.autoplace_selected" => Icon::Align,
        "shape.merge" | "zone.merge" => Icon::Merge,
        "shape.to_zone" => Icon::Zone,
        "shape.to_tracks" => Icon::RouteTrack,
        "shape.create" | "shape.to_polygon" | "shape.to_outline" | "shape.to_rule_area" | "shape.to_lines" | "shape.to_arc" | "shape.keep" | "shape.simplify" | "shape.heal" | "shape.outset" | "shape.fillet" | "shape.chamfer" | "shape.dogbone" | "shape.trim" | "shape.extend_to" | "shape.extend" | "shape.subtract" | "shape.intersect" => Icon::Polygon,
        "zone.cutout" | "zone.similar" | "zone.duplicate" | "zone.raise" | "zone.lower" | "zone.top" | "zone.bottom" | "zone.unfill" | "zone.unfill_all" => Icon::Zone,
        "edit.tracks_vias" => Icon::RouteTrack,
        "edit.unused_pads" => Icon::Via,
        "edit.text_graphics" | "tools.text_variables" => Icon::Text,
        "edit.global_delete" => Icon::Delete,
        "edit.sheet_page" | "edit.add_top_sheet" => Icon::Sheet,
        "edit.cleanup_tracks" | "edit.cleanup_graphics" => Icon::Merge,
        "edit.swap_layers" => Icon::Layers,
        "edit.toggle_lock" | "edit.lock" | "edit.unlock" => Icon::Lock,
        "view.layer_next" | "view.layer_previous" | "view.layer_top" | "view.layer_bottom" | "route.to_next_layer" | "route.to_previous_layer" => Icon::Layers,
        id if id.starts_with("view.layer_inner_") => Icon::Layers,
        "route.apply_size" | "route.settings" => Icon::RouteTrack,
        "route.diff_pair_dimensions" => Icon::RouteDiffPair,
        "tune.settings" => Icon::TuneLength,
        "tool.dimension" | "tool.dimension_arrows" => Icon::Dimension,
        "tool.arc_center" | "tool.arc_ends_middle" | "tool.arc_ends_center" | "tool.arc_tangent" | "tool.arc_direction" | "tool.arc_next" | "tool.arc_turn" => Icon::Arc,
        "tool.arcs_next" | "tool.arcs_center" | "tool.arcs_radius" | "tool.arcs_ends" => Icon::Arc,
        "tool.measure" => Icon::Measure,
        "tool.mirror_vertical" | "edit.mirror_down" => Icon::MirrorVertical,
        "edit.mirror_across" | "edit.mirror_about" => Icon::Flip,
        "tool.lines_free" => Icon::AngleFree,
        "tool.lines_right" | "tool.posture" => Icon::Angle90,
        "tool.lines_eighth" | "tool.lines_next" => Icon::Angle45,
        "tool.properties" | "edit.pad" => Icon::Properties,
        "tools.em_simulator" | "tools.em_simulate_selected" => Icon::Simulate,
        "tools.annotate" | "tools.reannotate" | "edit.annotate_automatically" => Icon::Annotate,
        "tools.bom" | "tools.board_statistics" | "tools.repair_board" => Icon::Table,
        "tools.assign_footprints" => Icon::PlaceFootprint,
        "tools.update_pcb" => Icon::UpdatePcb,
        "tools.update_schematic" => Icon::UpdateSchematic,
        "tools.spice" | "sim.run" | "sim.stop" | "sim.probe" | "sim.tune" | "sim.edit_analysis" | "sim.user_defined_signals" | "sim.export_csv" | "sim.export_png" | "sim.export_to_clipboard" | "sim.export_plot_to_schematic" | "sim.toggle_legend" | "sim.toggle_cursors" | "sim.toggle_track_cursor" | "sim.toggle_smith_chart" | "sim.toggle_dotted_secondary" | "sim.toggle_dark_mode_plots" | "sim.toggle_probes" | "sim.toggle_tuner" | "sim.show_netlist" | "sim.toggle_console" | "sim.toggle_side_panel" | "sim.zoom_in_x" | "sim.zoom_out_x" | "sim.zoom_in_y" | "sim.zoom_out_y" | "sim.undo_zoom" | "sim.redo_zoom" | "sim.open_workbook" | "sim.save_workbook" | "sim.save_workbook_as" => Icon::Simulate,
        "tools.pcb_calculator" => Icon::Rules,
        "tools.migrate_3d_models" => Icon::View3d,
        "edit.replace" | "edit.change_symbol" | "tools.update_symbols" | "edit.change_footprint" | "tools.update_footprints" => Icon::Replace,
        "align.left"
        | "align.right"
        | "align.top"
        | "align.bottom"
        | "align.center_h"
        | "align.center_v"
        | "align.center_between_xy"
        | "align.center_between_x"
        | "align.center_between_y"
        | "align.grid" => Icon::Align,
        "distribute.h" | "distribute.v" | "distribute.gaps_h" | "distribute.gaps_v" => Icon::Distribute,
        "edit.find" | "edit.find_next" => Icon::Search,
        "view.cross_probe" => Icon::CrossProbe,
        "view.theme" => Icon::Contrast,
        "file.page_settings" => Icon::Sheet,
        "file.board_setup" | "file.schematic_setup" | "file.editing_options" => Icon::Settings,
        "inspect.erc" | "inspect.exclude_marker" => Icon::Erc,
        "inspect.drc" => Icon::Drc,
        "inspect.clearance" | "inspect.constraints" => Icon::Rules,
        "review.clear_focus" => Icon::Close,
        "review.zoom_focus" => Icon::ZoomSelection,
        "review.cycle_dim" => Icon::Contrast,
        "review.toggle_callouts" => Icon::Info,
        _ => Icon::Command,
    }
}

/// Render the Command Palette modal overlay when open.
pub fn render_command_palette(
    state: &CommandPaletteState,
    theme: &Theme,
    on_action: &UiCallback,
) -> impl IntoElement {
    if !state.is_open {
        return div();
    }

    let cb_close = on_action.clone();
    let matches = state.filtered();

    let mut list = div()
        .id("command-palette-scroll")
        .flex()
        .flex_col()
        .max_h(px(360.0))
        .overflow_y_scroll();
    if matches.is_empty() {
        list = list.child(
            div()
                .px_3()
                .py_3()
                .text_size(px(12.0))
                .text_color(theme.faint())
                .child("No matching commands"),
        );
    } else {
        for (idx, cmd) in matches.iter().take(24).enumerate() {
            let selected = idx == state.selected_index;
            let cmd_id = cmd.id.clone();
            let cb = on_action.clone();
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_1()
                    .cursor_pointer()
                    .bg(if selected {
                        theme.active()
                    } else {
                        theme.panel()
                    })
                    .hover(|s| s.bg(theme.hover()))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cb(UiAction::ExecuteCommand(cmd_id.clone()), window, cx);
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                icon(command_icon(&cmd.id))
                                    .size(px(14.0))
                                    .text_color(if selected {
                                        theme.accent()
                                    } else {
                                        theme.dim()
                                    }),
                            )
                            .child(
                                div()
                                    .px_1()
                                    .bg(theme.bg())
                                    .text_size(px(10.0))
                                    .text_color(theme.faint())
                                    .child(SharedString::from(cmd.category.clone())),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(theme.text())
                                    .child(SharedString::from(cmd.label.clone())),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.accent())
                            .child(SharedString::from(cmd.shortcut.clone())),
                    ),
            );
        }
    }

    let query_display = if state.query.is_empty() {
        "Type a KiCad command or hotkey (e.g. route, drc, F8)...".to_string()
    } else {
        state.query.clone()
    };

    div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_start()
        .justify_center()
        .pt(px(56.0))
        .bg(theme.overlay_backdrop())
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cb_close(UiAction::CloseCommandPalette, window, cx);
        })
        .child(
            div()
                .w(px(520.0))
                .flex()
                .flex_col()
                .bg(theme.panel())
                .border_1()
                .border_color(theme.rule())
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .bg(theme.raise())
                        .border_b_1()
                        .border_color(theme.line())
                        .text_size(px(12.0))
                        .text_color(if state.query.is_empty() {
                            theme.faint()
                        } else {
                            theme.text()
                        })
                        .child(icon(Icon::Search).size(px(14.0)).text_color(theme.accent()))
                        .child(crate::ui::caret::text(query_display, state.query.len())),
                )
                .child(list),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_filter_ranks_route_and_drc_queries() {
        let cmds = default_commands();
        let route = filter_commands("route", &cmds);
        assert!(!route.is_empty());
        assert_eq!(route[0].id, "tool.route");

        let drc = filter_commands("drc", &cmds);
        assert!(!drc.is_empty());
        assert_eq!(drc[0].id, "inspect.drc");

        let f8 = filter_commands("F8", &cmds);
        assert!(f8.iter().any(|c| c.id == "tools.update_pcb"));

        let spice = filter_commands("spice", &cmds);
        assert!(spice.iter().any(|c| c.id == "tools.spice"));
        assert_eq!(command_icon("tools.spice"), Icon::Simulate);

        // Scoped palette lists only matching prefix commands and clears scope on close/open.
        let mut pal = CommandPaletteState::default();
        pal.open_scoped("sim.");
        let scoped = pal.filtered();
        assert!(!scoped.is_empty());
        assert!(scoped.iter().all(|c| c.id.starts_with("sim.")));
        assert!(!scoped.iter().any(|c| c.id == "tool.delete"));
        pal.close();
        assert_eq!(pal.scope_prefix, None);
        pal.open();
        assert!(pal.filtered().iter().any(|c| c.id == "tool.delete"));
    }
}

#[test]
fn label_placement_and_conversion_share_distinct_icons() {
    for (kind, icon) in [
        ("label", Icon::Label),
        ("global_label", Icon::GlobalLabel),
        ("hier_label", Icon::HierLabel),
        ("class_flag", Icon::NetClass),
    ] {
        assert_eq!(command_icon(&format!("tool.{kind}")), icon);
        assert_eq!(command_icon(&format!("edit.to_{kind}")), icon);
    }
}
