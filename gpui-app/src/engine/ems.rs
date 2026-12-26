//! The field simulator (`kicad_ffi/src/ems.blood`): what it makes of a board, and runs that can be
//! watched and ended.
use super::ask;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Card {
    pub name: String,
    pub vendor: String,
    pub units: u64,
    pub memory: u64,
}
impl Card {
    /// `FormatDisplayLabel`
    pub fn label(&self) -> String {
        let gb = self.memory as f64 / (1u64 << 30) as f64;
        format!("{} ({gb:.1} GB VRAM, {} CUs)", self.name, self.units)
    }
}
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Port {
    pub id: i64,
    pub name: String,
    pub microstrip: bool,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub length: f64,
    /// KiCad's layer numbers: 0 the front, 2 the back, from 4 on the inner ones.
    pub signal: i64,
    pub reference: i64,
    pub ohm: f64,
    pub active: bool,
    pub net: String,
    pub uuid: String,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Sheet {
    pub name: String,
    pub material: String,
    pub copper: bool,
    pub thickness: f64,
    pub epsilon: f64,
    pub loss: f64,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Item {
    pub kind: String,
    pub label: String,
    pub layer: String,
    pub net: String,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Track {
    pub layer: i64,
    /// From, to and the width.
    pub at: [f64; 5],
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Land {
    pub layer: i64,
    pub round: bool,
    pub at: [f64; 4],
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Pour {
    pub layer: i64,
    pub ring: Vec<f64>,
}
/// What is simulated, before anything runs. Lengths are in mm, and y goes up.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Model {
    pub error: String,
    /// The setup as its file is to have it.
    pub setup: String,
    /// The settings in use, by their names in the file.
    pub solver: Value,
    /// The file the engine reads the program's own settings from, there or not.
    pub shared: String,
    /// Why the settings cannot run.
    pub wrong: String,
    pub cards: Vec<Card>,
    pub ports: Vec<Port>,
    pub sheets: Vec<Sheet>,
    pub items: Vec<Item>,
    pub tracks: Vec<Track>,
    pub vias: Vec<[f64; 3]>,
    pub lands: Vec<Land>,
    pub pours: Vec<Pour>,
    pub area: Vec<f64>,
    pub xs: Vec<f64>,
    pub ys: Vec<f64>,
    pub layers_z: usize,
    pub xml: String,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Run {
    pub error: String,
    pub stopped: bool,
    pub on_card: bool,
    pub fallback: bool,
    pub threads: u64,
    pub nx: usize,
    pub ny: usize,
    pub nz: usize,
    pub steps: u64,
    pub dt: f64,
    pub energy_db: f64,
    pub ohm: f64,
    pub ports: usize,
    pub ghz: Vec<f64>,
    /// Real and imaginary, by frequency, receiving and driven port.
    pub s: Vec<f64>,
    pub v1: Vec<f64>,
    pub v2: Vec<f64>,
    pub field: Vec<f64>,
    pub field_z: f64,
    pub touchstone: String,
    #[serde(skip)]
    pub ms: f64,
}
impl Run {
    pub fn cells(&self) -> usize {
        self.nx * self.ny * self.nz
    }
    /// Millions of cells a second.
    pub fn speed(&self) -> f64 {
        rate(self.cells(), self.steps, self.ms)
    }
    pub fn s(&self, f: usize, to: usize, from: usize) -> [f64; 2] {
        let at = 2 * ((f * self.ports + to) * self.ports + from);
        [self.s[at], self.s[at + 1]]
    }
    /// Whether every list has the length that the others call for.
    fn whole(&self) -> bool {
        self.ports > 0 && !self.ghz.is_empty() && self.s.len() == self.ghz.len() * self.ports * self.ports * 2
            && (self.field.is_empty() || self.field.len() == self.nx * self.ny)
    }
}
fn rate(cells: usize, steps: u64, ms: f64) -> f64 {
    if ms > 1e-6 { cells as f64 * steps as f64 / (ms * 1e3) } else { 0. }
}

/// What the engine is asked: the board's text and path, the text of its setup, and the uuids of what
/// is chosen in the editor.
#[derive(Clone, Debug, Default)]
pub struct Question {
    pub board: String,
    pub path: String,
    pub setup: String,
    pub chosen: Vec<String>,
}
impl Question {
    fn on(&self, desk: u64) -> Value {
        json!({
            "desk": desk, "board": self.board, "path": self.path, "setup": self.setup, "chosen": self.chosen,
            "cores": cores(),
        })
    }
}
pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

/// The place in the engine where one question is worked on.
struct Desk(u64);
impl Desk {
    fn new() -> Result<Self, String> {
        let made = ask("ems.new", &json!({})).map_err(|e| format!("This engine has no field simulator: {e}"))?;
        made["desk"].as_u64().map(Self).ok_or_else(|| "The simulator did not start".into())
    }
    fn say(&self, op: &str) -> Result<Value, String> {
        ask(op, &json!({ "desk": self.0 }))
    }
    fn reply<T: for<'a> Deserialize<'a>>(&self) -> Result<T, String> {
        serde_json::from_value(self.say("ems.reply")?).map_err(|e| format!("Invalid simulator reply: {e}"))
    }
}
impl Drop for Desk {
    fn drop(&mut self) {
        let _ = self.say("ems.free");
    }
}

/// Takes seconds on a large board. A board that cannot be simulated has `error`, and still its settings.
pub fn model(q: &Question) -> Result<Model, String> {
    let desk = Desk::new()?;
    ask("ems.model", &q.on(desk.0))?;
    desk.reply()
}

/// How far a run is.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Step {
    pub done: u64,
    pub of: u64,
    pub energy_db: f64,
}

/// Takes minutes on a large grid. `stop` is asked, and `step` told, about ten times a second.
pub fn run(q: &Question, stop: impl Fn() -> bool, mut step: impl FnMut(Step)) -> Result<Run, String> {
    let desk = Desk::new()?;
    let began = Instant::now();
    std::thread::scope(|scope| {
        let work = scope.spawn(|| ask("ems.run", &q.on(desk.0)));
        let mut last = Step::default();
        let mut wait = Duration::from_millis(5);
        while !work.is_finished() {
            if stop() {
                let _ = desk.say("ems.stop");
            }
            if let Ok(now) = desk.say("ems.progress").and_then(|v| serde_json::from_value::<Step>(v).map_err(|e| e.to_string()))
                && now != last
            {
                last = now;
                step(now);
            }
            std::thread::sleep(wait);
            wait = (wait * 2).min(Duration::from_millis(100));
        }
        work.join().map_err(|_| "The simulator ended unexpectedly".to_owned())??;
        let ms = began.elapsed().as_secs_f64() * 1e3;
        let mut run: Run = desk.reply()?;
        run.ms = ms;
        if !run.error.is_empty() {
            return Err(run.error);
        }
        if run.whole() { Ok(run) } else { Err("Incomplete simulator reply".into()) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn s_values_are_found_by_receiving_and_driven_port() {
        let s = (0..16).map(f64::from).collect();
        let run = Run { ports: 2, ghz: vec![1., 2.], s, ..Default::default() };
        assert!(run.whole());
        // The second frequency: S11, S12, S21, S22.
        assert_eq!([run.s(1, 0, 0), run.s(1, 0, 1), run.s(1, 1, 0), run.s(1, 1, 1)], [[8., 9.], [10., 11.], [12., 13.], [14., 15.]]);
        assert!(!Run { ports: 2, ghz: vec![1.], ..Default::default() }.whole());
    }

    #[test]
    #[ignore = "requires the native Blood library"]
    fn a_board_is_simulated_and_a_run_can_be_ended() {
        let board = include_str!("../../tests/ems_line.kicad_pcb").to_owned();
        let setup = json!({"use_global_solver_settings": false, "solver": {"backend": 1, "max_timesteps": 400, "freq_points": 5, "mesh_density": 0}}).to_string();
        let q = Question { board, path: "/x/line.kicad_pcb".into(), setup, chosen: vec![] };
        let model = model(&q).unwrap();
        assert_eq!((model.items.len(), model.sheets[0].name.as_str(), model.solver["freq_points"].as_i64()), (2, "F.Cu", Some(5)));
        assert!(!model.ports.is_empty() && model.xml.contains("ContinuousStructure"));
        // What the form is given can go into the board's file as it is.
        let mut solver = model.solver.clone();
        for (key, value) in [("openems_binary_path", json!("/opt/openEMS")), ("output_csxcad_xml", json!(false)), ("output_field_dump", json!(false)), ("custom_cell_mm", json!(0.4))] {
            assert!(solver.get(key).is_some(), "{key}");
            solver[key] = value;
        }
        let setup = json!({"use_global_solver_settings": false, "solver": solver}).to_string();
        let again = super::model(&Question { setup, ..q.clone() }).unwrap();
        assert_eq!(again.solver, solver);
        assert_eq!(serde_json::from_str::<Value>(&again.setup).unwrap()["solver"]["openems_binary_path"], "/opt/openEMS");
        assert!(std::path::Path::new(&again.shared).ends_with("10.99/pcbnew.json"), "{}", again.shared);
        let mut steps = 0;
        let done = run(&q, || false, |_| steps += 1).unwrap();
        assert!(steps > 0 && done.steps > 0 && done.ghz.len() == 5 && done.ms > 0. && !done.touchstone.is_empty());
        assert_eq!(run(&q, || true, |_| ()).unwrap_err(), "Simulation cancelled by user.");
    }
}
