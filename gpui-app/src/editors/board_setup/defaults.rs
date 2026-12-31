//! The pages whose cells are each one value of the project: what new text, drawings, zones and tuning patterns
//! start with, tuning profiles and component classes.
use std::sync::LazyLock;

use serde_json::{Value, json};

use super::rule_pages::{self, What};
use super::sheets;
use super::{BoardSetup, Cell, Choice, Column, Count, Kind, Length, Number, Signed, Size, Table, Text, YES, atom, col, list, plain, sexpr};
use crate::editors::tune;

const DEFAULTS: &str = "/board/design_settings/defaults";
pub(super) const PROFILES: &str = "/tuning_profiles/tuning_profiles_impedance_geometric";
pub(super) const ASSIGNMENTS: &str = "/component_class_settings/assignments";

/// The layers that share their defaults: KiCad's word in the project, and its name.
const GROUPS: [(&str, &str); 6] =
    [("silk", "Silk Layers"), ("copper", "Copper Layers"), ("board_outline", "Edge Cuts"), ("courtyard", "Courtyards"), ("fab", "Fab Layers"), ("other", "Other Layers")];
pub(super) const TEXTS: &[Column] = &[
    col("", "Layers", Text),
    col("line_width", "Line width", Size),
    col("text_size_h", "Text width", Size),
    col("text_size_v", "Text height", Size),
    col("text_thickness", "Text line", Size),
    col("text_italic", "Italic", YES),
    col("text_upright", "Keep upright", YES),
];
/// What KiCad has for new text and lines where the project says nothing.
pub(crate) fn usual_style(group: &str, key: &str) -> f64 {
    match (group, key) {
        ("board_outline" | "courtyard", "line_width") => 0.05,
        ("copper", "line_width") => 0.2,
        (_, "line_width") => 0.1,
        ("copper", "text_thickness") => 0.3,
        ("silk", "text_thickness") => 0.1,
        (_, "text_thickness") => 0.15,
        ("copper", _) => 1.5,
        _ => 1.,
    }
}

/// The first two are in the board, `pcbplotparams`.
pub(super) const FORMAT: &[Column] = &[
    col("dashed_line_dash_ratio", "Length of a dash, in line widths", Number),
    col("dashed_line_gap_ratio", "Length of a gap, in line widths", Number),
    col("apply_defaults_to_fp_fields", "New footprints: fields take the defaults", YES),
    col("apply_defaults_to_fp_text", "New footprints: other text takes them", YES),
    col("apply_defaults_to_fp_shapes", "New footprints: drawings take them", YES),
    col("apply_defaults_to_fp_dimensions", "New footprints: dimensions take them", YES),
    col("apply_defaults_to_fp_barcodes", "New footprints: barcodes take them", YES),
];
/// All but the last are in the board, `setup`.
pub(super) const MASK: &[Column] = &[
    col("pad_to_mask_clearance", "Solder mask expansion", super::Shift),
    col("solder_mask_min_width", "Solder mask minimum web width", Length),
    col("allow_soldermask_bridges_in_footprints", "Allow bridged mask apertures between pads in footprints", YES),
    col("pad_to_paste_clearance", "Solder paste clearance", super::Shift),
    col("pad_to_paste_clearance_ratio", "Solder paste relative clearance %", Signed),
    col("solder_mask_to_copper_clearance", "Solder mask to copper clearance", Length),
];
pub(super) const MEANDER: &[Column] = &[
    col("", "For", Text),
    col("min_amplitude", "Min. height", Size),
    col("max_amplitude", "Max. height", Size),
    col("spacing", "Spacing", Size),
    col("corner_style", "Corners", Choice(&["chamfer", "fillet"])),
    col("corner_radius_percentage", "Radius %", Number),
    col("single_sided", "Single-sided", YES),
];
pub(super) const ZONE: &[Column] = &[
    col("min_clearance", "Clearance", Length),
    col("min_thickness", "Minimum width", Size),
    col("pad_connection", "Pad connections", Choice(&["none", "thermal reliefs", "solid", "reliefs for PTH"])),
    col("thermal_relief_gap", "Thermal relief gap", Length),
    col("thermal_relief_spoke_width", "Thermal spoke width", Length),
    col("corner_smoothing", "Corner smoothing", Choice(&["none", "chamfer", "fillet"])),
    col("corner_radius", "Chamfer or fillet size", Length),
    col("remove_islands", "Remove islands", Choice(&["always", "never", "below area"])),
    col("min_island_area", "Smallest island, mm\u{b2}", Number),
    col("fill_mode", "Fill", Choice(&["solid", "hatched", "thieving"])),
    col("hatch_orientation", "Hatch orientation, \u{b0}", Signed),
    col("hatch_thickness", "Hatch thickness", Length),
    col("hatch_gap", "Hatch gap", Length),
    col("hatch_smoothing_level", "Hatch smoothing effort, 0 to 3", Count),
    col("hatch_smoothing_value", "Hatch smoothing amount, 0 to 1", Number),
    col("border_display_style", "Outline shown", Choice(&["line", "hatched", "hatched edge", "hidden"])),
    col("border_hatch_pitch", "Outline hatch pitch", Size),
];
pub(super) const PROFILE: &[Column] = &[
    col("profile_name", "Profile", Text),
    col("type", "For", Choice(&["single", "differential"])),
    col("target_impedance", "Impedance \u{3a9}", Number),
    col("frequency", "GHz", Number),
    col("model_solder_mask", "Solder mask", YES),
    col("enable_time_domain_tuning", "By time", YES),
    col("via_prop_delay", "Vias ps/cm", Number),
    col("net_chain_bridge_prop_delay", "Bridges ps/cm", Number),
];
pub(super) const LANE: &[Column] = &[
    col("signal_layer", "Signal layer", Text),
    col("top_reference_layer", "Reference above", Text),
    col("bottom_reference_layer", "Reference below", Text),
    col("width", "Track width", Length),
    col("diff_pair_gap", "Pair gap", Length),
    col("delay", "Delay ps/cm", Number),
];
pub(super) const HOP: &[Column] = &[
    col("signal_layer_from", "Signal from", Text),
    col("signal_layer_to", "Signal to", Text),
    col("via_layer_from", "Via from", Text),
    col("via_layer_to", "Via to", Text),
    col("delay", "Delay ps", Number),
];
pub(super) const SHEET_CLASS: &[Column] = &[col("/component_class_settings/sheet_component_classes/enabled", "Each hierarchical sheet is a component class", YES)];
pub(super) const ASSIGN: &[Column] = &[col("component_class", "Component class", Text), col("conditions_operator", "Footprints that match", Choice(&["ALL", "ANY"]))];
const KINDS: [(&str, &str); 7] = [
    ("REFERENCE", "reference"),
    ("FOOTPRINT", "footprint"),
    ("SIDE", "side"),
    ("ROTATION", "rotation"),
    ("FOOTPRINT_FIELD", "field"),
    ("SHEET_NAME", "sheet"),
    ("CUSTOM", "custom rule"),
];
const KIND_NAMES: [&str; 7] = ["reference", "footprint", "side", "rotation", "field", "sheet", "custom rule"];
pub(super) const WHEN: &[Column] = &[col("type", "Match", Choice(&KIND_NAMES)), col("primary", "Is", Text), col("secondary", "With the value", Text)];

