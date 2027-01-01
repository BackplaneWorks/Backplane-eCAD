//! Changes to many items at once: Edit Tracks & Vias, Global Deletions, Swap Layers, and in
//! `arrange` those that put items in place. One form with ticks, lists and lines to type in does
//! them all, and says what it is about to change before it does.
use super::*;
use crate::engine::{Class, DruArea, DruRule, Line, NetSizes, Spot, dru_areas_from_lines, parse_dru_rules, resolve_track_width, resolve_via_size};
use board_setup::{Clip, TextBox};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use crate::editors::tools::Place;
use ui::{Icon, icon};

#[path = "arrange.rs"]
mod arrange;
#[path = "teardrops.rs"]
mod drops;
#[path = "pad.rs"]
mod pad;
#[path = "item_form.rs"]
mod item_form;
#[path = "cleanup.rs"]
mod cleanup;
#[path = "cleanup_drawings.rs"]
mod cleanup_drawings;
#[path = "match_properties.rs"]
pub(super) mod match_properties;
#[path = "options.rs"]
mod options;
mod grids;
mod layer_pairs;
mod bus_alias;
mod increment_annotations;
mod variant_manage;
mod edit_vertices;
mod zones_manager;
mod drill_groups;
mod footprint_fields;
mod manage_constraints;
mod symbol_rescue;
mod edit_lib_links;
mod find_by_properties;
mod set_variant_symbol;
mod save_symbol_as;
mod update_symbol_fields;
mod symbol_pin_maps;
pub(super) mod migrate_3d_models;
mod router_settings;
pub(super) mod tuning;
mod configure_paths;
mod import_fp_assignments;
mod new_library;
pub(in crate::editors::pane) use grids::GridOverrides;
pub(in crate::editors::pane) use variant_manage::VariantOp;
mod filter_items;
mod paste_special;
mod push_pad;
pub(super) use push_pad::HighlightMemory;
#[path = "reannotate.rs"]
mod reannotate;
#[path = "unused_pads.rs"]
mod unused_pads;
#[path = "renew.rs"]
mod renew;
#[path = "renew_parts.rs"]
mod renew_parts;
#[path = "convert.rs"]
mod convert;
#[path = "move_point.rs"]
mod move_point;
#[path = "outset.rs"]
mod outset;
#[path = "via_stacks.rs"]
mod via_stacks;
#[path = "stitching.rs"]
pub(super) mod stitching;
#[path = "text_graphics.rs"]
mod text_graphics;
#[path = "import_drawing.rs"]
mod import_drawing;
#[path = "append_layers_form.rs"]
pub(super) mod append_layers_form;
#[cfg(test)]
#[path = "dialog_parity_tests.rs"]
mod dialog_parity_tests;
#[cfg(test)]
#[path = "ellipse_arc_window_tests.rs"]
mod ellipse_arc_window_tests;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    Tracks,
    Delete,
    CleanUp,
    /// Edit Teardrops.
    Drops,
    /// Pad Properties.
    Pad,
    /// Properties of what is selected.
    Own,
    /// Cleanup Graphics.
    Neaten,
    /// Geographical Reannotate.
    Numbers,
    /// Outset Items.
    Outset,
    /// Create from Selection.
    Convert,
    /// Microvia stack properties.
    Stack,
    /// Generators Manager (`pcbnew.Generator.showManager`).
    Generators,
    /// Remove Unused Pads.
    Unused,
    /// Editing Options, which change no document.
    Options,
    /// Select Columns (`common.Control.selectColumns`).
    SelectColumns,
    /// What Match Properties copies, which changes no document.
    Matching,
    /// Edit Grids (`common.Control.editGrids`), which changes no document.
    Grids,
    /// Set Layer Pair, which changes only the project.
    Pairs,
    /// Map Layers before placing an appended board (`DIALOG_MAP_LAYERS`).
    AppendLayers,
    /// Paste Special.
    Special,
    /// Filter Selected Items.
    FilterItems,
    /// Push Pad Properties.
    PushPad,
    /// Swap Pad Nets (connected pads decision).
    SwapPadNets,
    /// Swap Gate Nets (connected pads decision).
    SwapGateNets,
    /// Group Properties (`common.Groups.groupProperties`).
    GroupProperties,
    /// Create Bus Alias (`eeschema.InteractiveEdit.createBusAlias`).
    BusAlias,
    /// Increment Annotations (`eeschema.EditorControl.incrementAnnotations`).
    IncrementAnnotations,
    /// Schematic Design Variant management (`add/remove/editDescription/rename/copy`).
    VariantManage(VariantOp),
    /// Edit Vertices (`pcbnew.InteractiveEdit.editVertices`).
    EditVertices,
    /// Zones Manager (`pcbnew.Control.zonesManager`).
    ZonesManager,
    /// Drill Groups (`pcbnew.InteractiveDrawing.showDrillGroups`).
    DrillGroups,
    /// Edit Footprint Fields (`pcbnew.EditorControl.editFootprintFields`).
    FootprintFields,
    /// Manage Geometric Constraints (`pcbnew.ConstraintEditor.manageConstraints`).
    ManageConstraints,
    /// Bulk Edit Symbol Library Links (`eeschema.EditorControl.editSymbolLibraryLinks`).
    EditLibLinks,
    /// Find by Properties (`pcbnew.EditorControl.findByProperties`).
    FindByProperties,
    /// Set Variant Symbol Override (`eeschema.InteractiveEdit.setVariantSymbol`).
    SetVariantSymbol,
    /// Save Symbol As / Save Symbol Copy As (`eeschema.SymbolLibraryControl.saveSymbolAs`, `saveSymbolCopyAs`).
    SaveSymbolAs(bool),
    /// Update Symbol Fields from parent (`eeschema.SymbolLibraryControl.updateSymbolFields`).
    UpdateSymbolFields,
    /// Edit Symbol Pin Maps (`eeschema.InteractiveEdit.editSymbolPinMaps`).
    EditSymbolPinMaps,
    /// Migrate 3D Models (`pcbnew.GlobalEdit.migrate3DModels`).
    Migrate3DModels,
    /// Interactive Router Settings (`pcbnew.InteractiveRouter.SettingsDialog`).
    RouterSettings,
    /// Differential Pair Dimensions (`pcbnew.InteractiveRouter.DiffPairDialog`).
    DiffPairDimensions,
    /// Length Tuning Settings (`pcbnew.LengthTuner.Settings`).
    TuneSettings,
    /// Configure Paths (`common.SuiteControl.configurePaths`).
    ConfigurePaths,
    /// New Library (`true`) / Add Library (`false`) (`common.Control.newLibrary`, `addLibrary`).
    NewLibrary(bool),
    /// Import Footprint Assignments (`eeschema.EditorControl.importFPAssignments`).
    ImportFpAssignments,
    /// Merge Table Cells (`common.TableEditor.mergeCells`).
    MergeTableCells,
    /// Edit Table (`pcbnew.TableEditor.editTable`).
    EditTable,
    /// Edit Simulation Command (`eeschema.Simulation.simAnalysisProperties`).
    SimAnalysis,
    /// Edit User-Defined Signals (`eeschema.Simulation.editUserDefinedSignals`).
    SimUserSignals,
    /// Microwave Polynomial Shape (`pcbnew.MicrowaveTool.createFunctionShape`).
    MicrowavePolygon,
    /// Convert Image to Outlines (`pcbnew`/`eeschema` `InteractiveDrawing.convertImageToOutlines`).
    ConvertImageToOutlines(bool),
    RepeatLayout,
    GeneratePlacementRuleAreas,
    /// Move Corner To, or Midpoint (`pcbnew.InteractiveEdit.moveCorner`, `moveMidpoint`).
    Point,
    Layers,
    Move,
    Relative,
    /// Interactive Offset Tool (`pcbnew.PositionRelative.interactiveOffsetTool`).
    InteractiveOffset,
    Array,
    /// The same form, on the circle.
    Ring,
    /// Texts and drawings.
    Ink,
    /// A drawing from a file.
    Import,
    /// Update Symbols from Library.
    Renew,
    /// Change Symbols.
    Exchange,
    /// Update Footprints from Library.
    RenewParts,
    /// Change Footprints.
    ExchangeParts,
}
impl Kind {
    fn title(self) -> (&'static str, Icon, &'static str) {
        match self {
            Self::Tracks => ("Edit Tracks & Vias", Icon::RouteTrack, "Apply"),
            Self::Drops => ("Edit Teardrops", Icon::Teardrop, "Apply"),
            Self::Pad => ("Pad Properties", Icon::Properties, "Apply"),
            Self::Own => ("Properties", Icon::Properties, "Apply"),
            Self::CleanUp => ("Cleanup Tracks & Vias", Icon::Merge, "Clean Up"),
            Self::Neaten => ("Cleanup Graphics", Icon::Merge, "Clean Up"),
            Self::Numbers => ("Geographical Reannotate", Icon::Annotate, "Renumber"),
            Self::Unused => ("Remove Unused Pads", Icon::Via, "Apply"),
            Self::Outset => ("Outset Items", Icon::Polygon, "Draw"),
            Self::Convert => ("Create from Selection", Icon::Polygon, "Create"),
            Self::Stack => ("Microvia Stack", Icon::ViaStack, "Apply"),
            Self::Generators => ("Generators Manager", Icon::Refresh, "Rebuild"),
            Self::Options => ("Editing Options", Icon::Settings, "Set"),
            Self::SelectColumns => ("Select Columns", Icon::Properties, "Apply"),
            Self::Matching => ("Match Properties Settings", Icon::Properties, "Set"),
            Self::Grids => ("Edit Grids", Icon::Grid, "Apply"),
            Self::Pairs => ("Set Layer Pair", Icon::LayerPair, "Set"),
            Self::AppendLayers => ("Map Layers", Icon::LayerPair, "Append"),
            Self::FilterItems => ("Filter Selected Items", Icon::Filter, "Filter"),
            Self::Special => ("Paste Special", Icon::Paste, "Paste"),
            Self::PushPad => ("Push Pad Properties", Icon::Pad, "Apply"),
            Self::SwapPadNets => ("Swap Pad Nets", Icon::Pad, "Apply"),
            Self::SwapGateNets => ("Swap Gate Nets", Icon::Pad, "Apply"),
            Self::GroupProperties => ("Group Properties", Icon::Properties, "Apply"),
            Self::BusAlias => ("Create Bus Alias", Icon::Bus, "Create"),
            Self::IncrementAnnotations => ("Increment Annotations From", Icon::Annotate, "Increment"),
            Self::VariantManage(op) => {
                let (title, ok) = op.title();
                (title, Icon::Properties, ok)
            }
            Self::EditVertices => ("Edit Vertices", Icon::Polygon, "Apply"),
            Self::ZonesManager => ("Zones Manager", Icon::Zone, "Apply"),
            Self::DrillGroups => ("Drill Groups", Icon::Via, "Apply"),
            Self::FootprintFields => ("Edit Footprint Fields", Icon::Bom, "Apply"),
            Self::ManageConstraints => ("Manage Geometric Constraints", Icon::Properties, "Apply"),
            Self::EditLibLinks => ("Edit Symbol Library Links", Icon::Replace, "Apply"),
            Self::FindByProperties => ("Find by Properties", Icon::Properties, "Select"),
            Self::SetVariantSymbol => ("Set Variant Symbol", Icon::Properties, "Apply"),
            Self::SaveSymbolAs(true) => ("Save Symbol As", Icon::SymbolEditor, "Save"),
            Self::SaveSymbolAs(false) => ("Save Symbol Copy As", Icon::SymbolEditor, "Save"),
            Self::UpdateSymbolFields => ("Update Symbol Fields", Icon::SymbolEditor, "Update"),
            Self::EditSymbolPinMaps => ("Edit Symbol Pin Maps", Icon::Pin, "Apply"),
            Self::Migrate3DModels => ("Migrate 3D Models", Icon::View3d, "Replace Models"),
            Self::RouterSettings => ("Interactive Router Settings", Icon::RouteTrack, "Apply"),
            Self::DiffPairDimensions => ("Differential Pair Dimensions", Icon::RouteDiffPair, "Apply"),
            Self::TuneSettings => ("Length Tuning Settings", Icon::TuneLength, "Apply"),
            Self::ConfigurePaths => ("Configure Paths", Icon::Settings, "Save"),
            Self::NewLibrary(true) => ("New Library", Icon::SymbolEditor, "Create"),
            Self::NewLibrary(false) => ("Add Library", Icon::SymbolEditor, "Add"),
            Self::ImportFpAssignments => ("Import Footprint Assignments", Icon::Import, "Apply"),
            Self::MergeTableCells => ("Merge Table Cells", Icon::Table, "Merge"),
            Self::EditTable => ("Edit Table", Icon::Table, "Apply"),
            Self::SimAnalysis => ("Edit Simulation Command", Icon::Simulate, "Apply"),
            Self::SimUserSignals => ("User-Defined Signals", Icon::Simulate, "Apply"),
            Self::MicrowavePolygon => ("Microwave Polynomial Shape", Icon::Pad, "Place"),
            Self::ConvertImageToOutlines(_) => ("Convert Image to Outlines", Icon::Image, "Convert"),
            Self::RepeatLayout => ("Repeat Layout", Icon::Copy, "Replicate"),
            Self::GeneratePlacementRuleAreas => ("Generate Placement Rule Areas", Icon::Keepout, "Generate"),
            Self::Delete => ("Global Deletions", Icon::Delete, "Delete"),
            Self::Layers => ("Swap Layers", Icon::Layers, "Swap"),
            Self::Move => ("Move Exactly", Icon::Move, "Move"),
            Self::Point => ("Move Point To", Icon::Move, "Move"),
            Self::Relative => ("Position Relative To", Icon::Move, "Move"),
            Self::InteractiveOffset => ("Offset Item", Icon::Move, "Move"),
            Self::Array | Self::Ring => ("Create Array", Icon::Array, "Create"),
            Self::Ink => ("Edit Text & Graphics", Icon::Text, "Apply"),
            Self::Import => ("Import Graphics", Icon::Import, "Import"),
            Self::Renew => ("Update Symbols from Library", Icon::Replace, "Update"),
            Self::Exchange => ("Change Symbols", Icon::Replace, "Change"),
            Self::RenewParts => ("Update Footprints from Library", Icon::Replace, "Update"),
            Self::ExchangeParts => ("Change Footprints", Icon::Replace, "Change"),
        }
    }
    /// It works on what is selected.
    fn places(self) -> bool {
        matches!(self, Self::Move | Self::Relative | Self::Array | Self::Ring)
    }
}

