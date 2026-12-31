//! The EM Simulator (openEMS): KiCad's window of the same name, in a pane beside the board. The engine
//! makes the model and solves it; this keeps the setup in the board's `.kicad_ems` and follows the run.
use super::*;
use super::em_plot::{Chart, Curves, Shown, bands, copper_name};
use crate::editors::board_setup::{Clip, TextBox};
use crate::engine::ems::{self as engine, Model, Port, Question, Run, Step};
use crate::nng::{events::{Frame, Teller}, progress::Stop};
use gpui::{FocusHandle, Focusable, ShapedLine};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub(super) const TITLE: &str = "EM Simulator (openEMS)";
pub(super) const BACKENDS: [&str; 4] = ["CPU (Single-thread)", "CPU (Multi-thread)", "GPU Accelerated (OpenCL)", "External openEMS CLI"];
pub(super) const SCOPES: [&str; 3] = ["Full Board", "Selected Items", "Selected Nets"];
pub(super) const SIGNALS: [&str; 8] = ["S11", "S21", "S12", "S22", "|Z11|", "V1(t)", "V2(t)", "∠S11 / ∠S21"];
const NO_PORTS: &str = "No EM ports are defined. Select copper traces/pads or click Auto Ports first.";
const EXTERNAL: i64 = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Side { Setup, Signals, Stackup }
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Page { S, Impedance, Time, Map, Xml }

/// What can be typed in the two forms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Field {
    Threads, Start, Stop, Points, Cell, Ratio, Padding, End, Steps,
    Name, X, Y, Width, Length, Ohm,
}
impl Field {
    /// The name in the file, what it is called, its unit, and KiCad's range for it.
    pub fn about(self) -> (&'static str, &'static str, &'static str, f64, f64) {
        match self {
            Self::Threads => ("cpu_threads", "CPU threads (0 = Auto)", "", 0., 128.),
            Self::Start => ("f_start_ghz", "Start frequency", "GHz", 0., 200.),
            Self::Stop => ("f_stop_ghz", "Stop frequency", "GHz", 0.1, 300.),
            Self::Points => ("freq_points", "Frequency points", "", 11., 2001.),
            Self::Cell => ("custom_cell_mm", "Custom cell size", "mm", 0.02, 10.),
            Self::Ratio => ("graded_mesh_ratio", "Graded mesh ratio", "", 1.1, 2.5),
            Self::Padding => ("airbox_padding_mm", "Airbox padding", "mm", 0.5, 50.),
            Self::End => ("end_criteria_db", "End criteria", "dB", -100., -10.),
            Self::Steps => ("max_timesteps", "Max timesteps", "", 200., 200000.),
            Self::Name => ("name", "Port name", "", 0., 0.),
            Self::X => ("x_mm", "X position", "mm", -2000., 2000.),
            Self::Y => ("y_mm", "Y position", "mm", -2000., 2000.),
            Self::Width => ("width_mm", "Width", "mm", 0.1, 50.),
            Self::Length => ("length_mm", "Length", "mm", 0.1, 50.),
            Self::Ohm => ("impedance_ohm", "Reference impedance", "Ω", 1., 1000.),
        }
    }
    pub fn is_length(self) -> bool {
        matches!(self, Self::Cell | Self::Padding | Self::X | Self::Y | Self::Width | Self::Length)
    }
    pub fn unit_label(self, unit: LengthUnit) -> &'static str {
        if self.is_length() {
            match unit {
                LengthUnit::Mm => "mm",
                LengthUnit::Mil => "mil",
                LengthUnit::In => "in",
            }
        } else {
            self.about().2
        }
    }
    fn whole(self) -> bool {
        matches!(self, Self::Threads | Self::Points | Self::Steps)
    }
    fn check_mm_bounds(self, mm: f64, unit: LengthUnit) -> Result<i64, String> {
        let (_, name, _, least, most) = self.about();
        let wrong = || {
            format!(
                "{name} is a length from {} to {}",
                tool_options::shown(least, unit),
                tool_options::shown(most, unit)
            )
        };
        if !mm.is_finite() || mm < least - 1.0 || mm > most + 1.0 {
            return Err(wrong());
        }
        let nm = (mm * 1_000_000.0).round() as i64;
        let least_nm = (least * 1_000_000.0).round() as i64;
        let most_nm = (most * 1_000_000.0).round() as i64;
        if !(least_nm..=most_nm).contains(&nm) {
            return Err(wrong());
        }
        Ok(nm)
    }
    /// The number in `text`, or what is wrong with it.
    fn read_in(self, text: &str, unit: LengthUnit) -> Result<Value, String> {
        if self.is_length() {
            let (_, name, _, least, most) = self.about();
            let wrong = || {
                format!(
                    "{name} is a length from {} to {}",
                    tool_options::shown(least, unit),
                    tool_options::shown(most, unit)
                )
            };
            let mm = crate::engine::length_in(text.trim(), unit).map_err(|_| wrong())?;
            let nm = self.check_mm_bounds(mm, unit)?;
            return Ok(json!(nm as f64 / 1_000_000.0));
        }
        let (_, name, u, least, most) = self.about();
        let wrong = || format!("{name} is a number from {least} to {most} {u}").trim_end().to_owned();
        let n: f64 = text.trim().replace(',', ".").parse().map_err(|_| wrong())?;
        if !(least..=most).contains(&n) || self.whole() && n.fract() != 0. { return Err(wrong()) }
        Ok(if self.whole() { json!(n as i64) } else { json!(n) })
    }
}

fn fmt_length_num(mm: f64, unit: LengthUnit) -> String {
    match unit {
        LengthUnit::Mm => {
            let v = (mm * 1e6).round() / 1e6;
            format!("{v}")
        }
        LengthUnit::Mil => {
            let s = tool_options::shown(mm, unit);
            s.strip_suffix(" mil").unwrap_or(&s).to_owned()
        }
        LengthUnit::In => {
            let s = tool_options::shown(mm, unit);
            s.strip_suffix(" in").unwrap_or(&s).to_owned()
        }
    }
}
pub(super) const SOLVER_FIELDS: [Field; 9] = [Field::Threads, Field::Start, Field::Stop, Field::Points, Field::Cell, Field::Ratio, Field::Padding, Field::End, Field::Steps];
pub(super) const PORT_FIELDS: [Field; 6] = [Field::Name, Field::X, Field::Y, Field::Width, Field::Length, Field::Ohm];