static RULES: LazyLock<Vec<Vec<Column>>> = LazyLock::new(|| {
    let of = |h: rule_pages::Head| Column { key: "", label: h.label, kind: rule_pages::choices(h.what).map_or(Text, Choice) };
    (0..rule_pages::PAGES.len()).map(|p| rule_pages::heads(p).into_iter().map(of).collect()).collect()
});
pub(super) fn rule_columns(page: usize) -> &'static [Column] {
    &RULES[page]
}

/// How a value stands in the file.
#[derive(Clone, Copy, PartialEq)]
enum As {
    /// This many times the figure shown.
    Times(f64),
    /// The same, without a fraction.
    Whole(f64),
    Flag,
    /// The place of the word among the choices.
    Index,
    Word,
    /// In mils, shown in mm.
    Mils,
    /// A part of one, shown in %.
    Share,
    /// This word stands for "Auto".
    Auto(&'static str),
    /// As `Index`, after a first choice that stands for nothing at all.
    Later,
}
/// Where a cell's value stands in the project, what it is when it is missing, and its range.
struct Slot {
    at: String,
    how: As,
    usual: String,
    range: Option<[f64; 2]>,
}

/// `REFERENCE-1` is the second condition of its kind.
fn kind_of_condition(key: &str) -> &str {
    key.split('-').next().unwrap_or(key)
}

impl BoardSetup {
    fn slot(&self, Cell(table, row, column): Cell) -> Option<Slot> {
        let how = |kind: Kind| match kind {
            YES => As::Flag,
            Choice(_) => As::Index,
            Text => As::Word,
            _ => As::Times(1.),
        };
        let slot = |at: String, how: As, usual: &str, range: Option<[f64; 2]>| Some(Slot { at, how, usual: usual.to_owned(), range });
        match table {
            Table::TextDefault if column > 0 => {
                let (group, key) = (GROUPS[row].0, TEXTS[column].key);
                let (usual, range) = match key {
                    "text_italic" | "text_upright" => ("no".to_owned(), None),
                    "line_width" | "text_thickness" => (plain(usual_style(group, key)), Some([0.005, 100.])),
                    _ => (plain(usual_style(group, key)), Some([0.001, 250.])),
                };
                slot(format!("{DEFAULTS}/{group}_{key}"), how(TEXTS[column].kind), &usual, range)
            }
            Table::Format if row > 1 => slot(format!("{DEFAULTS}/{}", FORMAT[row].key), As::Flag, "no", None),
            Table::Mask if row == MASK.len() - 1 => slot(format!("/board/design_settings/rules/{}", MASK[row].key), As::Times(1.), "0", Some([0., 25.])),
            Table::Meander if column > 0 => {
                let (kind, field) = (tune::Kind::ALL[row], &MEANDER[column]);
                let usual = tune::Meander::of(kind);
                let (usual, range) = match field.key {
                    "min_amplitude" => (plain(usual.least), None),
                    "max_amplitude" => (plain(usual.most), None),
                    "spacing" => (plain(usual.spacing), None),
                    "corner_style" => (if usual.round { "fillet" } else { "chamfer" }.into(), None),
                    "corner_radius_percentage" => (plain(usual.radius), Some([0., 100.])),
                    _ => (if usual.one_side { "yes" } else { "no" }.into(), None),
                };
                let how = if field.key == "corner_radius_percentage" { As::Whole(1.) } else { how(field.kind) };
                slot(format!("{}/{}", kind.place(), field.key), how, &usual, range)
            }
            Table::Zone => {
                let field = &ZONE[row];
                let (usual, range) = match field.key {
                    "min_clearance" => ("0.5", [0., 25.]),
                    "min_thickness" => ("0.25", [0.025, 25.]),
                    "hatch_thickness" => ("1", [0., 25.]),
                    "hatch_gap" => ("1.5", [0., 25.]),
                    "hatch_orientation" => ("0", [-360., 360.]),
                    "hatch_smoothing_level" => ("0", [0., 3.]),
                    "hatch_smoothing_value" => ("0.1", [0., 1.]),
                    "border_hatch_pitch" => ("0.5", [0.1, 2.]),
                    "thermal_relief_gap" | "thermal_relief_spoke_width" => ("0.5", [0., 25.]),
                    "min_island_area" => ("10", [0., 1e6]),
                    "corner_radius" => ("0", [0., 1000.]),
                    "fill_mode" => ("solid", [0.; 2]),
                    "border_display_style" => ("hatched edge", [0.; 2]),
                    "pad_connection" => ("thermal reliefs", [0.; 2]),
                    "corner_smoothing" => ("none", [0.; 2]),
                    _ => ("always", [0.; 2]),
                };
                slot(format!("{DEFAULTS}/zones/{}", field.key), if field.kind == Count { As::Whole(1.) } else { how(field.kind) }, usual, (range != [0.; 2]).then_some(range))
            }
            Table::Profile => {
                let field = &PROFILE[column];
                let (how, usual, range) = match field.key {
                    "frequency" => (As::Times(1e9), "1", Some([0., 1000.])),
                    "target_impedance" => (As::Times(1.), "0", Some([0., 1000.])),
                    // Attoseconds for each millimetre.
                    "via_prop_delay" | "net_chain_bridge_prop_delay" => (As::Whole(1e5), "0", Some([0., 20000.])),
                    "type" => (As::Index, "single", None),
                    "profile_name" => (As::Word, "", None),
                    _ => (As::Flag, "no", None),
                };
                slot(format!("{PROFILES}/{row}/{}", field.key), how, usual, range)
            }
            Table::Lane(profile) => {
                let (how, range) = match LANE[column].key {
                    "width" | "diff_pair_gap" => (As::Whole(1e6), Some([0., 1000.])),
                    "delay" => (As::Whole(1e5), Some([0., 20000.])),
                    _ => (As::Word, None),
                };
                slot(format!("{PROFILES}/{profile}/layer_entries/{row}/{}", LANE[column].key), how, if how == As::Word { "" } else { "0" }, range)
            }
            Table::Hop(profile) => {
                let how = if HOP[column].key == "delay" { As::Whole(1e6) } else { As::Word };
                slot(format!("{PROFILES}/{profile}/via_overrides/{row}/{}", HOP[column].key), how, if how == As::Word { "" } else { "0" }, (how != As::Word).then_some([0., 2000.]))
            }
            Table::SheetClass => slot(SHEET_CLASS[row].key.to_owned(), As::Flag, "no", None),
            Table::Assign => slot(format!("{ASSIGNMENTS}/{row}/{}", ASSIGN[column].key), As::Word, ["", "ALL"][column], None),
            Table::When(assignment) if column > 0 => {
                let key = self.conditions(assignment).nth(row)?.0.replace('~', "~0").replace('/', "~1");
                slot(format!("{ASSIGNMENTS}/{assignment}/conditions/{key}/{}", WHEN[column].key), As::Word, "", None)
            }
            Table::SheetFormat => {
                let field = &sheets::FORMATTING[row];
                let mils = |v: f64| v * 0.0254;
                let (how, usual, range) = match field.key {
                    "default_text_size" => (As::Mils, plain(mils(50.)), Some([5., 1000.].map(mils))),
                    "default_line_thickness" => (As::Mils, plain(mils(6.)), Some([5., 1000.].map(mils))),
                    "pin_symbol_size" => (As::Mils, plain(mils(25.)), Some([0., 1000.].map(mils))),
                    "/schematic/connection_grid_size" => (As::Mils, plain(mils(50.)), Some([25., 10000.].map(mils))),
                    "text_offset_ratio" => (As::Share, "15".into(), Some([0., 200.])),
                    "label_size_ratio" => (As::Share, "37.5".into(), Some([0., 200.])),
                    "overbar_offset_ratio" => (As::Share, "123".into(), Some([0., 1000.])),
                    "dashed_lines_dash_length_ratio" => (As::Times(1.), "12".into(), Some([0.001, 1000.])),
                    "dashed_lines_gap_length_ratio" => (As::Times(1.), "3".into(), Some([0.001, 1000.])),
                    "operating_point_overlay_v_precision" | "operating_point_overlay_i_precision" => (As::Whole(1.), "3".into(), Some([1., 10.])),
                    "operating_point_overlay_v_range" => (As::Auto("~V"), "Auto".into(), None),
                    "operating_point_overlay_i_range" => (As::Auto("~A"), "Auto".into(), None),
                    "junction_size_choice" => (As::Index, "default".into(), None),
                    "hop_over_size_choice" => (As::Index, "none".into(), None),
                    "intersheets_ref_prefix" => (As::Word, "[".into(), None),
                    "intersheets_ref_suffix" => (As::Word, "]".into(), None),
                    "show_dnp_markers" | "intersheets_ref_own_page" => (As::Flag, "yes".into(), None),
                    _ => (As::Flag, "no".into(), None),
                };
                // Where the person's own settings of the editor have it.
                let own = match field.key {
                    k if k.starts_with("intersheets_ref_") && field.kind == Text => format!("/remote_symbols/{k}"),
                    k if k.starts_with("intersheets_ref_") => format!("/find_replace/{k}"),
                    k @ ("default_text_size" | "default_line_thickness" | "pin_symbol_size" | "junction_size_choice" | "hop_over_size_choice") => format!("/drawing/{k}"),
                    _ => String::new(),
                };
                let own = self.usual_of(&own).filter(|_| !own.is_empty()).and_then(|v| shown(v, how, field.kind));
                let own = own.filter(|v| range.is_none_or(|[least, most]| v.parse::<f64>().is_ok_and(|v| (least..=most).contains(&v))));
                let at = if field.key.starts_with('/') { field.key.to_owned() } else { format!("/schematic/drawing/{}", field.key) };
                slot(at, how, &own.unwrap_or(usual), range)
            }
            Table::Annotation if row > 0 => {
                let field = &sheets::ANNOTATION[row];
                let (how, usual, range) = match field.key {
                    "annotation/sort_order" => (As::Index, "by X position", None),
                    "annotation/method" => (As::Index, "first free after", None),
                    "annotate_start_num" => (As::Whole(1.), "0", Some([0., 1e6])),
                    "annotation/reused_sheet_suffixes" => (As::Flag, "no", None),
                    _ => (As::Flag, "yes", None),
                };
                slot(format!("/schematic/{}", field.key), how, usual, range)
            }
            Table::Compare => {
                let key = sheets::COMPARE[row].key;
                slot(format!("/schematic/compare_symbols/{key}"), As::Flag, if Self::is_compared(key) { "yes" } else { "no" }, None)
            }
            Table::FieldName | Table::BomPreset | Table::BomFormat => {
                let field = &table.columns()[column];
                slot(format!("{}/{row}/{}", table.path(), field.key), how(field.kind), if field.kind == Text { "" } else { "no" }, None)
            }
            Table::Wire => {
                let field = &sheets::WIRE[column];
                let default = self.is_default(row);
                let (how, usual, range) = match field.key {
                    "wire_width" => (As::Mils, plain(6. * 0.0254), Some([0.0001, 25.4])),
                    "bus_width" => (As::Mils, plain(12. * 0.0254), Some([0.0001, 25.4])),
                    "line_style" => (As::Later, "solid".into(), None),
                    _ => (As::Word, String::new(), None),
                };
                slot(format!("/net_settings/classes/{row}/{}", field.key), how, if default { &usual } else { "" }, range)
            }
            _ => None,
        }
    }
    pub(super) fn conditions(&self, assignment: usize) -> impl Iterator<Item = (&String, &Value)> {
        self.project.pointer(&format!("{ASSIGNMENTS}/{assignment}/conditions")).and_then(Value::as_object).into_iter().flatten()
    }
    /// The value of a cell on one of these pages.
    pub(super) fn default_raw(&self, cell: Cell) -> Option<String> {
        let Cell(table, row, column) = cell;
        match table {
            Table::TextDefault if column == 0 => return Some(GROUPS[row].1.into()),
            Table::Meander if column == 0 => return Some(["Single tracks", "Differential pairs", "Skew of pairs"][row].into()),
            Table::Format if row < 2 => return Some(self.dash(row).map_or(["12", "3"][row].into(), plain)),
            Table::Mask if row < MASK.len() - 1 => return Some(self.mask(row)),
            Table::Annotation if row == 0 => return Some(self.notation()),
            Table::When(a) if column == 0 => {
                let key = kind_of_condition(self.conditions(a).nth(row)?.0);
                return KINDS.iter().find(|k| k.0 == key).map(|k| k.1.to_owned());
            }
            _ => {}
        }
        let slot = self.slot(cell)?;
        let there = self.project.pointer(&slot.at).and_then(|v| shown(v, slot.how, super::kind_of(cell)));
        // KiCad's word for no color at all.
        let there = there.filter(|v| table != Table::Wire || !v.ends_with(", 0.000)"));
        Some(there.unwrap_or(slot.usual))
    }
    pub(super) fn set_default(&mut self, cell: Cell, value: &str) -> Result<(), String> {
        let Cell(table, row, column) = cell;
        match table {
            Table::Format if row < 2 => {
                let v: f64 = value.parse().unwrap_or(0.);
                if !(0.1..=1000.).contains(&v) {
                    return Err("This is from 0.1 to 1000 line widths".into());
                }
                return self.set_dash(row, v);
            }
            Table::Mask if row < MASK.len() - 1 => return self.set_mask(row, value),
            Table::Annotation if row == 0 => return self.set_notation(value),
            Table::FieldName if column == 0 => self.check_field_name(row, value)?,
            Table::When(a) if column == 0 => {
                let new = KINDS.iter().find(|k| k.1 == value).ok_or("Unknown condition")?.0;
                return self.set_kind(a, row, new);
            }
            _ => {}
        }
        let slot = self.slot(cell).ok_or("This cannot be changed")?;
        let kind = super::kind_of(cell);
        let new = match slot.how {
            As::Flag => json!(value == "yes"),
            As::Index => {
                let Choice(all) = kind else { return Err("Unknown setting".into()) };
                json!(all.iter().position(|c| *c == value).ok_or("Unknown setting")?)
            }
            // Without a value of its own the class takes the default one's.
            _ if table == Table::Wire && value.is_empty() && column != 3 => {
                let class = &mut self.entries_mut(table)[row];
                drop(class.as_object_mut().and_then(|c| c.shift_remove(sheets::WIRE[column].key)));
                return Ok(());
            }
            As::Later => {
                let Choice(all) = kind else { return Err("Unknown setting".into()) };
                json!(all.iter().skip(1).position(|c| *c == value).ok_or("Unknown setting")?)
            }
            As::Auto(word) => json!(if value == "Auto" { word } else { value }),
            As::Word => json!(self.word_for(cell, value)?),
            As::Times(_) | As::Whole(_) | As::Mils | As::Share => {
                let v: f64 = value.parse().map_err(|_| format!("\"{value}\" is not a number"))?;
                if let Some([least, most]) = slot.range && !(least..=most).contains(&v) {
                    let length = matches!(kind, Size | Length | super::Shift);
                    let said = |v: f64| if length { format!("{} {}", self.figure_of(v), self.unit_name()) } else { plain(v) };
                    return Err(format!("This is from {} to {}", said(least), said(most)));
                }
                match slot.how {
                    As::Whole(1.) if v.fract() != 0. => return Err("This is a whole number".into()),
                    As::Whole(by) => json!((v * by).round() as i64),
                    As::Times(by) if by != 1. => json!((v * by).round()),
                    As::Mils => {
                        let mils = (v / 0.0254 * 1e6).round() / 1e6;
                        if mils.fract() == 0. && table == Table::Wire { json!(mils as i64) } else { json!(mils) }
                    }
                    As::Share => json!((v * 1e6).round() / 1e8),
                    _ => json!(v),
                }
            }
        };
        if table == Table::Meander {
            self.check_heights(cell, value)?;
        }
        if (table, column) == (Table::Profile, 0) {
            let was = self.default_raw(cell).unwrap_or_default();
            self.follow_profile(&was, value);
        }
        self.put_at(&slot.at, new)?;
        if table == Table::TextDefault {
            return self.fit_text(row, column);
        }
        Ok(())
    }
    /// Sets the value at a pointer that may lead through lists.
    fn put_at(&mut self, at: &str, new: Value) -> Result<(), String> {
        let (parent, key) = at.rsplit_once('/').ok_or("No such setting")?;
        if self.project.pointer(parent).is_none_or(|p| !p.is_object()) {
            self.place(parent, json!({}));
        }
        let key = key.replace("~1", "/").replace("~0", "~");
        self.project.pointer_mut(parent).and_then(Value::as_object_mut).ok_or("The project does not have this row any more")?.insert(key, new);
        Ok(())
    }
    /// A line of text is at most a quarter of its smaller side, as in KiCad.
    fn fit_text(&mut self, row: usize, column: usize) -> Result<(), String> {
        let of = |s: &Self, c: usize| s.default_raw(Cell(Table::TextDefault, row, c)).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.);
        let most = ((of(self, 2).min(of(self, 3)) / 4. * 1e6).floor() / 1e6).max(0.005);
        if !(2..=4).contains(&column) || of(self, 4) <= most {
            return Ok(());
        }
        let slot = self.slot(Cell(Table::TextDefault, row, 4)).ok_or("This cannot be changed")?;
        self.put_at(&slot.at, json!(most))?;
        if column < 4 { Ok(()) } else { Err(format!("Text this small has lines of at most {} {}, a quarter of its size. That is set now", self.figure_of(most), self.unit_name())) }
    }
    fn check_heights(&self, Cell(table, row, column): Cell, value: &str) -> Result<(), String> {
        let of = |c: usize| if c == column { value.parse::<f64>().ok() } else { self.default_raw(Cell(table, row, c)).and_then(|v| v.parse().ok()) };
        match (of(1), of(2)) {
            (Some(least), Some(most)) if (1..=2).contains(&column) && least > most => Err("The least height cannot be more than the greatest".into()),
            _ => Ok(()),
        }
    }
    /// What goes into a cell of words, by what it names.
    fn word_for(&self, Cell(table, row, column): Cell, value: &str) -> Result<String, String> {
        let layer = |v: &str| self.copper_names().into_iter().find(|l| l.eq_ignore_ascii_case(v)).ok_or_else(|| format!("{v} is not a copper layer of this board"));
        match table {
            Table::Profile => {
                if (0..self.rows(table)).any(|r| r != row && self.default_raw(Cell(table, r, 0)).as_deref() == Some(value)) {
                    return Err(format!("There already is a tuning profile \"{value}\""));
                }
                Ok(value.to_owned())
            }
            Table::Wire if value.is_empty() => Ok("rgba(0, 0, 0, 0.000)".into()),
            Table::Wire => super::color_word(value).ok_or_else(|| format!("\"{value}\" is not a color. Write it as #FF8000 or rgb(255, 128, 0)")),
            Table::Lane(_) if column > 0 && value.is_empty() => Ok("UNDEFINED".into()),
            Table::Lane(_) => {
                let layer = layer(value)?;
                if column == 0 && (0..self.rows(table)).any(|r| r != row && self.default_raw(Cell(table, r, 0)).as_ref() == Some(&layer)) {
                    return Err(format!("This profile already has a row for {layer}"));
                }
                Ok(layer)
            }
            Table::Hop(_) => layer(value),
            Table::When(a) => {
                let kind = self.default_raw(Cell(Table::When(a), row, 0)).unwrap_or_default();
                match (kind.as_str(), column) {
                    ("side", 1) => ["Any", "Front", "Back"].iter().find(|s| s.eq_ignore_ascii_case(value)).map(|s| (*s).to_owned()).ok_or("This is Any, Front or Back".into()),
                    ("rotation", 1) if value.eq_ignore_ascii_case("any") => Ok("Any".into()),
                    ("rotation", 1) => value.trim_end_matches('\u{b0}').trim().parse::<i32>().map(|v| v.to_string()).map_err(|_| "This is Any or a whole number of degrees".into()),
                    ("custom rule", 1) => rule_pages::check_condition(value).map(|()| value.to_owned()),
                    _ if value.contains(['\'', '"']) => Err("This cannot have quotes in it".into()),
                    _ => Ok(value.to_owned()),
                }
            }
            _ => Ok(value.to_owned()),
        }
    }
    /// Whether a cell of these pages may stay empty.
    pub(super) fn may_be_empty(&self, Cell(table, row, column): Cell) -> bool {
        matches!(table, Table::Lane(_) if column == 1 || column == 2) || matches!(table, Table::When(_)) || matches!(table, Table::Class if column >= 9)
            || matches!(table, Table::Wire if column > 0)
            || matches!(table, Table::Chain if column > 1)
            || matches!(table, Table::SheetFormat if sheets::FORMATTING[row].kind == Text)
    }
    pub(super) fn default_open(&self, Cell(table, row, column): Cell) -> Option<bool> {
        Some(match table {
            // Outlines and courtyards have no text.
            Table::TextDefault => column == 1 || column > 1 && !matches!(row, 2 | 3),
            Table::Meander => column > 0,
            Table::When(a) if column == 2 => self.default_raw(Cell(Table::When(a), row, 0)).as_deref() == Some("field"),
            // KiCad keeps no gap for single tracks.
            Table::Lane(p) if LANE[column].key == "diff_pair_gap" => self.default_raw(Cell(Table::Profile, p, 1)).as_deref() == Some("differential"),
            Table::Rule(page) => self.rule_list().open(row, rule_pages::heads(page)[column].what),
            _ => return None,
        })
    }