#[derive(Clone, Debug)]
enum Value {
    Head,
    Tick(bool),
    /// One of a list. The first is to leave it alone.
    One(Vec<String>, usize),
    Text(TextBox),
}
#[derive(Clone, Debug)]
struct Field {
    name: String,
    value: Value,
    /// Only while the list of this name is at this place.
    when: Option<(&'static str, usize)>,
}
impl Field {
    fn new(name: impl Into<String>, value: Value) -> Self {
        Self { name: name.into(), value, when: None }
    }
    /// A choice as it is shown. Nets are as they are read, `/` for the `{slash}` of the file.
    fn said(&self, choice: &str) -> String {
        if matches!(self.name.as_str(), "Net" | "On net" | "Guarded Net") { crate::engine::net_shown(choice) } else { choice.to_owned() }
    }
}

const VIA_FIELDS: [&str; 9] = [
    "Copper on",
    "Front tented",
    "Back tented",
    "Front covered",
    "Back covered",
    "Front plugged",
    "Back plugged",
    "Capped",
    "Filled",
];

#[derive(Clone, Copy)]
pub(super) enum Action {
    /// Tick it, open its list or type in it.
    Press(usize),
    Pick(usize),
    Apply,
    Cancel,
}

/// The list that is open, with what was typed to find something in it and the row the keys are on.
#[derive(Default)]
struct Open {
    typed: String,
    at: usize,
}

pub(super) struct Form {
    kind: Kind,
    path: PathBuf,
    revision: u64,
    unit: LengthUnit,
    lines: Vec<Line>,
    selected: BTreeSet<u64>,
    classes: HashMap<String, NetSizes>,
    dru_rules: Vec<DruRule>,
    dru_areas: Vec<DruArea>,
    /// Board design_settings/rules minima: [track_width, via_diameter, through_hole, microvia_diameter, microvia_drill].
    board_mins: [Option<f64>; 5],
    copper_layers: Vec<String>,
    pub(super) convert_image_uuid: Option<String>,
    pub(super) convert_image_layers: Vec<String>,
    pub(super) repeat_layout_channels: Vec<super::multichannel::ChannelInfo>,
    pub(super) generate_rule_area_candidates: Vec<super::multichannel::ChannelInfo>,
    /// The sizes from Board Setup.
    widths: Vec<f64>,
    vias: Vec<(f64, f64)>,
    fields: Vec<Field>,
    active: usize,
    open: Option<Open>,
    error: String,
    scroll: ScrollHandle,
    ground: arrange::Ground,
    interactive_offset: interactive_offset::InteractiveOffsetState,
    ink: text_graphics::Ink,
    drops: drops::Drops,
    pads: pad::Pads,
    own: item_form::Own,
    tidy: cleanup::Tidy,
    neat: cleanup_drawings::Neat,
    numbers: reannotate::Numbers,
    unused: unused_pads::Unused,
    brought: import_drawing::Brought,
    outset: outset::Outsets,
    point: move_point::Held,
    convert: convert::Converts,
    stacks: via_stacks::Stacks,
    generators: Vec<crate::engine::stitching::Generator>,
    symbols: renew::Symbols,
    parts: renew_parts::Parts,
    pairs: layer_pairs::Pairs,
    append_layers: append_layers_form::AppendLayersForm,
    matching: match_properties::Offered,
    bus_alias: bus_alias::BusAliasForm,
    variant_manage: variant_manage::VariantManageForm,
    edit_vertices: edit_vertices::EditVerticesForm,
    zones_manager: zones_manager::ZonesManagerForm,
    drill_groups: drill_groups::DrillGroupsForm,
    pub(super) footprint_fields: footprint_fields::FootprintFieldsForm,
    manage_constraints: manage_constraints::ManageConstraintsForm,
    edit_lib_links: edit_lib_links::EditLibLinksForm,
    find_by_props: find_by_properties::FindByPropertiesForm,
    set_variant_sym: set_variant_symbol::SetVariantSymbolForm,
    save_sym_as: save_symbol_as::SaveSymbolAsForm,
    update_sym_fields: update_symbol_fields::UpdateSymbolFieldsForm,
    sym_pin_maps: symbol_pin_maps::SymbolPinMapsForm,
    migrate_3d: migrate_3d_models::Migrate3DModelsForm,
    router_settings: router_settings::RouterSettingsForm,
    tuning: tuning::TuningForm,
    configure_paths: configure_paths::ConfigurePathsForm,
    import_fp: import_fp_assignments::ImportFpAssignmentsForm,
    new_lib: new_library::NewLibraryForm,
    merge_table: MergeTableCellsForm,
    edit_table: EditTableForm,
    clip: String,
    push_pad_mark: Option<crate::engine::Mark>,
    swap_pad_ids: Vec<u64>,
    swap_connected: Vec<String>,
    group_props: Option<(crate::engine::GroupPropertiesInfo, bool)>,
}

#[derive(Clone, Debug)]
struct MergeTableCellsForm {
    mark: Option<crate::engine::Mark>,
    table_id: u64,
    table: crate::editors::sexpr::Sexpr,
    is_pcb: bool,
}

impl Default for MergeTableCellsForm {
    fn default() -> Self {
        Self {
            mark: None,
            table_id: 0,
            table: crate::editors::sexpr::Sexpr::List(vec![]),
            is_pcb: true,
        }
    }
}

impl Form {
    fn lay_out_merge_table_cells(
        &mut self,
        data: MergeTableCellsForm,
        from: (usize, usize),
        to: (usize, usize),
    ) {
        use crate::engine::TableOp;
        self.text("From cell", TableOp::format_cell_ref(from.0, from.1, data.is_pcb));
        self.text("To cell", TableOp::format_cell_ref(to.0, to.1, data.is_pcb));
        self.merge_table = data;
        self.active = 0;
    }

    fn merge_table_cells_said(&self) -> Result<String, String> {
        use crate::engine::TableOp;
        let is_pcb = self.merge_table.is_pcb;
        let from_raw = match self.fields.first().map(|f| &f.value) {
            Some(Value::Text(tb)) => tb.text.as_str(),
            _ => "",
        };
        let to_raw = match self.fields.get(1).map(|f| &f.value) {
            Some(Value::Text(tb)) => tb.text.as_str(),
            _ => "",
        };
        let from = TableOp::parse_cell_ref(from_raw, is_pcb)?;
        let to = TableOp::parse_cell_ref(to_raw, is_pcb)?;
        let (r_min, r_max, c_min, c_max) =
            TableOp::expand_merge_bounds(&self.merge_table.table, from, to)?;
        let a = TableOp::format_cell_ref(r_min, c_min, is_pcb);
        let b = TableOp::format_cell_ref(r_max, c_max, is_pcb);
        let span_w = c_max - c_min + 1;
        let span_h = r_max - r_min + 1;
        let expanded = (r_min, r_max, c_min, c_max)
            != (from.0.min(to.0), from.0.max(to.0), from.1.min(to.1), from.1.max(to.1));
        let note = if expanded {
            " (expanded over overlapping merged cells)"
        } else {
            ""
        };
        Ok(format!("Will merge {a}:{b} ({span_w}×{span_h} cells){note}"))
    }
}

impl KicadBloodPane {
    fn open_merge_table_cells(&mut self) -> Result<(), String> {
        use crate::editors::sexpr;
        use crate::engine::TableOp;
        if !matches!(self.mode(), EditorMode::Pcb | EditorMode::Schematic) {
            return Err("Merge Table Cells is available in the PCB and Schematic editors.".into());
        }
        let is_pcb = self.mode() == EditorMode::Pcb;
        let (sheet, _) = self.picked()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first".into());
        }
        let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
        if ids.is_empty() {
            return Err("Select a single table first".into());
        }
        let table_id = sheet.doc.owner(ids[0])?;
        if !ids.iter().all(|&id| sheet.doc.owner(id).ok() == Some(table_id)) {
            return Err("Select cells from a single table first".into());
        }
        if sheet.doc.kind(table_id)?.1 {
            return Err("Selected table is locked.".into());
        }
        let uuid = sheet.doc.uuid(ids[0])?;
        let text = sheet.doc.text()?;
        let tree = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let table = tree
            .items()
            .iter()
            .skip(1)
            .find(|n| {
                matches!(n.key(), "table" | "drill_chart" | "stackup_table")
                    && (n.get("uuid").is_some_and(|u| u.arg(0) == uuid)
                        || n.get("cells").is_some_and(|c| {
                            c.all("table_cell")
                                .any(|tc| tc.get("uuid").is_some_and(|u| u.arg(0) == uuid))
                        }))
            })
            .cloned()
            .ok_or("Select a table first")?;
        let cell_coords: Vec<(usize, usize)> = ids
            .iter()
            .filter_map(|&id| sheet.doc.table_cell_grid_pos(id).map(|(_, r, c)| (r, c)))
            .collect();
        let (from, to) = if cell_coords.len() >= 2 {
            let r_min = cell_coords.iter().map(|&(r, _)| r).min().unwrap();
            let r_max = cell_coords.iter().map(|&(r, _)| r).max().unwrap();
            let c_min = cell_coords.iter().map(|&(_, c)| c).min().unwrap();
            let c_max = cell_coords.iter().map(|&(_, c)| c).max().unwrap();
            ((r_min, c_min), (r_max, c_max))
        } else {
            let (from, to, _, _) = TableOp::default_merge_range(&table, sheet.view.cursor)?;
            (from, to)
        };
        let mark = Some(sheet.doc.mark());
        let doc_path = sheet.doc.path().to_owned();
        let revision = sheet.doc.revision();

        let mut form = Form::new(Kind::MergeTableCells, doc_path, revision);
        form.lay_out_merge_table_cells(
            MergeTableCellsForm {
                mark,
                table_id,
                table,
                is_pcb,
            },
            from,
            to,
        );
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    fn apply_merge_table_cells(&mut self) -> Result<(), String> {
        use crate::engine::TableOp;
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let is_pcb = form.merge_table.is_pcb;
        let table_id = form.merge_table.table_id;
        let expected_mark = form.merge_table.mark;
        let from_raw = match form.fields.first().map(|f| &f.value) {
            Some(Value::Text(tb)) => tb.text.clone(),
            _ => String::new(),
        };
        let to_raw = match form.fields.get(1).map(|f| &f.value) {
            Some(Value::Text(tb)) => tb.text.clone(),
            _ => String::new(),
        };
        let from = TableOp::parse_cell_ref(&from_raw, is_pcb)?;
        let to = TableOp::parse_cell_ref(&to_raw, is_pcb)?;
        let (r_min, r_max, c_min, c_max) =
            TableOp::expand_merge_bounds(&form.merge_table.table, from, to)?;
        let a = TableOp::format_cell_ref(r_min, c_min, is_pcb);
        let b = TableOp::format_cell_ref(r_max, c_max, is_pcb);

        let (sheet, _) = self.picked()?;
        if expected_mark.is_some() && Some(sheet.doc.mark()) != expected_mark {
            return Err("The document changed while Merge Table Cells was open; reopen it.".into());
        }
        sheet.doc.edit_table(&[table_id], TableOp::MergeCells { from, to }, None)?;
        sheet.refresh()?;
        self.message = Some(format!("Merged table cells {a}:{b}"));
        Ok(())
    }

    pub(super) fn open_edit_table(&mut self) -> Result<(), String> {
        use crate::editors::sexpr;
        use crate::engine::TableOp;
        if !matches!(self.mode(), EditorMode::Pcb | EditorMode::Schematic) {
            return Err("Edit Table is available in the PCB and Schematic editors.".into());
        }
        let is_pcb = self.mode() == EditorMode::Pcb;
        let (sheet, _) = self.picked()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first".into());
        }
        let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
        if ids.is_empty() {
            return Err("Select a single table first".into());
        }
        let table_id = sheet.doc.owner(ids[0])?;
        if !ids.iter().all(|&id| sheet.doc.owner(id).ok() == Some(table_id)) {
            return Err("Select cells from a single table first".into());
        }
        if sheet.doc.kind(table_id)?.1 {
            return Err("Selected table is locked.".into());
        }
        let uuid = sheet.doc.uuid(ids[0])?;
        let text = sheet.doc.text()?;
        let tree = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let table = tree
            .items()
            .iter()
            .skip(1)
            .find(|n| {
                matches!(n.key(), "table" | "drill_chart" | "stackup_table")
                    && (n.get("uuid").is_some_and(|u| u.arg(0) == uuid)
                        || n.get("cells").is_some_and(|c| {
                            c.all("table_cell")
                                .any(|tc| tc.get("uuid").is_some_and(|u| u.arg(0) == uuid))
                        }))
            })
            .cloned()
            .ok_or("Select a table first")?;
        let (visible, widths, heights) = TableOp::extract_edit_data(&table)?;
        let mark = Some(sheet.doc.mark());
        let doc_path = sheet.doc.path().to_owned();
        let revision = sheet.doc.revision();
        let unit = self.ui.status_bar.unit();

