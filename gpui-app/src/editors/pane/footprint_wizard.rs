//! KiCad footprint wizard plugin selection, parameter editing and export.
#[path = "wizard_content.rs"]
mod content;
use super::{
    Ask, KicadBloodPane, LibDoc,
    api_plugins::{self, Installed},
    chosen_footprint::Pictured,
};
use gpui::{Context, Window};
use serde_json::{Value as V, json};
use std::{path::PathBuf, process::Command};

#[derive(Clone, Copy)]
pub(super) enum Action {
    Show,
    Reset,
    Export,
}
#[derive(Clone, Debug, PartialEq)]
enum Step {
    Choose,
    Menu,
    Edit(usize),
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Question {
    pub title: String,
    pub choices: Vec<String>,
    pub preview: bool,
    step: Step,
}
#[derive(Default)]
pub(super) struct State {
    pub preview: Pictured,
    choices: Vec<Installed>,
    current: Option<Session>,
    revision: u64,
}
#[derive(Clone)]
struct Session {
    plugin: Installed,
    params: Vec<V>,
    name: String,
    text: String,
}

// kicad-python 0.8 and 0.9 expose the wizard messages in wizards_pb2,
// but their WizardBase looks them up in the parent package.
const PYTHON: &str = r#"import sys, runpy, os
sys.argv.pop(0)
sys.path.insert(0,os.path.dirname(sys.argv[0]))
try:
    from kipy.proto.common import types
    from kipy.proto.common.types import wizards_pb2
except ImportError:
    pass
else:
    for name in dir(wizards_pb2):
        if name.startswith('Wizard') and not hasattr(types, name):
            setattr(types, name, getattr(wizards_pb2, name))
runpy.run_path(sys.argv[0], run_name="__main__")"#;

fn invoke(p: &Installed, params: Option<&[V]>) -> Result<V, String> {
    let mut cmd = if p.python {
        let mut c = Command::new(if cfg!(windows) {
            "python.exe"
        } else {
            "python3"
        });
        c.args(["-c", PYTHON]).arg(&p.entry);
        c
    } else {
        Command::new(&p.entry)
    };
    let lang = std::env::var("LANG").unwrap_or_else(|_| "en".into());
    cmd.current_dir(p.entry.parent().ok_or("Missing wizard directory")?)
        .args(&p.args)
        .arg(if params.is_some() {
            "--generate"
        } else {
            "--get-info"
        })
        .arg("--lang")
        .arg(lang.split('.').next().unwrap_or("en"));
    if let Some(params) = params {
        cmd.arg("--params")
            .arg(json!({"parameters":params}).to_string());
    }
    let output = cmd.output().map_err(|e| format!("{}: {e}", p.title))?;
    if !output.status.success() {
        return Err(format!(
            "{}: {}",
            p.title,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("{}: {e}", p.title))
}
fn field(p: &V) -> Result<&'static str, String> {
    ["int", "real", "bool", "string", "enum"]
        .into_iter()
        .find(|k| p[*k].is_object())
        .ok_or("Missing wizard parameter type".into())
}
fn reset(params: &mut [V]) -> Result<(), String> {
    for p in params {
        let k = field(p)?;
        let default = p[k].get("default").cloned().unwrap_or_else(|| match k {
            "bool" => json!(false),
            "string" => json!(""),
            _ => json!(0),
        });
        p[k]["value"] = default;
    }
    Ok(())
}
fn scale(p: &V) -> (f64, &'static str) {
    match p["type"].as_str() {
        Some("WPDT_DISTANCE") => (1e6, " mm"),
        Some("WPDT_AREA") => (1e12, " mm²"),
        Some("WPDT_VOLUME") => (1e18, " mm³"),
        Some("WPDT_ANGLE") => (1., "°"),
        Some("WPDT_TIME") => (1., " ps"),
        _ => (1., ""),
    }
}
fn choices(p: &V) -> Vec<String> {
    if p["bool"].is_object() {
        return vec!["true".into(), "false".into()];
    }
    p["enum"]["choices"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            v["label"]
                .as_str()
                .or(v["identifier"].as_str())
                .unwrap_or("")
                .to_string()
        })
        .collect()
}
fn shown(p: &V) -> String {
    let Ok(k) = field(p) else {
        return String::new();
    };
    let v = &p[k]["value"];
    match k {
        "string" => v.as_str().unwrap_or("").into(),
        "enum" => choices(p)
            .get(v.as_u64().unwrap_or_default() as usize)
            .cloned()
            .unwrap_or_default(),
        "int" | "real" => (v.as_f64().unwrap_or_default() / scale(p).0).to_string(),
        _ => v.to_string(),
    }
}
fn change(p: &mut V, raw: &str) -> Result<(), String> {
    let k = field(p)?;
    let data = &p[k];
    let value = match k {
        "bool" => json!(raw.parse::<bool>().map_err(|_| "Choose true or false")?),
        "enum" => json!(
            choices(p)
                .iter()
                .position(|v| v == raw)
                .ok_or("Choose a listed value")?
        ),
        "string" => {
            if let Some(pattern) = data["validation_regex"]
                .as_str()
                .or(data["validationRegex"].as_str())
            {
                if !regex::Regex::new(pattern)
                    .map_err(|e| e.to_string())?
                    .is_match(raw)
                {
                    return Err(format!("Expected {pattern}"));
                }
            }
            json!(raw)
        }
        _ => {
            let n = raw.parse::<f64>().map_err(|_| "Enter a number")? * scale(p).0;
            if !n.is_finite()
                || data["min"].as_f64().is_some_and(|v| n < v)
                || data["max"].as_f64().is_some_and(|v| n > v)
            {
                return Err("Value outside wizard limits".into());
            }
            if k == "int" {
                if (n - n.round()).abs() > 1e-6 || n < i32::MIN as f64 || n > i32::MAX as f64 {
                    return Err("Enter a representable whole number in model units".into());
                }
                let n = n.round() as i64;
                if let Some(step) = data["multiple"].as_i64().filter(|m| *m > 0)
                    && n % step != 0
                {
                    return Err(format!("Enter a multiple of {step}"));
                }
                json!(n)
            } else {
                json!(n)
            }
        }
    };
    p[k]["value"] = value;
    Ok(())
}
impl Session {
    fn start(plugin: Installed) -> Result<Self, String> {
        let info = invoke(&plugin, None)?;
        let mut params = info["parameters"].as_array().cloned().unwrap_or_default();
        reset(&mut params)?;
        Ok(Self {
            plugin,
            params,
            name: String::new(),
            text: String::new(),
        })
    }
    fn generate(mut self) -> Result<Self, String> {
        let fp = content::convert(invoke(&self.plugin, Some(&self.params))?)?;
        self.name = fp.arg(0);
        self.text = fp.to_file();
        LibDoc::from_text(&PathBuf::from("preview.kicad_mod"), &self.text)?;
        Ok(self)
    }
    fn preview(&self) -> Result<Pictured, String> {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let file = tmp.path().join("preview.kicad_mod");
        std::fs::write(&file, &self.text).map_err(|e| e.to_string())?;
        let mut pic = Pictured::of(vec![(self.name.clone(), file)]);
        pic.show(Some(&self.name));
        Ok(pic)
    }
    fn export(&self, mut dest: PathBuf) -> Result<PathBuf, String> {
        use std::io::Write;
        if dest.extension().and_then(|x| x.to_str()) != Some("kicad_mod") {
            dest.as_mut_os_string().push(".kicad_mod");
        }
        let mut file =
            tempfile::NamedTempFile::new_in(dest.parent().ok_or("Choose a footprint folder")?)
                .map_err(|e| e.to_string())?;
        file.write_all(self.text.as_bytes())
            .map_err(|e| e.to_string())?;
        file.persist_noclobber(&dest)
            .map_err(|e| e.error.to_string())?;
        Ok(dest)
    }
}
const EXPORT: &str = "Export to Footprint Editor…";
const RESET: &str = "Reset parameters";
impl KicadBloodPane {
    fn wizard_menu(&mut self) {
        let Some(w) = &self.wizard.current else {
            return;
        };
        let mut rows = vec![EXPORT.to_owned(), RESET.to_owned()];
        for p in &w.params {
            rows.push(format!(
                "{}  ·  {}{}",
                p["name"].as_str().unwrap_or(""),
                shown(p),
                scale(p).1
            ))
        }
        self.ask(
            Ask::Wizard(Question {
                step: Step::Menu,
                title: w.plugin.title.clone(),
                choices: rows,
                preview: true,
            }),
            "",
        );
    }
    fn wizard_generate(
        &mut self,
        source: Result<Session, Installed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.wizard.revision += 1;
        let revision = self.wizard.revision;
        let confirm = source.as_ref().err().map(|p| {
            window.prompt(
                gpui::PromptLevel::Warning,
                &format!("Run {}?", p.title),
                Some(&p.entry.display().to_string()),
                &["Run", "Cancel"],
                cx,
            )
        });
        cx.spawn(async move |this, cx| {
            if let Some(prompt) = confirm
                && prompt.await.unwrap_or(1) != 0
            {
                return;
            }
            let result = cx
                .background_executor()
                .spawn(async move { source.or_else(Session::start).and_then(Session::generate) })
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.wizard.revision != revision {
                    return;
                }
                let result = result.and_then(|session| {
                    pane.wizard.preview = session.preview()?;
                    pane.wizard.current = Some(session);
                    Ok(())
                });
                if pane.prompt.is_none() {
                    pane.wizard_menu()
                }
                pane.say(result);
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn wizard_action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if matches!(action, Action::Show) {
            let installed = api_plugins::discover(api_plugins::roots()?, "footprint_wizard");
            if installed.is_empty() {
                return Err("No footprint wizards found. Install a KiCad footprint wizard in the plugins folder.".into());
            }
            let rows = installed
                .iter()
                .map(|(id, p)| format!("{}  ·  {}", p.title, id.trim_start_matches("api.plugin.")))
                .collect();
            self.wizard.choices = installed.into_values().collect();
            self.ask(
                Ask::Wizard(Question {
                    title: "Footprint Wizard".into(),
                    step: Step::Choose,
                    choices: rows,
                    preview: false,
                }),
                "",
            );
            return Ok(());
        }
        let mut session = self
            .wizard
            .current
            .clone()
            .ok_or("Choose a footprint wizard first")?;
        if matches!(action, Action::Reset) {
            reset(&mut session.params)?;
            self.wizard_generate(Ok(session), window, cx);
        } else {
            let folder = self
                .project
                .read(cx)
                .project()
                .and_then(|p| p.file.parent().map(PathBuf::from))
                .unwrap_or_default();
            let prompt =
                cx.prompt_for_new_path(&folder, Some(&format!("{}.kicad_mod", session.name)));
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(dest))) = prompt.await else {
                    return;
                };
                let result = session.export(dest);
                let _ = this.update(cx, |pane, cx| {
                    match result {
                        Ok(file) => pane.open(file, None, cx),
                        Err(e) => pane.message = Some(e),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        Ok(())
    }
    pub(super) fn wizard_answer(
        &mut self,
        q: Question,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let selected = || {
            q.choices
                .iter()
                .position(|s| s == &value)
                .ok_or("Choose an entry from the list")
        };
        match q.step {
            Step::Choose => {
                let plugin = self
                    .wizard
                    .choices
                    .get(selected()?)
                    .ok_or("Wizard list changed")?
                    .clone();
                self.wizard_generate(Err(plugin), window, cx);
            }
            Step::Menu => {
                let index = selected()?;
                if index < 2 {
                    return self.wizard_action(
                        if index == 0 {
                            Action::Export
                        } else {
                            Action::Reset
                        },
                        window,
                        cx,
                    );
                }
                let p = &self
                    .wizard
                    .current
                    .as_ref()
                    .ok_or("Choose a wizard")?
                    .params[index - 2];
                self.ask(
                    Ask::Wizard(Question {
                        title: format!(
                            "{}{}  {}",
                            p["name"].as_str().unwrap_or(""),
                            scale(p).1,
                            p["description"].as_str().unwrap_or("")
                        ),
                        choices: choices(p),
                        step: Step::Edit(index - 2),
                        preview: true,
                    }),
                    shown(p),
                );
            }
            Step::Edit(index) => {
                let mut session = self.wizard.current.clone().ok_or("Choose a wizard")?;
                if let Err(e) = change(&mut session.params[index], &value) {
                    self.ask(Ask::Wizard(q), value);
                    return Err(e);
                }
                self.wizard_generate(Ok(session), window, cx);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wizard_limits_units_choices_and_reset() {
        let mut params = vec![
            json!({"type":"WPDT_DISTANCE","int":{"default":800000,"min":100000}}),
            json!({"enum":{"choices":[{"label":"Round"},{"label":"Square"}]}}),
            json!({"string":{"validation_regex":"^[A-Z]+$","default":"U"}}),
        ];
        reset(&mut params).unwrap();
        assert_eq!(shown(&params[0]), "0.8");
        assert!(change(&mut params[0], "0.001").is_err());
        change(&mut params[0], "1.27").unwrap();
        assert_eq!(params[0]["int"]["value"], 1270000);
        change(&mut params[1], "Square").unwrap();
        assert_eq!(shown(&params[1]), "Square");
        assert!(change(&mut params[2], "1").is_err());
        reset(&mut params).unwrap();
        assert_eq!(shown(&params[1]), "Round");
        assert_eq!(shown(&params[0]), "0.8");
    }
    #[test]
    #[ignore = "requires KiCad 17.4 QA wizard fixture and kicad-python"]
    fn wizard_qfp_generation_reset_export() {
        let root = PathBuf::from(std::env::var_os("KICAD_WIZARD_TEST_DIR").unwrap());
        let plugin = api_plugins::discover(vec![root], "footprint_wizard")
            .remove("api.plugin.org.kicad.generators.qfp.qfp")
            .unwrap();
        let mut w = Session::start(plugin).unwrap().generate().unwrap();
        assert_eq!(w.name, "QFP-32_7x7_Pitch0.8mm");
        let count = |w: &Session| {
            crate::editors::sexpr::parse(&w.text)
                .unwrap()
                .all("pad")
                .count()
        };
        assert_eq!(count(&w), 32);
        let index = w
            .params
            .iter()
            .position(|p| p["identifier"] == "n")
            .unwrap();
        assert!(change(&mut w.params[index], "31").is_err());
        change(&mut w.params[index], "24").unwrap();
        w = w.generate().unwrap();
        assert_eq!(count(&w), 24);
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("Wizard.pretty");
        std::fs::create_dir(&library).unwrap();
        let file = w.export(library.join(&w.name)).unwrap();
        assert_eq!(file.file_stem().unwrap().to_str(), Some(w.name.as_str()));
        let doc = LibDoc::open(&file).unwrap();
        let cell = doc.cell(doc.parts()[0].0).unwrap();
        assert_eq!(cell.all("pad").count(), 24);
        assert_eq!(cell.all("fp_line").count(), 14);
        assert_eq!(cell.all("fp_rect").count(), 1);
        assert_eq!(cell.all("fp_text").count(), 1);
        assert_eq!(
            cell.all("pad").next().unwrap().get("at").unwrap().num(2),
            Some(90.)
        );
        assert!(
            super::super::symbol_fields::assign::picture(&file, &mut Default::default()).is_some()
        );
        if let Some(cli) = std::env::var_os("KICAD_ORACLE_CLI") {
            let out = dir.path().join("Resaved.pretty");
            let result = Command::new(cli)
                .args(["fp", "upgrade", "--force", "-o"])
                .arg(&out)
                .arg(&library)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            let saved = LibDoc::open(&out.join(file.file_name().unwrap())).unwrap();
            let reread = saved.cell(saved.parts()[0].0).unwrap();
            for key in ["pad", "fp_line", "fp_rect", "fp_text"] {
                assert_eq!(cell.all(key).count(), reread.all(key).count(), "{key}");
            }
            for pad in cell.all("pad") {
                let other = reread.all("pad").find(|p| p.arg(0) == pad.arg(0)).unwrap();
                assert_eq!(pad.xy("at"), other.xy("at"));
                assert_eq!(pad.xy("size"), other.xy("size"));
                assert_eq!(pad.arg(2), other.arg(2));
                let angle =
                    |p: &crate::editors::sexpr::Sexpr| p.get("at").unwrap().num(2).unwrap_or(0.);
                assert_eq!(angle(pad), angle(other));
            }
        }
        reset(&mut w.params).unwrap();
        w = w.generate().unwrap();
        assert_eq!(count(&w), 32);
        assert!(w.export(file.clone()).is_err());
        assert_eq!(
            crate::editors::sexpr::parse(&std::fs::read_to_string(file).unwrap())
                .unwrap()
                .all("pad")
                .count(),
            24
        );
    }
}