    // ---- in the board

    fn dash(&self, row: usize) -> Option<f64> {
        self.part("setup").get("pcbplotparams")?.get(FORMAT[row].key)?.num(0)
    }
    pub(super) fn set_dash(&mut self, row: usize, v: f64) -> Result<(), String> {
        let setup = self.part_mut("setup");
        if setup.get("pcbplotparams").is_none() {
            setup.set(list("pcbplotparams", []));
        }
        setup.get_mut("pcbplotparams").ok_or("The board has no plot settings")?.set(list(FORMAT[row].key, [sexpr::num(v)]));
        Ok(())
    }
    fn mask(&self, row: usize) -> String {
        let n = self.part("setup").get(MASK[row].key);
        match MASK[row].key {
            "allow_soldermask_bridges_in_footprints" => if n.is_some_and(|n| n.arg(0) != "no") { "yes" } else { "no" }.into(),
            "pad_to_paste_clearance_ratio" => plain((n.and_then(|n| n.num(0)).unwrap_or(0.) * 1e8).round() / 1e6),
            _ => plain(n.and_then(|n| n.num(0)).unwrap_or(0.)),
        }
    }
    fn set_mask(&mut self, row: usize, value: &str) -> Result<(), String> {
        let key = MASK[row].key;
        let v: f64 = value.parse().unwrap_or(0.);
        let new = match key {
            "allow_soldermask_bridges_in_footprints" => list(key, [atom(value)]),
            "pad_to_paste_clearance_ratio" if !(-100. ..=100.).contains(&v) => return Err("This is from -100 to 100 %".into()),
            "pad_to_paste_clearance_ratio" => list(key, [sexpr::num((v * 1e6).round() / 1e8)]),
            _ if v.abs() > 25. => return Err(format!("This is at most {} {}", self.figure_of(25.), self.unit_name())),
            _ => list(key, [sexpr::num(v)]),
        };
        put_mask(self.part_mut("setup"), key, Some(new));
        Ok(())
    }

