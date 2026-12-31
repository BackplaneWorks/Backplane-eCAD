//! Schematic Setup: the same dialog for what a project's schematic has. The settings are in the project of the root
//! sheet, and the net chains in the root sheet itself.
use super::*;

pub(super) const FIELD_NAMES: &str = "/schematic/drawing/field_names";
pub(super) const ALIASES: &str = "/schematic/bus_aliases";
const CHAIN_CLASSES: &str = "/net_settings/net_chain_classes";
const PIN_MAP: &str = "/erc/pin_map";

/// KiCad's look of a stored measuring range, and its choices.
pub(super) const VOLTS: &[&str] = &["Auto", "fV", "pV", "nV", "uV", "mV", "V", "KV", "MV", "GV", "TV", "PV"];
pub(super) const AMPS: &[&str] = &["Auto", "fA", "pA", "nA", "uA", "mA", "A", "KA", "MA", "GA", "TA", "PA"];
pub(super) const DOTS: &[&str] = &["none", "smallest", "small", "default", "large", "largest"];
pub(super) const HOPS: &[&str] = &["none", "smallest", "small", "medium", "large", "largest"];

/// Under `/schematic/drawing`, unless the key starts with a slash.
pub(super) const FORMATTING: &[Column] = &[
    col("default_text_size", "Default text size", Size),
    col("text_offset_ratio", "Text offset from wires, % of the text size", Percent),
    col("label_size_ratio", "Global label margin, % of the text size", Percent),
    col("overbar_offset_ratio", "Overbar height, % of the text size", Percent),
    col("default_line_thickness", "Default line width", Size),
    col("pin_symbol_size", "Pin symbol size", Length),
    col("junction_size_choice", "Junction dots", Choice(DOTS)),
    col("hop_over_size_choice", "Hop-overs where wires cross", Choice(HOPS)),
    col("/schematic/connection_grid_size", "Connection grid", Size),
    col("show_dnp_markers", "Cross out symbols that are not populated", YES),
    col("intersheets_ref_show", "Show inter-sheet references", YES),
    col("intersheets_ref_own_page", "List the label's own page too", YES),
    col("intersheets_ref_short", "Shorten the list: 1..3", YES),
    col("intersheets_ref_prefix", "Before the list", Text),
    col("intersheets_ref_suffix", "After the list", Text),
    col("dashed_lines_dash_length_ratio", "Length of a dash, in line widths", Number),
    col("dashed_lines_gap_length_ratio", "Length of a gap, in line widths", Number),
    col("operating_point_overlay_v_precision", "Voltages: significant digits", Count),
    col("operating_point_overlay_v_range", "Voltages: range", Choice(VOLTS)),
    col("operating_point_overlay_i_precision", "Currents: significant digits", Count),
    col("operating_point_overlay_i_range", "Currents: range", Choice(AMPS)),
];
/// How the units of a symbol are told apart: the sign before, and the first of them.
const NOTATIONS: [(&str, u32, u32); 7] = [("A", 0, 65), (".A", 46, 65), ("-A", 45, 65), ("_A", 95, 65), (".1", 46, 49), ("-1", 45, 49), ("_1", 95, 49)];
const NOTATION_NAMES: &[&str] = &["A", ".A", "-A", "_A", ".1", "-1", "_1"];
/// Under `/schematic`. The first is two keys.
pub(super) const ANNOTATION: &[Column] = &[
    col("", "Units of a symbol are written as U1 and", Choice(NOTATION_NAMES)),
    col("annotation/sort_order", "Order of new numbers", Choice(&["by X position", "by Y position"])),
    col("annotation/method", "New numbers", Choice(&["first free after", "sheet number X 100", "sheet number X 1000"])),
    col("annotate_start_num", "First free number after", Number),
    col("reuse_designators", "Allow a freed reference to be used again", YES),
    col("annotation/reused_sheet_suffixes", "Number a reused file once, and add the sheet's suffix (R1_M1, R1_M2)", YES),
    col("annotation/increment_pasted_suffix", "Give pasted sheets the next free reference suffix", YES),
];
pub(super) const FIELD_NAME: &[Column] = &[col("name", "Field name", Text), col("visible", "Visible", YES), col("url", "URL", YES)];
pub(super) const PRESET: &[Column] = &[col("name", "Name", Text)];
/// Under `/schematic/compare_symbols`.
pub(super) const COMPARE: &[Column] = &[
    col("missing_fields", "Fields that the symbol lacks", YES),
    col("extra_fields", "Fields that the library lacks", YES),
    col("field_texts", "Text of fields other than the reference", YES),
    col("field_visibilities", "Whether fields are shown", YES),
    col("field_styles", "Text sizes and styles of fields", YES),
    col("field_positions", "Positions of fields", YES),
    col("pin_name_number_visibilities", "Whether pin names and numbers are shown", YES),
    col("pin_alt_function_definitions", "Alternate pin functions", YES),
    col("exclude_from_board_flags", "Exclude from board", YES),
    col("dnp_flags", "Do not populate", YES),
    col("exclude_from_bom_flags", "Exclude from bill of materials", YES),
    col("exclude_from_position_file_flags", "Exclude from position files", YES),
];
const COMPARED: [&str; 5] = ["missing_fields", "field_texts", "pin_alt_function_definitions", "exclude_from_board_flags", "exclude_from_position_file_flags"];
pub(super) const WIRE: &[Column] = &[
    col("name", "Net class", Text),
    col("wire_width", "Wire width", Size),
    col("bus_width", "Bus width", Size),
    col("schematic_color", "Color", Text),
    // Without one of its own a class takes the default's.
    col("line_style", "Line style", Choice(&["", "solid", "dashed", "dotted", "dash-dot", "dash-dot-dot"])),
];
pub(super) const ALIAS: &[Column] = &[col("", "Bus alias", Text)];
pub(super) const MEMBER: &[Column] = &[col("", "Net, bus or alias", Text)];
pub(super) const CHAIN: &[Column] =
    &[col("", "Net chain", Text), col("", "Nets", Count), col("", "Chain class", Text), col("", "Net class", Text), col("", "Color", Text)];
