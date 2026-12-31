//! Board Setup: the stackup in the board, the limits, net classes, sizes and severities in the
//! project, and the custom rules beside them. Nothing is written before Save. Schematic Setup is the same dialog
//! over the project's schematic settings, see `sheets`.
use std::borrow::Cow;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::{Value, json};

use super::sexpr::{self, Sexpr, atom, list, quote};
use line_calc::Wanted;
use crate::engine::{Document, LengthUnit, dimensions, persist, teardrops};

pub(crate) mod defaults;
pub(crate) mod grown;
mod import;
mod line_calc;
mod severities;
pub(crate) mod sheets;
pub(crate) mod offsets;
pub(crate) mod rule_pages;
mod text_box;
mod view;
pub use text_box::{Clip, TextBox};
pub use view::{SetupCallback, render};
use rule_pages::{PAGES, Rules};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Stackup,
    Layers,
    Limits,
    Classes,
    Sizes,
    Stacks,
    Dimensions,
    Teardrops,
    Zones,
    Severity,
    Rules,
    /// What new text and drawings look like.
    Text,
    Format,
    Mask,
    Meanders,
    Profiles,
    Components,
    /// The constraint rules of one of KiCad's pages.
    Rule(usize),
    /// Settings from another board or project.
    Import,
    /// The pages of Schematic Setup.
    SheetFormat,
    Annotation,
    FieldNames,
    BomPresets,
    Compare,
    PinMap,
    Aliases,
    Chains,
}
impl Tab {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stackup => "Physical Stackup",
            Self::Layers => "Layers",
            Self::Limits => "Constraints",
            Self::Classes => "Net Classes",
            Self::Sizes => "Pre-defined Sizes",
            Self::Stacks => "Microvia Stacks",
            Self::Dimensions => "Dimensions",
            Self::Teardrops => "Teardrops",
            Self::Zones => "Zones",
            Self::Severity => "Violation Severity",
            Self::Rules => "Custom Rules",
            Self::Text => "Text & Line Defaults",
            Self::Format => "Formatting",
            Self::Mask => "Solder Mask/Paste",
            Self::Meanders => "Length-tuning Patterns",
            Self::Profiles => "Tuning Profiles",
            Self::Components => "Component Classes",
            Self::Rule(page) => PAGES[page].title,
            Self::Import => "Import Settings",
            Self::SheetFormat => "Formatting",
            Self::Annotation => "Annotation",
            Self::FieldNames => "Field Name Templates",
            Self::BomPresets => "BOM Presets",
            Self::Compare => "Compare Symbol with Library",
            Self::PinMap => "Pin Conflicts Map",
            Self::Aliases => "Bus Alias Definitions",
            Self::Chains => "Net Chains",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Table {
    Layer,
    Board,
    Limit,
    Dimension,
    Class,
    Pattern,
    Track,
    Via,
    Pair,
    /// Presets of microvia stacks.
    Stack,
    Drc,
    Erc,
    /// The layers themselves, with their names.
    Name,
    /// Teardrops of each kind.
    Drop,
    /// Where the pattern of a fill starts on each copper layer.
    Offset,
    TextDefault,
    Format,
    Mask,
    Meander,
    /// What new zones start with.
    Zone,
    Profile,
    /// The layers of a tuning profile.
    Lane(usize),
    /// The delays of single vias of a tuning profile.
    Hop(usize),
    SheetClass,
    /// Which footprints get a component class.
    Assign,
    /// The conditions of one of those.
    When(usize),
    /// The rules on one of the constraint pages, by their place in the file.
    Rule(usize),
    SheetFormat,
    Annotation,
    FieldName,
    BomPreset,
    BomFormat,
    Compare,
    /// What two kinds of pins on one net are.
    PinMap,
    /// How wires of a net class look.
    Wire,
    Alias,
    /// The nets of a bus alias.
    Member(usize),
    Chain,
    ChainClass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Cell(pub Table, pub usize, pub usize);

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Close,
    Save,
    Show(Tab),
    Edit(Cell),
    Add(Table),
    Remove(Table, usize),
    /// Towards the first, which wins.
    Raise(usize),
    Lower(usize),
    /// The rule above or below on its page changes places with this one.
    Shift { page: usize, rule: usize, up: bool },
    /// The row above or below changes places with this one.
    Move(Table, usize, bool),
    /// The same rule once more.
    Copy(usize),
    /// Show what belongs to this row.
    Choose(Table, usize),
    /// Work out a size of a tuning profile's layer from its impedance, and the delay.
    WorkOut { profile: usize, row: usize, wanted: Wanted },
    /// Two more inner layers, or two fewer.
    Copper(bool),
    MakeStackup,
    /// Ask for the board to import from. The window around the dialog does that.
    PickBoard,
    /// What KiCad has in this dialog and this editor elsewhere, by its name in the command palette.
    Elsewhere(&'static str),
    Tick(usize),
    TickAll,
    Import,
    /// Put the caret here; `keep` the other end of the selection.
    Caret { at: usize, keep: bool, word: bool },
    /// Show on the board what a rule is about: this one, or the one the caret is in.
    Matches(Option<usize>),
    /// Look the rules over as DRC reads them.
    CheckRules,
    /// Back from the board to the dialog.
    Return,
    /// The menu of the rules at this place of the window, or none.
    Menu(Option<[f32; 2]>),
    /// A key of the menu, with Ctrl or Cmd.
    Press(&'static str),
    /// Larger letters in the rules, or smaller ones.
    Letters(bool),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// A length above zero.
    Size,
    /// A length that may be zero.
    Length,
    /// A length to either side.
    Shift,
    Count,
    Number,
    /// A number to either side of zero.
    Signed,
    /// A share, stored as a part of one.
    Percent,
    Text,
    /// A click takes the next of these.
    Choice(&'static [&'static str]),
}
use Kind::*;

pub struct Column {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: Kind,
}
const fn col(key: &'static str, label: &'static str, kind: Kind) -> Column {
    Column { key, label, kind }
}
const YES: Kind = Choice(&["no", "yes"]);
const LEVEL: Kind = Choice(&["error", "warning", "ignore"]);

const LAYER: &[Column] = &[
    col("", "Layer", Text),
    col("type", "Type", Choice(&["core", "prepreg"])),
    col("material", "Material", Text),
    col("thickness", "Thickness", Size),
    col("color", "Color", Text),
    col("epsilon_r", "Epsilon r", Number),
    col("loss_tangent", "Loss tan", Number),
];
const NAME: &[Column] = &[
    col("", "Layer", Text),
    col("type", "Type", Choice(&["signal", "power", "mixed", "jumper"])),
    col("name", "Your name for it", Text),
];
const CLASS: &[Column] = &[
    col("name", "Net class", Text),
    col("clearance", "Clearance", Length),
    col("track_width", "Track", Size),
    col("via_diameter", "Via size", Size),
    col("via_drill", "Via hole", Size),
    col("microvia_diameter", "uVia size", Size),
    col("microvia_drill", "uVia hole", Size),
    col("diff_pair_width", "Pair width", Size),
    col("diff_pair_gap", "Pair gap", Size),
    col("tuning_profile", "Profile", Text),
    col("pcb_color", "Color", Text),
];
const DROP: &[Column] = &[
    col("", "For", Text),
    col("length", "Best length", Percent),
    col("longest", "Max. length", Length),
    col("width", "Best width", Percent),
    col("widest", "Max. width", Length),
    col("limit", "Track limit", Percent),
    col("two_tracks", "Two tracks", YES),
    col("prefer_zone", "Prefer zone", YES),
    col("curved", "Curved", YES),
];
const OFFSET: &[Column] = &[col("", "Copper layer", Text), col("x", "Offset X", Shift), col("y", "Offset Y", Shift)];
const PATTERN: &[Column] = &[col("pattern", "Nets named", Text), col("netclass", "Net class", Text)];
const TRACK: &[Column] = &[col("", "Track width", Size)];
const VIA: &[Column] = &[col("diameter", "Via size", Size), col("drill", "Via hole", Size)];
const PAIR: &[Column] = &[col("width", "Width", Size), col("gap", "Gap", Size), col("via_gap", "Via gap", Length)];
const STACK: &[Column] = &[
    col("name", "Name", Text),
    col("start_layer", "From layer", Text),
    col("end_layer", "To layer", Text),
    col("staggered", "Staggered", YES),
    col("pitch", "Distance", Length),
    col("use_netclass", "Class sizes", YES),
    col("via_size", "Via size", Length),
    col("via_drill", "Via hole", Length),
    col("filled", "Filled", YES),
    col("capped", "Capped", YES),
];
/// One row each, under `rules` unless the key starts with a slash.
const DIMENSION: &[Column] = &[
    col("dimension_units", "Units", Choice(&dimensions::UNITS)),
    col("dimensions/units_format", "Show unit", Choice(&dimensions::UNIT_STYLES)),
    col("dimension_precision", "Precision", Choice(&dimensions::PRECISIONS)),
    col("dimensions/suppress_zeroes", "Suppress trailing zeroes", YES),
    col("dimensions/text_position", "Text position", Choice(&dimensions::PLACES)),
    col("dimensions/keep_text_aligned", "Align text with dimension", YES),
    col("dimensions/arrow_length", "Arrow length", Length),
    col("dimensions/extension_offset", "Extension line offset", Length),
];

const LIMIT: &[Column] = &[
    col("min_clearance", "Minimum clearance", Length),
    col("min_track_width", "Minimum track width", Length),
    col("min_connection", "Minimum connection width", Length),
    col("min_via_annular_width", "Minimum annular width", Length),
    col("min_via_diameter", "Minimum via size", Length),
    col("min_hole_clearance", "Copper to hole clearance", Length),
    col("min_copper_edge_clearance", "Copper to edge clearance", Length),
    col("min_groove_width", "Minimum groove width", Length),
    col("min_through_hole_diameter", "Minimum through hole", Length),
    col("min_hole_to_hole", "Hole to hole clearance", Length),
    col("min_microvia_diameter", "Minimum uVia size", Length),
    col("min_microvia_drill", "Minimum uVia hole", Length),
    col("min_silk_clearance", "Silkscreen clearance", Length),
    col("min_text_height", "Minimum text height", Length),
    col("min_silk_line_width", "Minimum silkscreen line width", Length),
    col("solder_mask_to_copper_clearance", "Solder mask to copper clearance", Length),
    col("min_resolved_spokes", "Minimum thermal relief spokes", Count),
    col("max_error", "Arcs drawn as segments: largest error", Size),
    col("/zones_allow_external_fillets", "Zone fillets may go outside the outline", YES),
    col("use_height_for_length_calcs", "Count the stackup height in track lengths", YES),
];
/// One row each, in the board's stackup.
const BOARD: &[Column] = &[
    col("copper_finish", "Copper finish", Text),
    col("dielectric_constraints", "Impedance controlled", YES),
    col("edge_connector", "Edge connector", Choice(&["no", "yes", "bevelled"])),
    col("edge_plating", "Plated board edge", YES),
];

/// What KiCad takes for a length among the limits, in mm.
fn range_of(limit: &str) -> [f64; 2] {
    match limit {
        "min_connection" | "min_hole_clearance" | "min_text_height" => [0., 100.],
        "min_microvia_diameter" | "min_microvia_drill" | "min_hole_to_hole" => [0., 10.],
        "min_silk_clearance" => [-10., 100.],
        "min_copper_edge_clearance" => [-0.01, 25.],
        "max_error" => [0.001, 0.1],
        _ => [0., 25.],
    }
}
/// Names that KiCad 10.99 changed with version 4 of these settings: the new one, and the old.
const RENAMED: [(&str, &str); 2] = [("min_silk_line_width", "min_text_thickness"), ("line_width", "text_thickness")];

impl Table {
    /// Each row holds these; for `is_list` tables each row is one of them.
    pub fn columns(self) -> &'static [Column] {
        match self {
            Self::Layer => LAYER,
            Self::Board => BOARD,
            Self::Dimension => DIMENSION,
            Self::Limit => LIMIT,
            Self::Class => CLASS,
            Self::Pattern => PATTERN,
            Self::Track => TRACK,
            Self::Via => VIA,
            Self::Pair => PAIR,
            Self::Stack => STACK,
            Self::Name => NAME,
            Self::Drop => DROP,
            Self::Offset => OFFSET,
            Self::Drc | Self::Erc => &[],
            Self::TextDefault => defaults::TEXTS,
            Self::Format => defaults::FORMAT,
            Self::Mask => defaults::MASK,
            Self::Meander => defaults::MEANDER,
            Self::Zone => defaults::ZONE,
            Self::Profile => defaults::PROFILE,
            Self::Lane(_) => defaults::LANE,
            Self::Hop(_) => defaults::HOP,
            Self::SheetClass => defaults::SHEET_CLASS,
            Self::Assign => defaults::ASSIGN,
            Self::When(_) => defaults::WHEN,
            Self::Rule(page) => defaults::rule_columns(page),
            Self::SheetFormat => sheets::FORMATTING,
            Self::Annotation => sheets::ANNOTATION,
            Self::FieldName => sheets::FIELD_NAME,
            Self::BomPreset | Self::BomFormat => sheets::PRESET,
            Self::Compare => sheets::COMPARE,
            Self::PinMap => sheets::PINS,
            Self::Wire => sheets::WIRE,
            Self::Alias => sheets::ALIAS,
            Self::Member(_) => sheets::MEMBER,
            Self::Chain => sheets::CHAIN,
            Self::ChainClass => sheets::CHAIN_CLASS,
        }
    }
    pub fn is_list(self) -> bool {
        matches!(self, Self::Board | Self::Limit | Self::Dimension | Self::Format | Self::Mask | Self::Zone | Self::SheetClass | Self::SheetFormat | Self::Annotation | Self::Compare)
    }
    fn path(self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            Self::Lane(p) => return format!("{}/{p}/layer_entries", defaults::PROFILES).into(),
            Self::Hop(p) => return format!("{}/{p}/via_overrides", defaults::PROFILES).into(),
            Self::Profile => defaults::PROFILES,
            Self::Assign => defaults::ASSIGNMENTS,
            Self::Class | Self::Wire => "/net_settings/classes",
            Self::FieldName => sheets::FIELD_NAMES,
            Self::BomPreset => "/schematic/bom_presets",
            Self::BomFormat => "/schematic/bom_fmt_presets",
            Self::Pattern => "/net_settings/netclass_patterns",
            Self::Track => "/board/design_settings/track_widths",
            Self::Via => "/board/design_settings/via_dimensions",
            Self::Pair => "/board/design_settings/diff_pair_dimensions",
            Self::Stack => super::via_stacks::PRESETS,
            Self::Drc => "/board/design_settings/rule_severities",
            Self::Erc => "/erc/rule_severities",
            Self::Dimension => "/board/design_settings/defaults",
            Self::Limit => "/board/design_settings/rules",
            _ => "",
        })
    }
    /// Whether its cells are single values of the project, each with a default of its own.
    fn has_defaults(self) -> bool {
        use Table::*;
        matches!(self, TextDefault | Format | Mask | Meander | Zone | Profile | Lane(_) | Hop(_) | SheetClass | Assign | When(_) | SheetFormat | Annotation | FieldName | BomPreset | BomFormat | Compare | Wire)
    }
    /// The first entry of the size lists stands for "from the net class" and is not shown.
    fn skip(self) -> usize {
        matches!(self, Self::Track | Self::Via | Self::Pair) as usize
    }
}
fn kind_of(cell: Cell) -> Kind {
    match cell.0 {
        t @ (Table::Drc | Table::Erc) if severities::is_pins(t, cell.1) => Choice(&["error", "ignore"]),
        Table::Drc | Table::Erc => LEVEL,
        t if t.is_list() => t.columns()[cell.1].kind,
        t => t.columns()[cell.2].kind,
    }
}