    // ---- rows

    pub(super) fn new_profile(&self) -> Value {
        let taken = |n: &String| self.entries(Table::Profile).iter().any(|p| p["profile_name"] == n.as_str());
        let name = (1..).map(|n| format!("Profile {n}")).find(|n| !taken(n)).expect("endless");
        json!({
            "enable_time_domain_tuning": false, "frequency": 1e9, "layer_entries": [], "model_solder_mask": false, "net_chain_bridge_prop_delay": 0,
            "profile_name": name, "target_impedance": 50.0, "type": 0, "via_overrides": [], "via_prop_delay": 0,
        })
    }
    /// A row for the first copper layer without one, between its neighbours.
    pub(super) fn new_lane(&self, profile: usize) -> Result<Value, String> {
        let layers = self.copper();
        let has = |l: &String| self.entries(Table::Lane(profile)).iter().any(|e| e["signal_layer"] == l.as_str());
        let at = layers.iter().position(|l| !has(l)).ok_or("Every copper layer has a row already")?;
        let near = |i: Option<usize>| i.and_then(|i| layers.get(i)).map_or("UNDEFINED", String::as_str);
        Ok(json!({
            "bottom_reference_layer": near(Some(at + 1)), "delay": 0, "diff_pair_gap": 0, "signal_layer": layers[at],
            "top_reference_layer": near(at.checked_sub(1)), "width": 0,
        }))
    }
    pub(super) fn new_hop(&self) -> Value {
        let layers = self.copper();
        let (first, last) = (layers.first().cloned().unwrap_or_default(), layers.last().cloned().unwrap_or_default());
        json!({ "delay": 0, "signal_layer_from": first, "signal_layer_to": last, "via_layer_from": first, "via_layer_to": last })
    }
    pub(super) fn add_condition(&mut self, assignment: usize) -> Result<(), String> {
        let all = self.place_conditions(assignment)?;
        let key = free_key(all, "REFERENCE");
        all.insert(key, json!({}));
        Ok(())
    }
    pub(super) fn remove_condition(&mut self, assignment: usize, row: usize) -> Result<(), String> {
        let all = self.place_conditions(assignment)?;
        let key = all.keys().nth(row).cloned().ok_or("There is no such condition")?;
        all.shift_remove(&key);
        Ok(())
    }
    fn place_conditions(&mut self, assignment: usize) -> Result<&mut serde_json::Map<String, Value>, String> {
        let one = self.project.pointer_mut(&format!("{ASSIGNMENTS}/{assignment}")).and_then(Value::as_object_mut).ok_or("There is no such assignment")?;
        let all = one.entry("conditions").or_insert(json!({}));
        // KiCad writes nothing at all as null.
        if !all.is_object() {
            *all = json!({});
        }
        all.as_object_mut().ok_or_else(|| "There is no such assignment".into())
    }
    fn set_kind(&mut self, assignment: usize, row: usize, new: &str) -> Result<(), String> {
        let all = self.place_conditions(assignment)?;
        let was = std::mem::take(all);
        for (n, (key, mut value)) in was.into_iter().enumerate() {
            if n == row {
                // What fits one kind does not fit the next.
                value = if new == "SIDE" || new == "ROTATION" { json!({ "primary": "Any" }) } else { json!({}) };
            }
            let kind = if n == row { new } else { kind_of_condition(&key) };
            let key = free_key(all, kind);
            all.insert(key, value);
        }
        Ok(())
    }
    /// The net classes of a profile follow its new name, or lose it.
    pub(super) fn follow_profile(&mut self, was: &str, new: &str) {
        for class in self.project.pointer_mut("/net_settings/classes").and_then(Value::as_array_mut).into_iter().flatten() {
            if class["tuning_profile"] == was {
                class["tuning_profile"] = json!(new);
            }
        }
    }
    /// A tuning profile by its name, or by the beginning of it.
    pub(super) fn profile_named(&self, typed: &str) -> Result<String, String> {
        let names: Vec<String> = self.entries(Table::Profile).iter().filter_map(|p| p["profile_name"].as_str()).map(str::to_owned).collect();
        if typed.is_empty() || names.iter().any(|n| n == typed) {
            return Ok(typed.to_owned());
        }
        let found: Vec<_> = names.iter().filter(|n| n.to_lowercase().starts_with(&typed.to_lowercase())).collect();
        match found[..] {
            [one] => Ok(one.clone()),
            [] => Err(format!("There is no tuning profile \"{typed}\"")),
            _ => Err(format!("Several tuning profiles begin with \"{typed}\"")),
        }
    }
    /// What would keep KiCad from using the profiles and component classes.
    pub(super) fn wrong_default(&self) -> Option<(super::Tab, String)> {
        for p in 0..self.rows(Table::Profile) {
            let name = self.default_raw(Cell(Table::Profile, p, 0)).unwrap_or_default();
            if name.trim().is_empty() {
                return Some((super::Tab::Profiles, "A tuning profile has no name".into()));
            }
        }
        let nameless = (0..self.rows(Table::Assign)).any(|a| self.default_raw(Cell(Table::Assign, a, 0)).is_none_or(|n| n.trim().is_empty()));
        nameless.then(|| (super::Tab::Components, "A row has no component class".into()))
    }