pub(super) const CHAIN_CLASS: &[Column] = &[col("", "Chain class", Text), col("", "Chains", Count)];

const HIT: Kind = Choice(&["ok", "warning", "error"]);
/// The kinds of pins, as KiCad orders them. The twelfth, not connected, is never shown.
pub(super) const PINS: &[Column] = &[
    col("", "Input", HIT),
    col("", "Output", HIT),
    col("", "Bidirectional", HIT),
    col("", "Tri-state", HIT),
    col("", "Passive", HIT),
    col("", "Free", HIT),
    col("", "Unspecified", HIT),
    col("", "Power input", HIT),
    col("", "Power output", HIT),
    col("", "Open collector", HIT),
    col("", "Open emitter", HIT),
];
/// What KiCad says of two pins on one net when the project does not: 0 nothing, 1 a warning, 2 an error.
const HITS: [&str; 12] = [
    "000000100002", "020100102222", "000000101012", "010000112112", "000000100002", "000000000002", "111110111112", "000100100002", "021200102222", "020100102002", "021100102002",
    "222222222222",
];
/// Fields that every symbol has.
pub(crate) const MANDATORY: [&str; 5] = ["Reference", "Value", "Footprint", "Datasheet", "Description"];

/// What there is of a schematic besides the project.
#[derive(Default)]
pub(super) struct Sheets {
    /// The person's own settings, for what the project does not say.
    usual: Value,
    chains: Vec<Sexpr>,
    chains_was: Vec<Sexpr>,
    /// Chain classes, also those that no chain is in yet.
    classes: Vec<String>,
    /// The aliases come from the sheets, as KiCad 9 kept them.
    old_aliases: bool,
}