        let mut form = Form::new(Kind::EditTable, doc_path, revision);
        form.unit = unit;
        form.lay_out_edit_table(
            EditTableForm {
                mark,
                table,
                is_pcb,
                cell_indices: visible.iter().map(|(idx, _, _, _)| *idx).collect(),
                col_count: widths.len(),
                row_count: heights.len(),
            },
            &visible,
            &widths,
            &heights,
        );
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    fn apply_edit_table(&mut self) -> Result<(), String> {
        use crate::engine::TableOp;
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let expected_mark = form.edit_table.mark;
        let (texts, widths, heights) = form.parsed_edit_table()?;
        let planned = TableOp::plan_edit_table(
            &form.edit_table.table,
            form.edit_table.is_pcb,
            &texts,
            &widths,
            &heights,
        )?;
        let (sheet, _) = self.picked()?;
        if expected_mark.is_some() && Some(sheet.doc.mark()) != expected_mark {
            return Err("The document changed while Edit Table was open; reopen it.".into());
        }
        let Some((updated, cc, cw, ch)) = planned else {
            self.message = Some("No table changes".into());
            return Ok(());
        };
        sheet.doc.rewrite("Edit Table", &[updated])?;
        sheet.refresh()?;
        let mut parts = Vec::new();
        if cc > 0 {
            parts.push(counted(cc, "cell"));
        }
        if cw > 0 {
            parts.push(counted(cw, "column width"));
        }
        if ch > 0 {
            parts.push(counted(ch, "row height"));
        }
        self.message = Some(format!("Updated table ({})", parts.join(", ")));
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct EditTableForm {
    mark: Option<crate::engine::Mark>,
    table: crate::editors::sexpr::Sexpr,
    is_pcb: bool,
    cell_indices: Vec<usize>,
    col_count: usize,
    row_count: usize,
}

impl Default for EditTableForm {
    fn default() -> Self {
        Self {
            mark: None,
            table: crate::editors::sexpr::Sexpr::List(vec![]),
            is_pcb: true,
            cell_indices: vec![],
            col_count: 0,
            row_count: 0,
        }
    }
}

impl Form {
    fn lay_out_edit_table(
        &mut self,
        data: EditTableForm,
        visible: &[(usize, usize, usize, String)],
        widths: &[f64],
        heights: &[f64],
    ) {
        use crate::engine::TableOp;
        let is_pcb = data.is_pcb;
        let unit = self.unit;
        self.head("Cells");
        for &(_, r, c, ref text) in visible {
            self.text(&TableOp::format_cell_ref(r, c, is_pcb), text.clone());
        }
        self.head("Column widths");
        for (c, &w) in widths.iter().enumerate() {
            self.text(&format!("Column {}", TableOp::column_letters(c)), tool_options::shown(w, unit));
        }
        self.head("Row heights");
        for (r, &h) in heights.iter().enumerate() {
            self.text(&format!("Row {}", r + usize::from(is_pcb)), tool_options::shown(h, unit));
        }
        self.edit_table = data;
        self.active = if self.fields.len() > 1 { 1 } else { 0 };
    }

    fn parsed_edit_table(&self) -> Result<(Vec<(usize, String)>, Vec<f64>, Vec<f64>), String> {
        use crate::engine::TableOp;
        let n_cells = self.edit_table.cell_indices.len();
        let n_cols = self.edit_table.col_count;
        let n_rows = self.edit_table.row_count;
        let mut texts = Vec::with_capacity(n_cells);
        for (i, &flat_idx) in self.edit_table.cell_indices.iter().enumerate() {
            let field_idx = 1 + i;
            let s = match self.fields.get(field_idx).map(|f| &f.value) {
                Some(Value::Text(tb)) => tb.text.clone(),
                _ => return Err("Missing cell text field".into()),
            };
            texts.push((flat_idx, s));
        }
        let col_base = 1 + n_cells + 1;
        let mut widths = Vec::with_capacity(n_cols);
        for c in 0..n_cols {
            let raw = match self.fields.get(col_base + c).map(|f| &f.value) {
                Some(Value::Text(tb)) => tb.text.as_str(),
                _ => return Err("Missing column width field".into()),
            };
            let v = parse_dim_in(raw, self.unit).map_err(|_| {
                format!(
                    "Column {} width '{}' must be a positive length.",
                    TableOp::column_letters(c),
                    raw.trim()
                )
            })?;
            widths.push(v);
        }
        let row_base = col_base + n_cols + 1;
        let base_row = usize::from(self.edit_table.is_pcb);
        let mut heights = Vec::with_capacity(n_rows);
        for r in 0..n_rows {
            let raw = match self.fields.get(row_base + r).map(|f| &f.value) {
                Some(Value::Text(tb)) => tb.text.as_str(),
                _ => return Err("Missing row height field".into()),
            };
            let v = parse_dim_in(raw, self.unit).map_err(|_| {
                format!(
                    "Row {} height '{}' must be a positive length.",
                    r + base_row,
                    raw.trim()
                )
            })?;
            heights.push(v);
        }
        Ok((texts, widths, heights))
    }

    fn edit_table_said(&self) -> Result<String, String> {
        use crate::engine::TableOp;
        let (texts, widths, heights) = self.parsed_edit_table()?;
        let Some((_, cc, cw, ch)) = TableOp::plan_edit_table(
            &self.edit_table.table,
            self.edit_table.is_pcb,
            &texts,
            &widths,
            &heights,
        )?
        else {
            return Ok("No changes".into());
        };
        let mut parts = Vec::new();
        if cc > 0 {
            parts.push(counted(cc, "cell"));
        }
        if cw > 0 {
            parts.push(counted(cw, "column width"));
        }
        if ch > 0 {
            parts.push(counted(ch, "row height"));
        }
        Ok(format!("Will update {}", parts.join(", ")))
    }
}

fn parse_dim_in(raw: &str, unit: LengthUnit) -> Result<f64, String> {
    let v = crate::engine::length_in(raw, unit)?;
    if v > 0.0 {
        Ok(v)
    } else {
        Err(format!("'{}' must be a positive length.", raw.trim()))
    }
}

const KEEP: &str = "leave as it is";
const CLASS: &str = "as the net class has it";

/// A size as it is shown and compared here.
fn mm(v: f64) -> String {
    tool_options::shown(v, LengthUnit::Mm)
}
fn counted(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// A new size and drill for a via, in an order that never has the drill wider than the via.
pub(super) fn via_sizes(id: u64, old_drill: f64, size: f64, drill: f64) -> [(u64, String, String); 2] {
    let size_is = (id, "Size".to_owned(), format!("{size} mm"));
    let drill_is = (id, "Drill".to_owned(), format!("{drill} mm"));
    if size > old_drill { [size_is, drill_is] } else { [drill_is, size_is] }
}

/// Tracks and vias at these sizes, as KiCad's Change Track Width has it: a microvia takes that of its net class.
/// Vias then have the same copper on all layers.
fn sized(l: &Line, width: f64, via: (f64, f64), micro: impl Fn(&Line) -> Option<(f64, f64)>) -> Vec<(u64, String, String)> {
    let (size, drill) = match l.class {
        Class::Track => return vec![(l.id, "Width".into(), format!("{width} mm"))],
        Class::Micro => match micro(l) {
            Some(sizes) => sizes,
            None => return vec![],
        },
        c if c.via() => via,
        _ => return vec![],
    };
    let alike = (l.id, "Sizes".to_owned(), "alike on all layers".to_owned());
    std::iter::once(alike).chain(via_sizes(l.id, l.drill, size, drill)).collect()
}

impl Form {
    fn new(kind: Kind, path: PathBuf, revision: u64) -> Self {
        Self {
            kind,
            path,
            revision,
            unit: LengthUnit::Mm,
            lines: vec![],
            selected: BTreeSet::new(),
            classes: HashMap::new(),
            dru_rules: vec![],
            dru_areas: vec![],
            board_mins: [None; 5],
            copper_layers: vec![],
            convert_image_uuid: None,
            convert_image_layers: vec![],
            repeat_layout_channels: vec![],
            generate_rule_area_candidates: vec![],
            widths: vec![],
            vias: vec![],
            fields: vec![],
            clip: String::new(),
            push_pad_mark: None,
            swap_pad_ids: vec![],
            swap_connected: vec![],
            group_props: None,
            active: 0,
            open: None,
            error: String::new(),
            scroll: ScrollHandle::new(),
            ground: Default::default(),
            interactive_offset: Default::default(),
            ink: Default::default(),
            drops: Default::default(),
            pads: Default::default(),
            own: Default::default(),
            tidy: Default::default(),
            neat: Default::default(),
            numbers: Default::default(),
            unused: Default::default(),
            brought: Default::default(),
            outset: Default::default(),
            point: Default::default(),
            convert: Default::default(),
            stacks: Default::default(),
            generators: vec![],
            symbols: Default::default(),
            parts: Default::default(),
            pairs: Default::default(),
            append_layers: Default::default(),
            matching: Default::default(),
            bus_alias: Default::default(),
            variant_manage: Default::default(),
            edit_vertices: Default::default(),
            zones_manager: Default::default(),
            drill_groups: Default::default(),
            footprint_fields: Default::default(),
            manage_constraints: Default::default(),
            edit_lib_links: Default::default(),
            find_by_props: Default::default(),
            set_variant_sym: Default::default(),
            save_sym_as: Default::default(),
            update_sym_fields: Default::default(),
            sym_pin_maps: Default::default(),
            migrate_3d: Default::default(),
            router_settings: Default::default(),
            tuning: Default::default(),
            configure_paths: Default::default(),
            import_fp: Default::default(),
            new_lib: Default::default(),
            merge_table: Default::default(),
            edit_table: Default::default(),
        }
    }
    fn tick(&mut self, name: impl Into<String>, on: bool) {
        self.fields.push(Field::new(name, Value::Tick(on)));
    }
    fn head(&mut self, name: &str) {
        self.fields.push(Field::new(name, Value::Head));
    }
    fn one(&mut self, name: impl Into<String>, first: &str, rest: impl IntoIterator<Item = String>) {
        let all = [first.to_owned()].into_iter().chain(rest).collect();
        self.fields.push(Field::new(name, Value::One(all, 0)));
    }
    fn is(&self, name: &str) -> bool {
        self.fields.iter().any(|f| f.name == name && matches!(f.value, Value::Tick(true)))
    }
    fn set_tick(&mut self, name: &str, to: bool) {
        if let Some(Field { value: Value::Tick(on), .. }) = self.fields.iter_mut().find(|f| f.name == name && matches!(f.value, Value::Tick(_))) {
            *on = to;
        }
    }
    /// What was chosen, unless that is the first of the list.
    fn chosen(&self, name: &str) -> Option<&str> {
        self.fields.iter().find(|f| f.name == name).and_then(|f| match &f.value {
            Value::One(all, i) if *i > 0 => Some(all[*i].as_str()),
            _ => None,
        })
    }

    fn shows(&self, i: usize) -> bool {
        if self.kind == Kind::EditSymbolPinMaps && !self.symbol_pin_maps_shows(i) {
            return false;
        }
        if self.kind == Kind::FilterItems && !self.filter_shows(i) {
            return false;
        }
        self.fields[i].when.is_none_or(|(name, at)| self.fields.iter().any(|f| f.name == name && matches!(f.value, Value::One(_, now) if now == at)))
    }

    fn lay_out(&mut self, layers: &[(String, bool)]) {
        let copper = || layers.iter().filter(|l| l.1).map(|l| l.0.clone());
        let used = |of: &dyn Fn(&Line) -> Option<String>| self.lines.iter().filter_map(of).collect::<BTreeSet<_>>();
        let count = |c: Class| self.lines.iter().filter(|l| l.class == c).count();
        match self.kind {
            Kind::Tracks => {
                let unit = self.unit;
                let shown = |v: f64| tool_options::shown(v, unit);
                let nets = used(&|l| (l.class == Class::Track || l.class.via()).then(|| l.net.clone()).filter(|n| !n.is_empty()));
                let classes: BTreeSet<String> = self.classes.values().map(|c| c.class.clone()).filter(|c| !c.is_empty()).collect();
                let sizes = |via: bool| {
                    let mut all: Vec<f64> = self.lines.iter().filter(|l| if via { l.class.via() } else { l.class == Class::Track }).map(|l| l.size).collect();
                    all.sort_by(f64::total_cmp);
                    all.dedup();
                    all.into_iter().map(shown).collect::<Vec<_>>()
                };
                let (widths, vias) = (sizes(false), sizes(true));
                let found = VIAS.map(|(c, name)| (count(c), name));
                let tracks = count(Class::Track);
                self.head("What to change");
                self.tick("Tracks", tracks > 0);
                for (n, name) in found {
                    if n > 0 || name == VIAS[0].1 {
                        self.tick(name, n > 0);
                    }
                }
                self.head("Only those");
                if !self.selected.is_empty() {
                    self.tick("Selected now", false);
                }
                self.one("On net", "any", nets);
                self.one("In net class", "any", classes);
                self.one("On layer", "any", copper());
                self.one("With track width", "any", widths);
                self.one("With via size", "any", vias);
                self.head("Change to");
                let own: Vec<String> = [CLASS.to_owned()].into_iter().chain(self.widths.iter().map(|w| shown(*w))).collect();
                self.one("Track width", KEEP, own);
                let own: Vec<String> = [CLASS.to_owned()].into_iter().chain(self.vias.iter().map(|(s, d)| format!("{} / {}", shown(*s), shown(*d)))).collect();
                self.one("Via size / drill", KEEP, own);
                self.one("Track layer", KEEP, copper());
                for key in VIA_FIELDS {
                    self.one(key, KEEP, crate::engine::pads::via_choices(key, &[]));
                }
            }
            Kind::Delete => {
                let found = SORTS.map(|(name, is)| (self.lines.iter().filter(|l| is(l)).count(), name));
                self.head("What to delete");
                self.tick(ALL, false);
                for (n, name) in found {
                    if n > 0 {
                        self.tick(name, false);
                    }
                }
                self.head("Only those");
                self.one("On layer", "any", layers.iter().map(|l| l.0.clone()));
                self.head("Lock filters");
                for label in LOCK_FILTERS {
                    if label == DEFAULT_LOCK || self.lines.iter().any(|l| lock_filter(l.class) == label) {
                        let choices = ["unlocked only", "locked only", "both"];
                        if label == DEFAULT_LOCK {
                            self.one(label, choices[0], choices[1..].iter().copied().map(String::from));
                        } else {
                            self.one(label, "use default", choices.map(String::from));
                        }
                    }
                }
            }
            Kind::CleanUp => self.lay_out_cleanup(copper()),
            Kind::Drops => self.lay_out_drops(copper()),
            Kind::Pad => self.lay_out_pad(),
            Kind::Own => {}
            Kind::Neaten => self.lay_out_neat(),
            Kind::Unused => self.lay_out_unused(),
            // Laid out where the grid is known.
            Kind::Numbers | Kind::Outset | Kind::Convert | Kind::Stack | Kind::Generators | Kind::Options | Kind::SelectColumns | Kind::Matching | Kind::Grids | Kind::Pairs | Kind::AppendLayers | Kind::Special | Kind::FilterItems | Kind::PushPad | Kind::SwapPadNets | Kind::SwapGateNets | Kind::GroupProperties | Kind::BusAlias | Kind::IncrementAnnotations | Kind::VariantManage(_) | Kind::EditVertices | Kind::ZonesManager | Kind::DrillGroups | Kind::FootprintFields | Kind::ManageConstraints | Kind::EditLibLinks | Kind::FindByProperties | Kind::SetVariantSymbol | Kind::SaveSymbolAs(_) | Kind::UpdateSymbolFields | Kind::EditSymbolPinMaps | Kind::Migrate3DModels | Kind::RouterSettings | Kind::DiffPairDimensions | Kind::TuneSettings | Kind::ConfigurePaths | Kind::NewLibrary(_) | Kind::ImportFpAssignments | Kind::MergeTableCells | Kind::EditTable | Kind::SimAnalysis | Kind::SimUserSignals | Kind::MicrowavePolygon | Kind::ConvertImageToOutlines(_) | Kind::RepeatLayout | Kind::GeneratePlacementRuleAreas | Kind::Point => {}
            Kind::Layers => {
                for (group, on) in [("Copper", true), ("Other layers", false)] {
                    self.head(group);
                    for (name, _) in layers.iter().filter(|l| l.1 == on) {
                        let others = layers.iter().filter(|l| l.1 == on && l.0 != *name).map(|l| l.0.clone());
                        self.one(name.clone(), "stays", others);
                    }
                }
            }
            _ => self.lay_out_places(),
        }
        // The first to type in, where there is one.
        let first = |is: fn(&Value) -> bool| (0..self.fields.len()).find(|&i| self.shows(i) && is(&self.fields[i].value));
        self.active = first(|v| matches!(v, Value::Text(_))).or_else(|| first(|v| !matches!(v, Value::Head))).unwrap_or(0);
    }

    /// The tracks and vias that the filters let through.
    fn meant(&self) -> impl Iterator<Item = &Line> {
        self.lines.iter().filter(|l| {
            let class = match l.class {
                Class::Track => self.is("Tracks"),
                c => VIAS.iter().any(|v| v.0 == c && self.is(v.1)),
            };
            class
                && (!self.is("Selected now") || self.selected.contains(&l.id))
                && self.chosen("On net").is_none_or(|n| l.net == n)
                && self.chosen("In net class").is_none_or(|c| self.classes.get(&l.net).is_some_and(|k| k.class == c))
                // A via counts by the layer it starts on, as in KiCad.
                && self.chosen("On layer").is_none_or(|y| l.layers.first().is_some_and(|f| f == y))
                && (l.class != Class::Track || self.chosen("With track width").is_none_or(|w| tool_options::shown(l.size, self.unit) == w))
                && (l.class == Class::Track || self.chosen("With via size").is_none_or(|s| tool_options::shown(l.size, self.unit) == s))
        })
    }
    fn new_width(&self, l: &Line) -> Option<f64> {
        match self.chosen("Track width")? {
            CLASS => {
                let info = self.classes.get(&l.net);
                let class_name = info.map_or("Default", |c| c.class.as_str());
                resolve_track_width(
                    &self.dru_rules,
                    l,
                    class_name,
                    info.and_then(|c| c.width),
                    self.board_mins[0],
                    &self.dru_areas,
                )
            }
            text => self.widths.iter().copied().find(|w| tool_options::shown(*w, self.unit) == text),
        }
    }
    /// The size and drill that its net class asks of a via, within what the rules allow.
    fn class_via(&self, l: &Line) -> Option<(f64, f64)> {
        let info = self.classes.get(&l.net);
        let class_name = info.map_or("Default", |c| c.class.as_str());
        let (base, mins) = if l.class == Class::Micro {
            (info.and_then(|c| c.micro), (self.board_mins[3], self.board_mins[4]))
        } else {
            (info.and_then(|c| c.via), (self.board_mins[1], self.board_mins[2]))
        };
        resolve_via_size(&self.dru_rules, l, class_name, base, mins, &self.copper_layers, &self.dru_areas)
    }
    /// What makes the selected tracks and vias these sizes.
    pub(super) fn resized(&self, width: f64, via: (f64, f64)) -> Vec<(u64, String, String)> {
        self.lines.iter().filter(|l| self.selected.contains(&l.id)).flat_map(|l| sized(l, width, via, |l| self.class_via(l))).collect()
    }
    fn new_via(&self, l: &Line) -> Option<(f64, f64)> {
        match self.chosen("Via size / drill")? {
            CLASS => self.class_via(l),
            // A microvia only ever has the size of its class when a fixed via preset is chosen.
            _ if l.class == Class::Micro => self.classes.get(&l.net)?.micro,
            text => self.vias.iter().copied().find(|(s, d)| format!("{} / {}", tool_options::shown(*s, self.unit), tool_options::shown(*d, self.unit)) == text),
        }
    }
    /// The edit, and in words what it does to how many. An error when there is nothing to do.
    fn edit(&self) -> Result<(Edit, String), String> {
        let differs = |a: f64, b: f64| (a - b).abs() > 1e-7;
        match self.kind {
            Kind::Tracks => {
                if ["Track width", "Via size / drill", "Track layer"].into_iter().chain(VIA_FIELDS).all(|n| self.chosen(n).is_none()) {
                    return Err("Choose what to change them to".into());
                }
                let (mut changes, mut tracks, mut vias) = (vec![], 0, 0);
                for l in self.meant() {
                    let before = changes.len();
                    if l.class == Class::Track {
                        if let Some(w) = self.new_width(l).filter(|w| differs(*w, l.size)) {
                            changes.push((l.id, "Width".to_owned(), format!("{w} mm")));
                        }
                        if let Some(y) = self.chosen("Track layer").filter(|y| l.layers.first().is_none_or(|f| f != y)) {
                            changes.push((l.id, "Layer".to_owned(), y.to_owned()));
                        }
                        tracks += usize::from(changes.len() > before);
                    } else {
                        if let Some((s, d)) = self.new_via(l).filter(|v| differs(v.0, l.size) || differs(v.1, l.drill)) {
                            changes.extend(via_sizes(l.id, l.drill, s, d));
                        }
                        for key in VIA_FIELDS {
                            if let Some(value) = self.chosen(key) {
                                changes.push((l.id, key.to_owned(), value.to_owned()));
                            }
                        }
                        vias += usize::from(changes.len() > before);
                    }
                }
                let what = match (tracks, vias) {
                    (0, 0) => return Err("Nothing to change: no track or via is meant, or they are like that already".into()),
                    (t, 0) => counted(t, "track"),
                    (0, v) => counted(v, "via"),
                    (t, v) => format!("{} and {}", counted(t, "track"), counted(v, "via")),
                };
                Ok((Edit::SetProperties { changes }, format!("{what} will change")))
            }
            Kind::Delete => {
                let all = self.is(ALL);
                let layer = self.chosen("On layer").filter(|_| !all);
                let default = self.chosen(DEFAULT_LOCK);
                let mut filtered = false;
                let (mut ids, mut left) = (vec![], 0);
                let mut parts: BTreeMap<usize, usize> = BTreeMap::new();
                for l in &self.lines {
                    let sort = SORTS.iter().position(|s| s.1(l));
                    let ticked = sort.is_some_and(|s| self.is(SORTS[s].0));
                    if !all && (!ticked || layer.is_some_and(|y| !l.on(y))) {
                        continue;
                    }
                    let meant = match self.chosen(lock_filter(l.class)).or(default) {
                        Some("locked only") => l.locked,
                        Some("both") => true,
                        _ => !l.locked,
                    };
                    if !meant {
                        filtered = true;
                        left += usize::from(l.locked);
                        continue;
                    }
                    ids.push(l.id);
                    *parts.entry(sort.unwrap_or(SORTS.len())).or_default() += 1;
                }
                if ids.is_empty() {
                    return Err(if filtered { "No items match the lock filters" } else { "Tick what to delete" }.into());
                }
                let names = parts.into_iter().map(|(s, n)| counted(n, ONE.get(s).unwrap_or(&"other item")));
                let left = if left > 0 { format!(". {} {}", counted(left, "locked item"), if left == 1 { "stays" } else { "stay" }) } else { String::new() };
                Ok((Edit::Delete { ids }, format!("Deletes {}{left}", names.collect::<Vec<_>>().join(", "))))
            }
            Kind::Layers => {
                let to: BTreeMap<String, String> = self.fields.iter().filter_map(|f| Some((f.name.clone(), self.chosen(&f.name)?.to_owned()))).collect();
                if to.is_empty() {
                    return Err("Choose where a layer goes".into());
                }
                let moved = |l: &Line| !matches!(l.class, Class::Through | Class::Footprint)
                    // The mask over an exposed track goes where its copper does.
                    && l.layers.iter().any(|y| to.contains_key(y) && (l.class != Class::Track || y.ends_with(".Cu")));
                let n = self.lines.iter().filter(|l| moved(l)).count();
                if n == 0 {
                    return Err("Nothing is on these layers".into());
                }
                let mut twice = to.clone();
                twice.retain(|_, t| !to.contains_key(t));
                let onto: Vec<&str> = twice.values().map(String::as_str).collect();
                let onto = if onto.is_empty() { String::new() } else { format!(". What is on {} stays there too", onto.join(", ")) };
                Ok((Edit::SwapLayers { to }, format!("{} on these layers{onto}", counted(n, "item"))))
            }
            Kind::CleanUp => self.tidy_edit(),
            Kind::Drops => self.drops_edit(),
            Kind::Pad => self.pad_edit(),
            Kind::Own => self.own_edit(),
            Kind::Neaten => self.neat_edit(),
            Kind::Numbers => self.numbers_edit(),
            Kind::Unused => self.unused_edit(),
            Kind::Outset => self.outset_edit(),
            Kind::Point => self.point_edit(),
            Kind::Convert => self.convert_edit(),
            Kind::Stack => self.stack_edit(),
            Kind::Generators => self.generators_edit(),
            Kind::Options | Kind::SelectColumns | Kind::Matching | Kind::Grids | Kind::Pairs | Kind::AppendLayers | Kind::Special | Kind::FilterItems | Kind::PushPad | Kind::SwapPadNets | Kind::SwapGateNets | Kind::GroupProperties | Kind::BusAlias | Kind::IncrementAnnotations | Kind::VariantManage(_) | Kind::EditVertices | Kind::ZonesManager | Kind::DrillGroups | Kind::FootprintFields | Kind::ManageConstraints | Kind::EditLibLinks | Kind::FindByProperties | Kind::SetVariantSymbol | Kind::SaveSymbolAs(_) | Kind::UpdateSymbolFields | Kind::EditSymbolPinMaps | Kind::Migrate3DModels | Kind::RouterSettings | Kind::DiffPairDimensions | Kind::TuneSettings | Kind::ConfigurePaths | Kind::NewLibrary(_) | Kind::ImportFpAssignments | Kind::MergeTableCells | Kind::EditTable | Kind::SimAnalysis | Kind::SimUserSignals | Kind::MicrowavePolygon | Kind::ConvertImageToOutlines(_) | Kind::RepeatLayout | Kind::GeneratePlacementRuleAreas | Kind::Renew | Kind::Exchange | Kind::RenewParts | Kind::ExchangeParts => Err("These are not one edit".into()),
            _ => self.place(),
        }
    }

    /// What of the open list goes with what was typed.
    fn found(&self) -> Vec<usize> {
        let Some((open, field)) = self.open.as_ref().zip(self.fields.get(self.active)) else { return vec![] };
        let Value::One(all, _) = &field.value else { return vec![] };
        let words = field.said(&open.typed).to_lowercase();
        let fits = (0..all.len()).filter(|&i| field.said(&all[i]).to_lowercase().contains(words.trim()));
        fits.chain(self.new_net().map(|_| all.len())).collect()
    }
    /// The net that was typed for copper, when there is none of that name yet. It comes after the others in the list.
    fn new_net(&self) -> Option<String> {
        let (open, field) = self.open.as_ref().zip(self.fields.get(self.active))?;
        let Value::One(all, _) = &field.value else { return None };
        let name = open.typed.trim();
        let there = || all.iter().any(|n| field.said(n) == field.said(name));
        let takes = self.kind == Kind::Pad || self.takes_new_net();
        (takes && field.name == pad::NET && !name.is_empty() && !there()).then(|| name.to_owned())
    }
    fn press(&mut self, i: usize) {
        self.active = i;
        let was = self.open.take();
        match &mut self.fields[i].value {
            Value::Tick(on) => {
                *on = !*on;
                if self.kind == Kind::FilterItems {
                    self.pressed_filter(i);
                }
            }
            Value::Text(text) => *text = TextBox::line(std::mem::take(&mut text.text)),
            Value::One(_, at) if was.is_none() => self.open = Some(Open { typed: String::new(), at: *at }),
            _ => {}
        }
    }
    /// Where a field is in the list as it is drawn: hidden fields have no row there.
    fn drawn_at(&self, i: usize) -> usize {
        (0..i).filter(|&i| self.shows(i)).count()
    }
    fn step(&mut self, back: bool) {
        self.open = None;
        let n = self.fields.len();
        for _ in 0..n {
            self.active = (self.active + if back { n - 1 } else { 1 }) % n;
            if self.shows(self.active) && !matches!(self.fields[self.active].value, Value::Head) {
                break;
            }
        }
        if let Value::Text(text) = &mut self.fields[self.active].value {
            *text = TextBox::line(std::mem::take(&mut text.text));
        }
        self.scroll.scroll_to_item(self.drawn_at(self.active));
    }
    fn turn(&mut self, back: bool) {
        if let Value::One(all, at) = &mut self.fields[self.active].value {
            *at = (*at + if back { all.len() - 1 } else { 1 }) % all.len();
        }
        if self.kind == Kind::EditSymbolPinMaps && self.active == 0 {
            self.sync_symbol_pin_maps_selection();
        }
        if self.kind == Kind::InteractiveOffset {
            self.sync_interactive_offset_polar();
        }
    }
    fn pick(&mut self, to: usize) {
        let new = self.new_net();
        if let Value::One(all, at) = &mut self.fields[self.active].value {
            if to == all.len() {
                all.extend(new);
            }
            *at = to.min(all.len() - 1);
        }
        self.open = None;
        if self.kind == Kind::EditSymbolPinMaps && self.active == 0 {
            self.sync_symbol_pin_maps_selection();
        }
        if self.kind == Kind::InteractiveOffset {
            self.sync_interactive_offset_polar();
        }
    }
    /// What a key does. `Some` for what the whole form has to do.
    fn key(&mut self, key: &str, shift: bool, typed: Option<&str>) -> Option<Action> {
        let found = self.found();
        if let Some(open) = &mut self.open {
            match key {
                "escape" => self.open = None,
                "enter" | "tab" => match found.get(open.at) {
                    Some(&to) => self.pick(to),
                    None => self.open = None,
                },
                "down" => open.at = (open.at + 1).min(found.len().saturating_sub(1)),
                "up" => open.at = open.at.saturating_sub(1),
                "backspace" => {
                    open.typed.pop();
                    open.at = 0;
                }
                _ => if let Some(text) = typed {
                    open.typed.push_str(text);
                    open.at = 0;
                },
            }
            return None;
        }
        match key {
            "escape" => return Some(Action::Cancel),
            "enter" => return Some(Action::Apply),
            "tab" | "down" => self.step(key == "tab" && shift),
            "up" => self.step(true),
            "space" => self.press(self.active),
            "left" | "right" => self.turn(key == "left"),
            _ => if let (Some(text), Value::One(..)) = (typed, &self.fields[self.active].value) {
                self.open = Some(Open { typed: text.into(), at: 0 });
            },
        }
        None
    }
}

const VIAS: [(Class, &str); 4] =
    [(Class::Through, "Through vias"), (Class::Micro, "Microvias"), (Class::Blind, "Blind vias"), (Class::Buried, "Buried vias")];

const ALL: &str = "Everything on the board";
const DEFAULT_LOCK: &str = "Default";
const LOCK_FILTERS: [&str; 5] = [DEFAULT_LOCK, "Drawing locks", "Track locks", "Via locks", "Footprint locks"];

fn lock_filter(class: Class) -> &'static str {
    match class {
        Class::Shape => "Drawing locks",
        Class::Track => "Track locks",
        Class::Footprint => "Footprint locks",
        via if via.via() => "Via locks",
        _ => DEFAULT_LOCK,
    }
}

type Sort = (&'static str, fn(&Line) -> bool);
/// What can be deleted, in KiCad's sorts. Drawings on copper are only in "everything".
const SORTS: [Sort; 8] = [
    ("Zones", |l| l.class == Class::Zone),
    ("Teardrops", |l| l.class == Class::Teardrop),
    ("Drawings", |l| l.class == Class::Shape && l.layers.iter().any(|y| !y.ends_with(".Cu") && y != "Edge.Cuts")),
    ("Board outline", |l| l.class == Class::Shape && l.on("Edge.Cuts")),
    ("Texts", |l| l.class == Class::Text),
    ("Footprints", |l| l.class == Class::Footprint),
    ("Tracks", |l| l.class == Class::Track),
    ("Vias", |l| l.class.via()),
];
/// One of each sort.
const ONE: [&str; SORTS.len()] = ["zone", "teardrop", "drawing", "outline drawing", "text", "footprint", "track", "via"];

impl Form {
    pub(super) fn new_select_columns(columns: &[(String, bool)]) -> Self {
        let mut form = Self::new(Kind::SelectColumns, PathBuf::new(), 0);
        form.head("Columns");
        for (label, on) in columns {
            form.tick(label, *on);
        }
        form.settle();
        form
    }

    pub(super) fn select_columns_ticks(&self) -> Vec<(String, bool)> {
        self.fields
            .iter()
            .filter_map(|f| match f.value {
                Value::Tick(on) => Some((f.name.clone(), on)),
                _ => None,
            })
            .collect()
    }

    pub(super) fn select_columns_said(&self) -> String {
        let ticks = self.select_columns_ticks();
        let shown = ticks.iter().filter(|(_, on)| *on).count();
        format!("{shown} of {} columns selected", ticks.len())
    }
}

impl KicadBloodPane {
    pub(super) fn open_bulk(&mut self, kind: Kind) -> Result<(), String> {
        match kind {
            Kind::Ink => return self.open_ink(),
            Kind::Renew | Kind::Exchange => return self.open_symbols(None),
            Kind::RenewParts | Kind::ExchangeParts => return self.open_parts(None),
            Kind::Import => return self.open_import(),
            Kind::Pad => return self.open_pad(),
            Kind::Own if self.mode() == EditorMode::Pcb && !self.sheet()?.tools.busy() && self.open_stack_at()? => return Ok(()),
            Kind::Own if self.mode() == EditorMode::Pcb && self.open_tuning_at()? => return Ok(()),
            Kind::Own => return self.open_own(),
            Kind::Outset => return self.open_outset(),
            Kind::Convert => return self.open_convert(),
            Kind::Stack => return self.open_stack(None, vec![]),
            Kind::Generators => return self.open_generators(),
            Kind::Options => return self.open_options(),
            Kind::SelectColumns => return self.open_select_columns(),
            Kind::Matching => return self.open_matching(),
            Kind::Grids => return self.open_grids(),
            Kind::Pairs => return self.open_pairs(),
            Kind::AppendLayers => return Err("Use Append Board to map layers".into()),
            Kind::FilterItems => return self.open_filter_items(),
            Kind::Special => return Err("Paste Special starts from the clipboard".into()),
            Kind::PushPad => return self.open_push_pad(),
            Kind::SwapPadNets => return self.run_swap_pad_nets(),
            Kind::SwapGateNets => return self.run_swap_gate_nets(),
            Kind::GroupProperties => return self.open_group_props(),
            Kind::BusAlias => return self.open_bus_alias(),
            Kind::IncrementAnnotations => return self.open_increment_annotations(),
            Kind::VariantManage(op) => return self.open_variant_manage(op),
            Kind::EditVertices => return self.open_edit_vertices(),
            Kind::ZonesManager => return self.open_zones_manager(),
            Kind::DrillGroups => return self.open_drill_groups(),
            Kind::FootprintFields => return self.open_footprint_fields(),
            Kind::ManageConstraints => return self.open_manage_constraints(),
            Kind::Point => return self.open_move_point(),
            Kind::EditLibLinks => return self.open_edit_lib_links(),
            Kind::FindByProperties => return self.open_find_by_properties(),
            Kind::SetVariantSymbol => return self.open_set_variant_symbol(),
            Kind::MergeTableCells => return self.open_merge_table_cells(),
            Kind::EditTable => return self.open_edit_table(),
            Kind::SimAnalysis => return self.open_sim_analysis(),
            Kind::SimUserSignals => return self.open_sim_user_signals(),
            _ => {}
        }
        if self.mode() != EditorMode::Pcb {
            return Err("This works on a board".into());
        }
        // As in KiCad what is under the cursor, when nothing is selected.
        if kind.places() && self.sheet()?.tools.selection.is_empty() && !self.sheet()?.tools.busy() {
            let (sheet, filter) = self.picked()?;
            let (tools, mut pick) = sheet.picking(filter);
            tools.asked(&mut pick);
        }
        if matches!(kind, Kind::Move | Kind::Relative) {
            self.leave_locked()?;
        }
        let unit = self.ui.status_bar.unit();
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        let path = sheet.doc.path().to_owned();
        let mut ground = arrange::Ground::default();
        if kind.places() {
            let chosen: Vec<u64> = sheet.tools.selection.iter().copied().collect();
            if kind == Kind::Relative && !chosen.iter().any(|id| !crate::engine::is_piece(*id) && sheet.doc.kind(*id).is_ok_and(|k| k.0 == "footprint")) {
                let pads: Vec<u64> = chosen.into_iter().filter(|id| crate::engine::is_pad(*id)).collect();
                ground.pads = sheet.doc.spots(&pads, false)?;
                for pad in &mut ground.pads {
                    let own = sheet.doc.properties(pad.id)?;
                    let of = |key: &str| own.iter().find(|p| p.0 == key).map_or("", |p| p.1.as_str());
                    pad.reference = Some(format!("Pad {} of {}", of("Number"), of("Footprint")));
                }
            }
            sheet.for_pads_their_parts()?;
            let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
            if ids.is_empty() {
                return Err("Select something first".into());
            }
            if matches!(kind, Kind::Array | Kind::Ring) && ids.iter().any(|id| crate::engine::is_piece(*id)) {
                return Err("A text of a footprint cannot be copied into an array".into());
            }
            ground.held = sheet.doc.spots(&ids, false)?;
            arrange::by_number(&mut ground.held);
            if ground.held.len() < ids.len() {
                return Err("Some of these items have no position of their own".into());
            }
            if kind == Kind::Relative {
                ground.parts = sheet.doc.spots(&[], true)?;
                arrange::by_number(&mut ground.parts);
            }
            if let Some([x, y, r, b]) = sheet.scene.selection_bounds() {
                ground.middle = [(x + r) / 2., (y + b) / 2.];
            }
            let setup = sheet.doc.section("setup")?;
            ground.origins.push(("the page's corner".into(), [0.; 2]));
            for (key, name) in [("aux_axis_origin", "the drill origin"), ("grid_origin", "the grid origin")] {
                ground.origins.push((name.into(), setup.xy(key).unwrap_or_default()));
            }
            ground.origins.push(("the origin set with Space".into(), sheet.view.origin));
        }
        // Only the changes to many look at the whole board.
        let lines = if kind.places() { vec![] } else { sheet.doc.lines()? };
        let drops = if kind == Kind::Drops { drops::Drops::read(&mut sheet.doc)? } else { Default::default() };
        let nets: BTreeSet<String> = drops.nets().chain(lines.iter().filter(|l| l.class == Class::Track || l.class.via()).map(|l| l.net.clone())).collect();
        let classes = if matches!(kind, Kind::Tracks | Kind::CleanUp | Kind::Drops) { sheet.doc.net_sizes(nets)? } else { HashMap::new() };
        let dru_areas = if kind == Kind::Tracks { dru_areas_from_lines(&lines) } else { vec![] };
        let dru_rules = if kind == Kind::Tracks {
            std::fs::read_to_string(path.with_extension("kicad_dru"))
                .map(|text| parse_dru_rules(&text))
                .unwrap_or_default()
        } else {
            vec![]
        };
        let board_mins = if kind == Kind::Tracks {
            std::fs::read(&path.with_extension("kicad_pro"))
                .ok()
                .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok())
                .map(|pro| {
                    let rule = |k: &str| {
                        pro.pointer(&format!("/board/design_settings/rules/{k}"))
                            .and_then(serde_json::Value::as_f64)
                            .filter(|&v| v > 0.0)
                    };
                    [
                        rule("min_track_width"),
                        rule("min_via_diameter"),
                        rule("min_through_hole_diameter"),
                        rule("min_microvia_diameter"),
                        rule("min_microvia_drill"),
                    ]
                })
                .unwrap_or([None; 5])
        } else {
            [None; 5]
        };
        // Front to back, as the layers panel has them.
        let mut layers: Vec<_> = sheet.layers.iter().collect();
        layers.sort_by_key(|l| (!l.copper, l.copper && l.name == BACK, l.copper && l.name != FRONT));
        let layers: Vec<(String, bool)> = layers.into_iter().map(|l| (l.name.clone(), l.copper)).collect();
        let copper_layers: Vec<String> = layers.iter().filter(|(_, cu)| *cu).map(|(n, _)| n.clone()).collect();
        let tidy = if kind == Kind::CleanUp { cleanup::Tidy::read(&mut sheet.doc)? } else { Default::default() };
        let neat = if kind == Kind::Neaten { cleanup_drawings::Neat::read(&mut sheet.doc)? } else { Default::default() };
        let numbers = if kind == Kind::Numbers { reannotate::Numbers::read(&mut sheet.doc)? } else { Default::default() };
        let unused = if kind == Kind::Unused { unused_pads::Unused::read(&mut sheet.doc)? } else { Default::default() };
        let grid = sheet.view.grid_mm;
        let revision = sheet.doc.revision();
        let mut form = Form {
            unit,
            lines,
            selected: BTreeSet::clone(&sheet.tools.selection),
            classes,
            dru_rules,
            dru_areas,
            board_mins,
            copper_layers,
            widths: board_setup::sizes(&path, "Track width").into_iter().map(|s| s[0]).collect(),
            vias: board_setup::sizes(&path, "Via size").into_iter().map(|s| (s[0], s[1])).collect(),
            ground,
            drops,
            tidy,
            neat,
            numbers,
            unused,
            ..Form::new(kind, path, revision)
        };
        if kind == Kind::Numbers {
            form.lay_out_numbers(grid.into());
        }
        form.lay_out(&layers);
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }
    /// Open the `"Offset Item"` modal after the two-point pick in `pcbnew.PositionRelative.interactiveOffsetTool`.
    pub(super) fn open_interactive_offset(&mut self, ids: Vec<u64>, original_offset: XY, pointed: bool) -> Result<(), String> {
        let unit = self.ui.status_bar.unit();
        let sheet = self.board()?.0;
        if ids.is_empty() {
            return Err("Select something to offset".into());
        }
        let path = sheet.doc.path().to_owned();
        let revision = sheet.doc.revision();
        let mut form = Form {
            unit,
            selected: ids.iter().copied().collect(),
            interactive_offset: interactive_offset::InteractiveOffsetState::new(ids, original_offset, pointed, unit),
            ..Form::new(Kind::InteractiveOffset, path, revision)
        };
        form.lay_out(&[]);
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }
    pub(super) fn bulk_key(&mut self, key: &str, cmd: bool, shift: bool, typed: Option<&str>, cx: &mut Context<Self>) {
        let Some(form) = self.bulk.as_mut() else { return };
        form.error.clear();
        let own = matches!(key, "escape" | "enter" | "tab" | "up" | "down");
        if let (false, Value::Text(text)) = (own, &mut form.fields[form.active].value) {
            match text.key(key, cmd, shift, typed) {
                Some(Clip::Copy(text)) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                Some(Clip::Paste) => if let Some(new) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    text.insert(new.trim());
                },
                None => {}
            }
        } else if let Some(action) = form.key(key, shift, typed) {
            self.bulk_action(action, cx);
        }
        self.settle_bulk();
        cx.notify();
    }
    fn bulk_action(&mut self, action: Action, cx: &mut Context<Self>) {
        cx.notify();
        let Some(form) = self.bulk.as_mut() else { return };
        form.error.clear();
        match action {
            Action::Press(i) => {
                form.press(i);
                self.settle_bulk();
            }
            Action::Pick(to) => {
                form.pick(to);
                self.settle_bulk();
            }
            Action::Cancel => {
                let rearm_offset = self
                    .bulk
                    .as_ref()
                    .filter(|f| f.kind == Kind::InteractiveOffset)
                    .map(|f| f.interactive_offset.pointed);
                self.bulk = None;
                if let Some(pointed) = rearm_offset {
                    self.rearm_interactive_offset(pointed, None);
                }
                self.refocus = true;
            }
            Action::Apply => {
                // What a refill after this belongs to.
                let mut joins = None;
                let res = if matches!(form.kind, Kind::SaveSymbolAs(_)) {
                    self.apply_save_symbol_as(cx)
                } else if form.kind == Kind::UpdateSymbolFields {
                    self.apply_update_symbol_fields(cx)
                } else if form.kind == Kind::EditSymbolPinMaps {
                    self.apply_symbol_pin_maps(cx)
                } else if form.kind == Kind::Migrate3DModels {
                    self.apply_migrate_3d_models()
                } else if form.kind == Kind::RouterSettings {
                    self.apply_router_settings()
                } else if form.kind == Kind::DiffPairDimensions {
                    self.apply_diff_pair_dimensions()
                } else if form.kind == Kind::TuneSettings {
                    self.apply_tune_settings()
                } else if form.kind == Kind::ConfigurePaths {
                    self.apply_configure_paths()
                } else if matches!(form.kind, Kind::NewLibrary(_)) {
                    self.apply_new_library(cx)
                } else if form.kind == Kind::SimAnalysis {
                    self.apply_sim_analysis()
                } else if form.kind == Kind::SimUserSignals {
                    self.apply_sim_user_signals()
                } else if form.kind == Kind::MicrowavePolygon {
                    self.apply_microwave_polygon()
                } else if matches!(form.kind, Kind::ConvertImageToOutlines(_)) {
                    self.apply_convert_image_to_outlines()
                } else if form.kind == Kind::RepeatLayout {
                    self.apply_repeat_layout()
                } else if form.kind == Kind::GeneratePlacementRuleAreas {
                    self.apply_generate_placement_rule_areas()
                } else if matches!(form.kind, Kind::Drops | Kind::Unused | Kind::ZonesManager) {
                    let earlier = self.last_step();
                    let res = crate::engine::steps::together(|| self.bulk_apply());
                    // Teardrops of tracks alone are only in the project, and change nothing here yet.
                    if self.last_step() != earlier {
                        joins = self.sheet().ok().and_then(|s| s.doc.history().last_group());
                    }
                    res
                } else {
                    self.bulk_apply()
                };
                if let Err(e) = res {
                    if let Some(form) = self.bulk.as_mut() {
                        form.error = e;
                    }
                    return;
                }
                let done = self.bulk.take();
                let fill = done.as_ref().is_some_and(|f| {
                    f.kind == Kind::Drops
                        || f.kind == Kind::Unused && f.has_zones()
                        || f.kind == Kind::ZonesManager && f.zones_manager_repour()
                });
                let project_changed = done.as_ref().is_some_and(|f| matches!(f.kind, Kind::BusAlias | Kind::VariantManage(_)));
                self.refocus = true;
                self.sync();
                if project_changed {
                    self.project_written(cx);
                }
                if fill {
                    self.fill_zones_onto(joins, cx);
                }
            }
        }
    }
    fn last_step(&mut self) -> Option<u64> {
        self.sheet().ok()?.doc.history().last()
    }
    fn bulk_apply(&mut self) -> Result<(), String> {
        // No agent changes a sheet between this reading and the writing below.
        let _turn = crate::engine::person_turn();
        let Some(form) = self.bulk.as_ref() else { return Ok(()) };
        if form.kind == Kind::Ink {
            let what = form.outcome()?;
            self.apply_ink()?;
            self.message = Some(what.replace("will change", "changed"));
            return Ok(());
        }
        if matches!(form.kind, Kind::Renew | Kind::Exchange) {
            return self.apply_symbols();
        }
        if matches!(form.kind, Kind::RenewParts | Kind::ExchangeParts) {
            return self.apply_parts();
        }
        if form.kind == Kind::Import {
            return self.apply_import();
        }
        if form.kind == Kind::Options {
            return self.keep_options();
        }
        if form.kind == Kind::SelectColumns {
            return self.apply_select_columns();
        }
        if form.kind == Kind::Matching {
            return self.keep_matching();
        }
        if form.kind == Kind::Grids {
            return self.keep_grids();
        }
        if form.kind == Kind::Pairs {
            return self.keep_pairs();
        }
        if form.kind == Kind::AppendLayers {
            return self.apply_append_layers();
        }
        if form.kind == Kind::FilterItems {
            return self.apply_filter_items();
        }
        if form.kind == Kind::Special {
            return self.paste_special();
        }
        if form.kind == Kind::PushPad {
            return self.apply_push_pad();
        }
        if matches!(form.kind, Kind::SwapPadNets | Kind::SwapGateNets) {
            return self.apply_swap_pad_nets();
        }
        if form.kind == Kind::GroupProperties {
            return self.apply_group_props();
        }
        if form.kind == Kind::BusAlias {
            return self.apply_bus_alias();
        }
        if form.kind == Kind::IncrementAnnotations {
            return self.apply_increment_annotations();
        }
        if matches!(form.kind, Kind::VariantManage(_)) {
            return self.apply_variant_manage();
        }
        if form.kind == Kind::EditVertices {
            return self.apply_edit_vertices();
        }
        if form.kind == Kind::ZonesManager {
            return self.apply_zones_manager();
        }
        if form.kind == Kind::DrillGroups {
            return self.apply_drill_groups();
        }
        if form.kind == Kind::FootprintFields {
            return self.apply_footprint_fields();
        }
        if form.kind == Kind::Point {
            return self.apply_move_point();
        }
        if form.kind == Kind::ManageConstraints {
            return self.apply_manage_constraints();
        }
        if form.kind == Kind::EditLibLinks {
            return self.apply_edit_lib_links();
        }
        if form.kind == Kind::FindByProperties {
            return self.apply_find_by_properties();
        }
        if form.kind == Kind::SetVariantSymbol {
            return self.apply_set_variant_symbol();
        }
        if form.kind == Kind::ImportFpAssignments {
            return self.apply_import_fp_assignments();
        }
        if form.kind == Kind::MergeTableCells {
            return self.apply_merge_table_cells();
        }
        if form.kind == Kind::EditTable {
            return self.apply_edit_table();
        }
        if let Some(stack) = form.stack_to_place() {
            return self.stack_in_hand(stack?);
        }
        let (kind, revision, path) = (form.kind, form.revision, form.path.clone());
        let zones = form.kind == Kind::Layers && form.lines.iter().any(|l| l.class == Class::Zone);
        if kind == Kind::Numbers {
            form.numbers.still(&path)?;
        }
        let (mut edit, what) = form.edit()?;
        let sheet = self.sheet()?;
        if sheet.doc.path() != path || sheet.doc.revision() != revision || sheet.doc.behind()? {
            return Err("The document changed meanwhile. Close this and open it again".into());
        }
        if let Edit::Delete { ids } | Edit::CleanUp { gone: ids, .. } | Edit::TidyDrawings { ids, .. } = &edit {
            sheet.tools.selection.retain(|id| !ids.contains(id));
        }
        if kind == Kind::Drops {
            self.bulk.as_ref().map_or(Ok(()), |f| f.keep_drops(&path))?;
        }
        let zone_note = self.deduplicate_person_zone_names(std::slice::from_mut(&mut edit))?;
        let noop_offset = kind == Kind::InteractiveOffset
            && matches!(&edit, Edit::Move { ids, delta } if ids.is_empty() || *delta == [0.0, 0.0]);
        if noop_offset {
            if let Some(pointed) = self.bulk.as_ref().map(|f| f.interactive_offset.pointed) {
                self.rearm_interactive_offset(pointed, None);
            }
            return Ok(());
        }
        if !matches!(&edit, Edit::Teardrops { sites, .. } if sites.is_empty()) {
            self.apply(std::slice::from_ref(&edit))?;
        }
        let net_kept = self.net_kept(std::slice::from_ref(&edit));
        self.message = Some(match kind {
            Kind::Tracks => format!("{}. Run DRC", what.replace("will change", "changed")),
            Kind::Delete => what.replacen("Deletes", "Deleted", 1),
            Kind::CleanUp => format!("{}. Run DRC", cleanup::done(&what)),
            Kind::Neaten => cleanup_drawings::done(&what),
            Kind::Numbers => self.bulk.as_ref().map(Form::numbers_done).unwrap_or_default(),
            Kind::Unused => unused_pads::done(&what),
            Kind::Outset => self.outset_done(&what),
            Kind::Convert => self.convert_done(&what),
            Kind::Stack => format!("{}. Run DRC", what.replacen("Changes", "Changed", 1)),
            Kind::Generators => what.replacen("Rebuilds", "Rebuilt", 1),
            Kind::Own if what.starts_with("Adds") => what.replacen("Adds", "Added", 1),
            Kind::Drops | Kind::Options | Kind::SelectColumns | Kind::Matching | Kind::Grids | Kind::Pairs | Kind::AppendLayers | Kind::Special | Kind::FilterItems | Kind::PushPad | Kind::SwapPadNets | Kind::SwapGateNets | Kind::GroupProperties | Kind::BusAlias | Kind::IncrementAnnotations | Kind::VariantManage(_) | Kind::EditVertices | Kind::ZonesManager | Kind::DrillGroups | Kind::FootprintFields | Kind::ManageConstraints | Kind::EditLibLinks | Kind::FindByProperties | Kind::SetVariantSymbol | Kind::SaveSymbolAs(_) | Kind::UpdateSymbolFields | Kind::EditSymbolPinMaps | Kind::Migrate3DModels | Kind::RouterSettings | Kind::DiffPairDimensions | Kind::TuneSettings | Kind::ConfigurePaths | Kind::NewLibrary(_) | Kind::ImportFpAssignments | Kind::MergeTableCells | Kind::EditTable | Kind::SimAnalysis | Kind::SimUserSignals | Kind::MicrowavePolygon | Kind::ConvertImageToOutlines(_) | Kind::RepeatLayout | Kind::GeneratePlacementRuleAreas | Kind::Point => what,
            // With nothing else to change, nothing did.
            Kind::Own if net_kept.is_some() && what.starts_with("Changes Net") && !what.contains(',') => net_kept.unwrap_or_default(),
            Kind::Pad | Kind::Own => {
                let done = what.replacen("Changes", "Changed", 1);
                if let Some(kept) = net_kept { format!("{done}. {kept}") } else { done }
            }
            Kind::Layers if zones => "Layers swapped. B fills the zones that moved".into(),
            Kind::Layers => "Layers swapped".into(),
            Kind::Move => what.replacen("Moves", "Moved", 1),
            Kind::InteractiveOffset => {
                let done = what.replacen("Moves", "Moved", 1);
                if let Some(pointed) = self.bulk.as_ref().map(|f| f.interactive_offset.pointed) {
                    self.rearm_interactive_offset(pointed, Some(&done));
                    return Ok(());
                }
                done
            }
            Kind::Relative => what.replacen("goes", "went", 1),
            Kind::Ink | Kind::Import | Kind::Renew | Kind::Exchange | Kind::RenewParts | Kind::ExchangeParts => what,
            Kind::Array | Kind::Ring => what.replacen("Adds", "Added", 1).replacen("Puts", "Put", 1),
        });
        if let Some(note) = zone_note {
            self.message = Some(match self.message.take() {
                Some(prev) if !prev.is_empty() && !matches!(kind, Kind::Own) => format!("{prev}. {note}"),
                _ => note,
            });
        }
        Ok(())
    }
}

pub(super) fn render(form: &Form, t: &Theme, cx: &mut Context<KicadBloodPane>) -> impl IntoElement + use<> {
    let preview = (form.kind == Kind::Import).then(|| form.import_preview(t, cx)).flatten();
    let click = |action| cx.listener(move |this, _: &MouseDownEvent, _, cx| {
        cx.stop_propagation();
        this.bulk_action(action, cx)
    });
    let (title, picture, verb) = form.kind.title();
    let mut rows = div().id("bulk-fields").track_scroll(&form.scroll).flex_1().min_h_0().overflow_y_scroll().px_3().py_1();
    for (i, field) in form.fields.iter().enumerate() {
        if !form.shows(i) {
            continue;
        }
        let active = form.active == i;
        // A long name takes more lines, and the row grows with it.
        let line_of = || div().flex().items_center().gap_2().min_h(px(29.)).py(px(2.)).px_1();
        let label = |d: Div| d.child(div().w(px(170.)).flex_shrink_0().text_color(t.dim()).child(field.name.clone()));
        let row = match &field.value {
            Value::Head => div().pt_2().pb_1().text_size(px(11.)).text_color(t.accent()).child(field.name.clone()),
            Value::Tick(on) => div().child(
                div()
                    .id(("bulk-tick", i))
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(24.))
                    .px_1()
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover()))
                    .when(active, |d| d.bg(t.active()))
                    .on_mouse_down(MouseButton::Left, click(Action::Press(i)))
                    .child(
                        div()
                            .size(px(14.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(if *on { t.accent() } else { t.bg() })
                            .border_1()
                            .border_color(if *on { t.accent() } else { t.rule() })
                            .when(*on, |d| d.child(icon(Icon::Check).size(px(11.)).text_color(t.on_accent()))),
                    )
                    .child(field.name.clone()),
            ),
            Value::Text(text) => {
                let caret = active && text.selected().is_empty();
                let shown = if caret { format!("{}│{}", &text.text[..text.caret], &text.text[text.caret..]) } else { text.text.clone() };
                let line = div()
                    .id(("bulk-text", i))
                    .flex_1()
                    .min_w_0()
                    .h(px(24.))
                    .px_2()
                    .flex()
                    .items_center()
                    .cursor_text()
                    .bg(if active && !caret { t.active() } else { t.bg() })
                    .border_1()
                    .border_color(if active { t.accent() } else { t.line() })
                    .on_mouse_down(MouseButton::Left, click(Action::Press(i)))
                    .child(div().truncate().map(|d| if active { d.child(crate::ui::caret::text(shown, text.caret)) } else { d.child(shown) }));
                label(line_of()).child(line)
            }
            Value::One(all, at) => {
                let open = form.open.as_ref().filter(|_| active);
                let shown = match open {
                    Some(o) => format!("{}│", o.typed),
                    None => field.said(&all[*at]),
                };
                let head = div()
                    .id(("bulk-one", i))
                    .flex_1()
                    .min_w_0()
                    .h(px(24.))
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .bg(t.bg())
                    .border_1()
                    .border_color(if active { t.accent() } else { t.line() })
                    .hover(|s| s.bg(t.hover()))
                    .on_mouse_down(MouseButton::Left, click(Action::Press(i)))
                    .child(div().truncate().text_color(if *at > 0 || open.is_some() { t.text() } else { t.dim() }).child(shown))
                    .child(icon(Icon::ChevronDown).size(px(13.)).text_color(t.dim()));
                let mut col = div().flex().flex_col().child(label(line_of()).child(head));
                if let Some(o) = open {
                    let found = form.found();
                    let mut list = div().id("bulk-list").ml(px(180.)).mb_1().max_h(px(168.)).overflow_y_scroll().bg(t.raise()).border_1().border_color(t.accent());
                    if found.is_empty() {
                        list = list.child(div().px_2().py_1().text_color(t.dim()).child("Nothing like that"));
                    }
                    // The keys stay in view without the whole list being drawn anew each time.
                    let from = o.at.saturating_sub(60);
                    for (n, &to) in found.iter().enumerate().skip(from).take(200) {
                        list = list.child(
                            div()
                                .id(("bulk-pick", to))
                                .px_2()
                                .h(px(21.))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .when(n == o.at, |d| d.bg(t.active()))
                                .hover(|s| s.bg(t.hover()))
                                .on_mouse_down(MouseButton::Left, click(Action::Pick(to)))
                                .child(div().truncate().child(match all.get(to) {
                                    Some(choice) => field.said(choice),
                                    None => format!("Create net: {}", o.typed.trim()),
                                })),
                        );
                    }
                    col = col.child(list);
                }
                col
            }
        };
        rows = rows.child(row);
    }
    let edit = if form.kind == Kind::UpdateSymbolFields {
        form.update_symbol_fields_said()
    } else if form.kind == Kind::EditSymbolPinMaps {
        form.symbol_pin_maps_said()
    } else if form.kind == Kind::Migrate3DModels {
        form.migrate_3d_models_said()
    } else if form.kind == Kind::RouterSettings {
        form.router_settings_said()
    } else if form.kind == Kind::DiffPairDimensions {
        form.diff_pair_dimensions_said()
    } else if form.kind == Kind::TuneSettings {
        form.tuning_said()
    } else if form.kind == Kind::MergeTableCells {
        form.merge_table_cells_said()
    } else if form.kind == Kind::EditTable {
        form.edit_table_said()
    } else if form.kind == Kind::SimAnalysis {
        form.sim_analysis_said()
    } else if form.kind == Kind::SimUserSignals {
        form.sim_user_signals_said()
    } else if form.kind == Kind::MicrowavePolygon {
        form.microwave_polygon_said()
    } else if matches!(form.kind, Kind::ConvertImageToOutlines(_)) {
        form.convert_image_to_outlines_said()
    } else if form.kind == Kind::RepeatLayout {
        form.repeat_layout_said()
    } else if form.kind == Kind::GeneratePlacementRuleAreas {
        form.generate_placement_rule_areas_said()
    } else if form.kind == Kind::ConfigurePaths {
        form.configure_paths_said()
    } else if matches!(form.kind, Kind::NewLibrary(_)) {
        form.new_library_said()
    } else if form.kind == Kind::AppendLayers {
        form.append_layers_said()
    } else {
        form.outcome()
    };
    let ready = edit.is_ok();
    let (say, colour) = match (&edit, form.error.is_empty()) {
        (_, false) => (form.error.clone(), t.warn()),
        (Ok(what), _) => (what.clone(), t.text()),
        (Err(e), _) => (e.clone(), t.dim()),
    };
    let button = |name: &'static str, action, primary: bool| {
        let fg = if primary && ready { t.on_accent() } else { t.text() };
        div()
            .id(name)
            .cursor_pointer()
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .py_1()
            .bg(if primary && ready { t.accent() } else { t.raise() })
            .text_color(fg)
            .when(primary && !ready, |d| d.opacity(0.5))
            .on_mouse_down(MouseButton::Left, click(action))
            .child(icon(if primary { Icon::Check } else { Icon::Close }).size(px(13.)).text_color(fg))
            .child(name)
    };
    div().absolute().inset_0().flex().items_center().justify_center().occlude().bg(t.overlay_backdrop()).child(
        div()
            .w(px(520.))
            .max_w(relative(0.96))
            .h(px(600.))
            .max_h(relative(0.94))
            .flex()
            .flex_col()
            .bg(t.panel())
            .border_1()
            .border_color(t.rule())
            .text_size(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_3()
                    .bg(t.raise())
                    .child(icon(picture).size(px(16.)).text_color(t.accent()))
                    .child(title)
                    .child(div().min_w_0().truncate().text_color(t.dim()).child(form.path.file_name().unwrap_or_default().to_string_lossy().into_owned())),
            )
            .children(preview)
            .child(rows)
            .children(form.numbers_list(t))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .border_t_1()
                    .border_color(t.line())
                    .child(div().flex_1().min_w_0().px_1().text_color(colour).child(say))
                    .child(button("Cancel", Action::Cancel, false))
                    .child(button(verb, Action::Apply, true)),
            ),
    )
}