/// A file as it was read, to notice when someone else wrote it since.
#[derive(Debug, Default)]
struct Source {
    path: PathBuf,
    read: Option<Vec<u8>>,
}
impl Source {
    fn open(path: PathBuf) -> Result<Self, String> {
        let read = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("{}: {e}", name(&path))),
        };
        Ok(Self { path, read })
    }
    /// What a JSON file has, comments or not. An empty one when there is no file.
    fn json(&self) -> Result<Value, String> {
        self.read.as_ref().map_or(Ok(json!({})), |b| crate::engine::jsonc::parse(b).map_err(|e| format!("{}: {e}", name(&self.path))))
    }
    fn moved(&self) -> Result<bool, String> {
        Ok(Self::open(self.path.clone())?.read != self.read)
    }
    fn unmoved(&self) -> Result<(), String> {
        if !self.moved()? {
            return Ok(());
        }
        Err(format!("{} was changed by another program. Close this and open it again", name(&self.path)))
    }
    fn write(&mut self, text: String) -> Result<(), String> {
        persist(&self.path, text.as_bytes()).map_err(|e| format!("{}: {e}", name(&self.path)))?;
        self.read = Some(text.into_bytes());
        Ok(())
    }
}
fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

#[derive(Default)]
pub struct BoardSetup {
    pub is_open: bool,
    pub tab: Tab,
    /// What lengths are shown in, and what a bare figure is read in.
    pub unit: LengthUnit,
    pub field: Option<(Cell, TextBox)>,
    pub rules: TextBox,
    pub error: Option<String>,
    /// Closing was asked for with changes not saved.
    pub leaving: bool,
    project: Value,
    project_was: Value,
    project_file: Source,
    rules_was: String,
    rules_file: Source,
    /// That of the board's file.
    version: Option<i64>,
    /// `general`, `layers` and `setup`.
    board: Vec<Sexpr>,
    board_was: Vec<Sexpr>,
    /// The rules, read from the text they were last asked for.
    read: RefCell<Rc<Rules>>,
    /// The tuning profile, component class, bus alias and net chain whose rows are shown.
    pub chosen: [usize; 4],
    /// The board to import settings from, and which.
    pub import_from: Option<PathBuf>,
    pub ticks: [bool; import::PARTS.len()],
    /// What was just done, to be told.
    pub said: Option<String>,
    /// The checks with a severity, by name.
    checks: [Vec<String>; 2],
    /// In Schematic Setup, what there is besides the project.
    sheets: Option<sheets::Sheets>,
    sight: view::Sight,
    /// The dialog is out of the way, so that the board can be seen.
    pub aside: bool,
    menu: Option<[f32; 2]>,
    /// The size of the letters in the rules, over the usual one.
    larger: f32,
}

const SECTIONS: [&str; 3] = ["general", "layers", "setup"];

impl BoardSetup {
    pub fn open(doc: &Document, unit: LengthUnit) -> Result<Self, String> {
        let project_file = Source::open(doc.path().with_extension("kicad_pro"))?;
        let project = project_file.json()?;
        let rules_file = Source::open(doc.path().with_extension("kicad_dru"))?;
        let rules = match &rules_file.read {
            Some(bytes) => String::from_utf8(bytes.clone()).map_err(|_| format!("{} is not UTF-8 text", name(&rules_file.path)))?,
            None => String::new(),
        };
        let board = SECTIONS.iter().map(|s| doc.section(s)).collect::<Result<Vec<_>, _>>()?;
        let mut setup = Self {
            is_open: true,
            unit,
            project_was: project.clone(),
            project,
            project_file,
            rules: TextBox::lines(rules.clone()),
            rules_was: rules,
            rules_file,
            version: version_of(doc.path()),
            board_was: board.clone(),
            board,
            ..Self::default()
        };
        setup.name_checks();
        Ok(setup)
    }
    fn rule_list(&self) -> Rc<Rules> {
        let mut read = self.read.borrow_mut();
        if !read.is_of(&self.rules.text) || !read.readable {
            *read = Rc::new(Rules::read(&self.rules.text));
        }
        read.clone()
    }
    /// The rows of a table as they are shown. A rule goes by its place in the file.
    pub fn row_ids(&self, table: Table) -> Vec<usize> {
        match table {
            Table::Class | Table::Wire => self.class_rows(),
            Table::Rule(page) => self.rule_list().on(page),
            _ => (0..self.rows(table)).collect(),
        }
    }

    pub fn changed(&self) -> bool {
        self.project != self.project_was || self.rules.text != self.rules_was || self.board != self.board_was || self.changes_sheet()
    }

