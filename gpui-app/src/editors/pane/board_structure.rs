//! Rigid-flex construction. A draft is local to a view until its last answer.
//! The shared document owns committed changes and the companion save point.
use super::{Ask, Document, EditorMode, KicadBloodPane, Sheet, XY, canvas};
use serde_json::{Value, json};

type Nm = [i64; 2];
fn nm(p: XY) -> Nm {
    p.map(|v| (v * 1e6).round() as i64)
}
fn mm(p: Nm) -> XY {
    p.map(|v| v as f64 / 1e6)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tool {
    DrawBoundary,
    EditBoundary,
    Region,
    Rigid,
    Flex,
    Stiffener,
    Bend,
    Assign,
    Edit,
}
use self::Tool::*;

fn rows<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map(Vec::as_slice).unwrap_or_default()
}
fn new_id(v: &Value, key: &str, prefix: &str) -> String {
    (1..)
        .map(|n| format!("{prefix}-{n}"))
        .find(|id| !rows(v, key).iter().any(|x| x["id"] == *id))
        .unwrap()
}
fn points(v: &Value) -> Vec<Nm> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some([p[0].as_i64()?, p[1].as_i64()?]))
        .collect()
}
fn distance(p: XY, a: XY, b: XY) -> f64 {
    let (x, y) = (b[0] - a[0], b[1] - a[1]);
    let t = (((p[0] - a[0]) * x + (p[1] - a[1]) * y) / (x * x + y * y).max(1e-18)).clamp(0., 1.);
    (p[0] - a[0] - t * x).hypot(p[1] - a[1] - t * y)
}
fn inside(p: XY, ring: &Value) -> bool {
    let pts = points(ring);
    let mut hit = false;
    for (a, b) in pts.iter().zip(pts.iter().cycle().skip(1)) {
        let (a, b) = (mm(*a), mm(*b));
        if distance(p, a, b) < 0.0000005 {
            return true;
        }
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            hit = !hit;
        }
    }
    hit
}
fn pick(data: &Value, key: &str, p: XY, tolerance: f64) -> Option<usize> {
    rows(data, key).iter().position(|item| match key {
        "bends" | "boundaries" => {
            let pts = if key == "bends" {
                points(&json!([item["start"], item["end"]]))
            } else {
                points(&item["polyline"])
            };
            pts.windows(2)
                .any(|w| distance(p, mm(w[0]), mm(w[1])) <= tolerance)
        }
        _ => {
            inside(p, &item["shape"]["outline"])
                && !rows(&item["shape"], "holes").iter().any(|h| inside(p, h))
        }
    })
}

fn checked(data: &Value, board: Option<(&str, &str)>) -> Result<Value, String> {
    let reply = if let Some((text, stack)) = board {
        crate::engine::ask(
            "structure.derive",
            &json!({"json":data,"board":text,"default_stack":stack}),
        )?
    } else {
        crate::engine::ask("structure.normalize", &json!({"json":data}))?
    };
    if reply["valid"] != true {
        return Err(reply["error"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| reply["errors"][0].as_str())
            .unwrap_or("Invalid board structure")
            .to_owned());
    }
    Ok(reply["json"].clone())
}