impl Form {
    fn sim_analysis_parts(&self) -> (&str, &str) {
        let cmd = match self.fields.first().map(|f| &f.value) {
            Some(Value::Text(tb)) => tb.text.as_str(),
            _ => "",
        };
        let opts = match self.fields.get(1).map(|f| &f.value) {
            Some(Value::Text(tb)) => tb.text.as_str(),
            _ => "",
        };
        (cmd, opts)
    }

    fn sim_analysis_said(&self) -> Result<String, String> {
        let (cmd, opts) = self.sim_analysis_parts();
        let (mode, full) = super::super::schematic_dialogs::parse_sim_analysis_command(cmd, opts)?;
        Ok(format!("{} — {}", mode.label(), full.replace('\n', " ; ")))
    }

    pub(super) fn microwave_polygon_form(
        doc_path: PathBuf,
        revision: u64,
        unit: LengthUnit,
        size_x_text: String,
        size_y_text: String,
    ) -> Self {
        let mut form = Self::new(Kind::MicrowavePolygon, doc_path, revision);
        form.unit = unit;
        form.fields.push(Field::new(
            "Shape",
            Value::One(
                vec![
                    "Normal".to_string(),
                    "Symmetrical".to_string(),
                    "Mirrored".to_string(),
                ],
                0,
            ),
        ));
        form.fields
            .push(Field::new("X Size", Value::Text(TextBox::line(size_x_text))));
        form.fields
            .push(Field::new("Y Size", Value::Text(TextBox::line(size_y_text))));
        form.settle();
        form
    }

