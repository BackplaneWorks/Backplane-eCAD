//! The checks whose severity can be set, in the order and under the headings of KiCad's page
//! (`DRC_ITEM::allItemTypes`, `ERC_ITEM::allItemTypes`), and what they are when a project does not say
//! (`BOARD_DESIGN_SETTINGS`, `ERC_SETTINGS`).
use super::*;

/// The name in the file, what it is about, and its severity when the project has none. A heading has only the text.
pub(super) type Check = (&'static str, &'static str, &'static str);

/// KiCad 8 wrote the first name for the second.
const OLD_HOLES: (&str, &str) = ("hole_near_hole", "hole_to_hole");
/// KiCad offers only the pin conflicts map or nothing here.
pub(super) const PINS: &str = "pin_to_pin";

pub(super) fn all(table: Table) -> &'static [Check] {
    if table == Table::Erc { ERC } else { DRC }
}
fn known(table: Table) -> impl Iterator<Item = &'static Check> {
    all(table).iter().filter(|c| !c.0.is_empty())
}
pub(super) fn is_pins(table: Table, row: usize) -> bool {
    table == Table::Erc && known(table).nth(row).is_some_and(|c| c.0 == PINS)
}

impl BoardSetup {
    /// All of KiCad's checks, then those that only the file knows.
    pub(super) fn name_checks(&mut self) {
        self.checks = [Table::Drc, Table::Erc].map(|t| {
            let mut names: Vec<String> = known(t).map(|c| c.0.to_owned()).collect();
            let there = self.project.pointer(&t.path()).and_then(Value::as_object);
            for name in there.into_iter().flat_map(|m| m.keys()) {
                let old = t == Table::Drc && (name == OLD_HOLES.0 || RENAMED.iter().any(|r| r.1 == name));
                if !old && !names.contains(name) {
                    names.push(name.clone());
                }
            }
            names
        });
    }
    /// The heading above this row, and what the row is about.
    pub(super) fn check_title(&self, table: Table, row: usize) -> (Option<&'static str>, String) {
        let list = all(table);
        match list.iter().enumerate().filter(|(_, c)| !c.0.is_empty()).nth(row) {
            Some((at, check)) => (list[at - 1].0.is_empty().then_some(list[at - 1].1), check.1.to_owned()),
            None => {
                let mut name = self.check_name(table, row).replace('_', " ");
                if let Some(first) = name.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                ((row == known(table).count()).then_some("Others in this Project"), name)
            }
        }
    }
    pub(super) fn severity_of(&self, table: Table, row: usize) -> String {
        let name = self.check_name(table, row);
        let there = self.project.pointer(&table.path());
        let said = |name: &str| there.and_then(|m| m.get(name)).and_then(Value::as_str);
        let said = match table {
            Table::Drc => said(self.stored(&table.path(), name)).or_else(|| said(OLD_HOLES.0).filter(|_| name == OLD_HOLES.1)),
            _ => said(name),
        };
        match said.or_else(|| known(table).nth(row).map(|c| c.2)).unwrap_or_default() {
            "warning" if is_pins(table, row) => "error".into(),
            s => s.into(),
        }
    }
}