pub(super) enum About {
    /// The settings as they are chosen so far, and whether they become those of the program.
    Solver { solver: Value, global: bool },
    /// Which port it is, none for a new one.
    Port { at: Option<usize>, port: Port },
}
/// An open form.
pub(super) struct Form {
    pub about: About,
    pub unit: LengthUnit,
    pub texts: Vec<(Field, String)>,
    initial: Vec<(Field, String, f64)>,
    pub active: Option<Field>,
    pub edit: TextBox,
    pub drawn: Rc<std::cell::RefCell<Option<(Point<Pixels>, ShapedLine)>>>,
    pub note: String,
    checking: bool,
}
impl Form {
    fn new(about: About, unit: LengthUnit) -> Self {
        let shown_field = |f: Field, v: f64| {
            if f.is_length() {
                fmt_length_num(v, unit)
            } else {
                let v = (v * 1e6).round() / 1e6;
                format!("{v}")
            }
        };
        let mut initial = Vec::new();
        let texts: Vec<(Field, String)> = match &about {
            About::Solver { solver, .. } => SOLVER_FIELDS
                .iter()
                .map(|&f| {
                    let v = solver[f.about().0].as_f64().unwrap_or(0.);
                    let s = shown_field(f, v);
                    if f.is_length() {
                        initial.push((f, s.clone(), v));
                    }
                    (f, s)
                })
                .collect(),
            About::Port { port: p, .. } => [p.x, p.y, p.width, p.length, p.ohm]
                .into_iter()
                .zip(&PORT_FIELDS[1..])
                .map(|(v, &f)| {
                    let s = shown_field(f, v);
                    if f.is_length() {
                        initial.push((f, s.clone(), v));
                    }
                    (f, s)
                })
                .chain([(Field::Name, p.name.clone())])
                .collect(),
        };
        let mut new = Self {
            about,
            unit,
            texts,
            initial,
            active: None,
            edit: TextBox::default(),
            drawn: Rc::default(),
            note: String::new(),
            checking: false,
        };
        if matches!(new.about, About::Port { .. }) { new.open(Field::Name) }
        new
    }
    fn read_field(&self, f: Field) -> Result<Value, String> {
        let text = self.text(f);
        if f.is_length()
            && let Some((_, init_text, orig_mm)) = self.initial.iter().find(|(ff, _, _)| *ff == f)
            && text.trim() == init_text.trim()
        {
            f.check_mm_bounds(*orig_mm, self.unit)?;
            return Ok(json!(*orig_mm));
        }
        f.read_in(text, self.unit)
    }
    pub fn text(&self, field: Field) -> &str {
        self.texts.iter().find(|t| t.0 == field).map_or("", |t| &t.1)
    }
    pub fn open(&mut self, field: Field) {
        self.edit = TextBox::line(self.text(field).to_owned());
        self.active = Some(field);
        *self.drawn.borrow_mut() = None;
    }
    fn store(&mut self) {
        let Some(field) = self.active else { return };
        if let Some(t) = self.texts.iter_mut().find(|t| t.0 == field) { t.1.clone_from(&self.edit.text) }
        self.note.clear();
    }
    fn step(&mut self, back: bool) {
        let all: &[Field] = if matches!(self.about, About::Port { .. }) { &PORT_FIELDS } else { &SOLVER_FIELDS };
        let at = all.iter().position(|f| Some(*f) == self.active);
        let n = all.len();
        self.open(all[at.map_or(0, |i| (i + if back { n - 1 } else { 1 }) % n)]);
    }
    /// The settings with what was typed.
    fn solver(&self) -> Result<Value, String> {
        let About::Solver { solver, .. } = &self.about else { return Err("No settings".into()) };
        let mut solver = solver.clone();
        for f in SOLVER_FIELDS { solver[f.about().0] = self.read_field(f)? }
        Ok(solver)
    }
    fn port(&self) -> Result<(Option<usize>, Port), String> {
        let About::Port { at, port } = &self.about else { return Err("No port".into()) };
        let n = |f: Field| self.read_field(f).map(|v| v.as_f64().unwrap_or(0.));
        let name = self.text(Field::Name).trim();
        if name.is_empty() { return Err("The port needs a name".into()) }
        if port.signal == port.reference { return Err("The signal and the reference are on one layer".into()) }
        Ok((*at, Port { name: name.into(), x: n(Field::X)?, y: n(Field::Y)?, width: n(Field::Width)?, length: n(Field::Length)?, ohm: n(Field::Ohm)?, ..port.clone() }))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Command {
    Run,
    Stop,
    /// Takes what is chosen in the editor.
    Sync,
    AutoPorts,
    Settings,
    AddPort,
    EditPort(usize),
    RemovePort,
    Pick(usize),
    Scope(usize),
    Backend(i64),
    ExportXml,
    ExportTouchstone,
    Load,
    Save,
    CopyXml,
    Side(Side),
    Page(Page),
    Signal(usize),
    Show(fn(&mut Shown) -> &mut bool),
    SidePanel,
    Console,
    /// A choice in the settings, by its name in the file.
    Choose(&'static str, i64),
    Tick(&'static str),
    Global,
    Layer(bool, i64),
    Kind(bool),
    Active,
    Accept,
    Cancel,
}

/// How far the run is, told by its worker.
#[derive(Clone, Copy, Default)]
struct Reached { step: Step, speed: f64 }
struct Running { stop: Stop, reached: Arc<Mutex<Reached>> }

/// One simulator, for one board.
pub(crate) struct EmSim {
    pub(super) theme: Theme,
    pub(super) focus: FocusHandle,
    board: PathBuf,
    /// The pane it was last opened from, whose selection it takes and which speaks for it to the hosts.
    pub(super) pane: WeakEntity<KicadBloodPane>,
    /// The one that holds all panes, for when that one is closed.
    main: WeakEntity<KicadBloodPane>,
    events: Teller,
    /// The file beside the board, or nothing when it cannot be read.
    pub(super) setup: Option<Value>,
    /// What was chosen when it was last asked for.
    chosen: Vec<String>,
    pub(super) model: Option<Arc<Model>>,
    pub(super) result: Option<Arc<Run>>,
    pub(super) curves: Arc<Curves>,
    pub(super) bands: Arc<Vec<(usize, usize, usize, u32)>>,
    /// Which model is awaited.
    asked: u64,
    pub(super) reading: bool,
    run_next: bool,
    /// A change goes to the file with the next model that the engine makes of it.
    save_next: bool,
    running: Option<Running>,
    /// The setup could not be written, or was loaded from another file.
    unsaved: bool,
    /// It has a scope or a selection that is not in the file yet, as KiCad writes those with the next run.
    ahead: bool,
    /// The file as it was before a host asked for other settings.
    before: Value,
    pub(super) side: Side,
    pub(super) page: Page,
    pub(super) signals: [bool; 8],
    pub(super) shown: Shown,
    pub(super) side_open: bool,
    pub(super) console_open: bool,
    pub(super) picked: Option<usize>,
    pub(super) log: Vec<String>,
    pub(super) status: String,
    pub(super) wrong: bool,
    pub(super) form: Option<Form>,
    /// Where the pointer is across the curves, and on which of them.
    pub(super) cursor: Option<(Chart, f32)>,
    pub(super) scrolls: [ScrollHandle; 4],
}

/// The file with a board's setup.
fn sidecar(board: &Path) -> PathBuf {
    board.with_extension("kicad_ems")
}
/// The setup beside a board, which is empty as long as there is no file.
fn read_setup(path: &Path) -> Result<Value, String> {
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        text => parse_setup(path, text),
    }
}
/// A setup file that was asked for, so there has to be one.
fn chosen_setup(path: &Path) -> Result<Value, String> {
    parse_setup(path, std::fs::read_to_string(path))
}
fn parse_setup(path: &Path, text: std::io::Result<String>) -> Result<Value, String> {
    let text = text.map_err(|e| format!("{}: {e}", path.display()))?;
    let setup: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if setup.is_object() { Ok(setup) } else { Err(format!("{} is not an EM setup", path.display())) }
}
/// Replaces a file in one step.
fn write(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let run = || -> std::io::Result<()> {
        let to = staged::real(path)?;
        let mut new = tempfile::Builder::new().prefix(".kb-ems-").tempfile_in(to.parent().unwrap_or(Path::new(".")))?;
        new.write_all(text.as_bytes())?;
        #[cfg(unix)]
        {
            // As a new file has it, or as the one had that is replaced.
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&to).map_or(0o644, |m| m.permissions().mode() & 0o7777);
            new.as_file().set_permissions(std::fs::Permissions::from_mode(mode))?;
        }
        staged::put(&new.into_temp_path(), &to)
    };
    run().map_err(|e| format!("{}: {e}", path.display()))
}
/// A port as the file has it.
fn filed(p: &Port, id: usize) -> Value {
    json!({
        "active": p.active, "id": id, "impedance_ohm": p.ohm, "length_mm": p.length, "name": p.name, "net_name": p.net,
        "reference_layer": p.reference, "signal_layer": p.signal, "source_uuid": p.uuid, "type": i64::from(p.microstrip),
        "width_mm": p.width, "x_mm": p.x, "y_mm": p.y,
    })
}
/// Takes `solver` into the program's own settings at `path`, which are KiCad's.
fn remember(path: &Path, solver: &Value) -> Result<(), String> {
    if path.as_os_str().is_empty() { return Err("KiCad's settings folder was not found".into()) }
    let mut all: Value = match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    if !all.is_object() { return Err(format!("{} has no settings", path.display())) }
    if !all["openems"].is_object() { all["openems"] = json!({}) }
    for (key, value) in solver.as_object().into_iter().flatten() {
        // The form does not show this one.
        if key != "openems_binary_path" { all["openems"][key] = value.clone() }
    }
    if let Some(folder) = path.parent() { std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))? }
    write(path, &format!("{all:#}\n"))
}
/// What a host can set, where the file has it otherwise than before.
fn take_over(setup: &mut Value, before: &Value, after: &Value) {
    let ports = |v: &Value| v["ports"].as_array().cloned().unwrap_or_default();
    if ports(before) != ports(after) { setup["ports"] = json!(ports(after)) }
    for key in ["solver", "use_global_solver_settings"] {
        if before[key] != after[key] { setup[key] = after[key].clone() }
    }
}
/// What to ask for a run: the external program is not started from here, as its path comes with the
/// project. What takes its place is the engine's own solver, if the settings allow another one.
fn runnable(mut q: Question, solver: &Value) -> Result<(Question, bool), String> {
    if solver["backend"].as_i64() != Some(EXTERNAL) { return Ok((q, false)) }
    if solver["gpu_auto_fallback"] == false {
        return Err("The external openEMS program is not run from here. Choose another backend, or allow the fall back to the CPU.".into());
    }
    let mut setup: Value = serde_json::from_str(&q.setup).map_err(|e| e.to_string())?;
    setup["use_global_solver_settings"] = json!(false);
    setup["solver"] = solver.clone();
    setup["solver"]["backend"] = json!(1);
    q.setup = setup.to_string();
    Ok((q, true))
}
/// What did the work, in KiCad's words.
pub(super) fn device(run: &Run, model: Option<&Model>) -> String {
    if run.on_card {
        let at = model.and_then(|m| m.solver["gpu_device_index"].as_u64()).unwrap_or(0) as usize;
        return model.and_then(|m| m.cards.get(at.min(m.cards.len().saturating_sub(1)))).map_or("GPU".into(), engine::Card::label);
    }
    format!("Host CPU ({} thread{})", run.threads, if run.threads == 1 { "" } else { "s" })
}