    // ---- rules

    pub(super) fn set_rule(&mut self, what: What, rule: usize, typed: &str) -> Result<(), String> {
        let mut new = typed.to_owned();
        if what == What::Layer && !matches!(typed, "" | "outer" | "inner") {
            let layers = self.part("layers").items();
            let known = layers.iter().flat_map(|n| n.items().iter().enumerate()).filter(|(i, _)| *i == 1 || *i == 3).map(|(_, w)| w.text()).find(|n| n.eq_ignore_ascii_case(typed));
            new = known.ok_or_else(|| format!("{typed} is not a layer of this board. outer and inner stand for the copper layers"))?;
        }
        let splice = self.rule_list().set(rule, what, &new, self.unit)?;
        self.splice(splice);
        Ok(())
    }
    pub(super) fn splice(&mut self, change: Option<rule_pages::Splice>) {
        if let Some((range, new)) = change {
            self.rules.splice(range, &new);
        }
    }
}

impl crate::editors::tools::Tools {
    /// Takes up what the board has for new things. A zone figure that the person chose stays.
    pub(crate) fn follow_board(&mut self, now: crate::engine::dimensions::Style) {
        let (zone, was) = (&mut self.zone, &self.dimensions);
        let mine = [&mut zone.clearance, &mut zone.min_thickness, &mut zone.thermal_gap, &mut zone.thermal_bridge];
        for ((mine, was), now) in mine.into_iter().zip(was.zone).zip(now.zone) {
            if *mine == was {
                *mine = now;
            }
        }
        if zone.solid == was.solid {
            zone.solid = now.solid;
        }
        self.dimensions = now;
    }
}