    /// Whether KiCad still renames settings when it reads them. It does not when there is no version.
    fn before_version_4(&self) -> bool {
        self.project.pointer("/board/design_settings/meta/version").and_then(Value::as_i64).is_some_and(|v| (0..4).contains(&v))
    }
    /// The name a setting has in this file. In an older one it is the old name, unless the new one
    /// is there too, which wins.
    fn stored<'a>(&self, parent: &str, key: &'a str) -> &'a str {
        let there = |k: &str| self.project.pointer(parent).is_some_and(|p| p.get(k).is_some());
        RENAMED.iter().find(|r| r.0 == key && self.before_version_4() && !there(key)).map_or(key, |r| r.1)
    }

    // ---- tables

    fn entries(&self, table: Table) -> &[Value] {
        self.project.pointer(&table.path()).and_then(Value::as_array).map_or(&[], Vec::as_slice)
    }
    /// The value at `path`, made with the objects around it when it is missing.
    fn place(&mut self, path: &str, empty: Value) -> &mut Value {
        let mut at = &mut self.project;
        let mut keys = path.split('/').skip(1).peekable();
        while let Some(key) = keys.next() {
            if !at.is_object() {
                *at = json!({});
            }
            let blank = if keys.peek().is_none() { empty.clone() } else { json!({}) };
            let key = key.replace("~1", "/").replace("~0", "~");
            at = at.as_object_mut().expect("just made").entry(key).or_insert(blank);
        }
        if std::mem::discriminant(&*at) != std::mem::discriminant(&empty) {
            *at = empty;
        }
        at
    }
    fn entries_mut(&mut self, table: Table) -> &mut Vec<Value> {
        let path = table.path();
        // The way there may lead through another list.
        if self.project.pointer(&path).is_some_and(Value::is_array) {
            return self.project.pointer_mut(&path).and_then(Value::as_array_mut).expect("just seen");
        }
        self.place(&path, json!([])).as_array_mut().expect("asked for a list")
    }
    pub fn rows(&self, table: Table) -> usize {
        match table {
            Table::Layer => self.parts().len(),
            Table::Board => if self.has_stackup() { BOARD.len() } else { 0 },
            Table::Name => self.part("layers").items().len() - 1,
            Table::Limit => LIMIT.len(),
            Table::Drop => teardrops::TARGETS.len(),
            Table::Offset => self.copper().len(),
            Table::Dimension => DIMENSION.len(),
            Table::Drc => self.checks[0].len(),
            Table::Erc => self.checks[1].len(),
            Table::TextDefault => 6,
            Table::Meander => 3,
            t if t.is_of_sheets() => self.sheet_rows(t),
            t if t.is_list() => t.columns().len(),
            Table::When(a) => self.conditions(a).count(),
            Table::Rule(page) => self.rule_list().on(page).len(),
            t => self.entries(t).len().saturating_sub(t.skip()),
        }
    }
    pub fn check_name(&self, table: Table, row: usize) -> &str {
        &self.checks[(table == Table::Erc) as usize][row]
    }
    fn limit_path(&self, key: &str) -> String {
        match key.strip_prefix('/') {
            Some(key) => format!("/board/design_settings/{key}"),
            None => format!("{}/{}", Table::Limit.path(), self.stored(&Table::Limit.path(), key)),
        }
    }
    fn json_at(&self, Cell(table, row, column): Cell) -> Option<&Value> {
        match table {
            Table::Layer | Table::Board | Table::Name | Table::Drop | Table::Offset => None,
            Table::Limit => self.project.pointer(&self.limit_path(LIMIT[row].key)),
            Table::Drc => self.project.pointer(&table.path())?.get(self.stored(&table.path(), self.check_name(table, row))),
            Table::Erc => self.project.pointer(&table.path())?.get(self.check_name(table, row)),
            Table::Track => self.entries(table).get(row + 1),
            t => self.entries(t).get(row + t.skip())?.get(t.columns()[column].key),
        }
    }
    /// The stored figure or word: lengths in mm. `None` when the file says nothing.
    fn raw(&self, cell: Cell) -> Option<String> {
        if cell.0 == Table::Dimension {
            let defaults = self.project.pointer(&cell.0.path()).unwrap_or(&Value::Null);
            let style = dimensions::Style::read(defaults);
            let flag = |b| if b { "yes" } else { "no" };
            return Some(match DIMENSION[cell.1].key {
                "dimension_units" => dimensions::UNITS[style.units as usize].into(),
                "dimensions/units_format" => dimensions::UNIT_STYLES[style.unit_style as usize].into(),
                "dimension_precision" => dimensions::PRECISIONS[style.precision as usize].into(),
                "dimensions/suppress_zeroes" => flag(style.short).into(),
                "dimensions/text_position" => dimensions::PLACES[style.place as usize].into(),
                "dimensions/keep_text_aligned" => flag(style.turns).into(),
                "dimensions/arrow_length" => plain(style.arrow),
                "dimensions/extension_offset" => plain(style.gap),
                _ => return None,
            });
        }
        if let Table::Drop = cell.0 {
            if cell.2 > 0 && !self.open_to(cell) {
                return None;
            }
            let style = teardrops::Style::of_project(&self.project, cell.1);
            let flag = |on| if on { "yes" } else { "no" }.to_owned();
            let share = |v: f64| plain((v * 1e8).round() / 1e6);
            return Some(match DROP[cell.2].key {
                "length" => share(style.length),
                "longest" => plain(style.longest),
                "width" => share(style.width),
                "widest" => plain(style.widest),
                "limit" => share(style.limit),
                "two_tracks" => flag(style.two_tracks),
                "prefer_zone" => flag(style.prefer_zone),
                "curved" => flag(style.curved),
                _ => teardrops::TARGETS[cell.1].1.into(),
            });
        }
        if let Table::Offset = cell.0 {
            let layer = self.copper().get(cell.1)?.clone();
            let by = self.part("setup").get("zone_defaults").and_then(|d| offsets::of(d, &layer));
            return Some(if cell.2 == 0 { layer } else { by.and_then(|xy| xy.num(cell.2 - 1)).map_or("0".into(), plain) });
        }
        if let Table::Name = cell.0 {
            // `(0 "F.Cu" signal "Top")`
            return self.part("layers").items().get(cell.1 + 1)?.items().get(cell.2 + 1).map(Sexpr::text);
        }
        if let Table::Layer | Table::Board = cell.0 {
            return self.layer_value(cell);
        }
        if let Table::Rule(page) = cell.0 {
            return self.rule_list().get(cell.1, rule_pages::heads(page)[cell.2].what);
        }
        if cell.0.is_of_sheets() {
            return self.sheet_raw(cell);
        }
        if cell.0.has_defaults() {
            return self.default_raw(cell);
        }
        match self.json_at(cell)? {
            // KiCad's word for no color at all.
            Value::String(s) if cell.0 == Table::Class && s.starts_with("rgba(") && s.ends_with(", 0.000)") => None,
            Value::String(s) if cell.0 == Table::Class && cell.2 == 9 && s.is_empty() => None,
            Value::String(s) => Some(s.clone()),
            Value::Bool(b) => Some(if *b { "yes" } else { "no" }.into()),
            v => v.as_f64().map(plain),
        }
    }
    /// What the cell shows.
    pub fn text(&self, cell: Cell) -> String {
        if let Cell(table @ (Table::Drc | Table::Erc), row, _) = cell {
            return self.severity_of(table, row);
        }
        let raw = self.raw(cell).unwrap_or_default();
        match (kind_of(cell), raw.parse::<f64>()) {
            (Size | Length | Shift, Ok(v)) if self.unit != LengthUnit::Mm => self.figure_of(v),
            _ => raw,
        }
    }
    /// A length in the unit in use, with enough places to read back as the same nanometre.
    fn figure_of(&self, mm: f64) -> String {
        match self.unit {
            LengthUnit::Mm => plain(mm),
            LengthUnit::Mil => trim(format!("{:.5}", mm / 0.0254)),
            LengthUnit::In => trim(format!("{:.8}", mm / 25.4)),
        }
    }
    fn unit_name(&self) -> &'static str {
        match self.unit {
            LengthUnit::Mm => "mm",
            LengthUnit::Mil => "mil",
            LengthUnit::In => "in",
        }
    }
    /// Whether there is anything to edit here.
    pub fn open_to(&self, cell: Cell) -> bool {
        if let Some(open) = self.default_open(cell).or_else(|| self.sheet_open(cell)) {
            return open;
        }
        match cell {
            // KiCad finds the default class by its name.
            Cell(Table::Class, row, 0) => !self.is_default(row),
            Cell(Table::Layer, ..) => self.layer_has(cell),
            Cell(Table::Offset, _, 0) => false,
            // A track's have no zone to prefer, and a fillet has one stem.
            Cell(Table::Drop, row, column) => !matches!((row, DROP[column].key), (_, "") | (teardrops::TRACK.., "prefer_zone") | (teardrops::JUNCTION, "two_tracks")),
            Cell(Table::Name, row, column) => column == 2 || column == 1 && self.text(Cell(Table::Name, row, 0)).ends_with(".Cu"),
            _ => true,
        }
    }
    pub fn is_default(&self, row: usize) -> bool {
        self.raw(Cell(Table::Class, row, 0)).as_deref() == Some("Default")
    }
    /// What an empty cell of a class falls back to.
    pub fn inherited(&self, cell: Cell) -> Option<String> {
        let row = (0..self.rows(Table::Class)).find(|r| self.is_default(*r))?;
        (matches!(cell.0, Table::Class | Table::Wire) && cell.2 > 0 && cell.1 != row).then(|| self.text(Cell(cell.0, row, cell.2)))
    }

    fn set(&mut self, cell: Cell, typed: &str) -> Result<(), String> {
        // A space before or after the list of pages is part of it.
        let spaced = matches!(cell, Cell(Table::SheetFormat, row, _) if sheets::FORMATTING[row].kind == Text);
        let typed = if spaced { typed } else { typed.trim() };
        if typed == self.text(cell) {
            return Ok(());
        }
        let Cell(table, row, column) = cell;
        let optional = table == Table::Class && column > 0 && !self.is_default(row)
            || matches!(cell, Cell(Table::Layer, _, 2 | 4) | Cell(Table::Name, _, 2) | Cell(Table::Board, 0, _));
        if let Table::Rule(page) = table {
            return self.set_rule(rule_pages::heads(page)[column].what, row, typed);
        }
        if typed.is_empty() && self.may_be_empty(cell) {
            return match table {
                Table::Class => self.set_class_word(row, column, ""),
                t if t.is_of_sheets() => self.set_in_sheets(cell, ""),
                _ => self.set_default(cell, ""),
            };
        }
        let value = match (typed, kind_of(cell)) {
            ("", _) if optional => None,
            ("", _) => return Err("A value is needed here".into()),
            (_, Text | Choice(_)) => Some(typed.to_owned()),
            (_, kind @ (Size | Length)) if table == Table::Limit => {
                let [least, most] = range_of(LIMIT[row].key);
                let v = (self.figure(typed, kind)? * 1e6).round() / 1e6;
                if !(least..=most).contains(&v) {
                    let shown = |v: f64| format!("{} {}", self.figure_of(v), self.unit_name());
                    return Err(format!("This is from {} to {}", shown(least), shown(most)));
                }
                Some(plain(v))
            }
            (_, kind) => Some(plain(self.number(typed, kind)?)),
        };
        if table.is_of_sheets() {
            return self.set_in_sheets(cell, &value.unwrap_or_default());
        }
        if table == Table::Wire && column == 0 {
            return self.rename(row, typed);
        }
        if table.has_defaults() {
            return self.set_default(cell, &value.unwrap_or_default());
        }
        if table == Table::Name {
            return self.name_layer(row, column, value);
        }
        if table == Table::Offset {
            return self.set_offset(row, column - 1, value.and_then(|v| v.parse().ok()).unwrap_or(0.));
        }
        if table == Table::Drop {
            return self.set_teardrop(row, DROP[column].key, &value.unwrap_or_default());
        }
        if matches!(table, Table::Layer | Table::Board) {
            return self.set_layer_value(cell, value);
        }
        match (table, column) {
            (Table::Class, 0) => return self.rename(row, typed),
            (Table::Class, 9 | 10) => return self.set_class_word(row, column, typed),
            (Table::Pattern, 1) => {
                let class = self.class_named(typed)?;
                self.entries_mut(table)[row]["netclass"] = json!(class);
                return Ok(());
            }
            _ => {}
        }
        if table == Table::Dimension {
            let field = &DIMENSION[row];
            let new = match field.kind {
                Choice(&["no", "yes"]) => json!(typed == "yes"),
                Choice(labels) => json!(labels.iter().position(|&s| s == typed).ok_or("Unknown setting")?),
                // KiCad stores these two lengths in integer nanometres.
                Length => json!((self.number(typed, Length)? * 1e6).round() as i64),
                _ => return Err("Unknown dimension setting".into()),
            };
            let slot = self.place(&format!("{}/{}", table.path(), field.key), new.clone());
            *slot = new;
            return Ok(());
        }
        let value = if table == Table::Stack { Some(self.stack_value(row, STACK[column].key, value.unwrap_or_default())?) } else { value };
        let new = value.map(|v| match kind_of(cell) {
            Choice(&["no", "yes"]) => json!(v == "yes"),
            Choice(_) | Text => json!(v),
            Count => json!(v.parse::<u32>().unwrap_or(0)),
            _ => json!(v.parse::<f64>().unwrap_or(0.)),
        });
        match (table, new) {
            (Table::Limit, Some(new)) => {
                let place = self.place(&self.limit_path(LIMIT[row].key), new.clone());
                *place = new;
            }
            (Table::Drc | Table::Erc, Some(new)) => {
                let name = self.check_name(table, row);
                let name = if table == Table::Drc { self.stored(&table.path(), name) } else { name }.to_owned();
                self.place(&table.path(), json!({}))[name] = new;
            }
            (Table::Track, Some(new)) => self.entries_mut(table)[row + 1] = new,
            (t, new) => {
                let entry = &mut self.entries_mut(t)[row + t.skip()];
                let key = t.columns()[column].key;
                match new {
                    Some(new) => entry[key] = new,
                    // Without the key KiCad takes the default class's value.
                    None => drop(entry.as_object_mut().and_then(|e| e.shift_remove(key))),
                }
            }
        }
        Ok(())
    }
    /// The tuning profile of a class, or its color on the board. None is an empty word, as KiCad writes it.
    fn set_class_word(&mut self, row: usize, column: usize, typed: &str) -> Result<(), String> {
        let (key, new) = match (column, typed) {
            (9, _) => ("tuning_profile", self.profile_named(typed)?),
            (_, "") => ("pcb_color", "rgba(0, 0, 0, 0.000)".to_owned()),
            _ => ("pcb_color", color_word(typed).ok_or_else(|| format!("\"{typed}\" is not a color. Write it as #FF8000 or rgb(255, 128, 0)"))?),
        };
        self.entries_mut(Table::Class)[row][key] = json!(new);
        Ok(())
    }
    /// A preset of microvia stacks has a name of its own and joins two copper layers.
    fn stack_value(&self, row: usize, key: &str, value: String) -> Result<String, String> {
        let of = |r: usize, k: &str| self.entries(Table::Stack).get(r).and_then(|e| e[k].as_str()).unwrap_or_default().to_owned();
        match key {
            "name" if (0..self.rows(Table::Stack)).any(|r| r != row && of(r, "name").to_lowercase() == value.to_lowercase()) => Err(format!("There already is a stack \"{value}\"")),
            "start_layer" | "end_layer" => {
                let layer = self.copper_names().into_iter().find(|l| l.eq_ignore_ascii_case(&value)).ok_or_else(|| format!("{value} is not a copper layer of this board"))?;
                let other = of(row, if key == "start_layer" { "end_layer" } else { "start_layer" });
                if layer == other { Err("A stack joins two different layers".into()) } else { Ok(layer) }
            }
            "pitch" if value.parse::<f64>().is_ok_and(|v| v > super::via_stacks::FARTHEST) => Err(format!(
                "This is up to {} {}",
                self.figure_of(super::via_stacks::FARTHEST),
                self.unit_name()
            )),
            _ => Ok(value),
        }
    }
    fn copper_names(&self) -> Vec<String> {
        self.part("layers").items()[1..].iter().map(|l| l.arg(0)).filter(|l| l.ends_with(".Cu")).collect()
    }
    fn set_teardrop(&mut self, target: usize, key: &str, value: &str) -> Result<(), String> {
        let mut style = teardrops::Style::of_project(&self.project, target);
        let figure = value.parse::<f64>().unwrap_or(0.);
        // KiCad's own limits for these fields.
        let share = |least: f64, most: f64| {
            if (least..=most).contains(&figure) { Ok((figure * 1e6).round() / 1e8) } else { Err(format!("This is from {least} to {most} %")) }
        };
        let junction = target == teardrops::JUNCTION;
        match key {
            "length" => style.length = if junction { share(10., 500.) } else { share(20., 100.) }?,
            "longest" => style.longest = figure,
            "width" => style.width = if junction { share(100., 1000.) } else { share(60., 100.) }?,
            "widest" => style.widest = figure,
            "limit" => style.limit = if junction { share(10., 200.) } else { share(0., 100.) }?,
            "two_tracks" => style.two_tracks = value == "yes",
            "prefer_zone" => style.prefer_zone = value == "yes",
            "curved" => style.curved = value == "yes",
            _ => return Err("This cannot be changed".into()),
        }
        style.put_in_project(&mut self.project, target);
        Ok(())
    }
    fn set_offset(&mut self, row: usize, axis: usize, v: f64) -> Result<(), String> {
        if self.version.is_some_and(|v| v < offsets::SINCE) {
            return Err(offsets::OLDER.into());
        }
        let layer = self.copper()[row].clone();
        let setup = self.part_mut("setup");
        let mut all = setup.get("zone_defaults").cloned().unwrap_or_else(|| list("zone_defaults", []));
        let mut by = [0, 1].map(|i| offsets::of(&all, &layer).and_then(|xy| xy.num(i)).unwrap_or(0.));
        by[axis] = v;
        offsets::set(&mut all, &layer, (by != [0.; 2]).then_some(by), <[Sexpr]>::len);
        put_defaults(setup, all);
        Ok(())
    }
    /// In mm for lengths. A unit or expression may be written behind the figure.
    fn number(&self, typed: &str, kind: Kind) -> Result<f64, String> {
        let length = matches!(kind, Size | Length | Shift);
        let v = self.figure(typed, kind)?;
        let rounded = if length { (v * 1e6).round() / 1e6 } else { v };
        match kind {
            Shift if rounded.abs() > 1000. => Err("That is more than a metre".into()),
            _ if rounded < 0. && !matches!(kind, Shift | Signed) => Err("This cannot be below zero".into()),
            Size if rounded < 1e-6 => Err("This must be above zero".into()),
            _ if length && rounded > 1000. => Err("That is more than a metre".into()),
            Count if v.fract() != 0. || v > 1000. => Err("This is a whole number".into()),
            _ => Ok(if length { rounded } else { (v * 1e6).round() / 1e6 }),
        }
    }
    fn figure(&self, typed: &str, kind: Kind) -> Result<f64, String> {
        if matches!(kind, Size | Length | Shift) {
            return crate::engine::length_in(typed, self.unit);
        }
        let lower = typed.to_lowercase();
        let figure = if matches!(kind, Percent | Signed) {
            lower.trim_end_matches('%').trim_end()
        } else {
            lower.as_str()
        };
        // A decimal comma.
        let figure = if figure.contains('.') { figure.to_owned() } else { figure.replace(',', ".") };
        let v = figure.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("\"{typed}\" is not a number"))?;
        Ok(v)
    }

    fn class_name(&self, row: usize) -> String {
        self.raw(Cell(Table::Class, row, 0)).unwrap_or_default()
    }
    /// The class meant by its name, or by the beginning of it.
    fn class_named(&self, typed: &str) -> Result<String, String> {
        let names: Vec<String> = (0..self.rows(Table::Class)).map(|r| self.class_name(r)).collect();
        let begins = |n: &&String| n.to_lowercase().starts_with(&typed.to_lowercase());
        if let Some(n) = names.iter().find(|n| *n == typed) {
            return Ok(n.clone());
        }
        let found: Vec<_> = names.iter().filter(begins).collect();
        match found[..] {
            [one] => Ok(one.clone()),
            [] => Err(format!("There is no net class \"{typed}\"")),
            _ => Err(format!("Several net classes begin with \"{typed}\"")),
        }
    }
    fn rename(&mut self, row: usize, new: &str) -> Result<(), String> {
        if (0..self.rows(Table::Class)).any(|r| r != row && self.class_name(r) == new) {
            return Err(format!("There already is a net class \"{new}\""));
        }
        let old = self.class_name(row);
        self.entries_mut(Table::Class)[row]["name"] = json!(new);
        self.reassign(&old, Some(new));
        Ok(())
    }
    /// Nets of one class go to another, or lose it.
    fn reassign(&mut self, old: &str, new: Option<&str>) {
        if !self.entries(Table::Pattern).is_empty() {
            self.entries_mut(Table::Pattern).retain_mut(|p| {
                let its = p["netclass"] == old;
                if let (true, Some(new)) = (its, new) {
                    p["netclass"] = json!(new);
                }
                !its || new.is_some()
            });
        }
        let Some(nets) = self.project.pointer_mut("/net_settings/netclass_assignments").and_then(Value::as_object_mut) else { return };
        nets.retain(|_, classes| {
            match (classes, new) {
                (Value::String(c), Some(new)) if c == old => *c = new.into(),
                (Value::String(c), None) => return c != old,
                (Value::Array(all), Some(new)) => all.iter_mut().filter(|c| **c == old).for_each(|c| *c = json!(new)),
                (Value::Array(all), None) => {
                    all.retain(|c| *c != old);
                    return !all.is_empty();
                }
                _ => {}
            }
            true
        });
    }

    fn add(&mut self, table: Table) -> Result<(), String> {
        if let Table::Rule(page) = table {
            let rules = self.rule_list();
            if !rules.readable {
                return Err("The custom rules have a fault. Correct it under Custom Rules first".into());
            }
            self.splice(Some(rules.add(page)));
            return Ok(());
        }
        if table.is_of_sheets() {
            return self.add_in_sheets(table);
        }
        if table == Table::Wire {
            self.add(Table::Class)?;
            self.begin(Cell(table, self.rows(table) - 1, 0));
            return Ok(());
        }
        let row = self.rows(table);
        let new = match table {
            Table::FieldName => {
                let taken = |n: &String| self.entries(table).iter().any(|e| e["name"] == n.as_str());
                let name = (1..).map(|n| if n == 1 { "Untitled Field".into() } else { format!("Untitled Field {n}") }).find(|n| !taken(n)).expect("endless");
                json!({ "name": name, "url": false, "visible": false })
            }
            Table::Class => {
                let name = (1..).map(|n| if n == 1 { "New class".into() } else { format!("New class {n}") });
                let name = name.into_iter().find(|n: &String| (0..row).all(|r| self.class_name(r) != *n)).expect("endless");
                let clear = "rgba(0, 0, 0, 0.000)";
                json!({ "name": name, "pcb_color": clear, "priority": 0, "schematic_color": clear, "tuning_profile": "" })
            }
            Table::Pattern => json!({ "netclass": "Default", "pattern": "" }),
            Table::Track => json!(0.2),
            Table::Via => json!({ "diameter": 0.6, "drill": 0.3 }),
            Table::Stack => {
                let taken = |n: &String| self.entries(table).iter().any(|e| e["name"].as_str().is_some_and(|k| k.eq_ignore_ascii_case(n)));
                let name = (1..).map(|n| format!("Stack {n}")).find(|n| !taken(n)).expect("endless");
                json!({ "capped": false, "end_layer": if self.copper_names().iter().any(|l| l == "In1.Cu") { "In1.Cu" } else { "B.Cu" }, "filled": true, "name": name, "pitch": 0.0, "staggered": false, "start_layer": "F.Cu", "use_netclass": false, "via_drill": 0.1, "via_size": 0.3 })
            }
            Table::Pair => json!({ "gap": 0.2, "via_gap": 0.25, "width": 0.2 }),
            Table::Profile => self.new_profile(),
            Table::Lane(profile) => self.new_lane(profile)?,
            Table::Hop(_) => self.new_hop(),
            Table::Assign => json!({ "component_class": "", "conditions": {}, "conditions_operator": "ALL" }),
            Table::When(a) => return self.add_condition(a),
            _ => return Ok(()),
        };
        let all = self.entries_mut(table);
        if table.skip() == 1 && all.is_empty() {
            all.push(match table {
                Table::Track => json!(0.0),
                Table::Via => json!({ "diameter": 0.0, "drill": 0.0 }),
                _ => json!({ "gap": 0.0, "via_gap": 0.0, "width": 0.0 }),
            });
        }
        all.push(new);
        if table == Table::Class {
            self.number_classes();
        }
        match table {
            Table::Profile => self.chosen[0] = row,
            Table::Assign => self.chosen[1] = row,
            _ => {}
        }
        self.begin(Cell(table, row, 0));
        Ok(())
    }
    fn remove(&mut self, table: Table, row: usize) -> Result<(), String> {
        match table {
            Table::Rule(_) => {
                let gone = self.rule_list().remove(row);
                self.splice(Some(gone));
                return Ok(());
            }
            Table::When(a) => return self.remove_condition(a, row),
            Table::Profile => {
                let name = self.raw(Cell(table, row, 0)).unwrap_or_default();
                self.follow_profile(&name, "");
            }
            _ => {}
        }
        for (n, of) in [Table::Profile, Table::Assign, Table::Alias, Table::Chain].into_iter().enumerate() {
            if table == of && self.chosen[n] > 0 && self.chosen[n] >= row {
                self.chosen[n] -= 1;
            }
        }
        if table.is_of_sheets() {
            return self.remove_in_sheets(table, row);
        }
        if table == Table::Wire {
            return self.remove(Table::Class, row);
        }
        if table == Table::Class {
            if self.is_default(row) {
                return Ok(());
            }
            let name = self.class_name(row);
            self.reassign(&name, None);
        }
        self.entries_mut(table).remove(row + table.skip());
        if table == Table::Class {
            self.number_classes();
        }
        Ok(())
    }
    /// The classes besides the default one, the winning one first.
    pub fn class_order(&self) -> Vec<usize> {
        // Equal ones by name, as in KiCad.
        let priority = |r: &usize| (self.entries(Table::Class)[*r]["priority"].as_i64().unwrap_or(0), self.class_name(*r));
        let mut rows: Vec<usize> = (0..self.rows(Table::Class)).filter(|r| !self.is_default(*r)).collect();
        rows.sort_by_cached_key(priority);
        rows
    }
    fn number_classes(&mut self) {
        let order = self.class_order();
        for (n, row) in order.into_iter().enumerate() {
            self.entries_mut(Table::Class)[row]["priority"] = json!(n);
        }
    }
    fn shift(&mut self, row: usize, up: bool) {
        self.number_classes();
        let order = self.class_order();
        let Some(at) = order.iter().position(|r| *r == row) else { return };
        let to = if up { at.checked_sub(1) } else { Some(at + 1) };
        if let Some(other) = to.and_then(|to| order.get(to)) {
            let all = self.entries_mut(Table::Class);
            let (a, b) = (all[row]["priority"].clone(), all[*other]["priority"].clone());
            (all[row]["priority"], all[*other]["priority"]) = (b, a);
        }
    }

    // ---- the board

    fn part(&self, name: &str) -> &Sexpr {
        &self.board[SECTIONS.iter().position(|s| *s == name).expect("one of the sections")]
    }
    fn part_mut(&mut self, name: &str) -> &mut Sexpr {
        &mut self.board[SECTIONS.iter().position(|s| *s == name).expect("one of the sections")]
    }
    fn stackup(&self) -> Option<&Sexpr> {
        self.part("setup").get("stackup")
    }
    pub fn has_stackup(&self) -> bool {
        self.stackup().is_some()
    }
    /// Every row of the stackup: where its layer stands, and which of that layer's items are its
    /// own. A dielectric may be made of several sheets, parted by `addsublayer`.
    fn parts(&self) -> Vec<(usize, std::ops::Range<usize>)> {
        let mut out = vec![];
        for (i, layer) in self.stackup().map_or(&[][..], Sexpr::items).iter().enumerate() {
            if layer.key() != "layer" {
                continue;
            }
            let mut from = 2;
            for (k, n) in layer.items().iter().enumerate() {
                if *n == atom("addsublayer") {
                    out.push((i, from..k));
                    from = k + 1;
                }
            }
            out.push((i, from..layer.items().len()));
        }
        out
    }
    fn layer(&self, row: usize) -> Option<(&Sexpr, &[Sexpr])> {
        let (i, range) = self.parts().get(row)?.clone();
        let layer = &self.stackup()?.items()[i];
        Some((layer, &layer.items()[range]))
    }
    fn layer_value(&self, Cell(table, row, column): Cell) -> Option<String> {
        if table == Table::Board {
            return match (BOARD[row].key, self.stackup()?.get(BOARD[row].key)) {
                (_, Some(n)) => Some(n.arg(0)),
                ("copper_finish", None) => None,
                _ => Some("no".into()),
            };
        }
        let (layer, own) = self.layer(row)?;
        match LAYER[column].key {
            "" => Some(layer.arg(0)),
            // Later sheets of a dielectric do not repeat it.
            "type" => layer.get("type").map(|n| n.arg(0)),
            key => own.iter().find(|n| n.key() == key).map(|n| n.arg(0)),
        }
    }
    fn layer_has(&self, Cell(_, row, column): Cell) -> bool {
        let Some((layer, own)) = self.layer(row) else { return false };
        let kind = layer.get("type").map_or(String::new(), |n| n.arg(0).to_lowercase());
        let (dielectric, mask, silk) = (matches!(&*kind, "core" | "prepreg"), kind.contains("mask"), kind.contains("silk"));
        match LAYER[column].key {
            "type" => dielectric && own.iter().any(|n| n.key() == "type"),
            "material" => dielectric || mask || silk,
            "thickness" => dielectric || mask || kind == "copper",
            "color" => dielectric || mask || silk,
            "epsilon_r" | "loss_tangent" => dielectric || mask,
            _ => false,
        }
    }
    fn set_layer_value(&mut self, cell: Cell, value: Option<String>) -> Result<(), String> {
        let Cell(table, row, column) = cell;
        let column = if table == Table::Board { &BOARD[row] } else { &LAYER[column] };
        let parts = self.parts();
        let stackup = self.part_mut("setup").get_mut("stackup").ok_or("This board has no stackup")?;
        let written = |v: &str| match column.kind {
            Text if column.key != "type" => quote(v),
            _ if column.key == "type" => quote(v),
            _ => atom(v),
        };
        if table == Table::Board {
            match value.filter(|v| column.key == "copper_finish" || column.key == "dielectric_constraints" || v != "no") {
                Some(v) => stackup.set(list(column.key, [written(&v)])),
                None => stackup.items_mut().retain(|n| n.key() != column.key),
            }
            return Ok(());
        }
        let (i, range) = parts[row].clone();
        let layer = stackup.items_mut()[i].items_mut();
        let found = layer[range.clone()].iter().position(|n| n.key() == column.key).map(|k| range.start + k);
        match (found, value) {
            // `(thickness 0.2 locked)` stays locked.
            (Some(k), Some(v)) => layer[k].items_mut()[1] = written(&v),
            (Some(k), None) => drop(layer.remove(k)),
            (None, Some(v)) => {
                const ORDER: [&str; 6] = ["type", "color", "thickness", "material", "epsilon_r", "loss_tangent"];
                let place = |key: &str| ORDER.iter().position(|o| *o == key).unwrap_or(ORDER.len());
                let k = layer[range.clone()].iter().position(|n| place(n.key()) > place(column.key)).unwrap_or(range.len());
                layer.insert(range.start + k, list(column.key, [written(&v)]));
            }
            (None, None) => {}
        }
        self.measure();
        Ok(())
    }
    /// The sum of the stackup.
    pub fn thickness(&self) -> f64 {
        let own = |(i, range): (usize, std::ops::Range<usize>)| {
            let layer = &self.stackup()?.items()[i];
            layer.items()[range].iter().find(|n| n.key() == "thickness")?.num(0)
        };
        self.parts().into_iter().filter_map(own).sum()
    }
    /// KiCad keeps the board's own thickness equal to the stackup's.
    fn measure(&mut self) {
        let total = self.thickness();
        self.part_mut("general").set(list("thickness", [sexpr::num(total)]));
    }
    pub fn copper(&self) -> Vec<String> {
        let layers = self.part("layers").items().iter();
        layers.filter(|n| !n.items().is_empty()).map(|n| n.arg(0)).filter(|n| n.ends_with(".Cu")).collect()
    }
    fn name_layer(&mut self, row: usize, column: usize, value: Option<String>) -> Result<(), String> {
        let layers = self.part_mut("layers").items_mut();
        if let (2, Some(new)) = (column, &value) {
            if let Some(c) = new.chars().find(|c| "%$\"<>|*?:/\\".contains(*c)) {
                return Err(format!("A layer's name cannot have {c} in it"));
            }
            let taken = |(i, n): (usize, &Sexpr)| i != row + 1 && n.items().iter().skip(1).any(|w| w.text().eq_ignore_ascii_case(new));
            if layers.iter().enumerate().any(taken) {
                return Err(format!("There already is a layer \"{new}\""));
            }
        }
        let words = layers[row + 1].items_mut();
        match (column, value) {
            (1, Some(kind)) => words[2] = atom(&kind),
            (_, value) => {
                words.truncate(3);
                words.extend(value.map(|v| quote(&v)));
            }
        }
        Ok(())
    }
    fn make_stackup(&mut self) {
        let made = self.usual_stackup();
        // KiCad writes it before everything else in `setup`.
        self.part_mut("setup").items_mut().insert(1, made);
        self.measure();
    }
    /// What KiCad takes a board to be made of that does not say it.
    fn usual_stackup(&self) -> Sexpr {
        let copper = self.copper();
        let gaps = copper.len().saturating_sub(1).max(1) as f64;
        let board = self.part("general").get("thickness").and_then(|n| n.num(0)).unwrap_or(1.6);
        let sheet = ((board - 0.02 - 0.035 * copper.len() as f64) / gaps).max(0.05);
        let layer = |name: &str, own: Vec<Sexpr>| Sexpr::List([vec![atom("layer"), quote(name)], own].concat());
        let word = |k: &str, v: &str| list(k, [quote(v)]);
        let side = |s: &str, side: &str| {
            let mask = vec![word("type", &format!("{side} Solder Mask")), list("thickness", [atom("0.01")])];
            [
                layer(&format!("{s}.SilkS"), vec![word("type", &format!("{side} Silk Screen"))]),
                layer(&format!("{s}.Paste"), vec![word("type", &format!("{side} Solder Paste"))]),
                layer(&format!("{s}.Mask"), mask),
            ]
        };
        let mut all = side("F", "Top").to_vec();
        for (n, name) in copper.iter().enumerate() {
            all.push(copper_row(name));
            if n + 1 < copper.len() {
                all.push(dielectric(n + 1, sheet, copper.len() > 2 && n % 2 == 0));
            }
        }
        all.extend(side("B", "Bottom").into_iter().rev());
        all.push(word("copper_finish", "None"));
        all.push(list("dielectric_constraints", [atom("no")]));
        list("stackup", all)
    }
    fn add_copper(&mut self) -> Result<(), String> {
        self.set_copper(true, None)
    }
    /// Two inner layers more or fewer, above the bottom one.
    fn set_copper(&mut self, more: bool, doc: Option<&mut Document>) -> Result<(), String> {
        let copper = self.copper();
        let inner = copper.len() - 2;
        if more && copper.len() >= 32 || !more && inner < 2 {
            return Err(if more { "KiCad boards have at most 32 copper layers" } else { "There are no inner layers to take away" }.into());
        }
        let gone: Vec<String> = if more { vec![] } else { copper[copper.len() - 3..copper.len() - 1].to_vec() };
        if let (false, Some(doc)) = (more, doc) {
            unused(&gone, doc)?;
        }
        let layers = self.part_mut("layers").items_mut();
        let bottom = layers.iter().position(|n| n.arg(0) == "B.Cu").ok_or("The board has no bottom copper layer")?;
        // Files before KiCad 9 numbered the layers in another way.
        let old = layers[bottom].key() == "31";
        if more {
            for n in [inner + 2, inner + 1] {
                let id = if old { n } else { 2 * n + 2 };
                layers.insert(bottom, Sexpr::List(vec![atom(&id.to_string()), quote(&format!("In{n}.Cu")), atom("signal")]));
            }
        } else {
            layers.retain(|n| !gone.contains(&n.arg(0)));
        }
        if let Some(mut all) = self.part("setup").get("zone_defaults").cloned() {
            gone.iter().for_each(|l| offsets::set(&mut all, l, None, <[Sexpr]>::len));
            put_defaults(self.part_mut("setup"), all);
        }
        let Some(stackup) = self.part_mut("setup").get_mut("stackup") else { return Ok(()) };
        let rows = stackup.items_mut();
        if more {
            let at = rows.iter().position(|n| n.key() == "layer" && n.arg(0) == "B.Cu").ok_or("The stackup has no bottom copper layer")?;
            let core = |n: usize| dielectric(0, 0.2, n % 2 == 0);
            let new = [copper_row(&format!("In{}.Cu", inner + 1)), core(inner + 1), copper_row(&format!("In{}.Cu", inner + 2)), core(inner + 2)];
            rows.splice(at..at, new);
        } else {
            for name in &gone {
                if let Some(at) = rows.iter().position(|n| n.key() == "layer" && n.arg(0) == *name) {
                    rows.remove(at);
                    // Its insulation goes with it.
                    if rows.get(at).is_some_and(|n| n.arg(0).starts_with("dielectric")) {
                        rows.remove(at);
                    }
                }
            }
        }
        let sheets = rows.iter_mut().filter(|n| n.key() == "layer" && n.arg(0).starts_with("dielectric"));
        for (n, sheet) in sheets.enumerate() {
            sheet.items_mut()[1] = quote(&format!("dielectric {}", n + 1));
        }
        self.measure();
        Ok(())
    }

    // ---- the dialog

    pub fn begin(&mut self, cell: Cell) {
        self.field = Some((cell, TextBox::line(self.text(cell))));
    }
    /// Take in what is being typed. The field stays, with the reason, when it is refused.
    fn commit(&mut self) -> Result<(), String> {
        let Some((cell, field)) = self.field.take() else { return Ok(()) };
        self.set(cell, &field.text).inspect_err(|_| self.field = Some((cell, field)))
    }
    /// The next field to type in, in reading order.
    fn next(&self, Cell(table, row, column): Cell, back: bool) -> Option<Cell> {
        let width = if table.is_list() { 1 } else { table.columns().len() };
        let rows = self.row_ids(table);
        let at = rows.iter().position(|r| *r == row)? * width + column;
        let cells: Vec<Cell> = rows.iter().flat_map(|r| (0..width).map(|c| Cell(table, *r, c))).collect();
        let typed = |c: &&Cell| self.open_to(**c) && !matches!(kind_of(**c), Choice(_));
        if back { cells[..at].iter().rev().find(typed).copied() } else { cells[at + 1..].iter().find(typed).copied() }
    }
    /// The order classes are shown in.
    pub fn class_rows(&self) -> Vec<usize> {
        let mut rows = self.class_order();
        rows.extend((0..self.rows(Table::Class)).filter(|r| self.is_default(*r)));
        rows
    }

    /// `true` when something outside the dialog changed and has to be drawn again.
    pub fn act(&mut self, action: Action, doc: &mut Document) -> bool {
        self.act_on(action, Some(doc))
    }
    /// The same for Schematic Setup too, which only needs the root sheet to save net chains.
    pub fn act_on(&mut self, action: Action, doc: Option<&mut Document>) -> bool {
        self.error = None;
        self.said = None;
        let leaving = std::mem::take(&mut self.leaving);
        if action == Action::Close {
            if self.changed() && !leaving {
                self.leaving = true;
            } else {
                self.is_open = false;
            }
            return false;
        }
        if let Action::Elsewhere(_) = action {
            if self.changed() {
                self.error = Some(format!("Save first, or close without saving: that opens outside {}", self.title()));
            } else {
                self.is_open = false;
            }
            return false;
        }
        if let Action::Caret { at, keep, word } = action {
            let field = self.typing();
            if let Some(field) = field.filter(|f| f.text.is_char_boundary(at)) {
                if word { field.select_word(at) } else { field.go(at, keep) }
            }
            return false;
        }
        match action {
            Action::Return => { self.aside = false; return false }
            Action::Menu(at) => { self.menu = at; return false }
            Action::Letters(more) => {
                self.larger = (self.larger + if more { 1. } else { -1. }).clamp(-4., 16.);
                self.menu = None;
                return false;
            }
            _ => self.menu = None,
        }
        if let Err(why) = self.commit() {
            self.error = Some(why);
            return false;
        }
        let result = match action {
            Action::Save => match self.save(doc) {
                Ok(board) => {
                    self.is_open = false;
                    return board;
                }
                Err(why) => Err(why),
            },
            Action::Show(tab) => { self.tab = tab; Ok(()) }
            Action::Edit(cell) => match kind_of(cell) {
                Choice(all) => {
                    let now = self.raw(cell).unwrap_or_default();
                    let i = all.iter().position(|c| *c == now).map_or(0, |i| (i + 1) % all.len());
                    self.set(cell, all[i])
                }
                _ => { self.begin(cell); Ok(()) }
            },
            Action::Add(table) => self.add(table),
            Action::Remove(table, row) => self.remove(table, row),
            Action::Shift { page, rule, up } => {
                let change = self.rule_list().shift(page, rule, up);
                self.splice(change);
                Ok(())
            }
            Action::Copy(rule) => {
                let change = self.rule_list().copy(rule);
                self.splice(change);
                Ok(())
            }
            Action::Choose(table, row) => {
                let n = match table {
                    Table::Assign => 1,
                    Table::Alias => 2,
                    Table::Chain => 3,
                    _ => 0,
                };
                self.chosen[n] = row;
                Ok(())
            }
            Action::WorkOut { profile, row, wanted } => self.work_out(profile, row, wanted),
            Action::Tick(n) => { self.ticks[n] ^= true; Ok(()) }
            Action::TickAll => { self.ticks = [!self.ticks.contains(&true); import::PARTS.len()]; Ok(()) }
            // The editor around the dialog does these.
            Action::PickBoard | Action::Matches(_) | Action::CheckRules | Action::Press(_) => Ok(()),
            Action::Import => match self.import_from.clone() {
                None => Err(format!("Choose a {} to import from first", if self.is_schematic() { "project" } else { "board" })),
                // Half of it is worse than nothing.
                Some(from) => {
                    let was = (self.project.clone(), self.board.clone(), self.rules.clone());
                    let done = match doc {
                        _ if self.is_schematic() => self.take_project(&from, &self.ticks.clone()),
                        Some(doc) => self.take_over(&from, self.ticks, doc),
                        None => Err("The board is not open".into()),
                    };
                    match &done {
                        Err(_) => (self.project, self.board, self.rules) = was,
                        Ok(()) => self.said = Some(format!("Imported from {}. Look it over, then save", name(&from))),
                    }
                    done
                }
            },
            Action::Raise(row) => { self.shift(row, true); Ok(()) }
            Action::Lower(row) => { self.shift(row, false); Ok(()) }
            Action::Move(table, row, up) => {
                let to = if up { row.checked_sub(1) } else { Some(row + 1) };
                if let Some(to) = to.filter(|to| *to < self.rows(table)) {
                    self.entries_mut(table).swap(row, to);
                }
                Ok(())
            }
            Action::Copper(more) => self.set_copper(more, doc),
            Action::MakeStackup => { self.make_stackup(); Ok(()) }
            Action::Close | Action::Elsewhere(_) | Action::Caret { .. } | Action::Return | Action::Menu(_) | Action::Letters(_) => unreachable!("handled above"),
        };
        self.error = result.err();
        false
    }
    fn typing(&mut self) -> Option<&mut TextBox> {
        match (&mut self.field, self.tab) {
            (Some((_, field)), _) => Some(field),
            (None, Tab::Rules) => Some(&mut self.rules),
            _ => None,
        }
    }
    /// The rules to look through, and the name of the one that is asked about.
    pub fn rule_asked(&mut self, rule: Option<usize>) -> Result<(String, String), String> {
        self.commit()?;
        let list = self.rule_list();
        if !list.readable {
            check_rules(&self.rules.text).map_err(|(line, why)| format!("Line {line}: {why}"))?;
        }
        let (rules, name) = match rule {
            Some(rule) => list.alone(rule).ok_or("That rule is gone")?,
            None => (self.rules.text.clone(), list.name_at(self.rules.caret).ok_or("Place the cursor inside a (rule ...) block to show matching items.")?.to_owned()),
        };
        if name.is_empty() {
            return Err("The rule under the cursor has no name; add a name to identify it.".into());
        }
        Ok((rules, name))
    }
    /// A key for the dialog. The action is still to be done.
    pub fn key(&mut self, key: &str, cmd: bool, shift: bool, typed: Option<&str>) -> (Option<Action>, Option<Clip>) {
        self.error = None;
        if self.aside || self.menu.is_some() {
            return (match (self.aside, key) {
                (true, "escape" | "enter") => Some(Action::Return),
                (false, "escape") => Some(Action::Menu(None)),
                _ => None,
            }, None);
        }
        match (key, &self.field) {
            ("s", _) if cmd => return (Some(Action::Save), None),
            ("escape", Some(_)) => self.field = None,
            ("escape", None) => return (Some(Action::Close), None),
            // The pages of rules change the text of the rules, and undo there too.
            ("z" | "y", None) if cmd && matches!(self.tab, Tab::Rule(_)) => drop(self.rules.key(key, cmd, shift, typed)),
            ("enter" | "tab", Some((cell, _))) => {
                let cell = *cell;
                match self.commit() {
                    Err(why) => self.error = Some(why),
                    Ok(()) if key == "enter" => {}
                    Ok(()) => if let Some(next) = self.next(cell, shift) { self.begin(next) },
                }
            }
            _ => {
                self.leaving = false;
                let clip = self.typing().and_then(|f| f.key(key, cmd, shift, typed));
                self.sight.follow(&self.rules);
                return (None, clip);
            }
        }
        (None, None)
    }
    pub fn paste(&mut self, text: &str) {
        if let Some(field) = self.typing() {
            field.insert(text);
        }
        self.sight.follow(&self.rules);
    }

    // ---- saving

    /// What KiCad or a fab would stumble over, in what was changed; for the rules also the line.
    fn wrong(&self) -> Option<(Tab, String, usize)> {
        let num = |cell| self.raw(cell).and_then(|v| v.parse::<f64>().ok());
        if let Some((tab, why)) = self.wrong_in_sheets() {
            return Some((tab, why, 0));
        }
        // A via of the board is not looked at in the schematic, where it cannot be corrected.
        if self.project != self.project_was && self.is_schematic() {
            return self.entries(Table::Pattern).iter().any(|p| p["pattern"] == "").then(|| (Tab::Classes, "A row under \"Nets by name\" has no name to look for".into(), 0));
        }
        if self.project != self.project_was {
            for (table, size, tab) in [(Table::Class, 3, Tab::Classes), (Table::Class, 5, Tab::Classes), (Table::Via, 0, Tab::Sizes)] {
                let default = (0..self.rows(table)).find(|r| table == Table::Class && self.is_default(*r));
                let of = |row, c| num(Cell(table, row, c)).or_else(|| num(Cell(table, default?, c)));
                for row in 0..self.rows(table) {
                    if let (Some(size), Some(hole)) = (of(row, size), of(row, size + 1)) && hole >= size {
                        let whose = if table == Table::Class { format!("{}: the", self.class_name(row)) } else { "A".into() };
                        let u = self.unit_name();
                        return Some((tab, format!("{whose} via hole of {} {u} does not fit in a {} {u} via", self.figure_of(hole), self.figure_of(size)), 0));
                    }
                }
            }
            // One without a size of its own takes the next via's when it is placed, and is looked at then.
            for stack in self.entries(Table::Stack).iter().filter(|s| s["use_netclass"] != true) {
                let of = |k: &str| stack[k].as_f64().filter(|v| *v > 0.);
                if let (Some(size), Some(hole)) = (of("via_size"), of("via_drill")) && hole >= size {
                    let name = stack["name"].as_str().unwrap_or_default();
                    let u = self.unit_name();
                    return Some((Tab::Stacks, format!("{name}: the via hole of {} {u} does not fit in a {} {u} via", self.figure_of(hole), self.figure_of(size)), 0));
                }
            }
            if self.entries(Table::Pattern).iter().any(|p| p["pattern"] == "") {
                return Some((Tab::Classes, "A row under \"Nets by name\" has no name to look for".into(), 0));
            }
            if let Some((tab, why)) = self.wrong_default() {
                return Some((tab, why, 0));
            }
        }
        if self.rules.text != self.rules_was
            && let Err((line, why)) = check_rules(&self.rules.text) {
            return Some((Tab::Rules, format!("Line {line}: {why}"), line));
        }
        None
    }
    /// `true` when the board or the root sheet changed.
    fn save(&mut self, mut doc: Option<&mut Document>) -> Result<bool, String> {
        if let Some((tab, why, line)) = self.wrong() {
            self.tab = tab;
            if tab == Tab::Rules {
                let at = self.rules.text.split_inclusive('\n').take(line - 1).map(str::len).sum();
                self.rules.go(at, false);
                self.sight.follow(&self.rules);
            }
            return Err(why);
        }
        self.settle_aliases()?;
        let (project, rules) = (self.project != self.project_was, self.rules.text != self.rules_was);
        let changed: Vec<Sexpr> = self.board.iter().zip(&self.board_was).filter(|(a, b)| a != b).map(|(a, _)| a.clone()).collect();
        // Look at everything first, so that a refusal leaves nothing half done.
        if project {
            self.project_file.unmoved()?;
        }
        if rules {
            self.rules_file.unmoved()?;
        }
        let sheet = self.changes_sheet();
        self.save_chains(doc.as_deref_mut())?;
        if !changed.is_empty() {
            let doc = doc.ok_or("The board is not open")?;
            for (name, was) in SECTIONS.iter().zip(&self.board_was) {
                if doc.section(name)? != *was {
                    return Err("The board's setup was changed meanwhile. Close this and open it again".into());
                }
            }
            doc.put_sections("Board setup", &changed)?;
            self.board_was = self.board.clone();
        }
        if project {
            self.project_file.write(project_text(&self.project)?)?;
            self.project_was = self.project.clone();
        }
        if rules {
            let mut text = self.rules.text.clone();
            if !text.ends_with('\n') {
                text.push('\n');
            }
            self.rules_file.write(text)?;
            self.rules_was = self.rules.text.clone();
        }
        Ok(!changed.is_empty() || sheet)
    }
}