impl EmSim {
    fn new(board: PathBuf, [pane, main]: [WeakEntity<KicadBloodPane>; 2], events: Teller, theme: Theme, cx: &mut Context<Self>) -> Self {
        let (setup, log) = match read_setup(&sidecar(&board)) {
            Ok(setup) => (Some(setup), vec!["Ready.".to_owned()]),
            Err(e) => (None, vec![format!("ERROR: {e}")]),
        };
        let wrong = setup.is_none();
        Self {
            theme, focus: cx.focus_handle(), board, pane, main, events, setup, chosen: vec![], model: None, result: None, curves: Arc::default(), bands: Arc::default(),
            asked: 0, reading: false, run_next: false, save_next: false, running: None, unsaved: false, ahead: false, before: Value::Null,
            side: Side::Setup, page: Page::S, signals: [true, true, false, false, true, true, true, true], shown: Shown::default(), side_open: true, console_open: true,
            picked: None, status: log[0].clone(), log, wrong, form: None, cursor: None, scrolls: Default::default(),
        }
    }
    pub fn path(&self) -> PathBuf {
        sidecar(&self.board)
    }
    /// Whether there is something here that the file does not have, though it may be about to.
    pub fn unsaved(&self) -> bool {
        self.unsaved || self.save_next
    }
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }
    /// 0 to 1, and what the line below says.
    pub(super) fn progress(&self) -> (f32, String) {
        let Some(run) = &self.running else { return (if self.result.is_some() && !self.wrong { 1. } else { 0. }, self.status.clone()) };
        if run.stop.asked() { return (0., "Stopping...".into()) }
        let Reached { step, speed } = *run.reached.lock().unwrap_or_else(|e| e.into_inner());
        if step.of == 0 { return (0., "Running FDTD...".into()) }
        (step.done as f32 / step.of as f32, told(step, speed))
    }
    pub(super) fn solver(&self) -> &Value {
        self.model.as_ref().map_or(&Value::Null, |m| &m.solver)
    }
    pub(super) fn scope(&self) -> usize {
        self.setup.as_ref().and_then(|s| s["scope"].as_u64()).unwrap_or(0).min(2) as usize
    }
    fn say(&mut self, text: impl Into<String>, wrong: bool) {
        let text = text.into();
        self.log.push(if wrong { format!("ERROR: {text}") } else { text.clone() });
        if self.log.len() > 500 { self.log.drain(..100); }
        self.scrolls[3].scroll_to_bottom();
        (self.status, self.wrong) = (text, wrong);
    }
    fn frame(shown: bool) -> Frame {
        Frame { kind: 9, document: String::new(), title: TITLE.into(), modified: false, shown, ..Default::default() }
    }

    /// Reads the board as it is in the editor, saved or not. With `chosen` also what is selected there.
    fn sync(&mut self, chosen: bool, cx: &mut Context<Self>) {
        cx.notify();
        if self.is_running() { return }
        // An answer still on its way is about an older setup, also when nothing new can be asked below.
        self.asked += 1;
        self.reading = false;
        let board = self.board.clone();
        let pane = self.pane.upgrade().or_else(|| self.main.upgrade());
        let found = pane.map_or_else(|| Err("The editor is closed".into()), |p| p.update(cx, |p, cx| p.em_board(&board, chosen, cx)));
        let text = match found {
            Ok((text, picked)) => {
                if let (Some((ids, nets)), Some(setup)) = (picked, self.setup.as_mut()) {
                    setup["selected_item_uuids"] = json!(ids);
                    setup["selected_net_names"] = json!(nets);
                    self.chosen = ids;
                    self.ahead = true;
                }
                text
            }
            Err(e) => {
                self.run_next = false;
                return self.say(e, true);
            }
        };
        let Some(setup) = &self.setup else {
            self.run_next = false;
            return self.say(format!("{} cannot be read. Load another setup.", self.path().display()), true);
        };
        self.reading = true;
        let q = Question { board: text, path: self.board.display().to_string(), setup: setup.to_string(), chosen: self.chosen.clone() };
        let asked = self.asked;
        let work = cx.background_executor().spawn(async move { let made = engine::model(&q); (q, made) });
        cx.spawn(async move |this, cx| {
            let (q, made) = work.await;
            let _ = this.update(cx, |this, cx| if this.asked == asked { this.modelled(q, made, cx) });
        }).detach();
    }
    fn modelled(&mut self, q: Question, made: Result<Model, String>, cx: &mut Context<Self>) {
        cx.notify();
        self.reading = false;
        let run = std::mem::take(&mut self.run_next);
        let mut model = match made {
            Ok(model) => model,
            Err(e) => return self.say(e, true),
        };
        // The engine's form of the setup has every setting in it.
        if let Ok(setup) = serde_json::from_str::<Value>(&model.setup) { self.setup = Some(setup) }
        if self.save_next { self.store() }
        let error = std::mem::take(&mut model.error);
        self.picked = self.picked.filter(|i| *i < model.ports.len());
        let (none, wrong) = (model.ports.is_empty(), model.wrong.clone());
        let solver = model.solver.clone();
        self.model = Some(Arc::new(model));
        if !error.is_empty() { return self.say(error, true) }
        if !self.unsaved && self.wrong { (self.status, self.wrong) = ("Ready.".into(), false) }
        if !run { return }
        if none { return self.say(NO_PORTS, true) }
        if !wrong.is_empty() { return self.say(wrong, true) }
        match runnable(q, &solver) {
            Ok((q, instead)) => {
                self.log.clear();
                if instead { self.log.push("The external openEMS program is not run from here: the built-in solver on the CPU takes its place.".into()) }
                self.start(q, cx);
            }
            Err(e) => self.say(e, true),
        }
    }
    fn start(&mut self, q: Question, cx: &mut Context<Self>) {
        let job = self.events.job(Some(Self::frame(true)), TITLE, true);
        let reached = Arc::new(Mutex::new(Reached::default()));
        let cells = self.model.as_ref().map_or(0, |m| m.xs.len() * m.ys.len() * m.layers_z);
        self.running = Some(Running { stop: job.stop(), reached: reached.clone() });
        self.bands = Arc::default();
        self.wrong = false;
        self.log.push(format!("Mesh: {cells} cells"));
        let work = cx.background_executor().spawn(async move {
            let began = Instant::now();
            let stop = job.stop();
            let done = engine::run(&q, || stop.asked(), |step| {
                let speed = cells as f64 * step.done as f64 / (began.elapsed().as_secs_f64() * 1e6).max(1e-9);
                *reached.lock().unwrap_or_else(|e| e.into_inner()) = Reached { step, speed };
                job.update(step.done as f64 / step.of.max(1) as f64, &told(step, speed));
            });
            // One that was stopped at the very end is not shown.
            if job.keep() { done } else { Err("Simulation cancelled by user.".into()) }
        });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let _ = this.update(cx, |this, cx| this.finished(done, cx));
        }).detach();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            if !this.update(cx, |this, cx| { cx.notify(); this.is_running() }).unwrap_or(false) { break }
        }).detach();
    }
    fn finished(&mut self, done: Result<Run, String>, cx: &mut Context<Self>) {
        cx.notify();
        self.running = None;
        let run = match done {
            Ok(run) => run,
            Err(e) => return self.say(e, true),
        };
        let who = device(&run, self.model.as_deref());
        if run.fallback { self.log.push("WARNING: The chosen backend was not available; the CPU was used.".into()) }
        self.log.push(format!("Compute Backend: {} — {who}", backend(&run)));
        self.log.push(format!("Completed {}-port sweep ({} total timesteps) in {:.2} ms ({:.2} MSamples/s) | Final Energy: {:.2} dB", run.ports, run.steps, run.ms, run.speed(), run.energy_db));
        let curves = Curves::of(&run);
        self.log.push(summary(&curves));
        self.curves = Arc::new(curves);
        let status = format!("Done: {:.1} ms | {:.1} MSamples/s | {who}", run.ms, run.speed());
        self.result = Some(Arc::new(run));
        self.color_field();
        self.say(status, false);
        self.store();
    }
    /// The field is cut into bands once, not each time it is drawn.
    fn color_field(&mut self) {
        self.bands = Arc::new(self.result.as_ref().map_or(vec![], |r| bands(&r.field, r.nx, r.ny, self.shown.log)));
    }
    /// Writes the setup beside the board.
    fn store(&mut self) {
        let Some(setup) = &self.setup else { return };
        let done = write(&self.path(), &format!("{setup:#}\n"));
        // What failed is tried again only when asked for, not with each look at the board.
        (self.unsaved, self.save_next) = (done.is_err(), false);
        self.ahead &= self.unsaved;
        if let Err(e) = done { self.say(e, true) }
    }
    pub fn save(&mut self) -> Result<(), String> {
        self.store();
        if self.unsaved { Err(self.status.clone()) } else { Ok(()) }
    }
    pub fn stop(&self) {
        if let Some(run) = &self.running { run.stop.ask() }
    }

    /// Changes the setup, and shows and saves what becomes of it.
    fn set_solver(&mut self, solver: Value, global: bool, cx: &mut Context<Self>) {
        if self.is_running() { return }
        // The next change starts from these, also before the board was read with them.
        if let Some(m) = self.model.as_mut() { Arc::make_mut(m).solver = solver.clone() }
        self.change(|s| { s["solver"] = solver; s["use_global_solver_settings"] = json!(global) }, cx);
    }
    fn change(&mut self, with: impl FnOnce(&mut Value), cx: &mut Context<Self>) {
        if self.is_running() { return }
        if let Some(setup) = self.setup.as_mut() {
            with(setup);
            self.save_next = true;
        }
        self.sync(false, cx);
    }
    /// The ports shown become the file's own once one of them is changed.
    fn set_ports(&mut self, ports: Vec<Port>, cx: &mut Context<Self>) {
        let ports: Vec<Value> = ports.iter().enumerate().map(|(i, p)| filed(p, i + 1)).collect();
        self.change(|s| s["ports"] = json!(ports), cx);
    }
    pub(super) fn ports(&self) -> &[Port] {
        self.model.as_ref().map_or(&[], |m| &m.ports)
    }
    /// The copper layers of the board, from the front.
    pub(super) fn coppers(&self) -> Vec<(i64, String)> {
        let named = self.model.iter().flat_map(|m| &m.sheets).filter(|s| s.copper);
        let all: Vec<_> = named.filter_map(|s| Some((super::em_plot::copper_number(&s.name)?, s.name.clone()))).collect();
        if all.is_empty() { vec![(0, copper_name(0)), (2, copper_name(2))] } else { all }
    }

    pub(super) fn unit(&self, cx: &App) -> LengthUnit {
        self.pane
            .upgrade()
            .or_else(|| self.main.upgrade())
            .map(|p| p.read(cx).ui.status_bar.unit())
            .unwrap_or(LengthUnit::Mm)
    }
    pub(super) fn command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        match command {
            Command::Run => if !self.is_running() && self.form.is_none() {
                self.run_next = true;
                (self.status, self.wrong) = ("Reading the board...".into(), false);
                self.sync(false, cx);
            },
            Command::Stop => {
                self.run_next = false;
                self.stop();
            }
            Command::Sync => self.sync(true, cx),
            Command::AutoPorts => {
                self.picked = None;
                self.change(|s| s["ports"] = json!([]), cx);
            }
            Command::Settings => if !self.is_running() && self.solver().is_object() {
                let global = self.setup.as_ref().is_some_and(|s| s["use_global_solver_settings"] == true);
                let unit = self.unit(cx);
                self.form = Some(Form::new(About::Solver { solver: self.solver().clone(), global }, unit));
                self.focus.focus(window);
            },
            Command::AddPort => if let Some(m) = self.model.clone().filter(|_| !self.is_running()) {
                let mid = |a: usize| m.area.get(a).zip(m.area.get(a + 2)).map_or(0., |(a, b)| (a + b) / 2.);
                let layers = self.coppers();
                let n = m.ports.len() + 1;
                let port = Port {
                    id: n as i64, name: format!("Port {n}"), x: mid(0), y: mid(1), width: 1., length: 1., signal: layers[0].0, reference: layers[layers.len() - 1].0,
                    ohm: 50., active: m.ports.is_empty(), ..Default::default()
                };
                let unit = self.unit(cx);
                self.form = Some(Form::new(About::Port { at: None, port }, unit));
                self.focus.focus(window);
            },
            Command::EditPort(i) => if let Some(port) = self.ports().get(i).cloned().filter(|_| !self.is_running()) {
                self.picked = Some(i);
                let unit = self.unit(cx);
                self.form = Some(Form::new(About::Port { at: Some(i), port }, unit));
                self.focus.focus(window);
            },
            Command::RemovePort => if let Some(i) = self.picked.take().filter(|_| !self.is_running()) {
                let mut ports = self.ports().to_vec();
                if i < ports.len() {
                    ports.remove(i);
                    self.set_ports(ports, cx);
                }
            },
            Command::Pick(i) => self.picked = Some(i),
            Command::Scope(n) => self.change(|s| s["scope"] = json!(n), cx),
            Command::Backend(n) => {
                let mut solver = self.solver().clone();
                if !solver.is_object() { return }
                solver["backend"] = json!(n);
                self.set_solver(solver, false, cx);
            }
            Command::ExportXml => match self.model.as_ref().filter(|m| !m.xml.is_empty()).map(|m| m.xml.clone()) {
                Some(xml) => self.export(xml, "simulation.xml".into(), "last_csxcad_xml_path", "Exported CSXCAD XML", cx),
                None => self.say("There is no model to export", true),
            },
            Command::ExportTouchstone => match self.result.as_ref().map(|r| (r.touchstone.clone(), r.ports)) {
                Some((text, n)) => self.export(text, format!("simulation.s{n}p"), "last_touchstone_path", "Exported Touchstone S-parameters", cx),
                None => self.say("Run the simulation first: there are no S-parameters to export", true),
            },
            Command::Load => self.load(cx),
            Command::Save => if self.setup.is_some() {
                self.store();
                if !self.unsaved { self.say(format!("Saved EM setup to {}", self.path().display()), false) }
            },
            Command::CopyXml => if let Some(m) = &self.model { cx.write_to_clipboard(ClipboardItem::new_string(m.xml.clone())) },
            Command::Side(side) => self.side = side,
            Command::Page(page) => (self.page, self.cursor) = (page, None),
            Command::Signal(i) => self.signals[i] = !self.signals[i],
            Command::Show(which) => {
                let on = which(&mut self.shown);
                *on = !*on;
                self.color_field();
            }
            Command::SidePanel => self.side_open = !self.side_open,
            Command::Console => self.console_open = !self.console_open,
            Command::Accept => self.accept(cx),
            Command::Cancel => self.form = None,
            Command::Choose(..) | Command::Tick(_) | Command::Global | Command::Layer(..) | Command::Kind(_) | Command::Active => {
                let Some(form) = self.form.as_mut() else { return };
                form.note.clear();
                match (&mut form.about, command) {
                    (About::Solver { solver, .. }, Command::Choose(key, n)) => solver[key] = json!(n),
                    (About::Solver { solver, .. }, Command::Tick(key)) => solver[key] = json!(solver[key] != true),
                    (About::Solver { global, .. }, Command::Global) => *global = !*global,
                    (About::Port { port, .. }, Command::Layer(true, n)) => port.signal = n,
                    (About::Port { port, .. }, Command::Layer(false, n)) => port.reference = n,
                    (About::Port { port, .. }, Command::Kind(strip)) => port.microstrip = strip,
                    (About::Port { port, .. }, Command::Active) => port.active = !port.active,
                    _ => {}
                }
            }
        }
    }
    fn accept(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_mut().filter(|f| !f.checking) else { return };
        if matches!(form.about, About::Port { .. }) {
            let (at, port) = match form.port() {
                Ok(read) => read,
                Err(e) => return form.note = e,
            };
            let mut ports = self.ports().to_vec();
            match at.and_then(|i| ports.get_mut(i)) {
                Some(old) => *old = port,
                None => ports.push(port),
            }
            self.form = None;
            return self.set_ports(ports, cx);
        }
        let solver = match form.solver() {
            Ok(solver) => solver,
            Err(e) => return form.note = e,
        };
        // The engine knows which settings do not go together.
        form.checking = true;
        let setup = json!({"use_global_solver_settings": false, "solver": solver}).to_string();
        let work = cx.background_executor().spawn(async move { engine::model(&Question { setup, ..Default::default() }) });
        cx.spawn(async move |this, cx| {
            let made = work.await;
            let _ = this.update(cx, |this, cx| {
                cx.notify();
                let Some(form) = this.form.as_mut().filter(|f| f.checking) else { return };
                form.checking = false;
                let (wrong, shared) = made.map_or_else(|e| (e, String::new()), |m| (if m.error.is_empty() { m.wrong } else { m.error }, m.shared));
                if !wrong.is_empty() { return form.note = wrong }
                let About::Solver { global, .. } = form.about else { return };
                if global && let Err(e) = remember(Path::new(&shared), &solver) { return form.note = e }
                this.form = None;
                this.set_solver(solver, global, cx);
            });
        }).detach();
    }
    fn export(&mut self, text: String, name: String, key: &'static str, done: &'static str, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_new_path(self.board.parent().unwrap_or(Path::new(".")), Some(&name));
        cx.spawn(async move |this, cx| {
            let answer = prompt.await;
            let _ = this.update(cx, |this, cx| {
                let path = match answer {
                    Ok(Ok(Some(path))) => path,
                    Ok(Err(e)) => return this.say(e.to_string(), true),
                    _ => return,
                };
                match write(&path, &text) {
                    Ok(()) => {
                        if let Some(setup) = this.setup.as_mut() { setup[key] = json!(path.display().to_string()) }
                        this.store();
                        if !this.unsaved { this.say(format!("{done}: {}", path.display()), false) }
                    }
                    Err(e) => this.say(e, true),
                }
                cx.notify();
            });
        }).detach();
    }
    fn load(&mut self, cx: &mut Context<Self>) {
        if self.is_running() { return }
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Open EM Setup".into()) });
        cx.spawn(async move |this, cx| {
            let answer = prompt.await;
            let _ = this.update(cx, |this, cx| {
                let path = match answer {
                    Ok(Ok(Some(paths))) if !paths.is_empty() => paths[0].clone(),
                    Ok(Err(e)) => return this.say(e.to_string(), true),
                    _ => return,
                };
                this.read_from(&path, cx);
                cx.notify();
            });
        }).detach();
    }
    fn read_from(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.is_running() { return }
        match chosen_setup(path) {
            Ok(setup) => {
                self.chosen = setup["selected_item_uuids"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
                self.setup = Some(setup);
                self.ahead = false;
                (self.unsaved, self.save_next) = (!is_file(path, &self.path()), false);
                self.say(format!("Loaded EM setup from {}", path.display()), false);
                self.sync(false, cx);
            }
            Err(e) => self.say(e, true),
        }
    }

    /// A host changed settings in the file. The scope and selection here stay, saved or not.
    fn settings_came(&mut self, cx: &mut Context<Self>) {
        let before = std::mem::take(&mut self.before);
        let after = match read_setup(&self.path()) {
            Ok(after) => after,
            Err(e) => return self.say(e, true),
        };
        let setup = self.setup.get_or_insert_with(|| after.clone());
        take_over(setup, &before, &after);
        if self.ahead { self.store() }
        self.sync(false, cx);
    }

    pub(super) fn key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        let (key, cmd) = (e.keystroke.key.as_str(), m.secondary());
        let plain = !m.control && !m.alt && !m.platform && !m.function;
        if let Some(form) = self.form.as_mut() {
            match key {
                "escape" => self.form = None,
                "enter" => self.accept(cx),
                "tab" => form.step(m.shift),
                _ if form.active.is_some() && (plain || matches!(key, "a" | "c" | "x" | "v" | "z" | "y" | "left" | "right" | "home" | "end" | "backspace" | "delete")) => {
                    let typed = e.keystroke.key_char.as_deref().filter(|c| plain && !c.chars().any(char::is_control));
                    match form.edit.key(key, cmd, m.shift, typed) {
                        Some(Clip::Copy(text)) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                        Some(Clip::Paste) => if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) { form.edit.insert(&text) },
                        None => {}
                    }
                    form.store();
                }
                _ => {}
            }
        } else {
            let command = match key {
                "f5" if plain => Command::Run,
                "escape" if self.is_running() => Command::Stop,
                "s" if cmd && !m.shift => Command::Save,
                "o" if cmd && !m.shift => Command::Load,
                "delete" if plain && self.picked.is_some() => Command::RemovePort,
                _ => return,
            };
            self.command(command, window, cx);
        }
        cx.stop_propagation();
        cx.notify();
    }
    /// Text from an input method.
    pub(super) fn typed(&mut self, range: Option<std::ops::Range<usize>>, text: &str, cx: &mut Context<Self>) {
        if let Some(form) = self.form.as_mut().filter(|f| f.active.is_some()) {
            form.edit.replace_utf16_range(range, text);
            form.store();
            cx.notify();
        }
    }
}
impl Focusable for EmSim {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Drop for EmSim {
    fn drop(&mut self) {
        self.stop();
    }
}

fn told(step: Step, speed: f64) -> String {
    format!("Step {}/{} | Energy {:.1} dB | {speed:.1} MSamples/s", step.done, step.of, step.energy_db)
}
pub(super) fn backend(run: &Run) -> &'static str {
    if run.on_card { BACKENDS[2] } else if run.threads == 1 { BACKENDS[0] } else { BACKENDS[1] }
}
fn summary(c: &Curves) -> String {
    let mid = c.ghz.len() / 2;
    let db = |i: usize| c.db.get(i).map_or(0., |ys| ys[mid]);
    let mut out = format!("S-Parameter Summary @ {:.2} GHz: S11 = {:.2} dB (min {:.2} dB)", c.ghz[mid], db(0), c.db[0].iter().copied().fold(f64::INFINITY, f64::min));
    if c.db.len() > 1 { out += &format!(", S21 = {:.2} dB, S12 = {:.2} dB, S22 = {:.2} dB (reciprocity max |S12-S21| = {:.4})", db(1), db(2), db(3), c.uneven) }
    out + &format!(", |Z11| = {:.2} Ohm", c.ohm[0][mid])
}