    pub(super) fn microwave_polygon_meta(&self) -> (PathBuf, u64) {
        (self.path.clone(), self.revision)
    }

    pub(super) fn microwave_polygon_values(&self) -> (usize, String, String) {
        let mode_idx = self
            .fields
            .first()
            .and_then(|f| match &f.value {
                Value::One(_, pick) => Some(*pick),
                _ => None,
            })
            .unwrap_or(0);
        let x_raw = self
            .fields
            .get(1)
            .and_then(|f| match &f.value {
                Value::Text(tb) => Some(tb.text.trim().to_owned()),
                _ => None,
            })
            .unwrap_or_default();
        let y_raw = self
            .fields
            .get(2)
            .and_then(|f| match &f.value {
                Value::Text(tb) => Some(tb.text.trim().to_owned()),
                _ => None,
            })
            .unwrap_or_default();
        (mode_idx, x_raw, y_raw)
    }

    pub(super) fn convert_image_to_outlines_form(
        board: bool,
        doc_path: PathBuf,
        revision: u64,
        image_uuid: String,
        layer_entries: Vec<(String, String)>,
        default_layer_idx: usize,
    ) -> Self {
        let mut form = Self::new(Kind::ConvertImageToOutlines(board), doc_path, revision);
        form.convert_image_uuid = Some(image_uuid);
        form.fields.push(Field::new(
            "Threshold (%)",
            Value::Text(TextBox::line("50".to_string())),
        ));
        form.fields
            .push(Field::new("Invert Colors", Value::Tick(false)));
        if board && !layer_entries.is_empty() {
            let (canonical, display): (Vec<String>, Vec<String>) =
                layer_entries.into_iter().unzip();
            let pick = default_layer_idx.min(canonical.len() - 1);
            form.convert_image_layers = canonical;
            form.fields
                .push(Field::new("Layer", Value::One(display, pick)));
        }
        form.settle();
        form
    }