/// The project beside a board as it is, or an empty one.
pub(super) fn project_of(board: &Path) -> Result<Value, String> {
    Source::open(board.with_extension("kicad_pro"))?.json()
}
/// Changes the project beside a board, unless the change says why not. A file that would stay the
/// same is left alone, and so is one that another program writes meanwhile.
pub(super) fn change_project(board: &Path, change: impl FnOnce(&mut Value) -> Result<(), String>) -> Result<(), String> {
    let mut file = Source::open(board.with_extension("kicad_pro"))?;
    let was = file.json()?;
    let mut new = was.clone();
    change(&mut new)?;
    if new == was {
        return Ok(());
    }
    let text = project_text(&new)?;
    if file.moved()? {
        return Err(format!("{} was changed by another program just now. Try again", name(&file.path)));
    }
    file.write(text)
}

/// The sizes the board offers for a setting of the routing tools: a width, a via with its hole, a
/// pair with its gap.
pub fn sizes(board: &Path, setting: &str) -> Vec<Vec<f64>> {
    let table = match setting {
        "Track width" => Table::Track,
        "Via size" => Table::Via,
        "Pair width" => Table::Pair,
        _ => return vec![],
    };
    let project = std::fs::read(board.with_extension("kicad_pro")).ok().and_then(|b| crate::engine::jsonc::parse(&b).ok());
    let Some(all) = project.as_ref().and_then(|p| p.pointer(&table.path())).and_then(Value::as_array) else { return vec![] };
    let of = |v: &Value| match table {
        Table::Track => v.as_f64().map(|w| vec![w]),
        t => t.columns()[..2].iter().map(|c| v[c.key].as_f64()).collect(),
    };
    all.iter().filter_map(of).filter(|s| s.iter().all(|v| *v > 0.)).collect()
}