/// Whether pane `id` tells the hosts of a simulator of pane `of`: that one does, or the main one when it is closed.
fn speaks<T: PartialEq>(id: T, main: T, of: T, open: bool) -> bool {
    if open { id == of } else { id == main }
}

/// Whether a host that asks for the board at `asked` means this one. Nothing means any.
fn meant(asked: &Path, board: &Path) -> bool {
    asked.as_os_str().is_empty() || asked == board
        || asked.is_absolute() && asked.canonicalize().is_ok_and(|a| board.canonicalize().is_ok_and(|b| a == b))
}

type Chosen = (Vec<String>, Vec<String>);
impl KicadBloodPane {
    /// The board's text as it is now, and when `chosen` the uuids and nets of what is selected.
    fn em_board(&mut self, board: &Path, chosen: bool, cx: &mut Context<Self>) -> Result<(String, Option<Chosen>), String> {
        let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb).filter(|s| s.doc.path() == board) else {
            let peer = self.other_panes().into_iter().find(|p| p.read(cx).sheets.get(&EditorMode::Pcb).is_some_and(|s| s.doc.path() == board));
            let peer = peer.ok_or_else(|| format!("{} is no longer open", board.display()))?;
            return peer.update(cx, |p, cx| p.em_board(board, chosen, cx));
        };
        let picked = chosen.then(|| {
            let (mut ids, mut nets) = (vec![], vec![]);
            for id in sheet.tools.ordered() {
                ids.extend(sheet.doc.uuid(id).ok().filter(|u| !u.is_empty()));
                if let Some(net) = sheet.doc.class_net(id).ok().flatten().filter(|n| !n.is_empty() && !nets.contains(n)) { nets.push(net) }
            }
            (ids, nets)
        });
        Ok((sheet.doc.text()?, picked))
    }
    pub(super) fn em_sims(&self) -> Vec<Entity<EmSim>> {
        self.group.em_sims().into_iter().map(|(v, _)| v).collect()
    }
    /// The simulator of the open board, new or brought to the front. With `only` it takes what is chosen
    /// as what to simulate.
    pub(super) fn open_em_sim(&mut self, only: bool, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let board = self.sheets.get(&EditorMode::Pcb).filter(|_| self.mode() == EditorMode::Pcb).ok_or("The EM Simulator works on boards")?;
        let path = board.doc.path().to_owned();
        let only = only && !board.tools.ordered().is_empty();
        let had = self.em_sims().into_iter().find(|v| v.read(cx).board == path);
        let view = had.unwrap_or_else(|| {
            let (panes, events, theme) = ([cx.weak_entity(), self.group.main.clone()], self.events.beside(), self.theme);
            let view = cx.new(|cx| EmSim::new(path, panes, events, theme, cx));
            cx.observe(&view, |_, _, cx| cx.notify()).detach();
            view
        });
        // Another pane may show the same board, with a selection of its own.
        let (pane, before) = (cx.weak_entity(), view.read(cx).pane.clone());
        view.update(cx, |v, _| v.pane = pane);
        if before.entity_id() != self.id() && let Some(before) = before.upgrade() {
            // Its hosts hear of the window from this pane now.
            App::notify(cx, before.entity_id());
        }
        self.refocus = false;
        self.group.put(self.id(), false, crate::editors::split::Leaf::Guest(Rc::new(view.clone())), cx);
        let group = self.group.clone();
        // It asks this pane for the board, which is not free yet.
        window.defer(cx, move |window, cx| {
            group.focus(view.entity_id(), window, cx);
            view.update(cx, |v, cx| {
                if only && !v.is_running() && let Some(setup) = v.setup.as_mut() {
                    setup["scope"] = json!(1);
                    setup["ports"] = json!([]);
                }
                v.sync(true, cx);
            });
        });
        cx.notify();
        Ok(())
    }
    /// What the hosts are told of it, as KiCad tells of its window.
    pub(super) fn em_frame(&self, cx: &App) -> Option<Frame> {
        let open: Vec<_> = self.group.editors().iter().map(|p| p.entity_id()).collect();
        let owns = |v: &Entity<EmSim>| {
            let of = v.read(cx).pane.entity_id();
            speaks(self.id(), self.group.main.entity_id(), of, open.contains(&of))
        };
        let shown = self.group.guests().iter().filter_map(|g| g.view().downcast::<EmSim>().ok()).any(|v| owns(&v));
        if shown {
            return Some(EmSim::frame(true));
        }
        self.group.parked_em_sims().iter().any(owns).then(|| EmSim::frame(false))
    }
    /// `em.show` opens it and answers with its frame. `em.idle` is refused while one runs, and changes no
    /// file, as the engine may refuse the new settings yet. `em.changed` says that it wrote them.
    pub(super) fn em_request(&mut self, request: IpcEnvelope, window: &mut Window, cx: &mut Context<Self>) {
        let IpcCommand::Raw { cmd, params } = &request.command else { unreachable!() };
        let board = Path::new(params["board"].as_str().unwrap_or_default());
        let found: Vec<_> = self.em_sims().into_iter().filter(|v| meant(board, &v.read(cx).board)).collect();
        match cmd.as_str() {
            "em.show" => {
                let Some(place) = self.pane_of(board, cx) else { return request.reply_err("The board is not open") };
                if let Some(peer) = place {
                    return self.group.in_window_of(peer.entity_id(), window, cx, move |window, cx| peer.update(cx, |p, cx| p.em_show(request, window, cx)));
                }
                self.em_show(request, window, cx);
            }
            "em.idle" if found.iter().any(|v| v.read(cx).is_running()) => request.reply_err("Settings require a saved board and an idle simulator"),
            // A form would put the old settings back, and an edit that is not in the file yet would be lost or write over them.
            "em.idle" if found.iter().any(|v| { let v = v.read(cx); v.form.is_some() || v.run_next || v.unsaved() }) => request.reply_err(actions::OCCUPIED),
            "em.changed" => {
                request.reply_ok(json!({}));
                cx.defer(move |cx| for v in &found {
                    v.update(cx, |v, cx| v.settings_came(cx));
                });
            }
            _ => {
                for v in found { v.update(cx, |v, _| v.before = read_setup(&v.path()).unwrap_or_default()) }
                request.reply_ok(json!({}));
            }
        }
    }
    /// As `pane_with`, among the panes that have the board a host asks for.
    fn pane_of(&self, asked: &Path, cx: &App) -> Option<Option<Entity<Self>>> {
        let active = self.group.active.get();
        let rank = |pane: &Self| pane.sheets.get(&EditorMode::Pcb).is_some_and(|s| meant(asked, s.doc.path())).then(|| (pane.mode() == EditorMode::Pcb, pane.id() == active));
        let peers = self.other_panes().into_iter().filter_map(|p| Some((rank(p.read(cx))?, Some(p))));
        rank(self).map(|r| (r, None)).into_iter().chain(peers).max_by_key(|(r, _)| *r).map(|(_, p)| p)
    }
    fn em_show(&mut self, request: IpcEnvelope, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode() != EditorMode::Pcb { self.enter(EditorMode::Pcb, cx) }
        match self.open_em_sim(false, window, cx) {
            Ok(()) => request.reply_ok(json!(EmSim::frame(true))),
            Err(e) => request.reply_err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn a_form_takes_only_numbers_in_kicads_ranges() {
        let solver = json!({"cpu_threads": 0, "f_start_ghz": 0.1, "f_stop_ghz": 10.0, "freq_points": 201, "custom_cell_mm": 0.25, "graded_mesh_ratio": 1.4, "airbox_padding_mm": 3.0, "end_criteria_db": -40.0, "max_timesteps": 4000, "backend": 2});
        let mut form = Form::new(About::Solver { solver, global: false }, LengthUnit::Mm);
        assert_eq!((form.text(Field::Start), form.text(Field::Points)), ("0.1", "201"));
        form.open(Field::Points);
        form.edit.insert("301");
        form.store();
        let read = form.solver().unwrap();
        assert_eq!((&read["freq_points"], &read["backend"], &read["f_stop_ghz"]), (&json!(301), &json!(2), &json!(10.0)));
        for (bad, why) in [("5", "Frequency points is a number from 11 to 2001"), ("20.5", "Frequency points is a number from 11 to 2001"), ("x", "Frequency points is a number from 11 to 2001")] {
            form.open(Field::Points);
            form.edit.insert(bad);
            form.store();
            assert_eq!(form.solver().unwrap_err(), why);
        }
        form.step(false);
        assert_eq!(form.active, Some(Field::Cell));
        form.step(true);
        assert_eq!(form.active, Some(Field::Points));
    }

    #[test]
    fn a_port_keeps_what_the_form_does_not_show() {
        let port = Port { id: 1, name: "Port 1".into(), x: 1., y: -2.5, width: 0.3, length: 1., reference: 2, ohm: 50., net: "RF".into(), uuid: "u".into(), ..Default::default() };
        let mut form = Form::new(About::Port { at: Some(0), port: port.clone() }, LengthUnit::Mm);
        assert_eq!((form.active, form.text(Field::Y)), (Some(Field::Name), "-2.5"));
        assert_eq!(form.port().unwrap(), (Some(0), port.clone()));
        assert_eq!(filed(&port, 3), json!({"active": false, "id": 3, "impedance_ohm": 50.0, "length_mm": 1.0, "name": "Port 1", "net_name": "RF", "reference_layer": 2, "signal_layer": 0, "source_uuid": "u", "type": 0, "width_mm": 0.3, "x_mm": 1.0, "y_mm": -2.5}));
        let About::Port { port, .. } = &mut form.about else { unreachable!() };
        port.reference = 0;
        assert_eq!(form.port().unwrap_err(), "The signal and the reference are on one layer");
    }

    #[test]
    fn an_external_program_is_never_run() {
        let q = Question { setup: r#"{"scope":1}"#.into(), ..Default::default() };
        let (own, instead) = runnable(q.clone(), &json!({"backend": 2})).unwrap();
        assert_eq!((own.setup, instead), (q.setup.clone(), false));
        let (own, instead) = runnable(q.clone(), &json!({"backend": 3, "gpu_auto_fallback": true, "freq_points": 7})).unwrap();
        let setup: Value = serde_json::from_str(&own.setup).unwrap();
        assert!(instead && setup["scope"] == 1 && setup["solver"]["backend"] == 1 && setup["solver"]["freq_points"] == 7 && setup["use_global_solver_settings"] == false);
        assert!(runnable(q, &json!({"backend": 3, "gpu_auto_fallback": false})).is_err());
    }

    #[test]
    fn a_hosts_settings_leave_the_scope_alone() {
        let mut here = json!({"scope": 1, "ports": [], "solver": {"freq_points": 201}, "use_global_solver_settings": true});
        // There was no file, and the one that came has the whole board as its scope.
        let after = json!({"scope": 0, "ports": [], "solver": {"freq_points": 101}, "use_global_solver_settings": false});
        take_over(&mut here, &json!({}), &after);
        assert_eq!(here, json!({"scope": 1, "ports": [], "solver": {"freq_points": 101}, "use_global_solver_settings": false}));
        // Ports that the file had already do not come back, and new ones do.
        let old = json!({"ports": [{"id": 1}], "solver": {"freq_points": 101}});
        take_over(&mut here, &old, &json!({"ports": [{"id": 1}], "solver": {"freq_points": 51}}));
        assert_eq!((&here["ports"], &here["solver"]["freq_points"]), (&json!([]), &json!(51)));
        take_over(&mut here, &old, &json!({"ports": [{"id": 2}]}));
        assert_eq!(here["ports"], json!([{"id": 2}]));
    }

    #[test]
    fn a_host_means_one_board() {
        let dir = tempfile::tempdir().unwrap();
        let [a, b] = ["a.kicad_pcb", "b.kicad_pcb"].map(|n| dir.path().join(n));
        for f in [&a, &b] { std::fs::write(f, "").unwrap() }
        let which = |asked: &Path| [&a, &b].map(|board| meant(asked, board));
        assert_eq!(which(Path::new("")), [true, true]);
        for asked in [b.clone(), dir.path().join(".").join("..").join(dir.path().file_name().unwrap()).join("b.kicad_pcb")] {
            assert_eq!(which(&asked), [false, true], "{}", asked.display());
        }
        // A name alone could mean several. The socket finds the path first.
        for asked in [dir.path().join("c.kicad_pcb"), "b.kicad_pcb".into()] { assert_eq!(which(&asked), [false, false]) }
    }

    #[test]
    fn one_pane_speaks_for_a_simulator() {
        let who = |of, open| [0, 1, 2].into_iter().filter(|id| speaks(*id, 0, of, open)).collect::<Vec<_>>();
        assert_eq!((who(2, true), who(2, false), who(0, true)), (vec![2], vec![0], vec![0]));
    }

    #[test]
    fn files_are_read_and_replaced_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = sidecar(&dir.path().join("a.kicad_pcb"));
        assert_eq!(read_setup(&path).unwrap(), json!({}));
        // One that was picked to be loaded and is gone is no empty setup.
        assert!(chosen_setup(&path).unwrap_err().starts_with(&path.display().to_string()));
        write(&path, "[]").unwrap();
        assert!(read_setup(&path).unwrap_err().ends_with("is not an EM setup"));
        write(&path, "{\"scope\":2}").unwrap();
        assert_eq!(read_setup(&path).unwrap()["scope"], 2);
        assert_eq!(chosen_setup(&path).unwrap()["scope"], 2);
        // KiCad's settings keep what else is in them.
        let ours = dir.path().join("10.99/pcbnew.json");
        remember(&ours, &json!({"backend": 1})).unwrap();
        std::fs::write(&ours, r#"{"a":1,"openems":{"backend":0,"other":5,"binary_path":"/bin/x"}}"#).unwrap();
        remember(&ours, &json!({"backend": 1, "output_csxcad_xml": false, "openems_binary_path": ""})).unwrap();
        let all: Value = serde_json::from_str(&std::fs::read_to_string(&ours).unwrap()).unwrap();
        assert_eq!(all, json!({"a": 1, "openems": {"backend": 1, "other": 5, "output_csxcad_xml": false, "binary_path": "/bin/x"}}));
        std::fs::write(&ours, "{ broken").unwrap();
        assert!(remember(&ours, &json!({"backend": 1})).is_err() && remember(Path::new(""), &json!({})).is_err());
        assert_eq!(std::fs::read_to_string(&ours).unwrap(), "{ broken");
        assert_eq!(std::fs::read_dir(ours.parent().unwrap()).unwrap().count(), 1, "no scratch file is left");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2, "no scratch file is left");
    }

    #[test]
    fn solver_and_port_lengths_honor_mm_mil_and_in() {
        // Every length field accepts its displayed lower and upper endpoints in all three units,
        // and rejects 1 nm outside each bound.
        for unit in [LengthUnit::Mm, LengthUnit::Mil, LengthUnit::In] {
            for f in [Field::Cell, Field::Padding, Field::X, Field::Y, Field::Width, Field::Length] {
                let (_, _, _, least, most) = f.about();
                let low_s = fmt_length_num(least, unit);
                let high_s = fmt_length_num(most, unit);
                assert_eq!(f.read_in(&low_s, unit).unwrap(), json!(least), "{f:?} low in {unit:?}");
                assert_eq!(f.read_in(&high_s, unit).unwrap(), json!(most), "{f:?} high in {unit:?}");
                assert!(f.read_in(&format!("{}mm", least - 0.000001), unit).is_err());
                assert!(f.read_in(&format!("{}mm", most + 0.000001), unit).is_err());
            }

            // Untouched awkward port coordinates stay exact when editing only Name; edited X in
            // active unit converts to exact mm.
            let port = Port {
                id: 1,
                name: "P1".into(),
                x: 0.5000005,
                y: -2.945678,
                width: 0.254,
                length: 1.27,
                reference: 2,
                ohm: 50.,
                ..Default::default()
            };
            let mut pf = Form::new(About::Port { at: Some(0), port: port.clone() }, unit);
            assert_eq!(pf.port().unwrap().1, port);
            // Editing only Width preserves exact 0.5000005 mm midpoint X and -2.945678 mm Y.
            pf.open(Field::Width);
            pf.edit.text = match unit {
                LengthUnit::Mm => "2.54".into(),
                LengthUnit::Mil => "100".into(),
                LengthUnit::In => "0.1".into(),
            };
            pf.store();
            let (_, updated) = pf.port().unwrap();
            assert_eq!(updated.width, 2.54);
            assert_eq!(updated.x, 0.5000005);
            assert_eq!(updated.y, -2.945678);
        }
    }
}