// The preset dialog in KiCad builds plies from bottom to top, centered on Z.
fn preset(id: &str, flex: bool, copper: &[i32], foil: i64, core: i64) -> Value {
    let gaps = (copper.len() as i64 - 1).max(1);
    let dielectric = (core / gaps).max(1000);
    let mut z = -(foil * copper.len() as i64 + dielectric * gaps) / 2;
    let mut materials = vec![];
    let mut layers = vec![];
    let mut ply = |name: String, category: &str, material: &str, thickness: i64, layer: i32| {
        materials.push(
            json!({"id":name,"material":material,"category":category,"thickness_nm":thickness,
            "min_thickness_nm":thickness,"max_thickness_nm":thickness}),
        );
        layers.push(json!({"material_id":name,"global_copper_layer":layer,"z_offset_nm":z}));
        z += thickness;
    };
    for (i, &layer) in copper.iter().rev().enumerate() {
        let n = i + 1;
        ply(format!("cu-{n}"), "copper", "Copper", foil, layer);
        if n < copper.len() {
            ply(
                if flex {
                    format!("flex-core-{n}")
                } else {
                    format!("rigid-diel-{n}")
                },
                "dielectric",
                if flex { "Polyimide" } else { "FR-4" },
                dielectric,
                -1,
            );
        }
    }
    json!({"id":id,"name":id,"kind":if flex {"flex"} else {"rigid"},"materials":materials,"layers":layers,"copper_layers":copper})
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Drawing {
    tool: Tool,
    before: Value,
    data: Value,
    path: std::path::PathBuf,
    points: Vec<Nm>,
    cursor: Option<Nm>,
    boundary: Option<usize>,
}
impl Drawing {
    pub(super) fn hover(&mut self, at: XY) {
        self.cursor = Some(nm(at));
    }

    fn new(tool: Tool, doc: &Document) -> Result<Self, String> {
        let before = doc.board_structure()?;
        let mut data = if before.is_null() {
            json!({"schema_version":1})
        } else {
            before.clone()
        };
        if data["schema_version"] != 1 {
            return Err("Unsupported board structure version".into());
        }
        for key in ["regions", "boundaries", "stiffeners", "bends", "stacks"] {
            if data.get(key).is_none() {
                data[key] = json!([]);
            }
            if !data[key].is_array() {
                return Err(format!("Invalid board structure field {key}"));
            }
        }
        Ok(Self {
            tool,
            before,
            data,
            path: doc.path().to_owned(),
            points: vec![],
            cursor: None,
            boundary: None,
        })
    }
    fn click(&mut self, p: XY, finish: bool, tol: f64) -> Result<bool, String> {
        if self.tool == EditBoundary && self.boundary.is_none() {
            let i = pick(&self.data, "boundaries", p, tol).ok_or("Click a structure boundary")?;
            self.boundary = Some(i);
            return Ok(false);
        }
        let point = nm(p);
        let polygon = matches!(self.tool, Region | Flex | Rigid | Stiffener);
        let closed = polygon && self.points.len() >= 3 && self.points.first() == Some(&point);
        if !closed && self.points.last() != Some(&point) {
            self.points.push(point);
        }
        Ok(match self.tool {
            Assign | Edit => true,
            Bend => self.points.len() == 2,
            _ => closed || finish && self.points.len() >= if polygon { 3 } else { 2 },
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Form {
    drawing: Drawing,
    key: &'static str,
    index: usize,
    fields: Vec<(&'static str, &'static str)>,
    stack: String,
    copper: Vec<i32>,
    foil: i64,
    core: i64,
}
const STACK: (&str, &str) = ("stack_id", "Stack");
const NAME: (&str, &str) = ("name", "Region name");
const NEW_RIGID: &str = "New rigid stack";
const NEW_FLEX: &str = "New flex stack";
impl Form {
    fn prepare(mut drawing: Drawing, tolerance: f64, copper: Vec<i32>) -> Result<Self, String> {
        let tool = drawing.tool;
        let at = mm(drawing.points[0]);
        let data = &mut drawing.data;
        let key = match tool {
            DrawBoundary | EditBoundary => "boundaries",
            Stiffener => "stiffeners",
            Bend => "bends",
            Edit => ["bends", "stiffeners", "regions"]
                .into_iter()
                .find(|k| pick(data, k, at, tolerance).is_some())
                .ok_or("Select a region, stiffener or bend")?,
            _ => "regions",
        };
        let index = if tool == Edit || tool == Assign {
            pick(data, key, at, tolerance).ok_or("Select a region")?
        } else if let Some(i) = drawing.boundary {
            data[key][i]["polyline"] = json!(drawing.points);
            i
        } else {
            let id = new_id(data, key, key.trim_end_matches('s'));
            let shape = json!({"outline":drawing.points,"holes":[]});
            let item = match key {
                "regions" => json!({"id":id,"name":id,"shape":shape}),
                "boundaries" => json!({"id":new_id(data,key,"boundary"),"polyline":drawing.points}),
                _ => {
                    let owner = pick(data, "regions", at, tolerance).unwrap_or(0);
                    let region = data["regions"][owner]["id"]
                        .as_str()
                        .ok_or("Draw a region first")?;
                    if key == "bends" {
                        json!({"id":id,"region_id":region,"start":drawing.points[0],"end":drawing.points[1],
                            "angle_degrees":90.0,"inner_radius_mm":1.0,"neutral_axis_offset_mm":-1.0,
                            "moving_side_left":true,"sequence":rows(data,key).len()})
                    } else {
                        json!({"id":id,"region_id":region,"shape":shape,"material":"FR4","adhesive":"Acrylic",
                            "thickness_nm":100000,"adhesive_thickness_nm":0,"top":true,"role":"","support_targets":[]})
                    }
                }
            };
            let items = data[key].as_array_mut().unwrap();
            items.push(item);
            items.len() - 1
        };
        let fields = match key {
            "boundaries" => vec![STACK],
            "regions" => vec![NAME, STACK],
            "bends" => vec![
                ("region_id", "Region"),
                ("angle_degrees", "Bend angle (degrees)"),
                ("inner_radius_mm", "Inner radius (mm)"),
                (
                    "neutral_axis_offset_mm",
                    "Neutral axis offset (mm, -1 for automatic)",
                ),
                ("moving_side_left", "Moving side left"),
                ("sequence", "Sequence"),
            ],
            _ => vec![
                ("region_id", "Region"),
                ("material", "Material"),
                ("adhesive", "Adhesive"),
                ("thickness_nm", "Thickness (mm)"),
                ("adhesive_thickness_nm", "Adhesive thickness (mm)"),
                ("top", "Top side"),
            ],
        };
        Ok(Self {
            drawing,
            key,
            index,
            fields,
            stack: String::new(),
            copper,
            foil: 35000,
            core: 1530000,
        })
    }
    pub(super) fn label(&self) -> String {
        self.fields[0].1.to_owned()
    }
    pub(super) fn choices(&self) -> Vec<String> {
        let data = &self.drawing.data;
        match self.fields[0].0 {
            "stack_id" => {
                let rigid = self.drawing.tool != Flex;
                let flex = !matches!(self.drawing.tool, Rigid | DrawBoundary | EditBoundary);
                let mut names: Vec<_> = rows(data, "stacks")
                    .iter()
                    .filter(|s| if s["kind"] == "flex" { flex } else { rigid })
                    .filter_map(|s| s["id"].as_str().map(String::from))
                    .collect();
                if rigid {
                    names.push(NEW_RIGID.into());
                }
                if flex {
                    names.push(NEW_FLEX.into());
                }
                names
            }
            "region_id" => rows(data, "regions")
                .iter()
                .filter_map(|r| r["id"].as_str().map(String::from))
                .collect(),
            "top" | "moving_side_left" => vec!["true".into(), "false".into()],
            _ => vec![],
        }
    }
    fn current(&self) -> String {
        let key = self.fields[0].0;
        let v = &self.drawing.data[self.key][self.index][key];
        match key {
            "foil" => (self.foil as f64 / 1e6).to_string(),
            "core" => (self.core as f64 / 1e6).to_string(),
            _ if v.is_null() => self.choices().first().cloned().unwrap_or_default(),
            _ if key.ends_with("_nm") => (v.as_f64().unwrap_or_default() / 1e6).to_string(),
            _ => v
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| v.to_string()),
        }
    }
    fn answer(&mut self, value: &str) -> Result<(), String> {
        let key = self.fields[0].0;
        let choices = self.choices();
        if !choices.is_empty() && !choices.iter().any(|c| c == value) {
            return Err(format!("Choose a listed {}", self.label()));
        }
        let data = &mut self.drawing.data;
        let item = &mut data[self.key][self.index];
        match key {
            "stack_id" => {
                self.stack = value.into();
                if matches!(value, NEW_FLEX | NEW_RIGID) {
                    if value == NEW_FLEX {
                        self.core = 50000;
                        self.foil = 18000;
                    }
                    self.fields.extend([
                        ("foil", "Copper thickness (mm)"),
                        ("core", "Total dielectric thickness (mm)"),
                    ]);
                }
            }
            "top" | "moving_side_left" => item[key] = json!(value == "true"),
            "sequence" => {
                item[key] = json!(value.parse::<u32>().map_err(|_| "Enter a whole number")?)
            }
            "name" | "material" | "adhesive" | "region_id" => item[key] = json!(value),
            _ => {
                let v = value
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or("Enter a finite number")?;
                let nm = (v * 1e6).round() as i64;
                match key {
                    "core" if (1000..=10000000).contains(&nm) => self.core = nm,
                    "foil" if (1000..=1000000).contains(&nm) => self.foil = nm,
                    "core" | "foil" => return Err("Invalid stack thickness".into()),
                    _ if key.ends_with("_nm") => item[key] = json!(nm),
                    _ => item[key] = json!(v),
                }
            }
        }
        self.fields.remove(0);
        Ok(())
    }
    fn commit(mut self, doc: &mut Document) -> Result<(), String> {
        if doc.path() != self.drawing.path {
            return Err("The active board changed".into());
        }
        let data = &mut self.drawing.data;
        if matches!(self.stack.as_str(), NEW_FLEX | NEW_RIGID) {
            let flex = self.stack == NEW_FLEX;
            let prefix = if flex {
                "flex-starter"
            } else {
                "rigid-starter"
            };
            self.stack = if rows(data, "stacks").iter().any(|s| s["id"] == prefix) {
                new_id(data, "stacks", prefix)
            } else {
                prefix.into()
            };
            data["stacks"].as_array_mut().unwrap().push(preset(
                &self.stack,
                flex,
                &self.copper,
                self.foil,
                self.core,
            ));
        }
        if self.key == "regions" {
            data[self.key][self.index]["stack_id"] = json!(self.stack);
            if self.drawing.tool == Assign {
                let ids: Vec<_> = rows(data, "stacks")
                    .iter()
                    .map(|s| s["id"].clone())
                    .collect();
                for r in data["regions"].as_array_mut().unwrap() {
                    if !ids.contains(&r["stack_id"]) {
                        r["stack_id"] = json!(self.stack);
                    }
                    if r["name"].as_str().unwrap_or_default().is_empty() {
                        r["name"] = r["id"].clone();
                    }
                }
            }
        }
        let next = if self.key == "boundaries" {
            checked(data, Some((&doc.text()?, &self.stack)))?
        } else {
            checked(data, None)?
        };
        doc.change_structure(&self.drawing.before, &next)
    }
}

impl KicadBloodPane {
    pub(super) fn start_structure(&mut self, tool: Tool) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Open a board to edit its structure.".into());
        }
        let sheet = self.sheet()?;
        sheet.construction = Some(Drawing::new(tool, &sheet.doc)?);
        self.message = Some(
            match tool {
                DrawBoundary => {
                    "Click boundary points from edge to edge. Double-click the last point."
                }
                EditBoundary => {
                    "Click a boundary, then draw its replacement. Double-click the last point."
                }
                Assign => "Click the region to assign a stack.",
                Edit => "Click the region, stiffener or bend to edit.",
                Bend => "Click the start and end of the bend axis.",
                _ => "Click outline vertices. Double-click or click the first vertex to close.",
            }
            .into(),
        );
        self.sync();
        Ok(())
    }
    pub(super) fn structure_click(&mut self, at: XY, finish: bool) -> bool {
        let Ok(sheet) = self.sheet() else {
            return false;
        };
        let Some(drawing) = sheet.construction.as_mut() else {
            return false;
        };
        let tolerance = 6.0 / sheet.view.px_per_mm();
        match drawing.click(at, finish, tolerance) {
            Ok(false) => {}
            Err(e) => self.message = Some(e),
            Ok(true) => {
                let draft = sheet.construction.take().unwrap();
                let mut copper: Vec<_> = sheet
                    .layers
                    .iter()
                    .filter(|l| l.copper)
                    .map(|l| l.id)
                    .collect();
                copper.sort_by_key(|id| if *id == 2 { i32::MAX } else { *id });
                self.message = None;
                match Form::prepare(draft, tolerance, copper) {
                    Ok(form) => self.prompt_structure(form),
                    Err(e) => self.message = Some(e),
                }
            }
        }
        self.sync();
        true
    }
    fn prompt_structure(&mut self, form: Form) {
        let value = form.current();
        self.ask(Ask::Structure(Box::new(form)), value);
    }
    pub(super) fn answer_structure(&mut self, mut form: Form, value: &str) -> Result<(), String> {
        if let Err(e) = form.answer(value) {
            self.prompt_structure(form);
            return Err(e);
        }
        if !form.fields.is_empty() {
            self.prompt_structure(form);
            return Ok(());
        }
        form.commit(&mut self.sheet()?.doc)?;
        self.message = None;
        self.sync();
        Ok(())
    }
}

pub(super) fn overlay(sheet: &mut Sheet) {
    if !sheet
        .doc
        .path()
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("kicad_pcb"))
    {
        return;
    }
    let width = 1.5 / sheet.view.px_per_mm().max(0.001);
    let mut draw = |points: Vec<Nm>, close: bool, color: u32| {
        let mut line: Vec<_> = points.into_iter().map(mm).collect();
        if close && line.len() > 2 {
            line.push(line[0]);
        }
        for edge in line.windows(2) {
            sheet.scene.overlay.push(canvas::Item {
                id: 0,
                layer: 0,
                color,
                shape: canvas::Shape::Line(edge[0], edge[1], width),
            });
        }
    };
    if let Ok(data) = sheet.doc.structure_snapshot() {
        for (name, color) in [("regions", 0x33d9ffbb), ("stiffeners", 0x9dde67dd)] {
            for item in rows(&data, name) {
                draw(points(&item["shape"]["outline"]), true, color);
                for hole in rows(&item["shape"], "holes") {
                    draw(points(hole), true, color);
                }
            }
        }
        for b in rows(&data, "boundaries") {
            draw(points(&b["polyline"]), false, 0xff881aff);
        }
        for b in rows(&data, "bends") {
            draw(points(&json!([b["start"], b["end"]])), false, 0xffbf1aff);
        }
    }
    if let Some(d) = &sheet.construction {
        let mut pts = d.points.clone();
        pts.extend(d.cursor);
        draw(
            pts,
            matches!(d.tool, Region | Rigid | Flex | Stiffener),
            0x33ddffff,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    #[test]
    fn holes_and_boundary_hits() {
        let data = json!({"regions":[{"shape":{"outline":[[0,0],[5000000,0],[5000000,5000000],[0,5000000]],
            "holes":[[[1000000,1000000],[3000000,1000000],[3000000,3000000],[1000000,3000000]]]}}],
            "boundaries":[{"polyline":[[0,0],[5000000,0]]}]});
        assert_eq!(pick(&data, "regions", [2., 2.], 0.1), None);
        assert_eq!(pick(&data, "regions", [4., 2.], 0.1), Some(0));
        assert_eq!(pick(&data, "boundaries", [2., 0.05], 0.1), Some(0));
        assert_eq!(pick(&data, "boundaries", [7., 0.05], 0.1), None);
    }

    #[test]
    fn stack_presets_are_centered_and_ordered() {
        let s = preset("rigid", false, &[0, 2], 35000, 1530000);
        assert_eq!(s["layers"][0]["global_copper_layer"], 2);
        assert_eq!(s["layers"][0]["z_offset_nm"], -800000);
        assert_eq!(s["layers"][2]["z_offset_nm"], 765000);
        assert_eq!(s["materials"][1]["material"], "FR-4");
        assert_eq!(
            preset("f", true, &[0, 2], 18000, 50000)["layers"][0]["z_offset_nm"],
            -43000
        );
    }

    #[test]
    #[ignore = "requires KICAD_REF, BACKPLANE_ECAD_LIB and KICAD_ORACLE_CLI"]
    fn actions_roundtrip_through_released_kicad() {
        exercise_actions(|action, path, _| {
            let result = std::process::Command::new(std::env::var_os("KICAD_ORACLE_CLI").unwrap())
                .args(["pcb", "structure"])
                .arg(path)
                .output()
                .unwrap();
            assert!(result.status.success(), "{action} {result:?}");
            println!("{action} {}", String::from_utf8_lossy(&result.stdout));
        });
    }

    #[test]
    #[ignore = "requires KICAD_REF, BACKPLANE_ECAD_LIB and a new STRUCTURE_OUTPUT directory"]
    fn save_actions_for_cross_platform_validation() {
        let dir = PathBuf::from(std::env::var_os("STRUCTURE_OUTPUT").unwrap());
        fs::create_dir(&dir).unwrap();
        exercise_actions(|action, path, file| {
            let case = dir.join(action);
            fs::create_dir(&case).unwrap();
            for input in [path, file] {
                fs::copy(input, case.join(input.file_name().unwrap())).unwrap();
            }
        });
    }

    fn exercise_actions(check: impl Fn(&str, &std::path::Path, &std::path::Path)) {
        let source =
            PathBuf::from(std::env::var_os("KICAD_REF").unwrap()).join("demos/backplane-structure");
        let board = "rigid-flex-bridge.kicad_pcb";
        let side = format!("{board}.backplane.json");
        let rectangle = &[[20., 20.], [100., 20.], [100., 40.], [20., 40.]][..];
        let cases: &[(&str, &[XY], bool)] = &[
            ("drawBoundary", &[[45., 20.], [45., 40.]], false),
            ("editBoundary", &[[45., 30.], [44., 20.], [44., 40.]], true),
            ("assignStack", &[[30., 30.]], true),
            ("drawRegion", rectangle, false),
            ("drawRigidRegion", rectangle, false),
            ("drawFlexRegion", rectangle, false),
            ("drawBend", &[[68., 40.], [68., 20.]], true),
            (
                "drawStiffener",
                &[[25., 25.], [28., 25.], [28., 28.], [25., 28.]],
                true,
            ),
            ("editFeature", &[[55., 30.]], true),
        ];
        for &(name, clicks, existing) in cases {
            let action = format!("pcbnew.BoardStructure.{name}");
            let tool = super::super::actions::structure_tool(&action);
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join(board);
            let file = tmp.path().join(&side);
            fs::copy(source.join(board), &path).unwrap();
            if existing {
                fs::copy(source.join(&side), &file).unwrap();
            }
            let original = fs::read(&file).ok();
            let mut doc = Document::open_shared(&path).unwrap();
            let mut draft = Drawing::new(tool, &doc).unwrap();
            let before = draft.before.clone();
            for (i, &point) in clicks.iter().enumerate() {
                let finish = i + 1 == clicks.len();
                assert_eq!(
                    draft.click(point, finish, 0.1).unwrap(),
                    finish,
                    "{action} {i}"
                );
            }
            let mut form = Form::prepare(draft, 0.1, vec![0, 4, 6, 2]).unwrap();
            while !form.fields.is_empty() {
                let answer = match (tool, form.fields[0].0) {
                    (Assign, "stack_id") => "flex".to_owned(),
                    (Edit, "angle_degrees") => "46".to_owned(),
                    _ => form.current(),
                };
                form.answer(&answer).unwrap();
            }
            form.commit(&mut doc)
                .unwrap_or_else(|e| panic!("{action} {e}"));
            let after = doc.board_structure().unwrap();
            assert_ne!(before, after, "{action}");
            match tool {
                DrawBoundary => assert_eq!(rows(&after, "regions").len(), 2),
                EditBoundary => {
                    assert_eq!(after["boundaries"][0]["polyline"][0][0], 44000000);
                    assert!(rows(&after,"regions").iter().any(|r|points(&r["shape"]["outline"]).contains(&[44000000,20000000])));
                }
                Assign => assert_eq!(after["regions"][0]["stack_id"], "flex"),
                Flex | Rigid | Region => assert_eq!(
                    after["stacks"][0]["kind"],
                    if tool == Flex { "flex" } else { "rigid" }
                ),
                Bend => assert_eq!(after["bends"][1]["start"], json!([68000000, 40000000])),
                Stiffener => assert_eq!(after["stiffeners"][0]["region_id"], "left"),
                Edit => assert_eq!(after["bends"][0]["angle_degrees"].as_f64(), Some(46.)),
            }
            assert_eq!(fs::read(&file).ok(), original);
            doc.undo().unwrap();
            assert_eq!(doc.board_structure().unwrap(), before);
            doc.redo().unwrap();
            doc.save().unwrap();
            let saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            assert_eq!(saved["items"]["root"]["board_structure"], after);
            check(&action, &path, &file);
        }
    }
}