fn version_of(board: &Path) -> Option<i64> {
    use std::io::Read;
    let mut head = vec![];
    std::fs::File::open(board).ok()?.take(1000).read_to_end(&mut head).ok()?;
    String::from_utf8_lossy(&head).split_once("(version")?.1.split(')').next()?.trim().parse().ok()
}
/// Why these layers cannot go: something on the board is on one of them.
fn unused(gone: &[String], doc: &mut Document) -> Result<(), String> {
    if gone.is_empty() {
        return Ok(());
    }
    let text = doc.text()?;
    for name in gone {
        let quoted = format!("\"{name}\"");
        let count = |s: &str| s.matches(&*quoted).count();
        let own: usize = SECTIONS.iter().filter_map(|s| doc.section(s).ok()).map(|n| count(&n.compact())).sum();
        if count(&text) > own {
            return Err(format!("{name} is in use. Move or delete what is on it first"));
        }
    }
    Ok(())
}
/// A color as KiCad writes it, from `#FF8000`, `#FF800080`, `rgb(255, 128, 0)` or `rgba(255, 128, 0, 0.5)`.
fn color_word(typed: &str) -> Option<String> {
    let [r, g, b, a] = color_of(typed)?;
    let [r, g, b] = [r, g, b].map(|c| (c * 255.).round() as u8);
    Some(if a >= 1. { format!("rgb({r}, {g}, {b})") } else { format!("rgba({r}, {g}, {b}, {a:.3})") })
}
/// Red, green, blue and how solid it is, each up to 1.
fn color_of(word: &str) -> Option<[f32; 4]> {
    let word = word.trim().to_lowercase();
    if let Some(hex) = word.strip_prefix('#') {
        if !matches!(hex.len(), 6 | 8) || !hex.is_ascii() {
            return None;
        }
        let of = |i: usize| hex.get(2 * i..2 * i + 2).map_or(Some(255), |h| u8::from_str_radix(h, 16).ok()).map(|v| v as f32 / 255.);
        return Some([of(0)?, of(1)?, of(2)?, of(3)?]);
    }
    let inside = word.strip_prefix("rgba(").or_else(|| word.strip_prefix("rgb("))?.strip_suffix(')')?;
    let all: Vec<f32> = inside.split(',').map(|v| v.trim().parse().ok()).collect::<Option<_>>()?;
    let part = |v: f32| (0. ..=255.).contains(&v).then_some(v / 255.);
    match all[..] {
        [r, g, b] => Some([part(r)?, part(g)?, part(b)?, 1.]),
        [r, g, b, a] if (0. ..=1.).contains(&a) => Some([part(r)?, part(g)?, part(b)?, a]),
        _ => None,
    }
}
/// Puts these where KiCad has them in `setup`, or nothing when they say nothing.
fn put_defaults(setup: &mut Sexpr, all: Sexpr) {
    let items = setup.items_mut();
    let was = items.iter().position(|n| n.key() == "zone_defaults");
    if let Some(at) = was {
        items.remove(at);
    }
    if all.items().len() > 1 {
        let after = |n: &Sexpr| matches!(n.key(), "aux_axis_origin" | "grid_origin" | "pcbplotparams");
        let at = was.or_else(|| items.iter().position(after)).unwrap_or(items.len());
        items.insert(at, all);
    }
}
fn copper_row(name: &str) -> Sexpr {
    Sexpr::List(vec![atom("layer"), quote(name), list("type", [quote("copper")]), list("thickness", [atom("0.035")])])
}
fn dielectric(n: usize, mm: f64, prepreg: bool) -> Sexpr {
    Sexpr::List(vec![
        atom("layer"),
        quote(&format!("dielectric {n}")),
        list("type", [quote(if prepreg { "prepreg" } else { "core" })]),
        list("thickness", [sexpr::num(mm)]),
        list("material", [quote("FR4")]),
        list("epsilon_r", [atom("4.5")]),
        list("loss_tangent", [atom("0.02")]),
    ])
}