    pub(super) fn convert_image_to_outlines_meta(&self) -> Option<(bool, PathBuf, u64, String)> {
        let Kind::ConvertImageToOutlines(board) = self.kind else {
            return None;
        };
        let uuid = self.convert_image_uuid.clone()?;
        Some((board, self.path.clone(), self.revision, uuid))
    }

    pub(super) fn convert_image_to_outlines_values(
        &self,
    ) -> Result<(f64, bool, Option<String>), String> {
        let raw = self
            .fields
            .first()
            .and_then(|f| match &f.value {
                Value::Text(tb) => Some(tb.text.trim().to_owned()),
                _ => None,
            })
            .unwrap_or_default();
        let pct: f64 = raw
            .trim_end_matches('%')
            .trim()
            .parse()
            .map_err(|_| "Enter a threshold percentage between 0 and 100.".to_string())?;
        if !pct.is_finite() || !(0.0..=100.0).contains(&pct) {
            return Err("Threshold percentage must be between 0 and 100.".into());
        }
        let invert = self
            .fields
            .get(1)
            .and_then(|f| match &f.value {
                Value::Tick(b) => Some(*b),
                _ => None,
            })
            .unwrap_or(false);
        let layer = if matches!(self.kind, Kind::ConvertImageToOutlines(true)) {
            let pick = self
                .fields
                .get(2)
                .and_then(|f| match &f.value {
                    Value::One(_, pick) => Some(*pick),
                    _ => None,
                })
                .ok_or("Board has no valid layers in its (layers ...) table.")?;
            let canonical = self
                .convert_image_layers
                .get(pick)
                .cloned()
                .ok_or("Selected layer is not in the board's (layers ...) table.")?;
            Some(canonical)
        } else {
            None
        };
        Ok((pct / 100.0, invert, layer))
    }