/// What KiCad would not take as the name of a net chain.
pub(crate) fn chain_name_fault(name: &str) -> Option<&'static str> {
    (name.is_empty() || name.chars().any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '(' | ')'))).then_some("The name of a net chain has no spaces, quotes or parentheses")
}
/// In a schematic they stand one by one in the root sheet. `put_sections` takes them together.
pub(crate) fn chains_in(root: &Sexpr) -> Vec<Sexpr> {
    root.all("net_chain").cloned().collect()
}
/// The chain's class in the project goes with its new name, or away with it.
pub(crate) fn follow_chain(project: &mut Value, was: &str, new: Option<&str>) {
    let Some(all) = project.pointer_mut(CHAIN_CLASSES).and_then(Value::as_object_mut) else { return };
    if let (Some(class), Some(new)) = (all.shift_remove(was), new) {
        all.insert(new.to_owned(), class);
    }
}
/// The field names of a project: a list, or the text that KiCad 7 wrote.
pub(crate) fn field_names(there: Option<&Value>) -> Vec<Value> {
    match there {
        Some(Value::Array(all)) => all.clone(),
        Some(Value::String(old)) => {
            let read = sexpr::parse(old).ok();
            let one = |f: &Sexpr| {
                let word = |w: &str| f.items().iter().any(|n| n.text() == w || n.key() == w);
                json!({ "name": f.get("name")?.arg(0), "url": word("url"), "visible": word("visible") }).into()
            };
            read.iter().flat_map(|r| r.all("field")).filter_map(one).collect()
        }
        _ => vec![],
    }
}
/// KiCad 7 had one figure for the offset of text and the margin of labels.
fn part_margins(project: &mut Value) {
    let old = project.pointer("/schematic/meta/version").and_then(Value::as_i64) == Some(0);
    let offset = project.pointer("/schematic/drawing/text_offset_ratio").filter(|v| v.is_number()).cloned();
    if let (true, Some(offset)) = (old, offset) {
        project["schematic"]["drawing"]["label_size_ratio"] = offset;
        project["schematic"]["meta"]["version"] = json!(1);
    }
}
fn pointer_word(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

impl Table {
    /// Whether its cells are not each one value of the project.
    pub(super) fn is_of_sheets(self) -> bool {
        matches!(self, Self::PinMap | Self::Alias | Self::Member(_) | Self::Chain | Self::ChainClass)
    }
}

impl BoardSetup {
    /// `root` is the file of the root sheet and `text` what it has now, `usual` the person's own settings of the
    /// schematic editor and `old_aliases` those that the sheets have where the project has none.
    pub(crate) fn open_sheets(root: &Path, text: &str, usual: Value, old_aliases: Vec<(String, Vec<String>)>) -> Result<Self, String> {
        let project_file = Source::open(root.with_extension("kicad_pro"))?;
        let mut project = project_file.json()?;
        if !project.is_object() {
            return Err(format!("{} is not a KiCad project", name(&project_file.path)));
        }
        part_margins(&mut project);
        let sheet = sexpr::parse(text).map_err(|e| format!("{}: {}", name(root), e.message))?;
        let chains = chains_in(&sheet);
        let mut setup = Self {
            is_open: true,
            // KiCad has this dialog in mils only.
            unit: LengthUnit::Mil,
            tab: Tab::SheetFormat,
            project,
            project_file,
            sheets: Some(Sheets { usual, chains_was: chains.clone(), chains, classes: vec![], old_aliases: !old_aliases.is_empty() }),
            ..Self::default()
        };
        if let Some(old) = setup.project.pointer(FIELD_NAMES).filter(|v| v.is_string()).cloned() {
            setup.project["schematic"]["drawing"]["field_names"] = Value::Array(field_names(Some(&old)));
        }
        if !old_aliases.is_empty() {
            *setup.place(ALIASES, json!({})) = Value::Object(old_aliases.into_iter().map(|(n, m)| (n, json!(m))).collect());
        }
        setup.list_chain_classes();
        setup.name_checks();
        setup.project_was = setup.project.clone();
        Ok(setup)
    }
    pub(crate) fn is_schematic(&self) -> bool {
        self.sheets.is_some()
    }
    pub fn title(&self) -> &'static str {
        if self.is_schematic() { "Schematic Setup" } else { "Board Setup" }
    }
    /// Whether saving writes into the root sheet too.
    pub(crate) fn changes_sheet(&self) -> bool {
        self.sheets.as_ref().is_some_and(|s| s.chains != s.chains_was)
    }
    /// The person's own setting, where the project has none.
    pub(super) fn usual_of(&self, at: &str) -> Option<&Value> {
        self.sheets.as_ref()?.usual.pointer(at)
    }
    /// The classes that chains are in, and those added here.
    pub(super) fn list_chain_classes(&mut self) {
        let used = self.project.pointer(CHAIN_CLASSES).and_then(Value::as_object);
        let mut used: Vec<String> = used.into_iter().flat_map(|m| m.values()).filter_map(Value::as_str).filter(|c| !c.is_empty()).map(str::to_owned).collect();
        let Some(sheets) = &mut self.sheets else { return };
        used.sort();
        used.dedup();
        used.retain(|c| !sheets.classes.contains(c));
        sheets.classes.extend(used);
    }
    fn chains(&self) -> &[Sexpr] {
        self.sheets.as_ref().map_or(&[], |s| &s.chains)
    }
    fn chain_classes(&self) -> &[String] {
        self.sheets.as_ref().map_or(&[], |s| &s.classes)
    }
    fn class_of_chain(&self, chain: &str) -> &str {
        self.project.pointer(CHAIN_CLASSES).and_then(|m| m.get(chain)).and_then(Value::as_str).unwrap_or_default()
    }
    /// The nets of a chain.
    pub(super) fn chain_nets(&self, row: usize) -> Vec<String> {
        self.chains().get(row).and_then(|c| c.get("nets")).map(|n| n.items().iter().skip(1).map(Sexpr::text).collect()).unwrap_or_default()
    }
    fn alias(&self, row: usize) -> Option<(&String, &Value)> {
        self.project.pointer(ALIASES)?.as_object()?.iter().nth(row)
    }
    fn members_mut(&mut self, alias: usize) -> Result<&mut Vec<Value>, String> {
        let name = self.alias(alias).ok_or("There is no such alias")?.0.clone();
        let all = self.place(&format!("{ALIASES}/{}", pointer_word(&name)), json!([]));
        all.as_array_mut().ok_or_else(|| "There is no such alias".into())
    }
    fn hit(&self, a: usize, b: usize) -> usize {
        let own = |a: usize, b: usize| self.project.pointer(&format!("{PIN_MAP}/{a}/{b}")).and_then(Value::as_u64).map(|v| v.min(2) as usize);
        own(a, b).unwrap_or_else(|| (HITS[a].as_bytes()[b] - b'0') as usize)
    }

    pub(super) fn sheet_rows(&self, table: Table) -> usize {
        match table {
            Table::PinMap => PINS.len(),
            Table::Alias => self.project.pointer(ALIASES).and_then(Value::as_object).map_or(0, |m| m.len()),
            Table::Member(a) => self.alias(a).and_then(|(_, m)| m.as_array()).map_or(0, Vec::len),
            Table::Chain => self.chains().len(),
            _ => self.chain_classes().len(),
        }
    }
    pub(super) fn sheet_raw(&self, Cell(table, row, column): Cell) -> Option<String> {
        match table {
            Table::PinMap => (column <= row).then(|| ["ok", "warning", "error"][self.hit(row, column)].to_owned()),
            Table::Alias => self.alias(row).map(|a| a.0.clone()),
            Table::Member(a) => self.alias(a)?.1.get(row)?.as_str().map(str::to_owned),
            Table::Chain => {
                let chain = self.chains().get(row)?;
                match column {
                    0 => Some(chain.arg(0)),
                    1 => Some(self.chain_nets(row).len().to_string()),
                    2 => Some(self.class_of_chain(&chain.arg(0)).to_owned()),
                    3 => Some(chain.get("net_class").map_or(String::new(), |n| n.arg(0))),
                    _ => chain.get("color").map(|c| {
                        let [r, g, b, a] = [0, 1, 2, 3].map(|i| c.num(i).unwrap_or(if i == 3 { 1. } else { 0. }));
                        if a >= 1. { format!("rgb({r}, {g}, {b})") } else { format!("rgba({r}, {g}, {b}, {a:.3})") }
                    }),
                }
            }
            _ => {
                let class = self.chain_classes().get(row)?;
                Some(if column == 0 { class.clone() } else { self.chains().iter().filter(|c| self.class_of_chain(&c.arg(0)) == class).count().to_string() })
            }
        }
    }
    pub(super) fn sheet_open(&self, Cell(table, row, column): Cell) -> Option<bool> {
        Some(match table {
            Table::PinMap => column <= row,
            Table::Chain | Table::ChainClass => column != 1,
            Table::Alias | Table::Member(_) => true,
            Table::BomPreset | Table::BomFormat => false,
            Table::Wire => column > 0 || !self.is_default(row),
            _ => return None,
        })
    }
    pub(super) fn set_in_sheets(&mut self, Cell(table, row, column): Cell, value: &str) -> Result<(), String> {
        match table {
            Table::PinMap => {
                let hit = PINS[0].kind;
                let Choice(all) = hit else { return Err("Unknown setting".into()) };
                let new = all.iter().position(|c| *c == value).ok_or("Unknown setting")?;
                let map: Vec<Vec<usize>> = (0..12).map(|a| (0..12).map(|b| if (a, b) == (row, column) || (b, a) == (row, column) { new } else { self.hit(a, b) }).collect()).collect();
                *self.place(PIN_MAP, json!([])) = json!(map);
            }
            Table::Alias => {
                let all = self.place(ALIASES, json!({})).as_object_mut().ok_or("The project has no aliases")?;
                if all.keys().enumerate().any(|(r, n)| r != row && n == value) {
                    return Err(format!("There already is a bus alias \"{value}\""));
                }
                // In its old place.
                *all = std::mem::take(all).into_iter().enumerate().map(|(r, (n, m))| (if r == row { value.to_owned() } else { n }, m)).collect();
            }
            Table::Member(a) => *self.members_mut(a)?.get_mut(row).ok_or("There is no such member")? = json!(value),
            Table::Chain => {
                let was = self.chains().get(row).ok_or("There is no such net chain")?.arg(0);
                if column == 0 {
                    if let Some(fault) = chain_name_fault(value) {
                        return Err(fault.into());
                    }
                    if self.chains().iter().enumerate().any(|(r, c)| r != row && c.arg(0) == value) {
                        return Err(format!("There already is a net chain \"{value}\""));
                    }
                    follow_chain(&mut self.project, &was, Some(value));
                }
                if column == 2 {
                    match value {
                        "" => follow_chain(&mut self.project, &was, None),
                        class => self.place(CHAIN_CLASSES, json!({}))[was] = json!(class),
                    }
                    self.list_chain_classes();
                    return Ok(());
                }
                let class = if column == 3 && !value.is_empty() { self.class_named(value)? } else { String::new() };
                let color = if column == 4 && !value.is_empty() {
                    let [r, g, b, a] = color_of(value).ok_or_else(|| format!("\"{value}\" is not a color. Write it as #FF8000 or rgb(255, 128, 0)"))?;
                    let of = |c: f32| atom(&((c * 255.).round() as u8).to_string());
                    Some(list("color", [of(r), of(g), of(b), sexpr::num((a as f64 * 1e3).round() / 1e3)]))
                } else {
                    None
                };
                let chain = &mut self.sheets.as_mut().ok_or("No schematic is open")?.chains[row];
                let (key, new) = match column {
                    0 => {
                        chain.items_mut()[1] = quote(value);
                        return Ok(());
                    }
                    3 => ("net_class", (!class.is_empty()).then(|| list("net_class", [quote(&class)]))),
                    _ => ("color", color),
                };
                match new {
                    Some(new) => chain.set(new),
                    None => chain.items_mut().retain(|n| n.key() != key),
                }
            }
            _ => {
                if self.chain_classes().iter().enumerate().any(|(r, c)| r != row && c == value) {
                    return Err(format!("There already is a chain class \"{value}\""));
                }
                let slot = self.sheets.as_mut().and_then(|s| s.classes.get_mut(row)).ok_or("There is no such chain class")?;
                let was = std::mem::replace(slot, value.to_owned());
                for class in self.project.pointer_mut(CHAIN_CLASSES).and_then(Value::as_object_mut).into_iter().flat_map(|m| m.values_mut()).filter(|c| **c == was) {
                    *class = json!(value);
                }
            }
        }
        Ok(())
    }
    pub(super) fn add_in_sheets(&mut self, table: Table) -> Result<(), String> {
        let row = self.sheet_rows(table);
        let free = |start: &str, taken: &dyn Fn(&str) -> bool| (1..).map(|n| if n == 1 { start.to_owned() } else { format!("{start} {n}") }).find(|n| !taken(n)).expect("endless");
        match table {
            Table::Alias => {
                let name = free("New alias", &|n| (0..row).any(|r| self.alias(r).is_some_and(|a| a.0 == n)));
                self.place(ALIASES, json!({}))[name] = json!([]);
                self.chosen[2] = row;
            }
            Table::Member(a) => self.members_mut(a)?.push(json!("")),
            Table::ChainClass => {
                let name = free("New class", &|n| self.chain_classes().iter().any(|c| c == n));
                self.sheets.as_mut().ok_or("No schematic is open")?.classes.push(name);
            }
            _ => return Err("Net chains are made in the schematic, with Create Net Chain".into()),
        }
        self.begin(Cell(table, row, 0));
        Ok(())
    }
    pub(super) fn remove_in_sheets(&mut self, table: Table, row: usize) -> Result<(), String> {
        match table {
            Table::Alias => {
                let name = self.alias(row).ok_or("There is no such alias")?.0.clone();
                self.place(ALIASES, json!({})).as_object_mut().and_then(|m| m.shift_remove(&name));
            }
            Table::Member(a) => {
                let all = self.members_mut(a)?;
                if row < all.len() {
                    all.remove(row);
                }
            }
            Table::Chain => {
                let sheets = self.sheets.as_mut().filter(|s| row < s.chains.len()).ok_or("There is no such net chain")?;
                let gone = sheets.chains.remove(row).arg(0);
                follow_chain(&mut self.project, &gone, None);
            }
            Table::ChainClass => {
                let sheets = self.sheets.as_mut().filter(|s| row < s.classes.len()).ok_or("There is no such chain class")?;
                let gone = sheets.classes.remove(row);
                if let Some(all) = self.project.pointer_mut(CHAIN_CLASSES).and_then(Value::as_object_mut) {
                    all.retain(|_, c| *c != gone);
                }
            }
            _ => return Ok(()),
        }
        Ok(())
    }

    /// The way that units of symbols are told apart.
    pub(super) fn notation(&self) -> String {
        let of = |key: &str, usual: u32| self.project.pointer(&format!("/schematic/{key}")).and_then(Value::as_u64).map_or(usual, |v| v as u32);
        let now = (of("subpart_id_separator", 0), of("subpart_first_id", 65));
        // KiCad does not have 1 without a sign, for U11 would be two things.
        NOTATIONS.iter().find(|n| (n.1, n.2) == now).map_or("A", |n| n.0).to_owned()
    }
    pub(super) fn set_notation(&mut self, value: &str) -> Result<(), String> {
        let new = NOTATIONS.iter().find(|n| n.0 == value).ok_or("Unknown notation")?;
        *self.place("/schematic/subpart_id_separator", json!(0)) = json!(new.1);
        *self.place("/schematic/subpart_first_id", json!(0)) = json!(new.2);
        Ok(())
    }
    pub(super) fn is_compared(key: &str) -> bool {
        COMPARED.contains(&key)
    }
    /// A template has a name of its own that is not one of the fields every symbol has.
    pub(super) fn check_field_name(&self, row: usize, value: &str) -> Result<(), String> {
        if let Some(own) = MANDATORY.iter().find(|m| m.eq_ignore_ascii_case(value)) {
            return Err(format!("Every symbol has a field {own} already"));
        }
        if self.entries(Table::FieldName).iter().enumerate().any(|(r, f)| r != row && f["name"] == value) {
            return Err(format!("There already is a template \"{value}\""));
        }
        Ok(())
    }
    /// What KiCad would not take.
    pub(super) fn wrong_in_sheets(&self) -> Option<(Tab, String)> {
        for a in 0..self.sheet_rows(Table::Alias) {
            if (0..self.sheet_rows(Table::Member(a))).any(|m| self.sheet_raw(Cell(Table::Member(a), m, 0)).is_none_or(|n| n.is_empty())) {
                return Some((Tab::Aliases, format!("A member of the bus alias {} has no name", self.alias(a)?.0)));
            }
        }
        None
    }
    /// Without aliases of its own an older project takes those of its sheets, so one that has none left says
    /// that it is a newer one.
    pub(super) fn settle_aliases(&mut self) -> Result<(), String> {
        let old = self.sheets.as_ref().is_some_and(|s| s.old_aliases);
        if !old || self.sheet_rows(Table::Alias) > 0 {
            return Ok(());
        }
        let version = self.project.pointer("/meta/version").and_then(Value::as_i64);
        let presets = self.project.pointer("/board/layer_presets").and_then(Value::as_array).is_some_and(|p| !p.is_empty());
        match version {
            Some(1 | 2) if presets => Err("KiCad 8 wrote this project. Save it once in KiCad 10, then remove its last bus alias here".into()),
            Some(1..4) => {
                self.project["meta"]["version"] = json!(4);
                Ok(())
            }
            _ => Ok(()),
        }
    }
    /// Puts the net chains into the root sheet.
    pub(super) fn save_chains(&mut self, doc: Option<&mut Document>) -> Result<(), String> {
        let Some(sheets) = self.sheets.as_mut().filter(|s| s.chains != s.chains_was) else { return Ok(()) };
        let doc = doc.ok_or("The root sheet is not open")?;
        let now = sexpr::parse(&doc.text()?).map_err(|e| e.message.to_owned())?;
        if chains_in(&now) != sheets.chains_was {
            return Err("The net chains were changed meanwhile. Close this and open it again".into());
        }
        doc.put_sections("Edit net chains", &[list("net_chains", sheets.chains.clone())])?;
        sheets.chains_was = sheets.chains.clone();
        Ok(())
    }

    /// Settings from another project, as in KiCad's page.
    pub(super) fn take_project(&mut self, path: &Path, parts: &[bool]) -> Result<(), String> {
        if !parts.contains(&true) {
            return Err("Choose what to import first".into());
        }
        let own = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
        if own(path) == own(&self.project_file.path) {
            return Err("This is the project that is open. Choose another one".into());
        }
        let mut from = Source::open(path.to_owned())?.json()?;
        if from.as_object().is_none_or(|p| p.is_empty()) {
            return Err(format!("{} has no settings", name(path)));
        }
        part_margins(&mut from);
        if from.pointer(FIELD_NAMES).is_some_and(Value::is_string) {
            from["schematic"]["drawing"]["field_names"] = Value::Array(field_names(from.pointer(FIELD_NAMES)));
        }
        let looks: Vec<String> = FORMATTING.iter().map(|c| if c.key.starts_with('/') { c.key.to_owned() } else { format!("/schematic/drawing/{}", c.key) }).collect();
        let looks: Vec<&str> = looks.iter().map(String::as_str).collect();
        let numbers = [
            "/schematic/annotation",
            "/schematic/annotate_start_num",
            "/schematic/reuse_designators",
            "/schematic/subpart_first_id",
            "/schematic/subpart_id_separator",
        ];
        let lists: [&[&str]; 11] = [
            &looks,
            &numbers,
            &[FIELD_NAMES],
            &["/schematic/bom_presets"],
            &["/schematic/bom_fmt_presets"],
            &["/schematic/compare_symbols"],
            &["/erc/rule_severities"],
            &[PIN_MAP],
            &["/net_settings/classes", "/net_settings/netclass_patterns"],
            &[ALIASES],
            &["/text_variables"],
        ];
        for (_, keys) in lists.iter().zip(parts).filter(|(_, on)| **on).map(|(k, on)| (on, k)) {
            keys.iter().for_each(|k| self.copy_at(&from, k));
        }
        self.name_checks();
        self.chosen = [0; 4];
        Ok(())
    }
}