fn trim(s: String) -> String {
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { &s };
    s.to_owned()
}
fn plain(v: f64) -> String {
    trim(format!("{v:.6}"))
}

/// A project as KiCad writes it: keys in order, two spaces.
pub(super) fn project_text(project: &Value) -> Result<String, String> {
    fn sorted(v: &Value) -> Value {
        match v {
            Value::Object(m) => {
                let mut all: Vec<_> = m.iter().collect();
                all.sort_by_key(|e| e.0.as_str());
                Value::Object(all.into_iter().map(|(k, v)| (k.clone(), sorted(v))).collect())
            }
            Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
            v => v.clone(),
        }
    }
    serde_json::to_string_pretty(&sorted(project)).map(|s| s + "\n").map_err(|e| e.to_string())
}

/// The first thing wrong with the rules' layout, and its line.
fn check_rules(text: &str) -> Result<(), (usize, String)> {
    let mut open: Vec<usize> = vec![];
    // Comments become blanks, so what follows keeps its place.
    let mut bare = String::with_capacity(text.len());
    for (n, line) in text.split_inclusive('\n').enumerate() {
        if line.trim_start().starts_with('#') {
            bare.extend(line.chars().map(|c| if c == '\n' { '\n' } else { ' ' }));
            continue;
        }
        bare.push_str(line);
        let mut quoted = false;
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' if quoted => drop(chars.next()),
                '"' => quoted = !quoted,
                '(' if !quoted => open.push(n + 1),
                ')' if !quoted && open.pop().is_none() => return Err((n + 1, "this ) closes nothing".into())),
                c if open.is_empty() && !c.is_whitespace() && c != ')' => return Err((n + 1, "only (rule ...) belongs here".into())),
                _ => {}
            }
        }
        if quoted {
            return Err((n + 1, "a \" is missing".into()));
        }
    }
    if let Some(line) = open.last() {
        return Err((*line, "this ( is never closed".into()));
    }
    if bare.trim().is_empty() {
        return Ok(());
    }
    let whole = sexpr::parse(&format!("({bare})")).map_err(|e| (bare[..e.offset.min(bare.len())].matches('\n').count() + 1, e.message.to_owned()))?;
    // Where the n-th list of the file begins.
    let line_of = |wanted: usize| {
        let (mut depth, mut seen, mut quoted) = (0, 0, false);
        for (i, c) in bare.char_indices() {
            match c {
                '"' => quoted = !quoted,
                '(' if !quoted => {
                    if depth == 0 && seen == wanted {
                        return bare[..i].matches('\n').count() + 1;
                    }
                    depth += 1;
                }
                ')' if !quoted => {
                    depth -= 1;
                    seen += (depth == 0) as usize;
                }
                _ => {}
            }
        }
        1
    };
    if whole.items()[0].key() != "version" {
        return Err((line_of(0), "the first line must be (version 2)".into()));
    }
    let mut names = std::collections::HashSet::new();
    for (i, n) in whole.items().iter().enumerate() {
        let fault = match n.key() {
            "version" if i == 0 => continue,
            "rule" if n.arg(0).is_empty() => "this rule has no name".to_owned(),
            "rule" if !names.insert(n.arg(0)) => format!("there already is a rule \"{}\"", n.arg(0)),
            "rule" if n.get("constraint").is_none() => format!("rule \"{}\" has no constraint", n.arg(0)),
            "rule" | "assign_component_class" => continue,
            "" => "only (rule ...) belongs here".to_owned(),
            other => format!("({other} ...) is not known here, only (rule ...)"),
        };
        return Err((line_of(i), fault));
    }
    Ok(())
}

#[cfg(test)]
#[path = "board_setup/tests.rs"]
mod tests;
#[cfg(test)]
#[path = "board_setup/sheets_tests.rs"]
mod sheets_tests;