/// A stored value as its cell shows it, lengths in mm.
fn shown(v: &Value, how: As, kind: Kind) -> Option<String> {
    let choice = |skip: usize| {
        let Choice(all) = kind else { return None };
        all.get(v.as_u64()? as usize + skip).map(|c| (*c).to_owned())
    };
    match how {
        As::Times(by) | As::Whole(by) => v.as_f64().map(|v| plain(v / by)),
        As::Mils => v.as_f64().map(|v| plain(v * 0.0254)),
        As::Share => v.as_f64().map(|v| plain((v * 1e8).round() / 1e6)),
        As::Flag => v.as_bool().map(|b| if b { "yes" } else { "no" }.to_owned()),
        As::Index => choice(0),
        As::Later => choice(1),
        As::Auto(word) => v.as_str().map(|s| if s == word { "Auto" } else { s }.to_owned()),
        As::Word => v.as_str().map(|s| if s == "UNDEFINED" { "" } else { s }.to_owned()),
    }
}
fn free_key(all: &serde_json::Map<String, Value>, kind: &str) -> String {
    if !all.contains_key(kind) {
        return kind.to_owned();
    }
    (1..).map(|n| format!("{kind}-{n}")).find(|k| !all.contains_key(k)).expect("endless")
}
/// Puts one of the mask's settings where KiCad has it in `setup`, or takes it away.
pub(super) fn put_mask(setup: &mut sexpr::Sexpr, key: &str, new: Option<sexpr::Sexpr>) {
    const ORDER: [&str; 6] = ["stackup", "pad_to_mask_clearance", "solder_mask_min_width", "pad_to_paste_clearance", "pad_to_paste_clearance_ratio", "allow_soldermask_bridges_in_footprints"];
    let items = setup.items_mut();
    let was = items.iter().position(|n| n.key() == key);
    match (was, new) {
        (Some(at), Some(new)) => items[at] = new,
        (Some(at), None) => drop(items.remove(at)),
        (None, Some(new)) => {
            let mine = ORDER.iter().position(|o| *o == key).unwrap_or(ORDER.len());
            let at = items.iter().rposition(|n| ORDER[..mine].contains(&n.key())).map_or(1, |i| i + 1);
            items.insert(at, new);
        }
        (None, None) => {}
    }
}