    pub(super) fn repeat_layout(
        doc_path: PathBuf,
        revision: u64,
        channels: Vec<super::multichannel::ChannelInfo>,
        default_idx: usize,
    ) -> Self {
        let mut form = Self::new(Kind::RepeatLayout, doc_path, revision);
        let labels: Vec<String> = channels.iter().map(|c| c.label.clone()).collect();
        let pick = default_idx.min(labels.len().saturating_sub(1));
        form.repeat_layout_channels = channels;
        form.fields.push(Field::new("Source channel", Value::One(labels, pick)));
        form.fields.push(Field::new(
            "Target channels (blank = all matching)",
            Value::Text(TextBox::line(String::new())),
        ));
        form.fields.push(Field::new("Copy placement", Value::Tick(true)));
        form.fields.push(Field::new("Copy tracks & vias", Value::Tick(true)));
        form.fields.push(Field::new("Copy zones", Value::Tick(true)));
        form.fields.push(Field::new("Copy drawings", Value::Tick(true)));
        form.fields.push(Field::new("Connected routing only", Value::Tick(false)));
        form.fields.push(Field::new("Include locked items", Value::Tick(false)));
        form.fields.push(Field::new("Group replicated items", Value::Tick(false)));
        form.fields.push(Field::new("Link rule areas", Value::Tick(false)));
        form.fields.push(Field::new("Create rule areas", Value::Tick(false)));
        form.settle();
        form
    }

    pub(super) fn repeat_layout_values(
        &self,
    ) -> Result<(PathBuf, u64, super::multichannel::ReplicateRequestSpec), String> {
        if self.kind != Kind::RepeatLayout {
            return Err("Not a Repeat Layout form.".into());
        }
        let pick = self
            .fields
            .first()
            .and_then(|f| match &f.value {
                Value::One(_, idx) => Some(*idx),
                _ => None,
            })
            .ok_or("No source channel selected.")?;
        let source = self
            .repeat_layout_channels
            .get(pick)
            .ok_or("Selected source channel is no longer available.")?;
        let raw_targets = self
            .fields
            .get(1)
            .and_then(|f| match &f.value {
                Value::Text(tb) => Some(tb.text.as_str()),
                _ => None,
            })
            .unwrap_or("");
        let targets =
            super::multichannel::parse_target_list(raw_targets, &self.repeat_layout_channels)?;
        let tick = |i: usize| -> bool {
            self.fields
                .get(i)
                .and_then(|f| match &f.value {
                    Value::Tick(b) => Some(*b),
                    _ => None,
                })
                .unwrap_or(false)
        };
        let copy_placement = tick(2);
        let copy_tracks = tick(3);
        let copy_zones = tick(4);
        let copy_drawings = tick(5);
        if !copy_placement && !copy_tracks && !copy_zones && !copy_drawings {
            return Err("Enable at least one of Copy placement, tracks, zones, or drawings.".into());
        }
        Ok((
            self.path.clone(),
            self.revision,
            super::multichannel::ReplicateRequestSpec {
                source: source.rpc_target(),
                source_kind: source.kind as u64,
                targets,
                copy_placement,
                copy_tracks,
                copy_zones,
                copy_drawings,
                connected_routing_only: tick(6),
                include_locked: tick(7),
                group_items: tick(8),
                link_areas: tick(9),
                create_rule_areas: tick(10),
                anchor_id: None,
                dry_run: false,
            },
        ))
    }

    pub(super) fn repeat_layout_said(&self) -> Result<String, String> {
        let (_, _, spec) = self.repeat_layout_values()?;
        let pick = self
            .fields
            .first()
            .and_then(|f| match &f.value {
                Value::One(_, idx) => Some(*idx),
                _ => None,
            })
            .unwrap_or(0);
        let source_name = self
            .repeat_layout_channels
            .get(pick)
            .map(|c| c.name.as_str())
            .unwrap_or(spec.source.as_str());
        let mut msg = if spec.targets.is_empty() {
            format!("Replicate '{source_name}' onto all matching channels")
        } else {
            format!(
                "Replicate '{source_name}' onto {} target channel{}",
                spec.targets.len(),
                if spec.targets.len() == 1 { "" } else { "s" }
            )
        };
        let overlaps = super::multichannel::overlapping_rule_area_targets(
            pick,
            &spec.targets,
            &self.repeat_layout_channels,
        );
        if !overlaps.is_empty() {
            msg.push_str(&format!(
                " — Warning: overlaps {} (source routing inside overlap may be removed)",
                overlaps.join(", ")
            ));
        }
        Ok(msg)
    }

    pub(super) fn generate_placement_rule_areas(
        doc_path: PathBuf,
        revision: u64,
        candidates: Vec<super::multichannel::ChannelInfo>,
        unit: LengthUnit,
    ) -> Self {
        let mut form = Self::new(Kind::GeneratePlacementRuleAreas, doc_path, revision);
        form.unit = unit;
        form.fields.push(Field::new(
            "Margin",
            Value::Text(TextBox::line(tool_options::shown(0.1, unit))),
        ));
        form.fields.push(Field::new(
            "Replace existing placement rule areas",
            Value::Tick(false),
        ));
        form.fields.push(Field::new(
            "Group items (Sheets & Classes only)",
            Value::Tick(false),
        ));
        for c in &candidates {
            form.fields
                .push(Field::new(c.label.clone(), Value::Tick(false)));
        }
        form.generate_rule_area_candidates = candidates;
        form.settle();
        form
    }

    pub(super) fn generate_placement_rule_areas_values(
        &self,
    ) -> Result<
        (
            PathBuf,
            u64,
            Vec<(super::multichannel::ChannelKind, String)>,
            f64,
            bool,
            bool,
        ),
        String,
    > {
        if self.kind != Kind::GeneratePlacementRuleAreas {
            return Err("Not a Generate Placement Rule Areas form.".into());
        }
        let raw_margin = self
            .fields
            .first()
            .and_then(|f| match &f.value {
                Value::Text(tb) => Some(tb.text.trim().to_owned()),
                _ => None,
            })
            .unwrap_or_default();
        let margin = crate::engine::length_in(&raw_margin, self.unit).map_err(|_| {
            format!(
                "Enter a margin between {} and {}.",
                tool_options::shown(0.0, self.unit),
                tool_options::shown(100.0, self.unit)
            )
        })?;
        if !margin.is_finite() || !(0.0..=100.0).contains(&margin) {
            return Err(format!(
                "Margin must be between {} and {}.",
                tool_options::shown(0.0, self.unit),
                tool_options::shown(100.0, self.unit)
            ));
        }
        let tick = |i: usize| -> bool {
            self.fields
                .get(i)
                .and_then(|f| match &f.value {
                    Value::Tick(b) => Some(*b),
                    _ => None,
                })
                .unwrap_or(false)
        };
        let replace = tick(1);
        let group_items = tick(2);
        let mut selected = Vec::new();
        for (idx, c) in self.generate_rule_area_candidates.iter().enumerate() {
            if tick(3 + idx) {
                selected.push((c.kind, c.name.clone()));
            }
        }
        if selected.is_empty() {
            return Err("Tick at least one channel to generate placement rule areas.".into());
        }
        Ok((
            self.path.clone(),
            self.revision,
            selected,
            margin,
            replace,
            group_items,
        ))
    }

    pub(super) fn generate_placement_rule_areas_said(&self) -> Result<String, String> {
        let (_, _, selected, margin, replace, group_items) =
            self.generate_placement_rule_areas_values()?;
        let n = selected.len();
        let mut opts = format!("margin {}", tool_options::shown(margin, self.unit));
        if replace {
            opts.push_str(", replacing existing");
        }
        if group_items {
            opts.push_str(", group items");
        }
        Ok(format!(
            "Generate placement rule areas for {n} selected channel{} ({opts})",
            if n == 1 { "" } else { "s" }
        ))
    }

    fn convert_image_to_outlines_said(&self) -> Result<String, String> {
        let (frac, invert, layer) = self.convert_image_to_outlines_values()?;
        let pct = (frac * 100.0).round() as i32;
        let inv = if invert { ", inverted" } else { "" };
        match layer {
            Some(l) => Ok(format!("Trace image at {pct}% threshold{inv} on {l}")),
            None => Ok(format!("Trace image at {pct}% threshold{inv}")),
        }
    }

    fn microwave_polygon_said(&self) -> Result<String, String> {
        let (mode_idx, x_raw, y_raw) = self.microwave_polygon_values();
        let x_nm = super::microwave::parse_signed_microwave_length_nm_in(&x_raw, "X Size", self.unit)?;
        let y_nm = super::microwave::parse_signed_microwave_length_nm_in(&y_raw, "Y Size", self.unit)?;
        if x_nm == 0 || y_nm == 0 {
            return Err("Shape has a null size.".into());
        }
        let mode = match mode_idx {
            1 => "Symmetrical",
            2 => "Mirrored",
            _ => "Normal",
        };
        Ok(format!(
            "{mode} · {} × {}",
            super::tool_options::shown(x_nm as f64 / 1e6, self.unit),
            super::tool_options::shown(y_nm as f64 / 1e6, self.unit)
        ))
    }

    fn sim_user_signals_raw(&self) -> &str {
        match self.fields.first().map(|f| &f.value) {
            Some(Value::Text(tb)) => tb.text.as_str(),
            _ => "",
        }
    }

    fn sim_user_signals_said(&self) -> Result<String, String> {
        let list = super::super::schematic_dialogs::parse_user_defined_signals(
            self.sim_user_signals_raw(),
        )?;
        if list.is_empty() {
            Ok("No user-defined signals (clear)".into())
        } else {
            Ok(format!("{} signal(s): {}", list.len(), list.join("; ")))
        }
    }
}