pub(super) const DRC: &[Check] = &[
    ("", "Electrical", ""),
    ("shorting_items", "Items shorting two nets", "error"),
    ("tracks_crossing", "Tracks crossing", "error"),
    ("clearance", "Clearance violation", "error"),
    ("creepage", "Creepage violation", "error"),
    ("via_dangling", "Via is not connected or connected on only one layer", "warning"),
    ("track_dangling", "Track has unconnected end", "warning"),
    ("starved_thermal", "Thermal relief connection to zone incomplete", "error"),
    ("", "Design for Manufacturing", ""),
    ("copper_edge_clearance", "Board edge clearance violation", "error"),
    ("copper_outside_board", "Copper outside board outline", "warning"),
    ("hole_clearance", "Hole clearance violation", "error"),
    ("hole_to_hole", "Drilled hole too close to other hole", "warning"),
    ("holes_co_located", "Drilled holes co-located", "warning"),
    ("track_width", "Track width", "error"),
    ("track_angle", "Track angle", "error"),
    ("track_segment_length", "Track segment length", "error"),
    ("annular_width", "Annular width", "error"),
    ("drill_out_of_range", "Hole size out of range", "error"),
    ("microvia_drill_out_of_range", "Micro via hole size out of range", "error"),
    ("malformed_microvia_stack_span", "Microvia stack has malformed span", "error"),
    ("microvia_stack_not_filled", "Microvia under microvia not filled", "warning"),
    ("microvia_stack_depth", "Microvia stack too deep", "error"),
    ("hole_aspect_ratio", "Hole too deep for its diameter", "error"),
    ("microvia_crosses_core", "Microvia crosses core material", "warning"),
    ("microvia_spans_dielectrics", "Microvia spans more than one dielectric", "warning"),
    ("via_diameter", "Via diameter", "error"),
    ("courtyards_overlap", "Courtyards overlap", "error"),
    ("missing_courtyard", "Footprint has no courtyard defined", "ignore"),
    ("malformed_courtyard", "Footprint has malformed courtyard", "error"),
    ("invalid_outline", "Board has malformed outline", "error"),
    ("copper_sliver", "Copper sliver", "warning"),
    ("solder_mask_bridge", "Solder mask aperture bridges items with different nets", "error"),
    ("connection_width", "Copper connection too narrow", "warning"),
    ("track_on_post_machined_layer", "Track connected to post-machined or backdrilled layer", "error"),
    ("track_not_centered_on_via", "Track endpoint not centered on via", "ignore"),
    ("via_stitch_overlap", "Via-stitching zones overlap for same net", "error"),
    ("tuning_profile_track_geometries", "Tuning profile track geometries", "ignore"),
    ("", "Schematic Parity", ""),
    ("duplicate_footprints", "Duplicate footprints", "warning"),
    ("missing_footprint", "Missing footprint", "warning"),
    ("extra_footprint", "Extra footprint", "warning"),
    ("footprint_symbol_mismatch", "Footprint attributes don't match symbol", "warning"),
    ("footprint_symbol_field_mismatch", "Footprint field does not match symbol field", "warning"),
    ("footprint_filters_mismatch", "Footprint doesn't match symbol's footprint filters", "ignore"),
    ("net_conflict", "Pad net doesn't match schematic", "warning"),
    ("unconnected_items", "Missing connection between items", "error"),
    ("", "Signal Integrity", ""),
    ("length_out_of_range", "Track length out of range", "error"),
    ("net_chain_stub_length", "Net chain stub length out of range", "error"),
    ("net_chain_return_path", "Net chain routed without continuous copper on the required reference layer", "error"),
    ("net_chain_tuning_profiles", "Net chain nets do not have consistent tuning profile assignment", "error"),
    ("skew_out_of_range", "Skew between tracks out of range", "error"),
    ("too_many_vias", "Too many or too few vias on a connection", "error"),
    ("diff_pair_gap_out_of_range", "Differential pair gap out of range", "error"),
    ("diff_pair_uncoupled_length_too_long", "Differential uncoupled length too long", "error"),
    ("", "Readability", ""),
    ("silk_overlap", "Silkscreen clearance", "warning"),
    ("silk_over_copper", "Silkscreen clipped by solder mask", "warning"),
    ("silk_edge_clearance", "Silkscreen clipped by board edge", "warning"),
    ("text_height", "Text height out of range", "warning"),
    ("line_width", "Line width out of range", "warning"),
    ("mirrored_text_on_front_layer", "Mirrored text on front layer", "warning"),
    ("nonmirrored_text_on_back_layer", "Non-Mirrored text on back layer", "warning"),
    ("", "Miscellaneous", ""),
    ("items_not_allowed", "Items not allowed", "error"),
    ("text_on_edge_cuts", "Text or graphic on Edge.Cuts layer", "error"),
    ("isolated_copper", "Isolated copper fill", "warning"),
    ("footprint", "Footprint is not valid", "error"),
    ("padstack", "Padstack is questionable", "warning"),
    ("pth_inside_courtyard", "PTH inside courtyard", "error"),
    ("npth_inside_courtyard", "NPTH inside courtyard", "error"),
    ("item_on_disabled_layer", "Item on a disabled copper layer", "error"),
    ("unresolved_variable", "Unresolved text variable", "error"),
    ("assertion_failure", "Assertion failure", "error"),
    ("footprint_type_mismatch", "Footprint component type doesn't match footprint pads", "ignore"),
    ("lib_footprint_issues", "Footprint not found in libraries", "warning"),
    ("lib_footprint_mismatch", "Footprint doesn't match copy in library", "warning"),
    ("through_hole_pad_without_hole", "Through hole pad has no hole", "error"),
    ("footprint_scaled_with_pads", "Footprint with pads is scaled (physical part size unchanged)", "warning"),
    ("missing_tuning_profile", "Missing tuning profile", "warning"),
    ("", "Rigid-Flex", ""),
    ("flex_structure", "Invalid rigid-flex construction", "error"),
    ("flex_bend_keepout", "Item inside flex bend keepout", "error"),
    ("flex_transition_keepout", "Pad or via too close to rigid-flex transition", "error"),
    ("flex_bend_crossing_angle", "Track not perpendicular to bend line", "warning"),
    ("flex_stacked_copper", "Stacked copper on adjacent flex layers (I-beam)", "warning"),
    ("flex_coverlay_opening", "Pad not exposed by coverlay opening", "error"),
    ("flex_stiffener_clearance", "Stiffener too close to bend or outside its region", "error"),
    ("flex_missing_teardrop", "Track-to-pad junction on flex without teardrop", "warning"),
];
pub(super) const ERC: &[Check] = &[
    ("", "Connections", ""),
    ("pin_not_connected", "Pin not connected", "error"),
    ("pin_not_driven", "Input pin not driven by any Output pins", "error"),
    ("power_pin_not_driven", "Input Power pin not driven by any Output Power pins", "error"),
    ("no_connect_connected", "A pin with a \"no connection\" flag is connected", "warning"),
    ("no_connect_dangling", "Unconnected \"no connection\" flag", "warning"),
    ("label_dangling", "Label not connected", "error"),
    ("isolated_pin_label", "Label connected to only one pin", "warning"),
    ("single_global_label", "Global label only appears once in the schematic", "ignore"),
    ("same_local_global_label", "Local and global labels have same name", "warning"),
    ("same_local_global_power", "Local and global power symbols have same name", "warning"),
    ("wire_dangling", "Wires not connected to anything", "error"),
    ("bus_entry_needed", "Bus Entry needed", "error"),
    ("endpoint_off_grid", "Symbol pin or wire end off connection grid", "warning"),
    ("four_way_junction", "Four connection points are joined together", "ignore"),
    ("label_multiple_wires", "Label connects more than one wire", "warning"),
    ("unconnected_wire_endpoint", "Unconnected wire endpoint", "warning"),
    ("empty_label_name", "Label has an empty name", "error"),
    ("empty_power_value", "Power symbol has an empty value", "error"),
    ("wired_implicit_power", "Wired hidden power input pin also connects globally by name", "warning"),
    ("", "Conflicts", ""),
    ("duplicate_reference", "Duplicate reference designators", "error"),
    ("pin_to_pin", "Conflict problem between pins (error: as the pin conflicts map says)", "error"),
    ("unit_value_mismatch", "Units of same symbol have different values", "error"),
    ("different_unit_footprint", "Different footprint assigned in another unit of the symbol", "error"),
    ("different_unit_net", "Different net assigned to a shared pin in another unit of the symbol", "error"),
    ("duplicate_sheet_names", "Duplicate sheet names within a given sheet", "error"),
    ("duplicate_sheet_suffix", "Reused sheets have the same reference suffix", "error"),
    ("hier_label_mismatch", "Mismatch between hierarchical labels and sheet pins", "error"),
    ("multiple_net_names", "More than one name given to this bus or net", "warning"),
    ("bus_definition_conflict", "Conflict between bus alias definitions across schematic sheets", "error"),
    ("bus_to_bus_conflict", "Buses are graphically connected but share no bus members", "error"),
    ("bus_to_net_conflict", "Invalid connection between bus and net items", "error"),
    ("net_not_bus_member", "Net is graphically connected to a bus but not a bus member", "warning"),
    ("ground_pin_not_ground", "Ground pin not connected to ground net", "warning"),
    ("", "Miscellaneous", ""),
    ("stacked_pin_name", "Pin name resembles stacked pin", "warning"),
    ("field_name_whitespace", "Field name has leading or trailing whitespace", "warning"),
    ("pin_map_bad_pad", "Pin map references a pad that does not exist on the footprint", "error"),
    ("pin_map_unmapped_pin", "Connected pin is not mapped to any footprint pad", "warning"),
    ("pin_map_duplicate_pad", "Two symbol pins are mapped to the same footprint pad", "error"),
    ("pin_map_stale_pin", "Pin map references a pin number that no longer exists on the symbol", "warning"),
    ("unannotated", "Symbol is not annotated", "error"),
    ("ref_suffix_mismatch", "Reference does not match its reused sheet", "warning"),
    ("unresolved_variable", "Unresolved text variable", "error"),
    ("undefined_netclass", "Undefined netclass", "error"),
    ("simulation_model_issue", "SPICE model issue", "ignore"),
    ("similar_labels", "Labels are similar", "warning"),
    ("similar_power", "Power pins are similar", "warning"),
    ("similar_label_and_power", "Power pin and label are similar", "warning"),
    ("lib_symbol_issues", "Library symbol issue", "warning"),
    ("lib_symbol_mismatch", "Symbol doesn't match copy in library", "warning"),
    ("lib_part_not_released", "Team library part is not released", "warning"),
    ("footprint_link_issues", "Footprint link issue", "warning"),
    ("footprint_filter", "Assigned footprint doesn't match footprint filters", "ignore"),
    ("extra_units", "Symbol has more units than are defined", "error"),
    ("missing_unit", "Symbol has units that are not placed", "warning"),
    ("missing_input_pin", "Symbol has input pins that are not placed", "warning"),
    ("missing_bidi_pin", "Symbol has bidirectional pins that are not placed", "warning"),
    ("missing_power_pin", "Symbol has power input pins that are not placed", "error"),
    ("variant_symbol_invalid", "Variant symbol not found in libraries", "error"),
    ("variant_symbol_incompatible", "Variant symbol is not pin-compatible", "warning"),
];