impl KicadBloodPane {
    pub(super) fn open_sim_analysis(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("SPICE Simulator is available on schematics only.".into());
        }
        if !self.spice_sim.is_open {
            return Err("Open SPICE Simulator first.".into());
        }
        let (doc_path, revision) = self
            .sheet()
            .map(|s| (s.doc.path().to_owned(), s.doc.revision()))
            .unwrap_or_else(|_| (PathBuf::new(), 0));
        let (cmd, opts) = self.spice_sim.current_analysis_command_parts();
        let mut form = Form::new(Kind::SimAnalysis, doc_path, revision);
        form.fields.push(Field::new("Command", Value::Text(TextBox::line(cmd))));
        form.fields.push(Field::new("Options", Value::Text(TextBox::line(opts))));
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    fn apply_sim_analysis(&mut self) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let (cmd, opts) = form.sim_analysis_parts();
        let (changed, summary) = self.spice_sim.apply_custom_analysis_command(cmd, opts)?;
        if changed && self.spice_sim.running {
            self.cancel_spice_simulation();
        }
        self.message = Some(format!("Simulation analysis: {summary}"));
        Ok(())
    }

    pub(super) fn open_sim_user_signals(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("SPICE Simulator is available on schematics only.".into());
        }
        if !self.spice_sim.is_open {
            return Err("Open SPICE Simulator first.".into());
        }
        let (doc_path, revision) = self
            .sheet()
            .map(|s| (s.doc.path().to_owned(), s.doc.revision()))
            .unwrap_or_else(|_| (PathBuf::new(), 0));
        let current = self.spice_sim.user_defined_signals_text();
        let mut form = Form::new(Kind::SimUserSignals, doc_path, revision);
        form.fields.push(Field::new(
            "Signals (; separated)",
            Value::Text(TextBox::line(current)),
        ));
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    fn apply_sim_user_signals(&mut self) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let raw = form.sim_user_signals_raw();
        let (changed, summary) = self.spice_sim.apply_user_defined_signals(raw)?;
        if changed {
            self.spice_sim.set_probes(true);
        }
        self.message = Some(format!("User-defined signals: {summary}"));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Class, Edit, Form, HashMap, Kind, Line, NetSizes, PathBuf, TextBox, Value, via_sizes};

    fn line(id: u64, class: Class, net: &str, layers: &[&str], size: f64, locked: bool) -> Line {
        Line { id, class, net: net.into(), name: String::new(), layers: layers.iter().map(|l| l.to_string()).collect(), size, drill: if class.via() { size / 2. } else { 0. }, locked, pts: vec![], rings: vec![] }
    }
    fn form(kind: Kind) -> Form {
        let lines = vec![
            line(1, Class::Track, "GND", &["F.Cu"], 0.2, false),
            line(2, Class::Track, "GND", &["B.Cu"], 0.5, true),
            line(3, Class::Track, "SIG", &["F.Cu"], 0.2, false),
            line(4, Class::Through, "GND", &["F.Cu", "B.Cu"], 0.6, false),
            line(5, Class::Zone, "GND", &["B.Cu"], 0., false),
            line(6, Class::Shape, "", &["Edge.Cuts"], 0., false),
            line(7, Class::Shape, "", &["F.SilkS"], 0., true),
            line(8, Class::Footprint, "", &["F.Cu"], 0., false),
        ];
        let sizes = |class: &str, width| NetSizes { class: class.into(), width: Some(width), via: Some((0.8, 0.4)), micro: None, clearance: None };
        let mut f = Form {
            lines, selected: [1].into(),
            classes: HashMap::from([("GND".into(), sizes("Power", 0.5)), ("SIG".into(), sizes("Default", 0.2))]),
            widths: vec![0.2, 0.3], vias: vec![(0.5, 0.25)], ..blank(kind)
        };
        f.lay_out(&[("F.Cu".into(), true), ("B.Cu".into(), true), ("F.SilkS".into(), false), ("Edge.Cuts".into(), false)]);
        f
    }
    #[test]
    fn hidden_fields_have_no_row_to_scroll_to() {
        let f = form(Kind::Ring);
        let at = |name: &str| f.fields.iter().position(|x| x.name == name).unwrap();
        assert_eq!((at("Centre X"), f.drawn_at(at("Centre X"))), (13, 2));
        let drawn = (0..f.fields.len()).filter(|&i| f.shows(i)).count();
        assert_eq!((at("References"), f.drawn_at(at("References"))), (f.fields.len() - 1, drawn - 1));
    }
    pub(super) fn blank(kind: Kind) -> Form {
        Form::new(kind, PathBuf::new(), 0)
    }
    pub(super) fn set(f: &mut Form, name: &str, to: &str) {
        let field = f.fields.iter_mut().find(|x| x.name == name).unwrap();
        match &mut field.value {
            Value::Tick(on) => *on = to == "yes",
            Value::One(all, at) => *at = all.iter().position(|a| a == to).unwrap(),
            Value::Text(text) => *text = TextBox::line(to.into()),
            Value::Head => panic!(),
        }
    }
    #[test]
    fn tracks_and_vias_take_the_current_sizes() {
        let mut f = form(Kind::Tracks);
        f.lines.push(line(9, Class::Micro, "GND", &["F.Cu", "In1.Cu"], 0.4, false));
        f.lines.push(line(10, Class::Blind, "GND", &["F.Cu", "In1.Cu"], 1.4, false));
        f.classes.get_mut("GND").unwrap().micro = Some((0.3, 0.1));
        f.selected = [1, 3, 4, 5, 8, 9, 10].into();
        let said: Vec<(u64, String)> = f.resized(0.25, (0.5, 0.3)).into_iter().map(|(id, key, value)| (id, format!("{key} {value}"))).collect();
        let is = |id, s: &str| (id, s.to_string());
        assert_eq!(said, [
            is(1, "Width 0.25 mm"), is(3, "Width 0.25 mm"),
            is(4, "Sizes alike on all layers"), is(4, "Size 0.5 mm"), is(4, "Drill 0.3 mm"),
            // That of its class, whatever is set for the others.
            is(9, "Sizes alike on all layers"), is(9, "Size 0.3 mm"), is(9, "Drill 0.1 mm"),
            // Never a drill wider than the via on the way.
            is(10, "Sizes alike on all layers"), is(10, "Drill 0.3 mm"), is(10, "Size 0.5 mm"),
        ]);
    }
    fn changes(f: &Form) -> Vec<(u64, String)> {
        let Edit::SetProperties { changes } = f.edit().unwrap().0 else { panic!() };
        changes.into_iter().map(|(id, key, value)| (id, format!("{key} {value}"))).collect()
    }

    #[test]
    fn only_what_the_filters_let_through_changes() {
        let mut f = form(Kind::Tracks);
        assert!(f.edit().is_err());
        set(&mut f, "Track width", "as the net class has it");
        // 2 has its class's width already, and so has 3.
        assert_eq!(changes(&f), [(1, "Width 0.5 mm".into())]);
        set(&mut f, "Track width", "0.3 mm");
        assert_eq!(changes(&f).len(), 3);
        set(&mut f, "In net class", "Default");
        assert_eq!(changes(&f), [(3, "Width 0.3 mm".into())]);
        set(&mut f, "In net class", "any");
        set(&mut f, "With track width", "0.5 mm");
        set(&mut f, "Track layer", "F.Cu");
        assert_eq!(changes(&f), [(2, "Width 0.3 mm".into()), (2, "Layer F.Cu".into())]);
        set(&mut f, "Tracks", "no");
        set(&mut f, "Via size / drill", "0.5 mm / 0.25 mm");
        assert_eq!(f.edit().unwrap().1, "1 via will change");
        // Never a drill as wide as the via on the way.
        assert_eq!(via_sizes(4, 0.5, 0.4, 0.2)[0].1, "Drill");
        assert_eq!(via_sizes(4, 0.3, 0.9, 0.5)[0].1, "Size");
    }
    #[test]
    fn edit_table_lay_out_and_parse_round_trip_with_mm_suffix() {
        use super::{EditTableForm, parse_dim_in, tool_options};
        use crate::engine::LengthUnit;
        use crate::editors::sexpr;
        use crate::engine::TableOp;
        let tbl = sexpr::parse(
            r#"(table
                (column_count 2)
                (column_widths 10 20)
                (row_heights 5 8)
                (cells
                    (table_cell "A1" (start 0 0) (end 10 5))
                    (table_cell "B1" (start 10 0) (end 30 5))
                    (table_cell "A2" (start 0 5) (end 10 13))
                    (table_cell "B2" (start 10 5) (end 30 13))
                )
            )"#,
        )
        .unwrap();
        let (vis, widths, heights) = TableOp::extract_edit_data(&tbl).unwrap();
        let mut f = Form::new(Kind::EditTable, PathBuf::from("b.kicad_pcb"), 1);
        f.lay_out_edit_table(
            EditTableForm {
                mark: None,
                table: tbl.clone(),
                is_pcb: true,
                cell_indices: vis.iter().map(|(i, _, _, _)| *i).collect(),
                col_count: widths.len(),
                row_count: heights.len(),
            },
            &vis,
            &widths,
            &heights,
        );
        // Untouched `"10 mm"` / `"20 mm"` / `"5 mm"` / `"8 mm"` seeded by `mm(w)` must round-trip cleanly.
        assert_eq!(f.edit_table_said().unwrap(), "No changes");

        // Changing a single cell text while leaving `"10 mm"` dimensions untouched must succeed.
        if let Value::Text(tb) = &mut f.fields[1].value {
            tb.text = "Edited".into();
        }
        assert_eq!(f.edit_table_said().unwrap(), "Will update 1 cell");

        // Bare numbers, explicit units, and expressions parse in the active unit.
        assert!((parse_dim_in("12.345678 mm", LengthUnit::Mm).unwrap() - 12.345678).abs() < 1e-9);
        assert!((parse_dim_in("2.54mm", LengthUnit::Mm).unwrap() - 2.54).abs() < 1e-9);
        assert!((parse_dim_in("15", LengthUnit::Mm).unwrap() - 15.0).abs() < 1e-9);
        assert!((parse_dim_in("100", LengthUnit::Mil).unwrap() - 2.54).abs() < 1e-9);
        assert!((parse_dim_in(".5", LengthUnit::In).unwrap() - 12.7).abs() < 1e-9);
        assert!(parse_dim_in("0", LengthUnit::Mil).is_err());
        assert!(parse_dim_in("-5", LengthUnit::Mil).is_err());
        assert!(parse_dim_in("bad", LengthUnit::Mm).is_err());

        // Edit Table in mil and in modes: untouched round-trip is "No changes" and bare edits convert.
        for (unit, bare, want_mm) in [(LengthUnit::Mil, "500", 12.7), (LengthUnit::In, "0.5", 12.7)] {
            let mut fu = Form::new(Kind::EditTable, PathBuf::from("b.kicad_pcb"), 1);
            fu.unit = unit;
            fu.lay_out_edit_table(
                EditTableForm {
                    mark: None,
                    table: tbl.clone(),
                    is_pcb: true,
                    cell_indices: vis.iter().map(|(i, _, _, _)| *i).collect(),
                    col_count: widths.len(),
                    row_count: heights.len(),
                },
                &vis,
                &widths,
                &heights,
            );
            assert_eq!(fu.edit_table_said().unwrap(), "No changes", "unit={unit:?}");
            set(&mut fu, "Column A", bare);
            let (_, w, _) = fu.parsed_edit_table().unwrap();
            assert!((w[0] - want_mm).abs() < 1e-9, "unit={unit:?}");
        }

        // Generate Placement Rule Areas honors mm, mil, and in (including 100 mm upper bound).
        let cand = vec![super::super::multichannel::ChannelInfo {
            kind: super::super::multichannel::ChannelKind::Group,
            name: "Ch1".into(),
            label: "Group: Ch1".into(),
            uuid: None,
            rule_area_bbox: None,
            rule_area_origin: None,
        }];
        for (unit, bare, want_mm, too_big) in [
            (LengthUnit::Mm, "0.5", 0.5, "101"),
            (LengthUnit::Mil, "10", 0.254, "4000"),
            (LengthUnit::In, ".01", 0.254, "4"),
        ] {
            let mut fg = Form::generate_placement_rule_areas(PathBuf::from("b.kicad_pcb"), 1, cand.clone(), unit);
            set(&mut fg, "Group: Ch1", "yes");
            // Default 0.1 mm margin round-trips cleanly.
            assert!((fg.generate_placement_rule_areas_values().unwrap().3 - 0.1).abs() < 1e-6);
            set(&mut fg, "Margin", bare);
            assert!((fg.generate_placement_rule_areas_values().unwrap().3 - want_mm).abs() < 1e-9);
            assert!(fg.generate_placement_rule_areas_said().unwrap().contains(&tool_options::shown(want_mm, unit)));
            set(&mut fg, "Margin", &tool_options::shown(100.0, unit));
            assert!((fg.generate_placement_rule_areas_values().unwrap().3 - 100.0).abs() < 1e-6);
            set(&mut fg, "Margin", too_big);
            assert!(fg.generate_placement_rule_areas_values().is_err());
        }

        // Edit Tracks & Vias displays and matches sizes in mil and in modes, distinguishing 1 nm.
        for unit in [LengthUnit::Mil, LengthUnit::In] {
            let mut ft = form(Kind::Tracks);
            ft.unit = unit;
            ft.lines = vec![
                line(1, Class::Track, "GND", &["F.Cu"], 0.254, false),
                line(2, Class::Track, "GND", &["F.Cu"], 0.254001, false),
            ];
            ft.widths = vec![0.254, 0.254001];
            ft.vias = vec![(0.508, 0.254), (0.508, 0.254001)];
            ft.fields.clear();
            ft.lay_out(&[("F.Cu".into(), true), ("B.Cu".into(), true)]);
            set(&mut ft, "With track width", &tool_options::shown(0.254, unit));
            set(&mut ft, "Track width", &tool_options::shown(0.254001, unit));
            let Edit::SetProperties { changes } = ft.edit().unwrap().0 else { panic!() };
            assert_eq!(changes, vec![(1, "Width".into(), "0.254001 mm".into())], "unit={unit:?}");
        }
    }

    #[test]
    fn edit_tracks_and_vias_sets_annular_rings_and_protection() {
        let mut f = form(Kind::Tracks);
        set(&mut f, "Copper on", "connected layers only");
        set(&mut f, "Front tented", "yes");
        set(&mut f, "Filled", "yes");
        assert_eq!(
            changes(&f),
            [
                (4, "Copper on connected layers only".into()),
                (4, "Front tented yes".into()),
                (4, "Filled yes".into()),
            ]
        );
        assert_eq!(f.edit().unwrap().1, "1 via will change");
        set(&mut f, "On net", "SIG");
        assert!(f.edit().is_err());
    }
    #[test]
    fn deleting_leaves_what_is_locked() {
        let mut f = form(Kind::Delete);
        assert!(f.edit().is_err());
        let ids = |f: &Form| match f.edit().unwrap().0 { Edit::Delete { ids } => ids, _ => panic!() };
        set(&mut f, "Tracks", "yes");
        assert_eq!(ids(&f), [1, 3]);
        assert_eq!(f.edit().unwrap().1, "Deletes 2 tracks. 1 locked item stays");
        set(&mut f, "Default", "both");
        set(&mut f, "On layer", "B.Cu");
        set(&mut f, "Vias", "yes");
        assert_eq!(ids(&f), [2, 4]);
        set(&mut f, "Default", "locked only");
        assert_eq!(ids(&f), [2]);
        set(&mut f, "Default", "both");
        set(&mut f, "Everything on the board", "yes");
        assert_eq!(ids(&f).len(), 8);
        assert_eq!(f.edit().unwrap().1, "Deletes 1 zone, 1 drawing, 1 outline drawing, 1 footprint, 3 tracks, 1 via");
    }
    #[test]
    fn global_deletion_filters_each_lock_category_independently() {
        let mut f = form(Kind::Delete);
        f.lines.push(line(9, Class::Micro, "", &["F.Cu", "In1.Cu"], 0.2, true));
        f.lines.push(line(10, Class::Footprint, "", &["F.Cu"], 0., true));
        let ids = |f: &Form| match f.edit().unwrap().0 { Edit::Delete { ids } => ids, _ => panic!() };
        for category in ["Tracks", "Vias", "Footprints", "Drawings", "Board outline"] {
            set(&mut f, category, "yes");
        }
        set(&mut f, "Track locks", "locked only");
        set(&mut f, "Via locks", "unlocked only");
        set(&mut f, "Drawing locks", "both");
        set(&mut f, "Footprint locks", "locked only");
        assert_eq!(ids(&f), [2, 4, 6, 7, 10]);
        set(&mut f, "On layer", "F.Cu");
        assert_eq!(ids(&f), [4, 10]);
        set(&mut f, "Default", "locked only");
        assert_eq!(ids(&f), [4, 10]);
        set(&mut f, "Via locks", "use default");
        assert_eq!(ids(&f), [9, 10]);
        set(&mut f, "Everything on the board", "yes");
        assert_eq!(ids(&f), [2, 6, 7, 9, 10]);
    }
    #[test]
    fn a_list_is_searched_by_typing() {
        let mut f = form(Kind::Tracks);
        f.active = f.fields.iter().position(|x| x.name == "On net").unwrap();
        for key in ["s", "i"] {
            assert!(f.key(key, false, Some(key)).is_none());
        }
        f.key("enter", false, None);
        assert_eq!(f.chosen("On net"), Some("SIG"));
        f.key("left", false, None);
        assert_eq!(f.chosen("On net"), Some("GND"));
        // A net is found as it is read, and stays what it is in the file.
        let i = f.active;
        f.fields[i].value = Value::One(["any", "/VPP{slash}MCLR", "GND"].map(String::from).to_vec(), 2);
        for typed in ["vpp/m", "P{slash}M"] {
            f.press(i);
            assert!(f.key(typed, false, Some(typed)).is_none());
            f.key("enter", false, None);
            assert_eq!(f.chosen("On net"), Some("/VPP{slash}MCLR"), "{typed}");
            f.turn(false);
        }
        assert_eq!(f.fields[i].said("/VPP{slash}MCLR"), "/VPP/MCLR");
        let mut f = form(Kind::Layers);
        set(&mut f, "F.Cu", "B.Cu");
        assert_eq!(f.edit().unwrap().1, "2 items on these layers. What is on B.Cu stays there too");
        set(&mut f, "B.Cu", "F.Cu");
        assert_eq!(f.edit().unwrap().1, "4 items on these layers");
    }

    #[test]
    fn edit_tracks_and_vias_honors_custom_dru_rules() {
        let mut f = form(Kind::Tracks);
        f.dru_rules = crate::engine::parse_dru_rules(
            r#"(version 1)
(rule "Power F.Cu width"
    (layer "F.Cu")
    (condition "A.NetClass == 'Power'")
    (constraint track_width (min 0.7mm) (opt 0.8mm))
)
(rule "Power via size"
    (condition "A.hasNetclass('Power')")
    (constraint via_diameter (opt 1.0mm))
    (constraint hole_size (min 0.5mm))
)
"#,
        );
        set(&mut f, "Track width", "as the net class has it");
        set(&mut f, "Via size / drill", "as the net class has it");
        // Track 1 (GND/Power on F.Cu) takes DRU 0.8mm; track 2 (GND/Power on B.Cu) keeps netclass 0.5mm;
        // track 3 (SIG/Default on F.Cu) keeps netclass 0.25mm; via 4 (GND/Power) takes DRU 1.0mm / 0.5mm.
        assert_eq!(
            changes(&f),
            [
                (1, "Width 0.8 mm".into()),
                (4, "Size 1 mm".into()),
                (4, "Drill 0.5 mm".into()),
            ]
        );
    }
}
